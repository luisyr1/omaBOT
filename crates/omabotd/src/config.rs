//! Configuración del daemon (de momento, solo variables de entorno).

use std::path::PathBuf;
use std::time::Duration;

use omabot_engines::{
    AcpConfig, ClaudeCodeConfig, ENGINE_ACP, ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_CODEX_APP,
    ENGINE_FAKE, ENGINE_GROK, ENGINE_HERMES, ENGINE_OLLAMA, ENGINE_OPENAI_COMPAT, ENGINE_OPENCODE,
};

/// Motores que el daemon sabe construir (los de `omabot_engines::build_engine`).
pub const KNOWN_ENGINES: [&str; 14] = [
    ENGINE_FAKE,
    ENGINE_CLAUDE,
    ENGINE_CODEX,
    ENGINE_CODEX_APP,
    ENGINE_GROK,
    ENGINE_OLLAMA,
    "lm-studio",
    ENGINE_OPENAI_COMPAT,
    "openai",
    "openrouter",
    "xai",
    ENGINE_ACP,
    ENGINE_HERMES,
    ENGINE_OPENCODE,
];

/// Dónde guarda el daemon las claves y los tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsBackend {
    /// Llavero del sistema (Secret Service). Lo normal.
    Keyring,
    /// En memoria, solo para tests (`OMABOT_SECRETS=memory`).
    Memory,
}

/// Valor de `Bot::engine` que delega en [`Config::default_engine`].
pub const ENGINE_DEFAULT: &str = "default";
const ENV_DISABLE_STARTUP_ENGINE_DETECTION: &str = "OMABOT_DISABLE_STARTUP_ENGINE_DETECTION";

pub const DEFAULT_IDLE_SLEEP_MIN: u32 = 15;

