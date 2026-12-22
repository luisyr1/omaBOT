//! Contrato local preparatorio para lectura y autorización de Pipedrive.
//!
//! `MemoryPipedrive` usa únicamente registros sintéticos. No implementa API, red, OAuth,
//! credenciales, paginación remota ni escrituras; sirve para fijar límites y probar el contrato.

use std::{
    collections::BTreeMap,
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_OPAQUE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct AccountRef(String);

impl AccountRef {
    pub fn from_local_fixture(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}
impl fmt::Debug for AccountRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountRef([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct PersonRef(u64);
impl fmt::Debug for PersonRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PersonRef([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Person {
    pub reference: PersonRef,
    pub name: String,
    pub organization: Option<String>,
    pub owner: Option<String>,
}

impl fmt::Debug for Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Person")
            .field("reference", &self.reference)
            .field("name", &"[oculto]")
            .field("organization", &"[oculto]")
            .field("owner", &"[oculto]")
            .finish()
    }
}

/// Semilla ficticia aceptada solo al construir el doble local.
#[derive(Clone, Eq, PartialEq)]
pub struct PersonSeed {
    pub id: String,
    pub name: String,
    pub organization: Option<String>,
    pub owner: Option<String>,
}

impl fmt::Debug for PersonSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersonSeed")
            .field("id", &"[oculto]")
            .field("name", &"[oculto]")
            .field("organization", &"[oculto]")
            .field("owner", &"[oculto]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Permissions {
    pub read_people: bool,
    pub authorize_follow_up: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    ReadDenied,
    AuthorizationDenied,
    InvalidGrant,
    InvalidSelection,
    InvalidReference,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Selection {
    account: AccountRef,
    nonce: u64,
}
impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Selection([oculto])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct Grant {
    id: u64,
    account: AccountRef,
    selection_nonce: u64,
    permissions: Permissions,
}
impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Grant([oculto])")
    }
}

/// Lectura y búsqueda son independientes de la emisión/revocación de autorizaciones.
pub trait PipedriveReader {
    fn select_account(&mut self, account: &AccountRef) -> Result<Selection, Error>;
    fn people(&self, selection: &Selection, grant: &Grant) -> Result<Vec<Person>, Error>;
    fn person(
        &self,
        selection: &Selection,
        grant: &Grant,
        reference: &PersonRef,
    ) -> Result<Person, Error>;
}

trait PipedriveAuthorizer {
    #[cfg(test)]
    fn authorize(
        &mut self,
        selection: &Selection,
        permissions: Permissions,
        approval: &Approval,
    ) -> Result<Grant, Error>;
    #[cfg(test)]
    fn revoke(&mut self, grant: &Grant);
    fn validate(
        &self,
        selection: &Selection,
        grant: &Grant,
        required: Permissions,
    ) -> Result<(), Error>;
}

/// Decisión de aprobación opaca. Solo la capa de confianza puede crearla.
#[cfg(test)]
struct Approval {
    _private: (),
}

#[cfg(test)]
impl Approval {
    fn approved() -> Self {
        Self { _private: () }
    }
}

/// Doble determinista, con concesiones registradas en esta instancia y revocables.
#[derive(Default)]
pub struct MemoryPipedrive {
    accounts: BTreeMap<AccountRef, BTreeMap<String, Person>>,
    references: BTreeMap<u64, (AccountRef, String)>,
    selections: BTreeMap<u64, AccountRef>,
    grants: BTreeMap<u64, (AccountRef, u64, Permissions)>,
}

impl MemoryPipedrive {
    pub fn new(records: impl IntoIterator<Item = (AccountRef, PersonSeed)>) -> Self {
        let mut this = Self::default();
        for (account, seed) in records {
            let person = Person {
                reference: PersonRef(this.fresh()),
                name: seed.name,
                organization: seed.organization,
                owner: seed.owner,
            };
            this.references
                .insert(person.reference.0, (account.clone(), seed.id.clone()));
            this.accounts
                .entry(account)
                .or_default()
                .insert(seed.id, person);
        }
        this
    }

    fn fresh(&mut self) -> u64 {
        NEXT_OPAQUE_ID.fetch_add(1, Ordering::Relaxed)
    }
}

impl PipedriveReader for MemoryPipedrive {
    fn select_account(&mut self, account: &AccountRef) -> Result<Selection, Error> {
        self.selection(account)
    }
    fn people(&self, selection: &Selection, grant: &Grant) -> Result<Vec<Person>, Error> {
        self.validate(
            selection,
            grant,
            Permissions {
                read_people: true,
                authorize_follow_up: false,
            },
        )?;
        Ok(self
            .accounts
            .get(&selection.account)
            .ok_or(Error::InvalidSelection)?
            .values()
            .cloned()
            .collect())
    }
    fn person(
        &self,
        selection: &Selection,
        grant: &Grant,
        reference: &PersonRef,
    ) -> Result<Person, Error> {
        self.people(selection, grant)?;
        let Some((account, provider_id)) = self.references.get(&reference.0) else {
            return Err(Error::InvalidReference);
        };
        if account != &selection.account {
            return Err(Error::InvalidReference);
        }
        self.accounts
            .get(account)
            .and_then(|people| people.get(provider_id))
            .cloned()
            .ok_or(Error::InvalidReference)
    }
}

impl PipedriveAuthorizer for MemoryPipedrive {
    #[cfg(test)]
    fn authorize(
        &mut self,
        selection: &Selection,
        permissions: Permissions,
        approval: &Approval,
    ) -> Result<Grant, Error> {
        let _ = approval;
        if !self
            .selections
            .get(&selection.nonce)
            .is_some_and(|a| a == &selection.account)
        {
            return Err(Error::AuthorizationDenied);
        }
        let id = self.fresh();
        self.grants.insert(
            id,
            (selection.account.clone(), selection.nonce, permissions),
        );
        Ok(Grant {
            id,
            account: selection.account.clone(),
            selection_nonce: selection.nonce,
            permissions,
        })
    }
    #[cfg(test)]
    fn revoke(&mut self, grant: &Grant) {
        self.grants.remove(&grant.id);
    }
    fn validate(
        &self,
        selection: &Selection,
        grant: &Grant,
        required: Permissions,
    ) -> Result<(), Error> {
        let Some((account, nonce, permissions)) = self.grants.get(&grant.id) else {
            return Err(Error::InvalidGrant);
        };
        if account != &selection.account
            || *nonce != selection.nonce
            || grant.account != *account
            || grant.selection_nonce != *nonce
            || grant.permissions != *permissions
            || (required.read_people && !permissions.read_people)
            || (required.authorize_follow_up && !permissions.authorize_follow_up)
        {
            return Err(Error::InvalidGrant);
        }
        Ok(())
    }
}

impl MemoryPipedrive {
    fn selection(&mut self, account: &AccountRef) -> Result<Selection, Error> {
        if !self.accounts.contains_key(account) {
            return Err(Error::InvalidSelection);
        }
        let nonce = self.fresh();
        self.selections.insert(nonce, account.clone());
        Ok(Selection {
            account: account.clone(),
            nonce,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(id: &str, name: &str) -> PersonSeed {
        PersonSeed {
            id: id.into(),
            name: name.into(),
            organization: None,
            owner: None,
        }
    }

    #[test]
    fn same_provider_id_has_distinct_account_bound_references() {
        let a = AccountRef::from_local_fixture("cuenta-a");
        let b = AccountRef::from_local_fixture("cuenta-b");
        let mut double = MemoryPipedrive::new([
            (a.clone(), seed("id-igual", "Ana A")),
            (b.clone(), seed("id-igual", "Ana B")),
        ]);
        let sa = double.select_account(&a).unwrap();
        let sb = double.select_account(&b).unwrap();
        let approval = Approval::approved();
        let permissions = Permissions {
            read_people: true,
            authorize_follow_up: false,
        };
        let ga = double.authorize(&sa, permissions, &approval).unwrap();
        let gb = double.authorize(&sb, permissions, &approval).unwrap();
        let reference = double.people(&sa, &ga).unwrap().remove(0).reference;
        assert_eq!(
            double.person(&sb, &gb, &reference),
            Err(Error::InvalidReference)
        );
    }

    #[test]
    fn revoked_grant_is_rejected() {
        let account = AccountRef::from_local_fixture("cuenta");
        let mut double = MemoryPipedrive::new([(account.clone(), seed("p-1", "Ana"))]);
        let selection = double.select_account(&account).unwrap();
        let approval = Approval::approved();
        let permissions = Permissions {
            read_people: true,
            authorize_follow_up: false,
        };
        let grant = double
            .authorize(&selection, permissions, &approval)
            .unwrap();
        assert_eq!(double.people(&selection, &grant).unwrap().len(), 1);
        double.revoke(&grant);
        assert_eq!(double.people(&selection, &grant), Err(Error::InvalidGrant));
    }

    #[test]
    fn grants_are_instance_scoped_and_insufficient_permissions_have_no_effect() {
        let account = AccountRef::from_local_fixture("cuenta");
        let mut left = MemoryPipedrive::new([(account.clone(), seed("p-1", "Ana"))]);
        let mut right = MemoryPipedrive::new([(account.clone(), seed("p-1", "Ana"))]);
        let selection = left.select_account(&account).unwrap();
        let right_selection = right.select_account(&account).unwrap();
        let approval = Approval::approved();
        let grant = left
            .authorize(&selection, Permissions::default(), &approval)
            .unwrap();

        assert_eq!(left.people(&selection, &grant), Err(Error::InvalidGrant));
        assert_eq!(
            right.people(&right_selection, &grant),
            Err(Error::InvalidGrant)
        );
    }

    #[test]
    fn person_lookup_without_read_permission_has_no_effect_and_debug_is_redacted() {
        let account = AccountRef::from_local_fixture("CENTINELA-cuenta");
        let seed = PersonSeed {
            id: "CENTINELA-referencia".into(),
            name: "CENTINELA-contenido".into(),
            organization: Some("CENTINELA-organizacion".into()),
            owner: Some("CENTINELA-propietario".into()),
        };
        let mut double = MemoryPipedrive::new([(account.clone(), seed.clone())]);
        let selection = double.select_account(&account).unwrap();
        let approval = Approval::approved();
        let grant = double
            .authorize(&selection, Permissions::default(), &approval)
            .unwrap();
        let unrestricted_grant = double
            .authorize(
                &selection,
                Permissions {
                    read_people: true,
                    authorize_follow_up: false,
                },
                &approval,
            )
            .unwrap();
        let reference = double
            .people(&selection, &unrestricted_grant)
            .unwrap()
            .remove(0)
            .reference;

        assert_eq!(
            double.person(&selection, &grant, &reference),
            Err(Error::InvalidGrant)
        );

        let people = double.people(&selection, &unrestricted_grant).unwrap();
        for output in [format!("{seed:?}"), format!("{:?}", people)] {
            for sentinel in [
                "CENTINELA-referencia",
                "CENTINELA-contenido",
                "CENTINELA-organizacion",
                "CENTINELA-propietario",
            ] {
                assert!(
                    !output.contains(sentinel),
                    "Debug expuso {sentinel}: {output}"
                );
            }
        }
        assert_eq!(
            double
                .people(&selection, &unrestricted_grant)
                .unwrap()
                .len(),
            1
        );

        for output in [
            format!("{account:?}"),
            format!("{selection:?}"),
            format!("{grant:?}"),
            format!("{reference:?}"),
            format!("{:?}", people),
        ] {
            for sentinel in [
                "CENTINELA-cuenta",
                "CENTINELA-referencia",
                "CENTINELA-contenido",
                "CENTINELA-organizacion",
                "CENTINELA-propietario",
            ] {
                assert!(
                    !output.contains(sentinel),
                    "Debug expuso {sentinel}: {output}"
                );
            }
        }
    }

    #[test]
    fn references_and_grants_have_redacted_debug_output() {
        let account = AccountRef::from_local_fixture("portal-sintetico-secreto");
        let mut double =
            MemoryPipedrive::new([(account.clone(), seed("id-remoto-sintetico", "Ana"))]);
        let selection = double.select_account(&account).unwrap();
        let approval = Approval::approved();
        let grant = double
            .authorize(
                &selection,
                Permissions {
                    read_people: true,
                    authorize_follow_up: true,
                },
                &approval,
            )
            .unwrap();
        let person = double.people(&selection, &grant).unwrap().remove(0);

        assert!(!format!("{:?}", person.reference).contains("id-remoto-sintetico"));
        assert!(!format!("{:?}", grant).contains("portal-sintetico-secreto"));
    }
}
