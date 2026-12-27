//! Memoria de cada bot (#152): leer, apuntar, editar y olvidar entradas de su `MEMORY.md`.
//!
//! El formato está en `crate::memory`; el fichero lo leen y escriben `crate::identity` (de
//! forma atómica y privada). Aquí va lo que comparten las peticiones de la app
//! (`list_memory`, `add_memory`, `update_memory`, `forget_memory`, `clear_memory`) y las
//! herramientas del bot (`memory_add`, `memory_list`, `memory_forget`):
//!
//! - cada cambio es leer, modificar y escribir con `memory_lock` en mano, así que la app y el
//!   bot no se pisan;
//! - el texto nuevo pasa por la redacción de secretos (`Hub::redact`) antes de guardarse;
//! - cada cambio emite `memory_changed` (solo en vivo).

use omabot_proto::{
    BOT_FILE_MEMORY, BotId, BotMemory, Event, MAX_MEMORY_BYTES, MAX_MEMORY_ENTRY_CHARS,
    MEMORY_PROMPT_CHARS, MemoryEntry, MemoryOrigin,
};

use super::{Failure, Hub, bad, identity_failure, lock, not_found};
use crate::memory::{self, Entry};

impl Hub {
    /// Lee las entradas de la memoria de `bot_id` (con su ruta para la respuesta).
    fn read_memory(&self, bot_id: BotId) -> Result<(Vec<Entry>, String, usize), Failure> {
        let file = self
            .identity
            .bot_file(bot_id, BOT_FILE_MEMORY)
            .map_err(identity_failure)?;
        let bytes = file.content.len();
        Ok((memory::parse(&file.content), file.path, bytes))
    }

    pub(super) fn memory_reply(
        bot_id: BotId,
        entries: &[Entry],
        path: String,
        bytes: usize,
    ) -> BotMemory {
        BotMemory {
            bot_id,
            entries: memory::to_proto(entries),
            bytes: bytes as u64,
            max_bytes: MAX_MEMORY_BYTES as u64,
            // Lo caducado no entra en el prompt (#376).
            in_prompt: memory::in_prompt(
                &memory::live(entries, &memory::today()),
                MEMORY_PROMPT_CHARS,
            ) as u32,
            prompt_limit_chars: MEMORY_PROMPT_CHARS as u64,
            path,
        }
    }

    /// La memoria de un bot activo, tal como está en disco.
    pub(crate) fn bot_memory(&self, bot_id: BotId) -> Result<BotMemory, Failure> {
        self.active_bot(bot_id)?;
        let (entries, path, bytes) = self.read_memory(bot_id)?;
        Ok(Self::memory_reply(bot_id, &entries, path, bytes))
    }

    /// Para `memory_list`: conserva los metadatos de disco y ordena los ids con FTS5.
    pub(crate) fn memory_for_tool(
        &self,
        bot_id: BotId,
        query: Option<&str>,
    ) -> Result<(BotMemory, usize), Failure> {
        let _guard = lock(&self.memory_lock);
        self.active_bot(bot_id)?;
        let file = self
            .identity
            .bot_file(bot_id, BOT_FILE_MEMORY)
            .map_err(identity_failure)?;
        let mut memory = Self::memory_reply(
            bot_id,
            &memory::parse(&file.content),
            file.path,
            file.content.len(),
        );
        let total = memory.entries.len();
        let query = query.map(str::trim).filter(|q| !q.is_empty());
        let ranked =
            query.map(|q| self.rank_memory_snapshot(bot_id, &file.content, &memory.entries, q));
        // El índice ya se redacta. Las entradas completas pueden venir de una edición manual.
        for entry in &mut memory.entries {
            entry.text = self.redact(&entry.text);
        }
        if let (Some(query), Some(ranked)) = (query, ranked) {
            filter_memory_snapshot(&mut memory.entries, query, ranked);
        }
        Ok((memory, total))
    }

