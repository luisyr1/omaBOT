//! `omabot revisar-contactos ARCHIVO.csv [ARCHIVO.csv …]`: revisión local de listas de
//! contactos (#916).
//!
//! Solo lee los ficheros: no conecta con el daemon ni usa la red. La clasificación es de
//! [`omabot_proto::contacts_report`]. La salida solo lleva textos fijos, recuentos y números de
//! lista y fila: ninguna celda del CSV, ni el nombre o la ruta del archivo, que también pueden
//! identificar; tampoco en los errores. Con varios archivos, el informe es el de
//! [`crate::contacts_lists`].

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use omabot_proto::contacts_report::{
    CONTACT_ID_KEY_LEN, CombinedRow, ContactClass, ContactRow, ContactsReport, ExclusionCause,
    ListOrigin, MAX_POSSIBLE_MATCHES, PossibleMatch, RankingRule, combine_csv_lists_with_ids,
    export_eligible_csv, neutralize_cell, report_from_csv,
};
use serde::Serialize;

use crate::Res;
use crate::contacts_lists;
use crate::local_csv::{ReadError, plain, read_csv_quiet};

const HELP: &str = "uso: omabot revisar-contactos [--json] ARCHIVO.csv [ARCHIVO.csv …] (hasta 5)\n     omabot revisar-contactos --exportar-aptos SALIDA.csv ARCHIVO.csv\n     omabot revisar-contactos --exportar-revision SALIDA.csv ARCHIVO.csv [ARCHIVO.csv …]";

/// Cabecera del CSV de `--exportar-revision`.
const REVIEW_HEADER: &str = "lista,fila,id_contacto,clase,apto,causa_exclusion";
const REVIEW_ID_NOTE: &str = "El id de contacto es el mismo para un correo en cualquier lista y ejecución en este equipo: se calcula con una clave guardada en la carpeta de datos de omaBOT. Sin esa clave no puede calcularse a partir de un correo; no la compartas.";

/// Clave de instalación del id de contacto, en la carpeta de datos de omaBOT.
const CONTACT_ID_KEY_FILE: &str = "contactos-id.key";

/// Cuántas listas se pueden cruzar de una vez.
const MAX_LISTS: usize = 5;

/// Con más filas, la tabla solo lleva las que hay que mirar.
pub(super) const MAX_FULL_TABLE: usize = 200;

const PRIVACY: &str = "Por privacidad no se muestran correos, nombres ni empresas: solo números de fila. La cabecera del CSV es la fila 1.";
pub(super) const ELIGIBLE: &str = "«Apto» significa que el archivo indica permiso y no consta baja. No es una autorización legal para contactar.";

pub(super) const CAUSES: [ExclusionCause; 5] = [
    ExclusionCause::InvalidEmail,
    ExclusionCause::Unsubscribed,
    ExclusionCause::PermissionUnknown,
    ExclusionCause::PermissionDenied,
    ExclusionCause::UnsubscribeUnknown,
];
pub(super) const COMBINED_CAUSES: [ExclusionCause; 6] = [
    ExclusionCause::InvalidEmail,
    ExclusionCause::UnsubscribeConflict,
    ExclusionCause::Unsubscribed,
    ExclusionCause::PermissionUnknown,
    ExclusionCause::PermissionDenied,
    ExclusionCause::UnsubscribeUnknown,
];

pub(super) fn cmd_contacts_report(args: &[String]) -> Res<()> {
    let (paths, json, export) = parse(args)?;
    let paths: Vec<&Path> = paths.into_iter().map(Path::new).collect();
    let out = match (paths.as_slice(), export) {
        ([path], Some(Export::Eligible(output))) => export_eligible(path, Path::new(output))?,
        (_, Some(Export::Review(output))) => {
            export_review(&paths, Path::new(output), &crate::data_dir())?
        }
        ([path], None) => build(path, json)?,
        (_, None) => contacts_lists::build(&paths, json)?,
        (_, Some(Export::Eligible(_))) => {
            return Err(format!(
                "--exportar-aptos admite un solo archivo de entrada\n{HELP}"
            ));
        }
    };
    print!("{out}");
    Ok(())
}

/// Qué se exporta y a qué archivo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Export<'a> {
    /// `--exportar-aptos`: los contactos aptos con sus columnas originales.
    Eligible(&'a str),
    /// `--exportar-revision`: una fila por fila de entrada, sin datos personales.
    Review(&'a str),
}

impl Export<'_> {
    fn flag(self) -> &'static str {
        match self {
            Export::Eligible(_) => "--exportar-aptos",
            Export::Review(_) => "--exportar-revision",
        }
    }
}

/// Rutas de entrada, `--json` y la exportación pedida.
type Parsed<'a> = (Vec<&'a str>, bool, Option<Export<'a>>);

fn parse(args: &[String]) -> Res<Parsed<'_>> {
    let (mut paths, mut json, mut literal) = (Vec::new(), false, false);
    let mut export: Option<Export> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" if !literal => literal = true,
            "--json" if !literal => json = true,
            flag @ ("--exportar-aptos" | "--exportar-revision") if !literal => {
                if export.is_some() {
                    return Err(format!(
                        "solo se indica una exportación, una vez (--exportar-aptos o --exportar-revision)\n{HELP}"
                    ));
                }
                // El valor se toma tal cual, aunque empiece por guion.
                let Some(output) = args.next() else {
                    return Err(format!("falta el archivo de salida de {flag}\n{HELP}"));
                };
                export = Some(if flag == "--exportar-aptos" {
                    Export::Eligible(output)
                } else {
                    Export::Review(output)
                });
            }
            // No se repite el argumento: podría ser un nombre de archivo que identifica.
            other if !literal && other.starts_with('-') => {
                return Err(format!(
                    "opción desconocida; si es un archivo que empieza por guion, pon -- delante\n{HELP}"
                ));
            }
            other if paths.len() < MAX_LISTS => paths.push(other),
            _ => {
                return Err(format!(
                    "se admiten como mucho {MAX_LISTS} archivos\n{HELP}"
                ));
            }
        }
    }
    if paths.is_empty() {
        return Err(HELP.into());
    }
    if let Some(export) = export.filter(|_| json) {
        return Err(format!(
            "{} no se combina con --json\n{HELP}",
            export.flag()
        ));
    }
    Ok((paths, json, export))
}

/// Escribe en `output`, que no debe existir, una fila por cada fila de datos de las listas:
/// lista, fila, id estable del contacto, clase, si es apto y la causa de exclusión. Nunca
/// lleva correos, nombres, empresas ni otras celdas. Con las mismas listas, en el mismo orden,
/// los bytes son idénticos con la misma clave de `data` ([`contact_id_key`]). Los errores no
/// nombran ningún archivo.
fn export_review(paths: &[&Path], output: &Path, data: &Path) -> Res<String> {
    // Con una sola lista, los errores son como los del informe de un archivo.
    let prefix = |list: usize| {
        if paths.len() > 1 {
            format!("lista {list}: ")
        } else {
            String::new()
        }
    };
    let mut csvs = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        csvs.push(read_unnamed(path).map_err(|e| format!("{}{e}", prefix(index + 1)))?);
    }
    let csvs: Vec<&str> = csvs.iter().map(String::as_str).collect();
    // Todo se prepara antes de crear la salida: un error no deja un archivo a medias. La clave
    // es de la instalación: crearla aunque luego falle una lista no deja nada a medias.
    let key = contact_id_key(data)?;
    let report = combine_csv_lists_with_ids(&csvs, Some(&key)).map_err(|e| {
        format!(
            "{}no se pudo interpretar el archivo: {}",
            prefix(e.list),
            plain(&e.error.0)
        )
    })?;
    if let Some(empty) = report.lists.iter().find(|list| list.rows == 0) {
        return Err(format!(
            "{}el archivo no tiene filas de datos",
            prefix(empty.list)
        ));
    }
    write_new(output, review_csv(&report.rows).as_bytes())?;
    Ok(format!(
        "Filas exportadas para revisión: {} (una por fila de entrada, sin correos, nombres ni empresas).\n{REVIEW_ID_NOTE}\n{ELIGIBLE}\n",
        report.rows.len()
    ))
}

