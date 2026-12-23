//! Un programa del sistema ejecutado fuera del servicio (#1648).
//!
//! `NoNewPrivileges` anula el setuid y el setgid de todo lo que cuelga del daemon, y dentro de su
//! espacio de nombres de usuario el núcleo tampoco los aplica. `/usr/bin/op` es setgid, y con ese
//! grupo lo reconoce la app de 1Password. Se pide al gestor de usuario que ejecute este mismo
//! programa como `omabotd outside-run` en una unidad propia; él lanza el programa y devuelve
//! su salida.
//!
//! El canal es un socket abstracto del daemon al que se conecta el ayudante. **No se usa
//! `systemd-run --pipe`**: pasa los descriptores por el bus de sesión, y otro proceso del usuario
//! que lo espíe recibe una copia. Aquí por el bus solo van un nombre aleatorio, un PID y un
//! instante de arranque. El programa, sus argumentos y su entorno viajan por el socket.
//!
//! - El ayudante solo habla con el proceso que abrió el socket (lo dice el núcleo) y solo si es
//!   el daemon que lo pidió. Una conexión que no sea del proceso principal de
//!   su unidad se cierra sin leerla.
//! - La salida del programa va por un par de sockets, que no se puede reabrir desde `/proc`, y el
//!   ayudante no admite que lo lean ni lo depuren.
//! - Al cerrarse el socket, por cancelación, plazo o muerte del daemon, el ayudante mata el grupo y
//!   sale, y el gestor mata lo que quede en la unidad. [`MAX_LIFE_SECS`] es el último recurso.
//!
//! No es una frontera frente a otro proceso del mismo usuario, que puede ponerle un complemento a
//! la unidad o ejecutar el programa por su cuenta (ADR 0007).

use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, OwnedFd},
        linux::net::SocketAddrExt,
        unix::{
            net::{SocketAddr, UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Lo que se espera a que el gestor arranque el ayudante y este se conecte.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Plazo del ayudante para recibir el encargo, que ya está escrito cuando se conecta.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Tope del gestor. Quien llama corta antes.
const MAX_LIFE_SECS: u32 = 90;
const MAX_REQUEST: usize = 64 * 1024;
const CHUNK: usize = 64 * 1024;
/// Lo único que ejecuta el ayudante, con estas variables y las órdenes de [`allowed`].
const PROGRAM: &str = "/usr/bin/op";
const VARIABLES: &[&str] = &[
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
];

const DONE: u8 = 0;
const FAILED: u8 = 1;
const NOT_STARTED: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    NotInstalled,
    /// Terminó con error.
    Failed,
    /// Sin gestor de usuario, sin respuesta o con demasiada salida.
    Unavailable,
}

/// Lo que escribió un programa que terminó bien. Antes de saberlo no se entrega nada.
pub(crate) struct Output {
    pub(crate) data: Vec<u8>,
    /// Escribió algo por la salida de error. El texto no sale del ayudante.
    pub(crate) complained: bool,
}

#[derive(Serialize, Deserialize)]
struct Request {
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, OsString)>,
}

/// ¿Perdería aquí un programa los privilegios de su setuid o setgid?
pub(crate) fn needed() -> bool {
    no_new_privileges(&std::fs::read_to_string("/proc/self/status").unwrap_or_default())
        || omabot_engines::outside_is_hidden()
}

fn no_new_privileges(status: &str) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("NoNewPrivs:"))
        .is_some_and(|value| value.trim() != "0")
}

// ───────────────────────────── En el daemon ─────────────────────────────

/// Ejecuta `program` fuera del servicio, sin shell y solo con `env`, y devuelve su salida, de
/// `limit` bytes como mucho. Soltar el futuro lo mata todo. Si falla no hay otro camino: ni tuberías
/// por el bus ni ejecutarlo dentro.
pub(crate) async fn run(
    program: &Path,
    args: &[&str],
    env: Vec<(String, OsString)>,
    limit: usize,
) -> Result<Output, Failure> {
    if std::fs::metadata(program).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Err(Failure::NotInstalled);
    }
    let request = Request {
        program: program.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env,
    };
    let mut stream = match tokio::time::timeout(START_TIMEOUT, start()).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            tracing::warn!("no se pudo ejecutar un programa fuera del servicio: {error}");
            return Err(Failure::Unavailable);
        }
        Err(_) => {
            tracing::warn!("el gestor de usuario no ha ejecutado a tiempo el ayudante");
            return Err(Failure::Unavailable);
        }
    };
    exchange(&mut stream, &request, limit)
        .await
        .unwrap_or(Err(Failure::Unavailable))
}

