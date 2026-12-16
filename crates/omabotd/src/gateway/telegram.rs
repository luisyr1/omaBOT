//! Pasarela de Telegram (#138) con la Bot API: sondeo largo (`getUpdates`), sin webhook ni
//! puertos abiertos, y el cliente HTTP que ya usa el daemon (`reqwest` con rustls).
//!
//! El token va en la ruta de cada URL (`/bot<token>/método`): por eso ningún error de aquí
//! lleva la URL (`reqwest::Error::without_url`) y el token se comprueba antes de usarlo (solo
//! dígitos, `:` y caracteres de base64 para URL), para que no pueda cambiar la ruta.

use std::time::Duration;

use async_trait::async_trait;
use omabot_proto::{GatewayChatKind, GatewayKind, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Button, ChatRef, FileKind, Gateway, GatewayError, GatewayErrorKind, GatewayResult, Inbound,
    Outbound, Received, RemoteFile, SenderRef, TextFormat, TurnReaction,
};

/// Dirección de la Bot API.
pub const DEFAULT_API: &str = "https://api.telegram.org";
/// Largo máximo de un mensaje de Telegram (tras quitar el formato).
pub const MAX_TEXT: usize = 4096;
/// Límite de descarga de ficheros de la Bot API.
pub const MAX_DOWNLOAD: u64 = 20 * 1024 * 1024;
/// Límite de subida de ficheros de la Bot API.
pub const MAX_UPLOAD: u64 = 50 * 1024 * 1024;

/// ¿Tiene `token` la forma de un token de bot (`123456:ABC-def_…`)?
pub fn valid_token(token: &str) -> bool {
    let Some((id, secret)) = token.split_once(':') else {
        return false;
    };
    (3..=20).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_digit())
        && (20..=200).contains(&secret.len())
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub struct Telegram {
    http: reqwest::Client,
    base: String,
    token: SecretString,
    /// Segundos que espera `getUpdates` si no hay nada (0 en los tests).
    poll_timeout_s: u64,
}

impl Telegram {
    /// `base`: la dirección de la API (la de Telegram, o un servidor falso en los tests).
    pub fn new(base: &str, token: SecretString, poll_timeout_s: u64) -> Result<Self, String> {
        if !valid_token(token.expose()) {
            return Err("eso no parece un token de bot de Telegram (número:clave)".into());
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .user_agent(concat!("omabot/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("cliente HTTP: {}", e.without_url()))?;
        Ok(Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            token,
            poll_timeout_s,
        })
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{method}", self.base, self.token.expose())
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        body: &Value,
        timeout: Duration,
    ) -> GatewayResult<T> {
        let resp = self
            .http
            .post(self.url(method))
            .timeout(timeout)
            .json(body)
            .send()
            .await
            .map_err(net_error)?;
        decode(resp).await
    }

    async fn call_default<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        body: &Value,
    ) -> GatewayResult<T> {
        self.call(method, body, Duration::from_secs(30)).await
    }

    async fn send_text(
        &self,
        chat: &str,
        reply_to: Option<&str>,
        out: &Outbound,
    ) -> GatewayResult<String> {
        if out
            .telegram
            .as_ref()
            .is_some_and(|layout| layout.link_document)
        {
            return self
                .send_file(
                    chat,
                    "enlace.txt",
                    out.text.as_bytes().to_vec(),
                    "Texto literal del enlace",
                    out.silent,
                )
                .await;
        }
        let mut body = serde_json::Map::new();
        body.insert("chat_id".into(), json!(chat_id(chat)?));
        if out.silent {
            body.insert("disable_notification".into(), json!(true));
        }
        if let Some(message_ref) = reply_to {
            body.insert(
                "reply_parameters".into(),
                json!({"message_id": message_id(message_ref)?}),
            );
        }
        let sent = self.send_formatted("sendMessage", body, out).await?;
        sent_ref(&sent)
    }

    /// `sendMessage`/`editMessageText` con HTML y, si Telegram no entiende el formato, otra vez
    /// en texto plano.
    async fn send_formatted(
        &self,
        method: &str,
        mut body: serde_json::Map<String, Value>,
        out: &Outbound,
    ) -> GatewayResult<Value> {
        if !out.buttons.is_empty() || method == "editMessageText" {
            body.insert("reply_markup".into(), keyboard(&out.buttons));
        }
        body.insert(
            "link_preview_options".into(),
            json!({ "is_disabled": true }),
        );
        if out.telegram.is_some() {
            let (html, plain) = render_layout(out);
            if plain.encode_utf16().count() > MAX_TEXT {
                return Err(GatewayError::new(
                    GatewayErrorKind::Rejected,
                    "mensaje de Telegram demasiado largo",
                ));
            }
            let mut styled = body.clone();
            styled.insert("text".into(), json!(html));
            styled.insert("parse_mode".into(), json!("HTML"));
            match self
                .call_default::<Value>(method, &Value::Object(styled))
                .await
            {
                Err(e) if retry_without_html(&e) => {}
                other => return other,
            }
            body.insert("text".into(), json!(plain));
            return self.call_default(method, &Value::Object(body)).await;
        }
        if let Some(details) = &out.expandable {
            let text = format!("{}\n\n{}", out.text, details);
            body.insert("text".into(), json!(text));
            let mut styled = body.clone();
            styled.insert(
                "entities".into(),
                json!([{
                    "type": "expandable_blockquote",
                    "offset": out.text.encode_utf16().count() + 2,
                    "length": details.encode_utf16().count(),
                }]),
            );
            match self
                .call_default::<Value>(method, &Value::Object(styled))
                .await
            {
                Err(e) if e.kind == GatewayErrorKind::Rejected && e.detail.contains("parse") => {
                    return self.call_default(method, &Value::Object(body)).await;
                }
                other => return other,
            }
        }
        let plain = if out.format == TextFormat::Markdown {
            let (rendered, plain) = render_markdown(&out.text);
            let mut html = body.clone();
            html.insert("text".into(), Value::String(rendered));
            html.insert("parse_mode".into(), Value::String("HTML".into()));
            match self
                .call_default::<Value>(method, &Value::Object(html))
                .await
            {
                Err(e) if retry_without_html(&e) => {
                    tracing::debug!("Telegram no entiende el HTML: se manda en texto plano");
                }
                other => return other,
            }
            plain
        } else {
            out.text.clone()
        };
        body.insert("text".into(), Value::String(plain));
        self.call_default(method, &Value::Object(body)).await
    }
}

fn retry_without_html(error: &GatewayError) -> bool {
    error.kind == GatewayErrorKind::Rejected
        && (error.detail.contains("parse") || error.detail.contains("text is too long"))
}

/// Error de red sin la URL (lleva el token).
fn net_error(e: reqwest::Error) -> GatewayError {
    let kind = if e.is_connect() {
        GatewayErrorKind::Network
    } else {
        GatewayErrorKind::Uncertain
    };
    let what = if e.is_timeout() {
        "tiempo agotado".to_owned()
    } else if e.is_connect() {
        "no se puede conectar".to_owned()
    } else {
        e.without_url().to_string()
    };
    GatewayError::new(kind, format!("Telegram no responde: {what}"))
}

#[derive(Deserialize)]
struct Envelope<T> {
    ok: bool,
    result: Option<T>,
    #[serde(default)]
    error_code: Option<u16>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    parameters: Option<Parameters>,
}

#[derive(Deserialize)]
struct Parameters {
    #[serde(default)]
    retry_after: Option<u64>,
}

async fn decode<T: serde::de::DeserializeOwned>(resp: reqwest::Response) -> GatewayResult<T> {
    let status = resp.status();
    let bytes = resp.bytes().await.map_err(net_error)?;
    let env: Envelope<T> = match serde_json::from_slice(&bytes) {
        Ok(env) => env,
        Err(_) => {
            return Err(GatewayError::new(
                GatewayErrorKind::Uncertain,
                format!("respuesta de Telegram ilegible ({status})"),
            ));
        }
    };
    if env.ok {
        return env.result.ok_or_else(|| {
            GatewayError::new(
                GatewayErrorKind::Uncertain,
                "Telegram no devolvió el resultado",
            )
        });
    }
    let code = env.error_code.unwrap_or(status.as_u16());
    let detail = env.description.unwrap_or_else(|| format!("error {code}"));
    let kind = match code {
        401 | 404 => GatewayErrorKind::Unauthorized,
        409 => GatewayErrorKind::Conflict,
        429 => GatewayErrorKind::RateLimited(
            env.parameters
                .and_then(|p| p.retry_after)
                .unwrap_or(5)
                .max(1),
        ),
        400..=499 => GatewayErrorKind::Rejected,
        _ => GatewayErrorKind::Uncertain,
    };
    let detail = match kind {
        GatewayErrorKind::Unauthorized => "Telegram rechaza el token del bot".to_owned(),
        GatewayErrorKind::Conflict => format!(
            "otro programa está leyendo este bot de Telegram (o tiene un webhook): {detail}"
        ),
        _ => format!("Telegram: {detail}"),
    };
    Err(GatewayError::new(kind, detail))
}

fn keyboard(rows: &[Vec<Button>]) -> Value {
    let rows: Vec<Vec<Value>> = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|b| json!({ "text": b.label, "callback_data": b.data }))
                .collect()
        })
        .collect();
    json!({ "inline_keyboard": rows })
}

