//! Selección común de PR por número o por tarea para las tres herramientas de revisión.

use super::{
    Bot, DispatchKind, Forge, Hub, Plugin, PullRequest, RepoRef, Task, TaskId,
    destination_identity, forge_call, lock, short,
};
use crate::hub::dispatch::ReviewRead;
use crate::safegit::object_id;

/// La misma respuesta exista o no el repositorio: ni siquiera se pregunta a la forja.
pub(super) const FOREIGN_REPO: &str = "no puedes revisar PR de ese repositorio. Solo llegas al de \
     tu complemento de forja y a los de tus tareas y encargos abiertos cuyo PR vinculó pr_create. \
     Si el PR se enlazó a mano con task_update, encargar la revisión no basta: su programador \
     tiene que vincularlo con pr_create, o la persona configurar ese repositorio en tu \
     complemento de forja";

/// Las forjas no distinguen mayúsculas en el nombre, y «.git» o la barra final sobran.
fn repo_key(repo: &str) -> String {
    let key = repo.trim().trim_end_matches('/').to_ascii_lowercase();
    match key.strip_suffix(".git") {
        Some(short) => short.to_owned(),
        None => key,
    }
}

/// PR leídos que se recuerdan. Al llenarse se empieza de cero: solo obliga a leer otra vez.
const MAX_READS: usize = 1000;

fn read_key(bot: &Bot, plugin: &Plugin, repo: &RepoRef, number: u64) -> ReviewRead {
    (
        bot.id,
        plugin.id.clone(),
        repo_key(&repo.to_string()),
        number,
    )
}

fn is_repo(repo: &RepoRef, key: &str) -> bool {
    repo_key(&repo.to_string()) == key
}

pub(crate) struct ReviewTarget {
    pub task: Option<Task>,
    pub repo: RepoRef,
    pub number: u64,
    pub plugin: Plugin,
    /// Con el selector nuevo nunca se acepta una abreviatura, ni siquiera de la forja.
    full_head: bool,
}

impl ReviewTarget {
    /// La cuenta de la operación sigue siendo la del bot que invoca la herramienta.
    pub(crate) async fn connect(
        &self,
        hub: &Hub,
        bot: &Bot,
    ) -> Result<(Box<dyn Forge>, bool), String> {
        let (forge, selected, personal) = hub
            .forge_for_pr(bot, Some(&self.plugin.id))
            .await
            .map_err(|(_, e)| e)?;
        if selected.kind != self.plugin.kind || selected.config != self.plugin.config {
            return Err("ha cambiado la forja, vuelve a leer el PR".into());
        }
        Ok((forge, personal))
    }

    /// Mientras se leía la forja, la tarea pudo cambiar de PR o un PR externo adquirir tarea.
    pub(crate) fn check_binding(&self, hub: &Hub, bot: &Bot) -> Result<(), String> {
        let current = hub.resolve_review(
            bot,
            self.task.as_ref().map(|t| t.id),
            self.full_head.then_some(self.number),
            self.full_head.then(|| self.repo.to_string()).as_deref(),
            Some(&self.plugin.id),
        )?;
        let same_task = match (&self.task, &current.task) {
            (None, None) => true,
            (Some(before), Some(now)) => {
                before.id == now.id
                    && before.assigned_bot_id == now.assigned_bot_id
                    && before.branch == now.branch
                    && super::reviewable(now.state)
            }
            _ => false,
        };
        if !same_task
            || current.number != self.number
            || current.repo != self.repo
            || current.plugin.kind != self.plugin.kind
            || current.plugin.config != self.plugin.config
        {
            return Err("ha cambiado la tarea o la forja del PR, vuelve a leer pr_diff".into());
        }
        Ok(())
    }

    /// Compara siempre con la cabecera devuelta por la forja, nunca con la última de la tarea.
    pub(crate) async fn read(
        &self,
        forge: &dyn Forge,
        expected: Option<&str>,
    ) -> Result<PullRequest, String> {
        let pr = forge_call(
            "leer el PR",
            forge.get_pull_request(&self.repo, self.number),
        )
        .await?;
        if pr.number != self.number
            || self
                .task
                .as_ref()
                .and_then(|t| t.branch.as_ref())
                .is_some_and(|b| b != &pr.head)
        {
            return Err("el PR no corresponde al número o a la rama de la tarea".into());
        }
        if (self.full_head || expected.is_some()) && !object_id(&pr.head_sha) {
            return Err("la forja no ha devuelto un SHA de cabecera completo del PR".into());
        }
        if pr.head_sha.is_empty()
            || pr.head_sha.len() > 64
            || !pr.head_sha.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err("la forja no ha devuelto una cabecera válida del PR".into());
        }
        if expected.is_some_and(|sha| !sha.eq_ignore_ascii_case(&pr.head_sha)) {
            return Err(
                "el SHA de cabecera del PR no coincide con el esperado, vuelve a leer pr_diff"
                    .into(),
            );
        }
        Ok(pr)
    }
}

