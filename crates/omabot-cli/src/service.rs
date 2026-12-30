//! `omabot service`: instala y gestiona la unidad systemd de usuario de omabotd (#96).
//!
//! La unidad instalada empieza por una marca con la suma de su contenido. Así se distingue la
//! que generó omaBOT de una que ha cambiado la persona, que nunca se pisa ni se borra sin
//! `--forzar` (y entonces queda una copia). `systemctl` se inyecta: los tests no tocan la
//! sesión real.
//!
//! Todo se hace desde la carpeta ya abierta ([`UnitDir`]), sin seguir enlaces, y con renombrados
//! que no reemplazan: lo que aparezca o cambie entre la comprobación y la escritura se respeta.

use std::ffi::OsString;
use std::fmt::Write as FmtWrite;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{
    AtFlags, CWD, Mode, OFlags, RenameFlags, fstat, mkdirat, openat, renameat_with, statat,
    unlinkat,
};
use rustix::io::Errno;

use super::Res;

const TEMPLATE: &str = include_str!("../../../packaging/systemd/omabotd.service");
const UNIT: &str = "omabotd.service";
const MARK: &str = "# omabot-service: v1 ";
const HELP: &str =
    "uso: omabot service install|renovar|enable|status|uninstall (omabot service --help)";

/// Ejecuta `systemctl --user` con esos argumentos y devuelve su salida.
type Systemctl<'a> = &'a mut dyn FnMut(&[&str]) -> Res<String>;

/// Lo que depende del entorno: los tests lo apuntan a un directorio temporal.
struct Env {
    /// `$XDG_CONFIG_HOME` o `~/.config`.
    config: PathBuf,
    /// Directorio del `omabot` en marcha: ahí se busca primero `omabotd`.
    bin_dir: Option<PathBuf>,
    path: Option<OsString>,
    /// Cómo escribir `omabot` en las órdenes que se enseñan ([`crate::program::name`]).
    omabot: String,
}

impl Env {
    fn real() -> Res<Self> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| omabot_proto::paths::home_dir().map(|h| h.join(".config")))
            .ok_or("no hay $HOME ni $XDG_CONFIG_HOME: no sé dónde va la unidad")?;
        Ok(Self {
            config,
            bin_dir: std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf)),
            path: std::env::var_os("PATH"),
            omabot: crate::program::name(),
        })
    }

    fn unit(&self) -> PathBuf {
        self.config.join("systemd").join("user").join(UNIT)
    }
}

pub fn cmd_service(args: &[String]) -> Res<()> {
    println!("{}", run(args, &Env::real()?, &mut user_systemctl)?);
    Ok(())
}

fn user_systemctl(args: &[&str]) -> Res<String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("no se pudo ejecutar systemctl: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(format!(
        "systemctl --user {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

pub fn cmd_uninstall(args: &[String]) -> Res<()> {
    let mode = uninstall_options(args, omabot_proto::paths::has_profile())?;
    let data = crate::data_dir();
    let env = Env::real()?;
    let out = match mode {
        Uninstall::KeepData => uninstall_preserving(&env, &data, &mut user_systemctl)?,
        Uninstall::Preview => format!(
            "{}\n{}",
            purge_preview(&env, &data),
            crate::purge::preview_system(&purge_world(data))
        ),
        Uninstall::Purge => {
            let mut service = PurgeService {
                env,
                systemctl: &mut user_systemctl,
            };
            crate::purge::run(&purge_world(data), &mut Terminal, &mut service)?
        }
    };
    println!("{out}");
    if mode != Uninstall::Preview {
        println!(
            "Los programas y el icono se conservan. Para quitarlos, ejecuta ./install.sh --uninstall desde un paquete de omaBOT."
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Uninstall {
    KeepData,
    Preview,
    Purge,
}

#[cfg(test)]
#[path = "purge/interactive.rs"]
mod interactive;

/// Las rutas de la cuenta real. Las pruebas montan las suyas en una carpeta temporal.
fn purge_world(data: PathBuf) -> crate::purge::World {
    #[cfg(test)]
    let proc_root = interactive::sandbox_proc(&data);
    #[cfg(not(test))]
    let proc_root = PathBuf::from("/proc");
    let home = omabot_proto::paths::home_dir();
    crate::purge::World {
        data,
        trash: dirs::data_dir().map(|base| base.join("Trash")),
        protected: protected_directories(home.as_deref()),
        socket: omabot_proto::paths::socket_path(),
        proc_root,
        retained: purge_retained_paths(home.as_deref()),
        omabot: crate::program::name(),
    }
}

fn purge_retained_paths(home: Option<&Path>) -> Vec<(PathBuf, String)> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(".config")))
        .map(|root| root.join(omabot_proto::paths::instance_name()));
    let mut paths: Vec<PathBuf> = config.into_iter().collect();
    paths.extend(omabot_proto::paths::state_dir());
    paths.push(omabot_proto::paths::runtime_dir());
    paths.sort();
    paths.dedup();
    paths
        .into_iter()
        .map(|path| {
            let status = ownership_preview_status(&path, home);
            (path, status)
        })
        .collect()
}

struct Terminal;

impl crate::purge::Console for Terminal {
    fn is_terminal(&self) -> bool {
        use std::io::IsTerminal as _;
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
    }

    fn say(&mut self, text: &str) {
        println!("{text}");
    }

    fn ask(&mut self, prompt: &str) -> Res<Option<String>> {
        print!("{prompt}");
        let mut line = String::new();
        let read = std::io::stdout()
            .flush()
            .and_then(|()| std::io::stdin().read_line(&mut line))
            .map_err(|e| format!("leyendo la respuesta: {e}"))?;
        Ok((read > 0).then(|| line.trim().to_owned()))
    }
}

struct PurgeService<'a> {
    env: Env,
    systemctl: Systemctl<'a>,
}

impl crate::purge::Service for PurgeService<'_> {
    fn verify(&mut self, data: &Path) -> Res<()> {
        let (dir, current) = installed(&self.env)?;
        match &current {
            Installed::Missing => {
                // Puede venir de otra carpeta de systemd: solo él sabe si hay un servicio.
                let unknown = |why: String| {
                    format!(
                        "no se puede confirmar si hay un servicio omabotd ni qué carpeta de datos \
                         usa, así que no se mueve nada: {why}"
                    )
                };
                let p = Properties::query(self.systemctl).map_err(unknown)?;
                return match p.get("LoadState") {
                    "" => Err(unknown("systemd no dice si existe".into())),
                    "not-found" => match p.verified_stopped().map_err(unknown)? {
                        true => Ok(()),
                        false => Err(crate::purge::running()),
                    },
                    _ if dir.is_some_and(|d| cut_removals(&d).is_ok_and(|c| !c.is_empty())) => Err(
                        "una retirada anterior del servicio se quedó a medias: no se mueve nada. \
                         Termínala con omabot uninstall"
                            .into(),
                    ),
                    _ => Err(format!(
                        "systemd tiene un servicio omabotd que no instaló omaBOT y no se sabe qué \
                         datos usa: no se mueve nada. Míralo con systemctl --user cat omabotd{}",
                        match p.get("FragmentPath") {
                            "" => String::new(),
                            path => format!(" ({path})"),
                        }
                    )),
                };
            }
            Installed::Untouched(..) => {}
            Installed::Modified(_) | Installed::NotAFile => {
                return Err(format!(
                    "{} no es la unidad que instaló omaBOT y podría volver a arrancarlo: no se \
                     mueve nada. Quítala antes con {} service uninstall --forzar o con \
                     systemctl --user disable omabotd",
                    self.env.unit().display(),
                    self.env.omabot
                ));
            }
        }
        if !Properties::query(self.systemctl)?.verified_stopped()? {
            return Err(crate::purge::running());
        }
        let used = service_data_dir(&current, self.systemctl).map_err(|why| {
            format!(
                "no se puede confirmar qué carpeta de datos usa el servicio, así que no se mueve \
                 nada: {why}"
            )
        })?;
        if used != data {
            return Err(format!(
                "el servicio usa los datos de {used:?}, pero esta terminal apunta a {data:?}: no se \
                 mueve nada. Haz que coincidan (OMABOT_DATA_DIR, XDG_DATA_HOME y HOME) y repite la \
                 orden."
            ));
        }
        Ok(())
    }

    fn remove(&mut self) -> Res<String> {
        // Ya está parado: si hubiera vuelto a arrancar, se niega en vez de pararlo.
        let out = uninstall(&self.env, false, StopPolicy::Refuse, self.systemctl)?;
        Ok(out.lines().next().unwrap_or_default().to_owned())
    }
}

fn uninstall_options(args: &[String], profile: bool) -> Res<Uninstall> {
    let mode = match args {
        [] => Uninstall::KeepData,
        [purge, simulate] if purge == "--purge" && simulate == "--simular" => Uninstall::Preview,
        [purge] if purge == "--purge" => Uninstall::Purge,
        [simulate] if simulate == "--simular" => {
            return Err("--simular solo se usa junto con --purge".into());
        }
        [opt, ..] => {
            return Err(format!(
                "opción no admitida: {opt:?}. Consulta omabot uninstall --help"
            ));
        }
    };
    if profile {
        return Err("omabot uninstall solo gestiona el servicio del perfil por defecto".into());
    }
    Ok(mode)
}

fn purge_preview(env: &Env, data: &Path) -> String {
    let home = omabot_proto::paths::home_dir();
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    let state_root = omabot_proto::paths::state_dir();
    let runtime_root = Some(omabot_proto::paths::runtime_dir());
    let binaries = home.as_ref().map(|home| home.join(".local/bin"));
    purge_preview_paths(
        env,
        data,
        home.as_deref(),
        config_root.as_deref().map(|root| root.join("omabot")),
        state_root.as_deref(),
        runtime_root.as_deref(),
        binaries.as_deref(),
    )
}

fn purge_preview_paths(
    env: &Env,
    data: &Path,
    home: Option<&Path>,
    config: Option<PathBuf>,
    state: Option<&Path>,
    runtime: Option<&Path>,
    binaries: Option<&Path>,
) -> String {
    let mut out = String::from(
        "Simulación de `omabot uninstall --purge`: no se ha movido ni borrado nada.\n\n",
    );
    push_ownership_preview(&mut out, "Datos y worktrees", data, home);
    if let Some(path) = config {
        push_ownership_preview(&mut out, "Carpeta de configuración", &path, home);
        push_config_preview(&mut out, &path, home);
    } else {
        let _ = writeln!(
            out,
            "Configuración: no se pudo resolver $HOME; no se ha inspeccionado."
        );
    }
    if let Some(path) = state {
        push_ownership_preview(&mut out, "Estado y logs", path, home);
    }
    if let Some(path) = runtime {
        push_ownership_preview(&mut out, "Socket y estado temporal", path, home);
    }
    push_unit_preview(&mut out, env);
    if let Some(root) = binaries {
        let registry = root.join(".omabot-install-v1");
        let _ = writeln!(
            out,
            "Registro de programas (#671): se conserva (no forma parte de este corte): {registry:?}"
        );
        let _ = writeln!(
            out,
            "Programas instalados: se conservan en este corte; su retirada corresponde a scripts/install.sh --uninstall."
        );
    } else {
        let _ = writeln!(
            out,
            "Programas instalados: no se pudo resolver $HOME; se conservan en este corte."
        );
    }
    let _ = writeln!(
        out,
        "\nLos enlaces simbólicos no se siguen. Para mover los datos a la papelera, en una terminal \
         y con confirmación: omabot uninstall --purge"
    );
    out
}

fn push_config_preview(out: &mut String, directory: &Path, home: Option<&Path>) {
    let file = directory.join("config.toml");
    // Esta simulación no reserva lo observado. El borrado real debe revalidar con recorrido NOFOLLOW.
    let status = match protected_directories(home) {
        Err(()) => "se conserva: no se pudieron comprobar las carpetas protegidas".to_owned(),
        Ok(protected) => match protected_directory_reason(directory, &protected) {
            Err(()) => "se conserva: no se pudo comprobar la ruta".to_owned(),
            Ok(Some(reason)) => reason.to_owned(),
            Ok(None) => match ownership_location_status(directory) {
                Err(()) => "se conserva: no se pudo comprobar con seguridad la carpeta".to_owned(),
                Ok(Some(reason)) => reason.to_owned(),
                Ok(None) => match validate_config_file_nofollow(directory) {
                    PreviewPath::Missing => "no existe".to_owned(),
                    PreviewPath::Unsafe => {
                        "se conserva: ruta insegura o tipo no reconocido".to_owned()
                    }
                    PreviewPath::ValidConfig => {
                        "es un archivo de configuración válido; se conserva en esta simulación, igual que la carpeta y los demás archivos".to_owned()
                    }
                    PreviewPath::InvalidConfig => {
                        "se conserva: el lector de omaBOT no valida el archivo completo".to_owned()
                    }
                },
            },
        },
    };
    let _ = writeln!(out, "Configuración: {file:?} ({status})");
}

fn validate_config_file_nofollow(directory: &Path) -> PreviewPath {
    let dir = match open_absolute_dir_nofollow(directory) {
        Ok(Some(dir)) => dir,
        Ok(None) => return PreviewPath::Missing,
        Err(_) => return PreviewPath::Unsafe,
    };
    let file = match openat(
        &dir,
        "config.toml",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => fs::File::from(file),
        Err(Errno::NOENT) => return PreviewPath::Missing,
        Err(_) => return PreviewPath::Unsafe,
    };
    if !fstat(&file).is_ok_and(|stat| stat.st_mode & libc::S_IFMT == libc::S_IFREG) {
        return PreviewPath::Unsafe;
    }
    match omabot_config::Settings::validate_open_file(file) {
        Ok(()) => PreviewPath::ValidConfig,
        Err(_) => PreviewPath::InvalidConfig,
    }
}

fn push_ownership_preview(out: &mut String, label: &str, path: &Path, home: Option<&Path>) {
    let status = ownership_preview_status(path, home);
    let _ = writeln!(out, "{label}: {path:?} ({status})");
}

fn ownership_preview_status(path: &Path, home: Option<&Path>) -> String {
    if path == Path::new("/") {
        return "se conserva: es una carpeta compartida con otros programas".into();
    }
    let protected = match protected_directories(home) {
        Ok(paths) => paths,
        Err(()) => return "se conserva: no se pudieron comprobar las carpetas protegidas".into(),
    };
    ownership_preview_status_with_protected(path, &protected)
}

fn ownership_preview_status_with_protected(path: &Path, protected: &[PathBuf]) -> String {
    if path == Path::new("/") {
        return "se conserva: es una carpeta compartida con otros programas".into();
    }
    ownership_status_from_inspection(path, protected, omabot_proto::ownership::inspect(path))
}

pub(crate) fn ownership_status_from_inspection(
    path: &Path,
    protected: &[PathBuf],
    inspection: omabot_proto::ownership::Inspection,
) -> String {
    let omabot_proto::ownership::Inspection {
        marker: marker_result,
        parent_is_private,
        directory_is_private,
        has_no_mount_points,
        path_still_matches,
    } = inspection;
    match marker_result {
        Ok(omabot_proto::ownership::ReadResult::Valid(_marker)) => {
            match protected_directory_reason(path, protected) {
                Err(()) => "se conserva: no se pudo comprobar la ruta".into(),
                Ok(Some(reason)) => reason.into(),
                Ok(None) => ownership_inspection_location_status(
                    parent_is_private,
                    directory_is_private,
                    has_no_mount_points,
                    path_still_matches,
                ),
            }
        }
        Ok(omabot_proto::ownership::ReadResult::Missing) => {
            "se conserva: no hay marca de creación de omaBOT".into()
        }
        Ok(omabot_proto::ownership::ReadResult::Invalid) => {
            "se conserva: la marca no es válida".into()
        }
        Ok(omabot_proto::ownership::ReadResult::OtherOwner) => {
            "se conserva: la marca pertenece a otra cuenta".into()
        }
        Ok(omabot_proto::ownership::ReadResult::Symlink) => {
            "se conserva: la ruta o la marca es un enlace simbólico".into()
        }
        Ok(omabot_proto::ownership::ReadResult::Unsupported) => {
            "se conserva: esta plataforma no puede comprobar la marca con seguridad".into()
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            "se conserva: no se pudo leer la marca por falta de permisos".into()
        }
        Err(_) => "se conserva: no se pudo leer o comprobar la marca".into(),
    }
}

fn ownership_inspection_location_status(
    parent_is_private: Option<std::io::Result<bool>>,
    directory_is_private: Option<std::io::Result<bool>>,
    has_no_mount_points: Option<std::io::Result<bool>>,
    path_still_matches: Option<std::io::Result<bool>>,
) -> String {
    let Some(path_still_matches) = path_still_matches else {
        return "se conserva: no se pudo comprobar con seguridad la carpeta".into();
    };
    match path_still_matches {
        Ok(true) => {}
        Ok(false) => return "se conserva: la carpeta cambió mientras se comprobaba".into(),
        Err(_) => return "se conserva: no se pudo comprobar con seguridad la carpeta".into(),
    }
    let Some(parent_is_private) = parent_is_private else {
        return "se conserva: no se pudo comprobar con seguridad la carpeta".into();
    };
    match parent_is_private {
        Ok(true) => {}
        Ok(false) => {
            return "se conserva: otras cuentas pueden modificar la carpeta que la contiene".into();
        }
        Err(_) => return "se conserva: no se pudo comprobar con seguridad la carpeta".into(),
    }
    let Some(directory_is_private) = directory_is_private else {
        return "se conserva: no se pudo comprobar con seguridad la carpeta".into();
    };
    match directory_is_private {
        Ok(true) => {}
        Ok(false) => return "se conserva: otras cuentas pueden modificar esta carpeta".into(),
        Err(_) => return "se conserva: no se pudo comprobar con seguridad la carpeta".into(),
    }
    let Some(has_no_mount_points) = has_no_mount_points else {
        return "se conserva: no se pudo comprobar con seguridad la carpeta".into();
    };
    match has_no_mount_points {
        Ok(true) => "la creó omaBOT; puede contener archivos tuyos o de otros programas. Esta simulación conserva la carpeta, sus carpetas hijas y su contenido; no borra nada".into(),
        Ok(false) => "se conserva: no se pudo descartar un punto de montaje".into(),
        Err(_) => "se conserva: no se pudo comprobar con seguridad la carpeta".into(),
    }
}

pub(crate) fn protected_directory_reason(
    path: &Path,
    protected: &[PathBuf],
) -> Result<Option<&'static str>, ()> {
    if path == Path::new("/") {
        return Ok(Some(
            "se conserva: es una carpeta compartida con otros programas",
        ));
    }
    let resolved = std::fs::canonicalize(path).map_err(|_| ())?;
    for protected in protected {
        let protected = resolve_existing_prefix(protected)?;
        if resolved == protected || protected.starts_with(&resolved) {
            return Ok(Some(
                "se conserva: es una carpeta compartida con otros programas",
            ));
        }
    }
    Ok(None)
}

fn resolve_existing_prefix(path: &Path) -> Result<PathBuf, ()> {
    use std::path::Component;

    let components = path.components().collect::<Vec<_>>();
    if !path.is_absolute()
        || components
            .iter()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(());
    }
    let mut resolved = PathBuf::from("/");
    let mut missing = false;
    for component in components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) if missing => resolved.push(name),
            Component::Normal(name) => {
                let next = resolved.join(name);
                match std::fs::symlink_metadata(&next) {
                    Ok(_) => {
                        let canonical = std::fs::canonicalize(next).map_err(|_| ())?;
                        if !std::fs::metadata(&canonical).map_err(|_| ())?.is_dir() {
                            return Err(());
                        }
                        resolved = canonical;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        resolved.push(name);
                        missing = true;
                    }
                    Err(_) => return Err(()),
                }
            }
            Component::ParentDir | Component::Prefix(_) => return Err(()),
        }
    }
    Ok(resolved)
}

