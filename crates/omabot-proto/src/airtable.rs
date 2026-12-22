//! Contrato local preparatorio de lectura y propuestas Airtable.
//!
//! No implementa transporte ni acceso al proveedor. [`MemoryAirtable`] es un doble
//! determinista para contratos y pruebas con datos sintéticos.

// Este contrato preparatorio aún no está conectado al daemon; solo lo ejercitan
// sus pruebas hasta que exista una frontera autorizadora de producción.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use sha2::{Digest, Sha256};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
static NEXT_PROPOSAL: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AirtablePermission {
    RecordsRead,
    RecordsPropose,
}

/// Selección interna validada por el autorizador del conector.
///
/// Los consumidores no pueden construirla ni concederse permisos. Tampoco
/// pueden crear el doble local ni emitir grants por su cuenta:
///
/// ```compile_fail
/// use omabot_proto::airtable::{AirtablePermission, AirtableSelection};
/// let _ = AirtableSelection {
///     account: "cuenta".into(), base: "base".into(), table: "tabla".into(),
///     view: None, columns: vec!["Nombre".into()],
///     permissions: vec![AirtablePermission::RecordsPropose],
/// };
/// ```
///
/// ```compile_fail
/// use omabot_proto::airtable::{AirtableAuthorizer, MemoryAirtable};
/// let store = MemoryAirtable::new(/* selección y filas */);
/// let _grant = AirtableAuthorizer.authorize(&store);
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct AirtableSelection {
    pub(crate) account: String,
    pub(crate) base: String,
    pub(crate) table: String,
    pub(crate) view: Option<String>,
    pub(crate) columns: Vec<String>,
    pub(crate) permissions: Vec<AirtablePermission>,
}

impl fmt::Debug for AirtableSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtableSelection([redactada])")
    }
}

#[derive(Clone, PartialEq)]
pub struct AirtableRow {
    /// Identificador interno del proveedor; nunca forma parte de una respuesta.
    pub id: String,
    /// La ausencia de una clave es distinta de `Value::Null` y de una cadena vacía.
    pub fields: BTreeMap<String, Value>,
}

impl fmt::Debug for AirtableRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtableRow([redactada])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct AirtableRowRef(String);

impl fmt::Debug for AirtableRowRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtableRowRef([redactado])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct AirtableConfirmation(String);

impl fmt::Debug for AirtableConfirmation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtableConfirmation([redactado])")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct AirtableGrant {
    instance: u64,
    selection: AirtableSelection,
}

impl fmt::Debug for AirtableGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtableGrant([redactado])")
    }
}

#[derive(Clone, PartialEq)]
pub struct AirtableReadRow {
    pub reference: AirtableRowRef,
    pub fields: BTreeMap<String, Value>,
    /// Huella de los campos autorizados presentes y ausentes al leer.
    pub version: String,
}

impl fmt::Debug for AirtableReadRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtableReadRow([redactada])")
    }
}

#[derive(Clone, PartialEq)]
pub struct AirtablePage {
    pub rows: Vec<AirtableReadRow>,
    pub next: Option<usize>,
}

impl fmt::Debug for AirtablePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AirtablePage([redactada])")
    }
}

#[derive(Clone, PartialEq)]
pub enum AirtablePatch {
    Set(Value),
    Remove,
}

impl fmt::Debug for AirtablePatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Set(_) => f.write_str("Set([redactado])"),
            Self::Remove => f.write_str("Remove"),
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum AirtableProposal {
    Proposed {
        reference: AirtableRowRef,
        fields: BTreeMap<String, Value>,
        confirmation: AirtableConfirmation,
    },
    Conflict {
        reference: AirtableRowRef,
    },
}

impl fmt::Debug for AirtableProposal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Proposed { reference, .. } => f
                .debug_struct("Proposed")
                .field("reference", reference)
                .field("fields", &"[redactados]")
                .field("confirmation", &"[redactada]")
                .finish(),
            Self::Conflict { reference } => f
                .debug_struct("Conflict")
                .field("reference", reference)
                .finish(),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum AirtableError {
    InvalidSelection,
    MissingPermission(AirtablePermission),
    InvalidGrant,
    InvalidPagination,
    UnknownReference,
    ColumnOutsideSelection(String),
    UnknownRow,
    UnknownConfirmation,
}

