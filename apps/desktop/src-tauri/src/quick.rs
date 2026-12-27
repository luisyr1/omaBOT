//! Chat rápido (#94): una ventana pequeña, sin bordes y centrada para hablar con el
//! Coordinador (o con el último bot) sin cambiar de workspace. Se abre y se cierra con
//! `omabot rapido` (un `bind` de Hyprland) y con los enlaces `omabot://`; la webview se
//! esconde sola con Esc o al perder el foco.
//!
//! La ventana se crea la primera vez y luego solo se esconde y se vuelve a enseñar: así la
//! respuesta sigue llegando aunque se cierre, y abrirla otra vez es instantáneo.
//!
//! En Wayland la clase (`app_id`) es la de todo el proceso, `omabot`; las reglas de Hyprland
//! distinguen esta ventana por su título, [`TITLE`].

use std::sync::{Arc, Mutex};

use omabot_proto::AppLink;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Etiqueta de la ventana del chat rápido.
pub const LABEL: &str = "rapido";
/// Etiqueta de la ventana principal.
pub const MAIN: &str = "main";
/// Título de la ventana: con él se escriben las reglas de Hyprland.
pub const TITLE: &str = "omaBOT rápido";
/// Tamaño lógico de la ventana.
pub const WIDTH: f64 = 600.0;
pub const HEIGHT: f64 = 440.0;
/// Evento para el chat rápido: se acaba de enseñar (y quizá hay texto que recoger).
pub const EVENT_SHOWN: &str = "omabot:rapido";
const EVENT_CLEAR: &str = "omabot:rapido-limpiar";
/// Evento para la ventana principal: hay un enlace que abrir (`take_link`).
pub const EVENT_LINK: &str = "omabot:link";

/// Texto de un enlace `prompt`, para el compositor del chat rápido. Nunca se envía solo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prefill {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
}

/// Lo que espera a que la webview lo recoja: el texto del chat rápido y el enlace de la
/// ventana principal. La webview lo pide al arrancar y con cada evento, así no se pierde
/// aunque llegue antes de que escuche.
#[derive(Default)]
pub struct Pending {
    prefill: Mutex<Option<Prefill>>,
    link: Mutex<Option<AppLink>>,
    opening: Mutex<Opening>,
}

#[derive(Default)]
struct Opening {
    generation: u64,
    pending: Option<u64>,
}

impl Opening {
    fn cancel(&mut self) {
        self.pending = None;
    }

    fn request(&mut self) -> Option<u64> {
        self.generation = self.generation.checked_add(1)?;
        self.pending = Some(self.generation);
        Some(self.generation)
    }

