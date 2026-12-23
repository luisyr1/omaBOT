//! Conversación en el `Hub` (#379, #381, #382, #384).
//!
//! - **Responder y citar** (#382): `send_message` con `in_reply_to` guarda a qué mensaje del
//!   canal responde la persona. Al bot le llega, delante del texto, una línea que dice a quién
//!   responde y, si la persona no ha citado nada (`> …`), un extracto citado del original.
//! - **Envíos idempotentes** (#384): `send_message` con `client_id`. El daemon recuerda la
//!   respuesta por canal e id una hora (como mucho [`MAX_SENT`]); si se repite en ese canal,
//!   responde lo mismo sin guardar otro mensaje ni lanzar otro turno. Solo en memoria: tras
//!   reiniciar el daemon, un reintento cuenta como mensaje nuevo.
//! - **Reacciones** (#379): sobre un mensaje se guardan y, si el mensaje es de un bot, se le
//!   cuentan con el siguiente mensaje de la persona en ese canal (una línea delante del texto).
//!   Con `OMABOT_REACTION_TURNS=1`, una reacción a un mensaje del chat directo de un bot le lanza
//!   un turno propio que puede acabar en silencio (`NO_REPLY`). Sobre una pregunta, 👍/👎 la
//!   responden solo si es de sí o no ([`omabot_proto::reaction_answer`]) y no es una aprobación
//!   del núcleo (setup de worktrees y demás que no llevan `approval`).
//! - **Posponer y archivar** (#381): marca por canal en el store (migración 0035). Al pedir la
//!   bandeja (y en cada recálculo del vigilante) se despiertan los chats cuya hora ha pasado y
//!   los que tienen en la bandeja algo que no tenían al posponerlos. Un temporizador por chat
//!   pospuesto con hora toca la bandeja a su hora, para que `attention_changed` llegue a tiempo.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{
    AttentionItem, Author, BotId, ChannelId, ChannelSnooze, Event, MAX_REACTIONS_PER_TARGET,
    Message, MessageId, Reaction, ReactionTarget, Reply, SnoozeKind, now_ms, reaction_answer,
    valid_client_id, valid_reaction,
};
use uuid::Uuid;

use super::{After, Failure, Hub, bad, lock, not_found};

/// Cuánto se recuerda la respuesta de un `client_id`.
const SENT_TTL: Duration = Duration::from_secs(3600);
/// Respuestas de `client_id` que se recuerdan como mucho.
const MAX_SENT: usize = 1024;
/// Caracteres del mensaje original que se citan al bot si la persona no cita nada.
const QUOTE_EXCERPT: usize = 600;
/// Caracteres del mensaje al que se reaccionó que se le recuerdan al bot.
const REACTION_EXCERPT: usize = 80;

type SendKey = (ChannelId, String);

/// Estado de la conversación en el hub.
#[derive(Default)]
pub(crate) struct ChatState {
    /// Respuesta a cada `client_id` reciente (ver el módulo).
    sent: Mutex<HashMap<SendKey, (Instant, Reply)>>,
    /// Esfuerzo de razonamiento pedido para el turno de un mensaje (#370), mientras espera en
    /// la cola o se atiende (como mucho [`SENT_TTL`] y [`MAX_SENT`]).
    efforts: Mutex<HashMap<MessageId, (Instant, String)>>,
}

/// ¿Lleva el texto ya una cita en Markdown (alguna línea `> …`)?
fn has_quote(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with('>'))
}