/// Clave de instalación de [`stable_contact_id`](omabot_proto::contacts_report::stable_contact_id),
/// en `data`/[`CONTACT_ID_KEY_FILE`]. La primera vez se crea con bytes de `/dev/urandom` y
/// permisos 0600; después solo se lee. Se escribe completa en un archivo temporal propio
/// (`create_new`) y se publica con un enlace, que falla si ya existe: si dos ejecuciones la
/// crean a la vez, gana una y las dos leen la misma, y nadie lee nunca una clave a medias. Los
/// errores no llevan la ruta.
fn contact_id_key(data: &Path) -> Res<[u8; CONTACT_ID_KEY_LEN]> {
    let path = data.join(CONTACT_ID_KEY_FILE);
    if let Some(key) = read_contact_id_key(&path)? {
        return Ok(key);
    }
    create_contact_id_key(data, &path)?;
    read_contact_id_key(&path)?
        .ok_or_else(|| "no se pudo crear la clave del id de contacto".to_string())
}

/// `None` si la clave aún no existe. Solo se acepta un archivo normal (no un enlace simbólico)
/// y, en Unix, sin permisos para el grupo ni para otros: si otros pueden leerla, pueden
/// calcular los id a partir de correos. No se arregla sola: la persona decide.
fn read_contact_id_key(path: &Path) -> Res<Option<[u8; CONTACT_ID_KEY_LEN]>> {
    let unreadable = |detail: &dyn std::fmt::Display| {
        format!(
            "no se pudo leer la clave del id de contacto ({CONTACT_ID_KEY_FILE}, en la carpeta de datos de omaBOT): {detail}"
        )
    };
    let not_regular = || {
        unreadable(
            &"no es un archivo normal (¿un enlace o una carpeta?). Revísalo; si lo borras se crea otra clave, pero los id de exportaciones anteriores dejarán de coincidir",
        )
    };
    // Sin seguir enlaces: un enlace simbólico se rechaza, no se sigue.
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unreadable(&e.kind())),
    };
    if !before.file_type().is_file() {
        return Err(not_regular());
    }
    let file = fs::File::open(path).map_err(|e| unreadable(&e.kind()))?;
    // Lo abierto debe ser lo mismo que se comprobó (nadie lo ha cambiado por un enlace entre
    // medias), y sus permisos, privados.
    let opened = file.metadata().map_err(|e| unreadable(&e.kind()))?;
    if !opened.file_type().is_file() {
        return Err(not_regular());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (before.dev(), before.ino()) {
            return Err(not_regular());
        }
        if opened.mode() & 0o077 != 0 {
            return Err(unreadable(
                &"otros usuarios del equipo pueden leerla. Deja que solo la lea tu usuario (chmod 600) o bórrala para crear otra, aunque entonces los id de exportaciones anteriores dejarán de coincidir",
            ));
        }
    }
    let mut bytes = Vec::with_capacity(CONTACT_ID_KEY_LEN + 1);
    file.take(CONTACT_ID_KEY_LEN as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            format!(
                "no se pudo leer la clave del id de contacto ({CONTACT_ID_KEY_FILE}, en la carpeta de datos de omaBOT): {}",
                e.kind()
            )
        })?;
    bytes.try_into().map(Some).map_err(|_| {
        format!(
            "la clave del id de contacto ({CONTACT_ID_KEY_FILE}, en la carpeta de datos de omaBOT) está dañada: no tiene {CONTACT_ID_KEY_LEN} bytes. Si la borras se crea otra, pero los id de exportaciones anteriores dejarán de coincidir"
        )
    })
}

/// Crea la clave si no existe; si otra ejecución la ha creado antes, no hace nada.
fn create_contact_id_key(data: &Path, path: &Path) -> Res<()> {
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700);
    dirs.create(data).map_err(|e| {
        format!(
            "no se pudo crear la carpeta de datos de omaBOT para la clave del id de contacto: {}",
            e.kind()
        )
    })?;
    let mut key = [0u8; CONTACT_ID_KEY_LEN];
    fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut key))
        .map_err(|e| {
            format!(
                "no se pudo generar la clave del id de contacto: {}",
                e.kind()
            )
        })?;
    // Nombre propio de este proceso y de esta llamada.
    static ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let attempt = ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temporary = data.join(format!(
        ".{CONTACT_ID_KEY_FILE}.{}.{attempt}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&temporary)
        .and_then(|mut file| file.write_all(&key).and_then(|()| file.sync_all()));
    let published = written.and_then(|()| match fs::hard_link(&temporary, path) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        other => other,
    });
    // El temporal es nuestro: quitarlo no pisa nada ajeno.
    let _ = fs::remove_file(&temporary);
    published.map_err(|e| {
        format!(
            "no se pudo guardar la clave del id de contacto en la carpeta de datos de omaBOT: {}",
            e.kind()
        )
    })
}

/// CSV con BOM UTF-8 (para que las hojas de cálculo lean bien las tildes) y líneas en CRLF.
/// Las celdas son números, el id hexadecimal y textos fijos sin comas ni comillas; aun así
/// pasan por [`neutralize_cell`], como en `--exportar-aptos`.
fn review_csv(rows: &[CombinedRow]) -> String {
    let mut out = format!("\u{feff}{REVIEW_HEADER}\r\n");
    for row in rows {
        let cells = [
            row.origin.list.to_string(),
            row.origin.row.to_string(),
            row.stable_id.clone().unwrap_or_default(),
            class_pair(row.class, row.exclusion_cause).1.to_string(),
            if row.eligible { "sí" } else { "no" }.to_string(),
            row.exclusion_cause.map_or("", cause_label).to_string(),
        ];
        out.push_str(&cells.map(|cell| neutralize_cell(&cell)).join(","));
        out.push_str("\r\n");
    }
    out
}

/// Escribe los contactos aptos en `output`, que no debe existir: nunca se sobrescribe. Por
/// pantalla solo sale el recuento; los errores no nombran ninguno de los dos archivos.
fn export_eligible(input: &Path, output: &Path) -> Res<String> {
    let csv = read_unnamed(input)?;
    // Todo se prepara antes de crear la salida: un error no deja un archivo a medias.
    let export = export_eligible_csv(&csv)
        .map_err(|e| format!("no se pudo interpretar el archivo: {}", plain(&e.0)))?;
    if report_from_csv("", &csv).is_ok_and(|report| report.rows.is_empty()) {
        return Err("el archivo no tiene filas de datos".into());
    }
    write_new(output, export.csv.as_bytes())?;
    Ok(format!(
        "Contactos aptos exportados: {} (una fila por contacto, en el orden de los aptos).\n{ELIGIBLE}\n",
        export.contacts
    ))
}

/// Crea el archivo solo si no existe (sin carrera entre comprobar y crear) y, en Unix, legible
/// solo por quien lo crea: lleva datos personales.
fn write_new(path: &Path, bytes: &[u8]) -> Res<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => {
            "el archivo de salida ya existe y no se sobrescribe: indica otro nombre".to_string()
        }
        ErrorKind::NotFound => "no existe la carpeta del archivo de salida".into(),
        ErrorKind::PermissionDenied => "no tienes permiso para crear el archivo de salida".into(),
        _ => format!("no se pudo crear el archivo de salida: {}", e.kind()),
    })?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        // Lo acabamos de crear nosotros: quitarlo no pisa nada ajeno.
        let _ = fs::remove_file(path);
        return Err(format!(
            "no se pudo escribir el archivo de salida: {}",
            e.kind()
        ));
    }
    Ok(())
}

