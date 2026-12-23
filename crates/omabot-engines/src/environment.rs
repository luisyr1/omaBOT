//! Entorno de los procesos de motor, separado del aislamiento por grupo de procesos.

use std::{env, io, path::Path};

use crate::executable::Search;

use tokio::process::Command;

use crate::{ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_CODEX_APP, ENGINE_GROK};

const COMMON_ENV: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_ADDRESS",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_IDENTIFICATION",
    "LC_MEASUREMENT",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NAME",
    "LC_NUMERIC",
    "LC_PAPER",
    "LC_TELEPHONE",
    "LC_TIME",
    "TERM",
    "SHELL",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// Construye un proceso sin heredar el entorno del daemon. El llamante añade después
/// las variables explícitas del turno y los ajustes propios del arranque.
pub(crate) fn engine_command(
    program: &Path,
    engine: &str,
    extra: &[String],
) -> io::Result<Command> {
    let search = Search::for_user();
    let program = search.resolve(program)?;
    Ok(resolved_engine_command(&search, &program, engine, extra))
}

/// El PATH que reciben los motores, para lo demás que se ejecuta en nombre de un bot: los
/// controles y la preparación del worktree. Acaba siempre en `/usr/bin`, donde está el propio
/// intérprete, aunque no se pueda acreditar su dueño. Lee el disco y puede preguntar al
/// gestor de usuario.
pub fn tool_path() -> std::ffi::OsString {
    with_system(Search::for_user().path())
}

/// Carpetas de programas que quedan fuera de [`tool_path`] solo porque otros pueden escribir en ellas.
pub fn rejected_tool_dirs() -> Vec<std::path::PathBuf> {
    Search::for_user().writable_by_others()
}

fn with_system(path: std::ffi::OsString) -> std::ffi::OsString {
    let system = Path::new("/usr/bin");
    let mut dirs: Vec<_> = env::split_paths(&path)
        .filter(|dir| dir != Path::new("/dev/null"))
        .collect();
    if !dirs.iter().any(|dir| dir == system) {
        dirs.push(system.into());
    }
    env::join_paths(dirs).unwrap_or(path)
}

fn resolved_engine_command(
    search: &Search,
    program: &Path,
    engine: &str,
    extra: &[String],
) -> Command {
    let (own, opt_in): (&[&str], _) = match engine {
        ENGINE_CLAUDE => (
            &[
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_AWS_API_KEY",
                "ANTHROPIC_BEDROCK_BASE_URL",
                "ANTHROPIC_VERTEX_BASE_URL",
                "ANTHROPIC_FOUNDRY_API_KEY",
                "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
                "ANTHROPIC_FOUNDRY_BASE_URL",
                "ANTHROPIC_FOUNDRY_RESOURCE",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
                "NODE_EXTRA_CA_CERTS",
            ],
            Some("OMABOT_CLAUDE_ENV"),
        ),
        ENGINE_CODEX | ENGINE_CODEX_APP => (
            &[
                "CODEX_HOME",
                "CODEX_API_KEY",
                "OPENAI_API_KEY",
                "OPENAI_BASE_URL",
                "CODEX_CA_CERTIFICATE",
            ],
            Some("OMABOT_CODEX_ENV"),
        ),
        ENGINE_GROK => (
            &["GROK_HOME", "XAI_API_KEY", "GROK_DEPLOYMENT_KEY"],
            Some("OMABOT_GROK_ENV"),
        ),
        // ACP genérico y Hermes usan también la lista explícita de AcpConfig.
        _ => (&[], None),
    };
    let configured = opt_in.and_then(|key| env::var(key).ok());
    let names = own
        .iter()
        .copied()
        .chain(extra.iter().map(String::as_str))
        .chain(
            configured
                .iter()
                .flat_map(|list| list.split(',').map(str::trim)),
        );
    let mut command = base_command(search, program);
    for name in
        names.filter(|name| !name.is_empty() && !name.contains(['=', '\0']) && !resolver_env(name))
    {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// Para sondear no se heredan variables de autenticación ni la lista opt-in.
pub(crate) fn probe_command(search: &Search, program: &Path, engine: &str) -> Command {
    let mut command = base_command(search, program);
    let home = match engine {
        ENGINE_CLAUDE => Some("CLAUDE_CONFIG_DIR"),
        ENGINE_CODEX => Some("CODEX_HOME"),
        _ => None,
    };
    if let Some(name) = home
        && let Some(path) = env::var_os(name)
        && Path::new(&path).is_absolute()
    {
        command.env(name, path);
    }
    command
}

fn base_command(search: &Search, program: &Path) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    for &name in COMMON_ENV {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("PATH", search.path());
    // Un comando global de pnpm no debe elegir una copia fijada por el proyecto.
    command.env("PNPM_SHIM_BYPASS", "1");
    command
}

fn resolver_env(name: &str) -> bool {
    matches!(name, "PATH" | "PNPM_SHIM_BYPASS")
}

/// El turno o el MCP no pueden sustituir el PATH ni reactivar los shims de proyecto.
pub(crate) fn extend_engine_env(command: &mut Command, env: &[(String, String)]) {
    command.envs(
        env.iter()
            .filter(|(k, _)| !resolver_env(k))
            .map(|(k, v)| (k, v)),
    );
}
