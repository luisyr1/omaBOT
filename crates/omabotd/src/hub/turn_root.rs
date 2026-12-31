//! En qué tarea se abre cada turno, y qué bots se han quedado parados (#1643).
//!
//! La raíz de un turno es el worktree de su tarea; las demás quedan en solo lectura. Un encargo,
//! una corrección o un resultado de los controles llegan ya ligados a la suya. Para el resto, con
//! una sola tarea abierta no hay duda, y con varias decide [`Hub::pick_turn_task`], en este orden:
//!
//! 1. La que la persona nombra (su id o `#N`, el de su PR o su issue; lo citado con `>` no cuenta)
//!    o, si responde a un mensaje del bot, la del turno que lo escribió.
//! 2. La única abierta.
//! 3. La última en la que trabajó y sigue abierta. Solo en su chat directo, si escribe la persona
//!    o si es un aviso del daemon que no habla de ninguna: otro bot dice de qué tarea habla con
//!    `task_id`, lo que llega de fuera (la API, una rutina, un suceso) no elige carpeta por su
//!    cuenta y un aviso sobre la tarea de otro no abre una propia ([`Hub::notice_scope`]).
//!
//! Si nada decide, el turno se abre donde siempre y se le dice al bot antes de empezar, para que no
//! gaste el turno intentando escribir. Nunca hay más de un worktree escribible, y siempre es el de
//! una tarea asignada a ese bot.
//!
//! Un bot se queda parado cuando le toca a él y no hay nada en marcha: ver [`Hub::stopped_tasks`].

use std::collections::HashMap;
use std::sync::Arc;

use omabot_proto::{
    Author, Bot, BotId, BotState, CAP_COORDINATION, DispatchKind, FAILED_TASK_WINDOW_MS, Message,
    MessageId, QuestionState, RoutineTrigger, Task, TaskBot, TaskBotPlace, TaskId, TaskState,
    TimelineEntry, TimelineItem, ToolSource, TurnOrigin,
};

use super::dispatch::REMINDER_PREFIX;
use super::{Failure, Hub, TurnId, TurnStatus, lock};

/// Lo que tarda en avisarse de un bot parado: da tiempo a que la persona conteste en el chat.
pub(super) const STOPPED_NOTICE_MS: i64 = 5 * 60 * 1000;
/// Entradas de la tarea que se miran para saber si ya entregó lo que se le pidió.
const STOPPED_SCAN: usize = 400;
/// Turnos seguidos que un bot puede darse a sí mismo pasando de una tarea suya a otra.
const MAX_OWN_CONTINUATIONS: usize = 5;

/// Una tarea que le toca a su bot y en la que no hay nada en marcha.
pub(crate) struct StoppedTask {
    pub task: Task,
    pub bot_id: BotId,
    /// Cuándo acabó su último turno en ella.
    pub since_ms: i64,
    /// Cuándo acabó su último turno de trabajo ahí. Charlar después no lo cambia: identifica la
    /// parada, así que un aviso quitado no vuelve por decir «gracias».
    pub stop_ms: i64,
    /// Lo último que dijo ahí (redactado y resumido en la línea de tiempo).
    pub said: Option<String>,
}

/// Lo que se sabe de un turno al elegirle tarea.
pub(super) struct TurnHint<'a> {
    pub author: &'a Author,
    pub origin: Option<TurnOrigin>,
    /// Es el chat directo del bot, no un canal del equipo.
    pub direct: bool,
    pub text: &'a str,
    pub in_reply_to: Option<MessageId>,
}

/// Números que `text` cita como `#N`. `otro/repo#7` y `&#39;` no cuentan.
fn cited_numbers(text: &str) -> impl Iterator<Item = u64> + '_ {
    text.match_indices('#').filter_map(|(at, _)| {
        if text[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '&' | '/' | '-' | '_'))
        {
            return None;
        }
        let rest = &text[at + 1..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        // «#12ab» es un color o una etiqueta, no un número.
        if rest[end..].starts_with(|c: char| c.is_alphanumeric()) {
            return None;
        }
        rest[..end].parse().ok()
    })
}

/// `text` sin las líneas citadas (`> …`): lo que se cita lo dijo otro.
fn unquoted(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('>'))
        .collect::<Vec<_>>()
        .join("\n")
}

fn names_task(text: &str, task: &Task) -> bool {
    text.contains(&task.id.to_string())
        || cited_numbers(text).any(|n| task.pr_number == Some(n) || task.issue_number == Some(n))
}

impl Hub {
    /// Tarea abierta del bot de la que habla sin duda un mensaje: la única que nombra o, si
    /// responde a un mensaje suyo, la de aquel turno.
    pub(super) fn mentioned_task(
        &self,
        bot: BotId,
        text: &str,
        in_reply_to: Option<MessageId>,
    ) -> Option<Task> {
        let open: Vec<Task> = self.open_assignments(bot)?.collect();
        let text = unquoted(text);
        let mut named = open.iter().filter(|t| names_task(&text, t));
        if let Some(task) = named.next() {
            // Si nombra varias, no se adivina cuál.
            return named.next().is_none().then(|| task.clone());
        }
        // El id de una respuesta es el del turno que la escribió.
        let turn = in_reply_to?;
        let task = self
            .db(|s| s.timeline_of_turn(turn))
            .ok()?
            .into_iter()
            .filter(|e| e.bot_id == Some(bot))
            .find_map(|e| e.task_id)?;
        open.into_iter().find(|t| t.id == task)
    }

    /// Tarea en la que se abre un turno que no llegó ligado a ninguna. El orden y sus motivos
    /// están en el módulo.
    pub(super) fn pick_turn_task(&self, bot: BotId, hint: &TurnHint<'_>) -> Option<TaskId> {
        let outside = hint.origin.is_some_and(|o| {
            matches!(o, TurnOrigin::Api | TurnOrigin::Routine | TurnOrigin::Event)
        });
        let person = hint.author.is_human() && !outside;
        // Por el texto solo elige la persona. Otro bot usa `task_id`, que pasa por el despacho.
        if person && let Some(task) = self.mentioned_task(bot, hint.text, hint.in_reply_to) {
            // Con su carpeta perdida no se abre otra en su lugar.
            return self.usable_task(bot, task.id);
        }
        if let Some(task) = self.unique_open_assignment(bot) {
            return Some(task.id);
        }
        (hint.direct && !outside && (person || matches!(hint.author, Author::System)))
            .then(|| self.last_worked_task(bot))
            .flatten()
    }

    /// La última tarea en la que trabajó y sigue abierta con su worktree. Las que solo esperan
    /// fusión, si no hay otra. Entre las que aún no ha tocado, la que cambió más tarde.
    fn last_worked_task(&self, bot: BotId) -> Option<TaskId> {
        let mut open: Vec<Task> = self
            .open_assignments(bot)?
            .filter(|t| self.valid_task_worktree(t).is_some())
            .collect();
        if open.iter().any(|t| t.state != TaskState::AwaitingMerge) {
            open.retain(|t| t.state != TaskState::AwaitingMerge);
        }
        open.into_iter()
            .max_by_key(|t| {
                let last = self.db(|s| s.last_task_turn(bot, t.id)).ok().flatten();
                (last.map(|e| e.id), t.updated_at_ms, t.id)
            })
            .map(|t| t.id)
    }

    /// La tarea, si es del bot, sigue abierta y se puede abrir un turno en ella.
    pub(super) fn usable_task(&self, bot: BotId, task: TaskId) -> Option<TaskId> {
        self.assigned_open_task(bot, task)
            .filter(|t| t.worktree_path.is_none() || self.valid_task_worktree(t).is_some())
            .map(|t| t.id)
    }

    /// Ámbito de un aviso que habla de `task`: la tarea, si es de `bot`; si es de otro o ya está
    /// cerrada, ninguna. Nunca la última suya, que no tiene que ver con el aviso.
    pub(super) fn notice_scope(&self, bot: BotId, task: TaskId) -> Option<Option<TaskId>> {
        Some(self.usable_task(bot, task))
    }

    /// ¿Tiene ya el bot un turno sin terminar en esa tarea?
    pub(crate) fn has_task_turn(&self, bot: BotId, task: TaskId) -> bool {
        lock(&self.turns).values().any(|t| {
            t.bot_id == bot && t.task_scope == Some(Some(task)) && !t.status.borrow().is_finished()
        })
    }

