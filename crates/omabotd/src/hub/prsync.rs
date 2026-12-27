//! Sincronización de las tareas con su PR (#300).
//!
//! Cuando una persona fusiona o cierra en la forja el PR de una tarea, o pide cambios, la
//! tarea lo refleja sin que nadie llame a `task_update`:
//!
//! - PR fusionado → `merged`: se limpia el worktree y se avisa al bot y al Coordinador;
//! - PR cerrado sin fusionar → `cancelled` (y se avisa al Coordinador);
//! - cambios pedidos sobre la cabecera actual → `changes_requested` (y se avisa al
//!   Coordinador), solo desde `pr_open`, `in_review` o `awaiting_merge`.
//!
//! Se sondea cada `OMABOT_PR_SYNC_SECS` y se reconcilia también por webhook o en `task_check`.
//! Las transiciones siguen pasando por [`TaskState::check_transition`]: si el salto directo
//! no vale (p. ej. de `changes_requested` a `merged`), se da por el estado intermedio que lo
//! permite, y cada paso emite su `task_updated`.
//!
//! Además, con el PR abierto, la CI en rojo, las revisiones y los conflictos vuelven al bot
//! programador de la tarea (#67, #52): ver [`super::feedback`].
//!
//! Los avisos son mensajes de sistema (autor [`Author::System`], #306): no se hacen pasar por
//! la persona. Si despiertan al bot que los recibe lo decide `OMABOT_NOTICE_TURNS` (ver
//! [`crate::config::NoticeTurns`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use omabot_forge::{Forge, PullRequest, RepoRef, ResourceState, Review, ReviewAction};
use omabot_proto::{
    Author, Bot, BotId, CAP_DEV, Event, Message, Plugin, Task, TaskId, TaskState, TurnOrigin,
    now_ms,
};

use super::notices::{Notice, WaitingNotice};
use super::{Hub, TurnJob, feedback};
use crate::assign::LABEL_IN_PROGRESS;
use crate::tools::dev::{NO_LOCAL_CHECKS, has_checks};
pub(super) mod ci_gate;

/// Plazo de cada llamada a la forja.
const FORGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Una sincronización a la vez: el sondeo, los webhooks y `task_check` no se pisan.
pub(super) static SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Tareas que se sincronizan: con PR y sin cerrar (ni `failed`).
pub(crate) fn syncable(task: &Task) -> bool {
    task.pr_number.is_some() && syncable_state(task.state)
}

/// La parte de [`syncable`] que se puede pedir a la base.
pub(super) fn syncable_state(state: TaskState) -> bool {
    !state.is_terminal() && state != TaskState::Failed
}

/// ¿Hay cambios pedidos vigentes? Cuenta la última revisión de cada autor que aprueba o pide
/// cambios (los comentarios no cambian su veredicto). Vale si alguna pide cambios y es sobre
/// la cabecera actual del PR (o la forja no dice sobre qué commit).
pub(crate) fn changes_requested(pr: &PullRequest, reviews: &[Review]) -> bool {
    standing_request(pr, reviews).is_some()
}

/// La petición de cambios vigente más reciente ([`changes_requested`]).
pub(super) fn standing_request<'a>(pr: &PullRequest, reviews: &'a [Review]) -> Option<&'a Review> {
    let mut sorted: Vec<&Review> = reviews.iter().collect();
    sorted.sort_by_key(|r| r.id);
    let mut last: HashMap<&str, &Review> = HashMap::new();
    for r in sorted {
        if r.action == ReviewAction::Comment {
            continue;
        }
        let who = r.author.as_ref().map(|a| a.login.as_str()).unwrap_or("");
        last.insert(who, r);
    }
    last.into_values()
        .filter(|r| {
            r.action == ReviewAction::RequestChanges
                && r.commit_id
                    .as_deref()
                    .is_none_or(|c| pr.head_sha.is_empty() || c == pr.head_sha)
        })
        .max_by_key(|r| r.id)
}

/// Estado al que tiene que pasar una tarea en `current` según su PR, o `None` si no cambia.
pub(crate) fn target_state(
    current: TaskState,
    pr: &PullRequest,
    reviews: &[Review],
) -> Option<TaskState> {
    if current.is_terminal() || current == TaskState::Failed {
        return None;
    }
    let next = if pr.merged {
        TaskState::Merged
    } else if pr.state == ResourceState::Closed {
        TaskState::Cancelled
    } else if matches!(
        current,
        TaskState::PrOpen | TaskState::InReview | TaskState::AwaitingMerge
    ) && changes_requested(pr, reviews)
    {
        TaskState::ChangesRequested
    } else {
        return None;
    };
    (next != current).then_some(next)
}

