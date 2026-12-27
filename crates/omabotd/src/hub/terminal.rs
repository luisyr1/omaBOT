//! Pasar la sesión de un bot a la terminal y devolverla (#313).
//!
//! - **Paso** (`session_handoff`, solo la persona: no hay herramienta de bots que lo haga).
//!   Si el bot no está en un turno, la sesión de su motor en ese canal queda «en la
//!   terminal» y el daemon devuelve la orden interactiva que la retoma en el directorio de los
//!   turnos del bot (ver `omabot_engines::TerminalSession`). Con Claude Code y Codex lleva
//!   además el servidor MCP de omaBOT con un token propio que vive lo que el paso.
//! - **Mientras tanto**, los turnos nuevos del bot esperan en cola, en su orden (ver
//!   [`Hub::wait_terminal`], en `run_turn`). Es por bot y no solo por canal: los turnos de
//!   otros canales trabajarían en el mismo directorio (el worktree de su tarea) a la vez que
//!   la persona. Un bot tiene como mucho una sesión en la terminal.
//! - **Vuelta** (`session_return`) o **caducidad** (`OMABOT_TERMINAL_MINUTES`, 240 por
//!   defecto): se revoca el token, se mira si el motor guardó otra sesión (Claude Code, por
//!   sus transcripciones), se deja un mensaje de sistema en el canal (que queda en la línea de
//!   tiempo), el siguiente turno lleva un aviso en su prompt de sistema («revisa `git status`»)
//!   y se atiende la cola.
//!
//! El estado vive en memoria: si el daemon se reinicia, la sesión vuelve sola a omaBOT.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use omabot_engines::{Engine, TerminalSession};
use omabot_proto::{
    Author, Bot, BotId, BotState, Channel, ChannelId, DEFAULT_HANDOFF_MINUTES, ErrorCode, Event,
    MAX_HANDOFF_MINUTES, Message, SessionHandoff, SessionReturn, now_ms,
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

use super::{Failure, Hub, bad, cancel_requested, lock, not_found};
use crate::tools::ToolSession;

type Key = (BotId, ChannelId);

/// Sesión que tiene la persona en la terminal.
struct Handoff {
    channel_id: ChannelId,
    engine: Arc<dyn Engine>,
    /// Sesión que abrió la orden.
    session_id: String,
    resumed: bool,
    /// Sesión guardada del bot al pasarla.
    previous: Option<String>,
    scope: String,
    cwd: PathBuf,
    started_ms: i64,
    started: SystemTime,
    expires: Instant,
    /// Lo que la sesión ha leído de fuera con herramientas de omaBOT (#1665): en la terminal
    /// no hay turno que lo apunte.
    read: super::outflow::Read,
    /// Por qué está contaminada, si lo está.
    tainted: Option<String>,
    /// Token de herramientas de la terminal: se revoca al soltarlo.
    _tools: Option<ToolSession>,
    /// El equipo no se suspende mientras la persona tiene la sesión (#386).
    _awake: crate::awake::AwakeHold,
}

/// Cómo vuelve una sesión de la terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandoffEnd {
    /// La devuelve la persona (`session_return`).
    Returned,
    /// Se agota su plazo.
    Expired,
    /// Se apaga el daemon (#25).
    Shutdown,
}

/// Estado de los pasos a la terminal.
pub(crate) struct TerminalState {
    /// Por bot: como mucho una sesión en la terminal cada uno.
    active: Mutex<HashMap<BotId, Handoff>>,
    /// Aviso para el prompt de sistema del siguiente turno tras recuperar la sesión.
    notes: Mutex<HashMap<Key, String>>,
    /// Se avisa al devolver o caducar una sesión (los turnos en cola vuelven a mirar).
    changed: Notify,
    /// Plazo por defecto (`OMABOT_TERMINAL_MINUTES`).
    ttl: Mutex<Duration>,
}

impl TerminalState {
    pub(crate) fn from_env() -> Self {
        let minutes = std::env::var("OMABOT_TERMINAL_MINUTES")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|m| *m > 0)
            .unwrap_or(DEFAULT_HANDOFF_MINUTES)
            .min(MAX_HANDOFF_MINUTES);
        Self {
            active: Mutex::new(HashMap::new()),
            notes: Mutex::new(HashMap::new()),
            changed: Notify::new(),
            ttl: Mutex::new(Duration::from_secs(u64::from(minutes) * 60)),
        }
    }
}

