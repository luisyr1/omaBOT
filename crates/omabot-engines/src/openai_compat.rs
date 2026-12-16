//! Motor de Chat Completions compatible con OpenAI, con streaming SSE.
//!
//! Adjuntos: las imágenes con visión van en el mensaje del turno como partes `image_url` con
//! una URL `data:` en base64; si la API rechaza la petición (p. ej. un modelo sin visión),
//! se repite una vez solo con texto. El resto de adjuntos, y el historial de la sesión, van
//! en texto: ruta y, si son textos pequeños, su contenido.
//!
//! Límites (#39): los turnos simultáneos se limitan por identificador de motor
//! (`OMABOT_ENGINE_MAX_CONCURRENT`, de 1 a 64, cuatro por defecto, leído al arrancar). Un 429
//! de frecuencia se reintenta con espera exponencial y respetando `Retry-After` (ver
//! `retry.rs`); una cuota agotada termina el turno con [`EngineEvent::UsageLimited`].

#[cfg(test)]
mod limites_tests;
mod retry;

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{
    Client, Url,
    header::{ACCEPT, AUTHORIZATION, HeaderValue},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc};

use crate::{
    BoxFuture, ENGINE_OPENAI_COMPAT, Engine, EngineError, EngineEvent, EngineStream, Turn,
};

/// Credencial que se suministra en memoria y se oculta en `Debug`.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([oculto])")
    }
}

#[derive(Clone, Serialize)]
struct Message {
    role: &'static str,
    /// Texto o, en el mensaje con imágenes, una lista de partes.
    content: Value,
}

type Session = Arc<AsyncMutex<Vec<Message>>>;

pub struct OpenAiCompatEngine {
    id: &'static str,
    client: Client,
    endpoint: Url,
    model: String,
    authorization: Option<HeaderValue>,
    sessions: Mutex<HashMap<String, Session>>,
    semaforo: Arc<Semaphore>,
}

impl fmt::Debug for OpenAiCompatEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatEngine")
            .field("id", &self.id)
            .field("has_api_key", &self.authorization.is_some())
            .finish_non_exhaustive()
    }
}

impl OpenAiCompatEngine {
    /// `base_url` incluye el prefijo de la API, normalmente `/v1`.
    pub fn new(
        base_url: &str,
        model: impl Into<String>,
        api_key: Option<Secret>,
    ) -> Result<Self, EngineError> {
        Self::with_id(ENGINE_OPENAI_COMPAT, base_url, model.into(), api_key)
    }

    pub(crate) fn with_id(
        id: &'static str,
        base_url: &str,
        model: String,
        api_key: Option<Secret>,
    ) -> Result<Self, EngineError> {
        let endpoint = Url::parse(base_url)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
            .and_then(|mut url| {
                url.path_segments_mut()
                    .ok()?
                    .pop_if_empty()
                    .extend(["chat", "completions"]);
                Some(url)
            })
            .ok_or_else(|| {
                EngineError::InvalidConfig(
                    "base_url debe ser HTTP(S) sin credenciales, consulta ni fragmento".into(),
                )
            })?;
        if model.trim().is_empty() {
            return Err(EngineError::InvalidConfig(
                "falta el modelo de la API".into(),
            ));
        }
        let authorization = api_key
            .map(|key| {
                let mut value = HeaderValue::from_str(&format!("Bearer {}", key.0))
                    .map_err(|_| EngineError::InvalidConfig("clave de API inválida".into()))?;
                value.set_sensitive(true);
                Ok::<_, EngineError>(value)
            })
            .transpose()?;
        let client = Client::builder()
            .use_rustls_tls()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(120));
        // Los proveedores de bucle local no deben pasar por un proxy del entorno.
        let client = if matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        ) {
            client.no_proxy()
        } else {
            client
        };
        let client = client
            .build()
            .map_err(|_| EngineError::Unavailable("no se pudo crear el cliente HTTP".into()))?;
        Ok(Self {
            id,
            client,
            endpoint,
            model,
            authorization,
            sessions: Mutex::new(HashMap::new()),
            semaforo: retry::limite_compartido(id)?,
        })
    }
}