fn ownership_location_status(path: &Path) -> Result<Option<&'static str>, ()> {
    if !omabot_proto::ownership::parent_is_private(path).map_err(|_| ())? {
        return Ok(Some(
            "se conserva: otras cuentas pueden modificar la carpeta que la contiene",
        ));
    }
    if !omabot_proto::ownership::directory_is_private(path).map_err(|_| ())? {
        return Ok(Some(
            "se conserva: otras cuentas pueden modificar esta carpeta",
        ));
    }
    if !omabot_proto::ownership::has_no_mount_points(path).map_err(|_| ())? {
        return Ok(Some(
            "se conserva: no se pudo descartar un punto de montaje",
        ));
    }
    Ok(None)
}

fn protected_directories(home: Option<&Path>) -> Result<Vec<PathBuf>, ()> {
    let mut paths = vec![PathBuf::from("/"), std::env::temp_dir()];
    let home = home.ok_or(())?;
    paths.push(home.to_owned());
    paths.push(home.join(".local"));
    paths.push(xdg_base("XDG_CONFIG_HOME", home.join(".config"))?);
    paths.push(xdg_base("XDG_DATA_HOME", home.join(".local/share"))?);
    paths.push(xdg_base("XDG_STATE_HOME", home.join(".local/state"))?);
    paths.push(xdg_base("XDG_CACHE_HOME", home.join(".cache"))?);
    if std::env::var_os("XDG_RUNTIME_DIR").is_some() {
        paths.push(xdg_base("XDG_RUNTIME_DIR", std::env::temp_dir())?);
    }
    for path in [
        "/tmp",
        "/var/tmp",
        "/dev/shm",
        "/usr/share",
        "/usr/local/share",
        "/etc",
        "/var/lib",
        "/var/cache",
        "/var/log",
        "/opt",
        "/srv",
        "/run",
    ] {
        paths.push(PathBuf::from(path));
    }
    Ok(paths)
}

fn xdg_base(variable: &str, fallback: PathBuf) -> Result<PathBuf, ()> {
    xdg_base_from(std::env::var_os(variable), fallback)
}

fn xdg_base_from(configured: Option<std::ffi::OsString>, fallback: PathBuf) -> Result<PathBuf, ()> {
    match configured {
        Some(path) => {
            let path = PathBuf::from(path);
            if path.is_absolute() {
                Ok(path)
            } else {
                Ok(fallback)
            }
        }
        None => Ok(fallback),
    }
}

fn push_unit_preview(out: &mut String, env: &Env) {
    let path = env.unit();
    let status = match installed_for_preview(env) {
        Ok(Installed::Untouched(_, _)) => "se retiraría: unidad propia, sin cambios".to_owned(),
        Ok(Installed::Missing) => "no existe".to_owned(),
        Ok(Installed::Modified(_) | Installed::NotAFile) => {
            "se conserva: no consta como unidad propia sin cambios".to_owned()
        }
        Err(_) => "se conserva: no se pudo acreditar sin modificarla".to_owned(),
    };
    let _ = writeln!(out, "Unidad del servicio: {path:?} ({status})");
}

fn installed_for_preview(env: &Env) -> Res<Installed> {
    let path = env.config.join("systemd").join("user");
    let Some(fd) = open_absolute_dir_nofollow(&path)? else {
        return Ok(Installed::Missing);
    };
    UnitDir { fd, path }.look(UNIT)
}

enum PreviewPath {
    ValidConfig,
    InvalidConfig,
    Missing,
    Unsafe,
}

fn open_absolute_dir_nofollow(path: &Path) -> Res<Option<OwnedFd>> {
    use std::path::Component;

    if !path.is_absolute() {
        return Err("la ruta no es absoluta".into());
    }
    let names = path
        .components()
        .filter_map(|component| match component {
            Component::RootDir => None,
            Component::Normal(name) => Some(Ok(name)),
            _ => Some(Err("la ruta contiene componentes no admitidos".to_owned())),
        })
        .collect::<Result<Vec<_>, _>>()?;
    open_absolute_dir_nofollow_components(&names).map_err(|error| error.to_string())
}

fn open_absolute_dir_nofollow_components(
    names: &[&std::ffi::OsStr],
) -> Result<Option<OwnedFd>, Errno> {
    // RDONLY también funciona fuera de Linux; NOFOLLOW impide seguir enlaces en cada paso.
    // El descriptor final se reutiliza para acceder a la unidad o a la configuración.
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = openat(CWD, "/", flags, Mode::empty())?;
    for name in names {
        match openat(&dir, *name, flags, Mode::empty()) {
            Ok(next) => dir = next,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    Ok(Some(dir))
}

fn uninstall_preserving(env: &Env, data: &Path, systemctl: Systemctl) -> Res<String> {
    let report = format!(
        "No se borran datos. Ruta según el entorno de esta terminal: {:?}.\n\
         Si el daemon usa otro entorno, sus datos pueden estar en otra ruta.",
        data
    );
    uninstall(env, false, StopPolicy::Verify, systemctl)
        .map(|out| format!("{out}\n{report}"))
        .map_err(|err| format!("{err}\n{report}"))
}

fn run(args: &[String], env: &Env, systemctl: Systemctl) -> Res<String> {
    let (verb, rest) = args.split_first().ok_or(HELP)?;
    let mut opts = rest.iter().map(String::as_str);
    let (mut force, mut now, mut stop, mut bin) = (false, false, false, None);
    let mut installation = None;
    let mut simulate = false;
    let mut output = None;
    while let Some(opt) = opts.next() {
        match (verb.as_str(), opt) {
            ("install" | "uninstall", "--forzar") => force = true,
            ("enable", "--ahora") => now = true,
            ("renovar", "--simular") => simulate = true,
            // Del instalador, que necesita acreditar la nueva antes de ponerla en su sitio.
            ("renovar", "--salida") => {
                output = Some(PathBuf::from(
                    opts.next().ok_or("--salida necesita una ruta")?,
                ));
            }
            ("uninstall", "--parar") => stop = true,
            ("install", "--bin") => {
                bin = Some(PathBuf::from(opts.next().ok_or("--bin necesita una ruta")?));
            }
            ("install", "--perfil-nuevo") => {
                let id = opts.next().ok_or("--perfil-nuevo necesita una identidad")?;
                if !valid_installation(id) {
                    return Err("identidad de instalación no válida".into());
                }
                installation = Some(id);
            }
            _ => return Err(format!("opción desconocida: {opt}\n{HELP}")),
        }
    }
    match verb.as_str() {
        "install" => install(env, bin, force, installation),
        "renovar" => renew(env, simulate, output.as_deref()),
        "enable" => enable(env, now, systemctl),
        "status" => status(env, systemctl),
        "uninstall" => uninstall(
            env,
            force,
            if stop {
                StopPolicy::Allow
            } else {
                StopPolicy::Refuse
            },
            systemctl,
        ),
        other => Err(format!("orden desconocida: {other}\n{HELP}")),
    }
}

/// Dispositivo e inodo de un fichero.
type Id = (u64, u64);

/// Lo que hay ahora en la ruta de la unidad.
enum Installed {
    Missing,
    /// Generada por omaBOT y sin tocar.
    Untouched(String, Id),
    /// Sin marca o con una suma que no cuadra: es de la persona.
    Modified(Id),
    /// Un enlace (también una unidad enmascarada) u otra cosa que no es un fichero.
    NotAFile,
}

/// La carpeta de las unidades, abierta sin seguir enlaces en lo que gestiona omaBOT: la de
/// configuración, `systemd` y `user`. Los de más arriba (un `/home` enlazado) sí se siguen.
struct UnitDir {
    fd: OwnedFd,
    path: PathBuf,
}

/// Abre `name` dentro de `at`, y la crea si falta y `create`. `shown` es su ruta, para los avisos.
fn open_dir(at: impl AsFd, name: &Path, shown: &Path, create: bool) -> Res<Option<OwnedFd>> {
    let at = at.as_fd();
    let open = || {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        openat(at, name, flags, Mode::empty())
    };
    let opened = match open() {
        Err(Errno::NOENT) if !create => return Ok(None),
        // Si otro la crea a la vez, se abre la suya con el mismo cuidado.
        Err(Errno::NOENT) => match mkdirat(at, name, Mode::from_raw_mode(0o755)) {
            Ok(()) | Err(Errno::EXIST) => open(),
            Err(e) => Err(e),
        },
        other => other,
    };
    match opened {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOTDIR | Errno::LOOP) => Err(format!(
            "{} es un enlace o no es una carpeta, y omaBOT no sigue enlaces para no tocar otro \
             sitio. Hazlo a mano: docs/servicio.md, «Si tu configuración es un enlace»",
            shown.display()
        )),
        Err(e) => Err(format!("abriendo {}: {e}", shown.display())),
    }
}

impl UnitDir {
    /// `None` si no existe y no hay que crearla.
    fn open(env: &Env, create: bool) -> Res<Option<Self>> {
        // `components` quita la barra final, con la que el kernel sí seguiría el enlace.
        let mut path: PathBuf = env.config.components().collect();
        if create && let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("creando {}: {e}", parent.display()))?;
        }
        let Some(mut fd) = open_dir(CWD, &path, &path, create)? else {
            return Ok(None);
        };
        for name in ["systemd", "user"] {
            path.push(name);
            let Some(next) = open_dir(&fd, Path::new(name), &path, create)? else {
                return Ok(None);
            };
            fd = next;
        }
        Ok(Some(Self { fd, path }))
    }

    fn shown(&self, name: &str) -> String {
        self.path.join(name).display().to_string()
    }

    fn rename(&self, from: &str, to: &str, flags: RenameFlags) -> Result<(), Errno> {
        renameat_with(&self.fd, from, &self.fd, to, flags)
    }

    fn remove(&self, name: &str) -> Result<(), Errno> {
        unlinkat(&self.fd, name, AtFlags::empty())
    }

    fn look(&self, name: &str) -> Res<Installed> {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fail = |e: std::io::Error| format!("leyendo {}: {e}", self.shown(name));
        let mut file = match openat(&self.fd, name, flags, Mode::empty()) {
            Ok(fd) => fs::File::from(fd),
            Err(Errno::NOENT) => return Ok(Installed::Missing),
            Err(Errno::LOOP | Errno::NXIO) => return Ok(Installed::NotAFile),
            Err(e) => return Err(fail(e.into())),
        };
        let meta = file.metadata().map_err(fail)?;
        if !meta.is_file() {
            return Ok(Installed::NotAFile);
        }
        let id = (meta.dev(), meta.ino());
        let mut raw = Vec::new();
        file.read_to_end(&mut raw).map_err(fail)?;
        Ok(match String::from_utf8(raw) {
            Ok(text) if is_untouched(&text) => Installed::Untouched(text, id),
            _ => Installed::Modified(id),
        })
    }

    /// ¿Sigue siendo `name` la unidad de omaBOT que se había leído?
    fn is_still(&self, name: &str, text: &str) -> bool {
        matches!(self.look(name), Ok(Installed::Untouched(now, _)) if now == text)
    }

    /// Aparta `name` a un nombre libre que systemd no carga, sin pisar ninguno.
    fn back_up(&self, name: &str) -> Res<String> {
        let mut n = 1;
        loop {
            let backup = format!("{UNIT}.anterior-{n}");
            match self.rename(name, &backup, RenameFlags::NOREPLACE) {
                Ok(()) => return Ok(backup),
                Err(Errno::EXIST) => n += 1,
                Err(e) => return Err(format!("apartando {}: {e}", self.shown(name))),
            }
        }
    }

    fn write_temp(&self, text: &str) -> Res<String> {
        let temp = format!(".{UNIT}.{}.tmp", std::process::id());
        let fail = |e: std::io::Error| format!("escribiendo {}: {e}", self.shown(&temp));
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut file = openat(&self.fd, temp.as_str(), flags, Mode::from_raw_mode(0o644))
            .map(fs::File::from)
            .map_err(|e| fail(e.into()))?;
        if let Err(e) = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
        {
            let _ = self.remove(&temp);
            return Err(fail(e));
        }
        Ok(temp)
    }

    /// Pone `text` como unidad en lugar de `current`, que es lo que se comprobó. Devuelve la
    /// copia de lo que había, si era de la persona. Si ha cambiado entre medias, no toca nada.
    fn publish(&self, current: &Installed, text: &str) -> Res<Option<String>> {
        self.publish_with(current, text, || {})
    }

    /// `before_undo` se llama entre el intercambio y la vuelta atrás: en los tests, otro proceso.
    fn publish_with(
        &self,
        current: &Installed,
        text: &str,
        before_undo: impl FnOnce(),
    ) -> Res<Option<String>> {
        let temp = self.write_temp(text)?;
        let unit = self.shown(UNIT);
        let flags = match current {
            Installed::Missing => RenameFlags::NOREPLACE,
            _ => RenameFlags::EXCHANGE,
        };
        if let Err(e) = self.rename(&temp, UNIT, flags) {
            let _ = self.remove(&temp);
            return Err(match e {
                Errno::EXIST | Errno::NOENT => {
                    format!("{unit} ha cambiado mientras instalaba: no la toco. Repite la orden")
                }
                e => format!("instalando {unit}: {e}"),
            });
        }
        // Tras el intercambio, lo que había está en `temp`.
        let kept = match current {
            Installed::Missing => return Ok(None),
            Installed::Untouched(old, _) if self.is_still(&temp, old) => {
                let _ = self.remove(&temp);
                return Ok(None);
            }
            Installed::Untouched(..) => Err(format!("{unit} ha cambiado mientras instalaba")),
            Installed::Modified(_) | Installed::NotAFile => self.back_up(&temp).map(Some),
        };
        kept.map_err(|e| {
            before_undo();
            if let Err(back) = self.rename(&temp, UNIT, RenameFlags::EXCHANGE) {
                return format!(
                    "{e}, y no he podido devolverla a su sitio ({back}): está en {}",
                    self.shown(&temp)
                );
            }
            // En `temp` tiene que estar la recién publicada. Si otro la ha sustituido entre medias,
            // es suya: no se borra.
            if self.is_still(&temp, text) {
                let _ = self.remove(&temp);
                return format!("{e}: la he dejado como estaba. Repite la orden");
            }
            let other = self.back_up(&temp).unwrap_or(temp);
            format!(
                "{e}, y ha vuelto a cambiar al deshacerlo. Conservo las dos: la de antes, en \
                 {unit}, y la otra, en {}",
                self.shown(&other)
            )
        })
    }

    /// Devuelve la unidad a su sitio desde otra carpeta o nombre, sin pisar nada.
    fn put_back(&self, source: &Self, aside: &str) -> String {
        match renameat_with(&source.fd, aside, &self.fd, UNIT, RenameFlags::NOREPLACE) {
            Ok(()) => "la he dejado en su sitio".to_owned(),
            Err(e) => format!(
                "no he podido devolverla a su sitio ({e}) y está en {}",
                source.shown(aside)
            ),
        }
    }
}

/// Lo que hay instalado, con su carpeta si existe. Solo lee.
fn installed(env: &Env) -> Res<(Option<UnitDir>, Installed)> {
    let Some(dir) = UnitDir::open(env, false)? else {
        return Ok((None, Installed::Missing));
    };
    let current = dir.look(UNIT)?;
    Ok((Some(dir), current))
}

/// FNV-1a de 64 bits: detecta cambios hechos a mano, no es una firma.
fn checksum(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn is_untouched(text: &str) -> bool {
    text.strip_prefix(MARK)
        .and_then(|t| t.split_once('\n'))
        .is_some_and(|(sum, body)| sum == checksum(body))
}

fn render(bin: &Path, installation: Option<&str>) -> Res<String> {
    let bin = bin
        .to_str()
        .ok_or("la ruta de omabotd no es UTF-8 válido")?;
    // `%`, `$`, comillas y espacios tienen significado en ExecStart: se rechazan en vez de
    // escaparlos.
    if !bin.starts_with('/')
        || !bin
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-+@".contains(c))
    {
        return Err(format!(
            "la ruta de omabotd tiene que ser absoluta y sin espacios ni símbolos: {bin}"
        ));
    }
    let mut body = String::with_capacity(TEMPLATE.len());
    for line in TEMPLATE.lines() {
        if line.starts_with("ExecStart=") {
            body.push_str("ExecStart=");
            body.push_str(bin);
        } else {
            body.push_str(line);
        }
        body.push('\n');
        if line.starts_with("ExecStart=")
            && let Some(id) = installation
        {
            body.push_str("Environment=OMABOT_INSTALLATION_ID=");
            body.push_str(id);
            body.push('\n');
        }
    }
    Ok(format!("{MARK}{}\n{body}", checksum(&body)))
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn find_daemon(env: &Env, bin: Option<PathBuf>) -> Res<PathBuf> {
    if let Some(bin) = bin {
        return if is_executable(&bin) {
            Ok(bin)
        } else {
            Err(format!("{} no existe o no es ejecutable", bin.display()))
        };
    }
    let path = env.path.clone().unwrap_or_default();
    env.bin_dir
        .iter()
        .cloned()
        .chain(std::env::split_paths(&path))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("omabotd"))
        .find(|p| is_executable(p))
        .ok_or_else(|| {
            "no encuentro omabotd junto a omabot ni en el PATH: indícalo con --bin RUTA".into()
        })
}

/// Identidad que admiten el instalador y `--perfil-nuevo`.
fn valid_installation(id: &str) -> bool {
    id.len() == 32
        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !id.bytes().all(|byte| byte == b'0')
}

/// El programa y la identidad de instalación que ya lleva una unidad.
fn unit_binding(text: &str) -> (Option<&str>, Option<&str>) {
    let value = |prefix: &str| text.lines().find_map(|line| line.strip_prefix(prefix));
    (
        value("ExecStart="),
        value("Environment=OMABOT_INSTALLATION_ID=").filter(|id| valid_installation(id)),
    )
}

/// Las directivas de `wanted` que no están en `text`.
fn missing_lines<'a>(text: &str, wanted: &'a str) -> Vec<&'a str> {
    wanted
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', '[']))
        .filter(|line| !text.lines().any(|own| own.trim() == *line))
        .collect()
}

/// Aparta la unidad editada y pone la de omaBOT con la misma identidad. Usa la CLI instalada, porque
/// la de un paquete puede haber desaparecido al pegar la orden, y no `--forzar`: en versiones
/// anteriores perdía la identidad. La copia va a un nombre libre, y `ln` falla en vez de no hacer
/// nada si alguien lo ocupa antes de pegar la orden (`mv -n` acaba bien sin mover). Si la
/// instalación falla, la unidad de la persona vuelve a su sitio.
fn restore_command(unit: &Path, id: &str) -> String {
    let copy = free_copy_name(unit);
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let (unit, copy) = (quote(unit), quote(&copy));
    format!(
        "ln -T -- {unit} {copy} && rm -- {unit} && {{ \"$HOME/.local/bin/omabot\" service install \
         --bin \"$HOME/.local/bin/omabotd\" --perfil-nuevo {id} || {{ mv -fT -- {copy} {unit}; \
         false; }}; }} && systemctl --user daemon-reload"
    )
}

/// `<unidad>.mia`, o `<unidad>.mia.N` con el primer N libre: nunca una copia que ya exista.
fn free_copy_name(unit: &Path) -> PathBuf {
    let mut name = unit.as_os_str().to_owned();
    name.push(".mia");
    let base = PathBuf::from(name);
    let taken = |path: &Path| fs::symlink_metadata(path).is_ok();
    if !taken(&base) {
        return base;
    }
    (2u32..)
        .map(|n| {
            let mut name = base.clone().into_os_string();
            name.push(format!(".{n}"));
            PathBuf::from(name)
        })
        .find(|path| !taken(path))
        .unwrap_or(base)
}

