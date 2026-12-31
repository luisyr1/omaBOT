//! Bots diseñados en un chat y pendientes de que la persona los cree (#1771).

use omabot_proto::{Bot, BotDesign, BotSpec, Channel, ChannelId, PermissionRule};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use crate::{Result, Store, StoreError, parse_uuid};

/// Qué ha hecho [`Store::create_designed_bot`].
#[derive(Debug)]
pub enum Designed {
    Created(Box<Bot>, Box<Channel>),
    /// Ese diseño ya tenía su bot: no se ha tocado nada.
    Already(Box<Bot>),
}

impl Store {
    /// Guarda un diseño. Sustituye al que su autor tuviera sin crear; los creados se quedan.
    pub fn save_bot_design(&self, design: &BotDesign) -> Result<()> {
        let content = serde_json::to_string(design)?;
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM bot_designs WHERE bot_id = ?1 AND created_bot_id IS NULL",
            [design.bot_id.to_string()],
        )?;
        tx.execute(
            "INSERT INTO bot_designs (id, bot_id, channel_id, content, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                design.id.to_string(),
                design.bot_id.to_string(),
                design.channel_id.to_string(),
                content,
                design.created_at_ms
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Los diseños de un chat, del más antiguo al más reciente.
    pub fn bot_designs(&self, channel: ChannelId) -> Result<Vec<BotDesign>> {
        let mut stmt = self.conn.prepare(
            "SELECT content, created_bot_id FROM bot_designs WHERE channel_id = ?1
             ORDER BY created_at_ms, id",
        )?;
        let rows = stmt.query_map([channel.to_string()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        rows.map(|row| {
            let (content, created) = row?;
            let mut design: BotDesign = serde_json::from_str(&content)?;
            design.created_bot_id = created.as_deref().map(parse_uuid).transpose()?;
            Ok(design)
        })
        .collect()
    }

    /// El bot que ya salió de un diseño y sigue en el equipo.
    pub fn designed_bot(&self, design: Uuid) -> Result<Option<Bot>> {
        let id: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT created_bot_id FROM bot_designs WHERE id = ?1",
                [design.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        match id.flatten() {
            Some(id) => self.get_bot(parse_uuid(&id)?),
            None => Ok(None),
        }
    }

    /// Crea el bot de un diseño, con su canal y sus reglas, y lo apunta en la misma transacción:
    /// repetirlo devuelve el que ya se creó.
    pub fn create_designed_bot(
        &self,
        design: Uuid,
        spec: &BotSpec,
        rules: &[PermissionRule],
    ) -> Result<Designed> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let created: Option<Option<String>> = tx
            .query_row(
                "SELECT created_bot_id FROM bot_designs WHERE id = ?1",
                [design.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        match created {
            None => {
                return Err(StoreError::Rejected(
                    "Esta propuesta ya no vale: hay otra más reciente en el chat. Ábrela desde \
                     allí."
                        .into(),
                ));
            }
            Some(Some(id)) => {
                return self
                    .get_bot(parse_uuid(&id)?)?
                    .map(|bot| Designed::Already(Box::new(bot)))
                    .ok_or_else(|| {
                        StoreError::Rejected(
                            "El agente de esta propuesta ya se creó y después se retiró. Pide \
                             otra propuesta en el chat."
                                .into(),
                        )
                    });
            }
            Some(None) => {}
        }
        let (bot, channel) = self.insert_bot_with_channel(spec)?;
        if !rules.is_empty() {
            self.set_bot_permissions(bot.id, rules)?;
        }
        tx.execute(
            "UPDATE bot_designs SET created_bot_id = ?2 WHERE id = ?1",
            params![design.to_string(), bot.id.to_string()],
        )?;
        tx.commit()?;
        Ok(Designed::Created(Box::new(bot), Box::new(channel)))
    }

    /// Lo que se había leído para escribir los mensajes de un chat (ver [`Store::reading`]).
    pub fn channel_readings(&self, channel: ChannelId) -> Result<Vec<(u16, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT r.read, r.why FROM messages m JOIN readings r ON r.id = m.id
             WHERE m.channel_id = ?1",
        )?;
        let rows = stmt.query_map([channel.to_string()], |r| {
            Ok(((r.get::<_, i64>(0)? & 0xffff) as u16, r.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use omabot_proto::{BotDesignTest, BotDraft, MascotLook};

    use super::*;

    fn design(bot: &Bot, name: &str, at: i64) -> BotDesign {
        BotDesign {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: bot.channel_id.unwrap(),
            message_id: None,
            draft: BotDraft {
                name: name.into(),
                mascot: MascotLook::new("gota", "mixto", "#7aa2f7"),
                soul: "Tranquilo.".into(),
                instructions: "- Resume.".into(),
                engine: "default".into(),
                skills: vec![],
                permissions: vec![],
            },
            tests: vec![BotDesignTest {
                ask: "Resume esto".into(),
                expect: "Tres líneas".into(),
            }],
            discarded: 0,
            outside: vec![],
            created_at_ms: at,
            created_bot_id: None,
        }
    }

    #[test]
    fn a_new_design_replaces_the_open_one_and_each_creates_one_bot() {
        let store = Store::open_in_memory().unwrap();
        let (author, _) = store
            .create_bot_with_channel(&BotSpec::new("Autor"))
            .unwrap();
        let (channel, spec) = (author.channel_id.unwrap(), BotSpec::new("Nuevo"));
        let (old, new) = (design(&author, "Uno", 1), design(&author, "Dos", 2));
        store.save_bot_design(&old).unwrap();
        store.save_bot_design(&new).unwrap();
        assert_eq!(
            store.bot_designs(channel).unwrap(),
            std::slice::from_ref(&new)
        );
        assert!(matches!(
            store.create_designed_bot(old.id, &spec, &[]),
            Err(StoreError::Rejected(_))
        ));

        let Designed::Created(bot, _) = store.create_designed_bot(new.id, &spec, &[]).unwrap()
        else {
            panic!("se esperaba un bot nuevo")
        };
        // Repetirlo, aunque hayan cambiado los datos, devuelve el mismo.
        let again = store.create_designed_bot(new.id, &BotSpec::new("Otro"), &[]);
        assert!(matches!(again.unwrap(), Designed::Already(b) if b.id == bot.id));
        assert_eq!(store.list_bots().unwrap().len(), 2);

        // Otro diseño no borra el que ya se creó.
        let next = design(&author, "Tres", 3);
        store.save_bot_design(&next).unwrap();
        let list = store.bot_designs(channel).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].created_bot_id, Some(bot.id));
        assert_eq!(list[1], next);

        // Un nombre repetido no deja nada a medias.
        assert!(store.create_designed_bot(next.id, &spec, &[]).is_err());
        assert_eq!(store.bot_designs(channel).unwrap()[1], next);
        store.delete_bot(bot.id).unwrap();
        assert!(matches!(
            store.create_designed_bot(new.id, &spec, &[]),
            Err(StoreError::Rejected(_))
        ));
    }

    #[test]
    fn two_connections_create_one_bot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prueba.db");
        let store = Store::open(&path).unwrap();
        let (author, _) = store
            .create_bot_with_channel(&BotSpec::new("Autor"))
            .unwrap();
        let design = design(&author, "Uno", 1);
        store.save_bot_design(&design).unwrap();
        let ids: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let (path, id) = (&path, design.id);
                    scope.spawn(move || {
                        let store = Store::open(path).unwrap();
                        match store
                            .create_designed_bot(id, &BotSpec::new("Nuevo"), &[])
                            .unwrap()
                        {
                            Designed::Created(bot, _) | Designed::Already(bot) => bot.id,
                        }
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(ids.iter().all(|id| *id == ids[0]));
        assert_eq!(store.list_bots().unwrap().len(), 2);
    }

    #[test]
    fn readings_are_those_of_the_channel() {
        let store = Store::open_in_memory().unwrap();
        let (author, channel) = store
            .create_bot_with_channel(&BotSpec::new("Autor"))
            .unwrap();
        let id = Uuid::now_v7();
        store
            .insert_message(&omabot_proto::Message {
                id,
                channel_id: channel.id,
                author: omabot_proto::Author::Bot { bot_id: author.id },
                text: "Hola".into(),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: 1,
                attachments: vec![],
            })
            .unwrap();
        store.add_reading(id, 4, None, 1, 0).unwrap();
        store.add_reading(Uuid::now_v7(), 8, None, 1, 0).unwrap();
        assert_eq!(store.channel_readings(channel.id).unwrap(), [(4, None)]);
    }
}
