//! Comparación determinista de exportaciones CSV de Search Console.

use crate::campaign_report::MetricValue;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SourceRows {
    pub source: String,
    pub rows: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SearchKey {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    pub device: Option<String>,
    pub country: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct PeriodMetrics {
    pub clicks: Option<u64>,
    pub impressions: Option<u64>,
    pub ctr: MetricValue,
    pub sources: Vec<SourceRows>,
    pub duplicate_rows: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SearchComparison {
    pub key: SearchKey,
    pub previous: PeriodMetrics,
    pub current: PeriodMetrics,
    /// CTR actual menos anterior, expresado en puntos porcentuales.
    pub ctr_change_points: MetricValue,
    pub clicks_change_relative: MetricValue,
    pub small_sample: bool,
    pub high_volume_low_ctr: bool,
    pub clicks_decline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct QueryCompetition {
    pub query: String,
    pub device: Option<String>,
    pub country: Option<String>,
    pub pages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SearchReport {
    pub comparisons: Vec<SearchComparison>,
    pub total_comparisons: usize,
    pub possible_internal_competition: Vec<QueryCompetition>,
    #[serde(default)]
    pub competition_available: bool,
}

/// Caída mínima para señalarla: por debajo, una bajada es ruido normal entre periodos.
pub const DECLINE_MIN_RELATIVE: f64 = 0.2;
pub const DECLINE_MIN_CLICKS: u64 = 5;

/// Evaluaciones derivadas del informe que pueden compartir los clientes.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchEvaluation {
    pub high_volume_low_ctr: Vec<bool>,
    pub clicks_decline: Vec<bool>,
    pub unevaluated_segments: Vec<SearchSegment>,
}

pub const MAX_SEARCH_REPORT_COMPARISONS: usize = 500;
pub const MAX_SEARCH_REPORT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SearchSegment {
    pub device: Option<String>,
    pub country: Option<String>,
}

/// Evalúa CTR frente a la mediana de su segmento y caídas de clics comparables.
/// Una caída cuenta si pierde al menos [`DECLINE_MIN_CLICKS`] clics y una proporción de
/// [`DECLINE_MIN_RELATIVE`]. Se omite en muestras pequeñas o si falta un periodo.
pub fn evaluate(report: &SearchReport, volume: u64) -> SearchEvaluation {
    let mut segments: BTreeMap<(Option<String>, Option<String>), Vec<f64>> = BTreeMap::new();
    if volume > 0 {
        for row in &report.comparisons {
            if row.current.impressions.is_some_and(|n| n >= volume)
                && let MetricValue::Value(ctr) = row.current.ctr
            {
                segments
                    .entry((row.key.device.clone(), row.key.country.clone()))
                    .or_default()
                    .push(ctr);
            }
        }
    }
    let medians: BTreeMap<_, _> = segments
        .iter_mut()
        .filter(|(_, values)| values.len() >= 3)
        .map(|(key, values)| {
            values.sort_by(f64::total_cmp);
            let middle = values.len() / 2;
            let median = if values.len() % 2 == 0 {
                (values[middle - 1] + values[middle]) / 2.0
            } else {
                values[middle]
            };
            (key.clone(), median)
        })
        .collect();
    let unevaluated_segments = segments
        .iter()
        .filter(|(_, values)| values.len() < 3)
        .map(|((device, country), _)| SearchSegment {
            device: device.clone(),
            country: country.clone(),
        })
        .collect();
    let high_volume_low_ctr = report
        .comparisons
        .iter()
        .map(|row| {
            volume > 0
                && row.current.impressions.is_some_and(|n| n >= volume)
                && medians
                    .get(&(row.key.device.clone(), row.key.country.clone()))
                    .is_some_and(|median| {
                        matches!(row.current.ctr, MetricValue::Value(ctr) if ctr < median / 2.0)
                    })
        })
        .collect();
    let clicks_decline = report
        .comparisons
        .iter()
        .map(|row| {
            !row.small_sample
                && matches!(row.clicks_change_relative, MetricValue::Value(change) if change <= -DECLINE_MIN_RELATIVE)
                && matches!(
                    (row.previous.clicks, row.current.clicks),
                    (Some(before), Some(after)) if before.saturating_sub(after) >= DECLINE_MIN_CLICKS
                )
        })
        .collect();
    SearchEvaluation {
        high_volume_low_ctr,
        clicks_decline,
        unevaluated_segments,
    }
}

/// Prioriza las comparaciones señaladas y limita la respuesta del daemon.
pub fn prioritize_and_limit(report: &mut SearchReport) {
    report.comparisons.sort_by(|a, b| {
        let a_priority = a.high_volume_low_ctr || a.clicks_decline;
        let b_priority = b.high_volume_low_ctr || b.clicks_decline;
        b_priority.cmp(&a_priority).then_with(|| {
            let change = |row: &SearchComparison| {
                row.previous
                    .clicks
                    .unwrap_or(0)
                    .abs_diff(row.current.clicks.unwrap_or(0))
            };
            change(b).cmp(&change(a))
        })
    });
    report.comparisons.truncate(MAX_SEARCH_REPORT_COMPARISONS);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvReportError(pub String);

#[derive(Default)]
struct Totals {
    clicks: u64,
    clicks_seen: bool,
    clicks_missing: bool,
    impressions: u64,
    impressions_seen: bool,
    impressions_missing: bool,
    rows: Vec<usize>,
    duplicate_rows: Vec<usize>,
}

type Columns = BTreeMap<&'static str, usize>;
type Dimensions = (bool, bool, bool, bool);
type ParsedPeriod = (BTreeMap<SearchKey, Totals>, Dimensions);
const FIELDS: [(&str, &[&str]); 7] = [
    (
        "query",
        &[
            "consulta",
            "consultas",
            "consulta principal",
            "consultas principales",
            "top queries",
            "query",
            "queries",
        ],
    ),
    (
        "page",
        &[
            "pagina",
            "paginas",
            "pagina principal",
            "paginas principales",
            "top pages",
            "page",
            "pages",
        ],
    ),
    ("clicks", &["clics", "clicks"]),
    ("impressions", &["impresiones", "impressions"]),
    ("ctr", &["ctr", "% de clics", "porcentaje de clics"]),
    ("device", &["dispositivo", "device"]),
    ("country", &["pais", "country"]),
];
const REQUIRED: [&str; 2] = ["clicks", "impressions"];

/// Compara CSV anterior y actual. El umbral solo marca filas, nunca las excluye.
pub fn compare_csv(
    previous_source: &str,
    previous_csv: &str,
    current_source: &str,
    current_csv: &str,
    small_sample_threshold: u64,
) -> Result<SearchReport, CsvReportError> {
    let previous_label = file_label("anterior", previous_source);
    let current_label = file_label("actual", current_source);
    let (previous, previous_dimensions) = parse_period(previous_csv, &previous_label)?;
    let (current, current_dimensions) = parse_period(current_csv, &current_label)?;
    let (before, now) = (
        describe_dimensions(previous_dimensions),
        describe_dimensions(current_dimensions),
    );
    if before != now {
        return Err(CsvReportError(format!(
            "Los dos archivos deben traer lo mismo: el archivo {previous_label} trae {before} y el archivo {current_label} trae {now}"
        )));
    }
    if previous_dimensions != current_dimensions {
        return Err(CsvReportError(
            "Los dos archivos deben traer las mismas columnas de dispositivo y país".into(),
        ));
    }
    let mut keys = BTreeSet::new();
    keys.extend(previous.keys().cloned());
    keys.extend(current.keys().cloned());
    let comparisons: Vec<SearchComparison> = keys
        .into_iter()
        .map(|key| {
            let before = previous.get(&key);
            let after = current.get(&key);
            let previous_metrics = period_metrics(previous_source, before);
            let current_metrics = period_metrics(current_source, after);
            let previous_ctr = previous_metrics.ctr;
            let current_ctr = current_metrics.ctr;
            SearchComparison {
                key,
                ctr_change_points: difference(current_ctr, previous_ctr, 100.0),
                clicks_change_relative: relative_change(
                    current_metrics.clicks,
                    previous_metrics.clicks,
                ),
                small_sample: [before, after]
                    .into_iter()
                    .flatten()
                    .any(|t| t.impressions_seen && t.impressions < small_sample_threshold),
                high_volume_low_ctr: false,
                clicks_decline: false,
                previous: previous_metrics,
                current: current_metrics,
            }
        })
        .collect();
    let mut pages: BTreeMap<(String, Option<String>, Option<String>), BTreeSet<String>> =
        BTreeMap::new();
    for key in current.keys() {
        let Some(totals) = current.get(key) else {
            continue;
        };
        if !totals.impressions_seen || totals.impressions_missing || totals.impressions == 0 {
            continue;
        }
        pages
            .entry((
                key.query.clone().unwrap_or_default(),
                key.device.clone(),
                key.country.clone(),
            ))
            .or_default()
            .insert(key.page.clone().unwrap_or_default());
    }
    let possible_internal_competition = pages
        .into_iter()
        .filter(|(_, pages)| pages.len() >= 2)
        .map(|((query, device, country), pages)| QueryCompetition {
            query,
            device,
            country,
            pages: pages.into_iter().collect(),
        })
        .collect();
    let total_comparisons = comparisons.len();
    Ok(SearchReport {
        comparisons,
        total_comparisons,
        possible_internal_competition,
        competition_available: current_dimensions.0 && current_dimensions.1,
    })
}

fn period_metrics(source: &str, totals: Option<&Totals>) -> PeriodMetrics {
    let t = totals;
    let clicks = t.and_then(|t| (t.clicks_seen && !t.clicks_missing).then_some(t.clicks));
    let impressions =
        t.and_then(|t| (t.impressions_seen && !t.impressions_missing).then_some(t.impressions));
    let ctr = match (clicks, impressions) {
        (Some(_), Some(0)) => MetricValue::NoBase,
        (Some(c), Some(i)) => MetricValue::Value(c as f64 / i as f64),
        _ => MetricValue::Missing,
    };
    PeriodMetrics {
        clicks,
        impressions,
        ctr,
        sources: t.map_or_else(Vec::new, |t| {
            vec![SourceRows {
                source: source.into(),
                rows: t.rows.clone(),
            }]
        }),
        duplicate_rows: t.map_or_else(Vec::new, |t| t.duplicate_rows.clone()),
    }
}

fn difference(current: MetricValue, previous: MetricValue, scale: f64) -> MetricValue {
    match (current, previous) {
        (MetricValue::Value(a), MetricValue::Value(b)) => MetricValue::Value((a - b) * scale),
        (MetricValue::NoBase, _) | (_, MetricValue::NoBase) => MetricValue::NoBase,
        _ => MetricValue::Missing,
    }
}

fn relative_change(current: Option<u64>, previous: Option<u64>) -> MetricValue {
    match (current, previous) {
        (Some(_), Some(0)) => MetricValue::NoBase,
        (Some(a), Some(b)) => MetricValue::Value((a as f64 - b as f64) / b as f64),
        _ => MetricValue::Missing,
    }
}

/// Cómo se nombra un archivo en los errores. El periodo va siempre: Search Console llama igual a
/// las descargas de los dos.
fn file_label(period: &str, source: &str) -> String {
    if source.is_empty() || source == period {
        period.to_owned()
    } else {
        format!("{period} «{source}»")
    }
}

fn describe_dimensions(d: Dimensions) -> &'static str {
    match (d.0, d.1) {
        (true, false) => "búsquedas",
        (false, true) => "páginas",
        (true, true) => "búsquedas y páginas",
        _ => "ninguna dimensión",
    }
}

fn parse_period(csv: &str, source: &str) -> Result<ParsedPeriod, CsvReportError> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let delimiter = detect_delimiter(csv);
    let rows = parse_csv(csv, delimiter)
        .map_err(|error| CsvReportError(format!("Archivo {source}: {}", error.0)))?;
    let Some(header) = rows.first() else {
        return Err(CsvReportError(format!("Archivo {source}: CSV vacío")));
    };
    let columns = recognize(header)
        .map_err(|error| CsvReportError(format!("Archivo {source}: {}", error.0)))?;
    let dimensions = (
        columns.contains_key("query"),
        columns.contains_key("page"),
        columns.contains_key("device"),
        columns.contains_key("country"),
    );
    let mut totals: BTreeMap<SearchKey, Totals> = BTreeMap::new();
    for (offset, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let line = offset + 1;
        if row.len() != header.len() {
            return Err(CsvReportError(format!(
                "Archivo {source}, fila {line}: número de columnas incorrecto"
            )));
        }
        let value = |field: &str| {
            columns
                .get(field)
                .and_then(|i| row.get(*i))
                .map(|s| s.trim())
                .unwrap_or("")
        };
        for (field, name) in [("query", "consulta"), ("page", "página")] {
            if columns.contains_key(field) && value(field).is_empty() {
                return Err(CsvReportError(format!(
                    "Archivo {source}, fila {line}: la {name} no puede estar vacía"
                )));
            }
        }
        let key = SearchKey {
            query: columns
                .contains_key("query")
                .then(|| value("query").to_string()),
            page: columns
                .contains_key("page")
                .then(|| value("page").to_string()),
            device: columns
                .contains_key("device")
                .then(|| value("device").to_string()),
            country: columns
                .contains_key("country")
                .then(|| value("country").to_string()),
        };
        let totals = totals.entry(key).or_default();
        if !totals.rows.is_empty() {
            totals.duplicate_rows.push(line);
        }
        totals.rows.push(line);
        let clicks_column = columns
            .get("clicks")
            .and_then(|index| header.get(*index))
            .ok_or_else(|| CsvReportError("Falta la columna clics".into()))?;
        let impressions_column = columns
            .get("impressions")
            .and_then(|index| header.get(*index))
            .ok_or_else(|| CsvReportError("Falta la columna impresiones".into()))?;
        let clicks = optional_integer(value("clicks"), source, line, clicks_column)?;
        let impressions = optional_integer(value("impressions"), source, line, impressions_column)?;
        if let Some(column) = columns.get("ctr") {
            optional_decimal(value("ctr"), source, line, &header[*column])?;
        }
        if matches!((clicks, impressions), (Some(c), Some(i)) if c > i) {
            return Err(CsvReportError(format!(
                "Archivo {source}, fila {line}: los clics superan las impresiones"
            )));
        }
        totals.clicks_missing |= clicks.is_none();
        totals.impressions_missing |= impressions.is_none();
        if let Some(n) = clicks {
            totals.clicks = totals.clicks.checked_add(n).ok_or_else(|| {
                CsvReportError(format!(
                    "Archivo {source}, fila {line}: desbordamiento en clics"
                ))
            })?;
            totals.clicks_seen = true;
        }
        if let Some(n) = impressions {
            totals.impressions = totals.impressions.checked_add(n).ok_or_else(|| {
                CsvReportError(format!(
                    "Archivo {source}, fila {line}: desbordamiento en impresiones"
                ))
            })?;
            totals.impressions_seen = true;
        }
    }
    Ok((totals, dimensions))
}

fn optional_integer(
    value: &str,
    source: &str,
    row: usize,
    column: &str,
) -> Result<Option<u64>, CsvReportError> {
    if value.is_empty() {
        return Ok(None);
    }
    ungrouped(value)
        .and_then(|digits| digits.parse::<u64>().ok())
        .map(Some)
        .ok_or_else(|| {
            CsvReportError(format!(
                "Archivo {source}, fila {row}: «{column}» no es entero no negativo válido"
            ))
        })
}

/// Cifra sin separadores de miles. Solo se quitan si agrupan de tres en tres con un único signo:
/// «1.234» es mil doscientos treinta y cuatro, pero «12,5» no es ciento veinticinco.
fn ungrouped(value: &str) -> Option<String> {
    let Some(separator) = value.chars().find(|c| !c.is_ascii_digit()) else {
        return Some(value.to_owned());
    };
    if !matches!(separator, '.' | ',' | ' ' | '\u{a0}' | '\u{202f}') {
        return None;
    }
    let mut groups = value.split(separator);
    let first = groups.next()?;
    let digits = |group: &str| group.bytes().all(|b| b.is_ascii_digit());
    let mut plain = first.to_owned();
    if !(1..=3).contains(&first.len()) || !digits(first) {
        return None;
    }
    for group in groups {
        if group.len() != 3 || !digits(group) {
            return None;
        }
        plain.push_str(group);
    }
    Some(plain)
}

fn optional_decimal(
    value: &str,
    source: &str,
    row: usize,
    column: &str,
) -> Result<Option<f64>, CsvReportError> {
    if value.is_empty() {
        return Ok(None);
    }
    let normalized = value.trim_end_matches('%').trim().replace(',', ".");
    normalized.parse::<f64>().map(Some).map_err(|_| {
        CsvReportError(format!(
            "Archivo {source}, fila {row}: «{column}» no es un porcentaje válido"
        ))
    })
}

fn recognize(header: &[String]) -> Result<Columns, CsvReportError> {
    let mut columns = Columns::new();
    for (index, cell) in header.iter().enumerate() {
        let normalized = normalize(cell);
        if let Some((field, _)) = FIELDS
            .iter()
            .find(|(_, names)| names.contains(&normalized.as_str()))
            && columns.insert(field, index).is_some()
        {
            return Err(CsvReportError(format!(
                "Cabecera duplicada: {}",
                cell.trim()
            )));
        }
    }
    let missing: Vec<_> = REQUIRED
        .iter()
        .filter(|key| !columns.contains_key(**key))
        .copied()
        .collect();
    if !missing.is_empty() || (!columns.contains_key("query") && !columns.contains_key("page")) {
        let names = missing
            .iter()
            .map(|field| match *field {
                "clicks" => "clics",
                "impressions" => "impresiones",
                _ => *field,
            })
            .collect::<Vec<_>>();
        return Err(CsvReportError(format!(
            "Faltan columnas obligatorias: {}",
            if names.is_empty() {
                "consulta o página".into()
            } else {
                names.join(", ")
            }
        )));
    }
    Ok(columns)
}

fn normalize(value: &str) -> String {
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

fn detect_delimiter(csv: &str) -> char {
    let line = csv.lines().next().unwrap_or("");
    if line.matches(';').count() > line.matches(',').count() {
        ';'
    } else {
        ','
    }
}

fn parse_csv(csv: &str, delimiter: char) -> Result<Vec<Vec<String>>, CsvReportError> {
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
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
        return Err(CsvReportError("CSV con comillas sin cerrar".into()));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn csv(body: &str) -> String {
        format!("consulta,página,clics,impresiones,dispositivo,país\n{body}")
    }

    #[test]
    fn compara_ctr_cambio_relativo_y_paginas_con_datos_ficticios() {
        let previous = csv("\"mejor café\",https://example.com/a,20,500,desktop,ES\n");
        let current = csv(
            "\"mejor café\",https://example.com/a,10,500,desktop,ES\n\"mejor café\",https://example.com/b,5,100,desktop,ES\n",
        );
        let report = compare_csv("antes.csv", &previous, "ahora.csv", &current, 600).unwrap();
        let a = report
            .comparisons
            .iter()
            .find(|r| r.key.page.as_deref().is_some_and(|p| p.ends_with("/a")))
            .unwrap();
        assert_eq!(a.previous.ctr, MetricValue::Value(0.04));
        assert_eq!(a.current.ctr, MetricValue::Value(0.02));
        assert_eq!(a.ctr_change_points, MetricValue::Value(-2.0));
        assert_eq!(a.clicks_change_relative, MetricValue::Value(-0.5));
        assert!(a.small_sample);
        assert_eq!(a.previous.sources[0].rows, [2]);
        assert_eq!(report.possible_internal_competition[0].pages.len(), 2);
        let only_current = report
            .comparisons
            .iter()
            .find(|r| r.key.page.as_deref().is_some_and(|p| p.ends_with("/b")))
            .unwrap();
        assert_eq!(only_current.previous.ctr, MetricValue::Missing);
        assert_eq!(only_current.clicks_change_relative, MetricValue::Missing);
    }

    #[test]
    fn conserva_ausencias_ceros_y_suma_duplicados_antes_del_ctr() {
        let previous = csv("q,https://example.com/a,,0,desktop,ES\n");
        let current = csv(
            "q,https://example.com/a,2,100,desktop,ES\nq,https://example.com/a,3,100,desktop,ES\n",
        );
        let report = compare_csv("p.csv", &previous, "c.csv", &current, 0).unwrap();
        assert_eq!(report.comparisons[0].previous.clicks, None);
        assert_eq!(report.comparisons[0].previous.ctr, MetricValue::Missing);
        assert_eq!(report.comparisons[0].current.clicks, Some(5));
        assert_eq!(report.comparisons[0].current.ctr, MetricValue::Value(0.025));
        assert_eq!(report.comparisons[0].current.duplicate_rows, [3]);
    }

    #[test]
    fn acepta_exportaciones_de_busquedas_paginas_y_ambas_dimensiones() {
        for (header, expected_query, expected_page) in [
            (
                "Top queries;Clicks;Impressions;CTR\nq;\"1.234\";2.000;\"1,5 %\"\n",
                true,
                false,
            ),
            (
                "Top pages;Clicks;Impressions;CTR\nhttps://example.test/a;10;100;10 %\n",
                false,
                true,
            ),
            (
                "Query;Page;Clicks;Impressions\nq;https://example.test/a;10;100\n",
                true,
                true,
            ),
        ] {
            let report = compare_csv("antes", header, "ahora", header, 0).unwrap();
            let key = &report.comparisons[0].key;
            assert_eq!(key.query.is_some(), expected_query);
            assert_eq!(key.page.is_some(), expected_page);
            assert_eq!(
                report.comparisons[0].previous.clicks,
                Some(if header.contains("1.234") || header.contains("2.000") {
                    1234
                } else {
                    10
                })
            );
        }
    }

    #[test]
    fn lee_la_descarga_en_espanol_y_no_confunde_decimales_con_miles() {
        let csv = |clicks: &str| {
            format!(
                "Consultas principales,Clics,Impresiones,CTR,Posición\nzapatos,{clicks},\"12.345\",\"0,5 %\",\"3,2\"\n"
            )
        };
        let report = compare_csv("Consultas.csv", &csv("50"), "Consultas.csv", &csv("40"), 0);
        let report = report.unwrap();
        assert_eq!(report.comparisons[0].current.impressions, Some(12_345));
        assert!(!report.competition_available);

        for bad in ["\"12,5\"", "1.2345", "\"1.234,56\"", "-3", "1..234", ".123"] {
            let error = compare_csv("Consultas.csv", &csv("50"), "Consultas.csv", &csv(bad), 0)
                .unwrap_err();
            assert!(
                error
                    .0
                    .starts_with("Archivo actual «Consultas.csv», fila 2"),
                "{bad}: {}",
                error.0
            );
        }
        let empty = "Páginas principales,Clics,Impresiones\n,1,10\n";
        let error = compare_csv("anterior", empty, "actual", empty, 0).unwrap_err();
        assert!(
            error.0.starts_with("Archivo anterior, fila 2"),
            "{}",
            error.0
        );
    }

    #[test]
    fn rechaza_periodos_con_dimensiones_distintas_e_identifica_archivos() {
        let error = compare_csv(
            "busquedas.csv",
            "Query;Clicks;Impressions\nq;1;10\n",
            "paginas.csv",
            "Page;Clicks;Impressions\nhttps://example.test;1;10\n",
            0,
        )
        .unwrap_err();
        assert!(
            error
                .0
                .contains("archivo anterior «busquedas.csv» trae búsquedas")
        );
        assert!(
            error
                .0
                .contains("archivo actual «paginas.csv» trae páginas")
        );
    }

    #[test]
    fn acepta_bom_separador_punto_y_coma_comillas_acentos_y_detecta_filas_erroneas() {
        let before = "\u{feff}Consulta;Página;Clics;Impresiones\r\n\"café; molido\";https://example.com/a;1;10\r\n";
        let after =
            "consulta;pagina;clics;impresiones\n\"café; molido\";https://example.com/a;0;0\n";
        let report = compare_csv("p.csv", before, "a.csv", after, 10).unwrap();
        assert_eq!(report.comparisons[0].current.ctr, MetricValue::NoBase);
        let error = compare_csv(
            "p.csv",
            "consulta,página,clics,impresiones\nq,https://example.com/a,-1,2\n",
            "a.csv",
            after,
            0,
        )
        .unwrap_err();
        assert!(error.0.contains("Archivo anterior «p.csv», fila 2"));
    }

    #[test]
    fn filtrar_por_dispositivo_mantiene_la_formula_y_rechaza_cabecera_duplicada() {
        let previous = csv(
            "q,https://example.com/a,20,500,desktop,ES\nq,https://example.com/a,8,200,mobile,ES\n",
        );
        let current = csv(
            "q,https://example.com/a,10,500,desktop,ES\nq,https://example.com/a,4,200,mobile,ES\n",
        );
        let report = compare_csv("p.csv", &previous, "a.csv", &current, 0).unwrap();
        let desktop = report
            .comparisons
            .iter()
            .find(|r| r.key.device.as_deref() == Some("desktop"))
            .unwrap();
        assert_eq!(desktop.current.ctr, MetricValue::Value(0.02));
        let duplicated = "query,consulta,page,clicks,impressions\nq,q,https://example.com,1,1\n";
        assert!(
            compare_csv("p", duplicated, "a", duplicated, 0)
                .unwrap_err()
                .0
                .contains("Cabecera duplicada")
        );
    }

    #[test]
    fn exige_las_mismas_columnas_opcionales_y_nombra_obligatorias_en_espanol() {
        let with_device =
            "consulta,página,clics,impresiones,dispositivo\nq,https://example.com/a,1,2,móvil\n";
        let without_device = "consulta,página,clics,impresiones\nq,https://example.com/a,1,2\n";
        let error = compare_csv("p", with_device, "a", without_device, 0).unwrap_err();
        assert_eq!(
            error.0,
            "Los dos archivos deben traer las mismas columnas de dispositivo y país"
        );
        let missing =
            compare_csv("p", "consulta,página\nq,x\n", "a", without_device, 0).unwrap_err();
        assert!(missing.0.contains("clics, impresiones"));
    }

    #[test]
    fn acepta_cabeceras_plurales_y_rechaza_clics_mayores_que_impresiones_con_fila() {
        let previous = "queries,pages,clicks,impressions\nq,https://example.com/a,1,2\n";
        let current = "consultas,páginas,clics,impresiones\nq,https://example.com/a,1,2\n";
        assert!(compare_csv("p", previous, "a", current, 0).is_ok());
        let impossible = "consultas,páginas,clics,impresiones\nq,https://example.com/a,3,2\n";
        let error = compare_csv("p", impossible, "a", current, 0).unwrap_err();
        assert!(
            error.0.contains("Archivo anterior «p», fila 2")
                && error.0.contains("clics superan las impresiones")
        );
    }

    #[test]
    fn no_marca_competencia_entre_segmentos_de_dispositivo_o_pais_disjuntos() {
        let current = csv(
            "q,https://example.com/desktop,1,10,desktop,ES\nq,https://example.com/mobile,1,10,mobile,ES\nq,https://example.com/fr,1,10,desktop,FR\n",
        );
        let report = compare_csv("p", &current, "a", &current, 0).unwrap();
        assert!(report.possible_internal_competition.is_empty());

        let same_segment = csv(
            "q,https://example.com/a,1,10,desktop,ES\nq,https://example.com/b,1,10,desktop,ES\n",
        );
        let report = compare_csv("p", &same_segment, "a", &same_segment, 0).unwrap();
        assert_eq!(report.possible_internal_competition.len(), 1);
        let competition = &report.possible_internal_competition[0];
        assert_eq!(competition.device.as_deref(), Some("desktop"));
        assert_eq!(competition.country.as_deref(), Some("ES"));
        assert_eq!(competition.pages.len(), 2);
    }

    #[test]
    fn excluye_paginas_sin_impresiones_conocidas_o_con_cero_de_competencia() {
        let current = csv(
            "q,https://example.com/a,1,10,desktop,ES\nq,https://example.com/b,0,0,desktop,ES\nq,https://example.com/c,1,,desktop,ES\nq,https://example.com/d,1,10,desktop,ES\n",
        );
        let report = compare_csv("p", &current, "a", &current, 0).unwrap();
        assert_eq!(report.possible_internal_competition.len(), 1);
        assert_eq!(
            report.possible_internal_competition[0].pages,
            ["https://example.com/a", "https://example.com/d"]
        );
    }

    #[test]
    fn evalua_caida_comparable_mediana_y_omite_muestra_pequena_o_periodo_ausente() {
        let previous = csv(
            "q,https://example.com/a,20,500,desktop,ES\nq,https://example.com/b,10,500,desktop,ES\nq,https://example.com/c,10,500,desktop,ES\n",
        );
        let current = csv(
            "q,https://example.com/a,10,500,desktop,ES\nq,https://example.com/b,10,500,desktop,ES\nq,https://example.com/c,10,500,desktop,ES\nq,https://example.com/d,1,10,desktop,ES\n",
        );
        let report = compare_csv("p", &previous, "a", &current, 100).unwrap();
        let evaluation = evaluate(&report, 100);
        let index = report
            .comparisons
            .iter()
            .position(|row| row.key.page.as_deref().is_some_and(|p| p.ends_with("/a")))
            .unwrap();
        assert_eq!(
            report.comparisons[index].clicks_change_relative,
            MetricValue::Value(-0.5)
        );
        assert!(evaluation.clicks_decline[index]);
        let small = report
            .comparisons
            .iter()
            .position(|row| row.key.page.as_deref().is_some_and(|p| p.ends_with("/d")))
            .unwrap();
        assert!(!evaluation.clicks_decline[small]);

        // Una bajada leve, o de muy pocos clics, no es una caída.
        for (before, after, expected) in [(1000, 999, false), (4, 1, false), (100, 80, true)] {
            let report = compare_csv(
                "p",
                &csv(&format!(
                    "q,https://example.com/a,{before},5000,desktop,ES\n"
                )),
                "a",
                &csv(&format!(
                    "q,https://example.com/a,{after},5000,desktop,ES\n"
                )),
                100,
            )
            .unwrap();
            assert_eq!(
                evaluate(&report, 100).clicks_decline[0],
                expected,
                "{before} a {after}"
            );
        }
        assert!(!evaluation.high_volume_low_ctr[small]);
    }

    #[test]
    fn umbral_pequeno_y_volumen_alto_son_independientes() {
        for threshold in [100, 1000] {
            let report = compare_csv(
                "p",
                "query,page,clicks,impressions\nconsulta,https://example.com/a,20,500\n",
                "a",
                "query,page,clicks,impressions\nconsulta,https://example.com/a,10,500\n",
                threshold,
            )
            .unwrap();
            let evaluation = evaluate(&report, 1000);
            assert_eq!(evaluation.clicks_decline[0], threshold == 100);
            assert!(!evaluation.high_volume_low_ctr[0]);
            assert_eq!(report.comparisons[0].small_sample, threshold == 1000);
            assert_eq!(report.comparisons[0].key.query.as_deref(), Some("consulta"));
        }
    }

    #[test]
    fn evaluate_no_reordena_ni_recorta_las_filas_de_la_cli() {
        let mut csv = String::from("query,page,clicks,impressions\n");
        for index in 0..600 {
            csv.push_str(&format!("q{index:03},https://example.com/{index},10,500\n"));
        }
        let report = compare_csv("p", &csv, "a", &csv, 100).unwrap();
        let _evaluation = evaluate(&report, 1000);
        assert_eq!(report.total_comparisons, 600);
        assert_eq!(report.comparisons.len(), 600);
        assert_eq!(
            report.comparisons.first().unwrap().key.query.as_deref(),
            Some("q000")
        );
        assert_eq!(
            report.comparisons.last().unwrap().key.query.as_deref(),
            Some("q599")
        );
    }
}
