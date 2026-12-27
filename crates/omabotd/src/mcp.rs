//! Servidor MCP por stdio: `omabotd mcp --bot <id> [--socket <ruta>]`.
//!
//! Lo lanza el motor (Claude Code, Codex…) durante un turno. Habla JSON-RPC 2.0 por stdin y
//! stdout (un mensaje por línea) y reenvía cada petición de herramientas al daemon por el
//! socket de herramientas (#113), autenticándose con el token de `$OMABOT_TOOL_TOKEN`.
//!
//! Implementación mínima a mano en lugar de `rmcp`: solo hacen falta `initialize`, `ping`,
//! `tools/list` y `tools/call`; así no entra tokio ni dependencias nuevas en este camino y
//! el servidor arranca en milisegundos. Es síncrono: cada `tools/call` va en su hilo con su
//! propia conexión al daemon, para que una herramienta lenta no bloquee al resto.
//!
//! Stdout es solo para JSON-RPC; los diagnósticos van a stderr. El token nunca se registra.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use omabot_proto::{
    BotId, ClientMessage, ENV_TOOL_TOKEN, ErrorCode, Reply, Request, ServerMessage, ToolSpec,
    ToolToken, to_line, transport::LocalStream,
};
use serde_json::{Value, json};

/// Versiones de MCP que entiende el servidor, de la más nueva a la más antigua.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

// Códigos JSON-RPC.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
/// Token inválido o caducado (rango reservado a la implementación).
pub const UNAUTHORIZED: i64 = -32001;

/// Resultado de una herramienta según el daemon.
#[derive(Clone, PartialEq)]
pub struct CallResult {
    pub text: String,
    pub data: Option<Value>,
    pub is_error: bool,
}

impl std::fmt::Debug for CallResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallResult")
            .field("is_error", &self.is_error)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackendError {
    /// El daemon respondió con un error.
    Daemon { code: ErrorCode, message: String },
    /// No se pudo hablar con el daemon.
    Io(String),
}

/// A quién se reenvían las herramientas. En producción, el daemon por el socket.
pub trait Backend: Send + Sync + 'static {
    fn list_tools(&self) -> Result<Vec<ToolSpec>, BackendError>;
    fn call_tool(&self, name: &str, args: Value) -> Result<CallResult, BackendError>;
}

/// Capa JSON-RPC/MCP, sin E/S propia: recibe una línea y devuelve la respuesta (si toca).
pub struct McpServer<B> {
    backend: B,
    bot_id: BotId,
}

impl<B: Backend> McpServer<B> {
    pub fn new(backend: B, bot_id: BotId) -> Self {
        Self { backend, bot_id }
    }

