//! Contrato local para modelar tareas Todoist antes de integrar un servicio real.
//!
//! `MemoryTodoist` es un doble determinista: no usa red, cuentas ni credenciales.
//!
//! En la base de #1410 (`7521286809ea`), la selección era un conjunto de IDs,
//! `find` solo comprobaba lectura y un reintento podía devolver otra carga.
//! Ahora cada doble conserva una única selección vigente. Revocarla o sustituirla
//! invalida sus copias y aprobaciones incluso si se vuelven a elegir los mismos IDs.
//! La emisión está limitada a pruebas. No hay autenticación de usuarios.
//!
//! Para reproducir solo las pruebas de Todoist, ejecuta `cargo test -p omabotd --lib todoist`
//! y `cargo test -p omabotd --doc todoist`. La CI las incluye en la suite general con
//! `cargo test --locked --workspace --exclude omabot-desktop`.
//!
//! El consumidor puede consultar con una selección recibida del emisor:
//!
//! ```
//! use omabotd::todoist::{MemoryTodoist, ProjectSelection, TodoistStore};
//! fn read(store: &MemoryTodoist, selection: &ProjectSelection) {
//!     let _ = store.projects(selection);
//! }
//! ```
//!
//! Un consumidor externo no puede construir una selección:
//!
//! ```compile_fail,E0451
//! use omabotd::todoist::ProjectSelection;
//! let _ = ProjectSelection { ids: Default::default() };
//! ```
//!
//! Ni obtenerla por defecto:
//!
//! ```compile_fail,E0599
//! use omabotd::todoist::ProjectSelection;
//! let _ = ProjectSelection::default();
//! ```
//!
//! Ni emitirla en su propio doble:
//!
//! ```compile_fail,E0599
//! use omabotd::todoist::MemoryTodoist;
//! let _ = MemoryTodoist::default().select(["proyecto"]);
//! ```
//!
//! Tampoco puede autoemitir una aprobación:
//!
//! ```compile_fail,E0599
//! use omabotd::todoist::{ProjectSelection, TaskDraft};
//! fn approve(selection: &ProjectSelection, draft: &TaskDraft) {
//!     let _ = selection.approve(draft, true);
//! }
//! ```
//!
//! Tampoco puede construir la autorización opaca:
//!
//! ```compile_fail,E0451
//! use omabotd::todoist::{CreateAuthorization, ProjectSelection, TaskDraft};
//! fn forge(selection: ProjectSelection, draft: TaskDraft) -> CreateAuthorization {
//!     CreateAuthorization { selection, draft }
//! }
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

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
#[derive(Clone, Eq)]
pub struct ProjectSelection {
    ids: Arc<BTreeSet<String>>,
}

impl PartialEq for ProjectSelection {
    fn eq(&self, other: &Self) -> bool {
        // Cada emisión tiene identidad propia, incluso con los mismos proyectos.
        Arc::ptr_eq(&self.ids, &other.ids)
    }
}

impl ProjectSelection {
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
    selection: ProjectSelection,
    draft: TaskDraft,
}

