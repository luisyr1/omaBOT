//! Contrato local de Brevo: listas, contactos y borradores de campaña.
//!
//! Este módulo solo define el contrato y un doble determinista en memoria. **No** hay
//! integración real con Brevo: ni API, ni transporte de red, ni claves, ni gestión de
//! credenciales. Los datos de las pruebas son sintéticos. El contrato **nunca envía**:
//! los borradores se quedan en estado [`CampaignStatus::Draft`] y no hay operación de
//! envío ni de programación.
//!
//! # Fronteras
//!
//! - `BrevoAuthorizer` es lo único que emite concesiones ([`BrevoGrant`]) y **no forma
//!   parte de la API pública**: es interno del crate, que es el lado de confianza. Fuera
//!   del crate no se puede nombrar, crear, configurar ni pedirle concesiones, así que su
//!   política no la puede fijar el mismo consumidor al que limita. Cada concesión es
//!   opaca, queda registrada en su instancia y va ligada a una cuenta, una selección de
//!   listas y un permiso. La política, fijada al crearlo, concede permisos por cuenta
//!   **y lista**: no emite concesiones para listas fuera de ella, aunque quien pide
//!   fabrique un [`ListRef`] de una lista que existe.
//! - [`BrevoClient`] y las [`BrevoGrant`] ya emitidas son lo único que recibe el
//!   consumidor. El cliente solo lo crea el autorizador, no puede emitir concesiones y
//!   exige y revalida una concesión registrada en **cada** operación, antes de tocar el
//!   origen de datos.
//! - [`MemoryBrevo`] es el doble. Solo se puede sembrar; no expone ninguna lectura ni
//!   escritura pública ni se puede convertir en cliente desde fuera del crate: se usa
//!   únicamente a través de un [`BrevoClient`] que entrega el lado de confianza.
//! - Las referencias ([`AccountId`], [`ListRef`], [`ContactRef`], [`DraftRef`]) son
//!   opacas: los IDs del proveedor se quedan dentro del módulo y su `Debug` está
//!   redactado, igual que el de los contactos.
//! - La creación de borradores es idempotente por cuenta y clave, ligada a la carga: la
//!   misma clave con la misma carga devuelve el mismo borrador; con otra carga se rechaza
//!   sin efectos.
//!
//! Uso desde el consumidor, que recibe del lado de confianza el cliente y una concesión ya
//! emitida:
//!
//! ```
//! use omabotd::brevo::{
//!     AccountId, BrevoClient, BrevoError, BrevoGrant, CampaignDraft, DraftRequest, ListRef,
//! };
//! fn prepare_newsletter(
//!     client: &BrevoClient,
//!     grant: &BrevoGrant,
//!     account: &AccountId,
//!     list: ListRef,
//! ) -> Result<CampaignDraft, BrevoError> {
//!     let request = DraftRequest {
//!         idempotency_key: "peticion-1".into(),
//!         list,
//!         subject: "Asunto sintético".into(),
//!         sender_name: "Remitente ficticio".into(),
//!         html_content: "<p>Hola</p>".into(),
//!     };
//!     client.create_campaign_draft(grant, account, request)
//! }
//! ```
//!
//! El consumidor no puede crear ni configurar el autorizador:
//!
//! ```compile_fail
//! use omabotd::brevo::{AccountId, BrevoAuthorizer, ListRef, Permission};
//! let account = AccountId::new("a").unwrap();
//! let list = ListRef::new("l").unwrap();
//! let _ = BrevoAuthorizer::new([(account, list, vec![Permission::WriteDrafts])]);
//! ```
//!
//! Ni autoautorizarse una lista fabricada, aunque exista en el doble:
//!
//! ```compile_fail
//! use omabotd::brevo::{AccountId, ListRef, Permission, Selection};
//! let account = AccountId::new("a").unwrap();
//! let fabricated = ListRef::new("lista-no-concedida").unwrap();
//! let _ = omabotd::brevo::BrevoAuthorizer::new([(
//!     account.clone(),
//!     fabricated.clone(),
//!     vec![Permission::ReadContacts],
//! )])
//! .authorize(&account, Selection::new([fabricated]), Permission::ReadContacts);
//! ```
//!
//! Ni convertir un doble que siembra él mismo en un cliente:
//!
//! ```compile_fail
//! use omabotd::brevo::{BrevoClient, MemoryBrevo};
//! let _: BrevoClient = MemoryBrevo::default().into();
//! ```
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::brevo::{AccountId, MemoryBrevo};
//! let memory = MemoryBrevo::default();
//! let _ = memory.lists(&AccountId::new("a").unwrap());
//! ```
//!
//! El consumidor no puede fabricar una concesión:
//!
//! ```compile_fail
//! use omabotd::brevo::BrevoGrant;
//! let _ = BrevoGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni montar un cliente sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::brevo::{BrevoClient, MemoryBrevo};
//! let _ = BrevoClient { source: std::sync::Mutex::new(Box::new(MemoryBrevo::default())) };
//! ```
//!
//! Ni emitir concesiones desde el cliente:
//!
//! ```compile_fail
//! use omabotd::brevo::{AccountId, BrevoClient, ListRef, Permission, Selection};
//! fn escalate(client: &BrevoClient) {
//!     let account = AccountId::new("a").unwrap();
//!     let selection = Selection::new([ListRef::new("l").unwrap()]);
//!     let _ = client.authorize(&account, selection, Permission::ReadLists);
//! }
//! ```
//!
//! Ni enviar ni programar una campaña: el contrato no tiene esa operación.
//!
//! ```compile_fail
//! use omabotd::brevo::{AccountId, BrevoClient};
//! fn send(client: &BrevoClient) {
//!     let _ = client.send_campaign(&AccountId::new("a").unwrap());
//! }
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

