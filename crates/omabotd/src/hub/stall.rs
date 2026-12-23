//! Vigilante de turnos atascados (#359).
//!
//! Mide el **silencio** del motor, no la duración del turno: cada evento (texto, herramienta,
//! resultado, aviso de límite) pone el reloj a cero. Mientras el bot espera a la persona (un
//! permiso o una pregunta: estado `waiting_approval`) o a un límite de frecuencia (`blocked`),
//! ni a un hueco de compilación de `task_check`, el silencio no cuenta.
//!
//! - A los pocos segundos del principio del turno sin nada del modelo (20 s por defecto,
//!   `OMABOT_QUIET_HINT_SECS`), la actividad `engine_quiet` le dice a la app «sin novedades»:
//!   no se guarda ni avisa a nadie.
//! - Tras `OMABOT_STUCK_MINUTES` (10 por defecto) sin eventos, el turno queda como atascado: un
//!   aviso en el canal del turno, la actividad `engine_stalled` en la línea de tiempo, un aviso
//!   al Coordinador y un elemento en la bandeja con dos acciones, «Seguir esperando» y
//!   «Cancelar el turno». El vigilante **nunca** corta el turno por sí mismo. Con una
//!   herramienta en marcha (un `ToolUse` sin su `ToolResult`: una compilación larga), el plazo
//!   es `OMABOT_STUCK_TOOL_MINUTES` (30 por defecto).
//! - Si el modelo vuelve a hablar o el turno acaba, la pregunta de la bandeja se retira (queda
//!   resuelta como «Seguir esperando»). Si la persona sigue esperando y el silencio dura otros
//!   tantos minutos, se vuelve a avisar.

use std::time::{Duration, Instant};

use omabot_engines::EngineEvent;
use omabot_proto::{
    Bot, BotState, Channel, Event, MessageId, Question, QuestionId, QuestionState, Urgency, now_ms,
};
use tokio::sync::{oneshot, watch};

use super::approvals::AskOutcome;
use super::check_queue::CheckPause;
use super::{Hub, lock};
use crate::config::StallPolicy;

/// Actividad que la app muestra como «sin novedades».
pub(super) const QUIET_TOOL: &str = "engine_quiet";
/// Actividad (y entrada de la línea de tiempo) de un turno atascado.
pub(super) const STALL_TOOL: &str = "engine_stalled";
/// Origen de la pregunta en la bandeja.
pub(crate) const SOURCE_STUCK_TURN: &str = "stuck_turn";
/// Acciones de la pregunta. La segura (la de caducar) es seguir esperando.
pub(crate) const KEEP_WAITING: &str = "Seguir esperando";
pub(crate) const CANCEL_TURN: &str = "Cancelar el turno";
/// Lo que lleva siempre el texto de la pregunta (para reconocerla tras un reinicio).
const STALL_MARK: &str = "sin respuesta del modelo";

/// ¿Es `q` la pregunta de un turno atascado? Su respuesta nunca se le manda al bot como
/// mensaje: el turno al que se refería ya no existe.
pub(crate) fn is_stall_question(q: &Question) -> bool {
    q.question.contains(STALL_MARK)
        && q.options.iter().any(|o| o == KEEP_WAITING)
        && q.options.iter().any(|o| o == CANCEL_TURN)
}

/// Minutos para los avisos (al menos 1).
fn minutes(d: Duration) -> u64 {
    d.as_secs().div_ceil(60).max(1)
}

/// Qué ha pasado mientras el vigilante esperaba.
pub(super) enum Tick {
    /// Silencio al principio del turno: pista para la app.
    Hint,
    /// Silencio largo: turno atascado.
    Stuck,
    CheckPauseChanged,
    /// La pregunta de la bandeja ha caducado sin respuesta.
    Expired,
    /// Respuesta a la pregunta de la bandeja (`None`: ya nadie la espera).
    Answer(Option<AskOutcome>),
}

struct Alert {
    question: QuestionId,
    expires: Instant,
    rx: oneshot::Receiver<AskOutcome>,
}

/// Vigilante de un turno. Al soltarlo retira su pregunta, si la hay.
pub(super) struct StallWatch<'a> {
    hub: &'a Hub,
    policy: StallPolicy,
    bot: &'a Bot,
    channel: &'a Channel,
    reply_id: MessageId,
    started: Instant,
    last: Instant,
    /// Ha llegado algo más que la sesión.
    spoke: bool,
    /// Herramientas del motor en marcha (sin su resultado aún).
    tools_running: usize,
    hinted: bool,
    alert: Option<Alert>,
    check_pause: Option<watch::Receiver<CheckPause>>,
}

