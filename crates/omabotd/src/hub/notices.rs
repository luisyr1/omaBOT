//! Avisos automáticos agrupados (#1649).
//!
//! Cada aviso de omaBOT a un bot es un mensaje de sistema en su canal. Los que piden algo
//! abren un turno, que gasta cuota; por eso, al ir a gastarlo:
//!
//! - **Van juntos.** El primero que consigue el cerrojo del bot se lleva todos los que esperan
//!   en su cola ([`Hub::run_notice`]), por orden de llegada. Con el bot libre no se espera a
//!   nadie: el aviso sale al momento, solo.
//! - **Sin repetidos ni superados.** Se quita el que ya no pide nada: su tarea se cerró después
//!   (un PR fusionado anula sus avisos anteriores), llegó otro más nuevo de lo mismo o la
//!   pregunta que traía ya está respondida. Si no queda ninguno, no hay turno.
//! - **Los informativos no abren turno** ([`Notice::info`]): quedan en el canal, se apuntan en
//!   `daemon_settings` y viajan con el siguiente turno de avisos del bot. Se borran de la lista
//!   cuando ese turno acaba bien.
//! - **No se mezclan** con los mensajes de la persona (van siempre delante, en su turno), ni con
//!   avisos de otra tarea fijada, ni los que necesitan una respuesta propia ([`Notice::alone`]:
//!   el resumen de un PR listo para fusionar, el recordatorio de un informe, lo que la persona
//!   acaba de decidir).
//! - **Entrega interrumpida.** Desde la admisión, los avisos quedan vinculados a un turno.
//!   Tras una caída o apagado solo «Reintentar» vuelve a entregar sus acciones.

use std::collections::HashSet;
use std::sync::Arc;

use omabot_proto::{
    Author, Bot, BotId, BotState, Channel, Message, MessageId, QuestionId, QuestionState, TaskId,
    TurnOrigin,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedMutexGuard, watch};

use super::{Hub, TurnId, TurnStatus, lock, origin, quiet};

/// Avisos que caben en un turno; los demás esperan al siguiente.
const MAX_GROUP: usize = 20;
/// Bytes de texto de un grupo (el primero va siempre entero).
const MAX_GROUP_BYTES: usize = 48 * 1024;
/// Avisos informativos que se recuerdan por bot: los más nuevos.
const MAX_PENDING: usize = 20;
/// Caracteres de cada informativo cuando viaja con otros.
const PENDING_CHARS: usize = 600;

/// ¿Abre turno el aviso?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wake {
    /// Lo que diga `OMABOT_NOTICE_TURNS`.
    Policy,
    /// Lo decide quien avisa.
    Fixed(bool),
    /// No: viaja con el siguiente turno de avisos de los bots a los que un aviso despertaría.
    Info,
}

/// Un aviso para un bot.
pub(crate) struct Notice {
    pub(super) text: String,
    wake: Wake,
    pub(super) origin: TurnOrigin,
    pub(super) parent: Option<TurnId>,
    pub(super) facts: Facts,
    pub(super) notes: Option<(Vec<omabot_proto::DiffNoteId>, i64)>,
    pub(super) reading: Option<(super::outflow::Read, Option<String>)>,
}

/// De qué va un aviso: lo que hace falta para saber si sigue pidiendo algo.
#[derive(Debug, Clone, Default)]
pub(super) struct Facts {
    pub(super) task_scope: Option<Option<TaskId>>,
    recovered: bool,
    about: Option<TaskId>,
    group_task: Option<TaskId>,
    /// Con la misma tarea, un aviso más nuevo del mismo tema deja viejo al anterior.
    topic: Option<&'static str>,
    question: Option<QuestionId>,
    pub(super) alone: bool,
    /// Las notas ya enviadas por la persona sí sobreviven al apagado, siempre a solas.
    diff_notes: bool,
    /// Trae texto de fuera (la forja, #342): el turno que lo lleve queda contaminado.
    external: bool,
}

impl Notice {
    pub(crate) fn new(text: String) -> Self {
        Self {
            text,
            wake: Wake::Policy,
            origin: TurnOrigin::System,
            parent: None,
            facts: Facts::default(),
            notes: None,
            reading: None,
        }
    }

    pub(super) fn origin(mut self, origin: TurnOrigin) -> Self {
        self.origin = origin;
        self.facts.external = origin.is_external();
        self
    }

    /// Abre turno o no, diga lo que diga `OMABOT_NOTICE_TURNS`.
    pub(super) fn wakes(mut self, wake: bool) -> Self {
        self.wake = Wake::Fixed(wake);
        self
    }

    /// Solo informa: quien lo recibe no tiene nada que hacer.
    pub(super) fn info(mut self) -> Self {
        self.wake = Wake::Info;
        self
    }

    pub(super) fn parent(mut self, parent: Option<TurnId>) -> Self {
        self.parent = parent;
        self
    }

    pub(super) fn scope(mut self, scope: Option<Option<TaskId>>) -> Self {
        self.facts.task_scope = scope;
        self
    }

    pub(super) fn reading(mut self, reading: (super::outflow::Read, Option<String>)) -> Self {
        self.reading = Some(reading);
        self
    }

    /// Tarea de la que habla: si se cierra antes de que salga, el aviso sobra.
    pub(super) fn about(mut self, task: TaskId) -> Self {
        self.facts.about = Some(task);
        self.facts.group_task = Some(task);
        self
    }

    pub(super) fn topic(mut self, topic: &'static str) -> Self {
        self.facts.topic = Some(topic);
        self
    }

    /// Pregunta que espera la respuesta de quien lo recibe.
    pub(super) fn question(mut self, question: QuestionId) -> Self {
        self.facts.question = Some(question);
        self
    }

    /// Necesita un turno para él solo.
    pub(super) fn alone(mut self) -> Self {
        self.facts.alone = true;
        self
    }

    pub(super) fn diff_notes(mut self, ids: Vec<omabot_proto::DiffNoteId>, at: i64) -> Self {
        self.notes = Some((ids, at));
        self.facts.diff_notes = true;
        self.alone()
    }
}

/// Un aviso con turno, mientras espera.
#[derive(Debug, Clone)]
pub(super) struct WaitingNotice {
    pub(super) prompt: Message,
    pub(super) origin: TurnOrigin,
    pub(super) facts: Facts,
}

/// Un aviso sin turno, guardado para el siguiente.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    id: MessageId,
    /// Turno en curso. Tras un reinicio solo se entrega con «Reintentar».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait: Option<TurnId>,
    #[serde(default)]
    diff_notes: bool,
    // Ausente: el turno elige tarea. null: se fijó expresamente sin tarea.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_scope"
    )]
    task_scope: Option<Option<TaskId>>,
    #[serde(default)]
    question: Option<QuestionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    about: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group_task: Option<TaskId>,
    /// Pedía algo y se quedó sin turno porque omaBOT se apagaba o se actualizaba.
    #[serde(default)]
    acts: bool,
    #[serde(default)]
    external: bool,
}

fn read_scope<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<TaskId>>, D::Error> {
    Option::<TaskId>::deserialize(d).map(Some)
}

impl Pending {
    fn facts(&self) -> Facts {
        Facts {
            alone: self.diff_notes,
            diff_notes: self.diff_notes,
            task_scope: self.task_scope,
            about: self.about,
            group_task: self.group_task.or(self.about),
            question: self.question,
            external: self.external,
            recovered: true,
            ..Facts::default()
        }
    }
}

/// Lo que estaba apuntado para el siguiente turno, ya leído.
#[derive(Default)]
struct Kept {
    /// Pedían algo y se quedaron sin turno.
    late: Vec<Message>,
    info: Vec<String>,
    /// Alguno trae texto de la forja.
    external: bool,
    ids: Vec<MessageId>,
}

fn pending_key(bot: BotId) -> String {
    format!("notices.pending:{bot}")
}

/// Los turnos que se han juntado en `turn` acaban como él, pase lo que pase.
struct Absorbed<'a> {
    hub: &'a Hub,
    turn: TurnId,
    ids: Vec<TurnId>,
}

impl Drop for Absorbed<'_> {
    fn drop(&mut self) {
        let status = self
            .hub
            .status_of(self.turn)
            .filter(TurnStatus::is_finished)
            .unwrap_or(TurnStatus::Cancelled);
        for id in &self.ids {
            self.hub.set_turn(*id, status.clone());
        }
    }
}

/// El texto del turno: lo informativo primero y luego lo que pide algo, en orden.
fn group_text(info: &[String], actions: &[String]) -> String {
    let mut parts = Vec::new();
    if !info.is_empty() {
        let list: Vec<String> = info
            .iter()
            .map(|t| format!("- {}", t.replace('\n', "\n  ")))
            .collect();
        parts.push(format!(
            "Para que lo sepas, sin nada que hacer:\n{}",
            list.join("\n")
        ));
    }
    if let [one] = actions {
        parts.push(one.clone());
    } else {
        let n = actions.len();
        parts.push(format!(
            "{n} avisos de omaBOT van juntos en este turno, del más antiguo al más reciente. Son \
             independientes: atiéndelos todos."
        ));
        for (i, text) in actions.iter().enumerate() {
            parts.push(format!("## Aviso {} de {n}\n\n{text}", i + 1));
        }
    }
    parts.join("\n\n")
}

impl Hub {
    fn status_of(&self, turn: TurnId) -> Option<TurnStatus> {
        lock(&self.turns)
            .get(&turn)
            .map(|t| t.status.borrow().clone())
    }

    /// ¿Abre turno `notice` para `bot`? Si no y es informativo, ¿hay que recordarlo?
    pub(super) fn notice_wake(&self, bot: &Bot, notice: &Notice) -> (bool, bool) {
        match notice.wake {
            Wake::Fixed(wake) => (wake, false),
            Wake::Policy => (self.notice_wakes(bot, false), false),
            Wake::Info => (false, self.notice_wakes(bot, false)),
        }
    }

    /// La tarea de un aviso solo sirve para darlo por superado si seguía abierta al avisar: el
    /// que anuncia el cierre no se anula a sí mismo.
    pub(super) fn open_when_posted(&self, mut facts: Facts) -> Facts {
        facts.about = facts.about.filter(|t| !self.task_closed(*t));
        facts
    }

    fn task_closed(&self, task: TaskId) -> bool {
        self.db(|s| s.get_task(task))
            .ok()
            .flatten()
            .is_some_and(|t| t.state.is_terminal())
    }

