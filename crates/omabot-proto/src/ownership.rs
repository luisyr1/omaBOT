//! Marca versionada que identifica una carpeta de datos creada por omabotd.
//!
//! El inodo guardado solo detecta copias ordinarias: no es una prueba duradera, porque se puede
//! reutilizar y una instantánea lo conserva. El dispositivo se guarda, pero no se compara: en btrfs
//! cambia de un arranque a otro y la carpeta dejaría de ser la acreditada al reiniciar. Nunca debe
//! autorizar por sí sola un borrado futuro; ante duda, hay que conservar los datos.
//! En Linux, si un componente padre es un enlace simbólico, la carpeta se deja sin marcar.

use std::{io, path::Path};

use uuid::Uuid;

pub const MARKER_FILE: &str = ".omabot-owner";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const FORMAT: &str = "omabot-data-dir";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDirMarker {
    pub version: u32,
    pub id: Uuid,
    /// Comprobación auxiliar de identidad; no autoriza por sí sola ningún borrado.
    pub directory_id: String,
}

/// Resultado de leer una marca sin confundir los motivos por los que no se acepta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadResult {
    Valid(DataDirMarker),
    Missing,
    Invalid,
    OtherOwner,
    Symlink,
    Unsupported,
}

/// Lectura de la marca y comprobaciones de ubicación hechas sobre una sola carpeta abierta.
pub struct Inspection {
    pub marker: io::Result<ReadResult>,
    pub parent_is_private: Option<io::Result<bool>>,
    pub directory_is_private: Option<io::Result<bool>>,
    pub has_no_mount_points: Option<io::Result<bool>>,
    pub path_still_matches: Option<io::Result<bool>>,
}

/// Marca únicamente una carpeta nueva. Si la ruta no se puede recorrer con seguridad, devuelve
/// error para que el daemon continúe sin marca; en particular, no sigue enlaces en los padres.
/// Un error al sincronizar el padre puede ocurrir después de publicar la carpeta: en ese caso la
/// marca existe, pero no se pudo confirmar su durabilidad.
pub fn create_for_new_directory(dir: &Path) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        create_linux(dir, || {}, || {})
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(false)
    }
}

/// Publica una carpeta nueva con la identidad reservada por una instalación.
pub fn create_for_installation(dir: &Path, id: Uuid) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        use std::io::Write;
        create_linux_with_writer(
            dir,
            id,
            0o700,
            || {},
            || {},
            |marker, contents| marker.write_all(contents).and_then(|()| marker.sync_all()),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, id);
        Ok(false)
    }
}

/// Lee una marca válida desde descriptores anclados. Plataformas sin las primitivas requeridas
/// conservan el directorio, pues no pueden acreditar una identidad común de forma segura.
pub fn read(dir: &Path) -> io::Result<ReadResult> {
    #[cfg(target_os = "linux")]
    {
        read_linux(dir)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(ReadResult::Unsupported)
    }
}

/// Lee la marca y comprueba la ubicación manteniendo abierto el mismo directorio sin enlaces.
pub fn inspect(dir: &Path) -> Inspection {
    #[cfg(target_os = "linux")]
    {
        inspect_linux(dir, || {})
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Inspection {
            marker: Ok(ReadResult::Unsupported),
            parent_is_private: None,
            directory_is_private: None,
            has_no_mount_points: None,
            path_still_matches: None,
        }
    }
}

/// Comprueba la carpeta contenedora con el mismo criterio usado para crear la marca.
pub fn parent_is_private(dir: &Path) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let (parent, _) = open_parent(dir)?;
        private_parent(parent.as_raw_fd())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(false)
    }
}

/// Comprueba que la propia carpeta no pertenece a otra cuenta ni permite escritura compartida.
pub fn directory_is_private(dir: &Path) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;

        let (parent, name) = open_parent(dir)?;
        let directory = openat_dir(parent.as_raw_fd(), &name)?;
        private_directory(directory.as_raw_fd())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(false)
    }
}

/// Restringe los permisos del mismo directorio en que se ha comprobado la marca.
#[cfg(target_os = "linux")]
pub fn restrict_installation_directory(dir: &Path, id: Uuid) -> io::Result<bool> {
    use std::{os::fd::AsRawFd, os::unix::fs::PermissionsExt};

    let OpenDirectoryRead::Open(opened) = open_directory_for_read(dir)? else {
        return Ok(false);
    };
    if !private_parent(opened.parent.as_raw_fd())?
        || !private_directory(opened.directory.as_raw_fd())?
        || !matches!(read_marker_from_directory(&opened.directory, unsafe { libc::geteuid() })?, ReadResult::Valid(marker) if marker.id == id)
    {
        return Ok(false);
    }
    opened
        .directory
        .set_permissions(std::fs::Permissions::from_mode(0o700))?;
    Ok(true)
}

/// Comprueba con descriptores si algún componente del camino cruza un punto de montaje.
/// Si el kernel no informa del identificador de montaje, la ruta no se considera segura.
pub fn has_no_mount_points(dir: &Path) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        no_mount_points_linux(dir)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(false)
    }
}

/// Vuelve a comprobar que la ruta señala el mismo directorio acreditado por la marca.
pub fn directory_matches_marker(dir: &Path, marker: &DataDirMarker) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        let OpenDirectoryRead::Open(opened) = open_directory_for_read(dir)? else {
            return Ok(false);
        };
        Ok(directory_id(&opened.directory.metadata()?) == marker.directory_id)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, marker);
        Ok(false)
    }
}

