//! Bucle del bot programador (#50): controles al final de cada turno, reintentos acotados y
//! paso del PR de borrador a listo.
//!
//! Cuando termina bien un turno de un bot con `dev` cuya tarea activa (`in_progress`,
//! `pr_open` o `changes_requested`) tiene worktree con `scripts/check.sh`, el daemon pasa los
//! controles en ese worktree:
//!
//! - **En verde**: el contador de fallos vuelve a cero y, si la tarea tiene PR, pasa a listo
//!   para revisión (`Forge::mark_pull_request_ready`; en Gitea, sin el prefijo `WIP:`) y se
//!   avisa al Coordinador para que encargue la revisión a un bot revisor (una vez por
//!   cabecera, ver [`super::review`]).
//! - **En rojo**: cuenta un fallo. Mientras queden intentos (`OMABOT_DEV_CHECK_ATTEMPTS`, 3 por
//!   defecto), el bot recibe un aviso de sistema con el final de la salida y un turno para
//!   corregirlo (siempre, diga lo que diga `OMABOT_NOTICE_TURNS`). Al llegar al límite, la
//!   tarea pasa a `failed`, se avisa al Coordinador (el bot principal) con la salida y al bot
//!   sin turno. El worktree se conserva.
//!
//! Para evitar repetir controles verdes sobre lo mismo se guarda la huella del contenido del
//! worktree ([`devgit::content_fingerprint`]): si no ha cambiado desde la última ronda, se
//! reutiliza el resultado verde. Los resultados rojos se vuelven a ejecutar para comprobar si
//! el fallo persiste antes de sumar otro intento. `task_check` apunta aquí su resultado, pero
//! sus fallos no cuentan: son el bot iterando dentro de su turno.
//!
//! El estado vive en memoria: al reiniciar el daemon, el contador empieza de cero.

use std::collections::HashMap;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use omabot_forge::{Forge, PullRequest, RepoRef, ResourceState};
use omabot_proto::{Bot, BotId, CAP_DEV, Task, TaskId, TaskState};

use super::notices::Notice;
use super::prsync::forge_call;
use super::{Hub, TurnId};
use crate::devgit;
use crate::tools::dev::{self as devtools, CHECK_SCRIPT};

/// Lo que se cita de la salida de los controles en los avisos.
const NOTICE_OUTPUT: usize = 3000;

/// Última ronda de controles de una tarea.
#[derive(Debug, Clone)]
struct Record {
    fingerprint: String,
    ok: bool,
    rust_deferred: bool,
    output: String,
    /// Rondas en rojo seguidas al final de un turno.
    failures: u32,
    /// El PR ya se ha pasado a listo con este resultado.
    ready: bool,
}

#[derive(Default)]
pub(crate) struct DevLoop {
    records: Mutex<HashMap<TaskId, Record>>,
    /// Una ronda a la vez por tarea: la de un turno espera a que acabe la del anterior.
    rounds: Mutex<HashMap<TaskId, Arc<tokio::sync::Mutex<()>>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl DevLoop {
    pub(super) fn round_lock(&self, id: TaskId) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.rounds).entry(id).or_default().clone()
    }

    fn record(&self, id: TaskId) -> Option<Record> {
        lock(&self.records).get(&id).cloned()
    }

    fn set(&self, id: TaskId, record: Record) {
        lock(&self.records).insert(id, record);
    }

    pub(super) fn reset(&self, id: TaskId) {
        lock(&self.records).remove(&id);
    }

    fn forget(&self, id: TaskId) {
        self.reset(id);
        lock(&self.rounds).remove(&id);
    }

    #[cfg(test)]
    fn failures(&self, id: TaskId) -> u32 {
        self.record(id).map(|r| r.failures).unwrap_or(0)
    }
}

/// Qué ha pasado tras un turno (para los tests y el log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AfterTurn {
    /// Nada nuevo que comprobar.
    Unchanged,
    /// En verde; `readied`: el PR que se ha pasado a listo.
    Passed {
        readied: Option<u64>,
        rust_deferred: bool,
    },
    /// En rojo: el bot tiene otro turno (`attempt` de `max`).
    Retry { attempt: u32, max: u32 },
    /// El control agotó su plazo; no se atribuye como éxito ni como fallo.
    NotChecked,
    /// En rojo por `max`.ª vez: la tarea pasa a `failed`.
    Failed { attempts: u32 },
}

impl Hub {
    /// ¿Pasa el daemon los controles al final de los turnos (`OMABOT_DEV_CHECK_ATTEMPTS` > 0)?
    pub(crate) fn dev_checks_enabled(&self) -> bool {
        self.config.dev_check_attempts > 0
    }

    /// `task_check` apunta su resultado sobre el contenido `fingerprint`. En verde, el contador
    /// de fallos vuelve a cero; en rojo no suma (el bot está iterando dentro de su turno).
    pub(crate) fn note_check(
        &self,
        task: TaskId,
        fingerprint: String,
        confined: bool,
        ok: bool,
        rust_deferred: bool,
        output: &str,
    ) {
        let fingerprint = devtools::sealed(&fingerprint, confined);
        let prev = self.dev_loop.record(task);
        let failures = if ok {
            0
        } else {
            prev.as_ref().map(|r| r.failures).unwrap_or(0)
        };
        let ready = ok
            && prev
                .as_ref()
                .is_some_and(|r| r.ok && r.ready && r.fingerprint == fingerprint);
        self.dev_loop.set(
            task,
            Record {
                fingerprint,
                ok,
                rust_deferred: ok && rust_deferred,
                output: output.to_owned(),
                failures,
                ready,
            },
        );
    }

    /// ¿Han pasado los controles sobre este mismo contenido?
    pub(crate) fn checks_green(&self, task: TaskId, fingerprint: &str) -> bool {
        let Ok(alone) = self.worked_alone(task) else {
            return false;
        };
        let fingerprint = devtools::sealed(fingerprint, alone);
        self.dev_loop
            .record(task)
            .is_some_and(|r| r.ok && r.fingerprint == fingerprint)
    }

    pub(super) async fn dev_task_pr(
        &self,
        task: &Task,
    ) -> Result<(Box<dyn Forge>, RepoRef, u64), String> {
        let number = task.pr_number.ok_or("la tarea no tiene PR")?;
        let (forge, plugin) = self.forge_for_task(task).await?;
        let repo: RepoRef = task
            .repo
            .clone()
            .or_else(|| plugin.config.default_repo.clone())
            .ok_or("la tarea no tiene repositorio")?
            .parse()
            .map_err(|_| "repositorio de la tarea inválido".to_owned())?;
        Ok((forge, repo, number))
    }

