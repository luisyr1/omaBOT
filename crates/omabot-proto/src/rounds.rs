//! Rondas y sugerencias (#219): bots que miran por su cuenta y proponen, sin actuar.
//!
//! - **Ronda**: cada cierto tiempo, dentro de unas horas activas, el daemon recoge en código
//!   (sin modelo) las señales del equipo que tocan al bot: tareas fallidas o atascadas, PR
//!   esperando, CI en rojo, preguntas sin responder, rutinas que fallan… Si no hay ninguna
//!   nueva desde la ronda anterior, no hay turno. Si la hay, el bot recibe un turno **de solo
//!   lectura** (lo impone el daemon, no el modelo) con esas señales como datos, y puede callar
//!   (`NO_REPLY`), dejar un mensaje breve en su canal o proponer tarjetas.
//! - **Sugerencia**: una tarjeta que un bot propone (`suggestion_propose`) y la persona acepta
//!   o descarta con un clic: una tarea, un empujón a un bot atascado o un seguimiento de algo
//!   pendiente. Las rutinas se proponen con `routine_propose` (ver [`crate::routines`]).
//!
//! Ver `docs/nucleo.md`, «Rondas y sugerencias».

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{BotId, MemoryTidyDraft, SkillDraft, TaskId};

pub type SuggestionId = Uuid;

/// Instrucciones de la persona para las rondas de un bot: `<datos>/bots/<id>/RONDA.md`. Qué
/// vigilar además de las señales de omaBOT. Vacío: solo las señales.
pub const BOT_FILE_ROUND: &str = "RONDA.md";
/// Tamaño máximo de `RONDA.md`.
pub const MAX_ROUND_FILE_BYTES: usize = 4 * 1024;

/// Intervalo por defecto entre rondas, en minutos.
pub const DEFAULT_ROUND_INTERVAL_MIN: u32 = 60;
/// Intervalo mínimo entre rondas (minutos): cada ronda con novedades gasta un turno.
pub const MIN_ROUND_INTERVAL_MIN: u32 = 15;
/// Intervalo máximo entre rondas (minutos): un día.
pub const MAX_ROUND_INTERVAL_MIN: u32 = 24 * 60;
/// Horas activas por defecto (hora local).
pub const DEFAULT_ROUND_FROM: &str = "09:00";
pub const DEFAULT_ROUND_TO: &str = "21:00";

/// Una propuesta igual del mismo bot no se repite en este tiempo, la haya decidido o no la
/// persona.
pub const SUGGESTION_DEDUPE_MS: i64 = 24 * 3600 * 1000;
/// Una propuesta descartada no se vuelve a ofrecer en este tiempo (días).
pub const SUGGESTION_REJECT_COOLDOWN_DAYS: i64 = 7;
/// Una sugerencia sin decidir caduca a los siete días.
pub const SUGGESTION_EXPIRY_MS: i64 = 7 * 24 * 3600 * 1000;
/// Sugerencias pendientes que puede tener un bot a la vez.
pub const MAX_PENDING_SUGGESTIONS: usize = 5;
pub const MAX_SUGGESTION_TITLE_CHARS: usize = 120;
pub const MAX_SUGGESTION_DETAIL_CHARS: usize = 1000;

/// Configuración de las rondas de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundConfig {
    pub enabled: bool,
    /// Minutos entre rondas ([`MIN_ROUND_INTERVAL_MIN`]–[`MAX_ROUND_INTERVAL_MIN`]).
    pub interval_min: u32,
    /// Horas activas, `HH:MM` local. Si `active_from` es posterior a `active_to`, la franja
    /// cruza la medianoche; si son iguales, todo el día.
    pub active_from: String,
    pub active_to: String,
    /// Zona IANA de las horas activas. Sin ella, la del sistema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
}

impl RoundConfig {
    /// Lo de fábrica: encendida para el bot principal (el Coordinador), apagada para el resto.
    pub fn defaults_for(front: bool) -> Self {
        Self {
            enabled: front,
            interval_min: DEFAULT_ROUND_INTERVAL_MIN,
            active_from: DEFAULT_ROUND_FROM.into(),
            active_to: DEFAULT_ROUND_TO.into(),
            tz: None,
        }
    }

    /// Franja activa en minutos desde medianoche (`desde`, `hasta`).
    pub fn window(&self) -> Result<(u32, u32), String> {
        Ok((parse_hhmm(&self.active_from)?, parse_hhmm(&self.active_to)?))
    }

