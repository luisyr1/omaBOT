//! Búsqueda de texto completo (#129): el índice FTS5 de `0025_search.sql`.
//!
//! Mensajes, tareas y rutinas los indexan los disparadores; la memoria de los bots y las
//! skills de la biblioteca, el daemon con [`Store::index_memory`] y [`Store::index_skills`]. Todo el texto que entra pasa por la función SQL
//! `omabot_index_text`, que es el filtro de [`Store::set_index_filter`] (la redacción de
//! secretos del daemon) o, sin filtro, el texto tal cual.

use std::sync::{Arc, RwLock};

use omabot_proto::{BotId, ChannelId, HIT_CLOSE, HIT_OPEN, Message, MessageId, SearchHitKind};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OptionalExtension, params};

use crate::{Result, Store, message_from_row};

/// Filtro que se aplica a todo texto antes de indexarlo (la redacción de secretos).
pub type IndexFilter = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Filtro compartido entre la conexión (la función SQL) y el store, que lo puede cambiar.
pub(crate) type SharedFilter = Arc<RwLock<Option<IndexFilter>>>;

/// Registra `omabot_index_text(texto)` en la conexión. Tiene que estar antes de aplicar las
/// migraciones: la 0025 la usa para indexar lo que ya había.
pub(crate) fn register(conn: &Connection, filter: &SharedFilter) -> rusqlite::Result<()> {
    let filter = filter.clone();
    conn.create_scalar_function(
        "omabot_index_text",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS,
        move |ctx| {
            let text: Option<String> = ctx.get(0)?;
            let text = text.unwrap_or_default();
            let f = filter.read().unwrap_or_else(|p| p.into_inner()).clone();
            Ok(match f {
                Some(f) => f(&text),
                None => text,
            })
        },
    )
}

/// Qué buscar y qué puede ver quien busca.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery<'a> {
    /// Expresión FTS5 (ver [`fts_query`]).
    pub fts: &'a str,
    /// Tipo de resultado (`None`: todos).
    pub kind: Option<SearchHitKind>,
    /// Si está, los mensajes solo de estos canales.
    pub channels: Option<&'a [ChannelId]>,
    /// Si está, la memoria solo de este bot, y las tareas y rutinas también salvo
    /// `all_work`.
    pub owner: Option<BotId>,
    /// Con `owner`, ve además todas las tareas y rutinas (un bot que coordina).
    pub all_work: bool,
    pub limit: usize,
}

/// Un resultado tal como sale del índice. Los fragmentos llevan las marcas
/// [`HIT_OPEN`]/[`HIT_CLOSE`] alrededor de las coincidencias.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredHit {
    pub kind: SearchHitKind,
    pub ref_id: String,
    pub channel_id: Option<String>,
    pub bot_id: Option<String>,
    pub author: Option<String>,
    /// Título (tareas y rutinas) sin marcas.
    pub title: String,
    /// Título con las coincidencias marcadas.
    pub title_marked: String,
    /// Fragmento del cuerpo con las coincidencias marcadas.
    pub snippet: String,
    pub created_at_ms: i64,
}

/// Una entrada de memoria para el índice.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryDoc {
    /// Id de la entrada en `MEMORY.md`.
    pub entry_id: String,
    pub text: String,
    pub created_at_ms: i64,
}

/// Una skill de la biblioteca para el índice (#412).
#[derive(Debug, Clone, PartialEq)]
pub struct SkillDoc {
    pub name: String,
    pub description: String,
    /// Cuerpo de `SKILL.md`.
    pub body: String,
    pub created_at_ms: i64,
}

/// Convierte lo que escribe una persona en una expresión FTS5 segura: cada palabra entre
/// comillas (todas tienen que aparecer), las de 2 letras o más también como prefijo
/// (`decid` encuentra «decidimos»), `"frase exacta"` tal cual y `-palabra` excluida. Los
/// operadores de FTS5 no se interpretan: no hay consulta que dé error de sintaxis. `None` si
/// no queda nada que buscar.
pub fn fts_query(input: &str) -> Option<String> {
    let mut include: Vec<String> = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    for (term, phrase, negated) in search_terms(input) {
        if !term.chars().any(char::is_alphanumeric) {
            continue;
        }
        let quoted = format!("\"{}\"", term.replace('"', "\"\""));
        let expr = if !phrase && term.chars().filter(|c| c.is_alphanumeric()).count() >= 2 {
            format!("{quoted}*")
        } else {
            quoted
        };
        if negated {
            exclude.push(expr);
        } else {
            include.push(expr);
        }
    }
    if include.is_empty() {
        return None;
    }
    let mut q = include.join(" AND ");
    for e in exclude {
        q.push_str(" NOT ");
        q.push_str(&e);
    }
    Some(q)
}

