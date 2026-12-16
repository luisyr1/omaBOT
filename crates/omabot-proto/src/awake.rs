//! Mantener despierto el equipo mientras los bots trabajan (#386).

use serde::{Deserialize, Serialize};

use crate::BotId;

/// Qué impide `omabotd` mientras hay trabajo en marcha (`OMABOT_KEEP_AWAKE`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KeepAwakeMode {
    /// `auto`: impide la suspensión y que cerrar la tapa suspenda.
    #[default]
    Auto,
    /// `sleep`: impide la suspensión, pero cerrar la tapa sigue suspendiendo.
    Sleep,
    /// `off`: no impide nada.
    Off,
}

impl KeepAwakeMode {
    /// Lee el valor de `OMABOT_KEEP_AWAKE` (vacío: `auto`).
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" | "on" | "" => Some(Self::Auto),
            "sleep" | "sin-tapa" => Some(Self::Sleep),
            "off" | "no" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Sleep => "sleep",
            Self::Off => "off",
        }
    }
}

/// Cuánto trabajo mantiene despierto el equipo ahora mismo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AwakeWork {
    /// Turnos de bots en marcha.
    #[serde(default)]
    pub turns: u32,
    /// Rondas de controles del programador (`scripts/check.sh`) en marcha.
    #[serde(default)]
    pub checks: u32,
    /// Ejecuciones de rutinas en marcha.
    #[serde(default)]
    pub routines: u32,
    /// Rutinas que vencen dentro de poco (unos minutos).
    #[serde(default)]
    pub routines_soon: u32,
    /// Sesiones que la persona tiene en la terminal.
    #[serde(default)]
    pub terminals: u32,
}

impl AwakeWork {
    pub fn total(&self) -> u32 {
        self.turns + self.checks + self.routines + self.routines_soon + self.terminals
    }

    /// «2 turnos, 1 rutina»; vacío si no hay nada.
    pub fn summary(&self) -> String {
        let parts = [
            (self.turns, "turno", "turnos"),
            (self.checks, "control", "controles"),
            (self.routines, "rutina", "rutinas"),
            (
                self.routines_soon,
                "rutina a punto de vencer",
                "rutinas a punto de vencer",
            ),
            (
                self.terminals,
                "sesión en la terminal",
                "sesiones en la terminal",
            ),
        ];
        parts
            .iter()
            .filter(|(n, _, _)| *n > 0)
            .map(|(n, one, many)| format!("{n} {}", if *n == 1 { one } else { many }))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Clase de trabajo que mantiene despierto el equipo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwakeKind {
    /// Un turno de un bot.
    Turn,
    /// Los controles del programador (`scripts/check.sh`) tras un turno.
    Check,
    /// Una ejecución de una rutina.
    Routine,
    /// Una rutina que vence dentro de poco.
    RoutineSoon,
    /// Una sesión pasada a la terminal.
    Terminal,
}

impl AwakeKind {
    /// Para mostrarlo: «turno», «controles»…
    pub fn label(self) -> &'static str {
        match self {
            Self::Turn => "turno",
            Self::Check => "controles",
            Self::Routine => "rutina",
            Self::RoutineSoon => "rutina a punto de vencer",
            Self::Terminal => "sesión en la terminal",
        }
    }
}

/// Un trabajo concreto que mantiene despierto el equipo, para decir por qué (#412).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwakeHolder {
    pub kind: AwakeKind,
    /// El bot que trabaja, si es de uno.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Detalle: el nombre de la rutina…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Estado del inhibidor de suspensión, en `status` y en el evento `keep_awake_changed`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct KeepAwakeStatus {
    pub mode: KeepAwakeMode,
    /// Si `omabotd` tiene tomado ahora el inhibidor de logind.
    pub holding: bool,
    /// El trabajo en marcha que lo justifica.
    #[serde(default)]
    pub work: AwakeWork,
    /// Si no hay trabajo pero aún lo tiene: cuánto falta para soltarlo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_in_ms: Option<u64>,
    /// Por qué no se puede mantener despierto (falta `systemd-inhibit`, poca batería…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Tiempo total con el inhibidor tomado desde que arrancó `omabotd` (ms).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub held_ms: u64,
    /// Qué trabajos lo justifican ahora, uno por uno (#412), en el orden en que empezaron.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<AwakeHolder>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

impl KeepAwakeStatus {
    /// Línea para `omabot status`.
    pub fn line(&self) -> String {
        if self.mode == KeepAwakeMode::Off {
            return "mantener despierto: desactivado (OMABOT_KEEP_AWAKE=off)".into();
        }
        let work = self.work.summary();
        let mut out = match (self.holding, work.is_empty()) {
            (true, false) => format!("manteniendo despierto: {work}"),
            (true, true) => match self.release_in_ms {
                Some(ms) => format!(
                    "manteniendo despierto: sin trabajo, se suelta en {} s",
                    ms.div_ceil(1000)
                ),
                None => "manteniendo despierto".into(),
            },
            (false, false) => format!("sin mantener despierto, aunque hay trabajo: {work}"),
            (false, true) => "sin mantener despierto: no hay trabajo".into(),
        };
        if let Some(p) = &self.problem {
            out.push_str(&format!(" ({p})"));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holders_travel_and_old_status_still_reads() {
        let st = KeepAwakeStatus {
            holding: true,
            holders: vec![AwakeHolder {
                kind: AwakeKind::RoutineSoon,
                bot_id: None,
                detail: Some("Parte diario".into()),
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&st).unwrap();
        assert!(json.contains(r#""kind":"routine_soon""#), "{json}");
        assert_eq!(serde_json::from_str::<KeepAwakeStatus>(&json).unwrap(), st);
        let old: KeepAwakeStatus =
            serde_json::from_str(r#"{"mode":"auto","holding":false}"#).unwrap();
        assert!(old.holders.is_empty());
        assert_eq!(AwakeKind::Check.label(), "controles");
    }

    #[test]
    fn modes_parse() {
        assert_eq!(KeepAwakeMode::parse(""), Some(KeepAwakeMode::Auto));
        assert_eq!(KeepAwakeMode::parse(" OFF "), Some(KeepAwakeMode::Off));
        assert_eq!(KeepAwakeMode::parse("sleep"), Some(KeepAwakeMode::Sleep));
        assert_eq!(KeepAwakeMode::parse("siempre"), None);
    }

    #[test]
    fn summary_and_line_read_well() {
        let work = AwakeWork {
            turns: 2,
            routines: 1,
            ..Default::default()
        };
        assert_eq!(work.summary(), "2 turnos, 1 rutina");
        let st = KeepAwakeStatus {
            holding: true,
            work,
            ..Default::default()
        };
        assert_eq!(st.line(), "manteniendo despierto: 2 turnos, 1 rutina");
        let idle = KeepAwakeStatus {
            holding: true,
            release_in_ms: Some(12_300),
            ..Default::default()
        };
        assert_eq!(
            idle.line(),
            "manteniendo despierto: sin trabajo, se suelta en 13 s"
        );
    }
}
