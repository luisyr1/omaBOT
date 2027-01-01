//! Parte diario (#356): una tarjeta al día con lo que espera a la persona y lo que ha pasado
//! en el equipo, **construida en código, sin modelo**.
//!
//! - A la hora que elige la persona ([`BriefConfig::at`], `08:30` por defecto) el daemon
//!   publica el parte en el canal del Coordinador (el bot principal) como un mensaje de
//!   sistema. Durante el día lo **edita en su sitio** (`message_updated`) cuando cambia algo,
//!   con un mínimo entre ediciones; no crea mensajes nuevos.
//! - Sale de los datos que ya hay: la bandeja «Te necesita», las tareas cerradas, fallidas y
//!   en marcha desde el parte anterior, los PR listos, las rutinas, las sugerencias, las
//!   esperas por el límite de uso de los motores y el tiempo que el equipo se ha mantenido
//!   despierto.
//! - Opcional (apagado por defecto): un turno corto del Coordinador para comentarlo.
//!
//! Ver `docs/nucleo.md`, «Parte diario».

use serde::{Deserialize, Serialize};

use crate::rounds::parse_hhmm;
use crate::{BotId, ChannelId, MessageId, TaskId};

/// Hora del parte por defecto (hora local).
pub const DEFAULT_BRIEF_AT: &str = "08:30";
/// Elementos que se enseñan, como mucho, en cada sección (el total va aparte).
pub const MAX_BRIEF_ITEMS: usize = 8;
/// Partes que devuelve [`crate::Request::ListBriefs`] si no se indica `limit`.
pub const DEFAULT_BRIEF_LIST: u32 = 30;
/// Máximo que se atiende en [`crate::Request::ListBriefs`].
pub const MAX_BRIEF_LIST: u32 = 200;

/// Configuración del parte diario (de la persona; una para todo el daemon).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefConfig {
    pub enabled: bool,
    /// Hora local `HH:MM` a la que se publica.
    pub at: String,
    /// Zona IANA de esa hora. Sin ella, la del sistema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
    /// Tras publicarlo, un turno corto del Coordinador para comentarlo (gasta un turno).
    #[serde(default)]
    pub comment: bool,
}

impl Default for BriefConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            at: DEFAULT_BRIEF_AT.into(),
            tz: None,
            comment: false,
        }
    }
}

impl BriefConfig {
    /// Minuto del día (0–1439) de la hora del parte.
    pub fn minute(&self) -> Result<u32, String> {
        parse_hhmm(&self.at)
    }

    /// Comprueba la hora (la zona la valida el daemon).
    pub fn validate(&self) -> Result<(), String> {
        self.minute().map(|_| ())
    }

    /// «a las 08:30 (Europe/Madrid), sin comentario».
    pub fn describe(&self) -> String {
        let tz = self
            .tz
            .as_deref()
            .map(|t| format!(" ({t})"))
            .unwrap_or_default();
        let comment = if self.comment {
            "con comentario del Coordinador"
        } else {
            "sin comentario (no gasta turnos)"
        };
        format!("a las {}{tz}, {comment}", self.at)
    }
}

/// Un elemento de una sección. Los textos llegan ya redactados y recortados.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefItem {
    pub title: String,
    /// Clave del elemento en la bandeja «Te necesita» (para abrirlo allí), si sale de ella.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
}

impl BriefItem {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            key: None,
            task_id: None,
            bot_id: None,
        }
    }
}

/// Una sección: cuántos hay en total y los primeros [`MAX_BRIEF_ITEMS`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefSection {
    pub total: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<BriefItem>,
}

impl BriefSection {
    /// Sección con todos los elementos de `items` contados y los primeros guardados.
    pub fn of(items: Vec<BriefItem>) -> Self {
        let total = u32::try_from(items.len()).unwrap_or(u32::MAX);
        Self {
            total,
            items: items.into_iter().take(MAX_BRIEF_ITEMS).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }
}

/// Ejecuciones de rutinas desde el parte anterior, por cómo acabaron.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefRoutineRuns {
    /// Con informe publicado.
    #[serde(default)]
    pub ok: u32,
    /// Sin novedades (`NO_REPLY`): no publicaron nada.
    #[serde(default)]
    pub silent: u32,
    #[serde(default)]
    pub failed: u32,
    /// Sin turno: la precomprobación dijo que no, nada cambió, solape o se perdió su hora.
    #[serde(default)]
    pub skipped: u32,
}

impl BriefRoutineRuns {
    pub fn total(&self) -> u32 {
        self.ok + self.silent + self.failed + self.skipped
    }
}

