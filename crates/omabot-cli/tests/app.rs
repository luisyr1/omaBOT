//! `omabot rapido` y `omabot abrir` (#94) contra un socket de app de mentira: pasan el enlace
//! y, sin app, intentan lanzarla.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

/// Directorio temporal que se borra al soltarlo (#455).
fn dir(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("omabot-cli-app-{name}-"))
        .tempdir_in("/tmp")
        .unwrap()
}

fn omabot(d: &std::path::Path, args: &[&str]) -> Output {
    omabot_with_locale(d, args, "es_ES.UTF-8", &d.join("no-existe"))
}

fn omabot_with_locale(
    d: &std::path::Path,
    args: &[&str],
    locale: &str,
    desktop: &std::path::Path,
) -> Output {
    let other_locale = if locale.starts_with("en") {
        "es_ES.UTF-8"
    } else {
        "en_US.UTF-8"
    };
    Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(args)
        .env("OMABOT_SOCKET", d.join("omabotd.sock"))
        .env("OMABOT_APP_SOCKET", d.join("app.sock"))
        .env("OMABOT_DESKTOP", desktop)
        .env("LC_ALL", locale)
        .env("LC_MESSAGES", other_locale)
        .env("LANG", other_locale)
        .output()
        .unwrap()
}

/// Plazo de lectura y escritura con un cliente ya aceptado.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
static HELP_SOCKET_ANSWERS: [&str; 6] = ["ok\n"; 6];

/// App de mentira en un hilo. Al soltarla (también si el test falla) se le pide que pare y
/// se espera a que cierre el socket: así el directorio se borra sin nadie escuchando (#455).
struct FakeApp {
    stop: Arc<AtomicBool>,
    accepting: Arc<AtomicBool>,
    connections: Arc<std::sync::atomic::AtomicUsize>,
    thread: Option<std::thread::JoinHandle<Vec<String>>>,
}

struct PauseControl {
    reached: SyncSender<()>,
    resume: Receiver<()>,
    wait_finished: SyncSender<Result<(), RecvTimeoutError>>,
}

struct PauseProbe {
    reached: Receiver<()>,
    resume: SyncSender<()>,
    wait_finished: Receiver<Result<(), RecvTimeoutError>>,
}

fn pause_channels() -> (PauseControl, PauseProbe) {
    let (reached_tx, reached_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(0);
    let (finished_tx, finished_rx) = mpsc::sync_channel(1);
    (
        PauseControl {
            reached: reached_tx,
            resume: resume_rx,
            wait_finished: finished_tx,
        },
        PauseProbe {
            reached: reached_rx,
            resume: resume_tx,
            wait_finished: finished_rx,
        },
    )
}

fn stop_within(app: FakeApp, timeout: Duration) -> Option<(Vec<String>, usize)> {
    let stop_thread = std::thread::spawn(move || app.stop());
    let deadline = Instant::now() + timeout;
    while !stop_thread.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    stop_thread
        .is_finished()
        .then(|| stop_thread.join().unwrap())
}

impl FakeApp {
    /// Para el listener sin conexiones esperadas y devuelve cualquier conexión recibida.
    fn stop(mut self) -> (Vec<String>, usize) {
        self.request_stop();
        let received = self.thread.take().unwrap().join().unwrap();
        (received, self.connection_count())
    }

    fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.accepting.store(true, Ordering::Relaxed);
    }

    fn connection_count(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }
}

impl Drop for FakeApp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.accepting.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Atiende `answers.len()` conexiones con esas respuestas.
fn fake_app(d: &std::path::Path, answers: &'static [&'static str]) -> FakeApp {
    fake_app_with_acceptance(d, answers, true)
}

fn fake_app_paused(d: &std::path::Path, answers: &'static [&'static str]) -> FakeApp {
    fake_app_with_acceptance(d, answers, false)
}

fn fake_app_paused_after_would_block(
    d: &std::path::Path,
    answers: &'static [&'static str],
    pause: PauseControl,
) -> FakeApp {
    fake_app_with_pause_signal(d, answers, true, Some(pause))
}

fn fake_app_with_acceptance(
    d: &std::path::Path,
    answers: &'static [&'static str],
    allow_accept: bool,
) -> FakeApp {
    fake_app_with_pause_signal(d, answers, allow_accept, None)
}

