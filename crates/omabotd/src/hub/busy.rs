//! Hablar con un bot ocupado (#357).
//!
//! Un bot atiende un turno a la vez (su cerrojo de `Hub::bot_turns`). Lo que llega mientras
//! tanto espera en su **cola**, que aquí tiene orden propio y se puede ver y tocar:
//!
//! - **Orden.** Primero lo urgente (un mensaje de la persona en modo «interrumpir»), luego los
//!   mensajes de la persona y después lo demás (otros bots, avisos de rutinas, PR, revisiones),
//!   cada grupo por orden de llegada; los avisos que esperan salen juntos (ver `notices.rs`). El que va primero es el único que espera al cerrojo; si
//!   llega algo con más prioridad, le cede el sitio ([`Hub::acquire_turn`]).
//! - **Mensajes de la persona a un bot ocupado** (canal directo o del equipo en modo
//!   `single`). Según el modo de [`Request::SendMessage`](omabot_proto::Request):
//!   - *encolar* (por defecto): el mensaje espera en la cola **sin entrar aún en el
//!     historial**, se puede editar o quitar y, al salir, se guarda con la hora de salida. Los
//!     mensajes de la persona que esperan al mismo bot en el mismo canal se juntan en un solo
//!     turno (cada uno queda en el historial; el prompt los lleva seguidos);
//!   - *dirigir*: si el motor del turno en curso lo admite ([`omabot_engines::Steerer`]:
//!     Claude Code y el motor de pruebas), el mensaje entra en ese turno sin cancelarlo y se
//!     guarda en el historial. Si no (otro motor, otro canal, adjuntos o el turno acabando), va
//!     a la cola y la respuesta lo dice;
//!   - *interrumpir*: va a la cola el primero y se cancela el turno en curso; el siguiente
//!     turno sigue en la misma sesión del motor, con un aviso de que se interrumpió.
//! - **Parar sin cola.** Una frase de parar ([`omabot_proto::is_stop_phrase`]) como mensaje
//!   entero no se guarda ni se encola: para al bot al momento, en cascada (ver `stop.rs`).
//! - **Reinicios.** Los mensajes de la persona en cola se guardan en `<datos>/queue.json`: el
//!   apagado no los cancela y el siguiente arranque los vuelve a encolar en su orden
//!   ([`Hub::resume_queue`]). Lo demás que esperaba se cancela al apagar, como siempre (#25).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use omabot_engines::{SteerRequest, Steerer};
use omabot_proto::{
    Attachment, AttachmentId, Author, Bot, BotId, Channel, ChannelId, Delivery, ErrorCode, Event,
    MAX_MESSAGE_TEXT, MAX_QUEUED_PER_BOT, Message, MessageId, QueueOrigin, QueuedMessage, Reply,
    SendMode, TaskId, TurnOrigin, now_ms,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedMutexGuard, watch};
use uuid::Uuid;

use super::{After, Failure, Hub, TurnId, TurnStatus, bad, cancel_requested, lock, not_found};

/// Lo que se antepone al prompt del turno que sigue a una interrupción.
const INTERRUPT_NOTE: &str = "(Aviso de omaBOT: la persona ha interrumpido tu turno anterior \
     para decirte esto. Tenlo en cuenta antes de seguir con lo que estabas haciendo.)";
/// Caracteres del extracto de lo que espera en la cola sin ser de la persona.
const PREVIEW_CHARS: usize = 200;
/// Cuánto se espera, como mucho, a que el motor acepte un mensaje para el turno en curso.
const STEER_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug)]
enum OrientationAck {
    Confirmed(bool),
    Unconfirmed(Option<PendingOrientation>),
}

#[derive(Debug)]
pub(super) struct OrientationReceiver {
    state: Mutex<OrientationState>,
    writes: watch::Sender<usize>,
}

#[derive(Debug)]
struct OrientationState {
    rx: tokio::sync::oneshot::Receiver<bool>,
    waiter: Option<std::task::Waker>,
}

impl OrientationReceiver {
    fn new(rx: tokio::sync::oneshot::Receiver<bool>, writes: &watch::Sender<usize>) -> Self {
        writes.send_modify(|count| *count += 1);
        Self {
            state: Mutex::new(OrientationState { rx, waiter: None }),
            writes: writes.clone(),
        }
    }

    pub(super) fn close(&self) {
        let waiter = {
            let mut state = lock(&self.state);
            state.rx.close();
            state.waiter.take()
        };
        // El close de oneshot despierta al emisor. El consumidor también
        // debe salir aunque el adaptador mantenga abierto su extremo.
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
}

impl Drop for OrientationReceiver {
    fn drop(&mut self) {
        self.writes.send_modify(|count| *count -= 1);
    }
}

type PendingOrientation = Arc<OrientationReceiver>;

async fn orientation_result(
    ack: &PendingOrientation,
) -> Result<bool, tokio::sync::oneshot::error::RecvError> {
    std::future::poll_fn(|cx| {
        let mut state = lock(&ack.state);
        let result = std::future::Future::poll(std::pin::Pin::new(&mut state.rx), cx);
        state.waiter = result.is_pending().then(|| cx.waker().clone());
        result
    })
    .await
}

async fn confirm_orientation(
    steerer: &Steerer,
    request: SteerRequest,
    ack: PendingOrientation,
    wait: Duration,
) -> OrientationAck {
    let deadline = tokio::time::Instant::now() + wait;
    if !matches!(
        tokio::time::timeout_at(deadline, steerer.submit_steer_request(request)).await,
        Ok(Ok(()))
    ) {
        return OrientationAck::Confirmed(false);
    }
    match tokio::time::timeout_at(deadline, orientation_result(&ack)).await {
        Ok(Ok(accepted)) => OrientationAck::Confirmed(accepted),
        Ok(Err(_)) => OrientationAck::Unconfirmed(None),
        Err(_) => OrientationAck::Unconfirmed(Some(ack)),
    }
}
/// Fichero de la cola de la persona dentro del directorio de datos.
const QUEUE_FILE: &str = "queue.json";

/// Orden en la cola: menor, antes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// La persona pidió interrumpir.
    Urgent,
    /// Mensaje de la persona.
    Human,
    /// Otros bots y avisos del daemon.
    Other,
}

/// Algo que espera el cerrojo de un bot.
#[derive(Debug, Clone)]
struct Waiter {
    key: Uuid,
    persistent: bool,
    rank: Rank,
    seq: u64,
    channel_id: ChannelId,
    task_id: Option<TaskId>,
    origin: QueueOrigin,
    /// Extracto (los mensajes de la persona se leen de su elemento de la cola).
    preview: String,
    created_at_ms: i64,
}

/// Mensaje de la persona en cola: aún no está en el historial.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueuedItem {
    /// Id del elemento y de la respuesta del bot (`reply_id`).
    id: Uuid,
    /// Id con el que se guardará el mensaje al salir de la cola.
    message_id: MessageId,
    #[serde(skip)]
    client_id: Option<String>,
    bot_id: BotId,
    channel_id: ChannelId,
    text: String,
    #[serde(default)]
    attachments: Vec<AttachmentId>,
    created_at_ms: i64,
    #[serde(default)]
    urgent: bool,
    /// Mensaje al que responde (#382).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    in_reply_to: Option<MessageId>,
    /// Tarea de la que hablaba al llegar (#1643), ver [`Hub::arrival_task`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<TaskId>,
    /// De qué mensaje heredó la tarea, si no nombraba ninguna: si aquel se edita, cambia con él.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inherits: Option<Uuid>,
}

/// Turno en curso que se puede dirigir.
#[derive(Clone)]
struct SteerSlot {
    turn: TurnId,
    channel_id: ChannelId,
    steerer: Steerer,
}

/// Estado de las colas de los bots (ver el módulo).
pub(super) struct BusyState {
    waiters: Mutex<HashMap<BotId, Vec<Waiter>>>,
    /// Serializa el alta de waiters con la decisión de contabilizar o cerrar una tarea.
    task_message_gate: Mutex<()>,
    seq: AtomicU64,
    /// Sube con cada cambio de las colas: despierta a quien espera su sitio.
    changed: watch::Sender<u64>,
    /// Mensajes de la persona en cola, por orden de llegada (y `queue.json`).
    items: Mutex<Vec<QueuedItem>>,
    file: PathBuf,
    /// Turnos que otro se ha llevado de la cola (#1649): los termina él.
    absorbed: Mutex<HashSet<TurnId>>,
    steer: Mutex<HashMap<BotId, SteerSlot>>,
    directed_messages: Mutex<HashMap<TurnId, Vec<MessageId>>>,
    orientation_writes: watch::Sender<usize>,
}

