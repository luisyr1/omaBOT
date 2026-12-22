//! Contrato local de ActiveCampaign (corte parcial de la issue #947): listas,
//! contactos y etiquetas en lectura, y borradores de campaña sin envío, sobre
//! un doble completamente en memoria.
//!
//! **No hay integración real con ActiveCampaign**: ni API, ni red, ni OAuth,
//! ni credenciales, ni paginación. Este módulo fija el contrato y un doble
//! determinista ([`MemoryActiveCampaign`]) con datos sintéticos para probarlo.
//! No existe ninguna operación de envío: lo único que se crea es un borrador
//! local que nunca se envía.
//!
//! # Fronteras
//!
//! - [`ActiveCampaignAuthorizer`] es lo único que emite concesiones
//!   ([`ActiveCampaignGrant`]). La concesión es opaca, queda registrada en la
//!   instancia que la emitió y va ligada a una cuenta, una selección de
//!   registros y un permiso. Nadie más puede crearla: sus campos son privados
//!   y no implementa `Clone` ni serialización.
//! - [`ActiveCampaignReader`] es lo que recibe el consumidor. Solo se obtiene
//!   del autorizador, no emite concesiones y revalida la concesión registrada
//!   (instancia, cuenta, selección y permiso) en **cada** operación.
//! - [`MemoryActiveCampaign`] es el doble: solo se siembra y se lee a través
//!   del lector; no expone lecturas directas.
//! - Las referencias ([`AccountRef`], [`ListRef`], [`ContactRef`], [`TagRef`],
//!   [`DraftRef`]) son opacas y su `Debug` está redactado.
//! - `create_draft` es idempotente ligando la clave (por cuenta) a la carga
//!   completa normalizada: la misma clave con la misma carga devuelve el mismo
//!   borrador; con otra carga (también mismo asunto y otro cuerpo) se rechaza
//!   sin efectos. La referencia del borrador la genera el doble, no sale de la
//!   clave y no alcanza borradores de otra cuenta.
//!
//! El consumidor no puede fabricar una concesión:
//!
//! ```compile_fail
//! use omabotd::activecampaign::ActiveCampaignGrant;
//! let _ = ActiveCampaignGrant { instance: 1, nonce: 1 };
//! ```
//!
//! El consumidor tampoco puede construir el autorizador ni emitir una
//! concesión por su cuenta:
//!
//! ```compile_fail
//! use omabotd::activecampaign::ActiveCampaignAuthorizer;
//! let _ = ActiveCampaignAuthorizer::new([]);
//! ```
//!
//! No puede autoemitirse una concesión:
//!
//! ```compile_fail
//! use omabotd::activecampaign::{ActiveCampaignAuthorizer, AccountRef, Permission, Selection};
//! fn issue(auth: &ActiveCampaignAuthorizer, account: &AccountRef) {
//!     let _ = auth.authorize(account, Selection::new([], [], []), Permission::ReadLists);
//! }
//! ```
//!
//! Una lectura exige una concesión:
//!
//! ```compile_fail
//! use omabotd::activecampaign::{ActiveCampaignReader, AccountRef, ListRef};
//! fn read(reader: &ActiveCampaignReader, account: &AccountRef, list: &ListRef) {
//!     let _ = reader.list(account, list);
//! }
//! ```
//!
//! Ni montar un lector sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::activecampaign::{ActiveCampaignReader, MemoryActiveCampaign};
//! let _ = ActiveCampaignReader {
//!     registry: Default::default(),
//!     source: Box::<MemoryActiveCampaign>::default(),
//! };
//! ```
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::activecampaign::{AccountRef, ListRef, MemoryActiveCampaign};
//! let memory = MemoryActiveCampaign::default();
//! let _ = memory.list(&AccountRef::new("cuenta").unwrap(), &ListRef::new("lista").unwrap());
//! ```
//!
//! Y no existe envío de campañas: el lector solo conoce borradores, no hay
//! ningún método `send` que invocar:
//!
//! ```compile_fail
//! use omabotd::activecampaign::{
//!     ActiveCampaignAuthorizer, AccountRef, DraftRef, MemoryActiveCampaign,
//! };
//! let auth = ActiveCampaignAuthorizer::new(vec![]);
//! let mut reader = auth.reader(MemoryActiveCampaign::default());
//! let account = AccountRef::new("cuenta").unwrap();
//! let draft = DraftRef::new("borrador").unwrap();
//! let _ = reader.send(&account, &draft);
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

