//! Contrato preparatorio de lectura local para un futuro conector Nextcloud.
//!
//! El doble no se conecta a servicios ni guarda datos fuera de memoria. Las operaciones
//! requieren cuenta, selección y permiso explícitos; el contenido es dato no confiable.

use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};
use uuid::Uuid;

pub type AccountId = String;
pub type FileId = String;

/// Concesión opaca emitida por el lado de autorización.
///
/// Solo el autorizador puede crearla. El lector comprueba que siga registrada en cada llamada.
#[derive(Clone, PartialEq, Eq)]
pub struct NextcloudGrant {
    account_id: AccountId,
    selection_id: String,
    file_ids: BTreeSet<FileId>,
    allow_metadata: bool,
    allow_content: bool,
    instance_id: Uuid,
    root_path: String,
    authorization_id: u64,
}

impl fmt::Debug for NextcloudGrant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NextcloudGrant")
            .field("account_id", &"[redacted]")
            .field("selection_id", &"[redacted]")
            .field("file_ids", &"[redacted]")
            .field("allow_metadata", &self.allow_metadata)
            .field("allow_content", &self.allow_content)
            .finish()
    }
}

/// Metadatos de un archivo o carpeta seleccionado.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_folder: bool,
    pub size: usize,
}

impl fmt::Debug for Entry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Entry")
            .field("name", &"[redacted]")
            .field("is_folder", &self.is_folder)
            .field("size", &self.size)
            .finish()
    }
}

/// Handle opaco que solo sirve con la autorización que lo emitió.
#[derive(Clone, PartialEq, Eq)]
pub struct FileReference {
    account_id: AccountId,
    selection_id: String,
    file_id: FileId,
    instance_id: Uuid,
    nonce: u64,
    path: String,
    etag: String,
}

impl fmt::Debug for FileReference {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FileReference([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    MetadataDenied,
    ContentDenied,
    WrongAccount,
    WrongSelection,
    NotSelected,
    InvalidReference,
    IsFolder,
    OutsideRoot,
    EtagChanged,
}

/// Interfaz disponible para quien consume archivos: no permite emitir concesiones.
///
/// ```compile_fail
/// use omabot_proto::nextcloud::InMemoryNextcloud;
/// fn consumer(mut service: InMemoryNextcloud) {
///     service.authorize_selection("account".into(), "selection".into(), [].into(), true, true);
/// }
/// ```
pub trait NextcloudReader {
    fn list(
        &self,
        account_id: &str,
        grant: &NextcloudGrant,
    ) -> Result<Vec<(Entry, FileReference)>, ReadError>;
    fn read(
        &self,
        account_id: &str,
        grant: &NextcloudGrant,
        reference: &FileReference,
    ) -> Result<String, ReadError>;
}

/// Lado de autorización, destinado al daemon o al doble que lo representa.
pub trait NextcloudAuthorizer {
    fn authorize_selection(
        &mut self,
        account_id: AccountId,
        selection_id: String,
        file_ids: BTreeSet<FileId>,
        allow_metadata: bool,
        allow_content: bool,
        root_path: String,
    ) -> NextcloudGrant;
}

#[derive(Clone, PartialEq, Eq)]
struct StoredFile {
    entry: Entry,
    content: Option<String>,
    path: String,
    etag: String,
}

impl fmt::Debug for StoredFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredFile")
            .field("entry", &self.entry)
            .field("content_present", &self.content.is_some())
            .finish()
    }
}

/// Doble determinista de solo lectura: no tiene operaciones para modificar archivos.
pub struct InMemoryNextcloud {
    files: BTreeMap<(AccountId, FileId), StoredFile>,
    selections: BTreeMap<(AccountId, String), NextcloudGrant>,
    #[cfg(test)]
    next_authorization_id: u64,
    instance_id: Uuid,
}