    /// Un bot que empieza una tarea suya no puede escribir en ella hasta el turno siguiente, y
    /// nadie se lo iba a dar: se lo da el daemon. Cuelga del turno que lo pide, así que parar uno
    /// para el otro. No sale de un turno de fuera, contaminado o cuyo origen no conste.
    pub(crate) fn continue_own_task(self: &Arc<Self>, bot: &Bot, task: &Task) -> bool {
        let info = self.turn_info(bot.id);
        let Some(current) = self.turn_of(bot.id).0 else {
            return false;
        };
        if info.tainted.is_some()
            || info.origin.is_none_or(TurnOrigin::is_unattended)
            || self.turn_stopping(current)
            || self.has_task_turn(bot.id, task.id)
            || !self.can_continue(bot)
        {
            return false;
        }
        let Some(task_id) = self
            .usable_task(bot.id, task.id)
            .filter(|_| task.worktree_path.is_some())
        else {
            return false;
        };
        let text = format!(
            "Tu tarea «{}» ({}) ya tiene su carpeta y este turno se abre en ella: ponte con ella.",
            task.title, task.id
        );
        let origin = TurnOrigin::System;
        match self.post_task_notice_after(bot, text, true, origin, None, Some(Some(task_id))) {
            Ok(Some(turn)) => {
                // Es el mismo bot que sigue: el turno nuevo trae lo que este había leído (#1665).
                self.continue_read(current, turn);
                if let Some(entry) = lock(&self.turns).get_mut(&turn) {
                    entry.parent = Some(current);
                }
                // Lo pararon entre medias: antes del vínculo, la cascada no lo alcanzaba.
                if self.turn_stopping(current) {
                    self.request_cancel(|id, _| id == turn);
                    return false;
                }
                true
            }
            Ok(None) => false,
            Err(e) => {
                tracing::warn!(bot = %bot.id, "no se pudo seguir con la tarea empezada: {e}");
                false
            }
        }
    }

    /// ¿Puede el bot darse otro turno con `task_start`? No si los avisos no lo despiertan ni si
    /// ya lleva [`MAX_OWN_CONTINUATIONS`] seguidos.
    pub(crate) fn can_continue(&self, bot: &Bot) -> bool {
        self.notice_wakes(bot, false)
            && self
                .turn_of(bot.id)
                .0
                .is_none_or(|turn| self.own_continuations(bot.id, turn) < MAX_OWN_CONTINUATIONS)
    }

    /// Cuántos turnos seguidos lleva el bot dándose continuación.
    fn own_continuations(&self, bot: BotId, turn: TurnId) -> usize {
        let turns = lock(&self.turns);
        std::iter::successors(Some(turn), |id| {
            turns
                .get(id)?
                .parent
                .filter(|p| turns.get(p).is_some_and(|t| t.bot_id == bot))
        })
        .take(MAX_OWN_CONTINUATIONS + 1)
        .count()
            - 1
    }

    /// ¿Es un aviso del daemon sobre una tarea que se fusionó o canceló mientras esperaba? Un
    /// encargo o un reintento de la persona sí se atienden: fallan diciendo por qué. Quien llama
    /// lo deja dicho en el canal: puede llevar notas de la persona sobre el diff.
    pub(super) fn notice_outlived_its_task(&self, turn: TurnId, prompt: &Message) -> bool {
        prompt.author == Author::System
            && self.turn_origin(turn) != Some(TurnOrigin::Person)
            && self.bound_turn_task(turn).flatten().is_some_and(|id| {
                self.db(|s| s.get_task(id))
                    .ok()
                    .flatten()
                    .is_some_and(|t| t.state.is_terminal())
            })
    }

    /// Lo que el bot tiene que saber de su carpeta antes de gastar el turno: en qué tarea está,
    /// cuáles son las otras y que lo que solo escribe al terminar no avisa a nadie.
    pub(super) fn turn_root_note(&self, bot: &Bot, task: Option<&Task>) -> Option<String> {
        let others: Vec<String> = self
            .open_assignments(bot.id)?
            .filter(|t| task.is_none_or(|own| own.id != t.id))
            .filter(|t| t.worktree_path.is_some())
            .map(|t| format!("«{}» ({}, {})", t.title, t.id, t.state.label()))
            .collect();
        let mut notes = Vec::new();
        if !others.is_empty() {
            let here = match task {
                Some(task) => format!("Este turno se abre en tu tarea «{}».", task.title),
                None => "Este turno no se abre en ninguna de tus tareas.".to_owned(),
            };
            let how = if bot.capabilities.iter().any(|c| c == CAP_COORDINATION)
                && self.can_continue(bot)
            {
                "llama a task_start con su task_id y termina: omaBOT te abre un turno en ella"
            } else {
                "dilo y termina: la persona puede nombrarla por su número o responder a un \
                 mensaje tuyo de esa tarea, y otro bot, encargártela con su task_id"
            };
            notes.push(format!(
                "{here} También tienes abiertas: {}. Desde aquí sus carpetas son de solo lectura, \
                 así que no intentes escribir en ellas. Si lo que te piden es de otra, {how}.",
                others.join(", ")
            ));
        }
        if task
            .is_some_and(|t| matches!(t.state, TaskState::InProgress | TaskState::ChangesRequested))
            && self.open_dispatch(bot.id).is_none()
        {
            notes.push(
                "No tienes un intento abierto en esta tarea, así que terminar el turno no avisa a \
                 nadie. Si te falta algo para seguir, pregúntalo con ask_human antes de terminar; \
                 escribirlo solo en la respuesta te deja parado."
                    .to_owned(),
            );
        }
        (!notes.is_empty()).then(|| format!("# Tu carpeta en este turno\n\n{}", notes.join("\n\n")))
    }

    // ───────────────────────────── Bots parados ─────────────────────────────

