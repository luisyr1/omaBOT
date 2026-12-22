//! Contrato local para un futuro conector de Jira Service Management (JSM).
//!
//! Solo cubre solicitudes de clientes de portales de servicio: listarlas, leerlas con sus
//! comentarios y añadir un comentario público o interno. No crea ni propone incidencias de
//! Jira: eso es `omabotd::ticketing` (Jira/Linear). No hay integración real, API, red,
//! OAuth ni credenciales: [`InMemoryJsm`] es un doble determinista con datos sintéticos.
//!
//! El reparto de papeles es el de los demás contratos locales:
//!
//! - [`JsmAuthorizer`] (daemon o doble) emite y revoca concesiones [`JsmGrant`].
//! - El consumidor recibe [`JsmReader`] y, si procede, [`JsmCommenter`]; ninguno emite
//!   concesiones.
//! - Cada llamada valida instancia, concesión registrada y vigente, cuenta, selección de
//!   portales y permiso antes de tocar nada; un rechazo no deja efectos.
//! - Las solicitudes se devuelven con [`RequestRef`], un handle opaco: las claves, IDs de
//!   portal y de tipo de solicitud del proveedor no salen del doble, ni en respuestas, ni en
//!   errores, ni en `Debug`.
//!
//! Una concesión no se puede fabricar fuera del módulo:
//!
//! ```compile_fail
//! let grant = omabot_proto::jira_service_management::JsmGrant {
//!     instance: 1,
//!     authorization_id: 1,
//! };
//! ```
//!
//! Ni un handle de solicitud:
//!
//! ```compile_fail
//! let reference = omabot_proto::jira_service_management::RequestRef {
//!     instance: 1,
//!     authorization_id: 1,
//!     seq: 1,
//! };
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

pub type AccountId = String;

/// Autor con el que el doble registra los comentarios añadidos por el consumidor.
pub const COMMENT_AUTHOR: &str = "omaBOT";

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

/// Permisos que puede incluir una concesión. Ninguno se presupone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JsmPermission {
    /// Listar y leer las solicitudes de los portales seleccionados.
    ReadRequests,
    /// Ver los comentarios visibles para el cliente.
    ReadPublicComments,
    /// Ver las notas internas del equipo.
    ReadInternalComments,
    /// Responder al cliente con un comentario público.
    AddPublicComment,
    /// Añadir una nota interna.
    AddInternalComment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentVisibility {
    Public,
    Internal,
}

impl CommentVisibility {
    fn read_permission(self) -> JsmPermission {
        match self {
            Self::Public => JsmPermission::ReadPublicComments,
            Self::Internal => JsmPermission::ReadInternalComments,
        }
    }

    fn add_permission(self) -> JsmPermission {
        match self {
            Self::Public => JsmPermission::AddPublicComment,
            Self::Internal => JsmPermission::AddInternalComment,
        }
    }
}

/// Concesión opaca. Solo la emite [`JsmAuthorizer`] y solo vale en la instancia que la
/// emitió mientras siga registrada; el alcance vive en el autorizador, no en la concesión.
#[derive(Clone, PartialEq, Eq)]
pub struct JsmGrant {
    instance: u64,
    authorization_id: u64,
}

impl fmt::Debug for JsmGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JsmGrant([redacted])")
    }
}

/// Handle opaco de una solicitud. Solo sirve con la concesión con la que se obtuvo y no
/// contiene la clave ni el ID de la solicitud en el proveedor.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestRef {
    instance: u64,
    authorization_id: u64,
    seq: u64,
}

impl fmt::Debug for RequestRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestRef([redacted])")
    }
}

/// Resumen de una solicitud para el consumidor: sin IDs del proveedor.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestView {
    pub reference: RequestRef,
    pub summary: String,
    pub status: String,
    pub request_type: String,
    pub service_desk: String,
}
impl fmt::Debug for RequestView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestView([redacted])")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CommentView {
    pub author: String,
    pub body: String,
    pub visibility: CommentVisibility,
}
impl fmt::Debug for CommentView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommentView")
            .field("author", &"[redacted]")
            .field("body", &"[redacted]")
            .field("visibility", &self.visibility)
            .finish()
    }
}

