//! Ordenado periódico de la memoria (#374), con deshacer.
//!
//! - **Planificador** ([`Hub::spawn_memory_tidy_scheduler`]): cada pocos minutos mira, por
//!   bot, dos cosas:
//!   - **Caducadas, sin modelo**: una vez al día (local), las entradas cuyo `hasta` ya pasó
//!     salen de `MEMORY.md` al archivo del año (`memory/archive/AAAA.md`). Se guarda copia
//!     para deshacer.
//!   - **Ordenado**: si está encendido (de fábrica, cada 7 días) y toca, y la memoria ha
//!     cambiado desde la pasada anterior (huella de `MEMORY.md`), se ordena. `OMABOT_MEMORY_TIDY=off`
//!     apaga el ordenado automático (no las caducadas).
//! - **Pasada**: una llamada **aparte** al motor del bot (o al que elija la persona para esto,
//!   más barato): sin la sesión del bot, sin herramientas de omaBOT y en solo lectura. Si el
//!   motor intenta usar una herramienta, se corta. El modelo devuelve un borrador en JSON; el
//!   daemon lo valida (`crate::tidy`): nada toca una entrada protegida (de la persona, fijada o
//!   con pinta de decisión suya).
//! - **Propuesta**: lo que queda es **una** tarjeta de sugerencia (`kind = memory`) con el
//!   diff. Al aceptarla, el daemon aplica los cambios sobre la memoria de ese momento (si una
//!   entrada cambió entre medias, `conflict`), manda al archivo lo que sale y guarda copia de
//!   antes. Descartarla no cambia nada (y como la memoria sigue igual, no se vuelve a proponer
//!   hasta que cambie).
//! - **Deshacer** ([`Hub::undo_memory`]): vuelve a la última copia (se guardan
//!   [`MEMORY_SNAPSHOTS`]), conserva lo apuntado después y quita del archivo lo que se añadió.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_engines::{Engine, EngineEvent, Turn};
use omabot_proto::UtilityUse;
use omabot_proto::{
    BOT_FILE_MEMORY, Bot, BotId, BotMemory, ErrorCode, Event, FallbackConfig, MAX_MEMORY_BYTES,
    MEMORY_SNAPSHOTS, MemorySnapshotInfo, MemoryTidyConfig, MemoryTidyDraft, MemoryTidyInfo,
    MemoryTidyOutcome, Suggestion, SuggestionKind, SuggestionState, now_ms,
};
use omabot_store::StoredTidy;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use uuid::Uuid;

use super::{Failure, Hub, bad, identity_failure, lock, not_found};
use crate::config::{ENGINE_DEFAULT, KNOWN_ENGINES};
use crate::memory::{self, Entry};
use crate::tidy::{self, Archived};

/// Cada cuánto mira el planificador.
const TICK: Duration = Duration::from_secs(5 * 60);
/// Cuánto se espera, como mucho, la respuesta del modelo.
const TIDY_TURN_WAIT: Duration = Duration::from_secs(10 * 60);
/// Tras un fallo, se reintenta al cabo de esto (si el plazo normal es mayor).
const RETRY_MS: i64 = DAY_MS;
const DAY_MS: i64 = 24 * 3600 * 1000;
/// Variable que apaga el ordenado automático (`off`). Las caducadas se archivan igual.
pub const ENV_MEMORY_TIDY: &str = "OMABOT_MEMORY_TIDY";

/// Estado en memoria del ordenado.
#[derive(Default)]
pub(crate) struct TidyState {
    /// Bots con una pasada en marcha.
    running: Mutex<HashSet<BotId>>,
    /// Despierta al planificador.
    wake: Notify,
}

/// Suelta la marca «ordenando» de un bot al terminar (también si la tarea se aborta).
struct TidyGuard {
    hub: Arc<Hub>,
    bot: BotId,
}

impl Drop for TidyGuard {
    fn drop(&mut self) {
        lock(&self.hub.tidy.running).remove(&self.bot);
    }
}

/// Copia de la memoria antes de un cambio automático (`memory/snapshots/<ms>-<id>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Snapshot {
    created_at_ms: i64,
    /// `ordenado` o `caducadas`.
    reason: String,
    /// `MEMORY.md` tal cual estaba.
    before: String,
    /// Ids de las entradas tras el cambio: lo que haya después que no esté aquí se apuntó
    /// más tarde y se conserva al deshacer.
    after_ids: Vec<String>,
    /// Lo que se añadió al archivo, para quitarlo al deshacer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archive: Option<ArchiveAppend>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchiveAppend {
    /// Ruta relativa a la carpeta del bot.
    file: String,
    appended: String,
}

fn tidy_off() -> bool {
    std::env::var(ENV_MEMORY_TIDY).is_ok_and(|v| matches!(v.trim(), "off" | "0" | "no" | "false"))
}

impl Hub {
    // ───────────────────────────── Configuración ─────────────────────────────

