//! Uso, cuotas y coste (#38): lo puro (ventanas de calendario, agrupar, textos).
//!
//! El apunte de cada turno, los límites y las peticiones están en `hub/usage.rs`.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use omabot_proto::{BotId, UsageGroup, UsageRange, UsageRecord, UsageRow, UsageTotals, fmt_tokens};

/// Ventana de calendario `[inicio, fin)` (ms) de `range` que contiene `now_ms`, en `tz`: hoy
/// desde las 00:00, la semana desde el lunes, el mes desde el día 1.
pub fn window(range: UsageRange, now_ms: i64, tz: &TimeZone) -> (i64, i64) {
    let fallback = {
        let day = 86_400_000;
        let start = now_ms - now_ms.rem_euclid(day);
        (start, start + day)
    };
    let Ok(now) = Timestamp::from_millisecond(now_ms) else {
        return fallback;
    };
    let today = now.to_zoned_datetime(tz.clone()).date();
    let bounds = (|| {
        let (start, end) = match range {
            UsageRange::Day => (today, today.checked_add(1.day())?),
            UsageRange::Week => {
                let offset = i64::from(today.weekday().to_monday_zero_offset());
                let start = today.checked_sub(offset.days())?;
                (start, start.checked_add(7.days())?)
            }
            UsageRange::Month => {
                let start = today.first_of_month();
                (start, start.checked_add(1.month())?)
            }
        };
        let ms = |d: jiff::civil::Date| -> Result<i64, jiff::Error> {
            Ok(d.to_zoned_datetime(tz.clone())?
                .timestamp()
                .as_millisecond())
        };
        Ok::<_, jiff::Error>((ms(start)?, ms(end)?))
    })();
    bounds.unwrap_or(fallback)
}

/// Día local `AAAA-MM-DD` de `ms` en `tz`.
pub fn local_day(ms: i64, tz: &TimeZone) -> String {
    Timestamp::from_millisecond(ms)
        .map(|t| {
            t.to_zoned_datetime(tz.clone())
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// Agrupa los informes por bot, motor o día, de más a menos tokens (a igualdad, por nombre;
/// los días, en orden de calendario). `names`: nombre de cada bot.
pub fn group(
    records: &[UsageRecord],
    by: UsageGroup,
    names: &HashMap<BotId, String>,
    tz: &TimeZone,
) -> (UsageTotals, Vec<UsageRow>) {
    let mut total = UsageTotals::default();
    let mut rows: Vec<UsageRow> = Vec::new();
    for r in records {
        total.add(r);
        let (key, label) = match by {
            UsageGroup::Bot => (
                r.bot_id.to_string(),
                names
                    .get(&r.bot_id)
                    .cloned()
                    .unwrap_or_else(|| "(bot borrado)".into()),
            ),
            UsageGroup::Engine => (r.engine.clone(), r.engine.clone()),
            UsageGroup::Day => {
                let day = local_day(r.ts_ms, tz);
                (day.clone(), day)
            }
        };
        match rows.iter_mut().find(|row| row.key == key) {
            Some(row) => row.totals.add(r),
            None => {
                let mut totals = UsageTotals::default();
                totals.add(r);
                rows.push(UsageRow { key, label, totals });
            }
        }
    }
    if by == UsageGroup::Day {
        rows.sort_by(|a, b| a.key.cmp(&b.key));
    } else {
        rows.sort_by(|a, b| {
            b.totals
                .tokens()
                .cmp(&a.totals.tokens())
                .then_with(|| a.label.cmp(&b.label))
        });
    }
    (total, rows)
}

/// «12 turnos · 1,2 M tokens (900 k de entrada, 300 k de salida) · 0,42 $», para el parte y
/// la CLI. La caché va aparte si la hay.
pub fn summary(t: &UsageTotals) -> String {
    let turns = if t.turns == 1 {
        "1 turno".to_owned()
    } else {
        format!("{} turnos", t.turns)
    };
    let mut s = format!(
        "{turns} · {} tokens ({} de entrada, {} de salida)",
        fmt_tokens(t.tokens()),
        fmt_tokens(t.input_tokens),
        fmt_tokens(t.output_tokens)
    );
    let cache = t.cache_read_tokens + t.cache_write_tokens;
    if cache > 0 {
        s.push_str(&format!(" · {} de caché", fmt_tokens(cache)));
    }
    s.push_str(&format!(" · coste {}", t.cost_text()));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn utc_ms(civil: &str) -> i64 {
        let dt: jiff::civil::DateTime = civil.parse().unwrap();
        dt.to_zoned_datetime(TimeZone::UTC)
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    #[test]
    fn calendar_windows_in_local_time() {
        let madrid = TimeZone::get("Europe/Madrid").unwrap();
        // Jueves 4 de diciembre de 2026, 10:00 en Madrid (09:00 UTC).
        let now = utc_ms("2026-12-04T09:00:00");
        assert_eq!(
            window(UsageRange::Day, now, &madrid),
            (utc_ms("2026-12-03T23:00:00"), utc_ms("2026-12-04T23:00:00"))
        );
        // La semana empieza el lunes 30 de noviembre.
        assert_eq!(
            window(UsageRange::Week, now, &madrid),
            (utc_ms("2026-11-29T23:00:00"), utc_ms("2026-12-06T23:00:00"))
        );
        assert_eq!(
            window(UsageRange::Month, now, &madrid),
            (utc_ms("2026-11-30T23:00:00"), utc_ms("2026-12-31T23:00:00"))
        );
        // Un día con cambio de hora dura 23 h.
        let (s, e) = window(UsageRange::Day, utc_ms("2026-03-29T12:00:00"), &madrid);
        assert_eq!(e - s, 23 * 3_600_000);
        assert_eq!(local_day(now, &madrid), "2026-12-04");
    }

    fn rec(bot: BotId, engine: &str, ts: i64, input: u64, cost: Option<u64>) -> UsageRecord {
        UsageRecord {
            ts_ms: ts,
            bot_id: bot,
            channel_id: None,
            turn_id: None,
            task_id: None,
            engine: engine.into(),
            unverified: false,
            model: None,
            input_tokens: input,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_micros: cost,
            duration_ms: None,
            context_tokens: None,
            context_window: None,
        }
    }

    #[test]
    fn groups_by_bot_engine_and_day() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let names = HashMap::from([(a, "Coordi".to_owned()), (b, "Dev".to_owned())]);
        let d1 = utc_ms("2026-12-01T10:00:00");
        let d2 = utc_ms("2026-12-02T10:00:00");
        let records = [
            rec(a, "claude", d2, 100, Some(1000)),
            rec(b, "codex", d1, 500, None),
            rec(a, "codex", d1, 50, None),
        ];
        let (total, rows) = group(&records, UsageGroup::Engine, &names, &TimeZone::UTC);
        assert_eq!(total.tokens(), 650);
        assert_eq!(rows[0].label, "codex");
        assert_eq!(rows[0].totals.turns, 2);
        assert_eq!(rows[1].totals.cost_micros, Some(1000));
        let (_, rows) = group(&records, UsageGroup::Bot, &names, &TimeZone::UTC);
        assert_eq!(rows[0].label, "Dev");
        assert_eq!(rows[1].key, a.to_string());
        let (_, rows) = group(&records, UsageGroup::Day, &names, &TimeZone::UTC);
        let days: Vec<_> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(days, ["2026-12-01", "2026-12-02"]);
        assert_eq!(
            summary(&total),
            "3 turnos · 650 tokens (650 de entrada, 0 de salida) · coste 0,0010 $ + 2 sin precio"
        );
    }
}