fn checked_id(value: String, max: usize) -> Result<String, BrevoError> {
    if value.trim().is_empty() || value.len() > max {
        return Err(BrevoError::InvalidId);
    }
    Ok(value)
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountId(String);

impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountId([oculto])")
    }
}

impl AccountId {
    pub fn new(value: impl Into<String>) -> Result<Self, BrevoError> {
        checked_id(value.into(), 128).map(Self)
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ListRef(String);

impl fmt::Debug for ListRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ListRef([oculta])")
    }
}

impl ListRef {
    pub fn new(value: impl Into<String>) -> Result<Self, BrevoError> {
        checked_id(value.into(), 256).map(Self)
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ContactRef(String);

impl fmt::Debug for ContactRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactRef([oculta])")
    }
}

impl ContactRef {
    pub fn new(value: impl Into<String>) -> Result<Self, BrevoError> {
        checked_id(value.into(), 256).map(Self)
    }
}

/// Referencia opaca a un borrador. Solo la genera el origen de datos al crearlo.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct DraftRef(String);

impl fmt::Debug for DraftRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DraftRef([oculta])")
    }
}

/// Selección explícita de listas permitidas para una operación.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection(BTreeSet<ListRef>);

impl Selection {
    pub fn new(lists: impl IntoIterator<Item = ListRef>) -> Self {
        Self(lists.into_iter().collect())
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    ReadLists,
    ReadContacts,
    WriteDrafts,
}

/// Prueba opaca de autorización. Solo la emite el autorizador interno del crate; el
/// consumidor no puede construirla, clonarla, alterarla ni serializarla. Lo que autoriza
/// (cuenta, selección y permiso) vive en el registro de la instancia que la emitió.
pub struct BrevoGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for BrevoGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BrevoGrant([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct ContactList {
    pub reference: ListRef,
    pub name: String,
}
impl fmt::Debug for ContactList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactList([redacted])")
    }
}

/// Contacto de una lista. Su `Debug` no muestra ningún dato personal.
#[derive(Clone, Eq, PartialEq)]
pub struct Contact {
    pub reference: ContactRef,
    pub email: String,
    pub first_name: String,
}

impl fmt::Debug for Contact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Contact([oculto])")
    }
}