impl Engine for OpenAiCompatEngine {
    fn turn_transport(&self) -> Option<Arc<Semaphore>> {
        Some(self.semaforo.clone())
    }
    fn name(&self) -> &'static str {
        self.id
    }

    /// No tiene herramientas propias ni habla MCP: solo puede leer lo que le llega.
    fn tool_free(&self) -> bool {
        true
    }

    fn read_only(&self) -> bool {
        true
    }

    /// `reasoning_effort` de Chat Completions (#370).
    fn supports_effort(&self) -> bool {
        true
    }

    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            let id = turn
                .session_id
                .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
            let session = self
                .sessions
                .lock()
                .expect("mapa de sesiones")
                .entry(id.clone())
                .or_default()
                .clone();
            let mut request = self
                .client
                .post(self.endpoint.clone())
                .header(ACCEPT, "text/event-stream");
            if let Some(authorization) = &self.authorization {
                request = request.header(AUTHORIZATION, authorization);
            }
            let model = self.model.clone();
            let semaforo = self.semaforo.clone();
            let (tx, mut stream) = EngineStream::channel();
            let salida = stream.exit_guard();
            tokio::spawn(async move {
                let _salida = salida;
                let run = async {
                    // Dos turnos de una sesión conservan el orden y ven el historial confirmado.
                    let mut history = session.lock().await;
                    let mut messages = history.clone();
                    if let Some(content) = turn.system_prompt {
                        if messages
                            .first()
                            .is_some_and(|message| message.role == "system")
                        {
                            messages[0].content = content.into();
                        } else {
                            messages.insert(
                                0,
                                Message {
                                    role: "system",
                                    content: content.into(),
                                },
                            );
                        }
                    }
                    let images = vision_parts(&turn.attachments);
                    let text_only =
                        crate::prompt_with_attachments(&turn.prompt, &turn.attachments, false);
                    let mut user = Value::from(text_only.clone());
                    if !images.is_empty() {
                        let text =
                            crate::prompt_with_attachments(&turn.prompt, &turn.attachments, true);
                        let mut parts = vec![json!({"type": "text", "text": text})];
                        parts.extend(images);
                        user = Value::Array(parts);
                    }
                    let multimodal = user.is_array();
                    messages.push(Message {
                        role: "user",
                        content: user,
                    });

                    // Esperar sin ocupar plaza si otro turno usa la misma sesión.
                    let admitted = turn.transport_permit;
                    let _permiso =
                        retry::reservar(semaforo, turn.priority || admitted.is_some()).await?;
                    // Esfuerzo de razonamiento (#370): solo si se pide (los modelos sin
                    // razonamiento lo rechazan); la API llega hasta `high`.
                    let mut effort = turn.effort.as_deref().and_then(crate::effort_up_to_high);
                    let body = |messages: &[Message], effort: Option<&str>| {
                        let mut body = json!({
                            "model": model,
                            "messages": messages,
                            "stream": true,
                            // El último trozo trae el uso de tokens (#38).
                            "stream_options": {"include_usage": true},
                        });
                        if let Some(effort) = effort {
                            body["reasoning_effort"] = effort.into();
                        }
                        body
                    };
                    let prepared = || {
                        request
                            .try_clone()
                            .ok_or_else(|| "no se pudo preparar la petición de la API".to_owned())
                    };
                    let mut sent =
                        retry::enviar(prepared()?.json(&body(&messages, effort)), &tx).await;
                    if let Some(level) = effort
                        && let Err(failure) = &sent
                        && failure.rejects_effort()
                    {
                        // El servidor o el modelo no admite `reasoning_effort`: una vez más
                        // sin él, y se avisa en el turno.
                        tracing::info!(
                            "la API rechazó reasoning_effort ({}); se reintenta sin él",
                            failure.message
                        );
                        effort = None;
                        tx.send(EngineEvent::Notice {
                            kind: crate::EFFORT_IGNORED.to_owned(),
                            detail: format!(
                                "el servidor no admite el esfuerzo de razonamiento: se ignora «{level}»"
                            ),
                        })
                        .await
                        .map_err(|_| "turno cancelado".to_owned())?;
                        sent = retry::enviar(prepared()?.json(&body(&messages, effort)), &tx).await;
                    }
                    if multimodal
                        && let Err(failure) = &sent
                        && failure.rejected_request()
                    {
                        // Puede que el modelo no admita imágenes: otra vez, solo con texto.
                        tracing::info!(
                            "la API rechazó las imágenes ({}); se reintenta solo con texto",
                            failure.message
                        );
                        if let Some(last) = messages.last_mut() {
                            last.content = text_only.clone().into();
                        }
                        sent = retry::enviar(prepared()?.json(&body(&messages, effort)), &tx).await;
                    }
                    // El historial guarda el turno en texto: las imágenes no se reenvían.
                    if let Some(last) = messages.last_mut() {
                        last.content = text_only.into();
                    }
                    let response = sent.map_err(|failure| failure.message)?;
                    // Desde aquí no se vuelve a enviar la petición, incluso si se corta el SSE.
                    tx.send(EngineEvent::SessionStarted {
                        session_id: id.clone(),
                    })
                    .await
                    .map_err(|_| "turno cancelado".to_owned())?;
                    let (text, usage) = stream_text(response, &tx, turn.strict_text).await?;
                    if let Some(usage) = usage {
                        tx.send(EngineEvent::Usage(usage))
                            .await
                            .map_err(|_| "turno cancelado".to_owned())?;
                    }

                    // Se confirma el historial al entregar Done, nunca tras un fallo parcial.
                    if let Ok(permit) = tx.reserve().await {
                        messages.push(Message {
                            role: "assistant",
                            content: text.clone().into(),
                        });
                        *history = messages;
                        permit.send(EngineEvent::Done {
                            text,
                            session_id: Some(id),
                        });
                    }
                    Ok::<(), String>(())
                };
                tokio::select! {
                    biased;
                    () = tx.closed() => {}
                    result = run => {
                        if let Err(message) = result {
                            let _ = tx.send(EngineEvent::Error(message)).await;
                        }
                    }
                }
            });
            Ok(stream)
        })
    }
}