/// Pasos válidos de `from` a `to`: el salto directo o, si no vale, por un estado intermedio
/// (p. ej. `changes_requested` → `in_review` → `merged`). `None` si no hay camino corto.
pub(crate) fn steps(from: TaskState, to: TaskState) -> Option<Vec<TaskState>> {
    if from.check_transition(to).is_ok() {
        return Some(vec![to]);
    }
    from.next_states()
        .iter()
        .find(|mid| {
            !mid.is_terminal() && **mid != TaskState::Failed && mid.check_transition(to).is_ok()
        })
        .map(|mid| vec![*mid, to])
}

/// Qué ha cambiado en una tarea al sincronizarla.
#[derive(Debug, Clone)]
pub(crate) struct Synced {
    pub task: Task,
    pub from: TaskState,
    pub pr_url: String,
}

impl Hub {
    /// Comparte el reloj de las ramas y los PR. Sin sondeo general se mantiene la CI pendiente.
    pub(crate) fn spawn_pr_sync(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        let ci = self.checks_in_ci();
        let every = self
            .config
            .pr_sync_interval
            .unwrap_or(Duration::from_secs(300));
        tracing::info!(secs = every.as_secs_f64(), "sincronización de PR activada");
        let hub = self.clone();
        Some(tokio::spawn(async move {
            let start = tokio::time::Instant::now()
                + if ci || hub.config.pr_sync_interval.is_none() {
                    Duration::ZERO
                } else {
                    every
                };
            let mut tick = tokio::time::interval_at(start, every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let all = hub.config.pr_sync_interval.is_some() || hub.checks_in_ci();
                let prs = hub.poll_open_prs(!all).await;
                let branches = all && hub.watch_routine_branches().await;
                if !prs && !branches {
                    // notify_one conserva el aviso si llega durante la lectura de SQLite.
                    hub.forge_wake.notified().await;
                    tick.reset();
                }
            }
        }))
    }

    /// Devuelve si queda trabajo que justifique otra pasada, aunque no haya cambios.
    async fn poll_open_prs(self: &Arc<Self>, ci_only: bool) -> bool {
        let tasks = match self.tasks_in(syncable_state) {
            Ok(t) => t,
            Err((_, e)) => {
                tracing::warn!("sincronización de PR: no se pudieron leer las tareas: {e}");
                return true;
            }
        };
        let mut active = false;
        let mut changed = 0;
        for task in tasks.iter().filter(|t| {
            syncable(t) && (!ci_only || self.checks_in_ci_for(t) || self.needs_full_check(t))
        }) {
            active = true;
            match self.sync_task_pr(task.id, None).await {
                Ok(Some(_)) => changed += 1,
                Ok(None) => {}
                Err(e) => tracing::debug!(task = %task.id, "sincronización de PR: {e}"),
            }
        }
        if changed != 0 {
            tracing::info!(tareas = changed, "tareas sincronizadas con su PR");
        }
        active
    }

    /// Sincroniza la tarea `id` con su PR. `caller`: el bot que lo pide desde una herramienta
    /// (`task_check`); ya se entera por el resultado, así que no se le avisa aparte.
    pub(crate) async fn sync_task_pr(
        self: &Arc<Self>,
        id: TaskId,
        caller: Option<BotId>,
    ) -> Result<Option<Synced>, String> {
        self.sync_task_pr_if(id, caller, |_, _, _| true).await
    }

    /// La ruta del webhook se comprueba contra la tarea y su complemento efectivos,
    /// dentro del mismo cerrojo y antes de consultar el PR.
    pub(super) async fn sync_task_pr_if(
        self: &Arc<Self>,
        id: TaskId,
        caller: Option<BotId>,
        matches: impl FnOnce(&Task, &Plugin, &RepoRef) -> bool,
    ) -> Result<Option<Synced>, String> {
        self.sync_task_pr_in_mode(id, caller, matches, None).await
    }

