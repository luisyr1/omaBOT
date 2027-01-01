//! Una cola local para todos los guiones de control del daemon (#456).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use omabot_proto::{BotId, Event, Task, TaskId, TaskState};
#[cfg(test)]
use tokio::sync::broadcast;
use tokio::sync::{Semaphore, SemaphorePermit, watch};

use super::{Hub, Published, TurnId, lock};
use crate::tools::dev::{self, CheckRun};

const RETRY: Duration = Duration::from_secs(1);
/// Cuánto vale un resultado en rojo. Basta para que lo recoja un bot que perdió la respuesta, y no
/// repite para siempre un fallo ajeno al código, como un disco lleno.
const RED_FOR: Duration = Duration::from_secs(5 * 60);

/// Último resultado de un worktree, con el contenido que se comprobó.
struct CachedCheck {
    fingerprint: String,
    run: CheckRun,
    at: Instant,
}

impl CachedCheck {
    /// El resultado, si vale para `fingerprint`. Uno rojo dice que es repetido.
    fn reuse(&self, fingerprint: &str, now: Instant) -> Option<CheckRun> {
        let age = now.duration_since(self.at);
        if self.fingerprint != fingerprint || (!self.run.ok && age >= RED_FOR) {
            return None;
        }
        let mut run = self.run.clone();
        if !run.ok {
            run.output.push_str(&format!(
                "\n(Resultado de hace {} s. Si el fallo no es de tus cambios, repite el control pasados {} minutos.)",
                age.as_secs(),
                RED_FOR.as_secs() / 60
            ));
        }
        Some(run)
    }
}

pub(super) struct CheckQueue {
    slots: Semaphore,
    capacity: u32,
    waiting: Mutex<HashMap<TaskId, usize>>,
    worktree_locks: Mutex<HashMap<std::path::PathBuf, Weak<tokio::sync::Mutex<()>>>>,
    results: Mutex<HashMap<std::path::PathBuf, CachedCheck>>,
    #[cfg(test)]
    proc_root: std::sync::OnceLock<std::path::PathBuf>,
    #[cfg(test)]
    test_events: broadcast::Sender<CheckEvent>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CheckEvent {
    WaitingForWorktree(TaskId),
    Spawned(TaskId),
}

impl CheckQueue {
    pub(super) fn new(parallel: usize) -> Self {
        let capacity = u32::try_from(parallel.clamp(1, Semaphore::MAX_PERMITS)).unwrap_or(u32::MAX);
        #[cfg(test)]
        let (test_events, _) = broadcast::channel(16);
        Self {
            slots: Semaphore::new(capacity as usize),
            capacity,
            waiting: Mutex::default(),
            worktree_locks: Mutex::default(),
            results: Mutex::default(),
            #[cfg(test)]
            proc_root: Default::default(),
            #[cfg(test)]
            test_events,
        }
    }

    #[cfg(test)]
    pub(super) fn subscribe_test_events(&self) -> broadcast::Receiver<CheckEvent> {
        self.test_events.subscribe()
    }

    #[cfg(test)]
    fn test_event(&self, event: CheckEvent) {
        let _ = self.test_events.send(event);
    }

    pub(super) fn parallel(&self) -> usize {
        self.capacity as usize
    }

