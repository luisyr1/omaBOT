//! Clasificación determinista y local de contactos desde CSV.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactClass {
    Unique,
    ExactDuplicate,
    UncertainMatch,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionCause {
    InvalidEmail,
    UnsubscribeConflict,
    Unsubscribed,
    PermissionUnknown,
    PermissionDenied,
    UnsubscribeUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactRow {
    pub source: String,
    pub source_row: usize,
    pub class: ContactClass,
    pub eligible: bool,
    pub exclusion_cause: Option<ExclusionCause>,
    /// Puesto del contacto entre los aptos (desde 1); `None` si no es apto.
    pub position: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactsReport {
    pub rows: Vec<ContactRow>,
    pub missing_columns: Vec<String>,
    pub unique_contacts: usize,
    pub exact_duplicates: usize,
    pub eligible_contacts: usize,
    pub ranking: RankingRule,
    /// Filas con correos distintos que podrían ser la misma persona (lista 1). Solo es un
    /// aviso: no cambia clases, recuentos ni aptos. Como mucho [`MAX_POSSIBLE_MATCHES`].
    pub possible_matches: Vec<PossibleMatch>,
    /// Si había más parejas que [`MAX_POSSIBLE_MATCHES`] y no están todas.
    pub possible_matches_truncated: bool,
}

/// Dos filas con correos válidos distintos, el mismo nombre normalizado y la misma empresa
/// (o vacía en alguna): podrían ser la misma persona. Nunca se fusionan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PossibleMatch {
    pub first: ListOrigin,
    pub second: ListOrigin,
}

impl std::fmt::Display for PossibleMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "posible misma persona: lista {} fila {} y lista {} fila {}",
            self.first.list, self.first.row, self.second.list, self.second.row
        )
    }
}

/// Qué columnas de orden había: sin ninguna, los aptos quedan en orden de fila.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RankingRule {
    pub interest: bool,
    pub date: bool,
}

