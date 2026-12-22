//! Importación local de un listado de facturas de Holded con líneas.
//!
//! Solo lee un CSV ya descargado y lo normaliza en memoria. **No** hay red, ni cuentas,
//! ni API, ni escritura en ninguna contabilidad. Los datos de las pruebas son sintéticos.
//!
//! **Consulta directa a Holded: no comprobada.** Este módulo no llama a la API de Holded
//! y los nombres de columna son alias razonables, no un formato confirmado contra una
//! exportación real. Antes de usarlo con datos reales, hay que contrastarlo con un listado
//! descargado de la propia cuenta.
//!
//! # Reglas
//!
//! - Cada fila del listado es una línea de factura. Las líneas se agrupan por ejercicio,
//!   serie y número: una factura con tres líneas sale como una sola [`Invoice`].
//! - El total, el cobro y el estado son de cabecera: el listado los repite en cada línea,
//!   pero se cuentan una sola vez. Si cambian entre líneas de la misma factura, la factura
//!   no se importa.
//! - La base y el IVA de cada línea son opcionales. Si todas las líneas los traen, se suman
//!   y se comprueba que base más IVA cuadra con el total de origen; si no cuadra, se avisa
//!   y la factura se importa igualmente, con el aviso.
//! - Los importes son céntimos enteros (`i64`). No se redondea nada: un importe con más de
//!   dos decimales se rechaza.
//! - Un registro con error no deja importar a medias su factura: un total parcial sería
//!   falso. Las demás líneas de esa factura quedan señaladas como no importadas.
//! - Las columnas se localizan por nombre, en cualquier orden. Las que no se reconocen se
//!   listan en [`Export::unrecognized_columns`] antes de incorporar nada.
//! - Un estado de cobro ausente es [`PaymentStatus::ToVerify`] («por verificar»).
//! - La salida no lleva nombres, NIF ni direcciones: solo cifras, identificadores, estado
//!   y las filas de origen. Las incidencias no copian valores del fichero.
//! - [`Ledger::ingest`] es idempotente: la misma factura no se duplica. Una clave repetida
//!   con distinto contenido se señala como conflicto y no sobrescribe.
//!
//! Formato aceptado: separador `;` o `,` (lo decide la cabecera), comillas dobles con
//! escape `""` (solo al inicio de un campo; si aparecen en otro sitio, el listado entero se
//! rechaza), decimal con coma (`1.234,56`) o con punto (`121.00`), puntos de miles solo en
//! grupos de tres, el euro solo al final (`12,00 €`), BOM y saltos CRLF.

use std::collections::btree_map::Entry;
use std::{collections::BTreeMap, fmt};

const AMOUNT_REASON: &str = "importe no válido o con más de dos decimales";
const NOT_IMPORTED: &str = "factura no importada: otra línea de la misma factura tiene errores";
const HEADER_CHANGED: &str =
    "la cabecera de la factura (total, cobro o estado) cambia entre líneas; no se importa";
const LINES_DO_NOT_ADD_UP: &str = "la suma de las líneas no cuadra con el total de la factura";

/// Error que impide leer el listado entero. Las filas sueltas no lo provocan: se señalan
/// como [`Issue`].
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum ImportError {
    #[error("el listado está vacío")]
    Empty,
    #[error("hay comillas sin cerrar a partir de la línea {line}")]
    UnclosedQuote { line: usize },
    #[error("hay comillas fuera del inicio de un campo en la línea {line}")]
    StrayQuote { line: usize },
    #[error("falta la columna obligatoria «{0}»")]
    MissingColumn(&'static str),
    #[error("la columna «{0}» aparece más de una vez")]
    DuplicateColumn(String),
}

/// Estado de cobro de una factura. Sin dato en el fichero, es `ToVerify`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaymentStatus {
    Paid,
    Partial,
    Pending,
    ToVerify,
}

impl PaymentStatus {
    /// Texto para mostrar al usuario.
    pub fn as_text(self) -> &'static str {
        match self {
            Self::Paid => "cobrada",
            Self::Partial => "parcial",
            Self::Pending => "pendiente",
            Self::ToVerify => "por verificar",
        }
    }
}

