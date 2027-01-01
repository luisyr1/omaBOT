//! Motor de Codex por `codex app-server` (JSON-RPC 2.0 por stdio), experimental (#369).
//!
//! Es opcional (`codex-app`): el motor `codex` de siempre (`codex exec --json`) sigue siendo el
//! normal y el de respaldo. Implementación propia a partir del esquema que publica la propia
//! CLI (`codex app-server generate-json-schema`, comprobado con codex-cli 0.172); no se copia
//! código de ningún cliente.
//!
//! Cada turno lanza `codex app-server`, se presenta (`initialize` e `initialized`), abre el hilo
//! (`thread/start`, o `thread/resume` con la sesión que el bot ya tenía en ese canal; si el
//! hilo ya no existe, uno nuevo), envía el prompt (`turn/start`) y traduce las notificaciones
//! hasta `turn/completed`:
//!
//! - `item/agentMessage/delta` → [`EngineEvent::Delta`]; los mensajes que llegan enteros en
//!   `item/completed` sin trozos previos, también. Entre dos mensajes, un salto de párrafo.
//! - `item/started` y `item/completed` de órdenes, parches, MCP y búsquedas →
//!   [`EngineEvent::ToolUse`] y [`EngineEvent::ToolResult`] (la salida de las órdenes).
//! - `thread/tokenUsage/updated` → [`EngineEvent::Usage`] al final (#38): lo gastado en el
//!   turno (diferencia del total del hilo), con la caché aparte y la ventana de contexto.
//! - `turn/completed`: `completed` → [`EngineEvent::Done`]; `interrupted` o `failed` → error
//!   (con [`EngineEvent::UsageLimited`] delante si es el límite de la suscripción, #39).
//!
//! **Permisos de verdad** (#70): las peticiones `item/commandExecution/requestApproval` y
//! `item/fileChange/requestApproval` van por la herramienta `approval_prompt` del daemon, la
//! misma de Claude Code y ACP: una orden como `Bash` con su `command`; un parche, un `Edit` por
//! fichero (todos tienen que estar permitidos). Así valen el suelo de seguridad, las reglas del
//! bot, las concesiones «para esta sesión» y la caducidad. Se contesta `accept` o `decline`
//! (nunca `acceptForSession`: lo que dura más lo recuerda omaBOT). Sin puente, `decline`. Las
//! peticiones de permisos extra (`item/permissions/requestApproval`) no conceden nada. Las
//! peticiones se atienden en paralelo con el resto del turno.
//!
//! **Herramientas MCP de la persona** (#1768): Codex pide permiso con
//! `mcpServer/elicitation/request` y `_meta.codex_approval_kind = "mcp_tool_call"` (comprobado
//! con codex-cli 0.177.1). Va al puente como `mcp__servidor__herramienta` si coincide con la
//! llamada que Codex acaba de anunciar. Cualquier otra consulta de un servidor se rechaza.
//!
//! **Escrituras siempre por el puente** (por defecto, `strict_writes`): el esquema del
//! app-server no permite excluir rutas de las escribibles (`writableRoots` solo añade), así que
//! con `workspace-write` Codex editaría sin preguntar los ficheros protegidos del worktree
//! (#343: `AGENTS.md`, `.omabot/`, los flujos de CI, los hooks de git, los `.env`…). Por eso el
//! sandbox va en `read-only` y la política en `on-request`: el sistema operativo impide toda
//! escritura que no haya pasado antes por una aprobación (un parche o una orden con permisos
//! elevados), y toda aprobación pasa por el puente, el suelo de seguridad y las reglas del
//! bot. Con eso sí aplica las reglas ([`Engine::enforces_permission_rules`]). El precio: cada
//! edición y cada orden que escribe (compilar, tests) se pregunta, salvo que la cubra una
//! regla `allow` del bot o una concesión «para esta sesión». `strict_writes = false` vuelve al
//! sandbox configurado, sin esa garantía.
//!
//! **Dirigir** (#357): un mensaje de la persona durante el turno va con `turn/steer`.
//! **Cancelar**: `turn/interrupt`, una espera corta a que el turno se cierre y, después, se
//! cierra stdin y se termina el grupo de procesos (SIGTERM y SIGKILL tras [`KILL_GRACE`]).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::codex::{CodexApprovalPolicy, CodexSandbox};
use crate::environment::{engine_command, extend_engine_env};
use crate::process::{Execution, KILL_GRACE};
use crate::{
    BoxFuture, ENGINE_CODEX_APP, Engine, EngineError, EngineEvent, EngineStream, McpServer,
    SteerRequest, Turn, TurnUsage,
};

/// Lo más que se espera una decisión de permiso. El daemon deniega antes, al caducar la
/// pregunta (`OMABOT_ENGINE_APPROVAL_S`).
const PERMISSION_WAIT: Duration = Duration::from_secs(3600);
/// Lo que se espera a que el turno se cierre tras `turn/interrupt`.
const INTERRUPT_WAIT: Duration = Duration::from_millis(1000);
/// Lo que se espera a que el servidor salga solo al cerrar stdin.
const EXIT_WAIT: Duration = Duration::from_millis(500);
/// Lo que se espera cada respuesta del arranque (presentación y hilo).
const STARTUP_WAIT: Duration = Duration::from_secs(60);
/// Llamadas MCP en curso que se recuerdan a la vez.
const MAX_MCP_CALLS: usize = 64;
/// Tope del texto de un turno.
const MAX_TEXT: usize = 4 * 1024 * 1024;

const ID_INIT: u64 = 1;
const ID_THREAD: u64 = 2;
const ID_THREAD_NEW: u64 = 3;
const ID_TURN: u64 = 4;
const ID_INTERRUPT: u64 = 5;
/// Los `turn/steer` usan identificadores a partir de aquí.
const ID_STEER: u64 = 100;

type Reply<T> = Result<T, String>;