impl fmt::Debug for AirtableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ColumnOutsideSelection(_) => f.write_str("ColumnOutsideSelection([redactada])"),
            Self::MissingPermission(permission) => f
                .debug_tuple("MissingPermission")
                .field(permission)
                .finish(),
            Self::InvalidSelection => f.write_str("InvalidSelection"),
            Self::InvalidGrant => f.write_str("InvalidGrant"),
            Self::InvalidPagination => f.write_str("InvalidPagination"),
            Self::UnknownReference => f.write_str("UnknownReference"),
            Self::UnknownRow => f.write_str("UnknownRow"),
            Self::UnknownConfirmation => f.write_str("UnknownConfirmation"),
        }
    }
}

impl fmt::Display for AirtableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSelection => f.write_str("selección Airtable inválida"),
            Self::MissingPermission(permission) => write!(f, "falta el permiso {permission:?}"),
            Self::InvalidGrant => f.write_str("grant Airtable inválido o fuera de alcance"),
            Self::InvalidPagination => f.write_str("paginación Airtable inválida"),
            Self::UnknownReference => f.write_str("referencia Airtable fuera del alcance"),
            Self::ColumnOutsideSelection(_) => f.write_str("columna fuera de la selección"),
            Self::UnknownRow => f.write_str("fila Airtable inexistente"),
            Self::UnknownConfirmation => f.write_str("confirmación Airtable desconocida"),
        }
    }
}

impl std::error::Error for AirtableError {}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AirtableAuthorizer;

impl AirtableAuthorizer {
    /// Emite un grant opaco desde la selección configurada en la instancia local.
    pub(crate) fn authorize(&self, store: &MemoryAirtable) -> Result<AirtableGrant, AirtableError> {
        if !store
            .selection
            .permissions
            .contains(&AirtablePermission::RecordsRead)
        {
            return Err(AirtableError::MissingPermission(
                AirtablePermission::RecordsRead,
            ));
        }
        Ok(AirtableGrant {
            instance: store.instance,
            selection: store.selection.clone(),
        })
    }
}

#[derive(Clone)]
pub struct AirtableReader<'a> {
    store: &'a MemoryAirtable,
}

impl AirtableReader<'_> {
    pub fn read_page(
        &self,
        grant: &AirtableGrant,
        offset: usize,
        limit: usize,
    ) -> Result<AirtablePage, AirtableError> {
        let selection = self
            .store
            .validate(grant, AirtablePermission::RecordsRead)?;
        if limit == 0 {
            return Err(AirtableError::InvalidPagination);
        }
        let end = offset.saturating_add(limit).min(self.store.rows.len());
        let rows = self
            .store
            .rows
            .get(offset.min(self.store.rows.len())..end)
            .unwrap_or_default();
        let rows = rows
            .iter()
            .map(|row| self.store.read_row(row, &selection))
            .collect();
        let next = (end < self.store.rows.len()).then_some(end);
        Ok(AirtablePage { rows, next })
    }
}

/// Doble determinista que conserva campos no seleccionados y detecta escrituras concurrentes.
pub(crate) struct MemoryAirtable {
    instance: u64,
    selection: AirtableSelection,
    rows: Vec<AirtableRow>,
    ids_by_reference: HashMap<String, String>,
    references_by_id: HashMap<String, AirtableRowRef>,
    pending: HashMap<String, PendingProposal>,
}

impl Clone for MemoryAirtable {
    fn clone(&self) -> Self {
        // Un clon es otra instancia: conserva los datos, pero nunca handles ni
        // propuestas que autoricen operaciones creadas en el origen.
        let instance = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let mut ids_by_reference = HashMap::new();
        let mut references_by_id = HashMap::new();
        for (index, row) in self.rows.iter().enumerate() {
            let value = format!("row-ref-{instance}-{}", index + 1);
            ids_by_reference.insert(value.clone(), row.id.clone());
            references_by_id.insert(row.id.clone(), AirtableRowRef(value));
        }
        Self {
            instance,
            selection: self.selection.clone(),
            rows: self.rows.clone(),
            ids_by_reference,
            references_by_id,
            pending: HashMap::new(),
        }
    }
}

