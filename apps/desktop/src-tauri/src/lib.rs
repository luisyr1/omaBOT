//! App de escritorio de omaBOT: una webview (Svelte) que habla con omabotd a través del
//! [`bridge::Bridge`]. Toda la lógica vive en el daemon; aquí solo hay transporte.

#[cfg(target_os = "linux")]
mod agents;
mod applink;
mod autonomy;
mod bridge;
mod close;
#[cfg(any(target_os = "macos", test))]
mod daemon;
mod files;
#[cfg(target_os = "linux")]
#[path = "agents/folder.rs"]
mod folder;
mod google;
mod hypr;
mod library;
#[cfg(target_os = "linux")]
mod logseq;
mod manager;
mod notify;
mod omarchy;
mod preferences;
mod quick;
mod sharing;
mod terminal;
mod update;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use bridge::{Bridge, ConnectionInfo};
use omabot_proto::{Bot, BotStateEntry, Channel, ErrorCode, Message, Plugin, Reply, Request};
use serde::Serialize;
use tauri::{Emitter, Manager, State};

type BridgeState<'a> = State<'a, Arc<Bridge>>;

struct Startup {
    launched: Instant,
    bridge_started: AtomicBool,
}

/// La ventana continúa también si está oculta o vence el plazo sin fotogramas.
#[tauri::command]
fn startup_frame(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    startup: State<'_, Startup>,
    bridge: BridgeState<'_>,
    cached: bool,
    frame: bool,
) {
    let elapsed_ms = startup.launched.elapsed().as_secs_f64() * 1_000.0;
    if frame {
        tracing::info!(
            event = "app_startup_frame",
            window = window.label(),
            elapsed_ms,
            cached,
            "esqueleto de escritorio listo tras un fotograma"
        );
    } else {
        tracing::info!(
            event = "app_startup_without_frame",
            window = window.label(),
            elapsed_ms,
            cached,
            "continúa el arranque sin confirmar un fotograma visible"
        );
    }
    if startup.bridge_started.swap(true, Ordering::AcqRel) {
        return;
    }
    let connections = app.clone();
    tauri::async_runtime::spawn(Arc::clone(bridge.inner()).run(
        move |info| {
            let _ = connections.emit("omabot:connection", info);
        },
        move |event| {
            if let Err(e) = app.emit("omabot:event", event) {
                tracing::warn!("no se pudo reenviar el evento a la webview: {e}");
            }
        },
    ));
}

fn unexpected(reply: Reply) -> String {
    format!("respuesta inesperada de omabotd: {reply:?}")
}

/// `false` si la ventana está en un workspace oculto (solo se sabe en Hyprland).
#[tauri::command]
fn visibility(vis: State<'_, Arc<hypr::Visibility>>) -> bool {
    vis.get()
}

#[tauri::command]
fn connection(bridge: BridgeState<'_>) -> ConnectionInfo {
    bridge.info()
}

/// Estado del daemon tal cual lo devuelve (`Reply::Status`).
#[tauri::command]
async fn status(bridge: BridgeState<'_>) -> Result<Reply, String> {
    match bridge.request(Request::Status).await? {
        r @ Reply::Status { .. } => Ok(r),
        r => Err(unexpected(r)),
    }
}

#[tauri::command]
async fn list_bots(bridge: BridgeState<'_>) -> Result<Vec<Bot>, String> {
    match bridge.request(Request::ListBots).await? {
        Reply::Bots { bots } => Ok(bots),
        r => Err(unexpected(r)),
    }
}

#[tauri::command]
async fn list_channels(bridge: BridgeState<'_>) -> Result<Vec<Channel>, String> {
    match bridge.request(Request::ListChannels).await? {
        Reply::Channels { channels } => Ok(channels),
        r => Err(unexpected(r)),
    }
}

#[tauri::command]
async fn list_messages(
    bridge: BridgeState<'_>,
    channel: String,
    limit: Option<u32>,
) -> Result<Vec<Message>, String> {
    match bridge
        .request(Request::ListMessages { channel, limit })
        .await?
    {
        Reply::Messages { messages, .. } => Ok(messages),
        r => Err(unexpected(r)),
    }
}