    pub(super) async fn sync_task_pr_in_mode(
        self: &Arc<Self>,
        id: TaskId,
        caller: Option<BotId>,
        matches: impl FnOnce(&Task, &Plugin, &RepoRef) -> bool,
        ci: impl Into<Option<bool>>,
    ) -> Result<Option<Synced>, String> {
        let _guard = SYNC_LOCK.lock().await;
        // Leída dentro del cerrojo: otra pasada puede haberla cambiado ya.
        let Some(task) = self.dbx(|s| s.get_task(id)).map_err(|(_, e)| e)? else {
            return Ok(None);
        };
        let Some(number) = task.pr_number.filter(|_| syncable(&task)) else {
            return Ok(None);
        };
        let mut ci = ci.into().unwrap_or_else(|| self.checks_in_ci_for(&task));
        let (forge, plugin) = match self.forge_for_task(&task).await {
            Ok(pair) => pair,
            Err(e) => {
                if ci {
                    self.observe_ci_wait(
                        &task,
                        task.head_sha.as_deref().unwrap_or("sin SHA"),
                        "forja",
                    );
                }
                return Err(e);
            }
        };
        let repo: RepoRef = task
            .repo
            .clone()
            .or_else(|| plugin.config.default_repo.clone())
            .ok_or("la tarea no tiene repositorio")?
            .parse()
            .map_err(|_| "repositorio de la tarea inválido".to_owned())?;
        if !matches(&task, &plugin, &repo) {
            return Ok(None);
        }
        let pr = match forge_call("leer el PR", forge.get_pull_request(&repo, number)).await {
            Ok(pr) => pr,
            Err(e) => {
                if ci {
                    self.observe_ci_wait(
                        &task,
                        task.head_sha.as_deref().unwrap_or("sin SHA"),
                        "forja",
                    );
                }
                return Err(e);
            }
        };
        let open = !pr.merged && pr.state == ResourceState::Open;
        // Solo una lectura inconclusa admite cambiar el circuito de un PR.
        // SYNC_LOCK serializa el sondeo, los webhooks y task_check.
        if open && self.pr_unverified(&task) {
            use crate::tools::dev::{PrCiMode, pr_ci_mode};
            let head_has_ci = !pr.head_sha.is_empty()
                && matches!(
                    pr.ci_status,
                    Some(
                        omabot_forge::CiStatus::Success
                            | omabot_forge::CiStatus::Pending
                            | omabot_forge::CiStatus::Failure
                    )
                );
            let mode = if head_has_ci {
                PrCiMode::Ci
            } else {
                pr_ci_mode(true, forge.as_ref(), &repo, &pr.base).await
            };
            let current = self.dbx(|s| s.get_task(id)).map_err(|(_, e)| e)?;
            if !current.is_some_and(|t| {
                t.pr_number == Some(number) && syncable(&t) && t.state != TaskState::Stopped
            }) {
                return Ok(None);
            }
            ci = mode.light();
            // La CI de la base evita compilar aquí, pero no confirma la del PR.
            if head_has_ci {
                self.record_pr_check_where(&task, number, Some(true))
                    .map_err(|(_, e)| e)?;
                self.note_ci_provider(&plugin);
            } else if mode == PrCiMode::NoChecks {
                self.stop_managing_ci(&task, number)?;
                let no_script = self
                    .valid_task_worktree(&task)
                    .is_some_and(|p| !has_checks(&p));
                let notice = if no_script {
                    self.record_pr_check_where(&task, number, Some(false))
                        .map_err(|(_, e)| e)?;
                    Some(NO_LOCAL_CHECKS)
                } else {
                    self.require_full_check(&task, number).map_err(|(_, e)| e)?;
                    mode.notice()
                };
                if let Some(reason) = notice {
                    let _ = self.note_task(id, None, reason);
                }
            }
        }
        self.observe_check_provider(&plugin, &pr);
        self.clear_ci_outage(&task, "forja");
        if ci && open && pr.ci_status == Some(omabot_forge::CiStatus::Failure) {
            self.warn_red_ci_unassigned(&task, &pr.head_sha);
        }
        // El encargo de revisión es independiente de la promoción del borrador.
        let mut merge_pr = pr.clone();
        if ci && open && feedback::feedback_state(task.state) {
            self.notify_review_ready(&task, &pr, None);
            merge_pr.draft = match self
                .reconcile_ci_draft(&task, forge.as_ref(), &repo, &pr)
                .await
            {
                Ok(ready) => !ready,
                Err(e) => {
                    tracing::warn!(task = %task.id, "no se pudo reconciliar el borrador: {e}");
                    self.warn_task_ci(
                        &task,
                        &pr.head_sha,
                        "borrador",
                        "No se pudo confirmar el estado del borrador en la forja.",
                    );
                    true
                }
            };
        }
        let reviews = if open
            && (matches!(
                task.state,
                TaskState::PrOpen | TaskState::InReview | TaskState::AwaitingMerge
            ) || feedback::feedback_state(task.state))
        {
            forge_call("leer las revisiones", forge.list_reviews(&repo, number)).await?
        } else {
            Vec::new()
        };
        // Sucesos para las rutinas (#147): CI de la cabecera y revisiones.
        self.routine_pr_events(&task, &repo, &pr, &reviews);
        let synced = match target_state(task.state, &pr, &reviews) {
            Some(next) => Some(self.apply_pr_state(&task, next, &pr, caller)?),
            None => None,
        };
        // CI en rojo, revisiones y conflictos, de vuelta al bot programador (#67, #52). No si
        // quien sincroniza es él mismo desde una herramienta: lo verá en la siguiente pasada.
        let mut current = synced.as_ref().map_or(task, |s| s.task.clone());
        // Un evento de CI que solo trae el SHA debe poder encontrar la cabecera observada,
        // incluso si el PR cambió de commit sin una transición de la tarea.
        if open && !pr.head_sha.is_empty() && current.head_sha.as_deref() != Some(&pr.head_sha) {
            current = self
                .update_task(id, |t| {
                    if t.pr_number == Some(number) && syncable(t) {
                        t.head_sha = Some(pr.head_sha.clone());
                    }
                })
                .map_err(|(_, e)| e)?;
        }
        if open && caller.is_none_or(|c| Some(c) != current.assigned_bot_id) {
            let mut observed = pr.clone();
            if ci && merge_pr.draft && observed.ci_status == Some(omabot_forge::CiStatus::Success) {
                observed.ci_status = Some(omabot_forge::CiStatus::Unknown);
            }
            let fb = self
                .pr_feedback(&current, forge.as_ref(), &repo, &observed, &reviews, ci)
                .await;
            if fb != feedback::Feedback::default() {
                tracing::debug!(task = %id, ?fb, "avisos de la forja");
            }
        }
        // La obligación sobrevive a reinicios, turnos ocupados y controles interrumpidos.
        // No esperar al bot bajo SYNC_LOCK. task_check ya continúa en su propio turno.
        if open && feedback::feedback_state(current.state) && self.needs_full_check(&current) {
            let path = self.valid_task_worktree(&current);
            if path.as_ref().is_some_and(|p| !has_checks(p)) {
                // También recupera pendientes anteriores o cuyo guion se haya retirado.
                self.record_pr_check_where(&current, number, Some(false))
                    .map_err(|(_, e)| e)?;
                let _ = self.note_task(id, None, NO_LOCAL_CHECKS);
            } else if self.dev_checks_enabled()
                && path.is_some()
                && let Some(bot) = current.assigned_bot_id
                && self
                    .dbx(|s| s.get_bot(bot))
                    .map_err(|(_, e)| e)?
                    .is_some_and(|b| b.capabilities.iter().any(|c| c == CAP_DEV))
            {
                merge_pr.draft = true;
                if caller.is_none() && !self.bot_busy(bot) {
                    self.try_pending_check(bot, id, number);
                }
            } else {
                self.warn_task_ci(&current, &pr.head_sha, "local-no-disponible",
                    "No se puede ejecutar el control local automático. Revisa la asignación del programador, el directorio de trabajo y los controles automáticos. Se respetará la retirada manual del borrador.");
            }
        }
        // PR listo: solicitud de merge y aviso al Coordinador; si ya no lo está, se invalida
        // (#53). Con la tarea tal como haya quedado (la CI puede haberla pasado a failed).
        if open && let Ok(Some(now)) = self.db(|s| s.get_task(id)) {
            self.track_merge_readiness(&now, forge.as_ref(), &repo, &merge_pr, &reviews)
                .await;
        }
        Ok(synced)
    }