    /// Pasa a listo para revisión el PR de la tarea (si es borrador; si no, no cambia nada).
    pub(crate) async fn mark_task_pr_ready(
        self: &Arc<Self>,
        task: &Task,
    ) -> Result<PullRequest, String> {
        if self.checks_in_ci_for(task) {
            return Err("solo la CI de la cabecera puede pasar el PR a listo".into());
        }
        let (forge, repo, number) = self.dev_task_pr(task).await?;
        let still_open = || {
            self.db(|s| s.get_task(task.id))
                .map_err(|e| e.to_string())
                .map(|task_now| {
                    task_now.is_some_and(|t| {
                        t.pr_number == Some(number)
                            && t.head_sha == task.head_sha
                            && t.assigned_bot_id == task.assigned_bot_id
                            && super::feedback::feedback_state(t.state)
                    })
                })
        };
        if !still_open()? {
            return Err("la tarea ya no admite cambios".into());
        }
        let current = forge_call("leer el PR", forge.get_pull_request(&repo, number)).await?;
        if current.merged || current.state != ResourceState::Open {
            return Err("el PR se cerró".into());
        }
        // Un PR ya listo solo necesita el aviso de revisión de la cabecera observada.
        // Puede haberse vinculado sin SHA ni rama remota local.
        let pending = self.needs_full_check(task);
        if !current.draft && !pending {
            return Ok(current);
        }
        let path = self
            .valid_task_worktree(task)
            .ok_or("sin directorio de tarea")?;
        let branch = task.branch.clone().ok_or("sin rama de tarea")?;
        let (head, fingerprint) = tokio::task::spawn_blocking(move || {
            (
                devgit::pushed_head(&path, &branch),
                devgit::content_fingerprint(&path),
            )
        })
        .await
        .map_err(|e| e.to_string())?;
        let green = self.checks_green(task.id, &fingerprint?);
        if green
            && head.is_err()
            && still_open()?
            && let Some(id) = task.assigned_bot_id
            && let Ok(Some(bot)) = self.db(|s| s.get_bot(id))
        {
            let key = format!("verde-sin-publicar:{}", current.head_sha);
            if matches!(
                self.db(|s| s.note_pr_feedback(task.id, &key, "sin_publicar")),
                Ok(true)
            ) {
                let _ = self.post_notice(&bot, format!(
                    "PR #{number}: los controles locales pasaron, pero no se pudo confirmar la publicación. Revisa si hay cambios sin confirmar o commits sin empujar antes de usar task_commit_push."
                ), false);
            }
        }
        if !green || task.head_sha.as_ref() != Some(&head?) {
            return Err("faltan controles completos sobre la cabecera publicada".into());
        }
        let current = forge_call("leer el PR", forge.get_pull_request(&repo, number)).await?;
        if current.merged
            || current.state != ResourceState::Open
            || task.head_sha.as_ref() != Some(&current.head_sha)
        {
            return Err("el PR se cerró o cambió de cabecera".into());
        }
        if !still_open()? {
            return Err("la tarea ya no admite cambios".into());
        }
        let complete = || {
            if pending {
                self.record_pr_check_where(task, number, Some(false))
                    .map_err(|(_, e)| e)?;
            }
            Ok::<_, String>(())
        };
        if !current.draft {
            complete()?;
            return Ok(current);
        }
        if self
            .db(|s| s.get_setting(&format!("manual-draft:{}:{number}", task.id)))
            .map_err(|e| e.to_string())?
            .is_some()
        {
            complete()?;
            return Err("borrador manual".into());
        }
        let pr = self
            .receipt_action(
                super::receipts::ReceiptDraft::new("pr", "iniciada")
                    .operation("marcar_listo")
                    .task(Some(task.id))
                    .pr(number),
                forge_call(
                    "pasar el PR a listo",
                    forge.mark_pull_request_ready(&repo, number),
                ),
            )
            .await?;
        if pr.draft {
            return Err("el PR sigue en borrador".into());
        }
        complete()?;
        if let Some(mut r) = self.dev_loop.record(task.id)
            && r.ok
        {
            r.ready = true;
            self.dev_loop.set(task.id, r);
        }
        tracing::info!(task = %task.id, pr = number, draft = pr.draft, "PR listo para revisión");
        Ok(pr)
    }

    async fn read_task_pr(&self, task: &Task) -> Result<PullRequest, String> {
        let (forge, repo, number) = self.dev_task_pr(task).await?;
        forge_call("leer el PR", forge.get_pull_request(&repo, number)).await
    }

    /// Al terminar bien un turno de `bot`: si es programador con tarea y controles, los pasa
    /// aparte (pueden tardar) y actúa según el resultado.
    pub(crate) fn after_dev_turn(
        self: &Arc<Self>,
        bot: &Bot,
        turn: TurnId,
        turn_slot: tokio::sync::OwnedMutexGuard<()>,
    ) {
        let hub = self.clone();
        let bot_id = bot.id;
        let awake = self
            .awake
            .hold_for(crate::awake::Work::Check, Some(bot_id), None);
        let hold = self.hold_ci(turn);
        let work = self.update.track();
        tokio::spawn(async move {
            let _work = work;
            let _awake = awake;
            // No empieza otro turno del bot mientras espera o comprueba su worktree.
            let _turn_slot = turn_slot;
            let parent = hold.as_ref().map(|_| turn);
            if let Some(outcome) = hub
                .check_after_turn_from(bot_id, parent, hub.bound_turn_task(turn).flatten())
                .await
            {
                if matches!(outcome, AfterTurn::Failed { .. }) && parent.is_some() {
                    hub.record_ci_checks_failed(turn);
                }
                tracing::info!(bot = %bot_id, ?outcome, "controles tras el turno");
            }
        });
    }

    /// Una ronda de controles tras el turno de `bot_id`. `None` si no toca.
    #[cfg(test)]
    pub(super) async fn check_after_turn(self: &Arc<Self>, bot_id: BotId) -> Option<AfterTurn> {
        let task = self.active_task_with_worktree(bot_id)?.id;
        self.check_after_turn_from(bot_id, None, Some(task)).await
    }

