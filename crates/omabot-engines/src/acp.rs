//! Motor ACP genérico (Agent Client Protocol v1 por stdio), experimental (#36).
//!
//! Especificación: <https://agentclientprotocol.com/protocol/overview>. Implementación propia
//! a partir de la especificación pública; no se copia código de ningún SDK.
//!
//! Cada turno lanza el agente (`initialize`), abre o recupera la sesión (`session/new`, o
//! `session/load` si el agente anuncia `loadSession` y el bot ya tenía sesión en ese canal),
//! envía el prompt (`session/prompt`) y traduce las `session/update`: trozos de texto a
//! [`EngineEvent::Delta`] y llamadas a herramientas a [`EngineEvent::ToolUse`] y
//! [`EngineEvent::ToolResult`]. Al soltar el flujo se manda `session/cancel` y se mata el grupo
//! de procesos del agente.
//!
//! - **Herramientas de omaBOT**: los servidores MCP del turno van en `mcpServers` de la sesión
//!   (todo agente ACP admite MCP por stdio). Su entorno, con el token del turno, viaja por la
//!   tubería del agente y nunca en la línea de órdenes.
//! - **Permisos** (#70): cada `session/request_permission` pasa por la misma herramienta
//!   `approval_prompt` que usa Claude Code con `--permission-prompt-tool`, así que valen
//!   `ask_human`, las concesiones «para esta sesión», lo que `grant_forbidden` prohíbe y la
//!   caducidad (que deniega). La llama este adaptador con una credencial propia
//!   ([`Turn::approval_server`]) que el agente no recibe: con la suya no puede preguntar ni
//!   hacerse pasar por el adaptador. Solo se eligen opciones de una vez (`allow_once` o
//!   `reject_once`): lo que dura más lo recuerda omaBOT, no el agente. Sin puente (el daemon
//!   lo tiene apagado) se rechaza siempre, y lo que no cabe en los esquemas cerrados de
//!   [`permission_request`], sin preguntar. Si el agente retira o cambia una petición mientras
//!   espera, la pregunta se retira con ella.
//! - **Herramientas de omaBOT**: si el agente pide permiso para una herramienta de un servidor
//!   que dio omaBOT ([`own_tool_call`]), no se pregunta, como en Claude Code: el token del turno
//!   ya la limita.
//! - **Un permiso vale una vez**, para esta sesión, este turno y esta petición. Quién gana entre
//!   la retirada y el permiso lo decide un solo punto, [`Transport::still_valid`], justo antes de
//!   mandarlo: sin nada del agente por leer, con el turno vivo y con los destinos como estaban al
//!   preguntar. Lo que el agente haga después de recibirlo ya no lo controla omaBOT: ACP no deja
//!   atar la ejecución al destino que se aprobó.
//! - **Errores**: lo que el agente cuenta de un fallo (su mensaje y su salida de error) puede
//!   llevar credenciales o rutas. No se copia en eventos ni en el log: solo sirve para
//!   reconocer la clase de fallo, que se cuenta con un texto fijo.
//! - **No ofrece** al agente ficheros (`fs/*`) ni terminal (`terminal/*`) del cliente: responde
//!   «método no encontrado» y el agente usa sus propias herramientas, con sus permisos.
//!   Tampoco se puede pasar su sesión a la terminal (#313): no hay una orden interactiva común.
//! - **Entorno**: el agente no hereda el del daemon, solo la lista blanca común y las variables que
//!   nombre su configuración. No es un sandbox: corre con los permisos del usuario.
//! - El ejecutable lo elige la configuración local de confianza y se resuelve a ruta absoluta;
//!   no se usa shell.
//!
//! Preset `hermes` (#189): Hermes Agent con su entrada ACP (`hermes-acp`), que conserva su
//! propia memoria y sus skills.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::environment::{engine_command, extend_engine_env};
use crate::process::{Execution, KILL_GRACE};
use crate::{BoxFuture, Engine, EngineError, EngineEvent, EngineStream, McpServer, Turn};

mod permission;

use permission::own_tool_call;
pub use permission::{AcpOperation, AcpRequest, permission_request};
use permission::{StrictJson, merge_call};

const MAX_FRAME: usize = 1024 * 1024;
const MAX_TEXT: usize = 4 * MAX_FRAME;
/// Lo más que se espera una decisión de permiso. El daemon deniega antes, al caducar la
/// pregunta (`OMABOT_ENGINE_APPROVAL_S`).
const PERMISSION_WAIT: Duration = Duration::from_secs(3600);
/// Lo más que se espera a que el daemon retire una pregunta. Si no da tiempo, la retira él al
/// acabar el turno.
const WITHDRAW_WAIT: Duration = Duration::from_secs(3);
/// Consultas seguidas a `poll`, como mucho, si las señales las interrumpen ([`has_input`]).
#[cfg(unix)]
const MAX_POLLS: usize = 100;
/// Peticiones del agente por turno, como mucho, y bytes de cada identificador.
const MAX_REQUESTS: usize = 10_000;
const MAX_REQUEST_ID: usize = 200;
/// Bytes del detalle de una herramienta en la actividad. Si pasa, no se enseña: lo recorta el
/// daemon después de redactarlo, nunca el motor antes.
const MAX_DETAIL: usize = 64 * 1024;
/// Llamadas sin acabar cuyos detalles se recuerdan. Si hay más, su petición de permiso tiene
/// que traerlos.
const MAX_CALLS: usize = 64;
/// Campos de una llamada que dicen qué hace.
const CALL_FIELDS: [&str; 5] = ["title", "kind", "rawInput", "locations", "content"];
/// Aviso de una petición de permiso que se deniega sin llegar a preguntar.
const NOTICE_DENIED: &str = "acp_permission_denied";
const ID_INIT: u64 = 1;
const ID_LOAD: u64 = 2;
const ID_NEW: u64 = 3;
const ID_PROMPT: u64 = 4;
const ID_MODEL: u64 = 5;

type Reply<T> = Result<T, Fault>;

