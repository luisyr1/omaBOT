//! Pruebas de las opciones de motor de los turnos: prefijo estable (#368), esfuerzo de
//! razonamiento (#370), sesión perdida (#371) y configuración aislada de las CLI (#372).

use std::sync::{Arc, Mutex};

use omabot_engines::{BoxFuture, Engine, EngineError, EngineEvent, EngineStream, Turn};
use omabot_proto::{
    AttentionKind, Author, Bot, BotSpec, DEFAULT_CHANNEL, Message, Reply, Request, now_ms,
};
use uuid::Uuid;

use super::{After, Hub, TurnId, TurnStatus, lock};

#[tokio::test]
async fn missing_engine_executable_has_a_clear_message_and_fake_engine_starts() {
    let hub = Hub::for_tests();
    let missing = omabot_engines::GrokEngine::new(omabot_engines::GrokConfig {
        program: std::env::temp_dir()
            .join("omaBOT-ejecutable-ficticio-ausente")
            .join("grok"),
        ..Default::default()
    });
    let error = match hub.start_engine_turn(&missing, Turn::default(), None).await {
        Ok(_) => panic!("el ejecutable ficticio no debería iniciarse"),
        Err(error) => error,
    };
    assert_eq!(
        error,
        "El servicio no encuentra esta IA. Consulta la guía de instalación o revisa Ajustes → Motores."
    );
    assert!(!error.contains("os error"));
    assert!(!error.contains("/home/"));

    let started = hub
        .start_engine_turn(&omabot_engines::FakeEngine::new(), Turn::default(), None)
        .await;
    assert!(started.is_ok());
}

#[tokio::test]
async fn missing_working_directory_keeps_its_spawn_error() {
    let hub = Hub::for_tests();
    struct MissingSpawn;
    impl Engine for MissingSpawn {
        fn name(&self) -> &'static str {
            "grok"
        }

        fn start(
            &self,
            _turn: Turn,
        ) -> omabot_engines::BoxFuture<'_, Result<EngineStream, EngineError>> {
            Box::pin(async {
                Err(EngineError::Spawn(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "detalle de prueba",
                )))
            })
        }
    }
    let turn = Turn {
        cwd: Some(
            std::env::temp_dir()
                .join("omaBOT-directorio-ficticio-ausente")
                .join("proyecto"),
        ),
        ..Default::default()
    };
    let error = match hub.start_engine_turn(&MissingSpawn, turn, None).await {
        Ok(_) => panic!("el turno con directorio ausente no debería iniciarse"),
        Err(error) => error,
    };
    assert!(error.contains("falta el directorio de trabajo"), "{error}");
    assert!(error.contains("detalle de prueba"), "{error}");
    assert!(!error.contains("no encuentra esta IA"));
}

