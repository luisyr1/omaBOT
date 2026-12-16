//! Motor de Grok Build en modo headless con salida `streaming-json`.
//!
//! Permisos del motor (#70): sin puente por ahora. Grok no recibe el servidor MCP de omaBOT y
//! en modo headless manda su `permission_mode` configurado.

use std::{io::Write, path::PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::cli::{push_delta, run_json_cli, text_at};
use crate::environment::{engine_command, extend_engine_env};
use crate::{BoxFuture, ENGINE_GROK, Engine, EngineError, EngineEvent, EngineStream, Turn};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GrokConfig {
    pub program: PathBuf,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
}

impl Default for GrokConfig {
    fn default() -> Self {
        Self {
            program: PathBuf::from("grok"),
            model: None,
            permission_mode: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GrokEngine {
    pub config: GrokConfig,
}

impl GrokEngine {
    pub fn new(config: GrokConfig) -> Self {
        Self { config }
    }
}

impl Engine for GrokEngine {
    fn name(&self) -> &'static str {
        ENGINE_GROK
    }

    fn supports_effort(&self) -> bool {
        true
    }

    /// `grok --resume=<id>` con el modelo del bot. Grok no recibe el servidor MCP de omaBOT
    /// (tampoco en los turnos) ni el modo de permisos del bot.
    fn terminal_command(
        &self,
        session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        let id = session
            .session_id
            .clone()
            .ok_or_else(|| crate::terminal::no_session("Grok"))?;
        let mut argv = vec![
            self.config.program.to_string_lossy().into_owned(),
            format!("--resume={id}"),
        ];
        if let Some(model) = &self.config.model {
            argv.push(format!("--model={model}"));
        }
        Ok(crate::TerminalCommand {
            argv,
            session_id: id,
            resumed: true,
        })
    }

    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            // El fichero temporal privado evita exponer el prompt en la lista de procesos.
            let mut prompt = tempfile::NamedTempFile::new()?;
            // Grok no tiene opción de imágenes: los adjuntos van por ruta en el prompt.
            let text = crate::prompt_with_attachments(&turn.prompt, &turn.attachments, false);
            prompt.write_all(text.as_bytes())?;
            let mut command = engine_command(&self.config.program, self.name(), &[])?;
            command
                .args(["--output-format", "streaming-json", "--prompt-file"])
                .arg(prompt.path());
            if let Some(id) = &turn.session_id {
                command.arg(format!("--resume={id}"));
            }
            if let Some(model) = &self.config.model {
                command.arg(format!("--model={model}"));
            }
            if let Some(mode) = &self.config.permission_mode {
                command.arg(format!("--permission-mode={mode}"));
            }
            // Esfuerzo de razonamiento (#370): Grok llega hasta `high`.
            if let Some(effort) = turn.effort.as_deref().and_then(crate::effort_up_to_high) {
                command.arg(format!("--reasoning-effort={effort}"));
            }
            if let Some(rules) = &turn.system_prompt {
                command.arg(format!("--rules={rules}"));
            }
            extend_engine_env(&mut command, &turn.env);
            let mut parser = GrokStreamParser::default();
            let (command, execution) =
                crate::Execution::prepare_engine(command, &turn, true).await?;
            run_json_cli(
                command,
                execution,
                turn.cwd.as_deref(),
                ENGINE_GROK,
                None,
                move |line| {
                    // Se conserva hasta que termine o se cancele el proceso.
                    let _prompt = &prompt;
                    parser.handle_line(line)
                },
            )
        })
    }
}

/// Traduce los eventos headless de Grok Build sin realizar E/S.
#[derive(Debug, Default)]
pub struct GrokStreamParser {
    text: String,
    finished: bool,
}

impl GrokStreamParser {
    pub fn handle_line(&mut self, line: &str) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        if self.finished {
            return events;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return events;
        };
        match text_at(&value, "type") {
            "text" => push_delta(&mut self.text, text_at(&value, "data"), &mut events),
            "tool_call" => events.push(EngineEvent::ToolUse {
                tool: text_at(&value, "toolName").to_owned(),
                detail: text_at(&value, "title").chars().take(120).collect(),
            }),
            "end" => {
                self.finished = true;
                let session_id = value["sessionId"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
                if let Some(id) = &session_id {
                    events.push(EngineEvent::SessionStarted {
                        session_id: id.clone(),
                    });
                }
                let reason = text_at(&value, "stopReason");
                if matches!(reason, "end_turn" | "EndTurn") {
                    events.push(EngineEvent::Done {
                        text: std::mem::take(&mut self.text),
                        session_id,
                    });
                } else {
                    events.push(EngineEvent::Error(format!(
                        "Grok terminó el turno: {reason}"
                    )));
                }
            }
            "error" | "max_turns_reached" => {
                self.finished = true;
                events.push(EngineEvent::Error(
                    value["message"]
                        .as_str()
                        .unwrap_or("Grok alcanzó el límite de turnos")
                        .to_owned(),
                ));
            }
            _ => {}
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_documented_headless_event_shapes() {
        let mut parser = GrokStreamParser::default();
        let events: Vec<_> = [
            r#"{"type":"thought","data":"Preparando la respuesta"}"#,
            r#"{"type":"tool_call","toolCallId":"a","toolName":"read_file","title":"Leer README.md","status":"in_progress"}"#,
            r#"{"type":"tool_call_update","toolCallId":"a","status":"completed"}"#,
            r#"{"type":"text","data":"Ho"}"#,
            r#"{"type":"text","data":"la"}"#,
            r#"{"type":"end","stopReason":"end_turn","sessionId":"abc123","requestId":"xyz789"}"#,
        ]
        .iter()
        .flat_map(|line| parser.handle_line(line))
        .collect();
        assert_eq!(
            events,
            [
                EngineEvent::ToolUse {
                    tool: "read_file".into(),
                    detail: "Leer README.md".into()
                },
                EngineEvent::Delta("Ho".into()),
                EngineEvent::Delta("la".into()),
                EngineEvent::SessionStarted {
                    session_id: "abc123".into()
                },
                EngineEvent::Done {
                    text: "Hola".into(),
                    session_id: Some("abc123".into())
                },
            ]
        );
    }

    #[test]
    fn parses_terminal_error() {
        let mut parser = GrokStreamParser::default();
        assert_eq!(
            parser.handle_line(r#"{"type":"error","message":"Authentication required"}"#),
            [EngineEvent::Error("Authentication required".into())]
        );
    }
}
