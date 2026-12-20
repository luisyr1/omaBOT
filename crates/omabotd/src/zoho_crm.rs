//! Contrato local de Zoho CRM (corte parcial de la issue #954): contactos y
//! oportunidades sintéticas con doble en memoria.
//!
//! **No hay integración real con Zoho CRM**: ni API, ni red, ni OAuth, ni
//! credenciales, ni paginación. Este módulo solo fija el contrato y un doble
//! determinista ([`MemoryZohoCrm`]) con registros sintéticos para probarlo.
//!
//! # Fronteras
//!
//! - `ZohoCrmAuthorizer` es lo único que emite concesiones ([`ZohoCrmGrant`]) y **no
//!   forma parte de la API pública**: es interno del crate, que es el lado de confianza.
//!   Fuera del crate no se puede nombrar, crear, configurar ni pedirle concesiones, así
//!   que sus permisos por cuenta no los puede fijar el mismo consumidor al que limitan.
//!   Cada concesión es opaca, queda registrada en la instancia que la emitió y va ligada
//!   a una cuenta, una selección de registros y un permiso. Nadie más puede crearla: sus
//!   campos son privados y no implementa `Clone` ni serialización.
//! - [`ZohoCrmReader`] y las [`ZohoCrmGrant`] ya emitidas son lo único que recibe el
//!   consumidor. El lector solo lo crea el autorizador, no puede emitir concesiones, y
//!   exige y revalida una concesión registrada en **cada** operación (cuenta, selección
//!   y permiso) antes de tocar el origen de datos.
//! - [`MemoryZohoCrm`] es el doble. Solo se siembra; no expone ninguna lectura pública
//!   ni se puede convertir en lector desde fuera del crate: sus datos se leen únicamente
//!   a través de un [`ZohoCrmReader`] que entrega el lado de confianza.
//! - [`ContactRef`] y [`DealRef`] son opacas: las genera el doble al sembrar con un
//!   contador interno, no derivan del ID del proveedor y difieren entre cuentas aunque
//!   ese ID coincida. Los IDs del proveedor solo viven en las semillas y en índices
//!   internos del doble. [`ZohoAccountId`] lo fija la configuración de confianza.
//!   Todas tienen el `Debug` redactado.
//!
//! Uso desde el consumidor, que recibe del lado de confianza el lector y una concesión
//! ya emitida:
//!
//! ```
//! use omabotd::zoho_crm::{
//!     Contact, ContactRef, ZohoAccountId, ZohoCrmError, ZohoCrmGrant, ZohoCrmReader,
//! };
//! fn show_contact(
//!     reader: &ZohoCrmReader,
//!     grant: &ZohoCrmGrant,
//!     account: &ZohoAccountId,
//!     reference: &ContactRef,
//! ) -> Result<Option<Contact>, ZohoCrmError> {
//!     reader.contact(grant, account, reference)
//! }
//! ```
//!
//! El consumidor no puede crear ni configurar el autorizador para darse permisos:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::{Permission, ZohoAccountId};
//! let account = ZohoAccountId::new("a").unwrap();
//! let _ = omabotd::zoho_crm::ZohoCrmAuthorizer::new([(account, vec![Permission::ReadContacts])]);
//! ```
//!
//! Ni autoautorizarse una selección elegida por él:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::{Permission, Selection, ZohoAccountId, ZohoCrmAuthorizer};
//! fn escalate(auth: &ZohoCrmAuthorizer, account: &ZohoAccountId) {
//!     let _ = auth.authorize(account, Selection::new([], []), Permission::ReadDeals);
//! }
//! ```
//!
//! Ni pedir concesiones al lector:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::{Permission, Selection, ZohoAccountId, ZohoCrmReader};
//! fn escalate(reader: &ZohoCrmReader, account: &ZohoAccountId) {
//!     let _ = reader.authorize(account, Selection::new([], []), Permission::ReadContacts);
//! }
//! ```
//!
//! Ni convertir un doble que siembra él mismo en un lector:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::{MemoryZohoCrm, ZohoCrmReader};
//! let _: ZohoCrmReader = MemoryZohoCrm::default().into();
//! ```
//!
//! Tampoco puede fabricar una concesión:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::ZohoCrmGrant;
//! let _ = ZohoCrmGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni montar un lector sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::{MemoryZohoCrm, ZohoCrmReader};
//! let _ = ZohoCrmReader { registry: Default::default(), source: Box::<MemoryZohoCrm>::default() };
//! ```
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::zoho_crm::{ContactSeed, MemoryZohoCrm, ZohoAccountId};
//! let account = ZohoAccountId::new("a").unwrap();
//! let mut memory = MemoryZohoCrm::default();
//! let seed = ContactSeed { provider_id: "c".into(), full_name: "x".into(), email: None };
//! let reference = memory.insert_contact(account.clone(), seed).unwrap();
//! let _ = memory.contact(&account, &reference);
//! ```
//!
//! Las referencias no se construyen desde el ID del proveedor ni desde un número:
//!
//! ```compile_fail
//! let _ = omabotd::zoho_crm::ContactRef::new("id-del-proveedor");
//! ```
//!
//! ```compile_fail
//! let _ = omabotd::zoho_crm::DealRef(1);
//! ```
//!
//! Y una concesión no se clona:
//!
//! ```compile_fail
//! fn copy(grant: &omabotd::zoho_crm::ZohoCrmGrant) -> omabotd::zoho_crm::ZohoCrmGrant {
//!     grant.clone()
//! }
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
static NEXT_REFERENCE: AtomicU64 = AtomicU64::new(1);

