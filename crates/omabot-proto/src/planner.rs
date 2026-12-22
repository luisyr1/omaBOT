//! Contrato sintético local para tareas de Microsoft Planner.
//!
//! El doble no realiza llamadas a Microsoft, no autentica cuentas ni valida el servicio
//! real. Su constructor (`InMemoryPlanner::new`) devuelve dos mitades que comparten el
//! mismo estado:
//!
//! - `PlannerAuthority`: el autorizador. Es lo único que emite concesiones
//!   ([`PlannerGrant`]) para una cuenta, unos planes y unas operaciones, en el papel que
//!   en una integración real tendría el componente de autorización del daemon.
//! - [`InMemoryPlanner`]: la interfaz de consumo (`list_plans`, `list_tasks`, `resolve`,
//!   `create_task`). Solo recibe concesiones: no tiene `grant` ni da acceso al
//!   autorizador, así que quien la tiene no puede concederse planes ni operaciones.
//!
//! El constructor y el autorizador son privados al crate: fuera de `omabot-proto` no
//! se puede crear el doble ni emitir concesiones. Abrirlos a la integración real queda
//! para un corte posterior, con su propia frontera de autorización.
//!
//! La concesión tampoco se puede fabricar ni ampliar: sus campos son privados, el
//! alcance vive dentro del doble y cada llamada comprueba que la emitió esta instancia.
//!
//! Los identificadores del proveedor (cuenta, plan y tarea) nunca salen en respuestas,
//! errores ni `Debug`: se devuelven referencias opacas ([`PlanRef`], [`TaskRef`]). Los
//! títulos sí salen en las vistas, pero no en su `Debug`.
//!
//! ```compile_fail,E0624
//! // Fuera del crate no se puede crear el doble (y obtener así el autorizador).
//! use omabot_proto::planner::InMemoryPlanner;
//!
//! let (_authority, _planner) = InMemoryPlanner::new(Vec::new());
//! ```
//!
//! ```compile_fail,E0603
//! // Fuera del crate no se puede nombrar el autorizador ni llamar a su `grant`.
//! use omabot_proto::planner::PlannerAuthority;
//! ```
//!
//! ```compile_fail,E0599
//! // La interfaz de consumo no puede emitirse concesiones.
//! fn try_grant(planner: &omabot_proto::planner::InMemoryPlanner) {
//!     let _ = planner.grant(
//!         "acct",
//!         ["plan-sintetico".to_string()],
//!         [omabot_proto::planner::PlannerOperation::ListPlans],
//!     );
//! }
//! ```
//!
//! ```compile_fail,E0451
//! // La concesión no se puede construir fuera del doble.
//! let grant = omabot_proto::planner::PlannerGrant { id: 0, instance: 0 };
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub type AccountId = String;
pub type PlanId = String;
pub type TaskId = String;

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Operaciones que puede autorizar una concesión.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlannerOperation {
    ListPlans,
    ListTasks,
    CreateTask,
}

/// Concesión opaca emitida por el autorizador del doble (`PlannerAuthority::grant`).
///
/// No contiene el alcance: solo identifica una selección registrada en el doble que la
/// emitió. No tiene constructor público y otra instancia la rechaza.
#[derive(Clone, PartialEq, Eq)]
pub struct PlannerGrant {
    id: u64,
    instance: u64,
}

impl fmt::Debug for PlannerGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlannerGrant { .. }")
    }
}

/// Alcance autorizado, privado al doble.
#[derive(Clone)]
struct PlannerSelection {
    account_id: AccountId,
    plan_ids: BTreeSet<PlanId>,
    operations: BTreeSet<PlannerOperation>,
}

/// Plan sintético con el que se siembra el doble. Su `Debug` oculta identificador y título.
#[derive(Clone, PartialEq, Eq)]
pub struct PlannerPlan {
    pub id: PlanId,
    pub title: String,
}

impl fmt::Debug for PlannerPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannerPlan").finish_non_exhaustive()
    }
}

/// Tarea sintética con la que se siembra el doble. Su `Debug` oculta identificador y título.
#[derive(Clone, PartialEq, Eq)]
pub struct PlannerTask {
    pub id: TaskId,
    pub title: String,
}

impl fmt::Debug for PlannerTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannerTask").finish_non_exhaustive()
    }
}

/// Referencia opaca a un plan, ligada a su cuenta.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlanRef(String);

