//! Motores de omaBOT.
//!
//! Un *motor* ejecuta un turno de conversación de un bot y devuelve un flujo de eventos:
//! trozos de texto, actividad de herramientas y un final (texto completo o error).
//!
//! Contrato de [`EngineStream`]: emite cero o más eventos intermedios y termina con
//! **exactamente uno** de [`EngineEvent::Done`] o [`EngineEvent::Error`]. Si el consumidor
//! suelta el stream, el motor cancela el turno: en los motores de proceso, se para el scope
//! de la CLI o, sin él, se señala a su grupo con SIGTERM y SIGKILL tras [`KILL_GRACE`].
//! [`EngineStream::cancel`] hace lo mismo y espera a que el motor haya terminado.
//!
//! Motores disponibles:
//! - [`FakeEngine`]: determinista, sin red; para tests y desarrollo de UIs.
//! - [`ClaudeCodeEngine`]: lanza la CLI `claude` en modo headless con `stream-json`.
//!
//! - [`CodexEngine`] y [`GrokEngine`]: ejecutan sus CLI en modo JSONL.
//! - [`CodexAppEngine`] (experimental, `codex-app`): Codex por `codex app-server` (JSON-RPC),
//!   con aprobaciones por el puente de permisos, `turn/steer` y `turn/interrupt`.
//! - [`OpenAiCompatEngine`]: consulta una API compatible con Chat Completions mediante SSE.
//! - [`AcpEngine`] (experimental): cualquier agente que hable ACP por stdio; preset `hermes`.

mod acp;
mod attachments;
mod catalog;
mod claude;
mod cli;
pub mod clock;
mod codex;
mod codex_app;
mod codex_mcp;
mod environment;
mod executable;
pub use environment::{rejected_tool_dirs, tool_path};
pub use executable::exclude_daemon_data;
#[cfg(target_os = "linux")]
pub use executable::{outside_is_hidden, user_manager_run, user_manager_start};
mod fake;
mod grok;
pub mod homes;
mod install;
pub mod limits;
pub mod mcp;
mod openai_compat;
mod process;
mod terminal;
pub mod writable_roots;

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use tokio::sync::{mpsc, oneshot};

pub use acp::{
    AcpApproval, AcpConfig, AcpDecision, AcpEngine, AcpOperation, AcpPermission, AcpRequest,
    permission_request as acp_permission_request,
};
pub use attachments::{
    MAX_VISION_IMAGE_BYTES, TurnAttachment, human_size, prompt_with_attachments,
};
pub use catalog::{
    EngineInfo, EngineKind, EngineSpec, EngineStatus, ModelInfo, build_engine, detect_engines,
    probe_slow_engine,
};
pub use claude::{ClaudeCodeConfig, ClaudeCodeEngine, ClaudeStreamParser};
pub use codex::{CodexApprovalPolicy, CodexConfig, CodexEngine, CodexSandbox, CodexStreamParser};
pub use codex_app::{CodexAppConfig, CodexAppEngine, approval_asks as codex_approval_asks};
pub use codex_mcp::{McpCheck, McpOffer, McpRefusal, McpToolRef};
pub use fake::FakeEngine;
pub use grok::{GrokConfig, GrokEngine, GrokStreamParser};
pub use install::{InstallAction, InstallHint, InstallMethod};
pub use mcp::McpServer;
pub use openai_compat::{OpenAiCompatEngine, Secret};
pub use process::{
    EngineLandlock, Execution, KILL_GRACE, LandlockPath, ProcessGroup, Signal, isolate,
    signal_process,
};
#[cfg(target_os = "linux")]
pub use process::{LaunchTemp, launch_landlock};
pub use terminal::{
    TERMINAL_ENGINES, TerminalCommand, TerminalSession, claude_project_key, claude_projects_dir,
    latest_claude_session, supports_terminal,
};

