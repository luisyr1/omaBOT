//! Atadura del par del socket, no una prueba de presencia humana (ADR 0007).
//!
//! Desde el servicio de usuario el daemon no puede leer los procesos de fuera de su espacio de
//! nombres. Para esos pregunta a un ayudante (`outside`), con las mismas comprobaciones.

use std::{io, path::PathBuf, sync::Arc, time::Duration};

use omabot_transport::ProcessHandle;
use tokio::{sync::oneshot, time::Instant};

#[cfg(target_os = "linux")]
mod outside;
#[cfg(target_os = "linux")]
pub use outside::serve_peer_images;

/// Lo que espera como mucho una petición a que se identifique a quien la hace, con todas las
/// preguntas que necesite.
#[cfg(target_os = "linux")]
const ANSWER_DEADLINE: Duration = outside::DEADLINE;
#[cfg(not(target_os = "linux"))]
const ANSWER_DEADLINE: Duration = Duration::from_secs(4);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProcessImage {
    pub(crate) start_ticks: u64,
    pub(crate) exe: PathBuf,
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

#[derive(Clone)]
pub(crate) struct PeerProcess {
    pid: i32,
    anchor: ProcessAnchor,
    pub(crate) image: ProcessImage,
    /// A quién se pregunta por este proceso, si el daemon no lo puede leer.
    outside: Option<Arc<dyn Outside>>,
}

/// Lo que se comprueba de un proceso, leído de una vez.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Observation {
    image: ProcessImage,
    loader: bool,
    writable: bool,
}

impl Observation {
    /// Falla si el proceso cambia de programa mientras se lee.
    fn read(reader: &impl ProcessReader, pid: i32) -> io::Result<Self> {
        let image = reader.image(pid)?;
        let loader = reader.loader_environment(pid)?;
        let writable = reader.writable_executable(pid)?;
        if reader.image(pid)? != image {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            image,
            loader,
            writable,
        })
    }
}

/// Por qué no hay observación de un proceso de fuera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Miss {
    /// Nadie ha contestado: falta el gestor de usuario, tarda demasiado o hay demasiada cola.
    Unanswered,
    /// Se ha mirado y el proceso no se puede leer.
    Unreadable,
}

/// Quien lee los procesos que el daemon no puede. Preguntar no espera ni bloquea, y que se
/// cierre el canal vale como [`Miss::Unanswered`].
pub(crate) trait Outside: Send + Sync {
    fn ask(&self, pid: i32) -> oneshot::Receiver<Result<Observation, Miss>>;
}

/// Hasta cuándo espera una petición que llega ahora.
pub(crate) fn deadline() -> Instant {
    Instant::now() + ANSWER_DEADLINE
}

async fn answer(
    receiver: oneshot::Receiver<Result<Observation, Miss>>,
    until: Instant,
) -> Result<Observation, Miss> {
    match tokio::time::timeout_at(until, receiver).await {
        Ok(Ok(answer)) => answer,
        _ => Err(Miss::Unanswered),
    }
}

/// Lo que se sabe del par al aceptar su conexión.
pub(crate) enum Capture {
    Ready(PeerProcess),
    /// Preguntado fuera y sin respuesta todavía. Mientras tanto no autoriza nada.
    Pending(PendingPeer),
    Failed(Denial),
}

pub(crate) struct PendingPeer {
    pid: i32,
    anchor: ProcessAnchor,
    /// Arranque leído desde dentro al aceptar.
    start_ticks: u64,
    outside: Arc<dyn Outside>,
    receiver: oneshot::Receiver<Result<Observation, Miss>>,
}

impl From<Option<PeerProcess>> for Capture {
    fn from(process: Option<PeerProcess>) -> Self {
        process.map_or(Self::Failed(Denial::Unreadable), Self::Ready)
    }
}

impl PendingPeer {
    pub(crate) async fn settle(self, until: Instant) -> Capture {
        let image = match answer(self.receiver, until).await {
            Ok(seen) => seen.image,
            Err(miss) => return Capture::Failed(miss.into()),
        };
        // El ancla sigue siendo el mismo proceso y arrancó cuando se vio al aceptar: lo que se
        // ha leído fuera entre medias es suyo, no de otro que haya heredado su número.
        if self.anchor.pid() != Some(self.pid) || image.start_ticks != self.start_ticks {
            return Capture::Failed(Denial::Changed);
        }
        Capture::Ready(PeerProcess {
            pid: self.pid,
            anchor: self.anchor,
            image,
            outside: Some(self.outside),
        })
    }
}