fn valid_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256
}

/// Convierte una lista de (cuenta, permisos) en un mapa de cuentas a conjunto
/// de permisos.
fn permissions_by_account(
    accounts: impl IntoIterator<Item = (AccountRef, Vec<Permission>)>,
) -> BTreeMap<AccountRef, BTreeSet<Permission>> {
    accounts
        .into_iter()
        .map(|(account, permissions)| (account, permissions.into_iter().collect()))
        .collect()
}

macro_rules! opaque_ref {
    ($name:ident) => {
        /// Referencia opaca del proveedor: el ID real queda dentro del módulo
        /// y `Debug` lo oculta.
        #[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
        pub struct $name(String);

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "([oculto])"))
            }
        }

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ActiveCampaignError> {
                let value = value.into();
                if !valid_id(&value) {
                    return Err(ActiveCampaignError::InvalidId);
                }
                Ok(Self(value))
            }
        }
    };
}

opaque_ref!(AccountRef);
opaque_ref!(ListRef);
opaque_ref!(ContactRef);
opaque_ref!(TagRef);
opaque_ref!(DraftRef);

/// Selección explícita de registros autorizados por una concesión.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    pub lists: BTreeSet<ListRef>,
    pub contacts: BTreeSet<ContactRef>,
    pub tags: BTreeSet<TagRef>,
}

impl Selection {
    pub fn new(
        lists: impl IntoIterator<Item = ListRef>,
        contacts: impl IntoIterator<Item = ContactRef>,
        tags: impl IntoIterator<Item = TagRef>,
    ) -> Self {
        Self {
            lists: lists.into_iter().collect(),
            contacts: contacts.into_iter().collect(),
            tags: tags.into_iter().collect(),
        }
    }
}

/// Permiso que una concesión puede otorgar.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    ReadLists,
    ReadContacts,
    ReadTags,
    CreateDrafts,
    /// Leer un borrador de la cuenta por su referencia opaca.
    ReadDrafts,
}

/// Prueba opaca de autorización. Solo la emite el autorizador y queda
/// registrada en su instancia; el consumidor no puede construirla, clonarla,
/// alterarla ni serializarla.
pub(crate) struct ActiveCampaignGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for ActiveCampaignGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActiveCampaignGrant([oculto])")
    }
}

/// Lista sintética devuelta por las lecturas.
#[derive(Clone, Eq, PartialEq)]
pub struct List {
    pub reference: ListRef,
    pub title: String,
}
impl fmt::Debug for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("List")
            .field("reference", &self.reference)
            .field("title_bytes", &self.title.len())
            .finish()
    }
}

/// Contacto sintético devuelto por las lecturas.
#[derive(Clone, Eq, PartialEq)]
pub struct Contact {
    pub reference: ContactRef,
    pub email: Option<String>,
    pub first_name: String,
    pub last_name: String,
}

impl fmt::Debug for Contact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contact")
            .field("reference", &self.reference)
            .field("email", &self.email.as_ref().map(|_| "[presente]"))
            .field("first_name_bytes", &self.first_name.len())
            .field("last_name_bytes", &self.last_name.len())
            .finish()
    }
}

/// Etiqueta sintética devuelta por las lecturas.
#[derive(Clone, Eq, PartialEq)]
pub struct Tag {
    pub reference: TagRef,
    pub name: String,
}
impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tag")
            .field("reference", &self.reference)
            .field("name_bytes", &self.name.len())
            .finish()
    }
}

/// Borrador de campaña. Es solo un borrador local: no hay en el contrato
/// ninguna operación que lo envíe. La referencia la genera el doble: no se
/// deriva de la clave de idempotencia y es distinta en cada cuenta.
#[derive(Clone, Eq, PartialEq)]
pub struct CampaignDraft {
    pub reference: DraftRef,
    pub subject: String,
    pub body: String,
}

