//! Contrato local de Mailchimp: audiencias, contactos y borradores de campaña.
//!
//! Este módulo solo define el contrato y un doble determinista en memoria. **No** hay
//! integración real con Mailchimp: ni API, ni transporte de red, ni OAuth, ni gestión de
//! credenciales. Los datos de las pruebas son sintéticos. El contrato **nunca envía**:
//! no hay operación de envío, programación ni prueba de envío; lo más que hace es guardar
//! un borrador en el doble.
//!
//! # Fronteras
//!
//! - [`MailchimpAuthority`] es lo único que emite y revoca concesiones
//!   ([`MailchimpGrant`]). Cada concesión es opaca, queda registrada en su instancia y va
//!   ligada a una cuenta, una selección de audiencias y un permiso.
//! - [`MailchimpClient`] es lo que recibe el consumidor. Solo se obtiene del autorizador
//!   ([`MailchimpAuthority::client`]), no puede emitir concesiones y revalida la concesión
//!   en **cada** operación, antes de tocar el origen de datos. Un rechazo no lee ni
//!   escribe nada.
//! - [`MemoryMailchimp`] es el doble. Solo se puede sembrar; sus datos se leen y escriben
//!   únicamente a través de un [`MailchimpClient`].
//! - Las referencias ([`AccountId`], [`AudienceRef`], [`ContactRef`], [`DraftRef`]) son
//!   opacas: los IDs del proveedor se quedan dentro del módulo y su `Debug` está redactado.
//! - Crear un borrador exige una [`IdempotencyKey`] ligada a la carga: repetir la misma
//!   clave con la misma carga devuelve el mismo borrador sin crear otro; con otra carga se
//!   rechaza sin efectos.
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::mailchimp::{AccountId, MemoryMailchimp};
//! let memory = MemoryMailchimp::default();
//! let _ = memory.audiences(&AccountId::new("a").unwrap());
//! ```
//!
//! El consumidor no puede construir el autorizador:
//!
//! ```compile_fail
//! use omabotd::mailchimp::{AccountId, MailchimpAuthority, Permission};
//! let _ = MailchimpAuthority::new([(AccountId::new("a").unwrap(), vec![Permission::ReadAudiences])]);
//! ```
//!
//! Tampoco puede construirla directamente:
//!
//! ```compile_fail
//! use omabotd::mailchimp::MailchimpAuthority;
//! let _ = MailchimpAuthority { permissions: todo!(), registry: todo!() };
//! ```
//!
//! Tampoco puede autoemitirse una concesión:
//!
//! ```compile_fail
//! use omabotd::mailchimp::{AccountId, MailchimpAuthority, Permission, Selection};
//! let authority: MailchimpAuthority = loop {};
//! let _ = authority.authorize(&AccountId::new("a").unwrap(), Selection::new([]), Permission::ReadAudiences);
//! ```
//!
//! Ni fabricarla a mano:
//!
//! ```compile_fail
//! use omabotd::mailchimp::MailchimpGrant;
//! let _ = MailchimpGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni montar un cliente sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::mailchimp::{MailchimpClient, MemoryMailchimp};
//! let _ = MailchimpClient { source: Box::new(MemoryMailchimp::default()) };
//! ```
//!
//! Ni operar sin concesión: cada operación del cliente la exige:
//!
//! ```compile_fail
//! use omabotd::mailchimp::{AccountId, MailchimpClient};
//! let client: MailchimpClient = loop {};
//! let _ = client.audiences(&AccountId::new("a").unwrap());
//! ```
//!
//! Ni enviar: el contrato no tiene operación de envío:
//!
//! ```compile_fail
//! use omabotd::mailchimp::{MailchimpAuthority, MemoryMailchimp};
//! let auth = MailchimpAuthority::new([]);
//! let client = auth.client(MemoryMailchimp::default());
//! let _ = client.send_campaign();
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[allow(dead_code)]
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
static NEXT_REFERENCE: AtomicU64 = AtomicU64::new(1);

fn fresh_reference() -> u64 {
    NEXT_REFERENCE.fetch_add(1, Ordering::Relaxed)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Cuenta de Mailchimp (opaca).
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountId(String);

impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountId([oculto])")
    }
}

impl AccountId {
    pub fn new(value: impl Into<String>) -> Result<Self, MailchimpError> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 128 {
            return Err(MailchimpError::InvalidId);
        }
        Ok(Self(value))
    }
}

