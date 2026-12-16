//! Autorización de botones. El teclado no concede permisos: el daemon decide con la tarjeta
//! realmente entregada, el emparejamiento vigente y la pregunta actual.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use omabot_store::Store;
use sha2::Sha256;

use super::*;

const SIGNING_KEY: &str = "gateway.card_signing_key";
pub(super) const OPEN_APP: &str =
    "🔒 Abre la app de omaBOT en tu equipo para revisarla: `omabot://abrir`.";

pub(super) fn nonce() -> std::io::Result<String> {
    use std::io::Read as _;
    let mut bytes = [0; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) fn same_pair(current: &GatewayChat, original: &GatewayChat) -> bool {
    current.chat_id == original.chat_id
        && current.user_id == original.user_id
        && current.paired_at_ms == original.paired_at_ms
}

pub(super) fn approval(q: &Question) -> bool {
    q.approval.is_some() || q.explain.is_some()
}

/// Falla cerrado para aprobaciones sin clasificación, incluidas las antiguas o específicas
/// (por ejemplo, fusionar). Solo se vota una vez y nunca se crea una concesión.
pub(super) fn app_only(q: &Question) -> bool {
    q.secret.is_some()
        || q.form.is_some()
        || (approval(q)
            && !q
                .explain
                .as_ref()
                .is_some_and(|e| remote_motor_approval(e) && q.options == ["Permitir", "Denegar"]))
}

fn card_mac(
    key: &str,
    kind: GatewayKind,
    chat: &GatewayChat,
    q: &Question,
    index: usize,
) -> Option<Hmac<Sha256>> {
    let option = q.options.get(index)?;
    let fields = serde_json::to_vec(&(
        "omabot/gateway/card/v1",
        kind,
        &chat.chat_id,
        &chat.user_id,
        chat.paired_at_ms,
        q.id,
        index,
        option,
    ))
    .ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).ok()?;
    mac.update(&fields);
    Some(mac)
}

pub(super) struct BotMenu {
    pub pair: GatewayChat,
    pub choices: Vec<(String, BotId)>,
}

impl Hub {
    pub(super) fn card_buttons(
        &self,
        kind: GatewayKind,
        chat: &str,
        q: &Question,
    ) -> omabot_store::Result<Vec<Button>> {
        self.db(|s| {
            let Some(chat) = s.gateway_chat(kind, chat)? else {
                return Ok(Vec::new());
            };
            let key = match s.get_setting(SIGNING_KEY)? {
                Some(key) => key,
                None => {
                    let key = nonce()?;
                    s.put_setting(SIGNING_KEY, &key)?;
                    key
                }
            };
            Ok(q.options
                .iter()
                .enumerate()
                .take(12)
                .filter_map(|(i, opt)| {
                    let tag = card_mac(&key, kind, &chat, q, i)?.finalize().into_bytes();
                    Some(Button {
                        label: if approval(q) && i == 0 {
                            "Aprobar".into()
                        } else {
                            clip(opt, 60)
                        },
                        data: format!("q:{i}:{}", URL_SAFE_NO_PAD.encode(tag)),
                    })
                })
                .collect())
        })
    }

