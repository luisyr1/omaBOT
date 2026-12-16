#![cfg(target_os = "linux")]

use std::{
    io::Write as _,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        net::UnixListener,
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};

use omabot_engines::LandlockPath;
use omabot_engines::{EngineLandlock, Execution, Turn};
use std::os::unix::fs::MetadataExt;
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

#[path = "support/landlock_socket.rs"]
mod landlock_socket;

fn abi() -> libc::c_long {
    // SAFETY: con la opción de consulta no se leen atributos.
    unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u64>(),
            0_usize,
            1_u32,
        )
    }
}

fn skip(reason: &str) {
    // Visible también cuando el ejecutor de pruebas captura la salida.
    let mut stderr = std::io::stderr().lock();
    writeln!(stderr, "OMITIDA (Landlock): {reason}").unwrap();
}

fn policy(socket: &Path, writable_dirs: Vec<PathBuf>) -> EngineLandlock {
    let (dev, ino) = socket
        .symlink_metadata()
        .map(|m| (m.dev(), m.ino()))
        .unwrap_or_default();
    EngineLandlock {
        launcher: env!("CARGO_BIN_EXE_omabotd").into(),
        tools_socket: LandlockPath::published_socket(socket.into(), dev, ino),
        writable_dirs: writable_dirs
            .iter()
            .map(|p| LandlockPath::open_directory(p).unwrap())
            .collect(),
        launch_temp: None,
    }
}

async fn run(command: Command, landlock: Option<EngineLandlock>) -> std::io::Result<Output> {
    let turn = Turn {
        landlock,
        ..Default::default()
    };
    // Sin etiqueta se prueba la ruta de grupo sin tocar el gestor systemd del usuario.
    let (mut command, execution) = Execution::prepare_engine(command, &turn, true).await?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (mut child, mut group) = execution.spawn(command)?;
    timeout(Duration::from_secs(10), async {
        if let Err(error) = child.stdin.take().unwrap().write_all(b"entrada\n").await {
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        }
        group.wait(&mut child).await?;
        group.disarm();
        child.wait_with_output().await
    })
    .await
    .expect("el motor ficticio no salió a tiempo")
}

fn fake_shell(cwd: &Path, script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .env_clear()
        .env("FICTICIO", "entorno literal")
        .current_dir(cwd)
        .args(["-c", script, "motor", "--literal"])
        .arg(std::ffi::OsString::from_vec(vec![b'x', 0xff]));
    command
}

fn fixture() -> tempfile::TempDir {
    // TMPDIR puede estar muy anidado en un worktree y superar el límite de sockaddr_un.
    tempfile::tempdir_in("/tmp").unwrap()
}

fn socket_inode(dir: &Path) -> PathBuf {
    let path = dir.join("omabot.sock.mcp");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: el nombre es válido y termina en NUL. No hace falta escuchar para
    // probar las reglas de escritura, basta un inodo del tipo correcto.
    let rc = unsafe { libc::mknod(name.as_ptr(), libc::S_IFSOCK | 0o600, 0) };
    assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
    path
}

#[tokio::test]
async fn disabled_preserves_direct_launch() {
    let dir = fixture();
    let mut command = fake_shell(
        dir.path(),
        r#"read -r word
        printf '%s|%s|%s|%s|%s' "$word" "$FICTICIO" "$1" "$2" "$TMPDIR"
        echo mensaje >&2
        touch escrito
        exit 37"#,
    );
    command.env("TMPDIR", "/temporal-ficticio");
    let output = run(command, None).await.unwrap();
    assert_eq!(output.status.code(), Some(37));
    assert_eq!(
        output.stdout,
        b"entrada|entorno literal|--literal|x\xff|/temporal-ficticio"
    );
    assert_eq!(output.stderr, b"mensaje\n");
    assert!(dir.path().join("escrito").exists());
}

