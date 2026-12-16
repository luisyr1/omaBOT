//! `--help` muestra la ayuda sin conectar al daemon, y un texto con «-» necesita `--`.

use std::os::unix::{net::UnixListener, process::ExitStatusExt};
use std::process::{Command, Output, Stdio};

/// Socket de mentira que escucha pero nunca contesta: si la CLI conecta, se nota.
/// Los campos se sueltan en orden: primero se cierra el socket y después se borra el
/// directorio (#455).
struct FakeSocket {
    listener: UnixListener,
    dir: tempfile::TempDir,
}

impl FakeSocket {
    fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new()
            .prefix(&format!("omabot-cli-{name}-"))
            .tempdir()
            .unwrap();
        let listener = UnixListener::bind(dir.path().join("omabotd.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self { listener, dir }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_omabot"))
            .args(args)
            .env("OMABOT_SOCKET", self.dir.path().join("omabotd.sock"))
            .output()
            .unwrap()
    }

    fn was_contacted(&self) -> bool {
        self.listener.accept().is_ok()
    }
}

#[test]
fn version_reports_build_identity_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let revision = match env!("OMABOT_BUILD_SHA") {
        "" => "revisión desconocida",
        sha => sha,
    };
    for flag in ["--version", "-V"] {
        let output = Command::new(env!("CARGO_BIN_EXE_omabot"))
            .arg(flag)
            .current_dir(dir.path())
            .env_clear()
            .env("PATH", dir.path())
            .env("OMABOT_SOCKET", dir.path().join("unused.sock"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            output.stdout,
            format!("omabot {version} ({revision})\n").as_bytes()
        );
    }
}

#[test]
fn say_help_prints_usage_and_never_connects() {
    let sock = FakeSocket::new("help");
    for args in [
        &["say", "--help"][..],
        &["say", "-h"],
        &["say", "-c", "general", "--help"],
        &["run", "--help"],
        &["team", "apply", "--help"],
        &["tasks", "--help"],
        &["worktrees", "--help"],
        &["worktrees", "prune", "--help"],
        &["answer", "-h"],
        &["watch", "--help"],
        &["front", "--help"],
        &["logs", "--help"],
        &["service", "--help"],
        &["bandeja", "--help"],
    ] {
        let out = sock.run(args);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert!(stdout.contains("Uso:"), "{args:?}: {stdout}");
        assert!(stdout.contains(&format!("omabot {}", args[0])), "{stdout}");
    }
    assert!(!sock.was_contacted(), "la ayuda no debe conectar al daemon");
}

#[test]
fn closed_stdout_terminates_silently_with_sigpipe() {
    let (reader, writer) = std::io::pipe().unwrap();
    // Cerrar el lector antes de arrancar la CLI evita una carrera con `head`.
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["say", "--help"])
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();

    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.signal(), Some(libc::SIGPIPE), "{out:?}");
}

#[test]
fn text_starting_with_dash_needs_double_dash() {
    let sock = FakeSocket::new("dash");
    let out = sock.run(&["say", "-texto"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("opción desconocida") && stderr.contains("say -- -texto"),
        "{stderr}"
    );
    assert!(
        !sock.was_contacted(),
        "una opción desconocida no debe conectar"
    );

    // Con `--`, el texto sí se envía: la CLI intenta hablar con el daemon.
    let mut child = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["say", "--", "-texto", "--help"])
        .env("OMABOT_SOCKET", sock.dir.path().join("omabotd.sock"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut contacted = false;
    for _ in 0..100 {
        if sock.was_contacted() {
            contacted = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(contacted, "`say -- -texto` debe conectar al daemon");
}

/// `omabot logs --file` lee los archivos rotados del daemon sin conectar con él.
#[test]
fn logs_reads_rotated_files_without_daemon() {
    let sock = FakeSocket::new("logs");
    let state = sock.dir.path().join("state");
    let logs = state.join("omabot/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("omabotd-2026-12-04-000.log"), "uno\ndos\n").unwrap();
    std::fs::write(logs.join("omabotd-2026-12-05-000.log"), "tres\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["logs", "--file", "-n", "2"])
        .env("OMABOT_SOCKET", sock.dir.path().join("omabotd.sock"))
        .env("XDG_STATE_HOME", &state)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "dos\ntres\n");
    assert!(!sock.was_contacted(), "logs no debe conectar al daemon");
}