    pub(super) fn worktree_lock(&self, path: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = lock(&self.worktree_locks);
        locks.retain(|_, value| value.strong_count() > 0);
        if let Some(value) = locks.get(path).and_then(Weak::upgrade) {
            return value;
        }
        let value = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(path.to_owned(), Arc::downgrade(&value));
        value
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
    pub(super) async fn lock_worktree_for_check(
        &self,
        task: &Task,
        path: &Path,
        turn: Option<TurnId>,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let worktree = self.check_queue.worktree_lock(path);
        if let Ok(guard) = worktree.clone().try_lock_owned() {
            return Some(guard);
        }
        #[cfg(test)]
        self.check_queue
            .test_event(CheckEvent::WaitingForWorktree(task.id));
        let waiting = Waiting::new(self, task.id, turn);
        let mut cancel = turn.and_then(|id| self.cancel_signal(id));
        let cancelled = async {
            match cancel.as_mut() {
                Some(rx) => super::cancel_requested(rx).await,
                None => std::future::pending().await,
            }
        };
        let guard = tokio::select! {
            biased;
            () = cancelled => return None,
            guard = worktree.lock_owned() => guard,
        };
        drop(waiting);
        Some(guard)
    }

    /// Mientras se entrega o se reintegra lo hecho sin preguntar, nadie más toca la carpeta: ni
    /// controles, ni órdenes encerradas, ni otra entrega. En las demás tareas, nada nuevo.
    pub(crate) async fn hold_folder(
        &self,
        bot: BotId,
        task: &Task,
        path: &Path,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, String> {
        if !self.orders_are_confined(bot, Some(task.id)) {
            return Ok(None);
        }
        self.lock_worktree_for_check(task, path, self.turn_of(bot).0)
            .await
            .map(Some)
            .ok_or_else(|| "el turno se ha cancelado".into())
    }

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
            && !self.unrestored(path)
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
        let _guard = self.lock_worktree_for_check(task, path, turn).await?;
        self.run_task_checks_inner(task, path, turn, ci, dev::CHECK_TIMEOUT)
            .await
    }

    /// Una misma cabecera comparte resultado; cabeceras distintas quedan serializadas por worktree.
    pub(crate) async fn run_task_checks_deduplicated(
        &self,
        task: &Task,
        path: &Path,
        turn: Option<TurnId>,
        ci: bool,
        fingerprint: Option<String>,
    ) -> Option<Result<CheckRun, String>> {
        let _guard = self.lock_worktree_for_check(task, path, turn).await?;
        if let Some(fingerprint) = fingerprint.as_ref()
            && let Ok(alone) = self.worked_alone(task.id)
            && let fingerprint = &dev::sealed(fingerprint, alone)
            && let Some(run) = lock(&self.check_queue.results)
                .get(path)
                .and_then(|cached| cached.reuse(fingerprint, Instant::now()))
        {
            return Some(Ok(run));
        }
        let result = self
            .run_task_checks_inner(task, path, turn, ci, dev::CHECK_TIMEOUT)
            .await?;
        if let (Ok(run), Some(fingerprint)) = (&result, fingerprint) {
            let cached = CachedCheck {
                // Según cómo ha corrido, no según cómo esté marcada la tarea al acabar.
                fingerprint: dev::sealed(&fingerprint, run.confined),
                run: run.clone(),
                at: Instant::now(),
            };
            lock(&self.check_queue.results).insert(path.to_owned(), cached);
        }
        Some(result)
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

    /// Los controles ejecutan lo que el bot ha dejado en la carpeta. Si ha trabajado ahí sin
    /// preguntar, corren encerrados; si no se puede, no corren.
    fn check_place<'a>(
        &self,
        task: &Task,
        worktree: &'a Path,
    ) -> Result<dev::CheckPlace<'a>, String> {
        if !self.worked_alone(task.id)? {
            return Ok(dev::CheckPlace {
                worktree,
                #[cfg(target_os = "linux")]
                confined: None,
            });
        }
        #[cfg(target_os = "linux")]
        {
            let git = self
                .task_git_dir(task.id)
                .ok_or("no comprobado: no se sabe de qué repositorio es la carpeta de la tarea")?;
            let program = std::env::current_exe()
                .map_err(|e| format!("no comprobado: no se encuentra omaBOT: {e}"))?;
            Ok(dev::CheckPlace {
                worktree,
                confined: Some(dev::ConfinedCheck {
                    program,
                    tickets: crate::confine::tickets::root(&self.config.data_dir),
                    git,
                }),
            })
        }
        #[cfg(not(target_os = "linux"))]
        Err("no comprobado: los controles encerrados solo funcionan en Linux".into())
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
        let place = match self.check_place(task, path) {
            Ok(place) => place,
            Err(e) => return Some(Err(e)),
        };
        let run = dev::run_checks_with_timeout_observed(
            place,
            jobs,
            low_priority,
            Some(&execution_id),
            ci,
            timeout,
            #[cfg(test)]
            {
                let events = self.check_queue.test_events.clone();
                move || {
                    let _ = events.send(CheckEvent::Spawned(task.id));
                }
            },
            #[cfg(not(test))]
            || {},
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
        // Todas las vías pasan por aquí. Se mira al final: si la tarea se marcó mientras corría,
        // lo que haya salido sin encerrar no se entrega, ni en verde ni en rojo.
        result.map(|result| {
            let run = result?;
            if !run.confined && self.worked_alone(task.id)? {
                return Err(
                    "no comprobado: el bot empezó a trabajar sin preguntar mientras corrían los \
                     controles. Hay que repetirlos encerrados"
                        .into(),
                );
            }
            Ok(run)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached(ok: bool, at: Instant) -> CachedCheck {
        CachedCheck {
            fingerprint: "head-a".into(),
            run: CheckRun {
                confined: false,
                ok,
                rust_deferred: false,
                code: Some(i32::from(!ok)),
                output: "salida".into(),
                secs: 142,
            },
            at,
        }
    }

    #[test]
    fn a_red_result_expires_and_says_it_is_repeated() {
        let start = Instant::now();
        let red = cached(false, start);
        let soon = red
            .reuse("head-a", start + Duration::from_secs(20))
            .unwrap();
        assert!(!soon.ok && soon.output.starts_with("salida"));
        assert!(soon.output.contains("hace 20 s"), "{}", soon.output);
        assert!(red.reuse("head-a", start + RED_FOR).is_none(), "se repite");
        assert!(red.reuse("head-b", start).is_none(), "otro contenido");
    }

    #[test]
    fn a_green_result_lasts_while_the_content_does() {
        let start = Instant::now();
        let green = cached(true, start);
        let later = green.reuse("head-a", start + RED_FOR * 100).unwrap();
        assert!(later.ok);
        assert_eq!(later.output, "salida");
        assert!(green.reuse("head-b", start).is_none());
    }
}
