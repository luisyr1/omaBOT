//! Persistencia de listas completas de la bandeja de trabajo.

use omabot_proto::Message;
use omabot_proto::work_inbox::{Action, Failure, Inbox, Item, ItemRequest, Source};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::{Result, Store, StoreError, parse_uuid};

/// Qué ha hecho [`Store::request_work_inbox`].
#[derive(Debug, PartialEq)]
pub enum Asked {
    /// Petición nueva, con el mensaje que la lleva al bot ya guardado.
    New(Box<Message>),
    /// Esa tarea ya tenía una petición sin terminar: no se ha guardado nada.
    Already(Action),
}

/// Petición sin terminar, para retomarla al arrancar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub bot_id: Uuid,
    pub item_id: String,
    pub action: Action,
    pub turn_id: Uuid,
    pub message_id: Uuid,
}

/// ¿Tiene ya la tarea el estado pedido, o ha desaparecido de la lista?
fn fulfilled(request: &ItemRequest, items: &[Item]) -> bool {
    items
        .iter()
        .find(|item| item.id == request.item_id)
        .is_none_or(|item| item.state == request.action.wanted())
}

impl Store {
    /// Sustituye una lista en una transacción. El llamante valida y autoriza el lote.
    /// `turn`: el turno que publica. Quita lo que la persona había pedido y la lista ya trae; lo
    /// que aún espera a su turno sigue pedido. El `bool` dice si ha cambiado algo de lo que se ve.
    pub fn replace_work_inbox(
        &self,
        bot_id: Uuid,
        items: &[Item],
        turn: Option<Uuid>,
        now_ms: i64,
    ) -> Result<(i64, bool)> {
        self.replace_work_inbox_after_read(bot_id, items, turn, now_ms, || {})
    }