    /// Lee, aplica `change` y escribe, todo con `memory_lock`. `change` devuelve lo que
    /// quiera contar a quien llama (la entrada tocada). Emite `memory_changed`.
    pub(super) fn change_memory<T>(
        &self,
        bot_id: BotId,
        change: impl FnOnce(&mut Vec<Entry>) -> Result<T, Failure>,
    ) -> Result<(T, BotMemory), Failure> {
        self.active_bot(bot_id)?;
        let _guard = lock(&self.memory_lock);
        let (mut entries, _, _) = self.read_memory(bot_id)?;
        let before = entries.clone();
        let out = change(&mut entries)?;
        let content = memory::render(&entries);
        if content.len() > MAX_MEMORY_BYTES {
            // Lo que hay que liberar y qué conviene archivar o fusionar (#376).
            let missing = content.len() - MAX_MEMORY_BYTES;
            return Err(bad(memory::full_advice(
                &before,
                missing,
                MAX_MEMORY_BYTES,
                &memory::today(),
            )));
        }
        let file = self
            .identity
            .write_bot_file(bot_id, BOT_FILE_MEMORY, &content)
            .map_err(identity_failure)?;
        tracing::info!(bot = %bot_id, "{BOT_FILE_MEMORY} actualizado");
        self.reindex_memory(bot_id, true);
        self.emit(Event::MemoryChanged { bot_id });
        Ok((
            out,
            Self::memory_reply(bot_id, &entries, file.path, content.len()),
        ))
    }

    /// Texto de una entrada nueva o editada: limpio, dentro del límite y redactado.
    fn memory_text(&self, text: &str) -> Result<String, Failure> {
        let text = memory::clean_text(text, MAX_MEMORY_ENTRY_CHARS).map_err(bad)?;
        Ok(self.redact(&text))
    }

    /// Apunta una entrada con la fecha de hoy. Devuelve la entrada (con su id) y la memoria.
    #[cfg(test)]
    pub(crate) fn add_memory(
        &self,
        bot_id: BotId,
        text: &str,
        origin: MemoryOrigin,
    ) -> Result<(MemoryEntry, BotMemory), Failure> {
        self.add_memory_until(bot_id, text, origin, None)
    }

    /// Como [`Hub::add_memory`], con caducidad (`until`, `AAAA-MM-DD`, #374): al día
    /// siguiente el daemon la pasa al archivo.
    pub(crate) fn add_memory_until(
        &self,
        bot_id: BotId,
        text: &str,
        origin: MemoryOrigin,
        until: Option<&str>,
    ) -> Result<(MemoryEntry, BotMemory), Failure> {
        let added = self.add_memory_merging(bot_id, text, origin, until, &[])?;
        Ok((added.entry, added.memory))
    }

    /// Apunta una entrada (#376):
    ///
    /// - si ya hay una que dice lo mismo (sin mirar mayúsculas, espacios ni el punto final),
    ///   no la duplica: devuelve esa con `duplicate`;
    /// - con `merge`, quita a la vez esas entradas (las que la nueva resume o sustituye), así
    ///   que fusionar para hacer sitio es una sola escritura que cabe o no entera.
    pub(crate) fn add_memory_merging(
        &self,
        bot_id: BotId,
        text: &str,
        origin: MemoryOrigin,
        until: Option<&str>,
        merge: &[String],
    ) -> Result<MemoryAdded, Failure> {
        let text = self.memory_text(text)?;
        let today = memory::today();
        let until = check_until(until, &today)?;
        if merge.len() > MAX_MERGE {
            return Err(bad(format!(
                "como mucho {MAX_MERGE} entradas que fusionar a la vez"
            )));
        }
        // Repetida y sin nada que fusionar: ni se reescribe el fichero.
        if merge.is_empty() {
            self.active_bot(bot_id)?;
            let (entries, path, bytes) = self.read_memory(bot_id)?;
            if let Some(i) = memory::duplicate_of(&entries, &text) {
                tracing::info!(bot = %bot_id, "memoria: entrada repetida, no se añade");
                let memory = Self::memory_reply(bot_id, &entries, path, bytes);
                return Ok(MemoryAdded {
                    entry: memory.entries[i].clone(),
                    duplicate: true,
                    merged: Vec::new(),
                    memory,
                });
            }
        }
        let ((index, duplicate, merged), mem) = self.change_memory(bot_id, |entries| {
            // Ids de antes de tocar nada: los que dio memory_list.
            let ids = memory::ids(entries);
            let mut gone: Vec<usize> = Vec::new();
            for id in merge {
                let i = find_in(&ids, id)?;
                if !gone.contains(&i) {
                    gone.push(i);
                }
            }
            let merged: Vec<MemoryEntry> = {
                let all = memory::to_proto(entries);
                gone.iter().map(|&i| all[i].clone()).collect()
            };
            gone.sort_unstable();
            for i in gone.into_iter().rev() {
                entries.remove(i);
            }
            // Repetida (o, al fusionar, ya dicha por otra): se queda la que estaba.
            if let Some(i) = memory::duplicate_of(entries, &text) {
                return Ok((i, true, merged));
            }
            let mut e = Entry::new(today, origin, text);
            e.until = until;
            entries.push(e);
            Ok((entries.len() - 1, false, merged))
        })?;
        Ok(MemoryAdded {
            entry: mem.entries[index].clone(),
            duplicate,
            merged,
            memory: mem,
        })
    }

