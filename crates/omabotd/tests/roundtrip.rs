//! Pruebas de integración: el daemon arranca en el propio proceso, con socket y datos en un
//! directorio temporal y el motor falso.

use std::path::PathBuf;
use std::time::Duration;

use omabot_engines::{ClaudeCodeConfig, FakeEngine};
use omabot_proto::{
    AttachmentKind, BotSpec, BotState, CAP_COORDINATION, ClientMessage, EngineStatus, ErrorCode,
    Event, MascotLook, MessageId, PROTOCOL_VERSION, PluginConfig, PluginKind, Reply, Request,
    SecretString, ServerMessage, plugin_capability, to_line,
};
use omabotd::{Config, Daemon, SecretsBackend};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::oneshot;

const TIMEOUT: Duration = Duration::from_secs(5);

/// Directorio temporal corto (los sockets Unix tienen un límite de ~108 bytes de ruta).
mod tmpdir;

/// Directorio de la prueba con ruta corta (ver `tests/tmpdir`, #455).
struct TempDir(PathBuf, #[allow(dead_code)] tmpdir::TempDir);

impl TempDir {
    fn new() -> Self {
        let t = tmpdir::TempDir::new("omabot-d-");
        Self(t.0.clone(), t)
    }
}

fn config(dir: &TempDir) -> Config {
    Config {
        socket_path: dir.0.join("run").join("omabotd.sock"),
        data_dir: dir.0.join("data"),
        default_engine: "fake".into(),
        detect_engines_at_startup: false,
        claude: ClaudeCodeConfig::default(),
        fake_delay: Duration::ZERO,
        secrets: SecretsBackend::Memory,
        replay_limit: omabotd::DEFAULT_REPLAY_LIMIT,
        history_limit: omabot_proto::DEFAULT_HISTORY_LIMIT,
        events_limit: omabot_proto::DEFAULT_EVENTS_LIMIT,
        max_attachment_bytes: omabot_proto::DEFAULT_MAX_ATTACHMENT_BYTES,
        max_line: omabot_proto::DEFAULT_MAX_LINE,
        pr_sync_interval: None,
        notice_turns: Default::default(),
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
        // Sin parte diario automático (#356): no se cuela en los canales de las pruebas.
        brief: omabotd::config::BriefSettings {
            off: true,
            ..Default::default()
        },
        unattended: Default::default(),
        utility_engine: None,
        welcome_enabled: true,
        autonomy_preview: false,
        gateways: Default::default(),
    }
}

struct Running {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Running {
    async fn stop(self) {
        let _ = self.stop.send(());
        self.task.await.unwrap().unwrap();
    }
}

fn start(cfg: Config) -> Running {
    start_with(cfg, |d| d)
}

fn start_with(cfg: Config, tweak: impl FnOnce(Daemon) -> Daemon) -> Running {
    // Al reiniciar, un proceso que otro test acaba de bifurcar (sondeo de motores) puede
    // conservar un instante el descriptor del cerrojo hasta su `exec`: se reintenta un poco.
    let mut tries = 0;
    let daemon = loop {
        match Daemon::bind(cfg.clone()) {
            Ok(d) => break d,
            Err(e) if tries < 40 && e.to_string().contains("ya hay un omabotd") => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("bind: {e:#}"),
        }
    };
    let daemon = tweak(daemon);
    let (stop, rx) = oneshot::channel::<()>();
    // Retiene el directorio de la prueba hasta soltarse, también si el test falla.
    let task = tmpdir::spawn_serve(
        &cfg.data_dir,
        daemon.serve(async {
            let _ = rx.await;
        }),
    );
    Running { stop, task }
}

struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
    next_id: u64,
    /// Eventos (con su `seq`) recibidos mientras se esperaba una respuesta.
    pending: std::collections::VecDeque<(Event, Option<i64>)>,
}

impl Client {
    async fn connect(cfg: &Config) -> Self {
        let s = UnixStream::connect(&cfg.socket_path)
            .await
            .expect("connect");
        let (r, w) = s.into_split();
        Self {
            lines: BufReader::new(r).lines(),
            writer: w,
            next_id: 0,
            pending: Default::default(),
        }
    }

    /// Siguiente línea del daemon. Se salta `attention_changed`: es una instantánea en vivo, sin
    /// `seq`, que el vigilante de la bandeja emite 150 ms después de una ráfaga, así que cae en
    /// cualquier punto del flujo según lo rápida que sea la máquina (se prueba en
    /// `tests/attention.rs`).
    async fn read(&mut self) -> Option<ServerMessage> {
        loop {
            let line = tokio::time::timeout(TIMEOUT, self.lines.next_line())
                .await
                .expect("timeout leyendo del daemon")
                .unwrap()?;
            let msg: ServerMessage = serde_json::from_str(&line).expect("línea válida");
            if !matches!(
                &msg,
                ServerMessage::Event {
                    event: Event::AttentionChanged { .. },
                    ..
                }
            ) {
                return Some(msg);
            }
        }
    }

    async fn request(&mut self, req: Request) -> Reply {
        self.next_id += 1;
        let id = self.next_id;
        let line = to_line(&ClientMessage { id, req });
        self.writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            match self.read().await.expect("conexión cerrada") {
                ServerMessage::Reply { id: rid, reply } => {
                    assert_eq!(rid, id);
                    return reply;
                }
                ServerMessage::Event { event, seq } => self.pending.push_back((event, seq)),
            }
        }
    }

    async fn hello(&mut self) {
        let r = self
            .request(Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: "test".into(),
                client_version: None,
            })
            .await;
        assert!(
            matches!(
                r,
                Reply::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    ..
                }
            ),
            "{r:?}"
        );
    }

    async fn next_event(&mut self) -> Event {
        self.next_seq_event().await.0
    }

    async fn next_seq_event(&mut self) -> (Event, Option<i64>) {
        if let Some(e) = self.pending.pop_front() {
            return e;
        }
        match self.read().await.expect("conexión cerrada") {
            ServerMessage::Event { event, seq } => (event, seq),
            other => panic!("esperaba evento, llegó {other:?}"),
        }
    }

    /// Se suscribe (reanudando tras `after_seq` si se da) y devuelve la respuesta.
    async fn subscribe(&mut self, after_seq: Option<i64>) -> (Option<i64>, bool) {
        match self.request(Request::Subscribe { after_seq }).await {
            Reply::Subscribed {
                last_seq,
                resync_required,
            } => (last_seq, resync_required),
            other => panic!("esperaba Subscribed: {other:?}"),
        }
    }

    /// Eventos guardados (con `seq`) hasta llegar a `until` inclusive; los que solo van en vivo
    /// (deltas, `attention_changed`…: [`Event::is_logged`] falso) se saltan.
    async fn logged_until(&mut self, until: i64) -> Vec<(i64, Event)> {
        let mut out = Vec::new();
        loop {
            let (ev, seq) = self.next_seq_event().await;
            match seq {
                None => assert!(
                    !ev.is_logged(),
                    "solo los eventos en vivo van sin seq: {ev:?}"
                ),
                Some(seq) => {
                    out.push((seq, ev));
                    if seq >= until {
                        return out;
                    }
                }
            }
        }
    }

    /// Eventos hasta el final (Done o Error) de la respuesta `reply_id`, inclusive.
    async fn events_until_end_of(&mut self, reply_id: MessageId) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            let ev = self.next_event().await;
            let end = match &ev {
                Event::MessageDone { message_id, .. } => *message_id == reply_id,
                Event::Error { message_id, .. } => *message_id == Some(reply_id),
                _ => false,
            };
            out.push(ev);
            if end {
                return out;
            }
        }
    }
}

fn states(events: &[Event]) -> Vec<BotState> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::BotStateChanged { state, .. } => Some(*state),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn utility_model_settings_are_advertised_and_apply_to_the_next_request() {
    use omabot_proto::{UtilityChoice, UtilityUse, version::CAP_UTILITY_MODELS};

    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut client = Client::connect(&cfg).await;
    assert!(matches!(client.request(Request::Hello {
        protocol_version: PROTOCOL_VERSION, client: "prueba".into(), client_version: None,
    }).await, Reply::Hello { capabilities, .. } if capabilities.iter().any(|c| c == CAP_UTILITY_MODELS)));

    let changed = client
        .request(Request::SetUtilityModel {
            usage: UtilityUse::General,
            choice: UtilityChoice::Engine {
                entry: "fake".into(),
            },
        })
        .await;
    assert!(matches!(changed, Reply::UtilityModels { settings } if
        settings.models.iter().any(|row| row.usage == UtilityUse::Title && row.effective.as_deref() == Some("fake"))
        && settings.models.iter().any(|row| row.usage == UtilityUse::Permission && row.effective.is_none())
    ));
    assert!(
        matches!(client.request(Request::TestUtilityModel { usage: UtilityUse::Title }).await,
        Reply::UtilityModelTest { text, warning: None, .. } if !text.is_empty())
    );
    assert!(matches!(
        client
            .request(Request::SetUtilityModel {
                usage: UtilityUse::Title,
                choice: UtilityChoice::None,
            })
            .await,
        Reply::UtilityModels { .. }
    ));
    assert!(matches!(
        client
            .request(Request::TestUtilityModel {
                usage: UtilityUse::Title
            })
            .await,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));
    daemon.stop().await;
}