impl Default for InMemoryNextcloud {
    fn default() -> Self {
        Self {
            files: BTreeMap::new(),
            selections: BTreeMap::new(),
            #[cfg(test)]
            next_authorization_id: 0,
            instance_id: Uuid::now_v7(),
        }
    }
}

impl fmt::Debug for InMemoryNextcloud {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InMemoryNextcloud")
            .field("file_count", &self.files.len())
            .field("selection_count", &self.selections.len())
            .finish()
    }
}

impl InMemoryNextcloud {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade datos sintéticos al fixture antes de ejecutar lecturas.
    pub fn with_file(
        mut self,
        account_id: impl Into<AccountId>,
        id: impl Into<FileId>,
        name: impl Into<String>,
        content: Option<String>,
    ) -> Self {
        let account_id = account_id.into();
        let id = id.into();
        let name = name.into();
        let is_folder = content.is_none();
        let size = content.as_ref().map_or(0, String::len);
        let etag = content
            .as_deref()
            .map_or_else(|| "folder".into(), synthetic_etag);
        self.files.insert(
            (account_id, id.clone()),
            StoredFile {
                entry: Entry {
                    name: name.clone(),
                    is_folder,
                    size,
                },
                content,
                path: format!("/{name}"),
                etag,
            },
        );
        self
    }

    /// Añade un archivo sintético con una ruta y ETag explícitos.
    pub fn with_file_at(
        mut self,
        account_id: impl Into<AccountId>,
        id: impl Into<FileId>,
        path: impl Into<String>,
        etag: impl Into<String>,
        content: String,
    ) -> Self {
        let path = path.into();
        let name = path.rsplit('/').next().unwrap_or_default().to_owned();
        let size = content.len();
        self.files.insert(
            (account_id.into(), id.into()),
            StoredFile {
                entry: Entry {
                    name,
                    is_folder: false,
                    size,
                },
                content: Some(content),
                path,
                etag: etag.into(),
            },
        );
        self
    }
}

fn synthetic_etag(content: &str) -> String {
    format!("\"{:x}\"", Sha256::digest(content.as_bytes()))
}

#[cfg(test)]
impl NextcloudAuthorizer for InMemoryNextcloud {
    fn authorize_selection(
        &mut self,
        account_id: AccountId,
        selection_id: String,
        file_ids: BTreeSet<FileId>,
        allow_metadata: bool,
        allow_content: bool,
        root_path: String,
    ) -> NextcloudGrant {
        self.next_authorization_id = self.next_authorization_id.wrapping_add(1);
        let authorization_id = self.next_authorization_id;
        let grant = NextcloudGrant {
            account_id,
            selection_id,
            file_ids,
            allow_metadata,
            allow_content,
            instance_id: self.instance_id,
            root_path,
            authorization_id,
        };
        self.selections.insert(
            (grant.account_id.clone(), grant.selection_id.clone()),
            grant.clone(),
        );
        grant
    }
}

impl NextcloudReader for InMemoryNextcloud {
    fn list(
        &self,
        account_id: &str,
        selection: &NextcloudGrant,
    ) -> Result<Vec<(Entry, FileReference)>, ReadError> {
        self.validate_selection(account_id, selection)?;
        if !selection.allow_metadata {
            return Err(ReadError::MetadataDenied);
        }
        Ok(selection
            .file_ids
            .iter()
            .filter_map(|file_id| {
                self.files
                    .get(&(account_id.to_owned(), file_id.clone()))
                    .filter(|stored| path_is_within_root(&stored.path, &selection.root_path))
                    .map(|stored| {
                        (
                            stored.entry.clone(),
                            FileReference {
                                account_id: account_id.to_owned(),
                                selection_id: selection.selection_id.clone(),
                                file_id: file_id.clone(),
                                instance_id: selection.instance_id,
                                nonce: selection.authorization_id,
                                path: stored.path.clone(),
                                etag: stored.etag.clone(),
                            },
                        )
                    })
            })
            .collect())
    }

