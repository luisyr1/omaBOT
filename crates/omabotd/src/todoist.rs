//! Contrato local para modelar tareas Todoist antes de integrar un servicio real.
//!
//! `MemoryTodoist` es un doble determinista: no usa red, cuentas ni credenciales.
//!
//! La selección se construye dentro del crate y la aprobación del borrador solo la
//! puede emitir código de confianza del crate. El contrato sigue siendo un doble local;
//! no implementa autenticación ni una política de permisos por usuario. El doble
//! tampoco revalida concesiones ni su ámbito por instancia en cada operación: esa
//! garantía queda pendiente de un rediseño separado.
//!
//! Un consumidor externo no puede construir una selección:
//!
//! ```compile_fail
//! use omabotd::todoist::ProjectSelection;
//! let _ = ProjectSelection::new(["proyecto"]);
//! ```
//!
//! Tampoco puede autoemitir una aprobación:
//!
//! ```compile_fail
//! use omabotd::todoist::{CreateAuthorization, TaskDraft};
//! fn approve(draft: &TaskDraft) {
//!     let _ = CreateAuthorization::approve(draft, true);
//! }
//! ```
//!
//! Tampoco puede construir la autorización opaca:
//!
//! ```compile_fail
//! use omabotd::todoist::CreateAuthorization;
//! let _ = CreateAuthorization { draft: todo!() };
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Clone, Eq, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub shared_with: Vec<String>,
}
impl fmt::Debug for Project {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Project([oculto])")
    }
}

/// Ámbito elegido explícitamente para enumerar proyectos y crear tareas.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ProjectSelection {
    ids: BTreeSet<String>,
}

impl ProjectSelection {
    #[cfg(test)]
    pub(crate) fn new(ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            ids: ids.into_iter().map(Into::into).collect(),
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }
}