    fn try_pending_check(self: &Arc<Self>, bot: BotId, id: TaskId, number: u64) {
        let slot = super::lock(&self.bot_turns).entry(bot).or_default().clone();
        let Ok(guard) = slot.try_lock_owned() else {
            return;
        };
        let hub = self.clone();
        let work = self.update.track();
        tokio::spawn(async move {
            let _work = work;
            let _slot = guard;
            if let Some(t) = hub.assigned_open_task(bot, id)
                && t.pr_number == Some(number)
                && hub.needs_full_check(&t)
            {
                hub.check_after_turn_from(bot, None, Some(id)).await;
            }
        });
    }

    /// Lleva la tarea al estado `next` que pide su PR (por un estado intermedio si hace
    /// falta), limpia y avisa.
    pub(super) fn apply_pr_state(
        self: &Arc<Self>,
        task: &Task,
        next: TaskState,
        pr: &PullRequest,
        caller: Option<BotId>,
    ) -> Result<Synced, String> {
        let (id, number) = (task.id, pr.number);
        let path = steps(task.state, next).ok_or_else(|| {
            format!(
                "el PR #{number} pide {} pero la tarea está {}",
                next.as_str(),
                task.state.as_str()
            )
        })?;
        let head = Some(pr.head_sha.clone()).filter(|s| !s.is_empty());
        let mut updated = task.clone();
        for step in path {
            updated = self
                .update_task(id, |t| {
                    t.state = step;
                    if head.is_some() {
                        t.head_sha = head.clone();
                    }
                })
                .map_err(|(_, e)| e)?;
        }
        tracing::info!(
            task = %id,
            pr = number,
            from = task.state.as_str(),
            to = updated.state.as_str(),
            "tarea sincronizada con su PR"
        );
        if updated.state == TaskState::Merged && task.state != TaskState::Merged {
            self.receipt(
                super::receipts::ReceiptDraft::new("fusion", "observada")
                    .for_bot(task.assigned_bot_id)
                    .task(Some(id))
                    .pr(number),
            );
        }
        if updated.state.is_terminal() {
            let _cleanup = self.cleanup_task_worktree(&updated);
        }
        // Fusionado, cerrado o con cambios pedidos: la solicitud de merge abierta ya no vale.
        if let Ok(n @ 1..) =
            self.db(|s| s.invalidate_merge_requests(id, None, omabot_proto::now_ms()))
        {
            tracing::debug!(task = %id, solicitudes = n, "solicitudes de merge cerradas");
            self.emit(Event::MergeChanged { task_id: id });
        }
        self.release_issue_label(&updated);
        self.notify_pr_change(&updated, pr, caller);
        self.routine_pr_closed(&updated, pr);
        Ok(Synced {
            task: updated,
            from: task.state,
            pr_url: pr.url.clone(),
        })
    }

