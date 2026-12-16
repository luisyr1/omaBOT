//! Procesos reales, con entorno y sockets de prueba.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use omabot_proto::{
    ChannelSpec, ClientMessage, PROTOCOL_VERSION, Reply, Request, ServerMessage, to_line,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};

fn daemon(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_omabotd"));
    cmd.env_clear()
        .env("HOME", root)
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("OMABOT_ENGINE", "fake")
        .env("OMABOT_SECRETS", "memory")
        .env("OMABOT_PR_SYNC_SECS", "0")
        .env("OMABOT_LOG_SINK", "file")
        .current_dir(root)
        .kill_on_drop(true);
    cmd
}

async fn request(conn: &mut BufReader<UnixStream>, req: Request) -> Reply {
    conn.get_mut()
        .write_all(to_line(&ClientMessage { id: 1, req }).as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).await.unwrap();
    let ServerMessage::Reply { id: 1, reply } = serde_json::from_str(&line).unwrap() else {
        panic!("el daemon no respondió a la petición");
    };
    reply
}

struct TestDaemon {
    child: Child,
    stderr: fs::File,
}

impl TestDaemon {
    fn start(command: &mut Command) -> Self {
        let stderr = tempfile::tempfile().unwrap();
        let child = command
            .stderr(Stdio::from(stderr.try_clone().unwrap()))
            .spawn()
            .unwrap();
        Self { child, stderr }
    }

    fn startup_error(&mut self, status: std::process::ExitStatus) -> String {
        self.stderr.rewind().unwrap();
        let mut bytes = Vec::new();
        (&mut self.stderr)
            .take(8192)
            .read_to_end(&mut bytes)
            .unwrap();
        let stderr = String::from_utf8_lossy(&bytes);
        // No se vuelca stderr: solo se reconocen fragmentos fijos sin rutas ni valores.
        let reason = [
            "perfil no válido",
            "falta el nombre",
            "worktree de bot",
            "requiere OMABOT_SECRETS=memory",
            "las rutas resueltas del perfil se solapan con la instancia habitual",
            "las rutas resueltas del perfil se solapan con otro perfil",
            "no se pudo listar una base de perfiles",
            "coincide con el de la instancia habitual o de otro perfil",
            "campo no admitido",
        ]
        .into_iter()
        .find(|diagnostic| stderr.contains(diagnostic))
        .unwrap_or("sin diagnóstico de arranque reconocido");
        format!("el daemon de prueba salió antes de responder ({status}): {reason}")
    }
}

async fn connect(daemon: &mut TestDaemon, path: &Path) -> Result<BufReader<UnixStream>, String> {
    let stream = loop {
        if let Some(status) = daemon.child.try_wait().unwrap() {
            return Err(daemon.startup_error(status));
        }
        if let Ok(stream) = UnixStream::connect(path).await {
            break stream;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let mut conn = BufReader::new(stream);
    assert!(matches!(
        request(
            &mut conn,
            Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: "prueba-perfiles".into(),
                client_version: None,
            }
        )
        .await,
        Reply::Hello { .. }
    ));
    Ok(conn)
}

async fn settle<T>(
    result: Result<T, tokio::time::error::Elapsed>,
    daemons: &mut [&mut TestDaemon],
) -> T {
    match result {
        Ok(value) => value,
        Err(_) => {
            let mut unreaped = 0;
            for daemon in daemons {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(1), daemon.child.kill()).await,
                    Ok(Ok(()))
                ) {
                    unreaped += 1;
                }
            }
            panic!("se agotó el plazo de los daemons de prueba (sin recoger: {unreaped})");
        }
    }
}

#[tokio::test]
async fn reports_an_early_exit_without_waiting_for_the_socket() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut child = TestDaemon::start(daemon(root).args(["--profile", "../normal"]));
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        connect(&mut child, &root.join("socket-inexistente")),
    )
    .await;
    let result = settle(result, &mut [&mut child]).await;
    let error = result.unwrap_err();
    assert!(error.contains("perfil no válido"));
    assert!(!error.contains("../normal"));
    assert!(!error.contains(root.to_str().unwrap()));
}

