//! Transporte saliente compartido. El socket sigue vivo mientras el Hub importa un fichero
//! o atiende una orden. Una cola acotada aplica contrapresión sin bloquear los latidos.

use std::{future::Future, time::Duration};

use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, Response, Url};
use serde_json::Value;
use tokio::{
    net::TcpStream,
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, protocol::WebSocketConfig},
};

use super::{GatewayError, GatewayErrorKind as Kind, GatewayResult, Received, RemoteFile};

pub(super) type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(super) type Queue = mpsc::Sender<GatewayResult<Vec<Received>>>;
pub(super) const TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const FILE_LIMIT: u64 = 10 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Inbox(Mutex<Option<Worker>>);

struct Worker {
    rx: mpsc::Receiver<GatewayResult<Vec<Received>>>,
    handle: JoinHandle<()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl Inbox {
    pub(super) async fn poll<F: Future<Output = ()> + Send + 'static>(
        &self,
        start: impl FnOnce(Queue) -> F,
    ) -> GatewayResult<Vec<Received>> {
        let mut worker = self.0.lock().await;
        let worker = worker.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel(128);
            Worker {
                rx,
                handle: tokio::spawn(start(tx)),
            }
        });
        worker
            .rx
            .recv()
            .await
            .unwrap_or_else(|| Err(network("el lector del socket terminó")))
    }
}

pub(super) async fn retry(tx: &Queue, error: GatewayError, delay: &mut Duration) -> bool {
    let wait = match error.kind {
        Kind::Unauthorized => None,
        Kind::RateLimited(s) => Some(Duration::from_secs(s)),
        _ => Some(*delay),
    };
    if tx.send(Err(error)).await.is_err() {
        return false;
    }
    let Some(wait) = wait else { return false };
    tokio::time::sleep(wait).await;
    *delay = (*delay * 2).min(Duration::from_secs(60));
    true
}

pub(super) fn enqueue(tx: &Queue, item: Received) -> GatewayResult<()> {
    tx.try_send(Ok(vec![item]))
        .map_err(|_| network("cola de entrada de la pasarela llena"))
}

pub(super) fn network(detail: &'static str) -> GatewayError {
    GatewayError::new(Kind::Network, detail)
}

pub(super) fn rejected(detail: &'static str) -> GatewayError {
    GatewayError::new(Kind::Rejected, detail)
}

pub(super) fn uncertain() -> GatewayError {
    GatewayError::new(Kind::Uncertain, "no se pudo confirmar el envío remoto")
}

pub(super) fn unauthorized() -> GatewayError {
    GatewayError::new(
        Kind::Unauthorized,
        "credenciales o permisos de conexión rechazados",
    )
}

pub(super) fn client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(TIMEOUT)
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .map_err(|_| "no se pudo preparar el cliente HTTP de la pasarela".into())
}

pub(super) async fn request(
    builder: reqwest::RequestBuilder,
    writes: bool,
) -> GatewayResult<Response> {
    let response = builder.send().await.map_err(|e| {
        if writes && !e.is_connect() {
            uncertain()
        } else {
            network("fallo de conexión HTTP de la pasarela")
        }
    })?;
    let status = response.status();
    match status.as_u16() {
        200..=299 => Ok(response),
        401 => Err(unauthorized()),
        429 => {
            let delay = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<f64>().ok())
                .map_or(5, |v| v.ceil().clamp(1.0, 3600.0) as u64);
            Err(GatewayError::new(
                Kind::RateLimited(delay),
                "límite de peticiones de la pasarela",
            ))
        }
        500..=599 if writes => Err(uncertain()),
        500..=599 => Err(network("el servicio no está disponible")),
        _ => Err(rejected("el servicio rechazó la operación")),
    }
}

pub(super) async fn response_json(response: Response, writes: bool) -> GatewayResult<Value> {
    response.json().await.map_err(|_| {
        if writes {
            uncertain()
        } else {
            network("respuesta ilegible de la pasarela")
        }
    })
}

/// Solo orígenes del proveedor, sin credenciales en la URL y sin redirecciones.
/// En pruebas se permite el origen del servidor local inyectado en el constructor.
pub(super) fn provider_url(
    raw: &str,
    api: &str,
    scheme: &str,
    hosts: &[&str],
) -> GatewayResult<Url> {
    let url = Url::parse(raw).map_err(|_| rejected("dirección remota inválida"))?;
    let trusted = url.scheme() == scheme
        && url.port().is_none()
        && url.host_str().is_some_and(|host| hosts.contains(&host));
    let local = cfg!(test)
        && Url::parse(api).ok().is_some_and(|base| {
            base.host_str() == Some("127.0.0.1")
                && base.host_str() == url.host_str()
                && matches!((scheme, url.scheme()), ("https", "http") | ("wss", "ws"))
        });
    if (trusted || local) && url.username().is_empty() && url.password().is_none() {
        Ok(url)
    } else {
        Err(rejected("origen remoto no permitido"))
    }
}

