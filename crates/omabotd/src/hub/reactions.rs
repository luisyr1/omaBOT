//! Reacciones de la mascota (#123). El descanso visual no ocupa un turno ni
//! cuenta como la espera de cuota o de cola que el daemon guarda en `states`.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{BotId, BotState, BotStateEntry, Event};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};

use super::{Hub, lock};

const CHEER: Duration = Duration::from_secs(4);

enum Phase {
    Idle(Option<Instant>),
    Celebrating(Instant),
    Sleeping,
    Busy { pending: bool },
}

impl Phase {
    fn visible(&self, actual: BotState) -> BotState {
        match self {
            Self::Idle(_) => BotState::Idle,
            Self::Celebrating(_) => BotState::Celebrating,
            Self::Sleeping => BotState::Sleeping,
            Self::Busy { .. } => actual,
        }
    }
}

pub(super) struct Reactions {
    after: Option<Duration>,
    bots: Mutex<HashMap<BotId, Phase>>,
    changed: Notify,
}

impl Reactions {
    pub(super) fn new(minutes: u32) -> Self {
        Self {
            after: (minutes != 0).then(|| Duration::from_secs(u64::from(minutes) * 60)),
            bots: Mutex::default(),
            changed: Notify::new(),
        }
    }

    fn idle(&self) -> Phase {
        Phase::Idle(self.after.map(|delay| Instant::now() + delay))
    }

    pub(super) fn register(&self, id: BotId) {
        lock(&self.bots).entry(id).or_insert_with(|| self.idle());
        self.changed.notify_one();
    }

    pub(super) fn remove(&self, id: BotId) {
        lock(&self.bots).remove(&id);
        self.changed.notify_one();
    }
}

impl Hub {
    // Publicar bajo el mismo cerrojo que el cambio impide que un vencimiento
    // antiguo tape el inicio de un turno o la retirada del bot.
    pub(super) fn set_state(&self, bot_id: BotId, state: BotState) {
        tracing::debug!(%bot_id, state = state.as_str(), "estado");
        {
            let mut bots = lock(&self.reactions.bots);
            lock(&self.states).insert(bot_id, state);
            let mut visible = state;
            if let Some(phase) = bots.get_mut(&bot_id) {
                let pending = matches!(phase, Phase::Busy { pending: true });
                *phase = match state {
                    BotState::Idle if pending => Phase::Celebrating(Instant::now() + CHEER),
                    BotState::Idle => self.reactions.idle(),
                    _ => Phase::Busy {
                        pending: pending
                            && matches!(
                                state,
                                BotState::Working | BotState::Thinking | BotState::WaitingApproval
                            ),
                    },
                };
                visible = phase.visible(state);
            }
            // El chat rápido usa idle para detectar finales sin message_done.
            self.emit(Event::BotStateChanged { bot_id, state });
            if visible != state {
                self.emit(Event::BotStateChanged {
                    bot_id,
                    state: visible,
                });
            }
        }
        self.reactions.changed.notify_one();
        self.record_state(bot_id, state);
    }

    pub(super) fn celebrate(&self, bot_id: BotId) {
        let mut bots = lock(&self.reactions.bots);
        let Some(phase) = bots.get_mut(&bot_id) else {
            return;
        };
        // task_report puede llegar durante el trabajo. Primero termina el
        // turno, sin ocultar permisos, fallos ni esperas de cuota.
        if let Phase::Busy { pending } = phase {
            *pending = matches!(
                lock(&self.states).get(&bot_id),
                Some(BotState::Working | BotState::Thinking | BotState::WaitingApproval)
            );
            return;
        }
        *phase = Phase::Celebrating(Instant::now() + CHEER);
        self.emit(Event::BotStateChanged {
            bot_id,
            state: BotState::Celebrating,
        });
        self.reactions.changed.notify_one();
    }

    pub(super) fn visible_states(&self, ids: impl Iterator<Item = BotId>) -> Vec<BotStateEntry> {
        let bots = lock(&self.reactions.bots);
        let states = lock(&self.states);
        ids.map(|bot_id| {
            let actual = states.get(&bot_id).copied().unwrap_or(BotState::Idle);
            let state = bots.get(&bot_id).map_or(actual, |p| p.visible(actual));
            BotStateEntry { bot_id, state }
        })
        .collect()
    }

    fn next_reaction(&self) -> Option<Instant> {
        let now = Instant::now();
        let mut bots = lock(&self.reactions.bots);
        let mut next = None;
        for (&bot_id, phase) in bots.iter_mut() {
            *phase = match phase {
                Phase::Idle(Some(at)) if *at <= now => Phase::Sleeping,
                Phase::Celebrating(at) if *at <= now => self.reactions.idle(),
                Phase::Idle(Some(at)) | Phase::Celebrating(at) => {
                    next = Some(next.map_or(*at, |n: Instant| n.min(*at)));
                    continue;
                }
                _ => continue,
            };
            self.emit(Event::BotStateChanged {
                bot_id,
                state: phase.visible(BotState::Idle),
            });
            if let Phase::Idle(Some(at)) = phase {
                next = Some(next.map_or(*at, |n| n.min(*at)));
            }
        }
        next
    }

