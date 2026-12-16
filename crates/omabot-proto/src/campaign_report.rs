//! Cálculo determinista y local de métricas de campaña desde CSV.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Celda numérica de una métrica: la ausencia de dato se conserva aparte del cero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "estado", content = "valor", rename_all = "snake_case")]
pub enum MetricValue {
    Value(f64),
    NoBase,
    Missing,
}

/// Rango inclusivo de filas del CSV original (la cabecera es la fila 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRange {
    pub source: String,
    pub first_row: usize,
    pub last_row: usize,
}

/// Totales para un grupo de campaña y moneda. `campaign: None` representa «sin campaña».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CampaignMetrics {
    pub campaign: Option<String>,
    /// `false` indica que el CSV no informó el nombre de campaña.
    pub campaign_reported: bool,
    pub date_start: String,
    pub date_end: String,
    pub currency: String,
    pub impressions: Option<u64>,
    pub clicks: Option<u64>,
    pub conversions: Option<u64>,
    pub spend: Option<f64>,
    pub revenue: Option<f64>,
    pub ctr: MetricValue,
    pub click_conversion_rate: MetricValue,
    pub cpa: MetricValue,
    pub roas: MetricValue,
    pub sources: Vec<SourceRange>,
    pub incomplete_days: Vec<String>,
    pub duplicate_rows: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvReportError(pub String);