/// Lee un archivo sin nombrarlo en los errores: su nombre o su ruta pueden identificar.
pub(super) fn read_unnamed(path: &Path) -> Res<String> {
    read_csv_quiet(path).map_err(|e| match e {
        ReadError::NotFound => "no existe el archivo indicado".into(),
        other => other.describe("el archivo"),
    })
}

fn build(path: &Path, json: bool) -> Res<String> {
    let csv = read_unnamed(path)?;
    let report = report_from_csv("", &csv)
        .map_err(|e| format!("no se pudo interpretar el archivo: {}", plain(&e.0)))?;
    if report.rows.is_empty() {
        return Err("el archivo no tiene filas de datos".into());
    }
    if json {
        render_json(&report)
    } else {
        Ok(render_markdown(&report))
    }
}

struct Totals {
    uncertain_rows: usize,
    eligible_rows: usize,
    excluded: [(ExclusionCause, usize); 5],
}

fn totals(report: &ContactsReport) -> Totals {
    let count = |keep: &dyn Fn(&ContactRow) -> bool| report.rows.iter().filter(|r| keep(r)).count();
    Totals {
        uncertain_rows: count(&|r| r.class == ContactClass::UncertainMatch),
        eligible_rows: count(&|r| r.eligible),
        excluded: CAUSES.map(|cause| (cause, count(&|r| r.exclusion_cause == Some(cause)))),
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    privacy_note: &'a str,
    eligible_note: &'a str,
    ranking_note: &'a str,
    summary: JsonSummary,
    missing_columns: &'a [String],
    rows: Vec<JsonRow>,
    same_person_note: &'a str,
    possible_same_person: Vec<JsonPossibleMatch>,
    possible_same_person_truncated: bool,
}

#[derive(Serialize)]
struct JsonSummary {
    rows: usize,
    unique_contacts: usize,
    exact_duplicate_rows: usize,
    uncertain_match_rows: usize,
    eligible_contacts: usize,
    eligible_rows: usize,
    excluded_rows: Vec<JsonExcluded>,
}

#[derive(Serialize)]
struct JsonExcluded {
    cause: &'static str,
    rows: usize,
}

#[derive(Serialize)]
struct JsonRow {
    row: usize,
    class: &'static str,
    eligible: bool,
    exclusion_cause: Option<&'static str>,
    position: Option<usize>,
}

/// Un solo objeto en una línea, siempre con todas las filas.
fn render_json(report: &ContactsReport) -> Res<String> {
    let totals = totals(report);
    let value = JsonReport {
        privacy_note: PRIVACY,
        eligible_note: ELIGIBLE,
        ranking_note: report.ranking.explanation(),
        summary: JsonSummary {
            rows: report.rows.len(),
            unique_contacts: report.unique_contacts,
            exact_duplicate_rows: report.exact_duplicates,
            uncertain_match_rows: totals.uncertain_rows,
            eligible_contacts: report.eligible_contacts,
            eligible_rows: totals.eligible_rows,
            excluded_rows: totals
                .excluded
                .iter()
                .map(|(cause, rows)| JsonExcluded {
                    cause: cause_id(*cause),
                    rows: *rows,
                })
                .collect(),
        },
        missing_columns: &report.missing_columns,
        rows: report
            .rows
            .iter()
            .map(|row| JsonRow {
                row: row.source_row,
                class: class_names(row).0,
                eligible: row.eligible,
                exclusion_cause: row.exclusion_cause.map(cause_id),
                position: row.position,
            })
            .collect(),
        same_person_note: SAME_PERSON,
        possible_same_person: json_possible_matches(&report.possible_matches),
        possible_same_person_truncated: report.possible_matches_truncated,
    };
    let mut out = serde_json::to_string(&value).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

fn render_markdown(report: &ContactsReport) -> String {
    let totals = totals(report);
    let total = report.rows.len();
    let mut out = format!(
        "# Revisión de contactos\n\n{PRIVACY}\n{ELIGIBLE}\n\n\
         ## Resumen\n\n\
         - Filas con datos: {total}\n\
         - Contactos únicos (correos válidos distintos): {}\n\
         - Filas que son duplicado exacto: {}\n\
         - Filas con coincidencia dudosa: {}\n\
         - Parejas con posible misma persona: {} (aviso, no cambia los recuentos)\n\
         - Contactos aptos: {} (filas aptas, contando repetidas: {})\n\
         - Filas excluidas: {}\n",
        report.unique_contacts,
        report.exact_duplicates,
        totals.uncertain_rows,
        report.possible_matches.len(),
        report.eligible_contacts,
        totals.eligible_rows,
        total - totals.eligible_rows,
    );
    for (cause, rows) in totals.excluded {
        if rows > 0 {
            out.push_str(&format!("  - {}: {rows}\n", cause_label(cause)));
        }
    }
    if !report.missing_columns.is_empty() {
        out.push_str("\n## Columnas ausentes\n\n");
        for column in &report.missing_columns {
            out.push_str(&format!("- {column}: {}\n", missing_effect(column)));
        }
    }
    out.push_str(&render_ranking(
        report.ranking,
        "Fila",
        report
            .rows
            .iter()
            .filter_map(|row| Some((row.position?, row.source_row.to_string()))),
    ));

    out.push_str("\n## Filas\n\n");
    let full = total <= MAX_FULL_TABLE;
    let shown: Vec<_> = report
        .rows
        .iter()
        .filter(|r| full || !r.eligible || r.class == ContactClass::UncertainMatch)
        .collect();
    if !full {
        out.push_str(&format!(
            "Hay más de {MAX_FULL_TABLE} filas: solo se muestran las excluidas y las dudosas. Filas omitidas: {}. Con --json salen todas.\n\n",
            total - shown.len()
        ));
    }
    if shown.is_empty() {
        out.push_str("No hay filas excluidas ni dudosas.\n");
    } else {
        out.push_str("| Fila | Clase | Apto | Motivo |\n| ---: | --- | --- | --- |\n");
        for row in shown {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                row.source_row,
                class_names(row).1,
                if row.eligible { "sí" } else { "no" },
                reason(row),
            ));
        }
    }
    out.push_str(
        "\nLa clase compara solo filas con el mismo correo; las de correos distintos se avisan aparte, en «Posible misma persona».\n\
         Si una fila tiene varias causas de exclusión, se indica una.\n",
    );
    out.push_str(&render_possible_matches(
        &report.possible_matches,
        report.possible_matches_truncated,
    ));
    out
}

/// Identificador para JSON y nombre para la tabla.
fn class_names(row: &ContactRow) -> (&'static str, &'static str) {
    class_pair(row.class, row.exclusion_cause)
}

pub(super) fn class_pair(
    class: ContactClass,
    cause: Option<ExclusionCause>,
) -> (&'static str, &'static str) {
    // Sin un correo válido no hay con qué comparar: no cuenta entre los únicos.
    if cause == Some(ExclusionCause::InvalidEmail) {
        return ("not_compared", "Sin comparar");
    }
    match class {
        ContactClass::Unique => ("unique", "Única o primera aparición"),
        ContactClass::ExactDuplicate => ("exact_duplicate", "Duplicado exacto"),
        ContactClass::UncertainMatch => ("uncertain_match", "Coincidencia dudosa"),
    }
}

