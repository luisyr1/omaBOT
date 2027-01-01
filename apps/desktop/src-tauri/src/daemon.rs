//! Pone en marcha el `omabotd` que viaja dentro de `omaBOT.app` (#1760).
//!
//! En Linux lo lleva un servicio de usuario y la app no lo toca. En macOS no hay servicio: sin
//! esto, abrir la app solo mostraría «sin conexión». Si ya hay uno escuchando, se usa ese. El que
//! arranca la app termina con ella: se le pide que pare (SIGTERM) y la app no sale hasta que
//! acaba, con el plazo que él mismo da a los turnos. Solo hay una app a la vez, desde antes de
//! arrancarlo hasta que ha terminado: así ninguna usa un daemon que otra va a parar.

use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Lo que espera una app nueva a que la anterior termine de cerrarse.
#[cfg(target_os = "macos")]
pub const INSTANCE_WAIT: Duration = Duration::from_secs(120);

/// El cerrojo de la app: va con el daemon y no con el socket de la app, para que dos apps con
/// sockets distintos no compartan un daemon que una de ellas va a parar.
pub fn instance_lock(daemon_socket: &Path) -> PathBuf {
    let mut lock = daemon_socket.as_os_str().to_owned();
    lock.push(".app.lock");
    PathBuf::from(lock)
}

/// Consigue ser la única app. `forward` intenta pasarle el enlace a la que ya esté abierta.
/// `Ok(None)` si lo ha conseguido y esta sobra; si no, el cerrojo, que hay que conservar.
pub fn sole_instance(
    lock: &Path,
    wait: Duration,
    mut forward: impl FnMut() -> Option<Result<(), String>>,
) -> Result<Option<File>, String> {
    if let Some(dir) = lock.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .map_err(|e| format!("no se pudo preparar el arranque de omaBOT: {e}"))?;
    let limit = Instant::now() + wait;
    loop {
        if let Some(done) = forward() {
            return done.map(|()| None);
        }
        // Libre: no hay otra. Ocupado y sin contestar: está abriéndose o cerrándose.
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => {
                return Err(format!("no se pudo preparar el arranque de omaBOT: {e}"));
            }
        }
        if Instant::now() >= limit {
            return Err(
                "Ya hay otro omaBOT abierto, o se está cerrando. Ciérralo o espera un poco.".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Donde Homebrew y otros instaladores dejan los programas en macOS.
const EXTRA_BINS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// El `PATH` del daemon. Abierta desde el Finder, la app solo recibe el del sistema y no
/// encontraría un motor instalado con Homebrew. Van al final: no cambian lo que ya se encontraba.
fn search_path(received: Option<OsString>) -> OsString {
    let received = received.unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&received).collect();
    for dir in EXTRA_BINS {
        if !dirs.iter().any(|known| known == Path::new(dir)) {
            dirs.push(dir.into());
        }
    }
    std::env::join_paths(dirs).unwrap_or(received)
}

/// Pide parar a `pid`. Una orden y no una llamada directa: la app no usa código `unsafe` ni
/// `libc` en macOS. `Ok(false)` si `kill` ha fallado.
fn terminate(pid: u32) -> io::Result<bool> {
    Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .map(|status| status.success())
}

/// Lo pide hasta tres veces: que falten procesos libres puede ser cosa de un momento.
fn asked(pid: u32, ask: &impl Fn(u32) -> io::Result<bool>) -> bool {
    (0..3).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        match ask(pid) {
            Ok(done) => done,
            Err(e) => {
                tracing::warn!("no se pudo avisar a omabotd: {e}");
                false
            }
        }
    })
}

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
            .env("PATH", search_path(std::env::var_os("PATH")))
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
        self.stop_with(terminate);
    }

    fn stop_with(&self, ask: impl Fn(u32) -> io::Result<bool>) {
        let child = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        let Some(mut child) = child else {
            return;
        };
        // Si ya ha terminado, su número podría ser de otro proceso.
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        if !asked(child.id(), &ask) {
            // Sin poder pedírselo, esperar sería para siempre. Se corta: SQLite aguanta un corte.
            // `Child::kill` solo termina omabotd; sus motores pueden seguir en sus propios grupos.
            tracing::error!("omabotd no ha recibido el aviso de parada: se corta");
            if let Err(e) = child.kill() {
                tracing::error!("no se pudo cortar omabotd: {e}");
                return;
            }
        }
        // Sin plazo propio: el daemon ya limita lo que espera a sus turnos. Salir antes dejaría
        // uno a medio cerrar, y la app siguiente se conectaría a él.
        if let Err(e) = child.wait() {
            tracing::warn!("no se pudo esperar a omabotd: {e}");
        }
    }
}

/// Limpia el daemon al cerrar la app o si falla su apertura. Una muerte abrupta de la app no llama
/// a `Drop`; el cierre forzado aquí solo mata al hijo directo, no garantiza limpiar sus motores.
impl Drop for Bundled {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::net::UnixListener;

