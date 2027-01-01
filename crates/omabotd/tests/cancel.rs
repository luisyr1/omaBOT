//! Cancelar turnos (#15): el daemon en el propio proceso con un `claude` falso (un script
//! de shell) que escribe un poco, deja un nieto durmiendo y se queda esperando. Se comprueba
//! en `/proc` que no queda ningún proceso vivo.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use omabot_engines::ClaudeCodeConfig;
use omabot_proto::{
    BotState, ClientMessage, Event, MessageId, PROTOCOL_VERSION, Reply, Request, ServerMessage,
    to_line,
};
use omabotd::{Config, Daemon, SecretsBackend};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

const TIMEOUT: Duration = Duration::from_secs(10);

mod tmpdir;

/// Directorio de la prueba con ruta corta (ver `tests/tmpdir`, #455).
struct TempDir(PathBuf, #[allow(dead_code)] tmpdir::TempDir);

impl TempDir {
    fn new() -> Self {
        let t = tmpdir::TempDir::new("omabot-c-");
        Self(t.0.clone(), t)
    }
}

/// `claude` falso: anuncia la sesión, escribe «trabajando», lanza un nieto que duerme,
/// apunta los PID de los dos (uno por turno) y espera.
///
/// El script lo escribe un `sh` aparte: si lo escribiera este proceso, otro test que hiciera
/// `fork` a la vez podría heredar el descriptor y el `exec` fallaría con ETXTBSY.
fn fake_claude(dir: &Path) -> PathBuf {
    let script = dir.join("claude");
    let body = format!(
        "#!/bin/sh\nhead -n 1 >/dev/null\n\
         echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}}'\n\
         echo '{{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"trabajando\"}}}}}}'\n\
         sleep 300 &\necho \"$$ $!\" >> {pids}\nwait\n",
        pids = dir.join("pids").display()
    );
    let ok = std::process::Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
        ])
        .arg(body)
        .arg(&script)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    script
}

/// `claude` falso que escribe «trabajando», sigue un rato (`secs`) y termina bien.
fn finishing_claude(dir: &Path, secs: u32) -> PathBuf {
    let script = dir.join("claude-termina");
    let body = format!(
        "#!/bin/sh\nhead -n 1 >/dev/null\n\
         echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}}'\n\
         echo '{{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"trabajando\"}}}}}}'\n\
         echo \"$$\" >> {pids}\nsleep {secs}\n\
         echo '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"hecho\",\"session_id\":\"s1\"}}'\n",
        pids = dir.join("pids").display()
    );
    let ok = std::process::Command::new("sh")
        .args([
            "-c",
            "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
        ])
        .arg(body)
        .arg(&script)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    script
}

fn config(dir: &TempDir) -> Config {
    Config {
        socket_path: dir.0.join("run").join("omabotd.sock"),
        data_dir: dir.0.join("data"),
        default_engine: "claude".into(),
        detect_engines_at_startup: false,
        claude: ClaudeCodeConfig {
            program: fake_claude(&dir.0),
            ..Default::default()
        },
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

    /// Manda la señal de apagado sin esperar a que el daemon termine.
    fn signal(self) -> tokio::task::JoinHandle<anyhow::Result<()>> {
        let _ = self.stop.send(());
        self.task
    }
}

fn start(cfg: Config) -> Running {
    assert!(
        !cfg.detect_engines_at_startup,
        "las pruebas de cancelación deben omitir las sondas de arranque"
    );
    let data_dir = cfg.data_dir.clone();
    let daemon = Daemon::bind(cfg).expect("bind");
    let (stop, rx) = oneshot::channel::<()>();
    // Retiene el directorio de la prueba hasta soltarse, también si el test falla.
    let task = tmpdir::spawn_serve(
        &data_dir,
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
    pending: std::collections::VecDeque<Event>,
}

impl Client {
    async fn connect(cfg: &Config) -> Self {
        let s = UnixStream::connect(&cfg.socket_path).await.unwrap();
        let (r, w) = s.into_split();
        let mut c = Self {
            lines: BufReader::new(r).lines(),
            writer: w,
            next_id: 0,
            pending: Default::default(),
        };
        c.request(Request::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: "test".into(),
            client_version: None,
        })
        .await;
        c.request(Request::Subscribe { after_seq: None }).await;
        c
    }

    async fn read(&mut self) -> ServerMessage {
        let line = timeout(TIMEOUT, self.lines.next_line())
            .await
            .expect("timeout leyendo del daemon")
            .unwrap()
            .expect("conexión cerrada");
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, req: Request) -> Reply {
        self.next_id += 1;
        let id = self.next_id;
        let line = to_line(&ClientMessage { id, req });
        self.writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            match self.read().await {
                ServerMessage::Reply { id: rid, reply } if rid == id => return reply,
                ServerMessage::Reply { .. } => {}
                ServerMessage::Event { event, .. } => self.pending.push_back(event),
            }
        }
    }

    async fn next_event(&mut self) -> Event {
        if let Some(e) = self.pending.pop_front() {
            return e;
        }
        loop {
            if let ServerMessage::Event { event, .. } = self.read().await {
                return event;
            }
        }
    }

    async fn wait_event(&mut self, pred: impl Fn(&Event) -> bool) -> Event {
        loop {
            let ev = self.next_event().await;
            if pred(&ev) {
                return ev;
            }
        }
    }

    async fn send(&mut self, text: &str) -> (MessageId, uuid::Uuid) {
        match self
            .request(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: "general".into(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await
        {
            Reply::MessageAccepted {
                reply_id, bot_id, ..
            } => (reply_id, bot_id),
            other => panic!("{other:?}"),
        }
    }
}

/// ¿Sigue vivo el proceso? Un zombi cuenta como muerto.
fn alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.trim_start().chars().next())
            .is_some_and(|s| s != 'Z' && s != 'X'),
        Err(_) => false,
    }
}

