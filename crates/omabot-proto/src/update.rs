//! Extensión opcional del socket de clientes para la espera de `omabot actualizar`.

use crate::Reply;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Función del cable en el saludo, sin permisos de herramienta para bots.
pub const UPDATE_CAPABILITY: &str = "update_wait_v1";

/// Comprobar antes de preparar, también al reconectar.
pub fn require_update_support(hello: &Reply) -> Result<(), &'static str> {
    match hello {
        Reply::Hello { capabilities, .. }
            if capabilities.iter().any(|name| name == UPDATE_CAPABILITY) =>
        {
            Ok(())
        }
        Reply::Hello { .. } => {
            Err("Este daemon no admite la espera segura. Actualización detenida.")
        }
        _ => Err("No se recibió el saludo del daemon. Actualización detenida."),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAction {
    PrepareUpdate,
    /// Solo lectura. No libera la espera ni modifica los encargos.
    QueryUpdate,
    /// Libera únicamente la espera de esta operación.
    CancelUpdate,
}

/// Contenido de `req`. El cliente conserva el UUID entre peticiones con distintos `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest {
    #[serde(rename = "type")]
    pub action: UpdateAction,
    pub operation_id: Uuid,
}

impl UpdateRequest {
    /// Sin espera activa solo se puede preparar. Nunca sustituir una operación ajena.
    pub fn checked_action(self, active: Option<Uuid>) -> Result<UpdateAction, &'static str> {
        match active {
            Some(id) if id == self.operation_id => Ok(self.action),
            None if self.action == UpdateAction::PrepareUpdate => Ok(self.action),
            _ => Err("La operación no coincide con la espera activa."),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    Waiting,
    Ready,
    Cancelled,
}

/// Contenido de `reply` en caso de éxito. Los errores usan [`Reply::Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpdateReply {
    UpdateStatus {
        operation_id: Uuid,
        state: UpdateState,
    },
}

impl UpdateReply {
    /// Una respuesta atrasada de otra operación nunca habilita el reinicio.
    pub fn state_for(self, expected: Uuid) -> Result<UpdateState, &'static str> {
        let Self::UpdateStatus {
            operation_id,
            state,
        } = self;
        if operation_id != expected {
            return Err("La respuesta corresponde a otra actualización.");
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UpdateAction::*;
    use serde_json::json;

    const ID: Uuid = Uuid::from_u128(1);

    #[test]
    fn requests_round_trip_and_reject_foreign_operations() {
        for (action, name) in [
            (PrepareUpdate, "prepare_update"),
            (QueryUpdate, "query_update"),
            (CancelUpdate, "cancel_update"),
        ] {
            let request = UpdateRequest {
                action,
                operation_id: ID,
            };
            let wire = json!({"type": name, "operation_id": ID});
            assert_eq!(serde_json::to_value(request).unwrap(), wire);
            let decoded: UpdateRequest = serde_json::from_value(wire).unwrap();
            assert_eq!(decoded, request);
            assert!(request.checked_action(Some(Uuid::from_u128(2))).is_err());
            let allowed = request.checked_action(None).is_ok();
            assert_eq!(allowed, action == PrepareUpdate);
            assert_eq!(request.checked_action(Some(ID)), Ok(action));
        }
    }

    #[test]
    fn ready_only_applies_to_the_expected_operation() {
        let wire = json!({"type": "update_status", "operation_id": ID, "state": "ready"});
        let reply: UpdateReply = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(reply).unwrap(), wire);
        assert!(reply.state_for(Uuid::from_u128(2)).is_err());
        assert_eq!(reply.state_for(ID), Ok(UpdateState::Ready));
    }

    #[test]
    fn query_is_read_only() {
        let mut wire = json!({"type": "query_update", "operation_id": ID});
        let query: UpdateRequest = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(query.checked_action(Some(ID)), Ok(QueryUpdate));
        assert!(serde_json::from_value::<crate::Request>(wire.clone()).is_err());
        wire["cancel_tasks"] = json!(true);
        assert!(serde_json::from_value::<UpdateRequest>(wire).is_err());
    }

    #[test]
    fn support_requires_explicit_advertisement() {
        let mut wire = json!({"type": "hello", "protocol_version": 1, "daemon_version": "0.1"});
        let legacy = serde_json::from_value(wire.clone()).unwrap();
        let error = require_update_support(&legacy).unwrap_err();
        assert!(error.contains("espera segura"));
        wire["capabilities"] = json!([UPDATE_CAPABILITY]);
        let modern = serde_json::from_value(wire).unwrap();
        assert_eq!(require_update_support(&modern), Ok(()));
    }
}
