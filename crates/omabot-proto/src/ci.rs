//! Configuración declarativa y resultado de la CLI de CI (#224).

use serde::{Deserialize, Serialize};

use crate::{RoutineSession, RoutineTrigger};

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamManifest {
    pub bots: Vec<TeamBot>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamBot {
    pub name: String,
    /// ID del catálogo de plantillas. Sus capacidades sugeridas no se importan.
    pub role: Option<String>,
    pub engine: Option<String>,
    /// Lista exacta. Si se omite, el bot queda sin capacidades.
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub routines: Vec<TeamRoutine>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamRoutine {
    pub name: String,
    pub instruction: String,
    pub trigger: RoutineTrigger,
    /// Las rutinas declarativas nacen en pausa salvo indicación expresa.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "crate::yes")]
    pub catch_up: bool,
    #[serde(default)]
    pub session: RoutineSession,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOutcome {
    pub succeeded: u32,
    pub failed: u32,
    pub cancelled: u32,
    /// Intentos de tarea que no acabaron con un informe satisfactorio.
    pub incomplete_dispatches: u32,
    pub failed_checks: u32,
}