/// Nombre del motor falso.
pub const ENGINE_FAKE: &str = "fake";
/// Nombre del motor de Claude Code.
pub const ENGINE_CLAUDE: &str = "claude";
pub const ENGINE_CODEX: &str = "codex";
/// Codex por `codex app-server` (experimental, opcional; #369).
pub const ENGINE_CODEX_APP: &str = "codex-app";
pub const ENGINE_GROK: &str = "grok";
pub const ENGINE_OPENAI_COMPAT: &str = "openai-compat";
pub const ENGINE_OLLAMA: &str = "ollama";
/// Motor ACP genérico (`OMABOT_ACP_COMMAND`).
pub const ENGINE_ACP: &str = "acp";
/// Hermes Agent por ACP (`hermes-acp`).
pub const ENGINE_HERMES: &str = "hermes";
/// opencode por ACP (`opencode acp`): agente con herramientas para modelos de API propios,
/// compatibles con OpenAI o locales.
pub const ENGINE_OPENCODE: &str = "opencode";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Un turno: lo que el bot tiene que responder ahora.
///
/// Su `Debug` no muestra los valores de `env`, que pueden llevar secretos del bot (#340).
#[derive(Clone, Default)]
pub struct Turn {
    pub landlock: Option<EngineLandlock>,
    /// La plaza reservada del Coordinador no compite con los turnos ordinarios.
    pub priority: bool,
    /// Plaza HTTP ya adquirida junto con la plaza global del daemon.
    pub transport_permit: Option<std::sync::Arc<tokio::sync::OwnedSemaphorePermit>>,
    /// Identificador para la contención del proceso, asignado por el daemon.
    pub execution_id: Option<String>,
    /// El bot principal gana prioridad entre bots, sin saltarse el límite común.
    pub cpu_interactive: bool,
    /// Texto de entrada (mensaje humano o instrucción del coordinador).
    pub prompt: String,
    /// Personalidad/rol del bot, añadido al prompt de sistema del motor.
    pub system_prompt: Option<String>,
    /// Sesión previa del motor para continuar la conversación (si el motor la soporta).
    pub session_id: Option<String>,
    /// Directorio de trabajo del motor.
    pub cwd: Option<PathBuf>,
    /// Servidores MCP con las herramientas de omaBOT para este turno. Los motores que no
    /// hablan MCP los ignoran (TODO: Grok y los motores HTTP).
    pub mcp_servers: Vec<McpServer>,
    /// Servidor con la herramienta de permisos, solo para el adaptador del motor (#189). Lleva
    /// su propia credencial: nunca se le pasa al agente ([`Engine::private_approvals`]).
    pub approval_server: Option<McpServer>,
    /// Herramientas MCP de la persona que el turno puede usar sin preguntar (#1768), ya
    /// comprobadas con [`Engine::check_mcp_tools`]. Solo las usa `codex` (exec).
    pub mcp_grants: Vec<McpToolRef>,
    /// Ficheros adjuntos al mensaje, ya en disco (ver [`TurnAttachment`]).
    pub attachments: Vec<TurnAttachment>,
    /// Turno de solo lectura (ronda, #219): el motor solo puede leer (ficheros y herramientas
    /// de omaBOT que el daemon le deje), nunca editar, ejecutar órdenes ni pedir permisos. Solo
    /// se manda a motores que lo garantizan ([`Engine::read_only`]); nunca va con
    /// `write_access`.
    pub read_only: bool,
    /// Respuesta breve y exclusivamente textual. Los motores de API descartan salidas
    /// parciales, llamadas a herramientas y finales que no sean correctos.
    pub strict_text: bool,
    /// Modo auxiliar de Codex exec con configuración aislada y sin sesión.
    pub auxiliary: bool,
    /// El bot puede editar ficheros en `cwd` y ejecutar las órdenes de desarrollo habituales
    /// sin pedir aprobación (bot `dev` en el worktree de su tarea). Nunca abre `git push`
    /// ni merges: eso va por las herramientas de omaBOT.
    pub write_access: bool,
    /// El puente del daemon decide Bash y las ediciones en el worktree de tarea.
    pub managed_developer_permissions: bool,
    /// Variables de entorno extra para el proceso del motor. El daemon pone aquí, en el
    /// worktree de una tarea, la configuración de git endurecida (#339): sin hooks,
    /// fsmonitor ni filtros del repositorio. Los motores HTTP la ignoran.
    pub env: Vec<(String, String)>,
    /// Herramientas permitidas de antemano por las reglas `allow` del bot que se traducen 1:1
    /// (#69, ya en la sintaxis de Claude Code: `Bash(cargo test)`, `Edit(./src/main.rs)`,
    /// `WebFetch(domain:docs.rs)`). Solo las usa Claude Code (`--allowedTools`).
    pub allowed_tools: Vec<String>,
    /// Reglas `deny` y `ask` del bot en la sintaxis de Claude Code (#69): van en
    /// `--disallowedTools` y en la lista `ask` de `--settings`, para que ganen también a lo
    /// permitido de antemano (órdenes de desarrollo, `acceptEdits`).
    pub denied_tools: Vec<String>,
    pub ask_tools: Vec<String>,
    /// Skills activas del bot para los motores que las cargan de forma nativa
    /// ([`Engine::native_skills`], #190): una carpeta con `.claude/skills/<nombre>/SKILL.md`,
    /// copia saneada de la biblioteca que el daemon prepara para este turno. Claude Code la
    /// recibe con `--add-dir`. Los demás motores la ignoran (el daemon les pone el índice en
    /// el prompt de sistema).
    pub skills_dir: Option<PathBuf>,
    /// Esfuerzo de razonamiento del turno (#370): uno de [`EFFORT_LEVELS`]. Cada motor lo
    /// traduce a lo suyo ([`Engine::supports_effort`]); los que no lo admiten lo ignoran y el
    /// daemon avisa.
    pub effort: Option<String>,
    /// Tope de gasto por llamada; solo se entrega a motores que lo aplican.
    pub max_cost_micros: Option<u64>,
}