/// Reserva la carpeta de datos mientras viva el fichero devuelto. El cerrojo es de la propia
/// carpeta, no del socket: lo toman el daemon y quien la mueve, así que no pueden coincidir aunque
/// usen sockets distintos. `WouldBlock` también si la carpeta cambió al tomarlo, porque entonces
/// otro la estaba quitando.
#[cfg(unix)]
pub fn lock_data_dir(dir: &Path) -> Result<std::fs::File, std::fs::TryLockError> {
    use std::{
        fs::{File, TryLockError, metadata},
        os::unix::fs::MetadataExt,
    };

    let directory = File::open(dir).map_err(TryLockError::Error)?;
    directory.try_lock()?;
    let held = directory.metadata().map_err(TryLockError::Error)?;
    match metadata(dir) {
        Ok(now) if (now.dev(), now.ino()) == (held.dev(), held.ino()) => Ok(directory),
        Ok(_) => Err(TryLockError::WouldBlock),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(TryLockError::WouldBlock),
        Err(error) => Err(TryLockError::Error(error)),
    }
}

#[cfg(target_os = "linux")]
fn create_linux(
    dir: &Path,
    before_open: impl FnOnce(),
    before_publish: impl FnOnce(),
) -> io::Result<bool> {
    use std::io::Write;

    create_linux_with_writer(
        dir,
        Uuid::now_v7(),
        0o700,
        before_open,
        before_publish,
        |marker, contents| marker.write_all(contents).and_then(|()| marker.sync_all()),
    )
}

#[cfg(target_os = "linux")]
fn create_linux_with_writer(
    dir: &Path,
    id: Uuid,
    mode: libc::mode_t,
    before_open: impl FnOnce(),
    before_publish: impl FnOnce(),
    write_marker: impl FnOnce(&mut std::fs::File, &[u8]) -> io::Result<()>,
) -> io::Result<bool> {
    use std::{ffi::CString, fs::File, os::fd::AsRawFd};

    // El store conserva la responsabilidad de crear padres; esta carpeta nace privada.
    let (parent, name) = open_parent(dir)?;
    if !private_parent(parent.as_raw_fd())? {
        return Ok(false);
    }
    if exists_at(parent.as_raw_fd(), &name)? {
        return Ok(false);
    }
    let temp_name =
        CString::new(format!(".omabot-owner-{}", Uuid::now_v7())).map_err(invalid_path)?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), temp_name.as_ptr(), mode) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let temp_identity = stat_at(parent.as_raw_fd(), &temp_name)?;
    let final_mode = temp_identity.st_mode & 0o7777;
    before_open();
    if !same_directory_stat_at(parent.as_raw_fd(), &temp_name, &temp_identity)? {
        return Ok(false);
    }
    let cleanup_named = || {
        if same_directory_stat_at(parent.as_raw_fd(), &temp_name, &temp_identity).unwrap_or(false) {
            unsafe { libc::unlinkat(parent.as_raw_fd(), temp_name.as_ptr(), libc::AT_REMOVEDIR) };
        }
    };
    let temp = match openat_dir(parent.as_raw_fd(), &temp_name) {
        Ok(file) => file,
        Err(error) => {
            cleanup_named();
            return Err(error);
        }
    };
    if !same_directory_at(parent.as_raw_fd(), &temp_name, temp.as_raw_fd())? {
        return Ok(false);
    }
    let metadata = match temp.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            cleanup_named();
            return Err(error);
        }
    };
    use std::os::unix::fs::MetadataExt;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o7777 != final_mode
        || unsafe { libc::fchmod(temp.as_raw_fd(), 0o700) } != 0
    {
        cleanup_named();
        return Ok(false);
    }
    let directory = directory_id(&metadata);
    let contents = format!("format={FORMAT}\nversion={VERSION}\nid={id}\ndirectory={directory}\n");
    let marker_name = CString::new(MARKER_FILE).map_err(invalid_path)?;
    let raw = unsafe {
        libc::openat(
            temp.as_raw_fd(),
            marker_name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o600,
        )
    };
    if raw < 0 {
        let error = io::Error::last_os_error();
        cleanup_named();
        return Err(error);
    }
    let mut marker = unsafe { File::from_raw_fd(raw) };
    let write_result = write_marker(&mut marker, contents.as_bytes());
    if let Err(error) = write_result {
        drop(marker);
        unsafe { libc::unlinkat(temp.as_raw_fd(), marker_name.as_ptr(), 0) };
        cleanup_named();
        return Err(error);
    }
    drop(marker);
    if let Err(error) = temp.sync_all() {
        unsafe { libc::unlinkat(temp.as_raw_fd(), marker_name.as_ptr(), 0) };
        cleanup_named();
        return Err(error);
    }
    before_publish();
    if !same_directory_at(parent.as_raw_fd(), &temp_name, temp.as_raw_fd())? {
        // La entrada temporal ya no identifica el directorio que abrimos.
        drop(temp);
        return Ok(false);
    }
    // RENAME_NOREPLACE hace que una sustitución o carrera conserve el destino ajeno.
    if unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            parent.as_raw_fd(),
            temp_name.as_ptr(),
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        // El temporal solo es nuestro y aún no se publicó; quita su marca desde su descriptor.
        unsafe { libc::unlinkat(temp.as_raw_fd(), marker_name.as_ptr(), 0) };
        cleanup_named();
        if error.kind() == io::ErrorKind::AlreadyExists {
            return Ok(false);
        }
        return Err(error);
    }
    if !same_directory_at(parent.as_raw_fd(), &name, temp.as_raw_fd())? {
        // No reclamamos una carpeta publicada si su identidad no coincide.
        return Ok(false);
    }
    parent.sync_all().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("la marca quedó publicada, pero no se pudo sincronizar el padre: {error}"),
        )
    })?;
    Ok(true)
}

