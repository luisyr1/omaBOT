//! Contrato local preparatorio para leer archivos y carpetas seleccionados de OneDrive.
//!
//! Este módulo solo define el contrato y un doble determinista en memoria para pruebas.
//! No hace llamadas de red, no usa Microsoft Graph, OAuth ni credenciales, no escribe
//! nada y no concede permisos reales: cuentas, selecciones y permisos son datos locales.
//!
//! # Concesiones
//!
//! El consumidor no usa el doble directamente: recibe del lado de confianza un
//! [`OneDriveClient`] y concesiones opacas ([`OneDriveGrant`]). Solo el autorizador
//! (`OneDriveAuthorizer`, interno del crate) las emite, y cada una queda registrada en su
//! instancia, ligada a un ámbito (cuenta y selección) y a una operación (`List` o `Read`),
//! con caducidad y revocación. El cliente revalida en **cada** lectura, antes de tocar el
//! doble: instancia, registro, revocación, caducidad, operación y ámbito; después el doble
//! comprueba que la selección siga existiendo y conceda ese permiso.
//!
//! Un consumidor externo no puede fabricar una concesión:
//!
//! ```compile_fail,E0451
//! use omabot_proto::onedrive::OneDriveGrant;
//! let _ = OneDriveGrant { instance: 1, nonce: 1 };
//! ```
//!
//! Ni nombrar el autorizador para emitirse una:
//!
//! ```compile_fail,E0603
//! use omabot_proto::onedrive::OneDriveAuthorizer;
//! ```
//!
//! Ni montar un cliente sin pasar por el autorizador:
//!
//! ```compile_fail,E0451
//! use omabot_proto::onedrive::{InMemoryOneDrive, OneDriveClient};
//! let _ = OneDriveClient { shared: todo!() };
//! ```
//!
//! Ni copiar una concesión para conservarla tras revocarla en otra parte:
//!
//! ```compile_fail,E0599
//! use omabot_proto::onedrive::OneDriveGrant;
//! fn copia(grant: &OneDriveGrant) -> OneDriveGrant {
//!     grant.clone()
//! }
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Identificador local de una cuenta autorizada explícitamente.
pub type AccountId = String;
/// Identificador local de una selección hecha por la persona dentro de una cuenta.
pub type SelectionId = String;
/// Identificador del elemento en el proveedor. El doble nunca lo devuelve; solo lo conoce
/// quien define la selección (sus raíces) y puede usarlo en `open_selected`.
pub type ItemId = String;

/// Referencia opaca a un elemento. Solo vale para la cuenta y la selección que la emitieron;
/// no codifica el identificador del proveedor ni la ruta.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemRef(String);

impl fmt::Debug for ItemRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ItemRef").field(&"[redacted]").finish()
    }
}

impl ItemRef {
    /// Construye una referencia a partir de texto recibido; el doble decide si es válida.
    pub fn from_raw(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Permisos de solo lectura que puede conceder una selección.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    /// Listar los elementos seleccionados y el contenido de sus carpetas.
    List,
    /// Leer el contenido de archivos seleccionados. Sin `List`, solo se llega a los archivos
    /// que son raíz explícita de la selección, mediante `open_selected`.
    Read,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    File,
    Folder,
}

/// Elemento sintético de una cuenta. Su contenido es dato no confiable.
///
/// Los campos son privados: un consumidor externo no puede fabricar elementos.
///
/// ```compile_fail,E0451
/// use omabot_proto::onedrive::{DriveItem, ItemKind};
/// let _ = DriveItem { id: String::new(), account_id: String::new(), parent_id: None,
///     name: String::new(), kind: ItemKind::File, content: Vec::new() };
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct DriveItem {
    id: ItemId,
    account_id: AccountId,
    parent_id: Option<ItemId>,
    name: String,
    kind: ItemKind,
    content: Vec<u8>,
}

impl fmt::Debug for DriveItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriveItem")
            .field("id", &"[redacted]")
            .field("account_id", &"[redacted]")
            .field("parent_id", &"[redacted]")
            .field("name", &"[redacted]")
            .field("kind", &self.kind)
            .field("content", &"[redacted]")
            .finish()
    }
}

/// Selección explícita: raíces elegidas dentro de una cuenta y permisos concedidos.
/// Una carpeta seleccionada incluye su subárbol; nada fuera de él es accesible.
///
/// No puede construirse desde consumidores externos: sus campos son privados.
///
/// ```compile_fail,E0451
/// use omabot_proto::onedrive::{Permission, Selection};
/// use std::collections::BTreeSet;
/// let _ = Selection { id: String::new(), account_id: String::new(), roots: BTreeSet::new(),
///     permissions: BTreeSet::<Permission>::new() };
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    id: SelectionId,
    account_id: AccountId,
    roots: BTreeSet<ItemId>,
    permissions: BTreeSet<Permission>,
}

impl fmt::Debug for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Selection")
            .field("id", &"[redacted]")
            .field("account_id", &"[redacted]")
            .field("roots", &"[redacted]")
            .field("permissions", &self.permissions)
            .finish()
    }
}

/// Ámbito de una operación: qué cuenta y qué selección usa quien llama.
///
/// Sus campos son privados: un consumidor externo no puede fabricar un ámbito, así que
/// tampoco puede invocar el lector con una cuenta o selección de su elección.
///
/// ```compile_fail,E0451
/// use omabot_proto::onedrive::Scope;
/// let _ = Scope { account_id: String::new(), selection_id: String::new() };
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Scope {
    account_id: AccountId,
    selection_id: SelectionId,
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope")
            .field("account_id", &"[redacted]")
            .field("selection_id", &"[redacted]")
            .finish()
    }
}

/// Entrada de un listado. No expone el identificador del proveedor.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub reference: ItemRef,
    pub name: String,
    pub kind: ItemKind,
    pub size: usize,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("reference", &"[redacted]")
            .field("name", &"[redacted]")
            .field("kind", &self.kind)
            .field("size", &self.size)
            .finish()
    }
}

/// Contenido leído. Se trata como dato: el contrato no lo interpreta ni lo ejecuta.
///
/// Solo el lector lo emite; sus campos son privados y se leen con los métodos de consulta.
///
/// ```compile_fail,E0616
/// use omabot_proto::onedrive::FileContent;
/// fn lee(content: FileContent) -> usize {
///     content.bytes.len()
/// }
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct FileContent {
    reference: ItemRef,
    name: String,
    bytes: Vec<u8>,
}

