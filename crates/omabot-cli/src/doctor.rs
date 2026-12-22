//! `omabot doctor [--json] [--detalle]`: diagnóstico del entorno (#26).
//!
//! Empieza por una conclusión ([`conclude`]): «Listo para usar» o el primer paso que falta.
//! La CLI mira lo que solo ve ella (el socket, la versión de protocolo y la sesión gráfica en
//! la que corre la app) y le pide al daemon el resto con `doctor` (datos, base de datos,
//! motores, forjas, repositorios, log, llavero…). Sale con 1 si falla algo crítico. `--json`
//! imprime un [`DoctorReport`] estable para la app.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use omabot_proto::{
    DOCTOR_FORGE_ACCOUNT_PREFIX, DoctorCheck, DoctorConclusion, DoctorFrontEngine,
    DoctorModelStatus, DoctorReport, DoctorStatus, EngineStatus, Reply, Request,
    transport::LocalStream, version::CLIENT_PROTOCOL_VERSION,
};

use crate::{Conn, Res};

/// Plazo de cada respuesta del daemon (las forjas tienen 10 s cada una en el daemon).
const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn run(args: &[String]) -> Res<()> {
    let (mut json, mut detailed) = (false, false);
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--detalle" => detailed = true,
            _ => return Err("uso: omabot doctor [--json] [--detalle]".into()),
        }
    }
    if !json {
        eprintln!("Comprobando el entorno (motores y forjas pueden tardar unos segundos)…");
    }
    let report = collect(connect(), &Session::from_env(), true).report;
    write_report(&report, json, detailed, io::stdout().lock()).map_err(|e| e.to_string())?;
    if report.ok {
        Ok(())
    } else {
        Err("doctor: falla alguna comprobación crítica (✗)".into())
    }
}

pub(crate) fn connect() -> io::Result<LocalStream> {
    LocalStream::connect(&omabot_proto::paths::socket_path())
}

/// Variables de la sesión gráfica (dobles en los tests).
pub(crate) struct Session {
    pub wayland: bool,
    pub x11: bool,
    pub hyprland: Option<String>,
    pub runtime_dir: Option<PathBuf>,
    /// `PATH` de la sesión, para buscar herramientas de escritorio.
    pub path: Option<std::ffi::OsString>,
}

impl Session {
    pub(crate) fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Self {
            wayland: var("WAYLAND_DISPLAY").is_some(),
            x11: var("DISPLAY").is_some(),
            hyprland: var("HYPRLAND_INSTANCE_SIGNATURE"),
            runtime_dir: var("XDG_RUNTIME_DIR").map(PathBuf::from),
            path: std::env::var_os("PATH"),
        }
    }
}

/// Lo recogido: el informe, la conexión (si la hay, para seguir pidiendo cosas) y la versión
/// del daemon.
pub(crate) struct Collected {
    pub report: DoctorReport,
    pub conn: Option<Conn>,
    pub daemon_version: Option<String>,
}

pub(crate) fn collect(
    socket: io::Result<LocalStream>,
    session: &Session,
    include_forge_accounts: bool,
) -> Collected {
    let mut checks = Vec::new();
    let mut front_engine = None;
    let (conn, daemon_version) = daemon_checks(
        socket,
        &mut checks,
        &mut front_engine,
        include_forge_accounts,
    );
    checks.push(session_check(session));
    checks.push(notify_check(session));
    checks.push(deep_links_check(session));
    let conclusion = Some(conclude(&checks, front_engine.as_ref()));
    Collected {
        report: DoctorReport {
            front_engine,
            conclusion,
            ..DoctorReport::new(checks)
        },
        conn,
        daemon_version,
    }
}

/// Comprobaciones sin las que no se puede ni hablar con los bots, por orden: daemon y base.
const BASE_CHECKS: [&str; 5] = [
    "daemon",
    "protocol",
    "daemon_doctor",
    "data_dir",
    "database",
];
const SERVICE_GUIDE: &str = "docs/servicio.md";
const CORE_GUIDE: &str = "docs/nucleo.md";

fn missing_step(
    blocker: &str,
    detail: impl Into<String>,
    next_step: Option<String>,
    guide: Option<&str>,
) -> DoctorConclusion {
    DoctorConclusion {
        ready: false,
        title: "Falta un paso".into(),
        detail: detail.into(),
        next_step,
        guide: guide.map(str::to_owned),
        blocker: Some(blocker.into()),
    }
}

