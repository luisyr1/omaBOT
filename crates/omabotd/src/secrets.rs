//! Secretos (claves de API, tokens de forja).
//!
//! Viven **solo** en el llavero del sistema (Secret Service en Linux: gnome-keyring, KWallet…).
//! SQLite guarda una referencia opaca (un UUID) y nunca el valor; los logs tampoco lo ven.
//! El hub usa el almacén desde `spawn_blocking`. Agotar la espera del cliente
//! no cancela una mutación en el proveedor.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hmac::{Hmac, Mac};
use omabot_proto::{ErrorCode, KeyringStatus};
use secret_service::{Collection, EncryptionType, Error, SecretService};
use zbus::{Connection, OwnedObjectPath, Proxy, proxy::CacheProperties};

use crate::config::SecretsBackend;

/// Servicio con el que se guardan las entradas en el llavero.
pub const KEYRING_SERVICE: &str = "omabot";

#[derive(Debug, thiserror::Error)]
#[error("keyring.{}: {} {}", guidance(*.0).0, guidance(*.0).1, guidance(*.0).2.unwrap_or_default())]
pub struct SecretError(pub(crate) KeyringStatus);

pub type Result<T> = std::result::Result<T, SecretError>;

/// Adapta el formato interno de `Failure` al campo tipado de la respuesta.
pub(crate) fn failure_status(code: ErrorCode, message: &str) -> Option<KeyringStatus> {
    use KeyringStatus::*;
    if code != ErrorCode::Internal {
        return None;
    }
    let (tag, _) = message.strip_prefix("keyring.")?.split_once(':')?;
    [
        NoProvider,
        NoDbus,
        Locked,
        NoCollection,
        Cancelled,
        Timeout,
        Other,
        WriteUncertain,
    ]
    .into_iter()
    .find(|status| guidance(*status).0 == tag)
}

/// Dónde se guardan los secretos.
pub trait SecretStore: Send + Sync {
    fn get(&self, reference: &str) -> Result<Option<String>>;
    /// Comprueba el acceso a una entrada existente sin leer su valor.
    fn check_access(&self, _reference: &str) -> Result<()> {
        Ok(())
    }
    /// Pide a la persona que desbloquee el llavero si está cerrado. Solo tras una acción suya.
    fn unlock(&self) -> Result<()> {
        Ok(())
    }
    /// `label` es una descripción legible para el gestor del llavero (sin el secreto).
    fn set(&self, reference: &str, label: &str, value: &str) -> Result<()>;
    /// La referencia todavía no pertenece a ninguna configuración.
    fn stage(&self, reference: &str, label: &str, value: &str) -> Result<()> {
        self.set(reference, label, value)
    }
    fn delete(&self, reference: &str) -> Result<()>;
}

/// Nueva referencia opaca para un secreto.
pub fn new_reference() -> String {
    uuid::Uuid::now_v7().to_string()
}

const PROVIDER: &str = "org.freedesktop.secrets";
const PROBE_DEADLINE: Duration = Duration::from_secs(2);
const OPERATION_DEADLINE: Duration = Duration::from_secs(10);
/// Lo que tiene la persona para escribir la contraseña del llavero.
const UNLOCK_DEADLINE: Duration = Duration::from_secs(45);

