//! Lectura anclada de la carpeta elegida, solo con la biblioteca estándar.
//!
//! La raíz la elige la persona y puede ser un enlace suyo. A partir de ahí se baja de un nombre en
//! uno desde el descriptor abierto (`/proc/self/fd/N/nombre`), sin seguir enlaces, sin cambiar de
//! disco y sin aceptar enlaces físicos ni nada que no sea un fichero normal. Nunca se abre para
//! escribir.

use std::cell::Cell;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Nombres que se llegan a mirar de un agente entero.
const MAX_ENTRIES: usize = 20_000;

/// Por qué no se ha leído algo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Skip {
    Missing,
    /// Enlace, dispositivo, tubería, otro disco o un fichero con más de un nombre.
    Odd,
    TooBig,
    NotText,
    Denied,
}

impl From<io::Error> for Skip {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => Skip::Missing,
            io::ErrorKind::PermissionDenied => Skip::Denied,
            _ => Skip::Odd,
        }
    }
}

/// Lo que se puede leer todavía. Cuenta también lo que se lee y se descarta.
#[derive(Clone)]
pub(super) struct Allowance {
    cancel: Arc<AtomicBool>,
    bytes: Rc<Cell<usize>>,
    entries: Rc<Cell<usize>>,
}

impl Allowance {
    pub(super) fn new(cancel: Arc<AtomicBool>, bytes: usize) -> Self {
        Self {
            cancel,
            bytes: Rc::new(Cell::new(bytes)),
            entries: Rc::new(Cell::new(MAX_ENTRIES)),
        }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn take(&self, bytes: usize) -> Result<(), Skip> {
        let left = self.bytes.get();
        if self.cancelled() || bytes > left {
            return Err(Skip::TooBig);
        }
        self.bytes.set(left - bytes);
        Ok(())
    }
}

fn read_limited(mut source: File, allowance: &Allowance, max: usize) -> Result<Vec<u8>, Skip> {
    let left = allowance.bytes.get();
    if allowance.cancelled() || left == 0 {
        return Err(Skip::TooBig);
    }
    let limit = left.min(max.saturating_add(1));
    let mut bytes = Vec::new();
    let result = (&mut source).take(limit as u64).read_to_end(&mut bytes);
    allowance.take(bytes.len())?;
    result.map_err(Skip::from)?;
    if bytes.len() > max
        || (bytes.len() == limit && limit <= max && source.metadata()?.len() != bytes.len() as u64)
    {
        return Err(Skip::TooBig);
    }
    Ok(bytes)
}

pub(super) struct Dir {
    handle: File,
    device: u64,
    allowance: Allowance,
}

pub(super) struct Entry {
    pub(super) name: String,
    pub(super) is_dir: bool,
    pub(super) is_link: bool,
}

fn open(path: &Path, flags: i32) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
}

impl Dir {
    pub(super) fn identity(&self) -> Result<(u64, u64), Skip> {
        let metadata = self.handle.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    pub(super) fn root(path: &Path, allowance: Allowance) -> Result<Self, Skip> {
        let handle = open(&path.canonicalize()?, libc::O_DIRECTORY)?;
        let device = handle.metadata()?.dev();
        Ok(Self {
            handle,
            device,
            allowance,
        })
    }

    /// La misma carpeta con su propio cupo.
    pub(super) fn with(mut self, allowance: Allowance) -> Self {
        self.allowance = allowance;
        self
    }

    pub(super) fn cancelled(&self) -> bool {
        self.allowance.cancelled()
    }

    /// Había más nombres de los que se miran: puede faltar algo.
    pub(super) fn crowded(&self) -> bool {
        self.allowance.entries.get() == 0
    }

    fn at(&self, name: &str) -> Result<PathBuf, Skip> {
        if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\0']) {
            return Err(Skip::Odd);
        }
        Ok(self.base().join(name))
    }