#[tokio::test]
async fn overlapping_engine_key_updates_are_rejected_and_timeout_allows_retry() {
    use crate::secrets::{MemoryStore, Result, SecretError, SecretStore};
    use omabot_proto::{ErrorCode, KeyringStatus, SecretString};
    use std::time::Duration;
    use tokio::sync::oneshot;

    type Gate = (oneshot::Sender<()>, std::sync::mpsc::Receiver<()>);
    struct DelayedStore {
        memory: MemoryStore,
        first: Mutex<Option<Gate>>,
    }

    impl SecretStore for DelayedStore {
        fn get(&self, reference: &str) -> Result<Option<String>> {
            self.memory.get(reference)
        }

        fn set(&self, reference: &str, label: &str, value: &str) -> Result<()> {
            let first = lock(&self.first).take();
            if let Some((started, released)) = first {
                let _ = started.send(());
                if released.recv_timeout(Duration::from_secs(5)).is_err() {
                    return Err(SecretError(KeyringStatus::Timeout));
                }
            }
            self.memory.set(reference, label, value)
        }

        fn delete(&self, reference: &str) -> Result<()> {
            self.memory.delete(reference)
        }
    }

    let update = |key: Option<&str>| Request::SetEngineConfig {
        engine_id: "openai".into(),
        base_url: None,
        api_key: key.map(SecretString::new),
        clear_api_key: key.is_none(),
        attempt_id: None,
    };
    for timeout in [false, true] {
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let secrets = Arc::new(DelayedStore {
            memory: MemoryStore::default(),
            first: Mutex::new(Some((started_tx, release_rx))),
        });
        let dir = Hub::test_tempdir("omabot-key-write-");
        let hub = Hub::for_tests_in_with_secrets(
            dir.path().to_path_buf(),
            omabot_store::Store::open_in_memory().unwrap(),
            |_| {},
            Some(secrets.clone()),
        );
        // Como en el servidor, perder la respuesta no cancela la tarea.
        let (reply_tx, reply_rx) = oneshot::channel();
        let first = tokio::spawn({
            let hub = hub.clone();
            let request = update(Some("primera-clave-ficticia"));
            async move {
                let reply = hub.handle(request).await.0;
                assert!(reply_tx.send(()).is_err());
                reply
            }
        });
        started_rx.await.unwrap();
        drop(reply_rx);
        for key in [Some("segunda-clave-ficticia"), None] {
            assert!(matches!(
                hub.handle(update(key)).await.0,
                Reply::Error {
                    code: ErrorCode::Conflict,
                    ..
                }
            ));
        }
        if !timeout {
            release_tx.send(()).unwrap();
        }
        let first = first.await.unwrap();
        if timeout {
            assert!(matches!(
                first,
                Reply::Error {
                    keyring_status: Some(KeyringStatus::Timeout),
                    ..
                }
            ));
        } else {
            assert!(matches!(first, Reply::Engine { .. }));
        }
        assert!(matches!(
            hub.handle(update(Some("segunda-clave-ficticia"))).await.0,
            Reply::Engine { .. }
        ));
        let reference = hub
            .db(|store| store.engine_config("openai"))
            .unwrap()
            .unwrap()
            .secret_ref
            .unwrap();
        assert_eq!(
            secrets.get(&reference).unwrap().as_deref(),
            Some("segunda-clave-ficticia")
        );
    }
}

#[tokio::test]
async fn key_save_confirmation_identifies_the_current_write() {
    let hub = Hub::for_tests();
    let save = |attempt_id| Request::SetEngineConfig {
        engine_id: "openai".into(),
        base_url: None,
        api_key: Some(omabot_proto::SecretString::new("clave-ficticia")),
        clear_api_key: false,
        attempt_id,
    };
    let attempt = Uuid::now_v7();
    let check = || Request::CheckEngineKeySave {
        engine_id: "openai".into(),
        attempt_id: attempt,
    };
    assert!(matches!(
        hub.handle(save(None)).await.0,
        Reply::Engine { .. }
    ));
    assert!(matches!(hub.handle(check()).await.0, Reply::Done));
    assert!(matches!(
        hub.handle(save(Some(attempt))).await.0,
        Reply::Engine { .. }
    ));
    for _ in 0..2 {
        assert!(matches!(
            hub.handle(check()).await.0,
            Reply::Engine { engine } if engine.has_api_key
        ));
    }
    assert!(matches!(
        hub.handle(save(None)).await.0,
        Reply::Engine { .. }
    ));
    assert!(matches!(hub.handle(check()).await.0, Reply::Done));
}