/// Por qué falla un turno: un texto fijo, que es lo que se enseña, y lo que dijo el agente, que
/// solo sirve para clasificarlo y no sale de aquí.
struct Fault {
    message: &'static str,
    code: Option<i64>,
    raw: String,
}

impl From<&'static str> for Fault {
    fn from(message: &'static str) -> Self {
        Self {
            message,
            code: None,
            raw: String::new(),
        }
    }
}

impl Fault {
    /// Texto fijo con el código y la clase del fallo. `said` es todo lo que dijo el agente.
    fn describe(&self, said: &str) -> String {
        let mut out = self.message.to_owned();
        if let Some(code) = self.code {
            out.push_str(&format!(" (código {code})"));
        }
        if let Some(class) = crate::limits::failure_class(said) {
            out.push_str(": ");
            out.push_str(class);
        }
        out
    }

    /// Eventos con los que acaba el turno. La hora del reinicio de un límite de uso se saca de
    /// lo que dijo el agente, también en el final de su salida de error.
    fn events(&self, engine: &str, stderr: &str) -> Vec<EngineEvent> {
        let tail = stderr.trim();
        let start = tail.char_indices().rev().nth(999).map_or(0, |(at, _)| at);
        let said = format!("{}\n{}", self.raw, &tail[start..]);
        let mut message = format!("{engine}: {}", self.describe(&said));
        if !tail.is_empty() {
            message.push_str(". El agente dio detalles en su salida de error, que omaBOT no copia");
        }
        let mut events = Vec::new();
        if let Some(resets_at_ms) =
            crate::limits::usage_limit_reset(&said, &jiff::ZonedDateTime::now())
        {
            events.push(EngineEvent::UsageLimited {
                resets_at_ms,
                detail: message.clone(),
            });
        }
        events.push(EngineEvent::Error(message));
        events
    }
}

/// Lo que hay que decidir, ya comprobado por [`permission_request`].
pub struct AcpPermission {
    pub session_id: String,
    /// Única: una decisión vale para esta pregunta y para ninguna otra.
    pub request_id: String,
    pub call_id: String,
    pub operation: AcpOperation,
    /// Lo que dice el agente de lo que hace, sin comprobar.
    pub description: Option<String>,
}

/// Respuesta a un [`AcpPermission`].
pub struct AcpDecision {
    pub allow: bool,
    /// Motivo, para el agente.
    pub reason: String,
}

impl AcpDecision {
    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            allow: false,
            reason: reason.into(),
        }
    }
}

/// Quien decide los permisos.
pub trait AcpApproval: Send + Sync {
    fn decide(&self, permission: AcpPermission) -> BoxFuture<'_, AcpDecision>;

    /// El agente ya no espera la decisión de `request_id`: no se puede aprobar después.
    fn withdraw(&self, _request_id: String) -> BoxFuture<'_, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// Configuración de un agente ACP: programa, argumentos y variables de entorno que hereda
/// además del entorno común de los motores.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpConfig {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub inherit_env: Vec<String>,
    /// Modelo que se elige en la sesión con `session/set_config_option` (opción `model`), si
    /// el agente la ofrece. Sin modelo, el que tenga configurado el agente.
    pub model: Option<String>,
}

impl AcpConfig {
    /// Agente genérico de `OMABOT_ACP_COMMAND` (ruta o nombre en el `PATH`), con
    /// `OMABOT_ACP_ARGS` (separados por espacios) y `OMABOT_ACP_ENV` (nombres de variables
    /// que hereda, separados por comas). `None` si no hay agente configurado.
    pub fn from_env() -> Option<Self> {
        let program = std::env::var_os("OMABOT_ACP_COMMAND").filter(|p| !p.is_empty())?;
        Some(Self {
            program: program.into(),
            args: std::env::var("OMABOT_ACP_ARGS")
                .map(|a| a.split_whitespace().map(str::to_owned).collect())
                .unwrap_or_default(),
            inherit_env: env_list("OMABOT_ACP_ENV"),
            model: None,
        })
    }

    /// Preset de Hermes Agent: `hermes-acp` (o `OMABOT_HERMES_COMMAND`), sin argumentos, y
    /// las variables de `OMABOT_HERMES_ENV`.
    pub fn hermes() -> Self {
        Self {
            program: std::env::var_os("OMABOT_HERMES_COMMAND")
                .filter(|p| !p.is_empty())
                .map_or_else(|| PathBuf::from("hermes-acp"), PathBuf::from),
            args: Vec::new(),
            inherit_env: env_list("OMABOT_HERMES_ENV"),
            model: None,
        }
    }

    /// Preset de opencode: `opencode acp` (o `OMABOT_OPENCODE_COMMAND`), con `OPENCODE_CONFIG`
    /// (el fichero donde se declaran los proveedores y modelos) y las variables de
    /// `OMABOT_OPENCODE_ENV`. El modelo de la ficha del bot, con la forma `proveedor/modelo`
    /// de opencode, se elige en cada sesión.
    pub fn opencode(model: Option<String>) -> Self {
        let mut inherit_env = vec!["OPENCODE_CONFIG".to_owned()];
        inherit_env.extend(env_list("OMABOT_OPENCODE_ENV"));
        Self {
            program: std::env::var_os("OMABOT_OPENCODE_COMMAND")
                .filter(|p| !p.is_empty())
                .map_or_else(|| PathBuf::from("opencode"), PathBuf::from),
            args: vec!["acp".to_owned()],
            inherit_env,
            model: model.filter(|m| !m.trim().is_empty()),
        }
    }
}

