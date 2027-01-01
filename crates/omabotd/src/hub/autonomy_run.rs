//! Órdenes que van sin preguntar en modo Autónomo (#1765): solo encerradas en la carpeta de la
//! tarea, con un permiso para cada una. Quien decide si una petición puede venir aquí es el puente
//! del motor; aquí se comprueba lo demás y, ante cualquier duda, se devuelve por qué se pregunta.
//!
//! En la carpeta hay un turno. Mientras una orden encerrada vive, no empieza ninguna edición ni
//! otra orden, ni unos controles; y ella no empieza hasta que el motor da por acabado lo que se
//! permitió antes. Sin eso podría cambiar por un enlace una ruta ya comprobada, y lo que se
//! ejecuta fuera del encierro escribiría en otro sitio.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use omabot_proto::{Approval, BotId, Event, PermissionRule, TimelineItem, ToolSource};

use super::{Hub, TurnId, approval_mode::AUTO_AUDIT, edit_scope::WorktreeApproval, lock, now_ms};
use crate::confine::{
    EXIT_NOT_CONFINED,
    tickets::{self, Order, Settled},
};

/// Método que se apunta en el registro de lo aprobado solo.
pub(crate) const ALONE: &str = "autonomo";
/// Topes por turno: un bot atascado vuelve a preguntar.
const MAX_ORDERS: u32 = 200;
const MAX_TIME: Duration = Duration::from_secs(60 * 60);
/// Lo que se espera a que quede libre la carpeta antes de preguntar.
const BUSY: Duration = Duration::from_secs(120);
const CHECKS: Duration = Duration::from_secs(2);
/// Lo que se espera a que muera una orden cortada antes de empezar otro turno en su carpeta.
const DYING: Duration = Duration::from_secs(15);

/// Una orden encerrada, desde que se prepara hasta que se sabe que no queda nada de ella.
struct Running {
    bot: BotId,
    root: PathBuf,
    ticket: std::sync::OnceLock<PathBuf>,
    /// Los controles esperan a que se suelte.
    checks: std::sync::Mutex<Option<tokio::sync::OwnedMutexGuard<()>>>,
    /// Se ha pedido cortarla: ya no se puede entregar al motor.
    cut: AtomicBool,
    /// Ha muerto y lo protegido está en su sitio. Hasta entonces la carpeta sigue ocupada.
    over: AtomicBool,
    /// Del turno: se apunta cuando el lanzador ha llegado a explicar que va aislada.
    explained: Arc<AtomicBool>,
}

impl Running {
    fn busy(&self) -> bool {
        !self.over.load(Ordering::SeqCst)
    }

    /// Si queda algo por cerrar, la carpeta sigue ocupada, pero los controles no se quedan
    /// esperando: `tickets::blocked` ya impide que corran.
    fn end(&self, clean: bool) {
        if clean {
            self.over.store(true, Ordering::SeqCst);
        }
        *lock(&self.checks) = None;
    }

    /// Anula el permiso al momento y, si la orden ya había empezado, la corta en otro hilo: puede
    /// tardar segundos. El error es no haber podido anularlo; el corte se intenta igual, y la
    /// carpeta sigue ocupada hasta que se consiga o se reinicie el daemon.
    fn stop(self: &Arc<Self>) -> Result<(), String> {
        self.cut.store(true, Ordering::SeqCst);
        // Pedirlo otra vez lo vuelve a intentar: no se dice que está hecho por haberlo pedido ya.
        if !self.busy() {
            return Ok(());
        }
        // Aún sin permiso: quien la prepara verá la marca y la cerrará.
        self.ticket.get().map_or(Ok(()), |_| self.close())
    }

    fn close(self: &Arc<Self>) -> Result<(), String> {
        let Some(ticket) = self.ticket.get().cloned() else {
            self.end(true);
            return Ok(());
        };
        let revoked = tickets::revoke(&ticket).map(drop);
        let running = self.clone();
        std::thread::spawn(move || {
            // Que ya no esté es que la ha cerrado otro.
            let clean = match tickets::settle(&ticket, true) {
                Err(e) if ticket.exists() => {
                    tracing::error!("no se pudo cerrar una orden encerrada: {e}");
                    false
                }
                _ => true,
            };
            running.end(clean);
        });
        revoked
    }
}

