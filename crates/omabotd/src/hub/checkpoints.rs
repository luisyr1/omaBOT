//! Coordinación de puntos de control con turnos, terminal y aviso de poco disco (#223).
use std::{
    path::PathBuf,
    sync::{Arc, TryLockError},
    time::{Duration, Instant},
};

use omabot_proto::{BotId, ErrorCode, Reply, TaskId, TimelineItem};
use uuid::Uuid;

use super::{Failure, Hub, bad, lock, not_found};
use crate::checkpoints;

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(f).await.map_err(|_| {
        (
            ErrorCode::Internal,
            "falló la operación de puntos de control".into(),
        )
    })?
}

impl Hub {
    pub(super) async fn checkpoint_before_turn(
        self: &Arc<Self>,
        task_id: TaskId,
        bot: BotId,
        path: PathBuf,
    ) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if !self.folder_is_quiet(&path).await {
            return Err(format!("No se inició el turno: {}.", super::UNRESTORED));
        }
        let hub = self.clone();
        let started = Instant::now();
        let result = blocking(move || {
            let mut policy = hub.config.checkpoint;
            let guard = loop {
                match hub.checkpoint_io.try_lock() {
                    Ok(guard) => break Some(guard),
                    Err(TryLockError::Poisoned(err)) => break Some(err.into_inner()),
                    Err(TryLockError::WouldBlock) => {
                        let remaining = policy.timeout.saturating_sub(started.elapsed());
                        if remaining.is_zero() {
                            break None;
                        }
                        std::thread::sleep(remaining.min(Duration::from_millis(4)));
                    }
                }
            };
            let task = hub
                .dbx(|s| s.get_task(task_id))?
                .filter(|t| !t.state.is_terminal() && t.assigned_bot_id == Some(bot))
                .ok_or_else(|| bad("la tarea ya no está disponible para el bot"))?;
            if !task
                .worktree_path
                .as_deref()
                .is_some_and(|p| std::path::Path::new(p) == path)
            {
                return Err(bad("el worktree de la tarea cambió"));
            }
            if hub.unrestored(&path) {
                return Err(bad(super::UNRESTORED));
            }
            if guard.is_none() {
                let reason = checkpoints::TIME_LIMIT.to_owned();
                return if policy.required {
                    Err(bad(reason))
                } else {
                    Ok(Some(reason))
                };
            }
            policy.timeout = policy.timeout.saturating_sub(started.elapsed());
            checkpoints::create(
                &hub.worktrees_root(),
                task_id,
                &path,
                Uuid::now_v7(),
                policy,
            )
            .map_err(bad)
        })
        .await;
        let warning = result.map_err(|(_, e)| {
            format!("No se inició el turno porque no se pudo guardar su punto de control: {e}")
        })?;
        #[cfg(target_os = "linux")]
        if warning.is_none() {
            self.note_checkpoint(bot);
        }
        if let Some(reason) = warning {
            self.record(
                Some(bot),
                Some(task_id),
                self.turn_of(bot).0,
                TimelineItem::Note {
                    text: format!("El turno arranca sin punto de control: {reason}."),
                },
            );
        }
        Ok(())
    }

    pub(super) async fn checkpoints(&self, task_id: TaskId) -> Result<Reply, Failure> {
        let hub = self.arc()?;
        blocking(move || {
            let _guard = lock(&hub.checkpoint_io);
            let task = hub
                .dbx(|s| s.get_task(task_id))?
                .ok_or_else(|| not_found("no existe la tarea"))?;
            let checkpoints = if task.state.is_terminal() {
                Vec::new()
            } else {
                checkpoints::list(&hub.worktrees_root(), task_id).map_err(bad)?
            };
            Ok(Reply::Checkpoints { checkpoints })
        })
        .await
    }

    pub(super) async fn checkpoint_action(
        &self,
        task_id: TaskId,
        id: Uuid,
        token: Option<String>,
    ) -> Result<Reply, Failure> {
        let hub = self.arc()?;
        blocking(move || {
            let _guard = lock(&hub.checkpoint_io);
            let task = hub
                .dbx(|s| s.get_task(task_id))?
                .filter(|t| !t.state.is_terminal())
                .ok_or_else(|| not_found("la tarea no existe o ya está cerrada"))?;
            let bot = task.assigned_bot_id;
            let turn_lock = bot.map(|bot| lock(&hub.bot_turns).entry(bot).or_default().clone());
            let _turn = turn_lock
                .as_ref()
                .map(|l| l.try_lock())
                .transpose()
                .map_err(|_| {
                    (
                        ErrorCode::Conflict,
                        "el bot tiene un turno en marcha".into(),
                    )
                })?;
            if bot.is_some_and(|bot| hub.in_terminal(bot)) {
                return Err((
                    ErrorCode::Conflict,
                    "devuelve primero la sesión del bot".into(),
                ));
            }
            let root = hub.worktrees_root();
            let path = task
                .worktree_path
                .as_deref()
                .ok_or_else(|| bad("la tarea no tiene worktree"))?;
            let path =
                checkpoints::worktree(&root, task_id, std::path::Path::new(path)).map_err(bad)?;
            if hub.unrestored(&path) {
                return Err((ErrorCode::Conflict, super::UNRESTORED.into()));
            }
            if lock(&hub.turn_files)
                .values()
                .any(|slot| slot.cwd.as_ref().is_some_and(|cwd| cwd == &path))
            {
                return Err((
                    ErrorCode::Conflict,
                    "hay un turno que usa ese worktree".into(),
                ));
            }
            if crate::procs::scan(&hub.process_instance())
                .iter()
                .any(|p| p.cwd.as_ref().is_some_and(|cwd| cwd.starts_with(&path)))
            {
                return Err((
                    ErrorCode::Conflict,
                    "hay un proceso de omaBOT en ese worktree".into(),
                ));
            }
            if let Some(token) = token {
                checkpoints::restore(&root, task_id, &path, id, &token).map_err(bad)?;
                Ok(Reply::CheckpointRestored { checkpoint_id: id })
            } else {
                let (token, diff, truncated) =
                    checkpoints::preview(&root, task_id, &path, id).map_err(bad)?;
                Ok(Reply::CheckpointPreview {
                    token,
                    diff: hub.redact(&diff),
                    truncated,
                })
            }
        })
        .await
    }

    pub(super) fn purge_task_checkpoints(&self, task: TaskId) {
        let root = self.worktrees_root();
        let gate = self.checkpoint_io.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || {
                let _guard = lock(&gate);
                if checkpoints::purge(&root, task).is_err() {
                    tracing::warn!(task = %task, "no se pudieron borrar los puntos de la tarea cerrada");
                }
            });
        }
    }

    pub(super) async fn maintain_checkpoints(&self, low: bool) -> bool {
        let Ok(hub) = self.arc() else { return false };
        blocking(move || {
            let _guard = lock(&hub.checkpoint_io);
            let active = hub
                .tasks_in(|state| !state.is_terminal())?
                .into_iter()
                .map(|t| t.id)
                .collect();
            checkpoints::maintain(&hub.worktrees_root(), &active, low).map_err(bad)
        })
        .await
        .unwrap_or(false)
    }
}
