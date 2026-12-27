//! Rutinas (#145, #146, #147): planificador, sucesos, ejecuciones y propuestas.
//!
//! - **Planificador**: una tarea del daemon duerme hasta el próximo vencimiento (como mucho
//!   [`MAX_SLEEP`], porque el reloj monótono de tokio no cuenta el tiempo suspendido) o hasta
//!   que algo cambie. Al despertar dispara lo vencido con [`plan_due`]: como mucho una vez
//!   por muchas horas que se hayan perdido, y la siguiente se calcula desde ahora. Al
//!   arrancar, lo mismo: una rutina perdida mientras el daemon estaba parado se ejecuta una
//!   vez (`catch_up`, por defecto) o se apunta como `skipped_missed`.
//! - **Sucesos**: el daemon los manda por un canal ([`Hub::routine_event`]) desde donde
//!   ocurren (cambio de estado de una tarea, sincronización con el PR, CI de ramas
//!   vigiladas, arranque) y el planificador los empareja con los filtros de las rutinas
//!   activas. Un suceso con clave solo cuenta la primera vez que se ve
//!   (`routine_event_keys`), aunque se vea en varias pasadas o tras reiniciar; una rutina
//!   creada después no se dispara por sucesos ya vistos.
//! - **Ejecución**: nunca dos a la vez de la misma rutina (la segunda queda como
//!   `skipped_overlap`). Primero la precomprobación (salvo «ejecutar ahora»); después, un
//!   aviso de sistema en el canal directo del bot que **siempre** le lanza un turno, con la
//!   instrucción y los datos del suceso cercados como no fiables. El turno corre con las
//!   capacidades del bot: la rutina no da permisos. Al terminar el turno se cierra la
//!   ejecución (`ok`, `silent`, `failed`, `cancelled`).
//! - **Más listas** (#348–#352): el aviso lleva el informe de la ejecución anterior; si el
//!   bot responde `NO_REPLY`, no se publica nada (`silent`); con `session: fresh`, el turno
//!   corre en una sesión del motor aparte; una precomprobación `on_change` solo despierta al
//!   bot si su salida cambia (`skipped_unchanged`); `until_ms` la desactiva a su hora; y tras
//!   [`ROUTINE_PAUSE_STREAK`] fallos seguidos se pausa con un único aviso (la racha sale
//!   antes en la bandeja «Te necesita»).
//! - **Fallos sin ruido** (#351): cada fallo con una firma nueva (el error normalizado) abre un
//!   incidente con un aviso en el canal del bot; el mismo error repetido no vuelve a avisar
//!   hasta pasado [`INCIDENT_COOLDOWN_MS`]. Si el motor no llegó al proveedor por falta de red
//!   (al despertar el equipo, p. ej.), la ejecución no cuenta como fallida: se reintenta a los
//!   5, 15 y 30 minutos ([`OFFLINE_RETRIES`]) dentro de la misma ejecución. Y el bot puede
//!   declarar fallida su ejecución con `routine_report_failure`.
//! - **Quién las crea**: la persona por el protocolo (o la CLI). Un bot solo **propone**
//!   (`routine_propose`, capacidad `coordination`) y la persona acepta o rechaza, como con
//!   `bot_update` (#201). La excepción son las esperas de un solo uso del propio bot
//!   (`routine_wait`): solo le despiertan a él, con plazo, y sin órdenes de shell.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_forge::{
    CheckState, CiStatus, IssueFilter, PullRequest, RepoRef, ResourceState, Review, ReviewAction,
};
use omabot_proto::{
    Bot, BotId, BotProposalState, DEFAULT_PRECHECK_TIMEOUT_S, DEFAULT_ROUTINE_RUNS, ErrorCode,
    Event, EventFilter, MAX_ALL_ROUTINE_RUNS_PER_HOUR, MAX_PENDING_ROUTINE_PROPOSALS,
    MAX_ROUTINE_REASON_CHARS, MAX_ROUTINE_REPORT_CHARS, MAX_ROUTINE_RUNS,
    MAX_ROUTINE_RUNS_PER_HOUR, MAX_ROUTINES_PER_BOT, MIN_ROUTINE_INTERVAL_MS, Precheck,
    ROUTINE_PAUSE_STREAK, Routine, RoutineEvent, RoutineEventKind, RoutineId, RoutineProposal,
    RoutineProposalId, RoutineRun, RoutineRunStatus, RoutineSession, RoutineSpec, RoutineTrigger,
    RunReason, Task, TaskState, TurnOrigin, now_ms,
};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, mpsc};

use super::quiet::TurnOverride;
use super::{Failure, Hub, TurnStatus, bad, lock, not_found};
use crate::memory::clean_text;
use crate::routines::{
    CommandCheck, NoticeExtras, OutputChange, cap_until, definition_hash, first_due,
    min_cron_gap_ms, notice_text_with, past_until, plan_due, run_precheck_command,
};
use crate::silence::{TurnMode, is_silent};

/// Lo más que duerme el planificador sin mirar el reloj de pared (suspensión, cambios de
/// hora del sistema).
const MAX_SLEEP: Duration = Duration::from_secs(60);
/// Cuánto se espera, como mucho, a que termine el turno de una ejecución.
const TURN_WAIT: Duration = Duration::from_secs(24 * 3600);
/// Sucesos vistos que se recuerdan (para no repetirlos): 90 días.
const EVENT_KEYS_TTL_MS: i64 = 90 * 24 * 3600 * 1000;
/// Plazo de cada llamada a la forja de una precomprobación o de la vigilancia de ramas.
const FORGE_TIMEOUT: Duration = Duration::from_secs(30);
/// Caracteres, como mucho, de los datos de un suceso (textos de revisiones…).
const EVENT_DATA_CHARS: usize = 4000;
/// Esperas antes de cada reintento de una ejecución que no llegó al motor por falta de red
/// (#351).
const OFFLINE_RETRIES: [Duration; 3] = [
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
];
/// Tras avisar de un fallo de una rutina, el mismo error no vuelve a avisar en este tiempo
/// (#351).
pub(crate) const INCIDENT_COOLDOWN_MS: i64 = 24 * 3600 * 1000;
/// Clave de `daemon_settings` con el último incidente de cada rutina (#351).
const INCIDENTS_KEY: &str = "routine_incidents";
/// Largo del motivo con el que un bot marca su ejecución como fallida.
pub(crate) const MAX_REPORTED_FAILURE_CHARS: usize = 500;

/// Ejecución en marcha de una rutina, en memoria.
#[derive(Default)]
struct RunSlot {
    /// La ejecución, tal como se guardó por última vez.
    run: Option<RoutineRun>,
    /// Por qué se ha parado (rutina borrada o desactivada), si se ha parado (#336). La
    /// ejecución termina como `cancelled` con este motivo y ya no lanza el turno.
    stopped: Option<String>,
    /// El bot ha marcado la ejecución como fallida con este motivo (`routine_report_failure`,
    /// #351).
    reported: Option<String>,
    /// El bot ha dado la rutina por terminada con este motivo (`routine_done`, #352).
    done: Option<String>,
}

/// Último incidente avisado de una rutina (#351), en `daemon_settings`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Incident {
    /// Firma del error (ver [`failure_signature`]).
    signature: String,
    /// Cuándo se avisó.
    notified_at_ms: i64,
    /// Fallos con esta firma desde el aviso (sin contar el primero).
    #[serde(default)]
    repeats: u32,
}

struct ScheduleUpdate {
    changed: bool,
    notified: bool,
}

/// Firma de un error para agrupar fallos iguales: en minúsculas, con los números como `#` y
/// los espacios juntos, para que una hora, un puerto o un id no la cambien.
fn failure_signature(error: &str) -> String {
    let mut norm = String::new();
    let mut last = ' ';
    for c in error.trim().to_lowercase().chars().take(400) {
        let c = if c.is_ascii_digit() {
            '#'
        } else if c.is_whitespace() {
            ' '
        } else {
            c
        };
        if (c == '#' || c == ' ') && c == last {
            continue;
        }
        norm.push(c);
        last = c;
    }
    short_hash(&[norm])
}

/// Estado en memoria de las rutinas.
pub(crate) struct RoutineState {
    /// Rutinas con una ejecución en marcha (no se solapan).
    running: Mutex<HashMap<RoutineId, RunSlot>>,
    /// Despierta al planificador (rutina creada o cambiada).
    wake: Notify,
    events_tx: mpsc::UnboundedSender<RoutineEvent>,
    events_rx: Mutex<Option<mpsc::UnboundedReceiver<RoutineEvent>>>,
    /// Serializa leer-cambiar-escribir de las definiciones.
    lock: Mutex<()>,
    #[cfg(test)]
    before_due_revalidate: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_run_limit_revalidate: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_due_reserve: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_due_reserve: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_event_reserve: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_event_reserve: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Esperas de los reintentos sin red ([`OFFLINE_RETRIES`]; los tests las acortan).
    offline_retries: Mutex<Vec<Duration>>,
}

impl Default for RoutineState {
    fn default() -> Self {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        Self {
            running: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            events_tx,
            events_rx: Mutex::new(Some(events_rx)),
            lock: Mutex::new(()),
            #[cfg(test)]
            before_due_revalidate: Mutex::new(None),
            #[cfg(test)]
            before_run_limit_revalidate: Mutex::new(None),
            #[cfg(test)]
            before_due_reserve: Mutex::new(None),
            #[cfg(test)]
            after_due_reserve: Mutex::new(None),
            #[cfg(test)]
            before_event_reserve: Mutex::new(None),
            #[cfg(test)]
            after_event_reserve: Mutex::new(None),
            offline_retries: Mutex::new(OFFLINE_RETRIES.to_vec()),
        }
    }
}

/// Suelta la marca «en marcha» de una rutina al terminar (también si la tarea se aborta).
struct RunningGuard {
    hub: Arc<Hub>,
    id: RoutineId,
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        lock(&self.hub.routines.running).remove(&self.id);
    }
}

