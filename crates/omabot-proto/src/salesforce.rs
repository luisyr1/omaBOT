//! Contrato local preparatorio de lectura de Salesforce.
//!
//! Solo ofrece tipos e interfaces y un doble determinista en memoria con datos sintéticos.
//! No integra una API, red, OAuth ni credenciales y no debe usarse como cliente de producción.
//!
//! Los consumidores externos no pueden fabricar identidades o concesiones:
//!
//! ```compile_fail
//! use omabot_proto::salesforce::AccountId;
//! let account = AccountId::new("account");
//! ```
//!
//! ```compile_fail
//! use omabot_proto::salesforce::{AccountId, InMemorySalesforce, Permissions, Record, SelectionId, SalesforceAuthorizer};
//! let mut db = InMemorySalesforce::new(std::iter::empty::<(AccountId, SelectionId, Record)>());
//! db.authorize(todo!(), todo!(), Permissions { list: true, read: true });
//! ```
//!
//! ```compile_fail
//! use omabot_proto::salesforce::SalesforceGrant;
//! let grant = SalesforceGrant { instance: 1, nonce: 1, account: todo!(), selection: todo!(), permissions: todo!() };
//! ```

use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Identificador local de cuenta (no contiene credenciales).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AccountId(String);

impl AccountId {
    #[cfg(test)]
    fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountId([redactado])")
    }
}

/// Selección explícita de datos autorizados.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SelectionId(String);

impl SelectionId {
    #[cfg(test)]
    fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

impl fmt::Debug for SelectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SelectionId([redactado])")
    }
}

/// Permisos locales concedidos para una selección.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    list: bool,
    read: bool,
}

/// Concesión emitida por el autorizador. Su contenido no se puede fabricar externamente.
#[derive(Clone, PartialEq, Eq)]
pub struct SalesforceGrant {
    instance: u64,
    nonce: u64,
    account: AccountId,
    selection: SelectionId,
    permissions: Permissions,
}

impl fmt::Debug for SalesforceGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SalesforceGrant([redactado])")
    }
}

/// Referencia opaca a un registro devuelta por el lector.
#[derive(Clone, PartialEq, Eq)]
pub struct RecordRef {
    instance: u64,
    nonce: u64,
    account: AccountId,
    selection: SelectionId,
}

impl fmt::Debug for RecordRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecordRef([redactado])")
    }
}

/// Vista sintética de un registro, sin identificador del proveedor.
#[derive(Clone, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub category: String,
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Record([redactado])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SalesforceError {
    InvalidGrant,
    InvalidReference,
    PermissionDenied,
}

/// Superficie de autorización, separada de las operaciones de lectura.
#[cfg(test)]
trait SalesforceAuthorizer {
    fn authorize(
        &mut self,
        account: AccountId,
        selection: SelectionId,
        permissions: Permissions,
    ) -> SalesforceGrant;
    fn revoke(&mut self, grant: &SalesforceGrant);
}

/// Superficie de lectura: cada método valida de nuevo la concesión registrada.
pub trait SalesforceReader {
    fn list(&mut self, grant: &SalesforceGrant) -> Result<Vec<RecordRef>, SalesforceError>;
    fn read(
        &mut self,
        grant: &SalesforceGrant,
        reference: &RecordRef,
    ) -> Result<Record, SalesforceError>;
}

#[derive(Debug, Clone)]
struct Fixture {
    account: AccountId,
    selection: SelectionId,
    record: Record,
}

/// Doble determinista en memoria; los datos de entrada deben ser sintéticos.
#[derive(Clone)]
pub struct InMemorySalesforce {
    instance: u64,
    grants: Arc<Mutex<GrantRegistry>>,
    records: BTreeMap<u64, Fixture>,
}

impl fmt::Debug for InMemorySalesforce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InMemorySalesforce([redactado])")
    }
}

#[derive(Debug, Default)]
struct GrantRegistry {
    #[cfg(test)]
    sequence: u64,
    grants: BTreeMap<u64, SalesforceGrant>,
}

impl InMemorySalesforce {
    pub fn new(fixtures: impl IntoIterator<Item = (AccountId, SelectionId, Record)>) -> Self {
        let instance = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let records = fixtures
            .into_iter()
            .enumerate()
            .map(|(i, (account, selection, record))| {
                (
                    (i + 1) as u64,
                    Fixture {
                        account,
                        selection,
                        record,
                    },
                )
            })
            .collect();
        Self {
            instance,
            grants: Arc::new(Mutex::new(GrantRegistry::default())),
            records,
        }
    }

    fn validate(&self, grant: &SalesforceGrant) -> Result<(), SalesforceError> {
        let registry = self
            .grants
            .lock()
            .map_err(|_| SalesforceError::InvalidGrant)?;
        if grant.instance != self.instance || registry.grants.get(&grant.nonce) != Some(grant) {
            return Err(SalesforceError::InvalidGrant);
        }
        Ok(())
    }
}

#[cfg(test)]
impl SalesforceAuthorizer for InMemorySalesforce {
    fn authorize(
        &mut self,
        account: AccountId,
        selection: SelectionId,
        permissions: Permissions,
    ) -> SalesforceGrant {
        let mut registry = self
            .grants
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.sequence += 1;
        let grant = SalesforceGrant {
            instance: self.instance,
            nonce: registry.sequence,
            account,
            selection,
            permissions,
        };
        registry.grants.insert(grant.nonce, grant.clone());
        grant
    }

