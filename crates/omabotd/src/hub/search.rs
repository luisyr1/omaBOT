//! Búsqueda de texto completo (#129): `search`, `list_messages_around` y el índice de la
//! memoria de los bots y de las skills de la biblioteca (#412).
//!
//! El índice (FTS5, `omabot_store::search`) lo mantienen los disparadores para mensajes,
//! tareas y rutinas. La memoria vive en `MEMORY.md`, así que la indexa el daemon: al cambiarla
//! (app o herramientas), al arrancar y, antes de cada búsqueda, la de cualquier bot cuyo
//! fichero haya cambiado por fuera. Las skills, igual: viven en sus carpetas, así que se indexan
//! al arrancar y antes de cada búsqueda si la biblioteca ha cambiado (huella de nombre,
//! descripción y cuerpo de todas). Todo lo que entra pasa antes por la redacción de secretos
//! ([`index_filter`]).
//!
//! Quién ve qué: la persona (app y CLI), todo. Un bot (`session_search`), los mensajes de los
//! canales que puede ver (su directo y los del equipo de los que es miembro), su propia
//! memoria y sus tareas y rutinas; si coordina, todas las tareas y rutinas. Las skills solo las
//! ve la persona: un bot lee las suyas con `skill_read`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use omabot_proto::{
    Author, BOT_FILE_MEMORY, Bot, BotId, CAP_COORDINATION, ChannelId, DEFAULT_HISTORY_LIMIT,
    DEFAULT_SEARCH_LIMIT, ErrorCode, HIT_OPEN, MAX_HISTORY_LIMIT, MAX_SEARCH_LIMIT,
    MAX_SEARCH_QUERY_CHARS, Message, MessageId, Reply, SearchHit, SearchHitKind, SearchScope,
    now_ms, parse_snippet,
};
use omabot_store::{
    IndexFilter, MemoryDoc, SearchQuery, SkillDoc, StoredHit, fts_query, memory_entry_of,
};

use super::{Failure, Hub, bad, lock, not_found};
use crate::memory;

/// Filtro del índice de búsqueda: la redacción de secretos del proceso (patrones, secretos
/// del llavero y tokens vivos de todos los hubs).
pub(crate) fn index_filter() -> IndexFilter {
    Arc::new(|text: &str| crate::redact::redact_process(text).into_owned())
}

fn hash_text(content: &str) -> u64 {
    let mut h = DefaultHasher::new();
    content.hash(&mut h);
    h.finish()
}

/// Quién busca.
#[derive(Clone, Copy)]
pub(crate) enum Viewer<'a> {
    /// La persona: lo ve todo.
    Person,
    /// Un bot: solo lo suyo y sus canales.
    Bot(&'a Bot),
}

/// Lo que pide una búsqueda.
pub(crate) struct SearchArgs<'a> {
    pub query: &'a str,
    pub scope: SearchScope,
    pub limit: Option<u32>,
    pub channel: Option<&'a str>,
}

impl Hub {
    /// `search` de la app y la CLI.
    pub(super) fn search_request(&self, args: SearchArgs<'_>) -> Result<Reply, Failure> {
        let (hits, took_ms) = self.search(args, Viewer::Person)?;
        Ok(Reply::SearchResults { hits, took_ms })
    }