/// Petición de borrador. `idempotency_key` identifica la petición dentro de la cuenta;
/// el resto de campos es la carga a la que queda ligada.
#[derive(Clone, Eq, PartialEq)]
pub struct DraftRequest {
    pub idempotency_key: String,
    pub list: ListRef,
    pub subject: String,
    pub sender_name: String,
    pub html_content: String,
}

impl fmt::Debug for DraftRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DraftRequest([oculto])")
    }
}

/// Estado de una campaña en el contrato. Solo existe el borrador: no hay envío.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CampaignStatus {
    Draft,
}

#[derive(Clone, Eq, PartialEq)]
pub struct CampaignDraft {
    pub reference: DraftRef,
    pub list: ListRef,
    pub subject: String,
    pub status: CampaignStatus,
}
impl fmt::Debug for CampaignDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CampaignDraft")
            .field("reference", &"[redacted]")
            .field("list", &"[redacted]")
            .field("subject", &"[redacted]")
            .field("status", &self.status)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BrevoError {
    InvalidId,
    InvalidDraft,
    PermissionDenied,
    ListNotSelected,
    UnknownList,
    InvalidGrant,
    IdempotencyConflict,
}

/// Lo que autoriza una concesión emitida.
struct GrantScope {
    account: AccountId,
    selection: Selection,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que escribe)
/// y sus clientes (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    /// Valida la concesión para la cuenta y el permiso, y, si se indica, que la lista
    /// esté en la selección. Devuelve la selección autorizada.
    fn validate(
        &self,
        grant: &BrevoGrant,
        account: &AccountId,
        permission: Permission,
        list: Option<&ListRef>,
    ) -> Result<Selection, BrevoError> {
        if grant.instance != self.instance {
            return Err(BrevoError::InvalidGrant);
        }
        let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let scope = grants.get(&grant.nonce).ok_or(BrevoError::InvalidGrant)?;
        if scope.account != *account || scope.permission != permission {
            return Err(BrevoError::InvalidGrant);
        }
        if list.is_some_and(|list| !scope.selection.0.contains(list)) {
            return Err(BrevoError::ListNotSelected);
        }
        Ok(scope.selection.clone())
    }
}

/// Origen de datos interno del cliente. Es privado del módulo: nadie de fuera puede
/// implementarlo ni llamarlo, así que no hay operación sin concesión.
trait Source: Send {
    fn fetch_lists(&mut self, account: &AccountId, selection: &Selection) -> Vec<ContactList>;
    fn fetch_contacts(
        &mut self,
        account: &AccountId,
        list: &ListRef,
    ) -> Result<Vec<Contact>, BrevoError>;
    fn store_draft(
        &mut self,
        account: &AccountId,
        request: DraftRequest,
    ) -> Result<CampaignDraft, BrevoError>;
}