/// `omabot service renovar`: al actualizar, pone al día la unidad que generó omaBOT, con el mismo
/// programa y la misma identidad. La que ha cambiado la persona se conserva y se dice qué le falta.
/// Con `simulate` no toca nada; con `output` escribe la nueva en ese fichero, que no puede existir, en
/// vez de ponerla. No recarga systemd.
fn renew(env: &Env, simulate: bool, output: Option<&Path>) -> Res<String> {
    let unit = env.unit();
    let (dir, current) = installed(env)?;
    let (Some(dir), false) = (dir, matches!(current, Installed::Missing)) else {
        return Err("la unidad no está instalada: no hay nada que renovar".into());
    };
    let old = match &current {
        Installed::Untouched(old, _) => old,
        Installed::Modified(_) => {
            let text = fs::read_to_string(&unit)
                .map_err(|e| format!("leyendo {}: {e}", unit.display()))?;
            let (bin, installation) = unit_binding(&text);
            // Con un ExecStart propio, el de la plantilla sale como una línea que falta.
            let wanted = bin
                .and_then(|bin| render(Path::new(bin), installation).ok())
                .unwrap_or_else(|| TEMPLATE.to_owned());
            let missing = missing_lines(&text, &wanted);
            let mut out = format!(
                "{} tiene cambios tuyos: se conserva tal cual.",
                unit.display()
            );
            if missing.is_empty() {
                out.push_str("\nNo le falta ninguna directiva de la de omaBOT.");
            } else {
                out.push_str("\nLe faltan estas líneas de la de omaBOT:");
                for line in missing {
                    let _ = write!(out, "\n  {line}");
                }
            }
            out.push_str(&match installation {
                Some(id) => format!(
                    "\nPara volver a la de omaBOT y poder actualizar, guardando la tuya en una \
                     copia, ejecuta esta línea y repite la actualización:\n{}",
                    restore_command(&unit, id)
                ),
                None => {
                    "\nNo lleva la identidad que pone el instalador completo. Para recuperarla: \
                         docs/instalar.md, «Si tu instalación no se puede actualizar»."
                        .to_owned()
                }
            });
            return Err(out);
        }
        Installed::NotAFile | Installed::Missing => {
            return Err(format!(
                "{} es un enlace o está enmascarada: se conserva tal cual",
                unit.display()
            ));
        }
    };
    let (bin, installation) = unit_binding(old);
    let bin = bin.ok_or("la unidad no dice qué ejecuta")?;
    let text = render(Path::new(bin), installation)?;
    if *old == text {
        return Ok(format!("Ya está al día: {}", unit.display()));
    }
    if simulate {
        return Ok(format!("Se renovaría: {}", unit.display()));
    }
    if let Some(output) = output {
        fs::File::create_new(output)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                file.sync_all()
            })
            .map_err(|e| format!("escribiendo {}: {e}", output.display()))?;
        return Ok(format!("Unidad nueva en {}", output.display()));
    }
    dir.publish(&current, &text)?;
    Ok(format!("Unidad renovada: {}", unit.display()))
}

/// Solo escribe el fichero: ni recarga systemd ni activa ni arranca nada.
fn install(
    env: &Env,
    bin: Option<PathBuf>,
    force: bool,
    installation: Option<&str>,
) -> Res<String> {
    let unit = env.unit();
    let bin = find_daemon(env, bin)?;
    let (_, current) = installed(env)?;
    // La identidad que puso el instalador completo se conserva: sin ella, `omabot actualizar`
    // ya no podría sustituir esta instalación (#1631).
    let modified;
    let kept = match (&current, installation) {
        (Installed::Untouched(old, _), None) => unit_binding(old).1,
        // Solo cuenta con `--forzar`: sin él, más abajo no se toca.
        (Installed::Modified(_), None) => {
            modified = fs::read_to_string(&unit).unwrap_or_default();
            unit_binding(&modified).1
        }
        _ => None,
    };
    let text = render(&bin, installation.or(kept))?;
    let refused = match &current {
        Installed::Untouched(old, _) if *old == text => {
            return Ok(format!("Ya estaba instalada y al día: {}", unit.display()));
        }
        Installed::Missing => None,
        _ if installation.is_some() => {
            return Err(format!(
                "{} ya existe y no coincide con esta instalación nueva: no la toco.",
                unit.display()
            ));
        }
        Installed::Untouched(..) => None,
        Installed::Modified(_) => Some("no la generó omaBOT o la has cambiado"),
        Installed::NotAFile => Some("es un enlace o está enmascarada"),
    };
    if let Some(why) = refused
        && !force
    {
        return Err(format!(
            "{} ya existe y {why}: no la toco.\n  Para tus cambios usa un drop-in \
             (systemctl --user edit omabotd). Con --forzar la aparto a una copia e instalo \
             la de omaBOT.",
            unit.display()
        ));
    }
    let dir = UnitDir::open(env, true)?.ok_or("no se pudo crear la carpeta de la unidad")?;
    let backup = dir.publish(&current, &text)?;
    let mut out = format!(
        "Unidad {}: {}\nEjecuta: {}",
        if matches!(current, Installed::Missing) {
            "instalada"
        } else {
            "actualizada"
        },
        unit.display(),
        bin.display()
    );
    if let Some(backup) = backup {
        out.push_str(&format!("\nLa anterior está en {}", dir.shown(&backup)));
    }
    if installation.or(kept).is_none() {
        out.push_str(
            "\nAviso: con este servicio, omaBOT no se puede actualizar desde la aplicación ni con \
             «omabot actualizar». Para eso hace falta el instalador completo: docs/instalar.md, \
             «Si tu instalación no se puede actualizar».",
        );
    }
    out.push_str(&format!(
        "\nNo se ha activado ni arrancado nada. Sigue con:\n  \
         {0} service enable           al iniciar sesión\n  \
         {0} service enable --ahora   y además arráncalo ya\n\
         Si omabotd ya corre como servicio, la unidad nueva vale desde su próximo reinicio.",
        env.omabot
    ));
    Ok(out)
}

fn enable(env: &Env, now: bool, systemctl: Systemctl) -> Res<String> {
    enable_checked(env, now, systemctl, &mut expand_syscall_groups)
}

type FilterExpand<'a> = &'a mut dyn FnMut(&[&str]) -> Res<std::collections::BTreeSet<String>>;
type EmptyProperty<'a> = &'a mut dyn FnMut(&str, &str) -> Res<bool>;

fn enable_checked(env: &Env, now: bool, systemctl: Systemctl, expand: FilterExpand) -> Res<String> {
    enable_with_properties(env, now, systemctl, expand, &mut empty_systemd_property)
}

fn enable_with_properties(
    env: &Env,
    now: bool,
    systemctl: Systemctl,
    expand: FilterExpand,
    empty_property: EmptyProperty,
) -> Res<String> {
    let omabot = &env.omabot;
    if env.bin_dir.as_deref() == Some(Path::new("/usr/bin")) {
        if !matches!(installed(env)?.1, Installed::Missing) {
            return Err(format!(
                "Hay una unidad local en {} que prevalece sobre la del paquete. No se ha cambiado. Revísala: si la instaló omaBOT, retírala con {omabot} service uninstall; si es tuya, guárdala y retírala a mano antes de activar la del paquete.",
                env.unit().display()
            ));
        }
        systemctl(&["daemon-reload"])?;
        let shown = systemctl(&[
            "show",
            UNIT,
            "--property=FragmentPath,NeedDaemonReload,ExecStart,ExecStartEx,ExecCondition,ExecStartPre,ExecStartPost,ExecStop,ExecStopPost,ExecReload,Environment,PassEnvironment,NoNewPrivileges,PrivateTmp,ProtectSystem,ReadWritePaths,RestrictAddressFamilies,RestrictRealtime,SystemCallFilter,SystemCallErrorNumber,RootDirectory,RootImage,BindPaths,BindReadOnlyPaths,TemporaryFileSystem,EnvironmentFiles,UnsetEnvironment",
            "--all",
        ])?;
        let shown = complete_empty_properties(&shown, empty_property)?;
        let manager = systemctl(&["show-environment"])?;
        verify_package_unit(&shown, &manager, expand)?;
        if now {
            systemctl(&["enable", "--now", UNIT])?;
            return Ok(format!(
                "omabotd activado y arrancado. Míralo con {omabot} service status"
            ));
        }
        systemctl(&["enable", UNIT])?;
        return Ok(format!(
            "omabotd arrancará al iniciar sesión. Para arrancarlo ya: {omabot} service enable --ahora"
        ));
    }
    if matches!(installed(env)?.1, Installed::Missing) {
        return Err(format!(
            "la unidad no está instalada: empieza por {omabot} service install"
        ));
    }
    systemctl(&["daemon-reload"])?;
    if now {
        systemctl(&["enable", "--now", UNIT])?;
        return Ok(format!(
            "omabotd activado y arrancado. Míralo con {omabot} service status"
        ));
    }
    systemctl(&["enable", UNIT])?;
    Ok(format!(
        "omabotd arrancará al iniciar sesión. Para arrancarlo ya: {omabot} service enable --ahora"
    ))
}

const EMPTY_PROPERTIES: &[(&str, &str)] = &[
    ("RootDirectory", "s"),
    ("RootImage", "s"),
    ("BindPaths", "a(ssbt)"),
    ("BindReadOnlyPaths", "a(ssbt)"),
    ("TemporaryFileSystem", "a(ss)"),
    ("EnvironmentFiles", "a(sb)"),
    ("UnsetEnvironment", "as"),
    ("PassEnvironment", "as"),
    ("ExecCondition", "a(sasbttttuii)"),
    ("ExecStartPre", "a(sasbttttuii)"),
    ("ExecStartPost", "a(sasbttttuii)"),
    ("ExecStop", "a(sasbttttuii)"),
    ("ExecStopPost", "a(sasbttttuii)"),
    ("ExecReload", "a(sasbttttuii)"),
];

fn complete_empty_properties(shown: &str, check: EmptyProperty) -> Res<String> {
    let mut result = shown.to_owned();
    if !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }
    for (name, signature) in EMPTY_PROPERTIES {
        let present = shown
            .lines()
            .any(|line| line.split_once('=').is_some_and(|(key, _)| key == *name));
        if !present {
            if !check(name, signature)? {
                return Err("No se puede confirmar una propiedad vacía de systemd; no se ha activado el servicio.".into());
            }
            result.push_str(name);
            result.push_str("=\n");
        }
    }
    Ok(result)
}

fn empty_systemd_property(name: &str, signature: &str) -> Res<bool> {
    let output = Command::new("/usr/bin/busctl")
        .args([
            "--user",
            "get-property",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1/unit/omabotd_2eservice",
            "org.freedesktop.systemd1.Service",
            name,
        ])
        .env("LC_ALL", "C")
        .output()
        .map_err(
            |_| "No se pudo consultar la propiedad de systemd; no se ha activado el servicio.",
        )?;
    if !output.status.success() {
        return Err(
            "No se pudo consultar la propiedad de systemd; no se ha activado el servicio.".into(),
        );
    }
    let expected = if signature == "s" {
        "s \"\"".to_owned()
    } else {
        format!("{signature} 0")
    };
    Ok(std::str::from_utf8(&output.stdout).is_ok_and(|value| value.trim() == expected))
}

/// No activar si systemd no demuestra que carga la unidad y las restricciones esperadas.
fn verify_package_unit(shown: &str, manager: &str, expand: FilterExpand) -> Res<()> {
    use std::collections::{BTreeMap, BTreeSet};
    let fail = || {
        "No se pueden verificar las protecciones efectivas de la unidad del paquete; no se ha activado. Revisa systemctl --user cat omabotd.service y sus ajustes.".to_owned()
    };
    let parse = |text: &str| -> Res<BTreeMap<String, String>> {
        let mut fields = BTreeMap::new();
        for line in text.lines() {
            let (key, value) = line.split_once('=').ok_or_else(fail)?;
            if fields.insert(key.to_owned(), value.to_owned()).is_some() {
                return Err(fail());
            }
        }
        Ok(fields)
    };
    let fields = parse(shown)?;
    let manager = parse(manager)?;
    let get = |key: &str| fields.get(key).map(String::as_str).ok_or_else(fail);
    for (key, expected) in [
        ("FragmentPath", "/usr/lib/systemd/user/omabotd.service"),
        ("NeedDaemonReload", "no"),
        ("NoNewPrivileges", "yes"),
        ("PrivateTmp", "yes"),
        ("ProtectSystem", "strict"),
        ("RestrictRealtime", "yes"),
        ("SystemCallErrorNumber", "1"),
    ] {
        if get(key)? != expected {
            return Err(fail());
        }
    }
    for key in [
        "RootDirectory",
        "RootImage",
        "BindPaths",
        "BindReadOnlyPaths",
        "TemporaryFileSystem",
        "EnvironmentFiles",
        "UnsetEnvironment",
        "ExecStartPre",
        "ExecCondition",
        "ExecStartPost",
        "ExecStop",
        "ExecStopPost",
        "ExecReload",
        "PassEnvironment",
    ] {
        if !get(key)?.is_empty() {
            return Err(fail());
        }
    }
    let exec = get("ExecStart")?;
    if !exec.starts_with("{ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ; ")
        || exec.matches("argv[]=").count() != 1
    {
        return Err(fail());
    }
    let exec_ex = get("ExecStartEx")?;
    if !exec_ex.starts_with("{ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ; flags= ; ")
        || exec_ex.matches("argv[]=").count() != 1
        || exec_ex.matches("flags=").count() != 1
    {
        return Err(fail());
    }
    let set =
        |value: &str| -> BTreeSet<String> { value.split_whitespace().map(str::to_owned).collect() };
    if set(get("RestrictAddressFamilies")?) != set("AF_UNIX AF_INET AF_INET6 AF_NETLINK") {
        return Err(fail());
    }
    let home = manager.get("HOME").ok_or_else(fail)?;
    let runtime = manager.get("XDG_RUNTIME_DIR").ok_or_else(fail)?;
    if !Path::new(home).is_absolute()
        || !Path::new(runtime).is_absolute()
        || set(get("ReadWritePaths")?) != BTreeSet::from([home.clone(), runtime.clone()])
    {
        return Err(fail());
    }
    if manager
        .keys()
        .any(|key| key.starts_with("OMABOT_") || key.starts_with("LD_"))
    {
        return Err(fail());
    }
    let expected_path = format!("PATH={home}/.local/bin:{home}/.cargo/bin:/usr/local/bin:/usr/bin");
    if set(get("Environment")?) != BTreeSet::from(["RUST_LOG=info".to_owned(), expected_path]) {
        return Err(fail());
    }
    let groups = ["@clock", "@module", "@raw-io", "@reboot", "@swap"];
    let expected = expand(&groups).map_err(|_| fail())?;
    let raw = get("SystemCallFilter")?.trim();
    let filter = raw.strip_prefix('~').ok_or_else(fail)?;
    let mut actual = BTreeSet::new();
    let mut actual_groups = Vec::new();
    for word in filter.split_whitespace() {
        if word.starts_with('@') {
            actual_groups.push(word);
        } else if !word.is_empty()
            && word
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            actual.insert(word.to_owned());
        } else {
            return Err(fail());
        }
    }
    if !actual_groups.is_empty() {
        actual.extend(expand(&actual_groups).map_err(|_| fail())?);
    }
    if expected.is_empty() || !actual.is_superset(&expected) {
        return Err(fail());
    }
    Ok(())
}

fn expand_syscall_groups(groups: &[&str]) -> Res<std::collections::BTreeSet<String>> {
    let output = Command::new("/usr/bin/systemd-analyze")
        .arg("syscall-filter")
        .args(groups)
        .env("LC_ALL", "C")
        .output()
        .map_err(|_| "no se pudieron verificar los grupos de llamadas".to_owned())?;
    if !output.status.success() {
        return Err("no se pudieron verificar los grupos de llamadas".into());
    }
    let text = std::str::from_utf8(&output.stdout).map_err(|_| "salida de systemd no válida")?;
    parse_syscall_groups(text, groups)
}

fn parse_syscall_groups(text: &str, groups: &[&str]) -> Res<std::collections::BTreeSet<String>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut calls = std::collections::BTreeSet::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('@') && !line.starts_with(' ') {
            if !groups.contains(&trimmed) || !seen.insert(trimmed) {
                return Err("grupos de systemd no reconocidos".into());
            }
        } else if line.starts_with(' ')
            && trimmed
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            calls.insert(trimmed.to_owned());
        } else {
            return Err("llamadas de systemd no reconocidas".into());
        }
    }
    if seen.len() != groups.len() || calls.is_empty() {
        return Err("grupos de systemd incompletos".into());
    }
    Ok(calls)
}

/// Propiedades `CLAVE=VALOR` de `systemctl show`.
struct Properties(String);

impl Properties {
    fn query(systemctl: Systemctl) -> Res<Self> {
        systemctl(&[
            "show",
            UNIT,
            "--property=LoadState,ActiveState,SubState,UnitFileState,FragmentPath,MainPID,\
             NRestarts,Result,NeedDaemonReload",
        ])
        .map(Self)
    }

    fn get(&self, key: &str) -> &str {
        self.0
            .lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| *k == key)
            .map_or("", |(_, v)| v.trim())
    }

    fn verified_stopped(&self) -> Res<bool> {
        let mut keys = std::collections::BTreeSet::new();
        let unique = self.0.lines().all(|line| {
            line.split_once('=')
                .is_some_and(|(key, _)| keys.insert(key))
        });
        let state = self.get("ActiveState");
        let pid = self.get("MainPID").parse::<u32>();
        match (unique, state, pid) {
            (true, "inactive" | "failed", Ok(0)) => Ok(true),
            (true, "active" | "activating" | "deactivating" | "reloading", Ok(_)) => Ok(false),
            _ => {
                Err("estado de parada incompleto o contradictorio. No se retira la unidad.".into())
            }
        }
    }
}

/// Lo que decide la carpeta de datos, por orden. Igual que `omabot_store::data_dir`, sin perfil.
const DATA_KEYS: [&str; 3] = ["OMABOT_DATA_DIR", "XDG_DATA_HOME", "HOME"];