/// Lo que se ve de un proceso al servir una petición: leído al momento por el daemon, o la
/// respuesta de fuera a una pregunta hecha después de recibirla.
pub(crate) enum View<'a, R> {
    Direct(&'a R),
    Outside(&'a R, Result<Observation, Miss>),
}

impl<'a, R: ProcessReader> View<'a, R> {
    pub(crate) async fn of(process: Option<PeerProcess>, direct: &'a R, until: Instant) -> Self {
        match process.and_then(|process| Some(process.outside?.ask(process.pid))) {
            Some(receiver) => Self::Outside(direct, answer(receiver, until).await),
            None => Self::Direct(direct),
        }
    }
}

impl<R: ProcessReader> ProcessReader for View<'_, R> {
    fn start_ticks(&self, pid: i32) -> io::Result<u64> {
        let (Self::Direct(direct) | Self::Outside(direct, _)) = self;
        direct.start_ticks(pid)
    }

    fn image(&self, pid: i32) -> io::Result<ProcessImage> {
        match self {
            Self::Direct(direct) => direct.image(pid),
            Self::Outside(_, seen) => Ok(seen.as_ref().map_err(|miss| miss.error())?.image.clone()),
        }
    }

    /// Siempre desde dentro. El ayudante no contesta si lo ve con otros números.
    fn daemon_executable(&self) -> io::Result<(u64, u64)> {
        let (Self::Direct(direct) | Self::Outside(direct, _)) = self;
        direct.daemon_executable()
    }

    fn loader_environment(&self, pid: i32) -> io::Result<bool> {
        match self {
            Self::Direct(direct) => direct.loader_environment(pid),
            Self::Outside(_, seen) => Ok(seen.as_ref().map_err(|miss| miss.error())?.loader),
        }
    }

    fn writable_executable(&self, pid: i32) -> io::Result<bool> {
        match self {
            Self::Direct(direct) => direct.writable_executable(pid),
            Self::Outside(_, seen) => Ok(seen.as_ref().map_err(|miss| miss.error())?.writable),
        }
    }
}

impl Miss {
    fn error(self) -> io::Error {
        match self {
            Self::Unanswered => io::ErrorKind::NotConnected.into(),
            Self::Unreadable => io::ErrorKind::PermissionDenied.into(),
        }
    }
}

impl From<Miss> for Denial {
    fn from(miss: Miss) -> Self {
        match miss {
            Miss::Unanswered => Self::Unattested,
            Miss::Unreadable => Self::Unreadable,
        }
    }
}

#[derive(Clone)]
enum ProcessAnchor {
    #[cfg(target_os = "linux")]
    Socket(std::sync::Arc<std::os::fd::OwnedFd>),
    #[cfg(test)]
    Fake(Option<i32>),
}

