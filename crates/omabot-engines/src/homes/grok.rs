//! Base inactiva de #113. No descubre credenciales ni se conecta al arranque.

use std::ffi::CString;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const AUTH_FILE: &str = "auth.json";
const MAX_AUTH_BYTES: u64 = 1024 * 1024;

fn auth_too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "el fichero de sesión de Grok supera el límite de 1 MiB",
    )
}

/// Abre una ruta sin seguir enlaces en ningún componente. Sin alternativa insegura
/// si el núcleo no admite openat2.
fn open_no_links(parent: libc::c_int, path: &Path, flags: i32) -> io::Result<File> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let path = CString::new(path.as_os_str().as_encoded_bytes())?;
    let how = OpenHow {
        flags: (flags | libc::O_RDONLY | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: 0x04, // RESOLVE_NO_SYMLINKS
    };
    // SAFETY: el nombre y los parámetros son válidos durante la llamada.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent,
            path.as_ptr(),
            &raw const how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat2 acaba de devolver un descriptor propio.
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn fd_path(directory: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(directory.as_raw_fd().to_string())
}

/// `bot_root` es la carpeta ya provisionada y controlada por omaBOT para ese bot.
fn prepare_directory(bot_root: &Path) -> io::Result<File> {
    let root = open_no_links(libc::AT_FDCWD, bot_root, libc::O_DIRECTORY)?;
    match DirBuilder::new()
        .mode(0o700)
        .create(fd_path(&root).join("grok"))
    {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        result => result?,
    }
    let directory = open_no_links(root.as_raw_fd(), Path::new("grok"), libc::O_DIRECTORY)?;
    if directory.metadata()?.permissions().mode() & 0o7777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "la carpeta de Grok no tiene permisos 0700",
        ));
    }
    Ok(directory)
}

/// Importa desde una carpeta explícita sin modificarla ni sustituir una copia previa.
#[allow(
    dead_code,
    reason = "la activación con consentimiento queda para otro corte de #113"
)]
fn import_auth(bot_root: &Path, source_home: &Path) -> io::Result<()> {
    let mut source = open_no_links(
        libc::AT_FDCWD,
        &source_home.join(AUTH_FILE),
        libc::O_NONBLOCK,
    )?;
    validate_source(&source)?;
    let destination = prepare_directory(bot_root)?;
    copy_auth(&destination, &mut source)
}

fn validate_source(source: &File) -> io::Result<()> {
    let metadata = source.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "el origen de la sesión de Grok no es un fichero ordinario",
        ));
    }
    if metadata.len() > MAX_AUTH_BYTES {
        return Err(auth_too_large());
    }
    Ok(())
}