#[cfg(target_os = "linux")]
enum OpenDirectoryRead {
    Open(OpenedDirectory),
    Missing,
    Invalid,
    Symlink,
}

#[cfg(target_os = "linux")]
struct OpenedDirectory {
    parent: std::fs::File,
    name: std::ffi::CString,
    directory: std::fs::File,
    ancestors: Vec<(std::fs::File, std::ffi::CString, std::fs::File)>,
}

#[cfg(target_os = "linux")]
fn open_directory_for_read(path: &Path) -> io::Result<OpenDirectoryRead> {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
        path::Component,
    };

    if !path.is_absolute() {
        return Ok(OpenDirectoryRead::Invalid);
    }
    let mut names = Vec::new();
    for component in path.components() {
        let Component::Normal(name) = component else {
            if matches!(component, Component::RootDir) {
                continue;
            }
            if matches!(component, Component::CurDir) {
                continue;
            }
            return Ok(OpenDirectoryRead::Invalid);
        };
        names.push(CString::new(name.as_bytes()).map_err(invalid_path)?);
    }
    if names.is_empty() {
        let directory = open_dir_path("/", libc::O_RDONLY)?;
        return Ok(OpenDirectoryRead::Open(OpenedDirectory {
            parent: directory.try_clone()?,
            name: CString::new(".").map_err(invalid_path)?,
            directory,
            ancestors: Vec::new(),
        }));
    }
    // Como en `open_parent`: por el camino basta con poder pasar.
    let mut parent = open_dir_path("/", libc::O_PATH)?;
    let mut ancestors = Vec::new();
    for name in &names[..names.len() - 1] {
        match openat_dir_with(parent.as_raw_fd(), name, libc::O_PATH) {
            Ok(directory) => {
                ancestors.push((parent.try_clone()?, name.clone(), directory.try_clone()?));
                parent = directory;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                ) =>
            {
                return Ok(OpenDirectoryRead::Missing);
            }
            Err(error)
                if error.kind() == io::ErrorKind::NotADirectory
                    || error.raw_os_error() == Some(libc::ELOOP) =>
            {
                if entry_is_symlink(parent.as_raw_fd(), name)? {
                    return Ok(OpenDirectoryRead::Symlink);
                }
                return Ok(OpenDirectoryRead::Invalid);
            }
            Err(error) => return Err(error),
        }
    }
    // La que contiene la carpeta sí se lee: quien mueve los datos sincroniza este descriptor.
    let parent = openat_dir(parent.as_raw_fd(), c".")?;
    let name = names.pop().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "falta el nombre de la carpeta")
    })?;
    let directory = match openat_dir(parent.as_raw_fd(), &name) {
        Ok(directory) => directory,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(OpenDirectoryRead::Missing);
        }
        Err(error)
            if error.kind() == io::ErrorKind::NotADirectory
                || error.raw_os_error() == Some(libc::ELOOP) =>
        {
            if entry_is_symlink(parent.as_raw_fd(), &name)? {
                return Ok(OpenDirectoryRead::Symlink);
            }
            return Ok(OpenDirectoryRead::Invalid);
        }
        Err(error) => return Err(error),
    };
    Ok(OpenDirectoryRead::Open(OpenedDirectory {
        parent,
        name,
        directory,
        ancestors,
    }))
}

#[cfg(target_os = "linux")]
fn entry_is_symlink(parent: std::os::fd::RawFd, name: &std::ffi::CStr) -> io::Result<bool> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let result = unsafe {
        libc::fstatat(
            parent,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        let stat = unsafe { stat.assume_init() };
        Ok(stat.st_mode & libc::S_IFMT == libc::S_IFLNK)
    } else {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            Ok(false)
        } else {
            Err(error)
        }
    }
}

#[cfg(target_os = "linux")]
fn read_linux(dir: &Path) -> io::Result<ReadResult> {
    read_linux_as_uid(dir, unsafe { libc::geteuid() })
}

/// Carpeta abierta una sola vez y sin seguir enlaces, para quien tenga que moverla: comprueba y
/// trabaja sobre el mismo descriptor, así que lo que se acredita es lo que se toca.
#[cfg(target_os = "linux")]
pub struct OpenedDataDir(OpenedDirectory);

#[cfg(target_os = "linux")]
impl OpenedDataDir {
    /// `None` si no existe. Un enlace o una ruta que no es una carpeta son un error.
    pub fn open(dir: &Path) -> io::Result<Option<Self>> {
        match open_directory_for_read(dir)? {
            OpenDirectoryRead::Open(opened) => Ok(Some(Self(opened))),
            OpenDirectoryRead::Missing => Ok(None),
            OpenDirectoryRead::Invalid | OpenDirectoryRead::Symlink => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "la ruta pasa por un enlace o no es una carpeta",
            )),
        }
    }

    /// Las mismas comprobaciones que [`inspect`], sobre la carpeta ya abierta.
    pub fn inspect(&self) -> Inspection {
        inspect_opened(&self.0, || {})
    }

    pub fn directory(&self) -> &std::fs::File {
        &self.0.directory
    }

    /// La carpeta que la contiene, abierta en el mismo recorrido.
    pub fn parent(&self) -> &std::fs::File {
        &self.0.parent
    }
}

#[cfg(target_os = "linux")]
fn inspect_linux(dir: &Path, after_marker: impl FnOnce()) -> Inspection {
    let opened = match open_directory_for_read(dir) {
        Ok(OpenDirectoryRead::Open(opened)) => opened,
        Ok(OpenDirectoryRead::Missing) => return inspection_without_directory(ReadResult::Missing),
        Ok(OpenDirectoryRead::Invalid) => return inspection_without_directory(ReadResult::Invalid),
        Ok(OpenDirectoryRead::Symlink) => return inspection_without_directory(ReadResult::Symlink),
        Err(error) => {
            return Inspection {
                marker: Err(error),
                parent_is_private: None,
                directory_is_private: None,
                has_no_mount_points: None,
                path_still_matches: None,
            };
        }
    };

    inspect_opened(&opened, after_marker)
}

