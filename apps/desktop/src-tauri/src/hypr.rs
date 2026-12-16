//! Integración con Hyprland: saber si la ventana está a la vista.
//!
//! WebKitGTK sigue animando aunque la ventana esté en un workspace oculto, y las mascotas
//! animadas cuestan CPU. Escuchamos el socket de eventos de Hyprland (`.socket2.sock`) y, ante
//! cualquier cambio de workspace o ventana, comprobamos con `j/clients` y `j/monitors` si alguna
//! ventana de este proceso está en un workspace visible. La webview pausa las animaciones si no.
//!
//! Fuera de Hyprland no hace nada (la ventana se considera visible siempre).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// Evento Tauri con `true` (a la vista) o `false` (oculta).
pub const EVENT_VISIBILITY: &str = "omabot:visibility";

/// Eventos de Hyprland que pueden cambiar la visibilidad de la ventana.
const RELEVANT: &[&str] = &[
    "workspace",
    "workspacev2",
    "focusedmon",
    "focusedmonv2",
    "movewindow",
    "movewindowv2",
    "openwindow",
    "closewindow",
    "moveworkspace",
    "moveworkspacev2",
    "monitoradded",
    "monitoraddedv2",
    "monitorremoved",
    "monitorremovedv2",
    "activespecial",
    "activespecialv2",
];

pub struct Visibility {
    visible: AtomicBool,
    /// Evita emitir dos veces seguidas lo mismo desde tareas distintas.
    emit_lock: Mutex<()>,
}

impl Visibility {
    pub fn new() -> Self {
        Self {
            visible: AtomicBool::new(true),
            emit_lock: Mutex::new(()),
        }
    }

    pub fn get(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }

    fn set(&self, app: &AppHandle, visible: bool) {
        let _guard = self.emit_lock.lock().unwrap_or_else(|p| p.into_inner());
        if self.visible.swap(visible, Ordering::Relaxed) != visible {
            tracing::info!(visible, "visibilidad de la ventana (Hyprland)");
            let _ = app.emit(EVENT_VISIBILITY, visible);
        }
    }
}

/// Directorio de sockets de la instancia de Hyprland actual, si la hay.
fn hypr_dir() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .ok()
        .filter(|s| !s.is_empty())?;
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/tmp".into());
    let dir = PathBuf::from(runtime).join("hypr").join(sig);
    dir.join(".socket2.sock").exists().then_some(dir)
}

pub async fn watch(app: AppHandle, vis: std::sync::Arc<Visibility>) {
    let Some(dir) = hypr_dir() else {
        tracing::debug!("sin Hyprland: no se vigila la visibilidad");
        return;
    };
    loop {
        if let Err(e) = follow(&dir, &app, &vis).await {
            tracing::debug!("eventos de Hyprland: {e}");
        }
        // Si Hyprland se reinicia o el socket falla, mejor animar que quedarse en pausa.
        vis.set(&app, true);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn follow(dir: &Path, app: &AppHandle, vis: &Visibility) -> std::io::Result<()> {
    let events = UnixStream::connect(dir.join(".socket2.sock")).await?;
    let mut lines = BufReader::new(events).lines();
    refresh(dir, app, vis).await;
    while let Some(line) = lines.next_line().await? {
        let name = line.split(">>").next().unwrap_or_default();
        if RELEVANT.contains(&name) {
            refresh(dir, app, vis).await;
        }
    }
    Ok(())
}

async fn refresh(dir: &Path, app: &AppHandle, vis: &Visibility) {
    match is_visible(dir, std::process::id()).await {
        Ok(Some(v)) => vis.set(app, v),
        // Aún sin ventana mapeada: no se sabe; se deja como está.
        Ok(None) => {}
        Err(e) => tracing::debug!("consultando Hyprland: {e}"),
    }
}

async fn query(dir: &Path, cmd: &str) -> std::io::Result<Value> {
    let mut s = UnixStream::connect(dir.join(".socket.sock")).await?;
    s.write_all(cmd.as_bytes()).await?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await?;
    serde_json::from_slice(&buf).map_err(std::io::Error::other)
}

/// `Some(true)` si alguna ventana de `pid` está en un workspace visible de algún monitor.
async fn is_visible(dir: &Path, pid: u32) -> std::io::Result<Option<bool>> {
    let clients = query(dir, "j/clients").await?;
    let mine: Vec<i64> = clients
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["pid"].as_u64() == Some(pid as u64))
        .filter_map(|c| c["workspace"]["id"].as_i64())
        .collect();
    if mine.is_empty() {
        return Ok(None);
    }
    let monitors = query(dir, "j/monitors").await?;
    let shown: Vec<i64> = monitors
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| {
            [
                m["activeWorkspace"]["id"].as_i64(),
                m["specialWorkspace"]["id"].as_i64().filter(|id| *id != 0),
            ]
        })
        .flatten()
        .collect();
    Ok(Some(mine.iter().any(|ws| shown.contains(ws))))
}

