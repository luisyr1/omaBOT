//! Reacciones y control efímero de los turnos que nacen en un chat externo. No pasan por
//! la bandeja fiable: si el servicio no admite un emoji o hay red lenta, el texto sigue saliendo.

use tokio::sync::broadcast;

use super::super::{TurnId, TurnStatus, stop::StopTarget};
use super::actions::{nonce, same_pair};
use super::*;
use crate::gateway::TurnReaction;

const CAPACITY: usize = 512;

struct Origin {
    kind: GatewayKind,
    pair: GatewayChat,
    target: String,
    message_ref: String,
    reaction: Option<TurnReaction>,
    stop_token: Option<String>,
    panel_ref: Option<String>,
    live: Vec<TurnId>,
    thinking: bool,
    outcome: TurnReaction,
}

type SharedOrigin = Arc<Mutex<Origin>>;
type Notice = (SharedOrigin, TurnReaction);

pub(in crate::hub) struct Progress {
    by_turn: Mutex<HashMap<TurnId, SharedOrigin>>,
    notices: broadcast::Sender<Notice>,
}

impl Progress {
    pub(super) fn new() -> Self {
        Self {
            by_turn: Mutex::default(),
            notices: broadcast::channel(CAPACITY).0,
        }
    }

    pub(super) fn forget(&self, kind: GatewayKind) {
        lock(&self.by_turn).retain(|_, origin| lock(origin).kind != kind);
    }

    fn track(
        &self,
        kind: GatewayKind,
        pair: &GatewayChat,
        thread: Option<&str>,
        message_ref: &str,
        turns: impl IntoIterator<Item = TurnId>,
    ) {
        let ids: std::collections::BTreeSet<_> = turns.into_iter().collect();
        let mut tracked = lock(&self.by_turn);
        if ids.is_empty() || tracked.len() + ids.len() > CAPACITY {
            return;
        }
        let origin = Arc::new(Mutex::new(Origin {
            kind,
            pair: pair.clone(),
            target: route(&pair.chat_id, thread),
            message_ref: message_ref.to_owned(),
            reaction: None,
            stop_token: nonce().ok(),
            panel_ref: None,
            live: ids.iter().copied().collect(),
            thinking: false,
            outcome: TurnReaction::Done,
        }));
        for id in ids {
            tracked.insert(id, origin.clone());
        }
        let _ = self.notices.send((origin, TurnReaction::Received));
    }

    /// Se llama bajo el cerrojo de turnos, para ordenar el registro y las transiciones.
    pub(in crate::hub) fn update(&self, id: TurnId, status: &TurnStatus) {
        let mut tracked = lock(&self.by_turn);
        let Some(origin) = tracked.get(&id).cloned() else {
            return;
        };
        let mut entry = lock(&origin);
        let reaction = match status {
            TurnStatus::Queued => return,
            TurnStatus::Running if entry.thinking => return,
            TurnStatus::Running => {
                entry.thinking = true;
                TurnReaction::Thinking
            }
            terminal => {
                let outcome = match terminal {
                    TurnStatus::Cancelled => TurnReaction::Stopped,
                    TurnStatus::Failed { .. } | TurnStatus::SignedOut { .. } => {
                        TurnReaction::Failed
                    }
                    _ => TurnReaction::Done,
                };
                entry.outcome = entry.outcome.max(outcome);
                tracked.remove(&id);
                entry.live.retain(|turn| *turn != id);
                if !entry.live.is_empty() {
                    return;
                }
                entry.stop_token = None;
                entry.outcome
            }
        };
        drop(entry);
        let _ = self.notices.send((origin, reaction));
    }

    fn take_stop(
        &self,
        kind: GatewayKind,
        pair: &GatewayChat,
        panel_ref: &str,
        token: &str,
    ) -> Vec<TurnId> {
        let tracked = lock(&self.by_turn);
        for origin in tracked.values() {
            let mut entry = lock(origin);
            if entry.kind == kind
                && same_pair(&entry.pair, pair)
                && entry.panel_ref.as_deref() == Some(panel_ref)
                && entry
                    .stop_token
                    .as_deref()
                    .is_some_and(|t| same_code(t, token))
            {
                entry.stop_token = None;
                return entry.live.clone();
            }
        }
        Vec::new()
    }
}

impl Hub {
    pub(super) fn track_gateway_progress(
        &self,
        kind: GatewayKind,
        chat: &GatewayChat,
        thread: Option<&str>,
        message_ref: &str,
        ids: &[TurnId],
    ) {
        let turns = lock(&self.turns);
        let ids = ids.iter().copied().filter(|id| turns.contains_key(id));
        self.gateways
            .progress
            .track(kind, chat, thread, message_ref, ids.clone());
        // Un turno en cola puede haber arrancado al mismo tiempo que se aceptaba el mensaje.
        for id in ids {
            if let Some(t) = turns.get(&id) {
                self.gateways.progress.update(id, &t.status.borrow());
            }
        }
    }

