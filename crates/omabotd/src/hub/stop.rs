//! Parar de verdad (#358): en cascada, desde el propio chat y todo a la vez.
//!
//! - **Causa.** Cada turno sabe qué turno lo puso en marcha (`TurnEntry::parent`): el de quien
//!   hizo `bot_send` o encargó la tarea (`bot_send {task_id}`). Así se sigue la cadena de
//!   delegaciones, por muchos saltos que tenga.
//! - **Parar a un bot** ([`Hub::stop`], `stop {bot_id}`, «para» en su chat): se cancela su
//!   turno en curso y, en cascada, todos los turnos que salen de sus turnos (los de ahora y los
//!   de la última hora que siguen en memoria), estén en marcha o esperando en una cola. Lo que
//!   esperaba en cola porque lo encargó la cadena parada se descarta (y se cuenta); los
//!   mensajes de la persona en cola **se quedan**, y lo que no tiene que ver con la cadena (una
//!   rutina, otro bot) también.
//! - **Parar todo** (`stop {all}`, «/parar todo»): todos los turnos en marcha y todo lo que
//!   espera en las colas, menos los mensajes de la persona.
//! - **Avisos.** Cada turno parado deja un aviso del sistema en su canal: «parado por la
//!   persona» o, si es de la cascada, quién lo había encargado. No es el aviso de turno sin
//!   respuesta (#360): parar no es un fallo y no se ofrece reintentar.
//! - **Tareas.** Si el turno parado movía una tarea (`assigned`, `in_progress` o
//!   `changes_requested`), la tarea queda `stopped`: el worktree y la rama se quedan como
//!   estaban, no cuenta como fallo y se retoma con [`Hub::resume_task`]. Su intento abierto
//!   (#310) se cierra como cancelado y quien lo encargó recibe el aviso **sin turno**: parar
//!   no despierta a nadie.
//! - **Permisos.** Las peticiones de permiso pendientes de los bots parados (las del motor y
//!   las de una regla `ask`, #69/#70) se cierran con su respuesta segura: la llamada que las
//!   esperaba ya no existe.
//! - **Parar todo pausa el planificador.** «Parar todo» deja además en pausa las rutinas y las
//!   rondas proactivas hasta que la persona reanude (`resume_scheduler`, «/reanudar», `omabot
//!   reanudar`). La pausa se guarda en `daemon_settings` y sobrevive a un reinicio. Lo que
//!   tocaba mientras tanto se salta (las rutinas apuntan una ejecución saltada) y no se
//!   recupera al reanudar: nada de ráfagas. Parar a un solo bot no pausa nada.
//! - **Sin más encargos.** Un turno parado ya no puede encargar nada (`bot_send` responde que
//!   la persona lo ha parado), aunque su llamada llegue tarde.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use omabot_proto::{
    Author, Bot, BotId, Channel, ErrorCode, Event, Message, QuestionState, StopSummary, Task,
    TaskId, TaskState, now_ms,
};

use super::{CANCEL_WAIT, Failure, Hub, TurnId, TurnStatus, bad, lock, not_found};
use crate::tools::engine_approval::ACTION_PREFIX as ENGINE_ACTION;

/// Por qué se paró un turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopCause {
    /// La persona paró a su bot.
    Person,
    /// Lo había puesto en marcha un turno de `by` que la persona paró.
    Cascade { by: BotId },
    /// No la persona: lo cortó omaBOT, porque el modelo no daba señales y nadie contestó a los
    /// avisos (#1649, `stall.rs`).
    Stalled,
}

/// A quién se para.
#[derive(Debug, Clone)]
pub(crate) enum StopTarget {
    Bots(Vec<BotId>),
    /// Los miembros de un chat de grupo: también lo que esperan en cola sin ser de la persona
    /// (las respuestas siguientes del grupo).
    Members(Vec<BotId>),
    All,
    /// Solo estos turnos (incluidos si esperan en cola) y sus delegaciones.
    Turns(Vec<TurnId>),
}

impl StopTarget {
    fn covers_bot(&self, bot: BotId) -> bool {
        match self {
            StopTarget::Bots(b) | StopTarget::Members(b) => b.contains(&bot),
            StopTarget::All => true,
            StopTarget::Turns(_) => false,
        }
    }

    fn covers_turn(&self, id: TurnId, bot: BotId) -> bool {
        match self {
            StopTarget::Turns(ids) => ids.contains(&id),
            _ => self.covers_bot(bot),
        }
    }

    /// ¿Se descarta también lo que espera en cola sin relación con la cadena?
    fn whole_queue(&self) -> bool {
        matches!(
            self,
            StopTarget::Members(_) | StopTarget::All | StopTarget::Turns(_)
        )
    }
}

/// Clave de `daemon_settings` con la hora (ms) desde la que está en pausa el planificador;
/// vacía, sin pausa.
pub(crate) const PAUSE_SETTING: &str = "scheduler_paused_since_ms";

/// Pausa de las rutinas y las rondas por «parar todo».
#[derive(Default)]
pub(crate) struct SchedulerPause {
    since: Mutex<Option<i64>>,
    /// Cuándo se reanudó (en memoria): las rondas cuentan su intervalo desde ahí.
    resumed_at: Mutex<Option<i64>>,
}

impl SchedulerPause {
    /// Con el valor guardado en `daemon_settings`, si lo hay.
    pub(crate) fn from_setting(value: Option<String>) -> Self {
        Self {
            since: Mutex::new(value.and_then(|v| v.trim().parse().ok())),
            resumed_at: Mutex::new(None),
        }
    }
}

/// Estados de una tarea en los que la mueve un bot: parar su turno la deja `stopped`.
const STOPPABLE: [TaskState; 3] = [
    TaskState::Assigned,
    TaskState::InProgress,
    TaskState::ChangesRequested,
];

/// Clave de `daemon_settings` con la hora a la que omaBOT cortó el turno de una tarea.
fn stalled_key(task: TaskId) -> String {
    format!("task-stalled:{task}")
}

impl Hub {
    /// ¿Se ha pedido cancelar el turno `id`?
    pub(crate) fn turn_stopping(&self, id: TurnId) -> bool {
        lock(&self.turns)
            .get(&id)
            .is_some_and(|t| *t.cancel.borrow())
    }