impl ProcessAnchor {
    fn pid(&self) -> Option<i32> {
        match *self {
            #[cfg(target_os = "linux")]
            Self::Socket(ref fd) => {
                use std::os::fd::AsRawFd;
                let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", fd.as_raw_fd()))
                    .ok()?;
                info.lines()
                    .find_map(|line| line.strip_prefix("Pid:"))?
                    .trim()
                    .parse()
                    .ok()
            }
            #[cfg(test)]
            Self::Fake(pid) => pid,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Denial {
    Unreadable,
    Unattested,
    Changed,
    DaemonExecutable,
    DeletedExecutable,
    LoaderEnvironment,
    WritableExecutable,
}

impl Denial {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unreadable => "no se pudo leer la identidad del proceso cliente",
            Self::Unattested => {
                "omaBOT no ha podido comprobar qué programa hace la petición. Vuelve a abrir omaBOT y, si sigue igual, ejecuta `omabot doctor`"
            }
            Self::Changed => "cambió la identidad del proceso cliente",
            Self::DaemonExecutable => "el ejecutable del cliente es omabotd",
            Self::DeletedExecutable => "el ejecutable del cliente está borrado",
            Self::LoaderEnvironment => "el cliente usa variables del cargador dinámico",
            Self::WritableExecutable => "el ejecutable del cliente es escribible por el usuario",
        }
    }
}

pub(crate) trait ProcessReader {
    /// Se puede leer de cualquier proceso, también desde el servicio.
    fn start_ticks(&self, pid: i32) -> io::Result<u64>;
    fn image(&self, pid: i32) -> io::Result<ProcessImage>;
    fn daemon_executable(&self) -> io::Result<(u64, u64)>;
    fn loader_environment(&self, pid: i32) -> io::Result<bool>;
    fn writable_executable(&self, pid: i32) -> io::Result<bool>;
}

impl PeerProcess {
    /// Proceso del par, con el descriptor que dio el transporte al aceptar. Sin él no hay
    /// atadura y no se puede verificar. No espera: si hay que preguntar fuera, lo deja pedido.
    pub(crate) fn from_peer(pid: Option<i32>, handle: Option<ProcessHandle>) -> Capture {
        #[cfg(target_os = "linux")]
        {
            let Some(handle) = handle else {
                return Capture::Failed(Denial::Unreadable);
            };
            let anchor = ProcessAnchor::Socket(handle.into());
            Self::capture(pid, anchor, &ProcReader, outside::global)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pid, handle);
            Capture::Failed(Denial::Unreadable)
        }
    }

    /// Como [`Self::from_peer`], sin preguntar fuera: para conexiones a las que nunca se les
    /// pide la identidad.
    pub(crate) fn from_peer_inside(pid: Option<i32>, handle: Option<ProcessHandle>) -> Capture {
        #[cfg(target_os = "linux")]
        if let Some(handle) = handle {
            let anchor = ProcessAnchor::Socket(handle.into());
            return Self::capture(pid, anchor, &ProcReader, || None);
        }
        let _ = (pid, handle);
        Capture::Failed(Denial::Unreadable)
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn capture(
        pid: Option<i32>,
        anchor: ProcessAnchor,
        reader: &impl ProcessReader,
        outside: impl FnOnce() -> Option<Arc<dyn Outside>>,
    ) -> Capture {
        let failed = Capture::Failed(Denial::Unreadable);
        let Some(pid) = pid.filter(|pid| *pid > 0 && anchor.pid() == Some(*pid)) else {
            return failed;
        };
        let captured = match reader.image(pid) {
            Ok(image) => Capture::Ready(Self {
                pid,
                anchor: anchor.clone(),
                image,
                outside: None,
            }),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                let (Some(outside), Ok(start_ticks)) = (outside(), reader.start_ticks(pid)) else {
                    return failed;
                };
                Capture::Pending(PendingPeer {
                    pid,
                    anchor: anchor.clone(),
                    start_ticks,
                    receiver: outside.ask(pid),
                    outside,
                })
            }
            Err(_) => return failed,
        };
        // Si el proceso salió y el número se reutilizó, fdinfo nunca identifica al sustituto.
        if anchor.pid() == Some(pid) {
            captured
        } else {
            failed
        }
    }

