//! Pruebas del binario sin red, servicio ni configuración de la persona.
use serde_json::Value;
use std::process::Command;

fn cli(args: &[&str], config: &str) -> Value {
    let home = tempfile::tempdir().unwrap();
    let result = invoke(home.path(), args, config);
    if args == ["--comprobar"] {
        assert!(!home.path().join("state").exists());
    }
    result
}

fn invoke(home: &std::path::Path, args: &[&str], config: &str) -> Value {
    invoke_profile(home, &[], args, config)
}

fn invoke_profile(home: &std::path::Path, profile: &[&str], args: &[&str], config: &str) -> Value {
    let dir = home.join("omabot");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.toml"), config).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        // Una ruta relativa se rechaza antes de ejecutar Git.
        .env("XDG_CACHE_HOME", "invalid")
        .current_dir(home)
        .args(profile)
        .arg("actualizar")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    assert!(!stdout.contains("private-marker"));
    let result: Value = serde_json::from_str(&stdout).unwrap();
    let success = matches!(
        result["status"].as_str(),
        Some("cancel_requested" | "installed" | "up_to_date")
    );
    assert_eq!(output.status.code(), Some(i32::from(!success)));
    assert_eq!(result["schema"], 1);
    assert_eq!(result["type"], "result");
    assert_eq!(result["can_install"], false);
    assert!(!result["message"].as_str().unwrap().is_empty());
    result
}

#[test]
fn check_errors_are_structured_and_redacted() {
    let bad = "[updates]\nchannel='private-marker'";
    assert_eq!(cli(&["--comprobar"], bad)["status"], "config_error");
    let valid = "[updates]\nurl='https://example.invalid/repo.git'";
    assert_eq!(cli(&["--json", "--comprobar"], valid)["status"], "usage");
    assert_eq!(cli(&["--comprobar"], valid)["status"], "source_error");
}

#[test]
fn no_implicit_consent_or_installation() {
    assert_eq!(cli(&[], "")["status"], "consent_required");
    assert_eq!(cli(&["--si"], "")["status"], "consent_required");
    assert_eq!(cli(&["--comprobar", "--si"], "")["status"], "usage");
}

#[test]
fn cancel_only_consumes_the_active_marker_once() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| invoke(home.path(), args, "[updates]\nchannel='private-marker'");
    let dir = home.path().join("state/omabot/updates");
    std::fs::create_dir_all(&dir).unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let record = serde_json::json!({"operation_id": id, "status": "interrupted"});
    std::fs::write(dir.join("result.json"), record.to_string()).unwrap();
    let lock = std::fs::File::create_new(dir.join("update.lock")).unwrap();
    lock.try_lock().unwrap();
    let marker = dir.join(format!("{id}.waiting"));
    std::fs::File::create_new(&marker).unwrap();
    assert_eq!(run(&["--comprobar"])["status"], "config_error");
    assert!(marker.exists());
    let result = run(&["--cancelar", id]);
    assert_eq!(result["operation_id"], id);
    assert_eq!(result["status"], "cancel_requested");
    assert!(!marker.exists());
    assert_eq!(run(&["--cancelar", id])["status"], "not_waiting");
    lock.unlock().unwrap();
    assert_eq!(run(&["--resultado", id])["status"], "interrupted");
}

#[test]
fn recovery_scopes_the_same_uuid_to_each_profile() {
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let other = "00000000-0000-4000-8000-000000000002";
    let recover = |profile: &str, uuid: &str| {
        invoke_profile(
            home.path(),
            &["--profile", profile],
            &["--resultado", uuid],
            "[updates]\nchannel='private-marker'",
        )
    };
    for (profile, status) in [("a", "installed"), ("c", "cancelled")] {
        let dir = home.path().join(format!("state/omabot-{profile}/updates"));
        std::fs::create_dir_all(&dir).unwrap();
        let record = serde_json::json!({"operation_id": id, "status": status});
        std::fs::write(dir.join("result.json"), record.to_string()).unwrap();
    }
    for (profile, status) in [("a", "installed"), ("c", "cancelled")] {
        assert_eq!(recover(profile, other)["status"], "no_result");
        let result = recover(profile, id);
        assert_eq!(result["operation_id"], id);
        assert_eq!(result["status"], status);
    }
}