    /// Procesa un mensaje. `None` para notificaciones y respuestas del cliente.
    pub fn handle_line(&self, line: &str) -> Option<Value> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(error(
                    Value::Null,
                    PARSE_ERROR,
                    &format!("JSON inválido: {e}"),
                ));
            }
        };
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // Respuestas a peticiones nuestras (no hacemos ninguna) o basura.
            return match (&id, msg.get("result").or(msg.get("error"))) {
                (Some(_), Some(_)) => None,
                _ => Some(error(
                    id.unwrap_or(Value::Null),
                    INVALID_REQUEST,
                    "falta method",
                )),
            };
        };
        if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return id.map(|id| error(id, INVALID_REQUEST, "se espera jsonrpc 2.0"));
        }
        // Notificaciones (`notifications/initialized`, `notifications/cancelled`…): sin respuesta.
        let id = id?;
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        Some(match self.dispatch(method, &params) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => error(id, code, &message),
        })
    }

    /// ¿Conviene atender este mensaje en un hilo aparte?
    pub fn is_slow(line: &str) -> bool {
        serde_json::from_str::<Value>(line)
            .is_ok_and(|v| v.get("method").and_then(Value::as_str) == Some("tools/call"))
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        match method {
            "initialize" => Ok(self.initialize(params)),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let tools = self.backend.list_tools().map_err(rpc_error)?;
                Ok(json!({
                    "tools": tools.into_iter().map(|t| json!({
                        "name": t.name,
                        "description": t.description,
                        "inputSchema": t.input_schema,
                    })).collect::<Vec<_>>()
                }))
            }
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or((INVALID_PARAMS, "tools/call sin name".to_owned()))?;
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                match self.backend.call_tool(name, args) {
                    Ok(r) => {
                        // Claude Code solo acepta un bloque de texto en la herramienta de
                        // permisos: con `structuredContent` rechaza la decisión (#450).
                        let data = (name != crate::tools::APPROVAL_PROMPT_TOOL)
                            .then_some(r.data)
                            .flatten();
                        let mut result = tool_result(&r.text, data, r.is_error);
                        if name == "browser_screenshot"
                            && !r.is_error
                            && let Some(data) = result["structuredContent"]
                                .as_object_mut()
                                .and_then(|object| object.remove("browser_jpeg"))
                            && data.as_str().is_some_and(|s| {
                                s.starts_with("/9j/")
                                    && s.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'+' | b'=')
                                    })
                            })
                            && let Some(content) = result["content"].as_array_mut()
                        {
                            content.push(json!({
                                "type":"image", "mimeType":"image/jpeg", "data":data
                            }));
                        }
                        Ok(result)
                    }
                    // El modelo debe ver estos fallos para poder corregirse o pedir ayuda.
                    Err(BackendError::Daemon {
                        code: ErrorCode::Forbidden,
                        message,
                    }) => Ok(tool_result(
                        &format!("Permiso denegado: {message}"),
                        None,
                        true,
                    )),
                    Err(BackendError::Daemon {
                        code: ErrorCode::BadRequest,
                        message,
                    }) => Ok(tool_result(&message, None, true)),
                    Err(e) => Err(rpc_error(e)),
                }
            }
            _ => Err((METHOD_NOT_FOUND, format!("método desconocido: {method}"))),
        }
    }

    fn initialize(&self, params: &Value) -> Value {
        // Negociación: si pide una versión que conocemos, esa; si no, la más nueva.
        let requested = params.get("protocolVersion").and_then(Value::as_str);
        let version = requested
            .filter(|v| SUPPORTED_PROTOCOL_VERSIONS.contains(v))
            .unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0]);
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {
                "name": "omabot",
                "title": "omaBOT",
                "version": crate::DAEMON_VERSION,
            },
            "instructions": format!(
                "Herramientas de omaBOT para el bot {}. Actúan en nombre de ese bot y solo \
                 aparecen las que tiene permitidas.",
                self.bot_id
            ),
        })
    }
}

pub(crate) fn tool_result(text: &str, data: Option<Value>, is_error: bool) -> Value {
    let mut r = json!({
        "content": [{"type": "text", "text": text}],
        "isError": is_error,
    });
    if let Some(Value::Object(mut data)) = data {
        // Hay clientes MCP (opencode) que, si hay `structuredContent`, solo enseñan eso al
        // modelo: sin el texto, `browser_read` llegaba como `{"untrusted":true}`.
        data.entry("text").or_insert_with(|| text.into());
        r["structuredContent"] = data.into();
    }
    r
}