/// Solo textos propios. Una respuesta del proveedor puede contener datos privados.
pub(crate) fn guidance(
    status: KeyringStatus,
) -> (&'static str, &'static str, Option<&'static str>) {
    use KeyringStatus::*;
    match status {
        Ready => (
            "ready",
            "El llavero predeterminado está disponible y desbloqueado.",
            None,
        ),
        TemporaryBackend => (
            "temporary_backend",
            "El daemon usa el almacén temporal en memoria.",
            Some("Usa el llavero del sistema fuera del modo de pruebas."),
        ),
        NoProvider => (
            "no_provider",
            "No hay un proveedor de Secret Service disponible en esta sesión.",
            Some(concat!(
                "Si ya tienes un proveedor de Secret Service, actívalo en tu sesión gráfica. Si no tienes ninguno, usa solo la orden de tu distribución para instalar GNOME Keyring y Seahorse.\n",
                "Omarchy (Arch) → sudo pacman -S gnome-keyring seahorse\n",
                "Fedora con DNF → sudo dnf install gnome-keyring seahorse\n",
                "En otras ediciones de Fedora, como Silverblue, consulta la guía de tu edición.\n",
                "Ubuntu → sudo apt install gnome-keyring seahorse\n",
                "Si no sabes qué distribución usas, consulta la guía de tu sistema antes de ejecutar órdenes.\n",
                "Tras la instalación, cierra la sesión gráfica, vuelve a entrar e inténtalo de nuevo.",
            )),
        ),
        NoDbus => (
            "no_dbus",
            "El daemon no puede conectar con D-Bus de usuario.",
            Some(
                "Cierra la sesión gráfica y vuelve a entrar con el mismo usuario. Comprueba el bus desde esa sesión con `busctl --user list`.",
            ),
        ),
        Locked => (
            "locked",
            "La colección necesaria del llavero está bloqueada.",
            Some(
                "Abre el gestor del llavero (Seahorse si usas GNOME Keyring). Desbloquea la colección de omaBOT o, para una clave nueva, la predeterminada. Vuelve a intentarlo.",
            ),
        ),
        NoCollection => (
            "no_collection",
            "Secret Service no tiene un llavero predeterminado.",
            Some(
                "En el gestor de tu proveedor de secretos, marca como predeterminada una colección existente. Solo si no hay ninguna adecuada, crea una colección protegida y selecciónala.",
            ),
        ),
        Cancelled => (
            "cancelled",
            "Cancelaste el diálogo del llavero.",
            Some("Vuelve a guardar la clave y acepta el diálogo de desbloqueo."),
        ),
        Timeout => (
            "timeout",
            "El llavero no respondió dentro del plazo.",
            Some(
                "Cierra cualquier diálogo pendiente del llavero. Comprueba en el gestor del llavero si está bloqueado y desbloquéalo si hace falta. Vuelve a intentarlo.",
            ),
        ),
        WriteUncertain => (
            "write_uncertain",
            "No se pudo confirmar la operación del llavero.",
            Some(
                "Comprueba la colección de omaBOT en el gestor del llavero, desbloquéala si hace falta y vuelve a intentarlo. Si sigue sin confirmarse para la misma entrada, vuelve a iniciar la sesión gráfica antes de reintentar.",
            ),
        ),
        Other => (
            "other",
            "No se pudo acceder al llavero.",
            Some(
                "Ejecuta `busctl --user status org.freedesktop.secrets` desde la sesión gráfica para comprobar si el proveedor responde.",
            ),
        ),
    }
}

fn bus_error(error: zbus::Error) -> SecretError {
    let status = match error {
        zbus::Error::MethodError(name, ..) => match name.as_str() {
            "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner" => KeyringStatus::NoProvider,
            "org.freedesktop.DBus.Error.Timeout"
            | "org.freedesktop.DBus.Error.TimedOut"
            | "org.freedesktop.DBus.Error.NoReply" => KeyringStatus::Timeout,
            "org.freedesktop.DBus.Error.Disconnected" => KeyringStatus::NoDbus,
            "org.freedesktop.Secret.Error.IsLocked" => KeyringStatus::Locked,
            _ => KeyringStatus::Other,
        },
        zbus::Error::FDO(error) => return fdo_error(*error),
        zbus::Error::Address(_) | zbus::Error::Handshake(_) | zbus::Error::InputOutput(_) => {
            KeyringStatus::NoDbus
        }
        _ => KeyringStatus::Other,
    };
    SecretError(status)
}

fn fdo_error(error: zbus::fdo::Error) -> SecretError {
    use zbus::fdo::Error::*;
    SecretError(match error {
        ZBus(error) => return bus_error(error),
        ServiceUnknown(_) | NameHasNoOwner(_) => KeyringStatus::NoProvider,
        NoReply(_) | Timeout(_) | TimedOut(_) => KeyringStatus::Timeout,
        Disconnected(_) => KeyringStatus::NoDbus,
        _ => KeyringStatus::Other,
    })
}

