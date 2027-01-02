//! Lo que el daemon ve distinto por correr como servicio (#1648): las carpetas a las que llega y
//! el entorno gráfico de la sesión.
//!
//! `ProtectSystem=strict` deja de solo lectura todo lo que no sea la carpeta personal y
//! `PrivateTmp` le da un `/tmp` propio. El entorno gráfico lo publica el compositor en el gestor de
//! usuario, y al iniciar sesión puede hacerlo después de que arranque el daemon.

use std::path::{Component, Path, PathBuf};

/// Variables que necesita una ventana.
pub(crate) const GRAPHICAL: &[&str] = &["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum X11SocketState {
    Available,
    Absent,
    Indeterminate,
}

/// Por qué el servicio no puede trabajar en `path`, y qué hacer. `None` si puede o si el
/// daemon no está aislado.
pub(crate) fn folder_problem(path: &Path) -> Option<String> {
    private_tmp_problem(path).or_else(|| read_only_problem(path))
}

/// `path` está en el `/tmp` de la persona, que el servicio no ve.
pub(crate) fn private_tmp_problem(path: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").ok()?;
        let tmp = private_tmp(&mounts, &real_path(path))?;
        Some(format!(
            "omaBOT no llega a {}: por seguridad, su servicio tiene un {tmp} propio, distinto del \
             tuyo. Mueve el proyecto a tu carpeta personal y elige allí la carpeta.",
            path.display()
        ))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        None
    }
}

/// `path` sin enlaces, aunque desde aquí no se vea el destino: `canonicalize` fallaría con un enlace
/// al `/tmp` de la persona.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn real_path(path: &Path) -> PathBuf {
    let mut pending: Vec<_> = path
        .components()
        .map(|c| c.as_os_str().to_owned())
        .collect();
    pending.reverse();
    let mut real = PathBuf::new();
    let mut links = 0;
    while let Some(part) = pending.pop() {
        match Path::new(&part).components().next() {
            Some(Component::ParentDir) => {
                real.pop();
                continue;
            }
            Some(Component::CurDir) | None => continue,
            _ => {}
        }
        let next = real.join(&part);
        match std::fs::read_link(&next) {
            Ok(target) if links < 40 => {
                links += 1;
                // Un destino absoluto empieza por la raíz, que al unirla sustituye a `real`.
                pending.extend(target.components().rev().map(|c| c.as_os_str().to_owned()));
            }
            _ => real = next,
        }
    }
    real
}

/// ¿Es de solo lectura el propio sistema de ficheros de `path`? Lo que cierra `ProtectSystem` es
/// solo su montaje: las opciones del final de la línea siguen diciendo `rw`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn read_only_disk(mounts: &str, path: &Path) -> bool {
    mounts
        .lines()
        .filter_map(|line| {
            let (mount, disk) = line.split_once(" - ")?;
            let point = mount.split(' ').nth(4)?;
            let point = point.replace("\\040", " ").replace("\\011", "\t");
            path.starts_with(&point).then_some((point.len(), disk))
        })
        // Con la misma longitud, `max_by_key` se queda con el último, que tapa a los demás.
        .max_by_key(|(length, _)| *length)
        .and_then(|(_, disk)| disk.split(' ').nth(2))
        .is_some_and(|options| options.split(',').any(|option| option == "ro"))
}

/// La carpeta temporal privada que contiene `path`, según `/proc/self/mountinfo`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn private_tmp(mounts: &str, path: &Path) -> Option<&'static str> {
    ["/tmp", "/var/tmp"].into_iter().find(|tmp| {
        path.starts_with(tmp)
            // El último montaje tapa a los anteriores.
            && mounts
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split(' ').skip(3);
                    Some((fields.next()?, fields.next()?))
                })
                .rfind(|(_, point)| point == tmp)
                .is_some_and(|(root, _)| root.contains("/systemd-private-"))
    })
}

