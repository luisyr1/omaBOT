//! Ciclo de vida de los worktrees de tarea (#49, #312).
//!
//! - `task_start` ([`Hub::start_task`]): lee `.omabot/worktree.toml` de la copia principal
//!   (ver `crate::wtsetup`), pide aprobación si hace falta, crea el worktree, copia los ficheros
//!   incluidos y corre el setup. Si el setup falla, la tarea **no** se entrega: sigue en su
//!   estado, sin worktree apuntado, y el error vuelve a quien llamó (y al Coordinador).
//! - Al cerrar una tarea ([`Hub::cleanup_task_worktree`]), se retira si el plazo es cero y no
//!   hay trabajo pendiente. Si se conserva por retención, solo se intenta liberar su target.
//! - Limpieza ([`Hub::prune_worktrees`], `omabot worktrees prune`, y cada
//!   `OMABOT_WORKTREE_PRUNE_HOURS` horas): ver [`decide`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    Bot, Event, PruneAction, PruneKind, QuestionId, QuestionState, Task, TaskId, TaskState,
    Urgency, WorktreeInfo, now_ms,
};

use super::{AskOptions, AskOutcome, Failure, Hub, bad, expand_home, lock, not_found};
use crate::worktrees::{self, Created, Inspection};
use crate::wtsetup::{self, RepoConfig};

/// Días que se conservan los worktrees de tareas cerradas (`merged`, `cancelled`).
pub(crate) const ENV_KEEP_DAYS: &str = "OMABOT_WORKTREE_KEEP_DAYS";
/// Días que se conservan los de tareas fallidas y los huérfanos, para inspeccionarlos.
pub(crate) const ENV_FAILED_DAYS: &str = "OMABOT_WORKTREE_FAILED_DAYS";
/// Cada cuántas horas se limpia sola (0: nunca).
pub(crate) const ENV_PRUNE_HOURS: &str = "OMABOT_WORKTREE_PRUNE_HOURS";
pub(crate) const DEFAULT_FAILED_DAYS: u32 = 14;
pub(crate) const DEFAULT_PRUNE_HOURS: u64 = 24;
/// Cuánto espera `task_start` la aprobación del setup antes de devolver «pendiente».
const APPROVAL_WAIT: Duration = Duration::from_secs(120);
const APPROVE: &str = "Aprobar";
const DENY: &str = "No";
/// Directorio de los parches archivados, en el de datos.
pub(crate) const ARCHIVE_DIR: &str = "worktree-archive";
const DAY_MS: i64 = 24 * 3600 * 1000;

/// Política de limpieza.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Policy {
    pub keep_days: u32,
    pub failed_days: u32,
    pub prune_every: Option<Duration>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            keep_days: 0,
            failed_days: DEFAULT_FAILED_DAYS,
            prune_every: Some(Duration::from_secs(DEFAULT_PRUNE_HOURS * 3600)),
        }
    }
}

impl Policy {
    pub(crate) fn from_env() -> Self {
        let num = |name: &str| -> Option<u64> {
            let v = std::env::var(name).ok()?;
            match v.trim().parse::<u64>() {
                Ok(n) => Some(n),
                Err(_) => {
                    tracing::warn!("{name}: se esperaba un entero; se usa el valor por defecto");
                    None
                }
            }
        };
        let d = Self::default();
        let days =
            |name: &str, default: u32| num(name).map_or(default, |n| n.min(u32::MAX as u64) as u32);
        Self {
            keep_days: days(ENV_KEEP_DAYS, d.keep_days),
            failed_days: days(ENV_FAILED_DAYS, d.failed_days),
            prune_every: match num(ENV_PRUNE_HOURS) {
                Some(0) => None,
                Some(h) => Some(Duration::from_secs(h.min(24 * 365) * 3600)),
                None => d.prune_every,
            },
        }
    }
}

/// Estado del hub para los worktrees.
pub(crate) struct WorktreeState {
    pub(crate) policy: Mutex<Policy>,
    /// Preguntas de aprobación de setup sin respuesta, por huella: si `task_start` se cansa
    /// de esperar, la siguiente llamada mira cómo acabó en lugar de preguntar otra vez.
    questions: Mutex<HashMap<String, QuestionId>>,
}

impl WorktreeState {
    pub(crate) fn from_env() -> Self {
        Self {
            policy: Mutex::new(Policy::from_env()),
            questions: Mutex::new(HashMap::new()),
        }
    }
}

