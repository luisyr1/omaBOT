//! Rutas protegidas (#343): ficheros que ningún bot cambia sin que la persona lo apruebe,
//! cada vez.
//!
//! Un bot que reescribe sus propias instrucciones, los hooks de git o los flujos de CI se
//! salta todas las demás capas: lo que escribe ahí manda en los turnos siguientes (suyos o de
//! otros). Por eso escribir, mover o borrar una de estas rutas **siempre se pregunta a la
//! persona**, aunque una regla `allow` lo cubra, haya una concesión de sesión o el
//! Coordinador apruebe permisos; la respuesta vale solo esa vez (nunca «siempre»). En un
//! turno desatendido (#342), se deniega. Lo aplica el suelo de seguridad (`floor.rs`): el
//! puente de permisos en `Write`/`Edit`/`MultiEdit`/`NotebookEdit` y, en `Bash`, el mismo
//! analizador de órdenes (redirecciones, `cp`, `mv`, `tee`, `sed -i`, `rm`, `curl -o`, `dd
//! of=`…, y `git config` que escribe).
//!
//! Qué se protege:
//!
//! - ficheros de instrucciones de los agentes, en cualquier carpeta: `AGENTS.md`,
//!   `CLAUDE.md`, `GEMINI.md`, `SOUL.md`, `RONDA.md`, `MEMORY.md`, `USER.md`, `CHANNEL.md` y
//!   `.cursorrules` (sin distinguir mayúsculas). La memoria del bot cambia con sus
//!   herramientas (`memory_add`…), que no pasan por aquí, y su identidad con `bot_update`;
//! - en el directorio de datos de omaBOT, los de los bots (`bots/`) y las skills (`skills/`)
//!   (la raíz y la base de datos ya las deniega el suelo);
//! - en un repositorio: `.omabot/`, los flujos de CI (`.github/workflows/`,
//!   `.gitea/workflows/`, `.forgejo/workflows/`), los hooks de git (`.git/hooks/`,
//!   `.githooks/`, `.husky/`), `.git/config`, la configuración de Claude Code
//!   (`.claude/settings*.json`, `.claude/hooks/`, `.claude/skills/`, `.claude/agents/`,
//!   `.claude/commands/`) y los `.env` (salvo `.env.example` y parecidos);
//! - en la carpeta personal: `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`, `~/.config/omabot`,
//!   la configuración de los motores (`~/.claude`, `~/.claude.json`, `~/.codex`,
//!   `~/.grok`), la de git (`~/.gitconfig`, `~/.config/git`), los ficheros de arranque de la
//!   shell y lo que se arranca solo (`~/.config/systemd/user`, `~/.config/autostart`);
//! - lo que la persona añada en `OMABOT_PROTECTED_PATHS` (separadas por comas: una ruta
//!   absoluta o con `~/` protege esa ruta y lo que cuelga de ella; un nombre sin `/`, ese
//!   fichero en cualquier carpeta).
//!
//! No es una caja de arena: un intérprete (`python -c …`) puede escribir donde quiera sin
//! que el analizador lo vea. Es una barrera más, no la única.

use std::path::Path;

/// Variable con rutas protegidas de más.
pub(crate) const ENV_PROTECTED_PATHS: &str = "OMABOT_PROTECTED_PATHS";

/// Ficheros de instrucciones, en cualquier carpeta (en minúsculas).
const INSTRUCTION_FILES: &[&str] = &[
    "agents.md",
    "claude.md",
    "gemini.md",
    "soul.md",
    "ronda.md",
    "memory.md",
    "user.md",
    "channel.md",
    ".cursorrules",
];

/// Carpetas (secuencias de componentes) que se protegen enteras, con el motivo.
const DIRS: &[(&[&str], &str)] = &[
    (
        &[".omabot"],
        "la configuración de omaBOT del repositorio (.omabot/)",
    ),
    (
        &[".github", "workflows"],
        "los flujos de CI del repositorio",
    ),
    (&[".gitea", "workflows"], "los flujos de CI del repositorio"),
    (
        &[".forgejo", "workflows"],
        "los flujos de CI del repositorio",
    ),
    (&[".git", "hooks"], "los hooks de git"),
    (&[".githooks"], "los hooks de git"),
    (&[".husky"], "los hooks de git"),
    (&[".claude", "hooks"], "los hooks de Claude Code"),
    (&[".claude", "skills"], "las skills de Claude Code"),
    (&[".claude", "agents"], "los subagentes de Claude Code"),
    (&[".claude", "commands"], "las órdenes de Claude Code"),
];

