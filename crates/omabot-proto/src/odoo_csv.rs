//! Importación local de una exportación CSV de facturas de Odoo.
//!
//! Este módulo solo lee un fichero CSV ya descargado. **No** hay integración con la API
//! externa de Odoo: ni autenticación, ni llamadas JSON-RPC o XML-RPC, ni red. El acceso a
//! esa API **no está comprobado** y queda fuera de este corte. Los datos de las pruebas
//! son sintéticos.
//!
//! # Reglas
//!
//! - **Clave del documento**: (base de datos, sociedad, referencia). La base de datos la
//!   indica quien importa, porque el CSV no la trae. Dos documentos con la misma referencia
//!   en otra sociedad u otra base son documentos distintos y no se mezclan.
//! - **Anulaciones y abonos** se separan en [`DocumentKind`]; no se restan entre sí. Un
//!   documento en estado de anulación es `Cancelled`, aunque su tipo sea factura.
//! - **Importes** en céntimos enteros, sin redondeo. Se admiten `1234,56`, `1.234,56`,
//!   `1,234.56` y `1234.5`. Un importe con más de dos decimales se rechaza: el módulo no
//!   redondea en silencio.
//! - **Columnas** en cualquier orden, identificadas por el nombre de la cabecera.
//! - **Estado** ausente, vacío o no reconocido: `por verificar`.
//! - **Repetir la importación** no duplica nada: una fila con la misma clave y el mismo
//!   contenido cuenta como «sin cambios». Si la misma clave llega con otro contenido, la
//!   fila se rechaza como conflicto y el documento guardado no se sobrescribe.
//! - **Salida**: [`ImportReport`] cuenta filas y da números de fila. No muestra referencias,
//!   sociedades ni bases de datos.
//!
//! Los números de fila son posiciones de registro del CSV: la cabecera es la fila 1.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;

/// Tipo de documento, separado de las anulaciones y los abonos.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocumentKind {
    /// Factura normal.
    Invoice,
    /// Abono (factura rectificativa).
    CreditNote,
    /// Documento anulado en Odoo.
    Cancelled,
}

/// Sentido del documento: venta a cliente o compra a proveedor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    Customer,
    Supplier,
}

/// Estado tal como viene en la exportación, o `PorVerificar` si no se puede leer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentStatus {
    Draft,
    Posted,
    Cancelled,
    PorVerificar,
}

/// Clave de un documento: base de datos, sociedad y referencia.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocumentKey {
    database: String,
    company: String,
    reference: String,
}

impl DocumentKey {
    /// Base de datos de Odoo de la que procede el documento.
    pub fn database(&self) -> &str {
        &self.database
    }

    /// Sociedad (empresa) del documento.
    pub fn company(&self) -> &str {
        &self.company
    }

    /// Referencia o número del documento dentro de la sociedad.
    pub fn reference(&self) -> &str {
        &self.reference
    }
}

impl fmt::Debug for DocumentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DocumentKey(<redactado>)")
    }
}

/// Un documento importado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OdooInvoice {
    key: DocumentKey,
    direction: Direction,
    kind: DocumentKind,
    status: DocumentStatus,
    currency: String,
    total_cents: i64,
    source_line: usize,
}

impl OdooInvoice {
    pub fn key(&self) -> &DocumentKey {
        &self.key
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn kind(&self) -> DocumentKind {
        self.kind
    }

    pub fn status(&self) -> DocumentStatus {
        self.status
    }

    /// Código ISO de moneda, en mayúsculas.
    pub fn currency(&self) -> &str {
        &self.currency
    }

    /// Importe total en céntimos (la moneda se mantiene aparte, sin convertir).
    pub fn total_cents(&self) -> i64 {
        self.total_cents
    }

    /// Número de registro CSV de la fila de origen (la cabecera es la 1).
    pub fn source_line(&self) -> usize {
        self.source_line
    }

    /// Compara el contenido sin contar la fila de origen ni la clave.
    fn same_content(&self, other: &OdooInvoice) -> bool {
        self.direction == other.direction
            && self.kind == other.kind
            && self.status == other.status
            && self.currency == other.currency
            && self.total_cents == other.total_cents
    }
}

/// Error que impide leer el fichero entero.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ImportError {
    #[error("falta el identificador de la base de datos")]
    EmptyDatabase,
    #[error("el fichero está vacío: no hay cabecera")]
    NoHeader,
    #[error("faltan columnas obligatorias: {0}")]
    MissingColumns(String),
    #[error("desbordamiento al sumar importes")]
    Overflow,
}

