//! En Linux, Tauri usa el directorio de datos locales para las dos webviews.
//! Solo el socket diario conserva el perfil histórico, sin mover sus datos.

use std::path::Path;

use omabot_proto::paths::{SOCKET_FILE, default_runtime_dir};
use tauri::utils::config::{AppDirectoriesOverride, AppDirectoryOverrides, Config};

pub(super) fn configure(config: &mut Config, socket: &Path) {
    configure_for(config, socket, &default_runtime_dir().join(SOCKET_FILE));
}

fn configure_for(config: &mut Config, socket: &Path, daily: &Path) {
    if socket != daily {
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                local_data: Some(format!("$LOCALDATA/{}.dev", config.identifier).into()),
                ..Default::default()
            }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const DAILY: &str = "/run/example/omabot/omabotd.sock";
    const DEV: &str = "/workspace/data/dev/run/omabotd.sock";

    fn profile(root: &Path, socket: &str) -> std::path::PathBuf {
        let mut config: Config = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        configure_for(&mut config, Path::new(socket), Path::new(DAILY));
        match config.app.app_directories_override {
            None => root.join(config.identifier),
            Some(AppDirectoriesOverride::Directories(dirs)) => {
                root.join(dirs.local_data.unwrap().strip_prefix("$LOCALDATA").unwrap())
            }
            _ => panic!("solo debe cambiar el directorio de datos locales"),
        }
    }

    #[test]
    fn daily_and_dev_keep_independent_preferences_across_restarts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let historical = root.join("dev.omabot.desktop");
        fs::create_dir(&historical).unwrap();
        fs::write(historical.join("skin"), "original").unwrap();

        let skin = |socket| profile(root, socket).join("skin");
        assert_eq!(fs::read_to_string(skin(DAILY)).unwrap(), "original");
        assert!(!skin(DEV).exists());
        fs::create_dir(profile(root, DEV)).unwrap();
        fs::write(skin(DEV), "development").unwrap();
        assert_eq!(fs::read_to_string(skin(DAILY)).unwrap(), "original");

        fs::write(skin(DAILY), "daily").unwrap();
        assert_eq!(fs::read_to_string(skin(DEV)).unwrap(), "development");
        assert_eq!(fs::read_to_string(skin(DAILY)).unwrap(), "daily");
    }

    #[test]
    fn unknown_socket_with_same_filename_cannot_use_daily_preferences() {
        let root = Path::new("/example");
        let unknown = "/other/omabot/omabotd.sock";
        assert_ne!(profile(root, unknown), profile(root, DAILY));
    }
}