fn worktree_idle(wt: &Path, proc_root: &Path) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    {
        let wt = wt.canonicalize().map_err(|e| e.to_string())?;
        crate::check_target::worktree_busy(proc_root, &wt)
            .map(|busy| !busy)
            .map_err(|e| format!("no se pudo comprobar si el worktree está en uso: {e}"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (wt, proc_root);
        Ok(true)
    }
}

#[cfg(target_os = "linux")]
fn clean_idle_target(root: &Path, id: TaskId, wt: &Path, proc_root: &Path) -> Result<bool, String> {
    let mut is_idle = false;
    let unlocked = crate::check_target::clean_if(root, id, || {
        is_idle = worktree_idle(wt, proc_root)?;
        Ok(is_idle && worktrees::generated_target_allowed(wt))
    })
    .map_err(|e| format!("no se pudo limpiar el target del worktree: {e}"))?;
    Ok(is_idle && unlocked)
}

/// La tarea de una carpeta de trabajo: su nombre es el id.
fn task_of(path: &Path) -> Option<TaskId> {
    path.file_name()?.to_str()?.parse().ok()
}

/// Qué hacer con un worktree según la política (ver la documentación del módulo).
///
/// - Tarea activa (ni cerrada ni fallida) o no es un worktree de git: se conserva.
/// - `merged`/`cancelled`: tras `keep_days`; si aún tiene trabajo (cambios sin confirmar o
///   commits sin empujar), tras el mayor de `keep_days` y `failed_days`.
/// - `failed` y huérfanos (sin tarea): tras `failed_days`.
/// - Con cambios sin confirmar, se archivan antes ([`PruneKind::Archive`]); los commits sin
///   empujar se quedan en su rama, que no se borra.
///
/// La edad cuenta desde el último cambio de la tarea o, sin tarea, del índice de git.
pub(crate) fn decide(
    task: Option<&Task>,
    insp: &Inspection,
    policy: Policy,
    now_ms: i64,
) -> (PruneKind, String, i64) {
    let last = task
        .map(|t| t.updated_at_ms)
        .or(insp.modified_ms)
        .unwrap_or(now_ms);
    if !insp.is_worktree {
        return (
            PruneKind::Keep,
            "no es un worktree de git: revísalo a mano".into(),
            last,
        );
    }
    let has_work = insp.dirty > 0 || insp.unpushed > 0;
    let (what, days) = match task.map(|t| t.state) {
        Some(TaskState::Merged | TaskState::Cancelled) => {
            let state = task.map(|t| t.state.label()).unwrap_or_default();
            let days = if has_work {
                policy.keep_days.max(policy.failed_days)
            } else {
                policy.keep_days
            };
            (format!("tarea {state}"), days)
        }
        Some(TaskState::Failed) => ("tarea fallida".to_owned(), policy.failed_days),
        Some(state) => {
            return (
                PruneKind::Keep,
                format!("tarea activa ({})", state.label()),
                last,
            );
        }
        None => ("sin tarea".to_owned(), policy.failed_days),
    };
    let age_days = (now_ms - last).max(0) / DAY_MS;
    if now_ms - last < i64::from(days) * DAY_MS {
        return (
            PruneKind::Keep,
            format!("{what}: se conserva {days} días y lleva {age_days}"),
            last,
        );
    }
    let mut reason = format!("{what} hace {age_days} días");
    let kind = if insp.dirty > 0 {
        reason.push_str(&format!(
            "; {} ficheros sin confirmar se archivan como parche",
            insp.dirty
        ));
        PruneKind::Archive
    } else {
        PruneKind::Remove
    };
    if insp.unpushed > 0 {
        reason.push_str(&format!(
            "; la rama se conserva ({} commits sin empujar)",
            insp.unpushed
        ));
    }
    (kind, reason, last)
}

fn is_yes(answer: &str) -> bool {
    matches!(
        answer.trim().to_lowercase().as_str(),
        "aprobar" | "apruebo" | "sí" | "si" | "yes" | "ok"
    )
}

impl Hub {
    /// Directorio de los worktrees de tarea.
    pub(crate) fn worktrees_root(&self) -> PathBuf {
        self.config.data_dir.join("worktrees")
    }

    /// Política de limpieza vigente.
    pub(crate) fn worktree_policy(&self) -> Policy {
        *lock(&self.worktrees.policy)
    }

    /// `task_start`: crea el worktree de la tarea (rama `bot/<id>-<slug>` desde `base`) con la
    /// preparación del repositorio, lo apunta en la tarea y la pasa a `in_progress` si venía de
    /// `pending`, `assigned` o `changes_requested`. Desde entonces, los turnos del bot asignado
    /// corren en él. `asker`: quien llama (a quien se pregunta si hay que aprobar el setup).
    pub(crate) async fn start_task(
        self: &Arc<Self>,
        id: TaskId,
        repo_path: String,
        base: Option<String>,
        asker: Option<&Bot>,
    ) -> Result<(Task, Created), Failure> {
        let task = self
            .dbx(|s| s.get_task(id))?
            .ok_or_else(|| not_found(format!("no existe la tarea {id}")))?;
        if task.state.is_terminal() || task.state == TaskState::Failed {
            return Err(bad(format!("la tarea está {}", task.state.label())));
        }
        if task.assigned_bot_id.is_none() {
            return Err(bad(
                "la tarea no tiene bot asignado: asígnala con task_update antes de empezarla",
            ));
        }
        let repo = PathBuf::from(expand_home(repo_path)?);
        // Crear el worktree escribe en el `.git` del repositorio.
        if let Some(why) = crate::service_view::read_only_problem(&repo) {
            return Err(bad(why));
        }
        // La configuración sale de la copia principal, no de la rama del bot.
        let (top, cfg) = tokio::task::spawn_blocking(move || {
            let top = worktrees::toplevel(&repo)?;
            let cfg = RepoConfig::load(&top)?;
            Ok::<_, String>((top, cfg))
        })
        .await
        .map_err(|e| (omabot_proto::ErrorCode::Internal, e.to_string()))?
        .map_err(bad)?;
        let validation_base = base.clone();
        tokio::task::spawn_blocking({
            let top = top.clone();
            move || worktrees::validate_origin_base(&top, validation_base.as_deref())
        })
        .await
        .map_err(|e| (omabot_proto::ErrorCode::Internal, e.to_string()))?
        .map_err(bad)?;
        if let Some(cfg) = cfg.as_ref().filter(|c| c.needs_approval()) {
            self.ensure_setup_approved(&top, cfg, asker).await?;
        }

        let root = self.worktrees_root();
        let title = task.title.clone();
        let (repo_top, cfg2) = (top.clone(), cfg.clone());
        let mut created = tokio::task::spawn_blocking(move || {
            let names: Vec<String> = match cfg2.as_ref().and_then(|c| c.reflink.clone()) {
                Some(n) => n,
                None => worktrees::CACHE_DIRS
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            };
            let mut created =
                worktrees::create_with(&root, &repo_top, id, &title, base.as_deref(), &names)?;
            if let Some(cfg) = &cfg2 {
                created.includes = wtsetup::copy_includes(&repo_top, &created.path, cfg);
            }
            Ok::<_, String>(created)
        })
        .await
        .map_err(|e| (omabot_proto::ErrorCode::Internal, e.to_string()))?
        .map_err(bad)?;

        if let Some((cfg, setup)) = cfg.as_ref().and_then(|c| Some((c, c.setup.clone()?))) {
            let mut result = self
                .run_task_setup(&task, &top, &created, cfg, &setup)
                .await?;
            let ok = result.ok;
            // El resultado llega al modelo: sin secretos.
            result.output = self.redact(&result.output);
            let output = result.output.clone();
            created.setup = Some(result);
            if !ok {
                let message = format!(
                    "El setup de {} ({}) ha fallado en el worktree {} de la tarea «{}»: la \
                     tarea no se entrega al bot. Corrige el setup o el entorno y vuelve a \
                     llamar a task_start (reutiliza el worktree y repite el setup).\n\nFinal \
                     de la salida:\n```\n{output}\n```",
                    top.display(),
                    wtsetup::CONFIG_FILE,
                    created.path.display(),
                    task.title,
                );
                self.record_error(task.assigned_bot_id, None, Some(id), &message);
                self.notify_front_unless(asker, id, &message);
                return Err(bad(message));
            }
        }

        let origin = worktrees::task_main_checkout(
            &created.path,
            Some(&top),
            worktrees::checkout_query_deadline(),
        )
        .await;
        if let Some(origin) = origin {
            self.dbx(|s| s.put_setting(&Self::task_checkout_key(id), &origin.to_string_lossy()))?;
        }
        let path = created.path.to_string_lossy().into_owned();
        let branch = created.branch.clone();
        let task = self.update_task(id, |t| {
            t.worktree_path = Some(path);
            t.branch = Some(branch);
            if matches!(
                t.state,
                TaskState::Pending | TaskState::Assigned | TaskState::ChangesRequested
            ) {
                t.state = TaskState::InProgress;
            }
        })?;
        tracing::info!(task = %id, path = %created.path.display(), "worktree de tarea listo");
        Ok((task, created))
    }

    /// Avisa al bot principal salvo que sea `asker` (que ya lo ve en su resultado).
    fn notify_front_unless(self: &Arc<Self>, asker: Option<&Bot>, task: TaskId, text: &str) {
        let front = self.db(|s| s.front_bot()).ok().flatten();
        if let Some(front) = front.filter(|f| asker.is_none_or(|a| a.id != f.id))
            && let Err(e) = self.post_task_notice(
                &front,
                text.to_owned(),
                false,
                omabot_proto::TurnOrigin::System,
                None,
                self.notice_scope(front.id, task),
            )
        {
            tracing::warn!(bot = %front.id, "no se pudo avisar al Coordinador: {e}");
        }
    }

    /// Corre el setup si no está hecho con esta huella y lo apunta en la línea de tiempo del
    /// bot asignado (como la herramienta `worktree_setup`).
    async fn run_task_setup(
        &self,
        task: &Task,
        repo: &Path,
        created: &Created,
        cfg: &RepoConfig,
        setup: &str,
    ) -> Result<wtsetup::SetupResult, Failure> {
        let hash = cfg.setup_hash().unwrap_or_default();
        let wt = created.path.clone();
        let h = hash.clone();
        let done = tokio::task::spawn_blocking(move || wtsetup::setup_done(&wt, &h))
            .await
            .unwrap_or(false);
        if done {
            return Ok(wtsetup::SetupResult {
                ran: false,
                ok: true,
                code: None,
                timed_out: false,
                millis: 0,
                output: String::new(),
            });
        }
        tracing::info!(task = %task.id, "setup del worktree");
        let run_id = task.id.to_string();
        let tag = self.process_tag(
            task.assigned_bot_id,
            omabot_proto::ProcessKind::Setup,
            &run_id,
        );
        let _run = self.track_process_run(&run_id);
        let result = wtsetup::run_setup(
            setup,
            repo,
            &created.path,
            task.id,
            cfg.setup_timeout,
            &[tag],
        )
        .await
        .map_err(bad)?;
        self.record_setup(task, setup, &result);
        if result.ok {
            let wt = created.path.clone();
            if let Err(e) =
                tokio::task::spawn_blocking(move || wtsetup::mark_setup_done(&wt, &hash))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            {
                tracing::warn!(task = %task.id, "no se pudo apuntar el setup hecho: {e}");
            }
        }
        Ok(result)
    }

    /// Comprueba (o pide) la aprobación del setup de `repo`. Error si no está aprobado.
    async fn ensure_setup_approved(
        self: &Arc<Self>,
        repo: &Path,
        cfg: &RepoConfig,
        asker: Option<&Bot>,
    ) -> Result<(), Failure> {
        let hash = cfg.approval_hash(repo);
        let data_dir = self.config.data_dir.clone();
        if wtsetup::is_approved(&data_dir, &hash) {
            return Ok(());
        }
        let save = || {
            wtsetup::approve(&data_dir, &hash, repo, now_ms())
                .map_err(|e| bad(format!("no se pudo guardar la aprobación del setup: {e}")))
        };
        // ¿Ya se preguntó y la persona respondió después de que task_start dejara de esperar?
        let pending = lock(&self.worktrees.questions).get(&hash).copied();
        if let Some(qid) = pending {
            match self.question(qid)? {
                Some(q) if q.state == QuestionState::Pending => {
                    return Err(bad(format!(
                        "el setup de {} sigue pendiente de aprobación (pregunta {qid}): vuelve a \
                         llamar a task_start cuando la persona responda",
                        repo.display()
                    )));
                }
                Some(q) => {
                    lock(&self.worktrees.questions).remove(&hash);
                    let answer = q.answer.unwrap_or_default();
                    if q.state == QuestionState::Answered && is_yes(&answer) {
                        return save();
                    }
                    return Err(bad(format!(
                        "la persona no ha aprobado el setup de {} («{answer}»): no se crea el \
                         worktree",
                        repo.display()
                    )));
                }
                None => {
                    lock(&self.worktrees.questions).remove(&hash);
                }
            }
        }
        let Some(asker) = asker else {
            return Err(bad(format!(
                "el setup de {} necesita la aprobación de la persona",
                repo.display()
            )));
        };
        let mut text = format!(
            "{} va a preparar un worktree de {} y el repositorio pide, en {}:",
            asker.name,
            repo.display(),
            wtsetup::CONFIG_FILE
        );
        if let Some(setup) = &cfg.setup {
            text.push_str(&format!(
                "\n\nEjecutar este setup (bash, en el worktree, plazo {} s):\n```\n{setup}\n```",
                cfg.setup_timeout.as_secs()
            ));
        }
        if !cfg.include_secrets.is_empty() {
            text.push_str(&format!(
                "\n\nCopiar al worktree estos ficheros con secretos, que el bot podrá leer: {}",
                cfg.include_secrets.join(", ")
            ));
        }
        text.push_str(
            "\n\n¿Lo apruebas? Se recuerda para este repositorio mientras no cambie el fichero.",
        );
        let text = self.redact(&text);
        let (q, outcome) = self
            .ask_human(
                asker,
                text,
                vec![APPROVE.into(), DENY.into()],
                Urgency::Normal,
                APPROVAL_WAIT,
                AskOptions {
                    on_expiry: Some(DENY.into()),
                    source: Some(super::attention::SOURCE_WORKTREE_SETUP),
                    ..AskOptions::default()
                },
            )
            .await?;
        match outcome {
            AskOutcome::Answered(a) | AskOutcome::Granted { answer: a, .. } if is_yes(&a) => save(),
            AskOutcome::Pending => {
                lock(&self.worktrees.questions).insert(hash, q.id);
                Err(bad(format!(
                    "el setup de {} espera la aprobación de la persona (pregunta {}): no se ha \
                     creado el worktree. Cuando te llegue la respuesta, vuelve a llamar a \
                     task_start",
                    repo.display(),
                    q.id
                )))
            }
            AskOutcome::Answered(a)
            | AskOutcome::Expired(a)
            | AskOutcome::Granted { answer: a, .. } => Err(bad(format!(
                "la persona no ha aprobado el setup de {} («{a}»): no se crea el worktree",
                repo.display()
            ))),
        }
    }

    /// Con retención a cero conserva la retirada histórica. Si hay retención,
    /// solo libera la caché, sin retirar el worktree en esa rama.
    pub(crate) fn cleanup_task_worktree(
        self: &Arc<Self>,
        task: &Task,
    ) -> Option<tokio::task::JoinHandle<()>> {
        if !task.state.is_terminal() {
            return None;
        }
        let path = task.worktree_path.clone()?;
        let keep = self.worktree_policy().keep_days;
        let branch = task.branch.clone();
        let hub = self.clone();
        let (title, bot_id, task_id) = (task.title.clone(), task.assigned_bot_id, task.id);
        Some(tokio::spawn(async move {
            // task_check puede descubrir el cierre desde el propio turno del bot.
            // Dale tiempo a salir sin reservar los huecos de compilación mientras espera.
            let slot = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    if !bot_id.is_some_and(|id| hub.bot_busy(id)) {
                        let slot = hub.check_queue.cleanup_slot().await?;
                        if !bot_id.is_some_and(|id| hub.bot_busy(id)) {
                            return Some(slot);
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await;
            let Ok(Some(_slot)) = slot else {
                tracing::info!(task = %task_id, "limpieza aplazada: el worktree aún puede estar en uso");
                return;
            };
            if !hub
                .db(|s| s.get_task(task_id))
                .ok()
                .flatten()
                .is_some_and(|t| {
                    t.state.is_terminal()
                        && t.worktree_path.as_deref() == Some(path.as_str())
                        && !t.assigned_bot_id.is_some_and(|id| hub.bot_busy(id))
                })
            {
                return;
            }
            let root = hub.worktrees_root();
            let p = PathBuf::from(&path);
            let result = tokio::task::spawn_blocking(move || {
                let Some(wt) = worktrees::checked_task_worktree(&root, task_id, &p) else {
                    return Ok(worktrees::Cleanup::Missing);
                };
                if keep > 0 {
                    #[cfg(target_os = "linux")]
                    if !clean_idle_target(&root, task_id, &wt, Path::new("/proc"))? {
                        tracing::info!(task = %task_id, "limpieza de target aplazada: está en uso");
                    }
                    return Ok(worktrees::Cleanup::Missing);
                }
                if !worktree_idle(&wt, Path::new("/proc"))? {
                    tracing::info!(task = %task_id, "retirada aplazada: el worktree está en uso");
                    return Ok(worktrees::Cleanup::Missing);
                }
                worktrees::cleanup(&wt, branch.as_deref())
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            let warning = match result {
                Ok(worktrees::Cleanup::Removed) => {
                    tracing::info!(%path, "worktree de tarea eliminado");
                    return;
                }
                Ok(worktrees::Cleanup::Missing) => return,
                Ok(worktrees::Cleanup::Kept { reason }) | Err(reason) => reason,
            };
            tracing::warn!(%path, "worktree conservado: {warning}");
            let message = hub.record_error(
                bot_id,
                None,
                Some(task_id),
                &format!(
                    "Se conserva el worktree de la tarea «{title}» en {path}: {warning}. La \
                     limpieza (omabot worktrees prune) lo archivará cuando pase el plazo."
                ),
            );
            hub.emit(Event::Error {
                message,
                bot_id,
                message_id: None,
                task_id: Some(task_id),
            });
        }))
    }

    /// Mira cada directorio de `<datos>/worktrees` con su tarea y la decisión de la política.
    pub(super) async fn scan_worktrees(
        &self,
        policy: Policy,
    ) -> Result<Vec<(WorktreeInfo, Option<Task>)>, Failure> {
        let root = self.worktrees_root();
        let failed = |e: tokio::task::JoinError| (omabot_proto::ErrorCode::Internal, e.to_string());
        let dirs = tokio::task::spawn_blocking(move || {
            let Ok(entries) = std::fs::read_dir(&root) else {
                return Vec::new();
            };
            entries
                .flatten()
                .filter(|e| {
                    e.file_name() != crate::checkpoints::DIR
                        && e.file_type().is_ok_and(|t| t.is_dir())
                })
                .map(|e| e.path())
                .collect()
        })
        .await
        .map_err(failed)?;
        // Las tareas, antes de inspeccionar: si una se cierra mientras tanto, se decide con el
        // estado anterior y su carpeta espera a la vuelta siguiente.
        let mut tasks: HashMap<TaskId, Task> = HashMap::new();
        for id in dirs.iter().filter_map(|path| task_of(path)) {
            if let Some(mut task) = self.dbx(|s| s.get_task(id))? {
                self.check_queue.annotate(&mut task);
                tasks.insert(id, task);
            }
        }
        let dirs = tokio::task::spawn_blocking(move || {
            dirs.into_iter()
                .map(|path| {
                    let insp = worktrees::inspect(&path);
                    (path, insp)
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(failed)?;
        let now = now_ms();
        let mut out: Vec<_> = dirs
            .into_iter()
            .map(|(path, insp)| {
                let task = task_of(&path).and_then(|id| tasks.get(&id)).cloned();
                let (prune, prune_reason, last) = decide(task.as_ref(), &insp, policy, now);
                let info = WorktreeInfo {
                    path: path.to_string_lossy().into_owned(),
                    task_id: task.as_ref().map(|t| t.id),
                    task_state: task.as_ref().map(|t| t.state),
                    title: task.as_ref().map(|t| t.title.clone()),
                    bot_id: task.as_ref().and_then(|t| t.assigned_bot_id),
                    branch: insp.branch.clone(),
                    size_bytes: insp.size_bytes,
                    dirty: insp.dirty,
                    unpushed: insp.unpushed,
                    last_activity_ms: last,
                    prune,
                    prune_reason,
                };
                (info, task)
            })
            .collect();
        out.sort_by_key(|(i, _)| std::cmp::Reverse(i.last_activity_ms));
        Ok(out)
    }

    /// `list_worktrees`.
    pub(crate) async fn list_worktrees(&self) -> Result<Vec<WorktreeInfo>, Failure> {
        let policy = self.worktree_policy();
        Ok(self
            .scan_worktrees(policy)
            .await?
            .into_iter()
            .map(|(i, _)| i)
            .collect())
    }

    /// `prune_worktrees`: aplica (o simula, con `dry_run`) la política, con `keep_days` y
    /// `failed_days` cambiados solo para esta pasada.
    pub(crate) async fn prune_worktrees(
        &self,
        dry_run: bool,
        keep_days: Option<u32>,
        failed_days: Option<u32>,
    ) -> Result<Vec<PruneAction>, Failure> {
        let mut policy = self.worktree_policy();
        policy.keep_days = keep_days.unwrap_or(policy.keep_days);
        policy.failed_days = failed_days.unwrap_or(policy.failed_days);
        let archive_dir = self.config.data_dir.join(ARCHIVE_DIR);
        let mut actions = Vec::new();
        for (info, task) in self.scan_worktrees(policy).await? {
            let mut action = PruneAction {
                path: info.path.clone(),
                task_id: info.task_id,
                branch: info.branch.clone(),
                action: info.prune,
                reason: info.prune_reason.clone(),
                size_bytes: info.size_bytes,
                archive_path: None,
                branch_kept: info.unpushed > 0 && info.prune != PruneKind::Keep,
                error: None,
            };
            let remove_worktree = info.prune != PruneKind::Keep;
            let retained_target = cfg!(target_os = "linux")
                && !remove_worktree
                && info.branch.is_some()
                && task.as_ref().is_some_and(|t| {
                    t.state == TaskState::Failed || (policy.keep_days > 0 && t.state.is_terminal())
                })
                && Path::new(&info.path).join("target").exists();
            if !dry_run && (remove_worktree || retained_target) {
                let Some(_slot) = self.check_queue.cleanup_slot().await else {
                    continue;
                };
                if let Some(task) = &task {
                    let current = self.dbx(|s| s.get_task(task.id))?;
                    if !current.is_some_and(|t| {
                        t.state == task.state
                            && t.updated_at_ms == task.updated_at_ms
                            && t.worktree_path == task.worktree_path
                            && !t.assigned_bot_id.is_some_and(|id| self.bot_busy(id))
                    }) {
                        action.action = PruneKind::Keep;
                        action.reason = "la tarea cambió o el bot aún está en un turno".into();
                        actions.push(action);
                        continue;
                    }
                }
                let (path, dir) = (PathBuf::from(&info.path), archive_dir.clone());
                let root = self.worktrees_root();
                let now = now_ms();
                let done = tokio::task::spawn_blocking(move || {
                    let wt = if let Some(task) = &task {
                        worktrees::checked_task_worktree(&root, task.id, &path)
                            .ok_or("no se pudo comprobar el worktree de la tarea")?
                    } else {
                        path
                    };
                    if !remove_worktree {
                        #[cfg(target_os = "linux")]
                        if let Some(task) = task {
                            clean_idle_target(&root, task.id, &wt, Path::new("/proc"))?;
                        }
                        return Ok(None);
                    }
                    if !worktree_idle(&wt, Path::new("/proc"))? {
                        return Ok(None);
                    }
                    worktrees::archive_and_remove(&wt, &dir, now).map(Some)
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
                match done {
                    Ok(Some(a)) => {
                        tracing::info!(path = %info.path, archive = ?a.patch, branch_kept = a.branch_kept,
                            "worktree limpiado");
                        action.archive_path = a.patch.map(|p| p.to_string_lossy().into_owned());
                        action.branch_kept = a.branch_kept;
                    }
                    Ok(None) if remove_worktree => {
                        action.action = PruneKind::Keep;
                        action.reason = "el worktree aún está en uso".into();
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!(path = %info.path, "no se pudo limpiar el worktree: {e}");
                        action.error = Some(e);
                    }
                }
            }
            actions.push(action);
        }
        Ok(actions)
    }

    /// Lanza la limpieza periódica si está activada (`OMABOT_WORKTREE_PRUNE_HOURS` > 0). La
    /// primera pasada es tras el primer intervalo, no al arrancar.
    pub(crate) fn spawn_worktree_prune(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        let every = self.worktree_policy().prune_every?;
        let hub = self.clone();
        Some(tokio::spawn(async move {
            let start = tokio::time::Instant::now() + every;
            let mut tick = tokio::time::interval_at(start, every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                match hub.prune_worktrees(false, None, None).await {
                    Ok(actions) => {
                        let done = actions
                            .iter()
                            .filter(|a| a.action != PruneKind::Keep && a.error.is_none())
                            .count();
                        if done > 0 {
                            tracing::info!(n = done, "limpieza de worktrees");
                        }
                    }
                    Err((_, e)) => tracing::warn!("limpieza de worktrees: {e}"),
                }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{err_result, ok_result};
    use crate::worktrees::tests::{Repo, git_in};

    #[cfg(target_os = "linux")]
    #[test]
    fn target_cleanup_defers_for_busy_or_unreadable_process_table() {
        use std::{fs, os::unix::fs::symlink};

        let repo = Repo::new();
        let root = tempfile::tempdir().unwrap();
        let proc = tempfile::tempdir().unwrap();
        let id = TaskId::now_v7();
        let wt = worktrees::create(root.path(), repo.path(), id, "Prueba", None)
            .unwrap()
            .path;
        fs::create_dir_all(wt.join("target")).unwrap();
        fs::write(wt.join("target/CACHEDIR.TAG"), "marca ficticia").unwrap();
        let process = proc.path().join("42");
        fs::create_dir(&process).unwrap();
        symlink(&wt, process.join("cwd")).unwrap();
        assert!(!clean_idle_target(root.path(), id, &wt, proc.path()).unwrap());
        assert!(wt.join("target/CACHEDIR.TAG").is_file());
        assert!(clean_idle_target(root.path(), id, &wt, &proc.path().join("ausente")).is_err());
        assert!(wt.join("target/CACHEDIR.TAG").is_file());
        fs::remove_file(process.join("cwd")).unwrap();
        assert!(clean_idle_target(root.path(), id, &wt, proc.path()).unwrap());
        assert!(!wt.join("target").exists());
        assert!(repo.path().join("target/debug/cache.bin").is_file());
    }
    use omabot_proto::{Reply, Request};
    use serde_json::{Value, json};

    fn task(state: TaskState, updated_at_ms: i64) -> Task {
        Task {
            id: TaskId::now_v7(),
            title: "Tarea".into(),
            description: None,
            state,
            repo: None,
            issue_number: None,
            assigned_bot_id: None,
            branch: None,
            worktree_path: None,
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 0,
            updated_at_ms,
            waiting_for_check: None,
            note: None,
        }
    }

    #[test]
    fn policy_decisions() {
        let policy = Policy {
            keep_days: 2,
            failed_days: 10,
            prune_every: None,
        };
        let now = 100 * DAY_MS;
        let clean = Inspection {
            is_worktree: true,
            branch: Some("bot/x".into()),
            ..Inspection::default()
        };
        let dirty = Inspection {
            dirty: 3,
            ..clean.clone()
        };
        let unpushed = Inspection {
            unpushed: 2,
            ..clean.clone()
        };
        let kind = |t: Option<&Task>, i: &Inspection| decide(t, i, policy, now).0;
        let ago = |days: i64| now - days * DAY_MS;

        // Activa: nunca.
        let active = task(TaskState::InProgress, ago(500));
        assert_eq!(kind(Some(&active), &dirty), PruneKind::Keep);
        // Cerrada y limpia: tras keep_days.
        let merged = task(TaskState::Merged, ago(1));
        assert_eq!(kind(Some(&merged), &clean), PruneKind::Keep);
        let merged = task(TaskState::Merged, ago(3));
        assert_eq!(kind(Some(&merged), &clean), PruneKind::Remove);
        // Cerrada con trabajo: el plazo de inspección.
        assert_eq!(kind(Some(&merged), &dirty), PruneKind::Keep);
        let old = task(TaskState::Cancelled, ago(11));
        assert_eq!(kind(Some(&old), &dirty), PruneKind::Archive);
        let (k, reason, _) = decide(Some(&old), &unpushed, policy, now);
        assert_eq!(k, PruneKind::Remove);
        assert!(reason.contains("la rama se conserva"), "{reason}");
        // Fallida: tras failed_days.
        let failed = task(TaskState::Failed, ago(9));
        assert_eq!(kind(Some(&failed), &clean), PruneKind::Keep);
        let failed = task(TaskState::Failed, ago(10));
        assert_eq!(kind(Some(&failed), &clean), PruneKind::Remove);
        // Huérfano: por la fecha del índice.
        let orphan = Inspection {
            modified_ms: Some(ago(12)),
            ..dirty.clone()
        };
        let (k, reason, last) = decide(None, &orphan, policy, now);
        assert_eq!((k, last), (PruneKind::Archive, ago(12)));
        assert!(reason.starts_with("sin tarea hace 12 días"), "{reason}");
        // No es un worktree: no se toca.
        let not_wt = Inspection::default();
        assert_eq!(kind(None, &not_wt), PruneKind::Keep);
    }

    async fn call(hub: &Arc<Hub>, bot: &Bot, name: &'static str, args: Value) -> (String, Value) {
        ok_result(hub.tools.call_as(hub, bot, name, args).await)
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn closed_worktree_is_removed_by_prune_only_after_it_is_idle() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        hub.test_bot("Dev", &[]);
        let repo = Repo::new();
        let (_, new) = call(
            &hub,
            &coordi,
            "task_create",
            json!({"title": "Cierre ocupado", "assigned_bot": "Dev"}),
        )
        .await;
        let id: TaskId = serde_json::from_value(new["task"]["id"].clone()).unwrap();
        let (_, wt) = hub
            .start_task(id, repo.path().display().to_string(), None, None)
            .await
            .unwrap();
        let marker = wt.path.join("target/CACHEDIR.TAG");
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "marca ficticia").unwrap();
        let mut process = tokio::process::Command::new("sleep")
            .arg("30")
            .current_dir(&wt.path)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let task = hub
            .update_task(id, |t| t.state = TaskState::Cancelled)
            .unwrap();
        hub.cleanup_task_worktree(&task).unwrap().await.unwrap();
        assert!(marker.exists());
        // Incluso con el plazo vencido, la pasada no toca el worktree en uso.
        let actions = hub.prune_worktrees(false, Some(0), Some(0)).await.unwrap();
        assert_eq!(actions[0].action, PruneKind::Keep);
        assert!(marker.exists());
        // Ya libre, se aplica la política de siempre y se retira el worktree.
        process.kill().await.unwrap();
        let actions = hub.prune_worktrees(false, Some(0), Some(0)).await.unwrap();
        assert_eq!(actions[0].action, PruneKind::Remove);
        assert!(actions[0].error.is_none(), "{actions:?}");
        assert!(!wt.path.exists());
    }

    #[tokio::test]
    async fn task_turn_passes_worktree_tmpdir_to_the_engine_and_then_removes_it() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Probador", &[]);
        let repo = Repo::new();
        let mut task = task(TaskState::InProgress, omabot_proto::now_ms());
        task.assigned_bot_id = Some(bot.id);
        let worktree =
            worktrees::create(&hub.worktrees_root(), repo.path(), task.id, "Prueba", None).unwrap();
        task.worktree_path = Some(worktree.path.to_str().unwrap().into());
        task.branch = Some(worktree.branch);
        hub.db(|s| s.insert_task(&task)).unwrap();
        let mut events = hub.subscribe();

        let (reply, after) = hub
            .handle(Request::SendMessage {
                channel: bot.channel_id.unwrap().to_string(),
                text: "/env TMPDIR".into(),
                in_reply_to: None,
                client_id: None,
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        let super::super::After::RunTurn(job) = after else {
            panic!("no se inició el turno")
        };
        let turn = tokio::spawn(hub.clone().run_turn(job));
        let answer = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                match events.recv().await.unwrap() {
                    Event::MessageDone {
                        message_id, text, ..
                    } if message_id == reply_id => break text,
                    Event::Error {
                        message_id: Some(id),
                        message,
                        ..
                    } if id == reply_id => panic!("{message}"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        turn.await.unwrap();
        let path = PathBuf::from(
            answer
                .strip_prefix("TMPDIR vale ")
                .unwrap_or_else(|| panic!("{answer}")),
        );
        assert_eq!(path.parent(), Some(worktree.path.as_path()));
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".omabot-tmp-")
        );
        assert!(!path.exists());
        assert!(worktree.path.is_dir());
    }

    #[tokio::test]
    async fn task_start_runs_the_approved_setup_and_copies_includes() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        hub.test_bot("Dev", &[]);
        let repo = Repo::new();
        std::fs::create_dir_all(repo.path().join(".omabot")).unwrap();
        std::fs::write(
            repo.path().join(".omabot/worktree.toml"),
            "setup = \"echo preparado > preparado.txt; echo salida-del-setup\"\n\
             include = [\"local.toml\", \".env\"]\n",
        )
        .unwrap();
        std::fs::write(repo.path().join("local.toml"), "x = 1\n").unwrap();
        std::fs::write(repo.path().join(".env"), "CLAVE=ficticia\n").unwrap();
        let mut events = hub.subscribe();

        let (_, data) = call(
            &hub,
            &coordi,
            "task_create",
            json!({"title": "Con setup", "assigned_bot": "Dev"}),
        )
        .await;
        let id = data["task"]["id"].clone();
        let start = {
            let (hub, coordi, repo) = (hub.clone(), coordi.clone(), repo.path().to_owned());
            let id = id.clone();
            tokio::spawn(async move {
                hub.tools
                    .call_as(
                        &hub,
                        &coordi,
                        "task_start",
                        json!({"task_id": id, "repo_path": repo}),
                    )
                    .await
            })
        };
        // La primera vez se pregunta a la persona, con el comando.
        let question = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(Event::QuestionAsked { question }) = events.recv().await {
                    return question;
                }
            }
        })
        .await
        .expect("pregunta de aprobación");
        assert!(question.question.contains("echo preparado"), "{question:?}");
        assert_eq!(question.options, [APPROVE, DENY]);
        hub.handle(Request::AnswerQuestion {
            id: question.id,
            answer: APPROVE.into(),
            grant: None,
        })
        .await;
        let (text, data) = ok_result(start.await.unwrap());
        let task: Task = serde_json::from_value(data["task"].clone()).unwrap();
        assert_eq!(task.state, TaskState::InProgress);
        let path = PathBuf::from(task.worktree_path.unwrap());
        assert_eq!(
            std::fs::read_to_string(path.join("preparado.txt")).unwrap(),
            "preparado\n"
        );
        assert!(path.join("local.toml").exists());
        // `.env` parece un secreto y no está en include_secrets: no se copia.
        assert!(!path.join(".env").exists());
        assert_eq!(data["worktree"]["setup"]["ok"], true);
        assert_eq!(data["worktree"]["includes"][1]["copied"], false);
        assert!(
            text.contains("Setup") && text.contains("local.toml"),
            "{text}"
        );
        // Queda en la línea de tiempo del bot asignado.
        let Reply::Timeline { entries, .. } = hub
            .handle(Request::TaskTimeline {
                task_id: task.id,
                limit: None,
                before: None,
            })
            .await
            .0
        else {
            panic!("timeline")
        };
        assert!(
            entries.iter().any(|e| matches!(&e.item,
                omabot_proto::TimelineItem::Tool { tool, result: Some(r), is_error: false, .. }
                    if tool == "worktree_setup" && r.contains("salida-del-setup"))),
            "{entries:?}"
        );

        // Aprobado: otra tarea del mismo repositorio no vuelve a preguntar.
        let (_, data) = call(
            &hub,
            &coordi,
            "task_create",
            json!({"title": "Otra", "assigned_bot": "Dev"}),
        )
        .await;
        let (_, data) = call(
            &hub,
            &coordi,
            "task_start",
            json!({"task_id": data["task"]["id"], "repo_path": repo.path()}),
        )
        .await;
        assert_eq!(data["worktree"]["setup"]["ran"], true);
        // Reutilizado: el setup ya está hecho.
        let (_, data) = call(
            &hub,
            &coordi,
            "task_start",
            json!({"task_id": data["task"]["id"], "repo_path": repo.path()}),
        )
        .await;
        assert_eq!(data["worktree"]["reused"], true);
        assert_eq!(data["worktree"]["setup"]["ran"], false);

        // Si cambia el setup, se vuelve a preguntar; con un «No», no se crea nada.
        std::fs::write(
            repo.path().join(".omabot/worktree.toml"),
            "setup = \"echo otro\"\n",
        )
        .unwrap();
        let (_, data) = call(
            &hub,
            &coordi,
            "task_create",
            json!({"title": "Tercera", "assigned_bot": "Dev"}),
        )
        .await;
        let third: TaskId = serde_json::from_value(data["task"]["id"].clone()).unwrap();
        let start = {
            let (hub, coordi, repo) = (hub.clone(), coordi.clone(), repo.path().to_owned());
            tokio::spawn(async move {
                hub.tools
                    .call_as(
                        &hub,
                        &coordi,
                        "task_start",
                        json!({"task_id": third, "repo_path": repo}),
                    )
                    .await
            })
        };
        let question = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(Event::QuestionAsked { question }) = events.recv().await {
                    return question;
                }
            }
        })
        .await
        .expect("pregunta de aprobación");
        hub.handle(Request::AnswerQuestion {
            id: question.id,
            answer: DENY.into(),
            grant: None,
        })
        .await;
        let e = err_result(start.await.unwrap());
        assert!(e.contains("no ha aprobado"), "{e}");
        assert!(!hub.worktrees_root().join(third.to_string()).exists());
    }

    #[tokio::test]
    async fn failed_setup_does_not_hand_the_task_over() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let dev = hub.test_bot("Dev", &[]);
        let repo = Repo::new();
        std::fs::create_dir_all(repo.path().join(".omabot")).unwrap();
        let cfg = "setup = \"echo instalando; exit 3\"\n";
        std::fs::write(repo.path().join(".omabot/worktree.toml"), cfg).unwrap();
        // Aprobado de antemano.
        let parsed = RepoConfig::parse(cfg).unwrap();
        let top = repo.path().canonicalize().unwrap();
        wtsetup::approve(
            &hub.config.data_dir,
            &parsed.approval_hash(&top),
            &top,
            now_ms(),
        )
        .unwrap();

        let (_, data) = call(
            &hub,
            &coordi,
            "task_create",
            json!({"title": "Setup roto", "assigned_bot": "Dev"}),
        )
        .await;
        let id: TaskId = serde_json::from_value(data["task"]["id"].clone()).unwrap();
        let e = err_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "task_start",
                    json!({"task_id": id, "repo_path": repo.path()}),
                )
                .await,
        );
        assert!(e.contains("setup") && e.contains("instalando"), "{e}");
        let task = hub.dbx(|s| s.get_task(id)).unwrap().unwrap();
        assert_eq!(task.state, TaskState::Assigned);
        assert_eq!(task.worktree_path, None);
        assert_eq!(hub.active_task_with_worktree(dev.id), None);
        // El worktree queda para reintentar (y lo lista la limpieza como de tarea activa).
        let list = hub.list_worktrees().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].task_id, Some(id));
        assert_eq!(list[0].prune, PruneKind::Keep);
    }

    #[tokio::test]
    async fn list_and_prune_archive_dirty_work_and_keep_unpushed_branches() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        hub.test_bot("Dev", &[]);
        let repo = Repo::new();
        let start = |title: &'static str| {
            let (hub, coordi, repo) = (hub.clone(), coordi.clone(), repo.path().to_owned());
            async move {
                let (_, data) = call(
                    &hub,
                    &coordi,
                    "task_create",
                    json!({"title": title, "assigned_bot": "Dev"}),
                )
                .await;
                let (_, data) = call(
                    &hub,
                    &coordi,
                    "task_start",
                    json!({"task_id": data["task"]["id"], "repo_path": repo}),
                )
                .await;
                serde_json::from_value::<Task>(data["task"].clone()).unwrap()
            }
        };
        let active = start("Activa").await;
        let failed = start("Fallida").await;
        let dirty = start("Cancelada a medias").await;
        // Fallida con un commit propio; cancelada con cambios sin confirmar.
        let fpath = PathBuf::from(failed.worktree_path.clone().unwrap());
        std::fs::create_dir_all(fpath.join("target")).unwrap();
        std::fs::write(fpath.join("target/CACHEDIR.TAG"), "marca ficticia").unwrap();
        std::fs::write(fpath.join("nuevo.txt"), "commit propio\n").unwrap();
        git_in(&fpath, &["add", "."]);
        git_in(&fpath, &["commit", "-qm", "propio"]);
        hub.update_task(failed.id, |t| t.state = TaskState::Failed)
            .unwrap();
        let dpath = PathBuf::from(dirty.worktree_path.clone().unwrap());
        std::fs::create_dir_all(dpath.join("target")).unwrap();
        std::fs::write(dpath.join("target/CACHEDIR.TAG"), "marca ficticia").unwrap();
        #[cfg(target_os = "linux")]
        let cache = dpath.join("target");
        std::fs::write(dpath.join("app/main.rs"), "fn main() { /* a medias */ }\n").unwrap();
        std::fs::write(dpath.join("sin-seguimiento.txt"), "nuevo\n").unwrap();
        let cancelled = hub
            .update_task(dirty.id, |t| t.state = TaskState::Cancelled)
            .unwrap();
        // Durante la retención solo se limpia el target.
        lock(&hub.worktrees.policy).keep_days = 7;
        hub.cleanup_task_worktree(&cancelled)
            .unwrap()
            .await
            .unwrap();
        lock(&hub.worktrees.policy).keep_days = 0;
        #[cfg(target_os = "linux")]
        assert!(!cache.exists());
        assert!(dpath.exists());
        assert!(fpath.join("target/CACHEDIR.TAG").exists());
        assert!(repo.path().join("target/debug/cache.bin").exists());

        let list = hub.list_worktrees().await.unwrap();
        assert_eq!(list.len(), 3, "{list:?}");
        let by = |id: TaskId| list.iter().find(|w| w.task_id == Some(id)).unwrap().clone();
        assert_eq!(by(active.id).prune, PruneKind::Keep);
        assert_eq!(by(failed.id).unpushed, 1);
        assert_eq!(by(dirty.id).dirty, 2);
        assert!(by(active.id).size_bytes > 0);
        assert!(by(failed.id).branch.as_deref().unwrap().starts_with("bot/"));

        // Simulacro con plazos a cero: dice qué haría y no toca nada.
        let actions = hub.prune_worktrees(true, Some(0), Some(0)).await.unwrap();
        let act = |actions: &[PruneAction], id: TaskId| {
            actions
                .iter()
                .find(|a| a.task_id == Some(id))
                .unwrap()
                .clone()
        };
        assert_eq!(act(&actions, active.id).action, PruneKind::Keep);
        assert_eq!(act(&actions, failed.id).action, PruneKind::Remove);
        assert!(act(&actions, failed.id).branch_kept);
        assert_eq!(act(&actions, dirty.id).action, PruneKind::Archive);
        assert!(fpath.exists() && dpath.exists());
        // Con la política por defecto (14 días para las fallidas), nada que hacer.
        let actions = hub.prune_worktrees(true, None, None).await.unwrap();
        assert!(
            actions.iter().all(|a| a.action == PruneKind::Keep),
            "{actions:?}"
        );
        #[cfg(target_os = "linux")]
        {
            let actions = hub.prune_worktrees(false, None, None).await.unwrap();
            assert!(actions.iter().all(|a| a.error.is_none()), "{actions:?}");
            assert!(fpath.exists());
            assert!(!fpath.join("target").exists());
        }

        // De verdad.
        let actions = hub.prune_worktrees(false, Some(0), Some(0)).await.unwrap();
        assert!(actions.iter().all(|a| a.error.is_none()), "{actions:?}");
        assert!(!fpath.exists() && !dpath.exists());
        assert!(PathBuf::from(active.worktree_path.unwrap()).exists());
        // La rama con el commit propio sigue; la de la cancelada (sin commits), no.
        let fbranch = failed.branch.unwrap();
        assert_eq!(
            git_in(repo.path(), &["branch", "--list", &fbranch])
                .trim_start_matches(['*', '+', ' ']),
            fbranch
        );
        assert!(git_in(repo.path(), &["branch", "--list", &dirty.branch.unwrap()]).is_empty());
        // El parche archivado se puede aplicar y trae los dos cambios.
        let patch = act(&actions, dirty.id).archive_path.expect("parche");
        assert!(patch.starts_with(&hub.config.data_dir.to_string_lossy().into_owned()));
        let body = std::fs::read_to_string(&patch).unwrap();
        assert!(
            body.contains("a medias") && body.contains("sin-seguimiento.txt"),
            "{body}"
        );
        git_in(repo.path(), &["apply", "--check", &patch]);
    }
}
