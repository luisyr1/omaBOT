//! Publicación de identidad anclada a descriptores, sin adoptar carpetas ajenas.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use rustix::{
    fd::OwnedFd,
    fs::{
        AtFlags, CWD, FileType, Mode, OFlags, RenameFlags, ResolveFlags, fstat, fsync, mkdirat,
        openat, openat2, renameat_with, unlinkat,
    },
    io::Errno,
};
use uuid::Uuid;

const DIR: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY);
const PRIVATE: Mode = Mode::from_bits_truncate(0o700);
const MARKER: &str = ".omabot-initial-team";

fn below(parent: &OwnedFd, name: &str, flags: OFlags) -> rustix::io::Result<OwnedFd> {
    openat2(
        parent,
        name,
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )
}

pub(super) fn openat2_supported() -> bool {
    openat2(
        CWD,
        ".",
        DIR | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .and_then(|dir| below(&dir, ".", DIR))
    .is_ok()
}

fn trusted_dir(dir: &OwnedFd) -> io::Result<()> {
    let stat = fstat(dir)?;
    if stat.st_uid != rustix::process::geteuid().as_raw() || stat.st_mode & 0o022 != 0 {
        return Err(io::Error::other("directorio de identidad no acreditado"));
    }
    Ok(())
}

fn proof_for(dir: &OwnedFd, marker: &str) -> io::Result<String> {
    let stat = fstat(dir)?;
    // El dispositivo puede renumerarse tras reiniciar. El inodo y la marca
    // del alta bastan para no adoptar una carpeta distinta en el mismo volumen.
    Ok(format!("{marker}:{}", stat.st_ino))
}

fn file(dir: &OwnedFd, name: &str) -> io::Result<Option<File>> {
    let fd = match below(dir, name, OFlags::RDONLY | OFlags::NONBLOCK) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let stat = fstat(&fd)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != rustix::process::geteuid().as_raw()
        || stat.st_mode & 0o022 != 0
        || stat.st_nlink != 1
    {
        return Err(io::Error::other("fichero de identidad no acreditado"));
    }
    Ok(Some(fd.into()))
}

fn publish_file(dir: &OwnedFd, name: &str, content: &str) -> io::Result<()> {
    if file(dir, name)?.is_some() {
        return Ok(());
    }
    let temp = format!(".identity-{}", Uuid::now_v7());
    let mut output = File::from(openat(
        dir,
        temp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )?);
    let result = (|| {
        output.write_all(content.as_bytes())?;
        output.sync_all()?;
        match renameat_with(dir, temp.as_str(), dir, name, RenameFlags::NOREPLACE) {
            Ok(()) => Ok(()),
            Err(Errno::EXIST) if file(dir, name)?.is_some() => Ok(()),
            Err(e) => Err(e.into()),
        }
    })();
    let _ = unlinkat(dir, temp.as_str(), AtFlags::empty());
    result
}

fn bots_dir(root: &Path) -> io::Result<OwnedFd> {
    let root = openat2(
        CWD,
        root,
        DIR | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    trusted_dir(&root)?;
    match mkdirat(&root, "bots", PRIVATE) {
        Ok(()) => fsync(&root)?,
        Err(Errno::EXIST) => {}
        Err(e) => return Err(e.into()),
    }
    let bots = below(&root, "bots", DIR)?;
    trusted_dir(&bots)?;
    Ok(bots)
}

pub(super) fn materialize(
    dir: &Path,
    marker: &str,
    files: [(&str, &str); 2],
) -> io::Result<[String; 2]> {
    let root = dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("falta la raíz de la identidad"))?;
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("falta el nombre de la identidad"))?;
    let bots = bots_dir(root)?;
    let bot = match below(&bots, name, DIR) {
        Ok(bot) => bot,
        Err(Errno::NOENT) => {
            // Un corte antes de publicar puede dejar un temporal, pero nunca
            // una carpeta final sin acreditar. El reintento usa otro temporal.
            let stage = format!(".initial-team-{}", Uuid::now_v7());
            mkdirat(&bots, stage.as_str(), PRIVATE)?;
            let staged = below(&bots, &stage, DIR)?;
            let published = (|| {
                trusted_dir(&staged)?;
                publish_file(&staged, MARKER, &proof_for(&staged, marker)?)?;
                fsync(&staged)?;
                renameat_with(&bots, stage.as_str(), &bots, name, RenameFlags::NOREPLACE)?;
                Ok::<_, io::Error>(())
            })();
            if published.is_err() {
                let _ = unlinkat(&staged, MARKER, AtFlags::empty());
                let _ = unlinkat(&bots, stage.as_str(), AtFlags::REMOVEDIR);
            }
            published?;
            staged
        }
        Err(e) => return Err(e.into()),
    };
    trusted_dir(&bot)?;
    let expected = proof_for(&bot, marker)?;
    let mut proof = Vec::new();
    if let Some(proof_file) = file(&bot, MARKER)? {
        proof_file
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut proof)?;
    }
    if proof != expected.as_bytes() {
        return Err(io::Error::other("carpeta de identidad sin marca de alta"));
    }
    let mut snapshot = [String::new(), String::new()];
    for ((name, content), text) in files.into_iter().zip(&mut snapshot) {
        publish_file(&bot, name, content)?;
        let limit = omabot_proto::identity_file_limit(name)
            .ok_or_else(|| io::Error::other("nombre de fichero de identidad no admitido"))?;
        file(&bot, name)?
            .ok_or_else(|| io::Error::other("falta un fichero de identidad publicado"))?
            .take(limit as u64 + 1)
            .read_to_string(text)?;
        if text.len() > limit {
            return Err(io::Error::other("fichero de identidad demasiado grande"));
        }
        *text = text.trim().to_owned();
    }
    fsync(&bot)?;
    fsync(&bots)?;
    let actual = fstat(below(&bots_dir(root)?, name, DIR)?)?;
    let repaired = fstat(&bot)?;
    if (actual.st_dev, actual.st_ino) != (repaired.st_dev, repaired.st_ino) {
        return Err(io::Error::other("la carpeta de identidad ha cambiado"));
    }
    Ok(snapshot)
}
