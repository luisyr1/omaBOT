//! PR listo y aprobación humana del merge, ligada al SHA de cabecera (#68, #82, #53).
//!
//! Ningún bot puede fusionar: no hay herramienta para ello y la concesión de permisos lo
//! prohíbe. La persona aprueba desde un cliente humano (la app o la CLI):
//!
//! - [`crate::Request::MergeReadiness`] → [`crate::Reply::MergeReadiness`]: cómo está el PR de
//!   una tarea ahora mismo (cabecera, CI, borrador, conflictos, cambios pedidos), si está listo
//!   para fusionar y, si no, por qué; la solicitud de merge vigente con el resumen del
//!   Coordinador, y el registro de aprobaciones.
//! - [`crate::Request::ApproveMerge`] → [`crate::Reply::MergeApproved`]: la persona aprueba el
//!   merge de **esa** cabecera. El daemon vuelve a leer el PR: si la cabecera ya no es la
//!   aprobada, si la CI no está en verde o si hay conflictos o cambios pedidos, se niega
//!   (`conflict`) y hay que volver a mirarlo. Si todo cuadra, fusiona con la credencial del
//!   complemento de forja, mandando el SHA para que la forja también se niegue si ha cambiado.
//!   Cada intento queda apuntado ([`MergeApproval`]).
//!
//! Cuando el PR de una tarea queda listo, el daemon abre una solicitud de merge ligada a su
//! cabecera ([`MergeRequest`]), pasa la tarea a `awaiting_merge` y avisa al Coordinador para que
//! resuma el PR a la persona. Un commit nuevo (o la CI en rojo, un conflicto…) la invalida.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{MessageId, TaskId};

pub type MergeApprovalId = Uuid;

/// Estado de la CI combinada de la cabecera del PR.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeCi {
    /// En verde.
    Success,
    /// En curso.
    Pending,
    /// En rojo.
    Failure,
    /// La forja no tiene checks para esa cabecera (no cuenta como verde).
    NoChecks,
    /// La forja no lo dice.
    Unknown,
}

impl MergeCi {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Pending => "pending",
            Self::Failure => "failure",
            Self::NoChecks => "no_checks",
            Self::Unknown => "unknown",
        }
    }

    /// Para la persona.
    pub fn label(self) -> &'static str {
        match self {
            Self::Success => "en verde",
            Self::Pending => "en curso",
            Self::Failure => "en rojo",
            Self::NoChecks => "sin checks",
            Self::Unknown => "desconocida",
        }
    }
}

/// Estado de una solicitud de merge.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeRequestState {
    /// Esperando a la persona.
    Open,
    /// La cabecera ha cambiado o el PR ha dejado de estar listo.
    Invalidated,
    /// La persona la aprobó y se fusionó (o la forja la puso en cola).
    Approved,
}

impl MergeRequestState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Invalidated => "invalidated",
            Self::Approved => "approved",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open" => Some(Self::Open),
            "invalidated" => Some(Self::Invalidated),
            "approved" => Some(Self::Approved),
            _ => None,
        }
    }
}

/// Solicitud de merge de una tarea, ligada a una cabecera de su PR (#53).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRequest {
    pub task_id: TaskId,
    pub pr_number: u64,
    pub head_sha: String,
    pub state: MergeRequestState,
    /// Respuesta del Coordinador al aviso de PR listo (su resumen para la persona), si la hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_message_id: Option<MessageId>,
    /// Texto de esa respuesta, si ya está escrita (solo en [`MergeReadiness`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Resultado de un intento de aprobación.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeOutcomeKind {
    /// La forja ha fusionado.
    Merged,
    /// La forja lo ha aceptado en su cola de merge.
    Queued,
    /// El daemon o la forja se han negado (cabecera movida, CI no verde, conflicto…).
    Refused,
    /// Ha fallado la llamada a la forja.
    Failed,
}

impl MergeOutcomeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merged => "merged",
            Self::Queued => "queued",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "merged" => Some(Self::Merged),
            "queued" => Some(Self::Queued),
            "refused" => Some(Self::Refused),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    /// ¿Ha llegado a la forja y la ha aceptado?
    pub fn is_success(self) -> bool {
        matches!(self, Self::Merged | Self::Queued)
    }
}