/// Configuración del motor `codex-app` (opciones extra de la ficha del bot).
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodexAppConfig {
    pub program: std::path::PathBuf,
    pub model: Option<String>,
    pub sandbox: CodexSandbox,
    /// Política de aprobación de Codex. Por defecto `on-request`: lo que el sandbox no deja,
    /// Codex lo pide y la petición llega a omaBOT. `on-failure` no existe en el app-server y
    /// se trata como `on-request`.
    pub approval_policy: CodexApprovalPolicy,
    /// Toda escritura pasa por una aprobación (sandbox `read-only`; ver el módulo). Por
    /// defecto, sí.
    pub strict_writes: bool,
    /// Carpeta de configuración propia del bot (`CODEX_HOME`, #372). La pone el daemon.
    #[serde(skip)]
    pub home: Option<std::path::PathBuf>,
}

impl Default for CodexAppConfig {
    fn default() -> Self {
        Self {
            program: std::path::PathBuf::from("codex"),
            model: None,
            sandbox: CodexSandbox::default(),
            approval_policy: CodexApprovalPolicy::OnRequest,
            strict_writes: true,
            home: None,
        }
    }
}

/// Motor de Codex por app-server. Ver el módulo.
#[derive(Debug, Clone, Default)]
pub struct CodexAppEngine {
    pub config: CodexAppConfig,
}

impl CodexAppEngine {
    pub fn new(config: CodexAppConfig) -> Self {
        Self { config }
    }

    /// `codex app-server` con los `-c` del turno. Sin secretos en `argv`: el entorno de los
    /// servidores MCP va en el del proceso y Codex lo reenvía (`env_vars`).
    fn command(&self, turn: &Turn) -> Result<Command, EngineError> {
        let mut command = engine_command(&self.config.program, self.name(), &[])?;
        command.arg("app-server");
        command.args([
            "-c",
            "sandbox_workspace_write.writable_roots=[]",
            "-c",
            "sandbox_workspace_write.network_access=false",
        ]);
        for server in &turn.mcp_servers {
            for o in server.codex_overrides() {
                command.args(["-c", &o]);
            }
            extend_engine_env(&mut command, &server.env);
        }
        extend_engine_env(&mut command, &turn.env);
        if let Some(home) = &self.config.home {
            command.env("CODEX_HOME", home);
        }
        Ok(command)
    }

    fn sandbox(&self, turn: &Turn) -> &'static str {
        if turn.read_only {
            // Ronda (#219): solo lectura, sea cual sea el configurado.
            "read-only"
        } else if self.config.strict_writes {
            // Nada se escribe sin una aprobación que pase por el puente.
            "read-only"
        } else {
            match self.config.sandbox {
                CodexSandbox::ReadOnly => "read-only",
                CodexSandbox::WorkspaceWrite => "workspace-write",
                CodexSandbox::DangerFullAccess => "danger-full-access",
            }
        }
    }

    fn approval_policy(&self, turn: &Turn) -> &'static str {
        if turn.read_only {
            // En una ronda no se pregunta nada: lo que no está permitido, no se hace.
            return "never";
        }
        match self.config.approval_policy {
            CodexApprovalPolicy::Never => "never",
            CodexApprovalPolicy::Untrusted => "untrusted",
            CodexApprovalPolicy::OnRequest | CodexApprovalPolicy::OnFailure => "on-request",
        }
    }

    /// Parámetros comunes de `thread/start` y `thread/resume`.
    fn thread_params(&self, turn: &Turn, cwd: &str) -> Value {
        let mut params = json!({
            "cwd": cwd,
            "sandbox": self.sandbox(turn),
            "approvalPolicy": self.approval_policy(turn),
            // Las aprobaciones, a omaBOT: nunca al revisor automático de Codex
            // (`auto_review`/`guardian_subagent`), aunque lo diga `~/.codex/config.toml`.
            "approvalsReviewer": "user",
        });
        if let Some(model) = &self.config.model {
            params["model"] = model.clone().into();
        }
        if let Some(system) = &turn.system_prompt {
            params["developerInstructions"] = system.clone().into();
        }
        params
    }

    /// Entrada de `turn/start`: el texto (con los adjuntos por ruta) y las imágenes.
    fn input(turn: &Turn) -> Value {
        let text = crate::prompt_with_attachments(&turn.prompt, &turn.attachments, true);
        let mut input = vec![json!({"type": "text", "text": text})];
        for a in turn.attachments.iter().filter(|a| a.is_vision_image()) {
            input.push(json!({"type": "localImage", "path": a.path}));
        }
        Value::Array(input)
    }
}