impl BusyState {
    /// Carga la cola guardada en `<data_dir>/queue.json`, si la hay.
    pub(super) fn load(data_dir: &std::path::Path) -> Self {
        let file = data_dir.join(QUEUE_FILE);
        let items: Vec<QueuedItem> = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("cola de mensajes ilegible ({}): {e}", file.display());
                Vec::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                tracing::warn!("no se pudo leer la cola de mensajes: {e}");
                Vec::new()
            }
        };
        // Sus ids ya están dados: lo que se escriba ahora, respuestas incluidas, va detrás.
        for item in &items {
            omabot_store::follow(item.message_id);
        }
        Self {
            waiters: Mutex::new(HashMap::new()),
            task_message_gate: Mutex::new(()),
            seq: AtomicU64::new(0),
            changed: watch::channel(0).0,
            items: Mutex::new(items),
            file,
            absorbed: Mutex::new(HashSet::new()),
            steer: Mutex::new(HashMap::new()),
            directed_messages: Mutex::new(HashMap::new()),
            orientation_writes: watch::channel(0).0,
        }
    }

    pub(super) fn bump(&self) {
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    /// Solo si el turno sigue abierto: de uno cerrado nadie los recogería.
    fn add_directed_message(&self, turn: TurnId, message: MessageId) {
        let slots = lock(&self.steer);
        if !slots.values().any(|slot| slot.turn == turn) {
            return;
        }
        lock(&self.directed_messages)
            .entry(turn)
            .or_default()
            .push(message);
    }

    pub(super) fn take_directed_messages(&self, turn: TurnId) -> Vec<MessageId> {
        lock(&self.directed_messages)
            .remove(&turn)
            .unwrap_or_default()
    }

    /// Número de orden para un turno nuevo.
    pub(super) fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn join(&self, bot_id: BotId, w: Waiter) {
        let mut map = lock(&self.waiters);
        let list = map.entry(bot_id).or_default();
        list.retain(|x| x.key != w.key);
        list.push(w);
        list.sort_by_key(|x| (x.rank, x.seq));
        drop(map);
        self.bump();
    }

    /// Pasa `key` a lo urgente, por delante de los que ya lo eran.
    fn promote(&self, bot_id: BotId, key: Uuid) {
        let mut map = lock(&self.waiters);
        if let Some(list) = map.get_mut(&bot_id)
            && let Some(at) = list.iter().position(|x| x.key == key)
        {
            let mut w = list.remove(at);
            w.rank = Rank::Urgent;
            // `sort_by_key` es estable: con el menor orden de los urgentes, queda el primero.
            w.seq = list
                .iter()
                .filter(|x| x.rank == Rank::Urgent)
                .map(|x| x.seq)
                .min()
                .map_or(w.seq, |first| first.min(w.seq));
            list.insert(0, w);
            list.sort_by_key(|x| (x.rank, x.seq));
        }
        drop(map);
        self.bump();
    }

    /// Quita `key` de la cola de `bot_id`. Devuelve si estaba.
    fn leave(&self, bot_id: BotId, key: Uuid) -> bool {
        let mut map = lock(&self.waiters);
        let Some(list) = map.get_mut(&bot_id) else {
            return false;
        };
        let before = list.len();
        list.retain(|x| x.key != key);
        let left = list.len() != before;
        if list.is_empty() {
            map.remove(&bot_id);
        }
        drop(map);
        if left {
            self.bump();
        }
        left
    }

    /// Lo que espera a `bot_id`, en su orden.
    pub(super) fn waiting_ids(&self, bot_id: BotId) -> Vec<Uuid> {
        self.waiting(bot_id).iter().map(|w| w.key).collect()
    }

    /// Saca `keys` de la cola de `bot_id` para atenderlos en el turno que los pide. Devuelve los
    /// que aún estaban: de esos, y solo de esos, responde ya ese turno.
    pub(super) fn absorb(&self, bot_id: BotId, keys: &[Uuid]) -> HashSet<Uuid> {
        let mut taken = HashSet::new();
        if keys.is_empty() {
            return taken;
        }
        let mut map = lock(&self.waiters);
        if let Some(list) = map.get_mut(&bot_id) {
            list.retain(|w| !(keys.contains(&w.key) && taken.insert(w.key)));
            if list.is_empty() {
                map.remove(&bot_id);
            }
        }
        // Con el cerrojo de la cola: quien esperaba y ya no se encuentra lo ve apuntado.
        lock(&self.absorbed).extend(&taken);
        drop(map);
        self.bump();
        taken
    }

    /// ¿Se ha llevado otro turno a `key`? (una sola vez).
    pub(super) fn take_absorbed(&self, key: Uuid) -> bool {
        lock(&self.absorbed).remove(&key)
    }

    /// Posición de `key` en la cola de `bot_id` (`None` si ya no está).
    fn position(&self, bot_id: BotId, key: Uuid, updating: bool) -> Option<usize> {
        lock(&self.waiters).get(&bot_id).and_then(|l| {
            l.iter()
                .filter(|x| !updating || !x.persistent)
                .position(|x| x.key == key)
        })
    }

    fn waiting(&self, bot_id: BotId) -> Vec<Waiter> {
        lock(&self.waiters)
            .get(&bot_id)
            .cloned()
            .unwrap_or_default()
    }

    /// ¿Hay un mensaje de una persona o de otro bot esperando turno?
    pub(super) fn has_pending_message(&self, bot_id: BotId, task_id: TaskId) -> bool {
        self.waiting(bot_id).iter().any(|waiter| {
            waiter.task_id == Some(task_id)
                && matches!(
                    waiter.origin,
                    QueueOrigin::Human | QueueOrigin::Bot | QueueOrigin::Api
                )
        })
    }

    fn item(&self, id: Uuid) -> Option<QueuedItem> {
        lock(&self.items).iter().find(|i| i.id == id).cloned()
    }

    /// Ids (y bot) de los mensajes de la persona que esperan en alguna cola (#358).
    pub(super) fn human_queued(&self) -> HashMap<Uuid, BotId> {
        lock(&self.items).iter().map(|i| (i.id, i.bot_id)).collect()
    }

    fn items_of(&self, bot_id: BotId) -> Vec<QueuedItem> {
        lock(&self.items)
            .iter()
            .filter(|i| i.bot_id == bot_id)
            .cloned()
            .collect()
    }

    /// Con el alta y la agrupación detenidas por task_message_gate. Si falla
    /// el disco, la cola en memoria sigue igual y no se confirma la retirada.
    pub(super) fn remove_items(
        &self,
        bot: BotId,
        selected: impl Fn(Uuid) -> bool,
    ) -> Result<Vec<Uuid>, Failure> {
        let mut items = lock(&self.items);
        let mut remaining = items.clone();
        let mut removed = Vec::new();
        remaining.retain(|i| {
            if i.bot_id == bot && selected(i.id) {
                removed.push(i.id);
                return false;
            }
            true
        });
        if !removed.is_empty() {
            save_items(&self.file, &remaining).map_err(|e| {
                (
                    ErrorCode::Internal,
                    format!("no se pudo guardar la cola: {e}"),
                )
            })?;
            *items = remaining;
        }
        Ok(removed)
    }

    /// Cambia la lista de mensajes de la persona y la guarda.
    fn update_items<T>(&self, f: impl FnOnce(&mut Vec<QueuedItem>) -> T) -> T {
        let mut items = lock(&self.items);
        let out = f(&mut items);
        if let Err(e) = save_items(&self.file, &items) {
            tracing::warn!("no se pudo guardar la cola de mensajes: {e}");
        }
        out
    }

    /// Adjuntos de los mensajes en cola: no se borran ni se pueden reutilizar.
    pub(super) fn attachment_ids(&self) -> Vec<AttachmentId> {
        lock(&self.items)
            .iter()
            .flat_map(|i| i.attachments.iter().copied())
            .collect()
    }
}

/// Escribe la cola en `file` (vía un temporal, para no dejarla a medias).
fn save_items(file: &std::path::Path, items: &[QueuedItem]) -> std::io::Result<()> {
    if items.is_empty() {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(items)?)?;
    std::fs::rename(&tmp, file)
}

fn preview(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= PREVIEW_CHARS {
        return text.to_owned();
    }
    let cut: String = text.chars().take(PREVIEW_CHARS - 1).collect();
    format!("{cut}…")
}

fn origin_of(author: &Author) -> QueueOrigin {
    match author {
        Author::Human => QueueOrigin::Human,
        Author::Bot { .. } => QueueOrigin::Bot,
        Author::System => QueueOrigin::System,
    }
}

/// Quita del mapa el turno dirigible al acabar el turno.
pub(super) struct SteerGuard<'a> {
    hub: &'a Hub,
    bot_id: BotId,
    turn: TurnId,
}

impl Drop for SteerGuard<'_> {
    fn drop(&mut self) {
        let mut slots = lock(&self.hub.busy.steer);
        if slots.get(&self.bot_id).is_some_and(|s| s.turn == self.turn) {
            slots.remove(&self.bot_id);
        }
        drop(slots);
        // Un turno cancelado no recoge sus mensajes dirigidos.
        self.hub.busy.take_directed_messages(self.turn);
    }
}