#[tokio::test]
async fn launch_temp_overrides_tmpdir_and_limits_writes_to_its_exact_root() {
    let version = abi();
    if version < 9 {
        skip(&format!(
            "se necesita ABI 9, consulta de ABI devolvió {version}"
        ));
        return;
    }
    let dir = fixture();
    let own = omabot_engines::LaunchTemp::create_managed(dir.path()).unwrap();
    let other = omabot_engines::LaunchTemp::create_managed(dir.path()).unwrap();
    let own_path = own.root().path().to_owned();
    let common = own_path.parent().unwrap();
    // En el worktree de desarrollo y /tmp los dispositivos pueden ser distintos.
    let task = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let attachment = dir.path().join("adjunto");
    std::fs::write(&attachment, "archivo ficticio").unwrap();
    if dir.path().metadata().unwrap().dev() != task.path().metadata().unwrap().dev() {
        eprintln!("Temporal y worktree en dispositivos distintos");
    }
    let mut policy = policy(
        &socket_inode(dir.path()),
        vec![own_path.clone(), task.path().to_owned()],
    );
    policy.launch_temp = Some(std::sync::Arc::new(own));
    let mut command = fake_shell(
        task.path(),
        r#"
        test "$TMPDIR" = "$PROPIO" || exit 21
        cat "$ADJUNTO" > "$TMPDIR/permitido" || exit 22
        if touch "$AJENO/denegado"; then exit 23; fi
        if touch "$PADRE/denegado"; then exit 24; fi
        cp "$TMPDIR/permitido" resultado || exit 25
        exit 0
    "#,
    );
    command
        .env("TMPDIR", other.root().path())
        .env("AJENO", other.root().path())
        .env("PADRE", common)
        .env("ADJUNTO", &attachment)
        .env("PROPIO", &own_path);
    let output = run(command, Some(policy)).await.unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(own_path.join("permitido").exists());
    assert!(!other.root().path().join("denegado").exists());
    assert!(!common.join("denegado").exists());
    assert_eq!(
        std::fs::read_to_string(task.path().join("resultado")).unwrap(),
        "archivo ficticio"
    );
}

fn sockets(dir: &Path) -> Option<(UnixListener, UnixListener)> {
    let main = match UnixListener::bind(dir.join("omabot.sock")) {
        Ok(main) => main,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            skip(&format!(
                "el entorno no permite preparar sockets Unix de control: {e}"
            ));
            return None;
        }
        Err(e) => panic!("no se pudo crear el socket ficticio: {e}"),
    };
    let tools = UnixListener::bind(dir.join("omabot.sock.mcp")).unwrap();
    for socket in [&main, &tools] {
        UnixStream::connect(socket.local_addr().unwrap().as_pathname().unwrap()).unwrap();
    }
    Some((main, tools))
}

#[tokio::test]
async fn enabled_limits_motor_and_descendants() {
    let version = abi();
    if version < 9 {
        skip(&format!(
            "se necesita ABI 9, consulta de ABI devolvió {version}"
        ));
        return;
    }
    let dir = fixture();
    let socket = socket_inode(dir.path());
    let cwd = dir.path().join("turno");
    std::fs::create_dir(&cwd).unwrap();
    let launcher = policy(&socket, vec![cwd.clone()]);
    let command = fake_shell(
        &cwd,
        r#"set -eu
        read -r word
        printf '%s|%s|%s|%s' "$word" "$FICTICIO" "$1" "$2"
        echo mensaje >&2
        echo permitido > directo
        echo nulo > /dev/null
        if (echo prohibido > ../fuera) 2>/dev/null; then exit 90; fi
        /bin/sh -ec 'echo permitido > hijo; if (echo prohibido > ../fuera) 2>/dev/null; then exit 91; fi'
        exit 38"#,
    );
    let output = run(command, Some(launcher)).await.unwrap();
    assert_eq!(
        output.status.code(),
        Some(38),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"entrada|entorno literal|--literal|x\xff");
    assert_eq!(output.stderr, b"mensaje\n");
    assert!(cwd.join("directo").exists() && cwd.join("hijo").exists());
    assert!(!dir.path().join("fuera").exists());
}

#[tokio::test]
async fn enabled_resolves_only_the_tools_socket() {
    let version = abi();
    if version < 9 {
        skip(&format!(
            "sockets Unix: se necesita ABI 9, consulta de ABI devolvió {version}"
        ));
        return;
    }
    let dir = fixture();
    let Some((_main, _tools)) = sockets(dir.path()) else {
        return;
    };
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.current_dir(dir.path()).env_clear().args([
        "--ignored",
        "--exact",
        "fake_socket_client",
    ]);
    // Aunque un directorio tenga permiso de escritura, no concede conexión a sus sockets.
    let launcher = policy(
        &dir.path().join("omabot.sock.mcp"),
        vec![dir.path().to_owned()],
    );
    let output = run(command, Some(launcher)).await.unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("fake_socket_client ... ok"));
}

