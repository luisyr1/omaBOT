//! Negociación del cable. Estas capacidades no conceden permisos a los bots.

use crate::PROTOCOL_VERSION;

pub const MIN_SUPPORTED_PROTOCOL_VERSION: u32 = 1;
/// Los clientes propios todavía no requieren nada posterior a v1.
pub const CLIENT_PROTOCOL_VERSION: u32 = 1;

pub const CAP_LAST_BOT_MESSAGE: &str = "last_bot_message";

pub const CAP_UTILITY_MODELS: &str = "utility_models";
pub const CAP_TASK_GRANTS: &str = "task_grants";
pub const CAP_CREATE_INITIAL_TEAM: &str = "create_initial_team";

/// Proponer un bot a partir de una frase (`draft_bot`, #1605).
pub const CAP_BOT_DRAFT: &str = "bot_draft";

/// `expected_updated_at_ms` al cambiar, borrar o ejecutar una rutina (#647). Un daemon que no
/// la anuncia ignora el campo y actúa sin comprobar nada.
pub const CAP_ROUTINE_EXPECTED_VERSION: &str = "routine_expected_version";

/// Nombres estables en el cable. Los clientes pueden ignorar nombres nuevos.
pub const PROTOCOL_CAPABILITIES: &[&str] = &[
    "cancel",
    "events_after",
    "approvals",
    "orient_turn",
    "send_queued_now",
    CAP_LAST_BOT_MESSAGE,
    CAP_UTILITY_MODELS,
    CAP_TASK_GRANTS,
    "set_routine_enabled",
    CAP_ROUTINE_EXPECTED_VERSION,
    CAP_CREATE_INITIAL_TEAM,
    CAP_BOT_DRAFT,
];

pub fn supports_protocol(version: u32) -> bool {
    (MIN_SUPPORTED_PROTOCOL_VERSION..=PROTOCOL_VERSION).contains(&version)
}