struct Alone {
    started: Instant,
    orders: u32,
    probed: bool,
    /// Una orden de este turno ya le ha dicho al bot que van aisladas.
    explained: Arc<AtomicBool>,
    /// Llamadas del motor permitidas fuera del encierro que aún no ha dado por acabadas.
    open: HashSet<String>,
    order: Option<Arc<Running>>,
}

impl Alone {
    fn busy(&self) -> bool {
        self.order.as_ref().is_some_and(|order| order.busy())
    }
}

/// Por turno, desde que tiene punto de control: sin él no se puede deshacer lo que haga.
#[derive(Default)]
pub(super) struct Turns {
    live: std::sync::Mutex<HashMap<TurnId, Alone>>,
    /// Órdenes de turnos ya acabados que aún se están cerrando.
    dying: std::sync::Mutex<Vec<Arc<Running>>>,
}

/// Una edición o una orden sin encerrar que el puente está decidiendo. Si no se permite, deja
/// libre la carpeta; si se permite, sigue abierta hasta que el motor diga que ha acabado.
pub(crate) struct OpenTool<'a> {
    hub: &'a Hub,
    turn: TurnId,
    id: String,
    kept: bool,
}

impl OpenTool<'_> {
    pub(crate) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for OpenTool<'_> {
    fn drop(&mut self) {
        if !self.kept {
            self.hub.tool_ended(self.turn, &self.id);
        }
    }
}

impl Hub {
    pub(crate) fn tickets_root(&self) -> PathBuf {
        tickets::root(&self.config.data_dir)
    }

    pub(super) fn note_checkpoint(&self, bot: BotId) {
        let Some(turn) = self.turn_of(bot).0 else {
            return;
        };
        let alone = Alone {
            started: Instant::now(),
            orders: 0,
            probed: false,
            explained: Default::default(),
            open: HashSet::new(),
            order: None,
        };
        lock(&self.autonomy_turns.live).insert(turn, alone);
    }

    /// Al acabar el turno, por lo que sea, se corta su orden. Ningún otro turno empieza en la
    /// carpeta hasta que haya muerto: ver [`Hub::folder_is_quiet`].
    pub(crate) fn end_alone_turn(&self, turn: TurnId) {
        // Con los dos cerrojos: no hay un momento en que no esté en ninguna lista.
        let mut live = lock(&self.autonomy_turns.live);
        let mut dying = lock(&self.autonomy_turns.dying);
        dying.retain(|order| order.busy());
        let Some(order) = live.remove(&turn).and_then(|turn| turn.order) else {
            return;
        };
        if let Err(e) = order.stop() {
            tracing::error!("no se pudo anular una orden encerrada al acabar el turno: {e}");
        }
        if order.busy() {
            dying.push(order);
        }
    }

    /// Al apagar el modo se corta lo que esté en marcha. Si va bien, al volver ningún permiso sin
    /// usar vale ya; la carpeta sigue ocupada hasta que la orden haya muerto.
    pub(super) fn cut_alone_orders(&self, bot: BotId) -> Result<(), String> {
        // Los dos cerrojos, en el mismo orden que al acabar un turno: una orden que cambia de lista
        // está siempre en una de las dos.
        let live = lock(&self.autonomy_turns.live);
        let dying = lock(&self.autonomy_turns.dying);
        let orders = live.values().filter_map(|turn| turn.order.as_ref());
        // Todas, aunque falle alguna.
        let mut result = Ok(());
        for order in orders.chain(dying.iter()).filter(|order| order.bot == bot) {
            result = order.stop().and(result);
        }
        result
    }

