//! Chats de grupo: cómo responden los bots de un canal del equipo (#200).
//!
//! Cada canal del equipo tiene un [`ReplyMode`] y un límite de respuestas encadenadas entre
//! bots por cada mensaje de la persona (`Channel::max_bot_replies`). Las reglas las aplica el
//! daemon (`omabotd`, `hub/groups.rs`); aquí solo están los tipos y los límites.

use serde::{Deserialize, Serialize};

use crate::{BotId, MessageId};

/// Quién responde a un mensaje en un canal del equipo.
///
/// En todos los modos salvo [`ReplyMode::Single`], mencionar con `@nombre` (o `@todos`) es una
/// **respuesta dirigida**: responden los mencionados, en el orden del texto. Y un bot que en su
/// respuesta menciona a otro miembro le pasa la palabra (con el límite de respuestas
/// encadenadas del canal).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyMode {
    /// Responde un solo bot: el primer mencionado, el principal si es miembro o el primer
    /// miembro. Sin traspasos entre bots. Es lo de siempre y el valor por defecto.
    #[default]
    Single,
    /// Responden todos los mencionados; sin mención, el coordinador del canal.
    Mentioned,
    /// Responden todos los miembros, uno detrás de otro y en el orden del canal.
    All,
    /// El coordinador del canal (el principal si es miembro; si no, el primer miembro) recibe
    /// los mensajes y decide si responde él o se lo pasa a otro mencionándolo.
    Coordinator,
    /// Un clasificador ligero y local elige al miembro que mejor encaja; si tarda más del
    /// límite o no lo tiene claro, responde el coordinador (falla abierto).
    Auto,
}

impl ReplyMode {
    pub const ALL: [ReplyMode; 5] = [
        ReplyMode::Single,
        ReplyMode::Mentioned,
        ReplyMode::All,
        ReplyMode::Coordinator,
        ReplyMode::Auto,
    ];

    /// Nombre en el protocolo y en SQLite.
    pub fn as_str(self) -> &'static str {
        match self {
            ReplyMode::Single => "single",
            ReplyMode::Mentioned => "mentioned",
            ReplyMode::All => "all",
            ReplyMode::Coordinator => "coordinator",
            ReplyMode::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == s)
    }

    /// ¿Es un modo de grupo (varias respuestas y traspasos entre bots)?
    pub fn is_group(self) -> bool {
        self != ReplyMode::Single
    }

    pub fn is_single(&self) -> bool {
        *self == ReplyMode::Single
    }
}

/// Respuestas encadenadas entre bots por cada mensaje de la persona, si el canal no dice otra
/// cosa. Las respuestas directas a la persona (los mencionados, `all`…) no cuentan; sí cada
/// turno que lanza el mensaje de un bot (un traspaso con `@nombre` o un `channel_post`).
pub const DEFAULT_MAX_BOT_REPLIES: u32 = 4;
/// Máximo configurable de [`DEFAULT_MAX_BOT_REPLIES`].
pub const MAX_BOT_REPLIES: u32 = 20;

/// Menciones que equivalen a todos los miembros del canal (sin distinguir mayúsculas). Un
/// miembro que se llame así tiene preferencia.
pub const MENTION_EVERYONE: [&str; 4] = ["todos", "todas", "everyone", "all"];

/// Un bot que va a responder a un mensaje y el id que llevará su respuesta.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Responder {
    pub bot_id: BotId,
    pub reply_id: MessageId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_modes_round_trip() {
        for m in ReplyMode::ALL {
            assert_eq!(ReplyMode::parse(m.as_str()), Some(m));
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(json, format!("\"{}\"", m.as_str()));
        }
        assert_eq!(ReplyMode::default(), ReplyMode::Single);
        assert!(!ReplyMode::Single.is_group() && ReplyMode::Auto.is_group());
        assert_eq!(ReplyMode::parse("todos"), None);
    }
}
