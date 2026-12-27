//! Pruebas de las pasarelas con un adaptador falso en memoria: ida y vuelta, emparejamiento,
//! rechazos, tarjetas, secretos, órdenes, borradores y parte diario. Sin red.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use omabot_engines::{BoxFuture, Engine, EngineError, EngineEvent, EngineStream, Turn};
use omabot_proto::{Brief, BriefContent, Question, QuestionAudience, SecretAsk, Urgency};
use uuid::Uuid;

use super::*;
use crate::gateway::{GatewayError, GatewayResult, Received, TextFormat, TurnReaction};

#[derive(Debug, Clone, PartialEq)]
enum Op {
    Send {
        chat: String,
        r: String,
        out: Outbound,
    },
    Edit {
        out: Outbound,
    },
    Delete {
        chat: String,
        r: String,
    },
    Answer {
        text: String,
    },
    Reaction {
        chat: String,
        r: String,
        state: TurnReaction,
        remove: bool,
    },
    File {
        chat: String,
        name: String,
        size: usize,
        silent: bool,
    },
}

#[derive(Default)]
struct FakeGw {
    kind: Option<GatewayKind>,
    ops: Mutex<Vec<Op>>,
    send_errors: Mutex<VecDeque<GatewayErrorKind>>,
    edit_errors: Mutex<VecDeque<GatewayErrorKind>>,
    inbox: Mutex<VecDeque<Received>>,
    next: AtomicU64,
    cursor: AtomicU64,
}

impl FakeGw {
    fn ops(&self) -> Vec<Op> {
        lock(&self.ops).clone()
    }

    fn sends_to(&self, chat: &str) -> Vec<Outbound> {
        self.ops()
            .into_iter()
            .filter_map(|o| match o {
                Op::Send { chat: c, out, .. } if c == chat => Some(out),
                _ => None,
            })
            .collect()
    }

    fn push(&self, item: Inbound) {
        let n = self.cursor.fetch_add(1, Ordering::SeqCst);
        lock(&self.inbox).push_back(Received {
            cursor: (n + 1).to_string(),
            item: Some(item),
        });
    }
}

#[async_trait]
impl Gateway for FakeGw {
    fn kind(&self) -> GatewayKind {
        self.kind.unwrap_or(GatewayKind::Telegram)
    }

    fn max_text(&self) -> usize {
        4096
    }

    fn max_upload(&self) -> u64 {
        FAKE_MAX_UPLOAD
    }

    async fn whoami(&self) -> GatewayResult<String> {
        Ok("@omabot_pruebas_bot".into())
    }

    async fn poll(&self, _cursor: Option<&str>) -> GatewayResult<Vec<Received>> {
        let batch: Vec<Received> = lock(&self.inbox).drain(..).collect();
        if batch.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(batch)
    }

    async fn send(&self, chat: &str, out: &Outbound) -> GatewayResult<String> {
        if let Some(kind) = lock(&self.send_errors).pop_front() {
            return Err(GatewayError::new(kind, "fallo simulado"));
        }
        let r = (self.next.fetch_add(1, Ordering::SeqCst) + 100).to_string();
        lock(&self.ops).push(Op::Send {
            chat: chat.into(),
            r: r.clone(),
            out: out.clone(),
        });
        Ok(r)
    }

    async fn edit(&self, _chat: &str, _r: &str, out: &Outbound) -> GatewayResult<()> {
        if let Some(kind) = lock(&self.edit_errors).pop_front() {
            return Err(GatewayError::new(kind, "fallo simulado"));
        }
        lock(&self.ops).push(Op::Edit { out: out.clone() });
        Ok(())
    }

    async fn delete(&self, chat: &str, r: &str) -> GatewayResult<()> {
        lock(&self.ops).push(Op::Delete {
            chat: chat.into(),
            r: r.into(),
        });
        Ok(())
    }

    async fn answer_button(&self, _callback_id: &str, text: &str) -> GatewayResult<()> {
        lock(&self.ops).push(Op::Answer { text: text.into() });
        Ok(())
    }

    async fn react(&self, chat: &str, r: &str, state: TurnReaction) -> GatewayResult<()> {
        lock(&self.ops).push(Op::Reaction {
            chat: chat.into(),
            r: r.into(),
            state,
            remove: false,
        });
        Ok(())
    }

    async fn unreact(&self, chat: &str, r: &str, state: TurnReaction) -> GatewayResult<()> {
        lock(&self.ops).push(Op::Reaction {
            chat: chat.into(),
            r: r.into(),
            state,
            remove: true,
        });
        Ok(())
    }

    async fn send_file(
        &self,
        chat: &str,
        name: &str,
        bytes: Vec<u8>,
        _caption: &str,
        silent: bool,
    ) -> GatewayResult<String> {
        lock(&self.ops).push(Op::File {
            chat: chat.into(),
            name: name.into(),
            size: bytes.len(),
            silent,
        });
        Ok("1".into())
    }

    async fn fetch_file(&self, f: &RemoteFile, _max: u64) -> GatewayResult<Vec<u8>> {
        if f.id == "roto" {
            return Err(GatewayError::new(GatewayErrorKind::Rejected, "no está"));
        }
        Ok(b"contenido del fichero".to_vec())
    }
}

/// La fábrica de los tests: siempre el mismo adaptador falso.
struct FakeFactory(Arc<FakeGw>);

impl GatewayFactory for FakeFactory {
    fn build(&self, _kind: GatewayKind, token: SecretString) -> Result<Arc<dyn Gateway>, String> {
        if token.expose() == "rechazado" {
            return Err("eso no parece un token".into());
        }
        Ok(self.0.clone())
    }
}

const TG: GatewayKind = GatewayKind::Telegram;
/// Límite de subida del adaptador falso (el de Telegram son 50 MB).
const FAKE_MAX_UPLOAD: u64 = 1024 * 1024;
const ME: &str = "4242";

fn dm(id: &str) -> ChatRef {
    ChatRef {
        id: id.into(),
        kind: GatewayChatKind::Direct,
        title: "Persona de prueba".into(),
        thread: None,
        mentioned: false,
    }
}

fn person(id: &str) -> SenderRef {
    SenderRef {
        id: id.into(),
        name: "Persona de prueba".into(),
        is_bot: false,
    }
}

fn text_from(chat: &str, sender: &str, text: &str) -> Inbound {
    Inbound::Message {
        chat: dm(chat),
        sender: person(sender),
        message_ref: "1".into(),
        text: text.into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    }
}

fn text(text: &str) -> Inbound {
    text_from(ME, ME, text)
}

fn reply(to: &str, text: &str) -> Inbound {
    Inbound::Message {
        chat: dm(ME),
        sender: person(ME),
        message_ref: "55".into(),
        text: text.into(),
        reply_to: Some(to.into()),
        quote: None,
        files: Vec::new(),
    }
}

fn button(data: &str, message_ref: &str) -> Inbound {
    button_from(ME, ME, data, message_ref)
}

fn button_from(chat: &str, sender: &str, data: &str, message_ref: &str) -> Inbound {
    Inbound::Button {
        chat: dm(chat),
        sender: person(sender),
        callback_id: SecretString::new("cb"),
        data: data.into(),
        message_ref: Some(message_ref.into()),
    }
}

fn last_send(gw: &FakeGw) -> (String, Outbound) {
    gw.ops()
        .into_iter()
        .rev()
        .find_map(|op| match op {
            Op::Send { r, out, .. } => Some((r, out)),
            _ => None,
        })
        .unwrap()
}

fn token() -> SecretString {
    SecretString::new(concat!("123456", ":", "AAFakeTokenForTests_", "0123456789"))
}

#[tokio::test]
async fn common_gateway_contract_preserves_opaque_room_and_event_ids() {
    let gateway = FakeGw::default();
    let message = Inbound::Message {
        chat: ChatRef {
            id: "!sala:ejemplo.test".into(),
            kind: GatewayChatKind::Group,
            title: "Sala ficticia".into(),
            thread: Some("$hilo:ejemplo.test".into()),
            mentioned: false,
        },
        sender: SenderRef {
            id: "@persona:ejemplo.test".into(),
            name: "Persona de prueba".into(),
            is_bot: false,
        },
        message_ref: "$evento:ejemplo.test".into(),
        text: "mensaje ficticio".into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    };

    gateway.push(message.clone());
    let received = gateway.poll(Some("cursor-previo")).await.unwrap();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].cursor, "1");
    assert_eq!(received[0].item, Some(message));

    let outbound = Outbound::plain("respuesta ficticia");
    let sent = gateway
        .send_reply("!sala:ejemplo.test", "$evento:ejemplo.test", &outbound)
        .await
        .unwrap();
    assert_eq!(sent, "100");
    assert_eq!(gateway.sends_to("!sala:ejemplo.test"), vec![outbound]);
}

/// Hub con la pasarela configurada (token en el llavero de memoria) y encendida, sin tareas.
async fn setup() -> (Arc<Hub>, Arc<FakeGw>) {
    setup_kind(TG).await
}

async fn setup_kind(kind: GatewayKind) -> (Arc<Hub>, Arc<FakeGw>) {
    let hub = Hub::for_tests();
    let gw = Arc::new(FakeGw {
        kind: Some(kind),
        ..Default::default()
    });
    hub.set_gateway_factory(Arc::new(FakeFactory(gw.clone())));
    hub.configure_gateway(kind, Some(token()), Some(true), None, None)
        .await
        .expect("configurar");
    // Los tests llaman a los manejadores a mano: sin las tareas de fondo.
    hub.stop_gateways();
    (hub, gw)
}

async fn drain_outbox(hub: &Hub, gw: &dyn Gateway) {
    while hub.deliver_next(gw, now_ms()).await.unwrap() {}
}

async fn inbound(hub: &Arc<Hub>, gw: &dyn Gateway, item: Inbound) {
    hub.gateway_inbound(gw, item).await;
    drain_outbox(hub, gw).await;
}

async fn event(hub: &Hub, gw: &dyn Gateway, item: &Event) {
    hub.gateway_event(gw, item).await;
    drain_outbox(hub, gw).await;
}

fn pair_me(hub: &Hub) {
    pair_kind(hub, TG);
}

fn pair_kind(hub: &Hub, kind: GatewayKind) {
    hub.db(|s| {
        s.pair_gateway_chat(
            kind,
            &GatewayChat {
                chat_id: ME.into(),
                user_id: ME.into(),
                name: "Persona de prueba".into(),
                kind: GatewayChatKind::Direct,
                paired_at_ms: 1,
                bot_id: None,
                brief: false,
                last_seen_ms: None,
            },
        )
    })
    .unwrap();
}

async fn wait_for<T>(what: &str, f: impl Fn() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "esperando {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn messages(hub: &Hub, channel: omabot_proto::ChannelId) -> Vec<omabot_proto::Message> {
    hub.db(|s| s.recent_messages(channel, 100)).unwrap()
}

fn question(hub: &Hub, options: &[&str], secret: bool) -> Question {
    question_with(hub, options, secret, None)
}

fn question_with(
    hub: &Hub,
    options: &[&str],
    secret: bool,
    form: Option<omabot_proto::QuestionForm>,
) -> Question {
    let q = question_template(hub, options, secret, form);
    hub.db(|s| s.insert_question(&q)).unwrap();
    q
}

fn question_template(
    hub: &Hub,
    options: &[&str],
    secret: bool,
    form: Option<omabot_proto::QuestionForm>,
) -> Question {
    let front = hub.test_front();
    let mut q = Question {
        id: Uuid::now_v7(),
        bot_id: front.id,
        channel_id: front.channel_id,
        question: "¿Despliego la versión nueva?".into(),
        options: options.iter().map(|o| o.to_string()).collect(),
        urgency: Urgency::Normal,
        state: QuestionState::Pending,
        answer: None,
        created_at_ms: now_ms(),
        answered_at_ms: None,
        expires_at_ms: Some(now_ms() + 3_600_000),
        on_expiry: Some("No".into()),
        approval: None,
        grantable: false,
        granted_by: None,
        audience: QuestionAudience::Human,
        origin: None,
        explain: None,
        secret: secret.then(|| SecretAsk {
            name: "NOTION_TOKEN".into(),
            purpose: "leer tus notas".into(),
            scope: String::new(),
        }),
        form: None,
    };
    if let Some(form) = form {
        q.question = format!("{}\n\n{}", q.question, form.fallback_text());
        q.form = Some(form);
    }
    q
}

#[tokio::test]
async fn unknown_senders_get_nothing_and_are_audited() {
    let (hub, gw) = setup().await;
    inbound(
        &hub,
        gw.as_ref(),
        text_from("77", "77", "hola, soy un extraño"),
    )
    .await;
    let group = Inbound::Message {
        chat: ChatRef {
            id: "-100".into(),
            kind: GatewayChatKind::Group,
            title: "Grupo".into(),
            thread: None,
            mentioned: false,
        },
        sender: person("78"),
        message_ref: "1".into(),
        text: "hola".into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    };
    inbound(&hub, gw.as_ref(), group).await;
    let bot = Inbound::Message {
        chat: dm("79"),
        sender: SenderRef {
            is_bot: true,
            ..person("79")
        },
        message_ref: "1".into(),
        text: "hola".into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    };
    inbound(&hub, gw.as_ref(), bot).await;
    inbound(&hub, gw.as_ref(), text_from("77", "77", "otra vez")).await;
    // Un botón de un chat sin emparejar tampoco hace nada.
    inbound(
        &hub,
        gw.as_ref(),
        Inbound::Button {
            chat: dm("77"),
            sender: person("77"),
            callback_id: SecretString::new("cb"),
            data: format!("q:{}:0", Uuid::now_v7()),
            message_ref: None,
        },
    )
    .await;
    assert!(
        gw.ops().is_empty(),
        "un desconocido no recibe nada: {:?}",
        gw.ops()
    );
    let status = hub.gateway_status(TG);
    let by = |id: &str| status.rejected.iter().find(|r| r.sender_id == id).unwrap();
    assert_eq!(
        (by("77").count, by("77").reason.as_str()),
        (3, "chat sin emparejar")
    );
    assert!(by("78").reason.contains("grupo"));
    assert_eq!(by("79").reason, "es otro bot");
    // Nada de lo que escribieron llega a ningún canal.
    let general = hub.test_front().channel_id.unwrap();
    assert!(
        messages(&hub, general)
            .iter()
            .all(|m| !m.text.contains("extraño"))
    );

    // En un chat emparejado, otra persona (un grupo sin «solo privados») tampoco dirige.
    hub.configure_gateway(TG, None, None, Some(false), None)
        .await
        .unwrap();
    hub.stop_gateways();
    hub.db(|s| {
        s.pair_gateway_chat(
            TG,
            &GatewayChat {
                chat_id: "-100".into(),
                user_id: ME.into(),
                name: "Grupo".into(),
                kind: GatewayChatKind::Group,
                paired_at_ms: 1,
                bot_id: None,
                brief: false,
                last_seen_ms: None,
            },
        )
    })
    .unwrap();
    let other = Inbound::Message {
        chat: ChatRef {
            id: "-100".into(),
            kind: GatewayChatKind::Group,
            title: "Grupo".into(),
            thread: None,
            mentioned: false,
        },
        sender: person("78"),
        message_ref: "2".into(),
        text: "haz un deploy".into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    };
    inbound(&hub, gw.as_ref(), other).await;
    assert!(gw.ops().is_empty());
    assert!(
        messages(&hub, general)
            .iter()
            .all(|m| !m.text.contains("deploy"))
    );
    let status = hub.gateway_status(TG);
    assert!(
        status
            .rejected
            .iter()
            .any(|r| r.reason.contains("otra persona"))
    );
}