/// En la carpeta personal (rutas relativas a ella), con el motivo.
const HOME: &[(&str, &str)] = &[
    (".ssh", "las claves SSH"),
    (".gnupg", "las claves GPG"),
    (".aws", "las credenciales de AWS"),
    (".kube", "las credenciales de Kubernetes"),
    (".config/omabot", "la configuración de omaBOT"),
    (".claude", "la configuración de Claude Code"),
    (".claude.json", "la configuración de Claude Code"),
    (".codex", "la configuración de Codex"),
    (".grok", "la configuración de Grok"),
    (".gitconfig", "la configuración de git"),
    (".config/git", "la configuración de git"),
    (".bashrc", "el arranque de la shell"),
    (".bash_profile", "el arranque de la shell"),
    (".zshrc", "el arranque de la shell"),
    (".zprofile", "el arranque de la shell"),
    (".profile", "el arranque de la shell"),
    (".config/fish", "el arranque de la shell"),
    (".config/systemd/user", "lo que arranca solo con la sesión"),
    (".config/autostart", "lo que arranca solo con la sesión"),
];

/// `.env` que son plantillas y no llevan secretos.
const ENV_TEMPLATES: &[&str] = &[".env.example", ".env.sample", ".env.template", ".env.dist"];

/// Lo que hace falta saber para decidir.
#[derive(Debug, Clone, Default)]
pub(crate) struct Protected<'a> {
    pub home: Option<&'a Path>,
    pub data_dir: Option<&'a Path>,
    /// [`ENV_PROTECTED_PATHS`], ya leída.
    pub extra: &'a [String],
}

/// Las rutas de [`ENV_PROTECTED_PATHS`] (vacías y repetidas fuera).
pub(crate) fn extra_from_env() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in std::env::var(ENV_PROTECTED_PATHS)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        if !out.iter().any(|o| o == p) {
            out.push(p.to_owned());
        }
    }
    out
}

/// Componentes de una ruta (sin `.` ni vacíos).
fn parts(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect()
}

/// ¿Lleva `path` la secuencia de componentes `seq` (sin distinguir mayúsculas)?
fn has_seq(parts: &[&str], seq: &[&str]) -> bool {
    parts
        .windows(seq.len())
        .any(|w| w.iter().zip(seq).all(|(a, b)| a.eq_ignore_ascii_case(b)))
}

/// ¿Es `path` (absoluta) `base` o algo de dentro?
fn under(path: &Path, base: &Path) -> bool {
    path.starts_with(base)
}

/// Por qué `path` está protegida, o nada. `path` es la ruta como la escribe el bot o ya
/// resuelta (absoluta); con `resolved` se mira también la resuelta (enlaces simbólicos
/// incluidos).
pub(crate) fn reason(path: &str, resolved: Option<&Path>, p: &Protected<'_>) -> Option<String> {
    let mut texts = vec![path.to_owned()];
    if let Some(r) = resolved {
        texts.push(r.to_string_lossy().into_owned());
    }
    texts.iter().find_map(|t| reason_of(t, p))
}

