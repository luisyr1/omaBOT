//! Rondas y sugerencias (#219).

use omabot_proto::{
    BotId, RoundConfig, RoundOutcome, Suggestion, SuggestionId, SuggestionKind, SuggestionState,
};
use rusqlite::{OptionalExtension, params};

use crate::{Result, RowResult, Store, StoreError, parse_uuid};

/// Fila de `bot_rounds`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredRound {
    /// `None`: la de fábrica.
    pub config: Option<RoundConfig>,
    /// Claves de las señales vistas en la última comprobación.
    pub signal_keys: Vec<String>,
    pub last_check_ms: Option<i64>,
    pub last_run_ms: Option<i64>,
    pub last_outcome: Option<RoundOutcome>,
    pub last_note: Option<String>,
}

const SUGGESTION_COLS: &str = "id, bot_id, kind, title, detail, target_bot_id, task_id, state, \
                               from_round, result, created_at_ms, decided_at_ms, payload";

impl Store {
    pub fn get_round(&self, bot: BotId) -> Result<Option<StoredRound>> {
        self.conn
            .query_row(
                "SELECT config, signal_keys, last_check_ms, last_run_ms, last_outcome, last_note \
                 FROM bot_rounds WHERE bot_id = ?1",
                [bot.to_string()],
                |r| {
                    let config: Option<String> = r.get(0)?;
                    let keys: Option<String> = r.get(1)?;
                    let outcome: Option<String> = r.get(4)?;
                    Ok((config, keys, r.get(2)?, r.get(3)?, outcome, r.get(5)?))
                },
            )
            .optional()?
            .map(|(config, keys, check, run, outcome, note)| {
                Ok(StoredRound {
                    config: config.as_deref().map(serde_json::from_str).transpose()?,
                    signal_keys: keys
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()?
                        .unwrap_or_default(),
                    last_check_ms: check,
                    last_run_ms: run,
                    last_outcome: outcome.as_deref().and_then(RoundOutcome::parse),
                    last_note: note,
                })
            })
            .transpose()
    }

    /// Guarda la fila entera de las rondas de un bot.
    /// Rondas que se quedaron en marcha (`last_outcome = running`), con su estado.
    pub fn running_rounds(&self) -> Result<Vec<(BotId, StoredRound)>> {
        let ids: Vec<String> = {
            let mut st = self
                .conn
                .prepare_cached("SELECT bot_id FROM bot_rounds WHERE last_outcome = 'running'")?;
            st.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            let Ok(bot) = id.parse::<BotId>() else {
                continue;
            };
            if let Some(r) = self.get_round(bot)? {
                out.push((bot, r));
            }
        }
        Ok(out)
    }

    pub fn put_round(&self, bot: BotId, r: &StoredRound) -> Result<()> {
        self.conn.execute(
            "INSERT INTO bot_rounds (bot_id, config, signal_keys, last_check_ms, last_run_ms, \
                 last_outcome, last_note) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (bot_id) DO UPDATE SET config = ?2, signal_keys = ?3, \
                 last_check_ms = ?4, last_run_ms = ?5, last_outcome = ?6, last_note = ?7",
            params![
                bot.to_string(),
                r.config.as_ref().map(serde_json::to_string).transpose()?,
                serde_json::to_string(&r.signal_keys)?,
                r.last_check_ms,
                r.last_run_ms,
                r.last_outcome.map(RoundOutcome::as_str),
                r.last_note
            ],
        )?;
        Ok(())
    }