    fn replace_work_inbox_after_read(
        &self,
        bot_id: Uuid,
        items: &[Item],
        turn: Option<Uuid>,
        now_ms: i64,
        after_read: impl FnOnce(),
    ) -> Result<(i64, bool)> {
        let mut normalized = items.to_vec();
        normalized.sort_by(|a, b| a.id.cmp(&b.id));
        if normalized.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(StoreError::InvalidRequest(
                "identificadores duplicados".into(),
            ));
        }
        let json = serde_json::to_string(&normalized)?;
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT items_json, revision FROM work_inbox WHERE bot_id = ?1",
                [bot_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        after_read();
        let settled = self.settle_published(bot_id, &normalized, turn)?;
        if let Some((old, revision)) = &existing
            && old == &json
        {
            tx.commit()?;
            return Ok((*revision, settled));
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

    /// Dentro de la transacción de publicar: quita las peticiones cumplidas, las que ya tienen el
    /// estado pedido o cuya tarea no está. Las demás siguen como estaban: el turno que atiende una
    /// puede publicar otra vez antes de acabar, y una lista ajena a ella no borra por qué falló.
    /// Lo que aún espera a su turno tampoco se toca.
    fn settle_published(&self, bot_id: Uuid, items: &[Item], turn: Option<Uuid>) -> Result<bool> {
        let mut changed = false;
        for (request, asked_in) in self.requests_of(bot_id)? {
            let waiting = request.failure.is_none() && turn != Some(asked_in);
            if !waiting && fulfilled(&request, items) {
                self.remove_request(bot_id, &request.item_id)?;
                changed = true;
            }
        }
        Ok(changed)
    }

    fn remove_request(&self, bot_id: Uuid, item_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM work_inbox_requests WHERE bot_id = ?1 AND item_id = ?2",
            params![bot_id.to_string(), item_id],
        )?;
        Ok(())
    }

    /// Las peticiones de un bot, con el turno que atiende cada una.
    fn requests_of(&self, bot_id: Uuid) -> Result<Vec<(ItemRequest, Uuid)>> {
        let mut stmt = self.conn.prepare(
            "SELECT item_id, action, requested_at_ms, failure, turn_id FROM work_inbox_requests
             WHERE bot_id = ?1 ORDER BY item_id",
        )?;
        let rows = stmt.query_map([bot_id.to_string()], |r| {
            Ok((
                r.get(0)?,
                r.get::<_, String>(1)?,
                r.get(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (item_id, action, requested_at_ms, failure, turn) = row?;
            let request = ItemRequest {
                item_id,
                action: serde_json::from_str(&action)?,
                requested_at_ms,
                failure: failure.map(|f| serde_json::from_str(&f)).transpose()?,
            };
            Ok((request, parse_uuid(&turn)?))
        })
        .collect()
    }

    /// Apunta lo que la persona pide sobre una tarea de la última lista y guarda, a la vez, el
    /// mensaje que lo lleva al bot (`message`, a partir de la tarea publicada). Una tarea tiene
    /// como mucho una petición sin terminar; una que falló se puede repetir.
    pub fn request_work_inbox(
        &self,
        bot_id: Uuid,
        item_id: &str,
        action: Action,
        turn: Uuid,
        message: impl FnOnce(&Item) -> Message,
    ) -> Result<Asked> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let inbox = self.work_inbox_get(bot_id)?;
        let Some(item) = inbox
            .as_ref()
            .and_then(|inbox| inbox.items.iter().find(|item| item.id == item_id))
        else {
            return Err(StoreError::NotFound(
                "Esa tarea ya no está en la última lista del bot.".into(),
            ));
        };
        if let Some(open) = inbox.as_ref().and_then(|inbox| {
            inbox
                .requests
                .iter()
                .find(|r| r.item_id == item_id && r.failure.is_none())
        }) {
            return Ok(Asked::Already(open.action));
        }
        let message = message(item);
        Self::insert_message_in(&tx, &message)?;
        tx.execute(
            "INSERT OR REPLACE INTO work_inbox_requests
             (bot_id, item_id, action, turn_id, message_id, requested_at_ms, failure)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![
                bot_id.to_string(),
                item_id,
                serde_json::to_string(&action)?,
                turn.to_string(),
                message.id.to_string(),
                message.created_at_ms
            ],
        )?;
        tx.commit()?;
        Ok(Asked::New(Box::new(message)))
    }

    /// El turno `turn` del bot ha terminado. Si su petición sigue abierta, queda con el motivo, o
    /// se quita si la lista ya trae lo pedido. `false` si no había nada que cerrar.
    pub fn close_work_inbox_request(
        &self,
        bot_id: Uuid,
        turn: Uuid,
        failure: Failure,
    ) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some((request, _)) = self
            .requests_of(bot_id)?
            .into_iter()
            .find(|(request, asked_in)| *asked_in == turn && request.failure.is_none())
        else {
            return Ok(false);
        };
        let items = self
            .work_inbox_get(bot_id)?
            .map(|inbox| inbox.items)
            .unwrap_or_default();
        if fulfilled(&request, &items) {
            self.remove_request(bot_id, &request.item_id)?;
        } else {
            tx.execute(
                "UPDATE work_inbox_requests SET failure = ?3 WHERE bot_id = ?1 AND item_id = ?2",
                params![
                    bot_id.to_string(),
                    request.item_id,
                    serde_json::to_string(&failure)?
                ],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Peticiones sin terminar de los bots del equipo, por orden de llegada.
    pub fn open_work_inbox_requests(&self) -> Result<Vec<OpenRequest>> {
        let mut stmt = self.conn.prepare(
            "SELECT r.bot_id, r.turn_id, r.message_id, r.item_id, r.action FROM work_inbox_requests r
             JOIN bots b ON b.id = r.bot_id
             WHERE r.failure IS NULL AND b.deleted_at_ms IS NULL ORDER BY r.message_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (bot, turn, message, item_id, action) = row?;
            Ok(OpenRequest {
                bot_id: parse_uuid(&bot)?,
                item_id,
                action: serde_json::from_str(&action)?,
                turn_id: parse_uuid(&turn)?,
                message_id: parse_uuid(&message)?,
            })
        })
        .collect()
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
            let items: Vec<Item> = serde_json::from_str(&json)?;
            let requests = self
                .requests_of(bot_id)?
                .into_iter()
                .map(|(request, _)| request)
                .filter(|request| items.iter().any(|item| item.id == request.item_id))
                .collect();
            Ok(Inbox {
                bot_id,
                revision,
                updated_at_ms,
                items,
                requests,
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
            store.replace_work_inbox(first.id, &many, None, 10).unwrap(),
            (1, true)
        );
        let mut reversed = many.clone();
        reversed.reverse();
        assert_eq!(
            store
                .replace_work_inbox(first.id, &reversed, None, 20)
                .unwrap(),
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
                .replace_work_inbox(second.id, &[item("000")], None, 30)
                .unwrap(),
            (1, true)
        );
        assert!(
            store
                .replace_work_inbox(first.id, &[item("x"), item("x")], None, 40)
                .is_err()
        );
        assert_eq!(store.work_inbox_get(first.id).unwrap().unwrap().items, many);
        assert_eq!(
            store.replace_work_inbox(first.id, &[], None, 50).unwrap(),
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

    fn message(channel: Uuid) -> impl Fn(&Item) -> Message {
        move |item| Message {
            id: crate::new_id(),
            channel_id: channel,
            author: omabot_proto::Author::Human,
            text: format!("encargo de {}", item.id),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 7,
            attachments: vec![],
        }
    }

    /// #1777: una petición por tarea, solo de la lista de ese bot, y cerrada por quien la atiende.
    #[test]
    fn a_request_belongs_to_one_published_item_and_ends_with_its_turn() {
        let store = Store::open_in_memory().unwrap();
        let bot = store.create_bot("Uno", "fake").unwrap();
        let other = store.create_bot("Dos", "fake").unwrap();
        let channel = store.create_channel("general").unwrap().id;
        let messages = || store.recent_messages(channel, 50).unwrap().len();
        let publish =
            |items: &[Item], turn| store.replace_work_inbox(bot.id, items, turn, 10).unwrap();
        let ask = |bot: Uuid, id: &str, action, turn| {
            store.request_work_inbox(bot, id, action, turn, message(channel))
        };
        let failure = || {
            let inbox = store.work_inbox_get(bot.id).unwrap().unwrap();
            inbox.requests.iter().map(|r| r.failure).collect::<Vec<_>>()
        };
        publish(&[item("a"), item("b")], None);
        store
            .replace_work_inbox(other.id, &[item("z")], None, 10)
            .unwrap();

        // Un identificador inventado o de la lista de otro bot no deja ni petición ni mensaje.
        for id in ["inventado", "z", ""] {
            assert!(matches!(
                ask(bot.id, id, Action::Done, crate::new_id()),
                Err(StoreError::NotFound(_))
            ));
        }
        assert_eq!(messages(), 0);

        let turn = crate::new_id();
        assert!(matches!(
            ask(bot.id, "a", Action::Done, turn),
            Ok(Asked::New(_))
        ));
        assert_eq!(
            ask(bot.id, "a", Action::Waiting, crate::new_id()).unwrap(),
            Asked::Already(Action::Done)
        );
        assert_eq!(messages(), 1);
        assert_eq!(store.open_work_inbox_requests().unwrap()[0].turn_id, turn);

        // Publica otro turno, anterior al encargo: sigue pedido.
        assert_eq!(publish(&[item("a")], Some(crate::new_id())), (2, true));
        assert_eq!(failure(), [None]);
        // Publica el suyo sin el cambio: aún no ha terminado, así que sigue pedido y no admite otro.
        assert_eq!(publish(&[item("a")], Some(turn)), (2, false));
        assert_eq!(failure(), [None]);
        assert_eq!(
            ask(bot.id, "a", Action::Done, crate::new_id()).unwrap(),
            Asked::Already(Action::Done)
        );
        let close = |turn, why| store.close_work_inbox_request(bot.id, turn, why).unwrap();
        assert!(!close(crate::new_id(), Failure::Failed));
        assert!(close(turn, Failure::Unchanged));
        assert!(!close(turn, Failure::Failed), "ya estaba cerrada");
        assert_eq!(failure(), [Some(Failure::Unchanged)]);
        // Una lista que no la cambia no borra el motivo; repetirla, sí.
        assert_eq!(publish(&[item("a"), item("b")], None), (3, true));
        assert_eq!(publish(&[item("a"), item("b")], None), (3, false));
        assert_eq!(failure(), [Some(Failure::Unchanged)]);
        let again = crate::new_id();
        assert!(matches!(
            ask(bot.id, "a", Action::Done, again),
            Ok(Asked::New(_))
        ));
        assert_eq!(failure(), [None]);
        let state = |state| {
            let mut item = item("a");
            item.state = state;
            item
        };
        assert_eq!(publish(&[state(State::Resolved)], Some(again)), (4, true));
        assert!(failure().is_empty());

        // El motivo también se quita al llegar al estado pedido o al desaparecer la tarea.
        for last in [vec![state(State::Waiting)], vec![item("b")]] {
            publish(&[item("a")], None);
            let lost = crate::new_id();
            ask(bot.id, "a", Action::Waiting, lost).unwrap();
            assert!(close(lost, Failure::Stopped));
            assert_eq!(failure(), [Some(Failure::Stopped)]);
            assert!(store.open_work_inbox_requests().unwrap().is_empty());
            assert!(publish(&last, None).1);
            assert!(failure().is_empty());
        }
        // Lo consiguió otra publicación mientras esperaba: al acabar no hay nada que reprochar.
        publish(&[item("a")], None);
        let late = crate::new_id();
        ask(bot.id, "a", Action::Done, late).unwrap();
        publish(&[state(State::Resolved)], Some(crate::new_id()));
        assert_eq!(failure(), [None]);
        assert!(close(late, Failure::Unfinished));
        assert!(failure().is_empty());
        publish(&[item("b")], None);
        assert!(ask(bot.id, "a", Action::Done, crate::new_id()).is_err());
    }

    #[test]
    fn replacement_keeps_its_snapshot_while_another_connection_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let bot = store.create_bot("Uno", "fake").unwrap();
        assert_eq!(
            store
                .replace_work_inbox(bot.id, &[item("old")], None, 10)
                .unwrap(),
            (1, true)
        );

        let writer = rusqlite::Connection::open(dir.path().join(crate::DB_FILE)).unwrap();
        writer.busy_timeout(std::time::Duration::ZERO).unwrap();
        let mut competing_write = None;
        assert_eq!(
            store
                .replace_work_inbox_after_read(bot.id, &[item("new")], None, 20, || {
                    competing_write = Some(writer.execute(
                        "INSERT INTO daemon_settings (key, value) VALUES ('prueba-contencion-bandeja', 'ok')",
                        [],
                    ));
                })
                .unwrap(),
            (2, true)
        );
        assert!(matches!(
            competing_write.unwrap(),
            Err(rusqlite::Error::SqliteFailure(code, _))
                if code.code == rusqlite::ErrorCode::DatabaseBusy
        ));
        let inbox = store.work_inbox_get(bot.id).unwrap().unwrap();
        assert_eq!(inbox.revision, 2);
        assert_eq!(inbox.updated_at_ms, 20);
        assert_eq!(inbox.items, vec![item("new")]);
    }
}