    fn pending_notices(&self, bot: BotId) -> Vec<Pending> {
        self.db(|s| s.get_setting(&pending_key(bot)))
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    fn change_pending(&self, bot: BotId, change: impl FnOnce(&mut Vec<Pending>)) -> bool {
        let key = pending_key(bot);
        // Leer y guardar con el mismo cerrojo: dos avisos a la vez no se pisan.
        let saved = self.db(|s| {
            let mut list: Vec<Pending> = s
                .get_setting(&key)?
                .map(|json| serde_json::from_str(&json))
                .transpose()?
                .unwrap_or_default();
            change(&mut list);
            // Los turnos cancelados pueden acabar en otro orden al apagar.
            list.sort_by_key(|p| p.id);
            let mut extra = list
                .iter()
                .filter(|p| !p.acts)
                .count()
                .saturating_sub(MAX_PENDING);
            list.retain(|p| {
                if p.acts || extra == 0 {
                    return true;
                }
                extra -= 1;
                false
            });
            s.put_setting(&key, &serde_json::to_string(&list)?)
        });
        if let Err(e) = saved {
            tracing::warn!(%bot, "no se pudo apuntar un aviso para el siguiente turno: {e}");
            return false;
        }
        true
    }

    /// Apunta avisos para que viajen con el siguiente turno de avisos de `bot`.
    /// `acts`: piden algo (se quedaron sin su turno); si no, solo informan.
    pub(super) fn keep_for_next_turn(
        &self,
        bot: BotId,
        notices: &[(MessageId, &Facts)],
        acts: bool,
    ) {
        self.change_pending(bot, |list| Self::add_pending(list, notices, acts));
    }

    pub(super) fn publish_reserved_notice(
        &self,
        bot: BotId,
        turn: TurnId,
        prompt: &Message,
        facts: &Facts,
        notes: &[omabot_proto::DiffNoteId],
    ) -> Result<(), String> {
        let key = pending_key(bot);
        self.db(|s| {
            let mut list: Vec<Pending> = s
                .get_setting(&key)?
                .map(|json| serde_json::from_str(&json))
                .transpose()?
                .unwrap_or_default();
            Self::add_pending(&mut list, &[(prompt.id, facts)], true);
            if let Some(p) = list.iter_mut().find(|p| p.id == prompt.id) {
                p.wait = Some(turn);
            }
            s.insert_reserved_notice(prompt, &key, &serde_json::to_string(&list)?, notes)
        })
        .map_err(|e| format!("No se pudo guardar el aviso: {e}"))
    }

    fn add_pending(list: &mut Vec<Pending>, notices: &[(MessageId, &Facts)], acts: bool) {
        for (id, facts) in notices {
            if !list.iter().any(|p| p.id == *id) {
                list.push(Pending {
                    id: *id,
                    wait: None,
                    diff_notes: facts.diff_notes,
                    task_scope: facts.task_scope,
                    question: facts.question,
                    about: facts.about,
                    group_task: facts.group_task,
                    acts,
                    external: facts.external,
                });
            }
        }
    }

    /// Con el cerrojo del bot aún cogido, también al reintentar un grupo.
    pub(super) fn finish_pending_notices(&self, bot: BotId, turn: TurnId) {
        let ids = self.take_pending(turn);
        if !ids.is_empty() {
            self.change_pending(bot, |list| list.retain(|p| !ids.contains(&p.id)));
        }
    }

    /// Todos los identificadores del lote cancelan el mismo motor. Conserva una
    /// cancelación que haya llegado entre sacar el aviso de la cola y enlazarlo.
    fn link_cancellation(&self, turn: TurnId, ids: &[TurnId]) {
        let mut turns = lock(&self.turns);
        let Some(cancel) = turns.get(&turn).map(|t| t.cancel.clone()) else {
            return;
        };
        for id in ids.iter().filter(|id| **id != turn) {
            if let Some(t) = turns.get_mut(id) {
                if *t.cancel.borrow() {
                    cancel.send_replace(true);
                }
                t.cancel = cancel.clone();
            }
        }
    }

    /// ¿Sigue pidiendo algo el aviso?
    fn still_current(&self, facts: &Facts) -> bool {
        let answered = facts.question.is_some_and(
            |q| matches!(self.question(q), Ok(Some(q)) if q.state != QuestionState::Pending),
        );
        !answered && !facts.about.is_some_and(|t| self.task_closed(t))
    }

    /// Los avisos en cola del mismo canal y la misma tarea fijada que caben con `first`.
    fn groupable(
        &self,
        bot: &Bot,
        turn: TurnId,
        first: &WaitingNotice,
    ) -> Vec<(TurnId, WaitingNotice)> {
        let scope = self.bound_turn_task(turn);
        let mut bytes = first.prompt.text.len();
        let mut group = Vec::new();
        for key in self.busy.waiting_ids(bot.id) {
            let Some(other) = self.waiting_notice(key) else {
                continue;
            };
            if other.facts.alone
                || other.facts.recovered
                || other.prompt.channel_id != first.prompt.channel_id
                || self.bound_turn_task(key) != scope
                || (!bot.is_front
                    && !bot
                        .capabilities
                        .iter()
                        .any(|c| c == omabot_proto::CAP_COORDINATION)
                    && other.facts.group_task != first.facts.group_task)
                || self.turn_stopping(key)
            {
                continue;
            }
            bytes += other.prompt.text.len();
            if group.len() + 1 >= MAX_GROUP || bytes > MAX_GROUP_BYTES {
                break;
            }
            group.push((key, other));
        }
        group
    }

    /// El turno de un aviso, ya con el cerrojo del bot: se lleva los que esperan (ver el
    /// módulo). Lo que no es un aviso agrupable sigue tal cual.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_notice(
        self: Arc<Self>,
        bot: Bot,
        channel: Channel,
        prompt: Message,
        turn: TurnId,
        cancel: watch::Receiver<bool>,
        guard: OwnedMutexGuard<()>,
    ) {
        let first = self.waiting_notice(turn);
        if *cancel.borrow() && first.is_some() {
            self.release_prompt(turn);
            self.finish_cancelled(&bot, &channel, turn, String::new(), true);
            return;
        }
        if first
            .as_ref()
            .is_some_and(|n| n.facts.recovered && n.facts.alone)
            && !self
                .pending_notices(bot.id)
                .iter()
                .any(|p| p.id == prompt.id && p.wait == Some(turn))
        {
            self.set_turn(
                turn,
                TurnStatus::Done {
                    text: String::new(),
                },
            );
            return;
        }
        let Some(first) = first.filter(|n| !n.facts.alone) else {
            let reservation = self.reserve_notice_batch(bot.id, turn, &[]);
            self.run_locked(bot, channel, prompt, turn, cancel, guard, reservation)
                .await;
            return;
        };
        let recovered = first.facts.recovered;
        let others = if recovered {
            Vec::new()
        } else {
            self.groupable(&bot, turn, &first)
        };
        #[cfg(test)]
        if let Some(id) = self.remove_before_absorb.get()
            && others.iter().any(|(key, _)| key == id)
        {
            self.remove_queued(*id).unwrap();
        }
        #[cfg(test)]
        if let Some((id, selected)) = self.cancel_before_absorb.get()
            && *id == turn
        {
            let mut signal = cancel.clone();
            selected.notify_one();
            drop(signal.wait_for(|stopped| *stopped).await.unwrap());
        }
        // Quitar comprueba la pertenencia a la cola bajo el mismo cerrojo.
        // Si se retiró después de la selección, su señal no pasa al grupo.
        let taken = {
            let registration = lock(&self.quiet.recovery);
            if self.turn_stopping(turn) {
                drop(registration);
                self.release_prompt(turn);
                self.finish_cancelled(&bot, &channel, turn, String::new(), true);
                return;
            }
            let keys: Vec<_> = others
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !self.turn_stopping(*id))
                .collect();
            self.busy.absorb(bot.id, &keys)
        };
        let pending = self.pending_notices(bot.id);
        let mut group = vec![(turn, first)];
        group.extend(others.into_iter().filter(|(id, _)| taken.contains(id)));
        if !taken.is_empty() {
            for t in lock(&self.turns)
                .iter_mut()
                .filter(|(id, _)| taken.contains(id))
            {
                t.1.merged_prompt = true;
            }
            self.emit_queue(bot.id);
        }

        let all: Vec<TurnId> = group.iter().map(|(id, _)| *id).collect();
        let count = group.len();
        // De más nuevo a más viejo: de lo repetido queda lo último.
        let (mut texts, mut topics) = (HashSet::new(), HashSet::new());
        let mut live: Vec<(TurnId, WaitingNotice)> = group
            .into_iter()
            .rev()
            .filter(|(_, n)| {
                let newest = match (n.facts.topic, n.facts.about) {
                    (Some(topic), Some(task)) => topics.insert((topic, task)),
                    _ => true,
                };
                newest
                    && texts.insert(n.prompt.text.clone())
                    && self.still_current(&n.facts)
                    && (!recovered
                        || pending
                            .iter()
                            .any(|p| p.id == n.prompt.id && p.wait == Some(turn)))
            })
            .collect();
        live.reverse();
        if live.is_empty() {
            self.change_pending(bot.id, |list| {
                list.retain(|p| p.wait.is_none_or(|id| !all.contains(&id)))
            });
            tracing::info!(bot = %bot.id, avisos = count, "avisos superados: sin turno");
            for id in all {
                self.set_turn(
                    id,
                    TurnStatus::Done {
                        text: String::new(),
                    },
                );
            }
            if lock(&self.states).get(&bot.id) == Some(&BotState::Listening) {
                self.set_state(bot.id, BotState::Idle);
            }
            return;
        }