#[derive(Default)]
struct Totals {
    impressions: u64,
    impressions_seen: bool,
    impressions_missing: bool,
    clicks: u64,
    clicks_seen: bool,
    clicks_missing: bool,
    conversions: u64,
    conversions_seen: bool,
    conversions_missing: bool,
    spend_cents: u64,
    spend_seen: bool,
    spend_missing: bool,
    revenue_cents: u64,
    revenue_seen: bool,
    revenue_missing: bool,
    rows: Vec<usize>,
    missing_days: BTreeSet<String>,
    date_start: String,
    date_end: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CampaignKey {
    campaign: Option<String>,
    currency: String,
}

/// Interpreta CSV con cabeceras `date,impressions,clicks,conversions,spend,revenue,currency`.
/// Agrupa solo por campaña y moneda; no combina etiquetas de periodo distintas.
/// Acepta formato monetario español con `;` y formato decimal con `.` con `,`.
pub fn report_from_csv(source: &str, csv: &str) -> Result<Vec<CampaignMetrics>, CsvReportError> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let delimiter = detect_delimiter(csv);
    let rows = parse_csv(csv, delimiter)?;
    let Some(header) = rows.first() else {
        return Err(CsvReportError("CSV vacío".into()));
    };
    let mut indexes = BTreeMap::new();
    for (index, name) in header.iter().enumerate() {
        let name = name.trim().to_ascii_lowercase();
        if indexes.insert(name.clone(), index).is_some() {
            return Err(CsvReportError(format!("Cabecera duplicada: {name}")));
        }
    }
    for required in ["date", "currency"] {
        if !indexes.contains_key(required) {
            return Err(CsvReportError(format!("Falta la columna {required}")));
        }
    }
    let mut groups: BTreeMap<CampaignKey, Totals> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut duplicates: BTreeMap<CampaignKey, Vec<usize>> = BTreeMap::new();
    let mut periods = BTreeSet::new();
    for (offset, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        if row.len() != header.len() {
            return Err(CsvReportError(format!(
                "Fila {}: número de columnas incorrecto",
                offset + 1
            )));
        }
        let row_number = offset + 1;
        let currency = cell(row, &indexes, "currency").trim().to_ascii_uppercase();
        let date = cell(row, &indexes, "date").trim().to_string();
        if currency.is_empty() || date.is_empty() {
            return Err(CsvReportError(format!(
                "Fila {row_number}: fecha o moneda vacía"
            )));
        }
        if !valid_iso_date(&date) {
            return Err(CsvReportError(format!(
                "Fila {row_number}: date debe usar AAAA-MM-DD"
            )));
        }
        if indexes.contains_key("period") {
            let period = cell(row, &indexes, "period").trim();
            if !period.is_empty() {
                periods.insert(period.to_string());
                if periods.len() > 1 {
                    return Err(CsvReportError(
                        "CSV con varios periodos: la comparación de periodos no está incluida en este corte".into(),
                    ));
                }
            }
        }
        let campaign = indexes
            .get("campaign")
            .and_then(|index| row.get(*index))
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let key = CampaignKey { campaign, currency };
        // Las filas exactamente repetidas se contabilizan una vez y quedan trazadas.
        if !seen.insert((key.clone(), row.clone())) {
            duplicates.entry(key).or_default().push(row_number);
            continue;
        }
        let totals = groups.entry(key).or_default();
        if totals.date_start.is_empty() || date < totals.date_start {
            totals.date_start = date.clone();
        }
        if date > totals.date_end {
            totals.date_end = date.clone();
        }
        totals.rows.push(row_number);
        let impressions = optional_integer(row, &indexes, "impressions", delimiter, row_number)?;
        let clicks = optional_integer(row, &indexes, "clicks", delimiter, row_number)?;
        let conversions = optional_integer(row, &indexes, "conversions", delimiter, row_number)?;
        let spend = optional_money_cents(row, &indexes, "spend", delimiter, row_number)?;
        let revenue = optional_money_cents(row, &indexes, "revenue", delimiter, row_number)?;
        totals.impressions_missing |= impressions.is_none();
        totals.clicks_missing |= clicks.is_none();
        totals.conversions_missing |= conversions.is_none();
        totals.spend_missing |= spend.is_none();
        totals.revenue_missing |= revenue.is_none();
        add_integer_total(
            &mut totals.impressions,
            &mut totals.impressions_seen,
            impressions,
            row_number,
            "impressions",
        )?;
        add_integer_total(
            &mut totals.clicks,
            &mut totals.clicks_seen,
            clicks,
            row_number,
            "clicks",
        )?;
        add_integer_total(
            &mut totals.conversions,
            &mut totals.conversions_seen,
            conversions,
            row_number,
            "conversions",
        )?;
        add_integer_total(
            &mut totals.spend_cents,
            &mut totals.spend_seen,
            spend,
            row_number,
            "spend",
        )?;
        add_integer_total(
            &mut totals.revenue_cents,
            &mut totals.revenue_seen,
            revenue,
            row_number,
            "revenue",
        )?;
        if impressions.is_none()
            || clicks.is_none()
            || conversions.is_none()
            || spend.is_none()
            || revenue.is_none()
        {
            totals.missing_days.insert(date);
        }
    }
    Ok(groups
        .into_iter()
        .map(|(key, t)| {
            let impressions =
                (t.impressions_seen && !t.impressions_missing).then_some(t.impressions);
            let clicks = (t.clicks_seen && !t.clicks_missing).then_some(t.clicks);
            let conversions =
                (t.conversions_seen && !t.conversions_missing).then_some(t.conversions);
            let spend_cents = (t.spend_seen && !t.spend_missing).then_some(t.spend_cents);
            let revenue_cents = (t.revenue_seen && !t.revenue_missing).then_some(t.revenue_cents);
            let spend = spend_cents.map(|value| value as f64 / 100.0);
            let revenue = revenue_cents.map(|value| value as f64 / 100.0);
            let duplicate_rows = duplicates.remove(&key).unwrap_or_default();
            CampaignMetrics {
                campaign_reported: key.campaign.is_some(),
                campaign: key.campaign,
                date_start: t.date_start,
                date_end: t.date_end,
                currency: key.currency,
                impressions,
                clicks,
                conversions,
                spend,
                revenue,
                ctr: ratio(clicks, impressions),
                click_conversion_rate: ratio(conversions, clicks),
                cpa: match (spend, conversions) {
                    (Some(_), Some(0)) => MetricValue::NoBase,
                    (Some(a), Some(b)) => MetricValue::Value(a / b as f64),
                    _ => MetricValue::Missing,
                },
                roas: match (revenue, spend) {
                    (Some(_), Some(0.0)) => MetricValue::NoBase,
                    (Some(a), Some(b)) => MetricValue::Value(a / b),
                    _ => MetricValue::Missing,
                },
                sources: ranges(source, &t.rows),
                incomplete_days: t.missing_days.into_iter().collect(),
                duplicate_rows,
            }
        })
        .collect())
}

fn add_integer_total(
    total: &mut u64,
    seen: &mut bool,
    value: Option<u64>,
    row: usize,
    field: &str,
) -> Result<(), CsvReportError> {
    if let Some(value) = value {
        *total = total.checked_add(value).ok_or_else(|| {
            CsvReportError(format!("Fila {row}: desbordamiento al sumar {field}"))
        })?;
        *seen = true;
    }
    Ok(())
}

