//! Espera de actualización. A diferencia del apagado, no cancela turnos.
//! Preparar de nuevo con el mismo UUID renueva el plazo. Consultar no lo alarga,
//! así que perder el cliente (incluso con el socket abierto) no bloquea al equipo.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::ErrorCode;
use omabot_proto::update::{UpdateAction, UpdateReply, UpdateRequest, UpdateState};
use tokio::sync::Notify;
use tokio::time::Instant;
use uuid::Uuid;

use super::{Failure, Hub, lock};

const LEASE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct UpdateGate {
    operation: Mutex<Option<(Uuid, Instant)>>,
    changed: Notify,
    // Cada alta conserva una referencia hasta registrar el turno. Las tareas
    // que abarcan varios turnos la conservan hasta terminar también su cierre.
    work: Arc<()>,
}

impl UpdateGate {
    fn active(&self) -> std::sync::MutexGuard<'_, Option<(Uuid, Instant)>> {
        let mut op = lock(&self.operation);
        if op.is_some_and(|(_, until)| until <= Instant::now()) {
            *op = None;
            self.changed.notify_waiters();
        }
        op
    }

    pub(super) fn blocked(&self) -> bool {
        self.active().is_some()
    }

    pub(super) fn track(&self) -> Arc<()> {
        self.work.clone()
    }

    pub(super) fn admit(&self) -> Result<Arc<()>, Failure> {
        let op = self.active();
        if op.is_some() {
            return Err((
                ErrorCode::Conflict,
                "omaBOT está preparando una actualización. Inténtalo más tarde.".into(),
            ));
        }
        Ok(self.track())
    }

    pub(super) async fn wait(&self) -> Arc<()> {
        loop {
            let changed = self.changed.notified();
            let deadline = match *self.active() {
                None => return self.track(),
                Some((_, until)) => until,
            };
            tokio::select! {
                _ = changed => {}
                _ = tokio::time::sleep_until(deadline) => {}
            }
        }
    }
}

impl Hub {
    pub(crate) fn update_status(&self, req: UpdateRequest) -> Result<UpdateReply, Failure> {
        let mut op = self.update.active();
        let action = req
            .checked_action(op.map(|(id, _)| id))
            .map_err(|why| (ErrorCode::Conflict, why.into()))?;
        let operation_id = req.operation_id;
        let state = if action == UpdateAction::CancelUpdate {
            *op = None;
            self.update.changed.notify_waiters();
            UpdateState::Cancelled
        } else {
            if action == UpdateAction::PrepareUpdate {
                *op = Some((operation_id, Instant::now() + LEASE));
                self.busy.bump();
            }
            // Solo la cola persistente puede cruzar el reinicio. Un turno
            // aceptado en memoria cuenta incluso antes de conseguir su plaza.
            // Antes del recorrido puede haber altas a medio registrar. Después
            // puede seguir el cierre de un turno que ya publicó su resultado.
            let admitting = Arc::strong_count(&self.update.work) > 1;
            let queued = self.busy.human_queued();
            let pending = lock(&self.turns)
                .iter()
                .any(|(id, t)| !queued.contains_key(id) && !t.status.borrow().is_finished());
            if admitting
                || pending
                || Arc::strong_count(&self.update.work) > 1
                || !self.dbx(|s| s.open_dispatches())?.is_empty()
            {
                UpdateState::Waiting
            } else {
                UpdateState::Ready
            }
        };
        Ok(UpdateReply::UpdateStatus {
            operation_id,
            state,
        })
    }
}
