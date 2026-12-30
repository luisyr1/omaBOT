//! Línea de tiempo por bot y por tarea (#54), del lado del daemon.
//!
//! El `Hub` apunta aquí, por turno, los mensajes, la actividad de herramientas, los cambios
//! de estado, las cancelaciones y los errores, y los cambios de las tareas. Todo texto pasa
//! antes por [`crate::redact`]. Cada entrada se guarda en la tabla `timeline` y se anuncia
//! en vivo con `timeline_entry` (que no va al log de eventos).
//!
//! - **Tarea activa**: al empezar un turno se mira la tarea del bot (la más reciente que no
//!   esté cerrada ni `failed`) y todo lo del turno se enlaza a ella. Las herramientas de
//!   omaBOT que llevan `task_id` en los argumentos se enlazan a esa tarea.
//! - **Herramientas del motor**: `ToolUse` crea la entrada y `ToolResult` la completa con el
//!   resultado y la duración (se casan por nombre, en orden). Las de omaBOT por MCP se
//!   apuntan desde el daemon, que ve los argumentos y el resultado enteros; su `ToolUse` del
//!   motor no se repite.
//! - **Retención**: al arrancar y cada [`PRUNE_EVERY`] entradas se borran las de más de
//!   `OMABOT_TIMELINE_DAYS` días (30) y, si pasan de `OMABOT_TIMELINE_MAX` (200 000), las
//!   más antiguas.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use omabot_proto::{
    Author, BotId, BotState, DEFAULT_TIMELINE_LIMIT, Event, MAX_TIMELINE_LIMIT, Message, MessageId,
    Reply, Task, TaskId, TaskState, TimelineEntry, TimelineItem, ToolSource, TurnOrigin, now_ms,
};
use serde_json::Value;

use crate::hub::{Failure, Hub};
use crate::redact::{self, KnownSecrets};

/// Largo máximo (caracteres) de lo que se guarda de cada cosa.
pub const MAX_ARGS: usize = 400;
pub const MAX_RESULT: usize = 1500;
pub const MAX_MESSAGE: usize = 2000;
pub const MAX_ERROR: usize = 1000;
/// Nombre con el que se apunta el setup de un worktree (#312).
pub const SETUP_TOOL: &str = "worktree_setup";
/// Nombre con el que se apunta el envío de notas del diff al bot (#311).
pub const DIFF_NOTES_TOOL: &str = "diff_notes_send";
/// Nombre con el que se apunta el motor, el modelo y las herramientas de un turno de rutina
/// (#354).
pub const ROUTINE_ENGINE_TOOL: &str = "routine_engine";
/// Nombre con el que se apunta un aviso o un bloqueo del escáner de inyección (#71).
pub const INJECTION_TOOL: &str = "injection_scan";

/// Cada cuántas entradas nuevas se aplica la retención.
const PRUNE_EVERY: u64 = 500;
const DEFAULT_DAYS: u64 = 30;
const DEFAULT_MAX_ROWS: usize = 200_000;
/// Secretos exactos recordados como mucho (los del llavero que se han leído).
const MAX_KNOWN: usize = 64;

/// Retención de la línea de tiempo.
#[derive(Debug, Clone, Copy)]
pub struct Retention {
    pub max_age: Duration,
    pub max_rows: usize,
}

impl Retention {
    /// `OMABOT_TIMELINE_DAYS` y `OMABOT_TIMELINE_MAX` (valores inválidos: por defecto).
    pub fn from_env() -> Self {
        let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
        Self {
            max_age: Duration::from_secs(
                num("OMABOT_TIMELINE_DAYS")
                    .filter(|d| *d > 0)
                    .unwrap_or(DEFAULT_DAYS)
                    * 86_400,
            ),
            max_rows: num("OMABOT_TIMELINE_MAX")
                .filter(|n| *n > 0)
                .map_or(DEFAULT_MAX_ROWS, |n| n as usize),
        }
    }
}

/// Herramienta del motor que espera su resultado.
struct Pending {
    id: i64,
    tool: String,
    args: String,
    started: Instant,
    correlation_id: Option<String>,
}

/// Turno en curso de un bot.
struct Trace {
    turn_id: MessageId,
    task_id: Option<TaskId>,
    pending: Vec<Pending>,
}

struct KnownValue {
    value: String,
    vault: bool,
}

