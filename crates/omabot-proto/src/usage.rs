//! Uso, cuotas y coste (#38).
//!
//! Cada vez que un motor informa del uso de un turno (tokens de entrada, salida y caché, coste
//! si lo da, contexto ocupado), el daemon apunta un [`UsageRecord`]. Con eso:
//!
//! - [`crate::Request::Usage`] suma el uso de hoy, de esta semana o de este mes (ventanas de
//!   calendario en la hora local), agrupado por bot, por motor o por día.
//! - [`UsageBudget`]: límites que pone la persona por motor o por bot (tokens o dólares en una
//!   ventana). Al pasar del 80 % se avisa; al llegar al 100 % el bot no empieza turnos nuevos
//!   en ese motor hasta que la ventana se reinicia (o sigue en su motor de respaldo).
//! - La **marca de ritmo** ([`pace`]): cuánto de la ventana ha pasado frente a cuánto del
//!   límite se ha gastado. Si el gasto va por delante del tiempo, al ritmo actual se acabará
//!   antes del reinicio.
//!
//! omaBOT **nunca inventa precios**: el coste es el que informa el motor (hoy, Claude Code con
//! `total_cost_usd`); si no lo da, es desconocido (`None`) y se muestra «—», que no es gratis.

use serde::{Deserialize, Serialize};

use crate::{BotId, ChannelId, MessageId, TaskId, TurnOrigin};

/// Ventana de tiempo de un informe o de un límite, en la hora local del daemon.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageRange {
    /// Hoy, desde las 00:00.
    #[default]
    Day,
    /// Esta semana, desde el lunes a las 00:00.
    Week,
    /// Este mes, desde el día 1 a las 00:00.
    Month,
}

impl UsageRange {
    pub fn label(self) -> &'static str {
        match self {
            UsageRange::Day => "hoy",
            UsageRange::Week => "esta semana",
            UsageRange::Month => "este mes",
        }
    }

    /// «diario», «semanal», «mensual».
    pub fn adjective(self) -> &'static str {
        match self {
            UsageRange::Day => "diario",
            UsageRange::Week => "semanal",
            UsageRange::Month => "mensual",
        }
    }
}

/// Cómo se agrupan las filas de un informe.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageGroup {
    Bot,
    #[default]
    Engine,
    Day,
}

/// Uso apuntado de una llamada a un motor: normalmente un turno (un turno dirigido, #357,
/// puede dejar más de uno). Lo informa el motor; lo que no informa va a cero o a `None`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub ts_ms: i64,
    pub bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    /// Respuesta del turno (el id del mensaje del bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Motor que corrió el turno (`claude`, `codex`, `ollama`…): el de respaldo si fue él.
    pub engine: String,
    /// El alcance de alguno de los contadores no está confirmado.
    #[serde(default)]
    pub unverified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Entrada sin la leída de la caché.
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Millonésimas de dólar, solo si el motor lo informa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// Desde que empezó el turno hasta este informe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Tokens que ocupa la conversación en el contexto del modelo, si el motor lo dice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Ventana de contexto del modelo, si el motor la dice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

/// Suma de uso.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTotals {
    /// Informes de uso sumados (turnos, salvo los dirigidos, que pueden dejar varios).
    #[serde(default)]
    pub turns: u32,
    /// Informes incluidos cuyos contadores no son fiables.
    #[serde(default)]
    pub unverified_turns: u32,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Coste de los turnos con precio conocido. `None` si ninguno lo tenía.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// Turnos sin coste conocido: el total de `cost_micros` no los incluye.
    #[serde(default)]
    pub unpriced: u32,
    #[serde(default)]
    pub duration_ms: u64,
}

impl UsageTotals {
    /// Suma un informe.
    pub fn add(&mut self, r: &UsageRecord) {
        self.turns += 1;
        self.unverified_turns += u32::from(r.unverified);
        self.input_tokens += r.input_tokens;
        self.output_tokens += r.output_tokens;
        self.cache_read_tokens += r.cache_read_tokens;
        self.cache_write_tokens += r.cache_write_tokens;
        match r.cost_micros {
            Some(c) => self.cost_micros = Some(self.cost_micros.unwrap_or(0) + c),
            None => self.unpriced += 1,
        }
        self.duration_ms += r.duration_ms.unwrap_or(0);
    }

    /// Suma otro total.
    pub fn merge(&mut self, o: &UsageTotals) {
        self.turns += o.turns;
        self.unverified_turns += o.unverified_turns;
        self.input_tokens += o.input_tokens;
        self.output_tokens += o.output_tokens;
        self.cache_read_tokens += o.cache_read_tokens;
        self.cache_write_tokens += o.cache_write_tokens;
        if let Some(c) = o.cost_micros {
            self.cost_micros = Some(self.cost_micros.unwrap_or(0) + c);
        }
        self.unpriced += o.unpriced;
        self.duration_ms += o.duration_ms;
    }