#[tokio::test]
async fn pairing_needs_the_code_and_then_messages_go_both_ways() {
    let (hub, gw) = setup().await;
    let Reply::GatewayPairing { code, .. } = hub.pair_gateway(TG).unwrap() else {
        panic!("código");
    };
    assert!(hub.gateway_status(TG).pairing_expires_at_ms.is_some());
    // Un código equivocado: silencio.
    inbound(&hub, gw.as_ref(), text("/start ZZZZ-ZZZZ")).await;
    assert!(gw.ops().is_empty());
    // El bueno, con guion y en minúsculas.
    let shown = omabot_proto::display_pairing_code(&code).to_lowercase();
    inbound(&hub, gw.as_ref(), text(&format!("/start {shown}"))).await;
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].text.contains("Emparejado") && sent[0].text.contains("Coordi"));
    let status = hub.gateway_status(TG);
    assert_eq!(status.chats.len(), 1);
    assert!(status.pairing_expires_at_ms.is_none(), "el código se gasta");
    assert!(
        status.rejected.is_empty(),
        "quien se empareja deja de contar como rechazo"
    );
    // El mismo código otra vez, desde otro chat: ya no vale.
    inbound(&hub, gw.as_ref(), text_from("88", "88", &code)).await;
    assert_eq!(hub.gateway_status(TG).chats.len(), 1);

    let (Reply::Receipts { receipts, .. }, _) = hub
        .handle(Request::ListReceipts {
            before: None,
            after: None,
            through: None,
        })
        .await
    else {
        panic!("faltan recibos de conexión")
    };
    for outcome in ["denegada", "completada"] {
        assert!(receipts.iter().any(|r| r.content.action == "conexion"
            && r.content.operation.as_deref() == Some(TG.as_str())
            && r.content.outcome == outcome
            && r.content.actor == Some(omabot_proto::ReceiptActor::Human)));
    }
    assert!(!serde_json::to_string(&receipts).unwrap().contains(&code));

    // Ida y vuelta con las tareas de verdad: el mensaje llega a #general como de la persona y
    // la respuesta del bot vuelve al chat, sonando.
    hub.start_gateway(gw.clone());
    gw.push(text("hola desde el móvil"));
    let answer = wait_for("la respuesta", || {
        gw.sends_to(ME)
            .into_iter()
            .find(|o| o.text.contains("Soy el motor de pruebas"))
    })
    .await;
    assert!(answer.text.contains("hola desde el móvil"));
    assert!(!answer.silent, "la respuesta a lo que escribiste suena");
    assert_eq!(answer.format, TextFormat::Markdown);
    let general = hub.test_front().channel_id.unwrap();
    let all = messages(&hub, general);
    let mine = all
        .iter()
        .find(|m| m.text == "hola desde el móvil")
        .expect("mensaje de la persona");
    assert_eq!(mine.author, Author::Human);
    // El cursor queda guardado: no se vuelve a atender.
    let cursor = hub.db(|s| s.get_setting(&cursor_key(TG))).unwrap();
    assert_eq!(cursor.as_deref(), Some("1"));
    hub.stop_gateways();
}

#[tokio::test]
async fn five_wrong_codes_cancel_the_pending_code() {
    let (hub, gw) = setup().await;
    let Reply::GatewayPairing { code, .. } = hub.pair_gateway(TG).unwrap() else {
        panic!("código");
    };
    for _ in 0..PAIRING_MAX_FAILURES {
        inbound(&hub, gw.as_ref(), text_from("66", "66", "AAAA-BBBB")).await;
    }
    assert!(hub.gateway_status(TG).pairing_expires_at_ms.is_none());
    inbound(&hub, gw.as_ref(), text(&code)).await;
    assert!(gw.ops().is_empty());
    assert!(hub.gateway_status(TG).chats.is_empty());
    let r = hub
        .gateway_status(TG)
        .rejected
        .into_iter()
        .find(|r| r.sender_id == "66")
        .unwrap();
    assert_eq!(r.count, PAIRING_MAX_FAILURES);
    assert!(r.reason.contains("incorrecto"));
}

#[tokio::test]
async fn configuration_is_off_by_default_and_needs_a_token() {
    let hub = Hub::for_tests();
    let gw = Arc::new(FakeGw::default());
    hub.set_gateway_factory(Arc::new(FakeFactory(gw.clone())));
    let s = hub.gateway_status(TG);
    assert!(!s.enabled && !s.configured && s.dm_only);
    assert_eq!(s.state, GatewayState::Off);
    assert!(
        hub.configure_gateway(TG, None, Some(true), None, None)
            .await
            .is_err()
    );
    assert!(hub.pair_gateway(TG).is_err());
    let rejected = hub
        .configure_gateway(TG, Some(SecretString::new("rechazado")), None, None, None)
        .await;
    assert!(rejected.is_err());
    // Con token: guardado en el llavero y fuera de los ajustes.
    hub.configure_gateway(TG, Some(token()), Some(false), None, None)
        .await
        .unwrap();
    let raw = hub
        .db(|s| s.get_setting(&settings_key(TG)))
        .unwrap()
        .unwrap();
    assert!(!raw.contains(token().expose()), "{raw}");
    let s = hub.gateway_status(TG);
    assert!(s.configured && !s.enabled);
    assert_eq!(s.account.as_deref(), Some("@omabot_pruebas_bot"));
    // Con la pasarela apagada no se empareja.
    assert!(hub.pair_gateway(TG).is_err());
    // Encenderla arranca la conexión.
    hub.configure_gateway(TG, None, Some(true), None, None)
        .await
        .unwrap();
    wait_for("conectada", || {
        (hub.gateway_status(TG).state == GatewayState::Connected).then_some(())
    })
    .await;
    // Quitarla borra el token del llavero y todo lo demás.
    pair_me(&hub);
    let Reply::Gateway { gateway } = hub.remove_gateway(TG).await.unwrap() else {
        panic!("estado");
    };
    assert!(!gateway.configured && !gateway.enabled && gateway.chats.is_empty());
    assert_eq!(hub.gw_config(TG), StoredConfig::default());
}

#[tokio::test]
async fn questions_become_cards_and_buttons_answer_them() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let q = question(&hub, &["Sí", "No"], false);
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: q.clone(),
        },
    )
    .await;
    let (card_ref, card) = last_send(&gw);
    assert!(card.telegram.as_ref().unwrap().heading.contains("Coordi"));
    assert!(card.text.contains("¿Despliego"));
    assert_eq!(card.buttons.len(), 1, "dos opciones cortas en una fila");
    assert_eq!(card.buttons[0][0].label, "Sí");
    assert!(card.buttons[0][1].data.len() <= 64);
    // Botón «Sí»: responde la pregunta.
    inbound(
        &hub,
        gw.as_ref(),
        button(&card.buttons[0][0].data, &card_ref),
    )
    .await;
    let answered = hub.db(|s| s.get_question(q.id)).unwrap().unwrap();
    assert_eq!(answered.state, QuestionState::Answered);
    assert_eq!(answered.answer.as_deref(), Some("Sí"));
    assert!(gw.ops().contains(&Op::Answer {
        text: "Respuesta registrada.".into()
    }));
    // La tarjeta se cierra con la respuesta y sin botones.
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAnswered {
            question: answered.clone(),
        },
    )
    .await;
    let edited = gw
        .ops()
        .into_iter()
        .find_map(|o| match o {
            Op::Edit { out } => Some(out),
            _ => None,
        })
        .expect("tarjeta cerrada");
    assert!(edited.text.contains("Respondida: «Sí»") && edited.buttons.is_empty());
    // Otra vez el botón: ya estaba respondida.
    inbound(
        &hub,
        gw.as_ref(),
        button(&card.buttons[0][1].data, &card_ref),
    )
    .await;
    assert_eq!(
        gw.ops().last(),
        Some(&Op::Answer {
            text: CardRejection::Inactive.message().into()
        })
    );

    // Una pregunta sin opciones se contesta respondiendo a su tarjeta.
    let q2 = question(&hub, &[], false);
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: q2.clone(),
        },
    )
    .await;
    let r = gw
        .ops()
        .into_iter()
        .rev()
        .find_map(|o| match o {
            Op::Send { r, .. } => Some(r),
            _ => None,
        })
        .unwrap();
    inbound(&hub, gw.as_ref(), reply(&r, "Mejor mañana")).await;
    let q2 = hub.db(|s| s.get_question(q2.id)).unwrap().unwrap();
    assert_eq!(q2.answer.as_deref(), Some("Mejor mañana"));
}

#[tokio::test]
async fn secret_requests_are_never_answered_from_the_chat() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let q = question(&hub, &["No"], true);
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: q.clone(),
        },
    )
    .await;
    let (card_ref, card) = gw
        .ops()
        .into_iter()
        .find_map(|o| match o {
            Op::Send { r, out, .. } => Some((r, out)),
            _ => None,
        })
        .unwrap();
    assert!(card.buttons.is_empty(), "ni siquiera «No»");
    assert!(card.text.contains("omabot://abrir"));
    assert!(!card.text.contains("NOTION_TOKEN"));
    // Responder a la tarjeta con el valor: ni se guarda ni se reenvía, y se borra.
    let value = concat!("valor-", "muy-", "secreto-123");
    inbound(&hub, gw.as_ref(), reply(&card_ref, value)).await;
    assert!(gw.ops().contains(&Op::Delete {
        chat: ME.into(),
        r: "55".into()
    }));
    let warn = gw.sends_to(ME).pop().unwrap();
    assert!(warn.text.contains("no se dan desde aquí"), "{}", warn.text);
    let still = hub.db(|s| s.get_question(q.id)).unwrap().unwrap();
    assert_eq!(still.state, QuestionState::Pending);
    for c in hub.db(|s| s.list_channels()).unwrap() {
        assert!(messages(&hub, c.id).iter().all(|m| !m.text.contains(value)));
    }
    // Un botón inventado tampoco la responde.
    inbound(
        &hub,
        gw.as_ref(),
        button(&format!("q:{}:0", q.id), &card_ref),
    )
    .await;
    assert_eq!(
        gw.ops().last(),
        Some(&Op::Answer {
            text: CardRejection::Secret.message().into()
        })
    );
    assert_eq!(
        hub.db(|s| s.get_question(q.id)).unwrap().unwrap().state,
        QuestionState::Pending
    );
}

#[tokio::test]
async fn external_forms_only_point_to_the_app() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let form = omabot_proto::QuestionForm {
        skippable: false,
        prompt: "¿Despliego la versión nueva?".into(),
        fields: vec![omabot_proto::FormField {
            id: "entornos".into(),
            label: "¿En qué entornos?".into(),
            kind: omabot_proto::FormFieldKind::Multi,
            options: vec!["Sí".into(), "No".into()],
            default: vec![],
            optional: false,
            other: false,
        }],
        steps: false,
        values: None,
    };
    let q = question_with(&hub, &[], false, Some(form));
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: q.clone(),
        },
    )
    .await;
    let (card_ref, card) = gw
        .ops()
        .into_iter()
        .find_map(|o| match o {
            Op::Send { r, out, .. } => Some((r, out)),
            _ => None,
        })
        .unwrap();
    assert!(card.buttons.is_empty(), "sin botones sueltos");
    assert!(card.text.contains("omabot://abrir"), "{}", card.text);
    assert!(!card.text.contains("¿En qué entornos?"), "{}", card.text);
    // Un botón inventado no la responde.
    inbound(
        &hub,
        gw.as_ref(),
        button(&format!("q:{}:0", q.id), &card_ref),
    )
    .await;
    assert_eq!(
        hub.db(|s| s.get_question(q.id)).unwrap().unwrap().state,
        QuestionState::Pending
    );
    // El texto libre tampoco resuelve un formulario.
    inbound(&hub, gw.as_ref(), reply(&card_ref, "Solo en pruebas")).await;
    let q = hub.db(|s| s.get_question(q.id)).unwrap().unwrap();
    assert_eq!(q.state, QuestionState::Pending);
}

#[tokio::test]
async fn commands_switch_bot_stop_and_list_pending() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let pixel = hub.test_bot("Pixel", &[]);
    inbound(&hub, gw.as_ref(), text("/bot pixel")).await;
    assert!(
        gw.sends_to(ME)
            .pop()
            .unwrap()
            .text
            .contains("Ahora hablas con Pixel")
    );
    assert_eq!(
        hub.db(|s| s.gateway_chat(TG, ME)).unwrap().unwrap().bot_id,
        Some(pixel.id)
    );
    // Lo que se escribe ahora va al canal de Pixel.
    inbound(&hub, gw.as_ref(), text("hola Pixel")).await;
    assert!(
        messages(&hub, pixel.channel_id.unwrap())
            .iter()
            .any(|m| m.text == "hola Pixel")
    );
    inbound(&hub, gw.as_ref(), text("/bot")).await;
    let (list_ref, list) = last_send(&gw);
    let labels: Vec<String> = list.buttons.concat().into_iter().map(|b| b.label).collect();
    assert!(labels.contains(&"● Pixel".to_owned()), "{labels:?}");
    // Volver al principal con su botón.
    let coordi = hub.test_front();
    let pick = list
        .buttons
        .iter()
        .flatten()
        .find(|b| b.label == coordi.name)
        .unwrap();
    inbound(&hub, gw.as_ref(), button(&pick.data, &list_ref)).await;
    assert_eq!(
        hub.db(|s| s.gateway_chat(TG, ME)).unwrap().unwrap().bot_id,
        None
    );
    inbound(&hub, gw.as_ref(), text("/bot Nadie")).await;
    assert!(gw.sends_to(ME).pop().unwrap().text.contains("Nadie"));
    inbound(&hub, gw.as_ref(), text("/pendientes")).await;
    assert_eq!(gw.sends_to(ME).pop().unwrap().text, "Nada pendiente.");
    question(&hub, &["Vale"], false);
    inbound(&hub, gw.as_ref(), text("/pendientes")).await;
    assert!(gw.sends_to(ME).pop().unwrap().text.contains("¿Despliego"));
    inbound(&hub, gw.as_ref(), text("/estado")).await;
    let st = gw.sends_to(ME).pop().unwrap().text;
    assert!(st.contains("Coordi") && st.contains("1 preguntas"), "{st}");
    inbound(&hub, gw.as_ref(), text("/parte si")).await;
    assert!(hub.db(|s| s.gateway_chat(TG, ME)).unwrap().unwrap().brief);
    inbound(&hub, gw.as_ref(), text("/parar")).await;
    let stop = gw.sends_to(ME).pop().unwrap().text;
    assert!(stop.contains("Coordi"), "{stop}");
    // «Parar todo» deja las rutinas y las rondas en pausa; /reanudar las vuelve a poner.
    inbound(&hub, gw.as_ref(), text("/parar todo")).await;
    let stop = gw.sends_to(ME).pop().unwrap().text;
    assert!(stop.contains("pausa"), "{stop}");
    inbound(&hub, gw.as_ref(), text("/reanudar")).await;
    assert_eq!(
        gw.sends_to(ME).pop().unwrap().text,
        "Rutinas y rondas reanudadas."
    );
    inbound(&hub, gw.as_ref(), text("/reanudar")).await;
    assert!(gw.sends_to(ME).pop().unwrap().text.contains("no estaban"));
}

#[tokio::test]
async fn silent_team_notices_never_publish_drafts_or_replies_to_gateways() {
    for kind in [TG, GatewayKind::Slack, GatewayKind::Discord] {
        let (hub, gw) = setup_kind(kind).await;
        pair_kind(&hub, kind);
        let bot = hub.test_front();
        let mut events = hub.subscribe();
        let turn = hub
            .post_notice(&bot, "Aviso de equipo\n[fake] /say NO_REPLY".into(), true)
            .unwrap()
            .unwrap();
        lock(&hub.gateways.turns).insert(
            turn,
            TurnOut {
                kind,
                chat: ME.into(),
                thread: None,
                paired_at_ms: 1,
                at: Instant::now(),
            },
        );
        let (_, status) = hub.await_turn(turn, Duration::from_secs(5)).await.unwrap();
        assert!(matches!(status, super::super::TurnStatus::Done { text } if text.is_empty()));
        while let Ok(item) = events.try_recv() {
            event(&hub, gw.as_ref(), &item).await;
        }
        assert!(gw.ops().is_empty(), "{:?}", gw.ops());
        assert!(lock(&hub.gateways.drafts).is_empty());

        let loud = hub
            .post_notice(
                &bot,
                "Aviso de equipo\n[fake] /say NO_REPLY: hay algo que contar".into(),
                true,
            )
            .unwrap()
            .unwrap();
        let (_, status) = hub.await_turn(loud, Duration::from_secs(5)).await.unwrap();
        assert!(
            matches!(status, super::super::TurnStatus::Done { text } if text == "NO_REPLY: hay algo que contar")
        );
        while let Ok(item) = events.try_recv() {
            event(&hub, gw.as_ref(), &item).await;
        }
        assert!(
            gw.sends_to(ME)
                .iter()
                .any(|out| out.text.contains("NO_REPLY: hay algo que contar"))
        );
    }
}

