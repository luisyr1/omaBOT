//! `omabot bugreport [-o FICHERO] [-n LÍNEAS]`: informe de fallo local, sin telemetría (#27).
//!
//! Junta en un único fichero Markdown, que la persona revisa antes de compartir:
//!
//! - versiones (CLI, daemon, protocolo, esquema, sistema);
//! - el diagnóstico de `omabot doctor` (texto y JSON);
//! - los errores recientes de los bots y las últimas líneas del log de omabotd, que el daemon
//!   pasa por su redacción de secretos (`crates/omabotd/src/redact.rs`) antes de enviarlas;
//! - los últimos informes de pánico de `$XDG_STATE_HOME/omabot/crashes/` (ya redactados).
//!
//! Si el daemon no responde, el log sale de los archivos (que el daemon ya escribió
//! redactados). En todo el informe el directorio personal se sustituye por `~`. Se guarda en
//! `$XDG_STATE_HOME/omabot/bugreports/` (directorio `0700`, fichero `0600`) o donde diga `-o`
//! (`-o -`: por la salida estándar). **Nada se envía a ningún sitio.**

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use omabot_proto::{
    BugReportData, DEFAULT_BUGREPORT_LOG_LINES, DoctorReport, MAX_BUGREPORT_LOG_LINES, Reply,
    Request,
};

use crate::{Res, doctor, logs, program};

/// Informes de pánico que entran (los más recientes).
const CRASHES: usize = 3;
/// Bytes que entran de cada informe de pánico.
const CRASH_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
struct Opts {
    out: Option<String>,
    lines: u32,
    help: bool,
}

const USAGE: &str = "Uso: omabot bugreport [-h|--help] [-o FICHERO|-] [-n LÍNEAS]\n\n\
  -o FICHERO  Guarda el informe en esa ruta (no sobrescribe archivos).\n\
  -o -        Imprime el informe por stdout.\n\
  -n LÍNEAS   Número de líneas de log (máximo permitido según la configuración).\n\n\
El informe se prepara localmente; no se envía a ningún sitio. Revísalo antes de compartirlo.";

fn parse(args: &[String]) -> Res<Opts> {
    let mut opts = Opts {
        out: None,
        lines: DEFAULT_BUGREPORT_LOG_LINES,
        help: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => opts.help = true,
            "-o" | "--output" => {
                opts.out = Some(
                    it.next()
                        .ok_or("-o necesita una ruta o «-»; prueba -o /otra/ruta o -o -")?
                        .clone(),
                );
            }
            "-n" | "--lines" => {
                let v = it
                    .next()
                    .ok_or("-n necesita un número de líneas, por ejemplo -n 50")?;
                let n: u32 = v
                    .parse()
                    .map_err(|_| "-n necesita un número de líneas, por ejemplo -n 50".to_owned())?;
                opts.lines = n.min(MAX_BUGREPORT_LOG_LINES);
            }
            _ => {
                return Err(
                    "opción desconocida para bugreport; consulta `omabot bugreport --help`".into(),
                );
            }
        }
    }
    Ok(opts)
}

