//! Borradores de lo que un bot envía en nombre de la persona (#346).
//!
//! Lo que sale de omaBOT con la cuenta de la persona (una issue nueva, una revisión en un PR
//! que no es de una tarea del equipo…) y no lo ha pedido ella en ese chat (lo lanza una
//! rutina, una ronda, un suceso de la forja, una reanudación o un aviso del daemon) no se
//! envía: queda como **borrador** en la bandeja con «Enviar» y «Descartar». Al enviar, el
//! daemon publica exactamente el título y el texto que la persona ha revisado (los manda la
//! UI en [`crate::Request::SendDraft`]), no lo que había guardado.
//!
//! Ver `docs/nucleo.md`, «Borradores de lo que sale en tu nombre».

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{BotId, TurnOrigin};

pub type DraftId = Uuid;

/// Largo máximo del título de un borrador (caracteres).
pub const MAX_DRAFT_TITLE_CHARS: usize = 300;
/// Largo máximo del texto de un borrador (caracteres).
pub const MAX_DRAFT_BODY_CHARS: usize = 60_000;
/// Borradores pendientes como mucho por bot: más allá, la herramienta falla en vez de llenar
/// la bandeja.
pub const MAX_PENDING_DRAFTS_PER_BOT: usize = 20;

/// Qué se enviaría.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftKind {
    /// Una issue nueva en la forja (`issue_create`).
    Issue,
    /// Una revisión publicada en un PR que no es de una tarea del equipo (`pr_review`).
    Review,
}

impl DraftKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DraftKind::Issue => "issue",
            DraftKind::Review => "review",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [DraftKind::Issue, DraftKind::Review]
            .into_iter()
            .find(|k| k.as_str() == s)
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            DraftKind::Issue => "issue",
            DraftKind::Review => "revisión de PR",
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftState {
    Pending,
    /// Enviado (con el texto revisado).
    Sent,
    Discarded,
    /// Se intentó enviar y la forja falló: sigue en la bandeja para reintentar o descartar.
    Failed,
}

impl DraftState {
    pub fn as_str(self) -> &'static str {
        match self {
            DraftState::Pending => "pending",
            DraftState::Sent => "sent",
            DraftState::Discarded => "discarded",
            DraftState::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            DraftState::Pending,
            DraftState::Sent,
            DraftState::Discarded,
            DraftState::Failed,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }

    /// ¿Sigue esperando a la persona?
    pub fn is_open(self) -> bool {
        matches!(self, DraftState::Pending | DraftState::Failed)
    }
}

/// Un borrador: lo que el bot quería enviar y a dónde.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub id: DraftId,
    /// Bot que lo preparó.
    pub bot_id: BotId,
    pub kind: DraftKind,
    /// A dónde va, para personas: `propietario/nombre` o `propietario/nombre#7`.
    pub target: String,
    /// Título (la issue) o vacío.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// El texto entero que se publicaría (Markdown).
    pub body: String,
    /// Lo demás que hace falta para enviarlo (repositorio, complemento, etiquetas, tipo de
    /// revisión y comentarios en línea…). Lo interpreta el daemon según `kind`.
    #[serde(default)]
    pub payload: serde_json::Value,
    pub state: DraftState,
    /// Quién lanzó el turno en el que se preparó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<TurnOrigin>,
    /// Enlace de lo publicado, o el error del último intento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names() {
        for k in [DraftKind::Issue, DraftKind::Review] {
            assert_eq!(
                serde_json::to_string(&k).unwrap(),
                format!("\"{}\"", k.as_str())
            );
            assert_eq!(DraftKind::parse(k.as_str()), Some(k));
        }
        for s in [
            DraftState::Pending,
            DraftState::Sent,
            DraftState::Discarded,
            DraftState::Failed,
        ] {
            assert_eq!(
                serde_json::to_string(&s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
            assert_eq!(DraftState::parse(s.as_str()), Some(s));
        }
        assert!(DraftState::Failed.is_open() && !DraftState::Sent.is_open());
    }
}
