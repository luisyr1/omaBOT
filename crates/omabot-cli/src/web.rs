//! Servidor local para la interfaz web y puente de una lista cerrada de peticiones.

use std::{
    fs,
    io::Read,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{
    Method, Request as HttpRequest, Response as HttpResponse, StatusCode,
    body::Bytes,
    header::{self, HeaderName, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use omabot_proto::{
    ClientMessage, Delivery, Event, Reply, Request, SendMode, ServerMessage, to_line,
};
use omabot_transport::{LocalStream, Stream};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::WebSocketConfig as WsConfig},
};

// Admite el base64 del adjunto máximo del escritorio (50 MiB) y el mismo límite de descarga.
const MAX_WS_MESSAGE: usize = 70 * 1024 * 1024;
const MAX_WS_REQUEST: usize = omabot_proto::DEFAULT_MAX_LINE;
const MAX_ATTACHMENT_PREVIEW: u64 = 20 * 1024 * 1024;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self' ws://127.0.0.1 ws://localhost; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

#[derive(Serialize)]
struct Accepted {
    message_id: String,
    channel_id: String,
    bot_id: String,
    reply_id: String,
    responders: Vec<omabot_proto::Responder>,
    delivery: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Clone)]
struct Config {
    token: Arc<[u8]>,
    root: Option<Arc<PathBuf>>,
    port: u16,
    socket: PathBuf,
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (port, folder, open) = parse_args(args)?;
    let root = if folder.is_some() || EMBEDDED_WEB.is_empty() {
        let root = folder.unwrap_or_else(default_folder);
        let root = fs::canonicalize(&root).map_err(|_| {
        format!("No se encuentra la interfaz web en {}. Instálala con el instalador de omaBOT o indica --carpeta.", root.display())
    })?;
        if !root.is_dir() || !root.join("index.html").is_file() {
            return Err(
            "La carpeta de la interfaz web no contiene index.html; reinstálala o indica --carpeta."
                .into(),
        );
        }
        Some(Arc::new(root))
    } else {
        None
    };
    let mut token = [0_u8; 32];
    fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut token))
        .map_err(|_| "No se pudo generar el token local de acceso.".to_owned())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|_| "No se pudo iniciar el servidor web local.".to_owned())?;
    runtime.block_on(async move {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|_| "No se pudo abrir el puerto local solicitado.".to_owned())?;
        let actual_port = listener.local_addr().map_err(|_| "No se pudo consultar el puerto local.".to_owned())?.port();
        let cfg = Config {
            token: Arc::from(hex(&token).into_bytes()),
            root,
            port: actual_port,
            socket: omabot_proto::paths::socket_path(),
        };
        println!("Interfaz web local: http://127.0.0.1:{actual_port}/#t={}", hex(&token));
        if open {
            let _ = std::process::Command::new("xdg-open")
                .arg(format!("http://127.0.0.1:{actual_port}/#t={}", hex(&token)))
                .status();
        }
        tokio::select! {
            _ = async {
                loop {
                    let (stream, _) = listener.accept().await.map_err(|_| "No se pudo aceptar una conexión local.".to_owned())?;
                    let cfg = cfg.clone();
                    tokio::spawn(async move {
                        let service = service_fn(move |request| handle(request, cfg.clone()));
                        let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).with_upgrades().await;
                    });
                }
                #[allow(unreachable_code)]
                Ok::<(), String>(())
            } => Ok(()),
            _ = tokio::signal::ctrl_c() => Ok(()),
        }
    })
}

fn parse_args(args: &[String]) -> Result<(u16, Option<PathBuf>, bool), String> {
    let mut port = 0;
    let mut folder = None;
    let mut open = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--puerto" => {
                i += 1;
                port = args
                    .get(i)
                    .ok_or("Falta el número de --puerto.")?
                    .parse()
                    .map_err(|_| "Puerto inválido.")?;
                if port == 0 {
                    return Err("El puerto debe estar entre 1 y 65535.".into());
                }
            }
            "--carpeta" => {
                i += 1;
                folder = Some(PathBuf::from(
                    args.get(i).ok_or("Falta la ruta de --carpeta.")?.as_str(),
                ));
            }
            "--abrir" => open = true,
            _ => return Err("Uso: omabot web [--puerto N] [--carpeta DIR] [--abrir]".into()),
        }
        i += 1;
    }
    Ok((port, folder, open))
}

fn default_folder() -> PathBuf {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    default_folder_from(std::env::current_exe().ok().as_deref(), &data_home)
}

fn default_folder_from(executable: Option<&Path>, data_home: &Path) -> PathBuf {
    executable
        .and_then(Path::parent)
        .map(|parent| parent.join("web"))
        .filter(|folder| folder.is_dir() && folder.join("index.html").is_file())
        .unwrap_or_else(|| data_home.join("omabot-web"))
}

