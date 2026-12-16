//! Rutinas (#145, #146, #147): lo que un bot hace solo, por horario, por un suceso o como
//! espera de un solo uso con plazo.
//!
//! Una rutina es de un bot y lleva una instrucción. Cuando se dispara, el daemon deja en el
//! canal directo del bot un aviso de sistema con la instrucción y los datos del disparador
//! (marcados como no fiables) y le lanza un turno. La rutina no da permisos: el turno corre con
//! las capacidades que el bot ya tenga.
//!
//! Disparadores ([`RoutineTrigger`]):
//!
//! - `cron`: expresión de cinco campos (o `@daily`, `@hourly`…) con zona horaria IANA
//!   opcional (sin ella, la del sistema);
//! - `event`: un suceso interno o de la forja que cumpla un filtro ([`EventFilter`]);
//! - `once`: una vez, a una hora (`at_ms`) o, con `on`, cuando llegue el suceso antes de esa
//!   hora; si no llega, a esa hora se despierta al bot diciéndole que la espera ha vencido.
//!
//! Además, una precomprobación barata ([`Precheck`]) puede saltarse la ejecución si no hay
//! nada que hacer (o, con `on_change`, si su salida no ha cambiado, #349). Cada ejecución
//! recibe el informe de la anterior (#350) y puede correr en la sesión del motor del canal
//! del bot o en una nueva ([`RoutineSession`]); si no hay nada que contar, el bot responde
//! `NO_REPLY` y no se publica nada (#348). Una rutina puede tener fecha de fin (`until_ms`,
//! #352), un tope de ejecuciones (`max_runs`) y se pausa sola tras [`ROUTINE_PAUSE_STREAK`]
//! fallos seguidos (#351). Puede correr con otro motor o modelo y con solo una parte de las
//! herramientas del bot (#354: solo para estrechar), y su aprobación va ligada a la huella de
//! su definición (#355): un cambio propuesto por un bot vuelve a pedir aprobación con el diff
//! ([`routine_changes`]). Una espera puede despertar al bot cuando termine una orden larga
//! (`process_exited`, #353). Aquí solo están los tipos y la lógica pura (validar, emparejar
//! sucesos, comparar definiciones).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::botversions::BotProposalState;
use crate::{BotId, MessageId, TaskId, TaskState};

pub type RoutineId = Uuid;
pub type RoutineRunId = Uuid;
pub type RoutineProposalId = Uuid;
/// Id de una orden en segundo plano (#353).
pub type JobId = Uuid;

/// Nombre de una rutina: caracteres, como mucho.
pub const MAX_ROUTINE_NAME_CHARS: usize = 80;
/// Instrucción de una rutina: caracteres, como mucho.
pub const MAX_ROUTINE_INSTRUCTION_CHARS: usize = 4000;
/// Motivo de una propuesta de rutina: caracteres, como mucho.
pub const MAX_ROUTINE_REASON_CHARS: usize = 500;
/// Propuestas de rutina pendientes, como mucho, por bot proponente.
pub const MAX_PENDING_ROUTINE_PROPOSALS: usize = 10;
/// Ejecuciones que devuelve [`crate::Request::ListRoutineRuns`] sin `limit`, y máximo.
pub const DEFAULT_ROUTINE_RUNS: u32 = 50;
pub const MAX_ROUTINE_RUNS: u32 = 500;
/// Plazo máximo de una rutina `once`, desde que se crea: 30 días.
pub const MAX_ONCE_AHEAD_MS: i64 = 30 * 24 * 3600 * 1000;
/// Plazo por defecto y máximo de una precomprobación por orden, en segundos.
pub const DEFAULT_PRECHECK_TIMEOUT_S: u32 = 30;
pub const MAX_PRECHECK_TIMEOUT_S: u32 = 300;
/// Orden de una precomprobación: caracteres, como mucho.
pub const MAX_PRECHECK_COMMAND_CHARS: usize = 2000;
/// Informe de una ejecución que se guarda para la siguiente (#350): caracteres, como mucho.
pub const MAX_ROUTINE_REPORT_CHARS: usize = 3000;
/// Fallos seguidos a partir de los cuales la rutina sale en la bandeja «Te necesita» (#351).
pub const ROUTINE_FAILING_STREAK: u32 = 2;
/// Fallos seguidos que pausan (desactivan) la rutina, con un único aviso (#351).
pub const ROUTINE_PAUSE_STREAK: u32 = 5;
/// Rutinas, como mucho, por bot (contando las esperas) (#352).
pub const MAX_ROUTINES_PER_BOT: usize = 50;
/// Lo menos que puede haber entre dos ejecuciones de un `cron` (#352): cinco minutos.
pub const MIN_ROUTINE_INTERVAL_MS: i64 = 5 * 60 * 1000;
/// Ejecuciones con turno, como mucho, de una misma rutina en una hora (#352). Las que pasen
/// del tope quedan como `skipped_limit`, sin turno.
pub const MAX_ROUTINE_RUNS_PER_HOUR: u32 = 12;
/// Ejecuciones con turno, como mucho, de todas las rutinas juntas en una hora (#352).
pub const MAX_ALL_ROUTINE_RUNS_PER_HOUR: u32 = 120;
/// Tope de `max_runs` (#352).
pub const MAX_ROUTINE_MAX_RUNS: u32 = 10_000;
/// Entradas, como mucho, de la lista `tools` de una rutina (#354).
pub const MAX_ROUTINE_TOOLS: usize = 32;
/// Plazo por defecto y máximo de una orden en segundo plano (#353), en minutos.
pub const DEFAULT_BACKGROUND_MINUTES: u32 = 60;
pub const MAX_BACKGROUND_MINUTES: u32 = 12 * 60;
/// Órdenes en segundo plano a la vez, como mucho, por bot (#353).
pub const MAX_BACKGROUND_JOBS_PER_BOT: usize = 3;
/// Orden en segundo plano: caracteres, como mucho (#353).
pub const MAX_BACKGROUND_COMMAND_CHARS: usize = 2000;

