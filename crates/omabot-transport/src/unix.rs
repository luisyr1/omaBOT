//! Sockets Unix.

use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixSocket, UnixStream};

use crate::{LocalListener, LocalStream};

/// Conexiones pendientes de aceptar; el núcleo lo recorta a su máximo.
const BACKLOG: u32 = 1024;

/// Socket Unix a la escucha, con permisos `0600`.
#[derive(Debug)]
pub struct Listener {
    socket: UnixListener,
    node: Node,
    #[cfg(target_os = "linux")]
    controlled: bool,
}

/// Identidad del nodo para la limpieza. Solo la publicación controlada la entrega como
/// acreditación. Mientras el listener vive, el núcleo retiene el inodo al que está enlazado.
#[derive(Debug)]
struct Node {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

/// Socket que dejó en su ruta un proceso que ya no escucha.
#[derive(Debug)]
pub struct StaleSocket(Node);

impl StaleSocket {
    /// `None` si en `path` no hay nada. Es un error que haya algo que no sea un socket de
    /// `uid` sin nadie escuchando; en ningún caso se toca. No espera, ni siquiera si quien
    /// escucha tiene la cola llena. Necesita el contexto de un runtime de Tokio.
    pub fn find(path: &Path, uid: u32) -> io::Result<Option<Self>> {
        let taken = |why| Err(io::Error::new(io::ErrorKind::AlreadyExists, why));
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if !meta.file_type().is_socket() {
            return taken("ya existe y no es un socket");
        }
        if meta.uid() != uid {
            return taken("hay un socket de otro usuario");
        }
        let probe = UnixSocket::new_stream()?;
        match rustix::net::connect(&probe, &rustix::net::SocketAddrUnix::new(path)?) {
            Err(rustix::io::Errno::CONNREFUSED) => Ok(Some(Self(Node::new(path, &meta)))),
            Err(rustix::io::Errno::NOENT) => Ok(None),
            // Conectado, con la cola llena (EAGAIN) o de otro tipo (EPROTOTYPE): es de alguien.
            _ => taken("hay un socket en uso"),
        }
    }