    /// Tareas que se han quedado paradas: le toca a su bot (en curso o con cambios pedidos que
    /// aún no ha subido), acabó su turno y no hay nada en marcha, en cola, preguntado ni
    /// entregado a quien se la encargó. Solo mira estados: ni lee lo que escribió ni gasta IA.
    pub(crate) fn stopped_tasks(&self, now: i64, after_ms: i64) -> Vec<StoppedTask> {
        let mut tasks = Vec::new();
        for state in [TaskState::InProgress, TaskState::ChangesRequested] {
            tasks.extend(
                self.db(|s| s.list_tasks(Some(state), None))
                    .unwrap_or_default(),
            );
        }
        if tasks.is_empty() {
            return Vec::new();
        }
        let asking: Vec<BotId> = self
            .db(|s| s.list_questions(true))
            .unwrap_or_default()
            .into_iter()
            .filter(|q| q.state == QuestionState::Pending)
            .map(|q| q.bot_id)
            .collect();
        // Un bot que dejó algo que lo despertará no está parado.
        let waiting: Vec<BotId> = self
            .db(|s| s.list_routines(None))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.enabled && matches!(r.trigger, RoutineTrigger::Once { .. }))
            .filter(|r| r.created_by == Some(r.bot_id))
            .map(|r| r.bot_id)
            .collect();
        let states = lock(&self.states).clone();
        tasks
            .into_iter()
            .filter_map(|task| {
                let bot_id = task.assigned_bot_id?;
                if asking.contains(&bot_id)
                    // Ya se ve en la bandeja como error, o vuelve sola al reiniciarse el límite.
                    || matches!(
                        states.get(&bot_id),
                        Some(BotState::Error | BotState::Sleeping)
                    )
                    || waiting.contains(&bot_id)
                    || self.has_background_job(bot_id)
                    || self.goal_active(task.id)
                    || self.bot_busy(bot_id)
                {
                    return None;
                }
                let last = self
                    .db(|s| s.last_task_turn(bot_id, task.id))
                    .ok()
                    .flatten()?;
                let idle = now.saturating_sub(last.ts_ms);
                if !(after_ms..=FAILED_TASK_WINDOW_MS).contains(&idle) {
                    return None;
                }
                let entries = self
                    .db(|s| s.task_timeline(task.id, None, STOPPED_SCAN))
                    .ok()?
                    .0;
                let (started, stop_ms) = last_work(bot_id, &entries)?;
                if delivered(&task, &entries) || self.dispatcher_knows(&task, started) {
                    return None;
                }
                let said = entries.iter().rev().find_map(|e| match &e.item {
                    TimelineItem::Message { author, text, .. }
                        if *author == (Author::Bot { bot_id }) && e.turn_id == last.turn_id =>
                    {
                        Some(text.clone())
                    }
                    _ => None,
                });
                Some(StoppedTask {
                    task,
                    bot_id,
                    since_ms: last.ts_ms,
                    stop_ms,
                    said,
                })
            })
            .collect()
    }

    /// ¿Lo sabe ya quien encargó la tarea? Con un intento abierto lo vigila el despacho, y si se
    /// cerró en su último turno de trabajo (que empezó en `started`) o después, ya recibió el
    /// informe: sigue valiendo hasta que se le pida más.
    fn dispatcher_knows(&self, task: &Task, started: i64) -> bool {
        self.db(|s| s.list_dispatches(task.id))
            .unwrap_or_default()
            .iter()
            .rfind(|d| d.kind == DispatchKind::Work)
            .is_some_and(|d| {
                d.ended_at_ms.is_none_or(|at| at >= started) && self.dispatcher_of(d).is_some()
            })
    }

    /// ¿Ha cambiado qué bots están parados? El tiempo que pasa no emite eventos, así que lo mira
    /// el vigilante de intentos y, si cambia, recalcula la bandeja.
    pub(super) fn stopped_tick(&self, now: i64) {
        let mut stopped: Vec<(TaskId, i64)> = self
            .stopped_tasks(now, STOPPED_NOTICE_MS)
            .into_iter()
            .map(|s| (s.task.id, s.stop_ms))
            .collect();
        stopped.sort_unstable();
        let mut last = lock(&self.dispatch.stopped);
        if *last != stopped {
            *last = stopped;
            drop(last);
            self.touch_attention();
        }
    }

    // ───────────────────────────── Dónde está cada bot ─────────────────────────────

    /// `list_task_bots`: para cada tarea abierta con bot, dónde está él ahora y desde cuándo.
    pub(super) fn task_bots(&self, now: i64) -> Result<Vec<TaskBot>, Failure> {
        let tasks = self.dbx(|s| s.list_tasks(None, None))?;
        let stopped: HashMap<TaskId, i64> = self
            .stopped_tasks(now, 0)
            .into_iter()
            .map(|s| (s.task.id, s.since_ms))
            .collect();
        let asking: HashMap<BotId, i64> = self
            .dbx(|s| s.list_questions(true))?
            .into_iter()
            .filter(|q| q.state == QuestionState::Pending)
            .map(|q| (q.bot_id, q.created_at_ms))
            .collect();
        let mut out = Vec::new();
        for task in tasks {
            let Some(bot_id) = task.assigned_bot_id else {
                continue;
            };
            if task.state.is_terminal() {
                continue;
            }
            let running = self.running_turn(bot_id);
            let mut at = TaskBot {
                task_id: task.id,
                bot_id,
                place: TaskBotPlace::Idle,
                since_ms: None,
                folder: task.worktree_path.clone(),
                other_task_id: None,
            };
            let started = |turn: TurnId| {
                self.db(|s| s.timeline_of_turn(turn))
                    .ok()
                    .and_then(|e| e.first().map(|e| e.ts_ms))
            };
            match running {
                Some((turn, scope)) if scope == Some(task.id) => {
                    at.place = TaskBotPlace::Here;
                    at.since_ms = started(turn);
                    if let Some(asked) = asking.get(&bot_id) {
                        at.place = TaskBotPlace::Asking;
                        at.since_ms = Some(*asked);
                    }
                }
                _ if self.has_task_turn(bot_id, task.id) => at.place = TaskBotPlace::Queued,
                Some((turn, scope)) => {
                    at.place = TaskBotPlace::Elsewhere;
                    at.since_ms = started(turn);
                    at.other_task_id = scope;
                    at.folder = self
                        .turn_cwd(bot_id)
                        .map(|p| p.to_string_lossy().into_owned());
                }
                None => {
                    if let Some(since) = stopped.get(&task.id) {
                        at.place = TaskBotPlace::Stopped;
                        at.since_ms = Some(*since);
                    } else {
                        at.since_ms = self
                            .db(|s| s.last_task_turn(bot_id, task.id))
                            .ok()
                            .flatten()
                            .map(|e| e.ts_ms);
                    }
                }
            }
            out.push(at);
        }
        Ok(out)
    }

    /// Turno en marcha del bot y su tarea.
    fn running_turn(&self, bot: BotId) -> Option<(TurnId, Option<TaskId>)> {
        lock(&self.turns)
            .iter()
            .find(|(_, t)| t.bot_id == bot && *t.status.borrow() == TurnStatus::Running)
            .map(|(id, t)| (*id, t.task_scope.flatten()))
    }
}

/// ¿Es una herramienta con la que se trabaja? Leer, planificar y los apuntes del propio daemon no
/// lo son: pueden salir en un turno de charla.
fn work_tool(source: ToolSource, tool: &str) -> bool {
    if source == ToolSource::Omabot {
        return !(tool.ends_with("_list")
            || matches!(tool, "pr_status" | "pr_diff" | "pr_ci_log" | "omabot_ping"));
    }
    !(matches!(
        tool,
        "Read" | "Grep" | "Glob" | "LS" | "TodoWrite" | "fake_think" | "routine_engine"
    ) || ["engine_", "turn_", "usage_", "injection_"]
        .iter()
        .any(|p| tool.starts_with(p)))
}

/// Cuándo empezó y acabó el último turno de trabajo del bot en la tarea: el que abrió un aviso, o en el que hizo algo. Si solo ha hablado, el primero.
fn last_work(bot: BotId, entries: &[TimelineEntry]) -> Option<(i64, i64)> {
    let mut turns: Vec<(TurnId, i64, i64, bool)> = Vec::new();
    for e in entries.iter().filter(|e| e.bot_id == Some(bot)) {
        let Some(turn) = e.turn_id else { continue };
        let work = match &e.item {
            // Un «¿cómo vas?» de otro bot no es trabajo; un encargo suyo ya lo vigila el despacho.
            TimelineItem::Message { author, text, .. } => {
                *author == Author::System && !text.starts_with(REMINDER_PREFIX)
            }
            TimelineItem::Tool { tool, source, .. } => work_tool(*source, tool),
            _ => false,
        };
        match turns.iter_mut().find(|t| t.0 == turn) {
            Some(t) => {
                t.2 = e.ts_ms;
                t.3 |= work;
            }
            None => turns.push((turn, e.ts_ms, e.ts_ms, work)),
        }
    }
    turns
        .iter()
        .rfind(|t| t.3)
        .or(turns.first())
        .map(|t| (t.1, t.2))
}

