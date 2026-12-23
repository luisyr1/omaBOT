//! Presentación del comparador local de Search Console (#920).

use omabot_proto::campaign_report::MetricValue;
use omabot_proto::search_report::{SearchComparison, SearchReport};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::Path;

use crate::local_csv::ReadError;

const MAX_ROWS: usize = 200;
const DEFAULT_THRESHOLD: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Options<'a> {
    pub previous: &'a str,
    pub current: &'a str,
    pub json: bool,
    pub threshold: u64,
    pub volume: u64,
    pub device: Option<&'a str>,
    pub country: Option<&'a str>,
    pub export_tasks: Option<&'a str>,
    pub revision: Option<&'a str>,
}

const DEFAULT_VOLUME: u64 = 1000;
const EXPORT_ROW_LIMITS: [usize; 4] = [1000, 5000, 10000, 50000];
const COVERAGE_NOTE: &str =
    "Las sumas de este informe cubren solo las filas exportadas, no todo el tráfico del sitio";
const HELP: &str = "uso: omabot informe-busquedas ANTERIOR.csv ACTUAL.csv [--json] [--pais PAIS] [--dispositivo DISPOSITIVO] [--umbral N] [--volumen N] [--exportar-tareas SALIDA.csv] [--revision AAAA-MM-DD]\n--pais y --dispositivo filtran ambos periodos antes de calcular medianas y competencia.\nMuestra pequeña: menos de N impresiones (por defecto, 100; --umbral 0 lo desactiva).\nVolumen alto: al menos N impresiones (por defecto, 1000); --volumen 0 desactiva esta marca.\n--exportar-tareas crea una tarea por comparación marcada; --revision fija la próxima revisión (por defecto, hoy + 28 días).";

pub(super) fn run(args: &[String]) -> crate::Res<()> {
    let options = parse_options(args)?;
    let previous_path = std::path::Path::new(options.previous);
    let current_path = std::path::Path::new(options.current);
    let previous_csv = read_csv(previous_path)?;
    let current_csv = read_csv(current_path)?;
    let mut report = omabot_proto::search_report::compare_csv(
        "anterior",
        &previous_csv,
        "actual",
        &current_csv,
        options.threshold,
    )
    .map_err(|error| {
        let previous_name = previous_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let current_name = current_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let detail = error
            .0
            .replace(
                "archivo anterior",
                &format!("archivo anterior «{previous_name}»"),
            )
            .replace(
                "Archivo anterior",
                &format!("Archivo anterior «{previous_name}»"),
            )
            .replace(
                "archivo actual",
                &format!("archivo actual «{current_name}»"),
            )
            .replace(
                "Archivo actual",
                &format!("Archivo actual «{current_name}»"),
            );
        format!("no se pudo comparar el CSV: {detail}")
    })?;
    filter_report(&mut report, options.device, options.country)?;
    let summary = export_summary(&report);
    let output = if let Some(path) = options.export_tasks {
        let revision = revision_date(options.revision)?;
        export_tasks(&report, options.volume, Path::new(path), &revision)?
    } else if options.json {
        super::campaign_report::json_line(&json_report(&report, options.volume, &summary))?
    } else {
        render_markdown(&report, options.threshold, options.volume, &summary)
    };
    print!("{output}");
    Ok(())
}

fn read_csv(path: &std::path::Path) -> crate::Res<String> {
    crate::local_csv::read_csv_quiet(path).map_err(|error| match error {
        ReadError::NotFound => "no existe uno de los archivos indicados".into(),
        other => other.describe("el archivo"),
    })
}

