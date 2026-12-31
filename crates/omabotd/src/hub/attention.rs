//! Bandeja «Te necesita» (#83) y no leídos compartidos.
//!
//! - [`Hub::attention`] arma la bandeja en cada petición, sin tabla propia: preguntas y
//!   aprobaciones pendientes (permisos del motor, setup de worktrees, `ask_human`), propuestas
//!   sin decidir (`USER.md`, configuración de bots, rutinas), tareas `awaiting_merge` (PR
//!   listo), tareas fallidas de la última semana, bots en `error` o `blocked` y rutinas que
//!   fallan seguido o se han pausado por fallos (#351). Los textos salen redactados y
//!   recortados.
//! - Los complementos añaden elementos con un [`AttentionProvider`] (p. ej. la fusión con
//!   aprobación de #68) y avisan de que su parte cambió con [`Hub::touch_attention`].
//! - [`Hub::spawn_attention_watch`] escucha el bus y, cuando algo que puede cambiar la bandeja
//!   pasa (o alguien la toca), la vuelve a calcular con un pequeño retardo para agrupar
//!   ráfagas. Si su huella cambia, emite `attention_changed {count, unread}`.
//! - Los no leídos son por canal, con la marca en el store (migración 0019): comunes a todos
//!   los clientes.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    AttentionItem, AttentionKind, BotId, BotState, ChannelSnooze, ChannelUnread, Dispatch,
    DispatchId, DispatchKind, DispatchState, ErrorCode, Event, FAILED_TASK_WINDOW_MS,
    MAX_ATTENTION_DETAIL_CHARS, MAX_ATTENTION_TITLE_CHARS, MessageId, QuestionId,
    ROUTINE_FAILING_STREAK, Reply, RoutineRunStatus, TaskId, TaskState, now_ms, sort_attention,
};
use tokio::sync::{Notify, broadcast};

use super::merge::{MCP_CLIENT, valid_sha};
use super::{Failure, Hub, bad, lock, not_found, store_failure};
use crate::peer_process::{Denial, ProcessReader};
use crate::redact;

/// Cuánto se espera tras un cambio antes de recalcular (agrupa ráfagas de eventos).
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Intento de trabajo en marcha de `bot`: el único al que se puede atribuir una pregunta suya.
fn live_work(d: &Dispatch, bot: BotId) -> bool {
    d.bot_id == bot && d.kind == DispatchKind::Work && d.state == DispatchState::Running
}

/// Origen de las preguntas de aprobación que no llevan `approval` (lo sabe quien pregunta).
pub(crate) const SOURCE_WORKTREE_SETUP: &str = "worktree_setup";

/// Origen del aviso de un bot parado en una tarea.
pub(crate) const SOURCE_TASK_STOPPED: &str = "task_stopped";

/// Fuente de elementos de la bandeja que no conoce el núcleo (un complemento, la fusión con
/// aprobación de #68…). Se llama con el store libre; no debe bloquear.
pub(crate) trait AttentionProvider: Send + Sync {
    fn items(&self, hub: &Hub) -> Vec<AttentionItem>;
}

/// Estado del hub para la bandeja.
#[derive(Default)]
pub(crate) struct AttentionState {
    /// Alguien ha tocado la bandeja fuera del bus (una marca de lectura, un complemento).
    notify: Notify,
    /// Huella de la última bandeja anunciada.
    last: Mutex<Option<u64>>,
    /// Último error de cada bot, para el detalle de `bot_error`.
    errors: Mutex<HashMap<BotId, String>>,
    incidents: Mutex<HashMap<BotId, i64>>,
    incident_states: Mutex<HashMap<BotId, BotState>>,
    /// Bots cuyo último error fue que su motor perdió la sesión (#371), con el motor.
    signed_out: Mutex<HashMap<BotId, (&'static str, String)>>,
    /// Origen de las preguntas que no se deduce de la pregunta (solo en memoria).
    sources: Mutex<HashMap<QuestionId, &'static str>>,
    /// Intento de trabajo (y su tarea) del turno autenticado que hizo cada pregunta (solo en
    /// memoria: tras reiniciar no hay vínculo). Ver [`Hub::link_question_to_work`].
    work: Mutex<HashMap<QuestionId, (DispatchId, TaskId)>>,
    providers: Mutex<Vec<Arc<dyn AttentionProvider>>>,
}

/// ¿Puede este evento cambiar la bandeja o los no leídos?
fn touches_attention(event: &Event) -> bool {
    matches!(
        event,
        Event::MessageCreated { .. }
            | Event::MessageDone { .. }
            | Event::TurnCancelled { .. }
            | Event::BotStateChanged { .. }
            | Event::BotCreated { .. }
            | Event::BotUpdated { .. }
            | Event::BotDeleted { .. }
            | Event::ChannelCreated { .. }
            | Event::ChannelUpdated { .. }
            | Event::TaskCreated { .. }
            | Event::TaskUpdated { .. }
            | Event::QuestionAsked { .. }
            | Event::QuestionAnswered { .. }
            | Event::QuestionExpired { .. }
            | Event::Error { .. }
            | Event::ProfileProposalChanged { .. }
            | Event::BotProposalChanged { .. }
            | Event::RoutineProposalChanged { .. }
            | Event::RoutineChanged { .. }
            | Event::RoutineDeleted { .. }
            | Event::SuggestionChanged { .. }
            | Event::DraftChanged { .. }
            | Event::MergeChanged { .. }
            | Event::DispatchUpdated { .. }
    )
}

/// Primera línea, redactada y recortada a `max`.
fn one_line(hub: &Hub, text: &str, max: usize) -> String {
    let first = text.trim().lines().next().unwrap_or_default().trim();
    redact::clip(&hub.redact(first), max).0
}

/// Texto completo, redactado y recortado a `max`. `None` si está vacío.
/// Una pregunta con la lista de lo que haría no se recorta como un resumen.
const MAX_QUESTION_DETAIL_CHARS: usize = 12_000;

fn detail(hub: &Hub, text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| redact::clip(&hub.redact(text), max).0)
}

/// Huella de la bandeja: qué elementos hay (su título y el encargo al que están vinculados), los
/// no leídos y los chats pospuestos o archivados (#381). Si una pregunta pierde su vínculo con el
/// encargo (`task_id`), la bandeja ha cambiado aunque siga igual.
fn fingerprint(
    items: &[AttentionItem],
    unread: &[ChannelUnread],
    snoozes: &[ChannelSnooze],
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for i in items {
        i.key.hash(&mut h);
        i.title.hash(&mut h);
        i.expires_at_ms.hash(&mut h);
        i.task_id.hash(&mut h);
    }
    for u in unread {
        u.channel_id.hash(&mut h);
        u.unread.hash(&mut h);
    }
    for s in snoozes {
        s.channel_id.hash(&mut h);
        s.kind.hash(&mut h);
        s.until_ms.hash(&mut h);
    }
    h.finish()
}

/// Avisos que pueden descartarse de uno en uno. PR listo es una decisión pendiente.
fn is_informative(kind: AttentionKind) -> bool {
    matches!(
        kind,
        AttentionKind::BotError
            | AttentionKind::TaskFailed
            | AttentionKind::PrReady
            | AttentionKind::Blocked
            | AttentionKind::SignedOut
            | AttentionKind::RoutineFailing
            | AttentionKind::DiskLow
            | AttentionKind::GatewayDelivery
    )
}

fn is_clearable(kind: AttentionKind) -> bool {
    is_informative(kind) && kind != AttentionKind::PrReady
}

fn valid_dismissal_key(key: &str) -> bool {
    let mut parts = key.split(':');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("pr_ready"), Some(task), Some(sha), None) => {
            task.parse::<TaskId>().is_ok() && valid_sha(sha)
        }
        (Some("task_failed"), Some(task), Some(generation), Some(attempt)) => {
            task.parse::<TaskId>().is_ok()
                && generation.parse::<u64>().is_ok_and(|value| value > 0)
                && (attempt == "sin-intento" || attempt.parse::<u32>().is_ok())
        }
        (Some(prefix), Some(_), None, None) => matches!(
            prefix,
            "task_failed"
                | "bot_error"
                | "blocked"
                | "signed_out"
                | "disk_low"
                | "gateway_delivery"
                | "gateway_circuit"
                | "gateway_incidents"
        ),
        (Some(prefix), Some(_), Some(_), None) => matches!(
            prefix,
            "task_failed"
                | "bot_error"
                | "blocked"
                | "signed_out"
                | "routine_failing"
                | "routine_paused"
                | "gateway_circuit"
                | "gateway_incidents"
        ),
        _ => false,
    }
}

/// Elementos y no leídos en total. Los de los chats pospuestos o archivados no cuentan: no
/// deben llamar la atención mientras tanto.
fn totals(
    items: &[AttentionItem],
    unread: &[ChannelUnread],
    snoozes: &[ChannelSnooze],
) -> (u32, u32) {
    let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
    let unread = unread
        .iter()
        .filter(|u| !snoozes.iter().any(|s| s.channel_id == u.channel_id))
        .fold(0u32, |acc, u| acc.saturating_add(u.unread));
    (count, unread)
}

impl Hub {
    fn next_attention_incident(&self, bot: BotId) {
        let mut incidents = lock(&self.attention.incidents);
        let incident = incidents.entry(bot).or_insert(0);
        *incident = now_ms().max(incident.saturating_add(1));
    }

    /// Registra una fuente de elementos de la bandeja (ver [`AttentionProvider`]).
    #[allow(dead_code)] // El primer usuario es la fusión con aprobación (#68).
    pub(crate) fn add_attention_provider(&self, provider: Arc<dyn AttentionProvider>) {
        lock(&self.attention.providers).push(provider);
        self.touch_attention();
    }