fn service_error(error: Error) -> SecretError {
    match error {
        Error::Zbus(error) => bus_error(error),
        Error::ZbusFdo(error) => fdo_error(error),
        Error::Unavailable | Error::PromptDisconnected => SecretError(KeyringStatus::NoDbus),
        Error::Locked => SecretError(KeyringStatus::Locked),
        Error::Prompt => SecretError(KeyringStatus::Cancelled),
        _ => SecretError(KeyringStatus::Other),
    }
}

async fn bounded<T>(deadline: Duration, operation: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(deadline, operation)
        .await
        .map_err(|_| SecretError(KeyringStatus::Timeout))?
}

async fn metadata_probe(bus: &Connection) -> Result<KeyringStatus> {
    let service = Proxy::new(
        bus,
        PROVIDER,
        "/org/freedesktop/secrets",
        "org.freedesktop.Secret.Service",
    )
    .await
    .map_err(bus_error)?;
    collection_status(
        async {
            service
                .call("ReadAlias", &("default",))
                .await
                .map_err(bus_error)
        },
        async |path| {
            let collection = zbus::proxy::Builder::<Proxy<'_>>::new(bus)
                .destination(PROVIDER)
                .path(path)
                .interface("org.freedesktop.Secret.Collection")
                .cache_properties(CacheProperties::No)
                .build()
                .await
                .map_err(bus_error)?;
            collection.get_property("Locked").await.map_err(bus_error)
        },
    )
    .await
}

async fn collection_status<F: Future<Output = Result<bool>>>(
    alias: impl Future<Output = Result<OwnedObjectPath>>,
    read_locked: impl FnOnce(OwnedObjectPath) -> F,
) -> Result<KeyringStatus> {
    let path = alias.await?;
    if path.as_str() == "/" {
        return Ok(KeyringStatus::NoCollection);
    }
    Ok(if read_locked(path).await? {
        KeyringStatus::Locked
    } else {
        KeyringStatus::Ready
    })
}

pub(crate) async fn probe(backend: SecretsBackend) -> KeyringStatus {
    if backend == SecretsBackend::Memory {
        return KeyringStatus::TemporaryBackend;
    }
    probe_connection(Connection::session()).await
}

async fn probe_connection(
    connect: impl Future<Output = zbus::Result<Connection>>,
) -> KeyringStatus {
    bounded(PROBE_DEADLINE, async {
        let bus = connect
            .await
            .map_err(|_| SecretError(KeyringStatus::NoDbus))?;
        metadata_probe(&bus).await
    })
    .await
    .unwrap_or_else(|error| error.0)
}

/// Llavero del sistema, conservando el formato de entradas de keyring 3.
#[derive(Default)]
pub struct KeyringStore {
    mutations: Mutex<HashMap<String, MutationSlot>>,
}

#[derive(Clone)]
enum Mutation {
    Stage,
    Set(WriteProof),
    Delete,
}

// Permite verificar una escritura pendiente sin retener la clave en el daemon.
#[derive(Clone)]
struct WriteProof {
    nonce: [u8; 32],
    tag: [u8; 32],
}

impl WriteProof {
    fn new(value: &str) -> Result<Self> {
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| SecretError(KeyringStatus::Other))?;
        let mac = Self::mac(&nonce, value)?;
        Ok(Self {
            nonce,
            tag: mac.finalize().into_bytes().into(),
        })
    }

    fn mac(nonce: &[u8; 32], value: &str) -> Result<Hmac<sha2::Sha256>> {
        let mut mac = Hmac::new_from_slice(nonce).map_err(|_| SecretError(KeyringStatus::Other))?;
        mac.update(value.as_bytes());
        Ok(mac)
    }

    fn matches(&self, value: &str) -> Result<bool> {
        Ok(Self::mac(&self.nonce, value)?
            .verify_slice(&self.tag)
            .is_ok())
    }
}

type MutationSlot = Arc<tokio::sync::Mutex<Option<Mutation>>>;

