//! Directorios temporales de los tests de integración (#455).
//!
//! [`TempDir`] usa `tempfile` con un prefijo corto (los sockets Unix admiten ~108 bytes de
//! ruta). El dueño del directorio no vive en el test, sino en un registro del hilo del
//! test que se suelta cuando ese hilo termina. `#[tokio::test]` monta su runtime y lo
//! suelta dentro del propio hilo, también si el test entra en pánico. Al soltarlo caen el
//! daemon, todas las subtareas que lanzó (`tokio::spawn`) y su pool de bloqueo, y los
//! procesos de motor reciben su `kill_on_drop`. Solo después, al salir el hilo, el
//! registro, con un plazo global ([`CLOSE_TIMEOUT`]):
//!
//! 1. mata los procesos hijo que se le hayan confiado ([`keep_child`]) y espera a
//!    confirmar que han salido (seguimiento explícito por proceso);
//! 2. espera a que no quede vivo ningún proceso con el directorio como directorio de
//!    trabajo o con un fichero abierto dentro: los motores que lanzó el daemon y sus
//!    nietos. Las rutas se comparan también canónicas, por si `TMPDIR` pasa por un
//!    enlace;
//! 3. borra los directorios.
//!
//! Falla en cerrado: si se agota el plazo, si no se puede inspeccionar `/proc` o fuera de
//! Linux (donde no hay forma de comprobarlo), los directorios **no** se borran y se avisa
//! por stderr. `scripts/restos-temporales.sh` los ve entonces como restos y la batería
//! falla, sin colgarse ni borrar con un proceso dentro.

#![allow(dead_code)]

use std::cell::RefCell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Plazo global del cierre: hijos confiados y procesos dentro del directorio.
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(10);

/// Ruta del directorio y su dueño compartido: se borra cuando el hilo del test termina.
pub struct TempDir(pub PathBuf, Arc<tempfile::TempDir>);

/// Lo que se suelta al terminar el hilo del test: primero los procesos, luego los
/// directorios.
#[derive(Default)]
struct Graveyard {
    children: Vec<tokio::process::Child>,
    dirs: Vec<Arc<tempfile::TempDir>>,
    /// Otra raíz en lugar de `/proc`, solo para probar el cierre en cerrado.
    proc_root: Option<PathBuf>,
    /// Otro plazo en lugar de [`CLOSE_TIMEOUT`], solo para pruebas.
    timeout: Option<Duration>,
}

/// Solo para pruebas: el registro de este hilo inspecciona `root` en lugar de `/proc`.
pub fn set_proc_root(root: &Path) {
    let _ = GRAVEYARD.try_with(|g| g.borrow_mut().proc_root = Some(root.to_path_buf()));
}

/// Solo para pruebas: el registro de este hilo cierra con `timeout` en lugar de
/// [`CLOSE_TIMEOUT`].
pub fn set_close_timeout(timeout: Duration) {
    let _ = GRAVEYARD.try_with(|g| g.borrow_mut().timeout = Some(timeout));
}

thread_local! {
    static GRAVEYARD: RefCell<Graveyard> = RefCell::new(Graveyard::default());
}

impl Drop for Graveyard {
    fn drop(&mut self) {
        let deadline = Instant::now() + self.timeout.unwrap_or(CLOSE_TIMEOUT);
        let mut problems = Vec::new();
        for child in &mut self.children {
            if let Err(e) = kill_and_wait(child, deadline) {
                problems.push(e);
            }
        }
        if problems.is_empty() {
            let proc_root = self
                .proc_root
                .clone()
                .unwrap_or_else(|| PathBuf::from("/proc"));
            let checked = roots(&self.dirs).and_then(|r| wait_no_users(&proc_root, &r, deadline));
            if let Err(e) = checked {
                problems.push(e);
            }
        }
        if !problems.is_empty() {
            // Mejor un resto visible (que hace fallar la comprobación de restos) que borrar
            // un directorio con un proceso dentro o colgar la batería.
            for dir in self.dirs.drain(..) {
                eprintln!(
                    "tmpdir: se conserva {} sin borrar: {}",
                    dir.path().display(),
                    problems.join("; ")
                );
                std::mem::forget(dir);
            }
        }
        // Si no, `dirs` cae aquí y borra los directorios.
    }
}

