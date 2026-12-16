//! Cola de medición con un escritor y un plazo de cierre.
use omabot_store::approval_stats::{ApprovalOpening, ApprovalResolver, ApprovalWriter};
use omabot_store::{Result, Store, StoreError};
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::lock;
use crate::server::ProfileLock;

const CAPACITY: usize = 32;
const DRAIN: Duration = Duration::from_millis(250);
const RETRY_DELAY: Duration = Duration::from_millis(5);

pub(crate) struct Sample {
    pub opening: ApprovalOpening,
    pub allowed: bool,
    pub resolved_at: i64,
}

enum Job {
    Decision(Sample),
    Day(String),
    Request(Uuid),
    Prune(String),
    #[cfg(test)]
    Pause(
        Option<std::path::PathBuf>,
        oneshot::Sender<()>,
        std::sync::mpsc::Receiver<()>,
    ),
}

#[derive(Default)]
struct Pending {
    jobs: VecDeque<Job>,
    lost_days: BTreeSet<String>,
    lost_requests: BTreeSet<Uuid>,
    prune_before: Option<String>,
    deadline: Option<Instant>,
}

type Queue = (Mutex<Pending>, Condvar);

pub(crate) struct Measurements {
    queue: Arc<Queue>,
    finished: Mutex<Option<oneshot::Receiver<()>>>,
    capacity: usize,
}

impl Measurements {
    pub(super) fn start(
        store: &Store,
        memory: &Arc<Mutex<Option<Store>>>,
        profile_lock: Option<Arc<ProfileLock>>,
    ) -> Self {
        let writer = store.approval_writer();
        let memory = Arc::downgrade(memory);
        Self::spawn(CAPACITY, profile_lock, move |job| match &writer {
            Ok(Some(writer)) => disk_job(writer, job),
            Ok(None) => {
                super::with_store(memory.upgrade().ok_or(StoreError::Closed)?.as_ref(), |s| {
                    memory_job(s, job)
                })
            }
            Err(_) => Err(StoreError::Closed),
        })
    }

    fn spawn(
        capacity: usize,
        profile_lock: Option<Arc<ProfileLock>>,
        write: impl FnMut(&Job) -> Result<()> + Send + 'static,
    ) -> Self {
        let queue: Arc<Queue> = Default::default();
        let worker = Arc::clone(&queue);
        let (done, finished) = oneshot::channel();
        // La tupla cierra primero la conexión, incluso si el hilo falla.
        // El plazo de cierre del daemon no limita la vida de este cerrojo.
        let mut writer = (write, profile_lock);
        let thread = std::thread::Builder::new()
            .name("approval-stats".into())
            .spawn(move || {
                let mut prefer_loss = true;
                while let Some(job) = next_job(&worker, prefer_loss) {
                    prefer_loss = !prefer_loss;
                    #[cfg(test)]
                    if let Job::Pause(path, entered, resume) = job {
                        let db = path.map(|path| {
                            let db = rusqlite::Connection::open(path).unwrap();
                            db.execute_batch(
                                "BEGIN IMMEDIATE;
                                 INSERT INTO approval_loss_days (day) VALUES ('2000-01-01');",
                            )
                            .unwrap();
                            db
                        });
                        let _ = entered.send(());
                        if resume.recv().is_ok()
                            && let Some(db) = db
                        {
                            db.execute_batch("COMMIT").unwrap();
                        }
                        continue;
                    }
                    if write_with_retry(&worker, &job, &mut writer.0).is_err() {
                        match job {
                            Job::Decision(sample)
                                if write_with_retry(
                                    &worker,
                                    &Job::Day(sample.opening.day.clone()),
                                    &mut writer.0,
                                )
                                .is_ok() => {}
                            Job::Prune(_) => {
                                tracing::debug!("se pospuso la poda de métricas de aprobaciones")
                            }
                            _ => tracing::warn!(
                                "no se pudo guardar una pérdida de medición de aprobaciones"
                            ),
                        }
                    }
                }
                drop(writer);
                let _ = done.send(());
            });
        if thread.is_err() {
            lock(&queue.0).deadline = Some(Instant::now());
            tracing::warn!("no se pudo iniciar el escritor de medición de aprobaciones");
        }
        Self {
            queue,
            finished: Mutex::new(Some(finished)),
            capacity,
        }
    }