/// Motivo por el que una fila se rechaza. No contiene datos del documento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowError {
    ColumnCount { expected: usize, found: usize },
    Empty(&'static str),
    InvalidCurrency,
    UnknownMoveType,
    InvalidAmount,
    TooManyDecimals,
    Conflict,
}

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ColumnCount { expected, found } => write!(
                f,
                "número de campos distinto de la cabecera ({found} de {expected})"
            ),
            Self::Empty(column) => write!(f, "falta el valor de {column}"),
            Self::InvalidCurrency => {
                f.write_str("moneda no válida (se espera un código de tres letras)")
            }
            Self::UnknownMoveType => f.write_str("tipo de documento no reconocido"),
            Self::InvalidAmount => f.write_str("importe no válido"),
            Self::TooManyDecimals => {
                f.write_str("importe con más de dos decimales; no se redondea")
            }
            Self::Conflict => f.write_str(
                "la misma clave ya está importada con otro contenido; no se sobrescribe",
            ),
        }
    }
}

/// Fila rechazada: número de registro CSV y motivo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub line: usize,
    pub reason: RowError,
}

/// Dos filas que representan el mismo documento sin cambios.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Duplicate {
    pub first_line: usize,
    pub duplicate_line: usize,
}

/// Resumen de una importación. Su `Display` solo cuenta filas y da números de fila.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub lines_read: usize,
    pub inserted: usize,
    pub unchanged: usize,
    pub duplicates: Vec<Duplicate>,
    pub rejected: Vec<Rejection>,
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Filas leídas: {}. Nuevas: {}. Ya importadas sin cambios: {}. Rechazadas: {}.",
            self.lines_read,
            self.inserted,
            self.unchanged,
            self.rejected.len()
        )?;
        for rejection in &self.rejected {
            writeln!(f, "Fila {}: {}", rejection.line, rejection.reason)?;
        }
        Ok(())
    }
}

/// Contenedor de documentos importados. Se deduplica por [`DocumentKey`].
#[derive(Debug, Default)]
pub struct OdooInvoiceImport {
    documents: BTreeMap<DocumentKey, OdooInvoice>,
}

impl OdooInvoiceImport {
    /// Lee un CSV de facturas de Odoo exportado de `database` y lo incorpora.
    ///
    /// `database` identifica la base de datos de origen; el CSV no la contiene. Cada fila
    /// válida se guarda o se cuenta como «sin cambios»; las demás quedan en el informe.
    pub fn import_csv(&mut self, database: &str, csv: &str) -> Result<ImportReport, ImportError> {
        let database = database.trim();
        if database.is_empty() {
            return Err(ImportError::EmptyDatabase);
        }
        let text = csv.strip_prefix('\u{feff}').unwrap_or(csv);
        let delimiter = detect_delimiter(text);
        let mut records = split_records(text, delimiter).into_iter();
        let (_, header) = records.next().ok_or(ImportError::NoHeader)?;
        let columns = Columns::from_header(&header)?;

        let mut report = ImportReport::default();
        for (line, fields) in records {
            report.lines_read += 1;
            match parse_row(database, line, &fields, &columns) {
                Err(reason) => report.rejected.push(Rejection { line, reason }),
                Ok(invoice) => match self.documents.entry(invoice.key.clone()) {
                    Entry::Vacant(slot) => {
                        slot.insert(invoice);
                        report.inserted += 1;
                    }
                    Entry::Occupied(slot) if slot.get().same_content(&invoice) => {
                        report.duplicates.push(Duplicate {
                            first_line: slot.get().source_line,
                            duplicate_line: line,
                        });
                        report.unchanged += 1;
                    }
                    Entry::Occupied(_) => report.rejected.push(Rejection {
                        line,
                        reason: RowError::Conflict,
                    }),
                },
            }
        }
        Ok(report)
    }

    /// Documentos guardados, ordenados por clave.
    pub fn documents(&self) -> impl Iterator<Item = &OdooInvoice> {
        self.documents.values()
    }

