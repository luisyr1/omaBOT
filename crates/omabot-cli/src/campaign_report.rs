//! `omabot informe-campana ARCHIVO.csv` y `omabot informe-ventas-netas`: métricas locales de campaña (#917).
//! Con `--comparar ANTERIOR.csv ACTUAL.csv`, diferencias entre dos periodos.
//!
//! Solo lee los ficheros: no conecta con el daemon ni usa la red. El cálculo es de
//! [`omabot_proto::campaign_report`]; aquí se lee con límites y se presenta. Todo lo que viene
//! del CSV o del nombre del fichero se neutraliza antes de llegar a la terminal.

use std::path::Path;

use omabot_proto::campaign_report::{
    CampaignMetrics, ComparedMetric, MIN_SAMPLE_CONVERSIONS, MIN_SAMPLE_IMPRESSIONS, MetricUnit,
    MetricValue, NetSalesCampaign, PeriodComparison, PeriodSpan, RULES_VERSION, SourceRange,
    compare_periods, duplicate_notice, net_sales_from_csv, report_from_csv,
};

use crate::Res;
use crate::local_csv::{plain, read_csv_quiet, unsafe_char};

const HELP: &str = "uso: omabot informe-campana [--json] ARCHIVO.csv
     omabot informe-campana [--json] --comparar ANTERIOR.csv ACTUAL.csv";
const NET_SALES_HELP: &str = "uso: omabot informe-ventas-netas [--json] VENTAS.csv GASTO.csv
     ventas: fecha, campaña, ingresos (bruto), devoluciones, moneda
     gasto: fecha, campaña, gasto, moneda";

const COMPARISON_FOOTER: &str = "
## Cómo leer la comparación

- Diferencia = actual − anterior. En CTR y conversión por clic, en puntos porcentuales (p. p.).
- Cambio = diferencia ÷ anterior × 100. «Sin base»: el valor anterior no existe o es cero.
- CTR = clics ÷ impresiones × 100
- Conversión por clic = conversiones ÷ clics × 100
- CPA = gasto ÷ conversiones, en la moneda de la campaña
- ROAS = ingresos ÷ gasto

Cada total se suma antes de dividir, las tasas no se suman y el resultado se redondea a dos decimales.
En una tasa, «Sin base» indica que su denominador es cero. «Sin dato»: falta algún valor necesario; no se toma como cero.
Solo se comparan campañas con el mismo nombre y la misma moneda, sin convertirla.
La duración va de la primera a la última fecha con filas; un día intermedio sin ninguna fila no se detecta.
En las filas de origen, la cabecera del CSV es la fila 1.
Un cambio entre periodos coincide en el tiempo con lo que pasó, pero no demuestra que lo causara: correlación no es causalidad.
Las cifras no señalan una campaña ganadora; con muestra insuficiente, ni siquiera sirven para elegirla.
";

const FOOTER: &str = "
## Fórmulas

- CTR = clics ÷ impresiones × 100
- Conversión por clic = conversiones ÷ clics × 100
- CPA = gasto ÷ conversiones, en la moneda de la fila
- ROAS = ingresos ÷ gasto

Cada total se suma antes de dividir y el resultado se redondea a dos decimales.
«Sin base»: el denominador es cero. «Sin dato»: falta algún valor necesario; no se toma como cero.
En las filas de origen, la cabecera del CSV es la fila 1.
Las monedas no se convierten ni se mezclan.
Las cifras describen lo ocurrido: una diferencia entre campañas es una correlación, no prueba la causa.
No se señala una campaña ganadora; con muestra insuficiente, las cifras ni siquiera sirven para elegirla.
";

const NET_SALES_FOOTER: &str = "
## Fórmulas

- Venta neta = pedidos brutos − devoluciones, en la moneda de la campaña
- ROAS neto = venta neta ÷ gasto comprobado, en veces

La venta neta no es el saldo liquidado: no descuenta comisiones, retenciones ni plazos de cobro del medio de pago.
Solo se calcula el ROAS neto si la campaña, la moneda y el periodo coinciden en los dos archivos; si no, el motivo lo explica.
Cada total se suma antes de dividir. «Sin base»: el gasto es cero. «Sin dato»: falta algún valor necesario; no se toma como cero.
Para recalcular con otro gasto, cambia el archivo de gasto y vuelve a ejecutar la orden.
En las filas de origen, la cabecera del CSV es la fila 1.
";

pub(super) fn cmd_campaign_report(args: &[String]) -> Res<()> {
    let (input, json) = parse(args)?;
    let out = match input {
        Input::Single(path) => build(Path::new(path), json)?,
        Input::Compare(previous, current) => {
            build_comparison(Path::new(previous), Path::new(current), json)?
        }
    };
    print!("{out}");
    Ok(())
}

