//! Contrato HTTP de Chat Completions, con un daemon temporal y motor falso.
mod support;

use std::time::Duration;

use omabot_proto::{
    Event, PermissionEffect, PermissionRule, Reply, Request, TimelineItem, TurnOrigin, UsageBudget,
    UsageRange,
};
use reqwest::{Client as Http, RequestBuilder, Response, StatusCode};
use serde_json::{Value, json};
use support::{Client, FakeForges, TempDir, TestDaemon};

struct Api {
    http: Http,
    base: String,
    token: String,
}

impl Api {
    async fn start(client: &mut Client) -> Self {
        let Reply::OpenAiApiStatus { status } = client
            .request(Request::OpenAiApiConfigure {
                enabled: true,
                port: Some(0),
            })
            .await
        else {
            panic!("configurar API local");
        };
        let base = status.base_url.unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        assert!(base.ends_with("/v1"));
        let Reply::OpenAiApiToken { token } = client.request(Request::OpenAiApiToken).await else {
            panic!("leer credencial de la API local");
        };
        assert_eq!(token.expose().len(), 50);
        Self {
            http: Http::builder()
                .no_proxy()
                .timeout(support::TIMEOUT)
                .build()
                .unwrap(),
            base,
            token: token.expose().to_owned(),
        }
    }

    fn chat(&self, model: &str, text: &str, stream: bool) -> RequestBuilder {
        self.http
            .post(format!("{}/chat/completions", self.base))
            .bearer_auth(&self.token)
            .json(&json!({
                "model": model,
                "messages": [{"role": "user", "content": text}],
                "stream": stream,
            }))
    }