pub fn cmd_bugreport(args: &[String]) -> Res<()> {
    let opts = parse(args)?;
    if opts.help {
        println!("{USAGE}");
        return Ok(());
    }
    eprintln!("Preparando el informe (incluye `omabot doctor`; puede tardar unos segundos)…");
    let collected = doctor::collect(doctor::connect(), &doctor::Session::from_env(), false);
    let data = collected.conn.and_then(|mut c| {
        match c.request(Request::BugReport {
            log_lines: Some(opts.lines),
        }) {
            Ok(Reply::BugReport { data }) => Some(data),
            _ => None,
        }
    });
    let local_log = if data.is_none() {
        local_log(opts.lines as usize)
    } else {
        Vec::new()
    };
    let crashes = omabot_proto::paths::crashes_dir()
        .map(|d| read_crashes(&d))
        .unwrap_or_default();
    let text = render(&Inputs {
        now_ms: now_ms(),
        report: &collected.report,
        daemon_version: collected.daemon_version.as_deref(),
        data: data.as_ref(),
        local_log: &local_log,
        crashes: &crashes,
        kernel: fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default(),
        omabot: &program::shareable_name(),
    });
    let text = redact(&text);
    match opts.out.as_deref() {
        Some("-") => {
            std::io::stdout()
                .write_all(text.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        out => {
            let path = match out {
                Some(p) => PathBuf::from(p),
                None => default_path()?,
            };
            write_private(&path, &text)?;
            println!("Informe guardado en {}", tilde(&path.display().to_string()));
            println!(
                "Revísalo antes de compartirlo. omaBOT no lo envía a ningún sitio: si quieres, \
                 adjúntalo tú a una issue."
            );
        }
    }
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

fn tilde(text: &str) -> String {
    match omabot_proto::paths::home_dir() {
        Some(home) => omabot_proto::paths::tilde_home(text, &home.to_string_lossy()),
        None => text.to_owned(),
    }
}

fn default_path() -> Res<PathBuf> {
    let dir = omabot_proto::paths::state_dir()
        .ok_or("no se conoce el directorio de estado (falta HOME); indica -o /otra/ruta o -o -")?
        .join("bugreports");
    Ok(dir.join(format!("omabot-bugreport-{}.md", utc_compact(now_ms()))))
}

/// Crea el fichero (sin pisar uno existente) con permisos `0600`; su directorio, `0700` si
/// hay que crearlo.
fn write_private(path: &Path, text: &str) -> Res<()> {
    if path.is_dir() {
        return Err(write_error(
            &std::io::Error::other("el destino es un directorio"),
            path,
            false,
        ));
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| write_error(&e, dir, true))?;
        ensure_private_parent(dir)?;
    } else {
        ensure_private_parent(Path::new("."))?;
    }
    let parent = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // Trabaja sobre la ruta canónica: la limpieza de parciales solo se permite cuando
    // ningún otro usuario puede cambiar entradas del directorio o de sus ancestros.
    let parent = fs::canonicalize(parent).map_err(|e| write_error(&e, parent, true))?;
    ensure_trusted_path(&parent)?;
    let path = parent.join(path.file_name().ok_or("el destino debe ser un fichero")?);
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| write_error(&e, &path, false))?;
    write_open_file(&path, f, |mut f| f.write_all(text.as_bytes()))
}

fn write_open_file<F>(path: &Path, f: fs::File, write: F) -> Res<()>
where
    F: FnOnce(fs::File) -> std::io::Result<()>,
{
    use std::os::unix::fs::MetadataExt;
    let created = f
        .metadata()
        .map_err(|e| format!("no se pudo consultar el informe: {}", io_error_kind(&e)))?;
    if let Err(e) = write(f) {
        let current = fs::symlink_metadata(path);
        let same_file = current.is_ok_and(|m| m.dev() == created.dev() && m.ino() == created.ino());
        let cleanup = if same_file {
            fs::remove_file(path)
        } else {
            Err(std::io::Error::other(
                "la ruta ya no apunta al archivo creado",
            ))
        };
        let cleanup = match cleanup {
            Ok(()) => "El archivo parcial se eliminó.".to_owned(),
            Err(cleanup_error) => format!(
                "No se pudo eliminar el archivo parcial ({}); comprueba y elimínalo manualmente.",
                io_error_kind(&cleanup_error)
            ),
        };
        return Err(format!(
            "falló la escritura del informe ({}). {} Prueba -o /otra/ruta o -o -",
            io_error_kind(&e),
            cleanup
        ));
    }
    Ok(())
}

/// La limpieza de un parcial solo es segura si terceros no pueden sustituir entradas del padre.
fn ensure_private_parent(parent: &Path) -> Res<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(parent).map_err(|e| write_error(&e, parent, true))?;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
        return Err(format!(
            "el directorio {} debe pertenecer a tu usuario y no permitir escritura a terceros; indica -o en un directorio privado o usa -o -",
            tilde(&parent.display().to_string())
        ));
    }
    Ok(())
}