fn env_list(var: &str) -> Vec<String> {
    std::env::var(var)
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Ruta absoluta del ejecutable, si supera la resolución común.
pub fn resolve_program(program: &Path) -> Option<PathBuf> {
    crate::executable::Search::for_user().resolve(program).ok()
}

/// Motor ACP. Ver el módulo.
pub struct AcpEngine {
    name: &'static str,
    program: PathBuf,
    args: Vec<String>,
    inherit_env: Vec<String>,
    model: Option<String>,
    approval: Option<Arc<dyn AcpApproval>>,
}

impl AcpEngine {
    /// Agente en `program`, que debe ser una ruta absoluta.
    pub fn new(program: PathBuf, args: Vec<String>) -> Result<Self, EngineError> {
        if !program.is_absolute() {
            return Err(EngineError::InvalidConfig(
                "ACP requiere una ruta absoluta al agente".into(),
            ));
        }
        Ok(Self {
            name: crate::ENGINE_ACP,
            program,
            args,
            inherit_env: Vec::new(),
            model: None,
            approval: None,
        })
    }

    /// Motor `name` (`acp`, `hermes`) con la configuración dada; el programa se resuelve en
    /// el `PATH` si no es absoluto.
    pub fn from_config(name: &'static str, config: AcpConfig) -> Result<Self, EngineError> {
        crate::executable::Search::for_user()
            .resolve(&config.program)
            .map_err(|error| EngineError::Unavailable(error.detail()))?;
        Ok(Self {
            name,
            program: config.program,
            args: config.args,
            inherit_env: config.inherit_env,
            model: config.model,
            approval: None,
        })
    }

    /// Quién decide los permisos cuando el turno no trae el puente de omaBOT (pruebas o
    /// integraciones propias).
    pub fn with_approval(mut self, approval: Arc<dyn AcpApproval>) -> Self {
        self.approval = Some(approval);
        self
    }
}

impl Engine for AcpEngine {
    fn name(&self) -> &'static str {
        self.name
    }

    /// Siempre: un agente ACP puede pedir permiso en cualquier turno.
    fn permission_bridge(&self, _prompt: &str) -> bool {
        true
    }

    /// El agente recibe los servidores MCP del turno con su credencial, así que la de permisos
    /// no puede ser la misma.
    fn private_approvals(&self) -> bool {
        true
    }

    /// ACP no define una interfaz interactiva común para retomar una sesión desde la
    /// terminal (#313): cada agente tiene la suya, si la tiene.
    fn terminal_command(
        &self,
        _session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        Err(format!(
            "el motor {} (ACP) no puede abrir su sesión en una terminal: ACP no tiene una \
             interfaz interactiva común para retomarla",
            self.name
        ))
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
                        "ACP requiere un directorio de trabajo absoluto en UTF-8".into(),
                    )
                })?;
            let text = crate::prompt_with_attachments(&turn.prompt, &turn.attachments, false);
            let prompt = match &turn.system_prompt {
                Some(system) => format!("{system}\n\n{text}"),
                None => text,
            };
            let approval: Option<Arc<dyn AcpApproval>> = turn
                .approval_server
                .clone()
                .and_then(|server| {
                    let tool = server.permission_prompt_tool.clone()?;
                    Some(Arc::new(McpApproval { server, tool }) as Arc<dyn AcpApproval>)
                })
                .or_else(|| self.approval.clone());
            let session = Session {
                cwd: cwd.clone(),
                resume: turn.session_id.clone(),
                mcp_servers: turn.mcp_servers.iter().map(mcp_entry).collect(),
                model: self.model.clone(),
                prompt,
            };

            let mut command = engine_command(&self.program, self.name(), &self.inherit_env)?;
            command.args(&self.args).current_dir(&cwd);
            extend_engine_env(&mut command, &turn.env);
            let (mut command, execution) = Execution::prepare_engine(command, &turn, true).await?;
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let (mut child, group) = execution.spawn(command).map_err(|e| {
                EngineError::Unavailable(format!("no se pudo iniciar el agente ACP: {e}"))
            })?;
            let missing = || EngineError::Unavailable("el agente ACP no tiene tuberías".into());
            let mut io = Transport {
                input: child.stdin.take().ok_or_else(missing)?,
                output: BufReader::new(child.stdout.take().ok_or_else(missing)?),
                frame: Vec::new(),
                queued: VecDeque::new(),
                queued_bytes: 0,
                cwd: PathBuf::from(&cwd),
                own_servers: turn.mcp_servers.iter().map(|s| s.name.clone()).collect(),
                session: None,
                permission: None,
                asking: None,
                seen: HashSet::new(),
                tools: HashMap::new(),
                calls: HashMap::new(),
                usage: crate::TurnUsage::default(),
            };
            let stderr = child.stderr.take().ok_or_else(missing)?;
            let stderr = tokio::spawn(crate::cli::stderr_tail(stderr));
            let name = self.name;
            let (tx, mut stream) = EngineStream::channel();
            let exited = stream.exit_guard();
            tokio::spawn(async move {
                let _exited = exited;
                let result = tokio::select! {
                    biased;
                    () = tx.closed() => Err("turno ACP cancelado".into()),
                    result = io.run(&session, &tx, approval.as_deref()) => result,
                };
                if result.is_err() {
                    let asking = io.asking.take();
                    let withdraw = async {
                        if let (Some(approval), Some(request_id)) = (&approval, asking) {
                            let _ = timeout(WITHDRAW_WAIT, approval.withdraw(request_id)).await;
                        }
                    };
                    let cancel = timeout(Duration::from_secs(2), io.cancel());
                    let _ = tokio::join!(cancel, withdraw);
                }
                group.terminate(&mut child, KILL_GRACE).await;
                let usage = std::mem::take(&mut io.usage);
                let events = match result {
                    Ok((text, session_id)) => {
                        let mut events = Vec::new();
                        if !usage.is_empty() {
                            events.push(EngineEvent::Usage(usage));
                        }
                        events.push(EngineEvent::Done {
                            text,
                            session_id: Some(session_id),
                        });
                        events
                    }
                    Err(fault) => fault.events(name, &stderr.await.unwrap_or_default()),
                };
                for event in events {
                    let _ = tx.send(event).await;
                }
            });
            Ok(stream)
        })
    }
}

/// Entrada `mcpServers` de ACP para un servidor del turno.
fn mcp_entry(server: &McpServer) -> Value {
    json!({
        "name": server.name,
        "command": server.command,
        "args": server.args,
        "env": server
            .env
            .iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect::<Vec<_>>(),
    })
}