/// Una propuesta en marcha (#1605) no ocupa la conexión: por ella misma se cancela.
#[tokio::test]
async fn a_bot_draft_is_cancelled_over_its_own_connection() {
    use omabot_proto::{BotDraftFailure, BotDraftOutcome, version::CAP_BOT_DRAFT};

    let dir = TempDir::new();
    let mut cfg = config(&dir);
    cfg.utility_engine = Some("fake".into());
    cfg.fake_delay = Duration::from_secs(5);
    let daemon = start(cfg.clone());
    let mut client = Client::connect(&cfg).await;
    assert!(matches!(client.request(Request::Hello {
        protocol_version: PROTOCOL_VERSION, client: "prueba".into(), client_version: None,
    }).await, Reply::Hello { capabilities, .. } if capabilities.iter().any(|c| c == CAP_BOT_DRAFT)));
    let Reply::Bots { bots: before } = client.request(Request::ListBots).await else {
        panic!("falta el equipo");
    };

    let request_id = uuid::Uuid::now_v7();
    let draft = Request::DraftBot {
        request_id,
        phrase: "Que resuma mis notas".into(),
        expected_engine: Some("fake".into()),
        current: None,
        change: None,
    };
    for (id, req) in [(100, draft), (101, Request::CancelBotDraft { request_id })] {
        let line = to_line(&ClientMessage { id, req });
        client.writer.write_all(line.as_bytes()).await.unwrap();
    }
    let (mut cancelled, mut acknowledged) = (false, false);
    while !(cancelled && acknowledged) {
        match client.read().await.expect("conexión cerrada") {
            ServerMessage::Reply {
                id: 100,
                reply:
                    Reply::BotDraft {
                        outcome: BotDraftOutcome::Failed { reason, .. },
                        ..
                    },
            } => cancelled = reason == BotDraftFailure::Cancelled,
            ServerMessage::Reply {
                id: 101,
                reply: Reply::BotDraftCancelled { .. },
            } => acknowledged = true,
            other => panic!("respuesta inesperada: {other:?}"),
        }
    }
    assert!(matches!(
        client.request(Request::ListBots).await,
        Reply::Bots { bots } if bots == before
    ));
    daemon.stop().await;
}

#[tokio::test]
async fn initial_team_replays_across_socket_connections_and_daemon_restart() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let req: Request = serde_json::from_value(serde_json::json!({
        "type": "create_initial_team",
        "request_id": uuid::Uuid::now_v7(),
        "members": [{"template":"writer","name":"Cronista","engine":"fake","model":"prueba"}],
    }))
    .unwrap();
    let daemon = start(cfg.clone());
    let mut a = Client::connect(&cfg).await;
    let mut b = Client::connect(&cfg).await;
    let (first, replay) = tokio::join!(a.request(req.clone()), b.request(req.clone()));
    assert_eq!(first, replay);
    let Reply::InitialTeam { members, .. } = &first else {
        panic!("esperaba equipo inicial: {first:?}");
    };
    assert!(members[0].created);
    assert_eq!(members[0].name, "Cronista");
    drop((a, b));
    daemon.stop().await;

    let daemon = start(cfg.clone());
    let mut client = Client::connect(&cfg).await;
    assert_eq!(client.request(req).await, first);
    let Reply::Bots { bots } = client.request(Request::ListBots).await else {
        panic!("list_bots");
    };
    assert_eq!(bots.len(), 2);
    let bot = bots.iter().find(|bot| bot.id == members[0].bot_id).unwrap();
    assert_eq!(bot.engine, "fake");
    assert_eq!(bot.model.as_deref(), Some("prueba"));
    drop(client);
    daemon.stop().await;
}

#[tokio::test]
async fn say_stream_and_state_transitions() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());

    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;

    // El saludo v1 sin campos opcionales conserva la versión que un cliente antiguo espera.
    let mut legacy = Client::connect(&cfg).await;
    let r = legacy
        .request(serde_json::from_str(r#"{"type":"hello","protocol_version":1}"#).unwrap())
        .await;
    let Reply::Hello {
        protocol_version: 1,
        min_supported: Some(1),
        capabilities,
        ..
    } = r
    else {
        panic!("{r:?}");
    };
    assert_eq!(
        capabilities,
        [
            "cancel",
            "events_after",
            "approvals",
            "orient_turn",
            "send_queued_now",
            "last_bot_message",
            omabot_proto::version::CAP_UTILITY_MODELS,
            omabot_proto::version::CAP_TASK_GRANTS,
            "set_routine_enabled",
            omabot_proto::version::CAP_ROUTINE_EXPECTED_VERSION,
            omabot_proto::version::CAP_CREATE_INITIAL_TEAM,
            omabot_proto::version::CAP_BOT_DRAFT,
            omabot_proto::version::CAP_BOT_EDIT,
            omabot_proto::version::CAP_BOT_UPDATE_CHECKED,
            omabot_proto::version::CAP_BOT_UPDATE_COMPOSITE,
            omabot_proto::version::CAP_WORK_INBOX_ASK,
            omabot_proto::version::CAP_BOT_DESIGNS
        ]
    );
    assert!(matches!(
        legacy.request(Request::Status).await,
        Reply::Status { .. }
    ));

    // Siembra del primer arranque.
    let Reply::Bots { bots } = cli.request(Request::ListBots).await else {
        panic!("esperaba Bots")
    };
    assert_eq!(bots.len(), 1);
    let coord = bots[0].clone();
    assert!(coord.is_front);
    assert_eq!(coord.capabilities, vec![CAP_COORDINATION.to_owned()]);
    assert!(coord.soul.is_some() && coord.instructions.is_some());
    assert_eq!(coord.id.get_version_num(), 7);
    let Reply::Channels { channels } = cli.request(Request::ListChannels).await else {
        panic!("esperaba Channels")
    };
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0].name, "general");

    // Un segundo cliente solo mira.
    let mut watcher = Client::connect(&cfg).await;
    watcher.hello().await;
    assert!(matches!(
        watcher
            .request(Request::Subscribe { after_seq: None })
            .await,
        Reply::Subscribed { .. }
    ));

    assert!(matches!(
        cli.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let reply = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "#general".into(),
            text: "hola".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await;
    let Reply::MessageAccepted {
        reply_id, bot_id, ..
    } = reply
    else {
        panic!("esperaba MessageAccepted: {reply:?}")
    };
    assert_eq!(bot_id, coord.id);

    let events = cli.events_until_end_of(reply_id).await;
    let expected = FakeEngine::reply_for("hola");

    let streamed: String = events
        .iter()
        .filter_map(|e| match e {
            Event::MessageDelta {
                message_id, delta, ..
            } if *message_id == reply_id => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, expected);
    assert!(
        events
            .iter()
            .filter(|e| matches!(e, Event::MessageDelta { .. }))
            .count()
            > 1,
        "la respuesta debe llegar troceada"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ToolActivity { .. }))
    );
    match events.last().unwrap() {
        Event::MessageDone { text, bot_id, .. } => {
            assert_eq!(text, &expected);
            assert_eq!(*bot_id, coord.id);
        }
        other => panic!("esperaba MessageDone, llegó {other:?}"),
    }
    // El mensaje humano se difunde antes del turno.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::MessageCreated { .. }))
    );

    // `idle` llega justo después de MessageDone.
    let mut all = events.clone();
    all.push(cli.next_event().await);
    assert_eq!(
        states(&all),
        [
            BotState::Listening,
            BotState::Thinking,
            BotState::Working,
            BotState::Idle
        ]
    );

    // Historial y estados para pintar una UI al conectar.
    let Reply::Messages {
        channel_id,
        messages,
        ..
    } = cli
        .request(Request::ListMessages {
            channel: "general".into(),
            limit: None,
        })
        .await
    else {
        panic!("esperaba Messages")
    };
    assert_eq!(channel_id, channels[0].id);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].text, "hola");
    assert_eq!(messages[1].id, reply_id);
    let Reply::Messages { messages, .. } = cli
        .request(Request::ListMessages {
            channel: channels[0].id.to_string(),
            limit: Some(1),
        })
        .await
    else {
        panic!("esperaba Messages")
    };
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, reply_id);
    assert!(matches!(
        cli.request(Request::ListMessages {
            channel: "nope".into(),
            limit: None
        })
        .await,
        Reply::Error {
            code: ErrorCode::NotFound,
            ..
        }
    ));
    let Reply::BotStates { states } = cli.request(Request::BotStates).await else {
        panic!("esperaba BotStates")
    };
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].bot_id, coord.id);
    assert_eq!(states[0].state, BotState::Idle);

    // El observador ve la misma respuesta.
    let seen = watcher.events_until_end_of(reply_id).await;
    assert_eq!(seen.last(), events.last());

    daemon.stop().await;
    assert!(!cfg.socket_path.exists(), "el socket se borra al apagar");

    // Persistencia: tras reiniciar no se re-siembra y la conversación sigue ahí.
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    let Reply::Status { bots, channels, .. } = cli.request(Request::Status).await else {
        panic!("esperaba Status")
    };
    assert_eq!((bots, channels), (1, 1));
    daemon.stop().await;

    let store = omabot_store::Store::open(&cfg.data_dir).unwrap();
    let msgs = store.recent_messages(channels_id(&store), 10).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].id, reply_id);
    assert_eq!(msgs[1].text, expected);
    let log = store.events_after(0, 1000).unwrap();
    assert!(
        log.iter()
            .any(|e| matches!(e.event, Event::MessageDone { .. }))
    );
    assert!(
        !log.iter()
            .any(|e| matches!(e.event, Event::MessageDelta { .. })),
        "los deltas no van al log"
    );
}

