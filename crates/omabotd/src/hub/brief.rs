//! Parte diario (#356): una tarjeta al día, construida en código y editada en su sitio.
//!
//! - **Planificador** ([`Hub::spawn_brief_watch`]): mira cada minuto y cuando pasa algo que
//!   puede cambiar el parte (tareas, preguntas, rutinas, sugerencias, la bandeja). Si hoy aún
//!   no hay parte y ya es la hora ([`BriefConfig::at`] en su zona), lo publica; si no, pone al
//!   día el último.
//! - **Publicar** es un mensaje de sistema en el canal del bot principal (el Coordinador),
//!   sin turno. **Poner al día** recalcula el contenido y, si ha cambiado, edita ese mismo
//!   mensaje (`message_updated`), como mucho una vez cada `OMABOT_BRIEF_EDIT_S` (60 s). El
//!   parte de ayer deja de editarse cuando sale el de hoy.
//! - **Sin modelo**: todo sale de la bandeja ([`Hub::attention`]), las tareas, las
//!   ejecuciones de rutinas, la línea de tiempo (esperas por el límite de uso) y el inhibidor
//!   de suspensión. El único turno posible es el comentario del Coordinador, apagado por
//!   defecto ([`BriefConfig::comment`]): una sesión aparte que puede callar (`NO_REPLY`).
//! - **Diario**: cada tarea que se fusiona deja una línea en
//!   `<datos>/bots/<Coordinador>/memory/journal/AAAA-MM.md` (ver `crate::brief`).
//!
//! El reloj llega de fuera (`now`), así que los tests lo eligen.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    AttentionKind, Author, Bot, BotId, Brief, BriefConfig, BriefContent, BriefItem,
    BriefRoutineRuns, BriefSection, DEFAULT_BRIEF_LIST, ErrorCode, Event, KeepAwakeMode,
    MAX_ATTENTION_TITLE_CHARS, MAX_BRIEF_LIST, Message, MessageId, Reply, RoutineRunStatus, Task,
    TaskState, TimelineItem, now_ms,
};
use tokio::sync::{Notify, broadcast};
use uuid::Uuid;

use super::{Failure, Hub, USAGE_LIMIT_TOOL, bad, lock};
use crate::brief::{
    append_journal, append_routine_journal, comment_prompt, duration, journal_line, local_day,
    past_brief_time, render, routine_journal_line,
};
use crate::config::ENV_BRIEF;
use crate::silence::TurnMode;

/// Cada cuánto mira el planificador aunque no pase nada.
const TICK: Duration = Duration::from_secs(60);
/// Tras un evento, cuánto se espera para agrupar ráfagas.
const DEBOUNCE: Duration = Duration::from_secs(2);
/// Clave de la configuración en `daemon_settings`.
const SETTING_KEY: &str = "brief";
/// Un parte más antiguo que esto ya no se pone al día (el daemon estuvo parado o el parte
/// apagado): el siguiente sale nuevo.
const MAX_REFRESH_AGE_MS: i64 = 36 * 3600 * 1000;
/// Si no hay parte anterior, el primero cuenta desde un día antes.
const FIRST_WINDOW_MS: i64 = 24 * 3600 * 1000;
/// El tiempo despierto se cuenta en tramos de 10 min: no edita el parte a cada minuto.
const AWAKE_STEP_MS: u64 = 10 * 60_000;
/// Tareas fusionadas que se repasan al arrancar por si alguna no llegó al diario.
const JOURNAL_SWEEP_MS: i64 = 7 * 24 * 3600 * 1000;

/// Estado en memoria del parte.
pub(crate) struct BriefState {
    /// Una sola comprobación a la vez (el planificador y `run_brief`).
    tick: Mutex<()>,
    /// Última edición de cada parte (mensaje) en esta ejecución del daemon.
    last_edit: Mutex<HashMap<MessageId, i64>>,
    /// Tiempo despierto acumulado (ms) cuando salió el parte de cada día.
    awake_base: Mutex<HashMap<String, u64>>,
    /// Cerrojo de las escrituras del diario.
    journal: Mutex<()>,
    /// Despierta al planificador (configuración cambiada).
    wake: Notify,
}

impl BriefState {
    pub(crate) fn new() -> Self {
        Self {
            tick: Mutex::new(()),
            last_edit: Mutex::new(HashMap::new()),
            awake_base: Mutex::new(HashMap::new()),
            journal: Mutex::new(()),
            wake: Notify::new(),
        }
    }
}

/// ¿Puede este evento cambiar el parte o el diario?
fn touches_brief(event: &Event) -> bool {
    matches!(
        event,
        Event::TaskCreated { .. }
            | Event::TaskUpdated { .. }
            | Event::QuestionAsked { .. }
            | Event::QuestionAnswered { .. }
            | Event::QuestionExpired { .. }
            | Event::RoutineRun { .. }
            | Event::RoutineChanged { .. }
            | Event::RoutineDeleted { .. }
            | Event::RoutineProposalChanged { .. }
            | Event::SuggestionChanged { .. }
            | Event::AttentionChanged { .. }
            | Event::MergeChanged { .. }
            | Event::BotCreated { .. }
            | Event::BotDeleted { .. }
            | Event::QueueChanged { .. }
    )
}

