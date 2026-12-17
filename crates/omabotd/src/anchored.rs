//! Aperturas ancladas a un directorio, comunes a Linux y macOS (#636).
//!
//! En Linux todo pasa por `openat2` con `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS |
//! RESOLVE_NO_XDEV` y `O_PATH`, como hasta ahora. macOS no tiene `openat2` ni
//! `O_PATH`, así que se recorre la ruta un componente cada vez, desde descriptores
//! y nunca desde nombres, con las mismas garantías:
//!
//! - **Sin escapes.** Solo se aceptan componentes normales: `..`, la raíz y los
//!   prefijos dan `EXDEV`, igual que `RESOLVE_BENEATH` cuando la ruta sale.
//! - **Sin enlaces.** Cada componente se abre con `O_NOFOLLOW`; un enlace da `ELOOP`.
//! - **Sin cruzar montajes.** Cada directorio y el destino deben estar en el mismo
//!   dispositivo que la raíz, o se devuelve `EXDEV`.
//! - **En lugar de `O_PATH`.** Solo se abren ficheros normales y directorios. Un
//!   dispositivo, una tubería o un socket dan `EOPNOTSUPP` sin abrirse. Se compara el
//!   inodo visto antes de abrir con el abierto; si cambia por el camino, `ESTALE`.
//!
//! No se canonicaliza una ruta para abrirla después: eso no protege de cambios
//! concurrentes. Lo que no tenga equivalente seguro en macOS debe fallar, no imitarse.

use std::fs::File;
use std::io;
use std::path::Path;

use rustix::fd::OwnedFd;
use rustix::fs::OFlags;

/// Banderas para «anclar» una entrada sin leerla. En Linux es `O_PATH`, que no
/// activa dispositivos ni bloquea en tuberías. En macOS, lectura sin bloqueo:
/// [`open_below`] solo la usa con ficheros normales y directorios.
#[cfg(target_os = "linux")]
pub(crate) const PATH: OFlags = OFlags::PATH;
#[cfg(not(target_os = "linux"))]
pub(crate) const PATH: OFlags = OFlags::RDONLY.union(OFlags::NONBLOCK);

/// Directorio anclado. Como [`PATH`], más `O_DIRECTORY`.
pub(crate) const DIR: OFlags = PATH.union(OFlags::DIRECTORY);

/// Abre `rel` por debajo de `root` sin salir de él, sin seguir enlaces y sin cruzar
/// montajes. Errores: `ENOENT`, `ELOOP` (enlace), `EXDEV` (sale o cruza un montaje),
/// `EEXIST` (con `O_CREAT | O_EXCL`) y, solo en macOS, `EOPNOTSUPP` y `ESTALE`.
pub(crate) fn open_below(
    root: &OwnedFd,
    rel: &Path,
    flags: OFlags,
    mode: rustix::fs::Mode,
) -> rustix::io::Result<OwnedFd> {
    imp::open_below(root, rel, flags, mode)
}

/// Abre un directorio absoluto sin seguir enlaces en ningún componente
/// (`RESOLVE_NO_SYMLINKS`). Pensado para rutas ya canonicalizadas.
pub(crate) fn open_dir_no_symlinks(path: &Path) -> rustix::io::Result<OwnedFd> {
    imp::open_dir_no_symlinks(path)
}

