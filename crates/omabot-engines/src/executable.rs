//! Resolución común de las CLI y su PATH, sin consultar la shell.

use std::{
    env,
    fs::{self, Metadata},
    io,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

#[cfg(target_os = "linux")]
mod attest;
#[cfg(target_os = "linux")]
pub use attest::{outside_is_hidden, user_manager_run, user_manager_start};

static DAEMON_DATA: OnceLock<PathBuf> = OnceLock::new();

/// Excluye del PATH de los motores todo el estado del daemon, que incluye los
/// worktrees y otros directorios que un turno puede escribir.
pub fn exclude_daemon_data(path: &Path) {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else if let Ok(cwd) = env::current_dir() {
        cwd.join(path)
    } else {
        return;
    };
    let _ = DAEMON_DATA.set(absolute);
}

const HOME_BINS: &[&str] = &[
    ".local/bin",
    ".cargo/bin",
    ".npm-global/bin",
    ".npm/bin",
    ".local/share/pnpm/bin",
    ".local/share/pnpm",
    ".bun/bin",
    ".opencode/bin",
];

const OTHERS_WRITABLE: &str = "permite escritura a otros usuarios";
const GROUP_WRITABLE: &str = "permite escritura al grupo y no se puede acreditar que sea privado";

#[derive(Clone, Debug)]
pub(crate) enum LookupError {
    Missing,
    Rejected(PathBuf, &'static str),
    MiseRead(PathBuf, io::ErrorKind),
    NotExecutable,
    Dangling,
    Shim,
}

impl LookupError {
    /// Componente rechazado solo porque otros pueden escribir en él: quitar esa escritura
    /// basta para que se acepte.
    pub(crate) fn writable_component(&self) -> Option<&Path> {
        match self {
            Self::Rejected(path, reason) if [OTHERS_WRITABLE, GROUP_WRITABLE].contains(reason) => {
                Some(path)
            }
            _ => None,
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            Self::Missing => "No se encontró el ejecutable en las rutas de búsqueda.",
            Self::Rejected(path, reason) => {
                return format!("No se puede usar {path:?}: {reason}.");
            }
            Self::MiseRead(path, kind) => {
                return format!(
                    "No se puede leer el directorio de instalaciones de mise {path:?} ({kind})."
                );
            }
            Self::NotExecutable => {
                "Se encontró la ruta, pero no es un archivo regular con permiso de ejecución."
            }
            Self::Dangling => "Se encontró el enlace del motor, pero su destino no existe.",
            Self::Shim => {
                "Solo se encontró un shim de mise o Volta, sin una instalación directa utilizable."
            }
        }
        .into()
    }

    pub(crate) fn next_step(&self) -> &'static str {
        match self {
            Self::Missing => {
                "Si ya lo instalaste, pon el ejecutable en una ruta de búsqueda como ~/.local/bin. Si no, instala la CLI y vuelve a comprobar."
            }
            Self::MiseRead(..) => {
                "Comprueba que el usuario del daemon pueda leer y recorrer el directorio indicado, y vuelve a comprobar."
            }
            Self::Rejected(..) => {
                "Reinstala la CLI y sus dependencias en un prefijo privado, por ejemplo ~/.local, con binarios en ~/.local/bin. Si el componente indicado ya es tuyo y privado, quítale la escritura de grupo y de otros (chmod go-w), y vuelve a comprobar. Un enlace no corrige permisos en el destino."
            }
            Self::NotExecutable => {
                "Reinstala la CLI o corrige el permiso de ejecución del archivo del motor."
            }
            Self::Dangling => {
                "Corrige el enlace para que apunte al ejecutable real del motor o reinstala la CLI."
            }
            Self::Shim => {
                "Instala el motor con mise o enlaza su ejecutable real desde ~/.local/bin. No enlaces al shim."
            }
        }
    }
}

impl From<LookupError> for io::Error {
    fn from(error: LookupError) -> Self {
        let kind = match error {
            LookupError::Missing => io::ErrorKind::NotFound,
            LookupError::MiseRead(_, kind) => kind,
            _ => io::ErrorKind::PermissionDenied,
        };
        Self::new(kind, format!("{} {}", error.detail(), error.next_step()))
    }
}

#[cfg(unix)]
fn executable_file(meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.is_file() && meta.mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable_file(meta: &Metadata) -> bool {
    meta.is_file()
}

#[cfg(unix)]
fn trusted_owner(path: &Path, meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid no recibe argumentos ni toca memoria de Rust.
    let uid = unsafe { libc::geteuid() };
    system_owner(path, meta) || meta.uid() == uid
}

#[cfg(unix)]
fn system_owner(path: &Path, meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // Algunos sandboxes de pruebas mapean el dueño del sistema de archivos raíz.
    root_owned(path, meta)
        || (cfg!(test) && fs::metadata("/").is_ok_and(|root| root.uid() == meta.uid()))
}

/// ¿Es de root el objeto `path`, del que `meta` son sus metadatos sin seguir enlaces?
#[cfg(target_os = "linux")]
pub(crate) fn root_owned(path: &Path, meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == 0 || attest::is_root(path, meta)
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn root_owned(_path: &Path, meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == 0
}

#[cfg(unix)]
fn protected_ancestor(path: &Path, meta: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // Con sticky bit, otros usuarios no pueden reemplazar la entrada del
    // siguiente componente si pertenece al usuario del daemon o a root.
    meta.is_dir() && system_owner(path, meta) && meta.mode() & 0o1000 != 0
}

#[cfg(not(unix))]
fn protected_ancestor(_path: &Path, _meta: &Metadata) -> bool {
    false
}

#[cfg(unix)]
fn check_permissions(path: &Path, meta: &Metadata) -> Result<(), LookupError> {
    use std::os::unix::fs::MetadataExt;
    let reason = if !trusted_owner(path, meta) {
        "no pertenece al usuario del servicio ni a root"
    } else if meta.is_symlink() {
        // Los bits de modo de un enlace no describen permisos de escritura.
        return Ok(());
    } else if meta.mode() & 0o002 != 0 {
        OTHERS_WRITABLE
    } else if meta.mode() & 0o020 != 0 {
        GROUP_WRITABLE
    } else {
        return Ok(());
    };
    Err(LookupError::Rejected(path.into(), reason))
}

#[cfg(not(unix))]
fn check_permissions(_path: &Path, _meta: &Metadata) -> Result<(), LookupError> {
    Ok(())
}

/// ¿Hay en `dir` un `.git` que pueda ser de un repositorio? Solo se descarta si no existe
/// o si es un directorio real, legible y vacío: algunos sandboxes dejan uno así en las
/// raíces temporales y Git tampoco lo reconoce. Ante cualquier error, cuenta como marcador.
fn has_git_marker(dir: &Path) -> bool {
    let marker = dir.join(".git");
    match fs::symlink_metadata(&marker) {
        Err(error) => error.kind() != io::ErrorKind::NotFound,
        // Los metadatos no siguen enlaces: un enlace a un directorio no es un directorio.
        Ok(meta) if meta.is_dir() => {
            !fs::read_dir(&marker).is_ok_and(|mut entries| entries.next().is_none())
        }
        Ok(_) => true,
    }
}

/// Recorre directorios y enlaces por separado. Comprobar solo canonicalize()
/// ocultaría directorios inseguros intermedios en una cadena de enlaces.
fn checked(
    path: &Path,
    executable: bool,
    links_left: u8,
    excluded: &[PathBuf],
    home: Option<&Path>,
) -> Result<PathBuf, LookupError> {
    if links_left == 0 {
        return Err(LookupError::Rejected(
            path.into(),
            "demasiados enlaces simbólicos",
        ));
    }
    if !path.is_absolute() {
        return Err(LookupError::Rejected(path.into(), "la ruta no es absoluta"));
    }
    let mut resolved = PathBuf::new();
    let mut components = path.components();
    while let Some(component) = components.next() {
        if component == Component::ParentDir {
            resolved.pop();
            continue;
        }
        resolved.push(component);
        if excluded.iter().any(|root| resolved.starts_with(root)) {
            return Err(LookupError::Rejected(
                resolved,
                "está dentro de los datos de omaBOT",
            ));
        }
        let metadata_error = |error: io::Error| {
            if error.kind() == io::ErrorKind::NotFound {
                LookupError::Dangling
            } else {
                LookupError::Rejected(resolved.clone(), "no se puede inspeccionar el componente")
            }
        };
        let meta = fs::symlink_metadata(&resolved).map_err(metadata_error)?;
        if meta.is_symlink() {
            check_permissions(&resolved, &meta)?;
            let mut target =
                resolved.with_file_name(fs::read_link(&resolved).map_err(metadata_error)?);
            if !components.as_path().as_os_str().is_empty() {
                target.push(components.as_path());
            }
            return checked(&target, executable, links_left - 1, excluded, home);
        }
        let last = components.as_path().as_os_str().is_empty();
        if last || !protected_ancestor(&resolved, &meta) {
            check_permissions(&resolved, &meta)?;
        }
        if meta.is_dir() && home != Some(resolved.as_path()) && has_git_marker(&resolved) {
            return Err(LookupError::Rejected(
                resolved,
                "está dentro de un repositorio Git",
            ));
        }
        if !(if executable && last {
            executable_file(&meta)
        } else {
            meta.is_dir()
        }) {
            return Err(LookupError::NotExecutable);
        }
    }
    // Un ancestro sticky no puede ser el directorio de un binario ni una
    // entrada del PATH. Se vuelve a comprobar incluso tras resolver enlaces.
    if executable && let Some(parent) = resolved.parent() {
        let meta = fs::metadata(parent).map_err(|_| {
            LookupError::Rejected(parent.into(), "no se puede inspeccionar el directorio")
        })?;
        check_permissions(parent, &meta)?;
    }
    let meta = fs::metadata(&resolved).map_err(|_| {
        LookupError::Rejected(resolved.clone(), "no se puede inspeccionar el componente")
    })?;
    check_permissions(&resolved, &meta)?;
    if if executable {
        executable_file(&meta)
    } else {
        meta.is_dir()
    } {
        Ok(resolved)
    } else {
        Err(LookupError::NotExecutable)
    }
}

#[derive(Default)]
pub(crate) struct Search {
    dirs: Vec<PathBuf>,
    shims: Vec<PathBuf>,
    mise_rejection: Option<LookupError>,
    excluded: Vec<PathBuf>,
    home: Option<PathBuf>,
}

impl Search {
    pub(crate) fn for_user() -> Self {
        let home = env::var_os("HOME").map(PathBuf::from);
        let path = env::var_os("PATH");
        let mut search = Self::new(home.as_deref(), path.as_deref(), |key| {
            env::var_os(key).map(PathBuf::from)
        });
        if let Some(data) = DAEMON_DATA.get() {
            search.excluded.push(data.clone());
            search.excluded.extend(fs::canonicalize(data).ok());
        }
        search
    }

    pub(crate) fn new(
        home: Option<&Path>,
        path: Option<&std::ffi::OsStr>,
        setting: impl Fn(&str) -> Option<PathBuf>,
    ) -> Self {
        let home = home.filter(|p| p.is_absolute());
        let real_home = home.and_then(|path| fs::canonicalize(path).ok());
        let absolute = |key| setting(key).filter(|p| p.is_absolute());
        let mut dirs: Vec<_> = path.into_iter().flat_map(env::split_paths).collect();
        let data = absolute("XDG_DATA_HOME").or_else(|| home.map(|h| h.join(".local/share")));
        if let Some(home) = home {
            dirs.extend(HOME_BINS.iter().map(|dir| home.join(dir)));
        }
        for key in ["NPM_CONFIG_PREFIX", "npm_config_prefix", "BUN_INSTALL"] {
            dirs.extend(absolute(key).map(|p| p.join("bin")));
        }
        for pnpm in [absolute("PNPM_HOME"), data.as_ref().map(|p| p.join("pnpm"))]
            .into_iter()
            .flatten()
        {
            dirs.push(pnpm.join("bin"));
            dirs.push(pnpm);
        }
        let mut shims = Vec::new();
        let mut mise_rejection = None;
        if let Some(mise) =
            absolute("MISE_DATA_DIR").or_else(|| data.as_ref().map(|p| p.join("mise")))
        {
            shims.push(mise.join("shims"));
            // No se carga la configuración de mise del proyecto ni se invoca mise.
            for tool in children(
                &mise.join("installs"),
                real_home.as_deref(),
                &mut mise_rejection,
            ) {
                let npm = tool
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("npm-"));
                for version in children(&tool, real_home.as_deref(), &mut mise_rejection) {
                    if npm {
                        dirs.push(version.join("node_modules/.bin"));
                    }
                    dirs.push(version.join("bin"));
                    dirs.push(version);
                }
            }
        }
        // Detrás de mise: no cambian lo que ya se encontraba.
        let config = absolute("XDG_CONFIG_HOME").or_else(|| home.map(|h| h.join(".config")));
        let in_home = |dir: &str| home.map(|h| h.join(dir));
        for nvm in [
            absolute("NVM_DIR"),
            in_home(".nvm"),
            config.map(|p| p.join("nvm")),
        ] {
            dirs.extend(versions(nvm, "versions/node", "bin"));
        }
        for fnm in [
            absolute("FNM_DIR"),
            data.as_ref().map(|p| p.join("fnm")),
            in_home(".fnm"),
        ] {
            dirs.extend(versions(fnm, "node-versions", "installation/bin"));
        }
        // Los de `~/.volta/bin` son shims: eligen versión, y hasta programa, según el proyecto.
        if let Some(volta) = absolute("VOLTA_HOME").or_else(|| in_home(".volta")) {
            let image = Some(volta.join("tools/image"));
            dirs.extend(versions(image.clone(), "node", "bin"));
            dirs.extend(versions(image.clone(), "packages", "bin"));
            for scope in entries(&volta.join("tools/image/packages")) {
                if scope
                    .file_name()
                    .is_some_and(|name| name.as_encoded_bytes()[0] == b'@')
                {
                    dirs.extend(entries(&scope).into_iter().map(|tool| tool.join("bin")));
                }
            }
            shims.push(volta.join("bin"));
        }
        dirs.extend(shims.iter().cloned());
        dirs.retain(|p| p.is_absolute());
        Self {
            dirs,
            shims,
            mise_rejection,
            excluded: Vec::new(),
            home: real_home,
        }
    }

    fn is_shim_dir(&self, dir: &Path) -> bool {
        self.shims
            .iter()
            .any(|shim| dir == shim || fs::canonicalize(shim).is_ok_and(|p| dir == p))
    }

    pub(crate) fn path(&self) -> std::ffi::OsString {
        let mut seen = std::collections::HashSet::new();
        let paths = self
            .dirs
            .iter()
            .filter_map(|dir| {
                let real = checked(dir, false, 32, &self.excluded, self.home.as_deref()).ok()?;
                (!self.is_shim_dir(dir) && !self.is_shim_dir(&real) && seen.insert(real.clone()))
                    .then_some(real)
            })
            .filter(|dir| env::join_paths([dir]).is_ok());
        env::join_paths(paths)
            .ok()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "/dev/null".into())
    }

    /// Carpetas que existen pero se descartan porque otros pueden escribir en ellas o en una de las
    /// que las contienen. Da el componente que hay que corregir, una vez.
    pub(crate) fn writable_by_others(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for dir in &self.dirs {
            if let Err(error) = checked(dir, false, 32, &self.excluded, self.home.as_deref())
                && let Some(component) = error.writable_component()
                && !found.iter().any(|known| known == component)
            {
                found.push(component.to_owned());
            }
        }
        found
    }

    pub(crate) fn resolve(&self, program: &Path) -> Result<PathBuf, LookupError> {
        self.locate(program).map_err(|(error, _)| error)
    }

    /// Como [`Self::resolve`], pero si falla da también la ruta encontrada a la que
    /// corresponde el error, si la hay. Con `None`, el programa no está en ninguna ruta.
    pub(crate) fn locate(&self, program: &Path) -> Result<PathBuf, (LookupError, Option<PathBuf>)> {
        self.locate_if(program, |_| true)
    }

    /// Sigue buscando si un candidato de confianza no supera la comprobación de ejecución.
    pub(crate) fn locate_if(
        &self,
        program: &Path,
        can_execute: impl Fn(&Path) -> bool,
    ) -> Result<PathBuf, (LookupError, Option<PathBuf>)> {
        let mut parts = program.components();
        let candidates = if program.is_absolute() {
            vec![program.to_path_buf()]
        } else if matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none() {
            self.dirs.iter().map(|dir| dir.join(program)).collect()
        } else {
            return Err((
                LookupError::Rejected(
                    program.into(),
                    "debe ser un nombre simple o una ruta absoluta",
                ),
                None,
            ));
        };
        let mut error = LookupError::Missing;
        let mut found = None;
        for candidate in candidates {
            if fs::symlink_metadata(&candidate).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            {
                continue;
            }
            if candidate.parent().is_some_and(|parent| {
                self.is_shim_dir(parent)
                    || fs::canonicalize(parent).is_ok_and(|p| self.is_shim_dir(&p))
            }) {
                if matches!(error, LookupError::Missing) {
                    error = LookupError::Shim;
                    found = Some(candidate);
                }
                continue;
            }
            match checked(&candidate, true, 32, &self.excluded, self.home.as_deref()) {
                Ok(real) => {
                    // Mantener el nombre del wrapper (algunas CLI lo usan para elegir el modo).
                    if real.file_name().is_some_and(|name| name == "mise")
                        || real.parent().is_some_and(|p| self.is_shim_dir(p))
                    {
                        if matches!(error, LookupError::Missing) {
                            error = LookupError::Shim;
                            found = Some(candidate);
                        }
                        continue;
                    }
                    if can_execute(&candidate) {
                        return Ok(candidate);
                    }
                    error = LookupError::NotExecutable;
                    found = Some(candidate);
                }
                Err(reason) => {
                    error = reason;
                    found = Some(candidate);
                }
            }
        }
        // Si no se pudo inspeccionar mise, no sabemos qué binarios contenía.
        // Solo damos ese diagnóstico si no hay una ruta más concluyente.
        if !program.is_absolute()
            && matches!(error, LookupError::Missing | LookupError::Shim)
            && let Some(reason) = &self.mise_rejection
        {
            return Err((reason.clone(), None));
        }
        Err((error, found))
    }
}

/// Carpetas de programas de cada versión, de mayor a menor. Solo las enumera: al buscar o al
/// componer el PATH se comprueba cada una, así que una insegura se rechaza y se explica.
fn versions(root: Option<PathBuf>, installs: &str, bin: &str) -> Vec<PathBuf> {
    root.map(|root| entries(&root.join(installs)))
        .unwrap_or_default()
        .into_iter()
        .map(|version| version.join(bin))
        .collect()
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    newest_first(&mut found);
    found
}

fn newest_first(paths: &mut [PathBuf]) {
    paths.sort_unstable_by(|a, b| {
        let version = |path: &Path| -> Vec<u64> {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                // nvm y fnm las llaman «v22.1.0».
                .trim_start_matches('v')
                .split('.')
                .map_while(|part| part.parse().ok())
                .collect()
        };
        version(b).cmp(&version(a)).then_with(|| b.cmp(a))
    });
}

fn children(dir: &Path, home: Option<&Path>, rejection: &mut Option<LookupError>) -> Vec<PathBuf> {
    fn validate(
        path: &Path,
        home: Option<&Path>,
        rejection: &mut Option<LookupError>,
    ) -> Option<PathBuf> {
        match checked(path, false, 32, &[], home) {
            Ok(real) => Some(real),
            Err(reason @ LookupError::Rejected(..)) => {
                rejection.get_or_insert(reason);
                None
            }
            Err(_) => None,
        }
    }

    if fs::symlink_metadata(dir).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return Vec::new();
    }
    let Some(dir) = validate(dir, home, rejection) else {
        return Vec::new();
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) => {
            rejection.get_or_insert_with(|| LookupError::MiseRead(dir, error.kind()));
            return Vec::new();
        }
    };
    let mut children = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                if validate(&path, home, rejection).is_some() {
                    children.push(path);
                }
            }
            Err(error) => {
                rejection.get_or_insert_with(|| LookupError::MiseRead(dir.clone(), error.kind()));
            }
        }
    }
    newest_first(&mut children);
    children
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    /// Busca un ejecutable bajo un proyecto cuyo `.git` prepara `marker`.
    fn resolve_with_marker(marker: impl FnOnce(&Path)) -> Result<(), LookupError> {
        // TMPDIR puede estar dentro del worktree, que el buscador rechaza.
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let project = root.path().canonicalize().unwrap().join("project");
        let bin = project.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("double");
        fs::write(&program, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        // Sin marcador se acepta: un rechazo posterior solo puede deberse a él.
        assert_eq!(checked(&program, true, 32, &[], None).unwrap(), program);

        let git = project.join(".git");
        marker(&git);
        let result = checked(&program, true, 32, &[], None);
        if git.is_dir() {
            // Sin permiso de lectura no se podría borrar la carpeta temporal.
            fs::set_permissions(&git, fs::Permissions::from_mode(0o700)).unwrap();
        }
        if let Err(LookupError::Rejected(path, reason)) = &result {
            assert_eq!(path, &project);
            assert_eq!(*reason, "está dentro de un repositorio Git");
        }
        result.map(|found| assert_eq!(found, program))
    }

    #[test]
    fn accepts_an_empty_git_directory() {
        resolve_with_marker(|git| fs::create_dir(git).unwrap()).unwrap();
    }

    #[test]
    fn rejects_a_git_directory_with_any_entry() {
        for name in ["HEAD", ".hidden"] {
            let result = resolve_with_marker(|git| {
                fs::create_dir(git).unwrap();
                fs::write(git.join(name), "").unwrap();
            });
            assert!(
                matches!(result, Err(LookupError::Rejected(..))),
                "{name}: {result:?}"
            );
        }
    }

    #[test]
    fn rejects_a_git_file() {
        for content in ["gitdir: elsewhere\n", ""] {
            let result = resolve_with_marker(|git| fs::write(git, content).unwrap());
            assert!(
                matches!(result, Err(LookupError::Rejected(..))),
                "{content:?}: {result:?}"
            );
        }
    }

    #[test]
    fn rejects_a_git_symlink_even_to_an_empty_directory() {
        let result = resolve_with_marker(|git| {
            let empty = git.with_file_name("empty");
            fs::create_dir(&empty).unwrap();
            symlink(&empty, git).unwrap();
        });
        assert!(
            matches!(result, Err(LookupError::Rejected(..))),
            "{result:?}"
        );
    }

    #[test]
    fn rejects_an_unreadable_git_directory() {
        // SAFETY: geteuid no recibe argumentos ni toca memoria de Rust.
        if unsafe { libc::geteuid() } == 0 {
            return; // root puede listar el directorio sin permiso de lectura.
        }
        let result = resolve_with_marker(|git| {
            fs::create_dir(git).unwrap();
            fs::set_permissions(git, fs::Permissions::from_mode(0o300)).unwrap();
        });
        assert!(
            matches!(result, Err(LookupError::Rejected(..))),
            "{result:?}"
        );
    }

    #[test]
    fn diagnoses_unreadable_mise_installs() {
        // SAFETY: geteuid no recibe argumentos ni toca memoria de Rust.
        if unsafe { libc::geteuid() } == 0 {
            return; // root puede listar el directorio sin permiso de lectura.
        }
        // TMPDIR puede estar dentro del worktree, que el buscador rechaza.
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let home_path = home.path().canonicalize().unwrap();
        let installs = home_path.join(".local/share/mise/installs");
        let version = installs.join("node/1.0.0");
        fs::create_dir_all(&version).unwrap();
        fs::set_permissions(&installs, fs::Permissions::from_mode(0o100)).unwrap();
        let traversable = fs::metadata(&version).is_ok();
        let search = Search::new(Some(&home_path), None, |_| None);
        let result = search.resolve(Path::new("double"));
        fs::set_permissions(&installs, fs::Permissions::from_mode(0o700)).unwrap();

        assert!(traversable);
        assert!(
            matches!(&result, Err(LookupError::MiseRead(path, io::ErrorKind::PermissionDenied)) if path == &installs),
            "{result:?}"
        );

        let bin = home_path.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        let alternative = bin.join("double");
        fs::write(&alternative, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&alternative, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(search.resolve(Path::new("double")).unwrap(), alternative);
    }

    #[test]
    fn diagnoses_shared_mise_paths_without_using_the_shim() {
        let home = tempfile::tempdir().unwrap();
        let mise = home.path().join(".local/share/mise");
        let installs = mise.join("installs");
        let version = installs.join("node/1.0.0");
        let bin = version.join("bin");
        let shims = mise.join("shims");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&shims).unwrap();
        let program = Path::new("double");
        let direct = bin.join(program);
        for path in [&direct, &shims.join(program)] {
            crate::process::tests::write_script(path, "#!/bin/sh\nexit 0\n");
        }
        let search = || Search::new(Some(home.path()), None, |_| None);
        for component in [&installs, &version] {
            fs::set_permissions(component, fs::Permissions::from_mode(0o775)).unwrap();
            let error = search().resolve(program).unwrap_err();
            assert!(matches!(&error, LookupError::Rejected(path, _) if path == component));
            assert!(error.next_step().contains("chmod go-w"));
            assert!(!env::split_paths(&search().path()).any(|path| path == bin));

            fs::set_permissions(component, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(search().resolve(program).unwrap(), direct);
        }
    }

    #[test]
    fn diagnoses_shared_prefix_and_accepts_it_after_making_it_private() {
        let home = tempfile::tempdir().unwrap();
        let prefix = home.path().join(".local");
        let bin = prefix.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = Path::new("double");
        let installed = bin.join(program);
        crate::process::tests::write_script(&installed, "#!/bin/sh\nexit 0\n");
        // Antes se podía ejecutar desde el PATH aunque el prefijo fuera compartido.
        fs::set_permissions(&prefix, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(
            std::process::Command::new(&installed)
                .status()
                .unwrap()
                .success()
        );
        let path = env::join_paths([&bin]).unwrap();
        let search = Search::new(Some(home.path()), Some(&path), |_| None);
        let error = search.resolve(program).unwrap_err();
        assert!(matches!(&error, LookupError::Rejected(component, _) if component == &prefix));
        assert!(error.detail().contains("escritura al grupo"));
        assert!(error.next_step().contains("chmod go-w"));
        assert!(!env::split_paths(&search.path()).any(|path| path == bin));

        fs::set_permissions(&prefix, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(search.resolve(program).unwrap(), installed);
        assert!(env::split_paths(&search.path()).any(|path| path == bin));
    }

    #[test]
    fn rejects_relative_writable_project_and_daemon_state() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let invalid = home.join("writable");
        let project = home.join("project");
        let state = home.join("state");
        for (dir, name) in [
            (&invalid, "writable"),
            (&project, "project"),
            (&state, "state"),
        ] {
            fs::create_dir(dir).unwrap();
            crate::process::tests::write_script(&dir.join(name), "#!/bin/sh\nexit 0\n");
        }
        fs::set_permissions(&invalid, fs::Permissions::from_mode(0o777)).unwrap();
        fs::write(project.join(".git"), b"gitdir: elsewhere").unwrap();
        fs::create_dir(home.join(".git")).unwrap();
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        symlink(project.join("project"), bin.join("project")).unwrap();
        symlink(state.join("state"), bin.join("state")).unwrap();
        let real = bin.join("real");
        crate::process::tests::write_script(&real, "#!/bin/sh\nexit 0\n");
        symlink(&real, bin.join("linked")).unwrap();
        fs::write(bin.join("noexec"), b"not executable").unwrap();
        let path = env::join_paths([Path::new("."), &invalid, &project, &state]).unwrap();
        let mut search = Search::new(Some(home), Some(&path), |_| None);
        search.excluded.push(state);
        assert!(search.resolve(Path::new("linked")).is_ok());
        for name in [
            "./project",
            "bin/../project",
            "writable",
            "project",
            "state",
        ] {
            assert!(
                matches!(
                    search.resolve(Path::new(name)),
                    Err(LookupError::Rejected(..))
                ),
                "{name}"
            );
        }
        assert!(matches!(
            search.resolve(Path::new("noexec")),
            Err(LookupError::NotExecutable)
        ));
        symlink(bin.join("missing"), bin.join("dangling")).unwrap();
        assert!(matches!(
            search.resolve(Path::new("dangling")),
            Err(LookupError::Dangling)
        ));
        assert_eq!(env::split_paths(&search.path()).collect::<Vec<_>>(), [bin]);
    }

    #[test]
    fn finds_engines_installed_with_node_managers_and_opencode() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let install = |bin: &str, name: &str| {
            let bin = home.join(bin);
            fs::create_dir_all(&bin).unwrap();
            crate::process::tests::write_script(&bin.join(name), "#!/bin/sh\nexit 0\n");
            bin.join(name)
        };
        let search = || Search::new(Some(home), None, |_| None);
        for bin in [
            ".opencode/bin",
            ".nvm/versions/node/v22.1.0/bin",
            ".config/nvm/versions/node/v22.1.0/bin",
            ".local/share/fnm/node-versions/v22.1.0/installation/bin",
            ".fnm/node-versions/v22.1.0/installation/bin",
            ".volta/tools/image/node/22.1.0/bin",
            ".volta/tools/image/packages/motor/bin",
            ".volta/tools/image/packages/@casa/motor/bin",
        ] {
            let program = install(bin, "doble");
            assert_eq!(search().resolve(Path::new("doble")).unwrap(), program);
            assert!(env::split_paths(&search().path()).any(|dir| dir == home.join(bin)));
            fs::remove_file(program).unwrap();
        }

        // La versión más nueva va delante, también con «v» y con dos cifras.
        install(".nvm/versions/node/v9.9.0/bin", "doble");
        let newest = install(".nvm/versions/node/v22.1.0/bin", "doble");
        assert_eq!(search().resolve(Path::new("doble")).unwrap(), newest);

        // Un shim de Volta no se usa, y otra persona no puede colar un programa.
        install(".volta/bin", "solo-shim");
        assert!(matches!(
            search().resolve(Path::new("solo-shim")),
            Err(LookupError::Shim)
        ));
        let shared = home.join(".nvm/versions/node/v24.0.0");
        install(".nvm/versions/node/v24.0.0/bin", "solo-compartido");
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(matches!(
            search().resolve(Path::new("solo-compartido")),
            Err(LookupError::Rejected(path, _)) if path == shared
        ));
        assert!(!env::split_paths(&search().path()).any(|dir| dir.starts_with(&shared)));
        // Se nombra la carpeta que hay que corregir, no las que cuelgan de ella.
        assert_eq!(search().writable_by_others(), [shared]);
        assert!(matches!(
            search().resolve(Path::new("no-instalado")),
            Err(LookupError::Missing)
        ));
    }

    #[test]
    fn finds_global_package_paths_and_mise_without_running_shims() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let bins = [
            ".cargo/bin",
            ".npm-global/bin",
            ".local/share/pnpm",
            ".bun/bin",
            ".local/share/mise/installs/node/26.1.0/bin",
            ".local/share/mise/installs/node/9.1.0/bin",
            ".local/share/mise/shims",
            ".local/share/pnpm/bin",
            ".local/share/mise/installs/npm-double/1.0.0/node_modules/.bin",
        ];
        for (i, bin) in bins.iter().enumerate() {
            let bin = home.join(bin);
            fs::create_dir_all(&bin).unwrap();
            crate::process::tests::write_script(
                &bin.join(format!("double-{i}")),
                "#!/bin/sh\nexit 0\n",
            );
        }
        let search = Search::new(Some(home), None, |_| None);
        for (i, bin) in bins.iter().enumerate().filter(|(i, _)| *i != 6) {
            let name = format!("double-{i}");
            assert_eq!(
                search.resolve(Path::new(&name)).unwrap(),
                home.join(bin).join(name)
            );
        }
        assert!(matches!(
            search.resolve(Path::new("double-6")),
            Err(LookupError::Shim)
        ));
        let path: Vec<_> = env::split_paths(&search.path()).collect();
        assert!(!path.contains(&home.join(bins[6])));
        assert!(
            path.iter().position(|p| p == &home.join(bins[4])).unwrap()
                < path.iter().position(|p| p == &home.join(bins[5])).unwrap()
        );
    }
}
