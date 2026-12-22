//! Contrato local preparatorio para seleccionar y leer archivos de Dropbox.
//!
//! El doble no se conecta a Dropbox, no usa red ni credenciales y no valida su API real,
//! OAuth, permisos del proveedor ni una integración. Sus cuentas, referencias y contenidos
//! son sintéticos; una futura integración debe validar esas propiedades por separado.
//!
//! # Fronteras
//!
//! - [`DropboxAuthorizer`] es lo único que emite concesiones ([`DropboxGrant`]) y **no forma
//!   parte de la API pública**: es interno del crate, que es el lado de confianza. Fuera del
//!   crate no se puede nombrar, crear ni pedirle concesiones, así que su política no la puede
//!   fijar el mismo consumidor al que limita. Cada concesión es opaca, queda registrada en
//!   su instancia y va ligada a una cuenta, un conjunto de referencias y un permiso. La
//!   política, fijada al crearlo, concede permisos por cuenta **y referencia**: no emite
//!   concesiones para referencias fuera de ella, aunque quien pide fabrique una referencia
//!   que existe en el doble.
//! - [`DropboxClient`] y las [`DropboxGrant`] ya emitidas son lo único que recibe el
//!   consumidor. El cliente solo lo crea el autorizador, no puede emitir concesiones y exige
//!   y revalida una concesión registrada en **cada** operación, antes de tocar el origen de
//!   datos.
//! - [`InMemoryDropbox`] es el doble. Solo se puede sembrar; no expone ninguna lectura ni
//!   escritura pública ni se puede convertir en cliente desde fuera del crate: se usa
//!   únicamente a través de un [`DropboxClient`] que entrega el lado de confianza.
//! - Las referencias son opacas para el consumidor y los nombres de cuenta no se listan
//!   fuera de la selección.
//!
//! Uso desde el consumidor, que recibe del lado de confianza el cliente y una concesión ya
//! emitida:
//!
//! ```
//! use omabotd::dropbox::{AccessError, AccountId, DropboxClient, DropboxGrant, Metadata};
//! fn read_selected(
//!     client: &DropboxClient,
//!     grant: &DropboxGrant,
//!     account: &AccountId,
//!     reference: &str,
//! ) -> Result<String, AccessError> {
//!     client.read(grant, account, reference)
//! }
//! fn list_selected(
//!     client: &DropboxClient,
//!     grant: &DropboxGrant,
//!     account: &AccountId,
//! ) -> Result<Vec<Metadata>, AccessError> {
//!     client.list(grant, account)
//! }
//! ```
//!
//! El consumidor no puede crear ni configurar el autorizador:
//!
//! ```compile_fail
//! use omabotd::dropbox::{DropboxAuthorizer, Permission};
//! let _ = DropboxAuthorizer::new([(
//!     "cuenta-a".to_string(),
//!     "ref-opaca-a".to_string(),
//!     vec![Permission::Read],
//! )]);
//! ```
//!
//! Ni autoautorizarse una referencia fabricada que existe en el doble:
//!
//! ```compile_fail
//! use omabotd::dropbox::{DropboxAuthorizer, Permission};
//! let auth = DropboxAuthorizer::new(Vec::new());
//! let _ = auth.authorize(&"cuenta-a".to_string(), ["ref-secreta-a".to_string()], Permission::Read);
//! ```
//!
//! Ni convertir un doble que siembra él mismo en un cliente:
//!
//! ```compile_fail
//! use omabotd::dropbox::{DropboxClient, InMemoryDropbox};
//! let _: DropboxClient = InMemoryDropbox::new().into();
//! ```
//!
//! El doble no tiene ruta de lectura directa:
//!
//! ```compile_fail
//! use omabotd::dropbox::InMemoryDropbox;
//! let db = InMemoryDropbox::new();
//! let _ = db.read("cuenta-a", "ref-opaca-a");
//! ```
//!
//! El doble tampoco lista sin concesión:
//!
//! ```compile_fail
//! use omabotd::dropbox::InMemoryDropbox;
//! let db = InMemoryDropbox::new();
//! let _ = db.list("cuenta-a");
//! ```
//!
//! El consumidor no puede fabricar una concesión:
//!
//! ```compile_fail
//! use omabotd::dropbox::DropboxGrant;
//! let _ = DropboxGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni montar un cliente sin pasar por el autorizador:
//!
//! ```compile_fail
//! use omabotd::dropbox::{DropboxClient, InMemoryDropbox};
//! let _ = DropboxClient { source: std::sync::Mutex::new(Box::new(InMemoryDropbox::new())) };
//! ```
//!
//! Ni emitir concesiones desde el cliente:
//!
//! ```compile_fail
//! use omabotd::dropbox::{DropboxClient, Permission};
//! fn escalate(client: &DropboxClient) {
//!     let _ = client.authorize(&"cuenta-a".to_string(), ["ref-opaca-a".to_string()], Permission::Read);
//! }
//! ```
//!
//! Ni leer sin pasar la concesión y la referencia:
//!
//! ```compile_fail
//! use omabotd::dropbox::DropboxClient;
//! fn read_without_grant(client: &DropboxClient) {
//!     let _ = client.read(&"cuenta-a".to_string(), "ref-opaca-a");
//! }
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

