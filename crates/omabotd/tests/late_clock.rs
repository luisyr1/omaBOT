//! Arranque con el reloj atrasado (#1650). En su propio fichero: el último id guardado es del
//! proceso entero, y aquí va por delante de la hora.

mod support;

use omabot_proto::{Author, Message, Reply, Request, now_ms};
use omabot_store::Store;
use support::{Client, FakeForges, TempDir, TestDaemon};
use uuid::Uuid;

#[tokio::test]
async fn new_messages_stay_last_and_unread_when_the_clock_is_late() {
    let dir = TempDir::new("reloj");
    let d = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let data = d.cfg.data_dir.clone();
    d.stop().await;

    // Lo último se escribió, y se leyó, con una hora que ahora está dos horas por delante.
    let ahead = now_ms() + 2 * 60 * 60 * 1000;
    let old = Message {
        id: uuid::Builder::from_unix_timestamp_millis(ahead as u64, &[9; 10]).into_uuid(),
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        channel_id: Uuid::nil(),
        author: Author::System,
        text: "Lo último que leíste".into(),
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms: ahead,
        attachments: Vec::new(),
    };
    let store = Store::open(&data).unwrap();
    let general = store.find_channel("general").unwrap().unwrap().id;
    let old = Message {
        channel_id: general,
        ..old
    };
    store.insert_message(&old).unwrap();
    store.mark_read(general, None, ahead).unwrap();
    drop(store);

    let d = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&d.cfg).await;
    c.request(Request::Subscribe { after_seq: None }).await;
    for text in ["uno", "dos"] {
        c.say(text).await;
    }
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel: "general".into(),
            limit: None,
        })
        .await
    else {
        panic!("list_messages")
    };
    let at = messages.iter().position(|m| m.id == old.id).unwrap();
    let after: Vec<_> = messages[at + 1..]
        .iter()
        .map(|m| matches!(m.author, Author::Human))
        .collect();
    assert_eq!(after, [true, false, true, false], "{messages:#?}");
    assert_eq!(messages[at + 1].text, "uno");
    assert_eq!(messages[at + 3].text, "dos");
    let Reply::Attention { unread, .. } = c.request(Request::Attention).await else {
        panic!("attention")
    };
    let general = unread.iter().find(|u| u.channel_id == general).unwrap();
    assert_eq!(general.unread, 2);
    drop(c);
    d.stop().await;
}