fn ensure_trusted_path(parent: &Path) -> Res<()> {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::geteuid() };
    for ancestor in parent.ancestors() {
        let metadata = fs::metadata(ancestor).map_err(|e| write_error(&e, ancestor, true))?;
        let sticky_shared_dir = metadata.mode() & 0o1000 != 0;
        if (metadata.mode() & 0o022 != 0 && !sticky_shared_dir)
            || ![uid, 0].contains(&metadata.uid())
        {
            return Err(format!(
                "el directorio {} o uno de sus padres permite cambios a terceros; indica -o en una ruta privada o usa -o -",
                tilde(&ancestor.display().to_string())
            ));
        }
    }
    Ok(())
}

fn io_error_kind(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "permiso denegado",
        std::io::ErrorKind::AlreadyExists => "el archivo ya existe",
        _ => "error de entrada/salida",
    }
}

fn write_error(e: &std::io::Error, path: &Path, directory: bool) -> String {
    let dest = tilde(&path.display().to_string());
    let alternative = "indica -o /otra/ruta o -o -";
    if !directory && path.is_dir() {
        return format!(
            "el destino {} es un directorio; elige un fichero con {alternative}",
            dest
        );
    }
    if e.kind() == std::io::ErrorKind::AlreadyExists {
        return format!("el destino {} ya existe; {alternative}", dest);
    }
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return format!(
            "sin permiso para {}{}; {alternative}",
            if directory {
                "crear el directorio "
            } else {
                "escribir en "
            },
            dest
        );
    }
    format!(
        "no se pudo {}{}: {}; {alternative}",
        if directory {
            "crear el directorio "
        } else {
            "crear "
        },
        dest,
        io_error_kind(e)
    )
}

/// Sustituye secretos evidentes en cualquier dato incorporado al informe.
fn redact(text: &str) -> String {
    let mut out = match omabot_proto::paths::home_dir() {
        Some(home) => redact_home(text, &home.to_string_lossy()),
        None => text.to_owned(),
    };
    out = redact_credentials(&out);
    for marker in [
        "Bearer ",
        "ghp_",
        "gho_",
        "github_pat_",
        "glpat-",
        "gitea_",
        "sk-",
    ] {
        let mut from = 0;
        while let Some(pos) = out[from..].find(marker) {
            let start = from + pos;
            let value_start = start + marker.len();
            let end = out[value_start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .map(|n| value_start + n)
                .unwrap_or(out.len());
            let replacement = format!("{marker}[redactado]");
            out.replace_range(start..end, &replacement);
            from = start + replacement.len();
        }
    }
    out
}

fn redact_credentials(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let mut spans = Vec::new();
        for key in ["authorization", "api_key", "api-key", "access_token"] {
            let mut from = 0;
            while let Some(pos) = lower[from..].find(key) {
                let key_start = from + pos;
                let mut start = key_start + key.len();
                if start < line.len() && line.as_bytes()[start] == b'"' {
                    start += 1;
                }
                while start < line.len() && line.as_bytes()[start].is_ascii_whitespace() {
                    start += 1;
                }
                if start >= line.len() || !matches!(line.as_bytes()[start], b':' | b'=') {
                    from = key_start + key.len();
                    continue;
                }
                start += 1;
                while start < line.len() && line.as_bytes()[start].is_ascii_whitespace() {
                    start += 1;
                }
                let quote = line
                    .as_bytes()
                    .get(start)
                    .copied()
                    .filter(|byte| matches!(byte, b'"' | b'\''));
                if quote.is_some() {
                    start += 1;
                }
                let quoted_value_end = |at: usize, delimiter: u8| {
                    let mut escaped = false;
                    for (offset, ch) in line[at..].char_indices() {
                        if escaped {
                            escaped = false;
                        } else if ch == '\\' {
                            escaped = true;
                        } else if ch as u32 == delimiter as u32 {
                            return at + offset;
                        }
                    }
                    line.len()
                };
                let value_end = |at: usize| {
                    line[at..]
                        .find(|c: char| {
                            c.is_whitespace() || matches!(c, '&' | '"' | '\'' | ',' | ';')
                        })
                        .map_or(line.len(), |n| at + n)
                };
                let end = if let Some(quote) = quote {
                    // Conserva las comillas y reemplaza el valor completo, incluidos espacios.
                    quoted_value_end(start, quote)
                } else if key == "authorization" {
                    let mut end = value_end(start);
                    if end < line.len() {
                        let mut next = end;
                        while next < line.len() && line.as_bytes()[next].is_ascii_whitespace() {
                            next += 1;
                        }
                        end = value_end(next);
                    }
                    end
                } else {
                    value_end(start)
                };
                if start < end {
                    spans.push((start, end));
                }
                from = start.max(key_start + key.len());
            }
        }
        spans.sort_unstable_by_key(|s| s.0);
        let mut cursor = 0;
        for (start, end) in spans {
            if start < cursor {
                continue;
            }
            out.push_str(&line[cursor..start]);
            out.push_str("[redactado]");
            cursor = end;
        }
        out.push_str(&line[cursor..]);
    }
    out
}