/// Cupo compartido al repartir issues y retomar las que estaban paradas.
pub(crate) fn max_dev_bots() -> usize {
    std::env::var("OMABOT_MAX_DEV_BOTS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(3)
}

#[derive(Debug, Clone)]
pub struct Config {
    pub socket_path: PathBuf,
    pub data_dir: PathBuf,
    /// Motor de los bots con `engine = "default"`. `OMABOT_ENGINE`, por defecto `fake`.
    pub default_engine: String,
    /// La detección al arrancar se apaga automáticamente en modo fake y puede omitirse con
    /// `OMABOT_DISABLE_STARTUP_ENGINE_DETECTION=1`.
    pub detect_engines_at_startup: bool,
    pub claude: ClaudeCodeConfig,
    /// Pausa entre trozos del motor falso (`OMABOT_FAKE_DELAY_MS`), para ver el streaming.
    pub fake_delay: Duration,
    /// `OMABOT_SECRETS`: `keyring` (por defecto) o `memory`.
    pub secrets: SecretsBackend,
    /// Máximo de eventos que se reenvían a un cliente que se reanuda con `after_seq`
    /// (`OMABOT_REPLAY_LIMIT`, por defecto [`DEFAULT_REPLAY_LIMIT`]). Si falta más, el
    /// cliente recibe `resync_required` y recarga.
    pub replay_limit: usize,
    /// Tamaños por defecto de las páginas de historial y eventos cuando no se pide un límite.
    pub history_limit: u32,
    pub events_limit: u32,
    /// Tamaño máximo de un adjunto (`OMABOT_MAX_ATTACHMENT_MB`, por defecto 50 MB).
    pub max_attachment_bytes: u64,
    /// Tamaño máximo de una línea del socket (`OMABOT_MAX_LINE_BYTES`, por defecto 1 MiB y
    /// nunca menos de [`MIN_LINE`]).
    pub max_line: usize,
    /// Cada cuánto se miran los PR de las tareas abiertas para sincronizar su estado
    /// (`OMABOT_PR_SYNC_SECS`, por defecto 300 s; `0` lo apaga: `None`).
    pub pr_sync_interval: Option<Duration>,
    /// Qué avisos automáticos del daemon lanzan un turno del bot que los recibe
    /// (`OMABOT_NOTICE_TURNS`, por defecto [`NoticeTurns::Coordinator`]).
    pub notice_turns: NoticeTurns,
    /// Una reacción de la persona a un mensaje de un bot en su chat directo le lanza un turno
    /// propio (que puede acabar en silencio) en vez de esperar al siguiente mensaje de la
    /// persona (`OMABOT_REACTION_TURNS=1`, #379; por defecto, no: no gasta tokens).
    pub reaction_turns: bool,
    /// Minutos hasta el descanso visual de la mascota. Cero lo desactiva.
    pub idle_sleep_min: u32,
    /// Rondas de controles fallidos seguidas que se le consienten a un bot programador antes
    /// de dar su tarea por `failed` (`OMABOT_DEV_CHECK_ATTEMPTS`, por defecto
    /// [`DEFAULT_DEV_CHECK_ATTEMPTS`]; `0` apaga los controles automáticos al final de cada
    /// turno). Ver `hub/devloop.rs`.
    pub dev_check_attempts: u32,
    pub turn_limits: omabot_config::TurnLimits,
    pub checks: CheckConfig,
    /// Límites de captura de los puntos de control del programador (#463).
    pub checkpoint: crate::checkpoints::CheckpointPolicy,
    /// Plazo de gracia al apagar (SIGTERM o Ctrl-C): el daemon deja de lanzar turnos y espera
    /// a que terminen los que están en marcha; al agotarse, los cancela
    /// (`OMABOT_SHUTDOWN_GRACE_SECS`, por defecto [`DEFAULT_SHUTDOWN_GRACE_SECS`]; `0` cancela
    /// enseguida).
    pub shutdown_grace: Duration,
    /// Qué se hace al arrancar con las tareas que se quedaron `in_progress` sin turno vivo
    /// (`OMABOT_INTERRUPTED_TASKS`, por defecto [`InterruptedTasks::Retry`]).
    pub interrupted_tasks: InterruptedTasks,
    /// Qué hacer cuando un motor agota el límite de uso de su suscripción (#39). Ver
    /// [`UsageLimitPolicy`].
    pub usage_limit: UsageLimitPolicy,
    /// Vigilante de turnos atascados (#359). Ver [`StallPolicy`].
    pub stall: StallPolicy,
    /// Agente del motor `acp` (`OMABOT_ACP_COMMAND`, `OMABOT_ACP_ARGS`, `OMABOT_ACP_ENV`;
    /// ver `omabot_engines::AcpConfig`). `None`: el motor `acp` no está disponible.
    pub acp: Option<AcpConfig>,
    /// Mantener despierto el equipo mientras los bots trabajan (`OMABOT_KEEP_AWAKE*`, #386).
    pub keep_awake: crate::awake::KeepAwakeConfig,
    /// Carpetas extra de skills, de solo lectura (`OMABOT_SKILLS_DIRS`, separadas por `:`;
    /// sin la variable, `~/.agents/skills`; vacía, ninguna). Ver `crate::skills` (#190).
    pub skill_dirs: Vec<PathBuf>,
    /// Parte diario (`OMABOT_BRIEF*`, #356).
    pub brief: BriefSettings,
    /// Permisos en los turnos sin nadie delante (`OMABOT_UNATTENDED*`, #342).
    pub unattended: UnattendedPolicy,
    /// Pasarelas de chat (`OMABOT_GATEWAYS`, `OMABOT_TELEGRAM_API`, #137).
    pub gateways: GatewaySettings,
    /// Motor utilitario para las tareas internas (#373): títulos de canal, clasificar el modo
    /// `auto` de los grupos y ordenar la memoria si el bot no tiene otro. `motor` o
    /// `motor:modelo` (`OMABOT_UTILITY_ENGINE`, p. ej. `ollama:qwen3:8b`). `None`: no hay; los
    /// títulos no se generan y lo demás sigue como sin él.
    pub utility_engine: Option<String>,
    /// Saludo y formulario automáticos al dar de alta a un bot (#367).
    pub welcome_enabled: bool,
    /// Deja encender el modo Autónomo (`OMABOT_AUTONOMY_PREVIEW=1`, #1765). Apagado: aún no
    /// cambia ninguna decisión de permisos.
    pub autonomy_preview: bool,
}

/// `1`: deja encender el modo Autónomo, todavía en obras.
pub const ENV_AUTONOMY_PREVIEW: &str = "OMABOT_AUTONOMY_PREVIEW";

/// `off`: no se inicia la presentación al crear un bot.
pub const ENV_WELCOME: &str = "OMABOT_WELCOME";

fn welcome_enabled_from(value: Option<&str>) -> bool {
    !value.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

/// Motor utilitario (#373): `motor` o `motor:modelo`.
pub const ENV_UTILITY_ENGINE: &str = "OMABOT_UTILITY_ENGINE";

/// Lee y valida [`ENV_UTILITY_ENGINE`]: el motor tiene que ser uno conocido (no `default`).
pub fn utility_engine_from(value: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let engine = v.split_once(':').map_or(v, |(e, _)| e);
    if !KNOWN_ENGINES.contains(&engine) || engine == ENGINE_DEFAULT_ID {
        anyhow::bail!(
            "{ENV_UTILITY_ENGINE}: usa un motor conocido ({})",
            KNOWN_ENGINES.join(", ")
        );
    }
    Ok(Some(v.to_owned()))
}

/// `default` no vale como motor utilitario: tiene que ser uno concreto.
const ENGINE_DEFAULT_ID: &str = "default";

/// `strict`: en un turno desatendido, lo que pediría permiso se deniega al momento.
pub const ENV_UNATTENDED: &str = "OMABOT_UNATTENDED";
/// Segundos que espera un turno desatendido a que alguien responda (si no es `strict`).
pub const ENV_UNATTENDED_APPROVAL_S: &str = "OMABOT_UNATTENDED_APPROVAL_S";
/// Espera por defecto de un turno desatendido.
pub const DEFAULT_UNATTENDED_WAIT: Duration = Duration::from_secs(120);
/// Tope de la espera de un turno desatendido.
const MAX_UNATTENDED_WAIT: Duration = Duration::from_secs(3600);

/// Qué pasa con un permiso en un turno que nadie mira (rutina, ronda, suceso de la forja,
/// reanudación; #342). Nunca se queda esperando para siempre: con `strict` se deniega al
/// momento y, si no, tras `wait`. En los dos casos la tarjeta se queda en la bandeja.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnattendedPolicy {
    pub strict: bool,
    pub wait: Duration,
}

impl Default for UnattendedPolicy {
    fn default() -> Self {
        Self {
            strict: false,
            wait: DEFAULT_UNATTENDED_WAIT,
        }
    }
}

/// `off`: no arranca ninguna pasarela de chat, aunque estén encendidas en los ajustes.
pub const ENV_GATEWAYS: &str = "OMABOT_GATEWAYS";
/// Dirección de la Bot API de Telegram (por defecto, la de Telegram). Para un servidor propio
/// o de pruebas; el token va en cada petición, así que solo apunta a uno de confianza.
pub const ENV_TELEGRAM_API: &str = "OMABOT_TELEGRAM_API";

/// Ajustes de las pasarelas de chat que vienen del entorno (#137). Encenderlas, el token y los
/// chats los decide la persona y se guardan en la base de datos y el llavero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewaySettings {
    /// `OMABOT_GATEWAYS=off`.
    pub off: bool,
    /// `OMABOT_TELEGRAM_API` (por defecto `https://api.telegram.org`).
    pub telegram_api: String,
    /// Segundos del sondeo largo (`getUpdates`); 0 en los tests.
    pub poll_timeout_s: u64,
}

