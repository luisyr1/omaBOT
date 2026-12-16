//! Parte diario de extremo a extremo (#356): por el protocolo, con el motor falso.

mod support;

use std::time::Duration;

use omabot_proto::{Author, BriefConfig, Event, Reply, Request};
use support::{Client, FakeForges, TempDir, TestDaemon};

#[tokio::test]
async fn the_brief_is_a_system_card_in_the_coordinator_channel_without_turns() {
    let dir = TempDir::new("parte");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));

    // De fábrica: encendido a las 08:30, sin comentario. Se apaga para que el planificador no
    // lo publique por su cuenta durante la prueba (a mano sale igual).
    let Reply::Brief { brief, config, .. } = c.request(Request::GetBrief).await else {
        panic!("get_brief")
    };
    assert!(brief.is_none());
    assert_eq!(config, BriefConfig::default());
    let off = BriefConfig {
        enabled: false,
        at: "7:5".into(),
        tz: Some("UTC".into()),
        comment: false,
    };
    let Reply::Brief { config, .. } = c.request(Request::SetBriefConfig { config: off }).await
    else {
        panic!("set_brief_config")
    };
    assert_eq!(config.at, "07:05");
    assert!(!config.enabled);
    let bad = BriefConfig {
        at: "mañana".into(),
        ..BriefConfig::default()
    };
    assert!(matches!(
        c.request(Request::SetBriefConfig { config: bad }).await,
        Reply::Error { .. }
    ));

    // `omabot parte --ahora`: un mensaje de sistema en el canal del principal.
    let Reply::Brief {
        brief: Some(brief),
        text: Some(text),
        ..
    } = c.request(Request::RunBrief).await
    else {
        panic!("run_brief")
    };
    assert!(text.starts_with("**Parte del día"), "{text}");
    let created = c
        .wait_event(
            |e| matches!(e, Event::MessageCreated { message } if message.id == brief.message_id),
        )
        .await;
    let Event::MessageCreated { message } = created else {
        unreachable!()
    };
    assert_eq!(message.author, Author::System);
    let Reply::Bots { bots } = c.request(Request::ListBots).await else {
        panic!("list_bots")
    };
    let front = bots.iter().find(|b| b.is_front).expect("principal");
    assert_eq!(Some(message.channel_id), front.channel_id);
    assert_eq!(brief.bot_id, front.id);

    // Otra vez: el mismo parte, en su sitio; ningún mensaje nuevo ni turno.
    let Reply::Brief {
        brief: Some(again), ..
    } = c.request(Request::RunBrief).await
    else {
        panic!("run_brief")
    };
    assert_eq!(again.message_id, brief.message_id);
    let more = tokio::time::timeout(
        Duration::from_millis(500),
        c.wait_event(|e| {
            matches!(
                e,
                Event::MessageCreated { .. }
                    | Event::MessageDelta { .. }
                    | Event::MessageDone { .. }
            )
        }),
    )
    .await;
    assert!(more.is_err(), "ni mensajes nuevos ni turnos: {more:?}");

    let Reply::Briefs { briefs } = c.request(Request::ListBriefs { limit: None }).await else {
        panic!("list_briefs")
    };
    assert_eq!(briefs.len(), 1);
    let Reply::Brief { text: Some(t), .. } = c.request(Request::GetBrief).await else {
        panic!("get_brief")
    };
    assert!(t.contains("Parte del día"));
    daemon.stop().await;
}
