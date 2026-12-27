//! Contrato aislado para referencias y sesiones; no conecta con ningún gestor.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::Duration;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Scope {
    server: String,
    account: String,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Reference {
    scope: Scope,
    item: String,
    field: String,
}

struct Session {
    scope: Scope,
    token: String,
    expires_at: Duration,
}

#[derive(Default)]
struct Vault {
    scope: Option<Scope>,
    session: Option<Session>,
    values: HashMap<Reference, String>,
    reads: usize,
}

#[derive(Default)]
struct SharedVault {
    vault: Vault,
    grants: HashSet<(String, Reference)>,
}

// Tampoco el formato alternativo debe revelar identificadores ni valores.
macro_rules! redacted_debug {
    ($($type:ty),+) => {$ (
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("[redactado]")
            }
        }
    )+};
}
redacted_debug!(Scope, Reference, Session, Vault, SharedVault);

impl Vault {
    fn select(&mut self, scope: Scope) {
        if self.scope.as_ref() != Some(&scope) {
            self.session = None;
        }
        self.scope = Some(scope);
    }

    fn unlock(&mut self, token: String, expires_at: Duration) {
        self.session = self.scope.clone().map(|scope| Session {
            scope,
            token,
            expires_at,
        });
    }

    fn lock(&mut self) {
        self.session = None;
    }

    fn read(&mut self, reference: &Reference, now: Duration) -> Option<&str> {
        if self.session.as_ref().is_some_and(|s| now >= s.expires_at) {
            self.lock();
        }
        let session = self.session.as_ref()?;
        if self.scope.as_ref() != Some(&reference.scope)
            || session.scope != reference.scope
            || session.token.is_empty()
        {
            return None;
        }
        self.reads += 1;
        self.values.get(reference).map(String::as_str)
    }
}

impl SharedVault {
    fn grant(&mut self, bot: &str, reference: &Reference) {
        self.grants.insert((bot.into(), reference.clone()));
    }

    fn revoke(&mut self, bot: &str, reference: &Reference) {
        self.grants.remove(&(bot.into(), reference.clone()));
    }

    fn read(&mut self, bot: &str, reference: &Reference, now: Duration) -> Option<&str> {
        if !self.grants.contains(&(bot.into(), reference.clone())) {
            return None;
        }
        self.vault.read(reference, now)
    }
}

#[test]
fn shared_reference_requires_current_grant_and_valid_session() {
    let scope = scope("server", "account");
    let reference = reference(&scope, "item", "field");
    let another = self::reference(&scope, "another", "field");
    let mut shared = SharedVault::default();
    shared
        .vault
        .values
        .insert(reference.clone(), "value".into());
    shared
        .vault
        .values
        .insert(another.clone(), "another-value".into());
    shared.vault.select(scope.clone());
    shared.vault.unlock("token".into(), Duration::from_secs(10));

    assert_eq!(shared.read("bot-a", &reference, Duration::ZERO), None);
    assert_eq!(shared.read("bot-b", &reference, Duration::ZERO), None);
    assert_eq!(shared.vault.reads, 0);
    shared.grant("bot-a", &reference);
    shared.grant("bot-b", &reference);
    shared.grant("bot-a", &another);
    for other in [
        self::reference(&self::scope("other", "account"), "item", "field"),
        self::reference(&self::scope("server", "other"), "item", "field"),
        self::reference(&scope, "other", "field"),
        self::reference(&scope, "item", "other"),
    ] {
        assert_eq!(shared.read("bot-a", &other, Duration::ZERO), None);
    }
    assert_eq!(shared.vault.reads, 0);
    assert_eq!(
        shared.read("bot-a", &reference, Duration::ZERO),
        Some("value")
    );
    assert_eq!(
        shared.read("bot-b", &reference, Duration::ZERO),
        Some("value")
    );
    shared.revoke("bot-a", &reference);
    assert_eq!(shared.read("bot-a", &reference, Duration::ZERO), None);
    assert_eq!(shared.vault.reads, 2);
    assert_eq!(
        shared.read("bot-a", &another, Duration::ZERO),
        Some("another-value")
    );
    assert_eq!(
        shared.read("bot-b", &reference, Duration::ZERO),
        Some("value")
    );
    shared.vault.lock();
    assert_eq!(shared.read("bot-b", &reference, Duration::ZERO), None);
    shared.vault.unlock("token".into(), Duration::from_secs(10));
    assert_eq!(
        shared.read("bot-b", &reference, Duration::from_secs(10)),
        None
    );
    assert_eq!(shared.vault.reads, 4);
}

#[test]
fn shared_grants_do_not_cross_server_or_account_with_valid_sessions() {
    let original = scope("server", "account");
    let reference = reference(&original, "item", "field");
    let mut shared = SharedVault::default();
    shared.grant("bot-a", &reference);

    for (destination, value) in [
        (scope("other-server", "account"), "server-value"),
        (scope("server", "other-account"), "account-value"),
    ] {
        let other = self::reference(&destination, "item", "field");
        shared.vault.values.insert(other.clone(), value.into());
        shared.vault.select(destination);
        shared.vault.unlock("token".into(), Duration::from_secs(10));
        let reads = shared.vault.reads;
        assert_eq!(shared.read("bot-a", &other, Duration::ZERO), None);
        assert_eq!(shared.vault.reads, reads);
        shared.grant("bot-a", &other);
        assert_eq!(shared.read("bot-a", &other, Duration::ZERO), Some(value));
        assert_eq!(shared.vault.reads, reads + 1);
    }
}