    /// Pide recalcular la bandeja (algo suyo ha cambiado fuera del bus de eventos).
    pub(crate) fn touch_attention(&self) {
        self.attention.notify.notify_one();
    }

    /// De dónde sale una pregunta, si se apuntó con [`Hub::tag_question`].
    pub(crate) fn question_source(&self, id: QuestionId) -> Option<&'static str> {
        lock(&self.attention.sources).get(&id).copied()
    }

    /// Apunta de dónde sale una pregunta cuando no se deduce de ella.
    pub(crate) fn tag_question(&self, id: QuestionId, source: &'static str) {
        lock(&self.attention.sources).insert(id, source);
    }

    /// Vincula una pregunta recién hecha con el intento de trabajo de su turno, solo si es
    /// inequívoco. Hace falta el turno de la credencial (`turn`, nunca uno de los argumentos);
    /// el intento abierto del bot que pregunta, de trabajo y en marcha, tiene que ser el que
    /// abrió ese turno o el delegado en él. Si no, no hay vínculo: la bandeja no la atribuye.
    pub(crate) fn link_question_to_work(
        &self,
        id: QuestionId,
        bot: BotId,
        turn: Option<MessageId>,
    ) {
        let Some(turn) = turn else { return };
        let Some(d) = self.open_dispatch(bot) else {
            return;
        };
        if live_work(&d, bot)
            && (d.turn_id == Some(turn) || self.delegated_work(turn) == Some(d.id))
        {
            lock(&self.attention.work).insert(id, (d.id, d.task_id));
        }
    }

    /// Preguntas que se hicieron desde el intento `dispatch` (según su vínculo en memoria).
    pub(super) fn questions_of_dispatch(&self, dispatch: DispatchId) -> Vec<QuestionId> {
        lock(&self.attention.work)
            .iter()
            .filter(|(_, (d, _))| *d == dispatch)
            .map(|(q, _)| *q)
            .collect()
    }

    /// Preguntas cuyo turno de trabajo quedó ligado a una tarea, incluso si su intento ya cerró.
    pub(super) fn questions_of_task(&self, task: TaskId) -> Vec<QuestionId> {
        lock(&self.attention.work)
            .iter()
            .filter(|(_, (_, linked_task))| *linked_task == task)
            .map(|(question, _)| *question)
            .collect()
    }

    /// Tarea que la bandeja puede atribuir visualmente a la pregunta, mientras ese mismo
    /// intento siga abierto y en marcha. El vínculo de seguridad se conserva hasta que la
    /// pregunta se responda o caduque, aunque deje de ser atribuible en la bandeja.
    fn linked_task(
        &self,
        id: QuestionId,
        bot: BotId,
        open: &mut HashMap<BotId, Option<Dispatch>>,
    ) -> Option<TaskId> {
        let (dispatch, task) = *lock(&self.attention.work).get(&id)?;
        let current = open.entry(bot).or_insert_with(|| self.open_dispatch(bot));
        if current
            .as_ref()
            .is_some_and(|d| d.id == dispatch && d.task_id == task && live_work(d, bot))
        {
            Some(task)
        } else {
            None
        }
    }

    /// La bandeja ordenada y los no leídos de cada canal.
    pub(crate) fn attention(&self) -> Result<(Vec<AttentionItem>, Vec<ChannelUnread>), Failure> {
        let now = now_ms();
        let (
            questions,
            tasks,
            profile,
            bot_props,
            routine_props,
            suggestions,
            bots,
            unread,
            routines,
        ) = self.dbx(|s| {
            Ok((
                s.list_questions(true)?,
                // Las fallidas, solo mientras salen en la bandeja. Las cerradas, nunca.
                s.tasks_in_or_since(
                    None,
                    |state| state == TaskState::Stopped || super::review::reviewable(state),
                    |state| state == TaskState::Failed,
                    now - FAILED_TASK_WINDOW_MS,
                )?,
                s.list_profile_proposals(true)?,
                s.list_bot_proposals(true, None)?,
                s.list_routine_proposals(true)?,
                s.list_suggestions(true)?,
                s.list_bots()?,
                s.unread_counts()?,
                s.list_routines(None)?,
            ))
        })?;
        let bot_channel: HashMap<BotId, _> = bots.iter().map(|b| (b.id, b.channel_id)).collect();
        let bot_name = |id: &BotId| {
            bots.iter()
                .find(|b| b.id == *id)
                .map(|b| b.name.clone())
                .unwrap_or_else(|| "Un bot".into())
        };
        let sources = lock(&self.attention.sources).clone();
        let mut items = Vec::new();
        // Intento abierto de cada bot que pregunta, leído una vez por bandeja.
        let mut open = HashMap::new();

        for q in questions {
            let source = match (&q.approval, sources.get(&q.id)) {
                // Petición de secreto (#340): las UIs piden el valor con un campo enmascarado.
                _ if q.secret.is_some() => "secret_request",
                // Pregunta con formulario (#380): las UIs enseñan sus campos; nunca «Aprobar».
                _ if q.form.is_some() => "form",
                (_, Some(s)) => *s,
                (Some(a), None) if a.action.starts_with("tool:") => "engine",
                (Some(a), None) if a.action == crate::tools::browser::HANDOFF_QUESTION => {
                    crate::tools::browser::HANDOFF_TOOL
                }
                (Some(_), None) => "approval",
                (None, None) => "ask_human",
            };
            let kind = if q.approval.is_some() || sources.contains_key(&q.id) {
                AttentionKind::Approval
            } else {
                AttentionKind::Question
            };
            let mut item = AttentionItem::new(
                format!("question:{}", q.id),
                kind,
                one_line(
                    self,
                    q.explain
                        .as_ref()
                        .map_or(q.question.as_str(), |e| e.lead().0),
                    MAX_ATTENTION_TITLE_CHARS,
                ),
                q.created_at_ms,
            );
            item.source = source.into();
            if q.explain.is_none() {
                // Entera, con los secretos tapados: hay que verla toda antes de decidir (#1767).
                item.detail = detail(self, &q.question, MAX_QUESTION_DETAIL_CHARS);
            }
            item.bot_id = Some(q.bot_id);
            item.channel_id = q
                .channel_id
                .or_else(|| bot_channel.get(&q.bot_id).copied().flatten());
            item.ref_id = Some(q.id.to_string());
            // Solo con un vínculo comprobado y vigente con el intento del turno que la hizo.
            item.task_id = self.linked_task(q.id, q.bot_id, &mut open);
            item.urgency = q.urgency;
            item.options = q.options.clone();
            item.grantable = q.grantable;
            item.quick = super::quick_answer::quick_answer(&q, source);
            item.expires_at_ms = q.expires_at_ms;
            items.push(item);
        }

        // Revisiones de un bot que necesitan una decisión de la persona (#51).
        items.extend(self.review_attention(&tasks));

        for t in tasks {
            let (key, kind, title) = match t.state {
                TaskState::AwaitingMerge => (
                    "pr_ready",
                    AttentionKind::PrReady,
                    match t.pr_number {
                        Some(n) => format!("PR #{n} listo para fusionar: {}", t.title),
                        None => format!("Lista para fusionar: {}", t.title),
                    },
                ),
                TaskState::Failed if now - t.updated_at_ms <= FAILED_TASK_WINDOW_MS => (
                    "task_failed",
                    AttentionKind::TaskFailed,
                    format!("Tarea fallida: {}", t.title),
                ),
                // La cortó omaBOT por no dar señales y nadie contestó (#1649): se retoma tal cual.
                TaskState::Stopped => {
                    if let Some(at) = self.stalled_since(&t) {
                        let mut item = AttentionItem::new(
                            format!("task_failed:{}:{at}", t.id),
                            AttentionKind::TaskFailed,
                            one_line(
                                self,
                                &format!("Tarea parada: {}", t.title),
                                MAX_ATTENTION_TITLE_CHARS,
                            ),
                            at,
                        );
                        item.source = super::stall::SOURCE_STUCK_TURN.into();
                        item.detail = Some(format!(
                            "omaBOT cortó el turno: {}. Lo hecho se conserva; puedes retomarla.",
                            super::stall::CUT_REASON
                        ));
                        item.bot_id = t.assigned_bot_id;
                        item.channel_id = t
                            .assigned_bot_id
                            .and_then(|b| bot_channel.get(&b).copied().flatten());
                        item.task_id = Some(t.id);
                        item.ref_id = Some(t.id.to_string());
                        items.push(item);
                    }
                    continue;
                }
                _ => continue,
            };
            let key = if kind == AttentionKind::TaskFailed {
                let (generation, attempt) = self.dbx(|s| {
                    let generation = s.task_failure_generation(t.id)?.unwrap_or(1);
                    let attempt = s
                        .list_dispatches(t.id)?
                        .into_iter()
                        .next_back()
                        .map(|d| d.attempt);
                    Ok((generation, attempt))
                })?;
                format!(
                    "{key}:{}:{}:{}",
                    t.id,
                    generation,
                    attempt.map_or_else(|| "sin-intento".to_owned(), |n| n.to_string())
                )
            } else {
                format!("{key}:{}", t.id)
            };
            let mut item = AttentionItem::new(
                key,
                kind,
                one_line(self, &title, MAX_ATTENTION_TITLE_CHARS),
                t.updated_at_ms,
            );
            if kind == AttentionKind::PrReady {
                item.source = "awaiting_merge".into();
                item.urgency = omabot_proto::Urgency::Normal;
                // Con la cabecera conocida, la clave la lleva aunque no haya solicitud: así se
                // puede quitar a mano (#537) y un commit nuevo es otro elemento.
                if let Some(sha) = t.head_sha.as_deref().filter(|s| valid_sha(s)) {
                    item.key = format!("pr_ready:{}:{sha}", t.id);
                }
            }
            item.bot_id = t.assigned_bot_id;
            item.channel_id = t
                .assigned_bot_id
                .and_then(|b| bot_channel.get(&b).copied().flatten());
            item.task_id = Some(t.id);
            item.ref_id = Some(t.id.to_string());
            item.repo = t.repo.clone();
            item.pr_number = t.pr_number;
            item.head_sha = t.head_sha.clone();
            if kind == AttentionKind::PrReady {
                // La solicitud de merge abierta (#68/#82) manda: su cabecera es la que se
                // aprueba con `approve_merge`, y el resumen del Coordinador va en el detalle.
                // La clave lleva la cabecera, así que un commit nuevo es un elemento nuevo.
                let request = self.dbx(|s| {
                    let Some(r) = s.open_merge_request_of(t.id)? else {
                        return Ok(None);
                    };
                    let summary = match r.summary_message_id {
                        Some(id) => s.get_message(id)?.map(|m| m.text),
                        None => None,
                    };
                    Ok(Some((r, summary)))
                })?;
                if let Some((r, summary)) = request {
                    item.source = "merge_request".into();
                    item.key = format!("pr_ready:{}:{}", t.id, r.head_sha);
                    item.title = one_line(
                        self,
                        &format!("PR #{} listo para fusionar: {}", r.pr_number, t.title),
                        MAX_ATTENTION_TITLE_CHARS,
                    );
                    item.pr_number = Some(r.pr_number);
                    item.head_sha = Some(r.head_sha);
                    item.created_at_ms = r.created_at_ms;
                    item.detail =
                        summary.and_then(|text| detail(self, &text, MAX_ATTENTION_DETAIL_CHARS));
                }
            }
            items.push(item);
        }

        // Bots que terminaron un turno sin entregar, preguntar ni dejar nada en marcha (#1643).
        for s in self.stopped_tasks(now, super::turn_root::STOPPED_NOTICE_MS) {
            let mut item = AttentionItem::new(
                format!("blocked:{}:{}", s.task.id, s.stop_ms),
                AttentionKind::Blocked,
                one_line(
                    self,
                    &format!("{} se ha parado en «{}»", bot_name(&s.bot_id), s.task.title),
                    MAX_ATTENTION_TITLE_CHARS,
                ),
                s.since_ms,
            );
            item.source = SOURCE_TASK_STOPPED.into();
            let said = s
                .said
                .map(|text| format!("\n\nLo último que dijo: {text}"))
                .unwrap_or_default();
            item.detail = detail(
                self,
                &format!(
                    "Terminó su turno sin entregar la tarea, sin preguntar y sin dejar nada en \
                     marcha. Escríbele para que siga.{said}"
                ),
                MAX_ATTENTION_DETAIL_CHARS,
            );
            item.bot_id = Some(s.bot_id);
            item.channel_id = bot_channel.get(&s.bot_id).copied().flatten();
            item.task_id = Some(s.task.id);
            item.ref_id = Some(s.bot_id.to_string());
            item.repo = s.task.repo.clone();
            item.pr_number = s.task.pr_number;
            items.push(item);
        }

        for p in profile {
            let mut item = AttentionItem::new(
                format!("profile_proposal:{}", p.id),
                AttentionKind::Proposal,
                one_line(
                    self,
                    &format!(
                        "{} propone para «Sobre ti»: {}",
                        bot_name(&p.bot_id),
                        p.text
                    ),
                    MAX_ATTENTION_TITLE_CHARS,
                ),
                p.created_at_ms,
            );
            item.source = "profile".into();
            item.detail = detail(self, &p.reason, MAX_ATTENTION_DETAIL_CHARS);
            item.bot_id = Some(p.bot_id);
            item.ref_id = Some(p.id.to_string());
            items.push(item);
        }
        for stored in bot_props {
            let p = stored.proposal;
            let fields: Vec<&str> = p.changes.iter().map(|c| c.field.label()).collect();
            let mut item = AttentionItem::new(
                format!("bot_proposal:{}", p.id),
                AttentionKind::Proposal,
                one_line(
                    self,
                    &format!(
                        "{} propone cambiar {} de {}",
                        if p.from_phrase() {
                            "Tu frase".into()
                        } else {
                            bot_name(&p.proposed_by)
                        },
                        if fields.is_empty() {
                            "la configuración".to_owned()
                        } else {
                            fields.join(", ")
                        },
                        bot_name(&p.bot_id)
                    ),
                    MAX_ATTENTION_TITLE_CHARS,
                ),
                p.created_at_ms,
            );
            item.source = if p.from_phrase() {
                "bot_edit"
            } else {
                "bot_config"
            }
            .into();
            item.detail = detail(self, &p.reason, MAX_ATTENTION_DETAIL_CHARS);
            item.bot_id = Some(if p.from_phrase() {
                p.bot_id
            } else {
                p.proposed_by
            });
            item.ref_id = Some(p.id.to_string());
            items.push(item);
        }
        for p in routine_props {
            // #355: un cambio de una rutina que ya existe se ve campo a campo.
            let title = match &p.base {
                Some(base) => format!(
                    "{} propone cambiar la rutina «{}»",
                    bot_name(&p.proposed_by),
                    base.name
                ),
                None => format!(
                    "{} propone la rutina «{}»",
                    bot_name(&p.proposed_by),
                    p.spec.name
                ),
            };
            let mut item = AttentionItem::new(
                format!("routine_proposal:{}", p.id),
                AttentionKind::Proposal,
                one_line(self, &title, MAX_ATTENTION_TITLE_CHARS),
                p.created_at_ms,
            );
            item.source = "routine".into();
            let mut text = p.reason.clone();
            if !p.changes.is_empty() {
                text.push_str("\n\nCambios:");
                for c in &p.changes {
                    let show = |v: &str| {
                        if v.is_empty() {
                            "(nada)".to_owned()
                        } else {
                            format!("«{v}»")
                        }
                    };
                    if c.field == "instruction" {
                        // Una instrucción larga: solo las líneas que cambian.
                        text.push_str(&format!(
                            "\n- {} (- antes, + ahora):\n{}",
                            c.label,
                            crate::routines::line_diff(&c.before, &c.after)
                        ));
                    } else {
                        text.push_str(&format!(
                            "\n- {}: {} → {}",
                            c.label,
                            show(&c.before),
                            show(&c.after)
                        ));
                    }
                }
            }
            item.detail = detail(self, &text, MAX_ATTENTION_DETAIL_CHARS);
            item.bot_id = Some(p.proposed_by);
            item.ref_id = Some(p.id.to_string());
            items.push(item);
        }

        // Sugerencias de los bots (#219), salvo las ya caducadas (se cierran al listarlas).
        let fresh = now - omabot_proto::SUGGESTION_EXPIRY_MS;
        for s in suggestions.into_iter().filter(|s| s.created_at_ms >= fresh) {
            let target = s
                .target_bot_id
                .map(|t| format!(" para {}", bot_name(&t)))
                .unwrap_or_default();
            let mut item = AttentionItem::new(
                format!("suggestion:{}", s.id),
                AttentionKind::Suggestion,
                one_line(
                    self,
                    &format!(
                        "{} propone ({}{target}): {}",
                        bot_name(&s.bot_id),
                        s.kind.label(),
                        s.title
                    ),
                    MAX_ATTENTION_TITLE_CHARS,
                ),
                s.created_at_ms,
            );
            item.source = s.kind.as_str().into();
            item.detail = detail(self, &s.detail, MAX_ATTENTION_DETAIL_CHARS);
            item.bot_id = Some(s.bot_id);
            item.channel_id = bot_channel.get(&s.bot_id).copied().flatten();
            item.task_id = s.task_id;
            item.ref_id = Some(s.id.to_string());
            items.push(item);
        }

        // Borradores de lo que un bot enviaría en nombre de la persona (#346).
        for d in self.dbx(|s| s.list_drafts(true))? {
            let failed = d.state == omabot_proto::DraftState::Failed;
            let what = if d.title.is_empty() {
                d.kind.label().to_owned()
            } else {
                format!("{} «{}»", d.kind.label(), d.title)
            };
            let mut item = AttentionItem::new(
                format!("draft:{}", d.id),
                AttentionKind::Draft,
                one_line(
                    self,
                    &format!(
                        "{}{} quiere publicar {what} en {}",
                        if failed { "No se pudo enviar: " } else { "" },
                        bot_name(&d.bot_id),
                        d.target
                    ),
                    MAX_ATTENTION_TITLE_CHARS,
                ),
                d.created_at_ms,
            );
            item.source = d.kind.as_str().into();
            item.detail = detail(self, &d.body, MAX_ATTENTION_DETAIL_CHARS);
            item.bot_id = Some(d.bot_id);
            item.channel_id = bot_channel.get(&d.bot_id).copied().flatten();
            item.ref_id = Some(d.id.to_string());
            item.options = vec!["Enviar".into(), "Descartar".into()];
            items.push(item);
        }

        // Rutinas que fallan seguido (#351): un elemento por racha (los fallos repetidos no
        // avisan otra vez) y otro, con su propia clave, cuando la racha la pausa.
        for r in routines
            .iter()
            .filter(|r| r.fail_streak >= ROUTINE_FAILING_STREAK)
        {
            let runs = self.dbx(|s| s.list_routine_runs(r.id, r.fail_streak.max(5)))?;
            let streak_start = runs
                .get(r.fail_streak.saturating_sub(1) as usize)
                .map_or(r.last_run_ms.unwrap_or(r.updated_at_ms), |run| {
                    run.started_at_ms
                });
            let paused = r.paused_by_failures();
            let (key, title) = if paused {
                (
                    "routine_paused",
                    format!(
                        "Rutina «{}» pausada tras {} fallos seguidos",
                        r.name, r.fail_streak
                    ),
                )
            } else if r.enabled {
                (
                    "routine_failing",
                    format!("La rutina «{}» está fallando", r.name),
                )
            } else {
                continue;
            };
            let mut item = AttentionItem::new(
                format!("{key}:{}:{streak_start}", r.id),
                AttentionKind::RoutineFailing,
                one_line(self, &title, MAX_ATTENTION_TITLE_CHARS),
                r.last_run_ms.unwrap_or(r.updated_at_ms),
            );
            item.source = "routine".into();
            let last_error = runs
                .into_iter()
                .find(|run| run.status == RoutineRunStatus::Failed)
                .and_then(|run| run.note);
            item.detail = Some(detail(
                self,
                &format!(
                    "{} fallos seguidos. Último error: {}",
                    r.fail_streak,
                    last_error.as_deref().unwrap_or("(sin detalle)")
                ),
                MAX_ATTENTION_DETAIL_CHARS,
            ))
            .flatten();
            item.bot_id = Some(r.bot_id);
            item.channel_id = bot_channel.get(&r.bot_id).copied().flatten();
            item.ref_id = Some(r.id.to_string());
            items.push(item);
        }

        let states = lock(&self.states).clone();
        let errors = lock(&self.attention.errors).clone();
        for bot in &bots {
            let signed_out = lock(&self.attention.signed_out)
                .get(&bot.id)
                .map(|(engine, _)| *engine);
            let (key, kind, title) = match (states.get(&bot.id), signed_out) {
                (Some(BotState::Error), Some(engine)) => (
                    "signed_out",
                    AttentionKind::SignedOut,
                    format!("{}: el motor {engine} ha perdido la sesión", bot.name),
                ),
                (Some(BotState::Error), None) => (
                    "bot_error",
                    AttentionKind::BotError,
                    format!("{} ha fallado", bot.name),
                ),
                (Some(BotState::Blocked), _) => (
                    "blocked",
                    AttentionKind::Blocked,
                    format!("{} está bloqueado", bot.name),
                ),
                _ => continue,
            };
            let incident = lock(&self.attention.incidents)
                .get(&bot.id)
                .copied()
                .unwrap_or(bot.created_at_ms);
            let mut item =
                AttentionItem::new(format!("{key}:{}:{incident}", bot.id), kind, title, now);
            item.detail = errors
                .get(&bot.id)
                .and_then(|e| detail(self, e, MAX_ATTENTION_DETAIL_CHARS));
            item.bot_id = Some(bot.id);
            item.channel_id = bot.channel_id;
            item.ref_id = Some(bot.id.to_string());
            items.push(item);
        }

        // Poco disco (#388): un único elemento mientras dure.
        if let Some(mut item) = self.disk_attention_item() {
            item.detail = item
                .detail
                .and_then(|d| detail(self, &d, MAX_ATTENTION_DETAIL_CHARS));
            items.push(item);
        }

        items.extend(self.backup_attention_item(now));
        items.extend(self.gateway_attention_items(now));

        let providers = lock(&self.attention.providers).clone();
        for p in providers {
            for mut item in p.items(self) {
                item.title = one_line(self, &item.title, MAX_ATTENTION_TITLE_CHARS);
                item.detail = item
                    .detail
                    .and_then(|d| detail(self, &d, MAX_ATTENTION_DETAIL_CHARS));
                items.push(item);
            }
        }

        // Sin claves repetidas (un complemento podría duplicar una del núcleo) ni las que la
        // persona ha quitado a mano (#537).
        let dismissed = self.dbx(|s| s.attention_dismissals())?;
        let mut seen = HashSet::new();
        items.retain(|i| !dismissed.contains(&i.key) && seen.insert(i.key.clone()));
        sort_attention(&mut items);
        Ok((items, unread))
    }

    /// La respuesta de `attention`: la bandeja, los no leídos y los chats pospuestos.
    pub(crate) fn attention_reply(&self) -> Result<omabot_proto::Reply, Failure> {
        let (items, unread) = self.attention()?;
        let snoozes = self.active_snoozes(&items);
        Ok(omabot_proto::Reply::Attention {
            count: u32::try_from(items.len()).unwrap_or(u32::MAX),
            items,
            unread,
            snoozes,
        })
    }

    /// La atadura del par no demuestra presencia humana ni abre un diálogo.
    pub(crate) fn dismiss_attention_from(
        &self,
        conn_id: u64,
        key: &str,
        reader: &impl ProcessReader,
    ) -> Reply {
        self.attention_action_with(conn_id, Some(key), None, reader)
    }

    pub(crate) fn clear_attention_from(&self, conn_id: u64, reader: &impl ProcessReader) -> Reply {
        self.attention_action_with(conn_id, None, None, reader)
    }

    pub(crate) fn restore_attention_from(
        &self,
        conn_id: u64,
        keys: &[String],
        reader: &impl ProcessReader,
    ) -> Reply {
        self.attention_action_with(conn_id, None, Some(keys), reader)
    }

    fn attention_action_with(
        &self,
        conn_id: u64,
        key: Option<&str>,
        restore: Option<&[String]>,
        reader: &impl ProcessReader,
    ) -> Reply {
        let forbidden = |message: &str| Reply::Error {
            code: ErrorCode::Forbidden,
            message: message.into(),
            keyring_status: None,
        };
        match self.client_info(conn_id) {
            Some(c) if c.client == MCP_CLIENT => {
                tracing::warn!(
                    conn = c.conn_id,
                    "un bot ha intentado quitar algo de la bandeja"
                );
                return forbidden(
                    "los bots no pueden quitar nada de la bandeja: solo la persona, desde la app",
                );
            }
            Some(c) if !c.client.is_empty() => {}
            _ => return forbidden("dismiss_attention necesita un cliente presentado con hello"),
        }
        let checked = self
            .client_process(conn_id)
            .and_then(|process| process.verify(reader));
        match checked {
            // #532: hasta disponer de la excepción segura de desarrollo, «Hecho, quitar»
            // admite binarios escribibles, sin relajar las demás comprobaciones.
            Ok(()) | Err(Denial::WritableExecutable) => {}
            Err(reason) => {
                tracing::warn!(conn = conn_id, reason = %reason.message(), "no se quitó la tarjeta");
                return forbidden(reason.message());
            }
        }
        let result = if let Some(keys) = restore {
            self.restore_informative_attention(keys)
                .and_then(|()| self.attention_reply())
        } else if let Some(key) = key {
            self.dismiss_attention(key)
                .and_then(|()| self.attention_reply())
        } else {
            self.clear_informative_attention()
                .map(|keys| Reply::AttentionCleared { keys })
        };
        match result {
            Ok(reply) => reply,
            Err((code, message)) => Reply::Error {
                code,
                message: self.redact(&message),
                keyring_status: None,
            },
        }
    }

    /// Quita un aviso informativo que esté actualmente en la bandeja.
    fn dismiss_attention(&self, key: &str) -> Result<(), Failure> {
        if !valid_dismissal_key(key) {
            return Err(bad(
                "la clave no identifica un aviso informativo descartable",
            ));
        }
        let (items, _) = self.attention()?;
        if !items.iter().any(|i| is_informative(i.kind) && i.key == key) {
            return Err(not_found("ese aviso informativo ya no está en la bandeja"));
        }
        if self.dbx(|s| s.dismiss_attention(key, now_ms()))? {
            self.touch_attention();
        }
        Ok(())
    }

    fn clear_informative_attention(&self) -> Result<Vec<String>, Failure> {
        let (items, _) = self.attention()?;
        let keys: Vec<_> = items
            .iter()
            .filter(|i| is_clearable(i.kind))
            .map(|i| i.key.clone())
            .collect();
        let mut cleared = Vec::new();
        for key in keys {
            if self.dbx(|s| s.dismiss_attention(&key, now_ms()))? {
                cleared.push(key);
            }
        }
        if !cleared.is_empty() {
            self.touch_attention();
        }
        Ok(cleared)
    }

    fn restore_informative_attention(&self, keys: &[String]) -> Result<(), Failure> {
        if keys.len() > 1000 || keys.iter().any(|key| key.len() > 512) {
            return Err(bad("lista de claves demasiado grande"));
        }
        if !self.dbx(|s| s.restore_attention(keys))?.is_empty() {
            self.touch_attention();
        }
        Ok(())
    }

    /// Marca un canal como leído (ver `Request::MarkRead`).
    pub(crate) fn mark_read(
        &self,
        channel: &str,
        message_id: Option<MessageId>,
    ) -> Result<ChannelUnread, Failure> {
        let ch = self
            .dbx(|s| s.find_channel(channel))?
            .ok_or_else(|| not_found(format!("no existe el canal {channel}")))?;
        let (unread, changed) = self
            .db(|s| s.mark_read(ch.id, message_id, now_ms()))
            .map_err(|e| match e {
                omabot_store::StoreError::Conflict(m) => bad(m),
                e => store_failure(e),
            })?;
        if changed {
            self.touch_attention();
        }
        Ok(unread)
    }

    /// El último error de `bot` es que el motor `engine` perdió la sesión (#371).
    /// `message` es el error ya redactado que se ha emitido.
    pub(crate) fn note_signed_out(&self, bot: BotId, engine: &'static str, message: &str) {
        self.next_attention_incident(bot);
        lock(&self.attention.errors).insert(bot, message.to_owned());
        lock(&self.attention.signed_out).insert(bot, (engine, message.to_owned()));
        self.touch_attention();
    }

    /// Lo que el vigilante apunta de cada evento (el último error de cada bot).
    fn note_attention_event(&self, event: &Event) {
        match event {
            Event::BotStateChanged { bot_id, state } => {
                let previous = lock(&self.attention.incident_states).insert(*bot_id, *state);
                if matches!(state, BotState::Error | BotState::Blocked) && previous != Some(*state)
                {
                    self.next_attention_incident(*bot_id);
                }
            }
            Event::Error {
                message,
                bot_id: Some(bot),
                ..
            } => {
                self.next_attention_incident(*bot);
                lock(&self.attention.errors).insert(*bot, message.clone());
                // Otro error: ya no es (solo) la sesión perdida.
                let mut signed_out = lock(&self.attention.signed_out);
                if signed_out.get(bot).is_some_and(|(_, m)| m != message) {
                    signed_out.remove(bot);
                }
            }
            Event::BotDeleted { bot_id } => {
                lock(&self.attention.incident_states).remove(bot_id);
                lock(&self.attention.incidents).remove(bot_id);
                lock(&self.attention.errors).remove(bot_id);
                lock(&self.attention.signed_out).remove(bot_id);
            }
            Event::QuestionAnswered { question } | Event::QuestionExpired { question } => {
                lock(&self.attention.sources).remove(&question.id);
                lock(&self.attention.work).remove(&question.id);
            }
            _ => {}
        }
    }

    /// Recalcula la bandeja y, si su huella ha cambiado, emite `attention_changed`.
    pub(crate) fn refresh_attention(&self) {
        let (items, unread) = match self.attention() {
            Ok(v) => v,
            Err((_, e)) => {
                tracing::warn!("no se pudo calcular la bandeja: {e}");
                return;
            }
        };
        let snoozes = self.active_snoozes(&items);
        let print = fingerprint(&items, &unread, &snoozes);
        {
            let mut last = lock(&self.attention.last);
            if *last == Some(print) {
                return;
            }
            *last = Some(print);
        }
        let (count, unread) = totals(&items, &unread, &snoozes);
        tracing::debug!(count, unread, "bandeja cambiada");
        self.emit(Event::AttentionChanged { count, unread });
    }

    /// Vigilante de la bandeja: escucha el bus y los toques, agrupa y recalcula.
    pub(crate) fn spawn_attention_watch(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let mut rx = self.events.subscribe();
        // La bandeja de partida no se anuncia: los clientes la piden al conectar.
        if let Ok((items, unread)) = self.attention() {
            let snoozes = self.active_snoozes(&items);
            *lock(&self.attention.last) = Some(fingerprint(&items, &unread, &snoozes));
        }
        // Los chats pospuestos con hora vuelven a su hora (#381).
        self.schedule_snooze_wakes();
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(hub) = weak.upgrade() else { return };
                let dirty = tokio::select! {
                    msg = rx.recv() => match msg {
                        Ok(p) => {
                            hub.note_attention_event(&p.event);
                            touches_attention(&p.event)
                        }
                        // Se han perdido eventos: por si acaso, se recalcula.
                        Err(broadcast::error::RecvError::Lagged(_)) => true,
                        Err(broadcast::error::RecvError::Closed) => return,
                    },
                    _ = hub.attention.notify.notified() => true,
                };
                if !dirty {
                    continue;
                }
                drop(hub);
                tokio::time::sleep(DEBOUNCE).await;
                let Some(hub) = weak.upgrade() else { return };
                // Lo que llegó mientras tanto queda cubierto por este cálculo.
                loop {
                    match rx.try_recv() {
                        Ok(p) => hub.note_attention_event(&p.event),
                        Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
                hub.refresh_attention();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use omabot_proto::{AttentionKind, Dispatch, DispatchKind, DispatchState, Task, Urgency};
    use omabot_store::Store;
    use uuid::Uuid;

    fn hub() -> Arc<Hub> {
        let dir = Hub::test_tempdir("omabot-bandeja-");
        let mut cfg = Config::from_env().unwrap();
        cfg.keep_awake = crate::awake::KeepAwakeConfig::off();
        cfg.data_dir = dir.path().join("data");
        cfg.socket_path = dir.path().join("omabotd.sock");
        cfg.default_engine = "fake".into();
        cfg.secrets = crate::config::SecretsBackend::Memory;
        let hub = Hub::new(cfg, Store::open_in_memory().unwrap(), None).unwrap();
        hub.keep_test_dir(dir);
        hub
    }

    fn task(state: TaskState, title: &str, updated_at_ms: i64) -> Task {
        Task {
            id: Uuid::now_v7(),
            title: title.into(),
            description: None,
            state,
            repo: Some("equipo/proyecto".into()),
            issue_number: None,
            assigned_bot_id: None,
            worktree_path: None,
            branch: None,
            pr_number: Some(9),
            head_sha: Some("abc1234".into()),
            created_by_bot_id: None,
            created_at_ms: 1,
            updated_at_ms,
            waiting_for_check: None,
            note: None,
        }
    }

    struct Fixed(Vec<AttentionItem>);
    impl AttentionProvider for Fixed {
        fn items(&self, _: &Hub) -> Vec<AttentionItem> {
            self.0.clone()
        }
    }

    /// Contenido y orden: aprobaciones (setup de worktree y motor), pregunta urgente, pregunta normal, bot en
    /// error, tarea fallida, PR listo y el elemento de un complemento; nada de lo cerrado.
    #[tokio::test]
    async fn aggregate_contents_and_order() {
        let hub = hub();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        let now = now_ms();
        let mk = |text: &str, urgency, approval: Option<&str>| omabot_proto::Question {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: None,
            question: text.into(),
            options: vec!["Sí".into(), "No".into()],
            urgency,
            state: omabot_proto::QuestionState::Pending,
            answer: None,
            created_at_ms: now,
            answered_at_ms: None,
            expires_at_ms: None,
            on_expiry: Some("No".into()),
            approval: approval.map(|a| omabot_proto::Approval {
                action: a.into(),
                scope: String::new(),
            }),
            grantable: approval.is_some(),
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        let normal = mk(
            "¿Qué nombre le pongo?\nSegunda línea",
            Urgency::Normal,
            None,
        );
        let urgent = mk("¿Abro la PR ya?", Urgency::High, None);
        let engine = mk("Bash: cargo publish", Urgency::Low, Some("tool:bash"));
        let setup = mk("¿Apruebas el setup?", Urgency::Normal, None);
        let mut answered = mk("Vieja", Urgency::High, None);
        answered.state = omabot_proto::QuestionState::Answered;
        for q in [&normal, &urgent, &engine, &setup, &answered] {
            hub.dbx(|s| s.insert_question(q)).unwrap();
        }
        hub.tag_question(setup.id, SOURCE_WORKTREE_SETUP);
        let ready = task(TaskState::AwaitingMerge, "Saludo", now);
        let failed = task(TaskState::Failed, "Rota", now);
        let old_failed = task(
            TaskState::Failed,
            "Antigua",
            now - FAILED_TASK_WINDOW_MS - 1,
        );
        let open = task(TaskState::PrOpen, "Abierta", now);
        let plain = task(TaskState::AwaitingMerge, "Sin solicitud", now - 5);
        for t in [&ready, &plain, &failed, &old_failed, &open] {
            hub.dbx(|s| s.insert_task(t)).unwrap();
        }
        // `ready` tiene una solicitud de merge abierta (#68) en una cabecera más nueva, con el
        // resumen del Coordinador.
        let summary = omabot_proto::Message {
            id: Uuid::now_v7(),
            channel_id: bot.channel_id.unwrap(),
            author: omabot_proto::Author::Bot { bot_id: bot.id },
            text: "Listo: añade el saludo y sus pruebas.".into(),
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
        hub.dbx(|s| {
            s.insert_message(&summary)?;
            s.open_merge_request(ready.id, 9, "def4567", now)?;
            s.set_merge_request_summary(ready.id, "def4567", summary.id)
        })
        .unwrap();
        hub.set_state(bot.id, BotState::Error);
        hub.note_attention_event(&Event::Error {
            message: "el motor se cayó".into(),
            bot_id: Some(bot.id),
            message_id: None,
            task_id: None,
        });
        hub.add_attention_provider(Arc::new(Fixed(vec![AttentionItem::new(
            "merge_approval:1",
            AttentionKind::Other,
            "Fusionar #9",
            now,
        )])));

        let (items, _) = hub.attention().unwrap();
        let summary: Vec<(AttentionKind, &str, &str)> = items
            .iter()
            .map(|i| (i.kind, i.source.as_str(), i.title.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                // Entre aprobaciones, la normal antes que la de poca prisa.
                (
                    AttentionKind::Approval,
                    "worktree_setup",
                    "¿Apruebas el setup?"
                ),
                (AttentionKind::Approval, "engine", "Bash: cargo publish"),
                (AttentionKind::Question, "ask_human", "¿Abro la PR ya?"),
                (
                    AttentionKind::Question,
                    "ask_human",
                    "¿Qué nombre le pongo?"
                ),
                (AttentionKind::BotError, "", "Coordi ha fallado"),
                (AttentionKind::TaskFailed, "", "Tarea fallida: Rota"),
                (
                    AttentionKind::PrReady,
                    "awaiting_merge",
                    "PR #9 listo para fusionar: Sin solicitud"
                ),
                (
                    AttentionKind::PrReady,
                    "merge_request",
                    "PR #9 listo para fusionar: Saludo"
                ),
                (AttentionKind::Other, "", "Fusionar #9"),
            ]
        );
        // Enlaces: la pregunta va al chat del bot y lleva su id; el PR, la tarea y el SHA.
        let q = &items[3];
        assert_eq!(q.ref_id, Some(normal.id.to_string()));
        assert_eq!(q.channel_id, bot.channel_id);
        assert_eq!(
            q.detail.as_deref(),
            Some("¿Qué nombre le pongo?\nSegunda línea")
        );
        let fallback = &items[6];
        assert_eq!(fallback.task_id, Some(plain.id));
        assert_eq!(fallback.head_sha.as_deref(), Some("abc1234"));
        assert_eq!(fallback.key, format!("pr_ready:{}:abc1234", plain.id));
        let pr = &items[7];
        assert_eq!(pr.task_id, Some(ready.id));
        assert_eq!(pr.key, format!("pr_ready:{}:def4567", ready.id));
        assert_eq!(
            (pr.pr_number, pr.head_sha.as_deref()),
            (Some(9), Some("def4567"))
        );
        assert_eq!(
            pr.detail.as_deref(),
            Some("Listo: añade el saludo y sus pruebas.")
        );
        assert_eq!(items[4].detail.as_deref(), Some("el motor se cayó"));
        assert!(items[1].grantable && !items[0].grantable);
    }

    /// Intento de trabajo en marcha de `bot` para `task`, abierto por `turn`.
    fn running(hub: &Hub, bot: BotId, task: TaskId, turn: Option<MessageId>) -> Dispatch {
        let attempt = hub.db(|s| s.next_attempt(task)).unwrap();
        let d = Dispatch {
            id: Uuid::now_v7(),
            task_id: task,
            bot_id: bot,
            dispatched_by: None,
            attempt,
            kind: DispatchKind::Work,
            state: DispatchState::Running,
            summary: None,
            next: None,
            turn_id: turn,
            reminded: false,
            started_at_ms: now_ms(),
            ended_at_ms: None,
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        hub.db(|s| s.insert_dispatch(&d)).unwrap();
        d
    }

    /// Pregunta de `bot` con la credencial de `turn` (o sin ella), pendiente.
    async fn ask(
        hub: &Arc<Hub>,
        bot: &omabot_proto::Bot,
        text: &str,
        turn: Option<MessageId>,
    ) -> QuestionId {
        let (q, _) = hub
            .ask_human(
                bot,
                text.into(),
                vec!["Sí".into(), "No".into()],
                Urgency::Normal,
                Duration::ZERO,
                crate::hub::approvals::AskOptions {
                    authenticated_turn: turn,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        q.id
    }

    /// Tarea a la que la bandeja atribuye cada pregunta pendiente.
    fn linked(hub: &Hub) -> HashMap<String, Option<TaskId>> {
        let (items, _) = hub.attention().unwrap();
        items
            .into_iter()
            .filter(|i| i.kind == AttentionKind::Question)
            .map(|i| (i.ref_id.unwrap(), i.task_id))
            .collect()
    }

    /// Una pregunta solo se atribuye al encargo con el intento del turno autenticado que la
    /// hizo, mientras siga abierto: ni sin credencial, ni desde otro turno, ni tras cerrarse,
    /// reasignarse o encargar otra tarea al mismo bot, ni tras responderla o reiniciar.
    #[tokio::test]
    async fn questions_link_only_to_the_work_of_their_authenticated_turn() {
        let hub = hub();
        let worker = hub.test_bot("Redactor", &[]);
        let other = hub.test_bot("Editor", &[]);
        let resumen = task(TaskState::InProgress, "Resumen", now_ms());
        let agenda = task(TaskState::InProgress, "Agenda", now_ms());
        hub.dbx(|s| {
            s.insert_task(&resumen)?;
            s.insert_task(&agenda)
        })
        .unwrap();
        let turn = hub.fake_turn(&worker, omabot_proto::TurnOrigin::Bot);
        let first = running(&hub, worker.id, resumen.id, Some(turn));

        let linked_q = ask(&hub, &worker, "¿Incluyo la lista?", Some(turn)).await;
        let anonymous = ask(&hub, &worker, "¿Sin credencial?", None).await;
        // Otro turno del mismo bot (otro chat): no es el del intento.
        let elsewhere = ask(&hub, &worker, "¿De otro chat?", Some(Uuid::now_v7())).await;
        // Otro bot, con su propio turno y sin intento: nada que atribuir.
        let other_turn = hub.fake_turn(&other, omabot_proto::TurnOrigin::Bot);
        let foreign = ask(&hub, &other, "¿Y yo?", Some(other_turn)).await;
        let now = linked(&hub);
        assert_eq!(now[&linked_q.to_string()], Some(resumen.id));
        for id in [anonymous, elsewhere, foreign] {
            assert_eq!(now[&id.to_string()], None, "{id}");
        }

        // Respondida, el vínculo se borra con su evento.
        hub.note_attention_event(&Event::QuestionAnswered {
            question: hub.db(|s| s.get_question(linked_q)).unwrap().unwrap(),
        });
        assert!(!lock(&hub.attention.work).contains_key(&linked_q));
        let expired = ask(&hub, &worker, "¿También expira?", Some(turn)).await;
        hub.note_attention_event(&Event::QuestionExpired {
            question: hub.db(|s| s.get_question(expired)).unwrap().unwrap(),
        });
        assert!(!lock(&hub.attention.work).contains_key(&expired));

        // Cerrado el intento y encargada otra tarea al mismo bot, la pregunta del primero no
        // pasa al segundo; tampoco la del segundo turno al primero.
        let pending = ask(&hub, &worker, "¿Pongo fecha?", Some(turn)).await;
        assert_eq!(linked(&hub)[&pending.to_string()], Some(resumen.id));
        hub.db(|s| s.settle_dispatch(first.id, DispatchState::Done, None, None, now_ms()))
            .unwrap();
        let second_turn = hub.fake_turn(&worker, omabot_proto::TurnOrigin::Bot);
        running(&hub, worker.id, agenda.id, Some(second_turn));
        let second = ask(&hub, &worker, "¿Qué hora?", Some(second_turn)).await;
        let now = linked(&hub);
        assert_eq!(
            now[&pending.to_string()],
            None,
            "el intento ya no es el de su turno"
        );
        assert_eq!(now[&second.to_string()], Some(agenda.id));
        assert!(
            lock(&hub.attention.work).contains_key(&pending),
            "la relación de seguridad sobrevive al fin del intento"
        );

        // Reasignada a otro bot: Redactor ya no tiene intento y su pregunta queda sin atribuir.
        let open = hub.open_dispatch(worker.id).unwrap();
        hub.db(|s| s.settle_dispatch(open.id, DispatchState::Failed, None, None, now_ms()))
            .unwrap();
        running(&hub, other.id, agenda.id, Some(other_turn));
        assert_eq!(linked(&hub)[&second.to_string()], None);

        // Tras reiniciar (vínculos solo en memoria), nada se atribuye.
        let third_turn = hub.fake_turn(&worker, omabot_proto::TurnOrigin::Bot);
        running(&hub, worker.id, resumen.id, Some(third_turn));
        let restarted = ask(&hub, &worker, "¿Tras reiniciar?", Some(third_turn)).await;
        lock(&hub.attention.work).clear();
        assert_eq!(linked(&hub)[&restarted.to_string()], None);
    }

    /// Al volver a encargar la misma tarea al mismo bot, la pregunta del intento anterior pierde
    /// su vínculo aunque nada más cambie: la bandeja tiene que anunciarlo para que la app no la
    /// atribuya al intento nuevo con su lectura anterior.
    #[tokio::test]
    async fn losing_the_link_to_the_work_announces_the_change() {
        let hub = hub();
        let worker = hub.test_bot("Redactor", &[]);
        let resumen = task(TaskState::InProgress, "Resumen", now_ms());
        hub.dbx(|s| s.insert_task(&resumen)).unwrap();
        let turn = hub.fake_turn(&worker, omabot_proto::TurnOrigin::Bot);
        let first = running(&hub, worker.id, resumen.id, Some(turn));
        let old = ask(&hub, &worker, "¿Incluyo la lista?", Some(turn)).await;
        hub.refresh_attention();
        let mut rx = hub.events.subscribe();
        let announced = |rx: &mut broadcast::Receiver<crate::hub::Published>| {
            let mut changed = false;
            while let Ok(p) = rx.try_recv() {
                changed |= matches!(p.event, Event::AttentionChanged { .. });
            }
            changed
        };
        hub.refresh_attention();
        assert!(!announced(&mut rx), "sin cambios no se anuncia nada");

        hub.db(|s| s.settle_dispatch(first.id, DispatchState::Done, None, None, now_ms()))
            .unwrap();
        let next_turn = hub.fake_turn(&worker, omabot_proto::TurnOrigin::Bot);
        running(&hub, worker.id, resumen.id, Some(next_turn));
        hub.refresh_attention();
        assert_eq!(linked(&hub)[&old.to_string()], None);
        assert!(
            announced(&mut rx),
            "la pregunta perdió su vínculo y no se anunció"
        );
    }

    #[tokio::test]
    async fn pending_work_question_still_blocks_cancel_after_dispatch_and_inbox_read() {
        let hub = hub();
        let worker = hub.test_bot("Redactor", &[]);
        let mut assigned = task(TaskState::InProgress, "Resumen", now_ms());
        assigned.assigned_bot_id = Some(worker.id);
        assigned.pr_number = None;
        hub.dbx(|s| s.insert_task(&assigned)).unwrap();
        let turn = hub.fake_turn(&worker, omabot_proto::TurnOrigin::Bot);
        let dispatch = running(&hub, worker.id, assigned.id, Some(turn));
        let question = ask(&hub, &worker, "¿Incluyo la lista?", Some(turn)).await;
        hub.db(|s| s.settle_dispatch(dispatch.id, DispatchState::Done, None, None, now_ms()))
            .unwrap();
        hub.set_turn(
            turn,
            super::super::TurnStatus::Done {
                text: "terminado".into(),
            },
        );
        hub.update_task(assigned.id, |task| {
            task.state = TaskState::Stopped;
            task.assigned_bot_id = None;
        })
        .unwrap();

        assert!(hub.cancel_unassigned_task(assigned.id).is_err());
        let (items, _) = hub.attention().unwrap();
        let item = items
            .iter()
            .find(|item| item.ref_id == Some(question.to_string()))
            .unwrap();
        assert_eq!(
            item.task_id, None,
            "el vínculo visual ya no se atribuye al intento cerrado"
        );
        assert!(hub.cancel_unassigned_task(assigned.id).is_err());
        assert!(lock(&hub.attention.work).contains_key(&question));
    }

    #[tokio::test]
    async fn assigned_task_update_ignores_human_only_turn_and_question_guards() {
        let hub = hub();
        let worker = hub.test_bot("Redactor", &[]);
        let other = hub.test_bot("Otro", &[]);
        let mut assigned = task(TaskState::InProgress, "Resumen", now_ms());
        assigned.assigned_bot_id = Some(worker.id);
        hub.dbx(|s| s.insert_task(&assigned)).unwrap();
        let turn = hub.new_turn_with_id(other.id, Uuid::now_v7(), None);
        hub.bind_turn_task(turn, Some(assigned.id));
        hub.set_turn(turn, super::super::TurnStatus::Running);
        let question = ask(&hub, &other, "¿Incluyo la lista?", None).await;
        lock(&hub.attention.work).insert(question, (Uuid::now_v7(), assigned.id));
        assert!(
            hub.close_blockers(&assigned, TaskState::Cancelled, worker.id)
                .is_empty(),
            "los turnos y preguntas nuevos solo deben bloquear la cancelación humana"
        );
    }

    fn keys(hub: &Hub) -> Vec<String> {
        let (items, _) = hub.attention().unwrap();
        items.into_iter().map(|i| i.key).collect()
    }

    /// «Hecho, quitar» (#537): solo la clave bien formada de un PR que esté ahora en la bandeja.
    #[tokio::test]
    async fn dismiss_only_accepts_a_ready_pr_in_the_inbox() {
        let hub = hub();
        let now = now_ms();
        let requested = task(TaskState::AwaitingMerge, "Con solicitud", now);
        let mut unknown_head = task(TaskState::AwaitingMerge, "Sin cabecera", now);
        unknown_head.head_sha = None;
        hub.dbx(|s| {
            s.insert_task(&requested)?;
            s.insert_task(&unknown_head)?;
            s.open_merge_request(requested.id, 9, "def4567", now)
        })
        .unwrap();
        let id = requested.id;
        let key = format!("pr_ready:{id}:def4567");
        // Sin cabecera conocida, la clave no la lleva y no se puede quitar.
        let bare = format!("pr_ready:{}", unknown_head.id);
        let before = keys(&hub);
        assert!(before.contains(&key) && before.contains(&bare));

        for bad_key in [
            bare,
            format!("question:{id}:def4567"),
            "pr_ready:x:def4567".into(),
            "pr_ready::def4567".into(),
            format!("pr_ready:{id}:"),
            format!("pr_ready:{id}:def456"),
            format!("pr_ready:{id}:{}", "a".repeat(65)),
            format!("pr_ready:{id}:no-hexa"),
            format!("pr_ready:{id}:def4567:x"),
        ] {
            let (code, _) = hub.dismiss_attention(&bad_key).unwrap_err();
            assert_eq!(code, ErrorCode::BadRequest, "{bad_key}");
        }
        // Bien formadas, pero de otra cabecera o de una tarea que no está: no se guardan.
        for absent in [
            format!("pr_ready:{id}:abc9999"),
            format!("pr_ready:{}:def4567", Uuid::now_v7()),
        ] {
            let (code, _) = hub.dismiss_attention(&absent).unwrap_err();
            assert_eq!(code, ErrorCode::NotFound, "{absent}");
        }
        assert!(hub.dbx(|s| s.attention_dismissals()).unwrap().is_empty());
        assert_eq!(keys(&hub), before);

        hub.dismiss_attention(&key).unwrap();
        assert!(!keys(&hub).contains(&key));
        // Ya no está: repetirlo lo dice.
        let (code, _) = hub.dismiss_attention(&key).unwrap_err();
        assert_eq!(code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn clear_dismisses_informative_items_but_preserves_pending_questions() {
        let hub = hub();
        let task_id = Uuid::now_v7();
        let failed_key = format!("task_failed:{task_id}:42");
        let pr_key = format!("pr_ready:{task_id}:abc1234");
        hub.add_attention_provider(Arc::new(Fixed(vec![
            AttentionItem::new(failed_key.clone(), AttentionKind::TaskFailed, "fallo", 42),
            AttentionItem::new(pr_key.clone(), AttentionKind::PrReady, "PR", 42),
            AttentionItem::new("question:pending", AttentionKind::Question, "pregunta", 42),
            AttentionItem::new("approval:pending", AttentionKind::Approval, "aprobar", 42),
        ])));
        assert_eq!(
            hub.clear_informative_attention().unwrap(),
            std::slice::from_ref(&failed_key)
        );
        let after_clear = keys(&hub);
        assert_eq!(
            after_clear,
            ["approval:pending", "question:pending", pr_key.as_str()]
        );
        assert!(
            hub.dbx(|s| s.attention_dismissals())
                .unwrap()
                .contains(&failed_key)
        );
        hub.restore_informative_attention(std::slice::from_ref(&failed_key))
            .unwrap();
        assert!(keys(&hub).contains(&failed_key));
    }

    #[tokio::test]
    async fn a_later_task_failure_has_a_new_dismissal_identity() {
        let hub = hub();
        let now = now_ms();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        let mut failed = task(TaskState::Failed, "fallo", now);
        hub.dbx(|s| s.insert_task(&failed)).unwrap();
        let dispatch = |attempt, started_at_ms| Dispatch {
            id: Uuid::now_v7(),
            task_id: failed.id,
            bot_id: bot.id,
            dispatched_by: None,
            attempt,
            kind: DispatchKind::Work,
            state: DispatchState::Failed,
            summary: None,
            next: None,
            turn_id: None,
            reminded: false,
            started_at_ms,
            ended_at_ms: Some(started_at_ms + 1),
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        hub.dbx(|s| s.insert_dispatch(&dispatch(1, now))).unwrap();
        let old_key = format!("task_failed:{}:1:1", failed.id);
        assert!(keys(&hub).contains(&old_key));
        hub.dismiss_attention(&old_key).unwrap();
        failed.title = "fallo editado".into();
        failed.updated_at_ms = now + 1;
        hub.dbx(|s| s.update_task(&failed)).unwrap();
        assert!(!keys(&hub).contains(&old_key));
        hub.dbx(|s| s.insert_dispatch(&dispatch(2, now + 2)))
            .unwrap();
        let new_key = format!("task_failed:{}:1:2", failed.id);
        assert!(keys(&hub).contains(&new_key));
        assert!(!keys(&hub).contains(&old_key));
    }

    #[tokio::test]
    async fn reentering_failed_without_a_new_dispatch_has_a_new_dismissal_identity() {
        let hub = hub();
        let now = now_ms();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        let failed = task(TaskState::Failed, "fallo", now);
        hub.dbx(|s| s.insert_task(&failed)).unwrap();
        let dispatch = Dispatch {
            id: Uuid::now_v7(),
            task_id: failed.id,
            bot_id: bot.id,
            dispatched_by: None,
            attempt: 9,
            kind: DispatchKind::Work,
            state: DispatchState::Failed,
            summary: None,
            next: None,
            turn_id: None,
            reminded: false,
            started_at_ms: now,
            ended_at_ms: Some(now + 1),
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        hub.dbx(|s| s.insert_dispatch(&dispatch)).unwrap();
        let old_key = format!("task_failed:{}:1:9", failed.id);
        assert!(keys(&hub).contains(&old_key));
        hub.dismiss_attention(&old_key).unwrap();

        hub.update_task(failed.id, |task| task.state = TaskState::Pending)
            .unwrap();
        hub.update_task(failed.id, |task| task.state = TaskState::Failed)
            .unwrap();

        let new_key = format!("task_failed:{}:2:9", failed.id);
        assert!(keys(&hub).contains(&new_key));
        assert!(!keys(&hub).contains(&old_key));
    }

    #[tokio::test]
    async fn a_done_retry_that_fails_on_ci_uses_its_attempt_and_stays_dismissed_on_edit() {
        let hub = hub();
        let now = now_ms();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        let mut failed = task(TaskState::Failed, "fallo", now);
        hub.dbx(|s| s.insert_task(&failed)).unwrap();
        let dispatch = |attempt, state, started_at_ms| Dispatch {
            id: Uuid::now_v7(),
            task_id: failed.id,
            bot_id: bot.id,
            dispatched_by: None,
            attempt,
            kind: DispatchKind::Work,
            state,
            summary: None,
            next: None,
            turn_id: None,
            reminded: false,
            started_at_ms,
            ended_at_ms: Some(started_at_ms + 1),
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        hub.dbx(|s| s.insert_dispatch(&dispatch(1, DispatchState::Failed, now)))
            .unwrap();
        let first_key = format!("task_failed:{}:1:1", failed.id);
        assert!(keys(&hub).contains(&first_key));
        hub.dismiss_attention(&first_key).unwrap();

        hub.update_task(failed.id, |task| task.state = TaskState::Pending)
            .unwrap();
        hub.dbx(|s| s.insert_dispatch(&dispatch(2, DispatchState::Done, now + 2)))
            .unwrap();
        hub.update_task(failed.id, |task| task.state = TaskState::Failed)
            .unwrap();

        let retry_key = format!("task_failed:{}:2:2", failed.id);
        assert!(keys(&hub).contains(&retry_key));
        assert!(!keys(&hub).contains(&first_key));
        hub.dismiss_attention(&retry_key).unwrap();
        failed.title = "fallo por CI editado".into();
        failed.updated_at_ms = now + 3;
        hub.dbx(|s| s.update_task(&failed)).unwrap();
        assert!(!keys(&hub).contains(&retry_key));
    }

    #[tokio::test]
    async fn a_new_error_event_while_bot_stays_in_error_returns_the_notice() {
        let hub = hub();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        hub.set_state(bot.id, BotState::Error);
        let event = |message: &str| Event::Error {
            message: message.into(),
            bot_id: Some(bot.id),
            message_id: None,
            task_id: None,
        };
        hub.note_attention_event(&event("primer fallo"));
        let first = keys(&hub)
            .into_iter()
            .find(|key| key.starts_with("bot_error:"))
            .unwrap();
        hub.dismiss_attention(&first).unwrap();
        assert!(!keys(&hub).iter().any(|key| key.starts_with("bot_error:")));
        hub.note_attention_event(&event("otro fallo en el mismo estado"));
        assert!(keys(&hub).iter().any(|key| key.starts_with("bot_error:")));
    }

    /// La tarjeta de respaldo (sin solicitud de merge) también se quita, sigue oculta si luego
    /// se abre la solicitud de esa cabecera y vuelve con una cabecera nueva.
    #[tokio::test]
    async fn dismissed_fallback_returns_with_a_new_head() {
        let hub = hub();
        let mut t = task(TaskState::AwaitingMerge, "Sin solicitud", now_ms());
        hub.dbx(|s| s.insert_task(&t)).unwrap();
        let key = format!("pr_ready:{}:abc1234", t.id);
        assert_eq!(keys(&hub), [key.as_str()]);
        hub.dismiss_attention(&key).unwrap();
        assert!(keys(&hub).is_empty());
        hub.dbx(|s| s.open_merge_request(t.id, 9, "abc1234", now_ms()))
            .unwrap();
        assert!(keys(&hub).is_empty());
        hub.dbx(|s| s.invalidate_merge_requests(t.id, None, now_ms()))
            .unwrap();
        t.head_sha = Some("fff9999".into());
        hub.dbx(|s| s.update_task(&t)).unwrap();
        assert_eq!(keys(&hub), [format!("pr_ready:{}:fff9999", t.id)]);
    }

    #[tokio::test]
    async fn dismiss_checks_the_peer_instead_of_trusting_hello() {
        use crate::peer_process::{PeerProcess, fixture::FakeProcess};

        let hub = hub();
        let t = task(TaskState::AwaitingMerge, "Saludo", now_ms());
        hub.dbx(|s| s.insert_task(&t)).unwrap();
        let key = format!("pr_ready:{}:abc1234", t.id);
        let mut reader = FakeProcess::app();
        let conn = hub.connect_client(Some(42), PeerProcess::capture_fake(42, &reader));
        let forbidden = |reply, reason: &str| {
            let Reply::Error {
                code: ErrorCode::Forbidden,
                message,
                ..
            } = reply
            else {
                panic!("{reply:?}");
            };
            assert!(message.contains(reason));
        };
        let dismiss = |reader: &FakeProcess| {
            hub.attention_action_with(conn.conn_id, Some(&key), None, reader)
        };
        forbidden(dismiss(&reader), "hello");
        hub.identify_client(conn.conn_id, MCP_CLIENT, None);
        forbidden(dismiss(&reader), "los bots");
        forbidden(
            hub.attention_action_with(conn.conn_id, None, None, &reader),
            "los bots",
        );
        forbidden(
            hub.attention_action_with(conn.conn_id, None, Some(&[]), &reader),
            "los bots",
        );
        hub.identify_client(conn.conn_id, "omabot-desktop", None);

        for name in ["LD_PRELOAD", "LD_AUDIT", "LD_LIBRARY_PATH"] {
            reader.environment = format!("{name}=\0").into_bytes();
            forbidden(dismiss(&reader), Denial::LoaderEnvironment.message());
        }
        reader.environment.clear();
        reader.image.as_mut().unwrap().start_ticks += 1;
        forbidden(dismiss(&reader), Denial::Changed.message());
        reader.image.as_mut().unwrap().start_ticks -= 1;
        reader.image.as_mut().unwrap().exe = "/prueba/omabotd".into();
        forbidden(dismiss(&reader), Denial::Changed.message());

        let daemon = hub.connect_client(Some(43), PeerProcess::capture_fake(43, &reader));
        hub.identify_client(daemon.conn_id, "omabot-desktop", None);
        forbidden(
            hub.attention_action_with(daemon.conn_id, Some(&key), None, &reader),
            Denial::DaemonExecutable.message(),
        );
        reader.image = None;
        forbidden(dismiss(&reader), Denial::Unreadable.message());
        let request = omabot_proto::Request::DismissAttention { key: key.clone() };
        let reply = hub.handle(request).await.0;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
        assert_eq!(keys(&hub), [key.as_str()]);

        reader = FakeProcess::app();
        reader.writable = true;
        let reply = dismiss(&reader);
        let Reply::Attention { items, count, .. } = reply else {
            panic!("{reply:?}")
        };
        assert!(count == 0 && items.is_empty());
    }

    /// Los textos de la bandeja (de donde salen los avisos de escritorio) van redactados y
    /// recortados.
    #[tokio::test]
    async fn texts_are_redacted_and_clipped() {
        let hub = hub();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        let token = concat!("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789");
        let long = "x".repeat(MAX_QUESTION_DETAIL_CHARS + 50);
        let q = omabot_proto::Question {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: None,
            question: format!("¿Uso el token {token} para publicar?\n{long}"),
            options: vec![],
            urgency: Urgency::Normal,
            state: omabot_proto::QuestionState::Pending,
            answer: None,
            created_at_ms: 1,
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
        let (items, _) = hub.attention().unwrap();
        let item = &items[0];
        assert!(!item.title.contains(token), "{}", item.title);
        assert!(item.title.contains(redact::MARK), "{}", item.title);
        let detail = item.detail.as_deref().unwrap();
        assert!(!detail.contains(token));
        assert!(detail.ends_with('…'));
        assert_eq!(detail.chars().count(), MAX_QUESTION_DETAIL_CHARS + 1);
        let long_title = "y".repeat(MAX_ATTENTION_TITLE_CHARS * 2);
        hub.add_attention_provider(Arc::new(Fixed(vec![AttentionItem::new(
            "plugin:1",
            AttentionKind::Other,
            format!("{token} {long_title}"),
            2,
        )])));
        let (items, _) = hub.attention().unwrap();
        let p = items.iter().find(|i| i.key == "plugin:1").unwrap();
        assert!(!p.title.contains(token));
        assert_eq!(p.title.chars().count(), MAX_ATTENTION_TITLE_CHARS + 1);
    }

    async fn wait_changed(rx: &mut broadcast::Receiver<super::super::Published>) -> (u32, u32) {
        let fut = async {
            loop {
                if let Event::AttentionChanged { count, unread } = rx.recv().await.unwrap().event {
                    return (count, unread);
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), fut)
            .await
            .expect("attention_changed")
    }

    /// El vigilante emite `attention_changed` cuando cambia la bandeja, y solo entonces.
    #[tokio::test]
    async fn watcher_emits_on_change_only() {
        let hub = hub();
        let mut rx = hub.events_for_tests();
        let _watch = hub.spawn_attention_watch();
        let bot = hub.dbx(|s| s.front_bot()).unwrap().unwrap();
        hub.set_state(bot.id, BotState::Error);
        assert_eq!(wait_changed(&mut rx).await, (1, 0));
        // El mismo estado otra vez no cambia nada: no hay aviso.
        hub.set_state(bot.id, BotState::Error);
        assert!(
            tokio::time::timeout(Duration::from_millis(600), async {
                loop {
                    if let Event::AttentionChanged { .. } = rx.recv().await.unwrap().event {
                        return;
                    }
                }
            })
            .await
            .is_err()
        );
        hub.set_state(bot.id, BotState::Idle);
        assert_eq!(wait_changed(&mut rx).await, (0, 0));
        // Una marca de lectura que cambia los no leídos también avisa.
        let general = hub.dbx(|s| s.find_channel("general")).unwrap().unwrap();
        hub.dbx(|s| {
            s.insert_message(&omabot_proto::Message {
                id: Uuid::now_v7(),
                channel_id: general.id,
                author: omabot_proto::Author::System,
                text: "aviso".into(),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: now_ms(),
                attachments: vec![],
            })
        })
        .unwrap();
        hub.touch_attention();
        assert_eq!(wait_changed(&mut rx).await, (0, 1));
        let u = hub.mark_read("general", None).unwrap();
        assert_eq!(u.unread, 0);
        assert_eq!(wait_changed(&mut rx).await, (0, 0));
        // Un cambio en la solicitud de merge (`merge_changed`) recalcula la bandeja.
        let t = task(TaskState::AwaitingMerge, "Saludo", now_ms());
        hub.dbx(|s| {
            s.insert_task(&t)?;
            s.open_merge_request(t.id, 9, "abc123", now_ms())
        })
        .unwrap();
        hub.emit(Event::MergeChanged { task_id: t.id });
        assert_eq!(wait_changed(&mut rx).await, (1, 0));
    }
}
