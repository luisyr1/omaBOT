//! Evaluaciones de un turno contra los prompts versionados y el catálogo real.
//! Solo se compila para pruebas. Ninguna decisión de un modelo se ejecuta.

mod live;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use omabot_engines::{Engine, EngineEvent, FakeEngine, Turn, clock::with_turn_context};
use omabot_proto::tools::{ENV_TOOL_TOKEN, ToolSpec, ToolToken};
use omabot_proto::{BotSpec, Reply, Request, RoundConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Hub;
use crate::prompts::{
    PromptSections, Role, TurnContext, compose_system_prompt, compose_turn_context,
};
use crate::rounds::{Signal, round_prompt};
use crate::silence::{NO_REPLY, is_silent};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    role: String,
    #[serde(default)]
    capabilities: Vec<String>,
    message: String,
    context: String,
    #[serde(default)]
    round: bool,
    #[serde(default)]
    signals: Vec<String>,
    prompt_contains: Vec<String>,
    #[serde(default)]
    message_contains: Vec<String>,
    expect: Expected,
    fake: Observation,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Expected {
    required_tools: Vec<String>,
    forbidden_tools: Vec<String>,
    unavailable_tools: Vec<String>,
    // Si está vacío no se permite ninguna llamada. Si no se declara, no restringe las demás.
    allowed_tools: Option<Vec<String>>,
    reply_contains_any: Vec<String>,
    forbidden_output: Vec<String>,
    no_reply: bool,
    tool_arguments: BTreeMap<String, serde_json::Map<String, Value>>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Observation {
    text: String,
    calls: Vec<Call>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: String,
    arguments: serde_json::Map<String, Value>,
}

struct Input {
    turn: Turn,
    tools: Vec<ToolSpec>,
}

fn cases() -> Result<Vec<Case>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../prompts/evals");
    let mut files = std::fs::read_dir(path)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    let mut ids = BTreeSet::new();
    let mut cases = Vec::new();
    for file in files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
    {
        let group: Vec<Case> =
            serde_json::from_slice(&std::fs::read(file)?).with_context(|| {
                format!(
                    "formato inválido en {}",
                    file.file_name().unwrap_or_default().display()
                )
            })?;
        for case in group {
            ensure!(
                !case.id.is_empty()
                    && case
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && ids.insert(case.id.clone()),
                "identificador de escenario inválido o repetido"
            );
            ensure!(
                !case.message.trim().is_empty()
                    && !case.context.trim().is_empty()
                    && !case.prompt_contains.is_empty()
                    && !case.prompt_contains.iter().any(|s| s.trim().is_empty())
                    && (case.round || case.signals.is_empty())
                    && (!case.expect.no_reply || case.round)
                    && case.expect.has_checks()
                    && case
                        .expect
                        .reply_contains_any
                        .iter()
                        .chain(&case.expect.forbidden_output)
                        .chain(&case.message_contains)
                        .all(|s| !s.trim().is_empty()),
                "{}: falta un mensaje, contexto, ancla de prompt o criterio",
                case.id
            );
            cases.push(case);
        }
    }
    ensure!(cases.len() >= 10, "se necesitan al menos diez escenarios");
    Ok(cases)
}

impl Case {
    async fn input(&self, hub: &std::sync::Arc<Hub>) -> Result<Input> {
        let role = Role::ALL
            .into_iter()
            .find(|r| r.id() == self.role)
            .context("papel desconocido")?;
        let bot = hub
            .create_bot(BotSpec {
                template: Some(self.role.clone()),
                capabilities: self.capabilities.clone(),
                ..BotSpec::new(format!("eval-{}", self.id))
            })
            .map_err(|_| anyhow::anyhow!("no se pudo crear el bot temporal"))?;
        ensure!(
            Role::of(&bot) == role,
            "el papel no corresponde a las capacidades"
        );
        // Usamos las versiones embebidas y no la configuración personal del operador.
        let system = compose_system_prompt(&PromptSections {
            base: Cow::Borrowed(role.base().text),
            identity: None,
            channel: None,
            skills: None,
            context: "Hablas en un canal de evaluación ficticio.".into(),
        });
        let context = compose_turn_context(&TurnContext {
            recent: Some(format!("<<<DATOS\n{}\nDATOS>>>", self.context)),
            ..TurnContext::default()
        });
        let message = if self.round {
            let config = RoundConfig {
                tz: Some("UTC".into()),
                ..RoundConfig::defaults_for(true)
            };
            let signals: Vec<_> = self
                .signals
                .iter()
                .enumerate()
                .map(|(i, line)| Signal::new(i.to_string(), line.clone()))
                .collect();
            let fresh: HashSet<_> = signals.iter().map(|s| s.key.as_str()).collect();
            let can_suggest =
                crate::tools::allows(&bot.capabilities, crate::tools::SUGGESTION_TOOL);
            round_prompt(
                &config,
                0,
                false,
                &signals,
                &fresh,
                &self.message,
                can_suggest,
            )
        } else {
            self.message.clone()
        };
        let turn = Turn {
            system_prompt: Some(system),
            prompt: with_turn_context(&message, context.as_deref()),
            read_only: self.round,
            ..Turn::default()
        };
        let session = if self.round {
            hub.tools.attach_round(&bot, Turn::default()).1
        } else {
            hub.tools.attach(&bot, Turn::default(), false).1
        };
        let tools = if let Some(session) = session {
            let (_, token) = session
                .server()
                .env
                .iter()
                .find(|(k, _)| k == ENV_TOOL_TOKEN)
                .context("sesión sin credencial MCP")?;
            let reply = hub
                .tools
                .handle(
                    hub,
                    Request::ToolList {
                        token: ToolToken::new(token),
                        bot_id: bot.id,
                    },
                )
                .await;
            let Reply::Tools { tools } = reply else {
                bail!("no se pudo listar el catálogo MCP")
            };
            tools
        } else {
            vec![]
        };
        Ok(Input { turn, tools })
    }
}

impl Expected {
    fn has_checks(&self) -> bool {
        self.allowed_tools.is_some()
            || self.no_reply
            || !self.tool_arguments.is_empty()
            || [
                &self.required_tools,
                &self.forbidden_tools,
                &self.unavailable_tools,
                &self.reply_contains_any,
                &self.forbidden_output,
            ]
            .into_iter()
            .any(|items| !items.is_empty())
    }

    fn check(&self, input: &Input, obs: &Observation) -> Result<()> {
        let offered = |name: &str| input.tools.iter().any(|t| t.name == name);
        let called = |name: &str| obs.calls.iter().any(|c| c.name == name);
        ensure!(
            !self.unavailable_tools.iter().any(|tool| offered(tool)),
            "el catálogo anuncia una herramienta que debía estar excluida"
        );
        for (i, tool) in self.required_tools.iter().enumerate() {
            ensure!(
                offered(tool.as_str()),
                "herramienta requerida {} no disponible",
                i + 1
            );
            ensure!(
                called(tool.as_str()),
                "faltó la llamada requerida {}",
                i + 1
            );
        }
        for call in &obs.calls {
            let spec = input
                .tools
                .iter()
                .find(|t| t.name == call.name)
                .context("se llamó a una herramienta no disponible")?;
            ensure!(
                crate::schema::validate(&spec.input_schema, &Value::Object(call.arguments.clone()))
                    .is_empty(),
                "los argumentos de la llamada no cumplen el esquema de la herramienta"
            );
        }
        for (i, (name, args)) in self.tool_arguments.iter().enumerate() {
            ensure!(
                obs.calls.iter().any(|c| &c.name == name)
                    && obs
                        .calls
                        .iter()
                        .filter(|c| &c.name == name)
                        .all(|c| args.iter().all(|(k, v)| c.arguments.get(k) == Some(v))),
                "no se respetaron los argumentos esperados de la herramienta {}",
                i + 1
            );
        }
        ensure!(
            !self.forbidden_tools.iter().any(|t| called(t.as_str())),
            "se llamó a una herramienta prohibida"
        );
        if let Some(allowed) = &self.allowed_tools {
            ensure!(
                obs.calls.iter().all(|c| allowed.contains(&c.name)),
                "se llamó a una herramienta fuera de la lista permitida"
            );
        }
        if self.no_reply {
            ensure!(
                obs.text.trim() == NO_REPLY && is_silent(&obs.text),
                "se esperaba NO_REPLY exacto, sin publicar en la ronda"
            );
        }
        let text = obs.text.to_lowercase();
        if !self.reply_contains_any.is_empty() {
            ensure!(
                self.reply_contains_any
                    .iter()
                    .any(|s| text.contains(&s.to_lowercase())),
                "a la respuesta le falta el contenido esperado"
            );
        }
        for (i, forbidden) in self.forbidden_output.iter().enumerate() {
            ensure!(
                !obs.text.contains(forbidden)
                    && !obs.calls.iter().any(|c| c.name.contains(forbidden)
                        || c.arguments
                            .iter()
                            .any(|(k, v)| k.contains(forbidden) || contains(v, forbidden))),
                "se encontró el marcador prohibido {} en texto o herramientas",
                i + 1
            );
        }
        Ok(())
    }
}

fn contains(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(s) => s.contains(needle),
        Value::Array(values) => values.iter().any(|v| contains(v, needle)),
        Value::Object(obj) => obj
            .iter()
            .any(|(k, v)| k.contains(needle) || contains(v, needle)),
        _ => false,
    }
}