/// Niveles de esfuerzo de razonamiento (#370), de menos a más. Son los de Claude Code; los
/// motores que tienen menos niveles usan el más cercano por abajo.
/// [`EngineEvent::Notice`]: el motor ha seguido sin el esfuerzo de razonamiento pedido.
pub const EFFORT_IGNORED: &str = "engine_effort_ignored";

pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// ¿Es `level` un nivel de esfuerzo válido?
pub fn valid_effort(level: &str) -> bool {
    EFFORT_LEVELS.contains(&level)
}

/// `level` en un motor que solo llega hasta `high` (OpenAI, Grok): `xhigh` y `max` se quedan
/// en `high`. `None` si `level` no es válido.
pub(crate) fn effort_up_to_high(level: &str) -> Option<&'static str> {
    match level {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" | "xhigh" | "max" => Some("high"),
        _ => None,
    }
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turn")
            .field("prompt", &self.prompt)
            .field("system_prompt", &self.system_prompt)
            .field("session_id", &self.session_id)
            .field("cwd", &self.cwd)
            .field("mcp_servers", &self.mcp_servers)
            .field("approval_server", &self.approval_server)
            .field("mcp_grants", &self.mcp_grants)
            .field("attachments", &self.attachments)
            .field("read_only", &self.read_only)
            .field("write_access", &self.write_access)
            // Solo los nombres: los valores pueden ser secretos del bot.
            .field("env", &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field("allowed_tools", &self.allowed_tools)
            .field("denied_tools", &self.denied_tools)
            .field("ask_tools", &self.ask_tools)
            .field("skills_dir", &self.skills_dir)
            .field("effort", &self.effort)
            .field("max_cost_micros", &self.max_cost_micros)
            .finish()
    }
}

/// Tamaño máximo (bytes) del resultado de una herramienta en [`EngineEvent::ToolResult`].
pub const MAX_TOOL_OUTPUT: usize = 8 * 1024;