    pub(super) async fn check_after_turn_from(
        self: &Arc<Self>,
        bot_id: BotId,
        parent: Option<TurnId>,
        task_id: Option<TaskId>,
    ) -> Option<AfterTurn> {
        let max = self.config.dev_check_attempts;
        if max == 0 {
            return None;
        }
        let bot = self.db(|s| s.get_bot(bot_id)).ok().flatten()?;
        if !bot.capabilities.iter().any(|c| c == CAP_DEV) {
            return None;
        }
        let task = self.assigned_open_task(bot_id, task_id?)?;
        let eligible = |t: &Task| {
            matches!(
                t.state,
                TaskState::InProgress | TaskState::PrOpen | TaskState::ChangesRequested
            ) || (super::feedback::feedback_state(t.state) && self.needs_full_check(t))
        };
        if !eligible(&task) {
            return None;
        }
        let path = self.valid_task_worktree(&task)?;
        if !devtools::has_checks(&path) {
            return None;
        }
        // Una ronda a la vez por tarea; tras esperar, la tarea puede haber cambiado.
        let round = self.dev_loop.round_lock(task.id);
        let _round = round.lock().await;
        let task = self.assigned_open_task(bot_id, task.id).filter(|t| {
            self.valid_task_worktree(t).as_deref() == Some(path.as_path()) && eligible(t)
        })?;

        let wt = path.clone();
        let fingerprint =
            match tokio::task::spawn_blocking(move || devgit::content_fingerprint(&wt)).await {
                Ok(Ok(f)) => f,
                Ok(Err(e)) => {
                    tracing::warn!(task = %task.id, "sin huella del worktree: {e}");
                    return None;
                }
                Err(e) => {
                    tracing::warn!(task = %task.id, "sin huella del worktree: {e}");
                    return None;
                }
            };
        let mode = devtools::task_check_mode(self, &bot, &task, &path).await;
        let ci = mode.light();
        if mode == devtools::PrCiMode::Unverified && self.checks_green(task.id, &fingerprint) {
            return Some(AfterTurn::Unchanged);
        }
        let fingerprint = devtools::check_fingerprint(fingerprint, ci);
        let alone = self.worked_alone(task.id).ok()?;
        let wanted = devtools::sealed(&fingerprint, alone);
        let prev = self.dev_loop.record(task.id);
        // Los rojos se vuelven a ejecutar aunque el contenido no haya cambiado: una
        // falla transitoria no debe sumar otro intento por reutilizar el resultado anterior.
        let same = prev.as_ref().filter(|r| r.fingerprint == wanted && r.ok);
        let (ok, output, rust_deferred, confined) = match same {
            Some(r)
                if r.ok
                    && ((r.ready && !self.needs_full_check(&task))
                        || task.pr_number.is_none()
                        || ci) =>
            {
                // task_check puede haber dejado el PR listo antes del push. La huella
                // no cambia al confirmar el mismo contenido, pero la cabecera del PR sí.
                if task.pr_number.is_some() {
                    match self.read_task_pr(&task).await {
                        Ok(pr) if !pr.draft && !pr.merged && pr.state == ResourceState::Open => {
                            self.notify_review_ready(&task, &pr, parent);
                        }
                        Ok(_) => {}
                        Err(e) => tracing::warn!(task = %task.id, "no se pudo leer el PR: {e}"),
                    }
                }
                return Some(AfterTurn::Unchanged);
            }
            Some(r) => (r.ok, r.output.clone(), r.rust_deferred, alone),
            None => {
                if let Some(reason) = mode.notice() {
                    let key = format!("ci-previa:{mode:?}");
                    if matches!(
                        self.db(|s| s.note_pr_feedback(task.id, &key, "ci_previa")),
                        Ok(true)
                    ) {
                        let _ = self.post_notice(&bot, reason.to_owned(), false);
                    }
                }
                match self.run_task_checks(&task, &path, None, ci).await? {
                    Ok(run) => (run.ok, run.output, run.rust_deferred, run.confined),
                    Err(e) if e.starts_with("no comprobado:") => {
                        let detail = e.trim_start_matches("no comprobado:").trim();
                        let text = format!(
                            "Los controles de tu tarea «{}» ({}) quedaron sin comprobar: {detail}. \
                             No se registra como verde ni rojo y no consume un intento. La CI \
                             sigue siendo necesaria para validar el PR.",
                            task.title, task.id
                        );
                        if let Err(notice_error) = self.post_task_notice_after(
                            &bot,
                            text,
                            false,
                            omabot_proto::TurnOrigin::System,
                            parent,
                            Some(Some(task.id)),
                        ) {
                            tracing::warn!(task = %task.id, "no se pudo avisar del control no comprobado: {notice_error}");
                        }
                        return Some(AfterTurn::NotChecked);
                    }
                    Err(e) => (false, e, false, alone),
                }
            }
        };

        let fingerprint = devtools::sealed(&fingerprint, confined);
        if !self.check_still_current(&task, &path) {
            return None;
        }
        if ok {
            self.dev_loop.set(
                task.id,
                Record {
                    fingerprint,
                    ok: true,
                    rust_deferred,
                    output,
                    failures: 0,
                    ready: false,
                },
            );
            let readied = if task.pr_number.is_some() && !ci {
                match self.mark_task_pr_ready(&task).await {
                    Ok(pr) => {
                        // El Coordinador encarga la revisión a un revisor (#51).
                        if !pr.draft {
                            self.notify_review_ready(&task, &pr, parent);
                        }
                        Some(pr.number)
                    }
                    Err(e) => {
                        tracing::warn!(task = %task.id, "no se pudo pasar el PR a listo: {e}");
                        None
                    }
                }
            } else {
                None
            };
            if rust_deferred && parent.is_some() {
                let text = "Controles ligeros en verde; Rust lo comprueba la CI. La CI completa sigue siendo necesaria para validar el PR.";
                if let Err(notice_error) = self.post_task_notice_after(
                    &bot,
                    text.to_owned(),
                    false,
                    omabot_proto::TurnOrigin::System,
                    parent,
                    Some(Some(task.id)),
                ) {
                    tracing::warn!(task = %task.id, "no se pudo avisar que Rust queda para la CI: {notice_error}");
                }
            }
            return Some(AfterTurn::Passed {
                readied,
                rust_deferred,
            });
        }

        // La misma puerta protege el alta en la cola y la decisión de fallo: un mensaje no
        // puede colarse entre esta consulta y el registro o cierre del intento.
        let queue_gate = self.task_message_gate();
        if self.has_pending_message(bot_id, task.id) {
            return None;
        }
        let failures = prev.map(|r| r.failures).unwrap_or(0) + 1;
        let output = self.redact(&devgit::tail(output.trim(), NOTICE_OUTPUT));
        if failures >= max {
            self.dev_loop.forget(task.id);
            let failed = match self.update_task(task.id, |t| t.state = TaskState::Failed) {
                // La issue vuelve a estar libre: fuera `en-curso`.
                Ok(failed) => failed,
                Err((_, e)) => {
                    tracing::warn!(task = %task.id, "no se pudo marcar la tarea como fallida: {e}");
                    return None;
                }
            };
            drop(queue_gate);
            self.release_issue_label(&failed);
            self.notify_failed(&bot, &task, failures, &output, parent);
            return Some(AfterTurn::Failed { attempts: failures });
        }
        self.dev_loop.set(
            task.id,
            Record {
                fingerprint,
                ok: false,
                rust_deferred: false,
                output: output.clone(),
                failures,
                ready: false,
            },
        );
        drop(queue_gate);
        let next = if task.pr_number.is_some() {
            "task_commit_push (el PR se actualiza solo)"
        } else {
            "task_commit_push y pr_create"
        };
        let text = format!(
            "Los controles ({CHECK_SCRIPT}) de tu tarea «{}» ({}) fallan al terminar tu turno \
             (intento {failures} de {max}). Corrígelo en el worktree, comprueba con task_check \
             y, cuando estén en verde, {next}. Si a la {max}.ª ronda siguen en rojo, la tarea \
             pasa a failed.\n\nFinal de la salida:\n```\n{output}\n```",
            task.title, task.id
        );
        if let Err(e) = self.post_task_notice_after(
            &bot,
            text,
            true,
            omabot_proto::TurnOrigin::System,
            parent,
            Some(Some(task.id)),
        ) {
            tracing::warn!(bot = %bot.id, "no se pudo pedir el reintento: {e}");
        }
        Some(AfterTurn::Retry {
            attempt: failures,
            max,
        })
    }