impl Engine for CodexAppEngine {
    fn name(&self) -> &'static str {
        ENGINE_CODEX_APP
    }

    fn read_only(&self) -> bool {
        true
    }

    fn supports_effort(&self) -> bool {
        true
    }

    /// Con `strict_writes`, toda escritura llega como petición de aprobación y el puente aplica
    /// las reglas del bot (y, sin puente, se rechaza).
    fn enforces_permission_rules(&self) -> bool {
        self.config.strict_writes
    }

    /// Siempre: Codex puede pedir permiso en cualquier turno.
    fn permission_bridge(&self, _prompt: &str) -> bool {
        true
    }

    /// Los hilos del app-server son sesiones de Codex: se retoman con `codex resume <id>`.
    fn terminal_command(
        &self,
        session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        crate::CodexEngine::new(crate::CodexConfig {
            program: self.config.program.clone(),
            model: self.config.model.clone(),
            home: self.config.home.clone(),
            ..Default::default()
        })
        .terminal_args(session)
    }

    fn config_home(&self) -> Option<&std::path::Path> {
        self.config.home.as_deref()
    }

    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            let cwd = match turn.cwd.clone() {
                Some(cwd) => cwd,
                None => std::env::current_dir()?,
            };
            let cwd = cwd
                .is_absolute()
                .then(|| cwd.to_str().map(str::to_owned))
                .flatten()
                .ok_or_else(|| {
                    EngineError::InvalidConfig(
                        "codex app-server requiere un directorio de trabajo absoluto en UTF-8"
                            .into(),
                    )
                })?;
            let bridge = turn.mcp_servers.iter().find_map(|s| {
                s.permission_prompt_tool.clone().map(|tool| {
                    Arc::new(Bridge {
                        server: s.clone(),
                        tool,
                    })
                })
            });
            let own_servers = turn.mcp_servers.iter().map(|s| s.name.clone()).collect();
            let plan = Plan {
                thread: self.thread_params(&turn, &cwd),
                resume: turn.session_id.clone(),
                input: Self::input(&turn),
                effort: turn.effort.as_deref().and_then(crate::codex::codex_effort),
                cwd: cwd.clone(),
                bridge,
                strict: self.config.strict_writes || turn.read_only,
            };

            let (mut command, execution) =
                Execution::prepare_engine(self.command(&turn)?, &turn, true).await?;
            command
                .current_dir(&cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let (mut child, mut group) = execution.spawn(command).map_err(|e| {
                EngineError::Unavailable(format!("no se pudo iniciar codex app-server: {e}"))
            })?;
            let missing = || EngineError::Unavailable("codex app-server no tiene tuberías".into());
            let mut io = Rpc {
                input: Some(child.stdin.take().ok_or_else(missing)?),
                lines: BufReader::new(child.stdout.take().ok_or_else(missing)?).lines(),
            };
            let stderr = child.stderr.take().ok_or_else(missing)?;
            let stderr = tokio::spawn(crate::cli::stderr_tail(stderr));

            let (tx, mut stream) = EngineStream::channel();
            let exited = stream.exit_guard();
            let steering = stream.steering();
            tokio::spawn(async move {
                let _exited = exited;
                group.observe_scope(&child).await;
                let mut state = State::new(steering);
                state.own_servers = own_servers;
                let result = tokio::select! {
                    biased;
                    () = tx.closed() => Err(Ending::Cancelled),
                    result = run(&mut io, &plan, &tx, &mut state) => result,
                };
                state.close_steering();
                // Cancelado (o fallido) a mitad de turno: se interrumpe con el protocolo antes
                // de matar nada.
                if result.is_err()
                    && let (Some(thread), Some(turn)) = (&state.thread, &state.turn)
                {
                    let request = json!({
                        "jsonrpc": "2.0", "id": ID_INTERRUPT, "method": "turn/interrupt",
                        "params": {"threadId": thread, "turnId": turn},
                    });
                    let _ = timeout(INTERRUPT_WAIT, async {
                        if io.send(&request).await.is_ok() {
                            io.until_turn_closed(turn).await;
                        }
                    })
                    .await;
                }
                // Cierre limpio: sin stdin, el servidor sale solo. Después se termina lo que
                // quede del grupo (servidores MCP que hubiera lanzado), si queda algo.
                drop(io.input.take());
                let _ = timeout(EXIT_WAIT, child.wait()).await;
                group.terminate(&mut child, KILL_GRACE).await;
                let events = match result {
                    Ok(events) => events,
                    Err(Ending::Cancelled) => return,
                    Err(Ending::Failed(reason)) => {
                        let tail = stderr.await.unwrap_or_default();
                        let tail: String = tail.trim().chars().rev().take(1000).collect();
                        let tail: String = tail.chars().rev().collect();
                        crate::limits::error_events(if tail.is_empty() {
                            format!("codex app-server: {reason}")
                        } else {
                            format!("codex app-server: {reason}: {tail}")
                        })
                    }
                    Err(Ending::Turn(events)) => events,
                };
                for event in events {
                    let _ = tx.send(event).await;
                }
            });
            Ok(stream)
        })
    }
}

/// Lo que necesita un turno para abrir el hilo y empezar.
struct Plan {
    thread: Value,
    resume: Option<String>,
    input: Value,
    /// Esfuerzo de razonamiento del turno (#370), ya en los niveles de Codex.
    effort: Option<&'static str>,
    cwd: String,
    bridge: Option<Arc<Bridge>>,
    /// Con `strict_writes` (o en una ronda), el hilo tiene que quedar en solo lectura.
    strict: bool,
}

/// Parámetros de `turn/start`: el hilo, la entrada y, si lo hay, el esfuerzo (#370).
fn turn_start_params(thread: &str, plan: &Plan) -> Value {
    let mut params = json!({"threadId": thread, "input": plan.input});
    if let Some(effort) = plan.effort {
        params["effort"] = effort.into();
    }
    params
}

/// Cómo acaba un turno que no es un `Done`.
enum Ending {
    /// El consumidor soltó el flujo.
    Cancelled,
    /// Fallo del protocolo o del proceso (se le añade la cola de stderr).
    Failed(String),
    /// El turno terminó mal según Codex: eventos finales ya hechos.
    Turn(Vec<EngineEvent>),
}