/// Abre un directorio siguiendo enlaces: la ruta la pone el daemon y puede pasar
/// por enlaces de la persona (p. ej. `~/Projects` enlazado).
pub(crate) fn open_dir_following(path: &Path) -> rustix::io::Result<OwnedFd> {
    rustix::fs::openat(
        rustix::fs::CWD,
        path,
        DIR | OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
}

/// Abre para lectura el mismo inodo que ancla `fd`, no su nombre.
pub(crate) fn reopen_for_read(fd: &OwnedFd) -> io::Result<File> {
    imp::reopen_for_read(fd)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::path::Path;

    use rustix::fd::OwnedFd;
    use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};

    pub(super) fn open_below(
        root: &OwnedFd,
        rel: &Path,
        flags: OFlags,
        mode: Mode,
    ) -> rustix::io::Result<OwnedFd> {
        openat2(
            root,
            rel,
            flags | OFlags::CLOEXEC,
            mode,
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        )
    }

    pub(super) fn open_dir_no_symlinks(path: &Path) -> rustix::io::Result<OwnedFd> {
        openat2(
            CWD,
            path,
            super::DIR | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
    }

    pub(super) fn reopen_for_read(fd: &OwnedFd) -> io::Result<File> {
        File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsFd, BorrowedFd};
    use std::path::{Component, Path};

    use rustix::fd::OwnedFd;
    use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, fstat, openat, statat};
    use rustix::io::Errno;

    /// Componentes normales de `rel`. `..`, raíz o prefijo: `EXDEV`, como `RESOLVE_BENEATH`.
    fn normal_components(rel: &Path) -> rustix::io::Result<Vec<&OsStr>> {
        let mut names = Vec::new();
        for component in rel.components() {
            match component {
                Component::Normal(name) => names.push(name),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(Errno::XDEV);
                }
            }
        }
        Ok(names)
    }

    /// Abre un directorio intermedio sin seguir enlaces y comprueba el dispositivo.
    fn step(parent: BorrowedFd<'_>, name: &OsStr, dev: Option<u64>) -> rustix::io::Result<OwnedFd> {
        let fd = openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| match e {
            // macOS da ENOTDIR, no ELOOP, con O_NOFOLLOW|O_DIRECTORY sobre un enlace.
            // Solo se mira para elegir el error, como Linux; no se abre nada más.
            Errno::NOTDIR
                if statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                    .is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Symlink) =>
            {
                Errno::LOOP
            }
            other => other,
        })?;
        if let Some(dev) = dev
            && fstat(&fd)?.st_dev as u64 != dev
        {
            return Err(Errno::XDEV);
        }
        Ok(fd)
    }

    pub(super) fn open_below(
        root: &OwnedFd,
        rel: &Path,
        flags: OFlags,
        mode: Mode,
    ) -> rustix::io::Result<OwnedFd> {
        let dev = fstat(root)?.st_dev as u64;
        let names = normal_components(rel)?;
        let Some((last, parents)) = names.split_last() else {
            // Como `openat2`: «.» es la propia raíz y una ruta vacía no existe.
            if rel.as_os_str().is_empty() {
                return Err(Errno::NOENT);
            }
            return openat(root, ".", flags | OFlags::NOFOLLOW | OFlags::CLOEXEC, mode);
        };
        let mut dir: Option<OwnedFd> = None;
        for name in parents {
            let parent = dir.as_ref().map_or(root.as_fd(), |d| d.as_fd());
            dir = Some(step(parent, name, Some(dev))?);
        }
        let parent = dir.as_ref().map_or(root.as_fd(), |d| d.as_fd());

        let before = match statat(parent, *last, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => Some(stat),
            Err(Errno::NOENT) if flags.contains(OFlags::CREATE) => None,
            Err(e) => return Err(e),
        };
        if let Some(stat) = &before {
            if flags.contains(OFlags::CREATE | OFlags::EXCL) {
                return Err(Errno::EXIST);
            }
            match FileType::from_raw_mode(stat.st_mode) {
                FileType::Symlink => return Err(Errno::LOOP),
                FileType::RegularFile | FileType::Directory => {}
                // Sin `O_PATH`, abrir un dispositivo o una tubería podría tener efectos.
                _ => return Err(Errno::OPNOTSUPP),
            }
            if stat.st_dev as u64 != dev {
                return Err(Errno::XDEV);
            }
        }
        let fd = openat(
            parent,
            *last,
            flags | OFlags::NOFOLLOW | OFlags::NOCTTY | OFlags::CLOEXEC,
            mode,
        )?;
        let after = fstat(&fd)?;
        if after.st_dev as u64 != dev {
            return Err(Errno::XDEV);
        }
        // También lo creado ahora: nada que no sea un fichero normal o un directorio.
        if !matches!(
            FileType::from_raw_mode(after.st_mode),
            FileType::RegularFile | FileType::Directory
        ) {
            return Err(Errno::OPNOTSUPP);
        }
        if let Some(stat) = before
            && (stat.st_dev, stat.st_ino) != (after.st_dev, after.st_ino)
        {
            return Err(Errno::STALE);
        }
        Ok(fd)
    }

    pub(super) fn open_dir_no_symlinks(path: &Path) -> rustix::io::Result<OwnedFd> {
        let mut dir: Option<OwnedFd> = None;
        let mut absolute = false;
        for component in path.components() {
            match component {
                Component::RootDir => {
                    absolute = true;
                    dir = Some(openat(
                        CWD,
                        "/",
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                        Mode::empty(),
                    )?);
                }
                Component::CurDir => {}
                Component::ParentDir => {
                    let parent = dir.as_ref().map_or(CWD, |d| d.as_fd());
                    dir = Some(step(parent, OsStr::new(".."), None)?);
                }
                Component::Normal(name) => {
                    let parent = dir.as_ref().map_or(CWD, |d| d.as_fd());
                    dir = Some(step(parent, name, None)?);
                }
                Component::Prefix(_) => return Err(Errno::INVAL),
            }
        }
        match dir {
            Some(fd) => Ok(fd),
            None if !absolute => openat(
                CWD,
                ".",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            ),
            None => Err(Errno::NOENT),
        }
    }

    pub(super) fn reopen_for_read(fd: &OwnedFd) -> io::Result<File> {
        // `open_below` solo abre ficheros normales y directorios, en lectura: el
        // descriptor ya es legible. Se duplica para no compartir su vida.
        Ok(File::from(fd.try_clone()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::fs::Mode;
    use rustix::io::Errno;
    use std::io::Read;
    use std::os::unix::fs::symlink;

    fn root(dir: &Path) -> OwnedFd {
        open_dir_following(dir).unwrap()
    }

    #[test]
    fn opens_regular_file_below_and_reads_same_inode() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("a/b")).unwrap();
        std::fs::write(tmp.path().join("a/b/f.txt"), "hola").unwrap();
        let fd = open_below(
            &root(tmp.path()),
            Path::new("a/b/f.txt"),
            PATH,
            Mode::empty(),
        )
        .unwrap();
        let mut text = String::new();
        reopen_for_read(&fd)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hola");
    }

    #[test]
    fn rejects_parent_and_absolute_paths() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("a")).unwrap();
        let r = root(&tmp.path().join("a"));
        for rel in ["../a", "/etc/hosts"] {
            let err = open_below(&r, Path::new(rel), PATH, Mode::empty()).unwrap_err();
            assert_eq!(err, Errno::XDEV, "{rel}");
        }
    }

    #[test]
    fn rejects_symlinks_in_any_component() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secreto"), "x").unwrap();
        std::fs::create_dir(tmp.path().join("real")).unwrap();
        std::fs::write(tmp.path().join("real/f"), "x").unwrap();
        symlink(outside.path(), tmp.path().join("dir-link")).unwrap();
        symlink(tmp.path().join("real/f"), tmp.path().join("file-link")).unwrap();
        let r = root(tmp.path());
        for rel in ["dir-link/secreto", "file-link"] {
            let err = open_below(&r, Path::new(rel), PATH, Mode::empty()).unwrap_err();
            assert_eq!(err, Errno::LOOP, "{rel}");
        }
    }

    #[test]
    fn exclusive_create_does_not_follow_or_replace() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("ya"), "x").unwrap();
        symlink(tmp.path().join("nada"), tmp.path().join("enlace")).unwrap();
        let r = root(tmp.path());
        let create = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL;
        let mode = Mode::from_raw_mode(0o600);
        assert_eq!(
            open_below(&r, Path::new("ya"), create, mode).unwrap_err(),
            Errno::EXIST
        );
        assert!(open_below(&r, Path::new("enlace"), create, mode).is_err());
        assert!(!tmp.path().join("nada").exists());
        open_below(&r, Path::new("nuevo"), create, mode).unwrap();
        assert!(tmp.path().join("nuevo").is_file());
    }

    #[test]
    fn dot_is_the_root_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let r = root(tmp.path());
        let fd = open_below(&r, Path::new("."), DIR, Mode::empty()).unwrap();
        let (a, b) = (
            rustix::fs::fstat(&r).unwrap(),
            rustix::fs::fstat(&fd).unwrap(),
        );
        assert_eq!((a.st_dev, a.st_ino), (b.st_dev, b.st_ino));
    }

    #[test]
    fn missing_entry_is_noent() {
        let tmp = tempfile::tempdir().unwrap();
        let err =
            open_below(&root(tmp.path()), Path::new("no/hay"), PATH, Mode::empty()).unwrap_err();
        assert_eq!(err, Errno::NOENT);
    }

    #[test]
    fn dir_no_symlinks_rejects_a_linked_component() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(real.join("d")).unwrap();
        symlink(real.join("d"), real.join("l")).unwrap();
        open_dir_no_symlinks(&real.join("d")).unwrap();
        assert_eq!(
            open_dir_no_symlinks(&real.join("l")).unwrap_err(),
            Errno::LOOP
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn fifo_is_not_opened_without_o_path() {
        let tmp = tempfile::tempdir().unwrap();
        let fifo = tmp.path().join("tubo");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let err =
            open_below(&root(tmp.path()), Path::new("tubo"), PATH, Mode::empty()).unwrap_err();
        assert_eq!(err, Errno::OPNOTSUPP);
    }
}