/// Autoriza operaciones con selección explícita de listas y emite concesiones registradas.
///
/// Es el lado de confianza y por eso es interno del crate: su política (qué permisos tiene
/// cada lista de cada cuenta) se fija al crearlo y no cambia. Al consumidor solo se le
/// entrega el [`BrevoClient`] y las concesiones ya emitidas, nunca el autorizador. En este
/// corte aún no hay cableado del daemon que lo use; de momento solo lo usan las pruebas.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct BrevoAuthorizer {
    policy: BTreeMap<(AccountId, ListRef), BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for BrevoAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BrevoAuthorizer([oculto])")
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl BrevoAuthorizer {
    /// Crea el autorizador con su política: cada entrada concede permisos sobre una lista
    /// concreta de una cuenta. Una lista que no aparece aquí no se puede autorizar, aunque
    /// la cuenta tenga ese permiso en otras listas.
    pub(crate) fn new(
        policy: impl IntoIterator<Item = (AccountId, ListRef, Vec<Permission>)>,
    ) -> Self {
        let mut allowed: BTreeMap<(AccountId, ListRef), BTreeSet<Permission>> = BTreeMap::new();
        for (account, list, permissions) in policy {
            allowed
                .entry((account, list))
                .or_default()
                .extend(permissions);
        }
        Self {
            policy: allowed,
            registry: Arc::new(Registry {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// Emite una concesión si **todas** las listas de la selección tienen el permiso en la
    /// política de esta cuenta. Una selección vacía, o con una sola lista no concedida
    /// (exista o no en el proveedor), se rechaza con el mismo error y sin registrar nada.
    pub(crate) fn authorize(
        &self,
        account: &AccountId,
        selection: Selection,
        permission: Permission,
    ) -> Result<BrevoGrant, BrevoError> {
        let allowed = |list: &ListRef| {
            self.policy
                .get(&(account.clone(), list.clone()))
                .is_some_and(|p| p.contains(&permission))
        };
        if selection.0.is_empty() || !selection.0.iter().all(allowed) {
            return Err(BrevoError::PermissionDenied);
        }
        let nonce = self.registry.next_nonce.fetch_add(1, Ordering::Relaxed);
        self.registry
            .grants
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                nonce,
                GrantScope {
                    account: account.clone(),
                    selection,
                    permission,
                },
            );
        Ok(BrevoGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Cliente para el consumidor sobre el doble en memoria. Valida contra el registro de
    /// esta instancia; no puede emitir concesiones.
    pub(crate) fn client(&self, memory: MemoryBrevo) -> BrevoClient {
        BrevoClient {
            registry: Arc::clone(&self.registry),
            source: Mutex::new(Box::new(memory)),
        }
    }
}

/// Cliente que recibe el consumidor: exige y valida la concesión en cada operación antes
/// de tocar el origen de datos.
pub struct BrevoClient {
    registry: Arc<Registry>,
    source: Mutex<Box<dyn Source>>,
}

impl fmt::Debug for BrevoClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BrevoClient([oculto])")
    }
}

impl BrevoClient {
    fn source(&self) -> std::sync::MutexGuard<'_, Box<dyn Source>> {
        self.source.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Listas de la cuenta que están en la selección de la concesión.
    pub fn lists(
        &self,
        grant: &BrevoGrant,
        account: &AccountId,
    ) -> Result<Vec<ContactList>, BrevoError> {
        let selection = self
            .registry
            .validate(grant, account, Permission::ReadLists, None)?;
        Ok(self.source().fetch_lists(account, &selection))
    }

    /// Contactos de una lista seleccionada.
    pub fn contacts(
        &self,
        grant: &BrevoGrant,
        account: &AccountId,
        list: &ListRef,
    ) -> Result<Vec<Contact>, BrevoError> {
        self.registry
            .validate(grant, account, Permission::ReadContacts, Some(list))?;
        self.source().fetch_contacts(account, list)
    }

    /// Crea (o recupera, si la clave y la carga coinciden) un borrador de campaña. Nunca
    /// lo envía ni lo programa.
    pub fn create_campaign_draft(
        &self,
        grant: &BrevoGrant,
        account: &AccountId,
        request: DraftRequest,
    ) -> Result<CampaignDraft, BrevoError> {
        self.registry
            .validate(grant, account, Permission::WriteDrafts, Some(&request.list))?;
        if request.idempotency_key.trim().is_empty()
            || request.idempotency_key.len() > 128
            || request.subject.trim().is_empty()
            || request.sender_name.trim().is_empty()
        {
            return Err(BrevoError::InvalidDraft);
        }
        self.source().store_draft(account, request)
    }
}

/// Contadores del doble, para comprobar en pruebas que un rechazo no tiene efectos. Solo
/// cuentan; no dan acceso a los datos.
#[derive(Clone, Debug, Default)]
pub struct EffectCounter(Arc<Counters>);

#[derive(Debug, Default)]
struct Counters {
    lookups: AtomicUsize,
    drafts_written: AtomicUsize,
}

impl EffectCounter {
    /// Consultas que han llegado al doble (listas, contactos o borradores).
    pub fn lookups(&self) -> usize {
        self.0.lookups.load(Ordering::SeqCst)
    }

    /// Borradores nuevos guardados en el doble.
    pub fn drafts_written(&self) -> usize {
        self.0.drafts_written.load(Ordering::SeqCst)
    }
}

struct StoredDraft {
    request: DraftRequest,
    draft: CampaignDraft,
}

/// Doble determinista, completamente en memoria y sin efectos fuera del proceso. Solo se
/// siembra; se usa únicamente a través de [`BrevoClient`].
#[derive(Default)]
pub struct MemoryBrevo {
    lists: BTreeMap<(AccountId, ListRef), ContactList>,
    contacts: BTreeMap<(AccountId, ListRef), Vec<Contact>>,
    drafts: BTreeMap<(AccountId, String), StoredDraft>,
    next_draft: u64,
    effects: EffectCounter,
}

impl fmt::Debug for MemoryBrevo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryBrevo([oculto])")
    }
}

impl MemoryBrevo {
    pub fn insert_list(&mut self, account: AccountId, list: ContactList) {
        self.lists.insert((account, list.reference.clone()), list);
    }

    pub fn insert_contact(&mut self, account: AccountId, list: ListRef, contact: Contact) {
        self.contacts
            .entry((account, list))
            .or_default()
            .push(contact);
    }

    pub fn effect_counter(&self) -> EffectCounter {
        self.effects.clone()
    }
}

impl Source for MemoryBrevo {
    fn fetch_lists(&mut self, account: &AccountId, selection: &Selection) -> Vec<ContactList> {
        self.effects.0.lookups.fetch_add(1, Ordering::SeqCst);
        selection
            .0
            .iter()
            .filter_map(|list| self.lists.get(&(account.clone(), list.clone())).cloned())
            .collect()
    }

    fn fetch_contacts(
        &mut self,
        account: &AccountId,
        list: &ListRef,
    ) -> Result<Vec<Contact>, BrevoError> {
        self.effects.0.lookups.fetch_add(1, Ordering::SeqCst);
        let key = (account.clone(), list.clone());
        if !self.lists.contains_key(&key) {
            return Err(BrevoError::UnknownList);
        }
        Ok(self.contacts.get(&key).cloned().unwrap_or_default())
    }

    fn store_draft(
        &mut self,
        account: &AccountId,
        request: DraftRequest,
    ) -> Result<CampaignDraft, BrevoError> {
        self.effects.0.lookups.fetch_add(1, Ordering::SeqCst);
        let key = (account.clone(), request.idempotency_key.clone());
        if let Some(previous) = self.drafts.get(&key) {
            return if previous.request == request {
                Ok(previous.draft.clone())
            } else {
                Err(BrevoError::IdempotencyConflict)
            };
        }
        if !self
            .lists
            .contains_key(&(account.clone(), request.list.clone()))
        {
            return Err(BrevoError::UnknownList);
        }
        self.next_draft += 1;
        let draft = CampaignDraft {
            reference: DraftRef(format!("borrador-{}", self.next_draft)),
            list: request.list.clone(),
            subject: request.subject.clone(),
            status: CampaignStatus::Draft,
        };
        self.drafts.insert(
            key,
            StoredDraft {
                request,
                draft: draft.clone(),
            },
        );
        self.effects.0.drafts_written.fetch_add(1, Ordering::SeqCst);
        Ok(draft)
    }
}

#[cfg(test)]
#[path = "brevo_tests.rs"]
mod tests;
