//! Atadura del par del socket, no una prueba de presencia humana (ADR 0007).

use std::{io, path::PathBuf};

use omabot_transport::ProcessHandle;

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
            Self::Changed => "cambió la identidad del proceso cliente",
            Self::DaemonExecutable => "el ejecutable del cliente es omabotd",
            Self::DeletedExecutable => "el ejecutable del cliente está borrado",
            Self::LoaderEnvironment => "el cliente usa variables del cargador dinámico",
            Self::WritableExecutable => "el ejecutable del cliente es escribible por el usuario",
        }
    }
}

pub(crate) trait ProcessReader {
    fn image(&self, pid: i32) -> io::Result<ProcessImage>;
    fn daemon_executable(&self) -> io::Result<(u64, u64)>;
    fn loader_environment(&self, pid: i32) -> io::Result<bool>;
    fn writable_executable(&self, pid: i32) -> io::Result<bool>;
}

impl PeerProcess {
    /// Proceso del par, con el descriptor que dio el transporte al aceptar. Sin él no hay
    /// atadura y no se puede verificar.
    pub(crate) fn from_peer(pid: Option<i32>, handle: Option<ProcessHandle>) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            Self::capture(pid, ProcessAnchor::Socket(handle?.into()), &ProcReader)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pid, handle);
            None
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn capture(
        pid: Option<i32>,
        anchor: ProcessAnchor,
        reader: &impl ProcessReader,
    ) -> Option<Self> {
        let pid = pid.filter(|pid| *pid > 0)?;
        if anchor.pid()? != pid {
            return None;
        }
        let image = reader.image(pid).ok()?;
        // Si el proceso salió y el número se reutilizó, fdinfo nunca identifica al sustituto.
        (anchor.pid()? == pid).then_some(Self { pid, anchor, image })
    }

    #[cfg(test)]
    pub(crate) fn capture_fake(pid: i32, reader: &impl ProcessReader) -> Option<Self> {
        Self::capture(Some(pid), ProcessAnchor::Fake(Some(pid)), reader)
    }

    pub(crate) fn verify(&self, reader: &impl ProcessReader) -> Result<(), Denial> {
        self.verify_anchor()?;
        let image = reader.image(self.pid).map_err(|_| Denial::Unreadable)?;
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
        let daemon = reader.daemon_executable().map_err(|_| Denial::Unreadable)?;
        if (image.device, image.inode) == daemon
            || image.exe.file_name().is_some_and(|name| name == "omabotd")
        {
            return Err(Denial::DaemonExecutable);
        }
        if reader
            .loader_environment(self.pid)
            .map_err(|_| Denial::Unreadable)?
        {
            return Err(Denial::LoaderEnvironment);
        }
        let writable = reader
            .writable_executable(self.pid)
            .map_err(|_| Denial::Unreadable)?;
        // No aceptes un cambio de imagen ocurrido mientras se comprobaban sus atributos.
        if reader.image(self.pid).map_err(|_| Denial::Unreadable)? != image {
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

pub(crate) struct ProcReader;

#[cfg(target_os = "linux")]
impl ProcessReader for ProcReader {
    fn daemon_executable(&self) -> io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata("/proc/self/exe")?;
        Ok((metadata.dev(), metadata.ino()))
    }

    fn image(&self, pid: i32) -> io::Result<ProcessImage> {
        use std::{fs, os::unix::fs::MetadataExt};

        let base = PathBuf::from(format!("/proc/{pid}"));
        let start = || {
            start_ticks(&fs::read(base.join("stat"))?)
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
        };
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
        pub(crate) image: Option<ProcessImage>,
        pub(crate) environment: Vec<u8>,
        pub(crate) writable: bool,
    }

    impl FakeProcess {
        pub(crate) fn app() -> Self {
            Self {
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
    use fixture::FakeProcess;

    #[test]
    fn refuses_reused_pid_before_capture_even_with_readable_replacement() {
        let reader = FakeProcess::app();
        assert!(reader.image(42).is_ok());
        // El pidfd del par original ya no identifica ningún PID del /proc actual.
        assert!(PeerProcess::capture(Some(42), ProcessAnchor::Fake(Some(-1)), &reader).is_none());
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
