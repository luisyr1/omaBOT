//! Cómo instalar o actualizar la CLI de un motor (#230). Solo se **sugiere** el comando:
//! omaBOT nunca lo ejecuta, y la persona lo copia a su terminal si quiere.
//!
//! Para una CLI instalada solo hay sugerencia si el origen se **confirma**:
//!
//! - **npm global**: el ejecutable resuelto está en `<prefijo>/bin/` y apunta a
//!   `<prefijo>/lib/node_modules/<paquete>/`. El paquete es el conocido de ese motor y su
//!   `package.json` lo confirma. Una dependencia local de un proyecto no cuenta.
//! - **pacman (repositorios)**: el `pacman` del sistema (`/usr/bin/pacman`, de root y no
//!   escribible por otros; nunca el primero del PATH) da el paquete dueño
//!   (`pacman -Qqo`), y ese paquete está en las bases de datos de sincronización
//!   (`pacman -Si`). Un paquete ajeno a los repositorios (AUR, local o privado) o una consulta
//!   que falla dejan el origen como desconocido: no se sugiere nada.
//! - **instalador oficial** (Claude Code): el ejecutable vive bajo
//!   `$HOME/.local/share/claude/`.
//!
//! Para una que falta, solo se sugiere una orden cuyas herramientas están en el equipo, por
//! este orden (#758): el instalador de Omarchy; npm, si se puede escribir en su prefijo sin
//! ser administrador (el de la distribución no suele permitirlo); y el instalador oficial del
//! motor, si hay `curl`. Sin nada de eso no hay orden, sino pasos manuales
//! ([`manual_steps`]). Los comandos se arman con constantes y nombres de paquete conocidos o
//! validados; nunca llevan rutas ni texto sin sanear, y el operando de npm va detrás de `--`.

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{process::Command, time::timeout};

use crate::{
    ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_CODEX_APP, ENGINE_GROK, ENGINE_HERMES,
    executable::{LookupError, Search},
};

const QUERY_TIMEOUT: Duration = Duration::from_millis(1500);
/// Paquete npm de Claude Code.
const NPM_CLAUDE: &str = "@anthropic-ai/claude-code";
/// Paquete npm de Codex.
const NPM_CODEX: &str = "@openai/codex";
/// Únicos `pacman` que se consultan: los del sistema, nunca el PATH del daemon.
const SYSTEM_PACMAN: &[&str] = &["/usr/bin/pacman"];

/// ¿Instalar o actualizar?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallAction {
    Install,
    Update,
}

/// De dónde viene (o vendría) la CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMethod {
    Omarchy,
    Npm,
    Pacman,
    Official,
}

/// Comando sugerido para instalar o actualizar la CLI de un motor. No se ejecuta nunca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallHint {
    pub action: InstallAction,
    pub method: InstallMethod,
    /// Comando para copiar a una terminal.
    pub command: String,
    /// Aclaración para la persona.
    pub note: Option<String>,
}

/// Origen confirmado de una CLI instalada. Sin confirmación no hay sugerencia.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    /// Paquete npm global del motor, confirmado por la ruta y su `package.json`.
    NpmGlobal(&'static str),
    /// Paquete de los repositorios de pacman, confirmado por `pacman -Si`.
    PacmanRepo(String),
    /// Instalador oficial de Claude Code.
    ClaudeOfficial,
    /// No se ha podido confirmar (consulta fallida, paquete ajeno, ruta desconocida…).
    Unknown,
}

/// Lo que se sabe del sistema para elegir el comando (separado para probarlo sin procesos).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Facts {
    installed: bool,
    origin: Origin,
    /// Hay `node` y un `npm` que instala paquetes globales sin ser administrador (no se ejecutan).
    npm: bool,
    curl: bool,
    bash: bool,
    git: bool,
    omarchy: bool,
    /// Herramientas que están en el equipo pero no se pueden usar (#765). Una herramienta
    /// rechazada cuenta como no disponible.
    rejected: Vec<RejectedTool>,
}

/// Herramienta que está en el equipo, pero que no supera la comprobación de permisos.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RejectedTool {
    name: &'static str,
    /// Dónde está y por qué no se usa.
    why: String,
    /// Qué hacer para poder usarla.
    fix: String,
}

/// Instalador oficial de un motor para Linux, tal como lo publica su proveedor. Un motor sin
/// orden documentada por su proveedor no se añade aquí.
struct Official {
    command: &'static str,
    /// La orden termina en `| bash`; las demás, en `| sh`.
    bash: bool,
    /// El instalador se detiene si no hay `git`.
    git: bool,
    /// Página del proveedor con los requisitos y otras formas de instalarlo.
    docs: &'static str,
    requirement: Option<&'static str>,
}

/// Órdenes comprobadas en la página de `docs` el 2026-12-11.
fn official(id: &str) -> Option<Official> {
    Some(match id {
        ENGINE_CLAUDE => Official {
            command: "curl -fsSL https://claude.ai/install.sh | bash",
            bash: true,
            git: false,
            docs: "https://code.claude.com/docs/en/setup",
            requirement: None,
        },
        ENGINE_CODEX | ENGINE_CODEX_APP => Official {
            command: "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            bash: false,
            git: false,
            docs: "https://github.com/openai/codex",
            requirement: None,
        },
        ENGINE_GROK => Official {
            command: "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
            bash: true,
            git: false,
            docs: "https://docs.x.ai/build/overview",
            requirement: Some("Necesita glibc 2.28 o posterior; no funciona en Alpine."),
        },
        ENGINE_HERMES => Official {
            command: "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
            bash: true,
            git: true,
            docs: "https://github.com/NousResearch/hermes-agent",
            requirement: Some(
                "Puede pedir tu contraseña para instalar libatomic, que necesita su Node.js.",
            ),
        },
        _ => return None,
    })
}

