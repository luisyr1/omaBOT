//! Informes de pánico locales (#27).
//!
//! [`install`] pone un `panic hook` que, antes del de siempre (el mensaje en stderr), guarda un
//! informe en `$XDG_STATE_HOME/omabot/crashes/omabotd-<ms>-<pid>.txt`: versión, sistema, hilo,
//! mensaje y lugar del pánico, la traza y las últimas líneas del log en archivo. Todo pasa por
//! la redacción del log ([`crate::redact::redact_process`]) y el directorio personal se cambia
//! por `~`. Directorio `0700`, archivos `0600` y como mucho [`KEEP`] informes.
//!
//! Nada se envía: `omabot bugreport` los junta en un fichero local que la persona revisa y
//! adjunta a mano si quiere.

use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{logging, redact};

/// Informes que se conservan (los más antiguos se borran).
pub const KEEP: usize = 20;
/// Líneas del log que van en el informe.
const LOG_LINES: usize = 50;

/// Instala el hook en el directorio por defecto (`omabot_proto::paths::crashes_dir`). Sin
/// directorio de estado no hace nada.
pub fn install() {
    if let Some(dir) = omabot_proto::paths::crashes_dir() {
        install_in(dir);
    }
}

/// Instala el hook guardando los informes en `dir` (los tests usan uno temporal).
pub fn install_in(dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Nunca `tracing` aquí: el pánico puede venir del propio log.
        match write_report(&dir, info) {
            Ok(path) => {
                let shown = tilde(&path.display().to_string());
                let _ = writeln!(io::stderr(), "omabotd: informe de pánico en {shown}");
            }
            Err(_) => {
                let _ = writeln!(
                    io::stderr(),
                    "omabotd: no se pudo guardar el informe de pánico"
                );
            }
        }
        previous(info);
    }));
}

fn tilde(text: &str) -> String {
    match omabot_proto::paths::home_dir() {
        Some(home) => omabot_proto::paths::tilde_home(text, &home.to_string_lossy()),
        None => text.to_owned(),
    }
}

/// Texto del informe (sin redactar todavía).
fn render(info: &PanicHookInfo<'_>, now_ms: u128) -> String {
    let payload = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(sin mensaje)".into());
    let location = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_else(|| "(desconocido)".into());
    let thread = std::thread::current();
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let mut out = String::new();
    let _ = writeln!(out, "# Informe de pánico de omabotd\n");
    let _ = writeln!(out, "- versión: {}", crate::DAEMON_VERSION);
    let _ = writeln!(
        out,
        "- sistema: {} {} (núcleo {})",
        std::env::consts::OS,
        std::env::consts::ARCH,
        kernel.trim()
    );
    let _ = writeln!(out, "- hora (ms desde 1970, UTC): {now_ms}");
    let _ = writeln!(out, "- hilo: {}", thread.name().unwrap_or("(sin nombre)"));
    let _ = writeln!(out, "- lugar: {location}");
    let _ = writeln!(out, "\n## Mensaje\n\n{payload}");
    let _ = writeln!(
        out,
        "\n## Traza\n\n{}",
        std::backtrace::Backtrace::force_capture()
    );
    let _ = writeln!(out, "## Últimas líneas del log\n");
    match logging::default_log_dir().map(|d| logging::tail_log_files(&d, LOG_LINES)) {
        Some(Ok(lines)) if !lines.is_empty() => {
            for line in lines {
                let _ = writeln!(out, "{line}");
            }
        }
        _ => {
            let _ = writeln!(
                out,
                "(sin archivos de log; si corre como servicio, mira `omabot logs --journal`)"
            );
        }
    }
    out
}

fn write_report(dir: &Path, info: &PanicHookInfo<'_>) -> io::Result<PathBuf> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let text = render(info, now_ms);
    let text = tilde(&redact::redact_process(&text));
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let path = dir.join(format!("omabotd-{now_ms}-{}.txt", std::process::id()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    f.write_all(text.as_bytes())?;
    prune(dir, KEEP);
    Ok(path)
}

/// Informes de `dir` (`omabotd-*.txt`), del más antiguo al más reciente.
pub fn list_reports(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out: Vec<(u128, PathBuf)> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ms = name
                .strip_prefix("omabotd-")?
                .strip_suffix(".txt")?
                .split('-')
                .next()?
                .parse()
                .ok()?;
            Some((ms, e.path()))
        })
        .collect();
    out.sort();
    Ok(out.into_iter().map(|(_, p)| p).collect())
}

fn prune(dir: &Path, keep: usize) {
    let Ok(reports) = list_reports(dir) else {
        return;
    };
    let excess = reports.len().saturating_sub(keep);
    for path in &reports[..excess] {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_keeps_the_newest_and_ignores_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        for ms in [5, 30, 100, 2] {
            fs::write(tmp.path().join(format!("omabotd-{ms}-1.txt")), "x").unwrap();
        }
        fs::write(tmp.path().join("nota.txt"), "x").unwrap();
        prune(tmp.path(), 2);
        let left: Vec<String> = list_reports(tmp.path())
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["omabotd-30-1.txt", "omabotd-100-1.txt"]);
        assert!(tmp.path().join("nota.txt").exists());
    }
}