    /// Suma de importes en céntimos por sentido, tipo y moneda. Nunca mezcla monedas ni
    /// anulaciones con facturas: cada grupo se suma aparte.
    pub fn totals(&self) -> Result<BTreeMap<(Direction, DocumentKind, String), i64>, ImportError> {
        let mut totals = BTreeMap::new();
        for doc in self.documents.values() {
            let slot = totals
                .entry((doc.direction, doc.kind, doc.currency.clone()))
                .or_insert(0_i64);
            *slot = slot
                .checked_add(doc.total_cents)
                .ok_or(ImportError::Overflow)?;
        }
        Ok(totals)
    }
}

const REFERENCE_ALIASES: &[&str] = &[
    "referencia",
    "número",
    "numero",
    "reference",
    "number",
    "name",
];

/// Posiciones de las columnas que se leen, según la cabecera.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Columns {
    reference: usize,
    company: usize,
    move_type: usize,
    currency: usize,
    total: usize,
    state: Option<usize>,
    width: usize,
}

impl Columns {
    fn from_header(header: &[String]) -> Result<Self, ImportError> {
        let find = |aliases: &[&str]| {
            header.iter().position(|h| {
                let name = normalize_header(h);
                aliases.contains(&name.as_str())
            })
        };
        let mut missing: Vec<&'static str> = Vec::new();
        let mut need = |label: &'static str, aliases: &[&str]| match find(aliases) {
            Some(index) => index,
            None => {
                missing.push(label);
                0
            }
        };
        let reference = need("referencia", REFERENCE_ALIASES);
        let company = need(
            "sociedad",
            &["sociedad", "compañía", "compañia", "compania", "company"],
        );
        let move_type = need("tipo", &["tipo", "tipo_de_documento", "move_type", "type"]);
        let currency = need("moneda", &["moneda", "currency", "currency_id"]);
        let total = need(
            "importe total",
            &[
                "total",
                "importe_total",
                "amount_total",
                "total_con_impuestos",
            ],
        );
        let state = find(&["estado", "state", "status"]);
        if !missing.is_empty() {
            return Err(ImportError::MissingColumns(missing.join(", ")));
        }
        Ok(Self {
            reference,
            company,
            move_type,
            currency,
            total,
            state,
            width: header.len(),
        })
    }
}

fn normalize_header(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('\u{feff}')
        .to_lowercase()
        .replace([' ', '-'], "_")
}

fn parse_row(
    database: &str,
    line: usize,
    fields: &[String],
    columns: &Columns,
) -> Result<OdooInvoice, RowError> {
    if fields.len() != columns.width {
        return Err(RowError::ColumnCount {
            expected: columns.width,
            found: fields.len(),
        });
    }
    let field = |index: usize| fields.get(index).map_or("", |value| value.trim());

    let reference = non_empty(field(columns.reference), "la referencia")?;
    let company = non_empty(field(columns.company), "la sociedad")?;
    let (direction, is_refund) = match field(columns.move_type).to_lowercase().as_str() {
        "out_invoice" => (Direction::Customer, false),
        "out_refund" => (Direction::Customer, true),
        "in_invoice" => (Direction::Supplier, false),
        "in_refund" => (Direction::Supplier, true),
        "" => return Err(RowError::Empty("el tipo")),
        _ => return Err(RowError::UnknownMoveType),
    };
    let currency = currency_code(field(columns.currency))?;
    let status = columns.state.map_or(DocumentStatus::PorVerificar, |index| {
        status_from(field(index))
    });
    let total_cents = parse_cents(field(columns.total))?;
    let kind = if status == DocumentStatus::Cancelled {
        DocumentKind::Cancelled
    } else if is_refund {
        DocumentKind::CreditNote
    } else {
        DocumentKind::Invoice
    };

    Ok(OdooInvoice {
        key: DocumentKey {
            database: database.to_owned(),
            company: company.to_owned(),
            reference: reference.to_owned(),
        },
        direction,
        kind,
        status,
        currency,
        total_cents,
        source_line: line,
    })
}

fn non_empty<'a>(value: &'a str, label: &'static str) -> Result<&'a str, RowError> {
    if value.is_empty() {
        Err(RowError::Empty(label))
    } else {
        Ok(value)
    }
}

fn currency_code(raw: &str) -> Result<String, RowError> {
    if raw.is_empty() {
        return Err(RowError::Empty("la moneda"));
    }
    if raw.len() == 3 && raw.bytes().all(|b| b.is_ascii_alphabetic()) {
        Ok(raw.to_ascii_uppercase())
    } else {
        Err(RowError::InvalidCurrency)
    }
}