    fn consume(&mut self, label: &str, generation: u64) -> bool {
        if label != LABEL || self.pending != Some(generation) {
            return false;
        }
        self.pending = None;
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Atiende un enlace `omabot://` (ya validado).
pub fn handle(app: &AppHandle, link: AppLink) -> Result<(), String> {
    tracing::info!(kind = kind(&link), "enlace omabot://");
    match link {
        AppLink::Rapido => toggle(app),
        AppLink::Abrir => {
            show_main(app);
            Ok(())
        }
        AppLink::Prompt { text, bot } => {
            if let Some(p) = app.try_state::<Arc<Pending>>() {
                *lock(&p.prefill) = Some(Prefill { text, bot });
            }
            show(app)
        }
        link @ (AppLink::Bot { .. } | AppLink::Chat { .. } | AppLink::Tarea { .. }) => {
            open_in_main(app, link);
            Ok(())
        }
    }
}

/// Nombre del destino para el log (sin el texto ni los ids).
fn kind(link: &AppLink) -> &'static str {
    match link {
        AppLink::Rapido => "rapido",
        AppLink::Abrir => "abrir",
        AppLink::Prompt { .. } => "prompt",
        AppLink::Bot { .. } => "bot",
        AppLink::Chat { .. } => "chat",
        AppLink::Tarea { .. } => "tarea",
    }
}

/// Abre el chat rápido o, si ya está delante y con el foco, lo esconde.
fn toggle(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(LABEL)
        && w.is_visible().unwrap_or(false)
        && w.is_focused().unwrap_or(false)
    {
        return quick_hide(app.clone());
    }
    show(app)
}

/// Enseña el chat rápido (lo crea la primera vez) y le pide el foco.
fn show(app: &AppHandle) -> Result<(), String> {
    let pending = app.state::<Arc<Pending>>();
    let mut opening = lock(&pending.opening);
    opening.cancel();
    let w = match app.get_webview_window(LABEL) {
        // A la vista pero sin foco (en otro workspace): se esconde y se vuelve a enseñar,
        // así Hyprland la pone en el workspace de ahora en vez de llevarte al suyo.
        Some(w) => {
            w.hide().map_err(|e| e.to_string())?;
            let generation = opening.request().ok_or("generación de apertura agotada")?;
            app.emit_to(LABEL, EVENT_CLEAR, Some(generation.to_string()))
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        None => WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
            .title(TITLE)
            .inner_size(WIDTH, HEIGHT)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .center()
            .focused(true)
            .disable_drag_drop_handler()
            .build()
            .map_err(|e| format!("no se pudo abrir el chat rápido: {e}"))?,
    };
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    let _ = app.emit_to(LABEL, EVENT_SHOWN, ());
    tauri::async_runtime::spawn(crate::hypr::bring_window(TITLE, true));
    Ok(())
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        tauri::async_runtime::spawn(crate::hypr::bring_window("omaBOT", false));
    }
}

/// Lleva un enlace (`bot`, `chat`, `tarea`) a la ventana principal y la enfoca.
fn open_in_main(app: &AppHandle, link: AppLink) {
    if let Some(p) = app.try_state::<Arc<Pending>>() {
        *lock(&p.link) = Some(link);
    }
    show_main(app);
    let _ = app.emit_to(MAIN, EVENT_LINK, ());
}

/// El texto que dejó un enlace `prompt` para el chat rápido (una vez).
#[tauri::command]
pub fn quick_take(pending: State<'_, Arc<Pending>>) -> Option<Prefill> {
    lock(&pending.prefill).take()
}

/// Esconde el chat rápido (Esc, foco perdido o tras enviar «abrir en la app»).
#[tauri::command]
pub fn quick_hide(app: AppHandle) -> Result<(), String> {
    let pending = app.state::<Arc<Pending>>();
    let mut opening = lock(&pending.opening);
    opening.cancel();
    match app.get_webview_window(LABEL) {
        Some(w) => {
            w.hide().map_err(|e| e.to_string())?;
            let _ = app.emit_to(LABEL, EVENT_CLEAR, None::<String>);
            Ok(())
        }
        None => Ok(()),
    }
}

/// Completa únicamente una apertura pendiente de la ventana rápida tras limpiar su vista.
#[tauri::command]
pub fn quick_cleaned(
    window: WebviewWindow,
    generation: String,
    pending: State<'_, Arc<Pending>>,
) -> Result<(), String> {
    let generation = generation.parse::<u64>().map_err(|e| e.to_string())?;
    let mut opening = lock(&pending.opening);
    if !opening.consume(window.label(), generation) {
        return Ok(());
    }
    window.unminimize().map_err(|e| e.to_string())?;
    window.show().map_err(|e| e.to_string())?;
    let _ = window.set_focus();
    let _ = window.emit(EVENT_SHOWN, ());
    tauri::async_runtime::spawn(crate::hypr::bring_window(TITLE, true));
    Ok(())
}

/// «Abrir en la app»: esconde el chat rápido y abre la conversación con ese bot en la
/// ventana principal (sin bot, solo la enfoca).
#[tauri::command]
pub fn quick_open_in_app(app: AppHandle, bot: Option<String>) -> Result<(), String> {
    quick_hide(app.clone())?;
    match bot.filter(|b| !b.is_empty()) {
        Some(id) => open_in_main(&app, AppLink::Bot { id }),
        None => show_main(&app),
    }
    Ok(())
}

/// El enlace pendiente para la ventana principal (una vez).
#[tauri::command]
pub fn take_link(pending: State<'_, Arc<Pending>>) -> Option<AppLink> {
    lock(&pending.link).take()
}

#[cfg(test)]
mod tests {
    use super::{LABEL, Opening};

    #[test]
    fn opening_requires_current_single_use_ack_from_quick_window() {
        let mut opening = Opening::default();
        let first = opening.request().unwrap();
        assert!(!opening.consume("main", first));
        assert_eq!(opening.pending, Some(first));
        assert!(opening.consume(LABEL, first));
        assert!(!opening.consume(LABEL, first));
    }

    #[test]
    fn closing_or_reopening_invalidates_old_ack() {
        let mut opening = Opening::default();
        let first = opening.request().unwrap();
        opening.cancel();
        assert!(!opening.consume(LABEL, first));
        let second = opening.request().unwrap();
        let third = opening.request().unwrap();
        assert!(!opening.consume(LABEL, second));
        assert_eq!(opening.pending, Some(third));
        assert!(opening.consume(LABEL, third));
    }

    #[test]
    fn missing_ack_does_not_consume_request() {
        let mut opening = Opening::default();
        let generation = opening.request().unwrap();
        assert_eq!(opening.pending, Some(generation));
        opening.cancel();
        assert!(!opening.consume(LABEL, generation));
    }
}
