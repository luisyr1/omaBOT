//! Contrato preparatorio de lectura local para un futuro conector Nextcloud.
//!
//! El doble no se conecta a servicios ni guarda datos fuera de memoria. Las operaciones
//! requieren cuenta, selección y permiso explícitos; el contenido es dato no confiable.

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_folder: bool,
    pub size: usize,
}

/// Handle opaco que solo sirve con la autorización que lo emitió.
#[derive(Clone, PartialEq, Eq)]
pub struct FileReference {
    account_id: AccountId,
    selection_id: String,
    file_id: FileId,
    instance_id: Uuid,
    nonce: u64,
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
    ) -> NextcloudGrant;
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredFile {
    entry: Entry,
    content: Option<String>,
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
        let is_folder = content.is_none();
        let size = content.as_ref().map_or(0, String::len);
        self.files.insert(
            (account_id, id.clone()),
            StoredFile {
                entry: Entry {
                    name: name.into(),
                    is_folder,
                    size,
                },
                content,
            },
        );
        self
    }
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
                    .map(|stored| {
                        (
                            stored.entry.clone(),
                            FileReference {
                                account_id: account_id.to_owned(),
                                selection_id: selection.selection_id.clone(),
                                file_id: file_id.clone(),
                                instance_id: selection.instance_id,
                                nonce: selection.authorization_id,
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
        stored.content.clone().ok_or(ReadError::InvalidReference)
    }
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
        service.authorize_selection(
            account.to_owned(),
            id.to_owned(),
            files.iter().map(|file| (*file).to_owned()).collect(),
            metadata,
            content,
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
    fn salida_y_debug_no_exponen_el_id_interno() {
        let internal_id = "ID-INTERNO-PRIVADO";
        let mut service = InMemoryNextcloud::new().with_file(
            "cuenta-a",
            internal_id,
            "informe.txt",
            Some("contenido".into()),
        );
        let selection = authorize(
            &mut service,
            "cuenta-a",
            "lectura",
            &[internal_id],
            true,
            true,
        );
        let response = service.list("cuenta-a", &selection).unwrap();
        let grant_debug = format!("{selection:?}");
        assert!(!grant_debug.contains("cuenta-a"));
        assert!(!grant_debug.contains("lectura"));
        assert!(!format!("{service:?}").contains(internal_id));
        assert!(!format!("{response:?}").contains(internal_id));
        assert!(!format!("{:?}", response[0].1).contains(internal_id));
    }
}
