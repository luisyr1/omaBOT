//! El binario de pruebas ejecuta el comando con la terminal real de script(1).
#[path = "../../tests/purge/profiles.rs"]
mod profiles;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use omabot_proto::ownership;
use profiles::{Profiles, isolated};

const CHILD: &str = "OMABOT_TEST_PURGE_ROOT";

// Solo el hijo aislado puede construir el entorno de purga en pruebas.
pub(super) fn sandbox_proc(data: &Path) -> PathBuf {
    let root = std::env::current_dir().unwrap();
    assert_eq!(std::env::var_os(CHILD).unwrap(), root);
    assert_eq!(data, root.join("home/.local/share/omabot"));
    for (name, dir) in [
        ("HOME", "home"),
        ("XDG_CONFIG_HOME", "home/.config"),
        ("XDG_RUNTIME_DIR", "run"),
        ("PATH", "bin"),
    ] {
        assert_eq!(std::env::var_os(name).unwrap(), root.join(dir));
    }
    root.join("proc")
}

fn interactive(root: &Path, answer: &str) -> Output {
    let mut child = isolated(root, "/usr/bin/script")
        .env("SHELL", "/bin/sh")
        .env("CLI", std::env::current_exe().unwrap())
        .env(CHILD, root)
        .args([
            "--quiet",
            "--return",
            "--command",
            r#"exec "$CLI" --exact service::interactive::only_the_confirmed_default_profile_moves_to_trash --nocapture"#,
            "/dev/null",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{answer}").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn only_the_confirmed_default_profile_moves_to_trash() {
    if std::env::var_os(CHILD).is_some() {
        if let Err(error) = super::cmd_uninstall(&["--purge".into()]) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    let profiles = Profiles::new();
    let root = &profiles.root;
    let share = root.join("home/.local/share");
    let service = root.join("home/service");
    fs::create_dir_all(root.join("proc/7")).unwrap();
    fs::write(root.join("proc/7/comm"), "init\n").unwrap();
    fs::create_dir(root.join("proc/self")).unwrap();
    fs::write(
        root.join("proc/self/mountinfo"),
        "22 1 0:21 / / rw - ext4 /dev/x rw\n",
    )
    .unwrap();

    let out = interactive(root, "no");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("cancelado"),
        "{out:?}"
    );
    assert_eq!(fs::read_to_string(&service).unwrap(), "show\n");
    profiles.assert_untouched();

    let out = interactive(root, "desinstalar omaBOT");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(fs::read_to_string(service).unwrap(), "show\nshow\nshow\n");
    profiles.assert_kept();
    assert!(!profiles.data.exists());
    let mut files = fs::read_dir(share.join("Trash/files")).unwrap();
    let moved = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    assert_eq!(
        fs::read(moved.join(ownership::MARKER_FILE)).unwrap(),
        profiles.original
    );
    assert_eq!(fs::read(moved.join("queue.json")).unwrap(), b"[]");
}