fn fake_app_with_pause_signal(
    d: &std::path::Path,
    answers: &'static [&'static str],
    allow_accept: bool,
    pause_after_would_block: Option<PauseControl>,
) -> FakeApp {
    let l = UnixListener::bind(d.join("app.sock")).unwrap();
    l.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let accepting = Arc::new(AtomicBool::new(allow_accept));
    let accept_gate = accepting.clone();
    let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepted = connections.clone();
    let thread = std::thread::spawn(move || {
        let mut got = Vec::new();
        let mut next_answer = 0;
        let mut pause_used = false;
        loop {
            let stopping = flag.load(Ordering::Relaxed);
            if !accept_gate.load(Ordering::Relaxed) && !flag.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let s = match l.accept() {
                Ok((s, _)) => {
                    accepted.fetch_add(1, Ordering::Relaxed);
                    s
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if let Some(pause) = pause_after_would_block.as_ref()
                        && !pause_used
                    {
                        pause_used = true;
                        if pause.reached.send(()).is_ok() {
                            let result = pause.resume.recv_timeout(IO_TIMEOUT);
                            let _ = pause.wait_finished.send(result);
                        }
                    }
                    if stopping {
                        return got;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(e) => panic!("accept: {e}"),
            };
            // E/S acotada: un cliente que no escribe o no lee no deja a `Drop` esperando.
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
            s.set_write_timeout(Some(IO_TIMEOUT)).unwrap();
            let mut line = String::new();
            match BufReader::new(&s).read_line(&mut line) {
                Ok(0) | Err(_) => continue,
                Ok(_) => {}
            }
            let Some(answer) = answers.get(next_answer) else {
                continue;
            };
            next_answer += 1;
            if (&s).write_all(answer.as_bytes()).is_err() {
                continue;
            }
            got.push(line.trim_end().to_owned());
        }
    });
    FakeApp {
        stop,
        accepting,
        connections,
        thread: Some(thread),
    }
}

#[test]
fn rapido_passes_links_to_the_app() {
    let tmp = dir("ok");
    let d = tmp.path().to_path_buf();
    let app = fake_app(
        &d,
        &["ok\n", "ok\n", "ok\n", "ok\n", "error: no hay tal tarea\n"],
    );
    let out = omabot(&d, &["rapido"]);
    assert!(out.status.success(), "{out:?}");
    let out = omabot(&d, &["rapido", "--bot", "lupe", "¿qué", "tal?"]);
    assert!(out.status.success(), "{out:?}");
    let out = omabot(&d, &["abrir"]);
    assert!(out.status.success(), "{out:?}");
    let out = omabot(&d, &["abrir", "omabot://chat/equipo"]);
    assert!(out.status.success(), "{out:?}");
    let out = omabot(&d, &["abrir", "omabot://tarea/ab12"]);
    assert!(!out.status.success());
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("no pudo procesarlo"));
    assert!(!error.contains("no hay tal tarea"));
    let (received, accepted) = app.stop();
    assert_eq!(accepted, 5);
    assert_eq!(
        received,
        [
            "omabot://rapido",
            "omabot://prompt?text=%C2%BFqu%C3%A9%20tal%3F&bot=lupe",
            "omabot://abrir",
            "omabot://chat/equipo",
            "omabot://tarea/ab12",
        ]
    );
}

#[test]
fn rapido_without_app_tries_to_launch_it() {
    let tmp = dir("sin-app");
    let d = tmp.path().to_path_buf();
    for (locale, expected) in [
        ("es_ES.UTF-8", "no está abierta"),
        ("en_US.UTF-8", "is not open"),
    ] {
        let out = omabot_with_locale(&d, &["rapido"], locale, &d.join("no-existe"));
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(expected), "{err}");
        assert!(err.contains("OMABOT_DESKTOP"), "{err}");
        assert!(!d.join("app.sock").exists());
    }
}

#[test]
fn abrir_rejects_bad_links_without_contacting_the_app() {
    let tmp = dir("malo");
    let d = tmp.path().to_path_buf();
    for (locale, expected) in [
        ("es_ES.UTF-8", "destino desconocido"),
        ("en_US.UTF-8", "unknown target"),
    ] {
        let out = omabot_with_locale(
            &d,
            &["abrir", "omabot://borrar-todo"],
            locale,
            &d.join("no-existe"),
        );
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains(expected));
        assert!(!d.join("app.sock").exists());
    }
}

#[test]
fn help_is_localized_and_succeeds_without_an_app_or_launcher() {
    for (locale, usage, bot_hint, text_hint, open_hint) in [
        (
            "es_ES.UTF-8",
            "Uso:",
            "con --bot lo dirige a ese bot",
            "Un TEXTO que empiece por",
            "Enlaces: omabot://bot/ID",
        ),
        (
            "en_US.UTF-8",
            "Usage:",
            "--bot directs it to that bot",
            "Put TEXT beginning with",
            "Links: omabot://bot/ID",
        ),
    ] {
        let tmp = dir("ayuda");
        let d = tmp.path().to_path_buf();
        for (command, flag) in [
            ("rapido", "--help"),
            ("rapido", "-h"),
            ("rapido", "help"),
            ("abrir", "--help"),
            ("abrir", "-h"),
            ("abrir", "help"),
        ] {
            let out = omabot_with_locale(&d, &[command, flag], locale, &d.join("no-existe"));
            assert!(out.status.success(), "{command} {flag}: {out:?}");
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(stdout.starts_with(usage), "{stdout}");
            if command == "rapido" {
                assert!(stdout.contains(bot_hint), "{stdout}");
                assert!(stdout.contains(text_hint), "{stdout}");
            }
            if command == "abrir" {
                assert!(stdout.contains(open_hint), "{stdout}");
            }
            assert!(out.stderr.is_empty(), "{out:?}");
        }
    }
}

