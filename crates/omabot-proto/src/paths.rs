//! Rutas compartidas entre el daemon y los clientes.
//!
//! Solo usa variables de entorno y `std` para que el cliente arranque sin coste extra.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static PROFILE: OnceLock<String> = OnceLock::new();

/// Lee una opción global inicial. Solo los binarios la seleccionan al arrancar.
pub fn take_profile_arg(args: &[String]) -> Result<&[String], String> {
    if args.first().map(String::as_str) != Some("--profile") {
        return Ok(args);
    }
    let name = args.get(1).ok_or("falta el nombre después de --profile")?;
    if !valid_profile(name) {
        return Err("perfil no válido: usa de 1 a 24 letras minúsculas ASCII o dígitos, con guiones solo en medio".into());
    }
    PROFILE
        .set(format!("omabot-{name}"))
        .map_err(|_| "el perfil ya está seleccionado")?;
    Ok(&args[2..])
}

fn valid_profile(name: &str) -> bool {
    let bytes = name.as_bytes();
    let alnum = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (1..=24).contains(&bytes.len())
        && bytes.first().is_some_and(alnum)
        && bytes.last().is_some_and(alnum)
        && bytes.iter().all(|b| alnum(b) || *b == b'-')
}

pub fn has_profile() -> bool {
    PROFILE.get().is_some()
}

/// Nombre del directorio de datos, estado y configuración de la instancia.
pub fn instance_name() -> &'static str {
    PROFILE.get().map_or("omabot", String::as_str)
}

pub fn is_profile_namespace(name: &str) -> bool {
    name.strip_prefix("omabot-").is_some_and(valid_profile)
}

/// Variable que fuerza la ruta del socket (tests, varias instancias).
pub const ENV_SOCKET: &str = "OMABOT_SOCKET";

/// Nombre del fichero de socket dentro del directorio de ejecución.
pub const SOCKET_FILE: &str = "omabotd.sock";

/// Ruta del socket del daemon.
///
/// Con perfil explícito no se usa `OMABOT_SOCKET`. Sin perfil, el orden es:
/// `$OMABOT_SOCKET` → `$XDG_RUNTIME_DIR/omabot/omabotd.sock` →
/// `<tmp>/omabot-<usuario>/omabotd.sock`.
pub fn socket_path() -> PathBuf {
    if !has_profile()
        && let Some(p) = non_empty_env(ENV_SOCKET)
    {
        return PathBuf::from(p);
    }
    runtime_dir().join(SOCKET_FILE)
}

/// Socket de las herramientas de los bots (#113), junto al principal `socket`: por él el puente
/// `omabotd mcp` solo puede listar y llamar herramientas. Sale siempre del principal, así que
/// cada instancia tiene el suyo aunque compartan directorio.
pub fn tools_socket_path(socket: &Path) -> PathBuf {
    let mut path = socket.as_os_str().to_os_string();
    path.push(".mcp");
    path.into()
}

/// Cerrojo que reserva el nombre de un socket del daemon, sea el principal o el de herramientas.
pub fn socket_lock_path(socket: &Path) -> PathBuf {
    let mut path = socket.as_os_str().to_os_string();
    path.push(".lock");
    path.into()
}

/// Todos los ficheros de ejecución del daemon cuyo socket principal es `socket`: los dos sockets
/// y sus cerrojos.
pub fn daemon_socket_files(socket: &Path) -> [PathBuf; 4] {
    let tools = tools_socket_path(socket);
    [
        socket.to_owned(),
        socket_lock_path(socket),
        socket_lock_path(&tools),
        tools,
    ]
}

/// Variable que fuerza la ruta del socket de la app de escritorio.
pub const ENV_APP_SOCKET: &str = "OMABOT_APP_SOCKET";

/// Nombre del socket de la app de escritorio (instancia única y enlaces `omabot://`).
pub const APP_SOCKET_FILE: &str = "omabot-app.sock";