    pub(super) fn start_gateway_progress(self: &Arc<Self>, gw: Arc<dyn Gateway>) -> JoinHandle<()> {
        let mut rx = self.gateways.progress.notices.subscribe();
        let hub = self.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok((origin, state)) => {
                        hub.show_gateway_progress(gw.as_ref(), origin, state).await
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!(perdidos = n, "se han omitido estados de la pasarela");
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        })
    }

    fn gateway_pair_is_current(&self, kind: GatewayKind, pair: &GatewayChat) -> bool {
        let cfg = self.gw_config(kind);
        cfg.enabled
            && (!cfg.dm_only || pair.kind == GatewayChatKind::Direct)
            && self
                .db(|s| s.gateway_chat(kind, &pair.chat_id))
                .ok()
                .flatten()
                .is_some_and(|current| same_pair(&current, pair))
    }

    async fn show_gateway_progress(
        &self,
        gw: &dyn Gateway,
        origin: SharedOrigin,
        state: TurnReaction,
    ) {
        let (kind, pair, target, message_ref, previous) = {
            let entry = lock(&origin);
            (
                entry.kind,
                entry.pair.clone(),
                entry.target.clone(),
                entry.message_ref.clone(),
                entry.reaction,
            )
        };
        if gw.kind() != kind || !self.gateway_pair_is_current(kind, &pair) {
            return;
        }
        match gw.react(&target, &message_ref, state).await {
            Ok(()) => {
                lock(&origin).reaction = Some(state);
                if let Some(old) = previous.filter(|old| *old != state)
                    && let Err(e) = gw.unreact(&target, &message_ref, old).await
                {
                    tracing::debug!(
                        pasarela = kind.as_str(),
                        "no se pudo quitar la reacción anterior del turno: {e}"
                    );
                }
            }
            Err(e) => tracing::debug!(
                pasarela = kind.as_str(),
                "no se pudo poner la reacción de turno: {e}"
            ),
        }
        match state {
            TurnReaction::Received => {
                let token = lock(&origin).stop_token.clone();
                if let Some(token) = token {
                    let mut out = Outbound::plain("Turno en curso o en cola.").silent(true);
                    out.buttons = vec![vec![Button {
                        label: "Parar".into(),
                        data: format!("s:{token}"),
                    }]];
                    if let Ok(r) = self
                        .receipt_gateway(
                            gw,
                            None,
                            TextOrigin::Progress.reply(gw, &target, &message_ref, out),
                        )
                        .await
                    {
                        lock(&origin).panel_ref = Some(r);
                    }
                }
            }
            TurnReaction::Thinking => {}
            TurnReaction::Done | TurnReaction::Stopped | TurnReaction::Failed => {
                let panel = lock(&origin).panel_ref.take();
                if let Some(panel) = panel {
                    let _ = gw.delete(&target, &panel).await;
                }
            }
        }
    }

    pub(super) fn stop_from_gateway(
        &self,
        kind: GatewayKind,
        pair: &GatewayChat,
        panel_ref: &str,
        token: &str,
    ) -> &'static str {
        if self.gateway_pair_is_current(kind, pair) {
            let ids = self
                .gateways
                .progress
                .take_stop(kind, pair, panel_ref, token);
            if !ids.is_empty() && !self.stop(&StopTarget::Turns(ids)).turn_ids.is_empty() {
                return "He pedido parar ese turno.";
            }
        }
        "Ese turno ya no se puede parar desde este botón."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn one_original_message_aggregates_its_initial_responders() {
        let progress = Progress::new();
        let mut rx = progress.notices.subscribe();
        let pair = GatewayChat {
            chat_id: "431".into(),
            user_id: "123".into(),
            name: "Prueba".into(),
            kind: GatewayChatKind::Direct,
            paired_at_ms: 1,
            bot_id: None,
            brief: false,
            last_seen_ms: None,
        };
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        progress.track(GatewayKind::Telegram, &pair, None, "5", [a, b, a]);
        let (origin, notice) = rx.try_recv().unwrap();
        assert_eq!(lock(&origin).message_ref, "5");
        assert_eq!(notice, TurnReaction::Received);
        progress.update(a, &TurnStatus::Running);
        assert_eq!(rx.try_recv().unwrap().1, TurnReaction::Thinking);
        progress.update(
            a,
            &TurnStatus::Failed {
                error: "Fallo de prueba".into(),
            },
        );
        progress.update(b, &TurnStatus::Running);
        assert!(rx.try_recv().is_err());
        progress.update(b, &TurnStatus::Cancelled);
        assert_eq!(rx.try_recv().unwrap().1, TurnReaction::Failed);
        assert!(lock(&origin).stop_token.is_none());
        assert!(lock(&progress.by_turn).is_empty());
    }
}