impl fmt::Debug for ProjectSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProjectSelection([oculta])")
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct SourceKey {
    pub origin: String,
    pub remote_id: String,
}
impl fmt::Debug for SourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SourceKey([oculta])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Due {
    /// Texto semántico original (fecha o fecha y hora), sin normalizarlo ni perder precisión.
    pub value: String,
    pub time_zone: Option<String>,
    /// Sintaxis de recurrencia que el adaptador tendría que poder reproducir.
    pub recurrence: Option<String>,
    pub recurrence_reproducible: bool,
}
impl fmt::Debug for Due {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Due([oculta])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct TaskDraft {
    pub source: SourceKey,
    pub title: String,
    pub project_id: String,
    pub due: Option<Due>,
}
impl fmt::Debug for TaskDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TaskDraft([oculta])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Active,
    Completed,
    Unknown,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Task {
    pub id: String,
    pub draft: TaskDraft,
    pub state: TaskState,
}
impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Task([oculta])")
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions {
    pub read: bool,
    pub create: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftState {
    Ready,
    PendingUnreproducibleRecurrence,
}

#[derive(Clone, Eq, PartialEq)]
pub enum TodoistError {
    ReadDenied,
    CreateDenied,
    ProjectRequired,
    UnknownProject(String),
    ProjectNotSelected(String),
    RecurrencePending,
    MissingAuthorization,
    ResponseLost,
}
impl fmt::Debug for TodoistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TodoistError([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct CreateAuthorization {
    draft: TaskDraft,
}

impl CreateAuthorization {
    /// Autoriza solo tras una decisión explícita, ligada al borrador íntegro aprobado.
    #[cfg(test)]
    pub(crate) fn approve(draft: &TaskDraft, explicit: bool) -> Option<Self> {
        explicit.then(|| Self {
            draft: draft.clone(),
        })
    }
}
impl fmt::Debug for CreateAuthorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CreateAuthorization([oculta])")
    }
}

/// Los permisos de lectura y creación son independientes.
pub trait TodoistStore {
    fn projects(&self, selection: &ProjectSelection) -> Result<Vec<Project>, TodoistError>;
    fn find(&self, source: &SourceKey) -> Result<Option<Task>, TodoistError>;
    fn create(
        &mut self,
        draft: TaskDraft,
        authorization: &CreateAuthorization,
        selection: &ProjectSelection,
    ) -> Result<Task, TodoistError>;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CreateFault {
    #[default]
    None,
    LoseResponseAfterCommit,
}

/// Estado completamente sintético. Repetir un origen+id remoto devuelve la misma tarea.
#[derive(Default)]
pub struct MemoryTodoist {
    projects: BTreeMap<String, Project>,
    tasks: BTreeMap<SourceKey, Task>,
    permissions: Permissions,
    fault: CreateFault,
    next_id: u64,
}

impl fmt::Debug for MemoryTodoist {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryTodoist([oculto])")
    }
}

impl MemoryTodoist {
    pub fn new(projects: impl IntoIterator<Item = Project>, permissions: Permissions) -> Self {
        Self {
            projects: projects.into_iter().map(|p| (p.id.clone(), p)).collect(),
            permissions,
            ..Self::default()
        }
    }

    pub fn set_fault(&mut self, fault: CreateFault) {
        self.fault = fault;
    }

    pub fn task_count(&self) -> usize {
        self.tasks.len()
    }

    pub fn draft_state(draft: &TaskDraft) -> DraftState {
        if draft
            .due
            .as_ref()
            .is_some_and(|due| due.recurrence.is_some() && !due.recurrence_reproducible)
        {
            DraftState::PendingUnreproducibleRecurrence
        } else {
            DraftState::Ready
        }
    }

    /// Requiere que quien llama haya escogido un ID; el nombre nunca resuelve ambigüedades.
    pub fn projects_named(
        &self,
        name: &str,
        selection: &ProjectSelection,
    ) -> Result<Vec<Project>, TodoistError> {
        Ok(self
            .projects(selection)?
            .into_iter()
            .filter(|project| project.name == name)
            .collect())
    }

    pub fn mark_state(&mut self, source: &SourceKey, state: TaskState) {
        if let Some(task) = self.tasks.get_mut(source) {
            task.state = state;
        }
    }
}

impl TodoistStore for MemoryTodoist {
    fn projects(&self, selection: &ProjectSelection) -> Result<Vec<Project>, TodoistError> {
        self.permissions
            .read
            .then(|| {
                self.projects
                    .values()
                    .filter(|project| selection.contains(&project.id))
                    .cloned()
                    .collect()
            })
            .ok_or(TodoistError::ReadDenied)
    }

    fn find(&self, source: &SourceKey) -> Result<Option<Task>, TodoistError> {
        if !self.permissions.read {
            return Err(TodoistError::ReadDenied);
        }
        Ok(self.tasks.get(source).cloned())
    }

    fn create(
        &mut self,
        draft: TaskDraft,
        authorization: &CreateAuthorization,
        selection: &ProjectSelection,
    ) -> Result<Task, TodoistError> {
        if !self.permissions.create {
            return Err(TodoistError::CreateDenied);
        }
        if authorization.draft != draft {
            return Err(TodoistError::MissingAuthorization);
        }
        if draft.project_id.is_empty() {
            return Err(TodoistError::ProjectRequired);
        }
        if Self::draft_state(&draft) == DraftState::PendingUnreproducibleRecurrence {
            return Err(TodoistError::RecurrencePending);
        }
        if !self.projects.contains_key(&draft.project_id) {
            return Err(TodoistError::UnknownProject(draft.project_id));
        }
        if !selection.contains(&draft.project_id) {
            return Err(TodoistError::ProjectNotSelected(draft.project_id));
        }
        if let Some(existing) = self.tasks.get(&draft.source) {
            return Ok(existing.clone());
        }
        self.next_id += 1;
        let task = Task {
            id: format!("memory-{}", self.next_id),
            draft: draft.clone(),
            state: TaskState::Active,
        };
        self.tasks.insert(draft.source, task.clone());
        if self.fault == CreateFault::LoseResponseAfterCommit {
            self.fault = CreateFault::None;
            return Err(TodoistError::ResponseLost);
        }
        Ok(task)
    }
}

/// Ayuda a detectar destinos duplicados sin inferir elección por nombre.
pub fn ambiguous_project_ids(projects: &[Project], name: &str) -> BTreeSet<String> {
    let matches: Vec<_> = projects.iter().filter(|p| p.name == name).collect();
    if matches.len() < 2 {
        BTreeSet::new()
    } else {
        matches.into_iter().map(|p| p.id.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(permissions: Permissions) -> MemoryTodoist {
        MemoryTodoist::new(
            [
                Project {
                    id: "p1".into(),
                    name: "Trabajo".into(),
                    shared_with: vec![],
                },
                Project {
                    id: "p2".into(),
                    name: "Trabajo".into(),
                    shared_with: vec!["equipo ficticio".into()],
                },
            ],
            permissions,
        )
    }

    fn draft(remote_id: &str, title: &str) -> TaskDraft {
        TaskDraft {
            source: SourceKey {
                origin: "acuerdo-reunion-demo".into(),
                remote_id: remote_id.into(),
            },
            title: title.into(),
            project_id: "p1".into(),
            due: None,
        }
    }

    fn all_projects() -> ProjectSelection {
        ProjectSelection::new(["p1", "p2"])
    }

    #[test]
    fn identity_uses_origin_and_remote_id_not_title() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let a = draft("42", "igual");
        let auth = CreateAuthorization::approve(&a, true).unwrap();
        let selection = all_projects();
        let first = store.create(a.clone(), &auth, &selection).unwrap();
        let same_title_other_id = draft("43", "igual");
        let other_auth = CreateAuthorization::approve(&same_title_other_id, true).unwrap();
        let second = store
            .create(same_title_other_id, &other_auth, &selection)
            .unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(store.task_count(), 2);
    }

    #[test]
    fn lost_ack_retry_returns_committed_task_without_duplicate() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let d = draft("42", "preparar parte");
        let auth = CreateAuthorization::approve(&d, true).unwrap();
        let selection = all_projects();
        store.set_fault(CreateFault::LoseResponseAfterCommit);
        assert_eq!(
            store.create(d.clone(), &auth, &selection),
            Err(TodoistError::ResponseLost)
        );
        assert_eq!(store.find(&d.source).unwrap().unwrap().draft, d);
        assert_eq!(store.create(d, &auth, &selection).unwrap().id, "memory-1");
        assert_eq!(store.task_count(), 1);
    }

    #[test]
    fn authorization_rejects_changes_to_confirmed_draft() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let approved = draft("42", "texto confirmado");
        let authorization = CreateAuthorization::approve(&approved, true).unwrap();
        let selection = all_projects();

        let mut changed_title = approved.clone();
        changed_title.title = "texto distinto".into();
        assert_eq!(
            store.create(changed_title, &authorization, &selection),
            Err(TodoistError::MissingAuthorization)
        );

        let mut changed_due = approved.clone();
        changed_due.due = Some(Due {
            value: "2030-04-05".into(),
            time_zone: None,
            recurrence: None,
            recurrence_reproducible: true,
        });
        assert_eq!(
            store.create(changed_due, &authorization, &selection),
            Err(TodoistError::MissingAuthorization)
        );
        assert_eq!(store.task_count(), 0);
    }

    #[test]
    fn duplicate_names_require_explicit_project_and_expose_visibility() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let selection = all_projects();
        let projects = store.projects(&selection).unwrap();
        assert_eq!(
            ambiguous_project_ids(&projects, "Trabajo"),
            ["p1".into(), "p2".into()].into()
        );
        assert_eq!(projects[1].shared_with, ["equipo ficticio"]);
        let mut d = draft("42", "tarea");
        d.project_id.clear();
        let auth = CreateAuthorization::approve(&d, true).unwrap();
        assert_eq!(
            store.create(d, &auth, &selection),
            Err(TodoistError::ProjectRequired)
        );
    }

