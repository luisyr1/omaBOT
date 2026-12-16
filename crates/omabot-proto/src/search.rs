//! Búsqueda de texto completo (#129): en las conversaciones, la memoria de los bots, los
//! títulos de tareas y rutinas y las skills de la biblioteca (#412). FTS5 en el store del daemon, sin LLM: lo que se devuelve es
//! texto literal (ya redactado) con las coincidencias marcadas.
//!
//! La consulta es texto libre: cada palabra tiene que aparecer (en cualquier orden, sin
//! distinguir mayúsculas ni tildes, y la última también como principio de palabra), lo que va
//! entre comillas es una frase exacta y una palabra con `-` delante excluye.

use serde::{Deserialize, Serialize};

use crate::{Author, BotId, ChannelId, MessageId, RoutineId, TaskId};

/// Resultados que devuelve [`crate::Request::Search`] si no se indica `limit`.
pub const DEFAULT_SEARCH_LIMIT: u32 = 20;
/// Máximo que se atiende en [`crate::Request::Search`].
pub const MAX_SEARCH_LIMIT: u32 = 100;
/// Caracteres que admite una consulta.
pub const MAX_SEARCH_QUERY_CHARS: usize = 500;

/// Dónde buscar.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchScope {
    /// Todo.
    #[default]
    All,
    /// Los mensajes de los canales.
    Messages,
    /// Las entradas de `MEMORY.md` de los bots.
    Memory,
    /// Título y descripción de las tareas.
    Tasks,
    /// Nombre e instrucción de las rutinas.
    Routines,
    /// Nombre, descripción y `SKILL.md` de las skills de la biblioteca (#412).
    Skills,
}

impl SearchScope {
    pub fn as_str(self) -> &'static str {
        match self {
            SearchScope::All => "all",
            SearchScope::Messages => "messages",
            SearchScope::Memory => "memory",
            SearchScope::Tasks => "tasks",
            SearchScope::Routines => "routines",
            SearchScope::Skills => "skills",
        }
    }

    /// Acepta el nombre en inglés o en español (`mensajes`, `memoria`, `tareas`, `rutinas`,
    /// `skills`, `todo`).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "all" | "todo" | "todos" => SearchScope::All,
            "messages" | "mensajes" => SearchScope::Messages,
            "memory" | "memoria" => SearchScope::Memory,
            "tasks" | "tareas" => SearchScope::Tasks,
            "routines" | "rutinas" => SearchScope::Routines,
            "skills" | "skill" => SearchScope::Skills,
            _ => return None,
        })
    }

    /// Tipo de resultado que cubre (`None`: todos).
    pub fn kind(self) -> Option<SearchHitKind> {
        match self {
            SearchScope::All => None,
            SearchScope::Messages => Some(SearchHitKind::Message),
            SearchScope::Memory => Some(SearchHitKind::Memory),
            SearchScope::Tasks => Some(SearchHitKind::Task),
            SearchScope::Routines => Some(SearchHitKind::Routine),
            SearchScope::Skills => Some(SearchHitKind::Skill),
        }
    }
}

/// Qué se ha encontrado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchHitKind {
    Message,
    Memory,
    Task,
    Routine,
    /// Una skill de la biblioteca (#412).
    Skill,
}

impl SearchHitKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SearchHitKind::Message => "message",
            SearchHitKind::Memory => "memory",
            SearchHitKind::Task => "task",
            SearchHitKind::Routine => "routine",
            SearchHitKind::Skill => "skill",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "message" => SearchHitKind::Message,
            "memory" => SearchHitKind::Memory,
            "task" => SearchHitKind::Task,
            "routine" => SearchHitKind::Routine,
            "skill" => SearchHitKind::Skill,
            _ => return None,
        })
    }
}

/// Un trozo de un fragmento: texto literal y si es una coincidencia.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetPart {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hit: bool,
}

/// Un resultado. Según `kind` lleva las referencias para saltar a él: un mensaje, su canal y
/// su autor; una entrada de memoria, su bot y su id; una tarea o una rutina, su id (y su bot);
/// una skill, su nombre.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub kind: SearchHitKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<RoutineId>,
    /// Id de la entrada en `MEMORY.md` (el de `list_memory`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_entry_id: Option<String>,
    /// Nombre de la skill (el de `get_skill`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    /// Mensaje: el bot autor. Memoria y rutina: su bot. Tarea: el bot asignado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Autor de un mensaje.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Author>,
    /// Título de una tarea o nombre de una rutina o de una skill (sin marcas).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Fragmento alrededor de las coincidencias (redactado), en trozos.
    pub snippet: Vec<SnippetPart>,
    pub created_at_ms: i64,
}

