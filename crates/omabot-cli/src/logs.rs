//! `omabot logs [-f] [-n N] [--file | --journal]`: muestra el log de omabotd.
//!
//! El daemon escribe en `$XDG_STATE_HOME/omabot/logs/omabotd-AAAA-MM-DD-NNN.log` (fuera de
//! systemd) o en journald (como servicio). Sin opción, se leen los archivos si hay alguno y,
//! si no, se delega en `journalctl --user -u omabotd`. No conecta con el daemon: funciona
//! aunque esté parado. El contenido ya está redactado por el daemon.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

type Res<T> = Result<T, String>;

const DEFAULT_LINES: usize = 100;
const HELP: &str = "omabot logs — muestra los registros de omabotd\n\nUso: omabot logs [-f | --follow] [-n | --lines N] [--file | --journal]\n\n  -f, --follow       Sigue el registro en directo\n  -n, --lines N      Número de líneas (por defecto: 100; debe ser mayor que 0)\n      --file         Lee archivos locales de log\n      --journal      Lee el diario de systemd del usuario\n  -h, --help         Muestra esta ayuda\n\nSin opción de origen, usa archivos disponibles o journalctl. No necesita que omabotd\nesté conectado ni en ejecución. En Linux, journalctl requiere un servicio de usuario\nsystemd activo; si no está disponible, prueba --file o consulta omabot doctor.\n";
const HELP_EN: &str = "omabot logs — show omabotd logs\n\nUsage: omabot logs [-f | --follow] [-n | --lines N] [--file | --journal]\n\n  -f, --follow       Follow the log in real time\n  -n, --lines N      Number of lines (default: 100; must be greater than 0)\n      --file         Read local log files\n      --journal      Read the user systemd journal\n  -h, --help         Show this help\n\nWithout a source option, uses available files or journalctl. omabotd does not need\nto be connected or running. On Linux, journalctl requires an active user systemd\nservice; if unavailable, try --file or consult omabot doctor.\n";

fn english() -> bool {
    crate::help_is_english(
        std::env::var("LC_ALL").ok().as_deref(),
        std::env::var("LC_MESSAGES").ok().as_deref(),
        std::env::var("LANG").ok().as_deref(),
    )
}

fn message(en: bool, es: &'static str, english: &'static str) -> &'static str {
    if en { english } else { es }
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    Auto,
    File,
    Journal,
}

#[derive(Debug, PartialEq, Eq)]
struct Opts {
    follow: bool,
    lines: usize,
    source: Source,
}

#[derive(Debug, PartialEq, Eq)]
enum Parsed {
    Help,
    Run(Opts),
}

fn parse(args: &[String], en: bool) -> Res<Parsed> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(Parsed::Help);
    }
    let mut opts = Opts {
        follow: false,
        lines: DEFAULT_LINES,
        source: Source::Auto,
    };
    let mut it = args.iter();
    let mut source_seen = false;
    while let Some(a) = it.next() {
        match a.as_str() {
            "-f" | "--follow" => opts.follow = true,
            "-n" | "--lines" => {
                let v = it.next().ok_or(message(
                    en,
                    "-n necesita un número; consulta omabot logs --help",
                    "-n needs a number; see omabot logs --help",
                ))?;
                opts.lines = parse_lines(v, en)?;
            }
            v if v.starts_with("--lines=") => {
                opts.lines = parse_lines(v.trim_start_matches("--lines="), en)?
            }
            "--file" | "--journal" => {
                if source_seen {
                    return Err(message(en, "--file y --journal son incompatibles; elige una. Consulta omabot logs --help", "--file and --journal are incompatible; choose one. See omabot logs --help").into());
                }
                source_seen = true;
                opts.source = if a == "--file" {
                    Source::File
                } else {
                    Source::Journal
                };
            }
            _ => {
                return Err(message(
                    en,
                    "opción o argumento no válido para logs; consulta omabot logs --help",
                    "invalid option or argument for logs; see omabot logs --help",
                )
                .into());
            }
        }
    }
    Ok(Parsed::Run(opts))
}

