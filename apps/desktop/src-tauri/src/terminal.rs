//! «Abrir en terminal» (#313): abre la terminal por defecto con `omabot terminal BOT`, que
//! pide la sesión al daemon, la retoma y se la devuelve al salir. La app no guarda nada: así
//! la sesión vuelve a omaBOT aunque la app se cierre antes que la terminal.
//!
//! Terminal: `xdg-terminal-exec` (el estándar que usa Omarchy) si está en el `PATH`; si no,
//! `$TERMINAL -e …`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// ¿Está `program` en el `PATH`?
fn in_path(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(program))
            .find(|p| p.is_file())
    })
}

/// La CLI `omabot`: junto al ejecutable de la app (se instalan juntos) o en el `PATH`.
fn omabot_cli() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("omabot")))
        .filter(|p| p.is_file())
        .or_else(|| in_path("omabot"))
}

/// Orden completa que abre la terminal con `cli` (sin el entorno).
pub fn terminal_argv(
    cli: &Path,
    bot_id: &str,
    channel: Option<&str>,
    task: Option<omabot_proto::TaskId>,
    xdg: Option<PathBuf>,
    terminal: Option<String>,
) -> Result<Vec<String>, String> {
    let mut inner = vec![
        cli.to_string_lossy().into_owned(),
        "terminal".into(),
        "--esperar".into(),
    ];
    if let Some(c) = channel.filter(|c| !c.is_empty()) {
        inner.extend(["--canal".into(), c.to_owned()]);
    }
    if let Some(id) = task {
        inner.extend(["--tarea".into(), id.to_string()]);
    }
    inner.push(bot_id.to_owned());
    let mut argv = match (xdg, terminal.filter(|t| !t.trim().is_empty())) {
        (Some(xdg), _) => vec![xdg.to_string_lossy().into_owned()],
        (None, Some(t)) => vec![t, "-e".into()],
        (None, None) => {
            return Err(
                "no encuentro la terminal: instala xdg-terminal-exec o define $TERMINAL".into(),
            );
        }
    };
    argv.extend(inner);
    Ok(argv)
}

#[tauri::command]
pub fn open_terminal(
    bot_id: String,
    channel: Option<String>,
    task_id: Option<omabot_proto::TaskId>,
) -> Result<(), String> {
    if bot_id.is_empty() || bot_id.starts_with('-') {
        return Err("bot inválido".into());
    }
    let cli = omabot_cli().ok_or("no encuentro la CLI `omabot` (instálala junto a la app)")?;
    let argv = terminal_argv(
        &cli,
        &bot_id,
        channel.as_deref(),
        task_id,
        in_path("xdg-terminal-exec"),
        std::env::var("TERMINAL").ok(),
    )?;
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        // El mismo daemon que la app.
        .env(
            omabot_proto::paths::ENV_SOCKET,
            omabot_proto::paths::socket_path(),
        )
        .spawn()
        .map_err(|e| format!("no se pudo abrir la terminal ({}): {e}", argv[0]))?;
    // Que no quede un proceso zombi.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_terminal_passes_the_expected_task_to_the_cli() {
        let task = omabot_proto::TaskId::nil();
        let args = terminal_argv(
            Path::new("/opt/omabot/omabot"),
            "b1",
            None,
            Some(task),
            Some(PathBuf::from("xdg-terminal-exec")),
            None,
        )
        .unwrap();
        assert_eq!(args[4..], ["--tarea", &task.to_string(), "b1"]);
    }

    #[test]
    fn prefers_xdg_terminal_exec_then_terminal() {
        let cli = Path::new("/opt/omabot/omabot");
        let a = terminal_argv(
            cli,
            "b1",
            Some("general"),
            None,
            Some(PathBuf::from("/usr/bin/xdg-terminal-exec")),
            Some("foot".into()),
        )
        .unwrap();
        assert_eq!(
            a,
            [
                "/usr/bin/xdg-terminal-exec",
                "/opt/omabot/omabot",
                "terminal",
                "--esperar",
                "--canal",
                "general",
                "b1"
            ]
        );
        let a = terminal_argv(cli, "b1", None, None, None, Some("foot".into())).unwrap();
        assert_eq!(&a[..3], ["foot", "-e", "/opt/omabot/omabot"]);
        assert!(terminal_argv(cli, "b1", None, None, None, None).is_err());
    }
}