    #[cfg(test)]
    pub(crate) fn capture_fake(pid: i32, reader: &impl ProcessReader) -> Option<Self> {
        match Self::capture_fake_outside(pid, reader, None) {
            Capture::Ready(process) => Some(process),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn capture_fake_outside(
        pid: i32,
        reader: &impl ProcessReader,
        outside: Option<Arc<dyn Outside>>,
    ) -> Capture {
        Self::capture(Some(pid), ProcessAnchor::Fake(Some(pid)), reader, || {
            outside
        })
    }

    pub(crate) fn pid(&self) -> i32 {
        self.pid
    }

    pub(crate) fn verify(&self, reader: &impl ProcessReader) -> Result<(), Denial> {
        self.verify_anchor()?;
        let image = reader.image(self.pid).map_err(unreadable)?;
        if image != self.image {
            return Err(Denial::Changed);
        }
        if image
            .exe
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(b" (deleted)")
        {
            return Err(Denial::DeletedExecutable);
        }
        let daemon = reader.daemon_executable().map_err(unreadable)?;
        if (image.device, image.inode) == daemon
            || image.exe.file_name().is_some_and(|name| name == "omabotd")
        {
            return Err(Denial::DaemonExecutable);
        }
        if reader.loader_environment(self.pid).map_err(unreadable)? {
            return Err(Denial::LoaderEnvironment);
        }
        let writable = reader.writable_executable(self.pid).map_err(unreadable)?;
        // No aceptes un cambio de imagen ocurrido mientras se comprobaban sus atributos.
        if reader.image(self.pid).map_err(unreadable)? != image {
            return Err(Denial::Changed);
        }
        self.verify_anchor()?;
        if writable {
            return Err(Denial::WritableExecutable);
        }
        Ok(())
    }

    fn verify_anchor(&self) -> Result<(), Denial> {
        match self.anchor.pid() {
            Some(pid) if pid == self.pid => Ok(()),
            Some(_) => Err(Denial::Changed),
            None => Err(Denial::Unreadable),
        }
    }
}

fn unreadable(error: io::Error) -> Denial {
    if error.kind() == io::ErrorKind::NotConnected {
        Denial::Unattested
    } else {
        Denial::Unreadable
    }
}

/// ¿Puede este daemon identificar a sus clientes? Lo prueba consigo mismo, por el mismo camino.
pub(crate) async fn self_test() -> Result<(), SelfTest> {
    #[cfg(target_os = "linux")]
    {
        use omabot_transport::{LocalStream, Stream};
        let me = std::process::id() as i32;
        let handle = Stream::pair().and_then(|(ours, _theirs)| ours.peer());
        if !handle.is_ok_and(|peer| peer.process.is_some() && peer.pid == Some(me)) {
            return Err(SelfTest::Kernel);
        }
        // Estar aislado no basta: en un contenedor sin root, app y CLI pueden estar dentro.
        // Sin ningún cliente de fuera no hay a quién preguntar, ni por qué avisar.
        let Some(outside) = outside::in_use() else {
            return Ok(());
        };
        let inside = ProcReader.image(me).map_err(|_| SelfTest::Manager)?;
        match answer(outside.ask(me), deadline()).await {
            Ok(seen) if seen.image == inside => Ok(()),
            _ => Err(SelfTest::Manager),
        }
    }
    #[cfg(not(target_os = "linux"))]
    Err(SelfTest::System)
}

/// Qué impide identificar a los clientes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelfTest {
    /// El núcleo no da el descriptor del proceso del par.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Kernel,
    /// El servicio está aislado y el gestor de usuario no contesta.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Manager,
    /// Sistema sin este mecanismo.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    System,
}

pub(crate) struct ProcReader;

#[cfg(target_os = "linux")]
impl ProcessReader for ProcReader {
    fn start_ticks(&self, pid: i32) -> io::Result<u64> {
        start_ticks(&std::fs::read(format!("/proc/{pid}/stat"))?)
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }

    fn daemon_executable(&self) -> io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata("/proc/self/exe")?;
        Ok((metadata.dev(), metadata.ino()))
    }