struct SplitMarker {
    hub: std::sync::Weak<Hub>,
    bot_id: BotId,
    attachment: omabot_proto::Attachment,
}

impl Engine for SplitMarker {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn start(&self, _turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            let hub = self.hub.upgrade().unwrap();
            lock(&hub.turn_files)
                .get_mut(&self.bot_id)
                .unwrap()
                .files
                .push(self.attachment.clone());
            let (tx, stream) = EngineStream::channel();
            tokio::spawn(async move {
                for event in [
                    EngineEvent::Delta("NO_".into()),
                    EngineEvent::Delta("REPLY".into()),
                    EngineEvent::Done {
                        text: "NO_REPLY".into(),
                        session_id: None,
                    },
                ] {
                    tx.send(event).await.unwrap();
                }
            });
            Ok(stream)
        })
    }
}

#[tokio::test]
async fn split_no_reply_with_an_attachment_sends_only_the_file() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let bot = hub.test_front();
    let (reply, _) = hub
        .handle(omabot_proto::Request::UploadAttachment {
            upload_id: None,
            name: "prueba.txt".into(),
            mime: Some("text/plain".into()),
            size: 4,
            offset: 0,
            data: "aG9sYQ==".into(),
            last: true,
        })
        .await;
    let Reply::Attachment { attachment } = reply else {
        panic!("{reply:?}")
    };
    lock(&hub.engines).insert(
        bot.id,
        Arc::new(SplitMarker {
            hub: Arc::downgrade(&hub),
            bot_id: bot.id,
            attachment,
        }),
    );
    let mut events = hub.subscribe();
    let turn = hub
        .post_notice(&bot, "Aviso de equipo".into(), true)
        .unwrap()
        .unwrap();
    let (_, status) = hub.await_turn(turn, Duration::from_secs(5)).await.unwrap();
    assert!(matches!(status, super::super::TurnStatus::Done { text } if text.is_empty()));
    while let Ok(item) = events.try_recv() {
        assert!(!matches!(&item, Event::MessageDelta { message_id, .. } if *message_id == turn));
        event(&hub, gw.as_ref(), &item).await;
    }
    assert!(matches!(gw.ops().as_slice(), [Op::File { name, .. }] if name == "prueba.txt"));
}

#[tokio::test]
async fn drafts_stream_quietly_and_the_final_answer_is_a_new_message() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let coordi = hub.test_front();
    let general = coordi.channel_id.unwrap();
    let reply_id = Uuid::now_v7();
    lock(&hub.gateways.turns).insert(
        reply_id,
        TurnOut {
            kind: TG,
            chat: ME.into(),
            thread: None,
            paired_at_ms: 1,
            at: Instant::now(),
        },
    );
    let delta = |d: &str| Event::MessageDelta {
        attempt_id: None,
        engine: None,
        model: None,
        message_id: reply_id,
        channel_id: general,
        bot_id: coordi.id,
        delta: d.into(),
    };
    let secret = concat!("muestra privada", " de la pasarela");
    hub.timeline.remember_secret(secret);
    event(&hub, gw.as_ref(), &delta("Hola, ")).await;
    event(&hub, gw.as_ref(), &delta("voy ")).await;
    event(&hub, gw.as_ref(), &delta(&format!("con ello. {secret}"))).await;
    let ops = gw.ops();
    assert_eq!(ops.len(), 1, "un borrador, sin editar todavía: {ops:?}");
    let Op::Send { r: draft, out, .. } = &ops[0] else {
        panic!("{ops:?}");
    };
    assert!(out.silent && out.telegram.as_ref().unwrap().heading.contains("Coordi"));
    // Pasado el plazo, una edición con todo lo que llevaba.
    hub.flush_drafts(gw.as_ref(), true).await;
    let Some(Op::Edit { out }) = gw.ops().pop() else {
        panic!("edición");
    };
    assert!(out.text.contains("Hola, voy con ello"));
    assert!(out.text.contains(crate::redact::MARK) && !out.text.contains(secret));
    // Al acabar: fuera el borrador y la respuesta como mensaje nuevo, sonando.
    event(
        &hub,
        gw.as_ref(),
        &Event::MessageDone {
            engine: None,
            model: None,
            message_id: reply_id,
            channel_id: general,
            bot_id: coordi.id,
            text: format!("Hola, voy con ello. {secret} **Hecho.**"),
            attachments: Vec::new(),
            task_id: None,
        },
    )
    .await;
    let ops = gw.ops();
    assert!(ops.contains(&Op::Delete {
        chat: ME.into(),
        r: draft.clone()
    }));
    let Some(Op::Send { out, .. }) = ops.last() else {
        panic!("{ops:?}");
    };
    assert!(!out.silent && out.text.ends_with("**Hecho.**"));
    assert!(out.text.contains(crate::redact::MARK) && !out.text.contains(secret));
    assert!(lock(&hub.gateways.drafts).is_empty());
}

#[tokio::test]
async fn followers_get_bot_messages_in_silence_with_the_name_of_other_bots() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let coordi = hub.test_front();
    let general = coordi.channel_id.unwrap();
    let pixel = hub.test_bot("Pixel", &[]);
    let done = |bot: BotId, channel, text: &str| Event::MessageDone {
        engine: None,
        model: None,
        message_id: Uuid::now_v7(),
        channel_id: channel,
        bot_id: bot,
        text: text.into(),
        attachments: Vec::new(),
        task_id: None,
    };
    event(&hub, gw.as_ref(), &done(coordi.id, general, "PR listo")).await;
    event(&hub, gw.as_ref(), &done(pixel.id, general, "Yo también")).await;
    // Lo de otro canal no sale.
    event(
        &hub,
        gw.as_ref(),
        &done(pixel.id, pixel.channel_id.unwrap(), "en mi canal"),
    )
    .await;
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent.iter().all(|o| o.silent));
    assert_eq!(sent[0].text, "PR listo");
    assert_eq!(sent[1].text, "Yo también");
    let headings: Vec<_> = sent
        .iter()
        .map(|out| &out.telegram.as_ref().unwrap().heading)
        .collect();
    assert!(headings[0].ends_with(&coordi.name));
    assert!(headings[1].ends_with("Pixel"));
    assert_ne!(
        headings[0].split_whitespace().next(),
        headings[1].split_whitespace().next()
    );
    assert!(!gw.ops().iter().any(|o| matches!(o, Op::File { .. })));
}

#[tokio::test]
async fn every_gateway_message_identifies_its_bot_sender() {
    for kind in [TG, GatewayKind::Slack, GatewayKind::Discord] {
        let (hub, gw) = setup_kind(kind).await;
        pair_kind(&hub, kind);
        let coordi = hub.test_front();
        let channel = coordi.channel_id.unwrap();
        event(
            &hub,
            gw.as_ref(),
            &Event::MessageDone {
                engine: None,
                model: None,
                message_id: Uuid::now_v7(),
                channel_id: channel,
                bot_id: coordi.id,
                text: "Respuesta de prueba".into(),
                attachments: Vec::new(),
                task_id: None,
            },
        )
        .await;
        let sent = gw.sends_to(ME);
        assert_eq!(sent.len(), 1, "{kind:?}: {sent:?}");
        if kind == TG {
            assert!(
                sent[0]
                    .telegram
                    .as_ref()
                    .unwrap()
                    .heading
                    .ends_with(&coordi.name)
            );
        } else {
            assert!(
                sent[0].text.starts_with(&format!("🤖 **{}**", coordi.name)),
                "{kind:?}: {}",
                sent[0].text
            );
        }
    }
}

#[tokio::test]
async fn gateways_route_direct_bot_send_only_to_the_recipient_chat() {
    for kind in [TG, GatewayKind::Slack, GatewayKind::Discord] {
        let (hub, gw) = setup_kind(kind).await;
        pair_kind(&hub, kind);
        let sender = hub.test_front();
        let worker = hub.test_bot("Pixel", &[omabot_proto::CAP_COORDINATION]);
        let mut chat = hub.db(|s| s.gateway_chats(kind)).unwrap().remove(0);
        chat.chat_id = "222".into();
        chat.user_id = chat.chat_id.clone();
        chat.bot_id = Some(worker.id);
        hub.db(|s| s.pair_gateway_chat(kind, &chat)).unwrap();
        let mut events = hub.subscribe();
        crate::tools::ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &sender,
                    "bot_send",
                    serde_json::json!({"bot": "Pixel", "prompt": "Consulta directa"}),
                )
                .await,
        );
        let created = loop {
            let next = events.try_recv().unwrap();
            if matches!(&next, Event::MessageCreated { message } if message.text == "Consulta directa")
            {
                break next;
            }
        };
        event(&hub, gw.as_ref(), &created).await;
        assert!(gw.sends_to(ME).is_empty());
        let sent = gw.sends_to(&chat.chat_id);
        assert_eq!(sent.len(), 1, "{kind:?}: {sent:?}");
        let out = &sent[0];
        let heading = out.telegram.as_ref().map_or(&out.text, |t| &t.heading);
        assert!(heading.contains(&sender.name));
        assert!(out.text.contains("→ Pixel · mensaje\n\nConsulta directa"));

        // El canal del principal también admite publicaciones de grupo. Mismo autor,
        // canal y texto, pero solo el envío directo tiene destinatario.
        let general = sender.channel_id.unwrap();
        let channel = hub.db(|s| s.find_channel("general")).unwrap().unwrap();
        assert_eq!(channel.id, general);
        assert!(channel.bot_id.is_none());
        for direct in [true, false] {
            let mut events = hub.subscribe();
            if direct {
                crate::tools::ok_result(
                    hub.tools
                        .call_as(
                            &hub,
                            &worker,
                            "bot_send",
                            serde_json::json!({"bot": sender.name, "prompt": "Consulta directa"}),
                        )
                        .await,
                );
            } else {
                hub.post_from_bot(&worker, "general", "Consulta directa".into(), None)
                    .unwrap();
            }
            let created = loop {
                let next = events.try_recv().unwrap();
                if let Event::MessageCreated { message } = &next
                    && message.text == "Consulta directa"
                {
                    assert_eq!(message.channel_id, general);
                    assert_eq!(message.recipient_bot_id, direct.then_some(sender.id));
                    assert!(messages(&hub, general).contains(message));
                    break next;
                }
            };
            event(&hub, gw.as_ref(), &created).await;
            assert_eq!(gw.sends_to(&chat.chat_id).len(), 1);
            let sent = gw.sends_to(ME);
            assert_eq!(sent.len(), if direct { 1 } else { 2 });
            let out = sent.last().unwrap();
            let heading = out.telegram.as_ref().map_or(&out.text, |t| &t.heading);
            assert!(heading.contains(&worker.name));
            assert!(out.text.ends_with("Consulta directa"));
            assert_eq!(out.text.contains("→ Coordi · mensaje"), direct);
        }
    }
}

struct ControlledWorker(tokio::sync::mpsc::UnboundedSender<tokio::sync::mpsc::Sender<EngineEvent>>);

impl Engine for ControlledWorker {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn start(&self, _turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            let (tx, stream) = EngineStream::channel();
            self.0.send(tx).unwrap();
            Ok(stream)
        })
    }
}

#[tokio::test]
async fn gateways_show_the_roles_for_delegations_and_coordinator_questions() {
    coordinator_question_via_gateway(false).await;
}

#[tokio::test]
async fn gateway_answer_cannot_resume_a_finished_worker_turn() {
    coordinator_question_via_gateway(true).await;
}

async fn coordinator_question_via_gateway(finish_before_answer: bool) {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let coordinator = hub.test_front();
    let worker = hub.test_bot("Pixel", &[omabot_proto::CAP_WORKER]);
    let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
    lock(&hub.engines).insert(worker.id, Arc::new(ControlledWorker(started)));
    let task = hub
        .create_task(omabot_proto::Task {
            id: Uuid::nil(),
            title: "Revisar el PR".into(),
            description: None,
            state: omabot_proto::TaskState::Pending,
            repo: None,
            issue_number: None,
            assigned_bot_id: Some(worker.id),
            worktree_path: None,
            branch: None,
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            waiting_for_check: None,
            note: None,
        })
        .unwrap();
    let mut events = hub.subscribe();
    let (turn, _, _) = hub
        .dispatch_task(
            &coordinator,
            &worker,
            task.id,
            "Revisa el cambio".into(),
            None,
        )
        .unwrap();
    let dispatch_event = loop {
        let next = events.recv().await.unwrap();
        if matches!(next, Event::DispatchUpdated { .. }) {
            break next;
        }
    };
    event(&hub, gw.as_ref(), &dispatch_event).await;
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].text.contains(&coordinator.name));
    assert!(sent[0].text.contains(&worker.name));
    assert!(sent[0].text.contains("la tarea"));

    // El motor arranca con la plaza adquirida. Solo controlamos este turno,
    // no el posible recordatorio por falta de informe.
    let tx = tokio::time::timeout(Duration::from_secs(5), starts.recv())
        .await
        .unwrap()
        .unwrap();
    lock(&hub.engines).remove(&worker.id);
    assert_eq!(hub.turn_of(worker.id).0, Some(turn));
    let finish = async || {
        tx.send(EngineEvent::Done {
            text: "Revisado".into(),
            session_id: None,
        })
        .await
        .unwrap();
        let (_, status) = hub.await_turn(turn, Duration::from_secs(5)).await.unwrap();
        assert!(matches!(status, super::super::TurnStatus::Done { .. }));
    };
    let asking = {
        let (hub, worker) = (hub.clone(), worker.clone());
        tokio::spawn(async move {
            hub.tools
                .call_as(
                    &hub,
                    &worker,
                    "ask_coordinator",
                    serde_json::json!({"question": "¿Qué rama debo revisar?", "options": ["Una", "Otra"], "timeout_s": 60}),
                )
                .await
        })
    };
    let question_event = loop {
        let next = events.recv().await.unwrap();
        if matches!(&next, Event::QuestionAsked { question } if question.audience == QuestionAudience::Coordinator)
        {
            break next;
        }
    };
    event(&hub, gw.as_ref(), &question_event).await;
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].text.contains(&worker.name));
    assert!(sent[1].text.contains(&coordinator.name));
    assert!(sent[1].text.contains("¿Qué rama debo revisar?"));
    let Event::QuestionAsked { question } = question_event else {
        unreachable!()
    };
    let notice = messages(&hub, coordinator.channel_id.unwrap())
        .into_iter()
        .find(|m| m.text.contains("question_answer"))
        .unwrap();
    assert!(notice.text.starts_with(&format!(
        "[omabot:question {} {} {}]\n",
        question.id, worker.id, coordinator.id
    )));
    hub.escalate_question(&coordinator, question.id).unwrap();
    loop {
        let next = events.try_recv().unwrap();
        if matches!(&next, Event::QuestionAsked { question: q } if q.id == question.id && q.audience == QuestionAudience::Human)
        {
            event(&hub, gw.as_ref(), &next).await;
            break;
        }
    }
    assert_eq!(gw.sends_to(ME).len(), 3);
    let (card_ref, card) = last_send(&gw);
    // call_as corre fuera del motor. Si este termina durante la pregunta,
    // la respuesta se guarda pero la herramienta ya no puede recuperar la plaza.
    assert!(!hub.has_active_seat(turn));
    if finish_before_answer {
        finish().await;
    }
    inbound(
        &hub,
        gw.as_ref(),
        button(&card.buttons[0][0].data, &card_ref),
    )
    .await;
    assert_eq!(
        hub.question(question.id)
            .unwrap()
            .unwrap()
            .answer
            .as_deref(),
        Some("Una")
    );
    let reply = asking.await.unwrap();
    if finish_before_answer {
        assert_eq!(
            crate::tools::err_result(reply),
            "el turno se canceló antes de recuperar su plaza"
        );
    } else {
        let (_, data) = crate::tools::ok_result(reply);
        assert_eq!(data["answer"], "Una");
        assert!(hub.has_active_seat(turn));
        finish().await;
    }
    assert_eq!(hub.db(|s| s.get_message(notice.id)).unwrap(), Some(notice));
}

