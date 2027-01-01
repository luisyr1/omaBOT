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
//!   aviso en el canal del turno, la actividad `engine_stalled` en la línea de tiempo y un elemento en la bandeja con dos acciones, «Seguir esperando» y «Cancelar el turno».
//! - Con una herramienta en marcha (un `ToolUse` sin su `ToolResult`), el plazo es
//!   `OMABOT_STUCK_TOOL_MINUTES` (30 por defecto) y además se miran sus procesos: si gastan CPU
//!   o mueven datos (una compilación, una descarga), está trabajando y no se avisa. Hasta un
//!   tope ([`BUSY_TOOL_WINDOWS`]), por si es un bucle que no acaba.
//! - Si el modelo vuelve a hablar o el turno acaba, la pregunta de la bandeja se retira (queda
//!   resuelta como «Seguir esperando») y la cuenta empieza de cero.
//! - **El turno tiene final (#1649).** Si la pregunta caduca sin que nadie conteste y el
//!   silencio dura otros tantos minutos, se avisa otra vez; si ese segundo aviso
//!   ([`MAX_UNANSWERED`]) también caduca, el turno se corta como si lo parara la persona: se
//!   guarda lo escrito y la tarea queda parada, para retomarla desde «Te necesita». Si ella
//!   eligió «Seguir esperando», la cuenta de avisos sin respuesta vuelve a cero.
//! - Al Coordinador no se le dice nada mientras decide la persona (no puede hacer nada); del
//!   corte se entera, una vez, por el cierre del intento que encargó.
//! - Mientras el turno está atascado no mantiene despierto el equipo (#386).

use std::time::{Duration, Instant};

use omabot_engines::EngineEvent;
use omabot_proto::{
    Bot, BotState, Channel, Event, MessageId, Question, QuestionId, QuestionState, Urgency, now_ms,
};
use tokio::sync::{oneshot, watch};

use super::approvals::AskOutcome;
use super::check_queue::CheckPause;
use super::{Hub, TurnId, lock};
use crate::awake::AwakePause;
use crate::config::StallPolicy;
use crate::procs::Activity;