pub type AccountId = String;
pub type FileRef = String;

/// Permiso concedido sobre un conjunto de referencias de una cuenta.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Permission {
    List,
    Read,
}

#[derive(Clone, Eq, PartialEq)]
pub struct Metadata {
    pub reference: FileRef,
    pub name: String,
    pub is_folder: bool,
}

impl fmt::Debug for Metadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Metadata")
            .field("reference", &"[oculto]")
            .field("name", &"[oculto]")
            .field("is_folder", &self.is_folder)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccessError {
    UnknownAccount,
    PermissionDenied,
    OutsideSelection,
    UnknownReference,
    InvalidGrant,
}

/// Prueba opaca de autorización. Solo la emite el autorizador interno del crate; el
/// consumidor no puede construirla, clonarla, alterarla ni serializarla. Lo que autoriza
/// (cuenta, referencias y permiso) vive en el registro de la instancia que la emitió.
pub struct DropboxGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for DropboxGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DropboxGrant([oculto])")
    }
}

/// Lo que autoriza una concesión emitida.
struct GrantScope {
    account: AccountId,
    references: BTreeSet<FileRef>,
    permission: Permission,
}

/// Registro de concesiones de una instancia. Lo comparten el autorizador (que escribe) y sus
/// clientes (que solo validan).
struct Registry {
    instance: u64,
    next_nonce: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantScope>>,
}

impl Registry {
    /// Valida que la concesión sea de esta instancia, de esta cuenta y de este permiso, y
    /// devuelve las referencias autorizadas.
    fn validate(
        &self,
        grant: &DropboxGrant,
        account: &AccountId,
        permission: Permission,
    ) -> Result<BTreeSet<FileRef>, AccessError> {
        if grant.instance != self.instance {
            return Err(AccessError::InvalidGrant);
        }
        let grants = self.grants.lock().unwrap_or_else(|p| p.into_inner());
        let scope = grants.get(&grant.nonce).ok_or(AccessError::InvalidGrant)?;
        if scope.account != *account || scope.permission != permission {
            return Err(AccessError::InvalidGrant);
        }
        Ok(scope.references.clone())
    }
}

/// Origen de datos interno del cliente. Es privado del módulo: nadie de fuera puede
/// implementarlo ni llamarlo, así que no hay operación sin concesión.
trait Source: Send {
    fn list(
        &mut self,
        account: &AccountId,
        references: &BTreeSet<FileRef>,
    ) -> Result<Vec<Metadata>, AccessError>;
    fn read(&mut self, account: &AccountId, reference: &str) -> Result<String, AccessError>;
}