fn redact_home(text: &str, home: &str) -> String {
    if home.is_empty() {
        return text.to_owned();
    }
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return text.to_owned();
    }
    let mut out = text.replace(&format!("{home}/"), "~/");
    if out == home {
        out = "~".into();
    }
    out.replace(home, "~")
}

/// Sin daemon: las últimas líneas de los archivos de log (ya redactados al escribirse).
fn local_log(n: usize) -> Vec<String> {
    let files = logs::log_dir()
        .map(|d| logs::log_files(&d))
        .unwrap_or_default();
    logs::tail(&files, n)
        .map(|t| t.lines().map(redact).collect())
        .unwrap_or_default()
}

/// Los últimos [`CRASHES`] informes de pánico: (nombre, contenido recortado).
fn read_crashes(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.starts_with("omabotd-") && name.ends_with(".txt")).then(|| (name, e.path()))
        })
        .collect();
    // `omabotd-<ms>-<pid>.txt`: por los milisegundos.
    files.sort_by_key(|(name, _)| {
        name.trim_start_matches("omabotd-")
            .split('-')
            .next()
            .and_then(|ms| ms.parse::<u128>().ok())
            .unwrap_or_default()
    });
    files
        .into_iter()
        .rev()
        .take(CRASHES)
        .filter_map(|(name, path)| {
            let bytes = fs::read(path).ok()?;
            let mut text =
                String::from_utf8_lossy(&bytes[..bytes.len().min(CRASH_BYTES)]).into_owned();
            if bytes.len() > CRASH_BYTES {
                text.push_str("\n[…] (recortado)\n");
            }
            Some((redact(&name), redact(&text)))
        })
        .collect()
}

struct Inputs<'a> {
    now_ms: i64,
    report: &'a DoctorReport,
    daemon_version: Option<&'a str>,
    data: Option<&'a BugReportData>,
    local_log: &'a [String],
    crashes: &'a [(String, String)],
    kernel: String,
    /// Cómo escribir `omabot` en las órdenes ([`program::shareable_name`]).
    omabot: &'a str,
}

/// Bloque de código con una valla más larga que cualquier racha de comillas del contenido.
fn fenced(lang: &str, body: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in body.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest.max(2) + 1);
    let body = body.trim_end_matches('\n');
    format!("{fence}{lang}\n{body}\n{fence}\n")
}

