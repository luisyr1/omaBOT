//! Adjuntos de los mensajes: tipos del protocolo, límites, saneado de nombres y detección
//! de tipo MIME.
//!
//! Los ficheros viven en el directorio de datos del daemon
//! (`<data>/attachments/<id>/<nombre saneado>`); los mensajes solo llevan su ficha
//! ([`Attachment`]). El cliente los sube por el socket en trozos base64
//! ([`crate::Request::UploadAttachment`]) y los lee igual ([`crate::Request::GetAttachment`]).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type AttachmentId = Uuid;

/// Límite por defecto del tamaño de un adjunto (configurable en el daemon).
pub const DEFAULT_MAX_ATTACHMENT_BYTES: u64 = 50 * 1024 * 1024;
/// Trozo recomendado al subir (bytes antes de codificar): ~342 KiB de base64 por línea.
pub const UPLOAD_CHUNK_SIZE: usize = 256 * 1024;
/// Trozo máximo que acepta el daemon al subir (bytes ya decodificados).
pub const MAX_UPLOAD_CHUNK: usize = 512 * 1024;
/// Trozo máximo que devuelve [`crate::Request::GetAttachment`] (bytes antes de codificar).
pub const MAX_DOWNLOAD_CHUNK: usize = 512 * 1024;
/// Adjuntos que admite un mensaje.
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 20;
/// Largo máximo de un nombre de fichero saneado (bytes).
pub const MAX_ATTACHMENT_NAME: usize = 120;

/// Qué es un adjunto para las UIs y los motores.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    /// Imagen que se puede pintar como miniatura (`png`, `jpeg`, `gif`, `webp`, `bmp`, `svg`).
    Image,
    File,
}

impl AttachmentKind {
    pub fn for_mime(mime: &str) -> Self {
        match mime {
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp"
            | "image/svg+xml" => AttachmentKind::Image,
            _ => AttachmentKind::File,
        }
    }
}

/// Ficha de un fichero adjunto a un mensaje.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: AttachmentId,
    /// Nombre saneado (sin rutas).
    pub name: String,
    pub mime: String,
    /// Tamaño en bytes.
    pub size: u64,
    /// SHA-256 en hexadecimal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub kind: AttachmentKind,
}

/// Deja un nombre de fichero utilizable y seguro: solo el último componente de la ruta, sin
/// caracteres de control ni separadores, sin puntos ni espacios al principio (ni `..`) y con
/// [`MAX_ATTACHMENT_NAME`] bytes como mucho, conservando la extensión. Si no queda nada,
/// `adjunto`.
pub fn sanitize_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            c if c.is_control() => '_',
            ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned
        .trim()
        .trim_start_matches(['.', ' '])
        .trim_end_matches(['.', ' ']);
    let mut out = trimmed.replace("..", "_");
    if out.is_empty() {
        return "adjunto".into();
    }
    if out.len() > MAX_ATTACHMENT_NAME {
        let ext = out
            .rfind('.')
            .map(|i| out[i..].to_owned())
            .filter(|e| e.len() <= 16)
            .unwrap_or_default();
        let mut stem_len = MAX_ATTACHMENT_NAME - ext.len();
        let stem = &out[..out.len() - ext.len()];
        while !stem.is_char_boundary(stem_len) {
            stem_len -= 1;
        }
        out = format!("{}{ext}", &stem[..stem_len]);
    }
    out
}

/// Tipo MIME por la extensión del nombre. `None` si no se conoce.
pub fn mime_from_name(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "json" => "application/json",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "tsx" | "jsx" | "svelte" | "vue" => "text/plain",
        "rs" | "py" | "go" | "c" | "h" | "cpp" | "hpp" | "cc" | "java" | "kt" | "rb" | "php"
        | "swift" | "cs" | "lua" | "sql" | "sh" | "bash" | "zsh" | "fish" | "ini" | "conf"
        | "cfg" | "env" | "diff" | "patch" => "text/plain",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        _ => return None,
    })
}

/// Tipo MIME por los primeros bytes del fichero (magia mínima). `None` si no se reconoce.
pub fn mime_from_magic(head: &[u8]) -> Option<&'static str> {
    let starts = |sig: &[u8]| head.starts_with(sig);
    Some(if starts(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if starts(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        "image/gif"
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        "image/webp"
    } else if starts(b"BM") && head.len() >= 14 {
        "image/bmp"
    } else if starts(b"%PDF-") {
        "application/pdf"
    } else if starts(b"PK\x03\x04") {
        "application/zip"
    } else if starts(b"\x1f\x8b") {
        "application/gzip"
    } else {
        return None;
    })
}

