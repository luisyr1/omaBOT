//! Apagado limpio y reanudación al arrancar (#25).
//!
//! - **Apagado.** Los turnos dormidos por el límite de uso no se esperan: se cortan enseguida
//!   y su espera queda marcada para retomarla al arrancar. Con SIGTERM o Ctrl-C el daemon entra en *drenaje*: no empieza turnos nuevos
//!   (los que estaban en cola y los que lleguen se cancelan sin lanzar el motor, y los avisos de
//!   sistema se dejan sin turno), espera a que terminen los que están en marcha hasta
//!   `OMABOT_SHUTDOWN_GRACE_SECS` y, al agotarse el plazo, cancela el resto y espera a que mueran
//!   sus procesos ([`Hub::shutdown`]). Mientras tanto sigue atendiendo el socket: las
//!   herramientas de los bots (`omabotd mcp`) hablan por él.
//! - **Arranque.** Nada de lo que estaba en marcha sigue vivo, así que se cierra o se reencola
//!   con un motivo, nunca en silencio:
//!   - intentos abiertos (`running`, #310) → `cancelled`, que no cuenta para el cortacircuitos;
//!   - tareas `in_progress` → `assigned` (reintento) o `failed`, según
//!     `OMABOT_INTERRUPTED_TASKS`;
//!   - ejecuciones de rutinas en marcha → `interrupted` (#145);
//!   - turnos dormidos hasta el reinicio del límite de uso del motor (#39) → **siguen
//!     esperando**: a la hora prevista, el bot retoma el turno en la misma sesión con un aviso
//!     de sistema en el mismo canal. Su tarea y su intento abierto se quedan como estaban. Los de
//!     una rutina no se retoman (su ejecución queda `interrupted`). La
//!     espera se reconoce por su entrada en la línea de tiempo (`engine_usage_limit`, con la
//!     espera prevista en `duration_ms`), sin resultado o con la marca del apagado;
//!   - peticiones de permiso pendientes, del motor (`tool:…`, #70) o de una herramienta de
//!     omaBOT por una regla `ask` (#69) → caducadas con su respuesta segura: la llamada que
//!     esperaba ya no existe. Las demás preguntas siguen abiertas; si se
//!     responden, el bot recibe la respuesta en un turno nuevo.
//!
//!   Cada cambio va a la línea de tiempo del bot y de la tarea, y el Coordinador (el bot
//!   principal) recibe **un solo** aviso de sistema con la lista, al empezar a servir.
//!
//! Lo que vive solo en memoria (contador del bucle del programador, concesiones «permitir para
//! esta sesión», estados de las mascotas) empieza de cero.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use omabot_proto::{
    Author, BotId, BotState, ChannelId, DispatchKind, DispatchState, Event, Message, QuestionState,
    Task, TaskState, TimelineEntry, TimelineItem, now_ms,
};

use super::{Hub, TurnId, TurnJob, TurnStatus, USAGE_LIMIT_TOOL, lock};
use crate::config::InterruptedTasks;
use crate::tools::engine_approval::ACTION_PREFIX as ENGINE_ACTION;

/// Resultado con el que se marca, al apagar, la espera al límite de uso de un turno dormido:
/// el siguiente arranque la retoma.
pub(super) const USAGE_WAIT_SHUTDOWN: &str =
    "omaBOT se apagó durante la espera: se retoma al arrancar.";
pub(super) const USAGE_WAIT_NOTICES: &str =
    "Lote de avisos en espera. Si se interrumpe, requiere reintento manual.";
const LEGACY_WAIT_NOTICES: &str = "Se retoma el lote de avisos al vencer la espera de cuota.";
/// Resultado de la espera de un turno de rutina cortada por un reinicio: no se retoma.
const USAGE_WAIT_ROUTINE: &str =
    "No se retoma tras el reinicio: era el turno de una rutina (su ejecución queda interrupted).";
/// Resultado de una espera ya retomada tras un reinicio (no se vuelve a retomar).
const USAGE_WAIT_RESUMED: &str = "Retomada tras el reinicio de omaBOT.";
/// Aviso con el que el bot retoma un turno dormido que cortó un reinicio.
const USAGE_RESUME_NOTICE: &str = "(Aviso de omaBOT: se agotó el límite de uso del motor a \
     mitad de tu turno anterior y omaBOT se reinició mientras esperabas. El límite ya se ha \
     reiniciado: continúa donde lo dejaste.)";

/// Largo máximo de un título o pregunta citados en el aviso.
const MAX_QUOTE: usize = 120;

/// Lo recuperado al arrancar, pendiente de avisar al Coordinador.
pub(super) struct Recovery {
    /// Aviso para el Coordinador.
    notice: String,
    /// Tareas que han pasado a `failed`: se les quita `en-curso` en la forja.
    failed: Vec<Task>,
    /// Turnos dormidos por el límite de uso que se retoman a su hora.
    resumes: Vec<UsageResume>,
}

/// Espera al límite de uso que cortó un reinicio (#25, #39).
#[derive(Debug, Clone)]
pub(super) struct UsageResume {
    bot_id: BotId,
    channel_id: ChannelId,
    /// Cuándo se retoma (hora del reinicio del límite, con su margen).
    at_ms: i64,
    /// Entrada de la espera en la línea de tiempo.
    entry: TimelineEntry,
}

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_QUOTE {
        return text.to_owned();
    }
    let cut: String = text.chars().take(MAX_QUOTE - 1).collect();
    format!("{cut}…")
}

impl Hub {
    fn sleeping_scope_key(bot: BotId) -> String {
        format!("sleeping-task-scope:{bot}")
    }

    pub(super) fn save_sleeping_task_scope(
        &self,
        bot: BotId,
        turn: TurnId,
    ) -> omabot_store::Result<()> {
        let task = self.bound_turn_task(turn).flatten();
        let value = serde_json::to_string(&(turn, task))?;
        self.db(|s| s.put_setting(&Self::sleeping_scope_key(bot), &value))
    }