macro_rules! opaque_ref {
    ($name:ident, $label:literal) => {
        /// Referencia opaca emitida por el doble; no lleva el ID del proveedor.
        #[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(u64);

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!($label, "([oculta])"))
            }
        }
    };
}

opaque_ref!(AudienceRef, "AudienceRef");
opaque_ref!(ContactRef, "ContactRef");

/// Referencia opaca a un borrador, emitida por el doble. Lleva dentro la audiencia a la
/// que pertenece, así que el cliente puede comprobar la selección **antes** de consultar
/// el origen; el origen, a su vez, solo la acepta si la audiencia coincide con la guardada.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DraftRef {
    id: u64,
    audience: AudienceRef,
}

impl fmt::Debug for DraftRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DraftRef([oculta])")
    }
}

/// Selección explícita de audiencias permitidas para una concesión.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection(BTreeSet<AudienceRef>);

impl Selection {
    pub fn new(audiences: impl IntoIterator<Item = AudienceRef>) -> Self {
        Self(audiences.into_iter().collect())
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    ReadAudiences,
    ReadContacts,
    /// Crear y leer borradores. No incluye enviar: el contrato no envía.
    DraftCampaigns,
}

/// Clave de idempotencia para crear borradores. Queda ligada a la carga.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct IdempotencyKey(String);

impl fmt::Debug for IdempotencyKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IdempotencyKey([oculta])")
    }
}

impl IdempotencyKey {
    pub fn new(value: impl Into<String>) -> Result<Self, MailchimpError> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 128 {
            return Err(MailchimpError::InvalidId);
        }
        Ok(Self(value))
    }
}

/// Prueba opaca de autorización. Solo la emite [`MailchimpAuthority::authorize`]; el
/// consumidor no puede construirla, clonarla, alterarla ni serializarla. Lo que autoriza
/// (cuenta, selección y permiso) vive en el registro de la instancia que la emitió.
pub struct MailchimpGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for MailchimpGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MailchimpGrant([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Audience {
    pub reference: AudienceRef,
    pub name: String,
}

impl fmt::Debug for Audience {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Audience")
            .field("reference", &self.reference)
            .field("name", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubscriptionStatus {
    Subscribed,
    Unsubscribed,
    Pending,
    Cleaned,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Contact {
    pub reference: ContactRef,
    pub email: String,
    pub display_name: String,
    pub status: SubscriptionStatus,
}

impl fmt::Debug for Contact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contact")
            .field("reference", &self.reference)
            .field("email", &"[oculto]")
            .field("display_name", &"[oculto]")
            .field("status", &"[oculto]")
            .finish()
    }
}

/// Carga de un borrador de campaña. No tiene destinatarios sueltos: va a una audiencia.
#[derive(Clone, Eq, PartialEq)]
pub struct DraftContent {
    pub subject: String,
    pub preview_text: String,
    pub from_name: String,
    pub body: String,
}

impl fmt::Debug for DraftContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DraftContent")
            .field("subject", &"[oculto]")
            .field("preview_text", &"[oculto]")
            .field("from_name", &"[oculto]")
            .field("body", &"[oculto]")
            .finish()
    }
}

/// Estado de un borrador. Solo existe `Draft`: el contrato no envía ni programa.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftStatus {
    Draft,
}

#[derive(Clone, Eq, PartialEq)]
pub struct CampaignDraft {
    pub reference: DraftRef,
    pub audience: AudienceRef,
    pub content: DraftContent,
    pub status: DraftStatus,
}

impl fmt::Debug for CampaignDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CampaignDraft")
            .field("reference", &self.reference)
            .field("audience", &self.audience)
            .field("content", &"[oculto]")
            .field("status", &self.status)
            .finish()
    }
}

/// Resultado de crear un borrador: `created` es `false` cuando es una repetición
/// idempotente de uno ya creado.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftReceipt {
    pub reference: DraftRef,
    pub created: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MailchimpError {
    InvalidId,
    PermissionDenied,
    InvalidGrant,
    AudienceNotSelected,
    UnknownAudience,
    UnknownDraft,
    InvalidDraft,
    IdempotencyConflict,
}

/// Semilla sintética de una audiencia. `provider_id` se queda dentro del doble.
#[derive(Clone, Eq, PartialEq)]
pub struct AudienceSeed {
    pub provider_id: String,
    pub name: String,
}

