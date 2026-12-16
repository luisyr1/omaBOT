//! Política de escritura y sockets Unix por ruta de Linux.

use std::{
    ffi::{OsStr, OsString},
    fs::{File, Metadata, OpenOptions},
    io,
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::Path,
    ptr,
};

use tokio::process::Command;

const CREATE_VERSION: libc::c_uint = 1;
const RULE_PATH_BENEATH: libc::c_int = 1;
const WRITE_FILE: u64 = 1 << 1;
// REMOVE_DIR, REMOVE_FILE y todos los MAKE_* de la ABI 1.
const REMOVE_AND_MAKE: u64 = 0x1ff0;
const REFER: u64 = 1 << 13;
const TRUNCATE: u64 = 1 << 14;
const RESOLVE_UNIX: u64 = 1 << 16;
const WRITE_ACCESS: u64 = WRITE_FILE | REMOVE_AND_MAKE | REFER | TRUNCATE;

#[repr(C, packed)]
struct PathBeneath {
    allowed_access: u64,
    parent_fd: libc::c_int,
}

fn abi() -> io::Result<libc::c_long> {
    // SAFETY: con CREATE_VERSION el núcleo espera un puntero nulo y tamaño cero.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            ptr::null::<u64>(),
            0_usize,
            CREATE_VERSION,
        )
    };
    if abi < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(abi)
    }
}

pub(super) fn configure(command: &mut Command, writable_dirs: &[&Path]) -> io::Result<()> {
    let abi = match abi() {
        Ok(abi) => abi,
        Err(error) => {
            if matches!(error.raw_os_error(), Some(libc::ENOSYS | libc::EOPNOTSUPP)) {
                tracing::warn!(%error, "Landlock no está disponible: el motor arranca sin esa protección");
                return Ok(());
            }
            return Err(error);
        }
    };
    if abi < 3 {
        tracing::warn!(
            abi,
            "Landlock no puede restringir el truncado: el motor arranca sin esa protección (se necesita ABI 3)"
        );
        return Ok(());
    }
    let mut access = WRITE_ACCESS;
    if abi >= 9 {
        access |= RESOLVE_UNIX;
    } else {
        tracing::warn!(
            abi,
            "Landlock no protege los sockets Unix por ruta (se necesita ABI 9)"
        );
    }

    let ruleset = create_ruleset(access)?;
    for path in writable_dirs {
        let target = open_target(path, libc::O_DIRECTORY)?;
        add_rule(&ruleset, &target, access)?;
    }

    // SAFETY: el hijo solo hace llamadas al núcleo y devuelve errno si fallan.
    unsafe {
        command.pre_exec(move || restrict_self(&ruleset));
    }
    Ok(())
}

fn create_ruleset(access: u64) -> io::Result<OwnedFd> {
    // SAFETY: solo se proporciona el primer campo UAPI (handled_access_fs).
    // Los campos posteriores, omitidos, no activan derechos ni ámbitos de red.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &raw const access,
            size_of::<u64>(),
            0_u32,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: la syscall devuelve un descriptor nuevo con CLOEXEC.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) })
}

fn open_target(path: &Path, flags: i32) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | flags)
        .open(path)
}

fn add_rule(ruleset: &OwnedFd, target: &File, access: u64) -> io::Result<()> {
    let rule = PathBeneath {
        allowed_access: access,
        parent_fd: target.as_raw_fd(),
    };
    // SAFETY: ambos descriptores están vivos y la regla tiene el formato UAPI.
    if unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            RULE_PATH_BENEATH,
            &raw const rule,
            0_u32,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn pin_directory(path: &Path) -> io::Result<(File, String)> {
    let file = open_target(path, libc::O_DIRECTORY | libc::O_NOFOLLOW)?;
    let id = identity(&file.metadata()?);
    Ok((file, id))
}

pub(super) fn pin_managed_directory(
    data: &Path,
    path: &Path,
    create: bool,
) -> io::Result<(File, String)> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, path::Component};

    let invalid = || io::Error::other("ruta de estado no acreditada");
    let relative = path.strip_prefix(data).map_err(|_| invalid())?;
    if !data.is_absolute() || relative.as_os_str().is_empty() {
        return Err(invalid());
    }
    let check = |file: &File| {
        let meta = file.metadata()?;
        // SAFETY: geteuid no recibe argumentos ni modifica memoria.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err(io::Error::other(
                "propietario o permisos inseguros en la ruta de estado",
            ));
        }
        Ok(meta)
    };
    let descend = |parent: &File, component: Component<'_>, create| {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        let name = CString::new(name.as_bytes()).map_err(|_| invalid())?;
        if create {
            // SAFETY: el descriptor padre y el nombre permanecen vivos durante la llamada.
            if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
        }
        // SAFETY: el nombre terminado en NUL y el descriptor padre son válidos.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat devuelve un descriptor nuevo.
        Ok(unsafe { File::from_raw_fd(fd) })
    };
    let mut directory = open_target(Path::new("/"), libc::O_DIRECTORY)?;
    for component in data.components().skip(1) {
        directory = descend(&directory, component, false)?;
    }
    let mut meta = check(&directory)?;
    for component in relative.components() {
        directory = descend(&directory, component, create)?;
        meta = check(&directory)?;
    }
    Ok((directory, identity(&meta)))
}