    /// Un único temporizador hasta el próximo vencimiento. Sin plazos, solo
    /// se despierta cuando cambia el equipo o la actividad.
    pub(crate) fn spawn_reactions(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            loop {
                let changed = hub.reactions.changed.notified();
                if let Some(at) = hub.next_reaction() {
                    tokio::select! { _ = sleep_until(at) => {}, _ = changed => {} }
                } else {
                    changed.await;
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{BotSpec, Reply, Request, SendMode, Task, TaskState};
    use tokio::time::advance;
    use uuid::Uuid;

    async fn visible(hub: &Hub, id: BotId) -> BotState {
        tokio::task::yield_now().await;
        let (Reply::BotStates { states }, _) = hub.handle(Request::BotStates).await else {
            panic!("bot_states");
        };
        states.iter().find(|s| s.bot_id == id).unwrap().state
    }

    #[tokio::test(start_paused = true)]
    async fn zero_disables_idle_sleep_but_not_celebration() {
        let hub = Hub::for_tests_with(|config| config.idle_sleep_min = 0);
        let id = hub.test_front().id;
        assert_eq!(hub.next_reaction(), None);
        let timer = hub.spawn_reactions();
        advance(Duration::from_secs(24 * 60 * 60)).await;
        assert_eq!(visible(&hub, id).await, BotState::Idle);
        hub.celebrate(id);
        assert_eq!(visible(&hub, id).await, BotState::Celebrating);
        advance(CHEER).await;
        assert_eq!(visible(&hub, id).await, BotState::Idle);
        assert_eq!(hub.next_reaction(), None);
        timer.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_is_visual_and_an_incoming_message_wakes_the_bot() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let mut events = hub.subscribe();
        let timer = hub.spawn_reactions();
        let delay = Duration::from_secs(15 * 60);
        advance(delay - Duration::from_secs(1)).await;
        assert_eq!(visible(&hub, bot.id).await, BotState::Idle);
        advance(Duration::from_secs(1)).await;
        assert_eq!(visible(&hub, bot.id).await, BotState::Sleeping);
        assert!(
            matches!(events.try_recv(), Ok(Event::BotStateChanged { bot_id, state: BotState::Sleeping }) if bot_id == bot.id)
        );
        assert_ne!(lock(&hub.states).get(&bot.id), Some(&BotState::Sleeping));
        let (_, super::super::After::RunTurn(job)) = hub
            .handle(Request::SendMessage {
                channel: "general".into(),
                text: "Hola".into(),
                attachments: vec![],
                mode: SendMode::Queue,
                in_reply_to: None,
                client_id: None,
                effort: None,
            })
            .await
        else {
            panic!("falta turno")
        };
        hub.clone().run_turn(job).await;
        assert!(
            std::iter::from_fn(|| events.try_recv().ok()).any(|event| matches!(event,
            Event::BotStateChanged { bot_id, state: BotState::Listening } if bot_id == bot.id))
        );
        assert_eq!(visible(&hub, bot.id).await, BotState::Idle);
        timer.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn merge_celebrates_only_the_assignee_and_expires() {
        let hub = Hub::for_tests();
        let timer = hub.spawn_reactions();
        let bot = hub.create_bot(BotSpec::new("Pixel")).unwrap();
        let task = Task {
            id: Uuid::now_v7(),
            title: "Entrega".into(),
            description: None,
            state: TaskState::Merged,
            repo: Some("equipo/prueba".into()),
            issue_number: None,
            assigned_bot_id: Some(bot.id),
            worktree_path: None,
            branch: None,
            pr_number: Some(1),
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            waiting_for_check: None,
            note: None,
        };
        hub.db(|s| s.insert_task(&task)).unwrap();
        hub.publish_task_update(&task, TaskState::AwaitingMerge, None);
        assert_eq!(visible(&hub, bot.id).await, BotState::Celebrating);
        assert_eq!(visible(&hub, hub.test_front().id).await, BotState::Idle);
        advance(CHEER - Duration::from_secs(1)).await;
        assert_eq!(visible(&hub, bot.id).await, BotState::Celebrating);
        // Una edición de los metadatos de una tarea ya fusionada no prolonga el gesto.
        hub.publish_task_update(&task, TaskState::Merged, None);
        advance(Duration::from_secs(1)).await;
        assert_eq!(visible(&hub, bot.id).await, BotState::Idle);
        timer.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn timers_never_hide_work_or_a_real_quota_wait() {
        let hub = Hub::for_tests_with(|config| config.idle_sleep_min = 1);
        let id = hub.test_front().id;
        let timer = hub.spawn_reactions();
        hub.set_state(id, BotState::Working);
        hub.celebrate(id);
        advance(Duration::from_secs(60) + CHEER).await;
        assert_eq!(visible(&hub, id).await, BotState::Working);
        let mut events = hub.subscribe();
        hub.set_state(id, BotState::Idle);
        for expected in [BotState::Idle, BotState::Celebrating] {
            assert!(
                matches!(events.try_recv(), Ok(Event::BotStateChanged { bot_id, state }) if bot_id == id && state == expected)
            );
        }
        assert_eq!(visible(&hub, id).await, BotState::Celebrating);
        hub.set_state(id, BotState::Listening);
        advance(CHEER).await;
        assert_eq!(visible(&hub, id).await, BotState::Listening);
        hub.set_state(id, BotState::Sleeping);
        hub.celebrate(id);
        advance(CHEER).await;
        assert_eq!(visible(&hub, id).await, BotState::Sleeping);
        hub.set_state(id, BotState::Idle);
        assert_eq!(visible(&hub, id).await, BotState::Idle);
        timer.abort();
    }
}
