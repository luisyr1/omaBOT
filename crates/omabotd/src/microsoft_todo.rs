//! Contrato local de solo lectura para Microsoft To Do (#1446).
//!
//! `MemoryMicrosoftTodo` contiene exclusivamente datos sintéticos. Este módulo no realiza
//! llamadas al proveedor y no implementa red, OAuth ni credenciales. El autorizador es
//! interno al crate; cada consulta valida la concesión y vuelve a comprobar cuenta, lista y
//! permiso antes de consultar el doble.

#![cfg_attr(not(test), allow(dead_code))]

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TodoError {
    ForeignGrant,
    UnknownGrant,
    OutOfScope,
    NotInPolicy,
    UnknownAccount,
    AccessRevoked,
    AccessExpired,
    UnknownList,
}

impl std::fmt::Display for TodoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ForeignGrant => "concesión emitida por otra instancia",
            Self::UnknownGrant => "concesión desconocida",
            Self::OutOfScope => "la concesión no autoriza esta cuenta o lista",
            Self::NotInPolicy => "la política no autoriza esta lectura",
            Self::UnknownAccount => "cuenta desconocida",
            Self::AccessRevoked => "acceso revocado",
            Self::AccessExpired => "acceso caducado",
            Self::UnknownList => "lista desconocida",
        })
    }
}
impl std::error::Error for TodoError {}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Operation {
    ReadLists,
    ReadTasks,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessStatus {
    Active,
    Revoked,
    Expired,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountRef(String);
impl std::fmt::Debug for AccountRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountRef([oculta])")
    }
}
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ListRef {
    account: String,
    id: String,
}
impl std::fmt::Debug for ListRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ListRef([oculta])")
    }
}
impl ListRef {
    pub fn account(&self) -> AccountRef {
        AccountRef(self.account.clone())
    }
}
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct TaskRef {
    list: ListRef,
    id: String,
}
impl std::fmt::Debug for TaskRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TaskRef([oculta])")
    }
}

#[derive(Clone)]
struct Account {
    status: AccessStatus,
}
impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("status", &self.status)
            .finish()
    }
}
#[derive(Clone)]
struct List {
    account: String,
    id: String,
    name: String,
    readable: bool,
}
impl std::fmt::Debug for List {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("List")
            .field("account", &"[oculto]")
            .field("id", &"[oculto]")
            .field("name", &"[oculto]")
            .field("readable", &self.readable)
            .finish()
    }
}
#[derive(Clone)]
struct Task {
    list: ListRef,
    id: String,
    title: String,
    body: Option<String>,
    completed: bool,
}
impl std::fmt::Debug for Task {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Task")
            .field("list", &self.list)
            .field("id", &"[oculto]")
            .field("title", &"[oculto]")
            .field("body", &"[oculto]")
            .field("completed", &self.completed)
            .finish()
    }
}

/// Tarea devuelta por una lectura autorizada; la referencia y el `Debug` son seguros.
#[derive(Clone, Eq, PartialEq)]
pub struct TodoTask {
    pub reference: TaskRef,
    pub title: String,
    pub body: Option<String>,
    pub completed: bool,
}
impl std::fmt::Debug for TodoTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TodoTask")
            .field("reference", &self.reference)
            .field("title", &"[oculto]")
            .field("body", &"[oculto]")
            .field("completed", &self.completed)
            .finish()
    }
}
/// Lista devuelta por el doble local.
#[derive(Clone, Eq, PartialEq)]
pub struct TodoList {
    pub reference: ListRef,
    pub name: String,
}
impl std::fmt::Debug for TodoList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TodoList")
            .field("reference", &self.reference)
            .field("name", &"[oculto]")
            .finish()
    }
}

