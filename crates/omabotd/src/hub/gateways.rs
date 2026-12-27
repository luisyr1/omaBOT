//! Pasarelas de chat en el `Hub` (#137, #138): configuración, emparejamiento y el ir y venir
//! de mensajes entre un servicio de mensajería (hoy, Telegram) y los canales de omaBOT.
//!
//! - **Apagadas por defecto.** La persona guarda el token (va al llavero; en
//!   `daemon_settings`, `gateway.<servicio>`, solo su referencia) y la enciende.
//! - **Quién puede hablar.** Solo los chats emparejados y, en ellos, solo la persona que mandó
//!   el código. El código lo da la app o la CLI (`gateway_pair`), vale una hora y cinco fallos
//!   lo invalidan. Los demás se ignoran en silencio y quedan contados en `gateway_rejections`
//!   (sin el texto). Por defecto, solo conversaciones privadas.
//! - **Entrada.** Un mensaje de un chat emparejado es un mensaje de la persona
//!   (`Author::Human`) en el canal del bot con el que habla el chat (el principal, o el que
//!   elija con `/bot`): pasa por todo lo de siempre (cola del bot ocupado, «para», escáner…).
//! - **Salida.** Lo que escriben los bots en ese canal sale por el chat. Las respuestas a lo
//!   que se escribió desde el chat llevan antes un borrador que se edita (como mucho cada
//!   [`DRAFT_EDIT_EVERY`]) y suenan; lo demás va en silencio. Las preguntas de los bots salen
//!   como tarjetas con botones; las peticiones de secreto, nunca: «abre la app».
//! - **Parte diario**, si el chat lo pide (`/parte si` o la app).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{
    Author, BotId, BotState, ErrorCode, Event, GatewayChat, GatewayChatKind, GatewayKind,
    GatewayRejection, GatewayState, GatewayStatus, MAX_GATEWAY_CHATS, MessageId,
    PAIRING_CODE_TTL_MS, PAIRING_MAX_FAILURES, Question, QuestionAudience, QuestionId,
    QuestionState, Reply, Request, SecretString, normalize_pairing_code, now_ms,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use super::{After, Failure, Hub, bad, lock};
use crate::gateway::{
    Button, COMMANDS, ChatCommand, ChatRef, Gateway, GatewayErrorKind, GatewayResult, HELP,
    Inbound, Outbound, RemoteFile, SenderRef, TextFormat, new_pairing_code, parse_command,
    same_code, tail,
};

mod actions;
mod delivery;
mod progress;
mod telegram_layout;
use actions::{BotMenu, CardInput, CardRejection, OPEN_APP, app_only, approval, nonce, same_pair};
use delivery::{NoticeMode, Payload};

// Todas las vías de texto del Hub pasan por este punto, también las que no usan
// la cola. Las filas duraderas conservan su formato explícito al releerse.
macro_rules! text_origins {
    ($($origin:ident => $format:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug)]
        enum TextOrigin { $($origin),+ }

        impl TextOrigin {
            fn prepare(self, mut out: Outbound) -> Outbound {
                out.format = match self { $(Self::$origin => TextFormat::$format),+ };
                out
            }

            #[cfg(test)]
            const MATRIX: &'static [(Self, TextFormat)] =
                &[$((Self::$origin, TextFormat::$format)),+];
        }
    };
}

text_origins! {
    QueuedLiteral => Plain,
    QueuedMarkdown => Markdown,
    TeamDigest => Markdown,
    Draft => Plain,
    TurnCancelled => Plain,
    TurnError => Plain,
    Progress => Plain,
    PermissionResult => Plain,
    QuestionResult => Markdown,
    AttachmentRejected => Plain,
}

impl TextOrigin {
    fn queued(out: &Outbound) -> Self {
        match out.format {
            TextFormat::Plain => Self::QueuedLiteral,
            TextFormat::Markdown => Self::QueuedMarkdown,
        }
    }

    async fn send(self, gw: &dyn Gateway, chat: &str, out: Outbound) -> GatewayResult<String> {
        gw.send(chat, &self.prepare(out)).await
    }

    async fn edit(
        self,
        gw: &dyn Gateway,
        chat: &str,
        reference: &str,
        out: Outbound,
    ) -> GatewayResult<()> {
        gw.edit(chat, reference, &self.prepare(out)).await
    }

    async fn reply(
        self,
        gw: &dyn Gateway,
        chat: &str,
        reference: &str,
        out: Outbound,
    ) -> GatewayResult<String> {
        gw.send_reply(chat, reference, &self.prepare(out)).await
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TelegramNotice {
    Routine,
    Merge,
}

/// Solo se llama con el prompt marcado por el publicador interno, nunca con la
/// respuesta del motor. Por defecto, no agrupar.
fn classify_telegram_notice(prompt: &str) -> Option<TelegramNotice> {
    if prompt.starts_with("El PR #") && prompt.contains(" está listo para fusionar: no es ") {
        return Some(TelegramNotice::Merge);
    }
    let first = prompt.lines().next()?;
    if (first.starts_with("Intento ")
        && first.ends_with(": terminado.")
        && !prompt.contains("Ojo: el resultado no cumple el esquema")
        && (prompt.ends_with("Comprueba el resultado (pr_status si hay PR) y sigue con el plan.")
            || prompt.ends_with("aprobar y fusionar es siempre de la persona.")))
        || (first.starts_with("El PR #") && first.ends_with("la tarea pasa a merged."))
    {
        Some(TelegramNotice::Routine)
    } else {
        None
    }
}

/// Largo máximo de la petición entera en una tarjeta del chat (#341); más larga, se lee en la
/// app.
const CARD_REQUEST_MAX: usize = 2500;

/// Clasificación de riesgo para el botón remoto.
fn remote_motor_approval(explain: &omabot_proto::ApprovalExplain) -> bool {
    explain.groupable
        && !explain.unclassified
        && explain.risk == omabot_proto::ApprovalRisk::Low
        && explain
            .detail
            .as_deref()
            .unwrap_or(&explain.request)
            .chars()
            .count()
            <= CARD_REQUEST_MAX
}
/// Mínimo entre dos ediciones del borrador de una respuesta.
pub(crate) const DRAFT_EDIT_EVERY: Duration = Duration::from_millis(1500);
/// Caracteres del final de la respuesta que enseña el borrador.
const DRAFT_TAIL: usize = 3000;
/// Turnos lanzados desde un chat que se recuerdan (para no crecer sin límite).
const MAX_TRACKED_TURNS: usize = 512;
/// Espera mínima entre dos sondeos vacíos (por si el servicio no espera).
const MIN_POLL_GAP: Duration = Duration::from_millis(200);
/// Espera tras un fallo que no se arregla solo antes de volver a probar.
const CONFLICT_RETRY: Duration = Duration::from_secs(60);

fn settings_key(kind: GatewayKind) -> String {
    format!("gateway.{}", kind.as_str())
}

fn cursor_key(kind: GatewayKind) -> String {
    format!("gateway.{}.cursor", kind.as_str())
}

/// Lo que se guarda de cada pasarela en `daemon_settings`. El token, no: solo su referencia
/// en el llavero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredConfig {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "yes")]
    dm_only: bool,
    #[serde(default = "yes")]
    mentions_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
}

fn yes() -> bool {
    true
}

impl Default for StoredConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            dm_only: true,
            mentions_only: true,
            token_ref: None,
            account: None,
        }
    }
}

/// Cómo se construye el adaptador de cada servicio (simulable en los tests).
pub(crate) trait GatewayFactory: Send + Sync {
    fn build(&self, kind: GatewayKind, token: SecretString) -> Result<Arc<dyn Gateway>, String>;
}

/// Los adaptadores de verdad, por HTTP.
struct HttpGateways {
    telegram_api: String,
    poll_timeout_s: u64,
}

impl GatewayFactory for HttpGateways {
    fn build(&self, kind: GatewayKind, token: SecretString) -> Result<Arc<dyn Gateway>, String> {
        match kind {
            GatewayKind::Telegram => Ok(Arc::new(crate::gateway::telegram::Telegram::new(
                &self.telegram_api,
                token,
                self.poll_timeout_s,
            )?)),
            GatewayKind::Slack => Ok(Arc::new(crate::gateway::slack::Slack::new(
                crate::gateway::slack::API,
                token,
            )?)),
            GatewayKind::Discord => Ok(Arc::new(crate::gateway::discord::Discord::new(
                crate::gateway::discord::API,
                token,
            )?)),
        }
    }
}

struct Pending {
    code: String,
    expires_at_ms: i64,
    failures: u32,
}

struct Live {
    tasks: Vec<JoinHandle<()>>,
}

/// Enlaces activos de un chat y su autorización. Acotados para no crecer sin límite.
#[derive(Default, Serialize, Deserialize)]
struct ThreadLinks {
    paired_at_ms: i64,
    tasks: Vec<(String, omabot_proto::TaskId)>,
}

fn thread_key(kind: GatewayKind, chat: &str) -> String {
    format!("gateway.{}.threads.{chat}", kind.as_str())
}

/// Un turno lanzado desde un chat: su respuesta vuelve a ese chat y suena.
#[derive(Clone)]
struct TurnOut {
    kind: GatewayKind,
    chat: String,
    thread: Option<String>,
    paired_at_ms: i64,
    at: Instant,
}

/// Borrador de una respuesta en streaming.
struct Draft {
    kind: GatewayKind,
    chat: String,
    bot: String,
    bot_id: BotId,
    message_ref: Option<String>,
    text: String,
    dirty: bool,
    last: Instant,
}

/// Estado en memoria de las pasarelas.
pub(crate) struct GatewayRuntime {
    off: bool,
    factory: Mutex<Arc<dyn GatewayFactory>>,
    pending: Mutex<HashMap<GatewayKind, Pending>>,
    live: Mutex<HashMap<GatewayKind, Live>>,
    conn: Mutex<HashMap<GatewayKind, (GatewayState, Option<String>)>>,
    delivery_locks: Mutex<HashMap<GatewayKind, Arc<tokio::sync::Mutex<()>>>>,
    delivery_wakes: Mutex<HashMap<GatewayKind, Arc<tokio::sync::Notify>>>,
    turns: Mutex<HashMap<MessageId, TurnOut>>,
    pub(super) progress: progress::Progress,
    bot_menus: Mutex<HashMap<(GatewayKind, String), BotMenu>>,
    drafts: Mutex<HashMap<MessageId, Draft>>,
    /// Configurar y quitar, de uno en uno.
    config_lock: tokio::sync::Mutex<()>,
}