/// Sucesos que pueden disparar una rutina.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineEventKind {
    /// Una tarea cambia de estado (filtros: `task_id`, `state`).
    TaskState,
    /// El PR de una tarea se fusiona (filtros: `repo`, `pr`, `task_id`).
    PrMerged,
    /// El PR de una tarea se cierra sin fusionar.
    PrClosed,
    /// CI en rojo: en la cabecera del PR de una tarea o en una rama vigilada (filtros: `repo`,
    /// `branch`; con `branch` sin comodín, el daemon vigila esa rama, también `main`).
    CiFailed,
    /// CI en verde (los mismos filtros).
    CiPassed,
    /// Una revisión nueva en el PR de una tarea (filtros: `repo`, `pr`, `task_id`).
    ReviewReceived,
    /// El daemon arranca.
    DaemonStarted,
    /// Termina una orden que el bot lanzó en segundo plano (`command_background`, #353)
    /// (filtro: `job`, obligatorio). Solo para esperas `once`.
    ProcessExited,
}

impl RoutineEventKind {
    pub const ALL: [RoutineEventKind; 8] = [
        RoutineEventKind::TaskState,
        RoutineEventKind::PrMerged,
        RoutineEventKind::PrClosed,
        RoutineEventKind::CiFailed,
        RoutineEventKind::CiPassed,
        RoutineEventKind::ReviewReceived,
        RoutineEventKind::DaemonStarted,
        RoutineEventKind::ProcessExited,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RoutineEventKind::TaskState => "task_state",
            RoutineEventKind::PrMerged => "pr_merged",
            RoutineEventKind::PrClosed => "pr_closed",
            RoutineEventKind::CiFailed => "ci_failed",
            RoutineEventKind::CiPassed => "ci_passed",
            RoutineEventKind::ReviewReceived => "review_received",
            RoutineEventKind::DaemonStarted => "daemon_started",
            RoutineEventKind::ProcessExited => "process_exited",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s.trim())
    }

    /// Descripción corta en castellano.
    pub fn label(self) -> &'static str {
        match self {
            RoutineEventKind::TaskState => "cambio de estado de una tarea",
            RoutineEventKind::PrMerged => "PR fusionado",
            RoutineEventKind::PrClosed => "PR cerrado sin fusionar",
            RoutineEventKind::CiFailed => "CI en rojo",
            RoutineEventKind::CiPassed => "CI en verde",
            RoutineEventKind::ReviewReceived => "revisión recibida",
            RoutineEventKind::DaemonStarted => "arranque del daemon",
            RoutineEventKind::ProcessExited => "fin de una orden en segundo plano",
        }
    }

    fn is_ci(self) -> bool {
        matches!(
            self,
            RoutineEventKind::CiFailed | RoutineEventKind::CiPassed
        )
    }
}

/// Qué suceso dispara una rutina. Los campos que falten no filtran.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFilter {
    pub kind: RoutineEventKind,
    /// Repositorio `dueño/nombre` (sin distinguir mayúsculas).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Rama exacta o prefijo terminado en `*` (`bot/*`). Solo para la CI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    /// Estado nuevo de la tarea (solo `task_state`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<TaskState>,
    /// Orden en segundo plano (solo `process_exited`, #353).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobId>,
}

impl EventFilter {
    pub fn new(kind: RoutineEventKind) -> Self {
        Self {
            kind,
            repo: None,
            branch: None,
            task_id: None,
            pr: None,
            state: None,
            job: None,
        }
    }

    /// Comprueba que los filtros tienen sentido para el tipo de suceso.
    pub fn validate(&self) -> Result<(), String> {
        let kind = self.kind;
        if let Some(repo) = &self.repo {
            let mut parts = repo.trim().split('/');
            let ok = matches!((parts.next(), parts.next(), parts.next()),
                (Some(a), Some(b), None) if !a.is_empty() && !b.is_empty());
            if !ok {
                return Err(format!("repositorio inválido «{repo}»: usa dueño/nombre"));
            }
        }
        if let Some(branch) = &self.branch {
            if !kind.is_ci() {
                return Err(format!(
                    "el filtro de rama solo vale para la CI, no para {}",
                    kind.as_str()
                ));
            }
            let b = branch.trim();
            let star = b.find('*');
            if b.is_empty()
                || b.chars().any(|c| c.is_whitespace() || c.is_control())
                || star.is_some_and(|i| i != b.len() - 1)
            {
                return Err(format!(
                    "rama inválida «{branch}»: nombre exacto o prefijo terminado en *"
                ));
            }
        }
        if self.state.is_some() && kind != RoutineEventKind::TaskState {
            return Err("el filtro de estado solo vale para task_state".into());
        }
        if kind == RoutineEventKind::DaemonStarted
            && (self.repo.is_some() || self.task_id.is_some() || self.pr.is_some())
        {
            return Err("daemon_started no admite filtros".into());
        }
        if kind == RoutineEventKind::TaskState && (self.repo.is_some() || self.pr.is_some()) {
            return Err("task_state solo filtra por task_id y state".into());
        }
        if kind.is_ci() && (self.pr.is_some() || self.task_id.is_some()) {
            return Err("la CI se filtra por repo y branch".into());
        }
        if (kind == RoutineEventKind::ProcessExited) != self.job.is_some() {
            return Err("process_exited se filtra solo por job, y job solo vale para él".into());
        }
        if kind == RoutineEventKind::ProcessExited
            && (self.repo.is_some() || self.task_id.is_some() || self.pr.is_some())
        {
            return Err("process_exited solo admite el filtro job".into());
        }
        Ok(())
    }