/// PID de la CLI falsa y de su nieto, de los `turns` primeros turnos.
async fn pids(dir: &TempDir, turns: usize) -> Vec<u32> {
    timeout(TIMEOUT, async {
        loop {
            let text = std::fs::read_to_string(dir.0.join("pids")).unwrap_or_default();
            let pids: Vec<u32> = text
                .split_whitespace()
                .map(|p| p.parse().unwrap())
                .collect();
            if pids.len() >= turns * 2 {
                return pids;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el motor no apuntó sus PID")
}

#[tokio::test]
async fn cancel_turn_kills_process_group_and_settles_the_mascot() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;

    let (reply_id, bot_id) = cli.send("haz algo largo").await;
    // Un segundo mensaje queda en cola detrás del primero.
    let (queued_id, _) = cli.send("y luego esto").await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == reply_id),
    )
    .await;
    let procs = pids(&dir, 1).await;
    assert!(procs.iter().all(|p| alive(*p)), "{procs:?}");

    // Petición sin bot ni turno: error.
    assert!(matches!(
        cli.request(Request::CancelTurn {
            bot_id: None,
            turn_id: None
        })
        .await,
        Reply::Error { .. }
    ));

    let Reply::TurnsCancelled { mut turn_ids } = cli
        .request(Request::CancelTurn {
            bot_id: Some(bot_id),
            turn_id: None,
        })
        .await
    else {
        panic!("esperaba TurnsCancelled");
    };
    turn_ids.sort();
    let mut expected = vec![reply_id, queued_id];
    expected.sort();
    assert_eq!(turn_ids, expected);
    // La respuesta llega con los procesos ya muertos: nada de huérfanos.
    for p in &procs {
        assert!(!alive(*p), "el proceso {p} sigue vivo");
    }
    // El turno en cola no llegó a lanzar el motor.
    assert_eq!(pids(&dir, 1).await.len(), 2);

    let ev = cli
        .wait_event(
            |e| matches!(e, Event::TurnCancelled { message_id, .. } if *message_id == reply_id),
        )
        .await;
    let Event::TurnCancelled { text, engine, .. } = ev else {
        unreachable!()
    };
    assert_eq!(text, "trabajando");
    assert_eq!(engine.as_deref(), Some("claude"));
    // `turn_cancelled` queda en el log con su `seq`: se reenvía al reanudar con `after_seq`.
    let Reply::Events { events, .. } = cli
        .request(Request::EventsAfter {
            seq: 0,
            limit: Some(1000),
        })
        .await
    else {
        panic!()
    };
    assert!(events.iter().any(
        |e| matches!(&e.event, Event::TurnCancelled { message_id, .. } if *message_id == reply_id)
    ));
    cli.wait_event(|e| {
        matches!(e, Event::BotStateChanged { state: BotState::Idle, bot_id: b } if *b == bot_id)
    })
    .await;
    let Reply::BotStates { states } = cli.request(Request::BotStates).await else {
        panic!()
    };
    assert_eq!(states[0].state, BotState::Idle);

    // El texto parcial queda guardado y marcado.
    let Reply::Messages { messages, .. } = cli
        .request(Request::ListMessages {
            channel: "general".into(),
            limit: None,
        })
        .await
    else {
        panic!()
    };
    let saved = messages.iter().find(|m| m.id == reply_id).expect("parcial");
    assert!(saved.text.starts_with("trabajando") && saved.text.contains("cancelado"));
    assert!(!messages.iter().any(|m| m.id == queued_id));

    // Cancelar un turno ya cancelado no hace nada; uno inexistente es un error.
    assert_eq!(
        cli.request(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(reply_id)
        })
        .await,
        Reply::TurnsCancelled { turn_ids: vec![] }
    );
    assert!(matches!(
        cli.request(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(uuid::Uuid::now_v7())
        })
        .await,
        Reply::Error { .. }
    ));
    // El bot sigue funcionando: el siguiente turno arranca otra CLI.
    let (next_id, _) = cli.send("otra vez").await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == next_id),
    )
    .await;
    let procs = pids(&dir, 2).await;
    let Reply::TurnsCancelled { turn_ids } = cli
        .request(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(next_id),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(turn_ids, vec![next_id]);
    assert!(procs.iter().all(|p| !alive(*p)), "{procs:?}");
    daemon.stop().await;
}