    fn base(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.handle.as_raw_fd()))
    }

    pub(super) fn dir(&self, name: &str) -> Result<Dir, Skip> {
        let path = self.at(name)?;
        if !std::fs::symlink_metadata(&path)?.is_dir() {
            return Err(Skip::Odd);
        }
        let handle = open(&path, libc::O_DIRECTORY)?;
        if handle.metadata()?.dev() != self.device {
            return Err(Skip::Odd);
        }
        Ok(Dir {
            handle,
            device: self.device,
            allowance: self.allowance.clone(),
        })
    }

    /// Baja por una ruta relativa ya comprobada, de carpeta en carpeta.
    pub(super) fn walk(&self, relative: &str) -> Result<Dir, Skip> {
        let mut parts = relative.split('/');
        let mut at = self.dir(parts.next().unwrap_or_default())?;
        for part in parts {
            at = at.dir(part)?;
        }
        Ok(at)
    }

    pub(super) fn text(&self, name: &str, max: usize) -> Result<String, Skip> {
        let path = self.at(name)?;
        // Antes de abrir: un dispositivo o una tubería no se tocan.
        if !std::fs::symlink_metadata(&path)?.is_file() {
            return Err(Skip::Odd);
        }
        let file = open(&path, 0)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 || meta.dev() != self.device {
            return Err(Skip::Odd);
        }
        if meta.len() > max as u64 {
            return Err(Skip::TooBig);
        }
        let bytes = read_limited(file, &self.allowance, max)?;
        decode(&bytes).ok_or(Skip::NotText)
    }

    /// Nombres de la carpeta, en orden. Los que no son texto normal no salen.
    pub(super) fn entries(&self) -> Vec<Entry> {
        let Ok(list) = std::fs::read_dir(self.base()) else {
            return Vec::new();
        };
        let left = &self.allowance.entries;
        let mut out: Vec<Entry> = list
            .take_while(|_| {
                let more = left.get() > 0 && !self.cancelled();
                left.set(left.get().saturating_sub(1));
                more
            })
            .flatten()
            .filter_map(|e| {
                let kind = e.file_type().ok()?;
                Some(Entry {
                    name: e.file_name().into_string().ok()?,
                    is_dir: kind.is_dir(),
                    is_link: kind.is_symlink(),
                })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub(super) fn has_dir(&self, name: &str) -> bool {
        self.at(name)
            .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()))
    }

    pub(super) fn has_file(&self, name: &str) -> bool {
        self.at(name)
            .is_ok_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
    }
}

/// UTF-8, UTF-16 con marca o la codificación antigua de Europa occidental. `None` si es binario.
fn decode(bytes: &[u8]) -> Option<String> {
    let wide = |pair: fn([u8; 2]) -> u16| {
        let (pairs, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return None;
        }
        let units: Vec<u16> = pairs.iter().map(|c| pair(*c)).collect();
        String::from_utf16(&units).ok()
    };
    let text = match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes)?,
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes)?,
        _ if bytes.contains(&0) => return None,
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            // En Latin-1 estos bytes no son letras: es otra cosa.
            Err(_) if bytes.iter().any(|b| (0x80..0xa0).contains(b)) => return None,
            Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
        },
    };
    Some(text)
}