// ───────────────────────────── Actualizaciones ─────────────────────────────

#[derive(Deserialize)]
struct Update {
    #[serde(default)]
    message: Option<TgMessage>,
    #[serde(default)]
    callback_query: Option<CallbackQuery>,
}

#[derive(Deserialize)]
struct TgUser {
    id: i64,
    #[serde(default)]
    is_bot: bool,
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: Option<String>,
    #[serde(default)]
    username: Option<String>,
}

impl TgUser {
    fn sender(&self) -> SenderRef {
        let mut name = self.first_name.clone();
        if let Some(last) = &self.last_name {
            name.push(' ');
            name.push_str(last);
        }
        if name.trim().is_empty()
            && let Some(u) = &self.username
        {
            name = format!("@{u}");
        }
        SenderRef {
            id: self.id.to_string(),
            name: name.trim().to_owned(),
            is_bot: self.is_bot,
        }
    }
}

#[derive(Deserialize)]
struct TgChat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    first_name: Option<String>,
}

impl TgChat {
    /// `None`: un canal (los bots no leen canales).
    fn chat(&self) -> Option<ChatRef> {
        let kind = match self.kind.as_str() {
            "private" => GatewayChatKind::Direct,
            "group" | "supergroup" => GatewayChatKind::Group,
            _ => return None,
        };
        Some(ChatRef {
            id: self.id.to_string(),
            kind,
            thread: None,
            mentioned: false,
            title: self
                .title
                .clone()
                .or_else(|| self.first_name.clone())
                .unwrap_or_default(),
        })
    }
}

#[derive(Deserialize)]
struct TgFile {
    file_id: String,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    file_size: Option<u64>,
}

#[derive(Deserialize)]
struct TgMessage {
    message_id: i64,
    #[serde(default)]
    from: Option<TgUser>,
    chat: TgChat,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    caption: Option<String>,
    #[serde(default)]
    reply_to_message: Option<Box<TgMessageRef>>,
    #[serde(default)]
    quote: Option<TgQuote>,
    #[serde(default)]
    document: Option<TgFile>,
    #[serde(default)]
    photo: Vec<TgFile>,
    #[serde(default)]
    voice: Option<TgFile>,
    #[serde(default)]
    audio: Option<TgFile>,
    #[serde(default)]
    video: Option<TgFile>,
}

#[derive(Deserialize)]
struct TgMessageRef {
    message_id: i64,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    caption: Option<String>,
}

/// Pasaje citado de una respuesta (`quote` de la Bot API).
#[derive(Deserialize)]
struct TgQuote {
    text: String,
}

#[derive(Deserialize)]
struct CallbackQuery {
    id: String,
    from: TgUser,
    #[serde(default)]
    message: Option<TgCallbackMessage>,
    #[serde(default)]
    data: Option<String>,
}

#[derive(Deserialize)]
struct TgCallbackMessage {
    message_id: i64,
    chat: TgChat,
}

impl TgMessage {
    fn files(&self) -> Vec<RemoteFile> {
        let mut out = Vec::new();
        let mut add = |f: &TgFile, kind: FileKind, default: &str| {
            out.push(RemoteFile {
                id: f.file_id.clone(),
                name: f.file_name.clone().unwrap_or_else(|| default.to_owned()),
                size: f.file_size,
                kind,
            });
        };
        if let Some(f) = &self.document {
            add(f, FileKind::Document, "documento");
        }
        // Telegram manda la foto en varios tamaños: el último es el mayor.
        if let Some(f) = self.photo.last() {
            add(f, FileKind::Photo, "foto.jpg");
        }
        if let Some(f) = &self.voice {
            add(f, FileKind::Voice, "nota-de-voz.ogg");
        }
        if let Some(f) = &self.audio {
            add(f, FileKind::Audio, "audio");
        }
        if let Some(f) = &self.video {
            add(f, FileKind::Video, "video.mp4");
        }
        out
    }
}