/// Solicitud completa: solo incluye los comentarios que la concesión permite ver.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestDetail {
    pub view: RequestView,
    pub description: String,
    pub comments: Vec<CommentView>,
}
impl fmt::Debug for RequestDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestDetail([redacted])")
    }
}

/// Errores del contrato. Ninguno lleva IDs del proveedor ni datos de la solicitud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsmError {
    /// La concesión o el handle son de otra instancia del autorizador.
    WrongInstance,
    /// La concesión no está registrada: no emitida, revocada o sustituida.
    InvalidGrant,
    /// La cuenta de la llamada no es la de la concesión.
    WrongAccount,
    PermissionDenied(JsmPermission),
    /// El handle no lo emitió esta concesión o no apunta a nada.
    InvalidReference,
    /// La solicitud no está en los portales seleccionados.
    OutOfScope,
    EmptyComment,
    /// Autorización sin cuenta, sin identificador de selección o sin portales.
    InvalidSelection,
    EmptyPermissions,
    UnknownServiceDesk,
    /// Solo en la preparación del doble.
    UnknownRequest,
    DuplicateRequest,
}

/// Lado de autorización, reservado al daemon o al doble que lo representa.
pub trait JsmAuthorizer {
    /// Emite una concesión para la selección. Si la selección ya tenía una, la anterior
    /// deja de valer.
    fn authorize(
        &mut self,
        account_id: &str,
        selection_id: &str,
        service_desk_ids: BTreeSet<String>,
        permissions: BTreeSet<JsmPermission>,
    ) -> Result<JsmGrant, JsmError>;

    fn revoke(&mut self, grant: &JsmGrant) -> Result<(), JsmError>;
}

/// Lectura para el consumidor: no permite emitir concesiones.
///
/// ```compile_fail
/// use omabot_proto::jira_service_management::JsmReader;
/// fn consumer(reader: &mut dyn JsmReader) {
///     reader.authorize("cuenta", "seleccion", Default::default(), Default::default());
/// }
/// ```
pub trait JsmReader {
    fn list_requests(
        &self,
        account_id: &str,
        grant: &JsmGrant,
    ) -> Result<Vec<RequestView>, JsmError>;

    fn read_request(
        &self,
        account_id: &str,
        grant: &JsmGrant,
        reference: &RequestRef,
    ) -> Result<RequestDetail, JsmError>;
}

/// Escritura acotada para el consumidor: solo comentarios, y tampoco emite concesiones.
///
/// ```compile_fail
/// use omabot_proto::jira_service_management::JsmCommenter;
/// fn consumer(commenter: &mut dyn JsmCommenter) {
///     commenter.authorize("cuenta", "seleccion", Default::default(), Default::default());
/// }
/// ```
pub trait JsmCommenter {
    fn add_comment(
        &mut self,
        account_id: &str,
        grant: &JsmGrant,
        reference: &RequestRef,
        body: &str,
        visibility: CommentVisibility,
    ) -> Result<CommentView, JsmError>;
}

#[derive(Clone, PartialEq, Eq)]
struct StoredComment {
    author: String,
    body: String,
    visibility: CommentVisibility,
}
impl fmt::Debug for StoredComment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredComment([redacted])")
    }
}

#[derive(Clone, PartialEq, Eq)]
struct StoredRequest {
    account_id: AccountId,
    service_desk_id: String,
    provider_key: String,
    summary: String,
    description: String,
    status: String,
    request_type: String,
    comments: Vec<StoredComment>,
}
impl fmt::Debug for StoredRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredRequest([redacted])")
    }
}