/// Actividad que la app muestra como «sin novedades».
pub(super) const QUIET_TOOL: &str = "engine_quiet";
/// Actividad (y entrada de la línea de tiempo) de un turno atascado.
pub(super) const STALL_TOOL: &str = "engine_stalled";
/// Origen de la pregunta en la bandeja.
pub(crate) const SOURCE_STUCK_TURN: &str = "stuck_turn";
/// Acciones de la pregunta. La segura (la de caducar) es seguir esperando.
pub(crate) const KEEP_WAITING: &str = "Seguir esperando";
pub(crate) const CANCEL_TURN: &str = "Cancelar el turno";
/// Avisos seguidos sin respuesta tras los que se corta el turno.
const MAX_UNANSWERED: u32 = 2;
/// Plazos de herramienta (`OMABOT_STUCK_TOOL_MINUTES`) que se deja trabajar a una que gasta CPU
/// o mueve datos sin decir nada: con el de fábrica, tres horas.
const BUSY_TOOL_WINDOWS: u32 = 6;
/// Por qué se cortó, para los avisos.
pub(super) const CUT_REASON: &str =
    "el modelo no daba señales y nadie contestó a los dos avisos de omaBOT";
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
    /// Mitad del plazo con una herramienta en marcha: se mide, para comparar al vencer.
    Measure,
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
    /// Última señal de verdad del motor (`last` se mueve también al volver a contar).
    heard: Instant,
    /// Avisos seguidos que han caducado sin respuesta.
    unanswered: u32,
    /// Lo que llevaban gastado los procesos del turno la última vez que se miró.
    measured: Option<Activity>,
    measurement_attempted: bool,
    /// Atascado: el turno no mantiene despierto el equipo.
    asleep: Option<[AwakePause; 2]>,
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
            heard: now,
            unanswered: 0,
            measured: None,
            measurement_attempted: false,
            asleep: None,
            check_pause: lock(&hub.turns)
                .get(&reply_id)
                .map(|t| t.check_pause.subscribe()),
        }
    }

    /// El motor ha dicho algo.
    pub fn progress(&mut self, ev: &EngineEvent) {
        self.alive();
        match ev {
            EngineEvent::SessionStarted { .. } => {}
            EngineEvent::ToolUse { .. } => {
                self.spoke = true;
                self.tools_running += 1;
            }
            EngineEvent::McpToolStarted { .. } => {
                self.spoke = true;
                self.tools_running += 1;
            }
            EngineEvent::McpToolFinished { .. } => {
                self.spoke = true;
                self.tools_running = self.tools_running.saturating_sub(1);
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
            // Lo que acabara de decidir la persona vale igual.
            if let Some(answer) = self.withdraw() {
                self.answered(&answer);
            }
        }
    }

    /// Hay señales de vida: se vuelve a contar desde cero.
    fn alive(&mut self) {
        let now = Instant::now();
        self.last = now;
        self.heard = now;
        self.calm();
    }

    /// Deja de darse por atascado.
    fn calm(&mut self) {
        self.unanswered = 0;
        self.measured = None;
        self.measurement_attempted = false;
        self.asleep = None;
    }

    /// Silencio que se consiente ahora mismo.
    fn window(&self) -> Option<Duration> {
        self.policy.stuck_after.map(|d| {
            if self.tools_running > 0 {
                d.max(self.policy.stuck_tool_after)
            } else {
                d
            }
        })
    }

    /// ¿Espera a la persona o a un límite? No es estar atascado.
    fn waiting_outside(&self) -> bool {
        matches!(
            lock(&self.hub.states).get(&self.bot.id),
            Some(BotState::WaitingApproval | BotState::Blocked)
        )
    }

    /// ¿Trabaja de verdad la herramienta en marcha, aunque no diga nada? Compara lo que gastan
    /// sus procesos con la medida anterior y guarda la nueva.
    async fn tool_works(&mut self) -> bool {
        let limit = self
            .policy
            .stuck_tool_after
            .saturating_mul(BUSY_TOOL_WINDOWS);
        if self.tools_running == 0 || self.heard.elapsed() > limit {
            return false;
        }
        let Some(now) = self.hub.process_activity(self.reply_id.to_string()).await else {
            return false;
        };
        let works = self
            .measured
            .as_ref()
            .is_some_and(|before| now.worked_since(before));
        self.measured = Some(now);
        works
    }

    fn waiting_for_check(&mut self) -> bool {
        let Some(pause) = &mut self.check_pause else {
            return false;
        };
        let pause = *pause.borrow_and_update();
        if let Some(resumed_at) = pause.resumed_at {
            self.last = self.last.max(resumed_at);
            self.started = self.started.max(resumed_at);
            self.heard = self.heard.max(resumed_at);
        }
        if pause.count != 0 {
            self.withdraw();
            self.calm();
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
        let window = self.window().filter(|_| !waiting && self.alert.is_none());
        let stuck_at = window.map(|d| self.last + d);
        let measure_at = window
            .filter(|_| self.tools_running > 0 && !self.measurement_attempted)
            .map(|d| self.last + d / 2);
        let expires_at = self.alert.as_ref().map(|a| a.expires);
        let at = [hint_at, measure_at, stuck_at, expires_at]
            .into_iter()
            .flatten()
            .min();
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
                } else if measure_at.is_some_and(|t| now >= t) {
                    Tick::Measure
                } else {
                    Tick::Hint
                }
            }
        }
    }

    /// Atiende lo que devolvió [`StallWatch::next`].
    pub async fn handle(&mut self, tick: Tick) {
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
            Tick::Measure => {
                self.measurement_attempted = true;
                self.tool_works().await;
            }
            Tick::Stuck => {
                // La cola pudo cambiar entre el vencimiento del plazo y este tick.
                let last = self.last;
                if self.waiting_for_check() || self.last != last {
                    return;
                }
                if self.waiting_outside() {
                    self.alive();
                } else if self.tool_works().await {
                    // Trabaja en silencio: otro plazo, con la medida recién tomada.
                    self.last = Instant::now();
                } else {
                    self.alert();
                }
            }
            Tick::Expired => {
                let works = self.tool_works().await;
                // Una respuesta que llega a la vez que caduca vale más que la caducidad.
                if let Some(answer) = self.withdraw() {
                    self.answered(&answer);
                    return;
                }
                self.last = Instant::now();
                if self.waiting_outside() {
                    self.alive();
                } else if works {
                    self.unanswered = 0;
                    self.asleep = None;
                } else {
                    self.unanswered += 1;
                    if self.unanswered >= MAX_UNANSWERED {
                        self.hub.stop_stalled(self.bot.id, self.reply_id);
                    }
                }
            }
            Tick::Answer(outcome) => {
                self.alert = None;
                self.last = Instant::now();
                if let Some(AskOutcome::Answered(answer)) = outcome {
                    self.answered(&answer);
                }
            }
        }
    }

    /// Lo que ha decidido la persona.
    fn answered(&mut self, answer: &str) {
        self.last = Instant::now();
        if answer.trim().eq_ignore_ascii_case(CANCEL_TURN) {
            tracing::warn!(bot = %self.bot.id, turn = %self.reply_id,
                "turno atascado: la persona lo cancela");
            let reply_id = self.reply_id;
            self.hub.request_cancel(|id, _| id == reply_id);
        } else {
            tracing::info!(bot = %self.bot.id, turn = %self.reply_id,
                "turno atascado: la persona sigue esperando");
            // Lo ha dicho ella, no el reloj: ningún aviso anterior cuenta ya.
            self.calm();
        }
    }

    /// Avisa de que el turno está atascado: canal, línea de tiempo y bandeja.
    fn alert(&mut self) {
        let hub = self.hub;
        let bot = self.bot;
        // Desde la última señal: el segundo aviso dice todo lo que lleva callado.
        let silent = self.heard.elapsed();
        let expires_in = hub.question_expiry(None);
        let last_call = (self.unanswered + 1 >= MAX_UNANSWERED).then(|| {
            format!(
                " Es el último aviso: si nadie contesta en {} min, lo corto y guardo lo que lleve \
                 hecho.",
                minutes(expires_in)
            )
        });
        let last_call = last_call.unwrap_or_default();
        if self.asleep.is_none() {
            self.asleep = Some(hub.awake.rest(bot.id));
        }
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
                 bandeja.{last_call}"
            ),
        );
        // Pregunta en la bandeja, con quien la espera aquí mismo.
        let now = now_ms();
        let q = Question {
            id: omabot_store::new_id(),
            bot_id: bot.id,
            channel_id: Some(self.channel.id),
            question: format!("{what}. ¿Cancelo el turno o sigo esperando?{last_call}"),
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

    /// Retira la pregunta de la bandeja, si sigue pendiente (queda «Seguir esperando»). Si la
    /// persona ya la había respondido, devuelve su respuesta.
    fn withdraw(&mut self) -> Option<String> {
        let alert = self.alert.take()?;
        lock(&self.hub.question_waiters).remove(&alert.question);
        match self.hub.mark_expired(alert.question, now_ms()) {
            Ok(Some(_)) => None,
            Ok(None) => self
                .hub
                .question(alert.question)
                .ok()
                .flatten()
                .filter(|q| q.state == QuestionState::Answered)
                .and_then(|q| q.answer),
            Err((_, e)) => {
                tracing::warn!(question = %alert.question, "no se pudo retirar el aviso de turno atascado: {e}");
                None
            }
        }
    }
}