impl RankingRule {
    /// La regla aplicada, en una línea.
    pub fn explanation(&self) -> &'static str {
        match (self.interest, self.date) {
            (true, true) => {
                "Orden de los aptos: interés (alto, medio, bajo), después fecha AAAA-MM-DD más reciente y, en empate, orden de fila; sin valor reconocido va al final. Si un contacto tiene varias filas, cuentan su interés más alto y su fecha más reciente."
            }
            (true, false) => {
                "Orden de los aptos: interés (alto, medio, bajo) y, en empate, orden de fila; sin valor reconocido va al final. No hay columna de fecha. Si un contacto tiene varias filas, cuenta su interés más alto."
            }
            (false, true) => {
                "Orden de los aptos: fecha AAAA-MM-DD más reciente y, en empate, orden de fila; sin fecha válida va al final. No hay columna de interés. Si un contacto tiene varias filas, cuenta su fecha más reciente."
            }
            (false, false) => {
                "Orden de los aptos: orden de fila, porque no hay columnas de interés ni de fecha."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactsReportError(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Contact {
    email: String,
    valid_email: bool,
    name: String,
    company: String,
    unsubscribe: Option<bool>,
    permission: Option<bool>,
}

const FIELDS: [(&str, &[&str]); 5] = [
    ("email", &["correo", "email", "e-mail"]),
    ("name", &["nombre", "name"]),
    ("company", &["empresa", "company"]),
    ("unsubscribe", &["baja", "unsubscribe", "unsubscribed"]),
    ("permission", &["permiso", "permission", "consent"]),
];

/// Columnas opcionales que solo sirven para ordenar los aptos: no cuentan como ausentes ni
/// para comparar duplicados.
const RANK_FIELDS: [(&str, &[&str]); 2] = [
    ("interest", &["interes", "interest"]),
    ("date", &["fecha", "date"]),
];

/// Interés declarado, del que más pesa al que menos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Interest {
    High,
    Medium,
    Low,
}

/// Valores de una fila para ordenar los aptos.
#[derive(Debug, Clone, Copy, Default)]
struct Rank {
    interest: Option<Interest>,
    /// (año, mes, día).
    date: Option<(u16, u8, u8)>,
}

fn parse_interest(value: &str) -> Option<Interest> {
    match normalize_header(value).as_str() {
        "alto" | "alta" | "high" => Some(Interest::High),
        "medio" | "media" | "medium" => Some(Interest::Medium),
        "bajo" | "baja" | "low" => Some(Interest::Low),
        _ => None,
    }
}

/// Solo AAAA-MM-DD con una fecha que exista.
fn parse_date(value: &str) -> Option<(u16, u8, u8)> {
    let bytes = value.trim().as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<u16> {
        let part = bytes.get(range)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |n, b| n * 10 + u16::from(b - b'0')))
    };
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (1..=days)
        .contains(&day)
        .then_some((year, month as u8, day as u8))
}

fn normalize_header(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

fn delimiter(csv: &str) -> char {
    let header = csv.lines().next().unwrap_or("");
    if header.matches(';').count() > header.matches(',').count() {
        ';'
    } else {
        ','
    }
}

fn parse_csv(csv: &str, delimiter: char) -> Result<Vec<Vec<String>>, ContactsReportError> {
    let mut rows = Vec::new();
    let (mut row, mut field, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = csv.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            c if c == delimiter && !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            _ => field.push(ch),
        }
    }
    if quoted {
        return Err(ContactsReportError("CSV con comillas sin cerrar".into()));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn parse_unsubscribe(value: &str) -> Option<bool> {
    match normalize_header(value).as_str() {
        "si" | "yes" | "true" | "1" | "baja" | "unsubscribed" => Some(true),
        "no" | "false" | "0" | "activo" | "active" | "suscrito" | "subscribed" => Some(false),
        _ => None,
    }
}

fn parse_permission(value: &str) -> Option<bool> {
    match normalize_header(value).as_str() {
        "si" | "yes" | "true" | "1" | "dado" | "concedido" | "granted" | "autorizado"
        | "authorized" => Some(true),
        "no" | "false" | "0" | "denegado" | "denied" | "baja" | "unsubscribed" => Some(false),
        _ => None,
    }
}

fn valid_email(value: &str) -> bool {
    let mut parts = value.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && !value.chars().any(char::is_whitespace)
        && !domain.is_empty()
        && domain.contains('.')
        && domain.split('.').all(|label| !label.is_empty())
}

/// Filas de datos de un CSV ya interpretadas, con su número de fila (la cabecera es la 1).
struct ParsedList {
    contacts: Vec<Contact>,
    row_numbers: Vec<usize>,
    ranks: Vec<Rank>,
    missing_columns: Vec<String>,
    ranking: RankingRule,
}

fn parse_list(csv: &str) -> Result<ParsedList, ContactsReportError> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let rows = parse_csv(csv, delimiter(csv))?;
    let header = rows
        .first()
        .ok_or_else(|| ContactsReportError("CSV vacío".into()))?;
    let mut columns = BTreeMap::new();
    for (index, name) in header.iter().enumerate() {
        let normalized = normalize_header(name);
        let Some((key, _)) = FIELDS
            .iter()
            .chain(&RANK_FIELDS)
            .find(|(_, aliases)| aliases.contains(&normalized.as_str()))
        else {
            continue;
        };
        if columns.insert(*key, index).is_some() {
            return Err(ContactsReportError(
                "Cabecera duplicada para un campo reconocido".into(),
            ));
        }
    }
    let missing_columns: Vec<String> = FIELDS
        .iter()
        .filter(|(key, _)| !columns.contains_key(key))
        .map(|(key, _)| {
            match *key {
                "email" => "correo",
                "name" => "nombre",
                "company" => "empresa",
                "unsubscribe" => "baja",
                "permission" => "permiso",
                _ => *key,
            }
            .to_string()
        })
        .collect();
    if !columns.contains_key("email") {
        return Err(ContactsReportError("Falta la columna correo".into()));
    }
    let mut contacts = Vec::new();
    let mut row_numbers = Vec::new();
    let mut ranks = Vec::new();
    for (offset, row) in rows.iter().enumerate().skip(1) {
        let source_row = offset + 1;
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        if row.len() != header.len() {
            return Err(ContactsReportError(format!(
                "Fila {source_row}: número de columnas incorrecto"
            )));
        }
        let get = |key: &str| {
            columns
                .get(key)
                .map(|index| row[*index].trim())
                .unwrap_or("")
        };
        let email = get("email").to_lowercase();
        contacts.push(Contact {
            email,
            valid_email: valid_email(get("email")),
            name: get("name").to_string(),
            company: get("company").to_string(),
            unsubscribe: columns
                .contains_key("unsubscribe")
                .then(|| parse_unsubscribe(get("unsubscribe")))
                .flatten(),
            permission: columns
                .contains_key("permission")
                .then(|| parse_permission(get("permission")))
                .flatten(),
        });
        ranks.push(Rank {
            interest: parse_interest(get("interest")),
            date: parse_date(get("date")),
        });
        row_numbers.push(source_row);
    }
    Ok(ParsedList {
        contacts,
        row_numbers,
        ranks,
        missing_columns,
        ranking: RankingRule {
            interest: columns.contains_key("interest"),
            date: columns.contains_key("date"),
        },
    })
}

/// Causas de un grupo con el mismo correo, de la que más pesa a la que menos.
const GROUP_CAUSES: [ExclusionCause; 5] = [
    ExclusionCause::UnsubscribeConflict,
    ExclusionCause::Unsubscribed,
    ExclusionCause::PermissionUnknown,
    ExclusionCause::PermissionDenied,
    ExclusionCause::UnsubscribeUnknown,
];

/// Si esta fila, por sí sola, indica la causa.
fn shows_cause(contact: &Contact, cause: ExclusionCause) -> bool {
    match cause {
        ExclusionCause::InvalidEmail => !contact.valid_email,
        ExclusionCause::UnsubscribeConflict => contact.unsubscribe.is_some(),
        ExclusionCause::Unsubscribed => contact.unsubscribe == Some(true),
        ExclusionCause::PermissionUnknown => contact.permission.is_none(),
        ExclusionCause::PermissionDenied => contact.permission == Some(false),
        ExclusionCause::UnsubscribeUnknown => contact.unsubscribe.is_none(),
    }
}

/// Resultado de agrupar filas por correo normalizado.
struct Grouping {
    classes: Vec<ContactClass>,
    exclusions: Vec<Option<ExclusionCause>>,
    /// Índices de las filas de cada correo válido, en orden de fila.
    groups: Vec<Vec<usize>>,
    exact_duplicates: usize,
    eligible_contacts: usize,
}

fn classify(contacts: &[&Contact], source_ids: Option<&[usize]>) -> Grouping {
    let mut by_email: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, contact) in contacts.iter().enumerate() {
        if contact.valid_email {
            by_email.entry(&contact.email).or_default().push(index);
        }
    }
    let mut classes = vec![ContactClass::Unique; contacts.len()];
    let mut exclusions = contacts
        .iter()
        .map(|contact| (!contact.valid_email).then_some(ExclusionCause::InvalidEmail))
        .collect::<Vec<_>>();
    let (mut exact_duplicates, mut eligible_contacts) = (0, 0);
    let groups: Vec<Vec<usize>> = by_email.into_values().collect();
    for indexes in &groups {
        let first = contacts[indexes[0]];
        let all_exact = indexes.iter().all(|index| contacts[*index] == first);
        for &index in indexes.iter().skip(1) {
            classes[index] = if all_exact {
                exact_duplicates += 1;
                ContactClass::ExactDuplicate
            } else {
                ContactClass::UncertainMatch
            };
        }
        if !all_exact && indexes.len() > 1 {
            classes[indexes[0]] = ContactClass::UncertainMatch;
        }
        // Basta una fila para excluir a todo el grupo, aunque otras den permiso.
        let unsubscribe_conflict = source_ids.is_some_and(|source_ids| {
            indexes.iter().enumerate().any(|(i, first)| {
                indexes.iter().skip(i + 1).any(|second| {
                    source_ids[*first] != source_ids[*second]
                        && contacts[*first].unsubscribe.is_some()
                        && contacts[*second].unsubscribe.is_some()
                        && contacts[*first].unsubscribe != contacts[*second].unsubscribe
                })
            })
        });
        let cause = unsubscribe_conflict
            .then_some(ExclusionCause::UnsubscribeConflict)
            .or_else(|| {
                GROUP_CAUSES.into_iter().skip(1).find(|cause| {
                    indexes
                        .iter()
                        .any(|index| shows_cause(contacts[*index], *cause))
                })
            });
        if cause.is_none() {
            eligible_contacts += 1;
        }
        for &index in indexes {
            exclusions[index] = cause;
        }
    }
    Grouping {
        classes,
        exclusions,
        groups,
        exact_duplicates,
        eligible_contacts,
    }
}

/// Puesto de cada fila entre los contactos aptos, con [`RankingRule::explanation`].
///
/// Cada contacto toma su interés más alto y su fecha más reciente; en empate, su primera
/// fila. Los índices siguen el orden de fila, así que sin columnas de orden queda ese.
fn positions(grouping: &Grouping, ranks: &[Rank]) -> Vec<Option<usize>> {
    let mut eligible: Vec<(Rank, &Vec<usize>)> = grouping
        .groups
        .iter()
        .filter(|indexes| grouping.exclusions[indexes[0]].is_none())
        .map(|indexes| {
            let best = Rank {
                interest: indexes.iter().filter_map(|i| ranks[*i].interest).min(),
                date: indexes.iter().filter_map(|i| ranks[*i].date).max(),
            };
            (best, indexes)
        })
        .collect();
    // Sin interés va detrás de «bajo»; sin fecha, detrás de cualquier fecha.
    eligible.sort_by(|(a, a_rows), (b, b_rows)| {
        (a.interest.is_none(), a.interest)
            .cmp(&(b.interest.is_none(), b.interest))
            .then_with(|| b.date.cmp(&a.date))
            .then_with(|| a_rows[0].cmp(&b_rows[0]))
    });
    let mut positions = vec![None; grouping.exclusions.len()];
    for (position, (_, indexes)) in eligible.into_iter().enumerate() {
        for &index in indexes {
            positions[index] = Some(position + 1);
        }
    }
    positions
}

/// Minúsculas, sin tildes y con los espacios exteriores e interiores repetidos quitados.
fn normalize_person(value: &str) -> String {
    normalize_header(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Cuántas parejas de posible misma persona se guardan como mucho.
pub const MAX_POSSIBLE_MATCHES: usize = 1000;

/// Parejas de filas (índices, en orden de fila) con correos válidos distintos, el mismo nombre
/// normalizado y la misma empresa normalizada o vacía en alguna; y si se ha llegado a
/// [`MAX_POSSIBLE_MATCHES`] y se han dejado parejas fuera. Cada pareja de correos sale una vez,
/// con la primera fila de cada correo para esa empresa. Las filas sin nombre no se comparan.
///
/// Solo se recorren parejas que coinciden (más una por correo repetido sin empresa), así que el
/// coste no crece con los homónimos de empresas distintas.
fn possible_matches(contacts: &[&Contact]) -> (Vec<(usize, usize)>, bool) {
    // Nombre → empresa → (correo → primera fila).
    type Companies<'a> = BTreeMap<String, BTreeMap<&'a str, usize>>;
    let mut by_name: BTreeMap<String, Companies> = BTreeMap::new();
    for (index, contact) in contacts.iter().enumerate() {
        let name = normalize_person(&contact.name);
        if contact.valid_email && !name.is_empty() {
            by_name
                .entry(name)
                .or_default()
                .entry(normalize_person(&contact.company))
                .or_default()
                .entry(contact.email.as_str())
                .or_insert(index);
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut pairs = Vec::new();
    let mut add = |a: usize, b: usize| {
        let (email_a, email_b) = (&contacts[a].email, &contacts[b].email);
        if email_a == email_b || !seen.insert((email_a.min(email_b), email_a.max(email_b))) {
            return true;
        }
        if pairs.len() == MAX_POSSIBLE_MATCHES {
            return false;
        }
        pairs.push((a.min(b), a.max(b)));
        true
    };
    let mut complete = true;
    'names: for companies in by_name.values() {
        let empty: Vec<usize> = companies
            .get("")
            .map_or(Vec::new(), |rows| rows.values().copied().collect());
        for (company, rows) in companies {
            let rows: Vec<usize> = rows.values().copied().collect();
            for (i, a) in rows.iter().enumerate() {
                // Con la misma empresa (o las dos vacías)…
                for b in &rows[i + 1..] {
                    if !add(*a, *b) {
                        complete = false;
                        break 'names;
                    }
                }
                // …y con las vacías, si esta no lo es.
                if !company.is_empty() {
                    for b in &empty {
                        if !add(*a, *b) {
                            complete = false;
                            break 'names;
                        }
                    }
                }
            }
        }
    }
    pairs.sort_unstable();
    (pairs, !complete)
}

/// Analiza CSV local con coma o punto y coma. Las celdas personales no se incluyen en errores.
pub fn report_from_csv(source: &str, csv: &str) -> Result<ContactsReport, ContactsReportError> {
    let list = parse_list(csv)?;
    let contacts: Vec<&Contact> = list.contacts.iter().collect();
    let grouping = classify(&contacts, None);
    let positions = positions(&grouping, &list.ranks);
    let rows = (0..contacts.len())
        .map(|index| ContactRow {
            source: source.to_string(),
            source_row: list.row_numbers[index],
            class: grouping.classes[index],
            eligible: grouping.exclusions[index].is_none(),
            exclusion_cause: grouping.exclusions[index],
            position: positions[index],
        })
        .collect();
    let (pairs, possible_matches_truncated) = possible_matches(&contacts);
    let origin = |index: usize| ListOrigin {
        list: 1,
        row: list.row_numbers[index],
    };
    Ok(ContactsReport {
        rows,
        unique_contacts: grouping.groups.len(),
        exact_duplicates: grouping.exact_duplicates,
        eligible_contacts: grouping.eligible_contacts,
        ranking: list.ranking,
        possible_matches: pairs
            .into_iter()
            .map(|(a, b)| PossibleMatch {
                first: origin(a),
                second: origin(b),
            })
            .collect(),
        possible_matches_truncated,
        missing_columns: list.missing_columns,
    })
}

/// CSV de los contactos aptos, listo para guardar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EligibleExport {
    pub csv: String,
    /// Contactos exportados: uno por fila de datos.
    pub contacts: usize,
}

/// Primeros caracteres con los que una hoja de cálculo puede tomar la celda por fórmula: los
/// de la issue, el salto de línea y las variantes de ancho completo (OWASP, CSV Injection).
const FORMULA_STARTS: [char; 11] = [
    '=', '+', '-', '@', '\t', '\r', '\n', '\u{ff1d}', '\u{ff0b}', '\u{ff0d}', '\u{ff20}',
];

/// Antepone un apóstrofo a la celda que una hoja de cálculo podría ejecutar como fórmula.
pub fn neutralize_cell(cell: &str) -> String {
    let mut out = String::with_capacity(cell.len());
    let mut segment_start = true;
    for (index, ch) in cell.char_indices() {
        if segment_start
            && FORMULA_STARTS.contains(&ch)
            && (index == 0 || !cell[..index].ends_with('\''))
        {
            out.push('\'');
        }
        out.push(ch);
        segment_start = matches!(ch, ';' | ',' | '\t' | '\n' | '\r');
    }
    out
}

/// Entre comillas si lleva separador, comillas o saltos de línea; las comillas se doblan.
fn csv_field(cell: &str, delimiter: char) -> String {
    if cell.contains([delimiter, '"', '\n', '\r']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

/// Los contactos aptos con la cabecera y las columnas originales: una fila por contacto (su
/// primera fila en el archivo), en el orden de [`RankingRule::explanation`]. Cada celda pasa
/// por [`neutralize_cell`]. Conserva el separador y la marca BOM del original; las líneas
/// acaban en CRLF. Con la misma entrada, la salida es idéntica.
pub fn export_eligible_csv(csv: &str) -> Result<EligibleExport, ContactsReportError> {
    let list = parse_list(csv)?;
    let (bom, body) = match csv.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", csv),
    };
    let delimiter = delimiter(body);
    let raw = parse_csv(body, delimiter)?;
    let contacts: Vec<&Contact> = list.contacts.iter().collect();
    let grouping = classify(&contacts, None);
    let positions = positions(&grouping, &list.ranks);
    // La primera fila de cada contacto apto, por puesto.
    let mut first: BTreeMap<usize, usize> = BTreeMap::new();
    for (index, position) in positions.iter().enumerate() {
        if let Some(position) = position {
            first.entry(*position).or_insert(index);
        }
    }
    let line = |cells: &[String]| {
        let mut text = cells
            .iter()
            .map(|cell| csv_field(&neutralize_cell(cell), delimiter))
            .collect::<Vec<_>>()
            .join(&delimiter.to_string());
        text.push_str("\r\n");
        text
    };
    let mut out = String::from(bom);
    out.push_str(&line(raw.first().map_or(&[][..], Vec::as_slice)));
    for index in first.values() {
        // `row_numbers` cuenta desde 1 con la cabecera, como los registros de `raw`.
        let cells = raw
            .get(list.row_numbers[*index] - 1)
            .ok_or_else(|| ContactsReportError("Fila de datos no encontrada".into()))?;
        out.push_str(&line(cells));
    }
    Ok(EligibleExport {
        csv: out,
        contacts: first.len(),
    })
}

impl ExclusionCause {
    /// Nombre corto de la causa, para tablas y recuentos.
    pub fn label(self) -> &'static str {
        match self {
            ExclusionCause::InvalidEmail => "Correo vacío o no válido",
            ExclusionCause::UnsubscribeConflict => "Bajas discrepantes: aclarar antes de contactar",
            ExclusionCause::Unsubscribed => "Consta una baja",
            ExclusionCause::PermissionUnknown => "Permiso desconocido",
            ExclusionCause::PermissionDenied => "Sin permiso",
            ExclusionCause::UnsubscribeUnknown => "Baja desconocida",
        }
    }
}

/// Nombre de la clase de una fila. Sin un correo válido no hay con qué comparar, así que no
/// cuenta como única.
pub fn class_label(class: ContactClass, cause: Option<ExclusionCause>) -> &'static str {
    if cause == Some(ExclusionCause::InvalidEmail) {
        return "Sin comparar";
    }
    match class {
        ContactClass::Unique => "Única o primera aparición",
        ContactClass::ExactDuplicate => "Duplicado exacto",
        ContactClass::UncertainMatch => "Coincidencia dudosa",
    }
}

/// Por qué una fila es apta o no, y qué significa su clase, en una o dos frases.
pub fn row_reason(class: ContactClass, cause: Option<ExclusionCause>) -> String {
    let mut text = String::from(match cause {
        None => "El archivo indica permiso y no consta baja.",
        Some(ExclusionCause::InvalidEmail) => "El correo está vacío o no es válido.",
        Some(ExclusionCause::UnsubscribeConflict) => {
            "Bajas discrepantes: aclarar antes de contactar."
        }
        Some(ExclusionCause::Unsubscribed) => {
            "Consta una baja en esta fila o en otra con el mismo correo."
        }
        Some(ExclusionCause::PermissionUnknown) => {
            "No se sabe si hay permiso, en esta fila o en otra con el mismo correo."
        }
        Some(ExclusionCause::PermissionDenied) => {
            "El archivo indica que no hay permiso, en esta fila o en otra con el mismo correo."
        }
        Some(ExclusionCause::UnsubscribeUnknown) => {
            "No se sabe si hay una baja, en esta fila o en otra con el mismo correo."
        }
    });
    match class {
        ContactClass::Unique => {}
        ContactClass::ExactDuplicate => {
            text.push_str(" Repite una fila anterior: es el mismo contacto.");
        }
        ContactClass::UncertainMatch => {
            text.push_str(" Otra fila tiene el mismo correo y datos distintos: revísalas.");
        }
    }
    text
}

/// Qué implica que falte una columna de [`ContactsReport::missing_columns`].
pub fn missing_column_effect(column: &str) -> &'static str {
    match column {
        "baja" => "no se puede saber quién pidió la baja, así que ninguna fila es apta.",
        "permiso" => "no se puede saber quién dio permiso, así que ninguna fila es apta.",
        "nombre" | "empresa" => {
            "no se compara; filas que solo se distinguen en ese dato salen como duplicado exacto."
        }
        _ => "no se tiene en cuenta en la revisión.",
    }
}

/// Tamaño máximo, en bytes, del CSV de [`review_csv`]: deja la petición y la respuesta muy por
/// debajo del límite de línea del socket.
pub const MAX_REVIEW_CSV_BYTES: usize = 256 * 1024;

/// Texto CSV con datos de contactos. En el cable es una cadena; su `Debug` solo dice el tamaño,
/// para que un `{:?}` de una petición o respuesta no saque correos ni nombres a un log.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CsvText(pub String);

impl std::fmt::Debug for CsvText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CsvText({} bytes)", self.0.len())
    }
}

