//! Conversación (#379, #381, #382, #384): reacciones, citas, envíos idempotentes y chats
//! pospuestos o archivados.
//!
//! - **Reacciones** ([`Reaction`], `react` y `list_reactions`): un emoji de la persona sobre un
//!   mensaje o sobre la tarjeta de una pregunta. Quedan en el historial. Sobre un mensaje de un
//!   bot, el bot las lee con el siguiente mensaje de la persona (no lanzan turno salvo que el
//!   daemon lo tenga configurado). Sobre una pregunta, 👍/👎 la responden **solo** si es una
//!   pregunta de sí o no que lo admite ([`reaction_answer`]): nunca una aprobación, una
//!   petición de secreto ni una pregunta con «permitir para esta sesión».
//! - **Citas y respuestas**: `send_message` lleva `in_reply_to` (el mensaje al que responde) y
//!   la cita va en el texto como bloque Markdown (`> …`). El daemon le dice al bot a qué y a
//!   quién responde.
//! - **Envíos idempotentes**: `send_message` con `client_id` (un id que pone el cliente). Si el
//!   mismo id vuelve a llegar al mismo canal, el daemon responde lo mismo que la primera vez y
//!   no guarda otro mensaje: reintentar tras un corte no duplica.
//! - **Posponer y archivar** ([`ChannelSnooze`]): marca por canal, común a todos los clientes.
//!   Un chat pospuesto vuelve a su hora (`until_ms`) o en cuanto aparece en la bandeja algo
//!   nuevo suyo (una pregunta, una aprobación, un error…); uno archivado, solo por lo segundo
//!   (o a mano).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{ChannelId, Question, QuestionState};

/// 👍: «sí» en una pregunta de sí o no.
pub const REACTION_YES: &str = "\u{1F44D}";
/// 👎: «no» en una pregunta de sí o no.
pub const REACTION_NO: &str = "\u{1F44E}";
/// Largo máximo de una reacción, en bytes (un emoji con modificadores cabe de sobra).
pub const MAX_REACTION_BYTES: usize = 32;
/// Reacciones distintas como mucho sobre un mismo mensaje.
pub const MAX_REACTIONS_PER_TARGET: usize = 12;
/// Largo máximo de `client_id` en `send_message`.
pub const MAX_CLIENT_ID_CHARS: usize = 64;

/// Sobre qué es una reacción.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReactionTarget {
    Message,
    Question,
}

impl ReactionTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            ReactionTarget::Message => "message",
            ReactionTarget::Question => "question",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "message" => Some(Self::Message),
            "question" => Some(Self::Question),
            _ => None,
        }
    }
}

/// Reacción de la persona.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    /// Mensaje o pregunta.
    pub target_id: Uuid,
    pub target: ReactionTarget,
    pub channel_id: ChannelId,
    pub emoji: String,
    pub created_at_ms: i64,
}

/// ¿Vale `emoji` como reacción? Corto, sin espacios ni letras o cifras ASCII (un emoji, no
/// un texto disfrazado).
pub fn valid_reaction(emoji: &str) -> bool {
    !emoji.is_empty()
        && emoji.len() <= MAX_REACTION_BYTES
        && !emoji
            .chars()
            .any(|c| c.is_whitespace() || c.is_ascii_alphanumeric() || c.is_control())
}