async fn handle(
    req: HttpRequest<hyper::body::Incoming>,
    cfg: Config,
) -> Result<HttpResponse<Full<Bytes>>, hyper::Error> {
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|host| host_allowed(host, cfg.port));
    if !host_ok {
        return Ok(response(StatusCode::FORBIDDEN, "Host inválido"));
    }
    if req.uri().path() == "/ws" {
        if req.method() != Method::GET || !is_websocket(&req) {
            return Ok(response(
                StatusCode::BAD_REQUEST,
                "Solicitud WebSocket inválida",
            ));
        }
        let origin_ok = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|origin| origin_allowed(origin, cfg.port));
        if !origin_ok {
            return Ok(response(StatusCode::FORBIDDEN, "Origin inválido"));
        }
        let Some(key) = req
            .headers()
            .get("sec-websocket-key")
            .and_then(|value| value.to_str().ok())
        else {
            return Ok(response(
                StatusCode::BAD_REQUEST,
                "Clave WebSocket inválida",
            ));
        };
        let accept = derive_accept_key(key.as_bytes());
        let on_upgrade = hyper::upgrade::on(req);
        let cfg2 = cfg.clone();
        tokio::spawn(async move {
            if let Ok(upgraded) = on_upgrade.await {
                let ws_cfg = WsConfig::default()
                    .max_message_size(Some(MAX_WS_MESSAGE))
                    .max_frame_size(Some(MAX_WS_MESSAGE));
                let ws = WebSocketStream::from_raw_socket(
                    TokioIo::new(upgraded),
                    tokio_tungstenite::tungstenite::protocol::Role::Server,
                    Some(ws_cfg),
                )
                .await;
                websocket(ws, cfg2).await;
            }
        });
        let mut res = response(StatusCode::SWITCHING_PROTOCOLS, "");
        res.headers_mut()
            .insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        res.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        if let Ok(value) = HeaderValue::from_str(&accept) {
            res.headers_mut().insert("sec-websocket-accept", value);
        }
        return Ok(res);
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return Ok(response(
            StatusCode::METHOD_NOT_ALLOWED,
            "Método no permitido",
        ));
    }
    if req.headers().get(header::TRANSFER_ENCODING).is_some()
        || req
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v != "0")
    {
        return Ok(response(
            StatusCode::BAD_REQUEST,
            "No se admite un cuerpo en esta solicitud",
        ));
    }
    let path = req.uri().path().to_owned();
    let head_only = req.method() == Method::HEAD;
    let _ = req.into_body();
    let Some((file, bytes)) = static_content(
        cfg.root.as_deref().map(PathBuf::as_path),
        &path,
        EMBEDDED_WEB,
    ) else {
        return Ok(response(StatusCode::NOT_FOUND, "No encontrado"));
    };
    let mut out = response(StatusCode::OK, "");
    *out.body_mut() = Full::new(Bytes::from(if head_only { Vec::new() } else { bytes }));
    out.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&file)),
    );
    secure_headers(&mut out, cfg.port);
    Ok(out)
}

