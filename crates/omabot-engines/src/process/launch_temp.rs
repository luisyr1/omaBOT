//! Temporal acreditado de un arranque. Solo se borra al confirmar el fin de la ejecución.

use std::{
    ffi::{CStr, CString, OsStr},
    fs::{self, File, Permissions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
};

use super::LandlockPath;

pub(super) mod recovery;

const UNUSED: u8 = 0;
const UNCONFIRMED: u8 = 1;
const FINISHED: u8 = 2;

#[derive(Debug)]
pub struct LaunchTemp {
    root: LandlockPath,
    parent_root: LandlockPath,
    data: Option<LandlockPath>,
    parent: File,
    name: CString,
    record: Option<File>,
    state: AtomicU8,
}

impl LaunchTemp {
    /// Prepara la identidad de los apuntes sin inspeccionar engine-tmp.
    pub fn prepare_recovery_records() {
        recovery::prepare_records();
    }

    pub(super) fn recovery_confirmation(&self) -> Option<recovery::Confirmation> {
        recovery::Confirmation::new(self.data.as_ref()?.path())
    }

    /// El padre es exclusivo del daemon. Ninguna regla de motor concede escritura en él.
    pub fn create(parent: &LandlockPath, prefix: &str) -> io::Result<Self> {
        Self::publish(parent, prefix, |_| {}, |_| {})
    }

    pub fn create_managed(data: &Path) -> io::Result<Self> {
        let parent = LandlockPath::managed_directory(data, &data.join("engine-tmp"), true)?;
        check_owned(parent.directory()?, true)?;
        let data = LandlockPath::open_directory(data)?;
        let mut temp = Self::create(&parent, "run-")?;
        temp.data = Some(data);
        match recovery::record(&temp) {
            Ok(record) => temp.record = Some(record),
            Err(_) => tracing::warn!(
                "no se pudo crear el apunte del temporal del motor; no se recogerá al reiniciar"
            ),
        }
        Ok(temp)
    }

    fn publish(
        parent: &LandlockPath,
        prefix: &str,
        before_open: impl FnOnce(&Path),
        after_publish: impl FnOnce(&Path),
    ) -> io::Result<Self> {
        if parent.path().to_str().is_none() {
            return Err(io::Error::other("la ruta del temporal no es UTF-8"));
        }
        parent.verify()?;
        let parent_fd = parent.directory()?.try_clone()?;
        check_owned(&parent_fd, false)?;
        let stage = tempfile::Builder::new()
            .prefix(".stage-")
            .rand_bytes(16)
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(fd_path(&parent_fd))?;
        let stage_path = stage.keep();
        let stage_name = stage_path.file_name().ok_or_else(changed)?;
        let visible = parent.path().join(format!(
            "{prefix}{}",
            stage_name.to_string_lossy().trim_start_matches(".stage-")
        ));
        let result = (|| {
            let stage_name = c_name(stage_name)?;
            let stage_fd = open_entry(&parent_fd, &stage_name, libc::O_DIRECTORY)?;
            check_owned(&stage_fd, true)?;
            let private = c"privado";
            // SAFETY: el descriptor y el nombre constante son válidos durante la llamada.
            if unsafe { libc::mkdirat(stage_fd.as_raw_fd(), private.as_ptr(), 0o700) } < 0 {
                return Err(io::Error::last_os_error());
            }
            before_open(&fd_path(&stage_fd).join("privado"));
            let directory = open_entry(&stage_fd, private, libc::O_DIRECTORY)?;
            check_empty_private(&directory)?;
            let root = LandlockPath::from_directory(visible.clone(), directory)?;
            let name = c_name(visible.file_name().ok_or_else(changed)?)?;
            // SAFETY: nombres y descriptores siguen vivos. No se reemplaza una entrada existente.
            if unsafe {
                libc::renameat2(
                    stage_fd.as_raw_fd(),
                    private.as_ptr(),
                    parent_fd.as_raw_fd(),
                    name.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            } < 0
            {
                return Err(io::Error::last_os_error());
            }
            after_publish(&visible);
            root.verify()?;
            same_entry(&parent_fd, &name, root.directory()?)?;
            check_empty_private(root.directory()?)?;
            same_entry(&parent_fd, &stage_name, &stage_fd)?;
            unlink(&parent_fd, &stage_name, libc::AT_REMOVEDIR)?;
            Ok(Self {
                root,
                parent_root: parent.clone(),
                data: None,
                parent: parent_fd,
                name,
                record: None,
                state: AtomicU8::new(UNUSED),
            })
        })();
        if let Err(error) = &result {
            let stage = parent.path().join(stage_name);
            tracing::warn!(path = %visible.display(), stage = %stage.display(), %error, "se conserva un temporal de motor no acreditado");
        }
        result
    }

    pub fn root(&self) -> &LandlockPath {
        &self.root
    }

    pub(super) fn claim(&self) -> io::Result<()> {
        self.state
            .compare_exchange(UNUSED, UNCONFIRMED, Ordering::Relaxed, Ordering::Relaxed)
            .map(|_| ())
            .map_err(|_| io::Error::other("el temporal ya se asignó a un arranque"))
    }

    pub(super) fn finished(&self) {
        self.state.store(FINISHED, Ordering::Relaxed);
    }

    fn clean(&self) -> io::Result<()> {
        self.verify_parent()?;
        self.root.verify()?;
        let plan = Removal::scan(
            &self.parent,
            self.name.clone(),
            self.root.directory()?.try_clone()?,
            0,
        )?;
        plan.verify(&self.parent)?;
        self.verify_parent()?;
        plan.remove(&self.parent, &|| self.parent_root.verify(), &mut |_| Ok(()))?;
        if let Some(record) = &self.record {
            self.verify_parent()?;
            recovery::remove_record(&self.parent, &recovery::record_name(&self.name), record)?;
        }
        Ok(())
    }

    fn verify_parent(&self) -> io::Result<()> {
        self.parent_root.verify()?;
        check_owned(&self.parent, self.data.is_some())?;
        if let Some(data) = &self.data {
            data.verify()?;
            LandlockPath::managed_directory(data.path(), self.parent_root.path(), false)?;
            self.parent_root.verify()?;
        }
        Ok(())
    }
}

impl Drop for LaunchTemp {
    fn drop(&mut self) {
        let result = if *self.state.get_mut() == UNCONFIRMED {
            Err(io::Error::other(
                "no se pudo confirmar la salida de todos los descendientes",
            ))
        } else {
            self.clean()
        };
        if let Err(error) = result {
            tracing::warn!(path = %self.root.path().display(), %error, "se conserva el temporal del motor");
        }
    }
}

fn changed() -> io::Error {
    io::Error::other("el temporal del motor no conserva su identidad o sus permisos")
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(io::Error::other)
}

fn fd_path(directory: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(directory.as_raw_fd().to_string())
}

fn check_owned(directory: &File, private: bool) -> io::Result<()> {
    let meta = directory.metadata()?;
    // SAFETY: geteuid no recibe punteros ni modifica memoria.
    if meta.uid() != unsafe { libc::geteuid() }
        || if private {
            meta.mode() & 0o7777 != 0o700
        } else {
            meta.mode() & 0o022 != 0
        }
    {
        return Err(changed());
    }
    Ok(())
}

fn check_empty_private(directory: &File) -> io::Result<()> {
    check_owned(directory, true)?;
    if fs::read_dir(fd_path(directory))?
        .next()
        .transpose()?
        .is_some()
    {
        return Err(changed());
    }
    Ok(())
}

fn open_entry(parent: &File, name: &std::ffi::CStr, flags: i32) -> io::Result<File> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    const NO_XDEV: u64 = 0x01;
    const NO_SYMLINKS: u64 = 0x04;
    const BENEATH: u64 = 0x08;
    let how = OpenHow {
        flags: (flags | libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64,
        mode: 0,
        resolve: NO_XDEV | NO_SYMLINKS | BENEATH,
    };
    // SAFETY: el descriptor sigue abierto y nombre y parámetros son válidos durante la llamada.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent.as_raw_fd(),
            name.as_ptr(),
            &raw const how,
            size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat2 acaba de devolver un descriptor propio.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn same_entry(parent: &File, name: &CString, expected: &File) -> io::Result<()> {
    let a = open_entry(parent, name, 0)?.metadata()?;
    let b = expected.metadata()?;
    if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
        return Err(changed());
    }
    Ok(())
}

fn unlink(parent: &File, name: &CString, flags: i32) -> io::Result<()> {
    // SAFETY: el descriptor y el nombre relativo viven durante la llamada.
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), flags) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Removal {
    name: CString,
    file: File,
    children: Option<Vec<Self>>,
}

impl Removal {
    // No se borra nada mientras se inspecciona el árbol. Si no caben los
    // descriptores o se encuentra un montaje o un error, se conserva entero.
    fn scan(parent: &File, name: CString, file: File, depth: usize) -> io::Result<Self> {
        Self::scan_with(parent, name, file, depth, &|_| Ok(()))
    }

    fn scan_with(
        parent: &File,
        name: CString,
        file: File,
        depth: usize,
        check: &dyn Fn(&fs::Metadata) -> io::Result<()>,
    ) -> io::Result<Self> {
        if depth >= 128 {
            return Err(io::Error::other(
                "el temporal del motor supera la profundidad de limpieza",
            ));
        }
        same_entry(parent, &name, &file)?;
        let metadata = file.metadata()?;
        check(&metadata)?;
        let children = if metadata.is_dir() {
            // SAFETY: geteuid no recibe punteros ni modifica memoria.
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o700 != 0o700 {
                return Err(io::Error::other(
                    "una carpeta del temporal no permite una limpieza completa",
                ));
            }
            Some(
                fs::read_dir(fd_path(&file))?
                    .map(|entry| {
                        let name = c_name(&entry?.file_name())?;
                        let child = open_entry(&file, &name, 0)?;
                        Self::scan_with(&file, name, child, depth + 1, check)
                    })
                    .collect::<io::Result<_>>()?,
            )
        } else {
            None
        };
        Ok(Self {
            name,
            file,
            children,
        })
    }

    fn verify(&self, parent: &File) -> io::Result<()> {
        same_entry(parent, &self.name, &self.file)?;
        if let Some(children) = &self.children {
            for child in children {
                child.verify(&self.file)?;
            }
        }
        Ok(())
    }

    // Solo se ejecuta tras verificar el árbol y confirmar que no quedan
    // miembros del único arranque al que se concedió escritura.
    fn remove(
        &self,
        parent: &File,
        verify_ancestors: &dyn Fn() -> io::Result<()>,
        before_entry: &mut dyn FnMut(&CStr) -> io::Result<()>,
    ) -> io::Result<()> {
        before_entry(&self.name)?;
        let verify_here = || {
            verify_ancestors()?;
            same_entry(parent, &self.name, &self.file)
        };
        verify_here()?;
        let flags = if let Some(children) = &self.children {
            for child in children {
                child.remove(&self.file, &verify_here, before_entry)?;
            }
            libc::AT_REMOVEDIR
        } else {
            0
        };
        verify_here()?;
        unlink(parent, &self.name, flags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn private_unique_and_does_not_follow_links() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let marker = outside.path().join("conservar");
        fs::write(&marker, "fuera").unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let first = LaunchTemp::create(&parent, "run-").unwrap();
        let second = LaunchTemp::create(&parent, "run-").unwrap();
        let root = first.root().path().to_owned();
        assert_ne!(root, second.root().path());
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("sub/fichero"), "dentro").unwrap();
        symlink(outside.path(), root.join("sub/enlace")).unwrap();
        drop(first);
        assert!(!root.exists());
        assert!(second.root().path().exists());
        assert_eq!(fs::read_to_string(marker).unwrap(), "fuera");
    }

    #[test]
    fn keeps_replacement_and_original_if_identity_changes() {
        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let temp = LaunchTemp::create(&parent, "run-").unwrap();
        let root = temp.root().path().to_owned();
        let moved = dir.path().join("movido");
        fs::write(root.join("original"), "original").unwrap();
        fs::rename(&root, &moved).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("sustituto"), "sustituto").unwrap();
        drop(temp);
        assert!(root.join("sustituto").exists());
        assert!(moved.join("original").exists());
    }

    #[test]
    fn refuses_replacement_before_first_public_open() {
        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let moved = dir.path().join("original");
        let mut substitute = None;
        let outcome = LaunchTemp::publish(
            &parent,
            "run-",
            |_| {},
            |entry| {
                fs::rename(entry, &moved).unwrap();
                fs::create_dir(entry).unwrap();
                fs::set_permissions(entry, Permissions::from_mode(0o700)).unwrap();
                substitute = Some(entry.to_owned());
            },
        );
        assert!(outcome.is_err());
        assert!(moved.is_dir());
        assert!(substitute.unwrap().is_dir());
    }

    #[test]
    fn refuses_moved_child_during_removal() {
        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let temp = LaunchTemp::create(&parent, "run-").unwrap();
        temp.claim().unwrap();
        let root = temp.root().path();
        fs::create_dir(root.join("hija")).unwrap();
        fs::write(root.join("hija/fichero"), "original").unwrap();
        fs::write(root.join("otro"), "intacto").unwrap();
        let plan = Removal::scan(
            &temp.parent,
            temp.name.clone(),
            temp.root.directory().unwrap().try_clone().unwrap(),
            0,
        )
        .unwrap();
        let moved = dir.path().join("movida");
        plan.verify(&temp.parent).unwrap();
        let result = plan.remove(&temp.parent, &|| Ok(()), &mut |name| {
            if name == c"fichero" {
                fs::rename(root.join("hija"), &moved)?;
                fs::create_dir(root.join("hija"))?;
            }
            Ok(())
        });
        assert!(result.is_err());
        assert!(moved.join("fichero").is_file());
    }

    #[test]
    fn refuses_nonempty_substitute_before_opening_staged_directory() {
        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let moved = dir.path().join("original");
        let mut stage = None;
        let result = LaunchTemp::publish(
            &parent,
            "run-",
            |entry| {
                stage = Some(entry.canonicalize().unwrap());
                fs::rename(entry, &moved).unwrap();
                fs::create_dir(entry).unwrap();
                fs::set_permissions(entry, Permissions::from_mode(0o700)).unwrap();
                fs::write(entry.join("ajeno"), "intacto").unwrap();
            },
            |_| panic!("no se debe publicar"),
        );
        assert!(result.is_err());
        assert!(moved.is_dir());
        assert!(stage.unwrap().join("ajeno").is_file());
    }

    #[test]
    fn keeps_temp_if_managed_ancestor_permissions_change() {
        let data = tempfile::tempdir().unwrap();
        let temp = LaunchTemp::create_managed(data.path()).unwrap();
        let path = temp.root().path().to_owned();
        fs::set_permissions(data.path(), Permissions::from_mode(0o770)).unwrap();
        assert!(LaunchTemp::create_managed(data.path()).is_err());
        drop(temp);
        assert!(path.is_dir());
    }

    #[test]
    fn removal_stops_on_intermediate_error() {
        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let temp = LaunchTemp::create(&parent, "run-").unwrap();
        temp.claim().unwrap();
        let root = temp.root().path();
        for name in ["a", "b", "c"] {
            fs::write(root.join(name), "ficticio").unwrap();
        }
        let mut plan = Removal::scan(
            &temp.parent,
            temp.name.clone(),
            temp.root.directory().unwrap().try_clone().unwrap(),
            0,
        )
        .unwrap();
        plan.children
            .as_mut()
            .unwrap()
            .sort_by(|a, b| a.name.cmp(&b.name));
        let result = plan.remove(&temp.parent, &|| Ok(()), &mut |name| {
            if name == c"b" {
                return Err(io::Error::other("fallo simulado"));
            }
            Ok(())
        });
        assert!(result.is_err());
        assert!(!root.join("a").exists());
        assert!(root.join("b").exists() && root.join("c").exists());
    }

    #[test]
    fn inspection_error_leaves_tree_intact() {
        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let temp = LaunchTemp::create(&parent, "run-").unwrap();
        let root = temp.root().path().to_owned();
        fs::write(root.join("conservar"), "intacto").unwrap();
        let protected = root.join("protegida");
        fs::create_dir(&protected).unwrap();
        fs::write(protected.join("conservar"), "también intacto").unwrap();
        fs::set_permissions(&protected, Permissions::from_mode(0o500)).unwrap();
        drop(temp);
        assert_eq!(
            fs::read_to_string(root.join("conservar")).unwrap(),
            "intacto"
        );
        assert!(protected.join("conservar").is_file());
        fs::set_permissions(&protected, Permissions::from_mode(0o700)).unwrap();
    }
}