#[tokio::test]
async fn files_come_in_as_attachments() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let msg = Inbound::Message {
        chat: dm(ME),
        sender: person(ME),
        message_ref: "9".into(),
        text: "mira esto".into(),
        reply_to: None,
        quote: None,
        files: vec![
            RemoteFile {
                id: "f1".into(),
                name: "notas.txt".into(),
                size: Some(21),
                kind: crate::gateway::FileKind::Document,
            },
            RemoteFile {
                id: "roto".into(),
                name: "perdido.pdf".into(),
                size: None,
                kind: crate::gateway::FileKind::Document,
            },
        ],
    };
    inbound(&hub, gw.as_ref(), msg).await;
    let general = hub.test_front().channel_id.unwrap();
    let all = messages(&hub, general);
    let m = all.iter().find(|m| m.text == "mira esto").expect("mensaje");
    assert_eq!(m.attachments.len(), 1);
    assert_eq!(m.attachments[0].name, "notas.txt");
    let note = gw.sends_to(ME);
    assert!(
        note.iter().any(|o| o.text.contains("perdido.pdf")),
        "{note:?}"
    );
}

#[tokio::test]
async fn files_from_bots_go_to_the_chat_unless_they_are_too_big() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let coordi = hub.test_front();
    let general = coordi.channel_id.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let small_path = dir.path().join("informe.txt");
    std::fs::write(&small_path, "todo en orden").unwrap();
    let big_path = dir.path().join("grabacion.bin");
    std::fs::write(&big_path, vec![0u8; FAKE_MAX_UPLOAD as usize + 1]).unwrap();
    let secret_path = dir.path().join("no-fuera.txt");
    let fake_value = concat!("valor-de-", "prueba-recien-guardado");
    std::fs::write(&secret_path, fake_value).unwrap();
    let secret = hub.files.import(&secret_path).unwrap();
    // Se conoce después de la importación: el filtro de la pasarela debe volver a mirarlo.
    hub.timeline.remember_secret(fake_value);
    let small = hub.files.import(&small_path).unwrap();
    let big = hub.files.import(&big_path).unwrap();
    let reply_id = Uuid::now_v7();
    lock(&hub.gateways.turns).insert(
        reply_id,
        TurnOut {
            kind: TG,
            chat: ME.into(),
            thread: None,
            paired_at_ms: 1,
            at: Instant::now(),
        },
    );
    event(
        &hub,
        gw.as_ref(),
        &Event::MessageDone {
            engine: None,
            model: None,
            message_id: reply_id,
            channel_id: general,
            bot_id: coordi.id,
            text: "Te adjunto el informe.".into(),
            attachments: vec![small, secret, big],
            task_id: None,
        },
    )
    .await;
    let files: Vec<Op> = gw
        .ops()
        .into_iter()
        .filter(|o| matches!(o, Op::File { .. }))
        .collect();
    assert_eq!(
        files,
        vec![Op::File {
            chat: ME.into(),
            name: "informe.txt".into(),
            size: 13,
            silent: false,
        }],
        "solo el pequeño, y suena como la respuesta"
    );
    let sent = gw.sends_to(ME);
    assert!(sent.iter().any(|o| {
        o.text.contains("posible secreto") && o.format == TextFormat::Plain && o.silent
    }));
    assert!(
        !sent
            .iter()
            .any(|o| o.text.contains(fake_value) || o.text.contains("no-fuera"))
    );
    let note = sent.last().unwrap();
    assert!(
        note.text.contains("grabacion.bin") && note.text.contains("hasta 1 MB"),
        "{}",
        note.text
    );
    assert!(note.silent);
}

#[tokio::test]
async fn the_daily_brief_goes_once_a_day_to_chats_that_asked() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let coordi = hub.test_front();
    let general = coordi.channel_id.unwrap();
    let message_id = hub.test_message(general, "**Parte del día**\nTodo tranquilo.");
    let brief = |day: &str| Event::BriefChanged {
        brief: Box::new(Brief {
            day: day.into(),
            bot_id: coordi.id,
            channel_id: general,
            message_id,
            since_ms: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            content: BriefContent::default(),
        }),
    };
    event(&hub, gw.as_ref(), &brief("2026-12-05")).await;
    assert!(gw.ops().is_empty(), "sin pedirlo, nada");
    hub.db(|s| s.set_gateway_chat_brief(TG, ME, true)).unwrap();
    event(&hub, gw.as_ref(), &brief("2026-12-05")).await;
    event(&hub, gw.as_ref(), &brief("2026-12-05")).await;
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("Parte del día"));
    event(&hub, gw.as_ref(), &brief("2026-12-06")).await;
    assert_eq!(gw.sends_to(ME).len(), 2);
}

#[test]
fn pairing_candidate_recognizes_codes_not_other_commands() {
    assert_eq!(
        pairing_candidate("/start abcd-efgh").as_deref(),
        Some("ABCDEFGH")
    );
    assert_eq!(pairing_candidate("ABCD EFGH").as_deref(), Some("ABCDEFGH"));
    assert_eq!(pairing_candidate("/bot ABCDEFGH"), None);
    assert_eq!(pairing_candidate("hola"), None);
}

#[tokio::test]
async fn a_quoted_reply_reaches_the_bot_as_a_quote_block() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let msg = Inbound::Message {
        chat: dm(ME),
        sender: person(ME),
        message_ref: "12".into(),
        text: "esto no".into(),
        // Contesta a un mensaje que no es una tarjeta, citando un pasaje.
        reply_to: Some("11".into()),
        quote: Some("el informe sale el lunes".into()),
        files: Vec::new(),
    };
    inbound(&hub, gw.as_ref(), msg).await;
    let general = hub.test_front().channel_id.unwrap();
    let all = messages(&hub, general);
    assert!(
        all.iter()
            .any(|m| m.text == "> el informe sale el lunes\n\nesto no"),
        "{all:?}"
    );
}

fn enqueue_test(hub: &Hub, key: &str) {
    hub.enqueue_outbound(TG, ME, key, vec![Payload::text(Outbound::plain(key))]);
}

#[tokio::test]
async fn circuit_respects_exponential_backoff_opens_once_and_recovers() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    enqueue_test(&hub, "primero");
    enqueue_test(&hub, "segundo");
    lock(&gw.send_errors).extend([
        GatewayErrorKind::Network,
        GatewayErrorKind::Network,
        GatewayErrorKind::Network,
        GatewayErrorKind::Network,
    ]);
    // El reloj inyectado está por delante del reloj de pared: los plazos son exactos.
    let now = now_ms() + 10_000;
    assert!(hub.deliver_next(gw.as_ref(), now).await.unwrap());
    assert!(!hub.deliver_next(gw.as_ref(), now + 999).await.unwrap());
    assert!(hub.deliver_next(gw.as_ref(), now + 1_000).await.unwrap());
    assert!(!hub.deliver_next(gw.as_ref(), now + 2_999).await.unwrap());
    assert!(hub.deliver_next(gw.as_ref(), now + 3_000).await.unwrap());
    assert_eq!(
        hub.gateway_status(TG).delivery_paused_since_ms,
        Some(now + 3_000)
    );

    let circuit_notice = || {
        hub.attention()
            .unwrap()
            .0
            .iter()
            .filter(|i| i.key.starts_with("gateway_circuit:telegram:"))
            .count()
    };
    assert_eq!(circuit_notice(), 1);
    assert!(!hub.deliver_next(gw.as_ref(), now + 62_999).await.unwrap());
    assert!(hub.deliver_next(gw.as_ref(), now + 63_000).await.unwrap());
    assert_eq!(circuit_notice(), 1, "la prueba fallida no duplica el aviso");
    assert!(!hub.deliver_next(gw.as_ref(), now + 122_999).await.unwrap());
    assert!(hub.deliver_next(gw.as_ref(), now + 123_000).await.unwrap());
    assert_eq!(hub.gateway_status(TG).delivery_paused_since_ms, None);
    assert_eq!(circuit_notice(), 0);
    assert!(hub.deliver_next(gw.as_ref(), now + 123_000).await.unwrap());
    assert_eq!(
        gw.sends_to(ME)
            .into_iter()
            .map(|o| o.text)
            .collect::<Vec<_>>(),
        ["primero", "segundo"],
    );
}

#[tokio::test]
async fn duplicate_events_do_not_repeat_any_chunk_or_attachment() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let front = hub.test_front();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nota.txt");
    std::fs::write(&path, "un adjunto").unwrap();
    let item = Event::MessageDone {
        engine: None,
        model: None,
        message_id: Uuid::now_v7(),
        channel_id: front.channel_id.unwrap(),
        bot_id: front.id,
        text: "Línea de pruebas. ".repeat(440),
        attachments: vec![hub.files.import(&path).unwrap()],
        task_id: None,
    };
    hub.gateway_event(gw.as_ref(), &item).await;
    hub.gateway_event(gw.as_ref(), &item).await;
    drain_outbox(&hub, gw.as_ref()).await;
    let (reply, _) = hub
        .handle(Request::ListReceipts {
            before: None,
            after: None,
            through: None,
        })
        .await;
    let Reply::Receipts { receipts, .. } = reply else {
        panic!("faltan recibos de pasarela")
    };
    let confirmed = receipts
        .iter()
        .filter(|r| r.content.action == "envio_pasarela" && r.content.outcome == "enviada")
        .count();
    assert_eq!(confirmed, gw.sends_to(ME).len() + 1);
    let wire = serde_json::to_string(&receipts).unwrap();
    assert!(!wire.contains("nota.txt") && !wire.contains("Línea de pruebas"));

    let sent = gw.ops();
    assert!(gw.sends_to(ME).len() > 1, "debe trocear el texto");
    assert_eq!(
        sent.iter().filter(|o| matches!(o, Op::File { .. })).count(),
        1
    );
    assert_eq!(
        gw.sends_to(ME)
            .iter()
            .map(|out| out.text.matches("pruebas.").count())
            .sum::<usize>(),
        440
    );
    event(&hub, gw.as_ref(), &item).await;
    assert_eq!(
        gw.ops(),
        sent,
        "ni pendientes ni confirmados vuelven a salir"
    );
}

#[tokio::test]
async fn interruption_and_ambiguous_result_are_not_retried() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    enqueue_test(&hub, "interrumpido");
    let now = now_ms() + 10_000;
    let row = hub
        .db(|s| s.claim_gateway_delivery(TG, now, true))
        .unwrap()
        .unwrap();
    assert_eq!(row.attempts, 1);
    // El proveedor lo recibió pero la confirmación no se guardó localmente.
    gw.send(ME, &Outbound::plain("interrumpido")).await.unwrap();
    enqueue_test(&hub, "incierto");
    lock(&gw.send_errors).push_back(GatewayErrorKind::Uncertain);
    assert!(hub.deliver_next(gw.as_ref(), now).await.unwrap());
    enqueue_test(&hub, "interrumpido");
    enqueue_test(&hub, "incierto");
    assert!(!hub.deliver_next(gw.as_ref(), now + 200_000).await.unwrap());
    assert_eq!(gw.sends_to(ME), [Outbound::plain("interrumpido")]);
    let (failed, uncertain, _) = hub.db(|s| s.gateway_delivery_incidents(TG, 0)).unwrap();
    assert_eq!((failed, uncertain), (0, 2));
}

fn team_reply(hub: &Hub, prompt: &str, text: &str) -> Event {
    let bot = hub.test_front();
    let channel_id = bot.channel_id.unwrap();
    let message = omabot_proto::Message {
        id: Uuid::now_v7(),
        channel_id,
        author: Author::System,
        text: prompt.into(),
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms: now_ms(),
        attachments: Vec::new(),
    };
    let reply = omabot_proto::Message {
        id: Uuid::now_v7(),
        author: Author::Bot { bot_id: bot.id },
        text: text.into(),
        in_reply_to: Some(message.id),
        replies_to: None,
        ..message.clone()
    };
    hub.db(|s| {
        s.insert_team_notice(&message)?;
        s.insert_message(&reply)
    })
    .unwrap();
    Event::MessageCreated { message: reply }
}

const ROUTINE_NOTICE: &str = "Intento 1 de la tarea «Prueba» (ficticia) de Pixel: terminado.\n\nComprueba el resultado (pr_status si hay PR) y sigue con el plan.";

#[tokio::test]
async fn telegram_digest_formats_send_edit_and_long_notices_over_http() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    let (hub, _) = setup().await;
    pair_me(&hub);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"ok":true,"result":{"message_id":123}})),
        )
        .mount(&server)
        .await;
    let gw = crate::gateway::telegram::Telegram::new(&server.uri(), token(), 0).unwrap();
    let sample =
        "**Lista**\n- [Guía](https://example.invalid/a?x=1&y=2)\n- `x<y`\n```rust\na < b\n```";
    let send = |body: &str| team_reply(&hub, ROUTINE_NOTICE, body);
    event(&hub, &gw, &send(sample)).await;
    event(&hub, &gw, &send("**Segunda**\n</b> roto **sin cerrar")).await;
    let long = format!(
        "{} **Cruza el corte** [Enlace](https://example.invalid/ruta) {}\n{sample}\n```\n{}\n```",
        "🚲".repeat(1710),
        "🚲".repeat(1710),
        "<&>🚲 ".repeat(1200)
    );
    event(&hub, &gw, &send(&long)).await;

    let requests = server.received_requests().await.unwrap();
    assert!(requests.len() > 4);
    let bodies: Vec<serde_json::Value> = requests.iter().map(|r| r.body_json().unwrap()).collect();
    for (i, request) in requests.iter().enumerate() {
        let body = &bodies[i];
        let api = if i == 1 {
            "editMessageText"
        } else {
            "sendMessage"
        };
        assert!(request.url.path().ends_with(api));
        assert_eq!(body["parse_mode"], "HTML");
        let text = body["text"].as_str().unwrap();
        assert!(text.starts_with("<b>Novedades del equipo</b>\n\n"));
        assert_eq!(
            text.matches("<pre>").count(),
            text.matches("</pre>").count()
        );
        assert_eq!(text.matches("<b>").count(), text.matches("</b>").count());
        assert_eq!(text.matches("<a ").count(), text.matches("</a>").count());
        assert!(!text.contains("<blockquote>"));
        if i != 1 {
            assert_eq!(body["disable_notification"], true);
        }
    }
    for body in &bodies[..2] {
        let text = body["text"].as_str().unwrap();
        assert!(text.contains(
            "<b>Lista</b>\n• Guía (<a href=\"https://example.invalid/a?x=1&amp;y=2\">https://example.invalid/a?x=1&amp;y=2</a>)"
        ));
        assert!(text.contains("• <code>x&lt;y</code>"));
        assert!(text.contains("<pre><code class=\"language-rust\">a &lt; b</code></pre>"));
    }
    assert_eq!(bodies[1]["message_id"], 123);
    assert!(
        bodies[1]["text"]
            .as_str()
            .unwrap()
            .contains("<b>Segunda</b>\n&lt;/b&gt; roto **sin cerrar")
    );
    let long_html = bodies[2..]
        .iter()
        .map(|body| body["text"].as_str().unwrap())
        .collect::<String>();
    assert!(long_html.contains("<b>Cruza el corte</b>"));
    assert!(long_html.contains(
        "Enlace (<a href=\"https://example.invalid/ruta\">https://example.invalid/ruta</a>)"
    ));
    assert!(long_html.contains("<pre><code class=\"language-rust\">a &lt; b</code></pre>"));
    assert_eq!(long_html.matches("&lt;&amp;&gt;").count(), 1200);
}

