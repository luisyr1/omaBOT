//! Propuestas de cambio al perfil de la persona (#218).
//!
//! El perfil es `<datos>/USER.md`, común a todos los bots y escrito por la persona. Un bot no
//! lo puede tocar: con `user_profile_propose` deja una **propuesta** (texto y motivo) que la
//! persona acepta (tal cual o editada: se añade al final de `USER.md`) o rechaza desde la app.
//! Las propuestas se guardan en el store, así que sobreviven a un reinicio del daemon.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::BotId;

pub type ProfileProposalId = Uuid;

/// Caracteres que admite el texto de una propuesta (después de quitar espacios), también
/// cuando la persona lo edita antes de aceptarlo.
pub const MAX_PROFILE_PROPOSAL_CHARS: usize = 1000;
/// Caracteres que admite el motivo de una propuesta.
pub const MAX_PROFILE_REASON_CHARS: usize = 500;
/// Propuestas pendientes que puede tener un bot a la vez: si la persona no las revisa, el bot
/// no puede seguir llenando la lista.
pub const MAX_PENDING_PROFILE_PROPOSALS: usize = 10;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileProposalState {
    Pending,
    Accepted,
    Rejected,
}

impl ProfileProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ProfileProposalState::Pending => "pending",
            ProfileProposalState::Accepted => "accepted",
            ProfileProposalState::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => ProfileProposalState::Pending,
            "accepted" => ProfileProposalState::Accepted,
            "rejected" => ProfileProposalState::Rejected,
            _ => return None,
        })
    }
}

/// Una propuesta de un bot para mejorar `USER.md`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileProposal {
    pub id: ProfileProposalId,
    /// Bot que la propone.
    pub bot_id: BotId,
    /// Lo que propone añadir (ya redactado).
    pub text: String,
    /// Por qué (ya redactado).
    pub reason: String,
    pub state: ProfileProposalState,
    /// Lo que se añadió de verdad a `USER.md` al aceptarla (el texto editado por la persona,
    /// o el propuesto si no lo cambió).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_text: Option<String>,
    pub created_at_ms: i64,
    /// Cuándo se aceptó o se rechazó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names() {
        for s in [
            ProfileProposalState::Pending,
            ProfileProposalState::Accepted,
            ProfileProposalState::Rejected,
        ] {
            assert_eq!(
                serde_json::to_string(&s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
            assert_eq!(ProfileProposalState::parse(s.as_str()), Some(s));
        }
        assert_eq!(ProfileProposalState::parse("otro"), None);
        let p: ProfileProposal = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","bot_id":"00000000-0000-0000-0000-000000000000","text":"Vive en Lugo.","reason":"Lo dijo","state":"pending","created_at_ms":1}"#,
        )
        .unwrap();
        assert!(p.accepted_text.is_none() && p.decided_at_ms.is_none());
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("accepted_text"), "{json}");
    }
}
