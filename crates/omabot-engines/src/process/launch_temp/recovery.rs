//! Registro del daemon, situado al lado del temporal, nunca dentro de él.

use super::*;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Once, OnceLock},
    time::{Duration, Instant},
};
use tokio::net::unix::pipe::{self, Receiver, Sender};
use uuid::Uuid;

const PREFIX: &str = ".boot-";
const BUDGET: Duration = Duration::from_secs(2);
static HOST_BOOT: OnceLock<HostBoot> = OnceLock::new();
static COLLECT: Once = Once::new();
const CONFIRMED: u8 = 1;

pub(in crate::process) struct Confirmation {
    reader: Receiver,
    writer: Sender,
    data: PathBuf,
}

impl Confirmation {
    pub(super) fn new(data: &Path) -> Option<Self> {
        if COLLECT.is_completed() {
            return None;
        }
        // En Linux, Tokio/Mio usa pipe2(O_CLOEXEC | O_NONBLOCK).
        Self::with_pipe(data, pipe::pipe)
    }

    fn with_pipe(
        data: &Path,
        open: impl FnOnce() -> io::Result<(Sender, Receiver)>,
    ) -> Option<Self> {
        let (writer, reader) = open().ok()?;
        if !is_confirmation_fd(writer.as_raw_fd()) {
            return None;
        }
        Some(Self {
            reader,
            writer,
            data: data.to_owned(),
        })
    }

    pub(in crate::process) fn fd(&self) -> i32 {
        self.writer.as_raw_fd()
    }

    pub(in crate::process) fn watch(
        self,
        mut command: tokio::process::Command,
    ) -> tokio::process::Command {
        let Self {
            reader,
            writer,
            data,
        } = self;
        // SAFETY: solo se cambia CLOEXEC en el hijo. El cierre captura el extremo
        // escritor, por lo que su descriptor sigue vivo hasta que se lance el hijo.
        unsafe {
            command.pre_exec(move || {
                // Si falla, CLOEXEC sigue activo y no habrá confirmación.
                libc::fcntl(writer.as_raw_fd(), libc::F_SETFD, 0);
                Ok(())
            });
        }
        tokio::spawn(async move {
            on_confirmation(reader, &COLLECT, || {
                if std::thread::Builder::new()
                    .spawn(move || collect(&data))
                    .is_err()
                {
                    tracing::warn!("no se pudo iniciar la recogida de engine-tmp");
                }
            })
            .await;
        });
        command
    }
}

fn is_confirmation_fd(fd: libc::c_int) -> bool {
    fd > libc::STDERR_FILENO
}

pub(in crate::process) fn take_confirmation(fd: libc::c_int) -> Option<File> {
    // SAFETY: F_SETFD solo cambia los flags del descriptor recibido.
    take_confirmation_with(fd, |fd| unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC)
    })
}

fn take_confirmation_with(
    fd: libc::c_int,
    set_cloexec: impl FnOnce(libc::c_int) -> libc::c_int,
) -> Option<File> {
    if !is_confirmation_fd(fd) {
        return None;
    }
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat inicializa stat si tiene éxito. Si el descriptor no se
    // puede usar, se cierra sin transferirlo a un File.
    unsafe {
        if set_cloexec(fd) < 0
            || libc::fstat(fd, stat.as_mut_ptr()) < 0
            || stat.assume_init().st_mode & libc::S_IFMT != libc::S_IFIFO
        {
            libc::close(fd);
            return None;
        }
        Some(File::from_raw_fd(fd))
    }
}

pub(in crate::process) fn confirm(fd: libc::c_int) {
    // SAFETY: F_GETFL solo consulta el descriptor.
    confirm_with(fd, |fd| unsafe { libc::fcntl(fd, libc::F_GETFL) });
}

