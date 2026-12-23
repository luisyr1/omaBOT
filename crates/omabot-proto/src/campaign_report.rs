//! Cálculo determinista y local de métricas de campaña desde CSV.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Celda numérica de una métrica: la ausencia de dato se conserva aparte del cero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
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
    /// Días del intervalo sin filas, solo cuando los datos son diarios.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_dates: Vec<String>,
    /// Indica que no se enumeraron fechas porque el intervalo supera el límite.
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing_dates_truncated: bool,
    pub duplicate_rows: Vec<usize>,
    /// Filas con la misma fecha, periodo y métricas (comparadas como números) que una
    /// anterior del grupo, pero con otro texto: sí se suman. Las idénticas en el texto
    /// van solo en `duplicate_rows`. Solo es un aviso: no cambia las sumas.
    #[serde(default)]
    pub possible_duplicates: Vec<PossibleDuplicate>,
    /// Por qué la muestra no basta para elegir una campaña ganadora (ver
    /// [`MIN_SAMPLE_IMPRESSIONS`] y [`MIN_SAMPLE_CONVERSIONS`]). `None` si alcanza los mínimos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_warning: Option<String>,
}

/// Versión de las reglas de cálculo. Con la misma entrada y la misma versión, el informe
/// da las mismas cifras; si cambia una fórmula o un umbral, se sube.
pub const RULES_VERSION: u32 = 1;
/// Impresiones mínimas de un grupo para que sus tasas sirvan para comparar campañas.
pub const MIN_SAMPLE_IMPRESSIONS: u64 = 1000;
/// Conversiones mínimas de un grupo para que su CPA y su conversión sirvan para comparar.
pub const MIN_SAMPLE_CONVERSIONS: u64 = 10;

/// Explica por qué una muestra no basta para recomendar una campaña ganadora.
/// Un recuento ausente no se toma como cero: se dice que no se puede medir.
pub fn sample_warning(impressions: Option<u64>, conversions: Option<u64>) -> Option<String> {
    let mut reasons = Vec::new();
    match impressions {
        None => reasons.push("faltan impresiones para medirla".to_string()),
        Some(value) if value < MIN_SAMPLE_IMPRESSIONS => reasons.push(format!(
            "{value} impresiones (mínimo {MIN_SAMPLE_IMPRESSIONS})"
        )),
        Some(_) => {}
    }
    match conversions {
        None => reasons.push("faltan conversiones para medirla".to_string()),
        Some(value) if value < MIN_SAMPLE_CONVERSIONS => reasons.push(format!(
            "{value} conversiones (mínimo {MIN_SAMPLE_CONVERSIONS})"
        )),
        Some(_) => {}
    }
    (!reasons.is_empty()).then(|| {
        format!(
            "muestra insuficiente: {}; no sirve para elegir una campaña ganadora",
            reasons.join(" y ")
        )
    })
}

/// Venta bruta, devoluciones y ROAS neto enlazados con gasto CSV comprobado.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NetSalesCampaign {
    pub campaign: Option<String>,
    pub currency: String,
    pub sales_period: PeriodSpan,
    pub spend_period: Option<PeriodSpan>,
    pub gross_sales: MetricValue,
    pub returns: MetricValue,
    pub net_sales: MetricValue,
    pub ad_spend: MetricValue,
    pub net_roas: MetricValue,
    pub sales_sources: Vec<SourceRange>,
    pub spend_sources: Vec<SourceRange>,
    pub unavailable_reason: Option<String>,
}

/// Aviso de una fila que repite los datos de otra del mismo archivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PossibleDuplicate {
    pub row: usize,
    /// Primera fila con los mismos datos.
    pub repeats_row: usize,
    /// En una comparación, «anterior» o «actual»; nunca la ruta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub notice: String,
}

/// «posible duplicado: fila N repite la fila M con otro formato y se ha sumado; si es un
/// error, quítala del archivo».
pub fn duplicate_notice(row: usize, repeats_row: usize) -> String {
    format!(
        "posible duplicado: fila {row} repite la fila {repeats_row} con otro formato y se ha sumado; si es un error, quítala del archivo"
    )
}

/// Fecha, periodo y métricas ya interpretadas: «80,0» y «80» valen lo mismo.
type RowData = (
    String,
    String,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
);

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
    observed_days: BTreeSet<String>,
    non_daily: bool,
    date_start: String,
    date_end: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CampaignKey {
    campaign: Option<String>,
    currency: String,
}

/// Campos reconocidos: clave interna y cabeceras admitidas, ya normalizadas.
const FIELDS: [(&str, &[&str]); 10] = [
    ("date", &["fecha", "date"]),
    ("currency", &["moneda", "currency"]),
    ("campaign", &["campana", "campaign"]),
    ("impressions", &["impresiones", "impressions"]),
    ("clicks", &["clics", "clicks"]),
    ("conversions", &["conversiones", "conversions"]),
    ("spend", &["gasto", "coste", "spend"]),
    ("revenue", &["ingresos", "revenue"]),
    ("returns", &["devoluciones", "returns"]),
    ("period", &["periodo", "period"]),
];

// Incluye las fechas de ambos extremos del intervalo.
const MAX_DAILY_INTERVAL_DAYS: i64 = 366;

fn is_false(value: &bool) -> bool {
    !value
}
const REQUIRED: [&str; 2] = ["date", "currency"];

/// Columna reconocida, con la cabecera tal como aparece en el CSV para los errores.
struct Column {
    index: usize,
    name: String,
}

type Columns = BTreeMap<&'static str, Column>;