fn optional_money_cents(
    row: &[String],
    indexes: &BTreeMap<String, usize>,
    key: &str,
    delimiter: char,
    row_number: usize,
) -> Result<Option<u64>, CsvReportError> {
    let value = cell(row, indexes, key).trim();
    if value.is_empty() {
        return Ok(None);
    }
    let invalid = || {
        CsvReportError(format!(
            "Fila {row_number}: {key} tiene formato monetario inválido"
        ))
    };
    let (decimal_separator, grouping_separator) = match delimiter {
        ',' => ('.', ','),
        ';' => (',', '.'),
        _ => return Err(invalid()),
    };
    let (whole, fractional) = match value.split_once(decimal_separator) {
        Some((whole, fractional)) => (whole, Some(fractional)),
        None => (value, None),
    };
    if let Some(part) = fractional {
        if part.len() > 2 {
            return Err(CsvReportError(format!(
                "Fila {row_number}: {key} tiene más de dos cifras decimales"
            )));
        }
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
    }
    let whole_digits = if whole.contains(grouping_separator) {
        let groups: Vec<_> = whole.split(grouping_separator).collect();
        if groups.is_empty()
            || groups[0].is_empty()
            || groups[0].len() > 3
            || !groups[0].bytes().all(|b| b.is_ascii_digit())
            || groups
                .iter()
                .skip(1)
                .any(|group| group.len() != 3 || !group.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(invalid());
        }
        groups.concat()
    } else {
        if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        whole.to_string()
    };
    let major = whole_digits.parse::<u64>().map_err(|_| invalid())?;
    let fraction = match fractional {
        Some(digits) if digits.len() == 1 => digits.parse::<u64>().map_err(|_| invalid())? * 10,
        Some(digits) => digits.parse::<u64>().map_err(|_| invalid())?,
        None => 0,
    };
    let cents = major
        .checked_mul(100)
        .and_then(|amount| amount.checked_add(fraction))
        .ok_or_else(invalid)?;
    Ok(Some(cents))
}

fn valid_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, byte)| matches!(i, 4 | 7) || byte.is_ascii_digit())
    {
        return false;
    }
    let Ok(year) = value[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = value[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = value[8..10].parse::<u32>() else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    day > 0 && day <= days
}

fn ratio(numerator: Option<u64>, denominator: Option<u64>) -> MetricValue {
    match (numerator, denominator) {
        (Some(_), Some(0)) => MetricValue::NoBase,
        (Some(a), Some(b)) => MetricValue::Value(a as f64 / b as f64),
        _ => MetricValue::Missing,
    }
}

fn ranges(source: &str, rows: &[usize]) -> Vec<SourceRange> {
    let Some(&first) = rows.first() else {
        return Vec::new();
    };
    let mut output = Vec::new();
    let (mut start, mut end) = (first, first);
    for &row in rows.iter().skip(1) {
        if row == end + 1 {
            end = row;
        } else {
            output.push(SourceRange {
                source: source.into(),
                first_row: start,
                last_row: end,
            });
            (start, end) = (row, row);
        }
    }
    output.push(SourceRange {
        source: source.into(),
        first_row: start,
        last_row: end,
    });
    output
}

fn cell<'a>(row: &'a [String], indexes: &BTreeMap<String, usize>, key: &str) -> &'a str {
    indexes
        .get(key)
        .and_then(|i| row.get(*i))
        .map(String::as_str)
        .unwrap_or("")
}

fn optional_integer(
    row: &[String],
    indexes: &BTreeMap<String, usize>,
    key: &str,
    _delimiter: char,
    number: usize,
) -> Result<Option<u64>, CsvReportError> {
    let value = cell(row, indexes, key).trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse()
        .map(Some)
        .map_err(|_| CsvReportError(format!("Fila {number}: {key} no es entero válido")))
}

fn detect_delimiter(csv: &str) -> char {
    let first = csv.lines().next().unwrap_or("");
    let semicolons = first.matches(';').count();
    let commas = first.matches(',').count();
    if semicolons > commas { ';' } else { ',' }
}

