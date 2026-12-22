//! Importación local de una exportación CSV de ingresos de Quipu.
//!
//! Solo lee un texto ya descargado y lo normaliza en memoria. **No** hay red, ni cuentas,
//! ni API, ni escritura en ninguna contabilidad. Los datos de las pruebas son sintéticos.
//!
//! # Reglas
//!
//! - Los importes son céntimos enteros (`i64`). No se redondea nada: un importe con más de
//!   dos decimales se rechaza y su fila queda señalada.
//! - Las columnas se localizan por nombre, en cualquier orden. Las que no se reconocen se
//!   listan en [`Export::unrecognized_columns`] antes de incorporar nada.
//! - El número, la serie y el ejercicio son campos distintos; forman la [`Key`].
//! - Un ingreso sin estado de pago queda como [`PaymentStatus::ToVerify`].
//! - La salida no lleva nombres, NIF ni direcciones: solo cifras, identificadores,
//!   estado y la fila de origen. Las incidencias tampoco copian valores del fichero.
//! - [`Ledger::ingest`] es idempotente: el mismo ingreso no se duplica. Una clave
//!   repetida con distinto contenido se señala como conflicto y no sobrescribe.
//!
//! Formato aceptado: separador `;` o `,` (lo decide la cabecera), comillas dobles con
//! escape `""`, decimal con coma (`1.234,56`) o con punto (`121.00`), BOM y saltos CRLF.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

const AMOUNT_REASON: &str = "importe no válido o con más de dos decimales";

/// Error que impide leer la exportación entera. Las filas sueltas no lo provocan: se
/// señalan como [`Issue`].
#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub enum ImportError {
    #[error("la exportación está vacía")]
    Empty,
    #[error("hay comillas sin cerrar a partir de la línea {line}")]
    UnclosedQuote { line: usize },
    #[error("falta la columna obligatoria «{0}»")]
    MissingColumn(&'static str),
    #[error("la columna «{0}» aparece más de una vez")]
    DuplicateColumn(String),
}

/// Estado de cobro de un ingreso. Sin dato en el fichero, es `ToVerify`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaymentStatus {
    Paid,
    Partial,
    Pending,
    ToVerify,
}

impl PaymentStatus {
    pub fn as_text(self) -> &'static str {
        match self {
            Self::Paid => "cobrado",
            Self::Partial => "parcial",
            Self::Pending => "pendiente",
            Self::ToVerify => "por verificar",
        }
    }
}

/// Identidad de un ingreso: ejercicio, serie y número, como campos separados.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Key {
    pub year: u16,
    pub series: String,
    pub number: String,
}

/// Un ingreso normalizado. Los importes van en céntimos enteros.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Income {
    pub key: Key,
    /// Número de línea física del fichero de origen (la cabecera es la línea 1).
    pub source_row: usize,
    pub base_cents: Option<i64>,
    pub vat_cents: Option<i64>,
    pub total_cents: i64,
    pub collected_cents: i64,
    pub balance_cents: i64,
    pub status: PaymentStatus,
}

impl Income {
    /// Compara el contenido sin contar la fila de origen: el mismo ingreso puede venir de
    /// dos exportaciones con las filas en otro orden.
    fn same_content(&self, other: &Income) -> bool {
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

/// Resultado de leer una exportación, antes de incorporarla a un [`Ledger`].
#[derive(Debug, Eq, PartialEq)]
pub struct Export {
    /// Cabeceras que no se reconocen. Se muestran antes de importar.
    pub unrecognized_columns: Vec<String>,
    pub incomes: Vec<Income>,
    pub issues: Vec<Issue>,
}

/// Resultado de incorporar una exportación a un libro.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Summary {
    pub added: usize,
    pub duplicates: usize,
    /// Claves ya presentes con otro contenido. No se sobrescriben.
    pub conflicts: Vec<Key>,
}

/// Ingresos ya importados, indexados por [`Key`].
#[derive(Debug, Default)]
pub struct Ledger {
    incomes: BTreeMap<Key, Income>,
}

impl Ledger {
    pub fn ingest(&mut self, export: Export) -> Summary {
        let mut summary = Summary::default();
        for income in export.incomes {
            match self.incomes.entry(income.key.clone()) {
                Entry::Vacant(vacant) => {
                    vacant.insert(income);
                    summary.added += 1;
                }
                Entry::Occupied(existing) => {
                    if existing.get().same_content(&income) {
                        summary.duplicates += 1;
                    } else {
                        summary.conflicts.push(existing.key().clone());
                    }
                }
            }
        }
        summary
    }

