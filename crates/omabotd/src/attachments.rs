//! Ficheros adjuntos en disco: subidas a trozos, lectura a trozos e importación de ficheros
//! de los bots.
//!
//! ```text
//! <data>/attachments/
//! ├── .uploads/<id>.part      subidas en curso (se borran al arrancar)
//! └── <id>/<nombre saneado>   adjuntos terminados
//! ```
//!
//! Aquí solo se gestionan los ficheros. Las fichas ([`Attachment`]) van en SQLite y las
//! guarda el `Hub`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use omabot_engines::TurnAttachment;
use omabot_proto::attachments::{detect_mime, is_text_mime, sanitize_file_name};
use omabot_proto::{
    Attachment, AttachmentId, AttachmentKind, ErrorCode, MAX_DOWNLOAD_CHUNK, MAX_UPLOAD_CHUNK,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::hub::Failure;

/// Subidas a la vez (de todos los clientes).
const MAX_UPLOADS: usize = 16;
/// Una subida sin trozos nuevos durante este tiempo se abandona.
const UPLOAD_IDLE: Duration = Duration::from_secs(15 * 60);
/// Los adjuntos de texto de hasta este tamaño llegan al motor ya leídos, en el prompt.
pub const INLINE_TEXT_MAX: u64 = 16 * 1024;
/// Bytes del principio del fichero con los que se detecta su tipo.
const HEAD: usize = 512;

/// Parámetros de un trozo de [`omabot_proto::Request::UploadAttachment`].
pub struct Chunk {
    pub upload_id: Option<AttachmentId>,
    pub name: String,
    pub mime: Option<String>,
    pub size: u64,
    pub offset: u64,
    pub data: String,
    pub last: bool,
}

/// Resultado de un trozo.
pub enum Uploaded {
    Progress {
        upload_id: AttachmentId,
        received: u64,
    },
    /// Subida completa: el fichero ya está en su sitio y falta guardar la ficha.
    Done(Attachment),
}

struct Upload {
    name: String,
    declared_mime: Option<String>,
    size: u64,
    received: u64,
    file: File,
    tmp: PathBuf,
    hasher: Sha256,
    head: Vec<u8>,
    touched: Instant,
}

pub struct Attachments {
    root: PathBuf,
    max_bytes: u64,
    uploads: Mutex<HashMap<AttachmentId, Upload>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn bad(m: impl Into<String>) -> Failure {
    (ErrorCode::BadRequest, m.into())
}

fn io(e: std::io::Error) -> Failure {
    tracing::warn!("adjuntos: {e}");
    (ErrorCode::Internal, format!("adjuntos: {e}"))
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

fn private_file(path: &Path) -> std::io::Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

impl Attachments {
    /// `root`: `<data>/attachments`. Borra las subidas que quedaran a medias.
    pub fn new(root: PathBuf, max_bytes: u64) -> std::io::Result<Self> {
        let _ = std::fs::remove_dir_all(root.join(".uploads"));
        private_dir(&root.join(".uploads"))?;
        Ok(Self {
            root,
            max_bytes,
            uploads: Mutex::new(HashMap::new()),
        })
    }

    /// Ruta del fichero de un adjunto.
    pub fn path_of(&self, a: &Attachment) -> PathBuf {
        self.root.join(a.id.to_string()).join(&a.name)
    }

    fn too_large(&self, size: u64) -> Failure {
        (
            ErrorCode::AttachmentTooLarge,
            format!(
                "el adjunto ocupa {} y el límite es {}",
                omabot_engines::human_size(size),
                omabot_engines::human_size(self.max_bytes)
            ),
        )
    }

    /// Atiende un trozo de una subida.
    pub fn chunk(&self, c: Chunk) -> Result<Uploaded, Failure> {
        let too_big = || {
            (
                ErrorCode::MessageTooLarge,
                format!("trozo demasiado grande (máximo {MAX_UPLOAD_CHUNK} bytes)"),
            )
        };
        // Antes de decodificar, por el largo del base64; después, por el de verdad.
        if c.data.len() > MAX_UPLOAD_CHUNK.div_ceil(3) * 4 {
            return Err(too_big());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(c.data.as_bytes())
            .map_err(|e| bad(format!("base64 inválido: {e}")))?;
        if bytes.len() > MAX_UPLOAD_CHUNK {
            return Err(too_big());
        }

        let mut uploads = lock(&self.uploads);
        let id = match c.upload_id {
            Some(id) => id,
            None => {
                if c.size > self.max_bytes {
                    return Err(self.too_large(c.size));
                }
                // Primero, las abandonadas.
                uploads.retain(|_, u| {
                    let alive = u.touched.elapsed() < UPLOAD_IDLE;
                    if !alive {
                        let _ = std::fs::remove_file(&u.tmp);
                    }
                    alive
                });
                if uploads.len() >= MAX_UPLOADS {
                    return Err((ErrorCode::Conflict, "demasiadas subidas a la vez".into()));
                }
                let id = Uuid::now_v7();
                let tmp = self.root.join(".uploads").join(format!("{id}.part"));
                let file = private_file(&tmp).map_err(io)?;
                uploads.insert(
                    id,
                    Upload {
                        name: sanitize_file_name(&c.name),
                        declared_mime: c.mime.clone(),
                        size: c.size,
                        received: 0,
                        file,
                        tmp,
                        hasher: Sha256::new(),
                        head: Vec::new(),
                        touched: Instant::now(),
                    },
                );
                id
            }
        };
        let Some(up) = uploads.get_mut(&id) else {
            return Err((
                ErrorCode::NotFound,
                format!("no hay ninguna subida {id} en curso"),
            ));
        };
        if c.offset != up.received {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "trozo fuera de orden: llega en {} y se esperaba en {}",
                    c.offset, up.received
                ),
            ));
        }
        let received = up.received + bytes.len() as u64;
        if received > up.size {
            let size = up.size;
            let up = uploads.remove(&id).expect("subida presente");
            let _ = std::fs::remove_file(&up.tmp);
            return Err(if received > self.max_bytes {
                self.too_large(received)
            } else {
                bad(format!("llegan más bytes que los {size} anunciados"))
            });
        }
        if let Err(e) = up.file.write_all(&bytes) {
            let up = uploads.remove(&id).expect("subida presente");
            let _ = std::fs::remove_file(&up.tmp);
            return Err(io(e));
        }
        up.hasher.update(&bytes);
        if up.head.len() < HEAD {
            let take = (HEAD - up.head.len()).min(bytes.len());
            up.head.extend_from_slice(&bytes[..take]);
        }
        up.received = received;
        up.touched = Instant::now();
        if !c.last {
            return Ok(Uploaded::Progress {
                upload_id: id,
                received,
            });
        }
        let up = uploads.remove(&id).expect("subida presente");
        drop(uploads);
        if up.received != up.size {
            let _ = std::fs::remove_file(&up.tmp);
            return Err(bad(format!(
                "subida incompleta: {} de {} bytes",
                up.received, up.size
            )));
        }
        self.finish(id, up)
    }

    fn finish(&self, id: AttachmentId, up: Upload) -> Result<Uploaded, Failure> {
        let Upload {
            name,
            declared_mime,
            size,
            file,
            tmp,
            hasher,
            head,
            ..
        } = up;
        let result = (|| {
            file.sync_all()?;
            drop(file);
            let mime = detect_mime(&name, declared_mime.as_deref(), &head);
            let name = with_extension(name, &mime);
            let dir = self.root.join(id.to_string());
            private_dir(&dir)?;
            std::fs::rename(&tmp, dir.join(&name))?;
            Ok(Attachment {
                id,
                kind: AttachmentKind::for_mime(&mime),
                name,
                mime,
                size,
                sha256: Some(hex(&hasher.finalize())),
            })
        })();
        result.map(Uploaded::Done).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            io(e)
        })
    }

    /// Copia un fichero (de un bot) a los adjuntos, con el mismo límite de tamaño.
    pub fn import(&self, src: &Path) -> Result<Attachment, Failure> {
        let meta = std::fs::metadata(src).map_err(|e| bad(format!("{}: {e}", src.display())))?;
        if !meta.is_file() {
            return Err(bad(format!("{} no es un fichero", src.display())));
        }
        let input = File::open(src).map_err(io)?;
        self.import_checked(input, src, |_, _| Ok(()))
    }

    /// Valida la copia privada antes de publicarla. No reabre el original por ruta.
    pub fn import_checked(
        &self,
        mut input: File,
        src: &Path,
        check: impl FnOnce(&str, &Path) -> Result<(), Failure>,
    ) -> Result<Attachment, Failure> {
        let meta = input.metadata().map_err(io)?;
        if meta.len() > self.max_bytes {
            return Err(self.too_large(meta.len()));
        }
        let id = Uuid::now_v7();
        let name = sanitize_file_name(&src.file_name().unwrap_or_default().to_string_lossy());
        let tmp = self.root.join(".uploads").join(format!("{id}.part"));
        let copy = (|| {
            let mut out = private_file(&tmp)?;
            let mut hasher = Sha256::new();
            let mut head = Vec::new();
            let mut size = 0u64;
            let mut buf = vec![0; 64 * 1024];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > self.max_bytes {
                    return Ok(Err(self.too_large(size)));
                }
                if head.len() < HEAD {
                    head.extend_from_slice(&buf[..n.min(HEAD - head.len())]);
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n])?;
            }
            Ok(Ok(Upload {
                name,
                declared_mime: None,
                size,
                received: size,
                file: out,
                tmp: tmp.clone(),
                hasher,
                head,
                touched: Instant::now(),
            }))
        })();
        match copy {
            Ok(Ok(up)) => {
                let mime = detect_mime(&up.name, None, &up.head);
                let name = with_extension(up.name.clone(), &mime);
                if let Err(f) = check(&name, &tmp) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(f);
                }
                match self.finish(id, up)? {
                    Uploaded::Done(a) => Ok(a),
                    Uploaded::Progress { .. } => unreachable!("finish siempre termina"),
                }
            }
            Ok(Err(f)) => {
                let _ = std::fs::remove_file(&tmp);
                Err(f)
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(io(e))
            }
        }
    }

    /// Lee `length` bytes desde `offset` (como mucho [`MAX_DOWNLOAD_CHUNK`]). Devuelve los
    /// bytes y si se ha llegado al final.
    pub fn read(
        &self,
        a: &Attachment,
        offset: u64,
        length: Option<u32>,
    ) -> Result<(Vec<u8>, bool), Failure> {
        let want = length
            .map(|l| l as usize)
            .unwrap_or(MAX_DOWNLOAD_CHUNK)
            .min(MAX_DOWNLOAD_CHUNK);
        let mut file = File::open(self.path_of(a)).map_err(|e| {
            (
                ErrorCode::NotFound,
                format!("no se encuentra el fichero de {}: {e}", a.name),
            )
        })?;
        let len = file.metadata().map_err(io)?.len();
        let offset = offset.min(len);
        file.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut buf = Vec::with_capacity(want.min((len - offset) as usize));
        file.take(want as u64).read_to_end(&mut buf).map_err(io)?;
        let eof = offset + buf.len() as u64 >= len;
        Ok((buf, eof))
    }

    /// Borra el fichero de un adjunto (y su directorio).
    pub fn remove(&self, id: AttachmentId) {
        let _ = std::fs::remove_dir_all(self.root.join(id.to_string()));
    }

    /// Lee como mucho el límite de adjuntos, incluso si un fichero ha crecido.
    pub fn read_for_scan(&self, path: &Path) -> Result<Vec<u8>, Failure> {
        let file = File::open(path).map_err(io)?;
        let mut bytes = Vec::new();
        file.take(self.max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() as u64 > self.max_bytes {
            return Err(self.too_large(bytes.len() as u64));
        }
        Ok(bytes)
    }

    /// Solo entrega al motor la ruta y los datos de adjuntos que han pasado el escaneo.
    pub fn for_turn(
        &self,
        a: &Attachment,
        known: &[String],
    ) -> Result<Option<TurnAttachment>, Failure> {
        let path = self.path_of(a);
        let path = std::fs::canonicalize(&path).unwrap_or_else(|_| absolute(&path));
        if [&a.name, &a.mime]
            .into_iter()
            .any(|s| crate::redact::holds_secret(s.as_bytes(), known))
            || crate::redact::holds_secret(path.to_string_lossy().as_bytes(), known)
        {
            return Ok(None);
        }
        let bytes = self.read_for_scan(&path)?;
        if crate::redact::holds_secret(&bytes, known) {
            return Ok(None);
        }
        let text = (is_text_mime(&a.mime) && bytes.len() as u64 <= INLINE_TEXT_MAX)
            .then(|| String::from_utf8(bytes).ok())
            .flatten();
        Ok(Some(TurnAttachment {
            path,
            name: a.name.clone(),
            mime: a.mime.clone(),
            size: a.size,
            image: a.kind == AttachmentKind::Image,
            text,
        }))
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

/// Un nombre sin extensión (p. ej. una captura pegada) recibe la de su tipo.
fn with_extension(name: String, mime: &str) -> String {
    if name.contains('.') {
        return name;
    }
    let ext = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        _ => return name,
    };
    format!("{name}.{ext}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Almacén en un directorio temporal que se borra al soltar el `TempDir` (#455).
    fn store(max: u64) -> (Attachments, PathBuf, tempfile::TempDir) {
        let tmp = tempfile::Builder::new()
            .prefix("omabot-att-")
            .tempdir()
            .unwrap();
        let dir = tmp.path().to_path_buf();
        (
            Attachments::new(dir.join("attachments"), max).unwrap(),
            dir,
            tmp,
        )
    }

    fn b64(b: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    fn chunk(
        id: Option<AttachmentId>,
        name: &str,
        size: u64,
        offset: u64,
        data: &[u8],
        last: bool,
    ) -> Chunk {
        Chunk {
            upload_id: id,
            name: name.into(),
            mime: None,
            size,
            offset,
            data: b64(data),
            last,
        }
    }

    #[test]
    fn chunked_upload_detects_type_and_hash() {
        let (att, dir, _tmp) = store(1024);
        let png = b"\x89PNG\r\n\x1a\n0123456789";
        let Uploaded::Progress {
            upload_id,
            received,
        } = att
            .chunk(chunk(
                None,
                "../../captura",
                png.len() as u64,
                0,
                &png[..5],
                false,
            ))
            .unwrap()
        else {
            panic!("esperaba progreso")
        };
        assert_eq!(received, 5);
        // Fuera de orden: se rechaza sin romper la subida.
        let err = att.chunk(chunk(Some(upload_id), "", 0, 3, &png[5..], true));
        assert!(matches!(err, Err((ErrorCode::Conflict, _))));
        let Uploaded::Done(a) = att
            .chunk(chunk(Some(upload_id), "", 0, 5, &png[5..], true))
            .unwrap()
        else {
            panic!("esperaba el adjunto")
        };
        assert_eq!(a.id, upload_id);
        assert_eq!(a.name, "captura.png");
        assert_eq!(a.mime, "image/png");
        assert_eq!(a.kind, AttachmentKind::Image);
        assert_eq!(a.size, png.len() as u64);
        assert_eq!(
            a.sha256.as_deref(),
            Some(hex(&Sha256::digest(png)).as_str())
        );
        let path = att.path_of(&a);
        assert!(path.starts_with(dir.join("attachments").join(a.id.to_string())));
        assert_eq!(std::fs::read(&path).unwrap(), png);
        assert!(
            std::fs::read_dir(dir.join("attachments/.uploads"))
                .unwrap()
                .next()
                .is_none()
        );

        let (head, eof) = att.read(&a, 2, Some(4)).unwrap();
        assert_eq!((head.as_slice(), eof), (&png[2..6], false));
        let (tail, eof) = att.read(&a, 6, None).unwrap();
        assert_eq!((tail.as_slice(), eof), (&png[6..], true));

        let t = att.for_turn(&a, &[]).unwrap().unwrap();
        assert!(t.path.is_absolute() && t.image && t.text.is_none());
    }

    #[test]
    fn size_limit_is_enforced() {
        let (att, dir, _tmp) = store(10);
        let err = att.chunk(chunk(None, "a.bin", 11, 0, b"", false));
        assert!(matches!(err, Err((ErrorCode::AttachmentTooLarge, _))));
        // Un cliente que miente sobre el tamaño tampoco pasa.
        let Uploaded::Progress { upload_id, .. } = att
            .chunk(chunk(None, "a.bin", 4, 0, b"1234", false))
            .unwrap()
        else {
            panic!()
        };
        let err = att.chunk(chunk(Some(upload_id), "", 0, 4, b"5", true));
        assert!(matches!(err, Err((ErrorCode::BadRequest, _))));
        assert!(matches!(
            att.chunk(chunk(Some(upload_id), "", 0, 4, b"", true)),
            Err((ErrorCode::NotFound, _))
        ));
        // Incompleta.
        let err = att.chunk(chunk(None, "a.bin", 4, 0, b"12", true));
        assert!(matches!(err, Err((ErrorCode::BadRequest, _))));
        // Trozo por encima del máximo.
        let big = vec![0u8; MAX_UPLOAD_CHUNK + 1];
        let err = att.chunk(chunk(None, "a.bin", 4, 0, &big, false));
        assert!(matches!(err, Err((ErrorCode::MessageTooLarge, _))));
        // Importar un fichero grande de un bot.
        let src = dir.join("grande.txt");
        std::fs::write(&src, b"01234567890").unwrap();
        assert!(matches!(
            att.import(&src),
            Err((ErrorCode::AttachmentTooLarge, _))
        ));
        std::fs::write(&src, b"hola").unwrap();
        let a = att.import(&src).unwrap();
        assert_eq!(
            (a.name.as_str(), a.mime.as_str(), a.size),
            ("grande.txt", "text/plain", 4)
        );
        assert_eq!(
            att.for_turn(&a, &[]).unwrap().unwrap().text.as_deref(),
            Some("hola")
        );
    }
}