impl From<String> for Ending {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

/// Permisos por la herramienta `approval_prompt` del daemon.
struct Bridge {
    server: McpServer,
    tool: String,
}

impl Bridge {
    /// ¿Permite omaBOT usar `tool_name` con `input`?
    async fn allows(&self, tool_name: &str, input: Value, id: &str) -> bool {
        let args = json!({"tool_name": tool_name, "input": input, "tool_use_id": id});
        let Ok(out) = crate::mcp::call_tool(&self.server, &self.tool, args, PERMISSION_WAIT)
            .await
            .map_err(|e| tracing::warn!("permiso de Codex sin respuesta del daemon: {e}"))
        else {
            return false;
        };
        serde_json::from_str::<Value>(&out.text)
            .is_ok_and(|decision| decision["behavior"] == "allow")
    }
}

/// Qué preguntar al puente por una petición de aprobación de Codex: `(herramienta, entrada)`
/// en los nombres de Claude Code, para que las reglas, el resumen y el suelo de seguridad
/// funcionen igual. Todas tienen que estar permitidas.
pub fn approval_asks(
    method: &str,
    params: &Value,
    command: Option<&str>,
    paths: &[String],
    cwd: &str,
) -> Vec<(String, Value)> {
    let absolute = |p: &str| {
        let path = Path::new(p);
        if path.is_absolute() {
            p.to_owned()
        } else {
            Path::new(cwd).join(path).to_string_lossy().into_owned()
        }
    };
    match method {
        "item/commandExecution/requestApproval" => {
            let command = params["command"].as_str().or(command).unwrap_or_default();
            let mut input = json!({"command": command});
            if let Some(dir) = params["cwd"].as_str() {
                input["cwd"] = dir.into();
            }
            if let Some(reason) = params["reason"].as_str() {
                input["description"] = clean(reason, 300).into();
            }
            vec![("Bash".to_owned(), input)]
        }
        "item/fileChange/requestApproval" => {
            if let Some(root) = params["grantRoot"].as_str() {
                return vec![("Edit".to_owned(), json!({"file_path": absolute(root)}))];
            }
            if paths.is_empty() {
                return vec![("Edit".to_owned(), json!({}))];
            }
            paths
                .iter()
                .map(|p| ("Edit".to_owned(), json!({"file_path": absolute(p)})))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Sin caracteres de control y como mucho `max` caracteres.
fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Tokens de un `TokenUsageBreakdown` de Codex.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tokens {
    input: u64,
    cached: u64,
    cache_write: Option<u64>,
    output: u64,
    total: u64,
}

impl Tokens {
    fn of(v: &Value) -> Option<Self> {
        let n = |k: &str| v[k].as_u64();
        Some(Self {
            input: n("inputTokens")?,
            cached: n("cachedInputTokens")?,
            cache_write: match v.get("cacheWriteInputTokens") {
                None | Some(Value::Null) => None,
                Some(value) => Some(value.as_u64()?),
            },
            output: n("outputTokens")?,
            total: n("totalTokens")?,
        })
    }

    fn advance(self, previous: Option<Self>, last: Self) -> Self {
        let delta = |current: u64, old: Option<u64>, call: u64| {
            old.and_then(|old| current.checked_sub(old))
                .unwrap_or_else(|| call.min(current))
        };
        Self {
            input: delta(self.input, previous.map(|p| p.input), last.input),
            cached: delta(self.cached, previous.map(|p| p.cached), last.cached),
            cache_write: self.cache_write.map(|current| {
                delta(
                    current,
                    previous.and_then(|p| p.cache_write),
                    last.cache_write.unwrap_or(0),
                )
            }),
            output: delta(self.output, previous.map(|p| p.output), last.output),
            total: delta(self.total, previous.map(|p| p.total), last.total),
        }
    }

    fn follows(self, previous: Self) -> bool {
        self.input >= previous.input
            && self.cached >= previous.cached
            && self.output >= previous.output
            && self.total >= previous.total
    }

    fn add(&mut self, delta: Self) {
        self.input = self.input.saturating_add(delta.input);
        self.cached = self.cached.saturating_add(delta.cached);
        if let Some(delta) = delta.cache_write {
            self.cache_write = Some(self.cache_write.unwrap_or(0).saturating_add(delta));
        }
        self.output = self.output.saturating_add(delta.output);
        self.total = self.total.saturating_add(delta.total);
    }
}

/// Uso del turno a partir de `thread/tokenUsage/updated` (#38). `total` es el acumulado del
/// hilo y `last`, la última llamada al modelo: el gasto del turno es el total al final menos
/// el que había antes de la primera llamada. La primera notificación trae ambas cifras
/// incluso después de reanudar, sin depender de un turno previo en memoria. Si un contador
/// baja, solo se puede atribuir a la nueva época lo conocido de la última llamada.
#[derive(Debug, Default)]
struct UsageTrack {
    previous: Option<Tokens>,
    spent: Tokens,
    context: Option<u64>,
    window: Option<u64>,
    model: Option<String>,
}

impl UsageTrack {
    fn update(&mut self, usage: &Value) {
        let (Some(mut total), Some(last)) =
            (Tokens::of(&usage["total"]), Tokens::of(&usage["last"]))
        else {
            return;
        };
        let previous = self.previous.map(|mut previous| {
            // Una escritura ausente solo hereda la referencia de la misma época.
            if !total.follows(previous) {
                previous.cache_write = None;
            }
            previous
        });
        self.spent.add(total.advance(previous, last));
        total.cache_write = total.cache_write.or(previous.and_then(|p| p.cache_write));
        self.previous = Some(total);
        self.context = Some(last.total).filter(|t| *t > 0);
        self.window = usage["modelContextWindow"].as_u64().or(self.window);
    }

    fn turn(&self) -> Option<TurnUsage> {
        let spent = self.spent;
        let usage = TurnUsage {
            model: self.model.clone(),
            // Codex cuenta la caché dentro de la entrada: aquí va aparte.
            input_tokens: spent.input.saturating_sub(spent.cached),
            output_tokens: spent.output,
            cache_read_tokens: spent.cached,
            cache_write_tokens: spent.cache_write.unwrap_or(0),
            cost_micros: None,
            session_cost: None,
            context_tokens: self.context,
            context_window: self.window,
        };
        (!usage.is_empty()).then_some(usage)
    }
}

/// Resultado de una petición de aprobación atendida en paralelo: id de la petición y respuesta.
type Answer = (Value, Value);

/// Estado del turno.
struct State {
    thread: Option<String>,
    turn: Option<String>,
    text: String,
    /// Último mensaje del agente con trozos (para separar mensajes).
    message: Option<String>,
    /// Mensajes que ya llegaron por trozos.
    streamed: HashSet<String>,
    /// Herramientas en curso (para no repetir el `ToolUse` al completarse).
    tools: HashSet<String>,
    /// Orden de cada `commandExecution` y ficheros de cada `fileChange`, por `itemId`.
    commands: HashMap<String, String>,
    paths: HashMap<String, Vec<String>>,
    /// Llamadas MCP en curso que aún no han pedido permiso, por `itemId`.
    mcp_calls: HashMap<String, McpCall>,
    /// Servidores MCP que pone omaBOT en el turno.
    own_servers: HashSet<String>,
    usage: UsageTrack,
    early_usage: HashMap<String, UsageTrack>,
    /// Último error sin reintento.
    error: Option<(String, Option<String>)>,
    steering: mpsc::Receiver<SteerRequest>,
    steer_open: bool,
    steers: HashMap<u64, oneshot::Sender<bool>>,
    next_steer: u64,
    approvals: JoinSet<Answer>,
}

impl State {
    fn new(steering: mpsc::Receiver<SteerRequest>) -> Self {
        Self {
            thread: None,
            turn: None,
            text: String::new(),
            message: None,
            streamed: HashSet::new(),
            tools: HashSet::new(),
            commands: HashMap::new(),
            paths: HashMap::new(),
            mcp_calls: HashMap::new(),
            own_servers: HashSet::new(),
            usage: UsageTrack::default(),
            early_usage: HashMap::new(),
            error: None,
            steering,
            steer_open: true,
            steers: HashMap::new(),
            next_steer: ID_STEER,
            approvals: JoinSet::new(),
        }
    }

    /// Lo no enviado se rechaza. Si ya se envió al proceso, perder el acuse
    /// indica entrega incierta para el cliente estricto.
    fn close_steering(&mut self) {
        self.steering.close();
        while let Ok(req) = self.steering.try_recv() {
            let _ = req.ack.send(false);
        }
        self.steers.clear();
        self.approvals.abort_all();
    }

    /// Añade texto del agente; `item` es el mensaje al que pertenece.
    fn push_text(&mut self, item: &str, chunk: &str, events: &mut Vec<EngineEvent>) -> Reply<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        if self.message.as_deref() != Some(item) {
            if !self.text.is_empty() {
                self.text.push_str("\n\n");
                events.push(EngineEvent::Delta("\n\n".into()));
            }
            self.message = Some(item.to_owned());
        }
        if self.text.len() + chunk.len() > MAX_TEXT {
            return Err("el turno de Codex supera el límite de texto".into());
        }
        self.text.push_str(chunk);
        events.push(EngineEvent::Delta(chunk.to_owned()));
        Ok(())
    }

    fn ours(&self, params: &Value) -> bool {
        match params["threadId"].as_str() {
            Some(thread) => self.thread.as_deref() == Some(thread),
            None => true,
        }
    }

    fn identify_turn(&mut self, turn: &str) {
        if self.turn.is_some() {
            return;
        }
        self.turn = Some(turn.to_owned());
        if let Some(mut tracked) = self.early_usage.remove(turn) {
            tracked.model = self.usage.model.take();
            self.usage = tracked;
        }
        self.early_usage.clear();
    }

    fn token_usage(&mut self, params: &Value) {
        let Some(id) = params["turnId"].as_str() else {
            return;
        };
        let usage = &params["tokenUsage"];
        match self.turn.as_deref() {
            Some(turn) if turn == id => self.usage.update(usage),
            // Conserva solo un resumen por ID y acota el estado antes del acuse.
            None if self.early_usage.len() < 8 || self.early_usage.contains_key(id) => {
                self.early_usage
                    .entry(id.to_owned())
                    .or_default()
                    .update(usage);
            }
            _ => {}
        }
    }

    /// Traduce una notificación. `Some` con los eventos finales si el turno ha terminado.
    fn notification(
        &mut self,
        method: &str,
        params: &Value,
        events: &mut Vec<EngineEvent>,
    ) -> Reply<Option<Result<Vec<EngineEvent>, Vec<EngineEvent>>>> {
        if !self.ours(params) {
            return Ok(None);
        }
        match method {
            "turn/started" => {
                if let Some(turn) = params["turn"]["id"].as_str() {
                    self.identify_turn(turn);
                }
            }
            "item/agentMessage/delta" => {
                let item = params["itemId"].as_str().unwrap_or_default().to_owned();
                let delta = params["delta"].as_str().unwrap_or_default();
                self.streamed.insert(item.clone());
                self.push_text(&item, delta, events)?;
            }
            "item/started" => self.item(&params["item"], false, events),
            "item/completed" => {
                let item = &params["item"];
                if item["type"] == "agentMessage" {
                    let id = item["id"].as_str().unwrap_or_default().to_owned();
                    if !self.streamed.contains(&id) {
                        let text = item["text"].as_str().unwrap_or_default().to_owned();
                        self.push_text(&id, &text, events)?;
                    }
                } else {
                    self.item(item, true, events);
                }
            }
            "thread/tokenUsage/updated" => self.token_usage(params),
            "error" if params["willRetry"] != true => {
                let error = &params["error"];
                self.error = Some((
                    clean(error["message"].as_str().unwrap_or_default(), 2000),
                    error["codexErrorInfo"].as_str().map(str::to_owned),
                ));
            }
            "turn/completed" => {
                let turn = &params["turn"];
                if self
                    .turn
                    .as_deref()
                    .is_some_and(|ours| turn["id"].as_str() != Some(ours))
                {
                    return Ok(None);
                }
                return Ok(Some(self.finish(turn)));
            }
            _ => {}
        }
        Ok(None)
    }

    /// Eventos finales: `Ok` si el turno acabó bien, `Err` si no.
    fn finish(&mut self, turn: &Value) -> Result<Vec<EngineEvent>, Vec<EngineEvent>> {
        let mut events = Vec::new();
        if let Some(usage) = self.usage.turn() {
            events.push(EngineEvent::Usage(usage));
        }
        match turn["status"].as_str() {
            Some("completed") => {
                events.push(EngineEvent::Done {
                    text: std::mem::take(&mut self.text),
                    session_id: self.thread.clone(),
                });
                Ok(events)
            }
            Some("interrupted") => {
                events.push(EngineEvent::Error(
                    "se interrumpió el turno de Codex".into(),
                ));
                Err(events)
            }
            _ => {
                let error = &turn["error"];
                let (mut message, info) = match error["message"].as_str() {
                    Some(m) => (
                        clean(m, 2000),
                        error["codexErrorInfo"].as_str().map(str::to_owned),
                    ),
                    None => self
                        .error
                        .take()
                        .unwrap_or_else(|| ("falló el turno de Codex".into(), None)),
                };
                // El límite de la suscripción, aunque el texto no lo diga con las palabras que
                // reconoce `limits` (#39).
                if info.as_deref() == Some("usageLimitExceeded")
                    && crate::limits::usage_limit_reset(&message, &jiff::ZonedDateTime::now())
                        .is_none()
                {
                    message = format!("usage_limit_reached: {message}");
                }
                events.extend(crate::limits::error_events(message));
                Err(events)
            }
        }
    }

    /// Cómo se cuenta una llamada MCP. Las de servidores de la persona llevan el mismo nombre
    /// que en el puente (`mcp__servidor__herramienta`): así cuentan como contenido de fuera.
    fn mcp_event(&self, call: &McpCall) -> (String, String) {
        if self.own_servers.contains(&call.server) {
            return (
                "mcp_tool_call".into(),
                format!("{}:{}", call.server, call.tool),
            );
        }
        let name = crate::McpToolRef::new(&call.server, &call.tool)
            .map_or_else(|| "mcp__externo__sin_nombre".into(), |t| t.rule_name());
        // La dirección, si la hay, es lo que empareja el aviso con su petición de permiso.
        let url = call.arguments["url"].as_str().unwrap_or_default();
        (name, url.to_owned())
    }

    /// Órdenes, parches, MCP y búsquedas en la línea de tiempo.
    fn item(&mut self, item: &Value, completed: bool, events: &mut Vec<EngineEvent>) {
        let kind = item["type"].as_str().unwrap_or_default();
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        let (tool, detail) = match kind {
            "commandExecution" => {
                let command = item["command"].as_str().unwrap_or_default().to_owned();
                self.commands.insert(id.clone(), command.clone());
                ("command_execution".to_owned(), command)
            }
            "fileChange" => {
                let paths: Vec<String> = item["changes"]
                    .as_array()
                    .map(|changes| {
                        changes
                            .iter()
                            .filter_map(|c| c["path"].as_str().map(str::to_owned))
                            .take(64)
                            .collect()
                    })
                    .unwrap_or_default();
                let detail = paths.join(", ");
                self.paths.insert(id.clone(), paths);
                ("file_change".to_owned(), detail)
            }
            "mcpToolCall" => {
                let call = McpCall::of(item);
                let event = self.mcp_event(&call);
                if completed {
                    self.mcp_calls.remove(&id);
                } else if self.mcp_calls.len() < MAX_MCP_CALLS {
                    self.mcp_calls.insert(id.clone(), call);
                }
                event
            }
            "dynamicToolCall" => (
                "dynamic_tool_call".to_owned(),
                item["tool"].as_str().unwrap_or_default().to_owned(),
            ),
            "webSearch" => (
                "web_search".to_owned(),
                item["query"].as_str().unwrap_or_default().to_owned(),
            ),
            "collabAgentToolCall" => (
                "collab_tool_call".to_owned(),
                item["tool"].as_str().unwrap_or_default().to_owned(),
            ),
            _ => return,
        };
        let seen = if completed {
            self.tools.remove(&id)
        } else {
            !self.tools.insert(id.clone())
        };
        if !seen {
            events.push(EngineEvent::ToolUse {
                tool: tool.clone(),
                detail: clean(&detail, 120),
            });
        }
        if completed && kind == "commandExecution" {
            let status = item["status"].as_str().unwrap_or_default();
            let output = item["aggregatedOutput"].as_str().unwrap_or_default();
            if !output.is_empty() || status != "completed" {
                events.push(EngineEvent::ToolResult {
                    id: None,
                    tool,
                    output: crate::clip_tool_output(output),
                    is_error: status != "completed"
                        || item["exitCode"].as_i64().is_some_and(|c| c != 0),
                });
            }
        }
    }
}

/// Una llamada a una herramienta MCP, tal como la anuncia Codex.
#[derive(Debug, Clone, PartialEq)]
struct McpCall {
    server: String,
    tool: String,
    arguments: Value,
}

impl McpCall {
    fn of(item: &Value) -> Self {
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
        Self {
            server: text("server"),
            tool: text("tool"),
            arguments: plain_arguments(&item["arguments"]),
        }
    }
}

/// Sin argumentos, Codex manda `null` o `{}` según el mensaje.
fn plain_arguments(value: &Value) -> Value {
    if value.is_null() {
        json!({})
    } else {
        value.clone()
    }
}

/// La llamada en curso para la que Codex pide permiso con `mcpServer/elicitation/request`
/// (#1768), o `None` si la consulta es otra cosa. Un servidor MCP puede mandar sus propias
/// consultas y poner en `_meta` lo que quiera, así que no basta con lo que dice: tiene que
/// coincidir con una llamada que Codex haya anunciado, y cada una vale para una pregunta.
fn mcp_approval(state: &mut State, params: &Value) -> Option<(String, McpCall)> {
    let meta = &params["_meta"];
    let empty_form = params["mode"] == "form"
        && params["requestedSchema"]["properties"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty);
    let this_turn = params["threadId"].as_str() == state.thread.as_deref()
        && state.turn.is_some()
        && params["turnId"].as_str() == state.turn.as_deref();
    if !empty_form || !this_turn || meta["codex_approval_kind"] != "mcp_tool_call" {
        return None;
    }
    let asked = McpCall {
        server: params["serverName"].as_str()?.to_owned(),
        tool: meta["tool_name"].as_str()?.to_owned(),
        arguments: plain_arguments(&meta["tool_params"]),
    };
    let id = state
        .mcp_calls
        .iter()
        .find_map(|(id, call)| (*call == asked).then(|| id.clone()))?;
    let call = state.mcp_calls.remove(&id)?;
    Some((id, call))
}

/// Tubería JSON-RPC con el servidor.
pub(crate) struct Rpc {
    pub(crate) input: Option<ChildStdin>,
    pub(crate) lines: Lines<BufReader<ChildStdout>>,
}

impl Rpc {
    pub(crate) async fn send(&mut self, value: &Value) -> Reply<()> {
        let input = self
            .input
            .as_mut()
            .ok_or("la entrada de codex app-server está cerrada")?;
        let mut line = serde_json::to_vec(value).map_err(|_| "no se pudo serializar")?;
        line.push(b'\n');
        input
            .write_all(&line)
            .await
            .map_err(|_| "falló la escritura a codex app-server")?;
        input
            .flush()
            .await
            .map_err(|_| "falló la escritura a codex app-server".into())
    }

    pub(crate) async fn request(&mut self, id: u64, method: &str, params: Value) -> Reply<()> {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await
    }

    async fn reply(&mut self, id: Value, result: Value) -> Reply<()> {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
            .await
    }

    async fn recv(&mut self) -> Reply<Value> {
        loop {
            let line = self
                .lines
                .next_line()
                .await
                .map_err(|_| "falló la lectura de codex app-server")?
                .ok_or("codex app-server cerró la salida sin terminar el turno")?;
            if line.trim().is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(&line)
                .map_err(|_| "respuesta no válida de codex app-server")?;
            if !value.is_object() {
                return Err("respuesta no válida de codex app-server".into());
            }
            return Ok(value);
        }
    }

    /// Respuesta a `id` durante el arranque. Las notificaciones se ignoran y las peticiones
    /// del servidor se rechazan (aún no hay turno).
    pub(crate) async fn response(&mut self, id: u64) -> Reply<Result<Value, String>> {
        loop {
            let message = timeout(STARTUP_WAIT, self.recv())
                .await
                .map_err(|_| "codex app-server no respondió a tiempo")??;
            if message.get("method").is_some() {
                if let Some(request) = message.get("id") {
                    let answer = refusal(message["method"].as_str().unwrap_or_default());
                    self.send(&answer_to(request.clone(), answer)).await?;
                }
                continue;
            }
            if message["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Ok(Err(clean(
                    error["message"].as_str().unwrap_or("petición rechazada"),
                    500,
                )));
            }
            return Ok(Ok(message.get("result").cloned().unwrap_or(Value::Null)));
        }
    }