async fn wait_mutation<F: Future<Output = Result<bool>> + Send + 'static>(
    deadline: Duration,
    slot: MutationSlot,
    mutation: Mutation,
    operation: impl Future<Output = Result<()>> + Send + 'static,
    reconcile: impl Fn(Mutation) -> F + Send + Sync + 'static,
) -> Result<()> {
    let uncertain = || SecretError(KeyringStatus::WriteUncertain);
    let mut pending = slot.try_lock_owned().map_err(|_| uncertain())?;
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let (released_tx, released_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = tokio::time::timeout(deadline.saturating_mul(2), async {
            if let Some(previous) = pending.as_ref()
                && !matches!(reconcile(previous.clone()).await, Ok(true))
            {
                return Err(uncertain());
            }
            *pending = None;
            if result_tx.is_closed() {
                return Err(uncertain());
            }
            // Una cancelación local no cancela el método remoto. Conserva la
            // mutación antes de esperar para no perderla al vencer el plazo.
            *pending = Some(mutation);
            operation.await
        })
        .await
        .unwrap_or_else(|_| Err(uncertain()));
        let saved = result.is_ok();
        let unknown = matches!(result, Err(SecretError(KeyringStatus::WriteUncertain)));
        let delivered = result_tx.send(result).is_ok() && accepted_rx.await.is_ok();
        if matches!(*pending, Some(Mutation::Stage)) && (unknown || (saved && !delivered)) {
            // La referencia nunca se publicó y el siguiente intento usa otra.
            // Busca y retira una escritura tardía sin bloquear otras claves.
            for attempt in 0..3 {
                if attempt > 0 {
                    tokio::time::sleep(deadline).await;
                }
                if matches!(
                    bounded(deadline, reconcile(Mutation::Stage)).await,
                    Ok(true)
                ) {
                    break;
                }
            }
            *pending = None;
        } else if !unknown {
            *pending = None;
        }
        drop(pending);
        let _ = released_tx.send(());
    });
    let result = tokio::time::timeout(deadline, result_rx)
        .await
        .map_err(|_| uncertain())?
        .map_err(|_| uncertain())?;
    let _ = accepted_tx.send(());
    if !matches!(result, Err(SecretError(KeyringStatus::WriteUncertain))) {
        let _ = released_rx.await;
    }
    result
}

impl KeyringStore {
    fn run<T>(operation: impl Future<Output = Result<T>>) -> Result<T> {
        tokio::runtime::Handle::current().block_on(bounded(OPERATION_DEADLINE, operation))
    }