/// Solo después de comprobar el original completo.
pub(super) fn normalize(text: &str) -> String {
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn plenty() -> Allowance {
        Allowance::new(Arc::default(), 1 << 20)
    }

    /// Quien cambie un nombre por un enlace entre la comprobación y la apertura no gana nada.
    #[test]
    fn opening_never_follows_a_link_by_itself() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("secreto"), "x").unwrap();
        std::fs::create_dir(tmp.path().join("carpeta")).unwrap();
        symlink(tmp.path().join("secreto"), tmp.path().join("a")).unwrap();
        symlink(tmp.path().join("carpeta"), tmp.path().join("b")).unwrap();
        assert!(open(&tmp.path().join("a"), 0).is_err());
        assert!(open(&tmp.path().join("b"), libc::O_DIRECTORY).is_err());
        assert!(open(&tmp.path().join("secreto"), 0).is_ok());
        assert!(open(&tmp.path().join("carpeta"), libc::O_DIRECTORY).is_ok());
    }

    #[test]
    fn the_allowance_counts_what_is_thrown_away_and_can_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("foto"), [0u8; 60]).unwrap();
        std::fs::write(tmp.path().join("nota"), "x".repeat(60)).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let root = |bytes| Dir::root(tmp.path(), Allowance::new(cancel.clone(), bytes)).unwrap();
        let dir = root(100);
        assert_eq!(dir.text("foto", 100).unwrap_err(), Skip::NotText);
        assert_eq!(dir.text("nota", 100).unwrap_err(), Skip::TooBig);
        let dir = root(1000);
        assert_eq!(dir.entries().len(), 2);
        cancel.store(true, Ordering::Relaxed);
        assert!(dir.entries().is_empty() && dir.text("nota", 100).is_err());
    }

    #[test]
    fn growing_input_is_limited_and_charged_by_bytes_actually_read() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("note");
        std::fs::write(&path, b"12").unwrap();
        let file = File::open(&path).unwrap();
        assert_eq!(file.metadata().unwrap().len(), 2);
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"345678")
            .unwrap();
        let allowance = Allowance::new(Arc::default(), 5);
        assert_eq!(
            read_limited(file, &allowance, 10).unwrap_err(),
            Skip::TooBig
        );
        assert_eq!(allowance.bytes.get(), 0);
    }

    #[test]
    fn a_file_filling_the_remaining_allowance_is_not_truncated() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("note");
        std::fs::write(&path, b"12345").unwrap();
        let allowance = Allowance::new(Arc::default(), 5);
        assert_eq!(
            read_limited(File::open(path).unwrap(), &allowance, 10).unwrap(),
            b"12345"
        );
        assert_eq!(allowance.bytes.get(), 0);
    }

    #[test]
    fn reads_only_plain_files_below_the_chosen_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("agente");
        std::fs::create_dir_all(root.join("dentro")).unwrap();
        std::fs::write(tmp.path().join("secreto"), "fuera").unwrap();
        std::fs::write(root.join("bien.md"), "hola").unwrap();
        symlink(tmp.path().join("secreto"), root.join("enlace.md")).unwrap();
        symlink(tmp.path(), root.join("carpeta")).unwrap();
        std::fs::hard_link(tmp.path().join("secreto"), root.join("fisico.md")).unwrap();
        std::fs::write(root.join("grande.md"), "x".repeat(101)).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(root.join("tubo.md"))
                .status()
                .unwrap()
                .success()
        );
        let dir = Dir::root(&root, plenty()).unwrap();
        assert_eq!(dir.text("bien.md", 100).unwrap(), "hola");
        for (name, why) in [
            ("enlace.md", Skip::Odd),
            ("fisico.md", Skip::Odd),
            ("tubo.md", Skip::Odd),
            ("../secreto", Skip::Odd),
            ("..", Skip::Odd),
            ("dentro", Skip::Odd),
            ("grande.md", Skip::TooBig),
            ("nada.md", Skip::Missing),
        ] {
            assert_eq!(dir.text(name, 100).unwrap_err(), why, "{name}");
        }
        assert!(dir.dir("carpeta").is_err() && dir.walk("dentro/../..").is_err());
        // La raíz sí puede ser un enlace de la persona.
        symlink(&root, tmp.path().join("atajo")).unwrap();
        let dir = Dir::root(&tmp.path().join("atajo"), plenty()).unwrap();
        assert_eq!(dir.text("bien.md", 100).unwrap(), "hola");
    }

    #[test]
    fn decodes_usual_encodings_and_refuses_binaries() {
        assert_eq!(
            normalize(&decode(b"\xef\xbb\xbfma\xc3\xb1ana\r\nya").unwrap()),
            "mañana\nya"
        );
        assert_eq!(decode(b"ma\xf1ana").unwrap(), "mañana");
        assert_eq!(decode(b"\xff\xfeh\0i\0").unwrap(), "hi");
        assert_eq!(normalize(&decode(b"a\x1b[31mb\x07").unwrap()), "a[31mb");
        assert!(decode(b"\x7fELF\x02\0\0").is_none());
        assert!(decode(b"\x89PNG\x9a").is_none());
        assert!(decode(b"\xff\xfea\0b").is_none());
        assert_eq!(decode(b"a\r\nb\x07").unwrap(), "a\r\nb\x07");
    }
}
