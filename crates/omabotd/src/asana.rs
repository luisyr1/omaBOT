//! Contrato local sintético para proyectos y tareas de Asana.
//!
//! No implementa autenticación ni llamadas a la API real. Grants y referencias opacas
//! restringen cada lectura al ámbito seleccionado en el doble determinista.

use std::{
    collections::BTreeMap,
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT_ACCOUNT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Eq, PartialEq)]
pub struct Project {
    pub name: String,
}
impl fmt::Debug for Project {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Project([redacted])")
    }
}
#[derive(Clone, Eq, PartialEq)]
pub struct Task {
    pub title: String,
    pub completed: bool,
}
impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Task")
            .field("title", &"[redacted]")
            .field("completed", &self.completed)
            .finish()
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ProjectRef {
    account: u64,
    selection: u64,
    index: u64,
}
impl fmt::Debug for ProjectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProjectRef([opaca])")
    }
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TaskRef {
    account: u64,
    selection: u64,
    project: u64,
    index: u64,
}
impl fmt::Debug for TaskRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TaskRef([opaca])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    Read,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    Denied,
    AmbiguousSelection,
    WrongAccountOrSelection,
    NotSelected,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Selection {
    account: u64,
    id: u64,
    projects: Vec<u64>,
}
impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Selection([opaca])")
    }
}
#[derive(Clone, Eq, PartialEq)]
pub struct PermissionGrant {
    account: u64,
    selection: u64,
    read: bool,
}
impl fmt::Debug for PermissionGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PermissionGrant([opaca])")
    }
}

/// Interfaz consumidora: no expone operaciones para emitir selección o permisos.
pub trait AsanaReader {
    fn projects(
        &self,
        selection: &Selection,
        permission: &PermissionGrant,
    ) -> Result<Vec<(ProjectRef, Project)>, Error>;
    fn tasks(
        &self,
        project: ProjectRef,
        selection: &Selection,
        permission: &PermissionGrant,
    ) -> Result<Vec<(TaskRef, Task)>, Error>;
    fn task(
        &self,
        task: TaskRef,
        selection: &Selection,
        permission: &PermissionGrant,
    ) -> Result<Task, Error>;
}
/// Autoriza selección y lectura por separado de la interfaz de consumo.
pub trait AsanaAuthorizer {
    /// Selecciona por nombre; falla si un nombre identifica más de un proyecto.
    fn select(&self, selected_names: &[&str]) -> Result<Selection, Error>;
    fn grant_read(
        &self,
        selection: &Selection,
        explicitly_allowed: bool,
    ) -> Option<PermissionGrant>;
}