/// Semilla sintética de un contacto. `provider_id` se queda dentro del doble.
#[derive(Clone, Eq, PartialEq)]
pub struct ContactSeed {
    pub provider_id: String,
    pub email: String,
    pub display_name: String,
    pub status: SubscriptionStatus,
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
    #[allow(dead_code)]
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    /// Valida la concesión para la cuenta y el permiso. Si se da `audience`, además debe
    /// estar en la selección.
    fn validate(
        &self,
        grant: &MailchimpGrant,
        account: &AccountId,
        permission: Permission,
        audience: Option<AudienceRef>,
    ) -> Result<Selection, MailchimpError> {
        if grant.instance != self.instance {
            return Err(MailchimpError::InvalidGrant);
        }
        let grants = lock(&self.grants);
        let scope = grants
            .get(&grant.nonce)
            .ok_or(MailchimpError::InvalidGrant)?;
        if scope.account != *account || scope.permission != permission {
            return Err(MailchimpError::InvalidGrant);
        }
        if let Some(audience) = audience
            && !scope.selection.0.contains(&audience)
        {
            return Err(MailchimpError::AudienceNotSelected);
        }
        Ok(scope.selection.clone())
    }
}

/// Origen de datos interno del cliente. Es privado del módulo: nadie de fuera puede
/// implementarlo ni llamarlo, así que no hay operación sin concesión.
trait Source: Send + Sync {
    fn audiences(&self, account: &AccountId, selection: &Selection) -> Vec<Audience>;
    fn contacts(
        &self,
        account: &AccountId,
        audience: AudienceRef,
    ) -> Result<Vec<Contact>, MailchimpError>;
    fn draft(&self, account: &AccountId, draft: DraftRef) -> Option<CampaignDraft>;
    fn create_draft(
        &self,
        account: &AccountId,
        audience: AudienceRef,
        key: &IdempotencyKey,
        content: DraftContent,
    ) -> Result<DraftReceipt, MailchimpError>;
}

/// Autoriza operaciones con selección explícita de audiencias, y emite y revoca
/// concesiones registradas.
#[allow(dead_code)]
pub struct MailchimpAuthority {
    permissions: BTreeMap<AccountId, BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for MailchimpAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MailchimpAuthority([oculto])")
    }
}

#[allow(dead_code)]
impl MailchimpAuthority {
    pub(crate) fn new(accounts: impl IntoIterator<Item = (AccountId, Vec<Permission>)>) -> Self {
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

    pub(crate) fn authorize(
        &self,
        account: &AccountId,
        selection: Selection,
        permission: Permission,
    ) -> Result<MailchimpGrant, MailchimpError> {
        if !self
            .permissions
            .get(account)
            .is_some_and(|p| p.contains(&permission))
        {
            return Err(MailchimpError::PermissionDenied);
        }
        let nonce = self.registry.next_nonce.fetch_add(1, Ordering::Relaxed);
        lock(&self.registry.grants).insert(
            nonce,
            GrantScope {
                account: account.clone(),
                selection,
                permission,
            },
        );
        Ok(MailchimpGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Revoca una concesión de esta instancia. Las de otra instancia no se tocan.
    pub(crate) fn revoke(&self, grant: &MailchimpGrant) {
        if grant.instance == self.registry.instance {
            lock(&self.registry.grants).remove(&grant.nonce);
        }
    }

    /// Cliente para el consumidor sobre el doble en memoria. Valida contra el registro de
    /// esta instancia; no puede emitir ni revocar concesiones.
    pub(crate) fn client(&self, memory: MemoryMailchimp) -> MailchimpClient {
        MailchimpClient {
            registry: Arc::clone(&self.registry),
            source: Box::new(memory),
        }
    }
}

/// Cliente que recibe el consumidor: exige y valida la concesión en cada operación antes
/// de tocar el origen de datos.
pub struct MailchimpClient {
    registry: Arc<Registry>,
    source: Box<dyn Source>,
}

impl fmt::Debug for MailchimpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MailchimpClient([oculto])")
    }
}

impl MailchimpClient {
    /// Audiencias seleccionadas de la cuenta.
    pub fn audiences(
        &self,
        grant: &MailchimpGrant,
        account: &AccountId,
    ) -> Result<Vec<Audience>, MailchimpError> {
        let selection = self
            .registry
            .validate(grant, account, Permission::ReadAudiences, None)?;
        Ok(self.source.audiences(account, &selection))
    }

    /// Contactos de una audiencia seleccionada.
    pub fn contacts(
        &self,
        grant: &MailchimpGrant,
        account: &AccountId,
        audience: AudienceRef,
    ) -> Result<Vec<Contact>, MailchimpError> {
        self.registry
            .validate(grant, account, Permission::ReadContacts, Some(audience))?;
        self.source.contacts(account, audience)
    }