/// Socket de la app de escritorio: por él, `omabot rapido` y un segundo arranque de la app
/// (un enlace `omabot://` abierto con `xdg-open`) le pasan el enlace a la app que ya corre.
///
/// Orden: `$OMABOT_APP_SOCKET` → junto al socket del daemon ([`socket_path`]). Así la app de
/// desarrollo (`scripts/dev.sh`, con su `OMABOT_SOCKET`) no se cruza con la instalada.
pub fn app_socket_path() -> PathBuf {
    if let Some(p) = non_empty_env(ENV_APP_SOCKET) {
        return PathBuf::from(p);
    }
    socket_path().with_file_name(APP_SOCKET_FILE)
}

/// Directorio de ejecución (socket y cerrojo de instancia única).
pub fn runtime_dir() -> PathBuf {
    if has_profile() {
        profile_runtime_parent().join(instance_name())
    } else {
        default_runtime_dir()
    }
}

pub fn default_runtime_dir() -> PathBuf {
    if let Some(p) = non_empty_env("XDG_RUNTIME_DIR") {
        return PathBuf::from(p).join("omabot");
    }
    // Sin XDG_RUNTIME_DIR (macOS, sesiones sin logind): un directorio por usuario en tmp.
    let user = non_empty_env("USER")
        .or_else(|| non_empty_env("USERNAME"))
        .unwrap_or_else(|| "user".into());
    std::env::temp_dir().join(format!("omabot-{user}"))
}

pub fn profile_runtime_parent() -> PathBuf {
    non_empty_env("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_runtime_dir)
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// Directorio de estado de omaBOT: `$XDG_STATE_HOME/omabot` (si es absoluto) o
/// `~/.local/state/omabot`. Ahí viven los logs (`logs/`), los informes de pánico
/// (`crashes/`) y los informes de fallo de `omabot bugreport` (`bugreports/`).
pub fn state_dir() -> Option<PathBuf> {
    Some(state_base()?.join(instance_name()))
}

pub fn state_base() -> Option<PathBuf> {
    non_empty_env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home_dir().map(|h| h.join(".local").join("state")))
}

/// Informes de pánico del daemon (#27).
pub fn crashes_dir() -> Option<PathBuf> {
    state_dir().map(|d| d.join("crashes"))
}

/// `$HOME`, si está definido y es absoluto.
pub fn home_dir() -> Option<PathBuf> {
    non_empty_env("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// Sustituye el directorio personal `home` por `~` en `text`, solo cuando es la ruta entera
/// (`/home/ana/x` → `~/x`, pero `/home/anabel` queda igual). Para informes que la persona
/// puede compartir: sin su nombre de usuario ni la ruta de su casa.
pub fn tilde_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(home) {
        let after = &rest[i + home.len()..];
        let whole = after
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')));
        out.push_str(&rest[..i]);
        out.push_str(if whole { "~" } else { home });
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_is_a_short_path_component() {
        for valid in ["dev", "1", "experimento-2", "abcdefghijklmnopqrstuvwx"] {
            assert!(valid_profile(valid), "{valid}");
        }
        for invalid in [
            "",
            "-dev",
            "dev-",
            "A",
            "á",
            ".",
            "..",
            "a..b",
            "a/b",
            "a\\b",
            "a_b",
            "a b",
            "abcdefghijklmnopqrstuvwxy",
        ] {
            assert!(!valid_profile(invalid), "{invalid}");
        }
    }

    #[test]
    fn tilde_home_only_replaces_whole_paths() {
        let home = "/home/ana";
        assert_eq!(
            tilde_home("abre /home/ana/x y /home/ana", home),
            "abre ~/x y ~"
        );
        assert_eq!(tilde_home("/home/anabel/x", home), "/home/anabel/x");
        assert_eq!(tilde_home("«/home/ana»", "/home/ana/"), "«~»");
        assert_eq!(tilde_home("sin rutas", ""), "sin rutas");
        assert_eq!(tilde_home("/", "/"), "/");
    }
}