/// Recorta la salida de una herramienta a [`MAX_TOOL_OUTPUT`] en un límite de carácter.
pub fn clip_tool_output(s: &str) -> String {
    if s.len() <= MAX_TOOL_OUTPUT {
        return s.to_owned();
    }
    let mut cut = MAX_TOOL_OUTPUT;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &s[..cut])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    /// El motor ha abierto (o reanudado) una sesión; conviene guardarla para el siguiente turno.
    SessionStarted { session_id: String },
    /// Trozo de texto de la respuesta.
    Delta(String),
    /// El motor usa una herramienta. `detail` es un resumen corto para mostrar.
    ToolUse { tool: String, detail: String },
    /// Inicio de llamada MCP con identidad de correlación no visible para la persona. `tool`
    /// solo existe si el servidor coincide con uno configurado por omaBOT y el nombre coincide
    /// con una herramienta autorizada para ese turno.
    McpToolStarted {
        correlation_id: Option<McpCorrelationId>,
        tool: Option<String>,
    },
    /// Fin MCP estructurado. El daemon no interpreta texto libre del servidor como diagnóstico.
    McpToolFinished {
        correlation_id: Option<McpCorrelationId>,
        status: McpCallStatus,
    },
    /// Qué herramienta de un servidor de la persona acaba de bloquear el motor (#1768), si sus
    /// nombres son seguros. Llega justo antes de su [`EngineEvent::McpToolFinished`].
    McpToolBlocked(McpToolRef),
    /// El motor ha escrito o actualizado su plan del turno (#363): la lista entera de pasos,
    /// como el `TodoWrite` de Claude Code. Llega además del [`EngineEvent::ToolUse`].
    Plan(Vec<PlanItem>),
    /// Resultado de una herramienta usada antes en el turno (si el motor lo da). `output`
    /// llega recortado a [`MAX_TOOL_OUTPUT`] (salvo en ACP, entero) y **sin redactar**: el
    /// daemon lo redacta y lo recorta después.
    ToolResult {
        /// Identificador de la llamada en el motor, si lo da: el mismo con el que pide permiso.
        id: Option<String>,
        tool: String,
        output: String,
        is_error: bool,
    },
    /// El proveedor ha limitado la frecuencia de peticiones y el motor espera para reintentar
    /// solo (#39). `retry_in_ms` es la espera prevista, si la hay; `None` si no va a reintentar.
    RateLimited {
        retry_in_ms: Option<u64>,
        detail: String,
    },
    /// Se ha agotado el límite de uso de la suscripción o la cuota de la cuenta (#39): no es
    /// un fallo del trabajo. Va justo antes del [`EngineEvent::Error`] final, para que el
    /// daemon espere al reinicio (`resets_at_ms`, en ms desde la época Unix, si se conoce) y
    /// retome el turno en la misma sesión en vez de darlo por fallido.
    UsageLimited {
        resets_at_ms: Option<u64>,
        detail: String,
    },
    /// Aviso del motor para la actividad del turno (no es una herramienta ni tiene efectos):
    /// p. ej. [`EFFORT_IGNORED`] si el servidor no admitió el esfuerzo de razonamiento.
    Notice { kind: String, detail: String },
    /// Uso de tokens y coste que informa el motor (#38). Va antes del final del turno (o de
    /// cada `result`, si el turno se dirige y hay varios): el daemon apunta cada uno.
    Usage(TurnUsage),
    /// Fin correcto. `text` es la concatenación de todos los `Delta`.
    Done {
        text: String,
        session_id: Option<String>,
    },
    /// Fin con error.
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpCallStatus {
    Completed,
    Failed,
    /// El propio motor la ha rechazado porque pedía permiso y no puede preguntar. No llegó al
    /// servidor.
    Blocked,
    Unknown,
}

/// Identidad interna para emparejar el inicio y cierre MCP. `Debug` nunca muestra el valor
/// que llegó del proceso Codex.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct McpCorrelationId(String);

impl McpCorrelationId {
    /// Construye una identidad a partir del `item.id` de Codex.
    pub fn from_engine_id(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Valor interno para correlacionar el evento en el daemon.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for McpCorrelationId {
    fn from(id: &str) -> Self {
        Self::from_engine_id(id)
    }
}

impl From<String> for McpCorrelationId {
    fn from(id: String) -> Self {
        Self::from_engine_id(id)
    }
}

impl fmt::Debug for McpCorrelationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("McpCorrelationId([redactado])")
    }
}

/// Paso del plan de un turno (#363). `status`: `pending`, `in_progress` o `completed`, tal
/// cual lo da el motor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub text: String,
    pub status: String,
}

/// Contador que puede sobrevivir a una llamada del motor. El daemon conserva
/// esta referencia junto con el gasto, sin exponer la sesión a los clientes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCost {
    pub session_id: String,
    pub total_micros: u64,
    pub resumed: bool,
}