    /// Crea un borrador de campaña para una audiencia seleccionada. Nunca lo envía.
    /// Repetir la misma clave con la misma carga devuelve el mismo borrador; con otra
    /// carga, [`MailchimpError::IdempotencyConflict`] sin efectos.
    pub fn create_draft(
        &self,
        grant: &MailchimpGrant,
        account: &AccountId,
        audience: AudienceRef,
        key: &IdempotencyKey,
        content: DraftContent,
    ) -> Result<DraftReceipt, MailchimpError> {
        self.registry
            .validate(grant, account, Permission::DraftCampaigns, Some(audience))?;
        if content.subject.trim().is_empty() || content.from_name.trim().is_empty() {
            return Err(MailchimpError::InvalidDraft);
        }
        self.source.create_draft(account, audience, key, content)
    }

    /// Lee un borrador cuya audiencia esté en la selección. La audiencia va en la propia
    /// referencia, así que una referencia fuera de la selección se rechaza sin consultar el
    /// origen y con el mismo error exista o no el borrador.
    pub fn draft(
        &self,
        grant: &MailchimpGrant,
        account: &AccountId,
        draft: DraftRef,
    ) -> Result<CampaignDraft, MailchimpError> {
        self.registry.validate(
            grant,
            account,
            Permission::DraftCampaigns,
            Some(draft.audience),
        )?;
        self.source
            .draft(account, draft)
            .ok_or(MailchimpError::UnknownDraft)
    }
}

/// Contadores del doble, para comprobar en pruebas que un rechazo no tiene efectos. Solo
/// cuentan; no dan acceso a los datos.
#[derive(Clone, Debug, Default)]
pub struct MemoryProbe {
    lookups: Arc<AtomicUsize>,
    drafts_created: Arc<AtomicUsize>,
}

impl MemoryProbe {
    /// Consultas al doble (lecturas e intentos de escritura).
    pub fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }

    /// Borradores creados de verdad (sin contar repeticiones idempotentes).
    pub fn drafts_created(&self) -> usize {
        self.drafts_created.load(Ordering::SeqCst)
    }
}

struct StoredAudience {
    reference: AudienceRef,
    name: String,
    /// Contactos por ID del proveedor.
    contacts: BTreeMap<String, Contact>,
}

#[derive(Default)]
struct State {
    /// Audiencias por cuenta e ID del proveedor.
    audiences: BTreeMap<(AccountId, String), StoredAudience>,
    /// Índice interno: referencia opaca → ID del proveedor. No sale del módulo.
    audience_ids: BTreeMap<(AccountId, AudienceRef), String>,
    drafts: BTreeMap<(AccountId, DraftRef), CampaignDraft>,
    idempotency: BTreeMap<(AccountId, IdempotencyKey), DraftRef>,
}

impl State {
    fn audience(&self, account: &AccountId, audience: AudienceRef) -> Option<&StoredAudience> {
        let provider_id = self.audience_ids.get(&(account.clone(), audience))?;
        self.audiences.get(&(account.clone(), provider_id.clone()))
    }
}

/// Doble determinista, completamente en memoria y sin efectos fuera del proceso. Solo se
/// siembra; se usa únicamente a través de [`MailchimpClient`].
#[derive(Default)]
pub struct MemoryMailchimp {
    state: Mutex<State>,
    probe: MemoryProbe,
}

impl fmt::Debug for MemoryMailchimp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryMailchimp([oculto])")
    }
}

impl MemoryMailchimp {
    /// Siembra una audiencia y devuelve su referencia opaca. Sembrar dos veces el mismo ID
    /// del proveedor en la misma cuenta devuelve la misma referencia.
    pub fn add_audience(&mut self, account: AccountId, seed: AudienceSeed) -> AudienceRef {
        let mut state = lock(&self.state);
        let key = (account.clone(), seed.provider_id.clone());
        if let Some(existing) = state.audiences.get(&key) {
            return existing.reference;
        }
        let reference = AudienceRef(fresh_reference());
        state.audiences.insert(
            key,
            StoredAudience {
                reference,
                name: seed.name,
                contacts: BTreeMap::new(),
            },
        );
        state
            .audience_ids
            .insert((account, reference), seed.provider_id);
        reference
    }

