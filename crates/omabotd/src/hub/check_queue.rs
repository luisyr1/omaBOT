//! Una cola local para todos los guiones de control del daemon (#456).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use omabot_proto::{Event, Task, TaskId, TaskState};
use tokio::sync::{Semaphore, SemaphorePermit, watch};

use super::{Hub, Published, TurnId, lock};
use crate::tools::dev::{self, CheckRun};

const RETRY: Duration = Duration::from_secs(1);

pub(super) struct CheckQueue {
    slots: Semaphore,
    capacity: u32,
    waiting: Mutex<HashMap<TaskId, usize>>,
    #[cfg(test)]
    proc_root: std::sync::OnceLock<std::path::PathBuf>,
}

impl CheckQueue {
    pub(super) fn new(parallel: usize) -> Self {
        let capacity = u32::try_from(parallel.clamp(1, Semaphore::MAX_PERMITS)).unwrap_or(u32::MAX);
        Self {
            slots: Semaphore::new(capacity as usize),
            capacity,
            waiting: Mutex::default(),
            #[cfg(test)]
            proc_root: Default::default(),
        }
    }

    pub(super) fn parallel(&self) -> usize {
        self.capacity as usize
    }

    /// La limpieza no debe coincidir con un control que aún usa el worktree.
    pub(super) async fn cleanup_slot(&self) -> Option<SemaphorePermit<'_>> {
        self.slots.acquire_many(self.capacity).await.ok()
    }

    pub(super) fn annotate(&self, task: &mut Task) {
        task.waiting_for_check =
            (can_check(task) && lock(&self.waiting).contains_key(&task.id)).then_some(true);
    }

    fn proc_root(&self) -> &Path {
        #[cfg(test)]
        if let Some(root) = self.proc_root.get() {
            return root;
        }
        Path::new("/proc")
    }

    #[cfg(test)]
    pub(super) async fn slots_for_test(&self) -> SemaphorePermit<'_> {
        self.slots.acquire().await.unwrap()
    }

    #[cfg(test)]
    pub(super) fn has_free_slot(&self) -> bool {
        self.slots.available_permits() != 0
    }

    #[cfg(test)]
    pub(super) fn use_proc(&self, root: &Path) {
        self.proc_root.set(root.to_owned()).unwrap();
    }
}

fn can_check(task: &Task) -> bool {
    !task.state.is_terminal() && !matches!(task.state, TaskState::Failed | TaskState::Stopped)
}

/// Reloj del turno que llamó a task_check. Conserva el fin de la última espera aunque
/// el vigilante no haya visto el principio (un watch puede coalescer cambios).
#[derive(Clone, Copy, Default)]
pub(super) struct CheckPause {
    pub count: usize,
    pub resumed_at: Option<Instant>,
}

struct Waiting<'a> {
    hub: &'a Hub,
    id: TaskId,
    pause: Option<watch::Sender<CheckPause>>,
}

impl<'a> Waiting<'a> {
    fn new(hub: &'a Hub, id: TaskId, turn: Option<TurnId>) -> Self {
        let pause = turn.and_then(|id| lock(&hub.turns).get(&id).map(|t| t.check_pause.clone()));
        if let Some(signal) = &pause {
            signal.send_modify(|s| s.count += 1);
        }
        hub.change_check_wait(id, true);
        Self { hub, id, pause }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.hub.change_check_wait(self.id, false);
        if let Some(signal) = &self.pause {
            signal.send_modify(|s| {
                s.count -= 1;
                if s.count == 0 {
                    s.resumed_at = Some(Instant::now());
                }
            });
        }
    }
}

impl Hub {
    fn change_check_wait(&self, id: TaskId, add: bool) {
        // Comparte el orden de publicación con emit. No se guarda una espera efímera en
        // SQLite ni se registra como progreso de la tarea en la línea de tiempo.
        let store = lock(&self.store);
        let mut waiting = lock(&self.check_queue.waiting);
        let changed = if add {
            let count = waiting.entry(id).or_default();
            *count += 1;
            *count == 1
        } else if let Some(count) = waiting.get_mut(&id) {
            *count -= 1;
            *count == 0 && waiting.remove(&id).is_some()
        } else {
            false
        };
        drop(waiting);
        if changed && let Ok(Some(mut task)) = store.as_ref().map_or(Ok(None), |db| db.get_task(id))
        {
            self.check_queue.annotate(&mut task);
            let _ = self.events.send(Published {
                seq: None,
                event: Event::TaskUpdated { task },
            });
        }
    }