/// Aprobaciones del modo automático (#448), por tipo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomaticApprovals {
    pub rules: u64,
    pub judge: u64,
    /// Órdenes encerradas del modo Autónomo.
    #[serde(default)]
    pub alone: u64,
    /// Lecturas, listados y búsquedas de ficheros.
    #[serde(default)]
    pub reads: u64,
    /// Órdenes de shell.
    #[serde(default)]
    pub commands: u64,
    /// Ediciones y escrituras de ficheros.
    #[serde(default)]
    pub edits: u64,
    /// Aprobadas cuya herramienta no encaja en los tipos anteriores.
    #[serde(default)]
    pub other: u64,
}

/// Lo que cuenta el parte.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefContent {
    /// Te necesita: preguntas, aprobaciones, propuestas, bots en error o bloqueados.
    #[serde(default)]
    pub needs_you: BriefSection,
    /// PR listos para aprobar (tareas `awaiting_merge`).
    #[serde(default)]
    pub ready_prs: BriefSection,
    /// Tareas fusionadas desde el parte anterior.
    #[serde(default)]
    pub done: BriefSection,
    /// Tareas fallidas desde el parte anterior.
    #[serde(default)]
    pub failed: BriefSection,
    /// Tareas en marcha ahora (asignadas, en curso, con PR abierto o en revisión).
    #[serde(default)]
    pub in_progress: BriefSection,
    /// Ejecuciones de rutinas desde el parte anterior.
    #[serde(default)]
    pub routine_runs: BriefRoutineRuns,
    /// Rutinas que fallan seguido o que se han pausado solas por fallos.
    #[serde(default)]
    pub routine_trouble: BriefSection,
    /// Sugerencias de los bots sin decidir.
    #[serde(default)]
    pub suggestions: BriefSection,
    /// Esperas al reinicio del límite de uso de un motor desde el parte anterior.
    #[serde(default)]
    pub usage_waits: BriefSection,
    /// Tiempo que `omabotd` ha mantenido despierto el equipo desde el parte (o desde que
    /// arrancó, si se reinició después). `None`: no se mantiene despierto (`off`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awake_ms: Option<u64>,
    /// Uso de los motores el día anterior (#38), si lo hubo. No cuenta para «todo tranquilo».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_yesterday: Option<crate::UsageTotals>,
    /// Aprobaciones automáticas del día anterior en la zona del parte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approvals_yesterday: Option<AutomaticApprovals>,
}

impl BriefContent {
    /// ¿No hay nada que contar?
    pub fn is_quiet(&self) -> bool {
        self.needs_you.is_empty()
            && self.ready_prs.is_empty()
            && self.done.is_empty()
            && self.failed.is_empty()
            && self.in_progress.is_empty()
            && self.routine_runs.total() == 0
            && self.routine_trouble.is_empty()
            && self.suggestions.is_empty()
            && self.usage_waits.is_empty()
    }
}

/// Un parte publicado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    /// Día (`AAAA-MM-DD`, en la zona del parte) al que corresponde.
    pub day: String,
    /// Bot en cuyo canal se publicó (el principal).
    pub bot_id: BotId,
    pub channel_id: ChannelId,
    /// Mensaje de sistema que lo muestra y que se edita en su sitio.
    pub message_id: MessageId,
    /// Desde cuándo cuenta (el parte anterior o, si no lo hay, un día antes).
    pub since_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub content: BriefContent,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_and_validation() {
        let c = BriefConfig::default();
        assert!(c.enabled && !c.comment);
        assert_eq!(c.minute(), Ok(8 * 60 + 30));
        let bad = BriefConfig {
            at: "25:00".into(),
            ..c.clone()
        };
        assert!(bad.validate().is_err());
        // Sin `comment` en el cable: apagado.
        let parsed: BriefConfig = serde_json::from_str(r#"{"enabled":true,"at":"09:15"}"#).unwrap();
        assert!(!parsed.comment);
        assert_eq!(parsed.minute(), Ok(9 * 60 + 15));
    }

    #[test]
    fn stored_approvals_without_kinds_still_parse() {
        let old: AutomaticApprovals = serde_json::from_str(r#"{"rules":2,"judge":1}"#).unwrap();
        assert_eq!((old.rules, old.judge), (2, 1));
        assert_eq!(
            (old.reads, old.commands, old.edits, old.other),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn sections_count_all_and_keep_the_first() {
        let items: Vec<BriefItem> = (0..12).map(|i| BriefItem::new(format!("t{i}"))).collect();
        let s = BriefSection::of(items);
        assert_eq!(s.total, 12);
        assert_eq!(s.items.len(), MAX_BRIEF_ITEMS);
        assert!(BriefContent::default().is_quiet());
        let content = BriefContent {
            routine_runs: BriefRoutineRuns {
                silent: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(!content.is_quiet());
    }
}