async fn channel_names(conn: &mut BufReader<UnixStream>) -> Vec<String> {
    let Reply::Channels { channels } = request(conn, Request::ListChannels).await else {
        panic!("el daemon no devolvió los canales");
    };
    channels.into_iter().map(|channel| channel.name).collect()
}

#[tokio::test]
async fn default_and_named_profile_run_at_the_same_time_without_sharing_data() {
    let root = tempfile::Builder::new()
        .prefix("omapro-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = root.path();
    let main = root.join("principal");
    fs::create_dir_all(main.join(".git")).unwrap();
    let mut normal = TestDaemon::start(daemon(root).current_dir(&main));
    let mut command = daemon(root);
    command
        .args(["--profile", "prueba"])
        // Simula un entorno que ya señala a la instancia habitual.
        .env("OMABOT_SOCKET", root.join("run/omabot/omabotd.sock"))
        .env("OMABOT_DATA_DIR", root.join("data/omabot"));
    let mut named = TestDaemon::start(&mut command);

    let result = tokio::time::timeout(Duration::from_secs(10), async {
        let mut normal_conn = connect(&mut normal, &root.join("run/omabot/omabotd.sock"))
            .await
            .unwrap();
        let mut named_conn = connect(&mut named, &root.join("run/omabot-prueba/omabotd.sock"))
            .await
            .unwrap();
        for (conn, name) in [
            (&mut normal_conn, "solo-normal"),
            (&mut named_conn, "solo-perfil"),
        ] {
            assert!(matches!(
                request(conn, Request::CreateChannel(ChannelSpec::new(name))).await,
                Reply::Channel { .. }
            ));
        }
        let normal_channels = channel_names(&mut normal_conn).await;
        let named_channels = channel_names(&mut named_conn).await;
        assert!(normal_channels.iter().any(|name| name == "solo-normal"));
        assert!(!normal_channels.iter().any(|name| name == "solo-perfil"));
        assert!(named_channels.iter().any(|name| name == "solo-perfil"));
        assert!(!named_channels.iter().any(|name| name == "solo-normal"));
        for namespace in ["omabot", "omabot-prueba"] {
            assert!(
                root.join("data")
                    .join(namespace)
                    .join(omabot_store::DB_FILE)
                    .is_file()
            );
            assert!(root.join("state").join(namespace).join("logs").is_dir());
        }
        normal.child.kill().await.unwrap();
        assert!(
            channel_names(&mut named_conn)
                .await
                .iter()
                .any(|name| name == "solo-perfil")
        );
        named.child.kill().await.unwrap();
    })
    .await;
    settle(result, &mut [&mut normal, &mut named]).await;
}

#[tokio::test]
async fn invalid_profile_and_default_from_bot_worktree_fail_before_creating_files() {
    let root = tempfile::Builder::new()
        .prefix("omapro-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = root.path();
    let tree = root.join("bot");
    let gitdir = root.join("metadata");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::create_dir(&gitdir).unwrap();
    fs::write(tree.join(".git"), "gitdir: ../metadata\n").unwrap();
    fs::write(gitdir.join("HEAD"), "ref: refs/heads/bot/tarea-prueba\n").unwrap();

    for (args, reason) in [
        (&["--profile", "../normal"][..], "perfil no válido"),
        (&["--profile"][..], "falta el nombre"),
        (&[][..], "worktree de bot"),
        (
            &["--profile", "prueba"][..],
            "requiere OMABOT_SECRETS=memory",
        ),
    ] {
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            daemon(root)
                .current_dir(tree.join("sub"))
                .env("OMABOT_SOCKET", root.join("run/override.sock"))
                .env("OMABOT_DATA_DIR", root.join("override"))
                .env_remove("OMABOT_SECRETS")
                .args(args)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(reason));
        for path in ["data", "run", "state", "override"] {
            assert!(!root.join(path).exists(), "no se debe crear {path}");
        }
    }

    let mut named = TestDaemon::start(
        daemon(root)
            .current_dir(tree.join("sub"))
            .args(["--profile", "prueba"]),
    );
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let _conn = connect(&mut named, &root.join("run/omabot-prueba/omabotd.sock"))
            .await
            .unwrap();
        named.child.kill().await.unwrap();
    })
    .await;
    settle(result, &mut [&mut named]).await;
}