impl PlanRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Referencia opaca a una tarea, ligada a su cuenta y a su plan.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskRef(String);

impl TaskRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Plan tal como lo ve quien consume el contrato: sin identificadores del proveedor.
/// Su `Debug` oculta el título.
#[derive(Clone, PartialEq, Eq)]
pub struct PlanView {
    pub reference: PlanRef,
    pub title: String,
}

impl fmt::Debug for PlanView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlanView")
            .field("reference", &self.reference)
            .finish_non_exhaustive()
    }
}

/// Tarea tal como la ve quien consume el contrato: sin identificadores del proveedor.
/// Su `Debug` oculta el título.
#[derive(Clone, PartialEq, Eq)]
pub struct TaskView {
    pub reference: TaskRef,
    pub plan: PlanRef,
    pub title: String,
}

impl fmt::Debug for TaskView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskView")
            .field("reference", &self.reference)
            .field("plan", &self.plan)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannerError {
    /// La selección pedida no es válida: sin planes, sin operaciones, o con una cuenta
    /// o un plan que el doble no conoce.
    GrantRejected,
    /// La concesión no la emitió esta instancia.
    GrantNotRecognized,
    OperationNotAuthorized,
    PlanNotSelected,
    EmptyTitle,
    EmptyIdempotencyKey,
    /// La clave ya se usó con otra carga; solo se admite el reintento idéntico.
    IdempotencyConflict,
    ReferenceUnavailable,
}

#[derive(Clone)]
struct IdempotencyRecord {
    task_id: TaskId,
    /// Carga normalizada con la que se creó la tarea.
    payload: CreatePayload,
}

#[derive(Clone, PartialEq, Eq)]
struct CreatePayload {
    title: String,
}

#[derive(Clone)]
struct AccountData {
    plans: BTreeMap<PlanId, PlannerPlan>,
    tasks: BTreeMap<PlanId, BTreeMap<TaskId, PlannerTask>>,
    idempotency: BTreeMap<(PlanId, String), IdempotencyRecord>,
}

/// Estado del doble, compartido entre el autorizador y la interfaz de consumo.
struct PlannerState {
    instance: u64,
    accounts: BTreeMap<AccountId, AccountData>,
    grants: BTreeMap<u64, PlannerSelection>,
    next_grant: u64,
    next_task: u64,
}

type Shared = Arc<Mutex<PlannerState>>;

fn lock(state: &Shared) -> MutexGuard<'_, PlannerState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Interfaz de consumo del doble en memoria; todos los métodos son locales y síncronos.
///
/// Solo opera con concesiones que ya le dan: no puede emitirlas (ver
/// [`PlannerAuthority`]).
pub struct InMemoryPlanner {
    state: Shared,
}

impl fmt::Debug for InMemoryPlanner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("InMemoryPlanner")
            .field("accounts", &state.accounts.len())
            .field("grants", &state.grants.len())
            .finish_non_exhaustive()
    }
}

/// Autorizador del doble: lo único que emite [`PlannerGrant`].
///
/// Representa la decisión del componente de autorización y no debe llegar a quien
/// consume el contrato: por eso es privado al crate.
pub(crate) struct PlannerAuthority {
    state: Shared,
}

impl fmt::Debug for PlannerAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannerAuthority").finish_non_exhaustive()
    }
}

impl PlannerAuthority {
    /// Emite una concesión para una cuenta, unos planes y unas operaciones.
    ///
    /// Rechaza selecciones vacías y cuentas o planes desconocidos, sin registrar nada.
    // Por ahora solo lo usan las pruebas del crate; no se expone fuera de él.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn grant(
        &self,
        account_id: &str,
        plan_ids: impl IntoIterator<Item = PlanId>,
        operations: impl IntoIterator<Item = PlannerOperation>,
    ) -> Result<PlannerGrant, PlannerError> {
        lock(&self.state).grant(account_id, plan_ids, operations)
    }
}