    /// Si la persona paró el turno `id`, por qué.
    pub(super) fn stop_cause(&self, id: TurnId) -> Option<StopCause> {
        lock(&self.turns).get(&id).and_then(|t| t.stop)
    }

    /// `stop`: para y espera, como mucho [`CANCEL_WAIT`], a que mueran los procesos.
    pub(crate) async fn stop_and_wait(
        &self,
        bot_id: Option<BotId>,
        all: bool,
    ) -> Result<StopSummary, Failure> {
        let target = match (bot_id, all) {
            (_, true) => StopTarget::All,
            (Some(b), false) => {
                self.dbx(|s| s.get_bot(b))?
                    .ok_or_else(|| not_found(format!("no existe el bot {b}")))?;
                StopTarget::Bots(vec![b])
            }
            (None, false) => return Err(bad("indica bot_id o all")),
        };
        // Antes de esperar a nadie. Si falla, se para igual y se dice al final.
        let ended = self.end_autonomy_on_stop(bot_id.filter(|_| !all));
        let summary = self.stop(&target);
        self.wait_finished(&summary.turn_ids, CANCEL_WAIT).await;
        ended?;
        Ok(summary)
    }

    /// Para a `target` al momento, en cascada (ver el módulo), sin esperar a los procesos.
    pub(crate) fn stop(&self, target: &StopTarget) -> StopSummary {
        let human = self.busy.human_queued();
        // No separar la retirada de las acciones de la marca de sus turnos:
        // una espera de cuota podría volver a guardarlas entre ambos pasos.
        let recovery = matches!(target, StopTarget::All).then(|| self.stop_notice_recovery());
        let exact = matches!(target, StopTarget::Turns(_));
        let mut summary = StopSummary {
            kept: human
                .values()
                .filter(|b| target.covers_bot(**b))
                .count()
                .try_into()
                .unwrap_or(u32::MAX),
            ..Default::default()
        };
        // Turnos en marcha que se paran (bot y turno), para sus tareas y permisos.
        let mut running: Vec<(BotId, TurnId)> = Vec::new();
        {
            let mut turns = lock(&self.turns);
            // La cadena: todos los turnos de los bots parados (también los ya terminados, por
            // lo que encargaron y sigue en marcha) y, en cascada, lo que salió de ellos.
            let mut chain: HashSet<TurnId> = turns
                .iter()
                .filter(|(id, t)| {
                    target.covers_turn(**id, t.bot_id)
                        && (!exact || (!t.status.borrow().is_finished() && !t.merged_prompt))
                })
                .map(|(id, _)| *id)
                .collect();
            loop {
                let more: Vec<TurnId> = turns
                    .iter()
                    .filter(|(id, t)| {
                        !chain.contains(*id) && t.parent.is_some_and(|p| chain.contains(&p))
                    })
                    .map(|(id, _)| *id)
                    .collect();
                if more.is_empty() {
                    break;
                }
                chain.extend(more);
            }
            let owner: HashMap<TurnId, BotId> =
                turns.iter().map(|(id, t)| (*id, t.bot_id)).collect();
            for (id, t) in turns.iter_mut() {
                let own = target.covers_turn(*id, t.bot_id);
                if !chain.contains(id)
                    || t.status.borrow().is_finished()
                    || (human.contains_key(id) && !(exact && own))
                    || (exact && *t.cancel.borrow())
                {
                    continue;
                }
                let is_running = *t.status.borrow() == TurnStatus::Running;
                let caused = t.parent.is_some_and(|p| p != *id && chain.contains(&p));
                let cause = if own && (is_running || target.whole_queue()) {
                    StopCause::Person
                } else if caused {
                    // Lo encargó la cadena parada (aunque sea al propio bot).
                    StopCause::Cascade {
                        by: t
                            .parent
                            .and_then(|p| owner.get(&p).copied())
                            .unwrap_or(t.bot_id),
                    }
                } else {
                    // En cola y sin relación con lo que se para (una rutina, otro bot): sigue.
                    continue;
                };
                t.stop = Some(cause);
                t.cancel.send_replace(true);
                summary.turn_ids.push(*id);
                match (is_running, cause) {
                    (true, StopCause::Person) => {
                        if !summary.bots.contains(&t.bot_id) {
                            summary.bots.push(t.bot_id);
                        }
                        running.push((t.bot_id, *id));
                    }
                    // `Stalled` no sale de aquí: lo pone solo `stop_stalled`.
                    (true, StopCause::Cascade { .. } | StopCause::Stalled) => {
                        summary.cascaded += 1;
                        running.push((t.bot_id, *id));
                    }
                    (false, _) => summary.dropped += 1,
                }
            }
        }
        drop(recovery);
        self.stop_goals(|bot| target.covers_bot(bot));
        for (bot, turn) in &running {
            if let Some(task) = self.stop_task_of(*bot, *turn) {
                summary.tasks.push(task);
            }
        }
        let bots: HashSet<BotId> = running.iter().map(|(b, _)| *b).collect();
        summary.permissions = self.close_turn_permissions(&bots);
        if matches!(target, StopTarget::All) {
            self.pause_scheduler();
            summary.paused = true;
        }
        tracing::info!(
            turnos = summary.turn_ids.len(),
            cascada = summary.cascaded,
            descartados = summary.dropped,
            tareas = summary.tasks.len(),
            "parado por la persona"
        );
        summary
    }

    /// Desde cuándo están en pausa las rutinas y las rondas, si lo están.
    pub(crate) fn scheduler_paused_since(&self) -> Option<i64> {
        *lock(&self.pause.since)
    }

    /// Cuándo se reanudó el planificador por última vez (desde que arrancó el daemon).
    pub(crate) fn scheduler_resumed_at(&self) -> Option<i64> {
        *lock(&self.pause.resumed_at)
    }