    fn image(&self, pid: i32) -> io::Result<ProcessImage> {
        use std::{fs, os::unix::fs::MetadataExt};

        let base = PathBuf::from(format!("/proc/{pid}"));
        let start = || self.start_ticks(pid);
        let start_ticks = start()?;
        let exe_link = base.join("exe");
        let exe = fs::read_link(&exe_link)?;
        let metadata = fs::metadata(&exe_link)?;
        let current = fs::metadata(&exe_link)?;
        if start()? != start_ticks
            || fs::read_link(&exe_link)? != exe
            || (metadata.dev(), metadata.ino()) != (current.dev(), current.ino())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(ProcessImage {
            start_ticks,
            exe,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn loader_environment(&self, pid: i32) -> io::Result<bool> {
        use std::io::Read;
        const LIMIT: u64 = 2 * 1024 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(format!("/proc/{pid}/environ"))?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(has_loader_environment(&bytes))
    }

    fn writable_executable(&self, pid: i32) -> io::Result<bool> {
        use rustix::fs::{Access, AtFlags, CWD, accessat};
        use std::os::unix::fs::MetadataExt;
        let exe = format!("/proc/{pid}/exe");
        let owner = std::fs::metadata(&exe)?.uid();
        // La persona propietaria también puede cambiar los permisos del fichero.
        if owner == rustix::process::geteuid().as_raw() {
            return Ok(true);
        }
        match accessat(CWD, exe.as_str(), Access::WRITE_OK, AtFlags::EACCESS) {
            Ok(()) => Ok(true),
            Err(rustix::io::Errno::ACCESS | rustix::io::Errno::ROFS) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl ProcessReader for ProcReader {
    fn start_ticks(&self, _: i32) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn daemon_executable(&self) -> io::Result<(u64, u64)> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn image(&self, _: i32) -> io::Result<ProcessImage> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn loader_environment(&self, _: i32) -> io::Result<bool> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn writable_executable(&self, _: i32) -> io::Result<bool> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(any(test, target_os = "linux"))]
fn start_ticks(stat: &[u8]) -> Option<u64> {
    // comm puede incluir espacios y paréntesis. El arranque es el campo 22.
    let end = stat.iter().rposition(|byte| *byte == b')')?;
    let field = stat
        .get(end + 1..)?
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty())
        .nth(19)?;
    std::str::from_utf8(field).ok()?.parse().ok()
}

#[cfg(any(test, target_os = "linux"))]
fn has_loader_environment(bytes: &[u8]) -> bool {
    bytes.split(|byte| *byte == 0).any(|entry| {
        let end = entry
            .iter()
            .position(|byte| *byte == b'=')
            .unwrap_or(entry.len());
        matches!(
            &entry[..end],
            b"LD_PRELOAD" | b"LD_AUDIT" | b"LD_LIBRARY_PATH"
        )
    })
}

#[cfg(test)]
pub(crate) mod fixture {
    use super::*;

    pub(crate) struct FakeProcess {
        pub(crate) start: u64,
        pub(crate) image: Option<ProcessImage>,
        pub(crate) environment: Vec<u8>,
        pub(crate) writable: bool,
    }

    /// Ayudante de mentira: contesta con lo que ve en un proceso de mentira.
    pub(crate) struct FakeOutside(std::sync::Mutex<FakeState>);

    struct FakeState {
        process: FakeProcess,
        mode: Mode,
        asked: usize,
        waiting: Vec<oneshot::Sender<Result<Observation, Miss>>>,
    }

    enum Mode {
        Answer,
        Silent,
        Hang,
    }

    impl FakeOutside {
        pub(crate) fn new(process: FakeProcess) -> Arc<Self> {
            Arc::new(Self(std::sync::Mutex::new(FakeState {
                process,
                mode: Mode::Answer,
                asked: 0,
                waiting: Vec::new(),
            })))
        }

        pub(crate) fn set(&self, change: impl FnOnce(&mut FakeProcess)) {
            change(&mut self.0.lock().unwrap().process);
        }

        pub(crate) fn silence(&self) {
            self.0.lock().unwrap().mode = Mode::Silent;
        }

        pub(crate) fn hang(&self) {
            self.0.lock().unwrap().mode = Mode::Hang;
        }

        /// Contesta a lo que estaba esperando y, desde ahora, al momento.
        pub(crate) fn release(&self) {
            let mut state = self.0.lock().unwrap();
            state.mode = Mode::Answer;
            for reply in std::mem::take(&mut state.waiting) {
                let _ = reply.send(state.observe());
            }
        }

        /// Suelta sin contestar lo que estaba esperando.
        pub(crate) fn drop_waiting(&self) {
            self.0.lock().unwrap().waiting.clear();
        }

        pub(crate) fn asked(&self) -> usize {
            self.0.lock().unwrap().asked
        }
    }

    impl FakeState {
        fn observe(&self) -> Result<Observation, Miss> {
            Observation::read(&self.process, 42).map_err(|_| Miss::Unreadable)
        }
    }

    impl Outside for FakeOutside {
        fn ask(&self, _: i32) -> oneshot::Receiver<Result<Observation, Miss>> {
            let (reply, receiver) = oneshot::channel();
            let mut state = self.0.lock().unwrap();
            state.asked += 1;
            match state.mode {
                Mode::Answer => {
                    let _ = reply.send(state.observe());
                }
                Mode::Silent => {}
                Mode::Hang => state.waiting.push(reply),
            }
            receiver
        }
    }

    impl FakeProcess {
        pub(crate) fn app() -> Self {
            Self {
                start: 123,
                image: Some(ProcessImage {
                    start_ticks: 123,
                    exe: "/prueba/omabot-desktop".into(),
                    device: 1,
                    inode: 2,
                }),
                environment: Vec::new(),
                writable: false,
            }
        }
    }

    impl ProcessReader for FakeProcess {
        fn start_ticks(&self, _: i32) -> io::Result<u64> {
            Ok(self.start)
        }

        fn daemon_executable(&self) -> io::Result<(u64, u64)> {
            Ok((5, 6))
        }

        fn image(&self, _: i32) -> io::Result<ProcessImage> {
            self.image
                .clone()
                .ok_or(io::ErrorKind::PermissionDenied.into())
        }

        fn loader_environment(&self, _: i32) -> io::Result<bool> {
            Ok(has_loader_environment(&self.environment))
        }

        fn writable_executable(&self, _: i32) -> io::Result<bool> {
            Ok(self.writable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fixture::{FakeOutside, FakeProcess};

    /// Lo que ve el daemon desde el servicio: solo el arranque.
    fn hidden() -> FakeProcess {
        FakeProcess {
            image: None,
            ..FakeProcess::app()
        }
    }

    #[tokio::test]
    async fn a_hidden_process_is_checked_with_what_is_seen_outside() {
        let inside = hidden();
        let outside = FakeOutside::new(FakeProcess::app());
        let capture = PeerProcess::capture_fake_outside(42, &inside, Some(outside.clone()));
        let Capture::Pending(pending) = capture else {
            panic!("se ha identificado sin preguntar")
        };
        let Capture::Ready(peer) = pending.settle(deadline()).await else {
            panic!("no se ha identificado")
        };
        let verify = || async {
            let seen = View::of(Some(peer.clone()), &inside, deadline()).await;
            peer.verify(&seen)
        };
        assert_eq!(verify().await, Ok(()));
        // Con lo que ve el daemon por sí solo no basta.
        assert_eq!(peer.verify(&inside), Err(Denial::Unreadable));

        outside.set(|p| p.writable = true);
        assert_eq!(verify().await, Err(Denial::WritableExecutable));
        outside.set(|p| p.environment = b"LD_AUDIT=\0".to_vec());
        assert_eq!(verify().await, Err(Denial::LoaderEnvironment));
        outside.set(|p| p.image.as_mut().unwrap().inode += 1);
        assert_eq!(verify().await, Err(Denial::Changed));
        outside.set(|p| p.image = None);
        assert_eq!(verify().await, Err(Denial::Unreadable));
        outside.silence();
        assert_eq!(verify().await, Err(Denial::Unattested));
    }

    #[tokio::test]
    async fn a_hidden_daemon_or_deleted_program_is_refused() {
        for (exe, (device, inode), reason) in [
            ("/prueba/otro", (5, 6), Denial::DaemonExecutable),
            ("/prueba/omabotd", (1, 2), Denial::DaemonExecutable),
            ("/prueba/app (deleted)", (1, 2), Denial::DeletedExecutable),
        ] {
            let mut process = FakeProcess::app();
            let image = process.image.as_mut().unwrap();
            image.exe = exe.into();
            (image.device, image.inode) = (device, inode);
            let outside = FakeOutside::new(process);
            let inside = hidden();
            let Capture::Pending(pending) =
                PeerProcess::capture_fake_outside(42, &inside, Some(outside))
            else {
                panic!("se ha identificado sin preguntar")
            };
            let Capture::Ready(peer) = pending.settle(deadline()).await else {
                panic!("no se ha identificado")
            };
            let seen = View::of(Some(peer.clone()), &inside, deadline()).await;
            assert_eq!(peer.verify(&seen), Err(reason));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_about_another_process_or_none_at_all_identifies_nobody() {
        let ask = |outside: &Arc<FakeOutside>| {
            let capture = PeerProcess::capture_fake_outside(42, &hidden(), Some(outside.clone()));
            let Capture::Pending(pending) = capture else {
                panic!("se ha identificado sin preguntar")
            };
            pending
        };
        // Otro arranque: el número ya es de otro proceso.
        let outside = FakeOutside::new(FakeProcess::app());
        outside.set(|p| p.image.as_mut().unwrap().start_ticks += 1);
        assert!(matches!(
            ask(&outside).settle(deadline()).await,
            Capture::Failed(Denial::Changed)
        ));
        // El par salió antes de llegar la respuesta.
        let outside = FakeOutside::new(FakeProcess::app());
        let mut pending = ask(&outside);
        pending.anchor = ProcessAnchor::Fake(Some(-1));
        assert!(matches!(
            pending.settle(deadline()).await,
            Capture::Failed(Denial::Changed)
        ));
        // Nadie contesta, o se cierra sin contestar.
        outside.hang();
        assert!(matches!(
            ask(&outside).settle(deadline()).await,
            Capture::Failed(Denial::Unattested)
        ));
        outside.silence();
        assert!(matches!(
            ask(&outside).settle(deadline()).await,
            Capture::Failed(Denial::Unattested)
        ));
    }

    #[test]
    fn nobody_is_asked_about_a_process_the_daemon_can_read_or_without_need() {
        let outside = FakeOutside::new(FakeProcess::app());
        let readable = FakeProcess::app();
        assert!(matches!(
            PeerProcess::capture_fake_outside(42, &readable, Some(outside.clone())),
            Capture::Ready(_)
        ));
        assert_eq!(outside.asked(), 0);
        assert!(matches!(
            PeerProcess::capture_fake_outside(42, &hidden(), None),
            Capture::Failed(Denial::Unreadable)
        ));
    }

    #[test]
    fn refuses_reused_pid_before_capture_even_with_readable_replacement() {
        let reader = FakeProcess::app();
        assert!(reader.image(42).is_ok());
        // El pidfd del par original ya no identifica ningún PID del /proc actual.
        let anchor = ProcessAnchor::Fake(Some(-1));
        assert!(matches!(
            PeerProcess::capture(Some(42), anchor, &reader, || None),
            Capture::Failed(_)
        ));
    }

    #[test]
    fn daemon_image_and_deleted_executable_take_priority_over_writability() {
        let mut reader = FakeProcess::app();
        reader.writable = true;
        let image = reader.image.as_mut().unwrap();
        image.exe = "/prueba/otro-nombre".into();
        (image.device, image.inode) = (5, 6);
        let peer = PeerProcess::capture_fake(42, &reader).unwrap();
        assert_eq!(peer.verify(&reader), Err(Denial::DaemonExecutable));

        let image = reader.image.as_mut().unwrap();
        image.exe = "/prueba/otro-nombre (deleted)".into();
        (image.device, image.inode) = (1, 2);
        let peer = PeerProcess::capture_fake(42, &reader).unwrap();
        assert_eq!(peer.verify(&reader), Err(Denial::DeletedExecutable));
    }

    #[test]
    fn parses_start_time_after_a_process_name_with_parentheses() {
        let stat = format!("42 (nombre ) de prueba) S {} 1234 0", "0 ".repeat(18));
        assert_eq!(start_ticks(stat.as_bytes()), Some(1234));
        assert_eq!(start_ticks(b"sin campos"), None);
    }

    #[test]
    fn rejects_changed_image_and_reports_writability_separately() {
        let mut reader = FakeProcess::app();
        let peer = PeerProcess::capture_fake(42, &reader).unwrap();
        assert_eq!(peer.verify(&reader), Ok(()));
        reader.writable = true;
        assert_eq!(peer.verify(&reader), Err(Denial::WritableExecutable));
        reader.image.as_mut().unwrap().start_ticks += 1;
        assert_eq!(peer.verify(&reader), Err(Denial::Changed));
        reader.image.as_mut().unwrap().start_ticks -= 1;
        reader.image.as_mut().unwrap().exe = "/prueba/otro".into();
        assert_eq!(peer.verify(&reader), Err(Denial::Changed));
        reader.image = None;
        assert_eq!(peer.verify(&reader), Err(Denial::Unreadable));
        assert!(PeerProcess::capture_fake(42, &reader).is_none());
    }
}
