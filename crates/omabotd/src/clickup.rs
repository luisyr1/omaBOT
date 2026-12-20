//! Contrato local de lectura de proyectos y tareas para ClickUp.
//!
//! `MemoryClickUp` solo modela el contrato: no implementa API real, red ni credenciales.
//! La forma o el comportamiento de la API de ClickUp no queda validado por este módulo.

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
static NEXT_GRANT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Eq, PartialEq)]
pub struct Project {
    pub reference: ProjectRef,
    pub name: String,
}

impl fmt::Debug for Project {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Project")
            .field("reference", &self.reference)
            .field("name", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Task {
    pub reference: TaskRef,
    pub project: ProjectRef,
    pub name: String,
    pub status: String,
}

impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Task")
            .field("reference", &self.reference)
            .field("project", &self.project)
            .field("name", &"[oculto]")
            .field("status", &"[oculto]")
            .finish()
    }
}

/// Referencia opaca: no contiene ni muestra el identificador de ClickUp.
///
/// ```compile_fail
/// let _ = omabotd::clickup::ProjectRef(1);
/// ```
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ProjectRef(u64);

impl fmt::Debug for ProjectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProjectRef([oculto])")
    }
}

/// Referencia opaca: no contiene ni muestra el identificador de ClickUp.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TaskRef(u64);

impl fmt::Debug for TaskRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TaskRef([oculto])")
    }
}

/// Concesión emitida por el autorizador. Sus campos no se pueden construir fuera del módulo.
///
/// ```compile_fail
/// let _ = omabotd::clickup::ClickUpGrant {
///     nonce: 1,
///     account: String::new(),
///     selection: Default::default(),
///     read: true,
/// };
/// ```
#[derive(Clone)]
#[allow(dead_code)] // Sus campos opacos solo los consume el autorizador interno.
pub struct ClickUpGrant {
    nonce: u64,
    account: String,
    selection: BTreeSet<ProjectRef>,
    read: bool,
}

impl fmt::Debug for ClickUpGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClickUpGrant([oculto])")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClickUpError {
    ReadDenied,
    InvalidGrant,
    InvalidReference,
}

/// Lectura desacoplada del autorizador. Cada llamada valida la concesión registrada.
///
/// El consumidor externo no dispone de una interfaz para emitir concesiones:
///
/// ```compile_fail
/// use omabotd::clickup::ClickUpAuthorizer;
/// ```
pub trait ClickUpReader {
    fn projects(&self, grant: &ClickUpGrant) -> Result<Vec<Project>, ClickUpError>;
    fn tasks(&self, grant: &ClickUpGrant, project: &ProjectRef) -> Result<Vec<Task>, ClickUpError>;
}

/// Emite concesiones; los permisos y la selección se determinan en el lado autorizador.
#[cfg(test)]
pub trait ClickUpAuthorizer {
    fn authorize(&mut self, account: &str, selected_projects: &[ProjectRef]) -> ClickUpGrant;
}

#[derive(Clone)]
#[cfg(test)]
struct StoredGrant {
    account: String,
    selection: BTreeSet<ProjectRef>,
    read: bool,
}

/// Doble determinista en memoria con varias cuentas aisladas.
#[derive(Default)]
#[cfg(test)]
struct MemoryClickUp {
    projects: BTreeMap<ProjectRef, (String, String, String)>,
    tasks: BTreeMap<String, Vec<(String, String, TaskRef)>>,
    account_projects: BTreeMap<String, BTreeSet<ProjectRef>>,
    grants: BTreeMap<u64, StoredGrant>,
    permissions: BTreeMap<String, bool>,
    next_ref: u64,
    task_projects: BTreeMap<TaskRef, ProjectRef>,
    task_status: BTreeMap<TaskRef, String>,
}

#[cfg(test)]
impl MemoryClickUp {
    /// Los IDs recibidos aquí son datos sintéticos internos; nunca salen en las respuestas.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_project(&mut self, account: &str, provider_id: &str, name: &str) -> ProjectRef {
        let reference = self.new_ref();
        self.projects.insert(
            reference.clone(),
            (account.to_owned(), provider_id.to_owned(), name.to_owned()),
        );
        self.account_projects
            .entry(account.to_owned())
            .or_default()
            .insert(reference.clone());
        reference
    }

    pub fn add_task(
        &mut self,
        account: &str,
        project: &ProjectRef,
        provider_id: &str,
        name: &str,
        status: &str,
    ) -> Result<TaskRef, ClickUpError> {
        if !self
            .account_projects
            .get(account)
            .is_some_and(|projects| projects.contains(project))
        {
            return Err(ClickUpError::InvalidReference);
        }
        let reference = self.new_task_ref();
        self.tasks.entry(account.to_owned()).or_default().push((
            provider_id.to_owned(),
            name.to_owned(),
            reference.clone(),
        ));
        self.task_projects
            .insert(reference.clone(), project.clone());
        self.task_status
            .insert(reference.clone(), status.to_owned());
        Ok(reference)
    }

    pub fn set_read_permission(&mut self, account: &str, allowed: bool) {
        self.permissions.insert(account.to_owned(), allowed);
    }

    fn new_ref(&mut self) -> ProjectRef {
        self.next_ref += 1;
        ProjectRef(self.next_ref)
    }

    fn new_task_ref(&mut self) -> TaskRef {
        self.next_ref += 1;
        TaskRef(self.next_ref)
    }

    fn validate(&self, grant: &ClickUpGrant) -> Result<&StoredGrant, ClickUpError> {
        let stored = self
            .grants
            .get(&grant.nonce)
            .ok_or(ClickUpError::InvalidGrant)?;
        if stored.account != grant.account
            || stored.selection != grant.selection
            || stored.read != grant.read
        {
            return Err(ClickUpError::InvalidGrant);
        }
        if !stored.read
            || !self
                .permissions
                .get(&stored.account)
                .copied()
                .unwrap_or(false)
        {
            return Err(ClickUpError::ReadDenied);
        }
        Ok(stored)
    }
}

