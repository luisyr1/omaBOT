//! Bandeja «Te necesita» (#83): lo que espera a la persona, de todos los bots y canales.
//!
//! Es una lectura derivada que arma el daemon en cada [`crate::Request::Attention`] (sin tabla
//! propia): preguntas y aprobaciones pendientes, propuestas sin decidir, PR listos para
//! fusionar, tareas fallidas y bots en error o bloqueados. Cuando cambia, el daemon emite
//! [`crate::Event::AttentionChanged`] y los clientes la vuelven a pedir.
//!
//! Los no leídos son por canal y comunes a todos los clientes: la marca de lectura de cada
//! canal se guarda en el daemon ([`crate::Request::MarkRead`]), así que la app, la barra y la
//! CLI ven el mismo contador.

use serde::{Deserialize, Serialize};

use crate::{BotId, ChannelId, MessageId, TaskId, Urgency};

/// Largo máximo del `title` de un elemento (caracteres; el daemon recorta con «…»).
pub const MAX_ATTENTION_TITLE_CHARS: usize = 160;
/// Largo máximo del `detail` de un elemento (una pregunta admite más: se decide con ella).
pub const MAX_ATTENTION_DETAIL_CHARS: usize = 1200;

/// Tipo de elemento de la bandeja. En el cable, `snake_case`. Un tipo que este cliente no
/// conoce llega como `other` (los tipos nuevos son compatibles).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    /// Aprobación pendiente: permiso del motor, setup de un worktree, una aprobación
    /// repetible de `ask_human`… Se responde con `answer_question` (`ref_id`).
    Approval,
    /// Pregunta de un bot (`ask_human`) sin responder.
    Question,
    /// Un bot ha acabado su último turno en error.
    BotError,
    /// Tarea fallida (de los últimos [`FAILED_TASK_WINDOW_MS`]).
    TaskFailed,
    /// PR listo para fusionar (tarea `awaiting_merge`). Lleva `repo`, `pr_number` y `head_sha`
    /// para que una acción de fusión (#68) se ate al commit que se revisó.
    PrReady,
    /// Propuesta de un bot sin decidir: `USER.md`, configuración de otro bot o rutina.
    Proposal,
    /// Sugerencia de un bot (`suggestion_propose`, #219) sin decidir: se acepta con
    /// `accept_suggestion` o se descarta con `reject_suggestion` (`ref_id`).
    Suggestion,
    /// Bot bloqueado, esperando algo que no depende de él.
    Blocked,
    /// La CLI del motor de un bot ha perdido la sesión (#371): su último turno no ha podido
    /// hacerse hasta que la persona vuelva a iniciarla. `detail` lleva la orden.
    SignedOut,
    /// Rutina que falla seguido o que se ha pausado sola por fallos (#351). Un elemento por
    /// rutina, mientras dure la racha: los fallos repetidos no avisan más de una vez.
    RoutineFailing,
    /// Borrador de algo que un bot enviaría en nombre de la persona (#346): se envía con
    /// `send_draft` (con el texto revisado) o se descarta con `discard_draft` (`ref_id`).
    Draft,
    /// Queda poco disco (#388): un único elemento mientras dure, con el desglose de lo que
    /// más ocupa. Se resuelve con «liberar espacio» (`free_space`).
    DiskLow,
    /// Salida de una pasarela pausada o envíos externos sin confirmar (#217).
    GatewayDelivery,
    /// Tipo desconocido para este cliente (de un daemon más nuevo o de un complemento).
    #[serde(other)]
    Other,
}

