//! Bandeja «Te necesita» y no leídos por el socket (#83): dos clientes comparten el contador,
//! la marca de lectura sobrevive a un reinicio y `attention_changed` llega cuando cambia.

mod support;

use omabot_proto::{AttentionKind, ChannelUnread, Event, Reply, Request};
use support::{Client, FakeForges, TempDir, TestDaemon};

async fn attention(c: &mut Client) -> (u32, Vec<omabot_proto::AttentionItem>, Vec<ChannelUnread>) {
    match c.request(Request::Attention).await {
        Reply::Attention {
            count,
            items,
            unread,
            ..
        } => (count, items, unread),
        other => panic!("attention: {other:?}"),
    }
}

async fn subscribed(d: &TestDaemon) -> Client {
    let mut c = Client::connect(&d.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    c
}

/// Espera un `attention_changed` que cumpla `pred` y devuelve `(count, unread)`.
async fn changed(c: &mut Client, pred: impl Fn(u32, u32) -> bool) -> (u32, u32) {
    let e = c
        .wait_event(
            |e| matches!(e, Event::AttentionChanged { count, unread } if pred(*count, *unread)),
        )
        .await;
    let Event::AttentionChanged { count, unread } = e else {
        unreachable!()
    };
    (count, unread)
}

#[tokio::test]
async fn unread_is_shared_persisted_and_questions_reach_the_inbox() {
    let dir = TempDir::new("bandeja");
    let d = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut a = subscribed(&d).await;
    let mut b = subscribed(&d).await;

    // Al empezar no hay nada.
    let (count, items, unread) = attention(&mut b).await;
    assert_eq!(count, 0);
    assert!(items.is_empty());
    assert!(unread.iter().all(|u| u.unread == 0), "{unread:?}");

    // La respuesta de Coordi queda sin leer, y los dos clientes lo ven.
    a.say("hola").await;
    changed(&mut b, |_, unread| unread == 1).await;
    let general = match a
        .request(Request::GetChannel {
            channel: "general".into(),
        })
        .await
    {
        Reply::ChannelInfo { channel, .. } => channel,
        other => panic!("get_channel: {other:?}"),
    };
    let of = |unread: &[ChannelUnread]| {
        unread
            .iter()
            .find(|u| u.channel_id == general.id)
            .cloned()
            .unwrap()
    };
    assert_eq!(of(&attention(&mut a).await.2).unread, 1);
    assert_eq!(of(&attention(&mut b).await.2).unread, 1);

    // Un cliente marca como leído: al otro le llega el aviso y ve el contador a cero.
    let Reply::Unread { unread } = a
        .request(Request::MarkRead {
            channel: "#general".into(),
            message_id: None,
        })
        .await
    else {
        panic!("mark_read")
    };
    assert_eq!(unread.unread, 0);
    let mark = unread.last_read.expect("marca");
    changed(&mut b, |_, unread| unread == 0).await;
    assert_eq!(of(&attention(&mut b).await.2), unread);
    // Volver a marcar no cambia nada ni retrocede.
    let Reply::Unread { unread: again } = b
        .request(Request::MarkRead {
            channel: general.id.to_string(),
            message_id: None,
        })
        .await
    else {
        panic!("mark_read")
    };
    assert_eq!(again.last_read, Some(mark));
    // Un canal que no existe.
    assert!(matches!(
        b.request(Request::MarkRead {
            channel: "no-existe".into(),
            message_id: None
        })
        .await,
        Reply::Error { .. }
    ));

    // La marca sobrevive a un reinicio del daemon.
    drop((a, b));
    d.stop().await;
    let d = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut a = subscribed(&d).await;
    let mut b = subscribed(&d).await;
    let after = of(&attention(&mut a).await.2);
    assert_eq!((after.unread, after.last_read), (0, Some(mark)));

    // Una pregunta pendiente entra en la bandeja de los dos y sale al responderla.
    a.say(r#"/tool ask_human {"question":"¿Qué nombre le pongo?","options":["Pixel","Bit"],"timeout_s":0}"#)
        .await;
    changed(&mut b, |count, _| count == 1).await;
    let (count, items, _) = attention(&mut b).await;
    assert_eq!(count, 1);
    let item = &items[0];
    assert_eq!(item.kind, AttentionKind::Question);
    assert_eq!(item.source, "ask_human");
    assert_eq!(item.title, "¿Qué nombre le pongo?");
    assert_eq!(item.options, ["Pixel", "Bit"]);
    assert_eq!(item.channel_id, Some(general.id));
    let qid = item.ref_id.clone().unwrap().parse().unwrap();
    let r = a
        .request(Request::AnswerQuestion {
            id: qid,
            answer: "Pixel".into(),
            grant: None,
        })
        .await;
    assert!(matches!(r, Reply::Question { .. }), "{r:?}");
    changed(&mut b, |count, _| count == 0).await;
    assert_eq!(attention(&mut a).await.0, 0);
    drop((a, b));
    d.stop().await;
}
