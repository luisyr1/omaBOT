//! Bandeja de salida duradera. El adaptador solo hace E/S, las decisiones viven aquí.

use omabot_proto::{Attachment, AttentionItem, AttentionKind, Urgency};
use omabot_store::GatewayDeliveryOutcome;
use tokio::sync::Mutex as AsyncMutex;

use super::*;
use crate::gateway::{GatewayError, split_text};

const MAX_ATTEMPTS: u32 = 5;
const TRIP_AFTER: u32 = 3;
const COOLDOWN_MS: i64 = 60_000;
const INCIDENT_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum NoticeMode {
    #[default]
    Grouped,
    All,
    Important,
}

impl NoticeMode {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "agrupados" => Some(Self::Grouped),
            "todos" => Some(Self::All),
            "importantes" => Some(Self::Important),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Digest {
    message_ref: String,
    text: String,
}

pub(super) fn digest_out(text: String) -> Outbound {
    telegram_layout::with_heading(
        "Novedades del equipo".into(),
        Outbound::markdown(text),
        false,
    )
    .silent(true)
}

fn digest_fits(gw: &dyn Gateway, text: &str) -> bool {
    crate::gateway::telegram::layout_fits(&digest_out(text.into()), gw.max_text())
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Circuit {
    failures: u32,
    pub(super) opened_at_ms: Option<i64>,
    resume_at_ms: i64,
    rate_until_ms: i64,
}

impl Circuit {
    pub(super) fn blocks_drafts(self, now: i64) -> bool {
        self.opened_at_ms.is_some() || now < self.rate_until_ms
    }
}

pub(super) fn circuit_key(kind: GatewayKind) -> String {
    format!("gateway.{}.circuit", kind.as_str())
}

/// Mantiene la autorización de la sala en la fila de la cola, no en el destino.
#[derive(Serialize, Deserialize)]
struct Routed {
    #[serde(flatten)]
    payload: Payload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Payload {
    Text {
        out: Outbound,
        question: Option<QuestionId>,
        register_card: bool,
    },
    File {
        attachment: Attachment,
        silent: bool,
    },
    RoutineFile {
        attachment: Attachment,
    },
    Notice(Outbound),
    DigestEdit {
        message_ref: String,
        text: String,
        standalone: String,
        #[serde(default)]
        uncertain: bool,
    },
    DigestSend {
        out: Outbound,
        opens_group: bool,
    },
    DigestBoundary {},
}

impl Payload {
    pub(super) fn text(out: Outbound) -> Self {
        Self::Text {
            out,
            question: None,
            register_card: false,
        }
    }

    pub(super) fn markdown(
        gw: &dyn Gateway,
        text: &str,
        silent: bool,
        buttons: Vec<Vec<Button>>,
        question: Option<QuestionId>,
    ) -> Vec<Self> {
        let chunks = split_text(text, gw.max_text());
        let last = chunks.len() - 1;
        chunks
            .into_iter()
            .enumerate()
            .map(|(i, part)| {
                let mut out = Outbound::markdown(part).silent(silent);
                if i == last {
                    out.buttons = buttons.clone();
                }
                Self::Text {
                    out,
                    question,
                    register_card: i == last && question.is_some(),
                }
            })
            .collect()
    }
}

impl Hub {
    fn notice_key(&self, chat: &str, suffix: &str) -> omabot_store::Result<Option<String>> {
        self.db(|s| s.gateway_chat(GatewayKind::Telegram, chat))
            .map(|pair| pair.map(|pair| notice_setting(&pair, suffix)))
    }

    pub(super) fn set_notice_mode(&self, chat: &GatewayChat, mode: NoticeMode) -> bool {
        self.db(|s| {
            if !s
                .gateway_chat(GatewayKind::Telegram, &chat.chat_id)?
                .is_some_and(|pair| same_pair(&pair, chat))
            {
                return Ok(false);
            }
            s.put_setting(
                &notice_setting(chat, "modo"),
                &serde_json::json!(mode).to_string(),
            )?;
            Ok(true)
        })
        .unwrap_or(false)
    }

    pub(super) fn notice_mode(&self, chat: &str) -> omabot_store::Result<NoticeMode> {
        let Some(key) = self.notice_key(chat, "modo")? else {
            return Ok(NoticeMode::default());
        };
        Ok(self
            .db(|s| s.get_setting(&key))?
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default())
    }

    fn redact_outbound(&self, out: &mut Outbound) {
        out.text = self.redact(&out.text);
        if let Some(details) = &mut out.expandable {
            *details = self.redact(details);
        }
        if let Some(layout) = &mut out.telegram {
            layout.heading = self.redact(&layout.heading);
            if let Some(command) = &mut layout.command {
                *command = self.redact(command);
            }
        }
        for b in out.buttons.iter_mut().flatten() {
            b.label = self.redact(&b.label);
        }
    }

    pub(super) fn circuit(&self, kind: GatewayKind) -> omabot_store::Result<Circuit> {
        self.db(|s| {
            s.get_setting(&circuit_key(kind))?
                .filter(|json| !json.is_empty())
                .map(|json| {
                    serde_json::from_str(&json)
                        .map_err(|e| omabot_store::StoreError::Corrupt(e.to_string()))
                })
                .transpose()
                .map(Option::unwrap_or_default)
        })
    }

    pub(super) fn delivery_lock(&self, kind: GatewayKind) -> Arc<AsyncMutex<()>> {
        lock(&self.gateways.delivery_locks)
            .entry(kind)
            .or_default()
            .clone()
    }

    fn delivery_wake(&self, kind: GatewayKind) -> Arc<tokio::sync::Notify> {
        lock(&self.gateways.delivery_wakes)
            .entry(kind)
            .or_default()
            .clone()
    }

    pub(super) fn enqueue_outbound(
        &self,
        kind: GatewayKind,
        chat: &str,
        key: &str,
        batch: Vec<Payload>,
    ) {
        self.enqueue_routed(kind, chat, None, key, batch);
    }

    pub(super) fn enqueue_routed(
        &self,
        kind: GatewayKind,
        chat: &str,
        thread: Option<&str>,
        key: &str,
        batch: Vec<Payload>,
    ) {
        let cfg = self.gw_config(kind);
        if !cfg.enabled
            || (cfg.dm_only
                && !self
                    .db(|s| s.gateway_chat(kind, chat))
                    .ok()
                    .flatten()
                    .is_some_and(|c| c.kind == GatewayChatKind::Direct))
        {
            return;
        }
        let batch = batch
            .into_iter()
            .enumerate()
            .map(|(i, mut payload)| {
                if let Payload::Text { out, .. }
                | Payload::Notice(out)
                | Payload::DigestSend { out, .. } = &mut payload
                {
                    self.redact_outbound(out);
                }
                serde_json::to_string(&Routed {
                    payload,
                    thread: thread.map(str::to_owned),
                })
                .map(|json| (format!("{key}:{i}"), json))
            })
            .collect::<Result<Vec<_>, _>>();
        let result = batch.map_err(|e| e.to_string()).and_then(|batch| {
            self.db(|s| s.enqueue_gateway_deliveries(kind, chat, &batch, now_ms()))
                .map_err(|e| e.to_string())
        });
        if let Err(e) = result {
            tracing::warn!(
                pasarela = kind.as_str(),
                "no se pudo guardar el envío pendiente: {e}"
            );
        } else {
            // Si el consumidor aún está leyendo, notify_one conserva un único aviso.
            self.delivery_wake(kind).notify_one();
        }
    }

    fn next_delivery(&self, kind: GatewayKind) -> omabot_store::Result<Option<i64>> {
        let cfg = self.try_gw_config(kind)?;
        if !cfg.enabled {
            return Ok(None);
        }
        let Some(next) = self.db(|s| s.next_gateway_delivery(kind, cfg.dm_only))? else {
            return Ok(None);
        };
        let circuit = self.circuit(kind)?;
        Ok(Some(
            next.max(circuit.resume_at_ms).max(circuit.rate_until_ms),
        ))
    }

    pub(super) async fn delivery_loop(self: Arc<Self>, gw: Arc<dyn Gateway>) {
        let wake = self.delivery_wake(gw.kind());
        loop {
            let next = match self.deliver_next(gw.as_ref(), now_ms()).await {
                Ok(true) => {
                    tokio::task::yield_now().await;
                    continue;
                }
                Ok(false) => self.next_delivery(gw.kind()),
                Err(error) => Err(error),
            };
            match next {
                Ok(None) => wake.notified().await,
                Ok(Some(at)) => {
                    // Revalidar el reloj de pared tras una suspensión, solo si hay trabajo.
                    let delay = at.saturating_sub(now_ms()).clamp(0, 60_000) as u64;
                    tokio::select! {
                        _ = wake.notified() => {}
                        _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        pasarela = gw.kind().as_str(),
                        "no se pudo procesar la salida: {e}"
                    );
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    /// Devuelve si se consumió una fila. `now` permite probar los plazos sin dormir.
    pub(super) async fn deliver_next(
        &self,
        gw: &dyn Gateway,
        now: i64,
    ) -> omabot_store::Result<bool> {
        let kind = gw.kind();
        let guard = self.delivery_lock(kind);
        let _guard = guard.lock().await;
        // Bajo el mismo cerrojo no puede quedar ningún envío vivo. Si los hay en SQLite,
        // hubo una interrupción o no se pudo anotar el resultado anterior.
        if self.db(|s| s.recover_gateway_deliveries(kind, now))? {
            self.touch_attention();
        }
        let cfg = self.try_gw_config(kind)?;
        let before = self.circuit(kind)?;
        if !cfg.enabled || now < before.resume_at_ms.max(before.rate_until_ms) {
            return Ok(false);
        }
        let Some(row) = self.db(|s| s.claim_gateway_delivery(kind, now, cfg.dm_only))? else {
            return Ok(false);
        };
        use GatewayDeliveryOutcome as Outcome;
        let payload = serde_json::from_str::<Routed>(&row.payload);
        // El modo puede haber cambiado mientras un lote esperaba un 429.
        // Las ediciones de resultado incierto conservan su reconciliación
        // idempotente. Las altas inciertas nunca vuelven a la cola.
        if kind == GatewayKind::Telegram
            && matches!(
                &payload,
                Ok(Routed {
                    payload: Payload::DigestSend { .. }
                        | Payload::RoutineFile { .. }
                        | Payload::DigestEdit {
                            uncertain: false,
                            ..
                        },
                    ..
                })
            )
            && self.notice_mode(&row.chat)? == NoticeMode::Important
        {
            self.db(|s| {
                s.finish_gateway_delivery(row.id, row.attempts, now, Outcome::Cancelled, None)
            })?;
            return Ok(true);
        }
        let target = super::route(
            &row.chat,
            payload
                .as_ref()
                .ok()
                .and_then(|item| item.thread.as_deref()),
        );
        let mut question = None;
        let digest_key = if kind == GatewayKind::Telegram {
            self.notice_key(&row.chat, "grupo")?
        } else {
            None
        };
        let mut digest_state = digest_key.as_ref().map(|_| String::new());
        let mut editing = false;
        let mut edit_had_uncertain = false;
        let result = match payload {
            Ok(Routed {
                payload: Payload::DigestBoundary {},
                ..
            }) => Ok(String::new()),
            Ok(Routed {
                payload: Payload::Notice(mut out),
                ..
            }) => {
                self.redact_outbound(&mut out);
                // El reemplazo de una edición rechazada se guardaba con formato Plain.
                if out.format == crate::gateway::TextFormat::Plain {
                    out = digest_out(out.text);
                }
                let mode = self.notice_mode(&row.chat)?;
                if mode == NoticeMode::Important {
                    Ok(String::new())
                } else {
                    let grouped = mode == NoticeMode::Grouped && digest_fits(gw, &out.text);
                    let previous = match (&digest_key, grouped) {
                        (Some(key), true) => self
                            .db(|s| s.get_setting(key))?
                            .and_then(|value| serde_json::from_str::<Digest>(&value).ok()),
                        _ => None,
                    };
                    let next = previous.and_then(|previous| {
                        let text =
                            crate::gateway::telegram::join_markdown(&out.text, &previous.text);
                        digest_fits(gw, &text).then_some((previous.message_ref, text))
                    });
                    if let Some((message_ref, text)) = next {
                        let standalone = out.text;
                        let staged = Routed {
                            thread: None,
                            payload: Payload::DigestEdit {
                                message_ref: message_ref.clone(),
                                text: text.clone(),
                                standalone: standalone.clone(),
                                uncertain: false,
                            },
                        };
                        let json = serde_json::json!(staged).to_string();
                        if !self.db(|s| {
                            s.stage_telegram_delivery(
                                row.id,
                                row.attempts,
                                Some(&message_ref),
                                &json,
                            )
                        })? {
                            return Ok(true);
                        }
                        editing = true;
                        let result = self.edit_digest(gw, &target, &message_ref, &text).await;
                        match result {
                            Ok(()) => {
                                digest_state = Some(
                                    serde_json::json!(Digest {
                                        message_ref: message_ref.clone(),
                                        text
                                    })
                                    .to_string(),
                                );
                                Ok(message_ref)
                            }
                            Err(e) if e.kind == GatewayErrorKind::Rejected => {
                                self.replace_digest_edit(
                                    row.id,
                                    row.attempts,
                                    now,
                                    digest_key.as_deref(),
                                    standalone,
                                )?;
                                return Ok(true);
                            }
                            Err(e) if e.kind == GatewayErrorKind::Uncertain => {
                                self.mark_digest_uncertain(&row, message_ref, text, standalone)?;
                                Err(e)
                            }
                            Err(e) => Err(e),
                        }
                    } else {
                        if grouped {
                            out = digest_out(out.text);
                        }
                        let staged = Routed {
                            thread: None,
                            payload: Payload::DigestSend {
                                out: out.clone(),
                                opens_group: grouped,
                            },
                        };
                        let json = serde_json::json!(staged).to_string();
                        if !self
                            .db(|s| s.stage_telegram_delivery(row.id, row.attempts, None, &json))?
                        {
                            return Ok(true);
                        }
                        let origin = if grouped {
                            TextOrigin::TeamDigest
                        } else {
                            TextOrigin::queued(&out)
                        };
                        let result = self
                            .receipt_gateway(gw, None, origin.send(gw, &target, out.clone()))
                            .await;
                        if grouped && let Ok(message_ref) = &result {
                            digest_state = Some(
                                serde_json::json!(Digest {
                                    message_ref: message_ref.clone(),
                                    text: out.text
                                })
                                .to_string(),
                            );
                        }
                        result
                    }
                }
            }
            Ok(Routed {
                payload:
                    Payload::DigestSend {
                        mut out,
                        opens_group,
                    },
                ..
            }) => {
                self.redact_outbound(&mut out);
                if opens_group {
                    // Una fila preparada antes de la actualización aún llevaba Plain.
                    out = digest_out(out.text);
                }
                let origin = if opens_group {
                    TextOrigin::TeamDigest
                } else {
                    TextOrigin::queued(&out)
                };
                let result = self
                    .receipt_gateway(gw, None, origin.send(gw, &target, out.clone()))
                    .await;
                if opens_group && let Ok(message_ref) = &result {
                    digest_state = Some(
                        serde_json::json!(Digest {
                            message_ref: message_ref.clone(),
                            text: out.text
                        })
                        .to_string(),
                    );
                }
                result
            }
            Ok(Routed {
                payload:
                    Payload::DigestEdit {
                        message_ref,
                        text,
                        standalone,
                        uncertain,
                    },
                ..
            }) => {
                editing = true;
                edit_had_uncertain = uncertain;
                match self.edit_digest(gw, &target, &message_ref, &text).await {
                    Ok(()) => {
                        digest_state = Some(
                            serde_json::json!(Digest {
                                message_ref: message_ref.clone(),
                                text
                            })
                            .to_string(),
                        );
                        Ok(message_ref)
                    }
                    Err(e)
                        if e.kind == GatewayErrorKind::Rejected
                            && (!uncertain || e.detail.contains("message to edit not found")) =>
                    {
                        self.replace_digest_edit(
                            row.id,
                            row.attempts,
                            now,
                            digest_key.as_deref(),
                            standalone,
                        )?;
                        return Ok(true);
                    }
                    Err(e) if e.kind == GatewayErrorKind::Uncertain && !uncertain => {
                        self.mark_digest_uncertain(&row, message_ref, text, standalone)?;
                        Err(e)
                    }
                    Err(e) => Err(e),
                }
            }
            Ok(Routed {
                payload:
                    Payload::Text {
                        mut out,
                        question: q,
                        register_card,
                    },
                ..
            }) => {
                if let Some(id) = q {
                    let current = self.db(|s| s.get_question(id))?.filter(|q| {
                        q.state == QuestionState::Pending
                            && q.audience == QuestionAudience::Human
                            && q.expires_at_ms.is_none_or(|until| until > now)
                    });
                    if current
                        .as_ref()
                        .is_none_or(|q| app_only(q) && !register_card)
                    {
                        self.db(|s| {
                            s.finish_gateway_delivery(
                                row.id,
                                row.attempts,
                                now,
                                Outcome::Cancelled,
                                None,
                            )
                        })?;
                        return Ok(true);
                    }
                    if current.as_ref().is_some_and(app_only) {
                        // También para tarjetas encoladas por una versión anterior.
                        out = Outbound::markdown(OPEN_APP).silent(out.silent);
                    }
                }
                question = q.filter(|_| register_card);
                self.redact_outbound(&mut out);
                self.receipt_gateway(gw, None, TextOrigin::queued(&out).send(gw, &target, out))
                    .await
            }
            Ok(Routed {
                payload: Payload::File { attachment, silent },
                ..
            }) => {
                self.send_delivery_file(gw, &target, &attachment, silent)
                    .await
            }
            Ok(Routed {
                payload: Payload::RoutineFile { attachment },
                ..
            }) => {
                self.send_delivery_file(gw, &target, &attachment, true)
                    .await
            }
            Err(_) => Err(GatewayError::new(
                GatewayErrorKind::Rejected,
                "envío guardado ilegible",
            )),
        };
        let finished = now.max(now_ms());
        let mut circuit = before;
        let outcome = match &result {
            Ok(message_ref) => {
                circuit = Circuit::default();
                Outcome::Sent {
                    message_ref,
                    question,
                }
            }
            Err(e) => {
                // Los rechazos propios del chat (bloqueado, formato, etc.) no paran la plataforma.
                match e.kind {
                    GatewayErrorKind::RateLimited(secs) => {
                        circuit.rate_until_ms = finished.saturating_add(ms(secs));
                    }
                    GatewayErrorKind::Rejected => {
                        // No se ha comprobado que funcione el envío. No cierra un circuito abierto.
                    }
                    _ => {
                        circuit.failures = circuit.failures.saturating_add(1);
                        if circuit.failures >= TRIP_AFTER {
                            circuit.opened_at_ms.get_or_insert(finished);
                            circuit.resume_at_ms = finished.saturating_add(COOLDOWN_MS);
                        }
                    }
                }
                match e.kind {
                    GatewayErrorKind::Uncertain if !editing => Outcome::Uncertain,
                    GatewayErrorKind::Rejected if edit_had_uncertain => Outcome::Uncertain,
                    GatewayErrorKind::Rejected => Outcome::Failed,
                    GatewayErrorKind::Uncertain if row.attempts >= MAX_ATTEMPTS => {
                        Outcome::Uncertain
                    }
                    _ if edit_had_uncertain && row.attempts >= MAX_ATTEMPTS => Outcome::Uncertain,
                    _ if row.attempts >= MAX_ATTEMPTS => Outcome::Failed,
                    _ => {
                        let backoff = 1_000_i64 << row.attempts.saturating_sub(1).min(6);
                        Outcome::RetryAt(
                            finished.saturating_add(backoff).max(circuit.rate_until_ms),
                        )
                    }
                }
            }
        };
        let incident = matches!(outcome, Outcome::Failed | Outcome::Uncertain);
        let setting = (before != circuit)
            .then(|| (circuit_key(kind), serde_json::json!(circuit).to_string()));
        let group_setting = if matches!(outcome, Outcome::RetryAt(_)) {
            None
        } else {
            digest_key.as_deref().zip(digest_state.as_deref())
        };
        let applied = self.db(|s| {
            s.finish_gateway_delivery_with_group(
                row.id,
                row.attempts,
                finished,
                outcome,
                setting.as_ref().map(|(k, v)| (k.as_str(), v.as_str())),
                group_setting,
            )
        })?;
        if !applied {
            return Ok(true);
        }
        let changed = before.opened_at_ms != circuit.opened_at_ms
            || before.resume_at_ms != circuit.resume_at_ms;
        if changed {
            self.emit_gateway(kind);
        }
        if changed || incident {
            self.touch_attention();
        }
        Ok(true)
    }

    async fn edit_digest(
        &self,
        gw: &dyn Gateway,
        chat: &str,
        message_ref: &str,
        text: &str,
    ) -> GatewayResult<()> {
        self.receipt_gateway(
            gw,
            None,
            TextOrigin::TeamDigest.edit(gw, chat, message_ref, digest_out(text.into())),
        )
        .await
    }

    fn replace_digest_edit(
        &self,
        id: i64,
        attempt: u32,
        now: i64,
        key: Option<&str>,
        standalone: String,
    ) -> omabot_store::Result<()> {
        let staged = Routed {
            payload: Payload::Notice(digest_out(standalone)),
            thread: None,
        };
        let json = serde_json::json!(staged).to_string();
        self.db(|s| s.replace_telegram_edit(id, attempt, &json, now, key))
    }

    fn mark_digest_uncertain(
        &self,
        row: &omabot_store::GatewayDelivery,
        message_ref: String,
        text: String,
        standalone: String,
    ) -> omabot_store::Result<()> {
        let routed = Routed {
            thread: None,
            payload: Payload::DigestEdit {
                message_ref: message_ref.clone(),
                text,
                standalone,
                uncertain: true,
            },
        };
        let payload = serde_json::json!(routed).to_string();
        self.db(|s| s.stage_telegram_delivery(row.id, row.attempts, Some(&message_ref), &payload))?;
        Ok(())
    }

    async fn send_delivery_file(
        &self,
        gw: &dyn Gateway,
        chat: &str,
        a: &Attachment,
        silent: bool,
    ) -> GatewayResult<String> {
        let bytes = tokio::fs::read(self.files.path_of(a)).await.map_err(|_| {
            GatewayError::new(
                GatewayErrorKind::Rejected,
                "el adjunto ya no está disponible",
            )
        })?;
        let known = crate::redact::KnownSecrets::known_secrets(self);
        if crate::redact::holds_secret(a.name.as_bytes(), &known)
            || crate::redact::holds_secret(&bytes, &known)
        {
            let out =
                Outbound::plain("No se ha enviado un adjunto porque contiene un posible secreto.")
                    .silent(true);
            return self
                .receipt_gateway(
                    gw,
                    Some(a.id),
                    TextOrigin::AttachmentRejected.send(gw, chat, out),
                )
                .await;
        }
        self.receipt_gateway(
            gw,
            Some(a.id),
            gw.send_file(chat, &a.name, bytes, "", silent),
        )
        .await
    }

    pub(in crate::hub) fn gateway_attention_items(&self, now: i64) -> Vec<AttentionItem> {
        let mut items = Vec::new();
        for &kind in GatewayKind::ALL {
            if let Ok(circuit) = self.circuit(kind)
                && let Some(since) = circuit.opened_at_ms
                && self.gw_config(kind).enabled
                && !self.gateways.off
            {
                let mut item = AttentionItem::new(
                    format!("gateway_circuit:{}:{since}", kind.as_str()),
                    AttentionKind::GatewayDelivery,
                    format!("{} ha pausado los envíos", kind.label()),
                    since,
                );
                item.detail = Some("Hubo varios fallos seguidos. omaBOT conserva los pendientes y probará de nuevo tras la espera.".into());
                item.urgency = Urgency::High;
                items.push(item);
            }
            if let Ok((failed, uncertain, since)) =
                self.db(|s| s.gateway_delivery_incidents(kind, now - INCIDENT_WINDOW_MS))
                && failed + uncertain > 0
            {
                let mut item = AttentionItem::new(
                    format!("gateway_incidents:{}:{since}", kind.as_str()),
                    AttentionKind::GatewayDelivery,
                    format!("Envíos de {} sin confirmar", kind.label()),
                    since,
                );
                item.detail = Some(format!(
                    "Fallidos: {failed}. Inciertos: {uncertain}. Los inciertos no se repiten para no duplicarlos. Revisa el chat externo antes de volver a enviar."
                ));
                items.push(item);
            }
        }
        items
    }
}

fn ms(secs: u64) -> i64 {
    i64::try_from(secs.saturating_mul(1000)).unwrap_or(i64::MAX)
}

fn notice_setting(pair: &GatewayChat, suffix: &str) -> String {
    format!(
        "gateway.telegram.avisos.{}.{}.{suffix}",
        pair.paired_at_ms, pair.chat_id
    )
}