    async fn answer(&self, model: &str, prompt: &str) -> Value {
        self.chat(model, prompt, false)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn disabled_by_default_and_lifecycle_persists_without_storing_the_token_in_sqlite() {
    let dir = TempDir::new("api-ciclo");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        client.request(Request::OpenAiApiStatus).await,
        Reply::OpenAiApiStatus { status } if !status.enabled && status.base_url.is_none()
    ));
    assert!(matches!(
        client.request(Request::OpenAiApiToken).await,
        Reply::Error { .. }
    ));
    let api = Api::start(&mut client).await;
    let db = omabot_store::Store::open(&daemon.cfg.data_dir).unwrap();
    let stored = db.get_setting("openai_api").unwrap().unwrap();
    assert!(!stored.contains(&api.token));
    assert!(stored.contains("secret_ref"));
    drop(db);
    drop(client);
    daemon.stop().await;
    assert!(
        api.http
            .get(format!("{}/models", api.base))
            .send()
            .await
            .is_err()
    );

    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let restored = tokio::time::timeout(support::TIMEOUT, async {
        loop {
            let Reply::OpenAiApiStatus { status } = client.request(Request::OpenAiApiStatus).await
            else {
                panic!("leer estado de la API");
            };
            assert!(status.enabled);
            if let Some(base) = status.base_url {
                break base;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // Llavero en memoria: desaparece al reiniciar. En producción se relee el llavero.
    let Reply::OpenAiApiToken { token } = client.request(Request::OpenAiApiToken).await else {
        panic!("leer credencial restaurada");
    };
    assert!(token.expose() != api.token);
    let response = api
        .http
        .get(format!("{restored}/models"))
        .bearer_auth(&api.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    assert!(matches!(
        client.request(Request::OpenAiApiConfigure { enabled: false, port: None }).await,
        Reply::OpenAiApiStatus { status } if !status.enabled && status.base_url.is_none()
    ));
    assert!(
        api.http
            .get(format!("{restored}/models"))
            .send()
            .await
            .is_err()
    );
    daemon.stop().await;
}

#[tokio::test]
async fn openai_chat_client_talks_to_coordi_by_name_or_id_and_requires_bearer_auth() {
    let dir = TempDir::new("api-cliente");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let api = Api::start(&mut client).await;

    let models = format!("{}/models", api.base);
    let request = json!({"model":"Coordi","messages":[{"role":"user","content":"hola"}]});
    for response in [
        api.http.get(&models).send().await.unwrap(),
        api.http
            .get(&models)
            .bearer_auth("token-equivocado")
            .send()
            .await
            .unwrap(),
        api.http
            .post(format!("{}/chat/completions", api.base))
            .json(&request)
            .send()
            .await
            .unwrap(),
    ] {
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["type"],
            "authentication_error"
        );
    }
    let list: Value = api
        .http
        .get(&models)
        .bearer_auth(&api.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["object"], "list");
    assert_eq!(list["data"][0]["id"], "Coordi");
    let Reply::Bots { bots } = client.request(Request::ListBots).await else {
        panic!("listar bots");
    };
    let coordi = bots.into_iter().find(|bot| bot.name == "Coordi").unwrap();
    let reply = api.answer("Coordi", "/say Hola desde HTTP").await;
    assert_eq!(reply["object"], "chat.completion");
    assert_eq!(reply["model"], "Coordi");
    assert_eq!(reply["choices"][0]["message"]["role"], "assistant");
    assert_eq!(reply["choices"][0]["message"]["content"], "Hola desde HTTP");
    assert_eq!(reply["choices"][0]["finish_reason"], "stop");
    let id = coordi.id.to_string();
    assert_eq!(
        api.answer(&id, "/say También por identificador").await["choices"][0]["message"]["content"],
        "También por identificador"
    );
    assert_eq!(
        api.chat("No existe", "hola", false)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        api.chat("Coordi", &"x".repeat(300 * 1024), false)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );

    let Reply::Timeline { entries, .. } = client
        .request(Request::BotTimeline {
            bot_id: coordi.id,
            limit: None,
            before: None,
        })
        .await
    else {
        panic!("leer línea de tiempo de Coordi");
    };
    assert!(entries.iter().any(|entry| matches!(
        entry.item,
        TimelineItem::Message {
            origin: Some(TurnOrigin::Api),
            ..
        }
    )));
    daemon.stop().await;
}

async fn data_until(response: &mut Response, needle: &str) -> String {
    let mut bytes = Vec::new();
    tokio::time::timeout(support::TIMEOUT, async {
        loop {
            bytes.extend_from_slice(&response.chunk().await.unwrap().expect("flujo SSE abierto"));
            let text = String::from_utf8_lossy(&bytes);
            if text.contains(needle) {
                return text.into_owned();
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn sse_reports_live_deltas_and_a_successful_stream_has_openai_framing() {
    let dir = TempDir::new("api-sse");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let api = Api::start(&mut client).await;
    let streamed = api
        .chat("Coordi", "/say respuesta con trozos", true)
        .send()
        .await
        .unwrap();
    assert_eq!(streamed.status(), StatusCode::OK);
    assert!(
        streamed.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let body = streamed.text().await.unwrap();
    let mut text = String::new();
    let mut frames = body
        .split("\n\n")
        .filter_map(|line| line.strip_prefix("data: "));
    let first: Value = serde_json::from_str(frames.next().unwrap()).unwrap();
    assert_eq!(first["object"], "chat.completion.chunk");
    assert_eq!(first["choices"][0]["delta"]["role"], "assistant");
    let mut finished = false;
    for frame in frames.by_ref() {
        if frame == "[DONE]" {
            finished = true;
            break;
        }
        let chunk: Value = serde_json::from_str(frame).unwrap();
        assert_eq!(chunk["id"], first["id"]);
        if let Some(delta) = chunk["choices"][0]["delta"]["content"].as_str() {
            text.push_str(delta);
        } else {
            assert_eq!(chunk["choices"][0]["finish_reason"], "stop");
        }
    }
    assert!(finished && frames.next().is_none());
    assert_eq!(text, "respuesta con trozos");

    // La credencial HTTP empieza por «o» y el filtro del motor puede retener esa letra.
    // Al recibir «trabajand», el filtro SSE también puede retener «d», por ejemplo por
    // un token MCP aleatorio. Fuerza ese caso con un valor conocido que empiece por «d».
    support::save_plugin_with(
        &mut client,
        "Forja ficticia",
        None,
        "dato-ficticio-de-prueba",
    )
    .await;
    let mut streamed = api
        .chat("Coordi", "/espera-sordo 60", true)
        .send()
        .await
        .unwrap();
    assert!(
        !data_until(&mut streamed, "trabajan")
            .await
            .contains("[DONE]")
    );
    // La primera parte llega antes de que el motor termine. Cancelar se hace por el
    // canal de control, nunca por HTTP.
    client
        .request(Request::Stop {
            all: true,
            bot_id: None,
        })
        .await;
    let rest = streamed.text().await.unwrap();
    assert!(rest.contains("server_error") && !rest.contains("[DONE]"));
    daemon.stop().await;
}

#[tokio::test]
async fn live_turns_keep_their_permits_after_http_disconnect() {
    let dir = TempDir::new("api-simultanea");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut client = Client::connect(&daemon.cfg).await;
    let api = Api::start(&mut client).await;
    let mut responses = Vec::new();
    for _ in 0..4 {
        let response = api
            .chat("Coordi", "/espera-sordo 60", true)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        responses.push(response);
    }
    assert_eq!(
        api.chat("Coordi", "sobra", false)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    drop(responses);
    assert_eq!(
        api.chat("Coordi", "sobra", true)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    daemon.stop().await;
}

#[tokio::test]
async fn api_turns_keep_the_budget_and_cannot_use_an_allow_rule_to_skip_approval() {
    let dir = TempDir::new("api-permiso");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |cfg| {
        cfg.unattended.strict = true;
    });
    let mut client = Client::connect(&daemon.cfg).await;
    let bot = client.create_bot("Prueba", &[]).await;
    assert!(matches!(
        client
            .request(Request::SetPermissionRules {
                bot_id: bot.id,
                rules: vec![PermissionRule::parse(PermissionEffect::Allow, "Bash(make*)").unwrap()],
            })
            .await,
        Reply::PermissionRules { .. }
    ));
    let api = Api::start(&mut client).await;
    let reply = api
        .answer(&bot.name, r#"/permiso Bash {"command":"make limpieza"}"#)
        .await;
    assert!(
        reply["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains("Permiso para Bash: deny")
    );
    let Reply::Questions { questions } =
        client.request(Request::ListQuestions { all: false }).await
    else {
        panic!("listar preguntas");
    };
    assert!(questions.iter().any(|q| q.bot_id == bot.id
        && q.origin == Some(TurnOrigin::Api)
        && q.approval.is_some()
        && !q.grantable));

    client.request(Request::Subscribe { after_seq: None }).await;
    api.answer(&bot.name, "/uso 200 100 0.25").await;
    client
        .wait_event(|e| matches!(e, Event::UsageRecorded { usage } if usage.bot_id == bot.id))
        .await;
    assert!(matches!(
        client
            .request(Request::SetUsageBudgets {
                budgets: vec![UsageBudget {
                    bot_id: Some(bot.id),
                    engine: None,
                    window: UsageRange::Day,
                    max_tokens: Some(100),
                    max_cost_micros: None,
                }]
            })
            .await,
        Reply::UsageBudgets { .. }
    ));
    assert_eq!(
        api.chat(&bot.name, "/say No se ejecuta", false)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_GATEWAY
    );
    client
        .wait_event(|e| {
            matches!(e, Event::Error { message, bot_id: Some(id), .. }
        if *id == bot.id && message.contains("Agotado el límite"))
        })
        .await;
    daemon.stop().await;
}