fn to_inbound(update: Update) -> Option<Inbound> {
    if let Some(m) = update.message {
        let chat = m.chat.chat()?;
        let sender = m.from.as_ref()?.sender();
        return Some(Inbound::Message {
            chat,
            sender,
            message_ref: m.message_id.to_string(),
            text: m
                .text
                .clone()
                .or_else(|| m.caption.clone())
                .unwrap_or_default(),
            reply_to: m
                .reply_to_message
                .as_ref()
                .map(|r| r.message_id.to_string()),
            quote: m.quote.as_ref().map(|q| q.text.clone()).or_else(|| {
                m.reply_to_message
                    .as_ref()
                    .and_then(|r| r.text.clone().or_else(|| r.caption.clone()))
            }),
            files: m.files(),
        });
    }
    if let Some(q) = update.callback_query {
        let msg = q.message?;
        return Some(Inbound::Button {
            chat: msg.chat.chat()?,
            sender: q.from.sender(),
            callback_id: SecretString::new(q.id),
            data: q.data.unwrap_or_default(),
            message_ref: Some(msg.message_id.to_string()),
        });
    }
    None
}

/// `chat_id` de Telegram: un número (en texto, para no perder precisión en JSON).
fn chat_id(chat: &str) -> GatewayResult<i64> {
    chat.parse()
        .map_err(|_| GatewayError::new(GatewayErrorKind::Rejected, "chat de Telegram inválido"))
}

fn message_id(m: &str) -> GatewayResult<i64> {
    m.parse()
        .map_err(|_| GatewayError::new(GatewayErrorKind::Rejected, "mensaje de Telegram inválido"))
}

fn sent_ref(v: &Value) -> GatewayResult<String> {
    v.get("message_id")
        .and_then(Value::as_i64)
        .map(|i| i.to_string())
        .ok_or_else(|| {
            GatewayError::new(
                GatewayErrorKind::Uncertain,
                "Telegram no confirmó el id del mensaje",
            )
        })
}

#[async_trait]
impl Gateway for Telegram {
    fn kind(&self) -> GatewayKind {
        GatewayKind::Telegram
    }

    fn max_text(&self) -> usize {
        MAX_TEXT
    }

    fn max_upload(&self) -> u64 {
        MAX_UPLOAD
    }

    async fn whoami(&self) -> GatewayResult<String> {
        let me: TgUser = self.call_default("getMe", &json!({})).await?;
        Ok(me
            .username
            .map(|u| format!("@{u}"))
            .unwrap_or(me.first_name))
    }

    async fn poll(&self, cursor: Option<&str>) -> GatewayResult<Vec<Received>> {
        let mut body = json!({
            "timeout": self.poll_timeout_s,
            "allowed_updates": ["message", "callback_query"],
        });
        if let Some(offset) = cursor.and_then(|c| c.parse::<i64>().ok()) {
            body["offset"] = json!(offset);
        }
        let wait = Duration::from_secs(self.poll_timeout_s + 15);
        let updates: Vec<Value> = self.call("getUpdates", &body, wait).await?;
        let mut out = Vec::with_capacity(updates.len());
        for raw in updates {
            let Some(id) = raw.get("update_id").and_then(Value::as_i64) else {
                continue;
            };
            let cursor = (id + 1).to_string();
            // Una actualización que no se entiende no para las demás.
            let item = serde_json::from_value::<Update>(raw)
                .ok()
                .and_then(to_inbound);
            out.push(Received { cursor, item });
        }
        Ok(out)
    }

    async fn send(&self, chat: &str, out: &Outbound) -> GatewayResult<String> {
        self.send_text(chat, None, out).await
    }

    async fn send_reply(
        &self,
        chat: &str,
        message_ref: &str,
        out: &Outbound,
    ) -> GatewayResult<String> {
        self.send_text(chat, Some(message_ref), out).await
    }

    async fn edit(&self, chat: &str, message_ref: &str, out: &Outbound) -> GatewayResult<()> {
        let mut body = serde_json::Map::new();
        body.insert("chat_id".into(), json!(chat_id(chat)?));
        body.insert("message_id".into(), json!(message_id(message_ref)?));
        match self.send_formatted("editMessageText", body, out).await {
            // Mismo texto que ya tenía: no es un fallo.
            Err(e) if e.detail.contains("not modified") => Ok(()),
            other => other.map(|_| ()),
        }
    }

    async fn delete(&self, chat: &str, message_ref: &str) -> GatewayResult<()> {
        let body = json!({ "chat_id": chat_id(chat)?, "message_id": message_id(message_ref)? });
        self.call_default::<Value>("deleteMessage", &body)
            .await
            .map(|_| ())
    }

    async fn react(&self, chat: &str, message_ref: &str, state: TurnReaction) -> GatewayResult<()> {
        let body = json!({
            "chat_id": chat_id(chat)?,
            "message_id": message_id(message_ref)?,
            "reaction": [{"type": "emoji", "emoji": state.emoji()}],
        });
        self.call_default::<bool>("setMessageReaction", &body)
            .await
            .map(|_| ())
    }

    async fn answer_button(&self, callback_id: &str, text: &str) -> GatewayResult<()> {
        let mut body = json!({ "callback_query_id": callback_id });
        if !text.is_empty() {
            body["text"] = json!(text.chars().take(190).collect::<String>());
        }
        self.call_default::<Value>("answerCallbackQuery", &body)
            .await
            .map(|_| ())
    }

    async fn send_file(
        &self,
        chat: &str,
        name: &str,
        bytes: Vec<u8>,
        caption: &str,
        silent: bool,
    ) -> GatewayResult<String> {
        if bytes.len() as u64 > MAX_UPLOAD {
            return Err(GatewayError::new(
                GatewayErrorKind::Rejected,
                "el fichero pasa del límite de 50 MB de Telegram",
            ));
        }
        let mut fields = vec![("chat_id", chat_id(chat)?.to_string())];
        if !caption.is_empty() {
            fields.push(("caption", caption.chars().take(1000).collect()));
        }
        if silent {
            fields.push(("disable_notification", "true".into()));
        }
        let (content_type, body) = multipart(&fields, "document", name, &bytes);
        let resp = self
            .http
            .post(self.url("sendDocument"))
            .timeout(Duration::from_secs(120))
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(body)
            .send()
            .await
            .map_err(net_error)?;
        let sent: Value = decode(resp).await?;
        sent_ref(&sent)
    }