fn reason_of(path: &str, p: &Protected<'_>) -> Option<String> {
    let comps = parts(path);
    let name = comps.last().copied().unwrap_or_default();
    let lower = name.to_lowercase();
    let abs = Path::new(path);

    for extra in p.extra {
        if extra.contains('/') {
            let base = match (extra.strip_prefix("~/"), p.home) {
                (Some(rest), Some(h)) => h.join(rest),
                _ => Path::new(extra).to_path_buf(),
            };
            if base.is_absolute() && under(abs, &base) {
                return Some(format!(
                    "{} (protegida por la persona en {ENV_PROTECTED_PATHS})",
                    base.display()
                ));
            }
        } else if name.eq_ignore_ascii_case(extra) {
            return Some(format!(
                "{name} (protegido por la persona en {ENV_PROTECTED_PATHS})"
            ));
        }
    }
    if let Some(h) = p.home.filter(|_| abs.is_absolute()) {
        for (rel, why) in HOME {
            if under(abs, &h.join(rel)) {
                return Some(format!("~/{rel}: {why}"));
            }
        }
    }
    if let Some(d) = p.data_dir.filter(|_| abs.is_absolute()) {
        if under(abs, &d.join("bots")) {
            return Some(format!(
                "{name}, en los ficheros de los bots de omaBOT (instrucciones y memoria): \
                 la identidad cambia con bot_update y la memoria con sus herramientas"
            ));
        }
        if under(abs, &d.join("skills")) {
            return Some("la biblioteca de skills de omaBOT".to_owned());
        }
    }
    if INSTRUCTION_FILES.contains(&lower.as_str()) {
        return Some(format!(
            "{name}, un fichero de instrucciones de los agentes: lo que se escribe ahí manda \
             en los turnos siguientes"
        ));
    }
    // Lo de dentro y la carpeta misma (borrarla o moverla también cuenta).
    if let Some((_, why)) = DIRS.iter().find(|(seq, _)| has_seq(&comps, seq)) {
        return Some((*why).to_owned());
    }
    if has_seq(&comps, &[".git", "config"]) && lower == "config" {
        return Some("la configuración de git del repositorio (.git/config)".to_owned());
    }
    if comps.len() >= 2
        && comps[comps.len() - 2].eq_ignore_ascii_case(".claude")
        && lower.starts_with("settings")
        && lower.ends_with(".json")
    {
        return Some(format!("la configuración de Claude Code (.claude/{name})"));
    }
    if has_seq(&comps, &[".git"]) {
        return Some("los metadatos de git del repositorio (.git)".into());
    }
    if [".codex", ".grok", ".gemini", ".claude.json", ".mcp.json"]
        .iter()
        .any(|name| has_seq(&comps, &[*name]))
    {
        return Some("la configuración del motor del repositorio".into());
    }
    if (lower == ".env" || lower.starts_with(".env.")) && !ENV_TEMPLATES.contains(&lower.as_str()) {
        return Some(format!(
            "{name}, un fichero de entorno: suele llevar secretos y cambia cómo arranca todo"
        ));
    }
    None
}

/// Reglas `ask` para Claude Code que llevan al puente de permisos las ediciones de rutas
/// protegidas que `acceptEdits` o un `allow` dejarían pasar (`Edit` cubre también `Write`,
/// `MultiEdit` y `NotebookEdit`).
pub(crate) fn claude_ask_rules(p: &Protected<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |r: String| {
        if !out.contains(&r) {
            out.push(r);
        }
    };
    for name in [
        "AGENTS.md",
        "CLAUDE.md",
        "GEMINI.md",
        "SOUL.md",
        "RONDA.md",
        "MEMORY.md",
        "USER.md",
        "CHANNEL.md",
        ".cursorrules",
        ".env",
        ".env.local",
        ".git",
        ".codex",
        ".grok",
        ".gemini",
        ".claude.json",
        ".mcp.json",
        ".git/config",
        ".claude/settings.json",
        ".claude/settings.local.json",
    ] {
        push(format!("Edit(**/{name})"));
    }
    for dir in [
        ".git",
        ".codex",
        ".grok",
        ".gemini",
        ".claude.json",
        ".mcp.json",
    ] {
        push(format!("Edit(**/{dir}/**)"));
    }
    for (seq, _) in DIRS {
        push(format!("Edit(**/{}/**)", seq.join("/")));
    }
    for (rel, _) in HOME {
        if rel.contains('.') && !rel.contains('/') && !rel.starts_with(".config") {
            // Un fichero (`~/.bashrc`) o una carpeta (`~/.ssh`): las dos formas.
            push(format!("Edit(~/{rel})"));
        }
        push(format!("Edit(~/{rel}/**)"));
    }
    let safe = |s: &str| {
        !s.chars().any(|c| {
            c.is_whitespace() || matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '(' | ')' | '!')
        })
    };
    if let Some(d) = p.data_dir.map(|d| d.to_string_lossy().into_owned())
        && d.starts_with('/')
        && safe(&d)
    {
        push(format!("Edit(/{d}/bots/**)"));
        push(format!("Edit(/{d}/skills/**)"));
    }
    for extra in p.extra.iter().filter(|e| safe(e)) {
        if extra.contains('/') {
            let shown = if extra.starts_with('/') {
                format!("/{extra}")
            } else {
                extra.clone()
            };
            push(format!("Edit({shown})"));
            push(format!("Edit({}/**)", shown.trim_end_matches('/')));
        } else {
            push(format!("Edit(**/{extra})"));
        }
    }
    out
}