fn short(id: &Uuid) -> String {
    let s = id.simple().to_string();
    s[s.len() - 6..].to_owned()
}

impl Hub {
    // ───────────────────────────── Configuración ─────────────────────────────

    /// Configuración efectiva: la guardada o la de fábrica (con `OMABOT_BRIEF_AT`).
    pub(crate) fn brief_config(&self) -> BriefConfig {
        self.db(|s| s.get_setting(SETTING_KEY))
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_else(|| BriefConfig {
                at: self.config.brief.default_at.clone(),
                ..Default::default()
            })
    }

    pub(crate) fn set_brief_config(&self, mut config: BriefConfig) -> Result<BriefConfig, Failure> {
        config.at = config.at.trim().to_owned();
        config.tz = config
            .tz
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        config.validate().map_err(bad)?;
        crate::routines::time_zone(config.tz.as_deref()).map_err(bad)?;
        // `08:5` → `08:05`: lo que se guarda y se enseña, siempre igual.
        let m = config.minute().map_err(bad)?;
        config.at = format!("{:02}:{:02}", m / 60, m % 60);
        let json = serde_json::to_string(&config)
            .map_err(|e| (ErrorCode::Internal, format!("configuración del parte: {e}")))?;
        self.dbx(|s| s.put_setting(SETTING_KEY, &json))?;
        tracing::info!(hora = %config.at, encendido = config.enabled, "parte diario configurado");
        self.briefs.wake.notify_one();
        Ok(config)
    }

    /// El último parte y la configuración.
    pub(crate) fn get_brief(&self) -> Result<(Option<Brief>, BriefConfig), Failure> {
        let latest = self.dbx(|s| s.list_briefs(1))?.into_iter().next();
        Ok((latest, self.brief_config()))
    }

    /// Respuesta `brief`: el parte, el texto de su mensaje y la configuración.
    pub(crate) fn brief_reply(&self, brief: Option<Brief>, config: BriefConfig) -> Reply {
        let text = brief
            .as_ref()
            .and_then(|b| self.db(|s| s.get_message(b.message_id)).ok().flatten())
            .map(|m| m.text);
        Reply::Brief {
            brief: brief.map(Box::new),
            text,
            config,
        }
    }

    pub(crate) fn list_briefs(&self, limit: Option<u32>) -> Result<Vec<Brief>, Failure> {
        let limit = limit.unwrap_or(DEFAULT_BRIEF_LIST).clamp(1, MAX_BRIEF_LIST);
        self.dbx(|s| s.list_briefs(limit))
    }

    /// `omabot parte --ahora`: publica el de hoy o pone al día el último, sin esperar.
    pub(crate) fn run_brief_now(self: &Arc<Self>) -> Result<Brief, Failure> {
        self.brief_tick(now_ms(), true)?
            .ok_or_else(|| (ErrorCode::Internal, "no se pudo hacer el parte".into()))
    }

    /// Línea `brief` de `omabot doctor`.
    pub(crate) fn brief_doctor_check(&self) -> omabot_proto::DoctorCheck {
        use omabot_proto::{DoctorCheck, DoctorStatus};
        let config = self.brief_config();
        let (status, detail, suggestion) = if self.config.brief.off {
            (DoctorStatus::Ok, format!("apagado ({ENV_BRIEF}=off)"), None)
        } else if !config.enabled {
            (
                DoctorStatus::Ok,
                "apagado".to_owned(),
                Some("enciéndelo con `omabot parte config --on`".to_owned()),
            )
        } else {
            match crate::routines::time_zone(config.tz.as_deref()) {
                Ok(_) => (
                    DoctorStatus::Ok,
                    format!("cada día {}", config.describe()),
                    None,
                ),
                Err(e) => (
                    DoctorStatus::Warning,
                    e,
                    Some("cambia la zona con `omabot parte config --zona ZONA`".to_owned()),
                ),
            }
        };
        DoctorCheck {
            id: "brief".into(),
            status,
            critical: false,
            detail,
            suggestion,
        }
    }

    // ───────────────────────────── Planificador ─────────────────────────────