    /// Comprueba intervalo y horas (la zona la valida el daemon).
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_ROUND_INTERVAL_MIN..=MAX_ROUND_INTERVAL_MIN).contains(&self.interval_min) {
            return Err(format!(
                "el intervalo de la ronda va de {MIN_ROUND_INTERVAL_MIN} a \
                 {MAX_ROUND_INTERVAL_MIN} minutos"
            ));
        }
        self.window().map(|_| ())
    }

    /// ¿Cae `minute` (minutos desde medianoche, hora local) en la franja activa?
    pub fn active_at(&self, minute: u32) -> bool {
        let Ok((from, to)) = self.window() else {
            return false;
        };
        match from.cmp(&to) {
            std::cmp::Ordering::Equal => true,
            std::cmp::Ordering::Less => (from..to).contains(&minute),
            std::cmp::Ordering::Greater => minute >= from || minute < to,
        }
    }

    /// «cada 60 min, de 09:00 a 21:00».
    pub fn describe(&self) -> String {
        let hours = if self.active_from == self.active_to {
            "a cualquier hora".to_owned()
        } else {
            format!("de {} a {}", self.active_from, self.active_to)
        };
        let tz = self
            .tz
            .as_deref()
            .map(|t| format!(" ({t})"))
            .unwrap_or_default();
        format!("cada {} min, {hours}{tz}", self.interval_min)
    }
}

/// `HH:MM` → minutos desde medianoche.
pub fn parse_hhmm(s: &str) -> Result<u32, String> {
    let bad = || format!("hora «{s}» inválida: usa HH:MM (de 00:00 a 23:59)");
    let (h, m) = s.trim().split_once(':').ok_or_else(bad)?;
    let h: u32 = h.parse().map_err(|_| bad())?;
    let m: u32 = m.parse().map_err(|_| bad())?;
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok(h * 60 + m)
}

/// Cómo acabó la última ronda de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundOutcome {
    /// Sin señales nuevas: no hubo turno.
    Quiet,
    /// Hubo turno y el bot no tenía nada útil que decir (`NO_REPLY`): no se publicó nada.
    Silent,
    /// El bot dejó un mensaje en su canal (y quizá tarjetas).
    Posted,
    /// En marcha.
    Running,
    /// El bot estaba ocupado o la persona le estaba hablando: se reintenta más tarde.
    Busy,
    /// El turno falló.
    Failed,
    /// Su motor no puede garantizar un turno de solo lectura: la ronda no corre.
    Unsupported,
}

impl RoundOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            RoundOutcome::Quiet => "quiet",
            RoundOutcome::Silent => "silent",
            RoundOutcome::Posted => "posted",
            RoundOutcome::Running => "running",
            RoundOutcome::Busy => "busy",
            RoundOutcome::Failed => "failed",
            RoundOutcome::Unsupported => "unsupported",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            RoundOutcome::Quiet,
            RoundOutcome::Silent,
            RoundOutcome::Posted,
            RoundOutcome::Running,
            RoundOutcome::Busy,
            RoundOutcome::Failed,
            RoundOutcome::Unsupported,
        ]
        .into_iter()
        .find(|o| o.as_str() == s)
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            RoundOutcome::Quiet => "sin novedades (sin turno)",
            RoundOutcome::Silent => "nada que contar",
            RoundOutcome::Posted => "dejó un mensaje",
            RoundOutcome::Running => "en marcha",
            RoundOutcome::Busy => "ocupado; se reintenta",
            RoundOutcome::Failed => "falló",
            RoundOutcome::Unsupported => "su motor no admite solo lectura",
        }
    }
}

/// Rondas de un bot: configuración, `RONDA.md` y cómo fue la última.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundInfo {
    pub bot_id: BotId,
    pub config: RoundConfig,
    /// `false`: la configuración es la de fábrica (nadie la ha cambiado).
    #[serde(default)]
    pub custom: bool,
    /// Contenido de `RONDA.md` (vacío si no existe).
    #[serde(default)]
    pub watch: String,
    /// Ruta de `RONDA.md` en la máquina del daemon, para abrirlo con un editor.
    #[serde(default)]
    pub watch_path: String,
    /// Versión de `watch` ([`crate::content_version`]): la que se devuelve en
    /// `set_round.watch_base` para no pisar un cambio hecho entre medias (#412).
    #[serde(default)]
    pub watch_version: String,
    /// Última vez que se miraron las señales.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check_ms: Option<i64>,
    /// Última vez que hubo turno.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<RoundOutcome>,
    /// Detalle de la última (señales nuevas, motivo del fallo…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_note: Option<String>,
}

/// Qué propone una sugerencia.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    /// Crear una tarea en el tablero (asignada a `target_bot_id` si lo hay).
    Task,
    /// Dar un empujón a un bot (`target_bot_id`): un aviso con lo que dice la tarjeta.
    Nudge,
    /// Que el bot que la propone haga un seguimiento de algo pendiente.
    FollowUp,
    /// Guardar en la biblioteca una skill que propone el bot (`skill_propose`, #190) y
    /// activársela. La skill va en [`Suggestion::skill`].
    Skill,
    /// Ordenar la memoria del bot (#374): la propuesta del daemon va en [`Suggestion::memory`].
    Memory,
}

impl SuggestionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SuggestionKind::Task => "task",
            SuggestionKind::Nudge => "nudge",
            SuggestionKind::FollowUp => "follow_up",
            SuggestionKind::Skill => "skill",
            SuggestionKind::Memory => "memory",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            SuggestionKind::Task,
            SuggestionKind::Nudge,
            SuggestionKind::FollowUp,
            SuggestionKind::Skill,
            SuggestionKind::Memory,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            SuggestionKind::Task => "tarea",
            SuggestionKind::Nudge => "empujón",
            SuggestionKind::FollowUp => "seguimiento",
            SuggestionKind::Skill => "skill",
            SuggestionKind::Memory => "memoria",
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionState {
    Pending,
    Accepted,
    Rejected,
    /// Nadie la decidió en [`SUGGESTION_EXPIRY_MS`].
    Expired,
}