fn channels_id(store: &omabot_store::Store) -> uuid::Uuid {
    store.find_channel("general").unwrap().unwrap().id
}

#[tokio::test]
async fn engine_failure_sets_error_state() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    cli.request(Request::Subscribe { after_seq: None }).await;
    let Reply::MessageAccepted { reply_id, .. } = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "general".into(),
            text: "/fail por favor".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("esperaba MessageAccepted")
    };
    let mut events = cli.events_until_end_of(reply_id).await;
    assert!(matches!(events.last(), Some(Event::Error { .. })));
    events.push(cli.next_event().await);
    assert_eq!(
        states(&events),
        [
            BotState::Listening,
            BotState::Thinking,
            BotState::Working,
            BotState::Error
        ]
    );
    let Reply::BotStates { states } = cli.request(Request::BotStates).await else {
        panic!("esperaba BotStates")
    };
    assert_eq!(
        states[0].state,
        BotState::Error,
        "el último estado se recuerda"
    );
    daemon.stop().await;
}

#[tokio::test]
async fn single_instance_lock() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let err = Daemon::bind(cfg.clone())
        .err()
        .expect("la segunda instancia debe fallar");
    assert!(err.to_string().contains("ya hay un omabotd"), "{err:#}");
    // La primera sigue sirviendo.
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    daemon.stop().await;
}

/// `doctor` y `bug_report` por el socket (#26, #27): el daemon con datos temporales da un
/// informe con sus comprobaciones y el material del informe de fallo.
#[tokio::test]
async fn doctor_and_bug_report_over_the_socket() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;

    let Reply::Doctor { report } = cli
        .request(Request::Doctor {
            include_forge_accounts: false,
        })
        .await
    else {
        panic!("esperaba Doctor");
    };
    assert_eq!(report.schema_version, omabot_proto::DOCTOR_SCHEMA_VERSION);
    let by_id = |id: &str| report.checks.iter().find(|c| c.id == id).cloned();
    let data = by_id("data_dir").expect("data_dir");
    assert_ne!(data.status, omabot_proto::DoctorStatus::Failed, "{data:?}");
    assert_eq!(
        by_id("database").expect("database").status,
        omabot_proto::DoctorStatus::Ok
    );
    assert!(by_id("engine.default").is_some());

    let Reply::BugReport { data } = cli.request(Request::BugReport { log_lines: Some(5) }).await
    else {
        panic!("esperaba BugReport");
    };
    assert_eq!(data.protocol_version, PROTOCOL_VERSION);
    assert_eq!(data.schema_version, data.latest_schema_version);
    assert!(data.log_lines.len() <= 5);
    daemon.stop().await;
}

/// Dos clientes se presentan con su nombre y versión y `list_clients` los muestra; al cerrar
/// uno, desaparece de la lista (#187).
#[tokio::test]
async fn list_clients_shows_each_connection() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());

    let mut app = Client::connect(&cfg).await;
    let r = app
        .request(Request::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: "omabot-desktop".into(),
            client_version: Some("1.2.3".into()),
        })
        .await;
    assert!(matches!(r, Reply::Hello { .. }), "{r:?}");
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;

    let Reply::Clients { clients } = cli.request(Request::ListClients).await else {
        panic!("esperaba Clients");
    };
    let names: Vec<_> = clients
        .iter()
        .map(|c| (c.client.as_str(), c.client_version.as_deref()))
        .collect();
    assert_eq!(names, [("omabot-desktop", Some("1.2.3")), ("test", None)]);
    assert!(clients[0].conn_id < clients[1].conn_id);
    assert!(
        clients
            .iter()
            .all(|c| c.pid == Some(std::process::id() as i32))
    );

    drop(app);
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        let Reply::Clients { clients } = cli.request(Request::ListClients).await else {
            panic!("esperaba Clients");
        };
        if clients.len() == 1 {
            assert_eq!(clients[0].client, "test");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{clients:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    daemon.stop().await;
}

#[tokio::test]
async fn protocol_mismatch_and_bad_requests() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());

    let mut cli = Client::connect(&cfg).await;
    let r = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "nope".into(),
            text: "hola".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ),
        "{r:?}"
    );
    let r = cli
        .request(Request::CreateBot(BotSpec::new("Coordi")))
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::Conflict,
                ..
            }
        ),
        "{r:?}"
    );
    let r = cli
        .request(Request::CreateBot(BotSpec {
            engine: Some("fake".into()),
            ..BotSpec::new("Pixel")
        }))
        .await;
    assert!(matches!(r, Reply::Bot { .. }), "{r:?}");
    for bad in [
        BotSpec::new("   "),
        BotSpec {
            engine: Some("skynet".into()),
            ..BotSpec::new("X")
        },
        BotSpec {
            workdir: Some("/no/existe/omabot".into()),
            ..BotSpec::new("Y")
        },
        BotSpec {
            capabilities: vec!["lanzar-cohetes".into()],
            ..BotSpec::new("Z")
        },
    ] {
        let r = cli.request(Request::CreateBot(bad)).await;
        assert!(
            matches!(
                r,
                Reply::Error {
                    code: ErrorCode::BadRequest,
                    ..
                }
            ),
            "{r:?}"
        );
    }

    // JSON roto: error con id 0 y la conexión sigue viva.
    cli.writer.write_all(b"{esto no es json\n").await.unwrap();
    match cli.read().await.unwrap() {
        ServerMessage::Reply {
            id: 0,
            reply:
                Reply::Error {
                    code: ErrorCode::BadRequest,
                    ..
                },
        } => {}
        other => panic!("{other:?}"),
    }
    cli.hello().await;

    // Versión incompatible: error y cierre.
    let mut old = Client::connect(&cfg).await;
    let r = old
        .request(Request::Hello {
            protocol_version: PROTOCOL_VERSION + 1,
            client: "futuro".into(),
            client_version: None,
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::ProtocolMismatch,
                ..
            }
        ),
        "{r:?}"
    );
    assert!(old.read().await.is_none(), "el daemon cierra la conexión");

    let mut obsolete = Client::connect(&cfg).await;
    let r = obsolete
        .request(Request::Hello {
            protocol_version: 0,
            client: "obsoleto".into(),
            client_version: None,
        })
        .await;
    assert!(
        matches!(r, Reply::Error { code: ErrorCode::ProtocolMismatch, message, .. }
        if message.contains("v0") && message.contains("v1") && message.contains("v2"))
    );
    assert!(obsolete.read().await.is_none());

    daemon.stop().await;
}

fn expect_bad(r: &Reply) {
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ),
        "{r:?}"
    );
}