    pub(crate) fn record(&self, sample: Sample) {
        self.push(Job::Decision(sample));
    }

    pub(crate) fn lose_day(&self, day: String) {
        self.push(Job::Day(day));
    }

    pub(super) fn lose_request(&self, id: Uuid) {
        self.push(Job::Request(id));
    }

    pub(super) fn prune(&self, before_day: String) {
        let mut pending = lock(&self.queue.0);
        if pending.deadline.is_none() {
            pending.prune_before = Some(before_day);
            self.queue.1.notify_one();
        }
    }

    fn push(&self, job: Job) {
        let mut queue = lock(&self.queue.0);
        if queue.deadline.is_none() {
            let day = match job {
                Job::Day(day) => Some(day),
                Job::Request(id) => {
                    if queue.lost_requests.len() < CAPACITY || queue.lost_requests.contains(&id) {
                        queue.lost_requests.insert(id);
                        self.queue.1.notify_one();
                        return;
                    }
                    None
                }
                job if queue.jobs.len() < self.capacity => {
                    queue.jobs.push_back(job);
                    self.queue.1.notify_one();
                    return;
                }
                Job::Decision(sample) => Some(sample.opening.day),
                Job::Prune(_) => None,
                #[cfg(test)]
                Job::Pause(..) => None,
            };
            if let Some(day) = day
                && (queue.lost_days.len() < CAPACITY || queue.lost_days.contains(&day))
            {
                queue.lost_days.insert(day);
                self.queue.1.notify_one();
                return;
            }
        }
        drop(queue);
        tracing::warn!("no se pudo anotar una pérdida de medición de aprobaciones");
    }

    fn begin_close(&self) {
        lock(&self.queue.0)
            .deadline
            .get_or_insert_with(|| Instant::now() + DRAIN);
        self.queue.1.notify_one();
    }

    pub async fn close(&self) {
        self.begin_close();
        let finished = lock(&self.finished).take();
        if let Some(finished) = finished
            && tokio::time::timeout(DRAIN, finished).await.is_err()
        {
            // `incomplete` es de mejor esfuerzo. Si SQLite sigue ocupado al
            // cerrar, pueden perderse apuntes sin llegar a marcar el día.
            tracing::warn!("agotado el plazo para vaciar la medición de aprobaciones");
        }
    }

    #[cfg(test)]
    pub(crate) async fn hold_writer(&self) -> std::sync::mpsc::Sender<()> {
        self.pause_writer(None).await
    }

    #[cfg(test)]
    pub(crate) async fn hold_sqlite_writer(
        &self,
        path: std::path::PathBuf,
    ) -> std::sync::mpsc::Sender<()> {
        self.pause_writer(Some(path)).await
    }

    #[cfg(test)]
    async fn pause_writer(&self, path: Option<std::path::PathBuf>) -> std::sync::mpsc::Sender<()> {
        let (entered, wait) = oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        self.push(Job::Pause(path, entered, resume));
        wait.await.unwrap();
        release
    }

    #[cfg(test)]
    pub(crate) fn queue_capacity(&self) -> usize {
        self.capacity
    }
}

impl Drop for Measurements {
    fn drop(&mut self) {
        self.begin_close();
    }
}

fn write_with_retry(
    queue: &Queue,
    job: &Job,
    write: &mut impl FnMut(&Job) -> Result<()>,
) -> Result<()> {
    // El trabajo queda pendiente en el escritor (un solo hueco), sin competir
    // por capacidad con los productores ni retener el mutex durante la espera.
    let mut result = write(job);
    while result.as_ref().is_err_and(|e| e.is_sqlite_contention()) {
        let deadline = lock(&queue.0).deadline;
        if deadline.is_some_and(|at| at.saturating_duration_since(Instant::now()) <= RETRY_DELAY) {
            break;
        }
        std::thread::sleep(RETRY_DELAY);
        if lock(&queue.0)
            .deadline
            .is_some_and(|at| Instant::now() >= at)
        {
            break;
        }
        result = write(job);
    }
    result
}