/// «3 min», «1 h 20 min», «menos de un minuto».
fn human_duration(ms: u64) -> String {
    let min = ms / 60_000;
    match (min / 60, min % 60) {
        (0, 0) => "menos de un minuto".into(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

impl Hub {
    /// Canal de la sesión: el indicado o el directo del bot.
    pub(super) fn terminal_channel(
        &self,
        bot: &Bot,
        channel: Option<&str>,
    ) -> Result<Channel, Failure> {
        let reference = match channel.map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => c.to_owned(),
            None => bot
                .channel_id
                .ok_or_else(|| bad(format!("{} no tiene canal directo: indica uno", bot.name)))?
                .to_string(),
        };
        let channel = self
            .dbx(|s| s.find_channel(&reference))?
            .ok_or_else(|| not_found(format!("no existe el canal {reference}")))?;
        if channel.bot_id.is_some_and(|b| b != bot.id) {
            return Err(bad(format!(
                "#{} es el canal directo de otro bot, no de {}",
                channel.name, bot.name
            )));
        }
        Ok(channel)
    }

    /// Pasa la sesión de `bot_id` en `channel` a la terminal de la persona.
    pub(super) async fn session_handoff(
        &self,
        bot_id: BotId,
        channel: Option<String>,
        minutes: Option<u32>,
        expected_task: Option<omabot_proto::TaskId>,
    ) -> Result<SessionHandoff, Failure> {
        let bot = self.active_bot(bot_id)?;
        let channel = self.terminal_channel(&bot, channel.as_deref())?;
        let engine_id = self.resolve_engine(&bot.engine).to_owned();
        if !omabot_engines::supports_terminal(&engine_id) {
            return Err(bad(format!(
                "{} usa el motor {engine_id}, que no puede abrir su sesión en una terminal \
                 (sí pueden Claude Code, Codex y Grok)",
                bot.name
            )));
        }
        let engine = self
            .engine_for(&bot)
            .await
            .map_err(|e| (ErrorCode::Engine, e))?;
        let ttl = match minutes {
            Some(0) => return Err(bad("el plazo tiene que ser de al menos un minuto")),
            Some(m) => Duration::from_secs(u64::from(m.min(MAX_HANDOFF_MINUTES)) * 60),
            None => *lock(&self.terminal.ttl),
        };
        let key = (bot.id, channel.id);
        if self.in_terminal(bot.id) {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "{} ya tiene una sesión en la terminal: devuélvela antes (omabot terminal \
                     --devolver {})",
                    bot.name, bot.name
                ),
            ));
        }
        // Ningún turno del bot a la vez que la terminal: se retiene su cerrojo mientras se
        // prepara el paso; los turnos que lleguen después esperan a que se devuelva.
        let turn_lock = lock(&self.bot_turns).entry(bot.id).or_default().clone();
        let Ok(_held) = turn_lock.try_lock() else {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "{} está en pleno turno: espera a que termine o páralo (omabot cancel {})",
                    bot.name, bot.name
                ),
            ));
        };
        let cwd = if let Some(task_id) = expected_task {
            // No caer en el workdir del bot ni abrir por error la tarea siguiente.
            self.assigned_open_task(bot.id, task_id)
                .and_then(|task| self.valid_task_worktree(&task))
                .ok_or_else(|| {
                    (
                        ErrorCode::Conflict,
                        "el worktree de esta tarea ya no está activo para el bot".into(),
                    )
                })?
        } else {
            match self
                .turn_workdir(&bot, Some(&channel), &mut String::new())
                .await
            {
                Some(dir) => dir,
                None => self
                    .bot_turn_dir(bot.id)
                    .map_err(|e| (ErrorCode::Internal, e))?,
            }
        };
        let task = self
            .turn_task_worktree(bot.id, Some(&cwd))
            .and_then(|path| uuid::Uuid::parse_str(path.file_name()?.to_str()?).ok());
        let scope = super::session_scope(
            Some(&cwd),
            task,
            task.is_some() && bot.capabilities.iter().any(|c| c == omabot_proto::CAP_DEV),
        );
        let (previous, rotated) =
            self.dbx(|s| super::scoped_session(s, &bot, channel.id, engine.name(), &scope))?;
        if rotated {
            self.post_channel_note(&channel, "La sesión anterior pertenece a otra raíz o no tiene una raíz acreditada. La terminal abre una sesión nueva; el historial sigue en el chat.");
        }
        // Herramientas de omaBOT por MCP, para los motores que las reciben en los turnos.
        let tools = if matches!(
            engine.name(),
            omabot_engines::ENGINE_CLAUDE
                | omabot_engines::ENGINE_CODEX
                | omabot_engines::ENGINE_CODEX_APP
        ) {
            self.tools
                .open_terminal_session(&bot, ttl)
                .map_err(|e| (ErrorCode::Internal, format!("token de herramientas: {e}")))?
        } else {
            None
        };
        let session = TerminalSession {
            session_id: previous.clone(),
            new_session_id: Uuid::now_v7().to_string(),
            mcp_servers: tools.iter().map(|t| t.server().clone()).collect(),
        };
        let use_env = engine.name() == omabot_engines::ENGINE_CLAUDE
            && self.claude_setup_reference()?.is_some();
        self.reconcile_engine_home(engine.as_ref(), use_env)
            .await
            .map_err(|e| (ErrorCode::Engine, e))?;
        let command = engine.terminal_command(&session).map_err(bad)?;
        let tool_token = tools.as_ref().and_then(|t| {
            t.server()
                .env
                .iter()
                .find(|(k, _)| k == omabot_proto::ENV_TOOL_TOKEN)
                .map(|(_, v)| omabot_proto::ToolToken::new(v))
        });
        let started_ms = now_ms();
        let handoff = SessionHandoff {
            bot_id: bot.id,
            channel_id: channel.id,
            engine: engine.name().to_owned(),
            session_id: command.session_id.clone(),
            resumed: command.resumed,
            cwd: cwd.to_string_lossy().into_owned(),
            argv: command.argv,
            tool_token,
            started_at_ms: started_ms,
            expires_at_ms: started_ms + ttl.as_millis() as i64,
        };
        lock(&self.terminal.active).insert(
            bot.id,
            Handoff {
                channel_id: channel.id,
                engine,
                session_id: command.session_id,
                resumed: command.resumed,
                previous,
                scope,
                cwd,
                started_ms,
                started: SystemTime::now(),
                expires: Instant::now() + ttl,
                read: super::outflow::Read::NONE,
                tainted: None,
                _tools: tools,
                _awake: self
                    .awake
                    .hold_for(crate::awake::Work::Terminal, Some(bot.id), None),
            },
        );
        lock(&self.terminal.notes).remove(&key);
        tracing::info!(bot = %bot.id, channel = %channel.id, "sesión pasada a la terminal");
        self.set_state(bot.id, BotState::Blocked);
        self.terminal_notice(
            &bot,
            &channel,
            format!(
                "La persona ha abierto la sesión de {} en la terminal. Lo que se le pida espera \
                 en cola hasta que la devuelva (como mucho, {}).",
                bot.name,
                human_duration(ttl.as_millis() as u64)
            ),
        );
        Ok(handoff)
    }

    /// Devuelve a omaBOT la sesión que tenía la persona en la terminal. Sin `channel`, la que
    /// tenga el bot, sea del canal que sea.
    pub(super) fn session_return(
        &self,
        bot_id: BotId,
        channel: Option<String>,
    ) -> Result<SessionReturn, Failure> {
        let bot = self.active_bot(bot_id)?;
        let wanted = match channel.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => Some(self.terminal_channel(&bot, Some(c))?),
            None => None,
        };
        let handoff = {
            let mut active = lock(&self.terminal.active);
            match active.remove(&bot.id) {
                Some(h) if wanted.as_ref().is_none_or(|c| c.id == h.channel_id) => h,
                Some(h) => {
                    active.insert(bot.id, h);
                    return Err(bad(format!(
                        "la sesión de {} en la terminal es de otro canal",
                        bot.name
                    )));
                }
                None => {
                    return Err(not_found(format!(
                        "la sesión de {} no estaba en la terminal (o ya caducó)",
                        bot.name
                    )));
                }
            }
        };
        let channel = match wanted {
            Some(c) => c,
            None => match self.dbx(|s| s.find_channel(&handoff.channel_id.to_string()))? {
                Some(c) => c,
                None => {
                    // El canal ya no existe: basta con soltarla.
                    self.terminal.changed.notify_waiters();
                    return Err(not_found("el canal de la sesión ya no existe"));
                }
            },
        };
        Ok(self.close_handoff(&bot, &channel, handoff, HandoffEnd::Returned))
    }

    /// Cierra un paso a la terminal (devuelto o caducado): sesión, aviso y cola.
    fn close_handoff(
        &self,
        bot: &Bot,
        channel: &Channel,
        h: Handoff,
        end: HandoffEnd,
    ) -> SessionReturn {
        let expired = end != HandoffEnd::Returned;
        let duration_ms = (now_ms() - h.started_ms).max(0) as u64;
        // ¿Guardó el motor otra sesión (la persona abrió una nueva)? Si no, la de la orden,
        // salvo que fuera nueva y nunca llegara a existir.
        let session = h
            .engine
            .latest_session(&h.cwd, h.started)
            .or_else(|| h.resumed.then(|| h.session_id.clone()));
        let changed = session.is_some() && session != h.previous;
        if let Some(sid) = session.as_deref().filter(|_| changed)
            && let Err(e) = self.db(|s| {
                super::save_scoped_session(s, bot.id, channel.id, h.engine.name(), sid, &h.scope)
            })
        {
            tracing::error!("no se pudo guardar la sesión del motor: {e}");
        }
        let queued = self.queued_turns(bot.id);
        let took = human_duration(duration_ms);
        let mut text = if end == HandoffEnd::Shutdown {
            format!(
                "omaBOT se apaga con la sesión de {} en la terminal desde hace {took}: la \
                 recupera. La orden de la terminal se queda sin las herramientas de omaBOT; \
                 sigue en el chat cuando vuelva a arrancar.",
                bot.name
            )
        } else if expired {
            format!(
                "La sesión de {} en la terminal ha caducado tras {took} sin devolverse: omaBOT \
                 la recupera.",
                bot.name
            )
        } else {
            format!(
                "La persona ha devuelto la sesión de {} tras {took} en la terminal.",
                bot.name
            )
        };
        if changed && h.previous.is_some() {
            text.push_str(" Siguió en otra sesión del motor: el bot continúa en esa.");
        }
        if queued > 0 {
            text.push_str(&format!(
                " {} atiende ahora {} en cola.",
                bot.name,
                if queued == 1 {
                    "el mensaje".to_owned()
                } else {
                    format!("los {queued} mensajes")
                }
            ));
        }
        self.terminal_notice(bot, channel, text);
        lock(&self.terminal.notes).insert(
            (bot.id, channel.id),
            format!(
                "\n\n# Terminal\n\nLa persona ha trabajado en esta sesión desde una terminal \
                 ({took}{}). Lo que habló está en la conversación, pero puede haber cambiado \
                 ficheros o ramas: revisa `git status` antes de seguir.",
                match end {
                    HandoffEnd::Returned => "",
                    HandoffEnd::Expired => "; caducó sin devolverse",
                    HandoffEnd::Shutdown => "; omaBOT se reinició sin que se devolviera",
                }
            ),
        );
        tracing::info!(bot = %bot.id, channel = %channel.id, expired, "sesión recuperada de la terminal");
        if queued == 0 && !self.bot_has_running_turn(bot.id) {
            self.set_state(bot.id, BotState::Idle);
        }
        self.terminal.changed.notify_waiters();
        SessionReturn {
            bot_id: bot.id,
            channel_id: channel.id,
            engine: h.engine.name().to_owned(),
            session_id: session,
            session_changed: changed,
            duration_ms,
            queued,
        }
    }

    /// Mensaje de sistema en `channel`, apuntado en la línea de tiempo de `bot`.
    fn terminal_notice(&self, bot: &Bot, channel: &Channel, text: String) {
        let msg = Message {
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
        if let Err(e) = self.db(|s| s.insert_message(&msg)) {
            tracing::error!("no se pudo guardar el aviso de la terminal: {e}");
            return;
        }
        self.record_message(bot.id, &msg);
        self.emit(Event::MessageCreated { message: msg });
    }

    /// Turnos del bot que esperan en cola.
    fn queued_turns(&self, bot_id: BotId) -> u32 {
        lock(&self.turns)
            .values()
            .filter(|t| t.bot_id == bot_id && *t.status.borrow() == super::TurnStatus::Queued)
            .count() as u32
    }

    /// Hasta cuándo tiene el bot una sesión en la terminal (`None`: no la tiene). Si ha
    /// caducado, la recupera aquí mismo.
    fn terminal_deadline(&self, bot_id: BotId) -> Option<Instant> {
        let expired = {
            let mut active = lock(&self.terminal.active);
            match active.get(&bot_id) {
                None => return None,
                Some(h) if h.expires > Instant::now() => return Some(h.expires),
                Some(_) => active.remove(&bot_id)?,
            }
        };
        let bot = self.db(|s| s.get_bot(bot_id)).ok().flatten();
        let channel = self
            .db(|s| s.find_channel(&expired.channel_id.to_string()))
            .ok()
            .flatten();
        match (bot, channel) {
            (Some(bot), Some(channel)) => {
                self.close_handoff(&bot, &channel, expired, HandoffEnd::Expired);
            }
            // El bot o el canal ya no existen: basta con soltarla.
            _ => self.terminal.changed.notify_waiters(),
        }
        None
    }

    /// Al apagar el daemon (#25): recupera las sesiones que siguen en la terminal, con su aviso
    /// en el canal y la sesión del motor guardada si cambió. Si no, se perderían en silencio:
    /// el estado de los pasos vive en memoria. Devuelve cuántas.
    pub(super) fn reclaim_terminals(&self) -> usize {
        let all: Vec<(BotId, Handoff)> = lock(&self.terminal.active).drain().collect();
        let n = all.len();
        for (bot_id, h) in all {
            let bot = self.db(|s| s.get_bot(bot_id)).ok().flatten();
            let channel = self
                .db(|s| s.find_channel(&h.channel_id.to_string()))
                .ok()
                .flatten();
            if let (Some(bot), Some(channel)) = (bot, channel) {
                self.close_handoff(&bot, &channel, h, HandoffEnd::Shutdown);
            }
        }
        if n > 0 {
            tracing::info!(sesiones = n, "apagado: sesiones recuperadas de la terminal");
            self.terminal.changed.notify_waiters();
        }
        n
    }

    /// ¿Tiene `bot_id` una sesión en la terminal?
    /// Contamina la sesión que `bot_id` tiene en la terminal, si la tiene (#1665).
    pub(super) fn taint_terminal(&self, bot_id: BotId, source: super::outflow::Source, why: &str) {
        let first = {
            let mut active = lock(&self.terminal.active);
            let Some(handoff) = active.get_mut(&bot_id) else {
                return;
            };
            handoff.read = handoff.read.union(super::outflow::Read::direct(source));
            let first = handoff.tainted.is_none();
            if first {
                handoff.tainted = Some(why.to_owned());
            }
            first
        };
        if first {
            tracing::info!(bot = %bot_id, "sesión en la terminal contaminada: {why}");
            self.record_notice(
                bot_id,
                &format!(
                    "Sesión en la terminal contaminada: {why}. Hasta que vuelva, no valen la \
                     concesión de la bóveda ni las órdenes en segundo plano por regla."
                ),
            );
        }
    }

    /// Lo que ha leído la sesión de `bot_id` en la terminal (vacío si no la tiene).
    pub(super) fn terminal_reading(&self, bot_id: BotId) -> (super::outflow::Read, Option<String>) {
        lock(&self.terminal.active)
            .get(&bot_id)
            .map(|h| (h.read, h.tainted.clone()))
            .unwrap_or_default()
    }

    pub(super) fn in_terminal(&self, bot_id: BotId) -> bool {
        self.terminal_deadline(bot_id).is_some()
    }

    /// Espera mientras el bot tenga una sesión en la terminal. Devuelve `true` si se canceló
    /// el turno mientras esperaba.
    pub(super) async fn wait_terminal(
        &self,
        bot_id: BotId,
        cancel: &mut watch::Receiver<bool>,
    ) -> bool {
        let mut first = true;
        loop {
            let changed = self.terminal.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let Some(deadline) = self.terminal_deadline(bot_id) else {
                return false;
            };
            if std::mem::take(&mut first) {
                tracing::debug!(bot = %bot_id, "turno en cola: la sesión está en la terminal");
                self.set_state(bot_id, BotState::Blocked);
            }
            tokio::select! {
                biased;
                () = cancel_requested(cancel) => return true,
                () = &mut changed => {}
                () = tokio::time::sleep_until(deadline.into()) => {}
            }
        }
    }

    /// Aviso para el prompt de sistema del primer turno tras recuperar la sesión.
    pub(super) fn take_terminal_note(
        &self,
        bot_id: BotId,
        channel_id: ChannelId,
    ) -> Option<String> {
        lock(&self.terminal.notes).remove(&(bot_id, channel_id))
    }

    #[cfg(test)]
    pub(crate) fn set_terminal_ttl(&self, ttl: Duration) {
        *lock(&self.terminal.ttl) = ttl;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::TurnId;
    use omabot_proto::{Reply, Request};

    #[test]
    fn durations_read_well() {
        assert_eq!(human_duration(10_000), "menos de un minuto");
        assert_eq!(human_duration(3 * 60_000), "3 min");
        assert_eq!(human_duration(60 * 60_000), "1 h");
        assert_eq!(human_duration(80 * 60_000), "1 h 20 min");
    }

    async fn ask(hub: &Hub, req: Request) -> Reply {
        hub.handle(req).await.0
    }

    /// Envía `text` al canal directo de `bot` y lanza su turno en segundo plano.
    async fn send(hub: &Arc<Hub>, bot: &Bot, text: &str) -> TurnId {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        match after {
            crate::hub::After::RunTurn(job) => {
                tokio::spawn(hub.clone().run_turn(job));
            }
            // Bot ocupado (#357): el mensaje espera en su cola, que ya se atiende sola.
            crate::hub::After::Nothing => {}
            _ => panic!("esperaba un turno"),
        }
        reply_id
    }

    async fn status(hub: &Hub, turn: TurnId, wait: Duration) -> crate::hub::TurnStatus {
        hub.await_turn(turn, wait).await.unwrap().1
    }

    fn handoff(bot: &Bot) -> Request {
        Request::SessionHandoff {
            bot_id: bot.id,
            channel: None,
            minutes: None,
        }
    }

    fn give_back(bot: &Bot) -> Request {
        Request::SessionReturn {
            bot_id: bot.id,
            channel: None,
        }
    }

    fn notices(hub: &Hub, bot: &Bot) -> Vec<String> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::System)
            .map(|m| m.text)
            .collect()
    }

    /// Bot con el motor falso que ya ha hablado (tiene sesión).
    async fn bot_with_session(hub: &Arc<Hub>) -> (Bot, String) {
        let bot = hub.test_bot("Pixel", &[]);
        let first = send(hub, &bot, "hola").await;
        assert!(matches!(
            status(hub, first, Duration::from_secs(5)).await,
            crate::hub::TurnStatus::Done { .. }
        ));
        let session = hub
            .db(|s| s.engine_session(bot.id, bot.channel_id.unwrap(), "fake"))
            .unwrap()
            .expect("sesión del motor falso");
        (bot, session)
    }

    fn assert_error(reply: Reply, expected: ErrorCode, text: &str) {
        match reply {
            Reply::Error { code, message, .. } => {
                assert_eq!(code, expected, "{message}");
                assert!(message.contains(text), "{message}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn handoff_queues_turns_and_return_drains_them() {
        let hub = Hub::for_tests();
        let (bot, session) = bot_with_session(&hub).await;
        let h = match ask(&hub, handoff(&bot)).await {
            Reply::SessionHandoff { handoff } => handoff,
            other => panic!("{other:?}"),
        };
        assert_eq!(h.engine, "fake");
        assert_eq!(h.session_id, session);
        assert!(h.resumed);
        assert_eq!(h.argv, ["true"]);
        // El motor falso no recibe herramientas: sin token.
        assert!(h.tool_token.is_none());
        assert!(h.expires_at_ms > h.started_at_ms);
        assert_eq!(hub.states.lock().unwrap()[&bot.id], BotState::Blocked);
        assert!(notices(&hub, &bot)[0].contains("en la terminal"));
        // Otra vez: ya está.
        assert_error(
            ask(&hub, handoff(&bot)).await,
            ErrorCode::Conflict,
            "ya tiene",
        );

        // Los mensajes esperan en cola.
        let a = send(&hub, &bot, "uno").await;
        let b = send(&hub, &bot, "dos /system").await;
        let wait = Duration::from_millis(200);
        assert_eq!(status(&hub, a, wait).await, crate::hub::TurnStatus::Queued);
        assert_eq!(status(&hub, b, wait).await, crate::hub::TurnStatus::Queued);

        let r = match ask(&hub, give_back(&bot)).await {
            Reply::SessionReturned { returned } => returned,
            other => panic!("{other:?}"),
        };
        assert_eq!(r.queued, 2);
        assert_eq!(r.session_id.as_deref(), Some(session.as_str()));
        assert!(!r.session_changed);
        let all = notices(&hub, &bot);
        let back = all.last().unwrap();
        assert!(back.contains("ha devuelto la sesión"), "{back}");
        assert!(back.contains("los 2 mensajes"), "{back}");
        // Se atiende la cola; el primer turno lleva el aviso en su prompt de sistema.
        let done = |s| matches!(s, crate::hub::TurnStatus::Done { .. });
        assert!(done(status(&hub, a, Duration::from_secs(5)).await));
        match status(&hub, b, Duration::from_secs(5)).await {
            // El aviso va una sola vez: en el turno de «uno», no en el de «dos».
            crate::hub::TurnStatus::Done { text } => assert!(!text.contains("# Terminal")),
            other => panic!("{other:?}"),
        }
        // Devolverla otra vez: ya no está.
        assert_error(
            ask(&hub, give_back(&bot)).await,
            ErrorCode::NotFound,
            "no estaba",
        );
        // La línea de tiempo tiene los avisos.
        let (timeline, _) = hub.db(|s| s.bot_timeline(bot.id, None, 200)).unwrap();
        let notes = timeline
            .iter()
            .filter(|e| {
                matches!(
                    &e.item,
                    omabot_proto::TimelineItem::Message {
                        author: Author::System,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(notes, 2);
    }

    #[tokio::test]
    async fn the_note_reaches_the_next_system_prompt() {
        let hub = Hub::for_tests();
        let (bot, _) = bot_with_session(&hub).await;
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        assert!(matches!(
            ask(&hub, give_back(&bot)).await,
            Reply::SessionReturned { .. }
        ));
        let t = send(&hub, &bot, "/system").await;
        match status(&hub, t, Duration::from_secs(5)).await {
            crate::hub::TurnStatus::Done { text } => {
                assert!(text.contains("# Terminal"), "{text}");
                assert!(text.contains("git status"), "{text}");
            }
            other => panic!("{other:?}"),
        }
        let t = send(&hub, &bot, "/system").await;
        match status(&hub, t, Duration::from_secs(5)).await {
            crate::hub::TurnStatus::Done { text } => assert!(!text.contains("# Terminal")),
            other => panic!("{other:?}"),
        }
    }

    /// #1665, punto 3: en la terminal no hay turno; lo que la sesión lee de fuera con las
    /// herramientas de omaBOT queda apuntado en ella, y con ello dejan de valer la concesión
    /// de la bóveda y las órdenes en segundo plano por regla.
    #[tokio::test]
    async fn a_terminal_session_can_be_tainted() {
        use crate::hub::outflow::{Act, Verdict};
        let hub = Hub::for_tests();
        let (bot, _) = bot_with_session(&hub).await;
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        assert_eq!(
            hub.turn_info(bot.id).verdict(&Act::Vault),
            Verdict::Continue
        );
        hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
        let info = hub.turn_info(bot.id);
        assert!(info.tainted.as_deref().unwrap().contains("web_fetch"));
        assert_eq!(info.origin, None);
        assert_eq!(info.verdict(&Act::Vault), Verdict::Ask);
        // Al devolverla, el bot vuelve a estar fuera de un turno y limpio.
        ask(&hub, give_back(&bot)).await;
        assert!(hub.turn_info(bot.id).tainted.is_none());
    }

    #[tokio::test]
    async fn a_forgotten_handoff_expires() {
        let hub = Hub::for_tests();
        let (bot, _) = bot_with_session(&hub).await;
        hub.set_terminal_ttl(Duration::from_millis(300));
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        let t = send(&hub, &bot, "¿sigues?").await;
        assert_eq!(
            status(&hub, t, Duration::from_millis(100)).await,
            crate::hub::TurnStatus::Queued
        );
        // Caduca sola y el turno sigue.
        assert!(matches!(
            status(&hub, t, Duration::from_secs(5)).await,
            crate::hub::TurnStatus::Done { .. }
        ));
        assert!(
            notices(&hub, &bot)
                .iter()
                .any(|n| n.contains("ha caducado"))
        );
        assert_error(
            ask(&hub, give_back(&bot)).await,
            ErrorCode::NotFound,
            "caducó",
        );
        // Caducada sin turnos que esperen: se nota al mirar.
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(!hub.in_terminal(bot.id));
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
    }

    #[tokio::test]
    async fn restart_drops_the_terminal_lease_but_keeps_the_engine_session() {
        let dir = tempfile::tempdir().unwrap();
        let start = || {
            Hub::for_tests_in(
                dir.path().to_path_buf(),
                omabot_store::Store::open(dir.path()).unwrap(),
            )
        };
        let hub = start();
        let (bot, session) = bot_with_session(&hub).await;
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        assert!(hub.in_terminal(bot.id));
        drop(hub); // No se devuelve la terminal ni se hace un cierre ordenado.

        let hub = start();
        assert!(!hub.in_terminal(bot.id));
        assert_error(
            ask(&hub, give_back(&bot)).await,
            ErrorCode::NotFound,
            "caducó",
        );
        let Reply::SessionHandoff { handoff: new } = ask(&hub, handoff(&bot)).await else {
            panic!("el paso anterior no debería impedir uno nuevo");
        };
        assert_eq!(new.session_id, session);
        assert!(matches!(
            ask(&hub, give_back(&bot)).await,
            Reply::SessionReturned { .. }
        ));
    }

    #[tokio::test]
    async fn shutdown_reclaims_the_session_with_a_notice() {
        let hub = Hub::for_tests();
        let (bot, _) = bot_with_session(&hub).await;
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        // Un turno en cola detrás de la terminal: el apagado lo cancela.
        let t = send(&hub, &bot, "¿sigues?").await;
        hub.shutdown().await;
        assert_eq!(
            status(&hub, t, Duration::from_secs(5)).await,
            crate::hub::TurnStatus::Cancelled
        );
        assert!(!hub.in_terminal(bot.id));
        assert!(
            notices(&hub, &bot)
                .iter()
                .any(|n| n.contains("omaBOT se apaga")),
            "{:?}",
            notices(&hub, &bot)
        );
    }

    #[tokio::test]
    async fn queued_turns_can_be_cancelled_and_busy_bots_are_not_handed_off() {
        let hub = Hub::for_tests();
        let (bot, _) = bot_with_session(&hub).await;
        // En pleno turno (cerrojo retenido): conflicto.
        let held = {
            let m = lock(&hub.bot_turns).entry(bot.id).or_default().clone();
            m.lock_owned().await
        };
        assert_error(
            ask(&hub, handoff(&bot)).await,
            ErrorCode::Conflict,
            "pleno turno",
        );
        drop(held);
        assert!(matches!(
            ask(&hub, handoff(&bot)).await,
            Reply::SessionHandoff { .. }
        ));
        let t = send(&hub, &bot, "uno").await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let cancelled = hub.cancel_turns(Some(bot.id), None).await.unwrap();
        assert_eq!(cancelled, vec![t]);
        assert_eq!(
            status(&hub, t, Duration::from_secs(5)).await,
            crate::hub::TurnStatus::Cancelled
        );
        match ask(&hub, give_back(&bot)).await {
            Reply::SessionReturned { returned } => assert_eq!(returned.queued, 0),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_session_in_another_channel_blocks_the_bot_and_comes_back_without_naming_it() {
        let hub = Hub::for_tests();
        let (bot, _) = bot_with_session(&hub).await;
        // En #general aún no ha hablado: el motor falso no tiene qué retomar.
        let in_general = |bot: &Bot| Request::SessionHandoff {
            bot_id: bot.id,
            channel: Some("general".into()),
            minutes: Some(5),
        };
        assert_error(
            ask(&hub, in_general(&bot)).await,
            ErrorCode::BadRequest,
            "escríbele",
        );
        let general = hub.db(|s| s.find_channel("general")).unwrap().unwrap();
        let cwd = hub.bot_turn_dir(bot.id).unwrap();
        let scope = super::super::session_scope(Some(&cwd), None, false);
        hub.db(|s| {
            super::super::save_scoped_session(s, bot.id, general.id, "fake", "s-general", &scope)
        })
        .unwrap();
        match ask(&hub, in_general(&bot)).await {
            Reply::SessionHandoff { handoff } => {
                assert_eq!(handoff.channel_id, general.id);
                assert_eq!(handoff.session_id, "s-general");
                assert_eq!(handoff.expires_at_ms - handoff.started_at_ms, 5 * 60_000);
            }
            other => panic!("{other:?}"),
        }
        // Su canal directo también espera: es el mismo bot (y el mismo directorio).
        let t = send(&hub, &bot, "¿y aquí?").await;
        assert_eq!(
            status(&hub, t, Duration::from_millis(150)).await,
            crate::hub::TurnStatus::Queued
        );
        // Devolverla nombrando otro canal: error; sin nombrarlo: la que tenga.
        assert_error(
            ask(
                &hub,
                Request::SessionReturn {
                    bot_id: bot.id,
                    channel: Some(bot.channel_id.unwrap().to_string()),
                },
            )
            .await,
            ErrorCode::BadRequest,
            "otro canal",
        );
        match ask(&hub, give_back(&bot)).await {
            Reply::SessionReturned { returned } => {
                assert_eq!(returned.channel_id, general.id);
                assert_eq!(returned.queued, 1);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            status(&hub, t, Duration::from_secs(5)).await,
            crate::hub::TurnStatus::Done { .. }
        ));
    }

    #[tokio::test]
    async fn engines_without_a_session_to_resume_say_so() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Nuevo", &[]);
        assert_error(
            ask(&hub, handoff(&bot)).await,
            ErrorCode::BadRequest,
            "escríbele",
        );
        // Y nada queda bloqueado.
        assert!(!hub.in_terminal(bot.id));
    }

    #[tokio::test]
    async fn unsupported_engine_is_a_clear_error() {
        let hub = Hub::for_tests();
        let bot = hub
            .create_bot(omabot_proto::BotSpec {
                engine: Some("ollama".into()),
                ..omabot_proto::BotSpec::new("Lumi")
            })
            .unwrap();
        match ask(
            &hub,
            Request::SessionHandoff {
                bot_id: bot.id,
                channel: None,
                minutes: None,
            },
        )
        .await
        {
            Reply::Error { code, message, .. } => {
                assert_eq!(code, ErrorCode::BadRequest);
                assert!(message.contains("ollama"), "{message}");
                assert!(message.contains("no puede abrir"), "{message}");
            }
            other => panic!("{other:?}"),
        }
    }
}
