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
//! - **Parar de verdad al reasignar (#1402).** Los turnos del anterior en esa tarea (en marcha
//!   o en cola) se cancelan y se espera a que muera el proceso de su motor; lo que llame
//!   después con la credencial de ese turno se rechaza (`tools::ToolHost`), y sus tarjetas
//!   pendientes (preguntas del intento y permisos del turno) se cierran. Si dejó cambios sin
//!   confirmar, su `git status --short` queda en la nota de la tarea para no pisarlos. La
//!   tarea solo cambia de bot cuando esos turnos han terminado; si no terminan a tiempo, la
//!   reasignación responde `conflict` y se puede volver a pedir.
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
    ///
    /// Además (#1402) para de verdad el trabajo del anterior: cancela sus turnos de la tarea
    /// (en marcha o en cola) y espera a que muera el proceso del motor, cierra sus tarjetas
    /// pendientes y, si dejó cambios sin confirmar en el worktree, deja su `git status
    /// --short` en la nota de la tarea para que quien la recibe no los pise.
    ///
    /// La tarea solo cambia de bot cuando se confirma que esos turnos han terminado. Si no
    /// terminan en [`super::CANCEL_WAIT`], responde `conflict` y la tarea sigue con el anterior
    /// (con el turno ya cancelado y sus llamadas rechazadas): se puede volver a pedir.
    pub(crate) async fn reassign_task(
        &self,
        task_id: TaskId,
        to: Option<BotId>,
        by: &Bot,
        reason: Option<&str>,
    ) -> Result<Task, Failure> {
        self.reassign_task_within(task_id, to, by, reason, super::CANCEL_WAIT)
            .await
    }

    /// [`Hub::reassign_task`] esperando como mucho `wait` a que terminen los turnos anteriores.
    async fn reassign_task_within(
        &self,
        task_id: TaskId,
        to: Option<BotId>,
        by: &Bot,
        reason: Option<&str>,
        wait: std::time::Duration,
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
        let from = current
            .assigned_bot_id
            .map(|b| self.bot_name(b))
            .unwrap_or_else(|| "nadie".into());
        let target = to
            .map(|b| self.bot_name(b))
            .unwrap_or_else(|| "la persona".into());
        // El intento abierto del anterior se cierra: ya no es suyo. Se cierra antes de cancelar
        // sus turnos para que su final no lo cuente como un turno sin informe.
        let mut previous: Vec<BotId> = current.assigned_bot_id.into_iter().collect();
        let mut old_turn = None;
        let mut cards = Vec::new();
        if let Some(old) = self.db(|s| s.open_dispatch_of_task(task_id)).ok().flatten()
            && Some(old.bot_id) != to
        {
            if !previous.contains(&old.bot_id) {
                previous.push(old.bot_id);
            }
            old_turn = old.turn_id;
            cards = self.questions_of_dispatch(old.id);
            let why = format!("La tarea se ha reasignado a {target}.");
            self.close_dispatch(&old, DispatchState::Cancelled, Some(&why), None, None);
        }
        // Quien reasigna no cancela su propio turno (lo está usando para reasignar).
        previous.retain(|b| Some(*b) != to && *b != by.id);
        let cancelled = self.cancel_task_turns(task_id, &previous, old_turn);
        let closed = self.close_task_cards(&previous, &cancelled, &cards);
        // Que muera el motor antes de pasarla y de mirar el worktree: así nadie más lo cambia.
        if !cancelled.is_empty() && !self.wait_all(&cancelled, wait).await {
            tracing::warn!(
                task = %task_id,
                turnos = cancelled.len(),
                "el turno anterior no termina: la tarea no se reasigna todavía"
            );
            return Err((
                ErrorCode::Conflict,
                format!(
                    "el turno de {from} en la tarea «{}» está cancelado pero su motor aún no ha \
                     terminado: la tarea sigue con {from} para que nadie pise su worktree. \
                     Vuelve a reasignarla en unos segundos.",
                    current.title
                ),
            ));
        }
        let task = self.update_task(task_id, |t| {
            t.assigned_bot_id = to;
            if to.is_none() && t.state == TaskState::Assigned {
                t.state = TaskState::Pending;
            }
        })?;
        let dirty = match self.valid_task_worktree(&current) {
            Some(dir) if !previous.is_empty() => {
                match tokio::task::spawn_blocking(move || crate::worktrees::status_short(&dir))
                    .await
                {
                    Ok(Ok(status)) => Some(status).filter(|s| !s.trim().is_empty()),
                    Ok(Err(e)) => {
                        tracing::warn!(task = %task_id, "no se pudo mirar el worktree: {e}");
                        None
                    }
                    Err(e) => {
                        tracing::warn!(task = %task_id, "no se pudo mirar el worktree: {e}");
                        None
                    }
                }
            }
            _ => None,
        };
        let mut text = format!("Reasignada de {from} a {target} (por {}).", by.name);
        if let Some(r) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            text.push_str(&format!(
                " Motivo: {}",
                crate::redact::clip(&self.redact(r), MAX_NOTE).0
            ));
        }
        if !cancelled.is_empty() {
            text.push_str(&format!(
                " Se ha detenido el trabajo de {from} ({} turno(s) cancelado(s)).",
                cancelled.len()
            ));
        }
        if closed > 0 {
            text.push_str(&format!(" Tarjetas pendientes cerradas: {closed}."));
        }
        text.push_str(" La rama, el worktree y el PR siguen como estaban.");
        tracing::info!(
            task = %task_id,
            to = ?to,
            turnos = cancelled.len(),
            tarjetas = closed,
            "tarea reasignada"
        );
        self.record(
            Some(by.id),
            Some(task_id),
            None,
            TimelineItem::Note { text },
        );
        let Some(status) = dirty else {
            return Ok(task);
        };
        // Evidencia para quien la recibe: la nota de la tarea (la ve en su tarjeta y en el
        // contexto) con lo que quedó sin confirmar.
        let files = status.lines().count();
        let note = format!(
            "{from} dejó {files} fichero(s) sin confirmar en el worktree; revísalos antes de \
             seguir y no los pises. git status --short:\n{status}"
        );
        match self.note_task(task_id, None, &note) {
            Ok(task) => Ok(task),
            Err((_, e)) => {
                tracing::warn!(task = %task_id, "no se pudo dejar el estado del worktree: {e}");
                Ok(task)
            }
        }
    }

    /// Cancela los turnos sin terminar de `bots` que trabajan en `task_id`: los ligados a la
    /// tarea, el del intento (`dispatch_turn`) y el que la tiene como tarea activa. El motor
    /// mata su proceso al ver la cancelación. Devuelve los cancelados.
    fn cancel_task_turns(
        &self,
        task_id: TaskId,
        bots: &[BotId],
        dispatch_turn: Option<super::TurnId>,
    ) -> Vec<super::TurnId> {
        if bots.is_empty() {
            return Vec::new();
        }
        let traced: Vec<super::TurnId> = bots
            .iter()
            .filter_map(|b| match self.turn_of(*b) {
                (Some(turn), Some(task)) if task == task_id => Some(turn),
                _ => None,
            })
            .collect();
        self.request_cancel(|id, t| {
            bots.contains(&t.bot_id)
                && (t.task_scope == Some(Some(task_id))
                    || dispatch_turn == Some(id)
                    || traced.contains(&id))
        })
    }

    /// Cierra las tarjetas pendientes del trabajo reasignado: las preguntas hechas desde el
    /// intento cerrado (`cards`) y, si el bot ya no tiene otro turno en marcha, sus peticiones
    /// de permiso (la llamada que las esperaba ya no existe). Devuelve cuántas se cerraron.
    pub(super) fn close_task_cards(
        &self,
        bots: &[BotId],
        cancelled: &[super::TurnId],
        cards: &[omabot_proto::QuestionId],
    ) -> u32 {
        let mut closed = 0;
        for id in cards {
            super::lock(&self.question_waiters).remove(id);
            match self.mark_expired(*id, now_ms()) {
                Ok(Some(_)) => closed += 1,
                Ok(None) => {}
                Err((_, e)) => tracing::warn!(question = %id, "no se pudo cerrar: {e}"),
            }
        }
        if cancelled.is_empty() {
            return closed;
        }
        let idle: std::collections::HashSet<BotId> = {
            let turns = super::lock(&self.turns);
            bots.iter()
                .copied()
                .filter(|b| {
                    !turns.iter().any(|(id, t)| {
                        t.bot_id == *b
                            && !cancelled.contains(id)
                            && *t.status.borrow() == super::TurnStatus::Running
                    })
                })
                .collect()
        };
        closed + self.close_turn_permissions(&idle)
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
        let note = TaskNote {
            text: text.clone(),
            bot_id: bot.map(|b| b.id),
            at_ms: now_ms(),
        };
        // Leer y guardar van juntos: la nota no puede devolver la tarea a un estado anterior.
        let task = self
            .dbx(|s| {
                let mut task = s.get_task(task_id)?;
                if let Some(task) = task.as_mut().filter(|t| !t.state.is_terminal()) {
                    task.note = Some(note);
                    task.updated_at_ms = now_ms();
                    s.update_task(task)?;
                }
                Ok(task)
            })?
            .ok_or_else(|| not_found(format!("no existe la tarea {task_id}")))?;
        if task.state.is_terminal() {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "la tarea «{}» está {}: ya no lleva notas",
                    task.title,
                    task.state.label()
                ),
            ));
        }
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

    async fn until(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "no llega: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Encarga la tarea a Pixel con `prompt` y espera a que su turno esté en marcha.
    async fn running_attempt(
        hub: &Arc<Hub>,
        coordi: &Bot,
        worker: &Bot,
        task: &Task,
        prompt: &str,
    ) {
        ok_result(
            call(
                hub,
                coordi,
                "bot_send",
                json!({"bot": worker.name, "prompt": prompt, "task_id": task.id}),
            )
            .await,
        );
        until("turno del trabajador en marcha", || {
            hub.bot_has_running_turn(worker.id)
        })
        .await;
    }

    fn pending_question(bot: &Bot, approval: Option<&str>) -> omabot_proto::Question {
        omabot_proto::Question {
            id: uuid::Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: bot.channel_id,
            question: "¿Sigo?".into(),
            options: vec![],
            urgency: Default::default(),
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now_ms(),
            answered_at_ms: None,
            expires_at_ms: Some(now_ms() + 600_000),
            on_expiry: Some("Denegar".into()),
            approval: approval.map(|a| omabot_proto::Approval {
                action: a.into(),
                scope: String::new(),
            }),
            grantable: true,
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        }
    }

    /// #1402: reasignar detiene el turno del anterior (motor falso con un turno largo),
    /// rechaza lo que llame después con la credencial de ese turno y cierra sus tarjetas.
    #[tokio::test]
    async fn reassigning_stops_the_previous_turn_and_rejects_its_late_calls() {
        let (hub, coordi, worker, task) = setup();
        let lumi = hub.test_bot("Lumi", &[CAP_WORKER]);
        running_attempt(&hub, &coordi, &worker, &task, "/espera-sordo 30").await;
        let turn = hub.turn_of(worker.id).0.unwrap();
        // La credencial de herramientas del turno, como la tiene su motor.
        let session = hub.tools.open_session(&worker).unwrap();
        session.bind_turn(turn);
        let grant = session.credential();
        let late = |name: &str, args: Value| {
            let [token] = [grant.clone()];
            omabot_proto::Request::ToolCall {
                token,
                bot_id: worker.id,
                name: name.into(),
                args,
            }
        };
        // Antes de reasignar, la credencial vale.
        ok_result(
            hub.tools
                .handle(
                    &hub,
                    late("task_note", json!({"text": "Empiezo", "task_id": task.id})),
                )
                .await,
        );
        // Tarjetas pendientes: un permiso del motor y una pregunta hecha desde el intento.
        let permission = pending_question(&worker, Some("tool:Bash"));
        let own = pending_question(&worker, None);
        hub.dbx(|s| s.insert_question(&permission)).unwrap();
        hub.dbx(|s| s.insert_question(&own)).unwrap();
        hub.link_question_to_work(own.id, worker.id, Some(turn));

        ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Lumi", "reason": "Pixel está liado"}),
            )
            .await,
        );
        // El turno ya ha terminado al volver la reasignación: no queda motor trabajando.
        let (_, status) = hub
            .await_turn(turn, Duration::from_millis(1))
            .await
            .unwrap();
        assert_eq!(status, super::super::TurnStatus::Cancelled);
        assert!(!hub.bot_has_running_turn(worker.id));
        let [d] = hub.list_dispatches(task.id).unwrap().try_into().unwrap();
        assert_eq!(d.state, DispatchState::Cancelled);
        assert!(d.summary.unwrap().contains("reasignado a Lumi"));
        // Lo que llega tarde de ese turno se rechaza sin ejecutarse.
        let e = err_result(
            hub.tools
                .handle(
                    &hub,
                    late("task_note", json!({"text": "Sigo yo", "task_id": task.id})),
                )
                .await,
        );
        assert!(e.contains("este turno se ha cancelado"), "{e}");
        let stored = hub.db(|s| s.get_task(task.id)).unwrap().unwrap();
        assert_eq!(stored.assigned_bot_id, Some(lumi.id));
        assert_eq!(stored.note.unwrap().text, "Empiezo");
        // Las tarjetas del trabajo reasignado, cerradas.
        let state = |id| hub.question(id).unwrap().unwrap().state;
        assert_eq!(state(permission.id), QuestionState::Expired);
        assert_eq!(state(own.id), QuestionState::Expired);
        let all = notes(&hub, &task);
        let note = all.iter().find(|n| n.contains("Reasignada")).unwrap();
        assert!(
            note.contains("1 turno(s) cancelado(s)")
                && note.contains("Tarjetas pendientes cerradas: 2"),
            "{note}"
        );
    }

    /// #1402: si el turno anterior no termina dentro del plazo, la tarea no cambia de bot
    /// (nadie más toca el worktree) y se puede volver a pedir cuando haya terminado.
    #[tokio::test]
    async fn a_turn_that_outlives_the_wait_keeps_the_task_with_the_previous_bot() {
        use super::super::TurnStatus;
        let (hub, _coordi, worker, task) = setup();
        let lumi = hub.test_bot("Lumi", &[CAP_WORKER]);
        let boss = hub.test_bot("Jefa", &[CAP_COORDINATION]);
        // Un turno sin motor que lo mueva: por mucho que se cancele, no termina solo.
        let turn = hub.new_turn_with_id(worker.id, uuid::Uuid::now_v7(), None);
        hub.bind_turn_task(turn, Some(task.id));
        hub.set_turn(turn, TurnStatus::Running);

        let e = hub
            .reassign_task_within(
                task.id,
                Some(lumi.id),
                &boss,
                None,
                Duration::from_millis(50),
            )
            .await
            .unwrap_err();
        assert_eq!(e.0, ErrorCode::Conflict, "{e:?}");
        assert!(e.1.contains("aún no ha terminado"), "{}", e.1);
        // La cancelación queda pedida (y sus llamadas, rechazadas), pero la tarea no cambia.
        assert!(hub.turn_stopping(turn));
        let stored = hub.db(|s| s.get_task(task.id)).unwrap().unwrap();
        assert_eq!(stored.assigned_bot_id, Some(worker.id));
        assert!(notes(&hub, &task).is_empty());

        // Cuando termina, la reasignación ya se completa.
        hub.set_turn(turn, TurnStatus::Cancelled);
        let moved = hub
            .reassign_task_within(
                task.id,
                Some(lumi.id),
                &boss,
                None,
                Duration::from_millis(50),
            )
            .await
            .unwrap();
        assert_eq!(moved.assigned_bot_id, Some(lumi.id));
        let [note] = notes(&hub, &task).try_into().unwrap();
        assert!(note.contains("Reasignada de Pixel a Lumi"), "{note}");
    }

    /// #1402 con un motor de verdad (un proceso doble que tarda): al volver la reasignación,
    /// su proceso ya no existe.
    #[tokio::test]
    async fn reassigning_kills_the_engine_process_of_the_previous_turn() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let program = dir.path().join("claude-doble");
        let pid_s = pid_file.display().to_string();
        assert!(!pid_s.contains('\''));
        crate::test_scripts::write_executable(
            &program,
            &format!("#!/bin/sh\nprintf '%s\\n' \"$$\" > '{pid_s}'\nexec /bin/sleep 30\n"),
        );
        let (hub, coordi, worker, task) = setup();
        hub.test_bot("Lumi", &[CAP_WORKER]);
        super::super::lock(&hub.engines).insert(
            worker.id,
            Arc::new(omabot_engines::ClaudeCodeEngine::new(
                omabot_engines::ClaudeCodeConfig {
                    program,
                    ..Default::default()
                },
            )),
        );
        running_attempt(&hub, &coordi, &worker, &task, "Arregla el login.").await;
        until("el motor arranca", || {
            std::fs::read_to_string(&pid_file).is_ok_and(|p| !p.trim().is_empty())
        })
        .await;
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let proc_dir = std::path::PathBuf::from(format!("/proc/{}", pid.trim()));
        assert!(proc_dir.exists());

        ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Lumi"}),
            )
            .await,
        );
        until("el proceso del motor muere", || !proc_dir.exists()).await;
        assert!(!hub.bot_has_running_turn(worker.id));
    }

    /// #1402: si el anterior dejó cambios sin confirmar, la nota de la tarea lleva su `git
    /// status --short`; con el worktree limpio, no se deja nada.
    #[tokio::test]
    async fn reassigning_leaves_the_uncommitted_changes_in_the_task_note() {
        let (hub, coordi, _worker, task) = setup();
        hub.test_bot("Lumi", &[CAP_WORKER]);
        hub.test_bot("Nube", &[CAP_WORKER]);
        let wt = hub.worktrees_root().join(task.id.to_string());
        std::fs::create_dir_all(&wt).unwrap();
        let git = |args: &[&str]| {
            let out = crate::worktrees::git(&wt).args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        git(&["init", "-q"]);
        hub.update_task(task.id, |t| {
            t.worktree_path = Some(wt.display().to_string())
        })
        .unwrap();
        // Limpio: sin nota.
        ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Lumi"}),
            )
            .await,
        );
        assert!(
            hub.db(|s| s.get_task(task.id))
                .unwrap()
                .unwrap()
                .note
                .is_none()
        );
        // Con cambios: la nota los enumera y quien la recibe los ve.
        std::fs::write(wt.join("a medias.txt"), "sin confirmar\n").unwrap();
        let (_, data) = ok_result(
            call(
                &hub,
                &coordi,
                "task_update",
                json!({"task_id": task.id, "assigned_bot": "Nube"}),
            )
            .await,
        );
        let note = data["task"]["note"]["text"].as_str().unwrap().to_owned();
        assert!(
            note.contains("Lumi dejó 1 fichero(s) sin confirmar")
                && note.contains("git status --short")
                && note.contains("?? \"a medias.txt\""),
            "{note}"
        );
        // El fichero sigue ahí: reasignar no lo toca.
        assert!(wt.join("a medias.txt").exists());
        assert!(
            notes(&hub, &task)
                .iter()
                .any(|n| n.contains("sin confirmar"))
        );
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
