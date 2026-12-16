#![cfg(target_os = "linux")]

use std::{
    fs,
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    ptr,
};

use omabot_engines::Execution;
use tokio::process::Command;

fn abi() -> libc::c_long {
    // SAFETY: consulta de versión UAPI, sin búfer.
    let version = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            ptr::null::<u64>(),
            0_usize,
            1_u32,
        )
    };
    if version < 0 {
        let error = io::Error::last_os_error();
        assert!(
            matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EOPNOTSUPP)),
            "falló la consulta de ABI Landlock: {error}"
        );
        return 0;
    }
    version
}

fn require_abi(version: libc::c_long, minimum: libc::c_long, criterion: &str) -> bool {
    if version < minimum {
        // Escribir al descriptor, para que se vea aun con la captura de libtest.
        let mut stderr = io::stderr().lock();
        writeln!(
            stderr,
            "OMITIDA ({criterion}): Landlock ABI {version}, se necesita ABI {minimum}"
        )
        .unwrap();
        return false;
    }
    eprintln!("Landlock ABI {version} ({criterion})");
    true
}

async fn run(mode: &str, root: &Path, writable: Option<&Path>) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", "landlock_child", "--nocapture"])
        .current_dir(root)
        .env("OMABOT_LANDLOCK_TEST_MODE", mode)
        .env("OMABOT_LANDLOCK_TEST_DIR", root);
    let (command, execution) = match writable {
        Some(dir) => Execution::prepare_with_landlock(command, &[dir]).unwrap(),
        None => Execution::prepare(command, None, false).await,
    };
    let (mut child, mut group) = execution.spawn(command).unwrap();
    assert!(group.wait(&mut child).await.unwrap().success());
    group.disarm();
}

#[tokio::test]
async fn writes_only_under_allowed_directory() {
    let version = abi();
    let root = tempfile::tempdir().unwrap();
    let inside = root.path().join("inside");
    fs::create_dir(&inside).unwrap();
    fs::create_dir(root.path().join("other-bot")).unwrap();
    fs::write(root.path().join("existing"), "intacto").unwrap();
    fs::write(root.path().join(".boot-run-0123456789abcdef"), "apunte").unwrap();
    if require_abi(version, 3, "escritura") {
        run("write-denied", root.path(), Some(&inside)).await;
        assert_eq!(fs::read(inside.join("new")).unwrap(), b"dentro");
        assert_eq!(fs::read(root.path().join("existing")).unwrap(), b"intacto");
        assert_eq!(
            fs::read(root.path().join(".boot-run-0123456789abcdef")).unwrap(),
            b"apunte"
        );
        assert!(!root.path().join("new").exists());
        assert!(!root.path().join("other-bot/new").exists());
    } else {
        // El lanzamiento explícito también debe arrancar sin protección.
        run("write-allowed", root.path(), Some(&inside)).await;
        assert_eq!(fs::read(root.path().join("new")).unwrap(), b"fuera");
    }
}

#[tokio::test]
async fn default_does_not_restrict_writes() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("inside")).unwrap();
    run("write-allowed", root.path(), None).await;
    assert_eq!(fs::read(root.path().join("new")).unwrap(), b"fuera");
}

#[tokio::test]
async fn pathname_socket_denied() {
    let version = abi();
    assert!(
        !socket_protection_required(
            std::env::var_os("OMABOT_TEST_REQUIRE_LANDLOCK_SOCKET").as_deref()
        ) || version >= 9,
        "Landlock ABI {version}: se exige ABI 9 para proteger el socket Unix por ruta"
    );
    if require_abi(version, 9, "rechazo del socket Unix por ruta") {
        check_pathname_socket("connect-denied").await;
        eprintln!("VERIFICADO: Landlock ABI {version} rechazó la conexión al socket");
    }
}

fn socket_protection_required(value: Option<&std::ffi::OsStr>) -> bool {
    value == Some(std::ffi::OsStr::new("1"))
}

#[test]
fn pathname_socket_strict_mode_is_opt_in() {
    assert!(!socket_protection_required(None));
    assert!(!socket_protection_required(Some("0".as_ref())));
    assert!(socket_protection_required(Some("1".as_ref())));
}

#[tokio::test]
async fn pathname_socket_legacy_abi() {
    let version = abi();
    eprintln!("Landlock ABI {version} (compatibilidad del socket Unix por ruta)");
    if version >= 9 {
        eprintln!("OMITIDA: la prueba de compatibilidad requiere ABI inferior a 9");
        return;
    }
    check_pathname_socket("connect-allowed").await;
    eprintln!("VERIFICADO: Landlock ABI {version} no restringe la conexión al socket");
}

async fn check_pathname_socket(mode: &str) {
    let root = tempfile::tempdir().unwrap();
    let inside = root.path().join("inside");
    fs::create_dir(&inside).unwrap();
    // TMPDIR puede superar el tamaño de sun_path. El hijo se conecta por
    // ruta relativa, sin cambiar el directorio de trabajo del proceso de test.
    let dir = fs::File::open(root.path()).unwrap();
    let _listener = UnixListener::bind(format!("/proc/self/fd/{}/sock", dir.as_raw_fd()))
        .unwrap_or_else(|error| {
            panic!("el entorno no permite preparar el socket Unix de control sin Landlock: {error}")
        });
    run("connect-allowed", root.path(), None).await;
    run(mode, root.path(), Some(&inside)).await;
}

fn denied(error: io::Error) {
    assert_eq!(error.raw_os_error(), Some(libc::EACCES), "{error}");
}

#[test]
#[ignore = "solo se ejecuta en el hijo lanzado por las pruebas de Landlock"]
fn landlock_child() {
    let mode = std::env::var("OMABOT_LANDLOCK_TEST_MODE").unwrap();
    let root = PathBuf::from(std::env::var_os("OMABOT_LANDLOCK_TEST_DIR").unwrap());
    match mode.as_str() {
        "write-denied" => {
            fs::write(root.join("inside/new"), "dentro").unwrap();
            denied(fs::write(root.join("other-bot/new"), "ajeno").unwrap_err());
            denied(fs::write(root.join("new"), "fuera").unwrap_err());
            denied(fs::write(root.join("existing"), "fuera").unwrap_err());
            denied(fs::remove_file(root.join("existing")).unwrap_err());
            let record = root.join(".boot-run-0123456789abcdef");
            denied(fs::write(&record, "sustituto").unwrap_err());
            denied(fs::remove_file(record).unwrap_err());
            denied(fs::write(root.join(".boot-run-abcdef0123456789"), "falso").unwrap_err());
        }
        "write-allowed" => {
            fs::write(root.join("inside/new"), "dentro").unwrap();
            fs::write(root.join("new"), "fuera").unwrap();
        }
        "connect-allowed" => {
            UnixStream::connect("sock").unwrap();
        }
        "connect-denied" => {
            denied(UnixStream::connect("sock").unwrap_err());
            // Constancia para quien la ejecute a mano: sin ella, el hijo no llegó a intentarlo.
            eprintln!("HIJO: conexión al socket rechazada");
        }
        _ => panic!("modo de prueba no válido"),
    }
}