impl SearchHit {
    /// El fragmento como texto, con las coincidencias entre `open` y `close`.
    pub fn snippet_text(&self, open: &str, close: &str) -> String {
        snippet_text(&self.snippet, open, close)
    }
}

/// Une los trozos de un fragmento con las coincidencias entre `open` y `close`.
pub fn snippet_text(parts: &[SnippetPart], open: &str, close: &str) -> String {
    let mut out = String::new();
    for p in parts {
        if p.hit {
            out.push_str(open);
            out.push_str(&p.text);
            out.push_str(close);
        } else {
            out.push_str(&p.text);
        }
    }
    out
}

/// Marca de inicio de coincidencia que usa el store en los fragmentos (carácter de control
/// que no aparece en texto normal).
pub const HIT_OPEN: char = '\u{2}';
/// Marca de fin de coincidencia.
pub const HIT_CLOSE: char = '\u{3}';

/// Parte un fragmento con las marcas [`HIT_OPEN`]/[`HIT_CLOSE`] en trozos. Los saltos de
/// línea y los espacios repetidos se quedan en uno.
pub fn parse_snippet(marked: &str) -> Vec<SnippetPart> {
    let mut parts: Vec<SnippetPart> = Vec::new();
    let mut cur = String::new();
    let mut hit = false;
    fn flush(cur: &mut String, hit: bool, parts: &mut Vec<SnippetPart>) {
        if cur.is_empty() {
            return;
        }
        match parts.last_mut() {
            Some(last) if last.hit == hit => last.text.push_str(cur),
            _ => parts.push(SnippetPart {
                text: cur.clone(),
                hit,
            }),
        }
        cur.clear();
    }
    let mut prev_space = false;
    for c in marked.chars() {
        match c {
            HIT_OPEN => {
                flush(&mut cur, hit, &mut parts);
                hit = true;
            }
            HIT_CLOSE => {
                flush(&mut cur, hit, &mut parts);
                hit = false;
            }
            c if c.is_whitespace() => {
                if !prev_space {
                    cur.push(' ');
                }
                prev_space = true;
                continue;
            }
            c => cur.push(c),
        }
        prev_space = false;
    }
    flush(&mut cur, hit, &mut parts);
    if let Some(first) = parts.first_mut() {
        let t = first.text.trim_start().to_owned();
        first.text = t;
    }
    if let Some(last) = parts.last_mut() {
        let t = last.text.trim_end().to_owned();
        last.text = t;
    }
    parts.retain(|p| !p.text.is_empty());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_parts_and_text() {
        let parts = parse_snippet("…lo que \u{2}decidimos\u{3} sobre\n\n la \u{2}caché\u{3}  ");
        assert_eq!(
            parts,
            vec![
                SnippetPart {
                    text: "…lo que ".into(),
                    hit: false
                },
                SnippetPart {
                    text: "decidimos".into(),
                    hit: true
                },
                SnippetPart {
                    text: " sobre la ".into(),
                    hit: false
                },
                SnippetPart {
                    text: "caché".into(),
                    hit: true
                },
            ]
        );
        assert_eq!(
            snippet_text(&parts, "«", "»"),
            "…lo que «decidimos» sobre la «caché»"
        );
        assert!(parse_snippet("").is_empty());
    }

    #[test]
    fn scope_names() {
        assert_eq!(SearchScope::parse("Memoria"), Some(SearchScope::Memory));
        assert_eq!(SearchScope::parse("tasks"), Some(SearchScope::Tasks));
        assert_eq!(SearchScope::parse("x"), None);
        assert_eq!(SearchScope::parse("Skills"), Some(SearchScope::Skills));
        assert_eq!(SearchScope::Skills.kind(), Some(SearchHitKind::Skill));
        let hit: SearchHit = serde_json::from_str(
            r#"{"kind":"skill","skill_name":"informe","title":"Informe","snippet":[],"created_at_ms":1}"#,
        )
        .unwrap();
        assert_eq!(hit.kind, SearchHitKind::Skill);
        assert_eq!(hit.skill_name.as_deref(), Some("informe"));
        assert_eq!(SearchScope::default(), SearchScope::All);
        let json = serde_json::to_string(&SearchScope::Routines).unwrap();
        assert_eq!(json, "\"routines\"");
        for k in [
            SearchHitKind::Message,
            SearchHitKind::Memory,
            SearchHitKind::Task,
            SearchHitKind::Routine,
            SearchHitKind::Skill,
        ] {
            assert_eq!(SearchHitKind::parse(k.as_str()), Some(k));
        }
    }
}