#[cfg(target_os = "linux")]
fn inspect_opened(opened: &OpenedDirectory, after_marker: impl FnOnce()) -> Inspection {
    use std::os::fd::AsRawFd;

    let marker = read_marker_from_directory(&opened.directory, unsafe { libc::geteuid() });
    after_marker();
    let parent_is_private = private_parent(opened.parent.as_raw_fd());
    let directory_is_private = private_directory(opened.directory.as_raw_fd());
    let has_no_mount_points =
        no_mount_points_between(opened.parent.as_raw_fd(), opened.directory.as_raw_fd());
    let path_still_matches = path_matches_open_directory(opened);
    Inspection {
        marker,
        parent_is_private: Some(parent_is_private),
        directory_is_private: Some(directory_is_private),
        has_no_mount_points: Some(has_no_mount_points),
        path_still_matches: Some(path_still_matches),
    }
}

#[cfg(target_os = "linux")]
fn path_matches_open_directory(opened: &OpenedDirectory) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    for (parent, name, child) in &opened.ancestors {
        if !same_directory_at(parent.as_raw_fd(), name, child.as_raw_fd())? {
            return Ok(false);
        }
    }
    same_directory_at(
        opened.parent.as_raw_fd(),
        &opened.name,
        opened.directory.as_raw_fd(),
    )
}

#[cfg(target_os = "linux")]
fn inspection_without_directory(marker: ReadResult) -> Inspection {
    Inspection {
        marker: Ok(marker),
        parent_is_private: None,
        directory_is_private: None,
        has_no_mount_points: None,
        path_still_matches: None,
    }
}

#[cfg(target_os = "linux")]
fn read_linux_as_uid(dir: &Path, uid: u32) -> io::Result<ReadResult> {
    let opened = match open_directory_for_read(dir)? {
        OpenDirectoryRead::Open(opened) => opened,
        OpenDirectoryRead::Missing => return Ok(ReadResult::Missing),
        OpenDirectoryRead::Invalid => return Ok(ReadResult::Invalid),
        OpenDirectoryRead::Symlink => return Ok(ReadResult::Symlink),
    };
    read_marker_from_directory(&opened.directory, uid)
}

#[cfg(target_os = "linux")]
fn read_marker_from_directory(directory: &std::fs::File, uid: u32) -> io::Result<ReadResult> {
    use std::{ffi::CString, fs::File, io::Read, os::fd::AsRawFd};

    let directory_id = directory_id(&directory.metadata()?);
    let marker_name = CString::new(MARKER_FILE).map_err(invalid_path)?;
    let raw = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            marker_name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if raw < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(ReadResult::Missing);
        }
        if error.raw_os_error() == Some(libc::ELOOP) {
            return Ok(ReadResult::Symlink);
        }
        if error.kind() == io::ErrorKind::PermissionDenied {
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe {
                libc::fstatat(
                    directory.as_raw_fd(),
                    marker_name.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } == 0
            {
                let stat = unsafe { stat.assume_init() };
                if stat.st_mode & libc::S_IFMT == libc::S_IFLNK {
                    return Ok(ReadResult::Symlink);
                }
                if stat.st_uid != uid {
                    return Ok(ReadResult::OtherOwner);
                }
            } else {
                let stat_error = io::Error::last_os_error();
                if stat_error.kind() == io::ErrorKind::NotFound {
                    return Ok(ReadResult::Missing);
                }
                return Err(stat_error);
            }
        }
        return Err(error);
    }
    let mut file = unsafe { File::from_raw_fd(raw) };
    let metadata = file.metadata()?;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if metadata.uid() != uid {
        return Ok(ReadResult::OtherOwner);
    }
    if !marker_metadata_is_valid(
        metadata.is_file(),
        metadata.len(),
        metadata.uid(),
        metadata.permissions().mode(),
        uid,
    ) {
        return Ok(ReadResult::Invalid);
    }
    let mut bytes = Vec::new();
    file.by_ref().take(257).read_to_end(&mut bytes)?;
    if bytes.len() > 256 || !bytes.ends_with(b"\n") {
        return Ok(ReadResult::Invalid);
    }
    let Ok(contents) = String::from_utf8(bytes) else {
        return Ok(ReadResult::Invalid);
    };
    let mut lines = contents.lines();
    if lines.next() != Some("format=omabot-data-dir") {
        return Ok(ReadResult::Invalid);
    }
    let Some(version) = lines
        .next()
        .and_then(|line| line.strip_prefix("version="))
        .and_then(|v| v.parse().ok())
    else {
        return Ok(ReadResult::Invalid);
    };
    let Some(id) = lines
        .next()
        .and_then(|line| line.strip_prefix("id="))
        .and_then(|v| Uuid::parse_str(v).ok())
    else {
        return Ok(ReadResult::Invalid);
    };
    let Some(stored_directory) = lines
        .next()
        .and_then(|line| line.strip_prefix("directory="))
    else {
        return Ok(ReadResult::Invalid);
    };
    if version != VERSION || lines.next().is_some() || !same_inode(stored_directory, &directory_id)
    {
        return Ok(ReadResult::Invalid);
    }
    Ok(ReadResult::Valid(DataDirMarker {
        version,
        id,
        directory_id,
    }))
}

#[cfg(target_os = "linux")]
fn marker_metadata_is_valid(is_file: bool, len: u64, owner: u32, mode: u32, uid: u32) -> bool {
    is_file && len <= 256 && owner == uid && mode & 0o7777 == 0o600
}