/// Compara ventas brutas/devoluciones con gasto comprobado desde dos CSV locales.
pub(super) fn cmd_net_sales(args: &[String]) -> Res<()> {
    let (json, paths): (bool, Vec<_>) =
        args.iter()
            .fold((false, Vec::new()), |(json, mut paths), arg| {
                if arg == "--json" {
                    (true, paths)
                } else {
                    paths.push(arg.as_str());
                    (json, paths)
                }
            });
    if paths.len() != 2 {
        return Err(NET_SALES_HELP.into());
    }
    let read = |path: &str, label: &str| -> Res<(String, String)> {
        let text = read_csv_quiet(Path::new(path)).map_err(|error| error.describe(label))?;
        let source = Path::new(path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Ok((source, text))
    };
    let (sales_name, sales_csv) = read(paths[0], "el archivo de ventas")?;
    let (spend_name, spend_csv) = read(paths[1], "el archivo de gasto")?;
    let report = net_sales_from_csv(&sales_name, &sales_csv, &spend_name, &spend_csv)
        .map_err(|error| format!("no se pudo interpretar el CSV: {}", plain(&error.0)))?;
    if json {
        print!("{}", json_line(&report)?);
    } else {
        print!("{}", render_net_sales(&report));
    }
    Ok(())
}

fn render_net_sales(report: &[NetSalesCampaign]) -> String {
    let mut out = String::from(
        "# Ventas netas y gasto de campaña\n\n\
         | Campaña | Moneda | Periodo ventas | Periodo gasto | Bruto | Devoluciones | Neto | Gasto | ROAS neto | Motivo | Fuentes |\n\
         | --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |\n",
    );
    for item in report {
        let amount = |value: MetricValue| metric(value, 1.0, &format!(" {}", item.currency));
        let spend_period = item
            .spend_period
            .as_ref()
            .map(|period| format!("{} a {}", period.date_start, period.date_end))
            .unwrap_or_else(|| "—".into());
        let spend_source = if item.spend_sources.is_empty() {
            "—".into()
        } else {
            sources(&item.spend_sources)
        };
        out.push_str(&format!(
            "| {} | {} | {} a {} | {} | {} | {} | {} | {} | {} | {} | ventas: {}; gasto: {} |\n",
            campaign_name(item.campaign.as_deref()),
            markdown(&item.currency),
            item.sales_period.date_start,
            item.sales_period.date_end,
            spend_period,
            amount(item.gross_sales),
            amount(item.returns),
            amount(item.net_sales),
            amount(item.ad_spend),
            metric(item.net_roas, 1.0, ""),
            item.unavailable_reason.as_deref().unwrap_or("—"),
            sources(&item.sales_sources),
            spend_source
        ));
    }
    out.push_str(&format!(
        "\n## Origen y reglas\n\n\
         - Filtros: ninguno. Se usan todas las filas con datos, agrupadas por campaña y moneda; las filas repetidas idénticas no se suman.\n\
         - Reglas: versión {RULES_VERSION}. Mismos archivos y misma versión dan las mismas cifras.\n"
    ));
    out.push_str(NET_SALES_FOOTER);
    out
}

/// Origen común de un informe: fuentes, periodo, filtros y versión de las reglas.
fn origin_section(report: &[CampaignMetrics]) -> String {
    let mut rows: Vec<usize> = report
        .iter()
        .flat_map(|m| m.sources.iter())
        .flat_map(|range| range.first_row..=range.last_row)
        .collect();
    rows.sort_unstable();
    rows.dedup();
    let source = report
        .iter()
        .flat_map(|m| m.sources.first())
        .next()
        .map(|range| range.source.clone())
        .unwrap_or_default();
    let mut ranges: Vec<SourceRange> = Vec::new();
    for row in rows {
        match ranges.last_mut() {
            Some(last) if last.last_row + 1 == row => last.last_row = row,
            _ => ranges.push(SourceRange {
                source: source.clone(),
                first_row: row,
                last_row: row,
            }),
        }
    }
    let start = report.iter().map(|m| m.date_start.as_str()).min();
    let end = report.iter().map(|m| m.date_end.as_str()).max();
    let period = match (start, end) {
        (Some(start), Some(end)) => format!("{start} a {end}"),
        _ => "Sin dato".into(),
    };
    format!(
        "- Fuente: {}.\n\
         - Periodo: {period}.\n\
         - Filtros: ninguno. Se usan todas las filas con datos, agrupadas por campaña y moneda; las filas vacías y las repetidas idénticas no se suman.\n\
         - Reglas: versión {RULES_VERSION}. Muestra mínima por campaña: {MIN_SAMPLE_IMPRESSIONS} impresiones y {MIN_SAMPLE_CONVERSIONS} conversiones. Misma entrada y misma versión dan las mismas cifras.\n",
        sources(&ranges)
    )
}

#[derive(Debug, PartialEq)]
enum Input<'a> {
    Single(&'a str),
    Compare(&'a str, &'a str),
}

fn parse(args: &[String]) -> Res<(Input<'_>, bool)> {
    let (mut paths, mut json, mut compare, mut literal) = (Vec::new(), false, false, false);
    for arg in args {
        match arg.as_str() {
            "--" if !literal => literal = true,
            "--json" if !literal => json = true,
            "--comparar" if !literal => compare = true,
            other if !literal && other.starts_with('-') => {
                return Err(format!("opción desconocida: {}\n{HELP}", plain(other)));
            }
            other => paths.push(other),
        }
    }
    let input = match (compare, paths.as_slice()) {
        (false, [path]) => Input::Single(path),
        (true, [previous, current]) => Input::Compare(previous, current),
        (false, []) => return Err(HELP.into()),
        (false, _) => return Err(format!("solo se admite un archivo\n{HELP}")),
        (true, _) => {
            return Err(format!(
                "--comparar necesita dos archivos: el anterior y el actual\n{HELP}"
            ));
        }
    };
    Ok((input, json))
}

fn build(path: &Path, json: bool) -> Res<String> {
    let report = load(path, "el archivo")?;
    if json {
        report.iter().map(json_line).collect()
    } else {
        Ok(render_markdown(&report))
    }
}

fn build_comparison(previous: &Path, current: &Path, json: bool) -> Res<String> {
    let comparison = compare_periods(
        &load(previous, "el archivo anterior")?,
        &load(current, "el archivo actual")?,
    );
    if json {
        json_line(&comparison)
    } else {
        Ok(render_comparison(&comparison))
    }
}

fn load(path: &Path, label: &str) -> Res<Vec<CampaignMetrics>> {
    let csv = read_csv_quiet(path).map_err(|error| error.describe(label))?;
    // Solo el nombre: el informe se comparte y la ruta puede identificar a la persona.
    let source = path.file_name().unwrap_or_default().to_string_lossy();
    let report = report_from_csv(&source, &csv)
        .map_err(|e| format!("no se pudo interpretar {label}: {}", plain(&e.0)))?;
    if report.is_empty() {
        return Err(format!("{label} no tiene filas de datos"));
    }
    Ok(report)
}

/// Un objeto por línea, como las demás órdenes con `--json`.
pub(super) fn json_line<T: serde::Serialize>(value: &T) -> Res<String> {
    let mut out = String::new();
    let line = serde_json::to_string(value).map_err(|e| e.to_string())?;
    // serde_json no escapa DEL, los controles C1 ni los de dirección. Fuera de las
    // cadenas no pueden aparecer, así que escaparlos aquí conserva el valor.
    for c in line.chars() {
        if unsafe_char(c) {
            let mut units = [0; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out.push('\n');
    Ok(out)
}

fn render_markdown(report: &[CampaignMetrics]) -> String {
    let mut out = String::from(
        "# Informe de campañas\n\n\
         | Campaña | Moneda | Periodo | CTR | Conversión por clic | CPA | ROAS | Fuente |\n\
         | --- | --- | --- | ---: | ---: | ---: | ---: | --- |\n",
    );
    let mut notices = String::new();
    for m in report {
        let campaign = campaign_name(m.campaign.as_deref());
        let currency = markdown(&m.currency);
        out.push_str(&format!(
            "| {campaign} | {currency} | {} a {} | {} | {} | {} | {} | {} |\n",
            m.date_start,
            m.date_end,
            metric(m.ctr, 100.0, " %"),
            metric(m.click_conversion_rate, 100.0, " %"),
            metric(m.cpa, 1.0, &format!(" {currency}")),
            metric(m.roas, 1.0, ""),
            sources(&m.sources),
        ));
        if !m.incomplete_days.is_empty() {
            notices.push_str(&format!(
                "- Campaña {campaign} ({currency}): faltan datos en {}.\n",
                m.incomplete_days.join(", ")
            ));
        }
        if !m.missing_dates.is_empty() {
            notices.push_str(&format!(
                "- Campaña {campaign} ({currency}): periodo diario incompleto; sin filas para {}.\n",
                m.missing_dates.join(", ")
            ));
        }
        if m.missing_dates_truncated {
            notices.push_str("- Aviso: periodo demasiado largo para listar los días sin datos.\n");
        }
        if !m.duplicate_rows.is_empty() {
            let rows: Vec<_> = m.duplicate_rows.iter().map(usize::to_string).collect();
            notices.push_str(&format!(
                "- Campaña {campaign} ({currency}): filas repetidas que no se han sumado: {}.\n",
                rows.join(", ")
            ));
        }
        for d in &m.possible_duplicates {
            notices.push_str(&format!(
                "- Campaña {campaign} ({currency}): {}.\n",
                duplicate_notice(d.row, d.repeats_row)
            ));
        }
        if let Some(warning) = &m.sample_warning {
            notices.push_str(&format!("- Campaña {campaign} ({currency}): {warning}.\n"));
        }
    }
    if !notices.is_empty() {
        out.push_str("\n## Avisos\n\n");
        out.push_str(&notices);
    }
    out.push_str("\n## Origen y reglas\n\n");
    out.push_str(&origin_section(report));
    out.push_str(FOOTER);
    out
}

fn render_comparison(comparison: &PeriodComparison) -> String {
    let mut out = String::from("# Comparación de periodos\n\n");
    let mut notices = String::new();
    let periods = (&comparison.previous_period, &comparison.current_period);
    if let (Some(previous), Some(current)) = periods {
        out.push_str(&format!(
            "- Anterior: {}\n- Actual: {}\n",
            period(previous),
            period(current)
        ));
        if let Some(overlap) = &comparison.overlap {
            notices.push_str(&format!(
                "- Los periodos se solapan: {}.\n",
                period(overlap)
            ));
        }
        if comparison.different_duration {
            notices.push_str(&format!(
                "- Los periodos no duran lo mismo: {} antes y {} ahora. Los totales no son directamente comparables.\n",
                days(previous.days),
                days(current.days)
            ));
        }
    }
    let mut sections = String::new();
    for c in &comparison.campaigns {
        let currency = markdown(&c.currency);
        let title = format!("{} ({currency})", campaign_name(c.campaign.as_deref()));
        sections.push_str(&format!("\n## {title}\n\n"));
        for (label, side) in [("anterior", &c.previous), ("actual", &c.current)] {
            let Some(m) = side else {
                sections.push_str(&format!("- Periodo {label}: la campaña no aparece.\n"));
                notices.push_str(&format!(
                    "- Campaña {title}: no aparece en el periodo {label}; no se calcula la diferencia.\n"
                ));
                continue;
            };
            sections.push_str(&format!(
                "- Periodo {label}: {} a {}; {}\n",
                m.date_start,
                m.date_end,
                sources(&m.sources)
            ));
            if !m.incomplete_days.is_empty() {
                notices.push_str(&format!(
                    "- Campaña {title}, periodo {label}: días incompletos: {}.\n",
                    m.incomplete_days.join(", ")
                ));
            }
            if !m.missing_dates.is_empty() {
                notices.push_str(&format!(
                    "- Campaña {title}, periodo {label}: periodo diario incompleto; sin filas para {}.\n",
                    m.missing_dates.join(", ")
                ));
            }
            if m.missing_dates_truncated {
                notices
                    .push_str("- Aviso: periodo demasiado largo para listar los días sin datos.\n");
            }
            if !m.duplicate_rows.is_empty() {
                let rows: Vec<_> = m.duplicate_rows.iter().map(usize::to_string).collect();
                notices.push_str(&format!(
                    "- Campaña {title}, periodo {label}: filas repetidas que no se han sumado: {}.\n",
                    rows.join(", ")
                ));
            }
            for d in &m.possible_duplicates {
                notices.push_str(&format!(
                    "- Campaña {title}, archivo {label}: {}.\n",
                    duplicate_notice(d.row, d.repeats_row)
                ));
            }
            if let Some(warning) = &m.sample_warning {
                notices.push_str(&format!("- Campaña {title}, periodo {label}: {warning}.\n"));
            }
        }
        // Una campaña puede cubrir menos días que el archivo en el que está.
        let span = |side: &Option<CampaignMetrics>| Some(side.as_ref()?.period()?.days);
        if let (Some(previous), Some(current)) = (span(&c.previous), span(&c.current))
            && previous != current
        {
            notices.push_str(&format!(
                "- Campaña {title}: sus datos cubren {} antes y {} ahora.\n",
                days(previous),
                days(current)
            ));
        }
        sections.push_str(
            "\n| Métrica | Anterior | Actual | Diferencia | Cambio |\n\
             | --- | ---: | ---: | ---: | ---: |\n",
        );
        for change in &c.changes {
            let money = format!(" {currency}");
            let (scale, unit, difference_unit) = match change.unit {
                MetricUnit::Count | MetricUnit::Ratio => (1.0, "", ""),
                MetricUnit::Currency => (1.0, money.as_str(), money.as_str()),
                MetricUnit::Fraction => (100.0, " %", " p. p."),
            };
            let decimals = if change.unit == MetricUnit::Count {
                0
            } else {
                2
            };
            let value = |side: &Option<CampaignMetrics>, value| match side {
                None => "No aparece".into(),
                Some(_) if decimals == 0 => number(value, 1.0, 0, "", false),
                Some(_) => metric(value, scale, unit),
            };
            sections.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                metric_name(change.metric),
                value(&c.previous, change.previous),
                value(&c.current, change.current),
                number(change.difference, scale, decimals, difference_unit, true),
                number(change.relative_change, 100.0, 2, " %", true),
            ));
        }
    }
    if !notices.is_empty() {
        out.push_str("\n## Avisos\n\n");
        out.push_str(&notices);
    }
    out.push_str(&sections);
    out.push_str("\n## Origen y reglas\n");
    for label in ["anterior", "actual"] {
        let side: Vec<CampaignMetrics> = comparison
            .campaigns
            .iter()
            .filter_map(|c| {
                if label == "anterior" {
                    c.previous.clone()
                } else {
                    c.current.clone()
                }
            })
            .collect();
        out.push_str(&format!("\n### Archivo {label}\n\n"));
        out.push_str(&origin_section(&side));
    }
    out.push_str(COMPARISON_FOOTER);
    out
}

fn campaign_name(name: Option<&str>) -> String {
    name.map_or_else(|| "*Sin campaña*".into(), markdown)
}

fn metric_name(metric: ComparedMetric) -> &'static str {
    match metric {
        ComparedMetric::Impressions => "Impresiones",
        ComparedMetric::Clicks => "Clics",
        ComparedMetric::Conversions => "Conversiones",
        ComparedMetric::Spend => "Gasto",
        ComparedMetric::Revenue => "Ingresos",
        ComparedMetric::Ctr => "CTR",
        ComparedMetric::ClickConversionRate => "Conversión por clic",
        ComparedMetric::Cpa => "CPA",
        ComparedMetric::Roas => "ROAS",
    }
}

fn period(span: &PeriodSpan) -> String {
    format!(
        "{} a {} ({})",
        span.date_start,
        span.date_end,
        days(span.days)
    )
}

fn days(count: i64) -> String {
    format!("{count} {}", if count == 1 { "día" } else { "días" })
}

fn metric(value: MetricValue, scale: f64, unit: &str) -> String {
    number(value, scale, 2, unit, false)
}

/// Con `signed`, los aumentos llevan «+»; el cero va siempre sin signo.
fn number(value: MetricValue, scale: f64, decimals: usize, unit: &str, signed: bool) -> String {
    match value {
        MetricValue::NoBase => "Sin base".into(),
        MetricValue::Missing => "Sin dato".into(),
        MetricValue::Value(v) => {
            let text = format!("{:.decimals$}", (v * scale).abs()).replace('.', ",");
            let sign = match v {
                v if v < 0.0 => "-",
                v if v > 0.0 && signed => "+",
                _ => "",
            };
            // Un valor pequeño no es un cero.
            if v != 0.0 && text == "0,00" {
                let side = if v > 0.0 { '<' } else { '>' };
                format!("{side} {sign}0,01{unit}")
            } else {
                format!("{sign}{text}{unit}")
            }
        }
    }
}

/// «ventas.csv, filas 2-4, 7»: todos los tramos salen de la misma fuente.
fn sources(ranges: &[SourceRange]) -> String {
    let Some(first) = ranges.first() else {
        return "Sin dato".into();
    };
    let rows: Vec<_> = ranges
        .iter()
        .map(|r| {
            if r.first_row == r.last_row {
                r.first_row.to_string()
            } else {
                format!("{}-{}", r.first_row, r.last_row)
            }
        })
        .collect();
    let label = if first.first_row == first.last_row && ranges.len() == 1 {
        "fila"
    } else {
        "filas"
    };
    format!("{}, {label} {}", markdown(&first.source), rows.join(", "))
}

/// Texto literal dentro de una celda: sin formato, HTML, enlaces ni columnas de más.
fn markdown(text: &str) -> String {
    let mut out = String::new();
    for c in plain(text).chars() {
        // «:», «@» y el punto de «www.» evitan los enlaces automáticos.
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~' | '&' | '$' | ':' | '@'
        ) || (c == '.' && out.to_ascii_lowercase().ends_with("www"))
        {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};

    use super::*;
    use crate::local_csv::MAX_BYTES;

    const HEADER: &str = "date,campaign,impressions,clicks,conversions,spend,revenue,currency\n";

    fn report(csv: &str, json: bool) -> Res<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ventas.csv");
        fs::write(&path, csv).unwrap();
        build(&path, json)
    }

    fn rows(rows: &str) -> String {
        report(&format!("{HEADER}{rows}"), false).unwrap()
    }

    #[test]
    fn shows_the_issue_example_with_source_and_formulas() {
        let out = rows("2026-01-01,Invierno,1000,40,4,80,240,EUR\n");
        assert!(
            out.contains(
                "| Invierno | EUR | 2026-01-01 a 2026-01-01 | 4,00 % | 10,00 % | 20,00 EUR | 3,00 | ventas.csv, fila 2 |\n"
            ),
            "{out}"
        );
        assert!(out.ends_with(FOOTER));
        for line in [
            "- Campaña Invierno (EUR): muestra insuficiente: 4 conversiones (mínimo 10); no sirve para elegir una campaña ganadora.",
            "- Fuente: ventas.csv, fila 2.",
            "- Periodo: 2026-01-01 a 2026-01-01.",
            "- Filtros: ninguno. Se usan todas las filas con datos, agrupadas por campaña y moneda; las filas vacías y las repetidas idénticas no se suman.",
            "- Reglas: versión 1. Muestra mínima por campaña: 1000 impresiones y 10 conversiones. Misma entrada y misma versión dan las mismas cifras.",
        ] {
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
    }

    #[test]
    fn a_large_enough_sample_has_no_notices_and_origin_spans_all_groups() {
        let out = rows(
            "2026-01-01,A,5000,200,20,80,240,EUR\n2026-01-03,B,5000,200,20,80,240,USD\n2026-01-02,A,5000,200,20,80,240,EUR\n",
        );
        assert!(!out.contains("## Avisos"), "{out}");
        // A ocupa las filas 2 y 4 y B la 3: el origen común las une.
        assert!(out.contains("| ventas.csv, filas 2, 4 |"), "{out}");
        assert!(out.contains("- Fuente: ventas.csv, filas 2-4.\n"), "{out}");
        assert!(
            out.contains("- Periodo: 2026-01-01 a 2026-01-03.\n"),
            "{out}"
        );
        assert!(out.contains("correlación, no prueba la causa"), "{out}");
    }

    #[test]
    fn net_sales_markdown_separates_net_sales_from_settled_balance() {
        let report = net_sales_from_csv(
            "ventas.csv",
            "date,campaign,revenue,returns,currency\n2026-01-01,Invierno,100,15,EUR\n",
            "gasto.csv",
            "date,campaign,spend,currency\n2026-01-01,Invierno,25,EUR\n",
        )
        .unwrap();
        let out = render_net_sales(&report);
        assert!(
            out.contains(
                "| Invierno | EUR | 2026-01-01 a 2026-01-01 | 2026-01-01 a 2026-01-01 | 100,00 EUR | 15,00 EUR | 85,00 EUR | 25,00 EUR | 3,40 | — | ventas: ventas.csv, fila 2; gasto: gasto.csv, fila 2 |\n"
            ),
            "{out}"
        );
        assert!(
            out.contains("La venta neta no es el saldo liquidado"),
            "{out}"
        );
        assert!(out.contains("- Reglas: versión 1."), "{out}");
        assert!(out.ends_with(NET_SALES_FOOTER));
        assert_eq!(render_net_sales(&report), out);
    }

    #[test]
    fn distinguishes_zero_base_missing_data_and_tiny_values() {
        let out = rows("2026-01-01,Cero,0,0,0,0,0,EUR\n");
        assert!(
            out.contains("| Sin base | Sin base | Sin base | Sin base |"),
            "{out}"
        );

        let out = rows(
            "2026-01-01,A,100000,1,1,5,5,EUR\n2026-01-02,B,10,,1,5,,EUR\n2026-01-02,B,10,,1,5,,EUR\n",
        );
        assert!(out.contains("| < 0,01 % | 100,00 % |"), "{out}");
        assert!(
            out.contains("| Sin dato | Sin dato | 5,00 EUR | Sin dato |"),
            "{out}"
        );
        assert!(
            out.contains("- Campaña B (EUR): faltan datos en 2026-01-02.\n"),
            "{out}"
        );
        assert!(
            out.contains("filas repetidas que no se han sumado: 4."),
            "{out}"
        );
    }

    #[test]
    fn keeps_currencies_apart_and_lists_every_source_range() {
        let out = rows(
            "2026-01-01,A,100,10,1,10,20,EUR\n2026-01-02,A,100,10,1,10,20,EUR\n2026-01-02,A,100,10,1,30,30,USD\n2026-01-03,A,100,10,1,10,20,EUR\n",
        );
        assert!(
            out.contains("| 10,00 EUR | 2,00 | ventas.csv, filas 2-3, 5 |"),
            "{out}"
        );
        assert!(
            out.contains("| 30,00 USD | 1,00 | ventas.csv, fila 4 |"),
            "{out}"
        );
    }

    #[test]
    fn accepts_decimal_comma_and_missing_campaign() {
        let out = report(
            "date;impressions;clicks;conversions;spend;revenue;currency\n2026-01-01;100;4;2;41,50;83,00;EUR\n",
            false,
        )
        .unwrap();
        assert!(out.contains("| *Sin campaña* | EUR |"), "{out}");
        assert!(out.contains("| 20,75 EUR | 2,00 |"), "{out}");
    }

    #[test]
    fn spanish_excel_headers_keep_the_json_field_names() {
        let csv = "\u{feff}Fecha;Campaña;Impresiones;Clics;Conversiones;Gasto;Ingresos;Moneda\r\n2026-01-01;Invierno;1000;40;4;80,00;240,00;EUR\r\n";
        let english = format!("{HEADER}2026-01-01,Invierno,1000,40,4,80,240,EUR\n");
        for json in [false, true] {
            assert_eq!(report(csv, json), report(&english, json));
        }
        let json = report(csv, true).unwrap();
        assert!(json.contains("\"impressions\":1000"), "{json}");
    }

    #[test]
    fn neutralizes_markdown_and_terminal_sequences() {
        let out = rows(
            "2026-01-01,\"a|b\\|\u{1b}[31m\u{9b}2J\u{202e}\n<b>[x](https://e.example) www.e.example\",10,1,1,1,1,E|R\n",
        );
        assert!(
            out.contains(
                "| a\\|b\\\\\\|\u{fffd}\\[31m\u{fffd}2J\u{fffd} \\<b\\>\\[x\\](https\\://e.example) www\\.e.example | E\\|R |"
            ),
            "{out}"
        );
        assert!(!out.chars().any(|c| c != '\n' && unsafe_char(c)));
    }

    #[test]
    fn json_is_one_safe_object_per_line_and_keeps_values() {
        let csv = format!(
            "{HEADER}2026-01-01,\"a\u{1b}\u{9b}\u{202e}\u{e0041}\",1000,40,4,80,240,EUR\n2026-01-01,b,0,0,0,0,0,USD\n"
        );
        let out = report(&csv, true).unwrap();
        assert!(!out.chars().any(|c| c != '\n' && unsafe_char(c)), "{out}");
        let parsed: Vec<CampaignMetrics> = out
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(parsed, report_from_csv("ventas.csv", &csv).unwrap());
    }

    #[test]
    fn same_input_gives_the_same_output() {
        let csv = format!(
            "{HEADER}2026-01-01,B,30,7,3,10,20,USD\n2026-01-01,A,30,7,3,10,20,EUR\n2026-01-01,A,30,7,3,10,20,USD\n"
        );
        for json in [false, true] {
            assert_eq!(report(&csv, json), report(&csv, json));
        }
    }

    #[test]
    fn explains_unusable_files() {
        let dir = tempfile::tempdir().unwrap();
        let error = |path: &Path| build(path, false).unwrap_err();
        assert_eq!(
            error(&dir.path().join("no\u{1b}.csv")),
            "no existe el archivo"
        );
        assert_eq!(error(dir.path()), "el archivo no es un archivo normal");

        let path = dir.path().join("datos.csv");
        fs::write(&path, b"date,currency\n\xff").unwrap();
        assert!(error(&path).contains("no está en UTF-8"));

        let file = File::create(&path).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        assert!(error(&path).contains("supera el límite de 5 MiB"));

        for (csv, expected) in [
            ("", "CSV vacío"),
            (HEADER, "no tiene filas de datos"),
            (
                "date,clicks\n2026-01-01,1\n",
                "Faltan columnas obligatorias: moneda/currency.",
            ),
            (
                "currency,clicks\nEUR,1\n",
                "Faltan columnas obligatorias: fecha/date.",
            ),
            ("\u{1b}x,\u{1b}x\n", "Cabecera duplicada: «\u{fffd}x»"),
        ] {
            let message = report(csv, false).unwrap_err();
            assert!(message.contains(expected), "{message}");
        }
    }

    #[test]
    fn interpretation_errors_do_not_show_input_paths() {
        let dir = tempfile::tempdir().unwrap();
        let distinctive = dir.path().join("ruta-identificable-917");
        fs::create_dir(&distinctive).unwrap();
        let invalid = distinctive.join("nombre-distintivo.csv");
        fs::write(&invalid, "date,clicks\n2026-01-01,1\n").unwrap();

        let single_error = build(&invalid, false).unwrap_err();
        assert!(
            single_error.starts_with("no se pudo interpretar el archivo:"),
            "{single_error}"
        );
        assert!(
            !single_error.contains("ruta-identificable-917"),
            "{single_error}"
        );
        assert!(
            !single_error.contains("nombre-distintivo.csv"),
            "{single_error}"
        );

        let previous_error = build_comparison(&invalid, &invalid, false).unwrap_err();
        assert!(
            previous_error.starts_with("no se pudo interpretar el archivo anterior:"),
            "{previous_error}"
        );
        assert!(
            !previous_error.contains("ruta-identificable-917"),
            "{previous_error}"
        );
        assert!(
            !previous_error.contains("nombre-distintivo.csv"),
            "{previous_error}"
        );

        let valid = distinctive.join("otro-nombre-distintivo.csv");
        fs::write(&valid, format!("{HEADER}2026-01-01,A,1,1,1,1,1,EUR\n")).unwrap();
        let current_error = build_comparison(&valid, &invalid, false).unwrap_err();
        assert!(
            current_error.starts_with("no se pudo interpretar el archivo actual:"),
            "{current_error}"
        );
        assert!(
            !current_error.contains("ruta-identificable-917"),
            "{current_error}"
        );
        assert!(
            !current_error.contains("nombre-distintivo.csv"),
            "{current_error}"
        );
    }

    #[test]
    fn read_errors_do_not_show_input_paths() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir
            .path()
            .join("ruta-identificable-lectura/ausente-distintivo.csv");
        let missing_error = build(&missing, false).unwrap_err();
        assert_eq!(missing_error, "no existe el archivo");
        assert!(!missing_error.contains("ruta-identificable-lectura"));
        assert!(!missing_error.contains("ausente-distintivo.csv"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_devices() {
        let error = build(Path::new("/dev/null"), false).unwrap_err();
        assert!(error.contains("no es un archivo normal"), "{error}");
    }

    #[test]
    fn parses_arguments() {
        let v = |args: &[&str]| args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse(&v(&["a.csv", "--json"])),
            Ok((Input::Single("a.csv"), true))
        );
        assert_eq!(
            parse(&v(&["--", "--json"])),
            Ok((Input::Single("--json"), false))
        );
        for args in [
            &["--comparar", "a.csv", "b.csv", "--json"][..],
            &["--json", "--comparar", "a.csv", "b.csv"],
        ] {
            assert_eq!(
                parse(&v(args)),
                Ok((Input::Compare("a.csv", "b.csv"), true))
            );
        }
        for bad in [
            &[][..],
            &["a.csv", "b.csv"],
            &["--otro", "a.csv"],
            &["--comparar"],
            &["--comparar", "a.csv"],
            &["--comparar", "a.csv", "b.csv", "c.csv"],
        ] {
            assert!(parse(&v(bad)).is_err(), "{bad:?}");
        }
    }

    fn comparison(previous: &str, current: &str, json: bool) -> String {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["antes.csv", "ahora.csv"].map(|name| dir.path().join(name));
        for (path, rows) in paths.iter().zip([previous, current]) {
            fs::write(path, format!("{HEADER}{rows}")).unwrap();
        }
        build_comparison(&paths[0], &paths[1], json).unwrap()
    }

    #[test]
    fn comparison_shows_values_differences_units_and_sources() {
        let out = comparison(
            "2026-01-01,Invierno,1000,40,4,80,240,EUR\n",
            "2026-01-02,Invierno,2000,100,20,200,400,EUR\n",
            false,
        );
        for line in [
            "- Anterior: 2026-01-01 a 2026-01-01 (1 día)",
            "## Invierno (EUR)",
            "- Periodo anterior: 2026-01-01 a 2026-01-01; antes.csv, fila 2",
            "- Periodo actual: 2026-01-02 a 2026-01-02; ahora.csv, fila 2",
            "| Impresiones | 1000 | 2000 | +1000 | +100,00 % |",
            "| Gasto | 80,00 EUR | 200,00 EUR | +120,00 EUR | +150,00 % |",
            "| CTR | 4,00 % | 5,00 % | +1,00 p. p. | +25,00 % |",
            "| Conversión por clic | 10,00 % | 20,00 % | +10,00 p. p. | +100,00 % |",
            "| CPA | 20,00 EUR | 10,00 EUR | -10,00 EUR | -50,00 % |",
            "| ROAS | 3,00 | 2,00 | -1,00 | -33,33 % |",
        ] {
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
        // El único aviso es la muestra pequeña del periodo anterior (4 conversiones).
        let notices: Vec<_> = out.lines().filter(|l| l.starts_with("- Campaña")).collect();
        assert_eq!(
            notices,
            [
                "- Campaña Invierno (EUR), periodo anterior: muestra insuficiente: 4 conversiones (mínimo 10); no sirve para elegir una campaña ganadora."
            ],
            "{out}"
        );
        for line in [
            "### Archivo anterior",
            "- Fuente: antes.csv, fila 2.",
            "### Archivo actual",
            "- Fuente: ahora.csv, fila 2.",
            "- Periodo: 2026-01-02 a 2026-01-02.",
        ] {
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
        assert!(out.contains("correlación no es causalidad"), "{out}");
        assert!(out.ends_with(COMPARISON_FOOTER));
    }

    #[test]
    fn comparison_warns_and_does_not_invent_values() {
        let out = comparison(
            "2026-01-01,A,0,0,1,5,5,EUR\n2026-01-03,A,0,0,1,5,5,EUR\n2026-01-01,Vieja,9,1,1,1,1,EUR\n",
            "2026-01-03,A,10,1,,5,5,EUR\n2026-01-03,A,10,1,,5,5,EUR\n2026-01-03,Nueva,9,1,1,1,1,USD\n",
            false,
        );
        for line in [
            "- Los periodos se solapan: 2026-01-03 a 2026-01-03 (1 día).",
            "- Los periodos no duran lo mismo: 3 días antes y 1 día ahora. Los totales no son directamente comparables.",
            "- Campaña A (EUR): sus datos cubren 3 días antes y 1 día ahora.",
            "- Campaña A (EUR), periodo actual: días incompletos: 2026-01-03.",
            "- Campaña A (EUR), periodo actual: filas repetidas que no se han sumado: 3.",
            "- Campaña Vieja (EUR): no aparece en el periodo actual; no se calcula la diferencia.",
            "- Campaña Nueva (USD): no aparece en el periodo anterior; no se calcula la diferencia.",
            "| Impresiones | 0 | 10 | +10 | Sin base |",
            "| Conversiones | 2 | Sin dato | Sin dato | Sin dato |",
            "| CTR | Sin base | 10,00 % | Sin base | Sin base |",
            "| Clics | 1 | No aparece | Sin dato | Sin dato |",
            "| Clics | No aparece | 1 | Sin dato | Sin base |",
        ] {
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
    }

    #[test]
    fn comparison_json_is_one_safe_object_and_keeps_values() {
        let out = comparison(
            "2026-01-01,\"a\u{1b}\u{202e}\",1000,40,4,80,240,EUR\n",
            "2026-01-02,\"a\u{1b}\u{202e}\",2000,100,20,200,400,EUR\n",
            true,
        );
        assert_eq!(out.lines().count(), 1);
        assert!(!out.chars().any(|c| c != '\n' && unsafe_char(c)), "{out}");
        let parsed: PeriodComparison = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed.campaigns[0].changes.len(), 9);
        assert_eq!(
            parsed.campaigns[0].campaign.as_deref(),
            Some("a\u{1b}\u{202e}")
        );
    }

    const DUPLICATE: &str = "posible duplicado: fila 3 repite la fila 2 con otro formato y se ha sumado; si es un error, quítala del archivo";

    #[test]
    fn identical_text_rows_keep_only_the_old_notice() {
        let row = "2026-01-01,A,1000,40,4,80,240,EUR\n";
        let out = rows(&format!("{row}{row}"));
        assert!(
            out.contains("- Campaña A (EUR): filas repetidas que no se han sumado: 3.\n"),
            "{out}"
        );
        assert!(!out.contains("posible duplicado"), "{out}");

        let json = report(&format!("{HEADER}{row}{row}"), true).unwrap();
        let parsed: CampaignMetrics = serde_json::from_str(json.trim()).unwrap();
        assert_eq!(parsed.duplicate_rows, [3]);
        assert!(parsed.possible_duplicates.is_empty());
        assert_eq!(parsed.impressions, Some(1000));
    }

    #[test]
    fn warns_about_exact_repeats_without_changing_totals() {
        // «80,0» y «80» son el mismo gasto: aviso, pero la fila se sigue sumando.
        let csv = "fecha;campaña;impresiones;clics;conversiones;gasto;ingresos;moneda\n\
                   2026-01-01;Invierno;1000;40;4;80;240;EUR\n\
                   2026-01-01;Invierno;1000;40;4;80,0;240;EUR\n";
        let out = report(csv, false).unwrap();
        assert!(
            out.contains(&format!("- Campaña Invierno (EUR): {DUPLICATE}.\n")),
            "{out}"
        );
        assert!(
            out.contains("| 20,00 EUR | 3,00 | ventas.csv, filas 2-3 |"),
            "{out}"
        );
        assert!(!out.contains("/"), "{out}");

        let json = report(csv, true).unwrap();
        let parsed: CampaignMetrics = serde_json::from_str(json.trim()).unwrap();
        assert_eq!(parsed.impressions, Some(2000));
        assert_eq!(parsed.possible_duplicates[0].notice, DUPLICATE);
        assert_eq!(parsed.possible_duplicates[0].file, None);
    }

    #[test]
    fn rows_that_differ_only_in_spend_are_not_repeats() {
        let out = rows("2026-01-01,A,1000,40,4,80,240,EUR\n2026-01-01,A,1000,40,4,81,240,EUR\n");
        assert!(!out.contains("posible duplicado"), "{out}");
        assert!(!out.contains("filas repetidas"), "{out}");
        let json = report(
            &format!(
                "{HEADER}2026-01-01,A,1000,40,4,80,240,EUR\n2026-01-01,A,1000,40,4,81,240,EUR\n"
            ),
            true,
        )
        .unwrap();
        assert!(json.contains("\"possible_duplicates\":[]"), "{json}");
    }

    #[test]
    fn comparison_names_the_file_of_each_repeat_without_paths() {
        let rows = "2026-01-01,A,1000,40,4,80,240,EUR\n2026-01-01,A,1000,40,4,80.0,240,EUR\n";
        let out = comparison(rows, rows, false);
        for side in ["anterior", "actual"] {
            let line = format!("- Campaña A (EUR), archivo {side}: {DUPLICATE}.");
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
        assert!(!out.contains('/'), "{out}");
        assert!(out.contains("| Impresiones | 2000 | 2000 | 0 |"), "{out}");

        let json = comparison(rows, rows, true);
        assert!(!json.contains('/'), "{json}");
        let parsed: PeriodComparison = serde_json::from_str(&json).unwrap();
        let campaign = &parsed.campaigns[0];
        for (side, metrics) in [
            ("anterior", &campaign.previous),
            ("actual", &campaign.current),
        ] {
            let duplicate = &metrics.as_ref().unwrap().possible_duplicates[0];
            assert_eq!(duplicate.file.as_deref(), Some(side));
            assert_eq!(duplicate.notice, format!("archivo {side}: {DUPLICATE}"));
        }
    }

    #[test]
    fn comparison_keeps_only_the_old_notice_for_identical_text_rows() {
        let row = "2026-01-01,A,1000,40,4,80,240,EUR\n";
        let rows = format!("{row}{row}");
        let out = comparison(&rows, &rows, false);
        for side in ["anterior", "actual"] {
            let line = format!(
                "- Campaña A (EUR), periodo {side}: filas repetidas que no se han sumado: 3."
            );
            assert!(out.lines().any(|l| l == line), "{line}\n{out}");
        }
        assert!(!out.contains("posible duplicado"), "{out}");
        assert!(out.contains("| Impresiones | 1000 | 1000 | 0 |"), "{out}");

        let json = comparison(&rows, &rows, true);
        let parsed: PeriodComparison = serde_json::from_str(&json).unwrap();
        let campaign = &parsed.campaigns[0];
        for metrics in [&campaign.previous, &campaign.current] {
            let metrics = metrics.as_ref().unwrap();
            assert_eq!(metrics.duplicate_rows, [3]);
            assert!(metrics.possible_duplicates.is_empty());
            assert_eq!(metrics.impressions, Some(1000));
        }
    }

    #[test]
    fn signed_numbers_keep_tiny_changes_visible() {
        let show = |v| number(MetricValue::Value(v), 1.0, 2, "", true);
        assert_eq!(show(0.0), "0,00");
        assert_eq!(show(0.001), "< +0,01");
        assert_eq!(show(-0.001), "> -0,01");
        assert_eq!(show(-1.5), "-1,50");
    }
}