pub(super) fn parse_options(args: &[String]) -> Result<Options<'_>, String> {
    let mut paths = Vec::new();
    let mut json = false;
    let mut threshold = DEFAULT_THRESHOLD;
    let mut volume = DEFAULT_VOLUME;
    let mut device = None;
    let mut country = None;
    let mut export_tasks = None;
    let mut revision = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--dispositivo" => {
                i += 1;
                device = Some(
                    args.get(i)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| "--dispositivo necesita un valor".to_owned())?
                        .as_str(),
                );
            }
            "--pais" => {
                i += 1;
                country = Some(
                    args.get(i)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| "--pais necesita un valor".to_owned())?
                        .as_str(),
                );
            }
            "--umbral" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err("--umbral necesita un número entero no negativo".into());
                };
                threshold = value
                    .parse()
                    .map_err(|_| "--umbral necesita un número entero no negativo".to_owned())?;
            }
            "--volumen" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err("--volumen necesita un número entero no negativo".into());
                };
                volume = value
                    .parse()
                    .map_err(|_| "--volumen necesita un número entero no negativo".to_owned())?;
            }
            "--exportar-tareas" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err("--exportar-tareas necesita un archivo de salida".into());
                };
                export_tasks = Some(value.as_str());
            }
            "--revision" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err("--revision necesita una fecha AAAA-MM-DD".into());
                };
                revision = Some(value.as_str());
            }
            value if value.starts_with('-') => {
                return Err(format!("opción desconocida\n{HELP}"));
            }
            path => paths.push(path),
        }
        i += 1;
    }
    match paths.as_slice() {
        [previous, current] => {
            if json && export_tasks.is_some() {
                return Err("--exportar-tareas no se combina con --json".into());
            }
            if revision.is_some() && export_tasks.is_none() {
                return Err("--revision requiere --exportar-tareas".into());
            }
            Ok(Options {
                previous,
                current,
                json,
                threshold,
                volume,
                device,
                country,
                export_tasks,
                revision,
            })
        }
        _ => Err(HELP.into()),
    }
}

fn filter_report(
    report: &mut SearchReport,
    device: Option<&str>,
    country: Option<&str>,
) -> crate::Res<()> {
    if device.is_some()
        && !report
            .comparisons
            .iter()
            .any(|row| row.key.device.is_some())
    {
        return Err("no se puede filtrar por dispositivo: el CSV no incluye ese dato".into());
    }
    if country.is_some()
        && !report
            .comparisons
            .iter()
            .any(|row| row.key.country.is_some())
    {
        return Err("no se puede filtrar por país: el CSV no incluye ese dato".into());
    }
    report.comparisons.retain(|row| {
        device.is_none_or(|value| {
            row.key
                .device
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(value))
        }) && country.is_none_or(|value| {
            row.key
                .country
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(value))
        })
    });
    report.possible_internal_competition.retain(|row| {
        device.is_none_or(|value| {
            row.device
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(value))
        }) && country.is_none_or(|value| {
            row.country
                .as_deref()
                .is_some_and(|v| v.eq_ignore_ascii_case(value))
        })
    });
    Ok(())
}

fn revision_date(value: Option<&str>) -> crate::Res<String> {
    let date = if let Some(value) = value {
        if value.len() != 10 {
            return Err("fecha de revisión inválida: usa AAAA-MM-DD".into());
        }
        value
            .parse::<jiff::civil::Date>()
            .map_err(|_| "fecha de revisión inválida: usa AAAA-MM-DD".to_owned())?
    } else {
        jiff::ZonedDateTime::now()
            .date()
            .checked_add(jiff::Span::new().days(28))
            .map_err(|_| "no se pudo calcular la fecha de revisión".to_owned())?
    };
    Ok(date.to_string())
}

const TASK_HYPOTHESIS: &str = "el título o la descripción podrían no responder a la consulta";
const TASK_PROPOSAL: &str = "revisar título y descripción";
const TASK_SUCCESS: &str = "CTR actual frente a la mediana del segmento";
const TASK_DROP_HYPOTHESIS: &str = "la página podría haber perdido visibilidad en esta consulta";
const TASK_DROP_PROPOSAL: &str =
    "revisar cambios recientes de contenido y cobertura para esta consulta";