impl InMemoryPlanner {
    /// Siembra el doble y devuelve, por separado, el autorizador y la interfaz de
    /// consumo. Quien monta la integración se queda el autorizador y entrega solo la
    /// segunda. Privado al crate para que nadie de fuera obtenga el autorizador.
    // Por ahora solo lo usan las pruebas del crate; no se expone fuera de él.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(
        accounts: impl IntoIterator<Item = (AccountId, Vec<PlannerPlan>, Vec<(PlanId, PlannerTask)>)>,
    ) -> (PlannerAuthority, InMemoryPlanner) {
        let state = Arc::new(Mutex::new(PlannerState::new(accounts)));
        (
            PlannerAuthority {
                state: Arc::clone(&state),
            },
            InMemoryPlanner { state },
        )
    }

    /// Devuelve solo los planes seleccionados de la cuenta concedida.
    pub fn list_plans(&self, grant: &PlannerGrant) -> Result<Vec<PlanView>, PlannerError> {
        lock(&self.state).list_plans(grant)
    }

    pub fn list_tasks(
        &self,
        grant: &PlannerGrant,
        plan: &PlanRef,
    ) -> Result<Vec<TaskView>, PlannerError> {
        lock(&self.state).list_tasks(grant, plan)
    }

    /// Crea una tarea o, si la clave ya se usó con la misma carga, devuelve la existente.
    ///
    /// Una clave vacía o reutilizada con otra carga se rechaza. Ningún rechazo deja
    /// efectos: ni tareas, ni claves registradas, ni avance del contador.
    pub fn create_task(
        &self,
        grant: &PlannerGrant,
        plan: &PlanRef,
        title: &str,
        idempotency_key: &str,
    ) -> Result<TaskView, PlannerError> {
        lock(&self.state).create_task(grant, plan, title, idempotency_key)
    }

    /// Resuelve una referencia solo dentro de la cuenta y los planes concedidos.
    pub fn resolve(
        &self,
        grant: &PlannerGrant,
        reference: &TaskRef,
    ) -> Result<TaskView, PlannerError> {
        lock(&self.state).resolve(grant, reference)
    }
}

impl PlannerState {
    fn new(
        accounts: impl IntoIterator<Item = (AccountId, Vec<PlannerPlan>, Vec<(PlanId, PlannerTask)>)>,
    ) -> Self {
        let accounts = accounts
            .into_iter()
            .map(|(account, plans, tasks)| {
                let plans = plans.into_iter().map(|p| (p.id.clone(), p)).collect();
                let mut by_plan: BTreeMap<PlanId, BTreeMap<TaskId, PlannerTask>> = BTreeMap::new();
                for (plan_id, task) in tasks {
                    by_plan
                        .entry(plan_id)
                        .or_default()
                        .insert(task.id.clone(), task);
                }
                (
                    account,
                    AccountData {
                        plans,
                        tasks: by_plan,
                        idempotency: BTreeMap::new(),
                    },
                )
            })
            .collect();
        Self {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            accounts,
            grants: BTreeMap::new(),
            next_grant: 1,
            next_task: 1,
        }
    }

    fn grant(
        &mut self,
        account_id: &str,
        plan_ids: impl IntoIterator<Item = PlanId>,
        operations: impl IntoIterator<Item = PlannerOperation>,
    ) -> Result<PlannerGrant, PlannerError> {
        let plan_ids: BTreeSet<PlanId> = plan_ids.into_iter().collect();
        let operations: BTreeSet<PlannerOperation> = operations.into_iter().collect();
        let Some(account) = self.accounts.get(account_id) else {
            return Err(PlannerError::GrantRejected);
        };
        if plan_ids.is_empty()
            || operations.is_empty()
            || !plan_ids.iter().all(|id| account.plans.contains_key(id))
        {
            return Err(PlannerError::GrantRejected);
        }
        let id = self.next_grant;
        self.next_grant += 1;
        self.grants.insert(
            id,
            PlannerSelection {
                account_id: account_id.to_owned(),
                plan_ids,
                operations,
            },
        );
        Ok(PlannerGrant {
            id,
            instance: self.instance,
        })
    }

    fn list_plans(&self, grant: &PlannerGrant) -> Result<Vec<PlanView>, PlannerError> {
        let selection = self.authorize(grant, PlannerOperation::ListPlans)?;
        let Some(account) = self.accounts.get(&selection.account_id) else {
            return Ok(vec![]);
        };
        Ok(selection
            .plan_ids
            .iter()
            .filter_map(|id| account.plans.get(id))
            .map(|plan| PlanView {
                reference: plan_ref(&selection.account_id, &plan.id),
                title: plan.title.clone(),
            })
            .collect())
    }