    /// ¿Cumple el suceso este filtro?
    pub fn matches(&self, ev: &RoutineEvent) -> bool {
        if self.kind != ev.kind {
            return false;
        }
        if let Some(repo) = &self.repo
            && !ev
                .repo
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(repo.trim()))
        {
            return false;
        }
        if let Some(branch) = &self.branch
            && !ev
                .branch
                .as_deref()
                .is_some_and(|b| branch_matches(branch.trim(), b))
        {
            return false;
        }
        if self.task_id.is_some() && self.task_id != ev.task_id {
            return false;
        }
        if self.pr.is_some() && self.pr != ev.pr {
            return false;
        }
        if self.state.is_some() && self.state != ev.state {
            return false;
        }
        if self.job.is_some() && self.job != ev.job {
            return false;
        }
        true
    }

    /// Rama exacta que el daemon tiene que vigilar en la forja para este filtro (CI con
    /// `branch` sin comodín), con su repositorio si lo dice.
    pub fn watched_branch(&self) -> Option<(Option<&str>, &str)> {
        let branch = self.branch.as_deref()?.trim();
        (self.kind.is_ci() && !branch.ends_with('*')).then_some((self.repo.as_deref(), branch))
    }

    /// Descripción corta («CI en rojo en equipo/proyecto@main»).
    pub fn describe(&self) -> String {
        let mut out = self.kind.label().to_owned();
        let mut bits = Vec::new();
        if let Some(r) = &self.repo {
            bits.push(match &self.branch {
                Some(b) => format!("{r}@{b}"),
                None => r.clone(),
            });
        } else if let Some(b) = &self.branch {
            bits.push(format!("rama {b}"));
        }
        if let Some(n) = self.pr {
            bits.push(format!("PR #{n}"));
        }
        if let Some(t) = self.task_id {
            bits.push(format!("tarea {t}"));
        }
        if let Some(s) = self.state {
            bits.push(format!("a {}", s.as_str()));
        }
        if let Some(j) = self.job {
            bits.push(format!("orden {j}"));
        }
        if !bits.is_empty() {
            out.push_str(" (");
            out.push_str(&bits.join(", "));
            out.push(')');
        }
        out
    }
}

fn branch_matches(pattern: &str, branch: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => branch.starts_with(prefix),
        None => pattern == branch,
    }
}

/// Un suceso que puede disparar rutinas. Lo construye el daemon; no viaja por el socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutineEvent {
    pub kind: RoutineEventKind,
    /// Clave única del suceso para no dispararlo dos veces aunque se vea en varias pasadas
    /// o tras reiniciar (p. ej. `ci_failed:equipo/proyecto@main:<huella>`). Sin clave, el
    /// suceso es único por construcción (un cambio de estado concreto).
    pub key: Option<String>,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub task_id: Option<TaskId>,
    pub pr: Option<u64>,
    pub state: Option<TaskState>,
    /// Orden en segundo plano que ha terminado (`process_exited`, #353).
    pub job: Option<JobId>,
    /// Resumen escrito por el daemon (fiable): qué ha pasado y dónde.
    pub summary: String,
    /// Detalle que viene de fuera (títulos, textos de revisiones, nombres de checks): dato no
    /// fiable, que el aviso cerca como tal.
    pub data: String,
}

impl RoutineEvent {
    pub fn new(kind: RoutineEventKind, summary: impl Into<String>) -> Self {
        Self {
            kind,
            key: None,
            repo: None,
            branch: None,
            task_id: None,
            pr: None,
            state: None,
            job: None,
            summary: summary.into(),
            data: String::new(),
        }
    }
}

/// Cuándo se dispara una rutina.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoutineTrigger {
    /// Por horario: cinco campos (`min hora día mes día-semana`) o `@hourly`, `@daily`,
    /// `@weekly`, `@monthly`, `@yearly`. `tz`: zona IANA (`Europe/Madrid`); sin ella, la del
    /// sistema.
    Cron {
        expr: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
    /// Cada vez que llega un suceso que cumpla el filtro.
    Event { on: EventFilter },
    /// Una sola vez: a la hora `at_ms` o, con `on`, al llegar ese suceso antes de `at_ms`
    /// (si no llega, a `at_ms` se despierta al bot diciendo que la espera ha vencido).
    Once {
        at_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<EventFilter>,
    },
}

impl RoutineTrigger {
    pub fn kind_str(&self) -> &'static str {
        match self {
            RoutineTrigger::Cron { .. } => "cron",
            RoutineTrigger::Event { .. } => "event",
            RoutineTrigger::Once { .. } => "once",
        }
    }

    /// Filtro de sucesos, si lo tiene (`event`, u `once` con `on`).
    pub fn filter(&self) -> Option<&EventFilter> {
        match self {
            RoutineTrigger::Event { on } => Some(on),
            RoutineTrigger::Once { on, .. } => on.as_ref(),
            RoutineTrigger::Cron { .. } => None,
        }
    }

    /// Descripción corta en castellano.
    pub fn describe(&self) -> String {
        match self {
            RoutineTrigger::Cron { expr, tz } => match tz {
                Some(tz) => format!("cron «{expr}» ({tz})"),
                None => format!("cron «{expr}» (hora local)"),
            },
            RoutineTrigger::Event { on } => format!("al llegar: {}", on.describe()),
            RoutineTrigger::Once { at_ms, on: None } => format!("una vez, a las {at_ms} ms"),
            RoutineTrigger::Once {
                at_ms,
                on: Some(on),
            } => {
                format!(
                    "una vez, al llegar {} o, si no, a las {at_ms} ms",
                    on.describe()
                )
            }
        }
    }
}