/// Tipo MIME de un adjunto: la magia manda para los formatos que reconoce (una captura
/// llamada `x.txt` sigue siendo PNG); después, la extensión; después, el que declaró el
/// cliente; si no, texto plano cuando parece UTF-8 y, al final, `application/octet-stream`.
pub fn detect_mime(name: &str, declared: Option<&str>, head: &[u8]) -> String {
    if let Some(m) = mime_from_magic(head) {
        return m.into();
    }
    if let Some(m) = mime_from_name(name) {
        return m.into();
    }
    if let Some(d) = declared.map(str::trim).filter(|d| is_plausible_mime(d)) {
        return d.to_ascii_lowercase();
    }
    if !head.is_empty() && looks_like_text(head) {
        return "text/plain".into();
    }
    "application/octet-stream".into()
}

/// ¿Es un tipo de texto que se puede leer tal cual?
pub fn is_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/yaml"
                | "application/toml"
                | "image/svg+xml"
        )
}

fn is_plausible_mime(m: &str) -> bool {
    let Some((top, sub)) = m.split_once('/') else {
        return false;
    };
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    };
    ok(top) && ok(sub)
}

/// UTF-8 sin bytes nulos (el último carácter puede llegar cortado).
fn looks_like_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && head.len() - e.valid_up_to() < 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_paths_and_dots() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("..\\..\\win.ini"), "win.ini");
        assert_eq!(sanitize_file_name("/abs/path/captura.png"), "captura.png");
        assert_eq!(sanitize_file_name(".."), "adjunto");
        assert_eq!(sanitize_file_name("."), "adjunto");
        assert_eq!(sanitize_file_name(""), "adjunto");
        assert_eq!(sanitize_file_name("dir/"), "adjunto");
        assert_eq!(sanitize_file_name(".bashrc"), "bashrc");
        assert_eq!(sanitize_file_name("a..b.txt"), "a_b.txt");
        assert_eq!(sanitize_file_name("con\nsalto\0.md"), "con_salto_.md");
        assert_eq!(sanitize_file_name("¿qué? «hola».txt"), "¿qué_ «hola».txt");
        assert_eq!(sanitize_file_name("  espacios .png  "), "espacios .png");
    }

    #[test]
    fn sanitize_limits_length_and_keeps_extension() {
        let long = format!("{}.png", "ñ".repeat(200));
        let s = sanitize_file_name(&long);
        assert!(s.len() <= MAX_ATTACHMENT_NAME, "{}", s.len());
        assert!(s.ends_with(".png"));
        assert!(s.starts_with('ñ'));
    }

    #[test]
    fn mime_by_magic_extension_and_text() {
        assert_eq!(
            detect_mime("x.txt", None, b"\x89PNG\r\n\x1a\nresto"),
            "image/png"
        );
        assert_eq!(detect_mime("foto.JPG", None, b"???"), "image/jpeg");
        assert_eq!(detect_mime("notas.md", None, b"# hola"), "text/markdown");
        assert_eq!(detect_mime("datos", None, b"a,b\n1,2"), "text/plain");
        assert_eq!(
            detect_mime("blob", Some("application/x-custom"), b"\0\0"),
            "application/x-custom"
        );
        assert_eq!(
            detect_mime("blob", Some("no es un mime"), b"\0\x01"),
            "application/octet-stream"
        );
        assert_eq!(detect_mime("a.pdf", None, b"%PDF-1.7"), "application/pdf");
        assert_eq!(
            detect_mime("w", None, b"RIFF\0\0\0\0WEBPVP8 "),
            "image/webp"
        );
        assert_eq!(AttachmentKind::for_mime("image/png"), AttachmentKind::Image);
        assert_eq!(AttachmentKind::for_mime("image/tiff"), AttachmentKind::File);
        assert!(is_text_mime("text/csv") && is_text_mime("application/json"));
        assert!(!is_text_mime("application/pdf"));
    }

    #[test]
    fn utf8_cut_in_the_middle_is_still_text() {
        let s = "añoñ".as_bytes();
        assert!(looks_like_text(&s[..s.len() - 1]));
        assert!(!looks_like_text(b"\xff\xfe\xfd\xfc\xfb"));
    }
}