/// Minúsculas y sin tildes, tanto compuestas (`ñ`) como descompuestas (`n` + U+0303).
fn normalize_header(name: &str) -> String {
    name.trim()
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

fn accepted_headers(key: &str) -> String {
    FIELDS
        .iter()
        .find(|(field, _)| *field == key)
        .map(|(_, names)| names.join("/"))
        .unwrap_or_default()
}

fn recognize_columns(header: &[String]) -> Result<Columns, CsvReportError> {
    let mut columns = Columns::new();
    let mut ignored: BTreeMap<String, usize> = BTreeMap::new();
    for (index, original) in header.iter().enumerate() {
        let name = original.trim();
        let normalized = normalize_header(name);
        let field = FIELDS
            .iter()
            .find(|(_, names)| names.contains(&normalized.as_str()));
        let previous = match field {
            Some((key, _)) => columns
                .insert(
                    key,
                    Column {
                        index,
                        name: name.to_string(),
                    },
                )
                .map(|column| column.index),
            // Las columnas ajenas al informe no se equiparan por sus tildes.
            None => ignored.insert(name.to_ascii_lowercase(), index),
        };
        if let Some(previous) = previous {
            return Err(CsvReportError(format!(
                "Cabecera duplicada: «{}» (columna {}) y «{name}» (columna {}) representan el mismo campo; deja solo una",
                header[previous].trim(),
                previous + 1,
                index + 1
            )));
        }
    }
    let missing: Vec<_> = REQUIRED
        .into_iter()
        .filter(|key| !columns.contains_key(key))
        .map(accepted_headers)
        .collect();
    if !missing.is_empty() {
        let accepted = FIELDS.map(|(key, _)| accepted_headers(key));
        return Err(CsvReportError(format!(
            "Faltan columnas obligatorias: {}. Cabeceras admitidas (sin distinguir mayúsculas ni tildes): {}. Obligatorias: {}; las demás son opcionales",
            missing.join(", "),
            accepted.join(", "),
            REQUIRED.map(accepted_headers).join(", ")
        )));
    }
    Ok(columns)
}

/// Interpreta CSV con las cabeceras de [`FIELDS`], en español o inglés, sin distinguir
/// mayúsculas ni tildes. Las fechas solo se aceptan como AAAA-MM-DD.
/// Agrupa solo por campaña y moneda; no combina etiquetas de periodo distintas.
/// Acepta formato monetario español con `;` y formato decimal con `.` con `,`.
pub fn report_from_csv(source: &str, csv: &str) -> Result<Vec<CampaignMetrics>, CsvReportError> {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let delimiter = detect_delimiter(csv);
    let rows = parse_csv(csv, delimiter)?;
    let Some(header) = rows.first() else {
        return Err(CsvReportError("CSV vacío".into()));
    };
    let columns = recognize_columns(header)?;
    let mut groups: BTreeMap<CampaignKey, Totals> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut duplicates: BTreeMap<CampaignKey, Vec<usize>> = BTreeMap::new();
    let mut first_rows: BTreeMap<(CampaignKey, RowData), usize> = BTreeMap::new();
    let mut possible: BTreeMap<CampaignKey, Vec<PossibleDuplicate>> = BTreeMap::new();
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
        let currency = cell(row, &columns, "currency").trim().to_ascii_uppercase();
        let date = cell(row, &columns, "date").trim().to_string();
        for (key, value) in [("date", &date), ("currency", &currency)] {
            if value.is_empty() {
                return Err(CsvReportError(format!(
                    "Fila {row_number}: «{}» está vacía",
                    label(&columns, key)
                )));
            }
        }
        if !valid_iso_date(&date) {
            return Err(CsvReportError(format!(
                "Fila {row_number}: «{}» debe ser una fecha real en formato AAAA-MM-DD, por ejemplo 2026-01-31; otros formatos, como DD/MM/AAAA, son ambiguos y no se interpretan",
                label(&columns, "date")
            )));
        }
        if columns.contains_key("period") {
            let period = cell(row, &columns, "period").trim();
            if !period.is_empty() {
                periods.insert(period.to_string());
                if periods.len() > 1 {
                    return Err(CsvReportError(
                        "CSV con varios periodos: guarda cada periodo en su propio archivo para compararlos".into(),
                    ));
                }
            }
        }
        let campaign = Some(cell(row, &columns, "campaign").trim())
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let key = CampaignKey { campaign, currency };
        let impressions = optional_integer(row, &columns, "impressions", delimiter, row_number)?;
        let clicks = optional_integer(row, &columns, "clicks", delimiter, row_number)?;
        let conversions = optional_integer(row, &columns, "conversions", delimiter, row_number)?;
        let spend = optional_money_cents(row, &columns, "spend", delimiter, row_number)?;
        let revenue = optional_money_cents(row, &columns, "revenue", delimiter, row_number)?;
        let data = (
            date.clone(),
            cell(row, &columns, "period").trim().to_string(),
            impressions,
            clicks,
            conversions,
            spend,
            revenue,
        );
        // Las filas exactamente repetidas se contabilizan una vez y quedan trazadas.
        if !seen.insert((key.clone(), row.clone())) {
            duplicates.entry(key).or_default().push(row_number);
            continue;
        }
        // Mismos datos con otro texto («80,0» frente a «80»): se suma, pero se avisa.
        match first_rows.entry((key.clone(), data)) {
            std::collections::btree_map::Entry::Occupied(first) => {
                possible
                    .entry(key.clone())
                    .or_default()
                    .push(PossibleDuplicate {
                        row: row_number,
                        repeats_row: *first.get(),
                        file: None,
                        notice: duplicate_notice(row_number, *first.get()),
                    });
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(row_number);
            }
        }
        let totals = groups.entry(key).or_default();
        totals.observed_days.insert(date.clone());
        totals.non_daily |= !cell(row, &columns, "period").trim().is_empty();
        if totals.date_start.is_empty() || date < totals.date_start {
            totals.date_start = date.clone();
        }
        if date > totals.date_end {
            totals.date_end = date.clone();
        }
        totals.rows.push(row_number);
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
            label(&columns, "impressions"),
        )?;
        add_integer_total(
            &mut totals.clicks,
            &mut totals.clicks_seen,
            clicks,
            row_number,
            label(&columns, "clicks"),
        )?;
        add_integer_total(
            &mut totals.conversions,
            &mut totals.conversions_seen,
            conversions,
            row_number,
            label(&columns, "conversions"),
        )?;
        add_integer_total(
            &mut totals.spend_cents,
            &mut totals.spend_seen,
            spend,
            row_number,
            label(&columns, "spend"),
        )?;
        add_integer_total(
            &mut totals.revenue_cents,
            &mut totals.revenue_seen,
            revenue,
            row_number,
            label(&columns, "revenue"),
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
    groups
        .into_iter()
        .map(|(key, t)| -> Result<CampaignMetrics, CsvReportError> {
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
            let possible_duplicates = possible.remove(&key).unwrap_or_default();
            let (missing_dates, missing_dates_truncated) = if t.non_daily {
                (Vec::new(), false)
            } else {
                missing_dates(&t.date_start, &t.date_end, &t.observed_days)
            };
            Ok(CampaignMetrics {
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
                    (_, Some(0)) => MetricValue::NoBase,
                    (Some(a), Some(b)) => MetricValue::Value(a / b as f64),
                    _ => MetricValue::Missing,
                },
                roas: match (revenue, spend) {
                    (_, Some(0.0)) => MetricValue::NoBase,
                    (Some(a), Some(b)) => MetricValue::Value(a / b),
                    _ => MetricValue::Missing,
                },
                sources: ranges(source, &t.rows),
                incomplete_days: t.missing_days.into_iter().collect(),
                missing_dates,
                missing_dates_truncated,
                duplicate_rows,
                possible_duplicates,
                sample_warning: sample_warning(impressions, conversions),
            })
        })
        .collect()
}

