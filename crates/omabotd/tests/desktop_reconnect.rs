//! Reinicio de un omabotd real con el mismo puente que usa la app. Sin Tauri ni pantalla.

// El transporte no depende de la webview. Aquí Cargo también construye el binario omabotd.
#[path = "../../../apps/desktop/src-tauri/src/bridge.rs"]
mod bridge;

use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use bridge::{Bridge, ConnState, ConnectionInfo};
use omabot_proto::{
    BotState, ClientMessage, Event, Message, Reply, Request, SendMode, ServerMessage, to_line,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;

fn daemon(dir: &Path, replay_limit: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_omabotd"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("XDG_STATE_HOME", dir)
        .env("OMABOT_DATA_DIR", dir.join("data"))
        .env("OMABOT_SOCKET", dir.join("daemon.sock"))
        .env("OMABOT_ENGINE", "fake")
        .env("OMABOT_SECRETS", "memory")
        .env("OMABOT_REPLAY_LIMIT", replay_limit)
        .env("OMABOT_WELCOME", "off")
        .env("OMABOT_PR_SYNC_SECS", "0")
        .env("RUST_LOG", "warn")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("arrancar omabotd temporal")
}

struct Client {
    bridge: Arc<Bridge>,
    states: UnboundedReceiver<ConnectionInfo>,
    events: UnboundedReceiver<Event>,
    runner: JoinHandle<()>,
}

impl Client {
    fn start(socket: &Path) -> Self {
        let bridge = Bridge::new(socket.to_owned());
        let (state_tx, states) = mpsc::unbounded_channel();
        let (event_tx, events) = mpsc::unbounded_channel();
        let runner = tokio::spawn(bridge.clone().run(
            move |state| {
                let _ = state_tx.send(state);
            },
            move |event| {
                let _ = event_tx.send(event);
            },
        ));
        Self {
            bridge,
            states,
            events,
            runner,
        }
    }

    async fn state(&mut self, state: ConnState) -> ConnectionInfo {
        matching(&mut self.states, |info| info.state == state).await
    }

    async fn send(&self, text: &str) {
        self.bridge
            .request(Request::SendMessage {
                channel: "general".into(),
                text: text.into(),
                attachments: vec![],
                mode: SendMode::Queue,
                in_reply_to: None,
                client_id: None,
                effort: None,
            })
            .await
            .expect("enviar mensaje");
    }

    async fn history(&self) -> Vec<Message> {
        let Reply::Messages { messages, .. } = self
            .bridge
            .request(Request::ListMessages {
                channel: "general".into(),
                limit: None,
            })
            .await
            .expect("leer historial")
        else {
            panic!("respuesta inesperada al leer historial");
        };
        messages
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.runner.abort();
    }
}

async fn matching<T>(rx: &mut UnboundedReceiver<T>, predicate: impl Fn(&T) -> bool) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let item = rx.recv().await.expect("se cerró el puente");
            if predicate(&item) {
                return item;
            }
        }
    })
    .await
    .expect("no llegó el estado o evento esperado")
}