/// La carpeta de datos que abriría el servicio con lo que systemd tiene cargado, también sus
/// drop-ins. Falla si algo impide saberlo. Los avisos no enseñan variables: pueden ser secretos.
fn service_data_dir(current: &Installed, systemctl: Systemctl) -> Res<PathBuf> {
    let Installed::Untouched(text, id) = current else {
        return Err("la unidad no es la que instaló omaBOT".into());
    };
    let bin = text
        .lines()
        .find_map(|l| l.strip_prefix("ExecStart="))
        .ok_or("la unidad no dice qué ejecuta")?;
    let shown = systemctl(&[
        "show",
        UNIT,
        "--property=FragmentPath,NeedDaemonReload,ExecStart,Environment,EnvironmentFiles,\
         UnsetEnvironment,RootDirectory,RootImage,BindPaths,BindReadOnlyPaths,TemporaryFileSystem",
    ])?;
    // Una propiedad de lista puede ocupar varias líneas, o ninguna si está vacía.
    let values = |key: &str| -> Vec<&str> {
        shown
            .lines()
            .filter_map(|l| l.split_once('='))
            .filter(|(k, v)| *k == key && !v.trim().is_empty())
            .map(|(_, v)| v.trim())
            .collect()
    };
    let [fragment] = values("FragmentPath")[..] else {
        return Err("systemd no tiene cargada la unidad: systemctl --user daemon-reload".into());
    };
    if !is_file(fragment, *id) {
        return Err(format!("systemd tiene cargada otra unidad, {fragment}"));
    }
    if values("NeedDaemonReload") != ["no"] {
        return Err(
            "la unidad o sus drop-ins han cambiado: ejecuta systemctl --user daemon-reload".into(),
        );
    }
    let plain = format!("{{ path={bin} ; argv[]={bin} ; ");
    if !matches!(values("ExecStart")[..], [run] if run.starts_with(&plain) && run.matches("argv[]=").count() == 1)
    {
        return Err("un drop-in cambia lo que ejecuta (ExecStart)".into());
    }
    for key in [
        "EnvironmentFiles",
        "RootDirectory",
        "RootImage",
        "BindPaths",
        "BindReadOnlyPaths",
        "TemporaryFileSystem",
    ] {
        if !values(key).is_empty() {
            return Err(format!("un drop-in usa {key}, que puede cambiarla"));
        }
    }
    let list = |key: &str| {
        split_words(&values(key).join(" ")).ok_or_else(|| format!("no se entiende {key}"))
    };
    let name = |word: &str| word.split_once('=').map_or(word, |(k, _)| k).to_owned();
    if list("UnsetEnvironment")?
        .iter()
        .any(|word| DATA_KEYS.contains(&name(word).as_str()))
    {
        return Err("un drop-in usa UnsetEnvironment, que puede cambiarla".into());
    }
    // El servicio hereda el entorno del systemd de la sesión, y encima va el suyo.
    let mut vars = std::collections::BTreeMap::new();
    for line in systemctl(&["show-environment"])?.lines() {
        if let Some((key, value)) = line.split_once('=')
            && DATA_KEYS.contains(&key)
        {
            let value =
                manager_value(value).ok_or_else(|| format!("no se entiende {key} en systemd"))?;
            vars.insert(key.to_owned(), value);
        }
    }
    for word in list("Environment")? {
        if let Some((key, value)) = word.split_once('=')
            && DATA_KEYS.contains(&key)
        {
            vars.insert(key.to_owned(), value.to_owned());
        }
    }
    let [direct, base, home] = DATA_KEYS.map(|key| vars.get(key).filter(|v| !v.is_empty()));
    if let Some(direct) = direct {
        return if Path::new(direct).is_absolute() {
            Ok(direct.into())
        } else {
            Err("su OMABOT_DATA_DIR no es una ruta absoluta".into())
        };
    }
    let absolute = |value: Option<&String>| value.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(base)
        .or_else(|| absolute(home).map(|home| home.join(".local/share")))
        .map(|base| base.join("omabot"))
        .ok_or_else(|| "systemd no dice cuál es tu carpeta personal".into())
}

/// Las palabras de una lista de `systemctl show`: entre comillas dobles si llevan algo especial.
/// `None` ante cualquier otra cosa.
fn split_words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if_eq(&' ').is_some() {}
        let mut word = String::new();
        match chars.peek() {
            None => return Some(words),
            Some('"') => {
                chars.next();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => word.push(
                            chars
                                .next()
                                .filter(|c| matches!(c, '"' | '\\' | '`' | '$'))?,
                        ),
                        c => word.push(c),
                    }
                }
                if chars.peek().is_some_and(|c| *c != ' ') {
                    return None;
                }
            }
            Some(_) => {
                while let Some(c) = chars.next_if(|c| *c != ' ') {
                    if matches!(c, '"' | '\'' | '\\' | '`' | '$') {
                        return None;
                    }
                    word.push(c);
                }
            }
        }
        words.push(word);
    }
}

/// Un valor de `systemctl show-environment`: tal cual, o `$'…'` si lleva algo especial.
fn manager_value(text: &str) -> Option<String> {
    let Some(inner) = text.strip_prefix("$'") else {
        return (!text.contains(['"', '\'', '\\', '`', '$'])).then(|| text.to_owned());
    };
    let mut out = String::new();
    let mut chars = inner.strip_suffix('\'')?.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => chars.next().filter(|c| matches!(c, '\\' | '\''))?,
            '\'' => return None,
            c => c,
        });
    }
    Some(out)
}

fn status(env: &Env, systemctl: Systemctl) -> Res<String> {
    let unit = env.unit();
    let omabot = &env.omabot;
    let current = installed(env);
    let properties = Properties::query(systemctl);
    let package_loaded = env.bin_dir.as_deref() == Some(Path::new("/usr/bin"))
        && properties.as_ref().is_ok_and(|p| {
            p.get("LoadState") == "loaded"
                && p.get("FragmentPath") == "/usr/lib/systemd/user/omabotd.service"
        });
    let file = match &current {
        // scripts/install.sh compara esta línea entera: aquí la orden no lleva la ruta.
        Ok((_, Installed::Missing)) if package_loaded => {
            "/usr/lib/systemd/user/omabotd.service (del paquete)".to_owned()
        }
        Ok((_, Installed::Missing)) => "no instalada (omabot service install)".to_owned(),
        Ok((_, Installed::Untouched(..))) => format!("{} (la de omaBOT)", unit.display()),
        Ok((_, Installed::Modified(_))) => format!("{} (con cambios tuyos)", unit.display()),
        Ok((_, Installed::NotAFile)) => format!("{} (enlace o enmascarada)", unit.display()),
        Err(e) => format!("no la gestiona omaBOT: {e}"),
    };
    let mut out = format!("Unidad:   {file}");
    let p = match properties {
        Ok(p) => p,
        Err(e) => return Ok(format!("{out}\nSystemd:  no disponible ({e})")),
    };
    let or_dash = |v: &str| if v.is_empty() { "—" } else { v }.to_owned();
    out.push_str(&format!(
        "\nEstado:   {} ({})\nAl inicio: {}",
        or_dash(p.get("ActiveState")),
        or_dash(p.get("SubState")),
        or_dash(p.get("UnitFileState")),
    ));
    if p.get("LoadState") == "not-found" {
        out.push_str(&format!("\nPara instalar el servicio: {omabot} service install; luego actívalo con {omabot} service enable --ahora"));
    } else if p.get("ActiveState") != "active" && p.get("UnitFileState") == "masked" {
        out.push_str(&format!(
            "\nPara desenmascararlo y arrancarlo: systemctl --user unmask omabotd.service; luego ejecuta {omabot} service enable --ahora",
        ));
    } else if p.get("ActiveState") != "active" && p.get("UnitFileState") == "disabled" {
        out.push_str(&format!(
            "\nPara habilitarlo y arrancarlo: {omabot} service enable --ahora"
        ));
    } else if p.get("ActiveState") == "inactive" && p.get("UnitFileState") == "enabled" {
        out.push_str(&format!(
            "\nPara arrancarlo ahora: {omabot} service enable --ahora"
        ));
    }
    let fragment = p.get("FragmentPath");
    if !fragment.is_empty() && Path::new(fragment) != unit {
        out.push_str(&format!("\nCargada de: {fragment}"));
    }
    if !matches!(p.get("MainPID"), "" | "0") {
        out.push_str(&format!("\nPID:      {}", p.get("MainPID")));
    }
    if !matches!(p.get("NRestarts"), "" | "0") {
        out.push_str(&format!("\nReinicios automáticos: {}", p.get("NRestarts")));
    }
    if !matches!(p.get("Result"), "" | "success") {
        out.push_str(&format!(
            "\nÚltimo fallo: {} (omabot logs --journal)",
            p.get("Result")
        ));
    }
    if p.get("ActiveState") == "failed" {
        out.push_str(&format!(
            "\nPara volver a intentarlo: systemctl --user reset-failed omabotd y \
             {omabot} service enable --ahora",
        ));
    }
    if renew(env, true, None).is_ok_and(|plan| plan.starts_with("Se renovaría")) {
        let _ = write!(
            out,
            "\nHay una unidad más nueva. Para ponerla: {omabot} service install y después \
             systemctl --user daemon-reload; vale desde el próximo reinicio de omabotd"
        );
    }
    if p.get("NeedDaemonReload") == "yes" {
        out.push_str("\nLa unidad ha cambiado en disco: systemctl --user daemon-reload");
    }
    if let Ok((_, current @ (Installed::Untouched(..) | Installed::Modified(_)))) = &current {
        let _ = match service_data_dir(current, systemctl) {
            Ok(data) => write!(out, "\nDatos:    {data:?}"),
            Err(why) => write!(out, "\nDatos:    sin confirmar ({why})"),
        };
    }
    Ok(out)
}

/// ¿Es `path` (lo que dice systemd, con los enlaces que tenga) el fichero `id`?
fn is_file(path: &str, id: Id) -> bool {
    fs::metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == id)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopPolicy {
    Refuse,
    Allow,
    Verify,
}