#[derive(Clone, PartialEq, Eq)]
struct GrantRecord {
    account_id: AccountId,
    selection_id: String,
    service_desk_ids: BTreeSet<String>,
    permissions: BTreeSet<JsmPermission>,
}
impl fmt::Debug for GrantRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GrantRecord([redacted])")
    }
}

/// Doble determinista en memoria. No se conecta a nada ni guarda fuera de memoria.
pub struct InMemoryJsm {
    instance: u64,
    /// Nombre visible de cada portal por (cuenta, ID de portal del proveedor).
    service_desks: BTreeMap<(AccountId, String), String>,
    /// Solicitudes por número interno del doble, que no es ningún ID del proveedor.
    requests: BTreeMap<u64, StoredRequest>,
    next_seq: u64,
    grants: BTreeMap<u64, GrantRecord>,
    active: BTreeMap<(AccountId, String), u64>,
    next_authorization_id: u64,
}

impl fmt::Debug for InMemoryJsm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryJsm")
            .field("service_desk_count", &self.service_desks.len())
            .field("request_count", &self.requests.len())
            .field("grant_count", &self.grants.len())
            .finish()
    }
}

impl Default for InMemoryJsm {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryJsm {
    pub fn new() -> Self {
        Self {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            service_desks: BTreeMap::new(),
            requests: BTreeMap::new(),
            next_seq: 0,
            grants: BTreeMap::new(),
            active: BTreeMap::new(),
            next_authorization_id: 0,
        }
    }

    /// Añade un portal sintético a la preparación.
    pub fn with_service_desk(
        mut self,
        account_id: &str,
        service_desk_id: &str,
        name: &str,
    ) -> Self {
        self.service_desks.insert(
            (account_id.to_owned(), service_desk_id.to_owned()),
            name.to_owned(),
        );
        self
    }

    /// Añade una solicitud sintética a un portal ya preparado de la misma cuenta.
    #[allow(clippy::too_many_arguments)]
    pub fn with_request(
        mut self,
        account_id: &str,
        service_desk_id: &str,
        provider_key: &str,
        summary: &str,
        description: &str,
        status: &str,
        request_type: &str,
    ) -> Result<Self, JsmError> {
        if !self
            .service_desks
            .contains_key(&(account_id.to_owned(), service_desk_id.to_owned()))
        {
            return Err(JsmError::UnknownServiceDesk);
        }
        if self.find_request(account_id, provider_key).is_some() {
            return Err(JsmError::DuplicateRequest);
        }
        self.next_seq += 1;
        self.requests.insert(
            self.next_seq,
            StoredRequest {
                account_id: account_id.to_owned(),
                service_desk_id: service_desk_id.to_owned(),
                provider_key: provider_key.to_owned(),
                summary: summary.to_owned(),
                description: description.to_owned(),
                status: status.to_owned(),
                request_type: request_type.to_owned(),
                comments: Vec::new(),
            },
        );
        Ok(self)
    }

    /// Añade un comentario sintético a una solicitud ya preparada.
    pub fn with_comment(
        mut self,
        account_id: &str,
        provider_key: &str,
        author: &str,
        body: &str,
        visibility: CommentVisibility,
    ) -> Result<Self, JsmError> {
        let seq = self
            .find_request(account_id, provider_key)
            .ok_or(JsmError::UnknownRequest)?;
        if let Some(request) = self.requests.get_mut(&seq) {
            request.comments.push(StoredComment {
                author: author.to_owned(),
                body: body.to_owned(),
                visibility,
            });
        }
        Ok(self)
    }

    fn find_request(&self, account_id: &str, provider_key: &str) -> Option<u64> {
        self.requests
            .iter()
            .find(|(_, r)| r.account_id == account_id && r.provider_key == provider_key)
            .map(|(seq, _)| *seq)
    }