    pub(super) fn check_still_current(&self, task: &Task, path: &Path) -> bool {
        !self.is_draining()
            && self
                .db(|s| s.get_task(task.id))
                .ok()
                .flatten()
                .is_some_and(|t| {
                    can_check(&t)
                        && t.assigned_bot_id == task.assigned_bot_id
                        && t.worktree_path
                            .as_deref()
                            .is_some_and(|p| Path::new(p) == path)
                })
    }

    async fn check_slot(
        &self,
        task: &Task,
        path: &Path,
        turn: Option<TurnId>,
    ) -> Option<SemaphorePermit<'_>> {
        let queue = &self.check_queue;
        let allows = || self.check_pressure().allows(queue.proc_root());
        if !self.check_still_current(task, path) {
            return None;
        }
        let cancel = turn.and_then(|id| self.cancel_signal(id));
        if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
            return None;
        }
        if allows()
            && let Ok(slot) = queue.slots.try_acquire()
        {
            return Some(slot);
        }
        let _waiting = Waiting::new(self, task.id, turn);
        let cancelled = async {
            match cancel {
                Some(mut rx) => super::cancel_requested(&mut rx).await,
                None => std::future::pending().await,
            }
        };
        let admit = async {
            loop {
                if !self.check_still_current(task, path) {
                    return None;
                }
                if allows() {
                    let acquire = queue.slots.acquire();
                    tokio::pin!(acquire);
                    let slot = loop {
                        tokio::select! {
                            slot = &mut acquire => break slot.ok()?,
                            () = tokio::time::sleep(RETRY) => {
                                if !self.check_still_current(task, path) {
                                    return None;
                                }
                            }
                        }
                    };
                    if !self.check_still_current(task, path) {
                        return None;
                    }
                    // La muestra de antes del semáforo puede haber envejecido en la cola.
                    // Si empeoró la presión, se devuelve el hueco antes de volver a dormir.
                    if allows() {
                        return Some(slot);
                    }
                }
                tokio::time::sleep(RETRY).await;
            }
        };
        tokio::select! {
            biased;
            () = cancelled => None,
            result = admit => result,
        }
    }

    /// La espera no es una ejecución: no tiene plazo de control ni resultado que contar.
    pub(crate) async fn run_task_checks(
        &self,
        task: &Task,
        path: &Path,
        turn: Option<TurnId>,
        ci: bool,
    ) -> Option<Result<CheckRun, String>> {
        self.run_task_checks_inner(task, path, turn, ci, dev::CHECK_TIMEOUT)
            .await
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) async fn run_task_checks_with_timeout(
        &self,
        task: &Task,
        path: &Path,
        turn: Option<TurnId>,
        ci: bool,
        timeout: Duration,
    ) -> Option<Result<CheckRun, String>> {
        self.run_task_checks_inner(task, path, turn, ci, timeout)
            .await
    }

    async fn run_task_checks_inner(
        &self,
        task: &Task,
        path: &Path,
        turn: Option<TurnId>,
        ci: bool,
        timeout: Duration,
    ) -> Option<Result<CheckRun, String>> {
        let seat = turn.and_then(|id| self.pause_seat(id));
        let slot = self.check_slot(task, path, turn).await?;
        let (jobs, low_priority) = self.check_execution();
        let execution_id = match turn {
            Some(turn) => format!("control-tarea-{}-turno-{turn}", task.id),
            None => format!("control-tarea-{}", task.id),
        };
        let run = dev::run_checks_with_timeout(
            path,
            jobs,
            low_priority,
            Some(&execution_id),
            ci,
            timeout,
        );
        let result = if let Some(mut cancel) = turn.and_then(|id| self.cancel_signal(id)) {
            tokio::select! {
                biased;
                () = super::cancel_requested(&mut cancel) => None,
                out = run => Some(out),
            }
        } else {
            Some(run.await)
        };
        drop(slot);
        if let Some(seat) = seat
            && !seat.resume().await
        {
            return None;
        }
        result
    }
}
