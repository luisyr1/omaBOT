//! Worktrees de las tareas (#312): qué hay en `<datos>/worktrees` y su limpieza.
//!
//! - [`crate::Request::ListWorktrees`] → [`crate::Reply::Worktrees`]: un [`WorktreeInfo`] por
//!   directorio, con su tarea (si la hay), rama, tamaño, cambios sin confirmar, commits sin
//!   empujar y última actividad.
//! - [`crate::Request::PruneWorktrees`] → [`crate::Reply::WorktreesPruned`]: qué se borra, qué
//!   se archiva y qué se conserva según la política. Por defecto es un simulacro (`dry_run`).

use serde::{Deserialize, Serialize};

use crate::{BotId, TaskId, TaskState};

/// Un worktree de `<datos>/worktrees`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: String,
    /// La tarea dueña (el nombre del directorio). Falta si el directorio no es de ninguna
    /// tarea conocida (huérfano).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_state: Option<TaskState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Rama actual; falta si no es un worktree de git o tiene el `HEAD` suelto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Tamaño aparente (las cachés clonadas con reflink cuentan entero aunque compartan
    /// bloques con el repositorio origen).
    pub size_bytes: u64,
    /// Ficheros con cambios sin confirmar (incluidos los nuevos no ignorados).
    pub dirty: u32,
    /// Commits de la rama que no están en ninguna otra rama, remota ni etiqueta.
    pub unpushed: u32,
    /// Última actividad: el cambio más reciente de la tarea o, sin tarea, del índice de git
    /// del worktree.
    pub last_activity_ms: i64,
    /// Qué haría la limpieza con la política actual (`keep`, `remove` o `archive`) y por qué.
    pub prune: PruneKind,
    pub prune_reason: String,
}

/// Decisión de la limpieza sobre un worktree.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PruneKind {
    /// Se conserva (tarea activa, aún dentro de plazo o no es un worktree de git).
    Keep,
    /// Se borra: no tiene nada que se pierda.
    Remove,
    /// Se archivan sus cambios sin confirmar (un parche en `<datos>/worktree-archive`) y se
    /// borra. Los commits sin empujar se quedan en su rama, que no se borra.
    Archive,
}

impl PruneKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Remove => "remove",
            Self::Archive => "archive",
        }
    }
}

/// Lo que la limpieza ha hecho (o haría, en simulacro) con un worktree.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneAction {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub action: PruneKind,
    pub reason: String,
    pub size_bytes: u64,
    /// Parche con los cambios sin confirmar archivados.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_path: Option<String>,
    /// La rama se conserva porque tiene commits que no están en otro sitio.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub branch_kept: bool,
    /// Falló al aplicarse (solo sin `dry_run`): el worktree sigue ahí.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        let a = PruneAction {
            path: "/datos/worktrees/x".into(),
            task_id: None,
            branch: Some("bot/x".into()),
            action: PruneKind::Archive,
            reason: "fallida hace 20 días".into(),
            size_bytes: 10,
            archive_path: None,
            branch_kept: false,
            error: None,
        };
        let s = serde_json::to_string(&a).unwrap();
        assert_eq!(
            s,
            r#"{"path":"/datos/worktrees/x","branch":"bot/x","action":"archive","reason":"fallida hace 20 días","size_bytes":10}"#
        );
        assert_eq!(serde_json::from_str::<PruneAction>(&s).unwrap(), a);
    }
}