#[tokio::test]
async fn bots_crud_and_direct_chat() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    cli.request(Request::Subscribe { after_seq: None }).await;

    let Reply::Bots { bots } = cli.request(Request::ListBots).await else {
        panic!()
    };
    let coord = bots[0].clone();
    assert_eq!(coord.name, "Coordi");
    assert!(coord.channel_id.is_some(), "Coordi habla en #general");

    let mut mascot = MascotLook::new("flor", "trazo", "#9ece6a");
    mascot.eyes = "contento".into();
    mascot.gaze = "lado".into();
    let spec = BotSpec {
        engine: Some("fake".into()),
        template: Some("developer".into()),
        soul: Some("  Curiosa y concisa.  ".into()),
        instructions: Some("Escribes código probado.".into()),
        workdir: Some(std::env::temp_dir().to_string_lossy().into_owned()),
        mascot: Some(mascot.clone()),
        ..BotSpec::new("Pixel")
    };
    let Reply::Bot { bot } = cli.request(Request::CreateBot(spec.clone())).await else {
        panic!("esperaba Bot")
    };
    assert_eq!(bot.soul.as_deref(), Some("Curiosa y concisa."));
    assert_eq!(bot.template.as_deref(), Some("developer"));
    assert!(!bot.is_front);
    assert_eq!(bot.mascot.as_ref(), Some(&mascot));
    let dm = bot.channel_id.expect("canal directo");
    let Reply::Channels { channels } = cli.request(Request::ListChannels).await else {
        panic!()
    };
    assert!(
        channels
            .iter()
            .any(|c| c.id == dm && c.bot_id == Some(bot.id))
    );

    // Lo que se escribe en su canal directo lo contesta él, no Coordi.
    let Reply::MessageAccepted {
        bot_id, reply_id, ..
    } = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: dm.to_string(),
            text: "hola".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("esperaba MessageAccepted")
    };
    assert_eq!(bot_id, bot.id);
    let events = cli.events_until_end_of(reply_id).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ChannelCreated { .. }))
    );
    assert!(matches!(events.last(), Some(Event::MessageDone { bot_id, .. }) if *bot_id == bot.id));

    // Editar.
    let mut edited = spec.clone();
    edited.name = "Pixelina".into();
    edited.template = None;
    edited.capabilities = vec![CAP_COORDINATION.into()];
    let Reply::Bot { bot: up } = cli
        .request(Request::UpdateBot {
            id: bot.id,
            spec: edited.clone(),
        })
        .await
    else {
        panic!("esperaba Bot")
    };
    assert_eq!(up.name, "Pixelina");
    assert_eq!(up.template, None);
    assert_eq!(up.capabilities, vec![CAP_COORDINATION.to_owned()]);
    assert_eq!(up.channel_id, Some(dm));

    // El principal no deja de serlo sin más ni se borra.
    let coord_spec = BotSpec {
        is_front: true,
        capabilities: coord.capabilities.clone(),
        ..BotSpec::new("Coordinadora")
    };
    expect_bad(
        &cli.request(Request::UpdateBot {
            id: coord.id,
            spec: BotSpec {
                is_front: false,
                ..coord_spec.clone()
            },
        })
        .await,
    );
    let r = cli
        .request(Request::UpdateBot {
            id: coord.id,
            spec: coord_spec.clone(),
        })
        .await;
    assert!(
        matches!(r, Reply::Bot { ref bot } if bot.name == "Coordinadora" && bot.is_front),
        "{r:?}"
    );
    expect_bad(
        &cli.request(Request::DeleteBot {
            id: coord.id,
            new_front: None,
        })
        .await,
    );

    // Cualquier bot puede pasar a ser el principal: el anterior deja de serlo y #general
    // pasa a contestarlo el nuevo.
    edited.is_front = true;
    let Reply::Bot { bot: up } = cli
        .request(Request::UpdateBot {
            id: bot.id,
            spec: edited.clone(),
        })
        .await
    else {
        panic!("esperaba Bot")
    };
    assert!(up.is_front);
    // El anterior se difunde ya sin la marca (`next_event` falla si no llega).
    while !matches!(cli.next_event().await,
        Event::BotUpdated { bot: b } if b.id == coord.id && !b.is_front)
    {}
    let Reply::MessageAccepted {
        bot_id, reply_id, ..
    } = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "general".into(),
            text: "¿quién atiende?".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("esperaba MessageAccepted")
    };
    assert_eq!(bot_id, bot.id);
    cli.events_until_end_of(reply_id).await;
    expect_bad(
        &cli.request(Request::DeleteBot {
            id: bot.id,
            new_front: None,
        })
        .await,
    );
    let r = cli
        .request(Request::UpdateBot {
            id: coord.id,
            spec: coord_spec,
        })
        .await;
    assert!(matches!(r, Reply::Bot { ref bot } if bot.is_front), "{r:?}");

    // Borrar.
    assert_eq!(
        cli.request(Request::DeleteBot {
            id: bot.id,
            new_front: None
        })
        .await,
        Reply::Done
    );
    let Reply::Bots { bots } = cli.request(Request::ListBots).await else {
        panic!()
    };
    assert_eq!(bots.len(), 1);
    let r = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: dm.to_string(),
            text: "¿sigues ahí?".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ),
        "{r:?}"
    );
    // El nombre queda libre.
    let r = cli.request(Request::CreateBot(spec)).await;
    assert!(matches!(r, Reply::Bot { .. }), "{r:?}");
    daemon.stop().await;
}

#[tokio::test]
async fn engines_plugins_and_secrets() {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const KEY: &str = "clave-api-que-no-debe-acabar-en-sqlite";
    const TOKEN: &str = "token-forja-que-no-debe-acabar-en-sqlite";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{"id": "modelo-local"}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v3/user"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"login": "omabot-dev"})),
        )
        .mount(&server)
        .await;

    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    cli.request(Request::Subscribe { after_seq: None }).await;

    // Catálogo.
    let Reply::Engines {
        engines,
        default_engine,
        ..
    } = cli.request(Request::ListEngines { refresh: false }).await
    else {
        panic!("esperaba Engines")
    };
    assert_eq!(default_engine, "fake");
    for id in [
        "claude",
        "codex",
        "codex-app",
        "grok",
        "ollama",
        "openrouter",
        "openai-compat",
        "fake",
    ] {
        assert!(engines.iter().any(|e| e.id == id), "falta {id}");
    }
    let or = engines.iter().find(|e| e.id == "openrouter").unwrap();
    assert_eq!(or.status, EngineStatus::NeedsApiKey);

    // Configurar un motor compatible con su URL y clave, y probarlo.
    expect_bad(
        &cli.request(Request::SetEngineConfig {
            engine_id: "claude".into(),
            base_url: None,
            api_key: None,
            clear_api_key: false,
            attempt_id: None,
        })
        .await,
    );
    let Reply::Engine { engine } = cli
        .request(Request::SetEngineConfig {
            engine_id: "openai-compat".into(),
            base_url: Some(format!("{}/v1", server.uri())),
            api_key: Some(SecretString::new(KEY)),
            clear_api_key: false,
            attempt_id: None,
        })
        .await
    else {
        panic!("esperaba Engine")
    };
    assert!(engine.has_api_key);
    assert_eq!(engine.status, EngineStatus::Unchecked);
    let Reply::ConnectionTest { result } = cli
        .request(Request::TestEngine {
            engine_id: "openai-compat".into(),
            base_url: None,
            api_key: None,
        })
        .await
    else {
        panic!("esperaba ConnectionTest")
    };
    assert!(result.ok, "{result:?}");
    assert_eq!(result.models[0].id, "modelo-local");
    let Reply::Engines { engines, .. } = cli.request(Request::ListEngines { refresh: false }).await
    else {
        panic!()
    };
    let compat = engines.iter().find(|e| e.id == "openai-compat").unwrap();
    assert!(compat.available);
    assert_eq!(compat.models[0].id, "modelo-local");

    // Complemento de GitHub (Enterprise, contra el servidor falso).
    expect_bad(
        &cli.request(Request::SavePlugin {
            id: None,
            kind: PluginKind::Github,
            display_name: String::new(),
            enabled: true,
            config: PluginConfig {
                base_url: None,
                default_repo: Some("sin-barra".into()),
                login: None,
            },
            token: None,
            clear_token: false,
        })
        .await,
    );
    let Reply::Plugin { plugin } = cli
        .request(Request::SavePlugin {
            id: None,
            kind: PluginKind::Github,
            display_name: String::new(),
            enabled: true,
            config: PluginConfig {
                base_url: Some(format!("{}/api/v3", server.uri())),
                default_repo: Some("omabot/omabot".into()),
                login: None,
            },
            token: Some(SecretString::new(TOKEN)),
            clear_token: false,
        })
        .await
    else {
        panic!("esperaba Plugin")
    };
    assert_eq!(plugin.display_name, "GitHub");
    assert_eq!(plugin.secrets, vec!["token".to_owned()]);
    let Reply::ConnectionTest { result } = cli
        .request(Request::TestPlugin {
            id: plugin.id.clone(),
        })
        .await
    else {
        panic!("esperaba ConnectionTest")
    };
    assert!(result.ok, "{result:?}");
    assert_eq!(result.identity.as_deref(), Some("omabot-dev"));
    let Reply::Plugins { plugins } = cli.request(Request::ListPlugins).await else {
        panic!()
    };
    assert_eq!(plugins[0].identity.as_deref(), Some("omabot-dev"));

    // Otra dirección sin token nuevo: el daemon lo rechaza y allí no llega nada (#625).
    let elsewhere = MockServer::start().await;
    let mut moved = plugin.config.clone();
    moved.base_url = Some(format!("{}/api/v3", elsewhere.uri()));
    let request = serde_json::json!({
        "type": "save_plugin",
        "id": plugin.id,
        "kind": "github",
        "display_name": "GitHub",
        "config": moved,
    });
    let reply = cli.request(serde_json::from_value(request).unwrap()).await;
    expect_bad(&reply);
    assert!(!format!("{reply:?}").contains(TOKEN));
    let Reply::ConnectionTest { result } = cli
        .request(Request::TestPlugin {
            id: plugin.id.clone(),
        })
        .await
    else {
        panic!("esperaba ConnectionTest")
    };
    assert!(result.ok, "la conexión anterior sigue igual: {result:?}");
    assert!(elsewhere.received_requests().await.unwrap().is_empty());

    // Permiso por bot, y al borrar el complemento se retira de los bots.
    let spec = BotSpec {
        capabilities: vec![plugin_capability(&plugin.id)],
        ..BotSpec::new("Revi")
    };
    let Reply::Bot { bot } = cli.request(Request::CreateBot(spec)).await else {
        panic!("esperaba Bot")
    };
    assert_eq!(bot.capabilities, vec![plugin_capability(&plugin.id)]);
    expect_bad(
        &cli.request(Request::CreateBot(BotSpec {
            capabilities: vec![plugin_capability("no-existe")],
            ..BotSpec::new("Otro")
        }))
        .await,
    );
    assert_eq!(
        cli.request(Request::DeletePlugin {
            id: plugin.id.clone()
        })
        .await,
        Reply::Done
    );
    loop {
        if let Event::BotUpdated { bot: b } = cli.next_event().await {
            assert_eq!(b.id, bot.id);
            assert!(b.capabilities.is_empty());
            break;
        }
    }

    // Ni la clave ni el token están en la base de datos (ni en su WAL).
    daemon.stop().await;
    for file in ["omabot.sqlite", "omabot.sqlite-wal"] {
        if let Ok(bytes) = std::fs::read(cfg.data_dir.join(file)) {
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(KEY), "clave en {file}");
            assert!(!text.contains(TOKEN), "token en {file}");
        }
    }
}

