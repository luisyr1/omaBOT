//! Recuperación de #799 desde el binario, sin red ni instalación.
#![cfg(unix)]

use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;

fn run(root: &Path, profile: &str, args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .env_clear()
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", root)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("XDG_STATE_HOME", root.join("state"))
        // La fuente rechaza la ruta relativa antes de ejecutar Git.
        .env("XDG_CACHE_HOME", "relative")
        .args(["--profile", profile, "actualizar"])
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    let result: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(result["schema"], 1);
    assert_eq!(result["type"], "result");
    assert_eq!(result["can_install"], false);
    assert!(!result["message"].as_str().unwrap().is_empty());
    assert!(!root.join(".local/bin").exists());
    result
}

fn recover(root: &Path, profile: &str, id: Option<&str>, code: i32) -> Value {
    let path = root.join(format!("state/omabot-{profile}/updates/result.json"));
    // Detecta también una sustitución atómica por otro registro idéntico.
    let snapshot = || {
        path.try_exists()
            .unwrap()
            .then(|| (fs::metadata(&path).unwrap().ino(), fs::read(&path).unwrap()))
    };
    let before = snapshot();
    let mut args = vec!["--resultado"];
    args.extend(id);
    let result = run(root, profile, &args, code);
    assert_eq!(snapshot(), before);
    result
}

fn wait_until_lock_available(path: &Path) {
    use std::fs::OpenOptions;
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let probe = OpenOptions::new().write(true).open(path).unwrap();
        match probe.try_lock() {
            Ok(()) => {
                probe.unlock().unwrap();
                return;
            }
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("no se pudo comprobar el flock: {error}"),
        }
        assert!(
            Instant::now() < deadline,
            "el flock siguió ocupado tras 5 segundos"
        );
    }
}

#[test]
fn recovers_original_failures_only_in_their_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let confirm = |profile: &str, config: &str| {
        let dir = root.join(format!("omabot-{profile}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.toml"), config).unwrap();
        run(
            root,
            profile,
            &[
                "--si",
                "--canal",
                "development",
                "--url",
                "https://example.invalid/repo.git",
                "--rama",
                "main",
                "--sha",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ],
            1,
        )
    };
    let a = confirm("a", "[updates]\nurl='https://example.invalid/repo.git'");
    let b = confirm("b", "[updates]\nchannel='invalid'");
    assert_eq!(a["status"], "source_error");
    assert_eq!(b["status"], "config_error");
    assert_ne!(a["operation_id"], b["operation_id"]);
    for (profile, other, original) in [("a", "b", a), ("b", "a", b)] {
        let id = original["operation_id"].as_str().unwrap();
        let missing = recover(root, other, Some(id), 1);
        assert_eq!(missing["status"], "no_result");
        assert!(missing.get("operation_id").is_none());
        assert_eq!(recover(root, profile, Some(id), 1), original);
        assert_eq!(recover(root, profile, None, 1), original);
    }
}

#[test]
fn locked_operation_is_busy_until_the_interrupted_record_can_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = "00000000-0000-4000-8000-000000000001";
    let save = |profile: &str, status: &str| {
        let dir = root.join(format!("state/omabot-{profile}/updates"));
        fs::create_dir_all(&dir).unwrap();
        let record = json!({"operation_id": id, "status": status});
        fs::write(dir.join("result.json"), record.to_string()).unwrap();
    };
    // Incluso con el mismo UUID, el registro y el bloqueo pertenecen al perfil.
    save("a", "interrupted");
    save("b", "installed");
    let lock = fs::File::create_new(root.join("state/omabot-a/updates/update.lock")).unwrap();
    lock.lock().unwrap();
    let busy = recover(root, "a", Some(id), 1);
    assert_eq!(busy["status"], "busy");
    assert!(busy.get("operation_id").is_none());
    let installed = recover(root, "b", Some(id), 0);
    assert_eq!(installed["status"], "installed");
    assert_eq!(installed["operation_id"], id);
    assert_eq!(recover(root, "b", None, 0), installed);
    // Libera el cerrojo antes de comprobar que ya se puede leer el registro.
    // El cierre del descriptor también lo libera, pero hacerlo explícito evita
    // depender del momento en que el SO procese ese cierre respecto al hijo.
    lock.unlock().unwrap();
    drop(lock);
    wait_until_lock_available(&root.join("state/omabot-a/updates/update.lock"));

    for (status, code) in [
        ("interrupted", 1),
        ("cancelled", 1),
        ("install_error", 1),
        ("up_to_date", 0),
    ] {
        if status != "interrupted" {
            save("a", status);
        }
        let result = recover(root, "a", Some(id), code);
        assert_eq!(result["operation_id"], id);
        assert_eq!(result["status"], status);
        assert_eq!(recover(root, "a", None, code), result);
    }
}
