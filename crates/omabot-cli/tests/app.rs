//! `omabot rapido` y `omabot abrir` (#94) contra un socket de app de mentira: pasan el enlace
//! y, sin app, intentan lanzarla.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Directorio temporal que se borra al soltarlo (#455).
fn dir(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(&format!("omabot-cli-app-{name}-"))
        .tempdir()
        .unwrap()
}

fn omabot(d: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(args)
        .env("OMABOT_SOCKET", d.join("omabotd.sock"))
        .env("OMABOT_APP_SOCKET", d.join("app.sock"))
        .env("OMABOT_DESKTOP", d.join("no-existe"))
        .output()
        .unwrap()
}

/// Plazo de lectura y escritura con un cliente ya aceptado.
const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// App de mentira en un hilo. Al soltarla (también si el test falla) se le pide que pare y
/// se espera a que cierre el socket: así el directorio se borra sin nadie escuchando (#455).
struct FakeApp {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Vec<String>>>,
}

impl FakeApp {
    /// Espera a que atienda todas sus conexiones y devuelve las líneas recibidas.
    fn join(mut self) -> Vec<String> {
        self.thread.take().unwrap().join().unwrap()
    }
}

impl Drop for FakeApp {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Atiende `answers.len()` conexiones con esas respuestas.
fn fake_app(d: &std::path::Path, answers: &'static [&'static str]) -> FakeApp {
    let l = UnixListener::bind(d.join("app.sock")).unwrap();
    l.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = std::thread::spawn(move || {
        let mut got = Vec::new();
        for a in answers {
            let s = loop {
                if flag.load(Ordering::Relaxed) {
                    return got;
                }
                match l.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("accept: {e}"),
                }
            };
            // E/S acotada: un cliente que no escribe o no lee no deja a `Drop` esperando.
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
            s.set_write_timeout(Some(IO_TIMEOUT)).unwrap();
            let mut line = String::new();
            if BufReader::new(&s).read_line(&mut line).is_err()
                || (&s).write_all(a.as_bytes()).is_err()
            {
                return got;
            }
            got.push(line.trim_end().to_owned());
        }
        got
    });
    FakeApp {
        stop,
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
    assert_eq!(
        app.join(),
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
    let out = omabot(&d, &["rapido"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no está abierta"), "{err}");
    assert!(err.contains("OMABOT_DESKTOP"), "{err}");
}

#[test]
fn abrir_rejects_bad_links_without_contacting_the_app() {
    let tmp = dir("malo");
    let d = tmp.path().to_path_buf();
    let out = omabot(&d, &["abrir", "omabot://borrar-todo"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("destino desconocido"));
    assert!(!d.join("app.sock").exists());
}
