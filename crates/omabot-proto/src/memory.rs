//! Memoria de cada bot (#152): las entradas de su `MEMORY.md`.
//!
//! El fichero (`<datos>/bots/<id>/MEMORY.md`) es la fuente de verdad y sigue siendo Markdown
//! legible a mano: una entrada por punto, `- [fecha · origen] texto`, y las líneas con
//! sangría continúan la entrada. El daemon lo lee y lo escribe; aquí solo van los tipos que
//! viajan por el socket.

use serde::{Deserialize, Serialize};

use crate::BotId;

/// Caracteres que admite una entrada nueva o editada (después de quitar espacios).
pub const MAX_MEMORY_ENTRY_CHARS: usize = 1000;
/// Caracteres de memoria que entran como mucho en el prompt de sistema. Si hay más, entran
/// las entradas más recientes (las últimas del fichero) y se avisa.
pub const MEMORY_PROMPT_CHARS: usize = 6000;

/// Quién apuntó una entrada.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOrigin {
    /// El propio bot, con `memory_add`.
    Bot,
    /// La persona, desde la app.
    Person,
}

impl MemoryOrigin {
    /// Cómo se escribe en `MEMORY.md`.
    pub fn as_file_str(self) -> &'static str {
        match self {
            MemoryOrigin::Bot => "bot",
            MemoryOrigin::Person => "persona",
        }
    }

    /// Lee el origen tal como se escribe en el fichero (acepta también `person`).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "bot" => Some(MemoryOrigin::Bot),
            "persona" | "person" => Some(MemoryOrigin::Person),
            _ => None,
        }
    }
}

/// Una entrada de la memoria.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEntry {
    /// Identificador corto derivado del contenido: cambia si cambia la entrada, así que una
    /// edición sobre una versión vieja da `not_found` en lugar de pisar otra cosa.
    pub id: String,
    /// Fecha (`AAAA-MM-DD`, UTC) tal como está en el fichero. Falta en lo escrito a mano sin
    /// formato.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MemoryOrigin>,
    pub text: String,
    /// Fijada por la persona (#374): el ordenado de la memoria no la toca.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Caduca al acabar este día (`AAAA-MM-DD`, local): al día siguiente el daemon la pasa al
    /// archivo (`memory/archive/AAAA.md`), sin modelo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// La protege el daemon en el ordenado: la escribió la persona (origen `persona` o a mano),
    /// está fijada o suena a una decisión suya. Solo informativo (lo calcula el daemon).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
}

/// La memoria de un bot tal como está en disco ([`crate::Reply::Memory`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemory {
    pub bot_id: BotId,
    /// En el orden del fichero: de la más antigua a la más reciente.
    pub entries: Vec<MemoryEntry>,
    /// Tamaño del fichero (bytes) y lo que admite.
    pub bytes: u64,
    pub max_bytes: u64,
    /// Cuántas de las últimas entradas caben en el prompt ([`MEMORY_PROMPT_CHARS`]). Si es
    /// menor que `entries.len()`, las anteriores no las ve el bot.
    pub in_prompt: u32,
    pub prompt_limit_chars: u64,
    /// Ruta absoluta del fichero en la máquina del daemon.
    pub path: String,
}

// ─────────────────────── Ordenado de la memoria (#374) ───────────────────────

/// Días entre ordenados por defecto (semanal).
pub const DEFAULT_MEMORY_TIDY_DAYS: u32 = 7;
/// Días entre ordenados, como mucho.
pub const MAX_MEMORY_TIDY_DAYS: u32 = 90;
/// Copias de la memoria que se guardan para deshacer, por bot.
pub const MEMORY_SNAPSHOTS: usize = 10;

/// Configuración del ordenado periódico de la memoria de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryTidyConfig {
    pub enabled: bool,
    /// Días entre pasadas (1–[`MAX_MEMORY_TIDY_DAYS`]).
    pub every_days: u32,
    /// Motor para el ordenado, `motor` o `motor:modelo` (p. ej. `ollama:qwen3`), si se quiere
    /// uno más barato que el del bot. Sin él, el del bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

impl Default for MemoryTidyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            every_days: DEFAULT_MEMORY_TIDY_DAYS,
            engine: None,
        }
    }
}

impl MemoryTidyConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_MEMORY_TIDY_DAYS).contains(&self.every_days) {
            return Err(format!(
                "el ordenado va de cada día a cada {MAX_MEMORY_TIDY_DAYS} días"
            ));
        }
        Ok(())
    }

    /// «cada 7 días» (y el motor, si lo hay).
    pub fn describe(&self) -> String {
        let every = if self.every_days == 1 {
            "cada día".to_owned()
        } else {
            format!("cada {} días", self.every_days)
        };
        match &self.engine {
            Some(e) => format!("{every}, con {e}"),
            None => every,
        }
    }
}