#[tokio::test]
async fn telegram_html_rejection_retries_with_readable_text() {
    use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(|r: &Request| r.body_json::<serde_json::Value>().unwrap()["parse_mode"] == "HTML")
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "ok": false, "error_code": 400, "description": "Bad Request: can't parse entities"
        })))
        .expect(3)
        .mount(&server)
        .await;
    let raw = "**Negrita**\n* [Guía](https://example.invalid) y `x<y`\n```\na & b\n```\n<a> **roto";
    let plain = "Negrita\n• Guía (https://example.invalid) y x<y\na & b\n<a> **roto";
    let gw = crate::gateway::telegram::Telegram::new(&server.uri(), token(), 0).unwrap();
    for (out, expected, edit) in [
        (
            delivery::digest_out(raw.into()),
            format!("Novedades del equipo\n\n{plain}"),
            true,
        ),
        (Outbound::markdown(raw), plain.into(), false),
    ] {
        Mock::given(method("POST"))
            .and(move |r: &Request| {
                let body: serde_json::Value = r.body_json().unwrap();
                body["parse_mode"].is_null() && body["text"] == expected
            })
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"ok":true,"result":{"message_id":123}})),
            )
            .expect(if edit { 2 } else { 1 })
            .mount(&server)
            .await;
        assert_eq!(gw.send(ME, &out).await.unwrap(), "123");
        if edit {
            gw.edit(ME, "123", &out).await.unwrap();
        }
    }
}

#[tokio::test]
async fn every_text_origin_sets_its_format_when_sending_and_editing() {
    let (_, gw) = setup().await;
    for &(origin, expected) in TextOrigin::MATRIX {
        let out = match expected {
            TextFormat::Plain => Outbound::markdown("**texto**"),
            TextFormat::Markdown => Outbound::plain("**texto**"),
        };
        let reference = origin.send(gw.as_ref(), ME, out.clone()).await.unwrap();
        assert_eq!(last_send(gw.as_ref()).1.format, expected, "{origin:?}");
        origin
            .reply(gw.as_ref(), ME, &reference, out.clone())
            .await
            .unwrap();
        assert_eq!(last_send(gw.as_ref()).1.format, expected, "{origin:?}");
        origin.edit(gw.as_ref(), ME, &reference, out).await.unwrap();
        let Some(Op::Edit { out }) = gw.ops().pop() else {
            panic!("se esperaba una edición para {origin:?}");
        };
        assert_eq!(out.format, expected, "{origin:?}");
    }
}

#[tokio::test]
async fn telegram_text_routes_choose_format_independently_of_the_layout() {
    use TextFormat::{Markdown, Plain};

    let (hub, gw) = setup().await;
    pair_me(&hub);
    let check = |format, quote_body| {
        let out = match gw.ops().pop().unwrap() {
            Op::Send { out, .. } | Op::Edit { out } => out,
            other => panic!("se esperaba texto: {other:?}"),
        };
        assert_eq!(
            (out.format, out.telegram.as_ref().map(|l| l.quote_body)),
            (format, quote_body)
        );
        out
    };
    let front = hub.test_front();
    let channel_id = front.channel_id.unwrap();
    let message_id = Uuid::now_v7();
    let turn = TurnOut {
        kind: TG,
        chat: ME.into(),
        thread: None,
        paired_at_ms: 1,
        at: Instant::now(),
    };
    let raw = "**no interpretar** [ver](https://example.invalid) <b>";
    lock(&hub.gateways.turns).insert(message_id, turn.clone());
    event(
        &hub,
        gw.as_ref(),
        &Event::MessageDelta {
            attempt_id: None,
            engine: None,
            model: None,
            message_id,
            channel_id,
            bot_id: front.id,
            delta: raw.into(),
        },
    )
    .await;
    let draft = check(Plain, Some(true));
    let (html, _) = crate::gateway::telegram::render_layout(&draft);
    assert!(html.contains("**no interpretar** [ver](https://example.invalid) &lt;b&gt;"));
    hub.flush_drafts(gw.as_ref(), true).await;
    check(Plain, Some(true));
    event(
        &hub,
        gw.as_ref(),
        &Event::MessageDone {
            engine: None,
            model: None,
            message_id,
            channel_id,
            bot_id: front.id,
            text: "**Respuesta completa**".into(),
            attachments: Vec::new(),
            task_id: None,
        },
    )
    .await;
    check(Markdown, Some(true));

    let message_id = Uuid::now_v7();
    lock(&hub.gateways.turns).insert(message_id, turn.clone());
    event(
        &hub,
        gw.as_ref(),
        &Event::Error {
            message_id: Some(message_id),
            bot_id: Some(front.id),
            message: raw.into(),
            task_id: None,
        },
    )
    .await;
    assert!(check(Plain, None).text.ends_with(raw));

    for cancelled in [true, false] {
        let message_id = Uuid::now_v7();
        lock(&hub.gateways.turns).insert(message_id, turn.clone());
        event(
            &hub,
            gw.as_ref(),
            &Event::MessageDelta {
                attempt_id: None,
                engine: None,
                model: None,
                message_id,
                channel_id,
                bot_id: front.id,
                delta: "Borrador".into(),
            },
        )
        .await;
        assert!(matches!(gw.ops().last(), Some(Op::Send { .. })));
        let terminal = if cancelled {
            Event::TurnCancelled {
                engine: None,
                model: None,
                message_id,
                channel_id,
                bot_id: front.id,
                text: raw.into(),
                task_id: None,
            }
        } else {
            Event::Error {
                message_id: Some(message_id),
                bot_id: Some(front.id),
                message: raw.into(),
                task_id: None,
            }
        };
        let before = gw.ops().len();
        event(&hub, gw.as_ref(), &terminal).await;
        let ops = gw.ops();
        let [Op::Edit { out }] = &ops[before..] else {
            panic!("se esperaba editar el borrador: {:?}", &ops[before..]);
        };
        assert_eq!(out.format, Plain);
        assert!(out.telegram.is_none());
        assert!(out.text.ends_with(raw));
        // Sin parse_mode, Telegram muestra literalmente Markdown y etiquetas.
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path_regex("/editMessageText$"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"ok":true,"result":{"message_id":123}})),
            )
            .mount(&server)
            .await;
        let telegram = crate::gateway::telegram::Telegram::new(&server.uri(), token(), 0).unwrap();
        telegram.edit(ME, "123", out).await.unwrap();
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = requests[0].body_json().unwrap();
        assert!(body["parse_mode"].is_null());
        assert_eq!(body["text"], out.text);
    }

    for text in ["**Primera**", "**Segunda**"] {
        event(&hub, gw.as_ref(), &team_reply(&hub, ROUTINE_NOTICE, text)).await;
        check(Markdown, Some(false));
    }
    let chat = hub.db(|s| s.gateway_chat(TG, ME)).unwrap().unwrap();
    let progress = hub.start_gateway_progress(gw.clone());
    let id = hub.new_turn(front.id);
    hub.track_gateway_progress(TG, &chat, None, "23", &[id]);
    wait_for("panel de progreso", || {
        gw.sends_to(ME)
            .last()
            .filter(|out| out.text == "Turno en curso o en cola.")
            .cloned()
    })
    .await;
    check(Plain, None);
    progress.abort();

    assert!(hub.set_notice_mode(&chat, delivery::NoticeMode::All));
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "**Suelta**"),
    )
    .await;
    check(Markdown, Some(true));
    let merge = "El PR #9 está listo para fusionar: no es borrador.";
    event(&hub, gw.as_ref(), &team_reply(&hub, merge, "**PR listo**")).await;
    assert!(!check(Markdown, Some(true)).silent);

    let mut permission = gateway_approval(
        &hub,
        omabot_proto::ApprovalRisk::Low,
        true,
        now_ms() + 60_000,
    );
    let explain = permission.explain.as_mut().unwrap();
    let command = "printf '%s' '<b>& **literal**'";
    explain.request = command.into();
    explain.summary = raw.into();
    explain.ai_summary = None;
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: permission.clone(),
        },
    )
    .await;
    let out = check(Plain, Some(false));
    let (html, plain) = crate::gateway::telegram::render_layout(&out);
    assert!(html.contains("**no interpretar** [ver](https://example.invalid) &lt;b&gt;"));
    assert!(html.contains("<pre>printf '%s' '&lt;b&gt;&amp; **literal**'</pre>"));
    assert!(plain.contains(command));
    permission.state = QuestionState::Answered;
    permission.answer = Some("Denegar".into());
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAnswered {
            question: permission,
        },
    )
    .await;
    check(Plain, Some(false));

    let mut q = question(&hub, &["Sí", "No"], false);
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: q.clone(),
        },
    )
    .await;
    check(Markdown, Some(true));
    q.state = QuestionState::Answered;
    q.answer = Some("Sí".into());
    event(&hub, gw.as_ref(), &Event::QuestionAnswered { question: q }).await;
    check(Markdown, None);
    let protected = question(&hub, &[], true);
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: protected,
        },
    )
    .await;
    check(Markdown, None);

    hub.say(gw.as_ref(), ME, raw, true).await;
    drain_outbox(&hub, gw.as_ref()).await;
    assert_eq!(check(Plain, None).text, raw);

    let message_id = hub.test_message(channel_id, "**Parte del día**");
    hub.db(|s| s.set_gateway_chat_brief(TG, ME, true)).unwrap();
    event(
        &hub,
        gw.as_ref(),
        &Event::BriefChanged {
            brief: Box::new(Brief {
                day: "2026-12-05".into(),
                bot_id: front.id,
                channel_id,
                message_id,
                since_ms: 0,
                created_at_ms: 0,
                updated_at_ms: 0,
                content: BriefContent::default(),
            }),
        },
    )
    .await;
    check(Markdown, None);
}

#[tokio::test]
async fn telegram_replays_legacy_staged_digest() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let mut old = Outbound::plain("**Primera**").silent(true);
    old.telegram = Some(crate::gateway::TelegramLayout {
        heading: "Novedades del equipo".into(),
        quote_body: false,
        command: None,
        code_language: None,
        link_document: false,
    });
    hub.db(|s| {
        s.enqueue_gateway_deliveries(
            TG,
            ME,
            &[(
                "grupo anterior".into(),
                serde_json::json!({"DigestSend": {"out": old, "opens_group": true}}).to_string(),
            )],
            now_ms(),
        )
    })
    .unwrap();
    drain_outbox(&hub, gw.as_ref()).await;
    let (_, out) = last_send(&gw);
    assert_eq!(out.format, TextFormat::Markdown);
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "**Segunda**"),
    )
    .await;
    assert!(matches!(gw.ops().last(), Some(Op::Edit { out }) if
        out.format == TextFormat::Markdown && out.text == "**Segunda**\n\n**Primera**"));
}

#[tokio::test]
async fn telegram_notices_group_silently_newest_first_and_reset_on_card_and_full_message() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    for i in 0..10 {
        event(
            &hub,
            gw.as_ref(),
            &team_reply(&hub, ROUTINE_NOTICE, &format!("Novedad {i}")),
        )
        .await;
    }
    let ops = gw.ops();
    assert_eq!(gw.sends_to(ME).len(), 1);
    assert_eq!(ops.len(), 10);
    let Some(Op::Edit { out }) = ops.last() else {
        panic!("falta la edición");
    };
    assert!(out.silent);
    assert!(out.text.starts_with("Novedad 9"));
    assert!(out.text.ends_with("Novedad 0"));
    assert!(gw.sends_to(ME)[0].silent);

    let q = question(&hub, &["Sí", "No"], false);
    event(&hub, gw.as_ref(), &Event::QuestionAsked { question: q }).await;
    assert!(!last_send(&gw).1.silent);
    let q = gateway_approval(
        &hub,
        omabot_proto::ApprovalRisk::Low,
        true,
        now_ms() + 60_000,
    );
    event(&hub, gw.as_ref(), &Event::QuestionAsked { question: q }).await;
    assert!(!last_send(&gw).1.silent);
    let merge = "El PR #9 está listo para fusionar: no es borrador.";
    event(&hub, gw.as_ref(), &team_reply(&hub, merge, "PR listo")).await;
    assert!(!last_send(&gw).1.silent);
    for ch in ['x', 'y'] {
        let body = ch.to_string().repeat(2500);
        event(&hub, gw.as_ref(), &team_reply(&hub, ROUTINE_NOTICE, &body)).await;
    }
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 6);
    assert_eq!(sent[5].text, "y".repeat(2500));
}

#[tokio::test]
async fn telegram_notices_retry_edit_and_start_new_digest_on_definite_rejection() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Primera"),
    )
    .await;
    lock(&gw.edit_errors).push_back(GatewayErrorKind::RateLimited(1));
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Segunda"),
    )
    .await;
    assert_eq!(gw.ops().len(), 1);
    assert!(
        hub.deliver_next(gw.as_ref(), now_ms() + 10_000)
            .await
            .unwrap()
    );
    assert!(matches!(gw.ops().last(), Some(Op::Edit { out }) if out.text == "Segunda\n\nPrimera"));
    lock(&gw.edit_errors).push_back(GatewayErrorKind::Rejected);
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Tercera"),
    )
    .await;
    assert_eq!(gw.sends_to(ME).len(), 2);
    assert_eq!(last_send(&gw).1.text, "Tercera");
}

#[tokio::test]
async fn telegram_notices_retry_a_new_send_known_not_to_have_reached_telegram() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    lock(&gw.send_errors).push_back(GatewayErrorKind::Network);
    let notice = team_reply(&hub, ROUTINE_NOTICE, "Una novedad");
    event(&hub, gw.as_ref(), &notice).await;
    assert!(gw.ops().is_empty());
    assert!(
        hub.deliver_next(gw.as_ref(), now_ms() + 10_000)
            .await
            .unwrap()
    );
    event(&hub, gw.as_ref(), &notice).await;
    assert_eq!(gw.sends_to(ME).len(), 1);
    assert_eq!(last_send(&gw).1.text, "Una novedad");
}

#[tokio::test]
async fn telegram_notices_fallback_only_if_a_retried_edit_is_known_not_to_have_arrived() {
    for (first_error, fallback) in [
        (GatewayErrorKind::RateLimited(1), true),
        (GatewayErrorKind::Uncertain, false),
    ] {
        let (hub, gw) = setup().await;
        pair_me(&hub);
        event(
            &hub,
            gw.as_ref(),
            &team_reply(&hub, ROUTINE_NOTICE, "Primera"),
        )
        .await;
        lock(&gw.edit_errors).extend([first_error, GatewayErrorKind::Rejected]);
        event(
            &hub,
            gw.as_ref(),
            &team_reply(&hub, ROUTINE_NOTICE, "Segunda"),
        )
        .await;
        let now = now_ms() + 10_000;
        assert!(hub.deliver_next(gw.as_ref(), now).await.unwrap());
        assert_eq!(hub.deliver_next(gw.as_ref(), now).await.unwrap(), fallback);
        assert_eq!(gw.sends_to(ME).len(), if fallback { 2 } else { 1 });
        if fallback {
            assert_eq!(last_send(&gw).1.text, "Segunda");
        } else {
            let (_, uncertain, _) = hub.db(|s| s.gateway_delivery_incidents(TG, 0)).unwrap();
            assert_eq!(uncertain, 1);
        }
    }
}

