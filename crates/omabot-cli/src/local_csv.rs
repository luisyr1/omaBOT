//! Lectura con límites de un CSV local y neutralización de texto para la terminal.
//!
//! Lo comparten las órdenes que analizan un archivo sin daemon ni red.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

use crate::Res;

const MAX_MIB: u64 = 5;
pub(super) const MAX_BYTES: u64 = MAX_MIB * 1024 * 1024;

/// Por qué no se ha podido leer el archivo, sin nombrarlo: cada orden decide si lo enseña.
#[derive(Debug)]
pub(super) enum ReadError {
    NotFound,
    PermissionDenied,
    Io(std::io::Error),
    NotAFile,
    TooLarge,
    NotUtf8,
}

impl ReadError {
    /// Mensaje en español; `name` es como se nombra el archivo, ya neutralizado.
    pub(super) fn describe(&self, name: &str) -> String {
        match self {
            Self::NotFound => format!("no existe el archivo {name}"),
            Self::PermissionDenied => format!("no tienes permiso para leer {name}"),
            Self::Io(e) => format!("no se pudo leer {name}: {e}"),
            Self::NotAFile => format!("{name} no es un archivo normal"),
            Self::TooLarge => format!("{name} supera el límite de {MAX_MIB} MiB"),
            Self::NotUtf8 => format!("{name} no está en UTF-8; guárdalo con esa codificación"),
        }
    }
}

/// Lee el archivo y nombra la ruta en los errores.
pub(super) fn read_csv(path: &Path) -> Res<String> {
    read_csv_quiet(path).map_err(|e| e.describe(&shown(path)))
}

pub(super) fn read_csv_quiet(path: &Path) -> Result<String, ReadError> {
    let failed = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => ReadError::NotFound,
        ErrorKind::PermissionDenied => ReadError::PermissionDenied,
        _ => ReadError::Io(e),
    };
    // Antes de abrir: una tubería con nombre bloquearía la apertura.
    if !fs::metadata(path).map_err(failed)?.is_file() {
        return Err(ReadError::NotAFile);
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(failed)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ReadError::TooLarge);
    }
    String::from_utf8(bytes).map_err(|_| ReadError::NotUtf8)
}

pub(super) fn shown(path: &Path) -> String {
    format!("«{}»", plain(&path.to_string_lossy()))
}

/// Controles de terminal y caracteres invisibles que cambian el orden o el aspecto del texto.
/// Se conservan los de unión (U+200C y U+200D): los usan emojis y algunas escrituras.
pub(super) fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}'
                | '\u{200b}'
                | '\u{200e}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// Texto en una sola línea y sin secuencias de terminal.
pub(super) fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            c if unsafe_char(c) => '\u{fffd}',
            c => c,
        })
        .collect()
}