fn parse_csv(csv: &str, delimiter: char) -> Result<Vec<Vec<String>>, CsvReportError> {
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
            c if c == delimiter && !quoted => {
                row.push(std::mem::take(&mut field));
            }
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

    fn metric(value: MetricValue) -> f64 {
        match value {
            MetricValue::Value(v) => v,
            other => panic!("métrica inesperada: {other:?}"),
        }
    }

    #[test]
    fn calcula_metricas_agregadas_con_fuente_y_filas_de_peso_distinto() {
        let csv = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,200,20,2,40,120,EUR\n2026-01-02,800,20,2,40,120,EUR\n";
        let report = report_from_csv("ventas.csv", csv).unwrap();
        let m = &report[0];
        assert_eq!(metric(m.ctr), 0.04);
        assert_eq!(metric(m.click_conversion_rate), 0.1);
        assert_eq!(metric(m.cpa), 20.0);
        assert_eq!(metric(m.roas), 3.0);
        assert_eq!(m.campaign, None);
        assert!(!m.campaign_reported);
        assert_eq!(m.date_start, "2026-01-01");
        assert_eq!(m.date_end, "2026-01-02");
        assert_eq!(
            m.sources,
            vec![SourceRange {
                source: "ventas.csv".into(),
                first_row: 2,
                last_row: 3
            }]
        );
        assert_eq!(report_from_csv("ventas.csv", csv).unwrap(), report);
    }

    #[test]
    fn conserva_ceros_ausencias_dias_incompletos_y_detecta_duplicados() {
        let csv = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,0,0,0,0,0,EUR\n2026-01-02,10,,0,5,,EUR\n2026-01-02,10,,0,5,,EUR\n";
        let m = &report_from_csv("fuente.csv", csv).unwrap()[0];
        assert_eq!(m.ctr, MetricValue::Missing);
        assert_eq!(m.click_conversion_rate, MetricValue::Missing);
        assert_eq!(m.cpa, MetricValue::NoBase);
        assert_eq!(m.roas, MetricValue::Missing);
        assert_eq!(m.clicks, None);
        assert_eq!(m.incomplete_days, ["2026-01-02"]);
        assert_eq!(m.duplicate_rows, [4]);

        let zero = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-03,0,0,0,0,0,EUR\n";
        let m = &report_from_csv("cero.csv", zero).unwrap()[0];
        assert_eq!(m.ctr, MetricValue::NoBase);
        assert_eq!(m.click_conversion_rate, MetricValue::NoBase);
        assert_eq!(m.cpa, MetricValue::NoBase);
        assert_eq!(m.roas, MetricValue::NoBase);
    }

    #[test]
    fn decimal_coma_y_monedas_separadas() {
        let csv = "date;impressions;clicks;conversions;spend;revenue;currency\n2026-01-01;100;4;1;20,00;60,00;EUR\n2026-01-01;100;4;1;20,00;60,00;USD\n";
        let report = report_from_csv("monedas.csv", csv).unwrap();
        assert_eq!(report.len(), 2);
        assert_eq!(report[0].currency, "EUR");
        assert_eq!(report[1].currency, "USD");
        assert_eq!(report[0].spend, Some(20.0));
        assert_eq!(metric(report[0].roas), 3.0);
    }

    #[test]
    fn agrupa_por_campana_y_moneda_sin_separar_por_canal() {
        let csv = "date,campaign,channel,period,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,A,search,week-1,100,10,1,10,20,EUR\n2026-01-02,B,search,week-1,200,10,1,10,20,EUR\n2026-01-03,A,social,week-1,300,10,1,10,20,EUR\n";
        let report = report_from_csv("campanas.csv", csv).unwrap();
        assert_eq!(report.len(), 2);
        assert_eq!(report[0].currency, "EUR");
        assert_eq!(report[0].campaign.as_deref(), Some("A"));
        assert!(report[0].campaign_reported);
        assert_eq!(report[0].impressions, Some(400));
        assert_eq!(report[0].date_start, "2026-01-01");
        assert_eq!(report[0].date_end, "2026-01-03");
        assert_eq!(report[1].campaign.as_deref(), Some("B"));
        assert_eq!(report[1].impressions, Some(200));
    }

    #[test]
    fn sin_campana_es_un_grupo_y_un_periodo_distinto_se_rechaza() {
        let csv = "date,campaign,period,impressions,currency\n2026-01-01,,week-1,1,EUR\n2026-01-02,,week-1,2,EUR\n";
        let report = report_from_csv("sin-campana.csv", csv).unwrap();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].campaign, None);
        assert!(!report[0].campaign_reported);
        assert_eq!(report[0].impressions, Some(3));

        let mixed_periods = "date,campaign,period,impressions,currency\n2026-01-01,A,week-1,1,EUR\n2026-01-08,A,week-2,2,EUR\n";
        assert!(matches!(
            report_from_csv("periodos.csv", mixed_periods),
            Err(CsvReportError(message)) if message.contains("varios periodos")
        ));
    }

    #[test]
    fn rechaza_desbordamientos_en_todas_las_sumatorias_enteras() {
        for field in ["impressions", "clicks", "conversions"] {
            let fields = [
                ("impressions", "0"),
                ("clicks", "0"),
                ("conversions", "0"),
                ("spend", "0"),
                ("revenue", "0"),
            ];
            let first = fields
                .iter()
                .map(|(name, value)| {
                    if *name == field {
                        u64::MAX.to_string()
                    } else {
                        (*value).into()
                    }
                })
                .collect::<Vec<_>>();
            let second = fields
                .iter()
                .map(|(name, _)| if *name == field { "1" } else { "0" })
                .collect::<Vec<_>>();
            let csv = format!(
                "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,{},EUR\n2026-01-02,{},EUR\n",
                first.join(","),
                second.join(",")
            );
            assert!(matches!(
                report_from_csv("limites.csv", &csv),
                Err(CsvReportError(message)) if message.contains("desbordamiento") && message.contains(field)
            ));
        }

        for field in ["spend", "revenue"] {
            let first_amounts = if field == "spend" {
                ("184467440737095516.15", "0")
            } else {
                ("0", "184467440737095516.15")
            };
            let second_amounts = if field == "spend" {
                ("0.01", "0")
            } else {
                ("0", "0.01")
            };
            let csv = format!(
                "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,0,0,0,\"{}\",\"{}\",EUR\n2026-01-02,0,0,0,\"{}\",\"{}\",EUR\n",
                first_amounts.0, first_amounts.1, second_amounts.0, second_amounts.1
            );
            assert!(matches!(
                report_from_csv("limites.csv", &csv),
                Err(CsvReportError(message)) if message.contains("desbordamiento") && message.contains(field)
            ));
        }
    }

    #[test]
    fn acepta_formato_espanol_de_miles_y_centimos() {
        let csv = "date;impressions;clicks;conversions;spend;revenue;currency\n2026-01-01;1;1;1;1.234,56;1.234;EUR\n";
        let report = report_from_csv("es.csv", csv).unwrap();
        assert_eq!(report[0].spend, Some(1234.56));
        assert_eq!(report[0].revenue, Some(1234.0));

        let csv = "date;impressions;clicks;conversions;spend;revenue;currency\n2026-01-01;1;1;1;40,50;1.234;EUR\n";
        let report = report_from_csv("es.csv", csv).unwrap();
        assert_eq!(report[0].spend, Some(40.5));
        assert_eq!(report[0].revenue, Some(1234.0));
    }

    #[test]
    fn usa_el_separador_csv_para_interpretar_decimales_y_miles() {
        let comma_csv = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,1,1,1,40.50,\"1,234.56\",EUR\n";
        let report = report_from_csv("decimal-punto.csv", comma_csv).unwrap();
        assert_eq!(report[0].spend, Some(40.5));
        assert_eq!(report[0].revenue, Some(1234.56));

        let ambiguous = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,1,1,1,1.234,0,EUR\n";
        assert!(matches!(
            report_from_csv("decimal-punto.csv", ambiguous),
            Err(CsvReportError(message)) if message.contains("más de dos cifras decimales")
        ));

        let semicolon_csv = "date;impressions;clicks;conversions;spend;revenue;currency\n2026-01-01;1;1;1;40,50;1.234;EUR\n";
        let report = report_from_csv("decimal-coma.csv", semicolon_csv).unwrap();
        assert_eq!(report[0].spend, Some(40.5));
        assert_eq!(report[0].revenue, Some(1234.0));
    }

    #[test]
    fn acepta_bom_al_principio_del_csv() {
        let csv = "\u{feff}date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,1,1,1,1,1,EUR\n";
        assert_eq!(
            report_from_csv("bom.csv", csv).unwrap()[0].impressions,
            Some(1)
        );
    }

    #[test]
    fn rechaza_cabeceras_duplicadas_con_error_claro() {
        let csv = "date,currency,currency\n2026-01-01,EUR,USD\n";
        assert!(matches!(
            report_from_csv("duplicado.csv", csv),
            Err(CsvReportError(message)) if message.contains("Cabecera duplicada") && message.contains("currency")
        ));
    }

    #[test]
    fn calcula_los_valores_exactos_de_la_issue_en_una_fila() {
        let csv = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,1000,40,4,80,240,EUR\n";
        let report = report_from_csv("issue.csv", csv).unwrap();
        assert_eq!(metric(report[0].ctr), 0.04);
        assert_eq!(metric(report[0].click_conversion_rate), 0.10);
        assert_eq!(metric(report[0].cpa), 20.0);
        assert_eq!(metric(report[0].roas), 3.0);
    }
}
