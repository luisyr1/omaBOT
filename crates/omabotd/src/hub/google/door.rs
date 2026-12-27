//! La puerta local por la que vuelve el navegador (RFC 8252 §7.3): `127.0.0.1`, en el puerto que dé
//! el sistema, solo mientras dura el recorrido. Acepta una respuesta, la que trae el `state` de
//! este recorrido. A quien venga sin él se le contesta que no y la puerta sigue esperando.

use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HOST, HeaderValue, REFERRER_POLICY,
};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use omabot_proto::SecretString;
use omabot_proto::google::GoogleProblem as Problem;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinSet;

use super::super::lock;
use super::oauth::{self, Proof};

const MAX_CONNECTIONS: usize = 32;
const READ: Duration = Duration::from_secs(5);
/// Lo que se espera al canje para decir en la página cómo ha ido.
const PAGE: Duration = Duration::from_secs(45);

pub(super) struct Answer {
    pub(super) code: Result<SecretString, Problem>,
    /// Aquí se dice si ha ido bien, para la página del navegador.
    pub(super) page: oneshot::Sender<bool>,
}

type Inbox = Arc<Mutex<Option<oneshot::Sender<Answer>>>>;

pub(super) struct Door {
    listener: TcpListener,
    port: u16,
    visitors: JoinSet<()>,
}

/// Quien trajo la respuesta y espera su página. La puerta ya está cerrada.
pub(super) struct Visitor(JoinSet<()>);

impl Visitor {
    pub(super) async fn leave(mut self) {
        let _ =
            tokio::time::timeout(READ, async { while self.0.join_next().await.is_some() {} }).await;
    }
}

impl Door {
    pub(super) async fn open() -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        Ok(Self {
            port: listener.local_addr()?.port(),
            listener,
            visitors: JoinSet::new(),
        })
    }

    pub(super) fn address(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    pub(super) fn close(self) -> Visitor {
        Visitor(self.visitors)
    }

    pub(super) async fn answer(&mut self, proof: &Proof) -> Answer {
        let (send, mut answered) = oneshot::channel();
        let inbox: Inbox = Arc::new(Mutex::new(Some(send)));
        let check = Arc::new(proof.checker());
        let host = format!("127.0.0.1:{}", self.port);
        loop {
            tokio::select! {
                biased;
                // `inbox` guarda el extremo de envío hasta que alguien contesta bien.
                Ok(answer) = &mut answered => return answer,
                Some(_) = self.visitors.join_next(), if !self.visitors.is_empty() => {}
                accepted = self.listener.accept(), if self.visitors.len() < MAX_CONNECTIONS => {
                    let Ok((stream, _)) = accepted else {
                        // Sin descriptores libres: no girar en vacío.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    let (inbox, check, host) = (inbox.clone(), check.clone(), host.clone());
                    self.visitors.spawn(async move {
                        let service = hyper::service::service_fn(move |request| {
                            let (inbox, check, host) = (inbox.clone(), check.clone(), host.clone());
                            async move { Ok::<_, Infallible>(receive(request, &inbox, &check, &host).await) }
                        });
                        let connection = hyper::server::conn::http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(READ)
                            .max_buf_size(16 * 1024)
                            .keep_alive(false)
                            .serve_connection(TokioIo::new(stream), service);
                        let _ = tokio::time::timeout(READ + PAGE, connection).await;
                    });
                }
            }
        }
    }
}

async fn receive(
    request: Request<Incoming>,
    inbox: &Inbox,
    check: &oauth::Checker,
    host: &str,
) -> Response<Full<Bytes>> {
    if request.uri().path() != "/" {
        return page(StatusCode::NOT_FOUND, NOTHING);
    }
    // Una página de fuera que apunte su nombre a este equipo no trae este `Host`.
    let hosts: Vec<_> = request.headers().get_all(HOST).iter().collect();
    if request.method() != Method::GET || hosts.len() != 1 || hosts[0].as_bytes() != host.as_bytes()
    {
        return page(StatusCode::BAD_REQUEST, NOTHING);
    }
    let Some(code) = read(request.uri().query().unwrap_or_default(), check) else {
        return page(StatusCode::BAD_REQUEST, NOTHING);
    };
    // Solo el primero que trae el `state` bueno pasa de aquí.
    let Some(inbox) = lock(inbox).take() else {
        return page(StatusCode::GONE, NOTHING);
    };
    let (send, done) = oneshot::channel();
    if inbox.send(Answer { code, page: send }).is_err() {
        return page(StatusCode::GONE, NOTHING);
    }
    match tokio::time::timeout(PAGE, done).await {
        Ok(Ok(true)) => page(StatusCode::OK, READY),
        _ => page(StatusCode::OK, FAILED),
    }
}

/// `None` si no es la respuesta de este recorrido. Un parámetro repetido tampoco vale.
fn read(query: &str, check: &oauth::Checker) -> Option<Result<SecretString, Problem>> {
    // Solo hace falta para separar y descodificar la consulta.
    let url = reqwest::Url::parse(&format!("http://127.0.0.1/?{query}")).ok()?;
    let one = |name: &str| -> Result<Option<String>, ()> {
        let mut all = url.query_pairs().filter(|(key, _)| key == name);
        let first = all.next().map(|(_, value)| value.into_owned());
        if all.next().is_some() {
            Err(())
        } else {
            Ok(first)
        }
    };
    let state = one("state").ok()??;
    if !check.is_state(&state) {
        return None;
    }
    match (one("code").ok()?, one("error").ok()?) {
        (Some(code), None) if !code.is_empty() && code.len() <= 2048 => {
            Some(Ok(SecretString::new(code)))
        }
        (None, Some(error)) => Some(Err(oauth::problem_of(&error))),
        _ => None,
    }
}

const READY: (&str, &str) = ("Listo", "Ya puedes cerrar esta pestaña y volver a omaBOT.");
const FAILED: (&str, &str) = (
    "No se ha conectado",
    "Vuelve a omaBOT: allí pone qué ha pasado y cómo seguir. Puedes cerrar esta pestaña.",
);
const NOTHING: (&str, &str) = (
    "Aquí no hay nada",
    "Si estabas conectando tu cuenta, vuelve a omaBOT y empieza otra vez.",
);

/// Textos fijos: nada de lo que llega en la petición se escribe en la página.
fn page(status: StatusCode, (title, text): (&str, &str)) -> Response<Full<Bytes>> {
    let html = format!(
        "<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{title} · omaBOT</title>\
         <style>:root{{color-scheme:light dark}}body{{min-height:90vh;display:grid;place-content:center;\
         margin:0;padding:24px;text-align:center;font:18px/1.5 system-ui,sans-serif}}h1{{margin:0;font-size:32px}}\
         p{{max-width:34ch;margin:12px auto}}</style></head>\
         <body><main><h1>{title}</h1><p>{text}</p></main></body></html>"
    );
    let mut reply = Response::new(Full::new(Bytes::from(html)));
    *reply.status_mut() = status;
    let headers = reply.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    );
    reply
}