impl Default for GatewaySettings {
    fn default() -> Self {
        Self {
            off: false,
            telegram_api: crate::gateway::telegram::DEFAULT_API.into(),
            poll_timeout_s: 30,
        }
    }
}

impl UnattendedPolicy {
    pub fn from_env() -> anyhow::Result<Self> {
        let strict = match std::env::var(ENV_UNATTENDED) {
            Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
                "strict" | "estricto" => true,
                "" | "wait" | "esperar" => false,
                _ => anyhow::bail!("{ENV_UNATTENDED}: usa strict o wait"),
            },
            Err(_) => false,
        };
        let wait = match std::env::var(ENV_UNATTENDED_APPROVAL_S) {
            Ok(v) if !v.trim().is_empty() => {
                let s = v.trim().parse::<u64>().map_err(|_| {
                    anyhow::anyhow!("{ENV_UNATTENDED_APPROVAL_S}: tiene que ser un entero")
                })?;
                Duration::from_secs(s).min(MAX_UNATTENDED_WAIT)
            }
            _ => DEFAULT_UNATTENDED_WAIT,
        };
        Ok(Self { strict, wait })
    }
}

impl GatewaySettings {
    pub fn from_env() -> Self {
        let off = std::env::var(ENV_GATEWAYS)
            .is_ok_and(|v| matches!(v.trim(), "off" | "0" | "no" | "false"));
        let telegram_api = std::env::var(ENV_TELEGRAM_API)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| v.starts_with("https://") || v.starts_with("http://"))
            .unwrap_or_else(|| crate::gateway::telegram::DEFAULT_API.into());
        Self {
            off,
            telegram_api,
            ..Self::default()
        }
    }
}

/// Variable que apaga el parte diario (`off`): ni parte ni planificador, diga lo que diga la
/// configuración guardada. `omabot parte --ahora` sigue funcionando.
pub const ENV_BRIEF: &str = "OMABOT_BRIEF";
/// Hora del parte si la persona no ha elegido otra (`HH:MM`).
pub const ENV_BRIEF_AT: &str = "OMABOT_BRIEF_AT";
/// Segundos mínimos entre dos ediciones del mismo parte.
pub const ENV_BRIEF_EDIT_S: &str = "OMABOT_BRIEF_EDIT_S";
/// Ediciones del parte como mucho cada minuto, por defecto.
pub const DEFAULT_BRIEF_MIN_EDIT_MS: i64 = 60_000;

/// Ajustes del parte diario que vienen del entorno (#356). La hora, la zona y el resto los
/// elige la persona (`omabot parte config`) y se guardan en la base de datos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefSettings {
    /// `OMABOT_BRIEF=off`: ni parte ni planificador.
    pub off: bool,
    /// Hora de fábrica (`OMABOT_BRIEF_AT`, por defecto `08:30`).
    pub default_at: String,
    /// `OMABOT_BRIEF_EDIT_S` (60 s), en ms.
    pub min_edit_ms: i64,
}

impl Default for BriefSettings {
    fn default() -> Self {
        Self {
            off: false,
            default_at: omabot_proto::DEFAULT_BRIEF_AT.into(),
            min_edit_ms: DEFAULT_BRIEF_MIN_EDIT_MS,
        }
    }
}

