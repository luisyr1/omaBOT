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
    Bot, BotId, CAP_DEV, DispatchState, ErrorCode, QuestionState, Task, TaskId, TaskNote,
    TaskState, TimelineItem, now_ms,
};

use super::{Failure, Hub, bad, not_found};

/// Largo máximo de una nota de progreso.
pub(crate) const MAX_NOTE: usize = 500;

/// Revisión de tarea monotónica aunque haya varias escrituras en el mismo milisegundo.
pub(super) fn next_task_revision(previous: i64, now: i64) -> i64 {
    now.max(previous.saturating_add(1))
}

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
    /// Asigna una tarea pendiente sin bot a una persona desarrolladora de la plantilla del equipo.
    /// La lectura de revisión, validación del bot y escritura comparten el cerrojo del almacén;
    /// una cancelación o asignación concurrente hace que una de las dos operaciones falle.
    pub(crate) fn assign_unassigned_task(
        &self,
        id: TaskId,
        bot_id: BotId,
        expected_updated_at_ms: i64,
    ) -> Result<Task, Failure> {
        let task = self.dbx(|s| {
            let current = s.get_task(id)?.ok_or_else(|| {
                omabot_store::StoreError::NotFound(format!("no existe la tarea {id}"))
            })?;
            if current.updated_at_ms != expected_updated_at_ms
                || current.state != TaskState::Pending
                || current.assigned_bot_id.is_some()
                || current.pr_number.is_some()
            {
                return Err(omabot_store::StoreError::Rejected(
                    "la tarea ya cambió o conserva un PR; actualiza la lista antes de asignarla"
                        .into(),
                ));
            }
            current
                .state
                .check_transition(TaskState::Assigned)
                .map_err(omabot_store::StoreError::Rejected)?;
            let bot = s
                .get_bot(bot_id)?
                .ok_or_else(|| omabot_store::StoreError::NotFound("no existe ese bot".into()))?;
            if !bot
                .capabilities
                .iter()
                .any(|capability| capability == CAP_DEV)
            {
                return Err(omabot_store::StoreError::Rejected(
                    "solo se puede asignar a un bot con capacidad de desarrollo".into(),
                ));
            }
            let previous_revision = current.updated_at_ms;
            let mut task = current;
            task.assigned_bot_id = Some(bot_id);
            task.state = TaskState::Assigned;
            task.updated_at_ms = next_task_revision(previous_revision, now_ms());
            Hub::require_free_bot(s, &task, true)?;
            if !s.update_task(&task)? {
                return Err(omabot_store::StoreError::NotFound(format!(
                    "no existe la tarea {id}"
                )));
            }
            Ok(task)
        })?;
        self.publish_task_update(&task, TaskState::Pending, None);
        Ok(task)
    }

    fn can_cancel_unassigned(task: &Task) -> bool {
        task.assigned_bot_id.is_none()
            && matches!(
                task.state,
                TaskState::Pending | TaskState::Failed | TaskState::Stopped
            )
    }

    /// Cancelación humana acotada a tareas sin bot; conserva la fila y el historial.
    pub(crate) fn cancel_unassigned_task(&self, id: TaskId) -> Result<Task, Failure> {
        self.cancel_unassigned_task_with_store_hook(id, || {})
    }

    fn cancel_unassigned_task_with_store_hook(
        &self,
        id: TaskId,
        before_store: impl FnOnce(),
    ) -> Result<Task, Failure> {
        let current = self.get_task_for_tool(id)?;
        if !Self::can_cancel_unassigned(&current) {
            return Err((
                ErrorCode::Conflict,
                "solo se pueden cancelar tareas sin bot en estado pendiente, fallido o parado"
                    .into(),
            ));
        }
        current
            .state
            .check_transition(TaskState::Cancelled)
            .map_err(bad)?;
        let blockers = self.close_blockers(&current, TaskState::Cancelled, BotId::nil());
        if !blockers.is_empty() {
            return Err((
                ErrorCode::Conflict,
                format!("no se puede cancelar: {}", blockers.join("; ")),
            ));
        }
        // Revalida estado, asignación e intentos con el mismo cerrojo de SQLite que escribe la
        // cancelación. Una asignación o un intento concurrente no puede colarse entre ambos.
        // El alta de objetivos toma este mismo cerrojo antes de persistir. Las entradas de turno
        // se adquieren después del almacén: use_task_grant usa ese mismo orden.
        let linked_questions = self.questions_of_task(id);
        let task = self.while_no_task_goal(id, || {
            before_store();
            self.dbx(|s| {
                let latest = s.get_task(id)?.ok_or_else(|| {
                    omabot_store::StoreError::Rejected("la tarea ya no existe".into())
                })?;
                if latest.state != current.state {
                    return Err(omabot_store::StoreError::Rejected(
                        "el estado de la tarea cambió mientras se cancelaba".into(),
                    ));
                }
                if !Self::can_cancel_unassigned(&latest) {
                    return Err(omabot_store::StoreError::Rejected(
                        "solo se pueden cancelar tareas sin bot en estado pendiente, fallido o parado"
                            .into(),
                    ));
                }
                latest
                    .state
                    .check_transition(TaskState::Cancelled)
                    .map_err(omabot_store::StoreError::Rejected)?;
                if latest.pr_number.is_some() {
                    let message = if latest.state == TaskState::Failed {
                        "la tarea fallida conserva un PR; revisa el PR y recupera la tarea antes de volver a sincronizarla"
                    } else {
                        "la tarea conserva un PR; ciérralo y espera a que se sincronice antes de cancelar"
                    };
                    return Err(omabot_store::StoreError::Rejected(
                        message.into(),
                    ));
                }
                if !s.open_dispatches_of_task(id)?.is_empty() {
                    return Err(omabot_store::StoreError::Rejected(
                        "la tarea tiene un intento abierto".into(),
                    ));
                }
                for question in &linked_questions {
                    if s.get_question(*question)?
                        .is_some_and(|question| question.state == QuestionState::Pending)
                    {
                        return Err(omabot_store::StoreError::Rejected(
                            "la tarea tiene una pregunta pendiente de su trabajo".into(),
                        ));
                    }
                }
                let turns = super::lock(&self.turns);
                if turns.values().any(|turn| {
                    turn.task_scope == Some(Some(id)) && !turn.status.borrow().is_finished()
                }) {
                    return Err(omabot_store::StoreError::Rejected(
                        "la tarea tiene un turno en marcha o en cola".into(),
                    ));
                }
                let previous_revision = latest.updated_at_ms;
                let mut cancelled = latest;
                cancelled.state = TaskState::Cancelled;
                cancelled.updated_at_ms = next_task_revision(previous_revision, now_ms());
                s.update_task(&cancelled)?;
                drop(turns);
                Ok(cancelled)
            })
        })?;
        self.publish_task_update(&task, current.state, None);
        let hub = self.arc()?;
        let _cleanup = hub.cleanup_task_worktree(&task);
        hub.release_issue_label(&task);
        Ok(task)
    }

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
                    task.updated_at_ms = next_task_revision(task.updated_at_ms, now_ms());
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
    use omabot_proto::{
        Approval, Author, CAP_COORDINATION, CAP_WORKER, Event, Question, QuestionAudience,
        QuestionState, Reply, Urgency,
    };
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

    #[test]
    fn task_revision_advances_when_two_changes_share_a_millisecond() {
        assert_eq!(next_task_revision(500, 500), 501);
        assert_eq!(next_task_revision(500, 502), 502);
    }

    #[tokio::test]
    async fn cancel_unassigned_task_preserves_history_and_rejects_assigned_or_blocked_tasks() {
        let (hub, _coordi, worker, assigned) = setup();
        assert!(hub.cancel_unassigned_task(assigned.id).is_err());

        let unassigned = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea personal".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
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
        let cancelled = hub.cancel_unassigned_task(unassigned.id).unwrap();
        assert_eq!(cancelled.state, TaskState::Cancelled);
        assert_eq!(
            hub.get_task_for_tool(unassigned.id).unwrap().title,
            "Tarea personal"
        );
        let Reply::Timeline { entries, .. } = hub
            .timeline_page(None, Some(unassigned.id), Some(200), None)
            .unwrap()
        else {
            panic!()
        };
        let task_events: Vec<_> = entries
            .iter()
            .filter_map(|entry| match &entry.item {
                TimelineItem::Task { state, from, .. } => Some((*state, *from)),
                _ => None,
            })
            .collect();
        assert_eq!(
            task_events.len(),
            2,
            "se conserva el evento previo y se añade uno"
        );
        assert_eq!(task_events[0].0, TaskState::Pending);
        assert_eq!(
            task_events[1],
            (TaskState::Cancelled, Some(TaskState::Pending))
        );

        // Los estados terminales no permiten una segunda transición de cierre.
        assert!(
            hub.update_task(unassigned.id, |task| task.state = TaskState::Merged)
                .is_err()
        );

        let protected_pr = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Fallida con PR".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: None,
                assigned_bot_id: None,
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
        hub.update_task(protected_pr.id, |task| {
            task.state = TaskState::Failed;
            task.pr_number = Some(42);
        })
        .unwrap();
        let (_, message) = hub.cancel_unassigned_task(protected_pr.id).unwrap_err();
        assert!(message.contains("revisa el PR") && message.contains("recupera la tarea"));
        hub.update_task(protected_pr.id, |task| {
            task.state = TaskState::Pending;
            task.pr_number = None;
        })
        .unwrap();
        hub.update_task(protected_pr.id, |task| task.state = TaskState::InProgress)
            .unwrap();
        assert!(hub.cancel_unassigned_task(protected_pr.id).is_err());

        // Si el propio bot devuelve la tarea, la reasignación deja vivo su turno actual.
        let turn = hub.new_turn_with_id(worker.id, uuid::Uuid::now_v7(), None);
        hub.bind_turn_task(turn, Some(assigned.id));
        hub.set_turn(turn, super::super::TurnStatus::Running);
        hub.reassign_task_within(assigned.id, None, &worker, None, Duration::from_secs(1))
            .await
            .unwrap();
        assert!(hub.cancel_unassigned_task(assigned.id).is_err());
        hub.set_turn(
            turn,
            super::super::TurnStatus::Done {
                text: "terminado".into(),
            },
        );
        assert_eq!(
            hub.cancel_unassigned_task(assigned.id).unwrap().state,
            TaskState::Cancelled
        );
    }

    #[test]
    fn assign_unassigned_task_requires_pending_unassigned_revision_and_dev_bot() {
        use omabot_proto::CAP_DEV;
        let hub = Hub::for_tests();
        let dev = hub.test_bot("Desarrollador", &[CAP_DEV]);
        let no_dev = hub.test_bot("Asistente", &[]);
        let create = || {
            hub.create_task(Task {
                id: TaskId::nil(),
                title: "Tarea pendiente".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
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
            .unwrap()
        };

        let pending = create();
        assert!(
            hub.assign_unassigned_task(pending.id, no_dev.id, pending.updated_at_ms)
                .is_err()
        );
        assert_eq!(
            hub.get_task_for_tool(pending.id).unwrap().state,
            TaskState::Pending
        );
        assert!(
            hub.assign_unassigned_task(pending.id, dev.id, pending.updated_at_ms + 1)
                .is_err()
        );
        let assigned = hub
            .assign_unassigned_task(pending.id, dev.id, pending.updated_at_ms)
            .unwrap();
        assert_eq!(assigned.state, TaskState::Assigned);
        assert_eq!(assigned.assigned_bot_id, Some(dev.id));
        assert!(
            hub.assign_unassigned_task(pending.id, dev.id, pending.updated_at_ms)
                .is_err()
        );

        let stopped = create();
        hub.update_task(stopped.id, |task| task.state = TaskState::InProgress)
            .unwrap();
        hub.update_task(stopped.id, |task| task.state = TaskState::Stopped)
            .unwrap();
        assert!(
            hub.assign_unassigned_task(stopped.id, dev.id, stopped.updated_at_ms)
                .is_err()
        );
        assert_eq!(
            hub.get_task_for_tool(stopped.id).unwrap().state,
            TaskState::Stopped
        );

        let existing = create();
        let existing = hub
            .update_task(existing.id, |task| task.assigned_bot_id = Some(dev.id))
            .unwrap();
        assert!(
            hub.assign_unassigned_task(existing.id, dev.id, existing.updated_at_ms)
                .is_err()
        );
        assert_eq!(
            hub.get_task_for_tool(existing.id).unwrap().assigned_bot_id,
            Some(dev.id)
        );

        let with_pr = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea con PR sin bot".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: None,
                assigned_bot_id: None,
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
        let with_pr = hub
            .update_task(with_pr.id, |task| task.pr_number = Some(42))
            .unwrap();
        assert!(
            hub.assign_unassigned_task(with_pr.id, dev.id, with_pr.updated_at_ms)
                .is_err()
        );
        assert_eq!(
            hub.get_task_for_tool(with_pr.id).unwrap().state,
            TaskState::Pending
        );

        let stale = create();
        let edited = hub
            .update_task(stale.id, |task| task.description = Some("cambió".into()))
            .unwrap();
        assert!(edited.updated_at_ms > stale.updated_at_ms);
        assert!(
            hub.assign_unassigned_task(stale.id, dev.id, stale.updated_at_ms)
                .is_err()
        );
    }

    #[test]
    fn concurrent_assignments_cannot_occupy_one_developer_twice() {
        use omabot_proto::CAP_DEV;
        use std::sync::{Arc, Barrier};

        let hub = Hub::for_tests();
        let bot = hub.test_bot("Desarrollador", &[CAP_DEV]);
        let create = |title: &str| {
            hub.create_task(Task {
                id: TaskId::nil(),
                title: title.into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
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
            .unwrap()
        };
        let first = create("Primera tarea");
        let second = create("Segunda tarea");
        let barrier = Arc::new(Barrier::new(3));
        let run = |task: Task, barrier: Arc<Barrier>| {
            let hub = hub.clone();
            let bot_id = bot.id;
            std::thread::spawn(move || {
                barrier.wait();
                hub.assign_unassigned_task(task.id, bot_id, task.updated_at_ms)
            })
        };
        let first_result = run(first.clone(), barrier.clone());
        let second_result = run(second.clone(), barrier.clone());
        barrier.wait();
        let results = [first_result.join().unwrap(), second_result.join().unwrap()];
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let tasks = [
            hub.get_task_for_tool(first.id).unwrap(),
            hub.get_task_for_tool(second.id).unwrap(),
        ];
        assert_eq!(
            tasks
                .iter()
                .filter(|task| task.assigned_bot_id == Some(bot.id))
                .count(),
            1
        );
    }

    #[test]
    fn assigning_an_issue_obeys_the_existing_developer_cupo() {
        use omabot_proto::CAP_DEV;

        let hub = Hub::for_tests();
        for index in 0..crate::config::max_dev_bots() {
            let bot = hub.test_bot(&format!("Ocupado{index}"), &[CAP_DEV]);
            hub.create_task(Task {
                id: TaskId::nil(),
                title: format!("Trabajo activo {index}"),
                description: None,
                state: TaskState::Assigned,
                repo: None,
                issue_number: None,
                assigned_bot_id: Some(bot.id),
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
        }
        let target = hub.test_bot("Disponible", &[CAP_DEV]);
        let issue = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Issue pendiente".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: Some(9876),
                assigned_bot_id: None,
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
        assert!(
            hub.assign_unassigned_task(issue.id, target.id, issue.updated_at_ms)
                .is_err()
        );
        assert_eq!(
            hub.get_task_for_tool(issue.id).unwrap().state,
            TaskState::Pending
        );
    }

    #[test]
    fn assignment_and_cancellation_race_has_one_atomic_winner() {
        use omabot_proto::CAP_DEV;
        use std::sync::{Arc, Barrier};

        let hub = Hub::for_tests();
        let bot = hub.test_bot("Desarrollador", &[CAP_DEV]);
        let task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Carrera de tarea".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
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
        let barrier = Arc::new(Barrier::new(3));
        let task_id = task.id;
        let expected_updated_at_ms = task.updated_at_ms;
        let bot_id = bot.id;
        let assign_hub = hub.clone();
        let assign_barrier = barrier.clone();
        let assign = std::thread::spawn(move || {
            assign_barrier.wait();
            assign_hub.assign_unassigned_task(task_id, bot_id, expected_updated_at_ms)
        });
        let cancel_hub = hub.clone();
        let cancel_barrier = barrier.clone();
        let cancel = std::thread::spawn(move || {
            cancel_barrier.wait();
            cancel_hub.cancel_unassigned_task(task_id)
        });
        barrier.wait();
        let assigned = assign.join().unwrap();
        let cancelled = cancel.join().unwrap();
        assert_ne!(assigned.is_ok(), cancelled.is_ok());
        let final_task = hub.get_task_for_tool(task_id).unwrap();
        assert!(matches!(
            final_task.state,
            TaskState::Assigned | TaskState::Cancelled
        ));
        assert_eq!(
            final_task.assigned_bot_id == Some(bot.id),
            final_task.state == TaskState::Assigned
        );
    }

    #[tokio::test]
    async fn cancellation_and_other_task_grant_lookup_use_a_deadlock_free_lock_order() {
        let (hub, _coordi, bot_a, _assigned) = setup();
        let bot_b = hub.test_bot("Otro bot", &[CAP_WORKER]);
        let task_a = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea cancelable".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: None,
                assigned_bot_id: None,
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
        let task_b = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea del otro bot".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: None,
                assigned_bot_id: Some(bot_b.id),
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
        hub.update_task(task_b.id, |task| task.state = TaskState::InProgress)
            .unwrap();
        let turn_b = hub.new_turn_with_id(bot_b.id, uuid::Uuid::now_v7(), None);
        hub.bind_turn_task(turn_b, Some(task_b.id));
        hub.set_turn(turn_b, super::super::TurnStatus::Running);
        hub.set_current_turn_for_tests(bot_b.id, turn_b);
        hub.set_current_task_for_tests(bot_b.id, Some(task_b.id));
        assert_eq!(hub.turn_of(bot_b.id), (Some(turn_b), Some(task_b.id)));
        assert_eq!(hub.bound_turn_task(turn_b), Some(Some(task_b.id)));
        assert!(
            hub.close_blockers(&task_a, TaskState::Cancelled, BotId::nil())
                .is_empty()
        );

        let approval = Approval {
            action: "preview".into(),
            scope: "equipo/proyecto".into(),
        };
        let mut question = Question {
            id: uuid::Uuid::now_v7(),
            bot_id: bot_b.id,
            channel_id: None,
            question: "¿Puedo consultar la vista previa?".into(),
            options: vec!["Sí".into(), "No".into()],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now_ms(),
            answered_at_ms: None,
            expires_at_ms: None,
            on_expiry: None,
            approval: Some(approval.clone()),
            grantable: true,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        let (cancel_before_store, cancel_before_store_rx) = std::sync::mpsc::sync_channel(0);
        let (release_cancel, release_cancel_rx) = std::sync::mpsc::sync_channel(0);
        let (cancel_observed, cancel_observed_rx) = std::sync::mpsc::sync_channel(0);
        let (grant_entered, grant_entered_rx) = std::sync::mpsc::sync_channel(0);
        let (release_grant, release_grant_rx) = std::sync::mpsc::sync_channel(0);
        let (finished, results) = std::sync::mpsc::channel();
        let cancel_finished = finished.clone();
        let cancel_hub = Arc::clone(&hub);
        std::thread::spawn(move || {
            let result = cancel_hub.cancel_unassigned_task_with_store_hook(task_a.id, || {
                cancel_before_store.send(()).unwrap();
                release_cancel_rx
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                let store_busy = cancel_hub.store.try_lock().is_err();
                let turns_free = cancel_hub.turns.try_lock().is_ok();
                cancel_observed.send((store_busy, turns_free)).unwrap();
            });
            let _ = cancel_finished.send(("cancel", result.is_ok()));
        });
        cancel_before_store_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("A debe terminar las lecturas previas antes de entrar al almacén");

        let grant_finished = finished.clone();
        let grant_hub = Arc::clone(&hub);
        std::thread::spawn(move || {
            let result = grant_hub.use_task_grant_with_test_store_hook(
                &mut question,
                Some(turn_b),
                Some(&approval),
                None,
                || {
                    grant_entered.send(()).unwrap();
                    release_grant_rx
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                },
            );
            let _ = grant_finished.send(("grant", result.is_ok_and(|grant| grant.is_none())));
        });
        grant_entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("B debe entrar en la consulta de turno con el almacén tomado");
        release_cancel.send(()).unwrap();
        assert_eq!(
            cancel_observed_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("A debe observar ambos cerrojos antes de continuar"),
            (true, true),
            "A espera el almacén sin retener turnos"
        );
        release_grant.send(()).unwrap();
        let first = results.recv_timeout(Duration::from_secs(5)).unwrap();
        let second = results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            [first, second].contains(&("cancel", true)),
            "la cancelación elegible debe completar"
        );
        assert!(
            [first, second].contains(&("grant", true)),
            "la consulta de permiso del otro turno debe completar"
        );
        assert_eq!(
            hub.get_task_for_tool(task_a.id).unwrap().state,
            TaskState::Cancelled
        );
        assert_eq!(
            hub.get_task_for_tool(task_b.id).unwrap().state,
            TaskState::InProgress
        );

        let task_with_live_turn = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea con turno vivo".into(),
                description: None,
                state: TaskState::Pending,
                repo: Some("equipo/proyecto".into()),
                issue_number: None,
                assigned_bot_id: None,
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
        let turn_a = hub.new_turn_with_id(bot_a.id, uuid::Uuid::now_v7(), None);
        hub.bind_turn_task(turn_a, Some(task_with_live_turn.id));
        hub.set_turn(turn_a, super::super::TurnStatus::Running);
        assert!(hub.cancel_unassigned_task(task_with_live_turn.id).is_err());
        hub.set_turn(
            turn_a,
            super::super::TurnStatus::Done {
                text: "terminado".into(),
            },
        );
        assert_eq!(
            hub.cancel_unassigned_task(task_with_live_turn.id)
                .unwrap()
                .state,
            TaskState::Cancelled
        );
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
