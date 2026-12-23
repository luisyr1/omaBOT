use std::fs::{File, OpenOptions, Permissions};
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, fstat, linkat, mkdirat, openat, statat, unlinkat,
};
use rustix::io::Errno;
use rustix::process::geteuid;

pub(super) fn backup_name(version: u32) -> String {
    format!("pre-migracion-{version}.db")
}

pub(crate) fn open_private_dir(path: &Path) -> io::Result<File> {
    make_private_dir(CWD, path)?;
    open_private_dir_at(CWD, path)
}

pub(crate) fn make_private_dir(parent: impl AsFd, path: &Path) -> io::Result<()> {
    match mkdirat(parent, path, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(Errno::EXIST) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

pub(crate) fn open_private_dir_at(parent: impl AsFd, path: &Path) -> io::Result<File> {
    let dir = openat(
        parent,
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )?;
    let stat = fstat(&dir)?;
    if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o777 != 0o700 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir.into())
}

// Conservar tres instantáneas y reservar un hueco para publicar antes de rotar.
const SLOTS: [&str; 4] = ["", "reintento-1", "reintento-2", "reintento-3"];

pub(super) fn create(conn: &Connection, root: &Path, current: u32) -> crate::Result<()> {
    // Con la ruta real: al comprobar una copia, SQLite rechaza enlaces en cualquier tramo.
    let path = root.canonicalize()?.join("backups");
    let dir = open_private_dir(&path)?;
    let name = backup_name(current);
    let mut slots = SLOTS
        .iter()
        .map(|slot| {
            if slot.is_empty() {
                return dir.try_clone().map(Some);
            }
            match open_private_dir_at(&dir, Path::new(slot)) {
                Ok(slot) => Ok(Some(slot)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err),
            }
        })
        .collect::<io::Result<Vec<_>>>()?;

    // Una copia válida no demuestra que incluya las escrituras posteriores.
    // El temporal privado protege también cualquier auxiliar de SQLite.
    let staging = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(&path)?;
    let copy = snapshot(conn, staging.path(), &name)?;

    let slot = match vacant_slot(conn, &slots, &path, &name, current)? {
        Some(slot) => slot,
        None => {
            // Una interrupción tras publicar y antes de rotar puede dejar cuatro.
            rotate(&slots, current, None)?;
            vacant_slot(conn, &slots, &path, &name, current)?
                .ok_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists))?
        }
    };
    if slots[slot].is_none() {
        let relative = Path::new(SLOTS[slot]);
        make_private_dir(&dir, relative)?;
        slots[slot] = Some(open_private_dir_at(&dir, relative)?);
    }
    let target = slots[slot]
        .as_ref()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    // Publicación atómica sin reemplazo.
    linkat(CWD, &copy, target, name.as_str(), AtFlags::empty()).map_err(io::Error::from)?;
    target.sync_all()?;
    dir.sync_all()?;
    rotate(&slots, current, Some(slot))?;
    Ok(())
}

/// Copia consistente y privada de `conn` en `dir`, ya en el disco. No comprueba el resultado.
pub(crate) fn snapshot(conn: &Connection, dir: &Path, name: &str) -> crate::Result<PathBuf> {
    let copy = dir.join(name);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&copy)?;
    file.set_permissions(Permissions::from_mode(0o600))?;
    let destination = copy
        .to_str()
        .ok_or_else(|| rusqlite::Error::InvalidPath(copy.clone()))?;
    conn.execute("VACUUM INTO ?1", [destination])?;
    file.sync_all()?;
    Ok(copy)
}

/// Abre una copia sin escribir en ella ni seguir enlaces.
pub(crate) fn open_copy(file: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
}

/// La copia está entera y tiene la versión y el esquema de su origen.
pub(crate) fn is_sound(
    copy: &Connection,
    source: &Connection,
    current: u32,
) -> rusqlite::Result<bool> {
    let version: u32 = copy.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let integrity: String = copy.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
    Ok(version == current && integrity == "ok" && schema(copy)? == schema(source)?)
}

fn vacant_slot(
    source: &Connection,
    slots: &[Option<File>],
    path: &Path,
    name: &str,
    current: u32,
) -> crate::Result<Option<usize>> {
    for (index, slot) in slots.iter().enumerate() {
        let Some(slot) = slot else {
            return Ok(Some(index));
        };
        if !check_existing(source, slot, &path.join(SLOTS[index]), name, current)? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn check_existing(
    source: &Connection,
    dir: &File,
    path: &Path,
    name: &str,
    current: u32,
) -> crate::Result<bool> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let flags = AtFlags::SYMLINK_NOFOLLOW;
    let stat = match statat(dir, name, flags) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(false),
        Err(err) => return Err(io::Error::from(err).into()),
    };
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != geteuid().as_raw()
        || stat.st_mode & 0o777 != 0o600
    {
        return Err(invalid().into());
    }
    let file = path.join(name);
    let same_file = || -> io::Result<bool> {
        let resolved = statat(CWD, &file, flags)?;
        Ok((resolved.st_dev, resolved.st_ino) == (stat.st_dev, stat.st_ino))
    };
    if !same_file()? {
        return Err(invalid().into());
    }
    let copy = open_copy(&file)?;
    if !is_sound(&copy, source, current)? || !same_file()? {
        return Err(invalid().into());
    }
    Ok(true)
}