    /// Si la tarea ha fallado o se ha cancelado, quita `en-curso` de su issue en la forja para
    /// que se pueda volver a coger. En segundo plano y sin garantías: si la forja falla, se
    /// apunta en el log y la tarea sigue como está.
    pub(crate) fn release_issue_label(self: &Arc<Self>, task: &Task) {
        if !matches!(task.state, TaskState::Failed | TaskState::Cancelled) {
            return;
        }
        let (Some(repo), Some(number)) = (task.repo.as_deref(), task.issue_number) else {
            return;
        };
        let Ok(repo) = repo.parse::<RepoRef>() else {
            tracing::warn!(task = %task.id, "repositorio no válido en la tarea: {repo}");
            return;
        };
        let (hub, task) = (self.clone(), task.clone());
        tokio::spawn(async move {
            let result = match hub.forge_for_task(&task).await {
                Ok((forge, _)) => {
                    forge_call(
                        &format!("quitar {LABEL_IN_PROGRESS}"),
                        forge.remove_label(&repo, number, LABEL_IN_PROGRESS),
                    )
                    .await
                }
                Err(e) => Err(e),
            };
            match result {
                Ok(()) => tracing::info!(
                    task = %task.id,
                    issue = number,
                    state = task.state.as_str(),
                    "{LABEL_IN_PROGRESS} quitada de la issue"
                ),
                Err(e) => tracing::warn!(
                    task = %task.id,
                    issue = number,
                    "no se pudo quitar {LABEL_IN_PROGRESS} de la issue: {e}"
                ),
            }
        });
    }

    /// Forja con la que mirar el PR de una tarea: la del bot asignado o, si no tiene, la del
    /// bot principal.
    pub(super) async fn forge_for_task(
        &self,
        task: &Task,
    ) -> Result<(Box<dyn Forge>, Plugin), String> {
        let mut candidates = Vec::new();
        if let Some(b) = task.assigned_bot_id
            && let Ok(Some(bot)) = self.db(|s| s.get_bot(b))
        {
            candidates.push(bot);
        }
        if let Ok(Some(front)) = self.db(|s| s.front_bot()) {
            candidates.push(front);
        }
        let mut last = "ni el bot de la tarea ni el principal tienen complemento de forja".into();
        for bot in &candidates {
            match self.forge_for(bot, None).await {
                Ok(found) => return Ok(found),
                Err((_, e)) => last = e,
            }
        }
        Err(last)
    }

    /// Avisa del cambio: al Coordinador (el bot principal) siempre y, si se ha fusionado, al
    /// bot de la tarea. Nunca a `skip` (quien lo ha pedido con una herramienta).
    fn notify_pr_change(self: &Arc<Self>, task: &Task, pr: &PullRequest, skip: Option<BotId>) {
        let number = pr.number;
        let what = match task.state {
            TaskState::Merged => "se ha fusionado",
            TaskState::Cancelled => "se ha cerrado sin fusionar",
            TaskState::ChangesRequested => "tiene cambios pedidos",
            _ => return,
        };
        // Si no le pide nada a quien lo recibe, no gasta un turno (#1649).
        let mut recipients: Vec<(Bot, String, bool)> = Vec::new();
        let front = self.db(|s| s.front_bot()).ok().flatten();
        let dev = task
            .assigned_bot_id
            .and_then(|b| self.db(|s| s.get_bot(b)).ok().flatten());
        let base = format!(
            "El PR #{number} ({}) de la tarea «{}» ({}) {what}: \
             la tarea pasa a {}.",
            pr.url,
            task.title,
            task.id,
            task.state.as_str()
        );
        if task.state == TaskState::Merged
            && let Some(dev) = dev.clone()
        {
            recipients.push((
                dev,
                format!(
                    "{base} Su worktree se limpia: no sigas trabajando en ella. Gracias por el \
                     trabajo."
                ),
                true,
            ));
        }
        if let Some(front) = front {
            let who = dev
                .as_ref()
                .map(|d| format!(" (de {})", d.name))
                .unwrap_or_default();
            let dev_fixes = task.state == TaskState::ChangesRequested
                && dev
                    .as_ref()
                    .is_some_and(|d| d.capabilities.iter().any(|c| c == CAP_DEV));
            let next = match task.state {
                TaskState::Merged => {
                    " Si hay más issues listas, puedes repartir la siguiente (issue_next)."
                }
                TaskState::Cancelled => " Decide si hay que reabrirla o dejarla.",
                _ if dev_fixes => {
                    " omaBOT le pasa al bot las revisiones y los comentarios en línea para que \
                     los corrija; síguelo con pr_status."
                }
                _ => " Mira las revisiones con pr_status y encarga los cambios al bot.",
            };
            recipients.push((front, format!("{base}{who}{next}"), dev_fixes));
        }
        let mut seen = Vec::new();
        for (bot, text, info) in recipients {
            if Some(bot.id) == skip || seen.contains(&bot.id) {
                continue;
            }
            seen.push(bot.id);
            // Lo que cuenta la forja (CI, revisiones, comentarios) viene de fuera (#342).
            let notice = Notice::new(text)
                .origin(TurnOrigin::Event)
                .about(task.id)
                .scope(self.notice_scope(bot.id, task.id));
            if let Err(e) = self.post(&bot, if info { notice.info() } else { notice }) {
                tracing::warn!(bot = %bot.id, "no se pudo avisar del PR: {e}");
            }
        }
    }