#[tokio::test]
async fn api_credentials_compare_the_implicit_default_without_connecting() {
    use omabot_proto::{ErrorCode, SecretString};

    let hub = Hub::for_tests();
    let save = |base_url: Option<&str>, key: Option<&str>| Request::SetEngineConfig {
        engine_id: "openai".into(),
        base_url: base_url.map(str::to_owned),
        api_key: key.map(SecretString::new),
        clear_api_key: false,
        attempt_id: None,
    };
    assert!(matches!(
        hub.handle(save(None, Some("clave-ficticia-original")))
            .await
            .0,
        Reply::Engine { .. }
    ));
    assert!(matches!(
        hub.handle(save(Some("HTTPS://API.OPENAI.COM:443/v1/"), None))
            .await
            .0,
        Reply::Engine { .. }
    ));
    assert!(matches!(
        hub.handle(save(Some("http://127.0.0.1:1234/v1"), None))
            .await
            .0,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));
    assert!(matches!(
        hub.handle(save(Some("https://api.openai.com/v1//."), None))
            .await
            .0,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));
    let saved = hub
        .db(|store| store.engine_config("openai"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.base_url.as_deref(), Some("https://api.openai.com/v1"));
    assert_eq!(
        hub.read_secret(saved.secret_ref).await.unwrap().as_deref(),
        Some("clave-ficticia-original")
    );
}

#[tokio::test]
async fn api_credentials_stay_with_their_saved_destination() {
    use omabot_proto::{ErrorCode, SecretString};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{header, path},
    };

    const OLD: &str = "clave-ficticia-original";
    const NEW: &str = "clave-ficticia-renovada";
    let a = MockServer::start().await;
    let b = MockServer::start().await;
    for (server, key) in [(&a, OLD), (&b, NEW)] {
        Mock::given(path("/v1/models"))
            .and(header("authorization", format!("Bearer {key}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "modelo"}, {"id": key}, {"id": "reflejo", "name": key}]
            })))
            .mount(server)
            .await;
    }
    let hub = Hub::for_tests();
    let aa = format!("{}/v1", a.uri());
    let bb = format!("{}/v1", b.uri());
    let save =
        |base_url: Option<&str>, key: Option<&str>, clear_api_key| Request::SetEngineConfig {
            engine_id: "ollama".into(),
            base_url: base_url.map(str::to_owned),
            api_key: key.map(SecretString::new),
            clear_api_key,
            attempt_id: None,
        };
    let probe = |base_url: Option<&str>, key: Option<&str>| Request::TestEngine {
        engine_id: "ollama".into(),
        base_url: base_url.map(str::to_owned),
        api_key: key.map(SecretString::new),
    };
    let ok = |reply| {
        let Reply::ConnectionTest { result } = reply else {
            panic!("se esperaba una prueba de conexión");
        };
        assert!(result.ok);
        assert_eq!(
            result
                .models
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["modelo"]
        );
    };
    let rejected = |reply| {
        let Reply::Error {
            code: ErrorCode::BadRequest,
            message,
            ..
        } = reply
        else {
            panic!("se esperaba un rechazo de credencial");
        };
        assert!(message.contains("clave de API nueva"));
        assert!(!message.contains(OLD));
    };

    // Dirección predeterminada implícita y la misma dirección escrita explícitamente.
    assert!(matches!(
        hub.handle(save(None, Some(OLD), false)).await.0,
        Reply::Engine { .. }
    ));
    assert!(matches!(
        hub.handle(save(Some("HTTP://LOCALHOST:11434/v1/"), None, false))
            .await
            .0,
        Reply::Engine { .. }
    ));
    rejected(hub.handle(save(Some(&bb), None, false)).await.0);
    rejected(hub.handle(probe(Some(&bb), Some(" "))).await.0);
    assert!(b.received_requests().await.unwrap().is_empty());

    assert!(matches!(
        hub.handle(save(Some(&aa), Some(OLD), false)).await.0,
        Reply::Engine { .. }
    ));
    rejected(hub.handle(save(None, None, false)).await.0);
    rejected(hub.handle(probe(Some(""), None)).await.0);
    rejected(hub.handle(save(Some(&bb), None, true)).await.0);
    let equivalent = format!("{aa}/");
    assert!(matches!(
        hub.handle(save(Some(&equivalent), None, false)).await.0,
        Reply::Engine { .. }
    ));
    ok(hub.handle(probe(Some(&equivalent), None)).await.0);

    let another_path = format!("{}/otra", a.uri());
    rejected(hub.handle(probe(Some(&another_path), None)).await.0);
    let ambiguous = format!("{aa}//.");
    for request in [
        save(Some(&ambiguous), None, false),
        probe(Some(&ambiguous), None),
    ] {
        assert!(matches!(
            hub.handle(request).await.0,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
    }
    let previous = hub.db(|s| s.engine_config("ollama")).unwrap().unwrap();
    let mut abandoned = None;
    let failed = hub
        .save_connection_credential(
            Some(SecretString::new(NEW)),
            "Ficticio".into(),
            |reference| {
                abandoned = reference.map(str::to_owned);
                Err::<((), _), _>((ErrorCode::Internal, "fallo ficticio al guardar".into()))
            },
        )
        .await;
    assert!(failed.is_err());
    assert!(hub.read_secret(abandoned).await.unwrap().is_none());
    let current = hub.db(|s| s.engine_config("ollama")).unwrap().unwrap();
    assert_eq!(current.base_url, previous.base_url);
    assert_eq!(current.secret_ref, previous.secret_ref);

    let reply = hub
        .handle(probe(Some("http://persona:valor-ficticio@127.0.0.1"), None))
        .await
        .0;
    let Reply::Error { message, .. } = reply else {
        panic!("URL no rechazada");
    };
    assert!(!message.contains("valor-ficticio"));
    ok(hub.handle(probe(None, None)).await.0);
    assert!(b.received_requests().await.unwrap().is_empty());
    ok(hub.handle(probe(Some(&bb), Some(NEW))).await.0);
    ok(hub.handle(probe(None, None)).await.0);
    assert!(matches!(
        hub.handle(save(Some(&bb), Some(NEW), false)).await.0,
        Reply::Engine { .. }
    ));
    ok(hub.handle(probe(None, None)).await.0);
    assert!(
        hub.read_secret(previous.secret_ref)
            .await
            .unwrap()
            .is_none()
    );
    let requests = b.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let expected = format!("Bearer {NEW}");
    assert!(
        requests
            .iter()
            .all(|r| r.headers["authorization"].to_str().ok() == Some(expected.as_str()))
    );
    assert!(
        a.received_requests()
            .await
            .unwrap()
            .iter()
            .all(|r| r.url.path() == "/v1/models")
    );
}

/// Motor de pruebas que apunta cada turno y responde `vale` (o falla con `error`).
struct Recorder {
    name: &'static str,
    effort: bool,
    error: Option<&'static str>,
    turns: Mutex<Vec<Turn>>,
}

impl Recorder {
    fn new(name: &'static str, effort: bool, error: Option<&'static str>) -> Arc<Self> {
        Arc::new(Self {
            name,
            effort,
            error,
            turns: Mutex::new(Vec::new()),
        })
    }

    fn turns(&self) -> Vec<Turn> {
        self.turns.lock().unwrap().clone()
    }
}

impl Engine for Recorder {
    fn name(&self) -> &'static str {
        self.name
    }

    fn supports_effort(&self) -> bool {
        self.effort
    }

    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        self.turns.lock().unwrap().push(turn);
        let error = self.error;
        Box::pin(async move {
            let (tx, stream) = EngineStream::channel();
            tokio::spawn(async move {
                let ev = match error {
                    Some(e) => EngineEvent::Error(e.into()),
                    None => EngineEvent::Done {
                        text: "vale".into(),
                        session_id: None,
                    },
                };
                let _ = tx.send(ev).await;
            });
            Ok(stream)
        })
    }
}

