//! Contrato local preparatorio para tickets y comentarios de Zendesk.
//!
//! `MemoryZendesk` es un doble determinista con datos sintéticos. **No hay integración
//! real**: este corte no usa red, OAuth, tokens de API ni credenciales, y no valida el
//! servicio de Zendesk, su autenticación, sus límites de uso, su paginación ni su modelo
//! de errores. Sirve para fijar límites y probar el contrato antes de un adaptador real.
//!
//! Límites que sí fija el contrato:
//!
//! - Cada cuenta se identifica por un subdominio sintético (`AccountRef`) y queda aislada:
//!   una concesión de una cuenta no ve ni toca tickets de otra.
//! - Las concesiones son explícitas por cuenta, ámbito (grupo o vista) y operación
//!   (listar, leer, crear ticket, añadir comentario). Las vistas son solo de lectura.
//! - Cada llamada revalida la concesión antes de acceder a los datos del doble: una
//!   concesión revocada, de otra instancia o cuyo ámbito ya no existe se rechaza.
//! - Los tickets y comentarios se exponen con referencias opacas, no con el id remoto.
//! - Crear ticket o comentario es idempotente por `request_id`; repetir con otro contenido
//!   es un conflicto. Los rechazos no dejan efectos parciales.
//!
//! El autorizador es interno al crate; un consumidor externo no puede emitir concesiones
//! ni fabricarlas:
//!
//! ```compile_fail,E0603
//! use omabotd::zendesk::ZendeskAuthorizer;
//! let _ = ZendeskAuthorizer::default();
//! ```
//!
//! ```compile_fail,E0451
//! use omabotd::zendesk::ZendeskGrant;
//! let _ = ZendeskGrant { instance: 1, nonce: 1 };
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_OPAQUE_ID: AtomicU64 = AtomicU64::new(1);

fn fresh_id() -> u64 {
    NEXT_OPAQUE_ID.fetch_add(1, Ordering::Relaxed)
}

macro_rules! redact_debug {
    ($($type:ty),+ $(,)?) => {$ (
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($type), "([oculto])"))
            }
        }
    )+ };
}

/// Cuenta de Zendesk identificada por un subdominio sintético.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountRef(String);

impl AccountRef {
    pub fn from_local_fixture(subdomain: impl Into<String>) -> Self {
        Self(subdomain.into())
    }
}

/// Referencia opaca a un ticket, ligada a la cuenta en la que se emitió.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TicketRef(u64);

/// Referencia opaca a un comentario.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct CommentRef(u64);

/// Ámbito de una concesión dentro de una cuenta.
#[derive(Clone, Eq, PartialEq)]
pub enum Scope {
    Group(String),
    /// Vista: lectura de los tickets de sus grupos. No admite escrituras.
    View(String),
}

#[derive(Clone, Eq, PartialEq)]
pub struct Requester {
    pub name: String,
    pub email: String,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Comment {
    pub reference: CommentRef,
    pub body: String,
    pub public: bool,
}

#[derive(Clone, Eq, PartialEq)]
pub struct TicketSummary {
    pub reference: TicketRef,
    pub group_id: String,
    pub subject: String,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Ticket {
    pub reference: TicketRef,
    pub group_id: String,
    pub subject: String,
    pub requester: Requester,
    pub comments: Vec<Comment>,
}

/// Semilla ficticia aceptada solo al construir el doble local.
#[derive(Clone, Eq, PartialEq)]
pub struct TicketSeed {
    pub id: String,
    pub group_id: String,
    pub subject: String,
    pub requester: Requester,
    pub comments: Vec<String>,
}

#[derive(Clone, Eq, PartialEq)]
pub struct TicketDraft {
    /// Clave de idempotencia estable que genera quien pide la creación.
    pub request_id: String,
    pub group_id: String,
    pub subject: String,
    pub requester: Requester,
    pub first_comment: String,
}

#[derive(Clone, Eq, PartialEq)]
pub struct CommentDraft {
    /// Clave de idempotencia estable, única dentro del ticket.
    pub request_id: String,
    pub body: String,
    pub public: bool,
}

/// Concesión opaca emitida solo desde el lado de confianza interno.
pub struct ZendeskGrant {
    instance: u64,
    nonce: u64,
}

redact_debug!(
    AccountRef,
    TicketRef,
    CommentRef,
    Scope,
    Requester,
    Comment,
    TicketSummary,
    Ticket,
    TicketSeed,
    TicketDraft,
    CommentDraft,
    ZendeskGrant,
);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions {
    pub list: bool,
    pub read: bool,
    pub create_ticket: bool,
    pub add_comment: bool,
}

impl Permissions {
    fn allows(self, operation: Operation) -> bool {
        match operation {
            Operation::List => self.list,
            Operation::Read => self.read,
            Operation::CreateTicket => self.create_ticket,
            Operation::AddComment => self.add_comment,
        }
    }