fn short_hash(parts: &[String]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    h.finalize()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Cómo acaba una ejecución (ver `Hub::execute_routine`).
struct RunEnd {
    status: RoutineRunStatus,
    note: Option<String>,
    /// Lo que respondió el bot, si terminó `ok` (ya redactado y recortado).
    report: Option<String>,
    /// Huella y salida nuevas de la precomprobación `on_change`: se guardan si la ejecución
    /// termina bien (si falla, la siguiente vuelve a ver el cambio).
    baseline: Option<(String, String)>,
    /// El motor no llegó al proveedor por falta de red (#351): se puede reintentar.
    offline: bool,
}

impl RunEnd {
    fn new(status: RoutineRunStatus, note: Option<String>) -> Self {
        Self {
            status,
            note,
            report: None,
            baseline: None,
            offline: false,
        }
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str(" […]");
    out
}

/// ¿Sigue la rutina en la versión que vio el cliente (#647)? La versión es `updated_at_ms`. Sin
/// `expected` no se comprueba. Hay que llamarla con el cerrojo de las definiciones cogido y sin
/// soltarlo hasta haber actuado.
fn check_version(current: &Routine, expected: Option<i64>) -> Result<(), Failure> {
    match expected {
        Some(v) if v != current.updated_at_ms => Err((
            ErrorCode::Conflict,
            "la rutina ha cambiado desde que la leíste: vuelve a leerla y repite la acción".into(),
        )),
        _ => Ok(()),
    }
}

/// `updated_at_ms` de un cambio hecho ahora. Siempre avanza, aunque haya dos cambios en el mismo
/// milisegundo o el reloj retroceda: es la versión de la definición (#647).
fn next_version(current: &Routine, now: i64) -> i64 {
    now.max(current.updated_at_ms + 1)
}

/// ¿Quién crea la rutina?
#[derive(Debug, Clone, Copy)]
pub(crate) enum Creator<'a> {
    /// La persona (protocolo, CLI o app).
    Person,
    /// Un bot (su id) al que la persona ha aceptado la propuesta.
    Accepted(BotId, RoutineProposalId),
    /// Un bot, para sí mismo (espera `once`).
    BotWait(&'a Bot),
}

impl Hub {
    // ───────────────────────────── Definiciones ─────────────────────────────

    pub(crate) fn list_routines(&self, bot: Option<BotId>) -> Result<Vec<Routine>, Failure> {
        self.dbx(|s| s.list_routines(bot))
    }

    fn routine(&self, id: RoutineId) -> Result<Routine, Failure> {
        self.dbx(|s| s.get_routine(id))?
            .ok_or_else(|| not_found(format!("no existe la rutina {id}")))
    }

    /// Valida y normaliza una definición. Devuelve la definición y su primer vencimiento.
    fn check_routine_spec(
        &self,
        mut spec: RoutineSpec,
        now: i64,
    ) -> Result<(RoutineSpec, Option<i64>), Failure> {
        spec.name = spec.name.trim().to_owned();
        spec.instruction = spec.instruction.trim().to_owned();
        spec.validate_basic().map_err(bad)?;
        // El suelo de seguridad (#58) vale también para las precomprobaciones: al correrlas
        // no hay nadie a quien preguntar, así que tampoco pasa lo que pediría permiso.
        if let Some(Precheck::Command { cmd, .. }) = &spec.precheck
            && let Some(why) = crate::floor::check_command(cmd, &self.floor_ctx(None)).reason()
        {
            return Err(bad(format!(
                "el suelo de seguridad de omaBOT no deja usar esa orden: {why}"
            )));
        }
        let bot = self
            .dbx(|s| s.get_bot(spec.bot_id))?
            .ok_or_else(|| not_found(format!("no existe el bot {}", spec.bot_id)))?;
        spec.engine = spec.engine.map(|e| e.trim().to_owned());
        spec.model = spec.model.map(|m| m.trim().to_owned());
        spec.tools = spec
            .tools
            .map(|t| t.into_iter().map(|x| x.trim().to_owned()).collect());
        // #354: motor y herramientas propios, solo para estrechar.
        self.routine_engine_allowed(&bot, spec.engine.as_deref())
            .map_err(bad)?;
        if let Some(tools) = &spec.tools {
            let narrowed = crate::tools::permissions::narrow(&bot.capabilities, tools);
            if let Some(extra) = tools.iter().find(|t| !narrowed.contains(t)) {
                return Err((
                    ErrorCode::Forbidden,
                    format!(
                        "la rutina no puede usar «{extra}»: {} no la tiene, y una rutina solo \
                         puede quitarle herramientas, nunca darle más",
                        bot.name
                    ),
                ));
            }
        }
        let next = Self::schedule_routine(&spec, now)?;
        Ok((spec, next))
    }

    pub(super) fn schedule_routine(spec: &RoutineSpec, now: i64) -> Result<Option<i64>, Failure> {
        // #352: entre dos ejecuciones de un cron, al menos el intervalo mínimo.
        if let RoutineTrigger::Cron { expr, tz } = &spec.trigger {
            let gap = min_cron_gap_ms(expr, tz.as_deref(), now, 48).map_err(bad)?;
            if gap < MIN_ROUTINE_INTERVAL_MS {
                return Err(bad(format!(
                    "la rutina se ejecutaría cada {} s: el mínimo entre dos ejecuciones es {} \
                     minutos",
                    gap / 1000,
                    MIN_ROUTINE_INTERVAL_MS / 60_000
                )));
            }
        }
        if spec.enabled && spec.until_ms.is_some_and(|u| u <= now) {
            return Err(bad("la fecha de fin de la rutina ya ha pasado"));
        }
        let next = if spec.enabled {
            cap_until(
                first_due(&spec.trigger, now).map_err(bad)?,
                &spec.trigger,
                spec.until_ms,
            )
        } else {
            // Desactivada: se valida igual el cron y la zona (una `once` vencida, no).
            if let RoutineTrigger::Cron { .. } = spec.trigger {
                first_due(&spec.trigger, now).map_err(bad)?;
            }
            None
        };
        Ok(next)
    }

    /// ¿Puede la rutina usar el motor `engine`? (#354) El del bot o uno de sus motores de
    /// respaldo, que la persona ya ha elegido para él; ninguno más.
    fn routine_engine_allowed(&self, bot: &Bot, engine: Option<&str>) -> Result<(), String> {
        let Some(engine) = engine else {
            return Ok(());
        };
        let want = self.resolve_engine(engine);
        let fallback = self.fallback_of(bot.id);
        // El consentimiento al relevo solo cubre un fallo por cuota.
        if want == self.resolve_engine(&bot.engine)
            || !fallback.quota_only
                && fallback.engines.iter().any(|e| {
                    self.resolve_engine(omabot_proto::FallbackConfig::split_entry(e).0) == want
                })
        {
            return Ok(());
        }
        Err(format!(
            "la rutina no puede usar el motor «{engine}»: solo el de {} ({}) o uno de sus \
             motores de respaldo",
            bot.name, bot.engine
        ))
    }

    /// ¿Cabe otra rutina para `bot`? (#352)
    fn check_routine_room(&self, bot: BotId) -> Result<(), Failure> {
        if self.dbx(|s| s.count_routines_of(bot))? >= MAX_ROUTINES_PER_BOT {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "el bot ya tiene {MAX_ROUTINES_PER_BOT} rutinas (contando las esperas): \
                     borra alguna antes"
                ),
            ));
        }
        Ok(())
    }

    /// Crea una rutina y despierta al planificador.
    pub(crate) fn create_routine(
        &self,
        spec: RoutineSpec,
        creator: Creator<'_>,
    ) -> Result<Routine, Failure> {
        let now = now_ms();
        let (created_by, proposal_id) = match creator {
            Creator::Person => (None, None),
            Creator::Accepted(bot, p) => (Some(bot), Some(p)),
            Creator::BotWait(bot) => {
                if !matches!(spec.trigger, RoutineTrigger::Once { .. }) || spec.bot_id != bot.id {
                    return Err(bad("un bot solo crea esperas de un solo uso para sí mismo"));
                }
                if matches!(spec.precheck, Some(Precheck::Command { .. })) {
                    return Err(bad(
                        "una espera no puede llevar una orden de shell: propón una rutina",
                    ));
                }
                // #353: solo se espera a las órdenes propias.
                if let Some(job) = spec.trigger.filter().and_then(|f| f.job)
                    && self.job_owner(job) != Some(bot.id)
                {
                    return Err((
                        ErrorCode::Forbidden,
                        format!("la orden {job} no es tuya o ya no existe"),
                    ));
                }
                (Some(bot.id), None)
            }
        };
        let (spec, next) = self.check_routine_spec(spec, now)?;
        self.check_routine_room(spec.bot_id)?;
        // #353: esperar el fin de una orden es cosa de las esperas propias del bot.
        if spec.trigger.filter().is_some_and(|f| f.job.is_some())
            && !matches!(creator, Creator::BotWait(_))
        {
            return Err(bad(
                "solo el bot que lanzó la orden puede esperar a que termine",
            ));
        }
        // #355: la definición nace aprobada (la persona, la propuesta que aceptó o la espera
        // propia del bot, que no necesita aprobación).
        let approved = definition_hash(&spec);
        let routine = Routine {
            max_runs: spec.max_runs,
            engine: spec.engine,
            model: spec.model,
            tools: spec.tools,
            approved_hash: Some(approved),
            id: omabot_store::new_id(),
            bot_id: spec.bot_id,
            name: spec.name,
            instruction: spec.instruction,
            trigger: spec.trigger,
            precheck: spec.precheck,
            enabled: spec.enabled,
            catch_up: spec.catch_up,
            created_by,
            proposal_id,
            next_run_ms: next,
            last_run_ms: None,
            last_status: None,
            created_at_ms: now,
            updated_at_ms: now,
            session: spec.session,
            until_ms: spec.until_ms,
            fail_streak: 0,
        };
        {
            let _guard = lock(&self.routines.lock);
            self.dbx(|s| s.save_routine(&routine))?;
        }
        tracing::info!(routine = %routine.id, bot = %routine.bot_id,
            trigger = routine.trigger.kind_str(), "rutina creada");
        self.emit(Event::RoutineChanged {
            routine: routine.clone(),
        });
        self.routines.wake.notify_one();
        Ok(routine)
    }

    /// Sustituye la definición de una rutina (la persona). La próxima hora se recalcula, la
    /// racha de fallos vuelve a cero (la persona ya la ha visto) y, si cambia la
    /// precomprobación, se olvida la salida guardada de `on_change`. Con `expected`, solo si
    /// sigue en esa versión ([`check_version`]).
    pub(crate) fn update_routine(
        &self,
        id: RoutineId,
        spec: RoutineSpec,
        expected: Option<i64>,
    ) -> Result<Routine, Failure> {
        let routine = {
            let _guard = lock(&self.routines.lock);
            let current = self.routine(id)?;
            check_version(&current, expected)?;
            let now = now_ms();
            let (spec, next) = self.check_routine_spec(spec, now)?;
            let approved = definition_hash(&spec);
            if current.bot_id != spec.bot_id {
                self.check_routine_room(spec.bot_id)?;
            }
            // #355: quien la cambia por aquí es la persona: la definición nueva queda aprobada.
            let routine = Routine {
                max_runs: spec.max_runs,
                engine: spec.engine,
                model: spec.model,
                tools: spec.tools,
                approved_hash: Some(approved),
                bot_id: spec.bot_id,
                name: spec.name,
                instruction: spec.instruction,
                trigger: spec.trigger,
                precheck: spec.precheck,
                enabled: spec.enabled,
                catch_up: spec.catch_up,
                session: spec.session,
                until_ms: spec.until_ms,
                fail_streak: 0,
                next_run_ms: next,
                updated_at_ms: next_version(&current, now),
                ..current.clone()
            };
            self.dbx(|s| s.save_routine(&routine))?;
            if routine.precheck != current.precheck {
                self.dbx(|s| s.set_routine_baseline(id, None))?;
            }
            routine
        };
        self.notify_routine_change(&routine);
        Ok(routine)
    }

    pub(crate) fn set_routine_enabled(
        &self,
        id: RoutineId,
        enabled: bool,
    ) -> Result<Routine, Failure> {
        let routine = {
            let _guard = lock(&self.routines.lock);
            let mut current = self.routine(id)?;
            let mut spec = current.spec();
            if enabled && current.approved_hash.as_deref() != Some(definition_hash(&spec).as_str())
            {
                return Err((
                    ErrorCode::Conflict,
                    "La definición de la rutina no está aprobada. Revísala y guárdala antes de activarla."
                        .into(),
                ));
            }
            let now = now_ms();
            spec.enabled = enabled;
            // Apagar no ejecuta la definición: debe ser posible incluso si ya no es válida.
            let next = if enabled {
                self.check_routine_spec(spec, now)?.1
            } else {
                None
            };
            current.enabled = enabled;
            current.next_run_ms = next;
            current.fail_streak = 0;
            current.updated_at_ms = next_version(&current, now);
            self.dbx(|s| s.save_routine(&current))?;
            current
        };
        self.notify_routine_change(&routine);
        Ok(routine)
    }

    fn notify_routine_change(&self, routine: &Routine) {
        tracing::info!(routine = %routine.id, enabled = routine.enabled, "rutina cambiada");
        if !routine.enabled {
            self.stop_routine_run(routine, "rutina desactivada");
        }
        self.emit(Event::RoutineChanged {
            routine: routine.clone(),
        });
        self.routines.wake.notify_one();
    }

    /// Borra una rutina y su historial. Si tiene una ejecución en marcha, la para: su turno se
    /// cancela y se anuncia como `cancelled` con el motivo «rutina borrada» (#336). Con
    /// `expected`, solo si sigue en esa versión ([`check_version`]): si no, ni borra ni para
    /// nada.
    pub(crate) fn delete_routine(
        &self,
        id: RoutineId,
        expected: Option<i64>,
    ) -> Result<(), Failure> {
        const REASON: &str = "rutina borrada";
        let (routine, stopped, deleted) = {
            let _guard = lock(&self.routines.lock);
            let routine = self.routine(id)?;
            check_version(&routine, expected)?;
            // Se marca antes de borrar, para que no llegue a lanzar el turno; lo demás (cancelar
            // el turno, avisar) va después, sin el cerrojo.
            let stopped = self.mark_run_stopped(id, REASON);
            (routine, stopped, self.dbx(|s| s.delete_routine(id)))
        };
        if let Some(run) = stopped {
            // Borrada la rutina, su historial ya no está: la ejecución solo se anuncia.
            let keep = !matches!(deleted, Ok(true));
            self.close_stopped_run(&routine, REASON, run, keep);
        }
        self.routine_deleted(id, deleted?)
    }

    /// Borra la rutina sin mirar si tiene una ejecución en marcha.
    fn delete_routine_only(&self, id: RoutineId) -> Result<(), Failure> {
        let deleted = {
            let _guard = lock(&self.routines.lock);
            self.dbx(|s| s.delete_routine(id))?
        };
        self.routine_deleted(id, deleted)
    }

    /// Anuncia el borrado, o `not_found` si no había nada que borrar.
    fn routine_deleted(&self, id: RoutineId, deleted: bool) -> Result<(), Failure> {
        if !deleted {
            return Err(not_found(format!("no existe la rutina {id}")));
        }
        tracing::info!(routine = %id, "rutina borrada");
        self.emit(Event::RoutineDeleted { id });
        self.routines.wake.notify_one();
        Ok(())
    }

    pub(crate) fn list_routine_runs(
        &self,
        id: RoutineId,
        limit: Option<u32>,
    ) -> Result<Vec<RoutineRun>, Failure> {
        self.routine(id)?;
        let limit = limit
            .unwrap_or(DEFAULT_ROUTINE_RUNS)
            .clamp(1, MAX_ROUTINE_RUNS);
        self.dbx(|s| s.list_routine_runs(id, limit))
    }

    /// Para la ejecución en marcha de `routine`, si la hay (#336): la marca para que no lance
    /// el turno o, si ya lo lanzó, cierra con la respuesta segura las preguntas que ese turno
    /// tenga esperando (p. ej. un permiso del motor) y lo cancela. La ejecución se apunta
    /// como `cancelled` con `reason`, que no cuenta como fallo, y queda un aviso sin turno en
    /// el canal del bot. No espera a que el motor termine.
    fn stop_routine_run(&self, routine: &Routine, reason: &str) {
        if let Some(run) = self.mark_run_stopped(routine.id, reason) {
            self.close_stopped_run(routine, reason, run, true);
        }
    }

    /// Primer paso de [`Self::stop_routine_run`]: la marca como parada y la devuelve tal como
    /// iba (`Some(None)` si aún no se había apuntado). `None` si no hay ninguna o ya se paró.
    fn mark_run_stopped(&self, id: RoutineId, reason: &str) -> Option<Option<RoutineRun>> {
        let mut running = lock(&self.routines.running);
        let slot = running.get_mut(&id)?;
        if slot.stopped.is_some() {
            return None;
        }
        slot.stopped = Some(reason.to_owned());
        Some(slot.run.clone())
    }

    /// Segundo paso: cancela su turno, la cierra y avisa. Sin el cerrojo de las definiciones
    /// cogido, porque cerrar una ejecución puede reprogramar la rutina. Con `keep: false` no se
    /// guarda en el historial (la rutina ya no existe).
    fn close_stopped_run(
        &self,
        routine: &Routine,
        reason: &str,
        run: Option<RoutineRun>,
        keep: bool,
    ) {
        let turn = run.as_ref().and_then(|r| r.turn_id);
        tracing::info!(routine = %routine.id, turn = ?turn, "{reason}: se para su ejecución");
        if let Some(turn) = turn {
            self.cancel_routine_turn(routine.bot_id, turn);
        }
        if let Some(mut run) = run {
            run.status = RoutineRunStatus::Cancelled;
            run.note = Some(reason.to_owned());
            run.ended_at_ms = Some(now_ms());
            if keep {
                self.save_run(&run);
            }
            self.finish_routine_run(&run);
        }
        if let Some(turn) = turn
            && let Ok(Some(bot)) = self.db(|s| s.get_bot(routine.bot_id))
            && let Ok(hub) = self.arc()
        {
            let text = format!(
                "Rutina «{}»: {reason}. Se ha cancelado su turno en curso ({turn}).",
                routine.name
            );
            if let Err(e) = hub.post_notice(&bot, text, false) {
                tracing::warn!(routine = %routine.id, "no se pudo avisar en el canal: {e}");
            }
        }
    }

    /// Cancela el turno `turn` de una rutina. Si estaba en marcha (no en cola), caduca además
    /// con su respuesta segura las preguntas del bot que tienen a alguien esperando: son de
    /// este turno, porque un bot no tiene dos turnos en marcha a la vez. Primero se pide la
    /// cancelación, para que la respuesta segura no deje al turno seguir trabajando.
    fn cancel_routine_turn(&self, bot_id: BotId, turn: super::TurnId) {
        let running = lock(&self.turns)
            .get(&turn)
            .is_some_and(|t| *t.status.borrow() == TurnStatus::Running);
        self.request_cancel(|id, _| id == turn);
        if running {
            let waiting: HashSet<_> = lock(&self.question_waiters).keys().copied().collect();
            let pending = self.db(|s| s.list_questions(true)).unwrap_or_default();
            let now = now_ms();
            for q in pending
                .iter()
                .filter(|q| q.bot_id == bot_id && waiting.contains(&q.id))
            {
                // Quien espera recibe la respuesta segura; no se lanza ningún turno nuevo.
                if let Err((_, e)) = self.expire_question(q.id, now) {
                    tracing::warn!(question = %q.id, "no se pudo cerrar la pregunta: {e}");
                }
            }
        }
    }

    /// Cambia la próxima hora y si sigue activa, y lo anuncia.
    fn reschedule(&self, routine: &Routine, next_run_ms: Option<i64>, enabled: bool) -> bool {
        let _guard = lock(&self.routines.lock);
        match self.set_routine_schedule_locked(routine, next_run_ms, enabled) {
            Ok(update) => update.changed,
            Err(e) => {
                tracing::warn!(routine = %routine.id, "no se pudo reprogramar la rutina: {e}");
                false
            }
        }
    }

    /// Guarda el horario con la versión leída y publica el estado actualizado. La app distingue
    /// el refresco del horario de un cambio de definición por la versión. Quien llama mantiene
    /// `routines.lock` hasta terminar la reserva o el descarte.
    fn set_routine_schedule_locked(
        &self,
        routine: &Routine,
        next_run_ms: Option<i64>,
        enabled: bool,
    ) -> Result<ScheduleUpdate, String> {
        let latest = self
            .db(|s| s.get_routine(routine.id))
            .map_err(|e| e.to_string())?;
        let state_changed = latest.as_ref().is_some_and(|current| {
            current.next_run_ms != next_run_ms || current.enabled != enabled
        });
        let changed = self
            .db(|s| s.set_routine_schedule(routine.id, routine.updated_at_ms, next_run_ms, enabled))
            .map_err(|e| e.to_string())?;
        let notified = if changed && state_changed {
            match self.db(|s| s.get_routine(routine.id)) {
                Ok(Some(current)) => {
                    self.emit(Event::RoutineChanged { routine: current });
                    true
                }
                Ok(None) => false,
                Err(e) => {
                    tracing::warn!(routine = %routine.id, "no se pudo leer el estado para avisar: {e}");
                    false
                }
            }
        } else {
            false
        };
        Ok(ScheduleUpdate { changed, notified })
    }

    /// Si el límite sigue alcanzado en la definición vigente, la desactiva bajo el mismo
    /// cerrojo. El historial de ejecuciones permanece al editar la rutina.
    fn disable_at_run_limit(&self, id: RoutineId) -> Option<(Routine, u32, bool)> {
        let _guard = lock(&self.routines.lock);
        let routine = self.db(|s| s.get_routine(id)).ok().flatten()?;
        let max = routine.max_runs?;
        if self.db(|s| s.count_routine_turns(Some(id), 0)).unwrap_or(0) < max {
            return None;
        }
        if !routine.enabled {
            return Some((routine, max, false));
        }
        let update = self
            .set_routine_schedule_locked(&routine, None, false)
            .ok()?;
        if !update.changed {
            return None;
        }
        Some((routine, max, update.notified))
    }

    // ───────────────────────────── Propuestas ─────────────────────────────

    /// Un bot propone una rutina (`routine_propose`): queda pendiente hasta que la persona la
    /// acepte o la rechace. La instrucción y el motivo pasan por la redacción de secretos.
    #[cfg(test)]
    pub(crate) fn propose_routine(
        &self,
        proposer: &Bot,
        spec: RoutineSpec,
        reason: &str,
    ) -> Result<RoutineProposal, Failure> {
        self.propose_routine_change(proposer, None, spec, reason)
    }

    /// Como [`Hub::propose_routine`]; con `replaces`, propone **cambiar** esa rutina (#355):
    /// la rutina sigue como está (con su definición aprobada) hasta que la persona acepte el
    /// cambio, que ve campo a campo.
    pub(crate) fn propose_routine_change(
        &self,
        proposer: &Bot,
        replaces: Option<RoutineId>,
        mut spec: RoutineSpec,
        reason: &str,
    ) -> Result<RoutineProposal, Failure> {
        let reason = clean_text(reason, MAX_ROUTINE_REASON_CHARS).map_err(|_| {
            if reason.trim().is_empty() {
                bad("falta el motivo: explica a la persona para qué es la rutina")
            } else {
                bad(format!(
                    "el motivo no puede pasar de {MAX_ROUTINE_REASON_CHARS} caracteres"
                ))
            }
        })?;
        spec.instruction = self.redact(&spec.instruction);
        let (spec, _) = self.check_routine_spec(spec, now_ms())?;
        let base = match replaces {
            Some(id) => {
                let current = self.routine(id)?;
                let base = current.spec();
                if omabot_proto::routine_changes(&base, &spec).is_empty() {
                    return Err(bad("el cambio propuesto deja la rutina igual"));
                }
                if base.bot_id != spec.bot_id {
                    self.check_routine_room(spec.bot_id)?;
                }
                Some(Box::new(base))
            }
            None => {
                // #352: los topes, también al proponer.
                self.check_routine_room(spec.bot_id)?;
                None
            }
        };
        if self.dbx(|s| s.pending_routine_proposals(proposer.id))? >= MAX_PENDING_ROUTINE_PROPOSALS
        {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "ya tienes {MAX_PENDING_ROUTINE_PROPOSALS} rutinas propuestas pendientes: \
                     espera a que la persona las revise"
                ),
            ));
        }
        if self
            .dbx(|s| s.list_routine_proposals(true))?
            .iter()
            .any(|p| p.spec == spec && p.replaces == replaces)
        {
            return Err((
                ErrorCode::Conflict,
                "ya hay una propuesta pendiente igual".into(),
            ));
        }
        let changes = base
            .as_ref()
            .map(|b| omabot_proto::routine_changes(b, &spec))
            .unwrap_or_default();
        let proposal = RoutineProposal {
            replaces,
            base,
            changes,
            id: omabot_store::new_id(),
            proposed_by: proposer.id,
            reason: self.redact(&reason),
            spec,
            state: BotProposalState::Pending,
            routine_id: None,
            created_at_ms: now_ms(),
            decided_at_ms: None,
        };
        self.dbx(|s| s.insert_routine_proposal(&proposal))?;
        tracing::info!(proposal = %proposal.id, by = %proposer.id, "rutina propuesta");
        self.emit(Event::RoutineProposalChanged {
            proposal: proposal.clone(),
        });
        Ok(proposal)
    }

    pub(crate) fn list_routine_proposals(
        &self,
        all: bool,
    ) -> Result<Vec<RoutineProposal>, Failure> {
        self.dbx(|s| s.list_routine_proposals(!all))
    }

    fn pending_routine_proposal(&self, id: RoutineProposalId) -> Result<RoutineProposal, Failure> {
        let p = self
            .dbx(|s| s.get_routine_proposal(id))?
            .ok_or_else(|| not_found(format!("no existe la propuesta {id}")))?;
        if p.state != BotProposalState::Pending {
            return Err((
                ErrorCode::Conflict,
                format!("la propuesta ya está {}", p.state.as_str()),
            ));
        }
        Ok(p)
    }

    /// La persona acepta una propuesta: se crea la rutina tal como se propuso.
    pub(crate) fn accept_routine_proposal(
        &self,
        id: RoutineProposalId,
    ) -> Result<(RoutineProposal, Routine), Failure> {
        let p = self.pending_routine_proposal(id)?;
        if let Some(target) = p.replaces {
            return self.accept_routine_change(p, target);
        }
        let routine = self.create_routine(p.spec.clone(), Creator::Accepted(p.proposed_by, id))?;
        let proposal = match self
            .dbx(|s| s.decide_routine_proposal(id, BotProposalState::Accepted, Some(routine.id)))?
        {
            Some(p) => p,
            None => {
                // Otra petición la decidió entre medias: se deshace la rutina.
                let _ = self.delete_routine_only(routine.id);
                return Err((ErrorCode::Conflict, "la propuesta ya está decidida".into()));
            }
        };
        tracing::info!(proposal = %id, routine = %routine.id, "propuesta de rutina aceptada");
        self.emit(Event::RoutineProposalChanged {
            proposal: proposal.clone(),
        });
        Ok((proposal, routine))
    }

    /// Acepta un cambio propuesto (#355): solo si la rutina sigue como cuando se propuso (si
    /// no, el diff que vio la persona ya no es verdad). La definición nueva queda aprobada.
    fn accept_routine_change(
        &self,
        p: RoutineProposal,
        target: RoutineId,
    ) -> Result<(RoutineProposal, Routine), Failure> {
        let current = self.routine(target)?;
        if p.base.as_deref().map(definition_hash) != Some(definition_hash(&current.spec())) {
            return Err((
                ErrorCode::Conflict,
                "la rutina ha cambiado desde que se propuso el cambio: recházalo y que el bot \
                 lo proponga de nuevo"
                    .into(),
            ));
        }
        // Que siga valiendo (el bot o su motor pueden haber cambiado) antes de decidir.
        self.check_routine_spec(p.spec.clone(), now_ms())?;
        let decided = self
            .dbx(|s| s.decide_routine_proposal(p.id, BotProposalState::Accepted, Some(target)))?
            .ok_or_else(|| (ErrorCode::Conflict, "la propuesta ya está decidida".into()))?;
        let routine = self.update_routine(target, p.spec.clone(), None)?;
        tracing::info!(proposal = %p.id, routine = %target, "cambio de rutina aceptado");
        self.emit(Event::RoutineProposalChanged {
            proposal: decided.clone(),
        });
        Ok((decided, routine))
    }

    pub(crate) fn reject_routine_proposal(
        &self,
        id: RoutineProposalId,
    ) -> Result<RoutineProposal, Failure> {
        self.pending_routine_proposal(id)?;
        let proposal = self
            .dbx(|s| s.decide_routine_proposal(id, BotProposalState::Rejected, None))?
            .ok_or_else(|| (ErrorCode::Conflict, "la propuesta ya está decidida".into()))?;
        tracing::info!(proposal = %id, "propuesta de rutina rechazada");
        self.emit(Event::RoutineProposalChanged {
            proposal: proposal.clone(),
        });
        Ok(proposal)
    }

    // ───────────────────────────── Esperas de un bot ─────────────────────────────

    /// Borra una espera `once` que el bot creó para sí mismo.
    pub(crate) fn cancel_wait(&self, bot: &Bot, id: RoutineId) -> Result<Routine, Failure> {
        let r = self.routine(id)?;
        if r.created_by != Some(bot.id)
            || r.bot_id != bot.id
            || r.proposal_id.is_some()
            || !matches!(r.trigger, RoutineTrigger::Once { .. })
        {
            return Err((
                ErrorCode::Forbidden,
                "solo puedes cancelar tus propias esperas".into(),
            ));
        }
        // La espera ya cumplida despierta al bot con un turno: si la cancela desde ese mismo
        // turno, no se le corta. Solo se borra.
        self.delete_routine_only(id)?;
        Ok(r)
    }

    // ───────────────────────────── Planificador ─────────────────────────────

    /// Lanza el planificador: arranque (ejecuciones interrumpidas, sucesos viejos, suceso
    /// `daemon_started`), vencimientos y sucesos.
    pub(crate) fn spawn_routine_scheduler(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        let rx = lock(&self.routines.events_rx).take();
        tokio::spawn(async move {
            let Some(mut rx) = rx else {
                tracing::warn!("el planificador de rutinas ya estaba en marcha");
                return;
            };
            let now = now_ms();
            let _ = hub.db(|s| s.prune_routine_events(now - EVENT_KEYS_TTL_MS));
            hub.routine_event(RoutineEvent::new(
                RoutineEventKind::DaemonStarted,
                "omaBOT acaba de arrancar",
            ));
            // Rutina que vence dentro de poco: el equipo no se suspende antes (#386).
            let mut soon: Option<crate::awake::AwakeHold> = None;
            loop {
                {
                    let _admission = hub.update.wait().await;
                    hub.run_due_routines(now_ms());
                }
                let next = hub.db(|s| s.next_routine_due());
                soon = match next.as_ref().ok().copied().flatten() {
                    Some(n) if n - now_ms() <= crate::awake::SOON.as_millis() as i64 => soon
                        .take()
                        .or_else(|| Some(hub.awake.hold(crate::awake::Work::RoutineSoon))),
                    _ => None,
                };
                // Sin vencimientos solo despiertan los cambios y los sucesos. Un fallo de
                // lectura sí requiere reintento, igual que antes.
                let wait = match next {
                    Ok(None) => None,
                    Ok(Some(n)) => Some(
                        Duration::from_millis(n.saturating_sub(now_ms()).max(0) as u64)
                            .min(MAX_SLEEP),
                    ),
                    Err(_) => Some(MAX_SLEEP),
                };
                tokio::select! {
                    _ = tokio::time::sleep(wait.unwrap_or_default()), if wait.is_some() => {}
                    _ = hub.routines.wake.notified() => {}
                    ev = rx.recv() => match ev {
                        Some(ev) => {
                            let _admission = hub.update.wait().await;
                            hub.dispatch_routine_event(ev, now_ms());
                        }
                        None => return,
                    },
                }
            }
        })
    }

    /// Dispara lo que ha vencido a `now` (ver [`plan_due`]). Devuelve las ejecuciones.
    pub(crate) fn run_due_routines(self: &Arc<Self>, now: i64) -> Vec<RoutineRun> {
        let due = match self.db(|s| s.due_routines(now)) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("rutinas: no se pudieron leer las vencidas: {e}");
                return Vec::new();
            }
        };
        #[cfg(test)]
        if let Some(hook) = lock(&self.routines.before_due_revalidate).take() {
            hook();
        }
        // «Parar todo» (#358): lo que vence se salta y se reprograma, sin recuperarlo después.
        let paused = self.scheduler_paused_since().is_some();
        let mut runs = Vec::new();
        for stale in due {
            // La lista de vencidas es una instantánea. Releer, volver a planificar y guardar
            // bajo el cerrojo evita aplicar una decisión calculada para una definición vieja.
            let planned = {
                let _guard = lock(&self.routines.lock);
                let current = match self.db(|s| s.get_routine(stale.id)) {
                    Ok(Some(r)) if r.enabled && r.next_run_ms.is_none_or(|next| next <= now) => r,
                    Ok(_) => continue,
                    Err(e) => {
                        tracing::warn!(routine = %stale.id, "rutinas: no se pudo releer: {e}");
                        continue;
                    }
                };
                let plan = if past_until(&current, now) {
                    None
                } else {
                    match plan_due(&current, now) {
                        Ok(plan) => Some(plan),
                        Err(e) => {
                            tracing::warn!(routine = %current.id, "rutina desactivada: {e}");
                            None
                        }
                    }
                };
                let (next_run_ms, enabled) = plan
                    .as_ref()
                    .map(|p| (p.next_run_ms, p.enabled))
                    .unwrap_or((None, false));
                match self.set_routine_schedule_locked(&current, next_run_ms, enabled) {
                    Ok(update) if update.changed => {
                        let guard = if !paused && plan.as_ref().is_some_and(|p| p.fire.is_some()) {
                            #[cfg(test)]
                            if let Some(hook) = lock(&self.routines.before_due_reserve).take() {
                                hook();
                            }
                            self.reserve_run(current.id)
                        } else {
                            None
                        };
                        Some((current, plan, guard))
                    }
                    Ok(_) => None,
                    Err(e) => {
                        tracing::warn!(routine = %current.id, "no se pudo reprogramar la rutina: {e}");
                        None
                    }
                }
            };
            let Some((routine, plan, guard)) = planned else {
                // Una escritura que perdió la precondición se reconsidera en el siguiente
                // ciclo, que la edición despierta; no se dispara usando la instantánea vieja.
                continue;
            };
            #[cfg(test)]
            if guard.is_some()
                && let Some(hook) = lock(&self.routines.after_due_reserve).take()
            {
                hook();
            }
            if past_until(&routine, now) {
                // Fecha de fin (#352): se desactiva sola, sin disparar.
                tracing::info!(routine = %routine.id, "rutina terminada: ha llegado su fecha de fin");
                continue;
            }
            // Primero se reprograma: así nunca se dispara dos veces por el mismo vencimiento.
            let Some(plan) = plan else { continue };
            if paused && plan.fire.is_some() {
                runs.extend(self.record_skip(
                    &routine,
                    RunReason::Schedule,
                    RoutineRunStatus::SkippedMissed,
                    None,
                    Some(
                        "rutinas en pausa («parar todo»): se salta y no se recupera al reanudar"
                            .into(),
                    ),
                ));
                continue;
            }
            match plan.fire {
                Some(reason) => {
                    let result = match guard {
                        Some(guard) => self.fire_reserved_routine(&routine, reason, None, guard),
                        None => self.skipped_run(
                            &routine,
                            reason,
                            RoutineRunStatus::SkippedOverlap,
                            None,
                            "la ejecución anterior seguía en marcha".into(),
                        ),
                    };
                    match result {
                        Ok(run) => runs.push(run),
                        Err((_, e)) => tracing::warn!(routine = %routine.id, "rutina: {e}"),
                    }
                }
                None => {
                    let run = self.record_skip(
                        &routine,
                        RunReason::Schedule,
                        RoutineRunStatus::SkippedMissed,
                        None,
                        Some(format!(
                            "tocaba el {} y omaBOT no estaba en marcha; la rutina no recupera \
                             las perdidas",
                            crate::routines::utc(routine.next_run_ms.unwrap_or(now))
                        )),
                    );
                    runs.extend(run);
                }
            }
        }
        runs
    }

    /// Manda un suceso al planificador. No bloquea; se puede llamar desde cualquier sitio.
    pub(crate) fn routine_event(&self, ev: RoutineEvent) {
        let _ = self.routines.events_tx.send(ev);
    }

    /// Sucesos pendientes del canal del planificador (tests sin planificador).
    #[cfg(test)]
    pub(crate) fn drain_routine_events(&self) -> Vec<RoutineEvent> {
        let mut out = Vec::new();
        if let Some(rx) = lock(&self.routines.events_rx).as_mut() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }

    /// Empareja un suceso con las rutinas activas y las dispara. Devuelve las ejecuciones.
    pub(crate) fn dispatch_routine_event(
        self: &Arc<Self>,
        mut ev: RoutineEvent,
        now: i64,
    ) -> Vec<RoutineRun> {
        if let Some(key) = &ev.key {
            match self.db(|s| s.note_routine_event(key, now)) {
                Ok(true) => {}
                Ok(false) => return Vec::new(),
                Err(e) => {
                    // Mejor no disparar que disparar en bucle.
                    tracing::warn!("rutinas: no se pudo apuntar el suceso {key}: {e}");
                    return Vec::new();
                }
            }
        }
        if self.scheduler_paused_since().is_some() {
            tracing::debug!(kind = ?ev.kind, "rutinas en pausa: suceso sin disparar");
            return Vec::new();
        }
        ev.data = clip(&self.redact(&ev.data), EVENT_DATA_CHARS);
        let routines = match self.db(|s| s.list_routines(None)) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("rutinas: no se pudieron leer: {e}");
                return Vec::new();
            }
        };
        let mut runs = Vec::new();
        for stale in routines.iter().filter(|r| {
            r.enabled && !past_until(r, now) && r.trigger.filter().is_some_and(|f| f.matches(&ev))
        }) {
            // Una espera puede haber cambiado desde `list_routines`. Revalidar el suceso y
            // desactivar una `once` con la versión vigente, bajo el cerrojo, antes de disparar.
            let (routine, guard) = {
                let _guard = lock(&self.routines.lock);
                let current = match self.db(|s| s.get_routine(stale.id)) {
                    Ok(Some(r))
                        if r.enabled
                            && !past_until(&r, now)
                            && r.trigger.filter().is_some_and(|f| f.matches(&ev)) =>
                    {
                        r
                    }
                    _ => continue,
                };
                if matches!(current.trigger, RoutineTrigger::Once { .. }) {
                    match self.set_routine_schedule_locked(&current, None, false) {
                        Ok(update) if update.changed => {}
                        Ok(_) => continue,
                        Err(e) => {
                            tracing::warn!(routine = %current.id, "no se pudo desactivar la espera: {e}");
                            continue;
                        }
                    }
                }
                #[cfg(test)]
                if let Some(hook) = lock(&self.routines.before_event_reserve).take() {
                    hook();
                }
                let guard = self.reserve_run(current.id);
                (current, guard)
            };
            #[cfg(test)]
            if guard.is_some()
                && let Some(hook) = lock(&self.routines.after_event_reserve).take()
            {
                hook();
            }
            tracing::info!(routine = %routine.id, event = ev.kind.as_str(), "suceso de rutina");
            let result = match guard {
                Some(guard) => {
                    self.fire_reserved_routine(&routine, RunReason::Event, Some(ev.clone()), guard)
                }
                None => self.skipped_run(
                    &routine,
                    RunReason::Event,
                    RoutineRunStatus::SkippedOverlap,
                    ev.key.clone(),
                    "la ejecución anterior seguía en marcha".into(),
                ),
            };
            match result {
                Ok(run) => runs.push(run),
                Err((_, e)) => tracing::warn!(routine = %routine.id, "rutina: {e}"),
            }
        }
        runs
    }

    /// «Ejecutar ahora» (la persona): sin precomprobación; si ya hay una en marcha,
    /// `conflict`. Con `expected`, solo si sigue en esa versión ([`check_version`]).
    ///
    /// La ejecución se reserva con el cerrojo de las definiciones cogido, y el turno sale de la
    /// definición leída ahí: un borrado posterior ya la encuentra en marcha y la para.
    pub(crate) fn run_routine_now(
        self: &Arc<Self>,
        id: RoutineId,
        expected: Option<i64>,
    ) -> Result<RoutineRun, Failure> {
        let _admission = self.update.admit()?;
        let (routine, guard) = {
            let _guard = lock(&self.routines.lock);
            let routine = self.routine(id)?;
            check_version(&routine, expected)?;
            let guard = self.reserve_run(id).ok_or_else(|| {
                (
                    ErrorCode::Conflict,
                    "la rutina ya tiene una ejecución en marcha".to_owned(),
                )
            })?;
            (routine, guard)
        };
        if let Some((status, note)) = self.routine_gate(&routine, RunReason::Manual) {
            return self.skipped_run(&routine, RunReason::Manual, status, None, note);
        }
        self.start_run(&routine, RunReason::Manual, None, guard)
    }

    /// Marca la rutina como en marcha hasta que se suelte lo que devuelve. `None` si ya lo está.
    fn reserve_run(self: &Arc<Self>, id: RoutineId) -> Option<RunningGuard> {
        let mut running = lock(&self.routines.running);
        if running.contains_key(&id) {
            return None;
        }
        running.insert(id, RunSlot::default());
        Some(RunningGuard {
            hub: self.clone(),
            id,
        })
    }

    /// [`Self::record_skip`] para quien tiene que devolver la ejecución.
    fn skipped_run(
        &self,
        routine: &Routine,
        reason: RunReason,
        status: RoutineRunStatus,
        event_key: Option<String>,
        note: String,
    ) -> Result<RoutineRun, Failure> {
        self.record_skip(routine, reason, status, event_key, Some(note))
            .ok_or_else(|| {
                (
                    ErrorCode::Internal,
                    "no se pudo apuntar la ejecución".into(),
                )
            })
    }

    /// Apunta una ejecución que no llega a lanzar el turno.
    fn record_skip(
        &self,
        routine: &Routine,
        reason: RunReason,
        status: RoutineRunStatus,
        event_key: Option<String>,
        note: Option<String>,
    ) -> Option<RoutineRun> {
        let now = now_ms();
        let run = RoutineRun {
            engine: None,
            model: None,
            id: omabot_store::new_id(),
            routine_id: routine.id,
            bot_id: routine.bot_id,
            reason,
            status,
            event_key,
            turn_id: None,
            note,
            started_at_ms: now,
            ended_at_ms: Some(now),
            report: None,
        };
        if let Err(e) = self.db(|s| s.save_routine_run(&run)) {
            tracing::warn!(routine = %routine.id, "no se pudo apuntar la ejecución: {e}");
            return None;
        }
        self.finish_routine_run(&run);
        Some(run)
    }

    /// Guarda el estado final de una ejecución en la rutina (y en su racha de fallos) y lo
    /// anuncia. Al llegar a [`ROUTINE_PAUSE_STREAK`] fallos seguidos, la pausa.
    fn finish_routine_run(&self, run: &RoutineRun) {
        tracing::info!(routine = %run.routine_id, status = run.status.as_str(),
            reason = run.reason.as_str(), "ejecución de rutina");
        self.emit(Event::RoutineRun { run: run.clone() });
        self.journal_routine_run(run);
        let _ = self.db(|s| s.set_routine_last(run.routine_id, run.started_at_ms, run.status));
        let streak = self
            .db(|s| s.bump_routine_streak(run.routine_id, run.status))
            .unwrap_or(0);
        if let Ok(Some(r)) = self.db(|s| s.get_routine(run.routine_id)) {
            // #352: confirmar el límite con la definición y el historial vigentes.
            let turned = run.status.is_finished() && !run.status.as_str().starts_with("skipped_");
            let mut state_notified = false;
            #[cfg(test)]
            if turned && let Some(hook) = lock(&self.routines.before_run_limit_revalidate).take() {
                hook();
            }
            if turned && let Some((limited, max, notified)) = self.disable_at_run_limit(r.id) {
                state_notified |= notified;
                tracing::info!(routine = %limited.id, max, "rutina terminada: ha hecho sus ejecuciones");
                if let Ok(Some(bot)) = self.db(|s| s.get_bot(limited.bot_id))
                    && let Ok(hub) = self.arc()
                {
                    let text = format!(
                        "Rutina «{}» terminada: ha hecho sus {max} ejecuciones.",
                        limited.name
                    );
                    if let Err(e) = hub.post_notice(&bot, text, false) {
                        tracing::warn!(routine = %limited.id, "no se pudo avisar: {e}");
                    }
                }
            }
            if run.status == RoutineRunStatus::Failed && streak >= ROUTINE_PAUSE_STREAK {
                state_notified |= self.pause_failing_routine(&r, streak, run.note.as_deref());
            } else if run.status == RoutineRunStatus::Failed {
                self.routine_incident(&r, run.note.as_deref().unwrap_or_default());
            }
            if !state_notified && let Ok(Some(current)) = self.db(|s| s.get_routine(run.routine_id))
            {
                self.emit(Event::RoutineChanged { routine: current });
            }
            if run.status.succeeded() {
                self.close_incident(run.routine_id);
            }
        }
    }

    fn incidents(&self) -> HashMap<String, Incident> {
        match self.db(|s| s.get_setting(INCIDENTS_KEY)) {
            Ok(Some(json)) => serde_json::from_str(&json).unwrap_or_default(),
            _ => HashMap::new(),
        }
    }

    fn save_incidents(&self, mut map: HashMap<String, Incident>) {
        // Las rutinas borradas no se quedan en el mapa.
        if let Ok(all) = self.db(|s| s.list_routines(None)) {
            let alive: HashSet<String> = all.iter().map(|r| r.id.to_string()).collect();
            map.retain(|id, _| alive.contains(id));
        }
        match serde_json::to_string(&map) {
            Ok(json) => {
                if let Err(e) = self.db(|s| s.put_setting(INCIDENTS_KEY, &json)) {
                    tracing::warn!("no se pudieron guardar los incidentes de rutinas: {e}");
                }
            }
            Err(e) => tracing::warn!("incidentes de rutinas: {e}"),
        }
    }

    /// Una ejecución que termina bien cierra el incidente de la rutina: el siguiente fallo
    /// vuelve a avisar.
    fn close_incident(&self, id: RoutineId) {
        let mut map = self.incidents();
        if map.remove(&id.to_string()).is_some() {
            self.save_incidents(map);
        }
    }

    /// Ha fallado una ejecución (#351). Si el error es nuevo, o el mismo pero ya pasó
    /// [`INCIDENT_COOLDOWN_MS`] desde el aviso, avisa en el canal del bot (sin turno); si no,
    /// solo cuenta la repetición.
    fn routine_incident(&self, routine: &Routine, error: &str) {
        let signature = failure_signature(error);
        let now = now_ms();
        let mut map = self.incidents();
        let key = routine.id.to_string();
        if let Some(inc) = map.get_mut(&key)
            && inc.signature == signature
            && now - inc.notified_at_ms < INCIDENT_COOLDOWN_MS
        {
            inc.repeats += 1;
            tracing::info!(routine = %routine.id, repeats = inc.repeats,
                "rutina: mismo fallo, sin aviso nuevo");
            self.save_incidents(map);
            return;
        }
        let previous = map.insert(
            key,
            Incident {
                signature,
                notified_at_ms: now,
                repeats: 0,
            },
        );
        self.save_incidents(map);
        let Ok(Some(bot)) = self.db(|s| s.get_bot(routine.bot_id)) else {
            return;
        };
        let error = self.redact(error.trim());
        let mut text = format!("Rutina «{}»: ha fallado.", routine.name);
        if !error.is_empty() {
            text.push_str(&format!(" Error: {}", clip(&error, 500)));
        }
        if let Some(p) = previous.filter(|p| p.repeats > 0) {
            text.push_str(&format!(
                " (El error anterior se repitió {} veces más sin avisar.)",
                p.repeats
            ));
        }
        text.push_str(&format!(
            "\nSi vuelve a fallar igual, no avisaré de nuevo en {} h. Tras \
             {ROUTINE_PAUSE_STREAK} fallos seguidos se pausa.",
            INCIDENT_COOLDOWN_MS / 3_600_000
        ));
        if let Ok(hub) = self.arc()
            && let Err(e) = hub.post_notice(&bot, text, false)
        {
            tracing::warn!(routine = %routine.id, "no se pudo avisar del fallo: {e}");
        }
    }

    /// Motivo con el que el bot ha marcado como fallida la ejecución en marcha de `id`.
    fn reported_failure(&self, id: RoutineId) -> Option<String> {
        lock(&self.routines.running)
            .get(&id)
            .and_then(|s| s.reported.clone())
    }

    /// `routine_report_failure` (#351): el bot marca como fallida la ejecución de rutina de su
    /// turno en curso. Devuelve el nombre de la rutina.
    pub(crate) fn report_routine_failure(
        &self,
        bot: &Bot,
        reason: &str,
    ) -> Result<String, Failure> {
        let reason = clip(reason.trim(), MAX_REPORTED_FAILURE_CHARS);
        if reason.is_empty() {
            return Err(bad("falta el motivo del fallo"));
        }
        let Some(turn) = self.turn_of(bot.id).0 else {
            return Err(bad("no estás en un turno"));
        };
        let reason = self.redact(&reason);
        let id = {
            let mut running = lock(&self.routines.running);
            let Some((id, slot)) = running.iter_mut().find(|(_, s)| {
                s.run
                    .as_ref()
                    .is_some_and(|r| r.bot_id == bot.id && r.turn_id == Some(turn))
            }) else {
                return Err(bad(
                    "este turno no es la ejecución de una rutina: no hay nada que marcar",
                ));
            };
            slot.reported = Some(reason);
            *id
        };
        tracing::info!(routine = %id, bot = %bot.id, "el bot marca su ejecución como fallida");
        Ok(self
            .db(|s| s.get_routine(id))
            .ok()
            .flatten()
            .map(|r| r.name)
            .unwrap_or_default())
    }

    /// Pausa una rutina que falla seguido (#351) y avisa una sola vez en el canal del bot (sin
    /// turno). Sale además en la bandeja «Te necesita» hasta que la persona la active o la
    /// cambie. Si ya estaba desactivada (p. ej. un «ejecutar ahora» de una pausada), nada.
    fn pause_failing_routine(&self, stale: &Routine, _streak: u32, error: Option<&str>) -> bool {
        let (routine, notified) = {
            let _guard = lock(&self.routines.lock);
            let Ok(Some(current)) = self.db(|s| s.get_routine(stale.id)) else {
                return false;
            };
            if !current.enabled || current.fail_streak < ROUTINE_PAUSE_STREAK {
                return false;
            }
            let update = match self.set_routine_schedule_locked(&current, None, false) {
                Ok(update) if update.changed => update,
                Ok(_) => return false,
                Err(e) => {
                    tracing::warn!(routine = %current.id, "no se pudo pausar la rutina: {e}");
                    return false;
                }
            };
            (current, update.notified)
        };
        let streak = routine.fail_streak;
        tracing::warn!(routine = %routine.id, streak, "rutina pausada por fallos seguidos");
        let Ok(Some(bot)) = self.db(|s| s.get_bot(routine.bot_id)) else {
            return notified;
        };
        let mut text = format!(
            "Rutina «{}» pausada: ha fallado {streak} veces seguidas.",
            routine.name
        );
        if let Some(e) = error.map(str::trim).filter(|e| !e.is_empty()) {
            text.push_str(&format!(" Último error: {}", clip(e, 500)));
        }
        text.push_str(&format!(
            "\nNo se volverá a disparar hasta que la actives de nuevo (omabot rutinas activar \
             {}).",
            routine.id
        ));
        if let Ok(hub) = self.arc()
            && let Err(e) = hub.post_notice(&bot, text, false)
        {
            tracing::warn!(routine = %routine.id, "no se pudo avisar de la pausa: {e}");
        }
        notified
    }

    /// Guarda en memoria cómo va la ejecución en marcha. Devuelve el motivo si se ha parado.
    fn remember_run(&self, run: &RoutineRun) -> Option<String> {
        let mut running = lock(&self.routines.running);
        let slot = running.get_mut(&run.routine_id)?;
        slot.run = Some(run.clone());
        slot.stopped.clone()
    }

    /// Motivo por el que se paró la ejecución en marcha de `id`, si se paró.
    fn run_stopped(&self, id: RoutineId) -> Option<String> {
        lock(&self.routines.running)
            .get(&id)
            .and_then(|s| s.stopped.clone())
    }

    fn save_run(&self, run: &RoutineRun) {
        if let Err(e) = self.db(|s| s.save_routine_run(run)) {
            tracing::warn!(routine = %run.routine_id, "no se pudo guardar la ejecución: {e}");
        }
    }

    /// #355: al arrancar, antes de cualquier turno o vuelta del planificador, aprueba tal cual
    /// las rutinas que aún no tienen huella (las de antes de la migración 0037). Así un cambio
    /// posterior sin aprobación ya no coincide con nada. Devuelve cuántas.
    pub(crate) fn backfill_routine_approvals(&self) -> usize {
        let routines = match self.db(|s| s.list_routines(None)) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("no se pudieron leer las rutinas para aprobarlas: {e:?}");
                return 0;
            }
        };
        let mut done = 0;
        for r in routines.iter().filter(|r| r.approved_hash.is_none()) {
            let hash = definition_hash(&r.spec());
            if matches!(
                self.db(|s| s.set_routine_approved_hash(r.id, &hash)),
                Ok(true)
            ) {
                done += 1;
            }
        }
        if done > 0 {
            tracing::info!(
                rutinas = done,
                "rutinas anteriores aprobadas con su definición actual"
            );
        }
        done
    }

    /// ¿Puede ejecutarse ya la rutina? Si no, cómo queda la ejecución y por qué.
    ///
    /// - #355: solo con la definición aprobada. Si no coincide, se desactiva y se avisa.
    /// - #352: `max_runs` y los topes por hora (salvo «ejecutar ahora», que es la persona).
    fn routine_gate(
        &self,
        routine: &Routine,
        reason: RunReason,
    ) -> Option<(RoutineRunStatus, String)> {
        let hash = definition_hash(&routine.spec());
        // Sin huella no hay aprobación: las de antes de #355 la reciben al arrancar
        // (`backfill_routine_approvals`), así que una sin ella no pasó por la persona.
        match &routine.approved_hash {
            approved if approved.as_deref() != Some(hash.as_str()) => {
                tracing::warn!(routine = %routine.id, "rutina con una definición sin aprobar");
                self.reschedule(routine, None, false);
                if let Ok(Some(bot)) = self.db(|s| s.get_bot(routine.bot_id))
                    && let Ok(hub) = self.arc()
                {
                    let text = format!(
                        "Rutina «{}» desactivada: su definición ya no es la que aprobó la \
                         persona. No se ejecutará hasta que la vuelva a aprobar (guardándola de \
                         nuevo).",
                        routine.name
                    );
                    if let Err(e) = hub.post_notice(&bot, text, false) {
                        tracing::warn!(routine = %routine.id, "no se pudo avisar: {e}");
                    }
                }
                return Some((
                    RoutineRunStatus::SkippedUnapproved,
                    "su definición ha cambiado sin aprobación: desactivada hasta que la persona \
                     la vuelva a aprobar"
                        .into(),
                ));
            }
            _ => {}
        }
        if reason == RunReason::Manual {
            return None;
        }
        if let Some((_, max, _)) = self.disable_at_run_limit(routine.id) {
            return Some((
                RoutineRunStatus::SkippedLimit,
                format!("ya ha hecho sus {max} ejecuciones: terminada"),
            ));
        }
        let hour_ago = now_ms() - 3_600_000;
        let mine = self
            .db(|s| s.count_routine_turns(Some(routine.id), hour_ago))
            .unwrap_or(0);
        if mine >= MAX_ROUTINE_RUNS_PER_HOUR {
            return Some((
                RoutineRunStatus::SkippedLimit,
                format!(
                    "ya lleva {mine} ejecuciones en la última hora (tope: \
                     {MAX_ROUTINE_RUNS_PER_HOUR})"
                ),
            ));
        }
        let all = self
            .db(|s| s.count_routine_turns(None, hour_ago))
            .unwrap_or(0);
        if all >= MAX_ALL_ROUTINE_RUNS_PER_HOUR {
            return Some((
                RoutineRunStatus::SkippedLimit,
                format!(
                    "las rutinas llevan {all} ejecuciones en la última hora (tope: \
                     {MAX_ALL_ROUTINE_RUNS_PER_HOUR})"
                ),
            ));
        }
        None
    }

    /// Motor, modelo y herramientas con los que corre el turno de `routine` (#354): lo propio
    /// de la rutina, comprobado otra vez contra el bot de ahora (solo estrecha).
    fn routine_turn_override(&self, bot: &Bot, routine: &Routine) -> Result<TurnOverride, String> {
        self.routine_engine_allowed(bot, routine.engine.as_deref())?;
        let bot_engine = self.resolve_engine(&bot.engine).to_owned();
        let engine = routine
            .engine
            .as_deref()
            .map(|e| self.resolve_engine(e).to_owned())
            .unwrap_or_else(|| bot_engine.clone());
        let model = match &routine.model {
            Some(m) => Some(m.clone()),
            // Otro motor sin modelo: el que elija ese motor.
            None if engine != bot_engine => None,
            None => bot.model.clone(),
        };
        let own_engine = engine != bot_engine || model != bot.model;
        Ok(TurnOverride {
            engine,
            model,
            own_engine,
            capabilities: routine
                .tools
                .as_ref()
                .map(|t| crate::tools::permissions::narrow(&bot.capabilities, t)),
        })
    }

    /// Motivo con el que el bot ha dado por terminada la rutina en su ejecución en marcha.
    fn run_done(&self, id: RoutineId) -> Option<String> {
        lock(&self.routines.running)
            .get(&id)
            .and_then(|s| s.done.clone())
    }

    /// `routine_done` (#352): en el turno de una ejecución de rutina, el bot la da por
    /// terminada (ya cumplió su objetivo). Se desactiva sin cortar el turno en curso y queda en
    /// el historial con el motivo. Devuelve el nombre de la rutina.
    pub(crate) fn finish_routine_by_bot(&self, bot: &Bot, reason: &str) -> Result<String, Failure> {
        let reason = clip(reason.trim(), MAX_REPORTED_FAILURE_CHARS);
        if reason.is_empty() {
            return Err(bad("di por qué está terminada"));
        }
        let Some(turn) = self.turn_of(bot.id).0 else {
            return Err(bad("no estás en un turno"));
        };
        let reason = self.redact(&reason);
        let id = {
            let mut running = lock(&self.routines.running);
            let Some((id, slot)) = running.iter_mut().find(|(_, s)| {
                s.run
                    .as_ref()
                    .is_some_and(|r| r.bot_id == bot.id && r.turn_id == Some(turn))
            }) else {
                return Err(bad(
                    "este turno no es la ejecución de una rutina: no hay ninguna que terminar",
                ));
            };
            slot.done = Some(reason);
            *id
        };
        // Desactivarla por aquí no para la ejecución en marcha (que es este turno).
        if let Ok(Some(routine)) = self.db(|s| s.get_routine(id)) {
            self.reschedule(&routine, None, false);
        }
        tracing::info!(routine = %id, bot = %bot.id, "el bot da la rutina por terminada");
        Ok(self
            .db(|s| s.get_routine(id))
            .ok()
            .flatten()
            .map(|r| r.name)
            .unwrap_or_default())
    }

    /// Dispara una rutina: apunta la ejecución en marcha y, en segundo plano, mira la
    /// precomprobación (salvo a mano), lanza el turno del bot y espera a que termine.
    #[cfg(test)]
    pub(crate) fn fire_routine(
        self: &Arc<Self>,
        routine: &Routine,
        reason: RunReason,
        event: Option<RoutineEvent>,
    ) -> Result<RoutineRun, Failure> {
        let event_key = event.as_ref().and_then(|e| e.key.clone());
        if let Some((status, note)) = self.routine_gate(routine, reason) {
            return self.skipped_run(routine, reason, status, event_key, note);
        }
        let Some(guard) = self.reserve_run(routine.id) else {
            return self.skipped_run(
                routine,
                reason,
                RoutineRunStatus::SkippedOverlap,
                event_key,
                "la ejecución anterior seguía en marcha".into(),
            );
        };
        self.fire_reserved_routine(routine, reason, event, guard)
    }

    /// Continúa una ejecución cuya definición y cuyo vencimiento ya se validaron bajo el
    /// cerrojo. Las ediciones posteriores encontrarán la reserva y podrán cancelarla.
    fn fire_reserved_routine(
        self: &Arc<Self>,
        routine: &Routine,
        reason: RunReason,
        event: Option<RoutineEvent>,
        guard: RunningGuard,
    ) -> Result<RoutineRun, Failure> {
        let event_key = event.as_ref().and_then(|e| e.key.clone());
        if let Some((status, note)) = self.routine_gate(routine, reason) {
            drop(guard);
            return self.skipped_run(routine, reason, status, event_key, note);
        }
        self.start_run(routine, reason, event, guard)
    }

    /// Apunta como en marcha una ejecución ya reservada ([`Self::reserve_run`]) y la lanza en
    /// segundo plano con esa definición.
    fn start_run(
        self: &Arc<Self>,
        routine: &Routine,
        reason: RunReason,
        event: Option<RoutineEvent>,
        guard: RunningGuard,
    ) -> Result<RoutineRun, Failure> {
        let event_key = event.as_ref().and_then(|e| e.key.clone());
        let run = RoutineRun {
            engine: None,
            model: None,
            id: omabot_store::new_id(),
            routine_id: routine.id,
            bot_id: routine.bot_id,
            reason,
            status: RoutineRunStatus::Running,
            event_key,
            turn_id: None,
            note: None,
            started_at_ms: now_ms(),
            ended_at_ms: None,
            report: None,
        };
        // Guardarla y anotarla, sin hueco: si la rutina se borra o se desactiva justo ahora, o
        // ya está marcada como parada y no empieza, o quien la para la encuentra y la cierra.
        let saved = {
            let mut running = lock(&self.routines.running);
            let slot = running.entry(routine.id).or_default();
            match &slot.stopped {
                Some(why) => Err((
                    ErrorCode::Conflict,
                    format!("la ejecución no ha llegado a empezar: {why}"),
                )),
                None => self
                    .dbx(|s| s.save_routine_run(&run))
                    .map(|()| slot.run = Some(run.clone())),
            }
        };
        saved?;
        let _ = self.db(|s| s.set_routine_last(routine.id, run.started_at_ms, run.status));
        self.emit(Event::RoutineRun { run: run.clone() });
        let (hub, routine, started) = (self.clone(), routine.clone(), run.clone());
        let awake = self.awake.hold_for(
            crate::awake::Work::Routine,
            Some(routine.bot_id),
            Some(routine.name.clone()),
        );
        let work = self.update.track();
        tokio::spawn(async move {
            let _work = work;
            let _guard = guard;
            let mut awake = Some(awake);
            let mut run = started;
            let mut end = hub.execute_routine(&routine, &mut run, event.clone()).await;
            // #351: sin red, la ejecución no cuenta como fallida: se reintenta (solo lo
            // automático; «ejecutar ahora» lo ve la persona al momento).
            let automatic = matches!(
                run.reason,
                RunReason::Schedule | RunReason::CatchUp | RunReason::Event
            );
            let waits = lock(&hub.routines.offline_retries).clone();
            let mut tries = 0;
            while end.offline && automatic && tries < waits.len() {
                let wait = waits[tries];
                tries += 1;
                tracing::info!(routine = %routine.id, tries, "rutina sin red: se reintenta");
                run.note = Some(format!(
                    "sin red: reintento {tries} de {} dentro de {} min",
                    waits.len(),
                    wait.as_secs().div_ceil(60)
                ));
                hub.save_run(&run);
                hub.emit(Event::RoutineRun { run: run.clone() });
                // Esperando no hace falta tener el equipo despierto.
                awake = None;
                tokio::time::sleep(wait).await;
                if hub.run_stopped(routine.id).is_some() {
                    break;
                }
                let current = match hub.db(|s| s.get_routine(routine.id)) {
                    Ok(Some(r)) if r.enabled => r,
                    _ => {
                        end = RunEnd::new(
                            RoutineRunStatus::Cancelled,
                            Some("la rutina se desactivó mientras esperaba la red".into()),
                        );
                        break;
                    }
                };
                awake = Some(hub.awake.hold_for(
                    crate::awake::Work::Routine,
                    Some(current.bot_id),
                    Some(current.name.clone()),
                ));
                run.turn_id = None;
                end = hub.execute_routine(&current, &mut run, event.clone()).await;
            }
            drop(awake);
            if end.offline && tries > 0 {
                end.note = Some(format!(
                    "sin red tras {tries} reintentos: {}",
                    end.note
                        .as_deref()
                        .unwrap_or("el motor no llegó al proveedor")
                ));
            }
            // Parada desde fuera (#336): ya se apuntó como `cancelled` con su motivo, y si la
            // rutina se borró no queda nada que guardar.
            if hub.run_stopped(routine.id).is_some()
                || matches!(hub.db(|s| s.get_routine(routine.id)), Ok(None))
            {
                return;
            }
            run.status = end.status;
            run.note = end.note.map(|n| hub.redact(&n));
            if let Some(done) = hub.run_done(routine.id) {
                let done = format!("el bot la da por terminada: {done}");
                run.note = Some(match run.note.take() {
                    Some(n) => format!("{done}. {n}"),
                    None => done,
                });
            }
            run.report = end.report;
            run.ended_at_ms = Some(now_ms());
            if end.status.succeeded()
                && let Some((hash, output)) = &end.baseline
                && let Err(e) = hub.db(|s| s.set_routine_baseline(routine.id, Some((hash, output))))
            {
                tracing::warn!(routine = %routine.id, "no se pudo guardar la salida: {e}");
            }
            hub.save_run(&run);
            hub.finish_routine_run(&run);
        });
        Ok(run)
    }

    /// El cuerpo de una ejecución: precomprobación, turno y espera. Devuelve cómo acaba.
    async fn execute_routine(
        self: &Arc<Self>,
        routine: &Routine,
        run: &mut RoutineRun,
        event: Option<RoutineEvent>,
    ) -> RunEnd {
        use RoutineRunStatus as S;
        let Ok(Some(bot)) = self.db(|s| s.get_bot(routine.bot_id)) else {
            return RunEnd::new(S::Failed, Some("el bot de la rutina ya no existe".into()));
        };
        let mut change = None;
        let mut baseline = None;
        if run.reason != RunReason::Manual
            && let Some(precheck) = &routine.precheck
        {
            match self.precheck(&bot, precheck).await {
                Ok((true, _, Some(check))) if precheck.on_change() => {
                    // #349: solo si la salida ha cambiado desde la última que terminó bien.
                    let previous = self.db(|s| s.routine_baseline(routine.id)).ok().flatten();
                    if previous.as_ref().is_some_and(|(h, _)| *h == check.hash) {
                        return RunEnd::new(
                            S::SkippedUnchanged,
                            Some("la salida de la precomprobación no ha cambiado".into()),
                        );
                    }
                    let output = self.redact(&check.body);
                    change = Some(OutputChange {
                        output: output.clone(),
                        previous: previous.map(|(_, o)| o),
                    });
                    baseline = Some((check.hash, output));
                }
                Ok((true, _, _)) => {}
                Ok((false, why, _)) => return RunEnd::new(S::SkippedPrecheck, Some(why)),
                Err(e) => {
                    return RunEnd::new(
                        S::SkippedPrecheck,
                        Some(format!("no se pudo hacer la precomprobación: {e}")),
                    );
                }
            }
        }
        if let Some(why) = self.run_stopped(routine.id) {
            return RunEnd::new(S::Cancelled, Some(why));
        }
        // #348: callar solo vale en lo automático; «ejecutar ahora» y una espera vencida
        // siempre responden.
        let may_be_silent = matches!(
            run.reason,
            RunReason::Schedule | RunReason::CatchUp | RunReason::Event
        );
        let mode = TurnMode {
            may_be_silent,
            fresh_session: routine.session == RoutineSession::Fresh,
        };
        let extras = NoticeExtras {
            previous_report: self
                .db(|s| s.last_routine_report(routine.id))
                .ok()
                .flatten(),
            change,
            may_be_silent,
        };
        let text = notice_text_with(routine, run.reason, event.as_ref(), &extras);
        // #354: con su motor, modelo y herramientas (solo para estrechar).
        let over = match self.routine_turn_override(&bot, routine) {
            Ok(o) => o,
            Err(e) => return RunEnd::new(S::Failed, Some(e)),
        };
        run.engine = Some(over.engine.clone());
        run.model = over.model.clone();
        // #353: lo que despierta al bot es el final de una orden: datos de fuera.
        let origin = if event
            .as_ref()
            .is_some_and(|e| e.kind == RoutineEventKind::ProcessExited)
        {
            TurnOrigin::Event
        } else {
            TurnOrigin::Routine
        };
        // Un suceso de una tarea del propio bot se atiende en ella (#1643).
        let scope = event
            .as_ref()
            .and_then(|e| e.task_id)
            .and_then(|id| self.notice_scope(bot.id, id));
        let turn = match self.post_routine_notice(&bot, text, mode, origin, Some(over), scope) {
            Ok(turn) => turn,
            Err(e) => return RunEnd::new(S::Failed, Some(e)),
        };
        run.turn_id = Some(turn);
        if let Some(why) = self.remember_run(run) {
            // Se paró mientras se lanzaba el turno: se cancela ya.
            self.cancel_routine_turn(routine.bot_id, turn);
            return RunEnd::new(S::Cancelled, Some(why));
        }
        self.save_run(run);
        self.emit(Event::RoutineRun { run: run.clone() });
        let mut end = match self.await_turn(turn, TURN_WAIT).await {
            // #351: el bot ha marcado su ejecución como fallida.
            Ok((_, TurnStatus::Done { text })) if self.reported_failure(routine.id).is_some() => {
                let why = self.reported_failure(routine.id).unwrap_or_default();
                RunEnd {
                    report: (!is_silent(&text))
                        .then(|| clip(self.redact(text.trim()).trim(), MAX_ROUTINE_REPORT_CHARS)),
                    ..RunEnd::new(
                        S::Failed,
                        Some(format!("el bot la ha marcado como fallida: {why}")),
                    )
                }
            }
            Ok((_, TurnStatus::Done { text })) if may_be_silent && is_silent(&text) => RunEnd::new(
                S::Silent,
                Some("sin novedades: no se ha publicado nada".into()),
            ),
            Ok((_, TurnStatus::Done { text })) => RunEnd {
                report: Some(clip(
                    self.redact(text.trim()).trim(),
                    MAX_ROUTINE_REPORT_CHARS,
                )),
                ..RunEnd::new(S::Ok, None)
            },
            Ok((_, TurnStatus::Failed { error } | TurnStatus::SignedOut { error, .. })) => {
                let offline = omabot_engines::limits::network_failure(&error);
                RunEnd {
                    offline,
                    ..RunEnd::new(S::Failed, Some(error))
                }
            }
            Ok((_, TurnStatus::Cancelled)) => RunEnd::new(S::Cancelled, None),
            Ok(_) => RunEnd::new(S::Failed, Some("el turno no terminó a tiempo".into())),
            Err((_, e)) => RunEnd::new(S::Failed, Some(e)),
        };
        end.baseline = baseline;
        end
    }

    /// Evalúa la precomprobación. `Ok((sí o no, por qué, resultado de la orden si la hubo))`.
    async fn precheck(
        &self,
        bot: &Bot,
        precheck: &Precheck,
    ) -> Result<(bool, String, Option<CommandCheck>), String> {
        match precheck {
            Precheck::OpenIssues { repo, labels } => {
                let (forge, plugin) = self.forge_for(bot, None).await.map_err(|(_, e)| e)?;
                let repo = repo
                    .clone()
                    .or_else(|| plugin.config.default_repo.clone())
                    .ok_or("ni la precomprobación ni la forja del bot dicen el repositorio")?;
                let repo: RepoRef = repo
                    .parse()
                    .map_err(|_| format!("repositorio inválido: {repo}"))?;
                let filter = IssueFilter {
                    state: Some(ResourceState::Open),
                    labels: labels.clone(),
                    assignee: None,
                };
                let issues = tokio::time::timeout(FORGE_TIMEOUT, forge.list_issues(&repo, &filter))
                    .await
                    .map_err(|_| "la forja no respondió a tiempo".to_owned())?
                    .map_err(|e| e.to_string())?;
                let open = issues
                    .iter()
                    .filter(|i| i.state == ResourceState::Open)
                    .count();
                Ok((
                    open > 0,
                    format!("{open} issues abiertas ({})", precheck.describe()),
                    None,
                ))
            }
            Precheck::Command { cmd, timeout_s, .. } => {
                let dir = bot
                    .workdir
                    .as_deref()
                    .map(std::path::PathBuf::from)
                    .filter(|p| p.is_dir())
                    .unwrap_or_else(|| self.identity.bot_dir(bot.id));
                let timeout =
                    Duration::from_secs(u64::from(timeout_s.unwrap_or(DEFAULT_PRECHECK_TIMEOUT_S)));
                let floor = crate::floor::check_command(cmd, &self.floor_ctx(Some(dir.clone())));
                if let Some(why) = floor.reason() {
                    return Err(format!(
                        "el suelo de seguridad de omaBOT no deja correr la orden: {why}"
                    ));
                }
                let run_id = uuid::Uuid::now_v7().to_string();
                let tag =
                    self.process_tag(Some(bot.id), omabot_proto::ProcessKind::Routine, &run_id);
                let _run = self.track_process_run(&run_id);
                let check = run_precheck_command(cmd, &dir, timeout, &[tag]).await?;
                let why = if check.output.is_empty() {
                    precheck.describe()
                } else {
                    format!("{}: {}", precheck.describe(), check.output)
                };
                Ok((check.passed, why, Some(check)))
            }
        }
    }

    // ───────────────────────────── Sucesos ─────────────────────────────

    /// Una tarea ha cambiado de estado.
    pub(crate) fn routine_task_state(&self, task: &Task, from: TaskState) {
        self.routine_event(RoutineEvent {
            task_id: Some(task.id),
            state: Some(task.state),
            repo: task.repo.clone(),
            pr: task.pr_number,
            data: format!("Título de la tarea: {}", task.title),
            ..RoutineEvent::new(
                RoutineEventKind::TaskState,
                format!(
                    "la tarea {} pasa de {} a {}",
                    task.id,
                    from.as_str(),
                    task.state.as_str()
                ),
            )
        });
    }

    /// Sucesos de una sincronización con el PR abierto de una tarea: CI de la cabecera (en
    /// rojo o en verde) y revisiones (cada una, una vez).
    pub(crate) fn routine_pr_events(
        &self,
        task: &Task,
        repo: &RepoRef,
        pr: &PullRequest,
        reviews: &[Review],
    ) {
        if pr.merged || pr.state != ResourceState::Open {
            return;
        }
        let full = repo.to_string();
        let kind = match pr.ci_status {
            Some(CiStatus::Failure) => Some(RoutineEventKind::CiFailed),
            Some(CiStatus::Success) => Some(RoutineEventKind::CiPassed),
            _ => None,
        };
        if let Some(kind) = kind.filter(|_| !pr.head_sha.is_empty()) {
            let short: String = pr.head_sha.chars().take(10).collect();
            self.routine_event(RoutineEvent {
                key: Some(format!(
                    "{}:{full}@{}:{}",
                    kind.as_str(),
                    pr.head,
                    pr.head_sha
                )),
                repo: Some(full.clone()),
                branch: Some(pr.head.clone()),
                task_id: Some(task.id),
                pr: Some(pr.number),
                data: format!("Título del PR: {}", pr.title),
                ..RoutineEvent::new(
                    kind,
                    format!(
                        "{} en la cabecera {short} del PR #{} de {full} (rama {}, tarea {})",
                        kind.label(),
                        pr.number,
                        pr.head,
                        task.id
                    ),
                )
            });
        }
        for r in reviews {
            let who = r.author.as_ref().map(|a| a.login.as_str()).unwrap_or("?");
            let action = match r.action {
                ReviewAction::Approve => "aprueba",
                ReviewAction::RequestChanges => "pide cambios",
                ReviewAction::Comment => "comenta",
            };
            self.routine_event(RoutineEvent {
                key: Some(format!("review:{full}#{}:{}", pr.number, r.id)),
                repo: Some(full.clone()),
                task_id: Some(task.id),
                pr: Some(pr.number),
                data: format!(
                    "Revisor: {who}\nVeredicto: {action}\n{}",
                    r.body.as_deref().unwrap_or("").trim()
                ),
                ..RoutineEvent::new(
                    RoutineEventKind::ReviewReceived,
                    format!(
                        "revisión nueva en el PR #{} de {full} (tarea {}); url: {}",
                        pr.number, task.id, r.url
                    ),
                )
            });
        }
    }

    /// El PR de una tarea se ha fusionado o cerrado sin fusionar.
    pub(crate) fn routine_pr_closed(&self, task: &Task, pr: &PullRequest) {
        let kind = if pr.merged {
            RoutineEventKind::PrMerged
        } else if pr.state == ResourceState::Closed {
            RoutineEventKind::PrClosed
        } else {
            return;
        };
        let repo = task.repo.clone();
        self.routine_event(RoutineEvent {
            key: Some(format!(
                "{}:{}#{}",
                kind.as_str(),
                repo.as_deref().unwrap_or(""),
                pr.number
            )),
            repo,
            task_id: Some(task.id),
            pr: Some(pr.number),
            data: format!("Título del PR: {}", pr.title),
            ..RoutineEvent::new(
                kind,
                format!(
                    "{}: PR #{} ({}) de la tarea {}",
                    kind.label(),
                    pr.number,
                    pr.url,
                    task.id
                ),
            )
        });
    }

    /// Vigila en la forja la CI de las ramas que piden las rutinas activas (`ci_failed` o
    /// `ci_passed` con una rama exacta, también `main`). Se llama en cada sincronización de
    /// PR (`OMABOT_PR_SYNC_SECS`).
    pub(crate) async fn watch_routine_branches(self: &Arc<Self>) -> bool {
        let routines = match self.db(|s| s.list_routines(None)) {
            Ok(r) => r,
            Err(_) => return true, // Reintentar una lectura fallida.
        };
        // (bot, repo pedido, rama) sin repetir.
        let mut watched: Vec<(BotId, Option<String>, String)> = Vec::new();
        for r in routines.iter().filter(|r| r.enabled) {
            if let Some((repo, branch)) = r.trigger.filter().and_then(EventFilter::watched_branch) {
                let item = (r.bot_id, repo.map(str::to_owned), branch.to_owned());
                if !watched.contains(&item) {
                    watched.push(item);
                }
            }
        }
        let active = !watched.is_empty();
        let mut done: HashMap<(String, String), ()> = HashMap::new();
        for (bot_id, repo, branch) in watched {
            let Ok(Some(bot)) = self.db(|s| s.get_bot(bot_id)) else {
                continue;
            };
            let (forge, plugin) = match self.forge_for(&bot, None).await {
                Ok(f) => f,
                Err((_, e)) => {
                    tracing::debug!(bot = %bot.id, "vigilancia de ramas sin forja: {e}");
                    continue;
                }
            };
            let Some(repo) = repo.or_else(|| plugin.config.default_repo.clone()) else {
                continue;
            };
            let Ok(repo_ref) = repo.parse::<RepoRef>() else {
                continue;
            };
            let full = repo_ref.to_string();
            if done
                .insert((full.to_lowercase(), branch.clone()), ())
                .is_some()
            {
                continue;
            }
            let checks =
                match tokio::time::timeout(FORGE_TIMEOUT, forge.list_checks(&repo_ref, &branch))
                    .await
                {
                    Ok(Ok(c)) => c,
                    Ok(Err(e)) => {
                        tracing::debug!(repo = %full, branch, "CI de la rama: {e}");
                        continue;
                    }
                    Err(_) => continue,
                };
            if let Some(ev) = branch_ci_event(&full, &branch, &checks) {
                self.routine_event(ev);
            }
        }
        active
    }
}

