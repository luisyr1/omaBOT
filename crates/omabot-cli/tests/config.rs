use std::{fs, process::Command};

async fn profile_config_output(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_omabot"));
    command
        .args(args)
        .env_clear()
        .env("XDG_CONFIG_HOME", root)
        .kill_on_drop(true);
    tokio::time::timeout(std::time::Duration::from_secs(5), command.output())
        .await
        .expect("la CLI de prueba no terminó dentro del plazo")
        .unwrap()
}

#[tokio::test]
#[cfg(unix)]
async fn profile_show_rejects_aliases_to_known_configs_without_changing_ordinary_loading() {
    use std::os::unix::fs::symlink;

    for (link_directory, target_name) in
        [(false, "omabot"), (true, "omabot"), (false, "omabot-otro")]
    {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let ordinary = root.join("omabot");
        let profile = root.join("omabot-prueba");
        fs::create_dir(&ordinary).unwrap();
        fs::write(root.join("ajustes.toml"), "fake_delay_ms = 25").unwrap();
        symlink("../ajustes.toml", ordinary.join("config.toml")).unwrap();
        let target = root.join(target_name);
        if target != ordinary {
            fs::create_dir(&target).unwrap();
            fs::write(target.join("config.toml"), "fake_delay_ms = 18").unwrap();
        }
        if link_directory {
            symlink(&target, &profile).unwrap();
        } else {
            fs::create_dir(&profile).unwrap();
            symlink(target.join("config.toml"), profile.join("config.toml")).unwrap();
        }
        let profiled =
            profile_config_output(root, &["--profile", "prueba", "config", "show"]).await;
        assert!(!profiled.status.success());
        assert!(profiled.stdout.is_empty());
        let error = String::from_utf8_lossy(&profiled.stderr);
        assert!(error.contains("coincide con el de la instancia habitual o de otro perfil"));
        assert!(!error.contains(root.to_str().unwrap()));
        let ordinary = profile_config_output(root, &["config", "show"]).await;
        assert!(ordinary.status.success());
        assert!(String::from_utf8_lossy(&ordinary.stdout).contains("fake_delay_ms = 25 (archivo)"));
    }
}

#[tokio::test]
async fn profile_path_and_show_use_only_the_named_file() {
    let temp = tempfile::tempdir().unwrap();
    let ordinary = temp.path().join("omabot");
    let profile = temp.path().join("omabot-prueba");
    fs::create_dir(&ordinary).unwrap();
    fs::write(ordinary.join("config.toml"), "fake_delay_ms = 25").unwrap();
    let command = |sub: &'static str| {
        let root = temp.path();
        async move { profile_config_output(root, &["--profile", "prueba", "config", sub]).await }
    };
    let path = profile.join("config.toml");
    let out = command("path").await;
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim_end(),
        path.display().to_string()
    );
    let out = command("show").await;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("fake_delay_ms = 0 (valor por defecto)"));
    fs::create_dir(&profile).unwrap();
    #[cfg(unix)]
    {
        let external = temp.path().join("ajustes-externos.toml");
        fs::write(&external, "fake_delay_ms = 42").unwrap();
        std::os::unix::fs::symlink(external, path).unwrap();
    }
    #[cfg(not(unix))]
    fs::write(path, "fake_delay_ms = 42").unwrap();
    let out = command("show").await;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("fake_delay_ms = 42 (archivo)"));
}

#[test]
fn path_and_show_use_the_local_file_and_never_dump_the_environment() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("omabot");
    let path = dir.join("config.toml");
    let command = |sub: &str| {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(["config", sub])
            .env_clear()
            .env("XDG_CONFIG_HOME", temp.path())
            .env("OMABOT_REPLAY_LIMIT", "123")
            .env("OPENAI_API_KEY", "credencial-ficticia")
            .output()
            .unwrap()
    };
    let result = command("path");
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).trim_end(),
        path.display().to_string()
    );
    fs::create_dir(&dir).unwrap();
    fs::write(&path, "replay_limit = 5\npr_sync_secs = 0").unwrap();
    let result = command("show");
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "fake_delay_ms = 0 (valor por defecto)\nreplay_limit = 123 (entorno)\npr_sync_secs = 0 (archivo)\nhistory_limit = 100 (valor por defecto)\nevents_limit = 500 (valor por defecto)\n"
    );
    assert!(result.stderr.is_empty());
}

#[test]
fn show_rejects_invalid_file_without_echoing_its_value() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("omabot");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("config.toml"),
        "replay_limit = 5\npr_sync_secs = \"frase privada ficticia\"",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["config", "show"])
        .env_clear()
        .env("XDG_CONFIG_HOME", temp.path())
        .env("OMABOT_PR_SYNC_SECS", "0")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("línea 2, campo pr_sync_secs"), "{stderr}");
    assert!(!stderr.contains("frase privada ficticia"));
}
