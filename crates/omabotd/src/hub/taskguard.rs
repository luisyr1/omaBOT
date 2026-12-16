//! Guarda de cierre, reasignación y notas de progreso de las tareas.
//!
//! - **Guarda de cierre (#365).** Un bot no puede pasar una tarea a `cancelled` con su PR
//!   abierto, ni a `cancelled` o `merged` con trabajo vivo: un intento abierto, otro bot con un
//!   turno en marcha sobre ella o una pregunta suya sin responder. `task_update` responde
//!   `conflict` con los motivos. Cerrar el PR en la forja cancela la tarea sola (ver
//!   `hub/prsync.rs`).
//! - **Reasignar (#365).** Pasarla a otro bot, o devolverla a la persona (sin bot), cierra el
//!   intento abierto del anterior y deja una nota en la línea de tiempo. La rama, el worktree,
//!   el PR y la línea de tiempo se quedan: quien la recibe sigue desde ahí.
//! - **Nota de progreso (#363).** `task_note` deja en la tarea en qué está, sin lanzar turnos
//!   ni avisar a nadie: la tarjeta de la tarea la muestra y queda en su línea de tiempo.
//!
//! Ideas tomadas de Orca (MIT): guarda de cierre, reasignación y nota que no despierta a nadie.
//! Ver `docs/procedencia.md`.

use omabot_proto::{
    Bot, BotId, DispatchState, ErrorCode, QuestionState, Task, TaskId, TaskNote, TaskState,
    TimelineItem, now_ms,
};

use super::{Failure, Hub, bad, not_found};

/// Largo máximo de una nota de progreso.
pub(crate) const MAX_NOTE: usize = 500;

/// ¿Tiene la tarea su PR abierto (según su estado)?
fn pr_open(task: &Task) -> bool {
    task.pr_number.is_some()
        && matches!(
            task.state,
            TaskState::PrOpen
                | TaskState::InReview
                | TaskState::ChangesRequested
                | TaskState::AwaitingMerge
        )
}

impl Hub {
    /// Una tarea, o `not_found`.
    pub(crate) fn get_task_for_tool(&self, id: TaskId) -> Result<Task, Failure> {
        self.dbx(|s| s.get_task(id))?
            .ok_or_else(|| not_found(format!("no existe la tarea {id}")))
    }