impl Hub {
    pub(super) fn task_message_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        lock(&self.busy.task_message_gate)
    }

    pub(super) fn has_pending_message(&self, bot_id: BotId, task_id: TaskId) -> bool {
        self.busy.has_pending_message(bot_id, task_id)
    }

    fn register_orientation(
        &self,
        turn: TurnId,
        text: String,
    ) -> Option<(SteerRequest, PendingOrientation)> {
        let mut turns = lock(&self.turns);
        let entry = turns.get_mut(&turn)?;
        if self.is_draining() || *entry.status.borrow() != TurnStatus::Running {
            return None;
        }
        let (ack, rx) = tokio::sync::oneshot::channel();
        let pending = Arc::new(OrientationReceiver::new(rx, &self.busy.orientation_writes));
        entry.orientations.retain(|ack| ack.strong_count() > 0);
        entry.orientations.push(Arc::downgrade(&pending));
        Some((SteerRequest { text, ack }, pending))
    }

    pub(super) async fn drain_orientations(&self) {
        // El indicador de apagado ya impide registrar nuevos acuses.
        for entry in lock(&self.turns).values_mut() {
            for ack in entry.orientations.drain(..).filter_map(|ack| ack.upgrade()) {
                ack.close();
            }
        }
        let mut writes = self.busy.orientation_writes.subscribe();
        if tokio::time::timeout(super::CANCEL_WAIT, writes.wait_for(|count| *count == 0))
            .await
            .is_err()
        {
            tracing::warn!("se agotó el plazo para guardar las indicaciones confirmadas");
        }
    }

    pub(super) fn track_chat_reply(&self, turn_id: TurnId, channel_id: ChannelId) {
        if let Some(turn) = lock(&self.turns).get_mut(&turn_id) {
            turn.reply_channel = Some(channel_id);
        }
    }

    pub(super) fn active_replies(&self, channel_id: ChannelId) -> Vec<omabot_proto::ActiveReply> {
        let mut replies: Vec<_> = lock(&self.turns)
            .iter()
            .filter(|(_, turn)| {
                turn.reply_channel == Some(channel_id)
                    && *turn.status.borrow() == TurnStatus::Running
                    && !*turn.cancel.borrow()
            })
            .map(|(&turn_id, turn)| omabot_proto::ActiveReply {
                bot_id: turn.bot_id,
                turn_id,
            })
            .collect();
        replies.sort_by_key(|reply| reply.turn_id);
        replies
    }
    // ───────────────────────────── Cerrojo y orden ─────────────────────────────

    /// ¿Está ocupado el bot? Tiene un turno sin terminar, algo en cola o su cerrojo cogido
    /// (p. ej. con la sesión en la terminal, #313).
    pub(super) fn bot_busy(&self, bot_id: BotId) -> bool {
        lock(&self.turns)
            .values()
            .any(|t| t.bot_id == bot_id && !t.status.borrow().is_finished())
            || !self.busy.waiting(bot_id).is_empty()
            || lock(&self.busy.items).iter().any(|i| i.bot_id == bot_id)
            || lock(&self.bot_turns)
                .get(&bot_id)
                .is_some_and(|m| m.try_lock().is_err())
    }

    /// Cerrojo del turno de `prompt` para `bot_id`, respetando el orden de la cola: si no
    /// espera nadie y está libre, al momento; si no, en su sitio. `None` si se cancela antes.
    pub(super) async fn turn_slot(
        &self,
        bot_id: BotId,
        channel_id: ChannelId,
        reply_id: TurnId,
        prompt: &Message,
        cancel: &mut watch::Receiver<bool>,
    ) -> Option<OwnedMutexGuard<()>> {
        let turn_lock = lock(&self.bot_turns).entry(bot_id).or_default().clone();
        if self.busy.waiting(bot_id).is_empty()
            && let Ok(guard) = turn_lock.try_lock_owned()
        {
            return Some(guard);
        }
        let origin = if self.turn_origin(reply_id) == Some(TurnOrigin::Api) {
            QueueOrigin::Api
        } else {
            origin_of(&prompt.author)
        };
        let rank = if origin == QueueOrigin::Human {
            Rank::Human
        } else {
            Rank::Other
        };
        let seq = self.turn_seq(reply_id);
        {
            let _gate = self.task_message_gate();
            self.busy.join(
                bot_id,
                Waiter {
                    key: reply_id,
                    persistent: false,
                    rank,
                    seq,
                    channel_id,
                    task_id: self.bound_turn_task(reply_id).unwrap_or_else(|| {
                        self.pick_turn_task(
                            bot_id,
                            &super::turn_root::TurnHint {
                                author: &prompt.author,
                                origin: self.turn_origin(reply_id),
                                direct: self.is_direct_channel(bot_id, channel_id),
                                text: &prompt.text,
                                in_reply_to: prompt.in_reply_to,
                            },
                        )
                    }),
                    origin,
                    preview: preview(&prompt.text),
                    created_at_ms: now_ms(),
                },
            );
        }
        self.emit_queue(bot_id);
        self.acquire_turn(bot_id, reply_id, cancel, false)
            .await
            .map(|(guard, _)| guard)
    }

    /// Espera a que `key` sea el primero de la cola de `bot_id` y coge el cerrojo. Si llega
    /// algo con más prioridad mientras espera el cerrojo, le cede el sitio. Devuelve `None` si
    /// se cancela (`cancel`) o si lo quitan de la cola.
    async fn acquire_turn(
        &self,
        bot_id: BotId,
        key: Uuid,
        cancel: &mut watch::Receiver<bool>,
        persistent: bool,
    ) -> Option<(OwnedMutexGuard<()>, Arc<()>)> {
        let turn_lock = lock(&self.bot_turns).entry(bot_id).or_default().clone();
        loop {
            let mut changed = self.busy.changed.subscribe();
            // Mientras se actualiza, solo compiten los turnos ya aceptados
            // que no se pueden recuperar desde queue.json.
            let updating = self.update.blocked();
            let frozen = persistent && updating;
            let first = !frozen && self.busy.position(bot_id, key, updating)? == 0;
            let got = tokio::select! {
                biased;
                () = cancel_requested(cancel) => None,
                guard = turn_lock.clone().lock_owned(), if first => Some(Some(guard)),
                _ = self.update.wait(), if frozen => Some(None),
                _ = changed.changed() => Some(None),
            };
            match got {
                None => {
                    if self.busy.leave(bot_id, key) {
                        self.emit_queue(bot_id);
                    }
                    return None;
                }
                Some(Some(guard)) => {
                    let admission = if persistent {
                        // La preparación pudo empezar al adquirir el cerrojo.
                        let Ok(admission) = self.update.admit() else {
                            continue;
                        };
                        admission
                    } else {
                        self.update.track()
                    };
                    // El grupo pudo absorberlo justo antes de soltar el cerrojo.
                    if !self.busy.leave(bot_id, key) {
                        return None;
                    }
                    self.emit_queue(bot_id);
                    return Some((guard, admission));
                }
                Some(None) => {}
            }
        }
    }

    // ───────────────────────────── Mensajes a un bot ocupado ─────────────────────────────

    fn interrupt_previous(&self, bot: BotId, previous: Option<TurnId>) -> Result<bool, Failure> {
        let Some(previous) = previous else {
            return Ok(false);
        };
        let _registration = lock(&self.quiet.recovery);
        let cancelled = self.signal_cancel(true, |id, t| {
            id == previous && t.bot_id == bot && *t.status.borrow() == TurnStatus::Running
        });
        self.discard_queued_notices(bot, &cancelled)?;
        Ok(!cancelled.is_empty())
    }

    /// Mensaje de la persona a `bot`, que está ocupado: parar, dirigir, encolar o interrumpir
    /// (ver el módulo). `None` si el bot no está ocupado y el mensaje sigue el camino normal.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn accept_busy(
        &self,
        bot: &Bot,
        channel: &Channel,
        text: &str,
        attachments: &[Attachment],
        mode: SendMode,
        context: &super::SendContext,
        updating: bool,
    ) -> Result<Option<(Reply, After)>, Failure> {
        // Apagándose, todo espera en la cola: el siguiente arranque lo atiende.
        if !updating && !self.bot_busy(bot.id) && !self.is_draining() {
            return Ok(None);
        }
        let mut note = None;
        if !updating && mode == SendMode::Steer {
            let steered = match self.steers_elsewhere(bot, text, context) {
                Some(why) => Err(why),
                None => {
                    self.steer(bot, channel, text, attachments, context.in_reply_to, None)
                        .await?
                }
            };
            match steered {
                Ok((message_id, turn)) => {
                    return Ok(Some((
                        Reply::MessageAccepted {
                            message_id,
                            channel_id: channel.id,
                            bot_id: bot.id,
                            reply_id: turn,
                            responders: Vec::new(),
                            delivery: Delivery::Steered,
                            note: None,
                        },
                        After::Nothing,
                    )));
                }
                Err(why) => note = Some(format!("{why}: va a la cola")),
            }
        }
        let urgent = !updating && mode == SendMode::Interrupt;
        // enqueue puede arrancar el mensaje nuevo antes de devolver el control.
        let previous = if urgent {
            self.current_turn(bot.id)
        } else {
            None
        };
        let item = self.enqueue(bot, channel, text, attachments, urgent, context)?;
        if urgent {
            note = match self.interrupt_previous(bot.id, previous) {
                Ok(true) => None,
                Ok(false) => Some(format!(
                    "{} no tenía un turno en marcha: tu mensaje va el primero de la cola",
                    bot.name
                )),
                Err((_, reason)) => Some(format!(
                    "Mensaje aceptado. No se pudo confirmar la interrupción anterior. {reason}"
                )),
            };
        }
        Ok(Some((
            Reply::MessageAccepted {
                message_id: item.message_id,
                channel_id: channel.id,
                bot_id: bot.id,
                reply_id: item.id,
                responders: Vec::new(),
                delivery: Delivery::Queued,
                note,
            },
            After::Nothing,
        )))
    }

    /// Mete el mensaje en el turno en curso del bot. `Ok(Err(motivo))` si no se puede.
    /// Variante estricta del botón de escritorio. Permisos del socket como
    /// SendMessage, sin pasar por la resolución de menciones ni por la cola.
    pub(super) async fn orient_turn(
        &self,
        channel_id: ChannelId,
        bot_id: BotId,
        turn_id: TurnId,
        text: &str,
        in_reply_to: Option<MessageId>,
    ) -> Result<Reply, Failure> {
        if text.len() > MAX_MESSAGE_TEXT {
            return Err((
                ErrorCode::MessageTooLarge,
                format!("el mensaje ocupa más de {} KiB", MAX_MESSAGE_TEXT / 1024),
            ));
        }
        if text.trim().is_empty() {
            return Err(bad("mensaje vacío"));
        }
        let channel = self
            .dbx(|s| s.find_channel(&channel_id.to_string()))?
            .ok_or_else(|| not_found("no existe el canal"))?;
        if channel.archived {
            return Err(bad("el canal está archivado"));
        }
        let bot = if channel.bot_id == Some(bot_id) {
            self.dbx(|s| s.get_bot(bot_id))?
        } else if channel.bot_id.is_none() && !channel.reply_mode.is_group() {
            self.channel_members(&channel)?
                .into_iter()
                .find(|bot| bot.id == bot_id)
        } else {
            None
        }
        .ok_or_else(|| {
            (
                ErrorCode::Conflict,
                "el bot no puede orientarse en este canal".into(),
            )
        })?;
        self.check_reply_target(channel_id, in_reply_to)?;
        let context = super::SendContext {
            in_reply_to,
            ..Default::default()
        };
        if let Some(why) = self.steers_elsewhere(&bot, text, &context) {
            return Err((ErrorCode::Conflict, why));
        }
        let (message_id, reply_id) = self
            .steer(&bot, &channel, text, &[], in_reply_to, Some(turn_id))
            .await?
            .map_err(|why| (ErrorCode::Conflict, why))?;
        Ok(Reply::MessageAccepted {
            message_id,
            channel_id,
            bot_id,
            reply_id,
            responders: Vec::new(),
            delivery: Delivery::Steered,
            note: None,
        })
    }

    /// Por qué no se puede meter un mensaje en el turno en curso: habla de otra tarea y ese turno
    /// no puede escribir en ella (#1643).
    fn steers_elsewhere(
        &self,
        bot: &Bot,
        text: &str,
        context: &super::SendContext,
    ) -> Option<String> {
        let current = self.steer_task(bot.id)?;
        let task = match context.task {
            Some(id) => self.assigned_open_task(bot.id, id),
            None => self.mentioned_task(bot.id, text, context.in_reply_to),
        }?;
        (current != Some(task.id)).then(|| {
            format!(
                "el turno en curso de {} no trabaja en «{}»",
                bot.name, task.title
            )
        })
    }

    /// Tarea del turno en curso, si hay uno que se pueda dirigir.
    pub(super) fn steer_task(&self, bot: BotId) -> Option<Option<TaskId>> {
        let turn = lock(&self.busy.steer).get(&bot).map(|s| s.turn)?;
        self.bound_turn_task(turn)
    }

    async fn steer(
        &self,
        bot: &Bot,
        channel: &Channel,
        text: &str,
        attachments: &[Attachment],
        in_reply_to: Option<MessageId>,
        expected_turn: Option<TurnId>,
    ) -> Result<Result<(MessageId, TurnId), String>, Failure> {
        if !attachments.is_empty() {
            return Ok(Err(
                "los adjuntos no se pueden meter en el turno en curso".into()
            ));
        }
        let slot = lock(&self.busy.steer).get(&bot.id).cloned();
        let Some(slot) = slot else {
            let running = lock(&self.turns)
                .values()
                .any(|t| t.bot_id == bot.id && *t.status.borrow() == TurnStatus::Running);
            return Ok(Err(if running {
                format!(
                    "el motor de {} ({}) no admite dirigir el turno en curso",
                    bot.name,
                    self.resolve_engine(&bot.engine)
                )
            } else {
                format!("{} no tiene un turno en marcha que dirigir", bot.name)
            }));
        };
        if slot.channel_id != channel.id {
            return Ok(Err(format!(
                "el turno en curso de {} es de otro canal",
                bot.name
            )));
        }
        if let Some(expected) = expected_turn
            && (slot.turn != expected
                || !lock(&self.turns)
                    .get(&expected)
                    .is_some_and(|turn| *turn.status.borrow() == TurnStatus::Running))
        {
            return Ok(Err(
                "el turno que querías orientar ya no está en marcha".into()
            ));
        }
        // Al motor, con a qué responde (#382); al historial, tal cual.
        self.inherit_quoted_order(in_reply_to, slot.turn);
        let steered = self.redact(&self.with_reply_context(bot.id, in_reply_to, text));
        let message = || Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::Human,
            text: text.to_owned(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        if expected_turn.is_some() {
            let Some((request, pending)) = self.register_orientation(slot.turn, steered) else {
                return Ok(Err(
                    "el turno que querías orientar ya no está en marcha".into()
                ));
            };
            return match confirm_orientation(&slot.steerer, request, pending.clone(), STEER_WAIT)
                .await
            {
                OrientationAck::Confirmed(true) => {
                    let id = self.save_orientation(message(), slot.turn)?;
                    Ok(Ok((id, slot.turn)))
                }
                OrientationAck::Confirmed(false) => {
                    Ok(Err(format!("el turno de {} estaba acabando", bot.name)))
                }
                OrientationAck::Unconfirmed(ack) => {
                    if let Some(ack) = ack {
                        self.keep_late_orientation(ack, message(), slot.turn);
                    }
                    Err((
                        ErrorCode::Engine,
                        "entrega sin confirmar: puede haber llegado al motor. Comprueba el turno antes de repetirla".into(),
                    ))
                }
            };
        }
        let accepted = tokio::time::timeout(STEER_WAIT, slot.steerer.steer(steered))
            .await
            .unwrap_or(false);
        if !accepted {
            return Ok(Err(format!("el turno de {} estaba acabando", bot.name)));
        }
        let id = self.save_orientation(message(), slot.turn)?;
        Ok(Ok((id, slot.turn)))
    }

    fn save_orientation(&self, msg: Message, turn: TurnId) -> Result<MessageId, Failure> {
        self.dbx(|s| s.insert_message(&msg))?;
        self.busy.add_directed_message(turn, msg.id);
        // El mensaje ya está guardado y entregado: sin este enlace, la respuesta sigue siendo válida.
        if let Err((_, error)) = self.dbx(|s| s.add_reply_target(turn, msg.id)) {
            tracing::warn!(%turn, %error, "no se pudo enlazar el mensaje con su respuesta");
        }
        tracing::info!(%turn, "mensaje metido en el turno en curso");
        let id = msg.id;
        self.emit(Event::MessageCreated { message: msg });
        Ok(id)
    }

    fn keep_late_orientation(
        &self,
        ack: PendingOrientation,
        msg: Message,
        turn: TurnId,
    ) -> tokio::task::JoinHandle<()> {
        let hub = self.me.get().cloned();
        // El receptor ocupa un guardado en el drenaje, sin retener el hub.
        tokio::spawn(async move {
            if matches!(orientation_result(&ack).await, Ok(true))
                && let Some(hub) = hub.and_then(|hub| hub.upgrade())
                && hub.save_orientation(msg, turn).is_err()
            {
                tracing::warn!(%turn, "no se pudo guardar una indicación confirmada tarde");
            }
        })
    }

    /// Guarda un mensaje de la persona en la cola del bot y lanza su espera.
    fn enqueue(
        &self,
        bot: &Bot,
        channel: &Channel,
        text: &str,
        attachments: &[Attachment],
        urgent: bool,
        context: &super::SendContext,
    ) -> Result<QueuedItem, Failure> {
        let _queue_gate = self.task_message_gate();
        if self.busy.items_of(bot.id).len() >= MAX_QUEUED_PER_BOT {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "la cola de {} está llena ({MAX_QUEUED_PER_BOT} mensajes): espera o vacíala",
                    bot.name
                ),
            ));
        }
        // El historial va por orden de id: el mensaje antes que su respuesta.
        let message_id = omabot_store::new_id();
        let (task, inherits) = match context.task {
            Some(task) => (Some(task), None),
            None => self.arrival_task(bot.id, channel.id, text, context.in_reply_to, None),
        };
        let item = QueuedItem {
            id: omabot_store::new_id(),
            message_id,
            task,
            inherits,
            bot_id: bot.id,
            channel_id: channel.id,
            text: text.to_owned(),
            attachments: attachments.iter().map(|a| a.id).collect(),
            created_at_ms: now_ms(),
            urgent,
            in_reply_to: context.in_reply_to,
            client_id: context.client_id.clone(),
        };
        // Una aceptación en cola debe sobrevivir incluso a un reinicio inmediato.
        {
            let mut items = lock(&self.busy.items);
            items.push(item.clone());
            if let Err(e) = save_items(&self.busy.file, &items) {
                items.pop();
                return Err((
                    ErrorCode::Internal,
                    format!("no se pudo guardar la cola: {e}"),
                ));
            }
        }
        self.start_queued_under_gate(&item)?;
        self.emit_queue(bot.id);
        Ok(item)
    }

    /// Pone en su sitio de la cola un mensaje de la persona y lanza la tarea que lo atiende.
    fn start_queued(&self, item: &QueuedItem) -> Result<(), Failure> {
        let _queue_gate = self.task_message_gate();
        self.start_queued_under_gate(item)
    }

    fn start_queued_under_gate(&self, item: &QueuedItem) -> Result<(), Failure> {
        let hub = self.arc()?;
        // Apagándose: se queda en `queue.json` para el siguiente arranque.
        if self.is_draining() {
            return Ok(());
        }
        // Su turno existe desde ya (en cola): se puede esperar, cancelar y contar como los
        // demás.
        let id = self.new_turn_with_id(item.bot_id, item.id, None);
        let seq = self.turn_seq(id);
        self.busy.join(
            item.bot_id,
            Waiter {
                key: item.id,
                persistent: true,
                rank: if item.urgent {
                    Rank::Urgent
                } else {
                    Rank::Human
                },
                seq,
                channel_id: item.channel_id,
                task_id: self.queued_task(item),
                origin: QueueOrigin::Human,
                preview: String::new(),
                created_at_ms: item.created_at_ms,
            },
        );
        tokio::spawn(hub.run_queued(id));
        Ok(())
    }

    fn is_direct_channel(&self, bot_id: BotId, channel_id: ChannelId) -> bool {
        self.db(|s| s.get_bot(bot_id))
            .ok()
            .flatten()
            .is_some_and(|b| b.channel_id == Some(channel_id))
    }

    /// Tarea de la que habla un mensaje al llegar a la cola: la que nombra o a la que responde; si
    /// no, la del que llegó antes y aún espera («y esto también»), y el primero, la que le tocaría
    /// ahora. Se decide al llegar: lo que pase mientras espera no cambia de qué hablaba. `edited`:
    /// el mensaje que ya estaba en la cola, si lo que cambia es su texto. Devuelve también de qué
    /// mensaje la hereda.
    fn arrival_task(
        &self,
        bot_id: BotId,
        channel_id: ChannelId,
        text: &str,
        in_reply_to: Option<MessageId>,
        edited: Option<Uuid>,
    ) -> (Option<TaskId>, Option<Uuid>) {
        if let Some(task) = self.mentioned_task(bot_id, text, in_reply_to) {
            return (Some(task.id), None);
        }
        let before = self
            .busy
            .items_of(bot_id)
            .into_iter()
            .filter(|i| i.channel_id == channel_id && edited.is_none_or(|e| i.id < e))
            .max_by_key(|i| i.id);
        match before {
            Some(item) => (self.queued_task(&item), Some(item.id)),
            None => (
                self.pick_person_task(bot_id, channel_id, text, in_reply_to),
                None,
            ),
        }
    }

    fn pick_person_task(
        &self,
        bot_id: BotId,
        channel_id: ChannelId,
        text: &str,
        in_reply_to: Option<MessageId>,
    ) -> Option<TaskId> {
        self.pick_turn_task(
            bot_id,
            &super::turn_root::TurnHint {
                author: &Author::Human,
                origin: Some(TurnOrigin::Person),
                direct: self.is_direct_channel(bot_id, channel_id),
                text,
                in_reply_to,
            },
        )
    }

    /// Tarea en la que se abre un mensaje en cola: la que tenía al llegar o, si ya se cerró, la
    /// que le toque ahora (#1643).
    fn queued_task(&self, item: &QueuedItem) -> Option<TaskId> {
        item.task
            .and_then(|t| self.usable_task(item.bot_id, t))
            .or_else(|| {
                self.pick_person_task(item.bot_id, item.channel_id, &item.text, item.in_reply_to)
            })
    }

    /// Orden de alta del turno `id`.
    fn turn_seq(&self, id: TurnId) -> u64 {
        lock(&self.turns)
            .get(&id)
            .map_or_else(|| self.busy.next_seq(), |t| t.seq)
    }

    /// Atiende un mensaje de la persona en cola cuando le toca: lo guarda en el historial,
    /// junto con los demás que esperan al mismo bot en el mismo canal, y lanza el turno.
    async fn run_queued(self: Arc<Self>, id: Uuid) {
        let (Some(item), Some(mut cancel)) = (self.busy.item(id), self.cancel_signal(id)) else {
            return;
        };
        let guard = self.acquire_turn(item.bot_id, id, &mut cancel, true).await;
        let Some((guard, _admission)) = guard.filter(|_| !self.is_draining()) else {
            if !*cancel.borrow() && !self.is_draining() {
                // Juntado con otro mensaje: su turno acaba como el de ese.
                return;
            }
            // Quitado de la cola, parado o apagándose. Al apagar, el mensaje sigue en
            // `queue.json` y lo retoma el siguiente arranque.
            if !self.is_draining() {
                self.busy.update_items(|items| items.retain(|i| i.id != id));
                self.emit_queue(item.bot_id);
            }
            self.set_turn(id, TurnStatus::Cancelled);
            return;
        };
        // Los mensajes que esperan se atienden juntos solo si hablan de la misma tarea: cada una
        // tiene su carpeta y su sesión del motor. Los demás conservan su turno (#1643). Se leen
        // ahora: la persona ha podido editarlos mientras esperaban.
        // El cerrojo de la cola evita que los edite a medias.
        let queue_gate = self.task_message_gate();
        let item = self.busy.item(id).unwrap_or(item);
        let task = self.queued_task(&item);
        let together: Vec<Uuid> = self
            .busy
            .items_of(item.bot_id)
            .iter()
            .filter(|i| i.channel_id == item.channel_id && self.queued_task(i) == task)
            .map(|i| i.id)
            .collect();
        let batch = self.busy.update_items(|items| {
            let mut turns = lock(&self.turns);
            let still_queued = |id| {
                turns.get(&id).is_some_and(|t| {
                    *t.status.borrow() == TurnStatus::Queued && !*t.cancel.borrow()
                })
            };
            if !still_queued(id) {
                items.retain(|i| i.id != id);
                return Vec::new();
            }
            let mut batch = Vec::new();
            items.retain(|i| {
                let take = i.id == id
                    || (i.bot_id == item.bot_id
                        && i.channel_id == item.channel_id
                        && together.contains(&i.id)
                        && still_queued(i.id));
                if take {
                    batch.push(i.clone());
                }
                !take
            });
            if batch.len() > 1 {
                for item in &batch {
                    if let Some(t) = turns.get_mut(&item.id) {
                        t.merged_prompt = true;
                    }
                }
            }
            batch
        });
        drop(queue_gate);
        if batch.is_empty() {
            self.emit_queue(item.bot_id);
            self.set_turn(id, TurnStatus::Cancelled);
            return;
        }
        // Responde el turno del último mensaje (su id es posterior al de todos ellos, así la
        // respuesta queda detrás en el historial); los demás acaban igual que ese.
        let mut batch = batch;
        batch.sort_by_key(|i| i.id);
        let turn_id = batch.last().map_or(id, |i| i.id);
        let merged: Vec<TurnId> = batch
            .iter()
            .map(|i| i.id)
            .filter(|m| *m != turn_id)
            .collect();
        let id = turn_id;
        let Some(cancel) = self.cancel_signal(id) else {
            return;
        };
        if id != item.id {
            self.busy.leave(item.bot_id, id);
        }
        for m in &merged {
            self.busy.leave(item.bot_id, *m);
            self.set_turn(*m, TurnStatus::Running);
        }
        self.emit_queue(item.bot_id);
        let finish_merged = |hub: &Self| {
            let status = lock(&hub.turns)
                .get(&id)
                .map(|t| t.status.borrow().clone())
                .unwrap_or(TurnStatus::Cancelled);
            for m in &merged {
                hub.set_turn(*m, status.clone());
            }
        };
        let bot = match self.db(|s| s.get_bot(item.bot_id)) {
            Ok(Some(b)) => b,
            _ => {
                tracing::warn!(bot = %item.bot_id, "cola: el bot ya no existe; se descartan sus mensajes");
                self.set_turn(id, TurnStatus::Cancelled);
                finish_merged(&self);
                return;
            }
        };
        let channel = match self.db(|s| s.find_channel(&item.channel_id.to_string())) {
            Ok(Some(c)) if !c.archived => c,
            _ => {
                tracing::warn!(canal = %item.channel_id, "cola: el canal ya no está; se descartan sus mensajes");
                self.set_turn(id, TurnStatus::Cancelled);
                finish_merged(&self);
                return;
            }
        };
        let mut texts = Vec::new();
        let mut all_attachments = Vec::new();
        let mut last = None;
        let mut saved = Vec::new();
        for it in &batch {
            let attachments: Vec<Attachment> = it
                .attachments
                .iter()
                .filter_map(|a| match self.db(|s| s.get_attachment(*a)) {
                    Ok(Some((a, None))) => Some(a),
                    _ => None,
                })
                .collect();
            let msg = Message {
                id: it.message_id,
                channel_id: channel.id,
                author: Author::Human,
                text: it.text.clone(),
                client_id: it.client_id.clone(),
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: it.in_reply_to,
                replies_to: None,
                created_at_ms: it.created_at_ms,
                attachments: attachments.clone(),
            };
            if let Err(e) = self.db(|s| s.insert_message(&msg)) {
                tracing::error!("cola: no se pudo guardar el mensaje: {e}");
                continue;
            }
            self.emit(Event::MessageCreated {
                message: msg.clone(),
            });
            if !it.text.trim().is_empty() {
                // Cada uno con a qué responde (#382): juntos, el turno no lleva un solo
                // `in_reply_to`.
                texts.push(self.with_reply_context(item.bot_id, it.in_reply_to, it.text.trim()));
            }
            all_attachments.extend(attachments);
            saved.push(msg.id);
            last = Some(msg);
        }
        let Some(last) = last else {
            self.set_turn(
                id,
                TurnStatus::Failed {
                    error: "no se pudo guardar el mensaje".into(),
                },
            );
            finish_merged(&self);
            return;
        };
        let mut text = texts.join("\n\n");
        if batch.iter().any(|i| i.urgent) {
            text = format!("{INTERRUPT_NOTE}\n\n{text}");
        }
        let prompt = Message {
            text,
            attachments: all_attachments,
            in_reply_to: None,
            replies_to: Some(saved),
            ..last
        };
        // Igual que un turno directo: sin origen, lo que lea de fuera no contaminaría el turno.
        self.begin_origin(id, TurnOrigin::Person);
        // Escribir en el canal del propio turno es responder (#1653), también desde la cola.
        self.set_turn_channel(id, prompt.channel_id);
        for it in &batch {
            self.inherit_quoted_order(it.in_reply_to, id);
        }
        // Con varios mensajes juntos, el juez solo vería el último: que pregunte a la persona.
        if batch.len() == 1 {
            self.set_approval_request_message(id, prompt.id);
        }
        let _origin = super::origin::OriginGuard {
            hub: &self,
            turn: id,
        };
        self.track_chat_reply(id, channel.id);
        // La tarea de la que hablaba ya no está abierta para el bot: se dice dónde se atiende.
        if let Some(gone) = item.task.filter(|t| task != Some(*t)) {
            let title = |id: TaskId| {
                self.db(|s| s.get_task(id))
                    .ok()
                    .flatten()
                    .map_or_else(|| "?".to_owned(), |t| t.title)
            };
            let now = task.map_or_else(
                || "fuera de sus tareas".to_owned(),
                |t| format!("en «{}»", title(t)),
            );
            self.post_channel_note(
                &channel,
                &format!(
                    "«{}» dejó de estar disponible mientras tu mensaje esperaba: {} lo atiende \
                     {now}.",
                    title(gone),
                    bot.name
                ),
            );
        }
        self.bind_turn_task(id, task);
        self.clone()
            .run_locked(bot, channel, prompt, id, cancel, guard, Ok(false))
            .await;
        finish_merged(&self);
    }

    /// Al empezar a servir: vuelve a encolar, en su orden, los mensajes de la persona que
    /// esperaban cuando se apagó el daemon.
    pub(crate) fn resume_queue(&self) {
        let items = lock(&self.busy.items).clone();
        if items.is_empty() {
            return;
        }
        tracing::info!(
            mensajes = items.len(),
            "arranque: se retoma la cola de mensajes"
        );
        let mut bots = Vec::new();
        for item in &items {
            if let Err(e) = self.start_queued(item) {
                tracing::warn!("no se pudo retomar un mensaje en cola: {}", e.1);
            }
            if !bots.contains(&item.bot_id) {
                bots.push(item.bot_id);
            }
        }
        for b in bots {
            self.emit_queue(b);
        }
    }

    // ───────────────────────────── Dirigir ─────────────────────────────

    /// Apunta el turno en curso de `bot_id` como dirigible mientras viva el guardián.
    pub(super) fn steerable(
        &self,
        bot_id: BotId,
        turn: TurnId,
        channel_id: ChannelId,
        steerer: Steerer,
    ) -> SteerGuard<'_> {
        lock(&self.busy.steer).insert(
            bot_id,
            SteerSlot {
                turn,
                channel_id,
                steerer,
            },
        );
        SteerGuard {
            hub: self,
            bot_id,
            turn,
        }
    }

    // ───────────────────────────── Ver y tocar la cola ─────────────────────────────

    /// Cola de `bot_id`, en el orden en que se atenderá.
    pub(super) fn queue_of(&self, bot_id: BotId) -> Vec<QueuedMessage> {
        let items: HashMap<Uuid, QueuedItem> = self
            .busy
            .items_of(bot_id)
            .into_iter()
            .map(|i| (i.id, i))
            .collect();
        let mut out: Vec<QueuedMessage> = self
            .busy
            .waiting(bot_id)
            .into_iter()
            .map(|w| match items.get(&w.key) {
                Some(i) => self.view_item(i),
                None => QueuedMessage {
                    id: w.key,
                    bot_id,
                    channel_id: w.channel_id,
                    origin: w.origin,
                    text: w.preview,
                    attachments: vec![],
                    created_at_ms: w.created_at_ms,
                    urgent: false,
                    editable: false,
                    in_reply_to: None,
                },
            })
            .collect();
        // Los que aún no han ocupado su sitio (justo al arrancar), al final.
        for i in items.values() {
            if !out.iter().any(|q| q.id == i.id) {
                out.push(self.view_item(i));
            }
        }
        out
    }

    fn view_item(&self, i: &QueuedItem) -> QueuedMessage {
        QueuedMessage {
            id: i.id,
            bot_id: i.bot_id,
            channel_id: i.channel_id,
            origin: QueueOrigin::Human,
            text: i.text.clone(),
            attachments: i
                .attachments
                .iter()
                .filter_map(|a| match self.db(|s| s.get_attachment(*a)) {
                    Ok(Some((a, _))) => Some(a),
                    _ => None,
                })
                .collect(),
            created_at_ms: i.created_at_ms,
            urgent: i.urgent,
            editable: true,
            in_reply_to: i.in_reply_to,
        }
    }

    /// `list_queue`: la de un bot o la de todos (por bot, en orden).
    pub(super) fn list_queue(&self, bot_id: Option<BotId>) -> Result<Vec<QueuedMessage>, Failure> {
        match bot_id {
            Some(b) => {
                self.dbx(|s| s.get_bot(b))?
                    .ok_or_else(|| not_found(format!("no existe el bot {b}")))?;
                Ok(self.queue_of(b))
            }
            None => {
                let mut bots: Vec<BotId> = lock(&self.busy.waiters).keys().copied().collect();
                for i in lock(&self.busy.items).iter() {
                    if !bots.contains(&i.bot_id) {
                        bots.push(i.bot_id);
                    }
                }
                bots.sort();
                Ok(bots.into_iter().flat_map(|b| self.queue_of(b)).collect())
            }
        }
    }

    /// Emite la cola de `bot_id` (`queue_changed`).
    pub(super) fn emit_queue(&self, bot_id: BotId) {
        let items = self.queue_of(bot_id);
        self.emit(Event::QueueChanged { bot_id, items });
    }

    /// `edit_queued`: cambia el texto de un mensaje de la persona en cola.
    pub(super) fn edit_queued(
        &self,
        id: MessageId,
        text: String,
    ) -> Result<Vec<QueuedMessage>, Failure> {
        if text.len() > MAX_MESSAGE_TEXT {
            return Err((
                ErrorCode::MessageTooLarge,
                format!("el mensaje ocupa más de {} KiB", MAX_MESSAGE_TEXT / 1024),
            ));
        }
        let _queue_gate = self.task_message_gate();
        // Con otro texto puede hablar de otra tarea. Si ni antes ni ahora nombra una, sigue igual.
        let moved = self.busy.item(id).and_then(|i| {
            let named = |t: &str| self.mentioned_task(i.bot_id, t, i.in_reply_to).is_some();
            (named(&text) || named(&i.text)).then(|| {
                self.arrival_task(i.bot_id, i.channel_id, &text, i.in_reply_to, Some(i.id))
            })
        });
        let edited = self.busy.update_items(|items| {
            let item = items.iter_mut().find(|i| i.id == id)?;
            if text.trim().is_empty() && item.attachments.is_empty() {
                return Some(Err(bad("mensaje vacío: para quitarlo usa remove_queued")));
            }
            item.text = text;
            let bot_id = item.bot_id;
            if let Some((task, inherits)) = moved {
                (item.task, item.inherits) = (task, inherits);
                // Los que la heredaron de él, directamente o no, van detrás en la lista.
                let mut from = vec![id];
                for i in items.iter_mut() {
                    if i.inherits.is_some_and(|p| from.contains(&p)) {
                        i.task = task;
                        from.push(i.id);
                    }
                }
            }
            Some(Ok(bot_id))
        });
        let bot_id = match edited {
            Some(r) => r?,
            None if self.waiter_bot(id).is_some() => {
                return Err(bad("solo se pueden editar los mensajes de la persona"));
            }
            None => return Err(not_found(format!("no hay nada en cola con el id {id}"))),
        };
        self.emit_queue(bot_id);
        Ok(self.queue_of(bot_id))
    }

    /// `remove_queued`: quita un mensaje de la persona o cancela un turno que espera.
    pub(super) fn remove_queued(&self, id: MessageId) -> Result<Vec<QueuedMessage>, Failure> {
        let _gate = self.task_message_gate();
        let registration = lock(&self.quiet.recovery);
        let Some(bot_id) = self.busy_item_bot(id).or_else(|| self.waiter_bot(id)) else {
            return Err(not_found(format!("no hay nada en cola con el id {id}")));
        };
        {
            let removed = self.busy.remove_items(bot_id, |key| key == id)?;
            let cancelled = self.signal_cancel(true, |t, _| t == id);
            self.finish_removed_items(bot_id, removed);
            self.discard_queued_notices(bot_id, &cancelled)?;
        }
        drop(registration);
        Ok(self
            .queue_of(bot_id)
            .into_iter()
            .filter(|q| q.id != id)
            .collect())
    }

    /// `send_queued_now`: adelanta un mensaje de la persona y para el turno en curso.
    pub(super) fn send_queued_now(&self, id: MessageId) -> Result<Vec<QueuedMessage>, Failure> {
        // Con la lista de mensajes tomada, `run_queued` no puede sacarlo a la vez: el turno que
        // se para es siempre el anterior, nunca el que lleva este mensaje.
        let registration = lock(&self.quiet.recovery);
        let promoted = self.busy.update_items(|items| {
            let item = items.iter_mut().find(|i| i.id == id)?;
            item.urgent = true;
            let bot_id = item.bot_id;
            self.busy.promote(bot_id, id);
            let cancelled = self.signal_cancel(true, |_, t| {
                t.bot_id == bot_id && *t.status.borrow() == TurnStatus::Running
            });
            Some((bot_id, cancelled))
        });
        let Some((bot_id, cancelled)) = promoted else {
            return Err(if self.waiter_bot(id).is_some() {
                bad("solo se pueden adelantar los mensajes de la persona")
            } else {
                not_found(format!("no hay nada en cola con el id {id}"))
            });
        };
        self.discard_queued_notices(bot_id, &cancelled)?;
        drop(registration);
        self.emit_queue(bot_id);
        Ok(self.queue_of(bot_id))
    }

    // El ejecutor puede no haber leído aún su mensaje cuando se retira.
    pub(super) fn finish_removed_items(&self, bot: BotId, removed: Vec<Uuid>) {
        if removed.is_empty() {
            return;
        }
        for id in removed {
            self.busy.leave(bot, id);
            self.set_turn(id, TurnStatus::Cancelled);
        }
        self.emit_queue(bot);
    }

    /// `clear_queue`: vacía la cola del bot (su turno en curso sigue).
    pub(super) fn clear_queue(&self, bot_id: BotId) -> Result<Vec<QueuedMessage>, Failure> {
        self.dbx(|s| s.get_bot(bot_id))?
            .ok_or_else(|| not_found(format!("no existe el bot {bot_id}")))?;
        let _gate = self.task_message_gate();
        let _registration = lock(&self.quiet.recovery);
        let removed = self.busy.remove_items(bot_id, |_| true)?;
        let cancelled = self.signal_cancel(true, |_, t| {
            t.bot_id == bot_id && *t.status.borrow() == TurnStatus::Queued
        });
        self.finish_removed_items(bot_id, removed);
        self.discard_queued_notices(bot_id, &cancelled)?;
        Ok(Vec::new())
    }

    /// Bot de quien espera con el id `key`, si espera.
    fn waiter_bot(&self, key: Uuid) -> Option<BotId> {
        lock(&self.busy.waiters)
            .iter()
            .find(|(_, l)| l.iter().any(|w| w.key == key))
            .map(|(b, _)| *b)
    }

    /// Bot del mensaje de la persona en cola con el id `id`, si lo hay.
    pub(super) fn busy_item_bot(&self, id: Uuid) -> Option<BotId> {
        self.busy.item(id).map(|i| i.bot_id)
    }

    /// ¿Está el adjunto en un mensaje en cola?
    pub(super) fn attachment_queued(&self, id: AttachmentId) -> bool {
        self.busy.attachment_ids().contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_engines::FakeEngine;
    use omabot_proto::Request;

    async fn confirm_test_orientation(steerer: &Steerer, text: &str) -> OrientationAck {
        let (ack, rx) = tokio::sync::oneshot::channel();
        confirm_orientation(
            steerer,
            SteerRequest {
                text: text.into(),
                ack,
            },
            Arc::new(OrientationReceiver::new(rx, &watch::channel(0).0)),
            STEER_WAIT,
        )
        .await
    }

    #[tokio::test]
    async fn orient_late_ack_is_not_a_confirmed_rejection() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let turn = hub.new_turn_with_id(bot.id, Uuid::now_v7(), None);
        hub.set_turn(turn, TurnStatus::Running);
        let (_, mut stream) = omabot_engines::EngineStream::channel();
        let mut engine = stream.steering();
        let steerer = stream.steerer().unwrap();
        let (queued, pending) = hub.register_orientation(turn, "indicación".into()).unwrap();
        let (result, request) = tokio::join!(
            confirm_orientation(&steerer, queued, pending, Duration::from_millis(30)),
            engine.recv(),
        );
        let OrientationAck::Unconfirmed(Some(ack)) = result else {
            panic!("se esperaba un acuse todavía pendiente");
        };
        let request = request.unwrap();
        assert_eq!(request.text, "indicación");
        let msg = Message {
            id: Uuid::now_v7(),
            channel_id: bot.channel_id.unwrap(),
            author: Author::Human,
            text: request.text,
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let mut events = hub.events_for_tests();
        let expected = msg.clone();
        let pending = hub.keep_late_orientation(ack, msg, turn);
        assert!(human_texts(&hub, &bot).is_empty());
        request.ack.send(true).unwrap();
        hub.set_turn(
            turn,
            TurnStatus::Done {
                text: String::new(),
            },
        );
        pending.await.unwrap();
        assert!(
            hub.busy.take_directed_messages(turn).is_empty(),
            "un turno cerrado no deja nada apuntado"
        );
        assert_eq!(human_texts(&hub, &bot), ["indicación"]);
        assert!(matches!(
            events.try_recv().unwrap().event,
            Event::MessageCreated { message } if message == expected
        ));
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert!(hub.queue_of(bot.id).is_empty());
    }

    #[tokio::test]
    async fn orient_late_rejection_or_lost_ack_leaves_no_message() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let turn = hub.new_turn_with_id(bot.id, Uuid::now_v7(), None);
        hub.set_turn(turn, TurnStatus::Running);
        let mut events = hub.events_for_tests();
        for rejected in [true, false] {
            let (request, ack) = hub
                .register_orientation(turn, "sin confirmar".into())
                .unwrap();
            let msg = Message {
                id: Uuid::now_v7(),
                channel_id: bot.channel_id.unwrap(),
                author: Author::Human,
                text: "sin confirmar".into(),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: now_ms(),
                attachments: vec![],
            };
            let pending = hub.keep_late_orientation(ack, msg, turn);
            if rejected {
                request.ack.send(false).unwrap();
            } else {
                drop(request);
            }
            pending.await.unwrap();
            assert!(human_texts(&hub, &bot).is_empty());
            assert!(matches!(
                events.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ));
        }
    }

    #[tokio::test]
    async fn orient_pending_ack_exits_when_turn_finishes_without_confirmation() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let turn = hub.new_turn_with_id(bot.id, Uuid::now_v7(), None);
        hub.set_turn(turn, TurnStatus::Running);
        let (request, ack) = hub
            .register_orientation(turn, "sin confirmar".into())
            .unwrap();
        let msg = Message {
            id: Uuid::now_v7(),
            channel_id: bot.channel_id.unwrap(),
            author: Author::Human,
            text: "sin confirmar".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let mut events = hub.events_for_tests();
        let pending = hub.keep_late_orientation(ack, msg, turn);
        hub.set_turn(turn, TurnStatus::Cancelled);
        assert!(request.ack.send(true).is_err());
        tokio::time::timeout(STEER_WAIT, pending)
            .await
            .unwrap()
            .unwrap();
        assert!(human_texts(&hub, &bot).is_empty());
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_drains_the_confirmed_orientation() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let finished = hub.new_turn_with_id(bot.id, Uuid::now_v7(), None);
        hub.set_turn(finished, TurnStatus::Running);
        let mut events = hub.events_for_tests();
        let start = |turn, text: &str| {
            let (request, ack) = hub.register_orientation(turn, text.into()).unwrap();
            let msg = Message {
                id: Uuid::now_v7(),
                channel_id: bot.channel_id.unwrap(),
                author: Author::Human,
                text: text.into(),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: now_ms(),
                attachments: vec![],
            };
            (request.ack, hub.keep_late_orientation(ack, msg, turn))
        };
        let (confirmed, saved) = start(finished, "confirmada");
        confirmed.send(true).unwrap();
        hub.set_turn(
            finished,
            TurnStatus::Done {
                text: String::new(),
            },
        );
        assert!(human_texts(&hub, &bot).is_empty());

        hub.shutdown().await;

        assert!(saved.is_finished());
        assert_eq!(human_texts(&hub, &bot), ["confirmada"]);
        assert!(matches!(
            events.try_recv().unwrap().event,
            Event::MessageCreated { message } if message.text == "confirmada"
        ));
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_closes_the_ack_of_a_turn_that_never_finishes() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let stuck = hub.new_turn_with_id(bot.id, Uuid::now_v7(), None);
        hub.set_turn(stuck, TurnStatus::Running);
        let (request, ack) = hub.register_orientation(stuck, "sin acuse".into()).unwrap();
        let msg = Message {
            id: Uuid::now_v7(),
            channel_id: bot.channel_id.unwrap(),
            author: Author::Human,
            text: request.text,
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let discarded = hub.keep_late_orientation(ack, msg, stuck);

        hub.shutdown().await;

        assert!(discarded.is_finished());
        assert!(request.ack.send(true).is_err());
        assert!(human_texts(&hub, &bot).is_empty());
    }

    #[tokio::test]
    async fn orient_distinguishes_turn_close_before_and_after_delivery() {
        let (_, mut stream) = omabot_engines::EngineStream::channel();
        let engine = stream.steering();
        let steerer = stream.steerer().unwrap();
        drop(engine);
        assert!(matches!(
            confirm_test_orientation(&steerer, "no entregada").await,
            OrientationAck::Confirmed(false)
        ));

        let (_, mut stream) = omabot_engines::EngineStream::channel();
        let mut engine = stream.steering();
        let steerer = stream.steerer().unwrap();
        let (result, ()) = tokio::join!(
            confirm_test_orientation(&steerer, "quizá entregada"),
            async {
                let request = engine.recv().await.unwrap();
                drop(engine);
                drop(request);
            },
        );
        assert!(matches!(result, OrientationAck::Unconfirmed(None)));
    }

    #[tokio::test]
    async fn orient_explicit_rejection_is_confirmed() {
        let (_, mut stream) = omabot_engines::EngineStream::channel();
        let mut engine = stream.steering();
        let steerer = stream.steerer().unwrap();
        let (result, ()) = tokio::join!(confirm_test_orientation(&steerer, "rechazada"), async {
            engine.recv().await.unwrap().ack.send(false).unwrap()
        },);
        assert!(matches!(result, OrientationAck::Confirmed(false)));
    }

    /// Manda `text` al canal directo de `bot` con `mode` y lanza el turno si lo hay.
    async fn send(hub: &Arc<Hub>, bot: &Bot, text: &str, mode: SendMode) -> Reply {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode,
                effort: None,
            })
            .await;
        if let After::RunTurn(job) = after {
            tokio::spawn(hub.clone().run_turn(job));
        }
        reply
    }

    fn accepted(reply: Reply) -> (TurnId, Delivery, Option<String>) {
        match reply {
            Reply::MessageAccepted {
                reply_id,
                delivery,
                note,
                ..
            } => (reply_id, delivery, note),
            other => panic!("{other:?}"),
        }
    }

    async fn until(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "no llega: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn done(hub: &Hub, turn: TurnId) -> String {
        match hub
            .await_turn(turn, Duration::from_secs(5))
            .await
            .unwrap()
            .1
        {
            TurnStatus::Done { text } => text,
            other => panic!("{other:?}"),
        }
    }

    fn human_texts(hub: &Hub, bot: &Bot) -> Vec<String> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::Human)
            .map(|m| m.text)
            .collect()
    }

    /// Bot ocupado en un turno largo del motor falso (`/espera` o `/espera-sordo`).
    async fn busy_bot(hub: &Arc<Hub>, script: &str) -> (Bot, TurnId) {
        let bot = hub.test_bot("Pixel", &[]);
        let (turn, delivery, _) = accepted(send(hub, &bot, script, SendMode::Queue).await);
        assert_eq!(delivery, Delivery::Started);
        until("el turno en marcha", || hub.bot_has_running_turn(bot.id)).await;
        (bot, turn)
    }

    #[tokio::test]
    async fn client_id_reaches_event_and_history() {
        for expected in [Delivery::Started, Delivery::Queued] {
            let hub = Hub::for_tests();
            let bot = if expected == Delivery::Queued {
                busy_bot(&hub, "/espera-sordo 30").await.0
            } else {
                hub.test_bot("Pixel", &[])
            };
            let channel = bot.channel_id.unwrap().to_string();
            let mut events = hub.events_for_tests();
            let (reply, after) = hub
                .handle(Request::SendMessage {
                    channel: channel.clone(),
                    text: "hola".into(),
                    attachments: vec![],
                    mode: SendMode::Queue,
                    in_reply_to: None,
                    client_id: Some("c-prueba".into()),
                    effort: None,
                })
                .await;
            let Reply::MessageAccepted {
                message_id,
                reply_id,
                delivery,
                ..
            } = reply
            else {
                panic!("{reply:?}")
            };
            assert_eq!(delivery, expected);
            if let After::RunTurn(job) = after {
                hub.clone().run_turn(job).await;
            } else {
                hub.handle(Request::SendQueuedNow { id: reply_id }).await;
            }
            done(&hub, reply_id).await;
            let event = std::iter::from_fn(|| events.try_recv().ok())
                .find_map(|e| match e.event {
                    Event::MessageCreated { message } if message.id == message_id => Some(message),
                    _ => None,
                })
                .unwrap();
            assert_eq!(event.client_id.as_deref(), Some("c-prueba"));
            let replay = || {
                hub.logged_events_after(0, 100)
                    .unwrap()
                    .into_iter()
                    .find_map(|e| match e.event {
                        Event::MessageCreated { message } if message.id == message_id => {
                            Some(message)
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            assert_eq!(replay(), event);
            let (history, _) = hub
                .handle(Request::ListMessages {
                    channel,
                    limit: None,
                })
                .await;
            let Reply::Messages { messages, .. } = history else {
                panic!("{history:?}")
            };
            assert!(messages.contains(&event));
            assert!(
                messages
                    .iter()
                    .all(|m| m.id == message_id || m.client_id.is_none())
            );
            hub.clear_sent_for_tests();
            assert_eq!(replay().client_id, None);
            let log = hub.db(|s| s.events_after(0, 100)).unwrap();
            assert!(log.iter().any(|e| matches!(&e.event,
                Event::MessageCreated { message } if message.id == message_id && message.client_id.is_none()
            )));
        }
    }

    #[tokio::test]
    async fn history_recovers_only_running_replies_in_its_channel() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera 30").await;
        let channel = bot.channel_id.unwrap();
        let (reply, _) = hub
            .handle(omabot_proto::Request::ListMessages {
                channel: channel.to_string(),
                limit: None,
            })
            .await;
        let Reply::Messages { active_replies, .. } = reply else {
            panic!("se esperaba el historial");
        };
        assert_eq!(
            active_replies.unwrap(),
            [omabot_proto::ActiveReply {
                bot_id: bot.id,
                turn_id: running,
            }]
        );
        assert!(hub.active_replies(Uuid::now_v7()).is_empty());
        until("dirigible", || lock(&hub.busy.steer).contains_key(&bot.id)).await;
        accepted(send(&hub, &bot, "termina", SendMode::Steer).await);
        done(&hub, running).await;
        assert!(hub.active_replies(channel).is_empty());
    }

    #[tokio::test]
    async fn steering_enters_the_running_turn_without_cancelling_it() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera 30").await;
        until("dirigible", || lock(&hub.busy.steer).contains_key(&bot.id)).await;
        let (reply_id, delivery, note) =
            accepted(send(&hub, &bot, "hazlo en verde", SendMode::Steer).await);
        assert_eq!(
            (reply_id, delivery, note),
            (running, Delivery::Steered, None)
        );
        // El turno sigue (no se cancela) y acaba con lo que se le metió.
        let text = done(&hub, running).await;
        assert_eq!(text, "trabajando. Dirigido: «hazlo en verde».");
        // El mensaje queda en el historial; la cola, vacía.
        assert_eq!(human_texts(&hub, &bot), ["/espera 30", "hazlo en verde"]);
        assert!(hub.queue_of(bot.id).is_empty());
        assert!(!lock(&hub.busy.steer).contains_key(&bot.id));
    }

    #[tokio::test]
    async fn orient_only_delivers_to_the_named_turn_without_fallback() {
        let hub = Hub::for_tests();
        let (bot, first) = busy_bot(&hub, "/espera 30").await;
        let other = hub.test_bot("Otro", &[]);
        until("dirigible", || lock(&hub.busy.steer).contains_key(&bot.id)).await;
        let request = |turn_id, channel_id, bot_id, text: &str| Request::OrientTurn {
            channel_id,
            bot_id,
            turn_id,
            text: text.into(),
            in_reply_to: None,
        };
        let channel = bot.channel_id.unwrap();
        let rejected = |result: (Reply, After)| {
            assert!(matches!(
                result,
                (
                    Reply::Error {
                        code: ErrorCode::Conflict,
                        ..
                    },
                    After::Nothing
                )
            ));
        };
        rejected(
            hub.handle(request(first, channel, other.id, "destino ajeno"))
                .await,
        );
        rejected(
            hub.handle(request(
                first,
                other.channel_id.unwrap(),
                bot.id,
                "canal ajeno",
            ))
            .await,
        );
        let (reply, after) = hub
            .handle(request(first, channel, bot.id, "@Otro hazlo en verde"))
            .await;
        assert!(matches!(after, After::Nothing));
        assert_eq!(accepted(reply), (first, Delivery::Steered, None));
        assert_eq!(
            done(&hub, first).await,
            "trabajando. Dirigido: «@Otro hazlo en verde»."
        );
        rejected(
            hub.handle(request(first, channel, bot.id, "llegó tarde"))
                .await,
        );
        let (second, _, _) = accepted(send(&hub, &bot, "/espera 30", SendMode::Queue).await);
        until("segundo dirigible", || {
            lock(&hub.busy.steer)
                .get(&bot.id)
                .is_some_and(|slot| slot.turn == second)
        })
        .await;
        rejected(
            hub.handle(request(first, channel, bot.id, "turno distinto"))
                .await,
        );
        assert!(hub.queue_of(bot.id).is_empty());
        assert!(hub.queue_of(other.id).is_empty());
        assert_eq!(
            human_texts(&hub, &bot),
            ["/espera 30", "@Otro hazlo en verde", "/espera 30"]
        );
        assert!(human_texts(&hub, &other).is_empty());
        assert_eq!(
            accepted(
                hub.handle(request(second, channel, bot.id, "acaba"))
                    .await
                    .0
            )
            .0,
            second
        );
        let _ = done(&hub, second).await;
    }

    #[tokio::test]
    async fn orient_to_an_engine_without_steer_does_not_queue() {
        let hub = Hub::for_tests();
        let (bot, turn_id) = busy_bot(&hub, "/espera-sordo 30").await;
        let result = hub
            .handle(Request::OrientTurn {
                channel_id: bot.channel_id.unwrap(),
                bot_id: bot.id,
                turn_id,
                text: "indicación".into(),
                in_reply_to: None,
            })
            .await;
        assert!(matches!(
            result,
            (
                Reply::Error {
                    code: ErrorCode::Conflict,
                    ..
                },
                After::Nothing
            )
        ));
        assert!(hub.queue_of(bot.id).is_empty());
        assert_eq!(human_texts(&hub, &bot), ["/espera-sordo 30"]);
    }

    #[tokio::test]
    async fn an_engine_that_cannot_steer_queues_and_says_so() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 30").await;
        let (queued, delivery, note) =
            accepted(send(&hub, &bot, "y además esto", SendMode::Steer).await);
        assert_eq!(delivery, Delivery::Queued);
        let note = note.unwrap();
        assert!(
            note.contains("no admite dirigir") && note.contains("cola"),
            "{note}"
        );
        // Aún no está en el historial: espera en la cola, editable.
        assert_eq!(human_texts(&hub, &bot), ["/espera-sordo 30"]);
        let queue = hub.queue_of(bot.id);
        assert_eq!(queue.len(), 1);
        assert_eq!(
            (queue[0].id, queue[0].origin, queue[0].editable),
            (queued, QueueOrigin::Human, true)
        );
        assert_eq!(
            hub.await_turn(queued, Duration::from_millis(50))
                .await
                .unwrap()
                .1,
            TurnStatus::Queued
        );
        // «para» no se encola: para el turno al momento (#358); lo tuyo en cola se queda.
        let Reply::Stopped { stop } = send(&hub, &bot, "¡Para!", SendMode::Queue).await else {
            panic!("esperaba Stopped");
        };
        assert_eq!(stop.turn_ids, vec![running]);
        assert_eq!(stop.kept, 1);
        assert_eq!(
            hub.await_turn(running, Duration::from_secs(5))
                .await
                .unwrap()
                .1,
            TurnStatus::Cancelled
        );
        until("cola vacía", || hub.queue_of(bot.id).is_empty()).await;
        assert!(!human_texts(&hub, &bot).iter().any(|t| t.contains("Para")));
        assert!(matches!(
            hub.await_turn(queued, Duration::from_secs(5))
                .await
                .unwrap()
                .1,
            TurnStatus::Done { .. }
        ));
        assert!(!hub.bot_busy(bot.id));
        // Con el bot libre, «para» tampoco llega al motor: no había nada que parar.
        let Reply::Stopped { stop } = send(&hub, &bot, "para", SendMode::Queue).await else {
            panic!("esperaba Stopped");
        };
        assert!(stop.is_empty());
    }

    #[tokio::test]
    async fn single_message_reply_lists_its_prompt() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let (reply_id, _, _) = accepted(send(&hub, &bot, "uno", SendMode::Queue).await);
        done(&hub, reply_id).await;
        let reply = hub.db(|s| s.get_message(reply_id)).unwrap().unwrap();
        assert_eq!(reply.replies_to, reply.in_reply_to.map(|id| vec![id]));
        assert_eq!(reply.replies_to.as_ref().map(Vec::len), Some(1));
    }

    #[tokio::test]
    async fn a_queued_message_can_be_sent_now() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 30").await;
        let (first, ..) = accepted(send(&hub, &bot, "primero", SendMode::Queue).await);
        let (second, ..) = accepted(send(&hub, &bot, "segundo", SendMode::Queue).await);
        let (reply, _) = hub.handle(Request::SendQueuedNow { id: second }).await;
        let Reply::Queue { items } = reply else {
            panic!("esperaba la cola: {reply:?}");
        };
        // Puede que el turno ya se lo haya llevado; si sigue, va el primero y marcado.
        if let Some(head) = items.first() {
            assert_eq!((head.id, head.urgent), (second, true));
        }
        assert_eq!(
            hub.await_turn(running, Duration::from_secs(5))
                .await
                .unwrap()
                .1,
            TurnStatus::Cancelled
        );
        let text = done(&hub, second).await;
        assert!(text.contains("segundo"), "{text}");
        // Van en el mismo turno y cada uno entra una sola vez en el historial.
        done(&hub, first).await;
        let texts = human_texts(&hub, &bot);
        for t in ["primero", "segundo"] {
            assert_eq!(texts.iter().filter(|x| *x == t).count(), 1, "{texts:?}");
        }
        // Ya no está en cola: no para nada ni lo repite.
        let (reply, _) = hub.handle(Request::SendQueuedNow { id: second }).await;
        assert!(
            matches!(
                reply,
                Reply::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ),
            "{reply:?}"
        );
    }

    /// Los mensajes que esperaron en la cola corrían sin origen: leer una web no los contaminaba.
    #[tokio::test]
    async fn a_queued_turn_keeps_its_origin_and_can_be_tainted() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 30").await;
        let (queued, ..) = accepted(send(&hub, &bot, "/espera-sordo 30", SendMode::Queue).await);
        // Se para el turno en curso: adelantar el mensaje le antepondría una nota.
        hub.handle(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(running),
        })
        .await;
        let turn = |hub: &Hub| hub.current_turn(bot.id).filter(|t| *t != running);
        until("el turno de la cola", || turn(&hub).is_some()).await;
        let current = turn(&hub).unwrap();
        assert_eq!(current, queued);
        until("con origen", || hub.turn_info(bot.id).origin.is_some()).await;
        assert_eq!(hub.turn_info(bot.id).origin, Some(TurnOrigin::Person));
        assert!(hub.approval_request_text(current).is_some());
        assert!(hub.clean_person_turn(current));

        hub.record_engine_tool(bot.id, "WebFetch", "https://ejemplo.org");
        assert!(hub.turn_info(bot.id).tainted.is_some());
        assert!(!hub.clean_person_turn(current));

        // Al acabar no queda nada apuntado.
        hub.handle(Request::CancelTurn {
            bot_id: Some(bot.id),
            turn_id: None,
        })
        .await;
        until("sin origen", || hub.turn_origin(current).is_none()).await;
    }

    /// «No mires X» y «sigue», juntos: el juez automático no debe decidir viendo solo «sigue».
    #[tokio::test]
    async fn a_burst_is_not_judged_by_its_last_message() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 30").await;
        accepted(send(&hub, &bot, "/espera-sordo 30", SendMode::Queue).await);
        let (last, ..) = accepted(send(&hub, &bot, "sigue", SendMode::Queue).await);
        hub.handle(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(running),
        })
        .await;
        until("los dos juntos", || {
            hub.current_turn(bot.id) == Some(last) && hub.turn_origin(last).is_some()
        })
        .await;
        assert_eq!(hub.turn_origin(last), Some(TurnOrigin::Person));
        assert!(hub.approval_request_text(last).is_none());
        hub.handle(Request::CancelTurn {
            bot_id: Some(bot.id),
            turn_id: None,
        })
        .await;
    }

    #[tokio::test]
    async fn absorbed_waiter_cannot_run_when_the_lock_also_becomes_ready() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let turn_lock = lock(&hub.bot_turns).entry(bot.id).or_default().clone();
        let guard = turn_lock.lock_owned().await;
        hub.post_notice(&bot, "Aviso".into(), false).unwrap();
        let channel = bot.channel_id.unwrap();
        let prompt = hub
            .db(|s| s.recent_messages(channel, 1))
            .unwrap()
            .pop()
            .unwrap();
        let id = hub.new_turn(bot.id);
        let mut cancel = hub.cancel_signal(id).unwrap();
        let waiting = hub.turn_slot(bot.id, channel, id, &prompt, &mut cancel);
        tokio::pin!(waiting);
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("cerrojo ocupado"),
            () = std::future::ready(()) => {}
        }
        assert!(hub.busy.absorb(bot.id, &[id]).contains(&id));
        drop(guard);
        assert!(waiting.await.is_none());
    }

    #[tokio::test]
    async fn queued_team_notices_do_not_silence_a_persons_message() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let turn_lock = lock(&hub.bot_turns).entry(bot.id).or_default().clone();
        let guard = turn_lock.lock_owned().await;
        let a = hub
            .post_notice(&bot, "Aviso de tarea\n[fake] /say NO_REPLY".into(), true)
            .unwrap()
            .unwrap();
        let b = hub
            .post_notice(&bot, "Aviso de PR\n[fake] /say NO_REPLY".into(), true)
            .unwrap()
            .unwrap();
        until("avisos en cola", || hub.queue_of(bot.id).len() == 2).await;
        let (human, delivery, _) =
            accepted(send(&hub, &bot, "/say NO_REPLY", SendMode::Queue).await);
        assert_eq!(delivery, Delivery::Queued);
        let history = || {
            hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 100))
                .unwrap()
        };
        assert_eq!(history().len(), 2, "los avisos ya se ven antes de ejecutar");
        drop(guard);
        assert_eq!(done(&hub, human).await, "NO_REPLY");
        assert_eq!(done(&hub, a).await, "");
        assert_eq!(done(&hub, b).await, "");
        let messages = history();
        assert!(messages.iter().all(|m| m.id != a && m.id != b));
        assert!(
            messages
                .iter()
                .any(|m| m.id == human && m.text == "NO_REPLY")
        );
    }

    #[tokio::test]
    async fn the_person_goes_first_and_a_burst_becomes_one_turn() {
        let hub = Hub::for_tests();
        // El turno en curso no acaba por reloj (con una máquina cargada, un segundo no daba
        // para encolarlo todo): acaba cuando se le mete un mensaje, más abajo.
        let (bot, running) = busy_bot(&hub, "/espera 30").await;
        until("dirigible", || lock(&hub.busy.steer).contains_key(&bot.id)).await;
        // Un aviso de otro bot llega primero…
        let other = hub.test_bot("Otro", &[]);
        let from_bot = hub
            .send_from_bot(&other, bot.id, "aviso del otro".into())
            .unwrap();
        until("el aviso en cola", || hub.queue_of(bot.id).len() == 1).await;
        // …pero los mensajes de la persona pasan por delante, en su orden.
        let (uno, d1, _) = accepted(send(&hub, &bot, "uno", SendMode::Queue).await);
        let (dos, d2, _) = accepted(send(&hub, &bot, "dos", SendMode::Queue).await);
        let (tres, d3, _) = accepted(send(&hub, &bot, "tres", SendMode::Queue).await);
        assert_eq!(
            (d1, d2, d3),
            (Delivery::Queued, Delivery::Queued, Delivery::Queued)
        );
        let order: Vec<(QueueOrigin, String)> = hub
            .queue_of(bot.id)
            .into_iter()
            .map(|q| (q.origin, q.text))
            .collect();
        assert_eq!(
            order,
            [
                (QueueOrigin::Human, "uno".to_owned()),
                (QueueOrigin::Human, "dos".to_owned()),
                (QueueOrigin::Human, "tres".to_owned()),
                (QueueOrigin::Bot, "aviso del otro".to_owned()),
            ]
        );
        // Se edita uno antes de que salga.
        let edited = hub.edit_queued(uno, "uno bis".into()).unwrap();
        assert_eq!(edited[0].text, "uno bis");
        assert!(hub.edit_queued(from_bot, "no".into()).is_err());
        // Acaba el turno en curso: los dos van juntos en un turno, que responde con el id del
        // último; el del otro bot, después.
        let (_, delivery, _) = accepted(send(&hub, &bot, "acaba", SendMode::Steer).await);
        assert_eq!(delivery, Delivery::Steered);
        assert_eq!(done(&hub, running).await, "trabajando. Dirigido: «acaba».");
        let history = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap();
        let steered = history
            .iter()
            .find(|message| message.text == "acaba")
            .unwrap();
        let running_reply = hub.db(|s| s.get_message(running)).unwrap().unwrap();
        assert!(
            running_reply
                .replies_to
                .as_ref()
                .unwrap()
                .contains(&steered.id),
            "respuesta {:?}, mensaje dirigido {:?}, turno {:?}",
            running_reply.replies_to,
            steered.id,
            running
        );
        let text = done(&hub, tres).await;
        assert_eq!(text, FakeEngine::reply_for("uno bis\n\ndos\n\ntres"));
        let grouped: Vec<_> = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|message| matches!(message.text.as_str(), "uno bis" | "dos" | "tres"))
            .map(|message| message.id)
            .collect();
        let reply = hub.db(|s| s.get_message(tres)).unwrap().unwrap();
        assert_eq!(reply.in_reply_to, grouped.last().copied());
        let replied = reply.replies_to.unwrap();
        assert_eq!(replied, grouped);
        assert_eq!(done(&hub, dos).await, text);
        assert_eq!(done(&hub, uno).await, text);
        assert_eq!(
            done(&hub, from_bot).await,
            FakeEngine::reply_for("aviso del otro")
        );
        // En el historial: cada mensaje y, detrás, la respuesta única.
        let msgs = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap();
        let pos = |id: MessageId| msgs.iter().position(|m| m.id == id);
        // Los de la cola guardan la hora a la que se escribieron: van antes que «acaba».
        assert_eq!(
            human_texts(&hub, &bot),
            ["/espera 30", "uno bis", "dos", "tres", "acaba"]
        );
        assert!(pos(tres).is_some() && pos(uno).is_none());
        // La respuesta única va detrás de los tres mensajes de la ráfaga.
        let burst_end = msgs
            .iter()
            .rposition(|m| m.author == Author::Human && m.text == "tres")
            .unwrap();
        assert!(pos(tres).unwrap() > burst_end);
    }

    #[tokio::test]
    async fn interrupt_never_cancels_the_replacement_turn() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let old = hub.live_turn_for_tests(bot.id);
        hub.set_turn(old, TurnStatus::Running);
        let previous = hub.current_turn(bot.id);
        // El anterior acaba y el urgente ya corre cuando vuelve enqueue.
        hub.set_turn(
            old,
            TurnStatus::Done {
                text: String::new(),
            },
        );
        let urgent = hub.live_turn_for_tests(bot.id);
        hub.set_turn(urgent, TurnStatus::Running);
        assert!(!hub.interrupt_previous(bot.id, previous).unwrap());
        assert!(hub.turn_is_live(urgent));
        hub.set_turn(
            urgent,
            TurnStatus::Done {
                text: String::new(),
            },
        );
        let later = hub.live_turn_for_tests(bot.id);
        hub.set_turn(later, TurnStatus::Running);
        assert!(!hub.interrupt_previous(bot.id, previous).unwrap());
        assert!(hub.turn_is_live(later));
    }

    #[tokio::test]
    async fn interrupting_cancels_the_turn_and_goes_first() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 30").await;
        let other = hub.test_bot("Otro", &[]);
        let from_bot = hub.send_from_bot(&other, bot.id, "aviso".into()).unwrap();
        until("el aviso en cola", || hub.queue_of(bot.id).len() == 1).await;
        let (urgent, delivery, note) =
            accepted(send(&hub, &bot, "atiende esto", SendMode::Interrupt).await);
        assert_eq!((delivery, note), (Delivery::Queued, None));
        assert_eq!(
            hub.await_turn(running, Duration::from_secs(5))
                .await
                .unwrap()
                .1,
            TurnStatus::Cancelled
        );
        // Va el primero y el motor recibe el aviso de la interrupción.
        let text = done(&hub, urgent).await;
        assert!(
            text.contains("interrumpido") && text.contains("atiende esto"),
            "{text}"
        );
        // El aviso de otro bot, después.
        assert_eq!(hub.queue_of(bot.id).len(), 0);
        let from_bot = hub
            .await_turn(from_bot, Duration::from_secs(5))
            .await
            .unwrap()
            .1;
        assert!(matches!(from_bot, TurnStatus::Done { .. }), "{from_bot:?}");
    }

    #[tokio::test]
    async fn failed_queue_removal_keeps_the_message_and_reports_the_error() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let _slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let (id, _, _) = accepted(send(&hub, &bot, "primero", SendMode::Queue).await);
        let (later, _, _) = accepted(send(&hub, &bot, "segundo", SendMode::Queue).await);
        // La ruta temporal ocupada impide reemplazar la cola incluso como root.
        std::fs::create_dir(hub.busy.file.with_extension("json.tmp")).unwrap();
        assert!(matches!(
            hub.cancel_turns(None, Some(id)).await,
            Err((ErrorCode::Internal, _))
        ));
        assert!(!hub.turn_stopping(id));
        assert!(matches!(
            hub.remove_queued(id),
            Err((ErrorCode::Internal, _))
        ));
        assert!(hub.turn_is_live(id));
        assert_eq!(
            hub.queue_of(bot.id)
                .iter()
                .map(|q| q.id)
                .collect::<Vec<_>>(),
            [id, later]
        );
    }

    #[tokio::test]
    async fn queued_items_can_be_removed_and_the_queue_cleared() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 30").await;
        let (a, _, _) = accepted(send(&hub, &bot, "a", SendMode::Queue).await);
        let (b, _, _) = accepted(send(&hub, &bot, "b", SendMode::Queue).await);
        let left = hub.remove_queued(a).unwrap();
        assert_eq!(left.iter().map(|q| q.id).collect::<Vec<_>>(), [b]);
        assert_eq!(
            hub.await_turn(a, Duration::from_secs(5)).await.unwrap().1,
            TurnStatus::Cancelled
        );
        assert!(hub.remove_queued(a).is_err());
        assert!(hub.clear_queue(bot.id).unwrap().is_empty());
        until("cola vacía", || hub.queue_of(bot.id).is_empty()).await;
        // El turno en curso sigue.
        assert!(hub.bot_has_running_turn(bot.id));
        assert!(lock(&hub.busy.items).is_empty());
        hub.cancel_turns(Some(bot.id), None).await.unwrap();
        assert_eq!(
            hub.await_turn(running, Duration::from_secs(5))
                .await
                .unwrap()
                .1,
            TurnStatus::Cancelled
        );
        // Ni «a» ni «b» llegaron al historial.
        assert_eq!(human_texts(&hub, &bot), ["/espera-sordo 30"]);
    }

    #[tokio::test]
    async fn a_turn_cut_by_the_loop_guard_still_drains_the_queue() {
        let hub = Hub::for_tests();
        let (bot, running) = busy_bot(&hub, "/espera-sordo 1").await;
        // En cola: un mensaje de la persona que se quedará en bucle y, detrás, un aviso.
        let (stuck, _, _) = accepted(send(&hub, &bot, "/bucle 10 rm x", SendMode::Queue).await);
        let other = hub.test_bot("Otro", &[]);
        let after = hub.send_from_bot(&other, bot.id, "después".into()).unwrap();
        assert_eq!(done(&hub, running).await, "trabajando. Hecho.");
        let end = hub
            .await_turn(stuck, Duration::from_secs(5))
            .await
            .unwrap()
            .1;
        assert!(
            matches!(&end, TurnStatus::Failed { error } if error.contains("guardián de bucles")),
            "{end:?}"
        );
        // El guardián corta el turno, no la cola: el aviso se atiende igual.
        assert_eq!(done(&hub, after).await, FakeEngine::reply_for("después"));
        assert!(!lock(&hub.busy.steer).contains_key(&bot.id));
    }

    #[test]
    fn the_queue_file_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let item = QueuedItem {
            id: Uuid::now_v7(),
            message_id: Uuid::now_v7(),
            client_id: None,
            bot_id: Uuid::now_v7(),
            channel_id: Uuid::now_v7(),
            text: "hola".into(),
            attachments: vec![],
            created_at_ms: 1,
            urgent: true,
            in_reply_to: Some(Uuid::now_v7()),
            task: Some(Uuid::now_v7()),
            inherits: Some(Uuid::now_v7()),
        };
        let state = BusyState::load(dir.path());
        state.update_items(|items| items.push(item.clone()));
        let again = BusyState::load(dir.path());
        assert_eq!(again.item(item.id).unwrap().text, "hola");
        assert_eq!(again.item(item.id).unwrap().in_reply_to, item.in_reply_to);
        assert_eq!(again.item(item.id).unwrap().task, item.task);
        again.update_items(Vec::clear);
        assert!(!dir.path().join(QUEUE_FILE).exists());
        // Un fichero roto no impide arrancar.
        std::fs::write(dir.path().join(QUEUE_FILE), "{").unwrap();
        assert!(BusyState::load(dir.path()).item(item.id).is_none());
    }
}
