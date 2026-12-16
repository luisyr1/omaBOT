//! Pasarela de Telegram de extremo a extremo (#137, #138) contra un servidor falso de la Bot
//! API (wiremock, sin red): configurar con el token, emparejar con el código, ida y vuelta de
//! un mensaje y silencio para un chat sin emparejar.

mod support;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{Event, GatewayKind, GatewayState, GatewayStatus, Reply, Request, SecretString};
use serde_json::{Value, json};
use support::{Client, FakeForges, TempDir, TestDaemon};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, Respond, ResponseTemplate};

/// Token ficticio con la forma de uno de verdad, partido para los escáneres.
const TOKEN: &str = concat!("123456", ":", "AAFakeTokenForTests_", "0123456789");
const WRONG: &str = concat!("654321", ":", "AAOtherFakeTokenForTests_", "98765");
const ME: i64 = 4242;
const STRANGER: i64 = 777;

/// `getUpdates`: entrega de una vez lo que haya en la cola.
struct Updates(Arc<Mutex<VecDeque<Value>>>);

impl Respond for Updates {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        let items: Vec<Value> = self.0.lock().unwrap().drain(..).collect();
        ResponseTemplate::new(200).set_body_json(json!({ "ok": true, "result": items }))
    }
}

/// `sendMessage`: un id nuevo cada vez.
type ButtonRefs = Arc<Mutex<HashMap<String, i64>>>;

struct Sent(AtomicI64, ButtonRefs);

impl Respond for Sent {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let id = self.0.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        if let Some(rows) = body["reply_markup"]["inline_keyboard"].as_array() {
            for button in rows.iter().filter_map(Value::as_array).flatten() {
                if let Some(data) = button["callback_data"].as_str() {
                    self.1.lock().unwrap().insert(data.into(), id);
                }
            }
        }
        ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "result": {"message_id": id, "date": 0, "chat": {"id": body["chat_id"], "type": "private"}}
        }))
    }
}

fn message(update_id: i64, chat: i64, text: &str) -> Value {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "from": {"id": chat, "is_bot": false, "first_name": "Persona"},
            "chat": {"id": chat, "type": "private", "first_name": "Persona"},
            "date": 0,
            "text": text
        }
    })
}

fn callback(update: i64, chat: i64, sender: i64, card: i64, data: &str) -> Value {
    json!({
        "update_id": update,
        "callback_query": {
            "id": format!("pulsacion-{update}"),
            "from": {"id": sender, "is_bot": false, "first_name": "Persona"},
            "chat_instance": "chat-simulado",
            "message": {"message_id": card, "date": 1, "chat": {"id": chat, "type": "private"}},
            "data": data
        }
    })
}

async fn calls(server: &MockServer, method: &str) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.url.path().ends_with(&format!("/{method}")))
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .collect()
}

async fn sent_to(server: &MockServer, chat: i64) -> Vec<Value> {
    calls(server, "sendMessage")
        .await
        .into_iter()
        .filter(|b| b["chat_id"] == json!(chat))
        .collect()
}

