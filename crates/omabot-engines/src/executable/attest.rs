//! Dueño real de los ficheros del sistema cuando el espacio de nombres lo oculta.
//!
//! `PrivateTmp` y `ProtectSystem` obligan al systemd de usuario a crear un espacio de
//! nombres que solo conoce al usuario del servicio. Dentro, los ficheros de root y los de
//! cualquier otra persona tienen el mismo dueño sin nombre. El gestor de usuario está
//! fuera y sí los distingue: se le pide un `stat` y la respuesta solo vale para el mismo
//! objeto que se está comprobando. Ante cualquier duda, no es de root.

use std::{
    collections::HashMap,
    fs::{self, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Lo que tarda como mucho una consulta, que suele ser de unas decenas de milisegundos.
const QUERY_TIMEOUT: Duration = Duration::from_secs(3);
/// Tras un fallo del gestor no se insiste en cada componente de cada ruta.
const RETRY_AFTER: Duration = Duration::from_secs(10);
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_CACHED: usize = 4096;
/// Directorios de las herramientas del sistema. No se usa el PATH.
const TOOL_DIRS: &[&str] = &["/usr/bin", "/bin", "/run/current-system/sw/bin"];
/// Se consultan de paso, porque casi todas las rutas pasan por ellos.
const COMMON: &[&str] = &[
    "/",
    "/home",
    "/opt",
    "/usr",
    "/usr/bin",
    "/usr/local",
    "/usr/local/bin",
];

/// Identidad de un objeto. Cambiar el dueño cambia `ctime`, así que invalida lo guardado.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Object {
    dev: u64,
    ino: u64,
    /// Segundos y nanosegundos.
    ctime: (i64, i64),
}

impl Object {
    fn of(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

type Key = (PathBuf, Object);

#[derive(Default)]
struct Cache {
    owners: HashMap<Key, u32>,
    failed: Option<Instant>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// ¿Dice el gestor de usuario que el objeto es de root?
pub(super) fn is_root(path: &Path, meta: &Metadata) -> bool {
    if !hidden(meta.uid()) || !plain(path) {
        return false;
    }
    let key = (path.to_path_buf(), Object::of(meta));
    let mut guard = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    guard
        .get_or_insert_with(Cache::default)
        .owner(key, query)
        .is_some_and(|uid| uid == 0)
}

impl Cache {
    /// Dueño real de `key`, guardado o preguntado con `ask`. `None` si no se acredita.
    fn owner(&mut self, key: Key, ask: impl FnOnce(&[&Path]) -> Option<String>) -> Option<u32> {
        if let Some(uid) = self.owners.get(&key) {
            return Some(*uid);
        }
        if self.failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return None;
        }
        // Los metadatos de dentro se toman antes de preguntar, como los de `key`.
        let mut wanted: Vec<Key> = COMMON
            .iter()
            .map(PathBuf::from)
            .filter(|common| *common != key.0)
            .filter_map(|common| {
                let object = Object::of(&fs::symlink_metadata(&common).ok()?);
                Some((common, object))
            })
            .collect();
        wanted.push(key.clone());
        let paths: Vec<&Path> = wanted.iter().map(|(path, _)| path.as_path()).collect();
        let Some(output) = ask(&paths) else {
            self.failed = Some(Instant::now());
            return None;
        };
        self.failed = None;
        if self.owners.len() + wanted.len() > MAX_CACHED {
            self.owners.clear();
        }
        for key in wanted {
            if let Some(uid) = owner_in(&output, &key.0, key.1) {
                self.owners.insert(key, uid);
            }
        }
        self.owners.get(&key).copied()
    }
}

/// ¿Es `uid` el dueño sin nombre de un espacio de nombres que no conoce a root?
fn hidden(uid: u32) -> bool {
    let overflow = fs::read_to_string("/proc/sys/kernel/overflowuid")
        .ok()
        .and_then(|text| text.trim().parse().ok());
    overflow == Some(uid) && outside_is_hidden()
}

/// ¿Corre este proceso en un espacio de nombres de usuario que no conoce a root, como el que
/// crea el gestor de usuario para `PrivateTmp` y `ProtectSystem`?
pub fn outside_is_hidden() -> bool {
    fs::read_to_string("/proc/self/uid_map").is_ok_and(|map| maps_root(&map) == Some(false))
}

/// `systemd-run --user` de los directorios del sistema, con el entorno justo para hablar con
/// el gestor. `None` si no está. Lo que lance corre fuera de este espacio de nombres.
pub fn user_manager_run() -> Option<Command> {
    let mut command = user_manager_start()?;
    command.args(["--pipe", "--wait"]);
    Some(command)
}

/// Como [`user_manager_run`], sin esperar a que termine ni pasarle los descriptores: por el bus
/// de sesión no viaja ninguno.
pub fn user_manager_start() -> Option<Command> {
    let runner = TOOL_DIRS
        .iter()
        .map(|dir| Path::new(dir).join("systemd-run"))
        .find(|runner| runner.is_file())?;
    let mut command = Command::new(runner);
    command.env_clear().env("LC_ALL", "C");
    for key in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.args(["--user", "--quiet", "--collect"]);
    Some(command)
}

/// ¿Tiene root identidad propia en este `uid_map`? `None` si no se entiende.
fn maps_root(map: &str) -> Option<bool> {
    map.lines().next()?;
    let mut mapped = false;
    for line in map.lines() {
        let fields: Vec<u32> = line
            .split_whitespace()
            .map(|field| field.parse().ok())
            .collect::<Option<_>>()?;
        let [_inside, outside, _count] = fields[..] else {
            return None;
        };
        mapped |= outside == 0;
    }
    Some(mapped)
}

/// Ruta que se puede pasar a systemd y leer de vuelta sin ambigüedad: sin expansiones
/// (`$`, `%`), comillas ni caracteres de control.
fn plain(path: &Path) -> bool {
    path.is_absolute()
        && path.to_str().is_some_and(|text| {
            !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '$' | '%' | '\\' | '"' | '\''))
        })
}

/// Dueño de `path` según la salida de `stat`, si describe el mismo objeto.
fn owner_in(output: &str, path: &Path, object: Object) -> Option<u32> {
    output.lines().find_map(|line| {
        let mut fields = line.splitn(8, ' ');
        let uid = fields.next()?.parse().ok()?;
        let found = Object {
            dev: fields.next()?.parse().ok()?,
            ino: fields.next()?.parse().ok()?,
            ctime: {
                let seconds = fields.next()?.parse().ok()?;
                let _date = fields.next()?;
                let nanos = nanoseconds(fields.next()?)?;
                let _zone = fields.next()?;
                (seconds, nanos)
            },
        };
        (Path::new(fields.next()?) == path && found == object).then_some(uid)
    })
}

/// Nanosegundos de una hora `16:20:44.056554096`, con las nueve cifras. Con menos no se
/// puede saber si es el mismo instante.
fn nanoseconds(time: &str) -> Option<i64> {
    let (_, nanos) = time.split_once('.')?;
    if nanos.len() != 9 || !nanos.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    nanos.parse().ok()
}

/// Pide al gestor de usuario un `stat` de `paths`, sin seguir enlaces. `None` si no
/// contesta. Que falte alguna ruta no es un fallo: su línea no aparece.
fn query(paths: &[&Path]) -> Option<String> {
    let stat = TOOL_DIRS
        .iter()
        .map(|dir| Path::new(dir).join("stat"))
        .find(|stat| stat.is_file())?;
    let mut child = user_manager_run()?
        .arg("--")
        .arg(stat)
        // Los nanosegundos salen de `%z`: el `stat` de uutils (Ubuntu) redondea `%.9Z`.
        .args(["-c", "%u %d %i %Z %z %n", "--"])
        .args(paths)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < QUERY_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(2));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(MAX_OUTPUT_BYTES)
        .read_to_string(&mut output)
        .ok()?;
    (!output.is_empty()).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: Object = Object {
        dev: 33,
        ino: 42,
        ctime: (1000, 7),
    };

    fn key() -> Key {
        ("/usr/bin/claude".into(), CLAUDE)
    }

    #[test]
    fn detects_whether_the_namespace_knows_root() {
        assert_eq!(maps_root("         0          0 4294967295\n"), Some(true));
        // El servicio de systemd de una persona: solo su usuario.
        assert_eq!(maps_root("      1000       1000          1\n"), Some(false));
        // Dentro hay un «0», pero es la propia persona, no root.
        assert_eq!(maps_root("0 1000 1\n1 100000 65536\n"), Some(false));
        assert_eq!(maps_root(""), None);
        assert_eq!(maps_root("0 cero 1\n"), None);
    }

    #[test]
    fn the_answer_only_counts_for_the_same_object() {
        let path = Path::new("/usr/bin/claude");
        let root = "0 33 256 900 2026-12-11 16:20:44.000000001 +0000 /\n0 33 42 1000 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude\n";
        assert_eq!(owner_in(root, path, CLAUDE), Some(0));
        for (what, output) in [
            (
                "otro inodo",
                "0 33 43 1000 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude\n",
            ),
            (
                "otro dispositivo",
                "0 34 42 1000 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude\n",
            ),
            (
                "otro segundo",
                "0 33 42 1001 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude\n",
            ),
            (
                "mismo segundo, otro instante",
                "0 33 42 1000 2026-12-11 16:20:44.000000008 +0000 /usr/bin/claude\n",
            ),
            (
                "fecha sin nanosegundos",
                "0 33 42 1000 2026-12-11 16:20:44 +0000 /usr/bin/claude\n",
            ),
            (
                "nanosegundos recortados",
                "0 33 42 1000 2026-12-11 16:20:44.7 +0000 /usr/bin/claude\n",
            ),
            (
                "fecha ilegible",
                "0 33 42 1000 2026-12-11 16:20:44.00000000x +0000 /usr/bin/claude\n",
            ),
            (
                "otra ruta",
                "0 33 42 1000 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude2\n",
            ),
            ("línea cortada", "0 33 42\n"),
            ("sin respuesta", ""),
        ] {
            assert_eq!(owner_in(output, path, CLAUDE), None, "{what}");
            let mut cache = Cache::default();
            assert_eq!(cache.owner(key(), |_| Some(output.into())), None, "{what}");
            assert!(cache.owners.is_empty(), "{what}: no se guarda");
        }
    }

    #[test]
    fn a_folder_delegated_to_someone_else_is_not_roots() {
        let mut cache = Cache::default();
        let delegated = "1001 33 42 1000 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude\n";
        assert_eq!(cache.owner(key(), |_| Some(delegated.into())), Some(1001));
        // Guardado para ese objeto: no se vuelve a preguntar.
        assert_eq!(cache.owner(key(), |_| unreachable!()), Some(1001));
        // Al cambiar el dueño cambia la fecha, aunque sea en el mismo segundo.
        let changed = Object {
            ctime: (1000, 8),
            ..CLAUDE
        };
        let root = "0 33 42 1000 2026-12-11 16:20:44.000000008 +0000 /usr/bin/claude\n";
        assert_eq!(
            cache.owner((key().0, changed), |_| Some(root.into())),
            Some(0)
        );
        assert_eq!(cache.owner(key(), |_| unreachable!()), Some(1001));
    }

    #[test]
    fn without_an_answer_nothing_is_trusted_and_the_manager_is_not_flooded() {
        let mut cache = Cache::default();
        assert_eq!(cache.owner(key(), |_| None), None);
        assert_eq!(cache.owner(key(), |_| unreachable!()), None);
        cache.failed = None;
        let root = "0 33 42 1000 2026-12-11 16:20:44.000000007 +0000 /usr/bin/claude\n";
        assert_eq!(cache.owner(key(), |_| Some(root.into())), Some(0));
    }

    #[test]
    fn paths_with_expansions_are_never_sent() {
        assert!(plain(Path::new("/opt/Mi programa/bin/codex")));
        for path in [
            "usr/bin",
            "/opt/$HOME",
            "/opt/%h",
            "/opt/a\nb",
            "/opt/\"a\"",
        ] {
            assert!(!plain(Path::new(path)), "{path:?}");
        }
    }

    #[test]
    fn a_visible_owner_is_never_attested() {
        // SAFETY: geteuid no recibe argumentos ni toca memoria de Rust.
        assert!(!hidden(unsafe { libc::geteuid() }));
        assert!(!hidden(0));
    }
}