#[tokio::test]
async fn telegram_notices_stop_retrying_so_a_pending_question_can_be_delivered() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Primera"),
    )
    .await;
    lock(&gw.edit_errors).extend(std::iter::repeat_n(GatewayErrorKind::RateLimited(1), 10));
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Segunda"),
    )
    .await;
    let q = question(&hub, &["Sí", "No"], false);
    event(&hub, gw.as_ref(), &Event::QuestionAsked { question: q }).await;
    assert_eq!(gw.sends_to(ME).len(), 1);
    let start = now_ms();
    for step in 1..=5 {
        assert!(
            hub.deliver_next(gw.as_ref(), start + step * 60_000)
                .await
                .unwrap()
        );
    }
    assert_eq!(gw.sends_to(ME).len(), 2);
    assert!(!last_send(&gw).1.silent);
    assert_eq!(
        hub.db(|s| s.gateway_delivery_incidents(TG, 0)).unwrap().0,
        1
    );
}

#[tokio::test]
async fn telegram_notices_only_change_mode_for_paired_sender() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let item = |sender: &str, text: &str| Inbound::Message {
        chat: dm(ME),
        sender: person(sender),
        message_ref: Uuid::now_v7().to_string(),
        text: text.into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    };
    inbound(&hub, gw.as_ref(), item(ME, "/avisos importantes")).await;
    inbound(&hub, gw.as_ref(), item("otra-persona", "/avisos todos")).await;
    let initial = gw.sends_to(ME).len();
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "No sale"),
    )
    .await;
    assert_eq!(gw.sends_to(ME).len(), initial);
    let long = team_reply(&hub, ROUTINE_NOTICE, &"texto ".repeat(1200));
    event(&hub, gw.as_ref(), &long).await;
    let Reply::Attachment { attachment } = hub
        .handle(Request::UploadAttachment {
            upload_id: None,
            name: "prueba.txt".into(),
            mime: Some("text/plain".into()),
            size: 4,
            offset: 0,
            data: "aG9sYQ==".into(),
            last: true,
        })
        .await
        .0
    else {
        panic!("falta el adjunto de prueba");
    };
    let Event::MessageCreated { mut message } = team_reply(&hub, ROUTINE_NOTICE, "Con un adjunto")
    else {
        unreachable!();
    };
    message.attachments.push(attachment);
    event(&hub, gw.as_ref(), &Event::MessageCreated { message }).await;
    assert_eq!(gw.sends_to(ME).len(), initial);
    assert!(!gw.ops().iter().any(|op| matches!(op, Op::File { .. })));
    inbound(&hub, gw.as_ref(), item(ME, "/avisos todos")).await;
    for body in ["Uno", "Dos"] {
        event(&hub, gw.as_ref(), &team_reply(&hub, ROUTINE_NOTICE, body)).await;
        assert_eq!(last_send(&gw).1.text, body);
    }
    inbound(&hub, gw.as_ref(), item(ME, "/avisos agrupados")).await;
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Agrupada"),
    )
    .await;
    assert_eq!(
        last_send(&gw).1.telegram.unwrap().heading,
        "Novedades del equipo"
    );
}

#[tokio::test]
async fn telegram_notices_skip_the_remaining_parts_after_switching_to_important_during_a_429() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let Reply::Attachment { attachment } = hub
        .handle(Request::UploadAttachment {
            upload_id: None,
            name: "prueba.txt".into(),
            mime: Some("text/plain".into()),
            size: 4,
            offset: 0,
            data: "aG9sYQ==".into(),
            last: true,
        })
        .await
        .0
    else {
        panic!("falta el adjunto de prueba");
    };
    let body = "Novedad de prueba. ".repeat(600);
    let Event::MessageCreated { mut message } = team_reply(&hub, ROUTINE_NOTICE, &body) else {
        unreachable!();
    };
    message.attachments.push(attachment);
    lock(&gw.send_errors).push_back(GatewayErrorKind::RateLimited(1));
    event(&hub, gw.as_ref(), &Event::MessageCreated { message }).await;
    for label in ["Pregunta anterior al cambio", "Segunda pregunta"] {
        let mut q = question_template(&hub, &["Sí", "No"], false, None);
        q.question = label.into();
        hub.db(|s| s.insert_question(&q)).unwrap();
        event(&hub, gw.as_ref(), &Event::QuestionAsked { question: q }).await;
    }
    inbound(&hub, gw.as_ref(), text("/avisos importantes")).await;
    assert!(gw.ops().is_empty());
    let now = now_ms() + 10_000;
    while hub.deliver_next(gw.as_ref(), now).await.unwrap() {}
    let sent = gw.sends_to(ME);
    assert_eq!(sent.len(), 3);
    assert!(sent[0].text.contains("Pregunta anterior al cambio"));
    assert!(sent[1].text.contains("Segunda pregunta"));
    assert_eq!(sent[2].text, "Avisos: importantes.");
    assert!(!gw.ops().iter().any(|op| matches!(op, Op::File { .. })));
}

#[tokio::test]
async fn telegram_notices_recover_a_staged_edit_but_not_an_ambiguous_new_send() {
    let dir = Hub::test_tempdir("omabot-tests-telegram-digest-");
    let gw = Arc::new(FakeGw::default());
    let open = || {
        Hub::for_tests_in(
            dir.path().to_path_buf(),
            omabot_store::Store::open(dir.path()).unwrap(),
        )
    };
    let configure = |hub: Arc<Hub>, gw: Arc<FakeGw>| async move {
        hub.set_gateway_factory(Arc::new(FakeFactory(gw)));
        hub.configure_gateway(TG, Some(token()), Some(true), None, None)
            .await
            .unwrap();
        hub.stop_gateways();
        hub
    };
    let hub = configure(open(), gw.clone()).await;
    pair_me(&hub);
    event(
        &hub,
        gw.as_ref(),
        &team_reply(&hub, ROUTINE_NOTICE, "Primera"),
    )
    .await;
    let (first, _) = last_send(&gw);
    let now = now_ms() + 10_000;
    let staged = |key: &str, body: serde_json::Value, target: Option<&str>| {
        hub.db(|s| {
            s.enqueue_gateway_deliveries(TG, ME, &[(key.into(), "{}".into())], now)?;
            let row = s.claim_gateway_delivery(TG, now, true)?.unwrap();
            assert!(s.stage_telegram_delivery(row.id, row.attempts, target, &body.to_string())?);
            Ok(())
        })
        .unwrap();
    };
    staged(
        "editar",
        serde_json::json!({"DigestEdit": {
            "message_ref": first, "standalone": "Segunda", "text": "Segunda\n\nPrimera"
        }}),
        Some(&first),
    );
    drop(hub);
    let hub = open();
    assert!(hub.deliver_next(gw.as_ref(), now).await.unwrap());
    assert!(matches!(gw.ops().last(), Some(Op::Edit { out }) if out.text == "Segunda\n\nPrimera"));
    let out = Outbound::plain("Ya aceptada");
    hub.db(|s| {
        s.enqueue_gateway_deliveries(
            TG,
            ME,
            &[(
                "nuevo".into(),
                serde_json::json!({
                    "DigestSend": { "out": out, "opens_group": true }
                })
                .to_string(),
            )],
            now,
        )?;
        assert!(s.claim_gateway_delivery(TG, now, true)?.is_some());
        Ok(())
    })
    .unwrap();
    // Telegram ya lo aceptó, pero el daemon no llegó a registrar el nuevo ID.
    gw.send(ME, &out).await.unwrap();
    drop(hub);
    let hub = open();
    hub.gateway_event(gw.as_ref(), &team_reply(&hub, ROUTINE_NOTICE, "Siguiente"))
        .await;
    assert!(hub.deliver_next(gw.as_ref(), now).await.unwrap());
    assert_eq!(gw.sends_to(ME).len(), 3);
    assert_eq!(last_send(&gw).1.text, "Siguiente");
    let incidents = hub.db(|s| s.gateway_delivery_incidents(TG, 0)).unwrap();
    assert_eq!((incidents.0, incidents.1), (0, 1));
}

#[tokio::test]
async fn idle_delivery_retries_an_unreadable_config_without_another_enqueue() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let config = hub.gw_config(TG);
    enqueue_test(&hub, "pendiente");
    assert!(
        hub.db(|s| s.next_gateway_delivery(TG, true))
            .unwrap()
            .is_some()
    );
    hub.db(|s| s.put_setting(&settings_key(TG), "{")).unwrap();
    // Consumir el aviso de alta antes de arrancar la cola, como en un reintento.
    let wake = lock(&hub.gateways.delivery_wakes).get(&TG).unwrap().clone();
    tokio::time::timeout(Duration::ZERO, wake.notified())
        .await
        .unwrap();
    // Hacer la primera lectura antes de restaurar los ajustes. El consumidor
    // queda esperando su plazo de reintento, sin avisos de nuevas altas.
    let consumer = hub.clone().delivery_loop(gw.clone());
    tokio::pin!(consumer);
    tokio::select! {
        biased;
        _ = &mut consumer => panic!("se detuvo la cola"),
        _ = std::future::ready(()) => {}
    }
    assert!(gw.ops().is_empty());
    hub.save_gw_config(TG, &config).unwrap();
    // El vencimiento almacenado en SQLite usa el reloj de pared.
    tokio::select! {
        _ = &mut consumer => panic!("se detuvo la cola"),
        _ = wait_for("reintentar sin otra alta", || (!gw.ops().is_empty()).then_some(())) => {}
    }
    assert_eq!(gw.sends_to(ME).len(), 1);
}

#[tokio::test]
async fn idle_delivery_waits_for_a_new_outbound_and_respects_the_head_retry() {
    use omabot_store::GatewayDeliveryOutcome;
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let next = || hub.db(|s| s.next_gateway_delivery(TG, true)).unwrap();
    assert_eq!(next(), None);
    let consumer = tokio::spawn(hub.clone().delivery_loop(gw.clone()));
    tokio::task::yield_now().await;
    hub.gateway_event(gw.as_ref(), &team_reply(&hub, ROUTINE_NOTICE, "Primera"))
        .await;
    wait_for("despertar al consumidor", || {
        (!gw.ops().is_empty()).then_some(())
    })
    .await;
    consumer.abort();
    let _ = consumer.await;
    assert_eq!(gw.sends_to(ME).len(), 1);
    assert_eq!(next(), None);

    hub.db(|s| {
        s.enqueue_gateway_deliveries(
            TG,
            ME,
            &[
                ("primero".into(), "{}".into()),
                ("segundo".into(), "{}".into()),
            ],
            1,
        )?;
        let first = s.claim_gateway_delivery(TG, 1, true)?.unwrap();
        s.finish_gateway_delivery(
            first.id,
            first.attempts,
            2,
            GatewayDeliveryOutcome::RetryAt(50),
            None,
        )
    })
    .unwrap();
    assert_eq!(next(), Some(50));
}

#[test]
fn stale_outbox_results_cannot_change_cards_or_circuit_after_reopen() {
    use omabot_store::GatewayDeliveryOutcome as Outcome;
    let dir = tempfile::tempdir().unwrap();
    let db = || omabot_store::Store::open(dir.path()).unwrap();
    let (first, original, other) = {
        let hub = Hub::for_tests_in(dir.path().to_path_buf(), db());
        pair_me(&hub);
        let original = question(&hub, &["Sí", "No"], false).id;
        let other = question(&hub, &["Sí", "No"], false).id;
        let first = hub
            .db(|s| {
                s.enqueue_gateway_deliveries(TG, ME, &[("prueba".into(), "{}".into())], 1)?;
                s.claim_gateway_delivery(TG, 1, true)
            })
            .unwrap()
            .unwrap();
        (first, original, other)
    };
    let s = db();
    assert!(s.recover_gateway_deliveries(TG, 2).unwrap());
    assert!(!s.recover_gateway_deliveries(TG, 3).unwrap());
    assert!(
        !s.finish_gateway_delivery(
            first.id,
            first.attempts,
            3,
            Outcome::RetryAt(4),
            Some(("circuito.prueba", "obsoleto"))
        )
        .unwrap()
    );
    assert_eq!(s.get_setting("circuito.prueba").unwrap(), None);
    assert!(s.claim_gateway_delivery(TG, 4, true).unwrap().is_none());
    assert_eq!(s.gateway_delivery_incidents(TG, 0).unwrap(), (0, 1, 2));
    s.enqueue_gateway_deliveries(TG, ME, &[("siguiente".into(), "{}".into())], 4)
        .unwrap();
    let row = s.claim_gateway_delivery(TG, 4, true).unwrap().unwrap();
    assert!(
        s.finish_gateway_delivery(row.id, row.attempts, 4, Outcome::RetryAt(5), None)
            .unwrap()
    );
    let next = s.claim_gateway_delivery(TG, 5, true).unwrap().unwrap();
    assert_eq!((next.id, next.attempts), (row.id, row.attempts + 1));
    let sent = |question| Outcome::Sent {
        message_ref: "207",
        question: Some(question),
    };
    assert!(
        !s.finish_gateway_delivery(row.id, row.attempts, 5, sent(other), None)
            .unwrap()
    );
    assert!(s.gateway_cards_of(TG, other).unwrap().is_empty());
    assert!(
        s.finish_gateway_delivery(next.id, next.attempts, 5, sent(original), None)
            .unwrap()
    );
    assert!(
        !s.finish_gateway_delivery(next.id, next.attempts, 6, sent(other), None)
            .unwrap()
    );
    assert_eq!(
        s.gateway_card_question(TG, ME, "207").unwrap(),
        Some(original)
    );
}

#[tokio::test]
async fn unpair_drops_pending_deliveries_even_if_the_chat_pairs_again() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    enqueue_test(&hub, "solo para el emparejamiento anterior");
    hub.unpair_gateway(TG, ME).unwrap();
    pair_me(&hub);
    drain_outbox(&hub, gw.as_ref()).await;
    assert!(gw.ops().is_empty());
}

#[tokio::test]
async fn rate_limit_defers_other_chats_and_rejections_are_terminal() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let mut other = hub.db(|s| s.gateway_chat(TG, ME)).unwrap().unwrap();
    other.chat_id = "88".into();
    hub.db(|s| s.pair_gateway_chat(TG, &other)).unwrap();
    enqueue_test(&hub, "limitado");
    hub.enqueue_outbound(
        TG,
        "88",
        "otro",
        vec![Payload::text(Outbound::plain("otro"))],
    );
    lock(&gw.send_errors).extend([GatewayErrorKind::RateLimited(8), GatewayErrorKind::Rejected]);
    let now = now_ms() + 10_000;
    assert!(hub.deliver_next(gw.as_ref(), now).await.unwrap());
    assert!(!hub.deliver_next(gw.as_ref(), now + 7_999).await.unwrap());
    assert!(hub.deliver_next(gw.as_ref(), now + 8_000).await.unwrap());
    assert!(hub.deliver_next(gw.as_ref(), now + 8_000).await.unwrap());
    assert_eq!(gw.sends_to(ME), [Outbound::plain("limitado")]);
    assert!(gw.sends_to("88").is_empty());
    assert_eq!(hub.gateway_status(TG).delivery_paused_since_ms, None);
    assert!(!hub.deliver_next(gw.as_ref(), now + 200_000).await.unwrap());
    let (failed, uncertain, _) = hub.db(|s| s.gateway_delivery_incidents(TG, 0)).unwrap();
    assert_eq!((failed, uncertain), (1, 0));
}