/// Partes `image_url` (URL `data:` en base64) de las imágenes con visión del turno.
fn vision_parts(attachments: &[crate::TurnAttachment]) -> Vec<Value> {
    attachments
        .iter()
        .filter(|a| a.is_vision_image())
        .filter_map(|a| {
            let data = a.read_base64()?;
            Some(json!({
                "type": "image_url",
                "image_url": {"url": format!("data:{};base64,{data}", a.mime)},
            }))
        })
        .collect()
}

/// Uso del trozo final con `usage` (#38). La entrada de OpenAI incluye los tokens leídos de la
/// caché; aquí se separan. Sin coste: la API no lo da y omaBOT no inventa precios.
fn chunk_usage(value: &Value) -> Option<crate::TurnUsage> {
    let u = &value["usage"];
    if !u.is_object() {
        return None;
    }
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let prompt = n(&u["prompt_tokens"]);
    let output = n(&u["completion_tokens"]);
    let cached = n(&u["prompt_tokens_details"]["cached_tokens"]);
    let usage = crate::TurnUsage {
        model: value["model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map(str::to_owned),
        input_tokens: prompt.saturating_sub(cached),
        output_tokens: output,
        cache_read_tokens: cached,
        context_tokens: Some(prompt + output).filter(|t| *t > 0),
        ..Default::default()
    };
    (!usage.is_empty()).then_some(usage)
}

async fn stream_text(
    mut response: reqwest::Response,
    tx: &mpsc::Sender<EngineEvent>,
    strict: bool,
) -> Result<(String, Option<crate::TurnUsage>), String> {
    let mut sse = SseDecoder::default();
    let mut text = String::new();
    let mut usage = None;
    let mut finished = false;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "se interrumpió el flujo SSE de la API")?
    {
        for byte in chunk {
            let Some(data) = sse.push(byte)? else {
                continue;
            };
            if data == b"[DONE]" {
                if strict && !finished {
                    return Err("la API no confirmó el final de la respuesta".into());
                }
                return Ok((text, usage));
            }
            let value: Value =
                serde_json::from_slice(&data).map_err(|_| "JSON inválido en el flujo SSE")?;
            if !value["error"].is_null() {
                // El cuerpo remoto puede repetir credenciales u otros datos de la petición.
                return Err("la API informó de un error en el flujo SSE".into());
            }
            if let Some(u) = chunk_usage(&value) {
                usage = Some(u);
            }
            let choice = &value["choices"][0];
            let finish_reason = &choice["finish_reason"];
            let content = &choice["delta"]["content"];
            if strict
                && (value["choices"].as_array().is_some_and(|c| c.len() > 1)
                    || (finished && !choice.is_null())
                    || !choice["delta"]["tool_calls"].is_null()
                    || !choice["delta"]["function_call"].is_null()
                    || !choice["delta"]["refusal"].is_null()
                    || (!content.is_null() && !content.is_string())
                    || (!finish_reason.is_null() && finish_reason.as_str() != Some("stop")))
            {
                return Err("la API no dio una respuesta exclusivamente textual y completa".into());
            }
            if let Some(delta) = content.as_str().filter(|s| !s.is_empty()) {
                if strict && text.len() + delta.len() > 512 {
                    return Err("la respuesta de la API supera el límite de texto".into());
                }
                text.push_str(delta);
                tx.send(EngineEvent::Delta(delta.to_owned()))
                    .await
                    .map_err(|_| "turno cancelado")?;
            }
            finished |= finish_reason.is_string();
        }
    }
    if finished {
        Ok((text, usage))
    } else {
        Err("la API cerró el flujo SSE sin confirmar el final".into())
    }
}

