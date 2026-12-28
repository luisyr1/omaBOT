//! Puente con omabotd: una conexión al socket que sirve a la vez para peticiones y para la
//! suscripción a eventos, con reconexión automática.
//!
//! - Las peticiones se envían por un canal al escritor de la conexión y su respuesta vuelve
//!   por un `oneshot` emparejado por `id`.
//! - Los eventos y los cambios de conexión se publican mediante callbacks hacia la webview.
//! - Se guarda el `seq` del último evento recibido y, al reconectar, se suscribe con
//!   `after_seq`: el daemon reenvía lo que se perdió mientras tanto. Si el hueco es demasiado
//!   grande (`resync_required`) no reenvía nada; la webview recarga su estado de todos modos
//!   en cada reconexión.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    ClientMessage, ErrorCode, Event, KeyringStatus, Reply, Request, ServerMessage, to_line,
};
use omabot_transport::{LocalStream, Stream};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// Tiempo máximo de espera de una respuesta.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnState {
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionInfo {
    pub state: ConnState,
    pub socket: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_version: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Si está desconectado, cuándo se reintenta.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_in_ms: Option<u64>,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>;

/// Conexión viva: por dónde escribir y a quién entregar las respuestas.
#[derive(Clone)]
struct Live {
    out: mpsc::Sender<String>,
    pending: Pending,
}

pub struct Bridge {
    socket: PathBuf,
    info: Mutex<ConnectionInfo>,
    live: Mutex<Option<Live>>,
    next_id: Mutex<u64>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RequestError {
    kind: RequestErrorKind,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<ErrorCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keyring_status: Option<KeyringStatus>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum RequestErrorKind {
    Transport,
    Daemon,
}

fn structured_reply(reply: Result<Reply, String>) -> Result<Reply, RequestError> {
    match reply.map_err(|message| RequestError {
        kind: RequestErrorKind::Transport,
        message,
        code: None,
        keyring_status: None,
    })? {
        Reply::Error {
            code,
            message,
            keyring_status,
            ..
        } => Err(RequestError {
            kind: RequestErrorKind::Daemon,
            message,
            code: Some(code),
            keyring_status,
        }),
        reply => Ok(reply),
    }
}

impl Bridge {
    pub fn new(socket: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            info: Mutex::new(ConnectionInfo {
                state: ConnState::Connecting,
                socket: socket.display().to_string(),
                daemon_version: None,
                capabilities: Vec::new(),
                error: None,
                retry_in_ms: None,
            }),
            socket,
            live: Mutex::new(None),
            next_id: Mutex::new(0),
        })
    }

    pub fn info(&self) -> ConnectionInfo {
        lock(&self.info).clone()
    }

    fn set_info(&self, publish: &impl Fn(ConnectionInfo), f: impl FnOnce(&mut ConnectionInfo)) {
        let info = {
            let mut guard = lock(&self.info);
            f(&mut guard);
            guard.clone()
        };
        tracing::info!(state = ?info.state, error = ?info.error, "conexión con omabotd");
        publish(info);
    }

    fn next_id(&self) -> u64 {
        let mut id = lock(&self.next_id);
        *id += 1;
        *id
    }

    /// Envía una petición por la conexión viva y espera su respuesta.
    pub async fn request(&self, req: Request) -> Result<Reply, String> {
        self.request_structured(req)
            .await
            .map_err(|error| error.message)
    }

    pub(crate) async fn request_structured(&self, req: Request) -> Result<Reply, RequestError> {
        structured_reply(self.request_reply(req).await)
    }

    /// Conserva el código del daemon separado de un fallo de transporte.
    pub(crate) async fn request_reply(&self, req: Request) -> Result<Reply, String> {
        // Estas peticiones esperan una respuesta completa del motor utilitario.
        let timeout = if matches!(
            req,
            Request::LearnSkill { .. }
                | Request::CompactContext { .. }
                | Request::DraftBot { .. }
                | Request::DraftBotEdit { .. }
        ) || matches!(&req, Request::SendMessage { text, .. } if omabot_proto::is_compact_command(text))
        {
            Duration::from_secs(100)
        } else if matches!(
            req,
            Request::CheckTaskResume { .. }
                | Request::ResumeTask { .. }
                | Request::AcceptSuggestion { .. }
                | Request::TestUtilityModel { .. }
                | Request::SetEngineConfig { .. }
                | Request::SavePlugin { .. }
        ) {
            // Una prueba puede tardar 30 s y un guardado consulta, escribe y limpia el llavero.
            Duration::from_secs(40)
        } else {
            REQUEST_TIMEOUT
        };
        let live = lock(&self.live)
            .clone()
            .ok_or_else(|| "sin conexión con omabotd".to_owned())?;
        live.request(self.next_id(), req, timeout).await
    }

    /// Bucle de vida: conecta, atiende y reconecta con espera exponencial.
    pub async fn run(self: Arc<Self>, publish: impl Fn(ConnectionInfo), forward: impl Fn(Event)) {
        let mut backoff = BACKOFF_MIN;
        let mut last_seq = None;
        loop {
            self.set_info(&publish, |i| {
                i.state = ConnState::Connecting;
                i.retry_in_ms = None;
            });
            let err = match self.session(&publish, &forward, &mut last_seq).await {
                // Llegó a conectar: el siguiente intento empieza rápido.
                Ok(()) => {
                    backoff = BACKOFF_MIN;
                    "omabotd cerró la conexión".to_owned()
                }
                Err(e) => e,
            };
            self.set_info(&publish, |i| {
                i.state = ConnState::Disconnected;
                i.capabilities.clear();
                i.error = Some(err);
                i.retry_in_ms = Some(backoff.as_millis() as u64);
            });
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    /// Una conexión completa. `Ok` si llegó a estar conectada y luego se cerró.
    async fn session(
        &self,
        publish: &impl Fn(ConnectionInfo),
        forward: &impl Fn(Event),
        last_seq: &mut Option<i64>,
    ) -> Result<(), String> {
        let stream = Stream::connect(&self.socket)
            .await
            .map_err(|e| format!("no se puede conectar a {}: {e}", self.socket.display()))?;
        let (read_half, mut write_half) = stream.into_split();

        let (out, mut out_rx) = mpsc::channel::<String>(64);
        let live = Live {
            out,
            pending: Pending::default(),
        };
        let writer = async {
            while let Some(line) = out_rx.recv().await {
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        };
        let after_seq = *last_seq;
        let hello_id = self.next_id();
        let subscribe_id = self.next_id();
        let reader = async {
            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let msg: ServerMessage = match serde_json::from_str(&line) {
                    Ok(m) => m,
                    Err(e) => {
                        tracing::warn!("línea ilegible del daemon: {e}");
                        continue;
                    }
                };
                match msg {
                    ServerMessage::Reply { id, reply } => {
                        if id == subscribe_id
                            && let Reply::Subscribed {
                                last_seq: last,
                                resync_required,
                            } = &reply
                            && (after_seq.is_none() || *resync_required || last.is_none())
                        {
                            // Aplicar la frontera en orden de lectura, antes del primer evento
                            // vivo. No adelantar el cursor a la parte aún no reenviada.
                            *last_seq = *last;
                        }
                        if let Some(tx) = lock(&live.pending).remove(&id) {
                            let _ = tx.send(reply);
                        }
                    }
                    ServerMessage::Event { event, seq } => {
                        if let Some(seq) = seq {
                            if last_seq.is_some_and(|last| seq <= last) {
                                continue;
                            }
                            *last_seq = Some(seq);
                        }
                        if matches!(event, Event::Unknown) {
                            continue;
                        }
                        if matches!(event, Event::MessageDelta { .. }) {
                            tracing::debug!(kind = event.kind(), "evento del daemon");
                        } else {
                            tracing::info!(kind = event.kind(), "evento del daemon");
                        }
                        forward(event);
                    }
                }
            }
        };

        // El transporte vive lo que la sesión: al caerse un lado se suelta el otro. La UI
        // solo puede enviar peticiones después de hello y subscribe.
        let mut connected = false;
        let session = async {
            let hello = live
                .request(
                    hello_id,
                    Request::Hello {
                        protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
                        client: "omabot-desktop".into(),
                        client_version: Some(env!("CARGO_PKG_VERSION").into()),
                    },
                    REQUEST_TIMEOUT,
                )
                .await?;
            let Reply::Hello {
                daemon_version,
                capabilities,
                ..
            } = hello
            else {
                return Err("respuesta inesperada a hello".into());
            };
            let sub = live
                .request(
                    subscribe_id,
                    Request::Subscribe { after_seq },
                    REQUEST_TIMEOUT,
                )
                .await?;
            if !matches!(sub, Reply::Subscribed { .. }) {
                return Err("respuesta inesperada a subscribe".into());
            }
            *lock(&self.live) = Some(live.clone());
            connected = true;
            self.set_info(publish, |i| {
                i.state = ConnState::Connected;
                i.daemon_version = Some(daemon_version);
                i.capabilities = capabilities;
                i.error = None;
                i.retry_in_ms = None;
            });
            std::future::pending::<Result<(), String>>().await
        };
        let result = tokio::select! {
            result = session => result,
            () = reader => Ok(()),
            () = writer => Ok(()),
        };
        *lock(&self.live) = None;
        lock(&live.pending).clear();
        if result.is_ok() && !connected {
            return Err("omabotd cerró la conexión antes de suscribirse".into());
        }
        result
    }
}

impl Live {
    async fn request(&self, id: u64, req: Request, timeout: Duration) -> Result<Reply, String> {
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        let result = tokio::time::timeout(timeout, async {
            self.out
                .send(to_line(&ClientMessage { id, req }))
                .await
                .ok()?;
            rx.await.ok()
        })
        .await;
        lock(&self.pending).remove(&id);
        match result {
            Ok(Some(reply)) => Ok(reply),
            Ok(None) => Err("la conexión con omabotd se ha cerrado".into()),
            Err(_) => Err("omabotd no responde".into()),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_reply_preserves_keyring_status_for_the_webview() {
        let reply = serde_json::from_value(serde_json::json!({
            "type": "error",
            "code": "internal",
            "message": "Mensaje sin código",
            "keyring_status": "write_uncertain"
        }))
        .unwrap();
        let error = structured_reply(Ok(reply)).unwrap_err();
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({"kind": "daemon", "code": "internal", "message": "Mensaje sin código", "keyring_status": "write_uncertain"})
        );
    }

    #[test]
    fn structured_reply_distinguishes_a_missing_acknowledgment() {
        let error = structured_reply(Err("omabotd no responde".into())).unwrap_err();
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!({"kind": "transport", "message": "omabotd no responde"})
        );
    }
}