impl BriefSettings {
    pub fn from_env() -> anyhow::Result<Self> {
        let off = std::env::var(ENV_BRIEF)
            .is_ok_and(|v| matches!(v.trim(), "off" | "0" | "no" | "false"));
        let default_at = match std::env::var(ENV_BRIEF_AT) {
            Ok(v) if !v.trim().is_empty() => {
                let m = omabot_proto::rounds::parse_hhmm(&v)
                    .map_err(|_| anyhow::anyhow!("{ENV_BRIEF_AT}: usa una hora HH:MM"))?;
                format!("{:02}:{:02}", m / 60, m % 60)
            }
            _ => omabot_proto::DEFAULT_BRIEF_AT.into(),
        };
        let min_edit_ms = match std::env::var(ENV_BRIEF_EDIT_S) {
            Ok(v) if !v.trim().is_empty() => {
                v.trim()
                    .parse::<u32>()
                    .map(|s| i64::from(s) * 1000)
                    .map_err(|_| anyhow::anyhow!("{ENV_BRIEF_EDIT_S}: tiene que ser un entero"))?
            }
            _ => DEFAULT_BRIEF_MIN_EDIT_MS,
        };
        Ok(Self {
            off,
            default_at,
            min_edit_ms,
        })
    }
}

/// Espera al reinicio del límite de uso de la suscripción de un motor (#39): el turno no falla,
/// el bot duerme hasta la hora del reinicio (más un margen) y retoma el turno en la misma
/// sesión.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageLimitPolicy {
    /// Esperas como mucho por turno; `0` apaga la espera y el turno falla como antes
    /// (`OMABOT_USAGE_LIMIT_WAITS`, por defecto 3).
    pub max_waits: u32,
    /// Lo más que se espera de una vez; si el reinicio queda más lejos, el turno falla
    /// (`OMABOT_USAGE_LIMIT_MAX_MIN`, por defecto 12 h).
    pub max_wait: Duration,
    /// Espera si el motor no dice cuándo se reinicia (`OMABOT_USAGE_LIMIT_RETRY_MIN`, por
    /// defecto 30 min).
    pub unknown_wait: Duration,
    /// Margen tras la hora del reinicio (`OMABOT_USAGE_LIMIT_GRACE_S`, por defecto 60 s).
    pub grace: Duration,
}

impl Default for UsageLimitPolicy {
    fn default() -> Self {
        Self {
            max_waits: 3,
            max_wait: Duration::from_secs(12 * 3600),
            unknown_wait: Duration::from_secs(30 * 60),
            grace: Duration::from_secs(60),
        }
    }
}

impl UsageLimitPolicy {
    fn from_env() -> anyhow::Result<Self> {
        let d = Self::default();
        let num = |name: &str, default: u64| -> anyhow::Result<u64> {
            match std::env::var(name) {
                Ok(v) if !v.trim().is_empty() => v
                    .trim()
                    .parse()
                    .map_err(|_| anyhow::anyhow!("{name}: tiene que ser un entero")),
                _ => Ok(default),
            }
        };
        Ok(Self {
            max_waits: u32::try_from(num("OMABOT_USAGE_LIMIT_WAITS", d.max_waits.into())?)
                .unwrap_or(u32::MAX),
            max_wait: Duration::from_secs(
                num("OMABOT_USAGE_LIMIT_MAX_MIN", d.max_wait.as_secs() / 60)? * 60,
            ),
            unknown_wait: Duration::from_secs(
                num(
                    "OMABOT_USAGE_LIMIT_RETRY_MIN",
                    d.unknown_wait.as_secs() / 60,
                )? * 60,
            ),
            grace: Duration::from_secs(num("OMABOT_USAGE_LIMIT_GRACE_S", d.grace.as_secs())?),
        })
    }

    /// Cuánto esperar a un límite que se reinicia en `resets_at_ms` (o no se sabe), siendo
    /// ahora `now_ms`. `None` si no se espera: apagado o demasiado lejos.
    pub fn wait_for(&self, resets_at_ms: Option<u64>, now_ms: u64) -> Option<Duration> {
        if self.max_waits == 0 {
            return None;
        }
        let wait = match resets_at_ms {
            Some(at) => Duration::from_millis(at.saturating_sub(now_ms)) + self.grace,
            None => self.unknown_wait,
        };
        (wait <= self.max_wait).then_some(wait)
    }
}

/// Vigilante de turnos atascados (#359): mide el silencio del motor (ningún evento: ni texto,
/// ni herramientas, ni avisos de límite), no la duración del turno. Esperar a la persona (un
/// permiso, una pregunta) o a un límite de frecuencia no cuenta. Nunca corta el turno por sí
/// mismo: avisa y deja decidir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StallPolicy {
    /// Silencio tras el que se avisa en el canal del bot, en la bandeja y al Coordinador
    /// (`OMABOT_STUCK_MINUTES`, por defecto 10; admite decimales; `0` lo apaga).
    pub stuck_after: Option<Duration>,
    /// Lo mismo mientras una herramienta del motor está en marcha (una compilación larga
    /// tampoco dice nada): `OMABOT_STUCK_TOOL_MINUTES`, por defecto 30 y nunca menos que
    /// `stuck_after`.
    pub stuck_tool_after: Duration,
    /// Silencio del principio del turno tras el que la app muestra «sin novedades»
    /// (`OMABOT_QUIET_HINT_SECS`, por defecto 20; `0` lo apaga).
    pub quiet_hint: Option<Duration>,
}

