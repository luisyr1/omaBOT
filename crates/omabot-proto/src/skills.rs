//! Skills en formato `SKILL.md` (#190).
//!
//! Una skill es una carpeta con un `SKILL.md` (frontmatter YAML con `name` y `description` y,
//! debajo, el procedimiento en Markdown) y, si acaso, ficheros de apoyo. Es el formato abierto
//! de Agent Skills que ya leen Claude Code, Codex y Hermes Agent.
//!
//! - **Biblioteca**: `<datos>/skills/<nombre>/`, que gestiona la persona (crear, importar,
//!   borrar) y, de solo lectura, otras carpetas como `~/.agents/skills`.
//! - **Activación por bot**: cada bot usa solo las skills que la persona le activa.
//! - **Divulgación progresiva**: el bot ve el índice (nombre y descripción) y carga el cuerpo
//!   cuando la necesita (`skill_read`); Claude Code las recibe de forma nativa.
//! - **Propuestas**: un bot propone una skill nueva con `skill_propose` y queda como tarjeta
//!   que la persona acepta o descarta; nunca escribe en la biblioteca por su cuenta.
//!
//! Las skills son **datos**: tamaños acotados y nada de lo que traen se ejecuta solo.

use serde::{Deserialize, Serialize};

use crate::{MessageId, TaskId};

/// Origen del borrador que pide la persona (#202).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SkillLesson {
    Task { task_id: TaskId },
    Conversation { message_id: MessageId },
}

/// Fichero principal de una skill.
pub const SKILL_FILE: &str = "SKILL.md";
/// Largo máximo del nombre (como en la especificación de Agent Skills).
pub const MAX_SKILL_NAME_CHARS: usize = 64;
/// Largo máximo de la descripción (como en la especificación de Agent Skills).
pub const MAX_SKILL_DESCRIPTION_CHARS: usize = 1024;
/// Tamaño máximo de `SKILL.md`, frontmatter incluido.
pub const MAX_SKILL_FILE_BYTES: usize = 64 * 1024;
/// Tamaño máximo de una skill entera (con sus ficheros de apoyo).
pub const MAX_SKILL_DIR_BYTES: u64 = 1024 * 1024;
/// Ficheros que puede tener una skill (con `SKILL.md`).
pub const MAX_SKILL_FILES: usize = 64;
/// Profundidad máxima de carpetas dentro de una skill.
pub const MAX_SKILL_DEPTH: usize = 4;
/// Skills que puede tener activas un bot.
pub const MAX_BOT_SKILLS: usize = 50;
/// Caracteres de la descripción que entran en el índice del prompt de sistema.
pub const SKILL_INDEX_DESCRIPTION_CHARS: usize = 300;

/// De dónde viene una skill.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    /// La biblioteca de omaBOT (`<datos>/skills`): se puede editar y borrar.
    Library,
    /// Otra carpeta configurada (`~/.agents/skills`…): solo lectura.
    External,
}

impl SkillSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SkillSource::Library => "library",
            SkillSource::External => "external",
        }
    }
}

/// Una skill de la biblioteca, sin el cuerpo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub source: SkillSource,
    /// Carpeta de la skill en la máquina del daemon.
    pub path: String,
    /// Ficheros de apoyo (rutas relativas a la carpeta, sin `SKILL.md`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Bytes de la skill entera.
    #[serde(default)]
    pub bytes: u64,
    /// Licencia que declara (`license` del frontmatter), para la procedencia.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Activa en el bot por el que se pregunta (solo en `list_skills` con `bot_id`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
}

/// Una skill con su `SKILL.md` entero.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDetail {
    #[serde(flatten)]
    pub info: SkillInfo,
    /// Cuerpo de `SKILL.md` (sin el frontmatter).
    pub body: String,
    /// Si se pidió un fichero de apoyo, su ruta relativa y su contenido textual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_content: Option<String>,
}

/// Skill que propone un bot (`skill_propose`): se guarda con la tarjeta y se escribe en la
/// biblioteca solo si la persona la acepta.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDraft {
    pub name: String,
    pub description: String,
    pub body: String,
    /// Ya hay una skill con ese nombre en la biblioteca: aceptar la sustituye.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaces: bool,
    /// Versión revisada para una mejora. Ausente en borradores antiguos y skills nuevas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<SkillRevision>,
}

/// Datos redactados para comparar con el borrador y huella del SKILL.md de partida.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRevision {
    pub description: String,
    pub body: String,
    pub sha256: String,
}

/// ¿Es `name` un nombre de skill válido? Minúsculas, cifras y guiones sueltos, como en la
/// especificación de Agent Skills (`pdf-tools`, `informe-semanal`).
pub fn valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_SKILL_NAME_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

/// Error para un nombre no válido.
pub fn skill_name_error(name: &str) -> String {
    format!(
        "nombre de skill «{name}» no válido: minúsculas, cifras y guiones, hasta \
         {MAX_SKILL_NAME_CHARS} caracteres (p. ej. informe-semanal)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["pdf", "informe-semanal", "a1-b2", "x"] {
            assert!(valid_skill_name(ok), "{ok}");
        }
        for bad in [
            "",
            "-a",
            "a-",
            "a--b",
            "Mayus",
            "con espacio",
            "../x",
            "a/b",
            "ñ",
            &"a".repeat(65),
        ] {
            assert!(!valid_skill_name(bad), "{bad}");
        }
    }

    #[test]
    fn wire() {
        let d = SkillDetail {
            info: SkillInfo {
                name: "x".into(),
                description: "d".into(),
                source: SkillSource::Library,
                path: "/p".into(),
                files: vec![],
                bytes: 3,
                license: None,
                active: false,
            },
            body: "b".into(),
            file: None,
            file_content: None,
        };
        let j = serde_json::to_value(&d).unwrap();
        assert_eq!(j["source"], "library");
        assert_eq!(j["body"], "b");
        assert!(j.get("file").is_none());
        assert!(j.get("file_content").is_none());
        assert!(j.get("active").is_none() && j.get("files").is_none());
        assert_eq!(serde_json::from_value::<SkillDetail>(j).unwrap(), d);
    }
}