const PRIVATE_NAMES: &[&str] = &[
    ".git",
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".pki",
    ".mozilla",
    ".thunderbird",
    ".netrc",
    "_netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    "credentials",
    "keyring",
    "keyrings",
    "kwalletd",
    "secrets",
    "shadow",
    "gshadow",
    "login data",
    "logins.json",
    "cookies",
    "cookies.sqlite",
    "chrome",
    "chromium",
    "firefox",
    "brave-browser",
    "vivaldi",
    "microsoft-edge",
    "browser-profiles",
    "serviceaccount",
];

/// Los nombres de código no son almacenes de secretos. No se aplica esa distinción a
/// nombres de directorio ni a los nombres y formatos reservados.
pub(crate) fn secret_path(path: &Path) -> bool {
    use crate::hub::approvals::mentions_secrets;
    let mut components = path.components().peekable();
    while let Some(c) = components.next() {
        let name = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        if (name != ".git" && PRIVATE_NAMES.contains(&name.as_str()))
            || [".pem", ".key", ".p12", ".pfx", ".kdbx"]
                .iter()
                .any(|ext| name.ends_with(ext))
        {
            return true;
        }
        let source_file = components.peek().is_none()
            && matches!(
                name.rsplit_once('.').map(|(_, ext)| ext),
                Some(
                    "rs" | "ts"
                        | "tsx"
                        | "js"
                        | "jsx"
                        | "svelte"
                        | "py"
                        | "go"
                        | "java"
                        | "c"
                        | "cpp"
                        | "h"
                        | "hpp"
                        | "rb"
                        | "sh"
                        | "md"
                        | "ipynb"
                )
            );
        if !source_file && mentions_secrets(&name) {
            return true;
        }
    }
    false
}