fn schema(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT GLOB 'sqlite_*' ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect()
}

fn rotate(slots: &[Option<File>], current: u32, published: Option<usize>) -> io::Result<()> {
    let mut backups = Vec::new();
    for (slot, dir) in slots.iter().enumerate() {
        let Some(dir) = dir else { continue };
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let Some(version) = name
                .strip_prefix("pre-migracion-")
                .and_then(|name| name.strip_suffix(".db"))
                .and_then(|version| version.parse::<u32>().ok())
            else {
                continue;
            };
            if name == backup_name(version)
                && let Some(stat) = regular_stat(dir, name)?
            {
                backups.push((
                    version == current && published == Some(slot),
                    version == current,
                    version,
                    stat.st_mtime,
                    stat.st_mtime_nsec,
                    slot,
                    name.to_owned(),
                ));
            }
        }
    }
    backups.sort_unstable_by(|a, b| b.cmp(a));
    for (_, _, _, _, _, slot, name) in backups.into_iter().skip(3) {
        if let Some(dir) = &slots[slot]
            && regular_stat(dir, &name)?.is_some()
        {
            unlinkat(dir, name.as_str(), AtFlags::empty())?;
            dir.sync_all()?;
        }
    }
    Ok(())
}

fn regular_stat(dir: &File, name: &str) -> io::Result<Option<rustix::fs::Stat>> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
            Ok(Some(stat))
        }
        Ok(_) | Err(Errno::NOENT) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    #[test]
    fn backups_are_private_even_with_permissive_umask() {
        // Cambiar la umask en un hijo evita tocar la de las pruebas paralelas.
        const CHILD: &str = "OMABOT_TEST_BACKUP_UMASK_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = Command::new("sh")
                .args(["-c", r#"umask 000; exec "$@""#, "sh"])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "migrations::backups::tests::backups_are_private_even_with_permissive_umask",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}"
            );
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let source = Connection::open_in_memory().unwrap();
        create(&source, root.path(), 0).unwrap();
        let path = root.path().join("backups");
        let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(path.clone()), 0o700);
        assert_eq!(mode(path.join(backup_name(0))), 0o600);
    }

    #[test]
    fn rejects_public_and_symlinked_backup_directories() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = root.path().join("backups");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            open_private_dir(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::remove_dir(&path).unwrap();
        symlink(outside.path(), &path).unwrap();
        assert!(open_private_dir(&path).is_err());
    }

    #[test]
    fn repeated_retries_share_the_three_copy_limit() {
        let root = tempfile::tempdir().unwrap();
        let source = Connection::open_in_memory().unwrap();
        source
            .execute_batch("CREATE TABLE sample (value);")
            .unwrap();
        for value in 1..=5 {
            source
                .execute("INSERT INTO sample VALUES (?1)", [value])
                .unwrap();
            create(&source, root.path(), 0).unwrap();
            let copies: Vec<_> = SLOTS
                .iter()
                .map(|slot| root.path().join("backups").join(slot).join(backup_name(0)))
                .filter(|path| path.is_file())
                .map(|path| {
                    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                        .unwrap()
                        .query_row("SELECT max(value) FROM sample", [], |row| {
                            row.get::<_, i64>(0)
                        })
                        .unwrap()
                })
                .collect();
            assert_eq!(copies.len(), value.min(3) as usize);
            assert!(copies.contains(&value));
        }
    }

    #[test]
    fn a_retry_works_when_the_data_folder_is_behind_a_link() {
        let real = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let link = other.path().join("datos");
        symlink(real.path(), &link).unwrap();
        let source = Connection::open_in_memory().unwrap();
        create(&source, &link, 0).unwrap();
        create(&source, &link, 0).unwrap();
        assert!(
            real.path()
                .join("backups/reintento-1")
                .join(backup_name(0))
                .exists()
        );
    }

    #[test]
    fn rotation_stays_in_the_open_directory_if_its_path_is_replaced() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let path = root.path().join("backups");
        let dir = open_private_dir(&path).unwrap();
        for version in 1..=4 {
            fs::write(path.join(backup_name(version)), "").unwrap();
            fs::write(outside.path().join(backup_name(version)), "").unwrap();
        }
        let moved = root.path().join("moved");
        fs::rename(&path, &moved).unwrap();
        symlink(outside.path(), &path).unwrap();

        rotate(&[Some(dir)], 4, Some(0)).unwrap();
        assert!(!moved.join(backup_name(1)).exists());
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 3);
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 4);
    }
}
