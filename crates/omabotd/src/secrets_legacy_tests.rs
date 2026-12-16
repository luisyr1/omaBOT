use std::sync::atomic::{AtomicBool, Ordering};

use zbus::{OwnedVariant, Str, Variant};

use super::*;

const ROOT: &str = "/org/freedesktop/secrets";
const DEFAULT: &str = "/org/freedesktop/secrets/collection/default";
const DEFAULT_ENTRY: &str = "/org/freedesktop/secrets/collection/default/1";
const ENTRY: &str = "/org/freedesktop/secrets/collection/previous/1";
const SESSION: &str = "/org/freedesktop/secrets/session/test";
const REFERENCE: &str = "referencia-ficticia";
const DEFAULT_REFERENCE: &str = "referencia-predeterminada-ficticia";

fn path(value: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(value).unwrap()
}

struct Entry {
    locked: AtomicBool,
    secret: Mutex<Option<Vec<u8>>>,
}

impl Entry {
    fn seeded() -> Arc<Self> {
        Arc::new(Self {
            locked: AtomicBool::new(true),
            secret: Mutex::new(Some(b"anterior".to_vec())),
        })
    }
}

struct Service(Arc<Entry>);

#[zbus::interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    #[zbus(out_args("output", "result"))]
    fn open_session(
        &self,
        algorithm: &str,
        _input: Variant<'_>,
    ) -> (OwnedVariant, OwnedObjectPath) {
        assert_eq!(algorithm, "plain");
        (OwnedVariant::from(Str::from("")), path(SESSION))
    }

    fn read_alias(&self, name: &str) -> OwnedObjectPath {
        assert_eq!(name, "default");
        path(DEFAULT)
    }

    #[zbus(out_args("unlocked", "locked"))]
    fn search_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        assert_eq!(attributes["service"], "omabot");
        assert_eq!(attributes["target"], "default");
        if attributes["username"] == DEFAULT_REFERENCE || self.0.secret.lock().unwrap().is_none() {
            return (vec![], vec![]);
        }
        assert_eq!(attributes["username"], REFERENCE);
        if self.0.locked.load(Ordering::Relaxed) {
            (vec![], vec![path(ENTRY)])
        } else {
            (vec![path(ENTRY)], vec![])
        }
    }
}

struct DefaultCollection(Arc<Entry>);

#[zbus::interface(name = "org.freedesktop.Secret.Collection")]
impl DefaultCollection {
    #[zbus(property)]
    fn locked(&self) -> bool {
        false
    }

    fn search_items(&self, attributes: HashMap<String, String>) -> Vec<OwnedObjectPath> {
        assert_eq!(attributes["service"], "omabot");
        assert!(!attributes.contains_key("target"));
        if attributes["username"] == DEFAULT_REFERENCE && self.0.secret.lock().unwrap().is_some() {
            vec![path(DEFAULT_ENTRY)]
        } else {
            vec![]
        }
    }
}

type WireSecret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

struct LegacyItem(Arc<Entry>);

#[zbus::interface(name = "org.freedesktop.Secret.Item")]
impl LegacyItem {
    #[zbus(property)]
    fn locked(&self) -> bool {
        self.0.locked.load(Ordering::Relaxed)
    }

    fn get_secret(&self, session: OwnedObjectPath) -> WireSecret {
        assert!(!self.locked());
        (
            session,
            vec![],
            self.0.secret.lock().unwrap().clone().unwrap(),
            "text/plain".into(),
        )
    }

    fn set_secret(&self, value: WireSecret) {
        assert!(!self.locked());
        *self.0.secret.lock().unwrap() = Some(value.2);
    }

    fn delete(&self) -> OwnedObjectPath {
        assert!(!self.locked());
        *self.0.secret.lock().unwrap() = None;
        path("/")
    }
}

// Ejecutar con dbus-run-session. La marca impide registrar el proveedor
// simulado accidentalmente en la sesión gráfica de la persona.
#[tokio::test]
#[ignore = "requiere un bus privado: dbus-run-session -- env OMABOT_TEST_PRIVATE_KEYRING=1 cargo test -p omabotd legacy_item_outside_default -- --ignored"]
async fn legacy_item_outside_default() {
    assert_eq!(
        std::env::var("OMABOT_TEST_PRIVATE_KEYRING").as_deref(),
        Ok("1")
    );
    let entry = Entry::seeded();
    let default_entry = Entry::seeded();
    let provider = zbus::connection::Builder::session()
        .name(PROVIDER)
        .serve_at(ROOT, Service(entry.clone()))
        .serve_at(DEFAULT, DefaultCollection(default_entry.clone()))
        .serve_at(DEFAULT_ENTRY, LegacyItem(default_entry.clone()))
        .serve_at(ENTRY, LegacyItem(entry.clone()))
        .build()
        .await
        .unwrap();
    assert_eq!(
        metadata_probe(&provider).await.unwrap(),
        KeyringStatus::Ready
    );
    let client = SecretService::connect(EncryptionType::Plain).await.unwrap();

    exercise_item(&client, REFERENCE, &entry).await;
    exercise_item(&client, DEFAULT_REFERENCE, &default_entry).await;
}

async fn exercise_item(client: &SecretService<'_>, reference: &str, entry: &Entry) {
    assert_eq!(
        KeyringStore::read_from(client, reference)
            .await
            .unwrap_err()
            .0,
        KeyringStatus::Locked
    );
    assert_eq!(
        KeyringStore::write_to(client, reference, "nueva")
            .await
            .unwrap_err()
            .0,
        KeyringStatus::Locked
    );
    assert_eq!(
        KeyringStore::remove_from(client, reference)
            .await
            .unwrap_err()
            .0,
        KeyringStatus::Locked
    );

    // Equivale a desbloquear la colección antigua en el gestor del llavero.
    entry.locked.store(false, Ordering::Relaxed);
    assert_eq!(
        KeyringStore::read_from(client, reference)
            .await
            .unwrap()
            .as_deref(),
        Some("anterior")
    );
    KeyringStore::write_to(client, reference, "nueva")
        .await
        .unwrap();
    assert_eq!(
        KeyringStore::read_from(client, reference)
            .await
            .unwrap()
            .as_deref(),
        Some("nueva")
    );
    KeyringStore::remove_from(client, reference).await.unwrap();
    assert_eq!(
        KeyringStore::read_from(client, reference).await.unwrap(),
        None
    );
}
