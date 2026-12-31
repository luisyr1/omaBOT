//! Diagnóstico del entorno (`omabot doctor`, #26): comprobaciones puras y sondas pequeñas.
//!
//! `Hub::doctor_report` (en `hub/doctor.rs`) junta los datos del daemon (base de datos, motores,
//! complementos, repositorios) y llama a las funciones de aquí, que deciden `ok`, `warning`,
//! `failed` o `unavailable` y la sugerencia. Reglas:
//!
//! - Nada de turnos ni de comandos de autenticación propios: los motores se miran con la
//!   detección de siempre (`--version` y su estado de sesión) y las forjas con `whoami`.
//! - Ningún secreto en la salida: los textos que vienen de fuera pasan por la redacción del
//!   hub y las rutas del directorio personal salen con `~`.
//! - Los ejecutables del PATH del daemon y su configuración deben ser fiables.

use std::collections::BTreeSet;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use omabot_engines::{EngineInfo, EngineKind, EngineStatus};
use omabot_proto::{
    Bot, ConnectionTest, DoctorCheck, DoctorFrontEngine, DoctorModelStatus, DoctorStatus,
    EngineEntry, EngineStatus as WireEngineStatus, KeyringStatus,
};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::timeout;

use crate::logging::SinkStatus;
use crate::peer_process::SelfTest;
use crate::redact::clip;
use crate::secrets;
use crate::worktrees::{CloneSupport, clone_support};

const DEADLINE: Duration = Duration::from_secs(2);
const LOW_SPACE_BYTES: u64 = 512 * 1024 * 1024;

pub(crate) fn check(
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

// ─────────────────────── Datos y base de datos ───────────────────────

/// Directorio de datos: existe, se puede escribir y no lo leen otros usuarios.
pub(crate) fn data_dir_check(dir: &Path) -> DoctorCheck {
    let id = "data_dir";
    let meta = match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() => m,
        _ => {
            return check(
                id,
                DoctorStatus::Failed,
                true,
                "No existe el directorio de datos.",
                Some("Revisa OMABOT_DATA_DIR o arranca omabotd para que lo cree."),
            );
        }
    };
    if tempfile::tempfile_in(dir).is_err() {
        return check(
            id,
            DoctorStatus::Failed,
            true,
            "El directorio de datos no admite escritura.",
            Some("Da permiso de escritura al usuario del daemon o cambia OMABOT_DATA_DIR."),
        );
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return check(
            id,
            DoctorStatus::Warning,
            false,
            "Otros usuarios pueden entrar en el directorio de datos.",
            Some("chmod 700 sobre el directorio de datos de omaBOT."),
        );
    }
    check(id, DoctorStatus::Ok, true, "Accesible y privado.", None)
}

/// Esquema de SQLite (`PRAGMA user_version`) frente a la última migración del binario.
pub(crate) fn database_check(current: Option<u32>, latest: u32) -> DoctorCheck {
    let id = "database";
    match current {
        Some(v) if v == latest => check(
            id,
            DoctorStatus::Ok,
            true,
            format!("Esquema v{v}, el último que conoce el daemon."),
            None,
        ),
        Some(v) if v < latest => check(
            id,
            DoctorStatus::Failed,
            true,
            format!("Esquema v{v}, pero el daemon espera v{latest}."),
            Some("Reinicia omabotd: aplica las migraciones pendientes al abrir la base de datos."),
        ),
        Some(v) => check(
            id,
            DoctorStatus::Failed,
            true,
            format!("Esquema v{v}, más nuevo que el del daemon (v{latest})."),
            Some("Actualiza omabotd: la base de datos la escribió una versión posterior."),
        ),
        None => check(
            id,
            DoctorStatus::Failed,
            true,
            "No se pudo leer la versión del esquema.",
            Some("Mira `omabot logs`: el daemon no consigue consultar su base de datos."),
        ),
    }
}

// ─────────────────────────── Clientes ───────────────────────────

/// ¿Puede el daemon saber qué programa hace cada petición? Si no, niega las que lo exigen.
pub(crate) fn client_identity_check(tested: Result<(), SelfTest>) -> DoctorCheck {
    let (why, suggestion) = match tested {
        Ok(()) => {
            return check(
                "client_identity",
                DoctorStatus::Ok,
                false,
                "Se puede comprobar qué programa hace cada petición.",
                None,
            );
        }
        Err(SelfTest::Manager) => (
            "el gestor de servicios de tu usuario no responde",
            "Comprueba que `systemd-run --user --wait true` funciona. Después reinicia omabotd y \
             vuelve a abrir la aplicación.",
        ),
        Err(SelfTest::Kernel) => (
            "este núcleo de Linux no identifica al proceso que se conecta",
            "Actualiza a Linux 6.5 o posterior.",
        ),
        Err(SelfTest::System) => (
            "todavía no se puede en este sistema",
            "Por ahora solo funciona en Linux.",
        ),
    };
    check(
        "client_identity",
        DoctorStatus::Warning,
        false,
        format!(
            "No se puede comprobar qué programa hace cada petición: {why}. Se niegan actualizar \
             desde omaBOT, quitar avisos, cerrar la guía y vincular 1Password."
        ),
        Some(suggestion),
    )
}

// ─────────────────────────── Motores ───────────────────────────

/// Motores con binario o servicio local que mira doctor. Hermes, opencode y el agente ACP solo
/// salen en la detección si están instalados o configurados (`OMABOT_ACP_*`).
pub(crate) const DOCTOR_ENGINES: [&str; 7] = [
    "claude", "codex", "grok", "ollama", "hermes", "opencode", "acp",
];

/// Bots dormidos esperando a que se reinicie el límite de uso de un motor (#330).
pub(crate) fn usage_limit_check(engine: &str, bots: &[String]) -> DoctorCheck {
    check(
        &format!("engine.{engine}.usage_limit"),
        DoctorStatus::Warning,
        false,
        format!(
            "{} esperando a que se reinicie el límite de uso: {}.",
            if bots.len() == 1 {
                "1 bot".to_owned()
            } else {
                format!("{} bots", bots.len())
            },
            bots.join(", ")
        ),
        Some(
            "Siguen solos en la misma sesión al reiniciarse el límite (OMABOT_USAGE_LIMIT_*); `omabot cancel BOT` para no esperar.",
        ),
    )
}

pub(crate) fn engine_checks<'a>(
    default: &str,
    bots: impl Iterator<Item = &'a str> + Clone,
    detected: &[EngineInfo],
    redact: impl Fn(&str) -> String,
) -> Vec<DoctorCheck> {
    let used = |id: &str| {
        bots.clone().any(|engine| match engine {
            "" | "default" => default == id,
            _ => engine == id,
        })
    };
    let mut checks = Vec::new();
    if default == omabot_engines::ENGINE_FAKE {
        checks.push(fake_engine_check(detected, used(default)));
    }
    for id in DOCTOR_ENGINES {
        if let Some(info) = detected.iter().find(|e| e.id == id) {
            checks.push(engine_check(info, default == id, used(id), &redact));
        }
    }
    checks
}

fn engine_usage(used: bool) -> &'static str {
    if used {
        "lo usa algún bot"
    } else {
        "ningún bot lo usa"
    }
}

