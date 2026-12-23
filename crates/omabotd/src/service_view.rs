//! Lo que el daemon ve distinto por correr como servicio (#1648): las carpetas a las que llega y
//! el entorno gráfico de la sesión.
//!
//! `ProtectSystem=strict` deja de solo lectura todo lo que no sea la carpeta personal y
//! `PrivateTmp` le da un `/tmp` propio. El entorno gráfico lo publica el compositor en el gestor de
//! usuario, y al iniciar sesión puede hacerlo después de que arranque el daemon.

use std::path::{Component, Path, PathBuf};

/// Variables que necesita una ventana.
pub(crate) const GRAPHICAL: &[&str] = &["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];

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

/// [`GRAPHICAL`] para abrir una ventana ahora. Si el daemon es un servicio manda lo que diga el
/// gestor de usuario en este momento; lo que no diga, y todo lo demás, sale de su entorno.
pub(crate) async fn graphical_environment() -> Vec<(&'static str, std::ffi::OsString)> {
    #[cfg(target_os = "linux")]
    let manager = if is_service() {
        manager_environment().await.unwrap_or_default()
    } else {
        Vec::new()
    };
    #[cfg(not(target_os = "linux"))]
    let manager: Vec<String> = Vec::new();
    GRAPHICAL
        .iter()
        .filter_map(|key| {
            let value = variable(&manager, key)
                .map(Into::into)
                .or_else(|| std::env::var_os(key))?;
            (!value.is_empty()).then_some((*key, value))
        })
        .collect()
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

/// ¿Existe el socket de Wayland o hay un `DISPLAY` de X11?
#[cfg(target_os = "linux")]
pub(crate) fn has_display(environment: &[(&str, std::ffi::OsString)]) -> bool {
    environment.iter().any(|(key, value)| match *key {
        "WAYLAND_DISPLAY" => {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
            Path::new(&runtime).join(value).exists()
        }
        "DISPLAY" => true,
        _ => false,
    })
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