    /// Siembra un contacto en una audiencia de la cuenta.
    pub fn add_contact(
        &mut self,
        account: &AccountId,
        audience: AudienceRef,
        seed: ContactSeed,
    ) -> Result<ContactRef, MailchimpError> {
        let mut state = lock(&self.state);
        let provider_id = state
            .audience_ids
            .get(&(account.clone(), audience))
            .cloned()
            .ok_or(MailchimpError::UnknownAudience)?;
        let stored = state
            .audiences
            .get_mut(&(account.clone(), provider_id))
            .ok_or(MailchimpError::UnknownAudience)?;
        let reference = ContactRef(fresh_reference());
        stored.contacts.insert(
            seed.provider_id,
            Contact {
                reference,
                email: seed.email,
                display_name: seed.display_name,
                status: seed.status,
            },
        );
        Ok(reference)
    }

    pub fn probe(&self) -> MemoryProbe {
        self.probe.clone()
    }

    fn touch(&self) {
        self.probe.lookups.fetch_add(1, Ordering::SeqCst);
    }
}

impl Source for MemoryMailchimp {
    fn audiences(&self, account: &AccountId, selection: &Selection) -> Vec<Audience> {
        self.touch();
        let state = lock(&self.state);
        selection
            .0
            .iter()
            .filter_map(|reference| {
                state.audience(account, *reference).map(|stored| Audience {
                    reference: *reference,
                    name: stored.name.clone(),
                })
            })
            .collect()
    }

    fn contacts(
        &self,
        account: &AccountId,
        audience: AudienceRef,
    ) -> Result<Vec<Contact>, MailchimpError> {
        self.touch();
        lock(&self.state)
            .audience(account, audience)
            .map(|stored| stored.contacts.values().cloned().collect())
            .ok_or(MailchimpError::UnknownAudience)
    }

    fn draft(&self, account: &AccountId, draft: DraftRef) -> Option<CampaignDraft> {
        self.touch();
        lock(&self.state)
            .drafts
            .get(&(account.clone(), draft))
            .filter(|stored| stored.audience == draft.audience)
            .cloned()
    }

    fn create_draft(
        &self,
        account: &AccountId,
        audience: AudienceRef,
        key: &IdempotencyKey,
        content: DraftContent,
    ) -> Result<DraftReceipt, MailchimpError> {
        self.touch();
        let mut state = lock(&self.state);
        if state.audience(account, audience).is_none() {
            return Err(MailchimpError::UnknownAudience);
        }
        if let Some(existing) = state.idempotency.get(&(account.clone(), key.clone())) {
            let stored = state
                .drafts
                .get(&(account.clone(), *existing))
                .ok_or(MailchimpError::UnknownDraft)?;
            if stored.audience == audience && stored.content == content {
                return Ok(DraftReceipt {
                    reference: *existing,
                    created: false,
                });
            }
            return Err(MailchimpError::IdempotencyConflict);
        }
        let reference = DraftRef {
            id: fresh_reference(),
            audience,
        };
        state.drafts.insert(
            (account.clone(), reference),
            CampaignDraft {
                reference,
                audience,
                content,
                status: DraftStatus::Draft,
            },
        );
        state
            .idempotency
            .insert((account.clone(), key.clone()), reference);
        self.probe.drafts_created.fetch_add(1, Ordering::SeqCst);
        Ok(DraftReceipt {
            reference,
            created: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_ids_stay_internal() {
        let account = AccountId::new("cuenta").unwrap();
        let mut memory = MemoryMailchimp::default();
        let audience = memory.add_audience(
            account.clone(),
            AudienceSeed {
                provider_id: "lista-proveedor-sintetica".into(),
                name: "Boletín".into(),
            },
        );
        let auth = MailchimpAuthority::new([(account.clone(), vec![Permission::DraftCampaigns])]);
        let client = auth.client(memory);
        let grant = auth
            .authorize(
                &account,
                Selection::new([audience]),
                Permission::DraftCampaigns,
            )
            .unwrap();
        let content = DraftContent {
            subject: "Asunto".into(),
            preview_text: String::new(),
            from_name: "Equipo ficticio".into(),
            body: "Cuerpo".into(),
        };
        let receipt = client
            .create_draft(
                &grant,
                &account,
                audience,
                &IdempotencyKey::new("k").unwrap(),
                content,
            )
            .unwrap();
        let draft = client.draft(&grant, &account, receipt.reference).unwrap();
        let debug = format!("{draft:?}{receipt:?}{audience:?}");
        assert!(!debug.contains("lista-proveedor-sintetica"));
        assert!(!debug.contains("cuenta"));
    }
}