#[tauri::command]
async fn bot_states(bridge: BridgeState<'_>) -> Result<Vec<BotStateEntry>, String> {
    match bridge.request(Request::BotStates).await? {
        Reply::BotStates { states } => Ok(states),
        r => Err(unexpected(r)),
    }
}

/// Petición genérica: la webview manda una [`Request`] del protocolo y recibe la [`Reply`].
/// Un `Reply::Error` se devuelve como error (con su mensaje, ya en castellano).
/// Las claves y tokens pasan por aquí hacia omabotd y no se registran en ningún log.
#[tauri::command]
async fn request(bridge: BridgeState<'_>, req: Request) -> Result<Reply, String> {
    match bridge.request(req).await? {
        Reply::Error { message, .. } => Err(message),
        r => Ok(r),
    }
}

#[tauri::command]
async fn request_structured(
    bridge: BridgeState<'_>,
    req: Request,
) -> Result<Reply, bridge::RequestError> {
    bridge.request_structured(req).await
}

/// Solo altas. Un BadRequest de SavePlugin valida antes de escribir en el llavero o SQLite.
/// Devuelve None para ese rechazo confirmado, sin trasladar el mensaje ni el token a la vista.
#[tauri::command]
async fn save_guide_forge(bridge: BridgeState<'_>, req: Request) -> Result<Option<Plugin>, String> {
    if !matches!(
        &req,
        Request::SavePlugin {
            id: None,
            clear_token: false,
            ..
        }
    ) {
        return Ok(None);
    }
    match bridge.request_reply(req).await {
        Ok(Reply::Plugin { plugin }) => Ok(Some(plugin)),
        Ok(Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }) => Ok(None),
        _ => Err("No se pudo confirmar el alta de la forja.".into()),
    }
}