/// Identificador opaco de una cuenta Zoho CRM. El valor real queda dentro del
/// módulo y `Debug` lo oculta.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ZohoAccountId(String);

impl fmt::Debug for ZohoAccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZohoAccountId([oculto])")
    }
}

impl ZohoAccountId {
    pub fn new(value: impl Into<String>) -> Result<Self, ZohoCrmError> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 128 {
            return Err(ZohoCrmError::InvalidId);
        }
        Ok(Self(value))
    }
}

/// Referencia opaca a un contacto. La genera el doble al sembrar, con un contador
/// interno: no deriva del ID del proveedor ni de nada que ponga quien llama, y es
/// distinta en cada cuenta aunque el ID del proveedor coincida. No tiene
/// constructor público.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ContactRef(u64);

impl fmt::Debug for ContactRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactRef([oculto])")
    }
}

/// Referencia opaca a una oportunidad. Mismas garantías que [`ContactRef`].
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct DealRef(u64);

impl fmt::Debug for DealRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DealRef([oculto])")
    }
}

fn fresh_reference() -> u64 {
    NEXT_REFERENCE.fetch_add(1, Ordering::Relaxed)
}

fn validate_provider_id(value: &str) -> Result<(), ZohoCrmError> {
    if value.trim().is_empty() || value.len() > 256 {
        return Err(ZohoCrmError::InvalidId);
    }
    Ok(())
}

/// Semilla sintética de un contacto, aceptada solo al sembrar el doble. El ID del
/// proveedor se queda dentro del doble y su `Debug` está redactado.
#[derive(Clone, Eq, PartialEq)]
pub struct ContactSeed {
    pub provider_id: String,
    pub full_name: String,
    pub email: Option<String>,
}

impl fmt::Debug for ContactSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContactSeed([oculto])")
    }
}

/// Semilla sintética de una oportunidad. Mismas garantías que [`ContactSeed`].
#[derive(Clone, Eq, PartialEq)]
pub struct DealSeed {
    pub provider_id: String,
    pub title: String,
    pub amount: u64,
    pub stage: String,
}

impl fmt::Debug for DealSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DealSeed([oculto])")
    }
}

/// Selección explícita de registros (contactos u oportunidades) autorizados.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    contacts: BTreeSet<ContactRef>,
    deals: BTreeSet<DealRef>,
}

impl Selection {
    pub fn new(
        contacts: impl IntoIterator<Item = ContactRef>,
        deals: impl IntoIterator<Item = DealRef>,
    ) -> Self {
        Self {
            contacts: contacts.into_iter().collect(),
            deals: deals.into_iter().collect(),
        }
    }
}

/// Permiso que una concesión puede otorgar.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    ReadContacts,
    ReadDeals,
}

/// Prueba opaca de autorización. Solo la emite el autorizador interno del crate; el
/// consumidor no puede construirla, clonarla, alterarla ni serializarla. Lo que
/// autoriza (cuenta, selección y permiso) vive en el registro de la instancia.
pub struct ZohoCrmGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for ZohoCrmGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZohoCrmGrant([oculto])")
    }
}