    /// El bot cambia un fragmento de una de sus entradas (`memory_edit`, #376): `old` tiene que
    /// estar una sola vez en la entrada `id`; el resto, la fecha y el origen se conservan. Lo
    /// que protege el daemon (de la persona, fijado o una decisión suya) no lo puede tocar.
    pub(crate) fn patch_memory(
        &self,
        bot_id: BotId,
        id: &str,
        old: &str,
        new: &str,
    ) -> Result<(MemoryEntry, BotMemory), Failure> {
        let new = self.redact(new);
        let (index, mem) = self.change_memory(bot_id, |entries| {
            let i = find(entries, id)?;
            if entries[i].protected() {
                return Err(bad(
                    "esa entrada la protege omaBOT (es de la persona, está fijada o recoge una \
                     decisión suya): no la cambies; si ya no vale, díselo a la persona",
                ));
            }
            let patched = memory::patch_text(&entries[i].text, old, &new).map_err(bad)?;
            let patched = memory::clean_text(&patched, MAX_MEMORY_ENTRY_CHARS).map_err(bad)?;
            entries[i].text = patched;
            Ok(i)
        })?;
        Ok((mem.entries[index].clone(), mem))
    }

    /// La persona fija o suelta la entrada `id` (#374) y, con `until`, cambia su caducidad
    /// (`""` la quita). Una entrada escrita a mano sin datos los gana (hoy, `persona`).
    pub(crate) fn pin_memory(
        &self,
        bot_id: BotId,
        id: &str,
        pinned: bool,
        until: Option<&str>,
    ) -> Result<BotMemory, Failure> {
        let today = memory::today();
        let until = match until.map(str::trim) {
            None => None,
            Some("") => Some(None),
            Some(u) => Some(check_until(Some(u), &today)?),
        };
        let ((), mem) = self.change_memory(bot_id, |entries| {
            let i = find(entries, id)?;
            let e = &mut entries[i];
            if e.meta.is_none() {
                e.meta = Some((today.clone(), MemoryOrigin::Person));
            }
            e.pinned = pinned;
            if let Some(u) = until {
                e.until = u;
            }
            Ok(())
        })?;
        tracing::info!(bot = %bot_id, pinned, "entrada de la memoria marcada");
        Ok(mem)
    }

    /// Cambia el texto de la entrada `id` (conserva su fecha y su origen).
    pub(crate) fn update_memory(
        &self,
        bot_id: BotId,
        id: &str,
        text: &str,
    ) -> Result<BotMemory, Failure> {
        let text = self.memory_text(text)?;
        let ((), mem) = self.change_memory(bot_id, |entries| {
            let i = find(entries, id)?;
            entries[i].text = text;
            Ok(())
        })?;
        Ok(mem)
    }

