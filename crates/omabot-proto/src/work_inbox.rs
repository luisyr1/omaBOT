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
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    #[serde(rename = "work_inbox_list")]
    List,
    #[serde(rename = "work_inbox_get")]
    Get { bot_id: Uuid },
}