/// ¿Podría el gestor de usuario ejecutar algo por el daemon? No lanza ningún programa.
pub(crate) async fn available() -> bool {
    let request = Request {
        program: PathBuf::new(),
        args: Vec::new(),
        env: Vec::new(),
    };
    let ask = async { exchange(&mut start().await?, &request, 0).await };
    matches!(
        tokio::time::timeout(START_TIMEOUT, ask).await,
        Ok(Ok(Ok(_)))
    )
}

async fn start() -> io::Result<tokio::net::UnixStream> {
    let id = uuid::Uuid::now_v7().simple().to_string();
    let name = format!("omabot-{id}");
    let listener = UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name)?)?;
    listener.set_nonblocking(true)?;
    let listener = tokio::net::UnixListener::from_std(listener)?;
    let me = std::process::id() as i32;
    let unit = format!("omabot-ayudante-{me}-{id}.service");
    let mut command = omabot_engines::user_manager_start()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "falta systemd-run del sistema"))?;
    command
        .arg(format!("--unit={unit}"))
        .arg("--description=omaBOT: ayudante")
        .args(["-p", "Type=exec", "-p", "LimitCORE=0"])
        .args(["-p", "StandardInput=null"])
        .args(["-p", "StandardOutput=null", "-p", "StandardError=null"])
        // Al salir el ayudante, el gestor mata sin aviso lo que quede en la unidad.
        .args(["-p", "KillMode=control-group", "-p", "KillSignal=SIGKILL"])
        .arg("-p")
        .arg(format!("RuntimeMaxSec={MAX_LIFE_SECS}"))
        .arg("-p")
        .arg("UnsetEnvironment=LD_PRELOAD LD_AUDIT LD_LIBRARY_PATH GLIBC_TUNABLES")
        .arg("--")
        // El programa que está en marcha, aunque una actualización ya lo haya sustituido.
        .arg(format!("/proc/{me}/exe"))
        .args(HELPER_ARGS)
        .args([&name, &me.to_string(), &start_ticks(me)?.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut runner = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    let mut launched = false;
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if from_unit(&stream, &unit).await {
                    return Ok(stream);
                }
            }
            status = runner.wait(), if !launched => {
                if !status?.success() {
                    return Err(io::Error::other("el gestor de usuario lo ha rechazado"));
                }
                launched = true;
            }
        }
    }
}

/// ¿Es quien se conecta el proceso principal de esa unidad? No basta con que esté en ella: otro del
/// mismo usuario puede entrar en su grupo de control mientras el ayudante está parado.
async fn from_unit(stream: &tokio::net::UnixStream, unit: &str) -> bool {
    let Ok(peer) = stream.peer_cred() else {
        return false;
    };
    peer.uid() == rustix::process::geteuid().as_raw()
        && peer.pid().is_some()
        && peer.pid().map(|pid| pid as u32) == main_pid(unit).await
}

/// El proceso principal que ha arrancado el gestor de usuario para `unit`.
async fn main_pid(unit: &str) -> Option<u32> {
    let bus = zbus::Connection::session().await.ok()?;
    let manager = "org.freedesktop.systemd1";
    let path: zbus::OwnedObjectPath = zbus::Proxy::new(
        &bus,
        manager,
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )
    .await
    .ok()?
    .call("GetUnit", &(unit,))
    .await
    .ok()?;
    zbus::Proxy::new(&bus, manager, path, "org.freedesktop.systemd1.Service")
        .await
        .ok()?
        .get_property("MainPID")
        .await
        .ok()
        .filter(|pid| *pid != 0)
}

