//! `omabot uninstall --purge`: retira credenciales seleccionadas y lleva los datos acreditados a
//! la papelera solo después de confirmación (#105).
//!
//! Reglas de este módulo:
//!
//! - Mueve la carpeta de datos entera con cambios de nombre, nunca copiando. Si no se puede, no hay
//!   plan B: ni copia ni borra.
//! - Las credenciales se identifican por referencia en la base de este perfil, se seleccionan una a
//!   una y se borran antes de mover los datos; un fallo conserva la base para reintentar.
//! - Solo mueve la carpeta que acredita su marca, sin seguir enlaces y sin montajes dentro: vaciar
//!   la papelera se llevaría lo montado.
//! - Un cambio de nombre no puede exigir qué carpeta mueve. Por eso va en dos pasos: primero a una
//!   [`Reserve`] privada, donde se comprueba cuál ha llegado, y solo entonces a la papelera.
//! - La carpeta se cierra a otras cuentas antes de moverla: en la papelera no queda más a la vista.
//! - omaBOT tiene que estar parado, y los cerrojos que lo aseguran duran hasta el final.
//! - El servicio se quita después de mover: si el movimiento falla, todo sigue como estaba.
//! - La reserva dura hasta que el servicio está quitado, con una pista de a dónde va la carpeta: tras
//!   un corte, la siguiente ejecución sabe decir dónde está.
//!
//! El entorno, `/proc`, la terminal y el servicio se inyectan: las pruebas solo ven carpetas
//! temporales.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use omabot_proto::ownership::{OpenedDataDir, ReadResult};
use rustix::fs::{
    AtFlags, CWD, Mode, OFlags, RenameFlags, StatxFlags, mkdirat, openat, renameat_with, statx,
    unlinkat,
};
use rustix::io::Errno;

use super::{Res, human_size, program::quoted};

#[path = "purge/keyring.rs"]
mod keyring;

const CONFIRM: &str = "desinstalar omaBOT";
const NAME_ATTEMPTS: u32 = 1000;

/// Lo que depende del entorno.
pub(crate) struct World {
    pub data: PathBuf,
    /// La papelera de la persona, `$XDG_DATA_HOME/Trash`, si se sabe cuál es.
    pub trash: Option<PathBuf>,
    /// Carpeta personal, bases XDG y comunes: no se mueven, ni lo que las contiene.
    pub protected: Result<Vec<PathBuf>, ()>,
    pub socket: PathBuf,
    pub proc_root: PathBuf,
    /// Rutas auxiliares que esta versión no acredita para borrado; se enseñan antes de confirmar.
    pub retained: Vec<(PathBuf, String)>,
    /// Cómo escribir `omabot` en las órdenes ([`crate::program::name`]).
    pub omabot: String,
}

pub(crate) trait Console {
    fn is_terminal(&self) -> bool;
    fn say(&mut self, text: &str);
    /// `None` si la entrada se ha cerrado.
    fn ask(&mut self, prompt: &str) -> Res<Option<String>>;
}

/// El servicio de systemd, que gestiona [`crate::service`].
pub(crate) trait Service {
    /// Falla si está en marcha, si usa una carpeta que no es `data` o si no se puede saber. No para
    /// nada.
    fn verify(&mut self, data: &Path) -> Res<()>;
    /// Quita la unidad de un servicio ya parado.
    fn remove(&mut self) -> Res<String>;
}

/// Momentos del traslado en los que las pruebas meten un fallo u otro proceso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Antes de apartar la carpeta en la reserva.
    Reserve,
    /// Con la carpeta apartada, antes de comprobarla.
    Check,
    /// Antes de asegurar el apunte en el disco.
    SyncNote,
    /// Antes de pasarla a la papelera.
    Publish,
    /// Después de comprobar la entrada y justo antes del rename.
    Rename,
    /// Después del rename y antes de comprobar qué objeto llegó.
    Moved,
    /// La devolución a la reserva necesita otro nombre porque el suyo ya está ocupado.
    Rescue,
    /// Ya en la papelera, antes de asegurarlo en el disco.
    Settle,
}

type Hook<'a> = &'a mut dyn FnMut(Step) -> io::Result<()>;

#[derive(Clone)]
enum PublishError {
    Returnable(String),
    /// No intentar devolver la entrada de la reserva al perfil. Puede ser de un tercero.
    Interrupted(String),
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Returnable(message) | Self::Interrupted(message) => f.write_str(message),
        }
    }
}

fn me() -> u32 {
    // SAFETY: geteuid no falla ni toca memoria.
    unsafe { libc::geteuid() }
}

// ---------------------------------------------------------------------------------------------
// omaBOT, parado.

/// Los cerrojos del daemon, tomados hasta el final: los de los sockets de este entorno y el de la
/// carpeta de datos, que el daemon toma use el socket que use. No puede arrancar entre medias.
struct Stopped(Vec<File>);

impl Drop for Stopped {
    /// Cerrar no basta: un proceso recién lanzado puede tener aún una copia del descriptor.
    fn drop(&mut self) {
        for lock in &self.0 {
            let _ = lock.unlock();
        }
    }
}

impl Stopped {
    fn acquire(world: &World) -> Res<Self> {
        let tools = omabot_proto::paths::tools_socket_path(&world.socket);
        let parent = world.socket.parent().ok_or("la ruta del socket no vale")?;
        if let Err(e) = fs::DirBuilder::new().mode(0o700).create(parent)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(unsure(&format!("no se puede usar {parent:?}: {e}")));
        }
        let mut held = Self(Vec::new());
        for socket in [&world.socket, &tools] {
            let path = omabot_proto::paths::socket_lock_path(socket);
            let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let file = openat(CWD, &path, flags, Mode::from_raw_mode(0o600))
                .map(File::from)
                .map_err(|e| unsure(&format!("no se puede abrir {path:?}: {e}")))?;
            held.hold(file)?;
        }
        Ok(held)
    }

    /// El cerrojo de [`omabot_proto::ownership::lock_data_dir`], sobre la carpeta acreditada.
    fn hold_data(&mut self, directory: &File) -> Res<()> {
        self.hold(directory.try_clone().map_err(|e| unsure(&e.to_string()))?)
    }

    fn hold(&mut self, file: File) -> Res<()> {
        match file.try_lock() {
            Ok(()) => self.0.push(file),
            Err(fs::TryLockError::WouldBlock) => return Err(running()),
            Err(fs::TryLockError::Error(e)) => return Err(unsure(&e.to_string())),
        }
        Ok(())
    }
}