/// Cómo acabó la última pasada del ordenado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTidyOutcome {
    /// La memoria no ha cambiado desde la pasada anterior: no hubo turno.
    Unchanged,
    /// Hubo turno y no había nada que ordenar.
    Clean,
    /// Dejó una propuesta para la persona.
    Proposed,
    /// En marcha.
    Running,
    /// El motor falló o su respuesta no valía.
    Failed,
    /// Su motor no garantiza un turno sin herramientas.
    Unsupported,
    /// No se lanzó: hay una propuesta sin decidir o se agotó un límite de uso.
    Skipped,
}

impl MemoryTidyOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Clean => "clean",
            Self::Proposed => "proposed",
            Self::Running => "running",
            Self::Failed => "failed",
            Self::Unsupported => "unsupported",
            Self::Skipped => "skipped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Unchanged,
            Self::Clean,
            Self::Proposed,
            Self::Running,
            Self::Failed,
            Self::Unsupported,
            Self::Skipped,
        ]
        .into_iter()
        .find(|o| o.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unchanged => "sin cambios desde la anterior (sin turno)",
            Self::Clean => "nada que ordenar",
            Self::Proposed => "propuesta para revisar",
            Self::Running => "en marcha",
            Self::Failed => "falló",
            Self::Unsupported => "su motor no admite un turno sin herramientas",
            Self::Skipped => "no se lanzó",
        }
    }
}

/// Una copia de la memoria guardada antes de un cambio automático, para deshacerlo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySnapshotInfo {
    pub id: String,
    pub created_at_ms: i64,
    /// `ordenado` (propuesta aceptada) o `caducadas` (entradas pasadas al archivo).
    pub reason: String,
    /// Entradas que tenía la memoria antes del cambio.
    pub entries: u32,
}

/// Ordenado de la memoria de un bot: configuración, la última pasada y lo que se puede deshacer.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryTidyInfo {
    pub bot_id: BotId,
    pub config: MemoryTidyConfig,
    /// `false`: la configuración es la de fábrica.
    #[serde(default)]
    pub custom: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<MemoryTidyOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_note: Option<String>,
    /// Cuándo toca la siguiente (si está encendido).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_ms: Option<i64>,
    /// La propuesta sin decidir, si la hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<uuid::Uuid>,
    /// Copias para deshacer, de la más reciente a la más antigua.
    #[serde(default)]
    pub snapshots: Vec<MemorySnapshotInfo>,
}

/// Qué hace un cambio de la propuesta.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryChangeKind {
    /// Varias entradas pasan a ser una (las originales van al archivo).
    Merge,
    /// La entrada sale de la memoria y va al archivo del año.
    Archive,
    /// La entrada caduca en una fecha.
    Until,
    /// Entradas que se contradicen: no cambia nada, lo decide la persona.
    Contradiction,
}

impl MemoryChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "fusionar",
            Self::Archive => "al archivo",
            Self::Until => "caduca",
            Self::Contradiction => "se contradicen",
        }
    }
}

/// Un cambio validado de la propuesta, con lo que hay antes y lo que queda después (el diff).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryChange {
    pub kind: MemoryChangeKind,
    /// Ids de las entradas en la memoria de partida.
    pub ids: Vec<String>,
    /// Las entradas tal como están (una línea de Markdown cada una).
    pub before: Vec<String>,
    /// Cómo queda: la entrada fusionada o con su caducidad. Nada si sale o no cambia.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Texto nuevo (fusión) o fecha (`until`), tal como se aplicará.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Por qué (lo dice el modelo; redactado y recortado).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Propuesta de ordenado de la memoria: va en la tarjeta (`Suggestion::memory`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryTidyDraft {
    /// Huella del `MEMORY.md` del que parte.
    pub base_hash: String,
    pub changes: Vec<MemoryChange>,
    /// Resumen del modelo (redactado y recortado).
    #[serde(default)]
    pub summary: String,
    /// Lo que el daemon descartó de la respuesta del modelo y por qué.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
    /// Motor que la hizo (`claude`, `ollama (qwen3)`…).
    #[serde(default)]
    pub engine: String,
    /// Entradas antes y después de aplicarla.
    pub entries_before: u32,
    pub entries_after: u32,
}