    /// Valida la concesión en cada llamada: instancia, registro vigente, cuenta y permiso.
    fn check(
        &self,
        account_id: &str,
        grant: &JsmGrant,
        permission: JsmPermission,
    ) -> Result<&GrantRecord, JsmError> {
        if grant.instance != self.instance {
            return Err(JsmError::WrongInstance);
        }
        let record = self
            .grants
            .get(&grant.authorization_id)
            .ok_or(JsmError::InvalidGrant)?;
        if self
            .active
            .get(&(record.account_id.clone(), record.selection_id.clone()))
            != Some(&grant.authorization_id)
        {
            return Err(JsmError::InvalidGrant);
        }
        if record.account_id != account_id {
            return Err(JsmError::WrongAccount);
        }
        if !record.permissions.contains(&permission) {
            return Err(JsmError::PermissionDenied(permission));
        }
        Ok(record)
    }

    fn in_scope(record: &GrantRecord, request: &StoredRequest) -> bool {
        request.account_id == record.account_id
            && record.service_desk_ids.contains(&request.service_desk_id)
    }

    /// Resuelve un handle: debe ser de esta instancia y de esta concesión, y la solicitud
    /// debe seguir dentro de la selección.
    fn resolve(
        &self,
        grant: &JsmGrant,
        record: &GrantRecord,
        reference: &RequestRef,
    ) -> Result<u64, JsmError> {
        if reference.instance != self.instance {
            return Err(JsmError::WrongInstance);
        }
        if reference.authorization_id != grant.authorization_id {
            return Err(JsmError::InvalidReference);
        }
        let request = self
            .requests
            .get(&reference.seq)
            .ok_or(JsmError::InvalidReference)?;
        if !Self::in_scope(record, request) {
            return Err(JsmError::OutOfScope);
        }
        Ok(reference.seq)
    }

    fn view(&self, grant: &JsmGrant, seq: u64, request: &StoredRequest) -> RequestView {
        RequestView {
            reference: RequestRef {
                instance: self.instance,
                authorization_id: grant.authorization_id,
                seq,
            },
            summary: request.summary.clone(),
            status: request.status.clone(),
            request_type: request.request_type.clone(),
            service_desk: self
                .service_desks
                .get(&(request.account_id.clone(), request.service_desk_id.clone()))
                .cloned()
                .unwrap_or_default(),
        }
    }
}

impl JsmAuthorizer for InMemoryJsm {
    fn authorize(
        &mut self,
        account_id: &str,
        selection_id: &str,
        service_desk_ids: BTreeSet<String>,
        permissions: BTreeSet<JsmPermission>,
    ) -> Result<JsmGrant, JsmError> {
        if account_id.trim().is_empty()
            || selection_id.trim().is_empty()
            || service_desk_ids.is_empty()
        {
            return Err(JsmError::InvalidSelection);
        }
        if permissions.is_empty() {
            return Err(JsmError::EmptyPermissions);
        }
        if service_desk_ids.iter().any(|desk| {
            !self
                .service_desks
                .contains_key(&(account_id.to_owned(), desk.clone()))
        }) {
            return Err(JsmError::UnknownServiceDesk);
        }
        self.next_authorization_id += 1;
        let authorization_id = self.next_authorization_id;
        let key = (account_id.to_owned(), selection_id.to_owned());
        if let Some(previous) = self.active.insert(key, authorization_id) {
            self.grants.remove(&previous);
        }
        self.grants.insert(
            authorization_id,
            GrantRecord {
                account_id: account_id.to_owned(),
                selection_id: selection_id.to_owned(),
                service_desk_ids,
                permissions,
            },
        );
        Ok(JsmGrant {
            instance: self.instance,
            authorization_id,
        })
    }

