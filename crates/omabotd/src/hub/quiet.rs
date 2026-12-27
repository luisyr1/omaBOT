//! Turnos automáticos que pueden acabar en silencio o correr en una sesión aparte (#348,
//! #350). Lo puro (el marcador `NO_REPLY`, [`TurnMode`]) está en `crate::silence`.
//!
//! - [`Hub::post_quiet_notice`] lanza el turno de un aviso con su [`TurnMode`]. Si puede
//!   acabar en silencio, el aviso **no** se publica todavía: se guarda aparte.
//! - `drive_engine` mira el modo del turno: con `fresh_session` no reanuda ni guarda la
//!   sesión del motor; con `may_be_silent` retiene los trozos mientras la respuesta aún pueda
//!   ser `NO_REPLY` y, si lo es, no publica nada.
//! - En cuanto hay algo que publicar (un trozo que ya no puede ser `NO_REPLY`, la respuesta
//!   final, un fallo o una cancelación), [`Hub::release_prompt`] publica el aviso retenido,
//!   así que en el canal siempre se ve a qué responde el bot.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use omabot_proto::{Author, Bot, Event, Message, TurnOrigin, now_ms};

use super::notices::WaitingNotice;
use super::{Hub, TurnId, TurnJob, lock};
use crate::silence::TurnMode;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Notice {
    Published,
    Hidden,
    Welcome,
}

struct QuietTurn {
    welcome: bool,
    published_notice: bool,
    mode: TurnMode,
    /// El aviso que lanzó el turno, si aún no se ha publicado.
    held: Option<Message>,
    /// Motor, modelo y herramientas propios del turno (rutinas, #354).
    over: Option<TurnOverride>,
    /// El aviso que abrió el turno, para juntarlo con otros mientras espera (#1649).
    notice: Option<WaitingNotice>,
    pending: Vec<omabot_proto::MessageId>,
}

/// Cómo corre el turno de una rutina (#354): con qué motor y modelo, y con qué herramientas
/// (siempre las del bot o menos: ya viene la intersección).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnOverride {
    /// Motor ya resuelto (nunca `default`).
    pub(crate) engine: String,
    pub(crate) model: Option<String>,
    /// Motor o modelo distintos de los del bot: el motor se construye para el turno (no se
    /// guarda) y la sesión es nueva.
    pub(crate) own_engine: bool,
    /// Capacidades del turno (subconjunto de las del bot); `None`, las del bot.
    pub(crate) capabilities: Option<Vec<String>>,
}

/// Modos de los turnos en marcha que no son los de siempre.
#[derive(Default)]
pub(crate) struct QuietTurns {
    turns: Mutex<HashMap<TurnId, QuietTurn>>,
    /// Serializa el alta de una tanda con «Parar todo».
    pub(super) recovery: Mutex<u64>,
}

/// Olvida el modo de un turno al terminar `run_turn` (también si se aborta).
pub(super) struct QuietGuard<'a> {
    pub(super) hub: &'a Hub,
    pub(super) turn: TurnId,
}

impl Drop for QuietGuard<'_> {
    fn drop(&mut self) {
        lock(&self.hub.quiet.turns).remove(&self.turn);
    }
}

impl Hub {
    /// El aviso ya está guardado: retén solo la posible respuesta, nunca el aviso.
    pub(super) fn mark_published_notice(&self, turn: TurnId) {
        lock(&self.quiet.turns).insert(
            turn,
            QuietTurn {
                welcome: false,
                published_notice: true,
                mode: TurnMode {
                    may_be_silent: true,
                    fresh_session: false,
                },
                held: None,
                over: None,
                notice: None,
                pending: Vec::new(),
            },
        );
    }

    /// Como [`Self::mark_published_notice`], guardando el aviso mientras espera su turno.
    pub(super) fn mark_waiting_notice(&self, turn: TurnId, notice: WaitingNotice) {
        self.mark_published_notice(turn);
        if let Some(t) = lock(&self.quiet.turns).get_mut(&turn) {
            t.notice = Some(notice);
        }
    }

    pub(super) fn link_pending(&self, turn: TurnId, ids: Vec<omabot_proto::MessageId>) {
        if let Some(t) = lock(&self.quiet.turns).get_mut(&turn) {
            t.pending = ids;
        }
    }

    pub(super) fn pending_ids(&self, turns: &[TurnId]) -> Vec<omabot_proto::MessageId> {
        let entries = lock(&self.quiet.turns);
        turns
            .iter()
            .filter_map(|id| entries.get(id))
            .flat_map(|entry| entry.pending.iter().copied())
            .collect()
    }

    pub(super) fn take_pending(&self, turn: TurnId) -> Vec<omabot_proto::MessageId> {
        lock(&self.quiet.turns)
            .get_mut(&turn)
            .map(|t| std::mem::take(&mut t.pending))
            .unwrap_or_default()
    }

    pub(super) fn waiting_notice(&self, turn: TurnId) -> Option<WaitingNotice> {
        lock(&self.quiet.turns)
            .get(&turn)
            .and_then(|t| t.notice.clone())
    }

    pub(super) fn is_published_notice(&self, turn: TurnId) -> bool {
        lock(&self.quiet.turns)
            .get(&turn)
            .is_some_and(|q| q.published_notice)
    }