    fn writes(self) -> bool {
        self.create_ticket || self.add_comment
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    List,
    Read,
    CreateTicket,
    AddComment,
}

/// Errores sin datos: no repiten contenido, ids remotos ni datos personales.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ZendeskError {
    UnknownAccount,
    UnknownScope,
    ViewIsReadOnly,
    InvalidGrant,
    PermissionDenied,
    InvalidReference,
    DestinationNotAllowed,
    InvalidDraft,
    IdempotencyConflict,
    ResponseLost,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WriteFault {
    #[default]
    None,
    /// La escritura se confirma, pero la respuesta no llega a quien llama.
    LoseResponseAfterCommit,
}

/// Lectura y escritura de tickets. Cada operación revalida la concesión.
pub trait ZendeskStore {
    fn list_tickets(&self, grant: &ZendeskGrant) -> Result<Vec<TicketSummary>, ZendeskError>;
    fn ticket(&self, grant: &ZendeskGrant, reference: &TicketRef) -> Result<Ticket, ZendeskError>;
    fn create_ticket(
        &mut self,
        grant: &ZendeskGrant,
        draft: TicketDraft,
    ) -> Result<Ticket, ZendeskError>;
    fn add_comment(
        &mut self,
        grant: &ZendeskGrant,
        reference: &TicketRef,
        draft: CommentDraft,
    ) -> Result<Comment, ZendeskError>;
}

/// Emite y revoca concesiones. Solo existe dentro del crate.
#[derive(Default)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ZendeskAuthorizer {
    _private: (),
}

#[cfg_attr(not(test), allow(dead_code))]
impl ZendeskAuthorizer {
    pub(crate) fn authorize(
        &self,
        store: &mut MemoryZendesk,
        account: &AccountRef,
        scope: Scope,
        permissions: Permissions,
    ) -> Result<ZendeskGrant, ZendeskError> {
        let state = store
            .accounts
            .get(account)
            .ok_or(ZendeskError::UnknownAccount)?;
        match &scope {
            Scope::Group(group) if !state.groups.contains(group) => {
                return Err(ZendeskError::UnknownScope);
            }
            Scope::View(view) if !state.views.contains_key(view) => {
                return Err(ZendeskError::UnknownScope);
            }
            Scope::View(_) if permissions.writes() => return Err(ZendeskError::ViewIsReadOnly),
            _ => {}
        }
        let nonce = fresh_id();
        store.grants.insert(
            nonce,
            GrantRecord {
                account: account.clone(),
                scope,
                permissions,
            },
        );
        Ok(ZendeskGrant {
            instance: store.instance,
            nonce,
        })
    }

    pub(crate) fn revoke(&self, store: &mut MemoryZendesk, grant: &ZendeskGrant) {
        if grant.instance == store.instance {
            store.grants.remove(&grant.nonce);
        }
    }
}

struct GrantRecord {
    account: AccountRef,
    scope: Scope,
    permissions: Permissions,
}

/// Resultado de revalidar una concesión: cuenta, grupos visibles y grupo de escritura.
struct Access {
    account: AccountRef,
    groups: BTreeSet<String>,
    write_group: Option<String>,
}

#[derive(Default)]
struct AccountState {
    groups: BTreeSet<String>,
    views: BTreeMap<String, BTreeSet<String>>,
    tickets: BTreeMap<String, StoredTicket>,
}

struct StoredTicket {
    reference: TicketRef,
    group_id: String,
    subject: String,
    requester: Requester,
    comments: Vec<Comment>,
    comment_requests: BTreeMap<String, (CommentDraft, CommentRef)>,
}

impl StoredTicket {
    fn summary(&self) -> TicketSummary {
        TicketSummary {
            reference: self.reference,
            group_id: self.group_id.clone(),
            subject: self.subject.clone(),
        }
    }

