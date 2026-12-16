//! Notas por línea sobre el diff de una tarea (#311).
//!
//! La persona revisa el trabajo de un bot programador antes (o además) del PR: lee el diff del
//! worktree de la tarea contra su base, apunta notas sobre líneas concretas y las manda todas
//! juntas al bot en **un** aviso de sistema que le lanza un turno.
//!
//! - [`crate::Request::TaskDiff`] → [`crate::Reply::TaskDiff`]: el diff unificado del worktree
//!   (lo confirmado y lo que no, con los ficheros nuevos no ignorados) contra el punto en el que
//!   la rama sale de su base, por ficheros y trozos, con tope de tamaño. Los binarios solo se
//!   nombran.
//! - [`crate::Request::AddDiffNote`], [`crate::Request::ListDiffNotes`] y
//!   [`crate::Request::DeleteDiffNote`]: las notas, guardadas en el store.
//! - [`crate::Request::SendDiffNotes`]: manda las pendientes al bot programador de la tarea y
//!   las marca como enviadas.
//!
//! Cada nota se ancla al commit (`commit_sha`) y al contenido (`diff_id`) que había al
//! escribirla, y guarda el texto de su línea. Si después esa línea ya no dice lo mismo, la
//! nota sale como desfasada (`outdated`), pero no se pierde.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{BotId, MessageId, TaskId};

pub type DiffNoteId = Uuid;

/// Caracteres, como mucho, del texto de una nota.
pub const MAX_DIFF_NOTE_CHARS: usize = 4000;
/// Caracteres, como mucho, del comentario general que acompaña al envío.
pub const MAX_DIFF_EXTRA_CHARS: usize = 4000;
/// Notas pendientes, como mucho, por tarea.
pub const MAX_PENDING_DIFF_NOTES: usize = 100;
/// Líneas de diff (contexto, añadidas y quitadas), como mucho, en un [`TaskDiff`]. Los ficheros
/// que no caben van sin trozos y con `truncated`.
pub const MAX_DIFF_LINES: usize = 20_000;
/// Caracteres, como mucho, de cada línea del diff (las más largas se recortan).
pub const MAX_DIFF_LINE_CHARS: usize = 1000;

/// Lado del diff al que se refiere una línea: el nuevo (lo que hay ahora en el worktree) o el
/// viejo (la base; para comentar líneas quitadas).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSide {
    #[default]
    New,
    Old,
}

impl DiffSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Old => "old",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "new" => Some(Self::New),
            "old" => Some(Self::Old),
            _ => None,
        }
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            Self::New => "lado nuevo",
            Self::Old => "lado viejo",
        }
    }
}

/// Qué le pasa a un fichero en el diff.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl DiffFileStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
        }
    }
}

/// Tipo de una línea de un trozo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HunkLineKind {
    /// Contexto: igual en los dos lados.
    Context,
    Add,
    Del,
}

/// Una línea de un trozo, con su número en cada lado en el que existe.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HunkLine {
    pub kind: HunkLineKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<u32>,
    pub text: String,
}

/// Un trozo (`@@ -a,b +c,d @@`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    /// La cabecera tal cual (`@@ -1,3 +1,4 @@ fn main`).
    pub header: String,
    pub lines: Vec<HunkLine>,
}

/// Un fichero del diff.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    /// Ruta en el lado nuevo (en uno borrado, la que tenía).
    pub path: String,
    /// Ruta anterior, si se ha renombrado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: DiffFileStatus,
    pub additions: u32,
    pub deletions: u32,
    /// Binario: no hay trozos ni se pueden poner notas.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binary: bool,
    /// No cabe en el tope de [`MAX_DIFF_LINES`]: va sin trozos.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hunks: Vec<DiffHunk>,
}

/// El diff de una tarea (`task_diff`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiff {
    pub task_id: TaskId,
    /// Contra qué se compara: la rama base (`main`, `origin/main`…).
    pub base_ref: String,
    /// El commit en el que la rama de la tarea sale de su base (`merge-base`).
    pub base_sha: String,
    /// `HEAD` del worktree.
    pub head_sha: String,
    /// Identidad del contenido comparado: el árbol de git de todo el worktree (lo confirmado y
    /// lo que no). Cambia en cuanto cambia un fichero.
    pub diff_id: String,
    /// Ficheros con cambios sin confirmar (incluidos los nuevos no ignorados).
    pub uncommitted: u32,
    pub files: Vec<DiffFile>,
    /// Algún fichero va sin trozos por el tope de tamaño.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// Una nota por línea.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffNote {
    pub id: DiffNoteId,
    pub task_id: TaskId,
    pub path: String,
    /// Número de línea (desde 1) en el lado `side`.
    pub line: u32,
    #[serde(default)]
    pub side: DiffSide,
    pub body: String,
    /// El texto de la línea al escribir la nota.
    #[serde(default)]
    pub line_text: String,
    /// `HEAD` del worktree al escribir la nota.
    pub commit_sha: String,
    /// [`TaskDiff::diff_id`] al escribir la nota.
    pub diff_id: String,
    pub created_at_ms: i64,
    /// Cuándo se mandó al bot; falta mientras está pendiente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at_ms: Option<i64>,
    /// La línea ya no dice lo que decía al escribir la nota (o ya no existe). Lo calcula el
    /// daemon al leerlas; no se guarda.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
}

impl DiffNote {
    pub fn is_pending(&self) -> bool {
        self.sent_at_ms.is_none()
    }
}

/// Resultado de `send_diff_notes`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffNotesSent {
    pub task_id: TaskId,
    /// Bot que las recibe (el programador de la tarea).
    pub bot_id: BotId,
    /// El turno que se le ha lanzado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<MessageId>,
    /// Las notas mandadas, ya con `sent_at_ms`.
    pub notes: Vec<DiffNote>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        let n = DiffNote {
            id: Uuid::nil(),
            task_id: Uuid::nil(),
            path: "src/a.rs".into(),
            line: 3,
            side: DiffSide::New,
            body: "Renombra".into(),
            line_text: "let x = 1;".into(),
            commit_sha: "abc".into(),
            diff_id: "def".into(),
            created_at_ms: 1,
            sent_at_ms: None,
            outdated: false,
        };
        let s = serde_json::to_string(&n).unwrap();
        assert!(s.contains(r#""side":"new""#), "{s}");
        assert!(!s.contains("sent_at_ms") && !s.contains("outdated"), "{s}");
        assert_eq!(serde_json::from_str::<DiffNote>(&s).unwrap(), n);
        assert!(n.is_pending());
        // Sin `side` es el lado nuevo.
        let old: DiffNote = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","task_id":"00000000-0000-0000-0000-000000000000","path":"a","line":1,"body":"x","commit_sha":"a","diff_id":"b","created_at_ms":1}"#,
        )
        .unwrap();
        assert_eq!(old.side, DiffSide::New);
        assert_eq!(DiffSide::parse("old"), Some(DiffSide::Old));
        assert_eq!(DiffSide::parse("izquierda"), None);
        let l = HunkLine {
            kind: HunkLineKind::Del,
            old: Some(4),
            new: None,
            text: "x".into(),
        };
        assert_eq!(
            serde_json::to_string(&l).unwrap(),
            r#"{"kind":"del","old":4,"text":"x"}"#
        );
    }
}