    /// Tokens que cuentan para un límite: entrada (sin caché) y salida. La caché se informa
    /// aparte: sus lecturas son muchas y baratas y lo taparían todo.
    pub fn tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    /// «0,42 $», «0,42 $ + 3 sin precio» o «—» si no hay ningún precio conocido.
    pub fn cost_text(&self) -> String {
        match (self.cost_micros, self.unpriced) {
            (None, _) => "—".into(),
            (Some(c), 0) => fmt_usd(c),
            (Some(c), n) => format!("{} + {n} sin precio", fmt_usd(c)),
        }
    }
}

/// Una fila de un informe: un bot, un motor o un día.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    /// Id del bot, nombre del motor o día `AAAA-MM-DD`.
    pub key: String,
    /// Lo que se enseña: el nombre del bot, el motor o el día.
    pub label: String,
    pub totals: UsageTotals,
}

/// Límite de uso que pone la persona (#38): de un motor **o** de un bot, en una ventana.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBudget {
    /// Motor (`claude`, `codex`…), si el límite es de un motor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Bot, si el límite es de un bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub window: UsageRange,
    /// Tokens de entrada y salida (sin caché, ver [`UsageTotals::tokens`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Dólares (en millonésimas) del coste informado por el motor. Los turnos sin precio no
    /// cuentan: para un motor sin precios, limita por tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_micros: Option<u64>,
}

/// Límites que se guardan como mucho.
pub const MAX_USAGE_BUDGETS: usize = 64;
/// A partir de qué fracción de un límite se avisa.
pub const BUDGET_WARN: f64 = 0.8;

impl UsageBudget {
    pub fn validate(&self) -> Result<(), String> {
        match (&self.engine, &self.bot_id) {
            (Some(e), None) if !e.trim().is_empty() => {}
            (None, Some(_)) => {}
            _ => return Err("un límite es de un motor o de un bot (uno de los dos)".into()),
        }
        if self.max_tokens.is_none() && self.max_cost_micros.is_none() {
            return Err("un límite necesita tokens o dólares".into());
        }
        if self.max_tokens == Some(0) || self.max_cost_micros == Some(0) {
            return Err("un límite no puede ser cero".into());
        }
        Ok(())
    }

    /// ¿Es el mismo límite (mismo motor o bot y misma ventana)?
    pub fn same_target(&self, o: &UsageBudget) -> bool {
        self.engine == o.engine && self.bot_id == o.bot_id && self.window == o.window
    }

    /// Fracción gastada (la mayor de tokens y dólares): 1.0 = agotado.
    pub fn used_fraction(&self, used: &UsageTotals) -> f64 {
        let tokens = self
            .max_tokens
            .map(|m| used.tokens() as f64 / m as f64)
            .unwrap_or(0.0);
        let cost = self
            .max_cost_micros
            .map(|m| used.cost_micros.unwrap_or(0) as f64 / m as f64)
            .unwrap_or(0.0);
        tokens.max(cost)
    }

    /// «200 k tokens y 5,00 $ al día».
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(t) = self.max_tokens {
            parts.push(format!("{} tokens", fmt_tokens(t)));
        }
        if let Some(c) = self.max_cost_micros {
            parts.push(fmt_usd(c));
        }
        let per = match self.window {
            UsageRange::Day => "al día",
            UsageRange::Week => "a la semana",
            UsageRange::Month => "al mes",
        };
        format!("{} {per}", parts.join(" y "))
    }
}

/// Estado de un límite en su ventana actual.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetStatus {
    pub budget: UsageBudget,
    /// El motor o el nombre del bot.
    pub label: String,
    pub window_start_ms: i64,
    /// Cuándo se reinicia.
    pub window_end_ms: i64,
    pub used: UsageTotals,
    /// Fracción gastada ([`UsageBudget::used_fraction`]).
    pub used_fraction: f64,
    /// Fracción de la ventana que ya ha pasado ([`pace`]).
    pub elapsed_fraction: f64,
}

/// Un motor que ha agotado el límite de uso de su suscripción (#39) y cuándo se reinicia, si
/// se sabe. Lo sabe el daemon por el último aviso del motor desde que arrancó.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineLimit {
    pub engine: String,
    /// Cuándo avisó.
    pub at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
}