fn status_from(raw: &str) -> DocumentStatus {
    match raw.to_lowercase().as_str() {
        "draft" | "borrador" => DocumentStatus::Draft,
        "posted" | "publicado" | "publicada" => DocumentStatus::Posted,
        "cancel" | "cancelled" | "cancelado" | "cancelada" | "anulado" | "anulada" => {
            DocumentStatus::Cancelled
        }
        _ => DocumentStatus::PorVerificar,
    }
}

/// Convierte un importe textual en céntimos exactos. Nunca redondea: si sobran decimales,
/// rechaza.
fn parse_cents(raw: &str) -> Result<i64, RowError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(RowError::Empty("el importe total"));
    }
    let (negative, body) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    // El último separador es el decimal si hay dos clases; con una sola clase, un único
    // separador es decimal y varios son de miles.
    let decimal = match (body.rfind(','), body.rfind('.')) {
        (None, None) => None,
        (Some(c), None) => (body.matches(',').count() == 1).then_some((c, ',')),
        (None, Some(d)) => (body.matches('.').count() == 1).then_some((d, '.')),
        (Some(c), Some(d)) => Some(if c > d { (c, ',') } else { (d, '.') }),
    };
    let (int_raw, frac) = match decimal {
        Some((pos, _)) => (&body[..pos], &body[pos + 1..]),
        None => (body, ""),
    };

    let groups: Vec<&str> = int_raw.split([',', '.']).collect();
    let well_grouped = groups.iter().enumerate().all(|(i, group)| {
        if i == 0 {
            (1..=3).contains(&group.len())
        } else {
            group.len() == 3
        }
    });
    if groups.len() > 1 && !well_grouped {
        return Err(RowError::InvalidAmount);
    }
    let whole_digits = groups.concat();
    if whole_digits.is_empty()
        || !whole_digits.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(RowError::InvalidAmount);
    }
    if frac.len() > 2 {
        return Err(RowError::TooManyDecimals);
    }

    let mut padded = frac.to_owned();
    while padded.len() < 2 {
        padded.push('0');
    }
    let whole: i64 = whole_digits.parse().map_err(|_| RowError::InvalidAmount)?;
    let fraction: i64 = padded.parse().map_err(|_| RowError::InvalidAmount)?;
    let cents = whole
        .checked_mul(100)
        .and_then(|value| value.checked_add(fraction))
        .ok_or(RowError::InvalidAmount)?;
    Ok(if negative { -cents } else { cents })
}

fn detect_delimiter(text: &str) -> char {
    let header = text.lines().next().unwrap_or("");
    if header.matches(';').count() > header.matches(',').count() {
        ';'
    } else {
        ','
    }
}