pub(crate) fn running() -> String {
    "omaBOT está en marcha: no se mueve nada. Páralo con systemctl --user stop omabotd (corta los \
     turnos de los bots) y repite la orden."
        .into()
}

fn unsure(why: &str) -> String {
    format!("no se puede confirmar que omaBOT esté parado, así que no se mueve nada: {why}")
}

/// Busca en `/proc` un omabotd de esta cuenta, que puede ser anterior al cerrojo de la carpeta, o un
/// programa que esté usando los datos, como un motor que haya quedado vivo.
fn check_processes(world: &World, root: &File) -> Res<()> {
    let fail = |e: io::Error| unsure(&format!("no se pudo leer {:?}: {e}", world.proc_root));
    let data = world.data.canonicalize().map_err(fail)?;
    let mut ids = BTreeSet::new();
    let meta = root.metadata().map_err(fail)?;
    ids.insert((meta.dev(), meta.ino()));
    for entry in fs::read_dir(&data).map_err(fail)? {
        if let Ok(meta) = entry.and_then(|entry| entry.metadata()) {
            ids.insert((meta.dev(), meta.ino()));
        }
    }
    let mut seen_any = false;
    for entry in fs::read_dir(&world.proc_root).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        seen_any = true;
        if pid != std::process::id() {
            check_process(&entry.path(), pid, &data, &ids)?;
        }
    }
    if !seen_any {
        return Err(unsure("no hay procesos a la vista"));
    }
    Ok(())
}

fn check_process(proc: &Path, pid: u32, data: &Path, ids: &BTreeSet<(u64, u64)>) -> Res<()> {
    let alive = || {
        let Ok(meta) = fs::metadata(proc) else {
            return false;
        };
        meta.uid() == me()
            && !fs::read_to_string(proc.join("stat"))
                .ok()
                .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.starts_with('Z')))
                .unwrap_or(false)
    };
    if !alive() {
        return Ok(());
    }
    let link = |name: &str| {
        let target = fs::read_link(proc.join(name)).ok()?;
        let bytes = target.as_os_str().as_bytes();
        let bytes = bytes.strip_suffix(b" (deleted)").unwrap_or(bytes);
        Some(PathBuf::from(OsStr::from_bytes(bytes)))
    };
    let base = |path: &Path| path.file_name().map(OsStr::to_owned);
    let comm = fs::read(proc.join("comm")).ok();
    let argv = fs::read(proc.join("cmdline")).ok();
    let called: Vec<OsString> = [
        comm.and_then(|c| base(Path::new(OsStr::from_bytes(c.trim_ascii())))),
        argv.and_then(|a| {
            let first = a.split(|b| *b == 0).next()?;
            base(Path::new(OsStr::from_bytes(first)))
        }),
        link("exe").and_then(|e| base(&e)),
    ]
    .into_iter()
    .flatten()
    .collect();
    if called.iter().any(|n| n == "omabotd") {
        return Err(running());
    }
    if called.is_empty() {
        return if alive() {
            Err(unsure(&format!("no se puede identificar el proceso {pid}")))
        } else {
            Ok(())
        };
    }
    let shown = called[0].to_string_lossy().into_owned();
    let busy = || {
        format!(
            "el programa {shown:?} (proceso {pid}) está usando la carpeta de datos: no se mueve \
             nada. Ciérralo, o sal de esa carpeta, y repite la orden."
        )
    };
    if link("cwd").is_some_and(|d| d.starts_with(data)) {
        return Err(busy());
    }
    // Algunos, como los agentes de claves, no dejan ver sus ficheros. No son de omaBOT.
    let Ok(fds) = fs::read_dir(proc.join("fd")) else {
        return Ok(());
    };
    for fd in fds.flatten() {
        let inside = fs::read_link(fd.path()).is_ok_and(|t| t.starts_with(data));
        let same = fs::metadata(fd.path()).is_ok_and(|m| ids.contains(&(m.dev(), m.ino())));
        if inside || same {
            return Err(busy());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// La carpeta de datos.

/// La carpeta de datos, acreditada, o `None` si no existe. `Err` lleva el motivo para no moverla.
fn accredit(world: &World) -> Res<Option<OpenedDataDir>> {
    let refuse = |why: &str| format!("los datos de {:?} no se mueven: {why}", world.data);
    let Some(opened) = OpenedDataDir::open(&world.data).map_err(|e| refuse(&e.to_string()))? else {
        return Ok(None);
    };
    let protected = world
        .protected
        .as_ref()
        .map_err(|()| refuse("no se pudieron comprobar las carpetas protegidas"))?;
    let inspection = opened.inspect();
    let placed = [
        &inspection.parent_is_private,
        &inspection.directory_is_private,
        &inspection.has_no_mount_points,
        &inspection.path_still_matches,
    ]
    .into_iter()
    .all(|check| matches!(check, Some(Ok(true))))
        && crate::service::protected_directory_reason(&world.data, protected) == Ok(None);
    if !placed || !matches!(inspection.marker, Ok(ReadResult::Valid(_))) {
        return Err(refuse(&crate::service::ownership_status_from_inspection(
            &world.data,
            protected,
            inspection,
        )));
    }
    check_mounts(world, &world.data).map_err(|e| refuse(&e))?;
    Ok(Some(opened))
}

/// Que no haya nada montado dentro de `dir`. Mover la carpeta lo llevaría a la papelera.
fn check_mounts(world: &World, dir: &Path) -> Res<()> {
    let list = world.proc_root.join("self/mountinfo");
    let mounts = fs::read(&list).map_err(|e| format!("no se pudo leer {list:?}: {e}"))?;
    let data = dir.canonicalize().map_err(|e| e.to_string())?;
    for line in mounts.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let point = line
            .split(|b| *b == b' ')
            .nth(4)
            .ok_or_else(|| format!("no se entiende {list:?}"))?;
        let point = PathBuf::from(OsString::from_vec(unescape(point)));
        if point.starts_with(&data) {
            return Err(format!(
                "hay algo montado en {point:?}. Desmóntalo y repite la orden"
            ));
        }
    }
    Ok(())
}

/// Los espacios y similares vienen en octal: `\040`.
fn unescape(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&first, tail)) = rest.split_first() {
        let code = tail
            .get(..3)
            .filter(|_| first == b'\\')
            .and_then(|c| std::str::from_utf8(c).ok())
            .and_then(|c| u8::from_str_radix(c, 8).ok());
        out.push(code.unwrap_or(first));
        rest = if code.is_some() { &tail[3..] } else { tail };
    }
    out
}

/// Lo que ocupa, sin seguir enlaces.
fn used(path: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    let mut total = meta.blocks() * 512;
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            total += used(&entry?.path())?;
        }
    }
    Ok(total)
}