    /// Deja `text` como mensaje de sistema en el canal directo de `bot` y, si
    /// `OMABOT_NOTICE_TURNS` lo permite, le lanza un turno para que se entere. Devuelve si se
    /// ha lanzado.
    pub(crate) fn notify_bot(self: &Arc<Self>, bot: &Bot, text: String) -> Result<bool, String> {
        self.notify_bot_with(bot, text, false)
    }

    /// Como [`Self::notify_bot`], pero con `force_wake` el aviso lanza siempre el turno, diga
    /// lo que diga `OMABOT_NOTICE_TURNS` (p. ej. el reintento de un bot programador con los
    /// controles en rojo: sin turno no hay reintento).
    pub(crate) fn notify_bot_with(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        force_wake: bool,
    ) -> Result<bool, String> {
        self.notify_bot_after(bot, text, force_wake, None)
    }

    pub(super) fn notify_bot_after(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        force_wake: bool,
        parent: Option<super::TurnId>,
    ) -> Result<bool, String> {
        let wake = self.notice_wakes(bot, force_wake);
        self.post_notice_after(bot, text, wake, TurnOrigin::System, parent)
            .map(|t| t.is_some())
    }

    /// Como [`Hub::notify_bot_with`], con el origen del turno y ligado a una tarea ([`Hub::notice_scope`]).
    pub(super) fn post_task_notice(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        force_wake: bool,
        origin: TurnOrigin,
        parent: Option<super::TurnId>,
        task_scope: Option<Option<TaskId>>,
    ) -> Result<bool, String> {
        let wake = self.notice_wakes(bot, force_wake);
        self.post_task_notice_after(bot, text, wake, origin, parent, task_scope)
            .map(|t| t.is_some())
    }

    /// ¿Lanza turno un aviso para `bot`? (`OMABOT_NOTICE_TURNS` o `force_wake`).
    pub(crate) fn notice_wakes(&self, bot: &Bot, force_wake: bool) -> bool {
        let front = self
            .db(|s| s.front_bot())
            .ok()
            .flatten()
            .is_some_and(|f| f.id == bot.id);
        force_wake || self.config.notice_turns.wakes(front)
    }

    /// Deja `text` como mensaje de sistema en el canal directo de `bot` y, con `wake`, le
    /// lanza un turno. Devuelve el id de ese turno, si lo hay.
    pub(crate) fn post_notice(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        wake: bool,
    ) -> Result<Option<super::TurnId>, String> {
        self.post_notice_from(bot, text, wake, TurnOrigin::System)
    }

    /// Como [`Self::post_notice`], con el turno marcado con `origin` (#342).
    pub(crate) fn post_notice_from(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        wake: bool,
        origin: TurnOrigin,
    ) -> Result<Option<super::TurnId>, String> {
        self.post_notice_after(bot, text, wake, origin, None)
    }

    pub(super) fn post_notice_after(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        wake: bool,
        origin: TurnOrigin,
        parent: Option<super::TurnId>,
    ) -> Result<Option<super::TurnId>, String> {
        self.post_task_notice_after(bot, text, wake, origin, parent, None)
    }

    pub(super) fn post_task_notice_after(
        self: &Arc<Self>,
        bot: &Bot,
        text: String,
        wake: bool,
        origin: TurnOrigin,
        parent: Option<super::TurnId>,
        task_scope: Option<Option<TaskId>>,
    ) -> Result<Option<super::TurnId>, String> {
        self.post(
            bot,
            Notice::new(text)
                .wakes(wake)
                .origin(origin)
                .parent(parent)
                .scope(task_scope),
        )
    }