    fn stored_tidy(&self, bot: BotId) -> StoredTidy {
        self.db(|s| s.get_memory_tidy(bot))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    fn save_stored_tidy(&self, bot: BotId, t: &StoredTidy) {
        if let Err(e) = self.db(|s| s.put_memory_tidy(bot, t)) {
            tracing::warn!(%bot, "no se pudo guardar el ordenado de la memoria: {e}");
        }
    }

    /// Guarda y avisa a la app.
    fn save_tidy(&self, bot: &Bot, t: &StoredTidy) {
        self.save_stored_tidy(bot.id, t);
        self.emit_tidy(bot);
    }

    fn emit_tidy(&self, bot: &Bot) {
        if let Ok(info) = self.memory_tidy_info(bot) {
            self.emit(Event::MemoryTidyChanged {
                tidy: Box::new(info),
            });
        }
    }

    /// La propuesta de ordenado sin decidir de un bot, si la hay.
    fn pending_tidy(&self, bot: BotId) -> Option<Suggestion> {
        self.db(|s| s.list_suggestions(true))
            .unwrap_or_default()
            .into_iter()
            .find(|s| s.bot_id == bot && s.kind == SuggestionKind::Memory)
    }

    pub(crate) fn memory_tidy_info(&self, bot: &Bot) -> Result<MemoryTidyInfo, Failure> {
        let stored = self.dbx(|s| s.get_memory_tidy(bot.id))?.unwrap_or_default();
        let config = stored.config.clone().unwrap_or_default();
        Ok(MemoryTidyInfo {
            bot_id: bot.id,
            custom: stored.config.is_some(),
            next_run_ms: config.enabled.then(|| due_at(&config, &stored)).flatten(),
            config,
            last_run_ms: stored.last_run_ms,
            last_outcome: stored.last_outcome,
            last_note: stored.last_note,
            pending: self.pending_tidy(bot.id).map(|s| s.id),
            snapshots: self
                .snapshots(bot.id)
                .into_iter()
                .map(|(_, info, _)| info)
                .collect(),
        })
    }

    pub(crate) fn get_memory_tidy(&self, bot_id: BotId) -> Result<MemoryTidyInfo, Failure> {
        let bot = self.active_bot(bot_id)?;
        self.memory_tidy_info(&bot)
    }

    /// La persona cambia la configuración del ordenado.
    pub(crate) fn set_memory_tidy(
        &self,
        bot_id: BotId,
        mut config: MemoryTidyConfig,
    ) -> Result<MemoryTidyInfo, Failure> {
        let bot = self.active_bot(bot_id)?;
        config.validate().map_err(bad)?;
        config.engine = match config.engine.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(entry) => {
                let (engine, model) = FallbackConfig::split_entry(entry);
                if engine == ENGINE_DEFAULT || !KNOWN_ENGINES.contains(&engine) {
                    return Err(bad(format!("motor desconocido para el ordenado: {engine}")));
                }
                if model.is_some_and(|m| m.contains(['\n', '\r']) || m.chars().count() > 200) {
                    return Err(bad(format!("modelo inválido en «{entry}»")));
                }
                Some(super::fallback::key(engine, model))
            }
        };
        let mut stored = self.stored_tidy(bot.id);
        stored.config = Some(config);
        stored.since_ms.get_or_insert_with(now_ms);
        self.dbx(|s| s.put_memory_tidy(bot.id, &stored))?;
        tracing::info!(bot = %bot.id, "ordenado de la memoria configurado");
        let info = self.memory_tidy_info(&bot)?;
        self.emit(Event::MemoryTidyChanged {
            tidy: Box::new(info.clone()),
        });
        self.tidy.wake.notify_one();
        Ok(info)
    }

    /// Al arrancar: una pasada que se quedó en marcha no se retoma; se apunta como fallida.
    pub(crate) fn drop_interrupted_tidies(&self) -> usize {
        let running = self.db(|s| s.running_memory_tidies()).unwrap_or_default();
        for bot in &running {
            let mut t = self.stored_tidy(*bot);
            t.last_outcome = Some(MemoryTidyOutcome::Failed);
            t.last_note = Some("interrumpido por un reinicio de omaBOT".into());
            self.save_stored_tidy(*bot, &t);
        }
        running.len()
    }

    // ───────────────────────────── Planificador ─────────────────────────────