/// Conclusión para empezar a usar omaBOT: solo el primer bloqueo, por orden (daemon, base,
/// motor del bot principal y, si ese motor guarda una clave, el llavero). Lo demás (motores
/// que ese bot no usa, forjas, enlaces `omabot://`…) se queda en el detalle.
fn conclude(checks: &[DoctorCheck], front: Option<&DoctorFrontEngine>) -> DoctorConclusion {
    let failed = |id: &str| {
        checks
            .iter()
            .find(|c| c.id == id && c.status == DoctorStatus::Failed)
    };
    if let Some(c) = BASE_CHECKS.iter().find_map(|id| failed(id)) {
        return missing_step(
            &c.id,
            &c.detail,
            c.suggestion.clone(),
            (c.id == "daemon").then_some(SERVICE_GUIDE),
        );
    }
    let Some(front) = front else {
        return missing_step(
            "engine",
            "omabotd no ha indicado qué motor usa el bot principal.",
            Some(
                "Actualiza omabotd, reinícialo con `systemctl --user restart omabotd` y repite `omabot doctor`."
                    .into(),
            ),
            Some(SERVICE_GUIDE),
        );
    };
    // Sin llavero no se puede guardar ni leer la clave: va antes que pedirla o probarla.
    if front.uses_keyring
        && let Some(c) = failed("keyring")
    {
        return missing_step(
            &c.id,
            format!(
                "{} guarda su clave en el llavero. {}",
                front.display_name, c.detail
            ),
            c.suggestion.clone(),
            Some(CORE_GUIDE),
        );
    }
    if let Some(conclusion) = engine_blocker(checks, front) {
        return conclusion;
    }
    let mut detail = if front.kind == "cli" {
        format!(
            "{} usa {}, con la sesión iniciada.",
            front.bot, front.display_name
        )
    } else {
        format!("{} usa {}, que responde.", front.bot, front.display_name)
    };
    if checks
        .iter()
        .any(|c| c.critical && c.status == DoctorStatus::Failed)
    {
        detail.push_str(" Hay otros fallos (✗) en el detalle que conviene arreglar.");
    }
    DoctorConclusion {
        ready: true,
        title: "Listo para usar".into(),
        detail,
        next_step: None,
        guide: None,
        blocker: None,
    }
}

/// Qué le falta al motor del bot principal, si le falta algo.
fn engine_blocker(checks: &[DoctorCheck], front: &DoctorFrontEngine) -> Option<DoctorConclusion> {
    let DoctorFrontEngine {
        bot, display_name, ..
    } = front;
    let id = format!("engine.{}", front.engine);
    let api = front.kind == "api";
    let bot_settings = format!("Ajustes → Bots y permisos → {bot}");
    let engine_settings = "Ajustes → Motores → Modelos";
    let choose_engine = format!("En la app, abre {bot_settings} y elige un motor.");

    if front.engine.is_empty() {
        return Some(missing_step(
            "engine",
            format!("{bot} no tiene un motor asignado."),
            Some(choose_engine),
            None,
        ));
    }
    if front.engine == "fake" {
        // Elegir motor solo sirve si ya hay alguno preparado; si no, antes toca prepararlo.
        let usable = checks
            .iter()
            .any(|c| c.id.starts_with("engine.") && c.status == DoctorStatus::Ok);
        let prepare = checks
            .iter()
            .find(|c| c.id == "engine.default")
            .and_then(|c| c.suggestion.clone());
        return Some(missing_step(
            "engine.default",
            format!("{bot} usa el motor de pruebas, que solo da respuestas simuladas."),
            if usable {
                Some(choose_engine)
            } else {
                prepare.or(Some(choose_engine))
            },
            Some(SERVICE_GUIDE),
        ));
    }

    let (detail, step, guide) = match &front.status {
        EngineStatus::Ready => match front.model {
            DoctorModelStatus::Optional | DoctorModelStatus::Selected => return None,
            DoctorModelStatus::NotSelected => (
                format!("{bot} usa {display_name}, pero no tiene un modelo elegido."),
                format!("En la app, abre {bot_settings} y elige un modelo."),
                None,
            ),
            DoctorModelStatus::NotAvailable => (
                format!("{display_name} responde, pero no tiene el modelo que necesita {bot}."),
                format!(
                    "Descarga un modelo en {display_name} y selecciónalo en {bot_settings}."
                ),
                None,
            ),
        },
        EngineStatus::NotInstalled => (
            format!("{bot} usa {display_name}, que no está instalado o configurado."),
            front.next_step.clone().unwrap_or(choose_engine),
            Some(SERVICE_GUIDE),
        ),
        EngineStatus::NeedsLogin => (
            format!("{bot} usa {display_name}, que no tiene la sesión iniciada."),
            front.next_step.clone().unwrap_or_else(|| {
                format!("En una terminal, inicia sesión en la CLI de {display_name}.")
            }),
            Some(SERVICE_GUIDE),
        ),
        EngineStatus::Broken { detail } => (
            format!("{bot} usa {display_name}, que no funciona: {detail}"),
            match front.engine.as_str() {
                "ollama" => format!(
                    "Arranca Ollama (`ollama serve`) o revisa su dirección en {engine_settings}."
                ),
                _ if api => format!(
                    "En la app, abre {engine_settings}, revisa {display_name} y pulsa «Probar conexión»."
                ),
                _ => front.next_step.clone().unwrap_or_else(|| {
                    format!("En una terminal, ejecuta la CLI de {display_name} con `--version` y corrige el error.")
                }),
            },
            (!api).then_some(SERVICE_GUIDE),
        ),
        EngineStatus::NeedsApiKey => (
            format!("{bot} usa {display_name}, que necesita una clave de API."),
            format!(
                "En la app, abre {engine_settings}, pega la clave de {display_name} y pulsa «Probar conexión»."
            ),
            None,
        ),
        EngineStatus::Unchecked if api => (
            format!("{bot} usa {display_name}, con la conexión sin comprobar."),
            format!(
                "En la app, abre {engine_settings}, revisa {display_name} y pulsa «Probar conexión»."
            ),
            None,
        ),
        EngineStatus::Unchecked => (
            format!(
                "{bot} usa {display_name}, con la sesión sin comprobar: no se sabe si funciona."
            ),
            format!(
                "Comprueba la sesión en la CLI de {display_name} y escribe a {bot} en la app: si responde, funciona."
            ),
            Some(SERVICE_GUIDE),
        ),
    };
    let mut conclusion = missing_step(&id, detail, Some(step), guide);
    // Estas CLI no dicen si hay sesión: si no falla nada más, solo queda probarlas.
    if front.status == EngineStatus::Unchecked
        && matches!(
            front.engine.as_str(),
            "grok" | "hermes" | "opencode" | "acp"
        )
        && !checks
            .iter()
            .any(|c| c.critical && c.status == DoctorStatus::Failed)
    {
        conclusion.title = "Casi listo".into();
    }
    Some(conclusion)
}

