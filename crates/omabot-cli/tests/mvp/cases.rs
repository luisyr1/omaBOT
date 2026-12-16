use super::{Fixture, code, jsonl};
use rusqlite::functions::FunctionFlags;

pub(super) async fn case_mvp_bots() {
    let f = Fixture::new();
    let create = f
        .output(&[
            "bots",
            "create",
            "--name",
            "Lumi",
            "--engine",
            "fake",
            "--role",
            "developer",
        ])
        .await;
    code(&create, 0);
    let bots = f.bots().await;
    let bot = bots.iter().find(|bot| bot.name == "Lumi").unwrap();
    assert_eq!(bot.engine, "fake");
    assert_eq!(bot.template.as_deref(), Some("developer"));
    assert!(!bot.is_front);
    assert!(bot.capabilities.is_empty());
    let instructions = f
        .dir
        .path()
        .join("data/bots")
        .join(bot.id.to_string())
        .join("AGENTS.md");
    assert!(std::fs::read_to_string(instructions).is_ok_and(|s| !s.trim().is_empty()));
    assert!(String::from_utf8_lossy(&f.output(&["bots"]).await.stdout).contains("Lumi"));

    let invalid = f
        .output(&["bots", "create", "--name", "Otro", "--engine", "no-existe"])
        .await;
    code(&invalid, 1);
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("motor desconocido"));
    assert_eq!(f.bots().await.len(), bots.len());
}

pub(super) async fn case_mvp_tasks() {
    let f = Fixture::new();
    let db = rusqlite::Connection::open(f.dir.path().join("data/omabot.sqlite")).unwrap();
    db.create_scalar_function("omabot_index_text", 1, FunctionFlags::SQLITE_UTF8, |ctx| {
        ctx.get::<String>(0)
    })
    .unwrap();
    let id = "0190a000-0000-7000-8000-000000000001";
    db.execute(
        "INSERT INTO tasks (id, title, state, created_at_ms, updated_at_ms)
         VALUES (?1, 'Verificar CLI', 'pending', 0, 0)",
        [id],
    )
    .unwrap();
    drop(db);

    let tasks = f.output(&["tasks", "--json"]).await;
    code(&tasks, 0);
    let tasks = jsonl(&tasks.stdout);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], id);
    assert_eq!(tasks[0]["title"], "Verificar CLI");

    let status = f.output(&["status"]).await;
    code(&status, 0);
    assert!(String::from_utf8_lossy(&status.stdout).contains("motor por defecto: fake"));

    // No usa una forja ni autoriza nada: el daemon debe rechazar una tarea sin PR.
    let merge = f.output(&["merge", id, "--json"]).await;
    code(&merge, 1);
    assert!(
        String::from_utf8_lossy(&merge.stderr).contains("PR"),
        "{merge:?}"
    );
}

/// Lee el log que escribe el propio daemon. Instala el suscriptor global, así que solo
/// vale en el proceso hijo supervisado, con `XDG_STATE_HOME` temporal.
#[cfg(target_os = "linux")]
pub(super) async fn case_mvp_logs() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    omabotd::logging::init();
    let f = Fixture::new();

    // Sin archivos, `logs` recurre a journalctl, y las carpetas temporales no aíslan
    // journald: la CLI solo encuentra este, que falla y deja constancia de la llamada.
    let bin = f.dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let journalctl = bin.join("journalctl");
    std::fs::write(&journalctl, "#!/bin/sh\n: > \"$0.llamado\"\nexit 1\n").unwrap();
    std::fs::set_permissions(&journalctl, std::fs::Permissions::from_mode(0o700)).unwrap();
    let called = bin.join("journalctl.llamado");
    let logs = async |args: &[&str]| {
        tokio::time::timeout(super::LIMIT, f.cli(args).env("PATH", &bin).output())
            .await
            .unwrap()
            .unwrap()
    };

    let create = f
        .output(&["bots", "create", "--name", "RegistroCi", "--engine", "fake"])
        .await;
    code(&create, 0);
    // Que el bot exista no garantiza que su línea ya se vea: se espera con `--file`, que
    // nunca usa journald.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let out = logs(&["logs", "--file"]).await;
        if out.status.success() && String::from_utf8_lossy(&out.stdout).contains("RegistroCi") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "el log no muestra el bot: {out:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let auto = logs(&["logs", "-n", "100"]).await;
    assert!(!called.exists(), "`logs` recurrió a journalctl: {auto:?}");
    code(&auto, 0);
    assert!(
        String::from_utf8_lossy(&auto.stdout).contains("RegistroCi"),
        "{auto:?}"
    );
    let last = logs(&["logs", "--file", "-n", "1"]).await;
    code(&last, 0);
    assert_eq!(String::from_utf8_lossy(&last.stdout).lines().count(), 1);
    assert!(!called.exists(), "`logs --file` recurrió a journalctl");

    // Control: el journalctl ficticio es el que la CLI encuentra.
    let journal = logs(&["logs", "--journal"]).await;
    code(&journal, 1);
    assert!(called.exists(), "no se usó el journalctl ficticio");
}

#[tokio::test]
#[ignore = "requiere el binario omabotd y mide latencia sin umbral dependiente de la máquina"]
async fn mvp_daemon_logs_and_status_benchmark() {
    use std::process::{Output, Stdio};
    use std::time::{Duration, Instant};
    use tokio::process::Command;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let socket = root.join("daemon.sock");
    fn isolate<'a>(cmd: &'a mut Command, root: &std::path::Path) -> &'a mut Command {
        cmd.env_clear()
            .env("HOME", root)
            .env("XDG_RUNTIME_DIR", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("OMABOT_DATA_DIR", root.join("data"))
            .env("OMABOT_SOCKET", root.join("daemon.sock"))
            .env("OMABOT_ENGINE", "fake")
    }
    let binary = std::env::var_os("OMABOT_MVP_DAEMON").expect("indica el binario omabotd");
    let mut daemon = isolate(&mut Command::new(binary), root)
        .kill_on_drop(true)
        .env("OMABOT_SECRETS", "memory")
        .env("OMABOT_BRIEF", "off")
        .env("OMABOT_WELCOME", "off")
        .env("OMABOT_LOG_SINK", "file")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() {
        assert!(daemon.try_wait().unwrap().is_none(), "el daemon salió");
        assert!(Instant::now() < deadline, "el daemon no abrió el socket");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    async fn output(root: &std::path::Path, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_omabot"));
        isolate(&mut cmd, root).args(args).kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(5), cmd.output())
            .await
            .unwrap_or_else(|_| panic!("se agotó el plazo de omabot {args:?}"))
            .unwrap()
    }
    let warmup = output(root, &["status"]).await;
    code(&warmup, 0);
    assert!(String::from_utf8_lossy(&warmup.stdout).contains("motor por defecto: fake"));
    let created = output(
        root,
        &[
            "bots",
            "create",
            "--name",
            "RegistroMvp",
            "--engine",
            "fake",
        ],
    )
    .await;
    code(&created, 0);
    let logs = output(root, &["logs", "--file", "-n", "100"]).await;
    code(&logs, 0);
    assert!(String::from_utf8_lossy(&logs.stdout).contains("RegistroMvp"));

    let mut samples = Vec::with_capacity(100);
    for _ in 0..100 {
        let start = Instant::now();
        let status = output(root, &["status"]).await;
        samples.push(start.elapsed());
        code(&status, 0);
    }
    samples.sort_unstable();
    println!(
        "omabot status (100 ejecuciones, daemon fake): p50={:?}, p95={:?}",
        samples[49], samples[94]
    );
    daemon.kill().await.unwrap();
}