impl FileContent {
    pub fn reference(&self) -> &ItemRef {
        &self.reference
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for FileContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileContent")
            .field("reference", &"[redacted]")
            .field("name", &"[redacted]")
            .field("bytes", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum DriveError {
    UnknownAccount(AccountId),
    DuplicateAccount(AccountId),
    UnknownSelection(SelectionId),
    DuplicateSelection(SelectionId),
    DuplicateItem(ItemId),
    /// La selección existe pero pertenece a otra cuenta.
    SelectionAccountMismatch,
    /// Una raíz de la selección no existe en la cuenta.
    UnknownRoot(ItemId),
    /// El elemento pedido no es raíz explícita de la selección (o no existe en la cuenta);
    /// no se distingue a propósito.
    NotSelected,
    /// La referencia no existe o la emitió otro ámbito; no se distingue a propósito.
    InvalidReference,
    MissingPermission(Permission),
    NotAFolder,
    NotAFile,
    /// La concesión la emitió otra instancia o no está registrada; no se distingue.
    InvalidGrant,
    /// La concesión fue revocada.
    GrantRevoked,
    /// La concesión caducó.
    GrantExpired,
    /// La concesión no autoriza esta operación o este ámbito (cuenta y selección).
    GrantOutOfScope,
}

/// Los errores pueden acabar en trazas: los identificadores de cuenta, selección y
/// elemento que llevan se ocultan; las variantes sin carga se muestran tal cual.
impl fmt::Debug for DriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownAccount(_) => f
                .debug_tuple("UnknownAccount")
                .field(&"[redacted]")
                .finish(),
            Self::DuplicateAccount(_) => f
                .debug_tuple("DuplicateAccount")
                .field(&"[redacted]")
                .finish(),
            Self::UnknownSelection(_) => f
                .debug_tuple("UnknownSelection")
                .field(&"[redacted]")
                .finish(),
            Self::DuplicateSelection(_) => f
                .debug_tuple("DuplicateSelection")
                .field(&"[redacted]")
                .finish(),
            Self::DuplicateItem(_) => f.debug_tuple("DuplicateItem").field(&"[redacted]").finish(),
            Self::SelectionAccountMismatch => f.write_str("SelectionAccountMismatch"),
            Self::UnknownRoot(_) => f.debug_tuple("UnknownRoot").field(&"[redacted]").finish(),
            Self::NotSelected => f.write_str("NotSelected"),
            Self::InvalidReference => f.write_str("InvalidReference"),
            Self::MissingPermission(permission) => f
                .debug_tuple("MissingPermission")
                .field(permission)
                .finish(),
            Self::NotAFolder => f.write_str("NotAFolder"),
            Self::NotAFile => f.write_str("NotAFile"),
            Self::InvalidGrant => f.write_str("InvalidGrant"),
            Self::GrantRevoked => f.write_str("GrantRevoked"),
            Self::GrantExpired => f.write_str("GrantExpired"),
            Self::GrantOutOfScope => f.write_str("GrantOutOfScope"),
        }
    }
}

/// Contrato de solo lectura que deberá cumplir un adaptador real.
pub trait OneDriveReader {
    /// Lista las raíces de la selección.
    fn list_selection(&mut self, scope: &Scope) -> Result<Vec<Entry>, DriveError>;
    /// Lista los hijos de una carpeta referenciada dentro del ámbito.
    fn list_folder(&mut self, scope: &Scope, folder: &ItemRef) -> Result<Vec<Entry>, DriveError>;
    /// Da la referencia opaca de un archivo que es raíz explícita de la selección. Exige
    /// `Read` y no `List`: no enumera nada ni devuelve metadatos, y no alcanza el subárbol
    /// de una carpeta seleccionada (para eso hay que listar).
    fn open_selected(&mut self, scope: &Scope, item: &ItemId) -> Result<ItemRef, DriveError>;
    /// Lee un archivo referenciado dentro del ámbito.
    fn read_file(&mut self, scope: &Scope, file: &ItemRef) -> Result<FileContent, DriveError>;
}

/// Doble determinista: las referencias se emiten en orden y se ligan a cuenta y selección.
///
/// Las referencias solo las emite el propio doble, al validar una operación; un consumidor
/// externo no puede emitirlas a mano.
///
/// ```compile_fail,E0624
/// use omabot_proto::onedrive::{InMemoryOneDrive, Scope};
/// fn emite(drive: &mut InMemoryOneDrive, scope: &Scope) {
///     let _ = drive.issue(scope, &String::new());
/// }
/// ```
#[derive(Default, Clone)]
pub struct InMemoryOneDrive {
    accounts: BTreeSet<AccountId>,
    items: BTreeMap<(AccountId, ItemId), DriveItem>,
    selections: BTreeMap<SelectionId, Selection>,
    refs: BTreeMap<ItemRef, (AccountId, SelectionId, ItemId)>,
    issued: BTreeMap<(AccountId, SelectionId, ItemId), ItemRef>,
    next_ref: u64,
    reads: usize,
    lookups: usize,
}

impl fmt::Debug for InMemoryOneDrive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryOneDrive")
            .field("accounts", &"[redacted]")
            .field("items", &"[redacted]")
            .field("selections", &"[redacted]")
            .field("refs", &"[redacted]")
            .field("issued", &"[redacted]")
            .field("next_ref", &self.next_ref)
            .field("reads", &self.reads)
            .field("lookups", &self.lookups)
            .finish()
    }
}

impl InMemoryOneDrive {
    pub fn add_account(&mut self, account_id: impl Into<AccountId>) -> Result<(), DriveError> {
        let account_id = account_id.into();
        if !self.accounts.insert(account_id.clone()) {
            return Err(DriveError::DuplicateAccount(account_id));
        }
        Ok(())
    }

    pub fn add_item(&mut self, item: DriveItem) -> Result<(), DriveError> {
        if !self.accounts.contains(&item.account_id) {
            return Err(DriveError::UnknownAccount(item.account_id));
        }
        let key = (item.account_id.clone(), item.id.clone());
        if self.items.contains_key(&key) {
            return Err(DriveError::DuplicateItem(item.id));
        }
        self.items.insert(key, item);
        Ok(())
    }

    /// Registra una selección solo si todas sus raíces existen en su cuenta.
    pub fn add_selection(&mut self, selection: Selection) -> Result<(), DriveError> {
        if !self.accounts.contains(&selection.account_id) {
            return Err(DriveError::UnknownAccount(selection.account_id));
        }
        if self.selections.contains_key(&selection.id) {
            return Err(DriveError::DuplicateSelection(selection.id));
        }
        if let Some(root) = selection.roots.iter().find(|root| {
            !self
                .items
                .contains_key(&(selection.account_id.clone(), (*root).clone()))
        }) {
            return Err(DriveError::UnknownRoot(root.clone()));
        }
        self.selections.insert(selection.id.clone(), selection);
        Ok(())
    }

    /// Referencias emitidas hasta ahora; sirve para comprobar que un rechazo no deja efectos.
    pub fn issued_refs(&self) -> usize {
        self.refs.len()
    }

    /// Lecturas de contenido servidas.
    pub fn content_reads(&self) -> usize {
        self.reads
    }

    /// Consultas a elementos o referencias del doble: una por operación que supera la
    /// comprobación de cuenta, selección y permiso. Un rechazo previo no cuenta.
    pub fn lookups(&self) -> usize {
        self.lookups
    }