pub(super) async fn download(
    request_builder: reqwest::RequestBuilder,
    file: &RemoteFile,
    max_bytes: u64,
) -> GatewayResult<Vec<u8>> {
    let max = max_bytes.min(FILE_LIMIT);
    let oversize = || rejected("el adjunto supera el límite de descarga");
    if file.size.is_some_and(|n| n > max) {
        return Err(oversize());
    }
    let mut res = request(request_builder, false).await?;
    if res.content_length().is_some_and(|n| n > max) {
        return Err(oversize());
    }
    let mut out = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|_| network("se interrumpió la descarga del adjunto"))?
    {
        if (out.len() as u64).saturating_add(chunk.len() as u64) > max {
            return Err(oversize());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub(super) async fn connect(url: Url) -> GatewayResult<Socket> {
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(2 << 20))
        .max_frame_size(Some(2 << 20));
    tokio::time::timeout(
        TIMEOUT,
        tokio_tungstenite::connect_async_with_config(url.as_str(), Some(cfg), true),
    )
    .await
    .map_err(|_| network("se agotó el plazo para abrir el socket"))?
    .map(|(ws, _)| ws)
    .map_err(|_| network("no se pudo abrir el socket"))
}

pub(super) async fn send(ws: &mut Socket, value: &Value) -> GatewayResult<()> {
    tokio::time::timeout(TIMEOUT, ws.send(Message::Text(value.to_string().into())))
        .await
        .map_err(|_| network("no se pudo escribir en el socket"))?
        .map_err(|_| network("no se pudo escribir en el socket"))
}

/// Devuelve la trama de cierre para permitir que Discord decida si puede reanudar.
pub(super) enum Frame {
    Control,
    Json(Value),
    Closed(u16),
}

pub(super) async fn receive(ws: &mut Socket) -> GatewayResult<Frame> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                if let Ok(value) = serde_json::from_str(&text) {
                    return Ok(Frame::Json(value));
                }
            }
            Some(Ok(Message::Ping(_))) => {
                // tungstenite prepara el Pong, que se escribe antes de esperar otra trama.
                ws.flush()
                    .await
                    .map_err(|_| network("se cerró el socket"))?;
                return Ok(Frame::Control);
            }
            Some(Ok(Message::Close(frame))) => {
                return Ok(Frame::Closed(frame.map_or(1000, |f| u16::from(f.code))));
            }
            Some(Ok(_)) => {}
            _ => return Err(network("se cerró el socket")),
        }
    }
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|s| !s.is_empty())
}

pub(super) fn opaque(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use tokio::{net::TcpListener, time::timeout};
    use tokio_tungstenite::accept_async;

    pub(crate) struct Peer(WebSocketStream<TcpStream>);

    impl Peer {
        pub(crate) async fn accept(listener: &TcpListener) -> Self {
            timeout(Duration::from_secs(8), async {
                Self(
                    accept_async(listener.accept().await.unwrap().0)
                        .await
                        .unwrap(),
                )
            })
            .await
            .unwrap()
        }
        pub(crate) async fn send(&mut self, value: Value) {
            self.0
                .send(Message::Text(value.to_string().into()))
                .await
                .unwrap();
        }
        pub(crate) async fn recv(&mut self) -> Value {
            timeout(Duration::from_secs(8), async {
                loop {
                    if let Message::Text(text) = self.0.next().await.unwrap().unwrap() {
                        return serde_json::from_str(&text).unwrap();
                    }
                }
            })
            .await
            .unwrap()
        }
    }

    pub(crate) async fn received(gw: &dyn super::super::Gateway) -> Received {
        timeout(Duration::from_secs(8), async {
            loop {
                if let Ok(batch) = gw.poll(None).await
                    && let Some(item) = batch.into_iter().next()
                {
                    return item;
                }
            }
        })
        .await
        .unwrap()
    }

    #[test]
    fn only_provider_urls_without_user_info_or_custom_ports_are_accepted() {
        let api = "https://slack.com/api";
        let hosts = &["files.slack.com"];
        for url in [
            "https://user@files.slack.com/file",
            "https://files.slack.com:3000/file",
            "http://files.slack.com/file",
            "https://files.slack.com.fake.invalid/file",
            "https://127.0.0.1/file",
        ] {
            assert!(provider_url(url, api, "https", hosts).is_err());
        }
        assert!(provider_url("https://files.slack.com/file", api, "https", hosts).is_ok());
    }
}