/// Criterio de #24: las tareas viven en SQLite y sobreviven a un reinicio del daemon.
#[tokio::test]
async fn tasks_are_listed_and_survive_restart() {
    use omabot_proto::{Task, TaskState};
    let dir = TempDir::new();
    let cfg = config(&dir);

    // Una tarea guardada en el store antes de arrancar (como la dejaría un daemon anterior).
    // `assigned`: una `in_progress` se reencolaría al arrancar (#25, ver `tests/restart.rs`).
    let task = {
        let store = omabot_store::Store::open(&cfg.data_dir).unwrap();
        let t = Task {
            id: uuid::Uuid::now_v7(),
            title: "Soporte para Telegram".into(),
            description: None,
            state: TaskState::Assigned,
            repo: Some("equipo/proyecto".into()),
            issue_number: Some(24),
            assigned_bot_id: None,
            worktree_path: None,
            branch: Some("feat/telegram".into()),
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            waiting_for_check: None,
            note: None,
        };
        store.insert_task(&t).unwrap();
        t
    };

    for _ in 0..2 {
        let daemon = start(cfg.clone());
        let mut cli = Client::connect(&cfg).await;
        cli.hello().await;
        let r = cli
            .request(Request::ListTasks {
                state: None,
                bot_id: None,
            })
            .await;
        assert_eq!(
            r,
            Reply::Tasks {
                tasks: vec![task.clone()]
            }
        );
        let r = cli
            .request(Request::ListTasks {
                state: Some(TaskState::Merged),
                bot_id: None,
            })
            .await;
        assert_eq!(r, Reply::Tasks { tasks: vec![] });
        let r = cli.request(Request::GetTask { id: task.id }).await;
        assert_eq!(r, Reply::Task { task: task.clone() });
        let r = cli
            .request(Request::GetTask {
                id: uuid::Uuid::now_v7(),
            })
            .await;
        assert!(
            matches!(
                r,
                Reply::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ),
            "{r:?}"
        );
        drop(cli);
        daemon.stop().await;
    }
}

/// Último `seq` del log según el daemon.
async fn last_seq(c: &mut Client) -> i64 {
    match c
        .request(Request::EventsAfter {
            seq: i64::MAX,
            limit: None,
        })
        .await
    {
        Reply::Events { events, last_seq } => {
            assert!(events.is_empty());
            last_seq
        }
        other => panic!("esperaba Events: {other:?}"),
    }
}

/// Un cliente se desconecta a mitad de turno, el turno sigue, y al reanudarse con
/// `after_seq` recibe exactamente los eventos guardados que le faltaban, en orden, y después
/// sigue en vivo sin huecos ni duplicados.
#[tokio::test]
async fn resume_with_after_seq_replays_missing_events() {
    let dir = TempDir::new();
    let mut cfg = config(&dir);
    cfg.fake_delay = Duration::from_millis(20);
    let daemon = start(cfg.clone());

    // Testigo: ve todo en vivo desde el principio.
    let mut watcher = Client::connect(&cfg).await;
    watcher.hello().await;
    let (Some(start_seq), false) = watcher.subscribe(None).await else {
        panic!("subscribed sin last_seq")
    };

    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    assert_eq!(cli.subscribe(None).await, (Some(start_seq), false));
    let Reply::MessageAccepted { reply_id, .. } = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "general".into(),
            text: "uno dos tres cuatro cinco seis".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("esperaba MessageAccepted")
    };
    // Lee hasta el primer evento guardado del turno y se va.
    let seen = loop {
        if let (_, Some(seq)) = cli.next_seq_event().await {
            break seq;
        }
    };
    assert!(seen > start_seq);
    drop(cli);

    // El turno termina sin él; el testigo lo ve entero.
    // (Hasta que la mascota vuelve a `idle`, que va justo después de `message_done`.)
    let mut live = Vec::new();
    let mut done = false;
    loop {
        let (ev, seq) = watcher.next_seq_event().await;
        done |= matches!(&ev, Event::MessageDone { message_id, .. } if *message_id == reply_id);
        let idle = matches!(
            &ev,
            Event::BotStateChanged {
                state: BotState::Idle,
                ..
            }
        );
        if let Some(seq) = seq {
            live.push((seq, ev));
        }
        if done && idle {
            break;
        }
    }
    let missing: Vec<(i64, Event)> = live.iter().filter(|(s, _)| *s > seen).cloned().collect();
    assert!(
        missing
            .iter()
            .any(|(_, e)| matches!(e, Event::MessageDone { .. })),
        "faltaba el final del turno"
    );
    let end = missing.last().unwrap().0;

    // Reanudación: primero lo perdido, en orden y sin deltas.
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    assert_eq!(cli.subscribe(Some(seen)).await, (Some(end), false));
    assert_eq!(cli.logged_until(end).await, missing);
    let seqs: Vec<i64> = missing.iter().map(|(s, _)| *s).collect();
    assert!(
        seqs.windows(2).all(|w| w[1] == w[0] + 1),
        "sin huecos: {seqs:?}"
    );

    // Y luego en vivo, empezando justo después de la frontera.
    let Reply::Bot { .. } = cli.request(Request::CreateBot(BotSpec::new("Nuevo"))).await else {
        panic!("esperaba Bot")
    };
    let (ev, seq) = cli.next_seq_event().await;
    assert_eq!(seq, Some(end + 1), "{ev:?}");
    assert!(matches!(ev, Event::ChannelCreated { .. }), "{ev:?}");

    // Ya al día, incluida la presentación del bot: nada que reenviar.
    wait_welcomes(&mut cli, 1).await;
    let mut again = Client::connect(&cfg).await;
    again.hello().await;
    let last = last_seq(&mut again).await;
    assert_eq!(again.subscribe(Some(last)).await, (Some(last), false));
    daemon.stop().await;
}

/// Espera al alta del formulario para que no queden eventos de bienvenida pendientes
/// mientras se comprueba una frontera exacta del log.
async fn wait_welcomes(cli: &mut Client, count: usize) {
    tokio::time::timeout(TIMEOUT, async {
        loop {
            let Reply::Questions { questions } =
                cli.request(Request::ListQuestions { all: false }).await
            else {
                panic!("esperaba preguntas")
            };
            if questions
                .iter()
                .filter(|q| q.form.as_ref().is_some_and(|f| f.skippable))
                .count()
                == count
            {
                break;
            }
        }
    })
    .await
    .expect("faltan presentaciones");
}