/// Abre la carpeta que contiene `path` sin seguir enlaces en ningún tramo.
///
/// Por el camino solo hace falta poder pasar, no leer: `/` o `/home` pueden no ser legibles
/// para la cuenta, por ejemplo en un servidor compartido.
#[cfg(target_os = "linux")]
fn open_parent(path: &Path) -> io::Result<(std::fs::File, std::ffi::CString)> {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
        path::Component,
    };
    let mut parts = path.components().peekable();
    let mut current = match parts.peek() {
        Some(Component::RootDir) => {
            parts.next();
            open_dir_path("/", libc::O_PATH)?
        }
        _ => open_dir_path(".", libc::O_PATH)?,
    };
    while let Some(component) = parts.next() {
        match component {
            Component::CurDir => continue,
            Component::Normal(name) if parts.peek().is_some() => {
                let name = CString::new(name.as_bytes()).map_err(invalid_path)?;
                current = openat_dir_with(current.as_raw_fd(), &name, libc::O_PATH)?;
            }
            Component::Normal(name) => {
                return Ok((
                    // La que contiene la carpeta sí hay que poder leerla.
                    openat_dir(current.as_raw_fd(), c".")?,
                    CString::new(name.as_bytes()).map_err(invalid_path)?,
                ));
            }
            Component::ParentDir | Component::Prefix(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "ruta no segura",
                ));
            }
            Component::RootDir => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "falta el nombre de la carpeta",
    ))
}

#[cfg(target_os = "linux")]
fn open_dir_path(path: &str, access: libc::c_int) -> io::Result<std::fs::File> {
    use std::ffi::CString;
    let path = CString::new(path).map_err(invalid_path)?;
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            access | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "linux")]
fn openat_dir(parent: std::os::fd::RawFd, name: &std::ffi::CStr) -> io::Result<std::fs::File> {
    openat_dir_with(parent, name, libc::O_RDONLY)
}

#[cfg(target_os = "linux")]
fn openat_dir_with(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    access: libc::c_int,
) -> io::Result<std::fs::File> {
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            access | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "linux")]
fn exists_at(parent: std::os::fd::RawFd, name: &std::ffi::CStr) -> io::Result<bool> {
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    let result = unsafe {
        libc::fstatat(
            parent,
            name.as_ptr(),
            metadata.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        Ok(true)
    } else {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            Ok(false)
        } else {
            Err(error)
        }
    }
}

#[cfg(target_os = "linux")]
fn private_parent(parent: std::os::fd::RawFd) -> io::Result<bool> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(parent, stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    Ok(stat.st_mode & libc::S_IFMT == libc::S_IFDIR
        && stat.st_uid == unsafe { libc::geteuid() }
        && stat.st_mode & 0o022 == 0)
}

#[cfg(target_os = "linux")]
fn private_directory(directory: std::os::fd::RawFd) -> io::Result<bool> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(directory, stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    Ok(stat.st_mode & libc::S_IFMT == libc::S_IFDIR
        && stat.st_uid == unsafe { libc::geteuid() }
        && stat.st_mode & 0o022 == 0)
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MountIdentity {
    device: (u32, u32),
    mount_id: u64,
}

#[cfg(target_os = "linux")]
fn same_mount(parent: MountIdentity, child: MountIdentity) -> bool {
    parent == child
}

#[cfg(target_os = "linux")]
fn mount_identity(fd: std::os::fd::RawFd) -> io::Result<Option<MountIdentity>> {
    let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
    let result = unsafe {
        libc::statx(
            fd,
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT,
            libc::STATX_BASIC_STATS | libc::STATX_MNT_ID,
            stat.as_mut_ptr(),
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    if stat.stx_mask & libc::STATX_MNT_ID == 0 {
        return Ok(None);
    }
    Ok(Some(MountIdentity {
        device: (stat.stx_dev_major, stat.stx_dev_minor),
        mount_id: stat.stx_mnt_id,
    }))
}

#[cfg(target_os = "linux")]
fn no_mount_points_linux(dir: &Path) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    let (parent, name) = open_parent(dir)?;
    let directory = openat_dir(parent.as_raw_fd(), &name)?;
    no_mount_points_between(parent.as_raw_fd(), directory.as_raw_fd())
}

#[cfg(target_os = "linux")]
fn no_mount_points_between(
    parent: std::os::fd::RawFd,
    directory: std::os::fd::RawFd,
) -> io::Result<bool> {
    let (Some(parent), Some(directory)) = (mount_identity(parent)?, mount_identity(directory)?)
    else {
        return Ok(false);
    };
    Ok(same_mount(parent, directory))
}

#[cfg(target_os = "linux")]
fn stat_at(parent: std::os::fd::RawFd, name: &std::ffi::CStr) -> io::Result<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { stat.assume_init() })
}

#[cfg(target_os = "linux")]
fn same_directory_stat_at(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    expected: &libc::stat,
) -> io::Result<bool> {
    let actual = match stat_at(parent, name) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(actual.st_dev == expected.st_dev
        && actual.st_ino == expected.st_ino
        && actual.st_mode & libc::S_IFMT == libc::S_IFDIR)
}

#[cfg(target_os = "linux")]
fn same_directory_at(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    directory: std::os::fd::RawFd,
) -> io::Result<bool> {
    let mut entry = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent,
            name.as_ptr(),
            entry.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound {
            Ok(false)
        } else {
            Err(error)
        };
    }
    let mut opened = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(directory, opened.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let entry = unsafe { entry.assume_init() };
    let opened = unsafe { opened.assume_init() };
    Ok(entry.st_dev == opened.st_dev
        && entry.st_ino == opened.st_ino
        && entry.st_mode & libc::S_IFMT == libc::S_IFDIR)
}