    /// Deja `notice` en el canal directo de `bot` y, si abre turno, lo lanza (ver
    /// `notices.rs`). Devuelve el id de ese turno, si lo hay.
    pub(super) fn post(
        self: &Arc<Self>,
        bot: &Bot,
        notice: Notice,
    ) -> Result<Option<super::TurnId>, String> {
        let (wake, _) = self.notice_wake(bot, &notice);
        let admission = if wake { self.update.admit().ok() } else { None };
        self.post_admitted_notice(bot, notice, admission)
    }

    /// Some confirma un turno. None nunca lo arranca: el informativo queda
    /// en el canal y una acción no admitida requiere reintento manual al volver.
    /// Las notas sin admisión siguen en su editor, sin copia en el canal.
    pub(super) fn post_admitted_notice(
        self: &Arc<Self>,
        bot: &Bot,
        notice: Notice,
        admission: Option<Arc<()>>,
    ) -> Result<Option<super::TurnId>, String> {
        let (wake, remember) = self.notice_wake(bot, &notice);
        let Notice {
            text,
            origin,
            parent,
            reading,
            notes,
            mut facts,
            ..
        } = notice;
        let channel_id = bot
            .channel_id
            .ok_or_else(|| format!("{} no tiene canal", bot.name))?;
        let channel = self
            .db(|s| s.find_channel(&channel_id.to_string()))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no existe el canal de {}", bot.name))?;
        let prompt = Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text,
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: notes.as_ref().map_or_else(now_ms, |(_, at)| *at),
            attachments: vec![],
        };
        if let Some(parent) = parent {
            self.save_notice_reading(parent, prompt.id);
        }
        if let Some((read, why)) = &reading {
            self.save_reading(prompt.id, *read, why.as_deref());
        }
        if origin.is_external() {
            let source = if origin == TurnOrigin::Event {
                super::outflow::Source::Forge
            } else {
                super::outflow::Source::Third
            };
            self.save_reading(
                prompt.id,
                super::outflow::Read::direct(source),
                Some("aviso de fuera"),
            );
        }
        // Con turno, el id se da de alta antes de anunciar el mensaje (como en `send_message`).
        // Mientras se apaga el daemon, el aviso se queda sin turno (#25).
        let causal = parent;
        let parent = parent.filter(|t| self.is_ci_turn(*t));
        // Lo que cuelga de `omabot run` se sigue turno a turno: no se junta con nada.
        facts.alone |= parent.is_some();
        let facts = self.open_when_posted(facts);
        let registration = super::lock(&self.quiet.recovery);
        let reply_id = (admission.is_some() && !self.is_draining()).then(omabot_store::new_id);
        if notes.is_some() && reply_id.is_none() {
            return Ok(None);
        }
        if wake || reply_id.is_some() {
            self.publish_reserved_notice(
                bot.id,
                reply_id.unwrap_or_else(omabot_store::new_id),
                &prompt,
                &facts,
                notes.as_ref().map_or(&[], |(ids, _)| ids.as_slice()),
            )?;
        } else {
            self.db(|s| s.insert_team_notice(&prompt))
                .map_err(|e| e.to_string())?;
        }
        if let Some(reply_id) = reply_id {
            self.new_turn_full(bot.id, reply_id, None, parent);
            if let Some((read, why)) = reading {
                self.born_reading(reply_id, read, why);
            }
            // El aviso sale de lo que hizo otro turno (informa, pregunta): hereda lo leído.
            if let Some(causal) = causal {
                self.inherit_read(causal, reply_id);
            }
            if let Some(task) = facts.task_scope {
                self.bind_turn_task(reply_id, task);
            }
            self.mark_waiting_notice(
                reply_id,
                WaitingNotice {
                    prompt: prompt.clone(),
                    origin,
                    facts,
                },
            );
            self.link_pending(reply_id, vec![prompt.id]);
        } else if remember {
            self.keep_for_next_turn(bot.id, &[(prompt.id, &facts)], false);
        }
        drop(registration);
        self.emit(Event::MessageCreated {
            message: prompt.clone(),
        });
        let Some(reply_id) = reply_id else {
            tracing::debug!(bot = %bot.id, "aviso sin turno");
            return Ok(None);
        };
        tokio::spawn(self.clone().run_turn(Box::new(TurnJob {
            bot: bot.clone(),
            channel,
            prompt,
            reply_id,
            origin,
        })));
        Ok(Some(reply_id))
    }
}

