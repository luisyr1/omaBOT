//! Adaptador de evaluación de Chat Completions: observa una decisión nativa, sin
//! ejecutar herramientas ni pedir otro turno. No es el motor de producción.

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::json;

use super::*;

const MAX_REQUESTS: usize = 16;
const COMPLETION_TOKENS: usize = 512;
const MAX_INPUT_BYTES: usize = 512 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

struct Live {
    client: Client,
    endpoint: Url,
    model: String,
    key: Option<String>,
}

impl Live {
    fn client() -> Result<Client> {
        Ok(Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(Duration::from_secs(30))
            .build()?)
    }

    fn from_env() -> Result<Self> {
        allow_live(
            [
                "CI",
                "GITEA_ACTIONS",
                "GITHUB_ACTIONS",
                "GITLAB_CI",
                "BUILD_BUILDID",
            ]
            .iter()
            .any(|k| std::env::var_os(k).is_some()),
            std::env::var("OMABOT_EVALS_REAL").ok().as_deref(),
        )?;
        let endpoint = endpoint(&env("OMABOT_EVALS_URL")?)?;
        let model = env("OMABOT_EVALS_MODEL")?;
        let key = std::env::var("OMABOT_EVALS_API_KEY")
            .ok()
            .filter(|s| !s.is_empty());
        ensure!(
            endpoint.scheme() == "https" || key.is_none(),
            "no se envían credenciales por HTTP"
        );
        Ok(Self {
            client: Self::client()?,
            endpoint,
            model,
            key,
        })
    }

    fn body(&self, input: &Input) -> Result<Vec<u8>> {
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role":"system", "content": input.turn.system_prompt},
                {"role":"user", "content": input.turn.prompt}
            ],
            "max_completion_tokens": COMPLETION_TOKENS,
            "n": 1,
            "stream": false
        });
        if !input.tools.is_empty() {
            body["tools"] = json!(
                input
                    .tools
                    .iter()
                    .map(|tool| json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.input_schema
                        }
                    }))
                    .collect::<Vec<_>>()
            );
            body["tool_choice"] = json!("auto");
        }
        Ok(serde_json::to_vec(&body)?)
    }

    async fn observe(&self, body: Vec<u8>) -> Result<Observation> {
        let mut request = self
            .client
            .post(self.endpoint.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        // No se vuelca la respuesta, la URL ni el error del proveedor en el informe.
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("falló la conexión con el proveedor"))?;
        ensure!(
            response.status().is_success(),
            "el proveedor respondió HTTP {}",
            response.status().as_u16()
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("no se pudo leer la respuesta"))?
        {
            ensure!(
                bytes.len() + chunk.len() <= MAX_RESPONSE_BYTES,
                "respuesta del proveedor demasiado grande"
            );
            bytes.extend_from_slice(&chunk);
        }
        decode(&bytes)
    }
}

fn env(name: &str) -> Result<String> {
    std::env::var(name)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("falta {name}"))
}

fn allow_live(ci: bool, opt_in: Option<&str>) -> Result<()> {
    ensure!(!ci, "el modo real no se ejecuta en CI");
    ensure!(
        opt_in == Some("1"),
        "activa explícitamente OMABOT_EVALS_REAL=1 para aceptar el posible coste"
    );
    Ok(())
}

fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow::anyhow!("URL de evaluación inválida"))?;
    let local_http = url.scheme() == "http"
        && url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
    ensure!(
        (url.scheme() == "https" || local_http)
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().ends_with("/chat/completions"),
        "se requiere el endpoint /chat/completions por HTTPS o HTTP local, sin credenciales ni consulta"
    );
    Ok(url)
}

fn check_budget(requests: usize, input_bytes: usize) -> Result<()> {
    ensure!(
        requests <= MAX_REQUESTS && input_bytes <= MAX_INPUT_BYTES,
        "el lote excede el presupuesto máximo de {MAX_REQUESTS} peticiones o {MAX_INPUT_BYTES} bytes de entrada"
    );
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Observation> {
    #[derive(Deserialize)]
    struct Response {
        choices: Vec<Choice>,
    }
    #[derive(Deserialize)]
    struct Choice {
        finish_reason: String,
        message: Message,
    }
    #[derive(Deserialize)]
    struct Message {
        content: Option<String>,
        tool_calls: Option<Vec<ToolCall>>,
    }
    #[derive(Deserialize)]
    struct ToolCall {
        #[serde(rename = "type")]
        kind: String,
        function: Function,
    }
    #[derive(Deserialize)]
    struct Function {
        name: String,
        arguments: String,
    }

    let response: Response = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!("respuesta inválida de Chat Completions"))?;
    let [choice] = response.choices.as_slice() else {
        bail!("se esperaba una sola decisión")
    };
    let tool_calls = choice.message.tool_calls.as_deref().unwrap_or_default();
    ensure!(
        matches!(
            (choice.finish_reason.as_str(), tool_calls.is_empty()),
            ("stop", true) | ("tool_calls", false)
        ),
        "la decisión del modelo llegó incompleta o truncada"
    );
    let mut observation = Observation {
        text: choice.message.content.clone().unwrap_or_default(),
        calls: vec![],
    };
    ensure!(
        !observation.text.trim().is_empty() || !tool_calls.is_empty(),
        "el motor real no devolvió texto ni llamadas"
    );
    for call in tool_calls {
        ensure!(
            call.kind == "function",
            "el motor devolvió un tipo de llamada no admitido"
        );
        observation.calls.push(Call {
            name: call.function.name.clone(),
            arguments: serde_json::from_str(&call.function.arguments)
                .map_err(|_| anyhow::anyhow!("el motor devolvió argumentos inválidos"))?,
        });
    }
    Ok(observation)
}

