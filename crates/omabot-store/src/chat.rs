//! Conversación (migración 0035): reacciones de la persona (#379) y chats pospuestos o
//! archivados (#381).

use omabot_proto::{BotId, ChannelId, ChannelSnooze, Reaction, ReactionTarget, SnoozeKind};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::{Result, Store, StoreError, parse_uuid};

const REACTION_COLUMNS: &str = "target_id, target_kind, channel_id, emoji, created_at_ms";

fn reaction_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Result<Reaction>> {
    let target_id: String = r.get(0)?;
    let kind: String = r.get(1)?;
    let channel_id: String = r.get(2)?;
    let emoji: String = r.get(3)?;
    let created_at_ms: i64 = r.get(4)?;
    Ok((|| {
        Ok(Reaction {
            target_id: parse_uuid(&target_id)?,
            target: ReactionTarget::parse(&kind)
                .ok_or_else(|| StoreError::Corrupt(format!("reacción de tipo {kind}")))?,
            channel_id: parse_uuid(&channel_id)?,
            emoji,
            created_at_ms,
        })
    })())
}

fn snooze_from_row(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<(ChannelSnooze, Vec<String>)>> {
    let channel_id: String = r.get(0)?;
    let kind: String = r.get(1)?;
    let until_ms: Option<i64> = r.get(2)?;
    let since_ms: i64 = r.get(3)?;
    let seen: String = r.get(4)?;
    Ok((|| {
        let snooze = ChannelSnooze {
            channel_id: parse_uuid(&channel_id)?,
            kind: SnoozeKind::parse(&kind)
                .ok_or_else(|| StoreError::Corrupt(format!("chat pospuesto de tipo {kind}")))?,
            until_ms,
            since_ms,
        };
        // Una lista ilegible no impide nada: el chat volvería con lo que ya tenía.
        let seen: Vec<String> = serde_json::from_str(&seen).unwrap_or_default();
        Ok((snooze, seen))
    })())
}

impl Store {
    /// Guarda una reacción. `delivered`: ya no hay que contársela al bot (la de una pregunta,
    /// que la responde). Devuelve si es nueva (una repetida no cambia nada).
    pub fn add_reaction(&self, r: &Reaction, delivered: bool) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO reactions
                 (target_id, target_kind, channel_id, emoji, created_at_ms, delivered_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                r.target_id.to_string(),
                r.target.as_str(),
                r.channel_id.to_string(),
                r.emoji,
                r.created_at_ms,
                delivered.then_some(r.created_at_ms),
            ],
        )?;
        Ok(n > 0)
    }

    /// Quita una reacción. Devuelve si estaba.
    pub fn remove_reaction(&self, target_id: Uuid, emoji: &str) -> Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM reactions WHERE target_id = ?1 AND emoji = ?2",
            params![target_id.to_string(), emoji],
        )?;
        Ok(n > 0)
    }

    /// Reacciones de un mensaje o pregunta, de la más antigua a la más nueva.
    pub fn reactions_of(&self, target_id: Uuid) -> Result<Vec<Reaction>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {REACTION_COLUMNS} FROM reactions WHERE target_id = ?1
             ORDER BY created_at_ms, emoji"
        ))?;
        let rows = st.query_map([target_id.to_string()], reaction_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Reacciones de un canal, de la más antigua a la más nueva.
    pub fn channel_reactions(&self, channel_id: ChannelId) -> Result<Vec<Reaction>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {REACTION_COLUMNS} FROM reactions WHERE channel_id = ?1
             ORDER BY created_at_ms, emoji"
        ))?;
        let rows = st.query_map([channel_id.to_string()], reaction_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Reacciones sin contar a mensajes de `bot_id` en `channel_id`, con un extracto del
    /// mensaje (como mucho `excerpt` caracteres), y las marca como contadas.
    pub fn take_pending_reactions(
        &self,
        bot_id: BotId,
        channel_id: ChannelId,
        excerpt: usize,
        now_ms: i64,
    ) -> Result<Vec<(Reaction, String)>> {
        self.take_pending_reactions_after_read(bot_id, channel_id, excerpt, now_ms, || {})
    }

    fn take_pending_reactions_after_read(
        &self,
        bot_id: BotId,
        channel_id: ChannelId,
        excerpt: usize,
        now_ms: i64,
        after_read: impl FnOnce(),
    ) -> Result<Vec<(Reaction, String)>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let mut out = Vec::new();
        {
            let mut st = tx.prepare_cached(
                "SELECT r.target_id, r.target_kind, r.channel_id, r.emoji, r.created_at_ms, m.text
                 FROM reactions r JOIN messages m ON m.id = r.target_id
                 WHERE r.target_kind = 'message' AND r.delivered_at_ms IS NULL
                   AND r.channel_id = ?2 AND m.author_kind = 'bot' AND m.bot_id = ?1
                 ORDER BY r.created_at_ms, r.emoji",
            )?;
            let rows = st.query_map(params![bot_id.to_string(), channel_id.to_string()], |r| {
                let reaction = reaction_from_row(r)?;
                let text: String = r.get(5)?;
                Ok((reaction, text))
            })?;
            for row in rows {
                let (reaction, text) = row?;
                let text: String = text.chars().take(excerpt).collect();
                out.push((reaction?, text));
            }
        }
        after_read();
        for (r, _) in &out {
            tx.execute(
                "UPDATE reactions SET delivered_at_ms = ?3 WHERE target_id = ?1 AND emoji = ?2",
                params![r.target_id.to_string(), r.emoji, now_ms],
            )?;
        }
        tx.commit()?;
        Ok(out)
    }

    /// Da por contada al bot una reacción (la que ha lanzado un turno propio).
    pub fn mark_reaction_delivered(&self, target_id: Uuid, emoji: &str, now_ms: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE reactions SET delivered_at_ms = ?3
             WHERE target_id = ?1 AND emoji = ?2 AND delivered_at_ms IS NULL",
            params![target_id.to_string(), emoji, now_ms],
        )?;
        Ok(())
    }

    /// Pospone o archiva un chat (sustituye lo que tuviera). `seen_keys`: lo que ya tenía en
    /// la bandeja, que no lo hará volver.
    pub fn snooze_channel(&self, s: &ChannelSnooze, seen_keys: &[String]) -> Result<()> {
        let seen = serde_json::to_string(seen_keys)
            .map_err(|e| StoreError::Corrupt(format!("claves de la bandeja: {e}")))?;
        self.conn.execute(
            "INSERT INTO channel_snoozes (channel_id, kind, until_ms, since_ms, seen_keys)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (channel_id) DO UPDATE SET kind = excluded.kind,
                 until_ms = excluded.until_ms, since_ms = excluded.since_ms,
                 seen_keys = excluded.seen_keys",
            params![
                s.channel_id.to_string(),
                s.kind.as_str(),
                s.until_ms,
                s.since_ms,
                seen
            ],
        )?;
        Ok(())
    }

    /// Devuelve un chat a la lista. Devuelve si estaba pospuesto o archivado.
    pub fn wake_channel(&self, channel_id: ChannelId) -> Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM channel_snoozes WHERE channel_id = ?1",
            [channel_id.to_string()],
        )?;
        Ok(n > 0)
    }

    /// Chats pospuestos o archivados, con las claves de la bandeja que ya tenían.
    pub fn channel_snoozes(&self) -> Result<Vec<(ChannelSnooze, Vec<String>)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT channel_id, kind, until_ms, since_ms, seen_keys FROM channel_snoozes
             ORDER BY since_ms",
        )?;
        let rows = st.query_map([], snooze_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Un chat pospuesto o archivado.
    pub fn channel_snooze(&self, channel_id: ChannelId) -> Result<Option<ChannelSnooze>> {
        self.conn
            .query_row(
                "SELECT channel_id, kind, until_ms, since_ms, seen_keys FROM channel_snoozes
                 WHERE channel_id = ?1",
                [channel_id.to_string()],
                snooze_from_row,
            )
            .optional()?
            .transpose()
            .map(|o| o.map(|(s, _)| s))
    }

    /// Cambia las claves de la bandeja que un chat pospuesto ya tenía.
    pub fn set_snooze_seen(&self, channel_id: ChannelId, seen_keys: &[String]) -> Result<()> {
        let seen = serde_json::to_string(seen_keys)
            .map_err(|e| StoreError::Corrupt(format!("claves de la bandeja: {e}")))?;
        self.conn.execute(
            "UPDATE channel_snoozes SET seen_keys = ?2 WHERE channel_id = ?1",
            params![channel_id.to_string(), seen],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use omabot_proto::{Author, Message, now_ms};

    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn reactions_round_trip_and_are_delivered_once() {
        let s = store();
        let (bot, ch) = s
            .create_bot_with_channel(&omabot_proto::BotSpec::new("Lupe"))
            .unwrap();
        let ch = ch.id;
        let msg = Message {
            id: Uuid::now_v7(),
            channel_id: ch,
            author: Author::Bot { bot_id: bot.id },
            text: "He terminado el informe".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 1,
            attachments: vec![],
        };
        s.insert_message(&msg).unwrap();
        let r = |emoji: &str, at| Reaction {
            target_id: msg.id,
            target: ReactionTarget::Message,
            channel_id: ch,
            emoji: emoji.into(),
            created_at_ms: at,
        };
        assert!(s.add_reaction(&r("👍", 10), false).unwrap());
        assert!(!s.add_reaction(&r("👍", 11), false).unwrap(), "repetida");
        assert!(s.add_reaction(&r("🎉", 12), false).unwrap());
        assert_eq!(
            s.reactions_of(msg.id)
                .unwrap()
                .iter()
                .map(|r| r.emoji.as_str())
                .collect::<Vec<_>>(),
            ["👍", "🎉"]
        );
        assert_eq!(s.channel_reactions(ch).unwrap().len(), 2);

        let pending = s.take_pending_reactions(bot.id, ch, 5, 20).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].1, "He te");
        assert!(
            s.take_pending_reactions(bot.id, ch, 5, 21)
                .unwrap()
                .is_empty()
        );

        assert!(s.remove_reaction(msg.id, "🎉").unwrap());
        assert!(!s.remove_reaction(msg.id, "🎉").unwrap());
        assert_eq!(s.reactions_of(msg.id).unwrap().len(), 1);
        // Las de una pregunta nacen contadas.
        let q = Reaction {
            target_id: Uuid::now_v7(),
            target: ReactionTarget::Question,
            ..r("👍", 30)
        };
        assert!(s.add_reaction(&q, true).unwrap());
        assert!(
            s.take_pending_reactions(bot.id, ch, 5, 31)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn taking_reactions_reserves_the_writer_before_reading_them() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(dir.path()).unwrap();
        let (bot, channel) = s
            .create_bot_with_channel(&omabot_proto::BotSpec::new("Lupe"))
            .unwrap();
        let message = Message {
            id: Uuid::now_v7(),
            channel_id: channel.id,
            author: Author::Bot { bot_id: bot.id },
            text: "Respuesta".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 1,
            attachments: vec![],
        };
        s.insert_message(&message).unwrap();
        let reaction = Reaction {
            target_id: message.id,
            target: ReactionTarget::Message,
            channel_id: channel.id,
            emoji: "👍".into(),
            created_at_ms: 10,
        };
        assert!(s.add_reaction(&reaction, false).unwrap());

        let writer = rusqlite::Connection::open(dir.path().join(crate::DB_FILE)).unwrap();
        writer.busy_timeout(std::time::Duration::ZERO).unwrap();
        let mut competing_write = None;
        let taken = s
            .take_pending_reactions_after_read(bot.id, channel.id, 100, 20, || {
                competing_write = Some(writer.execute(
                    "INSERT INTO daemon_settings (key, value) VALUES ('prueba-contencion-reacciones', 'ok')",
                    [],
                ));
            })
            .unwrap();
        assert!(matches!(
            competing_write.unwrap(),
            Err(rusqlite::Error::SqliteFailure(code, _))
                if code.code == rusqlite::ErrorCode::DatabaseBusy
        ));
        assert_eq!(taken, vec![(reaction.clone(), "Respuesta".into())]);
        let delivered_at: i64 = s
            .conn
            .query_row(
                "SELECT delivered_at_ms FROM reactions WHERE target_id = ?1 AND emoji = ?2",
                params![reaction.target_id.to_string(), reaction.emoji],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(delivered_at, 20);
        assert!(
            s.take_pending_reactions(bot.id, channel.id, 100, 21)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn snoozes_round_trip() {
        let s = store();
        let (_, ch) = s
            .create_bot_with_channel(&omabot_proto::BotSpec::new("Lupe"))
            .unwrap();
        let ch = ch.id;
        let snooze = ChannelSnooze {
            channel_id: ch,
            kind: SnoozeKind::Snoozed,
            until_ms: Some(now_ms() + 1000),
            since_ms: 5,
        };
        s.snooze_channel(&snooze, &["question:1".into()]).unwrap();
        let all = s.channel_snoozes().unwrap();
        assert_eq!(all, vec![(snooze.clone(), vec!["question:1".to_string()])]);
        assert_eq!(s.channel_snooze(ch).unwrap(), Some(snooze.clone()));

        let archived = ChannelSnooze {
            kind: SnoozeKind::Archived,
            until_ms: None,
            ..snooze
        };
        s.snooze_channel(&archived, &[]).unwrap();
        s.set_snooze_seen(ch, &["bot_error:x".into()]).unwrap();
        assert_eq!(
            s.channel_snoozes().unwrap(),
            vec![(archived, vec!["bot_error:x".to_string()])]
        );
        assert!(s.wake_channel(ch).unwrap());
        assert!(!s.wake_channel(ch).unwrap());
        assert!(s.channel_snoozes().unwrap().is_empty());
    }
}
