//! Receptor HTTP de forja (#142). Un evento firmado señala qué reconciliar, nunca cómo.
use std::{
    collections::VecDeque,
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex as SyncMutex, Weak},
    time::Duration,
};

use hmac::{Hmac, Mac};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::HeaderMap,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use omabot_forge::RepoRef;
use omabot_proto::{ErrorCode, ForgeWebhookStatus, PluginKind, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use tokio::{
    net::TcpListener,
    sync::{Mutex, mpsc},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use super::{Failure, Hub, lock, prsync};

const SETTING: &str = "forge_webhook";
const MAX_BODY: usize = 1024 * 1024;
const MAX_CONNECTIONS: usize = 16;
const MAX_QUEUE: usize = 64;
const INPUT_TIMEOUT: Duration = Duration::from_secs(10);
const REPLAY_WINDOW: Duration = Duration::from_secs(300);
const MAX_REPLAYS: usize = 4096;

type Signature = [u8; 32];

#[derive(Serialize, Deserialize)]
struct Settings {
    enabled: bool,
    bind: SocketAddr,
    route: Route,
    secret_ref: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Route {
    plugin: String,
    kind: PluginKind,
    repos: Vec<RepoRef>,
}

impl Route {
    fn path(&self) -> &'static str {
        match self.kind {
            PluginKind::Gitea => "/webhooks/gitea",
            PluginKind::Github => "/webhooks/github",
        }
    }
}

struct Listener {
    addr: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct State {
    listener: Option<Listener>,
    closing: bool,
}

impl State {
    async fn stop(&mut self) {
        if let Some(mut listener) = self.listener.take() {
            listener.task.abort();
            let _ = (&mut listener.task).await;
        }
    }
}

#[derive(Default)]
pub(super) struct Runtime(Mutex<State>);

fn failure(code: ErrorCode, message: &str) -> Failure {
    (code, message.into())
}

impl Hub {
    fn forge_webhook_settings(&self) -> Result<Option<Settings>, Failure> {
        self.dbx(|s| s.get_setting(SETTING))?
            .map(|saved| {
                serde_json::from_str(&saved).map_err(|_| {
                    failure(
                        ErrorCode::Internal,
                        "la configuración de webhooks no es válida",
                    )
                })
            })
            .transpose()
    }

    fn save_forge_webhook(&self, settings: &Settings) -> Result<(), Failure> {
        let value = serde_json::to_string(settings).map_err(|_| {
            failure(
                ErrorCode::Internal,
                "no se pudo serializar la configuración de webhooks",
            )
        })?;
        self.dbx(|s| s.put_setting(SETTING, &value))
    }

    pub(super) async fn forge_webhook_status(&self) -> Result<ForgeWebhookStatus, Failure> {
        let state = self.webhooks.0.lock().await;
        Ok(status(self.forge_webhook_settings()?.as_ref(), &state))
    }

    pub(super) async fn enable_forge_webhook(
        self: &Arc<Self>,
        plugin: String,
        repos: Vec<String>,
        bind: Option<SocketAddr>,
        secret: SecretString,
    ) -> Result<ForgeWebhookStatus, Failure> {
        let mut state = self.webhooks.0.lock().await;
        if state.closing {
            return Err(failure(ErrorCode::Conflict, "el daemon se está apagando"));
        }
        let previous = self.forge_webhook_settings()?;
        if state
            .listener
            .as_ref()
            .is_some_and(|l| !l.task.is_finished())
        {
            return Err(failure(
                ErrorCode::Conflict,
                "desactiva el receptor antes de reconfigurarlo",
            ));
        }
        if !(16..=1024).contains(&secret.expose().len()) || secret.expose().trim().is_empty() {
            return Err(failure(
                ErrorCode::BadRequest,
                "el secreto debe tener entre 16 y 1024 bytes y no estar en blanco",
            ));
        }
        if !(1..=128).contains(&repos.len()) {
            return Err(failure(
                ErrorCode::BadRequest,
                "indica de 1 a 128 repositorios",
            ));
        }
        let mut parsed: Vec<RepoRef> = Vec::new();
        for input in repos {
            let repo = input.parse().map_err(|_| {
                failure(
                    ErrorCode::BadRequest,
                    "repositorio inválido (usa propietario/nombre)",
                )
            })?;
            if !parsed.iter().any(|r| same_repo(r, &repo)) {
                parsed.push(repo);
            }
        }
        let stored = self
            .dbx(|s| s.get_plugin(&plugin))?
            .filter(|stored| stored.plugin.enabled)
            .ok_or_else(|| {
                failure(
                    ErrorCode::NotFound,
                    "no hay un complemento de forja activo con ese ID",
                )
            })?;
        let settings = Settings {
            enabled: true,
            bind: bind.unwrap_or_else(|| SocketAddr::from((Ipv4Addr::LOCALHOST, 8750))),
            route: Route {
                plugin,
                kind: stored.plugin.kind,
                repos: parsed,
            },
            secret_ref: crate::secrets::new_reference(),
        };
        let listener = bind_listener(&settings).await?;
        let secrets = self.secrets.clone();
        let reference = settings.secret_ref.clone();
        let value = secret.clone();
        tokio::task::spawn_blocking(move || {
            secrets.set(&reference, "Webhook de forja de omaBOT", value.expose())
        })
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            failure(
                ErrorCode::Internal,
                "no se pudo guardar el secreto del webhook en el llavero",
            )
        })?;
        if let Err(e) = self.save_forge_webhook(&settings) {
            self.delete_webhook_secret(settings.secret_ref).await;
            return Err(e);
        }
        self.timeline.remember_secret(secret.expose());
        state.listener = Some(start_listener(self, listener, &settings.route, secret));
        if let Some(previous) = previous {
            self.delete_webhook_secret(previous.secret_ref).await;
        }
        Ok(status(Some(&settings), &state))
    }

    async fn delete_webhook_secret(&self, reference: String) {
        let secrets = self.secrets.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || secrets.delete(&reference)).await,
            Ok(Ok(()))
        ) {
            tracing::warn!("no se pudo retirar del llavero un secreto de webhook anterior");
        }
    }

    pub(super) async fn disable_forge_webhook(&self) -> Result<ForgeWebhookStatus, Failure> {
        let mut state = self.webhooks.0.lock().await;
        state.stop().await;
        let mut settings = self.forge_webhook_settings()?;
        if let Some(settings) = &mut settings {
            settings.enabled = false;
            self.save_forge_webhook(settings)?;
            self.delete_webhook_secret(settings.secret_ref.clone())
                .await;
        }
        Ok(status(settings.as_ref(), &state))
    }

    pub(crate) async fn restore_forge_webhook(self: Arc<Self>) {
        let mut state = self.webhooks.0.lock().await;
        if state.closing || state.listener.is_some() {
            return;
        }
        if self.restore_forge_webhook_inner(&mut state).await.is_err() {
            tracing::warn!(
                "no se pudo restaurar el receptor de webhooks; comprueba el llavero y la dirección de escucha"
            );
        }
    }

    async fn restore_forge_webhook_inner(
        self: &Arc<Self>,
        state: &mut State,
    ) -> Result<(), Failure> {
        let Some(settings) = self.forge_webhook_settings()?.filter(|s| s.enabled) else {
            return Ok(());
        };
        let secret = self
            .read_secret(Some(settings.secret_ref.clone()))
            .await?
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                failure(
                    ErrorCode::NotFound,
                    "no hay secreto de webhook en el llavero",
                )
            })?;
        let listener = bind_listener(&settings).await?;
        state.listener = Some(start_listener(
            self,
            listener,
            &settings.route,
            SecretString::new(secret),
        ));
        Ok(())
    }

    pub(crate) async fn stop_forge_webhook(&self) {
        let mut state = self.webhooks.0.lock().await;
        state.closing = true;
        state.stop().await;
    }
}