/// Autoriza operaciones con selección explícita de referencias y emite concesiones
/// registradas.
///
/// Es el lado de confianza y por eso es interno del crate: su política (qué permisos tiene
/// cada referencia de cada cuenta) se fija al crearlo y no cambia. Al consumidor solo se le
/// entrega el [`DropboxClient`] y las concesiones ya emitidas, nunca el autorizador. En este
/// corte aún no hay cableado del daemon que lo use; de momento solo lo usan las pruebas.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct DropboxAuthorizer {
    policy: BTreeMap<(AccountId, FileRef), BTreeSet<Permission>>,
    registry: Arc<Registry>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl DropboxAuthorizer {
    /// Crea el autorizador con su política: cada entrada concede permisos sobre una
    /// referencia concreta de una cuenta. Una referencia que no aparece aquí no se puede
    /// autorizar, aunque la cuenta tenga ese permiso en otras referencias.
    pub(crate) fn new(
        policy: impl IntoIterator<Item = (AccountId, FileRef, Vec<Permission>)>,
    ) -> Self {
        let mut allowed: BTreeMap<(AccountId, FileRef), BTreeSet<Permission>> = BTreeMap::new();
        for (account, reference, permissions) in policy {
            allowed
                .entry((account, reference))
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

    /// Emite una concesión si **todas** las referencias de la selección tienen el permiso en
    /// la política de esta cuenta. Una selección vacía, o con una sola referencia no
    /// concedida, se rechaza con el mismo error y sin registrar nada.
    pub(crate) fn authorize(
        &self,
        account: &AccountId,
        references: impl IntoIterator<Item = FileRef>,
        permission: Permission,
    ) -> Result<DropboxGrant, AccessError> {
        let references: BTreeSet<FileRef> = references.into_iter().collect();
        let allowed = |reference: &FileRef| {
            self.policy
                .get(&(account.clone(), reference.clone()))
                .is_some_and(|p| p.contains(&permission))
        };
        if references.is_empty() || !references.iter().all(allowed) {
            return Err(AccessError::PermissionDenied);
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
                    references,
                    permission,
                },
            );
        Ok(DropboxGrant {
            instance: self.registry.instance,
            nonce,
        })
    }

    /// Cliente para el consumidor sobre el doble en memoria. Valida contra el registro de
    /// esta instancia; no puede emitir concesiones.
    pub(crate) fn client(&self, memory: InMemoryDropbox) -> DropboxClient {
        DropboxClient {
            registry: Arc::clone(&self.registry),
            source: Mutex::new(Box::new(memory)),
        }
    }
}

/// Cliente que recibe el consumidor: exige y valida la concesión en cada operación antes de
/// tocar el origen de datos.
pub struct DropboxClient {
    registry: Arc<Registry>,
    source: Mutex<Box<dyn Source>>,
}

impl fmt::Debug for DropboxClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DropboxClient([oculto])")
    }
}

impl DropboxClient {
    fn source(&self) -> std::sync::MutexGuard<'_, Box<dyn Source>> {
        self.source.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Metadatos de las referencias seleccionadas por la concesión, nada más.
    pub fn list(
        &self,
        grant: &DropboxGrant,
        account: &AccountId,
    ) -> Result<Vec<Metadata>, AccessError> {
        let references = self.registry.validate(grant, account, Permission::List)?;
        self.source().list(account, &references)
    }

    /// Contenido de una referencia, solo si está en la selección de la concesión.
    pub fn read(
        &self,
        grant: &DropboxGrant,
        account: &AccountId,
        reference: &str,
    ) -> Result<String, AccessError> {
        let references = self.registry.validate(grant, account, Permission::Read)?;
        if !references.contains(reference) {
            return Err(AccessError::OutsideSelection);
        }
        self.source().read(account, reference)
    }
}

/// Contador de consultas que llegan al doble, para comprobar en pruebas que un rechazo no
/// tiene efectos. Solo cuenta; no da acceso a los datos.
#[derive(Clone, Debug, Default)]
pub struct EffectCounter(Arc<AtomicUsize>);

impl EffectCounter {
    /// Consultas que han llegado al doble.
    pub fn lookups(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Debug, Default)]
struct Account {
    files: BTreeMap<FileRef, File>,
}

#[derive(Clone, Debug)]
struct File {
    metadata: Metadata,
    content: Option<String>,
}

/// Doble determinista por cuenta, completamente en memoria. Solo se siembra; se usa
/// únicamente a través de [`DropboxClient`].
#[derive(Default)]
pub struct InMemoryDropbox {
    accounts: BTreeMap<AccountId, Account>,
    lookups: Arc<AtomicUsize>,
}