    fn read(
        &self,
        account_id: &str,
        selection: &NextcloudGrant,
        reference: &FileReference,
    ) -> Result<String, ReadError> {
        self.validate_selection(account_id, selection)?;
        if !selection.allow_content {
            return Err(ReadError::ContentDenied);
        }
        if reference.account_id != account_id {
            return Err(ReadError::WrongAccount);
        }
        if reference.selection_id != selection.selection_id {
            return Err(ReadError::WrongSelection);
        }
        if reference.nonce != selection.authorization_id {
            return Err(ReadError::InvalidReference);
        }
        if reference.instance_id != self.instance_id {
            return Err(ReadError::InvalidReference);
        }
        if !selection.file_ids.contains(&reference.file_id) {
            return Err(ReadError::NotSelected);
        }
        let stored = self
            .files
            .get(&(account_id.to_owned(), reference.file_id.clone()))
            .ok_or(ReadError::InvalidReference)?;
        if stored.entry.is_folder {
            return Err(ReadError::IsFolder);
        }
        if !path_is_within_root(&stored.path, &selection.root_path) || stored.path != reference.path
        {
            return Err(ReadError::OutsideRoot);
        }
        if stored.etag != reference.etag {
            return Err(ReadError::EtagChanged);
        }
        stored.content.clone().ok_or(ReadError::InvalidReference)
    }
}

fn path_is_within_root(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return path.starts_with('/') && !path.split('/').any(|part| part == "..");
    }
    path.starts_with('/')
        && !path.split('/').any(|part| part == "..")
        && (path == root
            || path
                .strip_prefix(root)
                .is_some_and(|suffix| suffix.starts_with('/')))
}