    fn revoke(&mut self, grant: &JsmGrant) -> Result<(), JsmError> {
        if grant.instance != self.instance {
            return Err(JsmError::WrongInstance);
        }
        let record = self
            .grants
            .remove(&grant.authorization_id)
            .ok_or(JsmError::InvalidGrant)?;
        self.active
            .remove(&(record.account_id, record.selection_id));
        Ok(())
    }
}

impl JsmReader for InMemoryJsm {
    fn list_requests(
        &self,
        account_id: &str,
        grant: &JsmGrant,
    ) -> Result<Vec<RequestView>, JsmError> {
        let record = self.check(account_id, grant, JsmPermission::ReadRequests)?;
        Ok(self
            .requests
            .iter()
            .filter(|(_, request)| Self::in_scope(record, request))
            .map(|(seq, request)| self.view(grant, *seq, request))
            .collect())
    }

    fn read_request(
        &self,
        account_id: &str,
        grant: &JsmGrant,
        reference: &RequestRef,
    ) -> Result<RequestDetail, JsmError> {
        let record = self.check(account_id, grant, JsmPermission::ReadRequests)?;
        let seq = self.resolve(grant, record, reference)?;
        let request = self.requests.get(&seq).ok_or(JsmError::InvalidReference)?;
        Ok(RequestDetail {
            view: self.view(grant, seq, request),
            description: request.description.clone(),
            comments: request
                .comments
                .iter()
                .filter(|c| record.permissions.contains(&c.visibility.read_permission()))
                .map(|c| CommentView {
                    author: c.author.clone(),
                    body: c.body.clone(),
                    visibility: c.visibility,
                })
                .collect(),
        })
    }
}

impl JsmCommenter for InMemoryJsm {
    fn add_comment(
        &mut self,
        account_id: &str,
        grant: &JsmGrant,
        reference: &RequestRef,
        body: &str,
        visibility: CommentVisibility,
    ) -> Result<CommentView, JsmError> {
        // Todas las comprobaciones van antes de mutar: un rechazo no deja efectos.
        let record = self.check(account_id, grant, visibility.add_permission())?;
        let seq = self.resolve(grant, record, reference)?;
        let body = body.trim();
        if body.is_empty() {
            return Err(JsmError::EmptyComment);
        }
        let request = self
            .requests
            .get_mut(&seq)
            .ok_or(JsmError::InvalidReference)?;
        let comment = StoredComment {
            author: COMMENT_AUTHOR.to_owned(),
            body: body.to_owned(),
            visibility,
        };
        request.comments.push(comment.clone());
        Ok(CommentView {
            author: comment.author,
            body: comment.body,
            visibility,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_request_and_comment_content() {
        let dump = format!(
            "{:?} {:?}",
            RequestView {
                reference: RequestRef {
                    instance: 1,
                    authorization_id: 2,
                    seq: 3
                },
                summary: "summary-sentinel".into(),
                status: "status-sentinel".into(),
                request_type: "type-sentinel".into(),
                service_desk: "desk-sentinel".into()
            },
            CommentView {
                author: "author-sentinel".into(),
                body: "body-sentinel".into(),
                visibility: CommentVisibility::Internal
            }
        );
        for sentinel in [
            "summary-sentinel",
            "status-sentinel",
            "type-sentinel",
            "desk-sentinel",
            "author-sentinel",
            "body-sentinel",
        ] {
            assert!(!dump.contains(sentinel), "leaked {sentinel}: {dump}");
        }
    }

    const PROVIDER_IDS: [&str; 5] = ["SD-PRIV-1", "SD-PRIV-2", "OPS-PRIV-9", "DESK-10", "DESK-20"];

    fn fixture() -> InMemoryJsm {
        InMemoryJsm::new()
            .with_service_desk("cuenta-a", "DESK-10", "Soporte")
            .with_service_desk("cuenta-a", "DESK-20", "Operaciones")
            .with_service_desk("cuenta-b", "DESK-10", "Soporte B")
            .with_request(
                "cuenta-a",
                "DESK-10",
                "SD-PRIV-1",
                "No puedo entrar",
                "Detalle sintético",
                "Esperando soporte",
                "Acceso",
            )
            .unwrap()
            .with_request(
                "cuenta-a",
                "DESK-20",
                "OPS-PRIV-9",
                "Servidor caído",
                "Detalle interno",
                "Abierta",
                "Incidente",
            )
            .unwrap()
            .with_request(
                "cuenta-b",
                "DESK-10",
                "SD-PRIV-2",
                "Otra cuenta",
                "No debe verse",
                "Abierta",
                "Acceso",
            )
            .unwrap()
            .with_comment(
                "cuenta-a",
                "SD-PRIV-1",
                "Cliente",
                "Sigue fallando",
                CommentVisibility::Public,
            )
            .unwrap()
            .with_comment(
                "cuenta-a",
                "SD-PRIV-1",
                "Agente",
                "Nota interna sintética",
                CommentVisibility::Internal,
            )
            .unwrap()
    }

    fn perms(list: &[JsmPermission]) -> BTreeSet<JsmPermission> {
        list.iter().copied().collect()
    }

    fn desks(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|d| (*d).to_owned()).collect()
    }

    type Snapshot = (
        BTreeMap<u64, StoredRequest>,
        BTreeMap<u64, GrantRecord>,
        BTreeMap<(AccountId, String), u64>,
        u64,
    );

    fn snapshot(jsm: &InMemoryJsm) -> Snapshot {
        (
            jsm.requests.clone(),
            jsm.grants.clone(),
            jsm.active.clone(),
            jsm.next_authorization_id,
        )
    }

    fn assert_no_provider_ids(text: &str) {
        for id in PROVIDER_IDS {
            assert!(!text.contains(id), "se filtra {id} en {text}");
        }
    }

    #[test]
    fn lista_solo_portales_seleccionados_de_la_cuenta() {
        let mut jsm = fixture();
        let grant = jsm
            .authorize(
                "cuenta-a",
                "sel",
                desks(&["DESK-10"]),
                perms(&[JsmPermission::ReadRequests]),
            )
            .unwrap();
        let listed = jsm.list_requests("cuenta-a", &grant).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].summary, "No puedo entrar");
        assert_eq!(listed[0].service_desk, "Soporte");
    }

