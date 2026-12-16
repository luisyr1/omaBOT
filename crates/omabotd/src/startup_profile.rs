//! Ayuda para no arrancar por accidente la instancia habitual desde una tarea.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub fn check_worktree() -> Result<(), &'static str> {
    if !std::env::current_dir().is_ok_and(|cwd| bot_worktree(&cwd).is_some()) {
        return Ok(());
    }
    if !omabot_proto::paths::has_profile() {
        return Err(
            "desde un worktree de bot no se puede arrancar omabotd sin perfil; usa omabotd --profile <nombre>",
        );
    }
    if std::env::var("OMABOT_SECRETS").as_deref() != Ok("memory") {
        return Err("un perfil desde un worktree de bot requiere OMABOT_SECRETS=memory");
    }
    Ok(())
}

fn bot_worktree(cwd: &Path) -> Option<(&Path, bool)> {
    cwd.ancestors().find_map(|root| {
        // En la copia principal .git es un directorio.
        let marker = read_git_metadata(&root.join(".git"))?;
        let gitdir = marker.trim().strip_prefix("gitdir: ")?;
        let gitdir = root.join(gitdir);
        let head = read_git_metadata(&gitdir.join("HEAD"))?;
        let managed = root.parent().and_then(Path::file_name) == Some(OsStr::new("worktrees"))
            && root.file_name() == gitdir.file_name()
            && root
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| uuid::Uuid::parse_str(name).is_ok());
        // También si se desprendió el HEAD de un worktree gestionado por omaBOT.
        (managed || head.trim().starts_with("ref: refs/heads/bot/")).then_some((root, managed))
    })
}

pub(crate) fn managed_worktree() -> Option<(PathBuf, PathBuf)> {
    let cwd = std::env::current_dir().ok()?;
    managed_worktree_at(&cwd)
}

fn managed_worktree_at(cwd: &Path) -> Option<(PathBuf, PathBuf)> {
    let (task, managed) = bot_worktree(cwd)?;
    if !managed {
        return None;
    }
    Some((task.parent()?.parent()?.to_path_buf(), task.to_path_buf()))
}

fn read_git_metadata(path: &Path) -> Option<String> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn managed_worktree_identifies_the_enclosing_daemon_data() {
        let dir = tempfile::tempdir().unwrap();
        let id = "00000000-0000-0000-0000-000000000001";
        let data = dir.path().join("datos");
        let task = data.join("worktrees").join(id);
        let gitdir = dir.path().join("repo/.git/worktrees").join(id);
        fs::create_dir_all(task.join("sub")).unwrap();
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(task.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        fs::write(gitdir.join("HEAD"), "1234567890abcdef\n").unwrap();
        assert_eq!(managed_worktree_at(&task.join("sub")), Some((data, task)));
    }
}
