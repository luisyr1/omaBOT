//! Motor de Codex CLI con sesiones persistidas por la propia CLI.
//!
//! Permisos del motor (#70): `codex exec` no tiene un canal para preguntar en mitad del turno
//! (su `approval_policy` interactiva es de la TUI), así que aquí no hay puente: manda la
//! política configurada (`never` por defecto: lo que el sandbox no deja, falla) y la
//! herramienta `approval_prompt` del servidor MCP no se habilita.
//! Las herramientas MCP de la persona que una regla exacta permite se aprueban al lanzar, una a
//! una (ver [`crate::codex_mcp`]).
//! Para aprobaciones de verdad, el motor opcional `codex-app` (`codex app-server`, #369).

use std::{collections::HashSet, path::PathBuf};

use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;

use crate::cli::{push_delta, run_json_cli, text_at};
use crate::environment::{engine_command, extend_engine_env};
use crate::{
    BoxFuture, ENGINE_CODEX, Engine, EngineError, EngineEvent, EngineStream, McpCallStatus,
    McpCorrelationId, Turn,
};

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodexSandbox {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    DangerFullAccess,
}

impl CodexSandbox {
    fn flag(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CodexApprovalPolicy {
    #[default]
    Never,
    OnRequest,
    OnFailure,
    Untrusted,
}

impl CodexApprovalPolicy {
    fn flag(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::OnRequest => "on-request",
            Self::OnFailure => "on-failure",
            Self::Untrusted => "untrusted",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodexConfig {
    pub program: PathBuf,
    pub model: Option<String>,
    pub sandbox: CodexSandbox,
    pub approval_policy: CodexApprovalPolicy,
    /// Carpeta de configuración propia del bot (`CODEX_HOME`, #372). `None`: la de la persona.
    /// No se lee de las opciones extra del motor: la pone el daemon.
    #[serde(skip)]
    pub home: Option<PathBuf>,
}

/// `model_reasoning_effort` de Codex para un nivel de omaBOT (#370): Codex llega hasta
/// `xhigh`, así que `max` se queda ahí.
pub(crate) fn codex_effort(level: &str) -> Option<&'static str> {
    match level {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" | "max" => Some("xhigh"),
        _ => None,
    }
}

/// `env VAR=carpeta` delante de una orden de terminal, si el bot tiene carpeta propia (#372).
pub(crate) fn env_prefix(var: &str, home: Option<&PathBuf>) -> Vec<String> {
    match home {
        Some(dir) => vec!["env".to_owned(), format!("{var}={}", dir.display())],
        None => Vec::new(),
    }
}

impl Default for CodexConfig {
    fn default() -> Self {
        Self {
            program: PathBuf::from("codex"),
            model: None,
            sandbox: CodexSandbox::default(),
            approval_policy: CodexApprovalPolicy::default(),
            home: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CodexEngine {
    pub config: CodexConfig,
}

impl CodexEngine {
    pub fn new(config: CodexConfig) -> Self {
        Self { config }
    }

    fn command(&self, turn: &Turn) -> Result<Command, EngineError> {
        let command = engine_command(&self.config.program, self.name(), &[])?;
        Ok(self.configure_command(command, turn))
    }

    fn configure_command(&self, mut command: Command, turn: &Turn) -> Command {
        command.arg("exec");
        if turn.session_id.is_some() {
            command.arg("resume");
        }
        // El subcomando resume acepta -c pero no el flag --sandbox.
        command.args(["--json", "--skip-git-repo-check"]);
        if turn.auxiliary {
            command.args([
                "--ephemeral",
                "--ignore-user-config",
                "--ignore-rules",
                "-c",
                "mcp_servers={}",
                "-c",
                "web_search=\"disabled\"",
                "-c",
                "project_doc_max_bytes=0",
            ]);
            for feature in [
                "shell_tool",
                "apps",
                "browser_use",
                "browser_use_external",
                "browser_use_full_cdp_access",
                "in_app_browser",
                "computer_use",
                "plugins",
                "hooks",
                "multi_agent",
                "multi_agent_v2",
                "image_generation",
                "view_image",
            ] {
                command.args(["--disable", feature]);
            }
        }
        // Imágenes con visión: `--image` admite varios valores, así que va con `=` y antes de
        // otra opción, para que no se trague el `-` del prompt.
        for a in turn.attachments.iter().filter(|a| a.is_vision_image()) {
            let mut arg = std::ffi::OsString::from("--image=");
            arg.push(&a.path);
            command.arg(arg);
        }
        command.args([
            "-c",
            &format!(
                "sandbox_mode=\"{}\"",
                if turn.read_only {
                    // Ronda (#219): solo lectura, sea cual sea el configurado.
                    CodexSandbox::ReadOnly.flag()
                } else {
                    self.config.sandbox.flag()
                }
            ),
            "-c",
            &format!(
                "approval_policy=\"{}\"",
                if turn.read_only {
                    "never"
                } else {
                    self.config.approval_policy.flag()
                }
            ),
            "-c",
            "sandbox_workspace_write.writable_roots=[]",
            "-c",
            "sandbox_workspace_write.network_access=false",
        ]);
        if let Some(model) = &self.config.model {
            command.arg(format!("--model={model}"));
        }
        if let Some(effort) = turn.effort.as_deref().and_then(codex_effort) {
            command.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
        }
        if let Some(system) = &turn.system_prompt {
            let quoted = Value::String(system.clone())
                .to_string()
                .replace('\u{7f}', "\\u007f");
            command.args(["-c", &format!("developer_instructions={quoted}")]);
        }
        for server in &turn.mcp_servers {
            // Sin secretos en la línea de órdenes: Codex reenvía `env_vars` desde su entorno.
            for o in server.codex_overrides() {
                command.args(["-c", &o]);
            }
            extend_engine_env(&mut command, &server.env);
        }
        if !turn.read_only && !turn.auxiliary {
            for o in crate::codex_mcp::overrides(&turn.mcp_grants) {
                command.args(["-c", &o]);
            }
        }
        extend_engine_env(&mut command, &turn.env);
        if let Some(home) = &self.config.home {
            command.env("CODEX_HOME", home);
        }
        if let Some(id) = &turn.session_id {
            command.args(["--", id, "-"]);
        } else {
            command.arg("-");
        }
        command
    }
}

impl CodexEngine {
    /// Orden interactiva para la terminal (#313): `codex resume <id>` con el modelo del bot y
    /// el servidor MCP de omaBOT (`env_vars` solo nombra el token: el valor va en el entorno).
    /// Sin sandbox ni política de aprobación del bot: manda la configuración de la persona.
    pub fn terminal_args(
        &self,
        session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        let id = session
            .session_id
            .clone()
            .ok_or_else(|| crate::terminal::no_session("Codex"))?;
        let mut argv = env_prefix("CODEX_HOME", self.config.home.as_ref());
        argv.extend([
            self.config.program.to_string_lossy().into_owned(),
            "resume".to_owned(),
        ]);
        if let Some(model) = &self.config.model {
            argv.push(format!("--model={model}"));
        }
        for server in &session.mcp_servers {
            // En la terminal está la persona: que Codex le pregunte como siempre (#464).
            for o in server
                .codex_overrides()
                .into_iter()
                .filter(|o| !o.contains(".default_tools_approval_mode="))
            {
                argv.extend(["-c".to_owned(), o]);
            }
        }
        argv.extend(["--".to_owned(), id.clone()]);
        Ok(crate::TerminalCommand {
            argv,
            session_id: id,
            resumed: true,
        })
    }
}

impl Engine for CodexEngine {
    fn name(&self) -> &'static str {
        ENGINE_CODEX
    }

    fn read_only(&self) -> bool {
        true
    }

    fn supports_effort(&self) -> bool {
        true
    }

    fn terminal_command(
        &self,
        session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        self.terminal_args(session)
    }

    fn config_home(&self) -> Option<&std::path::Path> {
        self.config.home.as_deref()
    }

    fn check_mcp_tools<'a>(
        &'a self,
        turn: &'a Turn,
        wanted: &'a [String],
        fresh: bool,
    ) -> Option<BoxFuture<'a, Result<crate::McpCheck, String>>> {
        Some(Box::pin(crate::codex_mcp::check(
            &self.config,
            turn,
            wanted,
            fresh,
        )))
    }

    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            if turn.auxiliary
                && (!turn.read_only
                    || turn.cwd.is_none()
                    || self.config.home.is_none()
                    || turn.session_id.is_some()
                    || !turn.mcp_servers.is_empty()
                    || !turn.attachments.is_empty())
            {
                return Err(EngineError::InvalidConfig("el turno auxiliar de Codex necesita aislamiento y no admite sesión, MCP ni adjuntos".into()));
            }
            let mut parser = CodexStreamParser {
                auxiliary: turn.auxiliary,
                omabot_servers: turn
                    .mcp_servers
                    .iter()
                    .map(|server| {
                        (
                            server.name.clone(),
                            server.tools.iter().cloned().collect::<HashSet<_>>(),
                        )
                    })
                    .collect(),
                ..Default::default()
            };
            let (command, execution) =
                crate::Execution::prepare_engine(self.command(&turn)?, &turn, true).await?;
            run_json_cli(
                command,
                execution,
                turn.cwd.as_deref(),
                ENGINE_CODEX,
                // El resto de adjuntos (y las imágenes, por si acaso) van por ruta.
                Some(crate::prompt_with_attachments(
                    &turn.prompt,
                    &turn.attachments,
                    true,
                )),
                move |line| parser.handle_line(line),
            )
        })
    }
}