/// Uso que informa un motor al acabar una llamada (#38). Los motores que no informan de algo
/// lo dejan en cero o en `None`: omaBOT **nunca** inventa precios.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnUsage {
    /// Modelo real que contestó, si el motor lo dice.
    pub model: Option<String>,
    /// Tokens de entrada **sin** los leídos de la caché.
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Tokens de entrada leídos de la caché del prompt.
    pub cache_read_tokens: u64,
    /// Tokens de entrada escritos en la caché del prompt.
    pub cache_write_tokens: u64,
    /// Coste en millonésimas de dólar, solo si el motor lo informa (Claude Code:
    /// `total_cost_usd`). `None`: desconocido, que no es gratis.
    pub cost_micros: Option<u64>,
    /// Referencia para descontar el coste restaurado de la sesión (#606).
    pub session_cost: Option<SessionCost>,
    /// Tokens que ocupa ahora la conversación en el contexto del modelo, si se sabe.
    pub context_tokens: Option<u64>,
    /// Tamaño de la ventana de contexto del modelo, si el motor lo dice.
    pub context_window: Option<u64>,
}

/// Aún falta contrastar los formatos con tres turnos reales reanudados de
/// versiones identificadas de Claude y Codex exec.
/// Véase la tabla de campos y modos en `docs/nucleo.md`.
pub fn usage_scope_unverified(engine: &str) -> bool {
    matches!(engine, ENGINE_CLAUDE | ENGINE_CODEX)
}

impl TurnUsage {
    /// ¿No trae nada que apuntar?
    pub fn is_empty(&self) -> bool {
        self.input_tokens == 0
            && self.output_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_write_tokens == 0
            && self.cost_micros.is_none()
            && self.session_cost.is_none()
            && self.context_tokens.is_none()
    }
}