/// El servicio puede leer `path`, pero no escribir.
pub(crate) fn read_only_problem(path: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Access, access};
        if !omabot_engines::outside_is_hidden()
            || access(path, Access::WRITE_OK) != Err(rustix::io::Errno::ROFS)
        {
            return None;
        }
        let real = real_path(path);
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        if read_only_disk(&mounts, &real) {
            return Some(format!(
                "omaBOT no puede escribir en {}: ese disco está montado de solo lectura. Móntalo con \
                 escritura y reinicia omaBOT, o copia el proyecto a tu carpeta personal.",
                path.display()
            ));
        }
        let mut text = format!(
            "omaBOT no puede escribir en {}: por seguridad, su servicio solo escribe en tu carpeta \
             personal. Lo más sencillo es mover el proyecto a ella.",
            path.display()
        );
        // La ruta real: systemd no abre la escritura a través de un enlace.
        if let Some(line) = read_write_line(&real) {
            text.push_str(&format!(
                " Para dejarlo donde está, ejecuta en una terminal `systemctl --user edit \
                 omabotd`, escribe estas dos líneas y reinicia omaBOT con `systemctl --user \
                 restart omabotd`:\n[Service]\n{line}"
            ));
        }
        Some(text)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        None
    }
}

/// Carpetas del sistema que no se sugiere abrir a la escritura; tampoco las admite el instalador.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn system_folder(path: &Path) -> bool {
    path == Path::new("/") || ["/usr", "/etc"].iter().any(|dir| path.starts_with(dir))
}

/// Línea de systemd para `path`. Con el guion, un disco sin montar no impide arrancar. `None` si
/// llevaría algo que systemd interpreta.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn read_write_line(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if system_folder(path)
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '%' | '$' | '\\' | '"' | '\''))
    {
        return None;
    }
    Some(if text.contains(' ') {
        format!("ReadWritePaths=\"-{text}\"")
    } else {
        format!("ReadWritePaths=-{text}")
    })
}

/// [`GRAPHICAL`] para abrir una ventana ahora. El gestor de usuario puede conocer un escritorio
/// más reciente que el entorno heredado al lanzar el daemon desde una terminal.
pub(crate) async fn graphical_environment() -> Vec<(&'static str, std::ffi::OsString)> {
    #[cfg(target_os = "linux")]
    let manager = manager_environment().await.unwrap_or_default();
    #[cfg(not(target_os = "linux"))]
    let manager: Vec<String> = Vec::new();
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    graphical_values(&manager, |key| std::env::var_os(key), runtime.as_deref()).await
}

async fn graphical_values(
    manager: &[String],
    process: impl Fn(&str) -> Option<std::ffi::OsString>,
    runtime: Option<&Path>,
) -> Vec<(&'static str, std::ffi::OsString)> {
    graphical_values_with(
        manager,
        process,
        runtime,
        wayland_socket_usable,
        x11_socket_state,
    )
    .await
}