fn is_websocket(req: &HttpRequest<hyper::body::Incoming>) -> bool {
    req.headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
        && req
            .headers()
            .get("sec-websocket-version")
            .and_then(|v| v.to_str().ok())
            == Some("13")
        && req.headers().contains_key("sec-websocket-key")
}
fn host_allowed(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}
fn origin_allowed(origin: &str, port: u16) -> bool {
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

fn static_file(root: &Path, path: &str) -> Option<PathBuf> {
    let relative = relative_path(path)?;
    let candidate = Path::new(&relative);
    let resolved = fs::canonicalize(root.join(candidate)).ok()?;
    resolved.starts_with(root).then_some(resolved)
}

fn relative_path(path: &str) -> Option<String> {
    let decoded = percent_decode(path)?;
    let relative = decoded.strip_prefix('/')?;
    let relative = if relative.is_empty() {
        "index.html"
    } else {
        relative
    };
    let candidate = Path::new(relative);
    if candidate
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    Some(relative.to_owned())
}

fn static_content(
    root: Option<&Path>,
    path: &str,
    assets: &[(&str, &[u8])],
) -> Option<(PathBuf, Vec<u8>)> {
    if let Some(root) = root {
        let file = static_file(root, path)?;
        let bytes = fs::read(&file).ok()?;
        Some((file, bytes))
    } else {
        let relative = relative_path(path)?;
        let bytes = assets.iter().find(|(name, _)| *name == relative)?.1;
        Some((PathBuf::from(relative), bytes.to_vec()))
    }
}

#[cfg(test)]
#[test]
fn embedded_assets_use_exact_safe_paths() {
    let assets: &[(&str, &[u8])] = &[("index.html", b"inicio"), ("assets/app.js", b"app")];
    assert_eq!(static_content(None, "/", assets).unwrap().1, b"inicio");
    assert_eq!(
        static_content(None, "/assets/app.js", assets).unwrap().1,
        b"app"
    );
    for path in ["/../index.html", "/%2e%2e/index.html", "/desconocido"] {
        assert!(static_content(None, path, assets).is_none());
    }
    assert!(static_content(None, "/", &[]).is_none());
}

fn percent_decode(path: &str) -> Option<String> {
    let mut out = Vec::with_capacity(path.len());
    let bytes = path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let a = *bytes.get(i + 1)?;
            let b = *bytes.get(i + 2)?;
            out.push((hex_digit(a)? << 4) | hex_digit(b)?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|x| x.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn response(status: StatusCode, text: &str) -> HttpResponse<Full<Bytes>> {
    let mut r = HttpResponse::new(Full::new(Bytes::from(text.to_owned())));
    *r.status_mut() = status;
    secure_headers(&mut r, 0);
    r
}
fn secure_headers(r: &mut HttpResponse<Full<Bytes>>, port: u16) {
    r.headers_mut().insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_str(
            &CSP.replace("ws://127.0.0.1", &format!("ws://127.0.0.1:{port}"))
                .replace("ws://localhost", &format!("ws://localhost:{port}")),
        )
        .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'")),
    );
    r.headers_mut().insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    r.headers_mut().insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn websocket<S>(mut ws: WebSocketStream<S>, cfg: Config)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let first = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next())
        .await
        .ok()
        .flatten();
    let auth = match first.and_then(Result::ok) {
        Some(Message::Text(text)) if text.len() <= 256 => serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("auth").and_then(Value::as_str).map(str::to_owned)),
        _ => None,
    };
    let valid = auth
        .as_deref()
        .is_some_and(|candidate| token_matches(candidate.as_bytes(), &cfg.token));
    if !valid {
        let _ = ws.close(None).await;
        return;
    }
    let _ = ws
        .send(Message::Text(
            json!({"event":"omabot:connection","payload":{"state":"connecting"}})
                .to_string()
                .into(),
        ))
        .await;
    let socket = cfg.socket.clone();
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Value>(64);
    tokio::spawn(event_pump(socket, out_tx.clone()));
    loop {
        tokio::select! {
            Some(value) = out_rx.recv() => { if sink.send(Message::Text(value.to_string().into())).await.is_err() { break; } }
            frame = stream.next() => match frame {
                Some(Ok(Message::Text(text))) if text.len() <= MAX_WS_MESSAGE => {
                    let value = match serde_json::from_str::<Value>(&text) { Ok(v) => v, Err(_) => { continue; } };
                    let id = value.get("id").cloned().unwrap_or(Value::Null);
                    let cmd = value.get("cmd").and_then(Value::as_str).unwrap_or("");
                    if text.len() > MAX_WS_REQUEST && cmd != "upload_attachment" {
                        if sink.send(Message::Text(json!({"id":id,"err":"La solicitud supera el tamaño permitido."}).to_string().into())).await.is_err() { break; }
                        continue;
                    }
                    let result = dispatch(cmd, value.get("args").cloned().unwrap_or_else(|| json!({})), &cfg).await;
                    let response = match result { Ok(ok) => json!({"id":id,"ok":ok}), Err(err) => json!({"id":id,"err":err}) };
                    if sink.send(Message::Text(response.to_string().into())).await.is_err() { break; }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(Message::Ping(data))) => { let _ = sink.send(Message::Pong(data)).await; }
                _ => {}
            }
        }
    }
}