    /// Cambia los permisos vigentes de una selección (lado de confianza). Las concesiones ya
    /// emitidas no los congelan: cada lectura los vuelve a comprobar.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_permissions(
        &mut self,
        selection_id: &str,
        permissions: impl IntoIterator<Item = Permission>,
    ) -> Result<(), DriveError> {
        let selection = self
            .selections
            .get_mut(selection_id)
            .ok_or_else(|| DriveError::UnknownSelection(selection_id.to_owned()))?;
        selection.permissions = permissions.into_iter().collect();
        Ok(())
    }

    fn selection(&self, scope: &Scope, needed: Permission) -> Result<&Selection, DriveError> {
        if !self.accounts.contains(&scope.account_id) {
            return Err(DriveError::UnknownAccount(scope.account_id.clone()));
        }
        let selection = self
            .selections
            .get(&scope.selection_id)
            .ok_or_else(|| DriveError::UnknownSelection(scope.selection_id.clone()))?;
        if selection.account_id != scope.account_id {
            return Err(DriveError::SelectionAccountMismatch);
        }
        if !selection.permissions.contains(&needed) {
            return Err(DriveError::MissingPermission(needed));
        }
        Ok(selection)
    }

    /// Comprueba cuenta, selección y permiso vigentes y, si pasan, cuenta la consulta.
    fn admit(&mut self, scope: &Scope, needed: Permission) -> Result<(), DriveError> {
        self.selection(scope, needed)?;
        self.lookups += 1;
        Ok(())
    }

    /// Resuelve una referencia solo si la emitió este mismo ámbito y sigue dentro de la selección.
    fn resolve(
        &self,
        scope: &Scope,
        selection: &Selection,
        reference: &ItemRef,
    ) -> Result<&DriveItem, DriveError> {
        let (account, selection_id, item_id) = self
            .refs
            .get(reference)
            .ok_or(DriveError::InvalidReference)?;
        if *account != scope.account_id || *selection_id != scope.selection_id {
            return Err(DriveError::InvalidReference);
        }
        let item = self
            .items
            .get(&(account.clone(), item_id.clone()))
            .ok_or(DriveError::InvalidReference)?;
        if !self.in_selection(selection, item) {
            return Err(DriveError::InvalidReference);
        }
        Ok(item)
    }

    /// Un elemento está seleccionado si él o un ancestro es raíz. El recorrido está acotado
    /// para que un ciclo en los datos no cuelgue el doble.
    fn in_selection(&self, selection: &Selection, item: &DriveItem) -> bool {
        if item.account_id != selection.account_id {
            return false;
        }
        let mut current = Some(item);
        for _ in 0..=self.items.len() {
            let Some(node) = current else { return false };
            if selection.roots.contains(&node.id) {
                return true;
            }
            current = node
                .parent_id
                .as_ref()
                .and_then(|parent| self.items.get(&(node.account_id.clone(), parent.clone())));
        }
        false
    }

    /// Emite (o reutiliza) referencias para elementos ya validados. Solo se llama cuando la
    /// operación no puede fallar, para que un rechazo nunca deje referencias a medias.
    fn entries(&mut self, scope: &Scope, items: Vec<DriveItem>) -> Vec<Entry> {
        items
            .into_iter()
            .map(|item| Entry {
                reference: self.issue(scope, &item.id),
                name: item.name,
                kind: item.kind,
                size: item.content.len(),
            })
            .collect()
    }

    fn issue(&mut self, scope: &Scope, item_id: &ItemId) -> ItemRef {
        let key = (
            scope.account_id.clone(),
            scope.selection_id.clone(),
            item_id.clone(),
        );
        if let Some(existing) = self.issued.get(&key) {
            return existing.clone();
        }
        self.next_ref += 1;
        let reference = ItemRef(format!("odr-{:06}", self.next_ref));
        self.refs.insert(reference.clone(), key.clone());
        self.issued.insert(key, reference.clone());
        reference
    }
}

impl OneDriveReader for InMemoryOneDrive {
    fn list_selection(&mut self, scope: &Scope) -> Result<Vec<Entry>, DriveError> {
        self.admit(scope, Permission::List)?;
        let selection = self.selection(scope, Permission::List)?;
        let roots: Vec<DriveItem> = selection
            .roots
            .iter()
            .filter_map(|root| self.items.get(&(scope.account_id.clone(), root.clone())))
            .cloned()
            .collect();
        Ok(self.entries(scope, roots))
    }

    fn list_folder(&mut self, scope: &Scope, folder: &ItemRef) -> Result<Vec<Entry>, DriveError> {
        self.admit(scope, Permission::List)?;
        let selection = self.selection(scope, Permission::List)?;
        let parent = self.resolve(scope, selection, folder)?;
        if parent.kind != ItemKind::Folder {
            return Err(DriveError::NotAFolder);
        }
        let children: Vec<DriveItem> = self
            .items
            .values()
            .filter(|item| {
                item.account_id == parent.account_id && item.parent_id.as_ref() == Some(&parent.id)
            })
            .cloned()
            .collect();
        Ok(self.entries(scope, children))
    }

    fn open_selected(&mut self, scope: &Scope, item: &ItemId) -> Result<ItemRef, DriveError> {
        self.admit(scope, Permission::Read)?;
        let selection = self.selection(scope, Permission::Read)?;
        if !selection.roots.contains(item) {
            return Err(DriveError::NotSelected);
        }
        let kind = self
            .items
            .get(&(scope.account_id.clone(), item.clone()))
            .map(|found| found.kind)
            .ok_or(DriveError::NotSelected)?;
        if kind != ItemKind::File {
            return Err(DriveError::NotAFile);
        }
        Ok(self.issue(scope, item))
    }

    fn read_file(&mut self, scope: &Scope, file: &ItemRef) -> Result<FileContent, DriveError> {
        self.admit(scope, Permission::Read)?;
        let selection = self.selection(scope, Permission::Read)?;
        let item = self.resolve(scope, selection, file)?;
        if item.kind != ItemKind::File {
            return Err(DriveError::NotAFile);
        }
        let content = FileContent {
            reference: file.clone(),
            name: item.name.clone(),
            bytes: item.content.clone(),
        };
        self.reads += 1;
        Ok(content)
    }
}

/// Prueba opaca de autorización. Solo la emite el autorizador interno del crate; el
/// consumidor no puede construirla, clonarla ni alterarla. Lo que autoriza (ámbito,
/// operación, caducidad y revocación) vive en el registro de la instancia que la emitió.
pub struct OneDriveGrant {
    instance: u64,
    nonce: u64,
}

impl fmt::Debug for OneDriveGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneDriveGrant([redacted])")
    }
}

/// Lo que autoriza una concesión emitida.
struct GrantRecord {
    scope: Scope,
    operation: Permission,
    /// Instante lógico a partir del cual la concesión ya no vale.
    expires_at: u64,
    revoked: bool,
}

/// Estado compartido por el autorizador (que emite y revoca) y sus clientes (que solo
/// validan). Orden de bloqueo fijo: primero `grants`, luego `drive`.
struct Shared {
    instance: u64,
    next_nonce: AtomicU64,
    /// Reloj lógico del doble; no usa la hora del sistema para que las pruebas sean
    /// deterministas.
    now: AtomicU64,
    grants: Mutex<BTreeMap<u64, GrantRecord>>,
    drive: Mutex<InMemoryOneDrive>,
}

impl Shared {
    fn grants(&self) -> MutexGuard<'_, BTreeMap<u64, GrantRecord>> {
        self.grants.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn drive(&self) -> MutexGuard<'_, InMemoryOneDrive> {
        self.drive.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Emite, revoca y hace caducar concesiones sobre un doble. Es el lado de confianza y por
/// eso es interno del crate: un consumidor externo no puede nombrarlo, crearlo ni pedirle
/// concesiones. En este corte no hay cableado del daemon que lo use; solo lo usan las
/// pruebas.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct OneDriveAuthorizer {
    shared: Arc<Shared>,
}