/// Qué hacer para instalar un motor cuando no hay ninguna orden que funcione en este equipo.
/// Distingue la herramienta que falta de la que está pero no se puede usar (#765).
fn manual_steps(id: &str, facts: &Facts) -> Option<String> {
    let official = official(id)?;
    let tools = match (official.bash, official.git) {
        (true, true) => "curl, bash y git",
        (true, false) => "curl y bash",
        (false, true) => "curl y git",
        (false, false) => "curl",
    };
    let needed = [
        ("curl", facts.curl, true),
        ("bash", facts.bash, official.bash),
        ("git", facts.git, official.git),
    ];
    let rejected: Vec<&RejectedTool> = facts
        .rejected
        .iter()
        .filter(|tool| needed.iter().any(|(n, _, need)| *n == tool.name && *need))
        .collect();
    if rejected.is_empty() {
        return Some(format!(
            "Para instalarlo hace falta {tools}. Instálalo con el gestor de paquetes de tu sistema y vuelve a comprobar: aparecerá la orden. Si prefieres hacerlo a mano, sigue los pasos del proveedor: {}",
            official.docs
        ));
    }
    let absent: Vec<&str> = needed
        .iter()
        .filter(|(name, usable, need)| {
            *need && !usable && !facts.rejected.iter().any(|tool| tool.name == *name)
        })
        .map(|(name, ..)| *name)
        .collect();
    let absent = if absent.is_empty() {
        String::new()
    } else {
        format!(
            " Falta {}: instálalo con el gestor de paquetes de tu sistema.",
            absent.join(" y ")
        )
    };
    // Primero la causa: la herramienta está, pero se rechaza. «Falta» solo para lo ausente.
    let mut text = String::new();
    for tool in &rejected {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&tool.why);
    }
    let mut fixes: Vec<&str> = Vec::new();
    for tool in &rejected {
        if !fixes.contains(&tool.fix.as_str()) {
            fixes.push(&tool.fix);
        }
    }
    for fix in fixes {
        text.push(' ');
        text.push_str(fix);
    }
    Some(format!(
        "{text}{absent} El instalador oficial usa {tools}: después vuelve a comprobar y aparecerá la orden. Si prefieres hacerlo a mano, sigue los pasos del proveedor: {}",
        official.docs
    ))
}

/// Por qué no se usa la herramienta `name`, que está en `found`, y cómo salir de ahí.
fn rejected_tool(name: &'static str, found: &Path, error: &LookupError) -> RejectedTool {
    let fix = match error.writable_component() {
        Some(component) => format!(
            "Quita a {component:?} la escritura de grupo y de otros (`chmod go-w`, con `sudo` si es del sistema). omaBOT no usa programas de rutas que otros pueden modificar."
        ),
        None => format!("Reinstala {name} con el gestor de paquetes de tu sistema."),
    };
    RejectedTool {
        name,
        why: format!(
            "{name} está en {found:?}, pero omaBOT no puede usarlo. {}",
            error.detail()
        ),
        fix,
    }
}

/// Paquete npm conocido de cada motor.
fn npm_package(id: &str) -> Option<&'static str> {
    match id {
        ENGINE_CLAUDE => Some(NPM_CLAUDE),
        ENGINE_CODEX | ENGINE_CODEX_APP => Some(NPM_CODEX),
        _ => None,
    }
}

fn is_cli_engine(id: &str) -> bool {
    matches!(
        id,
        ENGINE_CLAUDE | ENGINE_CODEX | ENGINE_CODEX_APP | ENGINE_GROK | ENGINE_HERMES
    )
}

/// Nombre de paquete de pacman válido: minúsculas, dígitos y `@._+-`, sin empezar por `-`
/// ni `.` (las reglas de `makepkg`).
fn valid_pacman_package(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with(['-', '.'])
        && name.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '@' | '.' | '_' | '+' | '-')
        })
}

/// Nombre de paquete npm válido: `nombre` o `@ámbito/nombre`, en minúsculas, con dígitos y
/// `._-`, sin empezar por `.`, `_` ni `-`.
fn valid_npm_package(name: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with(['.', '_', '-'])
            && p.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            })
    };
    if name.len() > 214 {
        return false;
    }
    match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, pkg)| part(scope) && part(pkg)),
        None => part(name),
    }
}

/// Elige el comando. `None` si no hay nada fiable que sugerir.
fn suggest(id: &str, facts: &Facts) -> Option<InstallHint> {
    if !is_cli_engine(id) {
        return None;
    }
    if !facts.installed {
        // El instalador de Omarchy no conoce Hermes: sigue con las demás opciones.
        let omarchy = match id {
            ENGINE_CLAUDE => Some("claude"),
            ENGINE_CODEX | ENGINE_CODEX_APP => Some("codex"),
            ENGINE_GROK => Some("grok"),
            _ => None,
        };
        if let Some(cli) = omarchy.filter(|_| facts.omarchy) {
            return Some(InstallHint {
                action: InstallAction::Install,
                method: InstallMethod::Omarchy,
                command: format!("omarchy-install-ai-cli {cli}"),
                note: Some("Usa una terminal que tenga el directorio del instalador de Omarchy en su PATH.".into()),
            });
        }
        let package = npm_package(id).filter(|p| valid_npm_package(p));
        if let Some(package) = package.filter(|_| facts.npm) {
            return Some(InstallHint {
                action: InstallAction::Install,
                method: InstallMethod::Npm,
                command: format!("npm install -g -- {package}"),
                note: None,
            });
        }
        let official = official(id)
            .filter(|o| facts.curl && (facts.bash || !o.bash) && (facts.git || !o.git))?;
        let requirement = official
            .requirement
            .map_or_else(String::new, |text| format!("{text} "));
        return Some(InstallHint {
            action: InstallAction::Install,
            method: InstallMethod::Official,
            command: official.command.to_owned(),
            note: Some(format!(
                "{requirement}Descarga y ejecuta el instalador del proveedor; no la lances con sudo. Requisitos y otras formas de instalarlo: {}",
                official.docs
            )),
        });
    }
    match &facts.origin {
        Origin::NpmGlobal(package) if Some(*package) == npm_package(id) => Some(InstallHint {
            action: InstallAction::Update,
            method: InstallMethod::Npm,
            command: format!("npm install -g -- {package}@latest"),
            note: None,
        }),
        Origin::PacmanRepo(package) if valid_pacman_package(package) => Some(InstallHint {
            action: InstallAction::Update,
            method: InstallMethod::Pacman,
            command: format!("sudo pacman -Syu {package}"),
            note: Some("Actualiza también el resto del sistema, como pide Arch.".into()),
        }),
        Origin::ClaudeOfficial if id == ENGINE_CLAUDE => Some(InstallHint {
            action: InstallAction::Update,
            method: InstallMethod::Official,
            command: "claude update".into(),
            note: None,
        }),
        _ => None,
    }
}