async fn graphical_values_with<F, Fut, X, XFut>(
    manager: &[String],
    process: impl Fn(&str) -> Option<std::ffi::OsString>,
    runtime: Option<&Path>,
    wayland_usable: F,
    x11_usable: X,
) -> Vec<(&'static str, std::ffi::OsString)>
where
    F: Fn(PathBuf) -> Fut,
    Fut: std::future::Future<Output = bool>,
    X: Fn(PathBuf) -> XFut,
    XFut: std::future::Future<Output = X11SocketState>,
{
    if !manager_has_screen(manager, runtime, wayland_usable).await {
        let mut selected: Vec<_> = GRAPHICAL
            .iter()
            .filter_map(|key| {
                process(key)
                    .filter(|value| !value.is_empty())
                    .map(|value| (*key, value))
            })
            .collect();
        if let Some(display) = selected
            .iter()
            .find(|(key, _)| *key == "DISPLAY")
            .and_then(|(_, value)| value.to_str())
            && let Some(socket) = local_x11_socket(display)
            && x11_usable(socket).await == X11SocketState::Absent
        {
            selected.retain(|(key, _)| *key != "DISPLAY" && *key != "XAUTHORITY");
        }
        return selected;
    }

    let mut selected: Vec<_> = GRAPHICAL
        .iter()
        .filter_map(|key| {
            variable(manager, key)
                .filter(|value| !value.is_empty())
                .map(|value| (*key, value.into()))
        })
        .collect();

    // A terminal can carry a custom X authority omitted by the manager. Reuse it only when
    // both environments identify the same X server.
    if let Some(display) = variable(manager, "DISPLAY").filter(|value| !value.is_empty())
        && !selected.iter().any(|(key, _)| *key == "XAUTHORITY")
        && process("DISPLAY")
            .and_then(|value| value.into_string().ok())
            .as_deref()
            == Some(display)
        && let Some(authority) = process("XAUTHORITY").filter(|value| !value.is_empty())
    {
        selected.push(("XAUTHORITY", authority));
    }
    selected
}

/// Identifica DISPLAY locales con el formato `:N[.pantalla]` o `unix/:N[.pantalla]`.
fn local_x11_socket(display: &str) -> Option<PathBuf> {
    let display = display.strip_prefix("unix/").unwrap_or(display);
    let display = display.strip_prefix(':')?;
    let (number, screen) = display
        .split_once('.')
        .map_or((display, None), |(number, screen)| (number, Some(screen)));
    let is_number =
        |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    if !is_number(number) || screen.is_some_and(|screen| !is_number(screen)) {
        return None;
    }
    Some(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
}

#[cfg(target_os = "linux")]
fn abstract_x11_address(path: &Path) -> Option<tokio::net::unix::SocketAddr> {
    use std::{os::linux::net::SocketAddrExt, os::unix::ffi::OsStrExt};

    std::os::unix::net::SocketAddr::from_abstract_name(path.as_os_str().as_bytes())
        .ok()
        .map(Into::into)
}

fn x11_probe_errors(
    filesystem: std::io::ErrorKind,
    abstract_socket: std::io::ErrorKind,
) -> X11SocketState {
    use std::io::ErrorKind;

    if matches!(
        filesystem,
        ErrorKind::NotFound | ErrorKind::ConnectionRefused
    ) && matches!(
        abstract_socket,
        ErrorKind::NotFound | ErrorKind::ConnectionRefused
    ) {
        X11SocketState::Absent
    } else {
        X11SocketState::Indeterminate
    }
}

/// Sondea las rutas X11 de filesystem y abstractas con un plazo total. No comprueba autenticación.
async fn x11_socket_state(path: PathBuf) -> X11SocketState {
    #[cfg(unix)]
    {
        const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
        x11_socket_state_with(
            || async {
                let filesystem_error = match tokio::net::UnixStream::connect(&path).await {
                    Ok(_) => return X11SocketState::Available,
                    Err(error) => error.kind(),
                };
                #[cfg(target_os = "linux")]
                {
                    let Some(address) = abstract_x11_address(&path) else {
                        return X11SocketState::Indeterminate;
                    };
                    match tokio::net::UnixStream::connect_addr(&address).await {
                        Ok(_) => X11SocketState::Available,
                        Err(error) => x11_probe_errors(filesystem_error, error.kind()),
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = filesystem_error;
                    X11SocketState::Indeterminate
                }
            },
            PROBE_TIMEOUT,
        )
        .await
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        X11SocketState::Available
    }
}

async fn x11_socket_state_with<F, Fut>(probe: F, timeout: std::time::Duration) -> X11SocketState
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = X11SocketState>,
{
    tokio::time::timeout(timeout, probe())
        .await
        .unwrap_or(X11SocketState::Indeterminate)
}

async fn manager_has_screen<F, Fut>(
    environment: &[String],
    runtime: Option<&Path>,
    wayland_usable: F,
) -> bool
where
    F: Fn(PathBuf) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    if variable(environment, "DISPLAY").is_some_and(|value| !value.is_empty()) {
        return true;
    }
    let Some(wayland) = variable(environment, "WAYLAND_DISPLAY").filter(|value| !value.is_empty())
    else {
        return false;
    };
    wayland_usable(runtime.unwrap_or(Path::new("/")).join(wayland)).await
}

/// Comprueba que Wayland apunta a un socket local con un servidor que acepta conexiones.
pub(crate) async fn wayland_socket_usable(path: PathBuf) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;

        const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);
        // Tokio ejecuta metadata en su pool bloqueante: el plazo cancela la espera del
        // executor, aunque una consulta del sistema de ficheros ya iniciada aún puede continuar.
        let Ok(Ok(metadata)) =
            tokio::time::timeout(PROBE_TIMEOUT, tokio::fs::metadata(&path)).await
        else {
            return false;
        };
        if !metadata.file_type().is_socket() {
            return false;
        }
        wayland_connect_with_timeout(tokio::net::UnixStream::connect(path), PROBE_TIMEOUT).await
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

async fn wayland_connect_with_timeout<T>(
    connect: impl std::future::Future<Output = std::io::Result<T>>,
    timeout: std::time::Duration,
) -> bool {
    matches!(tokio::time::timeout(timeout, connect).await, Ok(Ok(_)))
}

fn variable<'a>(environment: &'a [String], key: &str) -> Option<&'a str> {
    environment
        .iter()
        .find_map(|entry| entry.strip_prefix(key)?.strip_prefix('='))
}

