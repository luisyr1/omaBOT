//! Tipos del protocolo para las herramientas de los bots.
//!
//! Los motores (Claude Code, Codex…) llaman a las herramientas del daemon a través de un
//! servidor MCP por stdio (`omabotd mcp`). Ese servidor reenvía cada llamada al daemon por su
//! socket de herramientas ([`crate::paths::tools_socket_path`]) con [`crate::Request::ToolList`] y [`crate::Request::ToolCall`], autenticándose
//! con un [`ToolToken`] efímero que el daemon acuñó al lanzar el turno del bot.

use serde::{Deserialize, Serialize};

/// Variable de entorno con la que el servidor MCP recibe su token.
pub const ENV_TOOL_TOKEN: &str = "OMABOT_TOOL_TOKEN";

/// Token efímero de herramientas: identifica a un bot durante un turno.
///
/// Es un secreto: `Debug` no lo muestra y no debe aparecer en logs, argumentos de procesos
/// ni en disco. Viaja solo por variables de entorno y por el socket local (`0600`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolToken(String);

impl ToolToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Valor en claro. Úsalo solo para entregarlo al proceso que lo necesita.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ToolToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ToolToken([oculto])")
    }
}

/// Descripción pública de una herramienta, tal como la verá el modelo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Nombre estable en `snake_case` (`bot_create`, `omabot_ping`…).
    pub name: String,
    pub description: String,
    /// Esquema JSON (draft 2020-12) de los argumentos. Siempre de tipo `object`.
    pub input_schema: serde_json::Value,
}
