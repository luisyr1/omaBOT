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
pub const CAP_BOT_EDIT: &str = "bot_edit";
/// Bots diseñados en un chat (`list_bot_designs`, `create_designed_bot`, #1771).
pub const CAP_BOT_DESIGNS: &str = "bot_designs";
/// Guardado de ficha condicionado a la configuración que vio el cliente.
pub const CAP_BOT_UPDATE_CHECKED: &str = "bot_update_checked";
/// Guardado coordinado de ficha y archivos de identidad.
pub const CAP_BOT_UPDATE_COMPOSITE: &str = "bot_update_composite";

/// `expected_updated_at_ms` al cambiar, borrar o ejecutar una rutina (#647). Un daemon que no
/// la anuncia ignora el campo y actúa sin comprobar nada.
pub const CAP_ROUTINE_EXPECTED_VERSION: &str = "routine_expected_version";

/// Pedir a un bot que cambie una tarea de su bandeja de trabajo (`work_inbox_ask`, #1777).
pub const CAP_WORK_INBOX_ASK: &str = "work_inbox_ask";

/// Asignar desde la app una tarea pendiente sin bot a un bot programador.
pub const CAP_ASSIGN_UNASSIGNED_TASK: &str = "assign_unassigned_task";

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
    CAP_BOT_EDIT,
    CAP_BOT_UPDATE_CHECKED,
    CAP_BOT_UPDATE_COMPOSITE,
    CAP_WORK_INBOX_ASK,
    CAP_BOT_DESIGNS,
];

pub fn supports_protocol(version: u32) -> bool {
    (MIN_SUPPORTED_PROTOCOL_VERSION..=PROTOCOL_VERSION).contains(&version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_assignment_is_not_a_global_protocol_capability() {
        assert!(!PROTOCOL_CAPABILITIES.contains(&CAP_ASSIGN_UNASSIGNED_TASK));
    }
}