/// Partes de la búsqueda compartida: texto, frase entre comillas y exclusión.
pub fn search_terms(input: &str) -> impl Iterator<Item = (&str, bool, bool)> {
    let mut rest = input.trim();
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let negated = rest.starts_with('-') && rest.len() > 1;
        let body = if negated { &rest[1..] } else { rest };
        let (term, phrase, after) = if let Some(inner) = body.strip_prefix('"') {
            match inner.find('"') {
                Some(end) => (&inner[..end], true, &inner[end + 1..]),
                None => (inner, true, ""),
            }
        } else {
            let end = body.find(char::is_whitespace).unwrap_or(body.len());
            (&body[..end], false, &body[end..])
        };
        rest = after.trim_start();
        Some((term, phrase, negated))
    })
}

impl Store {
    /// Busca entradas de un único bot, por relevancia, en el índice compartido.
    pub fn search_memory_entries(
        &self,
        bot: BotId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<String>> {
        let Some(fts) = fts_query(query) else {
            return Ok(Vec::new());
        };
        Ok(self
            .search(&SearchQuery {
                fts: &fts,
                kind: Some(SearchHitKind::Memory),
                owner: Some(bot),
                limit,
                ..Default::default()
            })?
            .into_iter()
            .map(|hit| memory_entry_of(&hit.ref_id).to_owned())
            .collect())
    }

    /// Cambia el filtro que pasa todo texto antes de indexarlo (la redacción de secretos).
    /// Lo ya indexado no cambia: para eso, [`Store::rebuild_search_index`].
    pub fn set_index_filter(&self, filter: IndexFilter) {
        *self.index_filter.write().unwrap_or_else(|p| p.into_inner()) = Some(filter);
    }

    /// Busca en el índice. Del más relevante al menos (BM25, el título pesa el doble) y, a
    /// igual relevancia, del más reciente al más antiguo.
    pub fn search(&self, q: &SearchQuery<'_>) -> Result<Vec<StoredHit>> {
        let channels = q
            .channels
            .map(|c| serde_json::to_string(&c.iter().map(|c| c.to_string()).collect::<Vec<_>>()))
            .transpose()?;
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT d.kind, d.ref_id, d.channel_id, d.bot_id, d.author, d.title,
                    highlight(search_fts, 0, char({open}), char({close})),
                    snippet(search_fts, 1, char({open}), char({close}), '…', 24),
                    d.created_at_ms
             FROM search_fts JOIN search_docs d ON d.id = search_fts.rowid
             WHERE search_fts MATCH ?1
               AND (?2 IS NULL OR d.kind = ?2)
               AND (?3 IS NULL OR d.kind <> 'message'
                    OR d.channel_id IN (SELECT value FROM json_each(?3)))
               AND (?4 IS NULL OR d.kind = 'message' OR d.bot_id = ?4
                    OR (?5 AND d.kind IN ('task', 'routine')))
             ORDER BY bm25(search_fts, 2.0, 1.0), d.created_at_ms DESC
             LIMIT ?6",
            open = HIT_OPEN as u32,
            close = HIT_CLOSE as u32,
        ))?;
        let rows = st.query_map(
            params![
                q.fts,
                q.kind.map(SearchHitKind::as_str),
                channels,
                q.owner.map(|b| b.to_string()),
                q.all_work,
                q.limit as i64
            ],
            |r| {
                let kind: String = r.get(0)?;
                Ok((
                    kind,
                    StoredHit {
                        kind: SearchHitKind::Message,
                        ref_id: r.get(1)?,
                        channel_id: r.get(2)?,
                        bot_id: r.get(3)?,
                        author: r.get(4)?,
                        title: r.get(5)?,
                        title_marked: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                        snippet: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                        created_at_ms: r.get(8)?,
                    },
                ))
            },
        )?;
        let mut hits = Vec::new();
        for row in rows {
            let (kind, mut hit) = row?;
            let Some(kind) = SearchHitKind::parse(&kind) else {
                continue;
            };
            hit.kind = kind;
            hits.push(hit);
        }
        Ok(hits)
    }

    /// Sustituye en el índice las entradas de memoria de `bot` por `entries`.
    pub fn index_memory(&self, bot: BotId, entries: &[MemoryDoc]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM search_docs WHERE kind = 'memory' AND bot_id = ?1",
            [bot.to_string()],
        )?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO search_docs (kind, ref_id, bot_id, body, created_at_ms)
                 VALUES ('memory', ?1, ?2, omabot_index_text(?3), ?4)",
            )?;
            for e in entries {
                st.execute(params![
                    memory_ref(bot, &e.entry_id),
                    bot.to_string(),
                    e.text,
                    e.created_at_ms
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Sustituye en el índice todas las skills por `skills` (la biblioteca entera). Sin bot: un
    /// bot que busca (`owner`) no las ve.
    pub fn index_skills(&self, skills: &[SkillDoc]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM search_docs WHERE kind = 'skill'", [])?;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO search_docs (kind, ref_id, title, body, created_at_ms)
                 VALUES ('skill', ?1, ?1, omabot_index_text(?2), ?3)",
            )?;
            for s in skills {
                let body = if s.body.trim().is_empty() {
                    s.description.clone()
                } else {
                    format!("{}\n\n{}", s.description, s.body)
                };
                st.execute(params![s.name, body, s.created_at_ms])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Vuelve a construir el índice entero de mensajes, tareas y rutinas con el filtro
    /// actual (la memoria y las skills las vuelve a indexar el daemon). Devuelve cuántos documentos hay.
    pub fn rebuild_search_index(&self) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute_batch(
            "DELETE FROM search_docs WHERE kind IN ('message', 'task', 'routine');
             INSERT INTO search_docs (kind, ref_id, channel_id, bot_id, author, body, created_at_ms)
                 SELECT 'message', id, channel_id, bot_id, author_kind, omabot_index_text(text),
                        created_at_ms
                 FROM messages WHERE text <> '';
             INSERT INTO search_docs (kind, ref_id, bot_id, title, body, created_at_ms)
                 SELECT 'task', id, assigned_bot_id, omabot_index_text(title),
                        omabot_index_text(COALESCE(description, '')), created_at_ms
                 FROM tasks;
             INSERT INTO search_docs (kind, ref_id, bot_id, title, body, created_at_ms)
                 SELECT 'routine', id, bot_id, omabot_index_text(name),
                        omabot_index_text(instruction), created_at_ms
                 FROM routines;
             INSERT INTO search_fts (search_fts) VALUES ('rebuild');",
        )?;
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM search_docs", [], |r| r.get(0))?;
        tx.commit()?;
        Ok(n as usize)
    }

    /// El mensaje `id` con hasta `before` mensajes anteriores de su canal y los siguientes,
    /// hasta `max` en total, en orden cronológico y con sus adjuntos. `None` si no existe.
    pub fn messages_around(
        &self,
        id: MessageId,
        before: usize,
        max: usize,
    ) -> Result<Option<(ChannelId, Vec<Message>)>> {
        let channel: Option<String> = self
            .conn
            .query_row(
                "SELECT channel_id FROM messages WHERE id = ?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(channel) = channel else {
            return Ok(None);
        };
        let max = max.max(1);
        let before = before.min(max - 1);
        let mut st = self.conn.prepare_cached(
            "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, recipient_bot_id, replies_to, engine, model, notice_for
             FROM messages WHERE channel_id = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3",
        )?;
        let mut older: Vec<Message> = st
            .query_map(
                params![channel, id.to_string(), before as i64],
                message_from_row,
            )?
            .map(|r| r?)
            .collect::<Result<_>>()?;
        older.reverse();
        let mut st = self.conn.prepare_cached(
            "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, recipient_bot_id, replies_to, engine, model, notice_for
             FROM messages WHERE channel_id = ?1 AND id >= ?2 ORDER BY id LIMIT ?3",
        )?;
        let newer: Vec<Message> = st
            .query_map(
                params![channel, id.to_string(), (max - older.len()) as i64],
                message_from_row,
            )?
            .map(|r| r?)
            .collect::<Result<_>>()?;
        let mut messages = older;
        messages.extend(newer);
        for m in &mut messages {
            m.attachments = self.message_attachments(m.id)?;
        }
        let channel_id = crate::parse_uuid(&channel)?;
        Ok(Some((channel_id, messages)))
    }

    /// Canales cuyos mensajes puede ver `bot` (también los archivados): su canal directo y
    /// los del equipo de los que es miembro (o sin miembros: de todo el equipo).
    pub fn bot_visible_channels(&self, bot: BotId) -> Result<Vec<ChannelId>> {
        let me = bot.to_string();
        let mut st = self
            .conn
            .prepare_cached("SELECT id, bot_id, members FROM channels ORDER BY id")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, owner, members) = row?;
            let visible = match owner {
                Some(owner) => owner == me,
                None => {
                    let members: Vec<String> = serde_json::from_str(&members)?;
                    members.is_empty() || members.contains(&me)
                }
            };
            if visible {
                out.push(crate::parse_uuid(&id)?);
            }
        }
        Ok(out)
    }
}

/// `ref_id` de una entrada de memoria: los ids de entrada salen del contenido y pueden
/// repetirse entre bots.
pub fn memory_ref(bot: BotId, entry_id: &str) -> String {
    format!("{bot}:{entry_id}")
}

/// Id de la entrada a partir de su `ref_id` ([`memory_ref`]).
pub fn memory_entry_of(ref_id: &str) -> &str {
    ref_id.split_once(':').map_or(ref_id, |(_, e)| e)
}

#[cfg(test)]
mod tests;