/// Aparta y borra solo la unidad acreditada. El fd abierto impide reutilizar su inodo
/// mientras systemd recarga. Si aparece algo ajeno en la carpeta privada, se conserva.
fn remove_managed_unit(dir: &UnitDir, old: &str, id: Id, systemctl: Systemctl) -> Res<()> {
    let unit = dir.shown(UNIT);
    let pin = openat(
        &dir.fd,
        UNIT,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(fs::File::from)
    .map_err(|e| format!("abriendo {unit}: {e}"))?;
    let meta = pin.metadata().map_err(|e| format!("leyendo {unit}: {e}"))?;
    if (meta.dev(), meta.ino()) != id {
        return Err(format!("{unit} ha cambiado mientras la quitaba"));
    }

    let name = format!(".{UNIT}.{}.quitada", std::process::id());
    let path = dir.path.join(&name);
    mkdirat(&dir.fd, name.as_str(), Mode::from_raw_mode(0o700))
        .map_err(|e| format!("creando {}: {e}", path.display()))?;
    let fd = open_dir(&dir.fd, Path::new(&name), &path, false)?
        .ok_or_else(|| format!("ha desaparecido {}", path.display()))?;
    let private = UnitDir { fd, path };
    let result = (|| {
        renameat_with(&dir.fd, UNIT, &private.fd, UNIT, RenameFlags::NOREPLACE)
            .map_err(|e| format!("retirando {unit}: {e}"))?;
        let is_original = || matches!(private.look(UNIT), Ok(Installed::Untouched(text, now)) if now == id && text == old);
        if !is_original() {
            return Err(format!(
                "{unit} ha cambiado mientras la quitaba: {}",
                dir.put_back(&private, UNIT)
            ));
        }
        let reload = systemctl(&["daemon-reload"]);
        if !is_original() {
            return Err(format!(
                "la unidad apartada ha cambiado durante la recarga: no toco {}",
                private.shown(UNIT)
            ));
        }
        if let Err(e) = reload {
            return Err(format!(
                "systemd no se ha recargado ({e}). De la unidad {unit}: {}",
                dir.put_back(&private, UNIT)
            ));
        }
        private
            .remove(UNIT)
            .map_err(|e| format!("servicio quitado, pero queda {}: {e}", private.shown(UNIT)))
    })();
    // Solo se retira la carpeta si está vacía. Nunca se limpia de forma recursiva.
    if let (Ok(opened), Ok(named)) = (
        fstat(&private.fd),
        statat(&dir.fd, name.as_str(), AtFlags::SYMLINK_NOFOLLOW),
    ) && (opened.st_dev, opened.st_ino) == (named.st_dev, named.st_ino)
    {
        let _ = unlinkat(&dir.fd, name.as_str(), AtFlags::REMOVEDIR);
    }
    result
}

/// Las carpetas privadas que dejó un corte dentro de [`remove_managed_unit`].
fn cut_removals(dir: &UnitDir) -> Res<Vec<UnitDir>> {
    let fail = |e: std::io::Error| format!("leyendo {}: {e}", dir.path.display());
    let start = format!(".{UNIT}.");
    let mut found = Vec::new();
    for entry in fs::read_dir(&dir.path).map_err(fail)? {
        let name = entry.map_err(fail)?.file_name();
        if name
            .to_str()
            .is_some_and(|n| n.starts_with(&start) && n.ends_with(".quitada"))
        {
            let path = dir.path.join(&name);
            if let Some(fd) = open_dir(&dir.fd, Path::new(&name), &path, false)? {
                found.push(UnitDir { fd, path });
            }
        }
    }
    Ok(found)
}

/// Termina una retirada cortada. El fichero ya no está en su sitio, pero systemd puede seguir con la
/// unidad cargada: hasta que confirme que no, no se limpia nada.
fn finish_removal(dir: &UnitDir, cut: &[UnitDir], systemctl: Systemctl) -> Res<String> {
    let unsure = |why: String| {
        format!(
            "una retirada anterior del servicio se quedó a medias y no se puede dar por terminada. \
             Resuélvelo y repite la orden: {why}"
        )
    };
    systemctl(&["daemon-reload"]).map_err(unsure)?;
    let p = Properties::query(systemctl).map_err(unsure)?;
    if !p.verified_stopped().map_err(unsure)? {
        return Err(unsure(
            "omabotd sigue en marcha. Páralo con systemctl --user stop omabotd".into(),
        ));
    }
    if p.get("LoadState") != "not-found" {
        return Err(unsure(format!(
            "systemd aún conoce un servicio omabotd. Míralo con systemctl --user cat omabotd ({:?})",
            p.get("FragmentPath")
        )));
    }
    let mut out =
        "Servicio quitado: se ha terminado una retirada que se quedó a medias.".to_owned();
    for private in cut {
        match private.look(UNIT)? {
            Installed::Missing => {}
            Installed::Untouched(..) => private.remove(UNIT).map_err(|e| {
                format!("servicio quitado, pero queda {}: {e}", private.shown(UNIT))
            })?,
            Installed::Modified(_) | Installed::NotAFile => {
                let _ = write!(
                    out,
                    "\nNo toco {}, que no es la unidad de omaBOT.",
                    private.shown(UNIT)
                );
                continue;
            }
        }
        // Solo se deja quitar vacía.
        if let Some(name) = private.path.file_name() {
            let _ = unlinkat(&dir.fd, name, AtFlags::REMOVEDIR);
        }
    }
    Ok(out)
}

/// Quita solo la unidad. Comprueba todo antes de tocar nada: si systemctl falla, el fichero
/// se queda.
fn uninstall(env: &Env, force: bool, stop: StopPolicy, systemctl: Systemctl) -> Res<String> {
    let unit = env.unit();
    let (dir, current) = installed(env)?;
    let Some(dir) = dir else {
        return Ok("La unidad no está instalada: nada que quitar.".into());
    };
    let id = match &current {
        Installed::Missing => {
            let cut = cut_removals(&dir)?;
            return if cut.is_empty() {
                Ok("La unidad no está instalada: nada que quitar.".into())
            } else {
                finish_removal(&dir, &cut, systemctl)
            };
        }
        Installed::NotAFile => {
            return Err(format!(
                "{} es un enlace o está enmascarada: no la ha puesto omaBOT. Quítala con \
                 systemctl --user disable omabotd (o unmask)",
                unit.display()
            ));
        }
        Installed::Modified(_) if !force => {
            return Err(format!(
                "{} no la generó omaBOT o la has cambiado: no la borro. Con --forzar la \
                 aparto a una copia",
                unit.display()
            ));
        }
        Installed::Modified(id) | Installed::Untouched(_, id) => *id,
    };
    let p = Properties::query(systemctl)?;
    let state = p.get("ActiveState");
    let running = if stop == StopPolicy::Verify {
        !p.verified_stopped()?
    } else {
        !matches!(state, "inactive" | "failed")
    };
    // `disable` y `--now` van por nombre: si systemd tiene cargada otra, no son para ella.
    let fragment = p.get("FragmentPath");
    let unknown = fragment.is_empty() && p.get("LoadState") == "not-found" && !running;
    if !unknown && !is_file(fragment, id) {
        return Err(format!(
            "systemd no tiene cargada {}, sino {}: no paro, desactivo ni borro nada. Mírala con \
             systemctl --user cat omabotd",
            unit.display(),
            if fragment.is_empty() {
                "otra que no sé cuál es"
            } else {
                fragment
            }
        ));
    }
    // El fichero es el mismo, pero lo que systemd tiene en memoria puede ser de antes de cambiarlo.
    if !unknown && p.get("NeedDaemonReload") == "yes" {
        return Err(
            "la unidad o sus drop-ins han cambiado desde que systemd los cargó: no paro, \
             desactivo ni borro nada. Ejecuta systemctl --user daemon-reload y repite la orden"
                .into(),
        );
    }
    if running && stop == StopPolicy::Refuse {
        return Err(format!(
            "omabotd está en marcha (estado: {}): pararlo corta los turnos de los bots. \
             Con --parar lo paro y quito el servicio",
            if state.is_empty() {
                "desconocido"
            } else {
                state
            }
        ));
    }
    let mut failed = state == "failed";
    if running {
        if stop == StopPolicy::Verify {
            eprintln!("Se va a parar omabotd. Esto puede interrumpir turnos en curso.");
        }
        systemctl(&["disable", "--now", UNIT])?;
        if stop == StopPolicy::Verify {
            let stopped = Properties::query(systemctl).map_err(|err| {
                format!("No se pudo verificar la parada. No se retira la unidad: {err}")
            })?;
            if !stopped.verified_stopped()? {
                return Err(
                    "omabotd sigue en marcha o en estado desconocido. No se retira la unidad."
                        .into(),
                );
            }
            failed = stopped.get("ActiveState") == "failed";
        }
    } else if !unknown {
        systemctl(&["disable", UNIT])?;
    }
    if failed {
        systemctl(&["reset-failed", UNIT])?;
    }
    let after = if running {
        "El servicio ya está parado y desactivado"
    } else {
        "El servicio ya está desactivado"
    };
    let mut out = if let Installed::Untouched(old, _) = &current {
        remove_managed_unit(&dir, old, id, systemctl)
            .map_err(|e| format!("{e}.\n{after}: revisa la unidad antes de repetir la orden"))?;
        format!("Servicio quitado: {}", unit.display())
    } else {
        let aside = dir
            .back_up(UNIT)
            .map_err(|e| format!("{e}.\n{after}: repite la orden para quitarlo"))?;
        if let Err(e) = systemctl(&["daemon-reload"]) {
            return Err(format!(
                "systemd no se ha recargado ({e}). De la unidad {}: {}.\n{after}: repite la orden \
                 para quitarlo o reactívalo con {} service enable",
                unit.display(),
                dir.put_back(&dir, &aside),
                env.omabot
            ));
        }
        format!("Servicio quitado; tu unidad está en {}", dir.shown(&aside))
    };
    out.push_str(
        "\nSe conservan los datos de omaBOT, sus logs, el binario y tus drop-ins \
         (omabotd.service.d).",
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Configuración y binario temporales, y un `systemctl` que solo apunta las llamadas.
    struct Fixture {
        dir: tempfile::TempDir,
        env: Env,
        calls: Vec<String>,
        active: &'static str,
        unit_file_state: &'static str,
        stays_active: bool,
        initial_stop_status: Option<&'static str>,
        final_stop_status: Option<Res<&'static str>>,
        fail: Option<&'static str>,
        /// `LoadState` y `FragmentPath` de systemd; sin él, la unidad gestionada.
        loaded: Option<(&'static str, PathBuf)>,
        /// Al llegar a esa orden, otro proceso escribe ese texto en la unidad.
        meddle: Option<(&'static str, &'static str)>,
        /// `NeedDaemonReload`.
        stale: &'static str,
        /// Lo que añaden los drop-ins a `systemctl show`, y el entorno del systemd de la sesión.
        extra: String,
        manager: String,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let bin_dir = dir.path().join("bin");
            fs::create_dir(&bin_dir).unwrap();
            let bin = bin_dir.join("omabotd");
            fs::write(&bin, "").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            let env = Env {
                config: dir.path().join("config"),
                bin_dir: Some(bin_dir),
                path: None,
                omabot: "omabot".into(),
            };
            Self {
                dir,
                env,
                calls: Vec::new(),
                active: "inactive",
                unit_file_state: "enabled",
                stays_active: false,
                initial_stop_status: None,
                final_stop_status: None,
                fail: None,
                loaded: None,
                meddle: None,
                stale: "no",
                extra: "Environment=RUST_LOG=info\n".into(),
                manager: "HOME=/casa\nLANG=C\n".into(),
            }
        }

        fn run(&mut self, line: &str) -> Res<String> {
            let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            self.with_systemctl(|env, systemctl| run(&args, env, systemctl))
        }

        fn with_systemctl(
            &mut self,
            action: impl FnOnce(&Env, Systemctl<'_>) -> Res<String>,
        ) -> Res<String> {
            let (calls, mut active, fail) = (&mut self.calls, self.active, self.fail);
            let unit_file_state = self.unit_file_state;
            let stays_active = self.stays_active;
            let initial_stop_status = self.initial_stop_status;
            let final_stop_status = self.final_stop_status.clone();
            let mut stop_requested = false;
            let (unit, meddle, stale) = (self.env.unit(), self.meddle, self.stale);
            let loaded = self.loaded.clone();
            let (load, fragment) = loaded.unwrap_or_else(|| ("loaded", unit.clone()));
            let fragment = fragment.display();
            let (extra, manager) = (self.extra.clone(), self.manager.clone());
            let bin = self.dir.path().join("bin/omabotd");
            let exec = if extra.contains("ExecStart=") {
                String::new()
            } else {
                let bin = bin.display();
                format!("ExecStart={{ path={bin} ; argv[]={bin} ; ignore_errors=no ; pid=0 }}\n")
            };
            action(&self.env, &mut |args| {
                calls.push(args[..args.len().min(2)].join(" "));
                if let Some((step, text)) = meddle
                    && step == args[0]
                {
                    fs::write(&unit, text).unwrap();
                }
                if fail == Some(args[0]) {
                    return Err("fallo ficticio".into());
                }
                if args.starts_with(&["disable", "--now"]) {
                    stop_requested = true;
                    if !stays_active {
                        active = "inactive";
                    }
                }
                Ok(if args[0] == "show-environment" {
                    manager.clone()
                } else if args[0] == "show" && args[2].contains("ExecStart") {
                    format!("FragmentPath={fragment}\nNeedDaemonReload={stale}\n{exec}{extra}")
                } else if args[0] == "show" {
                    let override_status = if stop_requested {
                        final_stop_status.clone().transpose()?
                    } else {
                        initial_stop_status
                    };
                    let pid = if matches!(active, "inactive" | "failed") {
                        0
                    } else {
                        4242
                    };
                    let default_status = format!("ActiveState={active}\nMainPID={pid}");
                    let stop_status = override_status.unwrap_or(&default_status);
                    format!(
                        "LoadState={load}\n{stop_status}\nSubState=prueba\n\
                         FragmentPath={fragment}\nUnitFileState={unit_file_state}\nNRestarts=3\n\
                         Result=exit-code\nNeedDaemonReload={stale}\n"
                    )
                } else {
                    String::new()
                })
            })
        }

        fn unit_text(&self) -> String {
            fs::read_to_string(self.env.unit()).unwrap()
        }

        fn backup(&self, n: u32) -> PathBuf {
            self.env
                .unit()
                .with_file_name(format!("omabotd.service.anterior-{n}"))
        }

        /// Nombres en la carpeta de la unidad, ordenados: para ver que no quedan restos.
        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(self.env.unit().parent().unwrap()).unwrap();
            let mut names: Vec<String> = entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    fn directives() -> Vec<(&'static str, &'static str)> {
        TEMPLATE
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .collect()
    }

    fn plan_line<'a>(out: &'a str, label: &str) -> &'a str {
        out.lines()
            .find(|line| line.starts_with(label))
            .unwrap_or_else(|| panic!("falta la línea {label:?} en {out:?}"))
    }

    #[test]
    fn template_keeps_the_agreed_hardening() {
        let found = directives();
        for wanted in [
            ("Restart", "on-failure"),
            ("NoNewPrivileges", "yes"),
            ("PrivateTmp", "yes"),
            ("ProtectSystem", "strict"),
            ("ReadWritePaths", "%h %t"),
        ] {
            assert!(found.contains(&wanted), "falta {wanted:?}");
        }
        // Rompen los motores o su sandbox (docs/servicio.md): no vuelven sin probarlo.
        for banned in [
            "MemoryDenyWriteExecute",
            "RestrictNamespaces",
            "ProtectHome",
            "ProtectKernelTunables",
            "ProtectKernelLogs",
            "ProtectProc",
            "ProcSubset",
            "PrivateNetwork",
            "PrivateDevices",
            "RestrictSUIDSGID",
        ] {
            assert!(!found.iter().any(|(k, _)| *k == banned), "sobra {banned}");
        }
        assert_eq!(found.iter().filter(|(k, _)| *k == "ExecStart").count(), 1);
    }

    #[test]
    fn template_limits_restarts_in_the_right_sections() {
        let mut section = "";
        let mut found = Vec::new();
        for line in TEMPLATE.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line;
            } else if let Some((key, value)) = line.split_once('=')
                && matches!(
                    key,
                    "StartLimitIntervalSec" | "StartLimitBurst" | "RestartSec"
                )
            {
                found.push((section, key, value));
            }
        }
        found.sort_unstable();
        assert_eq!(
            found,
            [
                ("[Service]", "RestartSec", "5"),
                ("[Unit]", "StartLimitBurst", "5"),
                ("[Unit]", "StartLimitIntervalSec", "300"),
            ]
        );
    }

    #[test]
    fn install_writes_the_unit_and_never_calls_systemctl() {
        let mut f = Fixture::new();
        let out = f.run("install").unwrap();
        assert!(out.contains("instalada") && out.contains("No se ha activado"));
        let text = f.unit_text();
        let bin = f.dir.path().join("bin/omabotd");
        assert!(text.contains(&format!("\nExecStart={}\n", bin.display())));
        assert!(!text.contains("ExecStart=%h"));
        assert!(is_untouched(&text));
        // Repetir no cambia nada.
        assert!(f.run("install").unwrap().contains("Ya estaba instalada"));
        assert_eq!(f.unit_text(), text);
        assert!(f.calls.is_empty(), "{:?}", f.calls);
        let names = fs::read_dir(f.env.unit().parent().unwrap()).unwrap();
        assert_eq!(names.count(), 1, "no quedan temporales ni copias");
    }

    #[test]
    fn first_installation_renders_the_profile_identity_in_the_owned_unit() {
        let id = "abababababababababababababababab";
        let mut f = Fixture::new();
        f.run(&format!("install --perfil-nuevo {id}")).unwrap();
        let text = fs::read_to_string(f.env.unit()).unwrap();
        assert!(is_untouched(&text));
        assert!(text.contains(&format!("\nEnvironment=OMABOT_INSTALLATION_ID={id}\n")));
        assert!(
            f.run(&format!("install --perfil-nuevo {id}"))
                .unwrap()
                .contains("Ya estaba instalada")
        );
        assert!(f.run("install --perfil-nuevo otro").is_err());
        assert_eq!(fs::read_to_string(f.env.unit()).unwrap(), text);
    }

    #[test]
    fn reinstalling_the_unit_keeps_the_identity_that_allows_updates() {
        let id = "abababababababababababababababab";
        let warning = "no se puede actualizar desde la aplicación";
        let mut f = Fixture::new();
        assert!(f.run("install").unwrap().contains(warning));
        fs::remove_file(f.env.unit()).unwrap();
        let out = f.run(&format!("install --perfil-nuevo {id}")).unwrap();
        assert!(!out.contains(warning), "{out}");
        let text = f.unit_text();
        assert!(f.run("install").unwrap().contains("Ya estaba instalada"));
        assert_eq!(f.unit_text(), text);
        // Una unidad de una versión anterior se renueva sin perderla.
        let body = format!(
            "[Service]\nExecStart=/opt/viejo/omabotd\nEnvironment=OMABOT_INSTALLATION_ID={id}\n"
        );
        fs::write(f.env.unit(), format!("{MARK}{}\n{body}", checksum(&body))).unwrap();
        let out = f.run("install").unwrap();
        assert!(
            out.contains("actualizada") && !out.contains(warning),
            "{out}"
        );
        assert_eq!(f.unit_text(), text);
    }

    #[test]
    fn first_installation_preserves_a_different_managed_unit() {
        let mut f = Fixture::new();
        f.run("install --perfil-nuevo abababababababababababababababab")
            .unwrap();
        let text = f.unit_text();
        let inode = fs::metadata(f.env.unit()).unwrap().ino();
        for force in ["", " --forzar"] {
            let err = f
                .run(&format!(
                    "install --perfil-nuevo cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd{force}"
                ))
                .unwrap_err();
            assert!(err.contains("no la toco"), "{err}");
        }
        assert_eq!(f.unit_text(), text);
        assert_eq!(fs::metadata(f.env.unit()).unwrap().ino(), inode);
        assert_eq!(f.names().len(), 1);
        assert!(f.calls.is_empty());
    }

    #[test]
    fn install_updates_an_untouched_older_unit() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        let body = "[Service]\nExecStart=/opt/viejo/omabotd\n";
        fs::write(f.env.unit(), format!("{MARK}{}\n{body}", checksum(body))).unwrap();
        assert!(f.run("install").unwrap().contains("actualizada"));
        assert!(!f.unit_text().contains("/opt/viejo"));
        assert!(!f.backup(1).exists());
    }

    #[test]
    fn renewing_keeps_the_program_and_identity_and_respects_changes() {
        let id = "abababababababababababababababab";
        let mut f = Fixture::new();
        assert!(f.run("renovar").is_err());
        assert!(!f.env.unit().exists());
        f.run(&format!("install --perfil-nuevo {id}")).unwrap();
        let current = f.unit_text();
        assert!(f.run("renovar").unwrap().contains("al día"));
        assert!(!f.run("status").unwrap().contains("unidad más nueva"));

        // La de una versión anterior, sin una directiva de ahora.
        let body: String = current
            .lines()
            .skip(1)
            .filter(|line| *line != "PrivateTmp=yes")
            .map(|line| format!("{line}\n"))
            .collect();
        let old = format!("{MARK}{}\n{body}", checksum(&body));
        for command in ["renovar", "install"] {
            fs::write(f.env.unit(), &old).unwrap();
            assert!(f.run("renovar --simular").unwrap().contains("Se renovaría"));
            let apart = f.dir.path().join("nueva");
            let to_file = format!("renovar --salida {}", apart.display());
            f.run(&to_file).unwrap();
            assert_eq!(fs::read_to_string(&apart).unwrap(), current);
            assert!(f.run(&to_file).is_err(), "no pisa un fichero");
            fs::remove_file(&apart).unwrap();
            assert!(f.run("status").unwrap().contains("unidad más nueva"));
            assert_eq!(f.unit_text(), old);
            f.run(command).unwrap();
            assert_eq!(f.unit_text(), current, "{command}");
        }

        let mine = old + "Nice=5\n";
        fs::write(f.env.unit(), &mine).unwrap();
        let why = f.run("renovar").unwrap_err();
        assert!(why.contains("\n  PrivateTmp=yes\n"), "{why}");
        assert!(!why.contains("ExecStart="), "{why}");
        assert!(why.contains(&format!("--perfil-nuevo {id} || ")), "{why}");
        let unit = f.env.unit().display().to_string();
        assert!(
            why.contains(&format!("ln -T -- '{unit}' '{unit}.mia' && ")),
            "{why}"
        );
        // Una copia anterior no se pisa ni deja la orden sin efecto: se usa otro nombre.
        fs::write(format!("{unit}.mia"), "anterior").unwrap();
        fs::write(format!("{unit}.mia.2"), "anterior").unwrap();
        let why = f.run("renovar").unwrap_err();
        assert!(why.contains(&format!(" '{unit}.mia.3' && ")), "{why}");
        assert!(
            why.contains(&format!("mv -fT -- '{unit}.mia.3' '{unit}'; false")),
            "{why}"
        );
        fs::remove_file(format!("{unit}.mia")).unwrap();
        fs::remove_file(format!("{unit}.mia.2")).unwrap();
        assert_eq!(f.unit_text(), mine);
        // Forzar también conserva la identidad, si es de las que pone el instalador.
        f.run("install --forzar").unwrap();
        assert_eq!(f.unit_text(), current);
        assert_eq!(fs::read_to_string(f.backup(1)).unwrap(), mine);
        fs::write(f.env.unit(), mine.replace(id, "otra cosa")).unwrap();
        assert!(!f.run("renovar").unwrap_err().contains("--perfil-nuevo"));
        f.run("install --forzar").unwrap();
        assert!(!f.unit_text().contains("OMABOT_INSTALLATION_ID"));
        assert!(f.calls.iter().all(|call| call.starts_with("show")));
    }

    #[test]
    fn install_does_not_overwrite_changes_without_force() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        let mine = f.unit_text() + "Nice=5\n";
        fs::write(f.env.unit(), &mine).unwrap();
        let err = f.run("install").unwrap_err();
        assert!(err.contains("--forzar") && err.contains("drop-in"), "{err}");
        assert_eq!(f.unit_text(), mine);

        for n in [1, 2] {
            fs::write(f.env.unit(), &mine).unwrap();
            f.run("install --forzar").unwrap();
            assert!(is_untouched(&f.unit_text()));
            assert_eq!(fs::read_to_string(f.backup(n)).unwrap(), mine);
        }
        assert!(f.calls.is_empty());
    }

    #[test]
    fn a_masked_unit_is_respected() {
        let mut f = Fixture::new();
        let unit = f.env.unit();
        fs::create_dir_all(unit.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/dev/null", &unit).unwrap();
        assert!(f.run("install").unwrap_err().contains("enmascarada"));
        assert!(f.run("uninstall --forzar").is_err());
        assert!(fs::symlink_metadata(&unit).unwrap().is_symlink());
        assert!(f.calls.is_empty());
    }

    #[test]
    fn install_rejects_missing_and_unsafe_binaries() {
        let mut f = Fixture::new();
        assert!(f.run("install --bin /no/existe/omabotd").is_err());
        assert!(f.run("install --bin").is_err());
        for bad in ["/opt/a b/omabotd", "/opt/%h/omabotd", "omabotd", "/a\nb"] {
            assert!(render(Path::new(bad), None).is_err(), "{bad}");
        }
        fs::remove_file(f.dir.path().join("bin/omabotd")).unwrap();
        assert!(f.run("install").unwrap_err().contains("--bin"));
        assert!(!f.env.unit().exists());
    }

    #[test]
    fn enable_needs_the_unit_and_starts_only_when_asked() {
        let mut f = Fixture::new();
        assert!(f.run("enable").unwrap_err().contains("service install"));
        assert!(f.calls.is_empty());
        f.run("install").unwrap();
        f.run("enable").unwrap();
        assert_eq!(f.calls, ["daemon-reload", "enable omabotd.service"]);
        f.calls.clear();
        f.run("enable --ahora").unwrap();
        assert_eq!(f.calls, ["daemon-reload", "enable --now"]);
        f.fail = Some("enable");
        assert!(f.run("enable").is_err());
    }

    const PACKAGE_SHOW: &str = "FragmentPath=/usr/lib/systemd/user/omabotd.service\n\
NeedDaemonReload=no\nExecStart={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ; ignore_errors=no ; }\n\
ExecStartEx={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ; flags= ; }\n\
NoNewPrivileges=yes\nPrivateTmp=yes\nProtectSystem=strict\nReadWritePaths=/casa /run/user/1000\n\
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK\nRestrictRealtime=yes\n\
SystemCallFilter=~@clock @module @raw-io @reboot @swap\nSystemCallErrorNumber=1\n\
RootDirectory=\nRootImage=\nBindPaths=\nBindReadOnlyPaths=\nTemporaryFileSystem=\n\
EnvironmentFiles=\nUnsetEnvironment=\nExecCondition=\nExecStartPre=\nExecStartPost=\nExecStop=\n\
ExecStopPost=\nExecReload=\nPassEnvironment=\n\
Environment=RUST_LOG=info PATH=/casa/.local/bin:/casa/.cargo/bin:/usr/local/bin:/usr/bin\n";

    fn fake_expand(groups: &[&str]) -> Res<std::collections::BTreeSet<String>> {
        groups
            .iter()
            .map(|group| match *group {
                "@clock" => Ok("clock_settime".to_owned()),
                "@module" => Ok("init_module".to_owned()),
                "@raw-io" => Ok("iopl".to_owned()),
                "@reboot" => Ok("reboot".to_owned()),
                "@swap" => Ok("swapon".to_owned()),
                _ => Err("grupo desconocido".to_owned()),
            })
            .collect()
    }

    #[test]
    fn package_unit_requires_every_effective_protection() {
        let shown = PACKAGE_SHOW;
        let manager = "HOME=/casa\nXDG_RUNTIME_DIR=/run/user/1000\n";
        assert!(verify_package_unit(shown, manager, &mut fake_expand).is_ok());
        let expanded = shown.replace(
            "~@clock @module @raw-io @reboot @swap",
            "~swapon reboot iopl init_module clock_settime",
        );
        assert!(verify_package_unit(&expanded, manager, &mut fake_expand).is_ok());
        assert!(
            verify_package_unit(&expanded.replace(" iopl", ""), manager, &mut fake_expand).is_err()
        );
        for (old, new) in [
            ("ProtectSystem=strict", "ProtectSystem=no"),
            ("NoNewPrivileges=yes", "NoNewPrivileges=no"),
            ("ReadWritePaths=/casa /run/user/1000", "ReadWritePaths=/"),
            ("AF_NETLINK", "AF_PACKET"),
            ("~@clock @module @raw-io @reboot @swap", "~@clock"),
            ("BindPaths=", "BindPaths=/:/"),
            ("ExecStartPre=", "ExecStartPre=/bin/true"),
            ("flags= ;", "flags=fully-privileged ;"),
            ("flags= ;", "flags=privileged ;"),
            (
                "Environment=RUST_LOG=info",
                "Environment=OMABOT_DATA_DIR=/tmp/otro RUST_LOG=info",
            ),
            (
                "SystemCallErrorNumber=1",
                "SystemCallErrorNumber=desconocido",
            ),
        ] {
            assert!(
                verify_package_unit(&shown.replace(old, new), manager, &mut fake_expand).is_err()
            );
        }
        assert!(verify_package_unit(shown, "HOME=/casa\n", &mut fake_expand).is_err());
        assert!(
            verify_package_unit(
                &shown.replace(
                    "ExecStartEx={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ; flags= ; }\n",
                    ""
                ),
                manager,
                &mut fake_expand
            )
            .is_err()
        );
        assert!(
            verify_package_unit(
                &format!("{shown}PrivateTmp=no\n"),
                manager,
                &mut fake_expand
            )
            .is_err()
        );
    }

    #[test]
    fn package_start_ex_uses_the_flags_in_a_real_systemd_262_shape() {
        // Captura saneada del integrador; se adapta solo el ejecutable de sleep a omabotd.
        let line = "ExecStartEx={ path=/usr/bin/sleep ; argv[]=sleep 30 ; flags= ; start_time=[<omitido>] ; stop_time=[<omitido>] ; pid=<omitido> ; code=(null) ; status=0/0 }";
        let adapted = line
            .replace("/usr/bin/sleep", "/usr/bin/omabotd")
            .replace("argv[]=sleep 30", "argv[]=/usr/bin/omabotd");
        let shown = PACKAGE_SHOW.replace(
            "ExecStartEx={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ; flags= ; }",
            &adapted,
        );
        let manager = "HOME=/casa\nXDG_RUNTIME_DIR=/run/user/1000\n";
        assert!(verify_package_unit(&shown, manager, &mut fake_expand).is_ok());
        assert!(
            verify_package_unit(
                &shown.replace("flags= ;", "flags=privileged ;"),
                manager,
                &mut fake_expand
            )
            .is_err()
        );
    }

    #[test]
    fn package_filter_accepts_real_systemd_262_output_and_rejects_weakened_output() {
        // Muestra de servicios temporales systemd 262 x86_64; no es una instalación real del paquete.
        let calls = "adjtimex clock_adjtime clock_adjtime64 clock_settime clock_settime64 delete_module finit_module init_module ioperm iopl kexec_file_load kexec_load pciconfig_iobase pciconfig_read pciconfig_write reboot s390_pci_mmio_read s390_pci_mmio_write settimeofday swapoff swapon";
        let groups = "@clock\n    # Change the system time\n    adjtimex\n    clock_adjtime\n    clock_adjtime64\n    clock_settime\n    clock_settime64\n    settimeofday\n\n@module\n    # Loading and unloading of kernel modules\n    delete_module\n    finit_module\n    init_module\n\n@raw-io\n    # Raw I/O port access\n    ioperm\n    iopl\n    pciconfig_iobase\n    pciconfig_read\n    pciconfig_write\n    s390_pci_mmio_read\n    s390_pci_mmio_write\n\n@reboot\n    # Reboot and reboot preparation/kexec\n    kexec_file_load\n    kexec_load\n    reboot\n\n@swap\n    # Enable/disable swap devices\n    swapoff\n    swapon\n";
        let expected_groups = ["@clock", "@module", "@raw-io", "@reboot", "@swap"];
        assert_eq!(
            parse_syscall_groups(groups, &expected_groups).unwrap(),
            calls
                .split_whitespace()
                .map(str::to_owned)
                .collect::<std::collections::BTreeSet<_>>()
        );
        assert!(
            parse_syscall_groups(
                groups.replace("@swap", "@unknown").as_str(),
                &expected_groups
            )
            .is_err()
        );
        let shown = PACKAGE_SHOW
            .replace(
                "~@clock @module @raw-io @reboot @swap",
                &format!("~{calls}"),
            )
            .replace(
                "AF_UNIX AF_INET AF_INET6 AF_NETLINK",
                "AF_INET AF_INET6 AF_NETLINK AF_UNIX",
            );
        let mut expected = |_: &[&str]| Ok(calls.split_whitespace().map(str::to_owned).collect());
        let manager = "HOME=/casa\nXDG_RUNTIME_DIR=/run/user/1000\n";
        assert!(verify_package_unit(&shown, manager, &mut expected).is_ok());
        assert!(
            verify_package_unit(
                &shown.replace(" swapoff swapon", ""),
                manager,
                &mut expected
            )
            .is_err()
        );
        assert!(
            verify_package_unit(
                &shown.replace("AF_NETLINK AF_UNIX", "AF_NETLINK AF_PACKET AF_UNIX"),
                manager,
                &mut expected
            )
            .is_err()
        );
        assert!(
            verify_package_unit(
                &shown.replace(" swapon", " swapon extra_syscall"),
                manager,
                &mut expected
            )
            .is_ok()
        );
    }

    #[test]
    fn package_enable_checks_systemd_before_activating() {
        let mut f = Fixture::new();
        f.env.bin_dir = Some(PathBuf::from("/usr/bin"));
        for (shown, should_enable) in [
            (PACKAGE_SHOW.to_owned(), true),
            (
                PACKAGE_SHOW.replace("NoNewPrivileges=yes", "NoNewPrivileges=no"),
                false,
            ),
            (
                PACKAGE_SHOW.replace("ExecStartPre=", "ExecStartPre=/bin/true"),
                false,
            ),
            (
                PACKAGE_SHOW.replace("flags= ;", "flags=fully-privileged ;"),
                false,
            ),
            (
                PACKAGE_SHOW.replace(
                    "ExecStart={ path=/usr/bin/omabotd ;",
                    "ExecStart={ path=/tmp/otro ;",
                ),
                false,
            ),
            (
                PACKAGE_SHOW.replace(
                    "ExecStart={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ;",
                    "ExecStart={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd --otro ;",
                ),
                false,
            ),
            (
                PACKAGE_SHOW.replace(
                    "ExecStartEx={ path=/usr/bin/omabotd ;",
                    "ExecStartEx={ path=/tmp/otro ;",
                ),
                false,
            ),
            (
                PACKAGE_SHOW.replace(
                    "ExecStartEx={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd ;",
                    "ExecStartEx={ path=/usr/bin/omabotd ; argv[]=/usr/bin/omabotd --otro ;",
                ),
                false,
            ),
            (
                PACKAGE_SHOW.replace(
                    "Environment=RUST_LOG=info",
                    "Environment=OMABOT_DATA_DIR=/tmp/otro RUST_LOG=info",
                ),
                false,
            ),
        ] {
            let mut calls = Vec::new();
            let result = enable_checked(
                &f.env,
                true,
                &mut |args| {
                    calls.push(args[0].to_owned());
                    Ok(match args[0] {
                        "show" => {
                            let requested = args
                                .iter()
                                .find_map(|arg| arg.strip_prefix("--property="))
                                .expect("se solicitan propiedades a systemd");
                            let properties: Vec<&str> = requested.split(',').collect();
                            assert!(properties.contains(&"ExecStart"));
                            assert!(properties.contains(&"ExecStartEx"));
                            shown
                                .lines()
                                .filter(|line| {
                                    line.split_once('=')
                                        .is_some_and(|(key, _)| properties.contains(&key))
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        }
                        "show-environment" => "HOME=/casa\nXDG_RUNTIME_DIR=/run/user/1000\n".into(),
                        _ => String::new(),
                    })
                },
                &mut fake_expand,
            );
            assert_eq!(result.is_ok(), should_enable);
            assert_eq!(calls.contains(&"enable".to_owned()), should_enable);
        }
    }

    #[test]
    fn package_enable_only_accepts_omitted_lists_after_typed_empty_confirmation() {
        let mut f = Fixture::new();
        f.env.bin_dir = Some(PathBuf::from("/usr/bin"));
        let shown = PACKAGE_SHOW.replace("ExecStartPre=\n", "");
        for confirmed in [true, false] {
            let mut calls = Vec::new();
            let mut checked = Vec::new();
            let result = enable_with_properties(
                &f.env,
                true,
                &mut |args| {
                    calls.push(args[0].to_owned());
                    Ok(match args[0] {
                        "show" => shown.clone(),
                        "show-environment" => "HOME=/casa\nXDG_RUNTIME_DIR=/run/user/1000\n".into(),
                        _ => String::new(),
                    })
                },
                &mut fake_expand,
                &mut |name, signature| {
                    checked.push((name.to_owned(), signature.to_owned()));
                    Ok(confirmed)
                },
            );
            assert_eq!(checked, [("ExecStartPre".into(), "a(sasbttttuii)".into())]);
            assert_eq!(result.is_ok(), confirmed);
            assert_eq!(calls.contains(&"enable".to_owned()), confirmed);
        }
    }

    #[test]
    fn package_enable_does_not_change_a_local_unit() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        let before = f.unit_text();
        f.env.bin_dir = Some(PathBuf::from("/usr/bin"));
        let error = f.run("enable --ahora").unwrap_err();
        assert!(error.contains(&f.env.unit().display().to_string()));
        assert_eq!(f.unit_text(), before);
        assert!(f.calls.is_empty());
    }

    #[test]
    fn status_only_reads_and_survives_without_systemd() {
        let mut f = Fixture::new();
        assert!(f.run("status").unwrap().contains("no instalada"));
        f.run("install").unwrap();
        f.active = "failed";
        f.initial_stop_status = Some("ActiveState=failed\nMainPID=4242");
        f.stale = "yes";
        let out = f.run("status").unwrap();
        for part in [
            "la de omaBOT",
            "failed (prueba)",
            "enabled",
            "4242",
            "automáticos: 3",
            "exit-code",
            "reset-failed",
            "daemon-reload",
        ] {
            assert!(out.contains(part), "falta «{part}» en:\n{out}");
        }
        assert!(f.calls.iter().all(|c| c.starts_with("show")));
        f.fail = Some("show");
        assert!(f.run("status").unwrap().contains("no disponible"));
    }

    #[test]
    fn status_identifies_a_loaded_package_unit_without_a_local_unit() {
        let mut f = Fixture::new();
        f.env.bin_dir = Some(PathBuf::from("/usr/bin"));
        f.loaded = Some((
            "loaded",
            PathBuf::from("/usr/lib/systemd/user/omabotd.service"),
        ));
        let out = f.run("status").unwrap();
        assert!(out.contains("/usr/lib/systemd/user/omabotd.service (del paquete)"));
        assert!(!out.contains("no instalada (omabot service install)"));
    }

    #[test]
    fn status_explains_how_to_install_a_missing_user_service() {
        let mut f = Fixture::new();
        f.loaded = Some(("not-found", f.env.unit()));
        let out = f.run("status").unwrap();
        assert!(out.contains("omabot service install"), "{out}");
        assert!(out.contains("omabot service enable --ahora"), "{out}");
    }

    #[test]
    fn status_explains_how_to_unmask_a_masked_user_service() {
        let mut f = Fixture::new();
        f.loaded = Some(("masked", f.env.unit()));
        f.unit_file_state = "masked";
        let out = f.run("status").unwrap();
        assert!(
            out.contains("systemctl --user unmask omabotd.service"),
            "{out}"
        );
        assert!(out.contains("omabot service enable --ahora"), "{out}");
    }

    #[test]
    fn status_says_how_to_start_an_enabled_but_stopped_service() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        // Instalada y habilitada, pero parada: basta con arrancarla, sin reinstalar.
        let out = f.run("status").unwrap();
        assert!(
            out.contains("Para arrancarlo ahora: omabot service enable --ahora"),
            "{out}"
        );
        assert!(!out.contains("service install"), "{out}");
        assert!(
            !out.contains("unmask") && !out.contains("habilitarlo"),
            "{out}"
        );

        // Activa: no hay nada que arrancar, la línea no aparece.
        f.active = "active";
        let out = f.run("status").unwrap();
        assert!(!out.contains("Para arrancarlo ahora"), "{out}");

        // Ausente: conserva sus instrucciones de instalación, no la de arrancar.
        let mut missing = Fixture::new();
        missing.loaded = Some(("not-found", missing.env.unit()));
        let out = missing.run("status").unwrap();
        assert!(out.contains("omabot service install"), "{out}");
        assert!(!out.contains("Para arrancarlo ahora"), "{out}");
    }

    #[test]
    fn messages_use_the_full_path_outside_the_path() {
        let mut f = Fixture::new();
        f.env.omabot = "'/opt/mi app/omabot'".into();
        let enable = "'/opt/mi app/omabot' service enable --ahora";
        let install = "'/opt/mi app/omabot' service install";

        assert!(f.run("enable").unwrap_err().ends_with(install));
        f.loaded = Some(("not-found", f.env.unit()));
        let out = f.run("status").unwrap();
        // scripts/install.sh compara esta línea entera.
        assert_eq!(
            out.lines().next(),
            Some("Unidad:   no instalada (omabot service install)")
        );
        assert!(out.contains(install) && out.contains(enable), "{out}");

        f.loaded = None;
        assert!(f.run("install").unwrap().contains(enable));
        assert!(f.run("enable").unwrap().ends_with(enable));
        assert!(
            f.run("enable --ahora")
                .unwrap()
                .ends_with("'/opt/mi app/omabot' service status")
        );
        for (active, state) in [
            ("inactive", "enabled"),
            ("inactive", "disabled"),
            ("inactive", "masked"),
            ("failed", "enabled"),
        ] {
            (f.active, f.unit_file_state) = (active, state);
            let out = f.run("status").unwrap();
            assert!(out.contains(enable), "{active} {state}: {out}");
            assert!(!out.contains("omabot service"), "{out}");
        }
    }

    #[test]
    fn top_level_uninstall_reports_and_preserves_data() {
        let mut f = Fixture::new();
        let data = f.dir.path().join("datos");
        fs::create_dir(&data).unwrap();
        let file = data.join("ficticio");
        fs::write(&file, "conservar").unwrap();
        f.run("install").unwrap();
        f.active = "active";
        let out = f
            .with_systemctl(|env, systemctl| uninstall_preserving(env, &data, systemctl))
            .unwrap();
        assert!(out.contains(&format!("{data:?}")));
        assert_eq!(fs::read_to_string(file).unwrap(), "conservar");
        assert!(!f.env.unit().exists());
        assert_eq!(f.calls[1], "disable --now");
        let out = f
            .with_systemctl(|env, systemctl| uninstall_preserving(env, &data, systemctl))
            .unwrap();
        assert!(out.contains(&format!("{data:?}")));
        assert!(out.contains("nada que quitar"));
    }

    #[test]
    fn top_level_uninstall_clears_failed_unit() {
        let mut f = Fixture::new();
        let data = f.dir.path().join("datos");
        f.run("install").unwrap();
        f.active = "failed";
        f.with_systemctl(|env, systemctl| uninstall_preserving(env, &data, systemctl))
            .unwrap();
        assert_eq!(
            f.calls,
            [
                "show omabotd.service",
                "disable omabotd.service",
                "reset-failed omabotd.service",
                "daemon-reload",
            ]
        );
        assert!(!f.env.unit().exists());
    }

    #[test]
    fn purge_service_only_accepts_a_stopped_and_untouched_unit() {
        use crate::purge::Service as _;

        let mut f = Fixture::new();
        let verify = |f: &mut Fixture| {
            f.with_systemctl(|env, systemctl| {
                let env = Env {
                    config: env.config.clone(),
                    bin_dir: None,
                    path: None,
                    omabot: "omabot".into(),
                };
                let mut service = PurgeService { env, systemctl };
                let data = Path::new("/casa/.local/share/omabot");
                service.verify(data).map(|()| String::new())
            })
        };
        // Sin unidad propia, systemd puede tener otra, no conocer ninguna o no contestar.
        let err = verify(&mut f).unwrap_err();
        assert!(err.contains("no instaló omaBOT"), "{err}");
        f.loaded = Some(("not-found", PathBuf::new()));
        verify(&mut f).unwrap();
        f.loaded = None;
        f.fail = Some("show");
        let err = verify(&mut f).unwrap_err();
        assert!(err.contains("no se puede confirmar"), "{err}");
        f.fail = None;
        f.run("install").unwrap();
        verify(&mut f).unwrap();
        for (active, why) in [("active", "en marcha"), ("raro", "incompleto")] {
            f.active = active;
            assert!(verify(&mut f).unwrap_err().contains(why), "{active}");
        }
        f.active = "inactive";
        f.fail = Some("show");
        assert!(
            verify(&mut f).is_err(),
            "sin respuesta de systemd no se sabe"
        );
        f.fail = None;
        fs::write(f.env.unit(), "unidad editada").unwrap();
        assert!(verify(&mut f).unwrap_err().contains("no se mueve nada"));
        assert!(f.calls.iter().all(|c| c.starts_with("show")));
    }

    /// Sin unidad en la ruta local puede haber otra parada, con otros datos: solo vale que systemd
    /// confirme que no existe.
    #[test]
    fn purge_moves_nothing_unless_systemd_confirms_there_is_no_service() {
        struct Silent;
        impl crate::purge::Console for Silent {
            fn is_terminal(&self) -> bool {
                true
            }
            fn say(&mut self, text: &str) {
                panic!("no tenía que llegar a enseñar el plan: {text}");
            }
            fn ask(&mut self, prompt: &str) -> Res<Option<String>> {
                panic!("no tenía que llegar a preguntar: {prompt}");
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("omabot");
        assert!(omabot_proto::ownership::create_for_new_directory(&data).unwrap());
        fs::write(data.join("ficticio"), "conservar").unwrap();
        let world = crate::purge::World {
            data: data.clone(),
            trash: Some(temp.path().join("Trash")),
            protected: Ok(Vec::new()),
            socket: temp.path().join("run/omabotd.sock"),
            proc_root: temp.path().join("proc"),
            retained: Vec::new(),
            omabot: "omabot".into(),
        };
        for (answer, why) in [
            (Err("fallo ficticio"), "fallo ficticio"),
            (Ok(""), "no dice si existe"),
            (Ok("ActiveState=inactive\nMainPID=0"), "no dice si existe"),
            (Ok("LoadState=not-found"), "incompleto"),
            (
                Ok("LoadState=not-found\nLoadState=loaded\nActiveState=inactive\nMainPID=0"),
                "contradictorio",
            ),
            (
                Ok("LoadState=not-found\nActiveState=active\nMainPID=42"),
                "en marcha",
            ),
        ] {
            let mut service = PurgeService {
                env: Env {
                    config: temp.path().join("config"),
                    bin_dir: None,
                    path: None,
                    omabot: "omabot".into(),
                },
                systemctl: &mut |_| answer.map(str::to_owned).map_err(str::to_owned),
            };
            let err = crate::purge::run(&world, &mut Silent, &mut service).unwrap_err();
            assert!(err.contains(why), "{answer:?}: {err}");
            assert!(err.contains("no se mueve nada"), "{answer:?}: {err}");
            let kept = fs::read_to_string(data.join("ficticio")).unwrap();
            assert_eq!(kept, "conservar");
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1, "{answer:?}");
        }
    }

    /// Lo que decide la carpeta del servicio es su entorno, no el de la terminal.
    #[test]
    fn purge_needs_the_service_to_use_the_same_data() {
        use crate::purge::Service as _;

        let mut f = Fixture::new();
        f.run("install").unwrap();
        let verify = |f: &mut Fixture, data: &str| {
            f.with_systemctl(|env, systemctl| {
                let env = Env {
                    config: env.config.clone(),
                    bin_dir: None,
                    path: None,
                    omabot: "omabot".into(),
                };
                let mut service = PurgeService { env, systemctl };
                service.verify(Path::new(data)).map(|()| String::new())
            })
        };
        let default = "/casa/.local/share/omabot";
        for (manager, extra, used) in [
            ("HOME=/casa", "", default),
            ("HOME=$'/mi casa'", "", "/mi casa/.local/share/omabot"),
            ("HOME=/casa\nXDG_DATA_HOME=/d", "", "/d/omabot"),
            ("HOME=/casa\nXDG_DATA_HOME=relativa", "", default),
            ("HOME=/casa\nOMABOT_DATA_DIR=/a", "", "/a"),
            (
                "HOME=/casa\nOMABOT_DATA_DIR=/a",
                "Environment=RUST_LOG=info \"OMABOT_DATA_DIR=/b c\" X=1",
                "/b c",
            ),
            (
                "HOME=/casa\nOMABOT_DATA_DIR=/a",
                "Environment=OMABOT_DATA_DIR=",
                default,
            ),
        ] {
            (f.manager, f.extra) = (manager.into(), format!("{extra}\n"));
            verify(&mut f, used).unwrap();
            let err = verify(&mut f, "/otra").unwrap_err();
            assert!(err.contains(&format!("{used:?}")), "{err}");
            assert!(err.contains("no se mueve nada"), "{err}");
            let status = f.run("status").unwrap();
            assert!(status.contains(&format!("Datos:    {used:?}")), "{status}");
        }

        f.manager = "HOME=/casa".into();
        for (extra, why) in [
            ("EnvironmentFiles=/e (ignore_errors=no)", "EnvironmentFiles"),
            ("UnsetEnvironment=XDG_DATA_HOME", "UnsetEnvironment"),
            ("BindPaths=/x:/casa:rbind", "BindPaths"),
            ("Environment=OMABOT_DATA_DIR=datos", "absoluta"),
            ("Environment=\"CLAVE=secreto-ficticio", "Environment"),
            (
                "ExecStart={ path=/bin/sh ; argv[]=/bin/sh -c x ; }",
                "ExecStart",
            ),
        ] {
            f.extra = format!("{extra}\n");
            let err = verify(&mut f, default).unwrap_err();
            assert!(err.contains("no se puede confirmar"), "{err}");
            assert!(err.contains(why) && !err.contains("secreto"), "{err}");
            assert!(f.run("status").unwrap().contains("sin confirmar"));
        }
        f.extra = String::new();
        f.manager = "LANG=C".into();
        assert!(verify(&mut f, default).is_err(), "sin carpeta personal");
        f.manager = "HOME=/casa".into();
        f.stale = "yes";
        assert!(
            verify(&mut f, default)
                .unwrap_err()
                .contains("daemon-reload")
        );
        f.stale = "no";
        f.loaded = Some(("loaded", "/otra/omabotd.service".into()));
        assert!(verify(&mut f, default).unwrap_err().contains("otra unidad"));
    }

    #[test]
    fn top_level_uninstall_options_and_other_profiles() {
        assert_eq!(uninstall_options(&[], false), Ok(Uninstall::KeepData));
        let purge = || "--purge".to_owned();
        assert_eq!(uninstall_options(&[purge()], false), Ok(Uninstall::Purge));
        assert!(uninstall_options(&[purge()], true).is_err());
        assert!(uninstall_options(&[purge(), "--yes".into()], false).is_err());
        assert!(uninstall_options(&["--simular".into()], false).is_err());
        assert_eq!(
            uninstall_options(&[purge(), "--simular".into()], false),
            Ok(Uninstall::Preview)
        );
        let err = uninstall_options(&["\n\u{1b}[31m".into()], false).unwrap_err();
        assert!(err.contains("\\n") && err.contains("\\u{1b}"), "{err:?}");
        assert!(uninstall_options(&[], true).is_err());
    }

    #[test]
    fn purge_preview_only_lists_owned_paths_and_does_not_change_the_service() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let config_root = home.join(".config");
        let config = config_root.join("omabot");
        let data = temp.path().join("datos/omabot");
        let state = temp.path().join("estado/omabot");
        let runtime = temp.path().join("runtime/omabot");
        for dir in [&home, &config, &data, &state, &runtime] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(config.join("config.toml"), "history_limit = \"ajeno\"\n").unwrap();
        let neighbor = config.join("ajeno.txt");
        fs::write(&neighbor, "conservar junto a config.toml").unwrap();
        let db = rusqlite::Connection::open(data.join("omabot.sqlite")).unwrap();
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        let mode = db
            .pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        db.execute_batch(
            "CREATE TABLE bots (id TEXT); CREATE TABLE channels (id TEXT); CREATE TABLE tasks (id TEXT); \
             PRAGMA user_version = 1; INSERT INTO bots VALUES ('dato-ficticio');",
        )
        .unwrap();
        let wal = data.join("omabot.sqlite-wal");
        let shm = data.join("omabot.sqlite-shm");
        let wal_before = fs::read(&wal).unwrap();
        assert!(
            wal_before.len() > 32,
            "debe haber al menos un frame WAL pendiente"
        );
        let shm_before = fs::read(&shm).unwrap();
        let data_entries_before = fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>();
        let mut fixture = Fixture::new();
        fixture.env.config = config_root;
        fixture.run("install").unwrap();
        let calls_before = fixture.calls.clone();

        let out = purge_preview_paths(
            &fixture.env,
            &home,
            Some(&home),
            Some(config.clone()),
            Some(&state),
            Some(&runtime),
            None,
        );

        assert!(
            plan_line(&out, &format!("Datos y worktrees: {home:?} ")).contains("se conserva"),
            "{out}"
        );
        assert!(
            plan_line(
                &out,
                &format!("Configuración: {:?} ", config.join("config.toml"))
            )
            .contains("se conserva: el lector de omaBOT no valida el archivo completo"),
            "{out}"
        );
        assert!(
            plan_line(&out, "Unidad del servicio: ")
                .contains("se retiraría: unidad propia, sin cambios"),
            "{out}"
        );
        assert_eq!(
            fixture.calls, calls_before,
            "la simulación no usa systemctl"
        );
        assert!(fixture.env.unit().exists());
        assert!(
            plan_line(&out, "Estado y logs: ").contains("se conserva"),
            "{out}"
        );
        assert!(
            plan_line(&out, "Socket y estado temporal: ").contains("se conserva"),
            "{out}"
        );
        assert_eq!(
            fs::read(&neighbor).unwrap(),
            b"conservar junto a config.toml"
        );

        let parent = home.parent().unwrap();
        let parent_db = rusqlite::Connection::open(parent.join("omabot.sqlite")).unwrap();
        parent_db
            .execute_batch(
                "CREATE TABLE bots (id TEXT); CREATE TABLE channels (id TEXT); \
                 CREATE TABLE tasks (id TEXT); PRAGMA user_version = 1;",
            )
            .unwrap();
        drop(parent_db);
        let out = purge_preview_paths(
            &fixture.env,
            parent,
            Some(&home),
            Some(config.clone()),
            Some(&state),
            Some(&runtime),
            None,
        );
        assert!(
            plan_line(&out, &format!("Datos y worktrees: {parent:?} ")).contains("se conserva"),
            "{out}"
        );

        let foreign = temp.path().join("ajena/omabot");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("omabot.sqlite"), "fichero ajeno").unwrap();
        let out = purge_preview_paths(
            &fixture.env,
            &foreign,
            Some(&home),
            Some(config.clone()),
            Some(&state),
            Some(&runtime),
            None,
        );
        assert!(
            plan_line(&out, &format!("Datos y worktrees: {foreign:?} ")).contains("se conserva"),
            "{out}"
        );

        let link = temp.path().join("omabot");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        let out = purge_preview_paths(
            &fixture.env,
            &link,
            Some(&home),
            Some(config.clone()),
            Some(&state),
            Some(&runtime),
            None,
        );
        assert!(
            plan_line(&out, &format!("Datos y worktrees: {link:?} ")).contains("se conserva"),
            "{out}"
        );
        assert_eq!(fs::read_link(link).unwrap(), data);

        fs::write(fixture.env.unit(), "unidad editada").unwrap();
        let out = purge_preview_paths(
            &fixture.env,
            &data,
            Some(&home),
            Some(config),
            Some(&state),
            Some(&runtime),
            None,
        );
        assert!(
            plan_line(&out, &format!("Datos y worktrees: {data:?} "))
                .contains("se conserva: no hay marca de creación de omaBOT"),
            "{out}"
        );
        assert!(
            plan_line(&out, "Unidad del servicio: ")
                .contains("se conserva: no consta como unidad propia sin cambios"),
            "{out}"
        );
        assert!(fixture.env.unit().exists());
        assert_eq!(fs::read(&wal).unwrap(), wal_before);
        assert_eq!(fs::read(&shm).unwrap(), shm_before);
        let data_entries_after = fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(data_entries_after, data_entries_before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn purge_preview_uses_the_existing_ownership_marker_without_changing_disk() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        let valid = temp.path().join("valid");
        assert!(omabot_proto::ownership::create_for_new_directory(&valid).unwrap());
        let payload = valid.join("dato.txt");
        fs::write(&payload, "conservar").unwrap();
        let child = valid.join("hija");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("archivo-ajeno.txt"), "conservar hija").unwrap();
        let valid_marker = valid.join(omabot_proto::ownership::MARKER_FILE);
        let marker_before = fs::read(&valid_marker).unwrap();
        let valid_entries_before = fs::read_dir(&valid)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>();

        let invalid = temp.path().join("invalid");
        assert!(omabot_proto::ownership::create_for_new_directory(&invalid).unwrap());
        fs::write(
            invalid.join(omabot_proto::ownership::MARKER_FILE),
            "marca falsa\n",
        )
        .unwrap();

        let unreadable = temp.path().join("unreadable");
        assert!(omabot_proto::ownership::create_for_new_directory(&unreadable).unwrap());
        fs::set_permissions(
            unreadable.join(omabot_proto::ownership::MARKER_FILE),
            fs::Permissions::from_mode(0o0),
        )
        .unwrap();

        let protected = temp.path().join("protected-home");
        assert!(omabot_proto::ownership::create_for_new_directory(&protected).unwrap());
        let protected_local = home.join(".local");
        assert!(omabot_proto::ownership::create_for_new_directory(&protected_local).unwrap());
        let link = temp.path().join("linked");
        symlink(&valid, &link).unwrap();

        let shared_parent = temp.path().join("shared-parent");
        fs::create_dir(&shared_parent).unwrap();
        let under_shared_parent = shared_parent.join("omabot");
        assert!(omabot_proto::ownership::create_for_new_directory(&under_shared_parent).unwrap());
        fs::set_permissions(&shared_parent, fs::Permissions::from_mode(0o777)).unwrap();

        let shared_directory = temp.path().join("shared-directory");
        assert!(omabot_proto::ownership::create_for_new_directory(&shared_directory).unwrap());
        fs::set_permissions(&shared_directory, fs::Permissions::from_mode(0o777)).unwrap();

        let fixture = Fixture::new();
        let out = purge_preview_paths(
            &fixture.env,
            &valid,
            Some(&home),
            Some(invalid.clone()),
            Some(&unreadable),
            Some(&link),
            None,
        );
        assert!(
            plan_line(&out, &format!("Datos y worktrees: {valid:?} "))
                .contains("la creó omaBOT; puede contener archivos tuyos o de otros programas"),
            "{out}"
        );
        assert!(
            out.contains("conserva la carpeta, sus carpetas hijas y su contenido; no borra nada"),
            "{out}"
        );
        assert!(!out.contains(&format!("Hija: {child:?}")), "{out}");
        assert!(
            plan_line(&out, &format!("Carpeta de configuración: {invalid:?} "))
                .contains("se conserva: la marca no es válida"),
            "{out}"
        );
        if unsafe { libc::geteuid() } == 0 {
            // Root can read mode-000 files; the permission-error message is checked below with
            // an injected EACCES result so this test does not depend on its execution account.
        } else {
            assert!(
                plan_line(&out, &format!("Estado y logs: {unreadable:?} "))
                    .contains("se conserva: no se pudo leer la marca por falta de permisos"),
                "{out}"
            );
        }
        assert!(
            plan_line(&out, &format!("Socket y estado temporal: {link:?} "))
                .contains("se conserva: la ruta o la marca es un enlace simbólico"),
            "{out}"
        );

        let protected_out = purge_preview_paths(
            &fixture.env,
            &protected,
            Some(&protected),
            None,
            None,
            None,
            None,
        );
        assert!(
            plan_line(
                &protected_out,
                &format!("Datos y worktrees: {protected:?} ")
            )
            .contains("se conserva: es una carpeta compartida con otros programas"),
            "{protected_out}"
        );
        assert!(
            ownership_preview_status(&protected_local, Some(&home))
                .contains("se conserva: es una carpeta compartida con otros programas")
        );
        assert!(
            ownership_preview_status_with_protected(Path::new("/"), &[])
                .contains("se conserva: es una carpeta compartida con otros programas")
        );
        assert!(
            ownership_preview_status(Path::new("/"), None)
                .contains("se conserva: es una carpeta compartida con otros programas")
        );
        assert!(
            ownership_preview_status_with_protected(&valid, std::slice::from_ref(&valid))
                .contains("se conserva: es una carpeta compartida con otros programas")
        );
        let missing_cache_base = xdg_base_from(
            Some(
                valid
                    .join("XDG_CACHE_HOME-configurada-aun-ausente")
                    .into_os_string(),
            ),
            home.join(".cache"),
        )
        .unwrap();
        assert!(
            ownership_preview_status_with_protected(
                &valid,
                std::slice::from_ref(&missing_cache_base)
            )
            .contains("se conserva: es una carpeta compartida con otros programas")
        );
        let missing_state_base = valid.join(".local/state");
        assert!(
            ownership_preview_status_with_protected(
                &valid,
                std::slice::from_ref(&missing_state_base)
            )
            .contains("se conserva: es una carpeta compartida con otros programas")
        );
        let valid_alias = temp.path().join("valid-alias");
        symlink(&valid, &valid_alias).unwrap();
        let absent_base_through_alias = valid_alias.join("not-created/state");
        assert!(
            ownership_preview_status_with_protected(
                &valid,
                std::slice::from_ref(&absent_base_through_alias)
            )
            .contains("se conserva: es una carpeta compartida con otros programas")
        );
        let dangling_protected = temp.path().join("dangling-protected");
        assert!(omabot_proto::ownership::create_for_new_directory(&dangling_protected).unwrap());
        let dangling_alias = dangling_protected.join("dangling-base");
        symlink(temp.path().join("missing-target"), &dangling_alias).unwrap();
        let absent_base_through_dangling_alias = dangling_alias.join("not-created/state");
        assert!(
            ownership_preview_status_with_protected(
                &dangling_protected,
                std::slice::from_ref(&absent_base_through_dangling_alias)
            )
            .contains("se conserva: no se pudo comprobar la ruta")
        );
        assert!(
            ownership_status_from_inspection(
                &valid,
                &[],
                omabot_proto::ownership::Inspection {
                    marker: Ok(omabot_proto::ownership::ReadResult::OtherOwner),
                    parent_is_private: None,
                    directory_is_private: None,
                    has_no_mount_points: None,
                    path_still_matches: None,
                },
            )
            .contains("se conserva: la marca pertenece a otra cuenta")
        );
        assert!(
            ownership_status_from_inspection(
                &valid,
                &[],
                omabot_proto::ownership::Inspection {
                    marker: Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
                    parent_is_private: None,
                    directory_is_private: None,
                    has_no_mount_points: None,
                    path_still_matches: None,
                },
            )
            .contains("se conserva: no se pudo leer la marca por falta de permisos")
        );
        assert!(
            ownership_preview_status(&under_shared_parent, Some(&home))
                .contains("se conserva: otras cuentas pueden modificar la carpeta que la contiene")
        );
        assert!(
            ownership_preview_status(&shared_directory, Some(&home))
                .contains("se conserva: otras cuentas pueden modificar esta carpeta")
        );
        let valid_inspection = omabot_proto::ownership::inspect(&valid);
        assert!(valid_inspection.parent_is_private.unwrap().unwrap());
        assert!(valid_inspection.directory_is_private.unwrap().unwrap());
        assert!(valid_inspection.has_no_mount_points.unwrap().unwrap());

        let replaced = temp.path().join("replaced");
        assert!(omabot_proto::ownership::create_for_new_directory(&replaced).unwrap());
        let marker = match omabot_proto::ownership::read(&replaced).unwrap() {
            omabot_proto::ownership::ReadResult::Valid(marker) => marker,
            other => panic!("se esperaba una marca válida, se leyó {other:?}"),
        };
        let moved = temp.path().join("replaced-original");
        fs::rename(&replaced, &moved).unwrap();
        fs::create_dir(&replaced).unwrap();
        let replaced_inspection = omabot_proto::ownership::Inspection {
            marker: Ok(omabot_proto::ownership::ReadResult::Valid(marker)),
            parent_is_private: Some(Ok(true)),
            directory_is_private: Some(Ok(true)),
            has_no_mount_points: Some(Ok(true)),
            path_still_matches: Some(Ok(false)),
        };
        assert!(
            ownership_status_from_inspection(&replaced, &[], replaced_inspection)
                .contains("se conserva: la carpeta cambió mientras se comprobaba")
        );

        assert_eq!(fs::read(&payload).unwrap(), b"conservar");
        assert_eq!(
            fs::read(child.join("archivo-ajeno.txt")).unwrap(),
            b"conservar hija"
        );
        assert_eq!(fs::read(&valid_marker).unwrap(), marker_before);
        assert_eq!(
            fs::read_dir(&valid)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<std::collections::BTreeSet<_>>(),
            valid_entries_before
        );
        assert!(matches!(
            omabot_proto::ownership::read(&valid).unwrap(),
            omabot_proto::ownership::ReadResult::Valid(_)
        ));
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert!(invalid.join(omabot_proto::ownership::MARKER_FILE).exists());
        assert!(
            unreadable
                .join(omabot_proto::ownership::MARKER_FILE)
                .exists()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn purge_preview_conserves_when_a_protected_base_has_unresolvable_links() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let owned = temp.path().join("owned");
        assert!(omabot_proto::ownership::create_for_new_directory(&owned).unwrap());

        let broken_base = temp.path().join("broken-base");
        symlink(owned.join("not-created"), &broken_base).unwrap();

        let config = temp.path().join("config");
        fs::create_dir(&config).unwrap();
        let broken_intermediate = config.join("cache-link");
        symlink(owned.join("not-created"), &broken_intermediate).unwrap();
        let broken_intermediate_base = broken_intermediate.join("state");

        let loop_a = temp.path().join("loop-a");
        let loop_b = temp.path().join("loop-b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        let loop_base = loop_a.join("cache");

        for protected_base in [&broken_base, &broken_intermediate_base, &loop_base] {
            assert!(
                ownership_preview_status_with_protected(
                    &owned,
                    std::slice::from_ref(protected_base)
                )
                .contains("se conserva: no se pudo comprobar la ruta"),
                "la base protegida debe conservarse ante un enlace sin resolver: {protected_base:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn purge_preview_conserves_when_a_protected_base_contains_a_file() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let owned = temp.path().join("owned");
        assert!(omabot_proto::ownership::create_for_new_directory(&owned).unwrap());

        let file_base = temp.path().join("base-file");
        fs::write(&file_base, "contenido").unwrap();
        let link_to_file = temp.path().join("base-file-link");
        symlink(&file_base, &link_to_file).unwrap();
        let mut file_then_parent = file_base.clone();
        file_then_parent.push("..");
        file_then_parent.push("missing-base");

        for protected_base in [&file_base, &link_to_file, &file_then_parent] {
            assert!(
                ownership_preview_status_with_protected(
                    &owned,
                    std::slice::from_ref(protected_base)
                )
                .contains("se conserva: no se pudo comprobar la ruta"),
                "la base protegida que pasa por un fichero debe conservarse: {protected_base:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn protected_base_resolution_cases_are_conservative() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let owned = temp.path().join("owned");
        assert!(omabot_proto::ownership::create_for_new_directory(&owned).unwrap());

        let normal = temp.path().join("normal");
        fs::create_dir(&normal).unwrap();
        let absent = owned.join("absent/base");
        let file_final = temp.path().join("file-final");
        fs::write(&file_final, "file").unwrap();
        let file_intermediate = file_final.join("child");
        let mut file_then_parent = file_final.clone();
        file_then_parent.push("..");
        file_then_parent.push("cache");
        let file_target = temp.path().join("file-target");
        fs::write(&file_target, "file").unwrap();
        let link_to_directory = temp.path().join("directory-link");
        symlink(&normal, &link_to_directory).unwrap();
        let link_to_file = temp.path().join("file-link");
        symlink(&file_target, &link_to_file).unwrap();
        let broken_link = temp.path().join("broken-link");
        symlink(temp.path().join("not-created"), &broken_link).unwrap();
        let loop_a = temp.path().join("loop-a");
        let loop_b = temp.path().join("loop-b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        let relative = PathBuf::from("relative/base");

        let cases = [
            ("carpeta normal", &normal, "la creó omaBOT"),
            (
                "base ausente bajo la carpeta marcada",
                &absent,
                "se conserva: es una carpeta compartida con otros programas",
            ),
            (
                "fichero al final",
                &file_final,
                "se conserva: no se pudo comprobar la ruta",
            ),
            (
                "fichero intermedio",
                &file_intermediate,
                "se conserva: no se pudo comprobar la ruta",
            ),
            (
                "fichero intermedio seguido de ..",
                &file_then_parent,
                "se conserva: no se pudo comprobar la ruta",
            ),
            (
                "enlace válido a carpeta",
                &link_to_directory,
                "la creó omaBOT",
            ),
            (
                "enlace a fichero",
                &link_to_file,
                "se conserva: no se pudo comprobar la ruta",
            ),
            (
                "enlace roto",
                &broken_link,
                "se conserva: no se pudo comprobar la ruta",
            ),
            (
                "bucle de enlaces",
                &loop_a,
                "se conserva: no se pudo comprobar la ruta",
            ),
            (
                "ruta relativa",
                &relative,
                "se conserva: no se pudo comprobar la ruta",
            ),
        ];

        for (case, protected_base, expected) in cases {
            let status = ownership_preview_status_with_protected(
                &owned,
                std::slice::from_ref(protected_base),
            );
            assert!(
                status.contains(expected),
                "caso {case}: se esperaba {expected:?}; se obtuvo {status:?}"
            );
        }
    }

    #[test]
    fn xdg_base_uses_the_default_for_empty_and_relative_values() {
        let fallback = PathBuf::from("/home/prueba/.local/state");
        assert_eq!(
            xdg_base_from(Some(OsString::new()), fallback.clone()).unwrap(),
            fallback
        );

        let fallback = PathBuf::from("/home/prueba/.config");
        assert_eq!(
            xdg_base_from(Some(OsString::from("relative/xdg")), fallback.clone()).unwrap(),
            fallback
        );
    }

    #[test]
    fn purge_preview_only_lists_a_valid_config_file_and_preserves_neighbors() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let config = home.join(".config/omabot");
        fs::create_dir_all(&config).unwrap();
        let config_file = config.join("config.toml");
        fs::write(&config_file, "history_limit = 100\n").unwrap();
        let neighbor = config.join("not-omabot.txt");
        fs::write(&neighbor, "dato ajeno").unwrap();
        let env = Env {
            config: temp.path().join("unit-config"),
            bin_dir: None,
            path: None,
            omabot: "omabot".into(),
        };

        let out = purge_preview_paths(
            &env,
            &temp.path().join("datos/omabot"),
            Some(&home),
            Some(config.clone()),
            None,
            None,
            None,
        );

        assert!(
            plan_line(&out, &format!("Configuración: {:?} ", config_file))
                .contains("es un archivo de configuración válido; se conserva en esta simulación"),
            "{out}"
        );
        assert!(
            plan_line(&out, "Datos y worktrees: ")
                .contains("se conserva: no hay marca de creación de omaBOT"),
            "{out}"
        );
        assert!(neighbor.exists());
        assert!(!out.contains(&format!("Configuración: {:?} (se retiraría", config)));
    }

    #[test]
    fn config_fifo_without_writer_is_rejected_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;
        use std::process::Command;
        use std::thread;
        use std::time::{Duration, Instant};

        const FIFO_ENV: &str = "OMABOT_TEST_CONFIG_FIFO";
        if let Some(path) = std::env::var_os(FIFO_ENV) {
            let result = validate_config_file_nofollow(Path::new(&path));
            assert!(matches!(result, PreviewPath::Unsafe));
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        fs::create_dir(&config).unwrap();
        let fifo_path = config.join("config.toml");
        let fifo = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "service::tests::config_fifo_without_writer_is_rejected_without_blocking",
                "--nocapture",
            ])
            .env(FIFO_ENV, &config)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "subprocesso falló: {status}");
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                let status = child.wait().unwrap();
                panic!("la validación del FIFO excedió el plazo; subprocesso terminado: {status}");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn purge_preview_escapes_control_characters_in_full_plan() {
        let temp = tempfile::tempdir().unwrap();
        let control_path = temp.path().join("omabot\n\u{1b}[31m");
        fs::create_dir(&control_path).unwrap();
        let env = Env {
            config: temp.path().join("config"),
            bin_dir: None,
            path: None,
            omabot: "omabot".into(),
        };

        let out = purge_preview_paths(&env, &control_path, None, None, None, None, None);

        assert!(out.contains("omabot\\n\\u{1b}[31m"), "{out:?}");
        assert!(!out.contains("omabot\n\u{1b}[31m"), "{out:?}");
    }

    #[test]
    fn top_level_uninstall_keeps_unit_if_daemon_does_not_stop() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        f.active = "active";
        f.stays_active = true;
        let data = f.dir.path().join("datos");
        let err = f
            .with_systemctl(|env, systemctl| uninstall_preserving(env, &data, systemctl))
            .unwrap_err();
        assert!(err.contains("sigue en marcha") && f.env.unit().exists());
        assert_eq!(
            f.calls,
            [
                "show omabotd.service",
                "disable --now",
                "show omabotd.service"
            ]
        );
    }

    #[test]
    fn top_level_uninstall_rejects_unreliable_stop_status() {
        let invalid = [
            "ActiveState=inactive\nMainPID=4242",
            "ActiveState=failed\nMainPID=4242",
            "ActiveState=inactive",
            "MainPID=0",
            "ActiveState=inactive\nActiveState=active\nMainPID=0",
            "ActiveState=inactive\nMainPID=0\nMainPID=4242",
        ];
        for status in invalid {
            for after_stop in [false, true] {
                let mut f = Fixture::new();
                f.run("install").unwrap();
                if after_stop {
                    f.active = "active";
                    f.final_stop_status = Some(Ok(status));
                } else {
                    f.initial_stop_status = Some(status);
                }
                let data = f.dir.path().join("datos");
                let err = f
                    .with_systemctl(|env, systemctl| uninstall_preserving(env, &data, systemctl))
                    .unwrap_err();
                assert!(err.contains("incompleto o contradictorio"), "{err}");
                assert_eq!(f.names(), [UNIT]);
                let expected = [
                    "show omabotd.service",
                    "disable --now",
                    "show omabotd.service",
                ];
                assert_eq!(f.calls, expected[..if after_stop { 3 } else { 1 }]);
            }
        }
    }

    #[test]
    fn top_level_uninstall_keeps_unit_if_stop_query_fails() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        f.active = "active";
        f.final_stop_status = Some(Err("fallo ficticio al consultar".into()));
        let data = f.dir.path().join("datos");
        let err = f
            .with_systemctl(|env, systemctl| uninstall_preserving(env, &data, systemctl))
            .unwrap_err();
        assert!(err.contains("No se pudo verificar la parada"), "{err}");
        assert_eq!(f.names(), [UNIT]);
        assert_eq!(f.calls.last().unwrap(), "show omabotd.service");
    }

    #[test]
    fn top_level_uninstall_keeps_replacement_in_private_directory() {
        for replace_inode in [false, true] {
            let mut f = Fixture::new();
            f.run("install").unwrap();
            let data = f.dir.path().join("datos");
            let original = f.unit_text();
            let unit = f.env.unit();
            let private = unit.with_file_name(format!(".{UNIT}.{}.quitada", std::process::id()));
            let aside = private.join(UNIT);
            let replacement = if replace_inode { &original } else { "ajena" };
            let err = f
                .with_systemctl(|env, systemctl| {
                    uninstall_preserving(env, &data, &mut |args| {
                        if args == ["daemon-reload"] {
                            assert_eq!(fs::metadata(&private).unwrap().mode() & 0o777, 0o700);
                            assert_eq!(fs::read_to_string(&aside).unwrap(), original);
                            if replace_inode {
                                fs::remove_file(&aside).unwrap();
                            }
                            fs::write(&aside, replacement).unwrap();
                        }
                        systemctl(args)
                    })
                })
                .unwrap_err();
            assert!(err.contains("ha cambiado durante la recarga"), "{err}");
            assert_eq!(fs::read_to_string(aside).unwrap(), replacement);
            assert!(!unit.exists());
        }
    }

    #[test]
    fn uninstall_removes_only_the_unit() {
        let mut f = Fixture::new();
        assert!(f.run("uninstall").unwrap().contains("nada que quitar"));
        assert!(f.calls.is_empty());
        f.run("install").unwrap();
        let dropin = f.env.unit().with_file_name("omabotd.service.d");
        fs::create_dir(&dropin).unwrap();
        let out = f.run("uninstall").unwrap();
        assert!(out.contains("Se conservan los datos"));
        assert!(!f.env.unit().exists());
        assert!(dropin.exists() && f.dir.path().join("bin/omabotd").exists());
        assert_eq!(
            f.calls,
            [
                "show omabotd.service",
                "disable omabotd.service",
                "daemon-reload"
            ]
        );
    }

    /// El proceso muere con la unidad ya apartada y systemd sin recargar: puede seguir cargada. No se
    /// da por quitada ni se limpia nada hasta que systemd lo confirme.
    #[test]
    fn a_removal_cut_before_the_reload_is_finished_only_if_systemd_confirms_it() {
        use crate::purge::Service as _;

        let mut f = Fixture::new();
        f.run("install").unwrap();
        let text = f.unit_text();
        let cut = std::panic::AssertUnwindSafe(|| {
            f.with_systemctl(|env, systemctl| {
                let env = Env {
                    config: env.config.clone(),
                    bin_dir: None,
                    path: None,
                    omabot: "omabot".into(),
                };
                let systemctl = &mut |args: &[&str]| {
                    if args == ["daemon-reload"] {
                        std::panic::resume_unwind(Box::new("corte ficticio"));
                    }
                    systemctl(args)
                };
                PurgeService { env, systemctl }.remove()
            })
        });
        assert!(std::panic::catch_unwind(cut).is_err());
        let private = f
            .env
            .unit()
            .with_file_name(format!(".{UNIT}.{}.quitada", std::process::id()));
        let aside = private.join(UNIT);
        assert!(!f.env.unit().exists());

        let gone = Some(("not-found", PathBuf::new()));
        for (fail, loaded, status, why) in [
            (Some("daemon-reload"), gone.clone(), None, "fallo ficticio"),
            (Some("show"), gone.clone(), None, "fallo ficticio"),
            (None, None, None, "aún conoce un servicio"),
            (None, gone.clone(), Some("MainPID=0"), "incompleto"),
            (
                None,
                gone.clone(),
                Some("ActiveState=active\nMainPID=42"),
                "sigue en marcha",
            ),
        ] {
            (f.fail, f.loaded, f.initial_stop_status) = (fail, loaded, status);
            let err = f.run("uninstall").unwrap_err();
            assert!(err.contains("a medias") && err.contains(why), "{err}");
            assert_eq!(fs::read_to_string(&aside).unwrap(), text, "{why}");
        }

        (f.fail, f.loaded, f.initial_stop_status) = (None, gone, None);
        f.calls.clear();
        let out = f.run("uninstall").unwrap();
        assert!(out.contains("Servicio quitado"), "{out}");
        assert_eq!(f.calls, ["daemon-reload", "show omabotd.service"]);
        assert!(f.names().is_empty());
        assert!(f.run("uninstall").unwrap().contains("nada que quitar"));

        // Lo que no es de omaBOT no se borra.
        fs::create_dir(&private).unwrap();
        fs::write(&aside, "ajena").unwrap();
        assert!(f.run("uninstall").unwrap().contains("No toco"));
        assert_eq!(fs::read_to_string(&aside).unwrap(), "ajena");
    }

    #[test]
    fn uninstall_stops_a_running_daemon_only_when_asked() {
        // Un estado ilegible también cuenta como «en marcha».
        for active in ["active", "activating", ""] {
            let mut f = Fixture::new();
            f.run("install").unwrap();
            f.active = active;
            assert!(f.run("uninstall").unwrap_err().contains("--parar"));
            assert!(f.env.unit().exists());
            assert_eq!(f.calls, ["show omabotd.service"]);
            f.calls.clear();
            f.run("uninstall --parar").unwrap();
            assert_eq!(
                f.calls,
                ["show omabotd.service", "disable --now", "daemon-reload"]
            );
            assert!(!f.env.unit().exists());
        }
    }

    #[test]
    fn uninstall_keeps_the_unit_if_modified_or_systemctl_fails() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        for step in ["show", "disable"] {
            f.fail = Some(step);
            assert!(f.run("uninstall").is_err());
            assert!(f.env.unit().exists());
        }
        f.fail = None;
        f.calls.clear();
        fs::write(f.env.unit(), "[Service]\nExecStart=/mio\n").unwrap();
        assert!(f.run("uninstall").unwrap_err().contains("--forzar"));
        assert!(f.calls.is_empty());
        f.run("uninstall --forzar").unwrap();
        assert!(!f.env.unit().exists());
        assert!(fs::read_to_string(f.backup(1)).unwrap().contains("/mio"));
    }

    /// Enlazar `~/.config`, `systemd` o `user` no desvía nada: se niega y lo explica.
    #[test]
    fn linked_folders_are_never_followed() {
        for linked in ["", "systemd", "systemd/user"] {
            let mut f = Fixture::new();
            // Con barra final, el kernel seguiría el enlace si no se quitara.
            f.env.config = f.dir.path().join("config/");
            let other = f.dir.path().join("dotfiles");
            let link: PathBuf = f.env.config.join(linked).components().collect();
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            fs::create_dir(&other).unwrap();
            std::os::unix::fs::symlink(&other, &link).unwrap();
            for order in ["install --forzar", "enable", "uninstall --forzar"] {
                let err = f.run(order).unwrap_err();
                assert!(err.contains("docs/servicio.md"), "{order}: {err}");
            }
            assert!(f.calls.is_empty());
            assert_eq!(fs::read_dir(&other).unwrap().count(), 0, "«{linked}»");
            assert!(f.run("status").unwrap().contains("es un enlace"));
        }
    }

    #[test]
    fn a_linked_folder_above_the_configuration_is_fine() {
        let mut f = Fixture::new();
        let home = f.dir.path().join("home");
        fs::create_dir(f.dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink(f.dir.path().join("real"), &home).unwrap();
        f.env.config = home.join(".config");
        f.run("install").unwrap();
        f.run("uninstall").unwrap();
        assert!(f.names().is_empty());
    }

    /// La unidad aparece, cambia o desaparece entre la comprobación y la escritura.
    #[test]
    fn publishing_respects_what_changed_in_between() {
        let f = Fixture::new();
        let dir = UnitDir::open(&f.env, true).unwrap().unwrap();
        let text = render(&f.dir.path().join("bin/omabotd"), None).unwrap();

        fs::write(f.env.unit(), "ajena").unwrap();
        let err = dir.publish(&Installed::Missing, &text).unwrap_err();
        assert!(err.contains("ha cambiado"), "{err}");
        assert_eq!((f.unit_text().as_str(), f.names().len()), ("ajena", 1));

        let old = Installed::Untouched("la de antes".into(), (0, 0));
        let err = dir.publish(&old, &text).unwrap_err();
        assert!(err.contains("como estaba"), "{err}");
        assert_eq!((f.unit_text().as_str(), f.names().len()), ("ajena", 1));

        let meta = fs::metadata(f.env.unit()).unwrap();
        let err = remove_managed_unit(&dir, "la de antes", (meta.dev(), meta.ino()), &mut |_| {
            panic!("no debe recargar una unidad que ha cambiado")
        })
        .unwrap_err();
        assert!(err.contains("en su sitio"), "{err}");
        assert_eq!((f.unit_text().as_str(), f.names().len()), ("ajena", 1));

        fs::remove_file(f.env.unit()).unwrap();
        let err = dir.publish(&old, &text).unwrap_err();
        assert!(err.contains("ha cambiado"), "{err}");
        assert!(f.names().is_empty());
    }

    /// Otro proceso sustituye la unidad recién publicada antes de la vuelta atrás: se conservan
    /// la de antes y la suya.
    #[test]
    fn undoing_keeps_a_unit_that_is_not_ours() {
        let f = Fixture::new();
        let dir = UnitDir::open(&f.env, true).unwrap().unwrap();
        let text = render(&f.dir.path().join("bin/omabotd"), None).unwrap();
        fs::write(f.env.unit(), "la de antes").unwrap();
        let checked = Installed::Untouched("otra cosa".into(), (0, 0));
        let replace = || {
            // Como un editor: fichero nuevo y renombrado encima.
            let new = f.dir.path().join("nueva");
            fs::write(&new, "la nueva").unwrap();
            fs::rename(&new, f.env.unit()).unwrap();
        };
        let err = dir.publish_with(&checked, &text, replace).unwrap_err();
        assert_eq!(f.unit_text(), "la de antes");
        assert_eq!(fs::read_to_string(f.backup(1)).unwrap(), "la nueva");
        assert_eq!(f.names().len(), 2, "{:?}", f.names());
        for path in [f.env.unit(), f.backup(1)] {
            assert!(err.contains(path.to_str().unwrap()), "{err}");
        }
    }

    #[test]
    fn uninstall_waits_for_systemd_to_load_the_current_unit() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        f.active = "active";
        f.stale = "yes";
        let err = f.run("uninstall --parar").unwrap_err();
        assert!(err.contains("daemon-reload"), "{err}");
        assert_eq!(f.calls, ["show omabotd.service"]);
        assert!(f.env.unit().exists());
    }

    #[test]
    fn a_backup_never_overwrites_another_file() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        // Un enlace roto también ocupa el nombre.
        std::os::unix::fs::symlink("/no/existe", f.backup(1)).unwrap();
        fs::write(f.env.unit(), "mía").unwrap();
        f.run("install --forzar").unwrap();
        assert!(fs::symlink_metadata(f.backup(1)).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(f.backup(2)).unwrap(), "mía");
        assert!(is_untouched(&f.unit_text()));
    }

    #[test]
    fn uninstall_keeps_a_unit_that_changed_while_stopping() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        f.meddle = Some(("disable", "ajena"));
        let err = f.run("uninstall").unwrap_err();
        assert!(err.contains("ha cambiado"), "{err}");
        assert!(err.contains("desactivado"), "{err}");
        assert_eq!(f.unit_text(), "ajena");
        assert_eq!(f.names(), [UNIT]);
        assert!(!f.calls.contains(&"daemon-reload".to_owned()));
    }

    #[test]
    fn uninstall_restores_the_unit_if_systemd_does_not_reload() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        let changed = "[Service]\nExecStart=/mio\n".to_owned();
        for (order, text) in [
            ("uninstall", f.unit_text()),
            ("uninstall --forzar", changed),
        ] {
            fs::write(f.env.unit(), &text).unwrap();
            f.fail = Some("daemon-reload");
            let err = f.run(order).unwrap_err();
            assert!(err.contains("no se ha recargado"), "{err}");
            assert!(err.contains("en su sitio"), "{err}");
            assert_eq!(f.unit_text(), text);
            assert_eq!(f.names(), [UNIT]);
        }
        // Si mientras tanto aparece otra, no se pisa y se dice dónde está la retirada.
        f.meddle = Some(("daemon-reload", "ajena"));
        let err = f.run("uninstall --forzar").unwrap_err();
        assert!(err.contains("anterior-1"), "{err}");
        assert_eq!(f.unit_text(), "ajena");
        assert!(f.backup(1).exists());
    }

    #[test]
    fn uninstall_leaves_alone_a_service_loaded_from_elsewhere() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        f.active = "active";
        let other = f.dir.path().join(UNIT);
        fs::write(&other, f.unit_text()).unwrap();
        for loaded in [("loaded", other), ("loaded", PathBuf::new())] {
            f.loaded = Some(loaded);
            f.calls.clear();
            let err = f.run("uninstall --parar").unwrap_err();
            assert!(err.contains("no paro"), "{err}");
            assert_eq!(f.calls, ["show omabotd.service"]);
            assert!(f.env.unit().exists());
        }
        // La misma por otra ruta sí vale: systemd puede darla con enlaces.
        let link = f.dir.path().join("enlace");
        std::os::unix::fs::symlink(f.env.unit(), &link).unwrap();
        f.loaded = Some(("loaded", link));
        f.run("uninstall --parar").unwrap();
        assert!(!f.env.unit().exists());
    }

    #[test]
    fn uninstall_of_a_unit_systemd_never_loaded_disables_nothing() {
        let mut f = Fixture::new();
        f.run("install").unwrap();
        f.loaded = Some(("not-found", PathBuf::new()));
        f.run("uninstall").unwrap();
        assert_eq!(f.calls, ["show omabotd.service", "daemon-reload"]);
        assert!(f.names().is_empty());
    }

    #[test]
    fn options_belong_to_their_command() {
        let mut f = Fixture::new();
        for bad in [
            "",
            "otra",
            "status --forzar",
            "enable --parar",
            "install --ahora",
            "install -- --help",
        ] {
            assert!(f.run(bad).is_err(), "{bad}");
        }
        assert!(f.calls.is_empty() && !f.env.unit().exists());
    }
}