impl fmt::Debug for OneDriveAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneDriveAuthorizer([redacted])")
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl OneDriveAuthorizer {
    /// Crea un autorizador con su propia instancia sobre el doble. Las concesiones de otra
    /// instancia no valen aquí, aunque el doble tenga los mismos datos.
    pub(crate) fn new(drive: InMemoryOneDrive) -> Self {
        Self {
            shared: Arc::new(Shared {
                instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
                next_nonce: AtomicU64::new(1),
                now: AtomicU64::new(0),
                grants: Mutex::new(BTreeMap::new()),
                drive: Mutex::new(drive),
            }),
        }
    }

    /// Emite una concesión para una operación en un ámbito, válida durante `ttl` unidades
    /// del reloj lógico. Solo la emite si la selección existe, es de esa cuenta y concede
    /// hoy esa operación; si no, no registra nada.
    pub(crate) fn authorize(
        &self,
        scope: &Scope,
        operation: Permission,
        ttl: u64,
    ) -> Result<OneDriveGrant, DriveError> {
        let mut grants = self.shared.grants();
        self.shared.drive().selection(scope, operation)?;
        let nonce = self.shared.next_nonce.fetch_add(1, Ordering::Relaxed);
        let expires_at = self.shared.now.load(Ordering::SeqCst).saturating_add(ttl);
        grants.insert(
            nonce,
            GrantRecord {
                scope: scope.clone(),
                operation,
                expires_at,
                revoked: false,
            },
        );
        Ok(OneDriveGrant {
            instance: self.shared.instance,
            nonce,
        })
    }

    /// Revoca una concesión de esta instancia. Las lecturas posteriores la rechazan.
    pub(crate) fn revoke(&self, grant: &OneDriveGrant) -> Result<(), DriveError> {
        if grant.instance != self.shared.instance {
            return Err(DriveError::InvalidGrant);
        }
        let mut grants = self.shared.grants();
        let record = grants
            .get_mut(&grant.nonce)
            .ok_or(DriveError::InvalidGrant)?;
        record.revoked = true;
        Ok(())
    }

    /// Avanza el reloj lógico; las concesiones cuyo plazo vence dejan de valer.
    pub(crate) fn advance_clock(&self, ticks: u64) {
        // Con el registro bloqueado, nadie valida ni emite mientras cambia el reloj.
        let _grants = self.shared.grants();
        let now = self.shared.now.load(Ordering::SeqCst);
        self.shared
            .now
            .store(now.saturating_add(ticks), Ordering::SeqCst);
    }

    /// Acceso al doble desde el lado de confianza (sembrado, cambio de permisos y
    /// contadores en pruebas).
    pub(crate) fn with_drive<T>(&self, f: impl FnOnce(&mut InMemoryOneDrive) -> T) -> T {
        f(&mut self.shared.drive())
    }

    /// Cliente para el consumidor. Valida contra el registro de esta instancia; no puede
    /// emitir ni revocar concesiones.
    pub(crate) fn client(&self) -> OneDriveClient {
        OneDriveClient {
            shared: Arc::clone(&self.shared),
        }
    }
}

/// Lo que recibe el consumidor: cada operación exige una concesión y la revalida, junto con
/// el ámbito y la operación, antes de consultar el doble.
pub struct OneDriveClient {
    shared: Arc<Shared>,
}

impl fmt::Debug for OneDriveClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OneDriveClient([redacted])")
    }
}

impl OneDriveClient {
    /// Revalida la concesión y, si vale, ejecuta la operación sobre el doble sin soltar el
    /// registro, para que una revocación no se cuele entre la validación y el acceso.
    fn with_grant<T>(
        &self,
        grant: &OneDriveGrant,
        scope: &Scope,
        operation: Permission,
        f: impl FnOnce(&mut InMemoryOneDrive) -> Result<T, DriveError>,
    ) -> Result<T, DriveError> {
        if grant.instance != self.shared.instance {
            return Err(DriveError::InvalidGrant);
        }
        let grants = self.shared.grants();
        let record = grants.get(&grant.nonce).ok_or(DriveError::InvalidGrant)?;
        if record.revoked {
            return Err(DriveError::GrantRevoked);
        }
        if self.shared.now.load(Ordering::SeqCst) >= record.expires_at {
            return Err(DriveError::GrantExpired);
        }
        if record.operation != operation || record.scope != *scope {
            return Err(DriveError::GrantOutOfScope);
        }
        let mut drive = self.shared.drive();
        f(&mut drive)
    }

    /// Lista las raíces de la selección. Exige una concesión `List` del mismo ámbito.
    pub fn list_selection(
        &self,
        grant: &OneDriveGrant,
        scope: &Scope,
    ) -> Result<Vec<Entry>, DriveError> {
        self.with_grant(grant, scope, Permission::List, |d| d.list_selection(scope))
    }

    /// Lista una carpeta referenciada. Exige una concesión `List` del mismo ámbito.
    pub fn list_folder(
        &self,
        grant: &OneDriveGrant,
        scope: &Scope,
        folder: &ItemRef,
    ) -> Result<Vec<Entry>, DriveError> {
        self.with_grant(grant, scope, Permission::List, |d| {
            d.list_folder(scope, folder)
        })
    }

    /// Referencia de un archivo raíz de la selección. Exige una concesión `Read`.
    pub fn open_selected(
        &self,
        grant: &OneDriveGrant,
        scope: &Scope,
        item: &ItemId,
    ) -> Result<ItemRef, DriveError> {
        self.with_grant(grant, scope, Permission::Read, |d| {
            d.open_selected(scope, item)
        })
    }