/// Comprobación barata antes de lanzar el turno: si da falso, la ejecución se salta
/// (`skipped_precheck`) y no se gastan tokens. «Ejecutar ahora» no la mira.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Precheck {
    /// Solo si hay issues abiertas (con todas estas etiquetas) en el repositorio (o en el
    /// repositorio por defecto de la forja del bot).
    OpenIssues {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels: Vec<String>,
    },
    /// Solo si la orden (una línea de bash) sale con 0. Corre en el directorio del bot con un
    /// entorno mínimo. Solo la puede poner la persona (directamente o aceptando una
    /// propuesta): un bot no ejecuta órdenes por esta vía sin aprobación.
    ///
    /// Con `on_change` (#349), además, solo si su salida ha cambiado desde la última
    /// ejecución que terminó bien (la primera vez, siempre): si es igual, la ejecución queda
    /// `skipped_unchanged` sin turno; si cambia, el bot recibe la salida nueva y el diff con
    /// la anterior como datos.
    Command {
        cmd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_s: Option<u32>,
        #[serde(default, skip_serializing_if = "is_false")]
        on_change: bool,
    },
}

impl Precheck {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Precheck::OpenIssues { repo, labels } => {
                if let Some(repo) = repo {
                    EventFilter {
                        repo: Some(repo.clone()),
                        ..EventFilter::new(RoutineEventKind::PrMerged)
                    }
                    .validate()?;
                }
                if labels.iter().any(|l| l.trim().is_empty()) {
                    return Err("etiqueta vacía en la precomprobación".into());
                }
                Ok(())
            }
            Precheck::Command { cmd, timeout_s, .. } => {
                if cmd.trim().is_empty() {
                    return Err("la precomprobación necesita una orden".into());
                }
                if cmd.chars().count() > MAX_PRECHECK_COMMAND_CHARS {
                    return Err(format!(
                        "la orden de la precomprobación pasa de {MAX_PRECHECK_COMMAND_CHARS} caracteres"
                    ));
                }
                if cmd.contains('\0') {
                    return Err("la orden de la precomprobación tiene un carácter nulo".into());
                }
                if timeout_s.is_some_and(|t| t == 0 || t > MAX_PRECHECK_TIMEOUT_S) {
                    return Err(format!(
                        "plazo de la precomprobación entre 1 y {MAX_PRECHECK_TIMEOUT_S} s"
                    ));
                }
                Ok(())
            }
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Precheck::OpenIssues { repo, labels } => {
                let mut s = "si hay issues abiertas".to_owned();
                if !labels.is_empty() {
                    s.push_str(&format!(" con {}", labels.join(", ")));
                }
                if let Some(r) = repo {
                    s.push_str(&format!(" en {r}"));
                }
                s
            }
            Precheck::Command {
                cmd,
                on_change: false,
                ..
            } => format!("si «{cmd}» sale con 0"),
            Precheck::Command {
                cmd,
                on_change: true,
                ..
            } => format!("si «{cmd}» sale con 0 y su salida ha cambiado"),
        }
    }

    /// ¿Solo despierta al bot si cambia la salida de la orden? (#349)
    pub fn on_change(&self) -> bool {
        matches!(
            self,
            Precheck::Command {
                on_change: true,
                ..
            }
        )
    }
}

/// En qué sesión del motor corre el turno de la rutina (#350).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineSession {
    /// En la del canal directo del bot, como un mensaje más (lo de siempre).
    #[default]
    Continue,
    /// En una sesión nueva que no se guarda: la ejecución no entra en la conversación del
    /// bot con la persona. El informe anterior le llega igual en el aviso.
    Fresh,
}