/// Separa campos SSE a nivel de bytes para admitir UTF-8 y CRLF partidos entre paquetes.
#[derive(Default)]
struct SseDecoder {
    line: Vec<u8>,
    data: Vec<u8>,
    after_cr: bool,
    saw_line: bool,
}

impl SseDecoder {
    fn push(&mut self, byte: u8) -> Result<Option<Vec<u8>>, &'static str> {
        const MAX_EVENT: usize = 1024 * 1024;
        let after_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
        match byte {
            b'\n' if after_cr => Ok(None),
            b'\r' | b'\n' => {
                let mut line = self.line.as_slice();
                if !std::mem::replace(&mut self.saw_line, true) {
                    line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
                }
                let event = if line.is_empty() && !self.data.is_empty() {
                    self.data.pop();
                    Some(std::mem::take(&mut self.data))
                } else {
                    if let Some(data) = line.strip_prefix(b"data:") {
                        self.data
                            .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
                        self.data.push(b'\n');
                    } else if line == b"data" {
                        self.data.push(b'\n');
                    }
                    None
                };
                self.line.clear();
                Ok(event.filter(|data| !data.is_empty()))
            }
            _ if self.line.len() + self.data.len() >= MAX_EVENT => {
                Err("evento SSE demasiado grande")
            }
            _ => {
                self.line.push(byte);
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        Mock, MockServer, Request, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    const SSE: &str = "\u{feff}: saludo\r\n\r\ndata: {\r\ndata: \"choices\":[{\"delta\":{\"content\":\"Sí\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\".\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

    fn response(body: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
    }

    async fn collect(engine: &OpenAiCompatEngine, turn: Turn) -> Vec<EngineEvent> {
        let mut stream = engine.start(turn).await.unwrap();
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn strict_text_rejects_nontext_and_incomplete_api_results() {
        for (extra, finish, valid) in [
            (json!({}), Some("stop"), true),
            (json!({}), None, false),
            (json!({}), Some("length"), false),
            (json!({"tool_calls": [{"index": 0}]}), Some("stop"), false),
            (
                json!({"function_call": {"name": "inventada"}}),
                Some("stop"),
                false,
            ),
            (json!({"refusal": "no"}), Some("stop"), false),
        ] {
            let server = MockServer::start().await;
            let engine = OpenAiCompatEngine::new(&server.uri(), "local", None).unwrap();
            let mut delta = extra;
            delta["content"] = "{\"decision\":\"aprobar\"}".into();
            let chunk = json!({"choices":[{"delta":delta, "finish_reason":finish}]});
            let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
            Mock::given(method("POST"))
                .respond_with(response(&body))
                .mount(&server)
                .await;
            let events = collect(
                &engine,
                Turn {
                    read_only: true,
                    strict_text: true,
                    ..Default::default()
                },
            )
            .await;
            assert_eq!(
                events.iter().any(|e| matches!(e, EngineEvent::Done { .. })),
                valid,
                "{events:?}"
            );
            assert_eq!(
                events.iter().any(|e| matches!(e, EngineEvent::Error(_))),
                !valid,
                "{events:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_final_usage_chunk_is_reported_without_a_price() {
        let server = MockServer::start().await;
        let engine =
            OpenAiCompatEngine::new(&format!("{}/v1/", server.uri()), "local", None).unwrap();
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"model\":\"qwen3:8b\",\"choices\":[],\"usage\":{\"prompt_tokens\":120,",
            "\"completion_tokens\":7,\"total_tokens\":127,\"prompt_tokens_details\":{\"cached_tokens\":100}}}\n\n",
            "data: [DONE]\n\n"
        );
        Mock::given(method("POST"))
            .respond_with(response(body))
            .mount(&server)
            .await;
        let events = collect(&engine, Turn::default()).await;
        let n = events.len();
        assert_eq!(
            events[n - 2],
            EngineEvent::Usage(crate::TurnUsage {
                model: Some("qwen3:8b".into()),
                input_tokens: 20,
                output_tokens: 7,
                cache_read_tokens: 100,
                context_tokens: Some(127),
                ..Default::default()
            })
        );
        assert!(matches!(&events[n - 1], EngineEvent::Done { text, .. } if text == "Hola"));
    }

    #[tokio::test]
    async fn streams_and_reuses_history_with_optional_authorization() {
        let server = MockServer::start().await;
        let engine = OpenAiCompatEngine::new(
            &format!("{}/v1/", server.uri()),
            "local",
            Some(Secret::new("mock-token")),
        )
        .unwrap();
        assert!(!format!("{engine:?}").contains("mock-token"));
        let system = json!({"role":"system","content":"Responde brevemente"});
        let user = json!({"role":"user","content":"¿Listo?"});
        let assistant = json!({"role":"assistant","content":"Sí."});
        let next = json!({"role":"user","content":"¿Seguro?"});
        for messages in [
            json!([system, user]),
            json!([system, user, assistant, next]),
        ] {
            Mock::given(method("POST"))
                .and(path("/v1/chat/completions"))
                .and(header("Authorization", "Bearer mock-token"))
                .and(body_json(
                    json!({"model":"local","stream":true,"stream_options":{"include_usage":true},"messages":messages}),
                ))
                .respond_with(response(SSE))
                .expect(1)
                .mount(&server)
                .await;
        }
        let events = collect(
            &engine,
            Turn {
                prompt: "¿Listo?".into(),
                system_prompt: Some("Responde brevemente".into()),
                ..Turn::default()
            },
        )
        .await;
        let EngineEvent::SessionStarted { session_id } = &events[0] else {
            panic!("{events:?}")
        };
        assert_eq!(
            events[1..],
            [
                EngineEvent::Delta("Sí".into()),
                EngineEvent::Delta(".".into()),
                EngineEvent::Done {
                    text: "Sí.".into(),
                    session_id: Some(session_id.clone())
                }
            ]
        );
        let next_events = collect(
            &engine,
            Turn {
                prompt: "¿Seguro?".into(),
                session_id: Some(session_id.clone()),
                ..Turn::default()
            },
        )
        .await;
        assert_eq!(next_events, events);
    }

    #[tokio::test]
    async fn truncated_stream_does_not_pollute_keyless_history() {
        let server = MockServer::start().await;
        let engine = OpenAiCompatEngine::new(&server.uri(), "local", None).unwrap();
        let no_auth = |request: &Request| !request.headers.contains_key("authorization");
        for (prompt, body) in [
            (
                "primero",
                "data: {\"choices\":[{\"delta\":{\"content\":\"parcial\"}}]}\n\n",
            ),
            (
                "segundo",
                "data: {\"choices\":[{\"delta\":{\"content\":\"bien\"},\"finish_reason\":\"stop\"}]}\n\n",
            ),
        ] {
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .and(no_auth)
                .and(body_json(json!({"model":"local","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":prompt}]})))
                .respond_with(response(body))
                .expect(1)
                .mount(&server).await;
        }
        let turn = |prompt: &str| Turn {
            prompt: prompt.into(),
            session_id: Some("s1".into()),
            ..Turn::default()
        };
        let failed = collect(&engine, turn("primero")).await;
        assert!(matches!(failed.last(), Some(EngineEvent::Error(_))));
        let retried = collect(&engine, turn("segundo")).await;
        assert_eq!(
            retried.last(),
            Some(&EngineEvent::Done {
                text: "bien".into(),
                session_id: Some("s1".into())
            })
        );
    }

    #[tokio::test]
    async fn effort_goes_as_reasoning_effort_up_to_high() {
        let server = MockServer::start().await;
        let engine = OpenAiCompatEngine::new(&server.uri(), "local", None).unwrap();
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(body_json(json!({"model":"local","stream":true,"stream_options":{"include_usage":true},"reasoning_effort":"high","messages":[{"role":"user","content":"piensa"}]})))
            .respond_with(response(
                "data: {\"choices\":[{\"delta\":{\"content\":\"hecho\"},\"finish_reason\":\"stop\"}]}\n\n",
            ))
            .expect(1)
            .mount(&server)
            .await;
        let events = collect(
            &engine,
            Turn {
                prompt: "piensa".into(),
                effort: Some("max".into()),
                ..Turn::default()
            },
        )
        .await;
        assert!(
            matches!(events.last(), Some(EngineEvent::Done { text, .. }) if text == "hecho"),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn a_server_without_reasoning_effort_retries_once_without_it_and_says_so() {
        let server = MockServer::start().await;
        let engine = OpenAiCompatEngine::new(&server.uri(), "local", None).unwrap();
        let with_effort = |r: &Request| {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            v.get("reasoning_effort").is_some()
        };
        let without_effort = |r: &Request| {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            v.get("reasoning_effort").is_none()
        };
        Mock::given(method("POST"))
            .and(with_effort)
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": {"message": "Unrecognized request argument supplied: reasoning_effort",
                          "type": "invalid_request_error"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(without_effort)
            .respond_with(response(SSE))
            .expect(1)
            .mount(&server)
            .await;
        let events = collect(
            &engine,
            Turn {
                prompt: "piensa".into(),
                effort: Some("high".into()),
                ..Turn::default()
            },
        )
        .await;
        assert!(
            events.iter().any(|e| matches!(e,
                EngineEvent::Notice { kind, detail }
                    if kind == crate::EFFORT_IGNORED && detail.contains("high"))),
            "{events:?}"
        );
        assert!(
            matches!(events.last(), Some(EngineEvent::Done { .. })),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn another_rejection_with_effort_is_not_retried() {
        let server = MockServer::start().await;
        let engine = OpenAiCompatEngine::new(&server.uri(), "local", None).unwrap();
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "error": {"message": "model not found", "type": "invalid_request_error"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let events = collect(
            &engine,
            Turn {
                prompt: "piensa".into(),
                effort: Some("high".into()),
                ..Turn::default()
            },
        )
        .await;
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, EngineEvent::Notice { .. })),
            "{events:?}"
        );
        assert!(
            matches!(events.last(), Some(EngineEvent::Error(_))),
            "{events:?}"
        );
    }

    #[tokio::test]
    async fn images_go_as_data_urls_and_fall_back_to_text() {
        let tmp = tempfile::Builder::new()
            .prefix("omabot-oai-att-")
            .tempdir()
            .unwrap();
        let png = tmp.path().join("a.png");
        std::fs::write(&png, b"png!").unwrap();
        let server = MockServer::start().await;
        let engine = OpenAiCompatEngine::new(&server.uri(), "local", None).unwrap();
        let has_image = |r: &Request| {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            v["messages"][0]["content"][1]["image_url"]["url"] == "data:image/png;base64,cG5nIQ=="
        };
        let text_only = |r: &Request| {
            let v: Value = serde_json::from_slice(&r.body).unwrap();
            v["messages"][0]["content"]
                .as_str()
                .is_some_and(|t| t.starts_with("mira\n\nAdjuntos") && t.contains("a.png"))
        };
        // Un modelo sin visión rechaza la imagen; el reintento va solo con texto.
        Mock::given(method("POST"))
            .and(has_image)
            .respond_with(ResponseTemplate::new(400))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(text_only)
            .respond_with(response(SSE))
            .expect(1)
            .mount(&server)
            .await;
        let events = collect(
            &engine,
            Turn {
                prompt: "mira".into(),
                attachments: vec![crate::TurnAttachment {
                    path: png,
                    name: "a.png".into(),
                    mime: "image/png".into(),
                    size: 4,
                    image: true,
                    text: None,
                }],
                ..Turn::default()
            },
        )
        .await;
        assert!(
            matches!(events.last(), Some(EngineEvent::Done { .. })),
            "{events:?}"
        );
    }
}