#[test]
fn recovers_only_the_requested_operation_without_config_or_network() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| invoke(home.path(), args, "[updates]\nchannel='private-marker'");
    assert_eq!(run(&["--resultado"])["status"], "no_result");
    let result = invoke(
        home.path(),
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
        "[updates]\nurl='https://example.invalid/repo.git'",
    );
    assert_eq!(result["status"], "source_error");
    let id = result["operation_id"].as_str().unwrap();
    assert_eq!(run(&["--resultado", id]), result);
    assert_eq!(run(&["--cancelar", id])["status"], "no_result");
    let other = "00000000-0000-4000-8000-000000000001";
    assert_eq!(run(&["--resultado", other])["status"], "no_result");
    assert_eq!(run(&["--resultado", "../invalid"])["status"], "usage");
    assert_eq!(run(&["--resultado"]), result);
    let path = home.path().join("state/omabot/updates/result.json");
    let lock = std::fs::File::open(path.with_file_name("update.lock")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(run(&["--resultado"])["status"], "busy");
    drop(lock);
    assert_eq!(run(&["--resultado"]), result);
    let write = |status| {
        let data = serde_json::json!({"operation_id": id, "status": status});
        std::fs::write(&path, data.to_string()).unwrap();
    };
    write("interrupted");
    assert_eq!(run(&["--resultado"])["status"], "interrupted");
    write("private-marker");
    assert_eq!(run(&["--resultado"])["status"], "state_error");
}

#[cfg(unix)]
#[test]
fn rejects_redirected_state() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("state/omabot");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(home.path(), dir.join("updates")).unwrap();
    assert_eq!(
        invoke(home.path(), &["--resultado"], "")["status"],
        "state_error"
    );
    assert!(!home.path().join("update.lock").exists());
}

#[cfg(unix)]
#[test]
fn rejects_hard_linked_result_and_lock_between_profiles() {
    use std::fs;
    let home = tempfile::tempdir().unwrap();
    let a = home.path().join("state/omabot-a/updates");
    let c = home.path().join("state/omabot-c/updates");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&c).unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let saved = serde_json::json!({"operation_id": id, "status": "interrupted"}).to_string();
    fs::write(a.join("result.json"), &saved).unwrap();
    fs::hard_link(a.join("result.json"), c.join("result.json")).unwrap();
    let run = |args: &[&str]| invoke_profile(home.path(), &["--profile", "c"], args, "");
    assert_eq!(run(&["--resultado"])["status"], "state_error");
    assert_eq!(run(&["--cancelar", id])["status"], "state_error");

    fs::remove_file(c.join("result.json")).unwrap();
    fs::write(c.join("result.json"), &saved).unwrap();
    fs::remove_file(c.join("update.lock")).unwrap();
    let lock = fs::File::create_new(a.join("update.lock")).unwrap();
    fs::hard_link(a.join("update.lock"), c.join("update.lock")).unwrap();
    assert_eq!(run(&["--resultado"])["status"], "state_error");
    lock.try_lock().unwrap();
    assert_eq!(run(&["--resultado"])["status"], "state_error");
    assert_eq!(run(&["--cancelar", id])["status"], "state_error");
}

#[cfg(unix)]
#[test]
fn redirected_profile_cannot_read_overwrite_or_cancel_another_profile() {
    use std::fs;
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("state");
    let dir = state.join("omabot-a/updates");
    fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink("omabot-a", state.join("omabot-c")).unwrap();
    let id = "00000000-0000-4000-8000-000000000001";
    let result = dir.join("result.json");
    let saved = serde_json::json!({"operation_id": id, "status": "interrupted"}).to_string();
    fs::write(&result, &saved).unwrap();
    let run = |args: &[&str]| invoke_profile(home.path(), &["--profile", "c"], args, "");
    assert_eq!(run(&["--resultado", id])["status"], "state_error");
    assert!(!dir.join("update.lock").exists());
    let confirm = [
        "--si",
        "--canal",
        "development",
        "--url",
        "https://example.invalid/repo.git",
        "--rama",
        "main",
        "--sha",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ];
    assert_eq!(run(&confirm)["status"], "state_error");
    assert_eq!(fs::read_to_string(&result).unwrap(), saved);
    let lock = fs::File::create_new(dir.join("update.lock")).unwrap();
    lock.try_lock().unwrap();
    let marker = dir.join(format!("{id}.waiting"));
    fs::File::create_new(&marker).unwrap();
    assert_eq!(run(&["--cancelar", id])["status"], "state_error");
    assert!(marker.is_file());
    assert_eq!(fs::read_to_string(result).unwrap(), saved);
}