    /// Tras `turn/interrupt`: lee hasta que se cierra el turno `turn` (o el servidor).
    async fn until_turn_closed(&mut self, turn: &str) {
        while let Ok(message) = self.recv().await {
            match message["method"].as_str() {
                Some("turn/completed") if message["params"]["turn"]["id"] == turn => return,
                Some(method) => {
                    if let Some(request) = message.get("id") {
                        let _ = self
                            .send(&answer_to(request.clone(), cancelled(method)))
                            .await;
                    }
                }
                None => {}
            }
        }
    }
}

/// Mensaje con el que se contesta a una petición del servidor: `Ok` → `result`; `Err` → error.
fn answer_to(id: Value, answer: Result<Value, (i64, &str)>) -> Value {
    match answer {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
        }
    }
}

/// Respuesta segura a una petición del servidor que omaBOT no atiende: denegar.
fn refusal(method: &str) -> Result<Value, (i64, &'static str)> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Ok(json!({"decision": "decline"}))
        }
        "item/permissions/requestApproval" => Ok(json!({"permissions": {}, "scope": "turn"})),
        "mcpServer/elicitation/request" => Ok(json!({"action": "decline"})),
        _ => Err((-32601, "Method not found")),
    }
}

/// Respuesta a una petición que llega mientras se interrumpe el turno.
fn cancelled(method: &str) -> Result<Value, (i64, &'static str)> {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            Ok(json!({"decision": "cancel"}))
        }
        "mcpServer/elicitation/request" => Ok(json!({"action": "cancel"})),
        other => refusal(other),
    }
}