fn parse_lines(v: &str, en: bool) -> Res<usize> {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(message(
            en,
            "el número de líneas debe ser un entero positivo; consulta omabot logs --help",
            "the number of lines must be a positive integer; see omabot logs --help",
        )
        .into());
    }
    let n: usize = v.parse().map_err(|_| {
        message(
            en,
            "el número de líneas está fuera de rango; consulta omabot logs --help",
            "the number of lines is out of range; see omabot logs --help",
        )
    })?;
    if n == 0 {
        return Err(message(
            en,
            "el número de líneas debe ser mayor que 0; consulta omabot logs --help",
            "the number of lines must be greater than 0; see omabot logs --help",
        )
        .into());
    }
    Ok(n)
}

/// `$XDG_STATE_HOME/omabot/logs` (o `~/.local/state/omabot/logs`).
pub(crate) fn log_dir() -> Option<PathBuf> {
    log_dir_from(
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn log_dir_from(xdg: Option<&std::ffi::OsStr>, home: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let state = xdg
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local").join("state"))
        })?;
    Some(state.join("omabot").join("logs"))
}

/// Mismo criterio de nombre que el daemon (`omabotd::logging::list_log_files`).
fn is_log_name(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("omabotd-")
        .and_then(|r| r.strip_suffix(".log"))
    else {
        return false;
    };
    rest.len() == 14
        && rest.char_indices().all(|(i, c)| match i {
            4 | 7 | 10 => c == '-',
            _ => c.is_ascii_digit(),
        })
}

/// Archivos de log, del más antiguo al más reciente.
pub(crate) fn log_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| is_log_name(&e.file_name().to_string_lossy()))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// Las últimas `n` líneas de los archivos (empezando por los más recientes que hagan falta).
pub(crate) fn tail(files: &[PathBuf], n: usize) -> Res<String> {
    tail_in_language(files, n, english())
}

fn tail_in_language(files: &[PathBuf], n: usize, en: bool) -> Res<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut count = 0;
    for path in files.iter().rev() {
        if count >= n {
            break;
        }
        let text = std::fs::read(path).map_err(|e| {
            format!(
                "{}: {e}",
                message(en, "no se pudo leer el log", "could not read the log")
            )
        })?;
        let text = String::from_utf8_lossy(&text).into_owned();
        let lines: Vec<&str> = text.lines().collect();
        let take = (n - count).min(lines.len());
        count += take;
        chunks.push(lines[lines.len() - take..].join("\n"));
    }
    chunks.retain(|c| !c.is_empty());
    chunks.reverse();
    let mut out = chunks.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

pub fn cmd_logs(args: &[String]) -> Res<()> {
    let en = english();
    let opts = match parse(args, en)? {
        Parsed::Help => {
            println!("{}", message(en, HELP, HELP_EN));
            return Ok(());
        }
        Parsed::Run(opts) => opts,
    };
    let files = log_dir().map(|d| log_files(&d)).unwrap_or_default();
    let use_files = match opts.source {
        Source::File => true,
        Source::Journal => false,
        Source::Auto => !files.is_empty(),
    };
    if !use_files {
        return journal(&opts, en);
    }
    if files.is_empty() {
        return Err(no_files(en).into());
    }
    let mut out = std::io::stdout().lock();
    out.write_all(tail_in_language(&files, opts.lines, en)?.as_bytes())
        .map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if opts.follow {
        follow(files, en)?;
    }
    Ok(())
}