impl ProjectSelection {
    /// Autoriza solo tras una decisión explícita, ligada al borrador íntegro aprobado.
    #[cfg(test)]
    pub(crate) fn approve(&self, draft: &TaskDraft, explicit: bool) -> Option<CreateAuthorization> {
        explicit.then(|| CreateAuthorization {
            selection: self.clone(),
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
    fn find(
        &self,
        source: &SourceKey,
        selection: &ProjectSelection,
    ) -> Result<Option<Task>, TodoistError>;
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

/// Estado sintético. Recuperar una creación exige lectura y el mismo borrador.
#[derive(Default)]
pub struct MemoryTodoist {
    current: Option<ProjectSelection>,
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

    #[cfg(test)]
    pub(crate) fn select(
        &mut self,
        ids: impl IntoIterator<Item = impl Into<String>>,
    ) -> ProjectSelection {
        let selection = ProjectSelection {
            ids: Arc::new(ids.into_iter().map(Into::into).collect()),
        };
        self.current = Some(selection.clone());
        selection
    }

    #[cfg(test)]
    pub(crate) fn revoke(&mut self) {
        self.current = None;
    }

    #[cfg(test)]
    fn set_fault(&mut self, fault: CreateFault) {
        self.fault = fault;
    }

    #[cfg(test)]
    fn task_count(&self) -> usize {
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

    fn check_read(&self, selection: &ProjectSelection) -> Result<(), TodoistError> {
        if !self.permissions.read || self.current.as_ref() != Some(selection) {
            return Err(TodoistError::ReadDenied);
        }
        Ok(())
    }

    // Simula un cambio en el origen solo en las pruebas.
    #[cfg(test)]
    pub(crate) fn mark_state(
        &mut self,
        source: &SourceKey,
        state: TaskState,
        selection: &ProjectSelection,
    ) -> Result<(), TodoistError> {
        self.check_read(selection)?;
        if !self.permissions.create {
            return Err(TodoistError::CreateDenied);
        }
        if let Some(task) = self.tasks.get_mut(source) {
            if !selection.contains(&task.draft.project_id) {
                return Err(TodoistError::CreateDenied);
            }
            task.state = state;
        }
        Ok(())
    }
}

impl TodoistStore for MemoryTodoist {
    fn projects(&self, selection: &ProjectSelection) -> Result<Vec<Project>, TodoistError> {
        self.check_read(selection)?;
        Ok(self
            .projects
            .values()
            .filter(|project| selection.contains(&project.id))
            .cloned()
            .collect())
    }

    fn find(
        &self,
        source: &SourceKey,
        selection: &ProjectSelection,
    ) -> Result<Option<Task>, TodoistError> {
        self.check_read(selection)?;
        Ok(self
            .tasks
            .get(source)
            .filter(|task| selection.contains(&task.draft.project_id))
            .cloned())
    }

    fn create(
        &mut self,
        draft: TaskDraft,
        authorization: &CreateAuthorization,
        selection: &ProjectSelection,
    ) -> Result<Task, TodoistError> {
        if !self.permissions.create || self.current.as_ref() != Some(selection) {
            return Err(TodoistError::CreateDenied);
        }
        if authorization.selection != *selection || authorization.draft != draft {
            return Err(TodoistError::MissingAuthorization);
        }
        if draft.project_id.is_empty() {
            return Err(TodoistError::ProjectRequired);
        }
        if Self::draft_state(&draft) == DraftState::PendingUnreproducibleRecurrence {
            return Err(TodoistError::RecurrencePending);
        }
        if !selection.contains(&draft.project_id) {
            return Err(TodoistError::ProjectNotSelected(draft.project_id));
        }
        if !self.projects.contains_key(&draft.project_id) {
            return Err(TodoistError::UnknownProject(draft.project_id));
        }
        if let Some(existing) = self.tasks.get(&draft.source) {
            self.check_read(selection)?;
            if existing.draft != draft {
                return Err(TodoistError::CreateDenied);
            }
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

    #[test]
    fn identity_uses_origin_and_remote_id_not_title() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let selection = store.select(["p1", "p2"]);
        let a = draft("42", "igual");
        let auth = selection.approve(&a, true).unwrap();
        let first = store.create(a.clone(), &auth, &selection).unwrap();
        let same_title_other_id = draft("43", "igual");
        let other_auth = selection.approve(&same_title_other_id, true).unwrap();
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
        let selection = store.select(["p1", "p2"]);
        let d = draft("42", "preparar parte");
        let auth = selection.approve(&d, true).unwrap();
        store.set_fault(CreateFault::LoseResponseAfterCommit);
        assert_eq!(
            store.create(d.clone(), &auth, &selection),
            Err(TodoistError::ResponseLost)
        );
        assert_eq!(store.find(&d.source, &selection).unwrap().unwrap().draft, d);
        assert_eq!(store.create(d, &auth, &selection).unwrap().id, "memory-1");
        assert_eq!(store.task_count(), 1);
    }

    #[test]
    fn revoked_or_foreign_selection_cannot_read_or_retry_with_identical_ids() {
        let permissions = Permissions {
            read: true,
            create: true,
        };
        let mut store = fixture(permissions);
        let mut other = fixture(permissions);
        let selection = store.select(["p1"]);
        let foreign = other.select(["p1"]);
        let d = draft("42", "tarea");
        assert!(selection.approve(&d, false).is_none());
        let auth = selection.approve(&d, true).unwrap();
        let foreign_auth = foreign.approve(&d, true).unwrap();
        let task = other.create(d.clone(), &foreign_auth, &foreign).unwrap();
        store.set_fault(CreateFault::LoseResponseAfterCommit);
        assert_eq!(
            store.create(d.clone(), &foreign_auth, &selection),
            Err(TodoistError::MissingAuthorization)
        );
        assert_eq!(store.task_count(), 0);
        assert_eq!(
            store.create(d.clone(), &auth, &selection),
            Err(TodoistError::ResponseLost)
        );
        assert_eq!(
            store.find(&d.source, &selection).unwrap(),
            Some(task.clone())
        );
        store.revoke();
        for target in [&mut store, &mut other] {
            assert_eq!(target.projects(&selection), Err(TodoistError::ReadDenied));
            assert_eq!(
                target.projects_named("Trabajo", &selection),
                Err(TodoistError::ReadDenied)
            );
            assert_eq!(
                target.find(&d.source, &selection),
                Err(TodoistError::ReadDenied)
            );
            assert_eq!(
                target.create(d.clone(), &auth, &selection),
                Err(TodoistError::CreateDenied)
            );
            assert_eq!(
                target.mark_state(&d.source, TaskState::Completed, &selection),
                Err(TodoistError::ReadDenied)
            );
            assert_eq!(target.task_count(), 1);
        }
        let renewed = store.select(["p1"]);
        assert_eq!(
            store.find(&d.source, &selection),
            Err(TodoistError::ReadDenied)
        );
        assert_eq!(
            store.create(d.clone(), &auth, &renewed),
            Err(TodoistError::MissingAuthorization)
        );
        let fresh = renewed.approve(&d, true).unwrap();
        assert_eq!(store.create(d, &fresh, &renewed).unwrap(), task);
        assert_eq!(store.task_count(), 1);
    }

    #[test]
    fn narrower_scope_hides_existing_task_even_on_source_collision() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let first = store.select(["p1", "p2"]);
        let mut d = draft("42", "original");
        let auth = first.approve(&d, true).unwrap();
        let task = store.create(d.clone(), &auth, &first).unwrap();
        let restricted = store.select(["p2"]);
        assert_eq!(store.find(&d.source, &first), Err(TodoistError::ReadDenied));
        assert_eq!(store.find(&d.source, &restricted), Ok(None));
        assert_eq!(
            store.mark_state(&d.source, TaskState::Completed, &restricted),
            Err(TodoistError::CreateDenied)
        );
        d.project_id = "p2".into();
        let auth = restricted.approve(&d, true).unwrap();
        assert_eq!(
            store.create(d.clone(), &auth, &restricted),
            Err(TodoistError::CreateDenied)
        );
        let renewed = store.select(["p1"]);
        assert_eq!(store.find(&d.source, &renewed), Ok(Some(task)));
        assert_eq!(store.task_count(), 1);
    }

    #[test]
    fn same_source_and_project_reject_newly_approved_title_change() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let selection = store.select(["p1"]);
        let mut d = draft("42", "original");
        let auth = selection.approve(&d, true).unwrap();
        let original = store.create(d.clone(), &auth, &selection).unwrap();

        d.title = "título distinto".into();
        let new_auth = selection.approve(&d, true).unwrap();
        assert_eq!(
            store.create(d, &new_auth, &selection),
            Err(TodoistError::CreateDenied)
        );
        let found = store.find(&original.draft.source, &selection).unwrap();
        assert_eq!(found, Some(original));
        assert_eq!(store.task_count(), 1);
    }

    #[test]
    fn authorization_rejects_changes_to_confirmed_draft() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let selection = store.select(["p1", "p2"]);
        let approved = draft("42", "texto confirmado");
        let authorization = selection.approve(&approved, true).unwrap();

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
        let selection = store.select(["p1", "p2"]);
        let projects = store.projects(&selection).unwrap();
        assert_eq!(
            ambiguous_project_ids(&projects, "Trabajo"),
            ["p1".into(), "p2".into()].into()
        );
        assert_eq!(projects[1].shared_with, ["equipo ficticio"]);
        let mut d = draft("42", "tarea");
        d.project_id.clear();
        let auth = selection.approve(&d, true).unwrap();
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
        let selection = store.select(["p1", "p2"]);
        let auth = selection.approve(&c, true).unwrap();
        assert_eq!(
            store.create(c, &auth, &selection),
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
        let selection = write_only.select(["p1", "p2"]);
        assert_eq!(
            write_only.projects(&selection),
            Err(TodoistError::ReadDenied)
        );
        assert_eq!(
            write_only.find(&d.source, &selection),
            Err(TodoistError::ReadDenied)
        );
        let auth = selection.approve(&d, true).unwrap();
        assert!(write_only.create(d.clone(), &auth, &selection).is_ok());
        assert_eq!(
            write_only.create(d, &auth, &selection),
            Err(TodoistError::ReadDenied)
        );
        assert_eq!(write_only.task_count(), 1);
        let mut read_only = fixture(Permissions {
            read: true,
            create: false,
        });
        let selection = read_only.select(["p1", "p2"]);
        let d = draft("43", "tarea");
        let auth = selection.approve(&d, true).unwrap();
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
        let selection = store.select(["p1", "p2"]);
        let d = draft("42", "tarea");
        let auth = selection.approve(&d, true).unwrap();
        store.create(d.clone(), &auth, &selection).unwrap();
        store
            .mark_state(&d.source, TaskState::Completed, &selection)
            .unwrap();
        assert_eq!(
            store.find(&d.source, &selection).unwrap().unwrap().state,
            TaskState::Completed
        );
        store
            .mark_state(&d.source, TaskState::Unknown, &selection)
            .unwrap();
        assert_eq!(
            store.find(&d.source, &selection).unwrap().unwrap().state,
            TaskState::Unknown
        );
    }

    #[test]
    fn selected_projects_are_the_only_visible_and_allowed_destinations() {
        let mut store = fixture(Permissions {
            read: true,
            create: true,
        });
        let selection = store.select(["p2"]);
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
        let auth = selection.approve(&d, true).unwrap();
        assert_eq!(
            store.create(d, &auth, &selection),
            Err(TodoistError::ProjectNotSelected("p1".into()))
        );
        assert_eq!(store.task_count(), 0);
    }

    #[test]
    fn named_projects_require_read_permission() {
        let mut store = fixture(Permissions {
            read: false,
            create: true,
        });
        let selection = store.select(["p1", "p2"]);
        assert_eq!(
            store.projects_named("Trabajo", &selection),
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
        let task_draft = TaskDraft {
            source: SourceKey {
                origin: "SENTINEL_ORIGIN".into(),
                remote_id: "SENTINEL_REMOTE_ID".into(),
            },
            title: "SENTINEL_TASK_TITLE 4827,19 EUR".into(),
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
        let error = TodoistError::UnknownProject("SENTINEL_ERROR_PROJECT".into());
        let mut store = MemoryTodoist::new(
            [project.clone()],
            Permissions {
                read: true,
                create: true,
            },
        );
        let selection = store.select(["SENTINEL_PROJECT_ID"]);
        let authorization = selection.approve(&task_draft, true).unwrap();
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
            "4827,19",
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
