//! Cálculo de raíces de escritura para una tarea.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{
    ENGINE_ACP, ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_CODEX_APP, ENGINE_FAKE, ENGINE_GROK,
    ENGINE_HERMES, ENGINE_OLLAMA, ENGINE_OPENAI_COMPAT, ENGINE_OPENCODE,
};

pub struct TaskWritePaths<'a> {
    /// Ruta física exacta acreditada por el registro de tareas, no por el motor.
    pub worktree: &'a Path,
    /// Ruta física exacta acreditada por Git para esa tarea. Es compartida:
    /// concederla no aísla los metadatos de unos worktrees de los de otros.
    pub git_common_dir: &'a Path,
    /// Temporal privado del turno, no el temporal general del sistema.
    pub turn_tmp: Option<&'a Path>,
    /// Clave del bot acreditada por el daemon, no por el motor.
    pub bot_key: &'a str,
    /// Configuración efectiva del motor, solo si es su carpeta aislada.
    pub engine_home: Option<&'a Path>,
    /// Cachés concretas dentro del worktree o de la carpeta aislada.
    pub caches: &'a [PathBuf],
    pub personal_home: &'a Path,
    /// Rutas protegidas adicionales acreditadas por el daemon, también fuera de
    /// su directorio de datos (credenciales, estado y worktrees ajenos).
    pub protected_paths: &'a [PathBuf],
    pub daemon_data: &'a Path,
    pub daemon_socket: &'a Path,
    pub daemon_database: &'a Path,
}