/// Encargo y salida: bloques con su longitud delante, uno vacío al acabar, el resultado y si se quejó.
async fn exchange(
    stream: &mut tokio::net::UnixStream,
    request: &Request,
    limit: usize,
) -> io::Result<Result<Output, Failure>> {
    let request = serde_json::to_vec(request)?;
    stream.write_u32(request.len() as u32).await?;
    stream.write_all(&request).await?;
    let mut data = Vec::new();
    loop {
        let size = stream.read_u32().await? as usize;
        if size == 0 {
            break;
        }
        if size > CHUNK || data.len() + size > limit {
            return Ok(Err(Failure::Unavailable));
        }
        let start = data.len();
        data.resize(start + size, 0);
        stream.read_exact(&mut data[start..]).await?;
    }
    let result = stream.read_u8().await?;
    let complained = stream.read_u8().await? != 0;
    Ok(match result {
        DONE => Ok(Output { data, complained }),
        FAILED => Err(Failure::Failed),
        _ => Err(Failure::Unavailable),
    })
}

fn start_ticks(pid: i32) -> io::Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    // El nombre va entre paréntesis y puede llevar espacios. El arranque es el campo 22.
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19)?.parse().ok())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

// ───────────────────────────── En el ayudante ─────────────────────────────

#[cfg(not(test))]
const HELPER_ARGS: &[&str] = &["outside-run"];
/// En las pruebas el programa en marcha es el de pruebas, que trata lo que sigue como filtros.
#[cfg(test)]
const HELPER_ARGS: &[&str] = &[
    "--exact",
    "--nocapture",
    "outside_run::tests::helper_process",
];

/// `omabotd outside-run SOCKET PID ARRANQUE`. Solo hace el encargo del daemon que lo pidió.
pub fn serve_outside_run(args: &[OsString]) -> ExitCode {
    // Ni volcados ni que otro proceso del usuario lea su memoria o sus descriptores. Y que el
    // instalador, que busca por nombre, no lo tome por el daemon.
    // SAFETY: solo cambian atributos de este proceso; el nombre es una cadena estática.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"omabot-fuera".as_ptr());
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
    // Un corte del daemon es lo normal al cancelar. Salir con error solo ensuciaría el diario.
    let _ = serve(args);
    ExitCode::SUCCESS
}

fn serve(args: &[OsString]) -> io::Result<()> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let [name, pid, start] = args else {
        return Err(invalid());
    };
    let number = |text: &OsString| text.to_str().and_then(|text| text.parse::<u64>().ok());
    let pid = number(pid)
        .and_then(|pid| i32::try_from(pid).ok())
        .ok_or_else(invalid)?;
    let start = number(start).ok_or_else(invalid)?;
    let name = name.to_str().ok_or_else(invalid)?;
    let mut stream = UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?)?;
    let peer = rustix::net::sockopt::socket_peercred(&stream)?;
    if peer.uid != rustix::process::geteuid()
        || peer.pid.as_raw_nonzero().get() != pid
        || start_ticks(pid)? != start
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > MAX_REQUEST {
        return Err(invalid());
    }
    let mut request = vec![0; size];
    stream.read_exact(&mut request)?;
    let request: Request = serde_json::from_slice(&request)?;
    // Sin programa: solo se comprueba que se puede llegar hasta aquí.
    if request.program.as_os_str().is_empty() {
        return finish(&mut stream, DONE, false);
    }
    // Las pruebas ejecutan un programa falso con sus propias órdenes.
    if !cfg!(test) && !allowed(&request) {
        return Err(invalid());
    }
    // Sockets y no una tubería: `/proc/<pid>/fd` no deja reabrirlos.
    let (output, theirs) = UnixStream::pair()?;
    let (errors, their_errors) = UnixStream::pair()?;
    let mut command = Command::new(&request.program);
    command
        .args(&request.args)
        .env_clear()
        .envs(request.env)
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(theirs)))
        .stderr(Stdio::from(OwnedFd::from(their_errors)));
    let spawned = command.spawn();
    // `command` retiene los otros extremos: sin soltarlos no se vería el final de la salida.
    drop(command);
    let Ok(mut child) = spawned else {
        return finish(&mut stream, NOT_STARTED, false);
    };
    let relayed = relay(&mut stream, output, errors, &mut child);
    // Hasta aquí no se ha recogido al líder, así que su grupo no puede ser de otro.
    // SAFETY: `kill` no recibe punteros; el grupo es el que se acaba de crear.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let status = child.wait()?;
    let complained = relayed?;
    let result = if status.success() { DONE } else { FAILED };
    finish(&mut stream, result, complained)
}