    #[test]
    fn handle_fabricado_fuera_de_la_seleccion_se_rechaza_sin_efectos() {
        let mut jsm = fixture();
        let grant = jsm
            .authorize(
                "cuenta-a",
                "sel",
                desks(&["DESK-10"]),
                perms(&[JsmPermission::ReadRequests, JsmPermission::AddPublicComment]),
            )
            .unwrap();
        let ops_seq = jsm.find_request("cuenta-a", "OPS-PRIV-9").unwrap();
        let other_account_seq = jsm.find_request("cuenta-b", "SD-PRIV-2").unwrap();
        let before = snapshot(&jsm);
        for seq in [ops_seq, other_account_seq] {
            let forged = RequestRef {
                instance: jsm.instance,
                authorization_id: grant.authorization_id,
                seq,
            };
            assert_eq!(
                jsm.read_request("cuenta-a", &grant, &forged),
                Err(JsmError::OutOfScope)
            );
            assert_eq!(
                jsm.add_comment(
                    "cuenta-a",
                    &grant,
                    &forged,
                    "hola",
                    CommentVisibility::Public
                ),
                Err(JsmError::OutOfScope)
            );
        }
        let missing = RequestRef {
            instance: jsm.instance,
            authorization_id: grant.authorization_id,
            seq: u64::MAX,
        };
        assert_eq!(
            jsm.read_request("cuenta-a", &grant, &missing),
            Err(JsmError::InvalidReference)
        );
        assert_eq!(snapshot(&jsm), before);
    }