    /// Vigilante del parte y del diario: cada minuto y cuando pasa algo que lo cambia.
    pub(crate) fn spawn_brief_watch(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let mut rx = self.events.subscribe();
        let weak = Arc::downgrade(self);
        let off = self.config.brief.off;
        if off {
            tracing::info!("parte diario apagado ({ENV_BRIEF}=off)");
        }
        // Lo fusionado en la última semana que no llegó al diario (el daemon estaba parado).
        self.sweep_journal(now_ms());
        tokio::spawn(async move {
            loop {
                let Some(hub) = weak.upgrade() else { return };
                let dirty = tokio::select! {
                    msg = rx.recv() => match msg {
                        Ok(p) => {
                            if let Event::TaskUpdated { task } = &p.event {
                                hub.journal_task(task);
                            }
                            touches_brief(&p.event)
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => true,
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                    _ = hub.briefs.wake.notified() => true,
                    _ = tokio::time::sleep(TICK) => true,
                };
                if !dirty || off {
                    continue;
                }
                drop(hub);
                tokio::time::sleep(DEBOUNCE).await;
                let Some(hub) = weak.upgrade() else { return };
                loop {
                    match rx.try_recv() {
                        Ok(p) => {
                            if let Event::TaskUpdated { task } = &p.event {
                                hub.journal_task(task);
                            }
                        }
                        Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
                if hub.is_draining() {
                    continue;
                }
                if let Err((_, e)) = hub.brief_tick(now_ms(), false) {
                    tracing::warn!("parte diario: {e}");
                }
            }
        })
    }

    /// Mira el parte a `now`: si hoy no hay y ya es la hora, lo publica; si no, pone al día el
    /// último (como mucho una edición cada `min_edit_ms`). Con `force` (la persona), lo hace
    /// ya: aunque esté apagado, no sea la hora o se haya editado hace poco. Devuelve el parte
    /// publicado o editado, si lo hubo.
    pub(crate) fn brief_tick(
        self: &Arc<Self>,
        now: i64,
        force: bool,
    ) -> Result<Option<Brief>, Failure> {
        let _one = lock(&self.briefs.tick);
        let config = self.brief_config();
        if !force && (!config.enabled || self.config.brief.off) {
            return Ok(None);
        }
        let today = local_day(&config, now).map_err(bad)?;
        let latest = self.dbx(|s| s.list_briefs(1))?.into_iter().next();
        let have_today = latest.as_ref().is_some_and(|b| b.day == today);
        if !have_today && (force || past_brief_time(&config, now)) {
            // El primero espera a que la guía acabe, y no sale el mismo día de instalar.
            if !force && latest.is_none() {
                let installed = self.dbx(|s| s.installation_at_ms())?;
                if self.dbx(|s| s.onboarding_bot())?.is_some()
                    || local_day(&config, installed).map_err(bad)? == today
                {
                    return Ok(None);
                }
            }
            return self
                .publish_brief(&config, &today, latest.as_ref(), now)
                .map(Some);
        }
        let Some(brief) = latest else {
            return Ok(None);
        };
        if !force && now - brief.created_at_ms > MAX_REFRESH_AGE_MS {
            return Ok(None);
        }
        self.refresh_brief(&config, brief, now, force)
    }

    /// Bot principal con canal: donde sale el parte.
    fn brief_target(&self) -> Result<(Bot, omabot_proto::ChannelId), Failure> {
        let front = self
            .dbx(|s| s.front_bot())?
            .ok_or_else(|| (ErrorCode::Conflict, "no hay bot principal".to_owned()))?;
        let channel = front.channel_id.ok_or_else(|| {
            (
                ErrorCode::Conflict,
                format!("{} no tiene canal donde publicar el parte", front.name),
            )
        })?;
        Ok((front, channel))
    }

    fn publish_brief(
        self: &Arc<Self>,
        config: &BriefConfig,
        today: &str,
        previous: Option<&Brief>,
        now: i64,
    ) -> Result<Brief, Failure> {
        let (front, channel_id) = self.brief_target()?;
        let since = previous
            .map(|b| b.created_at_ms)
            .filter(|at| *at < now)
            .unwrap_or(now - FIRST_WINDOW_MS)
            .max(self.dbx(|s| s.installation_at_ms())?);
        let held = self.awake_held_ms();
        if let Some(ms) = held {
            lock(&self.briefs.awake_base).insert(today.to_owned(), ms);
        }
        let content = self.brief_content(today, since, now);
        let message = Message {
            id: omabot_store::new_id(),
            channel_id,
            author: Author::System,
            text: render(config, &content, now, since, now),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now,
            attachments: vec![],
        };
        let brief = Brief {
            day: today.to_owned(),
            bot_id: front.id,
            channel_id,
            message_id: message.id,
            since_ms: since,
            created_at_ms: now,
            updated_at_ms: now,
            content,
        };
        self.dbx(|s| s.insert_message(&message))?;
        self.dbx(|s| s.put_brief(&brief))?;
        lock(&self.briefs.last_edit).insert(message.id, now);
        tracing::info!(dia = %today, "parte diario publicado");
        self.emit(Event::MessageCreated {
            message: message.clone(),
        });
        self.emit(Event::BriefChanged {
            brief: Box::new(brief.clone()),
        });
        if config.comment && !self.is_draining() {
            let mode = TurnMode {
                may_be_silent: true,
                fresh_session: true,
            };
            match self.start_unposted_turn(&front, comment_prompt(&message.text), mode) {
                Ok(turn) => tracing::info!(%turn, "parte diario: turno de comentario"),
                Err(e) => tracing::warn!("parte diario: no se pudo lanzar el comentario: {e}"),
            }
        }
        Ok(brief)
    }

    fn refresh_brief(
        &self,
        config: &BriefConfig,
        mut brief: Brief,
        now: i64,
        force: bool,
    ) -> Result<Option<Brief>, Failure> {
        let content = self.brief_content(&brief.day, brief.since_ms, now);
        if content == brief.content {
            return Ok(force.then_some(brief));
        }
        let last = lock(&self.briefs.last_edit)
            .get(&brief.message_id)
            .copied()
            .unwrap_or(brief.updated_at_ms);
        if !force && now - last < self.config.brief.min_edit_ms {
            tracing::debug!("parte diario: cambio pendiente (edición reciente)");
            return Ok(None);
        }
        let text = render(config, &content, brief.created_at_ms, brief.since_ms, now);
        let Some(message) = self.dbx(|s| s.update_message_text(brief.message_id, &text))? else {
            // Alguien borró el mensaje: el parte se queda sin tarjeta hasta el siguiente.
            tracing::warn!(dia = %brief.day, "parte diario: su mensaje ya no existe");
            return Ok(None);
        };
        brief.content = content;
        brief.updated_at_ms = now;
        self.dbx(|s| s.put_brief(&brief))?;
        lock(&self.briefs.last_edit).insert(brief.message_id, now);
        tracing::debug!(dia = %brief.day, "parte diario puesto al día");
        self.emit(Event::MessageUpdated { message });
        self.emit(Event::BriefChanged {
            brief: Box::new(brief.clone()),
        });
        Ok(Some(brief))
    }

    /// Tiempo total con el inhibidor tomado, si se mantiene despierto el equipo.
    fn awake_held_ms(&self) -> Option<u64> {
        let st = self.awake.status();
        (st.mode != KeepAwakeMode::Off).then_some(st.held_ms)
    }

    // ───────────────────────────── Contenido ─────────────────────────────

    /// Lo que cuenta el parte del día `day`, desde `since` hasta `now`. Sin modelo ni red.
    pub(crate) fn brief_content(&self, day: &str, since: i64, now: i64) -> BriefContent {
        let names: HashMap<BotId, String> = self
            .db(|s| s.list_bots())
            .unwrap_or_default()
            .into_iter()
            .map(|b| (b.id, b.name))
            .collect();
        let name = |b: Option<BotId>| b.and_then(|b| names.get(&b).cloned());
        let clip =
            |t: &str| crate::redact::clip(&self.redact(t.trim()), MAX_ATTENTION_TITLE_CHARS).0;

        // La bandeja, ya redactada: «te necesita», PR listos, sugerencias y rutinas con fallos.
        let (mut needs, mut prs, mut suggestions, mut trouble) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        match self.attention() {
            Ok((items, _)) => {
                for i in items {
                    let item = BriefItem {
                        title: i.title.clone(),
                        key: Some(i.key.clone()),
                        task_id: i.task_id,
                        bot_id: i.bot_id,
                    };
                    match i.kind {
                        AttentionKind::PrReady => prs.push(item),
                        AttentionKind::Suggestion => suggestions.push(item),
                        AttentionKind::RoutineFailing => trouble.push(item),
                        // Las fallidas tienen su sección (las de desde el parte anterior).
                        AttentionKind::TaskFailed => {}
                        _ => needs.push(item),
                    }
                }
            }
            Err((_, e)) => tracing::warn!("parte diario: no se pudo leer la bandeja: {e}"),
        }

        // Tareas: cerradas y fallidas desde el parte anterior; en marcha, ahora.
        let closed = |state| matches!(state, TaskState::Merged | TaskState::Failed);
        let mut tasks: Vec<Task> = self
            .db(|s| s.tasks_in_or_since(None, in_progress_state, closed, since))
            .unwrap_or_default();
        tasks.sort_by_key(|t| std::cmp::Reverse(t.updated_at_ms));
        let task_item = |t: &Task| {
            let mut title = format!("«{}»", clip(&t.title));
            if let Some(n) = t.pr_number {
                title.push_str(&format!(" · PR #{n}"));
            }
            if let Some(b) = name(t.assigned_bot_id) {
                title.push_str(&format!(" · {b}"));
            }
            BriefItem {
                title,
                key: None,
                task_id: Some(t.id),
                bot_id: t.assigned_bot_id,
            }
        };
        let since_window = |t: &&Task| t.updated_at_ms >= since && t.updated_at_ms <= now;
        let done: Vec<BriefItem> = tasks
            .iter()
            .filter(|t| t.state == TaskState::Merged)
            .filter(since_window)
            .map(task_item)
            .collect();
        let failed: Vec<BriefItem> = tasks
            .iter()
            .filter(|t| t.state == TaskState::Failed)
            .filter(since_window)
            .map(task_item)
            .collect();
        let in_progress: Vec<BriefItem> = tasks
            .iter()
            .filter(|t| in_progress_state(t.state))
            .map(|t| {
                let mut item = task_item(t);
                item.title.push_str(&format!(" ({})", t.state.label()));
                item
            })
            .collect();

        // Mensajes en cola de los bots ocupados (#357): también es trabajo en marcha.
        let mut in_progress = in_progress;
        let mut queued: Vec<(BotId, usize)> = Vec::new();
        for q in self.list_queue(None).unwrap_or_default() {
            match queued.iter_mut().find(|(b, _)| *b == q.bot_id) {
                Some((_, n)) => *n += 1,
                None => queued.push((q.bot_id, 1)),
            }
        }
        for (bot, n) in queued {
            let who = name(Some(bot)).unwrap_or_else(|| "Un bot".into());
            in_progress.push(BriefItem {
                title: format!(
                    "{who} tiene {n} {} en cola",
                    if n == 1 { "mensaje" } else { "mensajes" }
                ),
                key: None,
                task_id: None,
                bot_id: Some(bot),
            });
        }

        // Rutinas: cómo acabaron sus ejecuciones desde el parte anterior.
        let mut runs = BriefRoutineRuns::default();
        for (status, n) in self
            .db(|s| s.routine_run_counts_since(since))
            .unwrap_or_default()
        {
            match status {
                RoutineRunStatus::Ok => runs.ok += n,
                RoutineRunStatus::Silent => runs.silent += n,
                RoutineRunStatus::Failed | RoutineRunStatus::Interrupted => runs.failed += n,
                RoutineRunStatus::SkippedPrecheck
                | RoutineRunStatus::SkippedUnchanged
                | RoutineRunStatus::SkippedOverlap
                | RoutineRunStatus::SkippedMissed
                | RoutineRunStatus::SkippedLimit
                | RoutineRunStatus::SkippedUnapproved => runs.skipped += n,
                RoutineRunStatus::Running | RoutineRunStatus::Cancelled => {}
            }
        }

        // Esperas por el límite de uso de los motores (la línea de tiempo las apunta).
        let config = self.brief_config();
        let mut waits: Vec<(i64, BriefItem)> = Vec::new();
        for e in self
            .db(|s| s.timeline_tool_since(USAGE_LIMIT_TOOL, since))
            .unwrap_or_default()
        {
            if e.ts_ms > now {
                continue;
            }
            let TimelineItem::Tool { duration_ms, .. } = &e.item else {
                continue;
            };
            let who = name(e.bot_id).unwrap_or_else(|| "Un bot".into());
            let wait = duration_ms
                .map(duration)
                .unwrap_or_else(|| "un rato".into());
            let at = crate::brief::hhmm(&config, e.ts_ms);
            waits.push((
                e.ts_ms,
                BriefItem {
                    title: format!(
                        "{who} esperó {wait} al reinicio del límite de uso de su motor (desde las {at})"
                    ),
                    key: None,
                    task_id: e.task_id,
                    bot_id: e.bot_id,
                },
            ));
        }
        waits.sort_by_key(|w| std::cmp::Reverse(w.0));

        // Tiempo despierto desde el parte (o desde que arrancó el daemon).
        let awake_ms = self.awake_held_ms().map(|held| {
            let base = lock(&self.briefs.awake_base).get(day).copied().unwrap_or(0);
            let ms = held.saturating_sub(base);
            ms - ms % AWAKE_STEP_MS
        });

        BriefContent {
            needs_you: BriefSection::of(needs),
            ready_prs: BriefSection::of(prs),
            done: BriefSection::of(done),
            failed: BriefSection::of(failed),
            in_progress: BriefSection::of(in_progress),
            routine_runs: runs,
            routine_trouble: BriefSection::of(trouble),
            suggestions: BriefSection::of(suggestions),
            usage_waits: BriefSection::of(waits.into_iter().map(|(_, i)| i).collect()),
            awake_ms,
            usage_yesterday: self.usage_of_day_before(now),
            approvals_yesterday: self.automatic_yesterday(now),
        }
    }

    // ───────────────────────────── Diario ─────────────────────────────

    /// Apunta en el diario del Coordinador una tarea fusionada (una sola vez).
    pub(crate) fn journal_task(&self, task: &Task) {
        if task.state != TaskState::Merged {
            return;
        }
        let Ok(Some(front)) = self.db(|s| s.front_bot()) else {
            return;
        };
        let config = self.brief_config();
        let Ok(day) = local_day(&config, task.updated_at_ms) else {
            return;
        };
        let bot = task
            .assigned_bot_id
            .and_then(|b| self.db(|s| s.get_bot(b)).ok().flatten())
            .map(|b| b.name);
        let title =
            crate::redact::clip(&self.redact(task.title.trim()), MAX_ATTENTION_TITLE_CHARS).0;
        let repo = task.repo.as_deref().map(|r| self.redact(r));
        let line = journal_line(
            &day,
            &title,
            task.pr_number.map(|n| (n, repo.as_deref())),
            bot.as_deref(),
            &task.id,
        );
        let _guard = lock(&self.briefs.journal);
        match append_journal(&self.identity.bot_dir(front.id), &day, &task.id, &line) {
            Ok(true) => tracing::debug!(tarea = %short(&task.id), "diario: tarea apuntada"),
            Ok(false) => {}
            Err(e) => tracing::warn!("diario: no se pudo escribir: {e}"),
        }
    }

    /// Apunta en el diario del bot de una rutina una ejecución que tuvo turno y terminó
    /// (hecha, sin novedades o fallida), una sola vez (#375).
    pub(crate) fn journal_routine_run(&self, run: &omabot_proto::RoutineRun) {
        if !matches!(
            run.status,
            RoutineRunStatus::Ok | RoutineRunStatus::Silent | RoutineRunStatus::Failed
        ) {
            return;
        }
        let Ok(Some(routine)) = self.db(|s| s.get_routine(run.routine_id)) else {
            return;
        };
        let config = self.brief_config();
        let Ok(day) = local_day(&config, run.ended_at_ms.unwrap_or(run.started_at_ms)) else {
            return;
        };
        let name =
            crate::redact::clip(&self.redact(routine.name.trim()), MAX_ATTENTION_TITLE_CHARS).0;
        let line = routine_journal_line(&day, &name, run.status.label(), &run.id);
        let _guard = lock(&self.briefs.journal);
        match append_routine_journal(&self.identity.bot_dir(run.bot_id), &day, &run.id, &line) {
            Ok(true) => {
                tracing::debug!(rutina = %short(&run.routine_id), "diario: rutina apuntada")
            }
            Ok(false) => {}
            Err(e) => tracing::warn!("diario: no se pudo escribir: {e}"),
        }
    }

    /// Repasa las tareas fusionadas en la última semana por si alguna no llegó al diario.
    fn sweep_journal(&self, now: i64) {
        let merged = self
            .db(|s| {
                let merged = |state| state == TaskState::Merged;
                s.tasks_in_or_since(None, |_| false, merged, now - JOURNAL_SWEEP_MS)
            })
            .unwrap_or_default();
        for t in merged
            .iter()
            .filter(|t| now - t.updated_at_ms <= JOURNAL_SWEEP_MS)
        {
            self.journal_task(t);
        }
    }
}

/// Tareas que el parte da por «en marcha».
fn in_progress_state(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Assigned
            | TaskState::InProgress
            | TaskState::PrOpen
            | TaskState::InReview
            | TaskState::ChangesRequested
            | TaskState::Stopped
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::TurnId;
    use omabot_proto::{Question, QuestionState, Urgency};

    fn utc_ms(civil: &str) -> i64 {
        let dt: jiff::civil::DateTime = civil.parse().unwrap();
        dt.to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    /// Hub con el parte a las 08:30 UTC.
    fn hub() -> Arc<Hub> {
        let hub = Hub::for_tests();
        // Una instalación antigua con la guía ya hecha.
        hub.dbx(|s| s.put_setting("installation_at_ms", "0"))
            .unwrap();
        hub.dbx(|s| s.put_setting("onboarding_bot", "")).unwrap();
        hub.set_brief_config(BriefConfig {
            tz: Some("UTC".into()),
            ..Default::default()
        })
        .unwrap();
        hub
    }

    fn task(hub: &Hub, title: &str, state: TaskState, at: i64, pr: Option<u64>) -> Task {
        let t = Task {
            id: Uuid::now_v7(),
            title: title.into(),
            description: None,
            state,
            repo: Some("equipo/proyecto".into()),
            issue_number: None,
            assigned_bot_id: Some(hub.test_front().id),
            worktree_path: None,
            branch: None,
            pr_number: pr,
            head_sha: pr.map(|_| "abc123".into()),
            created_by_bot_id: None,
            created_at_ms: at,
            updated_at_ms: at,
            waiting_for_check: None,
            note: None,
        };
        hub.dbx(|s| s.insert_task(&t)).unwrap();
        t
    }

    fn question(hub: &Hub, text: &str, at: i64) {
        let q = Question {
            id: Uuid::now_v7(),
            bot_id: hub.test_front().id,
            channel_id: None,
            question: text.into(),
            options: vec![],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: at,
            answered_at_ms: None,
            expires_at_ms: None,
            on_expiry: None,
            approval: None,
            grantable: false,
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        hub.dbx(|s| s.insert_question(&q)).unwrap();
    }

    fn channel_messages(hub: &Hub) -> Vec<Message> {
        let ch = hub.test_front().channel_id.unwrap();
        hub.dbx(|s| s.recent_messages(ch, 100)).unwrap()
    }

    #[tokio::test]
    async fn publishes_at_its_time_without_turns_and_edits_in_place() {
        let hub = hub();
        let mut rx = hub.events.subscribe();
        // Antes de la hora no hay parte.
        assert!(
            hub.brief_tick(utc_ms("2026-12-04T08:00"), false)
                .unwrap()
                .is_none()
        );
        assert!(channel_messages(&hub).is_empty());

        task(
            &hub,
            "Saludo",
            TaskState::Merged,
            utc_ms("2026-12-04T07:00"),
            Some(7),
        );
        task(
            &hub,
            "Vieja",
            TaskState::Merged,
            utc_ms("2026-12-01T07:00"),
            Some(3),
        );
        task(
            &hub,
            "Rota",
            TaskState::Failed,
            utc_ms("2026-12-04T06:00"),
            None,
        );
        task(
            &hub,
            "Lista",
            TaskState::AwaitingMerge,
            utc_ms("2026-12-04T06:00"),
            Some(9),
        );
        question(&hub, "¿Qué nombre le pongo?", utc_ms("2026-12-04T08:00"));

        let t0 = utc_ms("2026-12-04T08:31");
        let brief = hub.brief_tick(t0, false).unwrap().expect("parte nuevo");
        assert_eq!(brief.day, "2026-12-04");
        assert_eq!(brief.since_ms, t0 - FIRST_WINDOW_MS);
        let c = &brief.content;
        assert_eq!(c.done.total, 1, "solo lo fusionado desde el parte anterior");
        assert!(c.done.items[0].title.contains("«Saludo» · PR #7"), "{c:?}");
        assert_eq!(c.failed.total, 1);
        assert_eq!(c.ready_prs.total, 1);
        assert!(c.ready_prs.items[0].key.is_some(), "enlaza a la bandeja");
        assert_eq!(c.needs_you.total, 1);
        assert!(c.needs_you.items[0].title.contains("¿Qué nombre"), "{c:?}");

        let msgs = channel_messages(&hub);
        assert_eq!(msgs.len(), 1, "un solo mensaje");
        assert_eq!(msgs[0].author, Author::System);
        assert_eq!(msgs[0].id, brief.message_id);
        assert!(
            msgs[0].text.contains("**Cerradas (1)**"),
            "{}",
            msgs[0].text
        );
        // Ningún turno: ni respuestas ni bots pensando.
        assert!(lock(&hub.turns).is_empty(), "el parte no lanza turnos");

        // Otra comprobación el mismo día sin cambios: nada.
        assert!(hub.brief_tick(t0 + 120_000, false).unwrap().is_none());

        // Cambia algo: se edita el mismo mensaje, pero no antes del mínimo entre ediciones.
        task(&hub, "Otra", TaskState::Merged, t0 + 10_000, Some(8));
        assert!(
            hub.brief_tick(t0 + 30_000, false).unwrap().is_none(),
            "editado hace menos de un minuto: espera"
        );
        let edited = hub
            .brief_tick(t0 + 61_000, false)
            .unwrap()
            .expect("editado");
        assert_eq!(edited.message_id, brief.message_id);
        assert_eq!(edited.content.done.total, 2);
        let msgs = channel_messages(&hub);
        assert_eq!(msgs.len(), 1, "sigue habiendo un solo mensaje");
        assert!(
            msgs[0].text.contains("**Cerradas (2)**"),
            "{}",
            msgs[0].text
        );

        let mut created = 0;
        let mut updated = 0;
        while let Ok(p) = rx.try_recv() {
            match p.event {
                Event::MessageCreated { message } if message.id == brief.message_id => created += 1,
                Event::MessageUpdated { message } if message.id == brief.message_id => updated += 1,
                _ => {}
            }
        }
        assert_eq!((created, updated), (1, 1));

        // Al día siguiente sale otro, que cuenta desde el de hoy.
        let t1 = utc_ms("2026-12-05T08:30");
        let next = hub.brief_tick(t1, false).unwrap().expect("parte de mañana");
        assert_eq!(next.day, "2026-12-05");
        assert_eq!(next.since_ms, t0);
        assert_ne!(next.message_id, brief.message_id);
        assert_eq!(channel_messages(&hub).len(), 2);
        assert_eq!(hub.list_briefs(None).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn first_brief_waits_for_the_guide_and_the_day_after_installing() {
        let hub = hub();
        let front = hub.test_front();
        let installed = utc_ms("2026-12-04T18:25");
        hub.dbx(|s| s.put_setting("installation_at_ms", &installed.to_string()))
            .unwrap();
        hub.dbx(|s| s.put_setting("onboarding_bot", &front.id.to_string()))
            .unwrap();
        let (today, tomorrow) = (utc_ms("2026-12-04T18:31"), utc_ms("2026-12-05T08:31"));

        assert!(hub.brief_tick(tomorrow, false).unwrap().is_none());
        hub.dbx(|s| s.dismiss_onboarding(front.id)).unwrap();
        assert!(hub.brief_tick(today, false).unwrap().is_none());
        assert!(channel_messages(&hub).is_empty());

        // Al día siguiente sale, aunque esté todo tranquilo, y no cuenta antes de instalar.
        let brief = hub.brief_tick(tomorrow, false).unwrap().expect("parte");
        assert_eq!(brief.since_ms, installed);
        assert_eq!(channel_messages(&hub).len(), 1);
    }

    #[tokio::test]
    async fn brief_starts_at_installation_and_manual_request_is_preserved() {
        let hub = hub();
        let installed = utc_ms("2026-12-04T08:25");
        let now = utc_ms("2026-12-04T08:31");
        hub.dbx(|s| s.put_setting("installation_at_ms", &installed.to_string()))
            .unwrap();
        task(
            &hub,
            "Anterior a instalar",
            TaskState::Merged,
            installed - 60_000,
            Some(11),
        );

        assert!(hub.brief_tick(now, false).unwrap().is_none());
        assert!(channel_messages(&hub).is_empty());

        let brief = hub.brief_tick(now, true).unwrap().expect("petición manual");
        assert_eq!(brief.since_ms, installed);
        assert_eq!(brief.content.done.total, 0);
        assert_eq!(channel_messages(&hub).len(), 1);
    }

    #[tokio::test]
    async fn can_be_switched_off_or_moved_and_forced() {
        let hub = hub();
        let mut config = hub.brief_config();
        config.enabled = false;
        hub.set_brief_config(config.clone()).unwrap();
        assert!(
            hub.brief_tick(utc_ms("2026-12-04T09:00"), false)
                .unwrap()
                .is_none()
        );
        // Encendido y movido a las 10:05 (escrito «10:5»).
        config.enabled = true;
        config.at = "10:5".into();
        assert_eq!(hub.set_brief_config(config).unwrap().at, "10:05");
        assert!(
            hub.brief_tick(utc_ms("2026-12-04T10:00"), false)
                .unwrap()
                .is_none()
        );
        assert!(
            hub.brief_tick(utc_ms("2026-12-04T10:05"), false)
                .unwrap()
                .is_some()
        );
        // Una hora o zona inválidas no se guardan.
        let mut bad = hub.brief_config();
        bad.at = "24:00".into();
        assert!(hub.set_brief_config(bad).is_err());
        let mut bad = hub.brief_config();
        bad.tz = Some("Marte/Olimpo".into());
        assert!(hub.set_brief_config(bad).is_err());
        // A mano (`--ahora`), aunque esté apagado: pone al día el de hoy en su sitio.
        let mut off = hub.brief_config();
        off.enabled = false;
        hub.set_brief_config(off).unwrap();
        let forced = hub
            .brief_tick(utc_ms("2026-12-04T10:06"), true)
            .unwrap()
            .unwrap();
        assert_eq!(forced.day, "2026-12-04");
        assert_eq!(channel_messages(&hub).len(), 1);
        assert!(lock(&hub.turns).is_empty());
    }

    #[tokio::test]
    async fn the_optional_comment_is_one_turn_without_reposting_the_brief() {
        let hub = hub();
        let mut config = hub.brief_config();
        config.comment = true;
        hub.set_brief_config(config).unwrap();
        let brief = hub
            .brief_tick(utc_ms("2026-12-04T08:30"), false)
            .unwrap()
            .unwrap();
        let turns: Vec<TurnId> = lock(&hub.turns).keys().copied().collect();
        assert_eq!(turns.len(), 1, "un solo turno: el comentario");
        assert_eq!(
            hub.turn_mode(turns[0]),
            TurnMode {
                may_be_silent: true,
                fresh_session: true
            }
        );
        // El aviso del comentario no se publica: en el canal solo está el parte (y, al acabar,
        // la respuesta del bot).
        let _ = hub.await_turn(turns[0], Duration::from_secs(10)).await;
        let system: Vec<Message> = channel_messages(&hub)
            .into_iter()
            .filter(|m| m.author == Author::System)
            .collect();
        assert_eq!(system.len(), 1);
        assert_eq!(system[0].id, brief.message_id);
    }

    #[tokio::test]
    async fn journal_writes_merged_tasks_once() {
        let hub = hub();
        let at = utc_ms("2026-12-04T07:00");
        let t = task(&hub, "Saludo", TaskState::Merged, at, Some(7));
        let open = task(&hub, "Abierta", TaskState::PrOpen, at, Some(8));
        hub.journal_task(&t);
        hub.journal_task(&t);
        hub.journal_task(&open);
        let front = hub.test_front();
        let path = crate::brief::journal_path(&hub.identity.bot_dir(front.id), "2026-12-04");
        let text = std::fs::read_to_string(path).unwrap();
        assert_eq!(text.matches("· tarea ").count(), 1, "{text}");
        assert!(
            text.contains("- 2026-12-04 · «Saludo» · PR #7 (equipo/proyecto) · Coordi"),
            "{text}"
        );
    }
}
