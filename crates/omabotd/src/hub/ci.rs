//! Flujo privado de una ejecución CLI. Cada turno se registra antes de arrancar;
//! se da de baja al salir de run_turn, también si ha disparado trabajo al cerrar.

use std::sync::{Arc, Mutex};

use omabot_proto::ci::RunOutcome;
use omabot_proto::{BotId, Dispatch, DispatchState, ErrorCode, Event, MAX_MESSAGE_TEXT, Reply};
use tokio::sync::broadcast;

use super::{After, Failure, Hub, TurnId, TurnStatus, bad, lock, not_found};

pub(super) struct RunTracker {
    tx: broadcast::Sender<Reply>,
    state: Mutex<(usize, RunOutcome)>,
}

impl RunTracker {
    pub(super) fn add_turn(&self) {
        lock(&self.state).0 += 1;
    }

    pub(super) fn publish(&self, reply: Reply) {
        let _ = self.tx.send(reply);
    }

    fn finish(&self, status: &TurnStatus) {
        let mut state = lock(&self.state);
        state.0 -= 1;
        match status {
            TurnStatus::Done { .. } => state.1.succeeded += 1,
            TurnStatus::Cancelled => state.1.cancelled += 1,
            _ => state.1.failed += 1,
        }
        if state.0 == 0 {
            let _ = self.tx.send(Reply::RunFinished { outcome: state.1 });
        }
    }
}

pub(super) struct TrackedTurn {
    pub tracker: Arc<RunTracker>,
    /// El turno ya cuenta como pendiente al registrarse. Un control de desarrollo
    /// puede mantenerlo pendiente después de que termine el motor.
    holds: usize,
}

impl TrackedTurn {
    pub(super) fn new(tracker: Arc<RunTracker>) -> Self {
        Self { tracker, holds: 1 }
    }
}

pub(super) struct FinishGuard {
    hub: Arc<Hub>,
    id: TurnId,
}

impl Drop for FinishGuard {
    fn drop(&mut self) {
        self.hub.finish_ci(self.id);
    }
}

impl Hub {
    pub(super) fn accept_ci(&self, bot_id: BotId, text: String) -> Result<(Reply, After), Failure> {
        if text.len() > MAX_MESSAGE_TEXT {
            return Err((
                ErrorCode::MessageTooLarge,
                format!("el mensaje ocupa más de {} KiB", MAX_MESSAGE_TEXT / 1024),
            ));
        }
        if text.trim().is_empty() {
            return Err(bad("mensaje vacío"));
        }
        let bot = self.active_bot(bot_id)?;
        let id = bot
            .channel_id
            .ok_or_else(|| not_found("el bot no tiene canal directo"))?;
        let channel = self
            .dbx(|s| s.find_channel(&id.to_string()))?
            .ok_or_else(|| not_found("el bot no tiene canal directo"))?;
        if channel.archived {
            return Err(bad("el canal del bot está archivado"));
        }
        let (tx, rx) = broadcast::channel(256);
        let tracker = Arc::new(RunTracker {
            tx,
            state: Mutex::default(),
        });
        self.accept_direct(
            self.update.admit()?,
            bot,
            channel,
            text,
            vec![],
            None,
            omabot_proto::TurnOrigin::Person,
            Some((tracker, rx)),
        )
    }

    pub(super) fn ci_guard(self: &Arc<Self>, id: TurnId) -> Option<FinishGuard> {
        self.ci_tracker(id)?;
        Some(FinishGuard {
            hub: self.clone(),
            id,
        })
    }

    pub(super) fn hold_ci(self: &Arc<Self>, id: TurnId) -> Option<FinishGuard> {
        let mut turns = lock(&self.turns);
        turns.get_mut(&id)?.ci.as_mut()?.holds += 1;
        Some(FinishGuard {
            hub: self.clone(),
            id,
        })
    }

    pub(super) fn finish_ci(&self, id: TurnId) {
        if let Some(turn) = lock(&self.turns).get_mut(&id)
            && let Some(ci) = turn.ci.as_mut()
        {
            ci.holds -= 1;
            if ci.holds == 0
                && let Some(ci) = turn.ci.take()
            {
                ci.tracker.finish(&turn.status.borrow());
            }
        }
    }

    pub(super) fn is_ci_turn(&self, turn: TurnId) -> bool {
        lock(&self.turns).get(&turn).is_some_and(|t| t.ci.is_some())
    }

    fn ci_tracker(&self, turn: TurnId) -> Option<Arc<RunTracker>> {
        lock(&self.turns)
            .get(&turn)?
            .ci
            .as_ref()
            .map(|ci| ci.tracker.clone())
    }

    pub(super) fn record_ci_checks_failed(&self, turn: TurnId) {
        if let Some(tracker) = self.ci_tracker(turn) {
            lock(&tracker.state).1.failed_checks += 1;
        }
    }

    pub(super) fn record_ci_dispatch(&self, turn: TurnId, dispatch: &Dispatch) {
        if let Some(tracker) = self.ci_tracker(turn) {
            if matches!(
                dispatch.state,
                DispatchState::Blocked | DispatchState::Failed | DispatchState::Missing
            ) {
                lock(&tracker.state).1.incomplete_dispatches += 1;
            }
            if tracker.tx.receiver_count() > 0 {
                tracker.publish(Reply::RunEvent {
                    event: Box::new(Event::DispatchUpdated {
                        dispatch: dispatch.clone(),
                    }),
                });
            }
        }
    }

    pub(super) fn ci_publication(&self, event: &Event) -> Option<(Arc<RunTracker>, Reply)> {
        let id = match event {
            Event::MessageDelta { message_id, .. }
            | Event::MessageDone { message_id, .. }
            | Event::ToolActivity { message_id, .. }
            | Event::TurnPlan { message_id, .. }
            | Event::TurnCancelled { message_id, .. }
            | Event::Error {
                message_id: Some(message_id),
                ..
            } => message_id,
            _ => return None,
        };
        let tracker = self.ci_tracker(*id)?;
        (tracker.tx.receiver_count() > 0).then(|| {
            (
                tracker,
                Reply::RunEvent {
                    event: Box::new(event.clone()),
                },
            )
        })
    }
}