impl InMemoryNextcloud {
    fn validate_selection(
        &self,
        account_id: &str,
        selection: &NextcloudGrant,
    ) -> Result<(), ReadError> {
        if selection.account_id != account_id {
            return Err(ReadError::WrongAccount);
        }
        if selection.instance_id != self.instance_id {
            return Err(ReadError::InvalidReference);
        }
        if self
            .selections
            .get(&(selection.account_id.clone(), selection.selection_id.clone()))
            != Some(selection)
        {
            return Err(ReadError::InvalidReference);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorize(
        service: &mut InMemoryNextcloud,
        account: &str,
        id: &str,
        files: &[&str],
        metadata: bool,
        content: bool,
    ) -> NextcloudGrant {
        authorize_at(service, account, id, files, metadata, content, "/")
    }

    fn authorize_at(
        service: &mut InMemoryNextcloud,
        account: &str,
        id: &str,
        files: &[&str],
        metadata: bool,
        content: bool,
        root: &str,
    ) -> NextcloudGrant {
        service.authorize_selection(
            account.to_owned(),
            id.to_owned(),
            files.iter().map(|file| (*file).to_owned()).collect(),
            metadata,
            content,
            root.to_owned(),
        )
    }

    fn fixture() -> InMemoryNextcloud {
        InMemoryNextcloud::new()
            .with_file(
                "cuenta-a",
                "archivo",
                "informe.txt",
                Some("sintético".into()),
            )
            .with_file("cuenta-a", "carpeta", "Documentos", None)
            .with_file("cuenta-b", "archivo", "privado.txt", Some("otro".into()))
    }

    #[test]
    fn lista_y_lee_solo_archivos_seleccionados() {
        let mut service = fixture();
        let selection = authorize(
            &mut service,
            "cuenta-a",
            "seleccion-1",
            &["archivo"],
            true,
            true,
        );
        let entries = service.list("cuenta-a", &selection).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0.name, "informe.txt");
        assert_eq!(
            service.read("cuenta-a", &selection, &entries[0].1),
            Ok("sintético".into())
        );
    }

    #[test]
    fn permisos_y_cuenta_se_validan_antes_de_devolver_datos() {
        let mut service = fixture();
        let denied = authorize(&mut service, "cuenta-a", "s1", &["archivo"], false, false);
        assert_eq!(
            service.list("cuenta-a", &denied),
            Err(ReadError::MetadataDenied)
        );
        let allowed = authorize(&mut service, "cuenta-a", "s2", &["archivo"], true, true);
        let listed = service.list("cuenta-a", &allowed).unwrap();
        let no_content = authorize(&mut service, "cuenta-a", "s2", &["archivo"], true, false);
        assert_eq!(
            service.read("cuenta-a", &no_content, &listed[0].1),
            Err(ReadError::ContentDenied)
        );
        let other_account = authorize(&mut service, "cuenta-b", "s2", &["archivo"], true, true);
        assert_eq!(
            service.read("cuenta-b", &other_account, &listed[0].1),
            Err(ReadError::WrongAccount)
        );
    }

    #[test]
    fn referencia_de_otra_seleccion_y_carpeta_no_se_leen() {
        let mut service = fixture();
        let first = authorize(
            &mut service,
            "cuenta-a",
            "s1",
            &["archivo", "carpeta"],
            true,
            true,
        );
        let entries = service.list("cuenta-a", &first).unwrap();
        let file_ref = entries
            .iter()
            .find(|(entry, _)| entry.name == "informe.txt")
            .unwrap()
            .1
            .clone();
        let folder_ref = entries
            .iter()
            .find(|(entry, _)| entry.name == "Documentos")
            .unwrap()
            .1
            .clone();
        let other = authorize(&mut service, "cuenta-a", "s2", &["archivo"], true, true);
        assert_eq!(
            service.read("cuenta-a", &other, &file_ref),
            Err(ReadError::WrongSelection)
        );
        assert_eq!(
            service.read("cuenta-a", &first, &folder_ref),
            Err(ReadError::IsFolder)
        );
        assert_eq!(
            service.read("cuenta-a", &first, &file_ref),
            Ok("sintético".into())
        );
    }

    #[test]
    fn seleccion_sintetica_no_registrada_se_rechaza_y_debug_oculta_referencia() {
        let mut service = fixture();
        let authorized = authorize(&mut service, "cuenta-a", "s1", &["archivo"], true, true);
        let listed = service.list("cuenta-a", &authorized).unwrap();
        assert!(!format!("{listed:?}").contains("archivo"));
        assert_eq!(format!("{:?}", listed[0].1), "FileReference([redacted])");

        let mut expanded = authorized.clone();
        expanded.file_ids.insert("ID-INTERNO-AJENO".into());
        assert_eq!(
            service.list("cuenta-a", &expanded),
            Err(ReadError::InvalidReference)
        );
        assert_eq!(
            service.read("cuenta-a", &expanded, &listed[0].1),
            Err(ReadError::InvalidReference)
        );

        let forged = NextcloudGrant {
            account_id: "cuenta-a".into(),
            selection_id: "inventada".into(),
            file_ids: ["archivo".into()].into_iter().collect(),
            allow_metadata: true,
            allow_content: true,
            instance_id: Uuid::nil(),
            root_path: "/".into(),
            authorization_id: u64::MAX,
        };
        assert_eq!(
            service.list("cuenta-a", &forged),
            Err(ReadError::InvalidReference)
        );
    }

    #[test]
    fn grant_no_emitido_y_grant_anterior_se_rechazan_en_cada_llamada() {
        let mut service = fixture();
        let first = authorize(&mut service, "cuenta-a", "s1", &["archivo"], true, true);
        let listed = service.list("cuenta-a", &first).unwrap();
        let second = authorize(&mut service, "cuenta-a", "s1", &["carpeta"], true, true);
        assert_eq!(
            service.list("cuenta-a", &first),
            Err(ReadError::InvalidReference)
        );
        assert_eq!(
            service.read("cuenta-a", &first, &listed[0].1),
            Err(ReadError::InvalidReference)
        );
        assert_eq!(
            service.list("cuenta-a", &second).unwrap()[0].0.name,
            "Documentos"
        );
    }

    #[test]
    fn grant_de_otra_instancia_se_rechaza() {
        let mut origin = InMemoryNextcloud::new().with_file(
            "cuenta-a",
            "archivo-nuevo",
            "origen.txt",
            Some("origen".into()),
        );
        let mut other = InMemoryNextcloud::new().with_file(
            "cuenta-a",
            "archivo-nuevo",
            "destino.txt",
            Some("destino".into()),
        );
        let grant = authorize(
            &mut origin,
            "cuenta-a",
            "s1",
            &["archivo-nuevo"],
            true,
            true,
        );
        let other_grant = authorize(&mut other, "cuenta-a", "s1", &["archivo-nuevo"], true, true);
        let origin_reference = origin.list("cuenta-a", &grant).unwrap()[0].1.clone();
        let other_reference = other.list("cuenta-a", &other_grant).unwrap()[0].1.clone();

        assert_eq!(
            other.list("cuenta-a", &grant),
            Err(ReadError::InvalidReference)
        );
        assert_eq!(
            other.read("cuenta-a", &other_grant, &origin_reference),
            Err(ReadError::InvalidReference)
        );
        assert_eq!(
            other.read("cuenta-a", &grant, &other_reference),
            Err(ReadError::InvalidReference)
        );
    }

    #[test]
    fn fija_raiz_ruta_unicode_y_etag_antes_de_servir_contenido() {
        let path = "/Equipo/Presupuesto año/Oferta final.txt";
        let original_content = "propuesta";
        let mut service = InMemoryNextcloud::new()
            .with_file_at(
                "cuenta-a",
                "dentro",
                path,
                synthetic_etag(original_content),
                original_content.into(),
            )
            .with_file_at(
                "cuenta-a",
                "hermano",
                "/Equipo/Presupuesto año extra/Oferta final.txt",
                "etag-hermano",
                "ajeno".into(),
            );
        let grant = authorize_at(
            &mut service,
            "cuenta-a",
            "seleccion-raiz",
            &["dentro", "hermano"],
            true,
            true,
            "/Equipo/Presupuesto año",
        );

        let entries = service.list("cuenta-a", &grant).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0.name, "Oferta final.txt");
        let reference = entries[0].1.clone();
        assert_eq!(reference.path, path);
        assert_eq!(reference.etag, synthetic_etag(original_content));
        assert_eq!(
            service.read("cuenta-a", &grant, &reference),
            Ok("propuesta".into())
        );

        let updated_content = "propuestb";
        assert_eq!(updated_content.len(), "propuesta".len());
        assert_ne!(
            synthetic_etag(updated_content),
            synthetic_etag(original_content)
        );
        let updated_file = service
            .files
            .get_mut(&("cuenta-a".into(), "dentro".into()))
            .unwrap();
        updated_file.content = Some(updated_content.into());
        updated_file.etag = synthetic_etag(updated_content);
        assert_eq!(
            service.read("cuenta-a", &grant, &reference),
            Err(ReadError::EtagChanged)
        );
    }

    #[test]
    fn debug_redacta_cuenta_seleccion_ids_nombres_y_contenido() {
        let sentinel = "CENTINELA-PRIVADO";
        let mut service =
            InMemoryNextcloud::new().with_file(sentinel, sentinel, sentinel, Some(sentinel.into()));
        let selection = authorize(&mut service, sentinel, sentinel, &[sentinel], true, true);
        let response = service.list(sentinel, &selection).unwrap();
        let rendered = format!("{service:?} {selection:?} {response:?} {response:#?}");
        assert!(
            !rendered.contains(sentinel),
            "Debug filtró el centinela: {rendered}"
        );
        assert_eq!(
            service.read(sentinel, &selection, &response[0].1),
            Ok(sentinel.into())
        );
    }
}