    /// La validación y la escritura comparten el cerrojo de SQLite del Hub. Un
    /// desemparejamiento o una respuesta local concurrente no deja una ventana de autorización.
    pub(super) fn answer_external_card(
        &self,
        kind: GatewayKind,
        pair: &GatewayChat,
        card_ref: &str,
        input: CardInput<'_>,
    ) -> Result<After, CardRejection> {
        // Reservar fuera del cerrojo de SQLite y revalidar la tarjeta al escribir.
        let id = self
            .db(|s| s.gateway_card_question(kind, &pair.chat_id, card_ref))
            .map_err(|_| CardRejection::Unavailable)?
            .ok_or(CardRejection::Inactive)?;
        let _admission = self
            .admit_question(id)
            .map_err(|_| CardRejection::Unavailable)?;
        let stored = self
            .db(|s| {
                let Some(q) = s
                    .gateway_card_question(kind, &pair.chat_id, card_ref)?
                    .filter(|current| *current == id)
                    .map(|id| s.get_question(id))
                    .transpose()?
                    .flatten()
                else {
                    return Ok(Err(CardRejection::Inactive));
                };
                if !s
                    .gateway_chat(kind, &pair.chat_id)?
                    .is_some_and(|current| same_pair(&current, pair))
                    || q.audience != QuestionAudience::Human
                {
                    return Ok(Err(CardRejection::Inactive));
                }
                if q.secret.is_some() {
                    return Ok(Err(CardRejection::Secret));
                }
                if app_only(&q) {
                    return Ok(Err(CardRejection::AppOnly));
                }
                if q.state != QuestionState::Pending
                    || q.expires_at_ms.is_some_and(|until| until <= now_ms())
                {
                    return Ok(Err(CardRejection::Inactive));
                }

                let answer = match input {
                    CardInput::Button(data) => valid_option(s, kind, pair, &q, data)?,
                    CardInput::Text(_) if approval(&q) => {
                        return Ok(Err(CardRejection::UseButtons));
                    }
                    CardInput::Text(text) => Some(text.trim()),
                };
                let Some(answer) = answer else {
                    return Ok(Err(CardRejection::Inactive));
                };
                if answer.is_empty() || answer.chars().count() > super::super::MAX_TEXT {
                    return Ok(Err(CardRejection::InvalidAnswer));
                }
                let stored = s.with_approval_measurement(
                    || s.answer_question(q.id, answer),
                    |stored| {
                        if let Some(q) = stored {
                            s.resolve_approval(
                                q.id,
                                omabot_store::approval_stats::ApprovalResolver::Human,
                                crate::hub::approvals::is_affirmative(answer),
                                q.answered_at_ms.unwrap_or_else(now_ms),
                            )?;
                        }
                        Ok(())
                    },
                    || self.approval_measurements.lose_request(q.id),
                )?;
                Ok(stored.ok_or(CardRejection::Inactive))
            })
            .map_err(|_| CardRejection::Unavailable)??;
        self.publish_question_answer(stored, None, None, None)
            .map(|(_, after)| after)
            .map_err(|_| CardRejection::Unavailable)
    }
}

fn valid_option<'a>(
    store: &Store,
    kind: GatewayKind,
    pair: &GatewayChat,
    q: &'a Question,
    data: &str,
) -> omabot_store::Result<Option<&'a str>> {
    let Some((index, tag)) = data.strip_prefix("q:").and_then(|d| d.split_once(':')) else {
        return Ok(None);
    };
    let (Ok(index), Ok(tag)) = (index.parse::<usize>(), URL_SAFE_NO_PAD.decode(tag)) else {
        return Ok(None);
    };
    let Some(key) = store.get_setting(SIGNING_KEY)? else {
        return Ok(None);
    };
    let valid =
        card_mac(&key, kind, pair, q, index).is_some_and(|mac| mac.verify_slice(&tag).is_ok());
    Ok(q.options.get(index).filter(|_| valid).map(String::as_str))
}

pub(super) enum CardInput<'a> {
    Button(&'a str),
    Text(&'a str),
}

pub(super) enum CardRejection {
    Inactive,
    AppOnly,
    Secret,
    UseButtons,
    InvalidAnswer,
    Unavailable,
}

impl CardRejection {
    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Inactive => "La tarjeta ya no está disponible o el botón no es válido.",
            Self::AppOnly => "Esta tarjeta se responde en la app de omaBOT.",
            Self::Secret => "Los secretos se dan en la app de omaBOT.",
            Self::UseButtons => "Usa Aprobar o Denegar en la tarjeta, o responde en la app.",
            Self::InvalidAnswer => "La respuesta está vacía o es demasiado larga.",
            Self::Unavailable => "No se ha podido tramitar la respuesta.",
        }
    }
}
