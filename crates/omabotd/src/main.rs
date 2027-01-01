//! Binario `omabotd` (y `omabotd mcp`, ver `omabotd::mcp`). Logs con `RUST_LOG` (por
//! defecto `info`), redactados, a stderr, a archivo rotado o a journald según
//! `OMABOT_LOG_SINK` (ver `omabotd::logging` y `docs/logging.md`).

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "engine-landlock")
    {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        let error = omabot_engines::launch_landlock(&args);
        eprintln!("No se pudo iniciar el motor con Landlock: {error}");
        return std::process::ExitCode::FAILURE;
    }
    // `omabotd peer-image`: lo ejecuta el gestor de usuario, fuera del servicio, para decirle al
    // daemon qué programa hay detrás de cada conexión.
    #[cfg(target_os = "linux")]
    if std::env::args_os().skip(1).eq(["peer-image"]) {
        return omabotd::serve_peer_images();
    }
    // `omabotd outside-run`: lo ejecuta el gestor de usuario para lanzar fuera del servicio un
    // programa que necesita su setgid.
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "outside-run")
    {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        return omabotd::serve_outside_run(&args);
    }
    // `omabotd confined-run`: ejecuta una orden sin red y sin salir de un worktree.
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "confined-run")
    {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        return omabotd::serve_confined_run(&args);
    }
    // `omabotd mcp --bot <id>`: servidor MCP por stdio que lanzan los motores. Síncrono y sin
    // runtime de tokio, para que arranque al instante. Su log va solo a stderr (lo recoge el
    // motor), también redactado.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--version"] {
        println!("omabotd {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    if let [command, path] = args.as_slice()
        && command == "installation-profile"
    {
        use omabot_proto::ownership::{ReadResult, directory_is_private, parent_is_private, read};
        let path = std::path::Path::new(path);
        if let Ok(ReadResult::Valid(marker)) = read(path)
            && parent_is_private(path).unwrap_or(false)
            && directory_is_private(path).unwrap_or(false)
        {
            println!(
                "{} {}",
                marker.id.simple(),
                omabot_store::latest_schema_version()
            );
            return std::process::ExitCode::SUCCESS;
        }
        eprintln!(
            "La carpeta no tiene una marca válida de omaBOT o no pertenece a tu cuenta. \
             No se modificará. Conserva los datos y comprueba la ruta del perfil."
        );
        return std::process::ExitCode::FAILURE;
    }
    // Lo usa el instalador antes de soltar los cerrojos de un perfil que aún no existe.
    #[cfg(target_os = "linux")]
    if let [command, path, option, id] = args.as_slice()
        && command == "installation-profile"
        && option == "--reservar"
    {
        let reserved = uuid::Uuid::parse_str(id)
            .map_err(anyhow::Error::from)
            .and_then(|id| omabotd::reserve_installation_profile(std::path::Path::new(path), id));
        return match reserved {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("No se pudo reservar el perfil nuevo: {error:#}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if args.first().map(String::as_str) == Some("mcp") {
        omabotd::logging::init_stderr();
        return omabotd::mcp::main(&args[1..]);
    }

    let reload = match omabotd::StartupReload::install() {
        Ok(reload) => reload,
        Err(error) => {
            omabotd::logging::init_stderr();
            tracing::error!(
                event = "daemon_failed",
                "no se pudo instalar SIGHUP: {error}"
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(message) = omabot_proto::paths::take_profile_arg(&args).and_then(|remaining| {
        if omabot_proto::paths::has_profile() && !remaining.is_empty() {
            return Err("uso: omabotd --profile <nombre>".into());
        }
        omabotd::startup_profile::check_worktree().map_err(str::to_owned)
    }) {
        eprintln!("{message}");
        return std::process::ExitCode::FAILURE;
    }

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            omabotd::logging::init_stderr();
            tracing::error!(
                event = "daemon_failed",
                "no se pudo crear el runtime: {error}"
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    let config = match omabotd::Config::load() {
        Ok(config) => config,
        Err(error) => {
            omabotd::logging::init_stderr();
            tracing::error!(event = "daemon_failed", "{error:#}");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(message) = omabotd::profile_isolation::check_paths(&config) {
        eprintln!("{message}");
        return std::process::ExitCode::FAILURE;
    }

    omabot_engines::exclude_daemon_data(&config.data_dir);

    // Todo lo que se escribe en el log pasa por la redacción de secretos (#73).
    omabotd::logging::init();
    // Un pánico deja un informe local en `$XDG_STATE_HOME/omabot/crashes/` (#27).
    omabotd::crash::install();

    match runtime.block_on(run(config, reload)) {
        Ok(()) => {
            tracing::info!(event = "daemon_stopped", "omabotd detenido");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!(event = "daemon_failed", "{e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(config: omabotd::Config, reload: omabotd::StartupReload) -> anyhow::Result<()> {
    tracing::info!(version = omabotd::DAEMON_VERSION, "arrancando omabotd");
    let installation = std::env::var_os("OMABOT_INSTALLATION_ID")
        .map(|value| {
            value
                .to_str()
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| anyhow::anyhow!("identidad de instalación no válida"))
        })
        .transpose()?;
    let daemon = omabotd::Daemon::bind_with_installation(config, installation)?;
    // Solo se prepara la identidad de los apuntes. La recogida espera al primer motor protegido.
    #[cfg(target_os = "linux")]
    if omabotd::engine_landlock_enabled()
        && std::thread::Builder::new()
            .spawn(omabot_engines::LaunchTemp::prepare_recovery_records)
            .is_err()
    {
        tracing::warn!("no se pudo preparar la identidad de los apuntes de engine-tmp");
    }
    tracing::info!(event = "daemon_started", "omabotd escuchando");
    daemon
        .serve_with_reload(shutdown_signal(), Some(reload))
        .await
}

/// Ctrl-C o SIGTERM (lo que envía systemd al parar el servicio).
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = match signal(SignalKind::terminate()) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("sin manejador de SIGTERM: {e}");
            let _ = tokio::signal::ctrl_c().await;
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