async fn wait_call(server: &MockServer, method: &str, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(body) = calls(server, method).await.into_iter().find(&predicate) {
            return body;
        }
        assert!(Instant::now() < deadline, "esperando llamada a {method}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_reaction(server: &MockServer, message: i64, emoji: &str) {
    wait_call(server, "setMessageReaction", |body| {
        body["chat_id"] == ME
            && body["message_id"] == message
            && body["reaction"] == json!([{"type": "emoji", "emoji": emoji}])
    })
    .await;
}

async fn wait_ack(server: &MockServer, update: i64) -> Value {
    wait_call(server, "answerCallbackQuery", |body| {
        body["callback_query_id"] == format!("pulsacion-{update}")
    })
    .await
}

async fn wait_sent(server: &MockServer, chat: i64, needle: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(b) = sent_to(server, chat)
            .await
            .into_iter()
            .find(|b| b["text"].as_str().is_some_and(|t| t.contains(needle)))
        {
            return b;
        }
        assert!(
            Instant::now() < deadline,
            "esperando «{needle}» en el chat {chat}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn status(c: &mut Client) -> GatewayStatus {
    match c.request(Request::GatewayStatus).await {
        Reply::Gateways { gateways } => gateways
            .into_iter()
            .find(|g| g.kind == GatewayKind::Telegram)
            .unwrap(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn telegram_pairs_and_talks_with_coordi_through_the_bot_api() {
    let server = MockServer::start().await;
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let button_refs = ButtonRefs::default();
    let ok_true = || ResponseTemplate::new(200).set_body_json(json!({"ok": true, "result": true}));
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/getMe")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true,
            "result": {"id": 1, "is_bot": true, "first_name": "omaBOT", "username": "omabot_pruebas_bot"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/bot{WRONG}/getMe")))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "ok": false, "error_code": 401, "description": "Unauthorized"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/getUpdates")))
        .respond_with(Updates(queue.clone()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/sendMessage")))
        .respond_with(Sent(AtomicI64::new(1000), button_refs.clone()))
        .mount(&server)
        .await;
    // Un emoji desactivado no debe retrasar ni impedir la respuesta fiable.
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/setMessageReaction")))
        .and(body_partial_json(json!({
            "message_id": 3,
            "reaction": [{"type": "emoji", "emoji": "🤔"}]
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "ok": false, "error_code": 400, "description": "REACTION_INVALID"
        })))
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    for m in [
        "setMyCommands",
        "editMessageText",
        "deleteMessage",
        "answerCallbackQuery",
        "setMessageReaction",
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/{m}")))
            .respond_with(ok_true())
            .mount(&server)
            .await;
    }

    let dir = TempDir::new("telegram");
    let uri = server.uri();
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |cfg| {
        cfg.gateways.telegram_api = uri;
        cfg.gateways.poll_timeout_s = 0;
    });
    let mut c = Client::connect(&daemon.cfg).await;

    // Apagada y sin token por defecto.
    let s = status(&mut c).await;
    assert!(!s.enabled && !s.configured && s.dm_only);

    // Un token que Telegram rechaza no se guarda.
    let r = c
        .request(Request::GatewayConfigure {
            gateway: GatewayKind::Telegram,
            token: Some(SecretString::new(WRONG)),
            enabled: Some(true),
            dm_only: None,
            mentions_only: None,
        })
        .await;
    assert!(
        matches!(&r, Reply::Error { message, .. } if message.contains("no acepta")),
        "{r:?}"
    );
    assert!(!status(&mut c).await.configured);

    let r = c
        .request(Request::GatewayConfigure {
            gateway: GatewayKind::Telegram,
            token: Some(SecretString::new(TOKEN)),
            enabled: Some(true),
            dm_only: None,
            mentions_only: None,
        })
        .await;
    let Reply::Gateway { gateway } = &r else {
        panic!("{r:?}");
    };
    assert!(gateway.configured && gateway.enabled);
    assert_eq!(gateway.account.as_deref(), Some("@omabot_pruebas_bot"));
    assert!(!serde_json::to_string(&r).unwrap().contains(TOKEN));
    let deadline = Instant::now() + Duration::from_secs(10);
    while status(&mut c).await.state != GatewayState::Connected {
        assert!(Instant::now() < deadline, "la pasarela no conecta");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let Reply::GatewayPairing { code, .. } = c
        .request(Request::GatewayPair {
            gateway: GatewayKind::Telegram,
        })
        .await
    else {
        panic!("código");
    };

    // Un desconocido escribe (y prueba un código): nada.
    queue
        .lock()
        .unwrap()
        .push_back(message(1, STRANGER, "hola, ¿quién eres?"));
    // La persona manda el código desde su chat privado.
    queue
        .lock()
        .unwrap()
        .push_back(message(2, ME, &format!("/start {code}")));
    wait_sent(&server, ME, "Emparejado").await;

    // Ida y vuelta: el mensaje llega a Coordi y su respuesta vuelve al chat en HTML.
    queue
        .lock()
        .unwrap()
        .push_back(message(3, ME, "hola desde Telegram"));
    let answer = wait_sent(&server, ME, "Soy el motor de pruebas").await;
    assert_eq!(answer["parse_mode"], "HTML");
    assert!(
        answer.get("disable_notification").is_none(),
        "la respuesta suena"
    );
    assert!(
        answer["text"]
            .as_str()
            .unwrap()
            .contains("hola desde Telegram")
    );

    wait_reaction(&server, 3, "👍").await;
    let states: Vec<_> = calls(&server, "setMessageReaction")
        .await
        .into_iter()
        .filter(|body| body["message_id"] == 3)
        .map(|body| body["reaction"][0]["emoji"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(states, ["👀", "🤔", "👍"]);

    queue.lock().unwrap().push_back(message(4, ME, "/fail"));
    wait_reaction(&server, 4, "👎").await;

    // Un turno que no termina solo durante la prueba: el botón se enlaza a su panel real.
    queue
        .lock()
        .unwrap()
        .push_back(message(5, ME, "/espera-sordo 60"));
    wait_reaction(&server, 5, "🤔").await;
    let panel = sent_to(&server, ME)
        .await
        .into_iter()
        .rev()
        .find(|body| {
            body["reply_markup"]["inline_keyboard"][0][0]["text"] == "Parar"
                && body["reply_parameters"]["message_id"] == 5
        })
        .unwrap();
    let stop = panel["reply_markup"]["inline_keyboard"][0][0]["callback_data"]
        .as_str()
        .unwrap();
    let panel_ref = button_refs.lock().unwrap()[stop];
    assert!(stop.len() <= 64);
    {
        let mut queue = queue.lock().unwrap();
        queue.push_back(callback(6, ME, STRANGER, panel_ref, stop));
        queue.push_back(callback(7, ME, ME, panel_ref + 100, stop));
    }
    assert!(
        wait_ack(&server, 7).await["text"]
            .as_str()
            .unwrap()
            .contains("ya no")
    );
    queue
        .lock()
        .unwrap()
        .push_back(callback(8, ME, ME, panel_ref, stop));
    assert!(
        wait_ack(&server, 8).await["text"]
            .as_str()
            .unwrap()
            .contains("pedido parar")
    );
    wait_reaction(&server, 5, "😴").await;
    wait_call(&server, "deleteMessage", |body| {
        body["message_id"] == panel_ref
    })
    .await;
    queue
        .lock()
        .unwrap()
        .push_back(callback(9, ME, ME, panel_ref, stop));
    assert!(
        wait_ack(&server, 9).await["text"]
            .as_str()
            .unwrap()
            .contains("ya no")
    );

    // Una petición real del puente del motor falso, con explicación de riesgo bajo.
    c.request(Request::Subscribe { after_seq: None }).await;
    let permission = r#"/permiso Bash {"command":"cargo test --all"}"#;
    for (update, label, expected) in [(10, "Aprobar", "Permitir"), (14, "Denegar", "Denegar")] {
        queue
            .lock()
            .unwrap()
            .push_back(message(update, ME, permission));
        let Event::QuestionAsked { question } = c
            .wait_event(|e| matches!(e, Event::QuestionAsked { .. }))
            .await
        else {
            unreachable!()
        };
        let store = omabot_store::Store::open(&daemon.cfg.data_dir).unwrap();
        let kind = GatewayKind::Telegram;
        let deadline = Instant::now() + Duration::from_secs(10);
        let card = loop {
            let cards = store.gateway_cards_of(kind, question.id).unwrap();
            if let Some((_, card)) = cards.first() {
                break card.parse::<i64>().unwrap();
            }
            assert!(Instant::now() < deadline, "esperando la tarjeta de permiso");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let buttons = sent_to(&server, ME)
            .await
            .into_iter()
            .rev()
            .find_map(|body| {
                let row = body["reply_markup"]["inline_keyboard"][0].as_array()?;
                (row.first()?["text"] == "Aprobar").then_some(row.clone())
            })
            .expect("botones de aprobación");
        let data = buttons.iter().find(|b| b["text"] == label).unwrap()["callback_data"]
            .as_str()
            .unwrap();
        assert_eq!(button_refs.lock().unwrap()[data], card);
        assert!(data.len() <= 64 && !data.contains(&question.id.to_string()));
        {
            let mut queue = queue.lock().unwrap();
            queue.push_back(callback(update + 1, ME, STRANGER, card, data));
            queue.push_back(callback(update + 2, ME, ME, card, "q:0:inventado"));
        }
        assert!(
            wait_ack(&server, update + 2).await["text"]
                .as_str()
                .unwrap()
                .contains("no es válido")
        );
        assert!(
            store
                .get_question(question.id)
                .unwrap()
                .unwrap()
                .answer
                .is_none()
        );
        queue
            .lock()
            .unwrap()
            .push_back(callback(update + 3, ME, ME, card, data));
        assert_eq!(
            wait_ack(&server, update + 3).await["text"],
            "Respuesta registrada."
        );
        assert_eq!(
            store
                .get_question(question.id)
                .unwrap()
                .unwrap()
                .answer
                .as_deref(),
            Some(expected)
        );
        wait_call(&server, "editMessageText", |body| {
            body["message_id"] == card && body["reply_markup"]["inline_keyboard"] == json!([])
        })
        .await;
        wait_reaction(&server, update, "👍").await;
    }

    // El desconocido no ha recibido nada y queda apuntado, sin su texto.
    assert!(sent_to(&server, STRANGER).await.is_empty());
    let s = status(&mut c).await;
    assert_eq!(s.chats.len(), 1);
    assert_eq!(s.chats[0].chat_id, ME.to_string());
    let rejected = s
        .rejected
        .iter()
        .find(|r| r.sender_id == STRANGER.to_string())
        .expect("rechazo apuntado");
    assert_eq!(rejected.reason, "otra persona en un chat emparejado");
    assert_eq!(rejected.count, 4);
    assert!(!serde_json::to_string(&s).unwrap().contains("quién eres"));

    // El token no está en la base de datos (solo en el llavero).
    for file in ["omabot.sqlite", "omabot.sqlite-wal"] {
        if let Ok(bytes) = std::fs::read(daemon.cfg.data_dir.join(file)) {
            assert!(
                !bytes.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()),
                "el token ha acabado en {file}"
            );
        }
    }

    // Quitar la pasarela: deja de leer y olvida los chats.
    let Reply::Gateway { gateway } = c
        .request(Request::GatewayRemove {
            gateway: GatewayKind::Telegram,
        })
        .await
    else {
        panic!("quitar");
    };
    assert!(!gateway.configured && gateway.chats.is_empty());
    daemon.stop().await;
}

/// El llavero simulado vive fuera de las dos instancias del daemon.
const RESTART_REFERENCE: &str = "llavero-prueba-reinicio";

#[tokio::test]
async fn telegram_delivers_a_pending_message_after_daemon_restart() {
    use omabot_proto::{GatewayChat, GatewayChatKind};
    use omabot_store::Store;

    let secrets = Arc::new(omabotd::MemoryStore::with_entry(RESTART_REFERENCE, TOKEN));
    let server = MockServer::start().await;
    let queue = Arc::new(Mutex::new(VecDeque::from([message(1, ME, "/ayuda")])));
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/getUpdates")))
        .respond_with(Updates(queue))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/sendMessage")))
        .respond_with(ResponseTemplate::new(429).set_body_json(json!({
            "ok": false, "error_code": 429, "parameters": { "retry_after": 3 }
        })))
        .with_priority(1)
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // Se instala tras parar la primera instancia: no puede confirmar la entrega original.
    let send_ok = || {
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .respond_with(Sent(AtomicI64::new(1000), ButtonRefs::default()))
    };
    let dir = TempDir::new("telegram-reinicio");
    let store = Store::open(&dir.0.join("data")).unwrap();
    let kind = GatewayKind::Telegram;
    store
        .put_setting(
            "gateway.telegram",
            &json!({
                "enabled": true, "dm_only": true, "token_ref": RESTART_REFERENCE
            })
            .to_string(),
        )
        .unwrap();
    store
        .pair_gateway_chat(
            kind,
            &GatewayChat {
                chat_id: ME.to_string(),
                user_id: ME.to_string(),
                name: "Persona".into(),
                kind: GatewayChatKind::Direct,
                paired_at_ms: 1,
                bot_id: None,
                brief: false,
                last_seen_ms: None,
            },
        )
        .unwrap();

    let forges = FakeForges::default();
    let start = || {
        TestDaemon::start_with_binder(
            &dir.0,
            &forges,
            |cfg| {
                cfg.gateways.telegram_api = server.uri();
                cfg.gateways.poll_timeout_s = 0;
            },
            |cfg| omabotd::Daemon::bind_with_memory_secrets(cfg, secrets.clone()),
        )
    };
    let daemon = start();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // El límite del servidor y el reintento quedan guardados en la misma transacción.
        if store
            .get_setting("gateway.telegram.circuit")
            .unwrap()
            .is_some()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no se registró el reintento tras el 429"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    daemon.stop().await;
    let before = sent_to(&server, ME).await;
    assert_eq!(before.len(), 1);
    send_ok().mount(&server).await;
    let daemon = start();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let sent = sent_to(&server, ME).await;
        if sent.len() > before.len() {
            assert_eq!(sent.len(), 2);
            assert_eq!(
                sent[1], before[0],
                "se reanuda el mismo envío, sin otra orden"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "el daemon no reanudó el pendiente"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // El circuito por 429 solo se limpia después de guardar la confirmación de entrega.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if store
            .get_setting("gateway.telegram.circuit")
            .unwrap()
            .is_some_and(|json| serde_json::from_str::<Value>(&json).unwrap()["rate_until_ms"] == 0)
        {
            break;
        }
        assert!(Instant::now() < deadline, "no se registró la confirmación");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    daemon.stop().await;
    assert_eq!(sent_to(&server, ME).await.len(), 2);
}