    /// Lanza el planificador: caducadas una vez al día y ordenados vencidos.
    pub(crate) fn spawn_memory_tidy_scheduler(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            if tidy_off() {
                tracing::info!("ordenado automático de la memoria apagado ({ENV_MEMORY_TIDY}=off)");
            }
            loop {
                hub.run_due_memory_tidies(now_ms()).await;
                tokio::select! {
                    _ = tokio::time::sleep(TICK) => {}
                    _ = hub.tidy.wake.notified() => {}
                }
            }
        })
    }

    /// Lo que toca a `now`: caducadas de hoy y ordenados vencidos. Devuelve cómo acabó cada
    /// ordenado lanzado o saltado (las caducadas no salen).
    pub(crate) async fn run_due_memory_tidies(
        self: &Arc<Self>,
        now: i64,
    ) -> Vec<(BotId, MemoryTidyOutcome)> {
        if self.is_draining() {
            return Vec::new();
        }
        let bots = self.db(|s| s.list_bots()).unwrap_or_default();
        let today = memory::today();
        let auto = !tidy_off();
        let mut out = Vec::new();
        for bot in bots {
            let mut stored = self.stored_tidy(bot.id);
            let mut dirty = false;
            if stored.since_ms.is_none() {
                stored.since_ms = Some(now);
                dirty = true;
            }
            if stored.expired_day.as_deref() != Some(today.as_str()) {
                match self.expire_memory(&bot, &today) {
                    Ok(n) if n > 0 => {
                        tracing::info!(bot = %bot.id, n, "memoria: caducadas al archivo")
                    }
                    Ok(_) => {}
                    Err((_, e)) => tracing::warn!(bot = %bot.id, "memoria: caducadas: {e}"),
                }
                stored.expired_day = Some(today.clone());
                dirty = true;
            }
            if dirty {
                self.save_stored_tidy(bot.id, &stored);
            }
            let config = stored.config.clone().unwrap_or_default();
            if !auto || !config.enabled {
                continue;
            }
            if due_at(&config, &stored).is_some_and(|due| now < due) {
                continue;
            }
            match self.start_memory_tidy(&bot, now, false).await {
                Ok((o, _)) => out.push((bot.id, o)),
                Err((_, e)) => tracing::warn!(bot = %bot.id, "ordenado de la memoria: {e}"),
            }
        }
        out
    }

    /// La persona ordena ya la memoria de un bot (sin mirar plazo ni si cambió).
    pub(crate) async fn run_memory_tidy_now(
        self: &Arc<Self>,
        bot_id: BotId,
    ) -> Result<MemoryTidyInfo, Failure> {
        let bot = self.active_bot(bot_id)?;
        self.start_memory_tidy(&bot, now_ms(), true).await?;
        self.memory_tidy_info(&bot)
    }

    /// Mira si hay que ordenar y, si sí, lanza la pasada en segundo plano (devuelve su tarea,
    /// para los tests). Con `manual`, sin mirar si la memoria cambió; lo que impide lanzarla
    /// es entonces un error para quien la pidió.
    pub(crate) async fn start_memory_tidy(
        self: &Arc<Self>,
        bot: &Bot,
        now: i64,
        manual: bool,
    ) -> Result<(MemoryTidyOutcome, Option<tokio::task::JoinHandle<()>>), Failure> {
        let mut stored = self.stored_tidy(bot.id);
        let config = stored.config.clone().unwrap_or_default();
        let skip = |hub: &Hub, stored: &mut StoredTidy, outcome, note: String| {
            stored.last_run_ms = Some(now);
            stored.last_outcome = Some(outcome);
            stored.last_note = Some(note);
            hub.save_tidy(bot, stored);
            Ok((outcome, None))
        };
        if lock(&self.tidy.running).contains(&bot.id) {
            return Err((
                ErrorCode::Conflict,
                format!("ya se está ordenando la memoria de {}", bot.name),
            ));
        }
        if let Some(p) = self.pending_tidy(bot.id) {
            let why = format!(
                "hay una propuesta de ordenado sin decidir ({}): acéptala o descártala antes",
                p.id
            );
            if manual {
                return Err((ErrorCode::Conflict, why));
            }
            return skip(self, &mut stored, MemoryTidyOutcome::Skipped, why);
        }
        let file = self
            .identity
            .bot_file(bot.id, BOT_FILE_MEMORY)
            .map_err(identity_failure)?;
        let hash = memory::content_hash(&file.content);
        let entries = memory::parse(&file.content);
        if !manual && stored.last_hash.as_deref() == Some(hash.as_str()) {
            return skip(
                self,
                &mut stored,
                MemoryTidyOutcome::Unchanged,
                "la memoria no ha cambiado desde la pasada anterior".into(),
            );
        }
        let min = if manual { 1 } else { 2 };
        if entries.len() < min {
            stored.last_hash = Some(hash);
            return skip(
                self,
                &mut stored,
                MemoryTidyOutcome::Clean,
                format!(
                    "la memoria tiene {} entradas: nada que ordenar",
                    entries.len()
                ),
            );
        }
        let (engine, label) = match self.tidy_engine(bot, &config).await {
            Ok(e) => e,
            Err(e) => {
                if manual {
                    return Err(bad(e));
                }
                return skip(self, &mut stored, MemoryTidyOutcome::Failed, e);
            }
        };
        if !engine.read_only() {
            let why = format!("el motor {label} no garantiza un turno sin herramientas");
            if manual {
                return Err(bad(why));
            }
            return skip(self, &mut stored, MemoryTidyOutcome::Unsupported, why);
        }
        if let Some((_, why)) = self
            .budget_block(bot, Some(engine.name()))
            .or_else(|| self.budget_block(bot, None))
        {
            if manual {
                return Err((ErrorCode::Conflict, why));
            }
            return skip(self, &mut stored, MemoryTidyOutcome::Skipped, why);
        }
        lock(&self.tidy.running).insert(bot.id);
        let guard = TidyGuard {
            hub: self.clone(),
            bot: bot.id,
        };
        stored.last_run_ms = Some(now);
        stored.last_outcome = Some(MemoryTidyOutcome::Running);
        stored.last_note = Some(format!("{} entradas, con {label}", entries.len()));
        self.save_tidy(bot, &stored);
        tracing::info!(bot = %bot.id, engine = %label, manual, "ordenando la memoria");
        let today = memory::today();
        let journal = tidy::recent_journal(&self.identity.bot_dir(bot.id), &today);
        let prompt = tidy::prompt(&bot.name, &entries, &journal, &today);
        let (hub, bot) = (self.clone(), bot.clone());
        let handle = tokio::spawn(async move {
            let _guard = guard;
            let (outcome, note, done_hash) = hub
                .tidy_pass(&bot, engine, &label, &prompt, &entries, &hash, &today)
                .await;
            let mut stored = hub.stored_tidy(bot.id);
            stored.last_outcome = Some(outcome);
            stored.last_note = Some(note);
            if let Some(h) = done_hash {
                stored.last_hash = Some(h);
            }
            hub.save_tidy(&bot, &stored);
            tracing::info!(bot = %bot.id, outcome = outcome.as_str(), "ordenado de la memoria terminado");
        });
        Ok((MemoryTidyOutcome::Running, Some(handle)))
    }

    /// El motor del ordenado: el elegido para esto o el del bot. Con su nombre para avisos.
    async fn tidy_engine(
        &self,
        bot: &Bot,
        config: &MemoryTidyConfig,
    ) -> Result<(Arc<dyn Engine>, String), String> {
        match config.engine.as_deref() {
            Some(entry) => {
                let (id, model) = FallbackConfig::split_entry(entry);
                let label = super::fallback::label(id, model);
                let engine = self
                    .build_engine_for_bot(bot, id, model)
                    .await
                    .map_err(|e| format!("no se puede usar {label} para ordenar: {e}"))?;
                Ok((engine, label))
            }
            None => {
                // Sin motor propio para esto, el utilitario (#373) si lo hay; si no, el del bot.
                if let Some(utility) = self.utility_engine(UtilityUse::Memory).await {
                    return Ok(utility);
                }
                let engine = self
                    .engine_for(bot)
                    .await
                    .map_err(|e| format!("no se pudo preparar el motor: {e}"))?;
                let label = engine.name().to_owned();
                Ok((engine, label))
            }
        }
    }

    /// Una pasada: llama al motor, valida su respuesta y deja la tarjeta. Devuelve cómo
    /// acabó, una nota y, si terminó bien, la huella de la memoria de la que partió.
    #[allow(clippy::too_many_arguments)]
    async fn tidy_pass(
        &self,
        bot: &Bot,
        engine: Arc<dyn Engine>,
        label: &str,
        prompt: &str,
        entries: &[Entry],
        hash: &str,
        today: &str,
    ) -> (MemoryTidyOutcome, String, Option<String>) {
        let response = match self.tidy_call(bot, engine, prompt).await {
            Ok(r) => r,
            Err(e) => return (MemoryTidyOutcome::Failed, self.redact(&e), None),
        };
        let redact = |s: &str| self.redact(s);
        let v = match tidy::validate(&response, entries, today, &redact) {
            Ok(v) => v,
            Err(e) => return (MemoryTidyOutcome::Failed, e, None),
        };
        if v.changes.is_empty() {
            let mut note = "nada que ordenar".to_owned();
            if !v.dropped.is_empty() {
                note.push_str(&format!(
                    " ({} cambios descartados por el daemon)",
                    v.dropped.len()
                ));
            }
            return (MemoryTidyOutcome::Clean, note, Some(hash.to_owned()));
        }
        let after = match tidy::apply(entries, &v.changes, today) {
            Ok((kept, _)) => kept.len(),
            Err(e) => return (MemoryTidyOutcome::Failed, e, None),
        };
        let draft = MemoryTidyDraft {
            base_hash: hash.to_owned(),
            entries_before: entries.len() as u32,
            entries_after: after as u32,
            changes: v.changes,
            summary: v.summary,
            dropped: v.dropped,
            engine: label.to_owned(),
        };
        match self.propose_memory_tidy(bot, draft) {
            Ok(s) => (
                MemoryTidyOutcome::Proposed,
                format!("propuesta {}", s.id),
                Some(hash.to_owned()),
            ),
            Err((_, e)) => (MemoryTidyOutcome::Failed, e, None),
        }
    }

    /// Llama al motor sin sesión, sin herramientas de omaBOT y en solo lectura, y devuelve su
    /// respuesta. Si intenta usar una herramienta, se corta.
    async fn tidy_call(
        &self,
        bot: &Bot,
        engine: Arc<dyn Engine>,
        prompt: &str,
    ) -> Result<String, String> {
        let landlock = self
            .engine_landlock(engine.as_ref(), Some(bot.id), None)
            .await?;
        let run_id = Uuid::now_v7().to_string();
        let auxiliary = self.is_utility_codex(engine.as_ref());
        let empty = auxiliary
            .then(|| tempfile::tempdir_in(&self.config.data_dir))
            .transpose()
            .map_err(|e| format!("no se pudo crear el directorio aislado: {e}"))?;
        let turn = Turn {
            landlock,
            prompt: prompt.to_owned(),
            system_prompt: Some(tidy::SYSTEM_PROMPT.to_owned()),
            read_only: true,
            auxiliary,
            cwd: empty.as_ref().map(|dir| dir.path().to_path_buf()),
            effort: auxiliary.then(|| "low".into()),
            env: vec![self.process_tag(Some(bot.id), omabot_proto::ProcessKind::Turn, &run_id)],
            ..Turn::default()
        };
        let _run = self.track_process_run(&run_id);
        let started = std::time::Instant::now();
        let mut stream = self
            .start_engine_turn(engine.as_ref(), turn, Some(bot.id))
            .await
            .map_err(|e| format!("no se pudo lanzar el motor: {e}"))?;
        let run = async {
            while let Some(ev) = stream.next().await {
                match ev {
                    EngineEvent::Done { text, .. } => return Ok(text),
                    EngineEvent::Error(e) => return Err(format!("el motor falló: {e}")),
                    EngineEvent::ToolUse { tool, .. } => {
                        return Err(format!(
                            "el motor intentó usar una herramienta ({tool}) y el ordenado no \
                             admite ninguna"
                        ));
                    }
                    EngineEvent::McpToolStarted { .. } => {
                        return Err(
                            "el motor intentó usar MCP y el ordenado no admite herramientas".into(),
                        );
                    }
                    EngineEvent::Usage(usage) => {
                        self.record_usage(bot, None, None, engine.name(), None, started, usage)
                    }
                    EngineEvent::UsageLimited { resets_at_ms, .. } => {
                        self.note_engine_limit(engine.name(), resets_at_ms)
                    }
                    _ => {}
                }
            }
            Err("el motor terminó sin responder".to_owned())
        };
        let result = match tokio::time::timeout(TIDY_TURN_WAIT, run).await {
            Ok(r) => r,
            Err(_) => Err("el motor no respondió a tiempo".to_owned()),
        };
        if result.is_err() {
            stream.cancel().await;
        }
        result
    }

    /// Deja la propuesta como tarjeta (una sola, sin las reglas de repetición de las que
    /// proponen los bots: la hace el daemon).
    fn propose_memory_tidy(
        &self,
        bot: &Bot,
        draft: MemoryTidyDraft,
    ) -> Result<Suggestion, Failure> {
        let mut detail = String::new();
        if !draft.summary.is_empty() {
            detail.push_str(&draft.summary);
            detail.push_str("\n\n");
        }
        detail.push_str(&format!(
            "La memoria pasa de {} a {} entradas. Lo que sale va al archivo \
             (memory/archive/) y se puede deshacer.\n\n{}",
            draft.entries_before,
            draft.entries_after,
            tidy::diff_text(&draft.changes)
        ));
        let suggestion = Suggestion {
            id: omabot_store::new_id(),
            bot_id: bot.id,
            kind: SuggestionKind::Memory,
            resume_task: false,
            title: tidy::card_title(&bot.name, &draft.changes),
            detail: crate::redact::clip(
                &self.redact(&detail),
                omabot_proto::MAX_SUGGESTION_DETAIL_CHARS,
            )
            .0,
            target_bot_id: None,
            task_id: None,
            state: SuggestionState::Pending,
            from_round: false,
            created_at_ms: now_ms(),
            decided_at_ms: None,
            result: None,
            skill: None,
            memory: Some(Box::new(draft.clone())),
        };
        let key = format!("memory:{}", draft.base_hash);
        self.dbx(|s| s.insert_suggestion(&suggestion, &key))?;
        tracing::info!(suggestion = %suggestion.id, bot = %bot.id, cambios = draft.changes.len(),
            "ordenado de la memoria propuesto");
        self.emit(Event::SuggestionChanged {
            suggestion: Box::new(suggestion.clone()),
        });
        Ok(suggestion)
    }

    /// La persona acepta la propuesta: se aplica sobre la memoria de ahora. Devuelve qué pasó.
    pub(crate) fn accept_memory_tidy(&self, s: &Suggestion) -> Result<String, Failure> {
        let draft = s
            .memory
            .as_deref()
            .ok_or_else(|| bad("la propuesta de ordenado no trae cambios"))?;
        let today = memory::today();
        let (mem, archived) = self.rewrite_memory(s.bot_id, "ordenado", |entries| {
            tidy::apply(entries, &draft.changes, &today).map_err(|e| (ErrorCode::Conflict, e))
        })?;
        // La memoria ordenada no se vuelve a ordenar hasta que cambie.
        if let Ok(file) = self.identity.bot_file(s.bot_id, BOT_FILE_MEMORY) {
            let mut t = self.stored_tidy(s.bot_id);
            t.last_hash = Some(memory::content_hash(&file.content));
            self.save_stored_tidy(s.bot_id, &t);
        }
        if let Ok(Some(bot)) = self.db(|st| st.get_bot(s.bot_id)) {
            self.emit_tidy(&bot);
        }
        Ok(format!(
            "memoria ordenada: {} entradas, {archived} al archivo (se puede deshacer)",
            mem.entries.len()
        ))
    }

    /// Pasa al archivo las entradas caducadas a `today`. Devuelve cuántas.
    pub(crate) fn expire_memory(&self, bot: &Bot, today: &str) -> Result<usize, Failure> {
        let (_, n) = self.rewrite_memory(bot.id, "caducadas", |entries| {
            Ok(tidy::expire(entries, today))
        })?;
        if n > 0 {
            self.emit_tidy(bot);
        }
        Ok(n)
    }

    /// Reescribe la memoria de un bot con `change` (que devuelve lo que queda y lo que sale),
    /// con el cerrojo de la memoria: copia para deshacer, `MEMORY.md` y archivo. Si no cambia
    /// nada, no escribe. Devuelve la memoria y cuántas entradas salieron.
    fn rewrite_memory(
        &self,
        bot_id: BotId,
        reason: &str,
        change: impl FnOnce(&[Entry]) -> Result<(Vec<Entry>, Vec<Archived>), Failure>,
    ) -> Result<(BotMemory, usize), Failure> {
        self.active_bot(bot_id)?;
        let _guard = lock(&self.memory_lock);
        let file = self
            .identity
            .bot_file(bot_id, BOT_FILE_MEMORY)
            .map_err(identity_failure)?;
        let before = memory::parse(&file.content);
        let (after, archived) = change(&before)?;
        if after == before && archived.is_empty() {
            return Ok((
                Self::memory_reply(bot_id, &before, file.path, file.content.len()),
                0,
            ));
        }
        let content = memory::render(&after);
        if content.len() > MAX_MEMORY_BYTES {
            return Err(bad("la memoria resultante no cabe en MEMORY.md"));
        }
        let today = memory::today();
        let dir = self.identity.bot_dir(bot_id);
        let archive = (!archived.is_empty()).then(|| {
            let path = tidy::archive_path(&dir, &today);
            let what = match reason {
                "caducadas" => "caducadas",
                _ => "ordenado de la memoria",
            };
            (path, tidy::archive_block(&today, what, &archived))
        });
        // Primero la copia: si algo falla después, se puede volver.
        let snapshot = Snapshot {
            created_at_ms: now_ms(),
            reason: reason.to_owned(),
            before: file.content.clone(),
            after_ids: memory::ids(&after),
            archive: archive.as_ref().map(|(path, block)| ArchiveAppend {
                file: path
                    .strip_prefix(&dir)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned(),
                appended: block.clone(),
            }),
        };
        self.save_snapshot(bot_id, &snapshot).map_err(|e| {
            (
                ErrorCode::Internal,
                format!("no se pudo guardar la copia: {e}"),
            )
        })?;
        let written = self
            .identity
            .write_bot_file(bot_id, BOT_FILE_MEMORY, &content)
            .map_err(identity_failure)?;
        if let Some((path, block)) = &archive
            && let Err(e) = append_archive(path, &today, block)
        {
            tracing::warn!(bot = %bot_id, "no se pudo escribir el archivo de la memoria: {e}");
        }
        tracing::info!(bot = %bot_id, reason, salen = archived.len(), "{BOT_FILE_MEMORY} reescrito");
        self.reindex_memory(bot_id, true);
        self.emit(Event::MemoryChanged { bot_id });
        Ok((
            Self::memory_reply(bot_id, &after, written.path, content.len()),
            archived.len(),
        ))
    }

    // ───────────────────────────── Deshacer ─────────────────────────────

    fn snapshot_dir(&self, bot: BotId) -> PathBuf {
        self.identity.bot_dir(bot).join(tidy::SNAPSHOT_DIR)
    }

    /// Guarda una copia y deja solo las [`MEMORY_SNAPSHOTS`] más recientes.
    fn save_snapshot(&self, bot: BotId, snap: &Snapshot) -> std::io::Result<()> {
        let dir = self.snapshot_dir(bot);
        crate::identity::private_dir(&dir)?;
        let name = format!(
            "{:013}-{}.json",
            snap.created_at_ms,
            &Uuid::now_v7().simple().to_string()[24..]
        );
        let json = serde_json::to_string(snap).map_err(std::io::Error::other)?;
        crate::identity::write_atomic(&dir.join(name), &json)?;
        for (path, _, _) in self.snapshots(bot).into_iter().skip(MEMORY_SNAPSHOTS) {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }

    /// Copias de un bot, de la más reciente a la más antigua.
    fn snapshots(&self, bot: BotId) -> Vec<(PathBuf, MemorySnapshotInfo, Snapshot)> {
        let Ok(dir) = std::fs::read_dir(self.snapshot_dir(bot)) else {
            return Vec::new();
        };
        let mut out: Vec<(PathBuf, MemorySnapshotInfo, Snapshot)> = dir
            .flatten()
            .map(|d| d.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter_map(|p| {
                let snap: Snapshot =
                    serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
                let id = p.file_stem()?.to_string_lossy().into_owned();
                let info = MemorySnapshotInfo {
                    id,
                    created_at_ms: snap.created_at_ms,
                    reason: snap.reason.clone(),
                    entries: memory::parse(&snap.before).len() as u32,
                };
                Some((p, info, snap))
            })
            .collect();
        out.sort_by(|a, b| b.1.id.cmp(&a.1.id));
        out
    }

    /// Deshace el último cambio automático de la memoria: vuelve a la copia de antes,
    /// conserva lo apuntado después y quita del archivo lo que se añadió.
    pub(crate) fn undo_memory(&self, bot_id: BotId) -> Result<BotMemory, Failure> {
        let bot = self.active_bot(bot_id)?;
        let mem = {
            let _guard = lock(&self.memory_lock);
            let (path, _, snap) = self.snapshots(bot_id).into_iter().next().ok_or_else(|| {
                not_found(format!(
                    "no hay nada que deshacer en la memoria de {}",
                    bot.name
                ))
            })?;
            let file = self
                .identity
                .bot_file(bot_id, BOT_FILE_MEMORY)
                .map_err(identity_failure)?;
            let now: Vec<Entry> = memory::parse(&file.content);
            let after: HashSet<&str> = snap.after_ids.iter().map(String::as_str).collect();
            let later: Vec<Entry> = now
                .iter()
                .zip(memory::ids(&now))
                .filter(|(_, id)| !after.contains(id.as_str()))
                .map(|(e, _)| e.clone())
                .collect();
            let content = if later.is_empty() {
                snap.before.clone()
            } else {
                let mut restored = memory::parse(&snap.before);
                restored.extend(later);
                memory::render(&restored)
            };
            if content.len() > MAX_MEMORY_BYTES {
                return Err(bad(
                    "la memoria de antes, con lo apuntado después, no cabe: olvida algo antes de \
                     deshacer",
                ));
            }
            let written = self
                .identity
                .write_bot_file(bot_id, BOT_FILE_MEMORY, &content)
                .map_err(identity_failure)?;
            if let Some(a) = &snap.archive {
                remove_appended(&self.identity.bot_dir(bot_id).join(&a.file), &a.appended);
            }
            let _ = std::fs::remove_file(&path);
            tracing::info!(bot = %bot_id, reason = %snap.reason, "memoria: cambio deshecho");
            let entries = memory::parse(&content);
            Self::memory_reply(bot_id, &entries, written.path, content.len())
        };
        self.reindex_memory(bot_id, true);
        self.emit(Event::MemoryChanged { bot_id });
        self.emit_tidy(&bot);
        Ok(mem)
    }
}

/// Cuándo toca el próximo ordenado: un plazo después del último (un día tras un fallo) o,
/// si nunca se ha hecho, desde que se empezó a contar. `None`: ya.
fn due_at(config: &MemoryTidyConfig, t: &StoredTidy) -> Option<i64> {
    let every = i64::from(config.every_days) * DAY_MS;
    let base = t.last_run_ms.or(t.since_ms)?;
    let wait = match t.last_outcome {
        Some(MemoryTidyOutcome::Failed) => every.min(RETRY_MS),
        _ => every,
    };
    Some(base + wait)
}

/// Añade `block` al archivo del año (con su cabecera si es nuevo).
fn append_archive(path: &Path, today: &str, block: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        crate::identity::private_dir(dir)?;
    }
    let fresh = std::fs::metadata(path)
        .map(|m| m.len() == 0)
        .unwrap_or(true);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    if fresh {
        f.write_all(tidy::archive_header(today).as_bytes())?;
    }
    f.write_all(block.as_bytes())
}