/// Identidad de una factura: ejercicio, serie y número, como campos separados.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct Key {
    pub year: u16,
    pub series: String,
    pub number: String,
}
impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Key")
            .field("year", &self.year)
            .field("series", &"[redacted]")
            .field("number", &"[redacted]")
            .finish()
    }
}

/// Una factura agrupada a partir de sus líneas. Los importes van en céntimos enteros.
#[derive(Clone, Eq, PartialEq)]
pub struct Invoice {
    pub key: Key,
    /// Cuántas filas del listado forman la factura.
    pub line_count: usize,
    /// Fila de origen de cada línea (la cabecera es la fila 1).
    pub source_rows: Vec<usize>,
    /// Suma de las bases de línea, si todas las líneas traen base.
    pub base_cents: Option<i64>,
    /// Suma de las cuotas de IVA de línea, si todas las líneas traen cuota.
    pub vat_cents: Option<i64>,
    /// Total de la factura, leído una vez de la cabecera. Nunca es la suma de las líneas.
    pub total_cents: i64,
    pub collected_cents: i64,
    pub balance_cents: i64,
    pub status: PaymentStatus,
}
impl fmt::Debug for Invoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invoice")
            .field("key", &"[redacted]")
            .field("line_count", &self.line_count)
            .field("source_rows", &"[redacted]")
            .field("base_cents", &"[redacted]")
            .field("vat_cents", &"[redacted]")
            .field("total_cents", &"[redacted]")
            .field("collected_cents", &"[redacted]")
            .field("balance_cents", &"[redacted]")
            .field("status", &self.status)
            .finish()
    }
}

impl Invoice {
    /// Compara el contenido sin contar las filas de origen ni el número de líneas: la misma
    /// factura puede venir de dos listados con las líneas en otro orden.
    fn same_content(&self, other: &Invoice) -> bool {
        self.base_cents == other.base_cents
            && self.vat_cents == other.vat_cents
            && self.total_cents == other.total_cents
            && self.collected_cents == other.collected_cents
            && self.balance_cents == other.balance_cents
            && self.status == other.status
    }
}

/// Algo que no se ha podido importar o que conviene revisar. No contiene valores del
/// fichero, solo el motivo y la fila.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Issue {
    pub source_row: usize,
    pub reason: &'static str,
}

/// Resultado de leer un listado, antes de incorporarlo a un [`Ledger`].
#[derive(Eq, PartialEq)]
pub struct Export {
    /// Cabeceras que no se reconocen. Se muestran antes de importar.
    pub unrecognized_columns: Vec<String>,
    pub invoices: Vec<Invoice>,
    pub issues: Vec<Issue>,
}
impl fmt::Debug for Export {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Export")
            .field("unrecognized_columns", &"[redacted]")
            .field("invoices", &"[redacted]")
            .field("issues", &self.issues.len())
            .finish()
    }
}

/// Resultado de incorporar un listado a un libro.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Summary {
    pub added: usize,
    pub duplicates: usize,
    /// Claves ya presentes con otro contenido. No se sobrescriben.
    pub conflicts: Vec<Key>,
}

/// Facturas ya importadas, indexadas por [`Key`].
#[derive(Debug, Default)]
pub struct Ledger {
    invoices: BTreeMap<Key, Invoice>,
}

impl Ledger {
    /// Incorpora las facturas de un listado. Las que ya están con el mismo contenido cuentan
    /// como duplicadas; con otro contenido, como conflicto.
    pub fn ingest(&mut self, export: Export) -> Summary {
        let mut summary = Summary::default();
        for invoice in export.invoices {
            match self.invoices.entry(invoice.key.clone()) {
                Entry::Vacant(vacant) => {
                    vacant.insert(invoice);
                    summary.added += 1;
                }
                Entry::Occupied(existing) => {
                    if existing.get().same_content(&invoice) {
                        summary.duplicates += 1;
                    } else {
                        summary.conflicts.push(existing.key().clone());
                    }
                }
            }
        }
        summary
    }

    pub fn invoices(&self) -> impl Iterator<Item = &Invoice> {
        self.invoices.values()
    }
}