fn render(i: &Inputs<'_>) -> String {
    let mut out = String::new();
    out.push_str("# Informe de fallo de omaBOT\n\n");
    out.push_str(
        "> Generado en local con `omabot bugreport`. **omaBOT no envía nada**: revisa este \
         fichero antes de compartirlo y adjúntalo tú, si quieres, a una issue. Los secretos que \
         omaBOT reconoce salen como `[redactado]` y tu directorio personal como `~`, pero \
         revisa nombres de repositorios, rutas y mensajes por si hay algo que prefieras quitar.\n\n",
    );
    out.push_str(&format!("Generado: {}\n\n", utc(i.now_ms)));

    out.push_str("## Versiones\n\n");
    out.push_str(&format!("- omabot (CLI): {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!(
        "- omabotd: {}\n",
        i.daemon_version.unwrap_or("no responde")
    ));
    out.push_str(&format!(
        "- protocolo: v{}\n",
        omabot_proto::PROTOCOL_VERSION
    ));
    if let Some(d) = i.data {
        out.push_str(&format!(
            "- base de datos: esquema v{} (el daemon conoce hasta v{})\n",
            d.schema_version, d.latest_schema_version
        ));
        out.push_str(&format!("- motor por defecto: {}\n", d.default_engine));
    }
    out.push_str(&format!(
        "- sistema: {} {} (núcleo {})\n\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        i.kernel.trim()
    ));

    out.push_str("## Diagnóstico (`omabot doctor`)\n\n");
    let mut report = i.report.clone();
    report
        .checks
        .retain(|c| !c.id.starts_with(omabot_proto::DOCTOR_FORGE_ACCOUNT_PREFIX));
    for check in &mut report.checks {
        if check.id.starts_with("forge.") {
            // Un daemon antiguo puede incluir errores remotos o del llavero en el detalle.
            check.detail = "Detalle de forja omitido en el informe para compartir.".into();
            check.suggestion = None;
        }
    }
    out.push_str(&fenced(
        "text",
        &redact(&doctor::report_text(&report, false)),
    ));
    out.push('\n');
    let json = redact(&serde_json::to_string_pretty(&report).unwrap_or_default());
    out.push_str("<details><summary>JSON</summary>\n\n");
    out.push_str(&fenced("json", &json));
    out.push_str("\n</details>\n\n");

    out.push_str("## Errores recientes de los bots\n\n");
    match i.data {
        None => out.push_str("(el daemon no responde: no se han podido leer)\n\n"),
        Some(d) if d.recent_errors.is_empty() => out.push_str("(ninguno)\n\n"),
        Some(d) => {
            for e in &d.recent_errors {
                let who = e.bot.as_deref().unwrap_or("daemon");
                let msg = e.message.replace('\n', " ");
                out.push_str(&format!("- {} · {who}: {msg}\n", utc(e.ts_ms)));
            }
            out.push('\n');
        }
    }

    let (source, lines): (&str, &[String]) = match i.data {
        Some(d) => (d.log_source.as_str(), &d.log_lines),
        None => ("archivos locales (daemon sin respuesta)", i.local_log),
    };
    out.push_str(&format!(
        "## Log de omabotd ({} líneas; origen: {source})\n\n",
        lines.len()
    ));
    if lines.is_empty() {
        out.push_str(
            "(sin líneas: el log puede ir solo a stderr; mira `omabot logs` y docs/logging.md)\n\n",
        );
    } else {
        out.push_str(&fenced("text", &lines.join("\n")));
        out.push('\n');
    }

    out.push_str("## Informes de pánico\n\n");
    if i.daemon_version.is_none() {
        out.push_str(&format!(
            "El daemon no responde. Prueba `{0} doctor` y consulta el servicio con `{0} service status`.\n\n",
            i.omabot
        ));
    }
    if i.crashes.is_empty() {
        out.push_str("(ninguno)\n");
    }
    for (name, text) in i.crashes {
        out.push_str(&format!("### {name}\n\n"));
        out.push_str(&fenced("text", text));
        out.push('\n');
    }
    out
}

/// Días desde 1970-01-01 → (año, mes, día) (algoritmo de Howard Hinnant).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn parts(ms: i64) -> (i64, i64, i64, i64, i64, i64) {
    let secs = ms.div_euclid(1000);
    let (y, mo, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    (y, mo, d, s / 3600, s % 3600 / 60, s % 60)
}