/// Quita del final del archivo lo que se añadió (si sigue al final; si no, lo deja).
fn remove_appended(path: &Path, appended: &str) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    if let Some(rest) = text.strip_suffix(appended) {
        let rest = if rest.trim().starts_with("# Archivo") && !rest.contains("\n## ") {
            ""
        } else {
            rest
        };
        if let Err(e) = crate::identity::write_atomic(path, rest) {
            tracing::warn!("no se pudo quitar del archivo de la memoria: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{MemoryChangeKind, MemoryOrigin};
    use serde_json::json;

    /// Hub con Lumi y una memoria de partida. Devuelve también los ids.
    fn setup() -> (Arc<Hub>, Bot, Vec<String>) {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[]);
        for (text, origin) in [
            ("Le gusta el café solo.", MemoryOrigin::Bot),
            ("Toma el café sin azúcar.", MemoryOrigin::Bot),
            ("Vive en Lugo.", MemoryOrigin::Person),
            ("Está revisando el PR #12.", MemoryOrigin::Bot),
        ] {
            hub.add_memory(bot.id, text, origin).unwrap();
        }
        let ids = hub
            .bot_memory(bot.id)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.id)
            .collect();
        (hub, bot, ids)
    }

    /// Guion del motor de pruebas: una entrada con una línea `[fake] /say <json>` (el motor
    /// responde exactamente eso). Va al final, así que no cambia los ids de las demás.
    fn script(hub: &Hub, bot: &Bot, answer: serde_json::Value) {
        hub.add_memory(
            bot.id,
            &format!("Guion de pruebas:\n[fake] /say {answer}"),
            MemoryOrigin::Person,
        )
        .unwrap();
    }

    async fn run(hub: &Arc<Hub>, bot: &Bot, manual: bool) -> MemoryTidyOutcome {
        let (o, handle) = hub.start_memory_tidy(bot, now_ms(), manual).await.unwrap();
        if let Some(h) = handle {
            h.await.unwrap();
            return hub.stored_tidy(bot.id).last_outcome.unwrap();
        }
        o
    }

    fn disk(hub: &Hub, bot: &Bot) -> String {
        hub.identity
            .bot_file(bot.id, BOT_FILE_MEMORY)
            .unwrap()
            .content
    }

    #[tokio::test]
    async fn proposes_one_card_applies_it_and_undoes_it() {
        let (hub, bot, ids) = setup();
        let mut events = hub.subscribe();
        script(
            &hub,
            &bot,
            json!({
                "summary": "Junto lo del café y archivo el PR.",
                "changes": [
                    {"op": "merge", "ids": [ids[0], ids[1]], "text": "Café solo, sin azúcar."},
                    {"op": "archive", "id": ids[3], "reason": "ya está en el diario"},
                    {"op": "archive", "id": ids[2]},
                ]
            }),
        );
        let before = disk(&hub, &bot);
        assert_eq!(run(&hub, &bot, false).await, MemoryTidyOutcome::Proposed);
        // La memoria no cambia hasta aceptar.
        assert_eq!(disk(&hub, &bot), before);
        let cards: Vec<Suggestion> = hub
            .list_suggestions(false)
            .await
            .unwrap()
            .into_iter()
            .filter(|s| s.kind == SuggestionKind::Memory)
            .collect();
        assert_eq!(cards.len(), 1);
        let card = &cards[0];
        assert_eq!(card.bot_id, bot.id);
        assert!(
            card.title.contains("1 fusión, 1 al archivo"),
            "{}",
            card.title
        );
        let draft = card.memory.as_deref().unwrap();
        assert_eq!(draft.changes.len(), 2);
        assert_eq!(draft.entries_before, 5);
        assert_eq!(draft.entries_after, 3);
        assert_eq!(draft.engine, "fake");
        // La entrada de la persona no se toca: el daemon la descarta.
        assert_eq!(draft.dropped.len(), 1);
        assert!(
            draft.dropped[0].contains("protegida"),
            "{:?}",
            draft.dropped
        );
        assert_eq!(draft.changes[0].kind, MemoryChangeKind::Merge);
        let mut saw = false;
        while let Ok(ev) = events.try_recv() {
            saw |= matches!(ev, Event::SuggestionChanged { ref suggestion } if suggestion.id == card.id);
        }
        assert!(saw);
        let info = hub.get_memory_tidy(bot.id).unwrap();
        assert_eq!(info.pending, Some(card.id));
        // Con una propuesta sin decidir, ni la pasada programada ni la manual se lanzan.
        assert_eq!(run(&hub, &bot, false).await, MemoryTidyOutcome::Skipped);
        assert_eq!(
            hub.start_memory_tidy(&bot, now_ms(), true)
                .await
                .unwrap_err()
                .0,
            ErrorCode::Conflict
        );

        // Aceptar aplica y archiva.
        let accepted = hub.accept_suggestion(card.id).await.unwrap();
        assert_eq!(accepted.state, SuggestionState::Accepted);
        assert!(
            accepted
                .result
                .as_deref()
                .unwrap()
                .contains("memoria ordenada")
        );
        let after = disk(&hub, &bot);
        assert!(after.contains("Café solo, sin azúcar."), "{after}");
        assert!(
            !after.contains("sin azúcar.\n- [") || !after.contains("Toma el café"),
            "{after}"
        );
        assert!(!after.contains("PR #12"), "{after}");
        assert!(after.contains("Vive en Lugo."), "{after}");
        let archive = std::fs::read_to_string(tidy::archive_path(
            &hub.identity.bot_dir(bot.id),
            &memory::today(),
        ))
        .unwrap();
        assert!(archive.contains("Está revisando el PR #12."), "{archive}");
        assert!(archive.contains("Toma el café sin azúcar."), "{archive}");
        let info = hub.get_memory_tidy(bot.id).unwrap();
        assert_eq!(info.snapshots.len(), 1);
        assert_eq!(info.snapshots[0].reason, "ordenado");
        assert_eq!(info.pending, None);
        // La memoria ordenada no se vuelve a ordenar hasta que cambie.
        assert_eq!(run(&hub, &bot, false).await, MemoryTidyOutcome::Unchanged);

        // Algo apuntado después se conserva al deshacer.
        hub.add_memory(bot.id, "Nuevo dato.", MemoryOrigin::Bot)
            .unwrap();
        let m = hub.undo_memory(bot.id).unwrap();
        let texts: Vec<_> = m.entries.iter().map(|e| e.text.as_str()).collect();
        assert!(texts.contains(&"Toma el café sin azúcar."), "{texts:?}");
        assert!(texts.contains(&"Está revisando el PR #12."), "{texts:?}");
        assert_eq!(texts.last(), Some(&"Nuevo dato."));
        assert_eq!(m.entries.len(), 6);
        let archive = std::fs::read_to_string(tidy::archive_path(
            &hub.identity.bot_dir(bot.id),
            &memory::today(),
        ))
        .unwrap_or_default();
        assert!(!archive.contains("PR #12"), "{archive}");
        assert!(hub.get_memory_tidy(bot.id).unwrap().snapshots.is_empty());
        assert_eq!(hub.undo_memory(bot.id).unwrap_err().0, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn rejecting_keeps_the_memory_and_a_bad_answer_fails() {
        let (hub, bot, ids) = setup();
        script(
            &hub,
            &bot,
            json!({"changes": [{"op": "archive", "id": ids[3]}]}),
        );
        assert_eq!(run(&hub, &bot, true).await, MemoryTidyOutcome::Proposed);
        let card = hub.pending_tidy(bot.id).unwrap();
        let before = disk(&hub, &bot);
        hub.reject_suggestion(card.id).await.unwrap();
        assert_eq!(disk(&hub, &bot), before);
        // La memoria no cambió: la programada no vuelve a proponer lo mismo.
        assert_eq!(run(&hub, &bot, false).await, MemoryTidyOutcome::Unchanged);

        // Respuesta que no es JSON: falla, sin tarjeta.
        hub.add_memory(
            bot.id,
            "Guion:\n[fake] /say No sé ordenar.",
            MemoryOrigin::Bot,
        )
        .unwrap();
        assert_eq!(run(&hub, &bot, false).await, MemoryTidyOutcome::Failed);
        assert!(hub.pending_tidy(bot.id).is_none());
        let note = hub.stored_tidy(bot.id).last_note.unwrap();
        assert!(note.contains("JSON"), "{note}");

        // Un motor que intenta usar una herramienta se corta.
        hub.add_memory(bot.id, "Guion:\n[fake] /run ls", MemoryOrigin::Bot)
            .unwrap();
        assert_eq!(run(&hub, &bot, true).await, MemoryTidyOutcome::Failed);
        let note = hub.stored_tidy(bot.id).last_note.unwrap();
        assert!(note.contains("herramienta (fake_bash)"), "{note}");

        // Nada que ordenar.
        hub.add_memory(
            bot.id,
            "Guion:\n[fake] /say {\"summary\": \"Nada\", \"changes\": []}",
            MemoryOrigin::Bot,
        )
        .unwrap();
        assert_eq!(run(&hub, &bot, true).await, MemoryTidyOutcome::Clean);
    }

    #[tokio::test]
    async fn accepting_a_stale_draft_is_a_conflict() {
        let (hub, bot, ids) = setup();
        script(
            &hub,
            &bot,
            json!({"changes": [{"op": "archive", "id": ids[3]}]}),
        );
        assert_eq!(run(&hub, &bot, true).await, MemoryTidyOutcome::Proposed);
        let card = hub.pending_tidy(bot.id).unwrap();
        // La persona edita la entrada entre medias.
        hub.update_memory(bot.id, &ids[3], "Ya revisó el PR #12.")
            .unwrap();
        let err = hub.accept_suggestion(card.id).await.unwrap_err();
        assert_eq!(err.0, ErrorCode::Conflict, "{}", err.1);
        assert!(err.1.contains("ha cambiado"), "{}", err.1);
        assert!(disk(&hub, &bot).contains("Ya revisó el PR #12."));
        // Sigue pendiente: la persona puede descartarla.
        assert!(hub.pending_tidy(bot.id).is_some());
    }

    #[tokio::test]
    async fn expired_entries_go_to_the_archive_once_a_day_and_can_be_undone() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[]);
        let today = memory::today();
        hub.add_memory_until(bot.id, "Está de viaje.", MemoryOrigin::Person, Some(&today))
            .unwrap();
        hub.add_memory(bot.id, "Le gusta el té.", MemoryOrigin::Bot)
            .unwrap();
        // Una fecha pasada no se admite al apuntar.
        assert!(
            hub.add_memory_until(bot.id, "x", MemoryOrigin::Person, Some("2000-01-01"))
                .is_err()
        );
        // Hoy aún vale.
        assert_eq!(hub.expire_memory(&bot, &today).unwrap(), 0);
        // Mañana, no.
        let tomorrow = format!(
            "{}",
            today
                .parse::<jiff::civil::Date>()
                .unwrap()
                .tomorrow()
                .unwrap()
        );
        assert_eq!(hub.expire_memory(&bot, &tomorrow).unwrap(), 1);
        let m = hub.bot_memory(bot.id).unwrap();
        assert_eq!(m.entries.len(), 1);
        assert_eq!(m.entries[0].text, "Le gusta el té.");
        let info = hub.get_memory_tidy(bot.id).unwrap();
        assert_eq!(info.snapshots[0].reason, "caducadas");
        let m = hub.undo_memory(bot.id).unwrap();
        assert_eq!(m.entries.len(), 2);
        assert_eq!(m.entries[0].until.as_deref(), Some(today.as_str()));

        // El planificador lo hace una vez al día y lo apunta.
        hub.run_due_memory_tidies(now_ms()).await;
        hub.run_due_memory_tidies(now_ms()).await;
        assert_eq!(hub.stored_tidy(bot.id).expired_day, Some(today));
    }

    #[tokio::test]
    async fn pins_protect_and_the_schedule_waits_its_turn() {
        let (hub, bot, ids) = setup();
        // La persona fija la del PR: ya no se puede archivar.
        let m = hub.pin_memory(bot.id, &ids[3], true, None).unwrap();
        let pinned = m.entries.iter().find(|e| e.pinned).unwrap();
        assert!(pinned.protected);
        assert!(disk(&hub, &bot).contains("· bot · fijada] Está revisando el PR #12."));
        script(
            &hub,
            &bot,
            json!({"changes": [{"op": "archive", "id": pinned.id}]}),
        );
        assert_eq!(run(&hub, &bot, true).await, MemoryTidyOutcome::Clean);
        assert!(hub.pending_tidy(bot.id).is_none());

        // Programado: la primera vez solo empieza a contar; toca a los 7 días.
        let now = now_ms();
        hub.set_memory_tidy(
            bot.id,
            MemoryTidyConfig {
                every_days: 7,
                ..Default::default()
            },
        )
        .unwrap();
        let mut t = hub.stored_tidy(bot.id);
        t.last_run_ms = None;
        t.since_ms = Some(now);
        hub.save_stored_tidy(bot.id, &t);
        assert!(hub.run_due_memory_tidies(now + DAY_MS).await.is_empty());
        let info = hub.get_memory_tidy(bot.id).unwrap();
        assert_eq!(info.next_run_ms, Some(now + 7 * DAY_MS));

        // Configuración: motor desconocido o plazo fuera de rango, no.
        for bad_cfg in [
            MemoryTidyConfig {
                engine: Some("nada:x".into()),
                ..Default::default()
            },
            MemoryTidyConfig {
                every_days: 0,
                ..Default::default()
            },
        ] {
            assert_eq!(
                hub.set_memory_tidy(bot.id, bad_cfg).unwrap_err().0,
                ErrorCode::BadRequest
            );
        }
        let info = hub
            .set_memory_tidy(
                bot.id,
                MemoryTidyConfig {
                    engine: Some(" fake ".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(info.config.engine.as_deref(), Some("fake"));
        assert!(info.custom);
    }

    #[tokio::test]
    async fn interrupted_passes_are_marked_failed() {
        let (hub, bot, _) = setup();
        let t = StoredTidy {
            last_outcome: Some(MemoryTidyOutcome::Running),
            ..Default::default()
        };
        hub.save_stored_tidy(bot.id, &t);
        assert_eq!(hub.drop_interrupted_tidies(), 1);
        assert_eq!(
            hub.stored_tidy(bot.id).last_outcome,
            Some(MemoryTidyOutcome::Failed)
        );
    }

    #[test]
    fn due_dates() {
        let c = MemoryTidyConfig::default();
        let mut t = StoredTidy::default();
        assert_eq!(due_at(&c, &t), None);
        t.since_ms = Some(0);
        assert_eq!(due_at(&c, &t), Some(7 * DAY_MS));
        t.last_run_ms = Some(DAY_MS);
        t.last_outcome = Some(MemoryTidyOutcome::Failed);
        assert_eq!(due_at(&c, &t), Some(2 * DAY_MS));
    }
}