/// Rutas con las que comparar: la léxica y la canónica de cada directorio. La canónica
/// resuelve los enlaces de toda la ruta, incluido `TMPDIR`. Si no se puede canonicalizar un
/// directorio que sigue existiendo, no se puede comprobar: `Err`.
fn roots(dirs: &[Arc<tempfile::TempDir>]) -> Result<Vec<PathBuf>, String> {
    let mut roots = Vec::new();
    for d in dirs {
        roots.push(d.path().to_path_buf());
        match std::fs::canonicalize(d.path()) {
            Ok(c) => roots.push(c),
            // Ya no existe: no queda nada que proteger ni que borrar.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!("no se pudo resolver {}: {e}", d.path().display()));
            }
        }
    }
    Ok(roots)
}

/// Mata `child` y espera a confirmar que ha salido, como mucho hasta `deadline`.
fn kill_and_wait(child: &mut tokio::process::Child, deadline: Instant) -> Result<(), String> {
    let mut kill_error = child.start_kill().err();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            // Ya recogido por otro (el recolector de tokio): vale si el PID no vive.
            Err(e) => match child.id() {
                Some(pid) => match pid_alive(pid) {
                    Ok(false) => return Ok(()),
                    Ok(true) => {}
                    Err(why) => return Err(format!("hijo {pid}: {e}; {why}")),
                },
                None => return Ok(()),
            },
        }
        if Instant::now() >= deadline {
            let kill = kill_error
                .map(|e| format!(" (no se pudo matar: {e})"))
                .unwrap_or_default();
            return Err(format!(
                "el hijo {:?} no confirmó su salida en el plazo{kill}",
                child.id()
            ));
        }
        std::thread::sleep(POLL);
        if kill_error.is_some() {
            kill_error = child.start_kill().err();
        }
    }
}

/// Espera hasta `deadline` a que no quede ningún proceso dentro de `roots`.
fn wait_no_users(proc_root: &Path, roots: &[PathBuf], deadline: Instant) -> Result<(), String> {
    if roots.is_empty() {
        return Ok(());
    }
    loop {
        let users = users_of(proc_root, roots)?;
        if users.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("al agotar el plazo siguen: {}", users.join(", ")));
        }
        std::thread::sleep(POLL);
    }
}

/// ¿Vive `pid`? Un zombi ya ha salido aunque nadie lo haya recogido.
#[cfg(target_os = "linux")]
fn pid_alive(pid: u32) -> Result<bool, String> {
    alive_at(&Path::new("/proc").join(pid.to_string()))
}

/// Como [`pid_alive`], con el directorio del proceso dentro de una raíz tipo `/proc`.
#[cfg(target_os = "linux")]
fn alive_at(proc_dir: &Path) -> Result<bool, String> {
    let stat = proc_dir.join("stat");
    match std::fs::read_to_string(&stat) {
        Ok(stat) => Ok(!stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("no se pudo leer {}: {e}", stat.display())),
    }
}

#[cfg(not(target_os = "linux"))]
fn pid_alive(pid: u32) -> Result<bool, String> {
    Err(format!(
        "no se puede comprobar el proceso {pid} fuera de Linux"
    ))
}

/// Lo que se sabe de un proceso al inspeccionarlo.
#[cfg(target_os = "linux")]
enum Inspection {
    /// Ya no existe o es un zombi: no usa nada.
    Gone,
    /// Inspeccionado: está o no dentro de los directorios.
    Seen { inside: bool },
    /// Vivo, pero no se ha podido leer su `stat`, `cwd` o `fd`.
    Unknown(String),
}

/// `stat` de un proceso: estado y padre. `None` si ya no existe.
#[cfg(target_os = "linux")]
fn read_stat(proc_dir: &Path) -> Result<Option<(char, u32)>, String> {
    let path = proc_dir.join("stat");
    let stat = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    // «pid (comm) estado ppid …»: `comm` puede llevar espacios y paréntesis.
    let mut rest = stat
        .rsplit_once(')')
        .map(|(_, r)| r.split_whitespace())
        .ok_or_else(|| format!("{}: formato inesperado", path.display()))?;
    let state = rest.next().and_then(|s| s.chars().next());
    let ppid = rest.next().and_then(|s| s.parse::<u32>().ok());
    match (state, ppid) {
        (Some(state), Some(ppid)) => Ok(Some((state, ppid))),
        _ => Err(format!("{}: formato inesperado", path.display())),
    }
}