    #[test]
    fn preserves_due_semantics_or_leaves_unreproducible_recurrence_pending() {
        let no_time = Due {
            value: "2030-04-05".into(),
            time_zone: None,
            recurrence: None,
            recurrence_reproducible: true,
        };
        let zoned = Due {
            value: "2030-04-05T09:30:00".into(),
            time_zone: Some("Europe/Madrid".into()),
            recurrence: None,
            recurrence_reproducible: true,
        };
        let recurring = Due {
            value: "cada lunes".into(),
            time_zone: Some("Europe/Madrid".into()),
            recurrence: Some("weekly;byday=MO".into()),
            recurrence_reproducible: false,
        };
        let mut a = draft("1", "fecha");
        a.due = Some(no_time.clone());
        let mut b = draft("2", "zona");
        b.due = Some(zoned.clone());
        let mut c = draft("3", "recurrente");
        c.due = Some(recurring);
        assert_eq!(a.due, Some(no_time));
        assert_eq!(b.due, Some(zoned));
        assert_eq!(
            MemoryTodoist::draft_state(&c),
            DraftState::PendingUnreproducibleRecurrence
        );
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let auth = CreateAuthorization::approve(&c, true).unwrap();
        assert_eq!(
            store.create(c, &auth, &all_projects()),
            Err(TodoistError::RecurrencePending)
        );
        assert_eq!(store.task_count(), 0);
    }

    #[test]
    fn read_and_create_permissions_are_independent_and_denial_has_no_effect() {
        let mut write_only = fixture(Permissions {
            read: false,
            create: true,
        });
        let d = draft("42", "tarea");
        let selection = all_projects();
        assert_eq!(
            write_only.projects(&selection),
            Err(TodoistError::ReadDenied)
        );
        assert_eq!(write_only.find(&d.source), Err(TodoistError::ReadDenied));
        let auth = CreateAuthorization::approve(&d, true).unwrap();
        assert!(write_only.create(d, &auth, &selection).is_ok());
        let mut read_only = fixture(Permissions {
            read: true,
            create: false,
        });
        let d = draft("43", "tarea");
        let auth = CreateAuthorization::approve(&d, true).unwrap();
        assert_eq!(
            read_only.create(d, &auth, &selection),
            Err(TodoistError::CreateDenied)
        );
        assert_eq!(read_only.task_count(), 0);
    }