/// Lee un listado CSV de facturas de Holded con líneas y lo normaliza.
pub fn read_export(text: &str) -> Result<Export, ImportError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let sep = separator(text.lines().next().unwrap_or(""));
    let mut records = split_records(text, sep)?.into_iter();
    let (_, header) = records.next().ok_or(ImportError::Empty)?;

    let mut indexes: BTreeMap<Field, usize> = BTreeMap::new();
    let mut unrecognized_columns = Vec::new();
    for (index, name) in header.iter().enumerate() {
        match field_for(&normalize_header(name)) {
            Some(field) => {
                if indexes.insert(field, index).is_some() {
                    return Err(ImportError::DuplicateColumn(name.trim().to_string()));
                }
            }
            None => {
                if !name.trim().is_empty() {
                    unrecognized_columns.push(name.trim().to_string());
                }
            }
        }
    }
    for (field, name) in [
        (Field::Number, "numero"),
        (Field::Year, "ejercicio"),
        (Field::Total, "total"),
    ] {
        if !indexes.contains_key(&field) {
            return Err(ImportError::MissingColumn(name));
        }
    }

    let mut groups: BTreeMap<Key, Group> = BTreeMap::new();
    let mut issues = Vec::new();
    for (line, row) in records {
        match line_from_row(line, &row, header.len(), &indexes) {
            Ok((key, parsed, notices)) => {
                issues.extend(notices.into_iter().map(|reason| Issue {
                    source_row: line,
                    reason,
                }));
                groups.entry(key).or_default().lines.push(parsed);
            }
            Err(Rejected { key, reason }) => {
                issues.push(Issue {
                    source_row: line,
                    reason,
                });
                if let Some(key) = key {
                    groups.entry(key).or_default().failed = true;
                }
            }
        }
    }

    let mut invoices = Vec::new();
    for (key, group) in groups {
        if group.failed {
            issues.extend(group.lines.iter().map(|line| Issue {
                source_row: line.source_row,
                reason: NOT_IMPORTED,
            }));
            continue;
        }
        let Some(first) = group.lines.first() else {
            continue;
        };
        let header = first.header;
        if group.lines.iter().any(|line| line.header != header) {
            issues.extend(group.lines.iter().map(|line| Issue {
                source_row: line.source_row,
                reason: HEADER_CHANGED,
            }));
            continue;
        }

        let base = sum_lines(group.lines.iter().map(|line| line.base_cents));
        let vat = sum_lines(group.lines.iter().map(|line| line.vat_cents));
        let sums_match = match (base, vat) {
            (Some(base), Some(vat)) => base.checked_add(vat) == Some(header.total_cents),
            _ => true,
        };
        if !sums_match {
            issues.push(Issue {
                source_row: first.source_row,
                reason: LINES_DO_NOT_ADD_UP,
            });
        }

        invoices.push(Invoice {
            key,
            line_count: group.lines.len(),
            source_rows: group.lines.iter().map(|line| line.source_row).collect(),
            base_cents: base,
            vat_cents: vat,
            total_cents: header.total_cents,
            collected_cents: header.collected_cents,
            balance_cents: header.balance_cents,
            status: header.status,
        });
    }

    Ok(Export {
        unrecognized_columns,
        invoices,
        issues,
    })
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Field {
    Number,
    Series,
    Year,
    Base,
    Vat,
    Total,
    Collected,
    Status,
}

fn field_for(name: &str) -> Option<Field> {
    Some(match name {
        "numero" | "num" | "numero_factura" | "n_factura" => Field::Number,
        "serie" => Field::Series,
        "ejercicio" | "ano" => Field::Year,
        "base" | "base_linea" | "base_imponible" => Field::Base,
        "iva" | "iva_linea" | "cuota_iva" => Field::Vat,
        "total" | "total_factura" | "importe_total" => Field::Total,
        "cobrado" | "importe_cobrado" => Field::Collected,
        "estado" | "estado_pago" | "estado_cobro" => Field::Status,
        _ => return None,
    })
}

/// Valores de cabecera de una factura. Se repiten en cada línea y deben coincidir.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Header {
    total_cents: i64,
    collected_cents: i64,
    balance_cents: i64,
    status: PaymentStatus,
}

/// Una fila del listado ya leída: una línea de factura.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Line {
    source_row: usize,
    base_cents: Option<i64>,
    vat_cents: Option<i64>,
    header: Header,
}