/// Presentación, hilo y turno; después, el bucle hasta `turn/completed`.
async fn run(
    io: &mut Rpc,
    plan: &Plan,
    tx: &mpsc::Sender<EngineEvent>,
    state: &mut State,
) -> Result<Vec<EngineEvent>, Ending> {
    io.request(
        ID_INIT,
        "initialize",
        json!({
            "clientInfo": {"name": "omabot", "title": "omaBOT", "version": env!("CARGO_PKG_VERSION")},
        }),
    )
    .await?;
    io.response(ID_INIT)
        .await?
        .map_err(|e| format!("initialize rechazado: {e}"))?;
    io.send(&json!({"jsonrpc": "2.0", "method": "initialized"}))
        .await?;

    // El hilo del bot en este canal, si Codex aún lo tiene; si no, uno nuevo.
    let mut opened = None;
    if let Some(resume) = &plan.resume {
        let mut params = plan.thread.clone();
        params["threadId"] = resume.clone().into();
        io.request(ID_THREAD, "thread/resume", params).await?;
        match io.response(ID_THREAD).await? {
            Ok(result) => opened = Some(result),
            Err(why) => tracing::info!("Codex: no se pudo retomar el hilo ({why}); uno nuevo"),
        }
    }
    let opened = match opened {
        Some(result) => result,
        None => {
            let id = if plan.resume.is_some() {
                ID_THREAD_NEW
            } else {
                ID_THREAD
            };
            io.request(id, "thread/start", plan.thread.clone()).await?;
            io.response(id)
                .await?
                .map_err(|e| format!("thread/start rechazado: {e}"))?
        }
    };
    let thread = opened["thread"]["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "codex app-server no devolvió el hilo".to_owned())?
        .to_owned();
    check_thread(&opened, plan.strict)?;
    state.usage.model = opened["model"].as_str().map(str::to_owned);
    state.thread = Some(thread.clone());
    tx.send(EngineEvent::SessionStarted {
        session_id: thread.clone(),
    })
    .await
    .map_err(|_| Ending::Cancelled)?;

    io.request(ID_TURN, "turn/start", turn_start_params(&thread, plan))
        .await?;

    loop {
        let mut events = Vec::new();
        tokio::select! {
            biased;
            answer = state.approvals.join_next(), if !state.approvals.is_empty() => {
                if let Some(Ok((id, result))) = answer {
                    io.reply(id, result).await?;
                }
                continue;
            }
            req = state.steering.recv(), if state.steer_open => {
                let Some(req) = req else {
                    state.steer_open = false;
                    continue;
                };
                match &state.turn {
                    Some(turn) => {
                        let id = state.next_steer;
                        state.next_steer += 1;
                        let params = json!({
                            "threadId": thread,
                            "expectedTurnId": turn,
                            "input": [{"type": "text", "text": req.text}],
                        });
                        if io.request(id, "turn/steer", params).await.is_ok() {
                            state.steers.insert(id, req.ack);
                        }
                    }
                    // Aún no se sabe el turno: a la cola.
                    None => {
                        let _ = req.ack.send(false);
                    }
                }
                continue;
            }
            message = io.recv() => {
                let message = message?;
                if let Some(method) = message["method"].as_str() {
                    if let Some(request) = message.get("id") {
                        server_request(io, plan, state, request.clone(), method, &message["params"])
                            .await?;
                    } else if let Some(end) =
                        state.notification(method, &message["params"], &mut events)?
                    {
                        // El turno ya está cerrado: no hay nada que interrumpir.
                        state.turn = None;
                        for event in events {
                            tx.send(event).await.map_err(|_| Ending::Cancelled)?;
                        }
                        return end.map_err(Ending::Turn);
                    }
                } else {
                    response(state, &message)?;
                }
            }
        }
        for event in events {
            tx.send(event).await.map_err(|_| Ending::Cancelled)?;
        }
    }
}

/// Comprueba que Codex ha abierto el hilo como se le pidió: las aprobaciones van a omaBOT y,
/// en modo estricto, el sandbox es de solo lectura. La configuración de la persona
/// (`~/.codex/config.toml`) o una versión de Codex que ignore los parámetros podrían dejar
/// escribir sin preguntar: entonces el turno no empieza.
fn check_thread(opened: &Value, strict: bool) -> Reply<()> {
    if let Some(reviewer) = opened["approvalsReviewer"].as_str()
        && reviewer != "user"
    {
        return Err(format!(
            "Codex manda las aprobaciones a «{}» y no a omaBOT; el turno no empieza",
            clean(reviewer, 40)
        ));
    }
    if strict {
        if opened["approvalsReviewer"] != "user" {
            return Err("Codex no confirmó que las aprobaciones vayan a omaBOT".into());
        }
        let sandbox = &opened["sandbox"];
        let read_only = sandbox["type"] == "readOnly" || sandbox == "read-only";
        if !read_only {
            return Err(
                "Codex no abrió el hilo en solo lectura (strict_writes); el turno no empieza"
                    .into(),
            );
        }
    }
    Ok(())
}

/// Respuesta del servidor a una petición nuestra durante el turno.
fn response(state: &mut State, message: &Value) -> Reply<()> {
    let Some(id) = message["id"].as_u64() else {
        return Ok(());
    };
    let error = message.get("error");
    if id == ID_TURN {
        if let Some(error) = error {
            return Err(format!(
                "turn/start rechazado: {}",
                clean(error["message"].as_str().unwrap_or_default(), 500)
            ));
        }
        if let Some(turn) = message["result"]["turn"]["id"].as_str() {
            state.identify_turn(turn);
        }
    } else if let Some(ack) = state.steers.remove(&id) {
        let _ = ack.send(error.is_none());
    }
    Ok(())
}

/// Petición del servidor durante el turno: las aprobaciones van al puente, en paralelo.
async fn server_request(
    io: &mut Rpc,
    plan: &Plan,
    state: &mut State,
    id: Value,
    method: &str,
    params: &Value,
) -> Reply<()> {
    if !(id.is_string() || id.is_number()) {
        return Err("identificador de petición no válido".into());
    }
    let approval = matches!(
        method,
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
    );
    let bridge = plan.bridge.clone().filter(|_| state.ours(params));
    if method == "mcpServer/elicitation/request" {
        let asked = bridge.and_then(|bridge| {
            let (item, call) = mcp_approval(state, params)?;
            // Un nombre que no se puede escribir en una regla no se concede.
            let name = crate::McpToolRef::new(&call.server, &call.tool)?.rule_name();
            Some((bridge, item, name, call.arguments))
        });
        let Some((bridge, item, name, input)) = asked else {
            return io.send(&answer_to(id, refusal(method))).await;
        };
        state.approvals.spawn(async move {
            // Solo esta llamada: ni la sesión ni «siempre» de Codex (`_meta.persist`).
            let answer = if bridge.allows(&name, input, &item).await {
                json!({"action": "accept", "content": {}})
            } else {
                json!({"action": "decline"})
            };
            (id, answer)
        });
        return Ok(());
    }
    let (true, Some(bridge)) = (approval, bridge) else {
        return io.send(&answer_to(id, refusal(method))).await;
    };
    let item = params["itemId"].as_str().unwrap_or_default();
    let asks = approval_asks(
        method,
        params,
        state.commands.get(item).map(String::as_str),
        state.paths.get(item).map(Vec::as_slice).unwrap_or_default(),
        &plan.cwd,
    );
    let item = item.to_owned();
    state.approvals.spawn(async move {
        let mut allowed = !asks.is_empty();
        for (tool, input) in asks {
            if !bridge.allows(&tool, input, &item).await {
                allowed = false;
                break;
            }
        }
        let decision = if allowed { "accept" } else { "decline" };
        (id, json!({"decision": decision}))
    });
    Ok(())
}

#[cfg(test)]
mod tests;