    pub fn insert_suggestion(&self, s: &Suggestion, dedupe_key: &str) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO suggestions ({SUGGESTION_COLS}, dedupe_key) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"
            ),
            params![
                s.id.to_string(),
                s.bot_id.to_string(),
                s.kind.as_str(),
                s.title,
                s.detail,
                s.target_bot_id.map(|b| b.to_string()),
                s.task_id.map(|t| t.to_string()),
                s.state.as_str(),
                s.from_round,
                s.result,
                s.created_at_ms,
                s.decided_at_ms,
                match s.kind {
                    SuggestionKind::Memory => s.memory.as_ref().map(serde_json::to_string),
                    SuggestionKind::Nudge if s.resume_task => Some(serde_json::to_string(&true)),
                    _ => s.skill.as_ref().map(serde_json::to_string),
                }
                .transpose()?,
                dedupe_key
            ],
        )?;
        Ok(())
    }

    pub fn get_suggestion(&self, id: SuggestionId) -> Result<Option<Suggestion>> {
        self.conn
            .query_row(
                &format!("SELECT {SUGGESTION_COLS} FROM suggestions WHERE id = ?1"),
                [id.to_string()],
                suggestion_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Sugerencias pendientes (o todas), de la más antigua a la más nueva.
    pub fn list_suggestions(&self, pending_only: bool) -> Result<Vec<Suggestion>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {SUGGESTION_COLS} FROM suggestions \
             WHERE (?1 = 0 OR state = 'pending') ORDER BY created_at_ms, id"
        ))?;
        let rows = st.query_map(params![pending_only], suggestion_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Sugerencias de `bot` con la misma clave creadas desde `since_ms`, de la más nueva a la
    /// más antigua.
    pub fn suggestions_with_key(
        &self,
        bot: BotId,
        dedupe_key: &str,
        since_ms: i64,
    ) -> Result<Vec<Suggestion>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {SUGGESTION_COLS} FROM suggestions \
             WHERE bot_id = ?1 AND dedupe_key = ?2 AND created_at_ms >= ?3 \
             ORDER BY created_at_ms DESC, id DESC"
        ))?;
        let rows = st.query_map(
            params![bot.to_string(), dedupe_key, since_ms],
            suggestion_from_row,
        )?;
        rows.map(|r| r?).collect()
    }

    pub fn pending_suggestions(&self, bot: BotId) -> Result<usize> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM suggestions WHERE bot_id = ?1 AND state = 'pending'",
            [bot.to_string()],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    /// Decide una sugerencia si sigue pendiente. `None` si no existe o ya estaba decidida.
    pub fn decide_suggestion(
        &self,
        id: SuggestionId,
        state: SuggestionState,
        result: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<Suggestion>> {
        let n = self.conn.execute(
            "UPDATE suggestions SET state = ?2, result = ?3, decided_at_ms = ?4 \
             WHERE id = ?1 AND state = 'pending'",
            params![id.to_string(), state.as_str(), result, now_ms],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_suggestion(id)
    }

    /// Ids de las pendientes creadas antes de `before_ms` (para caducarlas).
    pub fn stale_suggestions(&self, before_ms: i64) -> Result<Vec<SuggestionId>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id FROM suggestions WHERE state = 'pending' AND created_at_ms < ?1",
        )?;
        let rows = st.query_map([before_ms], |r| r.get::<_, String>(0))?;
        rows.map(|r| parse_uuid(&r?)).collect()
    }
}