const TASK_DROP_SUCCESS: &str = "recuperar clics en el próximo periodo comparable";
const TASK_COMPETITION_HYPOTHESIS: &str = "varias páginas podrían competir por la misma consulta";
const TASK_COMPETITION_PROPOSAL: &str =
    "revisar la intención y diferenciación de las páginas antes de consolidar";
const TASK_COMPETITION_SUCCESS: &str = "una página objetivo clara para la consulta";

fn task_id(row: &SearchComparison, kind: Option<&str>) -> String {
    let mut hash = Sha256::new();
    for value in [
        row.key.query.as_deref(),
        row.key.page.as_deref(),
        row.key.device.as_deref(),
        row.key.country.as_deref(),
    ] {
        match value {
            Some(value) => {
                hash.update([1]);
                hash.update((value.len() as u64).to_be_bytes());
                hash.update(value.as_bytes());
            }
            None => hash.update([0]),
        }
    }
    if let Some(kind) = kind {
        hash.update([2]);
        hash.update(kind.as_bytes());
    }
    let digest = hash.finalize();
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn csv_field(value: &str) -> String {
    let value = omabot_proto::contacts_report::neutralize_cell(value);
    let value = crate::local_csv::plain(&value);
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn export_tasks(
    report: &SearchReport,
    volume: u64,
    path: &Path,
    revision: &str,
) -> crate::Res<String> {
    let evaluated = omabot_proto::search_report::evaluate(report, volume);
    let mut csv = String::from(
        "id,url,consulta,dispositivo,país,observación,hipótesis,propuesta,indicador de éxito,próxima revisión,tipo\n",
    );
    for (index, row) in report.comparisons.iter().enumerate() {
        let mut kinds = Vec::new();
        if evaluated.high_volume_low_ctr[index] {
            kinds.push("ctr_bajo");
        }
        if evaluated.clicks_decline[index] {
            kinds.push("caida_clics");
        }
        for kind in kinds {
            let (hypothesis, proposal, success, label) = if kind == "ctr_bajo" {
                (TASK_HYPOTHESIS, TASK_PROPOSAL, TASK_SUCCESS, "CTR bajo")
            } else {
                (
                    TASK_DROP_HYPOTHESIS,
                    TASK_DROP_PROPOSAL,
                    TASK_DROP_SUCCESS,
                    "caída de clics",
                )
            };
            let observation = format!(
                "{}; periodo anterior: {} clics; periodo actual: {} clics, {} impresiones, CTR {}",
                label,
                row.previous
                    .clicks
                    .map_or_else(|| "sin datos".into(), |n| n.to_string()),
                row.current
                    .clicks
                    .map_or_else(|| "sin datos".into(), |n| n.to_string()),
                row.current
                    .impressions
                    .map_or_else(|| "sin datos".into(), |n| n.to_string()),
                metric(row.current.ctr, 100.0, "%")
            );
            let fields = [
                task_id(row, (kind != "ctr_bajo").then_some(kind)),
                row.key.page.clone().unwrap_or_default(),
                row.key.query.clone().unwrap_or_default(),
                row.key.device.clone().unwrap_or_default(),
                row.key.country.clone().unwrap_or_default(),
                observation,
                hypothesis.to_owned(),
                proposal.to_owned(),
                success.to_owned(),
                revision.to_owned(),
                kind.to_owned(),
            ];
            csv.push_str(
                &fields
                    .iter()
                    .map(|field| csv_field(field))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            csv.push('\n');
        }
    }
    for item in &report.possible_internal_competition {
        let pages = item.pages.join(", ");
        let observation = format!("Consulta compartida por varias páginas: {pages}");
        let mut hash = Sha256::new();
        // Sin las páginas: si aparece otra, es la misma tarea con más datos, no una nueva.
        hash.update((item.query.len() as u64).to_be_bytes());
        hash.update(item.query.as_bytes());
        for value in [item.device.as_deref(), item.country.as_deref()] {
            if let Some(value) = value {
                hash.update([1]);
                hash.update((value.len() as u64).to_be_bytes());
                hash.update(value.as_bytes());
            } else {
                hash.update([0]);
            }
        }
        hash.update(b"competencia");
        let id = hash.finalize()[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let fields = [
            id,
            item.pages.first().cloned().unwrap_or_default(),
            item.query.clone(),
            item.device.clone().unwrap_or_default(),
            item.country.clone().unwrap_or_default(),
            observation,
            TASK_COMPETITION_HYPOTHESIS.into(),
            TASK_COMPETITION_PROPOSAL.into(),
            TASK_COMPETITION_SUCCESS.into(),
            revision.into(),
            "competencia_interna".into(),
        ];
        csv.push_str(
            &fields
                .iter()
                .map(|field| csv_field(field))
                .collect::<Vec<_>>()
                .join(","),
        );
        csv.push('\n');
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists => "el archivo de salida ya existe y no se sobrescribe".to_owned(),
        ErrorKind::NotFound => "no existe la carpeta del archivo de salida".into(),
        ErrorKind::PermissionDenied => "no tienes permiso para crear el archivo de salida".into(),
        _ => format!("no se pudo crear el archivo de salida: {}", error.kind()),
    })?;
    if let Err(error) = file
        .write_all(csv.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(format!(
            "no se pudo escribir el archivo de salida: {}",
            error.kind()
        ));
    }
    Ok(format!(
        "Tareas exportadas: {}.\n",
        csv.lines().count().saturating_sub(1)
    ))
}

#[derive(Serialize)]
struct JsonReport<'a> {
    comparisons: Vec<SearchComparison>,
    possible_internal_competition: &'a [omabot_proto::search_report::QueryCompetition],
    competition_available: bool,
    unevaluated_segments: Vec<omabot_proto::search_report::SearchSegment>,
    export_summary: ExportSummary,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct ExportSummary {
    previous_rows: usize,
    current_rows: usize,
    previous_only_combinations: usize,
    current_only_combinations: usize,
    combinations_in_only_one_period: usize,
    possibly_truncated_files: Vec<PossiblyTruncatedFile>,
    coverage_note: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct PossiblyTruncatedFile {
    file: &'static str,
    rows: usize,
    message: String,
}

fn export_summary(report: &SearchReport) -> ExportSummary {
    use std::collections::BTreeSet;

    let mut previous_rows = BTreeSet::new();
    let mut current_rows = BTreeSet::new();
    let mut previous_only_combinations = 0;
    let mut current_only_combinations = 0;
    for comparison in &report.comparisons {
        for source in &comparison.previous.sources {
            previous_rows.extend(source.rows.iter().copied());
        }
        for source in &comparison.current.sources {
            current_rows.extend(source.rows.iter().copied());
        }
        let in_previous = !comparison.previous.sources.is_empty();
        let in_current = !comparison.current.sources.is_empty();
        match (in_previous, in_current) {
            (true, false) => previous_only_combinations += 1,
            (false, true) => current_only_combinations += 1,
            _ => {}
        }
    }
    let mut possibly_truncated_files = Vec::new();
    for (file, label, rows) in [
        ("previous", "anterior", previous_rows.len()),
        ("current", "actual", current_rows.len()),
    ] {
        if EXPORT_ROW_LIMITS.contains(&rows) {
            possibly_truncated_files.push(PossiblyTruncatedFile {
                file,
                rows,
                message: format!("el archivo {label} tiene {rows} filas de datos; parece cortado por un límite de exportación y faltan filas."),
            });
        }
    }
    ExportSummary {
        previous_rows: previous_rows.len(),
        current_rows: current_rows.len(),
        previous_only_combinations,
        current_only_combinations,
        combinations_in_only_one_period: previous_only_combinations + current_only_combinations,
        possibly_truncated_files,
        coverage_note: COVERAGE_NOTE,
    }
}

fn json_report<'a>(
    report: &'a SearchReport,
    volume: u64,
    summary: &ExportSummary,
) -> JsonReport<'a> {
    let evaluation = omabot_proto::search_report::evaluate(report, volume);
    let comparisons = report
        .comparisons
        .iter()
        .zip(evaluation.high_volume_low_ctr)
        .zip(evaluation.clicks_decline)
        .map(
            |((row, high_volume_low_ctr), clicks_decline)| SearchComparison {
                high_volume_low_ctr,
                clicks_decline,
                ..row.clone()
            },
        )
        .collect();
    JsonReport {
        comparisons,
        possible_internal_competition: &report.possible_internal_competition,
        competition_available: report.competition_available,
        unevaluated_segments: evaluation.unevaluated_segments,
        export_summary: summary.clone(),
    }
}

pub(super) fn render_markdown(
    report: &SearchReport,
    threshold: u64,
    volume: u64,
    summary: &ExportSummary,
) -> String {
    let evaluation = omabot_proto::search_report::evaluate(report, volume);
    let unevaluated_segments = &evaluation.unevaluated_segments;
    let mut rows: Vec<_> = report.comparisons.iter().collect();
    rows.sort_by(|a, b| {
        change_magnitude(b)
            .total_cmp(&change_magnitude(a))
            .then_with(|| a.key.cmp(&b.key))
    });
    let omitted = rows.len().saturating_sub(MAX_ROWS);
    rows.truncate(MAX_ROWS);

    let mut out = String::from("# Comparación de búsquedas\n\n");
    out.push_str(&format!("Filas de datos: {} (anterior) y {} (actual). Combinaciones presentes solo en un periodo: {} ({} anterior, {} actual).\n", summary.previous_rows, summary.current_rows, summary.combinations_in_only_one_period, summary.previous_only_combinations, summary.current_only_combinations));
    for file in &summary.possibly_truncated_files {
        out.push_str(&format!("Aviso: el archivo {} tiene {} filas de datos; parece cortado por un límite de exportación y faltan filas.\n", if file.file == "previous" { "anterior" } else { "actual" }, file.rows));
    }
    out.push_str(&format!("{COVERAGE_NOTE}.\n\n| Consulta | Página | Dispositivo | País | Clics anterior | Clics actual | Impresiones anterior | Impresiones actual | CTR anterior | CTR actual | Diferencia CTR (p. p.) | Cambio de clics | Aviso |\n| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |\n"));
    for row in rows {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            row.key
                .query
                .as_deref()
                .map_or_else(|| "No disponible".into(), cell),
            row.key
                .page
                .as_deref()
                .map_or_else(|| "No disponible".into(), cell),
            optional(&row.key.device),
            optional(&row.key.country),
            number(row.previous.clicks),
            number(row.current.clicks),
            number(row.previous.impressions),
            number(row.current.impressions),
            metric(row.previous.ctr, 100.0, " %"),
            metric(row.current.ctr, 100.0, " %"),
            metric(row.ctr_change_points, 1.0, " p. p."),
            metric(row.clicks_change_relative, 100.0, " %"),
            {
                let mut alerts = Vec::new();
                if row.small_sample {
                    alerts.push("muestra pequeña");
                }
                if evaluation
                    .high_volume_low_ctr
                    .iter()
                    .zip(&report.comparisons)
                    .any(|(flag, candidate)| *flag && candidate.key == row.key)
                {
                    alerts.push("volumen alto, CTR bajo");
                }
                alerts.join(", ")
            },
        ));
    }
    if threshold > 0 {
        out.push_str(&format!(
            "\nMuestra pequeña: menos de {threshold} impresiones.\n"
        ));
    }
    if volume > 0 {
        out.push_str(&format!("\nVolumen alto, CTR bajo: impresiones actuales ≥ {volume} y CTR menor que la mitad de la mediana de CTR de las filas actuales del mismo dispositivo y país con al menos {volume} impresiones.\n"));
        if !unevaluated_segments.is_empty() {
            out.push_str("Segmentos no evaluados (menos de 3 filas comparables):\n");
            for segment in unevaluated_segments {
                out.push_str(&format!(
                    "- Dispositivo: {}; país: {}\n",
                    optional(&segment.device),
                    optional(&segment.country)
                ));
            }
        }
    }
    if omitted > 0 {
        out.push_str(&format!(
            "\nSe omiten {omitted} filas; se muestran las 200 con mayor cambio absoluto de clics.\n"
        ));
    }
    if !report.possible_internal_competition.is_empty() {
        out.push_str("\n## Posible competencia interna\n\n| Consulta | Dispositivo | País | Páginas |\n| --- | --- | --- | --- |\n");
        for item in &report.possible_internal_competition {
            let pages = item
                .pages
                .iter()
                .map(|p| cell(p))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                cell(&item.query),
                optional(&item.device),
                optional(&item.country),
                pages
            ));
        }
    } else if !report.competition_available {
        out.push_str(
            "\nCompetencia entre páginas: no disponible con una sola dimensión exportada.\n",
        );
    }
    out
}

