//! Admisión de turnos (#55). Una sola cola decide ambos límites, sin reservar
//! una plaza global mientras se espera la del motor.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

use super::{Hub, TurnId, TurnStatus, lock};
use omabot_proto::{Bot, BotId, BotState};

#[derive(Default)]
struct State {
    turns: HashMap<TurnId, Entry>,
    queued: VecDeque<TurnId>,
    reserved: Option<TurnId>,
}

struct Entry {
    bot: BotId,
    engine: &'static str,
    active: bool,
    pauses: usize,
    generation: Arc<()>,
    priority: bool,
    transport: Option<Arc<tokio::sync::Semaphore>>,
    permit: Option<Arc<tokio::sync::OwnedSemaphorePermit>>,
}

pub(super) struct TurnQueue {
    limits: omabot_config::TurnLimits,
    state: Mutex<State>,
    changed: Notify,
    stopping: tokio::sync::watch::Sender<bool>,
}

impl TurnQueue {
    pub(super) fn new(limits: omabot_config::TurnLimits) -> Self {
        Self {
            limits,
            state: Mutex::default(),
            changed: Notify::new(),
            stopping: tokio::sync::watch::channel(false).0,
        }
    }

    fn admit(&self, turn: TurnId, generation: &Arc<()>) -> Option<bool> {
        let mut state = lock(&self.state);
        let entry = state.turns.get(&turn)?;
        if !Arc::ptr_eq(generation, &entry.generation) {
            return None;
        }
        if entry.active {
            return Some(true);
        }
        // FIFO entre quienes pueden entrar. Se intenta el transporte antes de
        // reservar plaza global y ambos quedan asignados en la misma sección.
        loop {
            let first = state.queued.iter().enumerate().find_map(|(i, id)| {
                let entry = state.turns.get(id)?;
                if entry.priority {
                    return state.reserved.is_none().then_some((i, None));
                }
                let active = || state.turns.values().filter(|e| e.active && !e.priority);
                if active().count() >= self.limits.global
                    || active().filter(|e| e.engine == entry.engine).count()
                        >= self.limits.for_engine(entry.engine)
                {
                    return None;
                }
                let permit = match &entry.transport {
                    Some(transport) => Some(Arc::new(transport.clone().try_acquire_owned().ok()?)),
                    None => None,
                };
                Some((i, permit))
            });
            let Some((i, permit)) = first else {
                break;
            };
            if let Some(id) = state.queued.remove(i)
                && let Some(entry) = state.turns.get_mut(&id)
            {
                entry.active = true;
                entry.permit = permit;
                if entry.priority {
                    state.reserved = Some(id);
                }
            }
            self.changed.notify_waiters();
        }
        state.turns.get(&turn).map(|e| e.active)
    }

    async fn wait(&self, turn: TurnId, generation: &Arc<()>) -> bool {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            match self.admit(turn, generation) {
                Some(false) => {
                    // El transporte también se usa fuera de esta cola, p. ej.
                    // en consultas auxiliares que no notifican al daemon.
                    let transport = {
                        let state = lock(&self.state);
                        state
                            .queued
                            .iter()
                            .any(|id| state.turns.get(id).is_some_and(|e| e.transport.is_some()))
                    };
                    if transport {
                        tokio::select! {
                            () = &mut changed => {},
                            () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {},
                        }
                    } else {
                        changed.await;
                    }
                }
                Some(true) => return true,
                None => return false,
            }
        }
    }
}

pub(super) struct Lease<'a> {
    queue: &'a TurnQueue,
    turn: TurnId,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.queue.state);
        state.turns.remove(&self.turn);
        if state.reserved == Some(self.turn) {
            state.reserved = None;
        }
        state.queued.retain(|id| *id != self.turn);
        self.queue.changed.notify_waiters();
    }
}

impl Lease<'_> {
    pub(super) fn priority(&self) -> bool {
        lock(&self.queue.state).reserved == Some(self.turn)
    }

    pub(super) fn transport_permit(&self) -> Option<Arc<tokio::sync::OwnedSemaphorePermit>> {
        lock(&self.queue.state)
            .turns
            .get(&self.turn)?
            .permit
            .clone()
    }
}