    /// Modo del turno (el de siempre si no se lanzó con uno).
    pub(crate) fn turn_mode(&self, turn: TurnId) -> TurnMode {
        lock(&self.quiet.turns)
            .get(&turn)
            .map(|t| t.mode)
            .unwrap_or_default()
    }

    /// Motor, modelo y herramientas propios del turno, si los tiene (#354).
    pub(crate) fn turn_override(&self, turn: TurnId) -> Option<TurnOverride> {
        lock(&self.quiet.turns)
            .get(&turn)
            .and_then(|t| t.over.clone())
    }

    /// El bot tal como corre el turno: con el motor y el modelo propios y solo las
    /// capacidades que deja el turno (#354). Sin nada propio, el mismo.
    pub(crate) fn bot_for_turn(&self, turn: TurnId, mut bot: Bot) -> Bot {
        if let Some(over) = self.turn_override(turn) {
            if over.own_engine {
                bot.engine = over.engine;
                bot.model = over.model;
            }
            if let Some(caps) = over.capabilities {
                // Con las capacidades de ahora: si el bot ha perdido alguna, tampoco la tiene
                // el turno.
                bot.capabilities = crate::tools::permissions::narrow(&bot.capabilities, &caps);
            }
        }
        bot
    }

    /// Publica el aviso retenido del turno, si lo hay (una sola vez).
    pub(crate) fn release_prompt(&self, turn: TurnId) {
        let held = lock(&self.quiet.turns)
            .get_mut(&turn)
            .and_then(|t| t.held.take());
        let Some(prompt) = held else {
            return;
        };
        if let Err(e) = self.db(|s| s.insert_message(&prompt)) {
            tracing::warn!(turn = %turn, "no se pudo publicar el aviso del turno: {e}");
            return;
        }
        self.emit(Event::MessageCreated { message: prompt });
    }

    /// Deja `text` como aviso de sistema en el canal directo de `bot` y le lanza un turno con
    /// `mode` (de rutina, #342: desatendido). Si el turno puede acabar en silencio, el aviso solo se publica cuando haya algo
    /// que contar (ver el módulo). Devuelve el id del turno.
    #[cfg(test)]
    pub(crate) fn post_quiet_notice(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        mode: TurnMode,
    ) -> Result<TurnId, String> {
        self.launch_notice(
            bot,
            text,
            mode,
            Notice::Published,
            TurnOrigin::Routine,
            None,
            None,
        )
    }

    /// Como [`Hub::post_quiet_notice`], con el origen del turno y su motor, modelo y
    /// herramientas propios (rutinas, #353, #354).
    pub(crate) fn post_routine_notice(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        mode: TurnMode,
        origin: TurnOrigin,
        over: Option<TurnOverride>,
        task_scope: Option<Option<omabot_proto::TaskId>>,
    ) -> Result<TurnId, String> {
        self.launch_notice(bot, text, mode, Notice::Published, origin, over, task_scope)
    }

    /// Como [`Hub::post_quiet_notice`], pero el aviso **nunca** se publica: en el canal solo
    /// queda la respuesta del bot, si la hay (el comentario del parte diario, #356).
    pub(crate) fn start_unposted_turn(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        mode: TurnMode,
    ) -> Result<TurnId, String> {
        let _admission = self.update.admit().map_err(|e| e.1)?;
        // El parte y lo que no se publica no son de ninguna tarea.
        self.launch_notice(
            bot,
            text,
            mode,
            Notice::Hidden,
            TurnOrigin::System,
            None,
            Some(None),
        )
    }

    pub(super) fn start_welcome_turn(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
    ) -> Result<TurnId, String> {
        let _admission = self.update.admit().map_err(|e| e.1)?;
        self.launch_notice(
            bot,
            text,
            TurnMode::default(),
            Notice::Welcome,
            TurnOrigin::System,
            None,
            None,
        )
    }

    pub(super) fn is_welcome_turn(&self, turn: TurnId) -> bool {
        lock(&self.quiet.turns)
            .get(&turn)
            .is_some_and(|q| q.welcome)
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_notice(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        mode: TurnMode,
        notice: Notice,
        origin: TurnOrigin,
        over: Option<TurnOverride>,
        task_scope: Option<Option<omabot_proto::TaskId>>,
    ) -> Result<TurnId, String> {
        let channel_id = bot
            .channel_id
            .ok_or_else(|| format!("{} no tiene canal", bot.name))?;
        let channel = self
            .db(|s| s.find_channel(&channel_id.to_string()))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no existe el canal de {}", bot.name))?;
        let prompt = Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text,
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
        let publish = notice == Notice::Published;
        if publish && !mode.may_be_silent {
            self.db(|s| s.insert_message(&prompt))
                .map_err(|e| e.to_string())?;
        }
        let reply_id = self.new_turn(bot.id);
        if let Some(task) = task_scope {
            self.bind_turn_task(reply_id, task);
        }
        lock(&self.quiet.turns).insert(
            reply_id,
            QuietTurn {
                welcome: notice == Notice::Welcome,
                published_notice: false,
                mode,
                held: (publish && mode.may_be_silent).then(|| prompt.clone()),
                over,
                notice: None,
                pending: Vec::new(),
            },
        );
        if publish && !mode.may_be_silent {
            self.emit(Event::MessageCreated {
                message: prompt.clone(),
            });
        }
        tokio::spawn(self.clone().run_turn(Box::new(TurnJob {
            bot: bot.clone(),
            channel,
            prompt,
            reply_id,
            origin,
        })));
        Ok(reply_id)
    }
}
