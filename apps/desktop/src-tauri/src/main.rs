// Sin consola extra en Windows en release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tracing_subscriber::EnvFilter;

fn main() {
    let launched = std::time::Instant::now();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    // En Wayland la clase de la ventana (app_id) sale del nombre del programa: «omabot».
    #[cfg(target_os = "linux")]
    glib::set_prgname(Some("omabot"));
    // Si ya había una app, se le pasa el enlace; el error es suyo (un enlace rechazado).
    if let Err(e) = omabot_desktop_lib::run(launched) {
        eprintln!("omabot-desktop: {e}");
        std::process::exit(1);
    }
}
