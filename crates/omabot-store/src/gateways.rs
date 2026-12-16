//! Pasarelas de chat externas (#137): chats emparejados, rechazos y tarjetas de preguntas
//! (migración 0033). La configuración y el token no pasan por aquí: la configuración va en
//! `daemon_settings` y el token, solo en el llavero.

use omabot_proto::{
    GatewayChat, GatewayChatKind, GatewayKind, GatewayRejection, MAX_GATEWAY_REJECTIONS, QuestionId,
};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store, StoreError, parse_uuid};

fn chat_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Result<GatewayChat>> {
    let bot: Option<String> = r.get(5)?;
    let kind: String = r.get(3)?;
    let chat = GatewayChat {
        chat_id: r.get(0)?,
        user_id: r.get(1)?,
        name: r.get(2)?,
        kind: GatewayChatKind::parse(&kind).unwrap_or_default(),
        paired_at_ms: r.get(4)?,
        bot_id: None,
        brief: r.get::<_, i64>(6)? != 0,
        last_seen_ms: r.get(7)?,
    };
    Ok(match bot.as_deref().map(parse_uuid).transpose() {
        Ok(bot_id) => Ok(GatewayChat { bot_id, ..chat }),
        Err(e) => Err(e),
    })
}

const CHAT_COLUMNS: &str =
    "chat_id, user_id, name, kind, paired_at_ms, bot_id, brief, last_seen_ms";

