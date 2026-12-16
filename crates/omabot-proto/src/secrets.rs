//! Secretos de los bots (#340): claves que un bot pide a la persona con `secret_request`.
//!
//! El bot nombra el secreto (un nombre de variable de entorno) y dice para qué lo quiere; la
//! persona escribe el valor en una tarjeta con un campo enmascarado y el daemon lo guarda
//! **directamente** en el llavero, con un espacio por bot. El valor no pasa por el chat, la
//! línea de tiempo, el log ni el contexto del modelo: el bot solo recibe «guardado como
//! `$NOMBRE`» y, desde su siguiente turno, la variable de entorno en el proceso de su motor.
//!
//! Aquí van los tipos del protocolo y la validación del nombre, compartida por el daemon y los
//! clientes.

use serde::{Deserialize, Serialize};

/// Largo máximo del nombre de un secreto.
pub const MAX_SECRET_NAME_CHARS: usize = 64;
/// Largo máximo de para qué lo quiere el bot y de su alcance.
pub const MAX_SECRET_PURPOSE_CHARS: usize = 500;
pub const MAX_SECRET_SCOPE_CHARS: usize = 200;
/// Largo mínimo del valor: con menos, la redacción no lo taparía (no se redactan valores
/// exactos tan cortos para no tapar palabras normales).
pub const MIN_SECRET_VALUE_CHARS: usize = 8;
/// Largo máximo del valor, en bytes.
pub const MAX_SECRET_VALUE_BYTES: usize = 16 * 1024;
/// Secretos como mucho por bot.
pub const MAX_BOT_SECRETS: usize = 32;

/// Variables que un secreto nunca puede pisar: cambiarían cómo se ejecuta el motor o las
/// órdenes del bot (cargadores, intérpretes, shell, git, el propio omaBOT…).
const RESERVED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PWD",
    "OLDPWD",
    "TERM",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "IFS",
    "ENV",
    "BASH_ENV",
    "PS4",
    "PROMPT_COMMAND",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PYTHONPATH",
    "PYTHONSTARTUP",
    "PYTHONHOME",
    "PERL5LIB",
    "PERL5OPT",
    "RUBYOPT",
    "RUBYLIB",
    "JAVA_TOOL_OPTIONS",
    "MAVEN_OPTS",
    "GLIBC_TUNABLES",
    "SSH_AUTH_SOCK",
    "SSH_ASKPASS",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "EDITOR",
    "VISUAL",
    "PAGER",
];

/// Prefijos reservados: los del cargador dinámico, git, el propio omaBOT y los motores (un
/// secreto no puede cambiar con qué cuenta trabaja el motor del bot).
const RESERVED_PREFIXES: &[&str] = &[
    "LD_",
    "DYLD_",
    "GIT_",
    "OMABOT_",
    "CLAUDE_",
    "ANTHROPIC_",
    "CODEX_",
    "OPENAI_",
    "XAI_",
    "GROK_",
    "OLLAMA_",
    "LC_",
    "XDG_",
    "NPM_CONFIG_",
    "CARGO_",
    "RUSTUP_",
    "RUSTC",
    "RUSTFLAGS",
];

/// Por qué `name` no vale como nombre de secreto, o `None` si vale: una variable de entorno en
/// mayúsculas (`A-Z`, `0-9` y `_`, empezando por letra), de 64 caracteres como mucho y que no
/// pise una variable reservada.
pub fn secret_name_error(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("falta el nombre del secreto".into());
    }
    if name.chars().count() > MAX_SECRET_NAME_CHARS {
        return Some(format!(
            "el nombre del secreto no puede pasar de {MAX_SECRET_NAME_CHARS} caracteres"
        ));
    }
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_uppercase());
    if !first_ok
        || !name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return Some(format!(
            "«{name}» no vale: el nombre es una variable de entorno en mayúsculas (A-Z, 0-9 y _, \
             empezando por letra), p. ej. «NOTION_TOKEN»"
        ));
    }
    if RESERVED.contains(&name) || RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return Some(format!(
            "«{name}» está reservada: cambiaría cómo se ejecutan el motor o las órdenes del bot. \
             Usa otro nombre, p. ej. con el servicio delante («MISERVICIO_TOKEN»)"
        ));
    }
    None
}

/// ¿Vale `name` como nombre de secreto?
pub fn valid_secret_name(name: &str) -> bool {
    secret_name_error(name).is_none()
}

/// Respuestas de texto con las que se puede rechazar una petición de secreto. Es una lista
/// cerrada, y no «cualquier negativa», para que un valor que se escriba por error en el campo
/// de respuesta nunca se acepte (y se guarde) como si fuera un rechazo.
pub const SECRET_REFUSALS: &[&str] = &[
    "no",
    "no, gracias",
    "mejor no",
    "ahora no",
    "denegar",
    "rechazar",
    "cancelar",
];

/// ¿Rechaza `answer` una petición de secreto? (Ver [`SECRET_REFUSALS`].)
pub fn is_secret_refusal(answer: &str) -> bool {
    let a = answer.trim().to_lowercase();
    let a = a.trim_end_matches(['.', '!']);
    SECRET_REFUSALS.contains(&a)
}

/// Lo que pide un bot con `secret_request`: va en la pregunta ([`crate::Question::secret`]).
/// Nunca lleva el valor.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretAsk {
    /// Nombre de la variable de entorno con la que lo recibirá (`NOTION_TOKEN`).
    pub name: String,
    /// Para qué lo quiere el bot.
    pub purpose: String,
    /// Dónde se usará (un servicio, un dominio, una cuenta…), si lo dice.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
}

/// Un secreto guardado de un bot, tal como lo ven los clientes: nombre, para qué y cuándo.
/// El valor vive solo en el llavero y nunca sale del daemon.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSecret {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_env_vars_and_not_reserved() {
        for ok in ["NOTION_TOKEN", "A", "MI_API_KEY2", "STRIPE_SK"] {
            assert!(valid_secret_name(ok), "{ok}");
        }
        for bad in [
            "",
            "notion_token",
            "1TOKEN",
            "_TOKEN",
            "NOTION-TOKEN",
            "TOKEN NUEVO",
            "PATH",
            "LD_PRELOAD",
            "GIT_ASKPASS",
            "OMABOT_TOOL_TOKEN",
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "NODE_OPTIONS",
            "ÑANDÚ",
        ] {
            assert!(!valid_secret_name(bad), "{bad}");
        }
        assert!(!valid_secret_name(&"A".repeat(65)));
    }

    #[test]
    fn only_short_closed_refusals() {
        for ok in ["No", " no. ", "Mejor no", "CANCELAR!"] {
            assert!(is_secret_refusal(ok), "{ok}");
        }
        for bad in ["no-es-mi-clave-123", "sí", "nope", "no deneg x", ""] {
            assert!(!is_secret_refusal(bad), "{bad}");
        }
    }

    #[test]
    fn ask_round_trips_without_empty_scope() {
        let ask = SecretAsk {
            name: "NOTION_TOKEN".into(),
            purpose: "leer tu base de datos de lecturas".into(),
            scope: String::new(),
        };
        let json = serde_json::to_string(&ask).unwrap();
        assert!(!json.contains("scope"), "{json}");
        assert_eq!(serde_json::from_str::<SecretAsk>(&json).unwrap(), ask);
    }
}