/// Manda `text` (con `effort`, si hay) al canal `channel` y espera a que acabe el turno.
async fn say_in(
    hub: &Arc<Hub>,
    channel: &str,
    text: &str,
    effort: Option<&str>,
) -> (TurnId, TurnStatus) {
    let (reply, after) = hub
        .handle(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: channel.into(),
            text: text.into(),
            attachments: vec![],
            mode: Default::default(),
            effort: effort.map(str::to_owned),
        })
        .await;
    let Reply::MessageAccepted { reply_id, .. } = reply else {
        panic!("{reply:?}")
    };
    let After::RunTurn(job) = after else {
        panic!("esperaba un turno")
    };
    hub.clone().run_turn(job).await;
    let (_, status) = hub
        .await_turn(reply_id, std::time::Duration::from_secs(5))
        .await
        .unwrap();
    (reply_id, status)
}

fn dm(bot: &Bot) -> String {
    bot.channel_id.unwrap().to_string()
}

const LEGACY_API_KEY: &str = "clave-ficticia-de-un-motor-antiguo";

#[tokio::test]
async fn short_known_api_key_is_never_published_as_a_model() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    let server = MockServer::start().await;
    const SHORT_KEY: &str = "z9q2p7";
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"model\":\"modelo-z9q2p7\",\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n"
            )))
        .expect(1)
        .mount(&server).await;
    let dir = Hub::test_tempdir("omabot-modelo-corto-");
    let store = omabot_store::Store::open(dir.path()).unwrap();
    let hub = Hub::for_tests_in(dir.path().to_path_buf(), store);
    let reference = super::secrets::new_reference();
    let key_ref = reference.clone();
    hub.with_secrets(move |secrets| secrets.set(&key_ref, "Ficticio", SHORT_KEY))
        .await
        .unwrap();
    hub.db(|store| {
        store.set_engine_config(&omabot_store::EngineConfig {
            engine_id: "openai-compat".into(),
            base_url: Some(format!("{}/v1/", server.uri())),
            secret_ref: Some(reference),
        })
    })
    .unwrap();
    let bot = hub
        .create_bot(BotSpec {
            engine: Some("openai-compat".into()),
            model: Some("modelo-ficticio".into()),
            ..BotSpec::new("Prueba")
        })
        .unwrap();
    let mut events = hub.subscribe();
    let (reply_id, status) = say_in(&hub, &dm(&bot), "Hola", None).await;
    assert!(matches!(status, TurnStatus::Done { .. }));
    assert_eq!(hub.safe_response_model(SHORT_KEY), None);
    let provider_model = "modelo-z9q2p7";
    assert_eq!(hub.redact(provider_model), provider_model);
    assert_eq!(hub.mask_live_secrets(provider_model), provider_model);
    assert_eq!(hub.safe_response_model(provider_model), None);
    let mut done = false;
    let mut delta = false;
    while let Ok(event) = events.try_recv() {
        match event {
            omabot_proto::Event::MessageDelta {
                message_id, model, ..
            } if message_id == reply_id => {
                assert_eq!(model, None);
                delta = true;
            }
            omabot_proto::Event::MessageDone {
                message_id, model, ..
            } if message_id == reply_id => {
                assert_eq!(model, None);
                done = true;
            }
            _ => {}
        }
    }
    assert!(done);
    assert!(delta, "el turno no emitió ningún fragmento");
    drop(hub);
    let reopened = omabot_store::Store::open(dir.path()).unwrap();
    let message = reopened.get_message(reply_id).unwrap().unwrap();
    assert_eq!(message.model, None);
    assert_eq!(message.engine.as_deref(), Some("openai-compat"));
}

