//! Ordenado periódico de la memoria (#374): configuración y última pasada de cada bot.

use omabot_proto::{BotId, MemoryTidyConfig, MemoryTidyOutcome};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

/// Fila de `bot_memory_tidy`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredTidy {
    /// `None`: la de fábrica.
    pub config: Option<MemoryTidyConfig>,
    /// Desde cuándo cuenta el plazo del primer ordenado.
    pub since_ms: Option<i64>,
    /// Huella del `MEMORY.md` de la última pasada que terminó.
    pub last_hash: Option<String>,
    pub last_run_ms: Option<i64>,
    pub last_outcome: Option<MemoryTidyOutcome>,
    pub last_note: Option<String>,
    /// Último día local en que se archivaron las caducadas.
    pub expired_day: Option<String>,
}

impl Store {
    pub fn get_memory_tidy(&self, bot: BotId) -> Result<Option<StoredTidy>> {
        self.conn
            .query_row(
                "SELECT config, since_ms, last_hash, last_run_ms, last_outcome, last_note, \
                 expired_day FROM bot_memory_tidy WHERE bot_id = ?1",
                [bot.to_string()],
                |r| {
                    let config: Option<String> = r.get(0)?;
                    let outcome: Option<String> = r.get(4)?;
                    Ok((
                        config,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        outcome,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?
            .map(|(config, since, hash, run, outcome, note, day)| {
                Ok(StoredTidy {
                    config: config.as_deref().map(serde_json::from_str).transpose()?,
                    since_ms: since,
                    last_hash: hash,
                    last_run_ms: run,
                    last_outcome: outcome.as_deref().and_then(MemoryTidyOutcome::parse),
                    last_note: note,
                    expired_day: day,
                })
            })
            .transpose()
    }

    /// Guarda la fila entera del ordenado de un bot.
    pub fn put_memory_tidy(&self, bot: BotId, t: &StoredTidy) -> Result<()> {
        self.conn.execute(
            "INSERT INTO bot_memory_tidy (bot_id, config, since_ms, last_hash, last_run_ms, \
                 last_outcome, last_note, expired_day) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT (bot_id) DO UPDATE SET config = ?2, since_ms = ?3, last_hash = ?4, \
                 last_run_ms = ?5, last_outcome = ?6, last_note = ?7, expired_day = ?8",
            params![
                bot.to_string(),
                t.config.as_ref().map(serde_json::to_string).transpose()?,
                t.since_ms,
                t.last_hash,
                t.last_run_ms,
                t.last_outcome.map(MemoryTidyOutcome::as_str),
                t.last_note,
                t.expired_day,
            ],
        )?;
        Ok(())
    }

    /// Bots con un ordenado que se quedó en marcha (el daemon se paró a medias).
    pub fn running_memory_tidies(&self) -> Result<Vec<BotId>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT bot_id FROM bot_memory_tidy WHERE last_outcome = 'running'")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| crate::parse_uuid(&r?)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DB_FILE, migrations};
    use rusqlite::Connection;

    #[test]
    fn tidy_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        assert_eq!(s.get_memory_tidy(bot.id).unwrap(), None);
        let mut t = StoredTidy {
            config: Some(MemoryTidyConfig {
                enabled: false,
                every_days: 3,
                engine: Some("ollama:qwen3".into()),
            }),
            since_ms: Some(5),
            last_hash: Some("abc".into()),
            last_run_ms: Some(10),
            last_outcome: Some(MemoryTidyOutcome::Running),
            last_note: Some("nota".into()),
            expired_day: Some("2026-12-05".into()),
        };
        s.put_memory_tidy(bot.id, &t).unwrap();
        assert_eq!(s.get_memory_tidy(bot.id).unwrap(), Some(t.clone()));
        assert_eq!(s.running_memory_tidies().unwrap(), vec![bot.id]);
        t.last_outcome = Some(MemoryTidyOutcome::Proposed);
        t.config = None;
        s.put_memory_tidy(bot.id, &t).unwrap();
        assert_eq!(s.get_memory_tidy(bot.id).unwrap(), Some(t));
        assert!(s.running_memory_tidies().unwrap().is_empty());
    }

    #[test]
    fn migration_keeps_suggestions_and_allows_memory_kind() {
        let tmp = crate::tests::tmp_dir("0030");
        let dir = tmp.path().to_path_buf();
        let before = migrations::version_with("CREATE TABLE bot_memory_tidy") - 1;
        let bot = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            crate::search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, before).unwrap();
            let s = Store::raw(conn);
            let bot = s.create_bot("Pixel", "fake").unwrap();
            s.conn
                .execute(
                    "INSERT INTO suggestions (id, bot_id, kind, title, detail, dedupe_key, \
                     state, created_at_ms, payload) VALUES ('s1', ?1, 'skill', 't', 'd', 'k', \
                     'pending', 5, '{}')",
                    [bot.id.to_string()],
                )
                .unwrap();
            bot
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        let n: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM suggestions WHERE id = 's1' AND payload = '{}'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        s.conn
            .execute(
                "INSERT INTO suggestions (id, bot_id, kind, title, detail, dedupe_key, state, \
                 created_at_ms) VALUES ('s2', ?1, 'memory', 't', 'd', 'k2', 'pending', 6)",
                [bot.id.to_string()],
            )
            .unwrap();
        assert_eq!(s.pending_suggestions(bot.id).unwrap(), 2);
    }
}