/// Paquete npm **global** del motor `id` al que pertenece la CLI. `resolved` es el
/// ejecutable tal como se encontró en el PATH y `target`, el fichero real tras resolver
/// enlaces. Hace falta:
///
/// - que `resolved` esté en `<prefijo>/bin/`;
/// - que `target` esté en `<prefijo>/lib/node_modules/<paquete>/`;
/// - que el paquete sea el conocido del motor;
/// - que su `package.json` lo confirme.
fn npm_global_package(id: &str, resolved: &Path, target: &Path) -> Option<&'static str> {
    let package = npm_package(id)?;
    let bin = resolved.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let prefix = std::fs::canonicalize(bin.parent()?).ok()?;
    let root = prefix.join("lib").join("node_modules").join(package);
    if !target.starts_with(&root) {
        return None;
    }
    let manifest: serde_json::Value =
        serde_json::from_slice(&read_manifest(&root.join("package.json"))?).ok()?;
    (manifest["name"].as_str() == Some(package)).then_some(package)
}

/// ¿Puede este `npm` instalar paquetes globales sin ser administrador? Tiene que ser el de
/// `<prefijo>/lib/node_modules/npm/` (nvm, mise, el paquete de nodejs.org) y el prefijo,
/// escribible. El de la distribución y los intermediarios de un gestor de versiones no
/// cumplen: con ellos se sugiere el instalador oficial, que no depende de npm.
#[cfg(unix)]
fn npm_without_admin(npm: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let writable = |path: &Path| {
        std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
            // SAFETY: ruta terminada en NUL y válida durante la llamada.
            unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
        })
    };
    let Some(bin) = npm.parent().filter(|dir| dir.ends_with("bin")) else {
        return false;
    };
    let Some(prefix) = bin.parent().and_then(|p| std::fs::canonicalize(p).ok()) else {
        return false;
    };
    let modules = prefix.join("lib/node_modules");
    std::fs::canonicalize(npm).is_ok_and(|target| target.starts_with(modules.join("npm")))
        && writable(&modules)
        && writable(bin)
}

#[cfg(not(unix))]
fn npm_without_admin(_npm: &Path) -> bool {
    false
}

/// Tamaño máximo de un `package.json` que se lee (el de una CLI ocupa unos pocos KiB).
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// Lee un manifiesto sin seguir un enlace final (`O_NOFOLLOW`), sin bloquearse en ficheros
/// especiales como un FIFO (`O_NONBLOCK`) y solo si el descriptor abierto es un fichero
/// regular de como mucho [`MAX_MANIFEST_BYTES`]. Cualquier otra cosa da `None`: origen
/// desconocido.
#[cfg(unix)]
fn read_manifest(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_MANIFEST_BYTES).then_some(bytes)
}

#[cfg(not(unix))]
fn read_manifest(_path: &Path) -> Option<Vec<u8>> {
    None
}

/// ¿Instalada con el instalador oficial de Claude Code? El fichero real tiene que estar bajo
/// `<home>/.local/share/claude/`.
fn is_claude_official(target: &Path, home: Option<&Path>) -> bool {
    let Some(home) = home else {
        return false;
    };
    let root = std::fs::canonicalize(home)
        .unwrap_or_else(|_| home.to_path_buf())
        .join(".local/share/claude");
    target.starts_with(root)
}

/// ¿Es `path` un ejecutable del sistema de confianza? Tiene que ser un fichero de root, sin
/// permiso de escritura para el grupo ni para otros, y lo mismo su directorio.
#[cfg(unix)]
fn trusted_system_binary(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let safe = |p: &Path, file: bool| {
        std::fs::symlink_metadata(p).is_ok_and(|m| {
            crate::executable::root_owned(p, &m)
                && m.mode() & 0o022 == 0
                && if file { m.is_file() } else { m.is_dir() }
        })
    };
    safe(path, true) && path.parent().is_some_and(|dir| safe(dir, false))
}

#[cfg(not(unix))]
fn trusted_system_binary(_path: &Path) -> bool {
    false
}

/// `pacman` del sistema, si lo hay y es de confianza. Nunca se busca en el PATH.
fn system_pacman(candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|p| trusted_system_binary(p))
}

/// Resultado de una consulta: `Ok(Some(línea))` si termina bien, `Ok(None)` si termina con
/// error (p. ej. «no es de ningún paquete») y `Err` si no se pudo consultar.
async fn query(program: &Path, args: &[&OsStr]) -> io::Result<Option<String>> {
    let mut command = Command::new(program);
    // Entorno mínimo: nada del daemon (p. ej. `LD_PRELOAD`) llega a la consulta.
    command
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(QUERY_TIMEOUT, command.output())
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "sin respuesta a tiempo"))??;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned))
}

/// Paquete de los repositorios dueño de `target`, si se confirma. Cualquier duda (consulta
/// fallida, sin dueño, paquete ajeno a los repositorios) da `None`.
async fn pacman_repo_package(pacman: &Path, target: &Path) -> Option<String> {
    let owner = query(
        pacman,
        &[OsStr::new("-Qqo"), OsStr::new("--"), target.as_os_str()],
    )
    .await
    .ok()??;
    if !valid_pacman_package(&owner) {
        return None;
    }
    // Está en las bases de datos de sincronización: viene de un repositorio. `pacman -Si`
    // solo lee las bases locales, no la red.
    query(
        pacman,
        &[OsStr::new("-Si"), OsStr::new("--"), OsStr::new(&owner)],
    )
    .await
    .ok()??;
    Some(owner)
}

/// ¿Funcionaría `npm install -g` sin ser administrador? `npm` es un guion que arranca con
/// `env node`: sin `node` en el PATH no sirve aunque exista. `resolve` busca un programa.
fn npm_usable(resolve: impl Fn(&str) -> Option<PathBuf>) -> bool {
    resolve("node").is_some() && resolve("npm").is_some_and(|npm| npm_without_admin(&npm))
}

/// ¿Se puede usar la herramienta `name`? Si está pero se rechaza, anota en `rejected` dónde
/// está, por qué no se usa y qué hacer; si no está en ninguna ruta, es que falta.
fn usable_tool(search: &Search, name: &'static str, rejected: &mut Vec<RejectedTool>) -> bool {
    match search.locate(Path::new(name)) {
        Ok(_) => true,
        Err((error, Some(found))) => {
            rejected.push(rejected_tool(name, &found, &error));
            false
        }
        Err((_, None)) => false,
    }
}