#[tokio::test]
async fn short_secret_is_omitted_from_delta_after_usage() {
    struct UsageFirst;
    impl Engine for UsageFirst {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn start(&self, _turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
            Box::pin(async {
                let (tx, stream) = EngineStream::channel();
                tokio::spawn(async move {
                    let usage = omabot_engines::TurnUsage {
                        model: Some("modelo-z9q2p7".into()),
                        input_tokens: 1,
                        ..Default::default()
                    };
                    let _ = tx.send(EngineEvent::Usage(usage)).await;
                    let _ = tx.send(EngineEvent::Delta("Hola".into())).await;
                    let _ = tx
                        .send(EngineEvent::Done {
                            text: "Hola".into(),
                            session_id: None,
                        })
                        .await;
                });
                Ok(stream)
            })
        }
    }
    let hub = Hub::for_tests();
    hub.timeline.remember_secret("z9q2p7");
    let bot = hub.test_front();
    let channel = hub
        .db(|s| s.find_channel(&bot.channel_id.unwrap().to_string()))
        .unwrap()
        .unwrap();
    let turn = hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
    let prompt = Message {
        id: Uuid::now_v7(),
        channel_id: channel.id,
        author: Author::Human,
        text: "Hola".into(),
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms: now_ms(),
        attachments: vec![],
    };
    let engine: Arc<dyn Engine> = Arc::new(UsageFirst);
    let (_sender, mut cancel) = tokio::sync::watch::channel(false);
    let mut events = hub.subscribe();
    let result = hub
        .drive_engine(
            &bot,
            &channel,
            &prompt,
            turn,
            &mut cancel,
            Some(&engine),
            false,
            &mut false,
            None,
            None,
        )
        .await;
    assert!(matches!(result, Ok(ref text) if text == "Hola"));
    let mut saw_delta = false;
    while let Ok(event) = events.try_recv() {
        if let omabot_proto::Event::MessageDelta {
            message_id,
            model,
            delta,
            ..
        } = event
            && message_id == turn
        {
            assert_eq!(model, None);
            assert!(!delta.is_empty());
            saw_delta = true;
        }
    }
    assert!(saw_delta, "falta el fragmento posterior al uso");
    assert_eq!(
        hub.db(|s| s.get_message(turn)).unwrap().unwrap().model,
        None
    );
}

