//! La pantalla de la persona, para abrir en ella la ventana de una cesión (#1607). De dónde sale
//! cuando omabotd es un servicio lo sabe [`crate::service_view`]; aquí se comprueba que sirve.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Idioma con el que Chromium escribe sus menús y avisos.
const LANGUAGE: [&str; 4] = ["LANG", "LANGUAGE", "LC_ALL", "LC_MESSAGES"];
pub(super) const NO_SCREEN: &str = "no encuentro una sesión de escritorio abierta en este equipo";

pub(super) type Environment = Vec<(&'static str, OsString)>;

/// Variables para Chromium visible, o [`NO_SCREEN`]. Se leen en cada ventana: el escritorio puede
/// haberse abierto o reiniciado después que omabotd.
pub(super) async fn environment() -> Result<Environment, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let published = crate::service_view::graphical_environment().await;
    let mut screen = usable(published, runtime.as_deref()).ok_or(NO_SCREEN)?;
    for key in LANGUAGE.into_iter().chain(["XDG_RUNTIME_DIR"]) {
        if let Some(value) = std::env::var_os(key) {
            screen.push((key, value));
        }
    }
    let has = |name: &str| screen.iter().any(|(key, _)| *key == name);
    let (wayland, authority) = (has("WAYLAND_DISPLAY"), has("XAUTHORITY"));
    if wayland {
        screen.push(("XDG_SESSION_TYPE", "wayland".into()));
    }
    if !authority && let Some(home) = std::env::var_os("HOME") {
        screen.push(("XAUTHORITY", Path::new(&home).join(".Xauthority").into()));
    }
    Ok(screen)
}

/// Quita un Wayland cuyo socket ya no está. Sin él ni X11 no hay dónde pintar.
fn usable(mut screen: Environment, runtime: Option<&Path>) -> Option<Environment> {
    // Una ruta absoluta sustituye a la del directorio.
    screen.retain(|(key, value)| {
        *key != "WAYLAND_DISPLAY" || runtime.unwrap_or(Path::new("/")).join(value).exists()
    });
    screen
        .iter()
        .any(|(key, _)| *key != "XAUTHORITY")
        .then_some(screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_wayland_or_a_lone_x11_key_is_not_a_screen() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Some(dir.path());
        let wayland = || vec![("WAYLAND_DISPLAY", "wayland-1".into())];
        assert!(usable(vec![], runtime).is_none());
        assert!(usable(wayland(), runtime).is_none());
        std::fs::write(dir.path().join("wayland-1"), "").unwrap();
        assert_eq!(usable(wayland(), runtime), Some(wayland()));
        let key = || ("XAUTHORITY", "/run/ejemplo".into());
        assert!(usable(vec![key()], runtime).is_none());
        let x11 = || vec![("DISPLAY", ":0".into()), key()];
        assert_eq!(usable(x11(), None), Some(x11()));
    }
}