    fn ticket(&self) -> Ticket {
        Ticket {
            reference: self.reference,
            group_id: self.group_id.clone(),
            subject: self.subject.clone(),
            requester: self.requester.clone(),
            comments: self.comments.clone(),
        }
    }
}

/// Doble determinista, con concesiones registradas en esta instancia y revocables.
pub struct MemoryZendesk {
    instance: u64,
    accounts: BTreeMap<AccountRef, AccountState>,
    /// Referencia opaca de ticket → (cuenta, id remoto sintético).
    references: BTreeMap<u64, (AccountRef, String)>,
    /// (cuenta, request_id) → (borrador aprobado, id remoto creado).
    ticket_requests: BTreeMap<(AccountRef, String), (TicketDraft, String)>,
    grants: BTreeMap<u64, GrantRecord>,
    fault: WriteFault,
    next_created: u64,
}

impl Default for MemoryZendesk {
    fn default() -> Self {
        Self {
            instance: fresh_id(),
            accounts: BTreeMap::new(),
            references: BTreeMap::new(),
            ticket_requests: BTreeMap::new(),
            grants: BTreeMap::new(),
            fault: WriteFault::None,
            next_created: 0,
        }
    }
}

redact_debug!(MemoryZendesk);

impl MemoryZendesk {
    /// Añade un grupo sintético; crea la cuenta si no existía.
    pub fn add_group(&mut self, account: &AccountRef, group: &str) {
        self.accounts
            .entry(account.clone())
            .or_default()
            .groups
            .insert(group.to_owned());
    }

    /// Añade una vista que muestra los tickets de grupos ya existentes.
    pub fn add_view<'a>(
        &mut self,
        account: &AccountRef,
        view: &str,
        groups: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ZendeskError> {
        let state = self
            .accounts
            .get_mut(account)
            .ok_or(ZendeskError::UnknownAccount)?;
        let groups: BTreeSet<String> = groups.into_iter().map(str::to_owned).collect();
        if !groups.is_subset(&state.groups) {
            return Err(ZendeskError::UnknownScope);
        }
        state.views.insert(view.to_owned(), groups);
        Ok(())
    }

    pub fn add_ticket(
        &mut self,
        account: &AccountRef,
        seed: TicketSeed,
    ) -> Result<TicketRef, ZendeskError> {
        let state = self
            .accounts
            .get_mut(account)
            .ok_or(ZendeskError::UnknownAccount)?;
        if !state.groups.contains(&seed.group_id) {
            return Err(ZendeskError::UnknownScope);
        }
        if state.tickets.contains_key(&seed.id) {
            return Err(ZendeskError::InvalidDraft);
        }
        let reference = TicketRef(fresh_id());
        let comments = seed
            .comments
            .into_iter()
            .map(|body| Comment {
                reference: CommentRef(fresh_id()),
                body,
                public: true,
            })
            .collect();
        state.tickets.insert(
            seed.id.clone(),
            StoredTicket {
                reference,
                group_id: seed.group_id,
                subject: seed.subject,
                requester: seed.requester,
                comments,
                comment_requests: BTreeMap::new(),
            },
        );
        self.references
            .insert(reference.0, (account.clone(), seed.id));
        Ok(reference)
    }

    /// Retira un grupo: las concesiones que dependen de él dejan de valer.
    pub fn archive_group(&mut self, account: &AccountRef, group: &str) {
        if let Some(state) = self.accounts.get_mut(account) {
            state.groups.remove(group);
        }
    }

    pub fn inject_fault(&mut self, fault: WriteFault) {
        self.fault = fault;
    }

    pub fn ticket_count(&self) -> usize {
        self.accounts.values().map(|s| s.tickets.len()).sum()
    }

    pub fn comment_count(&self) -> usize {
        self.accounts
            .values()
            .flat_map(|s| s.tickets.values())
            .map(|t| t.comments.len())
            .sum()
    }

    /// Revalida la concesión antes de tocar ningún dato de la cuenta.
    fn access(&self, grant: &ZendeskGrant, operation: Operation) -> Result<Access, ZendeskError> {
        if grant.instance != self.instance {
            return Err(ZendeskError::InvalidGrant);
        }
        let record = self
            .grants
            .get(&grant.nonce)
            .ok_or(ZendeskError::InvalidGrant)?;
        if !record.permissions.allows(operation) {
            return Err(ZendeskError::PermissionDenied);
        }
        let state = self
            .accounts
            .get(&record.account)
            .ok_or(ZendeskError::InvalidGrant)?;
        let (groups, write_group) = match &record.scope {
            Scope::Group(group) if state.groups.contains(group) => {
                (BTreeSet::from([group.clone()]), Some(group.clone()))
            }
            Scope::Group(_) => return Err(ZendeskError::InvalidGrant),
            Scope::View(view) => {
                let groups = state.views.get(view).ok_or(ZendeskError::InvalidGrant)?;
                (groups.intersection(&state.groups).cloned().collect(), None)
            }
        };
        Ok(Access {
            account: record.account.clone(),
            groups,
            write_group,
        })
    }

