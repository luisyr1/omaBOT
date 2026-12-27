//! Servidores MCP que el daemon ofrece al motor durante un turno.
//!
//! El daemon describe cada servidor con [`McpServer`] (programa, argumentos, entorno y
//! herramientas permitidas) y cada motor lo traduce a su mecanismo:
//!
//! - Claude Code: `--mcp-config <json>` y `--allowedTools mcp__<servidor>__<herramienta>`.
//! - Codex: overrides `-c mcp_servers.<servidor>.…` con `env_vars` y `enabled_tools`.
//! - Motor falso: [`call_tool`], un cliente MCP mínimo que recorre el mismo camino.
//!
//! El entorno del servidor puede llevar secretos (el token del turno). Nunca va en la línea
//! de órdenes, que cualquier usuario puede leer en `/proc`: se pone en el entorno del proceso
//! del motor y el motor lo hereda al servidor MCP.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// Versión del protocolo MCP que pide el cliente mínimo.
pub const MCP_CLIENT_PROTOCOL: &str = "2025-11-25";

/// Un servidor MCP por stdio para el turno.
#[derive(Clone, Default)]
pub struct McpServer {
    /// Nombre corto y estable (`omabot`). Forma los nombres `mcp__<name>__<tool>` de Claude.
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    /// Variables de entorno para el servidor. Pueden ser secretas: `Debug` solo enseña claves.
    pub env: Vec<(String, String)>,
    /// Herramientas que el bot puede usar en este turno (sin prefijo).
    pub tools: Vec<String>,
    /// Herramienta del servidor que responde a las peticiones de permiso del propio motor
    /// (#70), sin prefijo. Solo la usa Claude Code (`--permission-prompt-tool`); no va en
    /// `tools`: el modelo no la tiene autorizada.
    pub permission_prompt_tool: Option<String>,
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env", &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field("tools", &self.tools)
            .field("permission_prompt_tool", &self.permission_prompt_tool)
            .finish()
    }
}

/// Presupuesto del motor para el traspaso: la hora que omabotd concede a la persona entre
/// aceptar, usar la ventana y volver a abrirla (`handoff::TOTAL_TIME`), más los arranques.
pub(crate) const BROWSER_HANDOFF_WAIT: Duration = Duration::from_secs(65 * 60);

/// Presupuesto de las herramientas que esperan a los controles del daemon: la cola de
/// compilación y hasta 30 min de `check.sh`. Con el plazo por defecto del motor, un control
/// largo o en cola se cortaba sin veredicto y el bot no podía publicar (#517).
pub(crate) const CHECKS_WAIT: Duration = Duration::from_secs(60 * 60);

/// Herramientas que pueden esperar a los controles del daemon.
const CHECK_TOOLS: [&str; 2] = ["task_check", "task_commit_push"];

impl McpServer {
    pub(crate) fn has_browser_handoff(&self) -> bool {
        self.tools.iter().any(|tool| tool == "browser_handoff")
    }

    /// Plazo largo que necesita alguna de sus herramientas, si lo necesita.
    pub(crate) fn tool_wait(&self) -> Option<Duration> {
        let checks = self
            .tools
            .iter()
            .any(|tool| CHECK_TOOLS.contains(&tool.as_str()))
            .then_some(CHECKS_WAIT);
        let handoff = self.has_browser_handoff().then_some(BROWSER_HANDOFF_WAIT);
        checks.max(handoff)
    }

    /// Nombres con los que Claude Code expone sus herramientas.
    pub fn claude_tool_names(&self) -> Vec<String> {
        self.tools
            .iter()
            .map(|t| format!("mcp__{}__{t}", self.name))
            .collect()
    }

    /// Nombre de Claude Code de la herramienta de permisos (`mcp__<servidor>__<herramienta>`).
    pub fn claude_permission_prompt_tool(&self) -> Option<String> {
        self.permission_prompt_tool
            .as_ref()
            .map(|t| format!("mcp__{}__{t}", self.name))
    }

    /// Entrada `mcpServers` de Claude Code. No incluye `env`: el servidor lo hereda del
    /// proceso `claude`, así el secreto no aparece en la línea de órdenes.
    pub fn claude_entry(&self) -> Value {
        let mut entry = json!({
            "type": "stdio",
            "command": self.command,
            "args": self.args,
        });
        if let Some(wait) = self.tool_wait() {
            entry["timeout"] = json!(wait.as_millis() as u64);
        }
        entry
    }