impl Hub {
    /// ¿Se cortó `turn` por atascado sin haber escrito nada y sin una tarea que retomar? Entonces
    /// su aviso es el de un turno sin respuesta, con «Reintentar».
    pub(super) fn silent_stall(&self, turn: TurnId, partial: &str) -> bool {
        partial.trim().is_empty()
            && self.stop_cause(turn) == Some(super::stop::StopCause::Stalled)
            && self.bound_turn_task(turn).flatten().is_none()
            && !self.is_round_turn(turn)
            && self.turn_override(turn).is_none()
            && self.turn_origin(turn) != Some(omabot_proto::TurnOrigin::Routine)
    }
}

impl Drop for StallWatch<'_> {
    fn drop(&mut self) {
        self.withdraw();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use omabot_proto::{
        Author, CAP_DEV, Dispatch, DispatchKind, DispatchState, Reply, Request, Task, TaskId,
        TaskState,
    };

    use super::super::{After, TurnStatus};
    use super::*;
    use uuid::Uuid;

    /// Silencio de 150 ms (y de herramienta, 400); las preguntas caducan al segundo, el mínimo.
    fn hub() -> Arc<Hub> {
        let hub = Hub::for_tests_with(|c| {
            c.stall.stuck_after = Some(Duration::from_millis(150));
            c.stall.stuck_tool_after = Duration::from_millis(400);
        });
        hub.set_default_expiry(Duration::from_secs(1));
        hub
    }

    #[test]
    fn mcp_finish_balances_its_start_around_another_running_tool() {
        for finish_mcp_first in [true, false] {
            let hub = hub();
            let bot = hub.test_front();
            let channel = hub
                .db(|s| s.find_channel(&bot.channel_id.unwrap().to_string()))
                .unwrap()
                .unwrap();
            let mut watch = StallWatch::new(&hub, hub.config.stall, &bot, &channel, Uuid::now_v7());
            watch.progress(&EngineEvent::ToolUse {
                tool: "command_execution".into(),
                detail: "sleep".into(),
            });
            watch.progress(&EngineEvent::McpToolStarted {
                correlation_id: Some("mcp-read".into()),
                tool: None,
            });
            if finish_mcp_first {
                watch.progress(&EngineEvent::McpToolFinished {
                    correlation_id: Some("mcp-read".into()),
                    status: omabot_engines::McpCallStatus::Completed,
                });
                assert_eq!(watch.tools_running, 1);
                watch.progress(&EngineEvent::ToolResult {
                    id: None,
                    tool: "command_execution".into(),
                    output: String::new(),
                    is_error: false,
                });
            } else {
                watch.progress(&EngineEvent::ToolResult {
                    id: None,
                    tool: "command_execution".into(),
                    output: String::new(),
                    is_error: false,
                });
                assert_eq!(watch.tools_running, 1);
                watch.progress(&EngineEvent::McpToolFinished {
                    correlation_id: Some("mcp-read".into()),
                    status: omabot_engines::McpCallStatus::Completed,
                });
            }
            assert_eq!(watch.tools_running, 0);
        }
    }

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
        if let After::RunTurn(job) = after {
            tokio::spawn(hub.clone().run_turn(job));
        }
        match reply {
            Reply::MessageAccepted { reply_id, .. } => reply_id,
            other => panic!("{other:?}"),
        }
    }

    async fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(Instant::now() < deadline, "no llega: {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn asked(hub: &Hub, bot: &Bot) -> Vec<Question> {
        hub.db(|s| s.list_questions(false))
            .unwrap()
            .into_iter()
            .filter(|q| q.bot_id == bot.id && is_stall_question(q))
            .collect()
    }

    async fn pending(hub: &Hub, bot: &Bot, after: usize) -> Question {
        until("la pregunta", || {
            let all = asked(hub, bot);
            (all.len() > after)
                .then(|| all.into_iter().find(|q| q.state == QuestionState::Pending))
                .flatten()
        })
        .await
    }

    fn status(hub: &Hub, turn: TurnId) -> TurnStatus {
        lock(&hub.turns)[&turn].status.borrow().clone()
    }

    fn system_texts(hub: &Hub, bot: &Bot) -> Vec<String> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 200))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::System)
            .map(|m| m.text)
            .collect()
    }

    fn task_of(hub: &Hub, bot: &Bot) -> Task {
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": TaskId::nil(), "title": "Resumir la reunión", "state": "pending",
            "assigned_bot_id": bot.id, "created_at_ms": 1, "updated_at_ms": 1
        }))
        .unwrap();
        let task = hub.create_task(task).unwrap();
        hub.update_task(task.id, |t| t.state = TaskState::InProgress)
            .unwrap()
    }

    fn dispatch(hub: &Hub, bot: &Bot, by: &Bot, task: TaskId, kind: DispatchKind) {
        hub.db(|s| {
            s.insert_dispatch(&Dispatch {
                id: Uuid::now_v7(),
                task_id: task,
                bot_id: bot.id,
                dispatched_by: Some(by.id),
                attempt: 1,
                kind,
                state: DispatchState::Running,
                summary: None,
                next: None,
                turn_id: None,
                reminded: false,
                started_at_ms: now_ms(),
                ended_at_ms: None,
                report_schema: None,
                result: None,
                schema_errors: Vec::new(),
            })
        })
        .unwrap();
    }

    fn stalled_items(hub: &Hub) -> Vec<omabot_proto::AttentionItem> {
        hub.attention()
            .unwrap()
            .0
            .into_iter()
            .filter(|i| i.source == SOURCE_STUCK_TURN && i.task_id.is_some())
            .collect()
    }

    #[tokio::test]
    async fn zero_tool_window_does_not_repeat_the_midpoint() {
        let hub = hub();
        let bot = hub.test_front();
        let channel = hub
            .db(|s| s.find_channel(&bot.channel_id.unwrap().to_string()))
            .unwrap()
            .unwrap();
        let mut policy = hub.config.stall;
        policy.stuck_tool_after = Duration::ZERO;
        policy.stuck_after = Some(Duration::from_secs(60));
        policy.quiet_hint = None;
        let mut watch = StallWatch::new(&hub, policy, &bot, &channel, Uuid::now_v7());
        watch.tools_running = 1;
        watch.last -= Duration::from_secs(31);
        assert!(matches!(watch.next().await, Tick::Measure));
        watch.handle(Tick::Measure).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(10), watch.next())
                .await
                .is_err()
        );
    }

    /// Dos avisos sin respuesta y se corta: la tarea queda para retomar en «Te necesita» y el
    /// Coordinador no gasta ni un turno.
    #[tokio::test]
    async fn two_unanswered_warnings_end_the_turn() {
        let hub = hub();
        let coordi = hub.test_front();
        let pixel = hub.test_bot("Pixel", &[CAP_DEV]);
        let task = task_of(&hub, &pixel);
        dispatch(&hub, &pixel, &coordi, task.id, DispatchKind::Work);
        let turn = send(&hub, &pixel, "/silencio 60").await;
        let (_, end) = hub.await_turn(turn, Duration::from_secs(15)).await.unwrap();
        assert_eq!(end, TurnStatus::Cancelled);
        let asked = asked(&hub, &pixel);
        assert_eq!(asked.len(), 2);
        assert_eq!(
            asked
                .iter()
                .filter(|q| q.question.contains("último aviso"))
                .count(),
            1
        );
        until("la tarea parada", || {
            (!hub.bot_busy(pixel.id) && !stalled_items(&hub).is_empty()).then_some(())
        })
        .await;
        let state = || hub.db(|s| s.get_task(task.id)).unwrap().unwrap().state;
        assert_eq!(state(), TaskState::Stopped);
        let item = &stalled_items(&hub)[0];
        assert_eq!(item.title, "Tarea parada: Resumir la reunión");
        assert_eq!(item.task_id, Some(task.id));
        assert!(
            system_texts(&hub, &pixel)
                .iter()
                .any(|t| t.starts_with("Turno de Pixel cortado"))
        );
        // Al Coordinador, un solo aviso, ya cortado y sin turno.
        let told = system_texts(&hub, &coordi);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("omaBOT cortó el turno"), "{told:?}");
        assert!(!hub.bot_busy(coordi.id));
        assert!(!lock(&hub.turns).values().any(|t| t.bot_id == coordi.id));
        // Al retomarla, deja de salir; si luego la para la persona, no es un corte.
        hub.resume_task(task.id, None).await.unwrap();
        assert!(stalled_items(&hub).is_empty());
        until("el turno retomado", || {
            (!hub.bot_busy(pixel.id)).then_some(())
        })
        .await;
        hub.update_task(task.id, |t| t.state = TaskState::Stopped)
            .unwrap();
        assert!(stalled_items(&hub).is_empty());
    }

    /// Lo que dice la persona vale; que caduque, no.
    #[tokio::test]
    async fn keep_waiting_from_the_person_starts_the_count_again() {
        let hub = hub();
        let pixel = hub.test_bot("Pixel", &[]);
        let turn = send(&hub, &pixel, "/silencio 60").await;
        // Caduca el primero; al segundo contesta.
        let second = pending(&hub, &pixel, 1).await;
        assert!(second.question.contains("último aviso"));
        hub.answer_question(second.id, KEEP_WAITING.into(), None)
            .unwrap();
        // El siguiente vuelve a ser el primero, y al caducar no corta.
        let third = pending(&hub, &pixel, 2).await;
        assert!(
            !third.question.contains("último aviso"),
            "{}",
            third.question
        );
        pending(&hub, &pixel, 3).await;
        assert_eq!(status(&hub, turn), TurnStatus::Running);
        hub.cancel_turns(None, Some(turn)).await.unwrap();
    }

    /// Sin tarea y sin nada escrito, el corte se puede reintentar desde el chat.
    #[tokio::test]
    async fn a_cut_chat_turn_can_be_retried() {
        let hub = hub();
        let pixel = hub.test_bot("Pixel", &[]);
        let turn = send(&hub, &pixel, "/silencio 60").await;
        hub.await_turn(turn, Duration::from_secs(15)).await.unwrap();
        until("el aviso", || {
            system_texts(&hub, &pixel)
                .iter()
                .any(|t| t.contains("terminó sin respuesta") && t.contains(CUT_REASON))
                .then_some(())
        })
        .await;
        assert!(hub.retry_turn(turn).is_ok());
        assert!(
            !system_texts(&hub, &pixel)
                .iter()
                .any(|t| t.contains("cortado:"))
        );
    }

    /// Una revisión cortada no deja nada que la persona pueda retomar: lo decide quien la
    /// encargó, con un solo aviso con turno.
    #[tokio::test]
    async fn a_cut_review_goes_back_to_whoever_asked_for_it() {
        let hub = hub();
        let coordi = hub.test_front();
        let author = hub.test_bot("Pixel", &[CAP_DEV]);
        let reviewer = hub.test_bot("Lupa", &[]);
        let task = task_of(&hub, &author);
        dispatch(&hub, &reviewer, &coordi, task.id, DispatchKind::Review);
        let turn = send(&hub, &reviewer, "/silencio 60").await;
        // Sin `await_turn`: quien espera el turno así ya se entera del final, sin aviso.
        until("el corte", || {
            status(&hub, turn).is_finished().then_some(())
        })
        .await;
        until("la respuesta del Coordinador", || {
            hub.db(|s| s.recent_messages(coordi.channel_id.unwrap(), 50))
                .unwrap()
                .iter()
                .any(|m| m.author == Author::Bot { bot_id: coordi.id })
                .then_some(())
        })
        .await;
        assert_eq!(system_texts(&hub, &coordi).len(), 1);
        let state = hub.db(|s| s.get_task(task.id)).unwrap().unwrap().state;
        assert_eq!(state, TaskState::InProgress);
    }

    /// Una herramienta que gasta CPU en silencio (una compilación) no es un atasco; si deja de
    /// trabajar, sí.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_silent_tool_that_works_is_not_stuck() {
        let hub = hub();
        let pixel = hub.test_bot("Pixel", &[]);
        // `/espera-sordo` abre una herramienta y no dice nada más.
        let turn = send(&hub, &pixel, "/espera-sordo 60").await;
        let (key, tag) = hub.process_tag(
            Some(pixel.id),
            omabot_proto::ProcessKind::Turn,
            &turn.to_string(),
        );
        let mut compiler = std::process::Command::new("sh")
            .args(["-c", "while :; do :; done"])
            .env(key, tag)
            .spawn()
            .unwrap();
        // Cuatro plazos trabajando (el tope son seis).
        tokio::time::sleep(Duration::from_millis(1600)).await;
        let quiet = asked(&hub, &pixel).is_empty();
        compiler.kill().unwrap();
        compiler.wait().unwrap();
        assert!(quiet, "trabajaba: no hay nada que avisar");
        pending(&hub, &pixel, 0).await;
        assert_eq!(status(&hub, turn), TurnStatus::Running);
        hub.cancel_turns(None, Some(turn)).await.unwrap();
    }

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