    /// Pone en pausa las rutinas y las rondas (si no lo estaban) y lo guarda.
    fn pause_scheduler(&self) {
        let since = {
            let mut since = lock(&self.pause.since);
            if since.is_some() {
                return;
            }
            let now = now_ms();
            *since = Some(now);
            now
        };
        if let Err(e) = self.db(|s| s.put_setting(PAUSE_SETTING, &since.to_string())) {
            tracing::warn!("no se pudo guardar la pausa de las rutinas: {e}");
        }
        tracing::info!("rutinas y rondas en pausa (parar todo)");
        self.emit(Event::SchedulerChanged {
            paused_since_ms: Some(since),
        });
    }

    /// Reanuda las rutinas y las rondas. Devuelve si estaban en pausa.
    pub(crate) fn resume_scheduler(&self) -> bool {
        if lock(&self.pause.since).take().is_none() {
            return false;
        }
        *lock(&self.pause.resumed_at) = Some(now_ms());
        if let Err(e) = self.db(|s| s.put_setting(PAUSE_SETTING, "")) {
            tracing::warn!("no se pudo guardar que se reanudan las rutinas: {e}");
        }
        tracing::info!("rutinas y rondas reanudadas");
        self.emit(Event::SchedulerChanged {
            paused_since_ms: None,
        });
        true
    }

    /// Corta el turno atascado `turn` de `bot` (#1649) como lo haría la persona: se guarda lo
    /// que llevara escrito y su tarea queda `stopped`, con su aviso en «Te necesita». No toca
    /// lo que hubiera encargado a otros: ese trabajo puede ir bien.
    pub(super) fn stop_stalled(&self, bot: BotId, turn: TurnId) {
        {
            let mut turns = lock(&self.turns);
            let Some(t) = turns.get_mut(&turn) else {
                return;
            };
            if *t.cancel.borrow() || t.status.borrow().is_finished() {
                return;
            }
            t.stop = Some(StopCause::Stalled);
            t.cancel.send_replace(true);
        }
        let task = self.stop_task_with(bot, turn, |task| {
            Some((stalled_key(task), now_ms().to_string()))
        });
        self.close_turn_permissions(&HashSet::from([bot]));
        tracing::warn!(%bot, %turn, ?task, "turno atascado: cortado por falta de respuesta");
    }

    /// Cuándo cortó omaBOT el turno de una tarea que sigue parada por eso.
    pub(super) fn stalled_since(&self, task: &Task) -> Option<i64> {
        (task.state == TaskState::Stopped)
            .then(|| self.db(|s| s.get_setting(&stalled_key(task.id))).ok()?)
            .flatten()
            .and_then(|at| at.parse().ok())
    }

    /// La tarea ya no está parada: su corte deja de contar.
    pub(super) fn forget_stalled(&self, task: TaskId) {
        let key = stalled_key(task);
        let clear = self.db(|s| match s.get_setting(&key)? {
            Some(at) if !at.is_empty() => s.put_setting(&key, ""),
            _ => Ok(()),
        });
        if let Err(e) = clear {
            tracing::warn!(%task, "no se pudo olvidar el corte de la tarea: {e}");
        }
    }

    /// La tarea que movía el turno `turn` de `bot`, si la había, queda `stopped`.
    fn stop_task_of(&self, bot: BotId, turn: TurnId) -> Option<TaskId> {
        self.stop_task_with(bot, turn, |_| None)
    }

    fn stop_task_with(
        &self,
        bot: BotId,
        turn: TurnId,
        setting: impl FnOnce(TaskId) -> Option<(String, String)>,
    ) -> Option<TaskId> {
        let (traced, task) = self.turn_of(bot);
        let task = task.filter(|_| traced == Some(turn))?;
        let current = self.db(|s| s.get_task(task)).ok().flatten()?;
        if !STOPPABLE.contains(&current.state) {
            return None;
        }
        match self.update_task_with_setting(task, setting(task), |t| t.state = TaskState::Stopped) {
            Ok(_) => Some(task),
            Err((_, e)) => {
                tracing::warn!(task = %task, "no se pudo dejar la tarea parada: {e}");
                None
            }
        }
    }

    /// Cierra las peticiones de permiso pendientes de `bots` que esperaba un turno (las del
    /// motor y las de una regla `ask`): con el turno parado, ya no las espera nadie.
    pub(super) fn close_turn_permissions(&self, bots: &HashSet<BotId>) -> u32 {
        if bots.is_empty() {
            return 0;
        }
        let questions = self.db(|s| s.list_questions(true)).unwrap_or_default();
        let mut closed = 0;
        for q in questions
            .into_iter()
            .filter(|q| q.state == QuestionState::Pending && bots.contains(&q.bot_id))
        {
            let engine = q
                .approval
                .as_ref()
                .is_some_and(|a| a.action.starts_with(ENGINE_ACTION));
            let rule = q
                .approval
                .as_ref()
                .is_some_and(|a| !q.grantable && self.tools.has_tool(&a.action));
            if !engine && !rule {
                continue;
            }
            lock(&self.question_waiters).remove(&q.id);
            match self.mark_expired(q.id, now_ms()) {
                Ok(Some(_)) => closed += 1,
                Ok(None) => {}
                Err((_, e)) => tracing::warn!(question = %q.id, "no se pudo cerrar: {e}"),
            }
        }
        closed
    }

    /// Aviso del sistema en el canal de un turno parado por la persona (no es el de turno sin
    /// respuesta: parar no es un fallo).
    pub(super) fn post_stopped(&self, bot: &Bot, channel: &Channel, cause: StopCause) {
        let text = match cause {
            StopCause::Person => format!("Turno de {} parado por la persona.", bot.name),
            StopCause::Cascade { by } => format!(
                "Turno de {} parado por la persona, en cascada: lo había encargado {}.",
                bot.name,
                self.bot_name(by)
            ),
            StopCause::Stalled => format!(
                "Turno de {} cortado: {}. Lo que llevaba hecho se conserva y, si era de una \
                 tarea, queda parada: puedes retomarla cuando quieras.",
                bot.name,
                super::stall::CUT_REASON
            ),
        };
        let notice = Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text,
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        if let Err(e) = self.db(|s| s.insert_message(&notice)) {
            tracing::warn!(bot = %bot.id, "no se pudo avisar del turno parado: {e}");
            return;
        }
        self.emit(Event::MessageCreated { message: notice });
    }