/// Calcula venta neta y retorno publicitario desde dos CSV locales.
/// El CSV de ventas usa `revenue` como pedidos brutos y `returns` como devoluciones;
/// ambos se agregan por campaña y moneda antes de dividir. El CSV de gasto usa el
/// esquema habitual de `report_from_csv` y su campo `spend`.
pub fn net_sales_from_csv(
    sales_source: &str,
    sales_csv: &str,
    spend_source: &str,
    spend_csv: &str,
) -> Result<Vec<NetSalesCampaign>, CsvReportError> {
    let gross = report_from_csv(sales_source, sales_csv)?;
    let spend = report_from_csv(spend_source, spend_csv)?;
    let csv = sales_csv.strip_prefix('\u{feff}').unwrap_or(sales_csv);
    let delimiter = detect_delimiter(csv);
    let rows = parse_csv(csv, delimiter)?;
    let columns = recognize_columns(
        rows.first()
            .ok_or_else(|| CsvReportError("CSV vacío".into()))?,
    )?;
    if !columns.contains_key("returns") {
        return Err(CsvReportError(
            "Falta la columna «devoluciones» (returns)".into(),
        ));
    }
    let mut seen_sales_rows = BTreeSet::new();
    let mut return_totals: BTreeMap<CampaignKey, (u64, bool, bool, Vec<usize>)> = BTreeMap::new();
    for (offset, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let row_number = offset + 1;
        let key = CampaignKey {
            campaign: Some(cell(row, &columns, "campaign").trim())
                .filter(|v| !v.is_empty())
                .map(str::to_string),
            currency: cell(row, &columns, "currency").trim().to_ascii_uppercase(),
        };
        // Igual que report_from_csv, una fila idéntica no vuelve a sumar sus importes.
        if !seen_sales_rows.insert((key.clone(), row.clone())) {
            continue;
        }
        let value = optional_money_cents(row, &columns, "returns", delimiter, row_number)?;
        let entry = return_totals.entry(key).or_default();
        match value {
            Some(value) => {
                entry.0 = entry.0.checked_add(value).ok_or_else(|| {
                    CsvReportError(format!("Fila {row_number}: devoluciones demasiado grandes"))
                })?;
                entry.1 = true;
            }
            None => entry.2 = true,
        }
        entry.3.push(row_number);
    }
    let mut result = Vec::new();
    for sales in gross {
        let key = CampaignKey {
            campaign: sales.campaign.clone(),
            currency: sales.currency.clone(),
        };
        let (returns_cents, returns_seen, returns_missing, return_rows) =
            return_totals.get(&key).cloned().unwrap_or_default();
        let returns_complete = returns_seen && !returns_missing;
        let gross_value = sales
            .revenue
            .map(MetricValue::Value)
            .unwrap_or(MetricValue::Missing);
        let returns_value = if !returns_complete {
            MetricValue::Missing
        } else {
            MetricValue::Value(returns_cents as f64 / 100.0)
        };
        let net = match (sales.revenue, returns_complete) {
            (Some(g), true) => Some(g - returns_cents as f64 / 100.0),
            _ => None,
        };
        let linked: Vec<_> = spend
            .iter()
            .filter(|item| sales.campaign.is_some() && item.campaign == sales.campaign)
            .collect();
        let matching = linked.iter().find(|item| item.currency == sales.currency);
        let sales_period = sales
            .period()
            .ok_or_else(|| CsvReportError("no se pudo determinar el periodo de ventas".into()))?;
        let (ad_spend, net_roas, spend_sources, spend_period, reason) = if let Some(item) = matching
        {
            let value = item
                .spend
                .map(MetricValue::Value)
                .unwrap_or(MetricValue::Missing);
            let item_period = item.period().ok_or_else(|| {
                CsvReportError("no se pudo determinar el periodo del gasto".into())
            })?;
            let periods_match = sales_period.date_start == item_period.date_start
                && sales_period.date_end == item_period.date_end;
            let roas = match (periods_match, net, item.spend) {
                (false, _, _) => MetricValue::Missing,
                (true, Some(_), Some(0.0)) => MetricValue::NoBase,
                (true, Some(net), Some(cost)) => MetricValue::Value(net / cost),
                _ => MetricValue::Missing,
            };
            let reason = match (periods_match, item.spend, net) {
                (false, _, _) => Some("el periodo de ventas no coincide con el del gasto".into()),
                (true, Some(0.0), _) => Some("el gasto comprobado es cero".into()),
                (true, None, _) => Some("falta el gasto comprobado".into()),
                (true, _, None) => Some("faltan importes de ventas o devoluciones".into()),
                _ => None,
            };
            (value, roas, item.sources.clone(), Some(item_period), reason)
        } else {
            (
                MetricValue::Missing,
                MetricValue::Missing,
                Vec::new(),
                None,
                Some(if linked.is_empty() {
                    "no hay vínculo de campaña con el gasto".into()
                } else {
                    "la moneda del gasto no coincide".into()
                }),
            )
        };
        result.push(NetSalesCampaign {
            campaign: sales.campaign,
            currency: sales.currency,
            sales_period,
            spend_period,
            gross_sales: gross_value,
            returns: returns_value,
            net_sales: net.map(MetricValue::Value).unwrap_or(MetricValue::Missing),
            ad_spend,
            net_roas,
            sales_sources: {
                let rows = sales
                    .sources
                    .iter()
                    .flat_map(|source| source.first_row..=source.last_row)
                    .chain(return_rows)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                ranges(sales_source, &rows)
            },
            spend_sources,
            unavailable_reason: reason,
        });
    }
    Ok(result)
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
            CsvReportError(format!("Fila {row}: desbordamiento al sumar «{field}»"))
        })?;
        *seen = true;
    }
    Ok(())
}

