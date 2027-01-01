use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use omabot_proto::{
    BotSpec, BotState, ClientMessage, Event, MascotLook, Reply, Request, ServerMessage, to_line,
};
use omabotd::{Config, Daemon, NoticeTurns, SecretsBackend, config::BriefSettings};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::sync::oneshot;

fn start(root: &Path) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let daemon = Daemon::bind(Config {
        socket_path: root.join("run/d.sock"),
        data_dir: root.join("data"),
        default_engine: "fake".into(),
        detect_engines_at_startup: false,
        claude: Default::default(),
        fake_delay: Duration::ZERO,
        secrets: SecretsBackend::Memory,
        replay_limit: omabotd::DEFAULT_REPLAY_LIMIT,
        max_attachment_bytes: omabot_proto::DEFAULT_MAX_ATTACHMENT_BYTES,
        max_line: omabot_proto::DEFAULT_MAX_LINE,
        history_limit: omabot_proto::DEFAULT_HISTORY_LIMIT,
        events_limit: omabot_proto::DEFAULT_EVENTS_LIMIT,
        pr_sync_interval: None,
        notice_turns: NoticeTurns::None,
        reaction_turns: false,
        idle_sleep_min: omabotd::config::DEFAULT_IDLE_SLEEP_MIN,
        dev_check_attempts: omabotd::config::DEFAULT_DEV_CHECK_ATTEMPTS,
        turn_limits: Default::default(),
        checks: Default::default(),
        checkpoint: Default::default(),
        shutdown_grace: Duration::ZERO,
        interrupted_tasks: Default::default(),
        usage_limit: Default::default(),
        stall: Default::default(),
        acp: None,
        keep_awake: Default::default(),
        skill_dirs: Vec::new(),
        brief: BriefSettings {
            off: true,
            ..Default::default()
        },
        unattended: Default::default(),
        utility_engine: None,
        welcome_enabled: false,
        autonomy_preview: false,
        gateways: Default::default(),
    })
    .unwrap();
    let (stop, done) = oneshot::channel();
    let task = tokio::spawn(async move {
        daemon.serve(async { drop(done.await) }).await.unwrap();
    });
    (stop, task)
}

fn cli(root: &Path) -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_omabot"));
    cli.env("OMABOT_SOCKET", root.join("run/d.sock"))
        .kill_on_drop(true);
    cli
}

async fn read_frame(lines: &mut (impl AsyncBufReadExt + Unpin)) -> Value {
    let mut line = String::new();
    assert_ne!(
        lines.read_line(&mut line).await.unwrap(),
        0,
        "fin de stdout"
    );
    serde_json::from_str(&line).unwrap()
}

