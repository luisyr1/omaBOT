//! Contrato local de lectura de Intercom.
//!
//! Este módulo solo define el contrato y un doble determinista en memoria. **No** hay
//! integración real con Intercom: ni API, ni transporte de red, ni OAuth, ni gestión de
//! credenciales. Los datos de las pruebas son sintéticos.
//!
//! # Fronteras
//!
//! - [`IntercomAuthorizer`] es lo único que emite concesiones ([`IntercomGrant`]). Cada
//!   concesión es opaca, queda registrada en su instancia y va ligada a una cuenta, una
//!   selección de conversaciones y un permiso.
//! - [`IntercomReader`] es lo que recibe el consumidor. Solo se obtiene del autorizador
//!   ([`IntercomAuthorizer::reader`]), no puede emitir concesiones y exige y revalida una
//!   concesión registrada en **cada** lectura, antes de consultar el origen de datos.
//! - [`MemoryIntercom`] es el doble. Solo se puede sembrar; no expone ninguna lectura
//!   pública: sus datos se leen únicamente a través de un [`IntercomReader`].
//! - Las referencias ([`AccountId`], [`ConversationRef`]) son opacas: los IDs del
//!   proveedor se quedan dentro del módulo y su `Debug` está redactado.
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::intercom::{AccountId, ConversationRef, MemoryIntercom};
//! let memory = MemoryIntercom::default();
//! let _ = memory.read(&AccountId::new("a").unwrap(), &ConversationRef::new("c").unwrap());
//! ```
//!
//! El consumidor no puede fabricar una concesión:
//!
//! ```compile_fail
//! use omabotd::intercom::IntercomGrant;
//! let _ = IntercomGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni montar un lector sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::intercom::{IntercomReader, MemoryIntercom};
//! let _ = IntercomReader { source: Box::new(MemoryIntercom::default()) };
//! ```
//!
//! Ni leer el lector sin concesión: `read` exige siempre la concesión registrada:
//!
//! ```compile_fail
//! use omabotd::intercom::{AccountId, ConversationRef, IntercomAuthorizer, MemoryIntercom};
//! let auth = IntercomAuthorizer::new([]);
//! let reader = auth.reader(MemoryIntercom::default());
//! let _ = reader.read(&AccountId::new("a").unwrap(), &ConversationRef::new("c").unwrap());
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
mod debug_tests {
    use super::*;
    #[test]
    fn debug_redacts_conversation_content() {
        let value = Conversation {
            reference: ConversationRef::new("ref-sentinel").unwrap(),
            subject: "subject-sentinel".into(),
            messages: vec![Message {
                author: "author-sentinel".into(),
                kind: MessageKind::Customer,
                body: "body-sentinel".into(),
                ordinal: 1,
            }],
        };
        let dump = format!("{value:?}");
        for sentinel in [
            "ref-sentinel",
            "subject-sentinel",
            "author-sentinel",
            "body-sentinel",
        ] {
            assert!(!dump.contains(sentinel), "leaked {sentinel}: {dump}");
        }
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountId(String);

impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountId([oculto])")
    }
}

impl AccountId {
    pub fn new(value: impl Into<String>) -> Result<Self, IntercomError> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 128 {
            return Err(IntercomError::InvalidId);
        }
        Ok(Self(value))
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct ConversationRef(String);

impl fmt::Debug for ConversationRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ConversationRef([oculta])")
    }
}

impl ConversationRef {
    pub fn new(value: impl Into<String>) -> Result<Self, IntercomError> {
        let value = value.into();
        if value.trim().is_empty() || value.len() > 256 {
            return Err(IntercomError::InvalidId);
        }
        Ok(Self(value))
    }
}

/// Selección explícita de conversaciones permitidas para una operación.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection(BTreeSet<ConversationRef>);

