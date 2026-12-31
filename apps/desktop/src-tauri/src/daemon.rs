//! Pone en marcha el `omabotd` que viaja dentro de `omaBOT.app` (#1760).
//!
//! En Linux lo lleva un servicio de usuario y la app no lo toca. En macOS no hay servicio: sin
//! esto, abrir la app solo mostraría «sin conexión». Si ya hay uno escuchando, se usa ese. El que
//! arranca la app termina con ella: se le pide que pare (SIGTERM) y se le espera un momento.

use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Lo que se espera a que guarde y pare antes de dejarlo.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// El daemon que ha arrancado esta app, si ha hecho falta.
#[derive(Default)]
pub struct Bundled(Mutex<Option<Child>>);

/// `omabotd` junto al ejecutable de la app, solo si va dentro de un paquete `.app`. Al
/// desarrollar, cada cual arranca el suyo.
fn bundled(app: &Path) -> Option<PathBuf> {
    let dir = app.parent()?;
    if !dir.ends_with("Contents/MacOS") {
        return None;
    }
    Some(dir.join("omabotd")).filter(|path| path.is_file())
}

impl Bundled {
    /// Arranca el daemon de `app` si nadie escucha en `socket`.
    pub fn start(&self, app: &Path, socket: &Path) {
        if UnixStream::connect(socket).is_ok() {
            return;
        }
        let Some(program) = bundled(app) else {
            return;
        };
        let started = Command::new(program)
            // Grupo propio: un Ctrl-C en la terminal que abrió la app no lo corta a medias.
            .process_group(0)
            // La app abierta desde el Finder no tiene dónde escribir: el registro va a su archivo.
            .env("OMABOT_LOG_SINK", "file")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match started {
            Ok(child) => *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(child),
            Err(e) => tracing::error!("no se pudo arrancar omabotd: {e}"),
        }
    }

    /// Para el daemon que arrancó esta app. El de otro no se toca.
    pub fn stop(&self) {
        let child = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(mut child) = child else {
            return;
        };
        // Si ya ha terminado, su número podría ser de otro proceso.
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        // Una orden y no una llamada directa: la app no usa código `unsafe` ni `libc` en macOS.
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        let limit = Instant::now() + STOP_WAIT;
        while Instant::now() < limit {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        tracing::warn!("omabotd sigue terminando después de cerrar la app");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixListener;

    /// Un paquete ficticio cuyo «daemon» apunta cuándo arranca y cuándo le piden parar.
    fn package(dir: &Path) -> PathBuf {
        let programs = dir.join("omaBOT.app/Contents/MacOS");
        std::fs::create_dir_all(&programs).unwrap();
        let daemon = programs.join("omabotd");
        let notes = dir.join("notas");
        std::fs::write(
            &daemon,
            format!(
                "#!/bin/sh\ntrap 'echo parado >> \"{0}\"; exit 0' TERM\necho \"en marcha $OMABOT_LOG_SINK\" >> \"{0}\"\nwhile :; do sleep 0.05; done\n",
                notes.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&daemon, std::fs::Permissions::from_mode(0o755)).unwrap();
        programs.join("omabot-desktop")
    }

    fn notes(dir: &Path, expected: &str) -> bool {
        let limit = Instant::now() + Duration::from_secs(10);
        while Instant::now() < limit {
            if std::fs::read_to_string(dir.join("notas")).is_ok_and(|text| text == expected) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn starts_and_stops_the_bundled_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let app = package(dir.path());
        let daemon = Bundled::default();
        daemon.start(&app, &dir.path().join("nadie.sock"));
        assert!(notes(dir.path(), "en marcha file\n"));
        daemon.stop();
        assert!(notes(dir.path(), "en marcha file\nparado\n"));
        daemon.stop();
    }

    #[test]
    fn respects_a_running_daemon_and_other_installations() {
        let dir = tempfile::tempdir().unwrap();
        let app = package(dir.path());
        let socket = dir.path().join("vivo.sock");
        let _listener = UnixListener::bind(&socket).unwrap();
        let daemon = Bundled::default();
        daemon.start(&app, &socket);
        assert!(daemon.0.lock().unwrap().is_none());
        // Fuera de un paquete `.app` (Linux, desarrollo) no se arranca nada.
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("omabotd"), "").unwrap();
        daemon.start(&bin.join("omabot-desktop"), &dir.path().join("nadie.sock"));
        assert!(daemon.0.lock().unwrap().is_none());
    }
}