fn status(settings: Option<&Settings>, state: &State) -> ForgeWebhookStatus {
    ForgeWebhookStatus {
        enabled: settings.is_some_and(|s| s.enabled),
        url: settings
            .zip(state.listener.as_ref())
            .filter(|(_, l)| !l.task.is_finished())
            .map(|(s, l)| format!("http://{}{}", l.addr, s.route.path())),
        plugin: settings.map(|s| s.route.plugin.clone()),
        repos: settings
            .map(|s| s.route.repos.iter().map(ToString::to_string).collect())
            .unwrap_or_default(),
    }
}

async fn bind_listener(settings: &Settings) -> Result<(TcpListener, SocketAddr), Failure> {
    let listener = TcpListener::bind(settings.bind).await.map_err(|_| {
        failure(
            ErrorCode::Conflict,
            "no se pudo abrir la dirección de escucha del webhook",
        )
    })?;
    let addr = listener.local_addr().map_err(|_| {
        failure(
            ErrorCode::Internal,
            "no se pudo leer la dirección del webhook",
        )
    })?;
    Ok((listener, addr))
}

fn start_listener(
    hub: &Arc<Hub>,
    (listener, addr): (TcpListener, SocketAddr),
    route: &Route,
    secret: SecretString,
) -> Listener {
    let (queue, rx) = mpsc::channel(MAX_QUEUE);
    let ingress = Arc::new(Ingress {
        route: route.clone(),
        secret,
        queue,
        seen: SyncMutex::default(),
    });
    let plugin = route.plugin.clone();
    let kind = route.kind;
    let hub = Arc::downgrade(hub);
    let task = tokio::spawn(async move {
        tokio::join!(serve(listener, ingress), reconcile(hub, plugin, kind, rx));
    });
    Listener { addr, task }
}

