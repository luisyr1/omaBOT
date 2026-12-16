//! Recibos de auditoría v1. El orden de campos de `ReceiptContent` forma parte del formato.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const RECEIPT_PAGE_SIZE: usize = 100;
pub const RECEIPT_GENESIS: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// SHA-256 v1 sobre el dominio, enlace hexadecimal y JSON canónico en UTF-8.
pub fn receipt_hash(previous: &str, canonical_content: &str) -> String {
    let mut sha = Sha256::new();
    sha.update(b"omabot-receipt-v1\n");
    sha.update(previous.as_bytes());
    sha.update(b"\n");
    sha.update(canonical_content.as_bytes());
    format!("{:x}", sha.finalize())
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptActor {
    #[serde(rename = "humano")]
    Human,
    Bot,
    #[serde(rename = "cliente")]
    Client,
    Daemon,
}

/// Solo etiquetas definidas por el daemon, identificadores internos y número de PR.
/// No admite cuerpos, argumentos, destinos externos ni salidas.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptContent {
    pub seq: i64,
    pub at_ms: i64,
    pub action: String,
    pub outcome: String,
    pub operation: Option<String>,
    pub bot_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub reference: Option<Uuid>,
    pub pr_number: Option<u64>,
    // Omitirlo en recibos anteriores evita cambiar su JSON canónico y su hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ReceiptActor>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub content: ReceiptContent,
    pub previous_hash: String,
    pub hash: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptHead {
    pub seq: i64,
    pub hash: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptVerification {
    pub head: ReceiptHead,
    pub checked: i64,
    pub problem: Option<String>,
}
