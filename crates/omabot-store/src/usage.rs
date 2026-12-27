//! Uso de los motores (#38): un informe por turno, sumas y el último de un bot.

use omabot_proto::{BotId, ChannelId, TurnOrigin, TurnsByOrigin, UsageRecord, UsageTotals};
use rusqlite::{OptionalExtension, params};

use crate::{Result, RowResult, Store, parse_uuid};

const USAGE_COLS: &str = "ts_ms, bot_id, channel_id, turn_id, task_id, engine, model, \
     input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, cost_micros, \
     duration_ms, context_tokens, context_window";

// Las filas antiguas conservan los valores originales. Solo los dos modos sospechosos
// necesitan la advertencia retrospectiva.
const UNVERIFIED: &str = "COALESCE(unverified, engine IN ('claude', 'codex'))";

/// Los enteros de SQLite son `i64`; los tokens nunca son negativos.
fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn usage_from_row(r: &rusqlite::Row<'_>) -> RowResult<UsageRecord> {
    let ts_ms: i64 = r.get(0)?;
    let bot: String = r.get(1)?;
    let channel: Option<String> = r.get(2)?;
    let turn: Option<String> = r.get(3)?;
    let task: Option<String> = r.get(4)?;
    let engine: String = r.get(5)?;
    let model: Option<String> = r.get(6)?;
    let nums: [i64; 4] = [r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?];
    let cost: Option<i64> = r.get(11)?;
    let duration: Option<i64> = r.get(12)?;
    let context_tokens: Option<i64> = r.get(13)?;
    let context_window: Option<i64> = r.get(14)?;
    let unverified = r.get(15)?;
    Ok((|| {
        Ok(UsageRecord {
            ts_ms,
            bot_id: parse_uuid(&bot)?,
            channel_id: channel.as_deref().map(parse_uuid).transpose()?,
            turn_id: turn.as_deref().map(parse_uuid).transpose()?,
            task_id: task.as_deref().map(parse_uuid).transpose()?,
            engine,
            unverified,
            model,
            input_tokens: u(nums[0]),
            output_tokens: u(nums[1]),
            cache_read_tokens: u(nums[2]),
            cache_write_tokens: u(nums[3]),
            cost_micros: cost.map(u),
            duration_ms: duration.map(u),
            context_tokens: context_tokens.map(u),
            context_window: context_window.map(u),
        })
    })())
}