    /// Resuelve una referencia opaca dentro de la cuenta y los grupos concedidos.
    /// Fuera de ámbito responde igual que si no existiera.
    fn resolve(&self, access: &Access, reference: &TicketRef) -> Result<String, ZendeskError> {
        let (account, id) = self
            .references
            .get(&reference.0)
            .ok_or(ZendeskError::InvalidReference)?;
        if *account != access.account {
            return Err(ZendeskError::InvalidReference);
        }
        let ticket = self
            .accounts
            .get(account)
            .and_then(|state| state.tickets.get(id))
            .ok_or(ZendeskError::InvalidReference)?;
        if !access.groups.contains(&ticket.group_id) {
            return Err(ZendeskError::InvalidReference);
        }
        Ok(id.clone())
    }

    fn stored(&self, account: &AccountRef, id: &str) -> Result<&StoredTicket, ZendeskError> {
        self.accounts
            .get(account)
            .and_then(|state| state.tickets.get(id))
            .ok_or(ZendeskError::InvalidReference)
    }

    fn take_fault(&mut self) -> Result<(), ZendeskError> {
        if self.fault == WriteFault::LoseResponseAfterCommit {
            self.fault = WriteFault::None;
            return Err(ZendeskError::ResponseLost);
        }
        Ok(())
    }
}

fn blank(value: &str) -> bool {
    value.trim().is_empty()
}

impl ZendeskStore for MemoryZendesk {
    fn list_tickets(&self, grant: &ZendeskGrant) -> Result<Vec<TicketSummary>, ZendeskError> {
        let access = self.access(grant, Operation::List)?;
        let state = self
            .accounts
            .get(&access.account)
            .ok_or(ZendeskError::InvalidGrant)?;
        Ok(state
            .tickets
            .values()
            .filter(|ticket| access.groups.contains(&ticket.group_id))
            .map(StoredTicket::summary)
            .collect())
    }

    fn ticket(&self, grant: &ZendeskGrant, reference: &TicketRef) -> Result<Ticket, ZendeskError> {
        let access = self.access(grant, Operation::Read)?;
        let id = self.resolve(&access, reference)?;
        Ok(self.stored(&access.account, &id)?.ticket())
    }

    fn create_ticket(
        &mut self,
        grant: &ZendeskGrant,
        draft: TicketDraft,
    ) -> Result<Ticket, ZendeskError> {
        let access = self.access(grant, Operation::CreateTicket)?;
        if access.write_group.as_deref() != Some(draft.group_id.as_str()) {
            return Err(ZendeskError::DestinationNotAllowed);
        }
        if blank(&draft.request_id)
            || blank(&draft.subject)
            || blank(&draft.first_comment)
            || blank(&draft.requester.email)
        {
            return Err(ZendeskError::InvalidDraft);
        }
        let key = (access.account.clone(), draft.request_id.clone());
        if let Some((approved, id)) = self.ticket_requests.get(&key) {
            if *approved != draft {
                return Err(ZendeskError::IdempotencyConflict);
            }
            return Ok(self.stored(&access.account, id)?.ticket());
        }

        // Todo validado: a partir de aquí la escritura es completa o no ocurre.
        let state = self
            .accounts
            .get_mut(&access.account)
            .ok_or(ZendeskError::InvalidGrant)?;
        let id = loop {
            self.next_created += 1;
            let candidate = format!("creado-{}", self.next_created);
            if !state.tickets.contains_key(&candidate) {
                break candidate;
            }
        };
        let stored = StoredTicket {
            reference: TicketRef(fresh_id()),
            group_id: draft.group_id.clone(),
            subject: draft.subject.clone(),
            requester: draft.requester.clone(),
            comments: vec![Comment {
                reference: CommentRef(fresh_id()),
                body: draft.first_comment.clone(),
                public: true,
            }],
            comment_requests: BTreeMap::new(),
        };
        let ticket = stored.ticket();
        state.tickets.insert(id.clone(), stored);
        self.references
            .insert(ticket.reference.0, (access.account.clone(), id.clone()));
        self.ticket_requests.insert(key, (draft, id));
        self.take_fault()?;
        Ok(ticket)
    }