/// Respuesta de [`crate::Request::Usage`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    pub range: UsageRange,
    pub group_by: UsageGroup,
    pub since_ms: i64,
    /// Fin de la ventana (cuándo empieza la siguiente).
    pub until_ms: i64,
    pub total: UsageTotals,
    /// Ordenadas de más a menos tokens.
    pub rows: Vec<UsageRow>,
    /// Los límites de la persona, con lo gastado en su ventana actual.
    #[serde(default)]
    pub budgets: Vec<BudgetStatus>,
    /// Motores que han avisado de su límite de uso y aún no se han reiniciado.
    #[serde(default)]
    pub limits: Vec<EngineLimit>,
    /// Quién puso en marcha los turnos con uso informado, por bot (#1649). Solo al agrupar por
    /// bot; sale de la línea de tiempo, así que no cuenta los que ya haya podado.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<TurnsByOrigin>,
}

/// Turnos de un bot en la ventana de un informe, por quién los puso en marcha.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnsByOrigin {
    pub bot_id: BotId,
    pub origin: TurnOrigin,
    pub turns: u32,
}

/// Fracción (0–1) de la ventana `[start, end)` que ha pasado en `now`.
pub fn pace(start_ms: i64, end_ms: i64, now_ms: i64) -> f64 {
    if end_ms <= start_ms {
        return 1.0;
    }
    ((now_ms - start_ms) as f64 / (end_ms - start_ms) as f64).clamp(0.0, 1.0)
}

/// «830», «12 k», «1,2 M».
pub fn fmt_tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => decimal(n as f64 / 1_000.0, "k"),
        _ => decimal(n as f64 / 1_000_000.0, "M"),
    }
}

fn decimal(v: f64, unit: &str) -> String {
    let s = if v < 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    };
    let s = s.strip_suffix(".0").unwrap_or(&s).replace('.', ",");
    format!("{s} {unit}")
}

/// «0,42 $» (millonésimas a dólares, con coma decimal).
pub fn fmt_usd(micros: u64) -> String {
    let usd = micros as f64 / 1_000_000.0;
    let s = if usd > 0.0 && usd < 0.01 {
        format!("{usd:.4}")
    } else {
        format!("{usd:.2}")
    };
    format!("{} $", s.replace('.', ","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(input: u64, output: u64, cost: Option<u64>) -> UsageRecord {
        UsageRecord {
            ts_ms: 0,
            bot_id: uuid::Uuid::nil(),
            channel_id: None,
            turn_id: None,
            task_id: None,
            engine: "fake".into(),
            unverified: false,
            model: None,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_micros: cost,
            duration_ms: Some(10),
            context_tokens: None,
            context_window: None,
        }
    }

    #[test]
    fn totals_never_invent_a_price() {
        let mut t = UsageTotals::default();
        t.add(&rec(10, 5, None));
        assert_eq!(t.cost_micros, None);
        assert_eq!(t.cost_text(), "—");
        t.add(&rec(100, 50, Some(420_000)));
        assert_eq!(t.tokens(), 165);
        assert_eq!(t.cost_text(), "0,42 $ + 1 sin precio");
        let mut all = UsageTotals::default();
        all.merge(&t);
        all.merge(&t);
        assert_eq!(
            (all.turns, all.cost_micros, all.unpriced),
            (4, Some(840_000), 2)
        );
    }

    #[test]
    fn budgets_validate_and_measure_the_largest_fraction() {
        let mut b = UsageBudget {
            engine: Some("claude".into()),
            bot_id: None,
            window: UsageRange::Day,
            max_tokens: Some(1000),
            max_cost_micros: Some(1_000_000),
        };
        assert!(b.validate().is_ok());
        assert_eq!(b.describe(), "1 k tokens y 1,00 $ al día");
        let mut used = UsageTotals::default();
        used.add(&rec(400, 100, Some(900_000)));
        assert!((b.used_fraction(&used) - 0.9).abs() < 1e-9);
        b.bot_id = Some(uuid::Uuid::nil());
        assert!(b.validate().is_err());
        b.engine = None;
        b.max_tokens = None;
        b.max_cost_micros = None;
        assert!(b.validate().is_err());
    }

    #[test]
    fn formats_and_pace() {
        assert_eq!(fmt_tokens(830), "830");
        assert_eq!(fmt_tokens(12_400), "12 k");
        assert_eq!(fmt_tokens(1_250_000), "1,2 M");
        assert_eq!(fmt_tokens(3_000), "3 k");
        assert_eq!(fmt_usd(1_234_567), "1,23 $");
        assert_eq!(fmt_usd(1_234), "0,0012 $");
        assert_eq!(pace(0, 100, 25), 0.25);
        assert_eq!(pace(0, 100, 500), 1.0);
        assert_eq!(pace(0, 0, 5), 1.0);
        // En el cable.
        let r: UsageRange = serde_json::from_str("\"week\"").unwrap();
        assert_eq!(r, UsageRange::Week);
        let g: UsageGroup = serde_json::from_str("\"bot\"").unwrap();
        assert_eq!(g, UsageGroup::Bot);
    }
}