impl RoutineSession {
    pub fn as_str(self) -> &'static str {
        match self {
            RoutineSession::Continue => "continue",
            RoutineSession::Fresh => "fresh",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "continue" => Some(RoutineSession::Continue),
            "fresh" => Some(RoutineSession::Fresh),
            _ => None,
        }
    }

    fn is_default(&self) -> bool {
        *self == RoutineSession::Continue
    }
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Lo que se da al crear o cambiar una rutina.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineSpec {
    pub bot_id: BotId,
    pub name: String,
    /// Qué tiene que hacer el bot cuando se dispare.
    pub instruction: String,
    pub trigger: RoutineTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<Precheck>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Si el daemon estaba parado (o el equipo suspendido) a la hora de un `cron`, ¿se
    /// ejecuta una vez al volver? (como mucho una, por muchas que se hayan perdido).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub catch_up: bool,
    /// Sesión del motor del turno (#350): la del canal (por defecto) o una nueva.
    #[serde(default, skip_serializing_if = "RoutineSession::is_default")]
    pub session: RoutineSession,
    /// Fecha de fin (#352): a partir de esta hora la rutina se desactiva sola y no se
    /// dispara más. No vale para las esperas `once` (ya tienen su hora).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
    /// Ejecuciones con turno, como mucho (#352): al llegar a ellas la rutina se desactiva sola.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
    /// Motor propio de la rutina (#354): el del bot o uno de sus motores de respaldo. Sin él,
    /// el del bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Modelo propio de la rutina (#354). Sin él, el del bot (o el que elija el motor propio).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Herramientas de la rutina (#354): capacidades del bot (`memory`, `coordination`…) o
    /// herramientas sueltas que esas capacidades ya dan (`routine_wait`). Solo estrechan: el
    /// turno usa la intersección con lo que el bot tenga en ese momento. Sin lista, las del bot;
    /// con la lista vacía, ninguna.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

/// Un nombre de motor o de modelo: una palabra corta, sin espacios ni controles.
fn valid_word(s: &str) -> bool {
    !s.is_empty() && s.len() <= 120 && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl RoutineSpec {
    /// Validación que no necesita el daemon (la expresión cron y la zona las mira él).
    pub fn validate_basic(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("la rutina necesita nombre".into());
        }
        if name.chars().count() > MAX_ROUTINE_NAME_CHARS || name.contains('\n') {
            return Err(format!(
                "el nombre de la rutina es de una línea y {MAX_ROUTINE_NAME_CHARS} caracteres como mucho"
            ));
        }
        let instruction = self.instruction.trim();
        if instruction.is_empty() {
            return Err("la rutina necesita una instrucción".into());
        }
        if instruction.chars().count() > MAX_ROUTINE_INSTRUCTION_CHARS {
            return Err(format!(
                "la instrucción pasa de {MAX_ROUTINE_INSTRUCTION_CHARS} caracteres"
            ));
        }
        if let Some(f) = self.trigger.filter() {
            f.validate()?;
        }
        if let RoutineTrigger::Once { at_ms, .. } = self.trigger
            && at_ms <= 0
        {
            return Err("la espera necesita una hora (at_ms)".into());
        }
        if let Some(p) = &self.precheck {
            p.validate()?;
        }
        if let Some(until) = self.until_ms {
            if until <= 0 {
                return Err("fecha de fin inválida".into());
            }
            if matches!(self.trigger, RoutineTrigger::Once { .. }) {
                return Err(
                    "una espera de un solo uso no lleva fecha de fin: ya tiene su hora".into(),
                );
            }
        }
        if let RoutineTrigger::Event { on } = &self.trigger
            && on.kind == RoutineEventKind::ProcessExited
        {
            return Err("process_exited solo vale para una espera de un solo uso".into());
        }
        if let Some(n) = self.max_runs {
            if n == 0 || n > MAX_ROUTINE_MAX_RUNS {
                return Err(format!(
                    "max_runs tiene que estar entre 1 y {MAX_ROUTINE_MAX_RUNS}"
                ));
            }
            if matches!(self.trigger, RoutineTrigger::Once { .. }) {
                return Err("una espera de un solo uso ya se ejecuta una sola vez".into());
            }
        }
        if let Some(e) = &self.engine
            && !valid_word(e.trim())
        {
            return Err(format!("motor inválido «{e}»"));
        }
        if let Some(m) = &self.model
            && !valid_word(m.trim())
        {
            return Err(format!("modelo inválido «{m}»"));
        }
        if let Some(tools) = &self.tools {
            if tools.len() > MAX_ROUTINE_TOOLS {
                return Err(format!(
                    "una rutina lleva {MAX_ROUTINE_TOOLS} herramientas como mucho"
                ));
            }
            for (i, t) in tools.iter().enumerate() {
                if !valid_word(t.trim()) {
                    return Err(format!("herramienta inválida «{t}»"));
                }
                if tools[..i].iter().any(|o| o.trim() == t.trim()) {
                    return Err(format!("herramienta repetida «{t}»"));
                }
            }
        }
        Ok(())
    }

    /// Lo que se aprueba de una rutina (#355), en JSON canónico: qué bot, qué hace, cuándo,
    /// con qué precomprobación, sesión, fin, tope, motor, modelo y herramientas. El nombre,
    /// `enabled` y `catch_up` no cuentan. El daemon guarda su huella al aprobarla.
    pub fn approval_material(&self) -> String {
        serde_json::json!({
            "bot_id": self.bot_id,
            "instruction": self.instruction.trim(),
            "trigger": self.trigger,
            "precheck": self.precheck,
            "session": self.session,
            "until_ms": self.until_ms,
            "max_runs": self.max_runs,
            "engine": self.engine,
            "model": self.model,
            "tools": self.tools,
        })
        .to_string()
    }
}

/// Un campo que cambia en una propuesta de cambio de rutina (#355).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineChange {
    /// Nombre del campo (`instruction`, `trigger`…).
    pub field: String,
    /// Etiqueta en castellano.
    pub label: String,
    /// Valor de ahora, legible (vacío: sin valor).
    pub before: String,
    /// Valor propuesto, legible.
    pub after: String,
}

/// Qué cambia de `old` a `new`, campo a campo, en forma legible (#355).
pub fn routine_changes(old: &RoutineSpec, new: &RoutineSpec) -> Vec<RoutineChange> {
    fn opt<T: ToString>(v: &Option<T>) -> String {
        v.as_ref().map(ToString::to_string).unwrap_or_default()
    }
    let tools = |t: &Option<Vec<String>>| match t {
        None => "las del bot".to_owned(),
        Some(t) if t.is_empty() => "ninguna".to_owned(),
        Some(t) => t.join(", "),
    };
    let rows: [(&str, &str, String, String); 13] = [
        (
            "bot_id",
            "bot",
            old.bot_id.to_string(),
            new.bot_id.to_string(),
        ),
        ("name", "nombre", old.name.clone(), new.name.clone()),
        (
            "instruction",
            "instrucción",
            old.instruction.trim().to_owned(),
            new.instruction.trim().to_owned(),
        ),
        (
            "trigger",
            "cuándo",
            old.trigger.describe(),
            new.trigger.describe(),
        ),
        (
            "precheck",
            "precomprobación",
            old.precheck
                .as_ref()
                .map(Precheck::describe)
                .unwrap_or_default(),
            new.precheck
                .as_ref()
                .map(Precheck::describe)
                .unwrap_or_default(),
        ),
        (
            "enabled",
            "activa",
            yes_no(old.enabled),
            yes_no(new.enabled),
        ),
        (
            "catch_up",
            "recuperar las perdidas",
            yes_no(old.catch_up),
            yes_no(new.catch_up),
        ),
        (
            "session",
            "sesión",
            old.session.as_str().to_owned(),
            new.session.as_str().to_owned(),
        ),
        (
            "until_ms",
            "fecha de fin (ms)",
            opt(&old.until_ms),
            opt(&new.until_ms),
        ),
        (
            "max_runs",
            "ejecuciones como mucho",
            opt(&old.max_runs),
            opt(&new.max_runs),
        ),
        ("engine", "motor", opt(&old.engine), opt(&new.engine)),
        ("model", "modelo", opt(&old.model), opt(&new.model)),
        (
            "tools",
            "herramientas",
            tools(&old.tools),
            tools(&new.tools),
        ),
    ];
    rows.into_iter()
        .filter(|(_, _, a, b)| a != b)
        .map(|(field, label, before, after)| RoutineChange {
            field: field.into(),
            label: label.into(),
            before,
            after,
        })
        .collect()
}