#[test]
fn references_are_scoped_by_server_account_item_and_field() {
    let a = scope("server-a", "account-a");
    let b = scope("server-b", "account-a");
    let mut vault = Vault::default();
    let first = reference(&a, "item", "password");
    let second = reference(&b, "item", "password");
    vault.values.insert(first.clone(), "value-a".into());
    vault.values.insert(second.clone(), "value-b".into());
    vault.select(a.clone());
    vault.unlock("session-a".into(), Duration::from_secs(10));
    assert_eq!(vault.read(&first, Duration::ZERO), Some("value-a"));
    assert_eq!(vault.read(&second, Duration::ZERO), None);
    assert_eq!(
        vault.read(&reference(&a, "other", "password"), Duration::ZERO),
        None
    );
    assert_eq!(
        vault.read(&reference(&a, "item", "other"), Duration::ZERO),
        None
    );
    vault.select(b.clone());
    assert_eq!(vault.read(&second, Duration::ZERO), None);
    vault.select(a);
    assert_eq!(vault.read(&first, Duration::ZERO), None);
    vault.select(b);
    vault.unlock("session-b".into(), Duration::from_secs(10));
    assert_eq!(vault.read(&second, Duration::ZERO), Some("value-b"));
}

#[test]
fn references_cannot_cross_accounts_on_the_same_server() {
    let a = scope("server", "account-a");
    let b = scope("server", "account-b");
    let first = reference(&a, "item", "field");
    let second = reference(&b, "item", "field");
    let mut vault = Vault::default();
    vault.values.insert(first.clone(), "value-a".into());
    vault.values.insert(second.clone(), "value-b".into());
    vault.select(a);
    vault.unlock("session-a".into(), Duration::from_secs(10));
    assert_eq!(vault.read(&first, Duration::ZERO), Some("value-a"));
    assert_eq!(vault.read(&second, Duration::ZERO), None);
    vault.select(b);
    vault.unlock("session-b".into(), Duration::from_secs(10));
    assert_eq!(vault.read(&second, Duration::ZERO), Some("value-b"));
    assert_eq!(vault.read(&first, Duration::ZERO), None);
}

#[test]
fn expiration_lock_and_scope_changes_invalidate_the_session() {
    let a = scope("server-a", "account-a");
    let r = reference(&a, "item", "field");
    let mut vault = Vault::default();
    vault.values.insert(r.clone(), "value".into());
    vault.select(a.clone());
    vault.unlock("token".into(), Duration::from_secs(10));
    vault.select(a.clone());
    assert_eq!(vault.read(&r, Duration::from_secs(9)), Some("value"));
    assert_eq!(vault.read(&r, Duration::from_secs(10)), None);
    assert_eq!(vault.read(&r, Duration::ZERO), None);
    vault.unlock("token".into(), Duration::from_secs(10));
    vault.lock();
    assert_eq!(vault.read(&r, Duration::ZERO), None);
    vault.unlock("token".into(), Duration::from_secs(10));
    vault.select(scope("server-a", "account-b"));
    vault.select(a);
    assert_eq!(vault.read(&r, Duration::ZERO), None);
}

#[test]
fn debug_redacts_every_sentinel_in_both_formats() {
    let scope = scope("sentinel-server", "sentinel-account");
    let reference = reference(&scope, "sentinel-item", "sentinel-field");
    let session = Session {
        scope: scope.clone(),
        token: "sentinel-token".into(),
        expires_at: Duration::from_secs(1),
    };
    let mut vault = Vault::default();
    vault.select(scope.clone());
    vault.unlock("sentinel-token".into(), Duration::from_secs(1));
    vault
        .values
        .insert(reference.clone(), "sentinel-value".into());
    let mut shared = SharedVault::default();
    shared.vault.select(scope.clone());
    shared
        .vault
        .unlock("sentinel-token".into(), Duration::from_secs(1));
    shared
        .vault
        .values
        .insert(reference.clone(), "sentinel-value".into());
    shared.grant("sentinel-bot", &reference);
    for output in [
        format!("{scope:?}"),
        format!("{scope:#?}"),
        format!("{reference:?}"),
        format!("{reference:#?}"),
        format!("{session:?}"),
        format!("{session:#?}"),
        format!("{vault:?}"),
        format!("{vault:#?}"),
        format!("{shared:?}"),
        format!("{shared:#?}"),
    ] {
        assert!(output == "[redactado]");
    }
}

fn scope(server: &str, account: &str) -> Scope {
    Scope {
        server: server.into(),
        account: account.into(),
    }
}

fn reference(scope: &Scope, item: &str, field: &str) -> Reference {
    Reference {
        scope: scope.clone(),
        item: item.into(),
        field: field.into(),
    }
}
