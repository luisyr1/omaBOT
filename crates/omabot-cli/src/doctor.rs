//! `omabot doctor [--json]`: diagnóstico del entorno (#26).
//!
//! La CLI mira lo que solo ve ella (el socket, la versión de protocolo y la sesión gráfica en
//! la que corre la app) y le pide al daemon el resto con `doctor` (datos, base de datos,
//! motores, forjas, repositorios, log, llavero…). Sale con 1 si falla algo crítico. `--json`
//! imprime un [`DoctorReport`] estable para la app.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use omabot_proto::{
    DoctorCheck, DoctorReport, DoctorStatus, Reply, Request, transport::LocalStream,
    version::CLIENT_PROTOCOL_VERSION,
};

use crate::{Conn, Res};

/// Plazo de cada respuesta del daemon (las forjas tienen 10 s cada una en el daemon).
const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn run(args: &[String]) -> Res<()> {
    let json = match args {
        [] => false,
        [arg] if arg == "--json" => true,
        _ => return Err("uso: omabot doctor [--json]".into()),
    };
    if !json {
        eprintln!("Comprobando el entorno (motores y forjas pueden tardar unos segundos)…");
    }
    let report = collect(connect(), &Session::from_env(), true).report;
    write_report(&report, json, io::stdout().lock()).map_err(|e| e.to_string())?;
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
    let (conn, daemon_version) = daemon_checks(socket, &mut checks, include_forge_accounts);
    checks.push(session_check(session));
    checks.push(notify_check(session));
    checks.push(deep_links_check(session));
    Collected {
        report: DoctorReport::new(checks),
        conn,
        daemon_version,
    }
}

fn daemon_checks(
    socket: io::Result<LocalStream>,
    checks: &mut Vec<DoctorCheck>,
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
            checks.extend(report.checks)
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
fn executable(path: Option<&std::ffi::OsStr>, name: &str) -> Option<PathBuf> {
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

/// Texto para la persona: una línea por comprobación, la sugerencia debajo y un resumen.
pub(crate) fn report_text(report: &DoctorReport) -> String {
    let mut out = String::new();
    let (mut ok, mut warn, mut failed) = (0, 0, 0);
    for c in &report.checks {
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

fn write_report(report: &DoctorReport, json: bool, mut out: impl Write) -> io::Result<()> {
    if json {
        serde_json::to_writer(&mut out, report)?;
        return writeln!(out);
    }
    out.write_all(report_text(report).as_bytes())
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
                write_report(&report, false, &mut text).unwrap();
                let text = String::from_utf8(text).unwrap();
                assert!(text.starts_with(&format!(
                    "{marker} {id}: Ningún bot lo usa.\n    → {step}\n"
                )));
                assert_eq!(text.contains("alguno crítico"), critical);

                let mut json = vec![];
                write_report(&report, true, &mut json).unwrap();
                assert_eq!(report.schema_version, 1);
                assert_eq!(
                    serde_json::from_slice::<DoctorReport>(&json).unwrap(),
                    report
                );
            }
        }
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
        write_report(&report, true, &mut out).unwrap();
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
        let output = report_text(&actual);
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
