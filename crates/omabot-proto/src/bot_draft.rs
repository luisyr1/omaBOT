//! Un bot propuesto a partir de una frase (#1605). Es solo un borrador: nada se crea, se activa
//! ni se concede hasta que la persona manda su propio `create_bot`.

use serde::{Deserialize, Serialize};

use uuid::Uuid;

use crate::{BotId, ChannelId, MascotLook, MessageId};

/// Solo los campos que admite una corrección por frase. Un modelo vacío usa el del motor.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotEdit {
    pub soul: Option<String>,
    pub instructions: Option<String>,
    pub engine: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
}

/// Caracteres de lo que la persona pide, y de lo que pide cambiar después.
pub const MAX_BOT_DRAFT_PHRASE_CHARS: usize = 600;
/// Bytes de la personalidad y de las instrucciones que admite un borrador que se quiere ajustar.
pub const MAX_BOT_DRAFT_TEXT_BYTES: usize = 8 * 1024;

/// Permiso que haría falta. Nunca viene concedido: la app lo enseña sin marcar.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDraftPermission {
    /// Capacidad de `TOOL_CAPABILITIES` o `plugin:<id>` de un complemento que existe.
    pub capability: String,
    /// Para qué, en una frase de texto plano.
    pub reason: String,
}

/// Lo que se propone. El daemon ha validado cada id contra lo que hay en este equipo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDraft {
    pub name: String,
    pub mascot: MascotLook,
    pub soul: String,
    pub instructions: String,
    /// `default` o un motor disponible.
    pub engine: String,
    /// Skills de la biblioteca.
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<BotDraftPermission>,
}

/// Pruebas de ejemplo que lleva cada diseño.
pub const BOT_DESIGN_TESTS: usize = 3;

/// Una prueba de ejemplo: qué pedirle al bot nuevo y qué debería hacer.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDesignTest {
    pub ask: String,
    pub expect: String,
}

/// Un bot que otro ha diseñado conversando con la persona (`design_propose`, #1771). Como
/// [`BotDraft`], es solo un borrador: se guarda en el chat y nada se crea ni se concede hasta que
/// la persona manda `create_designed_bot`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDesign {
    pub id: Uuid,
    /// Quién lo propone.
    pub bot_id: BotId,
    pub channel_id: ChannelId,
    /// Respuesta en la que lo propuso.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    pub draft: BotDraft,
    pub tests: Vec<BotDesignTest>,
    /// Permisos propuestos que no existen y se han quitado.
    #[serde(default)]
    pub discarded: u32,
    /// Contenido de fuera que se había leído en esa conversación: `project`, `web`, `service` o
    /// `private`. Vacío: nada. Un valor desconocido también es contenido de fuera.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside: Vec<String>,
    pub created_at_ms: i64,
    /// El bot que la persona creó con él.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_bot_id: Option<BotId>,
}

/// Por qué no hay propuesta.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotDraftFailure {
    /// La persona no ha elegido modelo auxiliar.
    NoEngine,
    /// El elegido ya no es el que vio la persona antes de pedirlo.
    EngineChanged,
    /// No está listo o no garantiza un turno sin herramientas.
    EngineUnavailable,
    Quota,
    Timeout,
    /// Contestó algo que no sigue el formato pedido.
    Malformed,
    Cancelled,
    #[serde(other)]
    Failed,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BotDraftOutcome {
    Ready {
        draft: Box<BotDraft>,
        /// Motores, skills y permisos que el modelo se inventó y se han descartado.
        #[serde(default)]
        discarded: u32,
    },
    Failed {
        reason: BotDraftFailure,
        /// Explicación en texto plano, ya redactada.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_failure_from_a_newer_daemon_is_still_a_failure() {
        let outcome: BotDraftOutcome =
            serde_json::from_str(r#"{"kind":"failed","reason":"algo_nuevo"}"#).unwrap();
        assert_eq!(
            outcome,
            BotDraftOutcome::Failed {
                reason: BotDraftFailure::Failed,
                detail: None
            }
        );
    }
}