/// Doble determinista en memoria, solo accesible para sembrado dentro del crate.
#[derive(Default)]
pub struct MemoryMicrosoftTodo {
    accounts: BTreeMap<String, Account>,
    lists: BTreeMap<(String, String), List>,
    tasks: BTreeMap<(String, String, String), Task>,
    lookups: Arc<AtomicUsize>,
}
impl std::fmt::Debug for MemoryMicrosoftTodo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryMicrosoftTodo")
            .field("accounts", &self.accounts.len())
            .field("lists", &self.lists.len())
            .field("tasks", &self.tasks.len())
            .finish()
    }
}
impl MemoryMicrosoftTodo {
    pub(crate) fn add_account(&mut self, id: &str, status: AccessStatus) -> AccountRef {
        self.accounts.insert(id.into(), Account { status });
        AccountRef(id.into())
    }
    pub(crate) fn add_list(
        &mut self,
        account: &AccountRef,
        id: &str,
        name: &str,
        readable: bool,
    ) -> ListRef {
        let list = List {
            account: account.0.clone(),
            id: id.into(),
            name: name.into(),
            readable,
        };
        self.lists.insert((account.0.clone(), id.into()), list);
        ListRef {
            account: account.0.clone(),
            id: id.into(),
        }
    }
    pub(crate) fn add_task(
        &mut self,
        list: &ListRef,
        id: &str,
        title: &str,
        body: Option<&str>,
        completed: bool,
    ) {
        self.tasks.insert(
            (list.account.clone(), list.id.clone(), id.into()),
            Task {
                list: list.clone(),
                id: id.into(),
                title: title.into(),
                body: body.map(str::to_owned),
                completed,
            },
        );
    }
    fn check(&self, list: &ListRef) -> Result<(), TodoError> {
        let account = self
            .accounts
            .get(&list.account)
            .ok_or(TodoError::UnknownAccount)?;
        match account.status {
            AccessStatus::Active => (),
            AccessStatus::Revoked => return Err(TodoError::AccessRevoked),
            AccessStatus::Expired => return Err(TodoError::AccessExpired),
        };
        let l = self
            .lists
            .get(&(list.account.clone(), list.id.clone()))
            .ok_or(TodoError::UnknownList)?;
        if !l.readable {
            return Err(TodoError::NotInPolicy);
        }
        Ok(())
    }
    fn view_list(&self, l: &List) -> TodoList {
        TodoList {
            reference: ListRef {
                account: l.account.clone(),
                id: l.id.clone(),
            },
            name: l.name.clone(),
        }
    }
    fn view_task(&self, t: &Task) -> TodoTask {
        TodoTask {
            reference: TaskRef {
                list: t.list.clone(),
                id: t.id.clone(),
            },
            title: t.title.clone(),
            body: t.body.clone(),
            completed: t.completed,
        }
    }
}