/// La frontera histórico/vivo aguanta mientras otro cliente genera eventos sin parar: los
/// `seq` llegan consecutivos, sin huecos ni repetidos.
#[tokio::test]
async fn resume_boundary_under_concurrent_events() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());

    let mut busy = Client::connect(&cfg).await;
    busy.hello().await;
    let first = last_seq(&mut busy).await;
    let spam = tokio::spawn(async move {
        for i in 0..40 {
            let r = busy
                .request(Request::CreateBot(BotSpec::new(format!("Bot{i}"))))
                .await;
            assert!(matches!(r, Reply::Bot { .. }), "{r:?}");
        }
        last_seq(&mut busy).await
    });
    // Varios clientes se reanudan mientras tanto desde el principio.
    let mut resumers = Vec::new();
    for k in 0..4 {
        tokio::time::sleep(Duration::from_millis(k * 3)).await;
        let mut c = Client::connect(&cfg).await;
        c.hello().await;
        let (Some(_), false) = c.subscribe(Some(first)).await else {
            panic!("no esperaba resync")
        };
        resumers.push(c);
    }
    let end = spam.await.unwrap();
    for mut c in resumers {
        let got = c.logged_until(end).await;
        let seqs: Vec<i64> = got.iter().map(|(s, _)| *s).collect();
        let expected: Vec<i64> = (first + 1..=end).collect();
        assert_eq!(seqs, expected);
    }
    daemon.stop().await;
}

/// Si falta más de `replay_limit` o `after_seq` es de otro log, `resync_required`.
#[tokio::test]
async fn resume_too_far_behind_requires_resync() {
    let dir = TempDir::new();
    let mut cfg = config(&dir);
    cfg.replay_limit = 3;
    let daemon = start(cfg.clone());
    let mut c = Client::connect(&cfg).await;
    c.hello().await;
    for i in 0..3 {
        c.request(Request::CreateBot(BotSpec::new(format!("B{i}"))))
            .await;
    }
    wait_welcomes(&mut c, 3).await;
    let last = last_seq(&mut c).await;
    assert!(last > 3);

    // Del log entero, con y sin límite.
    let Reply::Events {
        events,
        last_seq: l,
    } = c
        .request(Request::EventsAfter {
            seq: 0,
            limit: Some(2),
        })
        .await
    else {
        panic!("esperaba Events")
    };
    assert_eq!(l, last);
    assert_eq!(events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2]);

    let mut far = Client::connect(&cfg).await;
    far.hello().await;
    assert_eq!(far.subscribe(Some(0)).await, (Some(last), true));
    let mut future = Client::connect(&cfg).await;
    future.hello().await;
    assert_eq!(future.subscribe(Some(last + 100)).await, (Some(last), true));
    let mut near = Client::connect(&cfg).await;
    near.hello().await;
    assert_eq!(near.subscribe(Some(last - 3)).await, (Some(last), false));
    assert_eq!(near.logged_until(last).await.len(), 3);

    // Tras un resync no llega nada viejo: el siguiente evento es nuevo.
    c.request(Request::CreateBot(BotSpec::new("Otro"))).await;
    let (_, seq) = far.next_seq_event().await;
    assert_eq!(seq, Some(last + 1));
    daemon.stop().await;
}

/// Deja en `path` el socket de un proceso que ya no escucha. Un hijo que otra prueba acaba de
/// bifurcar puede retener un instante el descriptor: se espera a que nadie conteste.
fn leave_stale_socket(path: &std::path::Path) {
    use std::os::unix::net::{UnixListener, UnixStream};
    drop(UnixListener::bind(path).unwrap());
    let started = std::time::Instant::now();
    while UnixStream::connect(path).is_ok() {
        assert!(started.elapsed() < TIMEOUT, "el socket sigue en uso");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// SO_PEERCRED: un daemon que solo admite otro uid cierra la conexión sin contestar; el
/// socket es 0600 y su directorio 0700.
#[tokio::test]
async fn socket_is_private_and_rejects_other_uids() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = TempDir::new();
    let cfg = config(&dir);

    // Restos de una ejecución anterior, también de una versión que no reservaba el nombre del de
    // herramientas: se sustituyen al arrancar.
    let tools = cfg.tools_socket_path();
    std::fs::create_dir_all(tools.parent().unwrap()).unwrap();
    for path in [&cfg.socket_path, &tools] {
        leave_stale_socket(path);
    }
    assert!(!cfg.tools_lock_path().exists());

    let daemon = start(cfg.clone());
    let meta = std::fs::metadata(&cfg.socket_path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let tools_meta = std::fs::metadata(&tools).unwrap();
    assert_eq!(tools_meta.permissions().mode() & 0o777, 0o600);
    UnixStream::connect(&tools).await.unwrap();
    let parent = std::fs::metadata(cfg.socket_path.parent().unwrap()).unwrap();
    assert_eq!(parent.permissions().mode() & 0o777, 0o700);
    // El mismo uid entra.
    let mut ok = Client::connect(&cfg).await;
    ok.hello().await;
    drop(ok);
    daemon.stop().await;
    assert!(!tools.exists(), "el de herramientas se borra al apagar");

    let other = meta.uid().wrapping_add(1);
    let daemon = start_with(cfg.clone(), |d| d.with_allowed_uid(other));
    // Se cierra sin leer nada: el cliente ve el fin de la conexión.
    let mut c = Client::connect(&cfg).await;
    assert!(c.read().await.is_none(), "la conexión debía cerrarse");
    let mut lines = BufReader::new(UnixStream::connect(&tools).await.unwrap()).lines();
    let end = tokio::time::timeout(TIMEOUT, lines.next_line()).await;
    assert!(
        matches!(end, Ok(Ok(None))),
        "la de herramientas, también: {end:?}"
    );
    daemon.stop().await;
}

/// Lo que ocupe cualquiera de los dos nombres y no sea un resto se conserva: el arranque falla
/// con un error claro, sin dejar sockets ni haber borrado el resto que hubiera en el otro.
#[tokio::test]
async fn foreign_entries_on_either_socket_name_are_kept() {
    use std::os::unix::{fs::MetadataExt, net::UnixListener};
    let dir = TempDir::new();
    let cfg = config(&dir);
    let tools = cfg.tools_socket_path();
    let run = cfg.socket_path.parent().unwrap().to_owned();
    std::fs::create_dir_all(&run).unwrap();
    let target = run.join("destino");
    std::fs::write(&target, "ajeno").unwrap();
    let ino = |path: &std::path::Path| std::fs::symlink_metadata(path).unwrap().ino();

    for (path, other) in [(&cfg.socket_path, &tools), (&tools, &cfg.socket_path)] {
        leave_stale_socket(other);
        for kind in ["fichero", "carpeta", "enlace", "en uso"] {
            let mut live = None;
            match kind {
                "fichero" => std::fs::write(path, "ajeno").unwrap(),
                "carpeta" => std::fs::create_dir(path).unwrap(),
                "enlace" => std::os::unix::fs::symlink(&target, path).unwrap(),
                _ => live = Some(UnixListener::bind(path).unwrap()),
            }
            let before = (ino(path), ino(other));
            let err = Daemon::bind(cfg.clone()).err().expect(kind);
            let err = format!("{err:#}");
            assert!(
                err.contains("No se pudo comprobar si el socket anterior está huérfano"),
                "{kind}: {err}"
            );
            assert!(err.contains("cambia OMABOT_SOCKET"), "{kind}: {err}");
            assert_eq!((ino(path), ino(other)), before, "{kind}");
            if live.is_some() {
                UnixStream::connect(path).await.expect("sigue en uso");
            }
            if kind == "carpeta" {
                std::fs::remove_dir(path).unwrap();
            } else {
                std::fs::remove_file(path).unwrap();
            }
        }
        std::fs::remove_file(other).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "ajeno");

    // Los intentos fallidos han soltado los cerrojos.
    let daemon = start(cfg.clone());
    Client::connect(&cfg).await.hello().await;
    daemon.stop().await;
}

/// Cada instancia reserva ambos nombres: si comparten alguno, la segunda no arranca, sea cual sea,
/// y la primera sigue atendiendo.
#[tokio::test]
async fn instances_that_share_a_socket_name_do_not_start_together() {
    let dir = TempDir::new();
    let short = config(&dir);
    let mut long = config(&dir);
    long.socket_path = short.tools_socket_path();
    long.data_dir = dir.0.join("otros-datos");

    for (first, second) in [(&short, &long), (&long, &short)] {
        let daemon = start(first.clone());
        let err = Daemon::bind(second.clone()).err().expect("debía fallar");
        assert!(err.to_string().contains("ya hay un omabotd"), "{err:#}");
        Client::connect(first).await.hello().await;
        UnixStream::connect(first.tools_socket_path())
            .await
            .unwrap();
        daemon.stop().await;
    }
}

/// Al parar, o si no llega a servir, el daemon solo borra los sockets que siguen siendo suyos.
#[tokio::test]
async fn stopping_keeps_a_name_that_is_no_longer_its_own() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let tools = cfg.tools_socket_path();
    let daemon = start(cfg.clone());
    std::fs::remove_file(&tools).unwrap();
    std::fs::write(&tools, "ajeno").unwrap();
    daemon.stop().await;
    assert!(!cfg.socket_path.exists());
    assert_eq!(std::fs::read_to_string(&tools).unwrap(), "ajeno");
    std::fs::remove_file(&tools).unwrap();

    // Enlazado y soltado sin servir.
    start(cfg.clone()).stop().await;
    let daemon = Daemon::bind(cfg.clone()).unwrap();
    assert!(cfg.socket_path.exists() && tools.exists());
    drop(daemon);
    assert!(!cfg.socket_path.exists() && !tools.exists());
}

// ───────────────────────────── Adjuntos ─────────────────────────────

fn b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(s: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}

impl Client {
    /// Sube `bytes` en trozos de `chunk` bytes, como lo haría la app. Devuelve la respuesta
    /// final (el adjunto o el error).
    async fn upload(&mut self, name: &str, bytes: &[u8], chunk: usize) -> Reply {
        let mut upload_id = None;
        let mut offset = 0;
        loop {
            let end = (offset + chunk).min(bytes.len());
            let last = end == bytes.len();
            let reply = self
                .request(Request::UploadAttachment {
                    upload_id,
                    name: if upload_id.is_none() {
                        name.into()
                    } else {
                        String::new()
                    },
                    mime: None,
                    size: bytes.len() as u64,
                    offset: offset as u64,
                    data: b64(&bytes[offset..end]),
                    last,
                })
                .await;
            match reply {
                Reply::UploadProgress {
                    upload_id: id,
                    received,
                } if !last => {
                    assert_eq!(received, end as u64);
                    upload_id = Some(id);
                    offset = end;
                }
                other => return other,
            }
        }
    }

    /// Lee un adjunto entero a trozos con `get_attachment`.
    async fn download(&mut self, id: uuid::Uuid) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let reply = self
                .request(Request::GetAttachment {
                    id,
                    offset: out.len() as u64,
                    length: None,
                })
                .await;
            let Reply::AttachmentData {
                data, eof, offset, ..
            } = reply
            else {
                panic!("get_attachment: {reply:?}")
            };
            assert_eq!(offset, out.len() as u64);
            out.extend(unb64(&data));
            if eof {
                return out;
            }
        }
    }
}

