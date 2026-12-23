//! La webview solo envía referencias de la biblioteca. Al abrir fuera de omaBOT
//! se materializa una copia privada y no ejecutable, nunca la ruta de origen.

use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine as _;
use omabot_proto::{AttachmentId, BotId, LibraryFileRef, MAX_DOWNLOAD_CHUNK, Reply, Request};
use tauri::{State, ipc::Response};

use crate::{BridgeState, bridge::Bridge, unexpected};

const MAX_EXPORT: u64 = 50 * 1024 * 1024;
const MAX_IMAGE_PREVIEW: u64 = 20 * 1024 * 1024;
const MAX_TEXT_PREVIEW: u64 = 512 * 1024;

#[derive(Default)]
pub struct LibraryExports(Mutex<Option<tempfile::TempDir>>);

impl LibraryExports {
    pub fn clean(&self) {
        if let Ok(mut dir) = self.0.lock() {
            dir.take();
        }
    }

    fn save(&self, name: &str, data: &[u8]) -> Result<std::path::PathBuf, String> {
        let mut dir = self
            .0
            .lock()
            .map_err(|_| "la carpeta temporal no está disponible")?;
        if dir.is_none() {
            *dir = Some(
                private_dir("omabot-ficheros-")
                    .tempdir()
                    .map_err(|e| format!("no se pudo crear la carpeta temporal: {e}"))?,
            );
        }
        let root = dir
            .as_ref()
            .ok_or("la carpeta temporal no está disponible")?;
        // Una subcarpeta nueva por apertura: se conserva el nombre sin sobreescribir
        // una copia anterior que todavía pueda estar usando el visor.
        let copy = private_dir("copia-")
            .tempdir_in(root.path())
            .map_err(|e| e.to_string())?;
        let path = copy
            .path()
            .join(omabot_proto::attachments::sanitize_file_name(name));
        let mut file = tempfile::NamedTempFile::new_in(copy.path()).map_err(|e| e.to_string())?;
        file.write_all(data)
            .map_err(|e| format!("no se pudo copiar el fichero: {e}"))?;
        file.persist_noclobber(&path)
            .map_err(|e| format!("no se pudo guardar la copia: {e}"))?;
        let _ = copy.keep();
        Ok(path)
    }
}

/// Carpeta temporal que solo puede leer la persona, diga lo que diga su `umask`.
fn private_dir(prefix: &str) -> tempfile::Builder<'_, '_> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Por qué no se abre fuera de omaBOT, si no se abre: al pulsarlo ejecutaría algo.
fn refuse_open(name: &str, data: &[u8]) -> Option<&'static str> {
    let ext = extension(&omabot_proto::attachments::sanitize_file_name(name));
    let launcher = data.split(|b| *b == b'\n').any(|line| {
        let line = line
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(line)
            .trim_ascii();
        line.eq_ignore_ascii_case(b"[Desktop Entry]")
            || line.eq_ignore_ascii_case(b"[InternetShortcut]")
    });
    let head = &data[..data.len().min(512)];
    let start = head
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(head)
        .trim_ascii_start()
        .to_ascii_lowercase();
    // Sin extensión, el sistema mira el contenido.
    let sniffed = |marks: &[&[u8]]| ext.is_empty() && marks.iter().any(|m| start.starts_with(m));
    if matches!(
        ext.as_str(),
        "html" | "htm" | "xhtml" | "xht" | "shtml" | "mht" | "mhtml"
    ) || sniffed(&[b"<!doctype html", b"<html"])
    {
        return Some(
            "las páginas web no se abren desde aquí, porque el navegador ejecutaría lo que lleven dentro",
        );
    }
    // También pueden llevar scripts, y un navegador los ejecuta al abrirlos como fichero.
    if matches!(ext.as_str(), "svg" | "svgz" | "xml" | "xsl" | "xslt")
        || sniffed(&[b"<?xml", b"<svg"])
    {
        return Some(
            "los SVG y los XML no se abren desde aquí, porque pueden llevar código que un navegador ejecutaría",
        );
    }
    let runs = matches!(
        ext.as_str(),
        "desktop"
            | "directory"
            | "lnk"
            | "url"
            | "app"
            | "appimage"
            | "exe"
            | "com"
            | "msi"
            | "scr"
            | "bat"
            | "cmd"
            | "command"
            | "webloc"
            | "application"
            | "reg"
            | "scf"
            | "ps1"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "run"
            | "jar"
            | "jnlp"
    ) || launcher
        || sniffed(&[b"#!"])
        || data.starts_with(b"\x7fELF")
        || data.starts_with(b"MZ");
    runs.then_some("no se abren programas, scripts ni lanzadores")
}