/// Estado en memoria de la línea de tiempo. Vive en el `Hub`.
pub struct Recorder {
    traces: Mutex<HashMap<BotId, Trace>>,
    known: Mutex<Vec<KnownValue>>,
    inserted: AtomicU64,
    retention: Retention,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Recorder {
    pub fn new(retention: Retention) -> Self {
        Self {
            traces: Mutex::new(HashMap::new()),
            known: Mutex::new(Vec::new()),
            inserted: AtomicU64::new(0),
            retention,
        }
    }

    /// Recuerda un secreto leído del llavero para redactarlo si aparece tal cual.
    pub fn remember_secret(&self, value: &str) {
        self.remember(value, false);
    }

    pub(crate) fn remember_vault_secret(&self, value: &str) {
        self.remember(value, true);
    }

    fn remember(&self, value: &str, vault: bool) {
        let mut known = lock(&self.known);
        if let Some(item) = known.iter_mut().find(|k| k.value == value) {
            item.vault |= vault;
        } else {
            if known.len() >= MAX_KNOWN {
                known.remove(0);
            }
            known.push(KnownValue {
                value: value.to_owned(),
                vault,
            });
        }
    }

    pub(crate) fn detects_vault_secret(&self, text: &str) -> bool {
        lock(&self.known)
            .iter()
            .any(|k| k.vault && redact::contains_known(text, &k.value))
    }
}

/// ¿Es una herramienta de omaBOT vista desde el motor? (`mcp__omabot__…` en Claude,
/// `omabot:…` en Codex.) Esas se apuntan desde el daemon.
pub fn is_omabot_tool(tool: &str, detail: &str) -> bool {
    let server = crate::tools::MCP_SERVER_NAME;
    tool.starts_with(&format!("mcp__{server}__"))
        || (tool == "mcp_tool_call" && detail.starts_with(&format!("{server}:")))
}

/// Argumentos de una herramienta de omaBOT en una línea (JSON compacto).
fn json_args(args: &Value) -> String {
    match args {
        Value::Object(m) if m.is_empty() => String::new(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Tarea a la que se refieren los argumentos (`task_id`), si la hay.
fn task_in_args(args: &Value) -> Option<TaskId> {
    args.get("task_id")?.as_str()?.parse().ok()
}

impl KnownSecrets for Hub {
    fn known_secrets(&self) -> Vec<String> {
        let mut known: Vec<_> = lock(&self.timeline.known)
            .iter()
            .map(|k| k.value.clone())
            .collect();
        known.extend(self.tools.live_tokens());
        known
    }
}

impl Hub {
    /// Redacta `text` con los patrones de secretos, los secretos leídos del llavero y los
    /// tokens de herramientas vivos.
    pub(crate) fn redact(&self, text: &str) -> String {
        redact::redact(text, &self.known_secrets()).into_owned()
    }

    /// Aplica el mismo filtro que a los datos estructurados devueltos por las herramientas.
    pub(crate) fn redact_json(&self, value: Value) -> Value {
        redact::model_json(value, &self.known_secrets())
    }

    fn summarize(&self, text: &str, max: usize) -> (String, bool) {
        redact::clip(self.redact(text.trim()).as_str(), max)
    }

    /// Guarda una entrada y la anuncia. Un fallo del store no para el turno: se apunta en el
    /// log del daemon.
    pub(crate) fn record(
        &self,
        bot_id: Option<BotId>,
        task_id: Option<TaskId>,
        turn_id: Option<MessageId>,
        item: TimelineItem,
    ) -> Option<TimelineEntry> {
        let entry = match self.db(|s| s.insert_timeline(now_ms(), bot_id, task_id, turn_id, &item))
        {
            Ok(e) => e,
            Err(e) => {
                tracing::error!("no se pudo guardar en la línea de tiempo: {e}");
                return None;
            }
        };
        self.publish_timeline_entry(entry.clone());
        Some(entry)
    }

    pub(crate) fn publish_timeline_entry(&self, entry: TimelineEntry) {
        if self.timeline.inserted.fetch_add(1, Ordering::Relaxed) % PRUNE_EVERY == PRUNE_EVERY - 1 {
            self.prune_timeline();
        }
        self.emit(Event::TimelineEntry { entry });
    }

    /// Aplica la retención.
    pub(crate) fn prune_timeline(&self) {
        let r = self.timeline.retention;
        let before = now_ms() - r.max_age.as_millis() as i64;
        match self.db(|s| s.prune_timeline(before, r.max_rows)) {
            Ok(0) => {}
            Ok(n) => tracing::info!(n, "línea de tiempo: entradas antiguas borradas"),
            Err(e) => tracing::warn!("no se pudo podar la línea de tiempo: {e}"),
        }
    }

    /// Tarea activa de un bot: la más reciente asignada a él que no esté cerrada ni fallida.
    pub(crate) fn active_task(&self, bot_id: BotId) -> Option<Task> {
        let active = |state: TaskState| !state.is_terminal() && state != TaskState::Failed;
        self.db(|s| s.tasks_in(Some(bot_id), active))
            .ok()?
            .into_iter()
            .next()
    }

    pub(crate) fn trace_turn_with_task(
        &self,
        bot_id: BotId,
        turn_id: MessageId,
        prompt: &Message,
        task_id: Option<TaskId>,
    ) {
        lock(&self.timeline.traces).insert(
            bot_id,
            Trace {
                turn_id,
                task_id,
                pending: Vec::new(),
            },
        );
        let origin = self.turn_origin(turn_id);
        self.record_message_from(bot_id, prompt, origin);
    }

    /// Aviso del daemon en la línea de tiempo del turno en curso del bot.
    pub(crate) fn record_notice(&self, bot_id: BotId, text: &str) {
        let (turn, task) = self.turn_of(bot_id);
        let (message, _) = self.summarize(text, MAX_ERROR);
        self.record(Some(bot_id), task, turn, TimelineItem::Error { message });
    }

    /// Con qué motor, modelo y herramientas corre el turno de rutina en curso del bot (#354).
    pub(crate) fn record_turn_engine(&self, bot_id: BotId, detail: &str) {
        let (turn, task) = self.turn_of(bot_id);
        let (args, _) = self.summarize(detail, MAX_ARGS);
        self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: ROUTINE_ENGINE_TOOL.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: None,
                is_error: false,
                duration_ms: None,
            },
        );
    }

    /// Pone a `bot_id` en el turno `turn_id` sin apuntar nada (tests).
    #[cfg(test)]
    pub(crate) fn set_current_turn_for_tests(&self, bot_id: BotId, turn_id: MessageId) {
        lock(&self.timeline.traces).insert(
            bot_id,
            Trace {
                turn_id,
                task_id: None,
                pending: Vec::new(),
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn set_current_task_for_tests(&self, bot_id: BotId, task_id: Option<TaskId>) {
        if let Some(trace) = lock(&self.timeline.traces).get_mut(&bot_id) {
            trace.task_id = task_id;
        }
    }

    /// Termina el seguimiento del turno (si sigue siendo el del bot).
    pub(crate) fn untrace_turn(&self, bot_id: BotId, turn_id: MessageId) {
        let mut traces = lock(&self.timeline.traces);
        if traces.get(&bot_id).is_some_and(|t| t.turn_id == turn_id) {
            traces.remove(&bot_id);
        }
    }

    /// Turno en curso y tarea activa de un bot, si está en un turno.
    pub(crate) fn turn_of(&self, bot_id: BotId) -> (Option<MessageId>, Option<TaskId>) {
        lock(&self.timeline.traces)
            .get(&bot_id)
            .map_or((None, None), |t| (Some(t.turn_id), t.task_id))
    }

    /// Mensaje que recibe o da un bot.
    pub(crate) fn record_message(&self, bot_id: BotId, m: &Message) {
        self.record_message_from(bot_id, m, None);
    }

    /// Como [`Hub::record_message`], con el origen del turno que abre (#342).
    fn record_message_from(&self, bot_id: BotId, m: &Message, origin: Option<TurnOrigin>) {
        let (turn, task) = self.turn_of(bot_id);
        let (text, truncated) = self.summarize(&m.text, MAX_MESSAGE);
        self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Message {
                message_id: m.id,
                channel_id: m.channel_id,
                author: m.author.clone(),
                text,
                truncated,
                origin,
            },
        );
    }

    /// `ToolUse` del motor. Devuelve el resumen de argumentos ya redactado (para el evento
    /// `tool_activity`).
    pub(crate) fn record_engine_tool(&self, bot_id: BotId, tool: &str, detail: &str) -> String {
        self.record_engine_tool_correlated(bot_id, tool, detail, None, true)
    }

    /// Registra el inicio MCP. Solo conserva una correlación en memoria; nunca va al evento
    /// de línea de tiempo ni a la actividad visible.
    pub(crate) fn record_engine_tool_correlated(
        &self,
        bot_id: BotId,
        tool: &str,
        detail: &str,
        correlation_id: Option<&str>,
        track_result: bool,
    ) -> String {
        // Una web o una búsqueda traen texto de fuera: el turno queda contaminado (#342).
        // Las de omaBOT se apuntan al llamarlas, después de decidir si salen (#1653): aquí
        // se contaminarían a sí mismas antes de esa decisión.
        if !is_omabot_tool(tool, detail) {
            if tool == "mcp_tool_call" {
                self.taint_turn(bot_id, "solicitó contenido externo con MCP");
            } else {
                self.note_engine_tool_for_taint(bot_id, tool, detail);
            }
        }
        let (args, _) = self.summarize(detail, MAX_ARGS);
        if is_omabot_tool(tool, detail) {
            return engine_tool_activity_detail(tool, detail, &args);
        }
        let (turn, task) = self.turn_of(bot_id);
        let entry = self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: tool.to_owned(),
                source: ToolSource::Engine,
                args: args.clone(),
                result: None,
                is_error: false,
                duration_ms: None,
            },
        );
        if track_result
            && let Some(entry) = entry
            && let Some(trace) = lock(&self.timeline.traces).get_mut(&bot_id)
        {
            trace.pending.push(Pending {
                id: entry.id,
                tool: tool.to_owned(),
                args: args.clone(),
                started: Instant::now(),
                correlation_id: correlation_id.map(str::to_owned),
            });
        }
        args
    }

    /// Completa solo la llamada MCP con esta identidad; nunca toma la primera herramienta
    /// pendiente del mismo nombre. Sin identidad, registra un resultado independiente.
    pub(crate) fn record_engine_result_correlated(
        &self,
        bot_id: BotId,
        tool: &str,
        correlation_id: Option<&str>,
        output: &str,
        is_error: bool,
    ) {
        let Some(correlation_id) = correlation_id else {
            self.record_unmatched_engine_result(bot_id, tool, output, is_error);
            return;
        };
        let pending = {
            let mut traces = lock(&self.timeline.traces);
            traces.get_mut(&bot_id).and_then(|trace| {
                trace
                    .pending
                    .iter()
                    .position(|p| p.correlation_id.as_deref() == Some(correlation_id))
                    .map(|index| trace.pending.remove(index))
            })
        };
        if let Some(pending) = pending {
            self.settle_engine_result(pending, output, is_error);
        } else if is_error {
            // Una llamada propia puede fallar antes de que su servidor registre la actividad.
            // Conserva el diagnóstico independiente sin cerrar otra llamada pendiente.
            self.record_unmatched_engine_result(bot_id, tool, output, true);
        }
    }

    fn record_unmatched_engine_result(
        &self,
        bot_id: BotId,
        tool: &str,
        output: &str,
        is_error: bool,
    ) {
        let (result, _) = self.summarize(output, MAX_RESULT);
        let (turn, task) = self.turn_of(bot_id);
        self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: tool.to_owned(),
                source: ToolSource::Engine,
                args: String::new(),
                result: Some(result),
                is_error,
                duration_ms: None,
            },
        );
    }

