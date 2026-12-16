//! Parar en cascada y desde el propio chat (#358), de extremo a extremo: por el protocolo, con
//! el motor falso y las herramientas reales (motor → `omabotd mcp` → socket). El Coordinador
//! encarga con `bot_send` un turno largo a Pixel; parar al Coordinador para también a Pixel.

mod support;

use omabot_proto::{BotState, Event, Reply, Request, ToolToken};
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon, make_coordinator, uuid_after};

async fn connect(daemon: &TestDaemon) -> Client {
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    c
}

async fn stop_with(c: &mut Client, text: &str) -> omabot_proto::StopSummary {
    match c
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: "#general".into(),
            text: text.into(),
            attachments: Vec::new(),
            mode: Default::default(),
            effort: None,
        })
        .await
    {
        Reply::Stopped { stop } => stop,
        other => panic!("esperaba Stopped: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_the_coordinator_stops_the_turn_it_delegated() {
    let dir = TempDir::new("parar");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = connect(&daemon).await;
    let coordi = make_coordinator(&mut c, &[]).await;
    let pixel = c.create_bot("Pixel", &[]).await;

    // El Coordinador encarga a Pixel un turno largo y termina el suyo (sin esperarlo).
    let args = json!({"bot": "Pixel", "prompt": "/espera-sordo 60"});
    let parent = c.send(&format!("/tool bot_send {args}")).await;
    let text = c.wait_done(parent).await;
    assert!(text.contains("bot_send → Enviado"), "{text}");
    let delegated = uuid_after(&text, "Turno: ");
    c.wait_event(|e| {
        matches!(e, Event::BotStateChanged { bot_id, state: BotState::Thinking | BotState::Working }
            if *bot_id == pixel.id)
    })
    .await;

    // MessageDone publica el texto antes de sellar el estado final del turno. Espera
    // ese estado con la herramienta, sin arrancar otro turno ni dormir a ciegas.
    let session = daemon.tools.open(&coordi).unwrap();
    let awaited = c
        .request(Request::ToolCall {
            token: ToolToken::new(&session.server().env[0].1),
            bot_id: coordi.id,
            name: "bot_await_turn".into(),
            args: json!({"turn_id": parent}),
        })
        .await;
    assert!(
        matches!(&awaited, Reply::ToolResult { is_error: false, text, .. }
        if text.contains("terminado")),
        "{awaited:?}"
    );

    // «/parar» en el chat del Coordinador: no se guarda, para la cadena.
    let stop = stop_with(&mut c, "/parar").await;
    assert_eq!(stop.turn_ids, vec![delegated], "{stop:?}");
    assert_eq!(stop.cascaded, 1, "{stop:?}");
    assert!(
        stop.bots.is_empty(),
        "el Coordinador ya no estaba en un turno"
    );
    c.wait_event(
        |e| matches!(e, Event::TurnCancelled { message_id, .. } if *message_id == delegated),
    )
    .await;
    let notice = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.channel_id == pixel.channel_id.unwrap()
                    && message.text.contains("en cascada"))
        })
        .await;
    let Event::MessageCreated { message } = notice else {
        unreachable!()
    };
    assert!(message.text.contains(&coordi.name), "{}", message.text);
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel: "#general".into(),
            limit: None,
        })
        .await
    else {
        panic!("list_messages")
    };
    assert!(!messages.iter().any(|m| m.text == "/parar"));

    // «/parar todo» sin nada en marcha: nada que parar.
    let stop = stop_with(&mut c, "/parar todo").await;
    assert!(stop.is_empty(), "{stop:?}");
    // Y `stop` por el protocolo.
    let reply = c
        .request(Request::Stop {
            bot_id: Some(pixel.id),
            all: false,
        })
        .await;
    assert!(
        matches!(&reply, Reply::Stopped { stop } if stop.is_empty()),
        "{reply:?}"
    );
    daemon.stop().await;
}