fn token_matches(candidate: &[u8], expected: &[u8]) -> bool {
    if candidate.len() != expected.len() {
        return false;
    }
    candidate
        .iter()
        .zip(expected)
        .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

async fn dispatch(cmd: &str, args: Value, cfg: &Config) -> Result<Value, String> {
    if cmd == "connection" {
        return match daemon_request(&cfg.socket, Request::Status).await {
            Ok(status) => Ok(
                json!({"state":"connected","socket":cfg.socket,"daemon_version":status.get("daemon_version"),"capabilities":[],"error":null}),
            ),
            Err(error) => Ok(
                json!({"state":"disconnected","socket":cfg.socket,"daemon_version":null,"capabilities":[],"error":error}),
            ),
        };
    }
    if cmd == "upload_attachment" {
        let (name, mime, bytes) = upload_attachment_args(&args)?;
        if bytes.len() as u64 > omabot_proto::DEFAULT_MAX_ATTACHMENT_BYTES {
            return Err("El fichero supera el límite permitido.".into());
        }
        if bytes.is_empty() {
            let reply = daemon_request(
                &cfg.socket,
                Request::UploadAttachment {
                    upload_id: None,
                    name,
                    mime,
                    size: 0,
                    offset: 0,
                    data: String::new(),
                    last: true,
                },
            )
            .await?;
            return Ok(reply.get("attachment").cloned().unwrap_or(reply));
        }
        let size = bytes.len() as u64;
        let mut upload_id = None;
        let mut reply = Value::Null;
        for (index, chunk) in bytes.chunks(omabot_proto::UPLOAD_CHUNK_SIZE).enumerate() {
            let last = (index + 1) * omabot_proto::UPLOAD_CHUNK_SIZE >= bytes.len();
            let req = Request::UploadAttachment {
                upload_id,
                name: if index == 0 {
                    name.clone()
                } else {
                    String::new()
                },
                mime: if index == 0 { mime.clone() } else { None },
                size,
                offset: (index * omabot_proto::UPLOAD_CHUNK_SIZE) as u64,
                data: STANDARD.encode(chunk),
                last,
            };
            reply = daemon_request(&cfg.socket, req).await?;
            if !last {
                upload_id = Some(
                    reply
                        .get("upload_id")
                        .and_then(Value::as_str)
                        .ok_or("Respuesta de subida inválida.")?
                        .parse()
                        .map_err(|_| "Respuesta de subida inválida.")?,
                );
            }
        }
        return Ok(reply.get("attachment").cloned().unwrap_or(reply));
    }
    if cmd == "attachment_bytes" {
        let id = args
            .get("id")
            .and_then(Value::as_str)
            .ok_or("Falta el identificador del adjunto.")?
            .parse()
            .map_err(|_| "Identificador de adjunto inválido.")?;
        let mut offset = 0_u64;
        let mut bytes = Vec::new();
        loop {
            let reply = daemon_request(
                &cfg.socket,
                Request::GetAttachment {
                    id,
                    offset,
                    length: None,
                },
            )
            .await?;
            let attachment_size = reply
                .get("attachment")
                .and_then(|attachment| attachment.get("size"))
                .and_then(Value::as_u64)
                .ok_or("Respuesta de adjunto inválida.")?;
            let data = reply
                .get("data")
                .and_then(Value::as_str)
                .ok_or("Respuesta de adjunto inválida.")?;
            let chunk = STANDARD
                .decode(data)
                .map_err(|_| "Respuesta de adjunto inválida.".to_owned())?;
            check_preview_size(bytes.len(), chunk.len(), attachment_size)?;
            bytes.extend(chunk);
            offset = bytes.len() as u64;
            if reply.get("eof").and_then(Value::as_bool).unwrap_or(true) {
                break;
            }
        }
        return Ok(attachment_bytes_value(bytes));
    }
    let request = match cmd {
        "status" => Request::Status,
        "list_bots" => Request::ListBots,
        "list_channels" => Request::ListChannels,
        "list_messages" => Request::ListMessages {
            channel: args
                .get("channel")
                .and_then(Value::as_str)
                .ok_or("Falta el canal.")?
                .to_owned(),
            limit: args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|v| {
                    u32::try_from(v).map_err(|_| "El límite solicitado no es válido.".to_owned())
                })
                .transpose()?,
        },
        "bot_states" => Request::BotStates,
        "send_message" => send_message_request(&args)?,
        "request" | "request_structured" => {
            let request: Request =
                match serde_json::from_value(args.get("req").cloned().ok_or("Falta req.")?) {
                    Ok(request) => request,
                    Err(_) => {
                        eprintln!("omabot web: petición de protocolo rechazada (tipo inválido)");
                        return Err("La petición no es válida.".to_owned());
                    }
                };
            request
        }
        _ => return Err("Este comando no está disponible en la versión web.".into()),
    };
    let reply = daemon_request(&cfg.socket, request).await?;
    if cmd == "send_message" {
        let reply: Reply = serde_json::from_value(reply)
            .map_err(|_| "Respuesta no válida de omabotd.".to_owned())?;
        return serde_json::to_value(accepted(reply)?)
            .map_err(|_| "No se pudo preparar la respuesta de envío.".to_owned());
    }
    match cmd {
        "list_bots" => Ok(reply.get("bots").cloned().unwrap_or(Value::Null)),
        "list_channels" => Ok(reply.get("channels").cloned().unwrap_or(Value::Null)),
        "list_messages" => Ok(reply.get("messages").cloned().unwrap_or(Value::Null)),
        "bot_states" => Ok(reply.get("states").cloned().unwrap_or(Value::Null)),
        _ => Ok(reply),
    }
}

fn required_string(args: &Value, name: &str) -> Result<String, String> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("Falta el campo {name}."))
}

fn send_message_request(args: &Value) -> Result<Request, String> {
    let channel = required_string(args, "channel")?;
    let text = required_string(args, "text")?;
    let attachments = args
        .get("attachments")
        .cloned()
        .map(serde_json::from_value::<Vec<omabot_proto::AttachmentId>>)
        .transpose()
        .map_err(|_| "La lista de adjuntos no es válida.".to_owned())?
        .unwrap_or_default();
    let mode = args
        .get("mode")
        .cloned()
        .map(serde_json::from_value::<SendMode>)
        .transpose()
        .map_err(|_| "El modo de envío no es válido.".to_owned())?
        .unwrap_or_default();
    let in_reply_to = args
        .get("inReplyTo")
        .filter(|value| !value.is_null())
        .cloned()
        .map(serde_json::from_value::<omabot_proto::MessageId>)
        .transpose()
        .map_err(|_| "La referencia de respuesta no es válida.".to_owned())?;
    let client_id = optional_string(args, "clientId")?;
    let effort = optional_string(args, "effort")?;
    Ok(Request::SendMessage {
        in_reply_to,
        client_id,
        channel,
        text,
        attachments,
        mode,
        effort,
    })
}