#[cfg(test)]
impl ClickUpAuthorizer for MemoryClickUp {
    fn authorize(&mut self, account: &str, selected_projects: &[ProjectRef]) -> ClickUpGrant {
        let nonce = NEXT_GRANT.fetch_add(1, Ordering::Relaxed);
        let selection: BTreeSet<_> = selected_projects.iter().cloned().collect();
        let valid_projects = self
            .account_projects
            .get(account)
            .cloned()
            .unwrap_or_default();
        let selection: BTreeSet<_> = selection.intersection(&valid_projects).cloned().collect();
        let read = self.permissions.get(account).copied().unwrap_or(false);
        let stored = StoredGrant {
            account: account.to_owned(),
            selection: selection.clone(),
            read,
        };
        self.grants.insert(nonce, stored);
        ClickUpGrant {
            nonce,
            account: account.to_owned(),
            selection,
            read,
        }
    }
}

#[cfg(test)]
impl ClickUpReader for MemoryClickUp {
    fn projects(&self, grant: &ClickUpGrant) -> Result<Vec<Project>, ClickUpError> {
        let stored = self.validate(grant)?;
        Ok(self
            .projects
            .iter()
            .filter(|(reference, (account, _, _))| {
                account == &stored.account && stored.selection.contains(reference)
            })
            .map(|(reference, (_, _, name))| Project {
                reference: reference.clone(),
                name: name.clone(),
            })
            .collect())
    }

    fn tasks(&self, grant: &ClickUpGrant, project: &ProjectRef) -> Result<Vec<Task>, ClickUpError> {
        let stored = self.validate(grant)?;
        if !stored.selection.contains(project) {
            return Err(ClickUpError::InvalidReference);
        }
        Ok(self
            .tasks
            .get(&stored.account)
            .into_iter()
            .flatten()
            .filter_map(|(_, name, reference)| {
                let task_project = self.task_projects.get(reference)?;
                (task_project == project).then(|| Task {
                    reference: reference.clone(),
                    project: project.clone(),
                    name: name.clone(),
                    status: self.task_status.get(reference).cloned().unwrap_or_default(),
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_selection_permissions_and_account_are_enforced() {
        let mut db = MemoryClickUp::new();
        let one = db.add_project(
            "account-a",
            "provider-project-secret",
            "sentinel-project-name",
        );
        let two = db.add_project("account-a", "provider-project-other", "B");
        let _task = db
            .add_task(
                "account-a",
                &one,
                "provider-task-secret",
                "sentinel-task-name",
                "sentinel-task-status",
            )
            .unwrap();
        db.set_read_permission("account-a", true);
        db.set_read_permission("account-b", true);
        let a = db.authorize("account-a", std::slice::from_ref(&one));
        assert_eq!(db.projects(&a).unwrap().len(), 1);
        assert_eq!(db.tasks(&a, &one).unwrap().len(), 1);
        assert_eq!(db.tasks(&a, &two), Err(ClickUpError::InvalidReference));
        let b = db.authorize("account-b", std::slice::from_ref(&one));
        assert_eq!(db.tasks(&b, &one), Err(ClickUpError::InvalidReference));
        assert_eq!(
            db.tasks(&a, &ProjectRef(999)),
            Err(ClickUpError::InvalidReference)
        );
        let project = db.projects(&a).unwrap().remove(0);
        let task = db.tasks(&a, &one).unwrap().remove(0);
        for rendered in [
            format!("{project:?}"),
            format!("{project:#?}"),
            format!("{task:?}"),
            format!("{task:#?}"),
        ] {
            assert!(!rendered.contains("provider-"), "{rendered}");
            assert!(!rendered.contains("sentinel-project-name"), "{rendered}");
            assert!(!rendered.contains("sentinel-task-name"), "{rendered}");
            assert!(!rendered.contains("sentinel-task-status"), "{rendered}");
        }
        assert!(!format!("{one:?} {task:?} {a:?}").contains("provider-"));
        let denied = db.authorize("account-a", &[]);
        db.set_read_permission("account-a", false);
        assert_eq!(db.projects(&denied), Err(ClickUpError::ReadDenied));
    }
}