fn yes_no(b: bool) -> String {
    if b { "sí" } else { "no" }.to_owned()
}

/// Una rutina guardada.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routine {
    pub id: RoutineId,
    pub bot_id: BotId,
    pub name: String,
    pub instruction: String,
    pub trigger: RoutineTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<Precheck>,
    pub enabled: bool,
    pub catch_up: bool,
    /// Bot que la propuso o la creó (una espera `once` propia); sin él, la persona.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<BotId>,
    /// Propuesta aceptada de la que sale, si sale de una.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<RoutineProposalId>,
    /// Próxima hora a la que se dispara (`cron` y `once`; también el plazo de una espera).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<RoutineRunStatus>,
    pub created_at_ms: i64,
    /// Último cambio de la definición o de `enabled`. Avanza siempre con cada uno y las
    /// ejecuciones no lo tocan: sirve de versión (`expected_updated_at_ms`, #647).
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "RoutineSession::is_default")]
    pub session: RoutineSession,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
    /// Ejecuciones seguidas que han acabado en `failed` (#351). Una que acaba bien (`ok` o
    /// `silent`) la pone a cero, y también activarla o cambiarla a mano.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fail_streak: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// Huella de la definición aprobada (#355): la persona al crearla o cambiarla, o al
    /// aceptar la propuesta de un bot. Si la definición deja de coincidir, la rutina no se
    /// ejecuta hasta que se vuelva a aprobar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_hash: Option<String>,
}

impl Routine {
    pub fn spec(&self) -> RoutineSpec {
        RoutineSpec {
            bot_id: self.bot_id,
            name: self.name.clone(),
            instruction: self.instruction.clone(),
            trigger: self.trigger.clone(),
            precheck: self.precheck.clone(),
            enabled: self.enabled,
            catch_up: self.catch_up,
            session: self.session,
            until_ms: self.until_ms,
            max_runs: self.max_runs,
            engine: self.engine.clone(),
            model: self.model.clone(),
            tools: self.tools.clone(),
        }
    }

    /// ¿Se ha pausado sola por fallos seguidos? (#351)
    pub fn paused_by_failures(&self) -> bool {
        !self.enabled && self.fail_streak >= ROUTINE_PAUSE_STREAK
    }
}

/// Por qué se ha disparado una ejecución.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunReason {
    /// A su hora (`cron`, u `once` sin suceso).
    Schedule,
    /// Una ejecución perdida mientras el daemon estaba parado o el equipo suspendido.
    CatchUp,
    /// Ha llegado el suceso.
    Event,
    /// Ha vencido el plazo de una espera `once` sin que llegue el suceso.
    Deadline,
    /// «Ejecutar ahora» (sin precomprobación).
    Manual,
}

impl RunReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RunReason::Schedule => "schedule",
            RunReason::CatchUp => "catch_up",
            RunReason::Event => "event",
            RunReason::Deadline => "deadline",
            RunReason::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "schedule" => RunReason::Schedule,
            "catch_up" => RunReason::CatchUp,
            "event" => RunReason::Event,
            "deadline" => RunReason::Deadline,
            "manual" => RunReason::Manual,
            _ => return None,
        })
    }
}

/// Cómo ha ido (o va) una ejecución.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineRunStatus {
    /// En marcha: precomprobación o turno del bot.
    Running,
    /// El turno del bot terminó bien y su respuesta se publicó en el canal («ejecutada y
    /// entregada»).
    Ok,
    /// El turno terminó bien sin nada que contar: respondió `NO_REPLY` (o nada) y no se
    /// publicó nada («sin novedades», #348).
    Silent,
    /// El turno falló, o no se pudo lanzar.
    Failed,
    /// El turno se canceló.
    Cancelled,
    /// La precomprobación dio falso (o no se pudo hacer): no hubo turno.
    SkippedPrecheck,
    /// La precomprobación `on_change` dio la misma salida que la última vez: no hubo turno
    /// (#349).
    SkippedUnchanged,
    /// La ejecución anterior de la misma rutina seguía en marcha: no hubo turno.
    SkippedOverlap,
    /// Se perdió su hora (daemon parado o equipo suspendido) y la rutina no recupera las
    /// perdidas (`catch_up: false`).
    SkippedMissed,
    /// El daemon se paró con la ejecución en marcha.
    Interrupted,
    /// Pasaba de los topes de ejecuciones por hora (#352): no hubo turno.
    SkippedLimit,
    /// Su definición ya no es la aprobada (#355): no hubo turno y la rutina se desactiva
    /// hasta que la persona la vuelva a aprobar.
    SkippedUnapproved,
}

