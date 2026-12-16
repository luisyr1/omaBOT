//! Metadatos públicos de la bóveda de credenciales (#208).
use crate::BotId;
use serde::{Deserialize, Serialize};

/// Destino configurado por la persona. Los argumentos son literales, sin expansión.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct VaultCommand {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// Ficha pública. Tanto el usuario como la contraseña viven solo en el llavero.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct VaultEntry {
    pub site: String,
    pub command: VaultCommand,
    pub grants: Vec<BotId>,
}