impl SuggestionState {
    pub fn as_str(self) -> &'static str {
        match self {
            SuggestionState::Pending => "pending",
            SuggestionState::Accepted => "accepted",
            SuggestionState::Rejected => "rejected",
            SuggestionState::Expired => "expired",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            SuggestionState::Pending,
            SuggestionState::Accepted,
            SuggestionState::Rejected,
            SuggestionState::Expired,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

/// Tarjeta que propone un bot y decide la persona.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub id: SuggestionId,
    /// Bot que la propone.
    pub bot_id: BotId,
    pub kind: SuggestionKind,
    /// Una línea ([`MAX_SUGGESTION_TITLE_CHARS`]).
    pub title: String,
    /// Qué y por qué ([`MAX_SUGGESTION_DETAIL_CHARS`]).
    #[serde(default)]
    pub detail: String,
    /// Bot al que va (la tarea o el empujón).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_bot_id: Option<BotId>,
    /// Tarea de la que habla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Un empujón que, al aceptarlo la persona, retoma esta tarea fallida (#476).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume_task: bool,
    pub state: SuggestionState,
    /// La propuso en una ronda.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_round: bool,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
    /// Qué pasó al aceptarla (la tarea creada, el aviso…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// La skill que propone (solo `kind = skill`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillDraft>,
    /// El ordenado de la memoria que propone (solo `kind = memory`, #374).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Box<MemoryTidyDraft>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_hours_plain_overnight_and_all_day() {
        let mut c = RoundConfig::defaults_for(true);
        assert!(c.enabled);
        assert!(!RoundConfig::defaults_for(false).enabled);
        assert!(c.validate().is_ok());
        assert!(!c.active_at(8 * 60 + 59));
        assert!(c.active_at(9 * 60));
        assert!(c.active_at(20 * 60 + 59));
        assert!(!c.active_at(21 * 60));
        c.active_from = "22:00".into();
        c.active_to = "06:30".into();
        assert!(c.active_at(23 * 60));
        assert!(c.active_at(6 * 60));
        assert!(!c.active_at(12 * 60));
        c.active_to = "22:00".into();
        assert!(c.active_at(0) && c.active_at(12 * 60));
        assert_eq!(c.describe(), "cada 60 min, a cualquier hora");
    }

    #[test]
    fn validation() {
        let mut c = RoundConfig::defaults_for(false);
        c.interval_min = 5;
        assert!(c.validate().is_err());
        c.interval_min = 30;
        c.active_from = "25:00".into();
        assert!(c.validate().is_err());
        c.active_from = "9".into();
        assert!(c.validate().is_err());
        assert_eq!(parse_hhmm("07:05"), Ok(425));
    }

    #[test]
    fn watch_version_and_base_on_the_wire() {
        // Estable: el mismo texto da siempre la misma versión, aquí y en la app.
        assert_eq!(crate::content_version(""), "cbf29ce484222325");
        assert_eq!(crate::content_version("a"), "af63dc4c8601ec8c");
        assert_ne!(
            crate::content_version("Vigila la CI"),
            crate::content_version("Vigila la CI ")
        );
        let req: crate::Request = serde_json::from_str(&format!(
            r#"{{"type":"set_round","bot_id":"{}","config":{{"enabled":true,"interval_min":60,"active_from":"09:00","active_to":"21:00"}},"watch":"x","watch_base":"abc"}}"#,
            uuid::Uuid::nil()
        ))
        .unwrap();
        let crate::Request::SetRound { watch_base, .. } = req else {
            panic!("{req:?}")
        };
        assert_eq!(watch_base.as_deref(), Some("abc"));
        // Una respuesta de un omabotd anterior, sin versión, se sigue leyendo.
        let info: RoundInfo = serde_json::from_str(&format!(
            r#"{{"bot_id":"{}","config":{{"enabled":false,"interval_min":60,"active_from":"09:00","active_to":"21:00"}}}}"#,
            uuid::Uuid::nil()
        ))
        .unwrap();
        assert!(info.watch_version.is_empty());
    }

    #[test]
    fn wire_names() {
        for o in [
            RoundOutcome::Quiet,
            RoundOutcome::Silent,
            RoundOutcome::Busy,
        ] {
            let j = serde_json::to_string(&o).unwrap();
            assert_eq!(j, format!("\"{}\"", o.as_str()));
            assert_eq!(RoundOutcome::parse(o.as_str()), Some(o));
        }
        assert_eq!(
            serde_json::to_string(&SuggestionKind::FollowUp).unwrap(),
            "\"follow_up\""
        );
        assert_eq!(SuggestionKind::parse("nudge"), Some(SuggestionKind::Nudge));
        assert_eq!(
            SuggestionState::parse("expired"),
            Some(SuggestionState::Expired)
        );
    }
}