/// Doble de memoria determinista; sus IDs sintéticos nunca forman parte de respuestas.
pub struct MemoryAsana {
    account: u64,
    projects: Vec<(String, Project)>,
    tasks: BTreeMap<usize, Vec<(String, Task)>>,
    next_selection: std::cell::Cell<u64>,
}
impl MemoryAsana {
    pub fn new(
        projects: impl IntoIterator<Item = (String, Project)>,
        tasks: impl IntoIterator<Item = (usize, Vec<(String, Task)>)>,
    ) -> Self {
        Self {
            account: NEXT_ACCOUNT.fetch_add(1, Ordering::Relaxed),
            projects: projects.into_iter().collect(),
            tasks: tasks.into_iter().collect(),
            next_selection: std::cell::Cell::new(0),
        }
    }
    fn validate(&self, s: &Selection, p: &PermissionGrant) -> Result<(), Error> {
        if s.account != self.account || p.account != self.account || s.id != p.selection {
            return Err(Error::WrongAccountOrSelection);
        }
        if !p.read {
            return Err(Error::Denied);
        }
        Ok(())
    }
}
impl AsanaAuthorizer for MemoryAsana {
    fn select(&self, selected_names: &[&str]) -> Result<Selection, Error> {
        for name in selected_names {
            if self
                .projects
                .iter()
                .filter(|(_, project)| project.name == *name)
                .count()
                > 1
            {
                return Err(Error::AmbiguousSelection);
            }
        }
        let projects = self
            .projects
            .iter()
            .enumerate()
            .filter(|(_, (_, p))| selected_names.contains(&p.name.as_str()))
            .map(|(i, _)| i as u64)
            .collect();
        let id = self.next_selection.get() + 1;
        self.next_selection.set(id);
        Ok(Selection {
            account: self.account,
            id,
            projects,
        })
    }
    fn grant_read(&self, s: &Selection, explicitly_allowed: bool) -> Option<PermissionGrant> {
        (explicitly_allowed && s.account == self.account).then_some(PermissionGrant {
            account: self.account,
            selection: s.id,
            read: true,
        })
    }
}
impl AsanaReader for MemoryAsana {
    fn projects(
        &self,
        s: &Selection,
        p: &PermissionGrant,
    ) -> Result<Vec<(ProjectRef, Project)>, Error> {
        self.validate(s, p)?;
        Ok(s.projects
            .iter()
            .filter_map(|&i| {
                self.projects.get(i as usize).map(|(_, v)| {
                    (
                        ProjectRef {
                            account: self.account,
                            selection: s.id,
                            index: i,
                        },
                        v.clone(),
                    )
                })
            })
            .collect())
    }
    fn tasks(
        &self,
        project: ProjectRef,
        s: &Selection,
        p: &PermissionGrant,
    ) -> Result<Vec<(TaskRef, Task)>, Error> {
        self.validate(s, p)?;
        if project.account != self.account
            || project.selection != s.id
            || !s.projects.contains(&project.index)
        {
            return Err(Error::NotSelected);
        }
        Ok(self
            .tasks
            .get(&(project.index as usize))
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, (_, t))| {
                (
                    TaskRef {
                        account: self.account,
                        selection: s.id,
                        project: project.index,
                        index: i as u64,
                    },
                    t.clone(),
                )
            })
            .collect())
    }
    fn task(&self, task: TaskRef, s: &Selection, p: &PermissionGrant) -> Result<Task, Error> {
        self.validate(s, p)?;
        if task.account != self.account
            || task.selection != s.id
            || !s.projects.contains(&task.project)
        {
            return Err(Error::NotSelected);
        }
        self.tasks
            .get(&(task.project as usize))
            .and_then(|v| v.get(task.index as usize))
            .map(|(_, t)| t.clone())
            .ok_or(Error::NotSelected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> MemoryAsana {
        MemoryAsana::new(
            [
                (
                    "asana-project-private-1".into(),
                    Project {
                        name: "Trabajo".into(),
                    },
                ),
                (
                    "asana-project-private-2".into(),
                    Project {
                        name: "Personal".into(),
                    },
                ),
            ],
            [
                (
                    0,
                    vec![(
                        "asana-task-private-1".into(),
                        Task {
                            title: "Preparar informe".into(),
                            completed: false,
                        },
                    )],
                ),
                (1, vec![]),
            ],
        )
    }
    #[test]
    fn selected_scope_and_output_debug_hide_provider_ids() {
        let db = fixture();
        let s = db.select(&["Trabajo"]).unwrap();
        let g = db.grant_read(&s, true).unwrap();
        let ps = db.projects(&s, &g).unwrap();
        assert_eq!(ps.len(), 1);
        let ts = db.tasks(ps[0].0, &s, &g).unwrap();
        assert_eq!(ts.len(), 1);
        let debug = format!("{s:?} {g:?} {:?} {:?}", ps, ts);
        assert!(!debug.contains("asana-project-private"));
        assert!(!debug.contains("asana-task-private"));
        assert_eq!(db.grant_read(&s, false), None);
    }
    #[test]
    fn project_and_task_debug_redact_content() {
        let dump = format!(
            "{:?} {:?}",
            Project {
                name: "project-sentinel".into()
            },
            Task {
                title: "task-sentinel".into(),
                completed: true
            }
        );
        assert!(!dump.contains("project-sentinel"));
        assert!(!dump.contains("task-sentinel"));
    }
    #[test]
    fn grants_and_references_cannot_cross_selection() {
        let db = fixture();
        let a = db.select(&["Trabajo"]).unwrap();
        let b = db.select(&["Personal"]).unwrap();
        let ga = db.grant_read(&a, true).unwrap();
        let gb = db.grant_read(&b, true).unwrap();
        assert_eq!(db.projects(&b, &ga), Err(Error::WrongAccountOrSelection));
        let fabricated = ProjectRef {
            account: 1,
            selection: 999,
            index: 0,
        };
        assert_eq!(db.tasks(fabricated, &a, &ga), Err(Error::NotSelected));
        let ar = db.projects(&a, &ga).unwrap()[0].0;
        assert_eq!(db.tasks(ar, &b, &gb), Err(Error::NotSelected));
    }
}
