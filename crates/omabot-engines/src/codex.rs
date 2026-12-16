//! Motor de Codex CLI con sesiones persistidas por la propia CLI.
//!
//! Permisos del motor (#70): `codex exec` no tiene un canal para preguntar en mitad del turno
//! (su `approval_policy` interactiva es de la TUI), así que aquí no hay puente: manda la
//! política configurada (`never` por defecto: lo que el sandbox no deja, falla) y la
//! herramienta `approval_prompt` del servidor MCP no se habilita.
//! Para aprobaciones de verdad, el motor opcional `codex-app` (`codex app-server`, #369).

use std::{collections::HashSet, path::PathBuf};

use serde::Deserialize;
use serde_json::Value;
use tokio::process::Command;

use crate::cli::{push_delta, run_json_cli, text_at};
use crate::environment::{engine_command, extend_engine_env};
use crate::{BoxFuture, ENGINE_CODEX, Engine, EngineError, EngineEvent, EngineStream, Turn};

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
#[derive(Debug, Default)]
pub struct CodexStreamParser {
    auxiliary: bool,
    session_id: Option<String>,
    text: String,
    active_tools: HashSet<String>,
    finished: bool,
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

    fn tool_event(&mut self, item: &Value, kind: &str) -> Option<EngineEvent> {
        let tool = text_at(item, "type");
        let detail = match tool {
            "command_execution" => text_at(item, "command").to_owned(),
            "mcp_tool_call" => format!("{}:{}", text_at(item, "server"), text_at(item, "tool")),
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
    if text_at(item, "type") != "command_execution" {
        return None;
    }
    let output = item["aggregated_output"].as_str()?;
    let failed =
        item["exit_code"].as_i64().is_some_and(|c| c != 0) || text_at(item, "status") == "failed";
    Some(EngineEvent::ToolResult {
        tool: "command_execution".into(),
        output: crate::clip_tool_output(output),
        is_error: failed,
    })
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
}