    async fn connect() -> Result<SecretService<'static>> {
        SecretService::connect(EncryptionType::Dh)
            .await
            .map_err(service_error)
    }

    async fn collection<'a>(service: &'a SecretService<'_>) -> Result<Collection<'a>> {
        service
            .get_default_collection()
            .await
            .map_err(|err| match err {
                Error::NoResult => SecretError(KeyringStatus::NoCollection),
                err => service_error(err),
            })
    }

    async fn default_for_search<'a>(
        service: &'a SecretService<'_>,
    ) -> Result<Option<Collection<'a>>> {
        match Self::collection(service).await {
            Ok(collection) => Ok(Some(collection)),
            Err(SecretError(KeyringStatus::NoCollection)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find<'a>(
        service: &'a SecretService<'_>,
        collection: Option<&'a Collection<'_>>,
        reference: &str,
    ) -> Result<Option<secret_service::Item<'a>>> {
        let attrs = HashMap::from([("service", KEYRING_SERVICE), ("username", reference)]);
        let mut query = attrs.clone();
        query.insert("target", "default");
        let matches = service.search_items(query).await.map_err(service_error)?;
        let mut items = matches.unlocked;
        items.extend(matches.locked);
        if items.is_empty()
            && let Some(collection) = collection
        {
            items = collection
                .search_items(attrs)
                .await
                .map_err(service_error)?;
        }
        Self::unique(items)
    }

    fn unique<T>(mut items: Vec<T>) -> Result<Option<T>> {
        if items.len() > 1 {
            return Err(SecretError(KeyringStatus::Other));
        }
        Ok(items.pop())
    }

    fn mutate(
        &self,
        reference: &str,
        mutation: Mutation,
        operation: impl Future<Output = Result<()>> + Send + 'static,
    ) -> Result<()> {
        let slot = self.mutation_slot(reference);
        let reference = reference.to_owned();
        tokio::runtime::Handle::current().block_on(wait_mutation(
            OPERATION_DEADLINE,
            slot,
            mutation,
            operation,
            move |previous| {
                let reference = reference.clone();
                async move {
                    let service = Self::connect().await?;
                    match previous {
                        Mutation::Stage => Self::remove_from(&service, &reference).await,
                        Mutation::Delete => {
                            let collection = Self::default_for_search(&service).await?;
                            Ok(Self::find(&service, collection.as_ref(), &reference)
                                .await?
                                .is_none())
                        }
                        Mutation::Set(proof) => {
                            match Self::read_from(&service, &reference).await? {
                                Some(value) => proof.matches(&value),
                                None => Ok(false),
                            }
                        }
                    }
                }
            },
        ))
    }

    fn mutation_slot(&self, reference: &str) -> MutationSlot {
        let mut slots = self.mutations.lock().unwrap_or_else(|p| p.into_inner());
        slots.retain(|_, slot| {
            Arc::strong_count(slot) > 1 || slot.try_lock().map_or(true, |v| v.is_some())
        });
        slots.entry(reference.to_owned()).or_default().clone()
    }

    fn write(&self, reference: &str, value: &str, staged: bool) -> Result<()> {
        let reference = reference.to_owned();
        let value = omabot_proto::SecretString::new(value.to_owned());
        let target = reference.clone();
        let mutation = if staged {
            Mutation::Stage
        } else {
            Mutation::Set(WriteProof::new(value.expose())?)
        };
        self.mutate(&target, mutation, async move {
            let service = Self::connect().await?;
            Self::write_to(&service, &reference, value.expose()).await
        })
    }

    async fn write_to(service: &SecretService<'_>, reference: &str, value: &str) -> Result<()> {
        let collection = Self::default_for_search(service).await?;
        if let Some(item) = Self::find(service, collection.as_ref(), reference).await? {
            item.ensure_unlocked().await.map_err(service_error)?;
            // Una escritura sin cambios no sería distinguible de una aún en vuelo.
            if item.get_secret().await.map_err(service_error)? == value.as_bytes() {
                return Ok(());
            }
            return item
                .set_secret(value.as_bytes(), "text/plain")
                .await
                .map_err(write_error);
        }
        let collection = collection.ok_or(SecretError(KeyringStatus::NoCollection))?;
        collection.ensure_unlocked().await.map_err(service_error)?;
        collection
            .create_item(
                &format!("omaBOT · {reference}"),
                HashMap::from([
                    ("service", KEYRING_SERVICE),
                    ("username", reference),
                    ("target", "default"),
                    ("application", "rust-keyring"),
                ]),
                value.as_bytes(),
                true,
                "text/plain",
            )
            .await
            .map_err(write_error)?;
        Ok(())
    }

    async fn remove_from(service: &SecretService<'_>, reference: &str) -> Result<bool> {
        let collection = Self::default_for_search(service).await?;
        if let Some(item) = Self::find(service, collection.as_ref(), reference).await? {
            item.ensure_unlocked().await.map_err(service_error)?;
            item.delete().await.map_err(write_error)?;
            return Ok(true);
        }
        Ok(false)
    }

    async fn remove(reference: &str) -> Result<bool> {
        Self::remove_from(&Self::connect().await?, reference).await
    }

    async fn read_from(service: &SecretService<'_>, reference: &str) -> Result<Option<String>> {
        let collection = Self::default_for_search(service).await?;
        let Some(item) = Self::find(service, collection.as_ref(), reference).await? else {
            return Ok(None);
        };
        // Una lectura en segundo plano (doctor, turnos, forjas) no abre diálogos.
        item.ensure_unlocked().await.map_err(service_error)?;
        let bytes = item.get_secret().await.map_err(service_error)?;
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| SecretError(KeyringStatus::Other))
    }
}