/// El predeterminado sigue siendo crítico aunque aún no haya bots.
pub(crate) fn engine_check(
    info: &EngineInfo,
    is_default: bool,
    used: bool,
    redact: impl Fn(&str) -> String,
) -> DoctorCheck {
    let id = format!("engine.{}", info.id);
    let name = &info.display_name;
    let version = info.version.as_deref().map(|v| clip(&redact(v), 80).0);
    let usage = if is_default {
        format!("predeterminado, {}", engine_usage(used))
    } else {
        engine_usage(used).to_owned()
    };
    let critical = is_default || used;
    let fail_or = |otherwise: DoctorStatus| {
        if critical {
            DoctorStatus::Failed
        } else {
            otherwise
        }
    };
    let mut result = match &info.status {
        EngineStatus::Unchecked => check(
            &id,
            DoctorStatus::Warning,
            critical,
            format!("{name}: no se puede comprobar la sesión ({usage})."),
            None,
        ),
        EngineStatus::Ready => check(
            &id,
            DoctorStatus::Ok,
            critical,
            match &version {
                Some(v) => format!("{name} {v} ({usage})."),
                None => format!("{name} disponible ({usage})."),
            },
            (info.id == "ollama").then_some(if info.models.is_empty() {
                "Descarga un modelo de Ollama y selecciónalo en la ficha del bot."
            } else {
                "Para usar Ollama, selecciona un modelo en la ficha del bot."
            }),
        ),
        EngineStatus::NeedsLogin => check(
            &id,
            if info.personal_session_only {
                DoctorStatus::Warning
            } else {
                fail_or(DoctorStatus::Warning)
            },
            critical,
            format!("{name} instalado, pero sin sesión iniciada ({usage})."),
            Some(match info.id.as_str() {
                "codex" => "Ejecuta `codex login` con el usuario del daemon.",
                _ => "Inicia sesión en la CLI del motor con el usuario del daemon.",
            }),
        ),
        EngineStatus::NotInstalled => check(
            &id,
            fail_or(DoctorStatus::Unavailable),
            critical,
            format!("{name} no está instalado ({usage})."),
            critical.then_some("Instálalo. Si está instalado, revisa el PATH del servicio."),
        ),
        EngineStatus::Broken { detail } => check(
            &id,
            fail_or(if info.id == "ollama" {
                DoctorStatus::Unavailable
            } else {
                DoctorStatus::Warning
            }),
            critical,
            format!(
                "{name} no responde ({usage}): {}",
                clip(&redact(detail), 200).0
            ),
            Some(if info.id == "ollama" {
                "Arranca el servicio local de Ollama (`ollama serve` o su unidad de systemd)."
            } else {
                "Prueba `<motor> --version` a mano con el usuario del daemon."
            }),
        ),
        EngineStatus::NeedsApiKey => check(
            &id,
            fail_or(DoctorStatus::Unavailable),
            critical,
            format!("{name} necesita una clave de API ({usage})."),
            Some("Configúrala en Ajustes → Motores."),
        ),
    };
    if let Some(next_step) = &info.next_step {
        // Puede nombrar rutas del equipo (#765): pasa por la misma redacción que el detalle.
        result.suggestion = Some(redact(next_step));
        if let Some(detail) = &info.detail {
            let label = match &version {
                Some(v) => format!("{name} {v}"),
                None => name.clone(),
            };
            result.detail = format!("{label} ({usage}). {}", clip(&redact(detail), 200).0);
        }
    }
    result
}

/// Motor del bot principal para la conclusión de la CLI. `engine`: ya resuelto; `entries`: el
/// catálogo con la configuración y la última prueba de cada motor (no se sondea otra vez).
pub(crate) fn front_engine(
    bot: &Bot,
    engine: &str,
    entries: &[EngineEntry],
    redact: impl Fn(&str) -> String,
) -> DoctorFrontEngine {
    let Some(entry) = entries.iter().find(|e| e.id == engine) else {
        return DoctorFrontEngine {
            bot: redact(&bot.name),
            engine: engine.to_owned(),
            display_name: engine.to_owned(),
            kind: "cli".into(),
            status: WireEngineStatus::NotInstalled,
            model: DoctorModelStatus::Optional,
            uses_keyring: false,
            next_step: None,
        };
    };
    let api = entry.kind == "api";
    let local = matches!(engine, "ollama" | "lm-studio");
    let model = match bot.model.as_deref().filter(|m| !m.trim().is_empty()) {
        _ if !api => DoctorModelStatus::Optional,
        _ if local && entry.status == WireEngineStatus::Ready && entry.models.is_empty() => {
            DoctorModelStatus::NotAvailable
        }
        None => DoctorModelStatus::NotSelected,
        // Ollama añade `:latest` a los modelos sin etiqueta.
        Some(model)
            if local
                && entry.status == WireEngineStatus::Ready
                && !entry
                    .models
                    .iter()
                    .any(|m| m.id == model || m.id.strip_suffix(":latest") == Some(model)) =>
        {
            DoctorModelStatus::NotAvailable
        }
        Some(_) => DoctorModelStatus::Selected,
    };
    let status = match &entry.status {
        // El detalle de una prueba de API puede citar la dirección del servidor.
        WireEngineStatus::Broken { .. } if api => WireEngineStatus::Broken {
            detail: "la última comprobación de la conexión falló".into(),
        },
        WireEngineStatus::Broken { detail } => WireEngineStatus::Broken {
            detail: clip(&redact(detail), 200).0,
        },
        other => other.clone(),
    };
    DoctorFrontEngine {
        bot: redact(&bot.name),
        engine: entry.id.clone(),
        display_name: entry.display_name.clone(),
        kind: entry.kind.clone(),
        status,
        model,
        uses_keyring: entry.needs_api_key || entry.has_api_key,
        next_step: entry.next_step.as_deref().map(redact),
    }
}

/// El motor por defecto es el falso: válido para pruebas, no para trabajar.
fn fake_engine_check(detected: &[EngineInfo], used: bool) -> DoctorCheck {
    let has =
        |id: &str, status: EngineStatus| detected.iter().any(|e| e.id == id && e.status == status);
    // Las API requieren un modelo explícito aunque el servicio responda.
    let ready = DOCTOR_ENGINES.iter().find(|&&id| {
        detected
            .iter()
            .any(|e| e.id == id && e.kind == EngineKind::Cli && e.status == EngineStatus::Ready)
    });
    let step = if let Some(id) = ready {
        format!(
            "Para usar `{id}` por defecto, define OMABOT_ENGINE={id} en el servicio de omabotd."
        )
    } else if has("claude", EngineStatus::NeedsLogin) || has("codex", EngineStatus::NeedsLogin) {
        "Inicia sesión en una CLI instalada y repite `omabot doctor`.".into()
    } else if has("claude", EngineStatus::NotInstalled) || has("codex", EngineStatus::NotInstalled)
    {
        "Instala Claude Code o Codex, inicia sesión y repite `omabot doctor`.".into()
    } else {
        "Prepara un motor siguiendo su diagnóstico y repite `omabot doctor`.".into()
    };
    check(
        "engine.default",
        DoctorStatus::Warning,
        false,
        format!(
            "El motor predeterminado es `fake` (respuestas simuladas, {}).",
            engine_usage(used)
        ),
        Some(&step),
    )
}

// ─────────────────────────── Forjas ───────────────────────────