async fn turn_with_legacy_api_base(base_url: String) -> TurnStatus {
    let hub = Hub::for_tests();
    let reference = super::secrets::new_reference();
    let key_ref = reference.clone();
    hub.with_secrets(move |secrets| secrets.set(&key_ref, "Ficticio", LEGACY_API_KEY))
        .await
        .unwrap();
    hub.db(|store| {
        store.set_engine_config(&omabot_store::EngineConfig {
            engine_id: "openai-compat".into(),
            base_url: Some(base_url),
            secret_ref: Some(reference),
        })
    })
    .unwrap();
    let bot = hub
        .create_bot(BotSpec {
            engine: Some("openai-compat".into()),
            model: Some("modelo-ficticio".into()),
            ..BotSpec::new("Prueba")
        })
        .unwrap();
    say_in(&hub, &dm(&bot), "Hola", None).await.1
}

#[tokio::test]
async fn legacy_ambiguous_api_base_fails_the_turn_before_connecting() {
    let status = turn_with_legacy_api_base("http://127.0.0.1:1234/v1//.".into()).await;
    assert!(
        matches!(status, TurnStatus::Failed { error } if error.contains("separadores ambiguos"))
    );
}

#[tokio::test]
async fn legacy_api_turn_only_contacts_the_unambiguous_base() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{header, method, path},
    };

    let server = MockServer::start().await;
    let authorization = format!("Bearer {LEGACY_API_KEY}");
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", authorization.as_str()))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"},\"finish_reason\":\"stop\"}]}\n\n",
                    "data: [DONE]\n\n"
                )),
        )
        .expect(1)
        .mount(&server)
        .await;
    let rejected = turn_with_legacy_api_base(format!("{}/v1//.", server.uri())).await;
    assert!(
        matches!(rejected, TurnStatus::Failed { error } if error.contains("separadores ambiguos"))
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    let accepted = turn_with_legacy_api_base(format!("{}/v1/", server.uri())).await;
    assert!(matches!(accepted, TurnStatus::Done { text } if text == "Hola"));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/v1/chat/completions");
}

#[tokio::test]
async fn two_turns_share_the_system_prompt_byte_by_byte() {
    let hub = Hub::for_tests();
    let coordi = hub.test_front();
    let lumi = hub.test_bot("Lumi", &[]);
    // Con memoria (y su línea de uso, #376): también es parte del prefijo estable.
    std::fs::write(
        hub.identity
            .bot_dir(coordi.id)
            .join(omabot_proto::BOT_FILE_MEMORY),
        "- [2026-12-01 · persona] Prefiere el té.\n",
    )
    .unwrap();
    let rec = Recorder::new("fake", true, None);
    lock(&hub.engines).insert(coordi.id, rec.clone());
    let general = hub
        .db(|s| s.find_channel(DEFAULT_CHANNEL))
        .unwrap()
        .unwrap();
    let (_, first) = say_in(&hub, DEFAULT_CHANNEL, "hola", None).await;
    assert!(matches!(first, TurnStatus::Done { .. }), "{first:?}");
    // Entre medias habla otro bot: el segundo turno lo ve en la conversación reciente.
    let other = Message {
        id: Uuid::now_v7(),
        channel_id: general.id,
        author: Author::Bot { bot_id: lumi.id },
        text: "He revisado el informe".into(),
        client_id: None,
        engine: None,
        model: None,
        notice_for: None,
        recipient_bot_id: None,
        in_reply_to: None,
        replies_to: None,
        created_at_ms: now_ms(),
        attachments: vec![],
    };
    hub.db(|s| s.insert_message(&other)).unwrap();
    say_in(&hub, DEFAULT_CHANNEL, "¿y ahora?", None).await;
    let turns = rec.turns();
    assert_eq!(turns.len(), 2);
    let (a, b) = (&turns[0], &turns[1]);
    // El prefijo estable (#368): el prompt de sistema es el mismo, byte a byte.
    assert_eq!(a.system_prompt, b.system_prompt);
    let system = a.system_prompt.as_deref().unwrap();
    assert!(system.contains("[Uso: 1 entrada"), "{system}");
    assert!(system.contains("Prefiere el té"), "{system}");
    assert!(!system.contains("He revisado el informe"), "{system}");
    assert!(!system.contains("# Conversación reciente"), "{system}");
    // Lo que cambia va al final del mensaje, antes del reloj.
    assert!(
        !a.prompt.contains("# Conversación reciente"),
        "{}",
        a.prompt
    );
    let at_msg = b.prompt.find("¿y ahora?").unwrap();
    let at_ctx = b
        .prompt
        .find(omabot_engines::clock::TURN_CONTEXT_MARKER)
        .unwrap();
    let at_recent = b
        .prompt
        .find("**Lumi (bot)**: He revisado el informe")
        .unwrap();
    let at_clock = b.prompt.find("[omaBOT · ahora: ").unwrap();
    assert!(
        at_msg < at_ctx && at_ctx < at_recent && at_recent < at_clock,
        "{}",
        b.prompt
    );
}