impl GatewayRuntime {
    pub(crate) fn new(settings: &crate::config::GatewaySettings) -> Self {
        Self {
            off: settings.off,
            factory: Mutex::new(Arc::new(HttpGateways {
                telegram_api: settings.telegram_api.clone(),
                poll_timeout_s: settings.poll_timeout_s,
            })),
            pending: Mutex::new(HashMap::new()),
            live: Mutex::new(HashMap::new()),
            conn: Mutex::new(HashMap::new()),
            delivery_locks: Mutex::new(HashMap::new()),
            delivery_wakes: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            progress: progress::Progress::new(),
            bot_menus: Mutex::new(HashMap::new()),
            drafts: Mutex::new(HashMap::new()),
            config_lock: tokio::sync::Mutex::new(()),
        }
    }
}

/// Nombre del estado de un bot para la persona.
fn state_label(state: BotState) -> &'static str {
    match state {
        BotState::Idle | BotState::Celebrating => "libre",
        BotState::Listening | BotState::Thinking | BotState::Working => "trabajando",
        BotState::WaitingApproval => "esperando tu aprobación",
        BotState::Blocked => "bloqueado",
        BotState::Error => "con un error",
        BotState::Sleeping => "dormido",
        BotState::Patrolling => "de ronda",
    }
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl Hub {
    // ───────────────────────────── Configuración ─────────────────────────────

    // La cola necesita distinguir un fallo de lectura de una pasarela apagada
    // para no dormirse con entregas pendientes.
    fn try_gw_config(&self, kind: GatewayKind) -> omabot_store::Result<StoredConfig> {
        let Some(json) = self.db(|s| s.get_setting(&settings_key(kind)))? else {
            return Ok(StoredConfig::default());
        };
        Ok(serde_json::from_str(&json)?)
    }

    fn gw_config(&self, kind: GatewayKind) -> StoredConfig {
        self.try_gw_config(kind).unwrap_or_else(|e| {
            tracing::warn!(
                pasarela = kind.as_str(),
                "no se pudieron leer los ajustes: {e}"
            );
            StoredConfig::default()
        })
    }

    fn save_gw_config(&self, kind: GatewayKind, cfg: &StoredConfig) -> Result<(), Failure> {
        let json = serde_json::to_string(cfg).map_err(|e| (ErrorCode::Internal, e.to_string()))?;
        self.dbx(|s| s.put_setting(&settings_key(kind), &json))
    }

    /// Cambia cómo se construyen los adaptadores (tests).
    #[cfg(test)]
    pub(crate) fn set_gateway_factory(&self, factory: Arc<dyn GatewayFactory>) {
        *lock(&self.gateways.factory) = factory;
    }

    fn set_conn(&self, kind: GatewayKind, state: GatewayState, detail: Option<String>) {
        let changed = {
            let mut conn = lock(&self.gateways.conn);
            let new = (state, detail);
            let changed = conn.get(&kind) != Some(&new);
            conn.insert(kind, new);
            changed
        };
        if changed {
            self.emit_gateway(kind);
        }
    }

    pub(crate) fn gateway_status(&self, kind: GatewayKind) -> GatewayStatus {
        let cfg = self.gw_config(kind);
        let (state, detail) = lock(&self.gateways.conn)
            .get(&kind)
            .cloned()
            .unwrap_or((GatewayState::Off, None));
        let pairing = lock(&self.gateways.pending)
            .get(&kind)
            .filter(|p| p.expires_at_ms > now_ms())
            .map(|p| p.expires_at_ms);
        GatewayStatus {
            kind,
            configured: cfg.token_ref.is_some(),
            enabled: cfg.enabled,
            dm_only: cfg.dm_only,
            mentions_only: kind != GatewayKind::Telegram && cfg.mentions_only,
            state: if cfg.enabled {
                state
            } else {
                GatewayState::Off
            },
            detail: if cfg.enabled { detail } else { None },
            account: cfg.account,
            delivery_paused_since_ms: (cfg.enabled && !self.gateways.off)
                .then(|| self.circuit(kind).ok()?.opened_at_ms)
                .flatten(),
            chats: self.db(|s| s.gateway_chats(kind)).unwrap_or_default(),
            pairing_expires_at_ms: pairing,
            rejected: self.db(|s| s.gateway_rejections(kind)).unwrap_or_default(),
        }
    }

    fn emit_gateway(&self, kind: GatewayKind) {
        self.emit(Event::GatewayChanged {
            gateway: Box::new(self.gateway_status(kind)),
        });
    }

    pub(super) fn gateways_reply(&self) -> Reply {
        Reply::Gateways {
            gateways: GatewayKind::ALL
                .iter()
                .map(|k| self.gateway_status(*k))
                .collect(),
        }
    }

    fn gateway_reply(&self, kind: GatewayKind) -> Reply {
        Reply::Gateway {
            gateway: self.gateway_status(kind),
        }
    }

    /// `gateway_configure`: token (al llavero, comprobado con el servicio), encender o apagar
    /// y solo privados.
    pub(super) async fn configure_gateway(
        &self,
        kind: GatewayKind,
        token: Option<SecretString>,
        enabled: Option<bool>,
        dm_only: Option<bool>,
        mentions_only: Option<bool>,
    ) -> Result<Reply, Failure> {
        let _guard = self.gateways.config_lock.lock().await;
        let mut cfg = self.gw_config(kind);
        let mut fresh_token = None;
        if let Some(token) = token {
            let token = SecretString::new(token.expose().trim());
            let factory = lock(&self.gateways.factory).clone();
            let gw = factory.build(kind, token.clone()).map_err(bad)?;
            // Desde ya, el log y los errores lo tapan.
            self.timeline.remember_secret(token.expose());
            if kind == GatewayKind::Slack {
                for part in token.expose().split_ascii_whitespace() {
                    self.timeline.remember_secret(part);
                }
            }
            let account = match gw.whoami().await {
                Ok(account) => Some(account),
                Err(e) if e.kind == GatewayErrorKind::Unauthorized => {
                    return Err(bad(format!(
                        "{} no acepta ese token: revísalo (no se ha guardado)",
                        kind.label()
                    )));
                }
                Err(e) => {
                    // Sin red se guarda igual; la conexión dirá si funciona.
                    tracing::warn!(
                        pasarela = kind.as_str(),
                        error = ?e.kind,
                        "no se pudo comprobar el token"
                    );
                    None
                }
            };
            let previous = self.read_secret(cfg.token_ref.clone()).await?;
            // No entregar a una cuenta nueva lo que iba a la anterior.
            if cfg.token_ref.is_some() && previous.as_deref() != Some(token.expose()) {
                self.quiesce_gateway(kind).await;
                self.forget_gateway_controls(kind);
                self.dbx(|s| s.clear_gateway_deliveries(kind, &delivery::circuit_key(kind)))?;
                if kind != GatewayKind::Telegram {
                    self.dbx(|s| s.forget_gateway(kind))?;
                    self.dbx(|s| s.put_setting(&cursor_key(kind), ""))?;
                    lock(&self.gateways.pending).remove(&kind);
                    cfg.account = None;
                }
                self.touch_attention();
            }
            let reference = cfg
                .token_ref
                .clone()
                .unwrap_or_else(crate::secrets::new_reference);
            let (r, value) = (reference.clone(), token.expose().to_owned());
            let label = format!("omaBOT · pasarela {}", kind.label());
            self.with_secrets(move |s| s.set(&r, &label, &value))
                .await?;
            cfg.token_ref = Some(reference);
            cfg.account = account.or(cfg.account);
            fresh_token = Some(token);
            tracing::info!(
                pasarela = kind.as_str(),
                "token de la pasarela guardado en el llavero"
            );
        }
        if let Some(d) = dm_only {
            cfg.dm_only = d;
        }
        if let Some(m) = mentions_only {
            cfg.mentions_only = m;
        }
        if let Some(e) = enabled {
            if e && cfg.token_ref.is_none() {
                return Err(bad(format!(
                    "falta el token del bot de {}: configúralo antes de encenderla",
                    kind.label()
                )));
            }
            cfg.enabled = e;
        }
        self.save_gw_config(kind, &cfg)?;
        // Con un token nuevo o al encender/apagar, se reinicia la conexión.
        self.quiesce_gateway(kind).await;
        if cfg.enabled && !self.gateways.off {
            let token = match fresh_token {
                Some(t) => Some(t),
                None => self
                    .read_secret(cfg.token_ref.clone())
                    .await?
                    .map(SecretString::new),
            };
            match token {
                Some(token) => {
                    let factory = lock(&self.gateways.factory).clone();
                    let gw = factory.build(kind, token).map_err(bad)?;
                    self.arc()?.start_gateway(gw);
                }
                None => self.set_conn(
                    kind,
                    GatewayState::Error,
                    Some("el token no está en el llavero: vuelve a configurarlo".into()),
                ),
            }
        } else {
            self.set_conn(kind, GatewayState::Off, None);
        }
        tracing::info!(
            pasarela = kind.as_str(),
            encendida = cfg.enabled,
            solo_privados = cfg.dm_only,
            "pasarela configurada"
        );
        self.touch_attention();
        self.emit_gateway(kind);
        Ok(self.gateway_reply(kind))
    }

    /// `gateway_remove`: la apaga, borra el token del llavero y olvida chats y rechazos.
    pub(super) async fn remove_gateway(&self, kind: GatewayKind) -> Result<Reply, Failure> {
        let _guard = self.gateways.config_lock.lock().await;
        self.quiesce_gateway(kind).await;
        let cfg = self.gw_config(kind);
        if let Some(r) = cfg.token_ref {
            self.with_secrets(move |s| s.delete(&r)).await?;
        }
        self.dbx(|s| s.forget_gateway(kind))?;
        self.dbx(|s| s.put_setting(&delivery::circuit_key(kind), ""))?;
        self.touch_attention();
        self.save_gw_config(kind, &StoredConfig::default())?;
        self.dbx(|s| s.put_setting(&cursor_key(kind), ""))?;
        lock(&self.gateways.pending).remove(&kind);
        lock(&self.gateways.conn).remove(&kind);
        self.forget_gateway_controls(kind);
        tracing::info!(pasarela = kind.as_str(), "pasarela quitada");
        self.emit_gateway(kind);
        Ok(self.gateway_reply(kind))
    }

    fn forget_gateway_controls(&self, kind: GatewayKind) {
        self.gateways.progress.forget(kind);
        lock(&self.gateways.bot_menus).retain(|(service, _), _| *service != kind);
    }

    /// `gateway_pair`: un código nuevo (sustituye al anterior).
    pub(super) fn pair_gateway(&self, kind: GatewayKind) -> Result<Reply, Failure> {
        let cfg = self.gw_config(kind);
        if cfg.token_ref.is_none() {
            return Err(bad(format!(
                "configura antes el token del bot de {}",
                kind.label()
            )));
        }
        if !cfg.enabled {
            return Err(bad(format!(
                "enciende antes la pasarela de {}: el código se lee desde ella",
                kind.label()
            )));
        }
        if self.db(|s| s.gateway_chats(kind)).unwrap_or_default().len() >= MAX_GATEWAY_CHATS {
            return Err(bad(format!(
                "ya hay {MAX_GATEWAY_CHATS} chats emparejados: quita alguno antes"
            )));
        }
        let code = new_pairing_code().map_err(|e| (ErrorCode::Internal, e.to_string()))?;
        let expires_at_ms = now_ms() + PAIRING_CODE_TTL_MS;
        lock(&self.gateways.pending).insert(
            kind,
            Pending {
                code: code.clone(),
                expires_at_ms,
                failures: 0,
            },
        );
        // El código no va al log.
        tracing::info!(pasarela = kind.as_str(), "código de emparejamiento nuevo");
        self.emit_gateway(kind);
        Ok(Reply::GatewayPairing {
            gateway: kind,
            code,
            expires_at_ms,
        })
    }

    pub(super) fn unpair_gateway(&self, kind: GatewayKind, chat: &str) -> Result<Reply, Failure> {
        if !self.dbx(|s| s.unpair_gateway_chat(kind, chat.trim()))? {
            return Err(super::not_found(format!(
                "no hay ningún chat emparejado {chat}"
            )));
        }
        lock(&self.gateways.bot_menus).remove(&(kind, chat.to_owned()));
        tracing::info!(pasarela = kind.as_str(), "chat desemparejado");
        self.touch_attention();
        self.emit_gateway(kind);
        Ok(self.gateway_reply(kind))
    }

    pub(super) fn update_gateway_chat(
        &self,
        kind: GatewayKind,
        chat: &str,
        brief: Option<bool>,
    ) -> Result<Reply, Failure> {
        let chat = chat.trim();
        if self.dbx(|s| s.gateway_chat(kind, chat))?.is_none() {
            return Err(super::not_found(format!(
                "no hay ningún chat emparejado {chat}"
            )));
        }
        if let Some(b) = brief {
            self.dbx(|s| s.set_gateway_chat_brief(kind, chat, b))?;
        }
        self.emit_gateway(kind);
        Ok(self.gateway_reply(kind))
    }

    // ───────────────────────────── Arranque y parada ─────────────────────────────

    /// Al arrancar el daemon: conecta las pasarelas encendidas (el token se lee del llavero).
    pub(crate) fn spawn_gateways(self: &Arc<Self>) {
        if self.gateways.off {
            return;
        }
        for kind in GatewayKind::ALL {
            let cfg = self.gw_config(*kind);
            if !cfg.enabled || cfg.token_ref.is_none() {
                continue;
            }
            let hub = self.clone();
            let kind = *kind;
            tokio::spawn(async move {
                let _guard = hub.gateways.config_lock.lock().await;
                let cfg = hub.gw_config(kind);
                if !cfg.enabled || cfg.token_ref.is_none() {
                    return;
                }
                hub.set_conn(kind, GatewayState::Connecting, None);
                let token = match hub.read_secret(cfg.token_ref.clone()).await {
                    Ok(Some(t)) => SecretString::new(t),
                    Ok(None) => {
                        hub.set_conn(
                            kind,
                            GatewayState::Error,
                            Some("el token no está en el llavero: vuelve a configurarlo".into()),
                        );
                        return;
                    }
                    Err((_, e)) => {
                        hub.set_conn(kind, GatewayState::Error, Some(format!("llavero: {e}")));
                        return;
                    }
                };
                if kind == GatewayKind::Slack {
                    for part in token.expose().split_ascii_whitespace() {
                        hub.timeline.remember_secret(part);
                    }
                }
                let factory = lock(&hub.gateways.factory).clone();
                match factory.build(kind, token) {
                    Ok(gw) => hub.start_gateway(gw),
                    Err(e) => hub.set_conn(kind, GatewayState::Error, Some(e)),
                }
            });
        }
    }

    /// Para todas las pasarelas (apagado del daemon).
    pub(crate) fn stop_gateways(&self) {
        for kind in GatewayKind::ALL {
            self.stop_gateway(*kind);
        }
    }

    fn stop_gateway(&self, kind: GatewayKind) {
        self.abort_gateway(kind);
    }

    fn abort_gateway(&self, kind: GatewayKind) -> Vec<JoinHandle<()>> {
        lock(&self.gateways.drafts).retain(|_, d| d.kind != kind);
        let Some(live) = lock(&self.gateways.live).remove(&kind) else {
            return Vec::new();
        };
        for t in &live.tasks {
            t.abort();
        }
        tracing::info!(pasarela = kind.as_str(), "pasarela parada");
        live.tasks
    }

    async fn quiesce_gateway(&self, kind: GatewayKind) {
        for t in self.abort_gateway(kind) {
            let _ = t.await;
        }
    }

    /// Arranca la recepción, la captura de eventos y el consumo de la cola persistente.
    pub(crate) fn start_gateway(self: &Arc<Self>, gw: Arc<dyn Gateway>) {
        let kind = gw.kind();
        self.stop_gateway(kind);
        self.set_conn(kind, GatewayState::Connecting, None);
        let rx = self.events.subscribe();
        let progress = self.start_gateway_progress(gw.clone());
        let inbound = tokio::spawn(self.clone().inbound_loop(gw.clone()));
        let outbound = tokio::spawn(self.clone().outbound_loop(gw.clone(), rx));
        let delivery = tokio::spawn(self.clone().delivery_loop(gw));
        lock(&self.gateways.live).insert(
            kind,
            Live {
                tasks: vec![inbound, outbound, delivery, progress],
            },
        );
        tracing::info!(pasarela = kind.as_str(), "pasarela en marcha");
    }

    async fn inbound_loop(self: Arc<Self>, gw: Arc<dyn Gateway>) {
        let kind = gw.kind();
        let mut commands = COMMANDS.to_vec();
        if kind == GatewayKind::Telegram {
            commands.push(("avisos", "Novedades: agrupados, todos o importantes"));
        }
        if let Err(e) = gw.set_commands(&commands).await {
            tracing::debug!(pasarela = kind.as_str(), error = ?e.kind, "no se pudo publicar el menú");
        }
        let mut backoff = Duration::from_secs(1);
        // Telegram usa un cursor ordenado. Los sockets entregan identificadores opacos y
        // pueden repetir un evento entre otros: conserva una ventana persistente.
        let mut seen: std::collections::VecDeque<String> = if kind == GatewayKind::Telegram {
            Default::default()
        } else {
            self.db(|s| s.get_setting(&cursor_key(kind)))
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_str(&value).ok())
                .unwrap_or_default()
        };
        loop {
            let cursor = self
                .db(|s| s.get_setting(&cursor_key(kind)))
                .ok()
                .flatten()
                .filter(|c| !c.is_empty());
            let started = Instant::now();
            match gw.poll(cursor.as_deref()).await {
                Ok(batch) => {
                    backoff = Duration::from_secs(1);
                    self.set_conn(kind, GatewayState::Connected, None);
                    let empty = batch.is_empty();
                    for received in batch {
                        // El cursor se guarda antes de atender: un mensaje se atiende como
                        // mucho una vez, aunque el daemon se pare a medias.
                        let checkpoint = if kind == GatewayKind::Telegram {
                            received.cursor.clone()
                        } else {
                            if seen.contains(&received.cursor) {
                                continue;
                            }
                            seen.push_back(received.cursor.clone());
                            if seen.len() > 512 {
                                seen.pop_front();
                            }
                            serde_json::json!(seen).to_string()
                        };
                        if let Err(e) = self.db(|s| s.put_setting(&cursor_key(kind), &checkpoint)) {
                            tracing::warn!(
                                pasarela = kind.as_str(),
                                "no se pudo guardar el cursor: {e}"
                            );
                        }
                        if let Some(item) = received.item {
                            self.gateway_inbound(gw.as_ref(), item).await;
                        }
                    }
                    if empty && started.elapsed() < MIN_POLL_GAP {
                        tokio::time::sleep(MIN_POLL_GAP).await;
                    }
                }
                Err(e) => {
                    let wait = match e.kind {
                        GatewayErrorKind::Unauthorized => {
                            tracing::warn!(pasarela = kind.as_str(), error = ?e.kind, "pasarela parada");
                            self.set_conn(kind, GatewayState::Error, Some(e.detail));
                            return;
                        }
                        GatewayErrorKind::Conflict => {
                            self.set_conn(kind, GatewayState::Error, Some(e.detail.clone()));
                            CONFLICT_RETRY
                        }
                        GatewayErrorKind::RateLimited(s) => Duration::from_secs(s),
                        GatewayErrorKind::Network
                        | GatewayErrorKind::Uncertain
                        | GatewayErrorKind::Rejected => {
                            self.set_conn(kind, GatewayState::Connecting, Some(e.detail.clone()));
                            let wait = backoff;
                            backoff = (backoff * 2).min(Duration::from_secs(60));
                            wait
                        }
                    };
                    tracing::debug!(pasarela = kind.as_str(), error = ?e.kind, espera_s = wait.as_secs(), "falló el sondeo de la pasarela");
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    async fn outbound_loop(
        self: Arc<Self>,
        gw: Arc<dyn Gateway>,
        mut rx: tokio::sync::broadcast::Receiver<super::Published>,
    ) {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                ev = rx.recv() => match ev {
                    // La espera de compilación cambia la tarjeta local, no la tarea.
                    Ok(p) if p.seq.is_none() && matches!(p.event, Event::TaskUpdated { .. }) => {}
                    Ok(p) => self.gateway_event(gw.as_ref(), &p.event).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(pasarela = gw.kind().as_str(), perdidos = n, "la pasarela se ha quedado atrás");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
                // Solo este consumidor recibe los deltas que ensucian un borrador.
                _ = tick.tick(), if lock(&self.gateways.drafts).values().any(|d| d.kind == gw.kind() && d.dirty)
                    => self.flush_drafts(gw.as_ref(), false).await,
            }
        }
    }

    // ───────────────────────────── Lo que llega ─────────────────────────────

    /// Ignora a un remitente: lo cuenta (sin el texto) y nada más. No se le contesta.
    fn reject_sender(&self, kind: GatewayKind, chat: &ChatRef, sender: &SenderRef, reason: &str) {
        let at = now_ms();
        let r = GatewayRejection {
            sender_id: sender.id.clone(),
            name: clip(&sender.name, 80),
            chat_kind: chat.kind,
            reason: reason.to_owned(),
            count: 1,
            first_at_ms: at,
            last_at_ms: at,
        };
        if let Err(e) = self.db(|s| s.record_gateway_rejection(kind, &r)) {
            tracing::warn!("no se pudo apuntar el rechazo: {e}");
        }
        tracing::info!(
            pasarela = kind.as_str(),
            remitente = "[oculto]",
            chat = "[oculto]",
            motivo = reason,
            "remitente no autorizado: ignorado"
        );
        self.emit_gateway(kind);
    }

    /// Atiende algo que llega del servicio. Solo pasa de aquí lo de un chat emparejado y de su
    /// persona; lo demás se ignora (o, si trae el código pendiente, empareja el chat).
    pub(crate) async fn gateway_inbound(self: &Arc<Self>, gw: &dyn Gateway, item: Inbound) {
        let kind = gw.kind();
        let (chat, sender) = match &item {
            Inbound::Message { chat, sender, .. } | Inbound::Button { chat, sender, .. } => {
                (chat.clone(), sender.clone())
            }
        };
        if sender.is_bot {
            self.reject_sender(kind, &chat, &sender, "es otro bot");
            return;
        }
        let cfg = self.gw_config(kind);
        if !cfg.enabled {
            return;
        }
        if chat.kind == GatewayChatKind::Group && cfg.dm_only {
            self.reject_sender(
                kind,
                &chat,
                &sender,
                "grupo (solo se admiten chats privados)",
            );
            return;
        }
        if kind != GatewayKind::Telegram
            && chat.kind == GatewayChatKind::Group
            && cfg.mentions_only
            && !chat.mentioned
            && matches!(&item, Inbound::Message { .. })
        {
            return;
        }
        let paired = self.db(|s| s.gateway_chat(kind, &chat.id)).ok().flatten();
        let paired = match paired {
            Some(p) if p.user_id == sender.id => p,
            Some(_) => {
                self.reject_sender(kind, &chat, &sender, "otra persona en un chat emparejado");
                return;
            }
            None => {
                if chat.thread.is_some() {
                    return;
                }
                let code = match &item {
                    Inbound::Message { text, .. } => pairing_candidate(text),
                    Inbound::Button { .. } => None,
                };
                match code {
                    Some(code) => self.try_pair(gw, &chat, &sender, &code).await,
                    None => self.reject_sender(kind, &chat, &sender, "chat sin emparejar"),
                }
                return;
            }
        };
        let _ = self.db(|s| s.touch_gateway_chat(kind, &chat.id, now_ms()));
        match item {
            Inbound::Message {
                mut text,
                reply_to,
                quote,
                files,
                message_ref,
                ..
            } => {
                if kind != GatewayKind::Telegram
                    && let Some(command) =
                        text.strip_prefix("omabot ").filter(|s| s.starts_with('/'))
                {
                    text = command.into();
                }
                self.gateway_message(
                    gw,
                    &paired,
                    &message_ref,
                    text,
                    (reply_to, quote),
                    files,
                    chat.thread,
                )
                .await
            }
            Inbound::Button {
                callback_id,
                data,
                message_ref,
                ..
            } => {
                self.gateway_button(
                    gw,
                    &paired,
                    callback_id.expose(),
                    &data,
                    message_ref.as_deref(),
                )
                .await
            }
        }
    }

    async fn try_pair(&self, gw: &dyn Gateway, chat: &ChatRef, sender: &SenderRef, code: &str) {
        let kind = gw.kind();
        let receipt = super::receipts::ReceiptDraft::new("conexion", "iniciada")
            .operation(kind.as_str())
            .actor(omabot_proto::ReceiptActor::Human);
        let now = now_ms();
        let outcome = {
            let mut pending = lock(&self.gateways.pending);
            match pending.get_mut(&kind) {
                Some(p) if p.expires_at_ms > now && same_code(&p.code, code) => {
                    pending.remove(&kind);
                    Ok(())
                }
                Some(p) if p.expires_at_ms > now => {
                    p.failures += 1;
                    if p.failures >= PAIRING_MAX_FAILURES {
                        pending.remove(&kind);
                        tracing::warn!(
                            pasarela = kind.as_str(),
                            "demasiados códigos incorrectos: el código pendiente queda anulado"
                        );
                    }
                    Err("código de emparejamiento incorrecto")
                }
                _ => Err("chat sin emparejar"),
            }
        };
        if let Err(reason) = outcome {
            self.receipt(receipt.with_outcome("denegada"));
            self.reject_sender(kind, chat, sender, reason);
            return;
        }
        let count = self.db(|s| s.gateway_chats(kind)).unwrap_or_default().len();
        if count >= MAX_GATEWAY_CHATS {
            self.receipt(receipt.with_outcome("denegada"));
            self.reject_sender(kind, chat, sender, "demasiados chats emparejados");
            return;
        }
        let row = GatewayChat {
            chat_id: chat.id.clone(),
            user_id: sender.id.clone(),
            name: clip(
                if chat.title.is_empty() {
                    &sender.name
                } else {
                    &chat.title
                },
                80,
            ),
            kind: chat.kind,
            paired_at_ms: now,
            bot_id: None,
            brief: false,
            last_seen_ms: Some(now),
        };
        if let Err(e) = self.db(|s| s.pair_gateway_chat(kind, &row)) {
            self.receipt(receipt.with_outcome("fallida"));
            tracing::warn!("no se pudo emparejar el chat: {e}");
            return;
        }
        self.persist_receipt(receipt.with_outcome("completada"))
            .await;
        tracing::info!(pasarela = kind.as_str(), "chat emparejado");
        self.emit_gateway(kind);
        let target = self.chat_bot_name(&row);
        let text = format!(
            "Emparejado con omaBOT ✓\n\nHablas con {target}. Escribe lo que quieras; /ayuda para ver \
             qué más puedes hacer desde aquí."
        );
        self.say(gw, &row.chat_id, &text, false).await;
    }

    /// Guarda un aviso en texto plano. Cada respuesta a una acción nueva es un envío nuevo.
    async fn say(&self, gw: &dyn Gateway, chat: &str, text: &str, silent: bool) {
        self.enqueue_outbound(
            gw.kind(),
            chat,
            &format!("aviso:{}", uuid::Uuid::now_v7()),
            vec![Payload::text(Outbound::plain(text).silent(silent))],
        );
    }

    /// Bot con el que habla un chat: el elegido si sigue en el equipo; si no, el principal.
    fn chat_bot(&self, chat: &GatewayChat) -> Option<omabot_proto::Bot> {
        if let Some(id) = chat.bot_id
            && let Ok(Some(bot)) = self.db(|s| s.get_bot(id))
        {
            return Some(bot);
        }
        self.db(|s| s.front_bot()).ok().flatten()
    }

    fn chat_bot_name(&self, chat: &GatewayChat) -> String {
        self.chat_bot(chat)
            .map(|b| b.name)
            .unwrap_or_else(|| "nadie (no hay bot principal)".into())
    }

    /// Canal que sigue un chat: el del bot con el que habla.
    fn chat_channel(&self, chat: &GatewayChat) -> Option<omabot_proto::ChannelId> {
        self.chat_bot(chat).and_then(|b| b.channel_id)
    }

    /// Ejecuta una petición como un cliente más y lanza el turno que deje preparado.
    async fn gw_request(self: &Arc<Self>, req: Request) -> Result<Reply, String> {
        let (reply, after) = self.handle(req).await;
        self.run_after(after);
        match reply {
            Reply::Error { message, .. } => Err(message),
            r => Ok(r),
        }
    }

    fn run_after(self: &Arc<Self>, after: After) {
        match after {
            After::RunTurn(job) | After::RunCi(job, _) => {
                tokio::spawn(self.clone().run_turn(job));
            }
            After::RunGroup(job) => {
                tokio::spawn(self.clone().run_group(job));
            }
            After::Nothing | After::Subscribe(_) => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn gateway_message(
        self: &Arc<Self>,
        gw: &dyn Gateway,
        chat: &GatewayChat,
        message_ref: &str,
        text: String,
        // A qué mensaje del servicio contesta y lo que cita de él (#382).
        (reply_to, quote): (Option<String>, Option<String>),
        files: Vec<RemoteFile>,
        thread: Option<String>,
    ) {
        let kind = gw.kind();
        if kind == GatewayKind::Telegram {
            self.enqueue_outbound(
                kind,
                &chat.chat_id,
                &format!("corte-avisos:{message_ref}"),
                vec![Payload::DigestBoundary {}],
            );
            if files.is_empty()
                && let Some(rest) = text.trim().strip_prefix("/avisos")
                && (rest.is_empty() || rest.starts_with([' ', '@', '\t']))
            {
                let arg = if rest.starts_with('@') {
                    rest.split_once(char::is_whitespace)
                        .map_or("", |(_, arg)| arg)
                } else {
                    rest
                }
                .trim();
                let answer = match NoticeMode::parse(arg) {
                    Some(mode) if self.set_notice_mode(chat, mode) => format!("Avisos: {arg}."),
                    Some(_) => "No se pudo guardar el modo de avisos.".into(),
                    None => "Uso: /avisos agrupados|todos|importantes.".into(),
                };
                self.say(gw, &chat.chat_id, &answer, false).await;
                return;
            }
        }
        // Respuesta a una tarjeta: contesta esa pregunta.
        if let Some(to) = &reply_to
            && let Ok(Some(_)) = self.db(|s| s.gateway_card_question(kind, &chat.chat_id, to))
        {
            self.answer_from_chat(gw, chat, message_ref, to, &text)
                .await;
            return;
        }
        if files.is_empty()
            && let Some(cmd) = parse_command(&text)
        {
            self.gateway_command(gw, chat, cmd).await;
            return;
        }
        let Some(bot) = self.chat_bot(chat) else {
            self.say(gw, &chat.chat_id, "No hay ningún bot en el equipo.", false)
                .await;
            return;
        };
        let Some(channel) = bot.channel_id else {
            self.say(
                gw,
                &chat.chat_id,
                &format!("{} no tiene canal.", bot.name),
                false,
            )
            .await;
            return;
        };
        let mut attachments = Vec::new();
        for f in &files {
            match self.import_remote_file(gw, f).await {
                Ok(id) => attachments.push(id),
                Err(e) => {
                    self.say(
                        gw,
                        &chat.chat_id,
                        &format!("No he podido traer «{}»: {e}", f.name),
                        true,
                    )
                    .await
                }
            }
        }
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        // Contesta a un mensaje citándolo (#382): el bot recibe la cita como bloque `> …`.
        let text = match quote.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            Some(q) => super::chat::quoted(q, text.trim()),
            None => text,
        };
        let mut own_task = None;
        let text = if let Some(thread) = &thread {
            match self.gateway_thread_task(kind, chat, thread) {
                Ok(task) => {
                    // El hilo es de una tarea: si es de este bot, el turno se abre en ella.
                    own_task = self.usable_task(bot.id, task);
                    format!("[Hilo de {}, tarea {}]\n\n{text}", kind.label(), task)
                }
                Err((_, error)) => {
                    tracing::warn!(
                        pasarela = kind.as_str(),
                        "no se pudo asociar la tarea del hilo: {error}"
                    );
                    self.say(
                        gw,
                        &chat.chat_id,
                        "No se pudo asociar el hilo a una tarea.",
                        true,
                    )
                    .await;
                    return;
                }
            }
        } else {
            text
        };
        let (reply, after) = self
            .accept_message_once(
                &channel.to_string(),
                text,
                attachments,
                Default::default(),
                None,
                None,
                None,
                own_task,
            )
            .await
            .unwrap_or_else(|(code, message)| {
                let message = self.redact(&message);
                let reply = Reply::Error {
                    code,
                    message,
                    keyring_status: None,
                };
                (reply, After::Nothing)
            });
        // La respuesta se apunta antes de lanzar el turno: así ningún trozo se pierde.
        match &reply {
            Reply::MessageAccepted {
                reply_id,
                responders,
                delivery,
                note,
                ..
            } => {
                {
                    let mut turns = lock(&self.gateways.turns);
                    if turns.len() >= MAX_TRACKED_TURNS
                        && let Some(oldest) =
                            turns.iter().min_by_key(|(_, t)| t.at).map(|(id, _)| *id)
                    {
                        turns.remove(&oldest);
                    }
                    let ids =
                        std::iter::once(*reply_id).chain(responders.iter().map(|r| r.reply_id));
                    for id in ids {
                        turns.insert(
                            id,
                            TurnOut {
                                kind,
                                chat: chat.chat_id.clone(),
                                thread: thread.clone(),
                                paired_at_ms: chat.paired_at_ms,
                                at: Instant::now(),
                            },
                        );
                    }
                }
                let ids: Vec<_> = std::iter::once(*reply_id)
                    .chain(responders.iter().map(|r| r.reply_id))
                    .collect();
                self.track_gateway_progress(kind, chat, thread.as_deref(), message_ref, &ids);
                self.run_after(after);
                if *delivery == omabot_proto::Delivery::Queued {
                    self.say(
                        gw,
                        &chat.chat_id,
                        &format!("{} está ocupado: lo verá en cuanto acabe.", bot.name),
                        true,
                    )
                    .await;
                }
                if let Some(note) = note {
                    self.say(gw, &chat.chat_id, note, true).await;
                }
            }
            Reply::TurnsCancelled { turn_ids } => {
                self.run_after(after);
                let text = if turn_ids.is_empty() {
                    format!("{} no estaba haciendo nada.", bot.name)
                } else {
                    format!("Parado: {} deja lo que estaba haciendo.", bot.name)
                };
                self.say(gw, &chat.chat_id, &text, false).await;
            }
            Reply::ContextCompaction { .. } => {
                self.say(
                    gw,
                    &chat.chat_id,
                    "Contexto compactado. El resumen está en el chat de omaBOT.",
                    false,
                )
                .await;
            }
            Reply::Error { message, .. } => {
                self.say(
                    gw,
                    &chat.chat_id,
                    &format!("No se ha podido enviar: {message}"),
                    false,
                )
                .await;
            }
            _ => self.run_after(after),
        }
    }

    fn thread_links(&self, kind: GatewayKind, chat: &GatewayChat) -> Result<ThreadLinks, Failure> {
        let stored = self.dbx(|s| s.get_setting(&thread_key(kind, &chat.chat_id)))?;
        Ok(stored
            .and_then(|v| serde_json::from_str::<ThreadLinks>(&v).ok())
            .filter(|v| v.paired_at_ms == chat.paired_at_ms)
            .unwrap_or_else(|| ThreadLinks {
                paired_at_ms: chat.paired_at_ms,
                tasks: Vec::new(),
            }))
    }

    /// Vincula el hilo remoto a una tarea normal, sin usar el texto privado como título.
    /// Una nueva autorización del chat no arrastra enlaces de una pareja anterior.
    fn gateway_thread_task(
        &self,
        kind: GatewayKind,
        chat: &GatewayChat,
        thread: &str,
    ) -> Result<omabot_proto::TaskId, Failure> {
        let mut links = self.thread_links(kind, chat)?;
        if let Some((_, id)) = links.tasks.iter().find(|(remote, _)| remote == thread)
            && self.dbx(|s| s.get_task(*id))?.is_some()
        {
            return Ok(*id);
        }
        // No sustituye una tarea ni abre otra al alcanzar el límite.
        links.tasks.retain(|(remote, _)| remote != thread);
        if links.tasks.len() >= 128 {
            return Err(bad("se alcanzó el límite de hilos vinculados en el chat"));
        }
        let task = self.create_task(omabot_proto::Task {
            id: Default::default(),
            title: format!("Hilo de {} · {thread}", kind.label()),
            description: None,
            state: omabot_proto::TaskState::Pending,
            repo: None,
            issue_number: None,
            assigned_bot_id: None,
            worktree_path: None,
            branch: None,
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            waiting_for_check: None,
            note: None,
        })?;
        links.tasks.push((thread.to_owned(), task.id));
        self.dbx(|s| {
            s.put_setting(
                &thread_key(kind, &chat.chat_id),
                &serde_json::json!(links).to_string(),
            )
        })?;
        self.enqueue_routed(
            kind,
            &chat.chat_id,
            Some(thread),
            &format!("hilo:{}", task.id),
            vec![Payload::text(
                Outbound::plain(format!("Hilo vinculado a la tarea {}.", task.id)).silent(true),
            )],
        );
        Ok(task.id)
    }

    /// Descarga un fichero del chat y lo guarda como adjunto (aún sin mensaje).
    async fn import_remote_file(
        &self,
        gw: &dyn Gateway,
        f: &RemoteFile,
    ) -> Result<omabot_proto::AttachmentId, String> {
        let bytes = gw
            .fetch_file(f, self.config.max_attachment_bytes)
            .await
            .map_err(|e| e.detail)?;
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let name = omabot_proto::attachments::sanitize_file_name(&f.name);
        let path = dir.path().join(&name);
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        let attachment = self.files.import(&path).map_err(|(_, e)| e)?;
        self.save_attachment(&attachment).map_err(|(_, e)| e)?;
        tracing::info!(size = attachment.size, "adjunto recibido por la pasarela");
        Ok(attachment.id)
    }

    async fn answer_from_chat(
        self: &Arc<Self>,
        gw: &dyn Gateway,
        chat: &GatewayChat,
        message_ref: &str,
        card_ref: &str,
        text: &str,
    ) {
        let response = match self.answer_external_card(
            gw.kind(),
            chat,
            card_ref,
            CardInput::Text(text),
        ) {
            Ok(after) => {
                self.run_after(after);
                return;
            }
            Err(CardRejection::Secret) => {
                // Lo escrito puede ser el secreto: ni se guarda ni se reenvía.
                let _ = gw.delete(&chat.chat_id, message_ref).await;
                "🔒 Los secretos no se dan desde aquí: abre la app de omaBOT. Lo escrito no se ha guardado ni enviado."
            }
            Err(e) => e.message(),
        };
        self.say(gw, &chat.chat_id, response, false).await;
    }

    async fn gateway_button(
        self: &Arc<Self>,
        gw: &dyn Gateway,
        chat: &GatewayChat,
        callback_id: &str,
        data: &str,
        message_ref: Option<&str>,
    ) {
        let kind = gw.kind();
        let ack = match (data.split_once(':'), message_ref) {
            (Some(("q", _)), Some(card)) => {
                // Si la tarjeta acaba de salir, deja que la bandeja anote su referencia.
                let guard = self.delivery_lock(kind);
                let result = {
                    let _guard = guard.lock().await;
                    self.answer_external_card(kind, chat, card, CardInput::Button(data))
                };
                match result {
                    Ok(after) => {
                        self.run_after(after);
                        "Respuesta registrada.".to_owned()
                    }
                    Err(e) => e.message().to_owned(),
                }
            }
            (Some(("s", token)), Some(panel)) => {
                self.stop_from_gateway(kind, chat, panel, token).into()
            }
            (Some(("b", token)), Some(_)) => self
                .select_gateway_bot(kind, chat, token)
                .unwrap_or_else(|| "El menú ya no está disponible. Escribe /bot.".into()),
            _ => "El botón no es válido.".into(),
        };
        if let Err(e) = gw.answer_button(callback_id, &ack).await {
            tracing::debug!(
                pasarela = kind.as_str(),
                error = ?e.kind,
                "no se pudo contestar al botón"
            );
        }
    }

    fn select_gateway_bot(
        &self,
        kind: GatewayKind,
        pair: &GatewayChat,
        token: &str,
    ) -> Option<String> {
        let key = (kind, pair.chat_id.clone());
        let mut menus = lock(&self.gateways.bot_menus);
        let menu = menus.get(&key).filter(|m| same_pair(&m.pair, pair))?;
        let (_, id) = menu.choices.iter().find(|(t, _)| same_code(t, token))?;
        let name = self
            .db(|s| {
                let Some(bot) = s.get_bot(*id)?.filter(|b| b.channel_id.is_some()) else {
                    return Ok(None);
                };
                if !s
                    .gateway_chat(kind, &pair.chat_id)?
                    .is_some_and(|p| same_pair(&p, pair))
                {
                    return Ok(None);
                }
                s.set_gateway_chat_bot(kind, &pair.chat_id, (!bot.is_front).then_some(bot.id))?;
                Ok(Some(bot.name))
            })
            .ok()
            .flatten()?;
        menus.remove(&key);
        drop(menus);
        self.emit_gateway(kind);
        Some(format!("Ahora hablas con {name}"))
    }

    async fn gateway_command(
        self: &Arc<Self>,
        gw: &dyn Gateway,
        chat: &GatewayChat,
        cmd: ChatCommand,
    ) {
        let kind = gw.kind();
        let id = chat.chat_id.as_str();
        match cmd {
            ChatCommand::PermissionMode { disable } => {
                let text = if !disable {
                    "Desde aquí solo puedes volver a preguntar: /permisos preguntar."
                } else if let Some(bot) = self.chat_bot(chat) {
                    if self.disable_remote_automatic(bot.id).is_ok() {
                        "Permisos automáticos desactivados para este bot."
                    } else {
                        "No se pudo desactivar el modo automático."
                    }
                } else {
                    "No hay un bot activo en este chat."
                };
                self.say(gw, id, text, false).await;
            }
            ChatCommand::Start(Some(_)) => {
                self.say(gw, id, "Este chat ya está emparejado con omaBOT.", false)
                    .await
            }
            ChatCommand::Start(None) | ChatCommand::Help => {
                let notices = if kind == GatewayKind::Telegram {
                    "\n\n/avisos agrupados|todos|importantes — elegir cómo recibir novedades del equipo"
                } else {
                    ""
                };
                let text = format!(
                    "{HELP}{notices}\n\nAhora hablas con {}.",
                    self.chat_bot_name(chat)
                );
                self.say(gw, id, &text, false).await
            }
            ChatCommand::Bot(None) => {
                let bots = self.db(|s| s.list_bots()).unwrap_or_default();
                let current = self.chat_bot(chat).map(|b| b.id);
                let mut choices = Vec::new();
                let buttons: Vec<Vec<Button>> = bots
                    .iter()
                    .filter(|b| b.channel_id.is_some())
                    .filter_map(|b| {
                        let token = nonce().ok()?;
                        let data = format!("b:{token}");
                        choices.push((token, b.id));
                        Some(Button {
                            label: if Some(b.id) == current {
                                format!("● {}", b.name)
                            } else {
                                b.name.clone()
                            },
                            data,
                        })
                    })
                    .collect::<Vec<_>>()
                    .chunks(2)
                    .map(<[Button]>::to_vec)
                    .collect();
                lock(&self.gateways.bot_menus).insert(
                    (kind, id.to_owned()),
                    BotMenu {
                        pair: chat.clone(),
                        choices,
                    },
                );
                let text = format!(
                    "Hablas con {}. Elige otro bot (o escribe /bot NOMBRE):",
                    self.chat_bot_name(chat)
                );
                let out = Outbound {
                    buttons,
                    ..Outbound::plain(text)
                };
                self.enqueue_outbound(
                    kind,
                    id,
                    &format!("lista:{}", uuid::Uuid::now_v7()),
                    vec![Payload::text(out)],
                );
            }
            ChatCommand::Bot(Some(name)) => match self.find_bot(name.trim_start_matches('@')) {
                Ok(bot) if bot.channel_id.is_some() => {
                    let pick = (!bot.is_front).then_some(bot.id);
                    let _ = self.db(|s| s.set_gateway_chat_bot(kind, id, pick));
                    self.emit_gateway(kind);
                    self.say(gw, id, &format!("Ahora hablas con {}.", bot.name), false)
                        .await
                }
                Ok(bot) => {
                    self.say(
                        gw,
                        id,
                        &format!("{} no tiene canal propio.", bot.name),
                        false,
                    )
                    .await
                }
                Err((_, e)) => self.say(gw, id, &e, false).await,
            },
            ChatCommand::Stop { all } => {
                let bot = self.chat_bot(chat);
                let req = Request::Stop {
                    bot_id: if all {
                        None
                    } else {
                        bot.as_ref().map(|b| b.id)
                    },
                    all: all || bot.is_none(),
                };
                let text = match self.gw_request(req).await {
                    Ok(Reply::Stopped { stop }) if stop.is_empty() && !stop.paused => match &bot {
                        Some(b) if !all => format!("{} no estaba haciendo nada.", b.name),
                        _ => "No había nada en marcha.".to_owned(),
                    },
                    Ok(Reply::Stopped { stop }) => stop.describe(),
                    Ok(_) => "Parado.".to_owned(),
                    Err(e) => format!("No se ha podido parar: {e}"),
                };
                self.say(gw, id, &text, false).await
            }
            ChatCommand::Resume => {
                let text = match self.gw_request(Request::ResumeScheduler).await {
                    Ok(Reply::SchedulerResumed { was_paused: true }) => {
                        "Rutinas y rondas reanudadas.".to_owned()
                    }
                    Ok(_) => "Las rutinas y las rondas no estaban en pausa.".to_owned(),
                    Err(e) => format!("No se ha podido reanudar: {e}"),
                };
                self.say(gw, id, &text, false).await
            }
            ChatCommand::Status => {
                let bot = self.chat_bot(chat);
                let state = bot
                    .as_ref()
                    .and_then(|b| lock(&self.states).get(&b.id).copied())
                    .unwrap_or(BotState::Idle);
                let pending = self.pending_for_chat().len();
                let text = format!(
                    "Hablas con {} ({}).\nTe esperan {pending} preguntas o aprobaciones{}.\nParte \
                     diario: {}.",
                    self.chat_bot_name(chat),
                    state_label(state),
                    if pending > 0 { " (/pendientes)" } else { "" },
                    if chat.brief { "sí" } else { "no (/parte si)" },
                );
                self.say(gw, id, &text, false).await
            }
            ChatCommand::Pending => {
                let list = self.pending_for_chat();
                if list.is_empty() {
                    self.say(gw, id, "Nada pendiente.", false).await;
                }
                for q in list {
                    self.send_card(
                        gw,
                        id,
                        &q,
                        &format!("tarjeta-manual:{}", uuid::Uuid::now_v7()),
                    );
                }
            }
            ChatCommand::Brief(None) => {
                let text = if chat.brief {
                    "Recibes el parte diario. /parte no para dejar de recibirlo."
                } else {
                    "No recibes el parte diario. /parte si para recibirlo."
                };
                self.say(gw, id, text, false).await
            }
            ChatCommand::Brief(Some(on)) => {
                let _ = self.db(|s| s.set_gateway_chat_brief(kind, id, on));
                self.emit_gateway(kind);
                let text = if on {
                    "Hecho: te mandaré el parte diario cuando salga."
                } else {
                    "Hecho: ya no te mandaré el parte diario."
                };
                self.say(gw, id, text, false).await
            }
        }
    }

    /// Preguntas pendientes que van a la persona.
    fn pending_for_chat(&self) -> Vec<Question> {
        self.db(|s| s.list_questions(true))
            .unwrap_or_default()
            .into_iter()
            .filter(|q| q.state == QuestionState::Pending && q.audience == QuestionAudience::Human)
            .collect()
    }

    // ───────────────────────────── Lo que sale ─────────────────────────────

    /// Atiende un evento del bus para una pasarela.
    pub(crate) async fn gateway_event(&self, gw: &dyn Gateway, event: &Event) {
        let kind = gw.kind();
        match event {
            Event::MessageDelta {
                message_id,
                bot_id,
                delta,
                ..
            } => {
                let chat = lock(&self.gateways.turns)
                    .get(message_id)
                    .filter(|t| t.kind == kind && self.turn_chat_authorized(t))
                    .map(|t| route(&t.chat, t.thread.as_deref()));
                let Some(chat) = chat else { return };
                let first = {
                    let mut drafts = lock(&self.gateways.drafts);
                    let d = drafts.entry(*message_id).or_insert_with(|| Draft {
                        kind,
                        chat,
                        bot: self.bot_name(*bot_id),
                        bot_id: *bot_id,
                        message_ref: None,
                        text: String::new(),
                        dirty: false,
                        last: Instant::now(),
                    });
                    d.text.push_str(delta);
                    d.dirty = true;
                    d.message_ref.is_none() && d.text.chars().count() >= 1
                };
                if first {
                    self.flush_drafts(gw, false).await;
                }
            }
            Event::MessageDone {
                message_id,
                channel_id,
                bot_id,
                text,
                attachments,
                ..
            } => {
                self.deliver_bot_message(gw, *message_id, *channel_id, *bot_id, text, attachments)
                    .await
            }
            Event::MessageCreated { message } => {
                if let Author::Bot { bot_id } = message.author {
                    // #general admite tanto publicaciones de grupo como directos al principal.
                    // El destino solo rotula el mensaje. La entrega se filtra por canal.
                    let direct = message
                        .recipient_bot_id
                        .filter(|id| *id != bot_id)
                        .map(|id| format!("→ {} · mensaje\n\n{}", self.bot_name(id), message.text));
                    self.deliver_bot_message(
                        gw,
                        message.id,
                        message.channel_id,
                        bot_id,
                        direct.as_deref().unwrap_or(&message.text),
                        &message.attachments,
                    )
                    .await
                }
            }
            Event::TurnCancelled {
                message_id, text, ..
            } => {
                let turn = lock(&self.gateways.turns).get(message_id).cloned();
                let draft = self.take_gateway_draft(kind, *message_id);
                if turn.is_some_and(|t| t.kind == kind && self.turn_chat_authorized(&t))
                    && let Some(d) = draft
                    && let Some(r) = d.message_ref
                {
                    let mut body = format!("⏹ {} ha parado.", d.bot);
                    if !text.trim().is_empty() {
                        body.push_str(&format!(
                            "\n\n{}",
                            tail(text, gw.max_text().saturating_sub(180).min(DRAFT_TAIL))
                        ));
                    }
                    let _ = TextOrigin::TurnCancelled
                        .edit(gw, &d.chat, &r, Outbound::plain(body))
                        .await;
                }
            }
            Event::Error {
                message_id: Some(id),
                message,
                bot_id,
                ..
            } => {
                let turn = lock(&self.gateways.turns).get(id).cloned();
                let draft = self.take_gateway_draft(kind, *id);
                let Some(turn) = turn.filter(|t| t.kind == kind && self.turn_chat_authorized(t))
                else {
                    return;
                };
                let who = bot_id.map(|b| self.bot_name(b)).unwrap_or_default();
                let text = format!("⚠️ {who} no ha podido responder: {}", clip(message, 500));
                match draft.and_then(|d| d.message_ref) {
                    Some(r) => {
                        let _ = TextOrigin::TurnError
                            .edit(
                                gw,
                                &route(&turn.chat, turn.thread.as_deref()),
                                &r,
                                Outbound::plain(text),
                            )
                            .await;
                    }
                    None => self.enqueue_routed(
                        kind,
                        &turn.chat,
                        turn.thread.as_deref(),
                        &format!("error:{id}"),
                        vec![Payload::text(Outbound::plain(text))],
                    ),
                }
            }
            Event::TaskUpdated { task } if kind != GatewayKind::Telegram => {
                let chats = self.db(|s| s.gateway_chats(kind)).unwrap_or_default();
                for chat in chats {
                    let Ok(links) = self.thread_links(kind, &chat) else {
                        continue;
                    };
                    for (thread, id) in links.tasks.into_iter().filter(|(_, id)| *id == task.id) {
                        let text = format!("Tarea {id} · {}", task.state.label());
                        self.enqueue_routed(
                            kind,
                            &chat.chat_id,
                            Some(&thread),
                            &format!("tarea:{id}:{}", task.updated_at_ms),
                            vec![Payload::text(Outbound::plain(text).silent(true))],
                        );
                    }
                }
            }
            Event::DispatchUpdated { dispatch }
                if dispatch.state == omabot_proto::DispatchState::Running =>
            {
                let Some(sender_id) = dispatch.dispatched_by else {
                    return;
                };
                let Some(sender) = self.db(|s| s.get_bot(sender_id)).ok().flatten() else {
                    return;
                };
                let Some(recipient) = self.db(|s| s.get_bot(dispatch.bot_id)).ok().flatten() else {
                    return;
                };
                let task = self.db(|s| s.get_task(dispatch.task_id)).ok().flatten();
                let label = if dispatch.kind == omabot_proto::DispatchKind::Review {
                    "la revisión"
                } else {
                    "la tarea"
                };
                let task_name = task
                    .map(|task| task.title)
                    .unwrap_or_else(|| dispatch.task_id.to_string());
                let text = self.redact(&format!(
                    "{} encarga {} «{}» a {} (intento {}).",
                    sender.name, label, task_name, recipient.name, dispatch.attempt
                ));
                self.notify_gateway_bot(gw, &sender, &format!("encargo:{}", dispatch.id), text);
            }
            Event::QuestionAsked { question } => {
                if question.state == QuestionState::Pending
                    && question.audience == QuestionAudience::Human
                {
                    let chats = self.db(|s| s.gateway_chats(kind)).unwrap_or_default();
                    for c in chats.into_iter().filter(|c| {
                        kind == GatewayKind::Telegram || c.kind == GatewayChatKind::Direct
                    }) {
                        self.send_card(
                            gw,
                            &c.chat_id,
                            question,
                            &format!("pregunta:{}", question.id),
                        );
                    }
                } else if question.state == QuestionState::Pending
                    && question.audience == QuestionAudience::Coordinator
                    && let Some(sender) = self.db(|s| s.get_bot(question.bot_id)).ok().flatten()
                    && let Some(recipient) = self.coordinator_for(&sender)
                {
                    let text = self.redact(&format!(
                        "{} pregunta a {}:\n\n{}",
                        sender.name, recipient.name, question.question
                    ));
                    self.notify_gateway_bot(
                        gw,
                        &recipient,
                        &format!("pregunta-coordinador:{}", question.id),
                        text,
                    );
                }
            }
            Event::QuestionAnswered { question } | Event::QuestionExpired { question } => {
                self.settle_cards(gw, question).await
            }
            Event::BriefChanged { brief } => {
                let chats = self.db(|s| s.gateway_chats(kind)).unwrap_or_default();
                let text = self
                    .db(|s| s.get_message(brief.message_id))
                    .ok()
                    .flatten()
                    .map(|m| m.text)
                    .unwrap_or_default();
                if !text.trim().is_empty() {
                    for c in chats.into_iter().filter(|c| c.brief) {
                        self.enqueue_outbound(
                            kind,
                            &c.chat_id,
                            &format!("parte:{}", brief.day),
                            Payload::markdown(gw, &self.redact(&text), false, Vec::new(), None),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn turn_chat_authorized(&self, turn: &TurnOut) -> bool {
        let cfg = self.gw_config(turn.kind);
        cfg.enabled
            && self
                .db(|s| s.gateway_chat(turn.kind, &turn.chat))
                .ok()
                .flatten()
                .is_some_and(|chat| {
                    chat.paired_at_ms == turn.paired_at_ms
                        && (!cfg.dm_only || chat.kind == GatewayChatKind::Direct)
                })
    }

    fn notify_gateway_bot(
        &self,
        gw: &dyn Gateway,
        bot: &omabot_proto::Bot,
        key: &str,
        text: String,
    ) {
        let Some(channel_id) = bot.channel_id else {
            return;
        };
        let kind = gw.kind();
        for chat in self
            .db(|s| s.gateway_chats(kind))
            .unwrap_or_default()
            .into_iter()
            .filter(|chat| {
                (kind == GatewayKind::Telegram || chat.kind == GatewayChatKind::Direct)
                    && self.chat_channel(chat) == Some(channel_id)
            })
        {
            self.enqueue_outbound(
                kind,
                &chat.chat_id,
                key,
                vec![Payload::text(Outbound::markdown(text.clone()).silent(true))],
            );
        }
    }

    fn take_gateway_draft(&self, kind: GatewayKind, id: MessageId) -> Option<Draft> {
        let mut drafts = lock(&self.gateways.drafts);
        if drafts.get(&id).is_some_and(|d| d.kind == kind) {
            drafts.remove(&id)
        } else {
            None
        }
    }

    /// Anota intentos de envío sin incluir destinatarios ni cuerpos.
    async fn receipt_gateway<T>(
        &self,
        gw: &dyn Gateway,
        reference: Option<uuid::Uuid>,
        action: impl Future<Output = crate::gateway::GatewayResult<T>>,
    ) -> crate::gateway::GatewayResult<T> {
        use super::receipts::ReceiptDraft;
        let receipt = ReceiptDraft::new("envio_pasarela", "iniciada")
            .operation(gw.kind().as_str())
            .reference(Some(reference.unwrap_or_else(uuid::Uuid::now_v7)));
        self.persist_receipt(receipt.clone()).await;
        let result = action.await;
        let status = match &result {
            Ok(_) => "enviada",
            Err(e) if e.kind == crate::gateway::GatewayErrorKind::Uncertain => "incierta",
            Err(_) => "fallida",
        };
        self.persist_receipt(receipt.with_outcome(status)).await;
        result
    }

    /// Manda o edita los borradores pendientes (como mucho uno cada [`DRAFT_EDIT_EVERY`]).
    async fn flush_drafts(&self, gw: &dyn Gateway, force: bool) {
        let kind = gw.kind();
        if self
            .circuit(kind)
            .map_or(true, |c| c.blocks_drafts(now_ms()))
        {
            return;
        }
        let now = Instant::now();
        let due: Vec<_> = {
            let mut drafts = lock(&self.gateways.drafts);
            drafts
                .iter_mut()
                .filter(|(_, d)| {
                    d.kind == kind
                        && d.dirty
                        && (force
                            || d.message_ref.is_none()
                            || now.duration_since(d.last) >= DRAFT_EDIT_EVERY)
                })
                .map(|(id, d)| {
                    d.dirty = false;
                    d.last = now;
                    let body = if kind == GatewayKind::Telegram {
                        tail(&self.redact(&d.text), gw.max_text().saturating_sub(180) / 4)
                    } else {
                        format!(
                            "✍️ {}…\n\n{}",
                            self.redact(&d.bot),
                            tail(
                                &self.redact(&d.text),
                                gw.max_text().saturating_sub(180).min(DRAFT_TAIL)
                            )
                        )
                    };
                    (*id, d.chat.clone(), d.message_ref.clone(), d.bot_id, body)
                })
                .collect()
        };
        for (id, chat, existing, bot, body) in due {
            let turn = lock(&self.gateways.turns).get(&id).cloned();
            if !turn.is_some_and(|t| self.turn_chat_authorized(&t)) {
                self.take_gateway_draft(kind, id);
                continue;
            }
            let out = if kind == GatewayKind::Telegram {
                telegram_layout::with_heading(
                    format!("{} · Escribiendo…", self.telegram_heading(bot)),
                    Outbound::plain(body),
                    true,
                )
                .silent(true)
            } else {
                Outbound::plain(body).silent(true)
            };
            match existing {
                Some(r) => {
                    if let Err(e) = TextOrigin::Draft.edit(gw, &chat, &r, out).await {
                        tracing::debug!(
                            pasarela = kind.as_str(),
                            error = ?e.kind,
                            "no se pudo editar el borrador"
                        );
                    }
                }
                None => match self
                    .receipt_gateway(gw, Some(id), TextOrigin::Draft.send(gw, &chat, out))
                    .await
                {
                    Ok(r) => {
                        if let Some(d) = lock(&self.gateways.drafts).get_mut(&id) {
                            d.message_ref = Some(r);
                        } else {
                            // La respuesta acabó mientras se mandaba: fuera el borrador.
                            let _ = gw.delete(&chat, &r).await;
                        }
                    }
                    Err(e) => {
                        tracing::debug!(
                            pasarela = kind.as_str(),
                            error = ?e.kind,
                            "no se pudo mandar el borrador"
                        )
                    }
                },
            }
        }
    }

    /// Lo que escribe un bot: al chat que lo pidió (suena) y a los chats que siguen ese canal
    /// (en silencio). El borrador, si lo había, se borra: el mensaje final es nuevo, para que
    /// el teléfono avise.
    async fn deliver_bot_message(
        &self,
        gw: &dyn Gateway,
        message_id: MessageId,
        channel_id: omabot_proto::ChannelId,
        bot_id: BotId,
        text: &str,
        attachments: &[omabot_proto::Attachment],
    ) {
        let kind = gw.kind();
        let turn = lock(&self.gateways.turns).get(&message_id).cloned();
        if turn
            .as_ref()
            .is_some_and(|t| t.kind != kind || !self.turn_chat_authorized(t))
        {
            return;
        }
        let draft = self.take_gateway_draft(kind, message_id);
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        let chats = self.db(|s| s.gateway_chats(kind)).unwrap_or_default();
        let mut targets: Vec<(&GatewayChat, bool)> = Vec::new();
        if let Some(t) = &turn
            && let Some(c) = chats.iter().find(|c| c.chat_id == t.chat)
        {
            targets.push((c, false));
        }
        if turn.is_none() {
            for c in &chats {
                if (kind == GatewayKind::Telegram || c.kind == GatewayChatKind::Direct)
                    && self.chat_channel(c) == Some(channel_id)
                {
                    targets.push((c, true));
                }
            }
        }
        let name = self.bot_name(bot_id);
        let telegram_heading = (kind == GatewayKind::Telegram && !targets.is_empty())
            .then(|| self.telegram_heading(bot_id));
        let notice = if telegram_heading.is_some() && turn.is_none() {
            self.telegram_notice(message_id, bot_id)
        } else {
            None
        };
        for (chat, silent) in targets {
            let routine = notice == Some(TelegramNotice::Routine);
            if routine && self.notice_mode(&chat.chat_id).ok() == Some(NoticeMode::Important) {
                continue;
            }
            let silent = silent && notice != Some(TelegramNotice::Merge);
            let mut batch = Vec::new();
            if !text.trim().is_empty()
                && let Some(heading) = &telegram_heading
            {
                let grouped = routine
                    && attachments.is_empty()
                    && self.notice_mode(&chat.chat_id).ok() == Some(NoticeMode::Grouped);
                let out = telegram_layout::with_heading(
                    heading.clone(),
                    Outbound::markdown(self.redact(text)),
                    true,
                )
                .silent(silent);
                let layout = if grouped {
                    delivery::digest_out(out.text.clone())
                } else {
                    out.clone()
                };
                let chunks = crate::gateway::telegram::layout_chunks(layout, gw.max_text());
                if routine
                    && attachments.is_empty()
                    && chunks.len() == 1
                    && (!grouped || crate::gateway::telegram::layout_fits(&out, gw.max_text()))
                {
                    // El modo puede cambiar mientras espera en la cola.
                    batch.push(Payload::Notice(out));
                } else if routine {
                    batch.extend(chunks.into_iter().map(|out| Payload::DigestSend {
                        out,
                        opens_group: false,
                    }));
                } else {
                    batch.extend(chunks.into_iter().map(Payload::text));
                }
            } else if !text.trim().is_empty() {
                let body = format!("🤖 **{name}**\n\n{text}");
                batch.extend(Payload::markdown(
                    gw,
                    &self.redact(&body),
                    silent,
                    Vec::new(),
                    None,
                ));
            }
            let known = crate::redact::KnownSecrets::known_secrets(self);
            for a in attachments {
                let out = if crate::redact::holds_secret(a.name.as_bytes(), &known) {
                    Outbound::plain(
                        "No se ha enviado un adjunto porque contiene un posible secreto.",
                    )
                    .silent(true)
                } else if a.size > gw.max_upload() {
                    Outbound::plain(format!(
                        "«{}» ocupa {} MB y {} solo admite ficheros de hasta {} MB: lo tienes en \
                         la app de omaBOT.",
                        a.name,
                        a.size.div_ceil(1024 * 1024),
                        kind.label(),
                        gw.max_upload() / (1024 * 1024)
                    ))
                    .silent(true)
                } else {
                    batch.push(if routine {
                        Payload::RoutineFile {
                            attachment: a.clone(),
                        }
                    } else {
                        Payload::File {
                            attachment: a.clone(),
                            silent,
                        }
                    });
                    continue;
                };
                batch.push(if routine {
                    Payload::DigestSend {
                        out,
                        opens_group: false,
                    }
                } else {
                    Payload::text(out)
                });
            }
            self.enqueue_routed(
                kind,
                &chat.chat_id,
                turn.as_ref().and_then(|t| t.thread.as_deref()),
                &format!("mensaje:{message_id}"),
                batch,
            );
        }
        if let Some(d) = &draft
            && let Some(r) = &d.message_ref
        {
            let _ = gw.delete(&d.chat, r).await;
        }
    }

    fn telegram_notice(&self, id: MessageId, bot: BotId) -> Option<TelegramNotice> {
        self.db(|s| {
            let Some(message) = s.get_message(id)? else {
                return Ok(None);
            };
            // La respuesta a varios avisos juntos (#1649) no es la de ninguno en concreto.
            if message.replies_to.is_some_and(|ids| ids.len() > 1) {
                return Ok(None);
            }
            let Some(prompt_id) = message.in_reply_to else {
                return Ok(None);
            };
            if !s.is_team_notice(prompt_id)? || s.front_bot()?.is_none_or(|front| front.id != bot) {
                return Ok(None);
            }
            Ok(s.get_message(prompt_id)?
                .and_then(|prompt| classify_telegram_notice(&prompt.text)))
        })
        .ok()
        .flatten()
    }

    fn approval_card_sections(
        &self,
        q: &Question,
        e: &omabot_proto::ApprovalExplain,
    ) -> (String, String) {
        let bot = self.bot_name(q.bot_id);
        let mut text = format!("🔐 {bot} pide permiso\n\n{}", e.lead().0);
        if let Some(caption) = e.lead().1 {
            text.push_str(&format!("\n{caption}"));
        }
        let effect = e.effect.map_or("No se sabe", |effect| effect.label());
        text.push_str(&format!("\n{effect} · {}", e.risk_label()));
        if let Some(task) = &e.task_title {
            text.push_str(&format!("\nPara qué · {task}"));
        }
        if let Some(description) = &e.description
            && description != e.lead().0
        {
            text.push_str(&format!("\nSegún el bot · {description}"));
        }
        for warning in &e.warnings {
            text.push_str(&format!("\n⚠ {warning}"));
        }
        let mut details = format!(
            "Ver la orden exacta\n{}",
            e.detail.as_deref().unwrap_or(&e.request)
        );
        if e.parts.len() > 1 || e.parts.first().is_some_and(|p| *p != e.request) {
            details.push_str(&format!(
                "\nLo que se ejecuta de verdad\n{}",
                e.parts.join("\n")
            ));
        }
        if !e.touches.is_empty() {
            details.push_str(&format!("\nToca · {}", e.touches.join(", ")));
        }
        if !e.why.is_empty() {
            details.push_str(&format!("\nPor qué pregunta · {}", e.why));
        }
        (text, details)
    }

    /// Texto para las preguntas normales y para el cierre de la tarjeta.
    fn card_text(&self, q: &Question) -> String {
        if app_only(q) {
            return OPEN_APP.into();
        }
        if let Some(e) = &q.explain {
            let (summary, details) = self.approval_card_sections(q, e);
            return format!("{summary}\n\n{details}");
        }
        let bot = self.bot_name(q.bot_id);
        format!("❓ **{bot}** pregunta:\n\n{}", q.question)
    }

    fn send_card(&self, gw: &dyn Gateway, chat: &str, q: &Question, key: &str) {
        let mut text = if gw.kind() == GatewayKind::Telegram && !app_only(q) {
            q.question.clone()
        } else {
            self.card_text(q)
        };
        let mut buttons = Vec::new();
        if !app_only(q) {
            let opts = self.card_buttons(gw.kind(), chat, q).unwrap_or_default();
            let short = opts.iter().all(|b| b.label.chars().count() <= 14);
            buttons = opts
                .chunks(if short { 3 } else { 1 })
                .map(<[Button]>::to_vec)
                .collect();
            text.push_str(if approval(q) {
                if buttons.is_empty() {
                    OPEN_APP
                } else {
                    "\n\n_Decide con los botones o desde la app._"
                }
            } else if buttons.is_empty() {
                "\n\n_Responde a este mensaje para contestar._"
            } else {
                "\n\n_O responde a este mensaje con otra cosa._"
            });
        }
        if !app_only(q)
            && let Some(e) = &q.explain
        {
            if gw.kind() == GatewayKind::Telegram {
                let mut out = self.telegram_permission(q, e, gw.max_text());
                // Nunca ofrezcas aprobar si el mensaje no contiene la orden completa.
                // Las tarjetas ya entregadas conservan sus firmas y autorización.
                if out.expandable.is_some() {
                    out.buttons = buttons;
                }
                self.enqueue_outbound(
                    gw.kind(),
                    chat,
                    key,
                    vec![Payload::Text {
                        out,
                        question: Some(q.id),
                        register_card: true,
                    }],
                );
                return;
            }
            let (text, details) = self.approval_card_sections(q, e);
            let card = self.redact(&format!(
                "{text}\n\nDecide con los botones o desde la app.\n\n{details}"
            ));
            let out = if card.chars().count() <= gw.max_text() {
                let mut out = Outbound::plain(card);
                out.buttons = buttons;
                out
            } else {
                Outbound::markdown(OPEN_APP)
            };
            self.enqueue_outbound(
                gw.kind(),
                chat,
                key,
                vec![Payload::Text {
                    out,
                    question: Some(q.id),
                    register_card: true,
                }],
            );
            return;
        }
        if gw.kind() == GatewayKind::Telegram && !app_only(q) {
            let heading = format!("{} · Pregunta ❓", self.telegram_heading(q.bot_id));
            let out = telegram_layout::with_heading(
                heading,
                Outbound::markdown(self.redact(&text)),
                true,
            );
            let mut chunks = crate::gateway::telegram::layout_chunks(out, gw.max_text());
            let last = chunks.len().saturating_sub(1);
            if let Some(out) = chunks.last_mut() {
                out.buttons = buttons;
            }
            self.enqueue_outbound(
                gw.kind(),
                chat,
                key,
                chunks
                    .into_iter()
                    .enumerate()
                    .map(|(i, out)| Payload::Text {
                        out,
                        question: Some(q.id),
                        register_card: i == last,
                    })
                    .collect(),
            );
            return;
        }
        // Una sola referencia para que incluso una respuesta tardía a un aviso protegido
        // siga interceptándose en vez de enviarse al motor.
        let protected_key = format!("pregunta:{}", q.id);
        let key = if app_only(q) { &protected_key } else { key };
        self.enqueue_outbound(
            gw.kind(),
            chat,
            key,
            Payload::markdown(gw, &self.redact(&text), false, buttons, Some(q.id)),
        );
    }

    /// Quita los botones de las tarjetas de una pregunta ya resuelta y dice cómo acabó.
    async fn settle_cards(&self, gw: &dyn Gateway, q: &Question) {
        let kind = gw.kind();
        // La confirmación de una tarjeta en vuelo queda anotada antes de quitar sus botones.
        let guard = self.delivery_lock(kind);
        let _guard = guard.lock().await;
        let cards = self
            .db(|s| s.gateway_cards_of(kind, q.id))
            .unwrap_or_default();
        if cards.is_empty() {
            return;
        }
        let answer = clip(q.answer.as_deref().unwrap_or_default(), 300);
        let end = match q.state {
            QuestionState::Expired => format!("⌛ Caducó: se resolvió como «{answer}»."),
            _ => format!("✅ Respondida: «{answer}»."),
        };
        let text = if app_only(q) {
            format!("{OPEN_APP}\n\nEsta tarjeta ya está cerrada.")
        } else {
            self.redact(&format!(
                "{}\n\n{end}",
                clip(&self.card_text(q), gw.max_text().saturating_sub(350))
            ))
        };
        let cfg = self.gw_config(kind);
        for (chat, r) in cards {
            if cfg.dm_only
                && !self
                    .db(|s| s.gateway_chat(kind, &chat))
                    .ok()
                    .flatten()
                    .is_some_and(|c| c.kind == GatewayChatKind::Direct)
            {
                continue;
            }
            let (origin, out) = if kind == GatewayKind::Telegram
                && !app_only(q)
                && let Some(explain) = &q.explain
            {
                (
                    TextOrigin::PermissionResult,
                    self.telegram_permission_result(q, explain),
                )
            } else if !app_only(q) && q.explain.is_some() {
                (TextOrigin::PermissionResult, Outbound::plain(text.clone()))
            } else {
                (TextOrigin::QuestionResult, Outbound::markdown(text.clone()))
            };
            if let Err(e) = origin.edit(gw, &chat, &r, out).await {
                tracing::debug!(
                    pasarela = kind.as_str(),
                    error = ?e.kind,
                    "no se pudo cerrar la tarjeta"
                );
            }
        }
        // Conserva la última referencia protegida: una respuesta tardía a ese aviso
        // no puede convertirse en un mensaje normal que llegue al modelo.
        if !app_only(q) {
            let _ = self.db(|s| s.delete_gateway_cards(kind, q.id));
        }
    }
}

fn route(chat: &str, thread: Option<&str>) -> String {
    thread.map_or_else(|| chat.to_owned(), |thread| format!("{chat}/{thread}"))
}

/// ¿Trae el texto un código de emparejamiento? `/start CÓDIGO` o solo el código.
fn pairing_candidate(text: &str) -> Option<String> {
    match parse_command(text) {
        Some(ChatCommand::Start(Some(arg))) => normalize_pairing_code(&arg),
        Some(_) => None,
        None => normalize_pairing_code(text),
    }
}

#[cfg(test)]
mod tests;