#[derive(Clone)]
struct PendingProposal {
    id: String,
    expected_version: String,
    fields: BTreeMap<String, Value>,
}

impl fmt::Debug for MemoryAirtable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MemoryAirtable([redactado])")
    }
}

impl MemoryAirtable {
    pub(crate) fn new(
        selection: AirtableSelection,
        rows: Vec<AirtableRow>,
    ) -> Result<Self, AirtableError> {
        if selection.account.is_empty()
            || selection.base.is_empty()
            || selection.table.is_empty()
            || selection.columns.is_empty()
            || selection.columns.iter().any(String::is_empty)
            || unique_len(&selection.columns) != selection.columns.len()
            || rows.iter().any(|row| row.id.is_empty())
            || unique_len(&rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>()) != rows.len()
        {
            return Err(AirtableError::InvalidSelection);
        }
        let instance = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let mut ids_by_reference = HashMap::new();
        let mut references_by_id = HashMap::new();
        for (index, row) in rows.iter().enumerate() {
            let value = format!("row-ref-{instance}-{}", index + 1);
            ids_by_reference.insert(value.clone(), row.id.clone());
            references_by_id.insert(row.id.clone(), AirtableRowRef(value));
        }
        Ok(Self {
            instance,
            selection,
            rows,
            ids_by_reference,
            references_by_id,
            pending: HashMap::new(),
        })
    }

    /// Devuelve un lector sin facultades para emitir grants ni proponer cambios.
    pub fn reader(&self) -> AirtableReader<'_> {
        AirtableReader { store: self }
    }

    pub fn propose(
        &mut self,
        grant: &AirtableGrant,
        reference: &AirtableRowRef,
        expected_version: &str,
        patch: &BTreeMap<String, AirtablePatch>,
    ) -> Result<AirtableProposal, AirtableError> {
        let selection = self.validate(grant, AirtablePermission::RecordsPropose)?;
        for column in patch.keys() {
            if !selection.columns.contains(column) {
                return Err(AirtableError::ColumnOutsideSelection(column.clone()));
            }
        }
        let id = self
            .ids_by_reference
            .get(&reference.0)
            .ok_or(AirtableError::UnknownReference)?
            .clone();
        let row_index = self
            .rows
            .iter()
            .position(|row| row.id == id)
            .ok_or(AirtableError::UnknownRow)?;
        let row = &self.rows[row_index];
        if fingerprint(&row.fields, &selection.columns) != expected_version {
            return Ok(AirtableProposal::Conflict {
                reference: reference.clone(),
            });
        }

        let mut fields = row.fields.clone();
        for (column, operation) in patch {
            match operation {
                AirtablePatch::Set(value) => {
                    fields.insert(column.clone(), value.clone());
                }
                AirtablePatch::Remove => {
                    fields.remove(column);
                }
            }
        }
        let confirmation = format!("proposal-{}", NEXT_PROPOSAL.fetch_add(1, Ordering::Relaxed));
        self.pending.insert(
            confirmation.clone(),
            PendingProposal {
                id,
                expected_version: expected_version.to_owned(),
                fields: fields.clone(),
            },
        );
        Ok(AirtableProposal::Proposed {
            reference: reference.clone(),
            fields: project(&fields, &selection.columns),
            confirmation: AirtableConfirmation(confirmation),
        })
    }

    /// Aplica una propuesta pendiente tras la revisión explícita del consumidor.
    /// Devuelve `false` y descarta la propuesta si los campos leídos cambiaron.
    pub fn confirm(
        &mut self,
        grant: &AirtableGrant,
        confirmation: &AirtableConfirmation,
    ) -> Result<bool, AirtableError> {
        let selection = self.validate(grant, AirtablePermission::RecordsPropose)?;
        let proposal = self
            .pending
            .remove(&confirmation.0)
            .ok_or(AirtableError::UnknownConfirmation)?;
        let row_index = self
            .rows
            .iter()
            .position(|row| row.id == proposal.id)
            .ok_or(AirtableError::UnknownRow)?;
        if fingerprint(&self.rows[row_index].fields, &selection.columns)
            != proposal.expected_version
        {
            return Ok(false);
        }
        let mut fields = self.rows[row_index].fields.clone();
        for column in &selection.columns {
            match proposal.fields.get(column) {
                Some(value) => {
                    fields.insert(column.clone(), value.clone());
                }
                None => {
                    fields.remove(column);
                }
            }
        }
        self.rows[row_index].fields = fields;
        Ok(true)
    }

    /// Simula una edición externa en el doble; no forma parte del lector.
    pub fn edit_externally(
        &mut self,
        id: &str,
        fields: BTreeMap<String, Value>,
    ) -> Result<(), AirtableError> {
        let row = self
            .rows
            .iter_mut()
            .find(|row| row.id == id)
            .ok_or(AirtableError::UnknownRow)?;
        row.fields = fields;
        Ok(())
    }

    fn validate(
        &self,
        grant: &AirtableGrant,
        permission: AirtablePermission,
    ) -> Result<AirtableSelection, AirtableError> {
        if grant.instance != self.instance || grant.selection != self.selection {
            return Err(AirtableError::InvalidGrant);
        }
        if !grant.selection.permissions.contains(&permission) {
            return Err(AirtableError::MissingPermission(permission));
        }
        Ok(grant.selection.clone())
    }

    fn read_row(&self, row: &AirtableRow, selection: &AirtableSelection) -> AirtableReadRow {
        let reference = self
            .references_by_id
            .get(&row.id)
            .cloned()
            .unwrap_or_else(|| AirtableRowRef("[referencia no disponible]".into()));
        AirtableReadRow {
            reference,
            fields: project(&row.fields, &selection.columns),
            version: fingerprint(&row.fields, &selection.columns),
        }
    }
}

