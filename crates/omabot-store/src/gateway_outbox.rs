//! Persistencia de la bandeja de salida de pasarelas (#217).

use omabot_proto::{GatewayKind, QuestionId};
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

pub struct GatewayDelivery {
    pub id: i64,
    pub chat: String,
    pub payload: String,
    pub attempts: u32,
}

pub enum GatewayDeliveryOutcome<'a> {
    RetryAt(i64),
    Sent {
        message_ref: &'a str,
        question: Option<QuestionId>,
    },
    Failed,
    Uncertain,
    Cancelled,
}

impl Store {
    /// Una operación puede generar varios envíos. Se registran juntos antes de tocar la red.
    pub fn enqueue_gateway_deliveries(
        &self,
        gateway: GatewayKind,
        chat: &str,
        batch: &[(String, String)],
        now: i64,
    ) -> Result<()> {
        let Some((first, _)) = batch.first() else {
            return Ok(());
        };
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let known: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM gateway_outbox
             WHERE gateway = ?1 AND chat_id = ?2 AND delivery_key = ?3)",
            params![gateway.as_str(), chat, first],
            |r| r.get(0),
        )?;
        if known {
            return Ok(());
        }
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO gateway_outbox (gateway, chat_id, delivery_key, payload, next_at_ms)
                 SELECT ?1, ?2, ?3, ?4, ?5 WHERE EXISTS (
                     SELECT 1 FROM gateway_chats WHERE gateway = ?1 AND chat_id = ?2)
                 ON CONFLICT (gateway, chat_id, delivery_key) DO NOTHING",
            )?;
            for (key, payload) in batch {
                insert.execute(params![gateway.as_str(), chat, key, payload, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Al cambiar de credencial no se heredan envíos de la cuenta anterior.
    pub fn clear_gateway_deliveries(&self, gateway: GatewayKind, circuit_key: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM gateway_outbox WHERE gateway = ?1",
            [gateway.as_str()],
        )?;
        if gateway == GatewayKind::Telegram {
            tx.execute(
                "DELETE FROM daemon_settings WHERE key GLOB 'gateway.telegram.avisos.*.grupo'",
                [],
            )?;
        }
        self.put_setting(circuit_key, "")?;
        tx.commit()?;
        Ok(())
    }

    /// Primera entrega elegible en cada chat, con el mismo orden que `claim_gateway_delivery`.
    /// Un mensaje posterior no adelanta el reintento de la cabecera de su chat.
    pub fn next_gateway_delivery(
        &self,
        gateway: GatewayKind,
        dm_only: bool,
    ) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MIN(next_at_ms) FROM gateway_outbox WHERE id IN (
                 SELECT MIN(d.id) FROM gateway_outbox d JOIN gateway_chats c USING (gateway, chat_id)
                 WHERE d.gateway = ?1 AND d.state = 'pending' AND (NOT ?2 OR c.kind = 'direct')
                 GROUP BY d.chat_id
             )",
            params![gateway.as_str(), dm_only],
            |r| r.get(0),
        )?)
    }

    /// Solo un consumidor por pasarela. Reclama de forma duradera antes del efecto remoto.
    /// No adelanta mensajes en el mismo chat mientras su cabecera espera un reintento.
    pub fn claim_gateway_delivery(
        &self,
        gateway: GatewayKind,
        now: i64,
        dm_only: bool,
    ) -> Result<Option<GatewayDelivery>> {
        Ok(self.conn.query_row(
            "UPDATE gateway_outbox SET state = 'sending', attempts = attempts + 1
             WHERE id = (
                 SELECT d.id FROM gateway_outbox d
                 JOIN gateway_chats c USING (gateway, chat_id)
                 WHERE d.gateway = ?1 AND d.state = 'pending' AND d.next_at_ms <= ?2
                   AND (NOT ?3 OR c.kind = 'direct')
                   AND NOT EXISTS (
                     SELECT 1 FROM gateway_outbox older WHERE older.gateway = d.gateway
                       AND older.chat_id = d.chat_id AND older.state = 'pending' AND older.id < d.id)
                 ORDER BY d.next_at_ms, d.id LIMIT 1
             )
             RETURNING id, chat_id, payload, attempts",
            params![gateway.as_str(), now, dm_only],
            |r| Ok(GatewayDelivery {
                id: r.get(0)?,
                chat: r.get(1)?,
                payload: r.get(2)?,
                attempts: r.get(3)?,
            }),
        ).optional()?)
    }

    /// Una caída tras reclamar puede haber tenido efecto remoto: nunca reenviar a ciegas.
    pub fn recover_gateway_deliveries(&self, gateway: GatewayKind, now: i64) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        if gateway == GatewayKind::Telegram {
            // Una edición con destino y cuerpo ya fijados es repetible.
            tx.execute(
                "UPDATE gateway_outbox SET state = 'pending', next_at_ms = ?2,
                 payload = CASE WHEN message_ref IS NOT NULL AND json_valid(payload)
                     THEN json_set(payload, '$.DigestEdit.uncertain', json('true'))
                     ELSE payload END
                 WHERE gateway = ?1 AND state = 'sending' AND (
                    message_ref IS NOT NULL OR delivery_key LIKE 'corte-avisos:%'
                    OR CASE WHEN json_valid(payload) THEN json_type(payload, '$.Notice') IS NOT NULL ELSE 0 END
                 )",
                params![gateway.as_str(), now],
            )?;
            tx.execute(
                "DELETE FROM daemon_settings WHERE key IN (
                    SELECT 'gateway.telegram.avisos.' || c.paired_at_ms || '.' || c.chat_id || '.grupo'
                    FROM gateway_outbox d JOIN gateway_chats c USING (gateway, chat_id)
                    WHERE d.gateway = ?1 AND d.state = 'sending'
                )",
                [gateway.as_str()],
            )?;
        }
        let incidents = tx.execute(
            "UPDATE gateway_outbox SET state = 'uncertain', payload = NULL, next_at_ms = ?2
             WHERE gateway = ?1 AND state = 'sending'",
            params![gateway.as_str(), now],
        )? > 0;
        tx.commit()?;
        Ok(incidents)
    }

    /// Fija el destino y el texto de una edición antes de tocar la red.
    pub fn stage_telegram_delivery(
        &self,
        id: i64,
        attempt: u32,
        message_ref: Option<&str>,
        payload: &str,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE gateway_outbox SET message_ref = ?3, payload = ?4
             WHERE id = ?1 AND attempts = ?2 AND state = 'sending' AND gateway = 'telegram'",
            params![id, attempt, message_ref, payload],
        )? == 1)
    }

    /// Una edición rechazada sin efecto puede volver como aviso nuevo. Se
    /// olvida la cabecera anterior en la misma transacción que reencola.
    pub fn replace_telegram_edit(
        &self,
        id: i64,
        attempt: u32,
        payload: &str,
        now: i64,
        group_key: Option<&str>,
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE gateway_outbox SET state = 'pending', message_ref = NULL,
                 payload = ?3, next_at_ms = ?4
             WHERE id = ?1 AND attempts = ?2 AND state = 'sending' AND gateway = 'telegram'",
            params![id, attempt, payload, now],
        )?;
        if changed != 0
            && let Some(key) = group_key
        {
            self.put_setting(key, "")?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish_gateway_delivery(
        &self,
        id: i64,
        attempt: u32,
        now: i64,
        outcome: GatewayDeliveryOutcome<'_>,
        circuit_setting: Option<(&str, &str)>,
    ) -> Result<bool> {
        self.finish_gateway_delivery_with_group(id, attempt, now, outcome, circuit_setting, None)
    }

    pub fn finish_gateway_delivery_with_group(
        &self,
        id: i64,
        attempt: u32,
        now: i64,
        outcome: GatewayDeliveryOutcome<'_>,
        circuit_setting: Option<(&str, &str)>,
        group_setting: Option<(&str, &str)>,
    ) -> Result<bool> {
        let (state, at, message_ref, question) = match outcome {
            GatewayDeliveryOutcome::RetryAt(at) => ("pending", at, None, None),
            GatewayDeliveryOutcome::Sent {
                message_ref,
                question,
            } => ("sent", now, Some(message_ref), question),
            GatewayDeliveryOutcome::Failed => ("failed", now, None, None),
            GatewayDeliveryOutcome::Uncertain => ("uncertain", now, None, None),
            GatewayDeliveryOutcome::Cancelled => ("cancelled", now, None, None),
        };
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE gateway_outbox
             SET state = ?2, next_at_ms = ?3,
                 message_ref = CASE WHEN ?2 = 'pending' THEN message_ref ELSE ?4 END,
                 payload = CASE WHEN ?2 = 'pending' THEN payload ELSE NULL END
             WHERE id = ?1 AND state = 'sending' AND attempts = ?5",
            params![id, state, at, message_ref, attempt],
        )?;
        // Si esta confirmación ya no corresponde al envío reclamado, tampoco
        // puede registrar una tarjeta ni modificar el circuito.
        if changed == 0 {
            return Ok(false);
        }
        if let Some(q) = question {
            tx.execute(
                "INSERT INTO gateway_cards (gateway, chat_id, question_id, message_ref, created_at_ms)
                 SELECT gateway, chat_id, ?2, message_ref, ?3 FROM gateway_outbox WHERE id = ?1
                 ON CONFLICT (gateway, chat_id, question_id) DO UPDATE
                   SET message_ref = excluded.message_ref, created_at_ms = excluded.created_at_ms",
                params![id, q.to_string(), now],
            )?;
        }
        if let Some((key, json)) = circuit_setting {
            self.put_setting(key, json)?;
        }
        if let Some((key, json)) = group_setting {
            self.put_setting(key, json)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Incidencias recientes para la bandeja, sin texto ni identificadores remotos.
    pub fn gateway_delivery_incidents(
        &self,
        gateway: GatewayKind,
        since: i64,
    ) -> Result<(u32, u32, i64)> {
        Ok(self.conn.query_row(
            "SELECT count(CASE WHEN state = 'failed' THEN 1 END),
                    count(CASE WHEN state = 'uncertain' THEN 1 END),
                    coalesce(min(next_at_ms), 0)
             FROM gateway_outbox WHERE gateway = ?1 AND state IN ('failed', 'uncertain')
               AND next_at_ms >= ?2",
            params![gateway.as_str(), since],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    }
}
