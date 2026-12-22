//! Comparación determinista de exportaciones CSV de Search Console.

use crate::campaign_report::MetricValue;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRows {
    pub source: String,
    pub rows: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SearchKey {
    pub query: String,
    pub page: String,
    pub device: Option<String>,
    pub country: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeriodMetrics {
    pub clicks: Option<u64>,
    pub impressions: Option<u64>,
    pub ctr: MetricValue,
    pub sources: Vec<SourceRows>,
    pub duplicate_rows: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchComparison {
    pub key: SearchKey,
    pub previous: PeriodMetrics,
    pub current: PeriodMetrics,
    /// CTR actual menos anterior, expresado en puntos porcentuales.
    pub ctr_change_points: MetricValue,
    pub clicks_change_relative: MetricValue,
    pub small_sample: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryCompetition {
    pub query: String,
    pub device: Option<String>,
    pub country: Option<String>,
    pub pages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchReport {
    pub comparisons: Vec<SearchComparison>,
    pub possible_internal_competition: Vec<QueryCompetition>,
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct SearchSegment {
    pub device: Option<String>,
    pub country: Option<String>,
}

/// Evalúa CTR frente a la mediana de su segmento y caídas de clics comparables.
/// Una caída cuenta si pierde al menos [`DECLINE_MIN_CLICKS`] clics y una proporción de
/// [`DECLINE_MIN_RELATIVE`]. Se omite en muestras pequeñas y si falta un periodo.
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
type Dimensions = (bool, bool);
type ParsedPeriod = (BTreeMap<SearchKey, Totals>, Dimensions);
const FIELDS: [(&str, &[&str]); 6] = [
    ("query", &["consulta", "consultas", "query", "queries"]),
    ("page", &["pagina", "paginas", "page", "pages"]),
    ("clicks", &["clics", "clicks"]),
    ("impressions", &["impresiones", "impressions"]),
    ("device", &["dispositivo", "device"]),
    ("country", &["pais", "country"]),
];
const REQUIRED: [&str; 4] = ["query", "page", "clicks", "impressions"];

/// Compara CSV anterior y actual. El umbral solo marca filas, nunca las excluye.
pub fn compare_csv(
    previous_source: &str,
    previous_csv: &str,
    current_source: &str,
    current_csv: &str,
    impressions_threshold: u64,
) -> Result<SearchReport, CsvReportError> {
    let (previous, previous_dimensions) = parse_period(previous_csv)?;
    let (current, current_dimensions) = parse_period(current_csv)?;
    if previous_dimensions != current_dimensions {
        return Err(CsvReportError(
            "Los dos archivos deben traer las mismas columnas de dispositivo y país".into(),
        ));
    }
    let mut keys = BTreeSet::new();
    keys.extend(previous.keys().cloned());
    keys.extend(current.keys().cloned());
    let comparisons = keys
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
                    .any(|t| t.impressions_seen && t.impressions < impressions_threshold),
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
            .entry((key.query.clone(), key.device.clone(), key.country.clone()))
            .or_default()
            .insert(key.page.clone());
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
    Ok(SearchReport {
        comparisons,
        possible_internal_competition,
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

fn parse_period(csv: &str) -> Result<ParsedPeriod, CsvReportError> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let delimiter = detect_delimiter(csv);
    let rows = parse_csv(csv, delimiter)?;
    let Some(header) = rows.first() else {
        return Err(CsvReportError("CSV vacío".into()));
    };
    let columns = recognize(header)?;
    let dimensions = (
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
                "Fila {line}: número de columnas incorrecto"
            )));
        }
        let value = |field: &str| {
            columns
                .get(field)
                .and_then(|i| row.get(*i))
                .map(|s| s.trim())
                .unwrap_or("")
        };
        let query = value("query");
        let page = value("page");
        if query.is_empty() || page.is_empty() {
            return Err(CsvReportError(format!(
                "Fila {line}: consulta y página no pueden estar vacías"
            )));
        }
        let key = SearchKey {
            query: query.into(),
            page: page.into(),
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
        let clicks = optional_integer(value("clicks"), line, clicks_column)?;
        let impressions = optional_integer(value("impressions"), line, impressions_column)?;
        if matches!((clicks, impressions), (Some(c), Some(i)) if c > i) {
            return Err(CsvReportError(format!(
                "Fila {line}: los clics superan las impresiones"
            )));
        }
        totals.clicks_missing |= clicks.is_none();
        totals.impressions_missing |= impressions.is_none();
        if let Some(n) = clicks {
            totals.clicks = totals
                .clicks
                .checked_add(n)
                .ok_or_else(|| CsvReportError(format!("Fila {line}: desbordamiento en clics")))?;
            totals.clicks_seen = true;
        }
        if let Some(n) = impressions {
            totals.impressions = totals.impressions.checked_add(n).ok_or_else(|| {
                CsvReportError(format!("Fila {line}: desbordamiento en impresiones"))
            })?;
            totals.impressions_seen = true;
        }
    }
    Ok((totals, dimensions))
}

fn optional_integer(value: &str, row: usize, column: &str) -> Result<Option<u64>, CsvReportError> {
    if value.is_empty() {
        return Ok(None);
    }
    value.parse::<u64>().map(Some).map_err(|_| {
        CsvReportError(format!(
            "Fila {row}: «{column}» no es entero no negativo válido"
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
    if !missing.is_empty() {
        let names = missing
            .iter()
            .map(|field| match *field {
                "query" => "consulta",
                "page" => "página",
                "clicks" => "clics",
                "impressions" => "impresiones",
                _ => *field,
            })
            .collect::<Vec<_>>();
        return Err(CsvReportError(format!(
            "Faltan columnas obligatorias: {}",
            names.join(", ")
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
            .find(|r| r.key.page.ends_with("/a"))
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
            .find(|r| r.key.page.ends_with("/b"))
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
        assert!(error.0.contains("Fila 2"));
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
        assert!(error.0.contains("Fila 2") && error.0.contains("clics superan las impresiones"));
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
            .position(|row| row.key.page.ends_with("/a"))
            .unwrap();
        assert_eq!(
            report.comparisons[index].clicks_change_relative,
            MetricValue::Value(-0.5)
        );
        assert!(evaluation.clicks_decline[index]);
        let small = report
            .comparisons
            .iter()
            .position(|row| row.key.page.ends_with("/d"))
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
                evaluate(&report, 100).clicks_decline,
                [expected],
                "{before} a {after}"
            );
        }
        assert!(!evaluation.high_volume_low_ctr[small]);
    }
}