fn unique_len<T: Eq + std::hash::Hash>(values: &[T]) -> usize {
    values
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
}

fn project(fields: &BTreeMap<String, Value>, columns: &[String]) -> BTreeMap<String, Value> {
    columns
        .iter()
        .filter_map(|column| {
            fields
                .get(column)
                .map(|value| (column.clone(), value.clone()))
        })
        .collect()
}

fn fingerprint(fields: &BTreeMap<String, Value>, columns: &[String]) -> String {
    let mut hash = Sha256::new();
    let mut columns = columns.to_vec();
    columns.sort();
    for column in columns {
        hash.update((column.len() as u64).to_be_bytes());
        hash.update(column.as_bytes());
        match fields.get(&column) {
            Some(value) => {
                hash.update([1]);
                let bytes = value.to_string();
                hash.update((bytes.len() as u64).to_be_bytes());
                hash.update(bytes.as_bytes());
            }
            None => hash.update([0]),
        }
    }
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn selection(permissions: Vec<AirtablePermission>) -> AirtableSelection {
        AirtableSelection {
            account: "cuenta-a".into(),
            base: "base-a".into(),
            table: "contactos".into(),
            view: Some("activos".into()),
            columns: vec![
                "Nombre".into(),
                "Nota".into(),
                "Enlaces".into(),
                "Calculado".into(),
            ],
            permissions,
        }
    }

    fn fixture() -> (MemoryAirtable, AirtableGrant) {
        let rows = vec![
            AirtableRow {
                id: "rec-interno-1".into(),
                fields: BTreeMap::from([
                    ("Nombre".into(), json!("Ada")),
                    ("Nota".into(), json!("")),
                    ("Enlaces".into(), json!([{"id":"rec-link"}])),
                    ("Calculado".into(), json!("fórmula")),
                    ("Privado".into(), json!("fuera")),
                ]),
            },
            AirtableRow {
                id: "rec-interno-2".into(),
                fields: BTreeMap::from([("Nombre".into(), json!("Grace"))]),
            },
        ];
        let store = MemoryAirtable::new(
            selection(vec![
                AirtablePermission::RecordsRead,
                AirtablePermission::RecordsPropose,
            ]),
            rows,
        )
        .unwrap();
        let grant = AirtableAuthorizer.authorize(&store).unwrap();
        (store, grant)
    }

    #[test]
    fn pagina_y_distingue_campo_ausente_vacio_links_y_calculados() {
        let (store, grant) = fixture();
        let first = store.reader().read_page(&grant, 0, 1).unwrap();
        assert_eq!(first.next, Some(1));
        assert_eq!(first.rows[0].fields["Nota"], json!(""));
        assert_eq!(first.rows[0].fields["Enlaces"], json!([{"id":"rec-link"}]));
        assert_eq!(first.rows[0].fields["Calculado"], json!("fórmula"));
        assert!(!first.rows[0].fields.contains_key("Privado"));
        let second = store.reader().read_page(&grant, 1, 1).unwrap();
        assert!(!second.rows[0].fields.contains_key("Nota"));
        assert_eq!(second.next, None);
        assert!(!format!("{:?}", first.rows[0].reference).contains("rec-interno"));
        assert!(!format!("{:?}", grant).contains("base-a"));
        assert!(!format!("{:?}", store).contains("rec-interno"));
        assert!(!format!("{:?}", store.rows[0]).contains("rec-interno"));
        assert!(!format!("{:?}", store.selection).contains("base-a"));
    }

    #[test]
    fn debug_redacta_columnas_valores_e_importes() {
        let sentinel_name = "columna-secreta";
        let sentinel_text = "texto-centinela";
        let sentinel_amount = "987654321.09";
        let mut fields = BTreeMap::new();
        fields.insert(sentinel_name.into(), json!(sentinel_text));
        fields.insert("Importe privado".into(), json!(sentinel_amount));
        let row = AirtableReadRow {
            reference: AirtableRowRef("referencia-opaca".into()),
            fields,
            version: "huella".into(),
        };
        let page = AirtablePage {
            rows: vec![row],
            next: None,
        };
        let patch =
            AirtablePatch::Set(json!({sentinel_name: sentinel_text, "importe": sentinel_amount}));
        for rendered in [
            format!("{page:?}"),
            format!("{:?}", page.rows[0]),
            format!("{patch:?}"),
        ] {
            assert!(!rendered.contains(sentinel_name));
            assert!(!rendered.contains(sentinel_text));
            assert!(!rendered.contains(sentinel_amount));
            assert!(!rendered.contains("Importe privado"));
        }
    }

    #[test]
    fn conflicto_concurrente_no_modifica_la_fila() {
        let (mut store, grant) = fixture();
        let row = store
            .reader()
            .read_page(&grant, 0, 1)
            .unwrap()
            .rows
            .remove(0);
        store
            .edit_externally(
                "rec-interno-1",
                BTreeMap::from([
                    ("Nombre".into(), json!("Ada Lovelace")),
                    ("Nota".into(), json!("")),
                    ("Enlaces".into(), json!([{"id":"rec-link"}])),
                    ("Calculado".into(), json!("fórmula")),
                    ("Privado".into(), json!("externo")),
                ]),
            )
            .unwrap();
        let patch = BTreeMap::from([("Nota".into(), AirtablePatch::Set(json!("revisar")))]);
        assert!(matches!(
            store
                .propose(&grant, &row.reference, &row.version, &patch)
                .unwrap(),
            AirtableProposal::Conflict { .. }
        ));
        assert_eq!(store.rows[0].fields["Nota"], json!(""));
        assert_eq!(store.rows[0].fields["Privado"], json!("externo"));
    }

    #[test]
    fn proponer_no_aplica_hasta_confirmar_y_conserva_columnas_ajenas() {
        let (mut store, grant) = fixture();
        let row = store
            .reader()
            .read_page(&grant, 0, 1)
            .unwrap()
            .rows
            .remove(0);
        let patch = BTreeMap::from([("Nota".into(), AirtablePatch::Set(json!("revisar")))]);
        let proposal = store
            .propose(&grant, &row.reference, &row.version, &patch)
            .unwrap();
        let confirmation = match proposal {
            AirtableProposal::Proposed { confirmation, .. } => confirmation,
            AirtableProposal::Conflict { .. } => panic!("no se esperaba conflicto"),
        };
        assert_eq!(store.rows[0].fields["Nota"], json!(""));
        store
            .edit_externally(
                "rec-interno-1",
                BTreeMap::from([
                    ("Nombre".into(), json!("Ada")),
                    ("Nota".into(), json!("")),
                    ("Enlaces".into(), json!([{"id":"rec-link"}])),
                    ("Calculado".into(), json!("fórmula")),
                    ("Privado".into(), json!("cambio ajeno")),
                ]),
            )
            .unwrap();
        assert!(store.confirm(&grant, &confirmation).unwrap());
        assert_eq!(store.rows[0].fields["Nota"], json!("revisar"));
        assert_eq!(store.rows[0].fields["Enlaces"], json!([{"id":"rec-link"}]));
        assert_eq!(store.rows[0].fields["Calculado"], json!("fórmula"));
        assert_eq!(store.rows[0].fields["Privado"], json!("cambio ajeno"));
    }

    #[test]
    fn rechaza_referencia_de_otra_instancia_aunque_tenga_grant_propio() {
        let (store_a, grant_a) = fixture();
        let row_a = store_a.reader().read_page(&grant_a, 0, 1).unwrap().rows[0].clone();
        let (mut store_b, grant_b) = fixture();
        let patch = BTreeMap::from([("Nota".into(), AirtablePatch::Set(json!("cruzada")))]);
        assert_eq!(
            store_b.propose(&grant_b, &row_a.reference, &row_a.version, &patch),
            Err(AirtableError::UnknownReference)
        );
        assert_eq!(store_b.rows[0].fields["Nota"], json!(""));
    }

    #[test]
    fn confirmacion_rechaza_cambios_concurrentes_y_es_de_un_solo_uso() {
        let (mut store, grant) = fixture();
        let row = store
            .reader()
            .read_page(&grant, 0, 1)
            .unwrap()
            .rows
            .remove(0);
        let patch = BTreeMap::from([("Nota".into(), AirtablePatch::Set(json!("revisar")))]);
        let confirmation = match store
            .propose(&grant, &row.reference, &row.version, &patch)
            .unwrap()
        {
            AirtableProposal::Proposed { confirmation, .. } => confirmation,
            AirtableProposal::Conflict { .. } => panic!("no se esperaba conflicto"),
        };
        store
            .edit_externally(
                "rec-interno-1",
                BTreeMap::from([
                    ("Nombre".into(), json!("Ada")),
                    ("Nota".into(), json!("edición concurrente")),
                    ("Privado".into(), json!("ajeno")),
                ]),
            )
            .unwrap();
        assert!(!store.confirm(&grant, &confirmation).unwrap());
        assert_eq!(store.rows[0].fields["Nota"], json!("edición concurrente"));
        assert_eq!(
            store.confirm(&grant, &confirmation),
            Err(AirtableError::UnknownConfirmation)
        );
    }

    #[test]
    fn grants_separan_permisos_instancias_y_rechazan_referencias_fabricadas() {
        let (mut store, grant) = fixture();
        assert_eq!(
            store.propose(
                &grant,
                &AirtableRowRef("inventada".into()),
                "",
                &BTreeMap::new()
            ),
            Err(AirtableError::UnknownReference)
        );
        let other = MemoryAirtable::new(
            selection(vec![
                AirtablePermission::RecordsRead,
                AirtablePermission::RecordsPropose,
            ]),
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            other.reader().read_page(&grant, 0, 1),
            Err(AirtableError::InvalidGrant)
        );
        let mut read_only =
            MemoryAirtable::new(selection(vec![AirtablePermission::RecordsRead]), Vec::new())
                .unwrap();
        let read_grant = AirtableAuthorizer.authorize(&read_only).unwrap();
        assert_eq!(
            read_only.propose(
                &read_grant,
                &AirtableRowRef("x".into()),
                "",
                &BTreeMap::new()
            ),
            Err(AirtableError::MissingPermission(
                AirtablePermission::RecordsPropose
            ))
        );
    }

    #[test]
    fn rechaza_columnas_ajenas_y_limites_de_paginacion() {
        let (mut store, grant) = fixture();
        let row = store
            .reader()
            .read_page(&grant, 0, 1)
            .unwrap()
            .rows
            .remove(0);
        let sentinel = "columna-secreta-centinela";
        let patch = BTreeMap::from([(sentinel.into(), AirtablePatch::Set(json!("cambio")))]);
        let error = AirtableError::ColumnOutsideSelection(sentinel.into());
        let rendered = format!("{error:?} {error}");
        assert!(
            !rendered.contains(sentinel),
            "error filtró centinela: {rendered}"
        );
        assert_eq!(
            store.propose(&grant, &row.reference, &row.version, &patch),
            Err(error)
        );
        assert_eq!(
            store.reader().read_page(&grant, 0, 0),
            Err(AirtableError::InvalidPagination)
        );
    }
}