/// ¿Vale `id` como `client_id`? Corto y de caracteres seguros (`[A-Za-z0-9_-]`).
pub fn valid_client_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_CLIENT_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Minúsculas, sin tildes ni signos alrededor.
fn fold(s: &str) -> String {
    s.trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .map(|c| match c {
            'á' | 'Á' => 'a',
            'é' | 'É' => 'e',
            'í' | 'Í' => 'i',
            'ó' | 'Ó' => 'o',
            'ú' | 'Ú' | 'ü' | 'Ü' => 'u',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

fn is_yes(option: &str) -> bool {
    matches!(fold(option).as_str(), "si" | "yes")
}

fn is_no(option: &str) -> bool {
    fold(option) == "no"
}

/// La opción con la que una reacción responde a una pregunta, o por qué no la responde.
///
/// Solo 👍 (sí) y 👎 (no), y solo en preguntas pendientes **de sí o no** para la persona: dos
/// opciones, una «Sí» (o «Yes») y otra «No». Nunca en una aprobación (`approval`: permisos del
/// motor, rutas protegidas, fusiones…), una petición de secreto, un formulario (#380), una pregunta que admite
/// «permitir para esta sesión» ni una que va al Coordinador. El daemon, además, descarta las
/// aprobaciones que no llevan `approval` (el setup de un worktree).
pub fn reaction_answer(q: &Question, emoji: &str) -> Result<String, &'static str> {
    let want_yes = match emoji {
        REACTION_YES => true,
        REACTION_NO => false,
        _ => return Err("solo 👍 y 👎 responden una pregunta"),
    };
    if q.state != QuestionState::Pending {
        return Err("la pregunta ya no está pendiente");
    }
    if q.secret.is_some() {
        return Err("una petición de secreto no se responde con una reacción");
    }
    if q.form.is_some() {
        return Err("una pregunta con formulario no se responde con una reacción");
    }
    // Una petición del motor (#341) siempre lleva `approval`; `explain` lo asegura igual.
    if q.approval.is_some() || q.grantable || q.explain.is_some() {
        return Err("una aprobación no se responde con una reacción");
    }
    if !q.audience.is_human() {
        return Err("la pregunta no es para la persona");
    }
    let [a, b] = q.options.as_slice() else {
        return Err("solo las preguntas de sí o no se responden con una reacción");
    };
    let (yes, no) = if is_yes(a) && is_no(b) {
        (a, b)
    } else if is_yes(b) && is_no(a) {
        (b, a)
    } else {
        return Err("solo las preguntas de sí o no se responden con una reacción");
    };
    Ok(if want_yes { yes.clone() } else { no.clone() })
}

/// Pospuesto (vuelve a su hora o por la bandeja) o archivado (solo por la bandeja).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnoozeKind {
    Snoozed,
    Archived,
}

impl SnoozeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SnoozeKind::Snoozed => "snoozed",
            SnoozeKind::Archived => "archived",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "snoozed" => Some(Self::Snoozed),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }
}

/// Un chat pospuesto o archivado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSnooze {
    pub channel_id: ChannelId,
    pub kind: SnoozeKind,
    /// Hasta cuándo (solo pospuestos). Sin ella, hasta que algo suyo llegue a la bandeja.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
    /// Desde cuándo.
    pub since_ms: i64,
}