impl Hub {
    /// `repo`, si el bot ya lo tiene en la forja de `plugin`: el configurado en el complemento o
    /// el de una tarea abierta suya o con un encargo abierto para él. El token puede llegar a
    /// más, pero eso no amplía lo que revisa. La forja de una tarea es la que fijó el daemon al
    /// abrir su PR; el `origin` de una carpeta no cuenta, porque lo puede escribir el propio bot.
    /// Devuelve el nombre de esa fuente, no el que escribió el bot.
    pub(super) fn reachable_repo(
        &self,
        reviewer: &Bot,
        plugin: &Plugin,
        repo: &str,
    ) -> Result<Option<RepoRef>, String> {
        let key = repo_key(repo);
        let configured = plugin
            .config
            .default_repo
            .as_deref()
            .and_then(|r| r.parse::<RepoRef>().ok())
            .filter(|r| is_repo(r, &key));
        if configured.is_some() {
            return Ok(configured);
        }
        let destination = destination_identity(plugin.kind, &plugin.config);
        let tasks = self
            .db(|s| s.tasks_in(None, |state| !state.is_terminal()))
            .map_err(|e| e.to_string())?;
        for task in tasks {
            // El mismo nombre en otra forja es otro repositorio.
            let Some(origin) = self
                .review_origin(&task)
                .filter(|o| is_repo(&o.repo, &key) && destination.as_ref() == Some(&o.destination))
            else {
                continue;
            };
            let own = task.assigned_bot_id == Some(reviewer.id)
                || self
                    .db(|s| s.list_dispatches(task.id))
                    .map_err(|e| e.to_string())?
                    .iter()
                    .any(|d| d.bot_id == reviewer.id && d.state.is_open());
            if own {
                return Ok(Some(origin.repo));
            }
        }
        Ok(None)
    }

    /// Apunta lo que `pr_diff` acaba de enseñar a este bot.
    pub(super) fn remember_read(
        &self,
        reviewer: &Bot,
        plugin: &Plugin,
        repo: &RepoRef,
        pr: &PullRequest,
    ) {
        let key = read_key(reviewer, plugin, repo, pr.number);
        let mut reads = lock(&self.dispatch.review_reads);
        if reads.len() >= MAX_READS && !reads.contains_key(&key) {
            reads.clear();
        }
        let head = (pr.head_sha.clone(), format!("origin/{}", pr.base), None);
        reads.insert(key, head);
    }

    /// Solo se revisa lo leído: la cabecera y la rama de destino tienen que ser las del último
    /// `pr_diff` del encargo. Sin encargo o por número vale la última lectura de ese PR.
    /// Sin esa lectura se exige el SHA cotejado. Devuelve la base efectiva, si se conoce.
    pub(crate) fn check_reviewed(
        &self,
        reviewer: &Bot,
        target: &ReviewTarget,
        pr: &PullRequest,
        expected: Option<&str>,
    ) -> Result<Option<String>, String> {
        let attempt = self
            .open_dispatch(reviewer.id)
            .filter(|d| d.kind == DispatchKind::Review)
            .filter(|d| target.task.as_ref().is_some_and(|t| t.id == d.task_id));
        let require_head = target.task.is_some() || target.full_head;
        let mut shown = attempt
            .as_ref()
            .and_then(|d| lock(&self.dispatch.review_heads).get(&d.id).cloned());
        if shown.is_none() && (target.full_head || attempt.is_none()) {
            let key = read_key(reviewer, &target.plugin, &target.repo, target.number);
            shown = lock(&self.dispatch.review_reads).get(&key).cloned();
        }
        let Some((head, base, effective)) = shown else {
            if require_head && expected.is_none() {
                return Err(
                    "no consta qué cabecera de este PR has leído: usa pr_diff antes o indica en \
                     expected_head_sha el SHA completo que has revisado"
                        .into(),
                );
            }
            return Ok(None);
        };
        if !head.eq_ignore_ascii_case(&pr.head_sha) {
            return Err(format!(
                "la cabecera del PR avanzó desde pr_diff ({} → {}): vuelve a leer el diff nuevo",
                short(&head),
                short(&pr.head_sha)
            ));
        }
        // Solo el nombre: la punta de la base avanza sin que cambie el diff del PR.
        if base != format!("origin/{}", pr.base) {
            return Err(
                "la rama de destino del PR cambió desde pr_diff: vuelve a leer el diff nuevo"
                    .into(),
            );
        }
        Ok(effective)
    }