impl fmt::Debug for CampaignDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CampaignDraft")
            .field("reference", &self.reference)
            .field("subject_bytes", &self.subject.len())
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// Carga de un borrador nuevo. Forma parte de la clave de idempotencia: la
/// misma clave con otra carga (comparada entera y normalizada) se rechaza sin
/// efectos.
#[derive(Clone, Eq, PartialEq)]
pub struct DraftPayload {
    pub subject: String,
    pub body: String,
}

impl fmt::Debug for DraftPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DraftPayload")
            .field("subject_bytes", &self.subject.len())
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

impl DraftPayload {
    /// Forma canónica para comparar cargas: sin espacios en los extremos y con
    /// saltos de línea `\n`. Cualquier otra diferencia es otra carga.
    fn normalized(&self) -> Self {
        fn canonical(text: &str) -> String {
            text.replace("\r\n", "\n").trim().to_string()
        }
        Self {
            subject: canonical(&self.subject),
            body: canonical(&self.body),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActiveCampaignError {
    InvalidId,
    PermissionDenied,
    NotSelected,
    InvalidGrant,
    /// La clave de idempotencia ya existe ligada a una carga distinta.
    IdempotencyConflict,
}

/// Lo que autoriza una concesión emitida (cuenta, selección y permiso).
struct GrantScope {
    account: AccountRef,
    selection: Selection,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que
/// escribe) y los lectores (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    /// Revalida una concesión registrada en esta instancia para una cuenta y
    /// un permiso, y comprueba que el registro está en la selección autorizada.
    /// `list`, `contact` y `tag` se validan según qué operación se invoque.
    fn validate(
        &self,
        grant: &ActiveCampaignGrant,
        account: &AccountRef,
        permission: Permission,
        list: Option<&ListRef>,
        contact: Option<&ContactRef>,
        tag: Option<&TagRef>,
    ) -> Result<(), ActiveCampaignError> {
        if grant.instance != self.instance {
            return Err(ActiveCampaignError::InvalidGrant);
        }
        let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let scope = grants
            .get(&grant.nonce)
            .ok_or(ActiveCampaignError::InvalidGrant)?;
        if scope.account != *account || scope.permission != permission {
            return Err(ActiveCampaignError::InvalidGrant);
        }
        if let Some(reference) = list
            && !scope.selection.lists.contains(reference)
        {
            return Err(ActiveCampaignError::NotSelected);
        }
        if let Some(reference) = contact
            && !scope.selection.contacts.contains(reference)
        {
            return Err(ActiveCampaignError::NotSelected);
        }
        if let Some(reference) = tag
            && !scope.selection.tags.contains(reference)
        {
            return Err(ActiveCampaignError::NotSelected);
        }
        Ok(())
    }
}

/// Origen de datos interno del lector. Es privado del módulo: nadie de fuera
/// puede implementarlo ni llamarlo, así que no hay lectura sin concesión.
trait Source: Send + Sync {
    fn fetch_list(&self, account: &AccountRef, reference: &ListRef) -> Option<List>;
    fn fetch_contact(&self, account: &AccountRef, reference: &ContactRef) -> Option<Contact>;
    fn fetch_tag(&self, account: &AccountRef, reference: &TagRef) -> Option<Tag>;
    fn fetch_draft(&self, account: &AccountRef, reference: &DraftRef) -> Option<CampaignDraft>;
    /// Inserta si la clave no existe y devuelve el borrador existente. No crea
    /// nada cuando la clave ya está ligada a otra carga.
    fn store_draft(
        &self,
        account: &AccountRef,
        key: &str,
        payload: &DraftPayload,
    ) -> Result<CampaignDraft, ActiveCampaignError>;
}

/// Contador de consultas al doble, para comprobar en pruebas que un rechazo no
/// tiene efectos. Solo cuenta; no da acceso a los datos.
#[derive(Clone, Debug, Default)]
pub struct LookupCounter(Arc<AtomicUsize>);

impl LookupCounter {
    pub fn get(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Doble determinista, completamente en memoria y sin efectos fuera del
/// proceso. Solo se siembra; se lee únicamente a través de
/// [`ActiveCampaignReader`] y los borradores entran solo por `create_draft`.
/// No tiene ninguna ruta de envío.
#[derive(Default)]
pub struct MemoryActiveCampaign {
    lists: BTreeMap<(AccountRef, ListRef), List>,
    contacts: BTreeMap<(AccountRef, ContactRef), Contact>,
    tags: BTreeMap<(AccountRef, TagRef), Tag>,
    drafts: Mutex<DraftStore>,
    lookups: LookupCounter,
}

/// Borradores del doble. La clave de idempotencia y la referencia se indexan
/// siempre junto a la cuenta, así que nada de una cuenta alcanza a otra.
#[derive(Default)]
struct DraftStore {
    /// (cuenta, clave) → (carga normalizada, referencia).
    by_key: BTreeMap<(AccountRef, String), (DraftPayload, DraftRef)>,
    /// (cuenta, referencia) → borrador.
    by_ref: BTreeMap<(AccountRef, DraftRef), CampaignDraft>,
    /// Secuencia interna, compartida por todas las cuentas: la referencia no
    /// sale de nada que ponga quien llama.
    next: u64,
}

impl fmt::Debug for MemoryActiveCampaign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryActiveCampaign([oculto])")
    }
}

impl MemoryActiveCampaign {
    pub fn insert_list(&mut self, account: AccountRef, list: List) {
        self.lists.insert((account, list.reference.clone()), list);
    }

    pub fn insert_contact(&mut self, account: AccountRef, contact: Contact) {
        self.contacts
            .insert((account, contact.reference.clone()), contact);
    }

    pub fn insert_tag(&mut self, account: AccountRef, tag: Tag) {
        self.tags.insert((account, tag.reference.clone()), tag);
    }

    pub fn lookup_counter(&self) -> LookupCounter {
        self.lookups.clone()
    }
}

impl Source for MemoryActiveCampaign {
    fn fetch_list(&self, account: &AccountRef, reference: &ListRef) -> Option<List> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        self.lists
            .get(&(account.clone(), reference.clone()))
            .cloned()
    }

    fn fetch_contact(&self, account: &AccountRef, reference: &ContactRef) -> Option<Contact> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        self.contacts
            .get(&(account.clone(), reference.clone()))
            .cloned()
    }

    fn fetch_tag(&self, account: &AccountRef, reference: &TagRef) -> Option<Tag> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        self.tags
            .get(&(account.clone(), reference.clone()))
            .cloned()
    }