/// Uso de `turn.completed` (#38). El productor JSONL ya calcula diferencias
/// por turno (#606). Codex cuenta los tokens de la caché dentro de
/// `input_tokens`; aquí se separan. No informa de coste ni de la ventana de contexto.
fn codex_usage(u: &Value) -> Option<crate::TurnUsage> {
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let cached = n("cached_input_tokens");
    let usage = crate::TurnUsage {
        input_tokens: n("input_tokens").saturating_sub(cached),
        output_tokens: n("output_tokens"),
        cache_read_tokens: cached,
        cache_write_tokens: n("cache_write_input_tokens"),
        ..Default::default()
    };
    (!usage.is_empty()).then_some(usage)
}

/// Traduce JSONL de `codex exec --json` sin realizar E/S.
#[derive(Default)]
pub struct CodexStreamParser {
    auxiliary: bool,
    omabot_servers: std::collections::HashMap<String, HashSet<String>>,
    uncorrelated_mcp_running: usize,
    session_id: Option<String>,
    text: String,
    active_tools: HashSet<String>,
    finished: bool,
}

impl std::fmt::Debug for CodexStreamParser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexStreamParser")
            .field("auxiliary", &self.auxiliary)
            .field("omabot_servers", &self.omabot_servers)
            .field("uncorrelated_mcp_running", &self.uncorrelated_mcp_running)
            .field("has_session_id", &self.session_id.is_some())
            .field("text_len", &self.text.len())
            .field("active_tool_count", &self.active_tools.len())
            .field("finished", &self.finished)
            .finish()
    }
}

