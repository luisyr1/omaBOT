//! Resumen acotado de decisiones de aprobación por día local.

use serde::{Deserialize, Serialize};

/// Aprobaciones registradas durante un día local.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyApprovalStats {
    /// Día local en formato `AAAA-MM-DD`.
    pub date: String,
    /// `false` indica un día anterior al inicio del registro, no un día con cero peticiones.
    pub has_data: bool,
    /// Consta al menos un apunte perdido en ese día de apertura.
    pub incomplete: bool,
    /// Peticiones enseñadas a la persona, incluso si respondió Coordi o se escalaron.
    pub human_received: u64,
    pub human_allowed: u64,
    pub human_denied: u64,
    pub human_coordinator_allowed: u64,
    pub human_coordinator_denied: u64,
    pub human_expired: u64,
    pub human_pending: u64,
    /// Peticiones enseñadas solo a Coordi.
    pub coordinator_received: u64,
    pub coordinator_allowed: u64,
    pub coordinator_denied: u64,
    pub coordinator_expired: u64,
    pub coordinator_pending: u64,
    /// Decisiones tomadas sin enseñar la petición a nadie.
    pub automatic_allowed: u64,
    pub automatic_denied: u64,
}
