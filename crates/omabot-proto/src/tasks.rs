//! Tareas: el estado persistente del flujo issue → worktree → PR → revisión → merge humano.
//!
//! Las transiciones se validan en [`TaskState::check_transition`], una función pura: el daemon
//! la llama para los cambios ordinarios. Retomar una fallida con PR (#476) es una
//! operación aparte con validación en la forja.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::BotId;

/// Capacidad de cliente: la asignación desde escritorio está disponible en Linux.
pub const ASSIGN_UNASSIGNED_TASK_CAPABILITY: &str = "assign_unassigned_task";

pub type TaskId = Uuid;

/// Estado de una tarea. En el cable va en `snake_case` (`pending`, `pr_open`…).
///
/// | Estado | En castellano |
/// |---|---|
/// | `pending` | pendiente |
/// | `assigned` | asignada |
/// | `in_progress` | en curso |
/// | `pr_open` | PR abierto |
/// | `in_review` | en revisión |
/// | `changes_requested` | cambios pedidos |
/// | `awaiting_merge` | esperando merge (humano) |
/// | `stopped` | parada (la persona paró su turno; se puede retomar, #358) |
/// | `merged` | fusionada |
/// | `cancelled` | cancelada |
/// | `failed` | fallida |
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Assigned,
    InProgress,
    PrOpen,
    InReview,
    ChangesRequested,
    AwaitingMerge,
    /// Parada: la persona paró el turno que la movía (#358). El worktree y la rama siguen
    /// como estaban y se puede retomar (`resume_task`). No es un fallo.
    Stopped,
    Merged,
    Cancelled,
    Failed,
}

impl TaskState {
    pub const ALL: [TaskState; 11] = [
        TaskState::Pending,
        TaskState::Assigned,
        TaskState::InProgress,
        TaskState::PrOpen,
        TaskState::InReview,
        TaskState::ChangesRequested,
        TaskState::AwaitingMerge,
        TaskState::Stopped,
        TaskState::Merged,
        TaskState::Cancelled,
        TaskState::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Pending => "pending",
            TaskState::Assigned => "assigned",
            TaskState::InProgress => "in_progress",
            TaskState::PrOpen => "pr_open",
            TaskState::InReview => "in_review",
            TaskState::ChangesRequested => "changes_requested",
            TaskState::AwaitingMerge => "awaiting_merge",
            TaskState::Stopped => "stopped",
            TaskState::Merged => "merged",
            TaskState::Cancelled => "cancelled",
            TaskState::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            TaskState::Pending => "pendiente",
            TaskState::Assigned => "asignada",
            TaskState::InProgress => "en curso",
            TaskState::PrOpen => "PR abierto",
            TaskState::InReview => "en revisión",
            TaskState::ChangesRequested => "cambios pedidos",
            TaskState::AwaitingMerge => "esperando merge",
            TaskState::Stopped => "parada",
            TaskState::Merged => "fusionada",
            TaskState::Cancelled => "cancelada",
            TaskState::Failed => "fallida",
        }
    }

    /// Estados finales: de ellos no se sale.
    pub fn is_terminal(self) -> bool {
        matches!(self, TaskState::Merged | TaskState::Cancelled)
    }

    /// Estados a los que se puede pasar desde `self`.
    ///
    /// - Cualquier estado no final puede acabar en `cancelled` o `failed`.
    /// - `failed` puede volver a `pending` (reintento).
    /// - Lo que está en manos de un bot (`assigned`, `in_progress`, `changes_requested`) puede
    ///   quedar `stopped` si la persona para su turno; de ahí se retoma (`in_progress`), se
    ///   devuelve a la cola (`assigned`, `pending`) o se cierra.
    /// - `merged` solo se alcanza con un PR abierto: la fusión la hace siempre una persona,
    ///   y la tarea solo lo refleja.
    pub fn next_states(self) -> &'static [TaskState] {
        use TaskState::*;
        match self {
            Pending => &[Assigned, InProgress, Cancelled, Failed],
            Assigned => &[Pending, InProgress, Stopped, Cancelled, Failed],
            InProgress => &[Assigned, PrOpen, Stopped, Cancelled, Failed],
            PrOpen => &[
                InReview,
                ChangesRequested,
                AwaitingMerge,
                Merged,
                Cancelled,
                Failed,
            ],
            InReview => &[ChangesRequested, AwaitingMerge, Merged, Cancelled, Failed],
            ChangesRequested => &[InProgress, InReview, Stopped, Cancelled, Failed],
            Stopped => &[InProgress, Assigned, Pending, Cancelled, Failed],
            AwaitingMerge => &[ChangesRequested, InReview, Merged, Cancelled, Failed],
            Failed => &[Pending, Cancelled],
            Merged | Cancelled => &[],
        }
    }

    /// Valida el paso de `self` a `next`. Quedarse en el mismo estado no es una transición.
    pub fn check_transition(self, next: TaskState) -> Result<(), String> {
        if self == next {
            return Err(format!("la tarea ya está {}", self.label()));
        }
        if self.next_states().contains(&next) {
            return Ok(());
        }
        if self.is_terminal() {
            return Err(format!(
                "la tarea está {} y ya no puede cambiar de estado",
                self.label()
            ));
        }
        Err(format!(
            "no se puede pasar de «{}» a «{}» (desde {} se puede ir a: {})",
            self.as_str(),
            next.as_str(),
            self.label(),
            self.next_states()
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

/// Una tarea del equipo, enlazada (o no) a una issue y a un PR de la forja.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub state: TaskState,
    /// Repositorio, `propietario/nombre`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Bot que la creó (`None`: una persona o el propio daemon).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_bot_id: Option<BotId>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// El control local espera hueco o recursos (#456). No se guarda con la tarea.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for_check: Option<bool>,
    /// Última nota de progreso (#363): la deja un bot con `task_note` sin lanzar turnos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<TaskNote>,
}

/// Nota de progreso de una tarea (#363): en qué está, en una frase o dos. No despierta a
/// nadie; la tarjeta de la tarea la muestra y queda en su línea de tiempo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskNote {
    /// Texto (redactado y recortado por el daemon).
    pub text: String,
    /// Bot que la dejó (`None`: la persona).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub at_ms: i64,
}

/// Paso del plan de un turno (#363), como lo lleva el motor (el `TodoWrite` de Claude Code).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub status: PlanStepStatus,
}