impl CodexStreamParser {
    pub fn handle_line(&mut self, line: &str) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        if self.finished {
            return events;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return events;
        };
        let kind = text_at(&value, "type");
        match kind {
            "thread.started" => {
                if let Some(id) = value["thread_id"].as_str() {
                    self.session_id = Some(id.to_owned());
                    events.push(EngineEvent::SessionStarted {
                        session_id: id.to_owned(),
                    });
                }
            }
            "item.started" | "item.completed" => {
                let item = &value["item"];
                if text_at(item, "type") == "agent_message" && kind == "item.completed" {
                    let text = text_at(item, "text");
                    if !self.text.is_empty() && !text.is_empty() {
                        push_delta(&mut self.text, "\n\n", &mut events);
                    }
                    push_delta(&mut self.text, text, &mut events);
                } else {
                    events.extend(self.tool_event(item, kind));
                    if kind == "item.completed"
                        && let Some(result) = tool_result(item)
                    {
                        events.extend(
                            self.blocked_tool(item)
                                .filter(|_| !self.auxiliary)
                                .map(EngineEvent::McpToolBlocked),
                        );
                        events.push(result);
                    }
                }
            }
            "turn.completed" => {
                self.finished = true;
                if let Some(usage) = codex_usage(&value["usage"]) {
                    events.push(EngineEvent::Usage(usage));
                }
                events.push(EngineEvent::Done {
                    text: std::mem::take(&mut self.text),
                    session_id: self.session_id.take(),
                });
            }
            // Los avisos de reconexión pueden ir seguidos de un turno correcto.
            "error" if text_at(&value, "message").starts_with("Reconnecting") => {}
            "turn.failed" | "error" => {
                let message = value["error"]["message"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .unwrap_or("falló el turno de Codex");
                self.finished = true;
                events.push(EngineEvent::Error(message.to_owned()));
            }
            _ => {}
        }
        events
    }

    /// La herramienta de la persona que Codex acaba de bloquear, si sus nombres son seguros.
    fn blocked_tool(&self, item: &Value) -> Option<crate::McpToolRef> {
        let server = text_at(item, "server");
        (mcp_status(item) == McpCallStatus::Blocked && !self.omabot_servers.contains_key(server))
            .then(|| crate::McpToolRef::new(server, text_at(item, "tool")))
            .flatten()
    }

    fn tool_event(&mut self, item: &Value, kind: &str) -> Option<EngineEvent> {
        let tool = text_at(item, "type");
        if tool == "mcp_tool_call" {
            if self.auxiliary {
                return Some(EngineEvent::ToolUse {
                    tool: "mcp_tool_call".into(),
                    detail: "llamada MCP no permitida en una operación auxiliar".into(),
                });
            }
            let engine_id = item["id"].as_str();
            let id = engine_id.map(str::to_owned);
            let correlation_id =
                engine_id.map(|id| McpCorrelationId::from_engine_id(id.to_owned()));
            let mcp_tool = text_at(item, "tool");
            let own_tool = self
                .omabot_servers
                .get(text_at(item, "server"))
                .and_then(|tools| tools.get(mcp_tool))
                .cloned();
            if kind == "item.started" {
                if let Some(id) = &id {
                    self.active_tools.insert(id.clone());
                } else {
                    self.uncorrelated_mcp_running += 1;
                }
                return Some(EngineEvent::McpToolStarted {
                    correlation_id,
                    tool: own_tool,
                });
            }
            if let Some(id) = &id {
                if self.active_tools.remove(id) {
                    return None;
                }
            } else if self.uncorrelated_mcp_running > 0 {
                self.uncorrelated_mcp_running -= 1;
                return None;
            }
            return Some(EngineEvent::McpToolStarted {
                correlation_id,
                tool: own_tool,
            });
        }
        let detail = match tool {
            "command_execution" => text_at(item, "command").to_owned(),
            "web_search" => text_at(item, "query").to_owned(),
            "file_change" => item["changes"]
                .as_array()
                .map_or_else(String::new, |changes| {
                    changes
                        .iter()
                        .map(|change| text_at(change, "path"))
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
            "collab_tool_call" => text_at(item, "tool").to_owned(),
            "agent_message" | "reasoning" => return None,
            _ if self.auxiliary => String::new(),
            _ => return None,
        };
        if let Some(id) = item["id"].as_str() {
            if kind == "item.started" {
                self.active_tools.insert(id.to_owned());
            } else if self.active_tools.remove(id) {
                return None;
            }
        }
        Some(EngineEvent::ToolUse {
            tool: tool.to_owned(),
            detail: detail.chars().take(120).collect(),
        })
    }
}

/// Resultado de una orden terminada (`command_execution` con su salida).
fn tool_result(item: &Value) -> Option<EngineEvent> {
    match text_at(item, "type") {
        "command_execution" => {
            let output = item["aggregated_output"].as_str()?;
            let failed = item["exit_code"].as_i64().is_some_and(|c| c != 0)
                || text_at(item, "status") == "failed";
            Some(EngineEvent::ToolResult {
                id: None,
                tool: "command_execution".into(),
                output: crate::clip_tool_output(output),
                is_error: failed,
            })
        }
        "mcp_tool_call" => mcp_tool_result(item),
        _ => None,
    }
}

/// Informa estados MCP sin propagar campos libres. El diagnóstico usa avisos independientes del
/// guardián y de la correlación de resultados de herramientas.
fn mcp_tool_result(item: &Value) -> Option<EngineEvent> {
    Some(EngineEvent::McpToolFinished {
        correlation_id: item["id"]
            .as_str()
            .map(|id| McpCorrelationId::from_engine_id(id.to_owned())),
        status: mcp_status(item),
    })
}

/// Texto fijo con el que Codex rechaza, sin llamar al servidor, una herramienta que pide
/// aprobación (comprobado con codex-cli 0.177.1). Se compara entero: el error de un servidor
/// llega siempre con el prefijo «tool call error».
const NEEDS_APPROVAL: &str = "MCP tool call requires approval, but approval policy is never";

fn mcp_status(item: &Value) -> McpCallStatus {
    match text_at(item, "status") {
        "completed" => McpCallStatus::Completed,
        "failed" if item["error"]["message"] == NEEDS_APPROVAL => McpCallStatus::Blocked,
        "failed" => McpCallStatus::Failed,
        _ => McpCallStatus::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn auxiliary_codex_uses_isolated_arguments_and_detects_tool_events() {
        use std::fs;
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("config");
        let cwd = root.path().join("vacio");
        let program = root.path().join("doble");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&cwd).unwrap();
        crate::process::tests::write_script(
            &program,
            r#"#!/bin/sh
set -eu
[ -d "$CODEX_HOME" ]
[ -z "$(ls -A)" ]
for arg do
    case "$arg" in
      --ephemeral) ephemeral=1 ;;
      --ignore-user-config) ignore=1 ;;
      'sandbox_mode="read-only"') readonly=1 ;;
      'approval_policy="never"') noapproval=1 ;;
      'mcp_servers={}') nomcp=1 ;;
      'web_search="disabled"') noweb=1 ;;
      'model_reasoning_effort="low"') low=1 ;;
      apps) noapps=1 ;;
      browser_use) nobrowser=1 ;;
      shell_tool) noshell=1 ;;
      --model=modelo-ficticio) model=1 ;;
    esac