fn daemon_checks(
    socket: io::Result<LocalStream>,
    checks: &mut Vec<DoctorCheck>,
    front_engine: &mut Option<DoctorFrontEngine>,
    include_forge_accounts: bool,
) -> (Option<Conn>, Option<String>) {
    let (stream, connection_error) = match socket {
        Ok(stream) => (Some(stream), None),
        Err(error) => (None, Some(error)),
    };
    let Some(mut conn) = stream.and_then(|stream| {
        stream.set_read_timeout(Some(TIMEOUT)).ok()?;
        stream.set_write_timeout(Some(TIMEOUT)).ok()?;
        Conn::from_stream(stream).ok()
    }) else {
        let (detail, suggestion) = daemon_connection_advice(connection_error);
        checks.push(check(
            "daemon",
            DoctorStatus::Failed,
            true,
            detail,
            Some(suggestion),
        ));
        return (None, None);
    };
    checks.push(check(
        "daemon",
        DoctorStatus::Ok,
        true,
        "omabotd responde en su socket.",
        None,
    ));
    let daemon_version = match conn.request(Request::Hello {
        protocol_version: CLIENT_PROTOCOL_VERSION,
        client: "omabot-doctor".into(),
        client_version: Some(env!("CARGO_PKG_VERSION").into()),
    }) {
        Ok(Reply::Hello {
            protocol_version,
            daemon_version,
            ..
        }) if protocol_version == CLIENT_PROTOCOL_VERSION => {
            checks.push(check(
                "protocol",
                DoctorStatus::Ok,
                true,
                format!("Protocolo v{CLIENT_PROTOCOL_VERSION} negociado con el daemon."),
                None,
            ));
            daemon_version
        }
        _ => {
            checks.push(check(
                "protocol",
                DoctorStatus::Failed,
                true,
                format!("El daemon no admite el protocolo v{CLIENT_PROTOCOL_VERSION} de esta CLI."),
                Some("Actualiza juntos omabotd y omabot (mismo `cargo install` o paquete)."),
            ));
            return (None, None);
        }
    };
    let cli = env!("CARGO_PKG_VERSION");
    checks.push(if daemon_version == cli {
        check(
            "versions",
            DoctorStatus::Ok,
            false,
            format!("omabotd y omabot {cli}."),
            None,
        )
    } else {
        check(
            "versions",
            DoctorStatus::Warning,
            false,
            format!("omabotd {daemon_version} y omabot {cli}."),
            Some("Reinicia omabotd tras actualizar para que ambos sean la misma versión."),
        )
    });
    match conn.request(Request::Doctor {
        include_forge_accounts,
    }) {
        Ok(Reply::Doctor { report })
            if report.schema_version == omabot_proto::DOCTOR_SCHEMA_VERSION =>
        {
            checks.extend(report.checks);
            *front_engine = report.front_engine;
        }
        _ => checks.push(check(
            "daemon_doctor",
            DoctorStatus::Failed,
            true,
            "El daemon no sabe hacer el diagnóstico (versión anterior a doctor).",
            Some("Actualiza y reinicia omabotd."),
        )),
    }
    (Some(conn), Some(daemon_version))
}

