//! Registro de medición, independiente de las reglas y del historial de preguntas.
use crate::{BUSY_TIMEOUT, Result, Store};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

const START_DAY: &str = "approval_stats:start_day";

#[derive(Clone, Copy)]
pub enum ApprovalResolver {
    Human,
    Coordinator,
    Rule,
    Grant,
    Expiry,
}

impl ApprovalResolver {
    fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Coordinator => "coordinator",
            Self::Rule => "rule",
            Self::Grant => "grant",
            Self::Expiry => "expiry",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ApprovalOpening {
    pub id: Uuid,
    pub at_ms: i64,
    pub day: String,
}

/// Conexión auxiliar al mismo WAL. Cada escritura es una sentencia corta en
/// autocommit, con espera para adquirir el bloqueo y sin checkpoint automático. Un disco
/// colgado tras adquirir el bloqueo SQLite también puede parar al escritor
/// principal: el plazo de espera no interrumpe la E/S de un commit.
pub struct ApprovalWriter(rusqlite::Connection);

impl ApprovalWriter {
    pub fn record(&self, opening: &ApprovalOpening, allowed: bool, at_ms: i64) -> Result<()> {
        record_unshown(&self.0, opening, ApprovalResolver::Rule, allowed, at_ms)
    }

    pub fn lose_day(&self, day: &str) -> Result<()> {
        mark_loss(&self.0, day)
    }

    pub fn lose_request(&self, id: Uuid) -> Result<()> {
        let day = self
            .0
            .prepare_cached("SELECT opened_on FROM approval_requests WHERE id = ?1")?
            .query_row([id.to_string()], |r| r.get::<_, String>(0))
            .optional()?;
        if let Some(day) = day {
            self.lose_day(&day)?;
        }
        Ok(())
    }

    pub fn prune(&self, before_day: &str) -> Result<()> {
        prune(&self.0, before_day)
    }
}

fn mark_loss(conn: &rusqlite::Connection, day: &str) -> Result<()> {
    conn.prepare_cached("INSERT OR IGNORE INTO approval_loss_days (day) VALUES (?1)")?
        .execute([day])?;
    Ok(())
}

pub struct ApprovalCount {
    pub day: String,
    pub shown_to: u8,
    pub resolver: Option<String>,
    pub outcome: Option<String>,
    pub count: u64,
}

impl Store {
    pub fn approval_writer(&self) -> Result<Option<ApprovalWriter>> {
        self.conn
            .path()
            .filter(|path| !path.is_empty())
            .map(|path| {
                let conn = rusqlite::Connection::open_with_flags(
                    path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                )?;
                conn.busy_timeout(BUSY_TIMEOUT)?;
                conn.pragma_update(None, "synchronous", "NORMAL")?;
                conn.pragma_update(None, "wal_autocheckpoint", 0)?;
                Ok(ApprovalWriter(conn))
            })
            .transpose()
    }

    pub fn approval_loss_days(&self, first: &str, last: &str) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT day FROM approval_loss_days WHERE day BETWEEN ?1 AND ?2")?;
        Ok(st
            .query_map(params![first, last], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_approval_loss(&self, day: &str) -> Result<()> {
        mark_loss(&self.conn, day)
    }

    pub fn mark_approval_request_loss(&self, id: Uuid) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO approval_loss_days (day) SELECT opened_on FROM approval_requests WHERE id = ?1",
            [id.to_string()],
        )?;
        Ok(())
    }
    /// La medición es optativa: no reintenta bloqueos SQLite. Restablece el
    /// plazo normal para las escrituras principales y su commit.
    pub fn try_approval_measurement(&self, measure: impl FnOnce() -> Result<()>) -> Result<()> {
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let result = measure();
        self.conn.busy_timeout(BUSY_TIMEOUT)?;
        result
    }

    pub fn start_approval_stats(&self, day: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO daemon_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING",
            params![START_DAY, day],
        )?;
        Ok(())
    }

    pub fn approval_stats_start(&self) -> Result<Option<String>> {
        self.get_setting(START_DAY)
    }