fn no_files(en: bool) -> &'static str {
    message(
        en,
        "no hay archivos de log de omabotd. Prueba `omabot logs --journal` si omabotd corre como servicio systemd de usuario, o `omabot logs --file` si escribe archivos; sin un servicio de usuario systemd activo, journalctl puede no encontrar el diario. Consulta `omabot doctor`.",
        "no omabotd log files found. Try `omabot logs --journal` if omabotd runs as a user systemd service, or `omabot logs --file` if it writes files; without an active user systemd service, journalctl may not find the journal. See `omabot doctor`.",
    )
}

fn journal(opts: &Opts, en: bool) -> Res<()> {
    let mut cmd = Command::new("journalctl");
    cmd.args(["--user", "-u", "omabotd", "-n", &opts.lines.to_string()]);
    if opts.follow {
        cmd.arg("-f");
    }
    let status = cmd
        .status()
        .map_err(|_| message(en, "no se pudo ejecutar journalctl. Comprueba que systemd de usuario esté activo; prueba `omabot logs --file` o consulta `omabot doctor`.", "could not run journalctl. Check that user systemd is active; try `omabot logs --file` or see `omabot doctor`.").to_owned())?;
    if status.success() {
        Ok(())
    } else {
        Err(journal_failure(en, &status.to_string()))
    }
}

fn journal_failure(en: bool, status: &str) -> String {
    if en {
        format!(
            "journalctl exited with {status}. Check that a user omabotd service is active; try `omabot logs --file` or see `omabot doctor`."
        )
    } else {
        format!(
            "journalctl terminó con {status}. Comprueba que haya un servicio omabotd de usuario activo; prueba `omabot logs --file` o consulta `omabot doctor`."
        )
    }
}