    pub fn incomes(&self) -> impl Iterator<Item = &Income> {
        self.incomes.values()
    }
}

/// Lee una exportación CSV de Quipu y la normaliza.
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

    let mut incomes = Vec::new();
    let mut issues = Vec::new();
    for (line, row) in records {
        if row.len() != header.len() {
            issues.push(Issue {
                source_row: line,
                reason: "el número de campos no coincide con la cabecera",
            });
            continue;
        }
        match income_from_row(line, &row, &indexes) {
            Ok((income, notices)) => {
                issues.extend(notices.into_iter().map(|reason| Issue {
                    source_row: line,
                    reason,
                }));
                incomes.push(income);
            }
            Err(reason) => issues.push(Issue {
                source_row: line,
                reason,
            }),
        }
    }

    Ok(Export {
        unrecognized_columns,
        incomes,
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
        "base" | "base_imponible" => Field::Base,
        "iva" | "cuota_iva" => Field::Vat,
        "total" | "importe_total" => Field::Total,
        "cobrado" | "importe_cobrado" => Field::Collected,
        "estado" | "estado_pago" | "estado_cobro" => Field::Status,
        _ => return None,
    })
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
                '"' => in_quotes = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => {
                in_quotes = true;
                has_content = true;
            }
            _ if c == separator => {
                fields.push(std::mem::take(&mut field));
                has_content = true;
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
            }
            _ => {
                field.push(c);
                has_content = true;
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

/// Convierte un ingreso. Devuelve el ingreso y los avisos que no impiden importarlo, o el
/// motivo por el que la fila se descarta.
fn income_from_row(
    line: usize,
    row: &[String],
    indexes: &BTreeMap<Field, usize>,
) -> Result<(Income, Vec<&'static str>), &'static str> {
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
    let total = cents(text(Field::Total)).ok_or(AMOUNT_REASON)?;
    let optional = |field| -> Result<Option<i64>, &'static str> {
        let value = text(field);
        if value.is_empty() {
            Ok(None)
        } else {
            cents(value).map(Some).ok_or(AMOUNT_REASON)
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
    // Sin columna de cobro: un ingreso marcado como cobrado está cubierto entero.
    let collected = optional(Field::Collected)?.unwrap_or(if status == PaymentStatus::Paid {
        total
    } else {
        0
    });
    let balance = total
        .checked_sub(collected)
        .ok_or("el saldo no cabe en céntimos")?;

    let balances = match (base, vat) {
        (Some(base), Some(vat)) => base.checked_add(vat) == Some(total),
        _ => true,
    };
    if !balances {
        notices.push("la base más el IVA no cuadra con el total");
    }

    let income = Income {
        key: Key {
            year,
            series: text(Field::Series).to_string(),
            number: number.to_string(),
        },
        source_row: line,
        base_cents: base,
        vat_cents: vat,
        total_cents: total,
        collected_cents: collected,
        balance_cents: balance,
        status,
    };
    Ok((income, notices))
}

/// Importe en céntimos. Acepta `1.234,56`, `0,5`, `121.00` y `-12,3`; con coma, el punto
/// separa miles. Más de dos decimales se rechaza: nunca se redondea.
fn cents(text: &str) -> Option<i64> {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '€')
        .collect();
    let (sign, rest) = match clean.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, clean.as_str()),
    };
    let normalized = match rest.split_once(',') {
        Some((whole, decimals)) => {
            if whole.contains(',') || decimals.contains(',') || decimals.contains('.') {
                return None;
            }
            format!("{}.{}", whole.replace('.', ""), decimals)
        }
        None => rest.to_string(),
    };
    let (whole, fraction) = normalized
        .split_once('.')
        .unwrap_or((normalized.as_str(), ""));
    if fraction.len() > 2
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Export {
        read_export(text).expect("exportación de prueba válida")
    }

    #[test]
    fn issue_case_adds_vat_and_balance_after_partial_payment() {
        let export = read(
            "Número;Serie;Ejercicio;Base;IVA;Total;Cobrado;Estado\n\
             1;A;2026;100,00;21,00;121,00;50,00;parcial\n",
        );
        assert!(export.issues.is_empty());
        let income = &export.incomes[0];
        assert_eq!(income.base_cents, Some(10_000));
        assert_eq!(income.vat_cents, Some(2_100));
        assert_eq!(income.total_cents, 12_100);
        assert_eq!(income.collected_cents, 5_000);
        assert_eq!(income.balance_cents, 7_100);
        assert_eq!(income.status, PaymentStatus::Partial);
        assert_eq!(income.source_row, 2);
        assert_eq!(income.key.number, "1");
        assert_eq!(income.key.series, "A");
        assert_eq!(income.key.year, 2026);
    }

    #[test]
    fn reordered_columns_give_the_same_key_and_amounts() {
        let export = read(
            "Estado;Total;Ejercicio;Número;Serie\n\
             cobrada;121,00;2026;7;B\n",
        );
        let income = &export.incomes[0];
        assert_eq!(income.key.number, "7");
        assert_eq!(income.key.series, "B");
        assert_eq!(income.key.year, 2026);
        assert_eq!(income.total_cents, 12_100);
        assert_eq!(income.status, PaymentStatus::Paid);
        assert_eq!(income.balance_cents, 0);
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
    }

    #[test]
    fn importing_the_same_file_twice_does_not_duplicate() {
        let text = "Número;Serie;Ejercicio;Total\n1;A;2026;10,00\n2;A;2026;20,00\n";
        let mut ledger = Ledger::default();
        let first = ledger.ingest(read(text));
        assert_eq!(first.added, 2);

        let second = ledger.ingest(read(text));
        assert_eq!(second.added, 0);
        assert_eq!(second.duplicates, 2);
        assert!(second.conflicts.is_empty());
        assert_eq!(ledger.incomes().count(), 2);
    }

    #[test]
    fn same_key_with_other_content_is_a_conflict_and_is_not_overwritten() {
        let mut ledger = Ledger::default();
        ledger.ingest(read("Número;Serie;Ejercicio;Total\n1;A;2026;121,00\n"));

        let summary = ledger.ingest(read("Número;Serie;Ejercicio;Total\n1;A;2026;999,00\n"));
        assert_eq!(summary.added, 0);
        assert_eq!(summary.duplicates, 0);
        assert_eq!(summary.conflicts.len(), 1);
        let stored = ledger.incomes().next().expect("ingreso guardado");
        assert_eq!(stored.total_cents, 12_100);
    }

    #[test]
    fn quotes_with_separator_and_escaped_quotes() {
        let export = read(
            "Número;Serie;Ejercicio;Total;Estado\n\
             \"3\";\"A;B \"\"C\"\"\";2026;10,00;pendiente\n",
        );
        let income = &export.incomes[0];
        assert_eq!(income.key.number, "3");
        assert_eq!(income.key.series, "A;B \"C\"");
        assert_eq!(income.status, PaymentStatus::Pending);
    }

    #[test]
    fn unrecognized_columns_are_reported_and_not_stored() {
        let export = read(
            "Número;Serie;Ejercicio;Cliente;Total;NIF\n\
             1;A;2026;Cliente Ficticio SL;10,00;B00000000\n",
        );
        assert_eq!(export.unrecognized_columns, vec!["Cliente", "NIF"]);
        assert_eq!(export.incomes.len(), 1);
        let dump = format!("{:?}", export.incomes);
        assert!(
            !dump.contains("Ficticio"),
            "la salida no lleva identificativos"
        );
        assert!(!dump.contains("B00000000"));
    }

    #[test]
    fn missing_or_empty_status_is_to_verify() {
        let without_column = read("Número;Serie;Ejercicio;Total\n1;A;2026;10,00\n");
        assert_eq!(without_column.incomes[0].status, PaymentStatus::ToVerify);
        assert_eq!(without_column.incomes[0].status.as_text(), "por verificar");

        let empty = read("Número;Serie;Ejercicio;Total;Estado\n1;A;2026;10,00;\n");
        assert_eq!(empty.incomes[0].status, PaymentStatus::ToVerify);
        assert!(empty.issues.is_empty());
    }

    #[test]
    fn mismatch_is_flagged_and_invalid_rows_are_dropped_with_their_line() {
        let export = read(
            "Número;Serie;Ejercicio;Base;IVA;Total\n\
             1;A;2026;100,00;21,00;120,00\n\
             2;A;2026;1,234;0;1,00\n\
             3;A;2026\n",
        );
        assert_eq!(export.incomes.len(), 1);
        assert_eq!(export.incomes[0].source_row, 2);
        let rows: Vec<usize> = export.issues.iter().map(|i| i.source_row).collect();
        assert_eq!(rows, vec![2, 3, 4]);
        assert!(export.issues[0].reason.contains("cuadra"));
        assert!(export.issues[1].reason.contains("decimales"));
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
        assert_eq!(export.incomes.len(), 1);
        assert_eq!(export.incomes[0].key.number, "1");
    }
}