impl Default for StallPolicy {
    fn default() -> Self {
        Self {
            stuck_after: Some(Duration::from_secs(10 * 60)),
            stuck_tool_after: Duration::from_secs(30 * 60),
            quiet_hint: Some(Duration::from_secs(20)),
        }
    }
}

impl StallPolicy {
    fn from_env() -> anyhow::Result<Self> {
        let d = Self::default();
        let stuck_after = match std::env::var("OMABOT_STUCK_MINUTES") {
            Ok(v) if !v.trim().is_empty() => {
                let min: f64 = v
                    .trim()
                    .parse()
                    .ok()
                    .filter(|m: &f64| m.is_finite() && *m >= 0.0)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "OMABOT_STUCK_MINUTES: tiene que ser un número de minutos (0 = apagado)"
                        )
                    })?;
                let duration = Duration::try_from_secs_f64(min * 60.0).map_err(|_| {
                    anyhow::anyhow!("OMABOT_STUCK_MINUTES: duración fuera de rango")
                })?;
                (min > 0.0).then_some(duration)
            }
            _ => d.stuck_after,
        };
        let stuck_tool_after = match std::env::var("OMABOT_STUCK_TOOL_MINUTES") {
            Ok(v) if !v.trim().is_empty() => {
                let min: f64 = v
                    .trim()
                    .parse()
                    .ok()
                    .filter(|m: &f64| m.is_finite() && *m >= 0.0)
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "OMABOT_STUCK_TOOL_MINUTES: tiene que ser un número de minutos"
                        )
                    })?;
                Duration::try_from_secs_f64(min * 60.0).map_err(|_| {
                    anyhow::anyhow!("OMABOT_STUCK_TOOL_MINUTES: duración fuera de rango")
                })?
            }
            _ => d.stuck_tool_after,
        };
        let quiet_hint = match std::env::var("OMABOT_QUIET_HINT_SECS") {
            Ok(v) if !v.trim().is_empty() => {
                let secs: u64 = v.trim().parse().map_err(|_| {
                    anyhow::anyhow!("OMABOT_QUIET_HINT_SECS: tiene que ser un entero (0 = apagado)")
                })?;
                (secs > 0).then(|| Duration::from_secs(secs))
            }
            _ => d.quiet_hint,
        };
        Ok(Self {
            stuck_after,
            stuck_tool_after,
            quiet_hint,
        })
    }
}

/// Admisión de controles locales (#456).
#[derive(Debug, Clone)]
pub struct CheckConfig {
    pub(crate) where_from_env: Option<omabot_proto::CheckWhere>,
    pub parallel: usize,
    pub(crate) parallel_from_env: bool,
    /// 0 conserva el paralelismo de Cargo.
    pub jobs: usize,
    pub(crate) jobs_from_env: bool,
    /// Si no se indican, se leen de `daemon_settings`.
    pub min_mem_mb: Option<u64>,
    pub pressure: Option<bool>,
}

impl Default for CheckConfig {
    fn default() -> Self {
        Self {
            where_from_env: None,
            parallel: 2,
            parallel_from_env: false,
            jobs: (std::thread::available_parallelism().map_or(1, usize::from) / 2).max(1),
            jobs_from_env: false,
            min_mem_mb: None,
            pressure: None,
        }
    }
}

impl CheckConfig {
    fn from_env() -> anyhow::Result<Self> {
        fn number<T: std::str::FromStr>(key: &str) -> anyhow::Result<Option<T>> {
            match std::env::var(key) {
                Ok(v) => v
                    .trim()
                    .parse()
                    .map(Some)
                    .map_err(|_| anyhow::anyhow!("{key}: usa un entero no negativo")),
                Err(std::env::VarError::NotPresent) => Ok(None),
                Err(_) => Err(anyhow::anyhow!("{key}: se espera texto UTF-8")),
            }
        }

        let defaults = Self::default();
        let parallel_from_env = number("OMABOT_CHECK_PARALLEL")?;
        let parallel = parallel_from_env.unwrap_or(defaults.parallel);
        anyhow::ensure!(
            (1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&parallel),
            "OMABOT_CHECK_PARALLEL: usa un entero positivo dentro del límite del semáforo"
        );
        let pressure = match std::env::var("OMABOT_CHECK_PRESSURE") {
            Ok(v) => Some(
                parse_switch(&v)
                    .ok_or_else(|| anyhow::anyhow!("OMABOT_CHECK_PRESSURE: usa on u off"))?,
            ),
            Err(std::env::VarError::NotPresent) => None,
            Err(_) => {
                return Err(anyhow::anyhow!(
                    "OMABOT_CHECK_PRESSURE: se espera texto UTF-8"
                ));
            }
        };
        let jobs_from_env = number("OMABOT_CHECK_JOBS")?;
        Ok(Self {
            where_from_env: std::env::var_os("OMABOT_CHECK_WHERE").map(|value| {
                if value.to_string_lossy().trim().eq_ignore_ascii_case("ci") {
                    omabot_proto::CheckWhere::Ci
                } else {
                    omabot_proto::CheckWhere::Local
                }
            }),
            parallel,
            parallel_from_env: parallel_from_env.is_some(),
            jobs: jobs_from_env.unwrap_or(defaults.jobs),
            jobs_from_env: jobs_from_env.is_some(),
            min_mem_mb: number("OMABOT_CHECK_MIN_MEM_MB")?,
            pressure,
        })
    }
}