    /// Overrides `-c` de Codex para este servidor (sin secretos: `env_vars` solo nombra las
    /// variables que Codex debe reenviar desde su propio entorno).
    pub fn codex_overrides(&self) -> Vec<String> {
        let key = format!("mcp_servers.{}", self.name);
        let toml_list = |items: &mut dyn Iterator<Item = &str>| {
            let quoted: Vec<String> = items.map(toml_string).collect();
            format!("[{}]", quoted.join(","))
        };
        let mut overrides = vec![
            format!(
                "{key}.command={}",
                toml_string(&self.command.to_string_lossy())
            ),
            format!(
                "{key}.args={}",
                toml_list(&mut self.args.iter().map(String::as_str))
            ),
            format!(
                "{key}.env_vars={}",
                toml_list(&mut self.env.iter().map(|(k, _)| k.as_str()))
            ),
            format!(
                "{key}.enabled_tools={}",
                toml_list(&mut self.tools.iter().map(String::as_str))
            ),
            // Codex pide aprobación para las herramientas MCP y omaBOT lo lanza sin
            // aprobaciones interactivas: sin esto fallan todas (#464). Las herramientas ya
            // vienen filtradas por capacidades y los efectos pasan por los suelos del daemon.
            format!("{key}.default_tools_approval_mode=\"approve\""),
        ];
        if let Some(wait) = self.tool_wait() {
            overrides.push(format!("{key}.tool_timeout_sec={}", wait.as_secs()));
        }
        overrides
    }
}

/// Cadena TOML básica (comillas dobles con escapes JSON, que TOML acepta).
fn toml_string(s: &str) -> String {
    Value::String(s.to_owned())
        .to_string()
        .replace('\u{7f}', "\\u007f")
}

/// Resultado de [`call_tool`].
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallOutcome {
    /// Herramientas que anunció `tools/list`.
    pub listed: Vec<String>,
    /// Texto concatenado del contenido devuelto.
    pub text: String,
    pub is_error: bool,
}

/// Cliente MCP mínimo: lanza el servidor, inicializa, lista y llama a una herramienta.
///
/// Lo usa el motor falso para probar el camino completo motor → `omabotd mcp` → daemon.
pub async fn call_tool(
    server: &McpServer,
    tool: &str,
    arguments: Value,
    timeout: Duration,
) -> Result<ToolCallOutcome, String> {
    tokio::time::timeout(timeout, call_tool_inner(server, tool, arguments))
        .await
        .map_err(|_| "el servidor MCP no respondió a tiempo".to_owned())?
}