    /// Olvida la entrada `id`. Devuelve la entrada olvidada y la memoria.
    pub(crate) fn forget_memory(
        &self,
        bot_id: BotId,
        id: &str,
    ) -> Result<(MemoryEntry, BotMemory), Failure> {
        let (gone, mem) = self.change_memory(bot_id, |entries| {
            let i = find(entries, id)?;
            let gone = memory::to_proto(entries).swap_remove(i);
            entries.remove(i);
            Ok(gone)
        })?;
        Ok((gone, mem))
    }

    /// Líneas del diario de trabajo cerrado del bot (este mes y el anterior, #375).
    pub(crate) fn bot_journal(&self, bot_id: BotId) -> Result<Vec<String>, Failure> {
        self.active_bot(bot_id)?;
        let text = crate::tidy::recent_journal(&self.identity.bot_dir(bot_id), &memory::today());
        Ok(text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// Borra toda la memoria del bot.
    pub(crate) fn clear_memory(&self, bot_id: BotId) -> Result<BotMemory, Failure> {
        let ((), mem) = self.change_memory(bot_id, |entries| {
            entries.clear();
            Ok(())
        })?;
        Ok(mem)
    }
}

/// Plegado de vocales y consonantes acentuadas de uso común para el camino literal.
fn fold_literal(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            Some(match c {
                '\u{0300}'..='\u{036f}' => return None,
                'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
                'ç' => 'c',
                'è' | 'é' | 'ê' | 'ë' => 'e',
                'ì' | 'í' | 'î' | 'ï' => 'i',
                'ñ' => 'n',
                'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
                'ù' | 'ú' | 'û' | 'ü' => 'u',
                'ý' | 'ÿ' => 'y',
                _ => c,
            })
        })
        .collect()
}

fn filter_memory_snapshot(
    entries: &mut Vec<MemoryEntry>,
    query: &str,
    ranked: Result<Vec<String>, Failure>,
) {
    let rank: std::collections::HashMap<_, _> = ranked
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let mut positive = Vec::new();
    let mut negative = Vec::new();
    for (term, _, negated) in omabot_store::search_terms(query) {
        if negated && !term.starts_with('-') && term.chars().any(char::is_alphanumeric) {
            negative.push(fold_literal(term));
        } else if negated {
            positive.push(format!("-{term}"));
        } else {
            positive.push(term.to_owned());
        }
    }
    let exclusions = !positive.is_empty() && !negative.is_empty();
    let literal_only = !exclusions
        && query
            .chars()
            .any(|c| !c.is_alphanumeric() && !c.is_whitespace());
    let needle = fold_literal(query);
    let positive: Vec<_> = positive.iter().map(|term| fold_literal(term)).collect();
    entries.retain(|entry| {
        if !literal_only && rank.contains_key(&entry.id) {
            return true;
        }
        let text = fold_literal(&entry.text);
        if !exclusions {
            return !needle.is_empty() && text.contains(&needle);
        }
        // El filtro literal no puede demostrar la ausencia de una exclusión de FTS5
        // en alfabetos que no pliega. Ante esa duda no recupera esa entrada.
        text.chars().all(|c| c.is_ascii() || !c.is_alphanumeric())
            && positive.iter().all(|term| text.contains(term))
            && negative.iter().all(|term| {
                term.split(|c: char| !c.is_alphanumeric())
                    .filter(|word| !word.is_empty())
                    .all(|word| word.is_ascii() && !text.contains(word))
            })
    });
    entries.sort_by_key(|entry| rank.get(&entry.id).copied().unwrap_or(usize::MAX));
}

/// Caducidad válida: `AAAA-MM-DD` y no anterior a hoy.
fn check_until(until: Option<&str>, today: &str) -> Result<Option<String>, Failure> {
    let Some(u) = until.map(str::trim).filter(|u| !u.is_empty()) else {
        return Ok(None);
    };
    if !memory::valid_day(u) {
        return Err(bad(format!(
            "fecha de caducidad «{u}» inválida: usa AAAA-MM-DD"
        )));
    }
    if u < today {
        return Err(bad(format!("la fecha de caducidad {u} ya ha pasado")));
    }
    Ok(Some(u.to_owned()))
}

/// Entradas que se pueden fusionar en una nueva de una vez.
const MAX_MERGE: usize = 20;