/// Resultado de mirar un complemento de forja.
pub(crate) enum ForgeProbe {
    Disabled,
    MissingToken,
    Tested(ConnectionTest),
}

/// Un complemento de forja. `bots`: cuántos bots lo tienen permitido. No muestra la cuenta ni
/// el token, solo si responde; `redact` limpia el detalle de la forja.
pub(crate) fn forge_check(
    plugin_id: &str,
    display_name: &str,
    bots: usize,
    probe: ForgeProbe,
    redact: impl Fn(&str) -> String,
) -> DoctorCheck {
    let id = format!("forge.{plugin_id}");
    let used = bots > 0;
    let users = match bots {
        0 => "ningún bot lo tiene permitido".to_owned(),
        1 => "1 bot lo tiene permitido".to_owned(),
        n => format!("{n} bots lo tienen permitido"),
    };
    let fail_or_warn = if used {
        DoctorStatus::Failed
    } else {
        DoctorStatus::Warning
    };
    match probe {
        ForgeProbe::Disabled => check(
            &id,
            if used {
                DoctorStatus::Warning
            } else {
                DoctorStatus::Unavailable
            },
            false,
            format!("«{display_name}» está desactivado ({users})."),
            used.then_some("Actívalo en Ajustes → Complementos o quítaselo a esos bots."),
        ),
        ForgeProbe::MissingToken => check(
            &id,
            fail_or_warn,
            used,
            format!("«{display_name}» no tiene token guardado ({users})."),
            Some("Guarda el token en Ajustes → Complementos (va al llavero)."),
        ),
        ForgeProbe::Tested(t) if t.ok => check(
            &id,
            DoctorStatus::Ok,
            used,
            format!("«{display_name}» responde y acepta el token ({users})."),
            None,
        ),
        ForgeProbe::Tested(t) => check(
            &id,
            fail_or_warn,
            used,
            format!(
                "«{display_name}» no responde bien ({users}): {}",
                clip(&redact(&t.detail), 200).0
            ),
            Some(
                "Comprueba la URL, la red y que el token siga vigente (Ajustes → Complementos → Probar).",
            ),
        ),
    }
}

/// No hay ningún complemento de forja: los bots no pueden abrir PR ni issues.
pub(crate) fn no_forge_check() -> DoctorCheck {
    check(
        "forge",
        DoctorStatus::Unavailable,
        false,
        "No hay ninguna forja configurada.",
        Some("Añade GitHub o Gitea en Ajustes → Complementos si quieres PR e issues."),
    )
}

// ─────────────────────── Repositorios de trabajo ───────────────────────

/// Carpetas de trabajo (de bots y canales) que son repositorios git, con o sin
/// `scripts/check.sh`. `shown`: la ruta ya con `~`.
pub(crate) fn repo_check(shown: &str, has_check: bool) -> DoctorCheck {
    if has_check {
        check(
            "repo.check_script",
            DoctorStatus::Ok,
            false,
            format!("{shown}: tiene {}.", crate::tools::dev::CHECK_SCRIPT),
            None,
        )
    } else {
        check(
            "repo.check_script",
            DoctorStatus::Warning,
            false,
            format!(
                "{shown}: sin {}; los programadores no tendrán controles automáticos.",
                crate::tools::dev::CHECK_SCRIPT
            ),
            Some("Añade scripts/check.sh (build, lint y tests) a la raíz del repositorio."),
        )
    }
}

/// Carpeta de trabajo configurada que ya no existe.
pub(crate) fn missing_workdir_check(shown: &str) -> DoctorCheck {
    check(
        "repo.workdir",
        DoctorStatus::Warning,
        false,
        format!("{shown}: la carpeta de trabajo no existe."),
        Some("Corrige la carpeta del bot o del canal."),
    )
}

/// Carpeta de trabajo a la que el servicio no llega o en la que no puede escribir. El motivo ya
/// dice cómo resolverlo.
pub(crate) fn unusable_workdir_check(why: &str) -> DoctorCheck {
    check("repo.workdir", DoctorStatus::Warning, false, why, None)
}

// ─────────────────────────── Log ───────────────────────────

/// Destinos del log (#316). `None`: el proceso no los inició (tests).
pub(crate) fn log_check(status: Option<&SinkStatus>) -> DoctorCheck {
    let id = "log";
    let Some(s) = status else {
        return check(
            id,
            DoctorStatus::Unavailable,
            false,
            "Este proceso no ha iniciado el log.",
            None,
        );
    };
    let mut sinks = Vec::new();
    if s.journal {
        sinks.push("journald");
    }
    if s.file {
        sinks.push("archivo rotado");
    }
    if s.stderr {
        sinks.push("stderr");
    }
    let sinks = sinks.join(", ");
    if !s.valid_setting || !s.problems.is_empty() {
        let mut why: Vec<&str> = s.problems.clone();
        if !s.valid_setting && why.is_empty() {
            why.push("OMABOT_LOG_SINK no válido");
        }
        return check(
            id,
            DoctorStatus::Warning,
            false,
            format!("Destinos: {sinks}. Problemas: {}.", why.join("; ")),
            Some("Revisa OMABOT_LOG_SINK (auto, stderr, file o journal) y docs/logging.md."),
        );
    }
    if s.stderr && !s.file && !s.journal && !s.under_systemd {
        return check(
            id,
            DoctorStatus::Warning,
            false,
            "Solo stderr: no queda log para `omabot logs` ni `omabot bugreport`.",
            Some("Quita OMABOT_LOG_SINK=stderr o usa file/journal."),
        );
    }
    check(
        id,
        DoctorStatus::Ok,
        false,
        format!("Destinos: {sinks}. Consúltalo con `omabot logs`."),
        None,
    )
}

// ───────────────────── Herramientas desde el servicio ─────────────────────

/// Lo que ejecuta el propio daemon para lanzar controles y trabajar con los repositorios.
#[cfg(target_os = "linux")]
const OWN_TOOLS: &[&str] = &["bash", "git", "nice", "ionice"];
#[cfg(not(target_os = "linux"))]
const OWN_TOOLS: &[&str] = &["bash", "git"];
/// Las que se buscan en `scripts/check.sh`: las habituales, que suelen instalarse fuera de `/usr`.
const CHECK_TOOLS: &[&str] = &[
    "cargo", "node", "npm", "npx", "pnpm", "yarn", "bun", "deno", "python3", "uv", "poetry", "go",
    "make", "just", "cmake", "mvn", "gradle", "java", "dotnet", "ruby", "bundle", "php",
    "composer", "docker", "podman",
];

/// Herramientas de [`CHECK_TOOLS`] que nombra un guion, sin contar sus comentarios.
pub(crate) fn tools_in_script(script: &str) -> BTreeSet<&'static str> {
    let words: BTreeSet<&str> = script
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        // Un nombre dentro de una ruta, una variable o un texto con guiones no es una orden.
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || "'\"`();|&{}".contains(c)))
        .collect();
    CHECK_TOOLS
        .iter()
        .copied()
        .filter(|tool| words.contains(tool))
        .collect()
}

/// Las que faltan en `path`, el PATH con el que el daemon lanza controles y preparación.
pub(crate) fn missing_tools(
    path: &std::ffi::OsStr,
    wanted: impl IntoIterator<Item = &'static str>,
) -> Vec<&'static str> {
    let dirs: Vec<_> = std::env::split_paths(path).collect();
    let executable = |file: &Path| {
        std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    wanted
        .into_iter()
        .filter(|tool| !dirs.iter().any(|dir| executable(&dir.join(tool))))
        .collect()
}

