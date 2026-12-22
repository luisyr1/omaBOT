//! Plantillas portables (#204). Lista positiva: no son volcados de las filas de SQLite.

use serde::{Deserialize, Serialize};

use crate::{
    BotId, MascotLook,
    routines::{Precheck, RoutineSession, RoutineTrigger},
};

pub const SHARE_VERSION: u32 = 1;
/// Deja margen para el escapado JSON en el protocolo de una línea.
pub const MAX_SHARE_BYTES: usize = 128 * 1024;
pub const MAX_SHARE_BOTS: usize = 32;

/// Formatos externos de fichero único. El daemon recibe texto, nunca rutas.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAgentFormat {
    ClaudeCode,
    AgentsMd,
    OpenAiAssistant,
    SoulMd,
}

/// Material aportado explícitamente para generar un borrador inactivo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalAgent {
    pub format: ExternalAgentFormat,
    pub content: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Un SKILL.md opcional, sin adjuntos ni asignación al bot.
    #[serde(default)]
    pub skill: Option<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShareSource {
    Bot {
        id: BotId,
    },
    /// Los bots del canal, o todos si no se indica canal.
    Team {
        channel: Option<String>,
    },
    Development,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareDocument {
    pub version: u32,
    /// Nombre del canal que agrupará las copias. Sin nombre: un bot solo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub bots: Vec<SharedBot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<SharedSkill>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedBot {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<MascotLook>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub soul: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routines: Vec<SharedRoutine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedRoutine {
    pub name: String,
    pub instruction: String,
    pub trigger: RoutineTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<Precheck>,
    pub catch_up: bool,
    #[serde(default)]
    pub session: RoutineSession,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedSkill {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// Selección explícita de una capacidad propuesta, por posición (desde 1).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareGrant {
    pub bot: usize,
    pub capability: String,
}

/// Procedencia opcional de un paquete local de ejemplo.
///
/// La declara el cliente y no concede nada: solo etiqueta lo que crea esa importación.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackOrigin {
    pub pack: String,
    pub version: u32,
}
