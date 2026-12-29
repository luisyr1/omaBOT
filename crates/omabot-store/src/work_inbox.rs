//! Persistencia de listas completas de la bandeja de trabajo.

use omabot_proto::work_inbox::{Inbox, Item, Source};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::{Result, Store, StoreError, parse_uuid};

impl Store {
    /// Sustituye una lista en una transacción. El llamante valida y autoriza el lote.
    pub fn replace_work_inbox(
        &self,
        bot_id: Uuid,
        items: &[Item],
        now_ms: i64,
    ) -> Result<(i64, bool)> {
        let mut normalized = items.to_vec();
        normalized.sort_by(|a, b| a.id.cmp(&b.id));
        if normalized.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(StoreError::InvalidRequest(
                "identificadores duplicados".into(),
            ));
        }
        let json = serde_json::to_string(&normalized)?;
        let tx = self.conn.unchecked_transaction()?;
        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT items_json, revision FROM work_inbox WHERE bot_id = ?1",
                [bot_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((old, revision)) = &existing
            && old == &json
        {
            tx.commit()?;
            return Ok((*revision, false));
        }
        let revision = match existing {
            Some((_, revision)) => revision
                .checked_add(1)
                .ok_or_else(|| StoreError::Corrupt("revisión de bandeja agotada".into()))?,
            None => 1,
        };
        tx.execute(
            "INSERT INTO work_inbox (bot_id, items_json, revision, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(bot_id) DO UPDATE SET items_json = excluded.items_json,
                 revision = excluded.revision, updated_at_ms = excluded.updated_at_ms",
            params![bot_id.to_string(), json, revision, now_ms],
        )?;
        tx.commit()?;
        Ok((revision, true))
    }

    pub fn work_inbox_get(&self, bot_id: Uuid) -> Result<Option<Inbox>> {
        let row: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT w.items_json, w.revision, w.updated_at_ms FROM work_inbox w
                 JOIN bots b ON b.id = w.bot_id
                 WHERE w.bot_id = ?1 AND b.deleted_at_ms IS NULL",
                [bot_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        row.map(|(json, revision, updated_at_ms)| {
            Ok(Inbox {
                bot_id,
                revision,
                updated_at_ms,
                items: serde_json::from_str(&json)?,
            })
        })
        .transpose()
    }

    pub fn work_inbox_list(&self) -> Result<Vec<Source>> {
        let mut stmt = self.conn.prepare(
            "SELECT w.bot_id, w.items_json, w.revision, w.updated_at_ms FROM work_inbox w
             JOIN bots b ON b.id = w.bot_id WHERE b.deleted_at_ms IS NULL ORDER BY w.bot_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get(2)?,
                r.get(3)?,
            ))
        })?;
        rows.map(|row| {
            let (id, json, revision, updated_at_ms) = row?;
            let items: Vec<Item> = serde_json::from_str(&json)?;
            Ok(Source {
                bot_id: parse_uuid(&id)?,
                revision,
                updated_at_ms,
                count: items.len(),
            })
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::work_inbox::{Priority, State};

    fn item(id: &str) -> Item {
        Item {
            id: id.into(),
            title: "Pendiente".into(),
            state: State::Pending,
            priority: Priority::Normal,
            group: None,
            detail: None,
            url: None,
            date: None,
        }
    }

    #[test]
    fn replacement_is_atomic_normalized_and_isolated_by_bot() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let first = store.create_bot("Uno", "fake").unwrap();
        let second = store.create_bot("Dos", "fake").unwrap();
        let many: Vec<Item> = (0..63).map(|i| item(&format!("{i:03}"))).collect();
        assert_eq!(
            store.replace_work_inbox(first.id, &many, 10).unwrap(),
            (1, true)
        );
        let mut reversed = many.clone();
        reversed.reverse();
        assert_eq!(
            store.replace_work_inbox(first.id, &reversed, 20).unwrap(),
            (1, false)
        );
        assert_eq!(
            store
                .work_inbox_get(first.id)
                .unwrap()
                .unwrap()
                .updated_at_ms,
            10
        );
        assert_eq!(
            store
                .replace_work_inbox(second.id, &[item("000")], 30)
                .unwrap(),
            (1, true)
        );
        assert!(
            store
                .replace_work_inbox(first.id, &[item("x"), item("x")], 40)
                .is_err()
        );
        assert_eq!(store.work_inbox_get(first.id).unwrap().unwrap().items, many);
        assert_eq!(
            store.replace_work_inbox(first.id, &[], 50).unwrap(),
            (2, true)
        );
        assert_eq!(
            store.work_inbox_get(second.id).unwrap().unwrap().items,
            vec![item("000")]
        );
        assert_eq!(store.work_inbox_list().unwrap().len(), 2);
        store.delete_bot(first.id).unwrap();
        assert!(store.work_inbox_get(first.id).unwrap().is_none());
    }
}