fn optional_money_cents(
    row: &[String],
    columns: &Columns,
    key: &str,
    delimiter: char,
    row_number: usize,
) -> Result<Option<u64>, CsvReportError> {
    let value = cell(row, columns, key).trim();
    if value.is_empty() {
        return Ok(None);
    }
    let name = label(columns, key);
    let invalid = || {
        CsvReportError(format!(
            "Fila {row_number}: «{name}» tiene formato monetario inválido"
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
                "Fila {row_number}: «{name}» tiene más de dos cifras decimales"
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
        (_, Some(0)) => MetricValue::NoBase,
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

fn cell<'a>(row: &'a [String], columns: &Columns, key: &str) -> &'a str {
    columns
        .get(key)
        .and_then(|column| row.get(column.index))
        .map(String::as_str)
        .unwrap_or("")
}

/// Cabecera original del campo; la clave interna solo si el CSV no trae esa columna.
fn label<'a>(columns: &'a Columns, key: &'a str) -> &'a str {
    columns.get(key).map_or(key, |column| &column.name)
}

fn optional_integer(
    row: &[String],
    columns: &Columns,
    key: &str,
    _delimiter: char,
    number: usize,
) -> Result<Option<u64>, CsvReportError> {
    let value = cell(row, columns, key).trim();
    if value.is_empty() {
        return Ok(None);
    }
    value.parse().map(Some).map_err(|_| {
        CsvReportError(format!(
            "Fila {number}: «{}» no es entero válido",
            label(columns, key)
        ))
    })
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

/// Intervalo inclusivo de fechas con datos.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeriodSpan {
    pub date_start: String,
    pub date_end: String,
    pub days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparedMetric {
    Impressions,
    Clicks,
    Conversions,
    Spend,
    Revenue,
    Ctr,
    ClickConversionRate,
    Cpa,
    Roas,
}

/// Unidad de los valores y de la diferencia de un [`MetricChange`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricUnit {
    Count,
    /// Importe en la moneda de la campaña.
    Currency,
    /// Tanto por uno: una diferencia de 0,01 es un punto porcentual.
    Fraction,
    /// Veces, sin unidad.
    Ratio,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricChange {
    pub metric: ComparedMetric,
    pub unit: MetricUnit,
    pub previous: MetricValue,
    pub current: MetricValue,
    /// Actual menos anterior, en `unit`.
    pub difference: MetricValue,
    /// Diferencia entre el valor anterior, en tanto por uno. `NoBase` si el anterior
    /// no existe o es cero.
    pub relative_change: MetricValue,
}

/// Una campaña y moneda en los dos periodos. `None` indica que no aparece en ese periodo.
/// Cada lado conserva su fuente, filas, fechas y días incompletos.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CampaignComparison {
    pub campaign: Option<String>,
    pub currency: String,
    pub previous: Option<CampaignMetrics>,
    pub current: Option<CampaignMetrics>,
    pub changes: Vec<MetricChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeriodComparison {
    /// Fechas que cubre cada informe entero; `None` si no tiene campañas.
    pub previous_period: Option<PeriodSpan>,
    pub current_period: Option<PeriodSpan>,
    /// Fechas comunes a los dos periodos.
    pub overlap: Option<PeriodSpan>,
    pub different_duration: bool,
    pub campaigns: Vec<CampaignComparison>,
}

/// Compara dos resultados de [`report_from_csv`], emparejando campaña y moneda exactas.
/// No suma entre campañas ni convierte monedas.
pub fn compare_periods(
    previous: &[CampaignMetrics],
    current: &[CampaignMetrics],
) -> PeriodComparison {
    let previous_period = report_span(previous);
    let current_period = report_span(current);
    let (overlap, different_duration) = match (&previous_period, &current_period) {
        (Some(a), Some(b)) => (
            // Las fechas AAAA-MM-DD se ordenan igual como texto.
            span(
                (&a.date_start).max(&b.date_start),
                (&a.date_end).min(&b.date_end),
            ),
            a.days != b.days,
        ),
        _ => (None, false),
    };
    let mut pairs: BTreeMap<CampaignKey, [Option<&CampaignMetrics>; 2]> = BTreeMap::new();
    for (side, report) in [previous, current].into_iter().enumerate() {
        for metrics in report {
            let key = CampaignKey {
                campaign: metrics.campaign.clone(),
                currency: metrics.currency.clone(),
            };
            pairs.entry(key).or_default()[side] = Some(metrics);
        }
    }
    PeriodComparison {
        previous_period,
        current_period,
        overlap,
        different_duration,
        campaigns: pairs
            .into_iter()
            .map(|(key, [previous, current])| CampaignComparison {
                campaign: key.campaign,
                currency: key.currency,
                changes: changes(previous, current),
                previous: previous.map(|m| with_file(m, "anterior")),
                current: current.map(|m| with_file(m, "actual")),
            })
            .collect(),
    }
}

impl CampaignMetrics {
    /// Fechas con datos de esta campaña.
    pub fn period(&self) -> Option<PeriodSpan> {
        span(&self.date_start, &self.date_end)
    }
}

/// Marca de qué archivo es cada posible duplicado, sin la ruta.
fn with_file(metrics: &CampaignMetrics, file: &str) -> CampaignMetrics {
    let mut metrics = metrics.clone();
    for duplicate in &mut metrics.possible_duplicates {
        duplicate.file = Some(file.into());
        duplicate.notice = format!(
            "archivo {file}: {}",
            duplicate_notice(duplicate.row, duplicate.repeats_row)
        );
    }
    metrics
}

fn report_span(report: &[CampaignMetrics]) -> Option<PeriodSpan> {
    let start = report.iter().map(|m| &m.date_start).min()?;
    let end = report.iter().map(|m| &m.date_end).max()?;
    span(start, end)
}

fn span(start: &str, end: &str) -> Option<PeriodSpan> {
    let days = day_number(end)? - day_number(start)? + 1;
    (days > 0).then(|| PeriodSpan {
        date_start: start.into(),
        date_end: end.into(),
        days,
    })
}

fn missing_dates(start: &str, end: &str, observed: &BTreeSet<String>) -> (Vec<String>, bool) {
    let (Some(end_day), Some(start_day)) = (day_number(end), day_number(start)) else {
        return (Vec::new(), false);
    };
    let interval_days = end_day - start_day;
    if interval_days + 1 > MAX_DAILY_INTERVAL_DAYS {
        return (Vec::new(), true);
    }
    let mut missing = Vec::new();
    let mut date = start.to_string();
    while date.as_str() < end {
        if !observed.contains(&date) {
            missing.push(date.clone());
        }
        date = next_date(&date);
    }
    if start < end && !observed.contains(end) {
        missing.push(end.to_string());
    }
    (missing, false)
}

fn next_date(date: &str) -> String {
    let year = date[0..4].parse::<u32>().unwrap_or_default();
    let month = date[5..7].parse::<u32>().unwrap_or_default();
    let day = date[8..10].parse::<u32>().unwrap_or_default();
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day < days_in_month {
        format!("{year:04}-{month:02}-{:02}", day + 1)
    } else if month < 12 {
        format!("{year:04}-{:02}-01", month + 1)
    } else {
        format!("{:04}-01-01", year + 1)
    }
}

/// Días desde una fecha fija del calendario gregoriano; solo sirve para restar.
fn day_number(date: &str) -> Option<i64> {
    if !valid_iso_date(date) {
        return None;
    }
    let part = |range: std::ops::Range<usize>| date.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    // El año empieza en marzo para que el día bisiesto sea el último.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let leap_days = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    Some(year * 365 + leap_days + (month * 153 + 2) / 5 + day)
}

fn changes(
    previous: Option<&CampaignMetrics>,
    current: Option<&CampaignMetrics>,
) -> Vec<MetricChange> {
    type Read = fn(&CampaignMetrics) -> MetricValue;
    fn known(value: Option<f64>) -> MetricValue {
        value.map_or(MetricValue::Missing, MetricValue::Value)
    }
    fn count(value: Option<u64>) -> MetricValue {
        known(value.map(|v| v as f64))
    }
    let metrics: [(ComparedMetric, MetricUnit, Read); 9] = [
        (ComparedMetric::Impressions, MetricUnit::Count, |m| {
            count(m.impressions)
        }),
        (ComparedMetric::Clicks, MetricUnit::Count, |m| {
            count(m.clicks)
        }),
        (ComparedMetric::Conversions, MetricUnit::Count, |m| {
            count(m.conversions)
        }),
        (ComparedMetric::Spend, MetricUnit::Currency, |m| {
            known(m.spend)
        }),
        (ComparedMetric::Revenue, MetricUnit::Currency, |m| {
            known(m.revenue)
        }),
        (ComparedMetric::Ctr, MetricUnit::Fraction, |m| m.ctr),
        (
            ComparedMetric::ClickConversionRate,
            MetricUnit::Fraction,
            |m| m.click_conversion_rate,
        ),
        (ComparedMetric::Cpa, MetricUnit::Currency, |m| m.cpa),
        (ComparedMetric::Roas, MetricUnit::Ratio, |m| m.roas),
    ];
    metrics
        .into_iter()
        .map(|(metric, unit, read)| {
            let before = previous.map_or(MetricValue::Missing, read);
            let after = current.map_or(MetricValue::Missing, read);
            let difference = difference(metric, before, after);
            MetricChange {
                metric,
                unit,
                previous: before,
                current: after,
                difference,
                relative_change: match (before, difference) {
                    (MetricValue::Value(0.0), _) => MetricValue::NoBase,
                    (MetricValue::Value(base), MetricValue::Value(d)) => {
                        MetricValue::Value(d / base)
                    }
                    (MetricValue::Value(_), other) => other,
                    _ => MetricValue::NoBase,
                },
            }
        })
        .collect()
}

fn difference(metric: ComparedMetric, previous: MetricValue, current: MetricValue) -> MetricValue {
    match (previous, current) {
        (MetricValue::Value(a), MetricValue::Value(b)) => {
            let difference = b - a;
            MetricValue::Value(match metric {
                // Los recuentos son enteros: cualquier diferencia es real.
                ComparedMetric::Impressions
                | ComparedMetric::Clicks
                | ComparedMetric::Conversions => difference,
                // Los totales vienen en céntimos: se quita solo el ruido por debajo de uno.
                ComparedMetric::Spend | ComparedMetric::Revenue => {
                    (difference * 100.0).round() / 100.0
                }
                // Dos cocientes iguales pueden diferir en los últimos bits: no es un cambio.
                ComparedMetric::Ctr
                | ComparedMetric::ClickConversionRate
                | ComparedMetric::Cpa
                | ComparedMetric::Roas => {
                    if difference.abs() <= a.abs().max(b.abs()) * 4.0 * f64::EPSILON {
                        0.0
                    } else {
                        difference
                    }
                }
            })
        }
        (MetricValue::Missing, _) | (_, MetricValue::Missing) => MetricValue::Missing,
        _ => MetricValue::NoBase,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPARE_HEADER: &str =
        "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n";

    fn compare(previous: &str, current: &str) -> PeriodComparison {
        let read = |source, rows| report_from_csv(source, &format!("{COMPARE_HEADER}{rows}"));
        compare_periods(
            &read("antes.csv", previous).unwrap(),
            &read("ahora.csv", current).unwrap(),
        )
    }

    fn change(comparison: &CampaignComparison, metric: ComparedMetric) -> &MetricChange {
        comparison
            .changes
            .iter()
            .find(|change| change.metric == metric)
            .unwrap()
    }

    #[test]
    fn cuenta_ausencias_sin_expandir_intervalos_diarios_extremos() {
        let csv =
            format!("{COMPARE_HEADER}0000-01-01,A,1,1,1,1,1,EUR\n9999-12-31,A,1,1,1,1,1,EUR\n");
        let report = report_from_csv("amplio.csv", &csv).unwrap();
        assert!(report[0].missing_dates.is_empty());
        assert!(report[0].missing_dates_truncated);
    }

    #[test]
    fn trunca_un_intervalo_de_367_dias() {
        let csv =
            format!("{COMPARE_HEADER}2020-01-01,A,1,1,1,1,1,EUR\n2021-01-01,A,1,1,1,1,1,EUR\n");
        let report = report_from_csv("limite.csv", &csv).unwrap();
        assert!(report[0].missing_dates.is_empty());
        assert!(report[0].missing_dates_truncated);
    }

    #[test]
    fn enumera_un_intervalo_de_366_dias_inclusivos() {
        let csv =
            format!("{COMPARE_HEADER}2020-01-01,A,1,1,1,1,1,EUR\n2020-12-31,A,1,1,1,1,1,EUR\n");
        let report = report_from_csv("limite.csv", &csv).unwrap();
        assert_eq!(report[0].missing_dates.len(), 364);
        assert!(!report[0].missing_dates_truncated);
    }

    #[test]
    fn compara_dos_periodos_desde_los_totales_y_conserva_el_origen() {
        let result = compare(
            "2026-01-01,A,200,20,2,40,120,EUR\n2026-01-02,A,800,20,2,40,120,EUR\n",
            "2026-01-03,A,1000,50,10,100,200,EUR\n2026-01-04,A,1000,50,10,100,200,EUR\n",
        );
        assert_eq!(result.campaigns.len(), 1);
        let a = &result.campaigns[0];
        let near = |value, expected: f64| assert!((metric(value) - expected).abs() < 1e-9);
        for (name, unit, previous, current, difference, relative) in [
            (
                ComparedMetric::Impressions,
                MetricUnit::Count,
                1000.0,
                2000.0,
                1000.0,
                1.0,
            ),
            (
                ComparedMetric::Spend,
                MetricUnit::Currency,
                80.0,
                200.0,
                120.0,
                1.5,
            ),
            // Con la suma de las tasas diarias saldría 0,125 y no 0,04.
            (
                ComparedMetric::Ctr,
                MetricUnit::Fraction,
                0.04,
                0.05,
                0.01,
                0.25,
            ),
            (
                ComparedMetric::ClickConversionRate,
                MetricUnit::Fraction,
                0.1,
                0.2,
                0.1,
                1.0,
            ),
            (
                ComparedMetric::Cpa,
                MetricUnit::Currency,
                20.0,
                10.0,
                -10.0,
                -0.5,
            ),
            (
                ComparedMetric::Roas,
                MetricUnit::Ratio,
                3.0,
                2.0,
                -1.0,
                -1.0 / 3.0,
            ),
        ] {
            let change = change(a, name);
            assert_eq!(change.unit, unit);
            near(change.previous, previous);
            near(change.current, current);
            near(change.difference, difference);
            near(change.relative_change, relative);
        }
        for (side, source) in [(&a.previous, "antes.csv"), (&a.current, "ahora.csv")] {
            assert_eq!(
                side.as_ref().unwrap().sources,
                [SourceRange {
                    source: source.into(),
                    first_row: 2,
                    last_row: 3
                }]
            );
        }
        assert_eq!(result.overlap, None);
        assert!(!result.different_duration);
        assert_eq!(result.current_period.unwrap().days, 2);
    }

    #[test]
    fn anterior_cero_no_tiene_base_y_un_dato_ausente_no_es_cero() {
        let result = compare(
            "2026-01-01,A,0,0,0,0,,EUR\n",
            "2026-01-02,A,100,10,,5,20,EUR\n",
        );
        let a = &result.campaigns[0];
        let clicks = change(a, ComparedMetric::Clicks);
        assert_eq!(clicks.difference, MetricValue::Value(10.0));
        assert_eq!(clicks.relative_change, MetricValue::NoBase);
        // Anterior ausente: sin diferencia ni base.
        let revenue = change(a, ComparedMetric::Revenue);
        assert_eq!(revenue.previous, MetricValue::Missing);
        assert_eq!(revenue.difference, MetricValue::Missing);
        assert_eq!(revenue.relative_change, MetricValue::NoBase);
        // Actual ausente: no es una caída a cero.
        assert_eq!(
            change(a, ComparedMetric::Conversions).difference,
            MetricValue::Missing
        );
        let ctr = change(a, ComparedMetric::Ctr);
        assert_eq!(ctr.previous, MetricValue::NoBase);
        assert_eq!(ctr.difference, MetricValue::NoBase);
        assert_eq!(ctr.relative_change, MetricValue::NoBase);

        let result = compare(
            "2026-01-01,A,100,10,1,5,20,EUR\n",
            "2026-01-02,A,100,,1,5,20,EUR\n",
        );
        let clicks = change(&result.campaigns[0], ComparedMetric::Clicks);
        assert_eq!(clicks.relative_change, MetricValue::Missing);
        assert_eq!(
            result.campaigns[0]
                .current
                .as_ref()
                .unwrap()
                .incomplete_days,
            ["2026-01-02"]
        );
    }

    #[test]
    fn no_empareja_monedas_ni_nombres_distintos() {
        let result = compare(
            "2026-01-01,A,1,1,1,10,20,EUR\n2026-01-01,Vieja,1,1,1,1,1,EUR\n",
            "2026-01-02,A,1,1,1,30,60,USD\n2026-01-02,a,1,1,1,1,1,EUR\n",
        );
        let found: Vec<_> = result
            .campaigns
            .iter()
            .map(|c| {
                (
                    c.campaign.as_deref().unwrap(),
                    c.currency.as_str(),
                    c.previous.is_some(),
                    c.current.is_some(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("A", "EUR", true, false),
                ("A", "USD", false, true),
                ("Vieja", "EUR", true, false),
                ("a", "EUR", false, true),
            ]
        );
        for campaign in &result.campaigns {
            for change in &campaign.changes {
                assert_eq!(change.difference, MetricValue::Missing);
                let absent = if campaign.previous.is_none() {
                    change.previous
                } else {
                    change.current
                };
                assert_eq!(absent, MetricValue::Missing);
            }
        }
    }

    #[test]
    fn detecta_solape_y_duracion_distinta_tambien_entre_meses() {
        let row = |date: &str| format!("{date},A,1,1,1,1,1,EUR\n");
        let result = compare(
            &(row("2028-02-27") + &row("2028-03-01")),
            &(row("2028-03-01") + &row("2028-03-02")),
        );
        assert_eq!(result.previous_period.unwrap().days, 4); // 2028 es bisiesto.
        assert!(result.different_duration);
        assert_eq!(
            result.overlap,
            Some(PeriodSpan {
                date_start: "2028-03-01".into(),
                date_end: "2028-03-01".into(),
                days: 1
            })
        );
        for (start, end, days) in [
            ("2025-12-31", "2026-01-01", 2),
            ("2026-01-01", "2026-12-31", 365),
            ("2100-02-28", "2100-03-01", 2),
        ] {
            assert_eq!(span(start, end).unwrap().days, days);
        }
        assert_eq!(compare_periods(&[], &[]).previous_period, None);
    }

    #[test]
    fn el_redondeo_binario_no_se_presenta_como_cambio() {
        let result = compare(
            "2026-01-01,A,1,1,1,0.10,1,EUR\n",
            "2026-01-02,A,1,1,3,0.30,1,EUR\n",
        );
        assert_eq!(
            change(&result.campaigns[0], ComparedMetric::Cpa).difference,
            MetricValue::Value(0.0)
        );
    }

    #[test]
    fn conserva_una_unidad_y_un_centimo_en_totales_grandes() {
        let result = compare(
            "2026-01-01,A,1000000000000,1000000000000,1000000000000,10000000000.00,0.10,EUR\n",
            "2026-01-02,A,1000000000001,1000000000001,999999999999,10000000000.01,0.30,EUR\n",
        );
        let a = &result.campaigns[0];
        for (name, expected) in [
            (ComparedMetric::Impressions, 1.0),
            (ComparedMetric::Clicks, 1.0),
            (ComparedMetric::Conversions, -1.0),
            (ComparedMetric::Spend, 0.01),
            (ComparedMetric::Revenue, 0.2),
        ] {
            let change = change(a, name);
            assert_eq!(change.difference, MetricValue::Value(expected), "{name:?}");
            assert_ne!(change.relative_change, MetricValue::Value(0.0), "{name:?}");
        }
    }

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
    fn denominador_cero_no_genera_valores_enganosos_en_json() {
        let csv =
            "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,0,0,0,0,,EUR\n";
        let m = &report_from_csv("ficticio.csv", csv).unwrap()[0];

        assert_eq!(m.impressions, Some(0));
        assert_eq!(m.clicks, Some(0));
        assert_eq!(m.conversions, Some(0));
        assert_eq!(m.spend, Some(0.0));
        assert_eq!(m.revenue, None);
        assert_eq!(m.ctr, MetricValue::NoBase);
        assert_eq!(m.click_conversion_rate, MetricValue::NoBase);
        assert_eq!(m.cpa, MetricValue::NoBase);
        assert_eq!(m.roas, MetricValue::NoBase);

        let json = serde_json::to_string(m).unwrap();
        assert!(json.contains("\"estado\":\"no_base\""));
        assert!(!json.contains("NaN"));
        assert!(!json.contains("Infinity"));
        assert!(!json.contains("\"valor\":0"));
    }

    #[test]
    fn conserva_metricas_y_totales_con_denominadores_positivos() {
        let csv = "date,impressions,clicks,conversions,spend,revenue,currency\n2026-01-01,1000,40,4,80,240,EUR\n";
        let m = &report_from_csv("ficticio.csv", csv).unwrap()[0];

        assert_eq!(m.impressions, Some(1000));
        assert_eq!(m.clicks, Some(40));
        assert_eq!(m.conversions, Some(4));
        assert_eq!(m.spend, Some(80.0));
        assert_eq!(m.revenue, Some(240.0));
        assert_eq!(m.ctr, MetricValue::Value(0.04));
        assert_eq!(m.click_conversion_rate, MetricValue::Value(0.1));
        assert_eq!(m.cpa, MetricValue::Value(20.0));
        assert_eq!(m.roas, MetricValue::Value(3.0));
    }

    #[test]
    fn avisa_de_posibles_duplicados_sin_cambiar_las_sumas() {
        // «80,0» y «80» son el mismo gasto; la fila 3 se suma igual que antes.
        let csv = "fecha;campaña;periodo;impresiones;clics;conversiones;gasto;ingresos;moneda;canal\n\
                   2026-01-01;A;enero;1000;40;4;80;240;EUR;web\n\
                   2026-01-01;A;enero;1000;40;4;80,0;240,00;EUR;app\n\
                   2026-01-01;A;enero;1000;40;4;81;240;EUR;web\n\
                   2026-01-01;A;enero;1000;40;4;80;240;EUR;web\n";
        let m = &report_from_csv("fuente.csv", csv).unwrap()[0];
        let found: Vec<_> = m
            .possible_duplicates
            .iter()
            .map(|d| (d.row, d.repeats_row, d.file.clone()))
            .collect();
        // La fila 5 es idéntica en el texto a la 2: solo el aviso de siempre.
        assert_eq!(found, [(3, 2, None)]);
        assert_eq!(
            m.possible_duplicates[0].notice,
            "posible duplicado: fila 3 repite la fila 2 con otro formato y se ha sumado; si es un error, quítala del archivo"
        );
        assert_eq!(m.duplicate_rows, [5]);
        assert_eq!(m.impressions, Some(3000));
        assert_eq!(m.spend, Some(241.0));

        let other_period =
            "date,period,impressions,currency\n2026-01-01,a,1,EUR\n2026-01-01,,1,EUR\n";
        let m = &report_from_csv("fuente.csv", other_period).unwrap()[0];
        assert!(m.possible_duplicates.is_empty());

        let comparison = compare(
            "2026-01-01,A,1,1,1,1,1,EUR\n2026-01-01,A,1,1,1,1,1.0,EUR\n",
            "",
        );
        let previous = comparison.campaigns[0].previous.as_ref().unwrap();
        assert_eq!(
            previous.possible_duplicates[0].file.as_deref(),
            Some("anterior")
        );
        assert_eq!(
            previous.possible_duplicates[0].notice,
            "archivo anterior: posible duplicado: fila 3 repite la fila 2 con otro formato y se ha sumado; si es un error, quítala del archivo"
        );

        let identical = "date,impressions,currency\n2026-01-01,1,EUR\n2026-01-01,1,EUR\n";
        let m = &report_from_csv("fuente.csv", identical).unwrap()[0];
        assert!(m.possible_duplicates.is_empty());
        assert_eq!(m.duplicate_rows, [3]);
        assert_eq!(m.impressions, Some(1));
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

    fn error(csv: &str) -> String {
        report_from_csv("ficticio.csv", csv).unwrap_err().0
    }

    #[test]
    fn excel_espanol_da_el_mismo_informe_que_el_csv_ingles() {
        let english = "date,campaign,impressions,clicks,conversions,spend,revenue,currency,period\n2026-01-01,Invierno,1000,40,4,1234.50,2469.00,EUR,enero\n";
        let expected = report_from_csv("ficticio.csv", english).unwrap();
        assert_eq!(expected[0].campaign.as_deref(), Some("Invierno"));
        assert_eq!(expected[0].spend, Some(1234.5));
        for header in [
            "Fecha;Campaña;Impresiones;Clics;Conversiones;Gasto;Ingresos;Moneda;Periodo",
            "FECHA; CAMPAÑA ;IMPRESIONES;CLICS;CONVERSIONES;COSTE;INGRESOS;MONEDA;PERÍODO",
            "fecha;campana;impresiones;clics;conversiones;coste;ingresos;moneda;período",
            "fecha;campan\u{303}a;impresiones;clicks;conversiones;spend;ingresos;currency;peri\u{301}odo",
        ] {
            let csv = format!(
                "\u{feff}{header}\r\n2026-01-01;Invierno;1000;40;4;1.234,50;2469,00;EUR;enero\r\n"
            );
            assert_eq!(
                report_from_csv("ficticio.csv", &csv).unwrap(),
                expected,
                "{header}"
            );
        }
    }

    #[test]
    fn rechaza_cabeceras_equivalentes_y_nombra_ambas() {
        for (first, second) in [
            ("Gasto", "Coste"),
            ("Campaña", "CAMPANA"),
            ("clics", "Clicks"),
            ("Período", "periodo"),
        ] {
            let message = error(&format!(
                "fecha;{first};moneda;{second}\n2026-01-01;1;EUR;1\n"
            ));
            assert!(
                message.contains(&format!(
                    "«{first}» (columna 2) y «{second}» (columna 4) representan el mismo campo"
                )),
                "{message}"
            );
        }
        // Las columnas que el informe ignora siguen sin equipararse por sus tildes.
        assert!(report_from_csv("f.csv", "date,currency,año,ano\n2026-01-01,EUR,1,2\n").is_ok());
    }

    #[test]
    fn columnas_ausentes_enumeran_admitidas_y_obligatorias() {
        let message = error("clics;gasto\n1;1\n");
        assert!(
            message.starts_with("Faltan columnas obligatorias: fecha/date, moneda/currency."),
            "{message}"
        );
        for (_, names) in FIELDS {
            assert!(message.contains(&names.join("/")), "{message}");
        }
        assert!(
            message.contains("Obligatorias: fecha/date, moneda/currency; las demás son opcionales"),
            "{message}"
        );
        let message = error("Fecha;clics\n2026-01-01;1\n");
        assert!(
            message.starts_with("Faltan columnas obligatorias: moneda/currency."),
            "{message}"
        );
    }

    #[test]
    fn no_adivina_fechas_ambiguas_y_ensena_un_ejemplo_valido() {
        for date in [
            "03/04/2026",
            "31/01/2026",
            "03-04-2026",
            "2026/01/31",
            "2026-02-30",
        ] {
            let message = error(&format!("Fecha;Moneda\n{date};EUR\n"));
            assert!(message.starts_with("Fila 2: «Fecha» debe ser"), "{message}");
            assert!(message.contains("AAAA-MM-DD, por ejemplo 2026-01-31"));
        }
    }

    #[test]
    fn los_errores_de_fila_usan_la_cabecera_original() {
        let header = "Fecha;Moneda;CLICS;Coste;Ingresos";
        for (row, expected) in [
            (";EUR;1;1;1", "«Fecha» está vacía"),
            ("2026-01-01;;1;1;1", "«Moneda» está vacía"),
            ("2026-01-01;EUR;x;1;1", "«CLICS» no es entero válido"),
            (
                "2026-01-01;EUR;1;x;1",
                "«Coste» tiene formato monetario inválido",
            ),
            (
                "2026-01-01;EUR;1;1;1,234",
                "«Ingresos» tiene más de dos cifras decimales",
            ),
        ] {
            assert_eq!(
                error(&format!("{header}\n{row}\n")),
                format!("Fila 2: {expected}")
            );
        }
        let message = error(&format!(
            "{header}\n2026-01-01;EUR;{};1;1\n2026-01-02;EUR;1;1;1\n",
            u64::MAX
        ));
        assert_eq!(message, "Fila 3: desbordamiento al sumar «CLICS»");
        assert!(error("Date,Currency,Clicks\n2026-01-01,EUR,x\n").contains("«Clicks»"));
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

    #[test]
    fn calcula_ventas_netos_y_conserva_origenes_separados() {
        let sales = "date,campaign,revenue,returns,currency\n2026-01-01,Invierno,100,15,EUR\n";
        let spend = "date,campaign,spend,currency\n2026-01-01,Invierno,25,EUR\n";
        let report = net_sales_from_csv("ventas.csv", sales, "gasto.csv", spend).unwrap();
        assert_eq!(report[0].gross_sales, MetricValue::Value(100.0));
        assert_eq!(report[0].returns, MetricValue::Value(15.0));
        assert_eq!(report[0].net_sales, MetricValue::Value(85.0));
        assert_eq!(report[0].ad_spend, MetricValue::Value(25.0));
        assert_eq!(report[0].net_roas, MetricValue::Value(3.4));
        assert_eq!(report[0].sales_period.date_start, "2026-01-01");
        assert_eq!(
            report[0].spend_period.as_ref().unwrap().date_end,
            "2026-01-01"
        );
        assert_eq!(report[0].sales_sources[0].source, "ventas.csv");
        assert_eq!(report[0].sales_sources[0].first_row, 2);
        assert_eq!(report[0].sales_sources[0].last_row, 2);
        assert_eq!(report[0].sales_sources.len(), 1);
        assert_eq!(report[0].spend_sources[0].source, "gasto.csv");
        let changed_spend = spend.replace(",25,", ",50,");
        let recalculated =
            net_sales_from_csv("ventas.csv", sales, "gasto.csv", &changed_spend).unwrap();
        assert_eq!(recalculated[0].net_roas, MetricValue::Value(1.7));
    }

    #[test]
    fn no_inventa_roas_sin_vinculo_gasto_o_moneda_compatible() {
        let sales = "date,campaign,revenue,returns,currency\n2026-01-01,A,100,0,EUR\n";
        let unmatched = "date,campaign,spend,currency\n2026-01-01,B,25,EUR\n";
        let report = net_sales_from_csv("ventas.csv", sales, "gasto.csv", unmatched).unwrap();
        assert_eq!(report[0].net_roas, MetricValue::Missing);
        assert!(
            report[0]
                .unavailable_reason
                .as_deref()
                .unwrap()
                .contains("vínculo")
        );
        let zero = "date,campaign,spend,currency\n2026-01-01,A,0,EUR\n";
        let report = net_sales_from_csv("ventas.csv", sales, "gasto.csv", zero).unwrap();
        assert_eq!(report[0].net_roas, MetricValue::NoBase);
        let foreign = "date,campaign,spend,currency\n2026-01-01,A,25,USD\n";
        let report = net_sales_from_csv("ventas.csv", sales, "gasto.csv", foreign).unwrap();
        assert!(
            report[0]
                .unavailable_reason
                .as_deref()
                .unwrap()
                .contains("moneda")
        );
    }

    #[test]
    fn las_devoluciones_ausentes_son_incompletas_en_cualquier_orden() {
        let spend = "date,campaign,spend,currency\n2026-01-01,A,25,EUR\n2026-01-02,A,25,EUR\n";
        for rows in [
            "2026-01-01,A,100,,EUR\n2026-01-02,A,50,5,EUR\n",
            "2026-01-01,A,50,5,EUR\n2026-01-02,A,100,,EUR\n",
        ] {
            let sales = format!("date,campaign,revenue,returns,currency\n{rows}");
            let report = net_sales_from_csv("ventas.csv", &sales, "gasto.csv", spend).unwrap();
            assert_eq!(report[0].returns, MetricValue::Missing);
            assert_eq!(report[0].net_sales, MetricValue::Missing);
            assert_eq!(report[0].net_roas, MetricValue::Missing);
        }
    }

    #[test]
    fn una_fila_duplicada_no_resta_devoluciones_dos_veces() {
        let sales = "date,campaign,revenue,returns,currency\n2026-01-01,A,100,15,EUR\n2026-01-01,A,100,15,EUR\n";
        let spend = "date,campaign,spend,currency\n2026-01-01,A,25,EUR\n";
        let report = net_sales_from_csv("ventas.csv", sales, "gasto.csv", spend).unwrap();
        assert_eq!(report[0].gross_sales, MetricValue::Value(100.0));
        assert_eq!(report[0].returns, MetricValue::Value(15.0));
        assert_eq!(report[0].net_sales, MetricValue::Value(85.0));
        assert_eq!(report[0].sales_sources.len(), 1);
        assert_eq!(report[0].sales_sources[0].first_row, 2);
        assert_eq!(report[0].sales_sources[0].last_row, 2);
    }

    #[test]
    fn muestra_compartida_suma_antes_de_dividir_y_cero_impresiones_no_tiene_base() {
        // Filas de distinto peso: 50 de 1.000 es un 5 %, no la media de 10 % y 3,75 %.
        let csv = "date,campaign,impressions,clicks,currency\n\
                   2026-01-01,A,200,20,EUR\n\
                   2026-01-02,A,800,30,EUR\n\
                   2026-01-01,Pausada,0,0,EUR\n";
        let report = report_from_csv("muestra.csv", csv).unwrap();
        let a = &report[0];
        assert_eq!(a.impressions, Some(1000));
        assert_eq!(a.clicks, Some(50));
        assert_eq!(a.ctr, MetricValue::Value(0.05));
        // La campaña sin impresiones solo deja sin base su propia tasa.
        assert_eq!(report[1].campaign.as_deref(), Some("Pausada"));
        assert_eq!(report[1].ctr, MetricValue::NoBase);
    }

    #[test]
    fn avisa_de_muestra_insuficiente_sin_tomar_la_ausencia_como_cero() {
        assert_eq!(sample_warning(Some(1000), Some(10)), None);
        assert_eq!(
            sample_warning(Some(1000), Some(4)).as_deref(),
            Some(
                "muestra insuficiente: 4 conversiones (mínimo 10); no sirve para elegir una campaña ganadora"
            )
        );
        assert_eq!(
            sample_warning(Some(999), None).as_deref(),
            Some(
                "muestra insuficiente: 999 impresiones (mínimo 1000) y faltan conversiones para medirla; no sirve para elegir una campaña ganadora"
            )
        );

        let csv = "date,campaign,impressions,clicks,conversions,currency\n\
                   2026-01-01,Grande,5000,200,20,EUR\n\
                   2026-01-01,Pequena,1000,40,4,EUR\n";
        let report = report_from_csv("muestra.csv", csv).unwrap();
        assert_eq!(report[0].sample_warning, None);
        assert!(
            report[1]
                .sample_warning
                .as_deref()
                .unwrap()
                .contains("4 conversiones")
        );
        // Sin aviso, el campo no aparece en el JSON: los consumidores antiguos no cambian.
        let json = serde_json::to_string(&report[0]).unwrap();
        assert!(!json.contains("sample_warning"), "{json}");
    }

    #[test]
    fn no_calcula_roas_si_los_periodos_no_coinciden() {
        let sales = "date,campaign,revenue,returns,currency\n2026-01-01,A,100,15,EUR\n";
        let spend = "date,campaign,spend,currency\n2026-01-02,A,25,EUR\n";
        let report = net_sales_from_csv("ventas.csv", sales, "gasto.csv", spend).unwrap();
        assert_eq!(report[0].net_roas, MetricValue::Missing);
        assert_eq!(report[0].ad_spend, MetricValue::Value(25.0));
        assert_eq!(report[0].sales_period.date_start, "2026-01-01");
        assert_eq!(
            report[0].spend_period.as_ref().unwrap().date_start,
            "2026-01-02"
        );
        assert!(
            report[0]
                .unavailable_reason
                .as_deref()
                .unwrap()
                .contains("periodo")
        );
    }
}
