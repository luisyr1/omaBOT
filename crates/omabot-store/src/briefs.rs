//! Parte diario (#356) y ajustes del daemon.

use omabot_proto::{Brief, RoutineRunStatus};
use rusqlite::{OptionalExtension, params};

use crate::{Result, RowResult, Store, StoreError, parse_uuid};

const BRIEF_COLS: &str =
    "day, bot_id, channel_id, message_id, since_ms, content, created_at_ms, updated_at_ms";

fn brief_from_row(r: &rusqlite::Row<'_>) -> RowResult<Brief> {
    let day: String = r.get(0)?;
    let bot: String = r.get(1)?;
    let channel: String = r.get(2)?;
    let message: String = r.get(3)?;
    let since_ms: i64 = r.get(4)?;
    let content: String = r.get(5)?;
    let created_at_ms: i64 = r.get(6)?;
    let updated_at_ms: i64 = r.get(7)?;
    Ok((|| {
        Ok(Brief {
            day,
            bot_id: parse_uuid(&bot)?,
            channel_id: parse_uuid(&channel)?,
            message_id: parse_uuid(&message)?,
            since_ms,
            content: serde_json::from_str(&content)?,
            created_at_ms,
            updated_at_ms,
        })
    })())
}

impl Store {
    /// Ajuste del daemon (`None` si nunca se guardó).
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM daemon_settings WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn put_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO daemon_settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Guarda varios ajustes de forma atómica.
    pub fn put_settings(&self, values: &[(&str, &str)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (key, value) in values {
            self.put_setting(key, value)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Olvida un ajuste. No falla si no estaba.
    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM daemon_settings WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Guarda un parte nuevo o lo reemplaza (mismo día).
    pub fn put_brief(&self, b: &Brief) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT OR REPLACE INTO daily_briefs ({BRIEF_COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
            ),
            params![
                b.day,
                b.bot_id.to_string(),
                b.channel_id.to_string(),
                b.message_id.to_string(),
                b.since_ms,
                serde_json::to_string(&b.content)?,
                b.created_at_ms,
                b.updated_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn get_brief(&self, day: &str) -> Result<Option<Brief>> {
        self.conn
            .query_row(
                &format!("SELECT {BRIEF_COLS} FROM daily_briefs WHERE day = ?1"),
                [day],
                brief_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Los `limit` partes más nuevos, del más nuevo al más antiguo.
    pub fn list_briefs(&self, limit: u32) -> Result<Vec<Brief>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {BRIEF_COLS} FROM daily_briefs ORDER BY created_at_ms DESC, day DESC LIMIT ?1"
        ))?;
        let rows = st.query_map([limit], brief_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Cambia el texto de un mensaje guardado (el del parte, que se edita en su sitio).
    /// Devuelve el mensaje ya cambiado, o `None` si no existe.
    pub fn update_message_text(
        &self,
        id: omabot_proto::MessageId,
        text: &str,
    ) -> Result<Option<omabot_proto::Message>> {
        let n = self.conn.execute(
            "UPDATE messages SET text = ?2 WHERE id = ?1",
            params![id.to_string(), text],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_message(id)
    }

    /// Ejecuciones de rutinas empezadas desde `since_ms`, contadas por estado.
    pub fn routine_run_counts_since(&self, since_ms: i64) -> Result<Vec<(RoutineRunStatus, u32)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT status, COUNT(*) FROM routine_runs WHERE started_at_ms >= ?1 GROUP BY status",
        )?;
        let rows = st.query_map([since_ms], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (status, n) = row?;
            let status = RoutineRunStatus::parse(&status)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de ejecución: {status}")))?;
            out.push((status, n));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use omabot_proto::{Author, BriefContent, BriefItem, BriefSection, Message};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn settings_transaction_rolls_back_after_second_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        s.put_setting("mode", "ask").unwrap();
        s.put_setting("pause", "motivo").unwrap();
        s.conn
            .execute_batch(
                "CREATE TRIGGER reject_pause BEFORE UPDATE ON daemon_settings \
             WHEN NEW.key = 'pause' BEGIN SELECT RAISE(FAIL, 'error de prueba'); END;",
            )
            .unwrap();
        assert!(s.put_settings(&[("mode", "auto"), ("pause", "")]).is_err());
        drop(s);
        let reopened = Store::open(dir.path()).unwrap();
        assert_eq!(
            reopened.get_setting("mode").unwrap().as_deref(),
            Some("ask")
        );
        assert_eq!(
            reopened.get_setting("pause").unwrap().as_deref(),
            Some("motivo")
        );
    }

    #[test]
    fn briefs_settings_and_message_edits() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.get_setting("brief").unwrap(), None);
        s.put_setting("brief", "{\"a\":1}").unwrap();
        s.put_setting("brief", "{\"a\":2}").unwrap();
        assert_eq!(
            s.get_setting("brief").unwrap().as_deref(),
            Some("{\"a\":2}")
        );

        let bot = s.create_bot("Coordi", "fake").unwrap();
        let ch = s.create_channel("general").unwrap();
        let m = Message {
            id: Uuid::now_v7(),
            channel_id: ch.id,
            author: Author::System,
            text: "antes".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 10,
            attachments: vec![],
        };
        s.insert_message(&m).unwrap();
        let edited = s.update_message_text(m.id, "después").unwrap().unwrap();
        assert_eq!(edited.text, "después");
        assert_eq!(edited.created_at_ms, 10);
        assert!(
            s.update_message_text(Uuid::now_v7(), "x")
                .unwrap()
                .is_none()
        );

        let mut b = Brief {
            day: "2026-12-04".into(),
            bot_id: bot.id,
            channel_id: ch.id,
            message_id: m.id,
            since_ms: 1,
            created_at_ms: 10,
            updated_at_ms: 10,
            content: BriefContent {
                done: BriefSection::of(vec![BriefItem::new("«Saludo»")]),
                ..Default::default()
            },
        };
        s.put_brief(&b).unwrap();
        b.updated_at_ms = 20;
        s.put_brief(&b).unwrap();
        let older = Brief {
            day: "2026-12-03".into(),
            created_at_ms: 5,
            ..b.clone()
        };
        s.put_brief(&older).unwrap();
        assert_eq!(s.get_brief("2026-12-04").unwrap(), Some(b.clone()));
        let list = s.list_briefs(10).unwrap();
        assert_eq!(
            list.iter().map(|b| b.day.as_str()).collect::<Vec<_>>(),
            ["2026-12-04", "2026-12-03"]
        );
        assert_eq!(s.list_briefs(1).unwrap(), vec![b]);
        assert!(s.routine_run_counts_since(0).unwrap().is_empty());
    }
}