/// Valor por defecto de [`Config::dev_check_attempts`].
pub const DEFAULT_DEV_CHECK_ATTEMPTS: u32 = 3;

/// Valor por defecto de `OMABOT_SHUTDOWN_GRACE_SECS`. Por debajo de los 90 s con los que
/// systemd mata un servicio que no para (`TimeoutStopSec`), con margen para cancelar.
pub const DEFAULT_SHUTDOWN_GRACE_SECS: u64 = 30;

/// Tareas `in_progress` que encuentra el daemon al arrancar: su turno murió con el reinicio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InterruptedTasks {
    /// `retry`: vuelven a `assigned` para que el Coordinador las vuelva a encargar.
    #[default]
    Retry,
    /// `fail`: pasan a `failed` (el worktree se conserva).
    Fail,
}

impl InterruptedTasks {
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "retry" | "" => Some(Self::Retry),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }
}

/// Si un aviso automático (mensaje de sistema, #306) despierta al bot que lo recibe. Cada
/// turno gasta tokens del motor: por defecto solo responde el bot principal, que es quien
/// reparte el trabajo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoticeTurns {
    /// `all`: todos los bots avisados responden.
    All,
    /// `coordinator`: solo el bot principal; los demás reciben el aviso sin turno.
    #[default]
    Coordinator,
    /// `none`: ningún aviso lanza turnos (no gastan tokens).
    None,
}

impl NoticeTurns {
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "coordinator" | "" => Some(Self::Coordinator),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// ¿Lanza turno un aviso a un bot? `front`: si es el bot principal.
    pub fn wakes(self, front: bool) -> bool {
        match self {
            Self::All => true,
            Self::Coordinator => front,
            Self::None => false,
        }
    }
}