fn daemon_connection_advice(error: Option<io::Error>) -> (&'static str, &'static str) {
    match error.map(|error| error.kind()) {
        Some(io::ErrorKind::PermissionDenied) => (
            "La CLI no tiene permiso para acceder al socket de omabotd.",
            "Inicia el daemon con tu misma cuenta (`systemctl --user restart omabotd`) y vuelve a ejecutar `omabot doctor`; no uses `sudo`.",
        ),
        Some(io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => (
            "omabotd está parado o todavía no ha creado su socket.",
            "Arráncalo con `systemctl --user start omabotd` y vuelve a ejecutar `omabot doctor`.",
        ),
        _ => (
            "No se pudo conectar con omabotd por su socket.",
            "Comprueba el servicio con `systemctl --user status omabotd` y vuelve a ejecutar `omabot doctor`; si configuraste OMABOT_SOCKET, verifica ese ajuste.",
        ),
    }
}

/// Sesión gráfica: solo afecta a la app de escritorio (Hyprland le dice si su ventana está a
/// la vista para pausar animaciones).
fn session_check(s: &Session) -> DoctorCheck {
    let id = "session.desktop";
    match (&s.hyprland, s.wayland, s.x11) {
        (Some(sig), true, _) => {
            let socket = s
                .runtime_dir
                .as_deref()
                .map(|d| d.join("hypr").join(sig).join(".socket2.sock"));
            if socket.as_deref().is_some_and(Path::exists) {
                check(
                    id,
                    DoctorStatus::Ok,
                    false,
                    "Hyprland: la app pausa sus animaciones en workspaces ocultos.",
                    None,
                )
            } else {
                check(
                    id,
                    DoctorStatus::Warning,
                    false,
                    "Hyprland, pero sin su socket de eventos: la app animará aunque no se vea.",
                    Some(
                        "Lanza la app desde la sesión de Hyprland (con HYPRLAND_INSTANCE_SIGNATURE y XDG_RUNTIME_DIR).",
                    ),
                )
            }
        }
        (_, true, _) => check(
            id,
            DoctorStatus::Ok,
            false,
            "Wayland sin Hyprland: la app funciona, pero no sabe si está en un workspace oculto.",
            None,
        ),
        (_, false, true) => check(
            id,
            DoctorStatus::Ok,
            false,
            "X11: la app funciona; la integración con Hyprland no aplica.",
            None,
        ),
        _ => check(
            id,
            DoctorStatus::Unavailable,
            false,
            "Sin sesión gráfica en esta terminal (solo importa para la app de escritorio).",
            None,
        ),
    }
}

/// Busca un ejecutable en el PATH de la sesión (también permite dobles en pruebas).
pub(crate) fn executable(path: Option<&std::ffi::OsStr>, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path?)
        .map(|dir| dir.join(name))
        .find(|file| {
            std::fs::metadata(file)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

fn in_path(path: Option<&std::ffi::OsStr>, name: &str) -> bool {
    executable(path, name).is_some()
}

fn deep_links_check(s: &Session) -> DoctorCheck {
    let id = "desktop.deep_links";
    if !s.wayland && !s.x11 {
        return check(
            id,
            DoctorStatus::Unavailable,
            false,
            "Sin sesión gráfica: el registro de omabot:// se comprueba desde el escritorio.",
            None,
        );
    }
    let Some(xdg_mime) = executable(s.path.as_deref(), "xdg-mime") else {
        return check(
            id,
            DoctorStatus::Warning,
            false,
            "No se puede comprobar el registro de omabot://: falta xdg-mime.",
            Some("Instala el paquete xdg-utils y vuelve a ejecutar omabot doctor."),
        );
    };
    let handler = std::process::Command::new(xdg_mime)
        .args(["query", "default", omabot_proto::links::LINK_MIME])
        .env("PATH", s.path.as_deref().unwrap_or_default())
        .output();
    match handler {
        Ok(out) if out.status.success() => match String::from_utf8_lossy(&out.stdout).trim() {
            "omabot.desktop" | "omaBOT.desktop" => check(
                id,
                DoctorStatus::Ok,
                false,
                "omaBOT está registrado para abrir omabot://.",
                None,
            ),
            _ => check(
                id,
                DoctorStatus::Warning,
                false,
                "omaBOT no es la aplicación predeterminada para omabot://.",
                Some("Registra la entrada de omaBOT con xdg-mime default (consulta docs/app.md)."),
            ),
        },
        _ => check(
            id,
            DoctorStatus::Warning,
            false,
            "No se pudo consultar la aplicación predeterminada para omabot://.",
            Some("Comprueba xdg-mime query default x-scheme-handler/omabot en la sesión gráfica."),
        ),
    }
}

/// Avisos de escritorio de la app (#331): los manda con `notify-send` a un servidor de
/// notificaciones (mako en Omarchy).
fn notify_check(s: &Session) -> DoctorCheck {
    let id = "notify";
    if !s.wayland && !s.x11 {
        return check(
            id,
            DoctorStatus::Unavailable,
            false,
            "Sin sesión gráfica: los avisos de escritorio solo importan para la app.",
            None,
        );
    }
    let path = s.path.as_deref();
    if !in_path(path, "notify-send") {
        return check(
            id,
            DoctorStatus::Warning,
            false,
            "No hay `notify-send`: la app no podrá mostrar avisos de escritorio.",
            Some("Instala libnotify (paquete `libnotify`) y un servidor de avisos como mako."),
        );
    }
    let detail = if in_path(path, "makoctl") {
        "`notify-send` y mako disponibles para los avisos de la app."
    } else {
        "`notify-send` disponible para los avisos de la app (sin mako; vale otro servidor de avisos)."
    };
    check(id, DoctorStatus::Ok, false, detail, None)
}

fn check(
    id: &str,
    status: DoctorStatus,
    critical: bool,
    detail: impl Into<String>,
    suggestion: Option<&str>,
) -> DoctorCheck {
    DoctorCheck {
        id: id.into(),
        status,
        critical,
        detail: detail.into(),
        suggestion: suggestion.map(str::to_owned),
    }
}

fn mark(status: DoctorStatus) -> &'static str {
    match status {
        DoctorStatus::Ok => "✓",
        DoctorStatus::Warning => "!",
        DoctorStatus::Failed => "✗",
        DoctorStatus::Unavailable => "·",
    }
}

fn is_unverified_account(c: &DoctorCheck) -> bool {
    c.id.starts_with(DOCTOR_FORGE_ACCOUNT_PREFIX) && c.status != DoctorStatus::Ok
}

/// Junta en una línea las cuentas de forja sin verificar, donde salía la primera.
fn group_unverified_accounts(checks: &[DoctorCheck]) -> Vec<DoctorCheck> {
    let accounts = || checks.iter().filter(|c| is_unverified_account(c));
    let count = accounts().count();
    let status = if accounts().any(|c| c.status != DoctorStatus::Unavailable) {
        DoctorStatus::Warning
    } else {
        DoctorStatus::Unavailable
    };
    let mut group = Some(check(
        "forge_account",
        status,
        false,
        if count == 1 {
            "1 cuenta de forja sin verificar.".to_owned()
        } else {
            format!("{count} cuentas de forja sin verificar.")
        },
        Some("Para verlas por separado: `omabot doctor --detalle`."),
    ));
    checks
        .iter()
        .filter_map(|c| {
            if is_unverified_account(c) {
                group.take()
            } else {
                Some(c.clone())
            }
        })
        .collect()
}

/// Texto para la persona: la conclusión, una línea por comprobación con la sugerencia debajo y
/// un resumen. `detailed`: las cuentas de forja sin verificar, una a una.
pub(crate) fn report_text(report: &DoctorReport, detailed: bool) -> String {
    let mut out = String::new();
    if let Some(c) = &report.conclusion {
        out.push_str(&format!("{}: {}\n", c.title, c.detail));
        if let Some(step) = &c.next_step {
            out.push_str(&format!("    → {step}\n"));
        }
        if let Some(guide) = &c.guide {
            out.push_str(&format!("    Más ayuda: {guide}\n"));
        }
        out.push_str("\nDetalle:\n");
    }
    let checks = if detailed {
        report.checks.clone()
    } else {
        group_unverified_accounts(&report.checks)
    };
    let (mut ok, mut warn, mut failed) = (0, 0, 0);
    for c in &checks {
        match c.status {
            DoctorStatus::Ok => ok += 1,
            DoctorStatus::Warning => warn += 1,
            DoctorStatus::Failed => failed += 1,
            DoctorStatus::Unavailable => {}
        }
        out.push_str(&format!("{} {}: {}\n", mark(c.status), c.id, c.detail));
        if let Some(s) = &c.suggestion {
            out.push_str(&format!("    → {s}\n"));
        }
    }
    out.push_str(&format!(
        "\n{ok} bien, {warn} avisos, {failed} fallos{}.\n",
        if report.ok { "" } else { " (alguno crítico)" }
    ));
    out
}

fn write_report(
    report: &DoctorReport,
    json: bool,
    detailed: bool,
    mut out: impl Write,
) -> io::Result<()> {
    if json {
        serde_json::to_writer(&mut out, report)?;
        return writeln!(out);
    }
    out.write_all(report_text(report, detailed).as_bytes())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::thread;

    use omabot_proto::{ClientMessage, ServerMessage, to_line};

    use super::*;

    #[test]
    fn first_engine_render() {
        for (status, marker, step) in [
            (DoctorStatus::Unavailable, "·", "Instala la CLI."),
            (DoctorStatus::Warning, "!", "Inicia sesión."),
            (DoctorStatus::Ok, "✓", "Motor listo."),
            (DoctorStatus::Failed, "✗", "Revisa el motor predeterminado."),
        ] {
            for id in ["engine.claude", "engine.codex"] {
                let critical = status == DoctorStatus::Failed;
                let report = DoctorReport::new(vec![check(
                    id,
                    status,
                    critical,
                    "Ningún bot lo usa.",
                    Some(step),
                )]);
                let mut text = vec![];
                write_report(&report, false, false, &mut text).unwrap();
                let text = String::from_utf8(text).unwrap();
                assert!(text.starts_with(&format!(
                    "{marker} {id}: Ningún bot lo usa.\n    → {step}\n"
                )));
                assert_eq!(text.contains("alguno crítico"), critical);

                let mut json = vec![];
                write_report(&report, true, false, &mut json).unwrap();
                assert_eq!(report.schema_version, 1);
                assert_eq!(
                    serde_json::from_slice::<DoctorReport>(&json).unwrap(),
                    report
                );
            }
        }
    }

    fn healthy() -> Vec<DoctorCheck> {
        ["daemon", "protocol", "data_dir", "database", "keyring"]
            .map(|id| check(id, DoctorStatus::Ok, true, "Bien.", None))
            .to_vec()
    }

    fn front(engine: &str, kind: &str, status: EngineStatus) -> DoctorFrontEngine {
        DoctorFrontEngine {
            bot: "Ficticio".into(),
            engine: engine.into(),
            display_name: format!("Motor {engine}"),
            kind: kind.into(),
            status,
            model: if kind == "api" {
                DoctorModelStatus::Selected
            } else {
                DoctorModelStatus::Optional
            },
            uses_keyring: false,
            next_step: None,
        }
    }

    fn step(c: &DoctorConclusion) -> &str {
        c.next_step.as_deref().unwrap()
    }

    #[test]
    fn conclusion_is_ready_when_the_front_engine_works() {
        for kind in ["cli", "api"] {
            let c = conclude(&healthy(), Some(&front("demo", kind, EngineStatus::Ready)));
            assert!(c.ready);
            assert_eq!(c.title, "Listo para usar");
            assert!(c.next_step.is_none() && c.blocker.is_none());
            assert!(!c.detail.contains('✗'));
        }
    }

    #[test]
    fn conclusion_for_a_stopped_daemon_gives_the_command() {
        let report = collect(
            Err(io::Error::from(io::ErrorKind::ConnectionRefused)),
            &no_session(),
            true,
        )
        .report;
        let c = report.conclusion.as_ref().unwrap();
        assert!(!c.ready);
        assert_eq!(c.blocker.as_deref(), Some("daemon"));
        assert!(step(c).contains("systemctl --user start omabotd"));
        let text = report_text(&report, false);
        assert!(
            text.starts_with("Falta un paso: omabotd está parado"),
            "{text}"
        );
        assert!(text.contains("Más ayuda: docs/servicio.md\n\nDetalle:\n✗ daemon"));
    }

    #[test]
    fn conclusion_reports_only_the_first_blocker() {
        let mut checks = healthy();
        let mut engine = front("openai", "api", EngineStatus::NeedsApiKey);
        engine.uses_keyring = true;
        for c in &mut checks {
            c.status = DoctorStatus::Failed;
        }
        for expected in ["daemon", "protocol", "data_dir", "database", "keyring"] {
            let c = conclude(&checks, Some(&engine));
            assert_eq!(c.blocker.as_deref(), Some(expected));
            checks.iter_mut().find(|c| c.id == expected).unwrap().status = DoctorStatus::Ok;
        }
        let c = conclude(&checks, Some(&engine));
        assert_eq!(c.blocker.as_deref(), Some("engine.openai"));
        assert!(step(&c).contains("Ajustes → Motores → Modelos"));
    }

    #[test]
    fn conclusion_without_a_usable_engine_says_where_to_choose_it() {
        // Un daemon anterior no dice el motor: no se da por bueno.
        let c = conclude(&healthy(), None);
        assert!(!c.ready && step(&c).contains("Actualiza omabotd"));

        let c = conclude(
            &healthy(),
            Some(&front("", "cli", EngineStatus::NotInstalled)),
        );
        assert!(c.detail.contains("no tiene un motor asignado"));
        assert!(step(&c).contains("Ajustes → Bots y permisos → Ficticio"));

        // Con el motor de pruebas, primero hay que preparar uno de verdad; si lo hay, elegirlo.
        let mut checks = healthy();
        checks.push(check(
            "engine.default",
            DoctorStatus::Warning,
            false,
            "fake",
            Some("Instala un motor ficticio."),
        ));
        let fake = front("fake", "cli", EngineStatus::Ready);
        let c = conclude(&checks, Some(&fake));
        assert!(!c.ready);
        assert_eq!(step(&c), "Instala un motor ficticio.");
        checks.push(check("engine.codex", DoctorStatus::Ok, false, "", None));
        assert!(step(&conclude(&checks, Some(&fake))).contains("elige un motor"));

        let mut missing = front("codex", "cli", EngineStatus::NotInstalled);
        missing.next_step = Some("Instala la CLI ficticia.".into());
        let c = conclude(&healthy(), Some(&missing));
        assert_eq!(c.blocker.as_deref(), Some("engine.codex"));
        assert_eq!(step(&c), "Instala la CLI ficticia.");

        let mut local = front("ollama", "api", EngineStatus::Ready);
        for (model, expected) in [
            (DoctorModelStatus::NotSelected, "elige un modelo"),
            (DoctorModelStatus::NotAvailable, "Descarga un modelo"),
        ] {
            local.model = model;
            let c = conclude(&healthy(), Some(&local));
            assert!(!c.ready && step(&c).contains(expected), "{c:?}");
        }
        local.status = EngineStatus::Broken {
            detail: "no responde".into(),
        };
        assert!(step(&conclude(&healthy(), Some(&local))).contains("ollama serve"));
    }

    #[test]
    fn conclusion_for_an_engine_without_session_gives_the_login_step() {
        let mut engine = front("codex", "cli", EngineStatus::NeedsLogin);
        engine.next_step = Some("Ejecuta codex login y vuelve a comprobar.".into());
        // El daemon lo da como aviso, no como fallo: aun así bloquea.
        let mut checks = healthy();
        checks.push(check("engine.codex", DoctorStatus::Warning, true, "", None));
        let c = conclude(&checks, Some(&engine));
        assert!(!c.ready);
        assert!(c.detail.contains("no tiene la sesión iniciada"));
        assert!(step(&c).contains("codex login"));
    }

    #[test]
    fn conclusion_never_calls_an_unchecked_session_ready() {
        for (kind, expected) in [
            ("cli", "sesión sin comprobar"),
            ("api", "conexión sin comprobar"),
        ] {
            let c = conclude(
                &healthy(),
                Some(&front("demo", kind, EngineStatus::Unchecked)),
            );
            assert!(!c.ready);
            assert_eq!(c.title, "Falta un paso");
            assert!(c.detail.contains(expected), "{}", c.detail);
        }
    }

    #[test]
    fn conclusion_is_almost_ready_when_the_cli_cannot_report_its_session() {
        let unchecked = |id: &str| front(id, "cli", EngineStatus::Unchecked);
        for id in ["grok", "hermes", "opencode", "acp"] {
            let c = conclude(&healthy(), Some(&unchecked(id)));
            assert_eq!((c.title.as_str(), c.ready), ("Casi listo", false));
            assert_eq!(c.blocker, Some(format!("engine.{id}")));
            assert!(c.detail.contains("sesión sin comprobar"));
            assert!(step(&c).contains("escribe a Ficticio en la app"));

            // Con la base mal u otro fallo crítico, no es lo único pendiente.
            for failing in ["database", "git"] {
                let mut checks = healthy();
                checks.retain(|c| c.id != failing);
                checks.push(check(failing, DoctorStatus::Failed, true, "Falla.", None));
                let c = conclude(&checks, Some(&unchecked(id)));
                assert_eq!(c.title, "Falta un paso", "{id}, {failing}");
            }
        }
        // Estas sí saben decirlo: sin respuesta, falta comprobarla.
        for id in ["claude", "codex"] {
            let c = conclude(&healthy(), Some(&unchecked(id)));
            assert_eq!(c.title, "Falta un paso", "{id}");
        }
    }

    #[test]
    fn conclusion_ignores_irrelevant_warnings() {
        let mut checks = healthy();
        // El llavero no importa si el motor no guarda ninguna clave.
        checks.retain(|c| c.id != "keyring");
        for (id, status) in [
            ("engine.grok", DoctorStatus::Warning),
            ("engine.ollama", DoctorStatus::Unavailable),
            ("forge_account.forja.bot", DoctorStatus::Warning),
            ("desktop.deep_links", DoctorStatus::Warning),
        ] {
            checks.push(check(id, status, false, "Aviso.", None));
        }
        let engine = front("codex", "cli", EngineStatus::Ready);
        let c = conclude(&checks, Some(&engine));
        assert!(c.ready && !c.detail.contains('✗'));
        // Un fallo crítico ajeno no bloquea, pero tampoco se calla: el código de salida es 1.
        checks.push(check("keyring", DoctorStatus::Failed, true, "Falla.", None));
        let c = conclude(&checks, Some(&engine));
        assert!(c.ready && c.detail.contains("otros fallos (✗)"));
    }

    #[test]
    fn unverified_forge_accounts_are_grouped_unless_detailed() {
        let account = |bot: &str, status| {
            check(
                &format!("forge_account.forja.{bot}"),
                status,
                false,
                format!("Bot {bot}."),
                None,
            )
        };
        let report = DoctorReport::new(vec![
            account("uno", DoctorStatus::Warning),
            account("dos", DoctorStatus::Ok),
            account("tres", DoctorStatus::Unavailable),
        ]);
        let text = report_text(&report, false);
        assert!(text.starts_with("! forge_account: 2 cuentas de forja sin verificar."));
        assert!(text.contains("--detalle") && text.contains("✓ forge_account.forja.dos"));
        assert!(!text.contains("Bot uno") && !text.contains("Bot tres"));
        assert!(text.contains("1 bien, 1 avisos"), "{text}");

        let text = report_text(&report, true);
        assert!(text.contains("Bot uno") && text.contains("Bot tres"));
        assert!(!text.contains("cuentas de forja sin verificar"));

        // El JSON no agrupa nada.
        let mut json = vec![];
        write_report(&report, true, false, &mut json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value["checks"].as_array().unwrap().len(), 3);
    }

    pub(crate) fn no_session() -> Session {
        Session {
            wayland: false,
            x11: false,
            hyprland: None,
            runtime_dir: None,
            path: None,
        }
    }

    #[test]
    fn unavailable_socket_is_critical_with_stable_schema_and_no_path() {
        let report = collect(
            Err(io::Error::other("ruta de prueba no divulgable")),
            &no_session(),
            false,
        )
        .report;
        assert!(!report.ok);
        let mut out = Vec::new();
        write_report(&report, true, false, &mut out).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["checks"][0]["id"], "daemon");
        assert_eq!(value["checks"][0]["status"], "failed");
        assert_eq!(value["checks"][1]["id"], "session.desktop");
        assert_eq!(value["checks"][2]["id"], "notify");
        assert!(!String::from_utf8_lossy(&out).contains("no divulgable"));
    }

    #[test]
    fn daemon_connection_failures_explain_actionable_cause_without_paths() {
        let cases = [
            (
                io::ErrorKind::PermissionDenied,
                "no tiene permiso",
                "systemctl --user restart omabotd",
            ),
            (
                io::ErrorKind::ConnectionRefused,
                "está parado",
                "systemctl --user start omabotd",
            ),
            (
                io::ErrorKind::NotFound,
                "está parado",
                "systemctl --user start omabotd",
            ),
            (
                io::ErrorKind::Other,
                "No se pudo conectar",
                "systemctl --user status omabotd",
            ),
        ];
        for (kind, expected_detail, expected_command) in cases {
            let (detail, suggestion) = daemon_connection_advice(Some(io::Error::from(kind)));
            assert!(detail.contains(expected_detail), "{detail}");
            assert!(suggestion.contains(expected_command), "{suggestion}");
            assert!(!detail.contains('/') && !suggestion.contains('/'));
        }
    }

    fn socket_probe(protocol: u32, version: &str, doctor_reply: Option<Reply>) -> DoctorReport {
        let (client, mut server) = LocalStream::pair().unwrap();
        let version = version.to_owned();
        let task = thread::spawn(move || {
            let mut reader = BufReader::new(server.try_clone().unwrap());
            let mut line = String::new();
            for reply in [
                Some(Reply::Hello {
                    protocol_version: protocol,
                    daemon_version: version,
                    min_supported: None,
                    capabilities: vec![],
                }),
                doctor_reply,
            ]
            .into_iter()
            .flatten()
            {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                let request: ClientMessage = serde_json::from_str(&line).unwrap();
                if matches!(reply, Reply::Doctor { .. }) {
                    assert_eq!(
                        request.req,
                        Request::Doctor {
                            include_forge_accounts: false
                        }
                    );
                }
                server
                    .write_all(
                        to_line(&ServerMessage::Reply {
                            id: request.id,
                            reply,
                        })
                        .as_bytes(),
                    )
                    .unwrap();
            }
        });
        let result = collect(Ok(client), &no_session(), false).report;
        task.join().unwrap();
        result
    }

    fn find<'a>(r: &'a DoctorReport, id: &str) -> &'a DoctorCheck {
        r.checks.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn protocol_mismatch_and_old_daemon_fail_closed() {
        let mismatch = socket_probe(CLIENT_PROTOCOL_VERSION + 1, "x", None);
        assert_eq!(find(&mismatch, "protocol").status, DoctorStatus::Failed);
        assert!(!mismatch.ok);

        let old = socket_probe(CLIENT_PROTOCOL_VERSION, env!("CARGO_PKG_VERSION"), None);
        assert_eq!(find(&old, "daemon_doctor").status, DoctorStatus::Failed);
        assert_eq!(find(&old, "versions").status, DoctorStatus::Ok);
        assert!(!old.ok);
    }

    #[test]
    fn daemon_checks_preserve_criticality_and_human_markers() {
        let report = DoctorReport::new(vec![
            check(
                "git",
                DoctorStatus::Failed,
                true,
                "Falta Git.",
                Some("Instala Git."),
            ),
            check(
                "engine.codex",
                DoctorStatus::Warning,
                false,
                "Sin sesión.",
                Some("codex login"),
            ),
        ]);
        let actual = socket_probe(
            CLIENT_PROTOCOL_VERSION,
            "0.0.0-otra",
            Some(Reply::Doctor { report }),
        );
        assert!(!actual.ok);
        assert_eq!(find(&actual, "versions").status, DoctorStatus::Warning);
        let output = report_text(&actual, false);
        assert!(output.contains("✓ daemon"), "{output}");
        assert!(output.contains("✗ git: Falta Git."));
        assert!(output.contains("    → Instala Git."));
        assert!(output.contains("! engine.codex"));
        assert!(output.contains("· session.desktop"));
        assert!(output.contains("fallos (alguno crítico)"));
    }

    #[test]
    fn notify_needs_notify_send_and_mentions_mako() {
        use std::os::unix::fs::PermissionsExt;
        let guard = tempdir("omabot-notify-");
        let tmp = guard.path().to_path_buf();
        let mut s = no_session();
        assert_eq!(notify_check(&s).status, DoctorStatus::Unavailable);
        s.wayland = true;
        s.path = Some(tmp.clone().into_os_string());
        assert_eq!(notify_check(&s).status, DoctorStatus::Warning);
        for name in ["notify-send", "makoctl"] {
            let f = tmp.join(name);
            std::fs::write(&f, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let c = notify_check(&s);
        assert_eq!(c.status, DoctorStatus::Ok);
        assert!(c.detail.contains("mako"));
        assert!(!c.critical);
    }

    /// Directorio temporal que se borra al soltarlo (#455).
    fn tempdir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    /// Escribe un guion ejecutable desde un `sh` aparte. Si lo escribiera este proceso, otro test
    /// que hiciera `fork` a la vez heredaría el descriptor de escritura y el `exec` del guion
    /// fallaría con ETXTBSY («Text file busy»).
    fn write_executable(path: &std::path::Path, body: &str) {
        use std::io::Write;
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(body.as_bytes()).unwrap();
        drop(stdin);
        assert!(
            child.wait().unwrap().success(),
            "no se pudo escribir el guion"
        );
    }

    #[test]
    fn deep_links_checks_handler_with_xdg_mime() {
        let guard = tempdir("omabot-mime-");
        let tmp = guard.path().to_path_buf();
        let mut s = no_session();
        assert_eq!(deep_links_check(&s).status, DoctorStatus::Unavailable);
        s.wayland = true;
        s.path = Some(tmp.clone().into_os_string());
        assert_eq!(deep_links_check(&s).status, DoctorStatus::Warning);

        let file = tmp.join("xdg-mime");
        for (command, expected) in [
            ("echo omabot.desktop", DoctorStatus::Ok),
            ("echo omaBOT.desktop", DoctorStatus::Ok),
            ("echo ajena.desktop", DoctorStatus::Warning),
            (":", DoctorStatus::Warning),
            ("exit 2", DoctorStatus::Warning),
        ] {
            write_executable(
                &file,
                &format!(
                    "#!/bin/sh\n[ \"$*\" = 'query default x-scheme-handler/omabot' ] || exit 3\n{command}\n"
                ),
            );
            let check = deep_links_check(&s);
            assert_eq!(check.status, expected);
            assert!(!check.critical);
        }
    }

    #[test]
    fn desktop_session_variants() {
        let guard = tempdir("omabot-doctor-");
        let tmp = guard.path().to_path_buf();
        let sock_dir = tmp.join("hypr").join("firma");
        std::fs::create_dir_all(&sock_dir).unwrap();
        let mut s = Session {
            wayland: true,
            x11: false,
            hyprland: Some("firma".into()),
            runtime_dir: Some(tmp.clone()),
            path: None,
        };
        assert_eq!(session_check(&s).status, DoctorStatus::Warning);
        std::fs::write(sock_dir.join(".socket2.sock"), "").unwrap();
        assert_eq!(session_check(&s).status, DoctorStatus::Ok);
        s.hyprland = None;
        assert!(session_check(&s).detail.starts_with("Wayland sin Hyprland"));
        s.wayland = false;
        s.x11 = true;
        assert!(session_check(&s).detail.starts_with("X11"));
        assert_eq!(
            session_check(&no_session()).status,
            DoctorStatus::Unavailable
        );
        assert!(!session_check(&s).critical);
    }
}