    fn fetch_draft(&self, account: &AccountRef, reference: &DraftRef) -> Option<CampaignDraft> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        self.drafts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .by_ref
            .get(&(account.clone(), reference.clone()))
            .cloned()
    }

    fn store_draft(
        &self,
        account: &AccountRef,
        key: &str,
        payload: &DraftPayload,
    ) -> Result<CampaignDraft, ActiveCampaignError> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        let normalized = payload.normalized();
        let mut drafts = self.drafts.lock().unwrap_or_else(|p| p.into_inner());
        let entry = (account.clone(), key.to_string());
        if let Some((stored, reference)) = drafts.by_key.get(&entry) {
            if *stored != normalized {
                return Err(ActiveCampaignError::IdempotencyConflict);
            }
            return drafts
                .by_ref
                .get(&(account.clone(), reference.clone()))
                .cloned()
                .ok_or(ActiveCampaignError::IdempotencyConflict);
        }
        drafts.next += 1;
        let reference = DraftRef(format!("ac-borrador-{:016x}", drafts.next));
        let draft = CampaignDraft {
            reference: reference.clone(),
            subject: normalized.subject.clone(),
            body: normalized.body.clone(),
        };
        drafts.by_key.insert(entry, (normalized, reference.clone()));
        drafts
            .by_ref
            .insert((account.clone(), reference), draft.clone());
        Ok(draft)
    }
}

/// Autoriza operaciones con selección explícita y emite las únicas concesiones
/// registradas. Es independiente del lector que recibe el consumidor.
pub(crate) struct ActiveCampaignAuthorizer {
    permissions: BTreeMap<AccountRef, BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for ActiveCampaignAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActiveCampaignAuthorizer([oculto])")
    }
}