/// Estado de un paso del plan. En el cable, `pending`, `in_progress` o `completed`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    #[default]
    Pending,
    InProgress,
    Completed,
}

impl PlanStepStatus {
    /// Lee el estado que da el motor; lo desconocido, pendiente.
    pub fn parse(s: &str) -> Self {
        match s {
            "in_progress" | "inProgress" => Self::InProgress,
            "completed" | "done" => Self::Completed,
            _ => Self::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskState::*;

    #[test]
    fn wire_names_roundtrip() {
        for s in TaskState::ALL {
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(json, format!("\"{}\"", s.as_str()));
            assert_eq!(TaskState::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::from_str::<TaskState>(&json).unwrap(), s);
        }
        assert_eq!(TaskState::parse("pendiente"), None);
    }

    #[test]
    fn happy_path_is_valid() {
        let path = [
            Pending,
            Assigned,
            InProgress,
            PrOpen,
            InReview,
            ChangesRequested,
            InProgress,
            PrOpen,
            InReview,
            AwaitingMerge,
            Merged,
        ];
        for w in path.windows(2) {
            assert_eq!(
                w[0].check_transition(w[1]),
                Ok(()),
                "{:?} → {:?}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn valid_side_transitions() {
        for (from, to) in [
            (Pending, InProgress),
            (Assigned, Pending),
            (InProgress, Assigned),
            (PrOpen, AwaitingMerge),
            (PrOpen, Merged),
            (ChangesRequested, InReview),
            (AwaitingMerge, ChangesRequested),
            (Failed, Pending),
            (InProgress, Stopped),
            (ChangesRequested, Stopped),
            (Stopped, InProgress),
            (Stopped, Assigned),
        ] {
            assert_eq!(from.check_transition(to), Ok(()), "{from:?} → {to:?}");
        }
        // Todo estado no final se puede cancelar o dar por fallido.
        for s in TaskState::ALL.into_iter().filter(|s| !s.is_terminal()) {
            assert!(s.check_transition(Cancelled).is_ok() || s == Cancelled);
            if s != Failed {
                assert!(s.check_transition(Failed).is_ok(), "{s:?} → failed");
            }
        }
    }

    #[test]
    fn invalid_transitions() {
        for (from, to) in [
            // Saltarse pasos.
            (Pending, PrOpen),
            (Pending, Merged),
            (Assigned, AwaitingMerge),
            (InProgress, Merged),
            (ChangesRequested, Merged),
            // Volver atrás sin sentido.
            (PrOpen, Pending),
            (InReview, Assigned),
            // Reintento solo desde `failed`, y nunca directo a otro sitio.
            (Failed, InProgress),
            (Failed, Merged),
            // Parar es de lo que está en manos de un bot, y parada no tiene PR que fusionar.
            (Pending, Stopped),
            (PrOpen, Stopped),
            (Stopped, Merged),
        ] {
            assert!(from.check_transition(to).is_err(), "{from:?} → {to:?}");
        }
        // Mismo estado.
        let e = InProgress.check_transition(InProgress).unwrap_err();
        assert!(e.contains("ya está en curso"), "{e}");
        // Los finales no se mueven.
        for to in TaskState::ALL {
            let e = Merged.check_transition(to).unwrap_err();
            assert!(e.contains("fusionada"), "{e}");
            assert!(Cancelled.check_transition(to).is_err());
        }
        let e = Pending.check_transition(Merged).unwrap_err();
        assert!(e.contains("assigned, in_progress"), "{e}");
    }

    #[test]
    fn every_state_reaches_a_terminal_one() {
        // Ningún estado no final queda atrapado: desde todos se llega a `cancelled`.
        for s in TaskState::ALL {
            assert!(
                s.is_terminal() || s.next_states().contains(&Cancelled),
                "{s:?}"
            );
        }
    }

    #[test]
    fn old_and_minimal_tasks_parse() {
        let t: Task = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","title":"x","state":"pr_open","created_at_ms":1,"updated_at_ms":2}"#,
        )
        .unwrap();
        assert_eq!(t.state, PrOpen);
        assert!(t.repo.is_none() && t.pr_number.is_none());
    }
}