fn change_magnitude(row: &SearchComparison) -> f64 {
    match (row.previous.clicks, row.current.clicks) {
        (Some(a), Some(b)) => (b as f64 - a as f64).abs(),
        (None, None) => 0.0,
        _ => 0.0,
    }
}

fn number(value: Option<u64>) -> String {
    value.map_or_else(|| "sin datos".into(), |n| n.to_string())
}

fn metric(value: MetricValue, scale: f64, suffix: &str) -> String {
    match value {
        MetricValue::Value(n) => format!("{:.2}", n * scale).replace('.', ",") + suffix,
        MetricValue::NoBase => "sin base".into(),
        MetricValue::Missing => "sin datos".into(),
    }
}

fn optional(value: &Option<String>) -> String {
    value.as_deref().map_or_else(|| "sin datos".into(), cell)
}

fn cell(value: &str) -> String {
    let mut out = String::new();
    for c in crate::local_csv::plain(value).chars() {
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
    use super::*;

    #[test]
    fn csv_field_neutralizes_full_width_and_newline_formula_prefixes() {
        assert_eq!(csv_field("＝1+1"), "\"'＝1+1\"");
        // El salto y lo que le sigue se marcan por separado; el salto pasa después a espacio.
        assert_eq!(csv_field("\n=1+1"), "\"' '=1+1\"");
    }

    #[test]
    fn exporta_caidas_y_competencia_con_ids_estables_y_tipos_distintos() {
        let previous = "query,page,clicks,impressions\nq,/a,20,500\nq,/b,20,500\nq,/c,20,500\n";
        let current = "query,page,clicks,impressions\nq,/a,5,500\nq,/b,50,500\nq,/c,50,500\n";
        let report =
            omabot_proto::search_report::compare_csv("p", previous, "a", current, 100).unwrap();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let path_a = first.path().join("tasks.csv");
        let path_b = second.path().join("tasks.csv");
        export_tasks(&report, 100, &path_a, "2026-12-22").unwrap();
        export_tasks(&report, 100, &path_b, "2026-12-22").unwrap();
        let csv_a = std::fs::read_to_string(path_a).unwrap();
        let csv_b = std::fs::read_to_string(path_b).unwrap();
        assert_eq!(csv_a, csv_b);
        assert!(csv_a.contains("caida_clics"));
        assert!(csv_a.contains("competencia_interna"));
        assert!(csv_a.contains("/a, /b, /c"));
        assert!(csv_a.lines().next().unwrap().ends_with(",tipo"));

        // Otra página en competencia actualiza la misma tarea en vez de crear una nueva.
        let more = format!("{current}q,/d,30,500\n");
        let report =
            omabot_proto::search_report::compare_csv("p", previous, "a", &more, 100).unwrap();
        let third = tempfile::tempdir().unwrap();
        let path_c = third.path().join("tasks.csv");
        export_tasks(&report, 100, &path_c, "2026-12-22").unwrap();
        let csv_c = std::fs::read_to_string(path_c).unwrap();
        let id = |csv: &str| {
            let row = csv
                .lines()
                .find(|row| row.contains("competencia_interna"))
                .unwrap();
            row.split(',').next().unwrap().to_owned()
        };
        assert!(csv_c.contains("/c, /d"));
        assert_eq!(id(&csv_a), id(&csv_c));
    }

    #[test]
    fn parses_options_and_requires_two_files() {
        let args = [
            "antes.csv",
            "ahora.csv",
            "--umbral",
            "25",
            "--volumen",
            "1500",
            "--json",
        ]
        .map(str::to_owned);
        let options = parse_options(&args).unwrap();
        assert_eq!(options.previous, "antes.csv");
        assert_eq!(options.current, "ahora.csv");
        assert_eq!(options.threshold, 25);
        assert_eq!(options.volume, 1500);
        assert_eq!(options.device, None);
        assert_eq!(options.country, None);
        assert!(options.json);
        assert!(parse_options(&["antes.csv".into()]).is_err());
        assert!(parse_options(&["a".into(), "b".into(), "--umbral".into(), "-1".into()]).is_err());
        for invalid in ["-1", "abc", "18446744073709551616"] {
            let args = ["a", "b", "--volumen", invalid].map(str::to_owned);
            assert!(parse_options(&args).is_err(), "--volumen {invalid}");
        }
        let missing_volume = ["a", "b", "--volumen"].map(str::to_owned);
        assert!(parse_options(&missing_volume).is_err());
        let defaults_args = ["antes.csv".into(), "ahora.csv".into()];
        let defaults = parse_options(&defaults_args).unwrap();
        assert_eq!(defaults.threshold, 100);
        assert_eq!(defaults.volume, DEFAULT_VOLUME);
        let disabled_args = [
            "antes.csv".into(),
            "ahora.csv".into(),
            "--umbral".into(),
            "0".into(),
        ];
        let disabled = parse_options(&disabled_args).unwrap();
        assert_eq!(disabled.threshold, 0);
        let volume_disabled_args = [
            "antes.csv".into(),
            "ahora.csv".into(),
            "--volumen".into(),
            "0".into(),
        ];
        assert_eq!(parse_options(&volume_disabled_args).unwrap().volume, 0);
        let filtered = ["a", "b", "--pais", "ES", "--dispositivo", "mobile"].map(str::to_owned);
        let filtered = parse_options(&filtered).unwrap();
        assert_eq!(filtered.country, Some("ES"));
        assert_eq!(filtered.device, Some("mobile"));
        assert!(parse_options(&["a", "b", "--pais"].map(str::to_owned)).is_err());
    }

    #[test]
    fn renders_missing_values_baselines_small_samples_and_competition() {
        let previous = "query,page,device,country,clicks,impressions\nboots,/p1,mobile,usa,0,10\nboots,/p2,mobile,usa,1,10\n";
        let current = "query,page,device,country,clicks,impressions\nboots,/p1,mobile,usa,2,20\nboots,/p2,mobile,usa,,10\nnew,/p3,mobile,usa,,\n";
        let report =
            omabot_proto::search_report::compare_csv("antes", previous, "ahora", current, 30)
                .unwrap();
        let summary = export_summary(&report);
        let out = render_markdown(&report, 30, DEFAULT_VOLUME, &summary);
        assert!(out.contains("sin datos"), "{out}");
        assert!(out.contains("sin base"), "{out}");
        assert!(out.contains("muestra pequeña"), "{out}");
        assert!(
            out.contains("Muestra pequeña: menos de 30 impresiones"),
            "{out}"
        );
        assert!(out.contains("## Posible competencia interna"), "{out}");
        assert!(out.contains("boots | mobile | usa | /p1, /p2"), "{out}");
        let competition = out.split("## Posible competencia interna").nth(1).unwrap();
        assert!(
            !competition.contains("/p3"),
            "una fila sin impresiones no compite: {out}"
        );
    }

    #[test]
    fn markdown_limits_rows_by_absolute_click_change() {
        let mut previous = String::from("query,page,clicks,impressions\n");
        let mut current = String::from("query,page,clicks,impressions\n");
        for n in 0..201 {
            previous.push_str(&format!("q{n},/p,1,500\n"));
            current.push_str(&format!("q{n},/p,{},500\n", n + 2));
        }
        let report =
            omabot_proto::search_report::compare_csv("antes", &previous, "ahora", &current, 0)
                .unwrap();
        let summary = export_summary(&report);
        let out = render_markdown(&report, 0, DEFAULT_VOLUME, &summary);
        assert!(out.contains("Se omiten 1 filas"), "{out}");
        assert!(out.contains("| q200 |"), "{out}");
        assert!(!out.contains("| q0 |"));
    }

    #[test]
    fn zero_threshold_suppresses_small_sample_marks_and_note() {
        let previous = "query,page,clicks,impressions\nboots,/p,1,5\n";
        let current = "query,page,clicks,impressions\nboots,/p,2,8\n";
        let report =
            omabot_proto::search_report::compare_csv("antes", previous, "ahora", current, 0)
                .unwrap();
        let summary = export_summary(&report);
        let out = render_markdown(&report, 0, DEFAULT_VOLUME, &summary);

        assert!(!out.contains("muestra pequeña"), "{out}");
        assert!(!out.contains("Muestra pequeña:"), "{out}");
    }

    #[test]
    fn marca_ctr_bajo_con_mediana_del_segmento_y_omite_segmento_pequeno() {
        let current = "query,page,clicks,impressions,device,country\na,/a,10,1000,mobile,ES\nb,/b,40,1000,mobile,ES\nc,/c,60,1000,mobile,ES\nd,/d,10,1000,mobile,ES\ne,/e,1,1000,desktop,ES\nf,/f,10,1000,desktop,ES\ng,/g,1,1000,mobile,FR\n";
        let report =
            omabot_proto::search_report::compare_csv("antes", current, "ahora", current, 0)
                .unwrap();
        let summary = export_summary(&report);
        let out = render_markdown(&report, 0, 1000, &summary);
        assert!(out.contains("| /d |"));
        let low_ctr_row = out.lines().find(|line| line.contains("| /d |")).unwrap();
        assert!(
            low_ctr_row.contains("volumen alto, CTR bajo"),
            "{low_ctr_row}"
        );
        let small_segment = out.lines().find(|line| line.contains("| /e |")).unwrap();
        assert!(
            !small_segment.contains("volumen alto, CTR bajo"),
            "{small_segment}"
        );
        let other_country = out.lines().find(|line| line.contains("| /g |")).unwrap();
        assert!(
            !other_country.contains("volumen alto, CTR bajo"),
            "la mediana no debe mezclar países: {other_country}"
        );
        assert!(out.contains("Segmentos no evaluados (menos de 3 filas comparables)"));
        assert!(out.contains("Dispositivo: desktop; país: ES"));
        assert!(out.contains("Dispositivo: mobile; país: FR"));
        assert!(out.contains("menor que la mitad de la mediana de CTR"));

        let json = serde_json::to_value(json_report(&report, 1000, &summary)).unwrap();
        let low_ctr = json["comparisons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"]["page"] == "/d")
            .unwrap();
        assert_eq!(low_ctr["high_volume_low_ctr"], true);
        let unevaluated = json["unevaluated_segments"].as_array().unwrap();
        assert_eq!(unevaluated.len(), 2);
        assert!(
            unevaluated
                .iter()
                .any(|segment| { segment["device"] == "desktop" && segment["country"] == "ES" })
        );
        assert!(
            unevaluated
                .iter()
                .any(|segment| { segment["device"] == "mobile" && segment["country"] == "FR" })
        );

        assert!(HELP.contains("--volumen 0 desactiva esta marca"));
    }
}