#[tokio::test]
async fn effort_comes_from_the_message_or_the_bot_and_is_ignored_with_a_notice() {
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Pixel", &[]);
    let rec = Recorder::new("fake", true, None);
    lock(&hub.engines).insert(bot.id, rec.clone());
    say_in(&hub, &dm(&bot), "sin esfuerzo", None).await;
    say_in(&hub, &dm(&bot), "con esfuerzo", Some("max")).await;
    // Un nivel que no existe se rechaza al enviar.
    let (reply, _) = hub
        .handle(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: dm(&bot),
            text: "x".into(),
            attachments: vec![],
            mode: Default::default(),
            effort: Some("turbo".into()),
        })
        .await;
    assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
    // El del bot, en su ficha (y en su configuración versionada).
    let Reply::Bot { bot: updated } = hub
        .handle(Request::UpdateBot {
            id: bot.id,
            spec: BotSpec {
                effort: Some("high".into()),
                ..BotSpec::from(&bot)
            },
        })
        .await
        .0
    else {
        panic!("esperaba el bot")
    };
    assert_eq!(updated.effort.as_deref(), Some("high"));
    lock(&hub.engines).insert(bot.id, rec.clone());
    say_in(&hub, &dm(&bot), "del bot", None).await;
    say_in(&hub, &dm(&bot), "del mensaje", Some("low")).await;
    let efforts: Vec<Option<String>> = rec.turns().into_iter().map(|t| t.effort).collect();
    assert_eq!(
        efforts,
        [
            None,
            Some("max".into()),
            Some("high".into()),
            Some("low".into())
        ]
    );
    let version = hub.dbx(|s| s.latest_bot_version(bot.id)).unwrap().unwrap();
    assert_eq!(version.config.effort.as_deref(), Some("high"));

    // Un motor que no lo admite no lo recibe, y el turno lo dice.
    let deaf = Recorder::new("acp", false, None);
    lock(&hub.engines).insert(bot.id, deaf.clone());
    let mut events = hub.subscribe();
    say_in(&hub, &dm(&bot), "otra vez", None).await;
    assert_eq!(deaf.turns()[0].effort, None);
    let mut notice = None;
    while let Ok(ev) = events.try_recv() {
        if let omabot_proto::Event::ToolActivity { tool, detail, .. } = ev
            && tool == super::EFFORT_IGNORED_TOOL
        {
            notice = Some(detail);
        }
    }
    let notice = notice.expect("aviso de esfuerzo ignorado");
    assert!(
        notice.contains("acp") && notice.contains("high"),
        "{notice}"
    );
}

#[tokio::test]
async fn a_lost_session_ends_as_signed_out_with_the_login_command() {
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Pixel", &[]);
    let rec = Recorder::new("claude", true, Some("Not logged in · Please run /login"));
    lock(&hub.engines).insert(bot.id, rec);
    let (_, status) = say_in(&hub, &dm(&bot), "hola", None).await;
    let TurnStatus::SignedOut { engine, error } = &status else {
        panic!("{status:?}")
    };
    assert_eq!(engine, "claude");
    assert!(error.contains("`claude auth login`"), "{error}");
    assert!(error.contains("No es un fallo del bot"), "{error}");
    // En la bandeja, como sesión perdida (no como un error cualquiera del bot).
    let (items, _) = hub.attention().unwrap();
    let item = items
        .iter()
        .find(|i| i.bot_id == Some(bot.id))
        .expect("elemento en la bandeja");
    assert_eq!(item.kind, AttentionKind::SignedOut);
    assert!(
        item.title.contains("ha perdido la sesión"),
        "{}",
        item.title
    );
    assert!(
        item.detail
            .as_deref()
            .unwrap_or_default()
            .contains("claude auth login"),
        "{item:?}"
    );
    // Con el motor falso (sin orden conocida), igual pero con la indicación general.
    lock(&hub.engines).remove(&bot.id);
    let (_, status) = say_in(&hub, &dm(&bot), "/sesion-perdida", None).await;
    let TurnStatus::SignedOut { error, .. } = &status else {
        panic!("{status:?}")
    };
    assert!(
        error.contains("vuelve a iniciarla en la CLI del motor"),
        "{error}"
    );
}

