//! Modo Autónomo de un bot (#1765, ADR 0010): canal privado, fuera de `Request` y de MCP.
//!
//! Encenderlo solo se atiende a la aplicación de escritorio verificada y exige la contraseña del
//! equipo. Apagarlo se atiende a cualquier cliente presentado en el socket normal; el de herramientas no admite nada de esto.

use serde::{Deserialize, Serialize};

use crate::BotId;

/// Solo se anuncia si el daemon permite encenderlo.
pub const AUTONOMY_CAPABILITY: &str = "autonomous_mode_v1";

/// Lo que dura encendido como mucho.
pub const AUTONOMY_HOURS: u64 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutonomyRequest {
    GetAutonomy {
        bot_id: BotId,
    },
    SetAutonomy {
        bot_id: BotId,
        on: bool,
        /// Para encender: el `pass` del último «apagado» que se vio.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pass: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AutonomyReply {
    Off {
        /// Vale para encenderlo una vez, mientras nadie lo encienda ni apague ni se reinicie el daemon.
        /// Así un «apagar» confirmado vale también contra un «encender» anterior que llegue después.
        #[serde(default)]
        pass: String,
    },
    On {
        until_ms: i64,
    },
    /// Sigue como estaba. `message` es para la persona.
    Refused {
        message: String,
    },
}