async fn refuses_overlap(root: &Path, cmd: &mut Command) {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        cmd.args(["--profile", "prueba"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!output.status.success());
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("se solapan con la instancia habitual"));
    assert!(!err.contains(root.to_str().unwrap()));
}

#[tokio::test]
async fn rejects_profile_aliases_before_creating_the_default_instance() {
    use std::os::unix::fs::symlink;

    for base in ["data", "state", "run"] {
        let dir = tempfile::Builder::new()
            .prefix("omapro-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = dir.path();
        fs::create_dir(root.join(base)).unwrap();
        symlink("omabot", root.join(base).join("omabot-prueba")).unwrap();
        refuses_overlap(root, &mut daemon(root)).await;
        for base in ["data", "state", "run"] {
            assert!(!root.join(base).join("omabot").exists());
        }
        assert!(!root.join("state/omabot-prueba/logs").exists());
    }

    let dir = tempfile::Builder::new()
        .prefix("omapro-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path();
    let default_socket = root.join("heredado.sock");
    let profile_socket = root.join("run/omabot-prueba/omabotd.sock");
    fs::create_dir_all(profile_socket.parent().unwrap()).unwrap();
    symlink(&default_socket, &profile_socket).unwrap();
    refuses_overlap(root, daemon(root).env("OMABOT_SOCKET", &default_socket)).await;
    assert!(fs::symlink_metadata(profile_socket).unwrap().is_symlink());
    assert!(!default_socket.exists());
    assert!(!root.join("data").exists());
    assert!(!root.join("state").exists());
}

#[tokio::test]
async fn rejects_inherited_data_path_above_or_below_the_profile() {
    let dir = tempfile::Builder::new()
        .prefix("omapro-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path();
    for path in ["data", "data/omabot-prueba/subdir"] {
        refuses_overlap(root, daemon(root).env("OMABOT_DATA_DIR", root.join(path))).await;
    }
    for path in ["data", "state", "run"] {
        assert!(!root.join(path).exists());
    }
}

#[tokio::test]
async fn refuses_an_existing_unlistable_base_before_creating_instance_files() {
    let dir = tempfile::Builder::new()
        .prefix("omapro-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path();
    // Un fichero donde se espera un directorio falla también para un usuario privilegiado.
    fs::write(root.join("state"), "base no listable").unwrap();
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        daemon(root).args(["--profile", "prueba"]).output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!output.status.success());
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains("no se pudo listar una base de perfiles"));
    assert!(!err.contains(root.to_str().unwrap()));
    assert_eq!(
        fs::read_to_string(root.join("state")).unwrap(),
        "base no listable"
    );
    assert!(!root.join("data").exists());
    assert!(!root.join("run").exists());
}

#[tokio::test]
async fn missing_profile_config_does_not_fall_back_and_an_external_link_is_allowed() {
    let dir = tempfile::Builder::new()
        .prefix("omapro-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("config/omabot")).unwrap();
    fs::write(root.join("config/omabot/config.toml"), "no es TOML").unwrap();
    for external in [false, true] {
        if external {
            let external = root.join("ajustes-externos.toml");
            let profile_dir = root.join("config/omabot-prueba");
            fs::write(&external, "fake_delay_ms = 1").unwrap();
            fs::create_dir(&profile_dir).unwrap();
            std::os::unix::fs::symlink(external, profile_dir.join("config.toml")).unwrap();
        }
        let mut profile = TestDaemon::start(daemon(root).args(["--profile", "prueba"]));
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            let _conn = connect(&mut profile, &root.join("run/omabot-prueba/omabotd.sock"))
                .await
                .unwrap();
            profile.child.kill().await.unwrap();
        })
        .await;
        settle(result, &mut [&mut profile]).await;
    }
}