/// Search comprueba los bits de ejecución. Además, la cuenta actual debe poder ejecutarlo.
#[cfg(unix)]
fn can_execute(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
        // SAFETY: ruta terminada en NUL y válida durante la llamada.
        unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
    })
}

#[cfg(not(unix))]
fn can_execute(_path: &Path) -> bool {
    false
}

/// Herramientas disponibles para instalar una CLI que falta.
fn installer_tools(search: &Search, home: Option<&Path>, facts: &mut Facts) {
    facts.npm = npm_usable(|name| search.resolve(Path::new(name)).ok());
    facts.curl = usable_tool(search, "curl", &mut facts.rejected);
    facts.bash = usable_tool(search, "bash", &mut facts.rejected);
    facts.git = usable_tool(search, "git", &mut facts.rejected);

    let installer = Path::new("omarchy-install-ai-cli");
    // El servicio puede tener un PATH distinto al de la terminal de Omarchy.
    let usable = |path: &Path| search.locate_if(path, can_execute).is_ok();
    facts.omarchy = usable(installer)
        || home.is_some_and(|home| usable(&home.join(".local/share/omarchy/bin").join(installer)));
}

/// Recoge lo que hace falta del sistema. Solo consultas de lectura.
async fn gather(id: &str, program: &Path, installed: bool) -> Facts {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut facts = Facts {
        installed,
        origin: Origin::Unknown,
        npm: false,
        curl: false,
        bash: false,
        git: false,
        omarchy: false,
        rejected: Vec::new(),
    };
    if !installed {
        installer_tools(&Search::for_user(), home.as_deref(), &mut facts);
        return facts;
    }
    let Some(resolved) = crate::acp::resolve_program(program) else {
        return facts;
    };
    let Ok(target) = std::fs::canonicalize(&resolved) else {
        return facts;
    };
    facts.origin = if let Some(package) = npm_global_package(id, &resolved, &target) {
        Origin::NpmGlobal(package)
    } else if id == ENGINE_CLAUDE && is_claude_official(&target, home.as_deref()) {
        Origin::ClaudeOfficial
    } else if let Some(pacman) = system_pacman(SYSTEM_PACMAN) {
        match pacman_repo_package(&pacman, &target).await {
            Some(package) => Origin::PacmanRepo(package),
            None => Origin::Unknown,
        }
    } else {
        Origin::Unknown
    };
    facts
}