impl Store {
    /// Chats emparejados de una pasarela, del más antiguo al más nuevo.
    pub fn gateway_chats(&self, gateway: GatewayKind) -> Result<Vec<GatewayChat>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {CHAT_COLUMNS} FROM gateway_chats WHERE gateway = ?1 ORDER BY paired_at_ms"
        ))?;
        let rows = st.query_map([gateway.as_str()], chat_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn gateway_chat(&self, gateway: GatewayKind, chat_id: &str) -> Result<Option<GatewayChat>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {CHAT_COLUMNS} FROM gateway_chats WHERE gateway = ?1 AND chat_id = ?2"
                ),
                params![gateway.as_str(), chat_id],
                chat_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Empareja un chat (o lo vuelve a emparejar con otra persona, conservando sus ajustes).
    pub fn pair_gateway_chat(&self, gateway: GatewayKind, chat: &GatewayChat) -> Result<()> {
        self.conn.execute(
            "INSERT INTO gateway_chats (gateway, chat_id, user_id, name, kind, paired_at_ms,
                 bot_id, brief, last_seen_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (gateway, chat_id) DO UPDATE SET user_id = excluded.user_id,
                 name = excluded.name, kind = excluded.kind, paired_at_ms = excluded.paired_at_ms,
                 last_seen_ms = excluded.last_seen_ms",
            params![
                gateway.as_str(),
                chat.chat_id,
                chat.user_id,
                chat.name,
                chat.kind.as_str(),
                chat.paired_at_ms,
                chat.bot_id.map(|b| b.to_string()),
                chat.brief as i64,
                chat.last_seen_ms,
            ],
        )?;
        // Quien se empareja deja de contar como rechazado.
        self.conn.execute(
            "DELETE FROM gateway_rejections WHERE gateway = ?1 AND sender_id = ?2",
            params![gateway.as_str(), chat.user_id],
        )?;
        Ok(())
    }

    /// Quita un chat emparejado y sus tarjetas. Devuelve si existía.
    pub fn unpair_gateway_chat(&self, gateway: GatewayKind, chat_id: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        if gateway == GatewayKind::Telegram {
            tx.execute(
                "DELETE FROM daemon_settings WHERE key IN (
                    SELECT 'gateway.telegram.avisos.' || paired_at_ms || '.' || chat_id || '.grupo'
                    FROM gateway_chats WHERE gateway = ?1 AND chat_id = ?2
                    UNION ALL
                    SELECT 'gateway.telegram.avisos.' || paired_at_ms || '.' || chat_id || '.modo'
                    FROM gateway_chats WHERE gateway = ?1 AND chat_id = ?2
                )",
                params![gateway.as_str(), chat_id],
            )?;
        }
        tx.execute(
            "DELETE FROM gateway_cards WHERE gateway = ?1 AND chat_id = ?2",
            params![gateway.as_str(), chat_id],
        )?;
        let n = tx.execute(
            "DELETE FROM gateway_chats WHERE gateway = ?1 AND chat_id = ?2",
            params![gateway.as_str(), chat_id],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Borra todo lo de una pasarela: chats, rechazos y tarjetas.
    pub fn forget_gateway(&self, gateway: GatewayKind) -> Result<()> {
        if gateway == GatewayKind::Telegram {
            self.conn.execute(
                "DELETE FROM daemon_settings WHERE key GLOB 'gateway.telegram.avisos.*'",
                [],
            )?;
        }
        for table in ["gateway_cards", "gateway_chats", "gateway_rejections"] {
            self.conn.execute(
                &format!("DELETE FROM {table} WHERE gateway = ?1"),
                [gateway.as_str()],
            )?;
        }
        Ok(())
    }

    /// Bot con el que habla un chat (`None`: el principal).
    pub fn set_gateway_chat_bot(
        &self,
        gateway: GatewayKind,
        chat_id: &str,
        bot: Option<omabot_proto::BotId>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE gateway_chats SET bot_id = ?3 WHERE gateway = ?1 AND chat_id = ?2",
            params![gateway.as_str(), chat_id, bot.map(|b| b.to_string())],
        )?;
        Ok(())
    }

    pub fn set_gateway_chat_brief(
        &self,
        gateway: GatewayKind,
        chat_id: &str,
        brief: bool,
    ) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE gateway_chats SET brief = ?3 WHERE gateway = ?1 AND chat_id = ?2",
            params![gateway.as_str(), chat_id, brief as i64],
        )?;
        if n == 0 {
            return Err(StoreError::Corrupt(format!("no hay ningún chat {chat_id}")));
        }
        Ok(())
    }

    /// Apunta que a un chat ya se le mandó el parte de `day`. Devuelve `false` si ya lo tenía.
    pub fn mark_gateway_brief(
        &self,
        gateway: GatewayKind,
        chat_id: &str,
        day: &str,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE gateway_chats SET brief_day = ?3
             WHERE gateway = ?1 AND chat_id = ?2 AND (brief_day IS NULL OR brief_day <> ?3)",
            params![gateway.as_str(), chat_id, day],
        )?;
        Ok(n > 0)
    }

    pub fn touch_gateway_chat(
        &self,
        gateway: GatewayKind,
        chat_id: &str,
        at_ms: i64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE gateway_chats SET last_seen_ms = ?3 WHERE gateway = ?1 AND chat_id = ?2",
            params![gateway.as_str(), chat_id, at_ms],
        )?;
        Ok(())
    }

    /// Cuenta un rechazo de `sender_id` (sin texto). Conserva solo los
    /// [`MAX_GATEWAY_REJECTIONS`] remitentes más recientes.
    pub fn record_gateway_rejection(
        &self,
        gateway: GatewayKind,
        rejection: &GatewayRejection,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO gateway_rejections (gateway, sender_id, name, chat_kind, reason, count,
                 first_at_ms, last_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6)
             ON CONFLICT (gateway, sender_id) DO UPDATE SET name = excluded.name,
                 chat_kind = excluded.chat_kind, reason = excluded.reason,
                 count = gateway_rejections.count + 1, last_at_ms = excluded.last_at_ms",
            params![
                gateway.as_str(),
                rejection.sender_id,
                rejection.name,
                rejection.chat_kind.as_str(),
                rejection.reason,
                rejection.last_at_ms,
            ],
        )?;
        self.conn.execute(
            "DELETE FROM gateway_rejections WHERE gateway = ?1 AND sender_id NOT IN (
                 SELECT sender_id FROM gateway_rejections WHERE gateway = ?1
                 ORDER BY last_at_ms DESC LIMIT ?2)",
            params![gateway.as_str(), MAX_GATEWAY_REJECTIONS as i64],
        )?;
        Ok(())
    }

    /// Remitentes rechazados, del más reciente al más antiguo.
    pub fn gateway_rejections(&self, gateway: GatewayKind) -> Result<Vec<GatewayRejection>> {
        let mut st = self.conn.prepare_cached(
            "SELECT sender_id, name, chat_kind, reason, count, first_at_ms, last_at_ms
             FROM gateway_rejections WHERE gateway = ?1 ORDER BY last_at_ms DESC LIMIT ?2",
        )?;
        let rows = st.query_map(
            params![gateway.as_str(), MAX_GATEWAY_REJECTIONS as i64],
            |r| {
                let kind: String = r.get(2)?;
                Ok(GatewayRejection {
                    sender_id: r.get(0)?,
                    name: r.get(1)?,
                    chat_kind: GatewayChatKind::parse(&kind).unwrap_or_default(),
                    reason: r.get(3)?,
                    count: r.get::<_, i64>(4)?.clamp(0, u32::MAX as i64) as u32,
                    first_at_ms: r.get(5)?,
                    last_at_ms: r.get(6)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Apunta el mensaje del servicio que lleva la tarjeta de una pregunta en un chat.
    pub fn put_gateway_card(
        &self,
        gateway: GatewayKind,
        chat_id: &str,
        question: QuestionId,
        message_ref: &str,
        at_ms: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO gateway_cards (gateway, chat_id, question_id, message_ref, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (gateway, chat_id, question_id) DO UPDATE
                 SET message_ref = excluded.message_ref, created_at_ms = excluded.created_at_ms",
            params![
                gateway.as_str(),
                chat_id,
                question.to_string(),
                message_ref,
                at_ms
            ],
        )?;
        Ok(())
    }

    /// Tarjetas de una pregunta: `(chat, mensaje)`.
    pub fn gateway_cards_of(
        &self,
        gateway: GatewayKind,
        question: QuestionId,
    ) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT chat_id, message_ref FROM gateway_cards WHERE gateway = ?1 AND question_id = ?2",
        )?;
        let rows = st.query_map(params![gateway.as_str(), question.to_string()], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Pregunta cuya tarjeta es el mensaje `message_ref` del chat.
    pub fn gateway_card_question(
        &self,
        gateway: GatewayKind,
        chat_id: &str,
        message_ref: &str,
    ) -> Result<Option<QuestionId>> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT question_id FROM gateway_cards
                 WHERE gateway = ?1 AND chat_id = ?2 AND message_ref = ?3",
                params![gateway.as_str(), chat_id, message_ref],
                |r| r.get(0),
            )
            .optional()?;
        id.as_deref().map(parse_uuid).transpose()
    }

    pub fn delete_gateway_cards(&self, gateway: GatewayKind, question: QuestionId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM gateway_cards WHERE gateway = ?1 AND question_id = ?2",
            params![gateway.as_str(), question.to_string()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str) -> GatewayChat {
        GatewayChat {
            chat_id: id.into(),
            user_id: format!("u{id}"),
            name: "Persona de prueba".into(),
            kind: GatewayChatKind::Direct,
            paired_at_ms: 10,
            bot_id: None,
            brief: false,
            last_seen_ms: None,
        }
    }

    #[test]
    fn chats_pair_update_and_unpair() {
        let s = Store::open_in_memory().unwrap();
        let tg = GatewayKind::Telegram;
        assert!(s.gateway_chats(tg).unwrap().is_empty());
        s.pair_gateway_chat(tg, &chat("1")).unwrap();
        let bot = uuid::Uuid::now_v7();
        s.set_gateway_chat_bot(tg, "1", Some(bot)).unwrap();
        s.set_gateway_chat_brief(tg, "1", true).unwrap();
        // Volver a emparejar conserva el bot y el parte.
        s.pair_gateway_chat(tg, &chat("1")).unwrap();
        let c = s.gateway_chat(tg, "1").unwrap().unwrap();
        assert_eq!((c.bot_id, c.brief), (Some(bot), true));
        assert!(s.mark_gateway_brief(tg, "1", "2026-12-05").unwrap());
        assert!(!s.mark_gateway_brief(tg, "1", "2026-12-05").unwrap());
        assert!(s.mark_gateway_brief(tg, "1", "2026-12-06").unwrap());
        assert!(s.set_gateway_chat_brief(tg, "9", true).is_err());
        let q = uuid::Uuid::now_v7();
        s.put_gateway_card(tg, "1", q, "77", 1).unwrap();
        assert_eq!(s.gateway_card_question(tg, "1", "77").unwrap(), Some(q));
        assert_eq!(
            s.gateway_cards_of(tg, q).unwrap(),
            vec![("1".to_owned(), "77".to_owned())]
        );
        assert!(s.unpair_gateway_chat(tg, "1").unwrap());
        assert!(!s.unpair_gateway_chat(tg, "1").unwrap());
        assert!(s.gateway_cards_of(tg, q).unwrap().is_empty());
    }

    #[test]
    fn rejections_are_counted_and_capped() {
        let s = Store::open_in_memory().unwrap();
        let tg = GatewayKind::Telegram;
        let r = |id: &str, at| GatewayRejection {
            sender_id: id.into(),
            name: String::new(),
            chat_kind: GatewayChatKind::Direct,
            reason: "sin emparejar".into(),
            count: 1,
            first_at_ms: at,
            last_at_ms: at,
        };
        s.record_gateway_rejection(tg, &r("a", 1)).unwrap();
        s.record_gateway_rejection(tg, &r("a", 5)).unwrap();
        let list = s.gateway_rejections(tg).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].count, list[0].first_at_ms, list[0].last_at_ms),
            (2, 1, 5)
        );
        for i in 0..(MAX_GATEWAY_REJECTIONS + 5) {
            s.record_gateway_rejection(tg, &r(&format!("x{i}"), 10 + i as i64))
                .unwrap();
        }
        let list = s.gateway_rejections(tg).unwrap();
        assert_eq!(list.len(), MAX_GATEWAY_REJECTIONS);
        assert_eq!(
            list[0].sender_id,
            format!("x{}", MAX_GATEWAY_REJECTIONS + 4)
        );
        // Emparejarse borra el rechazo de esa persona.
        let mut c = chat("2");
        c.user_id = list[0].sender_id.clone();
        s.pair_gateway_chat(tg, &c).unwrap();
        assert_eq!(
            s.gateway_rejections(tg).unwrap().len(),
            MAX_GATEWAY_REJECTIONS - 1
        );
        s.forget_gateway(tg).unwrap();
        assert!(s.gateway_chats(tg).unwrap().is_empty());
        assert!(s.gateway_rejections(tg).unwrap().is_empty());
    }
}