fn copy_auth(destination: &File, source: &mut impl Read) -> io::Result<()> {
    let directory = fd_path(destination);
    let mut staging = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o600))
        .tempfile_in(&directory)?;
    staging
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    // El byte extra distingue el límite exacto de un origen que sigue creciendo.
    let copied = io::copy(&mut source.take(MAX_AUTH_BYTES + 1), staging.as_file_mut())?;
    if copied > MAX_AUTH_BYTES {
        return Err(auth_too_large());
    }
    staging.as_file().sync_all()?;
    staging
        .persist_noclobber(directory.join(AUTH_FILE))
        .map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;
    use std::os::unix::fs::symlink;

    const FIXTURE: &[u8] = br#"{"fixture":"ficticia"}"#;

    #[test]
    fn copies_with_private_permissions_without_changing_original_or_replacing_destination() {
        let personal = tempfile::tempdir().unwrap();
        let bot = tempfile::tempdir().unwrap();
        let original = personal.path().join(AUTH_FILE);
        fs::write(&original, FIXTURE).unwrap();
        let mode = fs::metadata(&original).unwrap().permissions().mode();
        let directory = bot.path().join("grok");
        let destination = directory.join(AUTH_FILE);

        import_auth(bot.path(), personal.path()).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), FIXTURE);
        for (path, expected) in [(&directory, 0o700), (&destination, 0o600)] {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o7777,
                expected
            );
        }
        fs::write(&destination, br#"{"fixture":"otra"}"#).unwrap();
        assert_eq!(
            import_auth(bot.path(), personal.path()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(destination).unwrap(), br#"{"fixture":"otra"}"#);
        assert_eq!(fs::read(&original).unwrap(), FIXTURE);
        assert_eq!(fs::metadata(original).unwrap().permissions().mode(), mode);
        assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
    }

    #[test]
    fn rejects_missing_source_and_source_symlinks() {
        let personal = tempfile::tempdir().unwrap();
        let bot = tempfile::tempdir().unwrap();
        assert_eq!(
            import_auth(bot.path(), personal.path()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let fixture = personal.path().join("fixture");
        fs::write(&fixture, FIXTURE).unwrap();
        let original = personal.path().join(AUTH_FILE);
        symlink(&fixture, &original).unwrap();
        assert!(import_auth(bot.path(), personal.path()).is_err());
        fs::remove_file(&original).unwrap();
        fs::write(original, FIXTURE).unwrap();
        let alias = bot.path().join("personal");
        symlink(personal.path(), &alias).unwrap();
        assert!(import_auth(bot.path(), &alias).is_err());
        assert!(!bot.path().join("grok").exists());
    }

    #[test]
    fn rejects_destination_symlinks_without_touching_their_targets() {
        let personal = tempfile::tempdir().unwrap();
        let bot = tempfile::tempdir().unwrap();
        let original = personal.path().join(AUTH_FILE);
        fs::write(&original, FIXTURE).unwrap();
        let directory = bot.path().join("grok");
        symlink(personal.path(), &directory).unwrap();
        assert!(import_auth(bot.path(), personal.path()).is_err());
        fs::remove_file(&directory).unwrap();
        prepare_directory(bot.path()).unwrap();
        let destination = directory.join(AUTH_FILE);
        symlink(&original, &destination).unwrap();
        assert!(import_auth(bot.path(), personal.path()).is_err());
        assert_eq!(fs::read_link(destination).unwrap(), original);
        assert_eq!(fs::read(original).unwrap(), FIXTURE);
    }

    #[test]
    fn rejects_oversized_source_before_preparing_destination() {
        let personal = tempfile::tempdir().unwrap();
        let bot = tempfile::tempdir().unwrap();
        let original = File::create(personal.path().join(AUTH_FILE)).unwrap();
        original.set_len(MAX_AUTH_BYTES + 1).unwrap();

        assert_eq!(
            import_auth(bot.path(), personal.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!bot.path().join("grok").exists());
        assert_eq!(original.metadata().unwrap().len(), MAX_AUTH_BYTES + 1);
    }

    #[test]
    fn rejects_growth_after_metadata_check_without_leaving_copy_or_staging_file() {
        let personal = tempfile::tempdir().unwrap();
        let bot = tempfile::tempdir().unwrap();
        let path = personal.path().join(AUTH_FILE);
        let writer = File::create(&path).unwrap();
        writer.set_len(MAX_AUTH_BYTES).unwrap();
        let mut source = open_no_links(libc::AT_FDCWD, &path, libc::O_NONBLOCK).unwrap();
        validate_source(&source).unwrap();
        writer.set_len(MAX_AUTH_BYTES + 2).unwrap();
        let directory = prepare_directory(bot.path()).unwrap();

        assert_eq!(
            copy_auth(&directory, &mut source).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(source.stream_position().unwrap(), MAX_AUTH_BYTES + 1);
        assert!(fs::read_dir(fd_path(&directory)).unwrap().next().is_none());
    }

    #[test]
    fn accepts_exact_size_limit() {
        let bot = tempfile::tempdir().unwrap();
        let directory = prepare_directory(bot.path()).unwrap();
        copy_auth(&directory, &mut io::repeat(b'x').take(MAX_AUTH_BYTES)).unwrap();
        assert_eq!(
            fs::metadata(fd_path(&directory).join(AUTH_FILE))
                .unwrap()
                .len(),
            MAX_AUTH_BYTES
        );
    }

    #[test]
    fn partial_read_failure_leaves_no_copy_or_staging_file() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("fallo simulado"))
            }
        }

        let bot = tempfile::tempdir().unwrap();
        let directory = prepare_directory(bot.path()).unwrap();
        assert!(copy_auth(&directory, &mut FIXTURE.chain(Broken)).is_err());
        assert!(fs::read_dir(fd_path(&directory)).unwrap().next().is_none());
    }
}