impl RoutineRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RoutineRunStatus::Running => "running",
            RoutineRunStatus::Ok => "ok",
            RoutineRunStatus::Silent => "silent",
            RoutineRunStatus::Failed => "failed",
            RoutineRunStatus::Cancelled => "cancelled",
            RoutineRunStatus::SkippedPrecheck => "skipped_precheck",
            RoutineRunStatus::SkippedUnchanged => "skipped_unchanged",
            RoutineRunStatus::SkippedOverlap => "skipped_overlap",
            RoutineRunStatus::SkippedMissed => "skipped_missed",
            RoutineRunStatus::Interrupted => "interrupted",
            RoutineRunStatus::SkippedLimit => "skipped_limit",
            RoutineRunStatus::SkippedUnapproved => "skipped_unapproved",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => RoutineRunStatus::Running,
            "ok" => RoutineRunStatus::Ok,
            "silent" => RoutineRunStatus::Silent,
            "failed" => RoutineRunStatus::Failed,
            "cancelled" => RoutineRunStatus::Cancelled,
            "skipped_precheck" => RoutineRunStatus::SkippedPrecheck,
            "skipped_unchanged" => RoutineRunStatus::SkippedUnchanged,
            "skipped_overlap" => RoutineRunStatus::SkippedOverlap,
            "skipped_missed" => RoutineRunStatus::SkippedMissed,
            "interrupted" => RoutineRunStatus::Interrupted,
            "skipped_limit" => RoutineRunStatus::SkippedLimit,
            "skipped_unapproved" => RoutineRunStatus::SkippedUnapproved,
            _ => return None,
        })
    }

    pub fn is_finished(self) -> bool {
        self != RoutineRunStatus::Running
    }

    /// ¿Terminó bien el turno? (`ok` o `silent`)
    pub fn succeeded(self) -> bool {
        matches!(self, RoutineRunStatus::Ok | RoutineRunStatus::Silent)
    }

    /// Descripción corta en castellano.
    pub fn label(self) -> &'static str {
        match self {
            RoutineRunStatus::Running => "en marcha",
            RoutineRunStatus::Ok => "hecha",
            RoutineRunStatus::Silent => "sin novedades",
            RoutineRunStatus::Failed => "fallida",
            RoutineRunStatus::Cancelled => "cancelada",
            RoutineRunStatus::SkippedPrecheck => "saltada (precomprobación)",
            RoutineRunStatus::SkippedUnchanged => "saltada (sin cambios)",
            RoutineRunStatus::SkippedOverlap => "saltada (otra en marcha)",
            RoutineRunStatus::SkippedMissed => "perdida",
            RoutineRunStatus::Interrupted => "interrumpida",
            RoutineRunStatus::SkippedLimit => "saltada (topes por hora)",
            RoutineRunStatus::SkippedUnapproved => "saltada (sin aprobar)",
        }
    }
}

/// Una ejecución de una rutina (historial).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRun {
    pub id: RoutineRunId,
    pub routine_id: RoutineId,
    pub bot_id: BotId,
    pub reason: RunReason,
    pub status: RoutineRunStatus,
    /// Clave del suceso que la disparó, si la tiene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_key: Option<String>,
    /// Turno del bot (id de su respuesta), si se lanzó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<MessageId>,
    /// Detalle: por qué se saltó o falló.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    /// Lo que respondió el bot (redactado y recortado a [`MAX_ROUTINE_REPORT_CHARS`]) si
    /// terminó `ok`: la siguiente ejecución lo recibe como su informe anterior (#350).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// Motor y modelo con los que corrió el turno (#354), si se lanzó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Rutina que propone un bot (`routine_propose`): no existe hasta que la persona la acepta.