impl AttentionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AttentionKind::Approval => "approval",
            AttentionKind::Question => "question",
            AttentionKind::BotError => "bot_error",
            AttentionKind::SignedOut => "signed_out",
            AttentionKind::TaskFailed => "task_failed",
            AttentionKind::PrReady => "pr_ready",
            AttentionKind::Proposal => "proposal",
            AttentionKind::Suggestion => "suggestion",
            AttentionKind::Blocked => "blocked",
            AttentionKind::RoutineFailing => "routine_failing",
            AttentionKind::Draft => "draft",
            AttentionKind::DiskLow => "disk_low",
            AttentionKind::GatewayDelivery => "gateway_delivery",
            AttentionKind::Other => "other",
        }
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            AttentionKind::Approval => "aprobación",
            AttentionKind::Question => "pregunta",
            AttentionKind::BotError => "bot en error",
            AttentionKind::SignedOut => "sesión del motor perdida",
            AttentionKind::TaskFailed => "tarea fallida",
            AttentionKind::PrReady => "PR listo",
            AttentionKind::Proposal => "propuesta",
            AttentionKind::Suggestion => "sugerencia",
            AttentionKind::Blocked => "bloqueado",
            AttentionKind::RoutineFailing => "rutina con fallos",
            AttentionKind::Draft => "borrador",
            AttentionKind::DiskLow => "poco disco",
            AttentionKind::GatewayDelivery => "entrega externa",
            AttentionKind::Other => "otro",
        }
    }

    /// Orden de la bandeja: primero lo que bloquea a un bot hasta que respondas.
    pub fn rank(self) -> u8 {
        match self {
            AttentionKind::Approval => 0,
            AttentionKind::Question => 1,
            AttentionKind::BotError | AttentionKind::SignedOut => 2,
            AttentionKind::TaskFailed => 3,
            AttentionKind::PrReady => 4,
            AttentionKind::Draft => 5,
            AttentionKind::Proposal => 6,
            AttentionKind::Suggestion => 7,
            AttentionKind::Blocked => 8,
            AttentionKind::RoutineFailing => 9,
            AttentionKind::DiskLow | AttentionKind::GatewayDelivery => 10,
            AttentionKind::Other => 11,
        }
    }
}

/// Las tareas fallidas salen en la bandeja durante este tiempo desde su último cambio.
pub const FAILED_TASK_WINDOW_MS: i64 = 7 * 24 * 3600 * 1000;

/// Qué se puede hacer con un permiso desde un cliente ligero (el panel de la barra) sin abrir la
/// app. Lo clasifica el daemon; quien no reciba el campo, o reciba un valor que no conoce, abre
/// la app.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickAnswer {
    /// Solo denegar. Permitirlo exige verlo en la app.
    Deny,
    /// Permitirlo una vez o denegarlo.
    Decide,
    /// Nada: se ve y se decide en la app.
    #[default]
    #[serde(other)]
    Open,
}

impl QuickAnswer {
    pub(crate) fn is_open(&self) -> bool {
        *self == Self::Open
    }
}

/// Un elemento de la bandeja. Los textos llegan ya redactados y recortados.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionItem {
    /// Clave estable del elemento (`question:<id>`, `task_failed:<id>`, `bot_error:<id>`…):
    /// sirve para saber si es nuevo (avisos) y para seleccionarlo en las UIs.
    pub key: String,
    pub kind: AttentionKind,
    /// De dónde sale, dentro del tipo: `ask_human`, `engine` (permiso del motor),
    /// `worktree_setup`, `profile`, `bot_config`, `routine`, `awaiting_merge`… Libre: los
    /// complementos ponen el suyo.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// Una línea, como mucho [`MAX_ATTENTION_TITLE_CHARS`].
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Chat donde se ve (el de la pregunta o el directo del bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Id del objeto sobre el que se actúa: la pregunta (`answer_question`), la propuesta
    /// (`accept_*_proposal`), la tarea…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_id: Option<String>,
    #[serde(default)]
    pub urgency: Urgency,
    /// Respuestas sugeridas (preguntas y aprobaciones).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// Admite «permitir para esta sesión».
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grantable: bool,
    /// Qué se puede decidir fuera de la app. Se omite si nada.
    #[serde(default, skip_serializing_if = "QuickAnswer::is_open")]
    pub quick: QuickAnswer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

impl AttentionItem {
    /// Elemento mínimo; el resto de campos, vacíos.
    pub fn new(
        key: impl Into<String>,
        kind: AttentionKind,
        title: impl Into<String>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            key: key.into(),
            kind,
            source: String::new(),
            title: title.into(),
            detail: None,
            bot_id: None,
            channel_id: None,
            task_id: None,
            ref_id: None,
            urgency: Urgency::Normal,
            options: Vec::new(),
            grantable: false,
            quick: QuickAnswer::Open,
            repo: None,
            pr_number: None,
            head_sha: None,
            created_at_ms,
            expires_at_ms: None,
        }
    }
}

