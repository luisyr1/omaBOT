#![cfg(target_os = "linux")]

use std::future::pending;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::timeout;

use super::*;

fn fixture(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// Motor con el agente sintético (`init`: variante de `initialize`) y un turno en un
/// directorio temporal.
fn setup(init: &str, prompt: &str) -> (tempfile::TempDir, AcpEngine, Turn) {
    let dir = tempfile::tempdir().unwrap();
    let engine = AcpEngine::new(
        "/bin/sh".into(),
        vec![fixture("acp-doble.sh"), init.into(), "registrar".into()],
    )
    .unwrap();
    let turn = Turn {
        prompt: prompt.into(),
        cwd: Some(dir.path().canonicalize().unwrap()),
        ..Default::default()
    };
    (dir, engine, turn)
}

async fn collect(engine: &AcpEngine, turn: Turn) -> Vec<EngineEvent> {
    timeout(Duration::from_secs(8), async {
        let mut stream = engine.start(turn).await.unwrap();
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("el agente ACP sintético no terminó")
}

fn session() -> EngineEvent {
    EngineEvent::SessionStarted {
        session_id: "sesion-sintetica".into(),
    }
}

fn done(text: &str) -> EngineEvent {
    EngineEvent::Done {
        text: text.into(),
        session_id: Some("sesion-sintetica".into()),
    }
}

fn tool_use() -> EngineEvent {
    EngineEvent::ToolUse {
        tool: "Bash".into(),
        detail: "git status".into(),
    }
}

/// Servidor MCP sintético con la herramienta de permisos, que decide `decision`.
fn bridge(record: &std::path::Path, decision: &str) -> McpServer {
    McpServer {
        name: "omabot".into(),
        command: "/bin/sh".into(),
        args: vec![
            fixture("mcp-permisos.sh"),
            record.to_string_lossy().into_owned(),
            decision.into(),
        ],
        env: vec![("OMABOT_TOOL_TOKEN".into(), "valor-ficticio".into())],
        tools: vec!["omabot_ping".into()],
        permission_prompt_tool: Some("approval_prompt".into()),
    }
}

#[tokio::test]
async fn without_bridge_permissions_are_rejected_and_unsupported_methods_answered() {
    let (_dir, engine, turn) = setup("", "permiso");
    let events = collect(&engine, turn).await;
    assert_eq!(
        events,
        [
            session(),
            EngineEvent::Delta("Uno".into()),
            tool_use(),
            EngineEvent::Notice {
                kind: NOTICE_DENIED.into(),
                detail: "petición de permiso denegada sin preguntar: omaBOT no tiene quién lo \
                         decida. Descripción del agente, sin comprobar: «git status»"
                    .into(),
            },
            EngineEvent::ToolResult {
                id: None,
                tool: "Bash".into(),
                output: String::new(),
                is_error: true,
            },
            EngineEvent::Delta(" denegado".into()),
            done("Uno denegado"),
        ]
    );
}

#[tokio::test]
async fn permission_goes_through_the_omabot_approval_tool() {
    for (decision, expected, output, failed) in [
        ("allow", "Uno permitido", "limpio", false),
        ("deny", "Uno denegado", "", true),
    ] {
        let (dir, engine, mut turn) = setup("", "permiso");
        let record = dir.path().join("llamada");
        turn.approval_server = Some(bridge(&record, decision));
        turn.mcp_servers = vec![McpServer {
            name: "herramientas".into(),
            env: vec![("OMABOT_TOOL_TOKEN".into(), "valor-del-agente".into())],
            permission_prompt_tool: None,
            ..bridge(&record, decision)
        }];
        let events = collect(&engine, turn).await;
        assert_eq!(events.last(), Some(&done(expected)), "{decision}");
        assert!(events.contains(&EngineEvent::ToolResult {
            id: None,
            tool: "Bash".into(),
            output: output.into(),
            is_error: failed,
        }));
        // La petición llega como la de Claude Code: herramienta `Bash` con la orden.
        let call: Value = serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
        assert_eq!(call["params"]["name"], "approval_prompt");
        assert_eq!(call["params"]["arguments"]["tool_name"], "Bash");
        assert_eq!(
            call["params"]["arguments"]["input"]["command"],
            "git status"
        );
        // Los servidores MCP del turno van a la sesión, con su entorno. El de permisos, con la
        // credencial del adaptador, no.
        let new = std::fs::read_to_string(dir.path().join("mcp-recibido")).unwrap();
        assert!(!new.contains("valor-ficticio"), "{new}");
        let new: Value = serde_json::from_str(&new).unwrap();
        let servers = new["params"]["mcpServers"].as_array().unwrap();
        assert_eq!(servers.len(), 1, "{servers:?}");
        let server = &servers[0];
        assert_eq!(server["name"], "herramientas");
        assert_eq!(server["command"], "/bin/sh");
        assert_eq!(
            server["env"],
            json!([{"name": "OMABOT_TOOL_TOKEN", "value": "valor-del-agente"}])
        );
    }
}

struct Denied(&'static str);

impl AcpApproval for Denied {
    fn decide(&self, _: AcpPermission) -> BoxFuture<'_, AcpDecision> {
        Box::pin(async move { AcpDecision::deny(self.0) })
    }
}

#[tokio::test]
async fn denial_without_reject_option_explains_scope_and_keeps_turn_running() {
    let (_dir, engine, turn) = setup("", "sin-rechazo");
    let engine = engine.with_approval(Arc::new(Denied(
        "Edit denegado: la ruta queda fuera del worktree autorizado",
    )));
    let events = collect(&engine, turn).await;
    assert_eq!(events.last(), Some(&done("denegado con motivo")));
    assert!(
        events.iter().any(|event| matches!(event,
            EngineEvent::Notice { kind, detail }
                if kind == NOTICE_DENIED && detail.contains("fuera del worktree autorizado")
        )),
        "{events:?}"
    );
}

struct Pending(Arc<Notify>);

impl AcpApproval for Pending {
    fn decide(&self, _: AcpPermission) -> BoxFuture<'_, AcpDecision> {
        self.0.notify_one();
        Box::pin(pending())
    }
}

#[tokio::test]
async fn cancel_answers_the_pending_permission_and_cancels_the_prompt() {
    let (dir, engine, turn) = setup("", "permiso");
    let asked = Arc::new(Notify::new());
    let engine = engine.with_approval(Arc::new(Pending(asked.clone())));
    timeout(Duration::from_secs(8), async {
        let stream = engine.start(turn).await.unwrap();
        asked.notified().await;
        stream.cancel().await;
    })
    .await
    .expect("la cancelación ACP no terminó");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("cancelacion-confirmada")).unwrap(),
        "ok\n"
    );
}

