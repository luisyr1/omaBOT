//! Borradores de lo que un bot enviaría en nombre de la persona (#346).

use omabot_proto::{BotId, Draft, DraftId, DraftKind, DraftState, TurnOrigin};
use rusqlite::{OptionalExtension, params};

use crate::{Result, RowResult, Store, StoreError, parse_uuid};

const DRAFT_COLS: &str = "id, bot_id, kind, target, title, body, payload, state, origin, result, \
                          created_at_ms, decided_at_ms";

impl Store {
    pub fn insert_draft(&self, d: &Draft) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO drafts ({DRAFT_COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                d.id.to_string(),
                d.bot_id.to_string(),
                d.kind.as_str(),
                d.target,
                d.title,
                d.body,
                serde_json::to_string(&d.payload)?,
                d.state.as_str(),
                d.origin.map(|o| o.as_str()),
                d.result,
                d.created_at_ms,
                d.decided_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn get_draft(&self, id: DraftId) -> Result<Option<Draft>> {
        self.conn
            .query_row(
                &format!("SELECT {DRAFT_COLS} FROM drafts WHERE id = ?1"),
                [id.to_string()],
                draft_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Borradores abiertos (pendientes o fallidos) o todos, del más antiguo al más nuevo.
    pub fn list_drafts(&self, open_only: bool) -> Result<Vec<Draft>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {DRAFT_COLS} FROM drafts \
             WHERE (?1 = 0 OR state IN ('pending', 'failed')) ORDER BY created_at_ms, id"
        ))?;
        let rows = st.query_map(params![open_only], draft_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Borradores abiertos de un bot.
    pub fn open_drafts(&self, bot: BotId) -> Result<usize> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM drafts WHERE bot_id = ?1 AND state IN ('pending', 'failed')",
            [bot.to_string()],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    /// Cambia el estado de un borrador abierto (con el título y el texto con que se envió, si
    /// se dan). `None` si no existe o ya estaba cerrado.
    pub fn decide_draft(
        &self,
        id: DraftId,
        state: DraftState,
        reviewed: Option<(&str, &str)>,
        result: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<Draft>> {
        let n = match reviewed {
            Some((title, body)) => self.conn.execute(
                "UPDATE drafts SET state = ?2, result = ?3, decided_at_ms = ?4, title = ?5, \
                 body = ?6 WHERE id = ?1 AND state IN ('pending', 'failed')",
                params![id.to_string(), state.as_str(), result, now_ms, title, body],
            )?,
            None => self.conn.execute(
                "UPDATE drafts SET state = ?2, result = ?3, decided_at_ms = ?4 \
                 WHERE id = ?1 AND state IN ('pending', 'failed')",
                params![id.to_string(), state.as_str(), result, now_ms],
            )?,
        };
        if n == 0 {
            return Ok(None);
        }
        self.get_draft(id)
    }
}

fn draft_from_row(r: &rusqlite::Row<'_>) -> RowResult<Draft> {
    let id: String = r.get(0)?;
    let bot_id: String = r.get(1)?;
    let kind: String = r.get(2)?;
    let target: String = r.get(3)?;
    let title: String = r.get(4)?;
    let body: String = r.get(5)?;
    let payload: String = r.get(6)?;
    let state: String = r.get(7)?;
    let origin: Option<String> = r.get(8)?;
    let result: Option<String> = r.get(9)?;
    let created_at_ms: i64 = r.get(10)?;
    let decided_at_ms: Option<i64> = r.get(11)?;
    Ok((|| {
        Ok(Draft {
            id: parse_uuid(&id)?,
            bot_id: parse_uuid(&bot_id)?,
            kind: DraftKind::parse(&kind)
                .ok_or_else(|| StoreError::Corrupt(format!("tipo de borrador: {kind}")))?,
            target,
            title,
            body,
            payload: serde_json::from_str(&payload)?,
            state: DraftState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de borrador: {state}")))?,
            origin: origin.as_deref().and_then(TurnOrigin::parse),
            result,
            created_at_ms,
            decided_at_ms,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn drafts_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Vigía", "fake").unwrap();
        let d = Draft {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            kind: DraftKind::Issue,
            target: "ana/web".into(),
            title: "Arreglar el menú".into(),
            body: "Cuerpo".into(),
            payload: serde_json::json!({"repo": "ana/web", "labels": ["bug"]}),
            state: DraftState::Pending,
            origin: Some(TurnOrigin::Routine),
            result: None,
            created_at_ms: 10,
            decided_at_ms: None,
        };
        s.insert_draft(&d).unwrap();
        assert_eq!(s.get_draft(d.id).unwrap().as_ref(), Some(&d));
        assert_eq!(s.open_drafts(bot.id).unwrap(), 1);
        // Falla al enviar: sigue abierto.
        let failed = s
            .decide_draft(d.id, DraftState::Failed, None, Some("sin red"), 20)
            .unwrap()
            .unwrap();
        assert_eq!(failed.state, DraftState::Failed);
        assert_eq!(s.list_drafts(true).unwrap().len(), 1);
        // Se envía con el texto revisado.
        let sent = s
            .decide_draft(
                d.id,
                DraftState::Sent,
                Some(("Arreglar el menú lateral", "Cuerpo revisado")),
                Some("https://forja.example/ana/web/issues/3"),
                30,
            )
            .unwrap()
            .unwrap();
        assert_eq!(sent.body, "Cuerpo revisado");
        assert_eq!(sent.title, "Arreglar el menú lateral");
        assert_eq!(sent.decided_at_ms, Some(30));
        // Ya cerrado: no se puede volver a decidir.
        assert!(
            s.decide_draft(d.id, DraftState::Discarded, None, None, 40)
                .unwrap()
                .is_none()
        );
        assert!(s.list_drafts(true).unwrap().is_empty());
        assert_eq!(s.list_drafts(false).unwrap().len(), 1);
        assert_eq!(s.open_drafts(bot.id).unwrap(), 0);
    }
}