impl ChannelSnooze {
    /// ¿Se ha cumplido su hora?
    pub fn due(&self, now_ms: i64) -> bool {
        self.kind == SnoozeKind::Snoozed && self.until_ms.is_some_and(|u| u <= now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Approval, QuestionAudience, Urgency};

    fn question(options: &[&str]) -> Question {
        Question {
            id: Uuid::nil(),
            bot_id: Uuid::nil(),
            channel_id: None,
            question: "¿Lo envío?".into(),
            options: options.iter().map(|s| s.to_string()).collect(),
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: 0,
            answered_at_ms: None,
            expires_at_ms: None,
            on_expiry: None,
            approval: None,
            grantable: false,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: None,
            explain: None,
            form: None,
        }
    }

    #[test]
    fn thumbs_answer_yes_no_questions() {
        let q = question(&["Sí", "No"]);
        assert_eq!(reaction_answer(&q, REACTION_YES).unwrap(), "Sí");
        assert_eq!(reaction_answer(&q, REACTION_NO).unwrap(), "No");
        // En cualquier orden y con adornos.
        let q = question(&["no.", "¡Si!"]);
        assert_eq!(reaction_answer(&q, REACTION_YES).unwrap(), "¡Si!");
        let q = question(&["Yes", "No"]);
        assert_eq!(reaction_answer(&q, REACTION_NO).unwrap(), "No");
    }

    #[test]
    fn thumbs_never_answer_approvals_secrets_or_open_questions() {
        assert!(reaction_answer(&question(&["Sí", "No"]), "❤️").is_err());
        assert!(reaction_answer(&question(&["Aprobar", "Denegar"]), REACTION_YES).is_err());
        assert!(reaction_answer(&question(&["Sí", "No", "Luego"]), REACTION_YES).is_err());
        assert!(reaction_answer(&question(&[]), REACTION_YES).is_err());

        let mut q = question(&["Sí", "No"]);
        q.approval = Some(Approval {
            action: "write_protected".into(),
            scope: String::new(),
        });
        assert!(reaction_answer(&q, REACTION_YES).is_err());

        let mut q = question(&["Sí", "No"]);
        q.grantable = true;
        assert!(reaction_answer(&q, REACTION_YES).is_err());

        // Una petición del motor explicada (#341), tampoco (aunque se pueda agrupar).
        let mut q = question(&["Sí", "No"]);
        q.explain = Some(crate::ApprovalExplain {
            tool: "Bash".into(),
            request: "cargo test".into(),
            groupable: true,
            ..Default::default()
        });
        assert!(reaction_answer(&q, REACTION_YES).is_err());

        let mut q = question(&["Sí", "No"]);
        q.secret = Some(crate::SecretAsk {
            name: "CLAVE".into(),
            purpose: String::new(),
            scope: String::new(),
        });
        assert!(reaction_answer(&q, REACTION_YES).is_err());

        let mut q = question(&["Sí", "No"]);
        q.audience = QuestionAudience::Coordinator;
        assert!(reaction_answer(&q, REACTION_YES).is_err());

        // Un formulario (#380) tampoco, aunque sus opciones sean sí y no.
        let mut q = question(&["Sí", "No"]);
        q.form = Some(crate::QuestionForm {
            skippable: false,
            prompt: "¿Seguro?".into(),
            fields: vec![crate::FormField {
                id: "ok".into(),
                label: "¿Seguro?".into(),
                kind: crate::FormFieldKind::Choice,
                options: vec!["Sí".into(), "No".into()],
                default: vec![],
                optional: false,
                other: false,
            }],
            steps: false,
            values: None,
        });
        assert!(reaction_answer(&q, REACTION_YES).is_err());

        let mut q = question(&["Sí", "No"]);
        q.state = QuestionState::Answered;
        assert!(reaction_answer(&q, REACTION_YES).is_err());
    }

    #[test]
    fn reactions_and_client_ids_are_validated() {
        assert!(valid_reaction("👍"));
        assert!(valid_reaction("❤️"));
        assert!(valid_reaction("👍🏽"));
        assert!(!valid_reaction(""));
        assert!(!valid_reaction("ok"));
        assert!(!valid_reaction("👍 👍"));
        assert!(!valid_reaction(&"👍".repeat(20)));

        assert!(valid_client_id("c-0198f2a1_x"));
        assert!(!valid_client_id(""));
        assert!(!valid_client_id("con espacio"));
        assert!(!valid_client_id(&"a".repeat(65)));
    }

    #[test]
    fn wire_format_of_the_new_requests() {
        use crate::{Request, SendMode};
        let id = Uuid::from_u128(1);
        let r: Request = serde_json::from_str(&format!(
            r#"{{"type":"react","target_id":"{id}","emoji":"👍"}}"#
        ))
        .unwrap();
        assert_eq!(
            r,
            Request::React {
                target_id: id,
                emoji: "👍".into(),
                remove: false
            }
        );
        let r: Request =
            serde_json::from_str(r#"{"type":"snooze_channel","channel":"general","archive":true}"#)
                .unwrap();
        assert_eq!(
            r,
            Request::SnoozeChannel {
                channel: "general".into(),
                until_ms: None,
                archive: true
            }
        );
        // `send_message` sin los campos nuevos sigue valiendo, y con ellos se leen.
        let r: Request = serde_json::from_str(&format!(
            r#"{{"type":"send_message","channel":"general","text":"hola","in_reply_to":"{id}","client_id":"c-1"}}"#
        ))
        .unwrap();
        assert_eq!(
            r,
            Request::SendMessage {
                channel: "general".into(),
                text: "hola".into(),
                attachments: vec![],
                mode: SendMode::Queue,
                in_reply_to: Some(id),
                client_id: Some("c-1".into()),
                effort: None,
            }
        );
    }

    #[test]
    fn snooze_due_only_for_timed_snoozes() {
        let mut s = ChannelSnooze {
            channel_id: Uuid::nil(),
            kind: SnoozeKind::Snoozed,
            until_ms: Some(100),
            since_ms: 0,
        };
        assert!(!s.due(99));
        assert!(s.due(100));
        s.until_ms = None;
        assert!(!s.due(1_000_000));
        s.kind = SnoozeKind::Archived;
        s.until_ms = Some(1);
        assert!(!s.due(1_000_000));
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""kind":"archived""#), "{json}");
    }
}