    async fn fetch_file(&self, file: &RemoteFile, max_bytes: u64) -> GatewayResult<Vec<u8>> {
        let max = max_bytes.min(MAX_DOWNLOAD);
        if file.size.is_some_and(|s| s > max) {
            return Err(too_big(max));
        }
        #[derive(Deserialize)]
        struct TgFilePath {
            #[serde(default)]
            file_path: Option<String>,
        }
        let info: TgFilePath = self
            .call_default("getFile", &json!({ "file_id": file.id }))
            .await?;
        let path = info.file_path.ok_or_else(|| {
            GatewayError::new(GatewayErrorKind::Rejected, "Telegram no da ese fichero")
        })?;
        if path.contains("..") || path.starts_with('/') {
            return Err(GatewayError::new(
                GatewayErrorKind::Rejected,
                "ruta de fichero de Telegram inválida",
            ));
        }
        let url = format!("{}/file/bot{}/{path}", self.base, self.token.expose());
        let mut resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(net_error)?;
        if !resp.status().is_success() {
            return Err(GatewayError::new(
                GatewayErrorKind::Rejected,
                format!("Telegram no da el fichero ({})", resp.status()),
            ));
        }
        let mut out = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(net_error)? {
            if (out.len() + chunk.len()) as u64 > max {
                return Err(too_big(max));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    async fn set_commands(&self, commands: &[(&str, &str)]) -> GatewayResult<()> {
        let list: Vec<Value> = commands
            .iter()
            .map(|(c, d)| json!({ "command": c, "description": d }))
            .collect();
        self.call_default::<Value>("setMyCommands", &json!({ "commands": list }))
            .await
            .map(|_| ())
    }
}

fn too_big(max: u64) -> GatewayError {
    GatewayError::new(
        GatewayErrorKind::Rejected,
        format!(
            "el fichero pasa del límite de {}",
            omabot_engines::human_size(max)
        ),
    )
}

/// Cuerpo `multipart/form-data` (sin la función `multipart` de reqwest, que traería más
/// dependencias). Devuelve el `Content-Type` y los bytes.
fn multipart(
    fields: &[(&str, String)],
    file_field: &str,
    name: &str,
    bytes: &[u8],
) -> (String, Vec<u8>) {
    let boundary = format!("omabot-{}", uuid::Uuid::now_v7().simple());
    let mut body = Vec::with_capacity(bytes.len() + 512);
    for (k, v) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    // El nombre va sin comillas, saltos ni barras: no puede romper la cabecera.
    let safe: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' | '/' | '\r' | '\n' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; \
             filename=\"{safe}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

// ───────────────────────────── Formato ─────────────────────────────

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn render_layout(out: &Outbound) -> (String, String) {
    let Some(layout) = out.telegram.as_ref() else {
        return (String::new(), out.text.clone());
    };
    let mut html = format!("<b>{}</b>", escape_html(&layout.heading));
    let mut plain = layout.heading.clone();
    if !out.text.is_empty() {
        let (rendered, visible) = if let Some(lang) = &layout.code_language {
            let mut rendered = String::new();
            push_code_block(&mut rendered, lang, &out.text);
            (rendered, out.text.clone())
        } else {
            match out.format {
                TextFormat::Markdown => render_markdown(&out.text),
                TextFormat::Plain => (escape_html(&out.text), out.text.clone()),
            }
        };
        html.push_str("\n\n");
        plain.push_str("\n\n");
        if layout.quote_body {
            // Una frontera visual que no puede cerrar el texto del bot.
            html.push_str("<blockquote>");
            html.push_str(&rendered);
            html.push_str("</blockquote>");
            for (i, line) in visible.split('\n').enumerate() {
                if i > 0 {
                    plain.push('\n');
                }
                plain.push_str("│ ");
                plain.push_str(line);
            }
        } else {
            html.push_str(&rendered);
            plain.push_str(&visible);
        }
    }
    if let Some(command) = &layout.command {
        html.push_str(&format!(
            "\n\nOrden exacta\n<pre>{}</pre>",
            escape_html(command)
        ));
        plain.push_str(&format!("\n\nOrden exacta\n{command}"));
    }
    if let Some(details) = &out.expandable {
        html.push_str(&format!(
            "\n\n<blockquote expandable>{}</blockquote>",
            escape_html(details)
        ));
        plain.push_str(&format!("\n\n{details}"));
    }
    (html, plain)
}

pub(crate) fn layout_fits(out: &Outbound, max: usize) -> bool {
    out.telegram
        .as_ref()
        .is_some_and(|layout| layout.link_document)
        || render_layout(out).1.encode_utf16().count() <= max
}

/// Trocea según el texto visible, contando también la cabecera y la cita alternativa.
pub(crate) fn layout_chunks(out: Outbound, max: usize) -> Vec<Outbound> {
    fn add(mut out: Outbound, max: usize, chunks: &mut Vec<Outbound>) {
        if layout_fits(&out, max) {
            chunks.push(out);
            return;
        }
        let halves = if out.format == TextFormat::Markdown
            && let Some(layout) = out.telegram.as_mut()
            && layout.code_language.is_none()
        {
            if let Some((a, b)) = split_markdown_lines(&out.text) {
                Some((a.into(), b.into()))
            } else if let Some((lang, code)) = isolated_code_block(&out.text) {
                layout.code_language = Some(code_language(lang));
                out.text = code.to_owned();
                add(out, max, chunks);
                return;
            } else if let Some(halves) = split_markdown_inline(&out.text) {
                Some(halves)
            } else {
                if let Some((label, href)) = indivisible_link(&out.text) {
                    let label = (!label.is_empty() && label != href).then_some(label);
                    let target_fits = href.encode_utf16().count() <= max;
                    let document = if target_fits {
                        label.map(str::to_owned)
                    } else {
                        Some(match label {
                            Some(label) => format!("{label}\n{href}"),
                            None => href.into(),
                        })
                    };
                    if let Some(text) = document {
                        chunks.push(Outbound {
                            telegram: Some(super::TelegramLayout {
                                link_document: true,
                                ..Default::default()
                            }),
                            ..Outbound::plain(text).silent(out.silent)
                        });
                    }
                    let mut target = Outbound {
                        text: format!("[]({href})"),
                        ..out.clone()
                    };
                    if layout_fits(&target, max) {
                        chunks.push(target);
                    } else if target_fits {
                        // El destino cabe sin cabecera ni cita. No lo partas.
                        target.text = href.into();
                        target.format = TextFormat::Plain;
                        target.telegram = None;
                        chunks.push(target);
                    } else {
                        target.text = "El destino completo está en el archivo adjunto.".into();
                        target.format = TextFormat::Plain;
                        add(target, max, chunks);
                    }
                    return;
                }
                out.text = render_markdown(&out.text).1;
                out.format = TextFormat::Plain;
                add(out, max, chunks);
                return;
            }
        } else {
            split_middle(&out.text).map(|(a, b)| (a.to_owned(), b.to_owned()))
        };
        let Some((a, b)) = halves else {
            // Ni un carácter cabe con esta cabecera. El adaptador rechazará el envío.
            chunks.push(out);
            return;
        };
        add(
            Outbound {
                text: a,
                ..out.clone()
            },
            max,
            chunks,
        );
        out.text = b;
        add(out, max, chunks);
    }
    let mut chunks = Vec::new();
    add(out, max, &mut chunks);
    chunks
}

fn indivisible_link(text: &str) -> Option<(&str, &str)> {
    let mut parts = inline_parts(text);
    let (_, inner, style) = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    match style {
        Inline::Link(href) => Some((inner, href)),
        Inline::Bold | Inline::Italic => indivisible_link(inner),
        _ => None,
    }
}

fn fence(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("```")
}

pub(crate) fn join_markdown(new: &str, previous: &str) -> String {
    let open = !new
        .lines()
        .filter(|line| fence(line).is_some())
        .count()
        .is_multiple_of(2);
    let close = if open { "\n```" } else { "" };
    format!("{new}{close}\n\n{previous}")
}

fn split_middle(text: &str) -> Option<(&str, &str)> {
    let mut cut = text.len() / 2;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let cut = cut.max(text.chars().next()?.len_utf8());
    (cut < text.len()).then(|| text.split_at(cut))
}

fn split_markdown_lines(text: &str) -> Option<(&str, &str)> {
    let middle = text.len() / 2;
    let nearest = |&i: &usize| i.abs_diff(middle);
    // Las líneas normales son independientes, pero una valla es una sola unidad.
    let mut offset = 0;
    let mut open = false;
    let lines = text.split_inclusive('\n').filter_map(|line| {
        offset += line.len();
        if fence(line).is_some() {
            open = !open;
        }
        (!open && offset < text.len()).then_some(offset)
    });
    let end = text.trim_end().len();
    let cut = lines.filter(|&i| i < end).min_by_key(nearest)?;
    let (a, b) = text.split_at(cut);
    Some((a.trim_end_matches('\n'), b))
}

fn isolated_code_block(text: &str) -> Option<(&str, &str)> {
    let (head, body) = text.trim_start_matches('\n').split_once('\n')?;
    let lang = fence(head)?;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        if fence(line).is_some() {
            return Some((
                lang,
                body[..offset].strip_suffix('\n').unwrap_or(&body[..offset]),
            ));
        }
        offset += line.len();
    }
    Some((lang, body))
}

fn code_language(lang: &str) -> String {
    lang.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_'))
        .collect()
}

fn split_markdown_inline(text: &str) -> Option<(String, String)> {
    let middle = text.len() / 2;
    let nearest = |&i: &usize| i.abs_diff(middle);

    let mut offset = 0;
    let mut boundary = None;
    let mut word = None;
    let mut only = None;
    for (raw, inner, style) in inline_parts(text) {
        offset += raw.len();
        only = Some((raw, inner, style));
        if offset < text.len() {
            if boundary.is_none_or(|old| nearest(&offset) < nearest(&old)) {
                boundary = Some(offset);
            }
            if raw.chars().last().is_some_and(char::is_whitespace)
                && word.is_none_or(|old| nearest(&offset) < nearest(&old))
            {
                word = Some(offset);
            }
        }
    }
    if let Some(cut) = word.filter(|i| nearest(i) <= middle / 2).or(boundary) {
        let (a, b) = text.split_at(cut);
        return Some((a.into(), b.into()));
    }
    let (raw, inner, style) = only?;
    // Reabre el formato, salvo los enlaces: no duplicamos su destino.
    if matches!(style, Inline::Link(_)) {
        return None;
    }
    let start = if matches!(style, Inline::Bold) { 2 } else { 1 };
    let (a, b) = if matches!(style, Inline::Bold | Inline::Italic) {
        split_markdown_inline(inner)?
    } else {
        let (a, b) = split_middle(inner)?;
        (a.to_owned(), b.to_owned())
    };
    let prefix = &raw[..start];
    let suffix = &raw[start + inner.len()..];
    Some((
        format!("{prefix}{a}{suffix}"),
        format!("{prefix}{b}{suffix}"),
    ))
}

/// Markdown de los bots → el HTML que admite Telegram: bloques de código (` ``` `) como
/// `<pre>`, código en línea, negritas, cursivas con `_`, enlaces http(s) y títulos (`#`) en
/// negrita. Todo lo demás se escapa.
fn render_markdown(md: &str) -> (String, String) {
    let mut out = String::with_capacity(md.len() + 32);
    let mut plain = String::with_capacity(md.len());
    let mut in_code = None;
    let mut code = Vec::new();
    let mut blank = false;
    for line in md.split('\n') {
        let t = line.trim_start();
        if let Some(fence) = fence(line) {
            match in_code.take() {
                None => {
                    in_code = Some(fence);
                    code.clear();
                }
                Some(lang) => {
                    let code = code.join("\n");
                    push_code_block(&mut out, lang, &code);
                    plain.push_str(&code);
                    out.push('\n');
                    plain.push('\n');
                }
            }
            continue;
        }
        if in_code.is_some() {
            code.push(line);
            continue;
        }
        if t.is_empty() {
            if !out.is_empty() && !blank {
                out.push('\n');
                plain.push('\n');
            }
            blank = true;
            continue;
        }
        blank = false;
        let heading = t.trim_start_matches('#');
        if t.starts_with('#') && heading.starts_with(' ') {
            out.push_str("<b>");
            render_inline(heading.trim(), &mut out, &mut plain);
            out.push_str("</b>");
        } else if let Some(item) = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.strip_prefix("+ "))
        {
            out.push_str("• ");
            plain.push_str("• ");
            render_inline(item.trim_start(), &mut out, &mut plain);
        } else if let Some((number, item)) = t.split_once(". ")
            && !number.is_empty()
            && number.bytes().all(|c| c.is_ascii_digit())
        {
            out.push_str(number);
            out.push_str(".\u{00a0}");
            plain.push_str(number);
            plain.push_str(". ");
            render_inline(item.trim_start(), &mut out, &mut plain);
        } else {
            render_inline(line, &mut out, &mut plain);
        }
        out.push('\n');
        plain.push('\n');
    }
    if let Some(lang) = in_code {
        // Bloque sin cerrar: se cierra.
        let code = code.join("\n");
        push_code_block(&mut out, lang, &code);
        plain.push_str(&code);
    }
    let html = out.trim_end();
    let breaks = out[html.len()..].bytes().filter(|&b| b == b'\n').count();
    for _ in 0..breaks {
        if plain.ends_with('\n') {
            plain.pop();
        }
    }
    (html.to_owned(), plain)
}

fn push_code_block(out: &mut String, lang: &str, code: &str) {
    let lang = code_language(lang);
    if lang.is_empty() {
        out.push_str("<pre>");
    } else {
        out.push_str(&format!("<pre><code class=\"language-{lang}\">"));
    }
    out.push_str(&escape_html(code));
    out.push_str(if lang.is_empty() {
        "</pre>"
    } else {
        "</code></pre>"
    });
}

enum Inline<'a> {
    Literal,
    Code,
    Bold,
    Italic,
    Link(&'a str),
}

/// Los límites entre elementos sirven tanto para renderizar como para trocear.
fn inline_parts(line: &str) -> impl Iterator<Item = (&str, &str, Inline<'_>)> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let rest = &line[i..];
        let first = rest.chars().next()?;
        let (len, inner, style) =
            if let Some((inner, _)) = rest.strip_prefix('`').and_then(|s| s.split_once('`')) {
                (inner.len() + 2, inner, Inline::Code)
            } else if let Some(mark) = ["**", "__"].into_iter().find(|mark| rest.starts_with(mark))
                && let Some((inner, _)) = rest[2..].split_once(mark)
                && !inner.is_empty()
            {
                (inner.len() + 4, inner, Inline::Bold)
            } else if let Some(s) = rest.strip_prefix('_')
                && line[..i]
                    .chars()
                    .next_back()
                    .is_none_or(char::is_whitespace)
                && let Some((inner, after)) = s.split_once('_')
                && !inner.is_empty()
                && after.chars().next().is_none_or(|n| !n.is_alphanumeric())
            {
                (inner.len() + 2, inner, Inline::Italic)
            } else if let Some((label, target)) =
                rest.strip_prefix('[').and_then(|s| s.split_once("]("))
                && let Some((href, _)) = target.split_once(')')
                && (href.starts_with("https://") || href.starts_with("http://"))
                && !href.contains(['"', '<', '>'])
                && !href.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                (label.len() + href.len() + 4, label, Inline::Link(href))
            } else {
                let len = first.len_utf8();
                (len, &rest[..len], Inline::Literal)
            };
        i += len;
        Some((&rest[..len], inner, style))
    })
}