async fn download(
    bridge: &Bridge,
    bot_id: BotId,
    file: LibraryFileRef,
    preview: bool,
) -> Result<(String, Vec<u8>), String> {
    let mut bytes = Vec::new();
    let mut first = None;
    loop {
        let reply = bridge
            .request(Request::ReadBotLibraryFile {
                bot_id,
                file: file.clone(),
                offset: bytes.len() as u64,
            })
            .await?;
        let Reply::BotLibraryFileData {
            name,
            size,
            revision,
            data,
            eof,
        } = reply
        else {
            return Err(unexpected(reply));
        };
        let limit = if !preview {
            MAX_EXPORT
        } else if matches!(
            extension(&name).as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "avif"
        ) {
            MAX_IMAGE_PREVIEW
        } else {
            MAX_TEXT_PREVIEW
        };
        if size > limit {
            return Err(if preview {
                "el fichero es demasiado grande para la vista previa"
            } else {
                "el fichero supera los 50 MiB admitidos para abrir una copia"
            }
            .into());
        }
        let header = (name, size, revision);
        if first.get_or_insert_with(|| header.clone()) != &header {
            return Err("el fichero cambió durante la lectura".into());
        }
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "datos no válidos en la biblioteca")?;
        if chunk.len() > MAX_DOWNLOAD_CHUNK || (chunk.is_empty() && !eof) {
            return Err("trozo no válido en la biblioteca".into());
        }
        bytes.extend(chunk);
        if bytes.len() as u64 > size || (bytes.len() as u64 == size) != eof {
            return Err("tamaño inesperado en la biblioteca".into());
        }
        if eof {
            return Ok((header.0, bytes));
        }
    }
}

#[tauri::command]
pub async fn bot_library_bytes(
    bridge: BridgeState<'_>,
    bot_id: BotId,
    file: LibraryFileRef,
) -> Result<Response, String> {
    let (_, bytes) = download(&bridge, bot_id, file, true).await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub async fn open_bot_library_file(
    bridge: BridgeState<'_>,
    exports: State<'_, LibraryExports>,
    bot_id: BotId,
    file: LibraryFileRef,
) -> Result<(), String> {
    let (name, bytes) = download(&bridge, bot_id, file, false).await?;
    open_copy(&exports, &name, &bytes).await
}

/// Abre un adjunto de la conversación (#1668), también los de la persona: solo por el
/// identificador con el que lo guarda omabotd, con los mismos límites que la biblioteca.
#[tauri::command]
pub async fn open_attachment(
    bridge: BridgeState<'_>,
    exports: State<'_, LibraryExports>,
    id: AttachmentId,
) -> Result<(), String> {
    let (name, bytes) = crate::files::read_attachment(
        |req| bridge.request(req),
        id,
        MAX_EXPORT,
        "supera los 50 MiB admitidos para abrir una copia",
    )
    .await?;
    open_copy(&exports, &name, &bytes).await
}

/// Abre fuera de omaBOT una copia privada, si no es un lanzador ni un ejecutable.
async fn open_copy(exports: &LibraryExports, name: &str, bytes: &[u8]) -> Result<(), String> {
    if let Some(why) = refuse_open(name, bytes) {
        return Err(why.into());
    }
    let path = exports.save(name, bytes)?;
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = tokio::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map_err(|e| format!("no se pudo iniciar el visor del sistema: {e}"))?;
    // Según el entorno, el lanzador devuelve enseguida o espera al cierre del visor.
    // Se recoge un fallo inmediato sin dejar la biblioteca bloqueada mientras se lee.
    match tokio::time::timeout(Duration::from_millis(300), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(_) => Err("el visor del sistema no pudo abrir el fichero".into()),
        Err(_) => {
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow_open(name: &str, data: &[u8]) -> bool {
        refuse_open(name, data).is_none()
    }

    #[test]
    fn refuses_launchers_and_keeps_private_copy() {
        use std::os::unix::fs::PermissionsExt;
        assert!(!allow_open("atajo.desktop", b"texto"));
        assert!(!allow_open("atajo.desktop ", b"texto"));
        let mut hidden_launcher = vec![b' '; 8192];
        hidden_launcher.extend(b"\n\xef\xbb\xbf[Desktop Entry]\nType=Application");
        assert!(!allow_open("nota.txt", &hidden_launcher));
        assert!(!allow_open(
            "informe.txt",
            b"\n[Desktop Entry]\nType=Application"
        ));
        assert!(!allow_open("programa", b"\x7fELF"));
        for name in ["instalar.sh", "juego.JAR", "arreglo.run"] {
            assert!(!allow_open(name, b"texto"), "{name}");
        }
        assert!(!allow_open("instalar", b"#!/bin/sh\n"));
        // Una página ejecuta su JavaScript en el navegador, y se dice así.
        for (name, data) in [
            ("informe.html", "<h1>Informe</h1>"),
            ("informe", "\n<!DOCTYPE html><p>"),
            ("logo.svg", "<svg/>"),
            ("logo.SVGZ", "comprimido"),
            ("datos.xml", "<a/>"),
            ("hoja.xsl", "<a/>"),
            ("datos", "\u{feff}<?xml version=\"1.0\"?>"),
            ("logo", " <svg onload=\"x()\">"),
        ] {
            let why = refuse_open(name, data.as_bytes()).unwrap();
            assert!(why.contains("navegador ejecutaría"), "{name}: {why}");
        }
        assert!(allow_open("nota.txt", b"<html> es una etiqueta"));
        assert!(allow_open("contrato.pdf", b"%PDF-1.7"));

        let allowed =
            |path: &std::path::Path| path.metadata().unwrap().permissions().mode() & 0o777;
        let exports = LibraryExports::default();
        let a = exports.save("../informe.txt", b"primera").unwrap();
        let b = exports.save("../informe.txt", b"segunda").unwrap();
        assert_ne!(a, b);
        assert!(a.ends_with("informe.txt"));
        assert_eq!(std::fs::read(&a).unwrap(), b"primera");
        assert_eq!(a.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let copy = a.parent().unwrap();
        assert_eq!(allowed(copy), 0o700);
        assert_eq!(allowed(copy.parent().unwrap()), 0o700);
        exports.clean();
        assert!(!a.exists());
        assert!(!b.exists());
    }
}
