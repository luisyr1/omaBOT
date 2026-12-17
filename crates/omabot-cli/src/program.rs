//! Cómo escribir `omabot` en las órdenes que se enseñan, para que funcionen al pegarlas en una
//! terminal nueva (#245).

use std::ffi::OsStr;
use std::path::Path;

const NAME: &str = "omabot";
const DAEMON: &str = "omabotd";

/// `omabot` si está en el PATH; si no, la ruta completa de este ejecutable, entrecomillada.
pub(crate) fn name() -> String {
    resolve(
        NAME,
        std::env::var_os("PATH").as_deref(),
        std::env::current_exe().ok().as_deref(),
        None,
    )
}

/// Como [`name`], para `omabotd`: fuera del PATH, la ruta del que está junto a este ejecutable.
pub(crate) fn daemon_name() -> String {
    let daemon = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(DAEMON));
    resolve(
        DAEMON,
        std::env::var_os("PATH").as_deref(),
        daemon.as_deref(),
        None,
    )
}

/// Como [`name`], para textos que se comparten: la carpeta personal sale como `"$HOME"`. Con `~`
/// no valdría, porque la terminal no lo expande entre comillas.
pub(crate) fn shareable_name() -> String {
    resolve(
        NAME,
        std::env::var_os("PATH").as_deref(),
        std::env::current_exe().ok().as_deref(),
        omabot_proto::paths::home_dir().as_deref(),
    )
}

/// `name` si está en `path`; si no, la ruta `exe`. Sin ninguna de las dos, también `name`.
fn resolve(name: &str, path: Option<&OsStr>, exe: Option<&Path>, home: Option<&Path>) -> String {
    // Una entrada relativa del PATH depende de la carpeta actual: no sirve en otra terminal.
    if crate::doctor::executable(path, name).is_some_and(|found| found.is_absolute()) {
        return name.into();
    }
    // Si el ejecutable se ha reemplazado en marcha, Linux da una ruta que ya no existe.
    let Some(exe) = exe.filter(|exe| exe.is_file()) else {
        return name.into();
    };
    // `current_exe` resuelve los enlaces y $HOME puede llevarlos: se prueban las dos formas.
    let in_home = home.and_then(|home| {
        [Some(home.to_path_buf()), home.canonicalize().ok()]
            .into_iter()
            .flatten()
            .find_map(|home| exe.strip_prefix(home).ok())
    });
    match in_home {
        Some(rest) => format!("\"$HOME\"/{}", quoted(rest)),
        None => quoted(exe),
    }
}

/// Una ruta para pegar en la terminal.
pub(crate) fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    fn resolve(path: Option<&OsStr>, exe: Option<&Path>, home: Option<&Path>) -> String {
        super::resolve(NAME, path, exe, home)
    }

    /// Un `omabot` ficticio en `dir`, con esos permisos.
    fn program(dir: &Path, mode: u32) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let file = dir.join(NAME);
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        file
    }

    /// Lo que entiende la terminal al pegar `word`.
    fn in_shell(word: &str, home: &Path) -> String {
        let out = Command::new("/bin/sh")
            .args(["-c", &format!("printf '<%s>' {word}")])
            .env("HOME", home)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn keeps_the_short_name_when_it_is_in_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = program(&tmp.path().join("otra copia"), 0o755);
        let bin = tmp.path().join("mis programas");
        program(&bin, 0o755);
        let path = std::env::join_paths([&tmp.path().join("vacía"), &bin]).unwrap();
        assert_eq!(resolve(Some(&path), Some(&exe), None), "omabot");
        assert_eq!(resolve(Some(&path), Some(&exe), Some(tmp.path())), "omabot");
    }

    #[test]
    fn shows_the_full_quoted_path_when_it_is_not_in_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        // En el PATH hay un `omabot`, pero no se puede ejecutar.
        let blocked = tmp.path().join("bin");
        program(&blocked, 0o644);
        for dir in ["normal", "con espacios", "l'app de $HOME `x`"] {
            let exe = program(&tmp.path().join(dir), 0o755);
            for path in [None, Some(OsStr::new("")), Some(blocked.as_os_str())] {
                let shown = resolve(path, Some(&exe), None);
                assert!(shown.starts_with("'/"), "{shown}");
                assert_eq!(in_shell(&shown, tmp.path()), format!("<{}>", exe.display()));
            }
        }
        let exe = program(&tmp.path().join("con espacios"), 0o755);
        assert_eq!(
            resolve(None, Some(&exe), None),
            format!("'{}'", exe.display())
        );
    }

    #[test]
    fn shared_text_hides_the_home_folder_and_still_works() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().canonicalize().unwrap().join("casa real");
        let exe = program(&real.join("mis programas"), 0o755);
        let link = tmp.path().join("enlace");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        for home in [&real, &link] {
            let shown = resolve(None, Some(&exe), Some(home));
            assert_eq!(shown, "\"$HOME\"/'mis programas/omabot'");
            assert_eq!(
                in_shell(&shown, home),
                format!("<{}/mis programas/omabot>", home.display())
            );
        }
        // Fuera de la carpeta personal, la ruta completa.
        assert_eq!(
            resolve(None, Some(&exe), Some(&tmp.path().join("otra"))),
            quoted(&exe)
        );
    }

    #[test]
    fn falls_back_to_the_short_name_without_a_usable_executable() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(resolve(None, None, None), "omabot");
        assert_eq!(
            resolve(None, Some(&tmp.path().join("omabot (deleted)")), None),
            "omabot"
        );
    }
}
