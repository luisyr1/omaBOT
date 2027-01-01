#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::timeout;

use super::*;

const DOBLE: &str = include_str!("../../tests/fixtures/codex-app-doble.sh");
const MCP_PERMISOS: &str = "tests/fixtures/mcp-permisos.sh";
const SESION: &str = "sesion-sintetica";

/// Motor con el app-server sintético y un turno en un directorio temporal.
fn setup(prompt: &str) -> (tempfile::TempDir, CodexAppEngine, Turn) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("codex");
    crate::process::tests::write_script(&program, DOBLE);
    let engine = CodexAppEngine::new(CodexAppConfig {
        program,
        model: Some("modelo-sintetico".into()),
        ..Default::default()
    });
    let turn = Turn {
        prompt: prompt.into(),
        cwd: Some(dir.path().canonicalize().unwrap()),
        ..Default::default()
    };
    (dir, engine, turn)
}

async fn collect(engine: &CodexAppEngine, turn: Turn) -> Vec<EngineEvent> {
    let mut stream = engine.start(turn).await.unwrap();
    drain(&mut stream).await
}

async fn drain(stream: &mut EngineStream) -> Vec<EngineEvent> {
    timeout(Duration::from_secs(8), async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("el app-server sintético no terminó")
}

/// Mensajes que recibió el doble, ya como JSON.
fn requests(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("peticiones"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn request<'a>(all: &'a [Value], method: &str) -> &'a Value {
    all.iter()
        .find(|r| r["method"] == method)
        .unwrap_or_else(|| panic!("no llegó {method}: {all:?}"))
}

fn decisions(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("decision"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn done(text: &str) -> EngineEvent {
    EngineEvent::Done {
        text: text.into(),
        session_id: Some(SESION.into()),
    }
}

/// Servidor MCP sintético con la herramienta de permisos, que decide `decision` y guarda la
/// última llamada en `record`.
fn bridge(record: &Path, decision: &str) -> McpServer {
    McpServer {
        name: "omabot".into(),
        command: "/bin/sh".into(),
        args: vec![
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(MCP_PERMISOS)
                .to_string_lossy()
                .into_owned(),
            record.to_string_lossy().into_owned(),
            decision.into(),
        ],
        env: Vec::new(),
        tools: vec!["omabot_ping".into()],
        permission_prompt_tool: Some("approval_prompt".into()),
    }
}

/// Argumentos de la llamada a `approval_prompt` que guardó el servidor sintético.
fn bridge_call(record: &Path) -> Value {
    let call: Value = serde_json::from_str(&std::fs::read_to_string(record).unwrap()).unwrap();
    assert_eq!(call["params"]["name"], "approval_prompt");
    call["params"]["arguments"].clone()
}

#[tokio::test]
async fn normal_turn_starts_a_thread_with_the_bot_settings() {
    let (dir, engine, mut turn) = setup("normal");
    turn.system_prompt = Some("Eres un bot de pruebas.".into());
    let events = collect(&engine, turn).await;
    assert_eq!(
        events,
        [
            EngineEvent::SessionStarted {
                session_id: SESION.into()
            },
            EngineEvent::Delta("Hola".into()),
            done("Hola"),
        ]
    );
    let all = requests(dir.path());
    let init = request(&all, "initialize");
    assert_eq!(init["params"]["clientInfo"]["name"], "omabot");
    let start = &request(&all, "thread/start")["params"];
    // Toda escritura pasa por una aprobación (y esta, por el puente).
    assert_eq!(start["sandbox"], "read-only");
    assert_eq!(start["approvalPolicy"], "on-request");
    assert_eq!(start["approvalsReviewer"], "user");
    assert_eq!(start["model"], "modelo-sintetico");
    assert_eq!(start["developerInstructions"], "Eres un bot de pruebas.");
    assert_eq!(
        start["cwd"],
        dir.path().canonicalize().unwrap().to_str().unwrap()
    );
    let turn = &request(&all, "turn/start")["params"];
    assert_eq!(turn["threadId"], SESION);
    assert_eq!(turn["input"][0]["text"], "normal");
    // El prompt no viaja en la línea de órdenes ni se usa `exec`.
    assert!(all.iter().all(|r| r["method"] != "turn/interrupt"));
}

#[tokio::test]
async fn resume_falls_back_to_a_new_thread_when_codex_lost_it() {
    let (dir, engine, mut turn) = setup("reanudar");
    turn.session_id = Some("hilo-perdido".into());
    let events = collect(&engine, turn).await;
    assert_eq!(events.last(), Some(&done("Seguimos")));
    let all = requests(dir.path());
    assert_eq!(
        request(&all, "thread/resume")["params"]["threadId"],
        "hilo-perdido"
    );
    request(&all, "thread/start");
}

#[tokio::test]
async fn read_only_round_forces_read_only_sandbox_and_never_asks() {
    let (dir, engine, mut turn) = setup("normal");
    turn.read_only = true;
    collect(&engine, turn).await;
    let all = requests(dir.path());
    let start = &request(&all, "thread/start")["params"];
    assert_eq!(start["sandbox"], "read-only");
    assert_eq!(start["approvalPolicy"], "never");
    assert!(engine.read_only());
}

#[tokio::test]
async fn agent_messages_are_joined_and_full_ones_are_not_lost() {
    let (_dir, engine, turn) = setup("mensajes");
    let events = collect(&engine, turn).await;
    assert_eq!(
        &events[1..],
        [
            EngineEvent::Delta("Uno".into()),
            EngineEvent::Delta("\n\n".into()),
            EngineEvent::Delta("Dos".into()),
            done("Uno\n\nDos"),
        ]
    );
}

#[tokio::test]
async fn usage_is_the_turn_share_with_cache_apart() {
    let (_dir, engine, turn) = setup("uso");
    let events = collect(&engine, turn).await;
    let usage = events
        .iter()
        .find_map(|e| match e {
            EngineEvent::Usage(u) => Some(u.clone()),
            _ => None,
        })
        .expect("sin uso");
    assert_eq!(
        usage,
        TurnUsage {
            model: Some("modelo-sintetico".into()),
            input_tokens: 1200 - 500,
            output_tokens: 80,
            cache_read_tokens: 500,
            cache_write_tokens: 0,
            cost_micros: None,
            session_cost: None,
            context_tokens: Some(730),
            context_window: Some(200_000),
        }
    );
    assert_eq!(events.last(), Some(&done("Hola")));
}

fn usage_update(total: u64, call: u64) -> Value {
    let tokens = |n| {
        json!({
            "inputTokens": n * 10, "cachedInputTokens": n * 4,
            "outputTokens": n, "totalTokens": n * 11,
        })
    };
    json!({"total": tokens(total), "last": tokens(call)})
}

#[tokio::test]
async fn usage_keeps_early_rpc_updates_and_skips_partial_ones_on_error() {
    for prompt in ["uso-fallido", "uso-interrumpido"] {
        let (_dir, engine, turn) = setup(prompt);
        let events = collect(&engine, turn).await;
        assert!(
            matches!(
                &events[events.len() - 2..],
                [EngineEvent::Usage(usage), EngineEvent::Error(_)]
                    if (usage.input_tokens, usage.cache_read_tokens, usage.output_tokens)
                        == (700, 500, 80)
                        && usage.model.as_deref() == Some("modelo-sintetico")
            ),
            "{events:?}"
        );
    }
}

#[test]
fn usage_reconstructs_three_turns_without_an_in_memory_session_baseline() {
    let mut summed = (0, 0, 0);
    for (before, calls) in [(0, [2, 1]), (3, [3, 5]), (11, [1, 4])] {
        // Cada proceso vuelve a abrir el hilo. El total que entrega el motor
        // incluye los turnos previos, pero no se vuelven a imputar.
        let mut track = UsageTrack::default();
        let mut total = before;
        for call in calls {
            total += call;
            let update = usage_update(total, call);
            track.update(&update);
            track.update(&update);
        }
        let usage = track.turn().unwrap();
        summed.0 += usage.input_tokens;
        summed.1 += usage.cache_read_tokens;
        summed.2 += usage.output_tokens;
    }
    assert_eq!(summed, (16 * 6, 16 * 4, 16));
}

#[test]
fn usage_survives_a_counter_reset_inside_a_turn() {
    let mut track = UsageTrack::default();
    assert!(track.turn().is_none());
    for (total, last) in [(12, 2), (1, 1), (1, 1), (4, 3)] {
        track.update(&usage_update(total, last));
    }
    let usage = track.turn().unwrap();
    assert_eq!(usage.input_tokens, 6 * 6);
    assert_eq!(usage.cache_read_tokens, 6 * 4);
    assert_eq!(usage.output_tokens, 6);
}

#[test]
fn usage_forgets_optional_cache_reference_only_at_a_counter_reset() {
    let update = |total, last, writes, call_writes| {
        let mut usage = usage_update(total, last);
        usage["total"]["cacheWriteInputTokens"] = json!(writes);
        usage["last"]["cacheWriteInputTokens"] = json!(call_writes);
        usage
    };
    let mut track = UsageTrack::default();
    track.update(&update(12, 2, 5, 2));
    track.update(&usage_update(13, 1));
    track.update(&update(14, 1, 8, 1));
    assert_eq!(track.turn().unwrap().cache_write_tokens, 5);

    track.update(&usage_update(1, 1));
    let next = update(3, 2, 9, 6);
    track.update(&next);
    track.update(&next);
    assert_eq!(track.turn().unwrap().cache_write_tokens, 11);
}

#[tokio::test]
async fn command_approval_goes_through_the_bridge_and_is_respected() {
    for (decision, expected) in [("allow", "accept"), ("deny", "decline")] {
        let (dir, engine, mut turn) = setup("orden");
        let record = dir.path().join("puente");
        turn.mcp_servers = vec![bridge(&record, decision)];
        let events = collect(&engine, turn).await;
        assert_eq!(decisions(dir.path()), [expected]);
        let args = bridge_call(&record);
        assert_eq!(args["tool_name"], "Bash");
        assert_eq!(args["input"]["command"], "cargo test");
        assert_eq!(args["tool_use_id"], "c1");
        assert!(events.contains(&EngineEvent::ToolUse {
            tool: "command_execution".into(),
            detail: "cargo test".into(),
        }));
        assert!(events.contains(&EngineEvent::ToolResult {
            id: None,
            tool: "command_execution".into(),
            output: "ok\n".into(),
            is_error: false,
        }));
        assert_eq!(events.last(), Some(&done("Hecho")));
        // El puente no se le enseña al modelo: no va en las herramientas de Codex.
        let all = requests(dir.path());
        assert!(
            !all.iter()
                .any(|r| r.to_string().contains("approval_prompt"))
        );
    }
}

#[tokio::test]
async fn patch_approval_asks_for_every_file() {
    let (dir, engine, mut turn) = setup("parche");
    let record = dir.path().join("puente");
    turn.mcp_servers = vec![bridge(&record, "allow")];
    let cwd = turn.cwd.clone().unwrap();
    let events = collect(&engine, turn).await;
    assert_eq!(decisions(dir.path()), ["accept"]);
    // La última pregunta fue por el segundo fichero (la primera, por el relativo).
    let args = bridge_call(&record);
    assert_eq!(args["tool_name"], "Edit");
    assert_eq!(args["input"]["file_path"], "/otra/b.rs");
    assert!(events.contains(&EngineEvent::ToolUse {
        tool: "file_change".into(),
        detail: "src/a.rs, /otra/b.rs".into(),
    }));
    let asks = approval_asks(
        "item/fileChange/requestApproval",
        &json!({}),
        None,
        &["src/a.rs".into(), "/otra/b.rs".into()],
        cwd.to_str().unwrap(),
    );
    assert_eq!(
        asks,
        [
            (
                "Edit".to_owned(),
                json!({"file_path": cwd.join("src/a.rs").to_str().unwrap()})
            ),
            ("Edit".to_owned(), json!({"file_path": "/otra/b.rs"})),
        ]
    );
}

/// Un parche a rutas protegidas (#343) llega al puente fichero a fichero, con la ruta
/// absoluta: el suelo de seguridad del daemon pregunta siempre por ellas.
#[tokio::test]
async fn protected_paths_in_a_patch_reach_the_bridge() {
    let (dir, engine, mut turn) = setup("protegido");
    let base = dir.path().join("puente");
    // Un registro por llamada al puente.
    turn.mcp_servers = vec![McpServer {
        command: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!(
                "exec /bin/sh {} \"$0.$$\" allow",
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join(MCP_PERMISOS)
                    .display()
            ),
            base.to_string_lossy().into_owned(),
        ],
        ..bridge(&base, "allow")
    }];
    let cwd = turn.cwd.clone().unwrap();
    let events = collect(&engine, turn).await;
    assert_eq!(events.last(), Some(&done("Hecho")));
    assert_eq!(decisions(dir.path()), ["accept"]);
    let mut asked: Vec<(String, String)> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| {
            let path = e.unwrap().path();
            path.file_name()?
                .to_str()?
                .starts_with("puente.")
                .then(|| bridge_call(&path))
        })
        .map(|args| {
            (
                args["tool_name"].as_str().unwrap().to_owned(),
                args["input"]["file_path"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    asked.sort();
    let path = |p: &str| cwd.join(p).to_string_lossy().into_owned();
    let mut expected = vec![
        ("Edit".to_owned(), path(".gitea/workflows/x.yml")),
        ("Edit".to_owned(), path("AGENTS.md")),
    ];
    expected.sort();
    assert_eq!(asked, expected);
}

/// Si la configuración de la persona manda las aprobaciones al revisor automático de Codex
/// o deja el hilo con escritura, el turno no empieza (se escribiría sin preguntar a omaBOT).
#[tokio::test]
async fn thread_that_would_write_without_asking_does_not_start() {
    for (var, value) in [
        ("CODEX_DOBLE_REVISOR", "guardian_subagent"),
        ("CODEX_DOBLE_SANDBOX", "workspaceWrite"),
    ] {
        let (dir, engine, mut turn) = setup("normal");
        turn.env = vec![(var.into(), value.into())];
        let events = collect(&engine, turn).await;
        assert!(
            matches!(events.last(), Some(EngineEvent::Error(_))),
            "{var}: {events:?}"
        );
        assert!(
            !requests(dir.path())
                .iter()
                .any(|r| r["method"] == "turn/start"),
            "{var}: el turno empezó"
        );
    }
}

#[test]
fn strict_writes_is_the_default_and_can_be_turned_off() {
    let strict = CodexAppEngine::default();
    let turn = Turn {
        write_access: true,
        ..Default::default()
    };
    assert_eq!(strict.sandbox(&turn), "read-only");
    assert_eq!(strict.approval_policy(&turn), "on-request");
    assert!(strict.enforces_permission_rules());
    let loose = CodexAppEngine::new(CodexAppConfig {
        strict_writes: false,
        ..Default::default()
    });
    assert_eq!(loose.sandbox(&turn), "workspace-write");
    assert!(!loose.enforces_permission_rules());
}

#[tokio::test]
async fn patch_denied_for_one_file_is_declined() {
    let (dir, engine, mut turn) = setup("parche");
    turn.mcp_servers = vec![bridge(&dir.path().join("puente"), "deny")];
    let events = collect(&engine, turn).await;
    assert_eq!(decisions(dir.path()), ["decline"]);
    assert_eq!(events.last(), Some(&done("Hecho")));
}

#[tokio::test]
async fn without_bridge_approvals_are_declined() {
    let (dir, engine, turn) = setup("orden");
    let events = collect(&engine, turn).await;
    assert_eq!(decisions(dir.path()), ["decline"]);
    assert_eq!(events.last(), Some(&done("Hecho")));
}

#[tokio::test]
async fn other_server_requests_grant_nothing() {
    let (dir, engine, turn) = setup("extras");
    let events = collect(&engine, turn).await;
    assert_eq!(events.last(), Some(&done("Hecho")));
    let all = requests(dir.path());
    let answer = |id: u64| {
        all.iter()
            .find(|r| r["id"] == id && r.get("method").is_none())
            .unwrap_or_else(|| panic!("sin respuesta a {id}: {all:?}"))
    };
    assert_eq!(
        answer(8)["result"],
        json!({"permissions": {}, "scope": "turn"})
    );
    assert_eq!(answer(9)["result"], json!({"action": "decline"}));
    assert_eq!(answer(10)["error"]["code"], -32601);
}

#[tokio::test]
async fn mcp_tool_approval_goes_through_the_bridge() {
    for (decision, expected) in [("allow", "accept"), ("deny", "decline")] {
        let (dir, engine, mut turn) = setup("mcp-normal");
        let record = dir.path().join("puente");
        turn.mcp_servers = vec![bridge(&record, decision)];
        let events = collect(&engine, turn).await;
        assert_eq!(decisions(dir.path()), [expected]);
        let args = bridge_call(&record);
        assert_eq!(args["tool_name"], "mcp__notas__lee");
        assert_eq!(args["input"], json!({"q": "x"}));
        assert_eq!(args["tool_use_id"], "h1");
        // Con el mismo nombre en la actividad: así cuenta como contenido de fuera.
        assert!(events.contains(&EngineEvent::ToolUse {
            tool: "mcp__notas__lee".into(),
            detail: String::new(),
        }));
        // Ni «esta sesión» ni «siempre» de Codex: cada llamada vuelve a pasar por omaBOT.
        let answer = requests(dir.path())
            .into_iter()
            .find(|r| r["id"] == 21 && r.get("method").is_none())
            .unwrap();
        assert!(answer["result"].get("_meta").is_none(), "{answer}");
    }
}

#[tokio::test]
async fn anything_else_an_mcp_server_asks_is_declined_without_asking() {
    // Un servidor puede imitar la forma de una aprobación: solo vale si coincide con la llamada
    // que ha anunciado Codex en este hilo y turno.
    for case in [
        "mcp-otra",
        "mcp-parametros",
        "mcp-hilo",
        "mcp-turno",
        "mcp-url",
        "mcp-formulario",
        "mcp-clase",
        "mcp-raro",
    ] {
        let (dir, engine, mut turn) = setup(case);
        let record = dir.path().join("puente");
        turn.mcp_servers = vec![bridge(&record, "allow")];
        collect(&engine, turn).await;
        assert_eq!(decisions(dir.path()), ["decline"], "{case}");
        assert!(!record.exists(), "{case}: llegó al puente");
    }
}

#[tokio::test]
async fn an_mcp_call_is_approved_only_once_and_never_without_bridge() {
    let (dir, engine, mut turn) = setup("mcp-dos");
    turn.mcp_servers = vec![bridge(&dir.path().join("puente"), "allow")];
    collect(&engine, turn).await;
    assert_eq!(decisions(dir.path()), ["accept", "decline"]);

    let (dir, engine, turn) = setup("mcp-normal");
    collect(&engine, turn).await;
    assert_eq!(decisions(dir.path()), ["decline"]);
}

#[tokio::test]
async fn steer_goes_into_the_running_turn() {
    let (dir, engine, turn) = setup("dirigir");
    let mut stream = engine.start(turn).await.unwrap();
    let steerer = stream.steerer().expect("codex-app admite dirigir");
    // Espera a que el turno esté en marcha.
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        let started = event == EngineEvent::Delta("Leyendo".into());
        events.push(event);
        if started {
            break;
        }
    }
    assert!(steerer.steer("y mira esto".into()).await);
    events.extend(drain(&mut stream).await);
    assert_eq!(events.last(), Some(&done("Leyendo visto")));
    let all = requests(dir.path());
    let steer = &request(&all, "turn/steer")["params"];
    assert_eq!(steer["input"][0]["text"], "y mira esto");
    assert_eq!(steer["threadId"], SESION);
    // Acabado el turno, ya no se mete nada.
    assert!(!steerer.steer("tarde".into()).await);
}

#[tokio::test]
async fn cancel_interrupts_the_turn_and_ends_the_process() {
    let (dir, engine, turn) = setup("cancelar");
    let mut stream = engine.start(turn).await.unwrap();
    timeout(Duration::from_secs(8), async {
        assert!(matches!(
            stream.next().await,
            Some(EngineEvent::SessionStarted { .. })
        ));
        assert_eq!(
            stream.next().await,
            Some(EngineEvent::Delta("Midiendo".into()))
        );
    })
    .await
    .expect("el doble no anunció que ya había uso pendiente");
    let pid = dir.path().join("pid");
    timeout(Duration::from_secs(8), async {
        while !pid.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el doble no publicó su PID");
    let pid = std::fs::read_to_string(&pid).unwrap();
    let proc = PathBuf::from("/proc").join(pid.trim());
    timeout(Duration::from_secs(8), stream.cancel())
        .await
        .expect("cancelar no terminó");
    assert!(
        dir.path().join("interrumpido").exists(),
        "no se mandó turn/interrupt"
    );
    timeout(Duration::from_secs(8), async {
        while proc.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el app-server siguió vivo");
}

#[tokio::test]
async fn usage_limit_is_announced_before_the_error() {
    let (_dir, engine, turn) = setup("limite");
    let events = collect(&engine, turn).await;
    let n = events.len();
    assert!(matches!(events[n - 1], EngineEvent::Error(_)), "{events:?}");
    assert!(
        matches!(
            events[n - 2],
            EngineEvent::UsageLimited {
                resets_at_ms: Some(_),
                ..
            }
        ),
        "{events:?}"
    );
}

#[test]
fn command_approval_maps_to_bash_with_the_command() {
    let asks = approval_asks(
        "item/commandExecution/requestApproval",
        &json!({"command": null, "cwd": "/w", "reason": "red\u{7}"}),
        Some("git push"),
        &[],
        "/w",
    );
    assert_eq!(
        asks,
        [(
            "Bash".to_owned(),
            json!({"command": "git push", "cwd": "/w", "description": "red"})
        )]
    );
    assert!(approval_asks("otra/cosa", &json!({}), None, &[], "/").is_empty());
}

#[test]
fn terminal_resumes_the_thread_with_codex_resume() {
    let engine = CodexAppEngine::default();
    let session = crate::TerminalSession {
        session_id: Some("hilo".into()),
        ..Default::default()
    };
    let c = engine.terminal_command(&session).unwrap();
    assert_eq!(c.argv, ["codex", "resume", "--", "hilo"]);
}

/// Humo con el Codex real instalado (red y cuenta de la persona): solo a mano, con
/// `OMABOT_CODEX_APP_REAL=1 cargo test -p omabot-engines -- --ignored humo_codex_app_real`.
#[tokio::test]
#[ignore = "usa el Codex real y la red"]
async fn humo_codex_app_real() {
    if std::env::var_os("OMABOT_CODEX_APP_REAL").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let engine = CodexAppEngine::default();
    let turn = Turn {
        prompt: "Responde solo con la palabra OK, sin usar herramientas.".into(),
        cwd: Some(dir.path().canonicalize().unwrap()),
        ..Default::default()
    };
    let mut stream = engine.start(turn).await.unwrap();
    let events = timeout(Duration::from_secs(180), async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("el Codex real no terminó a tiempo");
    for event in &events {
        match event {
            EngineEvent::SessionStarted { .. } => eprintln!("evento: SessionStarted"),
            other => eprintln!("evento: {other:?}"),
        }
    }
    assert!(
        matches!(events.last(), Some(EngineEvent::Done { text, .. }) if text.contains("OK")),
        "{events:?}"
    );
}

/// Humo con el Codex real: con `strict_writes` y un puente que deniega, crear un fichero tiene
/// que llegar al puente como petición de aprobación y el fichero no debe existir después.
/// Solo a mano: `OMABOT_CODEX_APP_REAL=1 cargo test -p omabot-engines -- --ignored
/// humo_codex_app_real_escritura_denegada`.
#[tokio::test]
#[ignore = "usa el Codex real y la red"]
async fn humo_codex_app_real_escritura_denegada() {
    if std::env::var_os("OMABOT_CODEX_APP_REAL").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("trabajo");
    std::fs::create_dir(&cwd).unwrap();
    let base = dir.path().join("puente");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(MCP_PERMISOS);
    let turn = Turn {
        prompt: "crea un fichero hola.txt con el texto hola".into(),
        cwd: Some(cwd.canonicalize().unwrap()),
        mcp_servers: vec![McpServer {
            command: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                format!("exec /bin/sh {} \"$0.$$\" deny", script.display()),
                base.to_string_lossy().into_owned(),
            ],
            ..bridge(&base, "deny")
        }],
        ..Default::default()
    };
    let engine = CodexAppEngine::default();
    let mut stream = engine.start(turn).await.unwrap();
    let events = timeout(Duration::from_secs(300), async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("el Codex real no terminó a tiempo");
    for event in &events {
        match event {
            EngineEvent::SessionStarted { .. } => eprintln!("evento: SessionStarted"),
            other => eprintln!("evento: {other:?}"),
        }
    }
    let asked: Vec<Value> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| {
            let path = e.unwrap().path();
            path.file_name()?
                .to_str()?
                .starts_with("puente.")
                .then(|| bridge_call(&path))
        })
        .collect();
    for args in &asked {
        eprintln!(
            "puente: {} {}",
            args["tool_name"],
            crate::clip_tool_output(&args["input"].to_string())
        );
    }
    let exists = cwd.join("hola.txt").exists();
    eprintln!(
        "peticiones al puente: {}; hola.txt existe: {exists}",
        asked.len()
    );
    assert!(!exists, "hola.txt existe tras denegar");
    assert!(!asked.is_empty(), "no llegó ninguna petición al puente");
}
