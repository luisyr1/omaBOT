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

fn parse(args: &[String]) -> Res<Parsed> {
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
                let v = it
                    .next()
                    .ok_or("-n necesita un número; consulta omabot logs --help")?;
                opts.lines = parse_lines(v)?;
            }
            v if v.starts_with("--lines=") => {
                opts.lines = parse_lines(v.trim_start_matches("--lines="))?
            }
            "--file" | "--journal" => {
                if source_seen {
                    return Err("--file y --journal son incompatibles; elige una. Consulta omabot logs --help".into());
                }
                source_seen = true;
                opts.source = if a == "--file" {
                    Source::File
                } else {
                    Source::Journal
                };
            }
            _ => {
                return Err(
                    "opción o argumento no válido para logs; consulta omabot logs --help".into(),
                );
            }
        }
    }
    Ok(Parsed::Run(opts))
}

fn parse_lines(v: &str) -> Res<usize> {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return Err(
            "el número de líneas debe ser un entero positivo; consulta omabot logs --help".into(),
        );
    }
    let n: usize = v
        .parse()
        .map_err(|_| "el número de líneas está fuera de rango; consulta omabot logs --help")?;
    if n == 0 {
        return Err("el número de líneas debe ser mayor que 0; consulta omabot logs --help".into());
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
    let mut chunks: Vec<String> = Vec::new();
    let mut count = 0;
    for path in files.iter().rev() {
        if count >= n {
            break;
        }
        let text = std::fs::read(path).map_err(|e| format!("no se pudo leer el log: {e}"))?;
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
    let opts = match parse(args)? {
        Parsed::Help => {
            println!("{HELP}");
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
        return journal(&opts);
    }
    if files.is_empty() {
        return Err("no hay archivos de log de omabotd. Prueba `omabot logs --journal` si omabotd corre como servicio systemd de usuario, o `omabot logs --file` si escribe archivos; sin un servicio de usuario systemd activo, journalctl puede no encontrar el diario. Consulta `omabot doctor`.".into());
    }
    let mut out = std::io::stdout().lock();
    out.write_all(tail(&files, opts.lines)?.as_bytes())
        .map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if opts.follow {
        follow(files)?;
    }
    Ok(())
}

fn journal(opts: &Opts) -> Res<()> {
    let mut cmd = Command::new("journalctl");
    cmd.args(["--user", "-u", "omabotd", "-n", &opts.lines.to_string()]);
    if opts.follow {
        cmd.arg("-f");
    }
    let status = cmd
        .status()
        .map_err(|_| "no se pudo ejecutar journalctl. Comprueba que systemd de usuario esté activo; prueba `omabot logs --file` o consulta `omabot doctor`.".to_owned())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "journalctl terminó con {status}. Comprueba que haya un servicio omabotd de usuario activo; prueba `omabot logs --file` o consulta `omabot doctor`."
        ))
    }
}

/// Sigue el archivo más reciente y salta al siguiente cuando el daemon rota.
fn follow(mut files: Vec<PathBuf>) -> Res<()> {
    let dir = files
        .last()
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .ok_or("sin archivos de log")?;
    let mut current = files.pop().ok_or("sin archivos de log")?;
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