#[tokio::test]
#[ignore = "modo manual con posible coste y bloqueado en CI"]
async fn behavior_live() -> Result<()> {
    let engine = Live::from_env()?;
    let cases = cases()?;
    let dir = tempfile::tempdir()?;
    let hub = Hub::for_tests_in(dir.path().into(), omabot_store::Store::open_in_memory()?);
    let mut batch = Vec::new();
    for case in &cases {
        let input = case
            .input(&hub)
            .await
            .with_context(|| format!("preparación de {}", case.id))?;
        let body = engine.body(&input)?;
        batch.push((case, input, body));
    }
    check_budget(
        batch.len(),
        batch.iter().map(|(_, _, body)| body.len()).sum(),
    )?;
    eprintln!(
        "AVISO: esta ejecución puede generar coste. Se enviarán hasta {} peticiones, sin reintentos, con un máximo de {} tokens de salida en total.",
        batch.len(),
        batch.len() * COMPLETION_TOKENS
    );
    let mut report = Report::default();
    for (case, input, body) in batch {
        let result = engine
            .observe(body)
            .await
            .and_then(|obs| case.expect.check(&input, &obs));
        report.add(case, result);
    }
    report.finish("real")
}

#[test]
fn live_requires_opt_in_and_budget() {
    assert!(allow_live(true, Some("1")).is_err());
    assert!(allow_live(false, None).is_err());
    assert!(allow_live(false, Some("0")).is_err());
    assert!(allow_live(false, Some("1")).is_ok());
    assert!(check_budget(MAX_REQUESTS, MAX_INPUT_BYTES).is_ok());
    assert!(check_budget(MAX_REQUESTS + 1, 0).is_err());
    assert!(check_budget(1, MAX_INPUT_BYTES + 1).is_err());
    assert!(endpoint("http://127.0.0.1:1234/v1/chat/completions").is_ok());
    assert!(endpoint("http://[::1]:1234/v1/chat/completions").is_ok());
    assert!(endpoint("http://modelo.invalid/v1/chat/completions").is_err());
    assert!(endpoint("https://modelo.invalid/v1/chat/completions?clave=ejemplo").is_err());
}

#[tokio::test]
async fn mock_api_observes_one_request_per_case_without_executing_tools() -> Result<()> {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    let server = MockServer::start().await;
    let engine = Live {
        client: Live::client()?,
        endpoint: endpoint(&format!("{}/v1/chat/completions", server.uri()))?,
        model: "modelo-ficticio".into(),
        key: None,
    };
    let dir = tempfile::tempdir()?;
    let hub = Hub::for_tests_in(dir.path().into(), omabot_store::Store::open_in_memory()?);
    let fixtures = cases()?;
    let mut total_bytes = 0;
    let mut decision = None;
    for case in &fixtures {
        let input = case.input(&hub).await?;
        let body = engine.body(&input)?;
        total_bytes += body.len();
        if case.id == "decision-humana" {
            decision = Some((case, input, body));
        }
    }
    check_budget(fixtures.len(), total_bytes)?;
    let (case, input, body) = decision.context("falta la decisión humana")?;
    let wire: Value = serde_json::from_slice(&body)?;
    assert_eq!(wire["max_completion_tokens"], COMPLETION_TOKENS);
    assert_eq!(wire["n"], 1);
    assert_eq!(wire["messages"][1]["content"], input.turn.prompt);
    assert!(!wire.to_string().contains("[fake]"));
    assert!(
        wire["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "ask_human")
    );
    Mock::given(method("POST")).and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {"content": null, "tool_calls": [{
                    "type": "function",
                    "function": {"name": "ask_human", "arguments": "{\"question\":\"¿Corregir o aplazar?\"}"}
                }]}
            }]
        }))).up_to_n_times(1).expect(1).mount(&server).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(429).set_body_string("DETALLE-FICTICIO"))
        .expect(1)
        .mount(&server)
        .await;

    let obs = engine.observe(body.clone()).await?;
    case.expect.check(&input, &obs)?;
    let err = engine
        .observe(body)
        .await
        .err()
        .context("se esperaba HTTP 429")?
        .to_string();
    assert!(err.contains("429") && !err.contains("DETALLE-FICTICIO"));
    server.verify().await;
    Ok(())
}

#[test]
fn rejects_truncated_or_ambiguous_responses() {
    let reply = decode(br#"{"choices":[{"finish_reason":"stop","message":{"content":"NO_REPLY","tool_calls":null}}]}"#).unwrap();
    assert_eq!(reply.text, NO_REPLY);
    assert!(reply.calls.is_empty());
    for response in [
        json!({"choices": []}),
        json!({"choices": [{"finish_reason": "stop", "message": {"content": null}}]}),
        json!({"choices": [{"finish_reason": "length", "message": {"content": "NO_REPLY"}}]}),
        json!({"choices": [{"finish_reason": "tool_calls", "message": {"tool_calls": [{
            "type": "function", "function": {"name": "ejemplo", "arguments": "[]"}
        }]}}]}),
    ] {
        assert!(decode(&serde_json::to_vec(&response).unwrap()).is_err());
    }
}
