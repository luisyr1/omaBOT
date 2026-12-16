//! Pasar la sesión de un bot a la terminal y devolverla (#313).
//!
//! La persona pide [`crate::Request::SessionHandoff`]: el daemon marca la sesión del motor de
//! ese bot en ese canal como «en la terminal» (los turnos nuevos esperan en cola) y devuelve la
//! orden que la retoma de forma interactiva. Con [`crate::Request::SessionReturn`] la recupera:
//! apunta lo ocurrido, guarda el id de sesión si cambió y atiende los mensajes en cola. Si nadie
//! la devuelve, caduca sola ([`DEFAULT_HANDOFF_MINUTES`]).

use serde::{Deserialize, Serialize};

use crate::{BotId, ChannelId, ToolToken};

/// Minutos que dura un paso a la terminal si no se dice otra cosa (`OMABOT_TERMINAL_MINUTES`).
pub const DEFAULT_HANDOFF_MINUTES: u32 = 240;
/// Máximo que se admite (lo que vive un token de herramientas).
pub const MAX_HANDOFF_MINUTES: u32 = 12 * 60;

/// Sesión entregada a la terminal ([`crate::Reply::SessionHandoff`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHandoff {
    pub bot_id: BotId,
    pub channel_id: ChannelId,
    /// Motor (`claude`, `codex`, `grok`…).
    pub engine: String,
    /// Sesión que abre la orden.
    pub session_id: String,
    /// `true` si retoma la sesión del bot; `false` si es nueva (el bot no había hablado aún).
    pub resumed: bool,
    /// Directorio donde hay que lanzar la orden (el de los turnos del bot).
    pub cwd: String,
    /// Orden completa, programa incluido. Nunca lleva secretos.
    pub argv: Vec<String>,
    /// Token de las herramientas de omaBOT para el servidor MCP de la sesión. Va en el entorno
    /// del proceso (`$OMABOT_TOOL_TOKEN`, [`crate::ENV_TOOL_TOKEN`]), nunca en `argv`. Deja de
    /// valer al devolver la sesión o al caducar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_token: Option<ToolToken>,
    pub started_at_ms: i64,
    /// Si no se devuelve antes, omaBOT la recupera sola a esta hora.
    pub expires_at_ms: i64,
}

/// Sesión recuperada ([`crate::Reply::SessionReturned`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReturn {
    pub bot_id: BotId,
    pub channel_id: ChannelId,
    pub engine: String,
    /// Sesión con la que seguirá el bot (`None` si la terminal no llegó a guardar ninguna).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// La sesión del bot cambió (la persona abrió otra en la terminal).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_changed: bool,
    /// Cuánto estuvo en la terminal.
    pub duration_ms: u64,
    /// Turnos que esperaban en cola y se atienden ahora.
    pub queued: u32,
}
