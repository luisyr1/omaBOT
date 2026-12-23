//! Adjuntos: la webview manda los bytes de un fichero (pegado, arrastrado o elegido) y aquí
//! se suben a omabotd en trozos por el socket. También se leen para pintar miniaturas y, en
//! Wayland, se rescata una imagen del portapapeles si WebKitGTK no la entrega en `paste`.
//!
//! omabotd es la única fuente: la app no lee el directorio de datos del daemon.

use base64::Engine as _;
use omabot_proto::{Attachment, AttachmentId, Reply, Request, UPLOAD_CHUNK_SIZE};
use tauri::ipc::{InvokeBody, Response};

use crate::{BridgeState, unexpected};

/// Mayor fichero que se lee entero para una miniatura o vista previa.
const MAX_PREVIEW: u64 = 20 * 1024 * 1024;

/// Sube `bytes` en trozos de [`UPLOAD_CHUNK_SIZE`] y devuelve la ficha del adjunto.
pub async fn upload(
    bridge: &crate::bridge::Bridge,
    name: String,
    mime: Option<String>,
    bytes: &[u8],
) -> Result<Attachment, String> {
    let mut upload_id = None;
    let mut offset = 0;
    loop {
        let end = (offset + UPLOAD_CHUNK_SIZE).min(bytes.len());
        let last = end == bytes.len();
        let first = upload_id.is_none();
        let reply = bridge
            .request(Request::UploadAttachment {
                upload_id,
                name: if first { name.clone() } else { String::new() },
                mime: if first { mime.clone() } else { None },
                size: bytes.len() as u64,
                offset: offset as u64,
                data: base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end]),
                last,
            })
            .await?;
        match reply {
            Reply::Attachment { attachment } if last => return Ok(attachment),
            Reply::UploadProgress { upload_id: id, .. } if !last => {
                upload_id = Some(id);
                offset = end;
            }
            r => return Err(unexpected(r)),
        }
    }
}

/// Decodifica `%XX` (la webview manda el nombre con `encodeURIComponent`: las cabeceras
/// solo admiten ASCII).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && s.is_char_boundary(i + 3)
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `invoke('upload_attachment', bytes, { headers: { 'x-name': …, 'x-mime': … } })`.
#[tauri::command]
pub async fn upload_attachment(
    bridge: BridgeState<'_>,
    request: tauri::ipc::Request<'_>,
) -> Result<Attachment, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("se esperaban los bytes del fichero".into());
    };
    let header = |k: &str| {
        request
            .headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(percent_decode)
            .filter(|v| !v.is_empty())
    };
    let name = header("x-name").unwrap_or_default();
    let mime = header("x-mime");
    let attachment = upload(&bridge, name, mime, bytes).await?;
    tracing::info!(id = %attachment.id, size = attachment.size, "adjunto subido");
    Ok(attachment)
}

/// Lee entero un adjunto que guarda omabotd, por su identificador. Los mayores de `limit` no se
/// leen: se devuelve `too_big`, con el nombre delante.
pub async fn read_attachment<R: Future<Output = Result<Reply, String>>>(
    request: impl Fn(Request) -> R,
    id: AttachmentId,
    limit: u64,
    too_big: &str,
) -> Result<(String, Vec<u8>), String> {
    let mut out = Vec::new();
    loop {
        let reply = request(Request::GetAttachment {
            id,
            offset: out.len() as u64,
            length: None,
        })
        .await?;
        let Reply::AttachmentData {
            attachment,
            data,
            eof,
            ..
        } = reply
        else {
            return Err(unexpected(reply));
        };
        if attachment.size > limit {
            return Err(format!("{} {too_big}", attachment.name));
        }
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| format!("base64 de omabotd: {e}"))?;
        if chunk.is_empty() && !eof {
            return Err("el adjunto llegó incompleto".into());
        }
        out.extend(chunk);
        if out.len() as u64 > limit {
            return Err(format!("{} {too_big}", attachment.name));
        }
        if eof {
            return Ok((attachment.name, out));
        }
    }
}

/// Bytes de un adjunto (para miniaturas). Los mayores de [`MAX_PREVIEW`] no se leen.
#[tauri::command]
pub async fn attachment_bytes(
    bridge: BridgeState<'_>,
    id: AttachmentId,
) -> Result<Response, String> {
    let (_, bytes) = read_attachment(
        |req| bridge.request(req),
        id,
        MAX_PREVIEW,
        "es demasiado grande para la vista previa",
    )
    .await?;
    Ok(Response::new(bytes))
}

/// Plan B del pegado en Wayland: si el portapapeles tiene una imagen (una captura de grim o
/// hyprshot) y WebKitGTK no la ha entregado en el evento `paste`, se lee con `wl-paste` y se
/// sube. `None` si no hay imagen o no hay `wl-paste`.
#[tauri::command]
pub async fn paste_clipboard_image(bridge: BridgeState<'_>) -> Result<Option<Attachment>, String> {
    let read = tokio::task::spawn_blocking(|| -> Option<(String, Vec<u8>)> {
        let types = std::process::Command::new("wl-paste")
            .arg("--list-types")
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        let types = String::from_utf8_lossy(&types.stdout).into_owned();
        let mime = ["image/png", "image/jpeg", "image/webp", "image/gif"]
            .into_iter()
            .find(|m| types.lines().any(|l| l.trim() == *m))?;
        let data = std::process::Command::new("wl-paste")
            .args(["--no-newline", "--type", mime])
            .output()
            .ok()
            .filter(|o| o.status.success() && !o.stdout.is_empty())?;
        Some((mime.to_owned(), data.stdout))
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some((mime, bytes)) = read else {
        return Ok(None);
    };
    let ext = mime
        .rsplit('/')
        .next()
        .unwrap_or("png")
        .replace("jpeg", "jpg");
    let name = format!("captura-{}.{ext}", omabot_proto::now_ms());
    Ok(Some(upload(&bridge, name, Some(mime), &bytes).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// omabotd de mentira: entrega `bytes` en trozos de 4.
    fn serve(bytes: &'static [u8], req: Request) -> Result<Reply, String> {
        let Request::GetAttachment { id, offset, .. } = req else {
            return Err("petición inesperada".into());
        };
        let at = offset as usize;
        let end = (at + 4).min(bytes.len());
        Ok(Reply::AttachmentData {
            attachment: Attachment {
                id,
                name: "contrato.pdf".into(),
                mime: "application/pdf".into(),
                size: bytes.len() as u64,
                sha256: None,
                kind: omabot_proto::AttachmentKind::File,
            },
            offset,
            data: base64::engine::general_purpose::STANDARD.encode(&bytes[at..end]),
            eof: end == bytes.len(),
        })
    }

    #[test]
    fn reads_a_saved_attachment_whole_and_respects_the_limit() {
        let read = |limit| {
            tauri::async_runtime::block_on(read_attachment(
                |req| async move { serve(b"%PDF-inventado", req) },
                AttachmentId::nil(),
                limit,
                "es muy grande",
            ))
        };
        assert_eq!(
            read(14).unwrap(),
            ("contrato.pdf".into(), b"%PDF-inventado".to_vec())
        );
        assert_eq!(read(13).unwrap_err(), "contrato.pdf es muy grande");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(
            super::percent_decode("captura%20%C3%B1.png"),
            "captura ñ.png"
        );
        assert_eq!(super::percent_decode("100%"), "100%");
        assert_eq!(super::percent_decode("a%zzb"), "a%zzb");
    }
}