/// Contacto sintético devuelto por las lecturas. Su `Debug` solo muestra la
/// referencia opaca: nombre y correo quedan ocultos.
#[derive(Clone, Eq, PartialEq)]
pub struct Contact {
    pub reference: ContactRef,
    pub full_name: String,
    pub email: Option<String>,
}

impl fmt::Debug for Contact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contact")
            .field("reference", &self.reference)
            .finish_non_exhaustive()
    }
}

/// Oportunidad sintética devuelta por las lecturas. Su `Debug` solo muestra la
/// referencia opaca: título, importe y etapa quedan ocultos.
#[derive(Clone, Eq, PartialEq)]
pub struct Deal {
    pub reference: DealRef,
    pub title: String,
    pub amount: u64,
    pub stage: String,
}

impl fmt::Debug for Deal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deal")
            .field("reference", &self.reference)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ZohoCrmError {
    InvalidId,
    PermissionDenied,
    NotSelected,
    InvalidGrant,
}

/// Lo que autoriza una concesión emitida (cuenta, selección y permiso).
struct GrantScope {
    account: ZohoAccountId,
    selection: Selection,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que
/// escribe) y sus lectores (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    fn validate(
        &self,
        grant: &ZohoCrmGrant,
        account: &ZohoAccountId,
        permission: Permission,
        contact: Option<&ContactRef>,
        deal: Option<&DealRef>,
    ) -> Result<(), ZohoCrmError> {
        if grant.instance != self.instance {
            return Err(ZohoCrmError::InvalidGrant);
        }
        let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let scope = grants.get(&grant.nonce).ok_or(ZohoCrmError::InvalidGrant)?;
        if scope.account != *account || scope.permission != permission {
            return Err(ZohoCrmError::InvalidGrant);
        }
        if let Some(reference) = contact
            && !scope.selection.contacts.contains(reference)
        {
            return Err(ZohoCrmError::NotSelected);
        }
        if let Some(reference) = deal
            && !scope.selection.deals.contains(reference)
        {
            return Err(ZohoCrmError::NotSelected);
        }
        Ok(())
    }
}

/// Origen de datos interno del lector. Es privado del módulo: nadie de fuera
/// puede implementarlo ni llamarlo, así que no hay lectura sin concesión.
trait Source: Send + Sync {
    fn fetch_contact(&self, account: &ZohoAccountId, reference: &ContactRef) -> Option<Contact>;
    fn fetch_deal(&self, account: &ZohoAccountId, reference: &DealRef) -> Option<Deal>;
}