    /// Comprueba los requisitos locales antes de consultar la forja. También sirve para
    /// proponer la tarjeta sin ejecutar nada: el PR se comprueba al aceptarla.
    pub(crate) fn failed_resume_candidate(&self, task: &Task) -> Result<(u64, Bot), Failure> {
        if task.state != TaskState::Failed {
            return Err(bad("la tarea ya no está fallida"));
        }
        let number = task
            .pr_number
            .ok_or_else(|| bad("la tarea fallida no tiene un PR abierto"))?;
        let path = task
            .worktree_path
            .as_deref()
            .map(std::path::Path::new)
            .filter(|p| p.is_dir())
            .ok_or_else(|| bad("no se puede retomar: el worktree de la tarea no existe"))?;
        // El turno del programador necesita un worktree enlazado y gestionado para
        // su punto de control. Un directorio vacío en la ruta antigua no sirve.
        if self
            .worktrees_root()
            .canonicalize()
            .ok()
            .map(|root| root.join(task.id.to_string()))
            .as_deref()
            != Some(path)
            || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
            || !std::fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_file())
        {
            return Err(bad(
                "no se puede retomar: la ruta no es el worktree enlazado de la tarea",
            ));
        }
        if self.unrestored(path) {
            return Err(bad(super::UNRESTORED));
        }
        let bot_id = task
            .assigned_bot_id
            .ok_or_else(|| bad("la tarea fallida no tiene bot asignado"))?;
        let bot = self.active_bot(bot_id)?;
        if bot.channel_id.is_none() {
            return Err(bad(
                "el bot de la tarea no tiene canal para retomar el trabajo",
            ));
        }
        Ok((number, bot))
    }

    pub(super) async fn check_failed_task_resume(
        &self,
        id: TaskId,
    ) -> Result<(Task, Bot, omabot_forge::PullRequest), Failure> {
        let task = self
            .dbx(|s| s.get_task(id))?
            .ok_or_else(|| not_found(format!("no existe la tarea {id}")))?;
        let (number, bot) = self.failed_resume_candidate(&task)?;
        let (forge, plugin) = self.forge_for_task(&task).await.map_err(bad)?;
        let repo = task
            .repo
            .as_ref()
            .or(plugin.config.default_repo.as_ref())
            .ok_or_else(|| bad("la tarea no tiene repositorio"))?
            .parse()
            .map_err(|_| bad("repositorio de la tarea inválido"))?;
        let pr = super::prsync::forge_call(
            "comprobar si el PR sigue abierto",
            forge.get_pull_request(&repo, number),
        )
        .await
        .map_err(|e| (ErrorCode::Conflict, e))?;
        if pr.merged || pr.state != omabot_forge::ResourceState::Open {
            return Err((
                ErrorCode::Conflict,
                format!("no se puede retomar: el PR #{number} no está abierto"),
            ));
        }
        Ok((task, bot, pr))
    }

    /// Solo una petición de la persona o la aceptación de una tarjeta llegan aquí.
    pub(crate) async fn resume_task(
        self: &Arc<Self>,
        id: TaskId,
        suggestion: Option<omabot_proto::SuggestionId>,
    ) -> Result<Task, Failure> {
        // Si un control local anterior seguía en marcha, espera su resultado antes de
        // reiniciar los contadores. Dos peticiones de retomar tampoco se pisan.
        let round = self.dev_loop.round_lock(id);
        let _round = round.lock().await;
        let current = self
            .dbx(|s| s.get_task(id))?
            .ok_or_else(|| not_found(format!("no existe la tarea {id}")))?;
        let mut receipt = super::receipts::ReceiptDraft::new("tarea", "iniciada")
            .operation("retomar")
            .actor(omabot_proto::ReceiptActor::Human)
            .task(Some(id))
            .reference(suggestion);
        if let Some(number) = current.pr_number {
            receipt = receipt.pr(number);
        }
        if let Some(bot_id) = current.assigned_bot_id {
            receipt = receipt.for_bot(Some(bot_id));
        }
        self.receipt_action(
            receipt,
            self.resume_task_inner(current, suggestion.is_some()),
        )
        .await
    }

    async fn resume_task_inner(
        self: &Arc<Self>,
        current: Task,
        failed_only: bool,
    ) -> Result<Task, Failure> {
        let id = current.id;
        let was_failed = current.state == TaskState::Failed;
        if !was_failed && (failed_only || current.state != TaskState::Stopped) {
            return Err(bad(format!(
                "no se puede retomar la tarea «{}»: está {}",
                current.title,
                current.state.label()
            )));
        }
        let (task, bot) = if was_failed {
            let (previous, bot, pr) = self.check_failed_task_resume(id).await?;
            // El worktree puede haber desaparecido mientras se consultaba la forja.
            self.failed_resume_candidate(&previous)?;
            self.check_resume_not_draining()?;
            (self.reactivate_failed_task(&previous, pr.head_sha)?, bot)
        } else {
            let bot = current
                .assigned_bot_id
                .map(|b| self.dbx(|s| s.get_bot(b)))
                .transpose()?
                .flatten();
            let Some(bot) = bot else {
                // Sin bot que la mueva, vuelve a la cola de tareas.
                return self.update_task(id, |t| t.state = TaskState::Pending);
            };
            self.check_resume_not_draining()?;
            (
                self.update_task(id, |t| t.state = TaskState::InProgress)?,
                bot,
            )
        };
        let reason = if was_failed {
            "que había fallado. El PR sigue abierto y las rondas de CI y de controles vuelven a cero."
        } else {
            // La paró ella o la cortó omaBOT por no dar señales (#1649).
            "que estaba parada."
        };
        let mut text = format!(
            "(Aviso de omaBOT: la persona ha retomado la tarea «{}» ({}), {reason} Sigue donde lo dejaste",
            task.title, task.id
        );
        if let Some(path) = &task.worktree_path {
            text.push_str(&format!(
                ": el worktree ({path}) y la rama están como los dejaste"
            ));
        }
        text.push_str(". Repasa el estado antes de seguir.)");
        self.post(
            &bot,
            // Lo ha pedido la persona: no se mezcla con otros avisos.
            super::notices::Notice::new(text)
                .wakes(true)
                .scope(Some(Some(task.id)))
                .alone(),
        )
        .map_err(|e| (ErrorCode::Internal, e))?;
        tracing::info!(task = %id, bot = %bot.id, "tarea retomada");
        Ok(task)
    }

    /// Persiste el cambio y reinicia ambos contadores antes de publicar el nuevo estado.
    /// El llamante ya verificó PR y worktree y tiene el cerrojo de controles.
    pub(super) fn reactivate_failed_task(
        &self,
        previous: &Task,
        head_sha: String,
    ) -> Result<Task, Failure> {
        let mut task = previous.clone();
        task.state = TaskState::PrOpen;
        if !head_sha.is_empty() {
            task.head_sha = Some(head_sha);
        }
        task.updated_at_ms = now_ms();
        if !self.dbx(|s| s.resume_failed_task(previous, &task))? {
            return Err((
                ErrorCode::Conflict,
                "la tarea ha cambiado mientras se comprobaba el PR".into(),
            ));
        }
        self.dev_loop.reset(task.id);
        self.ci_waits.clear(task.id);
        self.publish_task_update(&task, previous.state, None);
        Ok(task)
    }

    fn check_resume_not_draining(&self) -> Result<(), Failure> {
        if self.is_draining() {
            return Err((
                ErrorCode::Conflict,
                "omabotd se está apagando: retómala cuando vuelva".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use uuid::Uuid;

    use omabot_proto::{CAP_WORKER, Delivery, Reply, Request, SendMode};
    use serde_json::json;

    use super::*;
    use crate::hub::After;

    async fn send(hub: &Arc<Hub>, bot: &Bot, text: &str) -> Reply {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode: SendMode::Queue,
                effort: None,
            })
            .await;
        if let After::RunTurn(job) = after {
            tokio::spawn(hub.clone().run_turn(job));
        }
        reply
    }

    fn stopped(reply: Reply) -> StopSummary {
        match reply {
            Reply::Stopped { stop } => stop,
            other => panic!("esperaba Stopped: {other:?}"),
        }
    }

    async fn until(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "no llega: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn status(hub: &Hub, turn: TurnId) -> TurnStatus {
        hub.await_turn(turn, Duration::from_secs(5))
            .await
            .unwrap()
            .1
    }

    /// #1765: con un turno que tarda en morir, el modo Autónomo ya está apagado, y anulado el
    /// diálogo que hubiera abierto, mientras «Parar» aún espera.
    #[tokio::test]
    async fn stopping_ends_autonomy_before_waiting() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        for all in [false, true] {
            long_turn(&hub, &bot).await;
            let before = hub.autonomy_ends(bot.id);
            let mut stop = Box::pin(hub.stop_and_wait((!all).then_some(bot.id), all));
            assert!(futures_util::poll!(stop.as_mut()).is_pending());
            assert!(hub.autonomy_ends(bot.id) > before, "{all}");
            stop.await.unwrap();
            hub.resume_scheduler();
            until("turno parado", || !hub.bot_has_running_turn(bot.id)).await;
        }
    }

    /// Bot en un turno largo del motor falso, ya en marcha. Devuelve su turno.
    async fn long_turn(hub: &Arc<Hub>, bot: &Bot) -> TurnId {
        let Reply::MessageAccepted { reply_id, .. } = send(hub, bot, "/espera-sordo 30").await
        else {
            panic!("sin turno")
        };
        until("turno en marcha", || hub.bot_has_running_turn(bot.id)).await;
        reply_id
    }

    #[tokio::test]
    async fn exact_stop_cancels_only_its_queued_message() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let running = long_turn(&hub, &bot).await;
        let Reply::MessageAccepted {
            reply_id: queued,
            delivery: Delivery::Queued,
            ..
        } = send(&hub, &bot, "Mensaje externo en cola").await
        else {
            panic!("el segundo mensaje debía quedar en cola");
        };
        let stopped = hub.stop(&StopTarget::Turns(vec![queued]));
        assert_eq!(stopped.turn_ids, vec![queued]);
        assert_eq!(status(&hub, queued).await, TurnStatus::Cancelled);
        assert!(hub.bot_has_running_turn(bot.id));
        assert!(!hub.turn_stopping(running));
        assert!(hub.stop(&StopTarget::Turns(vec![queued])).is_empty());
        assert!(hub.scheduler_paused_since().is_none());
        hub.cancel_turns(None, Some(running)).await.unwrap();
    }

    fn system_texts(hub: &Hub, bot: &Bot) -> Vec<String> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::System)
            .map(|m| m.text)
            .collect()
    }

    #[tokio::test]
    async fn stopping_a_bot_stops_what_it_delegated_in_cascade() {
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinador", &[]);
        let pixel = hub.test_bot("Pixel", &[]);
        let lumi = hub.test_bot("Lumi", &[]);
        let nube = hub.test_bot("Nube", &[]);

        let root = long_turn(&hub, &coordi).await;
        // Nube está con lo suyo (un turno de la persona): no tiene que ver con la cadena.
        let unrelated = long_turn(&hub, &nube).await;
        // Coordinador → Pixel → Lumi, y un encargo a Nube que espera en su cola.
        let to_pixel = hub
            .send_from_bot(&coordi, pixel.id, "/espera-sordo 30".into())
            .unwrap();
        until("Pixel en marcha", || hub.bot_has_running_turn(pixel.id)).await;
        let to_lumi = hub
            .send_from_bot(&pixel, lumi.id, "/espera-sordo 30".into())
            .unwrap();
        until("Lumi en marcha", || hub.bot_has_running_turn(lumi.id)).await;
        let to_nube = hub
            .send_from_bot(&coordi, nube.id, "/say hola".into())
            .unwrap();
        // Lo que la persona deja en la cola del Coordinador se queda.
        let Reply::MessageAccepted {
            reply_id: mine,
            delivery: Delivery::Queued,
            ..
        } = send(&hub, &coordi, "y luego esto").await
        else {
            panic!("esperaba encolado")
        };

        let stop = stopped(send(&hub, &coordi, "/parar").await);
        let mut got = stop.turn_ids.clone();
        got.sort();
        let mut want = vec![root, to_pixel, to_lumi, to_nube];
        want.sort();
        assert_eq!(got, want);
        assert_eq!(stop.bots, vec![coordi.id]);
        assert_eq!((stop.cascaded, stop.dropped, stop.kept), (2, 1, 1));
        // Parar a un bot no pausa las rutinas.
        assert!(!stop.paused && hub.scheduler_paused_since().is_none());
        assert!(
            stop.describe().contains("en cascada, 2 turnos"),
            "{}",
            stop.describe()
        );

        for t in [root, to_pixel, to_lumi, to_nube] {
            assert_eq!(status(&hub, t).await, TurnStatus::Cancelled, "{t}");
        }
        // Nube sigue con lo suyo, y el mensaje de la persona sale cuando el Coordinador acaba.
        assert_eq!(
            hub.await_turn(unrelated, Duration::from_millis(50))
                .await
                .unwrap()
                .1,
            TurnStatus::Running
        );
        until("el mensaje de la persona sale", || {
            lock(&hub.turns)
                .get(&mine)
                .is_some_and(|t| *t.status.borrow() != TurnStatus::Queued)
        })
        .await;
        let TurnStatus::Done { text } = status(&hub, mine).await else {
            panic!("el mensaje de la persona no se atendió")
        };
        assert!(text.contains("y luego esto"), "{text}");

        // Avisos claros, no el de turno sin respuesta.
        let pixel_says = system_texts(&hub, &pixel);
        assert!(
            pixel_says
                .iter()
                .any(|t| t.contains("parado por la persona, en cascada")
                    && t.contains("Coordinador")),
            "{pixel_says:?}"
        );
        let lumi_says = system_texts(&hub, &lumi);
        assert!(
            lumi_says
                .iter()
                .any(|t| t.contains("lo había encargado Pixel")),
            "{lumi_says:?}"
        );
        assert!(
            system_texts(&hub, &coordi)
                .iter()
                .any(|t| t == "Turno de Coordinador parado por la persona."),
        );
        for bot in [&pixel, &lumi, &coordi] {
            assert!(
                !system_texts(&hub, bot)
                    .iter()
                    .any(|t| t.contains("terminó sin respuesta")),
                "{}",
                bot.name
            );
        }
        // Un turno parado ya no encarga nada.
        lock(&hub.turns).get_mut(&unrelated).unwrap().stop = Some(StopCause::Person);
        lock(&hub.turns)
            .get(&unrelated)
            .unwrap()
            .cancel
            .send_replace(true);
        let refused = hub
            .send_from_bot(&nube, pixel.id, "más".into())
            .unwrap_err();
        assert!(refused.1.contains("ha parado tu turno"), "{refused:?}");
        assert_eq!(status(&hub, unrelated).await, TurnStatus::Cancelled);
    }

    #[tokio::test]
    async fn stop_phrases_never_reach_the_engine_and_stop_all_stops_everyone() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[]);
        let lumi = hub.test_bot("Lumi", &[]);
        // Con el bot libre, «para» tampoco es un mensaje: no hay nada que parar.
        let stop = stopped(send(&hub, &pixel, "¡Para!").await);
        assert!(stop.is_empty());
        assert_eq!(stop.describe(), "No había nada en marcha que parar.");
        let a = long_turn(&hub, &pixel).await;
        let b = long_turn(&hub, &lumi).await;
        let stop = stopped(send(&hub, &pixel, "/parar todo").await);
        let mut got = stop.turn_ids.clone();
        got.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(got, want);
        assert_eq!(stop.bots.len(), 2);
        assert!(stop.paused && hub.scheduler_paused_since().is_some());
        assert!(stop.describe().contains("Rutinas y rondas en pausa"));
        // Las rondas no se miran en pausa.
        assert!(hub.run_due_rounds(now_ms() + 86_400_000).await.is_empty());
        // «/reanudar» desde el chat, que tampoco llega al motor.
        let (reply, _) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: pixel.channel_id.unwrap().to_string(),
                text: "/reanudar".into(),
                attachments: vec![],
                mode: SendMode::Queue,
                effort: None,
            })
            .await;
        assert_eq!(reply, Reply::SchedulerResumed { was_paused: true });
        assert!(hub.scheduler_paused_since().is_none());
        assert_eq!(status(&hub, a).await, TurnStatus::Cancelled);
        assert_eq!(status(&hub, b).await, TurnStatus::Cancelled);
        let texts: Vec<String> = hub
            .db(|s| s.recent_messages(pixel.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::Human)
            .map(|m| m.text)
            .collect();
        assert!(!texts.iter().any(|t| t.contains("ara")), "{texts:?}");
        // La petición del protocolo hace lo mismo y espera a que acaben.
        let c = long_turn(&hub, &lumi).await;
        let (reply, _) = hub
            .handle(Request::Stop {
                bot_id: Some(lumi.id),
                all: false,
            })
            .await;
        assert_eq!(stopped(reply).turn_ids, vec![c]);
        assert_eq!(
            hub.await_turn(c, Duration::from_millis(1)).await.unwrap().1,
            TurnStatus::Cancelled
        );
        let (reply, _) = hub
            .handle(Request::Stop {
                bot_id: None,
                all: false,
            })
            .await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
    }

    #[tokio::test]
    async fn a_stopped_task_keeps_its_attempt_quiet_and_can_be_resumed() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let pixel = hub.test_bot("Pixel", &[CAP_WORKER]);
        let task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Arreglar el login".into(),
                description: None,
                state: TaskState::InProgress,
                repo: None,
                issue_number: None,
                assigned_bot_id: Some(pixel.id),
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
        // El Coordinador, en su turno, le encarga la tarea a Pixel (un intento, #310).
        let root = long_turn(&hub, &coordi).await;
        let reply = hub
            .tools
            .call_as(
                &hub,
                &coordi,
                "bot_send",
                json!({"bot": "Pixel", "prompt": "/espera-sordo 30", "task_id": task.id}),
            )
            .await;
        let (text, _) = crate::tools::ok_result(reply);
        assert!(text.contains("Enviado"), "{text}");
        until("Pixel en marcha", || hub.bot_has_running_turn(pixel.id)).await;
        let worker_turn = hub.turn_of(pixel.id).0.unwrap();

        let (reply, _) = hub
            .handle(Request::Stop {
                bot_id: Some(coordi.id),
                all: false,
            })
            .await;
        let stop = stopped(reply);
        assert!(stop.turn_ids.contains(&root) && stop.turn_ids.contains(&worker_turn));
        assert_eq!(stop.tasks, vec![task.id]);
        let t = hub.dbx(|s| s.get_task(task.id)).unwrap().unwrap();
        assert_eq!(t.state, TaskState::Stopped);
        // El intento se cierra como cancelado, sin turno para nadie.
        until("intento cerrado", || {
            hub.list_dispatches(task.id)
                .unwrap()
                .iter()
                .all(|d| d.state == omabot_proto::DispatchState::Cancelled)
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !hub.bot_busy(coordi.id),
            "parar no despierta al Coordinador"
        );
        assert!(
            system_texts(&hub, &coordi)
                .iter()
                .any(|t| t.contains("La persona paró el turno del trabajador")),
        );

        // Retomar: vuelve a en curso y Pixel sigue con un aviso.
        let (reply, after) = hub.handle(Request::ResumeTask { task_id: task.id }).await;
        assert!(matches!(after, After::Nothing));
        let Reply::Task { task: resumed } = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(resumed.state, TaskState::InProgress);
        until("Pixel retoma", || {
            system_texts(&hub, &pixel)
                .iter()
                .any(|t| t.contains("ha retomado la tarea «Arreglar el login»"))
        })
        .await;
        // El turno del aviso va ligado a la tarea, aunque ya haya terminado (#1565).
        assert!(lock(&hub.turns).iter().any(|(id, turn)| {
            *id != worker_turn && turn.bot_id == pixel.id && turn.task_scope == Some(Some(task.id))
        }));
        // Solo se retoma lo que está parado.
        let (reply, _) = hub.handle(Request::ResumeTask { task_id: task.id }).await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
        let _ = hub.stop(&StopTarget::All);
    }

    /// Tarea asignada a `bot`, con su issue si se indica.
    fn assigned(hub: &Hub, bot: &Bot, title: &str, issue: Option<u64>) -> Task {
        hub.create_task(Task {
            id: TaskId::nil(),
            title: title.into(),
            description: None,
            state: TaskState::Pending,
            repo: Some("equipo/proyecto".into()),
            issue_number: issue,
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
        .unwrap()
    }

    fn set_state(hub: &Hub, id: TaskId, state: TaskState) -> Result<Task, Failure> {
        hub.update_task(id, |t| t.state = state)
    }

    /// #1268: un programador retoma una tarea si no tiene otra en marcha, tampoco pasando por
    /// `failed`. Los cambios pedidos en un PR anterior ya convivían con ella y no lo impiden.
    #[tokio::test]
    async fn a_developer_resumes_only_without_another_task_under_way() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[omabot_proto::CAP_DEV]);
        let first = assigned(&hub, &pixel, "Primera", None);
        let second = assigned(&hub, &pixel, "Segunda", None);
        set_state(&hub, second.id, TaskState::Stopped).unwrap();
        let refused = |state| {
            let (code, why) = set_state(&hub, second.id, state).unwrap_err();
            assert_eq!(code, ErrorCode::Conflict);
            assert!(why.starts_with("el bot tiene otra tarea"), "{why}");
            assert!(
                why.contains("«Primera»") && why.contains("Coordinador"),
                "{why}"
            );
        };
        // «Primera» aún no ha empezado, pero ya es suya.
        refused(TaskState::InProgress);
        set_state(&hub, first.id, TaskState::InProgress).unwrap();
        refused(TaskState::InProgress);
        set_state(&hub, second.id, TaskState::Failed).unwrap();
        refused(TaskState::Pending);
        for state in [
            TaskState::PrOpen,
            TaskState::InReview,
            TaskState::ChangesRequested,
        ] {
            set_state(&hub, first.id, state).unwrap();
        }
        set_state(&hub, second.id, TaskState::Pending).unwrap();
        set_state(&hub, second.id, TaskState::InProgress).unwrap();
    }

    #[tokio::test]
    async fn a_developer_already_counted_resumes_with_the_team_limit_reached() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[omabot_proto::CAP_DEV]);
        let first = assigned(&hub, &pixel, "Primera", Some(1));
        for state in [
            TaskState::InProgress,
            TaskState::PrOpen,
            TaskState::InReview,
            TaskState::ChangesRequested,
        ] {
            set_state(&hub, first.id, state).unwrap();
        }
        let second = assigned(&hub, &pixel, "Segunda", Some(2));
        set_state(&hub, second.id, TaskState::Stopped).unwrap();
        let lumi = hub.test_bot("Lumi", &[omabot_proto::CAP_DEV]);
        let waiting = assigned(&hub, &lumi, "Sin plaza", Some(3));
        set_state(&hub, waiting.id, TaskState::Stopped).unwrap();
        // Pixel y estos cubren todas las plazas.
        for n in 1..crate::config::max_dev_bots() {
            let dev = hub.test_bot(&format!("Dev{n}"), &[omabot_proto::CAP_DEV]);
            assigned(&hub, &dev, "Ocupa plaza", None);
        }
        let refused = |state| {
            let (code, why) = set_state(&hub, waiting.id, state).unwrap_err();
            assert_eq!(code, ErrorCode::Conflict);
            assert!(why.starts_with("ya hay"), "{why}");
        };
        refused(TaskState::InProgress);
        set_state(&hub, waiting.id, TaskState::Failed).unwrap();
        refused(TaskState::Pending);
        set_state(&hub, second.id, TaskState::InProgress).unwrap();
    }

    /// El cambio se prepara con una copia de la tarea: si otra operación la cierra o la
    /// reasigna antes de guardarlo, no se reactiva.
    #[tokio::test]
    async fn a_stale_update_never_revives_a_task_changed_meanwhile() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[omabot_proto::CAP_DEV]);
        let lumi = hub.test_bot("Lumi", &[omabot_proto::CAP_DEV]);
        let closed = assigned(&hub, &pixel, "Cerrada", None);
        let moved = assigned(&hub, &pixel, "Reasignada", None);
        let stale = |id, meanwhile: &dyn Fn()| {
            // `change` se ejecuta entre la lectura y el guardado, sin el cerrojo.
            let (code, why) = hub
                .update_task(id, |t| {
                    meanwhile();
                    t.state = TaskState::InProgress;
                })
                .unwrap_err();
            assert_eq!(code, ErrorCode::Conflict);
            assert!(
                why.starts_with("la tarea cambió de estado o de bot"),
                "{why}"
            );
            hub.dbx(|s| s.get_task(id)).unwrap().unwrap()
        };
        let after = stale(closed.id, &|| {
            set_state(&hub, closed.id, TaskState::Cancelled).unwrap();
        });
        assert_eq!(after.state, TaskState::Cancelled);
        let after = stale(moved.id, &|| {
            hub.update_task(moved.id, |t| t.assigned_bot_id = Some(lumi.id))
                .unwrap();
        });
        assert_eq!(after.state, TaskState::Assigned);
        assert_eq!(after.assigned_bot_id, Some(lumi.id));
    }

    #[tokio::test]
    async fn stopping_closes_the_permission_requests_of_the_stopped_turn() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[]);
        let turn = long_turn(&hub, &pixel).await;
        let question = |text: &str, approval: Option<&str>| omabot_proto::Question {
            id: Uuid::now_v7(),
            bot_id: pixel.id,
            channel_id: pixel.channel_id,
            question: text.into(),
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
        };
        let engine = question("¿Puedo ejecutar `rm -r build`?", Some("tool:Bash"));
        let own = question("¿Qué rama uso?", None);
        hub.dbx(|s| s.insert_question(&engine)).unwrap();
        hub.dbx(|s| s.insert_question(&own)).unwrap();
        let (reply, _) = hub
            .handle(Request::Stop {
                bot_id: Some(pixel.id),
                all: false,
            })
            .await;
        let stop = stopped(reply);
        assert_eq!((stop.turn_ids.clone(), stop.permissions), (vec![turn], 1));
        let state = |id| hub.question(id).unwrap().unwrap().state;
        assert_eq!(state(engine.id), QuestionState::Expired);
        // Las preguntas del bot (ask_human) siguen: se pueden responder después.
        assert_eq!(state(own.id), QuestionState::Pending);
    }

    #[tokio::test]
    async fn the_pause_survives_a_restart() {
        let store = omabot_store::Store::open_in_memory().unwrap();
        store.put_setting(PAUSE_SETTING, "1234").unwrap();
        let hub = Hub::for_tests_owned_with(store, |_| {});
        assert_eq!(hub.scheduler_paused_since(), Some(1234));
        let (reply, _) = hub.handle(Request::Status).await;
        let Reply::Status {
            scheduler_paused_since_ms,
            ..
        } = reply
        else {
            panic!("{reply:?}")
        };
        assert_eq!(scheduler_paused_since_ms, Some(1234));
        let (reply, _) = hub.handle(Request::ResumeScheduler).await;
        assert_eq!(reply, Reply::SchedulerResumed { was_paused: true });
    }

    /// Parar en cascada con `codex-app` (#409): el turno encargado se corta con
    /// `turn/interrupt` y el servidor no se queda vivo.
    #[tokio::test]
    async fn the_cascade_interrupts_a_codex_app_turn() {
        let dir = tempfile::tempdir().unwrap();
        let dir_s = dir.path().canonicalize().unwrap().display().to_string();
        assert!(!dir_s.contains('\''));
        // El doble del app-server de las pruebas de los motores: este turno siempre espera a
        // que lo corten, y apunta en `dir` lo que pasa.
        let script = include_str!("../../../omabot-engines/tests/fixtures/codex-app-doble.sh")
            .replace(
                "*'\"text\":\"cancelar\"'*)",
                "*'\"method\":\"turn/start\"'*)",
            )
            .replace("> pid", &format!("> '{dir_s}/pid'"))
            .replace(": > interrumpido", &format!(": > '{dir_s}/interrumpido'"))
            .replace(">> peticiones", &format!(">> '{dir_s}/peticiones'"));
        // El caso de cancelar tiene que ir antes que los demás: se pone el primero.
        let start = script
            .find("case \"$l\" in\n    *'\"text\":\"normal\"'*)")
            .unwrap();
        let cancel_at = script.find("    *'\"method\":\"turn/start\"'*)\n").unwrap();
        let cancel_end = script[cancel_at..].find(";;\n").unwrap() + cancel_at + 3;
        let cancel = script[cancel_at..cancel_end].to_owned();
        let mut script = script.replacen(&cancel, "", 1);
        let head = "case \"$l\" in\n";
        script.insert_str(start + head.len(), &cancel);
        let program = dir.path().join("codex-app-doble");
        crate::test_scripts::write_executable(&program, &script);

        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinador", &[]);
        let codex = hub.test_bot("Códice", &[]);
        lock(&hub.engines).insert(
            codex.id,
            Arc::new(omabot_engines::CodexAppEngine::new(
                omabot_engines::CodexAppConfig {
                    program,
                    ..Default::default()
                },
            )),
        );
        let root = long_turn(&hub, &coordi).await;
        let to_codex = hub
            .send_from_bot(&coordi, codex.id, "Revisa el módulo.".into())
            .unwrap();
        let pid = dir.path().join("pid");
        until("el app-server en el turno", || pid.exists()).await;

        let stop = stopped(send(&hub, &coordi, "/parar").await);
        assert!(stop.turn_ids.contains(&root) && stop.turn_ids.contains(&to_codex));
        assert_eq!(stop.cascaded, 1);
        assert_eq!(status(&hub, to_codex).await, TurnStatus::Cancelled);
        until("turn/interrupt", || {
            dir.path().join("interrumpido").exists()
        })
        .await;
        let pid = std::fs::read_to_string(&pid).unwrap();
        until("el app-server se cierra", || {
            !std::path::Path::new(&format!("/proc/{}", pid.trim())).exists()
        })
        .await;
        assert!(
            system_texts(&hub, &codex)
                .iter()
                .any(|t| t.contains("en cascada")),
            "{:?}",
            system_texts(&hub, &codex)
        );
    }
}