fn render_inline(line: &str, html: &mut String, plain: &mut String) {
    for (_, inner, style) in inline_parts(line) {
        match style {
            Inline::Literal => {
                match inner {
                    "&" => html.push_str("&amp;"),
                    "<" => html.push_str("&lt;"),
                    ">" => html.push_str("&gt;"),
                    _ => html.push_str(inner),
                }
                plain.push_str(inner);
            }
            Inline::Bold => {
                html.push_str("<b>");
                render_inline(inner, html, plain);
                html.push_str("</b>");
            }
            Inline::Link(href) => {
                let target = escape_html(href);
                let label = (!inner.is_empty() && inner != href).then(|| inert_link_label(inner));
                if let Some(label) = &label {
                    html.push_str(&escape_html(label));
                    html.push_str(" (");
                    plain.push_str(label);
                    plain.push_str(" (");
                }
                html.push_str(&format!("<a href=\"{target}\">{target}</a>"));
                plain.push_str(href);
                if label.is_some() {
                    html.push(')');
                    plain.push(')');
                }
            }
            Inline::Italic => {
                html.push_str("<i>");
                render_inline(inner, html, plain);
                html.push_str("</i>");
            }
            Inline::Code => {
                html.push_str("<code>");
                html.push_str(&escape_html(inner));
                html.push_str("</code>");
                plain.push_str(inner);
            }
        }
    }
}