    fn list_tasks(
        &self,
        grant: &PlannerGrant,
        plan: &PlanRef,
    ) -> Result<Vec<TaskView>, PlannerError> {
        let selection = self.authorize(grant, PlannerOperation::ListTasks)?;
        let plan_id = selected_plan(selection, plan)?;
        Ok(self
            .accounts
            .get(&selection.account_id)
            .and_then(|a| a.tasks.get(plan_id))
            .map(|tasks| {
                tasks
                    .values()
                    .map(|task| view(&selection.account_id, plan_id, task))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn create_task(
        &mut self,
        grant: &PlannerGrant,
        plan: &PlanRef,
        title: &str,
        idempotency_key: &str,
    ) -> Result<TaskView, PlannerError> {
        let selection = self.authorize(grant, PlannerOperation::CreateTask)?.clone();
        let plan_id = selected_plan(&selection, plan)?.to_owned();
        if idempotency_key.trim().is_empty() {
            return Err(PlannerError::EmptyIdempotencyKey);
        }
        let title = title.trim();
        if title.is_empty() {
            return Err(PlannerError::EmptyTitle);
        }
        let payload = CreatePayload {
            title: title.to_owned(),
        };
        let account = self
            .accounts
            .get_mut(&selection.account_id)
            .ok_or(PlannerError::PlanNotSelected)?;
        let key = (plan_id.clone(), idempotency_key.to_owned());
        let task_id = if let Some(record) = account.idempotency.get(&key) {
            if record.payload != payload {
                return Err(PlannerError::IdempotencyConflict);
            }
            record.task_id.clone()
        } else {
            let task_id = format!("task-{:016x}", self.next_task);
            self.next_task += 1;
            account.tasks.entry(plan_id.clone()).or_default().insert(
                task_id.clone(),
                PlannerTask {
                    id: task_id.clone(),
                    title: payload.title.clone(),
                },
            );
            account.idempotency.insert(
                key,
                IdempotencyRecord {
                    task_id: task_id.clone(),
                    payload,
                },
            );
            task_id
        };
        account
            .tasks
            .get(&plan_id)
            .and_then(|tasks| tasks.get(&task_id))
            .map(|task| view(&selection.account_id, &plan_id, task))
            .ok_or(PlannerError::ReferenceUnavailable)
    }

    fn resolve(&self, grant: &PlannerGrant, reference: &TaskRef) -> Result<TaskView, PlannerError> {
        let selection = self.authorize(grant, PlannerOperation::ListTasks)?;
        let Some(account) = self.accounts.get(&selection.account_id) else {
            return Err(PlannerError::ReferenceUnavailable);
        };
        selection
            .plan_ids
            .iter()
            .find_map(|plan_id| {
                account.tasks.get(plan_id)?.values().find_map(|task| {
                    let found = view(&selection.account_id, plan_id, task);
                    (found.reference == *reference).then_some(found)
                })
            })
            .ok_or(PlannerError::ReferenceUnavailable)
    }

    /// Valida que la concesión es de esta instancia y autoriza la operación.
    fn authorize(
        &self,
        grant: &PlannerGrant,
        operation: PlannerOperation,
    ) -> Result<&PlannerSelection, PlannerError> {
        if grant.instance != self.instance {
            return Err(PlannerError::GrantNotRecognized);
        }
        let selection = self
            .grants
            .get(&grant.id)
            .ok_or(PlannerError::GrantNotRecognized)?;
        if selection.operations.contains(&operation) {
            Ok(selection)
        } else {
            Err(PlannerError::OperationNotAuthorized)
        }
    }
}

fn selected_plan<'a>(
    selection: &'a PlannerSelection,
    plan: &PlanRef,
) -> Result<&'a PlanId, PlannerError> {
    selection
        .plan_ids
        .iter()
        .find(|id| plan_ref(&selection.account_id, id) == *plan)
        .ok_or(PlannerError::PlanNotSelected)
}

/// Huella determinista FNV-1a; no incluye los identificadores en claro.
fn fingerprint(parts: &[&str]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in parts {
        for byte in part.bytes().chain([0]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

fn plan_ref(account: &str, plan: &str) -> PlanRef {
    PlanRef(format!(
        "planner-plan:{:016x}",
        fingerprint(&["plan", account, plan])
    ))
}

fn view(account: &str, plan: &str, task: &PlannerTask) -> TaskView {
    TaskView {
        reference: TaskRef(format!(
            "planner-task:{:016x}",
            fingerprint(&["task", account, plan, &task.id])
        )),
        plan: plan_ref(account, plan),
        title: task.title.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT_A: &str = "acct-sintetica-a";
    const ACCOUNT_B: &str = "acct-sintetica-b";
    const PLAN_1: &str = "plan-sintetico-1";
    const PLAN_2: &str = "plan-sintetico-2";
    const TASK_1: &str = "task-sintetica-1";

    fn fixture() -> (PlannerAuthority, InMemoryPlanner) {
        InMemoryPlanner::new([
            (
                ACCOUNT_A.into(),
                vec![
                    PlannerPlan {
                        id: PLAN_1.into(),
                        title: "Uno".into(),
                    },
                    PlannerPlan {
                        id: PLAN_2.into(),
                        title: "Dos".into(),
                    },
                ],
                vec![(
                    PLAN_1.into(),
                    PlannerTask {
                        id: TASK_1.into(),
                        title: "Local".into(),
                    },
                )],
            ),
            (
                ACCOUNT_B.into(),
                vec![PlannerPlan {
                    id: PLAN_1.into(),
                    title: "Otro".into(),
                }],
                vec![(
                    PLAN_1.into(),
                    PlannerTask {
                        id: TASK_1.into(),
                        title: "Privada".into(),
                    },
                )],
            ),
        ])
    }

    fn all_ops() -> [PlannerOperation; 3] {
        [
            PlannerOperation::ListPlans,
            PlannerOperation::ListTasks,
            PlannerOperation::CreateTask,
        ]
    }

    fn assert_no_provider_ids(text: &str) {
        for id in [ACCOUNT_A, ACCOUNT_B, PLAN_1, PLAN_2, TASK_1, "task-0"] {
            assert!(!text.contains(id), "fuga de identificador en: {text}");
        }
    }

    #[test]
    fn selection_permissions_and_account_isolation() {
        let (auth, db) = fixture();
        let read = auth
            .grant(
                ACCOUNT_A,
                [PLAN_1.into()],
                [PlannerOperation::ListPlans, PlannerOperation::ListTasks],
            )
            .unwrap();
        let plans = db.list_plans(&read).unwrap();
        assert_eq!(plans.len(), 1);
        let p1 = plans[0].reference.clone();
        let tasks = db.list_tasks(&read, &p1).unwrap();
        assert_eq!(tasks[0].title, "Local");
        assert_eq!(db.resolve(&read, &tasks[0].reference).unwrap(), tasks[0]);
        assert_eq!(
            db.create_task(&read, &p1, "x", "k"),
            Err(PlannerError::OperationNotAuthorized)
        );

        // Un plan existente pero no concedido no se alcanza ni con su referencia.
        let wide = auth.grant(ACCOUNT_A, [PLAN_2.into()], all_ops()).unwrap();
        let p2 = db.list_plans(&wide).unwrap()[0].reference.clone();
        assert_eq!(
            db.list_tasks(&read, &p2),
            Err(PlannerError::PlanNotSelected)
        );

        // Otra cuenta no resuelve referencias ajenas aunque los IDs coincidan.
        let other = auth
            .grant(ACCOUNT_B, [PLAN_1.into()], [PlannerOperation::ListTasks])
            .unwrap();
        assert_eq!(
            db.resolve(&other, &tasks[0].reference),
            Err(PlannerError::ReferenceUnavailable)
        );
        assert_eq!(
            db.list_tasks(&other, &p1),
            Err(PlannerError::PlanNotSelected)
        );
    }

    #[test]
    fn grants_are_issued_and_validated_only_by_the_double() {
        let (auth, db) = fixture();
        let (elsewhere, _) = fixture();
        // Selecciones inválidas no se registran.
        assert_eq!(
            auth.grant("desconocida", [PLAN_1.into()], all_ops()),
            Err(PlannerError::GrantRejected)
        );
        assert_eq!(
            auth.grant(ACCOUNT_B, [PLAN_2.into()], all_ops()),
            Err(PlannerError::GrantRejected)
        );
        assert_eq!(
            auth.grant(ACCOUNT_A, [], all_ops()),
            Err(PlannerError::GrantRejected)
        );
        assert_eq!(
            auth.grant(ACCOUNT_A, [PLAN_1.into()], []),
            Err(PlannerError::GrantRejected)
        );
        assert!(lock(&db.state).grants.is_empty());

        // Una concesión emitida por otra instancia no vale aquí, aunque coincida su número.
        let foreign = elsewhere
            .grant(ACCOUNT_A, [PLAN_1.into()], all_ops())
            .unwrap();
        assert_eq!(
            db.list_plans(&foreign),
            Err(PlannerError::GrantNotRecognized)
        );
        let own = auth.grant(ACCOUNT_A, [PLAN_1.into()], all_ops()).unwrap();
        assert_eq!(own.id, foreign.id);
        assert!(db.list_plans(&own).is_ok());

        // Un número de concesión no emitido tampoco se acepta.
        let forged = PlannerGrant {
            id: 99,
            instance: lock(&db.state).instance,
        };
        assert_eq!(
            db.list_plans(&forged),
            Err(PlannerError::GrantNotRecognized)
        );
    }

    #[test]
    fn create_is_idempotent_only_for_identical_payload() {
        let (auth, db) = fixture();
        let grant = auth.grant(ACCOUNT_A, [PLAN_1.into()], all_ops()).unwrap();
        let p1 = db.list_plans(&grant).unwrap()[0].reference.clone();

        let first = db.create_task(&grant, &p1, "Nueva", "retry-1").unwrap();
        // El reintento idéntico (también tras normalizar espacios) devuelve la misma tarea.
        let retry = db.create_task(&grant, &p1, "  Nueva ", "retry-1").unwrap();
        assert_eq!(first, retry);
        // Misma clave con otra carga: rechazo, sin crear nada ni pisar la original.
        assert_eq!(
            db.create_task(&grant, &p1, "Otra carga", "retry-1"),
            Err(PlannerError::IdempotencyConflict)
        );
        let tasks = db.list_tasks(&grant, &p1).unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(db.resolve(&grant, &first.reference).unwrap().title, "Nueva");
        assert_eq!(lock(&db.state).next_task, 2);
    }

    #[test]
    fn empty_idempotency_key_is_rejected_without_effects() {
        let (auth, db) = fixture();
        let grant = auth.grant(ACCOUNT_A, [PLAN_1.into()], all_ops()).unwrap();
        let p1 = db.list_plans(&grant).unwrap()[0].reference.clone();
        for key in ["", "   "] {
            assert_eq!(
                db.create_task(&grant, &p1, "Nueva", key),
                Err(PlannerError::EmptyIdempotencyKey)
            );
        }
        assert_eq!(
            db.create_task(&grant, &p1, "  ", "k"),
            Err(PlannerError::EmptyTitle)
        );
        assert_eq!(db.list_tasks(&grant, &p1).unwrap().len(), 1);
        let state = lock(&db.state);
        assert_eq!(state.next_task, 1);
        assert!(state.accounts[ACCOUNT_A].idempotency.is_empty());
    }

    #[test]
    fn provider_ids_never_leave_in_responses_errors_or_debug() {
        let (auth, db) = fixture();
        let grant = auth.grant(ACCOUNT_A, [PLAN_1.into()], all_ops()).unwrap();
        let plans = db.list_plans(&grant).unwrap();
        let p1 = plans[0].reference.clone();
        let tasks = db.list_tasks(&grant, &p1).unwrap();
        let created = db.create_task(&grant, &p1, "Nueva", "k").unwrap();
        let resolved = db.resolve(&grant, &tasks[0].reference).unwrap();
        let errors = [
            db.create_task(&grant, &p1, "Otra", "k").unwrap_err(),
            db.create_task(&grant, &p1, "Otra", "").unwrap_err(),
        ];
        let seeds = (
            PlannerPlan {
                id: PLAN_1.into(),
                title: "Uno".into(),
            },
            PlannerTask {
                id: TASK_1.into(),
                title: "Local".into(),
            },
        );
        let dump = format!(
            "{db:?} {auth:?} {grant:?} {plans:?} {tasks:?} {created:?} {resolved:?} {errors:?} {seeds:?}"
        );
        assert_no_provider_ids(&dump);
        // Los títulos ficticios (planes, tareas sembradas y creadas) tampoco salen en `Debug`.
        assert_eq!(plans[0].title, "Uno");
        assert_eq!(resolved.title, "Local");
        for title in ["Uno", "Local", "Nueva", "Otra"] {
            assert!(!dump.contains(title), "fuga de título en: {dump}");
        }
        for reference in [p1.as_str(), created.reference.as_str()] {
            assert_no_provider_ids(reference);
        }
    }
}