#[test]
fn help_never_connects_to_an_available_app_socket() {
    for (locale, usage) in [("es_ES.UTF-8", "Uso:"), ("en_US.UTF-8", "Usage:")] {
        let tmp = dir("ayuda-socket");
        let d = tmp.path().to_path_buf();
        let app = fake_app(&d, &HELP_SOCKET_ANSWERS);
        for (command, flag) in [
            ("rapido", "--help"),
            ("rapido", "-h"),
            ("rapido", "help"),
            ("abrir", "--help"),
            ("abrir", "-h"),
            ("abrir", "help"),
        ] {
            let out = omabot_with_locale(&d, &[command, flag], locale, &d.join("no-existe"));
            assert!(out.status.success(), "{command} {flag}: {out:?}");
            assert!(String::from_utf8_lossy(&out.stdout).starts_with(usage));
            assert!(out.stderr.is_empty(), "{out:?}");
            assert_eq!(
                app.connection_count(),
                0,
                "help connected to the app socket"
            );
        }
        let (received, accepted) = app.stop();
        assert!(received.is_empty());
        assert_eq!(accepted, 0, "help connected to the app socket");
    }
}

#[test]
fn fake_app_drains_a_closed_connection_before_stopping() {
    let tmp = dir("app-close-before-accept");
    let d = tmp.path().to_path_buf();
    let app = fake_app_paused(&d, &HELP_SOCKET_ANSWERS);
    let client = UnixStream::connect(d.join("app.sock")).unwrap();
    drop(client);

    let (received, accepted) = app.stop();
    assert!(received.is_empty());
    assert_eq!(accepted, 1, "the pending connection was not drained");
}

#[test]
fn fake_app_accepts_a_connection_queued_after_would_block_when_stopping() {
    let tmp = dir("app-close-after-would-block");
    let d = tmp.path().to_path_buf();
    let (pause, probe) = pause_channels();
    let app = fake_app_paused_after_would_block(&d, &HELP_SOCKET_ANSWERS, pause);

    if probe.reached.recv_timeout(IO_TIMEOUT).is_err() {
        drop(probe.resume);
        drop(app);
        panic!("listener did not reach WouldBlock in time");
    }
    let client = match UnixStream::connect(d.join("app.sock")) {
        Ok(client) => client,
        Err(error) => {
            app.request_stop();
            drop(probe.resume);
            drop(app);
            panic!("could not connect to fake app socket: {error}");
        }
    };
    drop(client);
    app.request_stop();
    probe.resume.send(()).unwrap();
    let wait_result = probe.wait_finished.recv_timeout(IO_TIMEOUT);
    assert!(matches!(wait_result, Ok(Ok(()))), "{wait_result:?}");

    let (received, accepted) = app.stop();
    assert!(received.is_empty());
    assert_eq!(accepted, 1, "the pending connection was not drained");
}

#[test]
fn fake_app_stops_if_the_would_block_signal_is_not_received() {
    let tmp = dir("app-unreceived-would-block");
    let d = tmp.path().to_path_buf();
    let (pause, probe) = pause_channels();
    let app = fake_app_paused_after_would_block(&d, &HELP_SOCKET_ANSWERS, pause);

    // Keep both the first signal and `resume` unread through the listener's timeout.
    let wait_result = probe
        .wait_finished
        .recv_timeout(IO_TIMEOUT + Duration::from_secs(1));
    if !matches!(wait_result, Ok(Err(RecvTimeoutError::Timeout))) {
        // Release both channels, then bound cleanup instead of joining an unresponsive thread.
        drop(probe.reached);
        drop(probe.resume);
        app.request_stop();
        assert!(
            stop_within(app, Duration::from_secs(2)).is_some(),
            "fake app cleanup remained blocked after disconnect"
        );
        panic!("listener pause did not expire while resume stayed connected");
    }
    let Some((received, accepted)) = stop_within(app, Duration::from_secs(2)) else {
        panic!("fake app did not stop after its pause timed out");
    };
    assert!(received.is_empty());
    assert_eq!(accepted, 0);
}
