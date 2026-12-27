//! Desinstalación con el binario real y una cuenta ficticia. Solo la confirmación mueve datos.
#![cfg(target_os = "linux")]

#[path = "purge/profiles.rs"]
mod profiles;

use std::fs;
use std::path::Path;
use std::process::Output;

use omabot_proto::ownership;
use profiles::{Profiles, account, isolated};

fn omabot(root: &Path, args: &[&str]) -> Output {
    isolated(root, env!("CARGO_BIN_EXE_omabot"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn without_a_terminal_it_never_removes_and_the_preview_is_read_only() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    account(&root);
    let share = root.join("home/.local/share");
    let data = share.join("omabot");

    let out = omabot(&root, &["uninstall", "--purge"]);
    assert!(!out.status.success(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("solo funciona en una terminal"), "{err}");

    let out = omabot(&root, &["uninstall", "--purge", "--simular"]);
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Se movería a la papelera"), "{text}");
    assert!(text.contains("Queda fuera, y no se toca"), "{text}");
    assert!(!share.join("Trash").exists());

    let out = omabot(&root, &["uninstall"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("No se borran datos"), "{out:?}");

    assert_eq!(fs::read(data.join("queue.json")).unwrap(), b"[]");
    assert!(data.join(ownership::MARKER_FILE).exists());
    assert_eq!(fs::read_dir(root.join("run")).unwrap().count(), 0);
}

#[test]
fn preview_and_explicit_profile_leave_both_profiles_untouched() {
    let profiles = Profiles::new();
    let root = &profiles.root;
    let service = root.join("home/service");
    let out = omabot(root, &["uninstall", "--purge", "--simular"]);
    assert!(out.status.success(), "{out:?}");
    let plan = String::from_utf8_lossy(&out.stdout);
    assert!(plan.contains(&format!("{:?}", profiles.data)), "{plan}");
    assert!(!plan.contains(&format!("{:?}", profiles.other)), "{plan}");
    assert!(plan.contains("Credenciales del llavero"), "{plan}");
    assert!(plan.contains("Los datos de otros perfiles"), "{plan}");
    assert!(!service.exists());
    profiles.assert_untouched();

    let out = omabot(root, &["--profile", "otro", "uninstall", "--purge"]);
    assert!(!out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("perfil por defecto"));
    assert!(!service.exists());
    profiles.assert_untouched();
}