pub(super) async fn forge_call<T>(
    what: &str,
    f: impl Future<Output = omabot_forge::Result<T>>,
) -> Result<T, String> {
    match tokio::time::timeout(FORGE_TIMEOUT, f).await {
        Err(_) => Err(format!("no se pudo {what}: la forja no respondió a tiempo")),
        Ok(Err(e)) => Err(format!("no se pudo {what}: {e}")),
        Ok(Ok(v)) => Ok(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskState::*;
    use omabot_forge::{Account, Mergeability};

    #[tokio::test(start_paused = true)]
    async fn idle_forge_coalesces_pr_changes_and_ignores_tasks_without_a_pr() {
        let hub = Hub::for_tests();
        let task = hub
            .create_task(
                serde_json::from_value(serde_json::json!({
                    "id": TaskId::nil(), "title": "Saludo", "state": "pending",
                    "repo": "equipo/proyecto", "created_at_ms": 1, "updated_at_ms": 1
                }))
                .unwrap(),
            )
            .unwrap();
        assert!(!hub.poll_open_prs(false).await);
        let wake = || tokio::time::timeout(Duration::ZERO, hub.forge_wake.notified());
        assert!(wake().await.is_err());
        hub.update_task(task.id, |t| t.pr_number = Some(7)).unwrap();
        hub.update_task(task.id, |t| t.title.push('!')).unwrap();
        assert!(wake().await.is_ok());
        assert!(wake().await.is_err());
        assert!(hub.poll_open_prs(false).await);
        hub.update_task(task.id, |t| t.state = Cancelled).unwrap();
        assert!(!hub.poll_open_prs(false).await);
    }

    fn pr(state: ResourceState, merged: bool) -> PullRequest {
        PullRequest {
            number: 7,
            title: "x".into(),
            body: None,
            state,
            author: None,
            url: "https://forja.example/equipo/proyecto/pulls/7".into(),
            head: "bot/x".into(),
            head_sha: "cabeza".into(),
            base: "main".into(),
            draft: false,
            merged,
            mergeability: Mergeability::Unknown,
            ci_status: None,
            checks: None,
            skipped_names: None,
            skipped_names_truncated: None,
            test_report: None,
            updated_at: None,
            behind: None,
        }
    }

    fn review(id: u64, who: &str, action: ReviewAction, commit: Option<&str>) -> Review {
        Review {
            id,
            action,
            author: Some(Account { login: who.into() }),
            body: None,
            url: String::new(),
            commit_id: commit.map(Into::into),
        }
    }

    #[test]
    fn merged_closed_and_changes_requested() {
        let open = pr(ResourceState::Open, false);
        let merged = pr(ResourceState::Closed, true);
        let closed = pr(ResourceState::Closed, false);
        let asks = [review(1, "rev", ReviewAction::RequestChanges, None)];
        for s in [
            PrOpen,
            InReview,
            AwaitingMerge,
            ChangesRequested,
            InProgress,
        ] {
            assert_eq!(target_state(s, &merged, &[]), Some(Merged), "{s:?}");
            assert_eq!(target_state(s, &closed, &[]), Some(Cancelled), "{s:?}");
        }
        assert_eq!(target_state(PrOpen, &open, &[]), None);
        assert_eq!(target_state(PrOpen, &open, &asks), Some(ChangesRequested));
        assert_eq!(
            target_state(AwaitingMerge, &open, &asks),
            Some(ChangesRequested)
        );
        // Ya en cambios pedidos o trabajando en ellos: nada.
        assert_eq!(target_state(ChangesRequested, &open, &asks), None);
        assert_eq!(target_state(InProgress, &open, &asks), None);
        // Cerradas o fallidas no se tocan.
        assert_eq!(target_state(Merged, &merged, &[]), None);
        assert_eq!(target_state(Failed, &merged, &[]), None);
    }

    #[test]
    fn only_current_change_requests_count() {
        let open = pr(ResourceState::Open, false);
        let r = |id, who, a, c| review(id, who, a, c);
        use ReviewAction::*;
        // Pidió cambios y luego aprobó: no hay cambios pedidos.
        assert!(!changes_requested(
            &open,
            &[r(1, "a", RequestChanges, None), r(2, "a", Approve, None)]
        ));
        // Un comentario posterior no borra la petición.
        assert!(changes_requested(
            &open,
            &[r(1, "a", RequestChanges, None), r(2, "a", Comment, None)]
        ));
        // Otro revisor aprueba, pero el primero sigue pidiendo cambios.
        assert!(changes_requested(
            &open,
            &[r(2, "b", Approve, None), r(1, "a", RequestChanges, None)]
        ));
        // Sobre una cabecera anterior ya no vale; sobre la actual, sí.
        assert!(!changes_requested(
            &open,
            &[r(1, "a", RequestChanges, Some("vieja"))]
        ));
        assert!(changes_requested(
            &open,
            &[r(1, "a", RequestChanges, Some("cabeza"))]
        ));
    }

    #[test]
    fn steps_go_through_a_valid_middle_state() {
        assert_eq!(steps(PrOpen, Merged), Some(vec![Merged]));
        assert_eq!(
            steps(ChangesRequested, Merged),
            Some(vec![InReview, Merged])
        );
        assert_eq!(steps(InProgress, Merged), Some(vec![PrOpen, Merged]));
        assert_eq!(steps(InProgress, Cancelled), Some(vec![Cancelled]));
        assert_eq!(steps(Pending, Merged), None);
    }
}