#[tokio::test]
async fn socket_rooms_need_explicit_pairing_and_a_matching_sender_and_mode() {
    let (hub, _) = setup().await;
    let kind = GatewayKind::Slack;
    let gw = FakeGw {
        kind: Some(kind),
        ..Default::default()
    };
    let config_token = SecretString::new(concat!("credenciales-", "ficticias"));
    hub.configure_gateway(kind, Some(config_token), Some(true), None, None)
        .await
        .unwrap();
    hub.stop_gateways();
    let Reply::GatewayPairing { code, .. } = hub.pair_gateway(kind).unwrap() else {
        panic!("código")
    };
    let room = |sender: &str, body: &str, mention: bool, thread: Option<&str>| Inbound::Message {
        chat: ChatRef {
            id: "C1".into(),
            title: "Sala de prueba".into(),
            kind: GatewayChatKind::Group,
            thread: thread.map(str::to_owned),
            mentioned: mention,
        },
        sender: person(sender),
        message_ref: "174.0".into(),
        text: body.into(),
        reply_to: None,
        quote: None,
        files: Vec::new(),
    };
    inbound(&hub, &gw, room(ME, &code, true, None)).await;
    assert!(hub.gateway_status(kind).chats.is_empty(), "DMs por defecto");
    hub.configure_gateway(kind, None, None, Some(false), None)
        .await
        .unwrap();
    hub.stop_gateways();
    inbound(&hub, &gw, room(ME, &code, true, Some("163.0"))).await;
    inbound(&hub, &gw, room(ME, &code, false, None)).await;
    assert!(
        hub.gateway_status(kind).chats.is_empty(),
        "no se empareja en hilos ni sin mención"
    );
    inbound(&hub, &gw, room(ME, &code, true, None)).await;
    assert_eq!(hub.gateway_status(kind).chats[0].user_id, ME);
    let initial = gw.ops().len();
    inbound(&hub, &gw, room("42", "/parar todo", true, None)).await;
    inbound(&hub, &gw, room(ME, "/parar todo", false, None)).await;
    assert_eq!(gw.ops().len(), initial);
    inbound(&hub, &gw, room(ME, "omabot /parar todo", true, None)).await;
    assert!(gw.sends_to("C1").last().unwrap().text.contains("pausa"));
    hub.configure_gateway(kind, None, None, None, Some(false))
        .await
        .unwrap();
    hub.stop_gateways();
    inbound(&hub, &gw, room(ME, "/reanudar", false, None)).await;
    assert_eq!(
        gw.sends_to("C1").last().unwrap().text,
        "Rutinas y rondas reanudadas."
    );
    let stored = hub.db(|s| s.get_setting("gateway.slack")).unwrap().unwrap();
    assert!(!stored.contains("ficticias"));
}

#[tokio::test]
async fn thread_links_tasks_and_outbox_targets_without_broadcasting_across_gateways() {
    let (hub, telegram) = setup().await;
    pair_me(&hub);
    let kind = GatewayKind::Discord;
    let discord = FakeGw {
        kind: Some(kind),
        ..Default::default()
    };
    hub.save_gw_config(
        kind,
        &StoredConfig {
            enabled: true,
            dm_only: false,
            ..Default::default()
        },
    )
    .unwrap();
    let chat = GatewayChat {
        chat_id: "21".into(),
        user_id: ME.into(),
        name: "Sala".into(),
        kind: GatewayChatKind::Group,
        paired_at_ms: 123,
        bot_id: None,
        brief: false,
        last_seen_ms: None,
    };
    hub.db(|s| s.pair_gateway_chat(kind, &chat)).unwrap();
    let task = hub.gateway_thread_task(kind, &chat, "22").unwrap();
    assert_eq!(hub.gateway_thread_task(kind, &chat, "22").unwrap(), task);
    let other_thread = hub.gateway_thread_task(kind, &chat, "23").unwrap();
    assert_ne!(task, other_thread);
    let stored = hub.db(|s| s.get_task(task)).unwrap().unwrap();
    event(&hub, &discord, &Event::TaskUpdated { task: stored }).await;
    assert!(
        discord
            .sends_to("21/22")
            .iter()
            .any(|o| o.text.contains("pendiente"))
    );
    let front = hub.test_front();
    let id = Uuid::now_v7();
    lock(&hub.gateways.turns).insert(
        id,
        TurnOut {
            kind,
            chat: chat.chat_id.clone(),
            thread: Some("22".into()),
            paired_at_ms: chat.paired_at_ms,
            at: Instant::now(),
        },
    );
    let reply = Event::MessageDone {
        engine: None,
        model: None,
        message_id: id,
        channel_id: front.channel_id.unwrap(),
        bot_id: front.id,
        text: "Respuesta del hilo autorizado".into(),
        attachments: Vec::new(),
        task_id: Some(task),
    };
    event(&hub, &discord, &reply).await;
    event(&hub, telegram.as_ref(), &reply).await;
    assert!(
        telegram.ops().is_empty(),
        "no rebota en Telegram aunque consume después"
    );
    assert_eq!(
        discord.sends_to("21/22").last().unwrap().text,
        "🤖 **Coordi**\n\nRespuesta del hilo autorizado"
    );
    assert!(
        !discord
            .sends_to("21/23")
            .iter()
            .any(|o| o.text.contains("Respuesta del hilo"))
    );
    assert!(discord.sends_to("21").is_empty());
    let mut new_pair = chat;
    hub.unpair_gateway(kind, "21").unwrap();
    new_pair.paired_at_ms += 1;
    hub.db(|s| s.pair_gateway_chat(kind, &new_pair)).unwrap();
    assert_ne!(
        hub.gateway_thread_task(kind, &new_pair, "22").unwrap(),
        task
    );
}

/// Un mensaje desde el hilo de una tarea se atiende en ella, diga lo que diga lo citado (#1643).
#[tokio::test]
async fn a_thread_message_opens_the_task_of_its_thread() {
    let hub = Hub::for_tests_with(|cfg| cfg.dev_check_attempts = 0);
    let kind = GatewayKind::Discord;
    let gw = FakeGw {
        kind: Some(kind),
        ..Default::default()
    };
    let config = StoredConfig {
        enabled: true,
        dm_only: false,
        ..Default::default()
    };
    hub.save_gw_config(kind, &config).unwrap();
    let chat = GatewayChat {
        chat_id: "21".into(),
        user_id: ME.into(),
        name: "Sala".into(),
        kind: GatewayChatKind::Group,
        paired_at_ms: 123,
        bot_id: None,
        brief: false,
        last_seen_ms: None,
    };
    hub.db(|s| s.pair_gateway_chat(kind, &chat)).unwrap();
    let front = hub.test_front();
    let repo = crate::worktrees::tests::Repo::new();
    let mut tasks = vec![hub.gateway_thread_task(kind, &chat, "22").unwrap()];
    tasks.push(hub.gateway_thread_task(kind, &chat, "23").unwrap());
    for (task, n) in tasks.iter().zip([41, 42]) {
        hub.update_task(*task, |t| {
            t.assigned_bot_id = Some(front.id);
            t.issue_number = Some(n);
        })
        .unwrap();
        let path = repo.path().to_string_lossy().into_owned();
        hub.start_task(*task, path, None, None).await.unwrap();
    }
    for busy in [false, true] {
        let slot = match busy {
            true => Some(hub.hold_dispatch_turn_for_tests(front.id).await),
            false => None,
        };
        let known: Vec<_> = lock(&hub.gateways.turns).keys().copied().collect();
        let arc = hub.clone();
        arc.gateway_message(
            &gw,
            &chat,
            "7",
            "compara con la #42 y sigue".into(),
            (None, Some("lo de la #42".into())),
            Vec::new(),
            Some("22".into()),
        )
        .await;
        let turn = *lock(&hub.gateways.turns)
            .keys()
            .find(|id| !known.contains(id))
            .unwrap();
        drop(slot);
        hub.await_turn(turn, Duration::from_secs(60)).await.unwrap();
        assert_eq!(hub.bound_turn_task(turn), Some(Some(tasks[0])), "{busy}");
    }
}

#[tokio::test]
async fn socket_repeated_event_ids_are_ignored_even_after_restarting_the_reader() {
    let (hub, _) = setup().await;
    let kind = GatewayKind::Slack;
    let cfg = StoredConfig {
        enabled: true,
        ..Default::default()
    };
    hub.save_gw_config(kind, &cfg).unwrap();
    let gw = Arc::new(FakeGw {
        kind: Some(kind),
        ..Default::default()
    });
    let insert = |cursor: &str, who: &str| {
        lock(&gw.inbox).push_back(Received {
            cursor: cursor.into(),
            item: Some(text_from(who, who, "mensaje sin autorización")),
        });
    };
    insert("uno", "42");
    insert("dos", "43");
    insert("uno", "42");
    hub.start_gateway(gw.clone());
    wait_for("primer lote", || {
        (hub.gateway_status(kind).rejected.len() == 2).then_some(())
    })
    .await;
    hub.quiesce_gateway(kind).await;
    insert("uno", "42");
    insert("tres", "44");
    hub.start_gateway(gw);
    wait_for("segundo lote", || {
        (hub.gateway_status(kind).rejected.len() == 3).then_some(())
    })
    .await;
    hub.quiesce_gateway(kind).await;
    assert!(
        hub.gateway_status(kind)
            .rejected
            .iter()
            .all(|r| r.count == 1)
    );
}

fn gateway_approval(
    hub: &Hub,
    risk: omabot_proto::ApprovalRisk,
    groupable: bool,
    expires_at_ms: i64,
) -> Question {
    let mut q = question_template(hub, &["Permitir", "Denegar"], false, None);
    q.expires_at_ms = Some(expires_at_ms);
    q.approval = Some(omabot_proto::Approval {
        action: "tool:read".into(),
        scope: "nota.txt".into(),
    });
    q.explain = Some(omabot_proto::ApprovalExplain {
        risk,
        groupable,
        request: "nota.txt".into(),
        ..Default::default()
    });
    hub.db(|s| s.insert_question(&q)).unwrap();
    q
}

#[tokio::test]
async fn approvals_require_the_signed_button_for_this_pending_card_and_pairing() {
    check_signed_approvals(TG).await;
}

#[tokio::test]
async fn remote_cards_show_complete_detail_or_require_the_app() {
    for kind in [GatewayKind::Slack, GatewayKind::Discord] {
        let (hub, gw) = setup_kind(kind).await;
        pair_kind(&hub, kind);
        let mut q = gateway_approval(
            &hub,
            omabot_proto::ApprovalRisk::Low,
            true,
            now_ms() + 60_000,
        );
        q.explain.as_mut().unwrap().detail = Some("ruta y patrón ficticio".into());
        event(
            &hub,
            gw.as_ref(),
            &Event::QuestionAsked {
                question: q.clone(),
            },
        )
        .await;
        let (_, card) = last_send(&gw);
        assert!(card.text.contains("ruta y patrón ficticio"));
        assert!(!card.buttons.is_empty());

        let mut q = gateway_approval(
            &hub,
            omabot_proto::ApprovalRisk::Low,
            true,
            now_ms() + 60_000,
        );
        let e = q.explain.as_mut().unwrap();
        e.summary = "x".repeat(2000);
        e.detail = Some("y".repeat(CARD_REQUEST_MAX));
        event(&hub, gw.as_ref(), &Event::QuestionAsked { question: q }).await;
        let (_, card) = last_send(&gw);
        assert!(card.buttons.is_empty());
        assert_eq!(card.text, Outbound::markdown(OPEN_APP).text);
    }
}

#[tokio::test]
async fn telegram_permissions_show_the_order_once_and_settle_without_it() {
    let (hub, _) = setup().await;
    let mut q = gateway_approval(
        &hub,
        omabot_proto::ApprovalRisk::Low,
        true,
        now_ms() + 60_000,
    );
    let mut explain = q.explain.clone().unwrap();
    explain.effect = Some(omabot_proto::ApprovalEffect::Read);
    explain.request = "cat ejemplo.txt".into();
    explain.summary = format!("Lee con `{}`", explain.request);
    explain.parts = vec![explain.request.clone(), "stat ejemplo.txt".into()];
    explain.touches = vec!["salida/ejemplo.txt".into()];
    explain.why = "Hace falta confirmación".into();
    explain.warnings = vec!["Aviso de prueba".into()];
    let card = hub.telegram_permission(&q, &explain, 4096);
    let (html, plain) = crate::gateway::telegram::render_layout(&card);
    assert!(html.contains("<pre>cat ejemplo.txt</pre>"));
    assert_eq!(plain.matches(&explain.request).count(), 1);
    assert!(html.find("Aviso de prueba").unwrap() < html.find("<blockquote expandable>").unwrap());
    assert!(html.contains("<blockquote expandable>Motivo"));
    assert!(html.contains("Lo que se ejecuta de verdad\n[ver orden exacta]\nstat ejemplo.txt"));
    assert!(html.contains("Toca · salida/ejemplo.txt"));
    assert!(html.contains("Lee con [ver orden exacta]"));

    let mut shared_prefix = explain.clone();
    shared_prefix.request = "src/a".into();
    shared_prefix.summary = "Lee `src/a` y revisa `src/archivo`".into();
    shared_prefix.parts = vec!["src/a".into(), "cat src/archivo".into()];
    shared_prefix.touches = vec!["src/archivo".into()];
    shared_prefix.warnings = vec!["Revisa src/archivo".into()];
    let card = hub.telegram_permission(&q, &shared_prefix, 4096);
    let (html, _) = crate::gateway::telegram::render_layout(&card);
    assert!(html.contains("Lee [ver orden exacta] y revisa `src/archivo`"));
    assert!(html.contains("⚠️ Revisa src/archivo"));
    assert!(html.contains("<pre>src/a</pre>"));
    assert!(html.contains("Lo que se ejecuta de verdad\n[ver orden exacta]\ncat src/archivo"));
    assert!(html.contains("Toca · src/archivo"));

    explain.request = format!("cat {}", "ejemplo.txt ".repeat(35));
    explain.ai_summary = Some("Lee la lista de ejemplos".into());
    let card = hub.telegram_permission(&q, &explain, 4096);
    let (html, plain) = crate::gateway::telegram::render_layout(&card);
    assert!(html.contains("<blockquote expandable>Orden exacta"));
    assert!(html.contains("Lee la lista de ejemplos"));
    assert!(html.contains("Explicación de IA, orientativa."));
    assert_eq!(plain.matches(&explain.request).count(), 1);
    assert!(plain.contains("lee la orden completa antes de decidir"));
    let limit = plain.encode_utf16().count();
    assert!(
        hub.telegram_permission(&q, &explain, limit)
            .expandable
            .is_some()
    );
    let too_large = hub.telegram_permission(&q, &explain, limit - 1);
    assert!(too_large.expandable.is_none());
    let (_, plain) = crate::gateway::telegram::render_layout(&too_large);
    assert!(!plain.contains(&explain.request));
    assert!(plain.contains("no caben aquí"));

    for (state, answer, expected) in [
        (QuestionState::Answered, "Permitir", "✅ Permitido"),
        (QuestionState::Answered, "Denegar", "⏹ Denegado"),
        (QuestionState::Expired, "Denegar", "⌛ Caducado"),
    ] {
        q.state = state;
        q.answer = Some(answer.into());
        let closed = hub.telegram_permission_result(&q, &explain);
        let (_, plain) = crate::gateway::telegram::render_layout(&closed);
        assert_eq!(plain.lines().count(), 1);
        assert!(plain.ends_with(expected));
        assert!(!plain.contains("ejemplo.txt"));
        assert!(closed.buttons.is_empty() && closed.expandable.is_none());
    }
}

#[tokio::test]
async fn slack_uses_shared_signed_and_protected_cards() {
    check_signed_approvals(GatewayKind::Slack).await;
    check_protected_approvals(GatewayKind::Slack).await;
}

#[tokio::test]
async fn discord_uses_shared_signed_and_protected_cards() {
    check_signed_approvals(GatewayKind::Discord).await;
    check_protected_approvals(GatewayKind::Discord).await;
}