    #[test]
    fn concesion_no_registrada_se_rechaza_sin_efectos() {
        let mut jsm = fixture();
        let real = jsm
            .authorize(
                "cuenta-a",
                "sel",
                desks(&["DESK-10"]),
                perms(&[JsmPermission::ReadRequests, JsmPermission::AddPublicComment]),
            )
            .unwrap();
        let reference = jsm.list_requests("cuenta-a", &real).unwrap()[0]
            .reference
            .clone();
        let before = snapshot(&jsm);
        let forged = JsmGrant {
            instance: jsm.instance,
            authorization_id: 999,
        };
        assert_eq!(
            jsm.list_requests("cuenta-a", &forged),
            Err(JsmError::InvalidGrant)
        );
        assert_eq!(
            jsm.add_comment(
                "cuenta-a",
                &forged,
                &reference,
                "hola",
                CommentVisibility::Public
            ),
            Err(JsmError::InvalidGrant)
        );
        assert_eq!(jsm.revoke(&forged), Err(JsmError::InvalidGrant));
        assert_eq!(snapshot(&jsm), before);
    }

    #[test]
    fn comentario_interno_sin_permiso_se_rechaza_sin_efectos_ni_filtraciones_debug() {
        let mut jsm = fixture();
        let grant = jsm
            .authorize(
                "cuenta-a",
                "sel",
                desks(&["DESK-10"]),
                perms(&[JsmPermission::ReadRequests, JsmPermission::AddPublicComment]),
            )
            .unwrap();
        let reference = jsm.list_requests("cuenta-a", &grant).unwrap()[0]
            .reference
            .clone();
        let before = snapshot(&jsm);
        let private_content = "contenido-interno-centinela";

        assert_eq!(
            jsm.add_comment(
                "cuenta-a",
                &grant,
                &reference,
                private_content,
                CommentVisibility::Internal,
            ),
            Err(JsmError::PermissionDenied(
                JsmPermission::AddInternalComment
            ))
        );
        assert_eq!(snapshot(&jsm), before);

        let debug = format!("{jsm:?} {grant:?} {reference:?}");
        for sentinel in ["cuenta-a", "SD-PRIV-1", private_content] {
            assert!(!debug.contains(sentinel), "se filtra {sentinel} en Debug");
        }
    }

    #[test]
    fn autorizacion_invalida_no_deja_efectos() {
        let mut jsm = fixture();
        let before = snapshot(&jsm);
        let read = perms(&[JsmPermission::ReadRequests]);
        assert_eq!(
            jsm.authorize("cuenta-a", "sel", desks(&[]), read.clone()),
            Err(JsmError::InvalidSelection)
        );
        assert_eq!(
            jsm.authorize(" ", "sel", desks(&["DESK-10"]), read.clone()),
            Err(JsmError::InvalidSelection)
        );
        assert_eq!(
            jsm.authorize("cuenta-a", "sel", desks(&["DESK-10"]), perms(&[])),
            Err(JsmError::EmptyPermissions)
        );
        // El portal existe en otra cuenta, no en esta.
        assert_eq!(
            jsm.authorize("cuenta-b", "sel", desks(&["DESK-20"]), read),
            Err(JsmError::UnknownServiceDesk)
        );
        assert_eq!(snapshot(&jsm), before);
    }

    #[test]
    fn debug_y_respuestas_no_exponen_ids_del_proveedor() {
        let mut jsm = fixture();
        let grant = jsm
            .authorize(
                "cuenta-a",
                "sel",
                desks(&["DESK-10", "DESK-20"]),
                perms(&[
                    JsmPermission::ReadRequests,
                    JsmPermission::ReadPublicComments,
                    JsmPermission::ReadInternalComments,
                ]),
            )
            .unwrap();
        let listed = jsm.list_requests("cuenta-a", &grant).unwrap();
        assert_no_provider_ids(&format!("{listed:?}"));
        for view in &listed {
            let detail = jsm
                .read_request("cuenta-a", &grant, &view.reference)
                .unwrap();
            assert_no_provider_ids(&format!("{detail:?}"));
        }
        assert_no_provider_ids(&format!("{jsm:?}"));
        assert_eq!(format!("{grant:?}"), "JsmGrant([redacted])");
    }
}