/// Lo que necesita un turno para abrir la sesión y preguntar.
struct Session {
    cwd: String,
    resume: Option<String>,
    mcp_servers: Vec<Value>,
    /// Modelo que se elige al abrir o recuperar la sesión.
    model: Option<String>,
    prompt: String,
}

/// Permisos por la herramienta `approval_prompt` del daemon (la de `--permission-prompt-tool`
/// de Claude Code).
struct McpApproval {
    server: McpServer,
    tool: String,
}

impl AcpApproval for McpApproval {
    fn decide(&self, permission: AcpPermission) -> BoxFuture<'_, AcpDecision> {
        Box::pin(async move {
            let input = permission.operation.input;
            let args = json!({
                "tool_name": permission.operation.tool,
                "input": &input,
                "tool_use_id": permission.call_id,
                "request_id": permission.request_id,
                "agent_description": permission.description,
            });
            let out = crate::mcp::call_tool(&self.server, &self.tool, args, PERMISSION_WAIT).await;
            // El detalle de un fallo puede citar la petición: en el log, solo que ha fallado.
            let Some(decision) = out
                .ok()
                .and_then(|out| serde_json::from_str::<Value>(&out.text).ok())
            else {
                tracing::warn!("permiso ACP denegado: el daemon no dio una decisión válida");
                return AcpDecision::deny("omaBOT no pudo decidir la petición");
            };
            if decision["behavior"] != "allow" {
                let reason = decision["message"].as_str();
                return AcpDecision::deny(reason.unwrap_or("omaBOT lo ha denegado"));
            }
            // ACP no deja cambiar los argumentos: si omaBOT solo lo permite reescrito (como
            // admite Claude Code), el agente ejecutaría lo original.
            let updated = &decision["updatedInput"];
            let unchanged = updated.is_null()
                || updated.as_object().is_some_and(serde_json::Map::is_empty)
                || *updated == input;
            if !unchanged {
                tracing::warn!("permiso ACP denegado: omaBOT lo permitía con otros argumentos");
                return AcpDecision::deny("omaBOT solo lo permitía con otros argumentos");
            }
            AcpDecision {
                allow: true,
                reason: "permitido una vez".into(),
            }
        })
    }

    fn withdraw(&self, request_id: String) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let args = json!({"tool_name": "", "request_id": request_id, "withdraw": true});
            if crate::mcp::call_tool(&self.server, &self.tool, args, WITHDRAW_WAIT)
                .await
                .is_err()
            {
                tracing::warn!("no se pudo retirar una petición de permiso ACP; lo hará el daemon");
            }
        })
    }
}

/// ¿Dice `poll` (con plazo cero) que hay algo por leer? Una señal puede interrumpirla sin que el
/// agente haya escrito: el puente de permisos termina justo al decidir, y su SIGCHLD llega entonces
/// (#740). Se repite, hasta [`MAX_POLLS`] consultas en total. Si todas se interrumpen, o con
/// cualquier otro fallo, no se sabe, y cuenta como que sí: no se permite nada sin saberlo.
#[cfg(unix)]
fn has_input(mut poll: impl FnMut() -> std::io::Result<libc::c_int>) -> bool {
    for _ in 0..MAX_POLLS {
        match poll() {
            Ok(ready) => return ready != 0,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return true,
        }
    }
    true
}

/// Sin caracteres de control.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

struct Transport {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    frame: Vec<u8>,
    /// Mensajes que llegaron mientras se esperaba una decisión de permiso, y lo que ocupan.
    queued: VecDeque<Value>,
    queued_bytes: usize,
    /// Directorio de la sesión: contra él se resuelven las rutas de los permisos.
    cwd: PathBuf,
    /// Nombres de los servidores MCP que dio omaBOT en `mcpServers` ([`own_tool_call`]).
    own_servers: Vec<String>,
    session: Option<String>,
    /// Petición de permiso del agente sin responder.
    permission: Option<Value>,
    /// Pregunta abierta en omaBOT por esa petición ([`AcpPermission::request_id`]).
    asking: Option<String>,
    /// Identificadores de petición que ya ha usado el agente.
    seen: HashSet<String>,
    /// Nombre de cada herramienta por `toolCallId` ([`tool_name`]).
    tools: HashMap<String, &'static str>,
    /// Lo que ha dicho el agente de cada llamada sin acabar, como mucho [`MAX_CALLS`].
    calls: HashMap<String, Value>,
    /// Uso que informa el agente (#38): `usage` del final del turno y `usage_update`
    /// (contexto), si los manda. Partes aún inestables de ACP: si no llegan, nada.
    usage: crate::TurnUsage,
}

impl Transport {
    async fn send(&mut self, value: Value) -> Reply<()> {
        let mut line = serde_json::to_vec(&value).map_err(|_| "no se pudo serializar ACP")?;
        if line.len() > MAX_FRAME {
            return Err("mensaje ACP demasiado grande".into());
        }
        line.push(b'\n');
        self.input
            .write_all(&line)
            .await
            .map_err(|_| "falló la escritura al agente ACP".into())
    }

    /// El siguiente mensaje: primero los que quedaron en cola.
    async fn recv(&mut self) -> Reply<Value> {
        if let Some(message) = self.queued.pop_front() {
            if self.queued.is_empty() {
                self.queued_bytes = 0;
            }
            return Ok(message);
        }
        self.read().await.map(|(message, _)| message)
    }