/// Cancelar solo el turno en curso (por id, como el botón de la cabecera) no toca la cola de
/// la persona: el mensaje en cola sigue su curso y llega a su motor.
#[tokio::test]
async fn cancel_active_turn_by_id_keeps_the_queue_and_runs_it() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;

    let (reply_id, _bot_id) = cli.send("haz algo largo").await;
    // Un segundo mensaje de la persona queda en cola detrás del primero.
    let (queued_id, _) = cli.send("y luego esto").await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == reply_id),
    )
    .await;
    let procs = pids(&dir, 1).await;

    let Reply::TurnsCancelled { turn_ids } = cli
        .request(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(reply_id),
        })
        .await
    else {
        panic!("esperaba TurnsCancelled");
    };
    // Solo el turno en curso: el de la cola no se toca.
    assert_eq!(turn_ids, vec![reply_id]);
    for p in &procs {
        assert!(!alive(*p), "el proceso {p} sigue vivo");
    }

    // La cola sobrevive: el mensaje en cola arranca su propia CLI y empieza a escribir.
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == queued_id),
    )
    .await;
    let all = pids(&dir, 2).await;
    assert_eq!(all.len(), 4, "{all:?}");

    // El turno cancelado queda marcado; el de la cola sigue en marcha.
    let Reply::Messages { messages, .. } = cli
        .request(Request::ListMessages {
            channel: "general".into(),
            limit: None,
        })
        .await
    else {
        panic!()
    };
    assert!(
        messages
            .iter()
            .any(|m| m.id == reply_id && m.text.contains("cancelado"))
    );
    assert!(!messages.iter().any(|m| m.id == queued_id));

    // Limpieza: se cancela el de la cola por su id.
    let Reply::TurnsCancelled { turn_ids } = cli
        .request(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(queued_id),
        })
        .await
    else {
        panic!()
    };
    assert_eq!(turn_ids, vec![queued_id]);
    daemon.stop().await;
}

#[tokio::test]
async fn shutdown_cancels_running_turns() {
    let dir = TempDir::new();
    let cfg = config(&dir);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    let (reply_id, _) = cli.send("haz algo largo").await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == reply_id),
    )
    .await;
    let procs = pids(&dir, 1).await;
    assert!(procs.iter().all(|p| alive(*p)));
    daemon.stop().await;
    for p in &procs {
        assert!(
            !alive(*p),
            "el proceso {p} sigue vivo tras apagar el daemon"
        );
    }
}

/// Mensaje guardado en `general` con id `id`, leído de la base de datos con el daemon parado.
fn saved_message(cfg: &Config, id: MessageId) -> Option<omabot_proto::Message> {
    let store = omabot_store::Store::open(&cfg.data_dir).unwrap();
    let general = store.find_channel("general").unwrap().unwrap();
    store
        .recent_messages(general.id, 100)
        .unwrap()
        .into_iter()
        .find(|m| m.id == id)
}