fn write_error(error: Error) -> SecretError {
    match service_error(error) {
        SecretError(KeyringStatus::NoDbus | KeyringStatus::Timeout) => {
            SecretError(KeyringStatus::WriteUncertain)
        }
        error => error,
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, reference: &str) -> Result<Option<String>> {
        Self::run(async { Self::read_from(&Self::connect().await?, reference).await })
    }

    fn check_access(&self, reference: &str) -> Result<()> {
        Self::run(async {
            let service = Self::connect().await?;
            let collection = Self::default_for_search(&service).await?;
            if let Some(item) = Self::find(&service, collection.as_ref(), reference).await? {
                item.ensure_unlocked().await.map_err(service_error)?;
            }
            Ok(())
        })
    }

    fn unlock(&self) -> Result<()> {
        tokio::runtime::Handle::current().block_on(bounded(UNLOCK_DEADLINE, async {
            let service = Self::connect().await?;
            let collection = Self::collection(&service).await?;
            if collection.is_locked().await.map_err(service_error)? {
                collection.unlock().await.map_err(service_error)?;
            }
            Ok(())
        }))
    }

    fn set(&self, reference: &str, _label: &str, value: &str) -> Result<()> {
        self.write(reference, value, false)
    }

    fn stage(&self, reference: &str, _label: &str, value: &str) -> Result<()> {
        self.write(reference, value, true)
    }

    fn delete(&self, reference: &str) -> Result<()> {
        let reference = reference.to_owned();
        let target = reference.clone();
        self.mutate(&target, Mutation::Delete, async move {
            Self::remove(&reference).await.map(|_| ())
        })
    }
}

/// Secretos en memoria: para tests (`OMABOT_SECRETS=memory`). Se pierden al parar.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl MemoryStore {
    /// Siembra un secreto ficticio para una prueba de integración.
    pub fn with_entry(reference: &str, value: &str) -> Self {
        Self(Mutex::new(HashMap::from([(
            reference.into(),
            value.into(),
        )])))
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, reference: &str) -> Result<Option<String>> {
        Ok(self.map().get(reference).cloned())
    }

    fn set(&self, reference: &str, _label: &str, value: &str) -> Result<()> {
        self.map().insert(reference.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, reference: &str) -> Result<()> {
        self.map().remove(reference);
        Ok(())
    }
}

#[cfg(test)]
#[path = "secrets_legacy_tests.rs"]
mod legacy_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_probe_retries_without_unlocking_or_opening_a_session() {
        assert_eq!(
            probe_connection(async { Err(zbus::Error::Address("prueba".into())) }).await,
            KeyringStatus::NoDbus
        );
        let absent = collection_status(
            async { Err(fdo_error(zbus::fdo::Error::ServiceUnknown("prueba".into()))) },
            |_| async { panic!("no hay proveedor al que consultar") },
        )
        .await
        .unwrap_err();
        assert_eq!(absent.0, KeyringStatus::NoProvider);
        let help = absent.to_string();
        assert!(help.contains("Omarchy (Arch) → sudo pacman -S gnome-keyring"));
        assert!(help.contains("Fedora con DNF → sudo dnf install gnome-keyring"));
        assert!(help.contains("Silverblue, consulta la guía de tu edición"));
        assert!(help.contains("Ubuntu → sudo apt install gnome-keyring"));
        assert!(help.contains("consulta la guía de tu sistema"));

        for status in [KeyringStatus::Locked, KeyringStatus::Timeout] {
            let message = SecretError(status).to_string();
            assert!(message.contains("gestor del llavero"));
            assert!(!message.contains("sudo"));
            assert_eq!(failure_status(ErrorCode::Internal, &message), Some(status));
        }

        let missing = collection_status(
            async { Ok(OwnedObjectPath::try_from("/").unwrap()) },
            |_| async { panic!("no hay colección a la que consultar") },
        )
        .await
        .unwrap();
        assert_eq!(missing, KeyringStatus::NoCollection);