#[tokio::test]
async fn new_bots_isolate_their_cli_config_and_old_ones_can_keep_it() {
    let hub = Hub::for_tests();
    let isolated = hub.test_bot("Aislado", &[]);
    assert!(!isolated.personal_config);
    let home = hub
        .engine_home(&isolated, omabot_engines::ENGINE_CLAUDE)
        .unwrap()
        .expect("carpeta aislada");
    assert!(home.is_dir());
    assert!(home.starts_with(hub.config.data_dir.join(super::ENGINE_HOMES_DIR)));
    assert!(!home.join("CLAUDE.md").exists());
    // Los motores sin configuración personal que aislar no cambian.
    assert_eq!(hub.engine_home(&isolated, "ollama").unwrap(), None);
    // Encenderla en la ficha: sin carpeta propia y sin las sesiones de antes.
    let ch = hub.db(|s| s.find_channel(&dm(&isolated))).unwrap().unwrap();
    hub.db(|s| s.set_engine_session(isolated.id, ch.id, "claude", "vieja"))
        .unwrap();
    let Reply::Bot { bot: personal } = hub
        .handle(Request::UpdateBot {
            id: isolated.id,
            spec: BotSpec {
                personal_config: Some(true),
                ..BotSpec::from(&isolated)
            },
        })
        .await
        .0
    else {
        panic!("esperaba el bot")
    };
    assert!(personal.personal_config);
    assert_eq!(hub.engine_home(&personal, "claude").unwrap(), None);
    assert_eq!(
        hub.db(|s| s.engine_session(isolated.id, ch.id, "claude"))
            .unwrap(),
        None
    );
    // Queda en la configuración versionada, y es un cambio delicado.
    let version = hub
        .dbx(|s| s.latest_bot_version(isolated.id))
        .unwrap()
        .unwrap();
    assert_eq!(version.config.personal_config, Some(true));
    let versions = hub.dbx(|s| s.list_bot_versions(isolated.id, 10)).unwrap();
    let changes = omabot_proto::diff_configs(&versions[1].config, &versions[0].config);
    let change = changes
        .iter()
        .find(|c| c.field == omabot_proto::ConfigField::PersonalConfig)
        .expect("cambio de configuración personal");
    assert!(change.sensitive);
}

/// El `claude` del bot aislado corre con su carpeta: sin el `CLAUDE.md` de la persona.
#[cfg(unix)]
#[tokio::test]
async fn an_isolated_claude_runs_with_its_own_config_dir() {
    let tmp = Hub::test_tempdir("omabot-aislado-");
    let dir = tmp.path();
    let script = dir.join("claude");
    // Responde con su carpeta de configuración y si en ella hay un CLAUDE.md.
    let body = "#!/bin/sh\nhead -n 1 >/dev/null\n\
         if [ -e \"$CLAUDE_CONFIG_DIR/CLAUDE.md\" ]; then m=con; else m=sin; fi\n\
         echo \"{\\\"type\\\":\\\"result\\\",\\\"subtype\\\":\\\"success\\\",\\\"is_error\\\":false,\\\"result\\\":\\\"$CLAUDE_CONFIG_DIR $m\\\",\\\"session_id\\\":\\\"s1\\\"}\"\n";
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
    let hub = Hub::for_tests_with(|c| {
        c.claude.program = script.clone();
    });
    let bot = hub
        .create_bot(BotSpec {
            engine: Some("claude".into()),
            ..BotSpec::new("Aislado")
        })
        .unwrap();
    let (_, status) = say_in(&hub, &dm(&bot), "hola", None).await;
    let TurnStatus::Done { text } = status else {
        panic!("{status:?}")
    };
    let home = hub.engine_home(&bot, "claude").unwrap().unwrap();
    assert_eq!(text, format!("{} sin", home.display()));
}