impl ActiveCampaignAuthorizer {
    pub(crate) fn new(accounts: impl IntoIterator<Item = (AccountRef, Vec<Permission>)>) -> Self {
        Self {
            permissions: permissions_by_account(accounts),
            registry: Arc::new(Registry {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// Emite la única concesión válida para lo que autoriza (cuenta, selección
    /// y permiso) y la registra en esta instancia.
    pub(crate) fn authorize(
        &self,
        account: &AccountRef,
        selection: Selection,
        permission: Permission,
    ) -> Result<ActiveCampaignGrant, ActiveCampaignError> {
        if !self
            .permissions
            .get(account)
            .is_some_and(|p| p.contains(&permission))
        {
            return Err(ActiveCampaignError::PermissionDenied);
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
        Ok(ActiveCampaignGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Lector para el consumidor sobre el doble en memoria. Valida contra el
    /// registro de esta instancia en cada operación; no puede emitir
    /// concesiones.
    pub(crate) fn reader(&self, memory: MemoryActiveCampaign) -> ActiveCampaignReader {
        ActiveCampaignReader {
            registry: Arc::clone(&self.registry),
            source: Box::new(memory),
        }
    }
}

/// Lector que recibe el consumidor: exige y revalida la concesión (instancia,
/// cuenta, selección y permiso) en cada operación antes de tocar el origen.
pub(crate) struct ActiveCampaignReader {
    registry: Arc<Registry>,
    source: Box<dyn Source>,
}

impl fmt::Debug for ActiveCampaignReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ActiveCampaignReader([oculto])")
    }
}

impl ActiveCampaignReader {
    pub(crate) fn list(
        &self,
        grant: &ActiveCampaignGrant,
        account: &AccountRef,
        reference: &ListRef,
    ) -> Result<Option<List>, ActiveCampaignError> {
        self.registry.validate(
            grant,
            account,
            Permission::ReadLists,
            Some(reference),
            None,
            None,
        )?;
        Ok(self.source.fetch_list(account, reference))
    }

    pub(crate) fn contact(
        &self,
        grant: &ActiveCampaignGrant,
        account: &AccountRef,
        reference: &ContactRef,
    ) -> Result<Option<Contact>, ActiveCampaignError> {
        self.registry.validate(
            grant,
            account,
            Permission::ReadContacts,
            None,
            Some(reference),
            None,
        )?;
        Ok(self.source.fetch_contact(account, reference))
    }

    pub(crate) fn tag(
        &self,
        grant: &ActiveCampaignGrant,
        account: &AccountRef,
        reference: &TagRef,
    ) -> Result<Option<Tag>, ActiveCampaignError> {
        self.registry.validate(
            grant,
            account,
            Permission::ReadTags,
            None,
            None,
            Some(reference),
        )?;
        Ok(self.source.fetch_tag(account, reference))
    }

    /// Lee un borrador por su referencia opaca, solo dentro de la cuenta de la
    /// concesión: la referencia de un borrador de otra cuenta devuelve `None`.
    pub(crate) fn draft(
        &self,
        grant: &ActiveCampaignGrant,
        account: &AccountRef,
        reference: &DraftRef,
    ) -> Result<Option<CampaignDraft>, ActiveCampaignError> {
        self.registry
            .validate(grant, account, Permission::ReadDrafts, None, None, None)?;
        Ok(self.source.fetch_draft(account, reference))
    }

    /// Crea un borrador idempotente ligado a `key` y `payload`. La misma clave
    /// con la misma carga (asunto y cuerpo, normalizados) devuelve el mismo
    /// borrador; la misma clave con otra carga se rechaza ([`ActiveCampaignError::IdempotencyConflict`]) sin
    /// guardar nada. Nunca envía: el borrador queda local.
    pub(crate) fn create_draft(
        &self,
        grant: &ActiveCampaignGrant,
        account: &AccountRef,
        key: &str,
        payload: DraftPayload,
    ) -> Result<CampaignDraft, ActiveCampaignError> {
        if !valid_id(key) {
            return Err(ActiveCampaignError::InvalidId);
        }
        self.registry
            .validate(grant, account, Permission::CreateDrafts, None, None, None)?;
        self.source.store_draft(account, key, &payload)
    }
}

#[cfg(test)]
#[path = "activecampaign_tests.rs"]
mod tests;
