use omabot_proto::{Author, Event, Message, Reply, Request};
use std::{
    fs,
    io::{Read, Seek},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};
use support::Client;
use tokio::process::Command;

mod support;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(fixture.0.path().join("config/omabot")).unwrap();
        fixture
    }

    fn file(&self) -> PathBuf {
        self.0.path().join("config/omabot/config.toml")
    }

    fn rejects(&self, env: &[(&str, &str)], detail: &str) -> String {
        self.rejects_with(
            |command| {
                command.envs(env.iter().copied());
            },
            detail,
        )
    }

    fn rejects_with(&self, configure: impl FnOnce(&mut Command), detail: &str) -> String {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(self.rejects_async(configure, detail))
    }

    async fn rejects_async(&self, configure: impl FnOnce(&mut Command), detail: &str) -> String {
        let root = self.0.path();
        let data = root.join("data");
        let socket = root.join("daemon.sock");
        let mut command = Command::new(env!("CARGO_BIN_EXE_omabotd"));
        command
            .current_dir(root)
            .env_clear()
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("OMABOT_DATA_DIR", &data)
            .env("OMABOT_SOCKET", &socket)
            .env("OMABOT_ENGINE", "fake")
            .kill_on_drop(true);
        configure(&mut command);
        let mut stderr = tempfile::tempfile().unwrap();
        let mut child = command
            .stderr(Stdio::from(stderr.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let status = match tokio::time::timeout(Duration::from_secs(10), child.wait()).await {
            Ok(status) => status.unwrap(),
            Err(_) => {
                let reaped = matches!(
                    tokio::time::timeout(Duration::from_secs(1), child.kill()).await,
                    Ok(Ok(()))
                );
                panic!(
                    "el daemon no rechazó la configuración dentro del plazo (salida recogida: {reaped})"
                );
            }
        };
        assert!(!status.success());
        stderr.rewind().unwrap();
        let mut bytes = Vec::new();
        stderr.take(8192).read_to_end(&mut bytes).unwrap();
        let stderr = String::from_utf8_lossy(&bytes);
        assert!(
            stderr.contains(detail),
            "el daemon no dio el diagnóstico esperado: {detail}"
        );
        assert!(!data.exists());
        assert!(!socket.exists());
        assert!(!socket.with_extension("sock.lock").exists());
        stderr.into_owned()
    }
}

#[test]
#[cfg(unix)]
fn profile_rejects_a_config_file_or_directory_link_before_starting() {
    use std::os::unix::fs::symlink;

    for link_directory in [false, true] {
        let fixture = Fixture::new();
        let root = fixture.0.path();
        let ordinary = fixture.file();
        fs::write(&ordinary, "fake_delay_ms = 25").unwrap();
        let profile = root.join("config/omabot-prueba");
        if link_directory {
            symlink(ordinary.parent().unwrap(), &profile).unwrap();
        } else {
            fs::create_dir(&profile).unwrap();
            symlink(&ordinary, profile.join("config.toml")).unwrap();
        }
        let error = fixture.rejects_with(
            |command| {
                command
                    .args(["--profile", "prueba"])
                    .env("HOME", root)
                    .env("XDG_DATA_HOME", root.join("datos-xdg"))
                    .env("XDG_RUNTIME_DIR", root.join("run"))
                    .env("XDG_STATE_HOME", root.join("state"))
                    .env("OMABOT_LOG_SINK", "file")
                    .env("OMABOT_SECRETS", "memory");
            },
            "coincide con el de la instancia habitual o de otro perfil",
        );
        assert!(!error.contains(root.to_str().unwrap()));
        for path in ["datos-xdg", "run", "state"] {
            assert!(!root.join(path).exists(), "no se debe crear {path}");
        }
    }
}

#[test]
fn profile_file_cannot_override_data_or_socket_routes() {
    let fixture = Fixture::new();
    let root = fixture.0.path();
    let profile = root.join("config/omabot-prueba");
    fs::create_dir(&profile).unwrap();
    for key in ["data_dir", "socket", "socket_path"] {
        fs::write(
            profile.join("config.toml"),
            format!("{key} = 'valor ficticio'"),
        )
        .unwrap();
        fixture.rejects_with(
            |command| {
                command
                    .args(["--profile", "prueba"])
                    .env("HOME", root)
                    .env("XDG_DATA_HOME", root.join("datos-xdg"))
                    .env("XDG_RUNTIME_DIR", root.join("run"))
                    .env("XDG_STATE_HOME", root.join("state"));
            },
            "campo no admitido",
        );
        for path in ["datos-xdg", "run", "state"] {
            assert!(!root.join(path).exists(), "no se debe crear {path}");
        }
    }
}

#[test]
fn checkpoint_environment_error_does_not_log_non_utf8_bytes() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    let fixture = Fixture::new();
    let marker = "marca ficticia de checkpoints";
    let mut bytes = marker.as_bytes().to_vec();
    bytes.push(0xff);
    let stderr = fixture.rejects_with(
        |command| {
            command.env("OMABOT_CHECKPOINT_MAX_BYTES", OsString::from_vec(bytes));
        },
        "OMABOT_CHECKPOINT_MAX_BYTES: se espera texto UTF-8",
    );
    assert!(!stderr.contains(marker));
}