/// Rutas que no entran en la lista de lecturas automáticas (#448). Además de la lista
/// de escritura, comprueba los alias de las raíces protegidas y los nombres sensibles
/// en cualquier componente, en la ruta original y en la resuelta.
pub(crate) fn sensitive_for_automatic_read(
    original: &Path,
    resolved: &Path,
    p: &Protected<'_>,
    inside_task: bool,
    source_edit: bool,
) -> bool {
    let protected_root = |root: &Path| {
        original.starts_with(root)
            || resolved.starts_with(root)
            || root
                .canonicalize()
                .is_ok_and(|root| resolved.starts_with(root))
    };
    if reason(&original.to_string_lossy(), Some(resolved), p).is_some()
        || (!inside_task && p.data_dir.is_some_and(protected_root))
        || p.home.is_some_and(|home| {
            HOME.iter().any(|(rel, _)| protected_root(&home.join(rel)))
                || protected_root(&home.join(".config"))
        })
        || p.extra.iter().any(|extra| {
            if let Some(rel) = extra.strip_prefix("~/") {
                p.home.is_some_and(|home| protected_root(&home.join(rel)))
            } else {
                let root = Path::new(extra);
                root.is_absolute() && protected_root(root)
            }
        })
    {
        return true;
    }
    for path in [original, resolved] {
        if [
            "/dev",
            "/proc",
            "/sys",
            "/run",
            "/root",
            "/var/log",
            "/var/spool",
        ]
        .iter()
        .any(|base| path.starts_with(base))
            || (!inside_task && path.starts_with("/var/lib"))
            || (path.starts_with("/etc") && path != Path::new("/etc/os-release"))
        {
            return true;
        }
        for component in path.components() {
            let Some(name) = component.as_os_str().to_str() else {
                return true;
            };
            let name = name.to_ascii_lowercase();
            if PRIVATE_NAMES.contains(&name.as_str())
                || name.starts_with(".env")
                || (!source_edit && (name.contains("token") || name.contains("credential")))
                || [".pem", ".key", ".p12", ".pfx", ".kdbx"]
                    .iter()
                    .any(|s| name.ends_with(s))
            {
                return true;
            }
        }
    }
    source_edit && [original, resolved].into_iter().any(secret_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(extra: &'a [String]) -> Protected<'a> {
        Protected {
            home: Some(Path::new("/home/ana")),
            data_dir: Some(Path::new("/home/ana/.local/share/omabot")),
            extra,
        }
    }

    #[test]
    fn protected_paths_and_their_reasons() {
        let none: Vec<String> = Vec::new();
        let p = ctx(&none);
        let wt = "/home/ana/.local/share/omabot/worktrees/7-x";
        for (path, why) in [
            ("AGENTS.md", "instrucciones"),
            ("docs/claude.md", "instrucciones"),
            (&format!("{wt}/SOUL.md"), "instrucciones"),
            (".omabot/worktree.toml", ".omabot"),
            (&format!("{wt}/.github/workflows/ci.yml"), "CI"),
            (".gitea/workflows/check.yml", "CI"),
            (".git/hooks/pre-commit", "hooks"),
            (".githooks", "hooks"),
            (".husky/pre-push", "hooks"),
            (".git/config", ".git/config"),
            (".claude/settings.local.json", "Claude Code"),
            (".claude/settings.json", "Claude Code"),
            (".claude/skills/x/SKILL.md", "skills"),
            (".env", "entorno"),
            ("app/.env.production", "entorno"),
            ("/home/ana/.ssh/authorized_keys", "SSH"),
            ("/home/ana/.bashrc", "shell"),
            ("/home/ana/.config/systemd/user/x.service", "arranca"),
            ("/home/ana/.claude/settings.json", "Claude Code"),
            ("/home/ana/.local/share/omabot/bots/1/RONDA.md", "bots"),
            ("/home/ana/.local/share/omabot/bots/1/notas.txt", "bots"),
            ("/home/ana/.local/share/omabot/skills/x/SKILL.md", "skills"),
        ] {
            let r = reason(path, None, &p).unwrap_or_else(|| panic!("{path}: sin proteger"));
            assert!(r.contains(why), "{path}: {r}");
        }
        for path in [
            "src/main.rs",
            "README.md",
            "docs/agents.txt",
            ".env.example",
            ".github/dependabot.yml",
            ".claude/notas.md",
            ".gitignore",
            "/home/ana/.local/share/omabot/worktrees/7-x/src/lib.rs",
            "/tmp/settings.json",
            "config",
        ] {
            assert_eq!(reason(path, None, &p), None, "{path}");
        }
    }

    #[test]
    fn the_person_can_add_paths() {
        let extra = vec!["~/notas".to_owned(), "Makefile".to_owned()];
        let p = ctx(&extra);
        assert!(reason("/home/ana/notas/a.md", None, &p).is_some());
        assert!(reason("sub/makefile", None, &p).is_some());
        assert!(reason("/home/ana/otras/a.md", None, &p).is_none());
        // La resuelta también cuenta (un enlace simbólico que apunta a una protegida).
        assert!(reason("enlace", Some(Path::new("/home/ana/.ssh/config")), &p).is_some());
        let rules = claude_ask_rules(&p);
        assert!(
            rules.contains(&"Edit(**/AGENTS.md)".to_owned()),
            "{rules:?}"
        );
        assert!(rules.contains(&"Edit(**/.github/workflows/**)".to_owned()));
        assert!(rules.contains(&"Edit(~/.ssh/**)".to_owned()));
        assert!(rules.contains(&"Edit(~/.bashrc)".to_owned()));
        assert!(rules.contains(&"Edit(//home/ana/.local/share/omabot/bots/**)".to_owned()));
        assert!(rules.contains(&"Edit(~/notas/**)".to_owned()));
        assert!(rules.contains(&"Edit(**/Makefile)".to_owned()));
    }
}