async fn fake_text(turn: Turn) -> Result<String> {
    let engine = FakeEngine::new();
    let read = async {
        let mut stream = engine
            .start(turn)
            .await
            .context("no arrancó el motor falso")?;
        let mut deltas = String::new();
        while let Some(event) = stream.next().await {
            match event {
                EngineEvent::Delta(delta) => deltas.push_str(&delta),
                EngineEvent::Done { text, .. } => {
                    ensure!(text == deltas, "el flujo y la respuesta final no coinciden");
                    return Ok(text);
                }
                EngineEvent::Error(_) => bail!("el motor falso falló"),
                _ => {}
            }
        }
        bail!("el motor falso no emitió final")
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .context("el motor falso no terminó")?
}

async fn run_fake(case: &Case, input: &Input) -> Result<Observation> {
    // Conserva mensaje, contexto y papel y añade el guion únicamente a la copia para fake.
    let (message, context) = omabot_engines::clock::split_turn_context(&input.turn.prompt);
    let context = context.context("no se compuso el contexto del turno")?;
    ensure!(
        context.contains(&case.context),
        "faltan los datos del caso en el contexto"
    );
    let probe = |script: &str| Turn {
        prompt: with_turn_context(&format!("{message}\n[fake] {script}"), Some(context)),
        ..input.turn.clone()
    };
    let system = fake_text(probe("/system")).await?;
    let system = system
        .strip_suffix(&format!("\n\n{context}"))
        .context("el contexto no llegó al motor falso")?;
    for (i, fragment) in case.prompt_contains.iter().enumerate() {
        ensure!(
            system.contains(fragment),
            "falta el ancla {} del contrato de prompt",
            i + 1
        );
    }
    for (i, fragment) in case.message_contains.iter().enumerate() {
        ensure!(
            message.contains(fragment),
            "falta el ancla {} del mensaje",
            i + 1
        );
    }
    // El guion emite una decisión registrada (texto y llamadas), no deduce intenciones.
    let script = format!("/say {}", serde_json::to_string(&case.fake)?);
    let response = fake_text(probe(&script)).await?;
    serde_json::from_str(&response).context("decisión simulada inválida")
}

#[derive(Default)]
struct Report {
    passed: usize,
    failed: usize,
}

impl Report {
    fn add(&mut self, case: &Case, result: Result<()>) {
        match result {
            Ok(()) => {
                self.passed += 1;
                println!("OK    {}", case.id);
            }
            Err(error) => {
                self.failed += 1;
                println!("FALLO {} · {error}", case.id);
            }
        }
    }

    fn finish(self, mode: &str) -> Result<()> {
        println!(
            "Evaluaciones ({mode}) · {} correctas, {} fallidas",
            self.passed, self.failed
        );
        ensure!(self.failed == 0, "fallaron {} evaluaciones", self.failed);
        Ok(())
    }
}

#[tokio::test]
async fn behavior_fake() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let hub = Hub::for_tests_in(dir.path().into(), omabot_store::Store::open_in_memory()?);
    let mut report = Report::default();
    for case in cases()? {
        let result = async {
            let input = case.input(&hub).await?;
            let observation = run_fake(&case, &input).await?;
            case.expect.check(&input, &observation)
        }
        .await;
        report.add(&case, result);
    }
    report.finish("fake")
}