    /// Lo borra si sigue siendo el que se encontró.
    pub fn remove(self) -> io::Result<()> {
        self.0.remove()
    }
}

impl Node {
    fn new(path: &Path, meta: &std::fs::Metadata) -> Self {
        Self {
            path: path.to_owned(),
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }

    fn read(path: &Path) -> io::Result<Self> {
        Ok(Self::new(path, &std::fs::symlink_metadata(path)?))
    }

    /// Borra el fichero si al comprobarlo sigue siendo el mismo; si ya no está o es otro, no toca
    /// nada. No es una barrera frente a otro proceso del mismo usuario: entre instancias de
    /// omaBOT, quien llama reserva antes el nombre.
    fn remove(&self) -> io::Result<()> {
        match Self::read(&self.path) {
            Ok(now) if (now.dev, now.ino) == (self.dev, self.ino) => {
                std::fs::remove_file(&self.path)
            }
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// Conexión por un socket Unix.
#[derive(Debug)]
pub struct Stream(UnixStream);

/// Descriptor (`SO_PEERPIDFD`) que el núcleo liga al proceso del par: aunque su PID se
/// reutilice, nunca identifica al sustituto.
#[cfg(target_os = "linux")]
pub type ProcessHandle = std::os::fd::OwnedFd;
/// Fuera de Linux no hay nada equivalente: nunca existe.
#[cfg(not(target_os = "linux"))]
pub type ProcessHandle = std::convert::Infallible;

/// Credenciales del otro extremo de una conexión (`SO_PEERCRED`).
#[derive(Debug)]
pub struct Peer {
    pub uid: u32,
    pub pid: Option<i32>,
    /// `None` si el sistema no lo da (Linux anterior a 6.5). Quien necesite saber qué proceso
    /// es tiene que negar entonces.
    pub process: Option<ProcessHandle>,
}

impl Listener {
    /// Identidad del nodo registrado al enlazar este listener, sin volver a mirar el nombre.
    #[cfg(target_os = "linux")]
    pub fn bound_node(&self) -> Option<(&Path, u64, u64)> {
        self.controlled
            .then_some((&self.node.path, self.node.dev, self.node.ino))
    }

    /// Publica sin reemplazar el destino. El llamante aporta un directorio
    /// privado recién creado en el mismo sistema de ficheros y conserva su guardián.
    #[cfg(target_os = "linux")]
    pub fn bind_controlled(path: &Path, private_staging: &Path) -> io::Result<Self> {
        Self::bind_controlled_with(path, private_staging, |_| Ok(()))
    }

    #[cfg(target_os = "linux")]
    fn bind_controlled_with(
        path: &Path,
        private_staging: &Path,
        before_accredit: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
        let dir = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(private_staging)?;
        if dir.metadata()?.permissions().mode() & 0o777 != 0o700 {
            return Err(io::Error::other(
                "el directorio de publicación no es privado",
            ));
        }
        // La dirección de bind debe caber aunque el directorio real tenga un nombre largo.
        let source = PathBuf::from(format!("/proc/self/fd/{}/s", dir.as_raw_fd()));
        let socket = UnixSocket::new_stream()?;
        restrict_before_bind(&socket)?;
        socket.bind(&source)?;
        let socket = socket.listen(BACKLOG)?.into_std()?;
        before_accredit(&source)?;
        let pinned = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(&source)?;
        check_private_metadata(&pinned.metadata()?)?;
        verify_listener(&socket, &pinned)?;
        let socket = UnixListener::from_std(socket)?;
        let node = publish_pinned(&pinned, &source, path)?;
        Ok(Self {
            socket,
            node,
            controlled: true,
        })
    }

    /// Crea `path`, lo comprueba con `check` y solo entonces escucha: hasta ese momento nadie
    /// puede conectarse. Si algo falla, retira el fichero que acaba de crear (ver [`Node::remove`]).
    fn bind_with(path: &Path, check: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<Self> {
        let socket = UnixSocket::new_stream()?;
        restrict_before_bind(&socket)?;
        socket.bind(path)?;
        let node = Node::read(path)?;
        match check(path).and_then(|()| socket.listen(BACKLOG)) {
            Ok(socket) => Ok(Self {
                socket,
                node,
                #[cfg(target_os = "linux")]
                controlled: false,
            }),
            Err(e) => {
                // El error que importa es el primero.
                let _ = node.remove();
                Err(e)
            }
        }
    }

    /// Borra el fichero del socket si sigue siendo el que creó `bind`. Las conexiones abiertas
    /// siguen; nuevas no llegan.
    pub fn remove_file(&self) -> io::Result<()> {
        self.node.remove()
    }
}

/// Solo acreditamos el descriptor si el listener recibe la prueba en una conexión
/// de este mismo proceso. No se entrega ninguna de estas conexiones al servidor.
#[cfg(target_os = "linux")]
fn verify_listener(
    listener: &std::os::unix::net::UnixListener,
    pinned: &std::fs::File,
) -> io::Result<()> {
    use std::{
        io::Read,
        os::fd::AsRawFd,
        time::{Duration, Instant},
    };

    let mut nonce = [0_u8; 32];
    // SAFETY: el búfer prestado tiene el tamaño indicado y vive durante la llamada.
    let len =
        unsafe { libc::getrandom(nonce.as_mut_ptr().cast(), nonce.len(), libc::GRND_NONBLOCK) };
    if len < 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != nonce.len() {
        return Err(io::Error::other(
            "no se pudo generar la prueba del listener",
        ));
    }
    let address = format!("/proc/self/fd/{}", pinned.as_raw_fd());
    let probe = UnixSocket::new_stream()?;
    rustix::net::connect(&probe, &rustix::net::SocketAddrUnix::new(address.as_str())?)?;
    let sent = rustix::net::send(&probe, &nonce, rustix::net::SendFlags::NOSIGNAL)?;
    if sent != nonce.len() {
        return Err(io::Error::other(
            "no se pudo enviar la prueba completa al listener",
        ));
    }

    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let peer = rustix::net::sockopt::socket_peercred(&stream)?;
                if peer.pid.as_raw_nonzero().get() as u32 == std::process::id() {
                    stream.set_nonblocking(true)?;
                    let mut received = [0; 32];
                    if stream.read_exact(&mut received).is_ok() && received == nonce {
                        return Ok(());
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "no se pudo acreditar el nodo del listener",
    ))
}

#[cfg(target_os = "linux")]
fn publish_pinned(pinned: &std::fs::File, source: &Path, path: &Path) -> io::Result<Node> {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    let node = Node::new(path, &pinned.metadata()?);
    let check = |path| {
        let current = Node::read(path)?;
        if (current.dev, current.ino) != (node.dev, node.ino) {
            return Err(io::Error::other(
                "cambió el nodo preparado para publicar el socket",
            ));
        }
        Ok(())
    };
    check(source)?;
    let fd_path = CString::new(format!("/proc/self/fd/{}", pinned.as_raw_fd()))?;
    let destination = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: las dos rutas son CStrings vivas. El descriptor prestado fija el nodo de origen.
    if unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            fd_path.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::AT_SYMLINK_FOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    check(path)?;
    Ok(node)
}

/// En Linux el fichero hereda en `bind` el modo del descriptor, menos lo que quite la `umask`: una
/// permisiva no le añade permisos. Así no hace falta cambiarla, que es de todo el proceso.
#[cfg(target_os = "linux")]
fn restrict_before_bind(socket: &UnixSocket) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: el descriptor está prestado y sigue abierto durante la llamada.
    if unsafe { libc::fchmod(socket.as_raw_fd(), 0o600) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
fn restrict_before_bind(_: &UnixSocket) -> io::Result<()> {
    Ok(())
}

/// Comprueba que el fichero es un socket `0600`. Fuera de Linux no puede nacer así: se restringe
/// aquí, antes de escuchar.
fn check_private(path: &Path) -> io::Result<()> {
    #[cfg(not(target_os = "linux"))]
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    check_private_metadata(&std::fs::symlink_metadata(path)?)
}

fn check_private_metadata(meta: &std::fs::Metadata) -> io::Result<()> {
    let mode = meta.permissions().mode() & 0o777;
    if meta.file_type().is_socket() && mode == 0o600 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("el socket no ha quedado privado (modo {mode:o}, se esperaba 600)"),
        ))
    }
}

impl LocalListener for Listener {
    type Stream = Stream;

    fn bind(path: &Path) -> io::Result<Self> {
        Self::bind_with(path, check_private)
    }

    async fn accept(&self) -> io::Result<Stream> {
        let (stream, _) = self.socket.accept().await?;
        Ok(Stream(stream))
    }
}

impl Stream {
    /// Dos extremos ya conectados entre sí, sin ruta. Para pruebas.
    pub fn pair() -> io::Result<(Self, Self)> {
        UnixStream::pair().map(|(a, b)| (Self(a), Self(b)))
    }
}

impl LocalStream for Stream {
    type Peer = Peer;
    type Reader = OwnedReadHalf;
    type Writer = OwnedWriteHalf;

    async fn connect(path: &Path) -> io::Result<Self> {
        UnixStream::connect(path).await.map(Self)
    }

    fn peer(&self) -> io::Result<Peer> {
        let cred = self.0.peer_cred()?;
        Ok(Peer {
            uid: cred.uid(),
            pid: cred.pid(),
            process: process_handle(&self.0),
        })
    }

    fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) {
        self.0.into_split()
    }
}

#[cfg(target_os = "linux")]
fn process_handle(stream: &UnixStream) -> Option<ProcessHandle> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let mut fd: libc::c_int = -1;
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: el socket está prestado y ambas salidas tienen el tamaño indicado.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERPIDFD,
            (&raw mut fd).cast(),
            &raw mut len,
        )
    };
    if result != 0 || fd < 0 {
        return None;
    }
    // SAFETY: SO_PEERPIDFD devuelve un descriptor nuevo propiedad del llamante.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    (len as usize == size_of::<libc::c_int>()).then_some(fd)
}

