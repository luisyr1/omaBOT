//! Escenarios de socket que ejecuta server::update_drain con pares anónimos
//! y un proceso ficticio. No necesitan un servicio ni una identidad reales.
use std::time::Duration;

use omabot_proto::update::{UpdateAction::*, UpdateReply, UpdateRequest, require_update_support};
use omabot_proto::{
    Bot, Delivery, ErrorCode, Event, PROTOCOL_VERSION, Reply, Request, ServerMessage, to_line,
};
use serde_json::{Value, json};
use tokio::io::DuplexStream as Stream;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::io::{ReadHalf, WriteHalf};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(10);

struct Client {
    reader: BufReader<ReadHalf<Stream>>,
    writer: WriteHalf<Stream>,
    id: u64,
    op: Uuid,
    events: Vec<Event>,
}

impl Client {
    async fn connect(socket: Stream, client: &str) -> Self {
        let (reader, writer) = tokio::io::split(socket);
        let mut u = Self {
            reader: BufReader::new(reader),
            writer,
            events: vec![],
            id: 0,
            op: Uuid::now_v7(),
        };
        let hello = u
            .exchange(json!(Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: client.into(),
                client_version: None,
            }))
            .await;
        let hello: Reply = serde_json::from_value(hello).unwrap();
        assert!(matches!(hello, Reply::Hello { .. }));
        assert_eq!(
            require_update_support(&hello).is_ok(),
            client != "omabotd-mcp"
        );
        u
    }

    async fn exchange(&mut self, req: Value) -> Value {
        self.id += 1;
        let line = to_line(&json!({"id":self.id, "req":req}));
        self.writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            let msg = self.read().await;
            if msg["kind"] == "reply" {
                assert_eq!(msg["id"], self.id);
                return msg["reply"].clone();
            }
            self.event(msg);
        }
    }

    async fn read(&mut self) -> Value {
        let mut answer = String::new();
        tokio::time::timeout(TIMEOUT, self.reader.read_line(&mut answer))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    fn event(&mut self, msg: Value) {
        let ServerMessage::Event { event, .. } = serde_json::from_value(msg).unwrap() else {
            panic!("evento")
        };
        assert!(!matches!(event, Event::TurnCancelled { .. }));
        self.events.push(event);
    }

    async fn request(&mut self, req: Request) -> Reply {
        serde_json::from_value(self.exchange(json!(req)).await).unwrap()
    }

    async fn wait_event(&mut self, pred: impl Fn(&Event) -> bool) -> Event {
        loop {
            if let Some(i) = self.events.iter().position(&pred) {
                return self.events.remove(i);
            }
            let msg = self.read().await;
            self.event(msg);
        }
    }

    async fn wait_done(&mut self, id: Uuid) -> String {
        let event = self
            .wait_event(|e| matches!(e, Event::MessageDone { message_id, .. } if *message_id == id))
            .await;
        let Event::MessageDone { text, .. } = event else {
            unreachable!()
        };
        text
    }

    async fn update(&mut self, action: omabot_proto::update::UpdateAction) -> Value {
        let req = UpdateRequest {
            action,
            operation_id: self.op,
        };
        let reply = self.exchange(json!(req)).await;
        if reply["type"] == "error" {
            return reply["code"].clone();
        }
        let status: UpdateReply = serde_json::from_value(reply).unwrap();
        json!(status.state_for(self.op).unwrap())
    }
}

async fn client(socket: Stream) -> Client {
    let mut c = Client::connect(socket, "cliente").await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    c
}

async fn send(c: &mut Client, bot: &Bot, text: &str, expected: Delivery) -> Uuid {
    let reply = c
        .request(Request::SendMessage {
            channel: bot.channel_id.unwrap().to_string(),
            text: text.into(),
            mode: Default::default(),
            in_reply_to: None,
            client_id: None,
            attachments: vec![],
            effort: None,
        })
        .await;
    let Reply::MessageAccepted {
        reply_id, delivery, ..
    } = reply
    else {
        panic!("{reply:?}");
    };
    assert_eq!(delivery, expected);
    reply_id
}