pub(crate) struct Pause<'a> {
    queue: &'a TurnQueue,
    hub: &'a Hub,
    turn: TurnId,
    ended: bool,
    generation: Arc<()>,
}

impl Pause<'_> {
    fn end(&mut self) {
        if self.ended {
            return;
        }
        self.ended = true;
        let mut state = lock(&self.queue.state);
        if let Some(entry) = state.turns.get_mut(&self.turn)
            && Arc::ptr_eq(&self.generation, &entry.generation)
        {
            entry.pauses -= 1;
            if entry.pauses == 0 {
                state.queued.push_back(self.turn);
            }
        }
        self.queue.changed.notify_waiters();
    }

    pub(crate) async fn resume(self) -> bool {
        self.resume_until(None).await
    }

    pub(crate) async fn resume_until(mut self, deadline: Option<tokio::time::Instant>) -> bool {
        self.end();
        let mut stop = self.queue.stopping.subscribe();
        let mut cancel = self.hub.cancel_signal(self.turn);
        let cancelled = async {
            if let Some(rx) = &mut cancel {
                super::cancel_requested(rx).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let expires = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending::<()>().await,
            }
        };
        let admitted = tokio::select! {
            biased;
            () = cancelled => false,
            () = super::cancel_requested(&mut stop) => false,
            granted = self.queue.wait(self.turn, &self.generation) => granted,
            () = expires => false,
        };
        if !admitted {
            self.hub.request_cancel(|id, _| id == self.turn);
        }
        admitted
    }
}

impl Drop for Pause<'_> {
    fn drop(&mut self) {
        self.end();
    }
}

impl Hub {
    #[cfg(test)]
    pub(super) fn has_active_seat(&self, turn: TurnId) -> bool {
        lock(&self.turn_queue.state)
            .turns
            .get(&turn)
            .is_some_and(|entry| entry.active)
    }

    fn turn_queue_front(&self) -> Option<BotId> {
        self.db(|s| s.front_bot()).ok().flatten().map(|bot| bot.id)
    }

    pub(super) fn refresh_turn_queue_front(&self) {
        let queue = &self.turn_queue;
        let mut state = lock(&queue.state);
        let front = self.turn_queue_front();
        for entry in state.turns.values_mut().filter(|entry| !entry.active) {
            entry.priority = Some(entry.bot) == front;
        }
        queue.changed.notify_waiters();
    }

    pub(super) fn stop_turn_readmission(&self) {
        self.turn_queue.stopping.send_replace(true);
    }

    pub(super) async fn turn_seat(
        &self,
        bot: &Bot,
        turn: TurnId,
        engine: &'static str,
        transport: Option<Arc<tokio::sync::Semaphore>>,
        cancel: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<Option<Lease<'_>>, super::TurnEnd> {
        if self.is_draining() || *cancel.borrow() {
            return Err(super::TurnEnd::Cancelled(String::new()));
        }
        let queue = &self.turn_queue;
        let generation = Arc::new(());
        {
            let mut state = lock(&queue.state);
            state.turns.insert(
                turn,
                Entry {
                    bot: bot.id,
                    engine,
                    active: false,
                    pauses: 0,
                    generation: generation.clone(),
                    priority: Some(bot.id) == self.turn_queue_front(),
                    transport,
                    permit: None,
                },
            );
            state.queued.push_back(turn);
        }
        let lease = Lease { queue, turn };
        if queue.admit(turn, &generation) != Some(true) {
            self.set_turn(turn, TurnStatus::Queued);
            self.set_state(bot.id, BotState::Sleeping);
            tokio::select! {
                biased;
                () = super::cancel_requested(cancel) => return Err(super::TurnEnd::Cancelled(String::new())),
                _ = queue.wait(turn, &generation) => {}
            }
            self.set_turn(turn, TurnStatus::Running);
            self.set_state(bot.id, self.round_state(turn, BotState::Thinking));
        }
        Ok(Some(lease))
    }