impl std::ops::Deref for CsvText {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<String> for CsvText {
    fn from(text: String) -> Self {
        CsvText(text)
    }
}

impl From<&str> for CsvText {
    fn from(text: &str) -> Self {
        CsvText(text.to_string())
    }
}

/// Revisión de un CSV para la app (#916): lo de [`report_from_csv`] con los textos ya puestos y
/// el CSV de [`export_eligible_csv`]. Solo números de fila y textos fijos, salvo `eligible_csv`,
/// que vuelve a quien envió el archivo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactsCsvReview {
    pub rows: Vec<ContactsCsvReviewRow>,
    pub missing_columns: Vec<ContactsCsvMissingColumn>,
    /// Contactos distintos con correo válido.
    pub unique_contacts: usize,
    /// Filas que repiten otra anterior.
    pub exact_duplicates: usize,
    /// Filas con el mismo correo que otra y datos distintos.
    pub uncertain_rows: usize,
    /// Filas que no son aptas.
    pub excluded_rows: usize,
    pub eligible_contacts: usize,
    /// Regla de orden de los aptos ([`RankingRule::explanation`]).
    pub ranking: String,
    /// Parejas de filas que podrían ser la misma persona. Solo es un aviso.
    pub possible_matches: Vec<ContactsCsvPossibleMatch>,
    pub possible_matches_truncated: bool,
    /// Los aptos en CSV, como [`export_eligible_csv`].
    pub eligible_csv: CsvText,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactsCsvReviewRow {
    /// Fila del CSV; la cabecera es la 1.
    pub row: usize,
    pub class: ContactClass,
    pub class_label: String,
    pub eligible: bool,
    pub exclusion_cause: Option<ExclusionCause>,
    pub reason: String,
    /// Puesto entre los aptos (desde 1).
    pub position: Option<usize>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactsCsvMissingColumn {
    pub column: String,
    pub effect: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactsCsvPossibleMatch {
    pub first_row: usize,
    pub second_row: usize,
}

/// Revisa un CSV de contactos sin guardar nada. Los errores no citan celdas.
pub fn review_csv(csv: &str) -> Result<ContactsCsvReview, ContactsReportError> {
    if csv.len() > MAX_REVIEW_CSV_BYTES {
        return Err(ContactsReportError(format!(
            "El CSV supera el máximo de {} KiB",
            MAX_REVIEW_CSV_BYTES / 1024
        )));
    }
    let report = report_from_csv("", csv)?;
    let export = export_eligible_csv(csv)?;
    let count = |keep: &dyn Fn(&ContactRow) -> bool| report.rows.iter().filter(|r| keep(r)).count();
    Ok(ContactsCsvReview {
        uncertain_rows: count(&|r| r.class == ContactClass::UncertainMatch),
        excluded_rows: count(&|r| !r.eligible),
        rows: report
            .rows
            .iter()
            .map(|r| ContactsCsvReviewRow {
                row: r.source_row,
                class: r.class,
                class_label: class_label(r.class, r.exclusion_cause).into(),
                eligible: r.eligible,
                exclusion_cause: r.exclusion_cause,
                reason: row_reason(r.class, r.exclusion_cause),
                position: r.position,
            })
            .collect(),
        missing_columns: report
            .missing_columns
            .iter()
            .map(|column| ContactsCsvMissingColumn {
                column: column.clone(),
                effect: missing_column_effect(column).into(),
            })
            .collect(),
        unique_contacts: report.unique_contacts,
        exact_duplicates: report.exact_duplicates,
        eligible_contacts: report.eligible_contacts,
        ranking: report.ranking.explanation().into(),
        possible_matches: report
            .possible_matches
            .iter()
            .map(|m| ContactsCsvPossibleMatch {
                first_row: m.first.row,
                second_row: m.second.row,
            })
            .collect(),
        possible_matches_truncated: report.possible_matches_truncated,
        eligible_csv: CsvText(export.csv),
    })
}

/// Origen de una fila: número de lista (desde 1, en el orden recibido) y fila de su CSV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ListOrigin {
    pub list: usize,
    pub row: usize,
}

impl std::fmt::Display for ListOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "lista {}, fila {}", self.list, self.row)
    }
}

