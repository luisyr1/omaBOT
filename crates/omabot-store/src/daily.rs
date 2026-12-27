//! Copia diaria de la base (#1650).
//!
//! Vive en `backups/diarias/`, aparte de las copias previas a una migración, que tienen su
//! propia rotación y aquí no se tocan. Cada copia se hace con otra conexión de solo lectura:
//! el daemon sigue leyendo y escribiendo mientras tanto. Se prepara en una carpeta provisional,
//! se comprueba y solo entonces se publica con un enlace, que o existe entero o no existe.
//!
//! El orden lo da un número correlativo y no la fecha, así que un reloj mal puesto puede
//! equivocar la etiqueta de una copia, pero no hacer que se borre la que no toca.

use std::collections::HashSet;
use std::fs::{File, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use rusqlite::{Connection, ErrorCode, InterruptHandle, OpenFlags};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, FlockOperation, flock, fstatvfs, linkat, statat, unlinkat,
};
use rustix::io::Errno;
use rustix::process::geteuid;

use crate::migrations::backups;
use crate::{DB_FILE, StoreError, search};

/// Días distintos que se guardan enteros.
pub const DAILY_KEPT: usize = 7;
/// Semanas anteriores de las que se guarda la última copia.
pub const WEEKLY_KEPT: usize = 4;
/// Sitio que tiene que quedar libre después de copiar.
pub const RESERVE_BYTES: u64 = 1 << 30;

const DIR: &str = "diarias";
const STAGING_PREFIX: &str = ".en-curso-";

/// Una copia diaria publicada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyCopy {
    pub seq: u64,
    /// `AAAA-MM-DD`, según el reloj de cuando se hizo.
    pub day: String,
    /// Versión del esquema.
    pub version: u32,
    pub at_ms: i64,
    pub size_bytes: u64,
}

impl DailyCopy {
    fn name(&self) -> String {
        format!("diaria-{:06}-{}-v{}.db", self.seq, self.day, self.version)
    }

    /// Solo admite un nombre que esta misma versión escribiría igual.
    fn parse(name: &str) -> Option<Self> {
        let rest = name.strip_prefix("diaria-")?.strip_suffix(".db")?;
        let (seq, rest) = rest.split_once('-')?;
        let (day, version) = rest.rsplit_once("-v")?;
        week(day)?;
        let copy = Self {
            seq: seq.parse().ok()?,
            day: day.to_owned(),
            version: version.parse().ok()?,
            at_ms: 0,
            size_bytes: 0,
        };
        (copy.name() == name).then_some(copy)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done(DailyCopy),
    /// Ya hay una de ese día.
    AlreadyDone,
    /// Otro proceso está copiando.
    Busy,
}

/// Por qué no hay copia, en palabras para la persona; el código va en `Debug`, para el registro.
/// Ninguno lleva rutas ni texto de SQLite, que podría incluir datos.
#[derive(Debug, thiserror::Error)]
pub enum DailyError {
    #[error("no hay sitio en el disco")]
    NoSpace,
    #[error("la copia salió mal al comprobarla; puede que la base de datos esté dañada")]
    Unsound,
    #[error("se ha interrumpido")]
    Cancelled,
    #[error("la carpeta de datos ha cambiado desde que arrancó omaBOT")]
    Moved,
    #[error("{}", io_text(*.0))]
    Io(io::ErrorKind),
    #[error("{}", sqlite_text(*.0))]
    Sqlite(ErrorCode),
    #[error("no se ha podido leer la base de datos")]
    Other,
}

impl DailyError {
    /// No es pasajero: apunta a que la base está dañada.
    pub fn suggests_damage(&self) -> bool {
        matches!(
            self,
            Self::Unsound | Self::Sqlite(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
        )
    }
}

fn io_text(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::PermissionDenied => {
            "la carpeta de copias no es tuya o sus permisos no son privados"
        }
        _ => "no se puede leer o escribir en la carpeta de datos",
    }
}

fn sqlite_text(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => "la base de datos parece dañada",
        // Aquí cae también una cuota agotada: SQLite no la distingue de otro fallo al escribir.
        ErrorCode::SystemIoFailure => {
            "el disco ha fallado al leer o escribir, o se ha agotado tu cuota"
        }
        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => "la base de datos estaba ocupada",
        _ => "no se ha podido copiar la base de datos",
    }
}