    /// Antes de empezar un turno en la carpeta: que no quede viva una orden de otro.
    pub(super) async fn folder_is_quiet(&self, root: &Path) -> bool {
        let until = Instant::now() + DYING;
        loop {
            let busy = lock(&self.autonomy_turns.dying)
                .iter()
                .any(|order| order.root == root && order.busy());
            if !busy {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// El motor da por acabada una llamada.
    pub(super) fn tool_ended(&self, turn: TurnId, id: &str) {
        self.alone(turn, |t| t.open.remove(id));
    }

    /// Como si el turno ya hubiera comprobado el encierro: aquí el programa es el de pruebas.
    #[cfg(test)]
    pub(crate) fn alone_turn_for_tests(&self, bot: BotId) {
        self.note_checkpoint(bot);
        for turn in lock(&self.autonomy_turns.live).values_mut() {
            turn.probed = true;
        }
    }

    /// Una tarea del bot con su carpeta, y el turno en ella.
    #[cfg(test)]
    pub(crate) fn test_task_folder(
        &self,
        bot: &omabot_proto::Bot,
        title: &str,
    ) -> (crate::worktrees::tests::Repo, omabot_proto::TaskId, PathBuf) {
        let repo = crate::worktrees::tests::Repo::new();
        let id = omabot_proto::TaskId::now_v7();
        let folder =
            crate::worktrees::create(&self.worktrees_root(), repo.path(), id, title, None).unwrap();
        let task: omabot_proto::Task = serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "state": "in_progress", "assigned_bot_id": bot.id,
            "branch": folder.branch, "worktree_path": folder.path,
            "created_at_ms": 0, "updated_at_ms": 0,
        }))
        .unwrap();
        self.db(|s| s.insert_task(&task)).unwrap();
        self.test_turn_cwd(bot.id, folder.path.clone());
        self.set_current_task_for_tests(bot.id, Some(id));
        self.test_task_checkout(id, repo.path());
        (repo, id, folder.path)
    }

    #[cfg(test)]
    pub(crate) fn test_task_checkout(&self, task: omabot_proto::TaskId, repo: &Path) {
        self.db(|s| s.put_setting(&Self::task_checkout_key(task), &repo.to_string_lossy()))
            .unwrap();
    }

    #[cfg(test)]
    pub(crate) async fn quiet_for_tests(&self, root: &Path) -> bool {
        self.folder_is_quiet(root).await
    }

    #[cfg(test)]
    pub(crate) fn tool_ended_for_tests(&self, turn: TurnId, id: &str) {
        self.tool_ended(turn, id);
    }

    #[cfg(test)]
    pub(crate) async fn wait_checks_for_tests(
        &self,
        task: &omabot_proto::Task,
        worktree: &Path,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        self.lock_worktree_for_check(task, worktree, None).await
    }

    #[cfg(test)]
    pub(crate) fn lock_checks_for_tests(
        &self,
        worktree: &Path,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        self.check_queue
            .worktree_lock(worktree)
            .try_lock_owned()
            .unwrap()
    }

    /// Ejecuta `f` sobre el turno si sigue en marcha.
    fn alone<T>(&self, turn: TurnId, f: impl FnOnce(&mut Alone) -> T) -> Option<T> {
        lock(&self.autonomy_turns.live).get_mut(&turn).map(f)
    }