    /// Lee un mensaje del agente y su tamaño. Se puede cancelar sin perder nada: lo leído a
    /// medias queda en `frame`.
    async fn read(&mut self) -> Reply<(Value, usize)> {
        loop {
            let buffer = self
                .output
                .fill_buf()
                .await
                .map_err(|_| "falló la lectura del agente ACP")?;
            if buffer.is_empty() {
                return Err("el agente ACP cerró la salida sin terminar".into());
            }
            let newline = buffer.iter().position(|byte| *byte == b'\n');
            let count = newline.map_or(buffer.len(), |index| index + 1);
            if self.frame.len() + count > MAX_FRAME + 1 {
                return Err("respuesta ACP demasiado grande".into());
            }
            self.frame.extend_from_slice(&buffer[..count]);
            self.output.consume(count);
            if newline.is_some() {
                let frame = std::mem::take(&mut self.frame);
                if frame.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let StrictJson(value) = serde_json::from_slice(&frame).map_err(
                    |_| "respuesta ACP no válida (JSON mal formado o con claves repetidas)",
                )?;
                if value["jsonrpc"] != "2.0" {
                    return Err("versión JSON-RPC no admitida".into());
                }
                return Ok((value, frame.len()));
            }
        }
    }

    /// Espera la decisión sin perder de vista al agente: si se cae, el turno acaba ya en vez de
    /// esperar a que alguien responda a una pregunta que no sirve. Lo que mande entretanto
    /// queda en cola, y si con ello retira la petición `id` (o nadie decide a tiempo), `None`.
    /// Un permiso aún no vale: antes de usarlo, [`Self::still_valid`].
    async fn wait_decision(
        &mut self,
        decision: BoxFuture<'_, AcpDecision>,
        id: &Value,
        call: &Value,
    ) -> Reply<Option<AcpDecision>> {
        if self.queued.iter().any(|m| self.withdraws(m, id, call)) {
            return Ok(None);
        }
        let decision = timeout(PERMISSION_WAIT, decision);
        tokio::pin!(decision);
        loop {
            let (message, size) = tokio::select! {
                biased;
                message = self.read() => message?,
                decision = &mut decision => return Ok(decision.ok()),
            };
            if self.queue(message, size, id, call)? {
                return Ok(None);
            }
        }
    }

    /// Deja en cola un mensaje que llega durante la petición `id`. Devuelve si la retira.
    fn queue(&mut self, message: Value, size: usize, id: &Value, call: &Value) -> Reply<bool> {
        let withdrawn = self.withdraws(&message, id, call);
        self.queued_bytes += size;
        if self.queued_bytes > MAX_TEXT {
            return Err("demasiados mensajes ACP durante un permiso".into());
        }
        self.queued.push_back(message);
        Ok(withdrawn)
    }

    /// ¿Queda algo del agente sin leer, aunque sea medio mensaje? Se le pregunta al sistema: el
    /// runtime puede tardar en enterarse de que ha llegado. Fuera de Unix no hay cómo, y por eso
    /// allí [`Self::decide`] no permite nada.
    fn unread(&self) -> bool {
        if !self.frame.is_empty() || !self.output.buffer().is_empty() {
            return true;
        }
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let mut pipe = libc::pollfd {
                fd: self.output.get_ref().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            has_input(|| {
                // SAFETY: `pipe` es un `pollfd` válido y el descriptor sigue abierto mientras viva
                // `self.output`. Con plazo cero no espera.
                match unsafe { libc::poll(&raw mut pipe, 1, 0) } {
                    -1 => Err(std::io::Error::last_os_error()),
                    ready => Ok(ready),
                }
            })
        }
        #[cfg(not(unix))]
        false
    }

