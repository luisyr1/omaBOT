//! Guarda una plantilla ya saneada por el daemon, en Descargas y sin sobrescribir.

use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};

use omabot_proto::{
    Reply, Request,
    sharing::{ExternalAgent, ShareSource},
};
use tauri::Manager;

use crate::BridgeState;

#[derive(serde::Serialize)]
pub struct SavedTemplate {
    path: String,
    warnings: Vec<String>,
}

#[tauri::command]
pub async fn save_template(
    app: tauri::AppHandle,
    bridge: BridgeState<'_>,
    source: ShareSource,
) -> Result<SavedTemplate, String> {
    save_reply(
        &app,
        bridge.request(Request::ExportTemplate { source }).await?,
        "plantilla",
    )
}

#[tauri::command]
pub async fn save_external_draft(
    app: tauri::AppHandle,
    bridge: BridgeState<'_>,
    source: ExternalAgent,
    preview_id: String,
) -> Result<SavedTemplate, String> {
    let reply = bridge
        .request(Request::PrepareExternalDraft { source, preview_id })
        .await?;
    save_reply(&app, reply, "borrador")
}

fn save_reply(app: &tauri::AppHandle, reply: Reply, prefix: &str) -> Result<SavedTemplate, String> {
    let (document, warnings) = match reply {
        Reply::TemplateExport { document, warnings } => (document, warnings),
        Reply::Error { message, .. } => return Err(message),
        _ => return Err("omabotd no devolvió la plantilla".into()),
    };
    let dir = app
        .path()
        .download_dir()
        .map_err(|_| "no se encuentra la carpeta Descargas")?;
    let stamp = omabot_proto::now_ms();
    for suffix in 0..10 {
        let path = dir.join(format!("{prefix}-{stamp}-{suffix}.omabot.json"));
        let mut file = match OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("no se pudo crear la plantilla en Descargas: {e}")),
        };
        if let Err(e) = write!(file, "{document}") {
            let _ = std::fs::remove_file(&path);
            return Err(format!("no se pudo guardar la plantilla: {e}"));
        }
        return Ok(SavedTemplate {
            path: path.to_string_lossy().into_owned(),
            warnings,
        });
    }
    Err("no se pudo encontrar un nombre libre para la plantilla".into())
}