/// Lo que el daemon necesita ejecutar, mirado desde dentro: una terminal ve otro PATH. Las de
/// los proyectos se deducen del guion, así que solo avisan.
pub(crate) fn tools_check(
    path: &std::ffi::OsStr,
    of_projects: BTreeSet<&'static str>,
) -> DoctorCheck {
    let id = "service.tools";
    let own = missing_tools(path, OWN_TOOLS.iter().copied());
    let missing = missing_tools(path, of_projects);
    if own.is_empty() && missing.is_empty() {
        return check(
            id,
            DoctorStatus::Ok,
            false,
            "omaBOT encuentra las herramientas que usan los controles.",
            None,
        );
    }
    let mut detail = Vec::new();
    if !own.is_empty() {
        detail.push(format!(
            "Falta para trabajar con proyectos: {}.",
            own.join(", ")
        ));
    }
    if !missing.is_empty() {
        detail.push(format!(
            "Tus controles (scripts/check.sh) nombran herramientas que omaBOT no encuentra: {}.",
            missing.join(", ")
        ));
    }
    check(
        id,
        DoctorStatus::Warning,
        false,
        detail.join(" "),
        Some(
            "Si te funcionan en la terminal, están en una carpeta que omaBOT no mira: enlázalas \
             desde ~/.local/bin. Si no, instálalas.",
        ),
    )
}

/// Carpetas de programas que se ignoran porque otros pueden escribir en ellas. Es el motivo de que
/// falte algo que en la terminal sí está.
pub(crate) fn rejected_dirs_check(rejected: &[std::path::PathBuf]) -> Option<DoctorCheck> {
    if rejected.is_empty() {
        return None;
    }
    let quoted: Vec<String> = rejected
        .iter()
        .map(|dir| format!("'{}'", dir.display().to_string().replace('\'', "'\\''")))
        .collect();
    Some(check(
        "service.tool_dirs",
        DoctorStatus::Warning,
        false,
        format!(
            "omaBOT no usa los programas de estas carpetas, porque otras cuentas o tu grupo pueden \
             cambiarlos: {}.",
            quoted.join(", ")
        ),
        Some(&format!(
            "Si son solo tuyas, ejecuta: chmod go-w -- {}",
            quoted.join(" ")
        )),
    ))
}

/// 1Password dentro del servicio. `works`: el gestor de usuario puede ejecutarlo fuera.
#[cfg(target_os = "linux")]
pub(crate) fn onepassword_check(works: bool) -> DoctorCheck {
    let id = "service.onepassword";
    if works {
        return check(
            id,
            DoctorStatus::Ok,
            false,
            "omaBOT puede ejecutar programas fuera de su servicio, que es lo que necesita 1Password. \
             No se ha ejecutado 1Password ni comprobado tu cuenta.",
            None,
        );
    }
    check(
        id,
        DoctorStatus::Warning,
        false,
        "1Password no funcionará: el gestor de servicios de tu usuario no puede ejecutarlo.",
        Some("Comprueba que `systemd-run --user --wait true` funciona y reinicia omabotd."),
    )
}

/// Pantalla en la que abrir el navegador al tomar el control.
pub(crate) fn display_check(present: bool) -> DoctorCheck {
    let id = "service.display";
    if present {
        return check(
            id,
            DoctorStatus::Ok,
            false,
            "Hay una sesión gráfica en la que abrir el navegador.",
            None,
        );
    }
    check(
        id,
        DoctorStatus::Unavailable,
        false,
        "omaBOT no ve ninguna sesión gráfica: no podrás tomar el control del navegador de un bot.",
        Some(
            "Inicia sesión en tu escritorio. Si ya lo has hecho, ejecuta en una terminal suya \
             `systemctl --user import-environment WAYLAND_DISPLAY DISPLAY` y repite.",
        ),
    )
}

/// Todas las comprobaciones de esta sección. `scripts`: los controles de cada proyecto.
pub(crate) async fn service_checks(scripts: Vec<std::path::PathBuf>) -> Vec<DoctorCheck> {
    let tools = tokio::task::spawn_blocking(move || {
        let of_projects = scripts
            .iter()
            .filter_map(|script| std::fs::read_to_string(script).ok())
            .flat_map(|script| tools_in_script(&script))
            .collect();
        let tools = tools_check(&omabot_engines::tool_path(), of_projects);
        let rejected = rejected_dirs_check(&omabot_engines::rejected_tool_dirs());
        std::iter::once(tools).chain(rejected).collect()
    });
    let mut checks: Vec<DoctorCheck> = tools.await.unwrap_or_default();
    #[cfg(target_os = "linux")]
    {
        if crate::outside_run::needed() && Path::new("/usr/bin/op").exists() {
            checks.push(onepassword_check(crate::outside_run::available().await));
        }
        if crate::service_view::is_service() {
            let environment = crate::service_view::graphical_environment().await;
            checks.push(display_check(
                crate::service_view::has_display(&environment).await,
            ));
        }
    }
    checks
}

// ───────────────────── Git, llavero, disco y reflink ─────────────────────

/// Git, llavero, espacio en disco y reflink en la ruta de worktrees. `repos`: los
/// repositorios de los que salen los worktrees.
pub(crate) async fn host_checks(config: &crate::Config, repos: Vec<PathBuf>) -> Vec<DoctorCheck> {
    let (git, keyring, disk, reflink) = tokio::join!(
        version(Path::new("git")),
        secrets::probe(config.secrets),
        disk_probe(&config.data_dir),
        reflink_probe(&config.data_dir, repos),
    );
    vec![
        version_check("git", true, git),
        keyring_check(keyring),
        disk_check(disk),
        reflink_check(reflink),
    ]
}

pub(crate) async fn run_command(program: &Path, args: &[&std::ffi::OsStr]) -> io::Result<Vec<u8>> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command.env("PATH", std::env::var_os("PATH").unwrap_or_default());
    timeout(DEADLINE, async {
        let mut child = command.spawn()?;
        let mut out = Vec::new();
        child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout no disponible"))?
            .take(4097)
            .read_to_end(&mut out)
            .await?;
        if out.len() > 4096 || !child.wait().await?.success() {
            return Err(io::Error::other("falló la comprobación"));
        }
        Ok(out)
    })
    .await
    .map_err(|_| io::Error::other("comprobación agotada"))?
}

async fn version(program: &Path) -> Option<String> {
    let out = run_command(program, &["--version".as_ref()]).await.ok()?;
    parse_version(&out)
}