#[test]
#[ignore = "motor ficticio auxiliar: solo se ejecuta mediante el lanzador"]
fn fake_socket_client() {
    assert!(landlock_socket::only_tools(Path::new(".")));
    if std::env::var_os("PRUEBA_HIJO").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "fake_socket_client"])
            .env("PRUEBA_HIJO", "1")
            .status()
            .unwrap();
        assert!(status.success());
    }
}

#[tokio::test]
async fn insufficient_support_refuses_to_execute_motor() {
    let version = abi();
    if version >= 9 {
        skip(&format!(
            "rechazo por falta de soporte: el núcleo ofrece ABI {version}"
        ));
        return;
    }
    let dir = fixture();
    let socket = dir.path().join("herramientas.mcp");
    // Para llegar a la consulta de ABI basta un nodo con identidad estable.
    std::fs::File::create(&socket).unwrap();
    let output = run(
        fake_shell(dir.path(), "echo arrancado"),
        Some(policy(&socket, Vec::new())),
    )
    .await
    .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    if version < 0 {
        assert!(stderr.contains("Landlock no está disponible"), "{stderr}");
    } else {
        assert!(stderr.contains("se necesita Landlock ABI 9"), "{stderr}");
    }
}

#[tokio::test]
async fn enabled_without_roots_or_with_a_broken_rule() {
    let dir = fixture();
    let version = abi();
    if version < 9 {
        skip(&format!(
            "reglas con y sin raíces: se necesita ABI 9, consulta devolvió {version}"
        ));
        return;
    }
    let launcher = policy(&socket_inode(dir.path()), Vec::new());
    let result = run(
        fake_shell(
            dir.path(),
            r#"echo nulo > /dev/null || exit 90
        if (echo prohibido > arrancado) 2>/dev/null; then exit 91; fi"#,
        ),
        Some(launcher),
    )
    .await
    .unwrap();
    assert!(result.status.success(), "{result:?}");
    let not_dir = dir.path().join("no-es-directorio");
    std::fs::File::create(&not_dir).unwrap();
    let result = run(
        fake_shell(dir.path(), "echo arrancado"),
        Some(policy(&not_dir, Vec::new())),
    )
    .await
    .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("No se pudo iniciar el motor con Landlock")
    );
    assert!(!dir.path().join("arrancado").exists());
}

#[tokio::test]
async fn refuses_replaced_root_or_socket_before_and_after_preparation() {
    for socket_replaced in [false, true] {
        for after_prepare in [false, true] {
            let dir = fixture();
            let socket = dir.path().join("herramientas.mcp");
            std::fs::File::create(&socket).unwrap();
            let root = dir.path().join("raiz");
            std::fs::create_dir(&root).unwrap();
            let turn = Turn {
                landlock: Some(policy(&socket, vec![root.clone()])),
                ..Default::default()
            };
            let motor = || fake_shell(dir.path(), "echo arrancado");
            let prepared = if after_prepare {
                Some(
                    Execution::prepare_engine(motor(), &turn, true)
                        .await
                        .unwrap()
                        .0,
                )
            } else {
                None
            };
            let target = if socket_replaced { &socket } else { &root };
            std::fs::rename(target, dir.path().join("anterior")).unwrap();
            if socket_replaced {
                std::fs::File::create(&socket).unwrap();
            } else {
                std::fs::create_dir(target).unwrap();
            }
            if let Some(mut command) = prepared {
                let output = command.output().await.unwrap();
                assert!(!output.status.success());
                assert!(output.stdout.is_empty());
                assert!(String::from_utf8_lossy(&output.stderr).contains("cambió una ruta"));
            } else {
                let result = Execution::prepare_engine(motor(), &turn, true).await;
                let Err(error) = result else {
                    panic!("se readmitió una ruta sustituida");
                };
                assert!(error.to_string().contains("cambió una ruta"));
            }
        }
    }
}