    fn add_comment(
        &mut self,
        grant: &ZendeskGrant,
        reference: &TicketRef,
        draft: CommentDraft,
    ) -> Result<Comment, ZendeskError> {
        let access = self.access(grant, Operation::AddComment)?;
        let id = self.resolve(&access, reference)?;
        if access.write_group.is_none() {
            return Err(ZendeskError::DestinationNotAllowed);
        }
        if blank(&draft.request_id) || blank(&draft.body) {
            return Err(ZendeskError::InvalidDraft);
        }
        let ticket = self
            .accounts
            .get_mut(&access.account)
            .and_then(|state| state.tickets.get_mut(&id))
            .ok_or(ZendeskError::InvalidReference)?;
        if let Some((approved, comment_ref)) = ticket.comment_requests.get(&draft.request_id) {
            if *approved != draft {
                return Err(ZendeskError::IdempotencyConflict);
            }
            return ticket
                .comments
                .iter()
                .find(|comment| comment.reference == *comment_ref)
                .cloned()
                .ok_or(ZendeskError::InvalidReference);
        }
        let comment = Comment {
            reference: CommentRef(fresh_id()),
            body: draft.body.clone(),
            public: draft.public,
        };
        ticket.comments.push(comment.clone());
        ticket
            .comment_requests
            .insert(draft.request_id.clone(), (draft, comment.reference));
        self.take_fault()?;
        Ok(comment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Permissions = Permissions {
        list: true,
        read: true,
        create_ticket: true,
        add_comment: true,
    };
    const READ: Permissions = Permissions {
        list: true,
        read: true,
        create_ticket: false,
        add_comment: false,
    };

    fn requester(name: &str) -> Requester {
        Requester {
            name: name.into(),
            email: format!("{name}@ejemplo.invalid"),
        }
    }

    fn seed(id: &str, group: &str, subject: &str) -> TicketSeed {
        TicketSeed {
            id: id.into(),
            group_id: group.into(),
            subject: subject.into(),
            requester: requester("cliente"),
            comments: vec!["primer mensaje sintético".into()],
        }
    }

    fn draft(request_id: &str, group: &str) -> TicketDraft {
        TicketDraft {
            request_id: request_id.into(),
            group_id: group.into(),
            subject: "Pedido sin entregar".into(),
            requester: requester("cliente"),
            first_comment: "No ha llegado el pedido de prueba".into(),
        }
    }

    fn comment(request_id: &str, body: &str) -> CommentDraft {
        CommentDraft {
            request_id: request_id.into(),
            body: body.into(),
            public: false,
        }
    }

    /// Cuenta «demo» con grupos soporte/ventas/legal y una vista sobre soporte y ventas.
    fn fixture() -> (MemoryZendesk, AccountRef, [TicketRef; 3]) {
        let account = AccountRef::from_local_fixture("demo-sintetico");
        let mut store = MemoryZendesk::default();
        for group in ["soporte", "ventas", "legal"] {
            store.add_group(&account, group);
        }
        store
            .add_view(&account, "abiertos", ["soporte", "ventas"])
            .unwrap();
        let refs = [
            store
                .add_ticket(&account, seed("t-1", "soporte", "Uno"))
                .unwrap(),
            store
                .add_ticket(&account, seed("t-2", "ventas", "Dos"))
                .unwrap(),
            store
                .add_ticket(&account, seed("t-3", "legal", "Tres"))
                .unwrap(),
        ];
        (store, account, refs)
    }

    fn grant(
        store: &mut MemoryZendesk,
        account: &AccountRef,
        scope: Scope,
        permissions: Permissions,
    ) -> ZendeskGrant {
        ZendeskAuthorizer::default()
            .authorize(store, account, scope, permissions)
            .unwrap()
    }

    fn subjects(list: Vec<TicketSummary>) -> Vec<String> {
        list.into_iter().map(|t| t.subject).collect()
    }

    #[test]
    fn group_and_view_grants_only_expose_their_tickets() {
        let (mut store, account, [t1, t2, t3]) = fixture();
        let group = grant(&mut store, &account, Scope::Group("soporte".into()), READ);
        assert_eq!(subjects(store.list_tickets(&group).unwrap()), ["Uno"]);
        assert_eq!(store.ticket(&group, &t1).unwrap().comments.len(), 1);
        assert_eq!(
            store.ticket(&group, &t2),
            Err(ZendeskError::InvalidReference)
        );

        let view = grant(&mut store, &account, Scope::View("abiertos".into()), READ);
        assert_eq!(subjects(store.list_tickets(&view).unwrap()), ["Uno", "Dos"]);
        assert!(store.ticket(&view, &t2).is_ok());
        assert_eq!(
            store.ticket(&view, &t3),
            Err(ZendeskError::InvalidReference)
        );
    }

    #[test]
    fn accounts_are_isolated_even_with_equal_remote_ids() {
        let a = AccountRef::from_local_fixture("cuenta-a");
        let b = AccountRef::from_local_fixture("cuenta-b");
        let mut store = MemoryZendesk::default();
        store.add_group(&a, "soporte");
        store.add_group(&b, "soporte");
        let ra = store
            .add_ticket(&a, seed("id-igual", "soporte", "De A"))
            .unwrap();
        let rb = store
            .add_ticket(&b, seed("id-igual", "soporte", "De B"))
            .unwrap();
        assert!(ra != rb);

        let ga = grant(&mut store, &a, Scope::Group("soporte".into()), ALL);
        assert_eq!(subjects(store.list_tickets(&ga).unwrap()), ["De A"]);
        assert_eq!(store.ticket(&ga, &rb), Err(ZendeskError::InvalidReference));
        assert_eq!(
            store.add_comment(&ga, &rb, comment("c-1", "intruso")),
            Err(ZendeskError::InvalidReference)
        );
        assert_eq!(store.comment_count(), 2);

        // El mismo request_id en otra cuenta crea un ticket distinto.
        let gb = grant(&mut store, &b, Scope::Group("soporte".into()), ALL);
        let created_a = store.create_ticket(&ga, draft("r-1", "soporte")).unwrap();
        let created_b = store.create_ticket(&gb, draft("r-1", "soporte")).unwrap();
        assert!(created_a.reference != created_b.reference);
        assert_eq!(
            store.ticket(&gb, &created_a.reference),
            Err(ZendeskError::InvalidReference)
        );
    }

    #[test]
    fn operations_need_their_own_permission_and_denials_have_no_effect() {
        let (mut store, account, [t1, ..]) = fixture();
        let list_only = grant(
            &mut store,
            &account,
            Scope::Group("soporte".into()),
            Permissions {
                list: true,
                ..Permissions::default()
            },
        );
        assert!(store.list_tickets(&list_only).is_ok());
        assert_eq!(
            store.ticket(&list_only, &t1),
            Err(ZendeskError::PermissionDenied)
        );

        let read_only = grant(&mut store, &account, Scope::Group("soporte".into()), READ);
        assert_eq!(
            store.create_ticket(&read_only, draft("r-1", "soporte")),
            Err(ZendeskError::PermissionDenied)
        );
        assert_eq!(
            store.add_comment(&read_only, &t1, comment("c-1", "hola")),
            Err(ZendeskError::PermissionDenied)
        );

        let create_only = grant(
            &mut store,
            &account,
            Scope::Group("soporte".into()),
            Permissions {
                create_ticket: true,
                ..Permissions::default()
            },
        );
        assert_eq!(
            store.list_tickets(&create_only),
            Err(ZendeskError::PermissionDenied)
        );
        assert_eq!(
            store.add_comment(&create_only, &t1, comment("c-1", "hola")),
            Err(ZendeskError::PermissionDenied)
        );
        assert_eq!((store.ticket_count(), store.comment_count()), (3, 3));
    }

    #[test]
    fn unauthorized_destinations_are_rejected_without_effects() {
        let (mut store, account, [_, t2, _]) = fixture();
        let support = grant(&mut store, &account, Scope::Group("soporte".into()), ALL);
        assert_eq!(
            store.create_ticket(&support, draft("r-1", "legal")),
            Err(ZendeskError::DestinationNotAllowed)
        );
        assert_eq!(
            store.create_ticket(&support, draft("r-2", "inexistente")),
            Err(ZendeskError::DestinationNotAllowed)
        );
        assert_eq!(
            store.add_comment(&support, &t2, comment("c-1", "otro grupo")),
            Err(ZendeskError::InvalidReference)
        );
        assert_eq!((store.ticket_count(), store.comment_count()), (3, 3));

        // El request_id rechazado no queda reservado.
        assert!(
            store
                .create_ticket(&support, draft("r-1", "soporte"))
                .is_ok()
        );
    }

    #[test]
    fn views_are_read_only_and_unknown_scopes_cannot_be_granted() {
        let (mut store, account, _) = fixture();
        let auth = ZendeskAuthorizer::default();
        for permissions in [
            Permissions {
                create_ticket: true,
                ..READ
            },
            Permissions {
                add_comment: true,
                ..READ
            },
        ] {
            assert_eq!(
                auth.authorize(
                    &mut store,
                    &account,
                    Scope::View("abiertos".into()),
                    permissions
                )
                .err(),
                Some(ZendeskError::ViewIsReadOnly)
            );
        }
        assert_eq!(
            auth.authorize(&mut store, &account, Scope::Group("nada".into()), READ)
                .err(),
            Some(ZendeskError::UnknownScope)
        );
        assert_eq!(
            auth.authorize(&mut store, &account, Scope::View("nada".into()), READ)
                .err(),
            Some(ZendeskError::UnknownScope)
        );
        assert_eq!(
            auth.authorize(
                &mut store,
                &AccountRef::from_local_fixture("otra-cuenta"),
                Scope::Group("soporte".into()),
                READ
            )
            .err(),
            Some(ZendeskError::UnknownAccount)
        );
        assert!(store.grants.is_empty());
    }

    #[test]
    fn grants_are_revalidated_on_every_call() {
        let (mut store, account, [t1, ..]) = fixture();
        let auth = ZendeskAuthorizer::default();
        let revoked = grant(&mut store, &account, Scope::Group("soporte".into()), ALL);
        let created = store
            .create_ticket(&revoked, draft("r-1", "soporte"))
            .unwrap();
        auth.revoke(&mut store, &revoked);
        assert_eq!(
            store.list_tickets(&revoked),
            Err(ZendeskError::InvalidGrant)
        );
        assert_eq!(store.ticket(&revoked, &t1), Err(ZendeskError::InvalidGrant));
        // Ni siquiera un reintento idempotente pasa con la concesión revocada.
        assert_eq!(
            store.create_ticket(&revoked, draft("r-1", "soporte")),
            Err(ZendeskError::InvalidGrant)
        );

        let group = grant(&mut store, &account, Scope::Group("ventas".into()), ALL);
        let view = grant(&mut store, &account, Scope::View("abiertos".into()), READ);
        store.archive_group(&account, "ventas");
        assert_eq!(store.list_tickets(&group), Err(ZendeskError::InvalidGrant));
        assert_eq!(
            subjects(store.list_tickets(&view).unwrap()),
            ["Pedido sin entregar", "Uno"]
        );
        assert!(store.ticket(&view, &created.reference).is_ok());

        let mut other = MemoryZendesk::default();
        other.add_group(&account, "soporte");
        assert_eq!(other.list_tickets(&view), Err(ZendeskError::InvalidGrant));
        auth.revoke(&mut other, &view);
        assert!(store.list_tickets(&view).is_ok());
    }

    #[test]
    fn lost_response_retry_returns_committed_ticket_without_duplicate() {
        let (mut store, account, _) = fixture();
        let g = grant(&mut store, &account, Scope::Group("soporte".into()), ALL);
        store.inject_fault(WriteFault::LoseResponseAfterCommit);
        assert_eq!(
            store.create_ticket(&g, draft("r-1", "soporte")),
            Err(ZendeskError::ResponseLost)
        );
        assert_eq!(store.ticket_count(), 4);
        let retried = store.create_ticket(&g, draft("r-1", "soporte")).unwrap();
        let again = store.create_ticket(&g, draft("r-1", "soporte")).unwrap();
        assert!(retried.reference == again.reference);
        assert_eq!(retried.comments.len(), 1);
        assert_eq!((store.ticket_count(), store.comment_count()), (4, 4));

        let mut changed = draft("r-1", "soporte");
        changed.subject = "Otro asunto".into();
        assert_eq!(
            store.create_ticket(&g, changed),
            Err(ZendeskError::IdempotencyConflict)
        );
        assert_eq!((store.ticket_count(), store.comment_count()), (4, 4));
    }

    #[test]
    fn comments_are_idempotent_and_retry_after_lost_response() {
        let (mut store, account, [t1, ..]) = fixture();
        let g = grant(&mut store, &account, Scope::Group("soporte".into()), ALL);
        store.inject_fault(WriteFault::LoseResponseAfterCommit);
        assert_eq!(
            store.add_comment(&g, &t1, comment("c-1", "respuesta")),
            Err(ZendeskError::ResponseLost)
        );
        let retried = store
            .add_comment(&g, &t1, comment("c-1", "respuesta"))
            .unwrap();
        assert_eq!(store.ticket(&g, &t1).unwrap().comments.len(), 2);
        assert!(store.ticket(&g, &t1).unwrap().comments[1] == retried);
        assert_eq!(
            store.add_comment(&g, &t1, comment("c-1", "otra respuesta")),
            Err(ZendeskError::IdempotencyConflict)
        );
        assert_eq!(store.comment_count(), 4);
    }

    #[test]
    fn revoked_grant_rejects_retry_after_lost_write_response() {
        let (mut store, account, _) = fixture();
        let auth = ZendeskAuthorizer::default();
        let g = grant(&mut store, &account, Scope::Group("soporte".into()), ALL);
        let original_count = store.ticket_count();
        store.inject_fault(WriteFault::LoseResponseAfterCommit);

        assert_eq!(
            store.create_ticket(&g, draft("r-revocado", "soporte")),
            Err(ZendeskError::ResponseLost)
        );
        assert_eq!(store.ticket_count(), original_count + 1);

        auth.revoke(&mut store, &g);
        assert_eq!(
            store.create_ticket(&g, draft("r-revocado", "soporte")),
            Err(ZendeskError::InvalidGrant)
        );
        assert_eq!(store.ticket_count(), original_count + 1);
    }

    #[test]
    fn invalid_drafts_leave_no_ticket_comment_or_reservation() {
        let (mut store, account, [t1, ..]) = fixture();
        let g = grant(&mut store, &account, Scope::Group("soporte".into()), ALL);
        let mut bad = draft("r-1", "soporte");
        bad.first_comment = "   ".into();
        assert_eq!(
            store.create_ticket(&g, bad),
            Err(ZendeskError::InvalidDraft)
        );
        let mut bad = draft("r-1", "soporte");
        bad.requester.email.clear();
        assert_eq!(
            store.create_ticket(&g, bad),
            Err(ZendeskError::InvalidDraft)
        );
        assert_eq!(
            store.create_ticket(&g, draft(" ", "soporte")),
            Err(ZendeskError::InvalidDraft)
        );
        assert_eq!(
            store.add_comment(&g, &t1, comment("c-1", "")),
            Err(ZendeskError::InvalidDraft)
        );
        assert_eq!((store.ticket_count(), store.comment_count()), (3, 3));
        assert!(store.ticket_requests.is_empty());
        assert!(store.create_ticket(&g, draft("r-1", "soporte")).is_ok());
        assert!(
            store
                .add_comment(&g, &t1, comment("c-1", "ahora sí"))
                .is_ok()
        );
    }

    #[test]
    fn debug_output_hides_personal_data_content_and_identifiers() {
        let sentinels = [
            "SUBDOMINIO-CENTINELA",
            "GRUPO-CENTINELA",
            "VISTA-CENTINELA",
            "ID-REMOTO-CENTINELA",
            "ASUNTO-CENTINELA",
            "NOMBRE-CENTINELA",
            "CORREO-CENTINELA",
            "CUERPO-CENTINELA",
            "PETICION-CENTINELA",
        ];
        let account = AccountRef::from_local_fixture("SUBDOMINIO-CENTINELA");
        let mut store = MemoryZendesk::default();
        store.add_group(&account, "GRUPO-CENTINELA");
        store
            .add_view(&account, "VISTA-CENTINELA", ["GRUPO-CENTINELA"])
            .unwrap();
        let person = Requester {
            name: "NOMBRE-CENTINELA".into(),
            email: "CORREO-CENTINELA".into(),
        };
        let ticket_seed = TicketSeed {
            id: "ID-REMOTO-CENTINELA".into(),
            group_id: "GRUPO-CENTINELA".into(),
            subject: "ASUNTO-CENTINELA".into(),
            requester: person.clone(),
            comments: vec!["CUERPO-CENTINELA".into()],
        };
        let reference = store.add_ticket(&account, ticket_seed.clone()).unwrap();
        let g = grant(
            &mut store,
            &account,
            Scope::Group("GRUPO-CENTINELA".into()),
            ALL,
        );
        let ticket_draft = TicketDraft {
            request_id: "PETICION-CENTINELA".into(),
            group_id: "GRUPO-CENTINELA".into(),
            subject: "ASUNTO-CENTINELA".into(),
            requester: person.clone(),
            first_comment: "CUERPO-CENTINELA".into(),
        };
        let comment_draft = CommentDraft {
            request_id: "PETICION-CENTINELA".into(),
            body: "CUERPO-CENTINELA".into(),
            public: true,
        };
        let created = store.create_ticket(&g, ticket_draft.clone()).unwrap();
        let added = store
            .add_comment(&g, &reference, comment_draft.clone())
            .unwrap();
        let conflict = store
            .create_ticket(
                &g,
                TicketDraft {
                    subject: "OTRO".into(),
                    ..ticket_draft.clone()
                },
            )
            .unwrap_err();

        let rendered = [
            format!("{account:?}"),
            format!("{reference:?}"),
            format!("{:?}", Scope::Group("GRUPO-CENTINELA".into())),
            format!("{:?}", Scope::View("VISTA-CENTINELA".into())),
            format!("{person:?}"),
            format!("{ticket_seed:?}"),
            format!("{ticket_draft:?}"),
            format!("{comment_draft:?}"),
            format!("{created:?}"),
            format!("{added:?}"),
            format!("{:?}", store.list_tickets(&g).unwrap()),
            format!("{:?}", store.ticket(&g, &reference).unwrap()),
            format!("{conflict:?}"),
            format!("{g:?}"),
            format!("{store:?}"),
        ];
        for text in &rendered {
            for sentinel in sentinels {
                assert!(!text.contains(sentinel), "{sentinel} visible en Debug");
            }
        }
    }
}
