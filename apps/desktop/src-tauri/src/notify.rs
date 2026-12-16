//! Avisos de escritorio (#93) por `notify-send` (D-Bus `org.freedesktop.Notifications`; en
//! Omarchy los pinta mako, que también decide el «no molestar» con sus modos).
//!
//! La webview decide cuándo avisar (solo con la ventana sin foco, con límite de frecuencia y
//! si la persona no los ha apagado) y manda el texto, que ya viene redactado del daemon. Aquí
//! se limpia otra vez: una línea, sin caracteres de control, con el marcado de mako escapado
//! y recortado. «Abrir» reutiliza la navegación de un enlace `omabot://chat/…` si hay
//! un canal inequívoco. Si no, envía [`EVENT_OPEN`] con la clave de la bandeja.

use std::process::{Command, Stdio};

use omabot_proto::AppLink;
use tauri::{AppHandle, Emitter, Manager};

/// Evento Tauri con la clave del elemento de la bandeja que hay que abrir.
pub const EVENT_OPEN: &str = "omabot:open-attention";

/// Largo máximo del título y del cuerpo de un aviso (caracteres).
pub const MAX_TITLE: usize = 80;
pub const MAX_BODY: usize = 240;

/// Una línea, sin caracteres de control, con `&`, `<` y `>` escapados (mako interpreta
/// marcado Pango en el cuerpo) y como mucho `max` caracteres visibles (con «…»).
pub fn clean(text: &str, max: usize) -> String {
    let mut flat = String::with_capacity(text.len().min(max * 4));
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !flat.is_empty();
            continue;
        }
        if space {
            flat.push(' ');
            space = false;
        }
        flat.push(c);
    }
    let clipped: String = if flat.chars().count() > max {
        let mut s: String = flat.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    } else {
        flat
    };
    clipped
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn urgency(u: &str) -> &'static str {
    match u {
        "low" => "low",
        "critical" => "critical",
        _ => "normal",
    }
}

/// Argumentos de `notify-send` (sin el programa).
pub fn args(title: &str, body: &str, urgency_level: &str, with_action: bool) -> Vec<String> {
    let mut a = vec![
        "--app-name=omaBOT".to_owned(),
        format!("--urgency={}", urgency(urgency_level)),
        // Un aviso nuevo de omaBOT sustituye al anterior en lugar de apilarse.
        "--hint=string:x-canonical-private-synchronous:omabot".to_owned(),
    ];
    if with_action {
        // Mako invoca «default» al pulsar el cuerpo. Otros servidores muestran «Abrir».
        a.push("--action=default=Abrir".to_owned());
        a.push("--action=open=Abrir".to_owned());
        a.push("--wait".to_owned());
    }
    a.push("--".to_owned());
    a.push(clean(title, MAX_TITLE));
    a.push(clean(body, MAX_BODY));
    a
}

/// Solo pulsar el aviso o «Abrir» solicita navegación (nunca cerrarlo o descartarlo).
fn open_action(out: &[u8]) -> bool {
    matches!(String::from_utf8_lossy(out).trim(), "default" | "open")
}

fn chat_link(channel_id: &str) -> Option<AppLink> {
    let url = AppLink::Chat {
        id: channel_id.to_owned(),
    }
    .to_url();
    AppLink::parse(&url).ok()
}

/// Manda un aviso de escritorio. Falla si no hay `notify-send`.
#[tauri::command]
pub fn notify(
    app: AppHandle,
    title: String,
    body: String,
    key: String,
    urgency: Option<String>,
    channel_id: Option<String>,
) -> Result<(), String> {
    let level = urgency.unwrap_or_default();
    let child = Command::new("notify-send")
        .args(args(&title, &body, &level, true))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("no se pudo lanzar notify-send: {e}"))?;
    // Espera en otro hilo a que se cierre o se pulse «Abrir» (`--wait`).
    std::thread::spawn(move || {
        let Ok(out) = child.wait_with_output() else {
            return;
        };
        if !out.status.success() {
            // Un notify-send sin acciones: el aviso, sin botón.
            let _ = Command::new("notify-send")
                .args(args(&title, &body, &level, false))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            return;
        }
        if open_action(&out.stdout) {
            if let Some(link) = channel_id.as_deref().and_then(chat_link) {
                let _ = crate::quick::handle(&app, link);
                return;
            }
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
            let _ = app.emit(EVENT_OPEN, key);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_flattens_escapes_and_clips() {
        assert_eq!(clean("  hola\n\tmundo\u{7}  ", 80), "hola mundo");
        assert_eq!(clean("<b>a & b</b>", 80), "&lt;b&gt;a &amp; b&lt;/b&gt;");
        let long = "x".repeat(MAX_BODY * 2);
        let out = clean(&long, MAX_BODY);
        assert_eq!(out.chars().count(), MAX_BODY);
        assert!(out.ends_with('…'));
        // Recorta por caracteres, no por bytes.
        assert_eq!(clean("ñañañaña", 4), "ñañ…");
    }

    #[test]
    fn click_opens_only_a_valid_chat() {
        assert!(open_action(b"default\n"));
        assert!(open_action(b"open\n"));
        assert!(!open_action(b""));
        assert!(!open_action(b"close\n"));
        let link = chat_link("equipo").unwrap();
        assert_eq!(link.to_url(), "omabot://chat/equipo");
        assert_eq!(chat_link("equipo/otro"), None);
    }

    #[test]
    fn args_put_text_after_double_dash() {
        let a = args("-t", "--help", "critical", true);
        let dd = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(&a[dd + 1..], ["-t", "--help"]);
        assert!(a.contains(&"--urgency=critical".to_owned()));
        assert!(a.contains(&"--action=default=Abrir".to_owned()));
        assert!(a.contains(&"--action=open=Abrir".to_owned()));
        let a = args("t", "b", "lo que sea", false);
        assert!(a.contains(&"--urgency=normal".to_owned()));
        assert!(!a.iter().any(|x| x.starts_with("--action")));
    }
}