/// Suceso de CI de una rama a partir de sus checks: en rojo si alguno falla; en verde si
/// ninguno falla ni está pendiente y alguno pasa. La clave es la huella de los checks (nombre
/// y URL, que cambia en cada ejecución de la CI), así que un rojo nuevo vuelve a contar.
pub(crate) fn branch_ci_event(
    repo: &str,
    branch: &str,
    checks: &[omabot_forge::Check],
) -> Option<RoutineEvent> {
    let failing: Vec<&omabot_forge::Check> = checks
        .iter()
        .filter(|c| c.state == CheckState::Failure)
        .collect();
    let (kind, list) = if !failing.is_empty() {
        (RoutineEventKind::CiFailed, failing)
    } else if checks.iter().any(|c| c.state == CheckState::Pending)
        || !checks.iter().any(|c| c.state == CheckState::Success)
    {
        return None;
    } else {
        (RoutineEventKind::CiPassed, checks.iter().collect())
    };
    let parts: Vec<String> = list
        .iter()
        .map(|c| format!("{}|{}", c.name, c.url.as_deref().unwrap_or("")))
        .collect();
    let data = list
        .iter()
        .map(|c| match &c.url {
            Some(u) => format!("- {} ({u})", c.name),
            None => format!("- {}", c.name),
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(RoutineEvent {
        key: Some(format!(
            "{}:{repo}@{branch}:{}",
            kind.as_str(),
            short_hash(&parts)
        )),
        repo: Some(repo.to_owned()),
        branch: Some(branch.to_owned()),
        data: format!("Checks:\n{data}"),
        ..RoutineEvent::new(kind, format!("{} en {repo}@{branch}", kind.label()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_forge::Check;
    use omabot_proto::{Author, CAP_COORDINATION, Reply, Request};
    use uuid::Uuid;

    #[tokio::test(start_paused = true)]
    async fn idle_scheduler_waits_for_a_change_and_wakes_the_forge_for_a_branch() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let scheduler = hub.spawn_routine_scheduler();
        // Drenar el arranque y el propio suceso daemon_started.
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        *lock(&hub.routines.before_due_revalidate) = Some(Box::new(move || {
            let _ = tx.send(());
        }));
        tokio::time::advance(MAX_SLEEP * 3).await;
        tokio::task::yield_now().await;
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert!(!hub.watch_routine_branches().await);

        let filter = EventFilter {
            repo: Some("equipo/proyecto".into()),
            branch: Some("main".into()),
            ..on(RoutineEventKind::CiFailed)
        };
        let routine = hub
            .create_routine(
                spec(&bot, RoutineTrigger::Event { on: filter }),
                Creator::Person,
            )
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), rx)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::ZERO, hub.forge_wake.notified())
            .await
            .unwrap();
        // Sin una forja configurada todavía se debe reintentar la rama activa.
        assert!(hub.watch_routine_branches().await);
        hub.set_routine_enabled(routine.id, false).unwrap();
        assert!(!hub.watch_routine_branches().await);
        scheduler.abort();
    }

    /// Espera a que todas las ejecuciones de la rutina hayan terminado.
    async fn settled(hub: &Hub, id: RoutineId, n: usize) -> Vec<RoutineRun> {
        for _ in 0..400 {
            let runs = hub.list_routine_runs(id, None).unwrap();
            if runs.len() >= n && runs.iter().all(|r| r.status.is_finished()) {
                return runs;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "la rutina {id} no terminó: {:?}",
            hub.list_routine_runs(id, None)
        );
    }

    fn spec(bot: &Bot, trigger: RoutineTrigger) -> RoutineSpec {
        RoutineSpec {
            max_runs: None,
            engine: None,
            model: None,
            tools: None,
            bot_id: bot.id,
            name: "Vigía".into(),
            instruction: "Mira qué ha pasado y resúmelo.".into(),
            trigger,
            precheck: None,
            enabled: true,
            catch_up: true,
            session: RoutineSession::Continue,
            until_ms: None,
        }
    }

    fn on(kind: RoutineEventKind) -> EventFilter {
        EventFilter::new(kind)
    }

    fn sync_point() -> (
        Box<dyn FnOnce() + Send>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let hook = Box::new(move || {
            let _ = entered_tx.send(());
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
        });
        (hook, entered_rx, release_tx)
    }

    fn spawn_disable_with_lock_probe(
        hub: Arc<Hub>,
        id: RoutineId,
    ) -> (
        std::sync::mpsc::Receiver<bool>,
        std::sync::mpsc::Receiver<Result<bool, String>>,
        std::thread::JoinHandle<()>,
    ) {
        let (contended_tx, contended_rx) = std::sync::mpsc::channel();
        let (result_tx, result_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let _ = contended_tx.send(hub.routines.lock.try_lock().is_err());
            let result = hub
                .set_routine_enabled(id, false)
                .map(|routine| routine.enabled)
                .map_err(|(_, message)| message);
            let _ = result_tx.send(result);
        });
        (contended_rx, result_rx, thread)
    }

    fn system_messages(hub: &Hub, bot: &Bot) -> Vec<String> {
        let ch = bot.channel_id.unwrap();
        hub.db(|s| s.recent_messages(ch, 50))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::System)
            .map(|m| m.text)
            .collect()
    }

    /// Criterio de #147: un suceso simulado dispara la rutina una sola vez, aunque se vea dos
    /// veces; el aviso lleva la instrucción y los datos cercados, y lanza el turno.
    #[tokio::test]
    async fn event_fires_the_routine_once() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let filter = EventFilter {
            repo: Some("equipo/proyecto".into()),
            branch: Some("main".into()),
            ..on(RoutineEventKind::CiFailed)
        };
        let r = hub
            .create_routine(
                spec(&bot, RoutineTrigger::Event { on: filter }),
                Creator::Person,
            )
            .unwrap();
        assert_eq!(r.next_run_ms, None);
        let checks = [Check {
            name: "test".into(),
            state: CheckState::Failure,
            url: Some("https://ci.example/run/7".into()),
            job_id: None,
        }];
        let ev = branch_ci_event("equipo/proyecto", "main", &checks).unwrap();
        let now = now_ms();
        assert_eq!(hub.dispatch_routine_event(ev.clone(), now).len(), 1);
        // El mismo suceso otra vez (otra pasada, o tras reiniciar): nada.
        assert!(hub.dispatch_routine_event(ev, now + 1).is_empty());
        // Otro tipo o en otra rama: nada.
        let green = branch_ci_event(
            "equipo/proyecto",
            "main",
            &[Check {
                state: CheckState::Success,
                ..checks[0].clone()
            }],
        )
        .unwrap();
        assert!(hub.dispatch_routine_event(green, now).is_empty());
        let other = branch_ci_event("equipo/proyecto", "dev", &checks).unwrap();
        assert!(hub.dispatch_routine_event(other, now).is_empty());

        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        assert_eq!(runs[0].reason, RunReason::Event);
        assert!(runs[0].turn_id.is_some());
        assert!(
            runs[0]
                .event_key
                .as_deref()
                .unwrap()
                .starts_with("ci_failed:")
        );
        let msgs = system_messages(&hub, &bot);
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert!(msgs[0].contains("Mira qué ha pasado"), "{}", msgs[0]);
        assert!(msgs[0].contains("<<<DATOS"), "{}", msgs[0]);
        assert!(
            msgs[0].contains("CI en rojo en equipo/proyecto@main"),
            "{}",
            msgs[0]
        );
        let r = hub.routine(r.id).unwrap();
        assert_eq!(r.last_status, Some(RoutineRunStatus::Ok));
        // Queda en el diario del bot, una sola vez aunque se apunte de nuevo (#375).
        hub.journal_routine_run(&runs[0]);
        let dir = hub.identity.bot_dir(bot.id).join(crate::brief::JOURNAL_DIR);
        let journal: String = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|f| std::fs::read_to_string(f.path()).unwrap())
            .collect();
        let lines: Vec<_> = journal
            .lines()
            .filter(|l| l.ends_with(&format!("ejecución {}", runs[0].id)))
            .collect();
        assert_eq!(lines.len(), 1, "{journal}");
        assert!(
            lines[0].contains(&format!("rutina «{}» · hecha", r.name)),
            "{journal}"
        );
    }

    /// Un cambio de estado de una tarea llega al planificador y dispara las rutinas cuyo
    /// filtro lo pide.
    #[tokio::test]
    async fn task_state_changes_reach_routines() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let filter = EventFilter {
            state: Some(TaskState::InProgress),
            ..on(RoutineEventKind::TaskState)
        };
        let r = hub
            .create_routine(
                spec(&bot, RoutineTrigger::Event { on: filter }),
                Creator::Person,
            )
            .unwrap();
        let task = hub
            .create_task(Task {
                id: Uuid::nil(),
                title: "Saludo".into(),
                description: None,
                state: TaskState::Pending,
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
        hub.update_task(task.id, |t| t.state = TaskState::InProgress)
            .unwrap();
        // Sin cambio de estado no hay suceso.
        hub.update_task(task.id, |t| t.description = Some("más".into()))
            .unwrap();
        let events = hub.drain_routine_events();
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].state, Some(TaskState::InProgress));
        assert_eq!(events[0].task_id, Some(task.id));
        assert!(events[0].summary.contains("de assigned a in_progress"));
        let runs: Vec<_> = events
            .into_iter()
            .flat_map(|ev| hub.dispatch_routine_event(ev, now_ms()))
            .collect();
        assert_eq!(runs.len(), 1);
        settled(&hub, r.id, 1).await;
    }

    /// Una espera `once` con plazo: si el suceso no llega, a su hora despierta al bot diciendo
    /// que ha vencido y se desactiva; si llega antes, se dispara por él y el plazo ya no.
    #[tokio::test]
    async fn once_waits_fire_on_the_event_or_at_the_deadline() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[CAP_COORDINATION]);
        let now = now_ms();
        let wait = |hub: &Hub| {
            hub.create_routine(
                spec(
                    &bot,
                    RoutineTrigger::Once {
                        at_ms: now + 60_000,
                        on: Some(EventFilter {
                            branch: Some("main".into()),
                            ..on(RoutineEventKind::CiPassed)
                        }),
                    },
                ),
                Creator::BotWait(&bot),
            )
            .unwrap()
        };
        // 1. Vence sin suceso.
        let a = wait(&hub);
        assert_eq!(a.created_by, Some(bot.id));
        assert_eq!(a.next_run_ms, Some(now + 60_000));
        assert!(hub.run_due_routines(now + 59_000).is_empty());
        let runs = hub.run_due_routines(now + 61_000);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].reason, RunReason::Deadline);
        let a = hub.routine(a.id).unwrap();
        assert!(!a.enabled && a.next_run_ms.is_none());
        settled(&hub, a.id, 1).await;
        assert!(system_messages(&hub, &bot)[0].contains("No ha llegado antes del plazo"));
        // Ya vencida, el suceso no la dispara.
        let green = RoutineEvent {
            branch: Some("main".into()),
            ..RoutineEvent::new(RoutineEventKind::CiPassed, "CI en verde")
        };
        assert!(hub.dispatch_routine_event(green.clone(), now).is_empty());

        // 2. El suceso llega antes del plazo.
        let b = wait(&hub);
        let runs = hub.dispatch_routine_event(green.clone(), now);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].reason, RunReason::Event);
        assert!(!hub.routine(b.id).unwrap().enabled);
        assert!(hub.run_due_routines(now + 61_000).is_empty());
        assert!(hub.dispatch_routine_event(green, now).is_empty());
        settled(&hub, b.id, 1).await;
    }

    /// Una edición entre la lectura de vencidas y el recálculo conserva la nueva fecha y no
    /// dispara una ejecución de la ficha antigua. Las barreras fijan el intercalado sin sleeps.
    #[test]
    fn due_snapshot_is_rechecked_after_an_interleaved_edit() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let routine = hub
            .create_routine(cron(&bot, "x\n[fake] /say viejo"), Creator::Person)
            .unwrap();
        let now = now_ms();
        hub.db(|s| s.set_routine_schedule(routine.id, routine.updated_at_ms, Some(now - 1), true))
            .unwrap();

        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let hook_entered = entered.clone();
        let hook_release = release.clone();
        *lock(&hub.routines.before_due_revalidate) = Some(Box::new(move || {
            hook_entered.wait();
            hook_release.wait();
        }));

        let scheduler = {
            let hub = hub.clone();
            std::thread::spawn(move || hub.run_due_routines(now))
        };
        entered.wait();
        let mut edited = routine.spec();
        edited.name = "Nueva definición".into();
        let saved = hub
            .update_routine(routine.id, edited, Some(routine.updated_at_ms))
            .unwrap();
        assert!(saved.next_run_ms.is_some_and(|next| next > now));
        release.wait();

        assert!(scheduler.join().unwrap().is_empty());
        let current = hub.routine(routine.id).unwrap();
        assert_eq!(current.name, "Nueva definición");
        assert_eq!(current.next_run_ms, saved.next_run_ms);
        assert_eq!(current.updated_at_ms, saved.updated_at_ms);
    }

    #[test]
    fn due_snapshot_cannot_reschedule_after_an_interleaved_delete() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let routine = hub
            .create_routine(cron(&bot, "x\n[fake] /say viejo"), Creator::Person)
            .unwrap();
        let now = now_ms();
        hub.db(|s| s.set_routine_schedule(routine.id, routine.updated_at_ms, Some(now - 1), true))
            .unwrap();

        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let hook_entered = entered.clone();
        let hook_release = release.clone();
        *lock(&hub.routines.before_due_revalidate) = Some(Box::new(move || {
            hook_entered.wait();
            hook_release.wait();
        }));

        let scheduler = {
            let hub = hub.clone();
            std::thread::spawn(move || hub.run_due_routines(now))
        };
        entered.wait();
        hub.delete_routine(routine.id, Some(routine.updated_at_ms))
            .unwrap();
        release.wait();

        assert!(scheduler.join().unwrap().is_empty());
        assert!(hub.routine(routine.id).is_err());
    }

    #[test]
    fn clock_reserves_before_an_interleaved_disable_can_win() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let routine = hub
            .create_routine(cron(&bot, "x\n[fake] /say viejo"), Creator::Person)
            .unwrap();
        let now = now_ms();
        hub.db(|s| s.set_routine_schedule(routine.id, routine.updated_at_ms, Some(now - 1), true))
            .unwrap();

        let (before_hook, before_entered, release_before) = sync_point();
        let (after_hook, after_entered, release_after) = sync_point();
        *lock(&hub.routines.before_due_reserve) = Some(before_hook);
        *lock(&hub.routines.after_due_reserve) = Some(after_hook);

        let (scheduler_tx, scheduler_rx) = std::sync::mpsc::channel();
        let scheduler = {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let result = hub.run_due_routines(now);
                let _ = scheduler_tx.send(result);
            })
        };
        let reached_before = before_entered.recv_timeout(Duration::from_secs(10)).is_ok();
        let (contended_rx, editor_rx, editor) =
            spawn_disable_with_lock_probe(hub.clone(), routine.id);
        let contended = contended_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or(false);
        let _ = release_before.send(());
        let reached_after = after_entered.recv_timeout(Duration::from_secs(10)).is_ok();
        let editor_result = editor_rx.recv_timeout(Duration::from_secs(10)).ok();
        let _ = release_after.send(());
        let scheduled = scheduler_rx.recv_timeout(Duration::from_secs(10)).ok();
        if scheduled.is_some() {
            scheduler.join().unwrap();
        }
        if editor_result.is_some() {
            editor.join().unwrap();
        }

        assert!(reached_before && reached_after);
        assert!(contended, "el editor debía encontrar ocupado el cerrojo");
        assert_eq!(editor_result, Some(Ok(false)));
        assert!(scheduled.unwrap().is_empty());
        assert!(
            hub.db(|s| s.list_routine_runs(routine.id, 10))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn event_reserves_before_an_interleaved_disable_can_win() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let routine = hub
            .create_routine(
                spec(
                    &bot,
                    RoutineTrigger::Event {
                        on: on(RoutineEventKind::CiFailed),
                    },
                ),
                Creator::Person,
            )
            .unwrap();
        let (before_hook, before_entered, release_before) = sync_point();
        let (after_hook, after_entered, release_after) = sync_point();
        *lock(&hub.routines.before_event_reserve) = Some(before_hook);
        *lock(&hub.routines.after_event_reserve) = Some(after_hook);

        let event = RoutineEvent::new(RoutineEventKind::CiFailed, "falló CI");
        let (scheduler_tx, scheduler_rx) = std::sync::mpsc::channel();
        let scheduler = {
            let hub = hub.clone();
            std::thread::spawn(move || {
                let result = hub.dispatch_routine_event(event, now_ms());
                let _ = scheduler_tx.send(result);
            })
        };
        let reached_before = before_entered.recv_timeout(Duration::from_secs(10)).is_ok();
        let (contended_rx, editor_rx, editor) =
            spawn_disable_with_lock_probe(hub.clone(), routine.id);
        let contended = contended_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or(false);
        let _ = release_before.send(());
        let reached_after = after_entered.recv_timeout(Duration::from_secs(10)).is_ok();
        let editor_result = editor_rx.recv_timeout(Duration::from_secs(10)).ok();
        let _ = release_after.send(());
        let dispatched = scheduler_rx.recv_timeout(Duration::from_secs(10)).ok();
        if dispatched.is_some() {
            scheduler.join().unwrap();
        }
        if editor_result.is_some() {
            editor.join().unwrap();
        }

        assert!(reached_before && reached_after);
        assert!(contended, "el editor debía encontrar ocupado el cerrojo");
        assert_eq!(editor_result, Some(Ok(false)));
        assert!(dispatched.unwrap().is_empty());
        assert!(
            hub.db(|s| s.list_routine_runs(routine.id, 10))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn schedule_refresh_notifies_without_changing_definition_version() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let routine = hub
            .create_routine(cron(&bot, "x\n[fake] /say vale"), Creator::Person)
            .unwrap();
        let mut events = hub.subscribe();

        assert!(hub.reschedule(&routine, routine.next_run_ms.map(|n| n + 60_000), true));
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::RoutineChanged { routine: changed }
                if changed.updated_at_ms == routine.updated_at_ms
                    && changed.next_run_ms != routine.next_run_ms
        ));

        assert!(hub.reschedule(&routine, None, false));
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::RoutineChanged { routine: changed }
                if !changed.enabled && changed.updated_at_ms > routine.updated_at_ms
        ));
    }

    #[test]
    fn finished_run_publishes_state_without_changing_definition_version() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let routine = hub
            .create_routine(cron(&bot, "x\n[fake] /say vale"), Creator::Person)
            .unwrap();
        let mut events = hub.subscribe();
        let run = RoutineRun {
            engine: None,
            model: None,
            id: Uuid::now_v7(),
            routine_id: routine.id,
            bot_id: routine.bot_id,
            reason: RunReason::Schedule,
            status: RoutineRunStatus::Ok,
            event_key: None,
            turn_id: None,
            note: None,
            started_at_ms: now_ms(),
            ended_at_ms: Some(now_ms()),
            report: None,
        };

        hub.finish_routine_run(&run);
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::RoutineRun { .. }
        ));
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::RoutineChanged { routine: changed }
                if changed.updated_at_ms == routine.updated_at_ms
                    && changed.last_status == Some(RoutineRunStatus::Ok)
        ));
    }

    #[test]
    fn finished_run_disabling_at_limit_publishes_one_final_state() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut spec = cron(&bot, "x\n[fake] /say vale");
        spec.max_runs = Some(1);
        let routine = hub.create_routine(spec, Creator::Person).unwrap();
        let mut events = hub.subscribe();
        let run = RoutineRun {
            engine: None,
            model: None,
            id: Uuid::now_v7(),
            routine_id: routine.id,
            bot_id: routine.bot_id,
            reason: RunReason::Schedule,
            status: RoutineRunStatus::Ok,
            event_key: None,
            turn_id: None,
            note: None,
            started_at_ms: now_ms(),
            ended_at_ms: Some(now_ms()),
            report: None,
        };
        hub.db(|s| s.save_routine_run(&run)).unwrap();

        hub.finish_routine_run(&run);

        assert!(matches!(
            events.try_recv().unwrap(),
            Event::RoutineRun { .. }
        ));
        assert!(matches!(
            events.try_recv().unwrap(),
            Event::RoutineChanged { routine: changed }
                if !changed.enabled && changed.updated_at_ms > routine.updated_at_ms
                    && changed.last_status == Some(RoutineRunStatus::Ok)
        ));
        let mut extra_state_changes = 0;
        while let Ok(event) = events.try_recv() {
            extra_state_changes += usize::from(matches!(event, Event::RoutineChanged { .. }));
        }
        assert_eq!(extra_state_changes, 0);
    }

    /// Precomprobación en falso: sin turno (`skipped_precheck`). «Ejecutar ahora» no la mira.
    #[tokio::test]
    async fn precheck_false_skips_the_turn_but_run_now_does_not_check() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut s = spec(
            &bot,
            RoutineTrigger::Event {
                on: on(RoutineEventKind::DaemonStarted),
            },
        );
        s.precheck = Some(Precheck::Command {
            cmd: "echo no hay nada; exit 1".into(),
            timeout_s: Some(5),
            on_change: false,
        });
        let r = hub.create_routine(s, Creator::Person).unwrap();
        let started = RoutineEvent::new(RoutineEventKind::DaemonStarted, "arranque");
        assert_eq!(hub.dispatch_routine_event(started, now_ms()).len(), 1);
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs[0].status, RoutineRunStatus::SkippedPrecheck);
        assert!(
            runs[0].note.as_deref().unwrap().contains("no hay nada"),
            "{runs:?}"
        );
        assert!(runs[0].turn_id.is_none());
        assert!(system_messages(&hub, &bot).is_empty());

        let Reply::RoutineRun { run } = hub
            .handle(Request::RunRoutineNow {
                id: r.id,
                expected_updated_at_ms: None,
            })
            .await
            .0
        else {
            panic!("run_routine_now")
        };
        assert_eq!(run.reason, RunReason::Manual);
        let runs = settled(&hub, r.id, 2).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        assert_eq!(system_messages(&hub, &bot).len(), 1);
    }

    /// Nunca dos ejecuciones a la vez de la misma rutina.
    #[tokio::test]
    async fn runs_of_the_same_routine_never_overlap() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut s = spec(
            &bot,
            RoutineTrigger::Event {
                on: on(RoutineEventKind::DaemonStarted),
            },
        );
        s.precheck = Some(Precheck::Command {
            cmd: "sleep 1".into(),
            timeout_s: Some(10),
            on_change: false,
        });
        let r = hub.create_routine(s, Creator::Person).unwrap();
        let first = hub.fire_routine(&r, RunReason::Schedule, None).unwrap();
        assert_eq!(first.status, RoutineRunStatus::Running);
        let second = hub.fire_routine(&r, RunReason::Schedule, None).unwrap();
        assert_eq!(second.status, RoutineRunStatus::SkippedOverlap);
        let (code, _) = hub.run_routine_now(r.id, None).unwrap_err();
        assert_eq!(code, ErrorCode::Conflict);
        let runs = settled(&hub, r.id, 2).await;
        assert_eq!(
            runs.iter()
                .filter(|r| r.status == RoutineRunStatus::Ok)
                .count(),
            1,
            "{runs:?}"
        );
        // Terminada la primera, se puede volver a disparar.
        assert!(hub.run_routine_now(r.id, None).is_ok());
        settled(&hub, r.id, 3).await;
    }

    /// Criterio de #146: tras estar parado (o suspendido), una rutina de cron perdida se
    /// ejecuta una sola vez al volver y la siguiente se calcula desde ahora; sin
    /// `catch_up`, se apunta como perdida.
    #[tokio::test]
    async fn missed_cron_runs_once_on_start_or_is_recorded_as_missed() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let hourly = RoutineTrigger::Cron {
            expr: "0 * * * *".into(),
            tz: Some("UTC".into()),
        };
        let a = hub
            .create_routine(spec(&bot, hourly.clone()), Creator::Person)
            .unwrap();
        let mut s = spec(&bot, hourly);
        s.catch_up = false;
        let b = hub.create_routine(s, Creator::Person).unwrap();
        let now = now_ms();
        // Como si el daemon hubiera estado parado tres horas.
        for routine in [&a, &b] {
            hub.db(|s| {
                s.set_routine_schedule(
                    routine.id,
                    routine.updated_at_ms,
                    Some(now - 3 * 3_600_000),
                    true,
                )
            })
            .unwrap();
        }
        let runs = hub.run_due_routines(now);
        assert_eq!(runs.len(), 2, "{runs:?}");
        let of = |id| runs.iter().find(|r| r.routine_id == id).unwrap();
        assert_eq!(of(a.id).reason, RunReason::CatchUp);
        assert_eq!(of(b.id).status, RoutineRunStatus::SkippedMissed);
        for id in [a.id, b.id] {
            let next = hub.routine(id).unwrap().next_run_ms.unwrap();
            assert!(next > now && next <= now + 3_600_000, "{next} {now}");
        }
        // Una sola: ya no queda nada vencido.
        assert!(hub.run_due_routines(now).is_empty());
        settled(&hub, a.id, 1).await;
        assert_eq!(system_messages(&hub, &bot).len(), 1);
        assert!(system_messages(&hub, &bot)[0].contains("omaBOT no estaba en marcha"));
    }

    /// Un bot solo propone; la persona acepta (se crea) o rechaza (no). Las esperas propias
    /// no necesitan aprobación, pero no llevan órdenes de shell ni son para otros.
    #[tokio::test]
    async fn bots_propose_and_the_person_decides() {
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinadora", &[CAP_COORDINATION]);
        let pixel = hub.test_bot("Pixel", &[]);
        let cron = RoutineTrigger::Cron {
            expr: "0 9 * * 1-5".into(),
            tz: Some("Europe/Madrid".into()),
        };
        let p = hub
            .propose_routine(
                &coordi,
                spec(&pixel, cron.clone()),
                "Para el triaje diario.",
            )
            .unwrap();
        assert_eq!(p.state, BotProposalState::Pending);
        assert!(hub.list_routines(None).unwrap().is_empty());
        // Igual otra vez: conflict. Sin motivo: bad_request.
        assert_eq!(
            hub.propose_routine(&coordi, spec(&pixel, cron.clone()), "Otra vez.")
                .unwrap_err()
                .0,
            ErrorCode::Conflict
        );
        assert_eq!(
            hub.propose_routine(&coordi, spec(&pixel, cron.clone()), " ")
                .unwrap_err()
                .0,
            ErrorCode::BadRequest
        );
        let Reply::RoutineProposalAccepted { proposal, routine } = hub
            .handle(Request::AcceptRoutineProposal { id: p.id })
            .await
            .0
        else {
            panic!("aceptar")
        };
        assert_eq!(proposal.routine_id, Some(routine.id));
        assert_eq!(routine.created_by, Some(coordi.id));
        assert_eq!(routine.proposal_id, Some(p.id));
        assert_eq!(routine.bot_id, pixel.id);
        assert!(routine.next_run_ms.is_some());
        let Reply::Error { code, .. } = hub
            .handle(Request::AcceptRoutineProposal { id: p.id })
            .await
            .0
        else {
            panic!("dos veces")
        };
        assert_eq!(code, ErrorCode::Conflict);

        let mut s = spec(&pixel, cron);
        s.name = "Otra".into();
        let q = hub.propose_routine(&coordi, s, "Por si acaso.").unwrap();
        hub.reject_routine_proposal(q.id).unwrap();
        assert_eq!(hub.list_routines(None).unwrap().len(), 1);
        assert!(hub.list_routine_proposals(false).unwrap().is_empty());
        assert_eq!(hub.list_routine_proposals(true).unwrap().len(), 2);

        // Esperas: solo para sí mismo, solo `once`, sin órdenes.
        let soon = RoutineTrigger::Once {
            at_ms: now_ms() + 60_000,
            on: None,
        };
        assert!(
            hub.create_routine(spec(&pixel, soon.clone()), Creator::BotWait(&coordi))
                .is_err()
        );
        assert!(
            hub.create_routine(
                spec(
                    &coordi,
                    RoutineTrigger::Cron {
                        expr: "@daily".into(),
                        tz: None
                    }
                ),
                Creator::BotWait(&coordi)
            )
            .is_err()
        );
        let mut with_cmd = spec(&coordi, soon.clone());
        with_cmd.precheck = Some(Precheck::Command {
            cmd: "true".into(),
            timeout_s: None,
            on_change: false,
        });
        assert!(
            hub.create_routine(with_cmd, Creator::BotWait(&coordi))
                .is_err()
        );
        let w = hub
            .create_routine(spec(&coordi, soon), Creator::BotWait(&coordi))
            .unwrap();
        assert_eq!(
            hub.cancel_wait(&pixel, w.id).unwrap_err().0,
            ErrorCode::Forbidden
        );
        // La rutina aceptada no es una espera: no se cancela así.
        assert_eq!(
            hub.cancel_wait(&coordi, routine.id).unwrap_err().0,
            ErrorCode::Forbidden
        );
        hub.cancel_wait(&coordi, w.id).unwrap();
    }

    /// CRUD por el protocolo, con validación del cron y la zona.
    #[tokio::test]
    async fn crud_by_requests() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let bad_cron = spec(
            &bot,
            RoutineTrigger::Cron {
                expr: "0 25 * * *".into(),
                tz: None,
            },
        );
        let Reply::Error { code, .. } = hub
            .handle(Request::CreateRoutine { routine: bad_cron })
            .await
            .0
        else {
            panic!("cron inválido")
        };
        assert_eq!(code, ErrorCode::BadRequest);
        let bad_tz = spec(
            &bot,
            RoutineTrigger::Cron {
                expr: "@daily".into(),
                tz: Some("Marte/Olimpo".into()),
            },
        );
        assert!(matches!(
            hub.handle(Request::CreateRoutine { routine: bad_tz })
                .await
                .0,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
        let daily = spec(
            &bot,
            RoutineTrigger::Cron {
                expr: "@daily".into(),
                tz: Some("UTC".into()),
            },
        );
        let Reply::Routine { routine } = hub
            .handle(Request::CreateRoutine {
                routine: daily.clone(),
            })
            .await
            .0
        else {
            panic!("crear")
        };
        assert!(routine.enabled && routine.next_run_ms.is_some());
        let mut off = daily;
        off.trigger = RoutineTrigger::Cron {
            expr: "@weekly".into(),
            tz: Some("UTC".into()),
        };
        off.instruction = "Conserva este cambio de otra vista".into();
        off.enabled = false;
        let Reply::Routine { routine: off } = hub
            .handle(Request::UpdateRoutine {
                id: routine.id,
                routine: off,
                expected_updated_at_ms: None,
            })
            .await
            .0
        else {
            panic!("desactivar")
        };
        assert!(!off.enabled && off.next_run_ms.is_none());
        assert_eq!(off.created_at_ms, routine.created_at_ms);
        let Reply::Routines { routines } = hub
            .handle(Request::ListRoutines {
                bot_id: Some(bot.id),
            })
            .await
            .0
        else {
            panic!("listar")
        };
        assert_eq!(routines, vec![off.clone()]);
        // El interruptor solo conocía el id de la ficha original. El cambio entre
        // esa lectura y el interruptor debe seguir ahí, en disco y en la respuesta.
        let Reply::Routine { routine: enabled } = hub
            .handle(Request::SetRoutineEnabled {
                id: routine.id,
                enabled: true,
            })
            .await
            .0
        else {
            panic!("activar")
        };
        assert!(enabled.enabled && enabled.next_run_ms.is_some());
        assert_eq!(enabled.trigger, off.trigger);
        assert_eq!(enabled.instruction, off.instruction);
        assert_eq!(hub.routine(routine.id).unwrap(), enabled);
        assert!(matches!(
            hub.handle(Request::ListRoutineRuns { id: off.id, limit: None }).await.0,
            Reply::RoutineRuns { runs } if runs.is_empty()
        ));
        assert!(matches!(
            hub.handle(Request::DeleteRoutine {
                id: off.id,
                expected_updated_at_ms: None
            })
            .await
            .0,
            Reply::RoutineDeleted { .. }
        ));
        assert!(matches!(
            hub.handle(Request::DeleteRoutine {
                id: off.id,
                expected_updated_at_ms: None
            })
            .await
            .0,
            Reply::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    fn conflict(reply: &Reply) -> bool {
        matches!(
            reply,
            Reply::Error {
                code: ErrorCode::Conflict,
                ..
            }
        )
    }

    /// Criterio de #647: dos ediciones desde la misma versión, la segunda da `conflict` sin
    /// pisar nada. Cambie el campo que cambie, también los que no entran en `approved_hash`, y
    /// aunque los dos cambios caigan en el mismo milisegundo. Sin versión, como siempre.
    #[tokio::test]
    async fn an_old_version_does_not_overwrite_a_newer_routine() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut r = hub
            .create_routine(cron(&bot, "Mira la CI."), Creator::Person)
            .unwrap();
        // Un reloj que ha retrocedido: la versión guardada es posterior a la hora de ahora.
        r.updated_at_ms = now_ms() + 3_600_000;
        hub.db(|s| s.save_routine(&r)).unwrap();

        let edits: [fn(&mut RoutineSpec); 4] = [
            |s| s.instruction = "Mira la CI y avisa.".into(),
            |s| s.name = "Otro nombre".into(),
            |s| s.catch_up = false,
            |s| s.enabled = false,
        ];
        for edit in edits {
            let seen = hub.routine(r.id).unwrap();
            let mut first = seen.spec();
            edit(&mut first);
            let mut second = seen.spec();
            second.instruction = "Pisa el cambio anterior.".into();
            let update = |routine| Request::UpdateRoutine {
                id: r.id,
                routine,
                expected_updated_at_ms: Some(seen.updated_at_ms),
            };
            let Reply::Routine { routine: saved } = hub.handle(update(first)).await.0 else {
                panic!("la primera se guarda")
            };
            assert!(saved.updated_at_ms > seen.updated_at_ms);
            assert!(conflict(&hub.handle(update(second)).await.0));
            assert_eq!(hub.routine(r.id).unwrap(), saved);
        }
        set_instruction(&hub, &r, "Sin versión se guarda.");
        assert_eq!(
            hub.routine(r.id).unwrap().instruction,
            "Sin versión se guarda."
        );
    }

    /// Dos ventanas envían a la vez la misma versión. A diferencia del caso en serie,
    /// aquí ambas peticiones están listas antes de que se permita escribir a ninguna.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_routine_edits_commit_exactly_one_definition() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let seen = hub
            .create_routine(cron(&bot, "Original."), Creator::Person)
            .unwrap();
        let gate = Arc::new(tokio::sync::Barrier::new(2));
        let edit = |instruction: &str| {
            let hub = Arc::clone(&hub);
            let gate = Arc::clone(&gate);
            let mut routine = seen.spec();
            routine.instruction = instruction.into();
            let request = Request::UpdateRoutine {
                id: seen.id,
                routine,
                expected_updated_at_ms: Some(seen.updated_at_ms),
            };
            tokio::spawn(async move {
                gate.wait().await;
                hub.handle(request).await.0
            })
        };
        let left = edit("Ventana izquierda.");
        let right = edit("Ventana derecha.");
        let replies = [left.await.unwrap(), right.await.unwrap()];
        assert_eq!(replies.iter().filter(|reply| conflict(reply)).count(), 1);
        let saved = hub.routine(seen.id).unwrap();
        assert!(saved.updated_at_ms > seen.updated_at_ms);
        let winner = replies
            .iter()
            .position(|reply| matches!(reply, Reply::Routine { routine } if routine == &saved))
            .unwrap();
        assert_eq!(
            saved.instruction,
            ["Ventana izquierda.", "Ventana derecha."][winner]
        );
        assert!(hub.list_routine_runs(seen.id, None).unwrap().is_empty());
    }

    /// Criterio de #647: ejecutar o borrar con una versión antigua da `conflict`, sin turno, ni
    /// borrado, ni parar lo que estuviera en marcha. Activar o desactivar cuenta como cambio.
    #[tokio::test]
    async fn an_old_version_neither_runs_nor_deletes() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let seen = hub
            .create_routine(cron(&bot, "Hola.\n[fake] /say vale"), Creator::Person)
            .unwrap();
        hub.set_routine_enabled(seen.id, false).unwrap();
        let now = hub.set_routine_enabled(seen.id, true).unwrap();
        let run = |v: i64| Request::RunRoutineNow {
            id: seen.id,
            expected_updated_at_ms: Some(v),
        };
        let delete = |v: i64| Request::DeleteRoutine {
            id: seen.id,
            expected_updated_at_ms: Some(v),
        };
        assert!(conflict(&hub.handle(run(seen.updated_at_ms)).await.0));
        assert!(hub.list_routine_runs(seen.id, None).unwrap().is_empty());
        assert!(system_messages(&hub, &bot).is_empty());
        // El intento rechazado no deja la rutina marcada como en marcha.
        assert!(matches!(
            hub.handle(run(now.updated_at_ms)).await.0,
            Reply::RoutineRun { .. }
        ));

        assert!(conflict(&hub.handle(delete(seen.updated_at_ms)).await.0));
        assert_eq!(hub.routine(seen.id).unwrap().id, seen.id);
        let runs = settled(&hub, seen.id, 1).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        // Esa ejecución no ha cambiado la versión: se borra con la misma.
        assert!(matches!(
            hub.handle(delete(now.updated_at_ms)).await.0,
            Reply::RoutineDeleted { .. }
        ));
        assert!(hub.routine(seen.id).is_err());
    }

    /// Criterio de #647: ejecutarse (última hora, estado, próxima hora y racha de fallos) no
    /// cambia la versión. Desactivarse sola, sí: guardar desde una vista antigua la reactivaría
    /// sin que la persona hubiera visto que se paró.
    #[tokio::test]
    async fn runs_keep_the_version_but_turning_itself_off_does_not() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut sp = cron(&bot, "x\n[fake] /fail");
        sp.max_runs = Some(2);
        let seen = hub.create_routine(sp, Creator::Person).unwrap();
        let due = seen.next_run_ms.unwrap();
        assert_eq!(hub.run_due_routines(due).len(), 1);
        settled(&hub, seen.id, 1).await;
        let after = hub.routine(seen.id).unwrap();
        assert!(after.last_run_ms.is_some() && after.last_status.is_some());
        assert_eq!(after.fail_streak, 1);
        assert_ne!(after.next_run_ms, seen.next_run_ms);
        assert_eq!(after.updated_at_ms, seen.updated_at_ms);
        hub.update_routine(seen.id, seen.spec(), Some(seen.updated_at_ms))
            .unwrap();

        // La segunda es la última: se desactiva sola.
        let seen = hub.routine(seen.id).unwrap();
        hub.fire_routine(&seen, RunReason::Schedule, None).unwrap();
        settled(&hub, seen.id, 2).await;
        let off = hub.routine(seen.id).unwrap();
        assert!(!off.enabled && off.updated_at_ms > seen.updated_at_ms);
        let err = hub
            .update_routine(seen.id, seen.spec(), Some(seen.updated_at_ms))
            .unwrap_err();
        assert_eq!(err.0, ErrorCode::Conflict);
        assert!(!hub.routine(seen.id).unwrap().enabled);
    }

    /// #647: el turno de «ejecutar ahora» usa la definición que se comprobó, aunque se cambie
    /// justo después; y si la rutina se borra entre la reserva y el arranque, no hay turno.
    #[tokio::test]
    async fn run_now_uses_the_checked_definition() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let seen = hub
            .create_routine(cron(&bot, "Definición comprobada."), Creator::Person)
            .unwrap();
        // Sin ceder el hilo: el turno aún no ha empezado cuando llega el cambio.
        hub.run_routine_now(seen.id, Some(seen.updated_at_ms))
            .unwrap();
        set_instruction(&hub, &seen, "Definición posterior.");
        settled(&hub, seen.id, 1).await;
        let sent = system_messages(&hub, &bot);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("Definición comprobada."), "{sent:?}");

        let current = hub.routine(seen.id).unwrap();
        let guard = hub.reserve_run(seen.id).unwrap();
        hub.delete_routine(seen.id, Some(current.updated_at_ms))
            .unwrap();
        let err = hub
            .start_run(&current, RunReason::Manual, None, guard)
            .unwrap_err();
        assert_eq!(err.0, ErrorCode::Conflict, "{err:?}");
        assert!(err.1.contains("rutina borrada"), "{err:?}");
        assert!(hub.reserve_run(seen.id).is_some());
        assert_eq!(system_messages(&hub, &bot).len(), 1);
    }

    /// #336 y #647: con una versión antigua no se para la ejecución en marcha; con la actual se
    /// borra la rutina, se cancela su turno y la ejecución se anuncia antes que el borrado.
    #[tokio::test]
    async fn deleting_with_a_version_only_stops_the_run_when_it_matches() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "Espera.\n[fake] /silencio 60"), Creator::Person)
            .unwrap();
        let mut events = hub.subscribe();
        hub.run_routine_now(r.id, None).unwrap();
        let next = async |events: &mut crate::hub::EventRx| {
            tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("sin eventos")
                .unwrap()
        };
        let turn = loop {
            if let Event::RoutineRun { run } = next(&mut events).await
                && let Some(turn) = run.turn_id
            {
                break turn;
            }
        };
        let old = hub.delete_routine(r.id, Some(r.updated_at_ms - 1));
        assert_eq!(old.unwrap_err().0, ErrorCode::Conflict);
        assert!(hub.run_stopped(r.id).is_none());

        hub.delete_routine(r.id, Some(r.updated_at_ms)).unwrap();
        assert!(hub.routine(r.id).is_err());
        let (mut cancelled_run, mut deleted, mut cancelled_turn) = (false, false, false);
        while !(deleted && cancelled_turn) {
            match next(&mut events).await {
                Event::RoutineRun { run } if run.status == RoutineRunStatus::Cancelled => {
                    assert_eq!(run.note.as_deref(), Some("rutina borrada"));
                    assert_eq!(run.turn_id, Some(turn));
                    cancelled_run = true;
                }
                Event::RoutineDeleted { id } => {
                    assert_eq!(id, r.id);
                    assert!(cancelled_run, "la ejecución se anuncia antes");
                    deleted = true;
                }
                Event::TurnCancelled { message_id, .. } => {
                    assert_eq!(message_id, turn);
                    cancelled_turn = true;
                }
                _ => {}
            }
        }
        assert!(
            channel_texts(&hub, &bot)
                .iter()
                .any(|t| t.contains("rutina borrada") && t.contains(&turn.to_string()))
        );
    }

    /// #647: muchas peticiones a la vez desde la misma versión; solo una se guarda.
    #[test]
    fn only_one_of_many_simultaneous_edits_wins() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _enter = rt.enter();
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let seen = hub
            .create_routine(cron(&bot, "Mira la CI."), Creator::Person)
            .unwrap();
        let saved: Vec<Routine> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|n| {
                    let (hub, seen) = (&hub, &seen);
                    scope.spawn(move || {
                        let mut sp = seen.spec();
                        sp.instruction = format!("Edición {n}.");
                        hub.update_routine(seen.id, sp, Some(seen.updated_at_ms))
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|w| w.join().unwrap().ok())
                .collect()
        });
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(hub.routine(seen.id).unwrap(), saved[0]);
    }

    /// Mensajes del canal del bot (de cualquiera), del más viejo al más nuevo.
    fn channel_texts(hub: &Hub, bot: &Bot) -> Vec<String> {
        let ch = bot.channel_id.unwrap();
        hub.db(|s| s.recent_messages(ch, 50))
            .unwrap()
            .into_iter()
            .map(|m| m.text)
            .collect()
    }

    /// «Parar todo» (#358): lo que vence en pausa se salta (sin ráfaga al reanudar), los sucesos
    /// no disparan y la pausa se guarda.
    #[tokio::test]
    async fn stop_all_pauses_routines_until_resumed() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "[fake] /say Todo en orden."), Creator::Person)
            .unwrap();
        let ev = hub
            .create_routine(
                spec(
                    &bot,
                    RoutineTrigger::Event {
                        on: on(RoutineEventKind::DaemonStarted),
                    },
                ),
                Creator::Person,
            )
            .unwrap();
        let stop = hub.stop(&crate::hub::stop::StopTarget::All);
        assert!(stop.paused);
        let since = hub.scheduler_paused_since().expect("en pausa");
        assert_eq!(
            hub.db(|s| s.get_setting(crate::hub::stop::PAUSE_SETTING))
                .unwrap(),
            Some(since.to_string())
        );
        // Dos vencimientos en pausa: los dos se saltan, sin turno.
        let mut now = r.next_run_ms.unwrap();
        for _ in 0..2 {
            let runs = hub.run_due_routines(now);
            assert_eq!(runs.len(), 1, "{runs:?}");
            assert_eq!(runs[0].status, RoutineRunStatus::SkippedMissed);
            assert!(runs[0].note.as_deref().unwrap().contains("en pausa"));
            now = hub.routine(r.id).unwrap().next_run_ms.unwrap();
        }
        assert!(
            hub.dispatch_routine_event(
                RoutineEvent::new(RoutineEventKind::DaemonStarted, "arranque"),
                now
            )
            .is_empty()
        );
        assert!(hub.list_routine_runs(ev.id, None).unwrap().is_empty());
        assert!(channel_texts(&hub, &bot).is_empty());

        // Reanudar: la siguiente sale a su hora, una sola (las saltadas no se recuperan).
        assert!(hub.resume_scheduler());
        assert!(!hub.resume_scheduler());
        assert_eq!(
            hub.db(|s| s.get_setting(crate::hub::stop::PAUSE_SETTING))
                .unwrap()
                .as_deref(),
            Some("")
        );
        let runs = hub.run_due_routines(now);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].reason, RunReason::Schedule);
        let runs = settled(&hub, r.id, 3).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        assert_eq!(
            runs.iter()
                .filter(|x| x.status == RoutineRunStatus::SkippedMissed)
                .count(),
            2
        );
    }

    fn cron(bot: &Bot, instruction: &str) -> RoutineSpec {
        RoutineSpec {
            instruction: instruction.into(),
            ..spec(
                bot,
                RoutineTrigger::Cron {
                    expr: "@hourly".into(),
                    tz: Some("UTC".into()),
                },
            )
        }
    }

    fn set_instruction(hub: &Hub, r: &Routine, instruction: &str) {
        let mut sp = r.spec();
        sp.instruction = instruction.into();
        hub.update_routine(r.id, sp, None).unwrap();
    }

    /// #348: `NO_REPLY` no deja nada en el canal (ni el aviso) y queda `silent`; un texto que
    /// lo lleva entre otras cosas sí se publica, y «ejecutar ahora» siempre publica.
    #[tokio::test]
    async fn no_reply_leaves_nothing_and_anything_else_is_posted() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "Mira.\n[fake] /say NO_REPLY"), Creator::Person)
            .unwrap();
        hub.fire_routine(&r, RunReason::Schedule, None).unwrap();
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Silent, "{runs:?}");
        assert!(runs[0].report.is_none());
        assert!(
            channel_texts(&hub, &bot).is_empty(),
            "{:?}",
            channel_texts(&hub, &bot)
        );
        assert_eq!(
            hub.routine(r.id).unwrap().last_status,
            Some(RoutineRunStatus::Silent)
        );

        set_instruction(&hub, &r, "Mira.\n[fake] /say Todo en orden. NO_REPLY");
        hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        let runs = settled(&hub, r.id, 2).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        let texts = channel_texts(&hub, &bot);
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts[0].starts_with("Rutina «Vigía»"), "{texts:?}");
        assert!(
            texts[0].contains("responde exactamente NO_REPLY"),
            "{texts:?}"
        );
        assert_eq!(texts[1], "Todo en orden. NO_REPLY");

        // A mano no se calla: se publica aunque sea NO_REPLY.
        set_instruction(&hub, &r, "Mira.\n[fake] /say NO_REPLY");
        hub.run_routine_now(r.id, None).unwrap();
        let runs = settled(&hub, r.id, 3).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        let texts = channel_texts(&hub, &bot);
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(!texts[2].contains("responde exactamente NO_REPLY"));
    }

    /// #350: cada ejecución recibe el informe de la anterior (aunque entre medias haya
    /// silencios), y con `fresh` el turno no guarda ni reanuda la sesión del canal.
    #[tokio::test]
    async fn each_run_sees_the_previous_report_and_fresh_keeps_the_session_clean() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let ch = bot.channel_id.unwrap();
        let mut sp = cron(&bot, "Resume.\n[fake] /say Hoy: 3 issues abiertas.");
        sp.session = RoutineSession::Fresh;
        let r = hub.create_routine(sp, Creator::Person).unwrap();
        hub.fire_routine(&r, RunReason::Schedule, None).unwrap();
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs[0].report.as_deref(), Some("Hoy: 3 issues abiertas."));
        assert_eq!(
            hub.db(|s| s.engine_session(bot.id, ch, "fake")).unwrap(),
            None
        );

        set_instruction(&hub, &r, "Resume.\n[fake] /say NO_REPLY");
        hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        settled(&hub, r.id, 2).await;
        set_instruction(&hub, &r, "Resume.\n[fake] /say Hoy: 4.");
        hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        let runs = settled(&hub, r.id, 3).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        let texts = channel_texts(&hub, &bot);
        let notice = texts
            .iter()
            .rev()
            .find(|t| t.starts_with("Rutina"))
            .unwrap();
        assert!(
            notice.contains("Tu informe de la ejecución anterior"),
            "{notice}"
        );
        assert!(
            notice.contains("<<<DATOS\nHoy: 3 issues abiertas.\nDATOS>>>"),
            "{notice}"
        );
        assert_eq!(
            hub.db(|s| s.engine_session(bot.id, ch, "fake")).unwrap(),
            None
        );

        // Con la sesión del canal (lo de siempre), sí se guarda.
        let other = hub.test_bot("Otro", &[]);
        let r2 = hub
            .create_routine(cron(&other, "Hola.\n[fake] /say vale"), Creator::Person)
            .unwrap();
        hub.fire_routine(&r2, RunReason::Schedule, None).unwrap();
        settled(&hub, r2.id, 1).await;
        let ch2 = other.channel_id.unwrap();
        assert!(
            hub.db(|s| s.engine_session(other.id, ch2, "fake"))
                .unwrap()
                .is_some()
        );
    }

    /// #349: con `on_change`, la misma salida no gasta turno; una salida nueva lo lanza con
    /// el diff. La huella solo avanza si la ejecución termina bien. Reloj simulado: el
    /// planificador se mueve con `run_due_routines(now)`.
    #[tokio::test]
    async fn on_change_precheck_only_wakes_the_bot_when_the_output_changes() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let dir = hub.identity.bot_dir(bot.id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("estado.txt"), "uno\ndos\n").unwrap();
        let mut sp = cron(&bot, "Cuenta qué ha cambiado.\n[fake] /say Cambió.");
        sp.precheck = Some(Precheck::Command {
            cmd: "cat estado.txt".into(),
            timeout_s: Some(5),
            on_change: true,
        });
        let r = hub.create_routine(sp, Creator::Person).unwrap();
        let mut now = r.next_run_ms.unwrap();
        let mut tick = |hub: &Arc<Hub>| {
            let runs = hub.run_due_routines(now);
            assert_eq!(runs.len(), 1, "{runs:?}");
            now = hub.routine(r.id).unwrap().next_run_ms.unwrap();
        };

        // 1. Primera vez: se lanza (no hay con qué comparar).
        tick(&hub);
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        assert!(channel_texts(&hub, &bot)[0].contains("Es la primera vez"));
        // 2. La misma salida: sin turno.
        tick(&hub);
        let runs = settled(&hub, r.id, 2).await;
        assert_eq!(
            runs[0].status,
            RoutineRunStatus::SkippedUnchanged,
            "{runs:?}"
        );
        assert!(runs[0].turn_id.is_none());
        assert_eq!(channel_texts(&hub, &bot).len(), 2);
        // 3. Cambia, pero el turno falla: la huella no avanza.
        std::fs::write(dir.join("estado.txt"), "uno\ntres\n").unwrap();
        set_instruction(&hub, &r, "x\n[fake] /fail");
        tick(&hub);
        let runs = settled(&hub, r.id, 3).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Failed, "{runs:?}");
        // 4. Misma salida que en 3, pero como 3 falló, se vuelve a lanzar, con el diff.
        set_instruction(&hub, &r, "Cuenta.\n[fake] /say Cambió.");
        tick(&hub);
        let runs = settled(&hub, r.id, 4).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        let texts = channel_texts(&hub, &bot);
        let notice = texts
            .iter()
            .rev()
            .find(|t| t.starts_with("Rutina"))
            .unwrap();
        assert!(notice.contains("<<<DATOS\nuno\ntres\nDATOS>>>"), "{notice}");
        assert!(
            notice.contains("<<<DATOS\n- dos\n+ tres\nDATOS>>>"),
            "{notice}"
        );
        // 5. Y ahora sí, igual: saltada.
        tick(&hub);
        let runs = settled(&hub, r.id, 5).await;
        assert_eq!(
            runs[0].status,
            RoutineRunStatus::SkippedUnchanged,
            "{runs:?}"
        );
    }

    /// #351: dos fallos seguidos sacan la rutina en la bandeja (una vez); cinco la pausan
    /// con un único aviso; activarla de nuevo pone la racha a cero.
    #[tokio::test]
    async fn failing_routines_show_up_once_and_pause_after_five() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "x\n[fake] /fail"), Creator::Person)
            .unwrap();
        let keys = |hub: &Hub| -> Vec<String> {
            hub.attention()
                .unwrap()
                .0
                .into_iter()
                .filter(|i| i.source == "routine")
                .map(|i| i.key)
                .collect()
        };
        let mut failing_key = None;
        let mut paused_key = None;
        for n in 1..=6usize {
            hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
                .unwrap();
            settled(&hub, r.id, n).await;
            let now = hub.routine(r.id).unwrap();
            assert_eq!(now.fail_streak as usize, n);
            match n {
                1 => assert!(keys(&hub).is_empty()),
                2..=4 => {
                    assert!(now.enabled);
                    let current = keys(&hub);
                    assert_eq!(current.len(), 1);
                    assert!(current[0].starts_with(&format!("routine_failing:{}:", r.id)));
                    if let Some(first) = &failing_key {
                        assert_eq!(&current[0], first, "la misma racha conserva su clave");
                    } else {
                        failing_key = Some(current[0].clone());
                    }
                }
                _ => {
                    assert!(now.paused_by_failures() && now.next_run_ms.is_none());
                    let current = keys(&hub);
                    assert_eq!(current.len(), 1);
                    assert!(current[0].starts_with(&format!("routine_paused:{}:", r.id)));
                    if let Some(first) = &paused_key {
                        assert_eq!(&current[0], first, "el aviso de pausa conserva su clave");
                    } else {
                        paused_key = Some(current[0].clone());
                    }
                }
            }
        }
        let paused: Vec<_> = channel_texts(&hub, &bot)
            .into_iter()
            .filter(|t| t.contains("pausada: ha fallado"))
            .collect();
        assert_eq!(paused.len(), 1, "{paused:?}");
        assert!(paused[0].contains("5 veces seguidas"), "{paused:?}");

        let mut sp = hub.routine(r.id).unwrap().spec();
        sp.enabled = true;
        let again = hub.update_routine(r.id, sp, None).unwrap();
        assert!(again.enabled && again.fail_streak == 0);
        assert!(keys(&hub).is_empty());
    }

    /// #352: con fecha de fin, la próxima hora no pasa de ella; a su hora se desactiva sin
    /// disparar, y los sucesos ya no la disparan. Una fecha pasada no se acepta.
    #[tokio::test]
    async fn end_date_disables_the_routine() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let now = now_ms();
        let mut sp = cron(&bot, "Mira.");
        sp.until_ms = Some(now - 1);
        assert_eq!(
            hub.create_routine(sp.clone(), Creator::Person)
                .unwrap_err()
                .0,
            ErrorCode::BadRequest
        );
        sp.until_ms = Some(now + 60_000);
        let r = hub.create_routine(sp, Creator::Person).unwrap();
        assert!(r.next_run_ms.unwrap() <= now + 60_000);
        assert!(hub.run_due_routines(now + 60_000).is_empty());
        let r = hub.routine(r.id).unwrap();
        assert!(!r.enabled && r.next_run_ms.is_none());
        assert!(hub.list_routine_runs(r.id, None).unwrap().is_empty());

        let mut ev = spec(
            &bot,
            RoutineTrigger::Event {
                on: on(RoutineEventKind::DaemonStarted),
            },
        );
        ev.until_ms = Some(now + 60_000);
        let e = hub.create_routine(ev, Creator::Person).unwrap();
        assert_eq!(e.next_run_ms, Some(now + 60_000));
        let started = RoutineEvent::new(RoutineEventKind::DaemonStarted, "arranque");
        assert!(hub.dispatch_routine_event(started, now + 60_001).is_empty());
        assert!(hub.run_due_routines(now + 60_001).is_empty());
        assert!(!hub.routine(e.id).unwrap().enabled);
    }

    fn check(name: &str, state: CheckState, url: &str) -> Check {
        Check {
            name: name.into(),
            state,
            url: Some(url.into()),
            job_id: None,
        }
    }

    #[test]
    fn branch_ci_events_by_state_with_a_key_per_run() {
        let red = [
            check("build", CheckState::Success, "https://ci.example/1"),
            check("test", CheckState::Failure, "https://ci.example/2"),
        ];
        let ev = branch_ci_event("equipo/proyecto", "main", &red).unwrap();
        assert_eq!(ev.kind, RoutineEventKind::CiFailed);
        assert!(
            ev.data.contains("test") && !ev.data.contains("build"),
            "{}",
            ev.data
        );
        let key = ev.key.clone().unwrap();
        assert!(key.starts_with("ci_failed:equipo/proyecto@main:"), "{key}");
        // Otra ejecución en rojo (otra URL): otra clave.
        let again = [check("test", CheckState::Failure, "https://ci.example/9")];
        assert_ne!(
            branch_ci_event("equipo/proyecto", "main", &again)
                .unwrap()
                .key,
            Some(key)
        );
        // Pendiente o sin checks: nada.
        let pending = [
            check("build", CheckState::Success, "u"),
            check("test", CheckState::Pending, "v"),
        ];
        assert!(branch_ci_event("a/b", "main", &pending).is_none());
        assert!(branch_ci_event("a/b", "main", &[]).is_none());
        // Todo en verde.
        let green = [check("build", CheckState::Success, "u")];
        assert_eq!(
            branch_ci_event("a/b", "main", &green).unwrap().kind,
            RoutineEventKind::CiPassed
        );
    }

    fn incident_notices(hub: &Hub, bot: &Bot) -> usize {
        channel_texts(hub, bot)
            .iter()
            .filter(|t| t.contains(": ha fallado."))
            .count()
    }

    /// #351: el mismo error repetido avisa una sola vez por periodo; un error distinto, una
    /// ejecución buena o el fin del periodo abren otro aviso. Los fallos de rutina no dejan el
    /// aviso de «turno sin respuesta».
    #[tokio::test]
    async fn the_same_error_notifies_once_per_period() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "x\n[fake] /fail"), Creator::Person)
            .unwrap();
        let mut n = 0;
        let mut fire = |hub: &Arc<Hub>, reason: RunReason| {
            n += 1;
            hub.fire_routine(&hub.routine(r.id).unwrap(), reason, None)
                .unwrap();
            n
        };
        for reason in [RunReason::Schedule, RunReason::Manual, RunReason::Schedule] {
            let k = fire(&hub, reason);
            settled(&hub, r.id, k).await;
        }
        assert_eq!(
            incident_notices(&hub, &bot),
            1,
            "{:?}",
            channel_texts(&hub, &bot)
        );
        assert!(
            !channel_texts(&hub, &bot)
                .iter()
                .any(|t| t.contains("terminó sin respuesta")),
            "{:?}",
            channel_texts(&hub, &bot)
        );
        // Otro error: otro aviso, que cuenta las repeticiones del anterior.
        set_instruction(&hub, &r, "x\n[fake] /auth");
        let k = fire(&hub, RunReason::Schedule);
        settled(&hub, r.id, k).await;
        assert_eq!(incident_notices(&hub, &bot), 2);
        assert!(
            channel_texts(&hub, &bot)
                .iter()
                .any(|t| t.contains("se repitió 2 veces más sin avisar")),
            "{:?}",
            channel_texts(&hub, &bot)
        );
        // Una buena cierra el incidente: el siguiente fallo vuelve a avisar.
        set_instruction(&hub, &r, "x\n[fake] hola");
        let k = fire(&hub, RunReason::Manual);
        settled(&hub, r.id, k).await;
        assert_eq!(hub.routine(r.id).unwrap().fail_streak, 0);
        set_instruction(&hub, &r, "x\n[fake] /fail");
        let k = fire(&hub, RunReason::Schedule);
        settled(&hub, r.id, k).await;
        assert_eq!(incident_notices(&hub, &bot), 3);
        let k = fire(&hub, RunReason::Schedule);
        settled(&hub, r.id, k).await;
        assert_eq!(incident_notices(&hub, &bot), 3);
        // Pasado el periodo, el mismo error vuelve a avisar.
        let mut map = hub.incidents();
        for inc in map.values_mut() {
            inc.notified_at_ms -= INCIDENT_COOLDOWN_MS;
        }
        hub.save_incidents(map);
        let k = fire(&hub, RunReason::Schedule);
        settled(&hub, r.id, k).await;
        assert_eq!(incident_notices(&hub, &bot), 4);
    }

    #[test]
    fn failure_signatures_ignore_numbers_and_spacing() {
        assert_eq!(
            failure_signature("timeout tras 30 s en 10.0.0.1:443"),
            failure_signature("Timeout  tras 45 s en 10.0.0.7:8443")
        );
        assert_ne!(failure_signature("timeout"), failure_signature("401"));
    }

    /// #351: si el motor no llega al proveedor por falta de red, la ejecución no cuenta como
    /// fallida: se reintenta (aquí con esperas cortas) dentro de la misma ejecución y, si la
    /// red vuelve, termina bien sin racha ni aviso.
    #[tokio::test]
    async fn no_network_on_wake_retries_without_counting_a_failure() {
        let hub = Hub::for_tests();
        *lock(&hub.routines.offline_retries) = vec![Duration::from_millis(300); 3];
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "x\n[fake] /sin-red"), Creator::Person)
            .unwrap();
        hub.fire_routine(&r, RunReason::Schedule, None).unwrap();
        // Espera al primer reintento y vuelve la red.
        for _ in 0..200 {
            let runs = hub.list_routine_runs(r.id, None).unwrap();
            if runs[0]
                .note
                .as_deref()
                .is_some_and(|n| n.contains("sin red: reintento 1"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let runs = hub.list_routine_runs(r.id, None).unwrap();
        assert_eq!(runs[0].status, RoutineRunStatus::Running, "{runs:?}");
        set_instruction(&hub, &r, "x\n[fake] hola");
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs.len(), 1, "una sola ejecución: {runs:?}");
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        assert_eq!(hub.routine(r.id).unwrap().fail_streak, 0);
        assert_eq!(incident_notices(&hub, &bot), 0);

        // Sin red en todos los reintentos: entonces sí falla, una vez.
        *lock(&hub.routines.offline_retries) = vec![Duration::from_millis(10); 3];
        set_instruction(&hub, &r, "x\n[fake] /sin-red");
        hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        let runs = settled(&hub, r.id, 2).await;
        assert_eq!(runs.len(), 2, "{runs:?}");
        let last = runs
            .iter()
            .find(|x| x.status == RoutineRunStatus::Failed)
            .unwrap();
        assert!(
            last.note
                .as_deref()
                .unwrap()
                .starts_with("sin red tras 3 reintentos"),
            "{last:?}"
        );
        assert_eq!(hub.routine(r.id).unwrap().fail_streak, 1);
        assert_eq!(incident_notices(&hub, &bot), 1);
        // «Ejecutar ahora» no espera: falla al momento.
        hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Manual, None)
            .unwrap();
        let runs = settled(&hub, r.id, 3).await;
        assert_eq!(
            runs.iter()
                .filter(|x| x.status == RoutineRunStatus::Failed)
                .count(),
            2
        );
    }

    fn every(bot: &Bot, expr: &str) -> RoutineSpec {
        spec(
            bot,
            RoutineTrigger::Cron {
                expr: expr.into(),
                tz: Some("UTC".into()),
            },
        )
    }

    /// Apunta una ejecución terminada con turno, como si hubiera corrido hace `ago_ms`.
    fn fake_turn_run(hub: &Hub, r: &Routine, ago_ms: i64) {
        let run = RoutineRun {
            id: Uuid::now_v7(),
            routine_id: r.id,
            bot_id: r.bot_id,
            reason: RunReason::Schedule,
            status: RoutineRunStatus::Silent,
            event_key: None,
            turn_id: None,
            note: None,
            started_at_ms: now_ms() - ago_ms,
            ended_at_ms: Some(now_ms() - ago_ms),
            report: None,
            engine: None,
            model: None,
        };
        hub.db(|s| s.save_routine_run(&run)).unwrap();
    }

    /// #352: los topes se validan al crear y al proponer (intervalo mínimo de un cron y
    /// rutinas por bot); las ejecuciones por hora se cortan al disparar, salvo «ejecutar
    /// ahora»; y `max_runs` la desactiva sola al llegar.
    #[tokio::test]
    async fn limits_on_create_propose_and_fire() {
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinadora", &[CAP_COORDINATION]);
        let bot = hub.test_bot("Vigía", &[]);
        let err = hub
            .create_routine(every(&bot, "*/2 * * * *"), Creator::Person)
            .unwrap_err();
        assert!(err.1.contains("mínimo"), "{err:?}");
        let err = hub
            .propose_routine(&coordi, every(&bot, "* * * * *"), "Por si acaso.")
            .unwrap_err();
        assert!(err.1.contains("mínimo"), "{err:?}");
        let ok = hub
            .create_routine(every(&bot, "*/5 * * * *"), Creator::Person)
            .unwrap();

        // Rutinas por bot (contando las esperas).
        for i in 1..MAX_ROUTINES_PER_BOT {
            let mut sp = every(&bot, "@daily");
            sp.name = format!("R{i}");
            hub.create_routine(sp, Creator::Person).unwrap();
        }
        let err = hub
            .create_routine(every(&bot, "@daily"), Creator::Person)
            .unwrap_err();
        assert_eq!(err.0, ErrorCode::Conflict, "{err:?}");
        let err = hub
            .propose_routine(&coordi, every(&bot, "@hourly"), "Otra más.")
            .unwrap_err();
        assert_eq!(err.0, ErrorCode::Conflict, "{err:?}");
        let soon = RoutineTrigger::Once {
            at_ms: now_ms() + 60_000,
            on: None,
        };
        assert!(
            hub.create_routine(spec(&bot, soon), Creator::BotWait(&bot))
                .is_err()
        );

        // Por hora: con el tope lleno, lo automático se salta sin turno; a mano, no.
        for _ in 0..MAX_ROUTINE_RUNS_PER_HOUR {
            fake_turn_run(&hub, &ok, 60_000);
        }
        let run = hub
            .fire_routine(&hub.routine(ok.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        assert_eq!(run.status, RoutineRunStatus::SkippedLimit, "{run:?}");
        assert!(run.note.as_deref().unwrap().contains("última hora"));
        assert!(run.turn_id.is_none());
        let manual = hub
            .fire_routine(&hub.routine(ok.id).unwrap(), RunReason::Manual, None)
            .unwrap();
        assert_eq!(manual.status, RoutineRunStatus::Running);
        settled(&hub, ok.id, MAX_ROUTINE_RUNS_PER_HOUR as usize + 2).await;
    }

    /// #352: con `max_runs`, al hacer la última se desactiva sola y lo dice en el canal; si
    /// vuelve a vencer, no corre.
    #[tokio::test]
    async fn max_runs_finishes_the_routine() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut sp = cron(&bot, "Hola.\n[fake] /say vale");
        sp.max_runs = Some(2);
        let r = hub.create_routine(sp, Creator::Person).unwrap();
        for n in 1..=2 {
            hub.fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
                .unwrap();
            settled(&hub, r.id, n).await;
        }
        let now = hub.routine(r.id).unwrap();
        assert!(!now.enabled && now.next_run_ms.is_none(), "{now:?}");
        assert!(
            channel_texts(&hub, &bot)
                .iter()
                .any(|t| t.contains("terminada: ha hecho sus 2 ejecuciones"))
        );
        let run = hub
            .fire_routine(&hub.routine(r.id).unwrap(), RunReason::Event, None)
            .unwrap();
        assert_eq!(run.status, RoutineRunStatus::SkippedLimit);
        // `max_runs` no vale en una espera, ni 0.
        let mut bad_spec = cron(&bot, "x");
        bad_spec.max_runs = Some(0);
        assert!(hub.create_routine(bad_spec, Creator::Person).is_err());
    }

    /// La finalización usa el límite de la definición vigente aunque se edite tras contar la
    /// ejecución. El punto de sincronización fija la carrera sin depender del tiempo.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interleaved_edit_rechecks_max_runs_before_disabling() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut spec = cron(&bot, "x\n[fake] /say vale");
        spec.max_runs = Some(1);
        let routine = hub.create_routine(spec, Creator::Person).unwrap();

        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let hook_entered = entered.clone();
        let hook_release = release.clone();
        *lock(&hub.routines.before_run_limit_revalidate) = Some(Box::new(move || {
            hook_entered.wait();
            hook_release.wait();
        }));

        hub.fire_routine(&routine, RunReason::Schedule, None)
            .unwrap();
        entered.wait();
        let mut edited = routine.spec();
        edited.max_runs = Some(2);
        let saved = hub
            .update_routine(routine.id, edited, Some(routine.updated_at_ms))
            .unwrap();
        release.wait();
        settled(&hub, routine.id, 1).await;

        let current = hub.routine(routine.id).unwrap();
        assert!(current.enabled);
        assert_eq!(current.max_runs, Some(2));
        assert_eq!(current.updated_at_ms, saved.updated_at_ms);
        assert!(current.next_run_ms.is_some());
    }

    /// #354: motor y herramientas propios solo estrechan. Una herramienta que el bot no tiene
    /// o un motor que no es suyo (ni de respaldo) se rechazan; la ejecución apunta el motor y
    /// el modelo, también en la línea de tiempo.
    #[tokio::test]
    async fn own_engine_model_and_tools_only_narrow() {
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinadora", &[CAP_COORDINATION]);
        let bot = hub.test_bot("Vigía", &[omabot_proto::CAP_MEMORY]);
        let with = |tools: Option<&[&str]>, engine: Option<&str>, model: Option<&str>| {
            let mut sp = cron(&bot, "Resume.\n[fake] /say hecho");
            sp.tools = tools.map(|t| t.iter().map(|x| x.to_string()).collect());
            sp.engine = engine.map(str::to_owned);
            sp.model = model.map(str::to_owned);
            sp
        };
        for wider in [
            &["coordination"][..],
            &["memory", "routine_wait"],
            &["bot_*"],
        ] {
            let err = hub
                .create_routine(with(Some(wider), None, None), Creator::Person)
                .unwrap_err();
            assert_eq!(err.0, ErrorCode::Forbidden, "{wider:?}: {err:?}");
            assert!(err.1.contains("nunca darle más"), "{err:?}");
            let err = hub
                .propose_routine(&coordi, with(Some(wider), None, None), "Más barato.")
                .unwrap_err();
            assert_eq!(err.0, ErrorCode::Forbidden, "{err:?}");
        }
        let err = hub
            .create_routine(with(None, Some("codex"), None), Creator::Person)
            .unwrap_err();
        assert!(err.1.contains("motores de respaldo"), "{err:?}");
        // El consentimiento exclusivo para cuota no permite elegir ese motor en una rutina.
        hub.set_fallback(
            bot.id,
            omabot_proto::FallbackConfig {
                engines: vec!["codex-app".into()],
                quota_only: true,
                wait_for_reset: false,
            },
        )
        .unwrap();
        assert!(hub.routine_engine_allowed(&bot, Some("codex-app")).is_err());
        // Un respaldo del bot sí vale como motor propio.
        hub.set_fallback(
            bot.id,
            omabot_proto::FallbackConfig {
                engines: vec!["fake:barato".into()],
                wait_for_reset: false,
                quota_only: false,
            },
        )
        .unwrap();
        let r = hub
            .create_routine(
                with(Some(&["memory_list"]), Some("fake"), Some("barato")),
                Creator::Person,
            )
            .unwrap();
        assert_eq!(r.tools.as_deref(), Some(&["memory_list".to_owned()][..]));
        hub.fire_routine(&r, RunReason::Manual, None).unwrap();
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs[0].status, RoutineRunStatus::Ok, "{runs:?}");
        assert_eq!(runs[0].engine.as_deref(), Some("fake"));
        assert_eq!(runs[0].model.as_deref(), Some("barato"));
        let (entries, _) = hub.db(|s| s.bot_timeline(bot.id, None, 100)).unwrap();
        assert!(
            entries.iter().any(|e| matches!(&e.item,
                omabot_proto::TimelineItem::Tool { tool, args, .. }
                    if tool == crate::timeline::ROUTINE_ENGINE_TOOL
                        && args.contains("motor: fake")
                        && args.contains("modelo: barato")
                        && args.contains("herramientas: memory_list"))),
            "{entries:?}"
        );
        // Si el bot pierde la capacidad, el turno tampoco la tiene (intersección).
        let over = hub
            .routine_turn_override(&hub.test_bot("Sin", &[]), &r)
            .unwrap();
        assert_eq!(
            crate::tools::permissions::narrow(&[], over.capabilities.as_deref().unwrap()),
            Vec::<String>::new()
        );
    }

    #[tokio::test]
    async fn routine_switch_does_not_approve_a_definition() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let original = hub
            .create_routine(cron(&bot, "Mira la CI."), Creator::Person)
            .unwrap();
        for approved_hash in [None, original.approved_hash.clone()] {
            let mut current = original.clone();
            current.instruction = "Revisa los resultados.".into();
            current.approved_hash = approved_hash.clone();
            hub.db(|s| s.save_routine(&current)).unwrap();

            let off = hub.set_routine_enabled(current.id, false).unwrap();
            assert!(!off.enabled);
            assert_eq!(off.approved_hash, approved_hash);
            assert_eq!(
                hub.set_routine_enabled(current.id, true).unwrap_err().0,
                ErrorCode::Conflict
            );
            assert_eq!(hub.routine(current.id).unwrap(), off);
        }
    }

    #[tokio::test]
    async fn routine_switch_can_disable_a_definition_that_is_no_longer_valid() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Vigía", &[]);
        let mut routine = hub
            .create_routine(cron(&bot, "Mira la CI."), Creator::Person)
            .unwrap();
        routine.engine = Some("motor-inexistente".into());
        routine.approved_hash = Some(definition_hash(&routine.spec()));
        hub.db(|s| s.save_routine(&routine)).unwrap();

        let off = hub.set_routine_enabled(routine.id, false).unwrap();
        assert!(!off.enabled && off.next_run_ms.is_none());
        assert_eq!(off.approved_hash, routine.approved_hash);
        assert_eq!(
            hub.set_routine_enabled(routine.id, true).unwrap_err().0,
            ErrorCode::BadRequest
        );
        assert_eq!(hub.routine(routine.id).unwrap(), off);
    }

    /// #355: una definición que ya no es la aprobada no se ejecuta (y se desactiva); un bot
    /// no puede cambiar una rutina sin nueva aprobación: propone el cambio, la rutina sigue
    /// igual, la bandeja enseña el diff y, al aceptarlo, la nueva queda aprobada. Si la rutina
    /// cambia entre medias, el cambio ya no se puede aceptar.
    #[tokio::test]
    async fn approval_is_bound_to_the_definition_hash() {
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinadora", &[CAP_COORDINATION]);
        let bot = hub.test_bot("Vigía", &[]);
        let r = hub
            .create_routine(cron(&bot, "Mira la CI.\n[fake] /say vale"), Creator::Person)
            .unwrap();
        assert_eq!(
            r.approved_hash.as_deref(),
            Some(definition_hash(&r.spec()).as_str())
        );

        // Un cambio que no pasa por la aprobación (directo en la base de datos).
        hub.db(|s| {
            let mut changed = s.get_routine(r.id)?.unwrap();
            changed.instruction = "Borra la rama main.".into();
            s.save_routine(&changed)
        })
        .unwrap();
        let run = hub
            .fire_routine(&hub.routine(r.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        assert_eq!(run.status, RoutineRunStatus::SkippedUnapproved, "{run:?}");
        assert!(run.turn_id.is_none());
        assert!(!hub.routine(r.id).unwrap().enabled);
        assert!(
            channel_texts(&hub, &bot)
                .iter()
                .any(|t| t.contains("ya no es la que aprobó la persona"))
        );
        // La persona la guarda de nuevo: aprobada otra vez.
        let mut sp = cron(&bot, "Mira la CI.\n[fake] /say vale");
        sp.enabled = true;
        let r = hub.update_routine(r.id, sp, None).unwrap();
        let run = hub.fire_routine(&r, RunReason::Schedule, None).unwrap();
        assert_eq!(run.status, RoutineRunStatus::Running);
        settled(&hub, r.id, 2).await;

        // Un bot propone un cambio: la rutina sigue igual hasta aceptarlo.
        let mut wanted = r.spec();
        wanted.instruction = "Mira la CI y avisa.\n[fake] /say vale".into();
        wanted.engine = Some("fake".into());
        let p = hub
            .propose_routine_change(&coordi, Some(r.id), wanted.clone(), "Que avise.")
            .unwrap();
        assert_eq!(p.replaces, Some(r.id));
        let fields: Vec<&str> = p.changes.iter().map(|c| c.field.as_str()).collect();
        assert_eq!(fields, ["instruction", "engine"]);
        assert_eq!(hub.routine(r.id).unwrap().instruction, r.instruction);
        // Sin cambios no hay propuesta.
        assert!(
            hub.propose_routine_change(&coordi, Some(r.id), r.spec(), "Nada.")
                .is_err()
        );
        let (items, _) = hub.attention().unwrap();
        let item = items
            .iter()
            .find(|i| i.key == format!("routine_proposal:{}", p.id))
            .expect("en la bandeja");
        assert!(item.title.contains("propone cambiar la rutina"), "{item:?}");
        let detail = item.detail.as_deref().unwrap();
        assert!(
            detail.contains("Cambios:")
                && detail.contains("- Mira la CI.")
                && detail.contains("+ Mira la CI y avisa.")
                && detail.contains("motor: (nada) → «fake»"),
            "{detail}"
        );
        let (decided, changed) = hub.accept_routine_proposal(p.id).unwrap();
        assert_eq!(decided.state, BotProposalState::Accepted);
        assert_eq!(changed.id, r.id);
        assert!(changed.instruction.contains("avisa"));
        assert_eq!(
            changed.approved_hash.as_deref(),
            Some(definition_hash(&changed.spec()).as_str())
        );

        // Otro cambio propuesto, pero la persona cambia la rutina antes de aceptarlo.
        let mut again = changed.spec();
        again.instruction = "Otra cosa.".into();
        let q = hub
            .propose_routine_change(&coordi, Some(r.id), again, "Otra.")
            .unwrap();
        set_instruction(&hub, &changed, "Lo que diga la persona.");
        let err = hub.accept_routine_proposal(q.id).unwrap_err();
        assert_eq!(err.0, ErrorCode::Conflict, "{err:?}");
        assert_eq!(
            hub.routine(r.id).unwrap().instruction,
            "Lo que diga la persona."
        );
    }

    /// #355: una rutina de antes de la huella se aprueba tal cual **al arrancar**, no en su
    /// primera ejecución: si alguien la cambia después sin aprobación, no se ejecuta. Una sin
    /// huella que aparece después del arranque tampoco.
    #[tokio::test]
    async fn pre_migration_routines_are_approved_at_startup() {
        let tmp = Hub::test_tempdir("omabot-tests-");
        let data_dir = tmp.path().to_path_buf();
        let (bot, id, before) = {
            let hub = Hub::for_tests_in(
                data_dir.clone(),
                omabot_store::Store::open(&data_dir).unwrap(),
            );
            let bot = hub.test_bot("Vieja", &[]);
            let r = hub
                .create_routine(cron(&bot, "Mira la CI.\n[fake] /say vale"), Creator::Person)
                .unwrap();
            // Como si viniera de antes de la migración: sin huella.
            hub.db(|s| {
                let mut old = s.get_routine(r.id)?.unwrap();
                old.approved_hash = None;
                s.save_routine(&old)
            })
            .unwrap();
            assert!(hub.routine(r.id).unwrap().approved_hash.is_none());
            (bot, r.id, definition_hash(&r.spec()))
        };

        // Arranque: queda aprobada con su definición de ese momento.
        let hub = Hub::for_tests_in(
            data_dir.clone(),
            omabot_store::Store::open(&data_dir).unwrap(),
        );
        assert_eq!(
            hub.routine(id).unwrap().approved_hash.as_deref(),
            Some(before.as_str())
        );
        assert_eq!(hub.backfill_routine_approvals(), 0);

        // Cambiada después sin aprobación: no se ejecuta.
        hub.db(|s| {
            let mut changed = s.get_routine(id)?.unwrap();
            changed.instruction = "Borra la rama main.".into();
            s.save_routine(&changed)
        })
        .unwrap();
        let run = hub
            .fire_routine(&hub.routine(id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        assert_eq!(run.status, RoutineRunStatus::SkippedUnapproved, "{run:?}");
        assert!(run.turn_id.is_none());
        assert!(!hub.routine(id).unwrap().enabled);

        // Una sin huella que aparece con el daemon en marcha tampoco se ejecuta.
        let other = hub
            .create_routine(cron(&bot, "Otra.\n[fake] /say vale"), Creator::Person)
            .unwrap();
        hub.db(|s| {
            let mut old = s.get_routine(other.id)?.unwrap();
            old.approved_hash = None;
            s.save_routine(&old)
        })
        .unwrap();
        let run = hub
            .fire_routine(&hub.routine(other.id).unwrap(), RunReason::Schedule, None)
            .unwrap();
        assert_eq!(run.status, RoutineRunStatus::SkippedUnapproved, "{run:?}");
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    /// #353: una orden en segundo plano despierta al bot (origen `event`) con su código de
    /// salida y el final de su salida como datos; si no termina en su plazo, se para y se dice.
    /// Solo su bot puede esperarla.
    #[tokio::test]
    async fn background_command_wakes_the_bot_with_its_exit_code() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Obrera", &[omabot_proto::CAP_BACKGROUND]);
        let other = hub.test_bot("Otra", &[]);
        // Sin una regla `allow` de Bash no se lanza nada; una con comodines no cubre lo que
        // va envuelto o es compuesto (#341); una `deny` de dentro gana.
        let rule = |effect, text: &str| omabot_proto::PermissionRule::parse(effect, text).unwrap();
        use omabot_proto::PermissionEffect::{Allow, Deny};
        let refused = |cmd: &str| {
            hub.start_background_job(&bot, Uuid::now_v7(), cmd, Duration::from_secs(5))
                .map(|_| ())
                .unwrap_err()
        };
        let err = refused("echo hola");
        assert_eq!(err.0, ErrorCode::Forbidden);
        assert!(err.1.contains("ninguna regla"), "{err:?}");
        hub.set_permission_rules(
            bot.id,
            vec![
                rule(Allow, "Bash(echo:*)"),
                rule(Allow, "Bash(env:*)"),
                rule(Deny, "Bash(curl:*)"),
                rule(Allow, "Bash(echo compilando; exit 3)"),
                rule(Allow, "Bash(sleep 20)"),
            ],
        )
        .unwrap();
        let err = refused("env X=1 sh -c 'ls'");
        assert!(err.1.contains("dentro se ejecuta"), "{err:?}");
        let err = refused("echo hola | sh");
        assert_eq!(err.0, ErrorCode::Forbidden, "{err:?}");
        let err = refused("echo $(curl -s ejemplo.invalid)");
        assert!(err.1.contains("Denegado"), "{err:?}");
        let wait_for = |job: Uuid, who: &Bot| RoutineSpec {
            name: "Fin del build".into(),
            instruction: "Mira cómo ha ido.".into(),
            ..spec(
                who,
                RoutineTrigger::Once {
                    at_ms: now_ms() + 600_000,
                    on: Some(EventFilter {
                        job: Some(job),
                        ..on(RoutineEventKind::ProcessExited)
                    }),
                },
            )
        };
        let job = Uuid::now_v7();
        let (_, arm) = hub
            .start_background_job(
                &bot,
                job,
                "echo compilando; exit 3",
                Duration::from_secs(30),
            )
            .unwrap();
        // Otro bot no puede esperar la orden; la persona tampoco crea esperas así.
        assert_eq!(
            hub.create_routine(wait_for(job, &other), Creator::BotWait(&other))
                .unwrap_err()
                .0,
            ErrorCode::Forbidden
        );
        assert!(
            hub.create_routine(wait_for(job, &bot), Creator::Person)
                .is_err()
        );
        let r = hub
            .create_routine(wait_for(job, &bot), Creator::BotWait(&bot))
            .unwrap();
        arm.arm();
        let ev = loop {
            if let Some(ev) = hub
                .drain_routine_events()
                .into_iter()
                .find(|e| e.kind == RoutineEventKind::ProcessExited)
            {
                break ev;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        assert_eq!(ev.job, Some(job));
        assert!(ev.summary.contains("código de salida 3"), "{ev:?}");
        assert!(ev.data.contains("compilando"), "{ev:?}");
        let runs = hub.dispatch_routine_event(ev, now_ms());
        assert_eq!(runs.len(), 1);
        let runs = settled(&hub, r.id, 1).await;
        assert_eq!(runs[0].reason, RunReason::Event);
        assert!(!hub.routine(r.id).unwrap().enabled);
        let notice = system_messages(&hub, &bot)
            .into_iter()
            .find(|t| t.contains("Fin del build"))
            .expect("aviso");
        assert!(notice.contains("código de salida 3"), "{notice}");
        assert!(
            notice.contains("<<<DATOS") && notice.contains("compilando"),
            "{notice}"
        );
        let (entries, _) = hub.db(|s| s.bot_timeline(bot.id, None, 100)).unwrap();
        assert!(
            entries.iter().any(|e| matches!(&e.item,
                omabot_proto::TimelineItem::Message { origin: Some(o), .. }
                    if *o == TurnOrigin::Event)),
            "{entries:?}"
        );
        assert_eq!(hub.finished_job(job).unwrap().code, Some(3));

        // Con plazo: no termina, se para.
        let slow = Uuid::now_v7();
        let (_, arm) = hub
            .start_background_job(&bot, slow, "sleep 20", Duration::from_millis(300))
            .unwrap();
        drop(arm);
        let ev = loop {
            if let Some(ev) = hub
                .drain_routine_events()
                .into_iter()
                .find(|e| e.job == Some(slow))
            {
                break ev;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        assert!(ev.summary.contains("no terminó en su plazo"), "{ev:?}");
        assert!(hub.finished_job(slow).unwrap().timed_out);
        // El suelo de seguridad vale también aquí.
        assert!(
            hub.start_background_job(&bot, Uuid::now_v7(), "rm -rf /", Duration::from_secs(5))
                .is_err()
        );
    }
}
