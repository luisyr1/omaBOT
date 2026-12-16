//! `omabot terminal BOT`: pide la sesión, lanza la orden con el token en el entorno (no en
//! la línea de órdenes) y la devuelve al salir. El daemon es de mentira: un hilo que contesta
//! por el socket lo justo.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    ClientMessage, Reply, Request, ServerMessage, SessionHandoff, SessionReturn, ToolToken, to_line,
};
use serde_json::json;

const BOT: &str = "00000000-0000-7000-8000-000000000001";
const CHANNEL: &str = "00000000-0000-7000-8000-000000000002";
const TOKEN: &str = "valor-de-prueba";

/// Daemon de mentira en un hilo. Al soltarlo (también si el test falla) se le pide que pare
/// y se espera a que cierre el socket, antes de que se borre el directorio (#455).
struct FakeDaemon {
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Cada cuánto mira el hilo si tiene que parar mientras espera una conexión o una línea.
const POLL: Duration = Duration::from_millis(20);

/// Daemon de mentira: apunta el tipo de cada petición y contesta.
fn fake_daemon(sock: &Path, work: &Path) -> FakeDaemon {
    let listener = UnixListener::bind(sock).unwrap();
    listener.set_nonblocking(true).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    // La orden apunta su entorno y sus argumentos en el directorio de trabajo.
    let argv = vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "printf '%s' \"$OMABOT_TOOL_TOKEN\" > token; printf '%s' \"$*\" > args".to_owned(),
        "sh".to_owned(),
        "--resume".to_owned(),
        "s1".to_owned(),
    ];
    let handoff = SessionHandoff {
        bot_id: BOT.parse().unwrap(),
        channel_id: CHANNEL.parse().unwrap(),
        engine: "claude".into(),
        session_id: "s1".into(),
        resumed: true,
        cwd: work.to_string_lossy().into_owned(),
        argv,
        tool_token: Some(ToolToken::new(TOKEN)),
        started_at_ms: 0,
        expires_at_ms: 60_000,
    };
    let thread = std::thread::spawn(move || {
        loop {
            if flag.load(Ordering::Relaxed) {
                return;
            }
            let stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(POLL);
                    continue;
                }
                Err(_) => return,
            };
            // Lectura con plazo corto para poder mirar `flag` entre intentos.
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(POLL)).unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut out = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            loop {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                // Lo leído antes de un plazo vencido se queda en `line` y se completa luego.
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                        continue;
                    }
                    Err(_) => break,
                }
                let msg: ClientMessage = serde_json::from_str(line.trim_end()).unwrap();
                line.clear();
                let kind = serde_json::to_value(&msg.req).unwrap()["type"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                log.lock().unwrap().push(kind);
                let reply = match msg.req {
                    Request::Hello {
                        protocol_version, ..
                    } => Reply::Hello {
                        protocol_version,
                        daemon_version: "0".into(),
                        min_supported: None,
                        capabilities: vec![],
                    },
                    Request::ListBots => serde_json::from_value(json!({
                        "type": "bots",
                        "bots": [{"id": BOT, "name": "Pixel", "engine": "claude",
                                  "mascot_seed": 1, "created_at_ms": 0}]
                    }))
                    .unwrap(),
                    Request::SessionHandoff { .. } => Reply::SessionHandoff {
                        handoff: handoff.clone(),
                    },
                    Request::SessionReturn { .. } => Reply::SessionReturned {
                        returned: SessionReturn {
                            bot_id: handoff.bot_id,
                            channel_id: handoff.channel_id,
                            engine: "claude".into(),
                            session_id: Some("s1".into()),
                            session_changed: false,
                            duration_ms: 0,
                            queued: 2,
                        },
                    },
                    other => panic!("petición inesperada: {other:?}"),
                };
                let reply_line = to_line(&ServerMessage::Reply { id: msg.id, reply });
                if out.write_all(reply_line.as_bytes()).is_err() {
                    break;
                }
            }
        }
    });
    FakeDaemon {
        seen,
        stop,
        thread: Some(thread),
    }
}

#[test]
fn terminal_launches_with_the_token_in_the_environment_and_gives_back() {
    // Se borra al soltarlo (#455).
    let dir = tempfile::Builder::new()
        .prefix("omabot-cli-term-")
        .tempdir()
        .unwrap();
    let work = dir.path().join("proyecto");
    std::fs::create_dir_all(&work).unwrap();
    let sock = dir.path().join("omabotd.sock");
    // Declarado después de `dir`: se para y se espera antes de borrar el directorio.
    let daemon = fake_daemon(&sock, &work);
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["terminal", "pixel"])
        .env("OMABOT_SOCKET", &sock)
        .env_remove("OMABOT_TOOL_TOKEN")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("Sesión de Pixel"), "{stdout}");
    assert!(stdout.contains("Sesión devuelta a Pixel"), "{stdout}");
    assert!(stdout.contains("2 mensaje(s) en cola"), "{stdout}");
    // La orden corrió en su directorio, con el token en el entorno.
    assert_eq!(std::fs::read_to_string(work.join("token")).unwrap(), TOKEN);
    assert_eq!(
        std::fs::read_to_string(work.join("args")).unwrap(),
        "--resume s1"
    );
    let seen = daemon.seen.lock().unwrap().clone();
    assert!(seen.contains(&"session_handoff".to_owned()), "{seen:?}");
    assert_eq!(seen.last().map(String::as_str), Some("session_return"));
}

#[test]
fn terminal_help_never_connects() {
    let out = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(["terminal", "--help"])
        .env("OMABOT_SOCKET", "/nonexistent/omabot-test.sock")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout.contains("omabot terminal --devolver"), "{stdout}");
}