fn confirm_with(fd: libc::c_int, get_flags: impl FnOnce(libc::c_int) -> libc::c_int) {
    let confirmed = CONFIRMED;
    let flags = get_flags(fd);
    // SAFETY: el lanzador es dueño del descriptor heredado. Solo escribe si es
    // no bloqueante y cierra incluso si falla la comprobación o la escritura.
    // El runtime de Rust ignora SIGPIPE.
    unsafe {
        if flags >= 0
            && flags & (libc::O_NONBLOCK | libc::O_ACCMODE) == (libc::O_NONBLOCK | libc::O_WRONLY)
        {
            libc::write(fd, (&raw const confirmed).cast(), 1);
        }
        libc::close(fd);
    }
}

async fn on_confirmation(mut reader: Receiver, once: &Once, collect: impl FnOnce()) {
    use tokio::io::AsyncReadExt;
    if matches!(reader.read_u8().await, Ok(CONFIRMED)) {
        once.call_once(collect);
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
struct HostBoot {
    machine: Uuid,
    boot: Uuid,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    name: String,
    device: u64,
    inode: u64,
    host: HostBoot,
}

fn host_boot(deadline: Instant) -> Option<HostBoot> {
    // Sin detección de contenedor disponible y concluyente, no se acredita el arranque.
    let mut detector = Command::new("/usr/bin/systemd-detect-virt")
        .arg("--container")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    wait_until(&mut detector, deadline).ok()?;
    let result = detector.wait_with_output().ok()?;
    if result.status.code() != Some(1) || result.stdout != b"none\n" {
        return None;
    }
    let machine = read_id("/etc/machine-id")?;
    // openat2 rechaza un procfs de arranque sustituido por un montaje bajo /proc.
    let proc = File::open("/proc").ok()?;
    let boot = open_entry(&proc, c"sys/kernel/random/boot_id", 0).ok()?;
    Some(HostBoot {
        machine,
        boot: parse_id(&read_small(File::open(fd_path(&boot)).ok()?).ok()?)?,
    })
}

fn read_id(path: &str) -> Option<Uuid> {
    parse_id(&read_small(File::open(path).ok()?).ok()?)
}

fn parse_id(bytes: &[u8]) -> Option<Uuid> {
    let id = Uuid::parse_str(std::str::from_utf8(bytes).ok()?.trim()).ok()?;
    (!id.is_nil()).then_some(id)
}

fn read_small(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(1025).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 {
        return Err(changed());
    }
    Ok(bytes)
}

pub(super) fn record_name(name: &CStr) -> CString {
    let mut bytes = PREFIX.as_bytes().to_vec();
    bytes.extend_from_slice(name.to_bytes_with_nul());
    // El prefijo no contiene NUL y CStr ya lleva exactamente uno al final.
    CString::from_vec_with_nul(bytes).unwrap_or_default()
}

fn valid_run(name: &str) -> bool {
    name.strip_prefix("run-").is_some_and(|suffix| {
        suffix.len() == 16 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

pub(super) fn record(temp: &LaunchTemp) -> io::Result<File> {
    let &host = HOST_BOOT.get().ok_or_else(changed)?;
    require_local_fs(&temp.parent, filesystem_type)?;
    write_record(temp, host)
}

fn write_record(temp: &LaunchTemp, host: HostBoot) -> io::Result<File> {
    temp.verify_parent()?;
    let name = temp.name.to_str().map_err(io::Error::other)?;
    if !valid_run(name) {
        return Err(changed());
    }
    let root = temp.root.directory()?;
    same_entry(&temp.parent, &temp.name, root)?;
    let metadata = root.metadata()?;
    let record = Record {
        name: name.into(),
        device: metadata.dev(),
        inode: metadata.ino(),
        host,
    };
    let parent = fd_path(&temp.parent);
    let mut staging = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o600))
        .tempfile_in(&parent)?;
    staging.write_all(&serde_json::to_vec(&record).map_err(io::Error::other)?)?;
    staging.as_file().sync_all()?;
    let record_name = record_name(&temp.name);
    // Si un corte de corriente pierde la entrada del padre, se conservará el temporal.
    Ok(staging.persist_noclobber(parent.join(OsStr::from_bytes(record_name.to_bytes())))?)
}

fn wait_until(child: &mut Child, deadline: Instant) -> io::Result<ExitStatus> {
    let result = loop {
        if let Err(error) = within_budget(deadline) {
            break Err(error);
        }
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Ok(Some(status)) => return Ok(status),
            Err(error) => break Err(error),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub(super) fn prepare_records() {
    let deadline = Instant::now() + BUDGET;
    if let Some(host) = host_boot(deadline) {
        let _ = HOST_BOOT.set(host);
    }
}

fn collect(data: &Path) {
    let deadline = Instant::now() + BUDGET;
    let host = HOST_BOOT.get().copied().or_else(|| host_boot(deadline));
    if Instant::now() < deadline
        && let Some(host) = host
    {
        let _ = HOST_BOOT.set(host);
    }
    let result = sweep(
        data,
        HOST_BOOT.get().copied(),
        deadline,
        filesystem_type,
        &mut |_| Ok(()),
    );
    if !matches!(result, Ok(false)) {
        tracing::warn!(
            "se conservan entradas en engine-tmp: no se pudo acreditar o completar su recogida"
        );
    }
}

// Se consulta el montaje del descriptor, no el de una ruta que pudo cambiar.
// El tipo de montaje distingue ext4 de ext2/ext3, que comparten magic de statfs.
fn filesystem_type(directory: &File) -> io::Result<String> {
    let info = fs::read_to_string(format!("/proc/self/fdinfo/{}", directory.as_raw_fd()))?;
    let id = info
        .lines()
        .find_map(|line| line.strip_prefix("mnt_id:").map(str::trim))
        .ok_or_else(changed)?;
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    mounts
        .lines()
        .find(|line| line.split_ascii_whitespace().next() == Some(id))
        .and_then(|line| line.split_once(" - "))
        .and_then(|(_, fs)| fs.split_ascii_whitespace().next())
        .map(str::to_owned)
        .ok_or_else(changed)
}

fn require_local_fs(
    parent: &File,
    filesystem_type: impl FnOnce(&File) -> io::Result<String>,
) -> io::Result<()> {
    match filesystem_type(parent)?.as_str() {
        "ext4" | "btrfs" | "xfs" | "f2fs" | "zfs" | "tmpfs" => Ok(()),
        _ => Err(io::Error::other(
            "sistema de ficheros no admitido para la recogida",
        )),
    }
}

// true indica que queda alguna entrada que no se pudo acreditar o retirar.
fn sweep(
    data: &Path,
    host: Option<HostBoot>,
    deadline: Instant,
    filesystem_type: impl FnOnce(&File) -> io::Result<String>,
    before_unlink: &mut dyn FnMut(&CStr) -> io::Result<()>,
) -> io::Result<bool> {
    let path = data.join("engine-tmp");
    let region = match LandlockPath::managed_directory(data, &path, false) {
        Ok(region) => region,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let data_root = LandlockPath::open_directory(data)?;
    let data_dir = data_root.directory()?;
    let parent = region.directory()?;
    same_entry(data_dir, &c"engine-tmp".to_owned(), parent)?;
    check_owned(parent, true)?;
    // open_entry no cruza montajes: el registro debe estar en este mismo montaje.
    require_local_fs(parent, filesystem_type)?;
    let verify_parent = || {
        within_budget(deadline)?;
        region.verify()?;
        data_root.verify()?;
        check_owned(parent, true)?;
        same_entry(data_dir, &c"engine-tmp".to_owned(), parent)
    };
    let mut kept = false;
    // Toma la lista antes de borrar para no cambiar el directorio bajo el iterador.
    let mut entries = fs::read_dir(fd_path(parent))?
        .map(|entry| {
            within_budget(deadline)?;
            entry.map(|entry| entry.file_name())
        })
        .collect::<io::Result<Vec<_>>>()?;
    // Los apuntes preceden a run-*; no se reconsidera como huérfano un apunte
    // sustituido mientras se borraba su árbol en esta misma pasada.
    entries.sort_unstable();
    for entry in entries {
        within_budget(deadline)?;
        let Some(name) = entry.to_str() else {
            kept = true;
            continue;
        };
        let Some(host) = host else {
            return Ok(true);
        };
        if valid_run(name) {
            kept |= recover(parent, name, host, deadline, &verify_parent, before_unlink).is_err();
        } else if let Some(run) = name.strip_prefix(PREFIX).filter(|run| valid_run(run)) {
            let run = c_name(run.as_ref())?;
            if let Err(error) = open_entry(parent, &run, 0)
                && error.kind() == io::ErrorKind::NotFound
            {
                // Resto de un borrado ya terminado. Solo se retiran apuntes acreditados.
                let clean_record = || {
                    let (_, marker, file) = read_record(parent, &run, host)?;
                    verify_parent()?;
                    if open_entry(parent, &run, 0)
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                    {
                        remove_record(parent, &marker, &file)?;
                    }
                    Ok::<_, io::Error>(())
                };
                // La pasada por run-* puede haber quitado ya el apunte.
                if open_entry(parent, &c_name(&entry)?, 0).is_ok() {
                    kept |= clean_record().is_err();
                }
            }
        } else {
            kept = true;
        }
    }
    Ok(kept)
}

fn within_budget(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    Ok(())
}

fn read_record(parent: &File, run: &CStr, host: HostBoot) -> io::Result<(Record, CString, File)> {
    let marker = record_name(run);
    let file = open_entry(parent, &marker, 0)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid no recibe argumentos.
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o7777 != 0o600
        || metadata.nlink() != 1
    {
        return Err(changed());
    }
    let bytes = read_small(File::open(fd_path(&file))?)?;
    let record: Record = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if record.name.as_bytes() != run.to_bytes()
        || record.host.machine != host.machine
        || record.host.boot.is_nil()
        || record.host.boot == host.boot
    {
        return Err(changed());
    }
    Ok((record, marker, file))
}

pub(super) fn remove_record(parent: &File, marker: &CString, file: &File) -> io::Result<()> {
    same_entry(parent, marker, file)?;
    unlink(parent, marker, 0)
}

fn recover(
    parent: &File,
    run: &str,
    host: HostBoot,
    deadline: Instant,
    verify_parent: &dyn Fn() -> io::Result<()>,
    before_unlink: &mut dyn FnMut(&CStr) -> io::Result<()>,
) -> io::Result<()> {
    verify_parent()?;
    let run = c_name(run.as_ref())?;
    let (record, marker, file) = read_record(parent, &run, host)?;
    let root = open_entry(parent, &run, libc::O_DIRECTORY)?;
    let metadata = root.metadata()?;
    check_owned(&root, true)?;
    if (metadata.dev(), metadata.ino()) != (record.device, record.inode) {
        return Err(changed());
    }
    let plan = Removal::scan_with(parent, run, root, 0, &|metadata| {
        within_budget(deadline)?;
        // SAFETY: geteuid no recibe argumentos.
        if metadata.file_type().is_symlink() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(changed());
        }
        Ok(())
    })?;
    plan.remove(parent, verify_parent, before_unlink)?;
    verify_parent()?;
    remove_record(parent, &marker, &file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, os::unix::fs::symlink};

    #[test]
    fn launch_temp_confirmation_skips_unavailable_writer() {
        assert!((0..=2).all(|fd| !is_confirmation_fd(fd)));
        assert!(is_confirmation_fd(3));
        assert!(
            Confirmation::with_pipe(Path::new("."), || {
                Err(io::Error::from_raw_os_error(libc::EMFILE))
            })
            .is_none()
        );
    }

    #[tokio::test]
    async fn launch_temp_confirmation_closes_writer_when_cloexec_fails() {
        use std::os::fd::IntoRawFd;
        use tokio::io::AsyncReadExt;

        let (writer, mut reader) = pipe::pipe().unwrap();
        let fd = writer.into_nonblocking_fd().unwrap().into_raw_fd();
        assert!(take_confirmation_with(fd, |_| -1).is_none());
        assert_eq!(reader.read(&mut [0]).await.unwrap(), 0);

        let file = tempfile::tempfile().unwrap();
        assert!(take_confirmation(file.into_raw_fd()).is_none());
    }

    #[test]
    fn launch_temp_confirmation_child() {
        use std::os::unix::process::CommandExt;

        let Ok(fd) = std::env::var("OMABOT_TEST_CONFIRM_FD") else {
            return;
        };
        let _writer = take_confirmation(fd.parse().unwrap()).unwrap();
        let target = |key| PathBuf::from(std::env::var_os(key).unwrap());
        let own = target("OMABOT_TEST_CONFIRM_OWN");
        let other = target("OMABOT_TEST_CONFIRM_OTHER");
        let inherited: Vec<_> = fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
            .collect();
        assert_eq!(inherited.iter().filter(|&fd| fd == &own).count(), 1);
        assert!(!inherited.contains(&other));
        // Deja el escritor abierto para probar la segunda barrera por separado.
        panic!(
            "{}",
            Command::new("/bin/ls").args(["-l", "/proc/self/fd"]).exec()
        );
    }

    #[tokio::test]
    async fn launch_temp_confirmation_concurrent_launches_keep_their_pipes_private() {
        let first = Confirmation::with_pipe(Path::new("."), pipe::pipe).unwrap();
        let second = Confirmation::with_pipe(Path::new("."), pipe::pipe).unwrap();
        let first_id = fs::read_link(format!("/proc/self/fd/{}", first.fd())).unwrap();
        let second_id = fs::read_link(format!("/proc/self/fd/{}", second.fd())).unwrap();
        let launch = |ack: Confirmation, own: &Path, other: &Path| {
            let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    concat!(module_path!(), "::launch_temp_confirmation_child")
                        .strip_prefix(concat!(env!("CARGO_CRATE_NAME"), "::"))
                        .unwrap(),
                ])
                .env("OMABOT_TEST_CONFIRM_FD", ack.fd().to_string())
                .env("OMABOT_TEST_CONFIRM_OWN", own)
                .env("OMABOT_TEST_CONFIRM_OTHER", other);
            ack.watch(command)
        };
        let mut first = launch(first, &first_id, &second_id);
        let mut second = launch(second, &second_id, &first_id);
        let (first, second) = tokio::join!(first.output(), second.output());
        for output in [first.unwrap(), second.unwrap()] {
            let fds = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{fds}");
            assert!(fds.contains(" -> "), "{fds}");
            assert!(!fds.contains(first_id.to_str().unwrap()), "{fds}");
            assert!(!fds.contains(second_id.to_str().unwrap()), "{fds}");
        }
    }

    #[tokio::test]
    async fn launch_temp_confirmation_closes_writer_when_getfl_fails() {
        use std::os::unix::process::CommandExt;

        let (writer, _reader) = pipe::pipe().unwrap();
        let writer = writer.into_nonblocking_fd().unwrap();
        let fd = writer.as_raw_fd();
        let mut engine = Command::new("/bin/sh");
        engine.args([
            "-c",
            "test ! -e /proc/self/fd/\"$1\"",
            "sh",
            &fd.to_string(),
        ]);
        // SAFETY: en el hijo se usan solo fcntl y close. El padre mantiene
        // vivo el descriptor y no cambia su CLOEXEC.
        unsafe {
            engine.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                confirm_with(fd, |_| -1);
                Ok(())
            });
        }
        assert!(engine.status().unwrap().success());
        drop(writer);
    }

    fn host(boot: u128) -> HostBoot {
        HostBoot {
            machine: Uuid::from_u128(42),
            boot: Uuid::from_u128(boot),
        }
    }

    fn leftover(data: &Path) -> (PathBuf, PathBuf) {
        let parent = LandlockPath::managed_directory(data, &data.join("engine-tmp"), true).unwrap();
        let temp = LaunchTemp::create(&parent, "run-").unwrap();
        temp.claim().unwrap();
        let root = temp.root.path().to_owned();
        write_record(&temp, host(1)).unwrap();
        let marker = parent
            .path()
            .join(record_name(&temp.name).to_str().unwrap());
        (root, marker)
    }

    fn run_sweep(data: &Path, boot: Option<HostBoot>) -> bool {
        sweep(
            data,
            boot,
            Instant::now() + BUDGET,
            |_| Ok("tmpfs".into()),
            &mut |_| Ok(()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn launch_temp_recovery_waits_for_confirmed_protection() {
        use std::os::fd::IntoRawFd;
        let data = tempfile::tempdir().unwrap();
        let (root, marker) = leftover(data.path());
        let once = Once::new();
        prepare_records();
        // Preparar los apuntes con la protección encendida no inicia la recogida.
        assert!(root.is_dir() && marker.is_file());
        let (writer, reader) = pipe::pipe().unwrap();
        // El lanzador falla antes de confirmar: el daemon solo recibe EOF.
        drop(writer);
        on_confirmation(reader, &once, || {
            panic!("no se debe inspeccionar engine-tmp")
        })
        .await;
        assert!(root.is_dir() && marker.is_file());
        let (writer, reader) = pipe::pipe().unwrap();
        confirm(writer.into_nonblocking_fd().unwrap().into_raw_fd());
        on_confirmation(reader, &once, || {
            assert!(!run_sweep(data.path(), Some(host(2))))
        })
        .await;
        assert!(!root.exists() && !marker.exists());
    }

    #[tokio::test]
    async fn launch_temp_recovery_runs_once_for_concurrent_confirmations() {
        use std::{os::fd::IntoRawFd, sync::atomic::AtomicUsize};
        let once = Once::new();
        let calls = AtomicUsize::new(0);
        let (first_writer, first) = pipe::pipe().unwrap();
        let (second_writer, second) = pipe::pipe().unwrap();
        let collect = || {
            calls.fetch_add(1, Ordering::Relaxed);
        };
        tokio::join!(
            on_confirmation(first, &once, collect),
            on_confirmation(second, &once, collect),
            async {
                confirm(first_writer.into_nonblocking_fd().unwrap().into_raw_fd());
                confirm(second_writer.into_nonblocking_fd().unwrap().into_raw_fd());
            },
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn launch_temp_startup_rejects_untrusted_or_unreadable_filesystems() {
        let data = tempfile::tempdir().unwrap();
        let (root, marker) = leftover(data.path());
        for fs in [
            Some("nfs"),
            Some("virtiofs"),
            Some("fuse"),
            Some("overlay"),
            None,
        ] {
            assert!(
                sweep(
                    data.path(),
                    Some(host(2)),
                    Instant::now() + BUDGET,
                    |_| fs.map(str::to_owned).ok_or_else(changed),
                    &mut |_| panic!("no se debe borrar nada"),
                )
                .is_err()
            );
            assert!(root.is_dir() && marker.is_file());
        }
    }

    #[test]
    fn launch_temp_startup_rejects_redirected_records() {
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (root, marker) = leftover(data.path());
        let (other, other_marker) = leftover(data.path());
        fs::remove_file(other_marker).unwrap();
        for target in [outside.path(), Path::new(".."), &other] {
            let metadata = target.metadata().unwrap();
            let record = Record {
                name: if target == other {
                    other.file_name().unwrap().to_str().unwrap().into()
                } else {
                    target.to_str().unwrap().into()
                },
                device: metadata.dev(),
                inode: metadata.ino(),
                host: host(1),
            };
            fs::write(&marker, serde_json::to_vec(&record).unwrap()).unwrap();
            assert!(run_sweep(data.path(), Some(host(2))));
            assert!(root.is_dir() && marker.is_file() && other.is_dir() && outside.path().is_dir());
        }
    }

    #[test]
    fn launch_temp_startup_keeps_replaced_record() {
        let data = tempfile::tempdir().unwrap();
        let (root, marker) = leftover(data.path());
        let content = fs::read(&marker).unwrap();
        assert!(
            sweep(
                data.path(),
                Some(host(2)),
                Instant::now() + BUDGET,
                |_| Ok("tmpfs".into()),
                &mut |_| {
                    fs::remove_file(&marker)?;
                    fs::write(&marker, &content)?;
                    fs::set_permissions(&marker, Permissions::from_mode(0o600))
                },
            )
            .unwrap()
        );
        assert!(!root.exists());
        assert_eq!(fs::read(marker).unwrap(), content);
    }

    #[test]
    fn launch_temp_startup_requires_a_different_boot_on_the_same_host() {
        let data = tempfile::tempdir().unwrap();
        let other_data = tempfile::tempdir().unwrap();
        let (root, marker) = leftover(data.path());
        fs::write(root.join("ficticio"), "").unwrap();
        assert!(run_sweep(data.path(), Some(host(1))));
        assert!(run_sweep(data.path(), None));
        assert!(run_sweep(
            data.path(),
            Some(HostBoot {
                machine: Uuid::from_u128(43),
                ..host(2)
            })
        ));
        assert!(!run_sweep(other_data.path(), Some(host(2))));
        assert!(root.is_dir() && marker.is_file());
        assert!(!run_sweep(data.path(), Some(host(2))));
        assert!(!root.exists() && !marker.exists());
        assert_eq!(parse_id(b"\n"), None);
        assert_eq!(parse_id(b"00000000-0000-0000-0000-000000000000"), None);
    }

    #[test]
    fn launch_temp_startup_keeps_missing_corrupt_or_mismatched_records() {
        let data = tempfile::tempdir().unwrap();
        let (unmarked, marker) = leftover(data.path());
        fs::remove_file(marker).unwrap();
        let (corrupt, marker) = leftover(data.path());
        fs::write(marker, "ficticio").unwrap();
        let (replaced, _) = leftover(data.path());
        let moved = data.path().join("original");
        fs::rename(&replaced, &moved).unwrap();
        fs::create_dir(&replaced).unwrap();
        fs::set_permissions(&replaced, Permissions::from_mode(0o700)).unwrap();
        assert!(run_sweep(data.path(), Some(host(2))));
        assert!(unmarked.is_dir() && corrupt.is_dir() && replaced.is_dir() && moved.is_dir());
    }

    #[test]
    fn launch_temp_startup_keeps_symlinks_and_their_targets() {
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let (root, _) = leftover(data.path());
        let inside = root.join("contenido");
        fs::write(&inside, "ficticio").unwrap();
        let link_inside = root.join("enlace");
        symlink(outside.path(), &link_inside).unwrap();
        let (linked_root, _) = leftover(data.path());
        fs::remove_dir(&linked_root).unwrap();
        symlink(outside.path(), &linked_root).unwrap();
        assert!(run_sweep(data.path(), Some(host(2))));
        assert!(inside.is_file() && link_inside.is_symlink() && linked_root.is_symlink());
    }

    #[test]
    #[ignore = "ejecutar en un espacio de montajes privado con permiso de montaje"]
    fn launch_temp_startup_keeps_mounts_and_their_targets() {
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let evidence = outside.path().join("conservar");
        fs::write(&evidence, "ficticio").unwrap();
        let (root, marker) = leftover(data.path());
        let mount = root.join("montaje");
        fs::create_dir(&mount).unwrap();
        assert!(
            Command::new("mount")
                .arg("--bind")
                .arg(outside.path())
                .arg(&mount)
                .status()
                .unwrap()
                .success()
        );
        let kept = std::panic::catch_unwind(|| run_sweep(data.path(), Some(host(2))));
        assert!(
            Command::new("umount")
                .arg(&mount)
                .status()
                .unwrap()
                .success()
        );
        assert!(kept.unwrap());
        assert!(marker.is_file() && mount.is_dir() && evidence.is_file());
    }

    #[test]
    fn launch_temp_startup_resumes_after_partial_removal() {
        let data = tempfile::tempdir().unwrap();
        let (root, marker) = leftover(data.path());
        fs::write(root.join("a"), "").unwrap();
        fs::write(root.join("b"), "").unwrap();
        let calls = Cell::new(0);
        assert!(
            sweep(
                data.path(),
                Some(host(2)),
                Instant::now() + BUDGET,
                |_| Ok("tmpfs".into()),
                &mut |_| {
                    calls.set(calls.get() + 1);
                    if calls.get() == 3 {
                        return Err(io::Error::other("fallo simulado"));
                    }
                    Ok(())
                },
            )
            .unwrap()
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        assert!(marker.is_file());
        assert!(!run_sweep(data.path(), Some(host(2))));
        assert!(!root.exists() && !marker.exists());
    }
}