/// Lo que devuelve [`Hub::add_memory_merging`].
pub(crate) struct MemoryAdded {
    /// La entrada apuntada o, si era repetida, la que ya lo decía.
    pub entry: MemoryEntry,
    /// No se ha añadido nada: ya estaba.
    pub duplicate: bool,
    /// Entradas quitadas por `merge`.
    pub merged: Vec<MemoryEntry>,
    pub memory: BotMemory,
}

/// Posición de la entrada `id`. Si no está (otro la cambió o la borró), `not_found`.
fn find(entries: &[Entry], id: &str) -> Result<usize, Failure> {
    find_in(&memory::ids(entries), id)
}

fn find_in(ids: &[String], id: &str) -> Result<usize, Failure> {
    let id = id.trim();
    ids.iter().position(|x| x == id).ok_or_else(|| {
        not_found(format!(
            "no hay ninguna entrada {id} en la memoria (puede que haya cambiado: vuelve a \
                 leerla)"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{ErrorCode, Reply, Request};

    async fn memory_of(hub: &Hub, req: Request) -> BotMemory {
        match hub.handle(req).await.0 {
            Reply::Memory { memory } => memory,
            other => panic!("esperaba Memory: {other:?}"),
        }
    }

    #[tokio::test]
    async fn failed_memory_index_refresh_uses_literal_snapshot_without_leaking_exclusions() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[]);
        let (old, _) = hub
            .add_memory(bot.id, "Brújula", MemoryOrigin::Bot)
            .unwrap();
        let snapshot = "- Brújula nueva\n- Brújula privada\n";
        let mut entries = memory::to_proto(&memory::parse(snapshot));
        assert_ne!(entries[0].id, old.id);
        hub.close_database().await;
        let ranked = hub.rank_memory_snapshot(bot.id, snapshot, &entries, "RUJULA -priv");
        let err = ranked.as_ref().unwrap_err();
        assert_eq!(err.0, ErrorCode::Internal);
        assert_eq!(err.1, "No se pudo consultar el índice de memoria.");
        filter_memory_snapshot(&mut entries, "RUJULA -priv", ranked);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "Brújula nueva");
    }

    #[test]
    fn empty_or_stale_rank_uses_literal_snapshot_without_leaking_exclusions() {
        let snapshot = "- Brújula nueva\n- Brújula privada\n";
        for ranked in [vec![], vec!["id-desfasado".to_owned()]] {
            let mut entries = memory::to_proto(&memory::parse(snapshot));
            filter_memory_snapshot(&mut entries, "RUJULA -priv", Ok(ranked));
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].text, "Brújula nueva");
        }
    }

    #[tokio::test]
    async fn requests_list_add_edit_forget_and_clear() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[]);
        let mut events = hub.subscribe();
        let empty = memory_of(&hub, Request::ListMemory { bot_id: bot.id }).await;
        assert!(empty.entries.is_empty());
        assert_eq!(empty.max_bytes, MAX_MEMORY_BYTES as u64);

        let m = memory_of(
            &hub,
            Request::AddMemory {
                bot_id: bot.id,
                text: "  Le gusta el té.\n\n".into(),
                until: None,
            },
        )
        .await;
        assert_eq!(m.entries.len(), 1);
        let first = &m.entries[0];
        assert_eq!(first.text, "Le gusta el té.");
        assert_eq!(first.origin, Some(MemoryOrigin::Person));
        assert_eq!(first.date.as_deref(), Some(memory::today().as_str()));
        assert_eq!(m.in_prompt, 1);
        assert!(matches!(
            events.try_recv(),
            Ok(Event::MemoryChanged { bot_id }) if bot_id == bot.id
        ));
        // El fichero queda legible a mano.
        let disk = std::fs::read_to_string(&m.path).unwrap();
        assert!(
            disk.contains(&format!(
                "- [{} · persona] Le gusta el té.",
                memory::today()
            )),
            "{disk}"
        );

        let (_, m) = hub
            .add_memory(bot.id, "Vive en Lugo.", MemoryOrigin::Bot)
            .unwrap();
        let second = m.entries[1].clone();
        let m = memory_of(
            &hub,
            Request::UpdateMemory {
                bot_id: bot.id,
                id: second.id.clone(),
                text: "Vive en Ourense.".into(),
            },
        )
        .await;
        assert_eq!(m.entries[1].text, "Vive en Ourense.");
        assert_eq!(m.entries[1].origin, Some(MemoryOrigin::Bot));
        // Editar o borrar con un id viejo no pisa nada.
        for req in [
            Request::UpdateMemory {
                bot_id: bot.id,
                id: second.id.clone(),
                text: "x".into(),
            },
            Request::ForgetMemory {
                bot_id: bot.id,
                id: second.id.clone(),
            },
        ] {
            assert!(matches!(
                hub.handle(req).await.0,
                Reply::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ));
        }

        // Borrar en la UI elimina del fichero (criterio de aceptación de #152).
        let m = memory_of(
            &hub,
            Request::ForgetMemory {
                bot_id: bot.id,
                id: first.id.clone(),
            },
        )
        .await;
        assert_eq!(m.entries.len(), 1);
        let disk = std::fs::read_to_string(&m.path).unwrap();
        assert!(!disk.contains("té"), "{disk}");
        assert!(disk.contains("Ourense"), "{disk}");
        assert!(
            !hub.identity_sections(&bot)
                .unwrap_or_default()
                .contains("té")
        );

        let m = memory_of(&hub, Request::ClearMemory { bot_id: bot.id }).await;
        assert!(m.entries.is_empty());
        assert_eq!(std::fs::read_to_string(&m.path).unwrap(), "");
        assert_eq!(hub.identity_sections(&bot), None);
    }

    #[tokio::test]
    async fn limits_redaction_and_unknown_bots() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[]);
        let long = "a".repeat(MAX_MEMORY_ENTRY_CHARS + 1);
        for text in ["   ", long.as_str()] {
            let r = hub.add_memory(bot.id, text, MemoryOrigin::Person);
            assert_eq!(r.unwrap_err().0, ErrorCode::BadRequest);
        }
        let (entry, _) = hub
            .add_memory(
                bot.id,
                concat!("Apunta esto: gh", "p_abcdefghijklmnopqrstuvwxyz0123456789"),
                MemoryOrigin::Bot,
            )
            .unwrap();
        assert!(!entry.text.contains("ghp_"), "{}", entry.text);
        assert!(entry.text.contains("[redactado]"), "{}", entry.text);

        // Llena el fichero: la siguiente no cabe y no se escribe nada.
        let chunk = "b".repeat(MAX_MEMORY_ENTRY_CHARS - 10);
        let mut n = 0;
        let err = loop {
            match hub.add_memory(bot.id, &format!("{n} {chunk}"), MemoryOrigin::Bot) {
                Ok(_) => n += 1,
                Err(e) => break e,
            }
        };
        assert_eq!(err.0, ErrorCode::BadRequest);
        // El error dice cuánto falta y qué archivar o fusionar (#376).
        assert!(
            err.1.contains("está llena") && err.1.contains("faltan"),
            "{}",
            err.1
        );
        assert!(err.1.contains("merge"), "{}", err.1);
        let m = hub.bot_memory(bot.id).unwrap();
        assert_eq!(m.entries.len(), n + 1);
        assert!(m.bytes <= m.max_bytes);
        // 16 KiB no caben en el prompt: entran las más recientes.
        assert!((m.in_prompt as usize) < m.entries.len());
        let prompt = hub.identity_sections(&bot).unwrap();
        assert!(prompt.contains("más recientes"), "{prompt}");
        assert!(prompt.contains(&format!("{} {chunk}", n - 1)));
        assert!(!prompt.contains("ghp_"));

        let ghost = uuid::Uuid::now_v7();
        assert_eq!(hub.bot_memory(ghost).unwrap_err().0, ErrorCode::NotFound);
        hub.test_delete(&bot);
        assert_eq!(hub.bot_memory(bot.id).unwrap_err().0, ErrorCode::NotFound);
    }
}