    /// La medición no gobierna la petición. Si SQLite revierte también la escritura
    /// principal al fallar la auxiliar, repetimos solo la principal.
    pub fn with_approval_measurement<T>(
        &self,
        write: impl Fn() -> Result<T>,
        measure: impl FnOnce(&T) -> Result<()>,
        lost: impl FnOnce(),
    ) -> Result<T> {
        let Ok(mut tx) = self.conn.unchecked_transaction() else {
            return write().inspect(|_| lost());
        };
        let value = write()?;
        let measured = tx.savepoint().is_ok_and(|savepoint| {
            self.try_approval_measurement(|| measure(&value)).is_ok() && savepoint.commit().is_ok()
        });
        if tx.is_autocommit() {
            return write().inspect(|_| lost());
        }
        if tx.commit().is_err() {
            return write().inspect(|_| lost());
        }
        if !measured {
            lost();
        }
        Ok(value)
    }

    pub fn open_approval(&self, opening: &ApprovalOpening, shown_to: u8) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT INTO approval_requests (id, opened_at_ms, opened_on, shown_to)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(id) DO NOTHING",
            )?
            .execute(params![
                opening.id.to_string(),
                opening.at_ms,
                opening.day,
                shown_to
            ])?;
        Ok(())
    }

    pub fn show_approval(&self, id: Uuid, audience: u8) -> Result<()> {
        self.conn
            .prepare_cached("UPDATE approval_requests SET shown_to = shown_to | ?2 WHERE id = ?1")?
            .execute(params![id.to_string(), audience])?;
        Ok(())
    }

    pub fn record_unshown_approval(
        &self,
        opening: &ApprovalOpening,
        resolver: ApprovalResolver,
        allowed: bool,
        at_ms: i64,
    ) -> Result<()> {
        record_unshown(&self.conn, opening, resolver, allowed, at_ms)
    }

    pub fn resolve_approval(
        &self,
        id: Uuid,
        resolver: ApprovalResolver,
        allowed: bool,
        at_ms: i64,
    ) -> Result<()> {
        let outcome = match (resolver, allowed) {
            (ApprovalResolver::Expiry, _) => "expired",
            (_, true) => "allowed",
            (_, false) => "denied",
        };
        self.conn
            .prepare_cached(
                "UPDATE approval_requests SET resolved_by = ?2, outcome = ?3, resolved_at_ms = ?4
             WHERE id = ?1 AND outcome IS NULL",
            )?
            .execute(params![id.to_string(), resolver.as_str(), outcome, at_ms])?;
        Ok(())
    }

    pub fn prune_approval_stats(&self, before_day: &str) -> Result<()> {
        prune(&self.conn, before_day)
    }

    pub fn approval_counts(&self, first: &str, last: &str) -> Result<Vec<ApprovalCount>> {
        let mut st = self.conn.prepare_cached(
            "SELECT opened_on, shown_to, resolved_by, outcome, COUNT(*) FROM approval_requests
             WHERE opened_on BETWEEN ?1 AND ?2 GROUP BY opened_on, shown_to, resolved_by, outcome",
        )?;
        let rows = st.query_map(params![first, last], |r| {
            Ok(ApprovalCount {
                day: r.get(0)?,
                shown_to: r.get(1)?,
                resolver: r.get(2)?,
                outcome: r.get(3)?,
                count: r.get::<_, i64>(4)? as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn prune(conn: &rusqlite::Connection, before_day: &str) -> Result<()> {
    // Dos transacciones independientes de hasta 16 filas, usando los índices de fecha.
    conn.prepare_cached(
        "DELETE FROM approval_requests WHERE id IN (
             SELECT id FROM approval_requests WHERE opened_on < ?1 ORDER BY opened_on LIMIT 16
         )",
    )?
    .execute([before_day])?;
    conn.prepare_cached(
        "DELETE FROM approval_loss_days WHERE day IN (
             SELECT day FROM approval_loss_days WHERE day < ?1 ORDER BY day LIMIT 16
         )",
    )?
    .execute([before_day])?;
    Ok(())
}

fn record_unshown(
    conn: &rusqlite::Connection,
    opening: &ApprovalOpening,
    resolver: ApprovalResolver,
    allowed: bool,
    at_ms: i64,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO approval_requests
         (id, opened_at_ms, opened_on, shown_to, resolved_by, outcome, resolved_at_ms)
         VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6) ON CONFLICT(id) DO NOTHING",
    )?
    .execute(params![
        opening.id.to_string(),
        opening.at_ms,
        opening.day,
        resolver.as_str(),
        if allowed { "allowed" } else { "denied" },
        at_ms
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::{DB_FILE, migrations};
    #[cfg(unix)]
    use rusqlite::Connection;

    #[test]
    fn approval_stats_prune_has_small_independent_batches() {
        let s = Store::open_in_memory().unwrap();
        for day in 1..=20 {
            let date = format!("2000-01-{day:02}");
            s.open_approval(
                &ApprovalOpening {
                    id: Uuid::now_v7(),
                    at_ms: 0,
                    day: date.clone(),
                },
                1,
            )
            .unwrap();
            s.mark_approval_loss(&date).unwrap();
        }
        s.prune_approval_stats("2001-01-01").unwrap();
        assert_eq!(
            s.approval_counts("2000-01-01", "2001-01-01")
                .unwrap()
                .iter()
                .map(|r| r.count)
                .sum::<u64>(),
            4
        );
        assert_eq!(
            s.approval_loss_days("2000-01-01", "2001-01-01")
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn approval_stats_both_writers_wait_but_only_primary_checkpoints() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        let auxiliary = s.approval_writer().unwrap().unwrap();
        let timeout = |conn: &rusqlite::Connection| {
            conn.pragma_query_value(None, "busy_timeout", |r| r.get::<_, u32>(0))
                .unwrap()
        };
        assert_eq!(timeout(&s.conn), 5000);
        assert_eq!(timeout(&auxiliary.0), 5000);
        assert_eq!(
            auxiliary
                .0
                .pragma_query_value(None, "wal_autocheckpoint", |r| r.get::<_, u32>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn approval_stats_measurement_failure_keeps_primary_write() {
        for conflict in ["ABORT", "ROLLBACK"] {
            let s = Store::open_in_memory().unwrap();
            s.conn
                .execute_batch(&format!(
                    "CREATE TRIGGER broken_measurement BEFORE INSERT ON approval_requests
                 BEGIN SELECT RAISE({conflict}, 'prueba'); END;"
                ))
                .unwrap();
            let opening = ApprovalOpening {
                id: Uuid::now_v7(),
                at_ms: 0,
                day: "2026-03-29".into(),
            };
            s.with_approval_measurement(
                || s.conn.execute("INSERT INTO daemon_settings (key, value) VALUES ('decision', 'allowed')", []).map_err(Into::into),
                |_| s.open_approval(&opening, 1),
                || {},
            ).unwrap();
            assert_eq!(
                s.get_setting("decision").unwrap().as_deref(),
                Some("allowed")
            );
            assert!(
                s.approval_counts(&opening.day, &opening.day)
                    .unwrap()
                    .is_empty()
            );
            let timeout: u32 = s
                .conn
                .pragma_query_value(None, "busy_timeout", |r| r.get(0))
                .unwrap();
            assert_eq!(timeout, BUSY_TIMEOUT.as_millis() as u32);
        }
    }

    #[test]
    #[cfg(unix)]
    fn approval_stats_upgrade_preserves_data_and_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mut old = Connection::open(dir.path().join(DB_FILE)).unwrap();
        crate::search::register(&old, &Default::default()).unwrap();
        // v49 es la base de este PR, sin el índice del primer prototipo.
        migrations::apply_until(&mut old, 49).unwrap();
        old.execute(
            "INSERT INTO daemon_settings (key, value) VALUES ('example', 'ficticio')",
            [],
        )
        .unwrap();
        drop(old);
        let s = Store::open(dir.path()).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_setting("example").unwrap().as_deref(),
            Some("ficticio")
        );
        assert_eq!(s.approval_stats_start().unwrap(), None);
        assert!(
            s.approval_counts("0000-01-01", "9999-12-31")
                .unwrap()
                .is_empty()
        );
        assert!(dir.path().join("backups/pre-migracion-49.db").exists());
    }
}