    fn settle_engine_result(&self, pending: Pending, output: &str, is_error: bool) {
        let (result, _) = self.summarize(output, MAX_RESULT);
        let item = TimelineItem::Tool {
            tool: pending.tool,
            source: ToolSource::Engine,
            args: pending.args,
            result: Some(result),
            is_error,
            duration_ms: Some(pending.started.elapsed().as_millis() as u64),
        };
        match self.db(|s| s.update_timeline(pending.id, &item)) {
            Ok(Some(entry)) => self.emit(Event::TimelineEntry { entry }),
            Ok(None) => {}
            Err(e) => tracing::error!("no se pudo completar la línea de tiempo: {e}"),
        }
    }

    /// Espera al reinicio del límite de uso del motor (#39) que empieza ahora y dura `wait`:
    /// una herramienta del motor con `duration_ms` = la espera prevista y la reserva del lote
    /// si la hay ([`Hub::settle_usage_wait`]). Al arrancar, una sin resultado (o con la marca
    /// del apagado) es una espera que se quedó a medias y se retoma (#25). Devuelve los
    /// argumentos redactados y la entrada.
    pub(crate) fn record_usage_wait(
        &self,
        bot_id: BotId,
        tool: &str,
        detail: &str,
        wait: Duration,
        reservation: Option<&str>,
    ) -> (String, Option<TimelineEntry>) {
        let (args, _) = self.summarize(detail, MAX_ARGS);
        let (turn, task) = self.turn_of(bot_id);
        let entry = self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: tool.to_owned(),
                source: ToolSource::Engine,
                args: args.clone(),
                result: reservation.map(str::to_owned),
                is_error: false,
                duration_ms: Some(wait.as_millis() as u64),
            },
        );
        (args, entry)
    }

    /// Cierra una espera de [`Hub::record_usage_wait`] con `result`.
    pub(crate) fn settle_usage_wait(&self, entry: &TimelineEntry, result: &str) {
        let TimelineItem::Tool {
            tool,
            source,
            args,
            is_error,
            duration_ms,
            ..
        } = entry.item.clone()
        else {
            return;
        };
        let item = TimelineItem::Tool {
            tool,
            source,
            args,
            result: Some(result.to_owned()),
            is_error,
            duration_ms,
        };
        match self.db(|s| s.update_timeline(entry.id, &item)) {
            Ok(Some(entry)) => self.emit(Event::TimelineEntry { entry }),
            Ok(None) => {}
            Err(e) => tracing::error!("no se pudo completar la línea de tiempo: {e}"),
        }
    }

    /// `ToolResult` del motor: completa la primera herramienta pendiente con ese nombre.
    pub(crate) fn record_engine_result(
        &self,
        bot_id: BotId,
        tool: &str,
        output: &str,
        is_error: bool,
    ) {
        let pending = {
            let mut traces = lock(&self.timeline.traces);
            let Some(trace) = traces.get_mut(&bot_id) else {
                return;
            };
            let Some(i) = trace
                .pending
                .iter()
                .position(|p| p.correlation_id.is_none() && p.tool == tool)
            else {
                return;
            };
            trace.pending.remove(i)
        };
        self.settle_engine_result(pending, output, is_error);
    }

    /// Llamada a una herramienta de omaBOT (por MCP), con su resultado.
    pub(crate) fn record_omabot_tool(
        &self,
        bot_id: BotId,
        tool: &str,
        args: &Value,
        result: &str,
        is_error: bool,
        elapsed: Duration,
    ) {
        let (turn, active) = self.turn_of(bot_id);
        let task = task_in_args(args).or(active);
        // Al serializar, los escapes JSON pueden romper la coincidencia con un secreto.
        let safe_args = self.redact_json(args.clone());
        let (args, _) = self.summarize(&json_args(&safe_args), MAX_ARGS);
        let (result, _) = self.summarize(result, MAX_RESULT);
        self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: tool.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: Some(result),
                is_error,
                duration_ms: Some(elapsed.as_millis() as u64),
            },
        );
    }

    /// Petición de permiso del motor (#70) al llegar: una entrada de `approval_prompt` sin
    /// resultado, con la herramienta y el resumen ya redactado. Devuelve su id para
    /// completarla con [`Hub::record_permission_decision`].
    pub(crate) fn record_permission_request(&self, bot_id: BotId, summary: &str) -> Option<i64> {
        let (turn, task) = self.turn_of(bot_id);
        let (args, _) = self.summarize(summary, MAX_ARGS);
        self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: crate::tools::APPROVAL_PROMPT_TOOL.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: None,
                is_error: false,
                duration_ms: None,
            },
        )
        .map(|e| e.id)
    }

    /// Decisión sobre una petición de permiso del motor: completa la entrada de
    /// [`Hub::record_permission_request`] (o crea una si no se pudo guardar). Una negativa va
    /// como error, para que se vea.
    pub(crate) fn record_permission_decision(
        &self,
        bot_id: BotId,
        entry: Option<i64>,
        summary: &str,
        decision: &str,
        allowed: bool,
        elapsed: Duration,
    ) {
        let (args, _) = self.summarize(summary, MAX_ARGS);
        let (result, _) = self.summarize(decision, MAX_RESULT);
        let item = TimelineItem::Tool {
            tool: crate::tools::APPROVAL_PROMPT_TOOL.to_owned(),
            source: ToolSource::Omabot,
            args,
            result: Some(result),
            is_error: !allowed,
            duration_ms: Some(elapsed.as_millis() as u64),
        };
        let Some(id) = entry else {
            let (turn, task) = self.turn_of(bot_id);
            self.record(Some(bot_id), task, turn, item);
            return;
        };
        match self.db(|s| s.update_timeline(id, &item)) {
            Ok(Some(entry)) => self.emit(Event::TimelineEntry { entry }),
            Ok(None) => {}
            Err(e) => tracing::error!("no se pudo completar la línea de tiempo: {e}"),
        }
    }

    /// El escáner de inyección (#71) ha saltado en el turno en curso del bot: una entrada de
    /// [`INJECTION_TOOL`] con el origen como argumento y qué ha visto como resultado. Sale como
    /// error para que se vea.
    pub(crate) fn record_injection(&self, bot_id: BotId, report: &crate::injection::Report) {
        let (turn, task) = self.turn_of(bot_id);
        let (args, _) = self.summarize(&report.origin, MAX_ARGS);
        let (result, _) = self.summarize(&report.summary(), MAX_RESULT);
        self.record(
            Some(bot_id),
            task,
            turn,
            TimelineItem::Tool {
                tool: INJECTION_TOOL.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: Some(result),
                is_error: true,
                duration_ms: None,
            },
        );
    }

    /// Cambio de estado de la mascota (salvo `listening`, que es transitorio).
    pub(crate) fn record_state(&self, bot_id: BotId, state: BotState) {
        if state == BotState::Listening {
            return;
        }
        let (turn, task) = self.turn_of(bot_id);
        self.record(Some(bot_id), task, turn, TimelineItem::State { state });
    }

    /// Turno cancelado (`text`: lo que llevaba escrito).
    pub(crate) fn record_cancelled(&self, bot_id: BotId, turn_id: MessageId, text: &str) {
        let (_, task) = self.turn_of(bot_id);
        let (text, _) = self.summarize(text, MAX_MESSAGE);
        self.record(
            Some(bot_id),
            task,
            Some(turn_id),
            TimelineItem::Cancelled { text },
        );
    }

    /// Error de un turno o aviso del daemon. Devuelve el mensaje ya redactado.
    pub(crate) fn record_error(
        &self,
        bot_id: Option<BotId>,
        turn_id: Option<MessageId>,
        task_id: Option<TaskId>,
        message: &str,
    ) -> String {
        let redacted = self.redact(message);
        if let Some(bot) = bot_id {
            let (_, active) = self.turn_of(bot);
            let (msg, _) = redact::clip(&redacted, MAX_ERROR);
            self.record(
                Some(bot),
                task_id.or(active),
                turn_id,
                TimelineItem::Error { message: msg },
            );
        }
        redacted
    }

    /// Setup del worktree de una tarea (#312), como la herramienta `worktree_setup` del bot
    /// asignado: el comando, el final de la salida (redactados) y si falló.
    pub(crate) fn record_setup(
        &self,
        task: &Task,
        command: &str,
        result: &crate::wtsetup::SetupResult,
    ) {
        let Some(bot) = task.assigned_bot_id else {
            return;
        };
        let (args, _) = self.summarize(command, MAX_ARGS);
        let (output, _) = self.summarize(&result.output, MAX_RESULT);
        let verdict = if result.ok {
            "OK".to_owned()
        } else if result.timed_out {
            "PLAZO AGOTADO".to_owned()
        } else {
            format!(
                "FALLA (código {})",
                result
                    .code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "señal".into())
            )
        };
        self.record(
            Some(bot),
            Some(task.id),
            None,
            TimelineItem::Tool {
                tool: SETUP_TOOL.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: Some(format!("{verdict}\n{output}").trim().to_owned()),
                is_error: !result.ok,
                duration_ms: Some(result.millis),
            },
        );
    }

    /// La persona manda al bot `bot` las notas del diff de la tarea (#311): cuántas y dónde.
    pub(crate) fn record_diff_notes(&self, task: &Task, bot: BotId, places: &[String]) {
        let (args, _) = self.summarize(&format!("{} notas", places.len()), MAX_ARGS);
        let (result, _) = self.summarize(
            &format!("Enviadas al bot en un aviso: {}", places.join(", ")),
            MAX_RESULT,
        );
        self.record(
            Some(bot),
            Some(task.id),
            None,
            TimelineItem::Tool {
                tool: DIFF_NOTES_TOOL.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: Some(result),
                is_error: false,
                duration_ms: None,
            },
        );
    }

    /// La persona aprueba el merge del PR de la tarea (#68): qué cabecera, desde qué cliente y
    /// qué ha pasado.
    pub(crate) fn record_merge_approval(&self, task: &Task, a: &omabot_proto::MergeApproval) {
        let (args, _) = self.summarize(
            &format!(
                "PR #{} en {} · aprobado por {}",
                a.pr_number,
                omabot_proto::short_sha(&a.head_sha),
                a.approved_by
            ),
            MAX_ARGS,
        );
        let verdict = match a.outcome {
            omabot_proto::MergeOutcomeKind::Merged => "Fusionado",
            omabot_proto::MergeOutcomeKind::Queued => "En la cola de merge de la forja",
            omabot_proto::MergeOutcomeKind::Refused => "Negado",
            omabot_proto::MergeOutcomeKind::Failed => "Ha fallado",
        };
        let text = match &a.detail {
            Some(d) => format!("{verdict}: {d}"),
            None => verdict.to_owned(),
        };
        let (result, _) = self.summarize(&text, MAX_RESULT);
        self.record(
            task.assigned_bot_id,
            Some(task.id),
            None,
            TimelineItem::Tool {
                tool: crate::hub::merge::MERGE_TOOL.to_owned(),
                source: ToolSource::Omabot,
                args,
                result: Some(result),
                is_error: !a.outcome.is_success(),
                duration_ms: None,
            },
        );
    }

    /// Una tarea se crea (`from: None`) o cambia. Se apunta en la del bot asignado.
    pub(crate) fn record_task(&self, task: &Task, from: Option<TaskState>) {
        let bot = task.assigned_bot_id.or(task.created_by_bot_id);
        let turn = bot.and_then(|b| self.turn_of(b).0);
        self.record(
            bot,
            Some(task.id),
            turn,
            TimelineItem::Task {
                title: task.title.clone(),
                state: task.state,
                from: from.filter(|f| *f != task.state),
            },
        );
    }

    /// Un intento de una tarea (#310) se abre, se recuerda o se cierra. Se apunta en la del
    /// trabajador y en la de la tarea.
    pub(crate) fn record_dispatch(&self, d: &omabot_proto::Dispatch) {
        let turn = self.turn_of(d.bot_id).0;
        let (summary, _) = self.summarize(d.summary.as_deref().unwrap_or_default(), MAX_ERROR);
        self.record(
            Some(d.bot_id),
            Some(d.task_id),
            turn,
            TimelineItem::Dispatch {
                dispatch_id: d.id,
                attempt: d.attempt,
                state: d.state,
                summary,
            },
        );
    }

    /// `bot_timeline` y `task_timeline`.
    pub(crate) fn timeline_page(
        &self,
        bot_id: Option<BotId>,
        task_id: Option<TaskId>,
        limit: Option<u32>,
        before: Option<i64>,
    ) -> Result<Reply, Failure> {
        let limit = limit
            .unwrap_or(DEFAULT_TIMELINE_LIMIT)
            .clamp(1, MAX_TIMELINE_LIMIT) as usize;
        let (entries, next_before) = match (bot_id, task_id) {
            (Some(bot), _) => {
                self.dbx(|s| s.get_bot(bot))?.ok_or_else(|| {
                    (
                        omabot_proto::ErrorCode::NotFound,
                        format!("no existe el bot {bot}"),
                    )
                })?;
                self.dbx(|s| s.bot_timeline(bot, before, limit))?
            }
            (None, Some(task)) => {
                self.dbx(|s| s.get_task(task))?.ok_or_else(|| {
                    (
                        omabot_proto::ErrorCode::NotFound,
                        format!("no existe la tarea {task}"),
                    )
                })?;
                self.dbx(|s| s.task_timeline(task, before, limit))?
            }
            (None, None) => {
                return Err((
                    omabot_proto::ErrorCode::BadRequest,
                    "indica bot_id o task_id".into(),
                ));
            }
        };
        Ok(Reply::Timeline {
            entries,
            next_before,
        })
    }
}