#[tokio::test]
async fn shutdown_grace_lets_the_running_turn_finish() {
    let dir = TempDir::new();
    let mut cfg = config(&dir);
    cfg.claude.program = finishing_claude(&dir.0, 2);
    cfg.shutdown_grace = Duration::from_secs(20);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    let (reply_id, _) = cli.send("haz algo que tarda un poco").await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == reply_id),
    )
    .await;
    let started = std::time::Instant::now();
    let server = daemon.signal();
    // Ya apagándose: un mensaje nuevo espera en la cola (#357), sin llegar al motor.
    sleep(Duration::from_millis(300)).await;
    let (late_id, _) = cli.send("y esto otro").await;
    cli.wait_event(
        |e| matches!(e, Event::QueueChanged { items, .. } if items.iter().any(|q| q.id == late_id)),
    )
    .await;
    // El turno en marcha termina bien dentro del plazo.
    let ev = cli
        .wait_event(
            |e| matches!(e, Event::MessageDone { message_id, .. } if *message_id == reply_id),
        )
        .await;
    let Event::MessageDone { text, .. } = ev else {
        unreachable!()
    };
    // El texto es el que llegó en streaming; sin marca de cancelado.
    assert_eq!(text, "trabajando");
    server.await.unwrap().unwrap();
    // Sale en cuanto termina el turno, sin agotar el plazo.
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
    // Solo se lanzó una CLI (el turno tardío no llegó al motor), que acaba sola tras dar su
    // resultado (con la máquina cargada, unos milisegundos después de que salga el daemon).
    let text = std::fs::read_to_string(dir.0.join("pids")).unwrap();
    let pids: Vec<u32> = text
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect();
    assert_eq!(pids.len(), 1, "{pids:?}");
    timeout(TIMEOUT, async {
        while alive(pids[0]) {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("la CLI sigue viva");
    let saved = saved_message(&cfg, reply_id).expect("respuesta guardada");
    assert_eq!(saved.text, "trabajando");
    assert!(saved_message(&cfg, late_id).is_none());

    // El mensaje en cola sobrevive al reinicio: el siguiente arranque lo atiende (#357).
    let queue = std::fs::read_to_string(cfg.data_dir.join("queue.json")).unwrap();
    assert!(queue.contains("y esto otro"), "{queue}");
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDone { message_id, .. } if *message_id == late_id),
    )
    .await;
    let asked = std::fs::read_to_string(dir.0.join("pids")).unwrap();
    assert_eq!(asked.split_whitespace().count(), 2, "{asked}");
    assert!(!cfg.data_dir.join("queue.json").exists());
    daemon.stop().await;
    let general = omabot_store::Store::open(&cfg.data_dir)
        .unwrap()
        .find_channel("general")
        .unwrap()
        .unwrap();
    let texts: Vec<String> = omabot_store::Store::open(&cfg.data_dir)
        .unwrap()
        .recent_messages(general.id, 100)
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert!(
        texts.ends_with(&["y esto otro".to_owned(), "trabajando".to_owned()]),
        "{texts:?}"
    );
}

#[tokio::test]
async fn shutdown_grace_deadline_cancels_the_running_turn() {
    let dir = TempDir::new();
    let mut cfg = config(&dir);
    cfg.shutdown_grace = Duration::from_secs(1);
    let daemon = start(cfg.clone());
    let mut cli = Client::connect(&cfg).await;
    let (reply_id, _) = cli.send("haz algo largo").await;
    cli.wait_event(
        |e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == reply_id),
    )
    .await;
    let procs = pids(&dir, 1).await;
    assert!(procs.iter().all(|p| alive(*p)));
    let started = std::time::Instant::now();
    daemon.stop().await;
    let took = started.elapsed();
    // Espera el plazo entero y luego cancela, sin dejar procesos.
    assert!(took >= Duration::from_secs(1), "{took:?}");
    assert!(took < Duration::from_secs(9), "{took:?}");
    for p in &procs {
        assert!(
            !alive(*p),
            "el proceso {p} sigue vivo tras el plazo de gracia"
        );
    }
    let saved = saved_message(&cfg, reply_id).expect("parcial guardado");
    assert!(saved.text.starts_with("trabajando") && saved.text.contains("cancelado"));
}