impl<'a> StallWatch<'a> {
    pub fn new(
        hub: &'a Hub,
        policy: StallPolicy,
        bot: &'a Bot,
        channel: &'a Channel,
        reply_id: MessageId,
    ) -> Self {
        let now = Instant::now();
        Self {
            hub,
            policy,
            bot,
            channel,
            reply_id,
            started: now,
            last: now,
            spoke: false,
            tools_running: 0,
            hinted: false,
            alert: None,
            check_pause: lock(&hub.turns)
                .get(&reply_id)
                .map(|t| t.check_pause.subscribe()),
        }
    }

    /// El motor ha dicho algo.
    pub fn progress(&mut self, ev: &EngineEvent) {
        self.last = Instant::now();
        match ev {
            EngineEvent::SessionStarted { .. } => {}
            EngineEvent::ToolUse { .. } => {
                self.spoke = true;
                self.tools_running += 1;
            }
            EngineEvent::ToolResult { .. } => {
                self.spoke = true;
                self.tools_running = self.tools_running.saturating_sub(1);
            }
            _ => self.spoke = true,
        }
        if self.alert.is_some() {
            tracing::info!(bot = %self.bot.id, turn = %self.reply_id,
                "el modelo vuelve a responder: se retira el aviso de turno atascado");
            self.withdraw();
        }
    }

    fn waiting_for_check(&mut self) -> bool {
        let Some(pause) = &mut self.check_pause else {
            return false;
        };
        let pause = *pause.borrow_and_update();
        if let Some(resumed_at) = pause.resumed_at {
            self.last = self.last.max(resumed_at);
            self.started = self.started.max(resumed_at);
        }
        if pause.count != 0 {
            self.withdraw();
        }
        pause.count != 0
    }