/// `text` recortado a `max` caracteres (con «…» si se corta).
fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// Bloque citado en Markdown.
fn quote_block(text: &str) -> String {
    text.lines()
        .map(|l| {
            if l.is_empty() {
                ">".to_owned()
            } else {
                format!("> {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `text` con `quote` delante como bloque citado (recortado), para los mensajes que llegan
/// citando de fuera (una pasarela de chat).
pub(crate) fn quoted(quote: &str, text: &str) -> String {
    format!("{}\n\n{text}", quote_block(&clip(quote, QUOTE_EXCERPT)))
}

/// Lo que se le dice al bot delante del mensaje de la persona que responde a `original`.
/// `author`: quién escribió el original, visto desde el bot que lo recibe.
pub(crate) fn reply_preamble(author: &str, original: &str, text: &str) -> String {
    if has_quote(text) || original.trim().is_empty() {
        format!("[La persona responde a {author}; lo que cita va en su mensaje]")
    } else {
        format!(
            "[La persona responde a {author}:]\n{}",
            quote_block(&clip(original, QUOTE_EXCERPT))
        )
    }
}

/// Línea con las reacciones que el bot aún no conocía.
pub(crate) fn reactions_preamble(pending: &[(Reaction, String)]) -> Option<String> {
    if pending.is_empty() {
        return None;
    }
    let list = pending
        .iter()
        .map(|(r, text)| format!("{} a «{}»", r.emoji, clip(text, REACTION_EXCERPT)))
        .collect::<Vec<_>>()
        .join("; ");
    Some(format!(
        "[Reacciones de la persona a tus mensajes desde la última vez: {list}. Tenlas en \
         cuenta, pero no hace falta contestarlas]"
    ))
}

impl Hub {
    /// `send_message` con `client_id`: un id repetido responde lo mismo que la primera vez.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn accept_message_once(
        &self,
        channel: &str,
        text: String,
        attachments: Vec<omabot_proto::AttachmentId>,
        mode: omabot_proto::SendMode,
        in_reply_to: Option<MessageId>,
        client_id: Option<String>,
        effort: Option<String>,
        task: Option<omabot_proto::TaskId>,
    ) -> Result<(Reply, After), Failure> {
        let effort = effort
            .map(|e| e.trim().to_owned())
            .filter(|e| !e.is_empty());
        if let Some(e) = &effort
            && !omabot_proto::valid_effort(e)
        {
            return Err(bad(format!(
                "esfuerzo «{e}» desconocido: usa {}",
                omabot_proto::EFFORT_LEVELS.join(", ")
            )));
        }
        let channel = self
            .dbx(|s| s.find_channel(channel))?
            .ok_or_else(|| not_found(format!("no existe el canal {channel}")))?;
        let key = client_id.map(|id| (channel.id, id));
        if let Some(key) = &key {
            let id = &key.1;
            if !valid_client_id(id) {
                return Err(bad(format!(
                    "client_id no válido: como mucho {} caracteres, letras, cifras, «-» y «_»",
                    omabot_proto::MAX_CLIENT_ID_CHARS
                )));
            }
            if let Some(reply) = self.sent_reply(key) {
                tracing::debug!(client_id = %id, "envío repetido: se responde lo de la primera vez");
                return Ok((reply, After::Nothing));
            }
        }
        let context = super::SendContext {
            in_reply_to,
            task,
            client_id: key.as_ref().map(|(_, id)| id.clone()),
        };
        let (reply, after) = self
            .accept_message(channel, text, attachments, mode, context)
            .await?;
        if let (Some(effort), Reply::MessageAccepted { message_id, .. }) = (effort, &reply) {
            let mut efforts = lock(&self.chat.efforts);
            let now = Instant::now();
            efforts.retain(|_, (at, _)| now.duration_since(*at) < SENT_TTL);
            if efforts.len() < MAX_SENT {
                efforts.insert(*message_id, (now, effort));
            }
        }
        if let Some(key) = key {
            let mut sent = lock(&self.chat.sent);
            let now = Instant::now();
            sent.retain(|_, (at, _)| now.duration_since(*at) < SENT_TTL);
            if sent.len() >= MAX_SENT
                && let Some(oldest) = sent
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(k, _)| k.clone())
            {
                sent.remove(&oldest);
            }
            sent.insert(key, (now, reply.clone()));
        }
        Ok((reply, after))
    }

    /// La tabla de mensajes no guarda el id del cliente. Usa solo recibos aún vigentes.
    pub(super) fn restore_client_ids<'a>(
        &self,
        messages: impl IntoIterator<Item = &'a mut Message>,
    ) {
        let mut by_id: HashMap<_, _> = messages
            .into_iter()
            .filter(|m| m.author.is_human())
            .map(|m| {
                m.client_id = None;
                ((m.channel_id, m.id), m)
            })
            .collect();
        if by_id.is_empty() {
            return;
        }
        for ((channel_id, client_id), (at, reply)) in lock(&self.chat.sent).iter() {
            if let Reply::MessageAccepted { message_id, .. } = reply
                && at.elapsed() < SENT_TTL
                && let Some(message) = by_id.get_mut(&(*channel_id, *message_id))
            {
                message.client_id = Some(client_id.clone());
            }
        }
    }

    #[cfg(test)]
    pub(super) fn clear_sent_for_tests(&self) {
        lock(&self.chat.sent).clear();
    }

    fn sent_reply(&self, key: &SendKey) -> Option<Reply> {
        lock(&self.chat.sent)
            .get(key)
            .filter(|(at, _)| at.elapsed() < SENT_TTL)
            .map(|(_, r)| r.clone())
    }

    /// Comprueba que `in_reply_to` es un mensaje del canal.
    pub(super) fn check_reply_target(
        &self,
        channel_id: ChannelId,
        in_reply_to: Option<MessageId>,
    ) -> Result<(), Failure> {
        let Some(id) = in_reply_to else {
            return Ok(());
        };
        match self.dbx(|s| s.get_message(id))? {
            Some(m) if m.channel_id == channel_id => Ok(()),
            Some(_) => Err(bad("el mensaje al que respondes es de otro canal")),
            None => Err(not_found(format!("no existe el mensaje {id}"))),
        }
    }

    /// Quién escribió `m`, visto desde `receiver`.
    fn author_for(&self, m: &Message, receiver: BotId) -> String {
        match &m.author {
            Author::Human => "un mensaje suyo anterior".to_owned(),
            Author::System => "un aviso de omaBOT".to_owned(),
            Author::Bot { bot_id } if *bot_id == receiver => "un mensaje tuyo".to_owned(),
            Author::Bot { bot_id } => {
                let name = self
                    .db(|s| s.get_bot(*bot_id))
                    .ok()
                    .flatten()
                    .map_or_else(|| "otro bot".to_owned(), |b| b.name);
                format!("un mensaje de {name}")
            }
        }
    }

    /// `text` con la línea de a quién responde delante (si responde a algo que existe).
    pub(super) fn with_reply_context(
        &self,
        receiver: BotId,
        in_reply_to: Option<MessageId>,
        text: &str,
    ) -> String {
        let original = in_reply_to.and_then(|id| self.db(|s| s.get_message(id)).ok().flatten());
        match original {
            Some(m) => format!(
                "{}\n\n{text}",
                reply_preamble(&self.author_for(&m, receiver), &m.text, text)
            ),
            None => text.to_owned(),
        }
    }

    /// El mensaje de la persona tal como le llega al bot: con las reacciones que no conocía y
    /// a qué responde. Los avisos y los mensajes de otros bots pasan tal cual.
    /// Esfuerzo pedido para el turno del mensaje `id` (#370), si se pidió al enviarlo.
    pub(super) fn message_effort(&self, id: MessageId) -> Option<String> {
        lock(&self.chat.efforts).get(&id).map(|(_, e)| e.clone())
    }

    pub(super) fn decorate_prompt(&self, bot: BotId, prompt: Message) -> Message {
        if !prompt.author.is_human() {
            return prompt;
        }
        let mut text = self.with_reply_context(bot, prompt.in_reply_to, &prompt.text);
        let pending = self
            .db(|s| s.take_pending_reactions(bot, prompt.channel_id, REACTION_EXCERPT, now_ms()))
            .unwrap_or_else(|e| {
                tracing::warn!("no se pudieron leer las reacciones pendientes: {e}");
                Vec::new()
            });
        if let Some(note) = reactions_preamble(&pending) {
            text = format!("{note}\n\n{text}");
        }
        Message { text, ..prompt }
    }

    // ───────────────────────────── Reacciones ─────────────────────────────

    /// `react`: pone o quita una reacción (ver el módulo).
    pub(super) fn react(
        &self,
        target_id: Uuid,
        emoji: String,
        remove: bool,
    ) -> Result<(Reply, After), Failure> {
        let emoji = emoji.trim().to_owned();
        if !valid_reaction(&emoji) {
            return Err(bad("la reacción tiene que ser un emoji"));
        }
        if let Some(m) = self.dbx(|s| s.get_message(target_id))? {
            return self.react_message(m, emoji, remove);
        }
        let Some(q) = self.dbx(|s| s.get_question(target_id))? else {
            return Err(not_found(format!(
                "no existe el mensaje ni la pregunta {target_id}"
            )));
        };
        let channel_id = match q.channel_id {
            Some(c) => c,
            None => self
                .dbx(|s| s.get_bot(q.bot_id))?
                .and_then(|b| b.channel_id)
                .ok_or_else(|| bad("la pregunta no tiene chat"))?,
        };
        if remove {
            // La respuesta ya está dada: quitar la reacción no la retira.
            if self.dbx(|s| s.remove_reaction(target_id, &emoji))? {
                self.emit_reactions(channel_id, target_id)?;
            }
            return Ok((
                self.reactions_reply(channel_id, target_id, None)?,
                After::Nothing,
            ));
        }
        let answer = reaction_answer(&q, &emoji).map_err(bad)?;
        // Las aprobaciones del núcleo que no llevan `approval` (el setup de un worktree) se
        // reconocen por su origen: tampoco se responden con una reacción.
        if self.question_source(q.id).is_some() {
            return Err(bad("una aprobación no se responde con una reacción"));
        }
        let (reply, after) = self.answer_question(q.id, answer, None)?;
        let question = match reply {
            Reply::Question { question } => Some(Box::new(question)),
            _ => None,
        };
        let reaction = Reaction {
            target_id,
            target: ReactionTarget::Question,
            channel_id,
            emoji,
            created_at_ms: now_ms(),
        };
        if self.dbx(|s| s.add_reaction(&reaction, true))? {
            self.emit_reactions(channel_id, target_id)?;
        }
        Ok((
            self.reactions_reply(channel_id, target_id, question)?,
            after,
        ))
    }

    fn react_message(
        &self,
        m: Message,
        emoji: String,
        remove: bool,
    ) -> Result<(Reply, After), Failure> {
        let changed = if remove {
            self.dbx(|s| s.remove_reaction(m.id, &emoji))?
        } else {
            let current = self.dbx(|s| s.reactions_of(m.id))?;
            if current.iter().any(|r| r.emoji == emoji) {
                false
            } else {
                if current.len() >= MAX_REACTIONS_PER_TARGET {
                    return Err(bad(format!(
                        "un mensaje admite {MAX_REACTIONS_PER_TARGET} reacciones distintas como mucho"
                    )));
                }
                let reaction = Reaction {
                    target_id: m.id,
                    target: ReactionTarget::Message,
                    channel_id: m.channel_id,
                    emoji: emoji.clone(),
                    created_at_ms: now_ms(),
                };
                // Solo a un bot hay que contársela.
                let to_bot = matches!(m.author, Author::Bot { .. });
                let added = self.dbx(|s| s.add_reaction(&reaction, !to_bot))?;
                if added && let Author::Bot { bot_id } = m.author {
                    self.reaction_turn(bot_id, &m, &emoji);
                }
                added
            }
        };
        if changed {
            self.emit_reactions(m.channel_id, m.id)?;
        }
        Ok((
            self.reactions_reply(m.channel_id, m.id, None)?,
            After::Nothing,
        ))
    }

    /// Con `OMABOT_REACTION_TURNS`, la reacción a un mensaje del chat directo de un bot le
    /// lanza un turno propio que puede acabar en silencio.
    fn reaction_turn(&self, bot_id: BotId, m: &Message, emoji: &str) {
        if !self.config.reaction_turns {
            return;
        }
        let Ok(Some(bot)) = self.db(|s| s.get_bot(bot_id)) else {
            return;
        };
        if bot.channel_id != Some(m.channel_id) {
            return;
        }
        let Ok(hub) = self.arc() else {
            return;
        };
        let text = format!(
            "[La persona ha reaccionado con {emoji} a tu mensaje «{}». Si no hace falta decir \
             nada, responde exactamente {}]",
            clip(&m.text, REACTION_EXCERPT),
            crate::silence::NO_REPLY
        );
        let mode = crate::silence::TurnMode {
            may_be_silent: true,
            fresh_session: false,
        };
        match hub.start_unposted_turn(&bot, text, mode) {
            Ok(_) => {
                if let Err(e) = self.db(|s| s.mark_reaction_delivered(m.id, emoji, now_ms())) {
                    tracing::warn!("no se pudo marcar la reacción como contada: {e}");
                }
            }
            Err(e) => {
                tracing::warn!(bot = %bot.id, "la reacción no ha podido despertar al bot: {e}")
            }
        }
    }

    fn reactions_reply(
        &self,
        channel_id: ChannelId,
        target_id: Uuid,
        question: Option<Box<omabot_proto::Question>>,
    ) -> Result<Reply, Failure> {
        Ok(Reply::Reactions {
            channel_id,
            reactions: self.dbx(|s| s.reactions_of(target_id))?,
            question,
        })
    }

    fn emit_reactions(&self, channel_id: ChannelId, target_id: Uuid) -> Result<(), Failure> {
        let reactions = self.dbx(|s| s.reactions_of(target_id))?;
        self.emit(Event::ReactionsChanged {
            channel_id,
            target_id,
            reactions,
        });
        Ok(())
    }

    /// `list_reactions`.
    pub(super) fn list_reactions(&self, channel: &str) -> Result<Reply, Failure> {
        let ch = self
            .dbx(|s| s.find_channel(channel))?
            .ok_or_else(|| not_found(format!("no existe el canal {channel}")))?;
        Ok(Reply::Reactions {
            channel_id: ch.id,
            reactions: self.dbx(|s| s.channel_reactions(ch.id))?,
            question: None,
        })
    }

    // ───────────────────────────── Posponer y archivar ─────────────────────────────

    /// `snooze_channel`.
    pub(super) fn snooze_channel(
        &self,
        channel: &str,
        until_ms: Option<i64>,
        archive: bool,
    ) -> Result<Reply, Failure> {
        let ch = self
            .dbx(|s| s.find_channel(channel))?
            .ok_or_else(|| not_found(format!("no existe el canal {channel}")))?;
        let now = now_ms();
        if archive && until_ms.is_some() {
            return Err(bad(
                "un chat archivado no lleva hora: vuelve si un bot te necesita",
            ));
        }
        if until_ms.is_some_and(|u| u <= now) {
            return Err(bad("la hora para volver ya ha pasado"));
        }
        let (items, _) = self.attention()?;
        let seen: Vec<String> = items
            .iter()
            .filter(|i| i.channel_id == Some(ch.id))
            .map(|i| i.key.clone())
            .collect();
        let snooze = ChannelSnooze {
            channel_id: ch.id,
            kind: if archive {
                SnoozeKind::Archived
            } else {
                SnoozeKind::Snoozed
            },
            until_ms,
            since_ms: now,
        };
        self.dbx(|s| s.snooze_channel(&snooze, &seen))?;
        if let Some(until) = until_ms {
            self.wake_at(until);
        }
        tracing::info!(canal = %ch.id, tipo = snooze.kind.as_str(), "chat pospuesto");
        self.touch_attention();
        Ok(Reply::Snoozes {
            snoozes: self.active_snoozes(&items),
        })
    }

    /// `wake_channel`.
    pub(super) fn wake_channel(&self, channel: &str) -> Result<Reply, Failure> {
        let ch = self
            .dbx(|s| s.find_channel(channel))?
            .ok_or_else(|| not_found(format!("no existe el canal {channel}")))?;
        if self.dbx(|s| s.wake_channel(ch.id))? {
            self.touch_attention();
        }
        let (items, _) = self.attention()?;
        Ok(Reply::Snoozes {
            snoozes: self.active_snoozes(&items),
        })
    }

    /// Los chats que siguen pospuestos o archivados con la bandeja `items`. Despierta (borra)
    /// los que han cumplido su hora y los que tienen en la bandeja algo que no tenían; olvida
    /// de lo que tenían lo que ya no está (si vuelve a aparecer, también los despierta).
    pub(crate) fn active_snoozes(&self, items: &[AttentionItem]) -> Vec<ChannelSnooze> {
        let all = match self.db(|s| s.channel_snoozes()) {
            Ok(all) => all,
            Err(e) => {
                tracing::warn!("no se pudieron leer los chats pospuestos: {e}");
                return Vec::new();
            }
        };
        let now = now_ms();
        let mut out = Vec::new();
        for (snooze, seen) in all {
            let keys: HashSet<&str> = items
                .iter()
                .filter(|i| i.channel_id == Some(snooze.channel_id))
                .map(|i| i.key.as_str())
                .collect();
            let fresh = keys.iter().any(|k| !seen.iter().any(|s| s == k));
            if snooze.due(now) || fresh {
                tracing::info!(
                    canal = %snooze.channel_id,
                    motivo = if fresh { "te necesita" } else { "hora cumplida" },
                    "el chat vuelve a la lista"
                );
                if let Err(e) = self.db(|s| s.wake_channel(snooze.channel_id)) {
                    tracing::warn!("no se pudo despertar un chat pospuesto: {e}");
                }
                continue;
            }
            let still: Vec<String> = seen
                .iter()
                .filter(|s| keys.contains(s.as_str()))
                .cloned()
                .collect();
            if still.len() != seen.len()
                && let Err(e) = self.db(|s| s.set_snooze_seen(snooze.channel_id, &still))
            {
                tracing::warn!("no se pudo actualizar un chat pospuesto: {e}");
            }
            out.push(snooze);
        }
        out
    }

    /// Toca la bandeja a la hora `until_ms` (y un poco después), para que un chat pospuesto
    /// vuelva a tiempo aunque no pase nada más.
    pub(crate) fn wake_at(&self, until_ms: i64) {
        let Ok(hub) = self.arc() else {
            return;
        };
        let weak = Arc::downgrade(&hub);
        let wait = Duration::from_millis(u64::try_from(until_ms - now_ms()).unwrap_or(0) + 50);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(hub) = weak.upgrade() {
                hub.touch_attention();
            }
        });
    }

    /// Al arrancar: los temporizadores de los chats pospuestos con hora.
    pub(crate) fn schedule_snooze_wakes(&self) {
        let Ok(all) = self.db(|s| s.channel_snoozes()) else {
            return;
        };
        for (s, _) in all {
            if let Some(until) = s.until_ms {
                self.wake_at(until);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use omabot_proto::{
        Approval, Bot, Question, QuestionAudience, QuestionState, REACTION_YES, Request, Urgency,
    };

    use super::*;
    use crate::hub::TurnStatus;

    /// Manda `text` al chat directo de `bot` (respondiendo a `to`, con `client_id`) y espera
    /// al final de su turno. Devuelve el id del mensaje de la persona y la respuesta.
    async fn send(
        hub: &Arc<Hub>,
        bot: &Bot,
        text: &str,
        to: Option<MessageId>,
        client_id: Option<&str>,
    ) -> (MessageId, MessageId, String) {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                in_reply_to: to,
                client_id: client_id.map(str::to_owned),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted {
            message_id,
            reply_id,
            ..
        } = reply
        else {
            panic!("{reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        hub.clone().run_turn(job).await;
        let (_, status) = hub
            .await_turn(reply_id, Duration::from_secs(5))
            .await
            .unwrap();
        let TurnStatus::Done { text } = status else {
            panic!("{status:?}")
        };
        (message_id, reply_id, text)
    }

    fn question(hub: &Hub, bot: &Bot, options: &[&str], approval: bool) -> Question {
        let q = Question {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: bot.channel_id,
            question: "¿Mando el resumen?".into(),
            options: options.iter().map(|o| o.to_string()).collect(),
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now_ms(),
            answered_at_ms: None,
            expires_at_ms: Some(now_ms() + 3_600_000),
            on_expiry: Some("No".into()),
            approval: approval.then(|| Approval {
                action: "write_protected_path".into(),
                scope: String::new(),
            }),
            grantable: false,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        hub.db(|s| s.insert_question(&q)).unwrap();
        q
    }

    async fn snoozes(hub: &Hub) -> Vec<ChannelSnooze> {
        match hub.handle(Request::Attention).await.0 {
            Reply::Attention { snoozes, .. } => snoozes,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn replies_and_reactions_reach_the_bot_once() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let (_, first, _) = send(&hub, &bot, "Prepara el informe", None, None).await;

        // Una reacción a su respuesta: queda en el historial y no lanza turno.
        let (reply, _) = hub
            .handle(Request::React {
                target_id: first,
                emoji: REACTION_YES.into(),
                remove: false,
            })
            .await;
        let Reply::Reactions { reactions, .. } = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(reactions.len(), 1);
        assert_eq!(reactions[0].target, ReactionTarget::Message);

        // La persona responde a ese mensaje: el bot recibe la reacción y a qué responde.
        let (mine, _, text) = send(&hub, &bot, "¿Y las cifras?", Some(first), None).await;
        assert!(text.contains("[Reacciones de la persona"), "{text}");
        assert!(text.contains("👍 a «Recibido"), "{text}");
        assert!(
            text.contains("[La persona responde a un mensaje tuyo:]\n> Recibido"),
            "{text}"
        );
        let stored = hub.db(|s| s.get_message(mine)).unwrap().unwrap();
        assert_eq!(stored.in_reply_to, Some(first));
        assert_eq!(
            stored.text, "¿Y las cifras?",
            "el historial guarda lo escrito"
        );

        // Con su propia cita, solo la línea de a quién responde; la reacción ya se contó.
        let (_, _, text) = send(&hub, &bot, "> el informe\n\nEste", Some(first), None).await;
        assert!(!text.contains("[Reacciones"), "{text}");
        assert!(text.contains("lo que cita va en su mensaje"), "{text}");

        // Un mensaje de otro canal no vale como respuesta.
        let other = hub.test_bot("Otro", &[]);
        let (reply, _) = hub
            .handle(Request::SendMessage {
                channel: other.channel_id.unwrap().to_string(),
                text: "hola".into(),
                attachments: vec![],
                mode: Default::default(),
                in_reply_to: Some(first),
                client_id: None,
                effort: None,
            })
            .await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
    }

    #[tokio::test]
    async fn a_repeated_client_id_does_not_duplicate() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let (mine, reply_id, _) = send(&hub, &bot, "hola", None, Some("c-1")).await;
        let other = hub.test_bot("Pixel", &[]);
        let (second, _, _) = send(&hub, &other, "otro texto", None, Some("c-1")).await;
        assert_ne!(mine, second);
        let messages = hub
            .db(|s| s.recent_messages(other.channel_id.unwrap(), 10))
            .unwrap();
        assert!(
            messages
                .iter()
                .any(|m| m.id == second && m.text == "otro texto")
        );
        // El reintento por nombre corresponde al mismo canal que el UUID original.
        let channel = hub
            .db(|s| s.find_channel(&bot.channel_id.unwrap().to_string()))
            .unwrap()
            .unwrap();
        let (reply, after) = hub
            .handle(Request::SendMessage {
                channel: channel.name,
                text: "hola".into(),
                attachments: vec![],
                mode: Default::default(),
                in_reply_to: None,
                client_id: Some("c-1".into()),
                effort: None,
            })
            .await;
        assert!(matches!(after, After::Nothing));
        assert!(
            matches!(reply, Reply::MessageAccepted { message_id, reply_id: r, .. }
                if message_id == mine && r == reply_id),
            "{reply:?}"
        );
        let msgs = hub
            .db(|s| s.recent_messages(bot.channel_id.unwrap(), 10))
            .unwrap();
        assert_eq!(
            msgs.iter().filter(|m| m.author.is_human()).count(),
            1,
            "{msgs:?}"
        );
        let (reply, _) = hub
            .handle(Request::SendMessage {
                channel: bot.channel_id.unwrap().to_string(),
                text: "hola".into(),
                attachments: vec![],
                mode: Default::default(),
                in_reply_to: None,
                client_id: Some("con espacios".into()),
                effort: None,
            })
            .await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
    }

    #[tokio::test]
    async fn thumbs_up_answers_yes_no_questions_but_never_approvals() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let q = question(&hub, &bot, &["Sí", "No"], false);
        let (reply, _) = hub
            .handle(Request::React {
                target_id: q.id,
                emoji: REACTION_YES.into(),
                remove: false,
            })
            .await;
        let Reply::Reactions {
            reactions,
            question: Some(answered),
            ..
        } = reply
        else {
            panic!("{reply:?}")
        };
        assert_eq!(answered.state, QuestionState::Answered);
        assert_eq!(answered.answer.as_deref(), Some("Sí"));
        assert_eq!(reactions[0].target, ReactionTarget::Question);

        // Una aprobación (ruta protegida): ni 👍 la responde.
        let approval = question(&hub, &bot, &["Sí", "No"], true);
        let (reply, _) = hub
            .handle(Request::React {
                target_id: approval.id,
                emoji: REACTION_YES.into(),
                remove: false,
            })
            .await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
        let still = hub.db(|s| s.get_question(approval.id)).unwrap().unwrap();
        assert_eq!(still.state, QuestionState::Pending);
        assert!(hub.db(|s| s.reactions_of(approval.id)).unwrap().is_empty());

        // Una aprobación del núcleo sin `approval` (setup de un worktree), tampoco.
        let setup = question(&hub, &bot, &["Sí", "No"], false);
        hub.tag_question(setup.id, crate::hub::attention::SOURCE_WORKTREE_SETUP);
        let (reply, _) = hub
            .handle(Request::React {
                target_id: setup.id,
                emoji: REACTION_YES.into(),
                remove: false,
            })
            .await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
    }

    #[tokio::test]
    async fn snoozed_chats_come_back_on_time_or_when_a_bot_needs_you() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let channel = bot.channel_id.unwrap().to_string();

        // Hasta que el bot necesite algo: sigue pospuesto hasta que llega una pregunta.
        let (reply, _) = hub
            .handle(Request::SnoozeChannel {
                channel: channel.clone(),
                until_ms: None,
                archive: false,
            })
            .await;
        assert!(
            matches!(&reply, Reply::Snoozes { snoozes } if snoozes.len() == 1),
            "{reply:?}"
        );
        assert_eq!(snoozes(&hub).await.len(), 1);
        question(&hub, &bot, &["Sí", "No"], false);
        assert!(snoozes(&hub).await.is_empty(), "la pregunta lo despierta");

        // Archivado con esa pregunta ya pendiente: no vuelve por ella, sí por una nueva.
        hub.handle(Request::SnoozeChannel {
            channel: channel.clone(),
            until_ms: None,
            archive: true,
        })
        .await;
        let s = snoozes(&hub).await;
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, SnoozeKind::Archived);
        question(&hub, &bot, &["Sí", "No"], false);
        assert!(snoozes(&hub).await.is_empty());

        // Con hora: vuelve a su hora.
        let (reply, _) = hub
            .handle(Request::SnoozeChannel {
                channel: channel.clone(),
                until_ms: Some(now_ms() - 1),
                archive: false,
            })
            .await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
        hub.handle(Request::SnoozeChannel {
            channel: channel.clone(),
            until_ms: Some(now_ms() + 80),
            archive: false,
        })
        .await;
        assert_eq!(snoozes(&hub).await.len(), 1);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(snoozes(&hub).await.is_empty());

        // A mano.
        hub.handle(Request::SnoozeChannel {
            channel: channel.clone(),
            until_ms: None,
            archive: true,
        })
        .await;
        let (reply, _) = hub.handle(Request::WakeChannel { channel }).await;
        assert!(
            matches!(&reply, Reply::Snoozes { snoozes } if snoozes.is_empty()),
            "{reply:?}"
        );
    }

    #[test]
    fn reply_preamble_quotes_only_when_the_person_did_not() {
        let p = reply_preamble("un mensaje tuyo", "Línea uno\n\nLínea dos", "¿Y esto?");
        assert_eq!(
            p,
            "[La persona responde a un mensaje tuyo:]\n> Línea uno\n>\n> Línea dos"
        );
        let p = reply_preamble(
            "un mensaje de Lupe",
            "Todo el informe",
            "> el informe\n\nNo",
        );
        assert_eq!(
            p,
            "[La persona responde a un mensaje de Lupe; lo que cita va en su mensaje]"
        );
        assert_eq!(quoted("uno\ndos", "vale"), "> uno\n> dos\n\nvale");
        let long = "x".repeat(QUOTE_EXCERPT + 10);
        assert!(reply_preamble("a", &long, "y").ends_with('…'));
    }

    #[test]
    fn reactions_preamble_lists_each_reaction() {
        assert_eq!(reactions_preamble(&[]), None);
        let r = Reaction {
            target_id: Uuid::nil(),
            target: ReactionTarget::Message,
            channel_id: Uuid::nil(),
            emoji: "👍".into(),
            created_at_ms: 0,
        };
        let note = reactions_preamble(&[(r, "Listo el PR".into())]).unwrap();
        assert!(note.contains("👍 a «Listo el PR»"), "{note}");
    }
}