/// Dónde consta la causa de exclusión de una fila.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CauseOrigin {
    /// La propia fila la indica.
    ThisRow,
    /// Otra fila de la misma lista con el mismo correo.
    SameList,
    /// Solo otras listas con el mismo correo.
    OtherList,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombinedRow {
    pub origin: ListOrigin,
    /// Número del contacto (desde 1, por orden de primera aparición); `None` sin correo válido.
    pub contact: Option<usize>,
    pub class: ContactClass,
    pub eligible: bool,
    pub exclusion_cause: Option<ExclusionCause>,
    pub cause_origin: Option<CauseOrigin>,
    /// Filas que indican la causa, incluida esta si la indica.
    pub cause_rows: Vec<ListOrigin>,
    /// Puesto del contacto entre los aptos (desde 1); `None` si no es apto.
    pub position: Option<usize>,
    /// [`stable_contact_id`] del correo; `None` sin correo válido o sin clave.
    pub stable_id: Option<String>,
}

/// Longitud de la clave de [`stable_contact_id`].
pub const CONTACT_ID_KEY_LEN: usize = 32;

/// Identificador estable de un correo ya normalizado (sin espacios exteriores y en
/// minúsculas): los 16 primeros caracteres hexadecimales de su HMAC-SHA256 con `key`. Con la
/// misma clave es el mismo en cualquier ejecución y lista; sin la clave no se puede calcular a
/// partir de un correo.
pub fn stable_contact_id(key: &[u8; CONTACT_ID_KEY_LEN], normalized_email: &str) -> String {
    hmac_sha256(key, normalized_email.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// HMAC-SHA256 (RFC 2104) sobre `sha2`.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.map(|b| b ^ byte);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombinedList {
    pub list: usize,
    pub rows: usize,
    pub missing_columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombinedReport {
    pub lists: Vec<CombinedList>,
    pub rows: Vec<CombinedRow>,
    pub unique_contacts: usize,
    /// Contactos cuyo correo aparece en más de una lista.
    pub contacts_in_several_lists: usize,
    pub exact_duplicates: usize,
    pub eligible_contacts: usize,
    /// Columnas de orden presentes en alguna lista; el empate se rompe por lista y fila.
    pub ranking: RankingRule,
    /// Como [`ContactsReport::possible_matches`], entre todas las listas.
    pub possible_matches: Vec<PossibleMatch>,
    pub possible_matches_truncated: bool,
}

/// Error de una lista concreta, sin nombre de archivo ni celdas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombineError {
    pub list: usize,
    pub error: ContactsReportError,
}

impl std::fmt::Display for CombineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "lista {}: {}", self.list, self.error.0)
    }
}

/// Combina varias listas por correo normalizado, como si fueran una sola.
///
/// Si las fuentes con ese correo discrepan sobre la baja, o cualquiera indica baja o un permiso
/// denegado o desconocido, el contacto queda excluido aunque otra lo permita. Repetir una lista no añade
/// contactos: sus filas salen como duplicados. Sin clave, las filas no llevan
/// [`CombinedRow::stable_id`]; ver [`combine_csv_lists_with_ids`].
pub fn combine_csv_lists(csvs: &[&str]) -> Result<CombinedReport, CombineError> {
    combine_csv_lists_with_ids(csvs, None)
}

