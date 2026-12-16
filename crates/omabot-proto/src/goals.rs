//! Modo objetivo, asociado a una tarea sin sustituir el estado de su flujo de trabajo.

use crate::BotId;
use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalSpec {
    pub objective: String,
    pub criteria: String,
    pub max_iterations: u32,
    pub timeout_s: u64,
    pub max_cost_micros: u64,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalState {
    Running,
    Done,
    Stopped,
    IterationLimit,
    TimeLimit,
    CostLimit,
    Blocked,
    Interrupted,
}

impl GoalState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "En marcha",
            Self::Done => "Hecho",
            Self::Stopped => "Parado",
            Self::IterationLimit => "Límite de iteraciones",
            Self::TimeLimit => "Límite de tiempo",
            Self::CostLimit => "Límite de coste",
            Self::Blocked => "Bloqueado",
            Self::Interrupted => "Interrumpido",
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskGoal {
    pub spec: GoalSpec,
    pub bot_id: BotId,
    pub state: GoalState,
    pub iteration: u32,
    pub started_at_ms: i64,
    /// Gasto conocido, en millonésimas de dólar, del bot y del juez.
    pub cost_micros: u64,
    /// Último veredicto válido, si el juez ya pudo emitir alguno.
    pub verdict: Option<bool>,
    pub verdict_reason: Option<String>,
    pub reason: String,
}