/// ¿Es el proceso principal de una unidad? Lo que abre el escritorio también hereda variables de
/// systemd, así que se compara el PID que él anota.
#[cfg(target_os = "linux")]
pub(crate) fn is_service() -> bool {
    std::env::var("SYSTEMD_EXEC_PID").is_ok_and(|pid| pid == std::process::id().to_string())
}

/// El entorno del gestor de usuario, tal cual: por D-Bus no hay comillas que interpretar.
#[cfg(target_os = "linux")]
async fn manager_environment() -> Option<Vec<String>> {
    let ask = async {
        let bus = zbus::Connection::session().await.ok()?;
        let manager = zbus::Proxy::new(
            &bus,
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
        )
        .await
        .ok()?;
        manager
            .get_property::<Vec<String>>("Environment")
            .await
            .ok()
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), ask)
        .await
        .ok()
        .flatten()
}

/// ¿Hay un socket Wayland usable o un `DISPLAY` de X11?
#[cfg(target_os = "linux")]
pub(crate) async fn has_display(environment: &[(&str, std::ffi::OsString)]) -> bool {
    for (key, value) in environment {
        match *key {
            "WAYLAND_DISPLAY" => {
                let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
                if wayland_socket_usable(Path::new(&runtime).join(value)).await {
                    return true;
                }
            }
            "DISPLAY" => return true,
            _ => {}
        }
    }
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::service_test;

    #[test]
    fn a_private_tmp_is_told_from_the_shared_one() {
        let shared = "101 34 0:57 / /tmp rw,nosuid shared:167 - tmpfs tmpfs rw\n";
        let private = format!(
            "{shared}1514 1493 0:57 /systemd-private-0a-omabotd.service-uH/tmp /tmp rw - tmpfs tmpfs rw\n"
        );
        let demo = Path::new("/tmp/demo");
        assert_eq!(private_tmp(shared, demo), None);
        assert_eq!(private_tmp(&private, demo), Some("/tmp"));
        assert_eq!(private_tmp(&private, Path::new("/var/tmp/demo")), None);
        assert_eq!(private_tmp(&private, Path::new("/tmpo/demo")), None);
        assert_eq!(private_tmp("", demo), None);
    }

    #[test]
    fn the_suggested_line_is_only_given_when_systemd_reads_it_as_is() {
        let line = |path: &str| read_write_line(Path::new(path));
        assert_eq!(
            line("/mnt/datos/web").as_deref(),
            Some("ReadWritePaths=-/mnt/datos/web")
        );
        assert_eq!(
            line("/mnt/mis datos").as_deref(),
            Some("ReadWritePaths=\"-/mnt/mis datos\"")
        );
        for path in [
            "/",
            "/usr/src/web",
            "/etc",
            "/mnt/50%h",
            "/mnt/$x",
            "/mnt/a\"b",
            "/mnt/a\nb",
        ] {
            assert_eq!(line(path), None, "{path:?}");
        }
    }

    #[test]
    fn links_are_followed_even_to_what_cannot_be_seen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let link = |target: &str, name: &str| {
            std::os::unix::fs::symlink(target, root.join(name)).unwrap();
        };
        link("/no-se-ve/demo", "lejos");
        link("lejos/../otro", "cadena");
        link("bucle", "bucle");
        let real = |name: &str| real_path(&root.join(name));
        assert_eq!(real("lejos/web"), Path::new("/no-se-ve/demo/web"));
        assert_eq!(real("cadena"), Path::new("/no-se-ve/otro"));
        assert_eq!(real("./x/../y"), root.join("y"));
        assert_eq!(real("bucle"), root.join("bucle"));
    }

    #[test]
    fn a_read_only_disk_is_told_from_the_protection_of_the_service() {
        let mounts = "1 0 0:1 / / ro - btrfs /dev/a rw,ssd\n\
                      2 1 0:2 / /mnt/datos ro shared:3 - ext4 /dev/b rw\n\
                      3 1 0:3 / /mnt/mis\\040fotos ro - iso9660 /dev/c ro,uid=0\n";
        let read_only = |path: &str| read_only_disk(mounts, Path::new(path));
        assert!(!read_only("/srv/web") && !read_only("/mnt/datos/web"));
        assert!(read_only("/mnt/mis fotos/2026"));
        assert!(!read_only("/mnt/mis"));
    }

    #[test]
    fn variables_are_matched_by_their_whole_name() {
        let environment = ["WAYLAND_DISPLAY=wayland-1", "DISPLAY=:0=1"].map(str::to_owned);
        assert_eq!(variable(&environment, "DISPLAY"), Some(":0=1"));
        assert_eq!(variable(&environment, "WAYLAND_DISPLAY"), Some("wayland-1"));
        assert_eq!(variable(&environment, "XAUTHORITY"), None);
    }

    #[test]
    fn only_unambiguous_local_x11_displays_are_probed() {
        assert_eq!(
            local_x11_socket(":0"),
            Some(PathBuf::from("/tmp/.X11-unix/X0"))
        );
        assert_eq!(
            local_x11_socket("unix/:12.1"),
            Some(PathBuf::from("/tmp/.X11-unix/X12"))
        );
        for display in [
            "localhost:0",
            "host:0",
            "wayland-1",
            ":",
            ":x",
            ":0junk",
            ":0.",
            ":0.bad",
            ":0.1.2",
        ] {
            assert_eq!(local_x11_socket(display), None, "{display:?}");
        }
    }

    #[tokio::test]
    async fn a_missing_or_non_socket_x11_path_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            x11_socket_state(dir.path().join("missing")).await,
            X11SocketState::Absent
        );
        let path = dir.path().join("ordinary-file");
        std::fs::write(&path, "not a socket").unwrap();
        assert_eq!(x11_socket_state(path).await, X11SocketState::Absent);
    }

    #[tokio::test]
    #[ignore = "requiere bind de socket Unix; se ejecuta explícitamente en CI de Rust"]
    async fn an_x11_filesystem_or_abstract_socket_must_accept_connections() {
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let filesystem_path = dir.path().join("X0");
        let listener =
            UnixListener::bind(&filesystem_path).expect("socket fixture requires bind permission");
        assert_eq!(
            x11_socket_state(filesystem_path.clone()).await,
            X11SocketState::Available
        );
        drop(listener);
        assert_eq!(
            x11_socket_state(filesystem_path).await,
            X11SocketState::Absent
        );

        #[cfg(target_os = "linux")]
        {
            let abstract_path = dir.path().join("X1");
            assert!(!abstract_path.exists());
            let address = abstract_x11_address(&abstract_path).unwrap();
            let listener = tokio::net::UnixListener::bind_addr(&address)
                .expect("abstract socket fixture requires bind permission");
            assert!(!abstract_path.exists());
            assert_eq!(
                x11_socket_state(abstract_path.clone()).await,
                X11SocketState::Available
            );
            drop(listener);
            assert_eq!(
                x11_socket_state(abstract_path).await,
                X11SocketState::Absent
            );
        }
    }

    #[tokio::test]
    async fn an_indeterminate_x11_probe_error_keeps_terminal_display_and_authority() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":91".into()),
            "XAUTHORITY" => Some("/terminal/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &[],
                process,
                None,
                |_| async { true },
                |_| async {
                    x11_socket_state_with(
                        || async {
                            x11_probe_errors(
                                std::io::ErrorKind::PermissionDenied,
                                std::io::ErrorKind::ConnectionRefused,
                            )
                        },
                        std::time::Duration::from_secs(1),
                    )
                    .await
                },
            )
            .await,
            vec![
                ("DISPLAY", ":91".into()),
                ("XAUTHORITY", "/terminal/authority".into()),
            ]
        );
    }

    #[tokio::test]
    async fn a_timed_out_x11_probe_keeps_terminal_display_and_authority() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":91".into()),
            "XAUTHORITY" => Some("/terminal/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &[],
                process,
                None,
                |_| async { true },
                |_| async {
                    x11_socket_state_with(
                        || async { std::future::pending::<X11SocketState>().await },
                        std::time::Duration::from_millis(1),
                    )
                    .await
                },
            )
            .await,
            vec![
                ("DISPLAY", ":91".into()),
                ("XAUTHORITY", "/terminal/authority".into()),
            ]
        );
    }

    #[tokio::test]
    async fn current_desktop_values_do_not_mix_with_a_terminal_environment() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":old".into()),
            "WAYLAND_DISPLAY" => Some("old-session-wayland".into()),
            "XAUTHORITY" => Some("/old/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["DISPLAY=:current".into()],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![("DISPLAY", ":current".into()),]
        );
    }

    #[tokio::test]
    async fn current_desktop_display_and_wayland_are_kept_without_old_authority() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":old".into()),
            "WAYLAND_DISPLAY" => Some("wayland-old".into()),
            "XAUTHORITY" => Some("/old/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &[
                    "DISPLAY=:current".into(),
                    "WAYLAND_DISPLAY=wayland-current".into()
                ],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![
                ("DISPLAY", ":current".into()),
                ("WAYLAND_DISPLAY", "wayland-current".into()),
            ]
        );
    }

    #[tokio::test]
    async fn an_empty_manager_display_falls_back_to_the_terminal_session() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":current".into()),
            "XAUTHORITY" => Some("/current/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["DISPLAY=".into()],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![
                ("DISPLAY", ":current".into()),
                ("XAUTHORITY", "/current/authority".into()),
            ]
        );
    }

    #[tokio::test]
    async fn an_unavailable_manager_uses_the_terminal_environment_as_a_whole() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":current".into()),
            "WAYLAND_DISPLAY" => Some("wayland-1".into()),
            "XAUTHORITY" => Some("/current/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &[],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![
                ("DISPLAY", ":current".into()),
                ("WAYLAND_DISPLAY", "wayland-1".into()),
                ("XAUTHORITY", "/current/authority".into()),
            ]
        );
    }

    #[tokio::test]
    async fn an_unavailable_manager_drops_stale_local_x11_but_keeps_terminal_wayland() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":91".into()),
            "WAYLAND_DISPLAY" => Some("wayland-live".into()),
            "XAUTHORITY" => Some("/terminal/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &[],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Absent },
            )
            .await,
            vec![("WAYLAND_DISPLAY", "wayland-live".into())]
        );
    }

    #[tokio::test]
    async fn an_indeterminate_local_x11_probe_preserves_the_terminal_session() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":91".into()),
            "XAUTHORITY" => Some("/terminal/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &[],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Indeterminate },
            )
            .await,
            vec![
                ("DISPLAY", ":91".into()),
                ("XAUTHORITY", "/terminal/authority".into()),
            ]
        );
    }

    #[tokio::test]
    async fn a_stale_manager_wayland_does_not_hide_terminal_x11() {
        let runtime = tempfile::tempdir().unwrap();
        let process = |key: &str| match key {
            "DISPLAY" => Some(":current".into()),
            "XAUTHORITY" => Some("/current/authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["WAYLAND_DISPLAY=wayland-old".into()],
                process,
                Some(runtime.path()),
                |_| async { false },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![
                ("DISPLAY", ":current".into()),
                ("XAUTHORITY", "/current/authority".into()),
            ]
        );
    }

    #[tokio::test]
    async fn a_missing_or_non_socket_manager_wayland_does_not_hide_terminal_x11() {
        let runtime = tempfile::tempdir().unwrap();
        let process = |key: &str| match key {
            "DISPLAY" => Some(":current".into()),
            "XAUTHORITY" => Some("/current/authority".into()),
            _ => None,
        };
        std::fs::write(runtime.path().join("ordinary-file"), "not a socket").unwrap();

        for wayland in ["missing-socket", "ordinary-file"] {
            assert_eq!(
                graphical_values_with(
                    &[format!("WAYLAND_DISPLAY={wayland}")],
                    process,
                    Some(runtime.path()),
                    |_| async { false },
                    |_| async { X11SocketState::Available },
                )
                .await,
                vec![
                    ("DISPLAY", ":current".into()),
                    ("XAUTHORITY", "/current/authority".into()),
                ],
                "manager Wayland path {wayland:?} must not hide terminal X11"
            );
        }
    }

    #[tokio::test]
    #[ignore = "requiere bind de socket Unix; se ejecuta explícitamente en CI de Rust"]
    async fn a_wayland_socket_without_a_server_does_not_hide_terminal_x11() {
        use std::os::unix::net::UnixListener;

        let runtime = tempfile::tempdir().unwrap();
        let socket = runtime.path().join("abandoned-socket");
        let listener =
            UnixListener::bind(&socket).expect("socket fixture requires bind permission");
        drop(listener);

        let process = |key: &str| match key {
            "DISPLAY" => Some(":current".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["WAYLAND_DISPLAY=abandoned-socket".into()],
                process,
                Some(runtime.path()),
                |_| async { false },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![("DISPLAY", ":current".into())]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_timeout_is_treated_as_an_unavailable_wayland_session() {
        let never_connects = std::future::pending::<std::io::Result<()>>();
        assert!(
            !wayland_connect_with_timeout(never_connects, std::time::Duration::from_secs(30)).await
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_timed_out_wayland_probe_falls_back_to_terminal_x11() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":terminal".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["WAYLAND_DISPLAY=queued-wayland".into()],
                process,
                None,
                |_| async {
                    let never_connects = std::future::pending::<std::io::Result<()>>();
                    wayland_connect_with_timeout(never_connects, std::time::Duration::from_secs(1))
                        .await
                },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![("DISPLAY", ":terminal".into())]
        );
    }

    #[tokio::test]
    async fn a_permission_error_is_not_treated_as_a_real_wayland_socket() {
        let denied =
            async { Err::<(), _>(std::io::Error::from(std::io::ErrorKind::PermissionDenied)) };
        assert!(!wayland_connect_with_timeout(denied, std::time::Duration::from_secs(1)).await);
        let process = |key: &str| match key {
            "DISPLAY" => Some(":terminal".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["WAYLAND_DISPLAY=denied-wayland".into()],
                process,
                None,
                |_| async { false },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![("DISPLAY", ":terminal".into())]
        );
    }

    #[tokio::test]
    async fn a_custom_authority_is_kept_for_the_same_x11_display() {
        let process = |key: &str| match key {
            "DISPLAY" => Some(":current".into()),
            "XAUTHORITY" => Some("/current/custom-authority".into()),
            _ => None,
        };
        assert_eq!(
            graphical_values_with(
                &["DISPLAY=:current".into()],
                process,
                None,
                |_| async { true },
                |_| async { X11SocketState::Available },
            )
            .await,
            vec![
                ("DISPLAY", ":current".into()),
                ("XAUTHORITY", "/current/custom-authority".into()),
            ]
        );
    }

    /// Una variable inventada en el gestor de usuario tocaría la sesión de la persona: se comprueba
    /// con lo que ya publica.
    #[test]
    fn the_service_sees_the_session_and_explains_the_folders() {
        let Some(shared) = service_test::shared_dir() else {
            return;
        };
        let read_only = shared.path().to_str().unwrap();
        let outside = tempfile::tempdir_in("/tmp").unwrap();
        // Los mismos sitios a través de un enlace.
        let links = tempfile::tempdir_in(std::env::var("XDG_RUNTIME_DIR").unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), links.path().join("tmp")).unwrap();
        std::os::unix::fs::symlink(shared.path(), links.path().join("lectura")).unwrap();
        let session = service_test::systemctl(&["show-environment"]).unwrap();
        let expected = session
            .lines()
            .find_map(|line| line.strip_prefix("WAYLAND_DISPLAY="))
            .unwrap_or_default();
        service_test::run(
            "service_view::tests::inside_the_service",
            &[
                ("OB_TMP", outside.path().to_str().unwrap()),
                ("OB_ENLACES", links.path().to_str().unwrap()),
                ("OB_WAYLAND", expected),
                ("OB_LECTURA", read_only),
                // Como si el compositor aún no hubiera arrancado, o fuera el de otra sesión.
                ("WAYLAND_DISPLAY", "wayland-de-otra-sesion"),
            ],
            &[format!("ReadOnlyPaths={read_only}")],
        );
    }

    #[tokio::test]
    #[ignore = "la ejecuta la anterior dentro del servicio"]
    async fn inside_the_service() {
        if !service_test::inside() {
            return;
        }
        let tmp = PathBuf::from(std::env::var_os("OB_TMP").unwrap());
        assert!(!tmp.exists());
        let why = folder_problem(&tmp).unwrap();
        assert!(
            why.contains("propio") && why.contains("carpeta personal"),
            "{why}"
        );

        let read_only = PathBuf::from(std::env::var_os("OB_LECTURA").unwrap());
        let why = folder_problem(&read_only).unwrap();
        let line = format!("[Service]\nReadWritePaths=-{}", read_only.display());
        assert!(why.ends_with(&line), "{why}");
        let links = PathBuf::from(std::env::var_os("OB_ENLACES").unwrap());
        assert!(
            folder_problem(&links.join("tmp"))
                .unwrap()
                .contains("propio")
        );
        let why = folder_problem(&links.join("lectura")).unwrap();
        assert!(why.ends_with(&line), "{why}");
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(folder_problem(&home), None);

        assert!(is_service());
        let wayland = std::env::var_os("OB_WAYLAND").unwrap();
        if !wayland.is_empty() {
            let environment = graphical_environment().await;
            assert!(
                environment.contains(&("WAYLAND_DISPLAY", wayland)),
                "{environment:?}"
            );
        }
    }
}
