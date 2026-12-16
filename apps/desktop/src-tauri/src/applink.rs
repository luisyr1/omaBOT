//! Socket de la app (#94): instancia única y enlaces `omabot://`.
//!
//! La primera app que arranca escucha en [`omabot_proto::paths::app_socket_path`]. Por ahí le
//! llegan, una línea cada uno, los enlaces de `omabot rapido`/`omabot abrir` y los de un
//! segundo arranque de la app (`xdg-open omabot://…` lanza `omabot-desktop omabot://…`): ese
//! segundo proceso le pasa el enlace a la primera y sale, así que nunca hay dos ventanas.
//! Contesta `ok` o `error: …`.
//!
//! El socket vive en el directorio de ejecución del usuario (`$XDG_RUNTIME_DIR`, 0700) y se
//! crea con permisos 0600. Lo que llega se lee como un enlace con [`AppLink::parse`]: los
//! destinos desconocidos, los ids raros y los textos con caracteres ocultos se rechazan.

use std::path::PathBuf;
use std::time::Duration;

use omabot_proto::AppLink;
use omabot_transport::{Listener, LocalListener, LocalStream};
use tauri::AppHandle;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader as TokioBufReader};

/// Espera máxima al leer el enlace de quien se conecta.
const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// Enlace de la línea de órdenes de la app: el primer argumento `omabot:…`, o `--rapido`.
pub fn from_args(args: &[String]) -> Option<String> {
    args.iter().find_map(|a| {
        if a == "--rapido" {
            Some(AppLink::Rapido.to_url())
        } else if a
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("omabot:"))
        {
            Some(a.clone())
        } else {
            None
        }
    })
}

/// Escucha en `path` (quitando antes un socket huérfano) y entrega cada enlace a `handle`.
pub fn listen(
    app: AppHandle,
    path: PathBuf,
    handle: impl Fn(&AppHandle, AppLink) -> Result<(), String> + Send + Sync + 'static,
) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Solo llegamos aquí si nadie contestaba: el fichero, si queda, es de una app que murió.
    let _ = std::fs::remove_file(&path);
    // Se enlaza ya, en el arranque (que no corre en el runtime), y se atiende en segundo plano.
    let listener = match tauri::async_runtime::block_on(async { Listener::bind(&path) }) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(path = %path.display(), "sin socket de la app (enlaces omabot://): {e}");
            return;
        }
    };
    tracing::info!(path = %path.display(), "socket de la app a la escucha");
    let handle = std::sync::Arc::new(handle);
    tauri::async_runtime::spawn(async move {
        loop {
            let Ok(stream) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            let app = app.clone();
            let handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                let (read, mut write) = stream.into_split();
                // Una línea, como mucho del tamaño del enlace más largo.
                let mut reader =
                    TokioBufReader::new(read.take(omabot_proto::links::MAX_LINK_LEN as u64 + 2));
                let mut line = String::new();
                let res =
                    match tokio::time::timeout(READ_TIMEOUT, reader.read_line(&mut line)).await {
                        Ok(Ok(_)) => match AppLink::parse(&line) {
                            Ok(link) => handle(&app, link),
                            Err(e) => Err(e.to_string()),
                        },
                        Ok(Err(e)) => Err(format!("no se pudo leer el enlace: {e}")),
                        Err(_) => Err("no ha llegado ningún enlace".into()),
                    };
                if let Err(e) = &res {
                    tracing::info!("enlace rechazado: {e}");
                }
                let out = match res {
                    Ok(()) => "ok\n".to_owned(),
                    Err(e) => format!("error: {}\n", e.replace('\n', " ")),
                };
                let _ = write.write_all(out.as_bytes()).await;
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_args_finds_links() {
        let a = |v: &[&str]| from_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&[]), None);
        assert_eq!(a(&["--rapido"]), Some("omabot://rapido".into()));
        assert_eq!(a(&["x", "OMABOT://bot/a"]), Some("OMABOT://bot/a".into()));
        assert_eq!(a(&["omabo"]), None);
        assert_eq!(a(&["ñññ"]), None);
    }
}
