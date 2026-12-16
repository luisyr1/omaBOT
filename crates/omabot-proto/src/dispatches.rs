//! Despacho supervisado (#310): cada intento de una tarea en un bot trabajador.
//!
//! El Coordinador encarga una tarea con `bot_send {task_id}` y eso abre un intento
//! ([`Dispatch`]): tarea, bot, número de intento, cuándo empezó y acabó, cómo acabó y el informe
//! final del trabajador. El trabajador lo cierra **una vez** con `task_report` (`done`,
//! `blocked` o `failed`). Si termina un turno sin informar, el daemon se lo recuerda una vez; si
//! tampoco informa, el intento queda `missing`. Los fallos seguidos (`failed` y `missing`)
//! cuentan para el cortacircuitos de la tarea (`OMABOT_DISPATCH_MAX_ATTEMPTS`).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{BotId, MessageId, TaskId};

pub type DispatchId = Uuid;

/// Fallos seguidos que se consienten por tarea antes de darla por `failed` (por defecto).
pub const DEFAULT_DISPATCH_MAX_ATTEMPTS: u32 = 3;

/// Estado de un intento. En el cable va en `snake_case`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchState {
    /// Abierto: el trabajador está en ello y aún no ha informado.
    Running,
    /// El trabajador informa de que ha terminado.
    Done,
    /// El trabajador informa de que necesita una decisión para seguir.
    Blocked,
    /// El trabajador informa de que no ha podido terminarlo.
    Failed,
    /// Terminó sin informar, ni tras el recordatorio (o su turno falló).
    Missing,
    /// Se cerró sin informe por otra causa: la tarea se cerró, se reasignó o se canceló el
    /// turno.
    Cancelled,
}

impl DispatchState {
    pub const ALL: [DispatchState; 6] = [
        DispatchState::Running,
        DispatchState::Done,
        DispatchState::Blocked,
        DispatchState::Failed,
        DispatchState::Missing,
        DispatchState::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DispatchState::Running => "running",
            DispatchState::Done => "done",
            DispatchState::Blocked => "blocked",
            DispatchState::Failed => "failed",
            DispatchState::Missing => "missing",
            DispatchState::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.as_str() == s)
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            DispatchState::Running => "en curso",
            DispatchState::Done => "terminado",
            DispatchState::Blocked => "bloqueado",
            DispatchState::Failed => "fallido",
            DispatchState::Missing => "sin informe",
            DispatchState::Cancelled => "cancelado",
        }
    }

    pub fn is_open(self) -> bool {
        self == DispatchState::Running
    }

    /// ¿Cuenta como fallo para el cortacircuitos?
    pub fn is_failure(self) -> bool {
        matches!(self, DispatchState::Failed | DispatchState::Missing)
    }
}

/// Lo que el trabajador puede decir en `task_report`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    Done,
    Blocked,
    Failed,
}

impl From<ReportStatus> for DispatchState {
    fn from(s: ReportStatus) -> Self {
        match s {
            ReportStatus::Done => DispatchState::Done,
            ReportStatus::Blocked => DispatchState::Blocked,
            ReportStatus::Failed => DispatchState::Failed,
        }
    }
}

/// Qué se encarga en un intento.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchKind {
    /// El trabajo de la tarea, en su bot asignado.
    #[default]
    Work,
    /// La revisión del PR de la tarea, en un bot revisor distinto del autor (#51). No cuenta
    /// para el cortacircuitos ni cierra el intento de trabajo de la tarea.
    Review,
}

impl DispatchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DispatchKind::Work => "work",
            DispatchKind::Review => "review",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [DispatchKind::Work, DispatchKind::Review]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

fn is_work(k: &DispatchKind) -> bool {
    *k == DispatchKind::Work
}

/// Un intento de una tarea en un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dispatch {
    pub id: DispatchId,
    pub task_id: TaskId,
    /// Bot trabajador.
    pub bot_id: BotId,
    /// Bot que lo encargó (el Coordinador), si sigue habiéndolo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_by: Option<BotId>,
    /// Número de intento dentro de la tarea, desde 1.
    pub attempt: u32,
    /// Trabajo o revisión (los clientes antiguos no lo mandan: trabajo).
    #[serde(default, skip_serializing_if = "is_work")]
    pub kind: DispatchKind,
    pub state: DispatchState,
    /// Resumen del informe final (o por qué se cerró sin informe). Redactado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Lo que el trabajador propone hacer después, si lo dice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Turno del trabajador con el que empezó (el que lanzó `bot_send`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<MessageId>,
    /// Ya se le ha recordado que informe (solo se recuerda una vez).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reminded: bool,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    /// JSON Schema (subconjunto, ver `docs/nucleo.md`) que el Coordinador exige al informe
    /// (#364): `task_report` tiene que traer un `result` que lo cumpla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_schema: Option<serde_json::Value>,
    /// Resultado estructurado del informe (`task_report` con `result`), si lo trajo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Errores del último `result` que no cumplía el esquema. Mientras el intento está
    /// abierto, el informe se rechazó una vez y toca corregirlo; en un intento cerrado, se
    /// aceptó sin cumplirlo (tras el turno de corrección).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schema_errors: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_roundtrip() {
        for s in DispatchState::ALL {
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(json, format!("\"{}\"", s.as_str()));
            assert_eq!(DispatchState::parse(s.as_str()), Some(s));
        }
        assert_eq!(DispatchState::parse("lost"), None);
        assert!(DispatchState::Running.is_open());
        assert!(DispatchState::Missing.is_failure() && DispatchState::Failed.is_failure());
        assert!(!DispatchState::Blocked.is_failure() && !DispatchState::Done.is_failure());
        let r: ReportStatus = serde_json::from_str("\"blocked\"").unwrap();
        assert_eq!(DispatchState::from(r), DispatchState::Blocked);
    }

    #[test]
    fn optional_fields_are_omitted() {
        let d = Dispatch {
            id: Uuid::nil(),
            task_id: Uuid::nil(),
            bot_id: Uuid::nil(),
            dispatched_by: None,
            attempt: 1,
            kind: DispatchKind::Work,
            state: DispatchState::Running,
            summary: None,
            next: None,
            turn_id: None,
            reminded: false,
            started_at_ms: 5,
            ended_at_ms: None,
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        let s = serde_json::to_string(&d).unwrap();
        assert!(!s.contains("summary") && !s.contains("reminded"), "{s}");
        // Sin `kind`: trabajo (lo que mandaban los clientes de antes).
        assert!(!s.contains("kind"), "{s}");
        let back: Dispatch = serde_json::from_str(&s).unwrap();
        assert_eq!(back.kind, DispatchKind::Work);
        let review = Dispatch {
            kind: DispatchKind::Review,
            ..d.clone()
        };
        let r = serde_json::to_string(&review).unwrap();
        assert!(r.contains(r#""kind":"review""#), "{r}");
        assert_eq!(serde_json::from_str::<Dispatch>(&r).unwrap(), review);
        assert_eq!(DispatchKind::parse("review"), Some(DispatchKind::Review));
        assert_eq!(DispatchKind::parse("otra"), None);
        assert_eq!(serde_json::from_str::<Dispatch>(&s).unwrap(), d);
    }
}