/// Orden cruda por el socket de Hyprland; devuelve su respuesta como texto.
async fn command(dir: &Path, cmd: &str) -> std::io::Result<String> {
    let mut s = UnixStream::connect(dir.join(".socket.sock")).await?;
    s.write_all(cmd.as_bytes()).await?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Dirección (`0x…`) y workspace de la ventana de `pid` con ese título, si está mapeada.
fn find_window(clients: &Value, pid: u32, title: &str) -> Option<(String, i64)> {
    let c = clients
        .as_array()?
        .iter()
        .find(|c| c["pid"].as_u64() == Some(pid as u64) && c["title"].as_str() == Some(title))?;
    let addr = c["address"].as_str().filter(|a| {
        a.starts_with("0x") && a.len() > 2 && a[2..].chars().all(|c| c.is_ascii_hexdigit())
    })?;
    Some((
        addr.to_owned(),
        c["workspace"]["id"].as_i64().unwrap_or_default(),
    ))
}

/// Manda una acción a Hyprland: primero en la sintaxis Lua (Hyprland ≥ 0.55) y, si no la
/// entiende, en la clásica.
async fn dispatch(dir: &Path, lua: &str, classic: &str) -> bool {
    for cmd in [format!("dispatch {lua}"), format!("dispatch {classic}")] {
        match command(dir, &cmd).await {
            Ok(r) if r.trim() == "ok" => return true,
            Ok(r) => tracing::debug!("Hyprland no acepta «{cmd}»: {}", r.trim()),
            Err(e) => {
                tracing::debug!("Hyprland: {e}");
                return false;
            }
        }
    }
    false
}

/// Enfoca la ventana de este proceso que tiene `title` y, con `here`, antes la trae al
/// workspace activo (el chat rápido; la ventana principal se queda donde está). GTK pide el foco con `present()`, pero Hyprland puede no dárselo
/// (`focus_on_activate`) y puede abrir la ventana en el workspace donde se lanzó la app; esto
/// se lo pide directamente al compositor. Fuera de Hyprland no hace nada.
pub async fn bring_window(title: &'static str, here: bool) {
    let Some(dir) = hypr_dir() else {
        return;
    };
    // GTK esconde y vuelve a enseñar la ventana en su propio hilo: se le da un respiro para
    // no mover la ventana vieja justo antes de que se vuelva a mapear.
    tokio::time::sleep(Duration::from_millis(150)).await;
    for _ in 0..20 {
        let found = match query(&dir, "j/clients").await {
            Ok(clients) => find_window(&clients, std::process::id(), title),
            Err(e) => {
                tracing::debug!("consultando Hyprland: {e}");
                return;
            }
        };
        if let Some((addr, ws)) = found {
            let active = query(&dir, "j/activeworkspace")
                .await
                .ok()
                .and_then(|w| w["id"].as_i64());
            if let Some(active) = active.filter(|a| here && *a != ws && *a > 0) {
                dispatch(
                    &dir,
                    &format!("hl.dsp.window.move({{ workspace = \"{active}\", window = \"address:{addr}\" }})"),
                    &format!("movetoworkspacesilent {active},address:{addr}"),
                )
                .await;
            }
            dispatch(
                &dir,
                &format!("hl.dsp.focus({{ window = \"address:{addr}\" }})"),
                &format!("focuswindow address:{addr}"),
            )
            .await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_window_matches_pid_and_title() {
        let clients = serde_json::json!([
            {"pid": 7, "title": "omaBOT", "address": "0xaa", "workspace": {"id": 1}},
            {"pid": 8, "title": "omaBOT rápido", "address": "0xbb", "workspace": {"id": 2}},
            {"pid": 7, "title": "omaBOT rápido", "address": "0xcc", "workspace": {"id": 3}},
            {"pid": 7, "title": "otro", "address": "0x1; rm", "workspace": {"id": 4}},
        ]);
        assert_eq!(
            find_window(&clients, 7, "omaBOT rápido"),
            Some(("0xcc".into(), 3))
        );
        assert_eq!(find_window(&clients, 9, "omaBOT rápido"), None);
        // Una dirección rara no llega a la orden.
        assert_eq!(find_window(&clients, 7, "otro"), None);
    }
}