#[derive(Serialize)]
struct Accepted {
    message_id: String,
    channel_id: String,
    bot_id: String,
    reply_id: String,
    /// En un chat de grupo, quién responde directamente y con qué id (vacío si solo uno).
    responders: Vec<omabot_proto::Responder>,
    /// Bot ocupado (#357): `started` (turno propio), `queued`, `steered` o `stopped` (era
    /// una frase de parar: se ha parado al bot y no hay mensaje).
    delivery: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Los argumentos del comando de Tauri, uno por campo.
async fn send_message(
    bridge: BridgeState<'_>,
    channel: String,
    text: String,
    attachments: Option<Vec<omabot_proto::AttachmentId>>,
    mode: Option<omabot_proto::SendMode>,
    in_reply_to: Option<omabot_proto::MessageId>,
    client_id: Option<String>,
    effort: Option<String>,
) -> Result<Accepted, String> {
    match bridge
        .request(Request::SendMessage {
            in_reply_to,
            client_id,
            channel,
            text,
            attachments: attachments.unwrap_or_default(),
            mode: mode.unwrap_or_default(),
            effort,
        })
        .await?
    {
        Reply::MessageAccepted {
            message_id,
            channel_id,
            bot_id,
            reply_id,
            responders,
            delivery,
            note,
        } => Ok(Accepted {
            message_id: message_id.to_string(),
            channel_id: channel_id.to_string(),
            bot_id: bot_id.to_string(),
            reply_id: reply_id.to_string(),
            responders,
            delivery: match delivery {
                omabot_proto::Delivery::Started => "started",
                omabot_proto::Delivery::Queued => "queued",
                omabot_proto::Delivery::Steered => "steered",
            },
            note,
        }),
        Reply::TurnsCancelled { .. } => Ok(Accepted {
            message_id: String::new(),
            channel_id: String::new(),
            bot_id: String::new(),
            reply_id: String::new(),
            responders: Vec::new(),
            delivery: "stopped",
            note: None,
        }),
        // «/compactar» guarda un aviso, no abre un turno de chat.
        Reply::ContextCompaction { message } => Ok(Accepted {
            message_id: message.id.to_string(),
            channel_id: message.channel_id.to_string(),
            bot_id: String::new(),
            reply_id: String::new(),
            responders: Vec::new(),
            delivery: "stopped",
            note: Some("Contexto compactado. Puedes ver el resumen en el chat.".into()),
        }),
        // «/reanudar» (#358).
        Reply::SchedulerResumed { was_paused } => Ok(Accepted {
            message_id: String::new(),
            channel_id: String::new(),
            bot_id: String::new(),
            reply_id: String::new(),
            responders: Vec::new(),
            delivery: "stopped",
            note: Some(
                if was_paused {
                    "Rutinas y rondas reanudadas."
                } else {
                    "Las rutinas y las rondas no estaban en pausa."
                }
                .into(),
            ),
        }),
        // Frase de parar (#358): `note` lleva el resumen de lo que se paró.
        Reply::Stopped { stop } => Ok(Accepted {
            message_id: String::new(),
            channel_id: String::new(),
            bot_id: String::new(),
            reply_id: String::new(),
            responders: Vec::new(),
            delivery: "stopped",
            note: Some(stop.describe()),
        }),
        r => Err(unexpected(r)),
    }
}

/// Abre una URL de la forja (issue, PR) en el navegador del sistema. Solo `http` y `https`.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.contains(char::is_whitespace)
    {
        return Err("solo se abren URL http(s)".into());
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(opener)
        .arg(&url)
        .spawn()
        .map_err(|e| format!("no se pudo abrir {url}: {e}"))?;
    // Que no quede un proceso zombi.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Arranca la app. Si ya hay una en marcha, le pasa el enlace de la línea de órdenes (o
/// `omabot://abrir`, que enfoca su ventana) y vuelve sin abrir otra (#94); el error es el de
/// la otra app al recibir el enlace.
pub fn run(launched: Instant) -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch_link = applink::from_args(&args);
    let app_socket = omabot_proto::paths::app_socket_path();
    let url = launch_link
        .clone()
        .unwrap_or_else(|| omabot_proto::AppLink::Abrir.to_url());
    match omabot_proto::links::forward_to_app(&app_socket, &url) {
        omabot_proto::links::Forward::NoApp => {}
        omabot_proto::links::Forward::Done(Ok(())) => {
            tracing::info!("ya había una app de omaBOT: le paso el enlace y salgo");
            return Ok(());
        }
        omabot_proto::links::Forward::Done(Err(e)) => return Err(e),
    }
    let socket = omabot_proto::paths::socket_path();
    // Se conserva hasta salir: mientras tanto no se abre otra (ver `daemon`).
    #[cfg(target_os = "macos")]
    let Some(_instance) = daemon::sole_instance(
        &daemon::instance_lock(&socket),
        daemon::INSTANCE_WAIT,
        || match omabot_proto::links::forward_to_app(&app_socket, &url) {
            omabot_proto::links::Forward::NoApp => None,
            omabot_proto::links::Forward::Done(done) => Some(done),
        },
    )?
    else {
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    let listening = app_socket.clone();
    let mut context = tauri::generate_context!();
    preferences::configure(context.config_mut(), &socket);
    tracing::info!(socket = %socket.display(), "arrancando omabot-desktop");
    #[cfg(target_os = "macos")]
    let daemon = daemon::Bundled::default();
    #[cfg(target_os = "macos")]
    if let Ok(app) = std::env::current_exe() {
        daemon.start(&app, &socket);
    }
    let manager = manager::Manager::new(socket.clone());
    let google = google::Google::new(socket.clone());
    let autonomy = autonomy::Autonomy::new(socket.clone());
    let bridge = Bridge::new(socket);
    let vis = Arc::new(hypr::Visibility::new());
    let pending = Arc::new(quick::Pending::default());
    let builder = tauri::Builder::default();
    #[cfg(target_os = "linux")]
    let builder = builder.manage(agents::ReadingNow::default());
    builder
        .manage(bridge)
        .manage(manager)
        .manage(google)
        .manage(autonomy)
        .manage(Startup {
            launched,
            bridge_started: AtomicBool::new(false),
        })
        .manage(vis.clone())
        .manage(pending)
        .manage(library::LibraryExports::default())
        .setup(move |app| {
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(hypr::watch(handle.clone(), vis));
            if let Some(w) = app.get_webview_window(quick::MAIN) {
                let _ = w.set_title("omaBOT");
            }
            applink::listen(handle.clone(), app_socket, quick::handle);
            // Arrancada por un enlace (`omabot rapido` sin app abierta, `xdg-open omabot://…`).
            if let Some(url) = launch_link {
                match omabot_proto::AppLink::parse(&url) {
                    Ok(link) => {
                        if let Err(e) = quick::handle(&handle, link) {
                            tracing::warn!("{e}");
                        }
                    }
                    Err(e) => tracing::info!("enlace rechazado: {e}"),
                }
            }
            Ok(())
        })
        // Cerrar la ventana principal cierra la app aunque el chat rápido siga escondido;
        // cerrar el chat rápido (Super+W) solo lo esconde.
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } if window.label() == quick::LABEL => {
                api.prevent_close();
                let _ = quick::quick_hide(window.app_handle().clone());
            }
            tauri::WindowEvent::CloseRequested { .. } if window.label() == quick::MAIN => {
                close::watch(window);
            }
            tauri::WindowEvent::Destroyed if window.label() == quick::MAIN => {
                #[cfg(target_os = "linux")]
                omarchy::stop(None);
                window.state::<library::LibraryExports>().clean();
                window.state::<manager::Manager>().cancel();
                window.app_handle().exit(0);
            }
            #[cfg(target_os = "linux")]
            tauri::WindowEvent::Destroyed => omarchy::stop(Some(window.label())),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            update::check_update,
            #[cfg(unix)]
            update::operation::update_profile,
            #[cfg(unix)]
            update::operation::run_update,
            omarchy::omarchy_theme,
            omarchy::omarchy_epoch,
            omarchy::omarchy_follow,
            startup_frame,
            connection,
            visibility,
            status,
            list_bots,
            list_channels,
            list_messages,
            bot_states,
            send_message,
            request,
            request_structured,
            save_guide_forge,
            manager::password_manager,
            #[cfg(target_os = "linux")]
            agents::agents_detect,
            #[cfg(target_os = "linux")]
            logseq::logseq_tasks,
            #[cfg(target_os = "linux")]
            logseq::logseq_choose_folder,
            #[cfg(target_os = "linux")]
            agents::agents_read,
            #[cfg(target_os = "linux")]
            agents::agents_cancel,
            #[cfg(target_os = "linux")]
            agents::agents_create,
            #[cfg(target_os = "linux")]
            agents::agents_undo,
            google::google_account,
            autonomy::bot_autonomy,
            sharing::save_template,
            sharing::save_external_draft,
            open_url,
            notify::notify,
            terminal::open_terminal,
            files::upload_attachment,
            files::attachment_bytes,
            library::bot_library_bytes,
            library::open_bot_library_file,
            library::open_attachment,
            files::paste_clipboard_image,
            quick::quick_take,
            quick::quick_hide,
            quick::quick_cleaned,
            quick::quick_open_in_app,
            quick::take_link
        ])
        .build(context)
        .expect("error al arrancar la app de omaBOT")
        .run(move |_, _event| {
            #[cfg(target_os = "macos")]
            if matches!(_event, tauri::RunEvent::Exit) {
                // Quien abra omaBOT ahora espera en vez de pasarle el enlace a una app que se va.
                let _ = std::fs::remove_file(&listening);
                daemon.stop();
            }
            #[cfg(target_os = "linux")]
            if matches!(_event, tauri::RunEvent::Exit) {
                omarchy::stop(None);
            }
        });
    Ok(())
}