fn inert_link_label(label: &str) -> String {
    // Telegram detecta tanto URLs con esquema como dominios sin esquema, incluso sin HTML.
    label
        .replace("://", "[:]//")
        .replace('.', "[.]")
        .replace('。', "[。]")
        .replace('．', "[．]")
        .replace('｡', "[｡]")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markdown_to_html(md: &str) -> String {
        render_markdown(md).0
    }

    /// Token ficticio con la forma de uno de verdad, partido para los escáneres.
    pub(crate) const TOKEN: &str = concat!("123456", ":", "AAFakeTokenForTests_", "0123456789");

    #[test]
    fn tokens_are_checked_before_going_into_the_url() {
        assert!(valid_token(TOKEN));
        assert!(!valid_token("hola"));
        assert!(!valid_token(concat!("123456", ":", "short")));
        assert!(!valid_token(concat!(
            "12a456",
            ":",
            "AAFakeTokenForTests_0123"
        )));
        assert!(!valid_token(concat!(
            "123456",
            ":",
            "AAFake/../getMe?x=0123456789"
        )));
        assert!(Telegram::new(DEFAULT_API, SecretString::new("nada"), 0).is_err());
    }

    #[test]
    fn markdown_becomes_telegram_html() {
        assert_eq!(markdown_to_html("a < b & c"), "a &lt; b &amp; c");
        assert_eq!(
            markdown_to_html("**ojo** con `x<y` y _esto_"),
            "<b>ojo</b> con <code>x&lt;y</code> y <i>esto</i>"
        );
        assert_eq!(markdown_to_html("nombre_con_guiones"), "nombre_con_guiones");
        assert_eq!(markdown_to_html("## Título"), "<b>Título</b>");
        assert_eq!(
            markdown_to_html("```rust\nfn x() -> u8 { 1 < 2 }\n```\nfin"),
            "<pre><code class=\"language-rust\">fn x() -&gt; u8 { 1 &lt; 2 }</code></pre>\nfin"
        );
        assert_eq!(markdown_to_html("```\nsin cerrar"), "<pre>sin cerrar</pre>");
        assert_eq!(
            markdown_to_html("[PR](https://forja.example/pr/1) y [x](javascript:alert)"),
            "PR (<a href=\"https://forja.example/pr/1\">https://forja.example/pr/1</a>) y [x](javascript:alert)"
        );
    }

    #[test]
    fn replies_carry_the_quoted_passage_or_the_replied_text() {
        let reply = |extra: serde_json::Value| {
            let mut m = json!({
                "message_id": 5,
                "from": {"id": 42, "is_bot": false, "first_name": "Ana"},
                "chat": {"id": 42, "type": "private", "first_name": "Ana"},
                "date": 0,
                "text": "esto no",
                "reply_to_message": {"message_id": 4, "chat": {"id": 42, "type": "private"}, "date": 0, "text": "El informe sale el lunes y el resumen el martes"}
            });
            m.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let u: Update = serde_json::from_value(json!({"update_id": 9, "message": m})).unwrap();
            match to_inbound(u) {
                Some(Inbound::Message { quote, .. }) => quote,
                _ => panic!("mensaje"),
            }
        };
        assert_eq!(
            reply(json!({})).as_deref(),
            Some("El informe sale el lunes y el resumen el martes")
        );
        assert_eq!(
            reply(json!({"quote": {"text": "el resumen el martes", "position": 27}})).as_deref(),
            Some("el resumen el martes")
        );
    }

    #[test]
    fn updates_become_inbound_items() {
        let raw = json!({
            "update_id": 7,
            "message": {
                "message_id": 3,
                "from": {"id": 42, "is_bot": false, "first_name": "Ana", "last_name": "Prueba"},
                "chat": {"id": 42, "type": "private", "first_name": "Ana"},
                "date": 0,
                "caption": "mira",
                "reply_to_message": {"message_id": 2, "chat": {"id": 42, "type": "private"}, "date": 0},
                "photo": [{"file_id": "p1", "width": 1, "height": 1}, {"file_id": "p2", "width": 9, "height": 9, "file_size": 10}]
            }
        });
        let u: Update = serde_json::from_value(raw).unwrap();
        let Some(Inbound::Message {
            chat,
            sender,
            text,
            reply_to,
            quote,
            files,
            ..
        }) = to_inbound(u)
        else {
            panic!("mensaje");
        };
        assert_eq!(
            (chat.id.as_str(), chat.kind),
            ("42", GatewayChatKind::Direct)
        );
        assert_eq!(sender.name, "Ana Prueba");
        assert_eq!(text, "mira");
        assert_eq!(reply_to.as_deref(), Some("2"));
        assert_eq!(quote, None, "el mensaje al que contesta no tiene texto");
        assert_eq!(files.len(), 1);
        assert_eq!(
            (files[0].id.as_str(), files[0].kind),
            ("p2", FileKind::Photo)
        );
        // Un canal no se atiende.
        let raw = json!({"update_id": 8, "message": {"message_id": 1, "chat": {"id": -5, "type": "channel"}, "date": 0, "text": "x"}});
        assert!(to_inbound(serde_json::from_value(raw).unwrap()).is_none());
        let raw = json!({"update_id": 9, "callback_query": {"id": "cb", "from": {"id": 42, "first_name": "Ana"},
            "message": {"message_id": 5, "chat": {"id": -100, "type": "supergroup", "title": "Equipo"}, "date": 0}, "data": "q:1"}});
        let Some(Inbound::Button { chat, data, .. }) =
            to_inbound(serde_json::from_value(raw).unwrap())
        else {
            panic!("botón");
        };
        assert_eq!((chat.kind, data.as_str()), (GatewayChatKind::Group, "q:1"));
    }

    #[test]
    fn multipart_body_is_well_formed() {
        let (ct, body) = multipart(&[("chat_id", "1".into())], "document", "a\"b.txt", b"hola");
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8(body).unwrap();
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains("filename=\"a_b.txt\""));
        assert!(text.contains("\r\n\r\nhola\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }
    #[test]
    fn layout_quotes_untrusted_body_and_budgets_rendered_chunks() {
        let out = Outbound {
            telegram: Some(super::super::TelegramLayout {
                heading: "🦊 Nombre <ficticio>".into(),
                quote_body: true,
                ..Default::default()
            }),
            ..Outbound::markdown(
                "- [Guía](https://example.invalid/a?x=1&y=2)\n\n\n1. Prueba\n</blockquote>\n🧭 Otro · Permiso",
            )
        };
        let (html, plain) = render_layout(&out);
        assert!(html.starts_with("<b>🦊 Nombre &lt;ficticio&gt;</b>\n\n<blockquote>• Guía (<a"));
        assert!(html.contains("x=1&amp;y=2"));
        assert!(html.contains("1.\u{00a0}Prueba\n&lt;/blockquote&gt;"));
        assert_eq!(html.matches("</blockquote>").count(), 1);
        assert!(plain.contains("\n│ 🧭 Otro · Permiso"));
        let long = Outbound {
            text: format!("```rust\n{}\n```", "<&>🚲 ".repeat(2_000)),
            ..out
        };
        let chunks = layout_chunks(long, MAX_TEXT);
        assert!(chunks.len() > 2);
        for chunk in chunks {
            let (html, plain) = render_layout(&chunk);
            assert!(plain.encode_utf16().count() <= MAX_TEXT);
            assert_eq!(
                html.matches("<pre>").count(),
                html.matches("</pre>").count()
            );
            assert!(html.ends_with("</blockquote>"));
        }
    }

    #[test]
    fn split_code_never_reparses_literal_fences() {
        let code = format!("{}```{}\nb", "a".repeat(4_000), "<&>".repeat(1_332));
        let out = Outbound {
            telegram: Some(super::super::TelegramLayout {
                heading: "Novedades del equipo".into(),
                ..Default::default()
            }),
            ..Outbound::markdown(format!("```rust\n{code}\n```"))
        };
        let chunks = layout_chunks(out, MAX_TEXT);
        assert!(chunks.len() > 1);
        let mut html_body = String::new();
        let mut plain_body = String::new();
        for chunk in chunks {
            assert!(layout_fits(&chunk, MAX_TEXT));
            let (html, plain) = render_layout(&chunk);
            html_body.push_str(
                html.strip_prefix(
                    "<b>Novedades del equipo</b>\n\n<pre><code class=\"language-rust\">",
                )
                .unwrap()
                .strip_suffix("</code></pre>")
                .unwrap(),
            );
            plain_body.push_str(plain.strip_prefix("Novedades del equipo\n\n").unwrap());
        }
        assert_eq!(html_body, escape_html(&code));
        assert_eq!(plain_body, code);
    }

    #[test]
    fn layout_link_shows_and_budgets_the_actual_destination() {
        let target = "https://destino.invalid/a?x=1&y=2";
        let out = Outbound {
            telegram: Some(super::super::TelegramLayout {
                heading: "Novedades".into(),
                ..Default::default()
            }),
            ..Outbound::markdown(format!("[oficial.invalid]({target})"))
        };
        let (html, plain) = render_layout(&out);
        let escaped = escape_html(target);
        assert!(html.ends_with(&format!(
            "oficial[.]invalid (<a href=\"{escaped}\">{escaped}</a>)"
        )));
        assert_eq!(plain, format!("Novedades\n\noficial[.]invalid ({target})"));
        let max = plain.encode_utf16().count() - 1;
        assert!(!layout_fits(&out, max));
        let chunks = layout_chunks(out, max);
        assert!(chunks.iter().all(|chunk| layout_fits(chunk, max)));
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].telegram.as_ref().unwrap().link_document);
        assert_eq!(chunks[0].text, "oficial.invalid");
        assert_eq!(
            render_layout(&chunks[1]).1,
            format!("Novedades\n\n{target}")
        );
        let chunks = layout_chunks(
            Outbound {
                text: format!("[https://etiqueta.invalid]({target})"),
                ..chunks[1].clone()
            },
            target.len(),
        );
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].telegram.as_ref().unwrap().link_document);
        assert_eq!(chunks[0].text, "https://etiqueta.invalid");
        assert_eq!(render_layout(&chunks[1]).1, target);
    }

    async fn mock_html_retry(server: &wiremock::MockServer) {
        use wiremock::{
            Mock, Request, ResponseTemplate,
            matchers::{method, path},
        };

        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .and(|r: &Request| r.body_json::<Value>().unwrap()["parse_mode"] == "HTML")
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "ok": false, "error_code": 400, "description": "Bad Request: can't parse entities"
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendMessage")))
            .and(|r: &Request| r.body_json::<Value>().unwrap()["parse_mode"].is_null())
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok":true,"result":{"message_id":123}})),
            )
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn short_link_has_only_the_destination_even_without_html() {
        let server = wiremock::MockServer::start().await;
        mock_html_retry(&server).await;
        let gw = Telegram::new(&server.uri(), SecretString::new(TOKEN), 0).unwrap();
        let label = "https://ejemplo.com/borrador";
        let target = "https://ejemplo.com/final";
        let out = Outbound {
            telegram: Some(super::super::TelegramLayout {
                heading: "Novedades".into(),
                ..Default::default()
            }),
            ..Outbound::markdown(format!("Informe: [{label}]({target})"))
        };
        let chunks = layout_chunks(out, MAX_TEXT);
        assert_eq!(chunks.len(), 1);
        gw.send("42", &chunks[0]).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let [styled, fallback] = requests.as_slice() else {
            panic!("se esperaba un mensaje HTML y su reintento");
        };
        let styled: Value = styled.body_json().unwrap();
        let fallback: Value = fallback.body_json().unwrap();
        let visible_label = "https[:]//ejemplo[.]com/borrador";
        assert_eq!(styled["parse_mode"], "HTML");
        assert_eq!(
            styled["text"],
            format!(
                "<b>Novedades</b>\n\nInforme: {visible_label} (<a href=\"{target}\">{target}</a>)"
            )
        );
        assert!(fallback["parse_mode"].is_null());
        assert_eq!(
            fallback["text"],
            format!("Novedades\n\nInforme: {visible_label} ({target})")
        );
    }

    #[tokio::test]
    async fn oversized_link_sends_no_clickable_fragment_even_without_html() {
        let href = format!(
            "https://example.invalid/{}?x=1&y=2",
            "otro.invalid/".repeat(350)
        );
        let label = format!(
            "Consulta https://etiqueta.invalid/{} 🚲",
            "á".repeat(MAX_TEXT)
        );
        assert_oversized_link_sends_document("**", &label, &href).await;
    }

    #[tokio::test]
    async fn oversized_italic_link_sends_complete_destination_only_in_document() {
        let href = format!("https://ejemplo.com/{}", "a".repeat(4500));
        assert_oversized_link_sends_document("_", "Guía", &href).await;
    }

    async fn assert_oversized_link_sends_document(mark: &str, label: &str, href: &str) {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };

        let server = MockServer::start().await;
        mock_html_retry(&server).await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{TOKEN}/sendDocument")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok":true,"result":{"message_id":122}})),
            )
            .mount(&server)
            .await;
        let gw = Telegram::new(&server.uri(), SecretString::new(TOKEN), 0).unwrap();
        let out = Outbound {
            telegram: Some(super::super::TelegramLayout {
                heading: "Novedades".into(),
                ..Default::default()
            }),
            ..Outbound::markdown(format!("{mark}[{label}]({href}){mark}"))
        };
        let chunks = layout_chunks(out, MAX_TEXT);
        for chunk in &chunks {
            gw.send("42", chunk).await.unwrap();
        }
        let requests = server.received_requests().await.unwrap();
        let [document, styled, fallback] = requests.as_slice() else {
            panic!("se esperaba un documento, un aviso HTML y su reintento");
        };
        assert!(document.url.path().ends_with("/sendDocument"));
        assert!(styled.url.path().ends_with("/sendMessage"));
        assert!(fallback.url.path().ends_with("/sendMessage"));
        let content_type = document.headers["content-type"].to_str().unwrap();
        let boundary = content_type
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap();
        let body = std::str::from_utf8(&document.body).unwrap();
        let (fields, file) = body.split_once("filename=\"enlace.txt\"").unwrap();
        assert!(!fields.contains("parse_mode"));
        assert!(!fields.contains("https://"));
        let (_, file) = file.split_once("\r\n\r\n").unwrap();
        let file = file
            .strip_suffix(&format!("\r\n--{boundary}--\r\n"))
            .unwrap();
        assert_eq!(file.as_bytes(), format!("{label}\n{href}").as_bytes());
        let styled: Value = styled.body_json().unwrap();
        let fallback: Value = fallback.body_json().unwrap();
        let notice = "El destino completo está en el archivo adjunto.";
        assert_eq!(styled["parse_mode"], "HTML");
        assert_eq!(styled["text"], format!("<b>Novedades</b>\n\n{notice}"));
        assert!(fallback["parse_mode"].is_null());
        assert_eq!(fallback["text"], format!("Novedades\n\n{notice}"));
    }

    #[test]
    fn layout_counts_visible_utf16_and_keeps_blocks_separate_when_editing() {
        let out = Outbound {
            telegram: Some(super::super::TelegramLayout {
                heading: "🦊".into(),
                ..Default::default()
            }),
            ..Outbound::markdown(format!("**<&🚲**{}", "&".repeat(MAX_TEXT - 8)))
        };
        let (html, plain) = render_layout(&out);
        assert!(html.len() > MAX_TEXT);
        assert_eq!(plain.encode_utf16().count(), MAX_TEXT);
        assert_eq!(layout_chunks(out.clone(), MAX_TEXT), vec![out.clone()]);
        let chunks = layout_chunks(out, MAX_TEXT - 1);
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|chunk| layout_fits(chunk, MAX_TEXT - 1)));
        assert!(render_layout(&chunks[0]).0.contains("<b>&lt;&amp;🚲</b>"));

        assert_eq!(
            render_markdown(&join_markdown("```\na < b", "**Anterior**")),
            (
                "<pre>a &lt; b</pre>\n\n<b>Anterior</b>".into(),
                "a < b\n\nAnterior".into()
            )
        );
    }
}
