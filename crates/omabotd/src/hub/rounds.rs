//! Rondas y sugerencias (#219): bots que miran por su cuenta y proponen, sin actuar.
//!
//! - **Planificador**: una tarea del daemon mira cada minuto qué bots tienen la ronda
//!   encendida y vencida (`interval_min` desde la última comprobación; la primera, un
//!   intervalo después de arrancar). Fuera de las horas activas no hace nada.
//! - **Comprobación previa, sin modelo**: si el bot está en un turno (o en cola), la persona le
//!   ha escrito hace poco o tiene su sesión en la terminal, se deja para dentro de
//!   [`BUSY_RETRY_MS`]. Si no, el daemon recoge las señales que le tocan ([`Hub::round_signals`])
//!   y, si ninguna es nueva desde la ronda anterior y su `RONDA.md` está vacío, no hay turno.
//! - **Turno de ronda**: un aviso que no se guarda en el canal, en una sesión del motor aparte
//!   (no ensucia la conversación) y **de solo lectura**: el motor no puede editar ni ejecutar
//!   órdenes ([`omabot_engines::Turn::read_only`]) y el token de herramientas solo deja las de
//!   leer y proponer (`crate::tools::permissions::ROUND_TOOLS`), lo diga el modelo o no. Un
//!   motor que no lo garantiza no tiene rondas. Si el bot responde `NO_REPLY`, no se publica
//!   nada; si no, su respuesta queda en su canal.
//! - **Sugerencias**: lo que propone un bot (`suggestion_propose`) queda como tarjeta hasta que
//!   la persona la acepta (y entonces el daemon hace lo que dice) o la descarta. La misma
//!   propuesta no se repite en 24 h, una descartada no vuelve en
//!   [`SUGGESTION_REJECT_COOLDOWN_DAYS`] días y las que nadie decide caducan.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    Author, BOT_FILE_ROUND, Bot, BotId, BotState, CAP_COORDINATION, Channel, ErrorCode, Event,
    MAX_PENDING_SUGGESTIONS, MAX_SUGGESTION_DETAIL_CHARS, MAX_SUGGESTION_TITLE_CHARS, Message,
    QuestionAudience, RoundConfig, RoundInfo, RoundOutcome, RoutineRunStatus, SUGGESTION_DEDUPE_MS,
    SUGGESTION_EXPIRY_MS, SUGGESTION_REJECT_COOLDOWN_DAYS, Suggestion, SuggestionId,
    SuggestionKind, SuggestionState, Task, TaskId, TaskState, now_ms,
};
use omabot_store::StoredRound;
use tokio::sync::Notify;
use uuid::Uuid;

use super::notices::Notice;
use super::{Failure, Hub, TurnId, TurnJob, TurnStatus, bad, lock, not_found};
use crate::memory::clean_text;
use crate::rounds::{
    Signal, in_active_hours, is_silent, new_signals, round_prompt, suggestion_key,
};

/// Cada cuánto mira el planificador si toca alguna ronda.
const TICK: Duration = Duration::from_secs(60);
/// Si el bot está ocupado o la persona le está hablando, se vuelve a mirar tras esto.
pub(crate) const BUSY_RETRY_MS: i64 = 10 * 60 * 1000;
/// La persona «está hablando» con el bot si le escribió hace menos de esto.
pub(crate) const CONVERSATION_QUIET_MS: i64 = 10 * 60 * 1000;
/// Cuánto se espera, como mucho, a que termine un turno de ronda.
const ROUND_TURN_WAIT: Duration = Duration::from_secs(30 * 60);
/// Variable que apaga todas las rondas del daemon (`off`).
pub const ENV_ROUNDS: &str = "OMABOT_ROUNDS";

const HOUR_MS: i64 = 3600 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Una tarea en curso sin moverse este tiempo, con su bot libre, está atascada.
const STUCK_MS: i64 = 2 * HOUR_MS;
/// Un PR listo que espera el merge de la persona desde hace esto se recuerda.
const PR_WAITING_MS: i64 = 4 * HOUR_MS;
/// Un PR abierto o en revisión sin movimiento este tiempo está parado.
const PR_STALE_MS: i64 = DAY_MS;
/// Una pregunta a la persona sin responder desde hace esto se recuerda.
const QUESTION_WAIT_MS: i64 = 30 * 60 * 1000;
/// Una tarea pendiente sin bot desde hace esto se recuerda.
const PENDING_WAIT_MS: i64 = HOUR_MS;
/// Las tareas fallidas cuentan durante una semana.
const FAILED_WINDOW_MS: i64 = 7 * DAY_MS;

/// Estado en memoria de las rondas.
pub(crate) struct RoundState {
    /// Turnos de ronda en marcha (se publican distinto y son de solo lectura).
    turns: Mutex<HashSet<TurnId>>,
    /// Bots con una ronda en marcha.
    running: Mutex<HashSet<BotId>>,
    /// Bots ocupados en la última comprobación: no se vuelve a mirar antes de esta hora.
    retry_at: Mutex<HashMap<BotId, i64>>,
    /// Cuándo arrancó el planificador: la primera ronda es un intervalo después.
    boot_ms: Mutex<Option<i64>>,
    /// Despierta al planificador (configuración cambiada).
    wake: Notify,
}

impl Default for RoundState {
    fn default() -> Self {
        Self {
            turns: Mutex::new(HashSet::new()),
            running: Mutex::new(HashSet::new()),
            retry_at: Mutex::new(HashMap::new()),
            boot_ms: Mutex::new(None),
            wake: Notify::new(),
        }
    }
}

/// Lo que propone un bot con `suggestion_propose`.
#[derive(Debug, Clone)]
pub(crate) struct NewSuggestion {
    pub kind: SuggestionKind,
    pub title: String,
    pub detail: String,
    pub target: Option<BotId>,
    pub task_id: Option<TaskId>,
    pub resume_task: bool,
    /// La skill propuesta (solo `kind = skill`, #190).
    pub skill: Option<omabot_proto::SkillDraft>,
}

/// Suelta la marca «de ronda» de un bot al terminar (también si la tarea se aborta).
struct RoundGuard {
    hub: Arc<Hub>,
    bot: BotId,
    turn: Option<TurnId>,
}

impl Drop for RoundGuard {
    fn drop(&mut self) {
        lock(&self.hub.rounds.running).remove(&self.bot);
        if let Some(t) = self.turn {
            lock(&self.hub.rounds.turns).remove(&t);
        }
    }
}

fn short(id: &Uuid) -> String {
    let s = id.simple().to_string();
    s[s.len() - 6..].to_owned()
}

fn ago(now: i64, then: i64) -> String {
    let m = ((now - then).max(0)) / 60_000;
    if m < 60 {
        format!("{m} min")
    } else if m < 48 * 60 {
        format!("{} h", m / 60)
    } else {
        format!("{} días", m / (24 * 60))
    }
}

impl Hub {
    // ───────────────────────────── Configuración ─────────────────────────────