/// Permite justo cuando el turno se cancela: suelta el flujo y decide en el mismo paso.
struct AllowAfterCancel(std::sync::Mutex<Option<EngineStream>>, Arc<Notify>);

impl AcpApproval for AllowAfterCancel {
    fn decide(&self, _: AcpPermission) -> BoxFuture<'_, AcpDecision> {
        Box::pin(async move {
            self.1.notified().await;
            drop(self.0.lock().unwrap().take());
            AcpDecision {
                allow: true,
                reason: "tarde".into(),
            }
        })
    }
}

/// #189: el turno y el permiso se deciden en el mismo punto. Con el turno ya cancelado, un
/// permiso que llega a la vez no se usa: al agente se le responde `cancelled`.
#[tokio::test]
async fn an_approval_that_meets_the_cancellation_is_not_used() {
    let (dir, engine, turn) = setup("", "permiso");
    let ready = Arc::new(Notify::new());
    let approval = Arc::new(AllowAfterCancel(Default::default(), ready.clone()));
    let engine = engine.with_approval(approval.clone());
    let stream = engine.start(turn).await.unwrap();
    *approval.0.lock().unwrap() = Some(stream);
    ready.notify_one();
    let confirmed = dir.path().join("cancelacion-confirmada");
    timeout(Duration::from_secs(8), async {
        while !confirmed.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el agente no recibió `cancelled`");
}

/// #740: una señal (el fin del puente de permisos manda SIGCHLD) puede interrumpir la consulta.
/// No dice que el agente haya escrito: se repite, y vale lo que conteste. Cualquier otro fallo
/// cuenta como algo por leer, que nunca acaba en un permiso.
#[test]
fn an_interrupted_poll_is_asked_again() {
    use std::io::{Error, ErrorKind::Interrupted};
    for (last, expected) in [
        (Ok(0), false),
        (Ok(1), true),
        (Err(Error::from_raw_os_error(libc::ENOMEM)), true),
    ] {
        let mut answers = VecDeque::from([Err(Interrupted.into()), Err(Interrupted.into()), last]);
        assert_eq!(has_input(|| answers.pop_front().unwrap()), expected);
        assert!(answers.is_empty(), "no se repitió la consulta");
    }
}

/// Si las señales no dejan consultar nunca, se deja de insistir y cuenta como algo por leer.
#[test]
fn a_poll_that_is_always_interrupted_gives_up_without_allowing() {
    let mut polls = 0;
    assert!(has_input(|| {
        polls += 1;
        assert!(polls <= MAX_POLLS, "la consulta se repite sin límite");
        Err(std::io::ErrorKind::Interrupted.into())
    }));
    assert_eq!(polls, MAX_POLLS);
}

#[tokio::test]
async fn refuses_unknown_protocol() {
    let (_dir, engine, turn) = setup("version", "normal");
    let events = collect(&engine, turn).await;
    assert_eq!(
        events,
        [EngineEvent::Error("acp: versión ACP no admitida".into())]
    );
}

#[tokio::test]
async fn loads_the_previous_session_when_the_agent_can() {
    let (_dir, engine, mut turn) = setup("", "reanudar");
    turn.session_id = Some("sesion-sintetica".into());
    // La historia que repite `session/load` no sale en el turno.
    assert_eq!(
        collect(&engine, turn).await,
        [
            session(),
            EngineEvent::Delta("Seguimos".into()),
            done("Seguimos")
        ]
    );
    // Sin `loadSession`, sesión nueva.
    let (_dir, engine, mut turn) = setup("sin-carga", "normal");
    turn.session_id = Some("otra".into());
    assert_eq!(
        collect(&engine, turn).await,
        [session(), EngineEvent::Delta("Hola".into()), done("Hola")]
    );
}

#[tokio::test]
async fn usage_limit_is_announced_before_the_error() {
    let (_dir, engine, turn) = setup("", "limite");
    let events = collect(&engine, turn).await;
    assert!(
        matches!(
            events.as_slice(),
            [
                EngineEvent::SessionStarted { .. },
                EngineEvent::UsageLimited {
                    resets_at_ms: Some(_),
                    ..
                },
                EngineEvent::Error(_)
            ]
        ),
        "{events:?}"
    );
}

/// La clase que se enseña de un fallo se reconoce igual que lo que dijo el agente, y nada de lo
/// que dijo sale con ella.
#[test]
fn faults_keep_their_class_and_nothing_else() {
    for (said, stderr) in [
        ("You've hit your usage limit. Try again in 2 hours.", ""),
        ("Authentication required: sk-ficticia-0000", ""),
        ("", "Invalid API key sk-ficticia-0000 en /ruta/ficticia"),
        ("402 Payment Required sk-ficticia-0000", ""),
        ("You exceeded your current quota", "/ruta/ficticia"),
        ("API Error: 400 sk-ficticia-0000", ""),
        ("getaddrinfo ENOTFOUND /ruta/ficticia", ""),
    ] {
        let fault = Fault {
            message: "el agente rechazó la petición",
            code: Some(-32000),
            raw: said.into(),
        };
        let events = fault.events("hermes", stderr);
        let Some(EngineEvent::Error(shown)) = events.last() else {
            panic!("{events:?}")
        };
        let raw = format!("{said}\n{stderr}");
        use crate::limits::{network_failure, prompt_rejected, provider_failure};
        assert_eq!(provider_failure(shown), provider_failure(&raw), "{shown}");
        assert_eq!(prompt_rejected(shown), prompt_rejected(&raw), "{shown}");
        assert_eq!(network_failure(shown), network_failure(&raw), "{shown}");
        assert_eq!(events.len() == 2, said.contains("usage limit"), "{shown}");
        let all = format!("{events:?}");
        assert!(!all.contains("ficticia"), "{all}");
    }
    let fault = Fault::from("falló la escritura al agente ACP");
    assert_eq!(
        fault.events("acp", ""),
        [EngineEvent::Error(
            "acp: falló la escritura al agente ACP".into()
        )]
    );
}

#[test]
fn needs_an_absolute_program() {
    assert!(AcpEngine::new("sh".into(), Vec::new()).is_err());
    assert!(
        AcpEngine::from_config(
            crate::ENGINE_ACP,
            AcpConfig {
                program: "no-existe-este-agente-acp".into(),
                ..AcpConfig::default()
            }
        )
        .is_err()
    );
    let engine = AcpEngine::from_config(
        crate::ENGINE_HERMES,
        AcpConfig {
            program: "/bin/sh".into(),
            ..AcpConfig::default()
        },
    )
    .unwrap();
    assert_eq!(engine.name(), "hermes");
    // Sin sesión en la terminal (#313): no hay orden interactiva común en ACP.
    let err = engine
        .terminal_command(&crate::TerminalSession::default())
        .unwrap_err();
    assert!(err.contains("ACP"), "{err}");
}

/// opencode (#motor `opencode`): el modelo de la ficha se elige en la sesión antes del prompt,
/// y si el agente no lo tiene el turno acaba con un error, no con otro modelo.
#[tokio::test]
async fn the_model_of_the_bot_is_chosen_in_the_session() {
    let (dir, mut engine, turn) = setup("", "normal");
    engine.model = Some("proveedor/modelo".into());
    assert_eq!(
        collect(&engine, turn).await,
        [session(), EngineEvent::Delta("Hola".into()), done("Hola")]
    );
    let chosen = std::fs::read_to_string(dir.path().join("modelo-elegido")).unwrap();
    let chosen: Value = serde_json::from_str(&chosen).unwrap();
    assert_eq!(chosen["method"], "session/set_config_option");
    assert_eq!(
        chosen["params"],
        json!({"sessionId": "sesion-sintetica", "configId": "model", "value": "proveedor/modelo"})
    );

    let (_dir, mut engine, turn) = setup("", "normal");
    engine.model = Some("proveedor/inexistente".into());
    let events = collect(&engine, turn).await;
    assert!(
        matches!(events.last(), Some(EngineEvent::Error(e)) if e.contains("modelo")),
        "{events:?}"
    );
    assert!(!events.iter().any(|e| matches!(e, EngineEvent::Done { .. })));
}

#[test]
fn the_opencode_preset_takes_the_model_and_its_config() {
    let config = AcpConfig::opencode(Some("ms/qwen".into()));
    assert_eq!(config.args, ["acp"]);
    assert_eq!(config.model.as_deref(), Some("ms/qwen"));
    assert!(config.inherit_env.iter().any(|v| v == "OPENCODE_CONFIG"));
    assert_eq!(AcpConfig::opencode(Some("  ".into())).model, None);
}