fn optional_string(args: &Value, name: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("El campo {name} no es válido.")),
    }
}

fn accepted(reply: Reply) -> Result<Accepted, String> {
    let make = |message_id: String,
                channel_id: String,
                bot_id: String,
                reply_id: String,
                responders: Vec<omabot_proto::Responder>,
                delivery: &'static str,
                note: Option<String>| Accepted {
        message_id,
        channel_id,
        bot_id,
        reply_id,
        responders,
        delivery,
        note,
    };
    Ok(match reply {
        Reply::MessageAccepted {
            message_id,
            channel_id,
            bot_id,
            reply_id,
            responders,
            delivery,
            note,
        } => make(
            message_id.to_string(),
            channel_id.to_string(),
            bot_id.to_string(),
            reply_id.to_string(),
            responders,
            match delivery {
                Delivery::Started => "started",
                Delivery::Queued => "queued",
                Delivery::Steered => "steered",
            },
            note,
        ),
        Reply::TurnsCancelled { .. } => make(
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            Vec::new(),
            "stopped",
            None,
        ),
        Reply::ContextCompaction { message } => make(
            message.id.to_string(),
            message.channel_id.to_string(),
            String::new(),
            String::new(),
            Vec::new(),
            "stopped",
            Some("Contexto compactado. Puedes ver el resumen en el chat.".into()),
        ),
        Reply::SchedulerResumed { was_paused } => make(
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            Vec::new(),
            "stopped",
            Some(
                if was_paused {
                    "Rutinas y rondas reanudadas."
                } else {
                    "Las rutinas y las rondas no estaban en pausa."
                }
                .into(),
            ),
        ),
        Reply::Stopped { stop } => make(
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            Vec::new(),
            "stopped",
            Some(stop.describe()),
        ),
        _ => return Err("Respuesta inesperada al enviar el mensaje.".into()),
    })
}

async fn daemon_request(socket: &Path, request: Request) -> Result<Value, String> {
    let kind = request_kind(&request);
    let result = daemon_request_inner(socket, request).await;
    if result.is_err() {
        eprintln!("omabot web: fallo en Request::{kind}");
    }
    result
}

fn request_kind(request: &Request) -> String {
    serde_json::to_value(request)
        .ok()
        .and_then(|value| value.get("type").and_then(Value::as_str).map(str::to_owned))
        .filter(|kind| {
            kind.len() <= 64
                && kind
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
        })
        .unwrap_or_else(|| "unknown".into())
}

fn attachment_bytes_value(bytes: Vec<u8>) -> Value {
    Value::String(STANDARD.encode(bytes))
}

fn check_preview_size(
    current_size: usize,
    chunk_size: usize,
    attachment_size: u64,
) -> Result<(), String> {
    if attachment_size > MAX_ATTACHMENT_PREVIEW
        || current_size.saturating_add(chunk_size) as u64 > MAX_ATTACHMENT_PREVIEW
    {
        return Err("El adjunto es demasiado grande para la vista previa.".into());
    }
    Ok(())
}

fn upload_attachment_args(args: &Value) -> Result<(String, Option<String>, Vec<u8>), String> {
    let name = required_string(args, "name")?;
    let mime = match args.get("mime") {
        Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        _ => return Err("El tipo MIME del fichero no es válido.".into()),
    };
    let data = STANDARD
        .decode(
            args.get("data")
                .and_then(Value::as_str)
                .ok_or("Faltan los datos del fichero.")?,
        )
        .map_err(|_| "Los datos del fichero no son válidos.".to_owned())?;
    Ok((name, mime, data))
}

async fn daemon_request_inner(socket: &Path, request: Request) -> Result<Value, String> {
    let stream = Stream::connect(socket)
        .await
        .map_err(|_| "No se pudo conectar con omabotd.".to_owned())?;
    let (reader, writer) = stream.into_split();
    daemon_request_on_io(reader, writer, request).await
}