struct Ingress {
    route: Route,
    secret: SecretString,
    queue: mpsc::Sender<Delivery>,
    seen: SyncMutex<VecDeque<(Instant, Signature)>>,
}

#[derive(Clone, Copy)]
enum EventKind {
    Pull,
    Status,
    Workflow,
    Check(&'static str),
}

#[derive(Debug)]
struct Delivery {
    repo: RepoRef,
    number: Option<u64>,
    sha: Option<String>,
    ci_failed: bool,
}

fn same_repo(left: &RepoRef, right: &RepoRef) -> bool {
    left.owner().eq_ignore_ascii_case(right.owner())
        && left.name().eq_ignore_ascii_case(right.name())
}

fn header<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn signature(kind: PluginKind, headers: &HeaderMap) -> Option<Signature> {
    let hex = match kind {
        PluginKind::Gitea => header(headers, "x-gitea-signature")?,
        PluginKind::Github => header(headers, "x-hub-signature-256")?.strip_prefix("sha256=")?,
    };
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut result = [0; 32];
    for (i, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(result)
}

fn event(kind: PluginKind, headers: &HeaderMap) -> Option<EventKind> {
    let name = match kind {
        PluginKind::Gitea => {
            if headers.contains_key("x-gitea-event-type") {
                header(headers, "x-gitea-event-type")?
            } else {
                header(headers, "x-gitea-event")?
            }
        }
        PluginKind::Github => header(headers, "x-github-event")?,
    };
    match (kind, name) {
        (_, "pull_request" | "pull_request_review")
        | (
            PluginKind::Gitea,
            "pull_request_sync"
            | "pull_request_review_approved"
            | "pull_request_review_rejected"
            | "pull_request_review_comment"
            | "pull_request_review_request",
        )
        | (PluginKind::Github, "pull_request_review_comment") => Some(EventKind::Pull),
        (_, "status") => Some(EventKind::Status),
        (_, "workflow_run" | "workflow_job") => Some(EventKind::Workflow),
        (PluginKind::Github, "check_run") => Some(EventKind::Check("check_run")),
        (PluginKind::Github, "check_suite") => Some(EventKind::Check("check_suite")),
        _ => None,
    }
}

fn delivery(event: EventKind, json: &Value) -> Option<Delivery> {
    let repo = json["repository"]["full_name"].as_str()?.parse().ok()?;
    let (number, sha) = match event {
        EventKind::Pull => (
            json["pull_request"]["number"]
                .as_u64()
                .or_else(|| json["number"].as_u64()),
            None,
        ),
        EventKind::Status => (None, json["sha"].as_str()),
        EventKind::Workflow => (
            json["pull_request"]["number"].as_u64(),
            json["workflow_run"]["head_sha"]
                .as_str()
                .or_else(|| json["workflow_job"]["head_sha"].as_str()),
        ),
        EventKind::Check(field) => (None, json[field]["head_sha"].as_str()),
    };
    let number = number.filter(|n| *n != 0);
    let sha =
        sha.filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let ci_failed = match event {
        EventKind::Pull => false,
        EventKind::Status => matches!(json["state"].as_str(), Some("failure" | "error")),
        EventKind::Workflow => {
            json["workflow_run"]["conclusion"]
                .as_str()
                .or_else(|| json["workflow_job"]["conclusion"].as_str())
                == Some("failure")
        }
        EventKind::Check(field) => json[field]["conclusion"].as_str() == Some("failure"),
    };
    (number.is_some() || sha.is_some()).then(|| Delivery {
        repo,
        number,
        sha: sha.map(str::to_owned),
        ci_failed,
    })
}

impl Ingress {
    fn enqueue(&self, signature: Signature, delivery: Delivery) -> StatusCode {
        let mut seen = lock(&self.seen);
        let now = Instant::now();
        while seen
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) >= REPLAY_WINDOW)
        {
            seen.pop_front();
        }
        // La firma cubre el cuerpo, al contrario que el identificador de entrega.
        if seen.iter().any(|(_, previous)| *previous == signature) {
            return StatusCode::NO_CONTENT;
        }
        if self.queue.try_send(delivery).is_err() {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        if seen.len() == MAX_REPLAYS {
            seen.pop_front();
        }
        seen.push_back((now, signature));
        StatusCode::ACCEPTED
    }

    async fn handle(&self, req: Request<Incoming>) -> StatusCode {
        if req.uri().path() != self.route.path() {
            return StatusCode::NOT_FOUND;
        }
        if req.method() != Method::POST {
            return StatusCode::METHOD_NOT_ALLOWED;
        }
        let (parts, body) = req.into_parts();
        let Some(signature) = signature(self.route.kind, &parts.headers) else {
            return StatusCode::UNAUTHORIZED;
        };
        let body = match tokio::time::timeout(INPUT_TIMEOUT, Limited::new(body, MAX_BODY).collect())
            .await
        {
            Err(_) => return StatusCode::REQUEST_TIMEOUT,
            Ok(Err(e)) if e.is::<http_body_util::LengthLimitError>() => {
                return StatusCode::PAYLOAD_TOO_LARGE;
            }
            Ok(Err(_)) => return StatusCode::BAD_REQUEST,
            Ok(Ok(body)) => body.to_bytes(),
        };
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(self.secret.expose().as_bytes()) else {
            return StatusCode::UNAUTHORIZED;
        };
        mac.update(&body);
        if mac.verify_slice(&signature).is_err() {
            return StatusCode::UNAUTHORIZED;
        }
        let Some(event) = event(self.route.kind, &parts.headers) else {
            return StatusCode::NO_CONTENT;
        };
        let Ok(json) = serde_json::from_slice(&body) else {
            return StatusCode::BAD_REQUEST;
        };
        let Some(delivery) = delivery(event, &json) else {
            return StatusCode::NO_CONTENT;
        };
        if !self
            .route
            .repos
            .iter()
            .any(|r| same_repo(r, &delivery.repo))
        {
            return StatusCode::NO_CONTENT;
        }
        self.enqueue(signature, delivery)
    }
}

async fn serve(listener: TcpListener, ingress: Arc<Ingress>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                let Ok((stream, _)) = accepted else {
                    tracing::warn!("no se pudo aceptar una conexión de webhooks");
                    break;
                };
                let ingress = ingress.clone();
                connections.spawn(async move {
                    let service = hyper::service::service_fn(move |req| {
                        let ingress = ingress.clone();
                        async move {
                            let mut reply = Response::new(Full::new(Bytes::new()));
                            *reply.status_mut() = ingress.handle(req).await;
                            Ok::<_, Infallible>(reply)
                        }
                    });
                    let conn = hyper::server::conn::http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(INPUT_TIMEOUT)
                        .max_buf_size(16 * 1024)
                        .keep_alive(false)
                        .serve_connection(TokioIo::new(stream), service);
                    let _ = tokio::time::timeout(INPUT_TIMEOUT * 3, conn).await;
                });
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn reconcile(
    hub: Weak<Hub>,
    plugin: String,
    kind: PluginKind,
    mut rx: mpsc::Receiver<Delivery>,
) {
    while let Some(delivery) = rx.recv().await {
        let Some(hub) = hub.upgrade().filter(|h| !h.is_draining()) else {
            break;
        };
        let candidate = |task: &omabot_proto::Task| {
            (delivery.number.is_some() && task.pr_number == delivery.number)
                || delivery
                    .sha
                    .as_deref()
                    .zip(task.head_sha.as_deref())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        };
        let Ok(tasks) = hub.tasks_in(prsync::syncable_state) else {
            tracing::warn!("no se pudieron leer las tareas para el webhook de forja");
            continue;
        };
        for task in tasks.iter().filter(|t| prsync::syncable(t) && candidate(t)) {
            if let Some(repo) = &task.repo
                && !repo
                    .parse::<RepoRef>()
                    .is_ok_and(|r| same_repo(&delivery.repo, &r))
            {
                continue;
            }
            if hub.checks_in_ci_for(task)
                && delivery.ci_failed
                && task.repo.is_some()
                && delivery
                    .sha
                    .as_deref()
                    .zip(task.head_sha.as_deref())
                    .is_some_and(|(event, head)| event.eq_ignore_ascii_case(head))
            {
                // La entrega autenticada acredita el fallo aunque no quede una cuenta
                // autorizada para consultar el PR al quitarle el programador.
                hub.warn_red_ci_unassigned(task, task.head_sha.as_deref().unwrap_or_default());
            }
            if hub
                .sync_task_pr_if(task.id, None, |task, actual_plugin, repo| {
                    candidate(task)
                        && actual_plugin.id == plugin
                        && actual_plugin.kind == kind
                        && same_repo(&delivery.repo, repo)
                })
                .await
                .is_err()
            {
                tracing::debug!(task = %task.id, "no se pudo reconciliar el PR desde el webhook");
            }
        }
    }
}