#[tokio::test]
async fn reconnects_to_fake_daemon_without_duplicate_lines_and_stops_on_closed_pipe() {
    let stage = std::cell::Cell::new("arranque");
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        // El socket Unix tiene un límite corto, incluso si TMPDIR está en el worktree.
        let dir = tempfile::Builder::new()
            .prefix("omaw-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path();
        let (stop, daemon) = start(root);
        let mut watch = cli(root)
            .args(["watch", "--json"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(watch.stdout.take().unwrap());
        stage.set("primera instantánea");
        let initial = read_frame(&mut lines).await;
        assert_eq!(initial["version"], 1);
        assert_eq!(initial["connected"], true);
        assert!(!initial["state"]["bots"].as_array().unwrap().is_empty());
        assert_eq!(initial["state"]["questions"], json!({"count":0,"items":[]}));
        assert_eq!(initial["state"]["approvals"], json!({"count":0,"items":[]}));

        let text = format!(
            "Marca de prueba password=valor-ficticio {}",
            "á".repeat(200)
        );
        stage.set("respuesta de say");
        let sent = cli(root).args(["say", &text]).output().await.unwrap();
        assert!(
            sent.status.success(),
            "say: {}",
            String::from_utf8_lossy(&sent.stderr)
        );
        let mut last = initial;
        stage.set("vista previa del mensaje");
        let preview = loop {
            let frame = read_frame(&mut lines).await;
            assert_ne!(frame, last, "instantánea duplicada");
            last = frame;
            if let Some(text) = last["state"]["last_message"].as_str()
                && text.contains("Marca de prueba")
            {
                assert!(text.contains("[redactado]"));
                assert!(!text.contains("valor-ficticio"));
                assert!(text.ends_with('…'));
                break text.to_owned();
            }
        };
        stage.set("cambio de mascota");
        let front = last["state"]["front_bot_id"].as_str().unwrap().to_owned();
        let look = MascotLook::new("hoja", "mixto", "#9ece6a");
        assert_ne!(last["state"]["front_mascot"], json!(look));
        let mut client =
            BufReader::new(UnixStream::connect(root.join("run/d.sock")).await.unwrap());
        for (id, req) in [
            Request::Hello {
                protocol_version: 1,
                client: "prueba".into(),
                client_version: None,
            },
            Request::UpdateBot {
                id: front.parse().unwrap(),
                spec: BotSpec {
                    mascot: Some(look.clone()),
                    is_front: true,
                    ..BotSpec::new("Coordi")
                },
            },
        ]
        .into_iter()
        .enumerate()
        {
            let line = to_line(&ClientMessage { id: id as u64, req });
            client.get_mut().write_all(line.as_bytes()).await.unwrap();
            let mut reply = String::new();
            client.read_line(&mut reply).await.unwrap();
            assert!(!reply.contains(r#""type":"error""#), "{reply}");
        }
        drop(client);
        loop {
            let frame = read_frame(&mut lines).await;
            assert_ne!(frame, last, "instantánea duplicada");
            last = frame;
            if last["state"]["front_mascot"] == json!(look) {
                break;
            }
        }
        stage.set("apagado");
        stop.send(()).unwrap();
        daemon.await.unwrap();
        stage.set("aviso de desconexión");
        loop {
            let frame = read_frame(&mut lines).await;
            assert_ne!(frame, last, "instantánea duplicada");
            if frame["connected"] == false {
                assert_eq!(frame, json!({"version":1,"connected":false,"state":null}));
                break;
            }
            last = frame;
        }
        // Deja tiempo para varios intentos sin daemon. No se repite el aviso.
        assert!(
            tokio::time::timeout(Duration::from_millis(350), lines.fill_buf())
                .await
                .is_err()
        );

        stage.set("reconexión");
        let (stop, daemon) = start(root);
        let reconnected = read_frame(&mut lines).await;
        assert_eq!(reconnected["connected"], true);
        assert_eq!(reconnected["state"]["last_message"], preview);
        assert!(!reconnected["state"]["bots"].as_array().unwrap().is_empty());
        stage.set("cierre de stdout");
        drop(lines);
        assert!(watch.wait().await.unwrap().success());
        stop.send(()).unwrap();
        daemon.await.unwrap();
    })
    .await;
    assert!(result.is_ok(), "tiempo agotado en {}", stage.get());
}

#[tokio::test]
async fn loss_notice_refreshes_the_snapshot_even_with_an_old_daemon() {
    check_loss_notice(Preview::Legacy).await;
}

#[tokio::test]
async fn advertised_capabilities_skip_unsupported_message_request() {
    check_loss_notice(Preview::NotAdvertised).await;
}

#[tokio::test]
async fn forbidden_preview_is_retried_without_warning() {
    check_loss_notice(Preview::ForbiddenOnce).await;
}

#[derive(Clone, Copy)]
enum Preview {
    Legacy,
    NotAdvertised,
    ForbiddenOnce,
}

async fn check_loss_notice(preview: Preview) {
    let dir = tempfile::Builder::new()
        .prefix("omaw-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path();
    let socket = root.join("run/d.sock");
    std::fs::create_dir(root.join("run")).unwrap();
    let listener = UnixListener::bind(socket).unwrap();
    let (lose_event, lost) = oneshot::channel();
    let mock = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut conn = BufReader::new(stream);
        let bot_id = "00000000-0000-0000-0000-000000000001".parse().unwrap();
        let mut lost = Some(lost);
        let mut state = BotState::Idle;
        let mut last_message_requests = 0_u8;
        loop {
            let mut line = String::new();
            if conn.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            let ClientMessage { id, req } = serde_json::from_str(&line).unwrap();
            let mut snapshot_complete = false;
            let reply = match req {
                Request::Hello { protocol_version, .. } => {
                    assert_eq!(protocol_version, 1, "compatibilidad con el daemon antiguo");
                    Reply::Hello {
                        protocol_version,
                        daemon_version: "prueba".into(),
                        min_supported: (!matches!(preview, Preview::Legacy)).then_some(1),
                        capabilities: match preview {
                            Preview::Legacy => vec![],
                            Preview::NotAdvertised => vec!["events_after".into()],
                            Preview::ForbiddenOnce => {
                                vec![omabot_proto::version::CAP_LAST_BOT_MESSAGE.into()]
                            }
                        },
                    }
                }
                Request::Subscribe { .. } => Reply::Subscribed {
                    last_seq: None,
                    resync_required: false,
                },
                Request::ListBots => serde_json::from_value(json!({
                    "type":"bots","bots":[{"id":bot_id,"name":"Coordi","is_front":true,"engine":"fake",
                    "mascot_seed":0,"created_at_ms":0}]
                })).unwrap(),
                Request::BotStates => Reply::BotStates {
                    states: vec![omabot_proto::BotStateEntry { bot_id, state }],
                },
                Request::Attention => {
                    snapshot_complete = matches!(preview, Preview::NotAdvertised);
                    Reply::Attention {
                        count: 0,
                        items: vec![],
                        unread: vec![],
                        snoozes: vec![],
                    }
                }
                Request::LastBotMessage { .. } => {
                    last_message_requests += 1;
                    snapshot_complete = true;
                    match preview {
                        Preview::Legacy => Reply::Error {
                            code: omabot_proto::ErrorCode::BadRequest,
                            message: "petición inválida: unknown variant \x60last_bot_message\x60".into(),
                            keyring_status: None,
                        },
                        Preview::NotAdvertised => panic!("no debía consultar el último mensaje"),
                        Preview::ForbiddenOnce if last_message_requests == 1 => Reply::Error {
                            code: omabot_proto::ErrorCode::Forbidden,
                            message: "cambió el bot principal".into(),
                            keyring_status: None,
                        },
                        Preview::ForbiddenOnce => Reply::LastBotMessage {
                            text: Some("Mensaje disponible".into()),
                            recent: vec![],
                        },
                    }
                }
                _ => panic!("petición inesperada"),
            };
            conn.get_mut()
                .write_all(to_line(&ServerMessage::Reply { id, reply }).as_bytes())
                .await
                .unwrap();
            if snapshot_complete && let Some(lost) = lost.take() {
                lost.await.unwrap();
                state = BotState::Working;
                let event = Event::Error {
                    message: "cliente lento: se han perdido 10 eventos".into(),
                    bot_id: None,
                    message_id: None,
                    task_id: None,
                };
                conn.get_mut()
                    .write_all(to_line(&ServerMessage::Event { event, seq: None }).as_bytes())
                    .await
                    .unwrap();
            }
        }
        last_message_requests
    });

    tokio::time::timeout(Duration::from_secs(10), async {
        let mut watch = cli(root)
            .args(["watch", "--json"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(watch.stdout.take().unwrap());
        let initial = read_frame(&mut lines).await;
        assert_eq!(initial["connected"], true);
        assert_eq!(initial["state"]["bots"][0]["state"], "idle");
        assert!(initial["state"]["last_message"].is_null());
        lose_event.send(()).unwrap();
        let refreshed = read_frame(&mut lines).await;
        assert_eq!(refreshed["connected"], true);
        assert_eq!(refreshed["state"]["bots"][0]["state"], "working");
        let (expected_requests, expected_preview) = match preview {
            Preview::Legacy => (1, Value::Null),
            Preview::NotAdvertised => (0, Value::Null),
            Preview::ForbiddenOnce => (2, json!("Mensaje disponible")),
        };
        assert_eq!(refreshed["state"]["last_message"], expected_preview);
        drop(lines);
        assert!(watch.wait().await.unwrap().success());
        assert_eq!(mock.await.unwrap(), expected_requests);
        let mut diagnostics = String::new();
        watch
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut diagnostics)
            .await
            .unwrap();
        if matches!(preview, Preview::ForbiddenOnce) {
            assert!(diagnostics.is_empty(), "{diagnostics}");
        } else {
            assert_eq!(
                diagnostics.lines().collect::<Vec<_>>(),
                ["omabot watch: este daemon no admite last_bot_message; último mensaje no disponible"]
            );
        }
    })
    .await
    .unwrap();
}