// ---------------------------------------------------------------------------------------------
// La papelera, según la especificación de freedesktop.org que siguen los gestores de archivos.

struct Trash {
    path: PathBuf,
    /// La carpeta que contiene la papelera, y la propia papelera.
    parent: File,
    root: File,
    files: File,
    info: File,
}

/// Disco y montaje: un cambio de nombre no puede salir de ahí.
fn volume(dir: &File) -> io::Result<(u32, u32, u64)> {
    let s = statx(
        dir,
        "",
        AtFlags::EMPTY_PATH,
        StatxFlags::BASIC_STATS | StatxFlags::MNT_ID,
    )?;
    if s.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
        return Err(io::Error::other("el sistema no dice en qué montaje está"));
    }
    Ok((s.stx_dev_major, s.stx_dev_minor, s.stx_mnt_id))
}

/// La papelera, si se puede mover a ella `root` con un cambio de nombre. Sin `create` no crea nada,
/// y devuelve `None` si está por crear.
fn open_trash(world: &World, root: &File, create: bool) -> Res<Option<Trash>> {
    let path = world
        .trash
        .as_deref()
        .ok_or("no se sabe dónde está tu papelera. No se ha movido nada.")?;
    let refuse = |why: &str| {
        format!(
            "no se puede usar la papelera {path:?}: {why}. No se ha movido nada, y el servicio \
             sigue igual.\nPuedes arreglarlo y repetir la orden. O, con omaBOT parado, quitar el \
             servicio con omabot uninstall y llevar tú {:?} a donde quieras.",
            world.data
        )
    };
    let check = |dir: File| -> Res<File> {
        let (here, there) = volume(&dir)
            .and_then(|here| Ok((here, volume(root)?)))
            .map_err(|e| refuse(&e.to_string()))?;
        if here != there {
            return Err(refuse("está en otro disco o volumen que los datos"));
        }
        let meta = dir.metadata().map_err(|e| refuse(&e.to_string()))?;
        if meta.uid() != me() || meta.mode() & 0o022 != 0 {
            return Err(refuse("otras cuentas pueden modificarla"));
        }
        Ok(dir)
    };
    let child = |dir: &File, name: &OsStr| -> Res<Option<File>> {
        if create {
            match mkdirat(dir, name, Mode::from_raw_mode(0o700)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(e) => return Err(refuse(&e.to_string())),
            }
        }
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        match openat(dir, name, flags, Mode::empty()) {
            Ok(found) => check(found.into()).map(Some),
            Err(Errno::NOENT) => Ok(None),
            Err(Errno::LOOP | Errno::NOTDIR) => Err(refuse(&format!(
                "{name:?} es un enlace o no es una carpeta"
            ))),
            Err(e) => Err(refuse(&e.to_string())),
        }
    };
    let (parent, name) = path
        .parent()
        .zip(path.file_name())
        .ok_or_else(|| refuse("la ruta no vale"))?;
    let parent = OpenedDataDir::open(parent)
        .map_err(|e| refuse(&e.to_string()))?
        .ok_or_else(|| refuse("no existe la carpeta que la contiene"))?;
    let parent = parent
        .directory()
        .try_clone()
        .map_err(|e| refuse(&e.to_string()))?;
    let parent = check(parent)?;
    let Some(root) = child(&parent, name)? else {
        return Ok(None);
    };
    let files = child(&root, OsStr::new("files"))?;
    let info = child(&root, OsStr::new("info"))?;
    let Some((files, info)) = files.zip(info) else {
        return Ok(None);
    };
    Ok(Some(Trash {
        path: path.to_owned(),
        parent,
        root,
        files,
        info,
    }))
}

/// Cómo devolver a su sitio a mano la carpeta de inodo `id`, y quitar después su apunte, si lo tiene,
/// y la reserva. Con `-nT`, `mv` no reemplaza ni se mete en lo que haya, pero puede terminar bien sin
/// haber movido nada: lo demás solo se quita tras comprobar que la carpeta ha llegado.
fn by_hand(id: u64, from: &Path, to: &Path, note: Option<&Path>, reserve: &Path) -> String {
    let (from, dest) = (quoted(from), quoted(to));
    let clue = quoted(&clue_path(reserve, to));
    let note = note.map_or(String::new(), |n| format!("{} ", quoted(n)));
    format!(
        "Con omaBOT parado y sin nada en {to:?}, pega esto entero:\n  mv -nT {from} {dest} &&\n    \
         [ ! -e {from} ] && [ \"$(stat -c %i {dest})\" = {id} ] &&\n    \
         rm -f -- {note}{clue} &&\n    rmdir -- {} ||\n    \
         echo 'No se ha terminado de restaurar. Mira si hay algo en el destino y no borres nada.'",
        quoted(reserve)
    )
}

fn same_folder(at: &File, name: &OsStr, ours: &File) -> io::Result<bool> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let now = File::from(openat(at, name, flags, Mode::empty())?).metadata()?;
    let ours = ours.metadata()?;
    Ok((now.dev(), now.ino()) == (ours.dev(), ours.ino()))
}

// ---------------------------------------------------------------------------------------------
// La reserva: una carpeta privada junto a los datos, en su mismo volumen.

/// El nombre es fijo para que un corte a medias se note en la siguiente ejecución.
fn reserve_path(data: &Path) -> Res<PathBuf> {
    let name = data.file_name().ok_or("la ruta de los datos no vale")?;
    let mut hidden = OsString::from(".");
    hidden.push(name);
    Ok(data.with_file_name(suffixed(&hidden, ".omabot-purge")))
}

/// La pista que se deja en la reserva. No puede llamarse igual que la carpeta que guarda.
fn clue_name(name: &OsStr) -> OsString {
    suffixed(name, ".destino")
}

fn clue_path(reserve: &Path, data: &Path) -> PathBuf {
    reserve.join(clue_name(data.file_name().unwrap_or_default()))
}

/// Cómo quitar a mano la reserva, que solo se deja quitar sin nada más que la pista.
fn tidy(reserve: &Path, data: &Path) -> String {
    format!(
        "  rm -f -- {}\n  rmdir -- {}",
        quoted(&clue_path(reserve, data)),
        quoted(reserve)
    )
}