async fn daemon_request_on_io<R, W>(
    reader: R,
    mut writer: W,
    request: Request,
) -> Result<Value, String>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut reader = tokio::io::BufReader::new(reader);
    let hello = ClientMessage {
        id: 1,
        req: Request::Hello {
            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
            client: "omabot-web".into(),
            client_version: None,
        },
    };
    tokio::io::AsyncWriteExt::write_all(&mut writer, to_line(&hello).as_bytes())
        .await
        .map_err(|_| "No se pudo enviar la petición al daemon.".to_owned())?;
    let mut line = String::new();
    let _ = tokio::io::AsyncBufReadExt::read_line(
        &mut tokio::io::BufReader::new(&mut reader),
        &mut line,
    )
    .await;
    let req = ClientMessage {
        id: 2,
        req: request,
    };
    tokio::io::AsyncWriteExt::write_all(&mut writer, to_line(&req).as_bytes())
        .await
        .map_err(|_| "No se pudo enviar la petición al daemon.".to_owned())?;
    loop {
        line.clear();
        tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line)
            .await
            .map_err(|_| "Se perdió la conexión con omabotd.".to_owned())?;
        if line.is_empty() {
            return Err("omabotd cerró la conexión.".into());
        }
        if let Ok(ServerMessage::Reply { id: 2, reply }) =
            serde_json::from_str::<ServerMessage>(&line)
        {
            if let Reply::Error { message, .. } = reply {
                return Err(message);
            }
            return serde_json::to_value(reply)
                .map_err(|_| "Respuesta no válida de omabotd.".into());
        }
    }
}

async fn event_pump(socket: PathBuf, out: tokio::sync::mpsc::Sender<Value>) {
    let Ok(stream) = Stream::connect(&socket).await else {
        let _ = out.send(json!({"event":"omabot:connection","payload":{"state":"disconnected","socket":socket,"daemon_version":null,"capabilities":[],"error":"No se pudo conectar con omabotd."}})).await;
        return;
    };
    let (reader, writer) = stream.into_split();
    event_pump_on_io(reader, writer, socket, out).await;
}