    #[test]
    fn completed_and_unknown_are_distinct_states() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let d = draft("42", "tarea");
        let auth = CreateAuthorization::approve(&d, true).unwrap();
        store.create(d.clone(), &auth, &all_projects()).unwrap();
        store.mark_state(&d.source, TaskState::Completed);
        assert_eq!(
            store.find(&d.source).unwrap().unwrap().state,
            TaskState::Completed
        );
        store.mark_state(&d.source, TaskState::Unknown);
        assert_eq!(
            store.find(&d.source).unwrap().unwrap().state,
            TaskState::Unknown
        );
    }

    #[test]
    fn selected_projects_are_the_only_visible_and_allowed_destinations() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let selection = ProjectSelection::new(["p2"]);
        assert_eq!(
            store.projects(&selection).unwrap(),
            vec![Project {
                id: "p2".into(),
                name: "Trabajo".into(),
                shared_with: vec!["equipo ficticio".into()],
            }]
        );
        assert_eq!(
            store.projects_named("Trabajo", &selection).unwrap().len(),
            1
        );

        let d = draft("44", "destino no seleccionado");
        let auth = CreateAuthorization::approve(&d, true).unwrap();
        assert_eq!(
            store.create(d, &auth, &selection),
            Err(TodoistError::ProjectNotSelected("p1".into()))
        );
        assert_eq!(store.task_count(), 0);
    }

    #[test]
    fn named_projects_require_read_permission() {
        let store = fixture(Permissions {
            read: false,
            create: true,
        });
        assert_eq!(
            store.projects_named("Trabajo", &all_projects()),
            Err(TodoistError::ReadDenied)
        );
    }

    #[test]
    fn debug_redacts_todoist_names_and_content() {
        let project = Project {
            id: "SENTINEL_PROJECT_ID".into(),
            name: "SENTINEL_PROJECT_NAME".into(),
            shared_with: vec!["SENTINEL_PERSON".into()],
        };
        let selection = ProjectSelection::new(["SENTINEL_PROJECT_ID"]);
        let task_draft = TaskDraft {
            source: SourceKey {
                origin: "SENTINEL_ORIGIN".into(),
                remote_id: "SENTINEL_REMOTE_ID".into(),
            },
            title: "SENTINEL_TASK_TITLE".into(),
            project_id: "SENTINEL_PROJECT_ID".into(),
            due: Some(Due {
                value: "SENTINEL_DUE_VALUE".into(),
                time_zone: Some("SENTINEL_TIME_ZONE".into()),
                recurrence: Some("SENTINEL_RECURRENCE".into()),
                recurrence_reproducible: true,
            }),
        };
        let task = Task {
            id: "SENTINEL_TASK_ID".into(),
            draft: task_draft.clone(),
            state: TaskState::Active,
        };
        let authorization = CreateAuthorization::approve(&task_draft, true).unwrap();
        let error = TodoistError::UnknownProject("SENTINEL_ERROR_PROJECT".into());
        let mut store = MemoryTodoist::new(
            [project.clone()],
            Permissions {
                read: true,
                create: true,
            },
        );
        store.tasks.insert(task_draft.source.clone(), task.clone());

        let values = [
            ("Project", format!("{project:?}"), format!("{project:#?}")),
            (
                "ProjectSelection",
                format!("{selection:?}"),
                format!("{selection:#?}"),
            ),
            (
                "SourceKey",
                format!("{:?}", task_draft.source),
                format!("{:#?}", task_draft.source),
            ),
            (
                "Due",
                format!("{:?}", task_draft.due),
                format!("{:#?}", task_draft.due),
            ),
            (
                "TaskDraft",
                format!("{task_draft:?}"),
                format!("{task_draft:#?}"),
            ),
            ("Task", format!("{task:?}"), format!("{task:#?}")),
            (
                "CreateAuthorization",
                format!("{authorization:?}"),
                format!("{authorization:#?}"),
            ),
            ("TodoistError", format!("{error:?}"), format!("{error:#?}")),
            ("MemoryTodoist", format!("{store:?}"), format!("{store:#?}")),
        ];
        let secrets = [
            "SENTINEL_PROJECT_ID",
            "SENTINEL_PROJECT_NAME",
            "SENTINEL_PERSON",
            "SENTINEL_ORIGIN",
            "SENTINEL_REMOTE_ID",
            "SENTINEL_TASK_TITLE",
            "SENTINEL_DUE_VALUE",
            "SENTINEL_TIME_ZONE",
            "SENTINEL_RECURRENCE",
            "SENTINEL_TASK_ID",
            "SENTINEL_ERROR_PROJECT",
        ];
        for (type_name, compact, pretty) in values {
            for (format_name, output) in [("Debug", compact), ("Debug alternativo", pretty)] {
                for secret in secrets {
                    assert!(
                        !output.contains(secret),
                        "{type_name} {format_name} filtró {secret}"
                    );
                }
            }
        }
    }
}