#[cfg(target_os = "linux")]
fn directory_id(metadata: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("{}:{}", metadata.dev(), metadata.ino())
}

/// ¿Nombran los dos `dispositivo:inodo` el mismo inodo? El dispositivo solo tiene que ser un número:
/// el de un subvolumen btrfs depende del orden de montaje en cada arranque.
#[cfg(target_os = "linux")]
fn same_inode(stored: &str, current: &str) -> bool {
    let inode = |id: &str| {
        let (device, inode) = id.split_once(':')?;
        device.parse::<u64>().ok()?;
        inode.parse::<u64>().ok()
    };
    inode(stored).is_some_and(|stored| inode(current) == Some(stored))
}

#[cfg(target_os = "linux")]
fn invalid_path(_: std::ffi::NulError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "ruta no válida")
}

#[cfg(target_os = "linux")]
use std::os::fd::FromRawFd;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(target_os = "linux")]
    #[test]
    fn unreadable_ancestors_do_not_prevent_owning_a_profile() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        if unsafe { libc::geteuid() } == 0 {
            return; // root lee de todas formas.
        }
        let root = tempfile::tempdir().unwrap();
        let passage = root.path().join("paso");
        let home = passage.join("persona");
        fs::create_dir_all(&home).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&passage, root.path().join("enlace")).unwrap();
        // Se puede pasar, pero no listar: así están `/home` en muchos servidores y `/` en el
        // entorno protegido del servicio en Ubuntu 24.04.
        fs::set_permissions(&passage, fs::Permissions::from_mode(0o111)).unwrap();
        let profile = home.join("omabot");
        let created = create_for_new_directory(&profile);
        let marked = read(&profile);
        let private = (parent_is_private(&profile), directory_is_private(&profile));
        let through_link = parent_is_private(&root.path().join("enlace/persona/omabot"));
        let synced = match open_directory_for_read(&profile).unwrap() {
            OpenDirectoryRead::Open(opened) => opened.parent.sync_all(),
            _ => panic!("la carpeta existe"),
        };
        fs::set_permissions(&passage, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(created.unwrap());
        assert!(matches!(marked.unwrap(), ReadResult::Valid(_)));
        assert!(private.0.unwrap() && private.1.unwrap());
        assert!(through_link.is_err(), "sigue sin pasar por enlaces");
        synced.expect("mover los datos sincroniza la carpeta que los contiene");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn creates_and_reads_only_new_directories() {
        let root = tempfile::tempdir().unwrap();
        let new = root.path().join("new");
        assert!(create_for_new_directory(&new).unwrap());
        let ReadResult::Valid(marker) = read(&new).unwrap() else {
            panic!("la marca recién creada debe ser válida");
        };
        assert_eq!(marker.version, VERSION);
        assert_ne!(marker.id, Uuid::nil());
        assert!(!create_for_new_directory(&new).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn the_data_directory_has_one_owner_whatever_the_path() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        fs::create_dir(&data).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&data, &link).unwrap();
        let held = lock_data_dir(&data).unwrap();
        for path in [&data, &link] {
            assert!(matches!(
                lock_data_dir(path),
                Err(fs::TryLockError::WouldBlock)
            ));
        }
        held.unlock().unwrap();
        assert!(lock_data_dir(&link).is_ok());
    }

    /// En btrfs el número de dispositivo cambia al reiniciar, y la carpeta es la misma.
    #[cfg(target_os = "linux")]
    #[test]
    fn marker_survives_a_new_device_number_but_not_another_inode() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("marked");
        assert!(create_for_new_directory(&dir).unwrap());
        let path = dir.join(MARKER_FILE);
        let original = fs::read_to_string(&path).unwrap();
        let current = directory_id(&fs::metadata(&dir).unwrap());
        let (device, inode) = current.split_once(':').unwrap();
        let (device, inode): (u64, u64) = (device.parse().unwrap(), inode.parse().unwrap());
        let read_with = |stored: &str| {
            let text = original.replace(&current, stored);
            assert!(text.contains(&format!("directory={stored}\n")));
            fs::write(&path, text).unwrap();
            read(&dir).unwrap()
        };

        let ReadResult::Valid(marker) = read_with(&format!("{}:{inode}", device + 1)) else {
            panic!("la marca debe valer tras reiniciar");
        };
        // Lo que se coteja después en este mismo arranque es la carpeta de ahora.
        assert_eq!(marker.directory_id, current);
        assert!(directory_matches_marker(&dir, &marker).unwrap());

        for other in [
            format!("{device}:{}", inode + 1),
            format!(":{inode}"),
            format!("x:{inode}"),
            format!("{inode}"),
            format!("{device}:{inode}:0"),
        ] {
            assert_eq!(read_with(&other), ReadResult::Invalid, "{other}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inspection_keeps_the_opened_directory_and_rejects_a_replaced_path() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("marked");
        let moved = root.path().join("marked-original");
        assert!(create_for_new_directory(&target).unwrap());
        let inspection = inspect_linux(&target, || {
            fs::rename(&target, &moved).unwrap();
            fs::create_dir(&target).unwrap();
        });
        assert!(matches!(inspection.marker, Ok(ReadResult::Valid(_))));
        assert!(!inspection.path_still_matches.unwrap().unwrap());
        assert!(inspection.parent_is_private.unwrap().unwrap());
        assert!(inspection.directory_is_private.unwrap().unwrap());
        assert!(inspection.has_no_mount_points.unwrap().unwrap());
        assert!(matches!(read(&moved).unwrap(), ReadResult::Valid(_)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mount_guard_detects_same_device_mounts_by_mount_id() {
        let parent = MountIdentity {
            device: (8, 1),
            mount_id: 42,
        };
        let same_device_mount = MountIdentity {
            device: (8, 1),
            mount_id: 43,
        };
        assert!(!same_mount(parent, same_device_mount));
        assert!(same_mount(parent, parent));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platforms_conservatively_leave_directories_unmarked() {
        let root = tempfile::tempdir().unwrap();
        let new = root.path().join("new");
        assert!(!create_for_new_directory(&new).unwrap());
        assert_eq!(read(&new).unwrap(), ReadResult::Unsupported);
    }

    #[test]
    fn leaves_existing_directories_and_markers_untouched() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().join("existing");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("data"), "preserve").unwrap();
        assert!(!create_for_new_directory(&existing).unwrap());
        assert_eq!(
            fs::read_to_string(existing.join("data")).unwrap(),
            "preserve"
        );
        assert_eq!(read(&existing).unwrap(), ReadResult::Missing);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_linked_ancestors_and_destination_replacement() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let actual = root.path().join("actual");
        fs::create_dir(&actual).unwrap();
        symlink(&actual, root.path().join("linked")).unwrap();
        assert!(create_for_new_directory(&root.path().join("linked/data")).is_err());
        assert!(!actual.join("data").exists());

        let target = root.path().join("replacement");
        let result = create_linux(&target, || {}, || fs::create_dir(&target).unwrap());
        assert!(!result.unwrap());
        assert!(fs::read_dir(&target).unwrap().next().is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn refuses_to_open_a_replaced_temporary_entry() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let moved = root.path().join("moved-temporary");
        let replacement = std::cell::RefCell::new(None);
        let result = create_linux(
            &target,
            || {
                let temporary = fs::read_dir(root.path())
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".omabot-owner-")
                    })
                    .unwrap();
                fs::rename(&temporary, &moved).unwrap();
                fs::create_dir(&temporary).unwrap();
                replacement.replace(Some(temporary));
            },
            || {},
        );
        assert!(!result.unwrap());
        assert!(!target.exists());
        assert!(fs::read_dir(&moved).unwrap().next().is_none());
        assert!(
            fs::read_dir(replacement.into_inner().unwrap())
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn marker_never_accepts_a_partial_write() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("failed-write");
        let result = create_linux_with_writer(
            &dir,
            Uuid::now_v7(),
            0o777,
            || {},
            || {},
            |file, contents| {
                use std::io::Write;
                file.write_all(&contents[..8])?;
                Err(io::Error::other("fallo simulado"))
            },
        );
        assert!(result.is_err());
        assert!(!dir.exists());
        assert!(fs::read_dir(root.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".omabot-owner-")
        }));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn refuses_to_rename_a_replaced_temporary_entry() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let moved = root.path().join("moved-temporary");
        let replacement = std::cell::RefCell::new(None);
        let result = create_linux(
            &target,
            || {},
            || {
                let temporary = fs::read_dir(root.path())
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".omabot-owner-")
                    })
                    .unwrap();
                fs::rename(&temporary, &moved).unwrap();
                fs::create_dir(&temporary).unwrap();
                replacement.replace(Some(temporary));
            },
        );
        assert!(!result.unwrap());
        assert!(!target.exists());
        assert!(moved.join(MARKER_FILE).is_file());
        assert!(
            fs::read_dir(replacement.into_inner().unwrap())
                .unwrap()
                .next()
                .is_none()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installation_permissions_are_private_and_reject_links_or_other_ids() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let alias = root.path().join("alias");
        let id = Uuid::now_v7();
        let mode = || fs::metadata(&data).unwrap().permissions().mode() & 0o7777;

        assert!(create_for_installation(&data, id).unwrap());
        assert_eq!(mode(), 0o700);
        fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&data, &alias).unwrap();
        assert!(!restrict_installation_directory(&alias, id).unwrap());
        assert!(!restrict_installation_directory(&data, Uuid::now_v7()).unwrap());
        assert_eq!(mode(), 0o755);
        assert!(restrict_installation_directory(&data, id).unwrap());
        assert_eq!(mode(), 0o700);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_rejects_copied_and_invalid_markers_without_modifying_them() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("original");
        assert!(create_for_new_directory(&original).unwrap());
        let original_marker = fs::read(original.join(MARKER_FILE)).unwrap();
        let copy = root.path().join("copy");
        fs::create_dir(&copy).unwrap();
        fs::copy(original.join(MARKER_FILE), copy.join(MARKER_FILE)).unwrap();
        let copied_before = fs::read(copy.join(MARKER_FILE)).unwrap();
        assert_eq!(read(&copy).unwrap(), ReadResult::Invalid);
        assert_eq!(fs::read(copy.join(MARKER_FILE)).unwrap(), copied_before);
        assert!(matches!(read(&original).unwrap(), ReadResult::Valid(_)));
        assert_eq!(
            fs::read(original.join(MARKER_FILE)).unwrap(),
            original_marker
        );

        for name in ["damaged", "unknown-version", "missing-newline"] {
            let dir = root.path().join(name);
            assert!(create_for_new_directory(&dir).unwrap());
            let marker = dir.join(MARKER_FILE);
            assert!(
                matches!(read(&dir).unwrap(), ReadResult::Valid(_)),
                "{name}: marca inicial válida"
            );
            let valid = fs::read(&marker).unwrap();
            let valid = String::from_utf8(valid).unwrap();
            let contents = match name {
                "damaged" => b"not a marker\n".to_vec(),
                "unknown-version" => valid.replace("version=1", "version=2").into_bytes(),
                "missing-newline" => valid.as_bytes()[..valid.len() - 1].to_vec(),
                _ => unreachable!(),
            };
            fs::write(&marker, &contents).unwrap();
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
            let before = fs::read(&marker).unwrap();
            let mode = fs::metadata(&marker).unwrap().permissions().mode();
            assert_eq!(read(&dir).unwrap(), ReadResult::Invalid, "{name}");
            assert_eq!(fs::read(&marker).unwrap(), before, "{name}");
            assert_eq!(fs::metadata(&marker).unwrap().permissions().mode(), mode);
        }

        // El límite de tamaño se comprueba antes de analizar el contenido, con la identidad
        // correcta de UID y modo; el lector debe rechazar 257 bytes.
        assert!(marker_metadata_is_valid(
            true,
            256,
            unsafe { libc::geteuid() },
            0o600,
            unsafe { libc::geteuid() }
        ));
        assert!(!marker_metadata_is_valid(
            true,
            257,
            unsafe { libc::geteuid() },
            0o600,
            unsafe { libc::geteuid() }
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_rejects_linked_fifo_and_non_private_markers_without_modifying_them() {
        use std::{
            os::{
                fd::{FromRawFd, OwnedFd},
                unix::{
                    ffi::OsStrExt,
                    fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink},
                },
            },
            sync::mpsc,
            time::Duration,
        };

        let root = tempfile::tempdir().unwrap();
        let linked = root.path().join("linked");
        assert!(create_for_new_directory(&linked).unwrap());
        let outside = root.path().join("outside");
        let outside_contents = fs::read(linked.join(MARKER_FILE)).unwrap();
        fs::write(&outside, &outside_contents).unwrap();
        fs::remove_file(linked.join(MARKER_FILE)).unwrap();
        symlink(&outside, linked.join(MARKER_FILE)).unwrap();
        assert_eq!(read(&linked).unwrap(), ReadResult::Symlink);
        assert_eq!(fs::read(&outside).unwrap(), outside_contents);
        assert!(
            fs::symlink_metadata(linked.join(MARKER_FILE))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let fifo = root.path().join("fifo");
        fs::create_dir(&fifo).unwrap();
        assert_eq!(
            unsafe {
                libc::mkfifoat(
                    libc::AT_FDCWD,
                    std::ffi::CString::new(fifo.join(MARKER_FILE).as_os_str().as_bytes())
                        .unwrap()
                        .as_ptr(),
                    0o600,
                )
            },
            0
        );
        let (tx, rx) = mpsc::channel();
        let fifo_dir = fifo.clone();
        let worker = std::thread::spawn(move || tx.send(read(&fifo_dir)).unwrap());
        let fifo_result = match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(result) => result,
            Err(error) => {
                // Desbloquea openat si NONBLOCK desaparece en una regresión y recoge el hilo.
                let path =
                    std::ffi::CString::new(fifo.join(MARKER_FILE).as_os_str().as_bytes()).unwrap();
                let fd = unsafe {
                    libc::open(
                        path.as_ptr(),
                        libc::O_RDWR | libc::O_CLOEXEC | libc::O_NONBLOCK,
                    )
                };
                assert!(
                    fd >= 0,
                    "no se pudo abrir el FIFO para desbloquear la lectura: {}",
                    io::Error::last_os_error()
                );
                let unblocker = unsafe { OwnedFd::from_raw_fd(fd) };
                worker.join().unwrap();
                drop(unblocker);
                panic!("la lectura del FIFO tardó demasiado: {error}");
            }
        };
        worker.join().unwrap();
        assert_eq!(fifo_result.unwrap(), ReadResult::Invalid);
        assert!(
            fs::symlink_metadata(fifo.join(MARKER_FILE))
                .unwrap()
                .file_type()
                .is_fifo()
        );

        let wrong_mode = root.path().join("wrong-mode");
        assert!(create_for_new_directory(&wrong_mode).unwrap());
        let marker = wrong_mode.join(MARKER_FILE);
        assert!(matches!(read(&wrong_mode).unwrap(), ReadResult::Valid(_)));
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o640)).unwrap();
        let before = fs::read(&marker).unwrap();
        assert_eq!(read(&wrong_mode).unwrap(), ReadResult::Invalid);
        assert_eq!(fs::read(&marker).unwrap(), before);
        assert_eq!(
            fs::metadata(&marker).unwrap().permissions().mode() & 0o7777,
            0o640
        );

        let wrong_uid = root.path().join("wrong-uid");
        assert!(create_for_new_directory(&wrong_uid).unwrap());
        let marker = wrong_uid.join(MARKER_FILE);
        let current_uid = fs::metadata(&marker).unwrap().uid();
        let other_uid = current_uid.wrapping_add(1);
        let metadata = fs::metadata(&marker).unwrap();
        assert!(matches!(read(&wrong_uid).unwrap(), ReadResult::Valid(_)));
        assert_eq!(
            read_linux_as_uid(&wrong_uid, current_uid.wrapping_add(1)).unwrap(),
            ReadResult::OtherOwner
        );
        assert!(marker_metadata_is_valid(
            metadata.is_file(),
            metadata.len(),
            metadata.uid(),
            metadata.permissions().mode(),
            current_uid
        ));
        assert!(!marker_metadata_is_valid(
            metadata.is_file(),
            metadata.len(),
            other_uid,
            metadata.permissions().mode(),
            current_uid
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn does_not_mark_a_directory_under_a_read_only_parent() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("readonly");
        fs::create_dir(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
        let result = create_for_new_directory(&parent.join("data"));
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert!(!parent.join("data").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn does_not_create_missing_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("store-parent");
        assert!(create_for_new_directory(&parent.join("data")).is_err());
        assert!(!parent.exists());
    }
}