impl Selection {
    pub fn new(conversations: impl IntoIterator<Item = ConversationRef>) -> Self {
        Self(conversations.into_iter().collect())
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    Read,
}

/// Prueba opaca de autorización. Solo la emite [`IntercomAuthorizer::authorize`]; el
/// consumidor no puede construirla, clonarla, alterarla ni serializarla. Lo que autoriza
/// (cuenta, selección y permiso) vive en el registro de la instancia que la emitió.
pub struct IntercomGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for IntercomGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IntercomGrant([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Conversation {
    pub reference: ConversationRef,
    pub subject: String,
    pub messages: Vec<Message>,
}
impl fmt::Debug for Conversation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Conversation")
            .field("reference", &"[redacted]")
            .field("subject", &"[redacted]")
            .field("messages", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Message {
    pub author: String,
    pub kind: MessageKind,
    pub body: String,
    pub ordinal: u64,
}
impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Message")
            .field("author", &"[redacted]")
            .field("kind", &self.kind)
            .field("body", &"[redacted]")
            .field("ordinal", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessageKind {
    Customer,
    Teammate,
    Note,
    Automation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IntercomError {
    InvalidId,
    PermissionDenied,
    ConversationNotSelected,
    InvalidGrant,
}

/// Lo que autoriza una concesión emitida.
struct GrantScope {
    account: AccountId,
    selection: Selection,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que escribe)
/// y sus lectores (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    fn validate(
        &self,
        grant: &IntercomGrant,
        account: &AccountId,
        reference: &ConversationRef,
        permission: Permission,
    ) -> Result<(), IntercomError> {
        if grant.instance != self.instance {
            return Err(IntercomError::InvalidGrant);
        }
        let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let scope = grants
            .get(&grant.nonce)
            .ok_or(IntercomError::InvalidGrant)?;
        if scope.account != *account || scope.permission != permission {
            return Err(IntercomError::InvalidGrant);
        }
        if !scope.selection.0.contains(reference) {
            return Err(IntercomError::ConversationNotSelected);
        }
        Ok(())
    }
}

/// Origen de datos interno del lector. Es privado del módulo: nadie de fuera puede
/// implementarlo ni llamarlo, así que no hay lectura sin concesión.
trait Source: Send + Sync {
    fn fetch(&self, account: &AccountId, reference: &ConversationRef) -> Option<Conversation>;
}

/// Autoriza operaciones de lectura con selección explícita y emite concesiones registradas.
pub struct IntercomAuthorizer {
    permissions: BTreeMap<AccountId, BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

impl fmt::Debug for IntercomAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IntercomAuthorizer([oculto])")
    }
}

impl IntercomAuthorizer {
    pub fn new(accounts: impl IntoIterator<Item = (AccountId, Vec<Permission>)>) -> Self {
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

    pub fn authorize(
        &self,
        account: &AccountId,
        selection: Selection,
        permission: Permission,
    ) -> Result<IntercomGrant, IntercomError> {
        if !self
            .permissions
            .get(account)
            .is_some_and(|p| p.contains(&permission))
        {
            return Err(IntercomError::PermissionDenied);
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
        Ok(IntercomGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Lector para el consumidor sobre el doble en memoria. Valida contra el registro de
    /// esta instancia; no puede emitir concesiones.
    pub fn reader(&self, memory: MemoryIntercom) -> IntercomReader {
        IntercomReader {
            registry: Arc::clone(&self.registry),
            source: Box::new(memory),
        }
    }
}

/// Lector que recibe el consumidor: exige y valida la concesión en cada lectura antes de
/// tocar el origen de datos.
pub struct IntercomReader {
    registry: Arc<Registry>,
    source: Box<dyn Source>,
}

impl fmt::Debug for IntercomReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IntercomReader([oculto])")
    }
}

impl IntercomReader {
    pub fn read(
        &self,
        grant: &IntercomGrant,
        account: &AccountId,
        reference: &ConversationRef,
    ) -> Result<Option<Conversation>, IntercomError> {
        self.registry
            .validate(grant, account, reference, Permission::Read)?;
        Ok(self.source.fetch(account, reference))
    }
}

/// Contador de consultas al doble, para comprobar en pruebas que un rechazo no tiene
/// efectos. Solo cuenta; no da acceso a los datos.
#[derive(Clone, Debug, Default)]
pub struct LookupCounter(Arc<AtomicUsize>);

impl LookupCounter {
    pub fn get(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

/// Doble determinista, completamente en memoria y sin efectos fuera del proceso. Solo se
/// siembra; se lee únicamente a través de [`IntercomReader`].
#[derive(Default)]
pub struct MemoryIntercom {
    conversations: BTreeMap<(AccountId, ConversationRef), Conversation>,
    lookups: LookupCounter,
}

impl fmt::Debug for MemoryIntercom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryIntercom([oculto])")
    }
}

impl MemoryIntercom {
    pub fn insert(&mut self, account: AccountId, conversation: Conversation) {
        self.conversations
            .insert((account, conversation.reference.clone()), conversation);
    }

    pub fn lookup_counter(&self) -> LookupCounter {
        self.lookups.clone()
    }
}

impl Source for MemoryIntercom {
    fn fetch(&self, account: &AccountId, reference: &ConversationRef) -> Option<Conversation> {
        self.lookups.0.fetch_add(1, Ordering::SeqCst);
        self.conversations
            .get(&(account.clone(), reference.clone()))
            .cloned()
    }
}