fn parse_version(out: &[u8]) -> Option<String> {
    let first = std::str::from_utf8(out).ok()?.lines().next()?;
    first
        .split_ascii_whitespace()
        .map(|part| part.trim_start_matches('v'))
        .find(|token| {
            token.len() <= 24
                && (2..=3).contains(&token.split('.').count())
                && token.split('.').all(|segment| {
                    !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
        .map(str::to_owned)
}

fn version_check(id: &str, critical: bool, result: Option<String>) -> DoctorCheck {
    if let Some(version) = result {
        check(
            id,
            DoctorStatus::Ok,
            critical,
            format!("Versión {version}."),
            None,
        )
    } else {
        check(
            id,
            if critical {
                DoctorStatus::Failed
            } else {
                DoctorStatus::Warning
            },
            critical,
            "No hay una versión verificable del ejecutable.",
            Some("Instala la herramienta o revisa el PATH del servicio y su comando --version."),
        )
    }
}

fn keyring_check(result: KeyringStatus) -> DoctorCheck {
    let (status, critical) = match result {
        KeyringStatus::Ready => (DoctorStatus::Ok, true),
        KeyringStatus::TemporaryBackend => (DoctorStatus::Warning, false),
        _ => (DoctorStatus::Failed, true),
    };
    let (_, detail, suggestion) = secrets::guidance(result);
    check("keyring", status, critical, detail, suggestion)
}

#[cfg(not(target_os = "linux"))]
async fn disk_probe(data_dir: &Path) -> Option<u64> {
    // Sin `df --output` (macOS): la misma medida que el aviso de disco.
    let data_dir = std::path::absolute(data_dir).ok()?;
    if !data_dir.exists() {
        return None;
    }
    crate::disk::probe(&data_dir).await.ok().map(|fs| fs.free)
}

#[cfg(target_os = "linux")]
async fn disk_probe(data_dir: &Path) -> Option<u64> {
    let data_dir = std::path::absolute(data_dir).ok()?;
    let result = run_command(
        Path::new("df"),
        &[
            "--output=avail".as_ref(),
            "-B1".as_ref(),
            "--".as_ref(),
            data_dir.as_os_str(),
        ],
    )
    .await
    .ok()?;
    parse_space(&result)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_space(output: &[u8]) -> Option<u64> {
    let mut lines = std::str::from_utf8(output).ok()?.lines();
    lines.next()?;
    let available = lines.next()?.trim().parse().ok()?;
    lines.next().is_none().then_some(available)
}

fn disk_check(available: Option<u64>) -> DoctorCheck {
    match available {
        Some(bytes) if bytes >= LOW_SPACE_BYTES => check(
            "disk",
            DoctorStatus::Ok,
            true,
            format!("Espacio disponible: {bytes} bytes."),
            None,
        ),
        Some(_) => check(
            "disk",
            DoctorStatus::Failed,
            true,
            "Menos de 512 MiB disponibles en la ubicación de datos.",
            Some("Libera espacio antes de iniciar nuevos turnos o worktrees."),
        ),
        None => check(
            "disk",
            DoctorStatus::Failed,
            true,
            "No se pudo verificar el espacio disponible.",
            Some("Comprueba el sistema de archivos de datos y la disponibilidad de df."),
        ),
    }
}

/// Umbral del aviso de poco disco (#388): aviso con lo que más ocupa y cómo liberar.
pub(crate) fn disk_threshold_check(disk: &omabot_proto::DiskStatus) -> DoctorCheck {
    use omabot_proto::fmt_bytes;
    let id = "disk.threshold";
    if disk.filesystems.is_empty() {
        return check(
            id,
            DoctorStatus::Unavailable,
            false,
            format!(
                "No se pudo medir el disco{}.",
                disk.error
                    .as_deref()
                    .map(|e| format!(": {e}"))
                    .unwrap_or_default()
            ),
            None,
        );
    }
    let fs: Vec<String> = disk
        .filesystems
        .iter()
        .map(|f| {
            format!(
                "{} libres de {} en {}",
                fmt_bytes(f.free_bytes),
                fmt_bytes(f.total_bytes),
                f.mount.as_deref().unwrap_or(&f.path)
            )
        })
        .collect();
    let top: Vec<String> = disk
        .breakdown
        .iter()
        .filter(|i| i.size_bytes > 0)
        .take(3)
        .map(|i| {
            let what = match i.kind {
                omabot_proto::DiskItemKind::Worktrees => "worktrees",
                omabot_proto::DiskItemKind::Checkpoints => "puntos de control (tamaño lógico)",
                omabot_proto::DiskItemKind::Targets => "target/",
                omabot_proto::DiskItemKind::Archive => "parches archivados",
                omabot_proto::DiskItemKind::Logs => "logs",
                omabot_proto::DiskItemKind::Data => "datos",
                omabot_proto::DiskItemKind::Other => "otros",
            };
            format!("{what} {}", fmt_bytes(i.size_bytes))
        })
        .collect();
    let mut detail = fs.join("; ");
    if !top.is_empty() {
        detail.push_str(&format!(". omaBOT ocupa: {}", top.join(", ")));
    }
    if let Some(n) = disk.freeable_bytes.filter(|n| *n > 0) {
        detail.push_str(&format!(
            ". Se pueden liberar {} sin perder trabajo",
            fmt_bytes(n)
        ));
    }
    detail.push('.');
    if disk.low {
        check(
            id,
            DoctorStatus::Warning,
            false,
            format!("Por debajo del umbral de aviso: {detail}"),
            Some("Mira qué se puede borrar con `omabot disco liberar` (pide confirmación)."),
        )
    } else {
        check(id, DoctorStatus::Ok, false, detail, None)
    }
}

/// Procesos que lanzó omaBOT por los bots y siguen vivos sin nada en marcha (#389).
pub(crate) fn processes_check(list: &[omabot_proto::BotProcess]) -> DoctorCheck {
    let id = "processes";
    let leftovers = list.iter().filter(|p| !p.active).count();
    if leftovers == 0 {
        return check(
            id,
            DoctorStatus::Ok,
            false,
            format!(
                "Procesos de los bots vivos: {} (ninguno suelto).",
                list.len()
            ),
            None,
        );
    }
    check(
        id,
        DoctorStatus::Warning,
        false,
        format!(
            "{leftovers} procesos que lanzaron los bots siguen vivos sin turno ni orden en marcha."
        ),
        Some("Revísalos con `omabot procesos` y páralos con `omabot procesos parar --restos`."),
    )
}

/// Peticiones condicionales a la forja (#390): cuántas se han ahorrado con un 304.
pub(crate) fn forge_cache_check(stats: omabot_forge::CacheStats) -> DoctorCheck {
    check(
        "forge.cache",
        DoctorStatus::Ok,
        false,
        format!(
            "Consultas a la forja con ETag desde el arranque: {}; sin cambios (304, sin gastar \
             cuota): {}; respuestas guardadas: {}.",
            stats.conditional, stats.not_modified, stats.entries
        ),
        None,
    )
}

#[derive(Clone, Copy)]
enum Reflink {
    Supported,
    Unsupported,
    /// Los worktrees están en otro disco que `other` de los `total` repositorios (#1690).
    OtherDisk {
        other: usize,
        total: usize,
    },
    PathMissing,
    Unverified,
}

async fn reflink_probe(data_dir: &Path, repos: Vec<PathBuf>) -> Reflink {
    let Ok(data_dir) = std::path::absolute(data_dir) else {
        return Reflink::Unverified;
    };
    let worktrees = data_dir.join("worktrees");
    let temp = tokio::task::spawn_blocking(move || -> Result<_, Reflink> {
        if !worktrees.is_dir() {
            return Err(Reflink::PathMissing);
        }
        let other = repos
            .iter()
            .filter(|repo| clone_support(repo, &worktrees) == CloneSupport::OtherDisk)
            .count();
        if other > 0 {
            let total = repos.len();
            return Err(Reflink::OtherDisk { other, total });
        }
        let temp = tempfile::Builder::new()
            .prefix(".doctor-")
            .tempdir_in(worktrees)
            .map_err(|_| Reflink::Unverified)?;
        std::fs::write(temp.path().join("source"), b"omabot-doctor")
            .map_err(|_| Reflink::Unverified)?;
        Ok(temp)
    });
    let temp = match timeout(DEADLINE, temp).await {
        Ok(Ok(Ok(temp))) => temp,
        Ok(Ok(Err(reason))) => return reason,
        _ => return Reflink::Unverified,
    };
    let from = temp.path().join("source");
    let to = temp.path().join("copy");
    match run_command(
        Path::new("cp"),
        &[
            "--reflink=always".as_ref(),
            "--".as_ref(),
            from.as_os_str(),
            to.as_os_str(),
        ],
    )
    .await
    {
        Ok(_) => Reflink::Supported,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Reflink::Unverified,
        // Nunca se imprime stderr. Un fallo de cp no distingue rechazo del
        // sistema de archivos de un problema del propio comando.
        Err(_) => Reflink::Unsupported,
    }
}

fn reflink_check(result: Reflink) -> DoctorCheck {
    let (status, detail, suggestion) = match result {
        Reflink::OtherDisk { other, total } => {
            use omabot_proto::fmt_bytes;
            let detail = format!(
                "Las copias de trabajo están en otro disco que {other} de {total} repositorios: \
                 desde ellos no se puede clonar por reflink. node_modules se copia de forma \
                 normal (hasta {} por carpeta y dejando {} libres) y target no se copia: la \
                 primera compilación empieza desde cero.",
                fmt_bytes(crate::worktrees::MAX_PLAIN_COPY_BYTES),
                fmt_bytes(omabot_store::daily::RESERVE_BYTES),
            );
            return check(
                "reflink",
                DoctorStatus::Warning,
                false,
                detail,
                Some(
                    "Funciona, pero más lento. Para clonar al instante, ten los datos de omaBOT y los repositorios en el mismo disco.",
                ),
            );
        }
        Reflink::Supported => (
            DoctorStatus::Ok,
            "La ruta de worktrees admite reflink.",
            None,
        ),
        Reflink::Unsupported => {
            return check(
                "reflink",
                DoctorStatus::Warning,
                false,
                format!(
                    "No se pudo confirmar el reflink en la ruta de worktrees. Si el sistema no lo admite, node_modules se intentará copiar de forma normal (hasta {} por carpeta y dejando {} libres); target no se copia.",
                    omabot_proto::fmt_bytes(crate::worktrees::MAX_PLAIN_COPY_BYTES),
                    omabot_proto::fmt_bytes(omabot_store::daily::RESERVE_BYTES),
                ),
                Some(
                    "Revisa los permisos y el soporte del sistema de archivos. Si no hay reflink, la copia de node_modules puede tardar más.",
                ),
            );
        }
        Reflink::PathMissing => (
            DoctorStatus::Unavailable,
            "Aún no existe la ruta de worktrees.",
            Some("Vuelve a ejecutar doctor una vez configurados los worktrees."),
        ),
        Reflink::Unverified => (
            DoctorStatus::Unavailable,
            "No se pudo iniciar la comprobación de reflink.",
            Some("Revisa permisos en los worktrees y la disponibilidad de cp."),
        ),
    };
    check("reflink", status, false, detail, suggestion)
}

// ───────────────────── Mantener despierto (#386) ─────────────────────

/// Resultado de tomar y soltar al momento un inhibidor como el de los turnos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InhibitProbe {
    /// logind lo concedió.
    Granted,
    /// No está `systemd-inhibit`.
    Missing,
    /// Está, pero falló (logind no responde o no lo permite).
    Refused,
}

/// Toma y suelta al instante (`… true`) el mismo inhibidor que los turnos. `None` si está
/// apagado.
pub(crate) async fn inhibit_probe(config: &crate::KeepAwakeConfig) -> Option<InhibitProbe> {
    if config.mode == omabot_proto::KeepAwakeMode::Off {
        return None;
    }
    let what = format!("--what={}", config.what());
    let args: [&std::ffi::OsStr; 5] = [
        what.as_ref(),
        "--who=omaBOT".as_ref(),
        "--why=omabot doctor".as_ref(),
        "--mode=block".as_ref(),
        "true".as_ref(),
    ];
    Some(match run_command(&config.program, &args).await {
        Ok(_) => InhibitProbe::Granted,
        Err(e) if e.kind() == io::ErrorKind::NotFound => InhibitProbe::Missing,
        Err(_) => InhibitProbe::Refused,
    })
}

/// `keep_awake`: si se puede impedir la suspensión mientras los bots trabajan y si ahora se
/// está haciendo. Nunca es crítica: sin ella, omaBOT funciona igual.
pub(crate) fn keep_awake_check(
    status: &omabot_proto::KeepAwakeStatus,
    probe: Option<InhibitProbe>,
) -> DoctorCheck {
    let id = "keep_awake";
    match probe {
        None => check(
            id,
            DoctorStatus::Ok,
            false,
            "Desactivado (OMABOT_KEEP_AWAKE=off): el equipo puede suspenderse con bots trabajando.",
            None,
        ),
        Some(InhibitProbe::Missing) => check(
            id,
            DoctorStatus::Unavailable,
            false,
            "No está systemd-inhibit: no se puede impedir que el equipo se suspenda mientras los bots trabajan.",
            Some("Instala systemd-inhibit (systemd) o pon OMABOT_KEEP_AWAKE=off."),
        ),
        Some(InhibitProbe::Refused) => check(
            id,
            DoctorStatus::Warning,
            false,
            "logind no deja tomar el inhibidor de suspensión.",
            Some("Comprueba que logind responde y que la sesión del daemon está activa (polkit)."),
        ),
        Some(InhibitProbe::Granted) => {
            let detail = format!(
                "Modo {}; logind lo permite. {}.",
                status.mode.as_str(),
                status.line()
            );
            match &status.problem {
                Some(_) => check(
                    id,
                    DoctorStatus::Warning,
                    false,
                    detail,
                    Some("Mira el log del daemon («mantener despierto»)."),
                ),
                None => check(id, DoctorStatus::Ok, false, detail, None),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tools_of_a_script_are_looked_up_in_the_path_of_the_service() {
        let script = "#!/usr/bin/env bash\n# usa node y docker\nset -e\nnpm ci && cargo test\n\
             echo \"$(go version)\"; ./scripts/make/x.sh; CARGO_HOME=/x npm-check\n";
        let tools = tools_in_script(script);
        assert_eq!(
            tools.iter().copied().collect::<Vec<_>>(),
            ["cargo", "go", "npm"]
        );

        let dir = tempfile::tempdir().unwrap();
        let add = |name: &str, mode| {
            let file = dir.path().join(name);
            std::fs::write(&file, "").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        for tool in OWN_TOOLS.iter().chain(&["npm", "go"]) {
            add(tool, 0o755);
        }
        // Está, pero no se puede ejecutar.
        add("cargo", 0o644);
        let path = dir.path().as_os_str();
        let check = tools_check(path, tools);
        assert_eq!(check.status, DoctorStatus::Warning);
        assert!(
            check.detail.ends_with("no encuentra: cargo."),
            "{}",
            check.detail
        );
        assert_eq!(tools_check(path, BTreeSet::new()).status, DoctorStatus::Ok);
        assert!(rejected_dirs_check(&[]).is_none());
        let check = rejected_dirs_check(&["/casa/.cargo".into(), "/casa/mi bin".into()]).unwrap();
        let fix = "chmod go-w -- '/casa/.cargo' '/casa/mi bin'";
        assert!(check.suggestion.unwrap().ends_with(fix));
        let check = tools_check("/no/existe".as_ref(), BTreeSet::new());
        assert!(check.detail.contains("bash, git"), "{}", check.detail);
    }

    fn cli(id: &str, status: EngineStatus) -> EngineInfo {
        EngineInfo {
            id: id.into(),
            display_name: match id {
                "claude" => "Claude Code",
                "codex" => "Codex",
                _ => "Simulado",
            }
            .into(),
            kind: omabot_engines::EngineKind::Cli,
            available: status == EngineStatus::Ready,
            personal_session_only: status != EngineStatus::NotInstalled,
            status,
            version: None,
            models: vec![],
            detail: Some("Sonda ficticia en /home/ejemplo".into()),
            next_step: Some("Consulta /home/ejemplo".into()),
            install: None,
        }
    }

    #[test]
    fn first_engine_reports() {
        for id in ["claude", "codex"] {
            let activation = format!("OMABOT_ENGINE={id}");
            for (status, normal, hint) in [
                (
                    EngineStatus::NotInstalled,
                    DoctorStatus::Unavailable,
                    "Instala",
                ),
                (
                    EngineStatus::NeedsLogin,
                    DoctorStatus::Warning,
                    "Inicia sesión",
                ),
                (EngineStatus::Ready, DoctorStatus::Ok, activation.as_str()),
            ] {
                let info = cli(id, status.clone());
                for (default, bots) in [
                    ("fake", &[][..]),
                    (id, &[]),
                    (id, &["default"]),
                    (id, &[""]),
                    ("fake", &[id]),
                ] {
                    let checks = engine_checks(
                        default,
                        bots.iter().copied(),
                        std::slice::from_ref(&info),
                        |s| omabot_proto::paths::tilde_home(s, "/home/ejemplo"),
                    );
                    let report = omabot_proto::DoctorReport::new(checks);
                    let json = serde_json::to_value(&report).unwrap();
                    assert_eq!(json["schema_version"], 1);
                    assert!(!json.to_string().contains("/home/ejemplo"));
                    let engine = report.checks.last().unwrap();
                    assert_eq!(engine.id, format!("engine.{id}"));
                    assert_eq!(engine.detail.contains("predeterminado"), default == id);
                    assert_eq!(engine.detail.contains("lo usa algún bot"), !bots.is_empty());
                    let critical = default == id || !bots.is_empty();
                    assert_eq!(engine.critical, critical);
                    let expected = if critical && status == EngineStatus::NotInstalled {
                        DoctorStatus::Failed
                    } else {
                        normal
                    };
                    assert_eq!(engine.status, expected);
                    assert_eq!(json["ok"], expected != DoctorStatus::Failed);
                    if default == "fake" {
                        let fake = &report.checks[0];
                        assert_eq!(fake.id, "engine.default");
                        assert_eq!(fake.status, DoctorStatus::Warning);
                        assert!(!fake.critical);
                        let step = fake.suggestion.as_deref().unwrap();
                        assert_eq!(
                            step.contains("OMABOT_ENGINE="),
                            status == EngineStatus::Ready
                        );
                        assert!(step.contains(hint), "{step}");
                    }
                }
            }
        }
    }

    #[test]
    fn first_engine_ollama_requires_a_model_even_when_ready() {
        let mut ollama = EngineInfo {
            id: "ollama".into(),
            display_name: "Ollama".into(),
            kind: EngineKind::Api,
            available: true,
            status: EngineStatus::Ready,
            personal_session_only: false,
            version: None,
            models: vec![],
            detail: None,
            next_step: None,
            install: None,
        };
        for empty in [true, false] {
            if !empty {
                ollama.models.push(omabot_engines::ModelInfo {
                    id: "demo".into(),
                    display_name: "Demo".into(),
                });
            }
            let detected = [cli("codex", EngineStatus::NeedsLogin), ollama.clone()];
            let checks = engine_checks("fake", std::iter::empty(), &detected, str::to_owned);
            let step = checks[0].suggestion.as_deref().unwrap();
            assert!(step.starts_with("Inicia sesión"), "{step}");
            let local = checks.iter().find(|c| c.id == "engine.ollama").unwrap();
            assert_eq!(local.status, DoctorStatus::Ok);
            assert!(!local.critical);
            let hint = local.suggestion.as_deref().unwrap();
            assert_eq!(hint.contains("Descarga"), empty);
            let action = if empty { "selecciónalo" } else { "selecciona" };
            assert!(hint.contains(action) && hint.contains("ficha del bot"));
            let report = omabot_proto::DoctorReport::new(checks);
            assert!(report.ok);
            let json = serde_json::to_string(&report).unwrap();
            assert!(!json.contains("OMABOT_ENGINE="));
        }
    }

    #[test]
    fn first_engine_prefers_ready_then_login_and_ignores_fake() {
        let mut detected = [
            cli("claude", EngineStatus::NotInstalled),
            cli("codex", EngineStatus::NeedsLogin),
            cli("fake", EngineStatus::Ready),
        ];
        let checks = engine_checks("fake", ["default"].into_iter(), &detected, str::to_owned);
        assert!(checks[0].detail.contains("lo usa algún bot"));
        assert!(
            checks[0]
                .suggestion
                .as_ref()
                .unwrap()
                .starts_with("Inicia sesión")
        );
        detected[1] = cli("codex", EngineStatus::Ready);
        let check = fake_engine_check(&detected, false);
        assert!(check.suggestion.unwrap().contains("OMABOT_ENGINE=codex"));
    }

    /// #765: el paso siguiente puede nombrar rutas del equipo; en el informe compartible se
    /// redacta igual que el detalle, sin perder el motivo.
    #[test]
    fn engine_suggestion_is_shareable() {
        let home = "/home/persona-ficticia";
        let step = format!(
            "curl está en \"{home}/.local/bin/curl\", pero omaBOT no puede usarlo. No se puede usar \"{home}/.local\": permite escritura al grupo y no se puede acreditar que sea privado."
        );
        let info = omabot_engines::EngineInfo {
            id: "claude".into(),
            display_name: "Claude Code".into(),
            kind: omabot_engines::EngineKind::Cli,
            available: false,
            status: omabot_engines::EngineStatus::NotInstalled,
            personal_session_only: true,
            version: None,
            models: Vec::new(),
            detail: Some(format!("No está en \"{home}/.local/bin\".")),
            next_step: Some(step),
            install: None,
        };
        let check = engine_check(&info, false, true, |text| {
            omabot_proto::paths::tilde_home(text, home)
        });
        let suggestion = check.suggestion.unwrap();
        assert!(!suggestion.contains(home), "{suggestion}");
        assert!(
            suggestion.contains("\"~/.local/bin/curl\"") && suggestion.contains("\"~/.local\""),
            "{suggestion}"
        );
        assert!(
            suggestion.contains("permite escritura al grupo"),
            "{suggestion}"
        );
        assert!(!check.detail.contains(home), "{}", check.detail);
    }

    #[test]
    fn keep_awake_is_never_critical_and_says_what_it_does() {
        use omabot_proto::{AwakeWork, KeepAwakeMode, KeepAwakeStatus};
        let off = keep_awake_check(
            &KeepAwakeStatus {
                mode: KeepAwakeMode::Off,
                ..Default::default()
            },
            None,
        );
        assert_eq!((off.status, off.critical), (DoctorStatus::Ok, false));
        let busy = KeepAwakeStatus {
            holding: true,
            work: AwakeWork {
                turns: 2,
                ..Default::default()
            },
            ..Default::default()
        };
        let ok = keep_awake_check(&busy, Some(InhibitProbe::Granted));
        assert_eq!(ok.status, DoctorStatus::Ok);
        assert_eq!(
            ok.detail,
            "Modo auto; logind lo permite. manteniendo despierto: 2 turnos."
        );
        let missing = keep_awake_check(&busy, Some(InhibitProbe::Missing));
        assert_eq!(missing.status, DoctorStatus::Unavailable);
        assert!(!missing.critical && missing.suggestion.is_some());
        assert_eq!(
            keep_awake_check(&busy, Some(InhibitProbe::Refused)).status,
            DoctorStatus::Warning
        );
        let problem = KeepAwakeStatus {
            problem: Some("batería al 9 %".into()),
            ..busy
        };
        let w = keep_awake_check(&problem, Some(InhibitProbe::Granted));
        assert_eq!(w.status, DoctorStatus::Warning);
        assert!(w.detail.contains("batería al 9 %"), "{}", w.detail);
    }

    #[tokio::test]
    async fn keep_awake_probe_reports_a_missing_program() {
        let mut cfg = crate::KeepAwakeConfig::off();
        assert_eq!(inhibit_probe(&cfg).await, None);
        cfg.mode = omabot_proto::KeepAwakeMode::Auto;
        cfg.program = std::path::PathBuf::from("/nonexistent/omabot-systemd-inhibit");
        assert_eq!(inhibit_probe(&cfg).await, Some(InhibitProbe::Missing));
    }

    #[test]
    fn usage_limit_lists_sleeping_bots() {
        let c = usage_limit_check("claude", &["Coordi".into(), "Dev".into()]);
        assert_eq!(c.id, "engine.claude.usage_limit");
        assert_eq!(c.status, DoctorStatus::Warning);
        assert!(!c.critical);
        assert!(c.detail.starts_with("2 bots esperando"), "{}", c.detail);
        assert!(c.detail.contains("Coordi, Dev"));
    }

    #[test]
    fn version_filters_paths_and_other_output() {
        let path = b"git version 2.45.1 /ruta/privada\nOTRA_LINEA";
        assert_eq!(parse_version(path).as_deref(), Some("2.45.1"));
        assert!(parse_version(b"/ruta/privada v.2.1").is_none());
        assert!(parse_version(b"AUTH=TOKEN /path/1.2.3").is_none());
        assert!(parse_version(b"ip local 192.0.2.1").is_none());
        assert!(parse_version(b"\xff").is_none());
        assert_eq!(
            version_check("engine.codex", false, None).status,
            DoctorStatus::Warning
        );
        assert!(version_check("git", true, None).critical);
    }

    #[test]
    fn handles_space_limits_and_invalid_output() {
        assert_eq!(parse_space(b"Avail\n 536870912\n"), Some(LOW_SPACE_BYTES));
        assert_eq!(parse_space(b"Avail\n -1\n"), None);
        assert_eq!(parse_space(b"Avail\n 5\n 9\n"), None);
        assert_eq!(disk_check(Some(LOW_SPACE_BYTES)).status, DoctorStatus::Ok);
        assert_eq!(
            disk_check(Some(LOW_SPACE_BYTES - 1)).status,
            DoctorStatus::Failed
        );
        assert_eq!(disk_check(None).status, DoctorStatus::Failed);
    }

    #[test]
    fn keyring_and_reflink_classification_is_explicit() {
        assert_eq!(keyring_check(KeyringStatus::Ready).status, DoctorStatus::Ok);
        assert!(!keyring_check(KeyringStatus::TemporaryBackend).critical);
        assert!(keyring_check(KeyringStatus::NoProvider).critical);
        assert_eq!(
            keyring_check(KeyringStatus::Timeout).status,
            DoctorStatus::Failed
        );
        assert_eq!(reflink_check(Reflink::Supported).status, DoctorStatus::Ok);
        assert_eq!(
            reflink_check(Reflink::Unsupported).status,
            DoctorStatus::Warning
        );
        assert_eq!(
            reflink_check(Reflink::PathMissing).status,
            DoctorStatus::Unavailable
        );
        assert!(!reflink_check(Reflink::Unverified).critical);
    }

    #[tokio::test]
    async fn command_fixture_emits_only_a_version_and_bounds_output() {
        let marker = run_command(
            Path::new("/bin/sh"),
            &[
                "-c".as_ref(),
                r#"test -z "$HOME" && printf 'version 2.45.1\n'; printf 'no enviar' >&2"#.as_ref(),
            ],
        )
        .await
        .unwrap();
        assert_eq!(parse_version(&marker).as_deref(), Some("2.45.1"));
        assert!(!String::from_utf8_lossy(&marker).contains("no enviar"));
        let oversize = run_command(
            Path::new("/bin/sh"),
            &["-c".as_ref(), "printf '%4100s' 0".as_ref()],
        )
        .await;
        assert!(oversize.is_err());
    }

    #[tokio::test]
    async fn doubles_do_not_select_a_real_engine_or_touch_the_keyring() {
        assert!(
            version(Path::new("/no-omabot-doctor-fixture"))
                .await
                .is_none()
        );
        assert!(matches!(
            secrets::probe(crate::config::SecretsBackend::Memory).await,
            KeyringStatus::TemporaryBackend
        ));
        let temp = tempfile::tempdir().unwrap();
        assert!(matches!(
            reflink_probe(temp.path(), Vec::new()).await,
            Reflink::PathMissing
        ));
        assert!(!temp.path().join("worktrees").exists());
    }

    #[tokio::test]
    async fn reflink_says_when_worktrees_are_on_another_disk() {
        use std::os::unix::fs::MetadataExt;
        let result = reflink_check(Reflink::OtherDisk { other: 1, total: 2 });
        assert_eq!(result.status, DoctorStatus::Warning);
        assert!(!result.critical);
        for text in [
            "otro disco que 1 de 2",
            "node_modules",
            "target no se copia",
        ] {
            assert!(result.detail.contains(text), "{}", result.detail);
        }

        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let shm = Path::new("/dev/shm");
        if !shm
            .metadata()
            .is_ok_and(|m| m.dev() != here.metadata().unwrap().dev())
        {
            eprintln!("/dev/shm no es otro disco: prueba omitida");
            return;
        }
        let data = tempfile::tempdir_in(shm).unwrap();
        std::fs::create_dir(data.path().join("worktrees")).unwrap();
        let near = tempfile::tempdir_in(shm).unwrap();
        std::fs::write(near.path().join("a"), "x").unwrap();
        let repos = vec![here.to_path_buf(), near.path().to_path_buf()];
        assert!(matches!(
            reflink_probe(data.path(), repos).await,
            Reflink::OtherDisk { other: 1, total: 2 }
        ));
    }
}