    /// Punto que decide la carrera entre un permiso y su retirada. Lee todo lo que el agente haya
    /// mandado ya, y solo si nada retira la petición, el turno sigue vivo y los destinos son los
    /// que se preguntaron, el permiso vale. `None` si se retiró.
    ///
    /// Quien llama tiene que escribir la respuesta sin esperar a nada más: entre el último
    /// `unread` y el comienzo de esa escritura no hay ningún `await`. Lo que cambie desde aquí,
    /// también mientras se escribe, ya no se ve.
    async fn still_valid(
        &mut self,
        id: &Value,
        params: &Value,
        request: &AcpRequest,
        tx: &mpsc::Sender<EngineEvent>,
    ) -> Reply<Option<Result<(), &'static str>>> {
        loop {
            let now = permission_request(params, &self.cwd);
            if self.unread() {
                let Ok(message) = timeout(WITHDRAW_WAIT, self.read()).await else {
                    return Ok(Some(Err("el agente dejó un mensaje a medias")));
                };
                let (message, size) = message?;
                if self.queue(message, size, id, &params["toolCall"])? {
                    return Ok(None);
                }
                continue;
            }
            if tx.is_closed() {
                return Err("turno ACP cancelado".into());
            }
            return Ok(Some(match now {
                Ok(now) if now == *request => Ok(()),
                _ => Err("el destino cambió mientras se decidía"),
            }));
        }
    }

    /// ¿Deja `message` sin efecto la petición de permiso `id` sobre la llamada `call`? La cancela
    /// el agente, la repite, acaba el turno o la llamada avanza o cambia sin esperar.
    fn withdraws(&self, message: &Value, id: &Value, call: &Value) -> bool {
        let params = &message["params"];
        let same_call = |other: &Value| other["toolCallId"] == call["toolCallId"];
        match message["method"].as_str() {
            None => message["id"] == ID_PROMPT,
            Some("$/cancel_request") => params["requestId"] == *id,
            Some("session/request_permission") => {
                message["id"] == *id || same_call(&params["toolCall"])
            }
            Some("session/update") => {
                let update = &params["update"];
                self.right_session(params)
                    && matches!(
                        update["sessionUpdate"].as_str(),
                        Some("tool_call" | "tool_call_update")
                    )
                    && same_call(update)
                    && (!matches!(update["status"].as_str(), None | Some("pending"))
                        // El título (el primero) es solo descripción.
                        || CALL_FIELDS[1..]
                            .iter()
                            .any(|key| !update[*key].is_null() && update[*key] != call[*key]))
            }
            Some(_) => false,
        }
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Reply<()> {
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await
    }

    /// Espera la respuesta a la petición `id`. Mientras tanto atiende lo que pida el agente:
    /// en el turno (`ID_PROMPT`), actualizaciones y permisos; fuera de él (p. ej. la
    /// historia que repite `session/load`), nada.
    async fn response(
        &mut self,
        id: u64,
        tx: &mpsc::Sender<EngineEvent>,
        text: &mut String,
        approval: Option<&dyn AcpApproval>,
    ) -> Reply<Reply<Value>> {
        loop {
            let message = self.recv().await?;
            if let Some(method) = message["method"].as_str() {
                if let Some(request_id) = message.get("id") {
                    let valid = match request_id {
                        Value::String(id) => id.len() <= MAX_REQUEST_ID,
                        id => id.is_number(),
                    };
                    if !valid {
                        return Err("identificador de petición ACP no válido".into());
                    }
                    // Dos peticiones con el mismo identificador no se pueden distinguir: la
                    // respuesta a una valdría para la otra.
                    if self.seen.len() >= MAX_REQUESTS || !self.seen.insert(request_id.to_string())
                    {
                        return Err("el agente repitió un identificador de petición ACP".into());
                    }
                    if id == ID_PROMPT && method == "session/request_permission" {
                        self.permission(request_id.clone(), &message["params"], tx, approval)
                            .await?;
                    } else {
                        self.send(json!({
                            "jsonrpc":"2.0", "id":request_id,
                            "error":{"code":-32601, "message":"Method not found"}
                        }))
                        .await?;
                    }
                } else if id == ID_PROMPT && method == "session/update" {
                    self.update(&message["params"], tx, text).await?;
                }
                continue;
            }
            if message["id"].as_u64() != Some(id) {
                return Err("identificador de respuesta ACP inesperado".into());
            }
            if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
                let message = error["message"].as_str().unwrap_or_default();
                return Ok(Err(Fault {
                    message: "el agente rechazó la petición",
                    code: error["code"].as_i64(),
                    raw: format!("{message}\n{}", error["data"]),
                }));
            }
            return match message.get("result") {
                Some(result) => Ok(Ok(result.clone())),
                None => Err("respuesta ACP sin resultado ni error".into()),
            };
        }
    }

    async fn run(
        &mut self,
        session: &Session,
        tx: &mpsc::Sender<EngineEvent>,
        approval: Option<&dyn AcpApproval>,
    ) -> Reply<(String, String)> {
        let mut text = String::new();
        self.request(
            ID_INIT,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                },
                "clientInfo": {"name": "omabot", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
        .await?;
        let init = self.response(ID_INIT, tx, &mut text, None).await??;
        if init["protocolVersion"] != 1 {
            return Err("versión ACP no admitida".into());
        }
        let can_load = init["agentCapabilities"]["loadSession"] == true;

        // Recuperar la sesión del bot en este canal, si el agente sabe; si no, una nueva.
        let mut id = None;
        if let Some(resume) = session.resume.as_deref().filter(|_| can_load) {
            self.request(
                ID_LOAD,
                "session/load",
                json!({"sessionId": resume, "cwd": session.cwd, "mcpServers": session.mcp_servers}),
            )
            .await?;
            match self.response(ID_LOAD, tx, &mut text, None).await? {
                Ok(_) => id = Some(resume.to_owned()),
                Err(fault) => tracing::info!(
                    "ACP: no se pudo recuperar la sesión ({}); nueva",
                    fault.describe(&fault.raw)
                ),
            }
        }
        let id = match id {
            Some(id) => id,
            None => {
                self.request(
                    ID_NEW,
                    "session/new",
                    json!({"cwd": session.cwd, "mcpServers": session.mcp_servers}),
                )
                .await?;
                let result = self.response(ID_NEW, tx, &mut text, None).await??;
                result["sessionId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("el agente no devolvió una sesión ACP")?
                    .to_owned()
            }
        };
        self.session = Some(id.clone());
        // El modelo de la ficha, con la opción `model` de la sesión (ACP, `configOptions`). Si
        // el agente no la admite, se acaba el turno: con otro modelo no sería el bot pedido.
        if let Some(model) = session.model.as_deref() {
            self.request(
                ID_MODEL,
                "session/set_config_option",
                json!({"sessionId": id, "configId": "model", "value": model}),
            )
            .await?;
            if self.response(ID_MODEL, tx, &mut text, None).await?.is_err() {
                return Err("el agente no admite el modelo de la ficha del bot".into());
            }
        }
        tx.send(EngineEvent::SessionStarted {
            session_id: id.clone(),
        })
        .await
        .map_err(|_| "turno ACP cancelado")?;

        self.request(
            ID_PROMPT,
            "session/prompt",
            json!({"sessionId": id, "prompt": [{"type": "text", "text": session.prompt}]}),
        )
        .await?;
        let result = self.response(ID_PROMPT, tx, &mut text, approval).await??;
        let u = &result["usage"];
        if u.is_object() {
            let n = |k: &str| u[k].as_u64().unwrap_or(0);
            self.usage.input_tokens = n("inputTokens");
            self.usage.output_tokens = n("outputTokens");
            self.usage.cache_read_tokens = n("cachedReadTokens");
            self.usage.cache_write_tokens = n("cachedWriteTokens");
        }
        match result["stopReason"].as_str() {
            Some("end_turn") => Ok((text, id)),
            Some("cancelled") => Err("el agente canceló el turno".into()),
            Some("refusal") => Err("el agente rechazó el turno".into()),
            Some("max_tokens" | "max_turn_requests") => {
                Err("el agente alcanzó el límite del turno".into())
            }
            _ => Err("motivo de fin ACP no admitido".into()),
        }
    }

    fn right_session(&self, params: &Value) -> bool {
        self.session
            .as_deref()
            .is_some_and(|session| params["sessionId"].as_str() == Some(session))
    }

    /// Apunta lo que dice `update` de una llamada, por si luego pide permiso para ella.
    fn remember_call(&mut self, call_id: &str, update: &Value) {
        let starts = match update["sessionUpdate"].as_str() {
            Some("tool_call") => true,
            Some("tool_call_update") => false,
            _ => return,
        };
        if matches!(update["status"].as_str(), Some("completed" | "failed")) {
            self.calls.remove(call_id);
            return;
        }
        let said: serde_json::Map<String, Value> = CALL_FIELDS
            .iter()
            .filter(|key| !update[**key].is_null())
            .map(|key| ((*key).to_owned(), update[*key].clone()))
            .collect();
        let known = self.calls.get(call_id).filter(|_| !starts);
        let call = merge_call(known, &said.into());
        if self.calls.len() < MAX_CALLS || self.calls.contains_key(call_id) {
            self.calls.insert(call_id.to_owned(), call);
        }
    }

    async fn update(
        &mut self,
        params: &Value,
        tx: &mpsc::Sender<EngineEvent>,
        text: &mut String,
    ) -> Reply<()> {
        if !self.right_session(params) {
            return Ok(());
        }
        let update = &params["update"];
        let call_id = update["toolCallId"].as_str().unwrap_or_default().to_owned();
        self.remember_call(&call_id, update);
        let event = match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") if update["content"]["type"] == "text" => {
                let chunk = update["content"]["text"]
                    .as_str()
                    .ok_or("fragmento ACP no válido")?;
                if text.len() + chunk.len() > MAX_TEXT {
                    return Err("el turno ACP supera el límite de texto".into());
                }
                text.push_str(chunk);
                EngineEvent::Delta(chunk.into())
            }
            Some("tool_call") => {
                let tool = tool_name(update);
                self.tools.insert(call_id, tool);
                EngineEvent::ToolUse {
                    detail: tool_detail(update),
                    tool: tool.into(),
                }
            }
            Some("tool_call_update") => {
                let status = update["status"].as_str();
                let known = self.tools.get(&call_id).copied();
                match (status, known) {
                    (Some(s @ ("completed" | "failed")), known) => {
                        self.tools.remove(&call_id);
                        EngineEvent::ToolResult {
                            id: None,
                            tool: known.unwrap_or(UNKNOWN_TOOL).into(),
                            // Entera: un mensaje no pasa de `MAX_FRAME`, y recortarla aquí
                            // podría partir un secreto antes de que el daemon lo redacte.
                            output: tool_output(update),
                            is_error: s == "failed",
                        }
                    }
                    (_, None) if update["title"].is_string() => {
                        let tool = tool_name(update);
                        self.tools.insert(call_id, tool);
                        EngineEvent::ToolUse {
                            detail: tool_detail(update),
                            tool: tool.into(),
                        }
                    }
                    _ => return Ok(()),
                }
            }
            Some("usage_update") => {
                self.usage.context_tokens = update["used"].as_u64();
                self.usage.context_window = update["size"].as_u64();
                // Su `cost` es el acumulado de la sesión, no el del turno: no se apunta.
                return Ok(());
            }
            _ => return Ok(()),
        };
        tx.send(event)
            .await
            .map_err(|_| "turno ACP cancelado".into())
    }

    /// Atiende una petición de permiso: la decide ([`Self::decide`]) y elige una opción de una
    /// vez. Si el agente la retiró, se responde `cancelled` y el turno sigue.
    async fn permission(
        &mut self,
        id: Value,
        params: &Value,
        tx: &mpsc::Sender<EngineEvent>,
        approval: Option<&dyn AcpApproval>,
    ) -> Reply<()> {
        self.permission = Some(id.clone());
        let mut params = params.clone();
        if self.right_session(&params)
            && let Some(call) = params.get_mut("toolCall")
        {
            let known = call["toolCallId"].as_str().and_then(|c| self.calls.get(c));
            *call = merge_call(known, call);
        }
        let params = &params;
        let Some(mut decision) = self.decide(&id, params, tx, approval).await? else {
            self.permission_cancelled(id, "la petición se retiró antes de decidirse")
                .await?;
            self.permission = None;
            return Ok(());
        };
        let options = params["options"]
            .as_array()
            .filter(|_| self.right_session(params));
        // Solo valen opciones de una vez con identificador inequívoco.
        let once = |kind: &str| {
            let options = options?;
            options
                .iter()
                .filter(|option| option["kind"] == kind)
                .filter_map(|option| option["optionId"].as_str())
                .find(|id| options.iter().filter(|o| o["optionId"] == **id).count() == 1)
        };
        let mut selected = decision.allow.then(|| once("allow_once")).flatten();
        if decision.allow && selected.is_none() {
            decision = AcpDecision::deny("el agente no ofrece permitirlo una sola vez");
            self.notice_denied(tx, "denegada", &decision.reason, None)
                .await?;
        }
        selected = selected.or_else(|| once("reject_once"));
        match selected {
            Some(option) => {
                let outcome = json!({"outcome":"selected", "optionId":option});
                self.permission_result(id, outcome, &decision.reason)
                    .await?;
                self.permission = None;
                Ok(())
            }
            None => {
                self.notice_denied(tx, "denegada", &decision.reason, None)
                    .await?;
                self.permission_cancelled(id, &decision.reason).await?;
                self.permission = None;
                // Algunos agentes ACP no ofrecen `reject_once`. Se les responde `cancelled`
                // con el motivo, pero la denegación de una llamada no debe abortar todo el
                // turno: el agente puede continuar con otra ruta autorizada.
                Ok(())
            }
        }
    }

    /// Comprueba la petición y la pregunta. `None` si el agente la retiró mientras esperaba. Si
    /// la permite, hay que responder al agente sin esperar a nada más ([`Self::still_valid`]).
    async fn decide(
        &mut self,
        id: &Value,
        params: &Value,
        tx: &mpsc::Sender<EngineEvent>,
        approval: Option<&dyn AcpApproval>,
    ) -> Reply<Option<AcpDecision>> {
        // Una herramienta de un servidor de omaBOT no se pregunta: su token ya la limita.
        if self.right_session(params)
            && let Some(own) = own_tool_call(params, &self.own_servers)
        {
            return Ok(Some(match own {
                Ok(_) => AcpDecision {
                    allow: true,
                    reason: "herramienta de omaBOT".into(),
                },
                Err(why) => {
                    let title = params["toolCall"]["title"].as_str();
                    self.notice_denied(tx, "denegada sin preguntar", why, title)
                        .await?;
                    AcpDecision::deny(format!("omaBOT lo deniega sin preguntar: {why}"))
                }
            }));
        }
        let checked = if self.right_session(params) {
            permission_request(params, &self.cwd)
        } else {
            Err("es de otra sesión")
        };
        // Sin poder mirar la tubería ([`Self::unread`]) no se sabría si la petición sigue en pie.
        let checked = if cfg!(unix) {
            checked
        } else {
            Err("en este sistema no se puede comprobar si el agente la ha retirado")
        };
        let (request, approval) = match (checked, approval) {
            (Ok(request), Some(approval)) => (request, approval),
            (checked, _) => {
                let why = checked.err().unwrap_or("omaBOT no tiene quién lo decida");
                let title = params["toolCall"]["title"].as_str();
                self.notice_denied(tx, "denegada sin preguntar", why, title)
                    .await?;
                return Ok(Some(AcpDecision::deny(format!(
                    "omaBOT lo deniega sin preguntar: {why}"
                ))));
            }
        };
        let request_id = uuid::Uuid::now_v7().to_string();
        let permission = AcpPermission {
            session_id: self.session.clone().unwrap_or_default(),
            request_id: request_id.clone(),
            call_id: request.call_id.clone(),
            operation: request.operation.clone(),
            description: request.description.clone(),
        };
        self.asking = Some(request_id.clone());
        let decision = self
            .wait_decision(approval.decide(permission), id, &params["toolCall"])
            .await?;
        let Some(decision) = decision else {
            let _ = timeout(WITHDRAW_WAIT, approval.withdraw(request_id)).await;
            self.asking = None;
            return Ok(None);
        };
        self.asking = None;
        if !decision.allow {
            return Ok(Some(decision));
        }
        match self.still_valid(id, params, &request, tx).await? {
            None => Ok(None),
            Some(Ok(())) => Ok(Some(decision)),
            Some(Err(why)) => {
                self.notice_denied(tx, "denegada tras permitirla", why, None)
                    .await?;
                Ok(Some(AcpDecision::deny(format!(
                    "omaBOT lo deniega: {why}. Pide el permiso otra vez"
                ))))
            }
        }
    }

    /// Avisa a la persona de una petición que deniega el propio motor. El título es lo que dice
    /// el agente: se enseña como tal, y solo si cabe entero (recortado, un secreto a medias no se
    /// reconocería al redactar).
    async fn notice_denied(
        &self,
        tx: &mpsc::Sender<EngineEvent>,
        how: &str,
        why: &str,
        title: Option<&str>,
    ) -> Reply<()> {
        let mut detail = format!("petición de permiso {how}: {why}");
        if let Some(title) = title.filter(|t| !t.trim().is_empty() && t.chars().count() <= 200) {
            detail.push_str(&format!(
                ". Descripción del agente, sin comprobar: «{}»",
                clean(title)
            ));
        }
        tx.send(EngineEvent::Notice {
            kind: NOTICE_DENIED.into(),
            detail,
        })
        .await
        .map_err(|_| "turno ACP cancelado".into())
    }

    /// Respuesta a un permiso, con el motivo en `_meta` (el hueco de ACP para extensiones).
    async fn permission_result(&mut self, id: Value, outcome: Value, reason: &str) -> Reply<()> {
        self.send(json!({
            "jsonrpc":"2.0",
            "id":id,
            "result":{"outcome":outcome, "_meta":{"omabot":{"reason":reason}}},
        }))
        .await
    }

    async fn permission_cancelled(&mut self, id: Value, reason: &str) -> Reply<()> {
        self.permission_result(id, json!({"outcome":"cancelled"}), reason)
            .await
    }

    async fn cancel(&mut self) {
        if let Some(id) = self.permission.take() {
            let _ = self.permission_cancelled(id, "el turno se canceló").await;
        }
        if let Some(session) = self.session.take() {
            let _ = self
                .send(json!({
                    "jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}
                }))
                .await;
            while let Ok(message) = self.recv().await {
                if message["id"] == ID_PROMPT && message.get("method").is_none() {
                    break;
                }
                if message["method"] == "session/request_permission"
                    && let Some(id) = message.get("id")
                {
                    let _ = self
                        .permission_cancelled(id.clone(), "el turno se canceló")
                        .await;
                }
            }
        }
    }
}