    /// El repositorio por defecto no desempata números de PR de distintos proyectos.
    /// Este paso no abre la credencial ni llama a la forja, también sirve para borradores.
    pub(crate) fn resolve_review(
        &self,
        reviewer: &Bot,
        task_id: Option<TaskId>,
        number: Option<u64>,
        repo: Option<&str>,
        plugin: Option<&str>,
    ) -> Result<ReviewTarget, String> {
        if number == Some(0) {
            return Err("el número de PR empieza en 1".into());
        }
        if task_id.is_none() && number.is_none() {
            return Err("indica task_id o number".into());
        }
        let plugin = self
            .allowed_forge_plugin(reviewer, plugin)
            .map_err(|(_, e)| e)?
            .plugin;
        let repo = match repo.map(str::trim).filter(|r| !r.is_empty()) {
            // Con task_id, `repo` solo tiene que coincidir con el de la tarea.
            Some(r) if task_id.is_none() => Some(
                self.reachable_repo(reviewer, &plugin, r)?
                    .ok_or(FOREIGN_REPO)?
                    .to_string(),
            ),
            r => r.map(str::to_owned),
        };
        let full_head = number.is_some() || repo.is_some();
        let candidates = if let Some(id) = task_id {
            let task = self
                .db(|s| s.get_task(id))
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("no existe la tarea {id}"))?;
            if number.is_some() && task.pr_number != number {
                return Err(format!("el PR no corresponde a la tarea {id}"));
            }
            vec![task]
        } else {
            // Sin tarea, el número está: se ha comprobado al entrar.
            let number = number.ok_or("indica task_id o number")?;
            self.db(|s| s.tasks_with_pr(number))
                .map_err(|e| e.to_string())?
        };
        let destination = destination_identity(plugin.kind, &plugin.config);
        let mut found = None;
        for task in candidates {
            let n = task.pr_number.ok_or("la tarea no tiene PR")?;
            // Si el complemento ha cambiado de proyecto se conserva el vínculo original.
            let origin = self.review_origin(&task).filter(|o| o.number == n);
            let effective = task
                .repo
                .clone()
                .or_else(|| origin.as_ref().map(|o| o.repo.to_string()))
                .or_else(|| plugin.config.default_repo.clone())
                .ok_or("no se conoce el repositorio de la tarea")?;
            if repo
                .as_deref()
                .is_some_and(|r| repo_key(&effective) != repo_key(r))
            {
                if task_id.is_some() {
                    return Err("el repositorio no corresponde a la tarea".into());
                }
                continue;
            }
            let key = repo_key(&effective);
            let reachable = self
                .reachable_repo(reviewer, &plugin, &effective)?
                .is_some();
            let elsewhere = origin.as_ref().is_some_and(|o| {
                destination.as_ref() != Some(&o.destination) || !is_repo(&o.repo, &key)
            });
            let own = task.assigned_bot_id == Some(reviewer.id);
            // El número no delata las tareas de repositorios que el bot no tiene. La suya no se
            // descarta: si no, podría revisar su propio PR como si fuera de otro.
            if task_id.is_none() && (!reachable || (elsewhere && !own)) {
                continue;
            }
            if !reachable {
                return Err(FOREIGN_REPO.into());
            }
            let target: RepoRef = effective
                .parse()
                .map_err(|_| "repositorio de la tarea inválido")?;
            // Solo con task_id manda la tarea, aunque la forja o la rama hayan cambiado desde
            // que se abrió el PR: `read` comprueba la rama con la que publica la forja.
            if full_head && origin.is_some_and(|o| !o.matches(&plugin, &target, n, &task)) {
                return Err("el PR no corresponde a esta forja, repositorio o rama, comprueba plugin y task_id".into());
            }
            if found.is_some() {
                return Err("hay varias tareas con ese número de PR, indica repo o task_id".into());
            }
            found = Some((task, target, n));
        }
        if let Some((task, target, number)) = found {
            return Ok(ReviewTarget {
                task: Some(task),
                repo: target,
                number,
                plugin,
                full_head,
            });
        }
        let number = number.ok_or("indica task_id o number")?;
        let repo = repo
            .as_deref()
            .or(plugin.config.default_repo.as_deref())
            .ok_or("falta el repositorio (propietario/nombre)")?
            .parse()
            .map_err(|_| "usa el formato propietario/nombre")?;
        Ok(ReviewTarget {
            task: None,
            repo,
            number,
            plugin,
            full_head,
        })
    }
}