    /// Repite `take` hasta que dé algo, sin pasar de `BUSY` ni seguir tras cancelarse el turno.
    /// `take` va con el turno cogido: lo que mire y cambie es una sola operación.
    async fn when_free<T>(
        &self,
        turn: TurnId,
        mut take: impl FnMut(&mut Alone) -> Option<T>,
    ) -> Option<T> {
        let until = Instant::now() + BUSY;
        loop {
            if let Some(taken) = self.alone(turn, &mut take)? {
                return Some(taken);
            }
            let stopped = self.cancel_signal(turn).is_none_or(|c| *c.borrow());
            if stopped || Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Antes de mirar la ruta de una edición, o de permitir algo sin encerrar: que no haya una
    /// orden encerrada en marcha. `Ok(None)` si en este turno no puede haberlas. Sin
    /// identificador no se sabrá cuándo acaba, así que ya no habrá órdenes encerradas en el turno.
    pub(crate) async fn open_tool(
        &self,
        turn: Option<TurnId>,
        id: Option<&str>,
    ) -> Result<Option<OpenTool<'_>>, &'static str> {
        let Some(turn) = turn.filter(|turn| self.alone(*turn, |_| ()).is_some()) else {
            return Ok(None);
        };
        let id = id.unwrap_or("sin identificador").to_owned();
        let taken = self
            .when_free(turn, |t| {
                (!t.busy()).then(|| {
                    t.open.insert(id.clone());
                })
            })
            .await;
        match taken {
            Some(()) => Ok(Some(OpenTool {
                hub: self,
                turn,
                id,
                kept: false,
            })),
            None => Err("hay una orden en marcha en la carpeta de la tarea"),
        }
    }

    /// Permite `command` encerrada y devuelve la orden que recibirá el motor en su lugar. El
    /// error dice por qué se pregunta. `floor` vuelve a mirar el suelo justo antes de permitir.
    ///
    /// Con `revoke`, va sola por el modo Autónomo, que tiene que seguir encendido, y se apunta con
    /// la regla que la revocaría. Sin ella, la permite una regla del bot y solo se encierra.
    pub(crate) async fn confine_order(
        self: &Arc<Self>,
        binding: &WorktreeApproval,
        approval: &Approval,
        rules: &[PermissionRule],
        revoke: Option<&PermissionRule>,
        command: &str,
        floor: impl FnOnce() -> bool,
    ) -> Result<String, &'static str> {
        const LATE: &str = "algo ha cambiado mientras se preparaba el encierro";
        let WorktreeApproval {
            bot, turn, task, ..
        } = *binding;
        let root: &Path = &binding.root;
        let Some((orders, started, probed)) = self.alone(turn, |t| (t.orders, t.started, t.probed))
        else {
            return Err("este turno no tiene una copia previa a la que volver");
        };
        if orders >= MAX_ORDERS || started.elapsed() >= MAX_TIME {
            return Err("el bot lleva muchas órdenes o mucho tiempo sin preguntar en este turno");
        }
        if !probed {
            self.probe_confinement().await?;
            self.alone(turn, |t| t.probed = true).ok_or(LATE)?;
        }
        let git = self
            .task_git_dir(task)
            .ok_or("no se sabe de qué repositorio es la carpeta de la tarea")?;
        let program =
            std::env::current_exe().map_err(|_| "no se encuentra el programa de omaBOT")?;
        // Ni a la vez que unos controles, ni entre que acaban y se entregan: ese resultado es de
        // antes de trabajar sin preguntar. Los de después esperan a que acabe la orden.
        let checks = self.check_queue.worktree_lock(root);
        // Tras cortar una orden tarda un poco en soltarse; unos controles duran más.
        let mut busy_since = None;
        let running = self
            .when_free(turn, |t| {
                // Que esté libre y cogerla es lo mismo: nada se abre entre medias.
                if t.busy() || !t.open.is_empty() {
                    return None;
                }
                let checks = match checks.clone().try_lock_owned() {
                    Ok(checks) => checks,
                    Err(_) => {
                        let since = *busy_since.get_or_insert_with(Instant::now);
                        return (since.elapsed() > CHECKS).then_some(None);
                    }
                };
                let running = Arc::new(Running {
                    bot,
                    root: root.to_owned(),
                    ticket: Default::default(),
                    checks: std::sync::Mutex::new(Some(checks)),
                    cut: AtomicBool::new(false),
                    over: AtomicBool::new(false),
                    explained: t.explained.clone(),
                });
                t.order = Some(running.clone());
                t.orders += 1;
                Some(Some(running))
            })
            .await
            .ok_or("el bot tiene otra cosa en marcha en esta carpeta")?
            .ok_or("se están pasando los controles en esta carpeta")?;
        let line = self
            .issue_order(binding, &running, git, &program, command)
            .await
            .and_then(|line| {
                if (revoke.is_some() && self.autonomy_until(bot).is_none())
                    || !self.worktree_approval_still_safe(binding, approval, rules, false, floor)
                {
                    return Err(LATE);
                }
                // Sin poder apuntarlo no va sola: es lo que permite revocarla.
                if let Some(rule) = revoke {
                    let item = TimelineItem::Tool {
                        tool: AUTO_AUDIT.into(),
                        source: ToolSource::Omabot,
                        args: rule.pattern(),
                        result: Some(format!(
                            "{ALONE} · orden encerrada en la carpeta de la tarea"
                        )),
                        is_error: false,
                        duration_ms: None,
                    };
                    let entry = self
                        .db(|s| {
                            s.insert_timeline(now_ms(), Some(bot), Some(task), Some(turn), &item)
                        })
                        .map_err(|_| "no se ha podido apuntar la decisión")?;
                    self.emit(Event::TimelineEntry { entry });
                }
                Ok(line)
            });
        // Lo último: que nadie la haya cortado, con el turno cogido, igual que quien corta. Si fue
        // antes de que hubiera permiso no pudo anularlo, y se cierra aquí; si es después, sí puede.
        let delivered = self.alone(turn, |_| !running.cut.load(Ordering::SeqCst));
        let line = match (line, delivered) {
            (Ok(line), Some(true)) => line,
            (line, _) => {
                running.cut.store(true, Ordering::SeqCst);
                if let Err(e) = running.close() {
                    tracing::error!(%bot, "no se pudo anular una orden encerrada: {e}");
                }
                return Err(line.err().unwrap_or(LATE));
            }
        };
        watch_order(running);
        Ok(line)
    }

    async fn issue_order(
        &self,
        binding: &WorktreeApproval,
        running: &Running,
        git: PathBuf,
        program: &Path,
        command: &str,
    ) -> Result<String, &'static str> {
        const FAILED: &str = "no se ha podido preparar el encierro";
        self.mark_worked_alone(binding.task)
            .map_err(|_| "no se ha podido apuntar cómo se trabaja en la tarea")?;
        let order = Order {
            worktree: binding.root.clone(),
            git: Some(git),
            order: command.to_owned(),
            explain: !running.explained.load(Ordering::SeqCst),
        };
        let root = self.tickets_root();
        let ticket = tokio::task::spawn_blocking(move || tickets::issue(&root, order))
            .await
            .map_err(|_| FAILED)?
            .map_err(|e| {
                tracing::warn!(bot = %binding.bot, "no se pudo encerrar una orden: {e}");
                FAILED
            })?;
        let line = tickets::command(program, &ticket);
        let _ = running.ticket.set(ticket);
        line.ok_or(FAILED)
    }
}

/// Deja libre la carpeta en cuanto acaba la orden, o si el motor no llega a usar el permiso.
fn watch_order(running: Arc<Running>) {
    tokio::spawn(async move {
        let Some(ticket) = running.ticket.get().cloned() else {
            return;
        };
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            // Desde que se pide cortarla, la cierra quien la corta.
            if running.cut.load(Ordering::SeqCst) {
                return;
            }
            let dir = ticket.clone();
            let settled = tokio::task::spawn_blocking(move || tickets::settle(&dir, false));
            match settled.await {
                Ok(Ok(Settled::Pending | Settled::Running)) => {}
                Ok(Err(e)) if ticket.exists() => {
                    tracing::error!("no se pudo cerrar una orden encerrada: {e}");
                    running.end(false);
                    return;
                }
                settled => {
                    // Si no se llegó a encerrar, no lo ha dicho: lo dirá la siguiente.
                    if matches!(settled, Ok(Ok(Settled::Ended(code))) if code != EXIT_NOT_CONFINED)
                    {
                        running.explained.store(true, Ordering::SeqCst);
                    }
                    running.end(true);
                    return;
                }
            }
        }
    });
}