    /// Busca en el índice con lo que puede ver `viewer`. Devuelve los resultados y lo que
    /// tardó la consulta (ms).
    pub(crate) fn search(
        &self,
        args: SearchArgs<'_>,
        viewer: Viewer<'_>,
    ) -> Result<(Vec<SearchHit>, u32), Failure> {
        let query = args.query.trim();
        if query.chars().count() > MAX_SEARCH_QUERY_CHARS {
            return Err(bad(format!(
                "la búsqueda es demasiado larga (máximo {MAX_SEARCH_QUERY_CHARS} caracteres)"
            )));
        }
        let Some(fts) = fts_query(query) else {
            return Ok((Vec::new(), 0));
        };
        let limit = args
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT) as usize;
        let mut kind = args.scope.kind();
        let started = Instant::now();
        if matches!(kind, None | Some(SearchHitKind::Memory)) {
            self.sync_memory_index();
        }
        if matches!(viewer, Viewer::Person) && matches!(kind, None | Some(SearchHitKind::Skill)) {
            self.sync_skill_index();
        }
        let visible = match viewer {
            Viewer::Person => None,
            Viewer::Bot(bot) => Some(self.dbx(|s| s.bot_visible_channels(bot.id))?),
        };
        let only: Vec<ChannelId>;
        let channels = match args.channel.map(str::trim).filter(|c| !c.is_empty()) {
            Some(reference) => {
                let ch = self
                    .dbx(|s| s.find_channel(reference))?
                    .ok_or_else(|| not_found(format!("no existe el canal {reference}")))?;
                if visible.as_ref().is_some_and(|v| !v.contains(&ch.id)) {
                    return Err((
                        ErrorCode::Forbidden,
                        format!("no eres miembro de #{}: no puedes buscar en él", ch.name),
                    ));
                }
                match kind {
                    None | Some(SearchHitKind::Message) => kind = Some(SearchHitKind::Message),
                    Some(_) => {
                        return Err(bad(
                            "con un canal solo se buscan mensajes (scope messages o all)",
                        ));
                    }
                }
                only = vec![ch.id];
                Some(only.as_slice())
            }
            None => visible.as_deref(),
        };
        let (owner, all_work) = match viewer {
            Viewer::Person => (None, false),
            Viewer::Bot(bot) => (
                Some(bot.id),
                bot.capabilities.iter().any(|c| c == CAP_COORDINATION),
            ),
        };
        let stored = self.dbx(|s| {
            s.search(&SearchQuery {
                fts: &fts,
                kind,
                channels,
                owner,
                all_work,
                limit,
            })
        })?;
        let took_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        let hits: Vec<SearchHit> = stored.into_iter().filter_map(to_hit).collect();
        tracing::debug!(
            n = hits.len(),
            took_ms,
            scope = args.scope.as_str(),
            "búsqueda"
        );
        Ok((hits, took_ms))
    }

    /// `list_messages_around`: el mensaje con los de antes y después, para saltar a él.
    pub(super) fn messages_around_request(
        &self,
        message_id: MessageId,
        before: Option<u32>,
    ) -> Result<Reply, Failure> {
        let before = before
            .unwrap_or(DEFAULT_HISTORY_LIMIT)
            .min(MAX_HISTORY_LIMIT) as usize;
        let (channel_id, messages) = self
            .dbx(|s| s.messages_around(message_id, before, MAX_HISTORY_LIMIT as usize))?
            .ok_or_else(|| not_found(format!("no existe el mensaje {message_id}")))?;
        Ok(Reply::Messages {
            channel_id,
            messages,
            active_replies: None,
        })
    }

    /// Mensajes alrededor de `message_id` para un bot: `window` antes y después, si el canal
    /// es uno de los que ve.
    pub(crate) fn messages_around_for_bot(
        &self,
        bot: &Bot,
        message_id: MessageId,
        window: usize,
    ) -> Result<(ChannelId, Vec<Message>), Failure> {
        let found = self.dbx(|s| s.messages_around(message_id, window, window * 2 + 1))?;
        let visible = self.dbx(|s| s.bot_visible_channels(bot.id))?;
        match found {
            Some((channel, messages)) if visible.contains(&channel) => Ok((channel, messages)),
            // Si existe pero no lo puede ver, lo mismo que si no existiera.
            _ => Err(not_found(format!(
                "no hay ningún mensaje {message_id} en tus canales"
            ))),
        }
    }

    /// Vuelve a indexar la memoria de `bot_id` si su `MEMORY.md` ha cambiado desde la última
    /// vez (o siempre, con `force`).
    pub(crate) fn reindex_memory(&self, bot_id: BotId, force: bool) {
        let file = match self.identity.bot_file(bot_id, BOT_FILE_MEMORY) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(bot = %bot_id, "no se pudo leer la memoria para indexarla: {e}");
                return;
            }
        };
        let digest = hash_text(&file.content);
        if !force && lock(&self.memory_index).get(&bot_id) == Some(&digest) {
            return;
        }
        let entries = memory::to_proto(&memory::parse(&file.content));
        if let Err(e) = self.with_memory_index(bot_id, digest, &entries, force, |_| Ok(())) {
            tracing::warn!(bot = %bot_id, "no se pudo indexar la memoria: {e}");
        }
    }

    /// Actualiza desde la misma foto que usa el llamante y no permite otro refresco
    /// entre la actualización y la consulta.
    fn with_memory_index<T>(
        &self,
        bot_id: BotId,
        digest: u64,
        entries: &[omabot_proto::MemoryEntry],
        force: bool,
        query: impl FnOnce(&omabot_store::Store) -> omabot_store::Result<T>,
    ) -> omabot_store::Result<T> {
        let mut index = lock(&self.memory_index);
        self.db(|s| {
            if force || index.get(&bot_id) != Some(&digest) {
                let now = now_ms();
                let docs: Vec<_> = entries
                    .iter()
                    .map(|e| MemoryDoc {
                        created_at_ms: e.date.as_deref().and_then(date_ms).unwrap_or(now),
                        entry_id: e.id.clone(),
                        text: e.text.clone(),
                    })
                    .collect();
                s.index_memory(bot_id, &docs)?;
                index.insert(bot_id, digest);
            }
            query(s)
        })
    }

    pub(super) fn rank_memory_snapshot(
        &self,
        bot_id: BotId,
        content: &str,
        entries: &[omabot_proto::MemoryEntry],
        query: &str,
    ) -> Result<Vec<String>, Failure> {
        self.with_memory_index(bot_id, hash_text(content), entries, false, |store| {
            store.search_memory_entries(bot_id, query, entries.len())
        })
        .map_err(|error| {
            tracing::warn!(bot = %bot_id, "falló la consulta al índice de memoria: {error}");
            (
                ErrorCode::Internal,
                "No se pudo consultar el índice de memoria.".into(),
            )
        })
    }

    /// Indexa la memoria de los bots activos cuyo fichero ha cambiado.
    pub(crate) fn sync_memory_index(&self) {
        let bots = match self.db(|s| s.list_bots()) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("no se pudo leer el equipo para indexar la memoria: {e}");
                return;
            }
        };
        for b in bots {
            self.reindex_memory(b.id, false);
        }
    }
}