/// Calcula raíces exactas, sin derivar permisos para sus carpetas padre.
///
/// El llamador aporta la resolución física (p. ej. `|path| path.canonicalize()`
/// para rutas existentes). Debe resolver enlaces y `..` en orden de recorrido,
/// sin normalizar léxicamente antes, y fallar si no puede confirmar una ruta.
/// No crea carpetas ni aplica permisos. El resultado no fija la identidad de
/// las carpetas: antes de instalar reglas habrá que abrirlas y comprobar su
/// identidad, y usar esos mismos descriptores para instalar las reglas.
pub fn task_writable_roots(
    engine: &str,
    paths: &TaskWritePaths<'_>,
    resolve: impl Fn(&Path) -> io::Result<PathBuf>,
) -> io::Result<Vec<PathBuf>> {
    match engine {
        ENGINE_FAKE | ENGINE_OPENAI_COMPAT | ENGINE_OLLAMA => return Ok(Vec::new()),
        ENGINE_CLAUDE | ENGINE_CODEX | ENGINE_CODEX_APP | ENGINE_GROK | ENGINE_ACP
        | ENGINE_HERMES | ENGINE_OPENCODE => {}
        _ => return Err(invalid("motor desconocido para el cálculo de raíces")),
    }

    let resolve_absolute = |path: &Path| {
        if !path.is_absolute() {
            return Err(invalid("se necesita una ruta absoluta"));
        }
        let resolved = resolve(path)?;
        if !resolved.is_absolute() {
            return Err(invalid("el resolvedor debe devolver una ruta absoluta"));
        }
        Ok(resolved)
    };
    let resolve_dir = |path: &Path| {
        let resolved = resolve_absolute(path)?;
        if !std::fs::metadata(&resolved)?.is_dir() {
            return Err(invalid("una raíz de escritura no es un directorio"));
        }
        Ok(resolved)
    };
    let exact_dir = |path: &Path| {
        let resolved = resolve_dir(path)?;
        if resolved != path {
            return Err(invalid(
                "una raíz acreditada no coincide con su ruta física",
            ));
        }
        Ok(resolved)
    };
    let worktree = exact_dir(paths.worktree)?;
    let git = exact_dir(paths.git_common_dir)?;
    let tmp = paths.turn_tmp.map(exact_dir).transpose()?;
    let data = resolve_absolute(paths.daemon_data)?;
    let personal = resolve_absolute(paths.personal_home)?;
    if tmp.as_ref().is_some_and(|tmp| {
        tmp.parent() != Some(&worktree)
            || !tmp
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b".omabot-tmp-"))
    }) || overlaps(&git, &data)
        || overlaps(&git, &worktree)
    {
        return Err(invalid("una raíz no corresponde a su propósito"));
    }

    let mut protected = Vec::new();
    for path in [paths.daemon_socket, paths.daemon_database]
        .into_iter()
        .chain(paths.protected_paths.iter().map(PathBuf::as_path))
    {
        protected.push(resolve_absolute(path)?);
        // Proteger también la entrada original si el último componente es un enlace.
        let parent = path
            .parent()
            .ok_or_else(|| invalid("falta la carpeta padre"))?;
        let name = path
            .file_name()
            .ok_or_else(|| invalid("falta el nombre del archivo"))?;
        protected.push(resolve_absolute(parent)?.join(name));
    }

    let mut roots = vec![worktree.clone(), git];
    roots.extend(tmp);
    let isolated = paths
        .engine_home
        .map(|path| {
            use std::path::Component;

            let mut key = Path::new(paths.bot_key).components();
            if !matches!((key.next(), key.next()), (Some(Component::Normal(_)), None)) {
                return Err(invalid("clave de bot no válida"));
            }
            let bot_home = data.join("engine-homes").join(paths.bot_key);
            let expected = crate::homes::isolated_dir(&bot_home, engine)
                .ok_or_else(|| invalid("el motor no tiene una carpeta aislada"))?;
            let root = exact_dir(path)?;
            if root != expected || overlaps(&root, &worktree) {
                return Err(invalid(
                    "la carpeta del motor no es la aislada para este bot y motor",
                ));
            }
            Ok(root)
        })
        .transpose()?;
    roots.extend(isolated.iter().cloned());
    for cache in paths.caches {
        let root = resolve_dir(cache)?;
        if !root.starts_with(&worktree)
            && !isolated.as_ref().is_some_and(|home| root.starts_with(home))
        {
            return Err(invalid(
                "una caché queda fuera de las carpetas privadas acreditadas",
            ));
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    for root in &roots {
        if data.starts_with(root)
            || personal.starts_with(root)
            || protected.iter().any(|path| overlaps(path, root))
        {
            return Err(invalid("una raíz de escritura abarca una ruta protegida"));
        }
    }
    Ok(roots)
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    fn with_paths(test: impl FnOnce(&Path, TaskWritePaths<'_>)) {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().canonicalize().unwrap();
        let data = repo.join("data");
        let worktree = data.join("worktrees/task");
        let git = repo.join(".git");
        let tmp = worktree.join(".omabot-tmp-turn");
        let home = data.join("engine-homes/bot/codex");
        let personal = repo.join("home");
        let caches = [worktree.join("cache"), tmp.clone()];
        let socket = data.join("runtime/socket");
        let db = data.join("state/db");
        for dir in [
            &tmp,
            &git,
            &home,
            &personal,
            &caches[0],
            socket.parent().unwrap(),
            db.parent().unwrap(),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::File::create(&socket).unwrap();
        fs::File::create(&db).unwrap();
        test(
            &repo,
            TaskWritePaths {
                worktree: &worktree,
                git_common_dir: &git,
                turn_tmp: Some(&tmp),
                bot_key: "bot",
                engine_home: Some(&home),
                caches: &caches,
                personal_home: &personal,
                protected_paths: &[],
                daemon_data: &data,
                daemon_socket: &socket,
                daemon_database: &db,
            },
        );
    }

    #[test]
    fn process_roots_are_exact_and_http_needs_none() {
        with_paths(|repo, paths| {
            let expected = [
                paths.worktree.to_owned(),
                paths.git_common_dir.to_owned(),
                paths.turn_tmp.unwrap().to_owned(),
                paths.engine_home.unwrap().to_owned(),
                paths.caches[0].clone(),
            ];
            for engine in [
                ENGINE_CLAUDE,
                ENGINE_CODEX,
                ENGINE_CODEX_APP,
                ENGINE_GROK,
                ENGINE_ACP,
                ENGINE_HERMES,
            ] {
                let home =
                    crate::homes::isolated_dir(&paths.daemon_data.join("engine-homes/bot"), engine);
                let mut expected = expected.to_vec();
                if let Some(home) = &home {
                    fs::create_dir_all(home).unwrap();
                    expected[3] = home.clone();
                } else {
                    expected.remove(3);
                }
                let configured = TaskWritePaths {
                    engine_home: home.as_deref(),
                    ..paths
                };
                assert_eq!(
                    task_writable_roots(engine, &configured, Path::canonicalize).unwrap(),
                    expected
                );
            }
            for engine in [ENGINE_FAKE, ENGINE_OPENAI_COMPAT, ENGINE_OLLAMA] {
                assert!(
                    task_writable_roots(engine, &paths, |_| unreachable!())
                        .unwrap()
                        .is_empty()
                );
            }
            assert!(!expected.contains(&repo.to_owned()));
        });
    }

    #[test]
    fn rejects_protected_paths_and_worktree_parents_after_resolution() {
        with_paths(|repo, paths| {
            let alias = repo.join("alias");
            symlink(paths.daemon_socket.parent().unwrap(), &alias).unwrap();
            let socket_dir = alias.join("../runtime");
            assert_eq!(
                socket_dir.canonicalize().unwrap(),
                paths.daemon_socket.parent().unwrap()
            );
            let worktrees = paths.worktree.parent().unwrap();
            for root in [
                repo,
                paths.daemon_data,
                worktrees,
                &socket_dir,
                paths.daemon_database.parent().unwrap(),
            ] {
                let configured = TaskWritePaths {
                    engine_home: Some(root),
                    ..paths
                };
                let error =
                    task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            }
            let missing = repo.join("missing");
            let configured = TaskWritePaths {
                engine_home: Some(&missing),
                ..paths
            };
            assert_eq!(
                task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::NotFound
            );
        });
    }

    #[test]
    fn protects_both_the_database_link_and_its_target() {
        with_paths(|repo, paths| {
            let external = repo.join("storage");
            fs::create_dir(&external).unwrap();
            let target = external.join("actual-db");
            fs::rename(paths.daemon_database, &target).unwrap();
            symlink(&target, paths.daemon_database).unwrap();
            for root in [&external, paths.daemon_database.parent().unwrap()] {
                let configured = TaskWritePaths {
                    worktree: root,
                    turn_tmp: Some(&root.join(".omabot-tmp-turn")),
                    caches: &[],
                    ..paths
                };
                fs::create_dir(configured.turn_tmp.unwrap()).unwrap();
                assert_eq!(
                    task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize)
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::InvalidInput
                );
            }
        });
    }

    #[test]
    fn rejects_aliases_to_unrelated_directories_and_protects_external_state() {
        with_paths(|repo, paths| {
            let foreign = [
                paths.personal_home.to_owned(),
                paths.daemon_data.join("engine-homes/bot/claude"),
                paths.daemon_data.join("engine-homes/other/codex"),
                paths.daemon_data.join("worktrees/other"),
                repo.join("external-credentials"),
            ];
            let alias = paths.worktree.join("cache-link");
            for directory in foreign {
                fs::create_dir_all(&directory).unwrap();
                symlink(&directory, &alias).unwrap();
                let configured = TaskWritePaths {
                    caches: std::slice::from_ref(&alias),
                    ..paths
                };
                assert!(
                    task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize).is_err()
                );
                let configured = TaskWritePaths {
                    engine_home: Some(&alias),
                    ..paths
                };
                assert!(
                    task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize).is_err()
                );
                fs::remove_file(&alias).unwrap();
            }
            let external = repo.join("external-state");
            symlink(paths.engine_home.unwrap(), &external).unwrap();
            let configured = TaskWritePaths {
                protected_paths: &[external],
                ..paths
            };
            assert!(task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize).is_err());
        });
    }

    #[test]
    fn rejects_non_absolute_results_and_non_directory_roots() {
        with_paths(|_, paths| {
            assert_eq!(
                task_writable_roots(ENGINE_CODEX, &paths, |_| Ok("relative".into()))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
            let file = paths.worktree.join("cache-file");
            fs::File::create(&file).unwrap();
            let configured = TaskWritePaths {
                caches: &[file],
                ..paths
            };
            assert_eq!(
                task_writable_roots(ENGINE_CODEX, &configured, Path::canonicalize)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        });
    }
}