/// Registro de una aprobación de merge (auditoría): quién aprobó qué cabecera y qué pasó.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeApproval {
    pub id: MergeApprovalId,
    pub task_id: TaskId,
    /// `propietario/nombre`.
    pub repo: String,
    pub pr_number: u64,
    /// La cabecera que aprobó la persona (completa).
    pub head_sha: String,
    /// Cliente humano que la mandó (`omabot-desktop`, `omabot-cli`…), con su versión.
    pub approved_by: String,
    pub outcome: MergeOutcomeKind,
    /// Por qué se negó o falló (para la persona), redactado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub created_at_ms: i64,
}

/// Trabajos de CI de la cabecera por estado. Los omitidos no cuentan; los de estado
/// desconocido, solo en el total.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeJobs {
    pub total: u32,
    pub success: u32,
    pub pending: u32,
    pub failure: u32,
    /// Nombres de los controles omitidos; ausente si la forja no da el detalle completo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_names: Option<Vec<String>>,
    /// Si el listado se limitó; ausente si no se conoce el detalle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_names_truncated: Option<bool>,
}

/// Informe estructurado de pruebas para una cabecera concreta. Es informativo y nunca afecta a
/// `ready` ni a las reglas de aprobación.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestReport {
    pub head_sha: String,
    pub attempt: u32,
    pub state: TestRunState,
    pub passed: u32,
    pub failed: u32,
    pub omitted: u32,
    /// Ausente cuando el informe no permite contar las pruebas desconocidas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<u32>,
    /// Controles verdes cuyo detalle de pruebas no se publicó.
    #[serde(default)]
    pub unreported_jobs: Vec<String>,
    #[serde(default)]
    pub omitted_cases: Vec<OmittedCase>,
    #[serde(default)]
    pub artifacts: Vec<TestArtifact>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestRunState {
    Pending,
    Passed,
    Failed,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmittedCase {
    pub name: String,
    pub reason: String,
}

/// Metadatos de un artefacto. El protocolo no lleva URLs firmadas ni rutas privadas.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestArtifact {
    pub name: String,
    pub provenance: String,
    pub state: TestArtifactState,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestArtifactState {
    Available,
    Expired,
    Forbidden,
}

/// Qué dijo una revisión.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeReviewAction {
    Approve,
    RequestChanges,
    Comment,
}

/// La revisión que cuenta para la persona: los cambios pedidos vigentes, si los hay, o la más
/// relevante de esta versión; si no hay ninguna de esta versión, la última de una anterior.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeReview {
    /// Cuenta de la forja. Contenido externo: texto plano y corto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub action: MergeReviewAction,
    /// Commit revisado, si la forja lo dice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// ¿Es de la cabecera actual? Ausente si la forja no dice qué commit se revisó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<bool>,
}

/// Cómo está el PR de una tarea para fusionarlo (`merge_readiness`).
///
/// De `conflicts_known` a `limitations` son datos informativos: no cambian `ready` ni `blockers`, y van
/// ausentes si la forja no los da o su consulta falla.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeReadiness {
    pub task_id: TaskId,
    pub repo: String,
    pub pr_number: u64,
    pub pr_url: String,
    pub pr_title: String,
    /// Rama del PR y rama base.
    pub head: String,
    pub base: String,
    /// Cabecera actual del PR (completa). Es la que hay que mandar en `approve_merge`.
    pub head_sha: String,
    pub draft: bool,
    pub merged: bool,
    /// Abierto (ni fusionado ni cerrado).
    pub open: bool,
    pub ci: MergeCi,
    pub conflicts: bool,
    pub changes_requested: bool,
    /// Listo para fusionar: abierto, no borrador, CI en verde, sin conflictos ni cambios
    /// pedidos.
    pub ready: bool,
    /// Por qué no está listo (vacío si lo está), para la persona.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<String>,
    /// ¿Sabe la forja si hay conflictos? Con `false`, que `conflicts` sea falso no dice nada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflicts_known: Option<bool>,
    /// Trabajos de CI de la cabecera.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<MergeJobs>,
    /// Informe de pruebas de la cabecera consultada, si existe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_report: Option<TestReport>,
    /// Cuántas revisiones tiene el PR, de cualquier versión (0: nadie lo ha revisado).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<MergeReview>,
    /// ¿Va la rama por detrás de la base?
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<bool>,
    /// Cuántos commits de la base le faltan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind_by: Option<u32>,
    /// Cuántas limitaciones declara el apartado «Limitaciones» de la descripción del PR (0: dice
    /// que no hay). Ausente si no tiene ese apartado o está vacío.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limitations: Option<u32>,
    /// Solicitud de merge más reciente de la tarea (abierta o no).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<MergeRequest>,
    /// Aprobaciones de la tarea, de la más nueva a la más antigua.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<MergeApproval>,
}