/// Autoriza operaciones con selección explícita y emite las únicas concesiones
/// registradas. Es independiente del lector que recibe el consumidor.
///
/// Es el lado de confianza y por eso es interno del crate: los permisos de cada cuenta
/// se fijan al crearlo y no cambian. Al consumidor solo se le entrega el
/// [`ZohoCrmReader`] y las concesiones ya emitidas, nunca el autorizador. En este corte
/// aún no hay cableado del daemon que lo use; de momento solo lo usan las pruebas.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ZohoCrmAuthorizer {
    permissions: BTreeMap<ZohoAccountId, BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for ZohoCrmAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZohoCrmAuthorizer([oculto])")
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl ZohoCrmAuthorizer {
    pub(crate) fn new(
        accounts: impl IntoIterator<Item = (ZohoAccountId, Vec<Permission>)>,
    ) -> Self {
        Self {
            permissions: accounts
                .into_iter()
                .map(|(account, permissions)| (account, permissions.into_iter().collect()))
                .collect(),
            registry: Arc::new(Registry {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                grants: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    /// Emite la única concesión válida para lo que autoriza (cuenta, selección y
    /// permiso) y la registra en esta instancia.
    pub(crate) fn authorize(
        &self,
        account: &ZohoAccountId,
        selection: Selection,
        permission: Permission,
    ) -> Result<ZohoCrmGrant, ZohoCrmError> {
        if !self
            .permissions
            .get(account)
            .is_some_and(|p| p.contains(&permission))
        {
            return Err(ZohoCrmError::PermissionDenied);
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
        Ok(ZohoCrmGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Lector para el consumidor sobre el doble en memoria. Valida contra el
    /// registro de esta instancia en cada operación; no puede emitir concesiones.
    pub(crate) fn reader(&self, memory: MemoryZohoCrm) -> ZohoCrmReader {
        ZohoCrmReader {
            registry: Arc::clone(&self.registry),
            source: Box::new(memory),
        }
    }
}

/// Lector que recibe el consumidor: exige y valida la concesión (instancia,
/// cuenta, selección y permiso) en cada operación antes de tocar el origen.
pub struct ZohoCrmReader {
    registry: Arc<Registry>,
    source: Box<dyn Source>,
}

impl fmt::Debug for ZohoCrmReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZohoCrmReader([oculto])")
    }
}

impl ZohoCrmReader {
    pub fn contact(
        &self,
        grant: &ZohoCrmGrant,
        account: &ZohoAccountId,
        reference: &ContactRef,
    ) -> Result<Option<Contact>, ZohoCrmError> {
        self.registry.validate(
            grant,
            account,
            Permission::ReadContacts,
            Some(reference),
            None,
        )?;
        Ok(self.source.fetch_contact(account, reference))
    }

    pub fn deal(
        &self,
        grant: &ZohoCrmGrant,
        account: &ZohoAccountId,
        reference: &DealRef,
    ) -> Result<Option<Deal>, ZohoCrmError> {
        self.registry
            .validate(grant, account, Permission::ReadDeals, None, Some(reference))?;
        Ok(self.source.fetch_deal(account, reference))
    }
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

/// Doble determinista, completamente en memoria y sin efectos fuera del proceso.
/// Solo se siembra; se lee únicamente a través de [`ZohoCrmReader`].
/// Cada registro guarda la cuenta dueña junto a su referencia opaca; el ID del
/// proveedor solo vive en los índices internos que evitan duplicados al resembrar.
#[derive(Default)]
pub struct MemoryZohoCrm {
    contacts: BTreeMap<u64, (ZohoAccountId, Contact)>,
    contact_ids: BTreeMap<(ZohoAccountId, String), u64>,
    deals: BTreeMap<u64, (ZohoAccountId, Deal)>,
    deal_ids: BTreeMap<(ZohoAccountId, String), u64>,
    lookups: LookupCounter,
}

impl fmt::Debug for MemoryZohoCrm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryZohoCrm([oculto])")
    }
}

impl MemoryZohoCrm {
    /// Siembra un contacto y devuelve su referencia opaca. Resembrar el mismo ID
    /// del proveedor en la misma cuenta conserva la referencia; en otra cuenta
    /// obtiene una distinta.
    pub fn insert_contact(
        &mut self,
        account: ZohoAccountId,
        seed: ContactSeed,
    ) -> Result<ContactRef, ZohoCrmError> {
        validate_provider_id(&seed.provider_id)?;
        let id = *self
            .contact_ids
            .entry((account.clone(), seed.provider_id))
            .or_insert_with(fresh_reference);
        let contact = Contact {
            reference: ContactRef(id),
            full_name: seed.full_name,
            email: seed.email,
        };
        self.contacts.insert(id, (account, contact));
        Ok(ContactRef(id))
    }

    /// Siembra una oportunidad y devuelve su referencia opaca, con las mismas
    /// reglas que [`MemoryZohoCrm::insert_contact`].
    pub fn insert_deal(
        &mut self,
        account: ZohoAccountId,
        seed: DealSeed,
    ) -> Result<DealRef, ZohoCrmError> {
        validate_provider_id(&seed.provider_id)?;
        let id = *self
            .deal_ids
            .entry((account.clone(), seed.provider_id))
            .or_insert_with(fresh_reference);
        let deal = Deal {
            reference: DealRef(id),
            title: seed.title,
            amount: seed.amount,
            stage: seed.stage,
        };
        self.deals.insert(id, (account, deal));
        Ok(DealRef(id))
    }

    pub fn lookup_counter(&self) -> LookupCounter {
        self.lookups.clone()
    }
}

impl Source for MemoryZohoCrm {
    fn fetch_contact(&self, account: &ZohoAccountId, reference: &ContactRef) -> Option<Contact> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        // Una referencia de otra cuenta se trata como inexistente: ni datos ni pista.
        self.contacts
            .get(&reference.0)
            .filter(|(owner, _)| owner == account)
            .map(|(_, contact)| contact.clone())
    }

    fn fetch_deal(&self, account: &ZohoAccountId, reference: &DealRef) -> Option<Deal> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        self.deals
            .get(&reference.0)
            .filter(|(owner, _)| owner == account)
            .map(|(_, deal)| deal.clone())
    }
}

#[cfg(test)]
#[path = "zoho_crm_tests.rs"]
mod tests;