/// Un PNG mínimo (cabecera válida; el contenido da igual para el motor falso).
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRcaptura de prueba";

#[tokio::test]
async fn attachments_upload_in_chunks_reach_the_engine_and_persist() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    assert!(matches!(
        cli.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));

    // Un fichero grande en varios trozos (más de una línea de 1 MiB en total).
    let big: Vec<u8> = (0..1_500_000u32).map(|i| (i % 251) as u8).collect();
    let Reply::Attachment { attachment: data } = cli
        .upload("../../datos.bin", &big, omabot_proto::UPLOAD_CHUNK_SIZE)
        .await
    else {
        panic!("subida del fichero grande")
    };
    assert_eq!(data.name, "datos.bin");
    assert_eq!(data.size, big.len() as u64);
    assert_eq!(data.kind, AttachmentKind::File);
    assert_eq!(data.mime, "application/octet-stream");
    let on_disk = cfg
        .data_dir
        .join("attachments")
        .join(data.id.to_string())
        .join("datos.bin");
    assert_eq!(std::fs::read(&on_disk).unwrap(), big);

    // Una captura pegada, sin nombre: se detecta por su magia.
    let Reply::Attachment { attachment: shot } = cli.upload("", PNG, 8).await else {
        panic!("subida de la captura")
    };
    assert_eq!(
        (shot.name.as_str(), shot.mime.as_str()),
        ("adjunto.png", "image/png")
    );
    assert_eq!(shot.kind, AttachmentKind::Image);
    // Y una nota de texto, que el motor recibe ya leída.
    let Reply::Attachment { attachment: note } = cli.upload("notas.md", b"# Hola", 1024).await
    else {
        panic!("subida de la nota")
    };
    assert_eq!(note.mime, "text/markdown");

    // Mensaje solo con adjuntos (sin texto).
    let reply = cli
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "general".into(),
            text: String::new(),
            attachments: vec![shot.id, data.id, note.id],
            mode: Default::default(),
            effort: None,
        })
        .await;
    let Reply::MessageAccepted {
        reply_id,
        message_id,
        ..
    } = reply
    else {
        panic!("send_message: {reply:?}")
    };
    let events = cli.events_until_end_of(reply_id).await;
    let created = events
        .iter()
        .find_map(|e| match e {
            Event::MessageCreated { message } if message.id == message_id => Some(message),
            _ => None,
        })
        .expect("message_created del mensaje humano");
    assert_eq!(
        created.attachments,
        vec![shot.clone(), data.clone(), note.clone()]
    );
    let Some(Event::MessageDone { text, .. }) = events.last() else {
        panic!("{events:?}")
    };
    assert!(
        text.ends_with(&format!(
            " Adjuntos: adjunto.png (image/png, {} B, imagen, en disco); datos.bin \
             (application/octet-stream, {} B, en disco); notas.md (text/markdown, 6 B, en disco, \
             con texto).",
            PNG.len(),
            big.len()
        )),
        "{text}"
    );

    // Un adjunto ya enviado no se puede volver a enviar, ni uno inexistente.
    for (ids, code) in [
        (vec![shot.id], ErrorCode::Conflict),
        (vec![uuid::Uuid::now_v7()], ErrorCode::NotFound),
    ] {
        let r = cli
            .request(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: "general".into(),
                text: "otra vez".into(),
                attachments: ids,
                mode: Default::default(),
                effort: None,
            })
            .await;
        assert!(
            matches!(r, Reply::Error { code: c, .. } if c == code),
            "{r:?}"
        );
    }

    // Tras reiniciar, el historial conserva los adjuntos y se pueden leer.
    drop(cli);
    daemon.stop().await;
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    let Reply::Messages { messages, .. } = cli
        .request(Request::ListMessages {
            channel: "general".into(),
            limit: None,
        })
        .await
    else {
        panic!("list_messages")
    };
    let human = messages.iter().find(|m| m.id == message_id).unwrap();
    assert_eq!(
        human.attachments,
        vec![shot.clone(), data.clone(), note.clone()]
    );
    assert_eq!(cli.download(data.id).await, big);
    assert_eq!(cli.download(shot.id).await, PNG);
    let r = cli
        .request(Request::GetAttachment {
            id: uuid::Uuid::now_v7(),
            offset: 0,
            length: None,
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ),
        "{r:?}"
    );
    daemon.stop().await;
}

#[tokio::test]
async fn attachment_size_limit_is_configurable() {
    let dir = TempDir::new();
    let mut cfg = config(&dir);
    cfg.max_attachment_bytes = 1000;
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;

    let ok = vec![b'x'; 1000];
    assert!(matches!(
        cli.upload("ok.txt", &ok, 300).await,
        Reply::Attachment { .. }
    ));
    let big = vec![b'x'; 1001];
    let r = cli.upload("grande.txt", &big, 300).await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::AttachmentTooLarge,
                ..
            }
        ),
        "{r:?}"
    );
    // Un cliente que anuncia menos de lo que manda tampoco se lo salta.
    let first = cli
        .request(Request::UploadAttachment {
            upload_id: None,
            name: "trampa.txt".into(),
            mime: None,
            size: 10,
            offset: 0,
            data: b64(&[b'x'; 10]),
            last: false,
        })
        .await;
    let Reply::UploadProgress { upload_id, .. } = first else {
        panic!("{first:?}")
    };
    let r = cli
        .request(Request::UploadAttachment {
            upload_id: Some(upload_id),
            name: String::new(),
            mime: None,
            size: 0,
            offset: 10,
            data: b64(&[b'x'; 991]),
            last: true,
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::AttachmentTooLarge,
                ..
            }
        ),
        "{r:?}"
    );
    // Lo subido a medias no queda en disco.
    let uploads = cfg.data_dir.join("attachments").join(".uploads");
    assert_eq!(std::fs::read_dir(uploads).unwrap().count(), 0);
    daemon.stop().await;
}