impl From<io::Error> for DailyError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::NoSpace,
            kind => Self::Io(kind),
        }
    }
}

impl From<Errno> for DailyError {
    fn from(error: Errno) -> Self {
        io::Error::from(error).into()
    }
}

impl From<rusqlite::Error> for DailyError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => Self::NoSpace,
            Some(ErrorCode::OperationInterrupted) => Self::Cancelled,
            Some(code) => Self::Sqlite(code),
            None => Self::Other,
        }
    }
}

impl From<StoreError> for DailyError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Sqlite(error) => error.into(),
            StoreError::Io(error) => error.into(),
            _ => Self::Other,
        }
    }
}

/// Corta una copia en marcha, para que apagar el daemon no la espere.
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelState>);

#[derive(Default)]
struct CancelState {
    stop: AtomicBool,
    running: Mutex<Option<InterruptHandle>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        if let Some(running) = &*self.running() {
            running.interrupt();
        }
    }

    fn running(&self) -> std::sync::MutexGuard<'_, Option<InterruptHandle>> {
        self.0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn watch(&self, conn: &Connection) -> Result<(), DailyError> {
        *self.running() = Some(conn.get_interrupt_handle());
        self.check()
    }

    fn check(&self) -> Result<(), DailyError> {
        if self.0.stop.load(Ordering::SeqCst) {
            return Err(DailyError::Cancelled);
        }
        Ok(())
    }
}

/// Señal de que la base no ha cambiado: fecha y tamaño del fichero y de su WAL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint([Option<(SystemTime, u64)>; 2]);