/// Sigue el archivo más reciente y salta al siguiente cuando el daemon rota.
fn follow(mut files: Vec<PathBuf>, en: bool) -> Res<()> {
    let dir = files
        .last()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .ok_or(message(en, "sin archivos de log", "no log files"))?;
    let mut current = files
        .pop()
        .ok_or(message(en, "sin archivos de log", "no log files"))?;
    let mut file = File::open(&current).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if !buf.is_empty() {
            let mut out = std::io::stdout().lock();
            out.write_all(&buf).map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(newest) = log_files(&dir).pop()
            && newest > current
        {
            current = newest;
            file = File::open(&current).map_err(|e| e.to_string())?;
            continue;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    fn parse(args: &[String]) -> Res<Parsed> {
        super::parse(args, false)
    }

    #[test]
    fn translates_help_options_and_sources_without_environment_changes() {
        assert!(crate::help_is_english(
            Some("en_US.UTF-8"),
            Some("es"),
            Some("es")
        ));
        assert!(!crate::help_is_english(Some("es"), Some("en"), Some("en")));
        assert!(crate::help_is_english(Some(""), Some("en_GB"), Some("es")));
        assert!(crate::help_is_english(None, None, Some("en")));
        assert!(message(false, HELP, HELP_EN).contains("Uso: omabot logs"));
        assert!(message(true, HELP, HELP_EN).contains("Usage: omabot logs"));
        for (args, es, en) in [
            (vec!["-n"], "necesita un número", "needs a number"),
            (vec!["-n", "x"], "entero positivo", "positive integer"),
            (vec!["-n", "0"], "mayor que 0", "greater than 0"),
            (
                vec!["-n", "999999999999999999999999999999999999999"],
                "fuera de rango",
                "out of range",
            ),
            (vec!["--file", "--journal"], "incompatibles", "incompatible"),
            (vec!["--invalid"], "no válido", "invalid"),
        ] {
            assert!(super::parse(&s(&args), false).unwrap_err().contains(es));
            assert!(super::parse(&s(&args), true).unwrap_err().contains(en));
        }
        assert!(no_files(false).contains("no hay archivos"));
        assert!(no_files(true).contains("no omabotd log files found"));
        assert!(journal_failure(false, "exit status: 1").contains("terminó con"));
        assert!(journal_failure(true, "exit status: 1").contains("exited with"));
        let guard = tempfile::tempdir().unwrap();
        let missing = [guard.path().join("missing.log")];
        assert!(
            tail_in_language(&missing, 1, false)
                .unwrap_err()
                .contains("no se pudo leer")
        );
        assert!(
            tail_in_language(&missing, 1, true)
                .unwrap_err()
                .contains("could not read")
        );
    }

    #[test]
    fn parses_options() {
        assert_eq!(
            parse(&s(&[])).unwrap(),
            Parsed::Run(Opts {
                follow: false,
                lines: DEFAULT_LINES,
                source: Source::Auto
            })
        );
        let Parsed::Run(o) = parse(&s(&["-f", "-n", "5", "--journal"])).unwrap() else {
            panic!()
        };
        assert!(o.follow);
        assert_eq!(o.lines, 5);
        assert_eq!(o.source, Source::Journal);
        assert_eq!(
            parse(&s(&["--lines=7"])).unwrap(),
            Parsed::Run(Opts {
                follow: false,
                lines: 7,
                source: Source::Auto
            })
        );
        assert!(parse(&s(&["-n"])).is_err());
        assert!(parse(&s(&["-n", "x"])).is_err());
        assert!(parse(&s(&["--otra"])).is_err());
        assert!(
            parse(&s(&["--file", "--journal"]))
                .unwrap_err()
                .contains("incompatibles")
        );
        for args in [
            &["-n", "0"][..],
            &["--lines", "0"][..],
            &["--lines=2\n3"][..],
            &["-n", "\u{1b}[31m3"][..],
        ] {
            let err = parse(&s(args)).unwrap_err();
            assert!(!err.contains('\u{1b}') && !err.contains('\n'));
        }
        assert_eq!(parse(&s(&["--help"])).unwrap(), Parsed::Help);
        assert_eq!(parse(&s(&["-h"])).unwrap(), Parsed::Help);
    }

    #[test]
    fn resolves_log_dir_without_environment_mutation() {
        use std::ffi::OsStr;
        assert_eq!(
            log_dir_from(Some(OsStr::new("relative")), Some(OsStr::new("/tmp/home"))),
            Some(PathBuf::from("/tmp/home/.local/state/omabot/logs"))
        );
        assert_eq!(
            log_dir_from(
                Some(OsStr::new("/tmp/state")),
                Some(OsStr::new("/tmp/home"))
            ),
            Some(PathBuf::from("/tmp/state/omabot/logs"))
        );
        assert_eq!(
            log_dir_from(Some(OsStr::new("")), Some(OsStr::new("relative"))),
            None
        );
    }

    #[test]
    fn recognizes_only_log_names() {
        assert!(is_log_name("omabotd-2026-12-04-001.log"));
        assert!(!is_log_name("omabotd-2026-2-04-001.log"));
        assert!(!is_log_name("other.log"));
    }

    #[test]
    fn tails_across_rotated_files() {
        let guard = tempfile::Builder::new()
            .prefix("omabot-cli-logs-")
            .tempdir()
            .unwrap();
        let tmp = guard.path();
        std::fs::write(tmp.join("omabotd-2026-12-04-000.log"), "a\nb\nc\n").unwrap();
        std::fs::write(tmp.join("omabotd-2026-12-04-001.log"), "d\ne\n").unwrap();
        std::fs::write(tmp.join("otro.log"), "x\n").unwrap();
        let files = log_files(tmp);
        assert_eq!(files.len(), 2);
        assert_eq!(tail(&files, 3).unwrap(), "c\nd\ne\n");
        assert_eq!(tail(&files, 1).unwrap(), "e\n");
        assert_eq!(tail(&files, 100).unwrap(), "a\nb\nc\nd\ne\n");
    }

    #[test]
    fn empty_directory_has_no_logs() {
        let guard = tempfile::Builder::new()
            .prefix("omabot-cli-logs-")
            .tempdir()
            .unwrap();
        assert!(log_files(guard.path()).is_empty());
    }
}