/// Como [`combine_csv_lists`]; con `id_key`, cada fila con correo válido lleva su
/// [`stable_contact_id`].
pub fn combine_csv_lists_with_ids(
    csvs: &[&str],
    id_key: Option<&[u8; CONTACT_ID_KEY_LEN]>,
) -> Result<CombinedReport, CombineError> {
    let mut lists = Vec::new();
    for (index, csv) in csvs.iter().enumerate() {
        let list = index + 1;
        lists.push(parse_list(csv).map_err(|error| CombineError { list, error })?);
    }
    let mut contacts = Vec::new();
    let mut origins = Vec::new();
    let mut source_ids = Vec::new();
    let mut ranks = Vec::new();
    let mut ranking = RankingRule::default();
    for (index, parsed) in lists.iter().enumerate() {
        ranking.interest |= parsed.ranking.interest;
        ranking.date |= parsed.ranking.date;
        ranks.extend_from_slice(&parsed.ranks);
        for (contact, row) in parsed.contacts.iter().zip(&parsed.row_numbers) {
            contacts.push(contact);
            source_ids.push(index + 1);
            origins.push(ListOrigin {
                list: index + 1,
                row: *row,
            });
        }
    }
    let grouping = classify(&contacts, Some(&source_ids));
    let positions = positions(&grouping, &ranks);
    let (pairs, possible_matches_truncated) = possible_matches(&contacts);

    let mut contact_ids = vec![None; contacts.len()];
    let mut cause_rows = vec![Vec::new(); contacts.len()];
    let mut contacts_in_several_lists = 0;
    // Numera los contactos por su primera aparición, no por el orden de los correos.
    let mut groups: Vec<&Vec<usize>> = grouping.groups.iter().collect();
    groups.sort_by_key(|indexes| indexes[0]);
    for (id, indexes) in groups.into_iter().enumerate() {
        let first_list = origins[indexes[0]].list;
        if indexes
            .iter()
            .any(|index| origins[*index].list != first_list)
        {
            contacts_in_several_lists += 1;
        }
        let shown: Vec<ListOrigin> = match grouping.exclusions[indexes[0]] {
            Some(cause) => indexes
                .iter()
                .filter(|index| shows_cause(contacts[**index], cause))
                .map(|index| origins[*index])
                .collect(),
            None => Vec::new(),
        };
        for &index in indexes {
            contact_ids[index] = Some(id + 1);
            cause_rows[index] = shown.clone();
        }
    }
    let rows = cause_rows
        .into_iter()
        .enumerate()
        .map(|(index, mut cause_rows)| {
            let origin = origins[index];
            let cause = grouping.exclusions[index];
            if cause == Some(ExclusionCause::InvalidEmail) {
                cause_rows = vec![origin];
            }
            let cause_origin = cause.map(|_| {
                if cause_rows.contains(&origin) {
                    CauseOrigin::ThisRow
                } else if cause_rows.iter().any(|other| other.list == origin.list) {
                    CauseOrigin::SameList
                } else {
                    CauseOrigin::OtherList
                }
            });
            CombinedRow {
                origin,
                contact: contact_ids[index],
                class: grouping.classes[index],
                eligible: cause.is_none(),
                exclusion_cause: cause,
                cause_origin,
                cause_rows,
                position: positions[index],
                stable_id: id_key
                    .filter(|_| contacts[index].valid_email)
                    .map(|key| stable_contact_id(key, &contacts[index].email)),
            }
        })
        .collect();
    Ok(CombinedReport {
        lists: lists
            .into_iter()
            .enumerate()
            .map(|(index, parsed)| CombinedList {
                list: index + 1,
                rows: parsed.contacts.len(),
                missing_columns: parsed.missing_columns,
            })
            .collect(),
        rows,
        unique_contacts: grouping.groups.len(),
        contacts_in_several_lists,
        exact_duplicates: grouping.exact_duplicates,
        eligible_contacts: grouping.eligible_contacts,
        ranking,
        possible_matches: pairs
            .into_iter()
            .map(|(a, b)| PossibleMatch {
                first: origins[a],
                second: origins[b],
            })
            .collect(),
        possible_matches_truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_for_the_app_names_each_group_and_exports_only_the_eligible() {
        let csv = "Correo,Nombre,Empresa,Baja,Permiso\n\
            ana@example.com,Ana,Sur,no,si\n\
            ana@example.com,Ana,Sur,no,si\n\
            leo@example.com,Leo,Norte,no,si\n\
            leo@example.com,Leonardo,Norte,no,si\n\
            mar@example.com,Mar,Este,si,si\n\
            no-es-correo,Eva,Oeste,no,si\n";
        let review = review_csv(csv).unwrap();
        assert_eq!(review.unique_contacts, 3);
        assert_eq!(review.exact_duplicates, 1);
        assert_eq!(review.uncertain_rows, 2);
        assert_eq!(review.excluded_rows, 2);
        assert_eq!(review.eligible_contacts, 2);
        let row = |n: usize| review.rows.iter().find(|r| r.row == n).unwrap();
        assert_eq!(row(3).class, ContactClass::ExactDuplicate);
        assert_eq!(row(3).class_label, "Duplicado exacto");
        assert_eq!(row(4).class_label, "Coincidencia dudosa");
        assert!(row(4).reason.contains("revísalas"));
        assert_eq!(row(6).exclusion_cause, Some(ExclusionCause::Unsubscribed));
        assert!(!row(6).eligible);
        assert_eq!(row(7).class_label, "Sin comparar");
        assert_eq!(
            review.eligible_csv.0,
            export_eligible_csv(csv).unwrap().csv,
            "la exportación es la misma que la de la CLI"
        );
        assert!(!review.eligible_csv.contains("mar@example.com"));
        assert!(!review.eligible_csv.contains("no-es-correo"));

        // En el cable: clases y causas con los mismos nombres que `--json` de la CLI.
        let wire = serde_json::to_value(&review).unwrap();
        assert_eq!(wire["rows"][1]["class"], "exact_duplicate");
        assert_eq!(wire["rows"][4]["exclusion_cause"], "unsubscribed");
    }

    #[test]
    fn debug_of_the_review_and_its_request_shows_only_sizes() {
        const SENTINEL: &str = "centinela-916@example.com";
        let csv = format!("Correo,Nombre,Baja,Permiso\n{SENTINEL},Centinela,no,si\n");
        let review = review_csv(&csv).unwrap();
        assert!(review.eligible_csv.contains(SENTINEL));
        let request = crate::Request::ReviewContactsCsv {
            csv: csv.as_str().into(),
        };
        let reply = crate::Reply::ContactsCsvReviewed {
            review: review.clone(),
        };
        for debug in [
            format!("{review:?}"),
            format!("{request:?}"),
            format!("{reply:?}"),
            format!("{review:#?}"),
        ] {
            assert!(!debug.contains(SENTINEL), "{debug}");
            assert!(!debug.contains("Centinela"), "{debug}");
            assert!(debug.contains("bytes"), "{debug}");
        }
        assert!(format!("{request:?}").contains(&format!("CsvText({} bytes)", csv.len())));

        // En el cable sigue siendo una cadena.
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["csv"], csv.as_str());
        let back: crate::Request = serde_json::from_value(wire).unwrap();
        assert_eq!(back, request);
        assert_eq!(
            serde_json::to_value(&review).unwrap()["eligible_csv"],
            review.eligible_csv.0.as_str()
        );
    }

    #[test]
    fn review_reports_missing_columns_and_rejects_without_citing_cells() {
        let review = review_csv("Correo;Permiso\nana@example.com;si\n").unwrap();
        let columns: Vec<_> = review
            .missing_columns
            .iter()
            .map(|c| c.column.as_str())
            .collect();
        assert_eq!(columns, ["nombre", "empresa", "baja"]);
        assert!(
            review.missing_columns[2]
                .effect
                .contains("ninguna fila es apta")
        );
        assert_eq!(review.eligible_contacts, 0);

        let error = review_csv("Correo,Baja\n\"secreto@example.com,no\n").unwrap_err();
        assert!(!error.0.contains("secreto"));
        let error = review_csv("Nombre\nSecreta\n").unwrap_err();
        assert_eq!(error.0, "Falta la columna correo");
        let big = format!("Correo\n{}", "a".repeat(MAX_REVIEW_CSV_BYTES));
        assert!(review_csv(&big).unwrap_err().0.contains("KiB"));
    }

    #[test]
    fn clasifica_ocho_filas_sin_exponer_datos_personales_en_errores() {
        let csv = "\u{feff}Correo,Nombre,Empresa,Baja,Permiso\nana@example.com,Ana,\"Árbol, Verde\",no,si\nana@example.com,Ana,\"Árbol, Verde\",no,si\nluis@example.com,Luis,Sur,no,si\nluis@example.com,Luis,Sur,no,si\nsol@example.com,Sol,Norte,no,si\nmar@example.com,Mar,Este,si,si\nleo@example.com,Leo,Oeste,no,desconocido\neva@example.com,Eva,Centro,no,si\n";
        let report = report_from_csv("contactos.csv", csv).unwrap();
        assert_eq!(report.rows.len(), 8);
        assert_eq!(report.unique_contacts, 6);
        assert_eq!(report.exact_duplicates, 2);
        assert_eq!(report.eligible_contacts, 4);
        assert_eq!(
            report.rows[5].exclusion_cause,
            Some(ExclusionCause::Unsubscribed)
        );
        assert_eq!(
            report.rows[6].exclusion_cause,
            Some(ExclusionCause::PermissionUnknown)
        );
    }

    #[test]
    fn normaliza_correo_y_clasifica_duplicado_exacto_con_fila_vacia() {
        let csv = "correo,nombre,empresa,baja,permiso\n\n\" ANA@Example.com \",Ana,Árbol,no,si\nana@example.com,Ana,Árbol,no,si\n";
        let report = report_from_csv("ficticio.csv", csv).unwrap();
        assert_eq!(report.unique_contacts, 1);
        assert_eq!(report.exact_duplicates, 1);
        assert_eq!(report.rows[0].class, ContactClass::Unique);
        assert_eq!(report.rows[1].class, ContactClass::ExactDuplicate);
        assert_eq!(report.rows[0].source_row, 3);
        assert_eq!(report.rows[1].source_row, 4);
    }

    #[test]
    fn mismo_correo_con_nombre_distinto_es_coincidencia_dudosa() {
        let csv = "correo,nombre,empresa,baja,permiso\nana@example.com,Ana,Árbol,no,si\nana@example.com,Anita,Árbol,no,si\n";
        let report = report_from_csv("ficticio.csv", csv).unwrap();
        assert_eq!(report.unique_contacts, 1);
        assert_eq!(report.rows[0].class, ContactClass::UncertainMatch);
        assert_eq!(report.rows[1].class, ContactClass::UncertainMatch);
        assert_eq!(report.rows[0].source_row, 2);
        assert_eq!(report.rows[1].source_row, 3);
    }

    #[test]
    fn informa_columnas_ausentes_y_errores_sin_correo_ni_nombre() {
        let report = report_from_csv("ficticio.csv", "correo,nombre\na@example.com,Ana\n").unwrap();
        assert_eq!(report.missing_columns, ["empresa", "baja", "permiso"]);
        let error = report_from_csv("ficticio.csv", "correo,nombre\na@example.com,Ana,extra\n")
            .unwrap_err();
        assert!(error.0.contains("Fila 2"));
        assert!(!error.0.contains("a@example.com"));
        assert!(!error.0.contains("Ana"));
    }

    #[test]
    fn una_baja_en_cualquier_fila_del_mismo_correo_excluye_el_grupo() {
        let csv =
            "correo,nombre,baja,permiso\nana@example.com,Ana,no,si\nana@example.com,Ana,sí,si\n";
        let report = report_from_csv("ficticio.csv", csv).unwrap();
        assert_eq!(report.unique_contacts, 1);
        assert_eq!(report.eligible_contacts, 0);
        assert!(report.rows.iter().all(|row| {
            !row.eligible && row.exclusion_cause == Some(ExclusionCause::Unsubscribed)
        }));
    }

    #[test]
    fn palabras_de_baja_y_permiso_se_interpretan_segun_su_columna() {
        let unsubscribe_cases = [
            ("si", Some(ExclusionCause::Unsubscribed)),
            ("sí", Some(ExclusionCause::Unsubscribed)),
            ("yes", Some(ExclusionCause::Unsubscribed)),
            ("true", Some(ExclusionCause::Unsubscribed)),
            ("1", Some(ExclusionCause::Unsubscribed)),
            ("baja", Some(ExclusionCause::Unsubscribed)),
            ("unsubscribed", Some(ExclusionCause::Unsubscribed)),
            ("no", None),
            ("false", None),
            ("0", None),
            ("activo", None),
            ("active", None),
            ("suscrito", None),
            ("subscribed", None),
            ("", Some(ExclusionCause::UnsubscribeUnknown)),
            ("quizá", Some(ExclusionCause::UnsubscribeUnknown)),
        ];
        for (index, (value, expected)) in unsubscribe_cases.into_iter().enumerate() {
            let csv = format!("correo;baja;permiso\ncontact{index}@example.com;{value};si\n");
            let report = report_from_csv("ficticio.csv", &csv).unwrap();
            assert_eq!(report.rows[0].exclusion_cause, expected, "baja={value:?}");
            assert_eq!(
                report.rows[0].eligible,
                expected.is_none(),
                "baja={value:?}"
            );
        }

        let permission_cases = [
            ("si", None),
            ("sí", None),
            ("yes", None),
            ("true", None),
            ("1", None),
            ("dado", None),
            ("concedido", None),
            ("granted", None),
            ("autorizado", None),
            ("authorized", None),
            ("no", Some(ExclusionCause::PermissionDenied)),
            ("false", Some(ExclusionCause::PermissionDenied)),
            ("0", Some(ExclusionCause::PermissionDenied)),
            ("denegado", Some(ExclusionCause::PermissionDenied)),
            ("denied", Some(ExclusionCause::PermissionDenied)),
            ("baja", Some(ExclusionCause::PermissionDenied)),
            ("unsubscribed", Some(ExclusionCause::PermissionDenied)),
            ("", Some(ExclusionCause::PermissionUnknown)),
            ("quizá", Some(ExclusionCause::PermissionUnknown)),
        ];
        for (index, (value, expected)) in permission_cases.into_iter().enumerate() {
            let csv = format!("correo;baja;permiso\ncontact{index}@example.com;no;{value}\n");
            let report = report_from_csv("ficticio.csv", &csv).unwrap();
            assert_eq!(
                report.rows[0].exclusion_cause, expected,
                "permiso={value:?}"
            );
            assert_eq!(
                report.rows[0].eligible,
                expected.is_none(),
                "permiso={value:?}"
            );
        }
    }

    #[test]
    fn correos_invalidos_no_abortan_y_no_se_normalizan_eliminando_espacios_interiores() {
        let csv = "Correo;Nombre;Empresa;Baja;Permiso\n ana @example.com ;Árbol;Árbol;no;sí\nsin-arroba;María;Árbol;no;sí\nana@.com;Inés;Árbol;no;sí\nana@example.;Paz;Árbol;no;sí\nana@a..com;Sol;Árbol;no;sí\nvalido@example.com;José;Árbol;no;sí\n";
        let report = report_from_csv("acentos.csv", csv).unwrap();
        assert_eq!(report.rows.len(), 6);
        for row in &report.rows[..5] {
            assert!(!row.eligible);
            assert_eq!(row.exclusion_cause, Some(ExclusionCause::InvalidEmail));
        }
        assert!(report.rows[5].eligible);
        assert_eq!(report.unique_contacts, 1);
        assert!(report.missing_columns.is_empty());
    }

    const EIGHT: &str = "correo,nombre,empresa,baja,permiso\nana@example.com,Ana,Árbol,no,si\nana@example.com,Ana,Árbol,no,si\nluis@example.com,Luis,Sur,no,si\nluis@example.com,Luis,Sur,no,si\nsol@example.com,Sol,Norte,no,si\nmar@example.com,Mar,Este,si,si\nleo@example.com,Leo,Oeste,no,desconocido\neva@example.com,Eva,Centro,no,si\n";

    fn at(list: usize, row: usize) -> ListOrigin {
        ListOrigin { list, row }
    }

    #[test]
    fn combinar_una_lista_coincide_con_su_informe() {
        let single = report_from_csv("", EIGHT).unwrap();
        let combined = combine_csv_lists(&[EIGHT]).unwrap();
        assert_eq!(combined.unique_contacts, 6);
        assert_eq!(combined.eligible_contacts, 4);
        assert_eq!(combined.exact_duplicates, single.exact_duplicates);
        assert_eq!(combined.contacts_in_several_lists, 0);
        for (row, expected) in combined.rows.iter().zip(&single.rows) {
            assert_eq!(row.origin, at(1, expected.source_row));
            assert_eq!(row.class, expected.class);
            assert_eq!(row.eligible, expected.eligible);
            assert_eq!(row.exclusion_cause, expected.exclusion_cause);
        }
        // Mar, fila 7, se excluye a sí misma.
        assert_eq!(combined.rows[5].cause_origin, Some(CauseOrigin::ThisRow));
        assert_eq!(combined.rows[5].cause_rows, [at(1, 7)]);
        assert_eq!(combined.rows[5].origin.to_string(), "lista 1, fila 7");
    }

    #[test]
    fn repetir_la_misma_lista_no_duplica_contactos() {
        let combined = combine_csv_lists(&[EIGHT, EIGHT, EIGHT]).unwrap();
        assert_eq!(combined.rows.len(), 24);
        assert_eq!(combined.unique_contacts, 6);
        assert_eq!(combined.eligible_contacts, 4);
        assert_eq!(combined.contacts_in_several_lists, 6);
        assert_eq!(combined.exact_duplicates, 24 - 6);
        assert!(
            combined.rows[8..]
                .iter()
                .all(|row| row.class == ContactClass::ExactDuplicate)
        );
        // El mismo contacto conserva su número en cada lista.
        assert_eq!(combined.rows[0].contact, Some(1));
        assert_eq!(combined.rows[8].contact, Some(1));
        assert_eq!(combined.rows[23].contact, combined.rows[7].contact);
        assert_eq!(combined.rows[7].contact, Some(6));
    }

    #[test]
    fn la_baja_de_otra_lista_prevalece_sobre_el_permiso() {
        let first =
            "correo,nombre,baja,permiso\nana@example.com,Ana,no,si\neva@example.com,Eva,no,si\n";
        let second = "correo;nombre;baja;permiso\n\nANA@example.com;Ana;sí;si\n";
        let combined = combine_csv_lists(&[first, second]).unwrap();
        assert_eq!(combined.unique_contacts, 2);
        assert_eq!(combined.eligible_contacts, 1);
        assert_eq!(combined.contacts_in_several_lists, 1);
        let ana = &combined.rows[0];
        assert!(!ana.eligible);
        assert_eq!(
            ana.exclusion_cause,
            Some(ExclusionCause::UnsubscribeConflict)
        );
        assert_eq!(ana.cause_origin, Some(CauseOrigin::ThisRow));
        assert_eq!(ana.cause_rows, [at(1, 2), at(2, 3)]);
        assert_eq!(combined.rows[2].origin, at(2, 3));
        assert_eq!(combined.rows[2].cause_origin, Some(CauseOrigin::ThisRow));
        assert_eq!(combined.rows[2].contact, Some(1));
        assert!(combined.rows[1].eligible);
        assert_eq!(combined.rows[1].cause_origin, None);
    }

    #[test]
    fn discrepancia_de_baja_excluye_con_causa_neutral_y_conserva_las_demas_filas() {
        let first = "correo,nombre,baja,permiso\nana@example.com,Ana,no,si\neva@example.com,Eva,no,si\nleo@example.com,Leo,no,si\n";
        let second = "correo,nombre,baja,permiso\nana@example.com,Ana,si,si\neva@example.com,Eva,no,si\nleo@example.com,Leo,no,si\n";
        let combined = combine_csv_lists(&[first, second]).unwrap();

        assert_eq!(combined.unique_contacts, 3);
        assert_eq!(combined.eligible_contacts, 2);
        assert_eq!(combined.exact_duplicates, 2);
        assert_eq!(combined.rows.len(), 6);
        assert!([&combined.rows[0], &combined.rows[3]].iter().all(|row| {
            !row.eligible
                && row.exclusion_cause == Some(ExclusionCause::UnsubscribeConflict)
                && row.cause_rows == [at(1, 2), at(2, 2)]
        }));
        assert!(
            [
                &combined.rows[1],
                &combined.rows[2],
                &combined.rows[4],
                &combined.rows[5]
            ]
            .iter()
            .all(|row| { row.eligible && row.exclusion_cause.is_none() && row.position.is_some() })
        );
    }

    #[test]
    fn estados_de_baja_de_acuerdo_conservan_elegibilidad_y_causa_existente() {
        let first = "correo,baja,permiso\neva@example.com,no,si\nana@example.com,si,si\n";
        let second = "correo,baja,permiso\neva@example.com,no,si\nana@example.com,si,si\n";
        let combined = combine_csv_lists(&[first, second]).unwrap();

        assert_eq!(combined.unique_contacts, 2);
        assert_eq!(combined.eligible_contacts, 1);
        assert_eq!(combined.exact_duplicates, 2);
        assert!(
            [&combined.rows[0], &combined.rows[2]]
                .iter()
                .all(|row| row.eligible)
        );
        assert!([&combined.rows[1], &combined.rows[3]].iter().all(|row| {
            !row.eligible && row.exclusion_cause == Some(ExclusionCause::Unsubscribed)
        }));
    }

    #[test]
    fn permiso_denegado_o_desconocido_en_otra_lista_tambien_excluye() {
        let granted = "correo,baja,permiso\nana@example.com,no,si\nleo@example.com,no,si\n";
        let doubtful = "correo,baja,permiso\nana@example.com,no,no\nleo@example.com,no,quizá\n";
        let combined = combine_csv_lists(&[granted, doubtful]).unwrap();
        assert_eq!(combined.eligible_contacts, 0);
        assert_eq!(
            combined.rows[0].exclusion_cause,
            Some(ExclusionCause::PermissionDenied)
        );
        assert_eq!(
            combined.rows[1].exclusion_cause,
            Some(ExclusionCause::PermissionUnknown)
        );
        for row in &combined.rows[..2] {
            assert_eq!(row.cause_origin, Some(CauseOrigin::OtherList));
        }
        assert_eq!(combined.rows[1].cause_rows, [at(2, 3)]);
    }

    #[test]
    fn la_lista_sin_columna_de_permiso_excluye_el_contacto() {
        let full = "correo,baja,permiso\nana@example.com,no,si\n";
        let partial = "correo,baja\nana@example.com,no\n";
        let combined = combine_csv_lists(&[full, partial]).unwrap();
        assert_eq!(combined.eligible_contacts, 0);
        assert_eq!(
            combined.lists[1].missing_columns,
            ["nombre", "empresa", "permiso"]
        );
        assert_eq!(combined.rows[0].cause_origin, Some(CauseOrigin::OtherList));
    }

    #[test]
    fn causa_en_otra_fila_de_la_misma_lista() {
        let csv = "correo,baja,permiso\nana@example.com,no,si\nana@example.com,si,si\n";
        let combined = combine_csv_lists(&[csv, "correo,permiso\nana@example.com,si\n"]).unwrap();
        assert_eq!(combined.rows[0].cause_origin, Some(CauseOrigin::SameList));
        assert_eq!(combined.rows[2].cause_origin, Some(CauseOrigin::OtherList));
        assert_eq!(combined.rows[2].cause_rows, [at(1, 3)]);
    }

    #[test]
    fn datos_distintos_entre_listas_son_coincidencia_dudosa_e_invalidos_sin_numero() {
        let first = "correo,nombre\nana@example.com,Ana\nsin-arroba,Leo\n";
        let second = "correo,nombre\nana@example.com,Anita\n";
        let combined = combine_csv_lists(&[first, second]).unwrap();
        assert_eq!(combined.rows[0].class, ContactClass::UncertainMatch);
        assert_eq!(combined.rows[2].class, ContactClass::UncertainMatch);
        assert_eq!(combined.rows[1].contact, None);
        assert_eq!(combined.rows[1].cause_origin, Some(CauseOrigin::ThisRow));
        assert_eq!(combined.rows[1].cause_rows, [at(1, 3)]);
    }

    #[test]
    fn el_error_indica_la_lista_sin_datos_personales() {
        let broken = "correo,nombre\nana@example.com,Ana,extra\n";
        let error = combine_csv_lists(&[EIGHT, broken]).unwrap_err();
        assert_eq!(error.list, 2);
        assert_eq!(
            error.to_string(),
            "lista 2: Fila 2: número de columnas incorrecto"
        );
    }

    #[test]
    fn ausencia_de_correo_devuelve_error_de_columna() {
        let error =
            report_from_csv("ficticio.csv", "nombre,baja,permiso\nAna,no,si\n").unwrap_err();
        assert_eq!(error.0, "Falta la columna correo");
    }

    fn ranked(report: &ContactsReport) -> Vec<(usize, Option<usize>)> {
        report
            .rows
            .iter()
            .map(|row| (row.source_row, row.position))
            .collect()
    }

    #[test]
    fn ordena_aptos_por_interes_fecha_y_fila() {
        let csv = "correo,baja,permiso,Interés,Fecha\n\
            a@example.com,no,si,bajo,2026-12-01\n\
            b@example.com,no,si,medio,2026-01-01\n\
            c@example.com,no,si,Alto,2025-05-05\n\
            d@example.com,no,si,medio,2026-03-01\n\
            e@example.com,si,si,alto,2026-12-31\n\
            f@example.com,no,si,,2026-12-31\n\
            g@example.com,no,si,medio,2026-03-01\n\
            h@example.com,no,si,medio,\n";
        let report = report_from_csv("", csv).unwrap();
        assert_eq!(
            report.ranking,
            RankingRule {
                interest: true,
                date: true
            }
        );
        assert_eq!(
            ranked(&report),
            [
                (2, Some(6)),
                (3, Some(4)),
                (4, Some(1)),
                (5, Some(2)),
                // La baja no entra aunque tenga interés alto.
                (6, None),
                // Sin interés reconocido, al final aunque su fecha sea la más reciente.
                (7, Some(7)),
                // Empate con la fila 5: va detrás por número de fila.
                (8, Some(3)),
                // Sin fecha, detrás de los «medio» con fecha.
                (9, Some(5)),
            ]
        );
        assert!(
            report
                .ranking
                .explanation()
                .starts_with("Orden de los aptos: interés")
        );
    }

    #[test]
    fn sin_columnas_de_orden_conserva_el_orden_de_fila() {
        let report = report_from_csv("", EIGHT).unwrap();
        assert_eq!(report.ranking, RankingRule::default());
        assert_eq!(
            report.ranking.explanation(),
            "Orden de los aptos: orden de fila, porque no hay columnas de interés ni de fecha."
        );
        // Ana (2 y 3), Luis (4 y 5), Sol, Eva; Mar y Leo no son aptos.
        assert_eq!(
            ranked(&report),
            [
                (2, Some(1)),
                (3, Some(1)),
                (4, Some(2)),
                (5, Some(2)),
                (6, Some(3)),
                (7, None),
                (8, None),
                (9, Some(4)),
            ]
        );
        // Las columnas de orden no cuentan como ausentes.
        assert!(report.missing_columns.is_empty());
    }

    #[test]
    fn solo_fecha_y_fechas_invalidas_van_al_final() {
        let csv = "correo;baja;permiso;fecha\n\
            a@example.com;no;si;2024-02-29\n\
            b@example.com;no;si;2023-02-29\n\
            c@example.com;no;si;2025-1-05\n\
            d@example.com;no;si;2025-12-31\n\
            e@example.com;no;si;31/12/2026\n";
        let report = report_from_csv("", csv).unwrap();
        assert!(!report.ranking.interest && report.ranking.date);
        assert_eq!(
            ranked(&report),
            [
                (2, Some(2)),
                (3, Some(3)),
                (4, Some(4)),
                (5, Some(1)),
                (6, Some(5))
            ]
        );
        for value in [
            "2026-13-01",
            "2026-04-31",
            "2026-00-10",
            "+026-01-01",
            "2026-01-1 ",
        ] {
            assert_eq!(parse_date(value), None, "{value}");
        }
        assert_eq!(parse_date(" 2000-02-29 "), Some((2000, 2, 29)));
    }

    #[test]
    fn el_interes_no_cambia_duplicados_y_cuenta_el_mejor_del_contacto() {
        let csv = "correo,baja,permiso,interes,fecha\n\
            a@example.com,no,si,bajo,2026-01-01\n\
            b@example.com,no,si,medio,2026-01-01\n\
            a@example.com,no,si,alto,2025-01-01\n";
        let report = report_from_csv("", csv).unwrap();
        assert_eq!(report.exact_duplicates, 1);
        assert_eq!(report.rows[2].class, ContactClass::ExactDuplicate);
        assert_eq!(ranked(&report), [(2, Some(1)), (3, Some(2)), (4, Some(1))]);
        let error =
            report_from_csv("", "correo,interes,interest\na@example.com,alto,alto\n").unwrap_err();
        assert_eq!(error.0, "Cabecera duplicada para un campo reconocido");
    }

    #[test]
    fn la_columna_estado_no_influye_en_orden_ni_elegibilidad() {
        let base =
            "correo,baja,permiso,interes\na@example.com,no,si,medio\nb@example.com,no,si,medio\n";
        let with_state = "correo,baja,permiso,interes,estado\na@example.com,no,si,medio,perdido\nb@example.com,no,si,medio,ganado\n";
        let plain = report_from_csv("", base).unwrap();
        let state = report_from_csv("", with_state).unwrap();
        assert_eq!(ranked(&plain), ranked(&state));
        assert_eq!(state.eligible_contacts, 2);
        assert_eq!(state.ranking, plain.ranking);
    }

    #[test]
    fn combinar_ordena_por_contacto_y_rompe_empates_por_lista_y_fila() {
        let first = "correo,baja,permiso\nana@example.com,no,si\neva@example.com,no,si\n";
        let second =
            "correo,baja,permiso,interes\neva@example.com,no,si,alto\nleo@example.com,no,si,bajo\n";
        let combined = combine_csv_lists(&[first, second]).unwrap();
        assert!(combined.ranking.interest && !combined.ranking.date);
        let positions: Vec<_> = combined
            .rows
            .iter()
            .map(|row| (row.origin, row.position))
            .collect();
        assert_eq!(
            positions,
            [
                (at(1, 2), Some(3)),
                (at(1, 3), Some(1)),
                (at(2, 2), Some(1)),
                (at(2, 3), Some(2)),
            ]
        );
    }

    #[test]
    fn exporta_aptos_por_puesto_con_una_fila_por_contacto_y_columnas_originales() {
        let csv = "\u{feff}Correo;Nombre;Baja;Permiso;Interés;Estado\n\
            ana@example.com;Anabel;no;si;bajo;abierto\n\
            luis@example.com;Luisón;no;si;alto;\"con; punto y coma\"\n\
            mar@example.com;Marcela;si;si;alto;ganado\n\
            ANA@example.com;Anabel;no;si;bajo;abierto\n\
            sol@example.com;Solana;no;si;medio;\"dice \"\"hola\"\"\"\n";
        let export = export_eligible_csv(csv).unwrap();
        assert_eq!(export.contacts, 3);
        assert_eq!(
            export.csv,
            "\u{feff}Correo;Nombre;Baja;Permiso;Interés;Estado\r\n\
             luis@example.com;Luisón;no;si;alto;\"con; punto y coma\"\r\n\
             sol@example.com;Solana;no;si;medio;\"dice \"\"hola\"\"\"\r\n\
             ana@example.com;Anabel;no;si;bajo;abierto\r\n"
        );
        // Repetir da exactamente la misma salida.
        assert_eq!(export_eligible_csv(csv).unwrap(), export);

        let none = export_eligible_csv("correo,baja,permiso\nana@example.com,si,si\n").unwrap();
        assert_eq!(none.contacts, 0);
        assert_eq!(none.csv, "correo,baja,permiso\r\n");
        assert_eq!(
            export_eligible_csv("nombre\nAnabel\n").unwrap_err().0,
            "Falta la columna correo"
        );
    }

    #[test]
    fn exportar_neutraliza_celdas_que_parecen_formulas() {
        for (cell, expected) in [
            ("=1+1", "'=1+1"),
            ("+34 600", "'+34 600"),
            ("-2", "'-2"),
            ("@SUMA(A1)", "'@SUMA(A1)"),
            ("\tx", "'\tx"),
            ("\rx", "'\rx"),
            ("\n=1+1", "'\n'=1+1"),
            ("＝1+1", "'＝1+1"),
            ("＋34", "'＋34"),
            ("－2", "'－2"),
            ("＠SUMA(A1)", "'＠SUMA(A1)"),
            ("x;=1+1", "x;'=1+1"),
            ("x,=1+1", "x,'=1+1"),
            ("x\t=1+1", "x\t'=1+1"),
            ("x\n=1+1", "x\n'=1+1"),
            ("x\r=1+1", "x\r'=1+1"),
            ("x;','=1+1", "x;','=1+1"),
            ("x;=1+1,\t@SUMA(A1)\n-2", "x;'=1+1,'\t'@SUMA(A1)\n'-2"),
            ("a=b", "a=b"),
            (" =1", " =1"),
            ("", ""),
        ] {
            assert_eq!(neutralize_cell(cell), expected, "{cell:?}");
        }
        let csv = "correo,nombre,baja,permiso,nota\n\
            ana@example.com,\"=HIPERVINCULO(\"\"x\"\")\",no,si,\"\tTab\"\n\
            eva@example.com,@Eva,no,si,\"\rRetorno\"\n\
            leo@example.com,-Leo,no,si,+1\n\
            sol@example.com,＝Sol,no,si,\"\n=1+1\"\n";
        let export = export_eligible_csv(csv).unwrap();
        assert_eq!(
            export.csv,
            "correo,nombre,baja,permiso,nota\r\n\
             ana@example.com,\"'=HIPERVINCULO(\"\"x\"\")\",no,si,'\tTab\r\n\
             eva@example.com,'@Eva,no,si,\"'\rRetorno\"\r\n\
             leo@example.com,'-Leo,no,si,'+1\r\n\
             sol@example.com,'＝Sol,no,si,\"'\n'=1+1\"\r\n"
        );
        let report = review_csv(csv).unwrap();
        assert_eq!(report.eligible_csv.0, export.csv);

        let separated =
            "correo,baja,permiso,nota\nana@example.com,no,si,\"x;=1+1,=2+2\t@SUMA(A1)\n-3\"\n";
        let export = export_eligible_csv(separated).unwrap();
        assert!(export.csv.contains("x;'=1+1,'=2+2\t'@SUMA(A1)\n'-3"));
        assert_eq!(review_csv(separated).unwrap().eligible_csv.0, export.csv);
    }

    fn pairs(matches: &[PossibleMatch]) -> Vec<String> {
        matches.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn marca_posible_misma_persona_sin_tocar_recuentos() {
        let csv = "correo,nombre,empresa,baja,permiso\n\
            ana@example.com,Ana Pérez,Árbol,no,si\n\
            ana.p@example.com,  ana   perez ,ARBOL,no,si\n\
            otra@example.com,Ana Pérez,Norte,no,si\n\
            sin@example.com,ANA PEREZ,,no,si\n\
            ana@example.com,Ana Pérez,Árbol,no,si\n\
            leo@example.com,,Árbol,no,si\n\
            leo2@example.com,,Árbol,no,si\n\
            mal,Ana Pérez,Árbol,no,si\n";
        let report = report_from_csv("", csv).unwrap();
        // Misma empresa (2-3), empresa vacía en una (2-5, 3-5, 4-5); empresas distintas (2-4,
        // 3-4) no. La fila 6 repite el correo de la 2: no añade parejas. Sin nombre ni correo
        // válido no se compara.
        assert_eq!(
            pairs(&report.possible_matches),
            [
                "posible misma persona: lista 1 fila 2 y lista 1 fila 3",
                "posible misma persona: lista 1 fila 2 y lista 1 fila 5",
                "posible misma persona: lista 1 fila 3 y lista 1 fila 5",
                "posible misma persona: lista 1 fila 4 y lista 1 fila 5",
            ]
        );
        assert_eq!(report.unique_contacts, 6);
        assert_eq!(report.exact_duplicates, 1);
        assert_eq!(report.eligible_contacts, 6);
        assert!(
            report
                .rows
                .iter()
                .all(|row| row.class != ContactClass::UncertainMatch)
        );
    }

    #[test]
    fn homonimos_de_empresas_distintas_no_se_marcan() {
        let csv = "correo,nombre,empresa\nana@example.com,Ana,Árbol\nana2@example.com,Ana,Norte\n";
        assert!(
            report_from_csv("", csv)
                .unwrap()
                .possible_matches
                .is_empty()
        );
        let other = "correo,nombre,empresa\nana3@example.com,ána,norte\n";
        let combined = combine_csv_lists(&[csv, other]).unwrap();
        assert_eq!(
            pairs(&combined.possible_matches),
            ["posible misma persona: lista 1 fila 3 y lista 2 fila 2"]
        );
        assert_eq!(combined.unique_contacts, 3);
        // Sin columna de empresa, toda empresa está vacía: basta el nombre.
        let no_company = "correo,nombre\nana4@example.com,Ana\n";
        assert_eq!(
            combine_csv_lists(&[csv, no_company])
                .unwrap()
                .possible_matches
                .len(),
            2
        );
    }

    #[test]
    fn muchos_homonimos_no_disparan_el_coste_y_las_parejas_tienen_tope() {
        let rows = |count: usize, company: &dyn Fn(usize) -> String| -> String {
            (0..count)
                .map(|i| format!("c{i}@example.com,Ana,{}\n", company(i)))
                .collect()
        };
        let distinct = format!(
            "correo,nombre,empresa\n{}",
            rows(50_000, &|i| format!("E{i}"))
        );
        let report = report_from_csv("", &distinct).unwrap();
        assert!(report.possible_matches.is_empty());
        assert!(!report.possible_matches_truncated);

        let same = format!("correo,nombre,empresa\n{}", rows(100, &|_| "Árbol".into()));
        let report = report_from_csv("", &same).unwrap();
        assert_eq!(report.possible_matches.len(), MAX_POSSIBLE_MATCHES);
        assert!(report.possible_matches_truncated);
        assert_eq!(report.unique_contacts, 100);
    }

    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        let hex = |bytes: [u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        // Casos 1, 2 y 6 de RFC 4231 (el 6, con clave mayor que el bloque).
        assert_eq!(
            hex(hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn stable_id_is_the_keyed_hmac_prefix_of_the_normalized_email() {
        let key = [7u8; CONTACT_ID_KEY_LEN];
        let other = [8u8; CONTACT_ID_KEY_LEN];
        let id = stable_contact_id(&key, "ana@example.com");
        assert_eq!(id.len(), 16);
        assert_eq!(id, stable_contact_id(&key, "ana@example.com"));
        assert_ne!(id, stable_contact_id(&other, "ana@example.com"));
        // Ya no es el SHA-256 sin clave del correo.
        use sha2::{Digest, Sha256};
        let unkeyed: String = Sha256::digest(b"ana@example.com")[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_ne!(id, unkeyed);

        let first = "correo,baja,permiso\nana@example.com,no,si\nno-es-correo,no,si\n";
        let second = "correo,baja,permiso\nleo@example.com,no,si\n\" ANA@Example.COM \",si,si\n";
        let report = combine_csv_lists_with_ids(&[first, second], Some(&key)).unwrap();
        let ids: Vec<_> = report.rows.iter().map(|r| r.stable_id.clone()).collect();
        let ana = Some(id);
        assert_eq!(
            ids,
            [
                ana.clone(),
                None,
                Some(stable_contact_id(&key, "leo@example.com")),
                ana
            ]
        );
        // Otra ejecución, con las listas al revés, da los mismos identificadores.
        let again = combine_csv_lists_with_ids(&[second, first], Some(&key)).unwrap();
        assert_eq!(again.rows[1].stable_id, report.rows[0].stable_id);
        // Sin clave no hay id.
        let plain = combine_csv_lists(&[first]).unwrap();
        assert!(plain.rows.iter().all(|r| r.stable_id.is_none()));
    }
}