done
[ "$ephemeral$ignore$readonly$noapproval$nomcp$noweb$low$noapps$nobrowser$noshell$model" = 11111111111 ]
input=$(cat)
[ "$input" = "orden ficticia" ]
printf '%s\n' '{"type":"item.started","item":{"id":"prueba","type":"otra_herramienta"}}'
printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"Una frase."}}'
printf '%s\n' '{"type":"turn.completed","usage":{}}'
"#,
        );
        let engine = CodexEngine::new(CodexConfig {
            program,
            model: Some("modelo-ficticio".into()),
            home: Some(home),
            ..Default::default()
        });
        let mut stream = engine
            .start(Turn {
                auxiliary: true,
                read_only: true,
                cwd: Some(cwd),
                prompt: "orden ficticia".into(),
                effort: Some("low".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(
            matches!(stream.next().await, Some(EngineEvent::ToolUse { tool, .. }) if tool == "otra_herramienta")
        );
        stream.cancel().await;
        assert!(!engine.tool_free());
    }

    #[test]
    fn usage_of_resumed_exec_turns_is_not_differenced_twice() {
        // Tres procesos simulados del mismo hilo, con menos contexto tras compactar.
        let mut totals = [0; 4];
        for (input, cache, output, write) in [(100, 20, 7, 0), (150, 90, 14, 3), (30, 2, 4, 1)] {
            let mut parser = CodexStreamParser::default();
            parser.handle_line(r#"{"type":"thread.started","thread_id":"hilo-ficticio"}"#);
            let line = serde_json::json!({"type":"turn.completed","usage":{"input_tokens":input,
                "cached_input_tokens":cache,"output_tokens":output,"cache_write_input_tokens":write}});
            let events = parser.handle_line(&line.to_string());
            let EngineEvent::Usage(u) = &events[0] else {
                panic!("falta uso")
            };
            totals[0] += u.input_tokens;
            totals[1] += u.cache_read_tokens;
            totals[2] += u.output_tokens;
            totals[3] += u.cache_write_tokens;
            assert_eq!(u.cost_micros, None);
            assert!(parser.handle_line(&line.to_string()).is_empty());
        }
        assert_eq!(totals, [168, 112, 25, 4]);
    }

    #[test]
    fn parses_real_text_only_turn() {
        let mut parser = CodexStreamParser::default();
        let events: Vec<_> = [
            r#"{"type":"thread.started","thread_id":"00000000-0000-7000-8000-000000000001"}"#,
            r#"{"type":"turn.started"}"#,
            r#"{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"OK"}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":25205,"cached_input_tokens":13696,"cache_write_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":0}}"#,
        ]
        .iter()
        .flat_map(|line| parser.handle_line(line))
        .collect();
        assert_eq!(
            events,
            [
                EngineEvent::SessionStarted {
                    session_id: "00000000-0000-7000-8000-000000000001".into(),
                },
                EngineEvent::Delta("OK".into()),
                // La caché va aparte de la entrada (#38).
                EngineEvent::Usage(crate::TurnUsage {
                    input_tokens: 25205 - 13696,
                    output_tokens: 5,
                    cache_read_tokens: 13696,
                    ..Default::default()
                }),
                EngineEvent::Done {
                    text: "OK".into(),
                    session_id: Some("00000000-0000-7000-8000-000000000001".into()),
                },
            ]
        );
    }

    #[test]
    fn terminal_command_resumes_without_secrets() {
        let e = CodexEngine::new(CodexConfig {
            model: Some("gpt-x".into()),
            ..Default::default()
        });
        let mut s = crate::TerminalSession {
            session_id: None,
            new_session_id: "nueva".into(),
            mcp_servers: vec![crate::McpServer {
                name: "omabot".into(),
                command: PathBuf::from("/opt/omabot/omabotd"),
                args: vec!["mcp".into()],
                env: vec![("OMABOT_TOOL_TOKEN".into(), "valor-de-prueba".into())],
                tools: vec!["omabot_ping".into()],
                permission_prompt_tool: None,
            }],
        };
        assert!(e.terminal_args(&s).unwrap_err().contains("escríbele"));
        s.session_id = Some("sesion-1".into());
        let c = e.terminal_args(&s).unwrap();
        assert_eq!(&c.argv[..2], ["codex", "resume"]);
        assert_eq!(c.argv.last().unwrap(), "sesion-1");
        assert!(c.argv.contains(&"--model=gpt-x".to_owned()));
        assert!(
            c.argv
                .iter()
                .any(|a| a.contains("env_vars=[\"OMABOT_TOOL_TOKEN\"]"))
        );
        assert!(!c.argv.iter().any(|a| a.contains("valor-de-prueba")));
        assert!(
            !c.argv
                .iter()
                .any(|a| a.contains("sandbox") || a.contains("approval"))
        );
    }

    #[test]
    fn new_and_resume_commands_use_safe_defaults_and_stdin() {
        let engine = CodexEngine::new(CodexConfig {
            model: Some("custom-model".into()),
            ..CodexConfig::default()
        });
        let mut turn = Turn {
            prompt: "texto privado".into(),
            ..Turn::default()
        };
        for session in [None, Some("session-id".to_owned())] {
            turn.session_id = session;
            let command = engine.configure_command(Command::new("codex"), &turn);
            let args: Vec<_> = command.as_std().get_args().collect();
            assert_eq!(args[0], "exec");
            assert_eq!(args[1] == "resume", turn.session_id.is_some());
            assert!(args.contains(&std::ffi::OsStr::new("--model=custom-model")));
            assert!(
                args.iter()
                    .any(|arg| *arg == r#"sandbox_mode="workspace-write""#)
            );
            assert!(args.iter().any(|arg| *arg == r#"approval_policy="never""#));
            assert!(!args.iter().any(|arg| *arg == turn.prompt.as_str()));
            assert_eq!(args.last().unwrap(), &"-");
        }
    }

    #[test]
    fn effort_and_isolated_home_reach_codex() {
        let home = PathBuf::from("/datos/engine-homes/bot/codex");
        let engine = CodexEngine::new(CodexConfig {
            home: Some(home.clone()),
            ..CodexConfig::default()
        });
        let mut turn = Turn {
            effort: Some("max".into()),
            ..Turn::default()
        };
        let command = engine.configure_command(Command::new("codex"), &turn);
        let args: Vec<_> = command.as_std().get_args().collect();
        assert!(
            args.iter()
                .any(|a| *a == r#"model_reasoning_effort="xhigh""#),
            "{args:?}"
        );
        let env: Vec<_> = command.as_std().get_envs().collect();
        assert!(env.contains(&(std::ffi::OsStr::new("CODEX_HOME"), Some(home.as_os_str()))));
        turn.effort = Some("medium".into());
        let command = engine.configure_command(Command::new("codex"), &turn);
        assert!(
            command
                .as_std()
                .get_args()
                .any(|a| a == r#"model_reasoning_effort="medium""#)
        );
        turn.effort = None;
        let command = engine.configure_command(Command::new("codex"), &turn);
        assert!(
            !command
                .as_std()
                .get_args()
                .any(|a| a.to_string_lossy().contains("reasoning"))
        );
        let c = engine
            .terminal_args(&crate::TerminalSession {
                session_id: Some("s".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            &c.argv[..4],
            [
                "env".to_owned(),
                format!("CODEX_HOME={}", home.display()),
                "codex".to_owned(),
                "resume".to_owned()
            ]
        );
    }

    #[test]
    fn read_only_turn_forces_the_read_only_sandbox() {
        let engine = CodexEngine::new(CodexConfig::default());
        let turn = Turn {
            read_only: true,
            ..Turn::default()
        };
        let command = engine.configure_command(Command::new("codex"), &turn);
        let args: Vec<_> = command.as_std().get_args().collect();
        assert!(args.iter().any(|arg| *arg == r#"sandbox_mode="read-only""#));
        assert!(args.iter().any(|arg| *arg == r#"approval_policy="never""#));
        assert!(engine.read_only());
    }

    #[test]
    fn images_go_with_image_flag_and_everything_in_prompt() {
        let att = |name: &str, mime: &str, image: bool| crate::TurnAttachment {
            path: PathBuf::from(format!("/datos/{name}")),
            name: name.into(),
            mime: mime.into(),
            size: 10,
            image,
            text: None,
        };
        let turn = Turn {
            prompt: "mira".into(),
            attachments: vec![
                att("a.png", "image/png", true),
                att("b.svg", "image/svg+xml", true),
                att("c.pdf", "application/pdf", false),
            ],
            ..Turn::default()
        };
        let command = CodexEngine::default().configure_command(Command::new("codex"), &turn);
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let images: Vec<_> = args.iter().filter(|a| a.starts_with("--image")).collect();
        assert_eq!(images, ["--image=/datos/a.png"]);
        let i = args.iter().position(|a| a.starts_with("--image")).unwrap();
        assert_eq!(args[i + 1], "-c");
        assert_eq!(args.last().unwrap(), "-");
    }

    #[test]
    fn mcp_server_goes_in_overrides_and_env() {
        let engine = CodexEngine::default();
        let turn = Turn {
            mcp_servers: vec![crate::McpServer {
                name: "omabot".into(),
                command: PathBuf::from("/opt/omabotd"),
                args: vec!["mcp".into()],
                env: vec![("OMABOT_TOOL_TOKEN".into(), "secreto".into())],
                tools: vec!["omabot_ping".into()],
                permission_prompt_tool: Some("approval_prompt".into()),
            }],
            ..Turn::default()
        };
        let command = engine.configure_command(Command::new("codex"), &turn);
        let std = command.as_std();
        let args: Vec<_> = std.get_args().map(|a| a.to_string_lossy()).collect();
        assert!(
            args.iter()
                .any(|a| a == r#"mcp_servers.omabot.env_vars=["OMABOT_TOOL_TOKEN"]"#)
        );
        assert!(!args.iter().any(|a| a.contains("secreto")));
        // El puente de permisos (#70) es solo de Claude: Codex no habilita esa herramienta.
        assert!(!args.iter().any(|a| a.contains("approval_prompt")));
        assert!(
            std.get_envs().any(
                |(k, v)| k == "OMABOT_TOOL_TOKEN" && v == Some(std::ffi::OsStr::new("secreto"))
            )
        );
    }

    #[test]
    fn granted_mcp_tools_reach_exec_one_by_one() {
        let engine = CodexEngine::default();
        let args = |turn: &Turn| -> Vec<String> {
            engine
                .configure_command(Command::new("codex"), turn)
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let mut turn = Turn {
            mcp_grants: vec![crate::McpToolRef::new("notas", "lee").unwrap()],
            ..Turn::default()
        };
        let expected = r#"mcp_servers.notas.tools={"lee"={approval_mode="approve"}}"#;
        for session in [None, Some("s".to_owned())] {
            turn.session_id = session;
            let args = args(&turn);
            let i = args.iter().position(|a| a == expected).unwrap();
            assert_eq!(args[i - 1], "-c");
            assert!(args.iter().any(|a| a == r#"approval_policy="never""#));
            assert_eq!(args.iter().filter(|a| a.contains("approve")).count(), 1);
        }
        // En una ronda no vale ninguna, y sin concesión no queda rastro.
        turn.read_only = true;
        assert!(!args(&turn).iter().any(|a| a.contains("notas")));
        turn.read_only = false;
        turn.mcp_grants.clear();
        assert!(!args(&turn).iter().any(|a| a.contains("notas")));
    }

    #[test]
    fn a_call_blocked_by_codex_is_told_apart_from_a_server_failure() {
        let call = |server: &str, tool: &str, message: &str| {
            let mut parser = CodexStreamParser {
                omabot_servers: [("omabot".to_owned(), HashSet::new())].into(),
                ..Default::default()
            };
            let line = serde_json::json!({"type": "item.completed", "item": {
                "id": "i", "type": "mcp_tool_call", "server": server, "tool": tool,
                "arguments": {}, "result": null, "error": {"message": message},
                "status": "failed"}});
            // El primero es el inicio que faltaba.
            parser.handle_line(&line.to_string())[1..].to_vec()
        };
        let finished = |status| EngineEvent::McpToolFinished {
            correlation_id: Some("i".into()),
            status,
        };
        assert_eq!(
            call("notas", "lee", NEEDS_APPROVAL),
            [
                EngineEvent::McpToolBlocked(crate::McpToolRef::new("notas", "lee").unwrap()),
                finished(McpCallStatus::Blocked)
            ]
        );
        // Un servidor que repite la frase: Codex la envuelve.
        let forged =
            format!("tool call error: tool call failed for `notas/lee`\n\n{NEEDS_APPROVAL}");
        for message in [forged.as_str(), "user rejected MCP tool call", ""] {
            assert_eq!(
                call("notas", "lee", message),
                [finished(McpCallStatus::Failed)]
            );
        }
        // Ni un nombre raro ni una herramienta de omaBOT salen del intérprete.
        for (server, tool) in [("notas", "lee\nfalso"), ("omabot", "ask_human")] {
            assert_eq!(
                call(server, tool, NEEDS_APPROVAL),
                [finished(McpCallStatus::Blocked)]
            );
        }
    }

    #[test]
    fn parses_turn_with_command_and_final_text() {
        let mut parser = CodexStreamParser::default();
        let events: Vec<_> = [
            r#"{"type":"thread.started","thread_id":"0197dd39-5c0b-7592-bec0-9d483c2ce073"}"#,
            r#"{"type":"turn.started"}"#,
            r#"{"type":"item.started","item":{"id":"item_0","type":"command_execution","command":"pwd","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"item_0","type":"command_execution","command":"pwd","aggregated_output":"workspace\n","exit_code":0,"status":"completed"}}"#,
            r#"{"type":"error","message":"Reconnecting... 1/5"}"#,
            r#"{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"OK"}}"#,
            r#"{"type":"turn.completed","usage":{"input_tokens":231,"cached_input_tokens":0,"output_tokens":5}}"#,
        ]
        .iter()
        .flat_map(|line| parser.handle_line(line))
        .collect();
        let id = "0197dd39-5c0b-7592-bec0-9d483c2ce073".to_owned();
        assert_eq!(
            events,
            [
                EngineEvent::SessionStarted {
                    session_id: id.clone()
                },
                EngineEvent::ToolUse {
                    tool: "command_execution".into(),
                    detail: "pwd".into()
                },
                EngineEvent::ToolResult {
                    id: None,
                    tool: "command_execution".into(),
                    output: "workspace\n".into(),
                    is_error: false
                },
                EngineEvent::Delta("OK".into()),
                EngineEvent::Usage(crate::TurnUsage {
                    input_tokens: 231,
                    output_tokens: 5,
                    ..Default::default()
                }),
                EngineEvent::Done {
                    text: "OK".into(),
                    session_id: Some(id)
                },
            ]
        );
    }

    #[test]
    fn turn_failed_is_terminal() {
        let mut parser = CodexStreamParser::default();
        assert_eq!(
            parser.handle_line(r#"{"type":"turn.failed","error":{"message":"stream disconnected before completion"}}"#),
            [EngineEvent::Error("stream disconnected before completion".into())]
        );
        assert!(
            parser
                .handle_line(r#"{"type":"turn.completed"}"#)
                .is_empty()
        );
    }

    #[test]
    fn mcp_starts_and_finishes_keep_a_private_correlation() {
        let mut parser = CodexStreamParser::default();
        for (id, status, query) in [("a1", "failed", 1), ("a2", "completed", 2)] {
            let started = serde_json::json!({
                "type": "item.started",
                "item": {"id": id, "type": "mcp_tool_call", "server": "fake", "tool": "read", "arguments": {"secret": query}}
            });
            assert_eq!(
                parser.handle_line(&started.to_string()),
                [EngineEvent::McpToolStarted {
                    correlation_id: Some(id.into()),
                    tool: None,
                }]
            );
            let completed = serde_json::json!({
                "type": "item.completed",
                "item": {
                    "id": id,
                    "type": "mcp_tool_call",
                    "server": "fake",
                    "tool": "read",
                    "arguments": {"secret": query},
                    "status": status,
                    "result": null,
                    "error": {"message": "private sentinel from server"}
                }
            });
            assert_eq!(
                parser.handle_line(&completed.to_string()),
                [EngineEvent::McpToolFinished {
                    correlation_id: Some(id.into()),
                    status: if status == "completed" {
                        McpCallStatus::Completed
                    } else {
                        McpCallStatus::Failed
                    },
                }]
            );
        }
    }

    #[test]
    fn unknown_mcp_event_status_is_fixed_and_not_classified_as_a_rejection() {
        let mut parser = CodexStreamParser::default();
        let line = serde_json::json!({
            "type": "item.completed",
            "item": {
                "id": "mcp_unknown",
                "type": "mcp_tool_call",
                "server": "fake",
                "tool": "read",
                "status": "future-status",
                "error": {"message": "texto ambiguo"}
            }
        });

        assert_eq!(
            parser.handle_line(&line.to_string()),
            [
                EngineEvent::McpToolStarted {
                    correlation_id: Some("mcp_unknown".into()),
                    tool: None,
                },
                EngineEvent::McpToolFinished {
                    correlation_id: Some("mcp_unknown".into()),
                    status: McpCallStatus::Unknown,
                }
            ]
        );
    }

    #[test]
    fn mcp_start_classifies_only_configured_omabot_tools() {
        let mut parser = CodexStreamParser {
            omabot_servers: [(
                "omabot".to_owned(),
                ["ask_human".to_owned()].into_iter().collect(),
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let owned = serde_json::json!({
            "type": "item.started",
            "item": {
                "id": "owned-1",
                "type": "mcp_tool_call",
                "server": "omabot",
                "tool": "ask_human",
                "arguments": {"question": "private sentinel"}
            }
        });
        assert_eq!(
            parser.handle_line(&owned.to_string()),
            [EngineEvent::McpToolStarted {
                correlation_id: Some("owned-1".into()),
                tool: Some("ask_human".into()),
            }]
        );

        let untrusted = serde_json::json!({
            "type": "item.started",
            "item": {
                "id": "external-1",
                "type": "mcp_tool_call",
                "server": "omabot",
                "tool": "ask_human\\nspoof",
                "arguments": {"question": "another sentinel"}
            }
        });
        assert_eq!(
            parser.handle_line(&untrusted.to_string()),
            [EngineEvent::McpToolStarted {
                correlation_id: Some("external-1".into()),
                tool: None,
            }]
        );
    }

    #[test]
    fn auxiliary_mcp_attempt_keeps_a_fixed_rejection_signal() {
        let mut parser = CodexStreamParser {
            auxiliary: true,
            ..Default::default()
        };
        let event = serde_json::json!({
            "type": "item.started",
            "item": {
                "id": "aux-1",
                "type": "mcp_tool_call",
                "server": "private sentinel",
                "tool": "write sentinel",
                "arguments": {"text": "not shown"}
            }
        });
        assert_eq!(
            parser.handle_line(&event.to_string()),
            [EngineEvent::ToolUse {
                tool: "mcp_tool_call".into(),
                detail: "llamada MCP no permitida en una operación auxiliar".into(),
            }]
        );
    }

    #[test]
    fn failed_mcp_event_never_propagates_untrusted_fields() {
        let item = serde_json::json!({
            "type": "mcp_tool_call",
            "server": "server sentinel\\nforged activity",
            "tool": "write sentinel",
            "status": "failed",
            "result": null,
            "arguments": {"secret": "argument sentinel"},
            "error": {"message": "error sentinel\\nforged log"}
        });

        assert_eq!(
            tool_result(&item),
            Some(EngineEvent::McpToolFinished {
                correlation_id: None,
                status: McpCallStatus::Failed,
            })
        );
        let start = serde_json::json!({
            "type": "item.started",
            "item": {
                "type": "mcp_tool_call",
                "server": "server sentinel\\nforged activity",
                "tool": "write sentinel",
                "arguments": {"secret": "argument sentinel"}
            }
        });
        let events = CodexStreamParser::default().handle_line(
            &serde_json::json!({
                "type": "item.started",
                "item": start["item"].clone()
            })
            .to_string(),
        );
        assert_eq!(
            events,
            [EngineEvent::McpToolStarted {
                correlation_id: None,
                tool: None
            }]
        );
    }

    #[test]
    fn mcp_diagnostics_do_not_correlate_calls_by_completion_order() {
        for order in [["b", "a"], ["a", "b"]] {
            let mut parser = CodexStreamParser::default();
            for id in ["a", "b"] {
                let started = serde_json::json!({
                    "type": "item.started",
                    "item": {
                        "id": id,
                        "type": "mcp_tool_call",
                        "server": format!("server-{id}"),
                        "tool": format!("tool-{id}"),
                        "arguments": {"private": format!("args-{id}")}
                    }
                });
                assert!(matches!(
                    parser.handle_line(&started.to_string()).as_slice(),
                    [EngineEvent::McpToolStarted { correlation_id: Some(correlation), .. }]
                        if correlation.as_str() == id
                ));
            }

            let mut results = Vec::new();
            for id in order {
                let completed = serde_json::json!({
                    "type": "item.completed",
                    "item": {
                        "id": id,
                        "type": "mcp_tool_call",
                        "server": format!("server-{id}"),
                        "tool": format!("tool-{id}"),
                        "arguments": {"private": format!("args-{id}")},
                        "status": if id == "a" { "failed" } else { "completed" },
                        "error": {"message": format!("error-{id}")}
                    }
                });
                results.extend(parser.handle_line(&completed.to_string()));
            }

            for (event, id) in results.iter().zip(order) {
                let status = if id == "a" {
                    McpCallStatus::Failed
                } else {
                    McpCallStatus::Completed
                };
                assert_eq!(
                    event,
                    &EngineEvent::McpToolFinished {
                        correlation_id: Some(id.into()),
                        status,
                    }
                );
            }
            let first_is_failure = order[0] == "a";
            assert_eq!(
                matches!(
                    results[0],
                    EngineEvent::McpToolFinished {
                        status: McpCallStatus::Failed,
                        ..
                    }
                ),
                first_is_failure
            );
            assert_eq!(
                matches!(
                    results[1],
                    EngineEvent::McpToolFinished {
                        status: McpCallStatus::Failed,
                        ..
                    }
                ),
                !first_is_failure
            );
            let text = format!("{results:?}");
            for secret in [
                "server-a", "server-b", "tool-a", "tool-b", "args-a", "args-b", "error-a",
                "error-b",
            ] {
                assert!(!text.contains(secret), "exposed {secret}: {text}");
            }
        }
    }

    #[test]
    fn parser_debug_hides_session_text_and_active_item_ids() {
        let item_id = concat!("MCP-ID-", "ACTIVE-", "SENTINEL");
        let session_id = concat!("SESSION-", "PRIVATE-", "SENTINEL");
        let answer = concat!("ANSWER-", "PRIVATE-", "SENTINEL");
        let mut parser = CodexStreamParser::default();
        let thread_started = serde_json::json!({
            "type": "thread.started",
            "thread_id": session_id
        });
        parser.handle_line(&thread_started.to_string());
        let answer_completed = serde_json::json!({
            "type": "item.completed",
            "item": {
                "type": "agent_message",
                "text": answer
            }
        });
        parser.handle_line(&answer_completed.to_string());
        let started = serde_json::json!({
            "type": "item.started",
            "item": {
                "id": item_id,
                "type": "mcp_tool_call",
                "server": "fake-server",
                "tool": "read_file",
                "arguments": {}
            }
        });
        assert!(matches!(
            parser.handle_line(&started.to_string()).as_slice(),
            [EngineEvent::McpToolStarted { .. }]
        ));

        for shown in [format!("{parser:?}"), format!("{parser:#?}")] {
            for sentinel in [item_id, session_id, answer] {
                assert!(!shown.contains(sentinel), "{shown}");
            }
            assert!(shown.contains("has_session_id: true"), "{shown}");
            assert!(
                shown.contains(&format!("text_len: {}", answer.len())),
                "{shown}"
            );
            assert!(shown.contains("active_tool_count: 1"), "{shown}");
        }
    }
}