/// Líneas de una misma factura. `failed` se activa si alguna de sus filas tiene errores.
#[derive(Default)]
struct Group {
    lines: Vec<Line>,
    failed: bool,
}

/// Fila rechazada. Si se conoce la clave, la factura entera queda sin importar.
struct Rejected {
    key: Option<Key>,
    reason: &'static str,
}

/// Minúsculas, sin tildes ni eñe, espacios y guiones convertidos en guion bajo.
fn normalize_header(text: &str) -> String {
    text.trim()
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            ' ' | '-' => '_',
            other => other,
        })
        .collect()
}

/// El separador lo decide la cabecera: gana `;` salvo que haya más comas.
fn separator(header: &str) -> char {
    if header.matches(',').count() > header.matches(';').count() {
        ','
    } else {
        ';'
    }
}

/// Parte el texto en registros. Devuelve la línea donde empieza cada uno. Las líneas en
/// blanco se saltan; un campo entre comillas puede llevar separadores y saltos de línea.
fn split_records(text: &str, separator: char) -> Result<Vec<(usize, Vec<String>)>, ImportError> {
    let mut records = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    // Sin carácter consumido en el campo actual: aquí, y solo aquí, puede abrir comillas.
    let mut at_field_start = true;
    // Comilla de cierre ya vista en el campo actual: solo puede seguir separador o salto.
    let mut after_closing_quote = false;
    let mut has_content = false;
    let mut line = 1usize;
    let mut start = 1usize;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => {
                    in_quotes = false;
                    after_closing_quote = true;
                }
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if at_field_start => {
                in_quotes = true;
                at_field_start = false;
                has_content = true;
            }
            '"' => return Err(ImportError::StrayQuote { line }),
            _ if c == separator => {
                fields.push(std::mem::take(&mut field));
                has_content = true;
                at_field_start = true;
                after_closing_quote = false;
            }
            '\r' => {}
            '\n' => {
                if has_content || !field.is_empty() {
                    fields.push(std::mem::take(&mut field));
                    records.push((start, std::mem::take(&mut fields)));
                }
                line += 1;
                start = line;
                has_content = false;
                at_field_start = true;
                after_closing_quote = false;
            }
            _ if after_closing_quote => return Err(ImportError::StrayQuote { line }),
            _ => {
                field.push(c);
                has_content = true;
                at_field_start = false;
            }
        }
    }
    if in_quotes {
        return Err(ImportError::UnclosedQuote { line: start });
    }
    if has_content || !field.is_empty() {
        fields.push(field);
        records.push((start, fields));
    }
    Ok(records)
}

fn cell<'a>(row: &'a [String], indexes: &BTreeMap<Field, usize>, field: Field) -> &'a str {
    indexes
        .get(&field)
        .and_then(|&index| row.get(index))
        .map_or("", |value| value.trim())
}

/// Clave de la factura a la que pertenece la fila. Sin número o con ejercicio inválido, no
/// hay clave y la fila no se puede asociar a ninguna factura.
fn key_of(row: &[String], indexes: &BTreeMap<Field, usize>) -> Result<Key, &'static str> {
    let text = |field| cell(row, indexes, field);
    let number = text(Field::Number);
    if number.is_empty() {
        return Err("falta el número de factura");
    }
    let year = text(Field::Year)
        .parse::<u16>()
        .ok()
        .filter(|year| (1900..=2999).contains(year))
        .ok_or("el ejercicio no es un año válido")?;
    Ok(Key {
        year,
        series: text(Field::Series).to_string(),
        number: number.to_string(),
    })
}