/// Qué hacer con los datos, de inodo `id`, ya en la papelera y la desinstalación sin terminar. Son
/// dos caminos distintos: al terminar, el contenido y su apunte se quedan en la papelera.
fn in_trash(id: u64, place: &Path, data: &Path, reserve: &Path) -> String {
    let name = suffixed(place.file_name().unwrap_or_default(), ".trashinfo");
    let note = place
        .ancestors()
        .nth(2)
        .unwrap_or(place)
        .join("info")
        .join(name);
    format!(
        "Tus datos están en la papelera: {place:?}\nNo arranques omaBOT: crearía una carpeta vacía en \
         su sitio.\n\nElige solo una de las dos:\n\n1. Terminar de desinstalar. Tus datos se quedan \
         en la papelera. Si da error, resuélvelo y repite:\n  omabot uninstall &&\n    rm -f -- {} \
         &&\n    rmdir -- {}\n\n2. Volver atrás y dejar tus datos en su sitio. {}",
        quoted(&clue_path(reserve, data)),
        quoted(reserve),
        by_hand(id, place, data, Some(&note), reserve)
    )
}

fn look(path: &Path) -> Res<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("no se pudo comprobar {path:?}: {e}")),
    }
}

/// Se niega si una ejecución anterior se quedó a medias, y dice dónde están los datos. Solo lee.
fn check_interrupted(world: &World) -> Res<()> {
    let path = reserve_path(&world.data)?;
    if look(&path)
        .map_err(|e| format!("{e}. No se mueve nada."))?
        .is_none()
    {
        return Ok(());
    }
    Err(format!(
        "una desinstalación anterior se quedó a medias y dejó {path:?}: no se mueve nada.\n{}",
        where_it_stopped(&world.data, &path).unwrap_or_else(|why| why)
    ))
}

fn where_it_stopped(data: &Path, reserve: &Path) -> Res<String> {
    let name = data.file_name().ok_or("la ruta de los datos no vale")?;
    let tidy = tidy(reserve, data);
    let kept = reserve.join(name);
    let meta = look(reserve)?
        .filter(|m| m.is_dir() && m.uid() == me())
        .ok_or_else(|| format!("no se pudo verificar la carpeta auxiliar {reserve:?}"))?;
    let clue = reserve.join(clue_name(name));
    let clue = match look(&clue)? {
        Some(entry) if entry.is_file() => {
            let text =
                fs::read(&clue).map_err(|e| format!("no se pudo leer la pista {clue:?}: {e}"))?;
            Some(parse_clue(&text).ok_or_else(|| format!("no se entiende la pista {clue:?}"))?)
        }
        Some(_) => return Err(format!("la pista {clue:?} no es un fichero normal")),
        None => None,
    };
    // Si hay varias entradas o alguien ocupó el hueco, «mv» podría instalar una carpeta
    // ajena en el perfil. Tampoco se debe ofrecer quitar una reserva que contiene datos.
    let mut entries = Vec::new();
    let read_error = |e: io::Error| format!("no se pudo leer la reserva {reserve:?}: {e}");
    for entry in fs::read_dir(reserve).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        if entry.file_name() != clue_name(name) {
            entries.push(entry.path());
        }
    }
    let original = |entry: &fs::Metadata, id: u64| {
        entry.is_dir() && entry.dev() == meta.dev() && entry.ino() == id
    };
    let slot = look(&kept)?;
    if entries.iter().any(|entry| entry != &kept)
        || matches!((&slot, &clue), (Some(entry), Some((id, _))) if !original(entry, *id))
    {
        entries.sort();
        let mut out = format!(
            "La reserva ha cambiado. Conserva estas rutas: {entries:?}. No arranques omaBOT ni \
             restaures nada en {data:?} hasta identificar cada carpeta."
        );
        if let Some((id, place)) = clue {
            for entry in entries {
                if look(&entry)?.as_ref().is_some_and(|m| original(m, id)) {
                    let _ = write!(out, "\nLa carpeta acreditada está en {entry:?}.");
                }
            }
            if look(&place)?.is_some() {
                let _ = write!(out, "\nNo vacíes la papelera. Revisa también {place:?}.");
            }
        }
        return Ok(out);
    }
    if let Some(meta) = slot {
        return Ok(format!(
            "Tus datos pueden estar en {kept:?}: no arranques omaBOT todavía.\nPara devolverlos a su \
             sitio: {}",
            by_hand(meta.ino(), &kept, data, None, reserve)
        ));
    }
    let now = look(data)?;
    let Some((id, place)) = clue else {
        // La pista se asegura antes de ir a la papelera: sin ella, no llegó o ya había terminado.
        let state = if now.is_some() {
            format!(
                "Hay una carpeta de datos en su sitio, {data:?}, y en la auxiliar no queda nada."
            )
        } else {
            format!("No hay datos en {data:?} ni en la carpeta auxiliar: míralo en tu papelera.")
        };
        return Ok(format!(
            "{state}\nQuita la auxiliar y repite la orden:\n{tidy}"
        ));
    };
    let ours = |meta: &fs::Metadata| meta.is_dir() && meta.ino() == id;
    if look(&place)?.as_ref().is_some_and(ours) {
        return Ok(in_trash(id, &place, data, reserve));
    }
    let state = if now.as_ref().is_some_and(ours) {
        format!("Tus datos están en su sitio: {data:?}")
    } else {
        format!(
            "Tus datos se llevaron a la papelera, a {place:?}, pero ya no están ahí ni en {data:?}. \
             Si no los has movido tú ni has vaciado la papelera, búscalos antes de seguir."
        )
    };
    Ok(format!(
        "{state}\nEl servicio puede seguir puesto. Para continuar, quita la carpeta auxiliar y repite \
         la orden:\n{tidy}"
    ))
}

/// El inodo de la carpeta, que no cambia al moverla, y su ruta en la papelera.
fn parse_clue(text: &[u8]) -> Option<(u64, PathBuf)> {
    let at = text.iter().position(|b| *b == b'\n')?;
    let id = std::str::from_utf8(&text[..at]).ok()?.parse().ok()?;
    let place = PathBuf::from(OsStr::from_bytes(&text[at + 1..]));
    place.is_absolute().then_some((id, place))
}

struct Reserve<'a> {
    opened: &'a OpenedDataDir,
    data: &'a Path,
    name: &'a OsStr,
    /// El inodo de la carpeta acreditada.
    id: u64,
    path: PathBuf,
    dir: File,
}

impl<'a> Reserve<'a> {
    fn create(opened: &'a OpenedDataDir, data: &'a Path) -> Res<Self> {
        let path = reserve_path(data)?;
        let meta = opened.directory().metadata().map_err(|e| e.to_string())?;
        let fail = |e: Errno| format!("no se pudo crear {path:?}: {e}");
        let name = data.file_name().ok_or("la ruta de los datos no vale")?;
        let own = path.file_name().ok_or("la ruta de los datos no vale")?;
        mkdirat(opened.parent(), own, Mode::from_raw_mode(0o700)).map_err(fail)?;
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let dir = openat(opened.parent(), own, flags, Mode::empty()).map_err(fail)?;
        Ok(Self {
            opened,
            data,
            name,
            id: meta.ino(),
            dir: dir.into(),
            path,
        })
    }