#[tokio::test]
async fn bridge_skips_unknown_events_and_keeps_the_replay_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("prueba.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let peer = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        for reply in [
            Reply::Hello {
                protocol_version: 1,
                daemon_version: "prueba".into(),
                min_supported: None,
                capabilities: vec![],
            },
            Reply::Subscribed {
                last_seq: None,
                resync_required: false,
            },
        ] {
            let request: ClientMessage =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            writer
                .write_all(
                    to_line(&ServerMessage::Reply {
                        id: request.id,
                        reply,
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
        writer.write_all(concat!(
            "{\"kind\":\"event\",\"event\":{\"type\":\"evento_futuro\",\"dato\":true},\"seq\":9}\n",
            "{\"kind\":\"event\",\"event\":{\"type\":\"attention_changed\",\"count\":8,\"unread\":0},\"seq\":8}\n",
            "{\"kind\":\"event\",\"event\":{\"type\":\"attention_changed\",\"count\":10,\"unread\":0},\"seq\":10}\n",
        ).as_bytes()).await.unwrap();
        lines.next_line().await.unwrap();
    });
    let mut client = Client::start(&socket);
    assert!(
        client
            .state(ConnState::Connected)
            .await
            .capabilities
            .is_empty()
    );
    let event = tokio::time::timeout(Duration::from_secs(5), client.events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(event, Event::AttentionChanged { count: 10, .. }),
        "{event:?}"
    );
    drop(client);
    peer.abort();
}

async fn assert_restart(replay: bool) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    // Se puede cortar el acceso del cliente principal sin interferir con el segundo cliente.
    let link = dir.path().join("desktop.sock");
    symlink(&socket, &link).unwrap();
    let mut process = daemon(dir.path(), "5000");
    let mut app = Client::start(&link);
    app.state(ConnState::Connected).await;
    assert_eq!(app.bridge.info().state, ConnState::Connected);
    assert!(
        app.bridge
            .info()
            .capabilities
            .iter()
            .any(|c| c == "orient_turn")
    );

    app.send("/espera-sordo 60").await;
    let Event::MessageCreated { message } = matching(
        &mut app.events,
        |e| matches!(e, Event::MessageCreated { message } if message.text == "/espera-sordo 60"),
    )
    .await
    else {
        unreachable!()
    };
    let original = message.id;
    let Event::MessageDelta {
        message_id: interrupted,
        ..
    } = matching(&mut app.events, |e| matches!(e, Event::MessageDelta { .. })).await
    else {
        unreachable!()
    };
    std::fs::remove_file(&link).unwrap();
    process.kill().await.unwrap();

    let down = app.state(ConnState::Disconnected).await;
    assert!(down.capabilities.is_empty());
    assert_eq!(down.retry_in_ms, Some(250));
    assert!(app.bridge.request(Request::Status).await.is_err());
    app.state(ConnState::Connecting).await;
    assert_eq!(
        app.state(ConnState::Disconnected).await.retry_in_ms,
        Some(500)
    );

    // Otro cliente envía y termina una conversación durante el hueco. En la variante de
    // resincronización, el límite de replay de cero fuerza la recarga sin reenvío.
    let mut process = daemon(dir.path(), if replay { "5000" } else { "0" });
    let mut other = Client::start(&socket);
    other.state(ConnState::Connected).await;
    other.send("Durante el corte").await;
    let Event::MessageDone {
        message_id: missed,
        bot_id,
        ..
    } = matching(&mut other.events, |e| {
        matches!(e, Event::MessageDone { .. })
    })
    .await
    else {
        unreachable!()
    };
    matching(&mut other.events, |e| {
        matches!(e, Event::BotStateChanged { bot_id: id, state: BotState::Idle } if *id == bot_id)
    })
    .await;
    symlink(&socket, &link).unwrap();
    app.state(ConnState::Connected).await;
    let history = app.history().await;
    assert_eq!(history.iter().filter(|m| m.id == original).count(), 1);
    assert_eq!(history.iter().filter(|m| m.id == missed).count(), 1);
    assert!(!history.iter().any(|m| m.id == interrupted));

    let Reply::BotStates { states } = app.bridge.request(Request::BotStates).await.unwrap() else {
        panic!("respuesta inesperada al leer estados");
    };
    assert!(states.iter().all(|s| s.state == BotState::Idle));

    // Una vuelta más por el flujo en vivo acota el replay sin esperas arbitrarias.
    app.send("Después de reconectar").await;
    let mut recovered = 0;
    loop {
        let event = matching(&mut app.events, |_| true).await;
        match event {
            Event::MessageCreated { message } => assert_ne!(message.id, original),
            Event::MessageDone {
                message_id, text, ..
            } if message_id == missed => {
                assert!(text.contains("Durante el corte"));
                recovered += 1;
            }
            Event::MessageDone { text, .. } if text.contains("Después de reconectar") => break,
            Event::MessageDone { message_id, .. } => assert_ne!(message_id, interrupted),
            _ => {}
        }
    }
    assert_eq!(recovered, usize::from(replay));
    process.kill().await.unwrap();
}

#[tokio::test]
async fn kill_and_restart_replays_missed_messages_once() {
    assert_restart(true).await;
}

#[tokio::test]
async fn kill_and_restart_recovers_history_when_resync_is_required() {
    assert_restart(false).await;
}
