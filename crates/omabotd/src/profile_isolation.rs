//! Comprobación de rutas al arrancar y protección cruzada para el suelo.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use omabot_proto::paths;

const COLLISION: &str = "las rutas resueltas del perfil se solapan con la instancia habitual";
const OTHER_PROFILE: &str = "las rutas resueltas del perfil se solapan con otro perfil";
const UNRESOLVED: &str = "no se pudieron comprobar las rutas del perfil";
const UNLISTABLE: &str = "no se pudo listar una base de perfiles; se cancela el arranque";

fn data_files(data: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    ["", "-wal", "-shm", "-journal"]
        .into_iter()
        .map(|suffix| data.join(format!("{}{suffix}", omabot_store::DB_FILE)))
}

fn state_bases() -> impl Iterator<Item = PathBuf> {
    dirs::state_dir().into_iter().chain(paths::state_base())
}

fn environment_default_paths() -> Vec<PathBuf> {
    let data = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("omabot");
    let socket = paths::default_runtime_dir().join(paths::SOCKET_FILE);
    let mut protected = data_files(&data).collect::<Vec<_>>();
    protected.push(data);
    if let Some(data) = std::env::var_os(omabot_store::ENV_DATA_DIR).filter(|v| !v.is_empty()) {
        let data = PathBuf::from(data);
        protected.extend(data_files(&data));
        protected.push(data);
    }
    protected.extend(paths::daemon_socket_files(&socket));
    if let Some(socket) =
        std::env::var_os(paths::ENV_SOCKET).filter(|v| !v.is_empty() && v.to_str().is_some())
    {
        protected.extend(paths::daemon_socket_files(Path::new(&socket)));
    }
    for base in state_bases() {
        let state = base.join("omabot");
        protected.extend([state.clone(), state.join("logs"), state.join("crashes")]);
    }
    protected
}

struct AccountPaths {
    home: Option<PathBuf>,
    runtime: PathBuf,
    fallback_runtime: Option<PathBuf>,
}

static ACCOUNT: LazyLock<AccountPaths> = LazyLock::new(|| {
    let account = omabot_config::system_account();
    AccountPaths {
        home: account.home.clone(),
        runtime: PathBuf::from(format!("/run/user/{}/omabot", account.uid)),
        fallback_runtime: account.username.as_ref().map(|user| {
            let mut basename = OsString::from("omabot-");
            basename.push(user);
            Path::new("/tmp").join(basename)
        }),
    }
});

impl AccountPaths {
    fn profile_parents(&self) -> Vec<PathBuf> {
        let mut parents: Vec<_> = self
            .runtime
            .parent()
            .map(Path::to_path_buf)
            .into_iter()
            .chain(self.fallback_runtime.clone())
            .collect();
        if let Some(home) = &self.home {
            parents.extend([".local/share", ".local/state", ".config"].map(|p| home.join(p)));
            #[cfg(target_os = "macos")]
            parents.push(home.join("Library/Application Support"));
        }
        parents
    }