async fn call_tool_inner(
    server: &McpServer,
    tool: &str,
    arguments: Value,
) -> Result<ToolCallOutcome, String> {
    let mut command = Command::new(&server.command);
    command
        .args(&server.args)
        .envs(server.env.iter().map(|(k, v)| (k, v)));
    let contained = cfg!(target_os = "linux");
    let (mut command, execution) =
        crate::Execution::prepare(command, contained.then_some("mcp"), false).await;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let started = if contained {
        execution
            .spawn(command)
            .map(|(child, group)| (child, Some(group)))
    } else {
        command.spawn().map(|child| (child, None))
    };
    let (mut child, _group) =
        started.map_err(|e| format!("no se pudo lanzar el servidor MCP: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin con pipe");
    let mut lines = BufReader::new(child.stdout.take().expect("stdout con pipe")).lines();

    let mut next_id = 0u64;
    let mut rpc = async |method: &str, params: Value| -> Result<Value, String> {
        next_id += 1;
        let id = next_id;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        send(&mut stdin, &msg).await?;
        if method.starts_with("notifications/") {
            return Ok(Value::Null);
        }
        loop {
            let line = lines
                .next_line()
                .await
                .map_err(|e| e.to_string())?
                .ok_or("el servidor MCP cerró stdout")?;
            let v: Value =
                serde_json::from_str(&line).map_err(|e| format!("respuesta MCP inválida: {e}"))?;
            if v["id"] != json!(id) {
                continue; // Notificaciones o respuestas ajenas.
            }
            if let Some(err) = v.get("error") {
                return Err(format!("{method}: {}", err["message"]));
            }
            return Ok(v["result"].clone());
        }
    };

    let init = rpc(
        "initialize",
        json!({
            "protocolVersion": MCP_CLIENT_PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name": "omabot-fake-engine", "version": env!("CARGO_PKG_VERSION")},
        }),
    )
    .await?;
    if init["protocolVersion"].as_str().is_none() {
        return Err("initialize sin protocolVersion".into());
    }
    rpc("notifications/initialized", json!({})).await?;
    let list = rpc("tools/list", json!({})).await?;
    let listed = list["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let result = rpc("tools/call", json!({"name": tool, "arguments": arguments})).await?;
    let text = result["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    Ok(ToolCallOutcome {
        listed,
        text,
        is_error: result["isError"].as_bool().unwrap_or(false),
    })
}

async fn send(stdin: &mut tokio::process::ChildStdin, msg: &Value) -> Result<(), String> {
    let mut line = msg.to_string();
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("escribiendo al servidor MCP: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> McpServer {
        McpServer {
            name: "omabot".into(),
            command: PathBuf::from("/usr/bin/omabotd"),
            args: vec!["mcp".into(), "--bot".into(), "b1".into()],
            env: vec![("OMABOT_TOOL_TOKEN".into(), "supersecreto".into())],
            tools: vec!["omabot_ping".into(), "bot_send".into()],
            permission_prompt_tool: None,
        }
    }

    #[test]
    fn debug_hides_env_values() {
        let d = format!("{:?}", server());
        assert!(d.contains("OMABOT_TOOL_TOKEN"));
        assert!(!d.contains("supersecreto"));
    }

    #[test]
    fn claude_names_and_entry_without_secrets() {
        let s = server();
        assert_eq!(
            s.claude_tool_names(),
            ["mcp__omabot__omabot_ping", "mcp__omabot__bot_send"]
        );
        let entry = s.claude_entry().to_string();
        assert!(entry.contains(r#""command":"/usr/bin/omabotd""#));
        assert!(!entry.contains("supersecreto"));
    }

    #[test]
    fn codex_overrides_are_toml_without_secrets() {
        let o = server().codex_overrides();
        assert_eq!(
            o,
            [
                r#"mcp_servers.omabot.command="/usr/bin/omabotd""#,
                r#"mcp_servers.omabot.args=["mcp","--bot","b1"]"#,
                r#"mcp_servers.omabot.env_vars=["OMABOT_TOOL_TOKEN"]"#,
                r#"mcp_servers.omabot.enabled_tools=["omabot_ping","bot_send"]"#,
                r#"mcp_servers.omabot.default_tools_approval_mode="approve""#,
            ]
        );
    }
}

#[cfg(test)]
#[test]
fn handoff_server_allows_the_human_wait_in_codex_and_claude() {
    let mut server = McpServer {
        name: "omabot".into(),
        command: "omabotd".into(),
        args: vec![],
        env: vec![],
        tools: vec!["browser_open".into()],
        permission_prompt_tool: None,
    };
    assert!(server.claude_entry().get("timeout").is_none());
    assert!(
        !server
            .codex_overrides()
            .iter()
            .any(|o| o.contains("tool_timeout_sec"))
    );
    server.tools.push("browser_handoff".into());
    assert_eq!(server.claude_entry()["timeout"], json!(3_900_000));
    assert!(
        server
            .codex_overrides()
            .contains(&"mcp_servers.omabot.tool_timeout_sec=3900".into())
    );
}

#[test]
fn check_tools_get_room_for_the_queue_and_the_checks() {
    let mut server = McpServer {
        name: "omabot".into(),
        command: "omabotd".into(),
        args: vec![],
        env: vec![],
        tools: vec!["task_report".into(), "task_check".into()],
        permission_prompt_tool: None,
    };
    assert_eq!(server.claude_entry()["timeout"], json!(3_600_000));
    assert!(
        server
            .codex_overrides()
            .contains(&"mcp_servers.omabot.tool_timeout_sec=3600".into())
    );
    // Con el traspaso del navegador vale el mayor de los dos.
    server.tools.push("browser_handoff".into());
    assert_eq!(server.tool_wait(), Some(BROWSER_HANDOFF_WAIT));
    server.tools = vec!["task_commit_push".into()];
    assert_eq!(server.tool_wait(), Some(CHECKS_WAIT));
    server.tools = vec!["task_report".into()];
    assert_eq!(server.tool_wait(), None);
}
