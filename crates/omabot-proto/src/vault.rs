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

pub const MANAGER_CAPABILITY: &str = "password_manager_links_v1";

/// Canal privado del escritorio, fuera de Request y de MCP.
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ManagerRequest {
    #[serde(rename = "manager_select")]
    Select { site: String },
    #[serde(rename = "manager_cancel")]
    Cancel,
    #[serde(rename = "manager_link")]
    Link { choice: String, alias: String },
    #[serde(rename = "manager_list")]
    List,
    #[serde(rename = "manager_unlink")]
    Unlink { id: String },
}

#[derive(Deserialize, Serialize, Clone)]
pub struct ManagerChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    pub choice: String,
    pub account_id: String,
    pub user_id: Option<String>,
    pub vault_id: String,
    pub item_id: String,
    pub title: String,
}

#[derive(Deserialize, Serialize)]
pub struct PasswordManagerLink {
    pub id: String,
    pub site: String,
    pub alias: String,
    pub created_at_ms: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ManagerReply {
    Choices {
        items: Vec<ManagerChoice>,
        skipped: usize,
    },
    Linked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created: Option<bool>,
        link: PasswordManagerLink,
    },
    Links {
        links: Vec<PasswordManagerLink>,
    },
    Unlinked,
    Cancelled,
    Busy,
    NotInstalled,
    Locked,
    RevalidationFailed,
    Timeout,
    SaveFailed,
    WriteUnknown,
    Ambiguous,
    Unavailable,
    InvalidSelection,
    NotFound,
}

macro_rules! private_debug {
    ($($name:ident),+) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(…)"))
            }
        }
    )+};
}
private_debug!(
    ManagerRequest,
    ManagerReply,
    ManagerChoice,
    PasswordManagerLink
);

#[cfg(test)]
mod manager_tests {
    use super::*;

    #[test]
    fn debug_hides_private_manager_content() {
        let marker = "testigo_privado";
        let choice = ManagerChoice {
            account_name: Some(marker.into()),
            choice: marker.into(),
            account_id: marker.into(),
            user_id: Some(marker.into()),
            vault_id: marker.into(),
            item_id: marker.into(),
            title: marker.into(),
        };
        let request = ManagerRequest::Link {
            choice: marker.into(),
            alias: marker.into(),
        };
        let reply = ManagerReply::Choices {
            items: vec![choice.clone()],
            skipped: 0,
        };
        let link = PasswordManagerLink {
            id: marker.into(),
            site: marker.into(),
            alias: marker.into(),
            created_at_ms: 0,
        };
        assert!(!format!("{choice:?} {request:?} {reply:?} {link:?}").contains(marker));
    }
}