fn suggestion_from_row(r: &rusqlite::Row<'_>) -> RowResult<Suggestion> {
    let id: String = r.get(0)?;
    let bot_id: String = r.get(1)?;
    let kind: String = r.get(2)?;
    let title: String = r.get(3)?;
    let detail: String = r.get(4)?;
    let target: Option<String> = r.get(5)?;
    let task: Option<String> = r.get(6)?;
    let state: String = r.get(7)?;
    let from_round: bool = r.get(8)?;
    let result: Option<String> = r.get(9)?;
    let created_at_ms: i64 = r.get(10)?;
    let decided_at_ms: Option<i64> = r.get(11)?;
    let payload: Option<String> = r.get(12)?;
    Ok((|| {
        let kind = SuggestionKind::parse(&kind)
            .ok_or_else(|| StoreError::Corrupt(format!("tipo de sugerencia: {kind}")))?;
        // `payload` depende del tipo de tarjeta: skill, memoria o marca de retomar.
        let memory = payload
            .as_deref()
            .filter(|_| kind == SuggestionKind::Memory);
        let skill = payload.as_deref().filter(|_| kind == SuggestionKind::Skill);
        let resume_task = kind == SuggestionKind::Nudge
            && payload
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or(false);
        Ok(Suggestion {
            id: parse_uuid(&id)?,
            bot_id: parse_uuid(&bot_id)?,
            kind,
            title,
            detail,
            target_bot_id: target.as_deref().map(parse_uuid).transpose()?,
            task_id: task.as_deref().map(parse_uuid).transpose()?,
            resume_task,
            state: SuggestionState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de sugerencia: {state}")))?,
            from_round,
            result,
            created_at_ms,
            decided_at_ms,
            skill: skill.map(serde_json::from_str).transpose()?,
            memory: memory.map(serde_json::from_str).transpose()?,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn rounds_and_suggestions_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Coordi", "fake").unwrap();
        assert_eq!(s.get_round(bot.id).unwrap(), None);
        let mut r = StoredRound {
            signal_keys: vec!["task_failed:x".into()],
            last_check_ms: Some(10),
            last_outcome: Some(RoundOutcome::Quiet),
            ..Default::default()
        };
        s.put_round(bot.id, &r).unwrap();
        assert_eq!(s.get_round(bot.id).unwrap().as_ref(), Some(&r));
        r.config = Some(RoundConfig::defaults_for(false));
        r.last_outcome = Some(RoundOutcome::Posted);
        s.put_round(bot.id, &r).unwrap();
        assert_eq!(s.get_round(bot.id).unwrap(), Some(r));

        let sug = Suggestion {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            kind: SuggestionKind::FollowUp,
            title: "Recordar el PR".into(),
            detail: "Lleva dos días esperando.".into(),
            target_bot_id: None,
            task_id: None,
            resume_task: false,
            state: SuggestionState::Pending,
            from_round: true,
            created_at_ms: 100,
            decided_at_ms: None,
            result: None,
            skill: None,
            memory: None,
        };
        s.insert_suggestion(&sug, "follow_up::recordar el pr")
            .unwrap();
        assert_eq!(s.get_suggestion(sug.id).unwrap().as_ref(), Some(&sug));
        assert_eq!(s.pending_suggestions(bot.id).unwrap(), 1);
        assert_eq!(
            s.suggestions_with_key(bot.id, "follow_up::recordar el pr", 50)
                .unwrap()
                .len(),
            1
        );
        assert!(
            s.suggestions_with_key(bot.id, "follow_up::recordar el pr", 101)
                .unwrap()
                .is_empty()
        );
        assert_eq!(s.stale_suggestions(101).unwrap(), vec![sug.id]);
        let d = s
            .decide_suggestion(sug.id, SuggestionState::Rejected, None, 200)
            .unwrap()
            .unwrap();
        assert_eq!(d.state, SuggestionState::Rejected);
        assert_eq!(d.decided_at_ms, Some(200));
        assert!(
            s.decide_suggestion(sug.id, SuggestionState::Accepted, None, 300)
                .unwrap()
                .is_none()
        );
        assert!(s.list_suggestions(true).unwrap().is_empty());
        assert_eq!(s.list_suggestions(false).unwrap().len(), 1);

        // Una propuesta de skill (#190) guarda la skill entera.
        let skill = Suggestion {
            id: Uuid::now_v7(),
            kind: SuggestionKind::Skill,
            skill: Some(omabot_proto::SkillDraft {
                name: "informe-semanal".into(),
                description: "Cómo preparo el informe".into(),
                body: "1. Reunir.\n2. Resumir.".into(),
                replaces: false,
                previous: None,
            }),
            ..sug
        };
        s.insert_suggestion(&skill, "skill::informe-semanal")
            .unwrap();
        assert_eq!(s.get_suggestion(skill.id).unwrap(), Some(skill.clone()));

        // Una propuesta de ordenado de la memoria (#374) guarda la propuesta, no una skill.
        let tidy = Suggestion {
            id: Uuid::now_v7(),
            kind: SuggestionKind::Memory,
            skill: None,
            memory: Some(Box::new(omabot_proto::MemoryTidyDraft {
                base_hash: "abc".into(),
                changes: vec![],
                summary: "Nada".into(),
                dropped: vec!["x".into()],
                engine: "fake".into(),
                entries_before: 3,
                entries_after: 3,
            })),
            ..skill.clone()
        };
        s.insert_suggestion(&tidy, "memory:abc").unwrap();
        assert_eq!(s.get_suggestion(tidy.id).unwrap(), Some(tidy));
    }
}