    fn add_defaults(&self, roots: &mut Vec<PathBuf>) {
        for dir in std::iter::once(&self.runtime).chain(&self.fallback_runtime) {
            roots.extend(paths::daemon_socket_files(&dir.join(paths::SOCKET_FILE)));
        }
        if let Some(home) = &self.home {
            let data = home.join(".local/share/omabot");
            let state = home.join(".local/state/omabot");
            roots.extend(data_files(&data));
            roots.extend([
                data,
                state.clone(),
                state.join("logs"),
                state.join("crashes"),
                home.join(".config/omabot"),
            ]);
            #[cfg(target_os = "macos")]
            {
                let data = home.join("Library/Application Support/omabot");
                roots.extend(data_files(&data));
                roots.push(data);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ManagedTask {
    data: PathBuf,
    task: PathBuf,
}

impl ManagedTask {
    fn current() -> Option<Self> {
        let (data, task) = crate::startup_profile::managed_worktree()?;
        Some(Self {
            data: resolve(&data).ok()?,
            task: resolve(&task).ok()?,
        })
    }

    fn permits(&self, ordinary: &Path, profile: &Path) -> bool {
        ordinary == self.data && profile.starts_with(&self.task)
    }
}

fn default_paths(
    mut roots: Vec<PathBuf>,
    account: &AccountPaths,
    task: Option<&ManagedTask>,
) -> Vec<PathBuf> {
    account.add_defaults(&mut roots);
    if let Some(task) = task {
        roots.extend(data_files(&task.data));
        roots.push(task.data.clone());
    }
    roots
}

fn environment_profile_parents() -> Vec<PathBuf> {
    dirs::data_dir()
        .into_iter()
        .chain(state_bases())
        .chain(dirs::config_dir())
        .chain([paths::profile_runtime_parent()])
        .collect()
}

/// Comprueba ambas instancias antes de inicializar logs, SQLite o el socket.
pub fn check_paths(config: &crate::Config) -> Result<(), &'static str> {
    if !paths::has_profile() {
        return Ok(());
    }
    let task = ManagedTask::current();
    let mut parents = environment_profile_parents();
    parents.extend(ACCOUNT.profile_parents());
    let (other_profiles, listed) =
        CrossProtection::with_profile_names(vec![], parents, Some(paths::instance_name()));
    if !listed {
        return Err(UNLISTABLE);
    }
    check_overlap(
        effective_profile_paths(config),
        default_paths(environment_default_paths(), &ACCOUNT, task.as_ref()),
        task.as_ref(),
        &other_profiles,
    )
}

fn effective_profile_paths(config: &crate::Config) -> Vec<PathBuf> {
    let mut profile = vec![config.data_dir.clone()];
    profile.extend(paths::daemon_socket_files(&config.socket_path));
    profile.extend(config.socket_path.parent().map(Path::to_path_buf));
    profile.extend(data_files(&config.data_dir));
    for base in state_bases() {
        let state = base.join(paths::instance_name());
        profile.extend([state.clone(), state.join("logs"), state.join("crashes")]);
    }
    profile
}

fn check_overlap(
    profile: Vec<PathBuf>,
    ordinary: Vec<PathBuf>,
    task: Option<&ManagedTask>,
    other_profiles: &CrossProtection,
) -> Result<(), &'static str> {
    let resolve_all = |paths: Vec<PathBuf>| {
        paths
            .iter()
            .map(|path| resolve(path))
            .collect::<io::Result<Vec<_>>>()
            .map_err(|_| UNRESOLVED)
    };
    let profile = resolve_all(profile)?;
    let usual = resolve_all(ordinary)?;
    if profile.iter().any(|p| {
        usual.iter().any(|d| {
            (p.starts_with(d) || d.starts_with(p)) && !task.is_some_and(|task| task.permits(d, p))
        })
    }) {
        return Err(COLLISION);
    }
    if profile
        .iter()
        .any(|path| other_profiles.overlaps_roots(path))
    {
        return Err(OTHER_PROFILE);
    }
    Ok(())
}

/// Sigue enlaces de directorios y de hojas, incluso si su destino aún no existe.
/// Los componentes `..` se aplican después de resolver el enlace anterior.
pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    fn walk(out: &mut PathBuf, path: &Path, links: &mut u8) -> io::Result<()> {
        for component in path.components() {
            match component {
                Component::RootDir | Component::Prefix(_) => out.push(component.as_os_str()),
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(name) => {
                    out.push(name);
                    match fs::symlink_metadata(&*out) {
                        Ok(meta) if meta.is_symlink() => {
                            *links = links.checked_sub(1).ok_or(io::ErrorKind::InvalidData)?;
                            let target = fs::read_link(&*out)?;
                            out.pop();
                            walk(out, &target, links)?;
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(err),
                    }
                }
            }
        }
        Ok(())
    }

    let mut out = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir()?
    };
    walk(&mut out, path, &mut 40)?;
    Ok(out)
}

/// Restricciones adicionales sobre la otra instancia, sin sustituir el suelo vigente.
#[derive(Debug, Clone, Default)]
pub(crate) struct CrossProtection {
    roots: Vec<PathBuf>,
    profile_parents: Vec<PathBuf>,
    managed_task: Option<ManagedTask>,
    own_namespace: Option<String>,
}

impl CrossProtection {
    pub(crate) fn current() -> Self {
        if paths::has_profile() {
            let mut roots = environment_default_paths();
            if let Some(config) = dirs::config_dir() {
                roots.push(config.join("omabot"));
            }
            Self::for_named(
                roots,
                &ACCOUNT,
                ManagedTask::current(),
                environment_profile_parents(),
                paths::instance_name(),
            )
        } else {
            Self::new(vec![], environment_profile_parents())
        }
    }