/// Convierte una fila en línea de factura. Devuelve la clave, la línea y los avisos que no
/// impiden importarla, o el rechazo con la clave si se conoce.
fn line_from_row(
    line: usize,
    row: &[String],
    width: usize,
    indexes: &BTreeMap<Field, usize>,
) -> Result<(Key, Line, Vec<&'static str>), Rejected> {
    let key = key_of(row, indexes);
    if row.len() != width {
        return Err(Rejected {
            key: key.ok(),
            reason: "el número de campos no coincide con la cabecera",
        });
    }
    let key = key.map_err(|reason| Rejected { key: None, reason })?;
    let fail = |reason: &'static str| Rejected {
        key: Some(key.clone()),
        reason,
    };
    let text = |field| cell(row, indexes, field);
    let total = cents(text(Field::Total)).ok_or_else(|| fail(AMOUNT_REASON))?;
    let optional = |field| -> Result<Option<i64>, Rejected> {
        let value = text(field);
        if value.is_empty() {
            Ok(None)
        } else {
            cents(value).map(Some).ok_or_else(|| fail(AMOUNT_REASON))
        }
    };
    let base = optional(Field::Base)?;
    let vat = optional(Field::Vat)?;

    let mut notices = Vec::new();
    let status = match text(Field::Status).to_lowercase().as_str() {
        "cobrada" | "cobrado" | "pagada" | "pagado" => PaymentStatus::Paid,
        "parcial" | "parcialmente_cobrada" => PaymentStatus::Partial,
        "pendiente" | "impagada" | "impagado" => PaymentStatus::Pending,
        "" => PaymentStatus::ToVerify,
        _ => {
            notices.push("estado de pago no reconocido; queda por verificar");
            PaymentStatus::ToVerify
        }
    };
    // Sin columna de cobro: una factura marcada como cobrada está cubierta entera.
    let collected = optional(Field::Collected)?.unwrap_or(if status == PaymentStatus::Paid {
        total
    } else {
        0
    });
    let balance = total
        .checked_sub(collected)
        .ok_or_else(|| fail("el saldo no cabe en céntimos"))?;

    let parsed = Line {
        source_row: line,
        base_cents: base,
        vat_cents: vat,
        header: Header {
            total_cents: total,
            collected_cents: collected,
            balance_cents: balance,
            status,
        },
    };
    Ok((key, parsed, notices))
}

/// Suma los importes de las líneas. Solo hay suma si todas las líneas traen el importe; un
/// desbordamiento también deja la suma sin calcular.
fn sum_lines(mut values: impl Iterator<Item = Option<i64>>) -> Option<i64> {
    values.try_fold(0i64, |sum, value| sum.checked_add(value?))
}

/// Importe en céntimos. Acepta `1.234,56`, `0,5`, `121.00`, `-12,3` y `12,00 €`; con coma,
/// el punto separa miles y solo en grupos de tres cifras. Más de dos decimales se rechaza:
/// nunca se redondea. El símbolo del euro solo puede ir al final, y no hay espacios dentro
/// del número: cualquier otra forma se rechaza en vez de reinterpretarse.
fn cents(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    let body = trimmed.strip_suffix('€').map_or(trimmed, str::trim_end);
    let (sign, rest) = match body.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, body),
    };
    if rest.chars().any(|c| c.is_whitespace() || c == '€') {
        return None;
    }
    let normalized = match rest.split_once(',') {
        Some((whole, decimals)) => {
            if decimals.contains(',') || decimals.contains('.') || !has_thousands_grouping(whole) {
                return None;
            }
            format!("{}.{}", whole.replace('.', ""), decimals)
        }
        None => rest.to_string(),
    };
    let (whole, fraction) = normalized
        .split_once('.')
        .unwrap_or((normalized.as_str(), ""));
    // Un separador decimal sin dígitos detrás («1,» o «1.») es incompleto: no se completa en 0.
    let has_decimal_separator = rest.contains(',') || rest.contains('.');
    if fraction.len() > 2
        || (has_decimal_separator && fraction.is_empty())
        || (whole.is_empty() && fraction.is_empty())
        || !whole.chars().all(|c| c.is_ascii_digit())
        || !fraction.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let units: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let cents: i64 = format!("{fraction:0<2}").parse().ok()?;
    units
        .checked_mul(100)?
        .checked_add(cents)?
        .checked_mul(sign)
}