/// Herramienta de una llamada de la que no se sabe el tipo.
const UNKNOWN_TOOL: &str = "Herramienta ACP";

/// Nombre fijo de una herramienta, por su tipo: el mismo con el que se pide permiso. El título
/// del agente no vale: el nombre no se redacta, y podría hacerse pasar por otra herramienta.
fn tool_name(update: &Value) -> &'static str {
    match update["kind"].as_str() {
        Some("execute") => "Bash",
        Some("read") => "Read",
        Some("edit") => "Edit",
        Some("delete") => "Delete",
        Some("move") => "Move",
        Some("search") => "Grep",
        Some("fetch") => "WebFetch",
        _ => UNKNOWN_TOOL,
    }
}

/// Resumen de una herramienta para la línea de tiempo: la orden, la ruta o lo que dice el agente.
/// Va entero y sin redactar: de las dos cosas, en ese orden, se ocupa el daemon.
fn tool_detail(update: &Value) -> String {
    let detail = [
        &update["rawInput"]["command"],
        &update["locations"][0]["path"],
        &update["title"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .unwrap_or_default();
    if detail.len() > MAX_DETAIL {
        return "(demasiado largo: no se enseña)".into();
    }
    clean(detail)
}

/// Texto del resultado de una herramienta (`content` de tipo texto, o la salida en bruto).
fn tool_output(update: &Value) -> String {
    let text: Vec<&str> = update["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b["content"]["text"].as_str().or(b["text"].as_str()))
                .collect()
        })
        .unwrap_or_default();
    if !text.is_empty() {
        return text.join("\n");
    }
    match &update["rawOutput"] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests;