fn rpc_error(e: BackendError) -> (i64, String) {
    match e {
        BackendError::Daemon {
            code: ErrorCode::Unauthorized,
            message,
        } => (UNAUTHORIZED, message),
        BackendError::Daemon {
            code: ErrorCode::NotFound,
            message,
        } => (INVALID_PARAMS, message),
        BackendError::Daemon { code, message } => (INTERNAL_ERROR, format!("{code:?}: {message}")),
        BackendError::Io(m) => (
            INTERNAL_ERROR,
            format!("no se pudo hablar con omabotd: {m}"),
        ),
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

// ───────────────────────────── Socket ─────────────────────────────

/// Reenvía al daemon por el socket de herramientas: una conexión por petición.
pub struct SocketBackend {
    socket: PathBuf,
    token: ToolToken,
    bot_id: BotId,
}

impl SocketBackend {
    pub fn new(socket: PathBuf, token: ToolToken, bot_id: BotId) -> Self {
        Self {
            socket,
            token,
            bot_id,
        }
    }

    fn request(&self, req: Request) -> Result<Reply, BackendError> {
        let io = |e: std::io::Error| BackendError::Io(e.to_string());
        let mut stream = LocalStream::connect(&self.socket).map_err(io)?;
        // Sin `hello`: el socket de herramientas solo admite `tool_list` y `tool_call` (#113).
        let out = to_line(&ClientMessage { id: 1, req });
        stream.write_all(out.as_bytes()).map_err(io)?;
        let mut lines = BufReader::new(stream).lines();
        loop {
            let line = lines
                .next()
                .ok_or_else(|| BackendError::Io("el daemon cerró la conexión".into()))?
                .map_err(io)?;
            let Ok(ServerMessage::Reply { id, reply }) = serde_json::from_str(&line) else {
                continue;
            };
            match (id, reply) {
                // También los que el daemon no puede atar a la petición (`id` 0).
                (_, Reply::Error { code, message, .. }) => {
                    return Err(BackendError::Daemon { code, message });
                }
                (1, reply) => return Ok(reply),
                _ => {}
            }
        }
    }
}

impl Backend for SocketBackend {
    fn list_tools(&self) -> Result<Vec<ToolSpec>, BackendError> {
        match self.request(Request::ToolList {
            token: self.token.clone(),
            bot_id: self.bot_id,
        })? {
            Reply::Tools { tools } => Ok(tools),
            _ => Err(BackendError::Io(
                "respuesta inesperada del daemon al listar herramientas".into(),
            )),
        }
    }

    fn call_tool(&self, name: &str, args: Value) -> Result<CallResult, BackendError> {
        match self.request(Request::ToolCall {
            token: self.token.clone(),
            bot_id: self.bot_id,
            name: name.to_owned(),
            args,
        })? {
            Reply::ToolResult {
                text,
                data,
                is_error,
            } => Ok(CallResult {
                text,
                data,
                is_error,
            }),
            _ => Err(BackendError::Io(
                "respuesta inesperada del daemon al llamar a una herramienta".into(),
            )),
        }
    }
}

// ───────────────────────────── Proceso ─────────────────────────────

const USAGE: &str = "uso: omabotd mcp --bot <id> [--socket <ruta>]  (token en $OMABOT_TOOL_TOKEN)";

/// Punto de entrada de `omabotd mcp`. `args` son los argumentos tras `mcp`.
pub fn main(args: &[String]) -> ExitCode {
    let mut bot = None;
    let mut socket = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--bot" => bot = it.next().and_then(|v| v.parse::<BotId>().ok()),
            "--socket" => socket = it.next().map(PathBuf::from),
            "-h" | "--help" => {
                eprintln!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("argumento desconocido: {a}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(bot_id) = bot else {
        eprintln!("falta --bot <id> válido\n{USAGE}");
        return ExitCode::from(2);
    };
    let Some(token) = std::env::var(ENV_TOOL_TOKEN).ok().filter(|t| !t.is_empty()) else {
        eprintln!("falta ${ENV_TOOL_TOKEN}: este servidor solo lo lanza omabotd en un turno");
        return ExitCode::from(2);
    };
    // Si algo lo cita en el log, sale redactado (#73).
    crate::redact::remember_process_secret(&token);
    let socket = socket.unwrap_or_else(|| {
        omabot_proto::paths::tools_socket_path(&omabot_proto::paths::socket_path())
    });
    let backend = SocketBackend::new(socket, ToolToken::new(token), bot_id);
    serve_stdio(Arc::new(McpServer::new(backend, bot_id)));
    ExitCode::SUCCESS
}

/// Bucle de stdin a stdout hasta EOF.
fn serve_stdio<B: Backend>(server: Arc<McpServer<B>>) {
    let stdout = Arc::new(Mutex::new(std::io::stdout()));
    let write = |out: &Mutex<std::io::Stdout>, v: Value| {
        let mut line = v.to_string();
        line.push('\n');
        let mut out = out.lock().unwrap_or_else(|p| p.into_inner());
        let _ = out.write_all(line.as_bytes()).and_then(|()| out.flush());
    };
    let mut workers = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if McpServer::<B>::is_slow(&line) {
            let (server, stdout) = (server.clone(), stdout.clone());
            workers.push(std::thread::spawn(move || {
                if let Some(resp) = server.handle_line(&line) {
                    write(&stdout, resp);
                }
            }));
            workers.retain(|w| !w.is_finished());
        } else if let Some(resp) = server.handle_line(&line) {
            write(&stdout, resp);
        }
    }
    // EOF: el motor ha terminado; se dejan acabar las llamadas en curso.
    for w in workers {
        let _ = w.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl Backend for Fake {
        fn list_tools(&self) -> Result<Vec<ToolSpec>, BackendError> {
            Ok(vec![ToolSpec {
                name: "omabot_ping".into(),
                description: "ping".into(),
                input_schema: json!({"type": "object"}),
            }])
        }

        fn call_tool(&self, name: &str, args: Value) -> Result<CallResult, BackendError> {
            let daemon = |code, message: &str| {
                Err(BackendError::Daemon {
                    code,
                    message: message.into(),
                })
            };
            match name {
                "omabot_ping" => Ok(CallResult {
                    text: format!("pong {args}"),
                    data: Some(json!({"pong": true})),
                    is_error: false,
                }),
                "browser_screenshot" => Ok(CallResult {
                    text: "Captura no fiable".into(),
                    data: Some(json!({"untrusted":true,"browser_jpeg":"/9j/2Q=="})),
                    is_error: false,
                }),
                "approval_prompt" => Ok(CallResult {
                    text: r#"{"behavior":"allow","updatedInput":{}}"#.into(),
                    data: Some(json!({"behavior":"allow","updatedInput":{}})),
                    is_error: false,
                }),
                "forbidden" => daemon(ErrorCode::Forbidden, "sin permiso"),
                "unauthorized" => daemon(ErrorCode::Unauthorized, "token caducado"),
                "bad" => daemon(ErrorCode::BadRequest, "args mal"),
                "down" => Err(BackendError::Io("conexión rechazada".into())),
                _ => daemon(ErrorCode::NotFound, "desconocida"),
            }
        }
    }

    fn server() -> McpServer<Fake> {
        McpServer::new(Fake, uuid::Uuid::nil())
    }

    fn req(id: i64, method: &str, params: Value) -> String {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
    }

    #[test]
    fn browser_screenshot_returns_a_native_mcp_image() {
        let r = server()
            .handle_line(&req(
                1,
                "tools/call",
                json!({"name":"browser_screenshot","arguments":{}}),
            ))
            .unwrap();
        assert_eq!(r["result"]["content"][1]["type"], "image");
        assert_eq!(r["result"]["content"][1]["mimeType"], "image/jpeg");
        let structured = &r["result"]["structuredContent"];
        assert_eq!(structured["untrusted"], true);
        assert!(structured.get("browser_jpeg").is_none());
        // El texto va también aquí, para los clientes que solo enseñan `structuredContent`.
        assert_eq!(structured["text"], r["result"]["content"][0]["text"]);
    }

    #[test]
    fn approval_prompt_answers_with_a_single_text_block() {
        let r = server()
            .handle_line(&req(
                1,
                "tools/call",
                json!({"name":"approval_prompt","arguments":{}}),
            ))
            .unwrap();
        let result = &r["result"];
        assert_eq!(result["content"].as_array().unwrap().len(), 1);
        assert_eq!(result["content"][0]["type"], "text");
        let decision: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(decision["behavior"], "allow");
        assert!(result.get("structuredContent").is_none());
    }

    #[test]
    fn initialize_negotiates_version() {
        let s = server();
        let r = s
            .handle_line(&req(
                1,
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": {},
                       "clientInfo": {"name": "t", "version": "0"}}),
            ))
            .unwrap();
        assert_eq!(r["id"], 1);
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["serverInfo"]["name"], "omabot");
        assert_eq!(r["result"]["capabilities"]["tools"]["listChanged"], false);

        let r = s
            .handle_line(&req(
                2,
                "initialize",
                json!({"protocolVersion": "1999-01-01"}),
            ))
            .unwrap();
        assert_eq!(
            r["result"]["protocolVersion"],
            SUPPORTED_PROTOCOL_VERSIONS[0]
        );
    }

    #[test]
    fn notifications_and_client_responses_get_no_reply() {
        let s = server();
        let n = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
        assert_eq!(s.handle_line(&n), None);
        let n = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                       "params": {"requestId": 3}})
        .to_string();
        assert_eq!(s.handle_line(&n), None);
        let resp = json!({"jsonrpc": "2.0", "id": 9, "result": {}}).to_string();
        assert_eq!(s.handle_line(&resp), None);
    }

    #[test]
    fn tools_list_and_call() {
        let s = server();
        let r = s.handle_line(&req(3, "tools/list", json!({}))).unwrap();
        assert_eq!(r["result"]["tools"][0]["name"], "omabot_ping");
        assert_eq!(r["result"]["tools"][0]["inputSchema"]["type"], "object");

        let r = s
            .handle_line(&req(
                4,
                "tools/call",
                json!({"name": "omabot_ping", "arguments": {"a": 1}}),
            ))
            .unwrap();
        assert_eq!(r["result"]["isError"], false);
        assert_eq!(r["result"]["content"][0]["type"], "text");
        assert_eq!(r["result"]["content"][0]["text"], r#"pong {"a":1}"#);
        assert_eq!(r["result"]["structuredContent"]["pong"], true);

        // Sin arguments: objeto vacío.
        let r = s
            .handle_line(&req(5, "tools/call", json!({"name": "omabot_ping"})))
            .unwrap();
        assert_eq!(r["result"]["content"][0]["text"], "pong {}");
    }

    #[test]
    fn call_errors() {
        let s = server();
        let call = |name: &str| {
            s.handle_line(&req(7, "tools/call", json!({"name": name})))
                .unwrap()
        };
        let r = call("forbidden");
        assert_eq!(r["result"]["isError"], true);
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Permiso denegado")
        );
        assert_eq!(call("bad")["result"]["isError"], true);
        assert_eq!(call("unauthorized")["error"]["code"], UNAUTHORIZED);
        assert_eq!(call("nope")["error"]["code"], INVALID_PARAMS);
        assert_eq!(call("down")["error"]["code"], INTERNAL_ERROR);
        let r = s.handle_line(&req(8, "tools/call", json!({}))).unwrap();
        assert_eq!(r["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn protocol_errors() {
        let s = server();
        let r = s.handle_line("{no es json").unwrap();
        assert_eq!(r["error"]["code"], PARSE_ERROR);
        assert_eq!(r["id"], Value::Null);
        let r = s.handle_line(&req(1, "resources/list", json!({}))).unwrap();
        assert_eq!(r["error"]["code"], METHOD_NOT_FOUND);
        let r = s.handle_line(r#"{"jsonrpc":"2.0","id":2}"#).unwrap();
        assert_eq!(r["error"]["code"], INVALID_REQUEST);
        let r = s
            .handle_line(r#"{"jsonrpc":"1.0","id":3,"method":"ping"}"#)
            .unwrap();
        assert_eq!(r["error"]["code"], INVALID_REQUEST);
        let r = s.handle_line(&req(4, "ping", Value::Null)).unwrap();
        assert_eq!(r["result"], json!({}));
        // Los ids de texto se respetan.
        let r = s
            .handle_line(r#"{"jsonrpc":"2.0","id":"abc","method":"ping"}"#)
            .unwrap();
        assert_eq!(r["id"], "abc");
    }

    #[test]
    fn slow_detection() {
        assert!(McpServer::<Fake>::is_slow(&req(1, "tools/call", json!({}))));
        assert!(!McpServer::<Fake>::is_slow(&req(
            1,
            "tools/list",
            json!({})
        )));
    }
}