    /// Lee un archivo referenciado. Exige una concesión `Read` del mismo ámbito.
    pub fn read_file(
        &self,
        grant: &OneDriveGrant,
        scope: &Scope,
        file: &ItemRef,
    ) -> Result<FileContent, DriveError> {
        self.with_grant(grant, scope, Permission::Read, |d| d.read_file(scope, file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_oculta_datos_de_one_drive_en_ambos_formatos() {
        let item = file(
            "CUENTA_CENTINELA",
            "ID_CENTINELA",
            None,
            "NOMBRE_CENTINELA",
            "CONTENIDO_CENTINELA",
        );
        let selection = selection(
            "SELECCION_CENTINELA",
            "CUENTA_CENTINELA",
            &["ID_CENTINELA"],
            &[Permission::Read],
        );
        let content = FileContent {
            reference: ItemRef::from_raw("REFERENCIA_CENTINELA"),
            name: "NOMBRE_CENTINELA".into(),
            bytes: b"CONTENIDO_CENTINELA".to_vec(),
        };
        let scope = scope("CUENTA_CENTINELA", "SELECCION_CENTINELA");
        let entry = Entry {
            reference: ItemRef::from_raw("REFERENCIA_CENTINELA"),
            name: "NOMBRE_CENTINELA".into(),
            kind: ItemKind::File,
            size: 19,
        };
        let mut drive = InMemoryOneDrive::default();
        drive.add_account("CUENTA_CENTINELA").unwrap();
        drive.add_item(item.clone()).unwrap();
        drive.add_selection(selection.clone()).unwrap();
        for rendered in [
            format!("{item:?} {selection:?} {content:?} {drive:?} {scope:?} {entry:?}"),
            format!("{item:#?} {selection:#?} {content:#?} {drive:#?} {scope:#?} {entry:#?}"),
        ] {
            for secret in [
                "CUENTA_CENTINELA",
                "ID_CENTINELA",
                "NOMBRE_CENTINELA",
                "CONTENIDO_CENTINELA",
                "SELECCION_CENTINELA",
                "REFERENCIA_CENTINELA",
            ] {
                assert!(!rendered.contains(secret), "Debug filtró {secret}");
            }
        }
    }

    #[test]
    fn debug_oculta_referencias_y_cargas_de_error() {
        let reference = ItemRef::from_raw("REFERENCIA_CENTINELA");
        let errors = [
            DriveError::UnknownAccount("CUENTA_CENTINELA".into()),
            DriveError::DuplicateAccount("CUENTA_CENTINELA".into()),
            DriveError::UnknownSelection("SELECCION_CENTINELA".into()),
            DriveError::DuplicateSelection("SELECCION_CENTINELA".into()),
            DriveError::DuplicateItem("ID_CENTINELA".into()),
            DriveError::UnknownRoot("ID_CENTINELA".into()),
            DriveError::SelectionAccountMismatch,
            DriveError::NotSelected,
            DriveError::InvalidReference,
            DriveError::MissingPermission(Permission::Read),
            DriveError::NotAFolder,
            DriveError::NotAFile,
        ];
        for rendered in [
            format!("{reference:?} {reference:#?}"),
            format!("{errors:?}"),
            format!("{errors:#?}"),
        ] {
            for secret in [
                "REFERENCIA_CENTINELA",
                "CUENTA_CENTINELA",
                "SELECCION_CENTINELA",
                "ID_CENTINELA",
            ] {
                assert!(!rendered.contains(secret), "Debug filtró {secret}");
            }
        }
        assert_eq!(
            format!("{:?}", DriveError::MissingPermission(Permission::Read)),
            "MissingPermission(Read)"
        );
    }

    fn folder(account: &str, id: &str, parent: Option<&str>, name: &str) -> DriveItem {
        DriveItem {
            id: id.into(),
            account_id: account.into(),
            parent_id: parent.map(Into::into),
            name: name.into(),
            kind: ItemKind::Folder,
            content: Vec::new(),
        }
    }

    fn file(account: &str, id: &str, parent: Option<&str>, name: &str, body: &str) -> DriveItem {
        DriveItem {
            id: id.into(),
            account_id: account.into(),
            parent_id: parent.map(Into::into),
            name: name.into(),
            kind: ItemKind::File,
            content: body.as_bytes().to_vec(),
        }
    }

    fn selection(id: &str, account: &str, roots: &[&str], perms: &[Permission]) -> Selection {
        Selection {
            id: id.into(),
            account_id: account.into(),
            roots: roots.iter().map(|r| (*r).into()).collect(),
            permissions: perms.iter().copied().collect(),
        }
    }

    fn scope(account: &str, selection: &str) -> Scope {
        Scope {
            account_id: account.into(),
            selection_id: selection.into(),
        }
    }

    /// Dos cuentas ficticias con el mismo identificador de elemento para probar aislamiento.
    fn drive() -> InMemoryOneDrive {
        let mut drive = InMemoryOneDrive::default();
        for account in ["cuenta-a", "cuenta-b"] {
            drive.add_account(account).unwrap();
        }
        for item in [
            folder("cuenta-a", "raiz", None, "Raíz"),
            folder("cuenta-a", "informes", Some("raiz"), "Informes"),
            file(
                "cuenta-a",
                "q1",
                Some("informes"),
                "q1.txt",
                "trimestre uno",
            ),
            folder("cuenta-a", "sub", Some("informes"), "Anexos"),
            file("cuenta-a", "anexo", Some("sub"), "anexo.txt", "anexo"),
            file(
                "cuenta-a",
                "privado",
                Some("raiz"),
                "privado.txt",
                "no seleccionado",
            ),
            file("cuenta-a", "suelto", None, "suelto.txt", "suelto"),
            folder("cuenta-b", "informes", None, "Informes B"),
            file(
                "cuenta-b",
                "q1",
                Some("informes"),
                "q1.txt",
                "de la cuenta b",
            ),
        ] {
            drive.add_item(item).unwrap();
        }
        drive
            .add_selection(selection(
                "sel-a",
                "cuenta-a",
                &["informes", "suelto"],
                &[Permission::List, Permission::Read],
            ))
            .unwrap();
        drive
            .add_selection(selection(
                "sel-a-solo-lista",
                "cuenta-a",
                &["informes"],
                &[Permission::List],
            ))
            .unwrap();
        drive
            .add_selection(selection(
                "sel-b",
                "cuenta-b",
                &["informes"],
                &[Permission::List, Permission::Read],
            ))
            .unwrap();
        drive
    }

    fn find<'a>(entries: &'a [Entry], name: &str) -> &'a Entry {
        entries.iter().find(|e| e.name == name).unwrap()
    }

    #[test]
    fn reads_selected_files_and_subtree() {
        let mut drive = drive();
        let a = scope("cuenta-a", "sel-a");
        let roots = drive.list_selection(&a).unwrap();
        let names: Vec<_> = roots.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Informes", "suelto.txt"]);

        let informes = find(&roots, "Informes").reference.clone();
        let children = drive.list_folder(&a, &informes).unwrap();
        let q1 = find(&children, "q1.txt").reference.clone();
        assert_eq!(drive.read_file(&a, &q1).unwrap().bytes, b"trimestre uno");

        let sub = find(&children, "Anexos").reference.clone();
        let nested = drive.list_folder(&a, &sub).unwrap();
        let anexo = find(&nested, "anexo.txt").reference.clone();
        assert_eq!(drive.read_file(&a, &anexo).unwrap().bytes, b"anexo");
        assert_eq!(drive.content_reads(), 2);
    }

    #[test]
    fn references_are_opaque_and_deterministic() {
        let mut first = drive();
        let mut second = drive();
        let a = scope("cuenta-a", "sel-a");
        let one = first.list_selection(&a).unwrap();
        let two = second.list_selection(&a).unwrap();
        assert_eq!(one, two);
        for entry in &one {
            assert!(entry.reference.as_str().starts_with("odr-"));
            assert!(!entry.reference.as_str().contains("informes"));
            assert!(!entry.reference.as_str().contains("suelto"));
        }
        // Listar de nuevo reutiliza las mismas referencias.
        let issued = first.issued_refs();
        assert_eq!(first.list_selection(&a).unwrap(), one);
        assert_eq!(first.issued_refs(), issued);
    }

    #[test]
    fn unselected_items_are_unreachable() {
        let mut drive = drive();
        let a = scope("cuenta-a", "sel-a");
        let roots = drive.list_selection(&a).unwrap();
        assert!(
            roots
                .iter()
                .all(|e| e.name != "Raíz" && e.name != "privado.txt")
        );
        // Ninguna referencia conocida apunta al padre ni a hermanos fuera de la selección.
        for guess in ["odr-000000", "odr-999999", "privado", "raiz", ""] {
            assert_eq!(
                drive.read_file(&a, &ItemRef::from_raw(guess)),
                Err(DriveError::InvalidReference)
            );
        }
    }

    #[test]
    fn references_do_not_cross_accounts_or_selections() {
        let mut drive = drive();
        let a = scope("cuenta-a", "sel-a");
        let b = scope("cuenta-b", "sel-b");
        let roots_a = drive.list_selection(&a).unwrap();
        let roots_b = drive.list_selection(&b).unwrap();
        let informes_a = find(&roots_a, "Informes").reference.clone();
        let informes_b = find(&roots_b, "Informes B").reference.clone();
        assert_ne!(informes_a, informes_b);

        let q1_b = find(&drive.list_folder(&b, &informes_b).unwrap(), "q1.txt")
            .reference
            .clone();
        assert_eq!(drive.read_file(&b, &q1_b).unwrap().bytes, b"de la cuenta b");

        let reads = drive.content_reads();
        let issued = drive.issued_refs();
        assert_eq!(
            drive.read_file(&a, &q1_b),
            Err(DriveError::InvalidReference)
        );
        assert_eq!(
            drive.list_folder(&a, &informes_b),
            Err(DriveError::InvalidReference)
        );
        // Misma cuenta, otra selección: tampoco vale la referencia.
        let solo_lista = scope("cuenta-a", "sel-a-solo-lista");
        assert_eq!(
            drive.list_folder(&solo_lista, &informes_a),
            Err(DriveError::InvalidReference)
        );
        assert_eq!(drive.content_reads(), reads);
        assert_eq!(drive.issued_refs(), issued);
    }

    #[test]
    fn scope_must_match_account() {
        let mut drive = drive();
        assert_eq!(
            drive.list_selection(&scope("cuenta-b", "sel-a")),
            Err(DriveError::SelectionAccountMismatch)
        );
        assert_eq!(
            drive.list_selection(&scope("cuenta-x", "sel-a")),
            Err(DriveError::UnknownAccount("cuenta-x".into()))
        );
        assert_eq!(
            drive.list_selection(&scope("cuenta-a", "sel-x")),
            Err(DriveError::UnknownSelection("sel-x".into()))
        );
        assert_eq!(drive.issued_refs(), 0);
    }

    #[test]
    fn permissions_are_explicit_and_rejections_have_no_effect() {
        let mut drive = drive();
        let solo_lista = scope("cuenta-a", "sel-a-solo-lista");
        let roots = drive.list_selection(&solo_lista).unwrap();
        let informes = find(&roots, "Informes").reference.clone();
        let q1 = find(
            &drive.list_folder(&solo_lista, &informes).unwrap(),
            "q1.txt",
        )
        .reference
        .clone();
        let issued = drive.issued_refs();
        assert_eq!(
            drive.read_file(&solo_lista, &q1),
            Err(DriveError::MissingPermission(Permission::Read))
        );
        assert_eq!(drive.content_reads(), 0);
        assert_eq!(drive.issued_refs(), issued);

        // Sin `Read` tampoco se puede abrir una raíz seleccionada.
        assert_eq!(
            drive.open_selected(&solo_lista, &"informes".into()),
            Err(DriveError::MissingPermission(Permission::Read))
        );
        assert_eq!(drive.issued_refs(), issued);

        // Sin permisos, la selección existe pero no permite ninguna operación.
        drive
            .add_selection(selection("sel-a-nada", "cuenta-a", &["informes"], &[]))
            .unwrap();
        let nada = scope("cuenta-a", "sel-a-nada");
        assert_eq!(
            drive.list_selection(&nada),
            Err(DriveError::MissingPermission(Permission::List))
        );
        assert_eq!(
            drive.read_file(&nada, &q1),
            Err(DriveError::MissingPermission(Permission::Read))
        );
        assert_eq!(drive.issued_refs(), issued);
        assert_eq!(drive.content_reads(), 0);
    }

    /// Selecciones con `Read` sin `List` en ambas cuentas, sobre el doble común.
    fn read_only_drive() -> InMemoryOneDrive {
        let mut drive = drive();
        drive
            .add_selection(selection(
                "sel-a-solo-leer",
                "cuenta-a",
                &["suelto", "informes"],
                &[Permission::Read],
            ))
            .unwrap();
        drive
            .add_selection(selection(
                "sel-b-solo-leer",
                "cuenta-b",
                &["q1"],
                &[Permission::Read],
            ))
            .unwrap();
        drive
    }

    #[test]
    fn read_without_list_opens_only_explicit_file_roots() {
        let mut drive = read_only_drive();
        let leer = scope("cuenta-a", "sel-a-solo-leer");
        let suelto = drive.open_selected(&leer, &"suelto".into()).unwrap();
        assert!(suelto.as_str().starts_with("odr-"));
        assert!(!suelto.as_str().contains("suelto"));
        // Es determinista: pedirla otra vez da la misma referencia y no emite otra.
        let issued = drive.issued_refs();
        assert_eq!(
            drive.open_selected(&leer, &"suelto".into()).unwrap(),
            suelto
        );
        assert_eq!(drive.issued_refs(), issued);

        let content = drive.read_file(&leer, &suelto).unwrap();
        assert_eq!(content.name, "suelto.txt");
        assert_eq!(content.bytes, b"suelto");
        assert_eq!(drive.content_reads(), 1);

        // El listado sigue exigiendo `List`, también con una referencia válida.
        assert_eq!(
            drive.list_selection(&leer),
            Err(DriveError::MissingPermission(Permission::List))
        );
        assert_eq!(
            drive.list_folder(&leer, &suelto),
            Err(DriveError::MissingPermission(Permission::List))
        );

        // Cada cuenta lee solo lo suyo aunque los identificadores coincidan.
        let leer_b = scope("cuenta-b", "sel-b-solo-leer");
        let q1_b = drive.open_selected(&leer_b, &"q1".into()).unwrap();
        assert_ne!(q1_b, suelto);
        assert_eq!(
            drive.read_file(&leer_b, &q1_b).unwrap().bytes,
            b"de la cuenta b"
        );
        assert_eq!(
            drive.read_file(&leer_b, &suelto),
            Err(DriveError::InvalidReference)
        );
        assert_eq!(
            drive.read_file(&leer, &q1_b),
            Err(DriveError::InvalidReference)
        );
        // La referencia tampoco vale en otra selección de la misma cuenta.
        assert_eq!(
            drive.read_file(&scope("cuenta-a", "sel-a"), &suelto),
            Err(DriveError::InvalidReference)
        );
    }

    #[test]
    fn read_without_list_rejects_unselected_items_without_effects() {
        let mut drive = read_only_drive();
        let leer = scope("cuenta-a", "sel-a-solo-leer");
        let issued = drive.issued_refs();
        // Dentro del subárbol de una carpeta seleccionada, fuera de la selección, de otra
        // cuenta o inexistente: el mismo rechazo, sin revelar cuál de ellos es.
        for item in ["q1", "anexo", "privado", "raiz", "inexistente"] {
            assert_eq!(
                drive.open_selected(&leer, &item.into()),
                Err(DriveError::NotSelected),
                "{item}"
            );
        }
        assert_eq!(
            drive.open_selected(&scope("cuenta-b", "sel-b-solo-leer"), &"suelto".into()),
            Err(DriveError::NotSelected)
        );
        // Una carpeta seleccionada no da referencia: sin `List` no serviría de nada.
        assert_eq!(
            drive.open_selected(&leer, &"informes".into()),
            Err(DriveError::NotAFile)
        );
        // Ámbito ajeno: la selección es de otra cuenta.
        assert_eq!(
            drive.open_selected(&scope("cuenta-b", "sel-a-solo-leer"), &"suelto".into()),
            Err(DriveError::SelectionAccountMismatch)
        );
        assert_eq!(drive.issued_refs(), issued);
        assert_eq!(drive.content_reads(), 0);
    }

    #[test]
    fn kind_mismatches_are_rejected() {
        let mut drive = drive();
        let a = scope("cuenta-a", "sel-a");
        let roots = drive.list_selection(&a).unwrap();
        let informes = find(&roots, "Informes").reference.clone();
        let suelto = find(&roots, "suelto.txt").reference.clone();
        let issued = drive.issued_refs();
        assert_eq!(drive.read_file(&a, &informes), Err(DriveError::NotAFile));
        assert_eq!(drive.list_folder(&a, &suelto), Err(DriveError::NotAFolder));
        assert_eq!(drive.issued_refs(), issued);
        assert_eq!(drive.content_reads(), 0);
    }

    #[test]
    fn invalid_setup_is_rejected_without_partial_state() {
        let mut drive = drive();
        assert_eq!(
            drive.add_selection(selection(
                "sel-c",
                "cuenta-a",
                &["informes", "ajeno"],
                &[Permission::List]
            )),
            Err(DriveError::UnknownRoot("ajeno".into()))
        );
        assert_eq!(
            drive.list_selection(&scope("cuenta-a", "sel-c")),
            Err(DriveError::UnknownSelection("sel-c".into()))
        );
        // Una raíz de otra cuenta no sirve aunque el identificador coincida en esa cuenta.
        assert_eq!(
            drive.add_selection(selection(
                "sel-d",
                "cuenta-b",
                &["sub"],
                &[Permission::List]
            )),
            Err(DriveError::UnknownRoot("sub".into()))
        );
        assert_eq!(
            drive.add_selection(selection(
                "sel-a",
                "cuenta-a",
                &["informes"],
                &[Permission::List]
            )),
            Err(DriveError::DuplicateSelection("sel-a".into()))
        );
        assert_eq!(
            drive.add_item(file("cuenta-x", "f", None, "f", "")),
            Err(DriveError::UnknownAccount("cuenta-x".into()))
        );
        assert_eq!(
            drive.add_item(file("cuenta-a", "q1", None, "otro", "")),
            Err(DriveError::DuplicateItem("q1".into()))
        );
        assert_eq!(
            drive.add_account("cuenta-a"),
            Err(DriveError::DuplicateAccount("cuenta-a".into()))
        );
    }

    #[test]
    fn parent_cycles_do_not_hang() {
        let mut drive = InMemoryOneDrive::default();
        drive.add_account("cuenta-a").unwrap();
        drive
            .add_item(folder("cuenta-a", "x", Some("y"), "X"))
            .unwrap();
        drive
            .add_item(folder("cuenta-a", "y", Some("x"), "Y"))
            .unwrap();
        drive
            .add_item(folder("cuenta-a", "elegida", None, "Elegida"))
            .unwrap();
        drive
            .add_selection(selection(
                "sel",
                "cuenta-a",
                &["elegida"],
                &[Permission::List],
            ))
            .unwrap();
        let s = scope("cuenta-a", "sel");
        let roots = drive.list_selection(&s).unwrap();
        assert_eq!(roots.len(), 1);
        assert!(
            drive
                .list_folder(&s, &roots[0].reference)
                .unwrap()
                .is_empty()
        );
        let sel = drive.selections.get("sel").unwrap();
        let x = drive.items.get(&("cuenta-a".into(), "x".into())).unwrap();
        assert!(!drive.in_selection(sel, x));
    }

    /// Accesos al doble: (consultas, lecturas de contenido, referencias emitidas).
    fn touches(auth: &OneDriveAuthorizer) -> (usize, usize, usize) {
        auth.with_drive(|d| (d.lookups(), d.content_reads(), d.issued_refs()))
    }

    const TTL: u64 = 10;

    #[test]
    fn grants_allow_scoped_reads_and_are_revalidated_each_time() {
        let auth = OneDriveAuthorizer::new(drive());
        let client = auth.client();
        let a = scope("cuenta-a", "sel-a");
        let list = auth.authorize(&a, Permission::List, TTL).unwrap();
        let read = auth.authorize(&a, Permission::Read, TTL).unwrap();

        let roots = client.list_selection(&list, &a).unwrap();
        let informes = find(&roots, "Informes").reference.clone();
        let q1 = find(&client.list_folder(&list, &a, &informes).unwrap(), "q1.txt")
            .reference
            .clone();
        assert_eq!(
            client.read_file(&read, &a, &q1).unwrap().bytes(),
            b"trimestre uno"
        );
        let suelto = client.open_selected(&read, &a, &"suelto".into()).unwrap();
        assert_eq!(
            client.read_file(&read, &a, &suelto).unwrap().bytes(),
            b"suelto"
        );
        // Cinco operaciones autorizadas, cinco consultas; dos lecturas de contenido.
        assert_eq!(touches(&auth).0, 5);
        assert_eq!(touches(&auth).1, 2);
    }

    #[test]
    fn foreign_grant_never_reaches_the_double() {
        let auth = OneDriveAuthorizer::new(drive());
        let other = OneDriveAuthorizer::new(drive());
        let a = scope("cuenta-a", "sel-a");
        // Referencias reales de esta instancia, obtenidas con una concesión válida.
        let own = auth.authorize(&a, Permission::List, TTL).unwrap();
        let client = auth.client();
        let roots = client.list_selection(&own, &a).unwrap();
        let informes = find(&roots, "Informes").reference.clone();
        let suelto = find(&roots, "suelto.txt").reference.clone();
        let before = touches(&auth);

        // Mismo ámbito, mismos datos, misma operación: pero la emitió otra instancia.
        let foreign_list = other.authorize(&a, Permission::List, TTL).unwrap();
        let foreign_read = other.authorize(&a, Permission::Read, TTL).unwrap();
        assert_eq!(
            client.list_selection(&foreign_list, &a),
            Err(DriveError::InvalidGrant)
        );
        assert_eq!(
            client.list_folder(&foreign_list, &a, &informes),
            Err(DriveError::InvalidGrant)
        );
        assert_eq!(
            client.open_selected(&foreign_read, &a, &"suelto".into()),
            Err(DriveError::InvalidGrant)
        );
        assert_eq!(
            client.read_file(&foreign_read, &a, &suelto),
            Err(DriveError::InvalidGrant)
        );
        // Tampoco se puede revocar desde fuera de su instancia.
        assert_eq!(auth.revoke(&foreign_read), Err(DriveError::InvalidGrant));
        assert_eq!(touches(&auth), before);
        assert_eq!(touches(&other), (0, 0, 0));
    }

    #[test]
    fn revoked_grant_never_reaches_the_double() {
        let auth = OneDriveAuthorizer::new(drive());
        let client = auth.client();
        let a = scope("cuenta-a", "sel-a");
        let list = auth.authorize(&a, Permission::List, TTL).unwrap();
        let read = auth.authorize(&a, Permission::Read, TTL).unwrap();
        let roots = client.list_selection(&list, &a).unwrap();
        let informes = find(&roots, "Informes").reference.clone();
        let suelto = find(&roots, "suelto.txt").reference.clone();
        assert!(client.read_file(&read, &a, &suelto).is_ok());

        auth.revoke(&list).unwrap();
        auth.revoke(&read).unwrap();
        let before = touches(&auth);
        assert_eq!(
            client.list_selection(&list, &a),
            Err(DriveError::GrantRevoked)
        );
        assert_eq!(
            client.list_folder(&list, &a, &informes),
            Err(DriveError::GrantRevoked)
        );
        assert_eq!(
            client.open_selected(&read, &a, &"suelto".into()),
            Err(DriveError::GrantRevoked)
        );
        assert_eq!(
            client.read_file(&read, &a, &suelto),
            Err(DriveError::GrantRevoked)
        );
        assert_eq!(touches(&auth), before);
    }

    #[test]
    fn expired_grant_never_reaches_the_double() {
        let auth = OneDriveAuthorizer::new(drive());
        let client = auth.client();
        let a = scope("cuenta-a", "sel-a");
        let list = auth.authorize(&a, Permission::List, 2).unwrap();
        let read = auth.authorize(&a, Permission::Read, 2).unwrap();
        let roots = client.list_selection(&list, &a).unwrap();
        let suelto = find(&roots, "suelto.txt").reference.clone();
        auth.advance_clock(1);
        assert!(client.read_file(&read, &a, &suelto).is_ok());

        auth.advance_clock(1);
        let before = touches(&auth);
        assert_eq!(
            client.list_selection(&list, &a),
            Err(DriveError::GrantExpired)
        );
        assert_eq!(
            client.open_selected(&read, &a, &"suelto".into()),
            Err(DriveError::GrantExpired)
        );
        assert_eq!(
            client.read_file(&read, &a, &suelto),
            Err(DriveError::GrantExpired)
        );
        assert_eq!(touches(&auth), before);

        // Una concesión con plazo cero nace caducada.
        let instant = auth.authorize(&a, Permission::Read, 0).unwrap();
        assert_eq!(
            client.read_file(&instant, &a, &suelto),
            Err(DriveError::GrantExpired)
        );
        assert_eq!(touches(&auth), before);
    }

    #[test]
    fn wrong_operation_or_selection_never_reaches_the_double() {
        let auth = OneDriveAuthorizer::new(read_only_drive());
        let client = auth.client();
        let a = scope("cuenta-a", "sel-a");
        let list = auth.authorize(&a, Permission::List, TTL).unwrap();
        let read = auth.authorize(&a, Permission::Read, TTL).unwrap();
        let roots = client.list_selection(&list, &a).unwrap();
        let informes = find(&roots, "Informes").reference.clone();
        let suelto = find(&roots, "suelto.txt").reference.clone();
        let before = touches(&auth);

        // Operación equivocada: una concesión `List` no lee y una `Read` no lista.
        assert_eq!(
            client.read_file(&list, &a, &suelto),
            Err(DriveError::GrantOutOfScope)
        );
        assert_eq!(
            client.open_selected(&list, &a, &"suelto".into()),
            Err(DriveError::GrantOutOfScope)
        );
        assert_eq!(
            client.list_selection(&read, &a),
            Err(DriveError::GrantOutOfScope)
        );
        assert_eq!(
            client.list_folder(&read, &a, &informes),
            Err(DriveError::GrantOutOfScope)
        );

        // Selección equivocada: otra selección de la misma cuenta (que también concede
        // `Read` sobre `suelto`), otra cuenta, o la selección con la cuenta cambiada.
        for wrong in [
            scope("cuenta-a", "sel-a-solo-leer"),
            scope("cuenta-a", "sel-a-solo-lista"),
            scope("cuenta-b", "sel-b"),
            scope("cuenta-b", "sel-a"),
            scope("cuenta-a", "sel-inexistente"),
        ] {
            assert_eq!(
                client.read_file(&read, &wrong, &suelto),
                Err(DriveError::GrantOutOfScope)
            );
            assert_eq!(
                client.open_selected(&read, &wrong, &"suelto".into()),
                Err(DriveError::GrantOutOfScope)
            );
            assert_eq!(
                client.list_selection(&list, &wrong),
                Err(DriveError::GrantOutOfScope)
            );
            assert_eq!(
                client.list_folder(&list, &wrong, &informes),
                Err(DriveError::GrantOutOfScope)
            );
        }
        assert_eq!(touches(&auth), before);
    }

    #[test]
    fn permissions_are_rechecked_on_every_read() {
        let auth = OneDriveAuthorizer::new(drive());
        let client = auth.client();
        let a = scope("cuenta-a", "sel-a");
        let list = auth.authorize(&a, Permission::List, TTL).unwrap();
        let read = auth.authorize(&a, Permission::Read, TTL).unwrap();
        let roots = client.list_selection(&list, &a).unwrap();
        let suelto = find(&roots, "suelto.txt").reference.clone();

        // La persona retira `Read` de la selección tras emitir la concesión.
        auth.with_drive(|d| d.set_permissions("sel-a", [Permission::List]))
            .unwrap();
        let before = touches(&auth);
        assert_eq!(
            client.read_file(&read, &a, &suelto),
            Err(DriveError::MissingPermission(Permission::Read))
        );
        assert_eq!(
            client.open_selected(&read, &a, &"suelto".into()),
            Err(DriveError::MissingPermission(Permission::Read))
        );
        assert_eq!(touches(&auth), before);
        assert!(client.list_selection(&list, &a).is_ok());

        // Y tampoco se emite una concesión nueva para un permiso que ya no tiene.
        assert_eq!(
            auth.authorize(&a, Permission::Read, TTL).map(|_| ()),
            Err(DriveError::MissingPermission(Permission::Read))
        );
    }

    #[test]
    fn authorizer_rejects_without_registering_grants() {
        let auth = OneDriveAuthorizer::new(drive());
        let cases = [
            (scope("cuenta-a", "sel-a-solo-lista"), Permission::Read),
            (scope("cuenta-b", "sel-a"), Permission::List),
            (scope("cuenta-x", "sel-a"), Permission::List),
            (scope("cuenta-a", "sel-x"), Permission::List),
        ];
        for (s, op) in cases {
            assert!(auth.authorize(&s, op, TTL).is_err());
        }
        assert!(auth.shared.grants().is_empty());
        assert_eq!(touches(&auth), (0, 0, 0));
    }

    #[test]
    fn debug_redacts_grants_client_and_authorizer() {
        let auth = OneDriveAuthorizer::new(drive());
        let s = scope("cuenta-a", "sel-a");
        let grant = auth.authorize(&s, Permission::Read, TTL).unwrap();
        let client = auth.client();
        let errors = [
            DriveError::InvalidGrant,
            DriveError::GrantRevoked,
            DriveError::GrantExpired,
            DriveError::GrantOutOfScope,
        ];
        let rendered = format!(
            "{grant:?} {grant:#?} {client:?} {client:#?} {auth:?} {auth:#?} {errors:?} {errors:#?}"
        );
        for secret in [
            "cuenta-a", "sel-a", "suelto", "informes", "nonce", "instance",
        ] {
            assert!(!rendered.contains(secret), "Debug filtró {secret}");
        }
    }
}