    /// Aparta lo que haya en el sitio de los datos. Aún no se sabe si es lo acreditado.
    fn take(&self) -> io::Result<()> {
        let parent = self.opened.parent();
        renameat_with(
            parent,
            self.name,
            &self.dir,
            self.name,
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    }

    /// Que lo apartado sea la carpeta acreditada, con su marca y sin nada montado dentro.
    fn check(&self, world: &World) -> Res<()> {
        let ours = self.opened.directory();
        if !same_folder(&self.dir, self.name, ours).map_err(|e| e.to_string())? {
            return Err("la carpeta cambió en el último momento".into());
        }
        let now = self.opened.inspect();
        if !matches!(now.marker, Ok(ReadResult::Valid(_)))
            || !matches!(now.directory_is_private, Some(Ok(true)))
            || !matches!(now.has_no_mount_points, Some(Ok(true)))
        {
            return Err("la marca o los permisos cambiaron en el último momento".into());
        }
        check_mounts(world, &self.path.join(self.name))
    }

    /// Deja escrito y asegurado en el disco a dónde va a ir la carpeta.
    fn leave_clue(&self, place: &Path) -> io::Result<()> {
        let mut text = format!("{}\n", self.id).into_bytes();
        text.extend(place.as_os_str().as_bytes());
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mode = Mode::from_raw_mode(0o600);
        let mut file = File::from(openat(&self.dir, clue_name(self.name), flags, mode)?);
        file.write_all(&text)?;
        file.sync_all()?;
        self.dir.sync_all()?;
        self.opened.parent().sync_all()
    }

    /// Devuelve lo apartado a su sitio, sin pisar nada, y cuenta cómo ha quedado.
    fn give_back(self, why: &str) -> String {
        let data = self.data;
        let parent = self.opened.parent();
        let back = renameat_with(
            &self.dir,
            self.name,
            parent,
            self.name,
            RenameFlags::NOREPLACE,
        );
        match back {
            Ok(()) => {
                let synced = self.dir.sync_all().and_then(|()| parent.sync_all());
                let returned_original = same_folder(parent, self.name, self.opened.directory());
                let left = self.discard();
                let remaining = fs::read_dir(&self.path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|entry| entry.file_name() != clue_name(self.name))
                    .map(|entry| entry.path())
                    .collect::<Vec<_>>();
                let mut out = match returned_original {
                    Ok(true) => not_moved(data, &format!("{why}. La carpeta ha vuelto a su sitio")),
                    Ok(false) => {
                        let whereabouts = if remaining.is_empty() {
                            "La carpeta original ya no estaba en su sitio; omaBOT no la ha movido a \
                             la papelera y no se sabe dónde está."
                                .to_owned()
                        } else {
                            format!(
                                "La carpeta acreditada puede seguir apartada en {:?} (contenido: \
                                 {remaining:?}); comprueba esas rutas antes de continuar.",
                                self.path
                            )
                        };
                        format!(
                            "{why}. La carpeta que quedó en la reserva se ha devuelto a {data:?}, \
                             pero no es la carpeta acreditada. {whereabouts} El servicio sigue igual."
                        )
                    }
                    Err(e) => format!(
                        "{why}. La carpeta que quedó en la reserva se ha devuelto a {data:?}, pero \
                         no se pudo comprobar si es la acreditada ({e}). No se puede confirmar dónde \
                         está la carpeta original. El servicio sigue igual."
                    ),
                };
                out.push_str(&left);
                if let Err(e) = synced {
                    let _ = write!(
                        out,
                        "\nNo se ha podido asegurar en el disco: {e}. Si hay un corte, búscala en \
                         {:?}.",
                        self.path
                    );
                }
                out
            }
            Err(e) => {
                let kept = self.path.join(self.name);
                // Puede no ser la acreditada. Si no se sabe cuál es, la orden no dará nada por hecho.
                let id = fs::symlink_metadata(&kept).map_or(0, |meta| meta.ino());
                format!(
                    "{why}, y lo que había en {data:?} no se ha podido devolver a su sitio: {e}.\nNo \
                     está en la papelera ni se ha borrado: sigue entero en {kept:?}\nEl servicio \
                     sigue igual: no arranques omaBOT todavía.\nPara devolverlo: {}",
                    by_hand(id, &kept, data, None, &self.path)
                )
            }
        }
    }

    /// Quita la reserva, que solo se deja quitar si no guarda nada más que la pista. Si no puede,
    /// devuelve el aviso para la persona.
    fn discard(&self) -> String {
        let parent = self.opened.parent();
        let own = self.path.file_name().unwrap_or_default();
        let done = same_folder(parent, own, &self.dir).and_then(|same| {
            if !same {
                return Err(io::Error::other("ha cambiado"));
            }
            match unlinkat(&self.dir, clue_name(self.name), AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(e) => return Err(e.into()),
            }
            Ok(unlinkat(parent, own, AtFlags::REMOVEDIR)?)
        });
        let _ = parent.sync_all();
        match done {
            Ok(()) => String::new(),
            Err(e) => format!(
                "\nNo se ha podido quitar la carpeta auxiliar {:?}: {e}. Quítala tú:\n{}",
                self.path,
                tidy(&self.path, self.data)
            ),
        }
    }
}

fn not_moved(data: &Path, why: &str) -> String {
    format!("no se han movido los datos de {data:?}: {why}. El servicio sigue igual.")
}

/// La ruta como la piden los `.trashinfo`: con escapes, como en una URL.
fn encode(path: &Path) -> String {
    let mut out = String::new();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
            out.push(char::from(*byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn suffixed(name: &OsStr, suffix: &str) -> OsString {
    let mut name = name.to_owned();
    name.push(suffix);
    name
}

impl Trash {
    /// Lleva la carpeta a la papelera y devuelve su ruta allí y la reserva, que guarda la pista hasta
    /// terminar. Si falla, el error cuenta dónde está.
    fn take<'a>(
        &self,
        world: &'a World,
        opened: &'a OpenedDataDir,
        hook: Hook,
    ) -> Res<(PathBuf, Reserve<'a>)> {
        let data = &world.data;
        // Si el disco no sabe asegurar estas carpetas, mejor saberlo antes de mover. Además la
        // papelera puede estar recién creada.
        for dir in [
            &self.files,
            &self.info,
            &self.root,
            &self.parent,
            opened.parent(),
        ] {
            dir.sync_all().map_err(|e| {
                not_moved(
                    data,
                    &format!("el disco no confirma los cambios de sitio: {e}"),
                )
            })?;
        }
        // Lo que protegía a los datos pudo ser la carpeta de la que salen. Cerrada ella misma, da
        // igual quién pueda mirar en la papelera.
        let root = opened.directory();
        root.set_permissions(fs::Permissions::from_mode(0o700))
            .and_then(|()| root.sync_all())
            .map_err(|e| {
                not_moved(
                    data,
                    &format!("no se pudo cerrar la carpeta a otras cuentas: {e}"),
                )
            })?;
        let reserve = Reserve::create(opened, data).map_err(|e| not_moved(data, &e))?;
        if let Err(e) = hook(Step::Reserve).and_then(|()| reserve.take()) {
            let left = reserve.discard();
            return Err(not_moved(data, &e.to_string()) + &left);
        }
        let name = match self.publish(world, &reserve, hook) {
            Ok(name) => name,
            Err(PublishError::Interrupted(why)) => {
                let state = where_it_stopped(data, &reserve.path).unwrap_or_else(|e| e);
                return Err(format!("{why}. No se ha quitado el servicio.\n{state}"));
            }
            Err(PublishError::Returnable(why)) => return Err(reserve.give_back(&why)),
        };
        let place = self.place(&name);
        hook(Step::Settle)
            .and_then(|()| self.files.sync_all())
            .and_then(|()| reserve.dir.sync_all())
            .map_err(|e| {
                format!(
                    "La carpeta de datos ya ha cambiado de sitio, pero no se ha podido asegurar en el \
                     disco: {e}. Si hay un corte antes de que se asiente, búscala también en {:?}.\n\
                     El servicio no se ha quitado.\n{}",
                    reserve.path,
                    in_trash(reserve.id, &place, data, &reserve.path)
                )
            })?;
        Ok((place, reserve))
    }

    fn place(&self, name: &OsStr) -> PathBuf {
        self.path.join("files").join(name)
    }

    /// Deshacer el traslado sin sobrescribir una entrada que apareciera en la reserva.
    /// Si el nombre de siempre está ocupado, se conserva todo apartado para revisión.
    fn take_back(&self, reserve: &Reserve, chosen: &OsStr, hook: Hook) -> io::Result<OsString> {
        for n in 0..=NAME_ATTEMPTS {
            let target = if n == 0 {
                reserve.name.to_owned()
            } else {
                hook(Step::Rescue)?;
                OsString::from(format!("rescatada-{n}"))
            };
            match renameat_with(
                &self.files,
                chosen,
                &reserve.dir,
                &target,
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => return Ok(target),
                Err(Errno::EXIST | Errno::NOTEMPTY) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(io::Error::other("no queda un nombre libre en la reserva"))
    }

    fn undo_publish(
        &self,
        reserve: &Reserve,
        chosen: &OsStr,
        note: &OsStr,
        problem: &str,
        hook: Hook,
    ) -> PublishError {
        let place = self.place(chosen);
        let info = self.path.join("info").join(note);
        let target = match self.take_back(reserve, chosen, hook) {
            Ok(target) => target,
            Err(e) => {
                return PublishError::Interrupted(format!(
                    "{problem}. No se pudo revertir sin sobrescribir ({e}). No vacíes la papelera. \
                     Comprueba {place:?}, su apunte {info:?} y la reserva {:?}",
                    reserve.path
                ));
            }
        };
        // El apunte sigue siendo necesario hasta asegurar las dos caras del cambio de nombre.
        let saved = reserve.path.join(&target);
        if let Err(e) = reserve.dir.sync_all().and_then(|()| self.files.sync_all()) {
            return PublishError::Interrupted(format!(
                "{problem}. Se apartó la carpeta en {saved:?}, pero el disco no lo confirmó ({e}). \
                 Si hay un corte, revisa también {place:?} y el apunte {info:?}"
            ));
        }
        if target == reserve.name {
            return PublishError::Returnable(format!("{problem}. No se ha dejado en la papelera"));
        }
        let mut message = format!(
            "{problem}. Se ha sacado de la papelera y se conserva en {saved:?}. \
             Otra entrada ocupa {:?} y sigue intacta",
            reserve.path.join(reserve.name)
        );
        let removed = unlinkat(&self.info, note, AtFlags::empty())
            .map_err(io::Error::from)
            .and_then(|()| self.info.sync_all());
        if let Err(e) = removed {
            let _ = write!(
                message,
                ". Revisa el apunte {info:?}. No se pudo confirmar su retirada ({e})"
            );
        }
        PublishError::Interrupted(message)
    }

    /// Pasa lo reservado a la papelera con el primer nombre libre, que devuelve. Antes deja el
    /// apunte con el que el gestor de archivos sabe devolverlo a su sitio. Si falla, sigue en la
    /// reserva.
    fn publish(
        &self,
        world: &World,
        reserve: &Reserve,
        hook: Hook,
    ) -> Result<OsString, PublishError> {
        let name = reserve.name;
        let text = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(&world.data),
            jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S")
        );
        for n in 1..=NAME_ATTEMPTS {
            let chosen = if n == 1 {
                name.to_owned()
            } else {
                suffixed(name, &format!(".{n}"))
            };
            let note = suffixed(&chosen, ".trashinfo");
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
            let mut file = match openat(&self.info, &note, flags, Mode::from_raw_mode(0o600)) {
                Ok(file) => File::from(file),
                Err(Errno::EXIST) => continue,
                Err(e) => {
                    return Err(PublishError::Returnable(format!(
                        "no se pudo escribir en la papelera: {e}"
                    )));
                }
            };
            // El nombre del apunte está en `info`: sin asegurarla, un corte podría perderlo.
            let done = file
                .write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
                .and_then(|()| hook(Step::SyncNote))
                .and_then(|()| self.info.sync_all())
                .and_then(|()| reserve.leave_clue(&self.place(&chosen)))
                .map_err(|e| {
                    PublishError::Returnable(format!(
                        "no se pudo asegurar en el disco el apunte: {e}"
                    ))
                })
                .and_then(|()| {
                    hook(Step::Check).map_err(|e| PublishError::Returnable(e.to_string()))
                })
                .and_then(|()| reserve.check(world).map_err(PublishError::Returnable))
                .and_then(|()| {
                    hook(Step::Publish).map_err(|e| PublishError::Returnable(e.to_string()))
                })
                .and_then(|()| {
                    hook(Step::Rename).map_err(|e| PublishError::Returnable(e.to_string()))?;
                    let free = RenameFlags::NOREPLACE;
                    match renameat_with(&reserve.dir, name, &self.files, &chosen, free) {
                        Ok(()) => {
                            let identity = hook(Step::Moved).and_then(|()| {
                                same_folder(&self.files, &chosen, reserve.opened.directory())
                            });
                            let problem = match identity {
                                Ok(true) => return Ok(true),
                                Ok(false) => "la carpeta movida no era la acreditada".to_owned(),
                                Err(e) => format!(
                                    "no se pudo comprobar la identidad de la carpeta movida ({e})"
                                ),
                            };
                            Err(self.undo_publish(reserve, &chosen, &note, &problem, hook))
                        }
                        Err(Errno::EXIST) => Ok(false),
                        Err(Errno::XDEV) => Err(PublishError::Returnable(
                            "la papelera está en otro disco o volumen".into(),
                        )),
                        Err(e) => Err(PublishError::Returnable(e.to_string())),
                    }
                });
            if matches!(done, Ok(true)) {
                return Ok(chosen);
            }
            if let Err(error @ PublishError::Interrupted(_)) = &done {
                return Err(error.clone());
            }
            if let Err(left) = unlinkat(&self.info, &note, AtFlags::empty()) {
                let why = done.err().map_or_else(
                    || "el nombre está ocupado".to_owned(),
                    |error| error.to_string(),
                );
                return Err(PublishError::Returnable(format!(
                    "{why}. En la papelera queda un apunte suelto, {note:?}, que puedes borrar \
                     ({left})"
                )));
            }
            done?;
        }
        Err(PublishError::Returnable(format!(
            "ya hay demasiadas cosas llamadas {name:?}"
        )))
    }
}

// ---------------------------------------------------------------------------------------------
// La orden.

fn nothing(world: &World) -> String {
    format!(
        "No hay datos que mover en {:?}. Para quitar el servicio: omabot uninstall",
        world.data
    )
}

const KEPT: &str = "\
Queda fuera, y no se toca:
  - Las entradas del llavero fuera de la colección o target que reconoce omaBOT, con atribución
    ambigua o sin una etiqueta segura y única. Se muestran sus metadatos, nunca sus valores.
  - La configuración, los registros y el socket cuando no tienen una marca que acredite su
    propiedad; se conservan y se enumeran para que puedas revisarlos.
  - Los programas y el lanzador: scripts/install.sh --uninstall
  - Tus repositorios, con sus ramas bot/…
  - Los datos de otros perfiles y de cualquier otra carpeta.";

const WORK: &str = "\
AVISO: dentro puede haber trabajo de los bots sin subir, en la carpeta worktrees. omaBOT no lo
comprueba: si te importa, revísalo o súbelo antes. Va a la papelera con todo lo demás.
Mientras esté allí no ejecutes git worktree prune en tus repositorios: Git olvidaría esas copias de
trabajo. También lo hace solo pasados unos meses. Los ficheros seguirían en la papelera.";

/// Lo que se va a hacer, sin tocar nada.
fn describe(world: &World) -> String {
    let mut out = String::new();
    let size = used(&world.data).map_or("tamaño sin calcular".into(), human_size);
    let _ = writeln!(
        out,
        "Se movería a la papelera la carpeta de datos entera, con todo lo que tiene dentro, también \
         lo que hayas puesto tú:\n  {:?} ({size})\n  Papelera: {:?}",
        world.data,
        world.trash.as_deref().unwrap_or(Path::new(""))
    );
    if fs::symlink_metadata(world.data.join("desktop-install-v2")).is_ok() {
        let _ = writeln!(
            out,
            "\nEl registro del lanzador está dentro. Si también quieres quitar el lanzador, \
             cancela y ejecuta antes scripts/install.sh --uninstall: sin ese registro no sabrá que \
             es de omaBOT."
        );
    }
    let _ = writeln!(
        out,
        "\n{WORK}\n\nLa carpeta de datos no se borra todavía: hasta que vacíes la papelera, sigue ocupando \
         espacio y los puedes restaurar con tu gestor de archivos.\nVaciarla, a mano o porque tu \
         escritorio lo haga solo, SÍ los borra para siempre, incluido el trabajo de los bots.\n"
    );
    if let Ok(reserve) = reserve_path(&world.data) {
        let _ = writeln!(
            out,
            "Si la orden se corta a medias, no arranques omaBOT: busca tus datos en la papelera y en \
             {reserve:?}, o repite la orden y te dirá dónde están.\n"
        );
    }
    for (path, reason) in &world.retained {
        let _ = writeln!(
            out,
            "\nSe conserva el recurso adicional {path:?} ({reason})."
        );
    }
    out.push_str(KEPT);
    out
}

/// El plan real, sin tocar nada.
#[cfg(test)]
pub(crate) fn preview(world: &World) -> String {
    match preview_data(world) {
        Ok(None) => nothing(world),
        Ok(Some(_)) => describe(world),
        Err(why) => why,
    }
}

/// Simulación con metadatos del llavero. No desbloquea ni modifica entradas.
pub(crate) fn preview_with(world: &World, keyring: &mut dyn keyring::Keyring) -> String {
    let opened = match preview_data(world) {
        Ok(Some(opened)) => opened,
        Ok(None) => return nothing(world),
        Err(why) => return why,
    };
    let _ = opened;
    let mut out = describe(world);
    match keyring::plan(&world.data, keyring) {
        Ok(entries) => out.push_str(&format!("\n{}", describe_credentials(&entries))),
        Err(why) => out.push_str(&format!(
            "\nCredenciales del llavero: no se pudo comprobar ({why}); se conservan todas."
        )),
    }
    out
}

fn preview_data(world: &World) -> Res<Option<OpenedDataDir>> {
    check_interrupted(world)?;
    let Some(opened) = accredit(world)? else {
        return Ok(None);
    };
    open_trash(world, opened.directory(), false)?;
    Ok(Some(opened))
}

#[cfg(test)]
pub(crate) fn preview_system(world: &World) -> String {
    preview_with(world, &mut keyring::EmptyKeyring)
}

#[cfg(not(test))]
pub(crate) fn preview_system(world: &World) -> String {
    preview_with(world, &mut keyring::SystemKeyring)
}

#[cfg(test)]
pub(crate) fn run(
    world: &World,
    console: &mut dyn Console,
    service: &mut dyn Service,
) -> Res<String> {
    run_with(
        world,
        console,
        service,
        &mut keyring::EmptyKeyring,
        &mut |_| Ok(()),
    )
}

#[cfg(not(test))]
pub(crate) fn run(
    world: &World,
    console: &mut dyn Console,
    service: &mut dyn Service,
) -> Res<String> {
    run_with(
        world,
        console,
        service,
        &mut keyring::SystemKeyring,
        &mut |_| Ok(()),
    )
}

fn run_with(
    world: &World,
    console: &mut dyn Console,
    service: &mut dyn Service,
    keyring: &mut dyn keyring::Keyring,
    hook: Hook,
) -> Res<String> {
    if !console.is_terminal() {
        return Err(
            "--purge pide confirmación y solo funciona en una terminal: no se ha movido nada. \
             Para ver el plan: omabot uninstall --purge --simular"
                .into(),
        );
    }
    // Tras un corte el servicio puede haber quedado de cualquier manera: que su aviso no tape dónde
    // están los datos.
    service
        .verify(&world.data)
        .map_err(|why| match check_interrupted(world) {
            Ok(()) => why,
            Err(pending) => format!("{why}\n\nAdemás, {pending}"),
        })?;
    let mut stopped = Stopped::acquire(world)?;
    check_interrupted(world)?;
    let Some(opened) = accredit(world)? else {
        return Ok(nothing(world));
    };
    let root = opened.directory();
    stopped.hold_data(root)?;
    check_processes(world, root)?;
    open_trash(world, root, false)?;
    let credentials = keyring::plan(&world.data, keyring)?;
    console.say(&format!(
        "{}\n{}\n",
        describe(world),
        describe_credentials(&credentials)
    ));
    let mut selected = Vec::new();
    for planned in &credentials {
        if let keyring::Ownership::Profile(label) = &planned.ownership
            && console
                .ask(&format!(
                    "¿Borrar «{label}»? Si la usa otro programa o perfil, también perderá acceso. Escribe «borrar» para seleccionarla; otra respuesta la conserva: "
                ))?
                .as_deref()
                == Some("borrar")
        {
            selected.push(planned.entry.clone());
        }
    }
    let answer = console.ask(&format!(
        "Para confirmar la desinstalación escribe «{CONFIRM}»: "
    ))?;
    if answer.as_deref() != Some(CONFIRM) {
        return Err("cancelado: no se ha movido nada".into());
    }

    // Mientras la persona decidía ha pasado el tiempo: se comprueba todo otra vez.
    service.verify(&world.data)?;
    check_processes(world, root)?;
    let id = |dir: &File| dir.metadata().map(|m| (m.dev(), m.ino())).ok();
    if !accredit(world)?.is_some_and(|now| id(now.directory()) == id(root)) {
        return Err(format!(
            "{:?} ha cambiado: no se ha movido nada",
            world.data
        ));
    }
    let mut deleted = 0usize;
    for entry in &selected {
        if let Err(why) = keyring.delete(entry) {
            return Err(format!(
                "fallo parcial del llavero: se confirmaron {deleted} credenciales retiradas; no se pudo confirmar la siguiente operación ({why}), que quizá sí se completó. Los datos siguen en su sitio y puedes repetir `omabot uninstall --purge` para reintentar."
            ));
        }
        deleted += 1;
    }
    let trash = open_trash(world, root, true)
        .map_err(|why| partial_credentials_before_move(&why, deleted))?
        .ok_or_else(|| {
            partial_credentials_before_move("no se pudo preparar la papelera", deleted)
        })?;
    let (place, reserve) = trash
        .take(world, &opened, hook)
        .map_err(|why| partial_credentials_take(&why, deleted))?;
    let unit = service.remove().map_err(|e| {
        format!(
            "Los datos ya se han movido y se retiraron {deleted} credenciales seleccionadas, pero no se ha podido quitar el servicio: {e}\n{}",
            in_trash(reserve.id, &place, &world.data, &reserve.path)
        )
    })?;
    let left = reserve.discard();
    let kept_credentials = credentials
        .iter()
        .filter(|item| !matches!(&item.ownership, keyring::Ownership::Profile(_)))
        .count()
        + credentials
            .iter()
            .filter(|item| matches!(&item.ownership, keyring::Ownership::Profile(_)))
            .count()
            .saturating_sub(selected.len());
    Ok(format!(
        "{unit}{left}\nDatos movidos a la papelera: {place:?}\nCredenciales retiradas: {deleted}; credenciales conservadas o ambiguas: {kept_credentials}.\n\nPara recuperarlos y volver a usarlos con \
         omaBOT:\n  1. No arranques omaBOT todavía: crearía una carpeta vacía en el sitio de la \
         tuya. Si ya\n     ha pasado, páralo y cambia de nombre esa carpeta.\n  2. Abre la papelera \
         en tu gestor de archivos y restaura la carpeta. Volverá a\n     {0:?}\n  3. Vuelve a poner \
         el servicio, sin arrancarlo: {omabot} service install\n  4. Mira la línea «Datos» de {omabot} \
         service status. Si no dice\n     {0:?}\n     no lo arranques: usaría otra carpeta. Pon \
         esa ruta en OMABOT_DATA_DIR con\n     systemctl --user edit omabotd\n  5. Arráncalo: \
         {omabot} service enable --ahora\n\
         \nVaciar la papelera los borra para siempre. Hasta entonces siguen ocupando \
         espacio.\n\n{KEPT}",
        world.data,
        omabot = world.omabot
    ))
}

fn partial_credentials_before_move(why: &str, deleted: usize) -> String {
    if deleted == 0 {
        format!("{why}: no se ha movido nada")
    } else {
        format!(
            "{why}. Fallo parcial: ya se retiraron {deleted} credenciales; los datos siguen en su sitio y puedes repetir `omabot uninstall --purge`."
        )
    }
}

fn partial_credentials_take(why: &str, deleted: usize) -> String {
    if deleted == 0 {
        why.to_owned()
    } else {
        format!("{why}\nCredenciales retiradas antes del fallo: {deleted}.")
    }
}

fn describe_credentials(entries: &[keyring::PlannedEntry]) -> String {
    let mut out =
        String::from("Credenciales del llavero (solo metadatos; nunca se leen los valores):\n");
    if entries.is_empty() {
        out.push_str("  No se encontraron entradas del servicio de omaBOT.\n");
    }
    for (index, entry) in entries.iter().enumerate() {
        match &entry.ownership {
            keyring::Ownership::Profile(label) => {
                let _ = writeln!(
                    out,
                    "  {label}: asociada a este perfil; requiere selección individual."
                );
            }
            keyring::Ownership::Ambiguous(reason) => {
                let _ = writeln!(out, "  entrada #{}: se conserva ({reason}).", index + 1);
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "purge/tests.rs"]
mod tests;