pub(super) fn cause_id(cause: ExclusionCause) -> &'static str {
    match cause {
        ExclusionCause::InvalidEmail => "invalid_email",
        ExclusionCause::UnsubscribeConflict => "unsubscribe_conflict",
        ExclusionCause::Unsubscribed => "unsubscribed",
        ExclusionCause::PermissionUnknown => "permission_unknown",
        ExclusionCause::PermissionDenied => "permission_denied",
        ExclusionCause::UnsubscribeUnknown => "unsubscribe_unknown",
    }
}

pub(super) fn cause_label(cause: ExclusionCause) -> &'static str {
    match cause {
        ExclusionCause::InvalidEmail => "Correo vacío o no válido",
        ExclusionCause::UnsubscribeConflict => "Bajas discrepantes: aclarar antes de contactar",
        ExclusionCause::Unsubscribed => "Consta una baja",
        ExclusionCause::PermissionUnknown => "Permiso desconocido",
        ExclusionCause::PermissionDenied => "Sin permiso",
        ExclusionCause::UnsubscribeUnknown => "Baja desconocida",
    }
}

fn reason(row: &ContactRow) -> String {
    let mut text = String::from(match row.exclusion_cause {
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
    match row.class {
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

/// Sección «Orden de los aptos»: la regla y, por puesto, la primera fila de cada contacto.
/// `columns` es la cabecera de la tabla sin la columna del puesto.
pub(super) fn render_ranking(
    rule: RankingRule,
    columns: &str,
    ranked: impl Iterator<Item = (usize, String)>,
) -> String {
    let mut first: Vec<(usize, String)> = Vec::new();
    for (position, origin) in ranked {
        if !first.iter().any(|(p, _)| *p == position) {
            first.push((position, origin));
        }
    }
    first.sort_by_key(|(position, _)| *position);
    let mut out = format!("\n## Orden de los aptos\n\n{}\n\n", rule.explanation());
    if first.is_empty() {
        out.push_str("No hay contactos aptos.\n");
        return out;
    }
    if first.len() > MAX_FULL_TABLE {
        out.push_str(&format!(
            "Solo se muestran los {MAX_FULL_TABLE} primeros puestos. Con --json salen todos.\n\n"
        ));
    }
    out.push_str(&format!(
        "| Puesto | {columns} |\n| ---: |{}\n",
        " --- |".repeat(columns.matches('|').count() + 1)
    ));
    for (position, origin) in first.into_iter().take(MAX_FULL_TABLE) {
        out.push_str(&format!("| {position} | {origin} |\n"));
    }
    out
}

/// Explicación de las posibles mismas personas, igual con una lista o con varias.
pub(super) const SAME_PERSON: &str = "Solo es un aviso: estas filas tienen correos distintos, el mismo nombre (sin mayúsculas, tildes ni espacios sobrantes) y la misma empresa o ninguna en alguna de ellas. No se fusionan ni cambian los recuentos ni los aptos.";

/// Pareja de filas que quizá son la misma persona, solo con listas y filas.
#[derive(Serialize)]
pub(super) struct JsonPossibleMatch {
    text: String,
    first: JsonListRow,
    second: JsonListRow,
}

#[derive(Serialize)]
struct JsonListRow {
    list: usize,
    row: usize,
}

pub(super) fn json_possible_matches(matches: &[PossibleMatch]) -> Vec<JsonPossibleMatch> {
    let origin = |o: ListOrigin| JsonListRow {
        list: o.list,
        row: o.row,
    };
    matches
        .iter()
        .map(|m| JsonPossibleMatch {
            text: m.to_string(),
            first: origin(m.first),
            second: origin(m.second),
        })
        .collect()
}

/// Aviso si el análisis dejó parejas fuera por el tope.
pub(super) fn truncated_note(truncated: bool) -> Option<String> {
    truncated.then(|| {
        format!("Hay más de {MAX_POSSIBLE_MATCHES} parejas: solo se han buscado las {MAX_POSSIBLE_MATCHES} primeras que se encuentran.")
    })
}

/// Sección «Posible misma persona»: una línea por pareja, sin datos del CSV.
pub(super) fn render_possible_matches(matches: &[PossibleMatch], truncated: bool) -> String {
    let mut out = format!("\n## Posible misma persona\n\n{SAME_PERSON}\n\n");
    if matches.is_empty() {
        out.push_str("No hay filas con correos distintos que parezcan la misma persona.\n");
        return out;
    }
    if let Some(note) = truncated_note(truncated) {
        out.push_str(&format!("{note}\n"));
    }
    if matches.len() > MAX_FULL_TABLE {
        out.push_str(&format!(
            "Se muestran {MAX_FULL_TABLE} de {} parejas. Con --json salen todas.\n",
            matches.len()
        ));
    }
    if truncated || matches.len() > MAX_FULL_TABLE {
        out.push('\n');
    }
    for m in matches.iter().take(MAX_FULL_TABLE) {
        out.push_str(&format!("- {m}\n"));
    }
    out
}

pub(super) fn missing_effect(column: &str) -> &'static str {
    match column {
        "baja" => "no se puede saber quién pidió la baja, así que ninguna fila es apta.",
        "permiso" => "no se puede saber quién dio permiso, así que ninguna fila es apta.",
        "nombre" | "empresa" => {
            "no se compara; filas que solo se distinguen en ese dato salen como duplicado exacto."
        }
        _ => "no se tiene en cuenta en la revisión.",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;

    use super::*;

    const HEADER: &str = "Correo,Nombre,Empresa,Baja,Permiso\n";
    const EIGHT: &str = "ana@example.com,Anabel,\"Árbol, Verde\",no,si\n\
        ana@example.com,Anabel,\"Árbol, Verde\",no,si\n\
        luis@example.com,Luisón,Surtidora,no,si\n\
        luis@example.com,Luisón,Surtidora,no,si\n\
        sol@example.com,Solana,Norteña,no,si\n\
        mar@example.com,Marcela,Esteña,si,si\n\
        leo@example.com,Leocadio,Oesteña,no,quizá\n\
        eva@example.com,Evarista,Céntrica,no,si\n";
    const PERSONAL: [&str; 14] = [
        "@",
        "example",
        "Anabel",
        "Luisón",
        "Solana",
        "Marcela",
        "Leocadio",
        "Evarista",
        "Árbol",
        "Surtidora",
        "Norteña",
        "Esteña",
        "Oesteña",
        "Céntrica",
    ];

    fn report(csv: &str, json: bool) -> Res<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lista.csv");
        fs::write(&path, csv).unwrap();
        build(&path, json)
    }

    fn assert_private(text: &str) {
        for value in PERSONAL {
            assert!(!text.contains(value), "{value}: {text}");
        }
    }

    fn has_line(out: &str, line: &str) {
        assert!(out.lines().any(|l| l == line), "{line}\n{out}");
    }

    /// Filas de la tabla de puestos, sin cabecera ni separador.
    pub(crate) fn ranking_rows(out: &str) -> usize {
        out.lines()
            .skip_while(|l| *l != "## Orden de los aptos")
            .take_while(|l| *l != "## Filas")
            .filter(|l| l.starts_with("| "))
            .count()
            .saturating_sub(2)
    }

    #[test]
    fn eight_rows_give_six_unique_and_four_eligible() {
        let out = report(&format!("{HEADER}{EIGHT}"), false).unwrap();
        for line in [
            PRIVACY,
            ELIGIBLE,
            "- Filas con datos: 8",
            "- Contactos únicos (correos válidos distintos): 6",
            "- Filas que son duplicado exacto: 2",
            "- Filas con coincidencia dudosa: 0",
            "- Contactos aptos: 4 (filas aptas, contando repetidas: 6)",
            "- Filas excluidas: 2",
            "  - Consta una baja: 1",
            "  - Permiso desconocido: 1",
            "| 2 | Única o primera aparición | sí | El archivo indica permiso y no consta baja. |",
            "| 3 | Duplicado exacto | sí | El archivo indica permiso y no consta baja. Repite una fila anterior: es el mismo contacto. |",
            "| 7 | Única o primera aparición | no | Consta una baja en esta fila o en otra con el mismo correo. |",
            "| 8 | Única o primera aparición | no | No se sabe si hay permiso, en esta fila o en otra con el mismo correo. |",
        ] {
            has_line(&out, line);
        }
        assert!(!out.contains("## Columnas ausentes"), "{out}");
        assert_private(&out);
    }

    #[test]
    fn json_has_every_row_and_no_personal_data() {
        let out = report(&format!("{HEADER}{EIGHT}"), true).unwrap();
        assert_eq!(out.lines().count(), 1);
        assert_private(&out);
        assert!(!out.contains("lista.csv"), "{out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["summary"]["unique_contacts"], 6);
        assert_eq!(json["summary"]["eligible_contacts"], 4);
        assert_eq!(json["summary"]["eligible_rows"], 6);
        assert_eq!(json["summary"]["excluded_rows"][1]["cause"], "unsubscribed");
        assert_eq!(json["summary"]["excluded_rows"][1]["rows"], 1);
        assert_eq!(json["rows"].as_array().unwrap().len(), 8);
        assert_eq!(
            json["rows"][6],
            serde_json::json!({
                "row": 8,
                "class": "unique",
                "eligible": false,
                "exclusion_cause": "permission_unknown",
                "position": null,
            })
        );
        assert_eq!(json["rows"][1]["position"], 1);
        assert_eq!(json["rows"][7]["position"], 4);
        assert_eq!(json["privacy_note"], PRIVACY);
        assert_eq!(json["eligible_note"], ELIGIBLE);
        assert_eq!(
            json["ranking_note"],
            "Orden de los aptos: orden de fila, porque no hay columnas de interés ni de fecha."
        );
    }

    #[test]
    fn ranks_eligible_contacts_by_interest_and_date() {
        let csv = "Correo,Nombre,Baja,Permiso,Interés,Fecha,Estado\n\
            ana@example.com,Anabel,no,si,bajo,2026-11-30,abierto\n\
            luis@example.com,Luisón,no,si,alto,2026-01-15,perdido\n\
            mar@example.com,Marcela,si,si,alto,2026-12-01,ganado\n\
            sol@example.com,Solana,no,si,medio,2026-12-01,abierto\n\
            ana@example.com,Anabel,no,si,bajo,2026-11-30,abierto\n";
        let out = report(csv, false).unwrap();
        for line in [
            "## Orden de los aptos",
            "Orden de los aptos: interés (alto, medio, bajo), después fecha AAAA-MM-DD más reciente y, en empate, orden de fila; sin valor reconocido va al final. Si un contacto tiene varias filas, cuentan su interés más alto y su fecha más reciente.",
            "| Puesto | Fila |",
            "| ---: | --- |",
            "| 1 | 3 |",
            "| 2 | 5 |",
            "| 3 | 2 |",
        ] {
            has_line(&out, line);
        }
        // La baja no tiene puesto, y la repetición de Ana no ocupa otro.
        assert_eq!(ranking_rows(&out), 3, "{out}");
        for value in ["2026", "abierto", "perdido", "ganado"] {
            assert!(!out.contains(value), "{value}: {out}");
        }
        assert_private(&out);

        let out = report(csv, true).unwrap();
        assert!(!out.contains("2026") && !out.contains("perdido"), "{out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        let positions: Vec<_> = json["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["position"].clone())
            .collect();
        assert_eq!(
            positions,
            serde_json::json!([3, 1, null, 2, 3])
                .as_array()
                .unwrap()
                .clone()
        );
        assert!(
            json["ranking_note"]
                .as_str()
                .unwrap()
                .starts_with("Orden de los aptos: interés")
        );

        let none = report("correo,baja,permiso\nana@example.com,si,si\n", false).unwrap();
        assert!(none.contains("\nNo hay contactos aptos.\n"), "{none}");
    }

    #[test]
    fn explains_uncertain_matches_and_every_exclusion() {
        let out = report(
            &format!(
                "{HEADER}ana@example.com,Anabel,Árbol,no,si\nana@example.com,Solana,Árbol,no,si\n\
                 Marcela,Marcela,Esteña,no,si\nluis@example.com,Luisón,Norteña,no,no\n\
                 eva@example.com,Evarista,Céntrica,,si\n"
            ),
            false,
        )
        .unwrap();
        for line in [
            "- Filas con coincidencia dudosa: 2",
            "| 2 | Coincidencia dudosa | sí | El archivo indica permiso y no consta baja. Otra fila tiene el mismo correo y datos distintos: revísalas. |",
            "| 4 | Sin comparar | no | El correo está vacío o no es válido. |",
            "| 5 | Única o primera aparición | no | El archivo indica que no hay permiso, en esta fila o en otra con el mismo correo. |",
            "| 6 | Única o primera aparición | no | No se sabe si hay una baja, en esta fila o en otra con el mismo correo. |",
            "  - Correo vacío o no válido: 1",
            "  - Sin permiso: 1",
            "  - Baja desconocida: 1",
        ] {
            has_line(&out, line);
        }
        assert_private(&out);
    }

    #[test]
    fn flags_possible_same_person_without_personal_data() {
        let csv = format!(
            "{HEADER}ana@example.com,Anabel Solana,Árbol,no,si\n\
             anabel@example.com,  anabel   SOLANA ,arbol,no,si\n\
             otra@example.com,Anabel Solana,Norteña,no,si\n"
        );
        let out = report(&csv, false).unwrap();
        for line in [
            "## Posible misma persona",
            SAME_PERSON,
            "- posible misma persona: lista 1 fila 2 y lista 1 fila 3",
            // No se fusionan: los recuentos son los de siempre.
            "- Contactos únicos (correos válidos distintos): 3",
            "- Filas con coincidencia dudosa: 0",
            "- Contactos aptos: 3 (filas aptas, contando repetidas: 3)",
        ] {
            has_line(&out, line);
        }
        // Homónimo de otra empresa: no se marca.
        assert!(!out.contains("fila 4"), "{out}");
        assert_private(&out);

        let out = report(&csv, true).unwrap();
        assert_private(&out);
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            json["possible_same_person"],
            serde_json::json!([{
                "text": "posible misma persona: lista 1 fila 2 y lista 1 fila 3",
                "first": {"list": 1, "row": 2},
                "second": {"list": 1, "row": 3},
            }])
        );
        assert_eq!(json["possible_same_person_truncated"], false);
        assert_eq!(json["same_person_note"], SAME_PERSON);
        assert_eq!(json["summary"]["unique_contacts"], 3);
        assert_eq!(json["summary"]["eligible_contacts"], 3);

        let none = report(&format!("{HEADER}{EIGHT}"), false).unwrap();
        has_line(
            &none,
            "No hay filas con correos distintos que parezcan la misma persona.",
        );
    }

    #[test]
    fn summary_counts_possible_same_person_pairs() {
        let summary = |out: &str| -> Vec<String> {
            out.lines()
                .skip_while(|l| *l != "- Filas con coincidencia dudosa: 0")
                .take(2)
                .map(String::from)
                .collect()
        };
        // Parejas 2-3, 2-4, 3-4 y 3-5 (la 3 no tiene empresa); la 5, de otra empresa, no se
        // empareja con la 2 ni con la 4.
        let csv = format!(
            "{HEADER}ana@example.com,Anabel,Árbol,no,si\nana2@example.com,anabel,,no,si\n\
             ana3@example.com,Anabel,árbol,no,si\nana4@example.com,Anabel,Norteña,no,si\n"
        );
        let out = report(&csv, false).unwrap();
        assert_eq!(
            summary(&out),
            [
                "- Filas con coincidencia dudosa: 0",
                "- Parejas con posible misma persona: 4 (aviso, no cambia los recuentos)",
            ]
        );
        let pairs: Vec<_> = out
            .lines()
            .filter_map(|l| l.strip_prefix("- posible misma persona: "))
            .collect();
        assert_eq!(
            pairs,
            [
                "lista 1 fila 2 y lista 1 fila 3",
                "lista 1 fila 2 y lista 1 fila 4",
                "lista 1 fila 3 y lista 1 fila 4",
                "lista 1 fila 3 y lista 1 fila 5",
            ],
            "{out}"
        );
        has_line(&out, "- Contactos únicos (correos válidos distintos): 4");
        assert_private(&out);

        let none = report(&format!("{HEADER}{EIGHT}"), false).unwrap();
        has_line(
            &none,
            "- Parejas con posible misma persona: 0 (aviso, no cambia los recuentos)",
        );
    }

    #[test]
    fn missing_columns_say_what_they_imply() {
        let csv = "correo\nana@example.com\n";
        let out = report(csv, false).unwrap();
        for line in [
            "- nombre: no se compara; filas que solo se distinguen en ese dato salen como duplicado exacto.",
            "- empresa: no se compara; filas que solo se distinguen en ese dato salen como duplicado exacto.",
            "- baja: no se puede saber quién pidió la baja, así que ninguna fila es apta.",
            "- permiso: no se puede saber quién dio permiso, así que ninguna fila es apta.",
            "- Contactos aptos: 0 (filas aptas, contando repetidas: 0)",
        ] {
            has_line(&out, line);
        }
        let json: serde_json::Value = serde_json::from_str(&report(csv, true).unwrap()).unwrap();
        assert_eq!(
            json["missing_columns"],
            serde_json::json!(["nombre", "empresa", "baja", "permiso"])
        );
    }

    #[test]
    fn long_lists_show_only_rows_to_check() {
        let rows = |count: usize| -> String {
            (0..count)
                .map(|i| format!("contacto{i}@example.com,Anabel,Árbol,no,si\n"))
                .collect()
        };
        let table = |out: &str| {
            out.lines()
                .skip_while(|l| *l != "## Filas")
                .filter(|l| l.starts_with("| "))
                .count()
                - 2
        };

        let out = report(&format!("{HEADER}{}", rows(200)), false).unwrap();
        assert_eq!(table(&out), 200);
        assert!(!out.contains("omitidas"), "{out}");

        let csv = format!(
            "{HEADER}{}mar@example.com,Marcela,Esteña,si,si\n\
             contacto0@example.com,Solana,Árbol,no,si\n",
            rows(200)
        );
        let out = report(&csv, false).unwrap();
        // La baja y las dos filas que discrepan.
        assert_eq!(table(&out), 3);
        assert!(out.contains("Filas omitidas: 199."), "{out}");
        for row in ["| 2 | Coin", "| 202 | Única", "| 203 | Coin"] {
            assert!(out.contains(row), "{row}\n{out}");
        }
        assert_private(&out);
        let json: serde_json::Value = serde_json::from_str(&report(&csv, true).unwrap()).unwrap();
        assert_eq!(json["rows"].as_array().unwrap().len(), 202);

        let out = report(&format!("{HEADER}{}", rows(201)), false).unwrap();
        assert!(out.contains("Filas omitidas: 201."), "{out}");
        assert!(out.contains("No hay filas excluidas ni dudosas."), "{out}");
        assert!(
            out.contains("Solo se muestran los 200 primeros puestos. Con --json salen todos."),
            "{out}"
        );
        assert_eq!(ranking_rows(&out), 200);
        has_line(&out, "| 200 | 201 |");
    }

    #[test]
    fn errors_never_quote_the_csv() {
        for (csv, expected) in [
            (String::new(), "CSV vacío"),
            (HEADER.into(), "no tiene filas de datos"),
            // Sin cabecera, la primera fila ya son datos personales.
            (EIGHT.into(), "Falta la columna correo"),
            (
                format!("{HEADER}ana@example.com,Anabel\n"),
                "Fila 2: número de columnas incorrecto",
            ),
            (
                format!("{HEADER}ana@example.com,\"Anabel,Árbol,no,si\n"),
                "comillas sin cerrar",
            ),
            (
                "correo,email\nana@example.com,Anabel\n".into(),
                "Cabecera duplicada",
            ),
        ] {
            for json in [false, true] {
                let error = report(&csv, json).unwrap_err();
                assert!(error.contains(expected), "{error}");
                assert_private(&error);
            }
        }
    }

    #[test]
    fn file_errors_do_not_name_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let error = |path: &Path| build(path, false).unwrap_err();
        let missing = dir.path().join("clientes-Anabel.csv");
        assert_eq!(error(&missing), "no existe el archivo indicado");
        assert_eq!(error(dir.path()), "el archivo no es un archivo normal");

        let path = dir.path().join("clientes-Anabel.csv");
        fs::write(&path, b"correo\n\xff").unwrap();
        assert!(error(&path).starts_with("el archivo no está en UTF-8"));
        let file = fs::File::create(&path).unwrap();
        file.set_len(crate::local_csv::MAX_BYTES + 1).unwrap();
        assert_eq!(error(&path), "el archivo supera el límite de 5 MiB");
        fs::write(&path, "").unwrap();
        assert_eq!(error(&path), "no se pudo interpretar el archivo: CSV vacío");
        fs::write(&path, HEADER).unwrap();
        assert_eq!(error(&path), "el archivo no tiene filas de datos");

        let directory = dir.path().to_string_lossy();
        for path in [&missing, &path] {
            let message = error(path);
            assert!(!message.contains("Anabel") && !message.contains(&*directory));
        }
    }

    #[test]
    fn exports_eligible_contacts_once_in_ranking_order() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("lista.csv");
        let csv = "Correo,Nombre,Baja,Permiso,Interés\n\
            ana@example.com,Anabel,no,si,bajo\n\
            luis@example.com,=Luisón,no,si,alto\n\
            mar@example.com,Marcela,si,si,alto\n\
            ana@example.com,Anabel,no,si,bajo\n";
        fs::write(&input, csv).unwrap();
        let output = dir.path().join("aptos.csv");
        let out = export_eligible(&input, &output).unwrap();
        assert_eq!(
            out,
            format!(
                "Contactos aptos exportados: 2 (una fila por contacto, en el orden de los aptos).\n{ELIGIBLE}\n"
            )
        );
        assert_private(&out);
        assert!(!out.contains("aptos.csv") && !out.contains("lista.csv"));
        let written = fs::read_to_string(&output).unwrap();
        assert_eq!(
            written,
            "Correo,Nombre,Baja,Permiso,Interés\r\n\
             luis@example.com,'=Luisón,no,si,alto\r\n\
             ana@example.com,Anabel,no,si,bajo\r\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&output).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }

        // Repetir con otra salida da los mismos bytes.
        let again = dir.path().join("otra.csv");
        assert_eq!(export_eligible(&input, &again).unwrap(), out);
        assert_eq!(fs::read(&again).unwrap(), written.as_bytes());
    }

    #[test]
    fn export_never_overwrites_and_errors_do_not_leave_files() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clientes-Anabel.csv");
        fs::write(&input, format!("{HEADER}{EIGHT}")).unwrap();
        let output = dir.path().join("aptos-Anabel.csv");
        fs::write(&output, "previo").unwrap();
        let error = export_eligible(&input, &output).unwrap_err();
        assert_eq!(
            error,
            "el archivo de salida ya existe y no se sobrescribe: indica otro nombre"
        );
        assert_eq!(fs::read_to_string(&output).unwrap(), "previo");
        // Tampoco sobre el propio original.
        assert_eq!(export_eligible(&input, &input).unwrap_err(), error);
        assert_eq!(
            fs::read_to_string(&input).unwrap(),
            format!("{HEADER}{EIGHT}")
        );

        let missing_dir = dir.path().join("no-hay").join("aptos.csv");
        assert_eq!(
            export_eligible(&input, &missing_dir).unwrap_err(),
            "no existe la carpeta del archivo de salida"
        );

        // Con una entrada errónea no se crea la salida.
        let fresh = dir.path().join("nueva.csv");
        for (csv, expected) in [
            (HEADER.to_string(), "el archivo no tiene filas de datos"),
            (
                format!("{HEADER}ana@example.com,Anabel\n"),
                "Fila 2: número de columnas incorrecto",
            ),
        ] {
            fs::write(&input, csv).unwrap();
            let error = export_eligible(&input, &fresh).unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(!fresh.exists());
        }
        let directory = dir.path().to_string_lossy();
        for message in [
            error,
            export_eligible(&dir.path().join("falta.csv"), &fresh).unwrap_err(),
        ] {
            assert!(!message.contains("Anabel") && !message.contains(&*directory));
        }
    }

    #[test]
    fn exports_review_rows_with_stable_ids_and_no_personal_data() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("evento-Anabel.csv");
        let second = dir.path().join("boletin.csv");
        fs::write(
            &first,
            format!(
                "{HEADER}ana@example.com,Anabel,Árbol,no,si\nana@example.com,Solana,Árbol,no,si\n\
                 Marcela,Marcela,Esteña,no,si\nluis@example.com,=Luisón,Norteña,no,no\n"
            ),
        )
        .unwrap();
        fs::write(
            &second,
            "correo;nombre;baja;permiso\n\" ANA@Example.com \";Anabel;si;si\nleo@example.com;Leocadio;no;si\n",
        )
        .unwrap();
        let output = dir.path().join("revision-Anabel.csv");
        let data = dir.path().join("datos");
        let out = export_review(&[&first, &second], &output, &data).unwrap();
        assert_eq!(
            out,
            format!(
                "Filas exportadas para revisión: 6 (una por fila de entrada, sin correos, nombres ni empresas).\n{REVIEW_ID_NOTE}\n{ELIGIBLE}\n"
            )
        );
        assert_private(&out);
        assert!(
            !out.contains("revision") && !out.contains("evento"),
            "{out}"
        );

        let written = fs::read_to_string(&output).unwrap();
        assert_private(&written);
        for value in ["Luis", "Leo", "Marcela", "ana", "luis", "leo"] {
            assert!(!written.contains(value), "{value}: {written}");
        }
        let key: [u8; CONTACT_ID_KEY_LEN] = fs::read(data.join(CONTACT_ID_KEY_FILE))
            .unwrap()
            .try_into()
            .unwrap();
        let id = |email: &str| omabot_proto::contacts_report::stable_contact_id(&key, email);
        let (ana, luis, leo) = (
            id("ana@example.com"),
            id("luis@example.com"),
            id("leo@example.com"),
        );
        assert_eq!(
            written,
            format!(
                "\u{feff}lista,fila,id_contacto,clase,apto,causa_exclusion\r\n\
                 1,2,{ana},Coincidencia dudosa,no,Bajas discrepantes: aclarar antes de contactar\r\n\
                 1,3,{ana},Coincidencia dudosa,no,Bajas discrepantes: aclarar antes de contactar\r\n\
                 1,4,,Sin comparar,no,Correo vacío o no válido\r\n\
                 1,5,{luis},Única o primera aparición,no,Sin permiso\r\n\
                 2,2,{ana},Coincidencia dudosa,no,Bajas discrepantes: aclarar antes de contactar\r\n\
                 2,3,{leo},Única o primera aparición,sí,\r\n"
            )
        );
        assert!(
            [&ana, &luis, &leo]
                .iter()
                .all(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&output).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }

        // Otra ejecución, con la misma clave, da los mismos bytes.
        let again = dir.path().join("otra.csv");
        assert_eq!(
            export_review(&[&first, &second], &again, &data).unwrap(),
            out
        );
        assert_eq!(fs::read_to_string(&again).unwrap(), written);

        // La segunda lista sola: el mismo id para el mismo correo.
        let alone = dir.path().join("sola.csv");
        export_review(&[&second], &alone, &data).unwrap();
        assert_eq!(
            fs::read_to_string(&alone).unwrap(),
            format!(
                "\u{feff}lista,fila,id_contacto,clase,apto,causa_exclusion\r\n\
                 1,2,{ana},Única o primera aparición,no,Consta una baja\r\n\
                 1,3,{leo},Única o primera aparición,sí,\r\n"
            )
        );
    }

    #[test]
    fn review_export_never_overwrites_and_errors_do_not_name_files() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clientes-Anabel.csv");
        fs::write(&input, format!("{HEADER}{EIGHT}")).unwrap();
        let output = dir.path().join("revision-Anabel.csv");
        fs::write(&output, "previo").unwrap();
        let data = dir.path().join("datos");
        let error = export_review(&[&input], &output, &data).unwrap_err();
        assert_eq!(
            error,
            "el archivo de salida ya existe y no se sobrescribe: indica otro nombre"
        );
        assert_eq!(fs::read_to_string(&output).unwrap(), "previo");
        assert_eq!(export_review(&[&input], &input, &data).unwrap_err(), error);
        assert_eq!(
            fs::read_to_string(&input).unwrap(),
            format!("{HEADER}{EIGHT}")
        );

        let fresh = dir.path().join("nueva.csv");
        let empty = dir.path().join("vacia-Anabel.csv");
        fs::write(&empty, HEADER).unwrap();
        let bad = dir.path().join("rota-Anabel.csv");
        fs::write(&bad, format!("{HEADER}ana@example.com,Anabel\n")).unwrap();
        let missing = dir.path().join("falta-Anabel.csv");
        let directory = dir.path().to_string_lossy();
        for (inputs, expected) in [
            (vec![&empty], "el archivo no tiene filas de datos"),
            (
                vec![&input, &empty],
                "lista 2: el archivo no tiene filas de datos",
            ),
            (
                vec![&bad],
                "no se pudo interpretar el archivo: Fila 2: número de columnas incorrecto",
            ),
            (
                vec![&input, &missing],
                "lista 2: no existe el archivo indicado",
            ),
        ] {
            let paths: Vec<&Path> = inputs.iter().map(|p| p.as_path()).collect();
            let message = export_review(&paths, &fresh, &data).unwrap_err();
            assert_eq!(message, expected);
            assert!(!message.contains("Anabel") && !message.contains(&*directory));
            assert!(!fresh.exists());
        }
        assert_eq!(
            export_review(&[&input], &dir.path().join("no-hay").join("r.csv"), &data).unwrap_err(),
            "no existe la carpeta del archivo de salida"
        );
    }

    #[test]
    fn contact_id_key_is_created_once_private_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("datos-Anabel");
        let key = contact_id_key(&data).unwrap();
        let file = data.join(CONTACT_ID_KEY_FILE);
        assert_eq!(fs::read(&file).unwrap(), key);
        assert_ne!(key, [0u8; CONTACT_ID_KEY_LEN]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        }
        // Después solo se lee, y no quedan temporales.
        assert_eq!(contact_id_key(&data).unwrap(), key);
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1);

        // Otra instalación tiene otra clave y otro id para el mismo correo.
        let other = contact_id_key(&dir.path().join("otros")).unwrap();
        assert_ne!(other, key);
        let id = omabot_proto::contacts_report::stable_contact_id;
        assert_eq!(id(&key, "ana@example.com"), id(&key, "ana@example.com"));
        assert_ne!(id(&key, "ana@example.com"), id(&other, "ana@example.com"));
    }

    #[test]
    fn concurrent_runs_share_one_contact_id_key() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("datos");
        let keys: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| contact_id_key(&data).unwrap()))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(keys.iter().all(|key| *key == keys[0]));
        assert_eq!(fs::read(data.join(CONTACT_ID_KEY_FILE)).unwrap(), keys[0]);
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
    }

    #[test]
    fn damaged_contact_id_key_fails_clearly_without_paths() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("datos-Anabel");
        fs::create_dir(&data).unwrap();
        let file = data.join(CONTACT_ID_KEY_FILE);
        let directory = dir.path().to_string_lossy();
        for bytes in [&b""[..], &[1u8; 31], &[1u8; 33]] {
            fs::write(&file, bytes).unwrap();
            make_private(&file);
            let error = contact_id_key(&data).unwrap_err();
            assert!(error.contains("está dañada"), "{error}");
            assert!(!error.contains("Anabel") && !error.contains(&*directory));
            // No se sustituye: la persona decide.
            assert_eq!(fs::read(&file).unwrap(), bytes);
        }
        // Ilegible (una carpeta en su lugar).
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        let error = contact_id_key(&data).unwrap_err();
        assert!(
            error.starts_with("no se pudo leer la clave del id de contacto"),
            "{error}"
        );
        assert!(!error.contains("Anabel") && !error.contains(&*directory));

        // La exportación tampoco sigue ni crea la salida.
        let input = dir.path().join("lista.csv");
        fs::write(&input, format!("{HEADER}{EIGHT}")).unwrap();
        let output = dir.path().join("salida.csv");
        assert_eq!(export_review(&[&input], &output, &data).unwrap_err(), error);
        assert!(!output.exists());
    }

    fn make_private(file: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = file;
    }

    #[cfg(unix)]
    #[test]
    fn contact_id_key_readable_by_others_is_rejected_without_paths() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("datos-Anabel");
        let key = contact_id_key(&data).unwrap();
        let file = data.join(CONTACT_ID_KEY_FILE);
        let directory = dir.path().to_string_lossy();
        for mode in [0o644, 0o640, 0o604, 0o660] {
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            let error = contact_id_key(&data).unwrap_err();
            assert!(
                error.contains("otros usuarios del equipo"),
                "{mode:o}: {error}"
            );
            assert!(!error.contains("Anabel") && !error.contains(&*directory));
            // No se sustituye ni se cambian sus permisos: la persona decide.
            assert_eq!(fs::read(&file).unwrap(), key);
            let now = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(now & 0o777, mode);
        }
        // La exportación tampoco sigue ni crea la salida.
        let input = dir.path().join("lista.csv");
        fs::write(&input, format!("{HEADER}{EIGHT}")).unwrap();
        let output = dir.path().join("salida.csv");
        assert!(export_review(&[&input], &output, &data).is_err());
        assert!(!output.exists());
        // Con permisos privados, vuelve a valer la misma clave.
        make_private(&file);
        assert_eq!(contact_id_key(&data).unwrap(), key);
    }

    #[cfg(unix)]
    #[test]
    fn contact_id_key_symlink_is_rejected_without_paths() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("datos-Anabel");
        fs::create_dir(&data).unwrap();
        // Un destino privado y válido: aun así, el enlace no se sigue.
        let target = dir.path().join("clave-ajena");
        fs::write(&target, [7u8; CONTACT_ID_KEY_LEN]).unwrap();
        make_private(&target);
        let file = data.join(CONTACT_ID_KEY_FILE);
        std::os::unix::fs::symlink(&target, &file).unwrap();
        let directory = dir.path().to_string_lossy();
        let error = contact_id_key(&data).unwrap_err();
        assert!(error.contains("no es un archivo normal"), "{error}");
        assert!(!error.contains("Anabel") && !error.contains(&*directory));
        assert!(!error.contains("clave-ajena"));
        // No se sustituye el enlace ni se toca el destino.
        assert!(
            fs::symlink_metadata(&file)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&target).unwrap(), [7u8; CONTACT_ID_KEY_LEN]);
        // Un enlace roto tampoco se toma por «no existe».
        fs::remove_file(&target).unwrap();
        let error = contact_id_key(&data).unwrap_err();
        assert!(error.contains("no es un archivo normal"), "{error}");
        assert!(fs::symlink_metadata(&file).is_ok());
    }

    #[test]
    fn parses_arguments() {
        let v = |args: &[&str]| args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse(&v(&["a.csv", "--json"])),
            Ok((vec!["a.csv"], true, None))
        );
        assert_eq!(
            parse(&v(&["--", "--json"])),
            Ok((vec!["--json"], false, None))
        );
        assert_eq!(
            parse(&v(&["--exportar-aptos", "-salida.csv", "a.csv"])),
            Ok((vec!["a.csv"], false, Some(Export::Eligible("-salida.csv"))))
        );
        assert_eq!(
            parse(&v(&["a.csv", "b.csv", "--exportar-revision", "-r.csv"])),
            Ok((
                vec!["a.csv", "b.csv"],
                false,
                Some(Export::Review("-r.csv"))
            ))
        );
        for (args, expected) in [
            (
                &["a.csv", "--exportar-aptos"][..],
                "falta el archivo de salida de --exportar-aptos",
            ),
            (
                &["a.csv", "--exportar-revision"],
                "falta el archivo de salida de --exportar-revision",
            ),
            (
                &[
                    "--exportar-aptos",
                    "s.csv",
                    "--exportar-aptos",
                    "t.csv",
                    "a.csv",
                ],
                "solo se indica una exportación",
            ),
            (
                &[
                    "--exportar-revision",
                    "s.csv",
                    "--exportar-aptos",
                    "t.csv",
                    "a.csv",
                ],
                "solo se indica una exportación",
            ),
            (
                &["--json", "--exportar-aptos", "s.csv", "a.csv"],
                "--exportar-aptos no se combina con --json",
            ),
            (
                &["--exportar-revision", "s.csv", "--json", "a.csv"],
                "--exportar-revision no se combina con --json",
            ),
        ] {
            assert!(parse(&v(args)).unwrap_err().contains(expected), "{args:?}");
        }
        let error =
            cmd_contacts_report(&v(&["--exportar-aptos", "s.csv", "a.csv", "b.csv"])).unwrap_err();
        assert!(error.contains("un solo archivo de entrada"), "{error}");
        let five = ["a.csv", "b.csv", "a.csv", "c.csv", "d.csv"];
        assert_eq!(parse(&v(&five)), Ok((five.to_vec(), false, None)));
        let six = ["a.csv", "b.csv", "c.csv", "d.csv", "e.csv", "f.csv"];
        assert!(parse(&v(&six)).unwrap_err().contains("como mucho 5"));
        let error = parse(&v(&["a.csv", "-clientes-Anabel.csv"])).unwrap_err();
        assert!(error.starts_with("opción desconocida; "), "{error}");
        assert!(
            !error.contains("Anabel") && !error.contains("clientes"),
            "{error}"
        );
        assert_eq!(
            parse(&v(&["--", "-clientes-Anabel.csv"])),
            Ok((vec!["-clientes-Anabel.csv"], false, None))
        );
        for bad in [&[][..], &["--otro", "a.csv"]] {
            assert!(parse(&v(bad)).is_err(), "{bad:?}");
        }
    }
}