fn next_job(queue: &Queue, prefer_loss: bool) -> Option<Job> {
    let mut pending = lock(&queue.0);
    loop {
        if pending.deadline.is_some_and(|at| Instant::now() >= at) {
            if !pending.jobs.is_empty()
                || !pending.lost_days.is_empty()
                || !pending.lost_requests.is_empty()
            {
                drop(pending);
                tracing::warn!("quedaron anotaciones de aprobaciones sin guardar al apagar");
            }
            return None;
        }
        if !prefer_loss && let Some(job) = pending.jobs.pop_front() {
            return Some(job);
        }
        if let Some(day) = pending.lost_days.pop_first() {
            return Some(Job::Day(day));
        }
        if let Some(id) = pending.lost_requests.pop_first() {
            return Some(Job::Request(id));
        }
        if let Some(job) = pending.jobs.pop_front() {
            return Some(job);
        }
        if pending.deadline.is_none()
            && let Some(day) = pending.prune_before.take()
        {
            return Some(Job::Prune(day));
        }
        if pending.deadline.is_some() {
            return None;
        }
        pending = queue.1.wait(pending).unwrap_or_else(|e| e.into_inner());
    }
}

fn disk_job(writer: &ApprovalWriter, job: &Job) -> Result<()> {
    match job {
        Job::Decision(s) => writer.record(&s.opening, s.allowed, s.resolved_at),
        Job::Day(day) => writer.lose_day(day),
        Job::Request(id) => writer.lose_request(*id),
        Job::Prune(before) => writer.prune(before),
        #[cfg(test)]
        Job::Pause(..) => unreachable!(),
    }
}

fn memory_job(store: &Store, job: &Job) -> Result<()> {
    match job {
        Job::Decision(s) => store.record_unshown_approval(
            &s.opening,
            ApprovalResolver::Rule,
            s.allowed,
            s.resolved_at,
        ),
        Job::Day(day) => store.mark_approval_loss(day),
        Job::Request(id) => store.mark_approval_request_loss(*id),
        Job::Prune(before) => store.prune_approval_stats(before),
        #[cfg(test)]
        Job::Pause(..) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn approval_stats_retries_sample_and_loss_after_wal_contention() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let sample_day = "2026-12-10";
        let loss_day = "2026-12-11";
        let sample = Sample {
            opening: ApprovalOpening {
                id: Uuid::from_u128(1),
                at_ms: 0,
                day: sample_day.into(),
            },
            allowed: true,
            resolved_at: 1,
        };

        for job in [Job::Decision(sample), Job::Day(loss_day.into())] {
            let writer = store.approval_writer().unwrap().unwrap();
            let blocker =
                rusqlite::Connection::open(dir.path().join(omabot_store::DB_FILE)).unwrap();
            blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
            let (started, first_attempt) = oneshot::channel();
            let mut started = Some(started);
            let (completed, outcome) = oneshot::channel();
            let mut completed = Some(completed);
            let measurements = Measurements::spawn(CAPACITY, None, move |job| {
                if let Some(started) = started.take() {
                    let _ = started.send(());
                }
                let result = disk_job(&writer, job);
                if let Some(completed) = completed.take() {
                    let _ = completed.send(result.is_ok());
                }
                result
            });

            measurements.push(job);
            first_attempt.await.unwrap();
            let mut outcome = outcome;
            assert!(
                tokio::time::timeout(Duration::from_millis(100), &mut outcome)
                    .await
                    .is_err()
            );
            blocker.execute_batch("COMMIT").unwrap();
            assert!(
                tokio::time::timeout(Duration::from_secs(2), outcome)
                    .await
                    .unwrap()
                    .unwrap()
            );
            measurements.close().await;
        }

        let counts = store.approval_counts(sample_day, loss_day).unwrap();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].day, sample_day);
        assert_eq!(counts[0].count, 1);
        assert_eq!(
            store.approval_loss_days(sample_day, loss_day).unwrap(),
            vec![loss_day]
        );
    }

    #[test]
    fn approval_stats_retries_past_the_previous_limit() {
        let queue: Queue = Default::default();
        let mut attempts = 0;
        write_with_retry(&queue, &Job::Day("2026-12-11".into()), &mut |_| {
            attempts += 1;
            if attempts <= 10 {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    None,
                )
                .into());
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(attempts, 11);
    }
}