async fn assert_history(c: &mut Client, bot: &Bot, active: Uuid, queued: Uuid) {
    tokio::time::timeout(TIMEOUT, async {
        loop {
            let Reply::Messages { messages, .. } = c
                .request(Request::ListMessages {
                    channel: bot.channel_id.unwrap().to_string(),
                    limit: None,
                })
                .await
            else {
                panic!("historial")
            };
            if messages.iter().any(|m| m.id == queued) {
                assert_eq!(messages.len(), 4, "{messages:?}");
                assert!(messages.iter().any(|m| m.id == active));
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

pub async fn drain(socket: Stream, a: &Bot, b: &Bot) -> [(Uuid, Uuid); 2] {
    let mut c = client(socket).await;
    let first = send(&mut c, a, "/espera-sordo 2", Delivery::Started).await;
    let second = send(&mut c, b, "/espera-sordo 2", Delivery::Started).await;
    for id in [first, second] {
        c.wait_event(|e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == id))
            .await;
    }
    let pending = send(&mut c, a, "pendiente", Delivery::Queued).await;
    assert_eq!(c.update(PrepareUpdate).await, "waiting");
    let incoming = send(&mut c, b, "entrante", Delivery::Queued).await;
    assert_eq!(c.update(QueryUpdate).await, "waiting");
    for id in [first, second] {
        assert!(c.wait_done(id).await.contains("Hecho"));
    }
    tokio::time::timeout(TIMEOUT, async {
        while c.update(QueryUpdate).await == "waiting" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(c.update(QueryUpdate).await, "ready");
    let Reply::Queue { items } = c.request(Request::ListQueue { bot_id: None }).await else {
        panic!("cola")
    };
    assert_eq!(items.len(), 2);
    for id in [pending, incoming] {
        assert!(items.iter().any(|i| i.id == id));
    }
    [(first, pending), (second, incoming)]
}

pub async fn resumed(socket: Stream, bots: [&Bot; 2], ids: [(Uuid, Uuid); 2]) {
    let mut c = client(socket).await;
    for (bot, (active, queued)) in bots.into_iter().zip(ids) {
        assert_history(&mut c, bot, active, queued).await;
    }
}

pub async fn cancel(connect: impl Fn() -> Stream, bot: &Bot) {
    let mut c = client(connect()).await;
    let mut other = Client::connect(connect(), "otro").await;
    let mut mcp = Client::connect(connect(), "omabotd-mcp").await;
    assert_eq!(mcp.update(PrepareUpdate).await, "forbidden");
    assert_eq!(c.update(PrepareUpdate).await, "ready");
    for action in [PrepareUpdate, QueryUpdate, CancelUpdate] {
        assert_eq!(other.update(action).await, "conflict");
    }
    assert!(matches!(
        c.request(Request::RunRound { bot_id: bot.id }).await,
        Reply::Error {
            code: ErrorCode::Conflict,
            ..
        }
    ));
    let id = send(&mut c, bot, "aplazado", Delivery::Queued).await;
    assert_eq!(c.update(QueryUpdate).await, "ready");
    assert_eq!(c.update(CancelUpdate).await, "cancelled");
    assert!(c.wait_done(id).await.contains("aplazado"));
    assert_eq!(c.update(QueryUpdate).await, "conflict");
}

pub async fn expires(socket: Stream, bot: &Bot) {
    let mut c = client(socket).await;
    assert_eq!(c.update(PrepareUpdate).await, "ready");
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(40)).await;
    assert_eq!(c.update(PrepareUpdate).await, "ready");
    tokio::time::advance(Duration::from_secs(40)).await;
    assert_eq!(c.update(QueryUpdate).await, "ready");
    tokio::time::advance(Duration::from_secs(21)).await;
    tokio::time::resume();
    assert_eq!(c.update(QueryUpdate).await, "conflict");
    let id = send(&mut c, bot, "nuevo", Delivery::Started).await;
    assert!(c.wait_done(id).await.contains("nuevo"));
}

pub async fn lost(connect: impl Fn() -> Stream, bot: &Bot) {
    let mut c = client(connect()).await;
    let mut u = Client::connect(connect(), "actualizador").await;
    assert_eq!(u.update(PrepareUpdate).await, "ready");
    let id = send(&mut c, bot, "recuperado", Delivery::Queued).await;
    drop(u);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::time::resume();
    assert!(c.wait_done(id).await.contains("recuperado"));
}