/// `2026-12-04 10:20:30 UTC`.
fn utc(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = parts(ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

/// `20261204T102030Z`, para nombres de fichero.
fn utc_compact(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = parts(ms);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

#[cfg(test)]
mod tests {
    use omabot_proto::{BugReportError, DoctorCheck, DoctorStatus};

    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn parses_options() {
        assert_eq!(
            parse(&[]).unwrap(),
            Opts {
                out: None,
                lines: DEFAULT_BUGREPORT_LOG_LINES,
                help: false
            }
        );
        let o = parse(&s(&["-o", "-", "-n", "999999"])).unwrap();
        assert_eq!(o.out.as_deref(), Some("-"));
        assert_eq!(o.lines, MAX_BUGREPORT_LOG_LINES);
        assert!(parse(&s(&["-n", "x"])).is_err());
        assert_eq!(
            parse(&s(&["-n", "/hogar/ficticio"])).unwrap_err(),
            "-n necesita un número de líneas, por ejemplo -n 50"
        );
        assert_eq!(
            parse(&s(&["/hogar/ficticio"])).unwrap_err(),
            "opción desconocida para bugreport; consulta `omabot bugreport --help`"
        );
        assert!(parse(&s(&["--subir"])).is_err());
        assert!(parse(&s(&["-h"])).unwrap().help);
        assert!(parse(&s(&["--help"])).unwrap().help);
    }

    #[test]
    fn dates_in_utc() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(951_782_400_000 + 3_661_000), "2000-02-29 01:01:01 UTC");
        assert_eq!(utc_compact(1_796_379_630_000), "20261204T102030Z");
    }

    #[test]
    fn fences_survive_backticks() {
        let f = fenced("text", "a ```` b");
        assert!(f.starts_with("`````text\n"), "{f}");
        assert!(f.ends_with("\n`````\n"));
    }

    #[test]
    fn renders_every_section_with_daemon_data() {
        let report = DoctorReport::new(vec![DoctorCheck {
            id: "daemon".into(),
            status: DoctorStatus::Ok,
            critical: true,
            detail: "omabotd responde.".into(),
            suggestion: None,
        }]);
        let data = BugReportData {
            daemon_version: "9.9.9".into(),
            protocol_version: 1,
            schema_version: 17,
            latest_schema_version: 17,
            default_engine: "claude".into(),
            log_source: "file".into(),
            log_lines: s(&["INFO arrancando", "WARN algo con [redactado]"]),
            recent_errors: vec![BugReportError {
                ts_ms: 0,
                bot: Some("Coordi".into()),
                message: "falló\nen dos líneas".into(),
            }],
        };
        let crashes = vec![("omabotd-1-2.txt".to_owned(), "pánico de prueba".to_owned())];
        let text = render(&Inputs {
            now_ms: 0,
            report: &report,
            daemon_version: Some("9.9.9"),
            data: Some(&data),
            local_log: &[],
            crashes: &crashes,
            kernel: "6.0".into(),
            omabot: "omabot",
        });
        for needle in [
            "**omaBOT no envía nada**",
            "- omabotd: 9.9.9",
            "esquema v17 (el daemon conoce hasta v17)",
            "✓ daemon: omabotd responde.",
            "\"schema_version\": 1",
            "- 1970-01-01 00:00:00 UTC · Coordi: falló en dos líneas",
            "## Log de omabotd (2 líneas; origen: file)",
            "WARN algo con [redactado]",
            "### omabotd-1-2.txt",
            "pánico de prueba",
        ] {
            assert!(text.contains(needle), "falta «{needle}» en:\n{text}");
        }
    }

    #[test]
    fn without_daemon_uses_local_log_and_says_so() {
        let report = DoctorReport::new(vec![]);
        let text = render(&Inputs {
            now_ms: 0,
            report: &report,
            daemon_version: None,
            data: None,
            local_log: &s(&["línea local"]),
            crashes: &[],
            kernel: String::new(),
            omabot: "omabot",
        });
        assert!(text.contains("- omabotd: no responde"));
        assert!(text.contains("origen: archivos locales"));
        assert!(text.contains("línea local"));
        assert!(text.contains("(el daemon no responde: no se han podido leer)"));
        assert!(text.contains(
            "Prueba `omabot doctor` y consulta el servicio con `omabot service status`."
        ));
    }

    #[test]
    fn commands_outside_the_path_survive_redaction() {
        let text = redact(&render(&Inputs {
            now_ms: 0,
            report: &DoctorReport::new(vec![]),
            daemon_version: None,
            data: None,
            local_log: &[],
            crashes: &[],
            kernel: String::new(),
            omabot: "\"$HOME\"/'mi app/omabot'",
        }));
        assert!(
            text.contains("`\"$HOME\"/'mi app/omabot' service status`"),
            "{text}"
        );
    }

    #[test]
    fn shared_report_omits_local_account_checks_from_text_and_json() {
        let report = DoctorReport::new(vec![DoctorCheck {
            id: "forge_account.forja.bot".into(),
            status: DoctorStatus::Ok,
            critical: false,
            detail: "Cuenta propia: @cuenta-ficticia-solo-local".into(),
            suggestion: None,
        }]);
        let text = render(&Inputs {
            now_ms: 0,
            report: &report,
            daemon_version: None,
            data: None,
            local_log: &[],
            crashes: &[],
            kernel: String::new(),
            omabot: "omabot",
        });
        assert!(text.contains("\"checks\": []"));
        assert!(!text.contains("cuenta-ficticia-solo-local"));
        assert!(!text.contains("forge_account."));
    }

    #[test]
    fn shared_report_preserves_forge_status_without_legacy_details() {
        let report = DoctorReport::new(vec![DoctorCheck {
            id: "forge.ficticia".into(),
            status: DoctorStatus::Failed,
            critical: true,
            detail: "Forja rechazada para @cuenta-ficticia en ref-ficticia-del-llavero".into(),
            suggestion: Some("Revise @cuenta-ficticia y ref-ficticia-del-llavero".into()),
        }]);
        let text = render(&Inputs {
            now_ms: 0,
            report: &report,
            daemon_version: None,
            data: None,
            local_log: &[],
            crashes: &[],
            kernel: String::new(),
            omabot: "omabot",
        });
        assert!(text.contains("✗ forge.ficticia: Detalle de forja omitido"));
        assert!(!text.contains("cuenta-ficticia"));
        assert!(!text.contains("ref-ficticia-del-llavero"));
        let json = text
            .split_once("```json\n")
            .unwrap()
            .1
            .split_once("\n```")
            .unwrap()
            .0;
        let shared: DoctorReport = serde_json::from_str(json).unwrap();
        assert!(!shared.ok);
        assert_eq!(shared.checks[0].id, report.checks[0].id);
        assert_eq!(shared.checks[0].status, DoctorStatus::Failed);
        assert!(shared.checks[0].critical);
        assert!(shared.checks[0].suggestion.is_none());
    }

    #[test]
    fn keeps_the_newest_crashes_and_writes_privately() {
        let guard = tempfile::Builder::new()
            .prefix("omabot-bugreport-")
            .tempdir()
            .unwrap();
        let tmp = guard.path();
        let crashes = tmp.join("crashes");
        fs::create_dir_all(&crashes).unwrap();
        for ms in [9, 100, 20, 3] {
            fs::write(
                crashes.join(format!("omabotd-{ms}-1.txt")),
                format!("c{ms}"),
            )
            .unwrap();
        }
        fs::write(crashes.join("otro.txt"), "x").unwrap();
        let got: Vec<String> = read_crashes(&crashes).into_iter().map(|c| c.1).collect();
        assert_eq!(got, ["c100", "c20", "c9"]);

        let out = tmp.join("informes").join("a.md");
        write_private(&out, "hola").unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&out).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(out.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        // No pisa un informe existente.
        let error = write_private(&out, "otra vez").unwrap_err();
        assert!(error.contains("ya existe") && error.contains("-o -"));
        let error = write_private(tmp, "informe").unwrap_err();
        assert!(error.contains("es un directorio"));
    }

    #[test]
    fn removes_partial_file_after_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("parcial.md");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let error = write_open_file(&path, file, |mut f| {
            f.write_all(b"parcial")?;
            Err(std::io::Error::other("fallo ficticio"))
        })
        .unwrap_err();
        assert!(error.contains("se eliminó"), "{error}");
        assert!(!path.exists());
    }

    #[test]
    fn preserves_replacement_when_partial_cleanup_cannot_remove_original() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("parcial.md");
        let moved = dir.path().join("original.md");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let error = write_open_file(&path, file, |mut f| {
            f.write_all(b"parcial")?;
            drop(f);
            fs::rename(&path, &moved)?;
            fs::write(&path, "reemplazo")?;
            Err(std::io::Error::other("fallo ficticio"))
        })
        .unwrap_err();
        assert!(error.contains("No se pudo eliminar"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "reemplazo");
        assert_eq!(fs::read_to_string(&moved).unwrap(), "parcial");
    }

    #[test]
    fn redacts_tokens_and_home_with_trailing_slash() {
        let sample =
            "Authorization: Bearer fictitious-token github_pat_fictitious glpat-fictitious";
        let redacted = redact(sample);
        assert!(!redacted.contains("fictitious-token"));
        assert!(!redacted.contains("github_pat_fictitious"));
        assert!(!redacted.contains("glpat-fictitious"));
        assert_eq!(
            redact_home("/hogar-ficticio/documento", "/hogar-ficticio/"),
            "~/documento"
        );
        assert_eq!(redact_home("informe /tmp/x", "/"), "informe /tmp/x");
        for line in [
            "Authorization: token gitea1234abcd",
            "Authorization: Basic dXNlcjpwYXNz",
            "authorization: bearer fictitious-lower-token",
            "api_key=fictitious-api-key",
            "API_KEY=fictitious-uppercase-api-key",
            "{\"api_key\":\"json-fictitious-key\"}",
            "{\"Authorization\": \"Basic json-fictitious-basic\"}",
            "{\"authorization\":\"bEaReR json-fictitious-bearer\"}",
        ] {
            let safe = redact_credentials(line);
            assert!(!safe.contains("gitea1234abcd"), "{safe}");
            assert!(!safe.contains("dXNlcjpwYXNz"), "{safe}");
            assert!(!safe.contains("fictitious-lower-token"), "{safe}");
            assert!(!safe.contains("fictitious-api-key"), "{safe}");
            assert!(!safe.contains("fictitious-uppercase-api-key"), "{safe}");
            assert!(!safe.contains("json-fictitious"), "{safe}");
        }
    }

    #[test]
    fn refuses_cleanup_in_a_directory_writable_by_others() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o777)).unwrap();
        let error = ensure_private_parent(dir.path()).unwrap_err();
        assert!(
            error.contains("directorio") && error.contains("privado"),
            "{error}"
        );
    }

    #[test]
    fn refuses_a_private_directory_under_a_writable_ancestor() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let private = root.path().join("privado");
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o777)).unwrap();

        let canonical = fs::canonicalize(&private).unwrap();
        let error = ensure_trusted_path(&canonical).unwrap_err();
        assert!(error.contains("padres permite cambios"), "{error}");
        assert!(!private.join("informe.md").exists());
    }

    #[test]
    fn redacts_complete_json_values_and_preserves_valid_json() {
        let input = r#"{"api_key":"fictitious secret with spaces","Authorization":"Basic fictitious:secret"}"#;
        let redacted = redact_credentials(input);
        let parsed: serde_json::Value = serde_json::from_str(&redacted).unwrap();
        assert_eq!(parsed["api_key"], "[redactado]");
        assert_eq!(parsed["Authorization"], "[redactado]");
        assert!(!redacted.contains("fictitious"), "{redacted}");
    }

    #[test]
    fn redacts_complete_single_quoted_values_with_spaces() {
        let input = "api_key='fictitious secret with spaces'";
        let redacted = redact_credentials(input);
        assert_eq!(redacted, "api_key='[redactado]'");
        assert!(!redacted.contains("fictitious"), "{redacted}");
        assert!(!redacted.contains("secret"), "{redacted}");
        assert!(!redacted.contains("spaces"), "{redacted}");
    }

    #[test]
    fn help_text_explains_output_and_privacy() {
        assert!(USAGE.contains("-o FICHERO"));
        assert!(USAGE.contains("-o -"));
        assert!(USAGE.contains("-n LÍNEAS"));
        assert!(USAGE.contains("no se envía"));
    }
}