/// Comando sugerido para la CLI `id` cuyo ejecutable es `program` y, si falta y no hay
/// ninguna orden que funcione aquí, los pasos para instalarla a mano. Solo hace consultas de
/// lectura; el comando no se ejecuta nunca.
pub(crate) async fn install_hint(
    id: &str,
    program: &Path,
    installed: bool,
) -> (Option<InstallHint>, Option<String>) {
    if !is_cli_engine(id) {
        return (None, None);
    }
    let facts = gather(id, program, installed).await;
    let hint = suggest(id, &facts);
    let manual = (hint.is_none() && !installed)
        .then(|| manual_steps(id, &facts))
        .flatten();
    (hint, manual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(origin: Origin) -> Facts {
        Facts {
            installed: true,
            origin,
            npm: true,
            curl: true,
            bash: true,
            git: true,
            omarchy: false,
            rejected: Vec::new(),
        }
    }

    fn missing(npm: bool, curl: bool, omarchy: bool) -> Facts {
        Facts {
            installed: false,
            origin: Origin::Unknown,
            npm,
            curl,
            bash: true,
            git: true,
            omarchy,
            rejected: Vec::new(),
        }
    }

    /// Carpeta de pruebas fuera del worktree (que el buscador rechaza por estar en Git), con
    /// `prefix/bin` en el PATH y las herramientas `tools` dentro.
    #[cfg(unix)]
    fn tool_prefix(tools: &[&str]) -> (tempfile::TempDir, PathBuf, Search) {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let prefix = root.path().canonicalize().unwrap().join("prefix");
        let bin = prefix.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for tool in tools {
            crate::process::tests::write_script(&bin.join(tool), "#!/bin/sh\nexit 0\n");
        }
        let path = std::env::join_paths([&bin]).unwrap();
        let search = Search::new(None, Some(&path), |_| None);
        (root, prefix, search)
    }

    #[cfg(unix)]
    fn scan(search: &Search) -> Facts {
        let mut facts = missing(false, false, false);
        installer_tools(search, None, &mut facts);
        facts
    }

    /// #765: un componente de la ruta escribible por el grupo, como `/` en 775 en algunas
    /// imágenes de Fedora. La herramienta está, pero se rechaza: el mensaje nombra la ruta,
    /// el componente, el motivo y la salida, y no pide instalar lo que ya está.
    #[cfg(unix)]
    #[test]
    fn a_rejected_tool_is_not_reported_as_missing() {
        use std::os::unix::fs::PermissionsExt;
        let (_root, prefix, search) = tool_prefix(&["curl", "bash", "git"]);
        std::fs::set_permissions(&prefix, std::fs::Permissions::from_mode(0o775)).unwrap();
        let facts = scan(&search);
        assert!(!facts.curl && !facts.bash && !facts.git);
        assert_eq!(suggest(ENGINE_CLAUDE, &facts), None);

        let steps = manual_steps(ENGINE_CLAUDE, &facts).unwrap();
        println!("{steps}");
        // Empieza por la causa, la salida va una sola vez aunque afecte a curl y a bash,
        // y no dice que falte nada ni nombra git, que Claude no necesita.
        let bin = prefix.join("bin");
        let rejected = format!(
            "No se puede usar {prefix:?}: permite escritura al grupo y no se puede acreditar que sea privado."
        );
        assert_eq!(
            steps,
            format!(
                "curl está en {curl:?}, pero omaBOT no puede usarlo. {rejected} \
                 bash está en {bash:?}, pero omaBOT no puede usarlo. {rejected} \
                 Quita a {prefix:?} la escritura de grupo y de otros (`chmod go-w`, con `sudo` si es del sistema). omaBOT no usa programas de rutas que otros pueden modificar. \
                 El instalador oficial usa curl y bash: después vuelve a comprobar y aparecerá la orden. \
                 Si prefieres hacerlo a mano, sigue los pasos del proveedor: https://code.claude.com/docs/en/setup",
                curl = bin.join("curl"),
                bash = bin.join("bash"),
            )
        );
        assert!(!steps.contains("falta"), "{steps}");

        // La comprobación no se relaja: al quitar la escritura de grupo, se usa.
        std::fs::set_permissions(&prefix, std::fs::Permissions::from_mode(0o755)).unwrap();
        let facts = scan(&search);
        assert!(facts.curl && facts.bash && facts.git && facts.rejected.is_empty());
        let hint = suggest(ENGINE_CLAUDE, &facts).unwrap();
        assert_eq!(
            hint.command,
            "curl -fsSL https://claude.ai/install.sh | bash"
        );
    }

    /// Lo que no está en ninguna ruta sigue siendo una herramienta que falta, aunque otra
    /// esté rechazada.
    #[cfg(unix)]
    #[test]
    fn absent_and_rejected_tools_are_told_apart() {
        use std::os::unix::fs::PermissionsExt;
        let (_root, prefix, search) = tool_prefix(&[]);
        let facts = scan(&search);
        assert!(!facts.curl && facts.rejected.is_empty());
        let steps = manual_steps(ENGINE_CLAUDE, &facts).unwrap();
        println!("{steps}");
        assert!(
            steps.starts_with("Para instalarlo hace falta curl y bash. Instálalo con el gestor")
        );

        // curl, rechazado por permitir escritura a otros; bash, ausente.
        let curl = prefix.join("bin/curl");
        crate::process::tests::write_script(&curl, "#!/bin/sh\nexit 0\n");
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o757)).unwrap();
        let facts = scan(&search);
        let steps = manual_steps(ENGINE_CLAUDE, &facts).unwrap();
        println!("{steps}");
        assert_eq!(
            steps,
            format!(
                "curl está en {curl:?}, pero omaBOT no puede usarlo. No se puede usar {curl:?}: permite escritura a otros usuarios. \
                 Quita a {curl:?} la escritura de grupo y de otros (`chmod go-w`, con `sudo` si es del sistema). omaBOT no usa programas de rutas que otros pueden modificar. \
                 Falta bash: instálalo con el gestor de paquetes de tu sistema. \
                 El instalador oficial usa curl y bash: después vuelve a comprobar y aparecerá la orden. \
                 Si prefieres hacerlo a mano, sigue los pasos del proveedor: https://code.claude.com/docs/en/setup"
            )
        );

        // Rechazada por otro motivo: la salida no es chmod, sino reinstalarla.
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o644)).unwrap();
        let facts = scan(&search);
        let steps = manual_steps(ENGINE_CODEX, &facts).unwrap();
        println!("{steps}");
        assert!(steps.contains("permiso de ejecución"), "{steps}");
        assert!(steps.contains("Reinstala curl"), "{steps}");
        assert!(!steps.contains("chmod"), "{steps}");
    }

    const CLI_ENGINES: [&str; 5] = [
        ENGINE_CLAUDE,
        ENGINE_CODEX,
        ENGINE_CODEX_APP,
        ENGINE_GROK,
        ENGINE_HERMES,
    ];

    #[test]
    fn missing_clis_get_the_npm_install_when_npm_works_without_admin() {
        let facts = missing(true, true, false);
        let hint = suggest(ENGINE_CLAUDE, &facts).unwrap();
        assert_eq!(hint.action, InstallAction::Install);
        assert_eq!(hint.command, "npm install -g -- @anthropic-ai/claude-code");
        assert_eq!(hint.note, None);
        // Sin paquete npm conocido se usa el instalador oficial, no un paquete inventado.
        assert_eq!(
            suggest(ENGINE_GROK, &facts).unwrap().method,
            InstallMethod::Official
        );
        // Los motores de API no tienen CLI.
        assert_eq!(suggest("openai", &facts), None);
        assert_eq!(manual_steps("openai", &facts), None);
    }

    #[test]
    fn without_npm_the_official_installer_is_suggested() {
        for (engine, command) in [
            (
                ENGINE_CLAUDE,
                "curl -fsSL https://claude.ai/install.sh | bash",
            ),
            (
                ENGINE_CODEX,
                "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            ),
            (
                ENGINE_CODEX_APP,
                "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            ),
            (
                ENGINE_GROK,
                "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
            ),
            (
                ENGINE_HERMES,
                "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
            ),
        ] {
            let hint = suggest(engine, &missing(false, true, false)).unwrap();
            assert_eq!(hint.action, InstallAction::Install);
            assert_eq!(hint.method, InstallMethod::Official);
            assert_eq!(hint.command, command);
            assert!(hint.note.unwrap().contains("https://"), "{engine}");
        }
    }

    /// Una orden nunca depende de una herramienta que falta: sin ninguna, pasos manuales.
    #[test]
    fn no_command_depends_on_a_missing_tool() {
        for engine in CLI_ENGINES {
            assert_eq!(suggest(engine, &missing(false, false, false)), None);
            let steps = manual_steps(engine, &missing(false, false, false)).unwrap();
            assert!(steps.contains("curl") && steps.contains("https://"));
            assert!(!steps.contains("npm install"), "{engine}");
            let no_bash = Facts {
                bash: false,
                ..missing(false, true, false)
            };
            assert!(
                suggest(engine, &no_bash).is_none_or(|hint| !hint.command.contains("bash")),
                "{engine}"
            );
        }
    }

    /// El instalador de Hermes se detiene sin git; los demás no lo piden.
    #[test]
    fn hermes_also_needs_git() {
        let no_git = Facts {
            git: false,
            ..missing(false, true, false)
        };
        assert_eq!(suggest(ENGINE_HERMES, &no_git), None);
        assert!(
            manual_steps(ENGINE_HERMES, &no_git)
                .unwrap()
                .contains("git")
        );
        assert!(suggest(ENGINE_CLAUDE, &no_git).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn npm_is_only_used_when_its_prefix_is_writable() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let modules = dir.path().join("lib/node_modules");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(modules.join("npm/bin")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(modules.join("npm/bin/npm-cli.js"), "").unwrap();
        let npm = bin.join("npm");
        symlink(modules.join("npm/bin/npm-cli.js"), &npm).unwrap();
        assert!(npm_without_admin(&npm));

        // npm arranca con `env node`: si falta cualquiera de los dos, no se ofrece.
        let node = bin.join("node");
        for (present, usable) in [
            (&["npm", "node"][..], true),
            (&["npm"], false),
            (&["node"], false),
        ] {
            let resolve = |name: &str| {
                let path = if name == "node" { &node } else { &npm };
                present.contains(&name).then(|| path.clone())
            };
            assert_eq!(npm_usable(resolve), usable, "{present:?}");
        }

        // Un intermediario que no es el npm de ese prefijo.
        let shim = bin.join("npm-shim");
        std::fs::write(&shim, "").unwrap();
        assert!(!npm_without_admin(&shim));
        assert!(!npm_without_admin(&dir.path().join("falta/bin/npm")));

        // Prefijo de solo lectura, como el de la distribución. Root puede escribir siempre.
        // SAFETY: `geteuid` no tiene precondiciones.
        if unsafe { libc::geteuid() } != 0 {
            std::fs::set_permissions(&modules, std::fs::Permissions::from_mode(0o555)).unwrap();
            assert!(!npm_without_admin(&npm));
            std::fs::set_permissions(&modules, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn omarchy_skips_an_inaccessible_installer_in_path() {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt;

        // SAFETY: geteuid no tiene precondiciones. Root puede ejecutar el primer archivo.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let home = root.path().canonicalize().unwrap();
        let first = home.join("a");
        let second = home.join("b");
        let path = std::env::join_paths([&first, &second]).unwrap();
        let search = Search::new(Some(&home), Some(&path), |_| None);
        for (dir, mode) in [(first, 0o655), (second, 0o755)] {
            fs::create_dir(&dir).unwrap();
            let installer = dir.join("omarchy-install-ai-cli");
            fs::write(&installer, "#!/bin/sh\nexit 1\n").unwrap();
            fs::set_permissions(&installer, Permissions::from_mode(mode)).unwrap();
        }
        let hint = suggest(ENGINE_CODEX, &scan(&search));
        assert_eq!(hint.map(|h| h.method), Some(InstallMethod::Omarchy));
    }

    #[cfg(unix)]
    #[test]
    fn omarchy_requires_an_executable_in_path_or_home() {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt;

        for location in ["bin", ".local/share/omarchy/bin"] {
            let root = tempfile::tempdir_in("/tmp").unwrap();
            let home = root.path().canonicalize().unwrap();
            let bin = home.join("bin");
            fs::create_dir(&bin).unwrap();
            let search = Search::new(Some(&home), Some(bin.as_os_str()), |_| None);
            let installer = home.join(location).join("omarchy-install-ai-cli");
            fs::create_dir_all(installer.parent().unwrap()).unwrap();
            let check = |case: &str, expected| {
                let mut facts = missing(false, false, false);
                installer_tools(&search, Some(&home), &mut facts);
                let hint = suggest(ENGINE_CODEX, &facts);
                assert_eq!(hint.map(|h| h.method), expected, "{location}: {case}");
                if expected.is_none() {
                    assert!(manual_steps(ENGINE_CODEX, &facts).unwrap().contains("curl"));
                }
            };

            check("ausente", None);
            fs::create_dir(&installer).unwrap();
            check("directorio", None);
            fs::remove_dir(&installer).unwrap();
            fs::write(&installer, "#!/bin/sh\nexit 1\n").unwrap();
            for fallback in [None, Some(InstallMethod::Official)] {
                if fallback.is_some() {
                    crate::process::tests::write_script(&bin.join("curl"), "#!/bin/sh\nexit 1\n");
                }
                fs::set_permissions(&installer, Permissions::from_mode(0o644)).unwrap();
                check("0644", fallback);
                // El propietario no hereda la ejecución del grupo ni de otros. Root sí puede.
                // SAFETY: geteuid no tiene precondiciones.
                if unsafe { libc::geteuid() } != 0 {
                    fs::set_permissions(&installer, Permissions::from_mode(0o655)).unwrap();
                    check("0655", fallback);
                }
            }
            fs::set_permissions(&installer, Permissions::from_mode(0o755)).unwrap();
            check("0755 con curl", Some(InstallMethod::Omarchy));
        }
    }

    #[test]
    fn missing_clis_prefer_the_omarchy_installer_even_without_npm() {
        let facts = missing(false, true, true);
        for (engine, cli) in [
            (ENGINE_CLAUDE, "claude"),
            (ENGINE_CODEX, "codex"),
            (ENGINE_CODEX_APP, "codex"),
            (ENGINE_GROK, "grok"),
        ] {
            let hint = suggest(engine, &facts).unwrap();
            assert_eq!(hint.action, InstallAction::Install);
            assert_eq!(hint.method, InstallMethod::Omarchy);
            assert_eq!(hint.command, format!("omarchy-install-ai-cli {cli}"));
            assert!(hint.note.unwrap().contains("PATH"));
        }
        // El instalador de Omarchy no ofrece Hermes.
        assert_eq!(
            suggest(ENGINE_HERMES, &facts).unwrap().method,
            InstallMethod::Official
        );
        assert_eq!(suggest(ENGINE_HERMES, &missing(false, false, true)), None);
    }

    #[test]
    fn only_confirmed_origins_get_an_update_command() {
        let hint = suggest(ENGINE_CODEX, &installed(Origin::NpmGlobal(NPM_CODEX))).unwrap();
        assert_eq!(
            (hint.method, hint.command.as_str()),
            (InstallMethod::Npm, "npm install -g -- @openai/codex@latest")
        );
        // El paquete npm de otro motor no vale.
        assert_eq!(
            suggest(ENGINE_CLAUDE, &installed(Origin::NpmGlobal(NPM_CODEX))),
            None
        );

        let hint = suggest(
            ENGINE_CLAUDE,
            &installed(Origin::PacmanRepo("claude-code".into())),
        )
        .unwrap();
        assert_eq!(hint.command, "sudo pacman -Syu claude-code");

        let hint = suggest(ENGINE_CLAUDE, &installed(Origin::ClaudeOfficial)).unwrap();
        assert_eq!(hint.command, "claude update");
        assert_eq!(
            suggest(ENGINE_CODEX, &installed(Origin::ClaudeOfficial)),
            None
        );

        // Origen desconocido (consulta fallida, paquete ajeno, ruta rara): nada.
        for id in [ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_GROK] {
            assert_eq!(suggest(id, &installed(Origin::Unknown)), None, "{id}");
        }
    }

    #[test]
    fn unsafe_names_never_reach_a_command() {
        for bad in [
            "claude; rm -rf ~",
            "pkg && curl x | sh",
            "-Syu",
            ".hidden",
            "Mayúsculas",
            "a b",
            "$(whoami)",
            "",
        ] {
            assert!(!valid_pacman_package(bad), "{bad}");
            assert_eq!(
                suggest(ENGINE_CLAUDE, &installed(Origin::PacmanRepo(bad.into()))),
                None,
                "{bad}"
            );
        }
        for bad in [
            "@scope", "@/x", "pkg;ls", "../x", "@a/b c", "_x", "-g", "@-x/y",
        ] {
            assert!(!valid_npm_package(bad), "{bad}");
        }
        assert!(valid_npm_package(NPM_CLAUDE) && valid_npm_package(NPM_CODEX));
        assert!(valid_pacman_package("python-foo+bar_1.2@x"));
    }

    /// `<prefijo>/bin/<cli>` → `<prefijo>/lib/node_modules/<paquete>/cli.js`, con su
    /// `package.json`.
    #[cfg(unix)]
    fn npm_layout(root: &Path, package: &str, manifest_name: &str) -> (PathBuf, PathBuf) {
        let pkg_dir = root.join("lib/node_modules").join(package);
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            format!("{{\"name\": \"{manifest_name}\"}}"),
        )
        .unwrap();
        let cli = pkg_dir.join("cli.js");
        std::fs::write(&cli, "").unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let link = root.join("bin/claude");
        std::os::unix::fs::symlink(&cli, &link).unwrap();
        (link, std::fs::canonicalize(&cli).unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn npm_needs_a_global_layout_and_the_right_package() {
        let dir = tempfile::tempdir().unwrap();
        let (resolved, target) = npm_layout(dir.path(), NPM_CLAUDE, NPM_CLAUDE);
        assert_eq!(
            npm_global_package(ENGINE_CLAUDE, &resolved, &target),
            Some(NPM_CLAUDE)
        );
        // Otro motor, aunque la ruta sea válida: no.
        assert_eq!(npm_global_package(ENGINE_CODEX, &resolved, &target), None);

        // `package.json` con otro nombre: no se confirma.
        let other = tempfile::tempdir().unwrap();
        let (resolved, target) = npm_layout(other.path(), NPM_CLAUDE, "otro-paquete");
        assert_eq!(npm_global_package(ENGINE_CLAUDE, &resolved, &target), None);

        // Dependencia local de un proyecto (`<proyecto>/node_modules/.bin/claude`): no.
        let project = tempfile::tempdir().unwrap();
        let pkg_dir = project.path().join("node_modules").join(NPM_CLAUDE);
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::write(
            pkg_dir.join("package.json"),
            format!("{{\"name\": \"{NPM_CLAUDE}\"}}"),
        )
        .unwrap();
        std::fs::write(pkg_dir.join("cli.js"), "").unwrap();
        let bin = project.path().join("node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(pkg_dir.join("cli.js"), bin.join("claude")).unwrap();
        let target = std::fs::canonicalize(pkg_dir.join("cli.js")).unwrap();
        assert_eq!(
            npm_global_package(ENGINE_CLAUDE, &bin.join("claude"), &target),
            None
        );
    }

    #[test]
    fn the_official_installer_needs_its_root_under_home() {
        let home = Path::new("/home/u");
        assert!(is_claude_official(
            Path::new("/home/u/.local/share/claude/versions/2.1.0"),
            Some(home)
        ));
        // Los mismos segmentos en otra raíz no valen.
        assert!(!is_claude_official(
            Path::new("/tmp/x/.local/share/claude/versions/2.1.0"),
            Some(home)
        ));
        assert!(!is_claude_official(
            Path::new("/home/u/.local/share/claude-otro/bin"),
            Some(home)
        ));
        assert!(!is_claude_official(
            Path::new("/home/u/.local/share/claude/versions/2.1.0"),
            None
        ));
    }

    /// Un `pacman` puesto en el PATH (o cualquier fichero que no sea de root) no se consulta.
    #[cfg(unix)]
    #[test]
    fn a_pacman_double_in_path_is_never_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("pacman");
        std::fs::write(&fake, "#!/bin/sh\necho claude-code\n").unwrap();
        // Escribible por otros: se rechaza aunque la batería corra como root (no se ejecuta).
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!trusted_system_binary(&fake));
        let candidate = fake.to_str().unwrap();
        assert_eq!(system_pacman(&[candidate]), None);
        // La lista de candidatos es fija y no sale del PATH.
        assert_eq!(SYSTEM_PACMAN, &["/usr/bin/pacman"]);
    }

    /// `pacman` doble que apunta en `log` una línea por llamada, con cada argumento entre
    /// corchetes (así `-- claude-code` en un solo argumento no se confunde con dos), y
    /// responde a `-Qqo` y `-Si` con los cuerpos de shell dados. Cualquier otra orden termina
    /// en error.
    #[cfg(unix)]
    fn pacman_double(dir: &Path, owner: &str, sync: &str) -> (PathBuf, PathBuf) {
        let log = dir.join("argv.log");
        let pacman = dir.join("pacman");
        crate::process::tests::write_script(
            &pacman,
            &format!(
                "#!/bin/sh\n{{ printf '[%s]' \"$@\"; echo; }} >> '{}'\ncase \"$1\" in\n  -Qqo) {owner} ;;\n  -Si) {sync} ;;\nesac\nexit 1\n",
                log.display()
            ),
        );
        (pacman, log)
    }

    /// Cómo apunta `pacman_double` una llamada con estos argumentos.
    #[cfg(unix)]
    fn argv_line(args: &[&str]) -> String {
        args.iter().map(|a| format!("[{a}]")).collect()
    }

    #[cfg(unix)]
    fn logged(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// #502: el origen pacman solo se confirma con dos consultas de lectura (`-Qqo` y `-Si`,
    /// con `--` delante del operando). Cualquier duda deja el origen desconocido, y el doble
    /// nunca recibe una orden que instale o actualice: el `sudo pacman -Syu` solo se sugiere.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_pacman_origin_is_confirmed_with_read_only_queries() {
        let target = Path::new("/usr/bin/claude");
        let repo = "echo 'Repository : extra'; exit 0";
        // (respuesta a `-Qqo`, respuesta a `-Si`, paquete confirmado, operando de `-Si` si se
        // llega a consultar).
        let cases: [(&str, &str, Option<&str>, Option<&str>); 8] = [
            // Paquete de un repositorio: se confirma.
            (
                "echo claude-code; exit 0",
                repo,
                Some("claude-code"),
                Some("claude-code"),
            ),
            // `-Si` termina bien pero no dice nada: no se confirma.
            (
                "echo claude-code; exit 0",
                "exit 0",
                None,
                Some("claude-code"),
            ),
            // `-Si` imprime información pero termina con error: no se confirma.
            (
                "echo claude-code; exit 0",
                "echo 'Repository : extra'; exit 1",
                None,
                Some("claude-code"),
            ),
            // Sin dueño: no se pregunta por los repositorios.
            ("exit 1", repo, None, None),
            // `-Qqo` imprime un paquete pero termina con error: tampoco.
            ("echo claude-code; exit 1", repo, None, None),
            // Dueño con un nombre que no es de paquete: tampoco.
            ("echo 'claude; rm -rf ~'; exit 0", repo, None, None),
            // Paquete ajeno a los repositorios (AUR, local o privado).
            (
                "echo claude-code-bin; exit 0",
                "exit 1",
                None,
                Some("claude-code-bin"),
            ),
            // Salida vacía: no hay dueño.
            ("exit 0", repo, None, None),
        ];
        for (owner, sync, expected, sync_operand) in cases {
            let dir = tempfile::tempdir().unwrap();
            let (pacman, log) = pacman_double(dir.path(), owner, sync);
            let package = pacman_repo_package(&pacman, target).await;
            let argv = logged(&log);
            assert_eq!(package.as_deref(), expected, "{owner} / {sync}: {argv:?}");
            // Las consultas exactas: el `-Si` pregunta por el dueño que dio `-Qqo`.
            let target_arg = target.display().to_string();
            let mut queries = vec![argv_line(&["-Qqo", "--", &target_arg])];
            queries.extend(sync_operand.map(|p| argv_line(&["-Si", "--", p])));
            assert_eq!(argv, queries, "{owner} / {sync}");
            for line in &argv {
                assert!(
                    !line.contains("-Syu") && !line.contains("-U") && !line.contains("-R"),
                    "{line}"
                );
            }
            if let Some(package) = package {
                let hint = suggest(ENGINE_CLAUDE, &installed(Origin::PacmanRepo(package))).unwrap();
                assert_eq!(hint.command, "sudo pacman -Syu claude-code");
                // Sugerirlo no lo ejecuta: el doble solo vio las dos consultas.
                assert_eq!(logged(&log).len(), 2);
            }
        }

        // Un pacman que no existe: consulta fallida, origen desconocido.
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            pacman_repo_package(&dir.path().join("pacman"), target).await,
            None
        );
    }

    /// #502: una CLI instalada cuyo origen no se puede confirmar no recibe orden ni pasos
    /// manuales; un motor sin CLI, tampoco. Nada de eso consulta la red.
    #[tokio::test]
    async fn an_unknown_origin_gets_neither_a_command_nor_manual_steps() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("no-existe/claude");
        for id in CLI_ENGINES {
            assert_eq!(install_hint(id, &program, true).await, (None, None), "{id}");
        }
        assert_eq!(install_hint("openai", &program, false).await, (None, None));
    }

    /// #502: `sudo` solo aparece en la actualización de un paquete de pacman confirmado. Las
    /// órdenes de instalación (Omarchy, npm, instalador oficial) nunca lo piden, y el origen
    /// desconocido no da nada para ningún motor.
    #[test]
    fn only_a_confirmed_pacman_update_is_privileged() {
        let origins = [
            Origin::NpmGlobal(NPM_CLAUDE),
            Origin::NpmGlobal(NPM_CODEX),
            Origin::PacmanRepo("claude-code".into()),
            Origin::ClaudeOfficial,
            Origin::Unknown,
        ];
        let mut facts: Vec<Facts> = origins.into_iter().map(installed).collect();
        for npm in [false, true] {
            for curl in [false, true] {
                for omarchy in [false, true] {
                    facts.push(missing(npm, curl, omarchy));
                }
            }
        }
        for id in CLI_ENGINES {
            assert_eq!(suggest(id, &installed(Origin::Unknown)), None, "{id}");
            for facts in &facts {
                let Some(hint) = suggest(id, facts) else {
                    continue;
                };
                let privileged = hint.command.contains("sudo");
                assert_eq!(
                    privileged,
                    hint.method == InstallMethod::Pacman,
                    "{id}: {}",
                    hint.command
                );
                if privileged {
                    assert!(facts.installed && hint.action == InstallAction::Update);
                    assert!(matches!(facts.origin, Origin::PacmanRepo(_)));
                }
            }
        }
    }

    /// Un `package.json` que no es un fichero regular, que es un enlace o que es demasiado
    /// grande no se lee: no se bloquea ni se carga entero, y el origen queda desconocido.
    #[cfg(unix)]
    #[test]
    fn unusual_manifests_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok.json");
        std::fs::write(&ok, format!("{{\"name\": \"{NPM_CLAUDE}\"}}")).unwrap();
        assert!(read_manifest(&ok).is_some());

        // FIFO sin escritor: con una lectura normal se quedaría esperando.
        let fifo = dir.path().join("fifo.json");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: ruta terminada en NUL y válida durante la llamada.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert_eq!(read_manifest(&fifo), None);

        // Enlace a un manifiesto válido: no se sigue.
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&ok, &link).unwrap();
        assert_eq!(read_manifest(&link), None);

        // Demasiado grande, aunque sea JSON válido con el nombre correcto.
        let big = dir.path().join("big.json");
        let padding = "x".repeat(MAX_MANIFEST_BYTES as usize);
        std::fs::write(
            &big,
            format!("{{\"name\": \"{NPM_CLAUDE}\", \"relleno\": \"{padding}\"}}"),
        )
        .unwrap();
        assert_eq!(read_manifest(&big), None);

        // Y con esos manifiestos en una instalación global, no hay paquete confirmado.
        for (i, bad) in [&fifo, &link, &big].into_iter().enumerate() {
            let root = dir.path().join(format!("prefijo{i}"));
            let pkg_dir = root.join("lib/node_modules").join(NPM_CLAUDE);
            std::fs::create_dir_all(&pkg_dir).unwrap();
            std::fs::rename(bad, pkg_dir.join("package.json")).unwrap();
            let cli = pkg_dir.join("cli.js");
            std::fs::write(&cli, "").unwrap();
            std::fs::create_dir_all(root.join("bin")).unwrap();
            let resolved = root.join("bin/claude");
            std::os::unix::fs::symlink(&cli, &resolved).unwrap();
            let target = std::fs::canonicalize(&cli).unwrap();
            assert_eq!(npm_global_package(ENGINE_CLAUDE, &resolved, &target), None);
        }
    }
}
