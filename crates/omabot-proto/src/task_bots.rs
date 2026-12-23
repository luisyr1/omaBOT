//! Dónde está el bot de cada tarea abierta (#1643), en `list_task_bots`.

use serde::{Deserialize, Serialize};

use crate::{BotId, TaskId};

/// Qué hace ahora el bot de una tarea, visto desde ella.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskBotPlace {
    /// Tiene un turno en marcha en esta tarea.
    Here,
    /// En marcha en esta tarea, pero espera una respuesta.
    Asking,
    /// Su próximo turno en esta tarea está en cola.
    Queued,
    /// Tiene un turno en marcha fuera de esta tarea.
    Elsewhere,
    /// Le toca a él y no hay nada en marcha: acabó su turno sin entregar ni preguntar.
    Stopped,
    /// Sin turno en marcha, y lo siguiente no depende de él (o aún no ha empezado).
    Idle,
    /// Un sitio que este cliente no conoce.
    #[serde(other)]
    Other,
}

/// El bot de una tarea abierta: en qué carpeta y tarea está, y desde cuándo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBot {
    pub task_id: TaskId,
    pub bot_id: BotId,
    pub place: TaskBotPlace,
    /// Desde cuándo está así, si se sabe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// Carpeta en la que está: la del turno en marcha o, sin él, la de la tarea.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Con `elsewhere`, la tarea en la que está. Falta si no es de ninguna.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_task_id: Option<TaskId>,
}