    fn stored_round(&self, bot: BotId) -> StoredRound {
        self.db(|s| s.get_round(bot))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Configuración efectiva: la guardada o la de fábrica (encendida solo en el principal).
    pub(crate) fn round_config(&self, bot: &Bot) -> RoundConfig {
        self.stored_round(bot.id)
            .config
            .unwrap_or_else(|| RoundConfig::defaults_for(bot.is_front))
    }

    pub(crate) fn round_info(&self, bot: &Bot) -> Result<RoundInfo, Failure> {
        let stored = self.dbx(|s| s.get_round(bot.id))?.unwrap_or_default();
        let file = self
            .identity
            .round_file(bot.id)
            .map_err(super::identity_failure)?;
        Ok(RoundInfo {
            bot_id: bot.id,
            custom: stored.config.is_some(),
            config: stored
                .config
                .unwrap_or_else(|| RoundConfig::defaults_for(bot.is_front)),
            watch_version: omabot_proto::content_version(&file.content),
            watch: file.content,
            watch_path: file.path,
            last_check_ms: stored.last_check_ms,
            last_run_ms: stored.last_run_ms,
            last_outcome: stored.last_outcome,
            last_note: stored.last_note,
        })
    }

    pub(crate) fn get_round(&self, bot_id: BotId) -> Result<RoundInfo, Failure> {
        let bot = self.active_bot(bot_id)?;
        self.round_info(&bot)
    }

    /// La persona cambia la configuración y, con `watch`, el `RONDA.md` del bot (app, CLI).
    ///
    /// Es la vía de la persona: las rutas protegidas (#343) impiden que un **bot** escriba su
    /// `RONDA.md` desde un turno, pero esto no pasa por el puente de permisos. Con
    /// `watch_base`, si el fichero ha cambiado desde que se leyó, `conflict` sin escribir nada.
    pub(crate) fn set_round(
        &self,
        bot_id: BotId,
        mut config: RoundConfig,
        watch: Option<String>,
        watch_base: Option<String>,
    ) -> Result<RoundInfo, Failure> {
        let bot = self.active_bot(bot_id)?;
        config.active_from = config.active_from.trim().to_owned();
        config.active_to = config.active_to.trim().to_owned();
        config.tz = config
            .tz
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        config.validate().map_err(bad)?;
        crate::routines::time_zone(config.tz.as_deref()).map_err(bad)?;
        if let Some(w) = &watch {
            if let Some(base) = watch_base.as_deref() {
                let now = self
                    .identity
                    .round_file(bot.id)
                    .map_err(super::identity_failure)?;
                if omabot_proto::content_version(&now.content) != base {
                    return Err((
                        omabot_proto::ErrorCode::Conflict,
                        format!(
                            "{BOT_FILE_ROUND} ha cambiado desde que lo abriste: vuelve a \
                             cargarlo o guarda igualmente para sustituirlo"
                        ),
                    ));
                }
            }
            self.identity
                .write_round_file(bot.id, w)
                .map_err(super::identity_failure)?;
            tracing::info!(bot = %bot.id, "{BOT_FILE_ROUND} actualizado");
        }
        let mut stored = self.stored_round(bot.id);
        // Guardar lo mismo que la configuración de fábrica (p. ej. al cambiar solo RONDA.md)
        // no la fija: sigue la de fábrica si el bot pasa a ser el principal o deja de serlo.
        if stored.config.is_some() || config != RoundConfig::defaults_for(bot.is_front) {
            stored.config = Some(config);
        }
        self.dbx(|s| s.put_round(bot.id, &stored))?;
        lock(&self.rounds.retry_at).remove(&bot.id);
        tracing::info!(bot = %bot.id, "rondas configuradas");
        let info = self.round_info(&bot)?;
        self.emit(Event::RoundChanged {
            round: Box::new(info.clone()),
        });
        self.rounds.wake.notify_one();
        Ok(info)
    }

    /// Línea `rounds` de `omabot doctor`: quién sale de ronda y si alguna no puede o falla.
    /// Solo mira lo guardado (sin motores ni red).
    pub(crate) fn round_doctor_check(&self) -> omabot_proto::DoctorCheck {
        use omabot_proto::{DoctorCheck, DoctorStatus};
        let bots = self.db(|s| s.list_bots()).unwrap_or_default();
        let mut on = Vec::new();
        let mut trouble = Vec::new();
        for bot in &bots {
            if !self.round_config(bot).enabled {
                continue;
            }
            on.push(bot.name.clone());
            let stored = self.stored_round(bot.id);
            match stored.last_outcome {
                Some(RoundOutcome::Unsupported) => {
                    trouble.push(format!("{}: su motor no admite rondas", bot.name))
                }
                Some(RoundOutcome::Failed) => trouble.push(format!(
                    "{}: la última falló{}",
                    bot.name,
                    stored
                        .last_note
                        .map(|n| format!(" ({})", self.redact(&n)))
                        .unwrap_or_default()
                )),
                _ => {}
            }
        }
        let off = std::env::var(ENV_ROUNDS)
            .is_ok_and(|v| matches!(v.trim(), "off" | "0" | "no" | "false"));
        let (status, detail, suggestion) = if on.is_empty() {
            (
                DoctorStatus::Ok,
                "ningún bot sale de ronda".to_owned(),
                None,
            )
        } else if off {
            (
                DoctorStatus::Warning,
                format!(
                    "{ENV_ROUNDS}=off: no hay rondas automáticas ({})",
                    on.join(", ")
                ),
                Some(format!(
                    "quita {ENV_ROUNDS}=off o apaga sus rondas con `omabot ronda config BOT --off`"
                )),
            )
        } else if !trouble.is_empty() {
            (
                DoctorStatus::Warning,
                trouble.join("; "),
                Some("mira `omabot ronda BOT`".to_owned()),
            )
        } else {
            (
                DoctorStatus::Ok,
                format!("de ronda: {}", on.join(", ")),
                None,
            )
        };
        DoctorCheck {
            id: "rounds".into(),
            status,
            critical: false,
            detail,
            suggestion,
        }
    }

    /// Al arrancar (#25): una ronda que se quedó en marcha **no se retoma** (su turno no se
    /// guardó y ya habrá otra). Se apunta como fallida y la próxima vuelve a mirarlo todo.
    pub(crate) fn drop_interrupted_rounds(&self) -> usize {
        let running = self.db(|s| s.running_rounds()).unwrap_or_else(|e| {
            tracing::warn!("arranque: no se pudieron leer las rondas: {e}");
            Vec::new()
        });
        for (bot, mut stored) in running.iter().cloned() {
            stored.last_outcome = Some(RoundOutcome::Failed);
            stored.last_note = Some("interrumpida por un reinicio de omaBOT; no se retoma".into());
            stored.signal_keys.clear();
            if let Err(e) = self.db(|s| s.put_round(bot, &stored)) {
                tracing::warn!(%bot, "arranque: no se pudo cerrar la ronda: {e}");
            }
        }
        if !running.is_empty() {
            tracing::info!(
                rondas = running.len(),
                "arranque: rondas interrumpidas descartadas"
            );
        }
        running.len()
    }

    fn save_round(&self, bot: &Bot, stored: &StoredRound) {
        if let Err(e) = self.db(|s| s.put_round(bot.id, stored)) {
            tracing::warn!(bot = %bot.id, "no se pudo guardar la ronda: {e}");
            return;
        }
        if let Ok(info) = self.round_info(bot) {
            self.emit(Event::RoundChanged {
                round: Box::new(info),
            });
        }
    }

    // ───────────────────────────── Planificador ─────────────────────────────

    /// Lanza el planificador de las rondas (salvo con `OMABOT_ROUNDS=off`).
    pub(crate) fn spawn_round_scheduler(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        let off = std::env::var(ENV_ROUNDS)
            .is_ok_and(|v| matches!(v.trim(), "off" | "0" | "no" | "false"));
        tokio::spawn(async move {
            if off {
                tracing::info!("rondas apagadas ({ENV_ROUNDS}=off)");
                return;
            }
            *lock(&hub.rounds.boot_ms) = Some(now_ms());
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(TICK) => {}
                    _ = hub.rounds.wake.notified() => {}
                }
                hub.run_due_rounds(now_ms()).await;
            }
        })
    }

    /// Mira las rondas vencidas a `now` y las comprueba. Devuelve qué pasó con cada una
    /// (las que no tocaban no salen).
    pub(crate) async fn run_due_rounds(self: &Arc<Self>, now: i64) -> Vec<(BotId, RoundOutcome)> {
        // En pausa por «parar todo» (#358): no se mira ninguna; al reanudar, cada una espera su
        // intervalo desde ese momento (nada de ráfagas).
        if self.is_draining() || self.scheduler_paused_since().is_some() {
            return Vec::new();
        }
        let resumed = self.scheduler_resumed_at();
        let bots = match self.db(|s| s.list_bots()) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("rondas: no se pudieron leer los bots: {e}");
                return Vec::new();
            }
        };
        let boot = lock(&self.rounds.boot_ms).unwrap_or(now);
        let mut out = Vec::new();
        for bot in bots {
            let config = self.round_config(&bot);
            if !config.enabled {
                continue;
            }
            let stored = self.stored_round(bot.id);
            let interval = i64::from(config.interval_min) * 60_000;
            let mut due = stored.last_check_ms.unwrap_or(boot) + interval;
            if let Some(at) = resumed {
                due = due.max(at + interval);
            }
            if let Some(retry) = lock(&self.rounds.retry_at).get(&bot.id) {
                // Estaba ocupado: se vuelve a mirar a esa hora, ni antes ni al intervalo.
                due = *retry;
            }
            if now < due || !in_active_hours(&config, now) {
                continue;
            }
            match self.check_round(&bot, now, false).await {
                Ok((outcome, _)) => out.push((bot.id, outcome)),
                Err((_, e)) => tracing::warn!(bot = %bot.id, "ronda: {e}"),
            }
        }
        out
    }

    /// ¿Está el bot ocupado para una ronda? Motivo, si lo está.
    fn round_busy(&self, bot: &Bot, now: i64) -> Option<String> {
        if lock(&self.rounds.running).contains(&bot.id) {
            return Some("ya está de ronda".into());
        }
        let busy = lock(&self.turns)
            .values()
            .any(|t| t.bot_id == bot.id && !t.status.borrow().is_finished());
        if busy {
            return Some("está en un turno".into());
        }
        if self.in_terminal(bot.id) {
            return Some("tiene su sesión en la terminal".into());
        }
        let last_human = bot
            .channel_id
            .and_then(|c| self.db(|s| s.recent_messages(c, 20)).ok())
            .and_then(|msgs| {
                msgs.iter()
                    .rev()
                    .find(|m| m.author == Author::Human)
                    .map(|m| m.created_at_ms)
            });
        if last_human.is_some_and(|at| now - at < CONVERSATION_QUIET_MS) {
            return Some("la persona le está hablando".into());
        }
        None
    }

    /// Comprueba la ronda de `bot` a `now` y, si toca, lanza su turno. Con `manual` (la
    /// persona), siempre hay turno: sin mirar horas ni si hay señales nuevas.
    pub(crate) async fn check_round(
        self: &Arc<Self>,
        bot: &Bot,
        now: i64,
        manual: bool,
    ) -> Result<(RoundOutcome, Option<TurnId>), Failure> {
        let _admission = self.update.admit()?;
        if self.is_draining() {
            return Err((
                ErrorCode::Conflict,
                "omaBOT se está apagando: no se empiezan rondas".into(),
            ));
        }
        let mut stored = self.stored_round(bot.id);
        if let Some(why) = self.round_busy(bot, now) {
            if manual {
                return Err((ErrorCode::Conflict, format!("{} {why}", bot.name)));
            }
            lock(&self.rounds.retry_at).insert(bot.id, now + BUSY_RETRY_MS);
            stored.last_outcome = Some(RoundOutcome::Busy);
            stored.last_note = Some(why);
            self.save_round(bot, &stored);
            return Ok((RoundOutcome::Busy, None));
        }
        lock(&self.rounds.retry_at).remove(&bot.id);
        let engine = self.engine_for(bot).await.map_err(|e| {
            (
                ErrorCode::Internal,
                format!("no se pudo preparar el motor: {e}"),
            )
        })?;
        if !engine.read_only() {
            let why = format!(
                "el motor {} no puede garantizar un turno de solo lectura",
                engine.name()
            );
            if manual {
                return Err(bad(why));
            }
            stored.last_check_ms = Some(now);
            stored.last_outcome = Some(RoundOutcome::Unsupported);
            stored.last_note = Some(why);
            self.save_round(bot, &stored);
            return Ok((RoundOutcome::Unsupported, None));
        }
        let signals = self.round_signals(bot, now);
        let watch = self
            .identity
            .round_file(bot.id)
            .map(|f| f.content)
            .unwrap_or_default();
        let fresh: Vec<&Signal> = new_signals(&signals, &stored.signal_keys);
        let fresh_keys: HashSet<&str> = fresh.iter().map(|s| s.key.as_str()).collect();
        stored.last_check_ms = Some(now);
        stored.signal_keys = signals.iter().map(|s| s.key.clone()).collect();
        if !manual && fresh.is_empty() && watch.trim().is_empty() {
            stored.last_outcome = Some(RoundOutcome::Quiet);
            stored.last_note = Some(if signals.is_empty() {
                "nada pendiente".into()
            } else {
                format!("{} señales, ninguna nueva", signals.len())
            });
            self.save_round(bot, &stored);
            tracing::debug!(bot = %bot.id, "ronda sin novedades: sin turno");
            return Ok((RoundOutcome::Quiet, None));
        }
        let config = self.round_config(bot);
        let can_suggest = crate::tools::allows(&bot.capabilities, crate::tools::SUGGESTION_TOOL);
        let text = round_prompt(
            &config,
            now,
            manual,
            &signals,
            &fresh_keys,
            &watch,
            can_suggest,
        );
        let note = if fresh.is_empty() {
            format!("{} señales", signals.len())
        } else {
            format!(
                "nuevas: {}",
                fresh
                    .iter()
                    .map(|s| s.key.split(':').next().unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let turn = self.start_round_turn(bot, text).map_err(|e| {
            (
                ErrorCode::Internal,
                format!("no se pudo lanzar la ronda: {e}"),
            )
        })?;
        stored.last_run_ms = Some(now);
        stored.last_outcome = Some(RoundOutcome::Running);
        stored.last_note = Some(note);
        self.save_round(bot, &stored);
        tracing::info!(bot = %bot.id, %turn, manual, "ronda: turno de solo lectura");
        // Al terminar el turno se apunta cómo fue.
        let (hub, bot, guard) = (
            self.clone(),
            bot.clone(),
            RoundGuard {
                hub: self.clone(),
                bot: bot.id,
                turn: Some(turn),
            },
        );
        tokio::spawn(async move {
            let _guard = guard;
            let (outcome, note) = match hub.await_turn(turn, ROUND_TURN_WAIT).await {
                Ok((_, TurnStatus::Done { text })) if is_silent(&text) => {
                    (RoundOutcome::Silent, None)
                }
                Ok((_, TurnStatus::Done { .. })) => (RoundOutcome::Posted, None),
                Ok((_, TurnStatus::Failed { error } | TurnStatus::SignedOut { error, .. })) => {
                    (RoundOutcome::Failed, Some(error))
                }
                Ok((_, TurnStatus::Cancelled)) => {
                    (RoundOutcome::Failed, Some("turno cancelado".into()))
                }
                Ok(_) => (
                    RoundOutcome::Failed,
                    Some("el turno no terminó a tiempo".into()),
                ),
                Err((_, e)) => (RoundOutcome::Failed, Some(e)),
            };
            let mut stored = hub.stored_round(bot.id);
            stored.last_outcome = Some(outcome);
            if note.is_some() {
                stored.last_note = note;
            }
            if outcome == RoundOutcome::Failed {
                // Que la próxima vuelva a mirar todo: lo de esta ronda no llegó a contarse.
                stored.signal_keys.clear();
            }
            hub.save_round(&bot, &stored);
        });
        Ok((RoundOutcome::Running, Some(turn)))
    }

    /// La persona lanza ya una ronda.
    pub(crate) async fn run_round_now(
        self: &Arc<Self>,
        bot_id: BotId,
    ) -> Result<(RoundInfo, TurnId), Failure> {
        let bot = self.active_bot(bot_id)?;
        let (_, turn) = self.check_round(&bot, now_ms(), true).await?;
        let turn = turn.ok_or_else(|| (ErrorCode::Internal, "no se lanzó el turno".into()))?;
        Ok((self.round_info(&bot)?, turn))
    }

    /// Lanza el turno de ronda: un aviso que no se guarda en el canal.
    fn start_round_turn(self: &Arc<Self>, bot: &Bot, text: String) -> Result<TurnId, String> {
        let channel_id = bot
            .channel_id
            .ok_or_else(|| format!("{} no tiene canal", bot.name))?;
        let channel: Channel = self
            .db(|s| s.find_channel(&channel_id.to_string()))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no existe el canal de {}", bot.name))?;
        let prompt = Message {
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
        lock(&self.rounds.running).insert(bot.id);
        let reply_id = self.new_turn(bot.id);
        lock(&self.rounds.turns).insert(reply_id);
        tokio::spawn(self.clone().run_turn(Box::new(TurnJob {
            bot: bot.clone(),
            channel,
            prompt,
            reply_id,
            origin: omabot_proto::TurnOrigin::Round,
        })));
        Ok(reply_id)
    }

    /// ¿Es `turn` un turno de ronda?
    pub(crate) fn is_round_turn(&self, turn: TurnId) -> bool {
        lock(&self.rounds.turns).contains(&turn)
    }

    /// ¿Está `bot` de ronda ahora?
    pub(crate) fn on_round(&self, bot: BotId) -> bool {
        lock(&self.rounds.running).contains(&bot)
    }

    // ───────────────────────────── Señales ─────────────────────────────

    /// Señales que tocan a `bot` a `now`, sin modelo ni red: las del equipo si coordina; si
    /// no, las de sus tareas, sus preguntas y sus rutinas.
    pub(crate) fn round_signals(&self, bot: &Bot, now: i64) -> Vec<Signal> {
        let team = bot.capabilities.iter().any(|c| c == CAP_COORDINATION);
        let mine = |b: Option<BotId>| team || b == Some(bot.id);
        let names: HashMap<BotId, String> = self
            .db(|s| s.list_bots())
            .unwrap_or_default()
            .into_iter()
            .map(|b| (b.id, b.name))
            .collect();
        let name = |b: Option<BotId>| {
            b.and_then(|b| names.get(&b).cloned())
                .unwrap_or_else(|| "nadie".into())
        };
        let mut out = Vec::new();
        let tasks: Vec<Task> = self
            .db(|s| {
                s.tasks_in_or_since(
                    None,
                    |state| !state.is_terminal() && state != TaskState::Failed,
                    |state| state == TaskState::Failed,
                    now - FAILED_WINDOW_MS,
                )
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|t| mine(t.assigned_bot_id))
            .collect();
        let busy_bots: HashSet<BotId> = lock(&self.turns)
            .values()
            .filter(|t| !t.status.borrow().is_finished())
            .map(|t| t.bot_id)
            .collect();
        for t in &tasks {
            let idle = now - t.updated_at_ms;
            let title = format!("«{}» ({})", t.title, short(&t.id));
            let pr = t
                .pr_number
                .map(|n| format!("PR #{n} de "))
                .unwrap_or_default();
            match t.state {
                TaskState::Failed if idle < FAILED_WINDOW_MS => out.push(Signal::new(
                    format!("task_failed:{}", t.id),
                    format!("Tarea fallida: {title}, de {}", name(t.assigned_bot_id)),
                )),
                TaskState::AwaitingMerge if idle >= PR_WAITING_MS => out.push(Signal::new(
                    format!(
                        "pr_waiting:{}:{}",
                        t.id,
                        t.head_sha.as_deref().unwrap_or("")
                    ),
                    format!(
                        "El {pr}{title} está listo y espera el merge de la persona desde hace {}",
                        ago(now, t.updated_at_ms)
                    ),
                )),
                TaskState::PrOpen | TaskState::InReview | TaskState::ChangesRequested => {
                    let red = self.db(|s| s.count_pr_feedback(t.id, "ci")).unwrap_or(0);
                    if red > 0 {
                        out.push(Signal::new(
                            format!("ci_red:{}:{red}", t.id),
                            format!(
                                "CI en rojo en el {pr}{title} ({red} veces), de {}",
                                name(t.assigned_bot_id)
                            ),
                        ));
                    } else if t.state != TaskState::ChangesRequested && idle >= PR_STALE_MS {
                        out.push(Signal::new(
                            format!("pr_stale:{}", t.id),
                            format!(
                                "El {pr}{title} lleva {} sin moverse ({})",
                                ago(now, t.updated_at_ms),
                                t.state.label()
                            ),
                        ));
                    }
                    if t.state == TaskState::ChangesRequested {
                        self.stuck_signal(&mut out, t, now, &busy_bots, &name);
                    }
                }
                TaskState::Assigned | TaskState::InProgress => {
                    self.stuck_signal(&mut out, t, now, &busy_bots, &name);
                }
                TaskState::Pending if team && idle >= PENDING_WAIT_MS => out.push(Signal::new(
                    format!("task_waiting:{}", t.id),
                    format!(
                        "Tarea pendiente y sin bot desde hace {}: {title}",
                        ago(now, t.updated_at_ms)
                    ),
                )),
                _ => {}
            }
        }
        for q in self.db(|s| s.list_questions(true)).unwrap_or_default() {
            if q.audience != QuestionAudience::Human
                || !mine(Some(q.bot_id))
                || now - q.created_at_ms < QUESTION_WAIT_MS
                || matches!(self.is_welcome_question(&q), Ok(true))
            {
                continue;
            }
            let text: String = q.question.chars().take(200).collect();
            out.push(Signal::new(
                format!("question:{}", q.id),
                format!(
                    "Pregunta de {} a la persona sin responder desde hace {}: «{text}»",
                    name(Some(q.bot_id)),
                    ago(now, q.created_at_ms)
                ),
            ));
        }
        for r in self.db(|s| s.list_routines(None)).unwrap_or_default() {
            if r.enabled && mine(Some(r.bot_id)) && r.last_status == Some(RoutineRunStatus::Failed)
            {
                out.push(Signal::new(
                    format!("routine_failed:{}:{}", r.id, r.last_run_ms.unwrap_or(0)),
                    format!(
                        "La rutina «{}» de {} falló en su última ejecución",
                        r.name,
                        name(Some(r.bot_id))
                    ),
                ));
            }
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out.dedup_by(|a, b| a.key == b.key);
        out
    }

    /// Tarea en marcha sin moverse desde hace [`STUCK_MS`] con su bot libre.
    fn stuck_signal(
        &self,
        out: &mut Vec<Signal>,
        t: &Task,
        now: i64,
        busy: &HashSet<BotId>,
        name: &dyn Fn(Option<BotId>) -> String,
    ) {
        let Some(b) = t.assigned_bot_id else {
            return;
        };
        if busy.contains(&b) || now - t.updated_at_ms < STUCK_MS {
            return;
        }
        out.push(Signal::new(
            format!("task_stuck:{}", t.id),
            format!(
                "«{}» ({}) lleva {} {} sin moverse y {} está libre",
                t.title,
                short(&t.id),
                ago(now, t.updated_at_ms),
                t.state.label(),
                name(Some(b))
            ),
        ));
    }

    // ───────────────────────────── Sugerencias ─────────────────────────────

    /// Un bot propone una tarjeta. La misma no se repite en 24 h y una descartada no vuelve
    /// en [`SUGGESTION_REJECT_COOLDOWN_DAYS`] días.
    pub(crate) fn propose_suggestion(
        &self,
        proposer: &Bot,
        new: NewSuggestion,
        now: i64,
    ) -> Result<Suggestion, Failure> {
        let NewSuggestion {
            kind,
            title,
            detail,
            mut target,
            task_id,
            resume_task,
            skill,
        } = new;
        let title = if resume_task {
            format!("Retomar tarea: {title}")
        } else {
            title
        };
        let title = clean_text(&title, MAX_SUGGESTION_TITLE_CHARS)
            .map_err(|e| bad(format!("título: {e}")))?
            .replace('\n', " ");
        let detail = if detail.trim().is_empty() {
            String::new()
        } else {
            clean_text(&detail, MAX_SUGGESTION_DETAIL_CHARS)
                .map_err(|e| bad(format!("detalle: {e}")))?
        };
        if let Some(t) = target {
            self.active_bot(t)?;
        }
        if (kind == SuggestionKind::Skill) != skill.is_some() {
            return Err(bad(
                "una propuesta de skill se hace con skill_propose, y solo esas llevan skill",
            ));
        }
        if kind == SuggestionKind::Memory {
            return Err(bad(
                "el ordenado de la memoria lo propone omaBOT, no se propone como sugerencia",
            ));
        }
        if resume_task {
            let id = task_id.ok_or_else(|| bad("retomar necesita task_id"))?;
            let task = self.get_task_for_tool(id)?;
            let (_, bot) = self.failed_resume_candidate(&task)?;
            target = Some(bot.id);
        }
        if kind == SuggestionKind::Nudge && target.is_none() {
            return Err(bad("un empujón necesita el bot al que va (`bot`)"));
        }
        if let Some(t) = task_id {
            self.dbx(|s| s.get_task(t))?
                .ok_or_else(|| not_found(format!("no existe la tarea {t}")))?;
        }
        let key = if resume_task {
            format!(
                "resume_task:{}",
                task_id.map(|id| id.to_string()).unwrap_or_default()
            )
        } else {
            suggestion_key(kind, target, task_id, &title)
        };
        let cooldown = SUGGESTION_REJECT_COOLDOWN_DAYS * DAY_MS;
        let earlier = self.dbx(|s| s.suggestions_with_key(proposer.id, &key, now - cooldown))?;
        if let Some(prev) = earlier
            .iter()
            .find(|p| now - p.created_at_ms < SUGGESTION_DEDUPE_MS)
        {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "ya propusiste esto hace {} (está {}): no lo repitas",
                    ago(now, prev.created_at_ms),
                    match prev.state {
                        SuggestionState::Pending => "pendiente",
                        SuggestionState::Accepted => "aceptada",
                        SuggestionState::Rejected => "descartada",
                        SuggestionState::Expired => "caducada",
                    }
                ),
            ));
        }
        if earlier.iter().any(|p| p.state == SuggestionState::Rejected) {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "la persona descartó esta propuesta hace menos de \
                     {SUGGESTION_REJECT_COOLDOWN_DAYS} días: no la vuelvas a ofrecer"
                ),
            ));
        }
        if self.dbx(|s| s.pending_suggestions(proposer.id))? >= MAX_PENDING_SUGGESTIONS {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "ya tienes {MAX_PENDING_SUGGESTIONS} propuestas pendientes: espera a que la \
                     persona las revise"
                ),
            ));
        }
        let suggestion = Suggestion {
            id: omabot_store::new_id(),
            bot_id: proposer.id,
            kind,
            title: self.redact(&title),
            detail: self.redact(&detail),
            target_bot_id: target,
            task_id,
            resume_task,
            state: SuggestionState::Pending,
            from_round: self.on_round(proposer.id),
            created_at_ms: now,
            decided_at_ms: None,
            result: None,
            skill,
            memory: None,
        };
        self.dbx(|s| s.insert_suggestion(&suggestion, &key))?;
        tracing::info!(suggestion = %suggestion.id, by = %proposer.id,
            kind = kind.as_str(), "sugerencia propuesta");
        self.emit(Event::SuggestionChanged {
            suggestion: Box::new(suggestion.clone()),
        });
        Ok(suggestion)
    }

    /// Sugerencias pendientes (o todas). Antes caduca las que nadie ha decidido a tiempo.
    pub(crate) async fn list_suggestions(&self, all: bool) -> Result<Vec<Suggestion>, Failure> {
        let _decision = self.suggestion_decisions.lock().await;
        let now = now_ms();
        for id in self.dbx(|s| s.stale_suggestions(now - SUGGESTION_EXPIRY_MS))? {
            if let Ok(Some(s)) =
                self.db(|st| st.decide_suggestion(id, SuggestionState::Expired, None, now))
            {
                self.emit(Event::SuggestionChanged {
                    suggestion: Box::new(s),
                });
            }
        }
        self.dbx(|s| s.list_suggestions(!all))
    }

    fn pending_suggestion(&self, id: SuggestionId) -> Result<Suggestion, Failure> {
        let s = self
            .dbx(|s| s.get_suggestion(id))?
            .ok_or_else(|| not_found(format!("no existe la sugerencia {id}")))?;
        if s.state != SuggestionState::Pending {
            return Err((
                ErrorCode::Conflict,
                format!("la sugerencia ya está {}", s.state.as_str()),
            ));
        }
        Ok(s)
    }

    /// La persona acepta: el daemon hace lo que dice la tarjeta.
    pub(crate) async fn accept_suggestion(
        self: &Arc<Self>,
        id: SuggestionId,
    ) -> Result<Suggestion, Failure> {
        let _decision = self.suggestion_decisions.lock().await;
        let s = self.pending_suggestion(id)?;
        let proposer = self.dbx(|st| st.get_bot(s.bot_id))?;
        let detail = if s.detail.is_empty() {
            String::new()
        } else {
            format!("\n\n{}", s.detail)
        };
        let result = match s.kind {
            SuggestionKind::Task => {
                let task = self.create_task(Task {
                    id: Uuid::nil(),
                    title: s.title.clone(),
                    description: (!s.detail.is_empty()).then(|| s.detail.clone()),
                    state: TaskState::Pending,
                    repo: None,
                    issue_number: None,
                    assigned_bot_id: s.target_bot_id,
                    worktree_path: None,
                    branch: None,
                    pr_number: None,
                    head_sha: None,
                    created_by_bot_id: Some(s.bot_id),
                    created_at_ms: 0,
                    updated_at_ms: 0,
                    waiting_for_check: None,
                    note: None,
                })?;
                if let Some(p) = &proposer {
                    self.notify_accepted(
                        p,
                        format!(
                            "La persona ha aceptado tu propuesta «{}»: se ha creado la tarea {} \
                             en el tablero. Síguela como cualquier otra tarea.",
                            s.title, task.id
                        ),
                    );
                }
                format!("tarea {} creada", task.id)
            }
            SuggestionKind::Nudge if s.resume_task => {
                let id = s.task_id.ok_or_else(|| bad("la tarjeta no tiene tarea"))?;
                let task = self.resume_task(id, Some(s.id)).await?;
                format!("tarea {} retomada", task.id)
            }
            SuggestionKind::Nudge => {
                let target = s
                    .target_bot_id
                    .and_then(|t| self.db(|st| st.get_bot(t)).ok().flatten())
                    .ok_or_else(|| not_found("el bot del empujón ya no existe"))?;
                let who = proposer
                    .as_ref()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "otro bot".into());
                let scope = s.task_id.and_then(|id| self.notice_scope(target.id, id));
                self.notify_accepted_in(
                    &target,
                    scope,
                    format!(
                        "La persona te da un empujón (lo propuso {who} y ella lo ha aceptado): \
                         «{}».{detail}\n\nRetoma lo que tengas pendiente o di qué te bloquea.",
                        s.title
                    ),
                );
                format!("aviso enviado a {}", target.name)
            }
            SuggestionKind::Skill => {
                self.accept_skill_suggestion(proposer.as_ref(), s.skill.as_ref())?
            }
            SuggestionKind::Memory => self.accept_memory_tidy(&s)?,
            SuggestionKind::FollowUp => {
                let p = proposer
                    .as_ref()
                    .ok_or_else(|| not_found("el bot que la propuso ya no existe"))?;
                self.notify_accepted(
                    p,
                    format!(
                        "La persona ha aceptado tu propuesta de seguimiento «{}».{detail}\n\n\
                         Hazlo ahora con tus herramientas de siempre.",
                        s.title
                    ),
                );
                format!("aviso enviado a {}", p.name)
            }
        };
        let decided = self
            .dbx(|st| st.decide_suggestion(id, SuggestionState::Accepted, Some(&result), now_ms()))?
            .ok_or_else(|| (ErrorCode::Conflict, "la sugerencia ya está decidida".into()))?;
        tracing::info!(suggestion = %id, "sugerencia aceptada: {result}");
        self.emit(Event::SuggestionChanged {
            suggestion: Box::new(decided.clone()),
        });
        Ok(decided)
    }

    /// Aviso con turno al bot por una sugerencia aceptada (lo ha decidido la persona).
    fn notify_accepted(self: &Arc<Self>, bot: &Bot, text: String) {
        self.notify_accepted_in(bot, None, text);
    }

    /// Como [`Hub::notify_accepted`], en la tarea de la que habla la sugerencia.
    fn notify_accepted_in(
        self: &Arc<Self>,
        bot: &Bot,
        scope: Option<Option<omabot_proto::TaskId>>,
        text: String,
    ) {
        let notice = Notice::new(text).wakes(true).alone().scope(scope);
        if let Err(e) = self.post(bot, notice) {
            tracing::warn!(bot = %bot.id, "no se pudo avisar de la sugerencia aceptada: {e}");
        }
    }

    pub(crate) async fn reject_suggestion(&self, id: SuggestionId) -> Result<Suggestion, Failure> {
        let _decision = self.suggestion_decisions.lock().await;
        self.pending_suggestion(id)?;
        let s = self
            .dbx(|st| st.decide_suggestion(id, SuggestionState::Rejected, None, now_ms()))?
            .ok_or_else(|| (ErrorCode::Conflict, "la sugerencia ya está decidida".into()))?;
        tracing::info!(suggestion = %id, "sugerencia descartada");
        self.emit(Event::SuggestionChanged {
            suggestion: Box::new(s.clone()),
        });
        Ok(s)
    }

    /// Estado de la mascota en un turno de ronda.
    pub(crate) fn round_state(&self, turn: TurnId, otherwise: BotState) -> BotState {
        if self.is_round_turn(turn) {
            BotState::Patrolling
        } else {
            otherwise
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::CAP_COORDINATION;

    fn utc_ms(civil: &str) -> i64 {
        let dt: jiff::civil::DateTime = civil.parse().unwrap();
        dt.to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    /// Hub con Coordi de coordinador, rondas cada 15 min de 09:00 a 21:00 UTC y el
    /// planificador «arrancado» en el instante 0 (el reloj lo ponen los tests).
    fn hub(watch: &str) -> (Arc<Hub>, Bot) {
        let hub = Hub::for_tests();
        let front = hub.test_front();
        hub.test_set_caps(&front, &[CAP_COORDINATION]);
        let coordi = hub.test_front();
        let config = RoundConfig {
            interval_min: 15,
            tz: Some("UTC".into()),
            ..RoundConfig::defaults_for(true)
        };
        hub.set_round(coordi.id, config, Some(watch.into()), None)
            .unwrap();
        *lock(&hub.rounds.boot_ms) = Some(0);
        (hub, coordi)
    }

    fn failed_task(hub: &Hub, title: &str, at: i64) -> Task {
        let mut t = hub
            .create_task(Task {
                id: Uuid::nil(),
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
            .unwrap();
        t.state = TaskState::Failed;
        t.updated_at_ms = at;
        hub.db(|s| s.update_task(&t)).unwrap();
        t
    }

    /// Mensajes de bots en el canal de `bot`.
    fn bot_posts(hub: &Hub, bot: &Bot) -> Vec<String> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| matches!(m.author, Author::Bot { .. }))
            .map(|m| m.text)
            .collect()
    }

    /// Espera a que la ronda en marcha de `bot` acabe y devuelve cómo.
    async fn settled(hub: &Hub, bot: &Bot) -> RoundOutcome {
        for _ in 0..200 {
            let o = hub.stored_round(bot.id).last_outcome;
            if o.is_some_and(|o| o != RoundOutcome::Running) && !hub.on_round(bot.id) {
                return o.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("la ronda no terminó");
    }

    #[tokio::test]
    async fn outside_active_hours_nothing_runs() {
        let (hub, coordi) = hub("");
        failed_task(&hub, "Arreglar la CI", utc_ms("2026-12-04T20:00"));
        // A las 22:00 UTC (fuera de 09:00–21:00): ni comprobación ni turno.
        let out = hub.run_due_rounds(utc_ms("2026-12-04T22:00")).await;
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(hub.stored_round(coordi.id).last_check_ms, None);
        assert!(bot_posts(&hub, &coordi).is_empty());
        // Por la mañana sí.
        let out = hub.run_due_rounds(utc_ms("2026-12-05T09:00")).await;
        assert_eq!(out, vec![(coordi.id, RoundOutcome::Running)]);
        assert_eq!(settled(&hub, &coordi).await, RoundOutcome::Posted);
        // Apagada, nada.
        let mut config = hub.round_config(&coordi);
        config.enabled = false;
        hub.set_round(coordi.id, config, None, None).unwrap();
        assert!(
            hub.run_due_rounds(utc_ms("2026-12-05T12:00"))
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn no_new_signals_no_turn_and_a_new_one_gets_one_read_only_turn() {
        let (hub, coordi) = hub("");
        // Sin nada pendiente: sin turno.
        let t0 = utc_ms("2026-12-04T10:00");
        assert_eq!(
            hub.run_due_rounds(t0).await,
            vec![(coordi.id, RoundOutcome::Quiet)]
        );
        assert!(bot_posts(&hub, &coordi).is_empty());
        // Antes de que pase el intervalo, ni se mira.
        assert!(hub.run_due_rounds(t0 + 5 * 60_000).await.is_empty());

        // Una tarea fallida: una ronda con turno, de solo lectura y en su sesión aparte.
        failed_task(&hub, "Arreglar la CI", t0);
        let t1 = t0 + 15 * 60_000;
        assert_eq!(
            hub.run_due_rounds(t1).await,
            vec![(coordi.id, RoundOutcome::Running)]
        );
        assert_eq!(settled(&hub, &coordi).await, RoundOutcome::Posted);
        let posts = bot_posts(&hub, &coordi);
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert!(
            posts[0].contains("[nuevo] Tarea fallida: «Arreglar la CI»"),
            "{posts:?}"
        );
        assert!(posts[0].contains("NO_REPLY"), "{posts:?}");
        let engine = hub.engine_for(&coordi).await.unwrap();
        assert_eq!(
            hub.db(|s| s.engine_session(coordi.id, coordi.channel_id.unwrap(), engine.name()))
                .unwrap(),
            None,
            "la ronda no guarda sesión del motor"
        );

        // La misma señal en la ronda siguiente: sin turno.
        let t2 = t1 + 15 * 60_000;
        assert_eq!(
            hub.run_due_rounds(t2).await,
            vec![(coordi.id, RoundOutcome::Quiet)]
        );
        assert_eq!(bot_posts(&hub, &coordi).len(), 1);

        // Otra tarea fallida: turno otra vez, con solo la nueva marcada.
        failed_task(&hub, "Subir la versión", t2);
        let t3 = t2 + 15 * 60_000;
        assert_eq!(
            hub.run_due_rounds(t3).await,
            vec![(coordi.id, RoundOutcome::Running)]
        );
        settled(&hub, &coordi).await;
        let posts = bot_posts(&hub, &coordi);
        assert_eq!(posts.len(), 2);
        assert!(posts[1].contains("[nuevo] Tarea fallida: «Subir la versión»"));
        assert!(posts[1].contains("- Tarea fallida: «Arreglar la CI»"));
    }

    #[tokio::test]
    async fn round_turn_is_read_only_and_no_reply_posts_nothing() {
        let (hub, coordi) = hub("[fake] /modo");
        let (_, turn) = hub
            .check_round(&coordi, utc_ms("2026-12-04T10:00"), true)
            .await
            .unwrap();
        let (_, status) = hub
            .await_turn(turn.unwrap(), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(
            status,
            TurnStatus::Done {
                text: "solo lectura".into()
            }
        );
        assert_eq!(settled(&hub, &coordi).await, RoundOutcome::Posted);
        assert_eq!(bot_posts(&hub, &coordi), vec!["solo lectura".to_owned()]);
        // Escribir, no.
        hub.set_round(
            coordi.id,
            hub.round_config(&coordi),
            Some("[fake] /write a.txt hola".into()),
            None,
        )
        .unwrap();
        let (_, turn) = hub
            .check_round(&coordi, utc_ms("2026-12-04T11:00"), true)
            .await
            .unwrap();
        let (_, status) = hub
            .await_turn(turn.unwrap(), Duration::from_secs(10))
            .await
            .unwrap();
        assert!(
            matches!(&status, TurnStatus::Done { text } if text.contains("no tiene permiso")),
            "{status:?}"
        );
        settled(&hub, &coordi).await;

        // NO_REPLY: hay turno, pero no se publica nada.
        hub.set_round(
            coordi.id,
            hub.round_config(&coordi),
            Some("[fake] /say NO_REPLY".into()),
            None,
        )
        .unwrap();
        let before = bot_posts(&hub, &coordi).len();
        let mut events = hub.subscribe();
        let (_, turn) = hub
            .check_round(&coordi, utc_ms("2026-12-04T12:00"), false)
            .await
            .unwrap();
        hub.await_turn(turn.unwrap(), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(settled(&hub, &coordi).await, RoundOutcome::Silent);
        assert_eq!(bot_posts(&hub, &coordi).len(), before);
        let mut patrolled = false;
        while let Ok(ev) = events.try_recv() {
            match ev {
                Event::MessageDone { .. } | Event::MessageCreated { .. } => {
                    panic!("una ronda en silencio no publica nada: {ev:?}")
                }
                Event::BotStateChanged {
                    state: BotState::Patrolling,
                    ..
                } => patrolled = true,
                _ => {}
            }
        }
        assert!(patrolled, "la mascota sale «de ronda»");
    }

    #[tokio::test]
    async fn silent_round_does_not_consume_pending_engine_return() {
        let (hub, bot) = hub("[fake] /say NO_REPLY");
        let channel = bot.channel_id.unwrap();
        let snapshot = hub
            .db(|s| s.primary_engine_snapshot(bot.id))
            .unwrap()
            .unwrap();
        let reply = Message {
            id: Uuid::now_v7(),
            channel_id: channel,
            author: Author::Bot { bot_id: bot.id },
            text: "respuesta de respaldo".into(),
            client_id: None,
            engine: Some("fake".into()),
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        hub.db(|s| {
            s.insert_visible_reply(
                &reply,
                omabot_store::VisibleReplyRole::Fallback {
                    revision: snapshot.revision,
                    primary_engine: "fake",
                    primary_model: None,
                },
            )
        })
        .unwrap();
        let before = hub.db(|s| s.recent_messages(channel, 100)).unwrap().len();
        let mut events = hub.subscribe();
        let (_, turn) = hub
            .check_round(&bot, utc_ms("2026-12-04T12:00"), true)
            .await
            .unwrap();
        hub.await_turn(turn.unwrap(), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(settled(&hub, &bot).await, RoundOutcome::Silent);
        assert_eq!(
            hub.db(|s| s.recent_messages(channel, 100)).unwrap().len(),
            before
        );
        while let Ok(event) = events.try_recv() {
            assert!(!matches!(
                event,
                Event::MessageCreated { .. } | Event::MessageDone { .. }
            ));
        }
        let mut next = reply.clone();
        next.id = Uuid::now_v7();
        let mut notice = next.clone();
        notice.id = Uuid::now_v7();
        notice.author = Author::System;
        notice.engine = None;
        assert!(
            hub.db(|s| s.insert_visible_reply(
                &next,
                omabot_store::VisibleReplyRole::Primary {
                    revision: snapshot.revision,
                    primary_engine: "fake",
                    primary_model: None,
                    notice: &notice,
                }
            ))
            .unwrap()
        );
    }

    #[tokio::test]
    async fn busy_or_talking_bots_are_left_alone() {
        let (hub, coordi) = hub("");
        let now = utc_ms("2026-12-04T10:00");
        failed_task(&hub, "Arreglar la CI", now - HOUR_MS);
        hub.db(|s| {
            s.insert_message(&Message {
                id: Uuid::now_v7(),
                channel_id: coordi.channel_id.unwrap(),
                author: Author::Human,
                text: "¿cómo vamos?".into(),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: now - 60_000,
                attachments: vec![],
            })
        })
        .unwrap();
        assert_eq!(
            hub.run_due_rounds(now).await,
            vec![(coordi.id, RoundOutcome::Busy)]
        );
        assert!(bot_posts(&hub, &coordi).is_empty());
        // A mano, la persona sabe lo que pide: pero no se mete en medio de un turno.
        assert!(matches!(
            hub.check_round(&coordi, now, true).await,
            Err((ErrorCode::Conflict, _))
        ));
        // Se reintenta a los 10 min aunque el intervalo sea de 15; ya en calma, hay ronda.
        assert!(hub.run_due_rounds(now + 5 * 60_000).await.is_empty());
        assert_eq!(
            hub.run_due_rounds(now + BUSY_RETRY_MS + 1).await,
            vec![(coordi.id, RoundOutcome::Running)]
        );
        settled(&hub, &coordi).await;
    }

    fn proposal(kind: SuggestionKind, title: &str, target: Option<BotId>) -> NewSuggestion {
        NewSuggestion {
            kind,
            title: title.into(),
            detail: "Lleva dos días parado.".into(),
            target,
            task_id: None,
            resume_task: false,
            skill: None,
        }
    }

    #[tokio::test]
    async fn the_same_suggestion_is_not_repeated_and_a_rejected_one_waits() {
        let (hub, coordi) = hub("");
        let pixel = hub.test_bot("Pixel", &[]);
        let t0 = utc_ms("2026-12-04T10:00");
        let s = hub
            .propose_suggestion(
                &coordi,
                proposal(SuggestionKind::Nudge, "Retomar el PR #12", Some(pixel.id)),
                t0,
            )
            .unwrap();
        assert_eq!(s.state, SuggestionState::Pending);
        // La misma (aunque cambie la forma) en menos de 24 h: no.
        let again = hub.propose_suggestion(
            &coordi,
            proposal(SuggestionKind::Nudge, "retomar el PR 12", Some(pixel.id)),
            t0 + HOUR_MS,
        );
        assert!(
            matches!(&again, Err((ErrorCode::Conflict, m)) if m.contains("no lo repitas")),
            "{again:?}"
        );
        // Otra distinta, sí; un empujón sin bot, no.
        hub.propose_suggestion(
            &coordi,
            proposal(
                SuggestionKind::FollowUp,
                "Preguntar por el despliegue",
                None,
            ),
            t0,
        )
        .unwrap();
        assert!(
            hub.propose_suggestion(&coordi, proposal(SuggestionKind::Nudge, "x", None), t0)
                .is_err()
        );
        // Descartada: ni al día siguiente ni a los seis días; a los ocho, sí.
        hub.reject_suggestion(s.id).await.unwrap();
        for later in [25 * HOUR_MS, 6 * DAY_MS] {
            let r = hub.propose_suggestion(
                &coordi,
                proposal(SuggestionKind::Nudge, "Retomar el PR #12", Some(pixel.id)),
                t0 + later,
            );
            assert!(
                matches!(&r, Err((ErrorCode::Conflict, m)) if m.contains("descartó")),
                "{r:?}"
            );
        }
        hub.propose_suggestion(
            &coordi,
            proposal(SuggestionKind::Nudge, "Retomar el PR #12", Some(pixel.id)),
            t0 + 8 * DAY_MS,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn accepting_does_what_the_card_says() {
        let (hub, coordi) = hub("");
        let pixel = hub.test_bot("Pixel", &[]);
        let s = hub
            .propose_suggestion(
                &coordi,
                proposal(
                    SuggestionKind::Task,
                    "Documentar las rondas",
                    Some(pixel.id),
                ),
                now_ms(),
            )
            .unwrap();
        // Sale en la bandeja «Te necesita» (#83) mientras está pendiente.
        let (items, _) = hub.attention().unwrap();
        let item = items
            .iter()
            .find(|i| i.kind == omabot_proto::AttentionKind::Suggestion)
            .expect("la sugerencia está en la bandeja");
        assert_eq!(item.ref_id, Some(s.id.to_string()));
        assert_eq!(item.source, "task");
        assert!(
            item.title.contains("Documentar las rondas"),
            "{}",
            item.title
        );
        let done = hub.accept_suggestion(s.id).await.unwrap();
        let (items, _) = hub.attention().unwrap();
        assert!(
            !items
                .iter()
                .any(|i| i.kind == omabot_proto::AttentionKind::Suggestion)
        );
        assert_eq!(done.state, SuggestionState::Accepted);
        let tasks = hub.list_tasks(None, Some(pixel.id)).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].title, "Documentar las rondas");
        assert_eq!(tasks[0].state, TaskState::Assigned);
        assert_eq!(tasks[0].created_by_bot_id, Some(coordi.id));
        assert!(done.result.unwrap().contains(&tasks[0].id.to_string()));
        assert!(matches!(
            hub.reject_suggestion(s.id).await,
            Err((ErrorCode::Conflict, _))
        ));
        // Un empujón deja un aviso en el canal de Pixel.
        let nudge = hub
            .propose_suggestion(
                &coordi,
                proposal(SuggestionKind::Nudge, "Retomar la tarea", Some(pixel.id)),
                now_ms(),
            )
            .unwrap();
        hub.accept_suggestion(nudge.id).await.unwrap();
        let notices: Vec<String> = hub
            .db(|s| s.recent_messages(pixel.channel_id.unwrap(), 50))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::System)
            .map(|m| m.text)
            .collect();
        assert!(
            notices.iter().any(|t| t.contains("te da un empujón")
                && t.contains("Retomar la tarea")
                && t.contains("Lleva dos días parado.")),
            "{notices:?}"
        );
    }

    #[test]
    fn signals_cover_the_team_for_the_coordinator_and_only_mine_otherwise() {
        let (hub, coordi) = hub("");
        let pixel = hub.test_bot("Pixel", &[]);
        let now = utc_ms("2026-12-04T10:00");
        let t = failed_task(&hub, "Arreglar la CI", now - HOUR_MS);
        let mut stuck = failed_task(&hub, "Migrar la base", now - 3 * HOUR_MS);
        stuck.state = TaskState::InProgress;
        stuck.assigned_bot_id = Some(pixel.id);
        hub.db(|s| s.update_task(&stuck)).unwrap();
        let keys = |b: &Bot| -> Vec<String> {
            hub.round_signals(b, now)
                .into_iter()
                .map(|s| s.key)
                .collect()
        };
        let team = keys(&coordi);
        assert!(team.contains(&format!("task_failed:{}", t.id)), "{team:?}");
        assert!(
            team.contains(&format!("task_stuck:{}", stuck.id)),
            "{team:?}"
        );
        assert_eq!(keys(&pixel), vec![format!("task_stuck:{}", stuck.id)]);
        // Recién tocada, no está atascada.
        assert!(hub.round_signals(&pixel, now - 2 * HOUR_MS).is_empty());
    }

    #[test]
    fn an_interrupted_round_is_dropped_not_resumed() {
        let (hub, coordi) = hub("");
        let mut stored = hub.stored_round(coordi.id);
        stored.last_outcome = Some(RoundOutcome::Running);
        stored.signal_keys = vec!["task_failed:x".into()];
        hub.db(|s| s.put_round(coordi.id, &stored)).unwrap();
        assert_eq!(hub.drop_interrupted_rounds(), 1);
        let after = hub.stored_round(coordi.id);
        assert_eq!(after.last_outcome, Some(RoundOutcome::Failed));
        assert!(
            after.signal_keys.is_empty(),
            "la próxima vuelve a mirarlo todo"
        );
        assert!(after.last_note.unwrap().contains("no se retoma"));
        assert!(!hub.on_round(coordi.id));
        // No queda nada que retomar.
        assert_eq!(hub.drop_interrupted_rounds(), 0);
    }

    #[test]
    fn doctor_says_who_is_on_rounds() {
        let (hub, coordi) = hub("");
        let c = hub.round_doctor_check();
        assert_eq!(c.id, "rounds");
        assert_eq!(c.status, omabot_proto::DoctorStatus::Ok);
        assert!(c.detail.contains(&coordi.name), "{}", c.detail);
        let mut stored = hub.stored_round(coordi.id);
        stored.last_outcome = Some(RoundOutcome::Unsupported);
        hub.db(|s| s.put_round(coordi.id, &stored)).unwrap();
        let c = hub.round_doctor_check();
        assert_eq!(c.status, omabot_proto::DoctorStatus::Warning);
        assert!(!c.critical);
    }

    #[test]
    fn person_edits_ronda_md_with_a_version_check() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let first = hub.get_round(bot.id).unwrap();
        assert!(first.watch.is_empty() && !first.custom);
        assert_eq!(first.watch_version, omabot_proto::content_version(""));

        // Guardar solo RONDA.md (con la configuración de fábrica) no la fija.
        let saved = hub
            .set_round(
                bot.id,
                first.config.clone(),
                Some("Vigila la CI de main".into()),
                Some(first.watch_version.clone()),
            )
            .unwrap();
        assert_eq!(saved.watch, "Vigila la CI de main");
        assert!(!saved.custom, "{saved:?}");
        assert_ne!(saved.watch_version, first.watch_version);

        // Otra ventana con la versión vieja: conflicto y no se pisa nada.
        let err = hub
            .set_round(
                bot.id,
                first.config.clone(),
                Some("Otra cosa".into()),
                Some(first.watch_version.clone()),
            )
            .unwrap_err();
        assert_eq!(err.0, omabot_proto::ErrorCode::Conflict, "{err:?}");
        assert!(err.1.contains("RONDA.md"), "{}", err.1);
        assert_eq!(hub.get_round(bot.id).unwrap().watch, "Vigila la CI de main");

        // Con la versión al día, o sin versión («guardar igualmente»), se escribe.
        let again = hub
            .set_round(
                bot.id,
                first.config.clone(),
                Some("Vigila también los PR".into()),
                Some(saved.watch_version.clone()),
            )
            .unwrap();
        assert_eq!(again.watch, "Vigila también los PR");
        let forced = hub
            .set_round(bot.id, first.config.clone(), Some(String::new()), None)
            .unwrap();
        assert!(forced.watch.is_empty());

        // Cambiar la configuración sí la fija.
        let mut config = first.config.clone();
        config.interval_min = 120;
        assert!(hub.set_round(bot.id, config, None, None).unwrap().custom);

        // La protección de #343 sigue valiendo para los bots: su RONDA.md es una ruta
        // protegida para lo que escriban desde un turno.
        let none: Vec<String> = Vec::new();
        let p = crate::protected::Protected {
            home: None,
            data_dir: Some(&hub.config.data_dir),
            extra: &none,
        };
        let path = hub
            .config
            .data_dir
            .join("bots")
            .join(bot.id.to_string())
            .join(BOT_FILE_ROUND);
        assert!(crate::protected::reason(&path.to_string_lossy(), None, &p).is_some());
    }
}