/// Ordena la bandeja: por tipo ([`AttentionKind::rank`]), luego lo urgente primero, luego lo
/// que caduca antes, luego lo más antiguo y, a igualdad, por clave (orden estable).
pub fn sort_attention(items: &mut [AttentionItem]) {
    fn urgency_rank(u: Urgency) -> u8 {
        match u {
            Urgency::High => 0,
            Urgency::Normal => 1,
            Urgency::Low => 2,
        }
    }
    items.sort_by(|a, b| {
        a.kind
            .rank()
            .cmp(&b.kind.rank())
            .then(urgency_rank(a.urgency).cmp(&urgency_rank(b.urgency)))
            .then(
                a.expires_at_ms
                    .unwrap_or(i64::MAX)
                    .cmp(&b.expires_at_ms.unwrap_or(i64::MAX)),
            )
            .then(a.created_at_ms.cmp(&b.created_at_ms))
            .then(a.key.cmp(&b.key))
    });
}

/// No leídos de un canal: mensajes de bots y del sistema posteriores a su marca de lectura.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelUnread {
    pub channel_id: ChannelId,
    pub unread: u32,
    /// Último mensaje leído (la marca). Sin ella, cuentan todos los mensajes de bots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read: Option<MessageId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_quick_answer_opens_the_app() {
        for (wire, quick) in [
            ("deny", QuickAnswer::Deny),
            ("decide", QuickAnswer::Decide),
            ("open", QuickAnswer::Open),
            ("para_siempre", QuickAnswer::Open),
        ] {
            let item: AttentionItem = serde_json::from_value(serde_json::json!({
                "key": "k", "kind": "approval", "title": "t", "created_at_ms": 0, "quick": wire
            }))
            .unwrap();
            assert_eq!(item.quick, quick, "{wire}");
        }
        assert_eq!(serde_json::json!(QuickAnswer::Deny), "deny");
    }

    #[test]
    fn wire_names_and_unknown_kinds() {
        for k in [
            AttentionKind::Approval,
            AttentionKind::Question,
            AttentionKind::BotError,
            AttentionKind::TaskFailed,
            AttentionKind::PrReady,
            AttentionKind::Proposal,
            AttentionKind::Blocked,
            AttentionKind::RoutineFailing,
            AttentionKind::Other,
        ] {
            assert_eq!(
                serde_json::to_string(&k).unwrap(),
                format!("\"{}\"", k.as_str())
            );
        }
        // Un tipo nuevo (p. ej. de un complemento) no rompe a un cliente anterior.
        let k: AttentionKind = serde_json::from_str("\"merge_approval\"").unwrap();
        assert_eq!(k, AttentionKind::Other);
        let item = AttentionItem::new("x:1", AttentionKind::Question, "¿Sí?", 5);
        let line = serde_json::to_string(&item).unwrap();
        assert_eq!(
            line,
            r#"{"key":"x:1","kind":"question","title":"¿Sí?","urgency":"normal","created_at_ms":5}"#
        );
        assert_eq!(serde_json::from_str::<AttentionItem>(&line).unwrap(), item);
    }

    #[test]
    fn order_is_kind_then_urgency_then_expiry_then_age() {
        let mk = |key: &str, kind, urgency, created, expires| {
            let mut i = AttentionItem::new(key, kind, key, created);
            i.urgency = urgency;
            i.expires_at_ms = expires;
            i
        };
        let mut items = vec![
            mk("pr", AttentionKind::PrReady, Urgency::Normal, 1, None),
            mk("q-vieja", AttentionKind::Question, Urgency::Normal, 1, None),
            mk(
                "q-caduca",
                AttentionKind::Question,
                Urgency::Normal,
                9,
                Some(50),
            ),
            mk("q-urgente", AttentionKind::Question, Urgency::High, 9, None),
            mk("aprobar", AttentionKind::Approval, Urgency::Low, 9, None),
            mk("error", AttentionKind::BotError, Urgency::Normal, 0, None),
            mk("otro", AttentionKind::Other, Urgency::High, 0, None),
        ];
        sort_attention(&mut items);
        let keys: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "aprobar",
                "q-urgente",
                "q-caduca",
                "q-vieja",
                "error",
                "pr",
                "otro"
            ]
        );
    }
}