impl Store {
    /// Apunta un informe de uso.
    pub fn insert_usage(&self, r: &UsageRecord) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO engine_usage ({USAGE_COLS}, unverified) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
            ),
            params![
                r.ts_ms,
                r.bot_id.to_string(),
                r.channel_id.map(|c| c.to_string()),
                r.turn_id.map(|t| t.to_string()),
                r.task_id.map(|t| t.to_string()),
                r.engine,
                r.model,
                i(r.input_tokens),
                i(r.output_tokens),
                i(r.cache_read_tokens),
                i(r.cache_write_tokens),
                r.cost_micros.map(i),
                r.duration_ms.map(i),
                r.context_tokens.map(i),
                r.context_window.map(i),
                r.unverified,
            ],
        )?;
        Ok(())
    }

    /// Guarda la referencia y el cargo juntos para no perder la diferencia
    /// si el daemon se reinicia entre las dos escrituras.
    pub fn insert_usage_with_setting(
        &self,
        record: &UsageRecord,
        key: &str,
        value: &str,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.insert_usage(record)?;
        self.put_setting(key, value)?;
        tx.commit()?;
        Ok(())
    }

    /// Informes en `[since_ms, until_ms)`, del más antiguo al más nuevo.
    pub fn list_usage(&self, since_ms: i64, until_ms: i64) -> Result<Vec<UsageRecord>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {USAGE_COLS}, {UNVERIFIED} FROM engine_usage \
             WHERE ts_ms >= ?1 AND ts_ms < ?2 ORDER BY id"
        ))?;
        let rows = st.query_map([since_ms, until_ms], usage_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Quién puso en marcha los turnos con uso informado en `[since_ms, until_ms)` (#1649): el
    /// origen va en el mensaje que abre cada turno en la línea de tiempo.
    pub fn turns_by_origin(&self, since_ms: i64, until_ms: i64) -> Result<Vec<TurnsByOrigin>> {
        // Un turno que informa hoy pudo empezar ayer: se mira desde un día antes.
        let mut st = self.conn.prepare_cached(
            "SELECT bot_id, json_extract(payload, '$.origin') AS origin, COUNT(DISTINCT turn_id)
             FROM timeline
             WHERE ts_ms >= ?1 - 86400000 AND ts_ms < ?2 AND kind = 'message'
               AND bot_id IS NOT NULL AND origin IS NOT NULL
               AND turn_id IN (SELECT turn_id FROM engine_usage
                               WHERE ts_ms >= ?1 AND ts_ms < ?2 AND turn_id IS NOT NULL)
             GROUP BY bot_id, origin ORDER BY 3 DESC, 1, 2",
        )?;
        let rows = st.query_map([since_ms, until_ms], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (bot, origin, turns) = row?;
            // Un origen de una versión más nueva se ignora.
            if let Some(origin) = TurnOrigin::parse(&origin) {
                out.push(TurnsByOrigin {
                    bot_id: parse_uuid(&bot)?,
                    origin,
                    turns: u32::try_from(turns).unwrap_or(u32::MAX),
                });
            }
        }
        Ok(out)
    }

    /// Suma del uso desde `since_ms` de un motor y/o de un bot (sin filtro, todo).
    pub fn usage_totals(
        &self,
        since_ms: i64,
        engine: Option<&str>,
        bot: Option<BotId>,
    ) -> Result<UsageTotals> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0), \
             COALESCE(SUM(cache_read_tokens), 0), COALESCE(SUM(cache_write_tokens), 0), \
             SUM(cost_micros), COUNT(*) - COUNT(cost_micros), COALESCE(SUM(duration_ms), 0), \
             COALESCE(SUM({UNVERIFIED}), 0) \
             FROM engine_usage WHERE ts_ms >= ?1 \
             AND (?2 IS NULL OR engine = ?2) AND (?3 IS NULL OR bot_id = ?3)",
        ))?;
        Ok(
            st.query_row(params![since_ms, engine, bot.map(|b| b.to_string())], |r| {
                Ok(UsageTotals {
                    turns: u32::try_from(r.get::<_, i64>(0)?).unwrap_or(u32::MAX),
                    input_tokens: u(r.get(1)?),
                    output_tokens: u(r.get(2)?),
                    cache_read_tokens: u(r.get(3)?),
                    cache_write_tokens: u(r.get(4)?),
                    cost_micros: r.get::<_, Option<i64>>(5)?.map(u),
                    unpriced: u32::try_from(r.get::<_, i64>(6)?).unwrap_or(u32::MAX),
                    duration_ms: u(r.get(7)?),
                    unverified_turns: u32::try_from(r.get::<_, i64>(8)?).unwrap_or(u32::MAX),
                })
            })?,
        )
    }

    /// Último informe de un bot (en un canal, si se indica).
    pub fn last_usage(
        &self,
        bot: BotId,
        channel: Option<ChannelId>,
    ) -> Result<Option<UsageRecord>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {USAGE_COLS}, {UNVERIFIED} FROM engine_usage \
                     WHERE bot_id = ?1 AND (?2 IS NULL OR channel_id = ?2) \
                     ORDER BY id DESC LIMIT 1",
                ),
                params![bot.to_string(), channel.map(|c| c.to_string())],
                usage_from_row,
            )
            .optional()?
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn rec(bot: BotId, engine: &str, ts: i64, cost: Option<u64>) -> UsageRecord {
        UsageRecord {
            ts_ms: ts,
            bot_id: bot,
            channel_id: Some(Uuid::now_v7()),
            turn_id: Some(Uuid::now_v7()),
            task_id: None,
            engine: engine.into(),
            unverified: false,
            model: Some("m".into()),
            input_tokens: 100,
            output_tokens: 10,
            cache_read_tokens: 1000,
            cache_write_tokens: 5,
            cost_micros: cost,
            duration_ms: Some(1500),
            context_tokens: Some(1115),
            context_window: Some(200_000),
        }
    }

    #[test]
    fn upgrades_0047_and_flags_legacy_usage_without_changing_counters() {
        let dir = tempfile::tempdir().unwrap();
        let bot = Uuid::now_v7();
        let affected = UsageRecord {
            channel_id: None,
            turn_id: None,
            ..rec(bot, "claude", 1000, Some(2500))
        };
        let unaffected = UsageRecord {
            ts_ms: 2000,
            engine: "fake".into(),
            cost_micros: None,
            ..affected.clone()
        };
        {
            use crate::{DB_FILE, migrations, search};
            let mut conn = rusqlite::Connection::open(dir.path().join(DB_FILE)).unwrap();
            search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, 47).unwrap();
            assert_eq!(migrations::version_with("ADD COLUMN unverified"), 48);
            assert!(conn.prepare("SELECT team_notice FROM messages").is_ok());
            assert!(conn.prepare("SELECT unverified FROM engine_usage").is_err());
            for record in [&affected, &unaffected] {
                conn.execute(
                    "INSERT INTO engine_usage (ts_ms, bot_id, engine, cost_micros, model,
                                                input_tokens, output_tokens, cache_read_tokens,
                                                cache_write_tokens, duration_ms, context_tokens,
                                                context_window)
                     VALUES (?1, ?2, ?3, ?4, 'm', 100, 10, 1000, 5, 1500, 1115, 200000)",
                    params![
                        record.ts_ms,
                        bot.to_string(),
                        record.engine,
                        record.cost_micros.map(i)
                    ],
                )
                .unwrap();
            }
        }

        let s = Store::open(dir.path()).unwrap();
        let version: u32 = s
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, crate::migrations::latest());
        assert!(s.conn.prepare("SELECT team_notice FROM messages").is_ok());
        let rows = s.list_usage(0, 3000).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            UsageRecord {
                unverified: true,
                ..affected
            }
        );
        assert_eq!(rows[1], unaffected);
        let totals = s.usage_totals(0, None, None).unwrap();
        assert_eq!(totals.unverified_turns, 1);
        assert_eq!(totals.cost_micros, Some(2500));
    }

    #[test]
    fn records_sums_and_last() {
        let s = Store::open_in_memory().unwrap();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let first = rec(a, "claude", 1000, Some(2500));
        s.insert_usage(&first).unwrap();
        s.insert_usage(&rec(a, "codex", 2000, None)).unwrap();
        s.insert_usage(&rec(b, "claude", 3000, Some(500))).unwrap();
        assert_eq!(s.list_usage(0, 10_000).unwrap()[0], first);
        assert_eq!(s.list_usage(1500, 3000).unwrap().len(), 1);
        let all = s.usage_totals(0, None, None).unwrap();
        assert_eq!(
            (all.turns, all.tokens(), all.cost_micros, all.unpriced),
            (3, 330, Some(3000), 1)
        );
        let claude = s.usage_totals(0, Some("claude"), None).unwrap();
        assert_eq!((claude.turns, claude.cost_micros), (2, Some(3000)));
        let a_codex = s.usage_totals(0, Some("codex"), Some(a)).unwrap();
        assert_eq!(
            (a_codex.turns, a_codex.cost_micros, a_codex.unpriced),
            (1, None, 1)
        );
        assert_eq!(s.usage_totals(5000, None, None).unwrap().turns, 0);
        let last = s.last_usage(a, None).unwrap().unwrap();
        assert_eq!(last.engine, "codex");
        assert!(s.last_usage(a, Some(Uuid::now_v7())).unwrap().is_none());
    }
}