#[test]
fn invalid_file_stops_before_creating_data_or_socket() {
    let fixture = Fixture::new();
    fs::write(
        fixture.file(),
        "fake_delay_ms = 0\nreplay_limit = \"secreto-ficticio\"\n",
    )
    .unwrap();
    let stderr = fixture.rejects(
        &[("OMABOT_REPLAY_LIMIT", "123")],
        "línea 2, campo replay_limit",
    );
    assert!(!stderr.contains("secreto-ficticio"));
}

#[test]
fn environment_validation_does_not_log_values() {
    let fixture = Fixture::new();
    for (variable, value, forbidden) in [
        (
            "OMABOT_ENGINE",
            "frase de prueba privada",
            "frase de prueba privada",
        ),
        (
            "OMABOT_MAX_LINE_BYTES",
            "https://usuario-ficticio:frase-privada@example.invalid",
            "frase-privada",
        ),
        (
            "OMABOT_KEEP_AWAKE",
            "nota ficticia privada",
            "nota ficticia privada",
        ),
    ] {
        let stderr = fixture.rejects(&[(variable, value)], variable);
        assert!(!stderr.contains(forbidden));
    }
}

#[test]
fn excessive_pr_sync_stops_startup_from_either_source() {
    let fixture = Fixture::new();
    fixture.rejects(
        &[("OMABOT_PR_SYNC_SECS", "9223372036854775807")],
        "OMABOT_PR_SYNC_SECS: se espera un entero entre 0 y",
    );
    fs::write(fixture.file(), "pr_sync_secs = 9223372036854775807").unwrap();
    fixture.rejects(
        &[("OMABOT_PR_SYNC_SECS", "0")],
        "línea 1, campo pr_sync_secs",
    );
}

#[test]
fn rejects_unreadable_content_and_fifo_without_blocking() {
    let fixture = Fixture::new();
    fs::write(fixture.file(), [0xff]).unwrap();
    fixture.rejects(&[], "No se pudo leer config.toml");
    fs::remove_file(fixture.file()).unwrap();
    // `mkfifo(1)` existe en Linux y macOS; `mkfifoat` de rustix, solo en Linux.
    assert!(
        std::process::Command::new("mkfifo")
            .args(["-m", "400"])
            .arg(fixture.file())
            .status()
            .unwrap()
            .success()
    );
    fixture.rejects(&[], "se espera un archivo regular");
}

async fn wait_for_log(path: &std::path::Path, needle: &str, count: usize) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let log = fs::read_to_string(path).unwrap_or_default();
            if log.matches(needle).count() >= count {
                return log;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no apareció el aviso {needle}"))
}

async fn limits(client: &mut Client, history: usize, events: usize) {
    let reply = client
        .request(Request::ListMessages {
            channel: "recarga".into(),
            limit: None,
        })
        .await;
    assert!(matches!(reply, Reply::Messages { messages, .. } if messages.len() == history));
    let reply = client
        .request(Request::EventsAfter {
            seq: 0,
            limit: None,
        })
        .await;
    assert!(matches!(reply, Reply::Events { events: batch, .. } if batch.len() == events));
}

async fn replay_requires_resync(config: &omabotd::Config) -> bool {
    let mut client = Client::connect(config).await;
    match client
        .request(Request::Subscribe { after_seq: Some(0) })
        .await
    {
        Reply::Subscribed {
            resync_required, ..
        } => resync_required,
        other => panic!("se esperaba una suscripción: {other:?}"),
    }
}

#[tokio::test]
async fn sighup_reloads_atomically_from_the_current_file() {
    check_reload(false).await;
}

#[tokio::test]
async fn sighup_reloads_the_startup_profile_without_falling_back() {
    check_reload(true).await;
}