/// No vuelca cuentas, referencias ni contenidos: un log futuro no debe imprimir fixtures.
impl fmt::Debug for InMemoryDropbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InMemoryDropbox([oculto])")
    }
}

impl InMemoryDropbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserta un fixture sintético. Las referencias son opacas al consumidor del contrato.
    pub fn insert_account(&mut self, account_id: impl Into<AccountId>) {
        self.accounts.entry(account_id.into()).or_default();
    }

    pub fn insert_file(
        &mut self,
        account_id: &str,
        reference: impl Into<FileRef>,
        name: impl Into<String>,
        content: Option<String>,
    ) -> Result<(), AccessError> {
        let account = self
            .accounts
            .get_mut(account_id)
            .ok_or(AccessError::UnknownAccount)?;
        let reference = reference.into();
        account.files.insert(
            reference.clone(),
            File {
                metadata: Metadata {
                    reference,
                    name: name.into(),
                    is_folder: content.is_none(),
                },
                content,
            },
        );
        Ok(())
    }

    pub fn effect_counter(&self) -> EffectCounter {
        EffectCounter(Arc::clone(&self.lookups))
    }
}

impl Source for InMemoryDropbox {
    fn list(
        &mut self,
        account: &AccountId,
        references: &BTreeSet<FileRef>,
    ) -> Result<Vec<Metadata>, AccessError> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let account = self
            .accounts
            .get(account)
            .ok_or(AccessError::UnknownAccount)?;
        Ok(account
            .files
            .iter()
            .filter(|(reference, _)| references.contains(*reference))
            .map(|(_, file)| file.metadata.clone())
            .collect())
    }

    fn read(&mut self, account: &AccountId, reference: &str) -> Result<String, AccessError> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let account = self
            .accounts
            .get(account)
            .ok_or(AccessError::UnknownAccount)?;
        match account.files.get(reference) {
            Some(File {
                content: Some(content),
                ..
            }) => Ok(content.clone()),
            Some(_) => Err(AccessError::PermissionDenied),
            None => Err(AccessError::UnknownReference),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str) -> AccountId {
        id.to_string()
    }

    fn double() -> InMemoryDropbox {
        let mut db = InMemoryDropbox::new();
        db.insert_account("cuenta-a");
        db.insert_account("cuenta-b");
        db.insert_file(
            "cuenta-a",
            "ref-opaca-a",
            "informe.txt",
            Some("contenido ficticio".into()),
        )
        .unwrap();
        db.insert_file(
            "cuenta-a",
            "ref-secreta-a",
            "privado.txt",
            Some("no seleccionado".into()),
        )
        .unwrap();
        db.insert_file("cuenta-a", "ref-solo-lista", "carpeta-ficticia", None)
            .unwrap();
        db.insert_file(
            "cuenta-b",
            "ref-opaca-a",
            "otro.txt",
            Some("otra cuenta".into()),
        )
        .unwrap();
        db
    }

    /// Política sintética: cuenta-a lista y lee `ref-opaca-a`, solo lista `ref-solo-lista`;
    /// cuenta-b lee `ref-opaca-a`. `ref-secreta-a` no está concedida a nadie.
    fn authorizer() -> DropboxAuthorizer {
        DropboxAuthorizer::new([
            (
                account("cuenta-a"),
                "ref-opaca-a".to_string(),
                vec![Permission::List, Permission::Read],
            ),
            (
                account("cuenta-a"),
                "ref-solo-lista".to_string(),
                vec![Permission::List],
            ),
            (
                account("cuenta-b"),
                "ref-opaca-a".to_string(),
                vec![Permission::List, Permission::Read],
            ),
        ])
    }

    #[test]
    fn lista_y_lee_solo_la_seleccion_de_la_cuenta_indicada() {
        let auth = authorizer();
        let list = auth
            .authorize(
                &account("cuenta-a"),
                ["ref-opaca-a".to_string()],
                Permission::List,
            )
            .unwrap();
        let read = auth
            .authorize(
                &account("cuenta-a"),
                ["ref-opaca-a".to_string()],
                Permission::Read,
            )
            .unwrap();
        let client = auth.client(double());
        assert_eq!(
            client.list(&list, &account("cuenta-a")).unwrap(),
            vec![Metadata {
                reference: "ref-opaca-a".into(),
                name: "informe.txt".into(),
                is_folder: false,
            }]
        );
        assert_eq!(
            client
                .read(&read, &account("cuenta-a"), "ref-opaca-a")
                .unwrap(),
            "contenido ficticio"
        );
    }

    #[test]
    fn aislamiento_por_cuenta_con_la_misma_referencia() {
        let auth = authorizer();
        let grant_b = auth
            .authorize(
                &account("cuenta-b"),
                ["ref-opaca-a".to_string()],
                Permission::Read,
            )
            .unwrap();
        let client = auth.client(double());
        // La misma referencia textual existe en ambas cuentas: la concesión de cuenta-b solo
        // sirve para cuenta-b.
        assert_eq!(
            client
                .read(&grant_b, &account("cuenta-b"), "ref-opaca-a")
                .unwrap(),
            "otra cuenta"
        );
        assert_eq!(
            client.read(&grant_b, &account("cuenta-a"), "ref-opaca-a"),
            Err(AccessError::InvalidGrant)
        );
    }

    #[test]
    fn rechaza_sin_efectos_referencias_permisos_y_concesiones_ajenas() {
        let auth = authorizer();
        let read_a = auth
            .authorize(
                &account("cuenta-a"),
                ["ref-opaca-a".to_string()],
                Permission::Read,
            )
            .unwrap();
        let list_solo = auth
            .authorize(
                &account("cuenta-a"),
                ["ref-solo-lista".to_string()],
                Permission::List,
            )
            .unwrap();
        let db = double();
        let counter = db.effect_counter();
        let client = auth.client(db);

        // Referencia existente en el doble pero fuera de la selección.
        assert_eq!(
            client.read(&read_a, &account("cuenta-a"), "ref-secreta-a"),
            Err(AccessError::OutsideSelection)
        );
        // Concesión de listado usada para leer.
        assert_eq!(
            client.read(&list_solo, &account("cuenta-a"), "ref-solo-lista"),
            Err(AccessError::InvalidGrant)
        );
        // Concesión de otra instancia del autorizador.
        let other = authorizer();
        let foreign = other
            .authorize(
                &account("cuenta-a"),
                ["ref-opaca-a".to_string()],
                Permission::Read,
            )
            .unwrap();
        assert_eq!(
            client.read(&foreign, &account("cuenta-a"), "ref-opaca-a"),
            Err(AccessError::InvalidGrant)
        );
        // Permiso insuficiente: ni se emite la concesión ni llega nada al doble.
        assert_eq!(
            auth.authorize(
                &account("cuenta-a"),
                ["ref-solo-lista".to_string()],
                Permission::Read
            )
            .map(|_| ()),
            Err(AccessError::PermissionDenied)
        );
        // Referencia que no está en la política: tampoco se emite.
        assert_eq!(
            auth.authorize(
                &account("cuenta-a"),
                ["ref-secreta-a".to_string()],
                Permission::Read
            )
            .map(|_| ()),
            Err(AccessError::PermissionDenied)
        );
        // Ninguna de las operaciones rechazadas llegó al doble.
        assert_eq!(counter.lookups(), 0);

        // El estado sigue intacto: la operación autorizada sí llega al doble.
        assert_eq!(
            client
                .read(&read_a, &account("cuenta-a"), "ref-opaca-a")
                .unwrap(),
            "contenido ficticio"
        );
        assert_eq!(counter.lookups(), 1);
    }

    /// Simulación local de `List` sin concesión: rechaza antes de consultar el doble y
    /// sus representaciones `Debug` no revelan cuenta, referencia, nombre ni contenido.
    /// No prueba Dropbox real, OAuth ni permisos de la API del proveedor.
    #[test]
    fn listing_without_permission_is_rejected_without_effects_or_debug_leaks() {
        let account_id = account("cuenta-centinela");
        let file_ref = "referencia-centinela";
        let mut db = InMemoryDropbox::new();
        db.insert_account(&account_id);
        db.insert_file(
            &account_id,
            file_ref,
            "nombre-centinela.txt",
            Some("contenido-centinela".into()),
        )
        .unwrap();
        let effects = db.effect_counter();
        let db_debug = format!("{db:?}");
        let auth = DropboxAuthorizer::new([(
            account_id.clone(),
            file_ref.to_string(),
            vec![Permission::Read],
        )]);
        let client = auth.client(db);

        let denied = auth
            .authorize(&account_id, [file_ref.to_string()], Permission::List)
            .unwrap_err();
        assert_eq!(denied, AccessError::PermissionDenied);
        assert_eq!(auth.registry.grants.lock().unwrap().len(), 0);
        assert_eq!(effects.lookups(), 0, "la denegación no llega al doble");

        let debug = format!("{db_debug} {client:?} {denied:?}");
        for sentinel in [
            "cuenta-centinela",
            "referencia-centinela",
            "nombre-centinela.txt",
            "contenido-centinela",
        ] {
            assert!(!debug.contains(sentinel), "Debug filtró {sentinel}");
        }

        let list_auth = DropboxAuthorizer::new([(
            account_id.clone(),
            file_ref.to_string(),
            vec![Permission::List],
        )]);
        let mut listed_db = InMemoryDropbox::new();
        listed_db.insert_account(&account_id);
        listed_db
            .insert_file(
                &account_id,
                file_ref,
                "nombre-centinela.txt",
                Some("contenido-centinela".into()),
            )
            .unwrap();
        let listed_client = list_auth.client(listed_db);
        let list_grant = list_auth
            .authorize(&account_id, [file_ref.to_string()], Permission::List)
            .unwrap();
        let metadata = listed_client.list(&list_grant, &account_id).unwrap();
        let listed_debug = format!("{metadata:?}");
        for sentinel in ["referencia-centinela", "nombre-centinela.txt"] {
            assert!(
                !listed_debug.contains(sentinel),
                "Debug de Metadata filtró {sentinel}"
            );
        }
    }

    #[test]
    fn un_archivo_local_no_acredita_lectura_sin_concesion_registrada() {
        let auth = authorizer();
        let file_ref = "ref-opaca-a";
        let db = double();
        assert!(db.accounts["cuenta-a"].files.contains_key(file_ref));
        let counter = db.effect_counter();
        let client = auth.client(db);

        // El archivo existe en el doble; una prueba local de existencia no emite una
        // concesión registrada por el autorizador.
        let unregistered = DropboxGrant {
            instance: auth.registry.instance,
            nonce: 0,
        };
        assert_eq!(
            client.read(&unregistered, &account("cuenta-a"), file_ref),
            Err(AccessError::InvalidGrant)
        );
        assert_eq!(
            counter.lookups(),
            0,
            "el rechazo ocurre antes de leer el doble"
        );

        let debug = format!("{client:?} {unregistered:?}");
        for sensitive in [
            "cuenta-a",
            "ref-opaca-a",
            "contenido ficticio",
            "informe.txt",
            "persona@example.invalid",
        ] {
            assert!(!debug.contains(sensitive), "Debug filtró {sensitive}");
        }
    }

    #[test]
    fn debug_del_doble_no_vuelca_fixtures() {
        let db = double();
        let shown = format!("{db:?}");
        assert_eq!(shown, "InMemoryDropbox([oculto])");
        for fixture in [
            "cuenta-a",
            "ref-opaca-a",
            "contenido ficticio",
            "informe.txt",
        ] {
            assert!(!shown.contains(fixture), "el Debug muestra {fixture}");
        }
    }

    #[test]
    fn cuenta_autorizada_pero_ausente_en_el_doble_falla_sin_datos() {
        let auth = authorizer();
        let mut db = InMemoryDropbox::new();
        db.insert_account("cuenta-b");
        let list_a = auth
            .authorize(
                &account("cuenta-a"),
                ["ref-opaca-a".to_string()],
                Permission::List,
            )
            .unwrap();
        let client = auth.client(db);
        assert_eq!(
            client.list(&list_a, &account("cuenta-a")),
            Err(AccessError::UnknownAccount)
        );
    }
}