    fn revoke(&mut self, grant: &SalesforceGrant) {
        let Ok(mut registry) = self.grants.lock() else {
            return;
        };
        if grant.instance == self.instance && registry.grants.get(&grant.nonce) == Some(grant) {
            registry.grants.remove(&grant.nonce);
        }
    }
}

impl SalesforceReader for InMemorySalesforce {
    fn list(&mut self, grant: &SalesforceGrant) -> Result<Vec<RecordRef>, SalesforceError> {
        self.validate(grant)?;
        if !grant.permissions.list {
            return Err(SalesforceError::PermissionDenied);
        }
        Ok(self
            .records
            .iter()
            .filter(|(_, row)| row.account == grant.account && row.selection == grant.selection)
            .map(|(nonce, row)| RecordRef {
                instance: self.instance,
                nonce: *nonce,
                account: row.account.clone(),
                selection: row.selection.clone(),
            })
            .collect())
    }

    fn read(
        &mut self,
        grant: &SalesforceGrant,
        reference: &RecordRef,
    ) -> Result<Record, SalesforceError> {
        self.validate(grant)?;
        if !grant.permissions.read {
            return Err(SalesforceError::PermissionDenied);
        }
        if reference.instance != self.instance
            || reference.account != grant.account
            || reference.selection != grant.selection
        {
            return Err(SalesforceError::InvalidReference);
        }
        let row = self
            .records
            .get(&reference.nonce)
            .ok_or(SalesforceError::InvalidReference)?;
        if row.account != grant.account || row.selection != grant.selection {
            return Err(SalesforceError::InvalidReference);
        }
        Ok(row.record.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (AccountId, SelectionId, Record) {
        (
            AccountId::new("synthetic-account"),
            SelectionId::new("synthetic-selection"),
            Record {
                name: "Cuenta de prueba".into(),
                category: "demo".into(),
            },
        )
    }
    fn permissions() -> Permissions {
        Permissions {
            list: true,
            read: true,
        }
    }

    #[test]
    fn grant_and_reference_are_instance_scoped_and_revocation_is_immediate() {
        let (account, selection, record) = fixture();
        let mut first = InMemorySalesforce::new([(account.clone(), selection.clone(), record)]);
        let mut other =
            InMemorySalesforce::new([(account.clone(), selection.clone(), fixture().2)]);
        let grant = first.authorize(account.clone(), selection.clone(), permissions());
        let reference = first.list(&grant).unwrap()[0].clone();
        assert_eq!(
            other.read(&grant, &reference),
            Err(SalesforceError::InvalidGrant)
        );
        let other_grant = other.authorize(account.clone(), selection.clone(), permissions());
        assert_eq!(
            other.read(&other_grant, &reference),
            Err(SalesforceError::InvalidReference)
        );
        first.revoke(&grant);
        assert_eq!(
            first.read(&grant, &reference),
            Err(SalesforceError::InvalidGrant)
        );
    }

    #[test]
    fn denial_has_no_effect_and_debug_redacts_tokens() {
        let (account, selection, record) = fixture();
        let mut db =
            InMemorySalesforce::new([(account.clone(), selection.clone(), record.clone())]);
        let no_list = db.authorize(
            account.clone(),
            selection.clone(),
            Permissions {
                list: false,
                read: true,
            },
        );
        assert_eq!(db.list(&no_list), Err(SalesforceError::PermissionDenied));
        let denied = db.authorize(
            account.clone(),
            selection.clone(),
            Permissions {
                list: true,
                read: false,
            },
        );
        let refs = db.list(&denied).unwrap();
        assert_eq!(
            db.read(&denied, &refs[0]),
            Err(SalesforceError::PermissionDenied)
        );
        let allowed = db.authorize(account.clone(), selection.clone(), permissions());
        assert_eq!(
            db.read(&allowed, &refs[0]).unwrap().name,
            "Cuenta de prueba"
        );
        let debug = format!(
            "{no_list:?} {denied:?} {:?} {:?} {:?} {:?} {:?}",
            refs[0], account, selection, record, db
        );
        let alternate_debug = format!(
            "{no_list:#?} {denied:#?} {:#?} {account:#?} {selection:#?} {record:#?} {db:#?}",
            refs[0]
        );
        for output in [debug, alternate_debug] {
            for sentinel in [
                "synthetic-account",
                "synthetic-selection",
                "Cuenta de prueba",
                "demo",
            ] {
                assert!(!output.contains(sentinel), "se filtró {sentinel}");
            }
        }
    }

    #[test]
    fn references_are_scoped_to_account_and_selection() {
        let (account, selection, record) = fixture();
        let mut db = InMemorySalesforce::new([(account.clone(), selection.clone(), record)]);
        let grant = db.authorize(account.clone(), selection.clone(), permissions());
        let reference = db.list(&grant).unwrap().remove(0);
        let other_selection = db.authorize(
            account.clone(),
            SelectionId::new("other-selection"),
            permissions(),
        );
        assert_eq!(
            db.read(&other_selection, &reference),
            Err(SalesforceError::InvalidReference)
        );
        let other_account = db.authorize(AccountId::new("other-account"), selection, permissions());
        assert_eq!(
            db.read(&other_account, &reference),
            Err(SalesforceError::InvalidReference)
        );
    }
}