    /// Por qué no se puede pasar ahora `task` a `next` (vacío si se puede). Solo mira los
    /// cierres (`cancelled`, `merged`); `by` es quien lo pide (su propio turno no cuenta).
    pub(crate) fn close_blockers(&self, task: &Task, next: TaskState, by: BotId) -> Vec<String> {
        if !next.is_terminal() || task.state == next {
            return Vec::new();
        }
        let mut why = Vec::new();
        if self.goal_active(task.id) {
            why.push("tiene un objetivo en marcha: espera el veredicto o páralo".into());
        }
        if next == TaskState::Cancelled
            && pr_open(task)
            && let Some(n) = task.pr_number
        {
            why.push(format!(
                "tiene el PR #{n} abierto: ciérralo en la forja (o pídeselo a la persona) y la \
                 tarea se cancelará sola"
            ));
        }
        for d in self
            .db(|s| s.open_dispatches_of_task(task.id))
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d.bot_id != by)
        {
            why.push(format!(
                "{} tiene abierto el intento {}: espera su informe (task_report), reasígnala o \
                 pide a la persona que lo pare",
                self.bot_name(d.bot_id),
                d.attempt
            ));
        }
        let mut bots: Vec<BotId> = task.assigned_bot_id.into_iter().collect();
        for d in self
            .db(|s| s.open_dispatches_of_task(task.id))
            .unwrap_or_default()
        {
            if !bots.contains(&d.bot_id) {
                bots.push(d.bot_id);
            }
        }
        for b in bots.into_iter().filter(|b| *b != by) {
            if self.turn_of(b).1 == Some(task.id) {
                why.push(format!(
                    "{} está trabajando en ella ahora (turno en marcha)",
                    self.bot_name(b)
                ));
            }
            let waiting = self
                .db(|s| s.list_questions(true))
                .unwrap_or_default()
                .into_iter()
                .filter(|q| {
                    q.bot_id == b
                        && q.state == QuestionState::Pending
                        // La presentación es opcional y no pertenece a ninguna tarea.
                        && !matches!(self.is_welcome_question(q), Ok(true))
                })
                .count();
            if waiting > 0 {
                why.push(format!(
                    "{} espera respuesta a {waiting} pregunta(s)",
                    self.bot_name(b)
                ));
            }
        }
        why
    }

    /// Cambia el bot de la tarea (`None`: se la devuelve a la persona). Cierra el intento
    /// abierto del anterior y lo apunta en la línea de tiempo con el motivo, si lo hay. Una
    /// tarea `assigned` que vuelve a la persona queda `pending`.
    pub(crate) fn reassign_task(
        &self,
        task_id: TaskId,
        to: Option<BotId>,
        by: &Bot,
        reason: Option<&str>,
    ) -> Result<Task, Failure> {
        let current = self
            .dbx(|s| s.get_task(task_id))?
            .ok_or_else(|| not_found(format!("no existe la tarea {task_id}")))?;
        if current.state.is_terminal() {
            return Err(bad(format!(
                "la tarea «{}» está {}: ya no se reasigna",
                current.title,
                current.state.label()
            )));
        }
        if current.assigned_bot_id == to {
            return Ok(current);
        }
        let task = self.update_task(task_id, |t| {
            t.assigned_bot_id = to;
            if to.is_none() && t.state == TaskState::Assigned {
                t.state = TaskState::Pending;
            }
        })?;
        let from = current
            .assigned_bot_id
            .map(|b| self.bot_name(b))
            .unwrap_or_else(|| "nadie".into());
        let target = to
            .map(|b| self.bot_name(b))
            .unwrap_or_else(|| "la persona".into());
        // El intento abierto del anterior se cierra: ya no es suyo.
        if let Some(old) = self.db(|s| s.open_dispatch_of_task(task_id)).ok().flatten()
            && Some(old.bot_id) != to
        {
            let why = format!("La tarea se ha reasignado a {target}.");
            self.close_dispatch(&old, DispatchState::Cancelled, Some(&why), None, None);
        }
        let mut text = format!("Reasignada de {from} a {target} (por {}).", by.name);
        if let Some(r) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            text.push_str(&format!(
                " Motivo: {}",
                crate::redact::clip(&self.redact(r), MAX_NOTE).0
            ));
        }
        text.push_str(" La rama, el worktree y el PR siguen como estaban.");
        tracing::info!(task = %task_id, to = ?to, "tarea reasignada");
        self.record(
            Some(by.id),
            Some(task_id),
            None,
            TimelineItem::Note { text },
        );
        Ok(task)
    }

    /// `task_note`: deja la nota de progreso en la tarea. No lanza turnos ni avisa a nadie:
    /// emite `task_updated` (la tarjeta la muestra) y la apunta en la línea de tiempo.
    pub(crate) fn note_task(
        &self,
        task_id: TaskId,
        bot: Option<&Bot>,
        text: &str,
    ) -> Result<Task, Failure> {
        let text = crate::redact::clip(&self.redact(text.trim()), MAX_NOTE).0;
        if text.is_empty() {
            return Err(bad("la nota está vacía"));
        }
        let current = self
            .dbx(|s| s.get_task(task_id))?
            .ok_or_else(|| not_found(format!("no existe la tarea {task_id}")))?;
        if current.state.is_terminal() {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "la tarea «{}» está {}: ya no lleva notas",
                    current.title,
                    current.state.label()
                ),
            ));
        }
        let note = TaskNote {
            text: text.clone(),
            bot_id: bot.map(|b| b.id),
            at_ms: now_ms(),
        };
        let mut task = current;
        task.note = Some(note);
        task.updated_at_ms = now_ms();
        self.dbx(|s| s.update_task(&task))?;
        self.emit(omabot_proto::Event::TaskUpdated { task: task.clone() });
        let turn = bot.and_then(|b| self.turn_of(b.id).0);
        self.record(
            bot.map(|b| b.id),
            Some(task_id),
            turn,
            TimelineItem::Note { text },
        );
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{Author, CAP_COORDINATION, CAP_WORKER, Event, Reply};
    use serde_json::{Value, json};

    fn setup() -> (Arc<Hub>, Bot, Bot, Task) {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let worker = hub.test_bot("Pixel", &[CAP_WORKER]);
        let task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Arreglar el login".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: None,
                assigned_bot_id: Some(worker.id),
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
        (hub, coordi, worker, task)
    }

    async fn call(hub: &Arc<Hub>, bot: &Bot, tool: &str, args: Value) -> Reply {
        hub.tools.call_as(hub, bot, tool, args).await
    }

    /// Retiene los turnos de `bot` en la cola mientras viva la guarda.
    async fn hold_turns(hub: &Hub, bot: &Bot) -> tokio::sync::OwnedMutexGuard<()> {
        let m = super::super::lock(&hub.bot_turns)
            .entry(bot.id)
            .or_default()
            .clone();
        m.lock_owned().await
    }

    fn notes(hub: &Hub, task: &Task) -> Vec<String> {
        let Reply::Timeline { entries, .. } = hub
            .timeline_page(None, Some(task.id), Some(200), None)
            .unwrap()
        else {
            panic!()
        };
        entries
            .into_iter()
            .filter_map(|e| match e.item {
                TimelineItem::Note { text } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn closing_with_an_open_pr_is_a_conflict() {
        let (hub, coordi, _worker, task) = setup();
        hub.update_task(task.id, |t| t.state = TaskState::InProgress)
            .unwrap();
        hub.update_task(task.id, |t| {
            t.state = TaskState::PrOpen;
            t.pr_number = Some(7);
        })
        .unwrap();
        let e = err_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "state": "cancelled"}),
            )
            .await,
        );
        assert!(e.starts_with("conflict:"), "{e}");
        assert!(e.contains("PR #7 abierto"), "{e}");
        assert_eq!(
            hub.db(|s| s.get_task(task.id)).unwrap().unwrap().state,
            TaskState::PrOpen
        );
        // Fusionarla (lo refleja; la fusión es de la persona) sí se puede.
        let (_, data) = ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "state": "merged"}),
            )
            .await,
        );
        assert_eq!(data["task"]["state"], "merged");
    }

    #[tokio::test]
    async fn closing_with_live_work_is_a_conflict_until_reassigned() {
        let (hub, coordi, worker, task) = setup();
        let held = hold_turns(&hub, &worker).await;
        ok_result(
            call(
                &hub,
                &coordi,
                "bot_send",
                json!({"bot": "Pixel", "prompt": "Arregla el login.", "task_id": task.id}),
            )
            .await,
        );
        let e = err_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "state": "cancelled"}),
            )
            .await,
        );
        assert!(e.starts_with("conflict:"), "{e}");
        assert!(e.contains("Pixel tiene abierto el intento 1"), "{e}");
        assert!(hub.open_dispatch(worker.id).is_some());

        // Reasignar a la persona: cierra el intento y lo apunta, sin perder la rama.
        hub.update_task(task.id, |t| t.branch = Some("bot/login".into()))
            .unwrap();
        let (_, data) = ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "unassign": true, "reason": "Lo hago yo"}),
            )
            .await,
        );
        assert!(data["task"].get("assigned_bot_id").is_none(), "{data}");
        assert_eq!(data["task"]["branch"], "bot/login");
        assert!(hub.open_dispatch(worker.id).is_none());
        let [d] = hub.list_dispatches(task.id).unwrap().try_into().unwrap();
        assert_eq!(d.state, DispatchState::Cancelled);
        assert!(d.summary.unwrap().contains("reasignado a la persona"));
        let [note] = notes(&hub, &task).try_into().unwrap();
        assert!(
            note.contains("Reasignada de Pixel a la persona") && note.contains("Lo hago yo"),
            "{note}"
        );
        // Ya sin trabajo vivo, se puede cancelar.
        let (_, data) = ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "state": "cancelled"}),
            )
            .await,
        );
        assert_eq!(data["task"]["state"], "cancelled");
        drop(held);
    }

    #[tokio::test]
    async fn reassigning_to_another_bot_leaves_a_note() {
        let (hub, coordi, _worker, task) = setup();
        hub.test_bot("Lumi", &[CAP_WORKER]);
        let e = err_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Lumi", "unassign": true}),
            )
            .await,
        );
        assert!(e.contains("no los dos"), "{e}");
        let (_, data) = ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Lumi", "reason": "Pixel está liado"}),
            )
            .await,
        );
        let lumi = hub.find_bot("Lumi").unwrap();
        assert_eq!(data["task"]["assigned_bot_id"], json!(lumi.id));
        let [note] = notes(&hub, &task).try_into().unwrap();
        assert!(note.contains("Reasignada de Pixel a Lumi"), "{note}");
        // Volver a pasar el mismo bot no es reasignar.
        ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Lumi"}),
            )
            .await,
        );
        assert_eq!(notes(&hub, &task).len(), 1);
    }

    #[tokio::test]
    async fn task_note_updates_the_task_without_waking_anyone() {
        let (hub, coordi, worker, task) = setup();
        let mut events = hub.subscribe();
        // Sin intento ni tarea activa: hay que decir cuál.
        let e = err_result(call(&hub, &worker, "task_note", json!({"text": "Sigo"})).await);
        assert!(e.contains("indica task_id"), "{e}");
        // Una tarea que no es suya, no (salvo al Coordinador).
        let other = hub.test_bot("Lumi", &[CAP_WORKER]);
        let e = err_result(
            call(
                &hub,
                &other,
                "task_note",
                json!({"text": "Sigo", "task_id": task.id}),
            )
            .await,
        );
        assert!(e.contains("no es tuya"), "{e}");

        let (text, data) = ok_result(
            call(
                &hub,
                &worker,
                "task_note",
                json!({"text": "Tests escritos; falta el PR.", "task_id": task.id}),
            )
            .await,
        );
        assert!(text.contains("No se avisa a nadie"), "{text}");
        assert_eq!(data["task"]["note"]["text"], "Tests escritos; falta el PR.");
        assert_eq!(data["task"]["note"]["bot_id"], json!(worker.id));
        let stored = hub.db(|s| s.get_task(task.id)).unwrap().unwrap();
        assert_eq!(
            stored.note.as_ref().map(|n| n.text.as_str()),
            Some("Tests escritos; falta el PR.")
        );
        // La anuncia (task_updated) y la apunta en la línea de tiempo...
        let mut updated = false;
        while let Ok(ev) = events.try_recv() {
            if let Event::TaskUpdated { task: t } = ev {
                updated |= t.note.is_some();
            }
        }
        assert!(updated);
        assert_eq!(notes(&hub, &task), ["Tests escritos; falta el PR."]);
        // ...pero no despierta a nadie: ni mensajes ni turnos.
        tokio::time::sleep(Duration::from_millis(100)).await;
        for b in [&coordi, &worker] {
            let msgs = hub
                .db(|s| s.recent_messages(b.channel_id.unwrap(), 50))
                .unwrap();
            assert!(msgs.iter().all(|m| m.author != Author::System), "{msgs:?}");
            assert_eq!(hub.turn_of(b.id).0, None);
        }
        // El Coordinador puede dejarla en cualquiera; vacía, no.
        let coord = hub.test_bot("Jefa", &[CAP_COORDINATION]);
        ok_result(
            call(
                &hub,
                &coord,
                "task_note",
                json!({"text": "Esperando a la persona", "task_id": task.id}),
            )
            .await,
        );
        let e = err_result(
            call(
                &hub,
                &coord,
                "task_note",
                json!({"text": "  ", "task_id": task.id}),
            )
            .await,
        );
        assert!(e.contains("vacía"), "{e}");
    }
}