        for (locked, expected) in [(true, KeyringStatus::Locked), (false, KeyringStatus::Ready)] {
            let result = collection_status(
                async {
                    Ok(
                        OwnedObjectPath::try_from("/org/freedesktop/secrets/collection/test")
                            .unwrap(),
                    )
                },
                |_| async { Ok(locked) },
            )
            .await
            .unwrap();
            assert_eq!(result, expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_stage_and_stalled_cleanup_release_the_slot() {
        let deadline = Duration::from_secs(10);
        let store = KeyringStore::default();
        let slot = store.mutation_slot("primera");
        let err = wait_mutation(
            deadline,
            slot.clone(),
            Mutation::Stage,
            std::future::pending(),
            |_| std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, KeyringStatus::WriteUncertain);
        assert!(slot.try_lock().is_err());

        // Mientras tanto, otra referencia puede guardar su clave.
        wait_mutation(
            deadline,
            store.mutation_slot("segunda"),
            Mutation::Stage,
            async { Ok(()) },
            |_| async { unreachable!() },
        )
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(deadline * 8, slot.lock())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn lost_stage_without_write_leaves_no_permanent_pending_cleanup() {
        let slot = MutationSlot::default();
        let deadline = Duration::from_secs(10);
        let err = wait_mutation(
            deadline,
            slot.clone(),
            Mutation::Stage,
            async { Err(SecretError(KeyringStatus::WriteUncertain)) },
            |_| async { Ok(false) },
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, KeyringStatus::WriteUncertain);
        assert!(
            tokio::time::timeout(deadline * 4, slot.lock())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn late_stage_is_removed_when_the_client_has_already_timed_out() {
        let slot = MutationSlot::default();
        let deadline = Duration::from_secs(10);
        let exists = Arc::new(std::sync::atomic::AtomicBool::new(false));
        use std::sync::atomic::Ordering::SeqCst;
        let written = exists.clone();
        let clean = exists.clone();
        let err = wait_mutation(
            deadline,
            slot.clone(),
            Mutation::Stage,
            async move {
                tokio::time::sleep(deadline + Duration::from_secs(1)).await;
                written.store(true, SeqCst);
                Ok(())
            },
            move |_| {
                let clean = clean.clone();
                async move { Ok(clean.swap(false, SeqCst)) }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, KeyringStatus::WriteUncertain);
        assert!(slot.lock().await.is_none());
        assert!(!exists.load(SeqCst));
    }

    #[tokio::test]
    async fn uncertain_overwrite_and_delete_are_reconciled_before_the_next_mutation() {
        for mutation in [
            Mutation::Set(WriteProof::new("ficticia").unwrap()),
            Mutation::Delete,
        ] {
            let slot = MutationSlot::default();
            let deadline = Duration::from_secs(1);
            let error = wait_mutation(
                deadline,
                slot.clone(),
                mutation.clone(),
                async { Err(SecretError(KeyringStatus::WriteUncertain)) },
                |_| async { unreachable!() },
            )
            .await
            .unwrap_err();
            assert_eq!(error.0, KeyringStatus::WriteUncertain);
            assert!(slot.lock().await.is_some());
            let error = wait_mutation(
                deadline,
                slot.clone(),
                Mutation::Delete,
                async { panic!("no debe adelantarse a la mutación anterior") },
                |_| async { Ok(false) },
            )
            .await
            .unwrap_err();
            assert_eq!(error.0, KeyringStatus::WriteUncertain);
            assert!(slot.lock().await.is_some());
            wait_mutation(
                deadline,
                slot,
                Mutation::Delete,
                async { Ok(()) },
                move |previous| {
                    assert_eq!(
                        std::mem::discriminant(&previous),
                        std::mem::discriminant(&mutation)
                    );
                    if let Mutation::Set(proof) = previous {
                        assert!(proof.matches("ficticia").unwrap());
                        assert!(!proof.matches("anterior").unwrap());
                    }
                    async { Ok(true) }
                },
            )
            .await
            .unwrap();
        }
    }

    #[test]
    fn save_errors_have_stable_codes_and_no_provider_payload() {
        for (provider, expected) in [
            (Error::Prompt, "cancelled"),
            (Error::Locked, "locked"),
            (Error::Unavailable, "no_dbus"),
            (Error::Crypto("payload ficticio"), "other"),
        ] {
            let error = service_error(provider).to_string();
            assert!(
                error.starts_with(&format!("keyring.{expected}: ")),
                "{error}"
            );
            assert!(!error.contains("payload ficticio"));
        }
    }
}