/// ¿Está el `cwd` o algún fichero abierto del proceso dentro de `inside`? Distingue «no
/// está» de «no se ha podido leer».
#[cfg(target_os = "linux")]
fn inspect(proc_dir: &Path, inside: &dyn Fn(&Path) -> bool) -> Inspection {
    use std::io::ErrorKind::NotFound;
    let unknown = |what: &str, e: std::io::Error| Inspection::Unknown(format!("{what}: {e}"));
    match std::fs::read_link(proc_dir.join("cwd")) {
        Ok(cwd) if inside(&cwd) => return Inspection::Seen { inside: true },
        Ok(_) => {}
        Err(e) if e.kind() == NotFound => return Inspection::Gone,
        Err(e) => return unknown("cwd", e),
    }
    let fds = match std::fs::read_dir(proc_dir.join("fd")) {
        Ok(fds) => fds,
        Err(e) if e.kind() == NotFound => return Inspection::Gone,
        Err(e) => return unknown("fd", e),
    };
    for fd in fds {
        let fd = match fd {
            Ok(fd) => fd,
            Err(e) => return unknown("fd", e),
        };
        match std::fs::read_link(fd.path()) {
            Ok(target) if inside(&target) => return Inspection::Seen { inside: true },
            Ok(_) => {}
            // El descriptor se cerró entre listar y leer.
            Err(e) if e.kind() == NotFound => {}
            Err(e) => return unknown("fd", e),
        }
    }
    Inspection::Seen { inside: false }
}

/// Procesos que pueden estar usando `roots`, con el motivo. `Err` si no se puede listar
/// `proc_root`: no es lo mismo que «sin usuarios».
///
/// Cuentan los procesos que se han podido inspeccionar y están dentro, y los
/// **descendientes** del proceso de pruebas (el daemon, los motores y sus nietos) que no se
/// han podido inspeccionar: de esos no se sabe y se esperan. Un proceso ajeno que no se
/// deja inspeccionar (otro usuario, o uno del mismo usuario marcado como no volcable, como
/// `ssh-agent`) se descarta por pertenencia. Si contara, ningún directorio se podría borrar
/// nunca en un escritorio.
#[cfg(target_os = "linux")]
fn users_of(proc_root: &Path, roots: &[PathBuf]) -> Result<Vec<String>, String> {
    use std::os::unix::fs::MetadataExt;
    let inside = |p: &Path| roots.iter().any(|r| p.starts_with(r));
    let me = std::process::id();
    // Usuario de este proceso: dueño de `/proc/self` (sin depender de `libc`).
    let my_uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
    let unreadable = |e: std::io::Error| format!("no se pudo listar {}: {e}", proc_root.display());
    let entries = std::fs::read_dir(proc_root).map_err(unreadable)?;
    // Primera pasada: los procesos vivos y su padre (para saber cuáles descienden de este).
    let mut parents = std::collections::HashMap::new();
    let mut live = Vec::new();
    let mut unknown_stat = Vec::new();
    for entry in entries {
        let entry = entry.map_err(unreadable)?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        // El propio proceso de pruebas tiene abiertos ficheros de otros tests.
        if pid == me {
            continue;
        }
        match read_stat(&entry.path()) {
            Ok(None) | Ok(Some(('Z', _))) => {}
            Ok(Some((_, ppid))) => {
                parents.insert(pid, ppid);
                live.push((pid, entry.path()));
            }
            // Sin `stat` no se sabe ni si desciende de este proceso. Si es de otro usuario
            // (p. ej. `/proc` con `hidepid=1`) no puede entrar en un directorio 0700 de
            // este: se descarta. Si es de este usuario, se espera.
            Err(e) => {
                let owner = std::fs::metadata(entry.path()).map(|m| m.uid());
                if owner.is_ok_and(|uid| Some(uid) != my_uid) {
                    continue;
                }
                unknown_stat.push(format!("{pid} (no se pudo leer {e})"));
            }
        }
    }
    let descends = |mut pid: u32| {
        for _ in 0..parents.len() + 1 {
            match parents.get(&pid) {
                Some(&ppid) if ppid == me => return true,
                Some(&ppid) if ppid != pid => pid = ppid,
                _ => return false,
            }
        }
        false
    };
    let mut found = unknown_stat;
    for (pid, proc_dir) in live {
        match inspect(&proc_dir, &inside) {
            Inspection::Gone | Inspection::Seen { inside: false } => {}
            Inspection::Seen { inside: true } => found.push(format!("{pid} (dentro)")),
            Inspection::Unknown(why) if descends(pid) => {
                found.push(format!("{pid} (descendiente sin inspeccionar: {why})"));
            }
            Inspection::Unknown(_) => {}
        }
    }
    Ok(found)
}