async fn check_reload(profile: bool) {
    let fixture = Fixture::new();
    let root = fixture.0.path();
    let namespace = if profile { "omabot-prueba" } else { "omabot" };
    let data = root.join("data").join(namespace);
    let socket = root.join("run").join(namespace).join("omabotd.sock");
    let log = root.join("daemon.log");
    let file = root.join("config").join(namespace).join("config.toml");
    if profile {
        fs::create_dir(file.parent().unwrap()).unwrap();
        fs::write(fixture.file(), "history_limit = 2\nreplay_limit = 0\n").unwrap();
    }
    let initial = "history_limit = 1\nevents_limit = 3\nfake_delay_ms = 9\nreplay_limit = 0\n";
    fs::write(&file, initial).unwrap();
    {
        let store = omabot_store::Store::open(&data).unwrap();
        let channel = store.create_channel("recarga").unwrap();
        for text in ["uno", "dos", "tres"] {
            let message = Message {
                id: uuid::Uuid::now_v7(),
                channel_id: channel.id,
                author: Author::Human,
                text: text.into(),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: omabot_proto::now_ms(),
                attachments: vec![],
            };
            store.insert_message(&message).unwrap();
            store
                .append_event(&Event::MessageCreated { message })
                .unwrap();
        }
    }
    let bad_variables = [
        "OMABOT_COORDINATOR_APPROVES",
        "OMABOT_WORKTREE_KEEP_DAYS",
        "OMABOT_DISPATCH_MAX_ATTEMPTS",
        "OMABOT_DISK_CHECK_MINUTES",
        "OMABOT_LOOP_LIMIT",
    ];
    let marker = "valor privado ficticio";
    let mut command = Command::new(env!("CARGO_BIN_EXE_omabotd"));
    if profile {
        command.args(["--profile", "prueba"]);
    }
    let mut child = command
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("OMABOT_ENGINE", "fake")
        .env("OMABOT_SECRETS", "memory")
        .env("OMABOT_PR_SYNC_SECS", "0")
        .env("OMABOT_EVENTS_LIMIT", "1")
        .env("OMABOT_LOG_SINK", "stderr")
        .env("RUST_LOG", "info")
        .envs(bad_variables.into_iter().map(|name| (name, marker)))
        .kill_on_drop(true)
        .stderr(fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let signal = || {
        assert!(
            std::process::Command::new("kill")
                .args(["-HUP", &child.id().unwrap().to_string()])
                .status()
                .unwrap()
                .success()
        );
    };
    for variable in bad_variables {
        let output = wait_for_log(&log, variable, 1).await;
        assert!(!output.contains(marker));
    }
    wait_for_log(&log, "omabotd escuchando", 1).await;
    let mut config = omabotd::Config::from_env().unwrap();
    config.socket_path = socket;
    let mut client = Client::connect(&config).await;
    limits(&mut client, 1, 1).await;
    assert!(replay_requires_resync(&config).await);

    fs::write(
        &file,
        "history_limit = 2\nevents_limit = 2\nfake_delay_ms = 12\nreplay_limit = 100\n",
    )
    .unwrap();
    signal();
    let output = wait_for_log(&log, "config.toml recargado", 1).await;
    assert!(output.contains("fake_delay_ms requiere reiniciar"));
    limits(&mut client, 2, 1).await;
    assert!(!replay_requires_resync(&config).await);

    fs::write(
        &file,
        format!("history_limit = 3\nevents_limit = \"{marker}\"\nreplay_limit = 0\n"),
    )
    .unwrap();
    signal();
    let output = wait_for_log(&log, "config.toml no recargado", 1).await;
    assert!(output.contains("línea 2, campo events_limit"));
    assert!(!output.contains(marker));
    limits(&mut client, 2, 1).await;
    assert!(!replay_requires_resync(&config).await);

    let replacement = file.with_extension("nuevo");
    fs::write(&replacement, initial).unwrap();
    fs::rename(replacement, &file).unwrap();
    signal();
    wait_for_log(&log, "config.toml recargado", 2).await;
    limits(&mut client, 1, 1).await;
    assert!(replay_requires_resync(&config).await);

    fs::remove_file(file).unwrap();
    signal();
    wait_for_log(&log, "config.toml recargado", 3).await;
    limits(&mut client, 3, 1).await;
    assert!(!replay_requires_resync(&config).await);
    drop(client);
    child.kill().await.unwrap();
}
