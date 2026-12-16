//! Contrato propuesto para #97. Tras #96, mantener el arranque actual si no hay
//! activación. En ambos caminos tomar los dos cerrojos antes de tocar las rutas
//! y conservar el del perfil antes de abrir SQLite. Con activación, limpiar y
//! enlazar solo el socket de herramientas. El principal pertenece al supervisor:
//! excluirlo de remove_stale_sockets y del borrado de BoundSocket al salir.

use super::acquire_lock;
use omabot_proto::paths::{socket_lock_path, tools_socket_path};
use rustix::net::{AddressFamily, SocketType, sockopt};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

fn socket_dir() -> tempfile::TempDir {
    // TMPDIR puede superar por sí solo el límite de una ruta de socket Unix.
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap()
}

// Doble de LISTEN_PID y LISTEN_FDS, sin consultar ni cambiar el entorno.
fn requests_listener(
    pid: u32,
    listen_pid: Option<&str>,
    listen_fds: Option<&str>,
) -> anyhow::Result<bool> {
    let Some(owner) = listen_pid else {
        return Ok(false);
    };
    anyhow::ensure!(owner.bytes().all(|b| b.is_ascii_digit()));
    let owner = owner.parse::<std::num::NonZeroU32>()?;
    if owner.get() != pid {
        return Ok(false);
    }
    match listen_fds {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => anyhow::bail!("se esperaba un único descriptor"),
    }
}

// El descriptor prestado representa la posición 3 sin tocar el fd 3 del proceso.
fn activation(
    pid: u32,
    listen_pid: Option<&str>,
    listen_fds: Option<&str>,
    fd3: Option<BorrowedFd<'_>>,
    path: &Path,
) -> anyhow::Result<Option<UnixListener>> {
    if !requests_listener(pid, listen_pid, listen_fds)? {
        return Ok(None);
    }
    let fd = fd3.ok_or_else(|| anyhow::anyhow!("falta el descriptor anunciado"))?;
    anyhow::ensure!(sockopt::socket_domain(fd)? == AddressFamily::UNIX);
    anyhow::ensure!(sockopt::socket_type(fd)? == SocketType::STREAM);
    anyhow::ensure!(sockopt::socket_acceptconn(fd)?);
    let listener = UnixListener::from(fd.try_clone_to_owned()?);
    anyhow::ensure!(listener.local_addr()?.as_pathname() == Some(path));
    Ok(Some(listener))
}

#[test]
fn absent_or_foreign_activation_keeps_normal_startup() {
    for (owner, count) in [
        (None, None),
        (None, Some("1")),
        (Some("42"), None),
        (Some("42"), Some("0")),
        (Some("43"), Some("1")),
        (Some("43"), Some("x")),
    ] {
        assert!(!requests_listener(42, owner, count).unwrap());
    }
}

#[test]
fn malformed_or_multiple_descriptors_cannot_select_a_listener() {
    assert!(requests_listener(42, Some("42"), Some("1")).unwrap());
    for value in ["", "0", "-1", "+42", "x", "4294967296"] {
        assert!(requests_listener(42, Some(value), Some("1")).is_err());
    }
    for count in ["", "-1", "x", "2", "4294967296"] {
        assert!(requests_listener(42, Some("42"), Some(count)).is_err());
    }
}

#[test]
fn missing_or_non_listening_descriptors_are_rejected() {
    let dir = socket_dir();
    let path = dir.path().join("main.sock");
    let select = |fd| activation(42, Some("42"), Some("1"), fd, &path);
    let file = tempfile::tempfile_in(dir.path()).unwrap();
    let (stream, _peer) = UnixStream::pair().unwrap();
    assert!(select(None).is_err());
    for fd in [file.as_fd(), stream.as_fd()] {
        assert!(select(Some(fd)).is_err());
    }
}

#[test]
fn inherited_listener_preserves_both_locks_and_the_socket_path() {
    let dir = socket_dir();
    let path = dir.path().join("main.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let select = |path: &Path| activation(42, Some("42"), Some("1"), Some(listener.as_fd()), path);
    assert!(select(&tools_socket_path(&path)).is_err());
    let locks = [
        socket_lock_path(&path),
        socket_lock_path(&tools_socket_path(&path)),
    ];
    let held = locks.each_ref().map(|p| acquire_lock(p).unwrap());
    let inherited = select(&path).unwrap().unwrap();
    for lock in &locks {
        assert!(acquire_lock(lock).is_err());
    }
    inherited.set_nonblocking(true).unwrap();
    let _client = UnixStream::connect(&path).unwrap();
    inherited.accept().unwrap();
    drop(inherited);
    drop(held);
    for lock in &locks {
        acquire_lock(lock).unwrap();
    }
    assert!(path.exists());
}
