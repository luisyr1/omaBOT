//! `TMPDIR` demasiado largo para un socket Unix: el directorio de la prueba cae en `/tmp`
//! con el mismo prefijo, el socket cabe dentro y el directorio se borra al terminar el hilo
//! (#455).
//!
//! `set_var` es `unsafe` en edición 2024, así que el `TMPDIR` largo se pasa al proceso
//! hijo (este mismo binario, con este mismo test) con `Command::env`.
#![cfg(target_os = "linux")]

mod tmpdir;

use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Variable que marca al proceso hijo, que ejecuta el cuerpo de la prueba.
const CHILD: &str = "OMABOT_TMPDIR_FALLBACK_CHILD";

/// Ruta de unos 150 bytes: un socket dentro de ella no cabe en `sun_path`.
fn long_tmpdir() -> PathBuf {
    PathBuf::from(format!("/tmp/{}", "x".repeat(140)))
}

/// Cuerpo del hijo: crea el directorio de la prueba en un hilo, abre en él un socket de la
/// forma en que lo hacen las pruebas (`<dir>/run/omabotd.sock`) y comprueba que el
/// directorio se borra al cerrar el hilo.
fn child_body() {
    let (dir, sock) = std::thread::spawn(|| {
        let dir = tmpdir::TempDir::new("omabot-fb-");
        let sock = dir.0.join("run").join("omabotd.sock");
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&sock).expect("el socket debe caber");
        drop(listener);
        (dir.0.clone(), sock)
    })
    .join()
    .unwrap();

    assert_eq!(
        dir.parent(),
        Some(Path::new("/tmp")),
        "el directorio debe caer en /tmp, no en TMPDIR"
    );
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("omabot-fb-"),
        "el prefijo debe conservarse: {}",
        dir.display()
    );
    assert!(!dir.exists(), "quedó {} tras cerrar el hilo", dir.display());
    assert!(!sock.exists(), "quedó el socket {}", sock.display());
}

#[test]
fn long_tmpdir_falls_back_to_tmp() {
    if std::env::var_os(CHILD).is_some() {
        child_body();
        return;
    }
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "long_tmpdir_falls_back_to_tmp", "--nocapture"])
        .env(CHILD, "1")
        .env("TMPDIR", long_tmpdir())
        .status()
        .unwrap();
    assert!(status.success(), "el hijo con TMPDIR largo falló: {status}");
}