    /// La tarea ha fallado: aviso al Coordinador (con la salida) y al bot (sin turno).
    fn notify_failed(
        self: &Arc<Self>,
        bot: &Bot,
        task: &Task,
        attempts: u32,
        output: &str,
        parent: Option<TurnId>,
    ) {
        let front = self.db(|s| s.front_bot()).ok().flatten();
        if let Some(front) = front.filter(|f| f.id != bot.id) {
            let action = if task.pr_number.is_some() {
                format!(
                    "Si conviene seguir con el mismo PR, propón retomar con \
                    suggestion_propose (kind=resume_task, task_id={}). Solo actúa la persona.",
                    task.id
                )
            } else {
                "Decide si se reintenta (task_update a pending y task_start), se reasigna o se deja.".into()
            };
            let text = format!(
                "Los controles ({CHECK_SCRIPT}) de la tarea «{}» ({}) de {} han fallado \
                 {attempts} veces seguidas: la tarea pasa a failed y su worktree se conserva. \
                 {action}\n\nFinal de la salida:\n```\n{output}\n```",
                task.title, task.id, bot.name
            );
            let notice = Notice::new(text)
                .parent(parent)
                .about(task.id)
                .scope(self.notice_scope(front.id, task.id));
            if let Err(e) = self.post(&front, notice) {
                tracing::warn!(bot = %front.id, "no se pudo avisar al Coordinador: {e}");
            }
        }
        let text = format!(
            "Tu tarea «{}» ({}) pasa a failed tras {attempts} rondas de controles en rojo. No \
             sigas con ella: el Coordinador decide.",
            task.title, task.id
        );
        let scope = self.notice_scope(bot.id, task.id);
        let origin = omabot_proto::TurnOrigin::System;
        if let Err(e) = self.post_task_notice(bot, text, false, origin, None, scope) {
            tracing::warn!(bot = %bot.id, "no se pudo avisar al bot: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::tests::Repo;
    use omabot_proto::{Author, Delivery, Reply, Request, SendMode};

    async fn wait_check_event(
        events: &mut tokio::sync::broadcast::Receiver<super::super::check_queue::CheckEvent>,
        expected: super::super::check_queue::CheckEvent,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if events.recv().await.unwrap() == expected {
                    break;
                }
            }
        })
        .await
        .expect("la cola debe emitir la señal de sincronización del test");
    }