/// Siete primeros caracteres de un SHA.
pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lo que manda un daemon anterior a los datos informativos (#537).
    const OLD: &str = r#"{"task_id":"00000000-0000-0000-0000-000000000000",
        "repo":"equipo/proyecto","pr_number":7,"pr_url":"https://forja.example/pulls/7",
        "pr_title":"Saludo","head":"bot/saludo","base":"main","head_sha":"abcdef0123",
        "draft":false,"merged":false,"open":true,"ci":"success","conflicts":false,
        "changes_requested":false,"ready":true}"#;

    #[test]
    fn readiness_from_an_old_daemon_has_no_extra_data() {
        let r: MergeReadiness = serde_json::from_str(OLD).unwrap();
        assert!(r.ready);
        assert_eq!(
            (
                r.jobs.clone(),
                r.review_count,
                r.behind,
                r.behind_by,
                r.limitations
            ),
            (None, None, None, None, None)
        );
        assert!(r.review.is_none() && r.conflicts_known.is_none());
        // Ausente, no nulo: un cliente anterior recibe justo lo que conocía.
        let old: serde_json::Value = serde_json::from_str(OLD).unwrap();
        assert_eq!(serde_json::to_value(&r).unwrap(), old);
    }

    #[test]
    fn readiness_for_an_old_client_only_adds_fields() {
        let mut r: MergeReadiness = serde_json::from_str(OLD).unwrap();
        r.jobs = Some(MergeJobs {
            total: 3,
            success: 2,
            pending: 1,
            failure: 0,
            skipped_names: None,
            skipped_names_truncated: None,
        });
        r.conflicts_known = Some(false);
        r.review_count = Some(1);
        r.review = Some(MergeReview {
            author: Some("revisor".into()),
            action: MergeReviewAction::RequestChanges,
            head_sha: Some("abcdef0123".into()),
            current: Some(true),
        });
        (r.behind, r.behind_by, r.limitations) = (Some(true), Some(2), Some(0));
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["review"]["action"], "request_changes");
        let old: serde_json::Value = serde_json::from_str(OLD).unwrap();
        for (key, value) in old.as_object().unwrap() {
            assert_eq!(&json[key], value, "{key}");
        }
        assert_eq!(serde_json::from_value::<MergeReadiness>(json).unwrap(), r);
    }

    #[test]
    fn states_round_trip() {
        for s in [
            MergeRequestState::Open,
            MergeRequestState::Invalidated,
            MergeRequestState::Approved,
        ] {
            assert_eq!(MergeRequestState::parse(s.as_str()), Some(s));
            assert_eq!(
                serde_json::to_string(&s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
        }
        for o in [
            MergeOutcomeKind::Merged,
            MergeOutcomeKind::Queued,
            MergeOutcomeKind::Refused,
            MergeOutcomeKind::Failed,
        ] {
            assert_eq!(MergeOutcomeKind::parse(o.as_str()), Some(o));
        }
        assert!(MergeOutcomeKind::Queued.is_success());
        assert!(!MergeOutcomeKind::Refused.is_success());
        assert_eq!(
            serde_json::to_string(&MergeCi::NoChecks).unwrap(),
            "\"no_checks\""
        );
        assert_eq!(short_sha("abcdef0123"), "abcdef0");
        assert_eq!(short_sha("abc"), "abc");
    }

    #[test]
    fn jobs_accepts_old_payloads_without_skip_details() {
        let jobs: MergeJobs =
            serde_json::from_str(r#"{"total":5,"success":5,"pending":0,"failure":0}"#).unwrap();
        assert_eq!(jobs.skipped_names, None);
        assert_eq!(jobs.skipped_names_truncated, None);
        let json = serde_json::to_value(jobs).unwrap();
        assert!(json.get("skipped_names").is_none());
        assert!(json.get("skipped_names_truncated").is_none());
    }
}