#[cfg(not(target_os = "linux"))]
fn process_handle(_: &UnixStream) -> Option<ProcessHandle> {
    None
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn publisher_refuses_a_replaced_staged_node() {
        let dir = TestDir::new();
        let staged = dir.socket();
        let public = staged.with_extension("public");
        let pinned = std::fs::File::create(&staged).unwrap();
        let pinned_meta = pinned.metadata().unwrap();
        let node = publish_pinned(&pinned, &staged, &public).unwrap();
        assert_eq!((node.dev, node.ino), (pinned_meta.dev(), pinned_meta.ino()));
        std::fs::remove_file(&public).unwrap();
        std::fs::rename(&staged, staged.with_extension("original")).unwrap();
        std::fs::File::create(&staged).unwrap();
        let error = publish_pinned(&pinned, &staged, &public).unwrap_err();
        assert!(error.to_string().contains("cambió el nodo"));
        assert!(!public.exists());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn publishes_a_connectable_socket_with_its_identity() {
        let dir = TestDir::new();
        let path = dir.socket();
        if !control_bind_available(&path) {
            return;
        }
        let staging = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(path.parent().unwrap())
            .unwrap();
        let listener = Listener::bind_controlled(&path, staging.path()).unwrap();
        let meta = path.symlink_metadata().unwrap();
        assert_eq!(
            listener.bound_node(),
            Some((path.as_path(), meta.dev(), meta.ino()))
        );
        let _client = Stream::connect(&path).await.unwrap();
        let original = listener.bound_node();
        std::fs::rename(&path, path.with_extension("anterior")).unwrap();
        std::fs::File::create(&path).unwrap();
        assert_eq!(listener.bound_node(), original);
        listener.remove_file().unwrap();
        assert!(path.exists());
    }

    #[cfg(target_os = "linux")]
    fn control_bind_available(path: &Path) -> bool {
        match Listener::bind(&path.with_extension("control")) {
            Ok(listener) => {
                listener.remove_file().unwrap();
                true
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                use std::io::Write;
                let mut stderr = io::stderr().lock();
                writeln!(
                    stderr,
                    "OMITIDA: no se pudo enlazar el socket Unix de prueba: {error}"
                )
                .unwrap();
                false
            }
            Err(error) => panic!("no se pudo enlazar el socket de control: {error}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn publisher_rejects_replacement_before_accreditation() {
        let dir = TestDir::new();
        let path = dir.socket();
        if !control_bind_available(&path) {
            return;
        }
        let staging = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(path.parent().unwrap())
            .unwrap();
        let mut replacement = None;
        let error = Listener::bind_controlled_with(&path, staging.path(), |source| {
            std::fs::rename(source, source.with_extension("anterior"))?;
            replacement = Some(Listener::bind(source)?);
            Ok(())
        })
        .expect_err("no se acredita un listener distinto");
        assert!(replacement.is_some());
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(!path.exists());
    }

    /// Directorio en el `TMPDIR` aislado de las pruebas, con una ruta corta: la de un socket no
    /// puede pasar de unos 100 bytes y la de `TMPDIR` puede ser más larga.
    struct TestDir {
        dir: tempfile::TempDir,
        #[cfg(target_os = "linux")]
        handle: std::fs::File,
    }

    impl TestDir {
        fn new() -> Self {
            let dir = tempfile::Builder::new()
                .prefix("omabot-")
                .tempdir()
                .unwrap();
            Self {
                #[cfg(target_os = "linux")]
                handle: std::fs::File::open(dir.path()).unwrap(),
                dir,
            }
        }

        fn socket(&self) -> PathBuf {
            #[cfg(target_os = "linux")]
            let dir = {
                use std::os::fd::AsRawFd;
                assert!(self.dir.path().is_dir());
                PathBuf::from(format!("/proc/self/fd/{}", self.handle.as_raw_fd()))
            };
            #[cfg(not(target_os = "linux"))]
            let dir = self.dir.path();
            dir.join("t.sock")
        }
    }

    /// Solo en Linux: en otros Unix `check_private` lo vuelve a restringir.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_socket_that_is_not_private_never_listens_and_is_removed() {
        let dir = TestDir::new();
        let path = dir.socket();
        let err = Listener::bind_with(&path, |path| {
            // Ya existe, pero todavía no admite a nadie.
            let err = std::os::unix::net::UnixStream::connect(path).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused);
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
            check_private(path)
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let err = std::fs::symlink_metadata(&path).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn only_its_own_file_is_removed() {
        let dir = TestDir::new();
        let path = dir.socket();

        // Al fallar el arranque, lo que otro haya puesto en la ruta se queda.
        Listener::bind_with(&path, |path| {
            std::fs::remove_file(path)?;
            std::fs::write(path, "ajeno")?;
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap_err();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ajeno");
        std::fs::remove_file(&path).unwrap();

        let old = Listener::bind(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let new = Listener::bind(&path).unwrap();
        #[cfg(target_os = "linux")]
        assert!(old.bound_node().is_none() && new.bound_node().is_none());
        old.remove_file().unwrap();
        Stream::connect(&path).await.unwrap();
        new.remove_file().unwrap();
        assert!(std::fs::symlink_metadata(&path).is_err());
        new.remove_file().expect("si ya no está, no es un error");
    }

    /// Sin nada que lo corrija después, el modo que se ve al comprobarlo es el de nacimiento.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_socket_is_born_private_even_with_permissive_umask() {
        // Cambiar la umask en un hijo evita tocar la de las pruebas paralelas.
        const CHILD: &str = "OMABOT_TEST_SOCKET_UMASK_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new("sh")
                .args(["-c", r#"umask 000; exec "$@""#, "sh"])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "unix::tests::the_socket_is_born_private_even_with_permissive_umask",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}"
            );
            return;
        }
        let dir = TestDir::new();
        let mut born = None;
        Listener::bind_with(&dir.socket(), |path| {
            born = Some(std::fs::symlink_metadata(path)?.permissions().mode() & 0o777);
            Ok(())
        })
        .unwrap();
        assert_eq!(born, Some(0o600));
    }

    #[tokio::test]
    async fn the_socket_is_private_and_tells_who_connects() {
        let dir = TestDir::new();
        let path = dir.socket();
        let listener = Listener::bind(&path).unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            Listener::bind(&path).unwrap_err().kind(),
            io::ErrorKind::AddrInUse,
            "no pisa uno que ya existe"
        );

        let client = Stream::connect(&path).await.unwrap();
        let server = listener.accept().await.unwrap();
        let peer = server.peer().unwrap();
        assert_eq!(peer.uid, meta.uid());
        assert_eq!(peer.pid, Some(std::process::id() as i32));
        // Con un núcleo anterior a 6.5 no hay descriptor.
        #[cfg(target_os = "linux")]
        if let Some(handle) = &peer.process {
            use std::os::fd::AsRawFd;
            let info = format!("/proc/self/fdinfo/{}", handle.as_raw_fd());
            let info = std::fs::read_to_string(info).unwrap();
            let pid = info.lines().find_map(|l| l.strip_prefix("Pid:")).unwrap();
            assert_eq!(pid.trim(), std::process::id().to_string());
        }

        let (mut read, _keep) = server.into_split();
        let (client_read, mut write) = client.into_split();
        write.write_all(b"hola\n").await.unwrap();
        drop((client_read, write));
        let mut got = String::new();
        read.read_to_string(&mut got).await.unwrap();
        assert_eq!(got, "hola\n");
    }
}