/// Interruptor de una variable de entorno: `1`, `on`, `true`, `si`/`sí` o `yes` (o vacío:
/// apagado) y sus contrarios.
pub fn parse_switch(v: &str) -> Option<bool> {
    match v.trim().to_lowercase().as_str() {
        "1" | "on" | "true" | "si" | "sí" | "yes" => Some(true),
        "" | "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// Valor por defecto de [`Config::replay_limit`].
pub use omabot_config::DEFAULT_REPLAY_LIMIT;

/// Mínimo de [`Config::max_line`]: tiene que caber un trozo de subida de 512 KiB en base64.
pub const MIN_LINE: usize = 768 * 1024;

impl Config {
    /// Lee `OMABOT_SOCKET`, `OMABOT_DATA_DIR`, `OMABOT_ENGINE`, `OMABOT_FAKE_DELAY_MS`,
    /// `OMABOT_SECRETS`, `OMABOT_REPLAY_LIMIT`, `OMABOT_MAX_ATTACHMENT_MB`,
    /// `OMABOT_MAX_LINE_BYTES`, `OMABOT_PR_SYNC_SECS`, `OMABOT_NOTICE_TURNS`,
    /// `OMABOT_DEV_CHECK_ATTEMPTS`, `OMABOT_SHUTDOWN_GRACE_SECS`, `OMABOT_INTERRUPTED_TASKS`,
    /// `OMABOT_USAGE_LIMIT_*`, `OMABOT_ACP_*`, `OMABOT_KEEP_AWAKE*`, `OMABOT_CLAUDE_*` y
    /// `OMABOT_DISABLE_STARTUP_ENGINE_DETECTION`.
    pub fn from_env() -> anyhow::Result<Self> {
        Self::with_settings(omabot_config::Settings::from_env())
    }

    /// Configuración de arranque. Valida el archivo antes de abrir el almacén o el socket.
    pub fn load() -> anyhow::Result<Self> {
        Self::with_settings(omabot_config::Settings::load())
    }

    fn with_settings(settings: Result<omabot_config::Settings, String>) -> anyhow::Result<Self> {
        let settings = settings.map_err(anyhow::Error::msg)?;
        let default_engine = std::env::var("OMABOT_ENGINE")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| ENGINE_FAKE.to_owned());
        if !KNOWN_ENGINES.contains(&default_engine.as_str()) {
            anyhow::bail!(
                "OMABOT_ENGINE: usa un motor conocido ({})",
                KNOWN_ENGINES.join(", ")
            );
        }
        let detect_engines_at_startup = startup_engine_detection_enabled(
            &default_engine,
            std::env::var(ENV_DISABLE_STARTUP_ENGINE_DETECTION)
                .ok()
                .as_deref(),
        );
        let fake_delay = Duration::from_millis(settings.fake_delay_ms.value);
        let secrets = match std::env::var("OMABOT_SECRETS").as_deref() {
            Ok("memory") => SecretsBackend::Memory,
            Ok("keyring") | Ok("") | Err(_) => SecretsBackend::Keyring,
            Ok(_) => anyhow::bail!("OMABOT_SECRETS: usa keyring o memory"),
        };
        let replay_limit = settings.replay_limit.value;
        let max_attachment_bytes = match std::env::var("OMABOT_MAX_ATTACHMENT_MB") {
            Ok(v) if !v.is_empty() => match v.parse::<u64>() {
                Ok(mb) if (1..=u64::MAX / (1024 * 1024)).contains(&mb) => mb * 1024 * 1024,
                _ => {
                    anyhow::bail!(
                        "OMABOT_MAX_ATTACHMENT_MB: tiene que ser un entero positivo en rango"
                    )
                }
            },
            _ => omabot_proto::DEFAULT_MAX_ATTACHMENT_BYTES,
        };
        let max_line = match std::env::var("OMABOT_MAX_LINE_BYTES") {
            Ok(v) if !v.is_empty() => match v.parse::<usize>() {
                Ok(n) => n.max(MIN_LINE),
                Err(_) => anyhow::bail!("OMABOT_MAX_LINE_BYTES: tiene que ser un entero"),
            },
            _ => omabot_proto::DEFAULT_MAX_LINE,
        };
        let pr_sync_secs = settings.pr_sync_secs.value;
        let notice_turns = match std::env::var("OMABOT_NOTICE_TURNS") {
            Ok(v) => NoticeTurns::parse(&v).ok_or_else(|| {
                anyhow::anyhow!("OMABOT_NOTICE_TURNS: usa all, coordinator o none")
            })?,
            Err(_) => NoticeTurns::default(),
        };
        let reaction_turns = match std::env::var("OMABOT_REACTION_TURNS") {
            Ok(v) => parse_switch(&v).ok_or_else(|| {
                anyhow::anyhow!("OMABOT_REACTION_TURNS: usa 1 o 0 (on/off, si/no)")
            })?,
            Err(_) => false,
        };
        let idle_sleep_min = match std::env::var("OMABOT_IDLE_SLEEP_MIN") {
            Err(std::env::VarError::NotPresent) => DEFAULT_IDLE_SLEEP_MIN,
            Ok(value) => value.trim().parse::<u32>().map_err(|_| {
                anyhow::anyhow!("OMABOT_IDLE_SLEEP_MIN: usa minutos enteros no negativos")
            })?,
            Err(_) => anyhow::bail!("OMABOT_IDLE_SLEEP_MIN: se espera texto UTF-8"),
        };
        let dev_check_attempts = match std::env::var("OMABOT_DEV_CHECK_ATTEMPTS") {
            Ok(v) if !v.trim().is_empty() => v.trim().parse::<u32>().map_err(|_| {
                anyhow::anyhow!(
                    "OMABOT_DEV_CHECK_ATTEMPTS: tiene que ser un entero (0 = sin controles \
                     automáticos)"
                )
            })?,
            _ => DEFAULT_DEV_CHECK_ATTEMPTS,
        };
        let shutdown_grace = match std::env::var("OMABOT_SHUTDOWN_GRACE_SECS") {
            Ok(v) if !v.trim().is_empty() => v.trim().parse::<u64>().map_err(|_| {
                anyhow::anyhow!(
                    "OMABOT_SHUTDOWN_GRACE_SECS: tiene que ser un entero (0 = cancelar los \
                     turnos enseguida)"
                )
            })?,
            _ => DEFAULT_SHUTDOWN_GRACE_SECS,
        };
        let interrupted_tasks = match std::env::var("OMABOT_INTERRUPTED_TASKS") {
            Ok(v) => InterruptedTasks::parse(&v)
                .ok_or_else(|| anyhow::anyhow!("OMABOT_INTERRUPTED_TASKS: usa retry o fail"))?,
            Err(_) => InterruptedTasks::default(),
        };
        Ok(Self {
            shutdown_grace: Duration::from_secs(shutdown_grace),
            interrupted_tasks,
            usage_limit: UsageLimitPolicy::from_env()?,
            stall: StallPolicy::from_env()?,
            acp: AcpConfig::from_env(),
            keep_awake: crate::awake::KeepAwakeConfig::from_env()?,
            skill_dirs: crate::skills::extra_dirs_from_env(),
            brief: BriefSettings::from_env()?,
            unattended: UnattendedPolicy::from_env()?,
            gateways: GatewaySettings::from_env(),
            utility_engine: utility_engine_from(std::env::var(ENV_UTILITY_ENGINE).ok().as_deref())?,
            welcome_enabled: welcome_enabled_from(std::env::var(ENV_WELCOME).ok().as_deref()),
            autonomy_preview: std::env::var(ENV_AUTONOMY_PREVIEW).is_ok_and(|v| v.trim() == "1"),
            dev_check_attempts,
            turn_limits: settings.turn_limits,
            checks: CheckConfig::from_env()?,
            checkpoint: crate::checkpoints::CheckpointPolicy::from_env()?,
            notice_turns,
            reaction_turns,
            idle_sleep_min,
            pr_sync_interval: (pr_sync_secs > 0).then(|| Duration::from_secs(pr_sync_secs)),
            max_attachment_bytes,
            max_line,
            secrets,
            replay_limit,
            history_limit: settings.history_limit.value,
            events_limit: settings.events_limit.value,
            socket_path: omabot_proto::paths::socket_path(),
            data_dir: omabot_store::data_dir(),
            default_engine,
            detect_engines_at_startup,
            claude: ClaudeCodeConfig::from_env(),
            fake_delay,
        })
    }

    /// Ruta del socket de las herramientas de los bots, junto al principal (#113).
    pub fn tools_socket_path(&self) -> PathBuf {
        omabot_proto::paths::tools_socket_path(&self.socket_path)
    }

    /// Ruta del cerrojo de instancia única, junto al socket.
    pub fn lock_path(&self) -> PathBuf {
        omabot_proto::paths::socket_lock_path(&self.socket_path)
    }

    /// Ruta del cerrojo que reserva el nombre del socket de herramientas.
    pub fn tools_lock_path(&self) -> PathBuf {
        omabot_proto::paths::socket_lock_path(&self.tools_socket_path())
    }
}

fn startup_engine_detection_enabled(default_engine: &str, disabled: Option<&str>) -> bool {
    default_engine != ENGINE_FAKE && disabled != Some("1")
}

#[cfg(test)]
mod tests {
    use super::{Duration, InterruptedTasks, NoticeTurns, UsageLimitPolicy};

    #[test]
    fn task_checks_default_to_two_parallel_runs() {
        assert_eq!(super::CheckConfig::default().parallel, 2);
    }

    #[test]
    fn startup_engine_detection_skips_fake_and_can_be_disabled() {
        assert!(!super::startup_engine_detection_enabled(
            omabot_engines::ENGINE_FAKE,
            None
        ));
        assert!(!super::startup_engine_detection_enabled(
            "claude",
            Some("1")
        ));
        assert!(super::startup_engine_detection_enabled("claude", None));
    }

    #[test]
    fn welcome_is_enabled_unless_explicitly_disabled() {
        assert!(super::welcome_enabled_from(None));
        assert!(super::welcome_enabled_from(Some("on")));
        assert!(!super::welcome_enabled_from(Some("off")));
        assert!(!super::welcome_enabled_from(Some(" OFF ")));
    }

    #[test]
    fn utility_engine_is_an_engine_with_an_optional_model() {
        use super::utility_engine_from as parse;
        assert_eq!(parse(None).unwrap(), None);
        assert_eq!(parse(Some("  ")).unwrap(), None);
        assert_eq!(
            parse(Some("ollama:qwen3:8b")).unwrap().as_deref(),
            Some("ollama:qwen3:8b")
        );
        assert_eq!(parse(Some("fake")).unwrap().as_deref(), Some("fake"));
        assert!(parse(Some("default")).is_err());
        assert!(parse(Some("gpt-local")).is_err());
    }

    #[test]
    fn interrupted_tasks_parse() {
        assert_eq!(InterruptedTasks::parse(""), Some(InterruptedTasks::Retry));
        assert_eq!(
            InterruptedTasks::parse(" Retry "),
            Some(InterruptedTasks::Retry)
        );
        assert_eq!(
            InterruptedTasks::parse("fail"),
            Some(InterruptedTasks::Fail)
        );
        assert_eq!(InterruptedTasks::parse("borrar"), None);
    }

    #[test]
    fn usage_limit_waits_until_reset_plus_grace() {
        let p = UsageLimitPolicy::default();
        assert_eq!(
            p.wait_for(Some(10_000), 4_000),
            Some(Duration::from_secs(66))
        );
        // Ya pasada: solo el margen.
        assert_eq!(
            p.wait_for(Some(1_000), 4_000),
            Some(Duration::from_secs(60))
        );
        assert_eq!(p.wait_for(None, 0), Some(Duration::from_secs(1800)));
        // Más lejos que el tope, o apagado: no se espera.
        assert_eq!(p.wait_for(Some(13 * 3600 * 1000), 0), None);
        let off = UsageLimitPolicy { max_waits: 0, ..p };
        assert_eq!(off.wait_for(None, 0), None);
    }

    #[test]
    fn switches_parse() {
        for on in ["1", "on", "Sí", " yes "] {
            assert_eq!(super::parse_switch(on), Some(true), "{on}");
        }
        for off in ["", "0", "off", "No"] {
            assert_eq!(super::parse_switch(off), Some(false), "{off}");
        }
        assert_eq!(super::parse_switch("quizá"), None);
    }

    #[test]
    fn notice_turns_parse_and_wake() {
        assert_eq!(NoticeTurns::parse("all"), Some(NoticeTurns::All));
        assert_eq!(NoticeTurns::parse(" None "), Some(NoticeTurns::None));
        assert_eq!(NoticeTurns::parse(""), Some(NoticeTurns::Coordinator));
        assert_eq!(NoticeTurns::parse("algunos"), None);
        assert!(NoticeTurns::All.wakes(false));
        assert!(NoticeTurns::Coordinator.wakes(true));
        assert!(!NoticeTurns::Coordinator.wakes(false));
        assert!(!NoticeTurns::None.wakes(true));
    }
}
