//! Biblioteca de ficheros y enlaces de un bot, para clientes locales.

use serde::{Deserialize, Serialize};

use crate::{AttachmentId, MessageId};

/// Referencia que el daemon resuelve en el ámbito del bot, nunca una ruta libre del cliente.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum LibraryFileRef {
    Workspace { path: String },
    Workdir { path: String },
    Attachment { id: AttachmentId },
    MessagePath { message_id: MessageId, path: String },
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFile {
    pub file: LibraryFileRef,
    pub name: String,
    pub size: u64,
    pub message_id: Option<MessageId>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryLink {
    pub url: String,
    pub message_id: MessageId,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotLibrary {
    pub files: Vec<LibraryFile>,
    pub links: Vec<LibraryLink>,
    /// El índice alcanzó un tope de recorrido o de resultados.
    pub limited: bool,
}