    fn for_named(
        roots: Vec<PathBuf>,
        account: &AccountPaths,
        task: Option<ManagedTask>,
        mut parents: Vec<PathBuf>,
        namespace: &str,
    ) -> Self {
        parents.extend(account.profile_parents());
        let (mut protected, _) = Self::with_profile_names(
            default_paths(roots, account, task.as_ref()),
            parents,
            Some(namespace),
        );
        protected.managed_task = task;
        protected
    }

    pub(crate) fn new(roots: Vec<PathBuf>, parents: Vec<PathBuf>) -> Self {
        Self::with_profile_names(roots, parents, None).0
    }

    fn with_profile_names(
        mut roots: Vec<PathBuf>,
        mut parents: Vec<PathBuf>,
        own_namespace: Option<&str>,
    ) -> (Self, bool) {
        parents.sort_unstable();
        parents.dedup();
        // Los nombres reservados se protegen antes de crearse. Los que ya existen
        // aportan también su destino canónico si son enlaces.
        let mut listed = true;
        for parent in &parents {
            let entries = match fs::read_dir(parent) {
                Ok(entries) => entries,
                Err(err)
                    if err.kind() == io::ErrorKind::NotFound
                        && fs::symlink_metadata(parent)
                            .is_err_and(|err| err.kind() == io::ErrorKind::NotFound) =>
                {
                    continue;
                }
                Err(_) => {
                    listed = false;
                    continue;
                }
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    listed = false;
                    continue;
                };
                if entry.file_name().to_str().is_some_and(|name| {
                    Some(name) != own_namespace && paths::is_profile_namespace(name)
                }) {
                    let root = entry.path();
                    if root.is_dir() {
                        roots.extend(data_files(&root));
                        roots.extend(paths::daemon_socket_files(&root.join(paths::SOCKET_FILE)));
                        roots.extend([root.join("logs"), root.join("crashes")]);
                    }
                    roots.push(root);
                }
            }
        }
        let resolved = |paths: Vec<PathBuf>| {
            paths
                .into_iter()
                .filter_map(|path| resolve(&path).ok())
                .collect()
        };
        (
            Self {
                roots: resolved(roots),
                profile_parents: parents
                    .into_iter()
                    .map(|path| resolve(&path).unwrap_or_else(|_| crate::floor::canon(&path)))
                    .collect(),
                managed_task: None,
                own_namespace: own_namespace.map(str::to_owned),
            },
            listed,
        )
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| {
            path.starts_with(root)
                && !self
                    .managed_task
                    .as_ref()
                    .is_some_and(|task| task.permits(root, path))
        }) || self.profile_parents.iter().any(|parent| {
            path.strip_prefix(parent)
                .ok()
                .and_then(|rest| rest.components().next())
                .and_then(|first| first.as_os_str().to_str())
                .is_some_and(|name| {
                    self.own_namespace.as_deref() != Some(name) && paths::is_profile_namespace(name)
                })
        })
    }

    pub(crate) fn overlaps(&self, path: &Path) -> bool {
        self.overlaps_roots(path)
            || self
                .profile_parents
                .iter()
                .any(|root| root.starts_with(path))
    }

    fn overlaps_roots(&self, path: &Path) -> bool {
        self.contains(path) || self.roots.iter().any(|root| root.starts_with(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn unlistable_base_keeps_its_names_protected_in_the_floor() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap().join("no-es-directorio");
        fs::write(&base, "").unwrap();
        let (floor, listed) =
            CrossProtection::with_profile_names(vec![], vec![base.clone()], Some("omabot-prueba"));
        assert!(!listed);
        assert!(floor.contains(&base.join("omabot-ajeno/omabot.sqlite")));
        assert!(!floor.contains(&base.join("omabot-prueba/nota")));
    }

    #[test]
    fn overlap_checks_the_effective_config_data_and_socket() {
        let dir = tempfile::tempdir().unwrap();
        let ordinary_data = dir.path().join("habitual/datos");
        let ordinary_socket = dir.path().join("habitual/run/daemon.sock");
        let collision = |config: &crate::Config| {
            check_overlap(
                effective_profile_paths(config),
                vec![ordinary_data.clone(), ordinary_socket.clone()],
                None,
                &CrossProtection::default(),
            )
        };
        let mut config = crate::Config::from_env().unwrap();
        config.data_dir = ordinary_data.clone();
        config.socket_path = dir.path().join("perfil/run/d.sock");
        assert_eq!(collision(&config), Err(COLLISION));
        config.data_dir = dir.path().join("perfil/datos");
        config.socket_path = ordinary_socket.clone();
        assert_eq!(collision(&config), Err(COLLISION));
        config.socket_path = dir.path().join("perfil/run/d.sock");
        assert_eq!(collision(&config), Ok(()));
        // El de herramientas también cuenta, aunque solo él lleve a la otra instancia.
        fs::create_dir_all(dir.path().join("perfil/run")).unwrap();
        symlink(&ordinary_socket, config.tools_socket_path()).unwrap();
        assert_eq!(collision(&config), Err(COLLISION));
    }

    #[test]
    fn account_defaults_are_protected_with_a_different_profile_environment() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let account = AccountPaths {
            home: Some(root.join("cuenta")),
            runtime: root.join("run-uid/omabot"),
            fallback_runtime: None,
        };
        let ordinary = root.join("cuenta/.local/share/omabot");
        let inherited = root.join("otra-ruta.sock");
        let other_env = root.join("xdg-temporal/omabot");
        let profile = other_env.with_file_name("omabot-prueba");
        fs::create_dir(profile.parent().unwrap()).unwrap();
        symlink(&ordinary, &profile).unwrap();
        let references = vec![other_env, inherited.clone()];
        assert_eq!(
            check_overlap(
                vec![profile.clone()],
                default_paths(references.clone(), &account, None),
                None,
                &CrossProtection::default(),
            ),
            Err(COLLISION)
        );
        let named = CrossProtection::for_named(references, &account, None, vec![], "omabot-prueba");
        assert!(named.contains(&resolve(&profile.join("omabot.sqlite")).unwrap()));
        assert!(named.contains(&resolve(&inherited).unwrap()));
        assert!(named.contains(&resolve(&account.runtime.join(paths::SOCKET_FILE)).unwrap()));
        let ordinary_floor = CrossProtection::new(vec![], vec![root.join("cuenta/.local/share")]);
        assert!(
            ordinary_floor.contains(&resolve(&ordinary.with_file_name("omabot-prueba")).unwrap())
        );
        // Las bases XDG temporales ajenas no se descubren desde la instancia habitual.
        fs::remove_file(&profile).unwrap();
        assert!(!ordinary_floor.contains(&resolve(&profile).unwrap()));
    }

    #[test]
    fn managed_task_allows_its_own_profile_but_not_sibling_data() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().canonicalize().unwrap().join("datos");
        let task = ManagedTask {
            task: data.join("worktrees/mi-tarea"),
            data: data.clone(),
        };
        let account = AccountPaths {
            home: None,
            runtime: dir.path().join("run-uid/omabot"),
            fallback_runtime: None,
        };
        let own = task.task.join("xdg/omabot-prueba");
        let sibling = data.join("worktrees/otra-tarea/xdg/omabot-prueba");
        fs::create_dir_all(&task.task).unwrap();
        fs::create_dir_all(sibling.join("sub")).unwrap();
        let link = task.task.join("atajo");
        symlink(sibling.join("sub"), &link).unwrap();
        let escape = link.join("../datos");
        let usual = default_paths(vec![], &account, Some(&task));
        assert_eq!(
            check_overlap(
                vec![own.clone()],
                usual.clone(),
                Some(&task),
                &CrossProtection::default()
            ),
            Ok(())
        );
        assert_eq!(
            check_overlap(
                vec![sibling.clone()],
                usual.clone(),
                Some(&task),
                &CrossProtection::default()
            ),
            Err(COLLISION)
        );
        assert_eq!(
            check_overlap(
                vec![escape.clone()],
                usual,
                Some(&task),
                &CrossProtection::default()
            ),
            Err(COLLISION)
        );
        let named =
            CrossProtection::for_named(vec![], &account, Some(task), vec![], "omabot-prueba");
        assert!(!named.contains(&own));
        assert!(named.contains(&sibling));
        assert!(named.contains(&resolve(&escape).unwrap()));
    }

    #[test]
    fn refuses_data_and_socket_aliases_to_a_different_profile_but_allows_the_same_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let account = AccountPaths {
            home: Some(root.join("cuenta")),
            runtime: root.join("run-uid/omabot"),
            fallback_runtime: None,
        };
        let other_data = root.join("cuenta/.local/share/omabot-otro");
        let other_socket = account
            .runtime
            .with_file_name("omabot-otro")
            .join(paths::SOCKET_FILE);
        let own_data = other_data.with_file_name("omabot-prueba");
        let own_socket = account
            .runtime
            .with_file_name("omabot-prueba")
            .join(paths::SOCKET_FILE);
        fs::create_dir_all(&other_data).unwrap();
        fs::create_dir_all(&own_data).unwrap();
        fs::create_dir_all(other_socket.parent().unwrap()).unwrap();
        fs::create_dir_all(own_socket.parent().unwrap()).unwrap();
        let data_alias = root.join("xdg-temporal/omabot-prueba");
        fs::create_dir(data_alias.parent().unwrap()).unwrap();
        symlink(&other_data, &data_alias).unwrap();
        let socket_alias = root.join("temporal.sock");
        symlink(&other_socket, &socket_alias).unwrap();

        let check = |paths| {
            check_overlap(
                paths,
                default_paths(vec![], &account, None),
                None,
                &CrossProtection::with_profile_names(
                    vec![],
                    account.profile_parents(),
                    Some("omabot-prueba"),
                )
                .0,
            )
        };
        assert_eq!(check(vec![data_alias.clone()]), Err(OTHER_PROFILE));
        assert_eq!(check(vec![socket_alias.clone()]), Err(OTHER_PROFILE));
        assert_eq!(check(vec![own_data.clone(), own_socket]), Ok(()));
        fs::remove_file(&data_alias).unwrap();
        symlink(&own_data, &data_alias).unwrap();
        assert_eq!(check(vec![data_alias]), Ok(()));

        let floor = CrossProtection::for_named(vec![], &account, None, vec![], "omabot-prueba");
        assert!(floor.contains(&resolve(&other_data.join(omabot_store::DB_FILE)).unwrap()));
        assert!(floor.contains(&resolve(&socket_alias).unwrap()));
        assert!(!floor.contains(&resolve(&own_data.join("nota")).unwrap()));
    }
}