    #[tokio::test]
    async fn reactivating_a_failed_task_resets_both_round_counters() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (_, task, _) = dev_task(&hub, &repo);
        let previous = hub
            .update_task(task.id, |t| {
                t.pr_number = Some(42);
                t.state = TaskState::Failed;
            })
            .unwrap();
        hub.dev_loop.set(
            task.id,
            Record {
                fingerprint: "huella".into(),
                ok: false,
                rust_deferred: false,
                output: "rojo".into(),
                failures: 2,
                ready: false,
            },
        );
        hub.db(|s| {
            s.note_pr_feedback(task.id, "ci:anterior", "ci")?;
            s.note_pr_feedback(task.id, "ci:actual", "ci")?;
            s.note_pr_feedback(task.id, "review:1", "review")
        })
        .unwrap();
        let resumed = hub
            .reactivate_failed_task(&previous, "actual".into())
            .unwrap();
        assert_eq!(resumed.state, TaskState::PrOpen);
        assert!(hub.dev_loop.record(task.id).is_none());
        hub.db(|s| {
            assert_eq!(s.count_pr_feedback(task.id, "ci")?, 0);
            assert!(!s.has_pr_feedback(task.id, "ci:anterior")?);
            assert!(s.has_pr_feedback(task.id, "ci:actual")?);
            assert!(s.has_pr_feedback(task.id, "review:1")?);
            Ok(())
        })
        .unwrap();
    }

    /// Bot `dev` con un worktree gestionado. Sus controles pasan si existe arreglado.txt.
    fn dev_task(hub: &Arc<Hub>, repo: &Repo) -> (Bot, Task, PathBuf) {
        let bot = hub.test_bot("Pixel", &[CAP_DEV]);
        let task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Saludo".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: Some(50),
                assigned_bot_id: Some(bot.id),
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
        let wt = crate::worktrees::create(
            &hub.worktrees_root(),
            repo.path(),
            task.id,
            &task.title,
            None,
        )
        .unwrap();
        std::fs::create_dir_all(wt.path.join("scripts")).unwrap();
        std::fs::write(
            wt.path.join(CHECK_SCRIPT),
            "echo compilando\nif [ -f arreglado.txt ]; then echo ok; else echo 'error: falta arreglado.txt' >&2; exit 3; fi\n",
        )
        .unwrap();
        let task = hub
            .update_task(task.id, |t| {
                t.state = TaskState::InProgress;
                t.worktree_path = Some(wt.path.to_string_lossy().into_owned());
                t.branch = Some(wt.branch);
            })
            .unwrap();
        (bot, task, wt.path)
    }

    /// Tras trabajar sin preguntar (#1765), los controles ya no corren sin encerrar: ni si no se
    /// sabe de qué repositorio es la carpeta ni si el lanzador no hace su trabajo, como aquí, que
    /// es el programa de pruebas. El encierro de verdad se prueba en `tests/confined_run.rs`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn checks_never_run_unconfined_after_working_alone() {
        let hub = Hub::for_tests_with(|cfg| cfg.checks.parallel = 1);
        let repo = Repo::new();
        let (_, task, path) = dev_task(&hub, &repo);
        std::fs::write(path.join(CHECK_SCRIPT), "touch ejecutado\n").unwrap();
        let check = || async {
            let limit = std::time::Duration::from_secs(60);
            hub.run_task_checks_with_timeout(&task, &path, None, true, limit)
                .await
                .expect("el control debía decidirse")
        };
        assert!(check().await.unwrap().ok);
        std::fs::remove_file(path.join("ejecutado")).unwrap();

        hub.mark_worked_alone(task.id).unwrap();
        let why = check().await.err().unwrap();
        assert!(why.contains("de qué repositorio"), "{why}");
        let origin = repo.path().to_string_lossy();
        hub.db(|s| s.put_setting(&Hub::task_checkout_key(task.id), &origin))
            .unwrap();
        let why = check().await.err().unwrap();
        assert!(why.starts_with("no comprobado"), "{why}");
        assert!(!path.join("ejecutado").exists());
        let tickets = crate::confine::tickets::root(&hub.config.data_dir);
        assert_eq!(std::fs::read_dir(tickets).unwrap().count(), 0);
        // Las demás tareas, como siempre.
        assert!(!hub.worked_alone(uuid::Uuid::now_v7()).unwrap());
    }

    /// Un verde de antes de trabajar sin preguntar no vale después, con el mismo contenido: ni en
    /// la caché, ni en `task_check`, ni al acabar el turno.
    #[tokio::test]
    async fn an_unconfined_green_is_not_reused_after_working_alone() {
        let hub = Hub::for_tests_with(|cfg| cfg.checks.parallel = 1);
        let repo = Repo::new();
        let (bot, task, wt) = dev_task(&hub, &repo);
        std::fs::write(
            wt.join(CHECK_SCRIPT),
            "echo x >> \"$(git rev-parse --git-dir)/veces\"\n",
        )
        .unwrap();
        let times = || {
            let git = std::fs::read_to_string(wt.join(".git")).unwrap();
            let dir = git.trim().strip_prefix("gitdir: ").unwrap().to_owned();
            std::fs::read_to_string(std::path::Path::new(&dir).join("veces"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let fp = devgit::content_fingerprint(&wt).unwrap();
        let cached = || async {
            hub.run_task_checks_deduplicated(&task, &wt, None, false, Some(fp.clone()))
                .await
                .unwrap()
        };
        assert!(cached().await.unwrap().ok);
        assert!(cached().await.unwrap().ok);
        assert_eq!(times(), 1, "la caché debía servir");
        assert!(matches!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Passed { .. })
        ));
        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Unchanged)
        );
        assert!(hub.checks_green(task.id, &fp));
        let before = times();

        // Sin repositorio apuntado no se puede encerrar: ninguna vía da nada por bueno.
        hub.mark_worked_alone(task.id).unwrap();
        assert!(!hub.checks_green(task.id, &fp));
        assert!(cached().await.is_err());
        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::NotChecked)
        );
        let reply = hub
            .tools
            .call_as(&hub, &bot, "task_check", serde_json::json!({}))
            .await;
        assert!(format!("{reply:?}").contains("no comprobado"), "{reply:?}");
        assert_eq!(times(), before);
        assert_eq!(devgit::content_fingerprint(&wt).unwrap(), fp);
    }

    /// La tarea se marca con un control sin encerrar en marcha, que luego acaba bien: ninguna vía
    /// entrega ese verde ni lo guarda.
    #[tokio::test]
    async fn a_green_that_ends_after_working_alone_is_not_delivered() {
        for way in ["cola", "task_check", "turno"] {
            let hub = Hub::for_tests_with(|cfg| cfg.checks.parallel = 1);
            let repo = Repo::new();
            let (bot, task, wt) = dev_task(&hub, &repo);
            let signs = tempfile::tempdir().unwrap();
            let (started, go) = (signs.path().join("empezado"), signs.path().join("sigue"));
            std::fs::write(
                wt.join(CHECK_SCRIPT),
                format!(
                    "touch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.02; done\n",
                    started.display(),
                    go.display()
                ),
            )
            .unwrap();
            let fp = devgit::content_fingerprint(&wt).unwrap();
            let run = async {
                match way {
                    "cola" => {
                        let fp = Some(fp.clone());
                        let run = hub.run_task_checks_deduplicated(&task, &wt, None, false, fp);
                        let why = run.await.unwrap().err().unwrap();
                        assert!(why.starts_with("no comprobado"), "{why}");
                    }
                    "task_check" => {
                        let args = serde_json::json!({});
                        let reply = hub.tools.call_as(&hub, &bot, "task_check", args).await;
                        let reply = format!("{reply:?}");
                        assert!(reply.contains("is_error: true"), "{reply}");
                        assert!(reply.contains("no comprobado"), "{reply}");
                    }
                    _ => assert_eq!(
                        hub.check_after_turn(bot.id).await,
                        Some(AfterTurn::NotChecked)
                    ),
                }
            };
            let mark = async {
                while !started.exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                hub.mark_worked_alone(task.id).unwrap();
                std::fs::write(&go, "").unwrap();
            };
            tokio::join!(run, mark);
            assert!(!hub.checks_green(task.id, &fp), "{way}");
            assert!(hub.dev_loop.record(task.id).is_none(), "{way}");
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn timed_out_check_kills_children_and_releases_its_queue_slot() {
        use std::{fs, time::Duration};

        // `for_tests` ya apaga los límites de carga. Con `None` valdrían los de serie y la cola
        // esperaría, sin lanzar el control, mientras el equipo estuviera ocupado.
        let hub = Hub::for_tests_with(|cfg| cfg.checks.parallel = 1);
        let repo = Repo::new();
        let (_, task, path) = dev_task(&hub, &repo);
        fs::write(
            path.join(CHECK_SCRIPT),
            "sleep 300 & echo $! > hijo.pid; touch hijo.iniciado; wait\n",
        )
        .unwrap();

        assert_eq!(hub.check_queue.parallel(), 1);
        let task_for_check = task.clone();
        let run = tokio::spawn({
            let hub = hub.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_with_timeout(
                    &task_for_check,
                    &path,
                    None,
                    true,
                    Duration::from_secs(10),
                )
                .await
            }
        });
        tokio::time::timeout(Duration::from_secs(30), async {
            while !path.join("hijo.iniciado").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("el hijo debe avisar que está en marcha antes de esperar el plazo");
        assert!(!hub.check_queue.has_free_slot());

        let result = match run.await.unwrap() {
            Some(result) => result,
            None => panic!("el control debía ejecutarse"),
        };
        let error = match result {
            Ok(_) => panic!("el control debía agotar su plazo"),
            Err(error) => error,
        };

        assert!(error.starts_with("no comprobado:"), "{error}");
        assert_eq!(hub.dev_loop.failures(task.id), 0);
        assert_eq!(
            hub.list_tasks(None, None).unwrap()[0].state,
            TaskState::InProgress
        );
        assert!(hub.check_queue.has_free_slot());

        let pid: u32 = fs::read_to_string(path.join("hijo.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while process_is_alive(pid) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("el hijo del control debe terminar");
    }

    #[tokio::test]
    async fn concurrent_same_worktree_and_head_share_check_result() {
        use std::fs;

        let hub = Hub::for_tests_with(|cfg| {
            cfg.checks.min_mem_mb = Some(0);
            cfg.checks.pressure = Some(false);
        });
        let repo = Repo::new();
        let (_, task, path) = dev_task(&hub, &repo);
        fs::create_dir_all(path.join("target")).unwrap();
        fs::write(
            path.join(CHECK_SCRIPT),
            "echo run >> target/check-count; touch target/check-started; while [ ! -f target/release ]; do sleep 0.02; done; echo ok\n",
        )
        .unwrap();
        let mut events = hub.check_queue.subscribe_test_events();
        let first = tokio::spawn({
            let hub = hub.clone();
            let task = task.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_deduplicated(&task, &path, None, false, Some("head-a".into()))
                    .await
            }
        });
        wait_check_event(
            &mut events,
            super::super::check_queue::CheckEvent::Spawned(task.id),
        )
        .await;
        let second = tokio::spawn({
            let hub = hub.clone();
            let task = task.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_deduplicated(&task, &path, None, false, Some("head-a".into()))
                    .await
            }
        });
        wait_check_event(
            &mut events,
            super::super::check_queue::CheckEvent::WaitingForWorktree(task.id),
        )
        .await;
        fs::write(path.join("target/release"), "").unwrap();
        assert!(first.await.unwrap().unwrap().unwrap().ok);
        assert!(second.await.unwrap().unwrap().unwrap().ok);
        assert_eq!(
            fs::read_to_string(path.join("target/check-count"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn different_heads_on_one_worktree_run_sequentially() {
        use std::fs;

        let hub = Hub::for_tests_with(|cfg| {
            cfg.checks.min_mem_mb = Some(0);
            cfg.checks.pressure = Some(false);
        });
        let repo = Repo::new();
        let (_, task, path) = dev_task(&hub, &repo);
        fs::create_dir_all(path.join("target")).unwrap();
        fs::write(
            path.join(CHECK_SCRIPT),
            "mkdir target/check-running || exit 9; touch target/check-started; echo run >> target/check-count; if [ ! -f target/release ]; then while [ ! -f target/release ]; do sleep 0.02; done; fi; rmdir target/check-running; echo ok\n",
        )
        .unwrap();
        let mut events = hub.check_queue.subscribe_test_events();
        let first = tokio::spawn({
            let hub = hub.clone();
            let task = task.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_deduplicated(&task, &path, None, false, Some("head-a".into()))
                    .await
            }
        });
        wait_check_event(
            &mut events,
            super::super::check_queue::CheckEvent::Spawned(task.id),
        )
        .await;
        let second = tokio::spawn({
            let hub = hub.clone();
            let task = task.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_deduplicated(&task, &path, None, false, Some("head-b".into()))
                    .await
            }
        });
        wait_check_event(
            &mut events,
            super::super::check_queue::CheckEvent::WaitingForWorktree(task.id),
        )
        .await;
        fs::write(path.join("target/release"), "").unwrap();
        assert!(first.await.unwrap().unwrap().unwrap().ok);
        assert!(second.await.unwrap().unwrap().unwrap().ok);
        assert_eq!(
            fs::read_to_string(path.join("target/check-count"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert!(!path.join("target/check-running").exists());
    }

    #[tokio::test]
    async fn cancellation_while_waiting_for_worktree_lock_returns_immediately() {
        use std::{fs, time::Duration};

        let hub = Hub::for_tests_with(|cfg| {
            cfg.checks.min_mem_mb = Some(0);
            cfg.checks.pressure = Some(false);
        });
        let repo = Repo::new();
        let (bot, task, path) = dev_task(&hub, &repo);
        fs::create_dir_all(path.join("target")).unwrap();
        fs::write(
            path.join(CHECK_SCRIPT),
            "echo run >> target/check-count; touch target/check-started; while [ ! -f target/release ]; do sleep 0.02; done; echo ok\n",
        )
        .unwrap();
        let mut events = hub.check_queue.subscribe_test_events();
        let first = tokio::spawn({
            let hub = hub.clone();
            let task = task.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_deduplicated(&task, &path, None, false, Some("head-a".into()))
                    .await
            }
        });
        wait_check_event(
            &mut events,
            super::super::check_queue::CheckEvent::Spawned(task.id),
        )
        .await;

        let turn = hub.new_turn(bot.id);
        let second = tokio::spawn({
            let hub = hub.clone();
            let task = task.clone();
            let path = path.clone();
            async move {
                hub.run_task_checks_deduplicated(
                    &task,
                    &path,
                    Some(turn),
                    false,
                    Some("head-b".into()),
                )
                .await
            }
        });
        wait_check_event(
            &mut events,
            super::super::check_queue::CheckEvent::WaitingForWorktree(task.id),
        )
        .await;
        hub.request_cancel(|id, _| id == turn);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), second)
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
        fs::write(path.join("target/release"), "").unwrap();
        assert!(first.await.unwrap().unwrap().unwrap().ok);
        assert_eq!(
            fs::read_to_string(path.join("target/check-count"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn selector_failure_is_not_recorded_and_releases_its_queue_slot() {
        use std::fs;

        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, path) = dev_task(&hub, &repo);
        let task = hub
            .update_task(task.id, |task| task.pr_number = Some(42))
            .unwrap();
        hub.record_pr_check_where(&task, 42, Some(true)).unwrap();
        fs::write(
            path.join(CHECK_SCRIPT),
            "printf '%s\\n' 'fallo de Git' >&2; printf '%s' 'OMABOT_CHECK_UNVERIFIED' > \"$OMABOT_CHECK_RESULT_PATH\"; exit 86",
        )
        .unwrap();

        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::NotChecked)
        );
        assert!(hub.dev_loop.record(task.id).is_none());
        assert_eq!(hub.dev_loop.failures(task.id), 0);
        assert_eq!(
            hub.list_tasks(None, None).unwrap()[0].state,
            TaskState::InProgress
        );
        assert!(hub.check_queue.has_free_slot());
    }

    #[tokio::test]
    async fn end_of_turn_keeps_explicit_rust_deferred_result() {
        use std::fs;

        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, path) = dev_task(&hub, &repo);
        let task = hub
            .update_task(task.id, |task| task.pr_number = Some(42))
            .unwrap();
        hub.record_pr_check_where(&task, 42, Some(true)).unwrap();
        fs::write(
            path.join(CHECK_SCRIPT),
            "printf '%s\\n' 'salida ordinaria'; printf '%s' 'OMABOT_RUST_DEFERRED' > \"$OMABOT_CHECK_RESULT_PATH\"; exit 0",
        )
        .unwrap();
        let mut events = hub.events.subscribe();

        let outcome = hub
            .check_after_turn_from(bot.id, Some(uuid::Uuid::now_v7()), Some(task.id))
            .await;
        assert_eq!(
            outcome,
            Some(AfterTurn::Passed {
                readied: None,
                rust_deferred: true,
            })
        );
        assert!(hub.dev_loop.record(task.id).unwrap().rust_deferred);
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if matches!(
                    events.recv().await.unwrap().event,
                    omabot_proto::Event::MessageCreated { message }
                        if message.text.starts_with(
                            "Controles ligeros en verde; Rust lo comprueba la CI"
                        )
                ) {
                    break;
                }
            }
        })
        .await
        .expect("el fin de turno debe avisar que Rust queda para la CI");
    }

    #[cfg(target_os = "linux")]
    fn process_is_alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                stat.rsplit_once(')')
                    .and_then(|(_, rest)| rest.trim_start().chars().next())
            })
            .is_some_and(|state| state != 'Z' && state != 'X')
    }

    #[tokio::test]
    async fn waiting_longer_than_check_timeout_does_not_count_as_an_attempt() {
        let hub = Hub::for_tests_with(|cfg| {
            cfg.dev_check_attempts = 2;
            cfg.checks.min_mem_mb = Some(0);
            cfg.checks.pressure = Some(false);
        });
        let repo = Repo::new();
        let (bot, task, path) = dev_task(&hub, &repo);
        hub.dev_loop.set(
            task.id,
            Record {
                fingerprint: "anterior".into(),
                ok: false,
                rust_deferred: false,
                output: "rojo".into(),
                failures: 1,
                ready: false,
            },
        );
        std::fs::write(path.join("arreglado.txt"), "verde").unwrap();
        // La cola admite dos controles por defecto: retén todos los huecos para que esta
        // prueba mida la espera, con independencia del paralelismo configurado.
        let slot = hub.check_queue.cleanup_slot().await.unwrap();
        let mut events = hub.events.subscribe();
        let mut round = tokio::spawn({
            let hub = hub.clone();
            async move { hub.check_after_turn(bot.id).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await.unwrap().event, omabot_proto::Event::TaskUpdated {
                    task: t
                } if t.id == task.id && t.waiting_for_check == Some(true))
                {
                    break;
                }
            }
        })
        .await
        .unwrap();

        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(31 * 60)).await;
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), &mut round)
                .await
                .is_err(),
            "la ronda no debe tener resultado mientras espera"
        );
        assert_eq!(hub.dev_loop.failures(task.id), 1);
        assert_eq!(
            hub.list_tasks(None, None).unwrap()[0].state,
            TaskState::InProgress
        );
        tokio::time::resume();
        drop(slot);
        assert_eq!(
            round.await.unwrap(),
            Some(AfterTurn::Passed {
                readied: None,
                rust_deferred: false,
            })
        );
        assert_eq!(hub.dev_loop.failures(task.id), 0);
    }

    #[tokio::test]
    async fn checks_resume_as_memory_and_each_pressure_signal_recover() {
        use super::super::check_pressure::SETTING;
        use std::{fs, time::Duration};

        let hub = Hub::for_tests_with(|cfg| {
            cfg.checks.min_mem_mb = None;
            cfg.checks.pressure = None;
        });
        let proc = tempfile::tempdir().unwrap();
        hub.check_queue.use_proc(proc.path());
        let meminfo = proc.path().join("meminfo");
        let psi = proc.path().join("pressure");
        fs::create_dir(&psi).unwrap();
        fs::write(&meminfo, "MemAvailable: 4194303 kB\n").unwrap();
        fs::write(psi.join("memory"), "some avg10=10.00 avg60=0.00\n").unwrap();
        fs::write(psi.join("cpu"), "some avg10=25.00 avg60=0.00\n").unwrap();

        let repo = Repo::new();
        let (bot, task, path) = dev_task(&hub, &repo);
        fs::write(path.join(CHECK_SCRIPT), "touch empezó\n").unwrap();
        let mut events = hub.events.subscribe();
        let round = tokio::spawn({
            let hub = hub.clone();
            async move { hub.check_after_turn(bot.id).await }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await.unwrap().event, omabot_proto::Event::TaskUpdated {
                    task: t
                } if t.id == task.id && t.waiting_for_check == Some(true))
                {
                    break;
                }
            }
        })
        .await
        .unwrap();
        let still_waiting = || {
            assert!(!path.join("empezó").exists());
            assert!(!round.is_finished());
            assert_eq!(
                hub.list_tasks(None, None).unwrap()[0].state,
                TaskState::InProgress
            );
            assert_eq!(hub.dev_loop.failures(task.id), 0);
            assert!(hub.check_queue.has_free_slot());
        };

        tokio::time::pause();
        still_waiting(); // Solo falta memoria disponible.
        assert!(!hub.check_pressure().allows(proc.path()));
        fs::write(psi.join("memory"), "some avg10=10.01\n").unwrap();
        fs::write(&meminfo, "MemAvailable: 4194304 kB\n").unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        still_waiting(); // Solo PSI de memoria sigue por encima.
        assert!(!hub.check_pressure().allows(proc.path()));
        fs::write(psi.join("cpu"), "some avg10=25.01\n").unwrap();
        fs::write(psi.join("memory"), "some avg10=10.00\nfull avg10=90.00\n").unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        still_waiting(); // La CPU basta para seguir esperando.
        assert!(!hub.check_pressure().allows(proc.path()));
        tokio::time::resume();
        fs::write(psi.join("cpu"), "some avg10=25.00\n").unwrap();
        assert_eq!(
            round.await.unwrap(),
            Some(AfterTurn::Passed {
                readied: None,
                rust_deferred: false,
            })
        );
        assert!(path.join("empezó").exists());
        assert_eq!(
            hub.list_tasks(None, None).unwrap()[0].waiting_for_check,
            None
        );

        // Sin migración, el valor de daemon_settings se aplica al siguiente control.
        fs::write(psi.join("cpu"), "some avg10=25.01\n").unwrap();
        assert!(!hub.check_pressure().allows(proc.path()));
        hub.db(|s| s.put_setting(SETTING, r#"{"cpu_avg10":30}"#))
            .unwrap();
        assert!(hub.check_pressure().allows(proc.path()));
    }

    #[tokio::test]
    async fn pressure_off_and_min_mem_zero_ignore_the_saved_limits() {
        use super::super::check_pressure::SETTING;
        let hub = Hub::for_tests(); // Controles dobles con las dos anulaciones de entorno.
        let proc = tempfile::tempdir().unwrap();
        hub.check_queue.use_proc(proc.path());
        std::fs::create_dir(proc.path().join("pressure")).unwrap();
        std::fs::write(proc.path().join("meminfo"), "MemAvailable: 1 kB\n").unwrap();
        std::fs::write(proc.path().join("pressure/cpu"), "some avg10=100.00\n").unwrap();
        hub.db(|s| s.put_setting(SETTING, r#"{"min_mem_mb":4096,"pressure":true}"#))
            .unwrap();

        let repo = Repo::new();
        let (bot, _, path) = dev_task(&hub, &repo);
        std::fs::write(path.join("arreglado.txt"), "verde").unwrap();
        assert_eq!(
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                hub.check_after_turn(bot.id)
            )
            .await
            .unwrap(),
            Some(AfterTurn::Passed {
                readied: None,
                rust_deferred: false,
            })
        );
    }

    fn system_notices(hub: &Hub, bot: &Bot) -> Vec<String> {
        let channel = bot.channel_id.unwrap();
        hub.db(|s| s.recent_messages(channel, 100))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == Author::System)
            .map(|m| m.text)
            .collect()
    }

    /// Espera a que la tarea llegue a `state` (los reintentos son turnos aparte).
    async fn wait_state(hub: &Hub, id: TaskId, state: TaskState) -> Task {
        for _ in 0..200 {
            let task = hub.db(|s| s.get_task(id)).unwrap().unwrap();
            if task.state == state {
                return task;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("la tarea no llegó a {}", state.as_str());
    }

    #[tokio::test]
    async fn ci_run_waits_for_development_retries_and_reports_exhausted_checks() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, _) = dev_task(&hub, &repo);
        let (_, after) = hub.accept_ci(bot.id, "/say Intento".into()).unwrap();
        let super::super::After::RunCi(job, mut rx) = after else {
            panic!("falta el turno de CI");
        };
        tokio::spawn(hub.clone().run_turn(job));
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let omabot_proto::Reply::RunFinished { outcome } = rx.recv().await.unwrap() {
                    break outcome;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(outcome.failed_checks, 1);
        assert!(outcome.succeeded >= 3, "{outcome:?}");
        assert_eq!(
            hub.db(|s| s.get_task(task.id)).unwrap().unwrap().state,
            TaskState::Failed
        );
    }

    /// Ronda 1 a mano; las demás llegan solas: el aviso lanza un turno del bot (motor falso,
    /// que no arregla nada), al terminar se vuelven a pasar los controles, y a la 3.ª en rojo
    /// la tarea falla.
    #[tokio::test]
    async fn failing_checks_retry_up_to_the_limit_then_fail_the_task() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let repo = Repo::new();
        let (bot, task, _) = dev_task(&hub, &repo);

        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Retry { attempt: 1, max: 3 })
        );
        wait_state(&hub, task.id, TaskState::Failed).await;

        let to_bot = system_notices(&hub, &bot);
        assert!(
            to_bot[0].contains("intento 1 de 3") && to_bot[0].contains("falta arreglado.txt"),
            "{to_bot:?}"
        );
        assert!(to_bot[1].contains("intento 2 de 3"), "{to_bot:?}");
        assert!(to_bot[2].contains("pasa a failed"), "{to_bot:?}");
        assert_eq!(to_bot.len(), 3, "{to_bot:?}");
        // Aviso al Coordinador con la salida.
        let to_coordi = system_notices(&hub, &coordi);
        assert!(
            to_coordi.iter().any(|t| t.contains("han fallado 3 veces")
                && t.contains("Pixel")
                && t.contains("falta arreglado.txt")),
            "{to_coordi:?}"
        );
        // Ya no hay tarea activa: no se vuelve a comprobar.
        assert_eq!(hub.check_after_turn(bot.id).await, None);
    }

    /// Con otra tarea esperando fusión, las herramientas siguen con la que está en curso; con
    /// dos en curso no eligen, y el error dice cuáles son (#1565).
    #[tokio::test]
    async fn dev_tools_pick_the_active_task_or_name_the_candidates() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, _) = dev_task(&hub, &repo);
        let other = |title: &str, state: TaskState| {
            let created = hub
                .create_task(Task {
                    id: TaskId::nil(),
                    title: title.into(),
                    state: TaskState::Pending,
                    issue_number: None,
                    worktree_path: None,
                    branch: None,
                    ..task.clone()
                })
                .unwrap();
            for next in [TaskState::Assigned, TaskState::InProgress] {
                hub.update_task(created.id, |t| t.state = next).unwrap();
            }
            if state == TaskState::AwaitingMerge {
                for next in [TaskState::PrOpen, TaskState::AwaitingMerge] {
                    hub.update_task(created.id, |t| t.state = next).unwrap();
                }
            }
            created.id
        };
        other("Fusionar lo de ayer", TaskState::AwaitingMerge);
        assert_eq!(hub.task_for_dev_tool(bot.id).map(|t| t.id), Some(task.id));

        let second = other("Otra en curso", TaskState::InProgress);
        assert!(hub.task_for_dev_tool(bot.id).is_none());
        let error = crate::tools::err_result(
            hub.tools
                .call_as(&hub, &bot, "issue_read", serde_json::json!({"number": 50}))
                .await,
        );
        for part in ["Saludo", "Otra en curso", &second.to_string(), "task_id"] {
            assert!(error.contains(part), "falta {part}: {error}");
        }
    }

    #[tokio::test]
    async fn pending_message_does_not_consume_the_last_check_attempt() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, wt) = dev_task(&hub, &repo);
        hub.dev_loop.set(
            task.id,
            Record {
                fingerprint: "anterior".into(),
                ok: false,
                rust_deferred: false,
                output: "falta arreglado.txt".into(),
                failures: 2,
                ready: false,
            },
        );

        let turn_lock = super::super::lock(&hub.bot_turns)
            .entry(bot.id)
            .or_default()
            .clone();
        let held_turn = turn_lock.lock_owned().await;
        let (reply, _) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: "/write arreglado.txt sí".into(),
                attachments: vec![],
                mode: SendMode::Queue,
                effort: None,
            })
            .await;
        let reply_id = match reply {
            Reply::MessageAccepted {
                reply_id,
                delivery: Delivery::Queued,
                ..
            } => reply_id,
            other => panic!("el mensaje debía quedar en cola: {other:?}"),
        };

        assert_eq!(hub.check_after_turn(bot.id).await, None);
        assert_eq!(hub.dev_loop.failures(task.id), 2);
        assert_eq!(
            hub.db(|s| s.get_task(task.id)).unwrap().unwrap().state,
            TaskState::InProgress
        );

        drop(held_turn);
        let (_, status) = hub
            .await_turn(reply_id, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(
            matches!(status, super::super::TurnStatus::Done { ref text } if text.contains("Escrito arreglado.txt")),
            "el motor fake debe aplicar la indicación en cola: {status:?}"
        );
        assert!(hub.queue_of(bot.id).is_empty());
        assert_eq!(
            std::fs::read_to_string(wt.join("arreglado.txt")).unwrap(),
            "sí\n"
        );
        assert!(matches!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Passed { .. } | AfterTurn::Unchanged)
        ));
        assert!(hub.checks_green(task.id, &devgit::content_fingerprint(&wt).unwrap()));
        assert_eq!(hub.dev_loop.failures(task.id), 0);
    }

    #[tokio::test]
    async fn transient_red_is_rechecked_without_exhausting_attempts() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, wt) = dev_task(&hub, &repo);
        let marker_dir = tempfile::tempdir().unwrap();
        let marker = marker_dir.path().join("transient-seen");
        let marker = marker.display();
        std::fs::write(
            wt.join(CHECK_SCRIPT),
            format!(
                "if [ ! -f '{marker}' ]; then touch '{marker}'; echo transient >&2; exit 1; fi\necho ok\n"
            ),
        )
        .unwrap();
        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Retry { attempt: 1, max: 3 })
        );
        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Passed {
                readied: None,
                rust_deferred: false
            })
        );
        assert_eq!(hub.dev_loop.failures(task.id), 0);
        assert_eq!(
            hub.db(|s| s.get_task(task.id)).unwrap().unwrap().state,
            TaskState::InProgress
        );
    }

    #[tokio::test]
    async fn green_checks_reset_the_counter() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, task, wt) = dev_task(&hub, &repo);
        // Dos rondas en rojo de antes, sobre otro contenido.
        hub.dev_loop.set(
            task.id,
            Record {
                fingerprint: "viejo".into(),
                ok: false,
                rust_deferred: false,
                output: String::new(),
                failures: 2,
                ready: false,
            },
        );
        std::fs::write(wt.join("arreglado.txt"), "sí").unwrap();
        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Passed {
                readied: None,
                rust_deferred: false,
            })
        );
        assert_eq!(hub.dev_loop.failures(task.id), 0);
        // Mismo contenido y sin PR: nada que hacer.
        assert_eq!(
            hub.check_after_turn(bot.id).await,
            Some(AfterTurn::Unchanged)
        );
        let fp = devgit::content_fingerprint(&wt).unwrap();
        assert!(hub.checks_green(task.id, &fp));
        assert!(system_notices(&hub, &bot).is_empty());
    }

    #[tokio::test]
    async fn without_check_script_or_disabled_nothing_runs() {
        let hub = Hub::for_tests();
        let repo = Repo::new();
        let (bot, _, wt) = dev_task(&hub, &repo);
        std::fs::remove_file(wt.join(CHECK_SCRIPT)).unwrap();
        assert_eq!(hub.check_after_turn(bot.id).await, None);
        // Un bot sin `dev` tampoco.
        let plain = hub.test_bot("Lumi", &[]);
        assert_eq!(hub.check_after_turn(plain.id).await, None);
    }

    #[test]
    fn task_check_failures_do_not_count_but_greens_reset() {
        let hub = Hub::for_tests();
        let id = TaskId::now_v7();
        hub.note_check(id, "a".into(), false, false, false, "x");
        assert_eq!(hub.dev_loop.failures(id), 0);
        assert!(!hub.checks_green(id, "a"));
        hub.note_check(id, "a".into(), false, true, false, "ok");
        assert!(hub.checks_green(id, "a"));
        assert!(!hub.checks_green(id, "b"));
        // Al marcar la tarea, ese verde deja de valer; uno encerrado, no.
        hub.mark_worked_alone(id).unwrap();
        assert!(!hub.checks_green(id, "a"));
        hub.note_check(
            id,
            "a".into(),
            false,
            true,
            false,
            "acabó después de marcarla",
        );
        assert!(!hub.checks_green(id, "a"));
        hub.note_check(id, "a".into(), true, true, false, "ok");
        assert!(hub.checks_green(id, "a"));
    }
}