    fn recovered_task_scope(
        &self,
        bot: BotId,
        entry: &TimelineEntry,
    ) -> Option<omabot_proto::TaskId> {
        let turn = entry.turn_id?;
        if let Some((saved_turn, task)) = self
            .db(|s| s.get_setting(&Self::sleeping_scope_key(bot)))
            .ok()?
            .and_then(|value| {
                serde_json::from_str::<(TurnId, Option<omabot_proto::TaskId>)>(&value).ok()
            })
            && saved_turn == turn
        {
            return task;
        }
        // Una espera anterior a este cambio solo acredita la tarea si el intento
        // persistido identifica el mismo turno, no por el último worktree activo.
        self.open_dispatch(bot)
            .filter(|d| d.kind == DispatchKind::Work && d.turn_id == Some(turn))
            .map(|d| d.task_id)
    }

    // ───────────────────────────── Apagado ─────────────────────────────

    /// Plazo de gracia del apagado (`OMABOT_SHUTDOWN_GRACE_SECS`).
    pub(crate) fn shutdown_grace(&self) -> Duration {
        self.config.shutdown_grace
    }

    /// ¿Se está apagando el daemon? Entonces no empieza turnos nuevos.
    pub(crate) fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Relaxed)
    }

    /// Empieza el apagado: no se lanzan más turnos y los que estaban en cola se cancelan. Luego
    /// espera, como mucho `grace`, a que terminen los que están en marcha. Devuelve si han
    /// terminado todos (si no, [`Hub::shutdown`] cancela el resto).
    pub(crate) async fn drain(&self, grace: Duration) -> bool {
        self.draining.store(true, Ordering::Relaxed);
        self.stop_turn_readmission();
        let queued = self.request_cancel(|_, t| *t.status.borrow() == TurnStatus::Queued);
        if !queued.is_empty() {
            tracing::info!(turnos = queued.len(), "apagado: turnos en cola cancelados");
        }
        // Los dormidos por el límite de uso no se esperan: su espera se retoma al arrancar.
        let sleeping: Vec<TurnId> = {
            let mut map = lock(&self.sleeping);
            map.values_mut().for_each(|cut| *cut = true);
            map.keys().copied().collect()
        };
        let sleeping = self.request_cancel(|id, _| sleeping.contains(&id));
        if !sleeping.is_empty() {
            tracing::info!(
                turnos = sleeping.len(),
                "apagado: turnos dormidos por el límite de uso; se retoman al arrancar"
            );
        }
        let deadline = Instant::now() + grace;
        let mut announced = false;
        loop {
            // Los turnos que se den de alta mientras tanto se cancelan solos al empezar.
            let ids: Vec<TurnId> = lock(&self.turns)
                .iter()
                .filter(|(_, t)| !t.status.borrow().is_finished())
                .map(|(id, _)| *id)
                .collect();
            if ids.is_empty() {
                if announced {
                    tracing::info!("apagado: los turnos en curso han terminado");
                }
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                if !grace.is_zero() {
                    tracing::warn!(
                        turnos = ids.len(),
                        "apagado: se agota el plazo de gracia; se cancelan los turnos en curso"
                    );
                }
                return false;
            }
            if !announced {
                tracing::info!(
                    turnos = ids.len(),
                    plazo_s = left.as_secs(),
                    "apagado: esperando a que terminen los turnos en curso"
                );
                announced = true;
            }
            self.wait_all(&ids, left).await;
        }
    }

    // ───────────────────────────── Arranque ─────────────────────────────

    /// Al arrancar (desde `Hub::new`): cierra o reencola lo que se quedó a medias y prepara el
    /// aviso para el Coordinador ([`Hub::announce_recovery`]).
    pub(super) fn recover_interrupted(&self) {
        let now = now_ms();
        let mut interrupted: Vec<String> = Vec::new();
        let mut requeued: Vec<String> = Vec::new();
        let mut failed: Vec<Task> = Vec::new();

        // Ejecuciones de rutinas en marcha (#145).
        let runs = self
            .db(|s| s.interrupt_routine_runs(now))
            .unwrap_or_else(|e| {
                tracing::warn!("arranque: no se pudieron cerrar las ejecuciones de rutinas: {e}");
                Vec::new()
            });
        let routine_turns: Vec<TurnId> = runs.iter().filter_map(|r| r.turn_id).collect();
        for run in runs {
            let name = self
                .db(|s| s.get_routine(run.routine_id))
                .ok()
                .flatten()
                .map(|r| clip(&r.name))
                .unwrap_or_default();
            let bot = self.bot_name(run.bot_id);
            self.record_error(
                Some(run.bot_id),
                run.turn_id,
                None,
                &format!("Reinicio del daemon: la ejecución de la rutina «{name}» se interrumpió."),
            );
            interrupted.push(format!(
                "Ejecución de la rutina «{name}» de {bot}: interrumpida (se lanzará en su \
                 próxima hora o suceso)."
            ));
        }

        // Rondas en marcha (#219): no se retoman, se descartan (ya habrá otra).
        self.drop_interrupted_rounds();
        self.drop_interrupted_tidies();

        // Turnos dormidos por el límite de uso: siguen esperando y se retoman a su hora. Sus
        // bots conservan la tarea y el intento abierto. Los de una rutina no: su ejecución ya
        // queda `interrupted` y la rutina vuelve a dispararse a su hora (si se borró, nada).
        let resumes = self.usage_waits_to_resume(now, &routine_turns);
        self.report_interrupted_notices();
        let resuming: Vec<BotId> = resumes.iter().map(|r| r.bot_id).collect();
        for r in &resumes {
            let at = jiff::Timestamp::from_millisecond(r.at_ms)
                .ok()
                .map(|t| {
                    t.to_zoned_datetime(jiff::tz::TimeZone::system())
                        .strftime(" a las %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            requeued.push(format!(
                "Turno de {} dormido por el límite de uso del motor: sigue esperando y lo retoma \
                 solo{at}, en la misma sesión. Su tarea y su intento siguen como estaban.",
                self.bot_name(r.bot_id)
            ));
        }

        // Intentos abiertos: su trabajador ya no está en ningún turno.
        let open = self.db(|s| s.open_dispatches()).unwrap_or_else(|e| {
            tracing::warn!("arranque: no se pudieron leer los intentos abiertos: {e}");
            Vec::new()
        });
        for d in open.into_iter().filter(|d| !resuming.contains(&d.bot_id)) {
            let why = "El daemon se reinició antes de que el trabajador informara. No cuenta como \
                       fallo.";
            if self
                .close_dispatch(&d, DispatchState::Cancelled, Some(why), None, None)
                .is_none()
            {
                continue;
            }
            let title = self
                .db(|s| s.get_task(d.task_id))
                .ok()
                .flatten()
                .map(|t| clip(&t.title))
                .unwrap_or_default();
            // Uno de revisión (#51) igual: se cancela y la tarea se queda como estaba
            // (`in_review`); el Coordinador decide si vuelve a encargarla.
            let what = match d.kind {
                DispatchKind::Review => format!(
                    "Revisión (intento {}) de la tarea «{title}» ({}) de {}: cancelada sin \
                     publicar ni informar; vuelve a encargarla si hace falta.",
                    d.attempt,
                    d.task_id,
                    self.bot_name(d.bot_id)
                ),
                DispatchKind::Work => format!(
                    "Intento {} de la tarea «{title}» ({}) de {}: cancelado sin informe.",
                    d.attempt,
                    d.task_id,
                    self.bot_name(d.bot_id)
                ),
            };
            interrupted.push(what);
        }

        // Tareas en curso: el turno que las movía ha muerto.
        let tasks = self
            .db(|s| s.list_tasks(Some(TaskState::InProgress), None))
            .unwrap_or_else(|e| {
                tracing::warn!("arranque: no se pudieron leer las tareas en curso: {e}");
                Vec::new()
            });
        let mode = self.config.interrupted_tasks;
        for t in tasks
            .into_iter()
            .filter(|t| t.assigned_bot_id.is_none_or(|b| !resuming.contains(&b)))
        {
            let to = match mode {
                InterruptedTasks::Retry => TaskState::Assigned,
                InterruptedTasks::Fail => TaskState::Failed,
            };
            let who = t
                .assigned_bot_id
                .map(|b| self.bot_name(b))
                .unwrap_or_else(|| "nadie".into());
            let reason = match mode {
                InterruptedTasks::Retry => format!(
                    "Reinicio del daemon: la tarea estaba en curso y su turno se interrumpió. \
                     Vuelve a {} para reintentarla.",
                    to.as_str()
                ),
                InterruptedTasks::Fail => format!(
                    "Reinicio del daemon: la tarea estaba en curso y su turno se interrumpió. \
                     Pasa a {} (OMABOT_INTERRUPTED_TASKS=fail); el worktree se conserva.",
                    to.as_str()
                ),
            };
            // El motivo va a la línea de tiempo antes que el cambio de estado.
            if let Some(bot) = t.assigned_bot_id {
                self.record_error(Some(bot), None, Some(t.id), &reason);
            }
            match self.update_task(t.id, |t| t.state = to) {
                Ok(task) => {
                    let line = format!(
                        "Tarea «{}» ({}) de {who}: estaba in_progress y pasa a {}.",
                        clip(&task.title),
                        task.id,
                        to.as_str()
                    );
                    match mode {
                        InterruptedTasks::Retry => requeued.push(line),
                        InterruptedTasks::Fail => {
                            interrupted.push(line);
                            failed.push(task);
                        }
                    }
                }
                Err((_, e)) => {
                    tracing::warn!(task = %t.id, "arranque: no se pudo reencolar la tarea: {e}");
                    interrupted.push(format!(
                        "Tarea «{}» ({}) de {who}: sigue in_progress sin turno (no se pudo \
                         cambiar: {e}).",
                        clip(&t.title),
                        t.id
                    ));
                }
            }
        }

        // Peticiones de permiso del motor: el proceso que esperaba la respuesta ha muerto.
        let questions = self.db(|s| s.list_questions(true)).unwrap_or_default();
        let mut still_open = 0usize;
        for q in questions
            .into_iter()
            .filter(|q| q.state == QuestionState::Pending)
        {
            // Permiso del motor (`tool:…`, con o sin regla `ask`, #70, #69) o de una herramienta
            // de omaBOT por una regla `ask` (#69): la llamada que esperaba ha muerto con su
            // turno. Las preguntas de los bots (`ask_human`, `ask_coordinator`) siguen.
            let engine = q
                .approval
                .as_ref()
                .is_some_and(|a| a.action.starts_with(ENGINE_ACTION));
            let rule = q
                .approval
                .as_ref()
                .is_some_and(|a| !q.grantable && self.tools.has_tool(&a.action));
            let handoff = q
                .approval
                .as_ref()
                .is_some_and(|a| a.action == crate::tools::browser::HANDOFF_QUESTION);
            if !engine && !rule && !handoff {
                still_open += 1;
                continue;
            }
            match self.mark_expired(q.id, now) {
                Ok(Some(q)) => {
                    let bot = self.bot_name(q.bot_id);
                    self.record_error(
                        Some(q.bot_id),
                        None,
                        None,
                        &format!(
                            "Reinicio del daemon: la petición de permiso «{}» caduca sin \
                             respuesta; su turno se interrumpió.",
                            clip(&q.question)
                        ),
                    );
                    interrupted.push(format!(
                        "Petición de permiso de {bot} «{}»: caducada (su turno se interrumpió).",
                        clip(&q.question)
                    ));
                }
                Ok(None) => {}
                Err((_, e)) => tracing::warn!(question = %q.id, "arranque: {e}"),
            }
        }

        if interrupted.is_empty() && requeued.is_empty() {
            return;
        }
        tracing::info!(
            interrumpido = interrupted.len(),
            reencolado = requeued.len(),
            "arranque: recuperado lo que quedó a medias"
        );
        let mut notice = String::from(
            "omaBOT se ha reiniciado mientras había trabajo a medias. Ningún turno sigue vivo y \
             nada se ha relanzado solo.",
        );
        if !interrupted.is_empty() {
            notice.push_str("\n\nInterrumpido:\n");
            for line in &interrupted {
                notice.push_str(&format!("- {line}\n"));
            }
        }
        if !requeued.is_empty() {
            notice.push_str("\nListo para reanudar:\n");
            for line in &requeued {
                notice.push_str(&format!("- {line}\n"));
            }
        }
        if still_open > 0 {
            notice.push_str(&format!(
                "\nSiguen abiertas {still_open} preguntas de los bots: si se responden, el bot \
                 recibe la respuesta en un turno nuevo.\n"
            ));
        }
        notice.push_str(
            "\nDecide qué hacer: vuelve a encargar las tareas (bot_send con task_id, que abre un \
             intento nuevo), reasígnalas o déjalas. Los worktrees se conservan.",
        );
        *lock(&self.recovery) = Some(Recovery {
            notice,
            failed,
            resumes,
        });
    }

    /// Esperas al límite de uso que se quedaron a medias: la última de cada turno, sin
    /// resultado (el daemon murió mientras dormía) o con la marca del apagado, de un turno que
    /// no llegó a responder ni a fallar.
    fn usage_waits_to_resume(&self, now: i64, routine_turns: &[TurnId]) -> Vec<UsageResume> {
        let window = self.config.usage_limit.max_wait + Duration::from_secs(3600);
        let since = now - window.as_millis() as i64;
        let entries = self
            .db(|s| s.timeline_tool_since(USAGE_LIMIT_TOOL, since))
            .unwrap_or_else(|e| {
                tracing::warn!("arranque: no se pudieron leer las esperas al límite de uso: {e}");
                Vec::new()
            });
        // La última espera de cada turno.
        let mut last: Vec<TimelineEntry> = Vec::new();
        for e in entries {
            last.retain(|x| x.turn_id != e.turn_id);
            last.push(e);
        }
        let mut out = Vec::new();
        for entry in last {
            let TimelineItem::Tool {
                result,
                duration_ms,
                ..
            } = &entry.item
            else {
                continue;
            };
            let (Some(turn), Some(bot_id)) = (entry.turn_id, entry.bot_id) else {
                continue;
            };
            // No sobrescribir una cancelación ya persistida. El arranque necesita
            // distinguirla de una interrupción aunque quede una reserva.
            if !matches!(
                result.as_deref(),
                None | Some(USAGE_WAIT_SHUTDOWN | USAGE_WAIT_NOTICES | LEGACY_WAIT_NOTICES)
            ) {
                continue;
            }
            // Un lote reservado solo vuelve por «Reintentar», incluso tras una caída
            // entre la reserva y la escritura del resultado de la espera.
            if matches!(
                result.as_deref(),
                Some(USAGE_WAIT_NOTICES | LEGACY_WAIT_NOTICES)
            ) || !self.sleeping_notice_ids(bot_id, turn).is_empty()
            {
                self.settle_usage_wait(&entry, "Lote interrumpido. Sin reanudación automática.");
                continue;
            }
            if routine_turns.contains(&turn) {
                self.settle_usage_wait(&entry, USAGE_WAIT_ROUTINE);
                continue;
            }
            // Respondió (su respuesta lleva el id del turno) o falló: nada que retomar.
            if self.db(|s| s.get_message(turn)).ok().flatten().is_some() {
                continue;
            }
            let of_turn = self.db(|s| s.timeline_of_turn(turn)).unwrap_or_default();
            if of_turn
                .iter()
                .any(|e| matches!(e.item, TimelineItem::Error { .. }))
            {
                continue;
            }
            // El canal del turno: el del mensaje que lo lanzó.
            let channel_id = of_turn.iter().find_map(|e| match &e.item {
                TimelineItem::Message {
                    message_id,
                    channel_id,
                    ..
                } if *message_id != turn => Some(*channel_id),
                _ => None,
            });
            let Some(channel_id) = channel_id else {
                continue;
            };
            if self.db(|s| s.get_bot(bot_id)).ok().flatten().is_none() {
                continue;
            }
            let at_ms = entry.ts_ms + duration_ms.unwrap_or(0) as i64;
            out.push(UsageResume {
                bot_id,
                channel_id,
                at_ms,
                entry,
            });
        }
        out
    }

    /// Retoma un turno dormido que cortó un reinicio: aviso de sistema en su canal y turno.
    fn resume_usage_wait(self: &Arc<Self>, r: &UsageResume) {
        let bot = self.db(|s| s.get_bot(r.bot_id)).ok().flatten();
        let channel = self
            .db(|s| s.find_channel(&r.channel_id.to_string()))
            .ok()
            .flatten();
        let (Some(bot), Some(channel)) = (bot, channel) else {
            tracing::warn!(bot = %r.bot_id, "no se pudo retomar el turno dormido: sin bot o canal");
            self.settle_usage_wait(&r.entry, "No se retomó: el bot o el canal ya no existen.");
            return;
        };
        let prompt = Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text: USAGE_RESUME_NOTICE.to_owned(),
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
        if let Err(e) = self.db(|s| s.insert_message(&prompt)) {
            tracing::warn!(bot = %bot.id, "no se pudo retomar el turno dormido: {e}");
            return;
        }
        self.settle_usage_wait(&r.entry, USAGE_WAIT_RESUMED);
        let reply_id = self.new_turn(bot.id);
        // Sigue con lo que el turno cortado había leído (#1665).
        if let Some(old) = r.entry.turn_id {
            self.restore_reading(old, reply_id);
        }
        self.bind_turn_task(reply_id, self.recovered_task_scope(bot.id, &r.entry));
        self.emit(Event::MessageCreated {
            message: prompt.clone(),
        });
        tracing::info!(bot = %bot.id, turn = %reply_id, "turno dormido retomado tras el reinicio");
        let job = Box::new(TurnJob {
            bot,
            channel,
            prompt,
            reply_id,
            origin: omabot_proto::TurnOrigin::Resume,
        });
        let hub = self.clone();
        tokio::spawn(async move {
            hub.run_turn(job).await;
        });
    }

    /// Al empezar a servir: avisa al Coordinador (el bot principal) de lo recuperado al
    /// arrancar, una sola vez. Lanza su turno según `OMABOT_NOTICE_TURNS`.
    pub(crate) fn announce_recovery(self: &Arc<Self>) {
        self.resume_kept_notices();
        let Some(recovery) = lock(&self.recovery).take() else {
            return;
        };
        for task in &recovery.failed {
            self.release_issue_label(task);
        }
        for r in recovery.resumes {
            self.set_state(r.bot_id, BotState::Sleeping);
            let hub = self.clone();
            let left = Duration::from_millis((r.at_ms - now_ms()).max(0) as u64);
            let deadline = tokio::time::Instant::now() + left;
            tokio::spawn(async move {
                // Como en el turno dormido: el equipo se mantiene despierto solo los últimos
                // minutos antes del reinicio (#386).
                let (_, awake) = crate::awake::split_wait(left);
                tokio::time::sleep_until(deadline - awake).await;
                let _awake = hub
                    .awake
                    .hold_for(crate::awake::Work::Turn, Some(r.bot_id), None);
                tokio::time::sleep_until(deadline).await;
                // Apagándose: la espera sigue marcada y la retoma el siguiente arranque.
                let _admission = hub.update.wait().await;
                if !hub.is_draining() {
                    hub.resume_usage_wait(&r);
                }
            });
        }
        let front = match self.db(|s| s.front_bot()) {
            Ok(Some(b)) => b,
            Ok(None) => {
                tracing::warn!("arranque: no hay bot principal al que avisar de lo recuperado");
                return;
            }
            Err(e) => {
                tracing::warn!("arranque: no se pudo leer el bot principal: {e}");
                return;
            }
        };
        if let Err(e) = self.notify_bot(&front, recovery.notice) {
            tracing::warn!(bot = %front.id, "arranque: no se pudo avisar de lo recuperado: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{
        Approval, Author, CAP_WORKER, Dispatch, Question, QuestionAudience, TaskId, TimelineItem,
        Urgency,
    };
    use uuid::Uuid;

    fn task(title: &str, bot: omabot_proto::BotId) -> Task {
        Task {
            id: TaskId::nil(),
            title: title.into(),
            description: None,
            state: TaskState::Pending,
            repo: None,
            issue_number: None,
            assigned_bot_id: Some(bot),
            worktree_path: None,
            branch: None,
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            waiting_for_check: None,
            note: None,
        }
    }

    fn system_messages(hub: &Hub, bot: &omabot_proto::Bot) -> Vec<String> {
        let channel = bot.channel_id.expect("canal").to_string();
        hub.db(|s| {
            let ch = s.find_channel(&channel)?.expect("canal");
            s.recent_messages(ch.id, 200)
        })
        .unwrap()
        .into_iter()
        .filter(|m| m.author == Author::System)
        .map(|m| m.text)
        .collect()
    }

    /// Primer arranque: Coordi, un trabajador con una tarea en curso y su intento abierto, y
    /// una petición de permiso del motor pendiente. El daemon «muere» sin cerrar nada.
    fn first_run(dir: &std::path::Path) -> (TaskId, Uuid, omabot_proto::QuestionId) {
        first_run_with_notice(dir, false)
    }

    fn first_run_with_notice(
        dir: &std::path::Path,
        pending: bool,
    ) -> (TaskId, Uuid, omabot_proto::QuestionId) {
        let store = omabot_store::Store::open(dir).unwrap();
        let hub = Hub::for_tests_in(dir.to_path_buf(), store);
        let coordi = hub.test_front();
        let worker = hub.test_bot("Pixel", &[CAP_WORKER]);
        let t = hub
            .create_task(task("Arreglar el login", worker.id))
            .unwrap();
        hub.update_task(t.id, |t| t.state = TaskState::Assigned)
            .unwrap();
        hub.update_task(t.id, |t| t.state = TaskState::InProgress)
            .unwrap();
        let d = Dispatch {
            id: Uuid::now_v7(),
            task_id: t.id,
            bot_id: worker.id,
            dispatched_by: Some(coordi.id),
            kind: DispatchKind::Work,
            attempt: 1,
            state: DispatchState::Running,
            summary: None,
            next: None,
            turn_id: None,
            reminded: false,
            started_at_ms: now_ms(),
            ended_at_ms: None,
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        hub.db(|s| s.insert_dispatch(&d)).unwrap();
        let q = Question {
            id: Uuid::now_v7(),
            bot_id: worker.id,
            channel_id: None,
            question: "¿Puedo ejecutar cargo test?".into(),
            options: vec!["Sí".into(), "No".into()],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now_ms(),
            answered_at_ms: None,
            expires_at_ms: Some(now_ms() + 600_000),
            on_expiry: Some("No".into()),
            approval: Some(Approval {
                action: format!("{ENGINE_ACTION}bash"),
                scope: "cargo test".into(),
            }),
            grantable: true,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        hub.db(|s| s.insert_question(&q)).unwrap();
        if pending {
            let notice = super::super::notices::Notice::new("trabajo pendiente".into())
                .wakes(true)
                .scope(Some(Some(t.id)));
            hub.seed_legacy_notice(&worker, notice);
        }
        // El primer arranque no tenía trabajo interrumpido.
        assert!(lock(&hub.recovery).is_none());
        (t.id, d.id, q.id)
    }

    #[tokio::test]
    async fn restart_cancels_an_open_review_and_leaves_the_task_in_review() {
        // Antes y fuera de los hubs: sobrevive a los dos y se borra también si falla (#455).
        let tmp = Hub::test_tempdir("omabot-restart-");
        let dir = tmp.path().to_path_buf();
        let (task_id, review_id) = {
            let store = omabot_store::Store::open(&dir).unwrap();
            let hub = Hub::for_tests_in(dir.clone(), store);
            let coordi = hub.test_front();
            let dev = hub.test_bot("Pixel", &[CAP_WORKER]);
            let revi = hub.test_bot("Revi", &[omabot_proto::CAP_REVIEW]);
            let t = hub.create_task(task("Saludo", dev.id)).unwrap();
            for st in [
                TaskState::Assigned,
                TaskState::InProgress,
                TaskState::PrOpen,
                TaskState::InReview,
            ] {
                hub.update_task(t.id, |t| t.state = st).unwrap();
            }
            let d = Dispatch {
                id: Uuid::now_v7(),
                task_id: t.id,
                bot_id: revi.id,
                dispatched_by: Some(coordi.id),
                kind: DispatchKind::Review,
                attempt: 1,
                state: DispatchState::Running,
                summary: None,
                next: None,
                turn_id: None,
                reminded: false,
                started_at_ms: now_ms(),
                ended_at_ms: None,
                report_schema: None,
                result: None,
                schema_errors: Vec::new(),
            };
            hub.db(|s| s.insert_dispatch(&d)).unwrap();
            (t.id, d.id)
        };

        let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
        let d = hub.db(|s| s.get_dispatch(review_id)).unwrap().unwrap();
        assert_eq!(
            (d.kind, d.state),
            (DispatchKind::Review, DispatchState::Cancelled)
        );
        assert!(d.summary.as_deref().unwrap().contains("reinició"));
        // Ni cuenta como fallo ni mueve la tarea: sigue en revisión, sin intentos abiertos.
        assert_eq!(hub.db(|s| s.dispatch_failures(task_id)).unwrap(), 0);
        let t = hub.db(|s| s.get_task(task_id)).unwrap().unwrap();
        assert_eq!(t.state, TaskState::InReview);
        assert!(
            hub.db(|s| s.open_dispatches_of_task(task_id))
                .unwrap()
                .is_empty()
        );
        let report = lock(&hub.recovery)
            .as_ref()
            .map(|r| r.notice.clone())
            .unwrap_or_default();
        assert!(report.contains("Revisión (intento 1)"), "{report}");
    }

    #[tokio::test]
    async fn restart_resumes_notices_alongside_interrupted_work() {
        let tmp = Hub::test_tempdir("omabot-restart-");
        let dir = tmp.path();
        let (task_id, _, _) = first_run_with_notice(dir, true);
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        let worker = hub
            .db(|s| s.get_task(task_id))
            .unwrap()
            .unwrap()
            .assigned_bot_id
            .unwrap();
        let bot = hub.db(|s| s.get_bot(worker)).unwrap().unwrap();
        assert!(lock(&hub.recovery).is_some());
        hub.announce_recovery();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !hub
                .db(|s| s.recent_messages(bot.channel_id.unwrap(), 10))
                .unwrap()
                .iter()
                .any(|m| {
                    m.author == Author::Bot { bot_id: worker }
                        && m.text.contains("trabajo pendiente")
                })
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn restart_requeues_the_task_closes_the_attempt_and_tells_the_coordinator_once() {
        // Antes y fuera de los hubs: sobrevive a los dos y se borra también si falla (#455).
        let tmp = Hub::test_tempdir("omabot-restart-");
        let dir = tmp.path().to_path_buf();
        let (task_id, dispatch_id, question_id) = first_run(&dir);

        let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
        let t = hub.db(|s| s.get_task(task_id)).unwrap().unwrap();
        assert_eq!(t.state, TaskState::Assigned);
        let d = hub.db(|s| s.get_dispatch(dispatch_id)).unwrap().unwrap();
        assert_eq!(d.state, DispatchState::Cancelled);
        assert!(d.summary.as_deref().unwrap().contains("reinició"));
        // Cancelado por el reinicio no cuenta para el cortacircuitos.
        assert_eq!(hub.db(|s| s.dispatch_failures(task_id)).unwrap(), 0);
        let q = hub.db(|s| s.get_question(question_id)).unwrap().unwrap();
        assert_eq!(q.state, QuestionState::Expired);
        assert_eq!(q.answer.as_deref(), Some("No"));

        // Línea de tiempo de la tarea: el motivo, el cambio de estado y el intento cerrado.
        let entries = hub
            .db(|s| s.task_timeline(task_id, None, 100))
            .unwrap()
            .0
            .into_iter()
            .map(|e| e.item)
            .collect::<Vec<_>>();
        assert!(
            entries.iter().any(
                |i| matches!(i, TimelineItem::Error { message } if message.contains("Reinicio"))
            )
        );
        assert!(entries.iter().any(|i| matches!(
            i,
            TimelineItem::Task {
                state: TaskState::Assigned,
                from: Some(TaskState::InProgress),
                ..
            }
        )));
        assert!(entries.iter().any(|i| matches!(
            i,
            TimelineItem::Dispatch {
                state: DispatchState::Cancelled,
                ..
            }
        )));

        // Un solo aviso al Coordinador, aunque se anuncie dos veces.
        let coordi = hub.db(|s| s.front_bot()).unwrap().unwrap();
        hub.announce_recovery();
        hub.announce_recovery();
        let notices = system_messages(&hub, &coordi);
        assert_eq!(notices.len(), 1, "{notices:?}");
        let notice = &notices[0];
        assert!(notice.contains("Arreglar el login"), "{notice}");
        assert!(notice.contains("Intento 1"), "{notice}");
        assert!(notice.contains("pasa a assigned"), "{notice}");
        assert!(notice.contains("Petición de permiso de Pixel"), "{notice}");

        // El propio resumen abre un turno. Si se corta antes de terminar,
        // el siguiente arranque debe ofrecer «Reintentar» por esa interrupción.
        let turn = hub
            .first_turn_for_tests(coordi.id)
            .expect("turno del resumen");
        assert_eq!(hub.last_turn_for_tests(coordi.id), Some(turn));
        let (_, status) = hub.await_turn(turn, Duration::from_secs(10)).await.unwrap();
        assert!(matches!(status, TurnStatus::Done { .. }), "{status:?}");
        hub.close_database().await;

        // Otro reinicio sin nada a medias: ningún aviso más.
        drop(hub);
        let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
        assert!(lock(&hub.recovery).is_none());
        hub.announce_recovery();
        assert_eq!(system_messages(&hub, &coordi).len(), 1);
    }

    #[tokio::test]
    async fn with_fail_the_interrupted_task_fails() {
        // Antes y fuera de los hubs: sobrevive a los dos y se borra también si falla (#455).
        let tmp = Hub::test_tempdir("omabot-restart-");
        let dir = tmp.path().to_path_buf();
        let (task_id, dispatch_id, _) = first_run(&dir);

        let hub =
            Hub::for_tests_in_with(dir.clone(), omabot_store::Store::open(&dir).unwrap(), |c| {
                c.interrupted_tasks = InterruptedTasks::Fail
            });
        let t = hub.db(|s| s.get_task(task_id)).unwrap().unwrap();
        assert_eq!(t.state, TaskState::Failed);
        let d = hub.db(|s| s.get_dispatch(dispatch_id)).unwrap().unwrap();
        assert_eq!(d.state, DispatchState::Cancelled);
        let notice = lock(&hub.recovery).as_ref().unwrap().notice.clone();
        assert!(notice.contains("pasa a failed"), "{notice}");
    }

    /// Un trabajador dormido por el límite de uso al caerse el daemon: su tarea y su intento
    /// siguen como estaban y el turno se retoma solo. Una tarea `awaiting_merge` no se toca.
    #[tokio::test]
    async fn worktree_scope_sleeping_turn_keeps_its_task_after_restart() {
        // Antes y fuera de los hubs: sobrevive a los dos y se borra también si falla (#455).
        let tmp = Hub::test_tempdir("omabot-restart-");
        let dir = tmp.path().to_path_buf();
        let (task_id, dispatch_id, _) = first_run(&dir);
        let (worker, merge_task, turn) = {
            let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
            let worker = hub
                .db(|s| s.list_bots())
                .unwrap()
                .into_iter()
                .find(|b| b.name == "Pixel")
                .unwrap();
            // La primera recuperación ya ha cerrado el intento: se abre otro, que es el que
            // el trabajador tiene en marcha al dormirse.
            hub.update_task(task_id, |t| t.state = TaskState::InProgress)
                .unwrap();
            let d = Dispatch {
                id: Uuid::now_v7(),
                attempt: 2,
                ..hub.db(|s| s.get_dispatch(dispatch_id)).unwrap().unwrap()
            };
            let d = Dispatch {
                state: DispatchState::Running,
                summary: None,
                ended_at_ms: None,
                ..d
            };
            hub.db(|s| s.insert_dispatch(&d)).unwrap();
            let mut m = task("Fusionar lo de ayer", worker.id);
            m.assigned_bot_id = None;
            let m = hub.create_task(m).unwrap();
            for st in [
                TaskState::Assigned,
                TaskState::InProgress,
                TaskState::PrOpen,
                TaskState::AwaitingMerge,
            ] {
                hub.update_task(m.id, |t| t.state = st).unwrap();
            }
            // El turno: el mensaje que lo lanzó y su espera, sin resultado (el daemon murió
            // dormido) y con el reinicio ya pasado.
            let channel = worker.channel_id.unwrap();
            let prompt = Uuid::now_v7();
            let turn = Uuid::now_v7();
            hub.create_task(task("Otra tarea del mismo trabajador", worker.id))
                .unwrap();
            hub.new_turn_with_id(worker.id, turn, None);
            hub.bind_turn_task(turn, Some(task_id));
            hub.save_sleeping_task_scope(worker.id, turn).unwrap();
            // El turno había leído una web antes de dormirse.
            hub.save_reading(
                turn,
                crate::hub::outflow::Read::direct(crate::hub::outflow::Source::Web),
                Some("leyó una web"),
            );
            hub.db(|s| {
                s.insert_timeline(
                    now_ms(),
                    Some(worker.id),
                    Some(task_id),
                    Some(turn),
                    &TimelineItem::Message {
                        message_id: prompt,
                        channel_id: channel,
                        author: Author::System,
                        text: "Arregla el login".into(),
                        truncated: false,
                        origin: None,
                    },
                )?;
                s.insert_timeline(
                    now_ms() - 5_000,
                    Some(worker.id),
                    Some(task_id),
                    Some(turn),
                    &TimelineItem::Tool {
                        tool: USAGE_LIMIT_TOOL.into(),
                        source: omabot_proto::ToolSource::Engine,
                        args: "límite de uso del motor".into(),
                        result: None,
                        is_error: false,
                        duration_ms: Some(1_000),
                    },
                )
            })
            .unwrap();
            (worker, m.id, turn)
        };

        let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
        let t = hub.db(|s| s.get_task(task_id)).unwrap().unwrap();
        assert_eq!(t.state, TaskState::InProgress);
        let open = hub.db(|s| s.open_dispatch_of_task(task_id)).unwrap();
        assert!(open.is_some_and(|d| d.attempt == 2));
        let m = hub.db(|s| s.get_task(merge_task)).unwrap().unwrap();
        assert_eq!(m.state, TaskState::AwaitingMerge);
        let notice = lock(&hub.recovery).as_ref().unwrap().notice.clone();
        assert!(notice.contains("dormido por el límite de uso"), "{notice}");
        let entry = lock(&hub.recovery).as_ref().unwrap().resumes[0]
            .entry
            .clone();
        assert_eq!(hub.recovered_task_scope(worker.id, &entry), Some(task_id));
        assert!(hub.unique_open_assignment(worker.id).is_none());

        // Al servir, la espera (ya vencida) se retoma: aviso en el canal del trabajador.
        hub.announce_recovery();
        let resumed = async {
            loop {
                if system_messages(&hub, &worker)
                    .iter()
                    .any(|m| m.contains("mientras esperabas"))
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), resumed)
            .await
            .expect("no se retomó el turno dormido");
        // El turno que lo retoma sigue igual de contaminado (#1665).
        let resumed = hub.first_turn_for_tests(worker.id).expect("turno retomado");
        let (read, strict) = hub
            .reading_for_tests(resumed)
            .or_else(|| hub.stored_reading(resumed))
            .expect("conserva lo leído");
        // Lo leyó él: sigue contando como suyo, no como algo que le pasó otro bot.
        assert!(read.has(crate::hub::outflow::Source::Web) && read.exports_strict());
        assert!(strict.is_some());
        let waits = hub.db(|s| s.timeline_of_turn(turn)).unwrap();
        assert!(waits.iter().any(|e| matches!(
            &e.item,
            TimelineItem::Tool { result: Some(r), .. } if r == USAGE_WAIT_RESUMED
        )));
        // Ya retomada: otro arranque no la vuelve a retomar.
        drop(hub);
        let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
        assert!(
            lock(&hub.recovery)
                .as_ref()
                .is_none_or(|r| r.resumes.is_empty())
        );
    }

    /// Lo que no se retoma: el turno dormido de una rutina (su ejecución queda
    /// `interrupted`) y la pregunta de una regla `ask` sobre una herramienta de omaBOT (la
    /// llamada que esperaba murió). Una pregunta de `ask_human` sigue abierta.
    #[tokio::test]
    async fn routine_turns_are_not_resumed_and_rule_questions_expire() {
        use omabot_proto::{RoutineRun, RoutineRunStatus, RoutineTrigger, RunReason};
        // Antes y fuera de los hubs: sobrevive a los dos y se borra también si falla (#455).
        let tmp = Hub::test_tempdir("omabot-restart-");
        let dir = tmp.path().to_path_buf();
        let (turn, routine_id, run_id, rule_q, human_q) = {
            let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
            hub.test_front();
            let worker = hub.test_bot("Pixel", &[CAP_WORKER]);
            let routine = hub
                .create_routine(
                    omabot_proto::RoutineSpec {
                        max_runs: None,
                        engine: None,
                        model: None,
                        tools: None,
                        bot_id: worker.id,
                        name: "Vigía".into(),
                        instruction: "Mira qué ha pasado.".into(),
                        trigger: RoutineTrigger::Cron {
                            expr: "@daily".into(),
                            tz: None,
                        },
                        precheck: None,
                        enabled: true,
                        catch_up: false,
                        session: Default::default(),
                        until_ms: None,
                    },
                    crate::hub::Creator::Person,
                )
                .unwrap();
            let turn = Uuid::now_v7();
            let run = RoutineRun {
                engine: None,
                model: None,
                id: Uuid::now_v7(),
                routine_id: routine.id,
                bot_id: worker.id,
                reason: RunReason::Schedule,
                status: RoutineRunStatus::Running,
                event_key: None,
                turn_id: Some(turn),
                note: None,
                started_at_ms: now_ms(),
                ended_at_ms: None,
                report: None,
            };
            hub.db(|s| s.save_routine_run(&run)).unwrap();
            let channel = worker.channel_id.unwrap();
            hub.db(|s| {
                s.insert_timeline(
                    now_ms(),
                    Some(worker.id),
                    None,
                    Some(turn),
                    &TimelineItem::Message {
                        message_id: Uuid::now_v7(),
                        channel_id: channel,
                        author: Author::System,
                        text: "Rutina «Vigía»".into(),
                        truncated: false,
                        origin: None,
                    },
                )?;
                s.insert_timeline(
                    now_ms(),
                    Some(worker.id),
                    None,
                    Some(turn),
                    &TimelineItem::Tool {
                        tool: USAGE_LIMIT_TOOL.into(),
                        source: omabot_proto::ToolSource::Engine,
                        args: "límite de uso del motor".into(),
                        result: Some(USAGE_WAIT_SHUTDOWN.into()),
                        is_error: false,
                        duration_ms: Some(0),
                    },
                )
            })
            .unwrap();
            let question = |text: &str, approval: Option<Approval>| Question {
                id: Uuid::now_v7(),
                bot_id: worker.id,
                channel_id: None,
                question: text.into(),
                options: vec!["Permitir".into(), "Denegar".into()],
                urgency: Urgency::High,
                state: QuestionState::Pending,
                answer: None,
                created_at_ms: now_ms(),
                answered_at_ms: None,
                expires_at_ms: Some(now_ms() + 600_000),
                on_expiry: Some("Denegar".into()),
                approval,
                grantable: false,
                granted_by: None,
                audience: QuestionAudience::Human,
                secret: None,
                origin: None,
                explain: None,
                form: None,
            };
            let rule_q = question(
                "Pixel quiere usar «bot_send». Lo pide la regla 1 (ask bot_send). ¿Lo permites?",
                Some(Approval {
                    action: "bot_send".into(),
                    scope: String::new(),
                }),
            );
            let human_q = question("¿Qué nombre le pongo?", None);
            hub.db(|s| s.insert_question(&rule_q)).unwrap();
            hub.db(|s| s.insert_question(&human_q)).unwrap();
            (turn, routine.id, run.id, rule_q.id, human_q.id)
        };

        let hub = Hub::for_tests_in(dir.clone(), omabot_store::Store::open(&dir).unwrap());
        let recovery = lock(&hub.recovery);
        let recovery = recovery.as_ref().unwrap();
        assert!(recovery.resumes.is_empty());
        assert!(
            recovery.notice.contains("rutina «Vigía»"),
            "{}",
            recovery.notice
        );
        let waits = hub.db(|s| s.timeline_of_turn(turn)).unwrap();
        assert!(waits.iter().any(|e| matches!(
            &e.item,
            TimelineItem::Tool { result: Some(r), .. } if r == USAGE_WAIT_ROUTINE
        )));
        let runs = hub.db(|s| s.list_routine_runs(routine_id, 10)).unwrap();
        assert_eq!(runs[0].id, run_id);
        assert_eq!(runs[0].status, RoutineRunStatus::Interrupted);
        let rq = hub.db(|s| s.get_question(rule_q)).unwrap().unwrap();
        assert_eq!(rq.state, QuestionState::Expired);
        assert_eq!(rq.answer.as_deref(), Some("Denegar"));
        let hq = hub.db(|s| s.get_question(human_q)).unwrap().unwrap();
        assert_eq!(hq.state, QuestionState::Pending);
    }
}