    /// Un paquete ficticio cuyo «daemon» apunta cuándo arranca y cuándo le piden parar.
    fn package(dir: &Path, before_stopping: &str) -> PathBuf {
        let programs = dir.join("omaBOT.app/Contents/MacOS");
        std::fs::create_dir_all(&programs).unwrap();
        let daemon = programs.join("omabotd");
        let notes = dir.join("notas");
        std::fs::write(
            &daemon,
            format!(
                "#!/bin/sh\ntrap '{1}echo parado >> \"{0}\"; exit 0' TERM\necho \"en marcha $OMABOT_LOG_SINK\" >> \"{0}\"\nwhile :; do sleep 0.05; done\n",
                notes.display(),
                before_stopping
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
        let app = package(dir.path(), "");
        let daemon = Bundled::default();
        daemon.start(&app, &dir.path().join("nadie.sock"));
        assert!(notes(dir.path(), "en marcha file\n"));
        daemon.stop();
        assert!(notes(dir.path(), "en marcha file\nparado\n"));
        daemon.stop();
    }

    #[test]
    fn adds_the_usual_macos_folders_last_and_once() {
        let path = |received: &str| search_path(Some(received.into())).into_string().unwrap();
        assert_eq!(
            path("/usr/bin:/bin"),
            "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin"
        );
        assert_eq!(
            path("/usr/local/bin:/usr/bin"),
            "/usr/local/bin:/usr/bin:/opt/homebrew/bin"
        );
        assert!(
            search_path(None)
                .into_string()
                .unwrap()
                .starts_with("/usr/bin:")
        );
    }

    #[test]
    fn a_failed_start_leaves_nothing_running() {
        let dir = tempfile::tempdir().unwrap();
        let app = package(dir.path(), "");
        let failed = std::panic::catch_unwind(|| {
            let daemon = Bundled::default();
            daemon.start(&app, &dir.path().join("nadie.sock"));
            assert!(notes(dir.path(), "en marcha file\n"));
            panic!("la app no ha podido abrirse");
        });
        assert!(failed.is_err());
        assert!(notes(dir.path(), "en marcha file\nparado\n"));
    }

    /// Con un turno en marcha, quien cierra espera, y quien abre mientras tanto también.
    #[test]
    fn reopening_waits_for_the_previous_daemon_to_finish() {
        let dir = tempfile::tempdir().unwrap();
        let app = package(dir.path(), "sleep 1; ");
        let lock = dir.path().join("app.lock");
        let first = sole_instance(&lock, Duration::ZERO, || None).unwrap();
        assert!(first.is_some());
        let daemon = Bundled::default();
        daemon.start(&app, &dir.path().join("nadie.sock"));
        assert!(notes(dir.path(), "en marcha file\n"));
        assert!(sole_instance(&lock, Duration::from_millis(100), || None).is_err());
        std::thread::scope(|scope| {
            let next = scope.spawn(|| {
                let instance = sole_instance(&lock, Duration::from_secs(20), || None).unwrap();
                let text = std::fs::read_to_string(dir.path().join("notas")).unwrap();
                (instance.is_some(), text)
            });
            daemon.stop();
            drop(first);
            let (alone, text) = next.join().unwrap();
            assert!(alone);
            assert_eq!(text, "en marcha file\nparado\n");
        });
    }

    /// Dos arranques a la vez: uno se queda y el otro le pasa el enlace, sea cual sea el orden.
    #[test]
    fn two_starts_at_once_leave_a_single_app() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..20 {
            let lock = dir.path().join(format!("{round}.lock"));
            let listening = std::sync::atomic::AtomicBool::new(false);
            let start = || {
                let instance = sole_instance(&lock, Duration::from_secs(20), || {
                    use std::sync::atomic::Ordering;
                    listening.load(Ordering::SeqCst).then_some(Ok(()))
                })
                .unwrap();
                if instance.is_some() {
                    // Tarda en escuchar, como la app de verdad.
                    std::thread::sleep(Duration::from_millis(20));
                    listening.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                instance
            };
            let kept = std::thread::scope(|scope| {
                let both = [scope.spawn(start), scope.spawn(start)];
                both.map(|one| one.join().unwrap())
            });
            assert_eq!(kept.iter().flatten().count(), 1);
        }
    }

    #[test]
    fn a_failed_request_to_stop_does_not_wait_forever() {
        for error in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let app = package(dir.path(), "");
            let daemon = Bundled::default();
            daemon.start(&app, &dir.path().join("nadie.sock"));
            assert!(notes(dir.path(), "en marcha file\n"));
            let tries = std::cell::Cell::new(0);
            daemon.stop_with(|_| {
                tries.set(tries.get() + 1);
                if error {
                    Err(io::Error::other("sin procesos libres"))
                } else {
                    Ok(false)
                }
            });
            assert_eq!(tries.get(), 3);
            assert!(daemon.0.lock().unwrap().is_none());
        }
    }

    /// Otra app con su propio socket pero el mismo daemon no lo usa: ni antes ni durante el cierre.
    #[test]
    fn apps_sharing_a_daemon_share_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("omabotd.sock");
        let lock = instance_lock(&socket);
        assert_ne!(lock, socket);
        let first = sole_instance(&lock, Duration::ZERO, || None).unwrap();
        assert!(first.is_some());
        let second = || sole_instance(&instance_lock(&socket), Duration::from_secs(1), || None);
        assert!(second().unwrap_err().contains("Ya hay otro omaBOT"));
        // Solo cuando la primera ha terminado del todo.
        drop(first);
        assert!(second().unwrap().is_some());
        let other = instance_lock(&dir.path().join("otro.sock"));
        assert_ne!(lock, other);
    }

    #[test]
    fn sockets_with_different_extensions_have_different_locks() {
        let dir = tempfile::tempdir().unwrap();
        let first = instance_lock(&dir.path().join("daemon.sock"));
        let second = instance_lock(&dir.path().join("daemon.ipc"));
        assert_eq!(first, dir.path().join("daemon.sock.app.lock"));
        assert_eq!(second, dir.path().join("daemon.ipc.app.lock"));
        assert_ne!(first, second);
    }

    #[test]
    fn respects_a_running_daemon_and_other_installations() {
        let dir = tempfile::tempdir().unwrap();
        let app = package(dir.path(), "");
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