        let mut kept = Kept::default();
        let mut bytes: usize = live.iter().map(|(_, n)| n.prompt.text.len()).sum();
        let scope = self.bound_turn_task(turn);
        // Primero las acciones, en orden. Los datos informativos solo ocupan el hueco libre.
        for p in pending
            .iter()
            .filter(|p| p.acts)
            .chain(pending.iter().filter(|p| !p.acts))
        {
            if p.wait.is_some()
                || p.diff_notes
                || p.task_scope != scope
                || live.iter().any(|(_, n)| n.prompt.id == p.id)
                || (!bot.is_front
                    && !bot
                        .capabilities
                        .iter()
                        .any(|c| c == omabot_proto::CAP_COORDINATION)
                    && p.group_task.or(p.about) != live[0].1.facts.group_task)
                || !self.still_current(&p.facts())
            {
                continue;
            }
            if live.len() + kept.ids.len() >= MAX_GROUP {
                break;
            }
            let Some(mut m) = self.db(|s| s.get_message(p.id)).ok().flatten() else {
                break;
            };
            if m.channel_id != channel.id || m.author != Author::System {
                continue;
            }
            if !p.acts {
                m.text = crate::redact::clip(m.text.trim(), PENDING_CHARS).0;
            }
            bytes += m.text.len();
            if bytes > MAX_GROUP_BYTES {
                break;
            }
            kept.external |= p.external;
            kept.ids.push(p.id);
            if p.acts {
                kept.late.push(m);
            } else {
                kept.info.push(m.text);
            }
        }
        if kept.late.is_empty() && kept.info.is_empty() && live.len() == 1 && live[0].0 == turn {
            kept.ids.push(prompt.id);
            self.link_pending(turn, kept.ids);
            self.link_cancellation(turn, &all);
            let reservation = self.reserve_notice_batch(bot.id, turn, &all);
            for id in all.iter().filter(|id| **id != turn) {
                self.restore_reading(*id, turn);
            }
            let _others = Absorbed {
                hub: &self,
                turn,
                ids: all.into_iter().filter(|id| *id != turn).collect(),
            };
            self.clone()
                .run_locked(bot, channel, prompt, turn, cancel, guard, reservation)
                .await;
        } else {
            self.run_group_of_notices(bot, channel, live, kept, all, turn, guard)
                .await;
        }
    }

    /// Un turno nuevo para `live` e `info`. Su id es posterior al de todos los avisos, así la
    /// respuesta queda detrás en el historial; los turnos juntados acaban igual que él.
    #[allow(clippy::too_many_arguments)]
    async fn run_group_of_notices(
        self: Arc<Self>,
        bot: Bot,
        channel: Channel,
        live: Vec<(TurnId, WaitingNotice)>,
        Kept {
            late,
            info,
            external,
            ids,
        }: Kept,
        all: Vec<TurnId>,
        first: TurnId,
        guard: OwnedMutexGuard<()>,
    ) {
        let Some((_, last)) = live.last().cloned() else {
            return;
        };
        let turn = self.new_turn(bot.id);
        if let Some(scope) = self.bound_turn_task(first) {
            self.bind_turn_task(turn, scope);
        }
        self.mark_published_notice(turn);
        let _quiet = quiet::QuietGuard { hub: &self, turn };
        // Si alguno viene de fuera, todo el turno se trata como de fuera (#342): nunca al revés.
        let origin = live
            .iter()
            .map(|(_, n)| n.origin)
            .find(|o| o.is_external())
            .or(external.then_some(TurnOrigin::Event));
        self.begin_origin(turn, origin.unwrap_or(last.origin));
        self.set_turn_channel(turn, channel.id);
        for old in &all {
            self.restore_reading(*old, turn);
        }
        for id in &ids {
            self.restore_reading(*id, turn);
        }
        let mut ids = ids;
        ids.extend(live.iter().map(|(_, n)| n.prompt.id));
        self.link_pending(turn, ids);
        self.link_cancellation(turn, &all);
        let _origin = origin::OriginGuard { hub: &self, turn };
        let reservation = self.reserve_notice_batch(bot.id, turn, &all);
        #[cfg(test)]
        if let Some(formed) = self.pause_after_grouping.get() {
            formed.notify_one();
            std::future::pending::<()>().await;
        }
        for id in &all {
            self.set_turn(*id, TurnStatus::Running);
        }
        let _absorbed = Absorbed {
            hub: &self,
            turn,
            ids: all,
        };
        let mut messages: Vec<Message> = late
            .into_iter()
            .chain(live.into_iter().map(|(_, n)| n.prompt))
            .collect();
        if last.facts.recovered {
            messages.rotate_right(1);
        }
        tracing::info!(bot = %bot.id, %turn, avisos = messages.len(), informativos = info.len(),
            "avisos juntos en un turno");
        let texts: Vec<String> = messages.iter().map(|m| m.text.clone()).collect();
        let prompt = Message {
            text: group_text(&info, &texts),
            replies_to: Some(messages.iter().map(|m| m.id).collect()),
            ..last.prompt
        };
        let Some(cancel) = self.cancel_signal(turn) else {
            return;
        };
        self.clone()
            .run_locked(bot, channel, prompt, turn, cancel, guard, reservation)
            .await;
    }

    pub(super) fn notice_discarded(&self, turn: TurnId) -> bool {
        let turns = lock(&self.turns);
        turns.get(&turn).is_some_and(|entry| {
            turns.values().any(|t| {
                (t.discard_notices
                    || matches!(
                        t.stop,
                        Some(
                            super::stop::StopCause::Person | super::stop::StopCause::Cascade { .. }
                        )
                    ))
                    && t.cancel.same_channel(&entry.cancel)
            })
        })
    }

    /// Reservar antes del primer intento. Ni la cola ni la cuota pueden repetir el lote.
    fn reserve_notice_batch(
        &self,
        bot: BotId,
        turn: TurnId,
        originals: &[TurnId],
    ) -> Result<bool, super::TurnEnd> {
        if !self.is_published_notice(turn) {
            return Ok(false);
        }
        let _registration = lock(&self.quiet.recovery);
        if self.notice_discarded(turn) {
            return Err(super::TurnEnd::Cancelled(String::new()));
        }
        let mut ids = self.take_pending(turn);
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(false);
        }
        let scope = self.bound_turn_task(turn);
        let mut parked = false;
        let saved = self.change_pending(bot, |list| {
            // Transferir los avisos vigentes y retirar los superados en la
            // misma escritura, antes de anunciar el grupo en ejecución.
            list.retain(|p| {
                ids.contains(&p.id) || p.wait.is_none_or(|id| !originals.contains(&id))
            });
            for p in list.iter_mut().filter(|p| p.acts && ids.contains(&p.id)) {
                p.wait = Some(turn);
                p.task_scope = scope.or(p.task_scope);
                parked = true;
            }
        });
        self.link_pending(turn, ids);
        if !saved {
            return Err(super::TurnEnd::Failed(
                "No se pudo reservar el lote de avisos.".into(),
            ));
        }
        Ok(parked)
    }

    pub(super) fn sleeping_notice_ids(&self, bot: BotId, turn: TurnId) -> Vec<MessageId> {
        self.pending_notices(bot)
            .into_iter()
            .filter(|p| p.wait == Some(turn) && p.acts && self.still_current(&p.facts()))
            .map(|p| p.id)
            .collect()
    }

    /// La respuesta, el fallo y esta tarjeta comparten el id del turno. Así otro
    /// reinicio no crea una segunda tarjeta. La reserva sigue fuera de la cola
    /// hasta que la persona reintente con éxito o descarte la acción.
    pub(super) fn report_interrupted_notices(&self) {
        for bot in self.db(|s| s.list_bots()).unwrap_or_default() {
            let pending = self.pending_notices(bot.id);
            let turns: HashSet<_> = pending.iter().filter_map(|p| p.wait).collect();
            for turn in turns {
                // La caída puede separar la escritura de la cancelación y la
                // retirada del lote. Consultar el turno incluso fuera del plazo de cuota.
                let Ok(trace) = self.db(|s| s.timeline_of_turn(turn)) else {
                    tracing::warn!(%turn, "no se pudo comprobar el descarte de los avisos");
                    continue;
                };
                if trace.iter().any(|entry| {
                    matches!(&entry.item,
                        omabot_proto::TimelineItem::Tool { tool, result: Some(result), .. }
                        if tool == super::USAGE_LIMIT_TOOL && result == super::USAGE_WAIT_DISCARDED
                    )
                }) {
                    self.change_pending(bot.id, |list| list.retain(|p| p.wait != Some(turn)));
                    continue;
                }
                if !matches!(self.db(|s| s.get_message(turn)), Ok(None)) {
                    continue;
                }
                let ids = self.sleeping_notice_ids(bot.id, turn);
                let Some(&last) = ids.last() else {
                    continue;
                };
                let Some(prompt) =
                    self.db(|s| s.get_message(last)).ok().flatten().filter(|m| {
                        m.author == Author::System && Some(m.channel_id) == bot.channel_id
                    })
                else {
                    tracing::warn!(%turn, "no se pudo identificar el canal del lote interrumpido");
                    continue;
                };
                let task = pending
                    .iter()
                    .find(|p| p.id == last)
                    .and_then(|p| p.task_scope)
                    .or_else(|| {
                        trace.iter().find_map(|e| match &e.item {
                            omabot_proto::TimelineItem::Message { message_id, .. }
                                if ids.contains(message_id) =>
                            {
                                Some(e.task_id)
                            }
                            _ => None,
                        })
                    })
                    .flatten();
                let notice = Message {
                    id: turn,
                    channel_id: prompt.channel_id,
                    author: Author::System,
                    text: format!(
                        "El turno de {} terminó sin respuesta: se ha interrumpido el lote sin confirmar la entrega. Revisa el historial antes de reintentar.",
                        bot.name
                    ),
                    client_id: None,
                    engine: None,
                    model: None,
                    notice_for: None,
                    recipient_bot_id: None,
                    in_reply_to: Some(last),
                    replies_to: Some(ids),
                    created_at_ms: omabot_proto::now_ms(),
                    attachments: vec![],
                };
                // Sin procedencia completa, retry_turn aplica el origen restrictivo.
                if let Err(e) = self.db(|s| s.insert_turn_notice(&notice, bot.id, task)) {
                    tracing::warn!(%turn, "no se pudo señalar el lote interrumpido: {e}");
                }
            }
        }
    }

    /// Con el cerrojo de recuperación tomado, antes de confirmar la retirada.
    /// Mantener también el enlace en memoria para el cierre normal del turno.
    pub(super) fn discard_queued_notices(
        &self,
        bot: BotId,
        turns: &[TurnId],
    ) -> Result<(), super::Failure> {
        let ids = self.pending_ids(turns);
        if !ids.is_empty()
            && !self.change_pending(bot, |list| {
                list.retain(|p| !p.acts || !ids.contains(&p.id));
            })
        {
            return Err((
                omabot_proto::ErrorCode::Internal,
                "No se pudo guardar la retirada de los avisos.".into(),
            ));
        }
        Ok(())
    }

    /// Antes de publicar Cancelled, tanto en cola como con el motor en marcha.
    pub(super) fn settle_cancelled_notices(&self, bot: BotId, turn: TurnId) {
        if !self.is_published_notice(turn) {
            return;
        }
        let _registration = lock(&self.quiet.recovery);
        if self.notice_discarded(turn) {
            let ids = self.take_pending(turn);
            if !ids.is_empty() {
                self.change_pending(bot, |list| list.retain(|p| !p.acts || !ids.contains(&p.id)));
            }
        }
    }

    pub(super) fn stop_notice_recovery(&self) -> std::sync::MutexGuard<'_, u64> {
        let mut generation = lock(&self.quiet.recovery);
        *generation = generation.wrapping_add(1);
        for bot in self.db(|s| s.list_bots()).unwrap_or_default() {
            if self.pending_notices(bot.id).iter().any(|p| p.acts) {
                // Las notas del diff son de la persona, igual que su cola de mensajes.
                self.change_pending(bot.id, |list| list.retain(|p| !p.acts || p.diff_notes));
            }
        }
        generation
    }

    /// Un turno por tanda y ámbito. Se reutiliza el primer mensaje, sin inventar
    /// otro aviso ni ocupar una plaza del lote con un recordatorio de arranque.
    pub(super) fn resume_kept_notices(self: &Arc<Self>) {
        let generation = *lock(&self.quiet.recovery);
        for bot in self.db(|s| s.list_bots()).unwrap_or_default() {
            if self
                .pending_notices(bot.id)
                .iter()
                .any(|p| p.acts && p.wait.is_none())
            {
                tokio::spawn(self.clone().resume_bot_notices(bot, generation));
            }
        }
    }

    async fn resume_bot_notices(self: Arc<Self>, bot: Bot, generation: u64) {
        let Some(channel) = bot
            .channel_id
            .and_then(|id| self.db(|s| s.find_channel(&id.to_string())).ok().flatten())
            .filter(|c| !c.archived)
        else {
            return;
        };
        let mut blocked = HashSet::new();
        loop {
            if *lock(&self.quiet.recovery) != generation {
                return;
            }
            let pending = self.pending_notices(bot.id);
            let stale: HashSet<_> = pending
                .iter()
                .filter(|p| p.wait.is_none() && !self.still_current(&p.facts()))
                .map(|p| p.id)
                .collect();
            if !stale.is_empty() {
                self.change_pending(bot.id, |list| list.retain(|p| !stale.contains(&p.id)));
            }
            let Some(first) = pending.iter().find(|p| {
                p.acts
                    && p.wait.is_none()
                    && !stale.contains(&p.id)
                    && !blocked.contains(&p.task_scope)
            }) else {
                return;
            };
            let Ok(_admission) = self.update.admit() else {
                return;
            };
            if self.is_draining() {
                return;
            }
            let Some(prompt) = self
                .db(|s| s.get_message(first.id))
                .ok()
                .flatten()
                .filter(|m| m.author == Author::System && m.channel_id == channel.id)
            else {
                blocked.insert(first.task_scope);
                continue;
            };
            let reply_id = {
                let current = lock(&self.quiet.recovery);
                if *current != generation {
                    return;
                }
                // También el primer turno de una acción aplazada puede caer en cola.
                let turn = omabot_store::new_id();
                let mut claimed = false;
                if !self.change_pending(bot.id, |list| {
                    if let Some(p) = list
                        .iter_mut()
                        .find(|p| p.id == first.id && p.wait.is_none())
                    {
                        p.wait = Some(turn);
                        claimed = true;
                    }
                }) {
                    return;
                }
                if !claimed {
                    continue;
                }
                self.new_turn_with_id(bot.id, turn, None)
            };
            if let Some(task) = first.task_scope {
                self.bind_turn_task(reply_id, task);
            }
            self.restore_reading(first.id, reply_id);
            let origin = if first.external {
                TurnOrigin::Event
            } else {
                TurnOrigin::System
            };
            self.mark_waiting_notice(
                reply_id,
                WaitingNotice {
                    prompt: prompt.clone(),
                    origin,
                    facts: first.facts(),
                },
            );
            // También se puede cancelar antes de conseguir el cerrojo del bot.
            self.link_pending(reply_id, vec![first.id]);
            self.clone()
                .run_turn(Box::new(super::TurnJob {
                    bot: bot.clone(),
                    channel: channel.clone(),
                    prompt,
                    reply_id,
                    origin,
                }))
                .await;
            // Un fallo o un error de escritura no debe provocar un bucle de reintentos.
            if self
                .pending_notices(bot.id)
                .iter()
                .any(|p| p.id == first.id)
            {
                blocked.insert(first.task_scope);
            }
        }
    }

    /// Simula las acciones aplazadas por versiones anteriores, sin id de turno.
    #[cfg(test)]
    pub(super) fn seed_legacy_notice(self: &Arc<Self>, bot: &Bot, n: Notice) {
        let facts = n.facts.clone();
        let (wake, remember) = self.notice_wake(bot, &n);
        self.post_admitted_notice(bot, n.wakes(false), None)
            .unwrap();
        let msg = self
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 1))
            .unwrap()
            .pop()
            .unwrap();
        if wake || remember {
            self.keep_for_next_turn(bot.id, &[(msg.id, &facts)], wake);
        }
    }

    /// Solo se puede reintentar el grupo completo, en su orden original.
    pub(super) fn retry_prompt(
        &self,
        mut prompt: Message,
        group: Option<&[MessageId]>,
    ) -> Result<Message, super::Failure> {
        let Some(ids) = group.filter(|ids| ids.len() > 1) else {
            return Ok(prompt);
        };
        let mut seen = HashSet::new();
        let mut texts = Vec::new();
        if !ids.contains(&prompt.id) {
            return Err(super::bad("el aviso no pertenece al grupo"));
        }
        for id in ids {
            let m = self
                .dbx(|s| s.get_message(*id))?
                .ok_or_else(|| super::not_found("falta un aviso del grupo"))?;
            if !seen.insert(*id) || m.author != Author::System || m.channel_id != prompt.channel_id
            {
                return Err(super::bad("grupo de avisos incoherente"));
            }
            texts.push(m.text);
        }
        prompt.text = group_text(&[], &texts);
        prompt.replies_to = Some(ids.to_vec());
        Ok(prompt)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use omabot_proto::{Reply, Request, SendMode, Task, TaskState};

    use super::*;

    fn task(hub: &Hub, title: &str) -> Task {
        hub.create_task(
            serde_json::from_value(serde_json::json!({
                "id": TaskId::nil(), "title": title, "state": "pending",
                "created_at_ms": 1, "updated_at_ms": 1
            }))
            .unwrap(),
        )
        .unwrap()
    }

    fn close(hub: &Hub, task: TaskId) {
        hub.update_task(task, |t| t.state = TaskState::Cancelled)
            .unwrap();
    }

    /// Tiene ocupado al bot hasta que se suelta.
    async fn busy(hub: &Hub, bot: &Bot) -> OwnedMutexGuard<()> {
        let turn_lock = lock(&hub.bot_turns).entry(bot.id).or_default().clone();
        turn_lock.lock_owned().await
    }

    async fn queued(hub: &Hub, bot: &Bot, n: usize) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while hub.queue_of(bot.id).len() != n {
            assert!(
                std::time::Instant::now() < deadline,
                "la cola no llega a {n}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn end(hub: &Hub, turn: TurnId) -> TurnStatus {
        hub.await_turn(turn, Duration::from_secs(10))
            .await
            .unwrap()
            .1
    }

    fn text_of(status: TurnStatus) -> String {
        match status {
            TurnStatus::Done { text } => text,
            other => panic!("esperaba Done: {other:?}"),
        }
    }

    fn replies(hub: &Hub, bot: &Bot) -> Vec<Message> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::Bot { bot_id: bot.id })
            .collect()
    }

    fn notice(text: &str) -> Notice {
        Notice::new(text.into()).wakes(true)
    }

    #[tokio::test]
    async fn grouped_turn_keeps_every_absorbed_reading() {
        use super::super::outflow::{Read, Source};
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        let a = hub
            .post(
                &bot,
                notice("primero").reading((Read::direct(Source::Web), None)),
            )
            .unwrap()
            .unwrap();
        let b = hub
            .post(
                &bot,
                notice("segundo").reading((Read::direct(Source::Private), None)),
            )
            .unwrap()
            .unwrap();
        queued(&hub, &bot, 2).await;
        drop(guard);
        end(&hub, a).await;
        end(&hub, b).await;
        let reply = &replies(&hub, &bot)[0];
        let (read, _) = hub.stored_reading(reply.id).unwrap();
        assert!(read.has(Source::Web) && read.has(Source::Private));
    }

    #[tokio::test]
    async fn notice_without_turn_stores_its_reading_on_message() {
        use super::super::outflow::{Read, Source};
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        assert!(
            hub.post(
                &bot,
                Notice::new("informativo".into())
                    .info()
                    .reading((Read::direct(Source::Web), None))
            )
            .unwrap()
            .is_none()
        );
        let message = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 20))
            .unwrap()
            .into_iter()
            .find(|m| m.text == "informativo")
            .unwrap();
        assert!(hub.stored_reading(message.id).unwrap().0.has(Source::Web));
    }

    #[tokio::test]
    async fn cancelling_first_before_absorb_preserves_both_followers() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        let a = hub.post(&bot, notice("acción A")).unwrap().unwrap();
        let b = hub.post(&bot, notice("acción B")).unwrap().unwrap();
        let c = hub.post(&bot, notice("acción C")).unwrap().unwrap();
        queued(&hub, &bot, 3).await;
        let (_, selected) = hub
            .cancel_before_absorb
            .get_or_init(|| (a, tokio::sync::Notify::new()));
        drop(guard);
        tokio::time::timeout(Duration::from_secs(5), selected.notified())
            .await
            .unwrap();
        assert_eq!(hub.cancel_turns(None, Some(a)).await.unwrap(), [a]);
        assert_eq!(end(&hub, a).await, TurnStatus::Cancelled);
        let text = text_of(end(&hub, b).await);
        assert_eq!(text_of(end(&hub, c).await), text);
        assert!(!text.contains("acción A"));
        assert_eq!(text.matches("acción B").count(), 1);
        assert_eq!(text.matches("acción C").count(), 1);
        assert_eq!(replies(&hub, &bot).len(), 1);
        assert!(hub.pending_notices(bot.id).is_empty());
    }

    #[tokio::test]
    async fn removing_selected_notice_does_not_cancel_its_neighbors() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        let a = hub.post(&bot, notice("acción A")).unwrap().unwrap();
        let b = hub.post(&bot, notice("acción B")).unwrap().unwrap();
        let c = hub.post(&bot, notice("acción C")).unwrap().unwrap();
        queued(&hub, &bot, 3).await;
        hub.remove_before_absorb.set(b).unwrap();
        drop(guard);
        let text = text_of(end(&hub, a).await);
        assert_eq!(end(&hub, b).await, TurnStatus::Cancelled);
        assert_eq!(text_of(end(&hub, c).await), text);
        assert_eq!(text.matches("acción A").count(), 1);
        assert!(!text.contains("acción B"));
        assert_eq!(text.matches("acción C").count(), 1);
        assert_eq!(replies(&hub, &bot).len(), 1);
    }

    #[tokio::test]
    async fn accepted_interrupt_keeps_its_receipt_when_discard_fails() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        hub.post(&bot, notice("anterior\n[fake] /silencio 60"))
            .unwrap();
        running(&hub, &bot).await;
        hub.db(|s| s.put_setting(&pending_key(bot.id), "ilegible"))
            .unwrap();
        let request = || Request::SendMessage {
            channel: bot.channel_id.unwrap().to_string(),
            text: "mensaje urgente".into(),
            attachments: vec![],
            mode: SendMode::Interrupt,
            in_reply_to: None,
            client_id: Some("urgente-123".into()),
            effort: None,
        };
        let (
            Reply::MessageAccepted {
                message_id,
                reply_id,
                note,
                ..
            },
            _,
        ) = hub.handle(request()).await
        else {
            panic!("falta el acuse")
        };
        assert!(note.unwrap().contains("No se pudo confirmar"));
        let (
            Reply::MessageAccepted {
                message_id: repeated,
                reply_id: retry,
                ..
            },
            super::super::After::Nothing,
        ) = hub.handle(request()).await
        else {
            panic!("acuse duplicado")
        };
        assert_eq!((message_id, reply_id), (repeated, retry));
        assert_eq!(
            text_of(end(&hub, reply_id).await)
                .matches("mensaje urgente")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn grouped_turn_sets_its_reply_channel() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        let first = hub.post(&bot, notice("primero")).unwrap().unwrap();
        let last = hub
            .post(&bot, notice("segundo\n[fake] /silencio 60"))
            .unwrap()
            .unwrap();
        queued(&hub, &bot, 2).await;
        drop(guard);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let info = hub.turn_info(bot.id);
            if info.origin.is_some() {
                assert_eq!(info.channel, bot.channel_id);
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let running = hub.current_turn(bot.id).unwrap();
        assert_ne!(running, first);
        assert_ne!(running, last);
        assert_eq!(hub.cancel_turns(None, Some(last)).await.unwrap(), [last]);
        for id in [running, first, last] {
            assert_eq!(end(&hub, id).await, TurnStatus::Cancelled);
        }
    }

    #[tokio::test]
    async fn notice_keeps_own_task_scope() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let task = task(&hub, "Propia");
        hub.update_task(task.id, |t| t.assigned_bot_id = Some(bot.id))
            .unwrap();
        let guard = busy(&hub, &bot).await;
        let scope = hub.notice_scope(bot.id, task.id);
        assert_eq!(scope, Some(Some(task.id)));
        let turn = hub
            .post(&bot, notice("tarea propia").scope(scope))
            .unwrap()
            .unwrap();
        assert_eq!(hub.bound_turn_task(turn), scope);
        drop(guard);
        end(&hub, turn).await;
    }

    #[tokio::test]
    async fn only_coordinator_can_group_notices_about_distinct_tasks() {
        for coordinator in [false, true] {
            let hub = Hub::for_tests();
            let bot = if coordinator {
                hub.test_front()
            } else {
                hub.test_bot("Pixel", &[])
            };
            let first = task(&hub, "Una");
            let second = task(&hub, "Otra");
            let guard = busy(&hub, &bot).await;
            let a = hub
                .post(&bot, notice("aviso uno").about(first.id))
                .unwrap()
                .unwrap();
            let b = hub
                .post(&bot, notice("aviso dos").about(second.id))
                .unwrap()
                .unwrap();
            queued(&hub, &bot, 2).await;
            drop(guard);
            let a = text_of(end(&hub, a).await);
            let b = text_of(end(&hub, b).await);
            assert_eq!(a == b, coordinator);
            assert_eq!(replies(&hub, &bot).len(), if coordinator { 1 } else { 2 });
        }
    }

    /// Los que esperan van en un turno, en orden, sin repetidos ni superados.
    #[tokio::test]
    async fn waiting_notices_share_one_turn_in_order() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (open, closed) = (task(&hub, "Abierta"), task(&hub, "Cerrada"));
        let guard = busy(&hub, &bot).await;
        let mut turns = Vec::new();
        for n in [
            notice("primero"),
            notice("vieja revisión").about(open.id).topic("t"),
            notice("superado").about(closed.id),
            notice("repetido"),
            notice("nueva revisión").about(open.id).topic("t"),
            notice("repetido"),
        ] {
            turns.push(hub.post(&bot, n).unwrap().unwrap());
        }
        queued(&hub, &bot, 6).await;
        close(&hub, closed.id);
        // El que anuncia el cierre se escribe ya cerrada: no se anula a sí mismo.
        turns.push(
            hub.post(&bot, notice("cierre").about(closed.id))
                .unwrap()
                .unwrap(),
        );
        queued(&hub, &bot, 7).await;
        drop(guard);
        let mut texts = Vec::new();
        for t in turns {
            texts.push(text_of(end(&hub, t).await));
        }
        assert!(texts.windows(2).all(|w| w[0] == w[1]), "{texts:?}");
        let text = &texts[0];
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("falta {s}: {text}"));
        assert!(
            at("4 avisos") < at("primero")
                && at("primero") < at("nueva revisión")
                && at("nueva revisión") < at("repetido")
                && at("repetido") < at("cierre"),
            "{text}"
        );
        assert_eq!(text.matches("repetido").count(), 1, "{text}");
        assert!(!text.contains("vieja revisión") && !text.contains("superado"));
        // Una sola respuesta, detrás de todos y enlazada a los que atiende.
        let replies = replies(&hub, &bot);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].replies_to.as_ref().map(Vec::len), Some(4));
        assert!(!hub.bot_busy(bot.id));
    }

    #[tokio::test]
    async fn a_free_bot_gets_its_notice_at_once_and_alone() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let turn = hub.post(&bot, notice("solo")).unwrap().unwrap();
        let text = text_of(end(&hub, turn).await);
        assert!(text.contains("solo") && !text.contains("avisos"), "{text}");
        assert_eq!(replies(&hub, &bot)[0].id, turn);
    }

    #[tokio::test]
    async fn nothing_left_to_do_spends_no_turn() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let t = task(&hub, "Cerrada");
        let guard = busy(&hub, &bot).await;
        let turn = hub
            .post(&bot, notice("viejo").about(t.id))
            .unwrap()
            .unwrap();
        queued(&hub, &bot, 1).await;
        close(&hub, t.id);
        drop(guard);
        assert_eq!(text_of(end(&hub, turn).await), "");
        assert!(replies(&hub, &bot).is_empty());
        assert!(!hub.bot_busy(bot.id));
        assert_eq!(lock(&hub.states).get(&bot.id), Some(&BotState::Idle));
    }

    /// Un informativo no abre turno; viaja con el siguiente aviso, una sola vez.
    #[tokio::test]
    async fn informative_notices_travel_with_the_next_turn() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let info = || Notice::new("dato suelto".into()).info();
        assert_eq!(hub.post(&bot, info()).unwrap(), None);
        // El turno de la persona no lo lleva.
        let (Reply::MessageAccepted { reply_id, .. }, after) = send(&hub, &bot, "hola").await
        else {
            panic!("send_message")
        };
        if let super::super::After::RunTurn(job) = after {
            hub.clone().run_turn(job).await;
        }
        assert!(!text_of(end(&hub, reply_id).await).contains("dato suelto"));
        // Si el turno que lo lleva falla, sigue apuntado.
        let failed = hub.post(&bot, notice("[fake] /fail ya")).unwrap().unwrap();
        assert!(matches!(end(&hub, failed).await, TurnStatus::Failed { .. }));
        let first = hub.post(&bot, notice("haz algo")).unwrap().unwrap();
        let text = text_of(end(&hub, first).await);
        assert!(
            text.contains("sin nada que hacer") && text.contains("dato suelto"),
            "{text}"
        );
        // Se borra al acabar el turno, que suelta al bot después.
        drop(busy(&hub, &bot).await);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while hub.pending_notices(bot.id).iter().any(|p| !p.acts) {
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let second = hub.post(&bot, notice("otra cosa")).unwrap().unwrap();
        assert!(!text_of(end(&hub, second).await).contains("dato suelto"));
    }

    async fn send(hub: &Arc<Hub>, bot: &Bot, text: &str) -> (Reply, super::super::After) {
        send_with_mode(hub, bot, text, SendMode::Queue).await
    }

    async fn send_with_mode(
        hub: &Arc<Hub>,
        bot: &Bot,
        text: &str,
        mode: SendMode,
    ) -> (Reply, super::super::After) {
        hub.handle(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: bot.channel_id.unwrap().to_string(),
            text: text.into(),
            attachments: vec![],
            mode,
            effort: None,
        })
        .await
    }

    /// Lo de la persona va delante y aparte; lo que quita de la cola no se cuela en el grupo;
    /// lo que necesita su propia respuesta va solo.
    #[tokio::test]
    async fn the_person_goes_first_and_removed_or_lone_notices_stay_out() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        let a = hub.post(&bot, notice("aviso a")).unwrap().unwrap();
        let gone = hub.post(&bot, notice("quitado")).unwrap().unwrap();
        let lone = hub.post(&bot, notice("resumen").alone()).unwrap().unwrap();
        let b = hub.post(&bot, notice("aviso b")).unwrap().unwrap();
        queued(&hub, &bot, 4).await;
        let (Reply::MessageAccepted { reply_id: mine, .. }, _) = send(&hub, &bot, "lo mío").await
        else {
            panic!("send_message")
        };
        hub.remove_queued(gone).unwrap();
        queued(&hub, &bot, 4).await;
        drop(guard);
        let mine_text = text_of(end(&hub, mine).await);
        assert!(mine_text.contains("lo mío") && !mine_text.contains("aviso"));
        let group = text_of(end(&hub, a).await);
        assert!(
            group.contains("aviso a") && group.contains("aviso b"),
            "{group}"
        );
        assert!(!group.contains("quitado") && !group.contains("resumen"));
        assert_eq!(text_of(end(&hub, b).await), group);
        assert_eq!(end(&hub, gone).await, TurnStatus::Cancelled);
        assert!(text_of(end(&hub, lone).await).contains("resumen"));
        let replies = replies(&hub, &bot);
        assert_eq!(replies.len(), 3);
        let at = |what: &str| {
            let m = replies.iter().find(|m| m.text.contains(what)).unwrap();
            m.created_at_ms
        };
        assert!(at("lo mío") <= at("aviso a") && at("aviso a") <= at("resumen"));
    }

    /// Un aviso con texto de la forja contamina el grupo entero, nunca al revés.
    #[tokio::test]
    async fn a_group_keeps_the_strictest_origin() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        hub.post(&bot, notice("de fuera").origin(TurnOrigin::Event))
            .unwrap();
        let last = hub.post(&bot, notice("de casa")).unwrap().unwrap();
        queued(&hub, &bot, 2).await;
        drop(guard);
        end(&hub, last).await;
        let origins = |turn| -> Vec<TurnOrigin> {
            hub.db(|s| s.timeline_of_turn(turn))
                .unwrap()
                .into_iter()
                .filter_map(|e| match e.item {
                    omabot_proto::TimelineItem::Message { origin, .. } => origin,
                    _ => None,
                })
                .collect()
        };
        assert_eq!(origins(replies(&hub, &bot)[0].id), [TurnOrigin::Event]);
        // Tampoco se limpia por viajar como informativo.
        let info = Notice::new("PR ficticio".into()).origin(TurnOrigin::Event);
        hub.post(&bot, info.info()).unwrap();
        let next = hub.post(&bot, notice("sigue")).unwrap().unwrap();
        end(&hub, next).await;
        assert_eq!(origins(replies(&hub, &bot)[1].id), [TurnOrigin::Event]);
    }

    /// Si el turno del grupo falla, «Reintentar» los lleva todos otra vez.
    #[tokio::test]
    async fn retrying_a_failed_group_takes_every_notice() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        hub.post(&bot, notice("uno\n[fake] /salida")).unwrap();
        let last = hub
            .post(&bot, notice("dos\n[fake] /salida"))
            .unwrap()
            .unwrap();
        queued(&hub, &bot, 2).await;
        drop(guard);
        assert!(matches!(end(&hub, last).await, TurnStatus::Failed { .. }));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let failure = loop {
            let found = hub
                .db(|s| s.recent_messages(bot.channel_id.unwrap(), 50))
                .unwrap()
                .into_iter()
                .find(|m| m.text.contains("terminó sin respuesta"));
            if let Some(m) = found {
                break m;
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let (_, after) = hub.retry_turn(failure.id).unwrap();
        let super::super::After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        assert!(
            job.prompt.text.contains("uno") && job.prompt.text.contains("dos"),
            "{}",
            job.prompt.text
        );
    }

    fn defer(hub: &Arc<Hub>, bot: &Bot, n: Notice) {
        hub.seed_legacy_notice(bot, n);
    }

    async fn restart_and_drain(hub: &Arc<Hub>, bot: &Bot) {
        hub.resume_kept_notices();
        tokio::time::timeout(Duration::from_secs(10), async {
            while hub.pending_notices(bot.id).iter().any(|p| p.acts) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("quedaron acciones sin atender al reiniciar");
    }

    #[tokio::test]
    async fn recovery_respects_fixed_and_explicitly_empty_scopes() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let a = task(&hub, "Una").id;
        let b = task(&hub, "Otra").id;
        for id in [a, b] {
            hub.update_task(id, |t| t.assigned_bot_id = Some(bot.id))
                .unwrap();
        }
        defer(&hub, &bot, notice("solo A").scope(Some(Some(a))));
        defer(&hub, &bot, notice("sin carpeta").scope(Some(None)));
        let turn = hub
            .post(&bot, notice("solo B").scope(Some(Some(b))))
            .unwrap()
            .unwrap();
        let text = text_of(end(&hub, turn).await);
        assert!(!text.contains("solo A") && !text.contains("sin carpeta"));
        assert_eq!(hub.pending_notices(bot.id).len(), 2);
        let turn = hub
            .post(&bot, notice("ámbito automático"))
            .unwrap()
            .unwrap();
        let text = text_of(end(&hub, turn).await);
        assert!(!text.contains("solo A") && !text.contains("sin carpeta"));
        restart_and_drain(&hub, &bot).await;
        assert!(hub.pending_notices(bot.id).is_empty());
        assert_eq!(replies(&hub, &bot).len(), 4);
    }

    #[tokio::test]
    async fn recovery_batches_all_actions_before_information() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        for i in 0..=MAX_GROUP {
            defer(&hub, &bot, notice(&format!("acción {i}")));
        }
        for i in 0..=MAX_PENDING {
            defer(&hub, &bot, notice(&format!("dato {i}")).info());
        }
        let pending = hub.pending_notices(bot.id);
        assert_eq!(pending.len(), MAX_GROUP + 1 + MAX_PENDING);
        let actions: Vec<_> = pending.iter().filter(|p| p.acts).map(|p| p.id).collect();
        restart_and_drain(&hub, &bot).await;
        let sent = replies(&hub, &bot);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].replies_to.as_deref(), Some(&actions[..MAX_GROUP]));
        assert_eq!(sent[1].replies_to.as_deref(), Some(&actions[MAX_GROUP..]));
        assert!(hub.pending_notices(bot.id).iter().all(|p| !p.acts));
    }

    #[tokio::test]
    async fn recovered_actions_obey_the_byte_budget() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        for c in ["a", "b"] {
            defer(&hub, &bot, notice(&c.repeat(MAX_GROUP_BYTES / 2 + 1)));
        }
        restart_and_drain(&hub, &bot).await;
        assert_eq!(replies(&hub, &bot).len(), 2);
        assert!(hub.pending_notices(bot.id).is_empty());
    }

    #[tokio::test]
    async fn restart_skips_answered_questions_and_wakes_the_worker() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let (question, _) = hub
            .ask_human(
                &bot,
                "¿Sigo?".into(),
                vec!["Sí".into(), "No".into()],
                omabot_proto::Urgency::Normal,
                Duration::ZERO,
                Default::default(),
            )
            .await
            .unwrap();
        defer(
            &hub,
            &bot,
            notice("pregunta caducada").question(question.id),
        );
        hub.answer_question(question.id, "Sí".into(), None).unwrap();
        defer(&hub, &bot, notice("encargo válido"));
        restart_and_drain(&hub, &bot).await;
        let sent = replies(&hub, &bot);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].text.contains("encargo válido"));
        assert!(!sent[0].text.contains("pregunta caducada"));
    }

    #[tokio::test]
    async fn retry_rejects_an_incomplete_system_group() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        defer(&hub, &bot, notice("último aviso"));
        let id = hub.pending_notices(bot.id)[0].id;
        let mut prompt = hub.db(|s| s.get_message(id)).unwrap().unwrap();
        let channel = hub
            .db(|s| s.find_channel(&prompt.channel_id.to_string()))
            .unwrap()
            .unwrap();
        prompt.replies_to = Some(vec![MessageId::nil(), id]);
        let failed = hub.new_turn(bot.id);
        hub.post_turn_failed(&bot, &channel, &prompt, failed, "fallo ficticio", true);
        assert!(hub.retry_turn(failed).is_err());
    }

    #[tokio::test]
    async fn retry_clears_delivered_actions() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        defer(&hub, &bot, notice("acción anterior"));
        defer(&hub, &bot, notice("acción posterior"));
        let ids: Vec<_> = hub.pending_notices(bot.id).iter().map(|p| p.id).collect();
        let mut prompt = hub.db(|s| s.get_message(ids[1])).unwrap().unwrap();
        let channel = hub
            .db(|s| s.find_channel(&prompt.channel_id.to_string()))
            .unwrap()
            .unwrap();
        prompt.replies_to = Some(ids);
        let failed = hub.new_turn(bot.id);
        hub.post_turn_failed(&bot, &channel, &prompt, failed, "fallo ficticio", true);
        let (_, super::super::After::RunTurn(job)) = hub.retry_turn(failed).unwrap() else {
            panic!("falta el turno");
        };
        let retry = job.reply_id;
        hub.clone().run_turn(job).await;
        let text = text_of(end(&hub, retry).await);
        assert!(text.contains("acción anterior") && text.contains("acción posterior"));
        assert!(hub.pending_notices(bot.id).is_empty());
        let next = hub.post(&bot, notice("nuevo")).unwrap().unwrap();
        assert!(!text_of(end(&hub, next).await).contains("acción anterior"));
    }

    async fn running(hub: &Hub, bot: &Bot) -> TurnId {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(id) = hub.current_turn(bot.id) {
                    return id;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }

    #[test]
    fn interrupted_notices_do_not_return_after_immediate_crash() {
        for mode in [SendMode::Interrupt, SendMode::Queue] {
            let tmp = Hub::test_tempdir("omabot-interrupt-");
            let dir = tmp.path();
            let (bot, turn, urgent) = runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                let bot = hub.test_front();
                defer(
                    &hub,
                    &bot,
                    notice("acción interrumpida\n[fake] /silencio 60"),
                );
                hub.announce_recovery();
                let turn = running(&hub, &bot).await;
                let (Reply::MessageAccepted { reply_id, .. }, _) =
                    send_with_mode(&hub, &bot, "mensaje urgente", mode).await
                else {
                    panic!("no se aceptó el mensaje");
                };
                if mode == SendMode::Queue {
                    hub.send_queued_now(reply_id).unwrap();
                }
                (bot, turn, reply_id)
            });
            runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                assert!(hub.pending_notices(bot.id).is_empty());
                assert!(hub.db(|s| s.turn_notice_bot(turn)).unwrap().is_none());
                hub.announce_recovery();
                hub.resume_queue();
                let text = text_of(end(&hub, urgent).await);
                assert!(text.contains("mensaje urgente") && !text.contains("acción interrumpida"));
            });
        }
    }

    #[test]
    fn removed_human_messages_stay_removed_after_immediate_crash() {
        for (clear, cancel) in [(false, false), (true, false), (false, true)] {
            let tmp = Hub::test_tempdir("omabot-human-cut-");
            let dir = tmp.path();
            let (bot, recipient, later) = runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                let bot = hub.test_front();
                let _guard = busy(&hub, &bot).await;
                let (Reply::MessageAccepted { reply_id, .. }, _) =
                    send(&hub, &bot, "retirado").await
                else {
                    panic!("falta el primero");
                };
                let recipient = if clear {
                    hub.test_bot("Otro", &[])
                } else {
                    bot.clone()
                };
                let _other = if clear {
                    Some(busy(&hub, &recipient).await)
                } else {
                    None
                };
                let (
                    Reply::MessageAccepted {
                        reply_id: later, ..
                    },
                    _,
                ) = send(&hub, &recipient, "posterior").await
                else {
                    panic!("falta el segundo");
                };
                if cancel {
                    // El apagado omite la limpieza tardía de run_queued.
                    hub.draining
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    assert_eq!(
                        hub.cancel_turns(None, Some(reply_id)).await.unwrap(),
                        [reply_id]
                    );
                } else if clear {
                    hub.clear_queue(bot.id).unwrap();
                } else {
                    hub.remove_queued(reply_id).unwrap();
                }
                (bot, recipient, later)
            });
            runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                if clear {
                    assert!(hub.queue_of(bot.id).is_empty());
                }
                assert_eq!(
                    hub.queue_of(recipient.id)
                        .iter()
                        .map(|q| q.id)
                        .collect::<Vec<_>>(),
                    [later]
                );
                hub.resume_queue();
                let text = text_of(end(&hub, later).await);
                assert!(text.contains("posterior") && !text.contains("retirado"));
            });
        }
    }

    #[test]
    fn cancellation_persists_even_if_group_executor_is_stuck() {
        let tmp = Hub::test_tempdir("omabot-cancel-cut-");
        let dir = tmp.path();
        let (bot, turn) = runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            let bot = hub.test_bot("Pixel", &[]);
            let formed = hub
                .pause_after_grouping
                .get_or_init(tokio::sync::Notify::new);
            let guard = busy(&hub, &bot).await;
            hub.post(&bot, notice("primero")).unwrap();
            let original = hub.post(&bot, notice("segundo")).unwrap().unwrap();
            queued(&hub, &bot, 2).await;
            drop(guard);
            tokio::time::timeout(Duration::from_secs(5), formed.notified())
                .await
                .unwrap();
            let turn = hub.last_turn_for_tests(bot.id).unwrap();
            assert_eq!(hub.sleeping_notice_ids(bot.id, turn).len(), 2);
            tokio::time::pause();
            assert!(matches!(
                hub.cancel_turns(None, Some(original)).await,
                Err((omabot_proto::ErrorCode::Conflict, _))
            ));
            (bot, turn)
        });
        runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            assert!(hub.pending_notices(bot.id).is_empty());
            hub.announce_recovery();
            tokio::task::yield_now().await;
            assert!(hub.first_turn_for_tests(bot.id).is_none());
            assert!(hub.db(|s| s.turn_notice_bot(turn)).unwrap().is_none());
        });
    }

    #[tokio::test]
    async fn cancellation_reports_failed_discard() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        let turn = hub.post(&bot, notice("pendiente")).unwrap().unwrap();
        queued(&hub, &bot, 1).await;
        hub.db(|s| s.put_setting(&pending_key(bot.id), "ilegible"))
            .unwrap();
        assert!(matches!(
            hub.cancel_turns(None, Some(turn)).await,
            Err((omabot_proto::ErrorCode::Internal, _))
        ));
        drop(guard);
    }

    #[test]
    fn crash_after_grouping_leaves_one_manual_retry() {
        let tmp = Hub::test_tempdir("omabot-group-cut-");
        let dir = tmp.path();
        let (bot, turn) = runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            let bot = hub.test_bot("Pixel", &[]);
            let formed = hub
                .pause_after_grouping
                .get_or_init(tokio::sync::Notify::new);
            let guard = busy(&hub, &bot).await;
            hub.post(&bot, notice("primero")).unwrap();
            hub.post(&bot, notice("segundo")).unwrap();
            queued(&hub, &bot, 2).await;
            drop(guard);
            tokio::time::timeout(Duration::from_secs(5), formed.notified())
                .await
                .unwrap();
            let turn = hub.last_turn_for_tests(bot.id).unwrap();
            (bot, turn)
        });
        runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            hub.announce_recovery();
            tokio::task::yield_now().await;
            assert!(hub.first_turn_for_tests(bot.id).is_none());
            let ids = hub.sleeping_notice_ids(bot.id, turn);
            assert_eq!(ids.len(), 2);
            let messages = hub
                .db(|s| s.recent_messages(bot.channel_id.unwrap(), 10))
                .unwrap();
            assert_eq!(
                messages.iter().filter(|m| m.in_reply_to.is_some()).count(),
                1
            );
            let (_, super::super::After::RunTurn(job)) = hub.retry_turn(turn).unwrap() else {
                panic!("sin reintento");
            };
            assert_eq!(job.prompt.replies_to.as_ref(), Some(&ids));
            let retry = job.reply_id;
            hub.clone().run_turn(job).await;
            let text = text_of(end(&hub, retry).await);
            assert!(text.find("primero").unwrap() < text.find("segundo").unwrap());
            assert!(hub.pending_notices(bot.id).is_empty());
        });
    }

    #[tokio::test]
    async fn stop_all_discards_later_batches_but_keeps_human_messages() {
        let tmp = Hub::test_tempdir("omabot-stop-");
        let dir = tmp.path();
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        let bot = hub.test_front();
        defer(&hub, &bot, notice("primera tanda\n[fake] /silencio 60"));
        defer(&hub, &bot, notice("segunda tanda").scope(Some(None)));
        hub.announce_recovery();
        let turn = running(&hub, &bot).await;
        let (Reply::MessageAccepted { reply_id, .. }, _) =
            send(&hub, &bot, "mensaje conservado").await
        else {
            panic!("falta el mensaje en cola");
        };
        hub.stop_and_wait(None, true).await.unwrap();
        assert_eq!(end(&hub, turn).await, TurnStatus::Cancelled);
        assert!(text_of(end(&hub, reply_id).await).contains("mensaje conservado"));
        assert!(hub.pending_notices(bot.id).is_empty());
        assert!(
            !replies(&hub, &bot)
                .iter()
                .any(|m| m.text.contains("segunda tanda"))
        );
        hub.shutdown().await;
        hub.close_database().await;
        drop(hub);
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        hub.announce_recovery();
        tokio::task::yield_now().await;
        assert!(hub.pending_notices(bot.id).is_empty());
        assert!(hub.first_turn_for_tests(bot.id).is_none());
    }

    // Sin sesión previa: la cuota del bot se agota antes de invocar al motor falso.
    fn quota_fixture(dir: &std::path::Path) -> (Arc<Hub>, Bot) {
        let hub = Hub::for_tests_in_with(
            dir.to_path_buf(),
            omabot_store::Store::open(dir).unwrap(),
            |config| {
                config.usage_limit.max_wait = Duration::from_secs(26 * 3600);
            },
        );
        let bot = hub.test_bot("Pixel", &[]);
        hub.record_usage(
            &bot,
            None,
            None,
            "fake",
            None,
            std::time::Instant::now(),
            omabot_engines::TurnUsage {
                input_tokens: 10,
                ..Default::default()
            },
        );
        hub.set_usage_budgets(vec![omabot_proto::UsageBudget {
            engine: None,
            bot_id: Some(bot.id),
            window: omabot_proto::UsageRange::Day,
            max_tokens: Some(10),
            max_cost_micros: None,
        }])
        .unwrap();
        (hub, bot)
    }

    async fn sleeping_batch(dir: &std::path::Path, recovered: bool) -> (Arc<Hub>, Bot, TurnId) {
        let (hub, bot) = quota_fixture(dir);
        if recovered {
            defer(&hub, &bot, notice("primer aviso"));
            defer(&hub, &bot, notice("segundo aviso"));
            hub.announce_recovery();
        } else {
            let guard = busy(&hub, &bot).await;
            hub.post(&bot, notice("primer aviso")).unwrap();
            hub.post(&bot, notice("segundo aviso")).unwrap();
            queued(&hub, &bot, 2).await;
            drop(guard);
        }
        let turn = wait_for_quota(&hub, &bot).await;
        assert_eq!(hub.sleeping_notice_ids(bot.id, turn).len(), 2);
        (hub, bot, turn)
    }

    async fn wait_for_quota(hub: &Hub, bot: &Bot) -> TurnId {
        let turn = running(hub, bot).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while !lock(&hub.sleeping).contains_key(&turn) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(replies(hub, bot).is_empty());
        turn
    }

    async fn check_quota_restart(dir: &std::path::Path, bot: Bot, turn: TurnId, count: usize) {
        let hub = Hub::for_tests_in_with(
            dir.to_path_buf(),
            omabot_store::Store::open(dir).unwrap(),
            |config| {
                config.usage_limit.max_wait = Duration::from_secs(26 * 3600);
            },
        );
        hub.set_usage_budgets(Vec::new()).unwrap();
        let ids = hub.sleeping_notice_ids(bot.id, turn);
        assert_eq!(ids.len(), count);
        let deadline = hub
            .db(|s| s.timeline_of_turn(turn))
            .unwrap()
            .into_iter()
            .find_map(|e| match e.item {
                omabot_proto::TimelineItem::Tool {
                    tool,
                    duration_ms: Some(ms),
                    ..
                } if tool == super::super::USAGE_LIMIT_TOOL => Some(e.ts_ms + ms as i64),
                _ => None,
            })
            .unwrap();
        tokio::time::pause();
        hub.announce_recovery();
        tokio::task::yield_now().await;
        let before = Duration::from_millis(
            (deadline - omabot_proto::now_ms() - 1000)
                .try_into()
                .unwrap(),
        );
        tokio::time::advance(before).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(hub.first_turn_for_tests(bot.id).is_none());
        tokio::time::advance(Duration::from_secs(2)).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        tokio::time::resume();
        assert!(hub.first_turn_for_tests(bot.id).is_none());
        assert!(replies(&hub, &bot).is_empty());
        let interrupted = hub.db(|s| s.get_message(turn)).unwrap().unwrap();
        assert!(interrupted.text.contains("interrumpido"));
        assert_eq!(interrupted.author, Author::System);
        assert_eq!(interrupted.in_reply_to, ids.last().copied());
        assert_eq!(interrupted.replies_to.as_ref(), Some(&ids));
        let (_, super::super::After::RunTurn(job)) = hub.retry_turn(turn).unwrap() else {
            panic!("falta el reintento manual");
        };
        let resumed = job.reply_id;
        hub.clone().run_turn(job).await;
        let text = text_of(end(&hub, resumed).await);
        assert_eq!(text.matches("primer aviso").count(), 1);
        if count == 2 {
            assert_eq!(text.matches("segundo aviso").count(), 1);
            assert!(text.find("primer aviso").unwrap() < text.find("segundo aviso").unwrap());
        }
        assert_eq!(hub.last_turn_for_tests(bot.id), Some(resumed));
        assert!(hub.pending_notices(bot.id).is_empty());
        let sent = replies(&hub, &bot);
        assert_eq!(sent.len(), 1);
        if count == 2 {
            assert_eq!(sent[0].replies_to.as_ref(), Some(&ids));
        }
    }

    #[tokio::test]
    async fn individual_action_waiting_for_quota_requires_manual_retry() {
        let tmp = Hub::test_tempdir("omabot-alone-");
        let (hub, bot) = quota_fixture(tmp.path());
        hub.post(&bot, notice("primer aviso").alone())
            .unwrap()
            .unwrap();
        let turn = wait_for_quota(&hub, &bot).await;
        hub.drain(Duration::ZERO).await;
        hub.shutdown().await;
        hub.close_database().await;
        drop(hub);
        check_quota_restart(tmp.path(), bot, turn, 1).await;
    }

    #[tokio::test]
    async fn shutdown_during_quota_requires_manual_retry_even_after_deadline() {
        let tmp = Hub::test_tempdir("omabot-quota-");
        let (hub, bot, turn) = sleeping_batch(tmp.path(), false).await;
        hub.drain(Duration::ZERO).await;
        hub.shutdown().await;
        hub.close_database().await;
        drop(hub);
        check_quota_restart(tmp.path(), bot, turn, 2).await;
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn crash_during_quota_leaves_only_manual_retry() {
        let tmp = Hub::test_tempdir("omabot-crash-");
        // Al soltar el primer runtime se pierden sus tareas sin pasar por drain ni shutdown.
        let (bot, turn) = runtime().block_on(async {
            let (_hub, bot, turn) = sleeping_batch(tmp.path(), true).await;
            (bot, turn)
        });
        runtime().block_on(check_quota_restart(tmp.path(), bot, turn, 2));
    }

    #[tokio::test]
    async fn shutdown_between_quota_record_and_sleep_requires_manual_retry() {
        let tmp = Hub::test_tempdir("omabot-before-sleep-");
        let (hub, bot) = quota_fixture(tmp.path());
        let registered = hub
            .cancel_before_sleeping
            .get_or_init(tokio::sync::Notify::new);
        let guard = busy(&hub, &bot).await;
        hub.post(&bot, notice("primer aviso")).unwrap();
        hub.post(&bot, notice("segundo aviso")).unwrap();
        queued(&hub, &bot, 2).await;
        drop(guard);
        tokio::time::timeout(Duration::from_secs(10), registered.notified())
            .await
            .unwrap();
        let turn = hub.current_turn(bot.id).unwrap();
        assert!(!lock(&hub.sleeping).contains_key(&turn));
        hub.shutdown().await;
        assert_eq!(end(&hub, turn).await, TurnStatus::Cancelled);
        hub.close_database().await;
        drop(hub);
        check_quota_restart(tmp.path(), bot, turn, 2).await;
    }

    #[test]
    fn crash_after_quota_cancel_record_discards_the_reservation() {
        check_cancel_record(super::super::USAGE_WAIT_DISCARDED, true);
    }

    #[test]
    fn legacy_quota_cancel_without_proof_of_discard_requires_manual_retry() {
        check_cancel_record(super::super::USAGE_WAIT_CANCELLED, false);
    }

    fn check_cancel_record(result: &str, discarded: bool) {
        let tmp = Hub::test_tempdir("omabot-cancel-crash-");
        let dir = tmp.path();
        let (bot, turn) = runtime().block_on(async {
            let (hub, bot, turn) = sleeping_batch(dir, false).await;
            let entry = hub
                .db(|s| s.timeline_of_turn(turn))
                .unwrap()
                .into_iter()
                .find(|e| {
                    matches!(&e.item, omabot_proto::TimelineItem::Tool { tool, .. }
                    if tool == super::super::USAGE_LIMIT_TOOL)
                })
                .unwrap();
            // Última escritura antes de finish_cancelled. No dar tiempo al borrado.
            hub.settle_usage_wait(&entry, result);
            assert_eq!(hub.sleeping_notice_ids(bot.id, turn).len(), 2);
            (bot, turn)
        });
        if !discarded {
            runtime().block_on(check_quota_restart(dir, bot, turn, 2));
            return;
        }
        runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            hub.announce_recovery();
            tokio::task::yield_now().await;
            assert!(hub.pending_notices(bot.id).is_empty());
            assert!(hub.first_turn_for_tests(bot.id).is_none());
            assert!(hub.db(|s| s.turn_notice_bot(turn)).unwrap().is_none());
            hub.set_usage_budgets(Vec::new()).unwrap();
            let next = hub.post(&bot, notice("nuevo")).unwrap().unwrap();
            let text = text_of(end(&hub, next).await);
            assert!(!text.contains("primer aviso") && !text.contains("segundo aviso"));
        });
    }

    #[test]
    fn crash_outside_quota_keeps_scope_and_external_origin_for_manual_retry() {
        let tmp = Hub::test_tempdir("omabot-active-crash-");
        let dir = tmp.path();
        let (bot, turn, scope) = runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            let bot = hub.test_bot("Pixel", &[]);
            let scope = task(&hub, "Prueba").id;
            hub.update_task(scope, |t| t.assigned_bot_id = Some(bot.id))
                .unwrap();
            let guard = busy(&hub, &bot).await;
            hub.post(
                &bot,
                notice("externo")
                    .origin(TurnOrigin::Event)
                    .scope(Some(Some(scope))),
            )
            .unwrap();
            hub.post(
                &bot,
                notice("interno\n[fake] /silencio 60").scope(Some(Some(scope))),
            )
            .unwrap();
            queued(&hub, &bot, 2).await;
            drop(guard);
            let turn = running(&hub, &bot).await;
            assert_eq!(hub.sleeping_notice_ids(bot.id, turn).len(), 2);
            (bot, turn, scope)
        });
        runtime().block_on(async {
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            hub.announce_recovery();
            tokio::task::yield_now().await;
            assert!(hub.first_turn_for_tests(bot.id).is_none());
            let (_, super::super::After::RunTurn(job)) = hub.retry_turn(turn).unwrap() else {
                panic!("falta el reintento");
            };
            assert_eq!(job.origin, TurnOrigin::Event);
            assert_eq!(hub.bound_turn_task(job.reply_id), Some(Some(scope)));
            assert!(
                job.prompt.text.find("externo").unwrap() < job.prompt.text.find("interno").unwrap()
            );
        });
    }

    #[tokio::test]
    async fn stopping_a_parked_group_during_shutdown_discards_every_action() {
        for all in [false, true] {
            let tmp = Hub::test_tempdir("omabot-stop-quota-");
            let (hub, bot, turn) = sleeping_batch(tmp.path(), false).await;
            hub.draining
                .store(true, std::sync::atomic::Ordering::Relaxed);
            if all {
                hub.stop_and_wait(None, true).await.unwrap();
            } else {
                hub.cancel_turns(None, Some(turn)).await.unwrap();
            }
            assert!(hub.db(|s| s.timeline_of_turn(turn)).unwrap().iter().any(|e| matches!(
                &e.item, omabot_proto::TimelineItem::Tool { tool, result: Some(result), .. }
                if tool == super::super::USAGE_LIMIT_TOOL && result == super::super::USAGE_WAIT_DISCARDED
            )));
            hub.shutdown().await;
            hub.close_database().await;
            drop(hub);
            let hub = Hub::for_tests_in(
                tmp.path().to_path_buf(),
                omabot_store::Store::open(tmp.path()).unwrap(),
            );
            assert!(hub.pending_notices(bot.id).is_empty());
            hub.announce_recovery();
            tokio::task::yield_now().await;
            assert!(hub.first_turn_for_tests(bot.id).is_none());
            assert!(hub.db(|s| s.turn_notice_bot(turn)).unwrap().is_none());
        }
    }

    #[test]
    fn removing_or_clearing_recovery_survives_immediate_crash() {
        for clear in [false, true] {
            let tmp = Hub::test_tempdir("omabot-queue-cut-");
            let dir = tmp.path();
            let bot = runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                let bot = hub.test_bot("Pixel", &[]);
                let _guard = busy(&hub, &bot).await;
                defer(&hub, &bot, notice("retirada"));
                hub.announce_recovery();
                queued(&hub, &bot, 1).await;
                let id = hub.queue_of(bot.id)[0].id;
                if clear {
                    hub.clear_queue(bot.id).unwrap();
                } else {
                    hub.remove_queued(id).unwrap();
                }
                // Sin ceder el hilo a finish_cancelled antes de soltar el runtime.
                bot
            });
            runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                assert!(hub.pending_notices(bot.id).is_empty());
                hub.announce_recovery();
                let next = hub.post(&bot, notice("nuevo")).unwrap().unwrap();
                assert!(!text_of(end(&hub, next).await).contains("retirada"));
            });
        }
    }

    #[test]
    fn batch_waiting_for_terminal_requires_manual_retry_after_restart() {
        for orderly in [false, true] {
            let tmp = Hub::test_tempdir("omabot-terminal-cut-");
            let dir = tmp.path();
            let (bot, turn) = runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                let bot = hub.test_bot("Pixel", &[]);
                let (Reply::MessageAccepted { reply_id, .. }, after) =
                    send(&hub, &bot, "inicio").await
                else {
                    panic!("falta el turno inicial");
                };
                if let super::super::After::RunTurn(job) = after {
                    hub.clone().run_turn(job).await;
                }
                text_of(end(&hub, reply_id).await);
                hub.session_handoff(bot.id, None, None, None).await.unwrap();
                let guard = busy(&hub, &bot).await;
                hub.post(&bot, notice("acción A")).unwrap();
                hub.post(&bot, notice("acción B")).unwrap();
                queued(&hub, &bot, 2).await;
                drop(guard);
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !hub.queue_of(bot.id).is_empty() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap();
                assert!(hub.in_terminal(bot.id));
                let turn = hub.last_turn_for_tests(bot.id).unwrap();
                assert_eq!(hub.sleeping_notice_ids(bot.id, turn).len(), 2);
                if orderly {
                    hub.shutdown().await;
                    hub.close_database().await;
                }
                (bot, turn)
            });
            runtime().block_on(async {
                let hub =
                    Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
                hub.announce_recovery();
                tokio::task::yield_now().await;
                assert!(hub.first_turn_for_tests(bot.id).is_none());
                let (_, super::super::After::RunTurn(job)) = hub.retry_turn(turn).unwrap() else {
                    panic!("falta el reintento");
                };
                let retry = job.reply_id;
                hub.clone().run_turn(job).await;
                let text = text_of(end(&hub, retry).await);
                assert!(text.find("acción A").unwrap() < text.find("acción B").unwrap());
                assert!(hub.pending_notices(bot.id).is_empty());
            });
        }
    }

    #[tokio::test]
    async fn cancelled_recovery_does_not_return() {
        for in_queue in [true, false] {
            let tmp = Hub::test_tempdir("omabot-cancel-");
            let dir = tmp.path();
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            let bot = hub.test_front();
            let guard = busy(&hub, &bot).await;
            defer(&hub, &bot, notice("retirada\n[fake] /silencio 60"));
            if !in_queue {
                defer(&hub, &bot, notice("también retirada"));
            }
            hub.resume_kept_notices();
            queued(&hub, &bot, 1).await;
            if in_queue {
                let id = hub.queue_of(bot.id)[0].id;
                hub.remove_queued(id).unwrap();
                assert_eq!(end(&hub, id).await, TurnStatus::Cancelled);
                drop(guard);
            } else {
                drop(guard);
                let id = running(&hub, &bot).await;
                hub.cancel_turns(None, Some(id)).await.unwrap();
                assert_eq!(end(&hub, id).await, TurnStatus::Cancelled);
            }
            assert!(hub.pending_notices(bot.id).is_empty());
            hub.shutdown().await;
            hub.close_database().await;
            drop(hub);
            let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
            assert!(hub.pending_notices(bot.id).is_empty());
            hub.announce_recovery();
            let next = hub.post(&bot, notice("nuevo")).unwrap().unwrap();
            assert!(!text_of(end(&hub, next).await).contains("retirada"));
        }
    }

    #[tokio::test]
    async fn shutdown_persists_group_before_finishing() {
        let tmp = Hub::test_tempdir("omabot-shutdown-");
        let dir = tmp.path();
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        let bot = hub.test_front();
        let guard = busy(&hub, &bot).await;
        hub.post(&bot, notice("primero")).unwrap();
        hub.post(&bot, notice("segundo\n[fake] /silencio 60"))
            .unwrap();
        queued(&hub, &bot, 2).await;
        drop(guard);
        let turn = running(&hub, &bot).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while hub.sleeping_notice_ids(bot.id, turn).len() != 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        hub.shutdown().await;
        hub.close_database().await;
        drop(hub);
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        let pending = hub.pending_notices(bot.id);
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().all(|p| p.acts));
        let texts: Vec<_> = pending
            .iter()
            .map(|p| hub.db(|s| s.get_message(p.id)).unwrap().unwrap().text)
            .collect();
        assert_eq!(texts, ["primero", "segundo\n[fake] /silencio 60"]);
        assert_eq!(hub.db(|s| s.turn_notice_bot(turn)).unwrap(), Some(bot.id));
        hub.announce_recovery();
        let next = hub.post(&bot, notice("independiente")).unwrap().unwrap();
        let text = text_of(end(&hub, next).await);
        assert!(!text.contains("primero") && !text.contains("segundo"));
    }

    #[tokio::test]
    async fn shutdown_after_slot_saves_the_notice_at_cancellation() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        hub.post(&bot, notice("al obtener el cerrojo").wakes(false))
            .unwrap();
        let channel = hub
            .db(|s| s.find_channel(&bot.channel_id.unwrap().to_string()))
            .unwrap()
            .unwrap();
        let prompt = hub
            .db(|s| s.recent_messages(channel.id, 1))
            .unwrap()
            .pop()
            .unwrap();
        let id = hub.new_turn(bot.id);
        hub.change_pending(bot.id, |list| {
            Hub::add_pending(list, &[(prompt.id, &Facts::default())], true);
            list[0].wait = Some(id);
        });
        hub.mark_waiting_notice(
            id,
            WaitingNotice {
                prompt: prompt.clone(),
                origin: TurnOrigin::System,
                facts: Facts::default(),
            },
        );
        let mut cancel = hub.cancel_signal(id).unwrap();
        let guard = hub
            .turn_slot(bot.id, channel.id, id, &prompt, &mut cancel)
            .await
            .unwrap();
        hub.draining
            .store(true, std::sync::atomic::Ordering::Relaxed);
        hub.request_cancel(|turn, _| turn == id);
        hub.clone()
            .run_notice(bot.clone(), channel, prompt, id, cancel, guard)
            .await;
        assert_eq!(end(&hub, id).await, TurnStatus::Cancelled);
        assert_eq!(hub.pending_notices(bot.id)[0].wait, Some(id));
    }

    #[tokio::test]
    async fn stale_diff_note_rolls_back_message_and_reservation() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let n = notice("no publicar").diff_notes(vec![MessageId::nil()], omabot_proto::now_ms());
        assert!(hub.post(&bot, n).is_err());
        assert!(hub.pending_notices(bot.id).is_empty());
        assert!(
            hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 10))
                .unwrap()
                .iter()
                .all(|m| m.text != "no publicar")
        );
    }

    #[tokio::test]
    async fn unadmitted_actions_need_manual_retry_even_when_alone() {
        let tmp = Hub::test_tempdir("omabot-no-admission-");
        let dir = tmp.path();
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        let bot = hub.test_front();
        hub.shutdown().await;
        for n in [notice("ordinaria"), notice("individual").alone()] {
            assert!(hub.post(&bot, n).unwrap().is_none());
        }
        let pending = hub.pending_notices(bot.id);
        assert_eq!(pending.len(), 2);
        hub.close_database().await;
        drop(hub);
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        hub.announce_recovery();
        tokio::task::yield_now().await;
        assert!(hub.first_turn_for_tests(bot.id).is_none());
        for (p, expected) in pending.iter().zip(["ordinaria", "individual"]) {
            let (_, super::super::After::RunTurn(job)) = hub.retry_turn(p.wait.unwrap()).unwrap()
            else {
                panic!("sin reintento");
            };
            let retry = job.reply_id;
            hub.clone().run_turn(job).await;
            assert!(text_of(end(&hub, retry).await).contains(expected));
        }
        assert!(hub.pending_notices(bot.id).is_empty());
    }

    #[tokio::test]
    async fn queued_action_after_shutdown_requires_manual_retry() {
        let tmp = Hub::test_tempdir("omabot-queued-stop-");
        let dir = tmp.path();
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        let bot = hub.test_front();
        let t = task(&hub, "Cerrada luego");
        let guard = busy(&hub, &bot).await;
        let turn = hub
            .post(&bot, notice("pendiente de verdad"))
            .unwrap()
            .unwrap();
        let stale = hub
            .post(&bot, notice("ya no").about(t.id))
            .unwrap()
            .unwrap();
        queued(&hub, &bot, 2).await;
        hub.shutdown().await;
        drop(guard);
        close(&hub, t.id);
        hub.close_database().await;
        drop(hub);
        let hub = Hub::for_tests_in(dir.to_path_buf(), omabot_store::Store::open(dir).unwrap());
        hub.announce_recovery();
        tokio::task::yield_now().await;
        assert!(hub.first_turn_for_tests(bot.id).is_none());
        assert!(hub.db(|s| s.turn_notice_bot(stale)).unwrap().is_none());
        let (_, super::super::After::RunTurn(job)) = hub.retry_turn(turn).unwrap() else {
            panic!("sin reintento");
        };
        hub.clone().run_turn(job).await;
        let sent = replies(&hub, &bot);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].text.contains("pendiente de verdad") && !sent[0].text.contains("ya no"));
    }
}