/// La parte entera con puntos de miles: el primer grupo de 1 a 3 cifras y los demás de
/// exactamente 3. Sin puntos, o vacía, no hay nada que agrupar.
fn has_thousands_grouping(whole: &str) -> bool {
    if !whole.contains('.') {
        return true;
    }
    let mut groups = whole.split('.');
    let first = groups.next().unwrap_or("");
    let first_ok = (1..=3).contains(&first.len()) && first.chars().all(|c| c.is_ascii_digit());
    first_ok && groups.all(|group| group.len() == 3 && group.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_invoice_identity_and_amounts() {
        let invoice = Invoice {
            key: Key {
                year: 2026,
                series: "series-sentinel".into(),
                number: "number-sentinel".into(),
            },
            line_count: 1,
            source_rows: vec![2],
            base_cents: Some(100),
            vat_cents: Some(21),
            total_cents: 121,
            collected_cents: 0,
            balance_cents: 121,
            status: PaymentStatus::Pending,
        };
        let dump = format!(
            "{invoice:?} {:?}",
            Export {
                unrecognized_columns: vec!["column-sentinel".into()],
                invoices: vec![invoice.clone()],
                issues: vec![]
            }
        );
        for sentinel in [
            "series-sentinel",
            "number-sentinel",
            "column-sentinel",
            "121",
            "100",
        ] {
            assert!(!dump.contains(sentinel), "leaked {sentinel}: {dump}");
        }
    }

    fn read(text: &str) -> Export {
        read_export(text).expect("listado de prueba válido")
    }

    #[test]
    fn three_lines_make_one_invoice_and_the_total_is_counted_once() {
        let export = read(
            "Número;Serie;Ejercicio;Base;IVA;Total;Cobrado;Estado\n\
             1;A;2026;50,00;10,50;121,00;121,00;cobrada\n\
             1;A;2026;30,00;6,30;121,00;121,00;cobrada\n\
             1;A;2026;20,00;4,20;121,00;121,00;cobrada\n",
        );
        assert!(export.issues.is_empty());
        assert_eq!(export.invoices.len(), 1);
        let invoice = &export.invoices[0];
        assert_eq!(invoice.line_count, 3);
        assert_eq!(invoice.source_rows, vec![2, 3, 4]);
        assert_eq!(invoice.base_cents, Some(10_000));
        assert_eq!(invoice.vat_cents, Some(2_100));
        assert_eq!(
            invoice.total_cents, 12_100,
            "la cabecera no se suma tres veces"
        );
        assert_eq!(invoice.balance_cents, 0);
        assert_eq!(invoice.status, PaymentStatus::Paid);
        assert_eq!(invoice.key.number, "1");
        assert_eq!(invoice.key.series, "A");
        assert_eq!(invoice.key.year, 2026);
    }

    #[test]
    fn line_sum_that_does_not_match_the_total_is_flagged_and_kept() {
        let export = read(
            "Número;Serie;Ejercicio;Base;IVA;Total\n\
             1;A;2026;50,00;10,50;121,00\n\
             1;A;2026;30,00;6,30;121,00\n\
             1;A;2026;19,00;4,20;121,00\n",
        );
        assert_eq!(export.invoices.len(), 1);
        assert_eq!(export.invoices[0].total_cents, 12_100);
        assert_eq!(export.issues.len(), 1);
        assert_eq!(export.issues[0].source_row, 2);
        assert!(export.issues[0].reason.contains("cuadra"));
    }

    #[test]
    fn header_that_changes_between_lines_is_not_imported() {
        let export = read(
            "Número;Serie;Ejercicio;Total;Estado\n\
             1;A;2026;121,00;cobrada\n\
             1;A;2026;120,00;cobrada\n",
        );
        assert!(export.invoices.is_empty());
        let rows: Vec<usize> = export.issues.iter().map(|issue| issue.source_row).collect();
        assert_eq!(rows, vec![2, 3]);
        assert!(
            export
                .issues
                .iter()
                .all(|issue| issue.reason == HEADER_CHANGED)
        );
    }

    #[test]
    fn a_broken_line_holds_back_its_whole_invoice_but_not_the_others() {
        let export = read(
            "Número;Serie;Ejercicio;Total\n\
             1;A;2026;10,00\n\
             1;A;2026;1,234\n\
             2;A;2026;5,00\n",
        );
        assert_eq!(export.invoices.len(), 1);
        assert_eq!(export.invoices[0].key.number, "2");
        let broken = export
            .issues
            .iter()
            .find(|issue| issue.source_row == 3)
            .expect("la línea rota queda señalada");
        assert_eq!(broken.reason, AMOUNT_REASON);
        let held = export
            .issues
            .iter()
            .find(|issue| issue.source_row == 2)
            .expect("la otra línea de la factura queda señalada");
        assert_eq!(held.reason, NOT_IMPORTED);
    }

    #[test]
    fn decimal_comma_becomes_cents_without_rounding() {
        assert_eq!(cents("1.234,56"), Some(123_456));
        assert_eq!(cents("0,5"), Some(50));
        assert_eq!(cents("-12,3"), Some(-1_230));
        assert_eq!(cents("12,00 €"), Some(1_200));
        assert_eq!(cents("121.00"), Some(12_100));
        assert_eq!(cents("1,234"), None, "tres decimales se rechazan");
        assert_eq!(cents("1.234"), None, "tres decimales se rechazan");
        assert_eq!(cents(""), None);
        assert_eq!(cents("1,2,3"), None);
        assert_eq!(cents("12,00€"), Some(1_200), "el euro al final sin espacio");
        assert_eq!(cents("1.234.567,89"), Some(123_456_789));
        assert_eq!(cents("-1.234,5"), Some(-123_450));
    }

    #[test]
    fn malformed_amounts_are_rejected_not_reinterpreted() {
        assert_eq!(cents("1€2,00"), None, "el euro entre cifras");
        assert_eq!(cents("€12,00"), None, "el euro al principio");
        assert_eq!(cents("12.34,56"), None, "grupo de miles de dos cifras");
        assert_eq!(cents("1.2345,00"), None, "grupo de miles de cuatro cifras");
        assert_eq!(cents(".234,56"), None, "punto inicial");
        assert_eq!(cents("1 234,56"), None, "espacio dentro del número");
        assert_eq!(cents("1,234.00"), None, "punto decimal tras la coma");
        assert_eq!(cents("1,"), None, "coma decimal sin dígitos");
        assert_eq!(cents("1."), None, "punto decimal sin dígitos");
        assert_eq!(cents("1.234,"), None, "coma decimal sin dígitos tras miles");
        assert_eq!(cents("-1,"), None, "coma decimal sin dígitos con signo");
    }

    #[test]
    fn complete_or_integer_amounts_keep_working() {
        assert_eq!(cents("1,0"), Some(100));
        assert_eq!(cents("1.00"), Some(100));
        assert_eq!(cents("1"), Some(100));
        assert_eq!(
            cents("1.234"),
            None,
            "sin coma, el punto es decimal de tres cifras"
        );
    }

    #[test]
    fn a_malformed_amount_does_not_import_its_invoice() {
        for amount in ["1€2,00", "12.34,56", "€12,00", "1,", "1."] {
            let text = format!("Número;Serie;Ejercicio;Total\n1;A;2026;{amount}\n");
            let export = read(&text);
            assert!(export.invoices.is_empty(), "{amount} no debe importarse");
            assert_eq!(export.issues.len(), 1);
            assert_eq!(export.issues[0].reason, AMOUNT_REASON);
        }
    }

    #[test]
    fn quotes_outside_the_start_of_a_field_are_an_error() {
        let stray = read_export("Número;Serie;Ejercicio;Total\n1;A;2026;1\"0,00\"\n");
        assert_eq!(stray, Err(ImportError::StrayQuote { line: 2 }));

        let after_close = read_export("Número;Serie;Ejercicio;Total\n\"1\"0;A;2026;10,00\n");
        assert_eq!(after_close, Err(ImportError::StrayQuote { line: 2 }));
    }

    #[test]
    fn valid_quoting_still_imports() {
        let export = read(
            "Número;Serie;Ejercicio;Total\r\n\
             \"1\";\"A\";2026;\"10,00\"\r\n\
             \"\"\"x\"\"\";B;2026;5,00\r\n",
        );
        assert_eq!(export.invoices.len(), 2);
        assert_eq!(export.invoices[0].key.number, "1");
        assert_eq!(export.invoices[0].total_cents, 1_000);
        assert_eq!(export.invoices[1].key.number, "\"x\"");
    }

    #[test]
    fn reordered_columns_give_the_same_key_and_amounts() {
        let export = read(
            "Estado;Total;Ejercicio;Número;Serie\n\
             cobrada;121,00;2026;7;B\n",
        );
        let invoice = &export.invoices[0];
        assert_eq!(invoice.key.number, "7");
        assert_eq!(invoice.key.series, "B");
        assert_eq!(invoice.key.year, 2026);
        assert_eq!(invoice.total_cents, 12_100);
        assert_eq!(invoice.status, PaymentStatus::Paid);
        assert_eq!(invoice.balance_cents, 0);
    }

    #[test]
    fn importing_the_same_listing_twice_does_not_duplicate() {
        let text = "Número;Serie;Ejercicio;Total\n\
                    1;A;2026;10,00\n\
                    1;A;2026;10,00\n\
                    2;A;2026;20,00\n";
        let mut ledger = Ledger::default();
        let first = ledger.ingest(read(text));
        assert_eq!(first.added, 2);

        let second = ledger.ingest(read(text));
        assert_eq!(second.added, 0);
        assert_eq!(second.duplicates, 2);
        assert!(second.conflicts.is_empty());
        assert_eq!(ledger.invoices().count(), 2);
    }

    #[test]
    fn same_key_with_other_content_is_a_conflict_and_is_not_overwritten() {
        let mut ledger = Ledger::default();
        ledger.ingest(read("Número;Serie;Ejercicio;Total\n1;A;2026;121,00\n"));

        let summary = ledger.ingest(read("Número;Serie;Ejercicio;Total\n1;A;2026;999,00\n"));
        assert_eq!(summary.added, 0);
        assert_eq!(summary.duplicates, 0);
        assert_eq!(summary.conflicts.len(), 1);
        let stored = ledger.invoices().next().expect("factura guardada");
        assert_eq!(stored.total_cents, 12_100);
    }

    #[test]
    fn unrecognized_columns_are_reported_and_not_stored() {
        let export = read(
            "Número;Serie;Ejercicio;Cliente;Total;NIF\n\
             1;A;2026;Cliente Ficticio SL;10,00;B00000000\n",
        );
        assert_eq!(export.unrecognized_columns, vec!["Cliente", "NIF"]);
        assert_eq!(export.invoices.len(), 1);
        let dump = format!("{:?}", export.invoices);
        assert!(
            !dump.contains("Ficticio"),
            "la salida no lleva identificativos"
        );
        assert!(!dump.contains("B00000000"));
    }

    #[test]
    fn missing_or_empty_status_is_to_verify_without_a_notice() {
        let without_column = read("Número;Serie;Ejercicio;Total\n1;A;2026;10,00\n");
        assert_eq!(without_column.invoices[0].status, PaymentStatus::ToVerify);
        assert_eq!(without_column.invoices[0].status.as_text(), "por verificar");

        let empty = read("Número;Serie;Ejercicio;Total;Estado\n1;A;2026;10,00;\n");
        assert_eq!(empty.invoices[0].status, PaymentStatus::ToVerify);
        assert!(empty.issues.is_empty());
    }

    #[test]
    fn missing_line_amounts_skip_the_sum_check_without_an_issue() {
        let export = read("Número;Serie;Ejercicio;Total\n1;A;2026;10,00\n1;A;2026;10,00\n");
        let invoice = &export.invoices[0];
        assert_eq!(invoice.base_cents, None);
        assert_eq!(invoice.vat_cents, None);
        assert_eq!(invoice.total_cents, 1_000);
        assert!(export.issues.is_empty());
    }

    #[test]
    fn missing_required_column_or_open_quote_are_errors() {
        assert_eq!(
            read_export("Número;Serie;Ejercicio\n1;A;2026\n"),
            Err(ImportError::MissingColumn("total"))
        );
        assert_eq!(
            read_export("Número;Serie;Ejercicio;Total\n1;\"A;2026;10,00\n"),
            Err(ImportError::UnclosedQuote { line: 2 })
        );
        assert_eq!(read_export("\n\n"), Err(ImportError::Empty));
    }

    #[test]
    fn accepts_bom_and_crlf_line_breaks() {
        let export = read(
            "\u{feff}Número;Serie;Ejercicio;Total\r\n\
             1;A;2026;10,00\r\n",
        );
        assert_eq!(export.invoices.len(), 1);
        assert_eq!(export.invoices[0].key.number, "1");
    }
}
