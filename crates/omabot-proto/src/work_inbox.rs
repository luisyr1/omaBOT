//! Tipos de la bandeja de trabajo, accesibles solo por el protocolo privado.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CAPABILITY: &str = "work_inbox_v1";
pub const MAX_ITEMS: usize = 250;
pub const MAX_BYTES: usize = 256 * 1024;
pub const MAX_ID_BYTES: usize = 200;
pub const MAX_TITLE_BYTES: usize = 200;
pub const MAX_GROUP_BYTES: usize = 200;
pub const MAX_DETAIL_BYTES: usize = 4096;
pub const MAX_URL_BYTES: usize = 2048;
pub const MAX_DATE_BYTES: usize = 64;

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    InProgress,
    Waiting,
    Resolved,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub state: State,
    #[serde(default)]
    pub priority: Priority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

/// Lo que la persona puede pedir al bot sobre una de sus tareas.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Darla por hecha en su origen.
    Done,
    /// Dejarla en espera en su origen.
    Waiting,
}

impl Action {
    /// Estado que debe traer la tarea cuando el bot vuelva a publicar.
    pub fn wanted(self) -> State {
        match self {
            Self::Done => State::Resolved,
            Self::Waiting => State::Waiting,
        }
    }
}

/// Por qué el bot terminó sin actualizar la tarea que se le pidió.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// Terminó sin volver a publicar la lista.
    Unfinished,
    /// Publicó la lista, pero la tarea sigue sin el estado pedido.
    Unchanged,
    /// No pudo responder.
    Failed,
    /// Lo pararon antes de terminar.
    Stopped,
    /// omaBOT se cerró mientras lo atendía.
    Interrupted,
}

/// Petición de la persona sobre una tarea. Vive hasta que el bot publica después de atenderla.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ItemRequest {
    pub item_id: String,
    pub action: Action,
    pub requested_at_ms: i64,
    /// Ausente: sigue pedido.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Source {
    pub bot_id: Uuid,
    pub revision: i64,
    pub updated_at_ms: i64,
    pub count: usize,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Inbox {
    pub bot_id: Uuid,
    pub revision: i64,
    pub updated_at_ms: i64,
    pub items: Vec<Item>,
    /// Lo pedido al bot sobre estas tareas (capacidad `work_inbox_ask` del protocolo).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<ItemRequest>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    #[serde(rename = "work_inbox_list")]
    List,
    #[serde(rename = "work_inbox_get")]
    Get { bot_id: Uuid },
    #[serde(rename = "work_inbox_ask")]
    Ask {
        bot_id: Uuid,
        item_id: String,
        action: Action,
    },
}