#[tokio::test]
async fn socket_gateways_share_reactions_and_single_use_stop_in_threads() {
    for kind in [GatewayKind::Slack, GatewayKind::Discord] {
        let (hub, gw) = setup_kind(kind).await;
        hub.save_gw_config(
            kind,
            &StoredConfig {
                enabled: true,
                dm_only: false,
                ..Default::default()
            },
        )
        .unwrap();
        pair_kind(&hub, kind);
        let mut pair = hub.db(|s| s.gateway_chat(kind, ME)).unwrap().unwrap();
        pair.kind = GatewayChatKind::Group;
        hub.db(|s| s.pair_gateway_chat(kind, &pair)).unwrap();
        let worker = hub.start_gateway_progress(gw.clone());
        let bot = hub.test_front();
        let id = hub.new_turn(bot.id);
        let unrelated = hub.new_turn(bot.id);
        hub.track_gateway_progress(kind, &pair, Some("22"), "23", &[id]);
        hub.set_turn(id, super::super::TurnStatus::Running);
        hub.set_turn(unrelated, super::super::TurnStatus::Running);
        let target = route(ME, Some("22"));
        let reaction = |state, remove| Op::Reaction {
            chat: target.clone(),
            r: "23".into(),
            state,
            remove,
        };
        wait_for("se retira la reacción inicial del hilo", || {
            gw.ops()
                .contains(&reaction(TurnReaction::Received, true))
                .then_some(())
        })
        .await;
        let (panel, out) = last_send(&gw);
        assert!(gw.sends_to(ME).is_empty());
        assert_eq!(gw.sends_to(&target), std::slice::from_ref(&out));
        let stop = &out.buttons[0][0];
        assert_eq!(stop.label, "Parar");
        let click = |sender: &str, r: &str| {
            let mut item = button_from(ME, sender, &stop.data, r);
            if let Inbound::Button { chat, .. } = &mut item {
                chat.kind = GatewayChatKind::Group;
                chat.thread = Some("22".into());
            }
            item
        };
        inbound(&hub, gw.as_ref(), click("42", &panel)).await;
        inbound(&hub, gw.as_ref(), click(ME, "999")).await;
        assert!(!hub.turn_stopping(id));
        inbound(&hub, gw.as_ref(), click(ME, &panel)).await;
        assert!(hub.turn_stopping(id));
        assert!(!hub.turn_stopping(unrelated));
        inbound(&hub, gw.as_ref(), click(ME, &panel)).await;
        assert_eq!(
            gw.ops().last(),
            Some(&Op::Answer {
                text: "Ese turno ya no se puede parar desde este botón.".into(),
            })
        );
        hub.set_turn(id, super::super::TurnStatus::Cancelled);
        wait_for("se retira el panel del hilo", || {
            gw.ops()
                .contains(&Op::Delete {
                    chat: target.clone(),
                    r: panel.clone(),
                })
                .then_some(())
        })
        .await;
        let states: Vec<_> = gw
            .ops()
            .into_iter()
            .filter(|op| matches!(op, Op::Reaction { .. }))
            .collect();
        assert_eq!(
            states,
            [
                reaction(TurnReaction::Received, false),
                reaction(TurnReaction::Thinking, false),
                reaction(TurnReaction::Received, true),
                reaction(TurnReaction::Stopped, false),
                reaction(TurnReaction::Thinking, true),
            ]
        );
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }
}

#[tokio::test]
async fn telegram_fake_maps_received_running_done_failed_and_stopped() {
    let (hub, gw) = setup().await;
    pair_me(&hub);
    let pair = hub.db(|s| s.gateway_chat(TG, ME)).unwrap().unwrap();
    let worker = hub.start_gateway_progress(gw.clone());
    let outcomes = [
        (
            "31",
            TurnReaction::Done,
            super::super::TurnStatus::Done {
                text: "listo".into(),
            },
        ),
        (
            "32",
            TurnReaction::Failed,
            super::super::TurnStatus::Failed {
                error: "ficticio".into(),
            },
        ),
        (
            "33",
            TurnReaction::Stopped,
            super::super::TurnStatus::Cancelled,
        ),
    ];

    for (message_ref, outcome, terminal) in outcomes {
        let id = hub.new_turn(hub.test_front().id);
        hub.track_gateway_progress(TG, &pair, None, message_ref, &[id]);
        wait_for("reacción de recibido", || {
            gw.ops()
                .contains(&Op::Reaction {
                    chat: ME.into(),
                    r: message_ref.into(),
                    state: TurnReaction::Received,
                    remove: false,
                })
                .then_some(())
        })
        .await;
        wait_for("panel de parada", || {
            gw.sends_to(ME)
                .last()
                .filter(|out| out.text == "Turno en curso o en cola.")
                .cloned()
        })
        .await;
        hub.set_turn(id, super::super::TurnStatus::Running);
        wait_for("reacción de en curso", || {
            gw.ops()
                .contains(&Op::Reaction {
                    chat: ME.into(),
                    r: message_ref.into(),
                    state: TurnReaction::Thinking,
                    remove: false,
                })
                .then_some(())
        })
        .await;
        hub.set_turn(id, terminal);
        wait_for("reacción terminal", || {
            gw.ops()
                .contains(&Op::Reaction {
                    chat: ME.into(),
                    r: message_ref.into(),
                    state: outcome,
                    remove: false,
                })
                .then_some(())
        })
        .await;
    }

    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
}

async fn check_signed_approvals(kind: GatewayKind) {
    let (hub, gw) = setup_kind(kind).await;
    pair_kind(&hub, kind);
    let q = gateway_approval(
        &hub,
        omabot_proto::ApprovalRisk::Low,
        true,
        now_ms() + 60_000,
    );
    event(
        &hub,
        gw.as_ref(),
        &Event::QuestionAsked {
            question: q.clone(),
        },
    )
    .await;
    let (r, card) = last_send(&gw);
    if kind != TG {
        assert!(card.telegram.is_none() && card.text.contains("nota.txt"));
    }
    let approve = &card.buttons[0][0];
    let deny = &card.buttons[0][1];
    let pending = || hub.db(|s| s.get_question(q.id)).unwrap().unwrap().state;
    assert_eq!(approve.label, "Aprobar");
    assert_eq!(deny.label, "Denegar");
    assert!(approve.data.len() <= 64 && !approve.data.contains(&q.id.to_string()));
    assert_ne!(approve.data, deny.data);

    // Autor distinto, mensaje distinto, antigua forma adivinable y texto no votan.
    inbound(&hub, gw.as_ref(), button_from(ME, "77", &approve.data, &r)).await;
    inbound(&hub, gw.as_ref(), button(&approve.data, "999")).await;
    inbound(&hub, gw.as_ref(), button(&format!("q:{}:0", q.id), &r)).await;
    let changed_option = approve.data.replacen("q:0:", "q:1:", 1);
    inbound(&hub, gw.as_ref(), button(&changed_option, &r)).await;
    if kind != TG {
        // El mismo remitente y pregunta en otro servicio no comparten la firma.
        pair_kind(&hub, TG);
        let from_telegram = hub.card_buttons(TG, ME, &q).unwrap();
        inbound(&hub, gw.as_ref(), button(&from_telegram[0].data, &r)).await;
    }
    inbound(&hub, gw.as_ref(), reply(&r, "Permitir")).await;
    assert_eq!(pending(), QuestionState::Pending);

    let mut paired = hub.db(|s| s.gateway_chat(kind, ME)).unwrap().unwrap();
    paired.paired_at_ms += 1;
    hub.db(|s| s.pair_gateway_chat(kind, &paired)).unwrap();
    inbound(&hub, gw.as_ref(), button(&approve.data, &r)).await;
    assert_eq!(pending(), QuestionState::Pending);

    // Nueva tarjeta después del emparejamiento. Gana la primera respuesta y no se concede
    // una regla ni se vuelve a responder cuando llega el callback opuesto.
    inbound(&hub, gw.as_ref(), text("/pendientes")).await;
    let (new_ref, new_card) = last_send(&gw);
    assert_ne!(approve.data, new_card.buttons[0][0].data);
    inbound(
        &hub,
        gw.as_ref(),
        button(&new_card.buttons[0][1].data, &new_ref),
    )
    .await;
    inbound(
        &hub,
        gw.as_ref(),
        button(&new_card.buttons[0][0].data, &new_ref),
    )
    .await;
    let stored = hub.db(|s| s.get_question(q.id)).unwrap().unwrap();
    assert_eq!(stored.answer.as_deref(), Some("Denegar"));
    assert!(stored.granted_by.is_none());
    assert_eq!(
        gw.ops()
            .iter()
            .filter(|op| matches!(op, Op::Answer {text} if text == "Respuesta registrada."))
            .count(),
        1
    );
}

#[tokio::test]
async fn protected_and_expired_approvals_fail_closed_even_with_a_signed_button() {
    check_protected_approvals(TG).await;
}

async fn check_protected_approvals(kind: GatewayKind) {
    use omabot_proto::ApprovalRisk::{High, Low, Medium};
    let (hub, gw) = setup_kind(kind).await;
    pair_kind(&hub, kind);
    for (risk, groupable) in [(Low, false), (Medium, true), (High, true)] {
        let q = gateway_approval(&hub, risk, groupable, now_ms() + 60_000);
        event(
            &hub,
            gw.as_ref(),
            &Event::QuestionAsked {
                question: q.clone(),
            },
        )
        .await;
        let (r, card) = last_send(&gw);
        assert!(card.buttons.is_empty() && card.text.contains("omabot://abrir"));
        assert!(!card.text.contains("nota.txt"));
        // Simula un botón ya emitido cuando la tarjeta se permitía.
        let stale = hub.card_buttons(kind, ME, &q).unwrap();
        inbound(&hub, gw.as_ref(), button(&stale[0].data, &r)).await;
        inbound(&hub, gw.as_ref(), reply(&r, "Permitir")).await;
        assert_eq!(
            hub.db(|s| s.get_question(q.id)).unwrap().unwrap().state,
            QuestionState::Pending
        );
    }

    let expired = gateway_approval(&hub, Low, true, now_ms() - 1);
    let stale = hub.card_buttons(kind, ME, &expired).unwrap();
    hub.db(|s| s.put_gateway_card(kind, ME, expired.id, "888", now_ms()))
        .unwrap();
    inbound(&hub, gw.as_ref(), button(&stale[0].data, "888")).await;
    assert!(
        hub.db(|s| s.get_question(expired.id))
            .unwrap()
            .unwrap()
            .answer
            .is_none()
    );
}

#[tokio::test]
async fn paired_gateways_can_disable_but_not_enable_automatic_permissions() {
    use omabot_proto::{PermissionMode, Request};
    let hub = Hub::for_tests();
    let bot = hub.test_front();
    for kind in [
        GatewayKind::Telegram,
        GatewayKind::Slack,
        GatewayKind::Discord,
    ] {
        let gw = FakeGw {
            kind: Some(kind),
            ..Default::default()
        };
        hub.save_gw_config(
            kind,
            &StoredConfig {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        pair_kind(&hub, kind);
        let mode = || Request::GetPermissionMode {
            bot_id: Some(bot.id),
        };
        let set_auto = Request::SetPermissionMode {
            bot_id: Some(bot.id),
            mode: Some(PermissionMode::Auto),
        };
        hub.handle(set_auto).await;
        inbound(&hub, &gw, text("/permisos preguntar")).await;
        assert!(matches!(
            hub.handle(mode()).await.0,
            Reply::PermissionMode {
                effective: PermissionMode::Ask,
                ..
            }
        ));
        inbound(&hub, &gw, text("/permisos auto")).await;
        assert!(matches!(
            hub.handle(mode()).await.0,
            Reply::PermissionMode {
                effective: PermissionMode::Ask,
                ..
            }
        ));
        assert!(
            gw.sends_to(ME)
                .last()
                .unwrap()
                .text
                .contains("solo puedes volver a preguntar")
        );
    }
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config {
        cases: 64,
        rng_seed: proptest::test_runner::RngSeed::Fixed(446),
        ..proptest::test_runner::Config::default()
    })]

    // #216 / #435 (b5846f6): la firma vincula la opción a la tarjeta.
    #[test]
    fn signed_card_rejects_relabelled_buttons(
        gateway in 0..3usize,
        options in proptest::collection::vec("[a-z]{5,15}", 2..12),
        choice in 0..24usize,
    ) {
        property_runtime().block_on(check_signed_card(gateway, &options, choice, true))?;
    }

    // #216 / #435 (b5846f6): la primera respuesta consume la tarjeta.
    #[test]
    fn signed_card_accepts_only_the_first_response(
        gateway in 0..3usize,
        options in proptest::collection::vec("[a-z]{5,15}", 2..12),
        choice in 0..24usize,
    ) {
        property_runtime().block_on(check_signed_card(gateway, &options, choice, false))?;
    }

    // #216 / #435 (b5846f6): las pasarelas solo reciben un enlace para
    // cualquier aprobación que exija la app, sin contenido ni botones.
    #[test]
    fn protected_cards_export_only_the_app_notice(
        gateway in 0..3usize,
        restriction in 0..5usize,
        detail in "[a-z]{8,40}",
    ) {
        use omabot_proto::ApprovalRisk::{High, Low, Medium};
        let kind = [TG, GatewayKind::Slack, GatewayKind::Discord][gateway];
        property_runtime().block_on(async {
            let (hub, gw) = setup_kind(kind).await;
            pair_kind(&hub, kind);
            let mut q = question_template(&hub, &["Permitir", "Denegar"], false, None);
            q.expires_at_ms = None;
            q.question = format!("Consulta privada {detail}");
            q.approval = Some(omabot_proto::Approval {
                action: "tool:read".into(), scope: detail.clone(),
            });
            if restriction != 0 {
                q.explain = Some(omabot_proto::ApprovalExplain {
                    risk: [Low, High, Medium, Low, Low][restriction],
                    groupable: restriction != 3,
                    request: if restriction == 4 { "ñ".repeat(CARD_REQUEST_MAX + 1) } else { detail },
                    ..Default::default()
                });
            }
            hub.db(|s| s.insert_question(&q)).unwrap();
            event(&hub, gw.as_ref(), &Event::QuestionAsked { question: q }).await;
            let (_, card) = last_send(&gw);
            proptest::prop_assert_eq!(card.text, Outbound::markdown(OPEN_APP).text);
            proptest::prop_assert!(card.buttons.is_empty());
            Ok(())
        })?;
    }
}

async fn check_signed_card(
    gateway: usize,
    options: &[String],
    choice: usize,
    check_signature: bool,
) -> proptest::test_runner::TestCaseResult {
    use proptest::{prop_assert, prop_assert_eq};

    let kind = [TG, GatewayKind::Slack, GatewayKind::Discord][gateway];
    let (hub, _) = setup_kind(kind).await;
    pair_kind(&hub, kind);
    let pair = hub.db(|s| s.gateway_chat(kind, ME)).unwrap().unwrap();
    let labels: Vec<_> = options.iter().map(String::as_str).collect();
    let mut q = question_template(&hub, &labels, false, None);
    q.expires_at_ms = None;
    let index = choice % options.len();
    let other = (index + 1) % options.len();
    hub.db(|s| {
        s.insert_question(&q)?;
        s.put_gateway_card(kind, ME, q.id, "tarjeta", 1)
    })
    .unwrap();

    let buttons = hub.card_buttons(kind, ME, &q).unwrap();
    let send =
        |data: &str| hub.answer_external_card(kind, &pair, "tarjeta", CardInput::Button(data));
    if check_signature {
        let (_, tag) = buttons[index].data.rsplit_once(':').unwrap();
        let mismatched = format!("q:{other}:{tag}");
        prop_assert!(matches!(send(&mismatched), Err(CardRejection::Inactive)));
    }
    prop_assert!(send(&buttons[index].data).is_ok());
    if !check_signature {
        for button in [&buttons[index], &buttons[other]] {
            prop_assert!(matches!(send(&button.data), Err(CardRejection::Inactive)));
        }
    }
    let stored = hub.db(|s| s.get_question(q.id)).unwrap().unwrap();
    prop_assert_eq!(stored.answer.as_deref(), Some(options[index].as_str()));
    Ok(())
}

fn property_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}
