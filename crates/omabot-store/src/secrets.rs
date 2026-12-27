//! Secretos de los bots (#340): nombre, para qué y la referencia de su entrada en el llavero.
//! El valor nunca pasa por aquí (ADR 0006).

use omabot_proto::{BotId, BotSecret};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

impl Store {
    /// Secretos de `bot`, por nombre.
    pub fn bot_secrets(&self, bot: BotId) -> Result<Vec<BotSecret>> {
        let mut st = self.conn.prepare_cached(
            "SELECT name, purpose, scope, created_at_ms, updated_at_ms FROM bot_secrets
             WHERE bot_id = ?1 ORDER BY name",
        )?;
        let rows = st.query_map([bot.to_string()], |r| {
            Ok(BotSecret {
                name: r.get(0)?,
                purpose: r.get(1)?,
                scope: r.get(2)?,
                created_at_ms: r.get(3)?,
                updated_at_ms: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Referencias del llavero de los secretos de todos los bots, como mucho `limit` (las más
    /// recientes primero): para que la redacción los conozca desde el arranque.
    pub fn all_bot_secret_refs(&self, limit: usize) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT secret_ref FROM bot_secrets ORDER BY updated_at_ms DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Nombre y referencia del llavero de cada secreto de `bot`, por nombre.
    pub fn bot_secret_refs(&self, bot: BotId) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT name, secret_ref FROM bot_secrets WHERE bot_id = ?1 ORDER BY name",
        )?;
        let rows = st.query_map([bot.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Referencia del llavero del secreto `name` de `bot`, si lo tiene.
    pub fn bot_secret_ref(&self, bot: BotId, name: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT secret_ref FROM bot_secrets WHERE bot_id = ?1 AND name = ?2",
                params![bot.to_string(), name],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Guarda (o sustituye) el secreto `name` de `bot`. Al sustituirlo conserva la fecha de
    /// alta.
    pub fn upsert_bot_secret(
        &self,
        bot: BotId,
        secret: &BotSecret,
        secret_ref: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO bot_secrets
                 (bot_id, name, purpose, scope, secret_ref, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (bot_id, name) DO UPDATE SET
                 purpose = excluded.purpose, scope = excluded.scope,
                 secret_ref = excluded.secret_ref, updated_at_ms = excluded.updated_at_ms",
            params![
                bot.to_string(),
                secret.name,
                secret.purpose,
                secret.scope,
                secret_ref,
                secret.created_at_ms,
                secret.updated_at_ms
            ],
        )?;
        Ok(())
    }

    /// Olvida el secreto `name` de `bot`. Devuelve su referencia del llavero, si lo tenía.
    pub fn delete_bot_secret(&self, bot: BotId, name: &str) -> Result<Option<String>> {
        let reference = self.bot_secret_ref(bot, name)?;
        if reference.is_some() {
            self.conn.execute(
                "DELETE FROM bot_secrets WHERE bot_id = ?1 AND name = ?2",
                params![bot.to_string(), name],
            )?;
        }
        Ok(reference)
    }

    /// Olvida todos los secretos de `bot` (el bot se ha borrado). Devuelve sus referencias.
    pub fn delete_bot_secrets(&self, bot: BotId) -> Result<Vec<String>> {
        let refs = self
            .bot_secret_refs(bot)?
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        self.conn.execute(
            "DELETE FROM bot_secrets WHERE bot_id = ?1",
            [bot.to_string()],
        )?;
        Ok(refs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_list_and_delete() {
        let store = Store::open_in_memory().unwrap();
        let bot = store.create_bot("Agenda", "fake").unwrap();
        let mut s = BotSecret {
            name: "NOTION_TOKEN".into(),
            purpose: "leer tus notas".into(),
            scope: "notion.so".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        store.upsert_bot_secret(bot.id, &s, "ref-1").unwrap();
        s.purpose = "leer y escribir".into();
        s.created_at_ms = 5;
        s.updated_at_ms = 5;
        store.upsert_bot_secret(bot.id, &s, "ref-2").unwrap();
        let list = store.bot_secrets(bot.id).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].purpose, "leer y escribir");
        assert_eq!((list[0].created_at_ms, list[0].updated_at_ms), (1, 5));
        assert_eq!(
            store.bot_secret_ref(bot.id, "NOTION_TOKEN").unwrap(),
            Some("ref-2".into())
        );
        assert_eq!(
            store.delete_bot_secret(bot.id, "NOTION_TOKEN").unwrap(),
            Some("ref-2".into())
        );
        assert_eq!(
            store.delete_bot_secret(bot.id, "NOTION_TOKEN").unwrap(),
            None
        );
        store.upsert_bot_secret(bot.id, &s, "ref-3").unwrap();
        assert_eq!(store.delete_bot_secrets(bot.id).unwrap(), ["ref-3"]);
        assert!(store.bot_secrets(bot.id).unwrap().is_empty());
    }

    #[test]
    fn readings_add_up_and_old_ones_are_forgotten() {
        let store = Store::open_in_memory().unwrap();
        let (old, new) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        assert_eq!(store.reading(new).unwrap(), None);
        store.add_reading(old, 2, None, 1_000, 0).unwrap();
        store
            .add_reading(new, 4, Some("leyó una web"), 5_000, 0)
            .unwrap();
        // Suma lo leído y no pisa la primera razón.
        store
            .add_reading(new, 8, Some("otra"), 6_000, 2_000)
            .unwrap();
        assert_eq!(
            store.reading(new).unwrap(),
            Some((12, Some("leyó una web".into())))
        );
        assert_eq!(store.reading(old).unwrap(), None);
        // Sumar a una marca la renueva: no caduca mientras se siga usando.
        store.add_reading(new, 0x0400, None, 9_000, 0).unwrap();
        store.add_reading(old, 1, None, 9_500, 8_000).unwrap();
        assert_eq!(
            store.reading(new).unwrap(),
            Some((0x040c, Some("leyó una web".into())))
        );
    }

    #[test]
    fn turn_notices_keep_their_bot() {
        use omabot_proto::{Author, Message};
        let store = Store::open_in_memory().unwrap();
        let bot = store.create_bot("Agenda", "fake").unwrap();
        let ch = store.create_channel("pruebas").unwrap();
        let prompt = Message {
            id: uuid::Uuid::now_v7(),
            channel_id: ch.id,
            author: Author::Human,
            text: "hola".into(),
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
        store.insert_message(&prompt).unwrap();
        let notice = Message {
            id: uuid::Uuid::now_v7(),
            author: Author::System,
            text: "El turno terminó sin respuesta".into(),
            client_id: None,
            recipient_bot_id: None,
            in_reply_to: Some(prompt.id),
            replies_to: Some(vec![prompt.id]),
            created_at_ms: 2,
            ..prompt.clone()
        };
        store.insert_turn_notice(&notice, bot.id, None).unwrap();
        assert_eq!(store.turn_notice_bot(notice.id).unwrap(), Some(bot.id));
        assert_eq!(store.turn_notice_bot(prompt.id).unwrap(), None);
        // Se lee como un mensaje de sistema más.
        let back = store.get_message(notice.id).unwrap().unwrap();
        assert_eq!(back.author, Author::System);
        assert_eq!(back.in_reply_to, Some(prompt.id));
        assert_eq!(back.replies_to, Some(vec![prompt.id]));
        // De dónde venía el turno (#1665): nada hasta que se apunta, y solo en avisos.
        assert_eq!(store.turn_notice_origin(notice.id).unwrap(), None);
        store.set_turn_notice_origin(notice.id, "dato").unwrap();
        store.set_turn_notice_origin(prompt.id, "dato").unwrap();
        assert_eq!(
            store.turn_notice_origin(notice.id).unwrap().as_deref(),
            Some("dato")
        );
        assert_eq!(store.turn_notice_origin(prompt.id).unwrap(), None);
    }
}