/// Con `replaces`, es un cambio de una rutina que ya existe (#355): `base` es su definición
/// cuando se propuso y `changes`, lo que cambia; al aceptarla se sustituye la definición (si
/// no ha cambiado entre medias) y se aprueba la nueva.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineProposal {
    pub id: RoutineProposalId,
    pub proposed_by: BotId,
    pub reason: String,
    pub spec: RoutineSpec,
    pub state: BotProposalState,
    /// Rutina creada al aceptarla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<RoutineId>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<RoutineId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<Box<RoutineSpec>>,
    /// Lo que cambia respecto a `base` (calculado; solo informa).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<RoutineChange>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ci(kind: RoutineEventKind, repo: &str, branch: &str) -> RoutineEvent {
        RoutineEvent {
            repo: Some(repo.into()),
            branch: Some(branch.into()),
            ..RoutineEvent::new(kind, "x")
        }
    }

    #[test]
    fn filters_match_kind_repo_branch_task_and_state() {
        let main_red = EventFilter {
            repo: Some("Equipo/Proyecto".into()),
            branch: Some("main".into()),
            ..EventFilter::new(RoutineEventKind::CiFailed)
        };
        assert!(main_red.validate().is_ok());
        assert!(main_red.matches(&ci(RoutineEventKind::CiFailed, "equipo/proyecto", "main")));
        assert!(!main_red.matches(&ci(RoutineEventKind::CiPassed, "equipo/proyecto", "main")));
        assert!(!main_red.matches(&ci(RoutineEventKind::CiFailed, "equipo/proyecto", "mainx")));
        assert!(!main_red.matches(&ci(RoutineEventKind::CiFailed, "otro/proyecto", "main")));
        assert_eq!(
            main_red.watched_branch(),
            Some((Some("Equipo/Proyecto"), "main"))
        );

        let bots = EventFilter {
            branch: Some("bot/*".into()),
            ..EventFilter::new(RoutineEventKind::CiFailed)
        };
        assert!(bots.matches(&ci(RoutineEventKind::CiFailed, "a/b", "bot/12-x")));
        assert!(!bots.matches(&ci(RoutineEventKind::CiFailed, "a/b", "main")));
        assert_eq!(bots.watched_branch(), None);

        let task = Uuid::now_v7();
        let merged = EventFilter {
            task_id: Some(task),
            state: Some(TaskState::Merged),
            ..EventFilter::new(RoutineEventKind::TaskState)
        };
        let ev = |state| RoutineEvent {
            task_id: Some(task),
            state: Some(state),
            ..RoutineEvent::new(RoutineEventKind::TaskState, "x")
        };
        assert!(merged.matches(&ev(TaskState::Merged)));
        assert!(!merged.matches(&ev(TaskState::Failed)));
        // Sin filtros, cualquier suceso de ese tipo.
        assert!(EventFilter::new(RoutineEventKind::TaskState).matches(&ev(TaskState::Failed)));
    }

    #[test]
    fn filters_reject_nonsense() {
        let bad = |f: EventFilter| assert!(f.validate().is_err(), "{f:?}");
        bad(EventFilter {
            branch: Some("main".into()),
            ..EventFilter::new(RoutineEventKind::PrMerged)
        });
        bad(EventFilter {
            branch: Some("bo*t".into()),
            ..EventFilter::new(RoutineEventKind::CiFailed)
        });
        bad(EventFilter {
            repo: Some("sin-barra".into()),
            ..EventFilter::new(RoutineEventKind::CiFailed)
        });
        bad(EventFilter {
            state: Some(TaskState::Merged),
            ..EventFilter::new(RoutineEventKind::PrMerged)
        });
        bad(EventFilter {
            pr: Some(3),
            ..EventFilter::new(RoutineEventKind::DaemonStarted)
        });
    }

    #[test]
    fn spec_json_is_compact_and_round_trips() {
        let spec = RoutineSpec {
            bot_id: Uuid::nil(),
            name: "Triaje".into(),
            instruction: "Mira las issues nuevas.".into(),
            trigger: RoutineTrigger::Cron {
                expr: "0 9 * * 1-5".into(),
                tz: Some("Europe/Madrid".into()),
            },
            precheck: Some(Precheck::OpenIssues {
                repo: None,
                labels: vec!["triaje".into()],
            }),
            enabled: true,
            catch_up: true,
            session: RoutineSession::Continue,
            until_ms: None,
            max_runs: None,
            engine: None,
            model: None,
            tools: None,
        };
        let json = serde_json::to_string(&spec).unwrap();
        assert!(
            json.contains(r#""trigger":{"kind":"cron","expr":"0 9 * * 1-5","tz":"Europe/Madrid"}"#),
            "{json}"
        );
        assert!(!json.contains("enabled"), "{json}");
        assert!(
            !json.contains("session") && !json.contains("until_ms"),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<RoutineSpec>(&json).unwrap(), spec);
        assert!(spec.validate_basic().is_ok());

        let wait: RoutineTrigger = serde_json::from_str(
            r#"{"kind":"once","at_ms":5,"on":{"kind":"ci_failed","branch":"main"}}"#,
        )
        .unwrap();
        assert_eq!(
            wait.filter().unwrap().watched_branch(),
            Some((None, "main"))
        );
        let mut no_name = spec.clone();
        no_name.name = " ".into();
        assert!(no_name.validate_basic().is_err());
        let mut cmd = spec.clone();
        cmd.precheck = Some(Precheck::Command {
            cmd: "test -f x".into(),
            timeout_s: Some(0),
            on_change: false,
        });
        assert!(cmd.validate_basic().is_err());

        // #349, #350, #352: los campos nuevos viajan solo si no son los de siempre.
        let mut smart = spec.clone();
        smart.session = RoutineSession::Fresh;
        smart.until_ms = Some(1_000);
        smart.precheck = Some(Precheck::Command {
            cmd: "cat estado".into(),
            timeout_s: None,
            on_change: true,
        });
        let json = serde_json::to_string(&smart).unwrap();
        assert!(json.contains(r#""session":"fresh""#), "{json}");
        assert!(json.contains(r#""until_ms":1000"#), "{json}");
        assert!(json.contains(r#""on_change":true"#), "{json}");
        assert_eq!(serde_json::from_str::<RoutineSpec>(&json).unwrap(), smart);
        assert!(smart.validate_basic().is_ok());
        assert!(smart.precheck.as_ref().unwrap().on_change());
        let old: Precheck = serde_json::from_str(r#"{"kind":"command","cmd":"true"}"#).unwrap();
        assert!(!old.on_change());
        let mut once_until = smart;
        once_until.trigger = RoutineTrigger::Once { at_ms: 5, on: None };
        assert!(once_until.validate_basic().is_err());
    }

    #[test]
    fn names_parse_back() {
        for k in RoutineEventKind::ALL {
            assert_eq!(RoutineEventKind::parse(k.as_str()), Some(k));
        }
        for s in [
            RoutineRunStatus::Running,
            RoutineRunStatus::Ok,
            RoutineRunStatus::Silent,
            RoutineRunStatus::Failed,
            RoutineRunStatus::Cancelled,
            RoutineRunStatus::SkippedPrecheck,
            RoutineRunStatus::SkippedUnchanged,
            RoutineRunStatus::SkippedOverlap,
            RoutineRunStatus::SkippedMissed,
            RoutineRunStatus::Interrupted,
            RoutineRunStatus::SkippedLimit,
            RoutineRunStatus::SkippedUnapproved,
        ] {
            assert_eq!(RoutineRunStatus::parse(s.as_str()), Some(s));
        }
        for r in [
            RunReason::Schedule,
            RunReason::CatchUp,
            RunReason::Event,
            RunReason::Deadline,
            RunReason::Manual,
        ] {
            assert_eq!(RunReason::parse(r.as_str()), Some(r));
        }
    }
}