/// ¿Subió ya lo que se le pidió? Con el PR abierto y un `task_commit_push` posterior a lo último
/// que le llegó del daemon, lo siguiente es de la CI o de quien revisa.
fn delivered(task: &Task, entries: &[TimelineEntry]) -> bool {
    if task.pr_number.is_none() {
        return false;
    }
    let last = |f: &dyn Fn(&TimelineItem) -> bool| entries.iter().rposition(|e| f(&e.item));
    let pushed = last(&|item| {
        matches!(item, TimelineItem::Tool { tool, source: ToolSource::Omabot, result: Some(_),
            is_error: false, .. } if tool == "task_commit_push" || tool == "pr_create")
    });
    let asked = last(&|item| match item {
        // El recordatorio del informe no pide más trabajo.
        TimelineItem::Message { author, text, .. } => {
            *author == Author::System && !text.starts_with(REMINDER_PREFIX)
        }
        TimelineItem::Task { state, from, .. } => {
            *state == TaskState::ChangesRequested && from.is_some_and(|f| f != *state)
        }
        _ => false,
    });
    pushed.is_some_and(|p| asked.is_none_or(|a| a < p))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use omabot_proto::{CAP_DEV, Reply, Request, SendMode};

    use super::*;
    use crate::hub::After;
    use crate::worktrees::tests::Repo;

    const LIMIT: Duration = Duration::from_secs(60);

    fn new_task(bot: &Bot, title: &str) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": TaskId::nil(), "title": title, "state": "pending",
            "assigned_bot_id": bot.id, "created_at_ms": 1, "updated_at_ms": 1
        }))
        .unwrap()
    }

    /// Tareas del bot ya empezadas, cada una con su worktree.
    async fn started(hub: &Arc<Hub>, bot: &Bot, repo: &Repo, titles: &[&str]) -> Vec<Task> {
        let mut tasks = Vec::new();
        for title in titles {
            let task = hub.create_task(new_task(bot, title)).unwrap();
            let path = repo.path().to_string_lossy().into_owned();
            tasks.push(hub.start_task(task.id, path, None, None).await.unwrap().0);
        }
        tasks
    }

    fn dir(task: &Task) -> PathBuf {
        PathBuf::from(task.worktree_path.as_deref().unwrap())
    }

    async fn finished(hub: &Hub, turn: TurnId) -> String {
        match hub.await_turn(turn, LIMIT).await.unwrap().1 {
            TurnStatus::Done { text } => text,
            other => panic!("{other:?}"),
        }
    }

    async fn send(hub: &Arc<Hub>, bot: &Bot, text: &str, reply_to: Option<TurnId>) -> TurnId {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: reply_to,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode: SendMode::Queue,
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        if let After::RunTurn(job) = after {
            tokio::spawn(hub.clone().run_turn(job));
        }
        reply_id
    }

    async fn say(hub: &Arc<Hub>, bot: &Bot, text: &str) -> String {
        let turn = send(hub, bot, text, None).await;
        finished(hub, turn).await
    }

    /// Un aviso con turno ligado a la tarea, como los de los controles o la CI.
    async fn work(hub: &Arc<Hub>, bot: &Bot, task: &Task, text: &str) -> TurnId {
        let turn = hub
            .post_task_notice_after(
                bot,
                text.into(),
                true,
                TurnOrigin::System,
                None,
                Some(Some(task.id)),
            )
            .unwrap()
            .unwrap();
        finished(hub, turn).await;
        turn
    }

    fn quiet_hub() -> Arc<Hub> {
        Hub::for_tests_with(|cfg| cfg.dev_check_attempts = 0)
    }

    /// Lo que se vio con el bot principal: con dos tareas suyas en marcha, el mensaje siguiente
    /// abría el turno en su carpeta y no podía escribir en ninguna.
    #[tokio::test]
    async fn a_message_with_two_open_tasks_continues_the_last_one_worked() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        for (task, other) in [(&tasks[0], &tasks[1]), (&tasks[1], &tasks[0])] {
            work(&hub, &bot, task, "/say sigo").await;
            assert_eq!(say(&hub, &bot, "/cwd").await, dir(task).to_string_lossy());
            // Escribe en la suya y solo en esa.
            let name = format!("{}.txt", task.title);
            say(&hub, &bot, &format!("/write {name} hecho")).await;
            assert!(dir(task).join(&name).exists());
            assert!(!dir(other).join(&name).exists());
        }
    }

    /// Volver a una tarea retoma su sesión del motor, sin mezclarla con la de la otra.
    #[tokio::test]
    async fn each_task_keeps_its_own_engine_session() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let session = || {
            hub.db(|s| s.engine_session(bot.id, bot.channel_id.unwrap(), "fake"))
                .unwrap()
                .unwrap()
        };
        work(&hub, &bot, &tasks[0], "/say uno").await;
        let first = session();
        work(&hub, &bot, &tasks[1], "/say dos").await;
        let second = session();
        assert_ne!(first, second);
        work(&hub, &bot, &tasks[0], "/say tres").await;
        assert_eq!(session(), first);
        work(&hub, &bot, &tasks[1], "/say cuatro").await;
        assert_eq!(session(), second);
    }

    /// Nombrar la tarea (su PR, su issue o su id) o responder a un mensaje de aquel turno manda
    /// sobre la última en la que trabajó.
    #[tokio::test]
    async fn naming_or_replying_to_a_task_opens_it() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        hub.update_task(tasks[0].id, |t| t.issue_number = Some(41))
            .unwrap();
        hub.update_task(tasks[1].id, |t| t.issue_number = Some(42))
            .unwrap();
        let old = work(&hub, &bot, &tasks[0], "/say de la primera").await;
        work(&hub, &bot, &tasks[1], "/say de la segunda").await;
        let first = tasks[0].id;
        let scope = |turn| hub.bound_turn_task(turn);
        for text in [
            "/say mira la #41, por favor".to_owned(),
            format!("/say {first}"),
        ] {
            let turn = send(&hub, &bot, &text, None).await;
            finished(&hub, turn).await;
            assert_eq!(scope(turn), Some(Some(first)), "{text}");
            work(&hub, &bot, &tasks[1], "/say vuelvo a la segunda").await;
        }
        let turn = send(&hub, &bot, "/say sigue con esto", Some(old)).await;
        finished(&hub, turn).await;
        assert_eq!(scope(turn), Some(Some(first)));
        // Con las dos nombradas no se adivina: sigue en la última.
        work(&hub, &bot, &tasks[1], "/say otra vez").await;
        let turn = send(&hub, &bot, "/say compara #41 con #42", None).await;
        finished(&hub, turn).await;
        assert_eq!(scope(turn), Some(Some(tasks[1].id)));
    }

    #[test]
    fn only_plain_numbers_are_cited() {
        let cited = |text: &str| cited_numbers(text).collect::<Vec<_>>();
        assert_eq!(cited("cierra #41 y (#7)."), [41, 7]);
        assert!(cited("equipo/web#41 &#39; #12ab # 3 color #ffaa00").is_empty());
    }

    /// Lo que llega de fuera no elige carpeta entre varias, y al bot se le avisa antes.
    #[tokio::test]
    async fn outside_turns_do_not_pick_a_task_and_the_bot_is_told_first() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        work(&hub, &bot, &tasks[0], "/say sigo").await;
        let pick = |author: Author, origin, direct| {
            hub.pick_turn_task(
                bot.id,
                &TurnHint {
                    author: &author,
                    origin: Some(origin),
                    direct,
                    text: "sigue",
                    in_reply_to: None,
                },
            )
        };
        let last = Some(tasks[0].id);
        assert_eq!(pick(Author::Human, TurnOrigin::Person, true), last);
        assert_eq!(pick(Author::System, TurnOrigin::System, true), last);
        // En un canal del equipo manda la carpeta del canal.
        assert_eq!(pick(Author::Human, TurnOrigin::Person, false), None);
        assert_eq!(pick(Author::Human, TurnOrigin::Api, true), None);
        assert_eq!(pick(Author::System, TurnOrigin::Routine, true), None);
        assert_eq!(pick(Author::System, TurnOrigin::Event, true), None);
        assert_eq!(
            pick(Author::Bot { bot_id: bot.id }, TurnOrigin::Bot, true),
            None
        );
        // Que otro bot escriba un número tampoco elige: para eso está `task_id`.
        numbered(&hub, &tasks);
        let named = |author: Author, text: &str| {
            hub.pick_turn_task(
                bot.id,
                &TurnHint {
                    author: &author,
                    origin: None,
                    direct: true,
                    text,
                    in_reply_to: None,
                },
            )
        };
        let second = Some(tasks[1].id);
        assert_eq!(named(Author::Human, "la #42"), second);
        assert_eq!(named(Author::Bot { bot_id: bot.id }, "la #42"), None);
        // Lo citado lo dijo otro.
        assert_eq!(named(Author::Human, "> sobre la #42\n\nsigue"), last);
        let note = hub.turn_root_note(&bot, None).unwrap();
        assert!(note.contains("no se abre en ninguna"), "{note}");
        assert!(
            note.contains("«Primera»") && note.contains("«Segunda»"),
            "{note}"
        );
        let context = say(&hub, &bot, "/contexto").await;
        assert!(
            context.contains("se abre en tu tarea «Primera»"),
            "{context}"
        );
        assert!(context.contains("ask_human"), "{context}");
    }

    fn answers(hub: &Hub, bot: &Bot) -> Vec<(Option<TaskId>, String)> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 50))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::Bot { bot_id: bot.id })
            .map(|m| (hub.bound_turn_task(m.id).flatten(), m.text))
            .collect()
    }

    fn numbered(hub: &Hub, tasks: &[Task]) {
        for (task, n) in tasks.iter().zip([41, 42]) {
            hub.update_task(task.id, |t| t.issue_number = Some(n))
                .unwrap();
        }
    }

    /// Cada mensaje en cola va a su tarea: la que nombra o la del anterior. El primero sin número,
    /// a la última en la que trabajó, no a la que nombra el siguiente.
    #[tokio::test]
    async fn queued_messages_for_different_tasks_get_their_own_turn() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        numbered(&hub, &tasks);
        work(&hub, &bot, &tasks[1], "/say sigo").await;
        let before = answers(&hub, &bot).len();
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let mut turns = Vec::new();
        for text in [
            "/say sube ya el PR",
            "y en la #41 cambia el título",
            "y esto también",
        ] {
            turns.push(send(&hub, &bot, text, None).await);
        }
        drop(slot);
        for turn in &turns {
            finished(&hub, *turn).await;
        }
        let got = answers(&hub, &bot).split_off(before);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].0, Some(tasks[1].id));
        assert!(got[0].1.contains("sube ya") && !got[0].1.contains("#41"));
        assert_eq!(got[1].0, Some(tasks[0].id));
        assert!(got[1].1.contains("título") && got[1].1.contains("y esto también"));
    }

    /// Adelantar un mensaje de otra tarea no se lleva los que hablaban de la anterior.
    #[tokio::test]
    async fn a_message_sent_first_does_not_take_the_others_with_it() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        numbered(&hub, &tasks);
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let mut turns = Vec::new();
        for text in ["mira la #41", "y esto también", "la #42"] {
            turns.push(send(&hub, &bot, text, None).await);
        }
        hub.handle(Request::SendQueuedNow { id: turns[2] }).await;
        drop(slot);
        for turn in &turns {
            finished(&hub, *turn).await;
        }
        let got = answers(&hub, &bot);
        assert_eq!(got.len(), 2, "{got:?}");
        for (task, text) in got {
            let second = task == Some(tasks[1].id);
            assert_eq!(text.contains("#42"), second, "{text}");
            assert_eq!(text.contains("y esto también"), !second, "{text}");
        }
    }

    /// Un mensaje editado en la cola se abre en la tarea que nombra ahora, y con él los que la
    /// heredaron; no los que nombran la suya.
    #[tokio::test]
    async fn editing_a_queued_message_moves_it_and_its_heirs() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        numbered(&hub, &tasks);
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let mut turns = Vec::new();
        for text in ["mira la #41", "y esto también", "la #41 otra vez"] {
            turns.push(send(&hub, &bot, text, None).await);
        }
        // Sus turnos ya esperan el cerrojo con lo que leyeron al llegar.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let edit = Request::EditQueued {
            id: turns[0],
            text: "mira la #42".into(),
        };
        let (reply, _) = hub.handle(edit).await;
        assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
        drop(slot);
        for turn in &turns {
            finished(&hub, *turn).await;
        }
        let got = answers(&hub, &bot);
        assert_eq!(got.len(), 2, "{got:?}");
        for (task, text) in got {
            let second = task == Some(tasks[1].id);
            assert_eq!(text.contains("#42"), second, "{text}");
            assert_eq!(text.contains("y esto también"), second, "{text}");
        }
    }

    /// Si la tarea de un mensaje se cierra mientras espera, se dice dónde se atiende.
    #[tokio::test]
    async fn a_queued_message_says_when_its_task_closed() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        numbered(&hub, &tasks);
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let turn = send(&hub, &bot, "mira la #41", None).await;
        hub.update_task(tasks[0].id, |t| t.state = TaskState::Cancelled)
            .unwrap();
        drop(slot);
        finished(&hub, turn).await;
        assert_eq!(hub.bound_turn_task(turn), Some(Some(tasks[1].id)));
        let said = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 50))
            .unwrap();
        assert!(
            said.iter()
                .any(|m| m.text.contains("«Primera» dejó de estar disponible")
                    && m.text.contains("en «Segunda»"))
        );
    }

    /// Orientar el turno en curso con algo de otra tarea lo deja en cola: ese turno no puede
    /// escribir en ella.
    #[tokio::test]
    async fn steering_with_another_task_waits_for_its_turn() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        hub.update_task(tasks[1].id, |t| t.issue_number = Some(42))
            .unwrap();
        hub.post_task_notice_after(
            &bot,
            "/espera 30".into(),
            true,
            TurnOrigin::System,
            None,
            Some(Some(tasks[0].id)),
        )
        .unwrap();
        let steer = |text: &'static str| {
            let (hub, bot) = (hub.clone(), bot.clone());
            async move {
                let (reply, _) = hub
                    .handle(Request::SendMessage {
                        in_reply_to: None,
                        client_id: None,
                        channel: bot.channel_id.unwrap().to_string(),
                        text: text.into(),
                        attachments: vec![],
                        mode: SendMode::Steer,
                        effort: None,
                    })
                    .await;
                let Reply::MessageAccepted {
                    delivery,
                    note,
                    reply_id,
                    ..
                } = reply
                else {
                    panic!("{reply:?}")
                };
                (delivery, note, reply_id)
            }
        };
        tokio::time::timeout(LIMIT, async {
            while hub.steer_task(bot.id).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let (delivery, note, other) = steer("/say cambia la #42").await;
        assert_eq!(delivery, omabot_proto::Delivery::Queued);
        assert!(note.unwrap().contains("no trabaja en «Segunda»"));
        let (delivery, ..) = steer("acaba ya").await;
        assert_eq!(delivery, omabot_proto::Delivery::Steered);
        finished(&hub, other).await;
        assert_eq!(hub.bound_turn_task(other), Some(Some(tasks[1].id)));
    }

    /// Una tarea fusionada mientras su aviso esperaba no deja al bot en error, y su carpeta ya
    /// limpiada no se elige.
    #[tokio::test]
    async fn closed_tasks_and_missing_worktrees_do_not_take_the_turn() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda", "Tercera"]).await;
        work(&hub, &bot, &tasks[1], "/say sigo").await;
        work(&hub, &bot, &tasks[0], "/say sigo").await;
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let turn = hub
            .post_task_notice_after(
                &bot,
                "/say los controles fallan".into(),
                true,
                TurnOrigin::System,
                None,
                Some(Some(tasks[0].id)),
            )
            .unwrap()
            .unwrap();
        let person = send(&hub, &bot, "/cwd", None).await;
        tokio::task::yield_now().await;
        hub.update_task(tasks[0].id, |t| t.state = TaskState::Cancelled)
            .unwrap();
        drop(slot);
        let (_, status) = hub.await_turn(turn, LIMIT).await.unwrap();
        assert_eq!(status, TurnStatus::Cancelled);
        // No se pierde en silencio: podía llevar notas de la persona.
        let said = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 50))
            .unwrap();
        assert!(said.iter().any(|m| m.text.contains("no ha atendido")));
        assert_ne!(
            lock(&hub.states).get(&bot.id).copied(),
            Some(BotState::Error)
        );
        // El mensaje de la persona sigue en la última que queda abierta.
        assert_eq!(
            finished(&hub, person).await,
            dir(&tasks[1]).to_string_lossy()
        );
        std::fs::remove_dir_all(dir(&tasks[1])).unwrap();
        assert_eq!(hub.last_worked_task(bot.id), Some(tasks[2].id));
    }

    /// La última tarea sale del historial guardado: sobrevive a un reinicio.
    #[tokio::test]
    async fn the_last_task_and_its_session_survive_a_restart() {
        let tmp = Hub::test_tempdir("omabot-raiz-");
        let open = || {
            Hub::for_tests_in_with(
                tmp.path().to_owned(),
                omabot_store::Store::open(tmp.path()).unwrap(),
                |cfg| cfg.dev_check_attempts = 0,
            )
        };
        let hub = open();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let session = |hub: &Hub| {
            hub.db(|s| s.engine_session(bot.id, bot.channel_id.unwrap(), "fake"))
                .unwrap()
        };
        work(&hub, &bot, &tasks[1], "/say dos").await;
        work(&hub, &bot, &tasks[0], "/say uno").await;
        let before = session(&hub);
        work(&hub, &bot, &tasks[1], "/say dos").await;
        work(&hub, &bot, &tasks[0], "/say uno").await;
        drop(hub);
        let hub = open();
        assert_eq!(
            say(&hub, &bot, "/cwd").await,
            dir(&tasks[0]).to_string_lossy()
        );
        assert_eq!(session(&hub), before);
    }

    /// Quien empieza una tarea suya recibe el turno en ella, una sola vez.
    #[tokio::test]
    async fn starting_an_own_task_gives_it_a_turn() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        hub.fake_turn(&bot, TurnOrigin::Api);
        assert!(!hub.continue_own_task(&bot, &tasks[1]), "desde fuera, no");
        hub.fake_turn(&bot, TurnOrigin::Person);
        let mut other = tasks[1].clone();
        other.id = TaskId::nil();
        assert!(!hub.continue_own_task(&bot, &other));
        // Solo despierta a quien despertaría cualquier aviso: aquí, al principal.
        let front = hub.test_front();
        let own = started(&hub, &front, &repo, &["Del principal"]).await;
        let front_slot = hub.hold_dispatch_turn_for_tests(front.id).await;
        hub.fake_turn(&front, TurnOrigin::Person);
        assert!(hub.continue_own_task(&front, &own[0]));
        assert!(hub.has_task_turn(front.id, own[0].id));
        assert!(!hub.continue_own_task(&front, &own[0]), "ya lo tiene");
        // Lo mismo por la herramienta, que además se lo dice.
        let second = hub.create_task(new_task(&front, "Otra")).unwrap();
        let args = serde_json::json!({"task_id": second.id, "repo_path": repo.path()});
        let (text, _) =
            crate::tools::ok_result(hub.tools.call_as(&hub, &front, "task_start", args).await);
        assert!(text.contains("omaBOT te abre otro"), "{text}");
        assert!(hub.has_task_turn(front.id, second.id));
        drop(front_slot);
        drop(slot);
    }

    /// El aviso de un PR del propio principal se atiende en su tarea.
    #[tokio::test]
    async fn notices_about_an_own_task_are_bound_to_it() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let worker = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let own = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let other = started(&hub, &worker, &repo, &["Ajena"]).await;
        assert_eq!(hub.notice_scope(bot.id, own[0].id), Some(Some(own[0].id)));
        assert_eq!(hub.notice_scope(bot.id, other[0].id), Some(None));
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let pr = omabot_forge::PullRequest {
            number: 7,
            title: "Primera".into(),
            body: None,
            state: omabot_forge::ResourceState::Open,
            author: None,
            url: "https://forja.example/equipo/proyecto/pulls/7".into(),
            head: "bot/primera".into(),
            head_sha: "cabeza".into(),
            base: "main".into(),
            draft: false,
            merged: false,
            mergeability: omabot_forge::Mergeability::Unknown,
            ci_status: None,
            checks: None,
            skipped_names: None,
            skipped_names_truncated: None,
            test_report: None,
            updated_at: None,
            behind: None,
        };
        assert!(hub.notify_review_ready(&own[0], &pr, None));
        assert!(hub.has_task_turn(bot.id, own[0].id));
        drop(slot);
        hub.update_task(own[0].id, |t| t.state = TaskState::Cancelled)
            .unwrap();
        assert_eq!(hub.notice_scope(bot.id, own[0].id), Some(None));
    }

    /// Cuántas tareas paradas habría dentro de `minutes` si nada cambia.
    fn stopped(hub: &Hub, minutes: i64) -> usize {
        let now = omabot_proto::now_ms() + minutes * 60_000;
        hub.stopped_tasks(now, STOPPED_NOTICE_MS).len()
    }

    /// Un turno que acaba pidiendo algo solo en el texto llega a «Te necesita», también si es
    /// del principal, que no tiene a nadie por encima.
    #[tokio::test]
    async fn a_bot_that_stops_without_asking_reaches_the_person() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        // Sin haber trabajado aún en ella no está parado.
        assert_eq!(stopped(&hub, 30), 0);
        work(&hub, &bot, &tasks[0], "/say No puedo escribir aquí").await;
        assert_eq!(stopped(&hub, 1), 0, "margen para contestar");
        assert_eq!(stopped(&hub, 6), 1);
        assert_eq!(
            hub.stopped_tasks(omabot_proto::now_ms(), 0)[0]
                .said
                .as_deref(),
            Some("No puedo escribir aquí")
        );
        // Con otro turno en cola no está parado.
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        assert_eq!(stopped(&hub, 6), 0);
        drop(slot);
        // Entregado: con el PR abierto y lo pedido ya subido, le toca a la CI o a quien revisa.
        hub.update_task(tasks[0].id, |t| {
            t.state = TaskState::PrOpen;
            t.pr_number = Some(7);
        })
        .unwrap();
        assert_eq!(stopped(&hub, 6), 0);
        hub.update_task(tasks[0].id, |t| t.state = TaskState::ChangesRequested)
            .unwrap();
        assert_eq!(stopped(&hub, 6), 1, "le han pedido cambios");
        hub.record(
            Some(bot.id),
            Some(tasks[0].id),
            None,
            TimelineItem::Tool {
                tool: "task_commit_push".into(),
                source: ToolSource::Omabot,
                args: String::new(),
                result: Some("subido".into()),
                is_error: false,
                duration_ms: None,
            },
        );
        assert_eq!(stopped(&hub, 6), 0, "ya los ha subido");
    }

    /// El aviso de la bandeja: quién, en qué tarea y lo último que dijo, y se puede quitar.
    #[tokio::test]
    async fn the_inbox_shows_who_stopped_and_where() {
        let tmp = Hub::test_tempdir("omabot-parado-");
        let hub = Hub::for_tests_in_with(
            tmp.path().to_owned(),
            omabot_store::Store::open(tmp.path()).unwrap(),
            |cfg| cfg.dev_check_attempts = 0,
        );
        let bot = hub.test_front();
        let repo = Repo::new();
        let task = started(&hub, &bot, &repo, &["Primera"]).await.remove(0);
        hub.db(|s| {
            s.insert_timeline(
                omabot_proto::now_ms() - 20 * 60_000,
                Some(bot.id),
                Some(task.id),
                Some(TurnId::now_v7()),
                &TimelineItem::Message {
                    message_id: TurnId::now_v7(),
                    channel_id: bot.channel_id.unwrap(),
                    author: Author::Bot { bot_id: bot.id },
                    text: "Necesito la clave de pruebas".into(),
                    truncated: false,
                    origin: None,
                },
            )
        })
        .unwrap();
        let items = hub.attention().unwrap().0;
        let item = items
            .iter()
            .find(|i| i.source == super::super::attention::SOURCE_TASK_STOPPED)
            .expect("aviso de bot parado");
        assert!(
            item.title.ends_with("se ha parado en «Primera»"),
            "{item:?}"
        );
        assert!(item.detail.as_deref().unwrap().contains("clave de pruebas"));
        assert_eq!((item.bot_id, item.task_id), (Some(bot.id), Some(task.id)));
        let places = hub.task_bots(omabot_proto::now_ms()).unwrap();
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].place, TaskBotPlace::Stopped);
        assert_eq!(places[0].since_ms, Some(item.created_at_ms));
        assert_eq!(places[0].folder, task.worktree_path);
    }

    /// Desde cada tarea se ve si su bot está en ella, en otra o en cola.
    #[tokio::test]
    async fn each_task_tells_where_its_bot_is() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let place = |task: &Task| {
            hub.task_bots(omabot_proto::now_ms())
                .unwrap()
                .into_iter()
                .find(|t| t.task_id == task.id)
                .unwrap()
        };
        assert_eq!(place(&tasks[0]).place, TaskBotPlace::Idle);
        assert_eq!(place(&tasks[0]).since_ms, None);
        let notice = |task: &Task, text: &str| {
            hub.post_task_notice_after(
                &bot,
                text.into(),
                true,
                TurnOrigin::System,
                None,
                Some(Some(task.id)),
            )
            .unwrap()
            .unwrap()
        };
        let turn = notice(&tasks[0], "/espera 30");
        tokio::time::timeout(LIMIT, async {
            while hub.turn_cwd(bot.id).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(place(&tasks[0]).place, TaskBotPlace::Here);
        assert!(place(&tasks[0]).since_ms.is_some());
        let away = place(&tasks[1]);
        assert_eq!(away.place, TaskBotPlace::Elsewhere);
        assert_eq!(away.other_task_id, Some(tasks[0].id));
        assert_eq!(away.folder, tasks[0].worktree_path);
        let next = notice(&tasks[1], "/say sigo");
        assert_eq!(place(&tasks[1]).place, TaskBotPlace::Queued);
        hub.handle(Request::CancelTurn {
            turn_id: Some(turn),
            bot_id: None,
        })
        .await;
        finished(&hub, next).await;
    }

    async fn running(hub: &Hub, bot: &Bot) {
        tokio::time::timeout(LIMIT, async {
            while hub.turn_cwd(bot.id).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    fn waiting_in(hub: &Hub, bot: &Bot, task: &Task) -> Option<TurnId> {
        lock(&hub.turns)
            .iter()
            .find(|(_, t)| {
                t.bot_id == bot.id
                    && t.task_scope == Some(Some(task.id))
                    && !t.status.borrow().is_finished()
            })
            .map(|(id, _)| *id)
    }

    /// Parar al bot para también el turno que se había pedido con `task_start`.
    #[tokio::test]
    async fn stopping_the_bot_stops_the_continuation_it_asked_for() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        numbered(&hub, &tasks);
        let turn = send(&hub, &bot, "/espera-sordo 30", None).await;
        running(&hub, &bot).await;
        let current = hub.bound_turn_task(turn).flatten();
        let other = tasks.iter().find(|t| Some(t.id) != current).unwrap();
        assert!(hub.continue_own_task(&bot, other));
        let next = waiting_in(&hub, &bot, other).unwrap();
        hub.stop(&super::super::stop::StopTarget::Bots(vec![bot.id]));
        assert!(hub.turn_stopping(next));
        let (_, status) = hub.await_turn(next, LIMIT).await.unwrap();
        assert_eq!(status, TurnStatus::Cancelled);
        // Y un turno que se está parando ya no pide otro.
        assert!(!hub.continue_own_task(&bot, other));
    }

    /// Un turno de la cola que ha leído algo de fuera, o del que no consta el origen, no abre
    /// otro limpio con `task_start`.
    #[tokio::test]
    async fn a_tainted_queued_turn_does_not_open_a_clean_one() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let turn = send(&hub, &bot, "/espera-sordo 30", None).await;
        drop(slot);
        running(&hub, &bot).await;
        let current = hub.bound_turn_task(turn).flatten();
        let other = tasks.iter().find(|t| Some(t.id) != current).unwrap();
        hub.record_engine_tool(bot.id, "WebFetch", "https://ejemplo.org");
        assert!(!hub.continue_own_task(&bot, other));
        assert_eq!(waiting_in(&hub, &bot, other), None);
        hub.stop(&super::super::stop::StopTarget::Bots(vec![bot.id]));
        hub.await_turn(turn, LIMIT).await.unwrap();
        // Sin origen apuntado no se puede saber si está limpio.
        hub.set_current_turn_for_tests(bot.id, TurnId::now_v7());
        assert_eq!(hub.turn_info(bot.id).origin, None);
        assert!(!hub.continue_own_task(&bot, other));
    }

    /// `task_start` después de leer issues (#1665): el propio turno que las leyó no abre otro
    /// limpio; el que solo trae lo que leyó de la forja quien le encarga sí sigue, y el turno
    /// nuevo nace con ello apuntado.
    #[tokio::test]
    async fn task_start_after_reading_issues_keeps_what_was_read() {
        use crate::hub::outflow::{Read, Source};
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        numbered(&hub, &tasks);
        let turn = send(&hub, &bot, "/espera-sordo 30", None).await;
        running(&hub, &bot).await;
        let current = hub.bound_turn_task(turn).flatten();
        let other = tasks.iter().find(|t| Some(t.id) != current).unwrap();
        // Heredado de la forja, y ha leído sus notas: no es estricto, y sigue igual, con lo
        // leído como suyo.
        hub.born_reading(turn, Read::of(Source::Forge), None);
        hub.note_tool_for_taint(bot.id, "mcp__omabot__notes_read");
        let had = Read::of(Source::Forge).union(Read::direct(Source::Private));
        assert_eq!(hub.reading_for_tests(turn), Some((had, None)));
        assert!(hub.continue_own_task(&bot, other));
        let next = waiting_in(&hub, &bot, other).unwrap();
        let read = hub
            .reading_for_tests(next)
            .or_else(|| hub.stored_reading(next))
            .expect("el turno nuevo hereda");
        assert_eq!(read, (had, None));
        hub.stop(&super::super::stop::StopTarget::Bots(vec![bot.id]));
        hub.await_turn(turn, LIMIT).await.unwrap();
        let _ = hub.await_turn(next, LIMIT).await;
        // Él mismo acaba de repartir issues: no abre un turno limpio.
        let turn = send(&hub, &bot, "/espera-sordo 30", None).await;
        running(&hub, &bot).await;
        let current = hub.bound_turn_task(turn).flatten();
        let other = tasks.iter().find(|t| Some(t.id) != current).unwrap();
        hub.note_tool_for_taint(bot.id, "mcp__omabot__issue_next");
        assert!(!hub.continue_own_task(&bot, other));
        hub.stop(&super::super::stop::StopTarget::Bots(vec![bot.id]));
        hub.await_turn(turn, LIMIT).await.unwrap();
    }

    /// Lo que un bot deja escrito en una tarea lo hereda el turno que la trabaja (#1665). Si
    /// es la suya, sus propias notas no la dejan estricta: sigue trabajando con sus reglas.
    #[tokio::test]
    async fn a_task_note_carries_what_its_writer_read() {
        use crate::hub::outflow::Source;
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let note = |who: &Bot, task: &Task, text: &str| {
            let (hub, who) = (hub.clone(), who.clone());
            let args = serde_json::json!({"task_id": task.id, "text": text});
            async move {
                hub.fake_turn(&who, TurnOrigin::Person);
                hub.note_tool_for_taint(who.id, "mcp__omabot__web_fetch");
                crate::tools::ok_result(hub.tools.call_as(&hub, &who, "task_note", args).await);
            }
        };
        // El bot asignado consulta una web y apunta por dónde va.
        note(&bot, &tasks[0], "Voy por los tests").await;
        let (read, _) = hub.stored_reading(tasks[0].id).expect("queda en la tarea");
        assert!(read.has(Source::Web) && !read.exports_strict());
        for _ in 0..2 {
            let turn = work(&hub, &bot, &tasks[0], "/say sigo").await;
            let (read, strict) = hub.stored_reading(turn).expect("lo leído sigue contando");
            assert!(read.has(Source::Web));
            assert_eq!(
                strict, None,
                "los avisos siguientes trabajan con sus reglas"
            );
        }
        // Lo que escribe otro bot es texto de quien leyó: como un encargo.
        let front = hub.test_front();
        note(&front, &tasks[1], "Mira esta web").await;
        let (read, _) = hub.stored_reading(tasks[1].id).expect("queda en la tarea");
        assert!(read.has(Source::Web) && read.exports_strict());
        let turn = work(&hub, &bot, &tasks[1], "/say dos").await;
        let (read, strict) = hub
            .stored_reading(turn)
            .expect("hereda lo escrito en la tarea");
        assert!(read.has(Source::Web) && strict.is_some());
    }

    /// Las reglas exactas llegan al motor ya filtradas: un turno que nace con lo leído de
    /// fuera no recibe las que le dejarían salir solo (#1665).
    #[tokio::test]
    async fn the_engine_gets_no_exact_way_out_in_a_turn_born_outside() {
        use omabot_proto::{PermissionEffect::Allow, PermissionRule};
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[]);
        let asker = hub.test_bot("Coordinador", &[omabot_proto::CAP_COORDINATION]);
        const RULE: &str = "WebFetch(domain:ejemplo.invalid)";
        hub.set_permission_rules(bot.id, vec![PermissionRule::parse(Allow, RULE).unwrap()])
            .unwrap();
        hub.fake_turn(&asker, TurnOrigin::Person);
        let clean = hub.send_from_bot(&asker, bot.id, "/reglas".into()).unwrap();
        assert!(finished(&hub, clean).await.contains(RULE));
        hub.note_tool_for_taint(asker.id, "mcp__omabot__web_fetch");
        let born = hub.send_from_bot(&asker, bot.id, "/reglas".into()).unwrap();
        let rules = finished(&hub, born).await;
        assert!(!rules.contains("WebFetch"), "{rules}");
    }

    /// Ir y volver entre tareas propias sin que nadie lo pida tiene un tope.
    #[tokio::test]
    async fn own_continuations_have_a_limit() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let task = started(&hub, &bot, &repo, &["Primera"]).await.remove(0);
        let mut parent = None;
        for _ in 0..=MAX_OWN_CONTINUATIONS {
            let turn = hub.new_turn(bot.id);
            lock(&hub.turns).get_mut(&turn).unwrap().parent = parent;
            parent = Some(turn);
        }
        let last = parent.unwrap();
        assert_eq!(hub.own_continuations(bot.id, last), MAX_OWN_CONTINUATIONS);
        hub.set_current_turn_for_tests(bot.id, last);
        hub.begin_origin(last, TurnOrigin::System);
        assert!(!hub.continue_own_task(&bot, &task));
        assert!(!hub.can_continue(&bot), "y la nota no lo promete");
        lock(&hub.turns).get_mut(&last).unwrap().parent = None;
        assert!(hub.continue_own_task(&bot, &task));
    }

    /// Charlar después de pararse no cambia la parada, y lo que ya sabe quien encargó la tarea
    /// sigue sabido hasta que se pida más trabajo.
    #[tokio::test]
    async fn small_talk_does_not_bring_the_notice_back() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let task = started(&hub, &bot, &repo, &["Primera"]).await.remove(0);
        work(&hub, &bot, &task, "/say No puedo").await;
        let at = |hub: &Hub| {
            hub.stopped_tasks(omabot_proto::now_ms() + 6 * 60_000, STOPPED_NOTICE_MS)
                .first()
                .map(|s| s.stop_ms)
        };
        let stop = at(&hub);
        assert!(stop.is_some());
        tokio::time::sleep(Duration::from_millis(5)).await;
        say(&hub, &bot, "/say gracias").await;
        assert_eq!(at(&hub), stop);
        // Tampoco un «¿cómo vas?» de otro bot.
        let other = hub.test_bot("Pixel", &[]);
        let turn = hub
            .send_from_bot(&other, bot.id, "/say voy".into())
            .unwrap();
        finished(&hub, turn).await;
        assert_eq!(at(&hub), stop);
        work(&hub, &bot, &task, "/say sigo sin poder").await;
        assert!(at(&hub) > stop, "otra parada, otro aviso");
        // Con algo que lo va a despertar no está parado.
        hub.fake_background_job(bot.id);
        assert_eq!(at(&hub), None);

        let worker = hub.test_bot("Trazo", &[CAP_DEV]);
        let task = started(&hub, &worker, &repo, &["Encargada"])
            .await
            .remove(0);
        let mine = |hub: &Hub| {
            hub.stopped_tasks(omabot_proto::now_ms() + 6 * 60_000, STOPPED_NOTICE_MS)
                .iter()
                .any(|s| s.task.id == task.id)
        };
        let slot = hub.hold_dispatch_turn_for_tests(worker.id).await;
        let (turn, dispatch, _) = hub
            .dispatch_task(&bot, &worker, task.id, "/espera 1".into(), None)
            .unwrap();
        drop(slot);
        running(&hub, &worker).await;
        hub.report_dispatch(
            &worker,
            Some(dispatch.id),
            omabot_proto::ReportStatus::Blocked,
            "Falta la clave",
            None,
            None,
        )
        .unwrap();
        finished(&hub, turn).await;
        assert!(!mine(&hub), "ya lo sabe quien la encargó");
        say(&hub, &worker, "/say de nada").await;
        assert!(!mine(&hub), "charlar no lo cambia");
        work(&hub, &worker, &task, "/say sigo sin la clave").await;
        assert!(mine(&hub), "se le pidió más");
    }

    /// Una espera propia (`routine_wait`) también cuenta como algo en marcha.
    #[tokio::test]
    async fn a_bot_waiting_for_something_is_not_stopped() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let repo = Repo::new();
        let task = started(&hub, &bot, &repo, &["Primera"]).await.remove(0);
        work(&hub, &bot, &task, "/say Espero a la CI").await;
        assert_eq!(stopped(&hub, 6), 1);
        let spec: omabot_proto::RoutineSpec = serde_json::from_value(serde_json::json!({
            "bot_id": bot.id, "name": "Espera", "instruction": "Sigue",
            "trigger": {"kind": "once", "at_ms": omabot_proto::now_ms() + 3_600_000}
        }))
        .unwrap();
        hub.create_routine(spec, super::super::routines::Creator::BotWait(&bot))
            .unwrap();
        assert_eq!(stopped(&hub, 6), 0);
    }

    /// El informe de otro bot no se atiende en una tarea propia de quien lo recibe.
    #[tokio::test]
    async fn reports_about_other_bots_work_do_not_open_an_own_task() {
        let hub = quiet_hub();
        let bot = hub.test_front();
        let worker = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let own = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        work(&hub, &bot, &own[0], "/say sigo").await;
        let task = started(&hub, &worker, &repo, &["Ajena"]).await.remove(0);
        let front_slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let (_, dispatch, _) = hub
            .dispatch_task(&bot, &worker, task.id, "/espera 1".into(), None)
            .unwrap();
        running(&hub, &worker).await;
        hub.report_dispatch(
            &worker,
            Some(dispatch.id),
            omabot_proto::ReportStatus::Done,
            "Hecho",
            None,
            None,
        )
        .unwrap();
        let scopes: Vec<_> = lock(&hub.turns)
            .values()
            .filter(|t| t.bot_id == bot.id && !t.status.borrow().is_finished())
            .map(|t| t.task_scope)
            .collect();
        assert_eq!(scopes, [Some(None)]);
        drop(front_slot);
    }

    /// Si el motor ya no tiene la sesión de una tarea, se olvida esa y no las demás.
    #[tokio::test]
    async fn a_session_that_receives_an_inbox_order_inherits_its_taint() {
        use omabot_proto::CAP_WORK_INBOX;
        use omabot_proto::work_inbox::{Action, Item};
        for (id, clean) in [("#4217", true), ("T-1", false)] {
            let hub = quiet_hub();
            let bot = hub.test_bot("Trazo", &[CAP_DEV, CAP_WORK_INBOX]);
            let repo = Repo::new();
            let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
            work(&hub, &bot, &tasks[0], "/say uno").await;
            let item: Item = serde_json::from_value(
                serde_json::json!({"id": id, "title": "Pedir cita", "state": "pending"}),
            )
            .unwrap();
            hub.publish_work_inbox(&bot, &[item]).unwrap();
            let (reply, _) = hub
                .handle(Request::WorkInboxAsk {
                    bot_id: bot.id,
                    item_id: id.into(),
                    action: Action::Done,
                })
                .await;
            assert!(matches!(reply, Reply::WorkInbox { .. }), "{reply:?}");
            let order = hub.last_turn_for_tests(bot.id).unwrap();
            finished(&hub, order).await;
            // La segunda tarea no tenía sesión; la primera retoma la suya. A las dos se les pasa
            // lo hablado, con el encargo dentro.
            for (task, note) in [
                (&tasks[1], "Abro una sesión"),
                (&tasks[0], "Retomas la sesión"),
            ] {
                let turn = work(&hub, &bot, task, "/contexto").await;
                let text = finished(&hub, turn).await;
                assert!(text.contains(note), "{text}");
                assert!(text.contains("la tarea de tu bandeja"), "{text}");
                let strict = hub.stored_reading(turn).and_then(|(_, why)| why);
                assert_eq!(strict.is_none(), clean, "{id}, {note}: {strict:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_lost_engine_session_is_replaced_and_the_others_stay() {
        let hub = quiet_hub();
        let bot = hub.test_bot("Trazo", &[CAP_DEV]);
        let repo = Repo::new();
        let tasks = started(&hub, &bot, &repo, &["Primera", "Segunda"]).await;
        let session = || {
            hub.db(|s| s.engine_session(bot.id, bot.channel_id.unwrap(), "fake"))
                .unwrap()
                .unwrap()
        };
        work(&hub, &bot, &tasks[1], "/say dos").await;
        let second = session();
        let said = work(&hub, &bot, &tasks[0], "/say uno").await;
        // Ese turno había leído una web: va en lo hablado antes.
        hub.save_reading(
            said,
            crate::hub::outflow::Read::direct(crate::hub::outflow::Source::Web),
            Some("leyó una web"),
        );
        let lost = session();
        let error = format!("/error-proveedor No conversation found with session ID: {lost}");
        let turn = hub
            .post_task_notice_after(
                &bot,
                error,
                true,
                TurnOrigin::System,
                None,
                Some(Some(tasks[0].id)),
            )
            .unwrap()
            .unwrap();
        // Se repite solo, con una sesión nueva y lo hablado antes.
        finished(&hub, turn).await;
        assert_ne!(session(), lost);
        // Y con lo hablado antes le llega lo que aquel turno había leído (#1665).
        let (read, strict) = hub.stored_reading(turn).expect("hereda lo leído");
        assert!(read.has(crate::hub::outflow::Source::Web) && strict.is_some());
        work(&hub, &bot, &tasks[1], "/say dos").await;
        assert_eq!(session(), second);
        // Si ya había hecho algo, no se repite: falla y la persona decide.
        let error = format!("/error-tras-escribir No conversation found with session ID: {second}");
        let turn = hub
            .post_task_notice_after(
                &bot,
                error,
                true,
                TurnOrigin::System,
                None,
                Some(Some(tasks[1].id)),
            )
            .unwrap()
            .unwrap();
        let (_, status) = hub.await_turn(turn, LIMIT).await.unwrap();
        assert!(matches!(status, TurnStatus::Failed { .. }), "{status:?}");
    }
}