impl Hub {
    /// Vuelve a indexar las skills de la biblioteca si alguna ha cambiado desde la última vez
    /// (nombre, descripción o cuerpo).
    pub(crate) fn sync_skill_index(&self) {
        let mut docs: Vec<SkillDoc> = Vec::new();
        let mut h = DefaultHasher::new();
        for info in self.skills.list() {
            let Ok(detail) = self.skills.get(&info.name) else {
                continue;
            };
            info.name.hash(&mut h);
            info.description.hash(&mut h);
            detail.body.hash(&mut h);
            docs.push(SkillDoc {
                created_at_ms: skill_mtime_ms(&info.path),
                name: info.name,
                description: info.description,
                body: detail.body,
            });
        }
        let digest = h.finish();
        if *lock(&self.skill_index) == Some(digest) {
            return;
        }
        match self.db(|s| s.index_skills(&docs)) {
            Ok(()) => *lock(&self.skill_index) = Some(digest),
            Err(e) => tracing::warn!("no se pudieron indexar las skills: {e}"),
        }
    }
}

/// Cuándo cambió por última vez el `SKILL.md` de una skill (ms; 0 si no se sabe).
fn skill_mtime_ms(dir: &str) -> i64 {
    std::fs::metadata(std::path::Path::new(dir).join("SKILL.md"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

/// `AAAA-MM-DD` → medianoche UTC en ms.
fn date_ms(date: &str) -> Option<i64> {
    let d: jiff::civil::Date = date.trim().parse().ok()?;
    d.to_datetime(jiff::civil::Time::midnight())
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()
        .map(|z| z.timestamp().as_millisecond())
}

/// Del resultado del store al del protocolo. Una fila con ids rotos se descarta.
fn to_hit(h: StoredHit) -> Option<SearchHit> {
    let uuid = |s: &str| s.parse().ok();
    let bot_id = h.bot_id.as_deref().and_then(uuid);
    let body_hit = h.snippet.contains(HIT_OPEN);
    let snippet = if body_hit || !h.title_marked.contains(HIT_OPEN) {
        parse_snippet(&h.snippet)
    } else {
        parse_snippet(&h.title_marked)
    };
    let title = (!h.title.is_empty()).then(|| h.title.clone());
    let mut hit = SearchHit {
        kind: h.kind,
        channel_id: None,
        message_id: None,
        task_id: None,
        routine_id: None,
        memory_entry_id: None,
        skill_name: None,
        bot_id,
        author: None,
        title: None,
        snippet,
        created_at_ms: h.created_at_ms,
    };
    match h.kind {
        SearchHitKind::Message => {
            hit.message_id = Some(uuid(&h.ref_id)?);
            hit.channel_id = Some(uuid(h.channel_id.as_deref()?)?);
            hit.author = Some(match (h.author.as_deref(), bot_id) {
                (Some("bot"), Some(bot_id)) => Author::Bot { bot_id },
                (Some("system"), _) => Author::System,
                _ => Author::Human,
            });
        }
        SearchHitKind::Memory => {
            hit.memory_entry_id = Some(memory_entry_of(&h.ref_id).to_owned());
        }
        SearchHitKind::Task => {
            hit.task_id = Some(uuid(&h.ref_id)?);
            hit.title = title;
        }
        SearchHitKind::Routine => {
            hit.routine_id = Some(uuid(&h.ref_id)?);
            hit.title = title;
        }
        SearchHitKind::Skill => {
            hit.skill_name = Some(h.ref_id.clone());
            hit.title = title;
        }
    }
    Some(hit)
}

#[cfg(test)]
mod tests;