#[derive(Clone)]
pub(crate) struct MicrosoftTodoAuthorizer {
    instance: u64,
    policy: BTreeSet<(ListRef, Operation)>,
    grants: Arc<Mutex<BTreeMap<u64, (ListRef, Operation)>>>,
    next: Arc<AtomicU64>,
}
impl std::fmt::Debug for MicrosoftTodoAuthorizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicrosoftTodoAuthorizer")
            .field("policy", &self.policy.len())
            .finish()
    }
}
pub struct MicrosoftTodoGrant {
    instance: u64,
    nonce: u64,
}
impl std::fmt::Debug for MicrosoftTodoGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MicrosoftTodoGrant([oculta])")
    }
}
impl MicrosoftTodoAuthorizer {
    pub(crate) fn new(policy: impl IntoIterator<Item = (ListRef, Operation)>) -> Self {
        Self {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            policy: policy.into_iter().collect(),
            grants: Arc::new(Mutex::new(BTreeMap::new())),
            next: Arc::new(AtomicU64::new(1)),
        }
    }
    pub(crate) fn authorize(
        &self,
        memory: &MemoryMicrosoftTodo,
        list: &ListRef,
        operation: Operation,
    ) -> Result<MicrosoftTodoGrant, TodoError> {
        if !self.policy.contains(&(list.clone(), operation)) {
            return Err(TodoError::NotInPolicy);
        }
        memory.check(list)?;
        let nonce = self.next.fetch_add(1, Ordering::Relaxed);
        self.grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(nonce, (list.clone(), operation));
        Ok(MicrosoftTodoGrant {
            instance: self.instance,
            nonce,
        })
    }
    pub(crate) fn catalog(&self, memory: MemoryMicrosoftTodo) -> MicrosoftTodoCatalog {
        MicrosoftTodoCatalog {
            authorizer: self.clone(),
            memory: Mutex::new(memory),
        }
    }
}
pub struct MicrosoftTodoCatalog {
    authorizer: MicrosoftTodoAuthorizer,
    memory: Mutex<MemoryMicrosoftTodo>,
}
impl std::fmt::Debug for MicrosoftTodoCatalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MicrosoftTodoCatalog([oculto])")
    }
}
impl MicrosoftTodoCatalog {
    fn checked<'a>(
        &'a self,
        grant: &MicrosoftTodoGrant,
        list: &ListRef,
        op: Operation,
        m: &'a MemoryMicrosoftTodo,
    ) -> Result<(), TodoError> {
        if grant.instance != self.authorizer.instance {
            return Err(TodoError::ForeignGrant);
        }
        let grants = self
            .authorizer
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (scope, operation) = grants.get(&grant.nonce).ok_or(TodoError::UnknownGrant)?;
        if scope != list || *operation != op {
            return Err(TodoError::OutOfScope);
        }
        drop(grants);
        if !self.authorizer.policy.contains(&(list.clone(), op)) {
            return Err(TodoError::NotInPolicy);
        }
        m.check(list)
    }
    pub fn list_lists(
        &self,
        grant: &MicrosoftTodoGrant,
        account: &AccountRef,
    ) -> Result<Vec<TodoList>, TodoError> {
        let m = self.memory.lock().unwrap_or_else(|p| p.into_inner());
        let scope = {
            if grant.instance != self.authorizer.instance {
                return Err(TodoError::ForeignGrant);
            }
            let grants = self
                .authorizer
                .grants
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let (scope, operation) = grants.get(&grant.nonce).ok_or(TodoError::UnknownGrant)?;
            if *operation != Operation::ReadLists || scope.account != account.0 {
                return Err(TodoError::OutOfScope);
            }
            scope.clone()
        };
        self.checked(grant, &scope, Operation::ReadLists, &m)?;
        m.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(m.lists
            .get(&(scope.account.clone(), scope.id.clone()))
            .map(|l| vec![m.view_list(l)])
            .unwrap_or_default())
    }
    pub fn list_tasks(
        &self,
        grant: &MicrosoftTodoGrant,
        list: &ListRef,
    ) -> Result<Vec<TodoTask>, TodoError> {
        let m = self.memory.lock().unwrap_or_else(|p| p.into_inner());
        self.checked(grant, list, Operation::ReadTasks, &m)?;
        m.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(m.tasks
            .values()
            .filter(|t| t.list == *list)
            .map(|t| m.view_task(t))
            .collect())
    }
    pub fn get_task(
        &self,
        grant: &MicrosoftTodoGrant,
        task: &TaskRef,
    ) -> Result<Option<TodoTask>, TodoError> {
        let m = self.memory.lock().unwrap_or_else(|p| p.into_inner());
        self.checked(grant, &task.list, Operation::ReadTasks, &m)?;
        m.lookups.fetch_add(1, Ordering::SeqCst);
        Ok(m.tasks
            .get(&(
                task.list.account.clone(),
                task.list.id.clone(),
                task.id.clone(),
            ))
            .map(|t| m.view_task(t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (MemoryMicrosoftTodo, AccountRef, ListRef, ListRef) {
        let mut m = MemoryMicrosoftTodo::default();
        let a = m.add_account("account-sentinel", AccessStatus::Active);
        let la = m.add_list(&a, "list-a", "list-name-sentinel", true);
        let _ = m.add_list(&a, "list-denied", "denied", false);
        let b = m.add_account("other-account-sentinel", AccessStatus::Active);
        let lb = m.add_list(&b, "list-a", "other", true);
        m.add_task(
            &la,
            "task-sentinel",
            "title-sentinel",
            Some("body-sentinel"),
            false,
        );
        (m, a, la, lb)
    }
    #[test]
    fn reads_are_scoped_and_repeatable() {
        let (m, a, l, other) = setup();
        let auth = MicrosoftTodoAuthorizer::new([
            (l.clone(), Operation::ReadLists),
            (l.clone(), Operation::ReadTasks),
        ]);
        let gl = auth.authorize(&m, &l, Operation::ReadLists).unwrap();
        let gt = auth.authorize(&m, &l, Operation::ReadTasks).unwrap();
        let c = auth.catalog(m);
        assert_eq!(c.list_lists(&gl, &a).unwrap().len(), 1);
        assert_eq!(
            c.list_tasks(&gt, &l).unwrap(),
            c.list_tasks(&gt, &l).unwrap()
        );
        assert_eq!(c.list_tasks(&gt, &other), Err(TodoError::OutOfScope));
        let task = c.list_tasks(&gt, &l).unwrap().remove(0);
        assert_eq!(c.get_task(&gt, &task.reference).unwrap(), Some(task));
    }

    #[test]
    fn foreign_grant_wrong_operation_and_other_list_fail_before_lookup() {
        let (mut m, a, l, _) = setup();
        let same_account_other_list = m.add_list(&a, "list-b", "other-list", true);
        let auth = MicrosoftTodoAuthorizer::new([
            (l.clone(), Operation::ReadLists),
            (l.clone(), Operation::ReadTasks),
            (same_account_other_list.clone(), Operation::ReadTasks),
        ]);
        let other_auth = MicrosoftTodoAuthorizer::new([(l.clone(), Operation::ReadTasks)]);
        let task_grant = auth.authorize(&m, &l, Operation::ReadTasks).unwrap();
        let foreign_grant = other_auth.authorize(&m, &l, Operation::ReadTasks).unwrap();
        let list_grant = auth.authorize(&m, &l, Operation::ReadLists).unwrap();
        let other_list_grant = auth
            .authorize(&m, &same_account_other_list, Operation::ReadTasks)
            .unwrap();
        let c = auth.catalog(m);
        assert_eq!(
            c.list_tasks(&foreign_grant, &l),
            Err(TodoError::ForeignGrant)
        );
        assert_eq!(c.list_tasks(&list_grant, &l), Err(TodoError::OutOfScope));
        assert_eq!(
            c.list_tasks(&task_grant, &same_account_other_list),
            Err(TodoError::OutOfScope)
        );
        // A task grant scoped to the other list cannot fetch a task from this list.
        let task = TaskRef {
            list: l.clone(),
            id: "missing-or-out-of-scope".into(),
        };
        assert_eq!(
            c.get_task(&other_list_grant, &task),
            Err(TodoError::OutOfScope)
        );
        assert_eq!(c.memory.lock().unwrap().lookups.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn expired_account_fails_before_list_or_task_lookup() {
        let (mut m, a, l, _) = setup();
        let auth = MicrosoftTodoAuthorizer::new([
            (l.clone(), Operation::ReadLists),
            (l.clone(), Operation::ReadTasks),
        ]);
        let list_grant = auth.authorize(&m, &l, Operation::ReadLists).unwrap();
        let task_grant = auth.authorize(&m, &l, Operation::ReadTasks).unwrap();
        m.accounts.get_mut(&a.0).unwrap().status = AccessStatus::Expired;
        let c = auth.catalog(m);
        assert_eq!(c.list_lists(&list_grant, &a), Err(TodoError::AccessExpired));
        assert_eq!(c.list_tasks(&task_grant, &l), Err(TodoError::AccessExpired));
        assert_eq!(c.memory.lock().unwrap().lookups.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn revoked_account_fails_before_double_lookup() {
        let (mut m, _, l, _) = setup();
        let auth = MicrosoftTodoAuthorizer::new([(l.clone(), Operation::ReadTasks)]);
        let g = auth.authorize(&m, &l, Operation::ReadTasks).unwrap();
        m.accounts.get_mut("account-sentinel").unwrap().status = AccessStatus::Revoked;
        let c = auth.catalog(m);
        assert_eq!(c.list_tasks(&g, &l), Err(TodoError::AccessRevoked));
        assert_eq!(c.memory.lock().unwrap().lookups.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn debug_redacts_sentinel_values_from_sensitive_types() {
        let (m, a, l, _) = setup();
        let auth = MicrosoftTodoAuthorizer::new([
            (l.clone(), Operation::ReadLists),
            (l.clone(), Operation::ReadTasks),
        ]);
        let gl = auth.authorize(&m, &l, Operation::ReadLists).unwrap();
        let g = auth.authorize(&m, &l, Operation::ReadTasks).unwrap();
        let c = auth.catalog(m);
        let listed = c.list_lists(&gl, &a).unwrap().remove(0);
        let t = c.list_tasks(&g, &l).unwrap().remove(0);
        let values = [
            format!("{a:?} {a:#?}"),
            format!("{l:?} {l:#?}"),
            format!("{listed:?} {listed:#?}"),
            format!("{t:?} {t:#?}"),
            format!("{g:?} {g:#?}"),
            format!("{c:?} {c:#?}"),
        ]
        .join(" ");
        for s in [
            "account-sentinel",
            "list-a",
            "list-name-sentinel",
            "task-sentinel",
            "title-sentinel",
            "body-sentinel",
        ] {
            assert!(!values.contains(s), "Debug expuso {s}");
        }
    }
}
