//! Cerrar la ventana aunque la página se haya congelado (#1573). Con un borrador pendiente la página
//! escucha el cierre, y entonces Tauri no cierra por su cuenta: espera a que ella lo haga. Una página
//! que no contesta puede estar solo ocupada, y ese borrador quizá solo esté en su memoria: el primer
//! intento nunca la destruye. Si la persona insiste y sigue sin contestar, se cierra.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::Manager;

/// Lo que se espera a que la página dé señales de vida antes de hacer caso al segundo intento.
const LIMIT: Duration = Duration::from_secs(5);

/// Desde cuándo hay una pregunta a la página sin contestar.
static WAITING: Mutex<Option<Instant>> = Mutex::new(None);

/// Se llama en cada intento de cerrar la ventana principal.
pub fn watch(window: &tauri::Window) {
    if insists(&WAITING, Instant::now(), LIMIT) {
        tracing::warn!("la página no responde y se insiste en cerrar: se cierra la ventana");
        if let Err(e) = window.destroy() {
            tracing::warn!("no se pudo cerrar la ventana: {e}");
        }
        return;
    }
    let (app, label) = (window.app_handle().clone(), window.label().to_owned());
    // En otra tarea: la pregunta llega a la página detrás del aviso de cierre, no delante.
    tauri::async_runtime::spawn(async move {
        // Sin nada pendiente la ventana ya se ha cerrado sola.
        let Some(page) = app.get_webview_window(&label) else {
            return;
        };
        if let Err(e) = page.eval_with_callback("1", |reply| answered(&WAITING, &reply)) {
            tracing::debug!("no se pudo preguntar a la página: {e}");
        }
    });
}

/// ¿Es otro intento con una pregunta que lleva al menos `limit` sin contestar? Si no la hay, empieza.
fn insists(waiting: &Mutex<Option<Instant>>, now: Instant, limit: Duration) -> bool {
    let mut since = waiting.lock().unwrap_or_else(PoisonError::into_inner);
    now.duration_since(*since.get_or_insert(now)) >= limit
}

/// La página ha contestado: está viva y manda ella. Si su proceso ha caído, la respuesta llega vacía.
fn answered(waiting: &Mutex<Option<Instant>>, reply: &str) {
    if !reply.is_empty() {
        *waiting.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_attempt_never_closes_and_insisting_does() {
        let (waiting, start) = (Mutex::new(None), Instant::now());
        assert!(!insists(&waiting, start, LIMIT));
        assert!(!insists(&waiting, start + LIMIT / 2, LIMIT), "doble clic");
        assert!(insists(&waiting, start + LIMIT, LIMIT));
    }

    #[test]
    fn a_page_that_answers_late_keeps_the_window_open() {
        let (waiting, start) = (Mutex::new(None), Instant::now());
        assert!(!insists(&waiting, start, LIMIT));
        // Estaba ocupada: contesta pasado el límite, antes de que nadie insista.
        answered(&waiting, "1");
        assert!(!insists(&waiting, start + LIMIT * 3, LIMIT));
    }

    #[test]
    fn a_crashed_page_does_not_count_as_alive() {
        let (waiting, start) = (Mutex::new(None), Instant::now());
        assert!(!insists(&waiting, start, LIMIT));
        answered(&waiting, "");
        assert!(insists(&waiting, start + LIMIT, LIMIT));
    }
}
