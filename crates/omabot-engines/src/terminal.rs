//! Sesión de un bot en una terminal interactiva (#313).
//!
//! La persona puede «meterse» en la sesión del motor de un bot: el daemon compone la orden de
//! la CLI interactiva que la retoma (`claude --resume <id>`, `codex resume <id>`,
//! `grok --resume=<id>`) y, al devolverla, mira si el motor la guardó con otro id.
//!
//! La orden no lleva secretos: el token de las herramientas de omaBOT va en el entorno
//! (`$OMABOT_TOOL_TOKEN`), nunca en `argv`, que cualquier usuario puede leer en `/proc`. Tampoco
//! lleva los permisos del bot (`--allowedTools`, el modo de permisos, el puente de permisos)
//! ni su prompt de sistema: en la terminal decide la persona.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::McpServer;

/// Motores que saben abrir su sesión en una terminal.
pub const TERMINAL_ENGINES: &[&str] = &[
    crate::ENGINE_CLAUDE,
    crate::ENGINE_CODEX,
    crate::ENGINE_CODEX_APP,
    crate::ENGINE_GROK,
    crate::ENGINE_FAKE,
];

/// ¿Puede el motor `engine` abrir su sesión en una terminal?
pub fn supports_terminal(engine: &str) -> bool {
    TERMINAL_ENGINES.contains(&engine)
}

/// Lo que hace falta para componer la orden interactiva.
#[derive(Debug, Clone, Default)]
pub struct TerminalSession {
    /// Sesión guardada del bot en ese canal (`None`: aún no ha hablado).
    pub session_id: Option<String>,
    /// Id para una sesión nueva, si el motor permite elegirlo (`claude --session-id`).
    pub new_session_id: String,
    /// Servidor MCP de omaBOT con las herramientas del bot (sin la de permisos). Su `env` no
    /// entra en la orden: lo pone en el entorno quien la lance.
    pub mcp_servers: Vec<McpServer>,
}

/// Orden compuesta: `argv` completo (programa incluido) y la sesión que abre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommand {
    pub argv: Vec<String>,
    pub session_id: String,
    /// `true` si retoma una sesión existente; `false` si la crea con `session_id`.
    pub resumed: bool,
}

/// Error para los motores sin sesión previa que retomar.
pub(crate) fn no_session(engine: &str) -> String {
    format!(
        "aún no hay sesión de {engine} con este bot en este canal: escríbele antes un mensaje \
         para que la abra"
    )
}

/// Carpeta de Claude Code con las transcripciones por proyecto: `$CLAUDE_CONFIG_DIR/projects`
/// o `~/.claude/projects`.
pub fn claude_projects_dir() -> Option<PathBuf> {
    let base = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))?;
    Some(base.join("projects"))
}

/// Nombre de la carpeta de proyecto que usa Claude Code para `cwd`: la ruta con todo lo que
/// no sea ASCII alfanumérico cambiado por `-`.
pub fn claude_project_key(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Sesión de Claude Code más reciente para `cwd` modificada desde `since`: el nombre (sin
/// `.jsonl`) del fichero de transcripción más nuevo de su carpeta de proyecto bajo `projects`.
pub fn latest_claude_session(projects: &Path, cwd: &Path, since: SystemTime) -> Option<String> {
    let dir = projects.join(claude_project_key(cwd));
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                return None;
            }
            let modified = e.metadata().ok()?.modified().ok()?;
            let id = path.file_stem()?.to_str()?.to_owned();
            (modified >= since).then_some((modified, id))
        })
        .max()
        .map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn project_key_replaces_non_alphanumerics() {
        assert_eq!(
            claude_project_key(Path::new("/srv/equipo/mi.repo_x")),
            "-srv-equipo-mi-repo-x"
        );
    }

    #[test]
    fn latest_session_is_the_newest_transcript_since() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = Path::new("/srv/proyecto");
        let dir = tmp.path().join(claude_project_key(cwd));
        std::fs::create_dir_all(&dir).unwrap();
        let since = SystemTime::now() - Duration::from_secs(60);
        // Sin transcripciones nuevas, nada.
        assert_eq!(latest_claude_session(tmp.path(), cwd, since), None);
        let old = std::fs::File::create(dir.join("vieja.jsonl")).unwrap();
        old.set_modified(since - Duration::from_secs(600)).unwrap();
        std::fs::write(dir.join("notas.txt"), "x").unwrap();
        assert_eq!(latest_claude_session(tmp.path(), cwd, since), None);
        let a = std::fs::File::create(dir.join("sesion-a.jsonl")).unwrap();
        a.set_modified(since + Duration::from_secs(10)).unwrap();
        let b = std::fs::File::create(dir.join("sesion-b.jsonl")).unwrap();
        b.set_modified(since + Duration::from_secs(20)).unwrap();
        assert_eq!(
            latest_claude_session(tmp.path(), cwd, since).as_deref(),
            Some("sesion-b")
        );
        // Otra carpeta de trabajo no mira esas.
        assert_eq!(
            latest_claude_session(tmp.path(), Path::new("/srv/otro"), since),
            None
        );
    }

    #[test]
    fn supported_engines() {
        assert!(supports_terminal("claude"));
        assert!(supports_terminal("codex"));
        assert!(supports_terminal("grok"));
        assert!(!supports_terminal("ollama"));
        assert!(!supports_terminal("openai-compat"));
    }
}