async fn event_pump_on_io<R, W>(
    reader: R,
    mut writer: W,
    socket: PathBuf,
    out: tokio::sync::mpsc::Sender<Value>,
) where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let _ = out.send(json!({"event":"omabot:connection","payload":{"state":"connected","socket":socket,"daemon_version":null,"capabilities":[],"error":null}})).await;
    let hello = ClientMessage {
        id: 1,
        req: Request::Hello {
            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
            client: "omabot-web".into(),
            client_version: None,
        },
    };
    if tokio::io::AsyncWriteExt::write_all(&mut writer, to_line(&hello).as_bytes())
        .await
        .is_err()
    {
        return;
    }
    let subscribe = ClientMessage {
        id: 2,
        req: Request::Subscribe { after_seq: None },
    };
    if tokio::io::AsyncWriteExt::write_all(&mut writer, to_line(&subscribe).as_bytes())
        .await
        .is_err()
    {
        return;
    }
    let mut reader = tokio::io::BufReader::new(reader);
    let mut line = String::new();
    loop {
        line.clear();
        if tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line)
            .await
            .unwrap_or(0)
            == 0
        {
            break;
        }
        if let Ok(ServerMessage::Event { event, .. }) = serde_json::from_str::<ServerMessage>(&line)
            && !matches!(event, Event::Unknown)
            && let Ok(payload) = serde_json::to_value(event)
            && out
                .send(json!({"event":"omabot:event","payload":payload}))
                .await
                .is_err()
        {
            break;
        }
    }
    let _ = out.send(json!({"event":"omabot:connection","payload":{"state":"disconnected","socket":socket,"daemon_version":null,"capabilities":[],"error":"Se perdió la conexión con omabotd."}})).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_comparison_checks_full_value() {
        let expected = hex(&[17_u8; 32]);
        assert!(token_matches(expected.as_bytes(), expected.as_bytes()));
        let mut wrong = expected.clone();
        wrong.replace_range(0..1, "f");
        assert!(!token_matches(
            wrong.as_bytes(),
            hex(&[17_u8; 32]).as_bytes()
        ));
        assert!(!token_matches(
            &expected.as_bytes()[..62],
            expected.as_bytes()
        ));
    }
    #[test]
    fn attachment_bytes_response_is_direct_base64_string() {
        assert_eq!(
            attachment_bytes_value(vec![0, 255]),
            Value::String("AP8=".into())
        );
    }
    #[test]
    fn attachment_preview_limit_applies_to_the_final_chunk() {
        assert!(
            check_preview_size(
                MAX_ATTACHMENT_PREVIEW as usize - 1,
                2,
                MAX_ATTACHMENT_PREVIEW,
            )
            .is_err()
        );
        assert!(check_preview_size(0, 0, MAX_ATTACHMENT_PREVIEW + 1).is_err());
    }
    #[test]
    fn web_args_match_the_contract_shared_with_cut_a() {
        let (name, mime, data) = upload_attachment_args(&json!({
            "name": "x.png",
            "mime": "image/png",
            "data": "AP8="
        }))
        .unwrap();
        assert_eq!(name, "x.png");
        assert_eq!(mime.as_deref(), Some("image/png"));
        assert_eq!(data, vec![0, 255]);
        assert!(upload_attachment_args(&json!({"bytes":"AP8="})).is_err());

        let id = "00000000-0000-0000-0000-000000000001";
        let request = send_message_request(&json!({
            "channel": "#general",
            "text": "hola",
            "attachments": [id],
            "mode": "steer",
            "inReplyTo": id,
            "clientId": "web-client",
            "effort": "high"
        }))
        .unwrap();
        assert_eq!(request_kind(&request), "send_message");
        assert!(matches!(
            request,
            Request::SendMessage {
                channel,
                text,
                attachments,
                mode: SendMode::Steer,
                in_reply_to: Some(_),
                client_id: Some(client_id),
                effort: Some(effort),
            } if channel == "#general"
                && text == "hola"
                && attachments.len() == 1
                && client_id == "web-client"
                && effort == "high"
        ));

        let stop = omabot_proto::StopSummary::default();
        let value =
            serde_json::to_value(accepted(Reply::Stopped { stop: stop.clone() }).unwrap()).unwrap();
        assert_eq!(value["delivery"], "stopped");
        assert_eq!(value["note"], stop.describe());
        assert_eq!(value["message_id"], "");
        assert!(value["responders"].as_array().unwrap().is_empty());
    }
    #[test]
    fn static_paths_reject_traversal_and_external_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("index.html"), "ok").unwrap();
        assert!(static_file(dir.path(), "/index.html").is_some());
        assert!(static_file(dir.path(), "/%2e%2e/secret").is_none());
        assert!(static_file(dir.path(), "/../secret").is_none());
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "privado").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            dir.path().join("outside.txt"),
        )
        .unwrap();
        #[cfg(unix)]
        assert!(static_file(dir.path(), "/outside.txt").is_none());
    }
    #[test]
    fn host_and_origin_reject_rebinding_and_foreign_sites() {
        assert!(host_allowed("127.0.0.1:8123", 8123));
        assert!(host_allowed("localhost:8123", 8123));
        assert!(!host_allowed("evil.test:8123", 8123));
        assert!(!host_allowed("127.0.0.1", 8123));
        assert!(origin_allowed("http://localhost:8123", 8123));
        assert!(!origin_allowed("https://localhost:8123", 8123));
        assert!(!origin_allowed("http://evil.test:8123", 8123));
    }
    #[test]
    fn args_require_known_options() {
        assert!(parse_args(&["--puerto".into(), "70000".into()]).is_err());
        assert!(parse_args(&["--other".into()]).is_err());
    }
    #[test]
    fn default_folder_prefers_adjacent_web_then_data_home() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let data = root.path().join("data");
        fs::create_dir_all(bin.join("web")).unwrap();
        fs::write(bin.join("web/index.html"), "ok").unwrap();
        fs::create_dir_all(data.join("omabot-web")).unwrap();
        fs::write(data.join("omabot-web/index.html"), "fallback").unwrap();

        assert_eq!(
            default_folder_from(Some(&bin.join("omabot")), &data),
            bin.join("web")
        );
        fs::remove_dir_all(bin.join("web")).unwrap();
        assert_eq!(
            default_folder_from(Some(&bin.join("omabot")), &data),
            data.join("omabot-web")
        );
        assert_eq!(default_folder_from(None, &data), data.join("omabot-web"));
    }
    #[tokio::test]
    async fn get_root_serves_html_content_type_from_resolved_index() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("index.html"), "<!doctype html>").unwrap();
        let cfg = Config {
            token: Arc::from([]),
            root: Some(Arc::new(root.path().to_path_buf())),
            port: 8123,
            socket: PathBuf::new(),
        };
        let (mut client, server) = tokio::io::duplex(8192);
        let server = tokio::spawn(async move {
            let service = service_fn(move |request| handle(request, cfg.clone()));
            http1::Builder::new()
                .serve_connection(TokioIo::new(server), service)
                .await
                .unwrap();
        });
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8123\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        client.read_to_end(&mut response).await.unwrap();
        let response = String::from_utf8(response).unwrap();
        let headers = response.split("\r\n\r\n").next().unwrap();
        assert!(headers.starts_with("HTTP/1.1 200"));
        assert!(
            headers.lines().any(|line| {
                line.eq_ignore_ascii_case("content-type: text/html; charset=utf-8")
            })
        );
        server.await.unwrap();
    }
    #[tokio::test]
    async fn http_handler_enforces_host_origin_and_rejects_invalid_websocket_token() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let websocket_key = STANDARD.encode(b"the sample nonce");
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("index.html"), "ok").unwrap();
        let cfg = Config {
            token: Arc::from(hex(&[17_u8; 32]).into_bytes()),
            root: Some(Arc::new(root.path().to_path_buf())),
            port: 8123,
            socket: PathBuf::new(),
        };

        async fn exchange(cfg: Config, request: &[u8]) -> String {
            let (mut client, server) = tokio::io::duplex(8192);
            let server = tokio::spawn(async move {
                let service = service_fn(move |request| handle(request, cfg.clone()));
                http1::Builder::new()
                    .serve_connection(TokioIo::new(server), service)
                    .with_upgrades()
                    .await
                    .unwrap();
            });
            client.write_all(request).await.unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            server.await.unwrap();
            String::from_utf8(response).unwrap()
        }

        let response = exchange(
            cfg.clone(),
            b"GET / HTTP/1.1\r\nHost: attacker.test:8123\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 403"));

        let origin_request = format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:8123\r\nOrigin: https://attacker.test\r\nUpgrade: websocket\r\nConnection: Upgrade, close\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {websocket_key}\r\n\r\n"
        );
        let response = exchange(cfg.clone(), origin_request.as_bytes()).await;
        assert!(response.starts_with("HTTP/1.1 403"));

        let response = exchange(
            cfg.clone(),
            b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8123\r\nConnection: close\r\n\r\n",
        )
        .await;
        let headers = response.split("\r\n\r\n").next().unwrap();
        assert!(headers.starts_with("HTTP/1.1 200"));
        assert!(!headers.lines().any(|line| {
            line.to_ascii_lowercase()
                .starts_with("access-control-allow-origin:")
        }));

        let (client, server) = tokio::io::duplex(8192);
        let server = tokio::spawn(async move {
            let service = service_fn(move |request| handle(request, cfg.clone()));
            http1::Builder::new()
                .serve_connection(TokioIo::new(server), service)
                .with_upgrades()
                .await
                .unwrap();
        });
        let request = tokio_tungstenite::tungstenite::http::Request::builder()
            .uri("ws://127.0.0.1:8123/ws")
            .header(header::HOST, "127.0.0.1:8123")
            .header(header::ORIGIN, "http://127.0.0.1:8123")
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", &websocket_key)
            .body(())
            .unwrap();
        let (mut ws, response) = tokio_tungstenite::client_async(request, client)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        ws.send(Message::Text(
            json!({"auth":"incorrect"}).to_string().into(),
        ))
        .await
        .unwrap();
        assert!(matches!(
            ws.next().await,
            Some(Ok(Message::Close(_))) | None
        ));
        server.await.unwrap();
    }
    #[tokio::test]
    async fn bridge_forwards_status_and_streams_daemon_events() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (client, server_io) = tokio::io::duplex(16 * 1024);
        let (client_reader, client_writer) = tokio::io::split(client);
        let status_server = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server_io);
            let mut read = BufReader::new(read);
            let mut line = String::new();
            read.read_line(&mut line).await.unwrap();
            let hello: ClientMessage = serde_json::from_str(&line).unwrap();
            write
                .write_all(
                    to_line(&ServerMessage::Reply {
                        id: hello.id,
                        reply: Reply::Hello {
                            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
                            daemon_version: "fake".into(),
                            min_supported: None,
                            capabilities: vec![],
                        },
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
            line.clear();
            read.read_line(&mut line).await.unwrap();
            let request: ClientMessage = serde_json::from_str(&line).unwrap();
            assert!(matches!(request.req, Request::Status));
            write
                .write_all(
                    to_line(&ServerMessage::Reply {
                        id: request.id,
                        reply: Reply::Status {
                            daemon_version: "fake".into(),
                            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
                            uptime_ms: 0,
                            bots: 2,
                            channels: 3,
                            default_engine: "fake".into(),
                            onboarding_bot_id: None,
                            keep_awake: None,
                            scheduler_paused_since_ms: None,
                            check_settings: None,
                        },
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let status = daemon_request_on_io(client_reader, client_writer, Request::Status)
            .await
            .unwrap();
        assert_eq!(status["bots"], 2);
        status_server.await.unwrap();

        let (event_client, event_server_io) = tokio::io::duplex(16 * 1024);
        let (event_reader, event_writer) = tokio::io::split(event_client);
        let event_server = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(event_server_io);
            let mut read = BufReader::new(read);
            let mut line = String::new();
            read.read_line(&mut line).await.unwrap();
            let hello: ClientMessage = serde_json::from_str(&line).unwrap();
            write
                .write_all(
                    to_line(&ServerMessage::Reply {
                        id: hello.id,
                        reply: Reply::Hello {
                            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
                            daemon_version: "fake".into(),
                            min_supported: None,
                            capabilities: vec![],
                        },
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
            line.clear();
            read.read_line(&mut line).await.unwrap();
            let request: ClientMessage = serde_json::from_str(&line).unwrap();
            assert!(matches!(request.req, Request::Subscribe { .. }));
            write
                .write_all(
                    to_line(&ServerMessage::Reply {
                        id: request.id,
                        reply: Reply::Subscribed {
                            last_seq: Some(0),
                            resync_required: false,
                        },
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
            write
                .write_all(
                    to_line(&ServerMessage::Event {
                        event: Event::BotDeleted {
                            bot_id: omabot_proto::BotId::nil(),
                        },
                        seq: Some(1),
                    })
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(event_pump_on_io(
            event_reader,
            event_writer,
            PathBuf::from("fake.sock"),
            tx,
        ));
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let event = rx.recv().await.unwrap();
                if event["event"] == "omabot:event" {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(event["event"], "omabot:event");
        assert_eq!(event["payload"]["type"], "bot_deleted");
        event_server.await.unwrap();
    }
}