fn engine_tool_activity_detail(tool: &str, detail: &str, summarized: &str) -> String {
    let inbox_publish = tool.contains("work_inbox_publish")
        || (tool == "mcp_tool_call" && detail.contains("work_inbox_publish"));
    if inbox_publish {
        "Publica tareas en la bandeja de trabajo.".to_owned()
    } else if tool.contains("design_propose")
        || (tool == "mcp_tool_call" && detail.contains("design_propose"))
    {
        "Prepara la propuesta de un agente.".to_owned()
    } else {
        summarized.to_owned()
    }
}

/// Autor legible de una entrada de mensaje (para `bot_transcript`).
pub fn author_label(author: &Author, mut name_of: impl FnMut(BotId) -> String) -> String {
    match author {
        Author::Human => "Persona".to_owned(),
        Author::Bot { bot_id } => name_of(*bot_id),
        Author::System => "Sistema".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::After;
    use crate::hub::outflow::{Act, Verdict};
    use crate::tools::ok_result;
    use omabot_proto::{CAP_COORDINATION, Request};
    use serde_json::json;
    use std::sync::Arc;

    /// Escribe en el canal directo de `bot` y ejecuta el turno entero.
    async fn turn(hub: &Arc<Hub>, bot: &omabot_proto::Bot, text: &str) -> MessageId {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("sin turno")
        };
        hub.clone().run_turn(job).await;
        reply_id
    }

    async fn timeline(hub: &Hub, req: Request) -> (Vec<TimelineEntry>, Option<i64>) {
        match hub.handle(req).await.0 {
            Reply::Timeline {
                entries,
                next_before,
            } => (entries, next_before),
            other => panic!("{other:?}"),
        }
    }

    fn kinds(entries: &[TimelineEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match &e.item {
                TimelineItem::Tool { tool, .. } => format!("tool:{tool}"),
                TimelineItem::State { state } => format!("state:{}", state.as_str()),
                other => other.kind().to_owned(),
            })
            .collect()
    }

    // Partidos para que gitleaks no los tome por secretos de verdad.
    const GH: &str = concat!("gh", "p_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    const GITEA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[tokio::test]
    async fn a_turn_with_tools_fills_the_timeline_redacted_and_linked_to_its_task() {
        let hub = Hub::for_tests();
        let dev = hub.test_bot("Pixel", &[]);
        let mut events = hub.events_for_tests();

        // Sin tarea: entradas sin `task_id`.
        let cmd = format!("curl -H 'Authorization: token {GITEA}' https://x/{GH}");
        let reply_id = turn(&hub, &dev, &format!("/run {cmd}")).await;
        let (entries, next) = timeline(
            &hub,
            Request::BotTimeline {
                bot_id: dev.id,
                limit: None,
                before: None,
            },
        )
        .await;
        assert_eq!(next, None);
        assert_eq!(
            kinds(&entries),
            [
                "message",
                "state:thinking",
                "state:working",
                "tool:fake_think",
                "tool:fake_bash",
                "message",
                "state:idle"
            ]
        );
        assert!(entries.iter().all(|e| e.task_id.is_none()));
        assert!(entries[1..].iter().all(|e| e.turn_id == Some(reply_id)));
        let TimelineItem::Tool {
            args,
            result,
            is_error,
            duration_ms,
            source,
            ..
        } = &entries[4].item
        else {
            panic!()
        };
        assert_eq!(*source, ToolSource::Engine);
        assert!(!*is_error && duration_ms.is_some());
        // Los secretos no llegan ni a la base de datos ni a los eventos.
        let all = serde_json::to_string(&entries).unwrap();
        assert!(!all.contains(GH) && !all.contains(GITEA), "{all}");
        assert!(args.contains("Authorization: token [redactado]"), "{args}");
        assert!(result.as_deref().unwrap().contains("[redactado]"));
        let mut saw = (false, false);
        while let Ok(p) = events.try_recv() {
            // Los mensajes del chat van tal cual (son de la persona y del bot); la actividad
            // de herramientas y la línea de tiempo, redactadas.
            let line = serde_json::to_string(&p.event).unwrap();
            if matches!(
                p.event,
                Event::ToolActivity { .. } | Event::TimelineEntry { .. } | Event::Error { .. }
            ) {
                assert!(!line.contains(GH) && !line.contains(GITEA), "{line}");
            }
            match p.event {
                Event::ToolActivity { tool, detail, .. } if tool == "fake_bash" => {
                    assert!(detail.contains("[redactado]"));
                    saw.0 = true;
                }
                // El resultado llega como actualización de la misma entrada.
                Event::TimelineEntry { entry } if entry.id == entries[4].id => {
                    assert!(p.seq.is_none(), "no va al log");
                    saw.1 |= matches!(
                        entry.item,
                        TimelineItem::Tool {
                            result: Some(_),
                            ..
                        }
                    );
                }
                _ => {}
            }
        }
        assert_eq!(saw, (true, true));

        // Con una tarea activa, todo el turno se enlaza a ella.
        let task = hub
            .create_task(Task {
                id: uuid::Uuid::nil(),
                title: "Arreglar el README".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: Some(54),
                assigned_bot_id: Some(dev.id),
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
        let reply_id = turn(&hub, &dev, "/fail ya").await;
        let (entries, _) = timeline(
            &hub,
            Request::TaskTimeline {
                task_id: task.id,
                limit: None,
                before: None,
            },
        )
        .await;
        assert_eq!(
            kinds(&entries),
            [
                "task",
                "message",
                "state:thinking",
                "state:working",
                "tool:fake_think",
                "error",
                "state:error"
            ]
        );
        assert!(entries[1..].iter().all(|e| e.turn_id == Some(reply_id)));
        assert!(entries.iter().all(|e| e.bot_id == Some(dev.id)));

        // Paginación hacia atrás por bot.
        let (page, next) = timeline(
            &hub,
            Request::BotTimeline {
                bot_id: dev.id,
                limit: Some(3),
                before: None,
            },
        )
        .await;
        assert_eq!(kinds(&page), ["tool:fake_think", "error", "state:error"]);
        let (older, _) = timeline(
            &hub,
            Request::BotTimeline {
                bot_id: dev.id,
                limit: Some(2),
                before: next,
            },
        )
        .await;
        assert_eq!(kinds(&older), ["state:thinking", "state:working"]);

        // Peticiones a lo que no existe.
        let r = hub
            .handle(Request::TaskTimeline {
                task_id: uuid::Uuid::now_v7(),
                limit: None,
                before: None,
            })
            .await
            .0;
        assert!(matches!(r, Reply::Error { .. }), "{r:?}");
    }

    #[tokio::test]
    async fn omabot_tools_are_recorded_once_with_args_and_result() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        hub.test_set_caps(&coordi, &[CAP_COORDINATION]);
        let (_, data) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "task_create",
                    json!({"title": "Tarea", "description": format!("usa {GH}")}),
                )
                .await,
        );
        let task_id = data["task"]["id"].as_str().unwrap().to_owned();
        ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "task_update",
                    json!({"task_id": task_id, "state": "cancelled"}),
                )
                .await,
        );
        let (entries, _) = timeline(
            &hub,
            Request::BotTimeline {
                bot_id: coordi.id,
                limit: None,
                before: None,
            },
        )
        .await;
        assert_eq!(
            kinds(&entries),
            ["task", "tool:task_create", "task", "tool:task_update"]
        );
        let TimelineItem::Tool {
            args,
            result,
            source,
            ..
        } = &entries[1].item
        else {
            panic!()
        };
        assert_eq!(*source, ToolSource::Omabot);
        assert!(args.contains("[redactado]") && !args.contains(GH), "{args}");
        assert!(result.as_deref().unwrap().contains("Creada"));
        // `task_update` lleva `task_id`: se enlaza a esa tarea, y el cambio dice de dónde viene.
        let task_id: TaskId = task_id.parse().unwrap();
        assert_eq!(entries[3].task_id, Some(task_id));
        assert!(matches!(
            entries[2].item,
            TimelineItem::Task {
                state: TaskState::Cancelled,
                from: Some(TaskState::Pending),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn concurrent_mcp_results_close_only_their_correlated_activity() {
        for order in [["b", "a"], ["a", "b"]] {
            let hub = Hub::for_tests();
            let bot = hub.test_bot("Pixel", &[]);
            hub.set_current_turn_for_tests(bot.id, uuid::Uuid::now_v7());
            for id in ["a", "b"] {
                hub.record_engine_tool_correlated(
                    bot.id,
                    "mcp_tool_call",
                    &format!("inicio-{id}"),
                    Some(id),
                    true,
                );
            }
            let mut remaining = vec!["a", "b"];
            for id in order {
                hub.record_engine_result_correlated(
                    bot.id,
                    "mcp_tool_call",
                    Some(id),
                    &format!("resultado-{id}"),
                    false,
                );
                let traces = lock(&hub.timeline.traces);
                let pending = traces[&bot.id]
                    .pending
                    .iter()
                    .map(|p| p.correlation_id.clone().unwrap())
                    .collect::<Vec<_>>();
                remaining.retain(|pending_id| *pending_id != id);
                assert_eq!(pending, remaining);
            }
            let (entries, _) = timeline(
                &hub,
                Request::BotTimeline {
                    bot_id: bot.id,
                    limit: None,
                    before: None,
                },
            )
            .await;
            let mut settled = 0;
            for entry in entries {
                let TimelineItem::Tool { args, result, .. } = entry.item else {
                    continue;
                };
                if let Some(id) = args.strip_prefix("inicio-") {
                    let expected = format!("resultado-{id}");
                    assert_eq!(result.as_deref(), Some(expected.as_str()));
                    settled += 1;
                }
            }
            assert_eq!(settled, 2);
        }
    }

    #[tokio::test]
    async fn unmatched_mcp_failure_is_recorded_without_closing_another_call() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        hub.set_current_turn_for_tests(bot.id, uuid::Uuid::now_v7());
        hub.record_engine_tool_correlated(
            bot.id,
            "mcp_tool_call",
            "inicio-externo",
            Some("external-call"),
            true,
        );

        hub.record_engine_result_correlated(
            bot.id,
            "mcp_tool_call",
            Some("own-call-without-start"),
            "fallo MCP neutral",
            true,
        );

        {
            let traces = lock(&hub.timeline.traces);
            assert_eq!(traces[&bot.id].pending.len(), 1);
            assert_eq!(
                traces[&bot.id].pending[0].correlation_id.as_deref(),
                Some("external-call")
            );
        }
        let (entries, _) = timeline(
            &hub,
            Request::BotTimeline {
                bot_id: bot.id,
                limit: None,
                before: None,
            },
        )
        .await;
        assert!(entries.iter().any(|entry| matches!(
            &entry.item,
            TimelineItem::Tool { tool, args, result: Some(result), is_error: true, .. }
                if tool == "mcp_tool_call" && args.is_empty() && result == "fallo MCP neutral"
        )));
        assert!(entries.iter().any(|entry| matches!(
            &entry.item,
            TimelineItem::Tool { tool, args, result: None, .. }
                if tool == "mcp_tool_call" && args == "inicio-externo"
        )));
    }

    #[test]
    fn external_mcp_start_taints_outflow_but_omabot_mcp_does_not() {
        use omabot_proto::TurnOrigin;

        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.record_engine_tool_correlated(
            bot.id,
            "mcp_tool_call",
            "MCP externo",
            Some("external-call"),
            true,
        );
        let after_external = hub.turn_info(bot.id);
        assert!(after_external.tainted.is_some());
        assert_eq!(
            after_external.verdict(&Act::Outside { same: false }),
            Verdict::Ask
        );

        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.record_engine_tool_correlated(
            bot.id,
            "mcp_tool_call",
            "omabot:task_report",
            Some("omabot-call"),
            true,
        );
        assert!(hub.turn_info(bot.id).tainted.is_none());
    }

    #[test]
    fn known_secrets_and_live_tool_tokens_are_redacted() {
        let hub = Hub::for_tests();
        hub.timeline.remember_secret("clave-del-llavero-123");
        let bot = hub.test_bot("Pixel", &[omabot_proto::CAP_OMABOT_PING]);
        let session = hub.tools.open_session(&bot).unwrap();
        let token = session.server().env[0].1.clone();
        let out = hub.redact(&format!("a clave-del-llavero-123 b {token} c"));
        assert_eq!(out, "a [redactado] b [redactado] c");
    }

    /// #189: la actividad que el motor manda entera se redacta antes de recortarla: de un secreto
    /// que cruza el corte no queda ni el principio.
    #[test]
    fn engine_activity_is_redacted_before_it_is_clipped() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        hub.set_current_turn_for_tests(bot.id, uuid::Uuid::now_v7());
        let marker = "MARCADOR-FICTICIO-QUE-CRUZA-EL-CORTE";
        hub.timeline.remember_secret(marker);
        let crossing = |max: usize| format!("{} {marker} fin", "x".repeat(max - 10));
        let shown = hub.record_engine_tool(bot.id, "Bash", &crossing(MAX_ARGS));
        assert!(
            shown.ends_with('…') && !shown.contains("MARCADOR"),
            "{shown}"
        );
        hub.record_engine_result(bot.id, "Bash", &crossing(MAX_RESULT), false);
        let entries = hub.db(|s| s.bot_timeline(bot.id, None, 100)).unwrap().0;
        let entries = format!("{entries:?}");
        assert!(entries.contains("[redact"), "{entries}");
        assert!(!entries.contains("MARCADOR"), "{entries}");
    }

    #[test]
    fn omabot_tools_are_recognized() {
        assert!(is_omabot_tool("mcp__omabot__task_update", ""));
        assert!(is_omabot_tool("mcp_tool_call", "omabot:bot_send"));
        assert!(!is_omabot_tool("Bash", "omabot status"));
        assert!(!is_omabot_tool("mcp_tool_call", "github:issues"));
    }

    #[test]
    fn work_inbox_engine_activity_hides_item_arguments() {
        let detail = r#"omabot:work_inbox_publish {"items":[{"title":"dato privado"}]}"#;
        assert_eq!(
            engine_tool_activity_detail("mcp_tool_call", detail, detail),
            "Publica tareas en la bandeja de trabajo."
        );
    }

    #[test]
    fn task_id_in_args() {
        let id = uuid::Uuid::now_v7();
        assert_eq!(
            task_in_args(&serde_json::json!({"task_id": id.to_string()})),
            Some(id)
        );
        assert_eq!(task_in_args(&serde_json::json!({"task_id": 3})), None);
        assert_eq!(json_args(&serde_json::json!({})), "");
        assert_eq!(json_args(&serde_json::json!({"a": 1})), r#"{"a":1}"#);
    }
}