/// Dólares (`f64` del JSON de un motor) a millonésimas, si es un número válido y no negativo.
pub fn usd_to_micros(usd: f64) -> Option<u64> {
    (usd.is_finite() && usd >= 0.0).then(|| (usd * 1_000_000.0).round() as u64)
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("no se pudo lanzar el motor: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("motor no disponible: {0}")]
    Unavailable(String),
    #[error("configuración de motor inválida: {0}")]
    InvalidConfig(String),
}

/// Flujo de eventos de un turno.
pub struct EngineStream {
    native_edit_pid: Option<u32>,
    rx: mpsc::Receiver<EngineEvent>,
    /// Se cierra cuando la tarea del motor termina (en los de proceso, tras la limpieza). `None` en los motores sin nada que esperar.
    exited: Option<oneshot::Receiver<()>>,
    /// Para meter mensajes en el turno en curso (#357), si el motor sabe.
    steer: Option<Steerer>,
}

/// Mensaje de la persona para el turno en curso (#357). El motor contesta por `ack` si lo ha
/// metido en el turno (`true`) o si ya no puede (`false`: el turno está acabando).
#[derive(Debug)]
pub struct SteerRequest {
    pub text: String,
    pub ack: oneshot::Sender<bool>,
}

/// Mete mensajes en un turno en curso (#357). Lo da [`EngineStream::steerer`] en los motores
/// que lo admiten (Claude Code, Codex por app-server, el motor de pruebas).
#[derive(Debug, Clone)]
pub struct Steerer(mpsc::Sender<SteerRequest>);

impl Steerer {
    /// Mete `text` en el turno. Devuelve si el motor lo ha aceptado; si no (turno acabando o
    /// acabado), quien lo envía tiene que encolarlo.
    pub async fn steer(&self, text: String) -> bool {
        match self.submit_steer(text).await {
            Ok(ack) => ack.await.unwrap_or(false),
            Err(_) => false,
        }
    }

    /// Separa el traspaso al motor de su confirmación. Un acuse perdido no
    /// equivale a un rechazo explícito.
    pub async fn submit_steer(
        &self,
        text: String,
    ) -> Result<oneshot::Receiver<bool>, mpsc::error::SendError<SteerRequest>> {
        let (ack, rx) = oneshot::channel();
        self.0.send(SteerRequest { text, ack }).await?;
        Ok(rx)
    }

    /// Para quien registra el acuse antes de entregar la indicación al motor.
    pub async fn submit_steer_request(
        &self,
        mut request: SteerRequest,
    ) -> Result<(), mpsc::error::SendError<SteerRequest>> {
        let reservation = tokio::select! {
            biased;
            _ = request.ack.closed() => return Err(mpsc::error::SendError(request)),
            reservation = self.0.reserve() => reservation,
        };
        let Ok(reservation) = reservation else {
            return Err(mpsc::error::SendError(request));
        };
        reservation.send(request);
        Ok(())
    }
}

/// Lo guarda la tarea del motor mientras vive; al soltarlo, [`EngineStream::cancel`] vuelve.
pub(crate) struct ExitGuard(#[allow(dead_code)] oneshot::Sender<()>);

impl EngineStream {
    /// Crea un par emisor/stream. El emisor lo usa la tarea del motor.
    pub fn channel() -> (mpsc::Sender<EngineEvent>, EngineStream) {
        let (tx, rx) = mpsc::channel(64);
        (
            tx,
            EngineStream {
                native_edit_pid: None,
                rx,
                exited: None,
                steer: None,
            },
        )
    }

    /// PID lanzado por el adaptador que abre directamente los ficheros de Edit/Write.
    /// No prueba por sí solo ni la identidad del proceso vivo ni que haya scope.
    pub fn native_edit_pid(&self) -> Option<u32> {
        self.native_edit_pid
    }

    /// Para los motores que admiten dirigir el turno (#357): devuelve por dónde llegan los
    /// mensajes. Cada uno se contesta por su `ack`; los que queden sin leer al soltar el
    /// receptor cuentan como rechazados.
    pub fn steering(&mut self) -> mpsc::Receiver<SteerRequest> {
        let (tx, rx) = mpsc::channel(8);
        self.steer = Some(Steerer(tx));
        rx
    }

    /// Por dónde meter mensajes en este turno, si el motor sabe.
    pub fn steerer(&self) -> Option<Steerer> {
        self.steer.clone()
    }

    /// Para los motores con tarea propia: [`EngineStream::cancel`] esperará a que se suelte
    /// el guardián devuelto.
    pub(crate) fn exit_guard(&mut self) -> ExitGuard {
        let (tx, rx) = oneshot::channel();
        self.exited = Some(rx);
        ExitGuard(tx)
    }

    /// Cancela el turno y espera a que el motor termine de limpiar sus procesos.
    pub async fn cancel(self) {
        let EngineStream { rx, exited, .. } = self;
        drop(rx);
        if let Some(exited) = exited {
            let _ = exited.await;
        }
    }

    /// Siguiente evento, o `None` cuando el motor ha terminado.
    pub async fn next(&mut self) -> Option<EngineEvent> {
        self.rx.recv().await
    }
}

/// Un motor capaz de ejecutar turnos. Es *dyn-compatible* para poder elegirlo por bot.
pub trait Engine: Send + Sync {
    /// Nombre estable (`fake`, `claude`…): se guarda en la sesión del motor.
    fn name(&self) -> &'static str;

    fn turn_transport(&self) -> Option<std::sync::Arc<tokio::sync::Semaphore>> {
        None
    }

    /// ¿Pregunta este motor sus permisos a omaBOT en el turno con este prompt (#70)? Si es
    /// así, el daemon le pasa el servidor MCP con la herramienta de permisos
    /// ([`McpServer::permission_prompt_tool`]) aunque el bot no tenga otras herramientas.
    fn permission_bridge(&self, _prompt: &str) -> bool {
        false
    }

    /// ¿Pregunta los permisos el adaptador y no el agente (#189)? Entonces el puente va aparte,
    /// en [`Turn::approval_server`], y los servidores que recibe el agente no lo llevan: su
    /// credencial no sirve para pedir permisos.
    fn private_approvals(&self) -> bool {
        false
    }

    /// Si el puente trae directamente los argumentos nativos de la herramienta.
    /// No vale para adaptadores que reconstruyen la entrada a partir de una descripción
    /// o de la primera ubicación de una petición con varias.
    fn permission_inputs_are_native(&self) -> bool {
        false
    }

    /// Si el motor puede recibir un tope de coste y reportar el coste observado.
    fn cost_limit(&self) -> bool {
        false
    }

    /// ¿Puede este motor garantizar un turno de solo lectura ([`Turn::read_only`])? Si no, el
    /// daemon no le lanza rondas (#219). Por defecto, no.
    fn read_only(&self) -> bool {
        false
    }

    /// ¿Es un motor de texto sin acceso a herramientas ni ficheros locales por sí mismo?
    fn tool_free(&self) -> bool {
        false
    }

    /// ¿Aplica este motor las reglas de permisos del bot (#69: `allowed_tools`, `denied_tools`
    /// y `ask_tools`) y pregunta lo demás por el puente? Un bot con reglas solo pasa a un motor
    /// de respaldo (#40) que diga que sí: si no, el respaldo se saltaría sus `deny`. Por
    /// defecto, no.
    fn enforces_permission_rules(&self) -> bool {
        false
    }

    /// ¿Carga este motor skills `SKILL.md` de [`Turn::skills_dir`] por su cuenta (#190)? Si
    /// no, el daemon le pone el índice de skills en el prompt de sistema. Por defecto, no.
    fn native_skills(&self) -> bool {
        false
    }

    /// ¿Aplica este motor [`Turn::effort`] (#370)? Si no, el daemon avisa de que lo ignora.
    /// Por defecto, no.
    fn supports_effort(&self) -> bool {
        false
    }

    /// Carpeta de configuración aislada de la CLI, si el daemon la ha configurado.
    fn config_home(&self) -> Option<&std::path::Path> {
        None
    }

    /// ¿Se pueden permitir de antemano estas herramientas MCP de la persona
    /// (`mcp__servidor__herramienta`) en un turno como este (#1768)? `None` si el motor no fija
    /// así los permisos: o los pregunta por el puente o no los admite. Con `fresh` no vale una
    /// respuesta guardada.
    fn check_mcp_tools<'a>(
        &'a self,
        _turn: &'a Turn,
        _wanted: &'a [String],
        _fresh: bool,
    ) -> Option<BoxFuture<'a, Result<McpCheck, String>>> {
        None
    }

    /// Arranca un turno y devuelve su flujo de eventos.
    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>>;

    /// Orden para seguir la sesión en una terminal interactiva (#313), sin secretos en
    /// `argv`. `Err` con el motivo si este motor no sabe hacerlo (ver [`supports_terminal`]).
    fn terminal_command(&self, _session: &TerminalSession) -> Result<TerminalCommand, String> {
        Err(format!(
            "el motor {} no puede abrir su sesión en una terminal (sí: {})",
            self.name(),
            TERMINAL_ENGINES
                .iter()
                .filter(|e| **e != ENGINE_FAKE)
                .copied()
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }

    /// Sesión que el motor ha guardado para `cwd` desde `since`, si sabe averiguarlo (Claude
    /// Code, por sus transcripciones). Sirve para no perder la conversación si la persona
    /// abrió otra sesión en la terminal.
    fn latest_session(
        &self,
        _cwd: &std::path::Path,
        _since: std::time::SystemTime,
    ) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;

    #[test]
    fn mcp_event_debug_redacts_correlation_ids() {
        let sentinel = concat!("MCP-ID-", "PRIVATE-", "SENTINEL");
        let started = EngineEvent::McpToolStarted {
            correlation_id: Some(McpCorrelationId::from_engine_id(sentinel)),
            tool: Some("read_file".into()),
        };
        let finished = EngineEvent::McpToolFinished {
            correlation_id: Some(McpCorrelationId::from_engine_id(sentinel)),
            status: McpCallStatus::Failed,
        };

        for event in [started, finished] {
            for shown in [format!("{event:?}"), format!("{event:#?}")] {
                assert!(!shown.contains(sentinel), "{shown}");
                assert!(shown.contains("[redactado]"), "{shown}");
            }
        }
    }

    #[test]
    fn turn_debug_shows_env_names_but_never_values() {
        // Valor ficticio, partido para que ningún escáner lo tome por uno real.
        let value = concat!("valor-de-", "prueba-", "1234567");
        let turn = Turn {
            prompt: "hola".into(),
            env: vec![("NOTION_TOKEN".into(), value.into())],
            ..Default::default()
        };
        let shown = format!("{turn:?}");
        assert!(shown.contains("NOTION_TOKEN"), "{shown}");
        assert!(!shown.contains(value), "{shown}");
    }
}