/// Se toma **antes** de copiar: lo que se escriba después la cambia.
pub fn fingerprint(root: &Path) -> io::Result<Fingerprint> {
    let read = |name: String| match root.join(name).metadata() {
        Ok(meta) => Ok(Some((meta.modified()?, meta.len()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    Ok(Fingerprint([
        read(DB_FILE.into())?,
        read(format!("{DB_FILE}-wal"))?,
    ]))
}

/// Copias diarias publicadas, de la más nueva a la más antigua. No crea nada.
pub fn list(root: &Path) -> io::Result<Vec<DailyCopy>> {
    let open = || {
        let parent = backups::open_private_dir_at(CWD, &root.join("backups"))?;
        backups::open_private_dir_at(&parent, Path::new(DIR))
    };
    match open() {
        Ok(dir) => list_in(&dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn list_in(dir: &File) -> io::Result<Vec<DailyCopy>> {
    let mut copies = Vec::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let Some(mut copy) = entry.file_name().to_str().ok().and_then(DailyCopy::parse) else {
            continue;
        };
        let stat = match statat(dir, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(error) => return Err(error.into()),
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_uid != geteuid().as_raw()
        {
            continue;
        }
        copy.at_ms = stat.st_mtime.saturating_mul(1000);
        copy.size_bytes = u64::try_from(stat.st_size).unwrap_or_default();
        copies.push(copy);
    }
    copies.sort_unstable_by_key(|copy| std::cmp::Reverse(copy.seq));
    Ok(copies)
}

/// La carpeta de datos tal como estaba al arrancar, resuelta una sola vez y con su identidad
/// (dispositivo e inodo). Las copias van siempre a esta carpeta: si el enlace de la carpeta de
/// datos se cambia después, la base que el daemon tiene abierta sigue siendo esta, y si esta
/// carpeta se sustituye por otra, no se copia nada.
#[derive(Debug, Clone)]
pub struct Pinned {
    root: PathBuf,
    id: (u64, u64),
}

impl Pinned {
    pub fn pin(data_dir: &Path) -> io::Result<Self> {
        let root = data_dir.canonicalize()?;
        let id = identity(&root)?;
        Ok(Self { root, id })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn check(&self) -> Result<(), DailyError> {
        if identity(&self.root)? != self.id {
            return Err(DailyError::Moved);
        }
        Ok(())
    }
}

fn identity(path: &Path) -> io::Result<(u64, u64)> {
    let meta = path.metadata()?;
    Ok((meta.dev(), meta.ino()))
}

/// Hace la copia de `day` (`AAAA-MM-DD`) si aún no está, la comprueba y rota las antiguas.
/// `reserve` es lo que debe quedar libre en el disco ([`RESERVE_BYTES`]).
pub fn create(
    pinned: &Pinned,
    day: &str,
    reserve: u64,
    cancel: &Cancel,
) -> Result<Outcome, DailyError> {
    if week(day).is_none() {
        return Err(DailyError::Other);
    }
    pinned.check()?;
    // La ruta ya viene resuelta: SQLite no sigue enlaces en ningún tramo, y el fichero no puede
    // ser uno.
    let root = pinned.root();
    let source = root.join(DB_FILE);
    let mut needed = source.metadata()?.len();
    match root.join(format!("{DB_FILE}-wal")).metadata() {
        Ok(wal) => needed = needed.saturating_add(wal.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let parent = backups::open_private_dir(&root.join("backups"))?;
    backups::make_private_dir(&parent, Path::new(DIR))?;
    let dir = backups::open_private_dir_at(&parent, Path::new(DIR))?;
    let path = root.join("backups").join(DIR);
    let Some(_lock) = Lock::take(&dir)? else {
        return Ok(Outcome::Busy);
    };
    remove_leftovers(&dir, &path)?;
    let copies = list_in(&dir)?;
    if copies.iter().any(|copy| copy.day == day) {
        return Ok(Outcome::AlreadyDone);
    }
    let space = fstatvfs(&dir)?;
    if space.f_bavail.saturating_mul(space.f_frsize) < needed.saturating_add(reserve) {
        return Err(DailyError::NoSpace);
    }

    let reader = Connection::open_with_flags(
        &source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    reader.busy_timeout(crate::BUSY_TIMEOUT)?;
    search::register(&reader, &search::SharedFilter::default())?;
    cancel.watch(&reader)?;
    let version: u32 = reader.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let mut copy = DailyCopy {
        seq: copies.first().map_or(0, |copy| copy.seq).saturating_add(1),
        day: day.to_owned(),
        version,
        at_ms: 0,
        size_bytes: 0,
    };
    let name = copy.name();
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(&path)?;
    let file = backups::snapshot(&reader, staging.path(), &name)?;
    let check = backups::open_copy(&file)?;
    cancel.watch(&check)?;
    if !backups::is_sound(&check, &reader, version)? {
        return Err(DailyError::Unsound);
    }
    drop(check);
    cancel.check()?;

    // Publicación atómica sin reemplazo.
    linkat(CWD, &file, &dir, name.as_str(), AtFlags::empty())?;
    dir.sync_all()?;
    let stat = statat(&dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
    copy.at_ms = stat.st_mtime.saturating_mul(1000);
    copy.size_bytes = u64::try_from(stat.st_size).unwrap_or_default();

    // Solo se retira algo cuando la nueva ya está publicada y comprobada.
    for old in expired(&list_in(&dir)?) {
        unlinkat(&dir, old.name(), AtFlags::empty())?;
    }
    dir.sync_all()?;
    Ok(Outcome::Done(copy))
}

/// Un solo proceso a la vez. Si el proceso muere, el sistema lo suelta.
struct Lock<'a>(&'a File);

impl<'a> Lock<'a> {
    fn take(dir: &'a File) -> io::Result<Option<Self>> {
        match flock(dir, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(Self(dir))),
            Err(Errno::WOULDBLOCK) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Lock<'_> {
    /// Con cerrar el fichero no basta: un proceso que se esté lanzando justo ahora lo hereda y
    /// mantendría el cerrojo hasta su `exec`.
    fn drop(&mut self) {
        let _ = flock(self.0, FlockOperation::Unlock);
    }
}

/// Carpetas provisionales de una copia que murió a medias. Con el cerrojo tomado no puede haber
/// ninguna viva.
fn remove_leftovers(dir: &File, path: &Path) -> io::Result<()> {
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if !name.starts_with(STAGING_PREFIX) {
            continue;
        }
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory
            && stat.st_uid == geteuid().as_raw()
        {
            let leftover: PathBuf = path.join(name);
            std::fs::remove_dir_all(leftover)?;
        }
    }
    Ok(())
}

/// Las que sobran de una lista de nueva a antigua: quedan las [`DAILY_KEPT`] primeras y, de las
/// demás, la más nueva de cada una de las [`WEEKLY_KEPT`] semanas siguientes.
fn expired(copies: &[DailyCopy]) -> Vec<&DailyCopy> {
    let mut weeks = HashSet::new();
    copies
        .iter()
        .skip(DAILY_KEPT)
        .filter(|copy| {
            let week = week(&copy.day);
            weeks.contains(&week) || weeks.len() == WEEKLY_KEPT || !weeks.insert(week)
        })
        .collect()
}

/// Semana (de lunes a domingo) de un día `AAAA-MM-DD`; `None` si no lo es.
fn week(day: &str) -> Option<i64> {
    let mut parts = day.split('-');
    let mut part = |len: usize| {
        let text = parts.next()?;
        (text.len() == len && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<i64>().ok())?
    };
    let (year, month, date) = (part(4)?, part(2)?, part(2)?);
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&date) {
        return None;
    }
    // Días desde 1970-01-01 (jueves) en el calendario gregoriano, con el año empezando en marzo.
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + date - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some((era * 146_097 + day_of_era - 719_468 + 3).div_euclid(7))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::process::{Command, Stdio};

    fn copy(root: &Path, day: &str) -> Result<Outcome, DailyError> {
        create(&Pinned::pin(root)?, day, 0, &Cancel::default())
    }

    fn folder(root: &Path) -> PathBuf {
        root.join("backups").join(DIR)
    }

    fn days(root: &Path) -> Vec<String> {
        list(root).unwrap().into_iter().map(|c| c.day).collect()
    }

    fn channels(file: &Path) -> i64 {
        backups::open_copy(file)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM channels", [], |r| r.get(0))
            .unwrap()
    }

    /// Día número `n` desde el lunes 2026-01-05.
    fn day(n: u32) -> String {
        let (month, date) = match 5 + n {
            d @ 1..=31 => (1, d),
            d @ 32..=59 => (2, d - 31),
            d => (3, d - 59),
        };
        format!("2026-{month:02}-{date:02}")
    }

    #[test]
    fn copies_a_live_database_privately_and_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.create_channel("uno").unwrap();
        assert_eq!(list(dir.path()).unwrap(), vec![]);
        assert!(!dir.path().join("backups").exists(), "mirar no crea nada");

        let Outcome::Done(first) = copy(dir.path(), "2026-01-05").unwrap() else {
            panic!("sin copia");
        };
        assert_eq!(
            (first.seq, first.version),
            (1, crate::latest_schema_version())
        );
        let file = folder(dir.path()).join(first.name());
        assert_eq!(channels(&file), 1, "incluye lo que solo está en el WAL");
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(folder(dir.path()).metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(file.metadata().unwrap().nlink(), 1);
        assert_eq!(fs::read_dir(folder(dir.path())).unwrap().count(), 1);

        store.create_channel("dos").unwrap();
        assert_eq!(
            copy(dir.path(), "2026-01-05").unwrap(),
            Outcome::AlreadyDone
        );
        assert!(matches!(
            copy(dir.path(), "2026-01-06").unwrap(),
            Outcome::Done(DailyCopy { seq: 2, .. })
        ));
        assert_eq!(channels(&file), 1, "la anterior no se toca");
        assert_eq!(days(dir.path()), ["2026-01-06", "2026-01-05"]);
    }

    #[test]
    fn copies_when_the_data_folder_is_behind_a_link() {
        let real = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        drop(Store::open(real.path()).unwrap());
        let link = other.path().join("datos");
        symlink(real.path(), &link).unwrap();
        assert!(matches!(
            copy(&link, "2026-01-05").unwrap(),
            Outcome::Done(_)
        ));
        assert_eq!(days(&link), ["2026-01-05"]);
        assert_eq!(days(real.path()), ["2026-01-05"]);

        // Un enlace en el sitio de la base sigue sin valer.
        let fake = tempfile::tempdir().unwrap();
        symlink(real.path().join(DB_FILE), fake.path().join(DB_FILE)).unwrap();
        assert!(copy(fake.path(), "2026-01-05").is_err());
        assert_eq!(days(fake.path()), [""; 0]);
    }

    #[test]
    fn errors_are_plain_and_damage_is_told_apart() {
        let code = |code| {
            DailyError::from(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None,
            ))
        };
        let corrupt = code(rusqlite::ffi::SQLITE_CORRUPT);
        assert!(corrupt.suggests_damage() && DailyError::Unsound.suggests_damage());
        assert!(format!("{corrupt:?}").contains("DatabaseCorrupt"));
        let passing = [
            code(rusqlite::ffi::SQLITE_IOERR),
            code(rusqlite::ffi::SQLITE_BUSY),
            DailyError::Io(io::ErrorKind::PermissionDenied),
        ];
        for error in &passing {
            assert!(!error.suggests_damage());
        }
        for error in passing.iter().chain([&corrupt]) {
            let text = error.to_string();
            assert!(!text.contains("SQLite") && !text.contains('('), "{text}");
        }
    }

    #[test]
    fn the_database_stays_writable_during_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.create_channel("antes").unwrap();
        let reader = backups::open_copy(&dir.path().join(DB_FILE)).unwrap();
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM channels;")
            .unwrap();
        store.create_channel("durante").unwrap();
        assert_eq!(store.list_channels().unwrap().len(), 2);
    }

    #[test]
    fn keeps_seven_days_and_four_weeks_without_touching_other_backups() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        copy(dir.path(), &day(0)).unwrap();
        let backups = dir.path().join("backups");
        let others = [
            backups.join("pre-migracion-3.db"),
            folder(dir.path()).join("diaria-1-2026-01-05-v1.db"),
            folder(dir.path()).join("diaria-000001-2026-01-05-v1.db.bak"),
            folder(dir.path()).join("mis-notas.txt"),
        ];
        for other in &others {
            fs::write(other, "ajeno").unwrap();
        }
        for n in 1..=48 {
            let outcome = copy(dir.path(), &day(n)).unwrap();
            assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
        }
        // El último es domingo: una semana entera y los domingos de las cuatro anteriores.
        let expected: Vec<_> = [48, 47, 46, 45, 44, 43, 42, 41, 34, 27, 20].map(day).into();
        assert_eq!(days(dir.path()), expected);
        for other in &others {
            assert_eq!(fs::read_to_string(other).unwrap(), "ajeno");
        }
    }

    #[test]
    fn a_wrong_clock_does_not_expire_the_newest_copies() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        for n in 0..7 {
            copy(dir.path(), &format!("2031-05-{:02}", n + 1)).unwrap();
        }
        copy(dir.path(), "1970-01-01").unwrap();
        copy(dir.path(), "2026-01-05").unwrap();
        // Volver a un día que ya tiene copia no hace otra.
        assert_eq!(
            copy(dir.path(), "1970-01-01").unwrap(),
            Outcome::AlreadyDone
        );
        let kept = days(dir.path());
        assert_eq!(kept[..3], ["2026-01-05", "1970-01-01", "2031-05-07"]);
    }

    #[test]
    fn without_room_it_leaves_everything_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        copy(dir.path(), "2026-01-05").unwrap();
        let pinned = Pinned::pin(dir.path()).unwrap();
        let result = create(&pinned, "2026-01-06", u64::MAX, &Cancel::default());
        assert!(matches!(result, Err(DailyError::NoSpace)));
        assert_eq!(days(dir.path()), ["2026-01-05"]);
        assert_eq!(fs::read_dir(folder(dir.path())).unwrap().count(), 1);
    }

    #[test]
    fn a_damaged_database_does_not_replace_good_copies() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        for n in 0..200 {
            store.create_channel(&format!("canal {n}")).unwrap();
        }
        copy(dir.path(), "2026-01-05").unwrap();
        drop(store);
        let path = dir.path().join(DB_FILE);
        let mut bytes = fs::read(&path).unwrap();
        let half = bytes.len() / 2;
        bytes[half..].fill(0x5a);
        fs::write(&path, bytes).unwrap();
        assert!(copy(dir.path(), "2026-01-06").is_err());
        assert_eq!(days(dir.path()), ["2026-01-05"]);
        assert_eq!(fs::read_dir(folder(dir.path())).unwrap().count(), 1);
    }

    #[test]
    fn two_processes_do_not_copy_at_once() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        copy(dir.path(), "2026-01-05").unwrap();
        // Con el cerrojo ajeno tomado tampoco se limpia: esa carpeta podría estar en uso.
        let live = folder(dir.path()).join(".en-curso-ajena");
        fs::create_dir(&live).unwrap();
        let other = File::open(folder(dir.path())).unwrap();
        flock(&other, FlockOperation::NonBlockingLockExclusive).unwrap();
        assert_eq!(copy(dir.path(), "2026-01-06").unwrap(), Outcome::Busy);
        assert!(live.exists());
        drop(other);
        assert!(matches!(
            copy(dir.path(), "2026-01-06").unwrap(),
            Outcome::Done(_)
        ));
        assert!(!live.exists());
    }

    #[test]
    fn leftovers_never_follow_a_link_and_public_folders_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("foto"), "mía").unwrap();
        drop(Store::open(dir.path()).unwrap());
        copy(dir.path(), "2026-01-05").unwrap();
        symlink(outside.path(), folder(dir.path()).join(".en-curso-x")).unwrap();
        copy(dir.path(), "2026-01-06").unwrap();
        assert!(outside.path().join("foto").exists());

        fs::set_permissions(folder(dir.path()), Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            copy(dir.path(), "2026-01-07"),
            Err(DailyError::Io(io::ErrorKind::PermissionDenied))
        ));
        assert!(list(dir.path()).is_err());
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open(dir.path()).unwrap());
        let cancel = Cancel::default();
        cancel.cancel();
        let pinned = Pinned::pin(dir.path()).unwrap();
        assert!(matches!(
            create(&pinned, "2026-01-05", 0, &cancel),
            Err(DailyError::Cancelled)
        ));
        assert_eq!(fs::read_dir(folder(dir.path())).unwrap().count(), 0);
    }

    /// Una carpeta sustituida después de arrancar no es la de la base abierta: no se copia.
    #[test]
    fn a_folder_replaced_after_start_is_not_copied() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("datos");
        fs::create_dir(&root).unwrap();
        drop(Store::open(&root).unwrap());
        let pinned = Pinned::pin(&root).unwrap();
        fs::rename(&root, base.path().join("vieja")).unwrap();
        fs::create_dir(&root).unwrap();
        drop(Store::open(&root).unwrap());
        assert!(matches!(
            create(&pinned, "2026-01-05", 0, &Cancel::default()),
            Err(DailyError::Moved)
        ));
        assert!(days(&root).is_empty());
    }

    #[test]
    fn the_fingerprint_changes_only_with_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let before = fingerprint(dir.path()).unwrap();
        store.list_channels().unwrap();
        copy(dir.path(), "2026-01-05").unwrap();
        assert_eq!(fingerprint(dir.path()).unwrap(), before);
        store.create_channel("uno").unwrap();
        assert_ne!(fingerprint(dir.path()).unwrap(), before);
    }

    #[test]
    fn names_round_trip_and_weeks_start_on_monday() {
        assert!(DailyCopy::parse("diaria-000012-2026-12-22-v60.db").is_some());
        for bad in [
            "diaria-12-2026-12-22-v60.db",
            "diaria-000012-2026-13-22-v60.db",
            "diaria-000012-2026-12-22-v060.db",
            "diaria-000012-2026-12-v60.db",
            "pre-migracion-60.db",
        ] {
            assert!(DailyCopy::parse(bad).is_none(), "{bad}");
        }
        let week = |day| week(day).unwrap();
        assert_eq!(week("1970-01-04"), 0);
        assert_eq!(week("1970-01-05"), 1);
        assert_eq!(week("2026-12-21"), week("2026-12-27"));
        assert_eq!(week("2026-12-28"), week("2027-01-03"));
        assert_ne!(week("2026-12-27"), week("2026-12-28"));
    }

    const CHILD: &str = "OMABOT_TEST_DAILY_CHILD";

    fn child(test: &str, dir: &Path, setup: &str) -> Command {
        let mut command = Command::new("sh");
        command
            .args(["-c", &format!(r#"{setup} exec "$@""#), "sh"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", &format!("daily::tests::{test}")])
            .env(CHILD, dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// Base de unos megabytes, para que la copia dure.
    fn bulky(dir: &Path) {
        let store = Store::open(dir).unwrap();
        store
            .conn
            .execute_batch(
                "CREATE TABLE relleno (x BLOB);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4000)
                 INSERT INTO relleno SELECT randomblob(3000) FROM n;",
            )
            .unwrap();
    }

    #[test]
    fn a_kill_in_the_middle_leaves_only_whole_copies() {
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = Path::new(&dir);
            loop {
                let seq = list(dir).unwrap().first().map_or(0, |copy| copy.seq);
                copy(dir, &format!("{:04}-01-01", 1000 + seq % 9000)).unwrap();
            }
        }
        let dir = tempfile::tempdir().unwrap();
        bulky(dir.path());
        let staging = || {
            fs::read_dir(folder(dir.path())).is_ok_and(|mut entries| {
                entries.any(|e| {
                    let name = e.unwrap().file_name();
                    name.to_str().unwrap().starts_with(STAGING_PREFIX)
                })
            })
        };
        let mut interrupted = 0;
        for _ in 0..40 {
            let mut process = child(
                "a_kill_in_the_middle_leaves_only_whole_copies",
                dir.path(),
                "",
            )
            .spawn()
            .unwrap();
            // El resto de la vuelta anterior sigue ahí hasta que el hijo lo limpia.
            std::thread::sleep(std::time::Duration::from_millis(50));
            while !staging() && process.try_wait().unwrap().is_none() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            process.kill().unwrap();
            process.wait().unwrap();
            interrupted += usize::from(staging());
            for found in list(dir.path()).unwrap() {
                let file = backups::open_copy(&folder(dir.path()).join(found.name())).unwrap();
                let ok: String = file
                    .pragma_query_value(None, "integrity_check", |r| r.get(0))
                    .unwrap();
                assert_eq!(ok, "ok");
            }
            if interrupted == 4 {
                break;
            }
        }
        assert!(interrupted > 0, "ninguna muerte ha caído a mitad de copia");
        assert!(matches!(
            copy(dir.path(), "2026-01-05").unwrap(),
            Outcome::Done(_)
        ));
        let left = fs::read_dir(folder(dir.path())).unwrap().count();
        assert_eq!(left, list(dir.path()).unwrap().len(), "sin restos");
        assert!(Store::open(dir.path()).is_ok());
    }

    /// El límite de tamaño de fichero hace fallar la escritura a mitad, como un disco lleno.
    #[test]
    fn running_out_of_disk_halfway_leaves_nothing() {
        if let Some(dir) = std::env::var_os(CHILD) {
            assert!(copy(Path::new(&dir), "2026-01-06").is_err());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        bulky(dir.path());
        copy(dir.path(), "2026-01-05").unwrap();
        let status = child(
            "running_out_of_disk_halfway_leaves_nothing",
            dir.path(),
            "trap '' XFSZ; ulimit -f 2000;",
        )
        .status()
        .unwrap();
        assert!(status.success());
        assert_eq!(days(dir.path()), ["2026-01-05"]);
        assert_eq!(fs::read_dir(folder(dir.path())).unwrap().count(), 1);
        assert!(matches!(
            copy(dir.path(), "2026-01-06").unwrap(),
            Outcome::Done(_)
        ));
    }

    #[test]
    fn the_wal_shrinks_back_after_a_long_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .conn
            .execute_batch("CREATE TABLE relleno (x BLOB);")
            .unwrap();
        let reader = backups::open_copy(&dir.path().join(DB_FILE)).unwrap();
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM relleno;")
            .unwrap();
        for _ in 0..30 {
            store
                .conn
                .execute("INSERT INTO relleno VALUES (randomblob(1048576))", [])
                .unwrap();
        }
        let wal = dir.path().join(format!("{DB_FILE}-wal"));
        let limit = u64::try_from(crate::WAL_LIMIT_BYTES).unwrap();
        assert!(wal.metadata().unwrap().len() > limit);
        reader.execute_batch("COMMIT").unwrap();
        for n in 0..3 {
            store.create_channel(&format!("canal {n}")).unwrap();
        }
        assert!(wal.metadata().unwrap().len() <= limit);
    }
}
