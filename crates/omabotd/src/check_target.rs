//! Limpieza anclada del target regenerable de un worktree de tarea.

use std::{
    collections::HashSet,
    ffi::OsString,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use omabot_proto::TaskId;
use rustix::fd::OwnedFd;
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, ResolveFlags, flock,
    fstat, openat2, renameat_with, unlinkat,
};
use rustix::io::{Errno, Result};

const DIR: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY);
const RETIRED: &str = ".omabot-target-retired";
const LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

fn below(parent: &OwnedFd, name: impl rustix::path::Arg, flags: OFlags) -> Result<OwnedFd> {
    openat2(
        parent,
        name,
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )
}

fn same(a: &OwnedFd, b: &OwnedFd) -> Result<()> {
    let (a, b) = (fstat(a)?, fstat(b)?);
    if (a.st_dev, a.st_ino) != (b.st_dev, b.st_ino) {
        return Err(Errno::STALE);
    }
    Ok(())
}

struct Workspace {
    root: OwnedFd,
    name: String,
    dir: OwnedFd,
}

impl Workspace {
    fn open(root: &Path, task: TaskId) -> Result<Self> {
        let root = openat2(
            CWD,
            root,
            DIR | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?;
        let name = task.to_string();
        let dir = below(&root, name.as_str(), DIR)?;
        Ok(Self { root, name, dir })
    }

    fn still_current(&self) -> Result<()> {
        same(&self.dir, &below(&self.root, self.name.as_str(), DIR)?)
    }

    fn clean(&self, target: &OwnedFd, after_retirement: impl FnOnce()) -> Result<bool> {
        self.still_current()?;
        same(target, &below(&self.dir, "target", DIR)?)?;
        let marker = match below(target, "CACHEDIR.TAG", OFlags::PATH) {
            Err(Errno::NOENT) => return Ok(true),
            other => other?,
        };
        if FileType::from_raw_mode(fstat(&marker)?.st_mode) != FileType::RegularFile {
            return Ok(true);
        }
        let mut locks = CargoLocks::default();
        if !locks.acquire(target, 0)? {
            return Ok(false);
        }
        self.still_current()?;
        same(target, &below(&self.dir, "target", DIR)?)?;
        // Despublica el target antes de desenlazar locks. Un nuevo Cargo que
        // resuelva la ruta original accederá a un target nuevo, no al retirado.
        renameat_with(
            &self.dir,
            "target",
            &self.dir,
            RETIRED,
            RenameFlags::NOREPLACE,
        )?;
        after_retirement();
        let result = (|| {
            same(target, &below(&self.dir, RETIRED, DIR)?)?;
            // Un perfil pudo aparecer entre el primer recorrido y el rename.
            if !locks.acquire(target, 0)? {
                return Ok(false);
            }
            clear(target, 0)?;
            same(target, &below(&self.dir, RETIRED, DIR)?)?;
            unlinkat(&self.dir, RETIRED, AtFlags::REMOVEDIR)?;
            Ok(true)
        })();
        if !matches!(result, Ok(true)) {
            // Si la ruta original ya está ocupada, no la sustituye. El
            // directorio retirado que quede permanece dentro del worktree.
            same(target, &below(&self.dir, RETIRED, DIR)?)?;
            renameat_with(
                &self.dir,
                RETIRED,
                &self.dir,
                "target",
                RenameFlags::NOREPLACE,
            )?;
        }
        result
    }
}

#[derive(Default)]
struct CargoLocks {
    identities: HashSet<(u64, u64)>,
    held: Vec<OwnedFd>,
}

impl CargoLocks {
    fn acquire(&mut self, dir: &OwnedFd, depth: usize) -> Result<bool> {
        for name in LOCKS {
            let entry = match below(dir, name, OFlags::PATH) {
                Err(Errno::NOENT) => continue,
                other => other?,
            };
            let stat = fstat(&entry)?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Err(Errno::INVAL);
            }
            let id = (stat.st_dev, stat.st_ino);
            if !self.identities.contains(&id) {
                let fd = below(dir, name, OFlags::RDWR | OFlags::NONBLOCK)?;
                same(&entry, &fd)?;
                match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
                    Ok(()) => {}
                    Err(Errno::WOULDBLOCK) => return Ok(false),
                    Err(e) => return Err(e),
                }
                self.identities.insert(id);
                self.held.push(fd);
            }
        }
        // Cargo pone los cerrojos en target/<perfil> o target/<triple>/<perfil>.
        if depth < 2 {
            for entry in Dir::read_from(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                if matches!(name.to_bytes(), b"." | b"..")
                    || entry.file_type() != FileType::Directory
                {
                    continue;
                }
                if !self.acquire(&below(dir, name, DIR)?, depth + 1)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

fn clear(dir: &OwnedFd, depth: usize) -> Result<()> {
    if depth >= 128 {
        return Err(Errno::LOOP);
    }
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        // O_PATH|NOFOLLOW ancla la entrada. Un enlace final se desenlaza, no se sigue.
        let fd = below(dir, name, OFlags::PATH | OFlags::NOFOLLOW)?;
        let flags = if FileType::from_raw_mode(fstat(&fd)?.st_mode) == FileType::Directory {
            let child = below(dir, name, DIR)?;
            same(&fd, &child)?;
            clear(&child, depth + 1)?;
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        same(&fd, &below(dir, name, OFlags::PATH | OFlags::NOFOLLOW)?)?;
        unlinkat(dir, name, flags)?;
    }
    Ok(())
}

pub(crate) fn clean_if(
    root: &Path,
    task: TaskId,
    allowed: impl FnOnce() -> std::result::Result<bool, String>,
) -> std::result::Result<bool, String> {
    clean_if_with_retirement(root, task, allowed, || {})
}

fn clean_if_with_retirement(
    root: &Path,
    task: TaskId,
    allowed: impl FnOnce() -> std::result::Result<bool, String>,
    after_retirement: impl FnOnce(),
) -> std::result::Result<bool, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let wt = Workspace::open(&root, task).map_err(|e| e.to_string())?;
    let target = match below(&wt.dir, "target", DIR) {
        Err(Errno::NOENT) => None,
        other => Some(other.map_err(|e| e.to_string())?),
    };
    if allowed()?
        && let Some(target) = target
    {
        return wt
            .clean(&target, after_retirement)
            .map_err(|e| e.to_string());
    }
    Ok(true)
}

fn process_gone(error: &io::Error) -> bool {
    // El proceso puede terminar entre la enumeración de /proc y la lectura del PID.
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

/// Lecturas de un árbol de procesos. En el sistema son perezosas; las pruebas inyectan
/// ESRCH en un orden fijo, porque un directorio estático solo devuelve ENOENT.
trait ProcFs {
    type Entries: Iterator<Item = io::Result<OsString>>;

    fn read_dir(&self, proc_root: &Path) -> io::Result<Self::Entries>;
    fn read_link(&self, path: &Path) -> io::Result<PathBuf>;
    fn metadata(&self, path: &Path) -> io::Result<u32>;
    fn read_to_string(&self, path: &Path) -> io::Result<String>;
}

struct HostProc;

struct HostEntries(fs::ReadDir);

impl Iterator for HostEntries {
    type Item = io::Result<OsString>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0
            .next()
            .map(|entry| entry.map(|entry| entry.file_name()))
    }
}

impl ProcFs for HostProc {
    type Entries = HostEntries;

    fn read_dir(&self, proc_root: &Path) -> io::Result<Self::Entries> {
        Ok(HostEntries(fs::read_dir(proc_root)?))
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        fs::read_link(path)
    }

    fn metadata(&self, path: &Path) -> io::Result<u32> {
        Ok(fs::metadata(path)?.uid())
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        fs::read_to_string(path)
    }
}

/// Incluye compilaciones manuales con cwd visible dentro del worktree, sin depender de
/// la etiqueta del daemon. Un proceso que el kernel oculta no invalida todo /proc.
pub(crate) fn worktree_busy(proc_root: &Path, worktree: &Path) -> io::Result<bool> {
    worktree_busy_with(&HostProc, proc_root, worktree)
}

fn worktree_busy_with<P: ProcFs>(proc: &P, proc_root: &Path, worktree: &Path) -> io::Result<bool> {
    let uid = fs::metadata(worktree)?.uid();
    for entry in proc.read_dir(proc_root)? {
        let name = entry?;
        if name.to_str().and_then(|n| n.parse::<u32>().ok()).is_none() {
            continue;
        }
        let process = proc_root.join(&name);
        match proc.read_link(&process.join("cwd")) {
            Ok(cwd) if cwd.starts_with(worktree) => return Ok(true),
            Ok(_) => {}
            Err(e) if process_gone(&e) => continue,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                match proc.metadata(&process) {
                    Ok(owner) if owner != uid => continue,
                    Err(err) if process_gone(&err) => continue,
                    _ => {}
                }
                match proc.read_to_string(&process.join("comm")) {
                    Ok(command) if matches!(command.trim(), "cargo" | "rustc" | "rustdoc") => {
                        return Err(e);
                    }
                    Ok(_) => {}
                    Err(err) if process_gone(&err) => continue,
                    Err(_) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, ffi::OsString, os::unix::fs::symlink, path::PathBuf};

    fn fixture() -> (tempfile::TempDir, TaskId, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let id = TaskId::now_v7();
        let wt = root.path().join(id.to_string());
        fs::create_dir_all(wt.join("target/debug")).unwrap();
        fs::write(wt.join("target/CACHEDIR.TAG"), "marca ficticia").unwrap();
        (root, id, wt)
    }

    #[test]
    fn process_gone_only_for_missing_process_errors() {
        assert!(process_gone(&io::Error::from_raw_os_error(libc::ESRCH)));
        assert!(process_gone(&io::ErrorKind::NotFound.into()));
        assert!(!process_gone(&io::ErrorKind::PermissionDenied.into()));
        assert!(!process_gone(&io::Error::from_raw_os_error(libc::EIO)));
    }

    #[test]
    fn worktree_busy_detects_active_pid_among_missing_cwds() {
        let (root, _, wt) = fixture();
        let proc_root = root.path().join("proc");
        fs::create_dir_all(proc_root.join("101")).unwrap();
        fs::create_dir(proc_root.join("102")).unwrap();
        assert!(!worktree_busy(&proc_root, &wt).unwrap());
        symlink(wt.join("target/debug"), proc_root.join("102/cwd")).unwrap();
        assert!(worktree_busy(&proc_root, &wt).unwrap());
    }

    #[derive(Clone, Copy, Debug)]
    enum ProbeSite {
        Cwd,
        Metadata,
        Comm,
    }

    /// Doble con dos PID en orden fijo. La primera lectura pedida devuelve ESRCH;
    /// metadata y comm llegan ahí solo tras un PermissionDenied en el cwd.
    struct ProcProbe {
        calls: RefCell<Vec<(String, &'static str)>>,
        site: ProbeSite,
        second_cwd: PathBuf,
        uid: u32,
    }

    impl ProcProbe {
        fn note(&self, path: &Path, op: &'static str) -> String {
            let pid = match path.file_name().and_then(|name| name.to_str()) {
                Some("cwd" | "comm") => path
                    .parent()
                    .and_then(|parent| parent.file_name())
                    .and_then(|name| name.to_str())
                    .unwrap_or("")
                    .to_owned(),
                Some(name) => name.to_owned(),
                None => String::new(),
            };
            self.calls.borrow_mut().push((pid.clone(), op));
            pid
        }
    }

    impl ProcFs for ProcProbe {
        type Entries = std::vec::IntoIter<io::Result<OsString>>;

        fn read_dir(&self, _proc_root: &Path) -> io::Result<Self::Entries> {
            Ok(vec![Ok(OsString::from("101")), Ok(OsString::from("102"))].into_iter())
        }

        fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
            match self.note(path, "cwd").as_str() {
                "101" => match self.site {
                    ProbeSite::Cwd => Err(io::Error::from_raw_os_error(libc::ESRCH)),
                    ProbeSite::Metadata | ProbeSite::Comm => {
                        Err(io::Error::from(io::ErrorKind::PermissionDenied))
                    }
                },
                "102" => Ok(self.second_cwd.clone()),
                _ => Err(io::Error::from_raw_os_error(libc::EIO)),
            }
        }

        fn metadata(&self, path: &Path) -> io::Result<u32> {
            match self.note(path, "metadata").as_str() {
                "101" if matches!(self.site, ProbeSite::Metadata) => {
                    Err(io::Error::from_raw_os_error(libc::ESRCH))
                }
                "101" if matches!(self.site, ProbeSite::Comm) => Ok(self.uid),
                _ => Err(io::Error::from_raw_os_error(libc::EIO)),
            }
        }

        fn read_to_string(&self, path: &Path) -> io::Result<String> {
            match self.note(path, "comm").as_str() {
                "101" if matches!(self.site, ProbeSite::Comm) => {
                    Err(io::Error::from_raw_os_error(libc::ESRCH))
                }
                _ => Err(io::Error::from_raw_os_error(libc::EIO)),
            }
        }
    }

    fn expected_calls(site: ProbeSite) -> &'static [(&'static str, &'static str)] {
        match site {
            ProbeSite::Cwd => &[("101", "cwd"), ("102", "cwd")],
            ProbeSite::Metadata => &[("101", "cwd"), ("101", "metadata"), ("102", "cwd")],
            ProbeSite::Comm => &[
                ("101", "cwd"),
                ("101", "metadata"),
                ("101", "comm"),
                ("102", "cwd"),
            ],
        }
    }

    #[test]
    fn worktree_busy_skips_esrch_and_follows_the_next_cwd() {
        let (root, _, wt) = fixture();
        let uid = fs::metadata(&wt).unwrap().uid();
        let proc_root = Path::new("/proc-doble");
        for site in [ProbeSite::Cwd, ProbeSite::Metadata, ProbeSite::Comm] {
            for inside in [false, true] {
                let second_cwd = if inside {
                    wt.join("target")
                } else {
                    root.path().join("fuera")
                };
                let probe = ProcProbe {
                    calls: RefCell::new(Vec::new()),
                    site,
                    second_cwd,
                    uid,
                };
                let busy = worktree_busy_with(&probe, proc_root, &wt).unwrap();
                assert_eq!(busy, inside, "{site:?} dentro={inside}");
                let calls = probe.calls.borrow();
                let got: Vec<_> = calls.iter().map(|(pid, op)| (pid.as_str(), *op)).collect();
                assert_eq!(got, expected_calls(site), "{site:?} dentro={inside}");
            }
        }
    }

    #[test]
    fn whole_target_is_removed_without_following_internal_links() {
        let (root, id, wt) = fixture();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("conservar"), "").unwrap();
        symlink(outside.path(), wt.join("target/debug/enlace")).unwrap();
        clean_if(root.path(), id, || Ok(true)).unwrap();
        assert!(!wt.join("target").exists());
        assert!(outside.path().join("conservar").exists());
    }

    #[test]
    fn parent_replacement_does_not_redirect_cleanup() {
        let (root, id, wt) = fixture();
        let moved = root.path().join("movido");
        let result = clean_if(root.path(), id, || {
            fs::rename(&wt, &moved).unwrap();
            fs::create_dir_all(wt.join("target")).unwrap();
            fs::write(wt.join("target/CACHEDIR.TAG"), "sustituto").unwrap();
            Ok(true)
        });
        assert!(result.is_err());
        assert!(moved.join("target/CACHEDIR.TAG").is_file());
        assert!(wt.join("target/CACHEDIR.TAG").is_file());
    }

    #[test]
    fn target_or_worktree_symlink_is_rejected() {
        let (root, id, wt) = fixture();
        let outside = tempfile::tempdir().unwrap();
        fs::rename(wt.join("target"), outside.path().join("target")).unwrap();
        symlink(outside.path().join("target"), wt.join("target")).unwrap();
        assert!(clean_if(root.path(), id, || Ok(true)).is_err());
        assert!(outside.path().join("target/CACHEDIR.TAG").is_file());
        fs::remove_dir_all(&wt).unwrap();
        symlink(outside.path(), &wt).unwrap();
        assert!(clean_if(root.path(), id, || Ok(true)).is_err());
        assert!(outside.path().join("target/CACHEDIR.TAG").is_file());
    }

    #[test]
    fn traversal_rejects_a_mount_boundary() {
        // /proc está montado en Linux; se usa el mismo helper que durante el borrado.
        let root = openat2(CWD, "/", DIR, Mode::empty(), ResolveFlags::empty()).unwrap();
        assert_eq!(below(&root, "proc", DIR).unwrap_err(), Errno::XDEV);
    }

    #[test]
    fn manual_cargo_using_target_from_outside_prevents_cleanup() {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };

        let (root, id, wt) = fixture();
        let cargo = tempfile::tempdir().unwrap();
        let dir = cargo.path();
        fs::create_dir(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = 'prueba_target'\nversion = '0.1.0'\nedition = '2024'\n",
        )
        .unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("build.rs"),
            r#"fn main() {
                std::fs::write("compilando", "").unwrap();
                for _ in 0..400 {
                    if std::path::Path::new("seguir").exists() { return; }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                panic!("no se liberó la compilación de prueba");
            }"#,
        )
        .unwrap();
        let start = || {
            Command::new("cargo")
                .args(["check", "--offline"])
                .env("CARGO_TARGET_DIR", wt.join("target"))
                .env_remove("CARGO_BUILD_BUILD_DIR")
                .env_remove("RUSTC_WRAPPER")
                .current_dir(dir)
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        };
        let wait_started = || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !dir.join("compilando").exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            dir.join("compilando").exists()
        };
        let mut child = start();
        let started = wait_started();
        let blocked = clean_if(root.path(), id, || Ok(true));
        let preserved = wt.join("target/CACHEDIR.TAG").is_file();
        fs::write(dir.join("seguir"), "").unwrap();
        let finished = child.wait().unwrap();
        assert!(started && finished.success());
        assert!(!blocked.unwrap());
        assert!(preserved);
        fs::remove_file(dir.join("compilando")).unwrap();
        fs::remove_file(dir.join("seguir")).unwrap();
        let mut after = None;
        let mut started_after = false;
        let cleaned = clean_if_with_retirement(
            root.path(),
            id,
            || Ok(true),
            || {
                after = Some(start());
                started_after = wait_started();
            },
        );
        fs::write(dir.join("seguir"), "").unwrap();
        let finished_after = after.unwrap().wait().unwrap();
        assert!(started_after && finished_after.success());
        assert!(cleaned.unwrap());
        assert!(!wt.join(RETIRED).exists());
        assert!(wt.join("target/CACHEDIR.TAG").is_file());
    }
}
