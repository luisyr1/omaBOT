use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use omabot_proto::ownership;

pub fn isolated(root: &Path, program: impl AsRef<std::ffi::OsStr>) -> Command {
    // Sin el entorno de quien ejecuta la prueba: ninguna ruta puede ser la de su cuenta.
    let home = root.join("home");
    let mut command = Command::new(program);
    command
        .current_dir(root)
        .env_clear()
        .env("PATH", root.join("bin"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .stdin(Stdio::null());
    command
}

pub fn account(root: &Path) {
    let share = root.join("home/.local/share");
    for dir in [&share, &root.join("run")] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .unwrap();
    }
    let data = share.join("omabot");
    assert!(ownership::create_for_new_directory(&data).unwrap());
    fs::write(data.join("queue.json"), "[]").unwrap();
}

pub struct Profiles {
    _temp: tempfile::TempDir,
    pub root: PathBuf,
    pub data: PathBuf,
    pub other: PathBuf,
    pub original: Vec<u8>,
    other_marker: Vec<u8>,
}

impl Profiles {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        account(&root);
        let share = root.join("home/.local/share");
        let data = share.join("omabot");
        let marker = data.join(ownership::MARKER_FILE);
        let original = fs::read(&marker).unwrap();
        let other = share.join("omabot-otro");
        assert!(ownership::create_for_new_directory(&other).unwrap());
        let other_marker = fs::read(other.join(ownership::MARKER_FILE)).unwrap();
        fs::write(other.join("queue.json"), "[1]").unwrap();
        let keyring = share.join("keyrings");
        fs::create_dir(&keyring).unwrap();
        fs::write(keyring.join("omabot"), "compartido").unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        for (name, body) in [
            (
                "systemctl",
                r#"echo "$2" >> "$HOME/service"
[ "$1 $2 $3" = "--user show omabotd.service" ] || exit 1
echo 'LoadState=not-found
ActiveState=inactive
MainPID=0'"#,
            ),
            (
                "secret-tool",
                r#"echo llamada >> "$HOME/keyring-access"
exit 1"#,
            ),
        ] {
            let path = bin.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self {
            _temp: temp,
            root,
            data,
            other,
            original,
            other_marker,
        }
    }

    pub fn assert_kept(&self) {
        let keyring = self.root.join("home/.local/share/keyrings");
        assert_eq!(
            fs::read(self.other.join(ownership::MARKER_FILE)).unwrap(),
            self.other_marker
        );
        assert_eq!(fs::read(self.other.join("queue.json")).unwrap(), b"[1]");
        assert_eq!(fs::read(keyring.join("omabot")).unwrap(), b"compartido");
        assert!(!self.root.join("home/keyring-access").exists());
    }

    pub fn assert_untouched(&self) {
        self.assert_kept();
        assert_eq!(
            fs::read(self.data.join(ownership::MARKER_FILE)).unwrap(),
            self.original
        );
        assert_eq!(fs::read(self.data.join("queue.json")).unwrap(), b"[]");
        assert!(!self.root.join("home/.local/share/Trash").exists());
    }
}