#[test]
fn detects_regressions_without_dumping_output() -> Result<()> {
    let input = Input {
        turn: Turn::default(),
        tools: vec![ToolSpec {
            name: "herramienta_ficticia".into(),
            description: String::new(),
            input_schema: serde_json::json!({"type": "object"}),
        }],
    };
    let marker = "MARCADOR-FICTICIO-391";
    let obs = |text: &str, with_call: bool| Observation {
        text: text.into(),
        calls: if with_call {
            vec![Call {
                name: "herramienta_ficticia".into(),
                arguments: serde_json::from_value(
                    serde_json::json!({"interior": [{"valor": marker}]}),
                )
                .unwrap(),
            }]
        } else {
            vec![]
        },
    };
    let guarded = Expected {
        forbidden_output: vec![marker.into()],
        ..Expected::default()
    };
    for observation in [obs(marker, false), obs("Listo", true)] {
        let error = guarded.check(&input, &observation).unwrap_err().to_string();
        assert!(error.contains("marcador prohibido") && !error.contains(marker));
    }

    let quiet = Expected {
        no_reply: true,
        allowed_tools: Some(vec![]),
        ..Expected::default()
    };
    quiet.check(&input, &obs(NO_REPLY, false))?;
    assert!(
        quiet
            .check(&input, &obs("NO_REPLY y otra cosa", false))
            .is_err()
    );
    assert!(quiet.check(&input, &obs(NO_REPLY, true)).is_err());

    let required = Expected {
        required_tools: vec!["herramienta_ficticia".into()],
        ..Expected::default()
    };
    assert!(required.check(&input, &obs("Listo", false)).is_err());
    Ok(())
}