/// Las dos listas de `password_manager.rs`, que solo dan metadatos. Leer un campo queda fuera: no
/// se añade aquí sin decidir antes cómo viaja una contraseña.
fn allowed(request: &Request) -> bool {
    let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
    let known = match args[..] {
        ["account", "list", "--format=json"] => true,
        [
            "item",
            "list",
            "--account",
            account,
            "--categories",
            "Login",
            "--format=json",
            "--cache=false",
        ] => account.len() == 26 && account.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        _ => false,
    };
    known
        && request.program == Path::new(PROGRAM)
        && request
            .env
            .iter()
            .all(|(name, _)| VARIABLES.contains(&name.as_str()))
}

fn finish(stream: &mut UnixStream, result: u8, complained: bool) -> io::Result<()> {
    stream.write_all(&[0, 0, 0, 0, result, u8::from(complained)])
}

/// Pasa la salida al daemon hasta que el programa la cierra y termina. Error si el daemon se va.
/// Devuelve si escribió algo por la salida de error, que se descarta.
fn relay(
    stream: &mut UnixStream,
    mut output: UnixStream,
    mut errors: UnixStream,
    child: &mut Child,
) -> io::Result<bool> {
    let mut chunk = vec![0; 4 + CHUNK];
    let (mut open, mut errors_open, mut complained) = (true, true, false);
    loop {
        // Antes de mirar: lo que escribiera al terminar ya está en los sockets.
        let finished = !open && exited(child)?;
        let watch = |fd: i32, open: bool| libc::pollfd {
            // Un descriptor negativo se ignora.
            fd: if open { fd } else { -1 },
            events: libc::POLLIN,
            revents: 0,
        };
        let mut watched = [
            watch(stream.as_raw_fd(), true),
            watch(output.as_raw_fd(), open),
            watch(errors.as_raw_fd(), errors_open),
        ];
        // Cerrada la salida solo falta que termine el programa, que no avisa por aquí.
        let wait = if open { -1 } else { 20 };
        // SAFETY: `watched` es una matriz viva de tres elementos.
        if unsafe { libc::poll(watched.as_mut_ptr(), 3, wait) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        // El daemon no envía nada más: cualquier novedad es que ha cerrado.
        if watched[0].revents != 0 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if watched[2].revents != 0 {
            errors_open = errors.read(&mut chunk[4..])? != 0;
            complained |= errors_open;
        }
        if watched[1].revents != 0 {
            let size = output.read(&mut chunk[4..])?;
            open = size != 0;
            if open {
                chunk[..4].copy_from_slice(&(size as u32).to_be_bytes());
                stream.write_all(&chunk[..4 + size])?;
            }
        }
        if finished && watched[2].revents == 0 {
            return Ok(complained);
        }
    }
}

/// ¿Ha terminado? Sin recogerlo, para que su número siga siendo suyo.
fn exited(child: &Child) -> io::Result<bool> {
    // SAFETY: `info` es una estructura de salida válida, que cero inicializa.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if libc::waitid(libc::P_PID, child.id(), &mut info, options) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.si_pid() != 0)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::service_test::{self, systemctl};

    const SECRET: &str = "identificador-que-no-debe-salir";
    const LIMIT: usize = 4 * 1024 * 1024;

    /// No es una prueba: es el ayudante cuando lo lanza `start` desde este programa.
    #[test]
    fn helper_process() {
        let args: Vec<_> = std::env::args_os().collect();
        if let Some(at) = args.iter().position(|arg| arg == HELPER_ARGS[2])
            && args.len() == at + 4
        {
            let _ = serve_outside_run(&args[at + 1..]);
            std::process::exit(0);
        }
    }

    #[test]
    fn reads_the_kernel_fields() {
        assert!(no_new_privileges("Name:\tx\nNoNewPrivs:\t1\n"));
        assert!(!no_new_privileges("NoNewPrivs:\t0\n"));
        assert!(!no_new_privileges(""));
        assert!(start_ticks(std::process::id() as i32).unwrap() > 0);
    }

    #[test]
    fn only_the_two_listings_are_served() {
        let request = |program: &str, args: &str, variable: &str| Request {
            program: program.into(),
            args: args.split(' ').map(str::to_owned).collect(),
            env: vec![(variable.to_owned(), "x".into())],
        };
        let account = "a1".repeat(13);
        let items =
            format!("item list --account {account} --categories Login --format=json --cache=false");
        for args in ["account list --format=json", &items] {
            assert!(allowed(&request(PROGRAM, args, "HOME")), "{args}");
            assert!(!allowed(&request("/usr/bin/env", args, "HOME")));
            for variable in ["LD_PRELOAD", "OP_SESSION", "PATH", ""] {
                assert!(!allowed(&request(PROGRAM, args, variable)), "{variable}");
            }
        }
        for args in [
            "",
            "account list",
            "account list --format=json --debug",
            "read op://a/b/c",
            "item get x --format=json",
            &items.replace(&account, "--debug"),
            &items.replace("Login", "Password"),
        ] {
            assert!(!allowed(&request(PROGRAM, args, "HOME")), "{args}");
        }
    }

    /// Estar en la unidad no basta para hacerse pasar por el ayudante.
    #[tokio::test]
    async fn only_the_main_process_of_the_unit_is_the_helper() {
        let Some(dir) = service_test::shared_dir() else {
            return;
        };
        let name = format!("omabot-prueba-{}", uuid::Uuid::now_v7().simple());
        let unit = format!("{name}.service");
        let listener =
            UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
        listener.set_nonblocking(true).unwrap();
        let listener = tokio::net::UnixListener::from_std(listener).unwrap();
        let connect = r#"import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect("\0" + sys.argv[1]); time.sleep(30)"#;
        let script = dir.path().join("conecta.py");
        fs::write(&script, connect).unwrap();
        let line = format!("/usr/bin/python3 {} {name}", script.display());
        // Primero se conecta un hijo y después, el principal.
        let status = Command::new("systemd-run")
            .args([
                "--user",
                "--quiet",
                "--collect",
                "--unit",
                &unit,
                "/bin/sh",
                "-c",
            ])
            .arg(format!("{line} & /usr/bin/sleep 1; exec {line}"))
            .status()
            .unwrap();
        assert!(status.success());
        let mut seen = Vec::new();
        for _ in 0..2 {
            let accepted = tokio::time::timeout(Duration::from_secs(20), listener.accept());
            let (stream, _) = accepted.await.unwrap().unwrap();
            seen.push(from_unit(&stream, &unit).await);
        }
        systemctl(&["stop", &unit]);
        assert_eq!(seen, [false, true]);
    }

    /// El ayudante no entrega nada a quien no sea el daemon que lo pidió.
    #[test]
    fn the_helper_refuses_another_daemon() {
        let name = format!("omabot-prueba-{}", uuid::Uuid::now_v7().simple());
        let _listener =
            UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
        let me = std::process::id() as i32;
        let start = start_ticks(me).unwrap();
        for (pid, start) in [(1, start), (me, start + 1)] {
            let args = [name.clone(), pid.to_string(), start.to_string()].map(OsString::from);
            assert_eq!(
                serve(&args).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }

    #[test]
    fn a_setgid_program_keeps_its_privileges_from_the_service() {
        let Some(dir) = service_test::shared_dir() else {
            return;
        };
        service_test::run(
            "outside_run::tests::inside_the_service",
            &[
                ("OB_FUERA", dir.path().to_str().unwrap()),
                ("OB_PRUEBA_PRIVADA", "no-debe-llegar"),
            ],
            &[],
        );
    }

    #[tokio::test]
    #[ignore = "la ejecuta la anterior dentro del servicio"]
    async fn inside_the_service() {
        if !service_test::inside() {
            return;
        }
        let dir = PathBuf::from(std::env::var_os("OB_FUERA").unwrap());
        let program = dir.join("gestor-falso");
        fs::write(
            &program,
            r#"#!/bin/sh
case "$1" in
  estado) exec /usr/bin/grep NoNewPrivs: /proc/self/status ;;
  entorno) /usr/bin/env ;;
  justo) /usr/bin/head -c 4194304 /dev/zero ;;
  de-mas) /usr/bin/head -c 4194305 /dev/zero ;;
  queja) echo privado >&2; echo bien ;;
  falla) echo '[]'; exit 7 ;;
  espera) /usr/bin/setsid /usr/bin/sleep 60 & echo "$! $$" > "$2"; /usr/bin/sleep 60 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let op = |args: &'static [&'static str]| {
            let program = program.clone();
            async move {
                let env = vec![("HOME".to_owned(), OsString::from("/casa"))];
                run(&program, args, env, LIMIT)
                    .await
                    .map(|out| (out.data, out.complained))
            }
        };

        assert!(needed());
        assert!(available().await);
        // Lo que pasaba: colgando del daemon hereda la restricción.
        let direct = Command::new(&program).arg("estado").output().unwrap();
        assert_eq!(direct.stdout, b"NoNewPrivs:\t1\n");
        assert_eq!(op(&["estado"]).await.unwrap().0, b"NoNewPrivs:\t0\n");

        let env = String::from_utf8(op(&["entorno"]).await.unwrap().0).unwrap();
        for line in env.lines() {
            let name = line.split('=').next().unwrap();
            assert!(["HOME", "PWD", "SHLVL", "_"].contains(&name), "{line}");
        }
        assert!(env.contains("HOME=/casa"));
        assert_eq!(op(&["justo"]).await.unwrap().0.len(), LIMIT);
        assert_eq!(op(&["de-mas"]).await, Err(Failure::Unavailable));
        // Se sabe que se ha quejado, pero no qué ha dicho.
        assert_eq!(op(&["queja"]).await, Ok((b"bien\n".to_vec(), true)));
        assert_eq!(op(&["falla"]).await, Err(Failure::Failed));
        let missing = run(&dir.join("no-esta"), &[], Vec::new(), LIMIT).await;
        assert_eq!(missing.err(), Some(Failure::NotInstalled));

        // Cancelar mata también a quien se separó del grupo, y no queda la unidad.
        let pids = dir.join("pids");
        let args = ["espera", pids.to_str().unwrap(), SECRET];
        let me = std::process::id();
        let pattern = format!("omabot-ayudante-{me}-*");
        let units =
            || systemctl(&["list-units", "--all", "--no-legend", "--plain", &pattern]).unwrap();
        let waiting = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(run(&program, &args, Vec::new(), LIMIT), async {
                while !fs::read_to_string(&pids).is_ok_and(|text| text.ends_with('\n')) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let listed = units();
                assert_eq!(listed.lines().count(), 1, "{listed}");
                let unit = listed.split_whitespace().next().unwrap();
                let shown = systemctl(&["show", unit]).unwrap();
                assert!(shown.contains("StandardOutput=null"), "{shown}");
                assert!(
                    !shown.contains(SECRET) && !shown.contains("gestor-falso"),
                    "{shown}"
                );
                let pid = systemctl(&["show", "--property=MainPID", "--value", unit]).unwrap();
                assert!(fs::read_dir(format!("/proc/{}/fd", pid.trim())).is_err());
                let journal = Command::new("journalctl")
                    .args(["--user", "--no-pager", "--unit", unit])
                    .output();
                if let Ok(journal) = journal {
                    let journal = String::from_utf8_lossy(&journal.stdout);
                    assert!(!journal.contains(SECRET), "{journal}");
                }
            })
        })
        .await;
        assert!(waiting.is_err(), "tenía que seguir esperando");
        let alive = || {
            fs::read_to_string(&pids)
                .unwrap()
                .split_whitespace()
                .any(|pid| {
                    fs::read_to_string(format!("/proc/{pid}/stat"))
                        .is_ok_and(|stat| !stat.contains(") Z "))
                })
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive() || !units().is_empty() {
            assert!(Instant::now() < deadline, "quedan restos: {}", units());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