pub(super) fn verify_identity(path: &Path, expected: &str) -> io::Result<()> {
    if identity(&path.symlink_metadata()?) != expected {
        return Err(io::Error::other("cambió una ruta acreditada para Landlock"));
    }
    Ok(())
}

fn identity(metadata: &Metadata) -> String {
    format!("{}:{}", metadata.dev(), metadata.ino())
}

fn checked_target(path: &OsStr, expected: &OsStr, flags: i32) -> io::Result<File> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(io::Error::other("Landlock necesita rutas absolutas"));
    }
    let target = open_target(path, flags | libc::O_NOFOLLOW)?;
    if OsStr::new(&identity(&target.metadata()?)) != expected {
        return Err(io::Error::other(
            "cambió una ruta autorizada antes de aplicar Landlock",
        ));
    }
    Ok(target)
}

fn restrict_self(ruleset: &OwnedFd) -> io::Result<()> {
    // SAFETY: el descriptor sigue abierto y prctl recibe argumentos del tamaño de palabra.
    unsafe {
        let zero: libc::c_ulong = 0;
        let one: libc::c_ulong = 1;
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, one, zero, zero, zero) < 0
            || libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0_u32) < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Entrada interna del lanzador. Solo vuelve si no se pudo proteger o ejecutar el motor.
pub fn launch_landlock(args: &[OsString]) -> io::Error {
    fn launch(args: &[OsString]) -> io::Result<()> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "faltan las rutas o la orden del motor",
            )
        };
        let ([socket, socket_id], args) = args.split_first_chunk().ok_or_else(invalid)?;
        let (confirmation, args) = if args.first().is_some_and(|arg| arg == "--confirm-fd") {
            let ([_, fd], rest) = args.split_first_chunk().ok_or_else(invalid)?;
            let confirmation = fd
                .to_str()
                .and_then(|fd| fd.parse::<libc::c_int>().ok())
                .and_then(super::launch_temp::recovery::take_confirmation);
            (confirmation, rest)
        } else {
            (None, args)
        };
        let args = if args.first().is_some_and(|arg| arg == "--temp") {
            let ([_, temp, id], rest) = args.split_first_chunk().ok_or_else(invalid)?;
            let directory = checked_target(temp, id, libc::O_DIRECTORY).map_err(|error| {
                io::Error::other(format!(
                    "no se pudo acreditar el temporal del motor: {error}"
                ))
            })?;
            let metadata = directory.metadata()?;
            // SAFETY: geteuid no recibe argumentos ni modifica memoria.
            if metadata.mode() & 0o777 != 0o700 || metadata.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::other(
                    "permisos inseguros en el temporal del motor",
                ));
            }
            rest
        } else {
            args
        };
        let separator = args
            .iter()
            .position(|arg| arg == "--")
            .ok_or_else(invalid)?;
        let (program, argv) = args[separator + 1..].split_first().ok_or_else(invalid)?;
        let (roots, rest) = args[..separator].as_chunks::<2>();
        if !rest.is_empty() {
            return Err(invalid());
        }
        let mut directories = Vec::with_capacity(roots.len());
        for [root, root_id] in roots {
            let target = checked_target(root, root_id, libc::O_DIRECTORY).map_err(|error| {
                io::Error::other(format!("no se pudo abrir una raíz de escritura: {error}"))
            })?;
            directories.push(target);
        }
        let socket = checked_target(socket, socket_id, 0).map_err(|error| {
            io::Error::other(format!(
                "no se pudo abrir el socket de herramientas: {error}"
            ))
        })?;
        require_abi()?;
        if !socket.metadata()?.file_type().is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "el socket de herramientas no es válido",
            ));
        }
        let ruleset = create_ruleset(WRITE_ACCESS | RESOLVE_UNIX).map_err(|error| {
            io::Error::other(format!("no se pudo crear el conjunto de reglas: {error}"))
        })?;
        for directory in directories {
            add_rule(&ruleset, &directory, WRITE_ACCESS)?;
        }
        add_rule(&ruleset, &socket, RESOLVE_UNIX)?;
        let null = open_target(Path::new("/dev/null"), 0)?;
        add_rule(&ruleset, &null, WRITE_FILE | TRUNCATE)?;
        restrict_self(&ruleset).map_err(|error| {
            io::Error::other(format!(
                "el núcleo no pudo aplicar la protección al proceso: {error}"
            ))
        })?;
        drop(ruleset);
        if let Some(writer) = confirmation {
            super::launch_temp::recovery::confirm(writer.into_raw_fd());
        }
        let error = std::process::Command::new(program).args(argv).exec();
        Err(io::Error::other(format!(
            "no se pudo ejecutar el motor protegido: {error}"
        )))
    }
    match launch(args) {
        Err(error) => error,
        Ok(()) => io::Error::other("el lanzador terminó sin ejecutar el motor"),
    }
}

fn require_abi() -> io::Result<()> {
    let version =
        abi().map_err(|error| io::Error::other(format!("Landlock no está disponible: {error}")))?;
    if version < 9 {
        return Err(io::Error::other(format!(
            "se necesita Landlock ABI 9 para proteger los sockets Unix (disponible: {version})"
        )));
    }
    Ok(())
}