#[tokio::test]
async fn oversized_line_is_rejected_and_daemon_keeps_serving() {
    use tokio::io::AsyncReadExt;
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut other = Client::connect(&cfg).await;
    other.hello().await;

    // 2 MiB sin salto de línea. El daemon cierra antes de leerlo todo, así que la escritura
    // va aparte y puede fallar.
    let (mut rd, mut wr) = UnixStream::connect(&cfg.socket_path)
        .await
        .unwrap()
        .into_split();
    let writer = tokio::spawn(async move {
        let _ = wr.write_all(&vec![b'a'; 2 << 20]).await;
    });
    let mut answer = Vec::new();
    tokio::time::timeout(TIMEOUT, async {
        let mut buf = [0u8; 4096];
        // Hasta el cierre (EOF o reinicio de la conexión).
        while let Ok(n @ 1..) = rd.read(&mut buf).await {
            answer.extend_from_slice(&buf[..n]);
        }
    })
    .await
    .expect("el daemon cierra la conexión");
    let _ = writer.await;
    let answer = String::from_utf8(answer).unwrap();
    let first = answer.lines().next().expect("respuesta de error");
    let msg: ServerMessage = serde_json::from_str(first).unwrap();
    assert!(
        matches!(
            msg,
            ServerMessage::Reply {
                reply: Reply::Error {
                    code: ErrorCode::MessageTooLarge,
                    ..
                },
                ..
            }
        ),
        "{msg:?}"
    );

    // Los demás clientes siguen atendidos.
    assert!(matches!(
        other.request(Request::Status).await,
        Reply::Status { .. }
    ));
    let mut again = Client::connect(&cfg).await;
    again.hello().await;

    // Un texto de más de 256 KiB cabe en la línea pero no es un mensaje válido.
    let r = again
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "general".into(),
            text: "x".repeat(omabot_proto::MAX_MESSAGE_TEXT + 1),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::MessageTooLarge,
                ..
            }
        ),
        "{r:?}"
    );
    daemon.stop().await;
}

/// El mismo CreateBot que usa la app arranca la conversación, sin SendMessage.
async fn create_and_receive_welcome(
    cli: &mut Client,
    name: &str,
) -> (omabot_proto::Bot, omabot_proto::Question) {
    let Reply::Bot { bot } = cli
        .request(Request::CreateBot(BotSpec {
            soul: Some("Ayudo a ordenar ideas.".into()),
            instructions: Some("Respeta los borradores.".into()),
            effort: Some("high".into()),
            personal_config: Some(true),
            ..BotSpec::new(name)
        }))
        .await
    else {
        panic!("esperaba Bot")
    };
    let channel = bot.channel_id.unwrap();
    let mut greeting = None;
    loop {
        match cli.next_event().await {
            Event::MessageDone {
                bot_id,
                channel_id,
                message_id,
                text,
                ..
            } if bot.id == bot_id => {
                assert_eq!(channel_id, channel);
                assert!(greeting.replace(message_id).is_none());
                assert!(
                    text.starts_with("Recibido:") && text.contains("Preséntate"),
                    "{text}"
                );
            }
            Event::QuestionAsked { question } if bot.id == question.bot_id => {
                assert!(greeting.is_some());
                assert_eq!(question.channel_id, Some(channel));
                let form = question.form.as_ref().unwrap();
                assert!(form.skippable);
                assert_eq!(form.fields.len(), 3);
                let Reply::Messages { messages, .. } = cli
                    .request(Request::ListMessages {
                        channel: channel.to_string(),
                        limit: None,
                    })
                    .await
                else {
                    panic!("esperaba historial")
                };
                assert_eq!(messages.len(), 1);
                assert_eq!(Some(messages[0].id), greeting);
                assert_eq!(
                    messages[0].author,
                    omabot_proto::Author::Bot { bot_id: bot.id }
                );
                return (bot, question);
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn welcome_answers_are_proposals_until_the_person_accepts_them() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    cli.subscribe(None).await;
    let (bot, question) = create_and_receive_welcome(&mut cli, "Nube").await;
    let files = Request::GetBotFiles { bot_id: bot.id };
    let routines = Request::ListRoutines {
        bot_id: Some(bot.id),
    };
    let before = cli.request(files.clone()).await;
    let options = question.form.unwrap().fields[2].options.clone();
    let answer = Request::AnswerForm {
        id: question.id,
        values: [
            ("goal".into(), vec!["Ordena el material del equipo".into()]),
            ("tone".into(), vec!["Paso a paso".into()]),
            ("routine".into(), vec![options[0].clone()]),
        ]
        .into(),
    };
    assert!(matches!(
        cli.request(answer.clone()).await,
        Reply::Question { .. }
    ));
    assert!(matches!(
        cli.request(answer).await,
        Reply::Error {
            code: ErrorCode::Conflict,
            ..
        }
    ));
    assert_eq!(cli.request(files.clone()).await, before);
    assert!(
        matches!(cli.request(routines.clone()).await, Reply::Routines { routines } if routines.is_empty())
    );
    let Reply::BotProposals { proposals } = cli
        .request(Request::ListBotProposals {
            all: false,
            bot_id: Some(bot.id),
        })
        .await
    else {
        panic!("esperaba propuesta de identidad")
    };
    assert_eq!(proposals.len(), 1);
    let proposal = &proposals[0];
    assert_eq!(proposal.proposed_by, bot.id);
    assert_eq!(proposal.changes.len(), 2);
    let Reply::RoutineProposals {
        proposals: routine_proposals,
    } = cli
        .request(Request::ListRoutineProposals { all: false })
        .await
    else {
        panic!("esperaba propuesta de rutina")
    };
    assert_eq!(routine_proposals.len(), 1);
    assert_eq!(routine_proposals[0].spec.bot_id, bot.id);
    assert!(!routine_proposals[0].spec.instruction.contains("  "));
    assert!(matches!(
        cli.request(Request::AcceptBotProposal { id: proposal.id })
            .await,
        Reply::BotProposalAccepted { .. }
    ));
    assert!(matches!(
        cli.request(Request::AcceptRoutineProposal {
            id: routine_proposals[0].id
        })
        .await,
        Reply::RoutineProposalAccepted { .. }
    ));
    let Reply::Bots { bots } = cli.request(Request::ListBots).await else {
        panic!("esperaba bots")
    };
    let updated = bots.iter().find(|updated| updated.id == bot.id).unwrap();
    assert_eq!(updated.effort.as_deref(), Some("high"));
    assert!(updated.personal_config);
    let Reply::BotFiles { files, .. } = cli.request(files).await else {
        panic!("esperaba ficheros")
    };
    let content = |name| {
        files
            .iter()
            .find(|f| f.name == name)
            .unwrap()
            .content
            .as_str()
    };
    assert!(
        content(omabot_proto::BOT_FILE_SOUL)
            .contains("Ayudo a ordenar ideas.\n\n- Mi cometido: Ordena el material del equipo")
    );
    assert!(
        content(omabot_proto::BOT_FILE_AGENTS)
            .contains("Respeta los borradores.\n\n- Estilo de respuesta: Paso a paso.")
    );
    assert!(
        matches!(cli.request(routines).await, Reply::Routines { routines } if routines.len() == 1)
    );
    daemon.stop().await;
}

#[tokio::test]
async fn welcome_survives_restart_can_be_skipped_and_does_not_repeat() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    cli.subscribe(None).await;
    let (bot, question) = create_and_receive_welcome(&mut cli, "Eco").await;
    let (other, other_question) = create_and_receive_welcome(&mut cli, "Brisa").await;
    drop(cli);
    daemon.stop().await;

    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.hello().await;
    let Reply::Questions { questions } = cli.request(Request::ListQuestions { all: false }).await
    else {
        panic!("esperaba preguntas")
    };
    assert!(questions.iter().any(|q| q.id == question.id));
    assert!(
        matches!(cli.request(Request::AnswerForm { id: question.id, values: Default::default() }).await,
        Reply::Question { question } if question.answer.as_deref() == Some("Saltar"))
    );
    assert!(
        matches!(cli.request(Request::AnswerQuestion { id: other_question.id, answer: "Saltar".into(), grant: None }).await,
        Reply::Question { question } if question.answer.as_deref() == Some("Saltar"))
    );
    for bot in [bot, other] {
        assert!(
            matches!(cli.request(Request::ListBotProposals { all: true, bot_id: Some(bot.id) }).await,
            Reply::BotProposals { proposals } if proposals.is_empty())
        );
        let channel = bot.channel_id.unwrap();
        assert!(matches!(
            cli.request(Request::NewConversation {
                bot_id: bot.id,
                channel_id: Some(channel)
            })
            .await,
            Reply::ConversationReset { .. }
        ));
        assert!(
            matches!(cli.request(Request::ListMessages { channel: channel.to_string(), limit: None }).await,
            Reply::Messages { messages, .. } if messages.iter().filter(|m| matches!(m.author, omabot_proto::Author::Bot { .. })).count() == 1)
        );
    }
    assert!(
        matches!(cli.request(Request::ListRoutineProposals { all: true }).await, Reply::RoutineProposals { proposals } if proposals.is_empty())
    );
    assert!(
        matches!(cli.request(Request::ListQuestions { all: false }).await, Reply::Questions { questions } if questions.is_empty())
    );
    daemon.stop().await;
}