    /// Espera a lo siguiente que toque. Sin nada que vigilar, no vuelve nunca.
    pub async fn next(&mut self) -> Tick {
        let waiting = self.waiting_for_check();
        let hint_at = self
            .policy
            .quiet_hint
            .filter(|_| !waiting && !self.hinted && !self.spoke)
            .map(|d| self.started + d);
        let stuck_at = self
            .policy
            .stuck_after
            .filter(|_| !waiting && self.alert.is_none())
            .map(|d| {
                if self.tools_running > 0 {
                    d.max(self.policy.stuck_tool_after)
                } else {
                    d
                }
            })
            .map(|d| self.last + d);
        let expires_at = self.alert.as_ref().map(|a| a.expires);
        let at = [hint_at, stuck_at, expires_at].into_iter().flatten().min();
        let sleep = async {
            match at {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        let answer = async {
            match self.alert.as_mut() {
                Some(a) => (&mut a.rx).await.ok(),
                None => std::future::pending().await,
            }
        };
        let changed = async {
            if let Some(rx) = &mut self.check_pause
                && rx.changed().await.is_ok()
            {
                return;
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = changed => Tick::CheckPauseChanged,
            out = answer => Tick::Answer(out),
            () = sleep => {
                let now = Instant::now();
                if expires_at.is_some_and(|t| now >= t) {
                    Tick::Expired
                } else if stuck_at.is_some_and(|t| now >= t) {
                    Tick::Stuck
                } else {
                    Tick::Hint
                }
            }
        }
    }

    /// Atiende lo que devolvió [`StallWatch::next`].
    pub fn handle(&mut self, tick: Tick) {
        match tick {
            Tick::CheckPauseChanged => {
                self.waiting_for_check();
            }
            Tick::Hint => {
                let started = self.started;
                if self.waiting_for_check() || self.started != started {
                    return;
                }
                self.hinted = true;
                let secs = self.started.elapsed().as_secs();
                self.hub.emit(Event::ToolActivity {
                    message_id: self.reply_id,
                    bot_id: self.bot.id,
                    tool: QUIET_TOOL.into(),
                    detail: format!("Sin novedades del modelo en {secs} s"),
                    task_id: self.hub.turn_of(self.bot.id).1,
                });
            }
            Tick::Stuck => {
                // La cola pudo cambiar entre el vencimiento del plazo y este tick.
                let last = self.last;
                if self.waiting_for_check() || self.last != last {
                    return;
                }
                let waiting = matches!(
                    lock(&self.hub.states).get(&self.bot.id),
                    Some(BotState::WaitingApproval | BotState::Blocked)
                );
                if waiting {
                    // Esperar a la persona o a un límite no es estar atascado.
                    self.last = Instant::now();
                } else {
                    self.alert();
                }
            }
            Tick::Expired => {
                self.withdraw();
                self.last = Instant::now();
            }
            Tick::Answer(outcome) => {
                let question = self.alert.take().map(|a| a.question);
                self.last = Instant::now();
                let answer = match outcome {
                    Some(AskOutcome::Answered(a)) => a,
                    _ => return,
                };
                if answer.trim().eq_ignore_ascii_case(CANCEL_TURN) {
                    tracing::warn!(bot = %self.bot.id, turn = %self.reply_id, ?question,
                        "turno atascado: la persona lo cancela");
                    let reply_id = self.reply_id;
                    self.hub.request_cancel(|id, _| id == reply_id);
                } else {
                    tracing::info!(bot = %self.bot.id, turn = %self.reply_id,
                        "turno atascado: la persona sigue esperando");
                }
            }
        }
    }

    /// Avisa de que el turno está atascado: canal, línea de tiempo, Coordinador y bandeja.
    fn alert(&mut self) {
        let hub = self.hub;
        let bot = self.bot;
        let silent = self.last.elapsed();
        let mins = minutes(silent);
        let what = format!("{} lleva {mins} min {STALL_MARK}", bot.name);
        tracing::warn!(bot = %bot.id, turn = %self.reply_id, secs = silent.as_secs(),
            "turno atascado: el motor no dice nada");
        let detail = hub.record_engine_tool(bot.id, STALL_TOOL, &what);
        hub.emit(Event::ToolActivity {
            message_id: self.reply_id,
            bot_id: bot.id,
            tool: STALL_TOOL.into(),
            detail,
            task_id: hub.turn_of(bot.id).1,
        });
        hub.post_channel_note(
            self.channel,
            &format!(
                "{what}. El turno sigue abierto: puedes cancelarlo o seguir esperando desde la \
                 bandeja."
            ),
        );
        if let Ok(me) = hub.arc() {
            let front = hub.db(|s| s.front_bot()).ok().flatten();
            if let Some(front) = front.filter(|f| f.id != bot.id)
                && let Err(e) = me.post_task_notice(
                    &front,
                    format!(
                        "Aviso de omaBOT: {what} en su turno. No lo he cortado: la persona decide \
                         en la bandeja si lo cancela o sigue esperando. Si era trabajo tuyo, \
                         cuando acabe puedes reintentarlo o repartirlo de otra forma."
                    ),
                    false,
                    omabot_proto::TurnOrigin::System,
                    None,
                    Some(None),
                )
            {
                tracing::warn!(bot = %front.id, "no se pudo avisar al Coordinador: {e}");
            }
        }
        // Pregunta en la bandeja, con quien la espera aquí mismo.
        let expires_in = hub.question_expiry(None);
        let now = now_ms();
        let q = Question {
            id: omabot_store::new_id(),
            bot_id: bot.id,
            channel_id: Some(self.channel.id),
            question: format!("{what}. ¿Cancelo el turno o sigo esperando?"),
            options: vec![KEEP_WAITING.into(), CANCEL_TURN.into()],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now,
            answered_at_ms: None,
            expires_at_ms: Some(now + expires_in.as_millis() as i64),
            on_expiry: Some(KEEP_WAITING.into()),
            approval: None,
            grantable: false,
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        hub.tag_question(q.id, SOURCE_STUCK_TURN);
        if let Err((_, e)) = hub.dbx(|s| s.insert_question(&q)) {
            tracing::warn!(bot = %bot.id, "no se pudo dejar el turno atascado en la bandeja: {e}");
            self.last = Instant::now();
            return;
        }
        let (tx, rx) = oneshot::channel();
        lock(&hub.question_waiters).insert(q.id, tx);
        self.alert = Some(Alert {
            question: q.id,
            expires: Instant::now() + expires_in,
            rx,
        });
        hub.emit(Event::QuestionAsked { question: q });
    }

    /// Retira la pregunta de la bandeja, si sigue pendiente (queda «Seguir esperando»).
    fn withdraw(&mut self) {
        let Some(alert) = self.alert.take() else {
            return;
        };
        lock(&self.hub.question_waiters).remove(&alert.question);
        if let Err((_, e)) = self.hub.mark_expired(alert.question, now_ms()) {
            tracing::warn!(question = %alert.question, "no se pudo retirar el aviso de turno atascado: {e}");
        }
    }
}

impl Drop for StallWatch<'_> {
    fn drop(&mut self) {
        self.withdraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn stall_questions_are_recognised_by_text_and_options() {
        let mut q = Question {
            id: Uuid::now_v7(),
            bot_id: Uuid::now_v7(),
            channel_id: None,
            question: format!(
                "Pixel lleva 10 min {STALL_MARK}. ¿Cancelo el turno o sigo esperando?"
            ),
            options: vec![KEEP_WAITING.into(), CANCEL_TURN.into()],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: 0,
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
        assert!(is_stall_question(&q));
        q.options = vec!["Sí".into(), "No".into()];
        assert!(!is_stall_question(&q));
        assert_eq!(minutes(Duration::from_secs(10)), 1);
        assert_eq!(minutes(Duration::from_secs(600)), 10);
    }
}