    pub(crate) fn pause_turn_seat(&self, bot: BotId) -> Option<Pause<'_>> {
        let turn = self.turn_of(bot).0?;
        self.pause_seat(turn)
    }

    pub(super) fn pause_seat(&self, turn: TurnId) -> Option<Pause<'_>> {
        let queue = &self.turn_queue;
        let mut state = lock(&queue.state);
        let entry = state.turns.get_mut(&turn)?;
        // Los motores HTTP no llaman herramientas de omaBOT y mantienen su
        // plaza de transporte hasta salir.
        if entry.transport.is_some() {
            return None;
        }
        if entry.pauses == 0 && !entry.active {
            state.queued.retain(|id| *id != turn);
        }
        if state.reserved == Some(turn) {
            state.reserved = None;
        }
        let entry = state.turns.get_mut(&turn)?;
        entry.active = false;
        entry.priority = Some(entry.bot) == self.turn_queue_front();
        entry.pauses += 1;
        queue.changed.notify_waiters();
        Some(Pause {
            queue,
            hub: self,
            turn,
            ended: false,
            generation: entry.generation.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{AskOptions, AskOutcome};
    use omabot_proto::{QuestionAudience, TurnOrigin, Urgency};
    use std::{future::Future, time::Duration};

    const LIMIT: Duration = Duration::from_secs(5);

    async fn promptly<T>(future: impl Future<Output = T>) -> T {
        tokio::time::timeout(LIMIT, future)
            .await
            .expect("la espera debe terminar")
    }

    async fn queued(hub: &Hub, turn: TurnId) {
        promptly(async {
            while !lock(&hub.turn_queue.state).queued.contains(&turn) {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    fn hub() -> Arc<Hub> {
        Hub::for_tests_with(|cfg| {
            cfg.turn_limits.global = 1;
            cfg.checks.pressure = Some(false);
            cfg.checks.min_mem_mb = Some(0);
        })
    }

    struct HttpDouble {
        transport: Arc<tokio::sync::Semaphore>,
        priority: bool,
    }

    impl omabot_engines::Engine for HttpDouble {
        fn name(&self) -> &'static str {
            "http-doble"
        }
        fn read_only(&self) -> bool {
            true
        }
        fn turn_transport(&self) -> Option<Arc<tokio::sync::Semaphore>> {
            Some(self.transport.clone())
        }
        fn start(
            &self,
            turn: omabot_engines::Turn,
        ) -> omabot_engines::BoxFuture<
            '_,
            Result<omabot_engines::EngineStream, omabot_engines::EngineError>,
        > {
            assert_eq!(turn.priority, self.priority);
            assert_eq!(turn.transport_permit.is_some(), !self.priority);
            Box::pin(async move { omabot_engines::FakeEngine::new().start(turn).await })
        }
    }

    #[tokio::test]
    async fn turn_queue_welcomes_share_admission_and_reserve_over_a_saturated_http_transport() {
        let hub = Hub::for_tests_with(|cfg| cfg.turn_limits.global = 2);
        let holder = hub.test_bot("Primero", &[]);
        let ordinary = hub.test_bot("Saludo ordinario", &[]);
        let front = hub.test_front();
        let other = hub.test_bot("Otro motor", &[]);
        let transport = Arc::new(tokio::sync::Semaphore::new(1));
        for (bot, priority) in [(&ordinary, false), (&front, true)] {
            lock(&hub.engines).insert(
                bot.id,
                Arc::new(HttpDouble {
                    transport: transport.clone(),
                    priority,
                }),
            );
        }
        let (_, mut cancel) = tokio::sync::watch::channel(false);
        let hold = hub
            .turn_seat(
                &holder,
                uuid::Uuid::now_v7(),
                "http-doble",
                Some(transport.clone()),
                &mut cancel,
            )
            .await
            .ok()
            .flatten()
            .unwrap();
        assert_eq!(transport.available_permits(), 0);
        let waiting = hub.start_welcome_turn(&ordinary, "Hola".into()).unwrap();
        queued(&hub, waiting).await;
        let third = hub
            .send_from_bot(&holder, other.id, "otro motor".into())
            .unwrap();
        assert!(matches!(
            hub.await_turn(third, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
        let priority = hub.start_welcome_turn(&front, "Hola".into()).unwrap();
        assert!(matches!(
            hub.await_turn(priority, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
        assert_eq!(
            lock(&hub.states).get(&ordinary.id),
            Some(&BotState::Sleeping)
        );
        drop(hold);
        assert!(matches!(
            hub.await_turn(waiting, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
    }

    #[tokio::test]
    async fn turn_queue_reserve_has_one_owner_across_primary_change() {
        let hub = hub();
        let old = hub.test_front();
        let new = hub.test_bot("Nuevo principal", &[]);
        let (_, mut old_cancel) = tokio::sync::watch::channel(false);
        let hold = hub
            .turn_seat(&old, uuid::Uuid::now_v7(), "fake", None, &mut old_cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        hub.set_front(new.id, true).unwrap();
        let now = hub.test_front();
        assert_eq!(now.id, new.id);
        let id = hub
            .send_from_bot(&old, now.id, "nuevo principal".into())
            .unwrap();
        queued(&hub, id).await;
        drop(hold);
        assert!(matches!(
            hub.await_turn(id, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
    }

    #[tokio::test]
    async fn turn_queue_new_primary_answers_while_previous_primary_waits_for_permission() {
        let hub = hub();
        let old = hub.test_front();
        let new = hub.test_bot("Nuevo principal", &[]);
        let worker = hub.test_bot("Ocupado", &[]);
        let old_id = hub.fake_turn(&old, TurnOrigin::Bot);
        let (_, mut cancel) = tokio::sync::watch::channel(false);
        let old_seat = hub
            .turn_seat(&old, old_id, "fake", None, &mut cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let mut events = hub.subscribe();
        let ask = hub.ask_human(
            &old,
            "¿Sigo?".into(),
            vec!["Sí".into(), "No".into()],
            Urgency::Normal,
            LIMIT,
            AskOptions {
                approval: Some(omabot_proto::Approval {
                    action: "compilar".into(),
                    scope: "proyecto ficticio".into(),
                }),
                ..Default::default()
            },
        );
        let handoff = async {
            let question = loop {
                if let Ok(omabot_proto::Event::QuestionAsked { question }) = events.recv().await {
                    break question;
                }
            };
            let (_, mut cancel) = tokio::sync::watch::channel(false);
            let occupied = hub
                .turn_seat(&worker, uuid::Uuid::now_v7(), "fake", None, &mut cancel)
                .await
                .ok()
                .flatten()
                .unwrap();
            hub.set_front(new.id, true).unwrap();
            let turn = hub
                .send_from_bot(&worker, new.id, "nuevo principal".into())
                .unwrap();
            assert!(matches!(
                hub.await_turn(turn, LIMIT).await.unwrap().1,
                TurnStatus::Done { .. }
            ));
            assert_eq!(
                lock(&hub.states).get(&old.id),
                Some(&BotState::WaitingApproval)
            );
            hub.answer_question_from_tool(question.id, "Sí".into(), None)
                .unwrap();
            queued(&hub, old_id).await;
            drop(occupied);
        };
        let (asked, ()) = promptly(async { tokio::join!(ask, handoff) }).await;
        assert_eq!(asked.unwrap().1, AskOutcome::Answered("Sí".into()));
        assert!(!old_seat.priority());
    }

    #[tokio::test]
    async fn turn_queue_ordinary_welcome_waits_when_the_global_limit_is_full() {
        let hub = hub();
        let holder = hub.test_bot("Ocupa", &[]);
        let greeted = hub.test_bot("Saludo", &[]);
        let (_, mut cancel) = tokio::sync::watch::channel(false);
        let seat = hub
            .turn_seat(&holder, uuid::Uuid::now_v7(), "claude", None, &mut cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let id = hub.start_welcome_turn(&greeted, "Hola".into()).unwrap();
        queued(&hub, id).await;
        assert_eq!(
            lock(&hub.states).get(&greeted.id),
            Some(&BotState::Sleeping)
        );
        drop(seat);
        assert!(matches!(
            hub.await_turn(id, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
    }

    #[tokio::test]
    async fn turn_queue_readmission_observes_cancellation_and_deadline() {
        for (deadline, shutdown) in [(false, false), (true, false), (false, true)] {
            let hub = hub();
            let a = hub.test_bot("Espera", &[]);
            let b = hub.test_bot("Ocupa", &[]);
            let id = hub.new_turn(a.id);
            let mut cancel = hub.cancel_signal(id).unwrap();
            let seat = hub
                .turn_seat(&a, id, "fake", None, &mut cancel)
                .await
                .ok()
                .flatten()
                .unwrap();
            let pause = hub.pause_seat(id).unwrap();
            let (_, mut no_cancel) = tokio::sync::watch::channel(false);
            let hold = hub
                .turn_seat(&b, uuid::Uuid::now_v7(), "fake", None, &mut no_cancel)
                .await
                .ok()
                .flatten()
                .unwrap();
            let resumes = pause.resume_until(
                deadline.then(|| tokio::time::Instant::now() + Duration::from_millis(100)),
            );
            let cancel_wait = async {
                if !deadline {
                    queued(&hub, id).await;
                    if shutdown {
                        hub.stop_turn_readmission();
                    } else {
                        hub.request_cancel(|turn, _| turn == id);
                    }
                }
            };
            let (ok, ()) = promptly(async { tokio::join!(resumes, cancel_wait) }).await;
            assert!(!ok && *cancel.borrow());
            drop(seat);
            assert!(!lock(&hub.turn_queue.state).queued.contains(&id));
            drop(hold);
        }
    }

    #[tokio::test]
    async fn turn_queue_tool_deadline_includes_readmission() {
        let hub = hub();
        let a = hub.test_bot("Solicita", &[omabot_proto::CAP_COORDINATION]);
        let b = hub.test_bot("Ocupa", &[]);
        let id = hub.new_turn(a.id);
        let target = hub.new_turn(b.id);
        hub.set_current_turn_for_tests(a.id, id);
        let mut cancel = hub.cancel_signal(id).unwrap();
        let seat = hub
            .turn_seat(&a, id, "fake", None, &mut cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let tool = hub.tools.call_as(
            &hub,
            &a,
            "bot_await_turn",
            serde_json::json!({"turn_id": target, "timeout_s": 1}),
        );
        let hold = async {
            let (_, mut no_cancel) = tokio::sync::watch::channel(false);
            let hold = hub
                .turn_seat(&b, target, "fake", None, &mut no_cancel)
                .await
                .ok()
                .flatten()
                .unwrap();
            hub.set_turn(
                target,
                TurnStatus::Done {
                    text: "terminado".into(),
                },
            );
            hold
        };
        let (reply, occupied) = promptly(async { tokio::join!(tool, hold) }).await;
        assert!(crate::tools::err_result(reply).contains("no recuperó su plaza"));
        assert!(*cancel.borrow());
        drop(seat);
        drop(occupied);
    }

    #[tokio::test]
    async fn turn_queue_motor_failure_releases_the_next_turn() {
        let hub = hub();
        let front = hub.test_front();
        let a = hub.test_bot("Falla", &[]);
        let b = hub.test_bot("Siguiente", &[]);
        let (_, mut cancel) = tokio::sync::watch::channel(false);
        let hold = hub
            .turn_seat(&a, uuid::Uuid::now_v7(), "fake", None, &mut cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let failed = hub
            .send_from_bot(&front, a.id, "/fail prueba".into())
            .unwrap();
        queued(&hub, failed).await;
        let next = hub.send_from_bot(&front, b.id, "siguiente".into()).unwrap();
        queued(&hub, next).await;
        drop(hold);
        assert!(matches!(
            hub.await_turn(failed, LIMIT).await.unwrap().1,
            TurnStatus::Failed { .. }
        ));
        assert!(matches!(
            hub.await_turn(next, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
    }

    #[tokio::test]
    async fn turn_queue_fifo_sleeping_priority_cancellation_and_drain() {
        let dir = Hub::test_tempdir("omabot-turn-queue-");
        let open = || {
            Hub::for_tests_in_with(
                dir.path().to_owned(),
                omabot_store::Store::open(dir.path()).unwrap(),
                |cfg| cfg.turn_limits.global = 1,
            )
        };
        let hub = open();
        let front = hub.test_front();
        let sender = hub.test_bot("Oficina", &[]);
        let first = hub.test_bot("Primero", &[]);
        let second = hub.test_bot("Segundo", &[]);
        let third = hub.test_bot("Tercero", &[]);
        let holder = hub.fake_turn(&first, TurnOrigin::Bot);
        let (_, mut no_cancel) = tokio::sync::watch::channel(false);
        let lease = hub
            .turn_seat(&first, holder, "fake", None, &mut no_cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let second_id = hub
            .send_from_bot(&sender, second.id, "segundo".into())
            .unwrap();
        queued(&hub, second_id).await;
        let third_id = hub
            .send_from_bot(&sender, third.id, "tercero".into())
            .unwrap();
        queued(&hub, third_id).await;
        assert_eq!(lock(&hub.states).get(&second.id), Some(&BotState::Sleeping));
        assert_eq!(
            lock(&hub.turn_queue.state)
                .queued
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            [second_id, third_id]
        );

        let front_id = hub
            .send_from_bot(&sender, front.id, "atención prioritaria".into())
            .unwrap();
        assert!(matches!(
            hub.await_turn(front_id, LIMIT).await.unwrap().1,
            TurnStatus::Done { .. }
        ));
        hub.request_cancel(|id, _| id == second_id);
        assert_eq!(
            hub.await_turn(second_id, LIMIT).await.unwrap().1,
            TurnStatus::Cancelled
        );
        assert!(hub.drain(LIMIT).await);
        assert_eq!(
            hub.await_turn(third_id, LIMIT).await.unwrap().1,
            TurnStatus::Cancelled
        );
        assert!(lock(&hub.turn_queue.state).queued.is_empty());
        drop(lease);
        drop(hub);
        let hub = open();
        assert!(lock(&hub.turn_queue.state).queued.is_empty());
        for (bot, text) in [(second, "segundo"), (third, "tercero")] {
            assert!(
                hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 10))
                    .unwrap()
                    .iter()
                    .any(|message| message.text == text)
            );
        }
    }

    #[tokio::test]
    async fn turn_queue_await_and_questions_release_the_only_seat() {
        let hub = hub();
        let front = hub.test_front();
        let a = hub.test_bot("Espera", &[omabot_proto::CAP_COORDINATION]);
        let b = hub.test_bot("Responde", &[]);
        let a_id = hub.fake_turn(&a, TurnOrigin::Bot);
        let (_, mut no_cancel) = tokio::sync::watch::channel(false);
        let a_lease = hub
            .turn_seat(&a, a_id, "fake", None, &mut no_cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let b_id = hub.send_from_bot(&front, b.id, "contesta".into()).unwrap();
        queued(&hub, b_id).await;
        let reply = promptly(hub.tools.call_as(
            &hub,
            &a,
            "bot_await_turn",
            serde_json::json!({"turn_id": b_id, "timeout_s": 4}),
        ))
        .await;
        let (_, data) = crate::tools::ok_result(reply);
        assert_eq!(data["status"], "done");
        assert!(lock(&hub.turn_queue.state).turns[&a_id].active);

        for audience in [QuestionAudience::Human, QuestionAudience::Coordinator] {
            let mut events = hub.subscribe();
            let ask = hub.ask_human(
                &a,
                "¿Sigo?".into(),
                vec!["Sí".into(), "No".into()],
                Urgency::Normal,
                LIMIT,
                AskOptions {
                    audience,
                    approval: (audience == QuestionAudience::Human).then(|| {
                        omabot_proto::Approval {
                            action: "compilar".into(),
                            scope: "proyecto ficticio".into(),
                        }
                    }),
                    ..Default::default()
                },
            );
            let answer = async {
                let question = loop {
                    if let Ok(omabot_proto::Event::QuestionAsked { question }) = events.recv().await
                    {
                        break question;
                    }
                };
                let id = hub
                    .send_from_bot(&front, b.id, "avanza durante la espera".into())
                    .unwrap();
                assert!(matches!(
                    hub.await_turn(id, LIMIT).await.unwrap().1,
                    TurnStatus::Done { .. }
                ));
                hub.answer_question_from_tool(
                    question.id,
                    "Sí".into(),
                    (audience == QuestionAudience::Coordinator).then_some(audience),
                )
                .unwrap();
            };
            let (out, ()) = promptly(async { tokio::join!(ask, answer) }).await;
            assert_eq!(out.unwrap().1, AskOutcome::Answered("Sí".into()));
            assert!(lock(&hub.turn_queue.state).turns[&a_id].active);
        }
        drop(a_lease);
    }

    #[tokio::test]
    async fn turn_queue_a_queued_check_leaves_room_for_another_turn() {
        use omabot_proto::{Task, TaskId, TaskState};
        let hub = hub();
        let front = hub.test_front();
        let dev = hub.test_bot("Dev", &[omabot_proto::CAP_DEV]);
        let other = hub.test_bot("Oficina", &[]);
        let repo = crate::worktrees::tests::Repo::new();
        let task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Control".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: Some(dev.id),
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
        let (task, created) = hub
            .start_task(task.id, repo.path().to_str().unwrap().into(), None, None)
            .await
            .unwrap();
        let id = hub.fake_turn(&dev, TurnOrigin::Bot);
        let (_, mut no_cancel) = tokio::sync::watch::channel(false);
        let lease = hub
            .turn_seat(&dev, id, "fake", None, &mut no_cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let check_slot = hub.check_queue.cleanup_slot().await.unwrap();
        let check = hub.run_task_checks(&task, &created.path, Some(id), false);
        let concurrent = async {
            while lock(&hub.turn_queue.state).turns[&id].active {
                tokio::task::yield_now().await;
            }
            let turn = hub
                .send_from_bot(&front, other.id, "trabajo mientras espera".into())
                .unwrap();
            assert!(matches!(
                hub.await_turn(turn, LIMIT).await.unwrap().1,
                TurnStatus::Done { .. }
            ));
            drop(check_slot);
        };
        let (result, ()) = promptly(async { tokio::join!(check, concurrent) }).await;
        // El repositorio de prueba no contiene script. Lo importante es que se
        // pudo salir de la cola y devolver el resultado al motor.
        assert!(result.is_some());
        assert!(lock(&hub.turn_queue.state).turns[&id].active);
        drop(lease);
    }

    #[tokio::test]
    async fn turn_queue_saturated_engine_does_not_consume_a_global_seat() {
        let hub = Hub::for_tests_with(|cfg| {
            cfg.turn_limits.global = 2;
            cfg.turn_limits.per_engine.insert("codex".into(), 1);
        });
        let bot = hub.test_bot("Prueba", &[]);
        let first = uuid::Uuid::now_v7();
        let second = uuid::Uuid::now_v7();
        let third = uuid::Uuid::now_v7();
        let (_, mut cancel) = tokio::sync::watch::channel(false);
        let first_seat = hub
            .turn_seat(&bot, first, "codex", None, &mut cancel)
            .await
            .ok()
            .flatten()
            .unwrap();
        let (_, mut second_cancel) = tokio::sync::watch::channel(false);
        let take_second = hub.turn_seat(&bot, second, "codex", None, &mut second_cancel);
        let use_other_engine = async {
            queued(&hub, second).await;
            let third = hub
                .turn_seat(&bot, third, "claude", None, &mut cancel)
                .await
                .ok()
                .flatten()
                .unwrap();
            assert!(lock(&hub.turn_queue.state).queued.contains(&second));
            drop(first_seat);
            third
        };
        let (second, _third) =
            promptly(async { tokio::join!(take_second, use_other_engine) }).await;
        assert!(second.ok().flatten().is_some());
    }
}