/// Parte el CSV en registros con campos entrecomillados (pueden contener saltos de línea).
/// Devuelve el número de registro de cada fila no vacía.
fn split_records(text: &str, delimiter: char) -> Vec<(usize, Vec<String>)> {
    fn end_record(
        out: &mut Vec<(usize, Vec<String>)>,
        record: &mut Vec<String>,
        field: &mut String,
        count: &mut usize,
    ) {
        record.push(std::mem::take(field));
        *count += 1;
        let fields = std::mem::take(record);
        if fields.iter().any(|value| !value.trim().is_empty()) {
            out.push((*count, fields));
        }
    }

    let mut out = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut count = 0_usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => in_quotes = false,
                _ => field.push(c),
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == delimiter {
            record.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            end_record(&mut out, &mut record, &mut field, &mut count);
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !record.is_empty() {
        end_record(&mut out, &mut record, &mut field, &mut count);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Número,Sociedad,Tipo,Estado,Moneda,Importe total";

    /// Datos sintéticos: cabecera y filas separadas por saltos de línea.
    fn csv(rows: &[&str]) -> String {
        let mut out = String::from(HEADER);
        for row in rows {
            out.push('\n');
            out.push_str(row);
        }
        out
    }

    #[test]
    fn misma_referencia_en_otra_sociedad_no_se_mezcla() {
        let mut import = OdooInvoiceImport::default();
        let report = import
            .import_csv(
                "bd-prueba",
                &csv(&[
                    "F/001,Sociedad A,out_invoice,posted,EUR,100.00",
                    "F/001,Sociedad B,out_invoice,posted,EUR,250.00",
                ]),
            )
            .expect("cabecera válida");

        assert_eq!(report.inserted, 2);
        assert!(report.rejected.is_empty());
        let companies: Vec<&str> = import.documents().map(|d| d.key().company()).collect();
        assert_eq!(companies, ["Sociedad A", "Sociedad B"]);
    }

    #[test]
    fn misma_referencia_en_otra_base_no_se_mezcla() {
        let mut import = OdooInvoiceImport::default();
        let rows = csv(&["F/001,Sociedad A,out_invoice,posted,EUR,100.00"]);
        import.import_csv("bd-uno", &rows).expect("cabecera válida");
        let report = import.import_csv("bd-dos", &rows).expect("cabecera válida");

        assert_eq!(report.inserted, 1);
        let databases: Vec<&str> = import.documents().map(|d| d.key().database()).collect();
        assert_eq!(databases, ["bd-dos", "bd-uno"]);
    }

    #[test]
    fn reimportar_no_duplica() {
        let mut import = OdooInvoiceImport::default();
        let rows = csv(&[
            "F/001,Sociedad A,out_invoice,posted,EUR,100.00",
            "R/001,Sociedad A,out_refund,posted,EUR,20.00",
        ]);
        let first = import.import_csv("bd-uno", &rows).expect("cabecera válida");
        let second = import.import_csv("bd-uno", &rows).expect("cabecera válida");

        assert_eq!(first.inserted, 2);
        assert_eq!((second.inserted, second.unchanged), (0, 2));
        assert_eq!(import.documents().count(), 2);
    }

    #[test]
    fn cambio_con_la_misma_clave_es_conflicto_y_no_sobrescribe() {
        let mut import = OdooInvoiceImport::default();
        import
            .import_csv(
                "bd-uno",
                &csv(&["F/001,Sociedad A,out_invoice,posted,EUR,100.00"]),
            )
            .expect("cabecera válida");
        let report = import
            .import_csv(
                "bd-uno",
                &csv(&["F/001,Sociedad A,out_invoice,posted,EUR,120.00"]),
            )
            .expect("cabecera válida");

        assert_eq!(
            report.rejected,
            vec![Rejection {
                line: 2,
                reason: RowError::Conflict
            }]
        );
        let stored = import.documents().next().expect("un documento");
        assert_eq!(stored.total_cents(), 10_000);
    }

    #[test]
    fn anulaciones_y_abonos_se_separan_sin_restarse() {
        let mut import = OdooInvoiceImport::default();
        import
            .import_csv(
                "bd-uno",
                &csv(&[
                    "F/001,Sociedad A,out_invoice,posted,EUR,100.00",
                    "R/001,Sociedad A,out_refund,posted,EUR,30.00",
                    "F/002,Sociedad A,out_invoice,cancel,EUR,50.00",
                ]),
            )
            .expect("cabecera válida");

        let totals = import.totals().expect("sin desbordamiento");
        let key = |kind| (Direction::Customer, kind, "EUR".to_owned());
        assert_eq!(totals.get(&key(DocumentKind::Invoice)), Some(&10_000));
        assert_eq!(totals.get(&key(DocumentKind::CreditNote)), Some(&3_000));
        assert_eq!(totals.get(&key(DocumentKind::Cancelled)), Some(&5_000));
    }

    #[test]
    fn monedas_distintas_no_se_mezclan() {
        let mut import = OdooInvoiceImport::default();
        import
            .import_csv(
                "bd-uno",
                &csv(&[
                    "F/001,Sociedad A,out_invoice,posted,EUR,10.00",
                    "F/002,Sociedad A,out_invoice,posted,USD,10.00",
                ]),
            )
            .expect("cabecera válida");

        let totals = import.totals().expect("sin desbordamiento");
        assert_eq!(totals.len(), 2);
        assert_eq!(
            totals.get(&(Direction::Customer, DocumentKind::Invoice, "USD".to_owned())),
            Some(&1_000)
        );
    }

    #[test]
    fn importes_en_centimos_sin_redondeo() {
        assert_eq!(parse_cents("1.234,56"), Ok(123_456));
        assert_eq!(parse_cents("1234.5"), Ok(123_450));
        assert_eq!(parse_cents("1,234.50"), Ok(123_450));
        assert_eq!(parse_cents("1,234,567"), Ok(123_456_700));
        assert_eq!(parse_cents("-3,10"), Ok(-310));
        assert_eq!(parse_cents("0,99"), Ok(99));
        assert_eq!(parse_cents("1.234"), Err(RowError::TooManyDecimals));
        assert_eq!(parse_cents("12,345"), Err(RowError::TooManyDecimals));
        assert_eq!(parse_cents("1,2,3"), Err(RowError::InvalidAmount));
        assert_eq!(parse_cents("abc"), Err(RowError::InvalidAmount));
        assert_eq!(parse_cents(""), Err(RowError::Empty("el importe total")));
    }

    #[test]
    fn columnas_en_cualquier_orden_con_punto_y_coma_y_decimal_con_coma() {
        let mut import = OdooInvoiceImport::default();
        let text = "Importe total;Moneda;Tipo;Sociedad;Número;Estado\n\
                    \"1.234,56\";eur;out_invoice;\"Sociedad A\";F/010;posted\n";
        let report = import.import_csv("bd-uno", text).expect("cabecera válida");

        assert_eq!(report.inserted, 1);
        let doc = import.documents().next().expect("un documento");
        assert_eq!(doc.total_cents(), 123_456);
        assert_eq!(doc.currency(), "EUR");
        assert_eq!(doc.key().reference(), "F/010");
        assert_eq!(doc.source_line(), 2);
    }

    #[test]
    fn estado_ausente_o_vacio_queda_por_verificar() {
        let mut import = OdooInvoiceImport::default();
        let report = import
            .import_csv(
                "bd-uno",
                "Número,Sociedad,Tipo,Moneda,Importe total\n\
                 F/001,Sociedad A,in_invoice,EUR,10.00\n",
            )
            .expect("cabecera válida");
        assert_eq!(report.inserted, 1);
        assert_eq!(
            import.documents().next().map(OdooInvoice::status),
            Some(DocumentStatus::PorVerificar)
        );

        let mut with_state = OdooInvoiceImport::default();
        with_state
            .import_csv("bd-uno", &csv(&["F/002,Sociedad A,in_invoice,,EUR,10.00"]))
            .expect("cabecera válida");
        assert_eq!(
            with_state.documents().next().map(OdooInvoice::status),
            Some(DocumentStatus::PorVerificar)
        );
    }

    #[test]
    fn filas_invalidas_se_rechazan_con_su_numero_sin_datos_identificativos() {
        let mut import = OdooInvoiceImport::default();
        let report = import
            .import_csv(
                "bd-uno",
                &csv(&[
                    "F/001,Sociedad A,out_invoice,posted,EUR,1.234",
                    "F/002,Sociedad A,sin_tipo,posted,EUR,1.00",
                    "F/003,Sociedad A,out_invoice,posted,EUR",
                    "F/004,Sociedad A,out_invoice,posted,EU1,1.00",
                    "F/005,Sociedad A,out_invoice,posted,EUR,1.00",
                ]),
            )
            .expect("cabecera válida");

        let lines: Vec<usize> = report.rejected.iter().map(|r| r.line).collect();
        assert_eq!(lines, [2, 3, 4, 5]);
        assert_eq!(report.inserted, 1);

        let shown = report.to_string();
        assert!(shown.contains("Fila 2: importe con más de dos decimales"));
        assert!(shown.contains("Fila 5: moneda no válida"));
        assert!(!shown.contains("F/00"));
        assert!(!shown.contains("Sociedad A"));
        assert!(!shown.contains("bd-uno"));
    }

    #[test]
    fn depuracion_del_documento_no_muestra_la_referencia() {
        let mut import = OdooInvoiceImport::default();
        import
            .import_csv(
                "bd-uno",
                &csv(&["F/777,Sociedad A,out_invoice,posted,EUR,1.00"]),
            )
            .expect("cabecera válida");
        let debug = format!("{:?}", import.documents().next().expect("un documento"));
        assert!(!debug.contains("F/777"));
        assert!(!debug.contains("Sociedad A"));
    }

    #[test]
    fn cabecera_incompleta_o_base_vacia_fallan() {
        let mut import = OdooInvoiceImport::default();
        assert_eq!(
            import.import_csv("bd-uno", "Número,Sociedad\nF/1,A\n"),
            Err(ImportError::MissingColumns(
                "tipo, moneda, importe total".to_owned()
            ))
        );
        assert_eq!(
            import.import_csv("  ", &csv(&[])),
            Err(ImportError::EmptyDatabase)
        );
        assert_eq!(import.import_csv("bd-uno", ""), Err(ImportError::NoHeader));
    }
}