#[cfg(not(target_os = "linux"))]
fn users_of(_proc_root: &Path, _roots: &[PathBuf]) -> Result<Vec<String>, String> {
    Err("no se pueden inspeccionar los procesos fuera de Linux".into())
}

/// Longitud máxima de una ruta de socket Unix en Linux (`sun_path`, con el NUL final).
const UNIX_PATH_MAX: usize = 108;
/// Cola de la ruta del socket que usan las pruebas: `<dir>/run/omabotd.sock`.
const SOCKET_TAIL: &str = "/run/omabotd.sock";
/// Caracteres aleatorios que `tempfile` añade tras el prefijo.
const RANDOM_LEN: usize = 6;
/// Directorio de respaldo si el de `TMPDIR` no deja sitio para un socket.
const FALLBACK_BASE: &str = "/tmp";

impl TempDir {
    /// Directorio nuevo con `prefix` en el directorio temporal del sistema (empieza por
    /// `omabot-`, que es lo que vigila `scripts/restos-temporales.sh`). Se borra al
    /// terminar el hilo del test. Si `TMPDIR` es tan largo que un socket no cabe, usa
    /// `/tmp` con el mismo prefijo.
    pub fn new(prefix: &str) -> Self {
        let base = Self::base_for_socket(&std::env::temp_dir(), prefix);
        Self::new_in(&base, prefix)
    }

    /// `base` si un socket cabe dentro de un directorio `prefix` creado en él; si no,
    /// [`FALLBACK_BASE`].
    fn base_for_socket(base: &Path, prefix: &str) -> PathBuf {
        if base.as_os_str().len() + 1 + prefix.len() + RANDOM_LEN + SOCKET_TAIL.len()
            < UNIX_PATH_MAX
        {
            return base.to_path_buf();
        }
        eprintln!(
            "tmpdir: {} es demasiado largo para un socket; se usa {FALLBACK_BASE}",
            base.display()
        );
        PathBuf::from(FALLBACK_BASE)
    }

    /// Como [`TempDir::new`], dentro de `base`.
    pub fn new_in(base: &Path, prefix: &str) -> Self {
        Self::register(
            tempfile::Builder::new()
                .prefix(prefix)
                .tempdir_in(base)
                .expect("tempdir"),
        )
    }

    /// Nace privado incluso con una máscara permisiva, sin cambiarla para otros hilos.
    #[cfg(unix)]
    pub fn new_private(prefix: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;

        Self::register(
            tempfile::Builder::new()
                .prefix(prefix)
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .expect("temporal privado"),
        )
    }

    fn register(dir: tempfile::TempDir) -> Self {
        let dir = Arc::new(dir);
        let held = dir.clone();
        // Sin registro (el hilo ya se está cerrando), se borra al soltar el `TempDir`.
        let _ = GRAVEYARD.try_with(|g| g.borrow_mut().dirs.push(held));
        Self(dir.path().to_path_buf(), dir)
    }
}

/// Confía `child` al registro: al cerrar el hilo se mata y se espera a confirmar su salida
/// antes de borrar nada. Si el registro ya no existe, se hace aquí mismo (y si no sale en
/// el plazo, se avisa: el directorio que use lo protegerá la comprobación de procesos).
pub fn keep_child(child: tokio::process::Child) {
    let mut slot = Some(child);
    let _ = GRAVEYARD.try_with(|g| {
        if let Some(c) = slot.take() {
            g.borrow_mut().children.push(c);
        }
    });
    if let Some(mut c) = slot
        && let Err(e) = kill_and_wait(&mut c, Instant::now() + CLOSE_TIMEOUT)
    {
        eprintln!("tmpdir: {e}");
    }
}

/// `tokio::spawn` del daemon. El directorio de `data_dir` ya lo retiene el registro del
/// hilo: sobrevive al daemon, a sus subtareas y a sus procesos aunque el test falle.
pub fn spawn_serve<F>(_data_dir: &Path, fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(fut)
}
