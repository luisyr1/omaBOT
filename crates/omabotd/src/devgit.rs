//! Git del bot programador (#50): confirmar y empujar la rama de su tarea.
//!
//! Reglas que no se pueden saltar desde una herramienta:
//!
//! - solo se trabaja en el worktree de la tarea y en su rama, que tiene que ser `bot/…`,
//!   la actual del worktree y distinta de la base y de `main`/`master`;
//! - el push va a `origin` con un refspec explícito `rama:rama`, **nunca** con `--force` ni
//!   `+`: si la rama remota ha divergido, git lo rechaza y el bot la integra con
//!   `task_sync_base` (avance rápido o fusión confirmada en local, #1265);
//! - las credenciales son las de git del sistema (su *credential helper*). Si hay token de
//!   forja y `origin` es HTTPS en el mismo servidor, se ofrece además con un `GIT_ASKPASS`
//!   temporal que lo lee del entorno del proceso: el token no va en la URL, ni en disco, ni
//!   en los logs.
//!
//! Todo es síncrono: el daemon lo llama con `spawn_blocking`.

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Serialize;

/// Remoto al que se empuja.
pub const REMOTE: &str = "origin";
/// Prefijo obligatorio de las ramas de tarea (`crate::worktrees::branch_name`).
pub const TASK_BRANCH_PREFIX: &str = "bot/";
/// Ramas en las que nunca se confirma ni se empuja.
const PROTECTED: [&str; 2] = ["main", "master"];

/// Variables que lee el `GIT_ASKPASS` temporal.
const ENV_USER: &str = "OMABOT_GIT_USERNAME";
const ENV_PASS: &str = "OMABOT_GIT_PASSWORD";

/// Credencial de forja para el push (solo en memoria).
#[derive(Clone)]
pub struct Credential {
    pub username: String,
    pub token: String,
    /// Servidor al que pertenece (`github.com`, `forja.example:3000`…).
    pub host: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("username", &self.username)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// Qué ha hecho `commit_and_push`.
#[derive(Debug, Clone, Serialize)]
pub struct Pushed {
    pub branch: String,
    /// Commit nuevo, si había cambios que confirmar.
    pub commit: Option<String>,
    pub head_sha: String,
    /// Ficheros incluidos en el commit nuevo.
    pub files: usize,
    /// Se usó el token de forja (además del helper del sistema).
    pub askpass: bool,
}

/// Datos para el commit: mensaje y trailers.
pub struct CommitInfo<'a> {
    pub message: &'a str,
    pub issue: Option<u64>,
    pub bot: &'a str,
    pub engine: &'a str,
}

/// `git -C dir` endurecido (#339): sin hooks del repositorio (ni `pre-commit` ni
/// `pre-push`), fsmonitor, filtros, firma ni editor o paginador (ver [`crate::safegit`]).
fn git(dir: &Path) -> Command {
    crate::safegit::git(dir)
}

fn run(mut c: Command) -> Result<String, String> {
    git_output(c.output(), "git", None)
}

fn run_heavy(c: Command, label: &str) -> Result<String, String> {
    heavy(c, label, None)
}

/// Con `limit`, se mata al vencer; si no, vale el plazo general de Git pesado.
fn heavy(c: Command, label: &str, limit: Option<Duration>) -> Result<String, String> {
    let token = c
        .get_envs()
        .find_map(|(key, value)| (key == ENV_PASS).then_some(value).flatten())
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let out = match limit {
        Some(limit) => omabot_engines::Execution::output_blocking_within(c, label, limit),
        None => omabot_engines::Execution::output_blocking(c, label),
    };
    git_output(out, label, token.as_deref())
}

fn git_output(
    out: std::io::Result<std::process::Output>,
    operation: &str,
    token: Option<&str>,
) -> Result<String, String> {
    let out = out.map_err(|e| format!("no se pudo ejecutar git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        if token.is_some_and(|token| token.chars().take(3).count() < 3) {
            return Err(format!("{operation} falló ({})", out.status));
        }
        let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if msg.is_empty() {
            msg = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        }
        // Redacta antes de recortar: el límite podría partir el token.
        if let Some(token) = token {
            // Quita la autenticación de la URL aunque use escapes porcentuales.
            static URL_AUTH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
                regex::Regex::new(r#"(?i)(https?://)[^/\s?#<>"]+@"#)
                    .unwrap_or_else(|_| unreachable!("expresión regular constante"))
            });
            msg = URL_AUTH.replace_all(&msg, "${1}[REDACTADO]@").into_owned();
            msg = msg.replace(token, "[REDACTADO]");
        }
        Err(tail(&msg, 1500))
    }
}

/// Lo último de un texto largo (la salida que importa suele estar al final).
pub fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
}

/// Comprueba que `dir` es el worktree de la tarea y está en su rama, y que esa rama se
/// puede empujar. Devuelve la rama base apuntada por `task_start`, si la hay.
pub fn check_task_branch(dir: &Path, branch: &str) -> Result<Option<String>, String> {
    if !branch.starts_with(TASK_BRANCH_PREFIX) || PROTECTED.contains(&branch) {
        return Err(format!(
            "la rama {branch} no es una rama de tarea ({TASK_BRANCH_PREFIX}…): no se toca"
        ));
    }
    let mut c = git(dir);
    c.args(["branch", "--show-current"]);
    let current = run(c).map_err(|e| format!("{} no es un worktree de git: {e}", dir.display()))?;
    if current != branch {
        return Err(format!(
            "el worktree está en la rama «{current}» y no en la de la tarea ({branch}): vuelve \
             a ella con git switch {branch}"
        ));
    }
    let base = crate::worktrees::base_branch_of(dir, branch);
    if base.as_deref() == Some(branch) {
        return Err(format!("la rama {branch} es la base: no se toca"));
    }
    Ok(base)
}

/// Nombre y email de git de un bot: «Pixel (omaBOT)» y `pixel@bots.omabot.invalid`.
pub fn bot_identity(bot: &str) -> (String, String) {
    let slug: String = bot
        .chars()
        .filter_map(|c| {
            if c.is_ascii_alphanumeric() {
                Some(c.to_ascii_lowercase())
            } else if c == ' ' || c == '-' || c == '_' {
                Some('-')
            } else {
                None
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "bot" } else { slug };
    (
        format!("{bot} (omaBOT)"),
        format!("{slug}@bots.omabot.invalid"),
    )
}

/// Resultado local de sincronizar la rama de la tarea. Nunca se empuja.
///
/// Primero se pone al día con su propia rama en `origin` ([`RemoteSync`], #1265) y después
/// integra la base (#1320):
///
/// - sin conflictos, la fusión queda confirmada en `HEAD` (`merge_commit`);
/// - con conflictos, queda la fusión en curso (`merge_pending`) para resolverlos;
/// - ante cualquier otro resultado, se devuelve error con el índice y el worktree como
///   estaban antes.
///
/// Si la rama remota deja conflictos, la base no se toca: `merge_pending` y `conflicts` son
/// los de esa fusión.
#[derive(Debug, Serialize)]
pub struct BaseSync {
    pub base: String,
    pub remote: RemoteSync,
    /// Commit de fusión con la base, si traía algo nuevo y no hubo conflictos.
    pub merge_commit: Option<String>,
    /// Fusión con conflictos pendiente de resolver y confirmar con `task_commit_push`.
    pub merge_pending: bool,
    pub conflicts: Vec<String>,
}

/// Cómo ha quedado la rama local de la tarea respecto a la suya en `origin` (#1265).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RemoteSync {
    /// `origin` aún no tiene la rama de la tarea.
    Unpublished,
    /// La rama local ya incluye la remota.
    UpToDate,
    /// La rama local avanzó hasta la remota sin commit nuevo.
    FastForward { head: String },
    /// Las dos habían divergido: fusión confirmada en local, sin empujar.
    Merged { commit: String },
    /// Fusión con la remota en curso, con estos ficheros en conflicto.
    Conflicts { files: Vec<String> },
}

/// Quién firma los commits de fusión que crea [`sync_base`].
pub struct SyncAuthor<'a> {
    pub issue: Option<u64>,
    pub bot: &'a str,
    pub engine: &'a str,
}

#[cfg(test)]
pub fn sync_base(
    dir: &Path,
    branch: &str,
    author: &SyncAuthor<'_>,
    credential: Option<&Credential>,
) -> Result<BaseSync, String> {
    sync_base_with_pr_base(dir, branch, author, credential, None)
}

pub fn sync_base_with_pr_base(
    dir: &Path,
    branch: &str,
    author: &SyncAuthor<'_>,
    credential: Option<&Credential>,
    pr_base: Option<&str>,
) -> Result<BaseSync, String> {
    let registered_base = check_task_branch(dir, branch)?;

    for state in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ] {
        if git_state(dir, state)? {
            return Err(
                "ya hay una operación de git en curso: termínala antes de sincronizar".into(),
            );
        }
    }
    let mut c = git(dir);
    c.args(["status", "--porcelain"]);
    if !run(c)?.is_empty() {
        return Err(
            "el worktree tiene cambios sin confirmar: guárdalos antes de sincronizar".into(),
        );
    }
    let askpass = askpass_for(dir, credential)?;
    let should_register_base = pr_base.is_some() || registered_base.is_none();
    let base = if let Some(base) = pr_base {
        base.to_owned()
    } else if let Some(base) = registered_base {
        base
    } else {
        remote_default_branch(dir, askpass.as_ref())?
    };
    let source = format!("refs/heads/{base}");
    let target = format!("refs/remotes/{REMOTE}/{base}");
    let mut c = git(dir);
    c.args(["check-ref-format", &source]);
    run(c).map_err(|_| "la rama base registrada no es válida")?;
    if should_register_base {
        let mut c = git(dir);
        c.args(["config", &format!("branch.{branch}.omabotbase"), &base]);
        run(c).map_err(|e| format!("no se pudo registrar la rama base {base}: {e}"))?;
    }
    let remote = sync_remote_branch(dir, branch, author, askpass.as_ref())?;
    if let RemoteSync::Conflicts { files } = &remote {
        return Ok(BaseSync {
            base,
            merge_commit: None,
            merge_pending: true,
            conflicts: files.clone(),
            remote,
        });
    }
    fetch_ref(dir, &source, &target, askpass.as_ref())
        .map_err(|e| format!("no se pudo traer la base: {e}"))?;
    check_task_branch(dir, branch)?;
    let before = rev_parse(dir, "HEAD")?;
    let base_sha = rev_parse(dir, &target)?;
    let mut c = merge_command(dir, branch, &["--no-ff", "--no-commit"], &base_sha);
    // Git exige identidad aunque todavía no vaya a crear un commit.
    set_identity(&mut c, author.bot);
    let merged = run_heavy(c, "git-merge");
    let message = format!("Integra {REMOTE}/{base} en la rama de la tarea");
    let info = CommitInfo {
        message: &message,
        issue: author.issue,
        bot: author.bot,
        engine: author.engine,
    };
    let settled = settle_merge(dir, &before, &base_sha, merged, &info)
        .map_err(|e| format!("no se pudo integrar la base: {e}"))?;
    Ok(match settled {
        Settled::Conflicts(conflicts) => BaseSync {
            base,
            remote,
            merge_commit: None,
            merge_pending: true,
            conflicts,
        },
        Settled::Integrated(merge_commit) => BaseSync {
            base,
            remote,
            merge_commit,
            merge_pending: false,
            conflicts: Vec::new(),
        },
    })
}

/// Determina por red la rama por defecto que anuncia el remoto.
pub(crate) fn remote_default_branch_for_checks(dir: &Path) -> Result<String, String> {
    remote_default_branch(dir, None)
}

/// Lee la rama por defecto que anuncia el remoto. No usa `origin/HEAD`, que puede estar
/// ausente o desactualizado en el clon local.
fn remote_default_branch(dir: &Path, askpass: Option<&Askpass>) -> Result<String, String> {
    let mut c = git(dir);
    c.args(["ls-remote", "--symref", REMOTE, "HEAD"]);
    if let Some(askpass) = askpass {
        askpass.apply(&mut c);
    }
    let output = run_heavy(c, "git-ls-remote")
        .map_err(|e| format!("no se pudo determinar la base desde {REMOTE}: {e}"))?;
    let reference = output
        .lines()
        .find_map(|line| {
            line.strip_prefix("ref: ")
                .and_then(|line| line.strip_suffix("\tHEAD"))
        })
        .ok_or_else(|| {
            format!("{REMOTE} no anuncia una rama por defecto; no se puede recuperar la base")
        })?;
    let branch = reference
        .strip_prefix("refs/heads/")
        .ok_or_else(|| format!("la referencia por defecto de {REMOTE} no es una rama"))?;
    let mut c = git(dir);
    c.args(["check-ref-format", &format!("refs/heads/{branch}")]);
    run(c).map_err(|_| "la rama por defecto del remoto no es válida".to_owned())?;
    Ok(branch.to_owned())
}

/// `git fetch` de una sola referencia, sin `+`: si la remota se reescribió, falla.
fn fetch_ref(
    dir: &Path,
    source: &str,
    target: &str,
    askpass: Option<&Askpass>,
) -> Result<String, String> {
    let mut c = git(dir);
    // El refmap vacío desactiva los refspecs configurados: solo se actualiza esta referencia.
    c.args([
        "fetch",
        "--no-tags",
        "--no-prune",
        "--no-prune-tags",
        "--no-recurse-submodules",
        "--no-auto-maintenance",
        "--refmap=",
        REMOTE,
        &format!("{source}:{target}"),
    ]);
    if let Some(a) = askpass {
        a.apply(&mut c);
    }
    run_heavy(c, "git-fetch")
}

/// `git merge` endurecido: sin opciones de la rama, rerere ni autostash.
fn merge_command(dir: &Path, branch: &str, mode: &[&str], rev: &str) -> Command {
    let mut c = git(dir);
    c.args([
        "-c",
        &format!("branch.{branch}.mergeOptions="),
        "-c",
        "rerere.enabled=false",
        "-c",
        "merge.autoStash=false",
        "merge",
    ]);
    c.args(mode);
    c.args([
        "--no-squash",
        "--no-edit",
        "--no-autostash",
        "--no-verify-signatures",
        "--strategy=ort",
        "--",
        rev,
    ]);
    c
}

/// Pone la rama de la tarea al día con su copia en `origin` (#1265): otro intento, otra
/// sesión o una persona pueden haberla empujado y entonces el push del bot se rechaza. Sin
/// `--force` ni rebase: avance rápido si la local no tiene nada propio y, si han divergido,
/// fusión confirmada en local con la validación de #1331. Ante cualquier salida inesperada
/// el worktree vuelve a como estaba.
fn sync_remote_branch(
    dir: &Path,
    branch: &str,
    author: &SyncAuthor<'_>,
    askpass: Option<&Askpass>,
) -> Result<RemoteSync, String> {
    let source = format!("refs/heads/{branch}");
    let target = format!("refs/remotes/{REMOTE}/{branch}");
    let mut c = git(dir);
    c.args(["ls-remote", "--heads", REMOTE, &source]);
    if let Some(a) = askpass {
        a.apply(&mut c);
    }
    let listed = run_heavy(c, "git-ls-remote")
        .map_err(|e| format!("no se pudo consultar la rama de la tarea en {REMOTE}: {e}"))?;
    if listed.is_empty() {
        return Ok(RemoteSync::Unpublished);
    }
    fetch_ref(dir, &source, &target, askpass).map_err(|e| {
        format!("no se pudo traer {REMOTE}/{branch} (¿se ha reescrito su historia?): {e}")
    })?;
    check_task_branch(dir, branch)?;
    let before = rev_parse(dir, "HEAD")?;
    let remote = rev_parse(dir, &target)?;
    if is_ancestor(dir, &remote, &before)? {
        return Ok(RemoteSync::UpToDate);
    }
    if is_ancestor(dir, &before, &remote)? {
        let c = merge_command(dir, branch, &["--ff-only"], &remote);
        let merged = run_heavy(c, "git-merge");
        let checked = merged
            .map_err(|e| format!("no se pudo avanzar hasta {REMOTE}/{branch}: {e}"))
            .and_then(|_| {
                if rev_parse(dir, "HEAD")? != remote || git_state(dir, "MERGE_HEAD")? {
                    return Err(format!("la rama no quedó en {REMOTE}/{branch}"));
                }
                ensure_clean(dir, &format!("tras avanzar hasta {REMOTE}/{branch}"))
            });
        if let Err(e) = checked {
            return Err(undo(dir, &before, e));
        }
        return Ok(RemoteSync::FastForward { head: remote });
    }
    let mut c = merge_command(dir, branch, &["--no-ff", "--no-commit"], &remote);
    set_identity(&mut c, author.bot);
    let merged = run_heavy(c, "git-merge");
    let message = format!("Integra {REMOTE}/{branch} en la rama local de la tarea");
    let info = CommitInfo {
        message: &message,
        issue: author.issue,
        bot: author.bot,
        engine: author.engine,
    };
    Ok(match settle_merge(dir, &before, &remote, merged, &info)? {
        Settled::Conflicts(files) => RemoteSync::Conflicts { files },
        Settled::Integrated(Some(commit)) => RemoteSync::Merged { commit },
        Settled::Integrated(None) => RemoteSync::UpToDate,
    })
}

/// Tras un push fallido: ¿la rama de la tarea en `origin` tiene commits que `HEAD` no
/// incluye? No depende del idioma ni de los `hint:` de git. Ante la duda, `false`.
fn remote_has_foreign_work(dir: &Path, branch: &str, url: &str, askpass: Option<&Askpass>) -> bool {
    if validate_transport_url(url).is_err() {
        return false;
    }
    let alias = format!("omabot-{}:", uuid::Uuid::now_v7());
    #[cfg(test)]
    tests::BEFORE_READ.with(|hook| {
        if let Some(change) = hook.borrow_mut().take() {
            change();
        }
    });
    let mut c = git(dir);
    c.args([
        "ls-remote",
        "--heads",
        &alias,
        &format!("refs/heads/{branch}"),
    ]);
    // Es solo para explicar un fallo: tampoco aquí se va a otro sitio.
    aim(&mut c, &alias, url, &["insteadOf"], true);
    if let Some(a) = askpass {
        a.apply(&mut c);
    }
    let Ok(listed) = run_heavy(c, "git-ls-remote") else {
        return false;
    };
    let Some(sha) = listed.split_whitespace().next() else {
        return false;
    };
    // Un objeto que no está en local tampoco está en HEAD.
    !matches!(is_ancestor(dir, sha, "HEAD"), Ok(true))
}

/// Tras un envío fallido, si `origin` tiene trabajo ajeno. Se lee de su sitio, con la clave que
/// valga allí: la del envío solo si es la misma dirección.
fn foreign_work_after_failure(
    dir: &Path,
    branch: &str,
    credential: Option<&Credential>,
    sent: &PushDestination,
    askpass: Option<&Askpass>,
) -> bool {
    let mut c = git(dir);
    c.args(["remote", "get-url", REMOTE]);
    let Ok(url) = run(c) else {
        return false;
    };
    if url == sent.url {
        return remote_has_foreign_work(dir, branch, &url, askpass);
    }
    askpass_for_url(&url, credential)
        .is_ok_and(|read| remote_has_foreign_work(dir, branch, &url, read.as_ref()))
}

/// Cómo ha quedado una integración tras [`settle_merge`].
#[derive(Debug)]
enum Settled {
    /// Fusión en curso con estos ficheros en conflicto.
    Conflicts(Vec<String>),
    /// Integrada: con el commit de fusión nuevo, o `None` si ya estaba incluida.
    Integrated(Option<String>),
}

/// Cierra lo que haya dejado `git merge --no-commit` de `merged` en `before` (#1331). Solo
/// hay tres salidas válidas: conflictos por resolver, un commit de fusión verificado en
/// `HEAD` o `merged` ya incluida sin nada preparado. Cualquier otra cosa (un error de git o
/// un índice con cambios sin fusión en curso, #1320) devuelve el worktree a `before`.
fn settle_merge(
    dir: &Path,
    before: &str,
    merged_sha: &str,
    merged: Result<String, String>,
    info: &CommitInfo<'_>,
) -> Result<Settled, String> {
    settle_merge_inner(dir, before, merged_sha, merged, info).map_err(|e| undo(dir, before, e))
}

fn settle_merge_inner(
    dir: &Path,
    before: &str,
    merged_sha: &str,
    merged: Result<String, String>,
    info: &CommitInfo<'_>,
) -> Result<Settled, String> {
    let merge_pending = git_state(dir, "MERGE_HEAD")?;
    let mut c = git(dir);
    c.args(["diff", "--name-only", "--diff-filter=U"]);
    let conflicts: Vec<_> = run(c)?.lines().map(str::to_owned).collect();
    if let Err(e) = merged {
        if merge_pending && !conflicts.is_empty() {
            return Ok(Settled::Conflicts(conflicts));
        }
        return Err(format!("no se pudo integrar: {e}"));
    }
    if !conflicts.is_empty() {
        return Err(format!(
            "git dio la integración por buena pero quedan {} fichero(s) en conflicto",
            conflicts.len()
        ));
    }
    if merge_pending {
        if rev_parse(dir, "MERGE_HEAD")? != merged_sha {
            return Err("la fusión en curso no es la esperada".into());
        }
        let full = commit_message(info)?;
        let mut c = git(dir);
        set_identity(&mut c, info.bot);
        c.args(["commit", "--quiet", "--no-verify", "-m", &full]);
        run_heavy(c, "git-commit").map_err(|e| format!("no se pudo confirmar la fusión: {e}"))?;
        let head = rev_parse(dir, "HEAD")?;
        let parents =
            rev_parse(dir, "HEAD^1")? == before && rev_parse(dir, "HEAD^2")? == merged_sha;
        if !parents || git_state(dir, "MERGE_HEAD")? {
            return Err("el commit creado no es la fusión esperada".into());
        }
        ensure_clean(dir, "tras confirmar la fusión")?;
        return Ok(Settled::Integrated(Some(head)));
    }
    ensure_already_included(dir, before, merged_sha)?;
    Ok(Settled::Integrated(None))
}

/// Sin fusión en curso, solo vale «ya estaba incluida»: HEAD igual y nada preparado.
fn ensure_already_included(dir: &Path, before: &str, merged_sha: &str) -> Result<(), String> {
    let staged = {
        let mut c = git(dir);
        c.args(["diff", "--cached", "--name-only", before]);
        run(c)?.lines().filter(|l| !l.is_empty()).count()
    };
    if staged > 0 {
        return Err(format!(
            "git dio la integración por buena sin commit de fusión y con {staged} fichero(s) \
             preparados"
        ));
    }
    if rev_parse(dir, "HEAD")? != before {
        return Err("la cabecera cambió sin commit de fusión".into());
    }
    if !is_ancestor(dir, merged_sha, "HEAD")? {
        return Err("git no integró los cambios y no dejó una fusión en curso".into());
    }
    ensure_clean(dir, "tras integrar")
}

/// Devuelve el worktree a `before` tras el error `e` y explica cómo ha quedado.
fn undo(dir: &Path, before: &str, e: String) -> String {
    match restore_head(dir, before) {
        Ok(()) => {
            format!("{e}. Se ha deshecho la integración: el índice y el worktree están como antes")
        }
        Err(r) => format!(
            "{e}. Además, no se pudo devolver el worktree a {before}: {r}. No confirmes ni \
             empujes hasta revisarlo"
        ),
    }
}

/// Devuelve rama, índice y ficheros versionados a `head` y quita la fusión en curso.
/// Antes de integrar el worktree estaba limpio, así que no se pierde trabajo.
fn restore_head(dir: &Path, head: &str) -> Result<(), String> {
    let mut c = git(dir);
    c.args(["reset", "--hard", "--quiet", head]);
    run_heavy(c, "git-reset")?;
    if rev_parse(dir, "HEAD")? != head || git_state(dir, "MERGE_HEAD")? {
        return Err("la cabecera o la fusión en curso no se restauraron".into());
    }
    ensure_clean(dir, "tras restaurar")
}

fn ensure_clean(dir: &Path, when: &str) -> Result<(), String> {
    let mut c = git(dir);
    c.args(["status", "--porcelain"]);
    let dirty = run(c)?.lines().filter(|l| !l.is_empty()).count();
    if dirty > 0 {
        return Err(format!("quedan {dirty} fichero(s) con cambios {when}"));
    }
    Ok(())
}

fn rev_parse(dir: &Path, rev: &str) -> Result<String, String> {
    let mut c = git(dir);
    c.args([
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{rev}^{{commit}}"),
    ]);
    run(c).map_err(|_| format!("no se pudo resolver {rev}"))
}

/// ¿`ancestor` está en la historia de `rev`? Distingue «no» (código 1) de un error de git.
fn is_ancestor(dir: &Path, ancestor: &str, rev: &str) -> Result<bool, String> {
    let mut c = git(dir);
    c.args(["merge-base", "--is-ancestor", ancestor, rev]);
    let out = c
        .output()
        .map_err(|e| format!("no se pudo ejecutar git: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "no se pudo comparar {ancestor} con {rev}: {}",
            tail(String::from_utf8_lossy(&out.stderr).trim(), 500)
        )),
    }
}

fn git_state(dir: &Path, name: &str) -> Result<bool, String> {
    let mut c = git(dir);
    c.args(["rev-parse", "--path-format=absolute", "--git-path", name]);
    Ok(Path::new(&run(c)?).exists())
}

fn set_identity(c: &mut Command, bot: &str) {
    let (name, email) = bot_identity(bot);
    c.env("GIT_AUTHOR_NAME", &name)
        .env("GIT_AUTHOR_EMAIL", &email)
        .env("GIT_COMMITTER_NAME", &name)
        .env("GIT_COMMITTER_EMAIL", &email);
    // Un huso explícito se guarda en Git, aunque la persona use otro TZ.
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let now = format!("{seconds} +0000");
    c.env("GIT_AUTHOR_DATE", &now)
        .env("GIT_COMMITTER_DATE", &now);
}

fn commit_message(info: &CommitInfo<'_>) -> Result<String, String> {
    // Conserva otros trailers y las referencias distintas cuando la tarea no tiene issue.
    // Elimina también variantes repetidas que el modelo pegó fuera del bloque final.
    let mut refs = Vec::new();
    let mut body = Vec::new();
    for line in info.message.trim().lines() {
        match line
            .split_once(':')
            .map(|(key, value)| (key.trim(), value.trim()))
        {
            Some((key, _))
                if key.eq_ignore_ascii_case("bot") || key.eq_ignore_ascii_case("engine") => {}
            Some((key, value)) if key.eq_ignore_ascii_case("refs") => {
                if info.issue.is_none() {
                    for word in value.split(|c: char| c.is_whitespace() || c == ',') {
                        if let Some(n) = word.strip_prefix('#').and_then(|n| n.parse::<u64>().ok())
                            && !refs.contains(&n)
                        {
                            refs.push(n);
                        }
                    }
                }
            }
            _ => body.push(line),
        }
    }
    if let Some(n) = info.issue {
        refs.push(n);
    }
    let body = body.join("\n");
    if body.trim().is_empty() {
        return Err("el commit necesita un mensaje además de los trailers".into());
    }
    // Git no interpreta trailers en un párrafo que contiene líneas de texto suelto.
    // Se añade un párrafo final, o se conserva el separador si ya quedan otros trailers.
    let body = body.trim();
    let mut out = format!("{body}\n\n");
    if let Some((_, last)) = body.rsplit_once("\n\n")
        && last.lines().all(|l| {
            l.split_once(':').is_some_and(|(key, _)| {
                !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        })
    {
        out.pop();
    }
    if !refs.is_empty() {
        let refs = refs
            .iter()
            .map(|n| format!("#{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("Refs: {refs}\n"));
    }
    let single_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    out.push_str(&format!(
        "Bot: {}\nEngine: {}\n",
        single_line(info.bot),
        single_line(info.engine)
    ));
    Ok(out)
}

/// Adónde envía de verdad `git push origin`, que puede no ser de donde se lee (`pushurl`,
/// `pushInsteadOf`). La dirección completa puede llevar una clave: no se enseña ni se registra.
#[derive(Clone, PartialEq, Eq)]
pub struct PushDestination {
    url: String,
}

impl std::fmt::Debug for PushDestination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PushDestination({} #{})", self.shown(), self.identity())
    }
}

impl PushDestination {
    pub fn of(dir: &Path) -> Result<Self, String> {
        let url = push_url(dir)?;
        validate_transport_url(&url)?;
        Ok(Self { url })
    }

    /// ¿Se le puede preguntar qué tiene sin otro permiso? Solo si está en este equipo o es, por
    /// HTTPS y con el mismo puerto, el servicio que la persona ha conectado a este bot. A cualquier
    /// otro no se le abre conexión ni se le presenta ninguna clave antes de que ella diga que sí.
    /// Por SSH no se puede acreditar que sea ese servicio.
    fn may_be_asked(&self, credential: Option<&Credential>) -> bool {
        explicit_local_path(&self.url)
            || https_host(&self.url)
                .zip(credential)
                .is_some_and(|(host, credential)| same_host(&host, &credential.host))
    }

    /// Para la persona: sin usuario, contraseña ni parámetros.
    pub fn shown(&self) -> String {
        if validate_transport_url(&self.url).is_err() {
            return "dirección no válida".into();
        }
        let host = |authority: &str| {
            let host = authority.rsplit('@').next().unwrap_or(authority);
            host.to_ascii_lowercase()
        };
        if let Some((scheme, rest)) = self.url.split_once("://") {
            if matches!(scheme, "http" | "https") {
                if let Ok(url) = reqwest::Url::parse(&self.url) {
                    let host = url.host_str().unwrap_or("");
                    let port = url
                        .port()
                        .map(|port| format!(":{port}"))
                        .unwrap_or_default();
                    let prefix = if scheme == "http" { "http://" } else { "" };
                    return format!("{prefix}{host}{port}{}", url.path());
                }
                return "dirección no válida".into();
            }
            let rest = rest.split(['?', '#']).next().unwrap_or(rest);
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            let address = format!("{}/{path}", host(authority));
            return match scheme {
                "https" => address,
                _ => format!("{scheme}://{address}"),
            };
        }
        // `usuario@servidor:ruta`, la forma corta de SSH.
        match scp_separator(&self.url) {
            Some(colon) if !self.url[..colon].contains('/') => {
                format!("{}:{}", host(&self.url[..colon]), &self.url[colon + 1..])
            }
            _ if self.url.contains('@') && !self.url.contains('/') => "dirección no válida".into(),
            _ => self.url.clone(),
        }
    }

    /// Identidad del destino entero, tal cual lo entiende Git, para ligar un permiso a él: dos
    /// direcciones que se enseñen igual no comparten permiso. Es un resumen: no lleva la clave.
    pub fn identity(&self) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(self.url.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

fn push_url(dir: &Path) -> Result<String, String> {
    let mut c = git(dir);
    c.args(["remote", "get-url", "--push", "--all", REMOTE]);
    let urls = run(c).map_err(|_| format!("el repositorio no tiene remoto «{REMOTE}»"))?;
    let mut lines = urls.lines().filter(|line| !line.trim().is_empty());
    match (lines.next(), lines.next()) {
        (Some(url), None) => Ok(url.to_owned()),
        (None, _) => Err(format!("«{REMOTE}» no tiene dirección de envío")),
        // Con varias, un solo permiso enviaría el código a todas.
        _ => Err(format!(
            "«{REMOTE}» envía a varios sitios a la vez: no se ha enviado nada"
        )),
    }
}

fn read_url(dir: &Path) -> Result<String, String> {
    let mut c = git(dir);
    c.args(["remote", "get-url", REMOTE]);
    run(c).map_err(|_| "no se pudo resolver el destino de lectura de origin".into())
}

fn explicit_local_path(url: &str) -> bool {
    url.starts_with('/') || url.starts_with("./") || url.starts_with("../")
}

fn scp_separator(url: &str) -> Option<usize> {
    let mut bracketed = false;
    for (index, ch) in url.char_indices() {
        match ch {
            '[' => bracketed = true,
            ']' => bracketed = false,
            '/' if !bracketed => return None,
            ':' if !bracketed => return Some(index),
            _ => {}
        }
    }
    None
}

/// Git puede pasar la URL al auxiliar de transporte como argumento visible.
fn validate_transport_url(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if url.contains('\\') || url.chars().any(char::is_control) {
        return Err("la dirección del remoto no es válida".into());
    }
    if url.starts_with("//") {
        let authority = url.trim_start_matches('/').split('/').next().unwrap_or("");
        if authority.contains('@') {
            return Err("la dirección del remoto es ambigua".into());
        }
    }
    if ["http:", "https:", "ftp:", "ftps:", "ssh:", "file:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix) && !lower.starts_with(&format!("{prefix}//")))
    {
        return Err("el transporte del remoto está mal formado".into());
    }
    if !url.contains("://") && !explicit_local_path(url) {
        if let Some(colon) = scp_separator(url) {
            let first_segment = url[colon + 1..].split('/').next().unwrap_or("");
            if first_segment.contains('@') {
                return Err(
                    "la dirección del remoto es ambigua; usa ssh:// o una ruta con ./".into(),
                );
            }
        } else if url
            .split('/')
            .next()
            .is_some_and(|first| first.contains('@'))
            || url.split_once(':').is_some_and(|(_, rest)| {
                rest.split('/')
                    .next()
                    .is_some_and(|part| part.contains('@'))
            })
        {
            return Err("la dirección del remoto es ambigua; si es una ruta local, usa ./".into());
        }
    }
    if url.split_once("::").is_some_and(|(prefix, _)| {
        !prefix.is_empty()
            && prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    }) {
        return Err("la dirección del remoto utiliza un auxiliar ambiguo".into());
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "https" | "http" | "ssh" | "git" | "file") {
            return Err("el transporte del remoto no está admitido".into());
        }
        if scheme != "file" && rest.split(['/', '?', '#']).next().is_none_or(str::is_empty) {
            return Err("la autoridad de la dirección del remoto no es válida".into());
        }
        if scheme != "http" && scheme != "https" && (rest.contains('?') || rest.contains('#')) {
            return Err("la dirección del remoto contiene consulta o fragmento".into());
        }
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| "la dirección del remoto no es válida".to_owned())?;
        if parsed.password().is_some() || (scheme != "ssh" && !parsed.username().is_empty()) {
            return Err("la dirección del remoto contiene autenticación".into());
        }
    }
    if lower.starts_with("https://") || lower.starts_with("http://") {
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| "la dirección HTTP del remoto no es válida".to_owned())?;
        if !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(
                "la dirección del remoto contiene autenticación, consulta o fragmento; no se ha enviado nada"
                    .into(),
            );
        }
    }
    Ok(())
}

fn tracking_ref(dir: &Path, name: &str) -> Option<String> {
    let mut c = git(dir);
    c.args(["show-ref", "--verify", "--hash", name]);
    run(c).ok()
}

fn update_tracking_ref(dir: &Path, name: &str, new: Option<&str>, old: &str) -> Result<(), String> {
    let mut c = git(dir);
    if let Some(new) = new {
        c.args(["update-ref", name, new, old]);
    } else {
        c.args(["update-ref", "-d", name, old]);
    }
    run(c).map(|_| ())
}

fn tracking_config(dir: &Path, key: &str) -> Option<String> {
    let mut c = git(dir);
    c.args(["config", "--local", "--get", key]);
    run(c).ok()
}

fn set_tracking_config(dir: &Path, key: &str, value: &str) -> Result<(), String> {
    let mut c = git(dir);
    c.args(["config", "--local", key, value]);
    run(c).map(|_| ())
}

fn restore_tracking_config(dir: &Path, key: &str, written: &str, old: Option<&str>) {
    if tracking_config(dir, key).as_deref() != Some(written) {
        return;
    }
    if let Some(old) = old {
        let _ = set_tracking_config(dir, key, old);
    } else {
        let mut c = git(dir);
        c.args(["config", "--local", "--unset", key]);
        let _ = run(c);
    }
}

/// Lo mismo que [`commit_and_push_to`], al sitio que haya configurado.
#[cfg(test)]
pub fn commit_and_push(
    dir: &Path,
    branch: &str,
    info: &CommitInfo<'_>,
    credential: Option<&Credential>,
) -> Result<Pushed, String> {
    commit_and_push_to(
        dir,
        branch,
        info,
        credential,
        &PushDestination::of(dir)?,
        None,
    )
}

/// `git add -A`, commit con trailers (si hay cambios) y push de la rama a `origin`, solo si
/// sigue enviando a `allowed`. Con `approved`, solo se envía lo que ha permitido la persona: ese
/// contenido encima de esa historia.
pub fn commit_and_push_to(
    dir: &Path,
    branch: &str,
    info: &CommitInfo<'_>,
    credential: Option<&Credential>,
    allowed: &PushDestination,
    approved: Option<&Approved>,
) -> Result<Pushed, String> {
    let check_destination = || {
        if PushDestination::of(dir)? == *allowed {
            Ok(())
        } else {
            Err(
                "ha cambiado el sitio al que se envía el código; no se ha enviado nada. Vuelve a \
                 pedir permiso para el nuevo destino"
                    .to_owned(),
            )
        }
    };
    check_destination()?;
    check_task_branch(dir, branch)?;
    validate_transport_url(&allowed.url)?;
    let full = commit_message(info)?;
    let askpass = askpass_for_url(&allowed.url, credential)?;
    let merge_pending = git_state(dir, "MERGE_HEAD")?;

    let mut c = git(dir);
    c.args(["add", "-A"]);
    run_heavy(c, "git-add")?;
    let mut c = git(dir);
    c.args(["diff", "--cached", "--name-only"]);
    let files = run(c)?.lines().filter(|l| !l.is_empty()).count();

    let commit = if files > 0 || merge_pending {
        let mut c = git(dir);
        set_identity(&mut c, info.bot);
        // `full` ya contiene el mensaje completo, incluidos Bot/Engine. Pasarlo
        // con `-m` también en un merge evita depender del mensaje MERGE_MSG.
        c.args(["commit", "--quiet", "-m", &full]);
        run_heavy(c, "git-commit").map_err(|e| format!("git commit falló: {e}"))?;
        let mut c = git(dir);
        c.args(["rev-parse", "HEAD"]);
        Some(run(c)?)
    } else {
        // Nada nuevo: vale si hay commits sin empujar.
        let mut c = git(dir);
        c.args(["rev-list", "--count", "HEAD", "--not", "--remotes"]);
        let ahead: u64 = run(c)?.parse().unwrap_or(0);
        if ahead == 0 {
            return Err(
                "no hay cambios que confirmar ni commits sin empujar: ¿has guardado el trabajo \
                 en el worktree?"
                    .into(),
            );
        }
        None
    };

    let branch_ref = format!("refs/heads/{branch}");
    let remote_ref = format!("refs/remotes/{REMOTE}/{branch}");
    let old_remote = tracking_ref(dir, &remote_ref);
    let read_destination = read_url(dir)?;
    let head_sha = rev_parse(dir, &branch_ref)?;
    if rev_parse(dir, "HEAD")? != head_sha
        || commit
            .as_ref()
            .is_some_and(|prepared| prepared != &head_sha)
    {
        return Err("la rama o el commit preparado han cambiado; no se ha enviado nada".into());
    }
    // Se envía este commit y no la carpeta: lo que cambie después ya no va en él.
    if let Some(approved) = approved
        && !approved.is(
            dir,
            &head_sha,
            commit.is_some().then_some((&full, info.bot)),
        )?
    {
        return Err(
            "ha cambiado algo desde que la persona lo permitió; no se ha enviado nada. Vuelve a \
             pedirlo cuando hayas acabado"
                .into(),
        );
    }
    check_destination()?;
    #[cfg(test)]
    tests::AFTER_CHECK.with(|hook| {
        if let Some(change) = hook.borrow_mut().take() {
            change();
        }
    });
    check_task_branch(dir, branch)?;
    if rev_parse(dir, &branch_ref)? != head_sha {
        return Err("la punta de la rama ha cambiado; no se ha enviado nada".into());
    }
    // Push explícito a la rama, sin --force ni «+», y a la dirección ya comprobada: `origin` se
    // volvería a resolver y podría haber cambiado. El alias es de un solo uso, así que nada de
    // la configuración puede desviarlo, y la dirección va por el entorno, no en los argumentos.
    let alias = format!("omabot-{}:", uuid::Uuid::now_v7());
    let mut c = git(dir);
    c.args([
        "push",
        "--porcelain",
        "--no-follow-tags",
        &alias,
        &format!("{head_sha}:refs/heads/{branch}"),
    ]);
    // Al enviar, Git mira antes `pushInsteadOf`: con el alias entero gana el nuestro. Si la persona
    // ha dicho que sí a ese sitio, no es un sí a donde él mande.
    let kinds = ["pushInsteadOf", "insteadOf"];
    aim(&mut c, &alias, &allowed.url, &kinds, approved.is_some());
    if let Some(a) = &askpass {
        a.apply(&mut c);
    }
    run_heavy(c, "git-push").map_err(|e| {
        if e.contains("rejected")
            || e.contains("non-fast-forward")
            || foreign_work_after_failure(dir, branch, credential, allowed, askpass.as_ref())
        {
            // #1265: la rama remota avanzó; el commit local se conserva.
            format!(
                "git push rechazado: {REMOTE}/{branch} tiene commits que tu rama no incluye. Tu \
                 commit sigue en local: usa task_sync_base para ponerte al día (sin rebase ni \
                 force), pasa los controles y vuelve a task_commit_push. Detalle: {e}"
            )
        } else {
            format!("git push falló: {e}")
        }
    })?;

    #[cfg(test)]
    tests::AFTER_PUSH.with(|hook| {
        if let Some(change) = hook.borrow_mut().take() {
            change();
        }
    });
    let sent_warning = || {
        format!(
            "el código ya se ha enviado a {}, pero no se pudo actualizar su seguimiento; no repitas el envío",
            allowed.shown()
        )
    };
    let same_destinations = || {
        PushDestination::of(dir).ok().as_ref() == Some(allowed)
            && read_url(dir).ok().as_deref() == Some(read_destination.as_str())
    };
    if !same_destinations() {
        if tracking_ref(dir, &remote_ref).as_deref() == Some(head_sha.as_str()) {
            #[cfg(test)]
            tests::AFTER_DESTINATION_TRACKING_REF_READ.with(|hook| {
                if let Some(change) = hook.borrow_mut().take() {
                    change();
                }
            });
            let _ = update_tracking_ref(dir, &remote_ref, old_remote.as_deref(), &head_sha);
        }
        return Err(sent_warning());
    }
    let absent = "0".repeat(head_sha.len());
    let tracked_after_push = tracking_ref(dir, &remote_ref);
    #[cfg(test)]
    tests::AFTER_TRACKING_REF_READ.with(|hook| {
        if let Some(change) = hook.borrow_mut().take() {
            change();
        }
    });
    if tracked_after_push.as_deref() != Some(head_sha.as_str()) {
        if tracked_after_push != old_remote {
            // Un proceso concurrente movió la ref a otro valor; no lo sobrescribimos.
            return Err(sent_warning());
        }
        update_tracking_ref(
            dir,
            &remote_ref,
            Some(&head_sha),
            old_remote.as_deref().unwrap_or(&absent),
        )
        .map_err(|_| sent_warning())?;
    }
    if !same_destinations() {
        let _ = update_tracking_ref(dir, &remote_ref, old_remote.as_deref(), &head_sha);
        return Err(sent_warning());
    }
    let remote_key = format!("branch.{branch}.remote");
    let merge_key = format!("branch.{branch}.merge");
    let old_remote_config = tracking_config(dir, &remote_key);
    let old_merge_config = tracking_config(dir, &merge_key);
    let merge_value = format!("refs/heads/{branch}");
    let configured = set_tracking_config(dir, &remote_key, REMOTE)
        .and_then(|_| set_tracking_config(dir, &merge_key, &merge_value));
    #[cfg(test)]
    tests::AFTER_TRACKING.with(|hook| {
        if let Some(change) = hook.borrow_mut().take() {
            change();
        }
    });
    // La última comprobación deja una ventana aceptada para este estado local: no envía código ni claves.
    if configured.is_err() || !same_destinations() {
        let _ = update_tracking_ref(dir, &remote_ref, old_remote.as_deref(), &head_sha);
        restore_tracking_config(dir, &remote_key, REMOTE, old_remote_config.as_deref());
        restore_tracking_config(dir, &merge_key, &merge_value, old_merge_config.as_deref());
        return Err(sent_warning());
    }
    Ok(Pushed {
        branch: branch.to_owned(),
        commit,
        head_sha,
        files,
        askpass: askpass.is_some(),
    })
}

/// Lo que saldría de la carpeta al entregarla ahora (#1765): su contenido y la historia que tiene
/// debajo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Approved {
    pub(crate) tree: String,
    pub(crate) head: String,
    /// La fusión a medio confirmar, si la hay: su otro lado también se enviaría.
    merging: Vec<String>,
}

impl Approved {
    pub(crate) fn now(dir: &Path) -> Result<Self, String> {
        let mut c = git(dir);
        c.args(["rev-parse", "--git-path", "MERGE_HEAD"]);
        let merging = match std::fs::read_to_string(dir.join(run(c)?)) {
            Ok(heads) => heads.lines().map(str::to_owned).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("no se pudo leer la fusión pendiente: {e}")),
        };
        Ok(Self {
            tree: content_fingerprint(dir)?,
            head: rev_parse(dir, "HEAD")?,
            merging,
        })
    }

    /// `commit` es lo permitido: su cabecera tal cual o, si esta operación ha hecho uno (`ours`: su
    /// mensaje y su bot), un solo commit encima con ese contenido. Se mira todo lo que un commit
    /// puede decir, no quién lo puso ahí: uno cambiado a la vez por otro programa solo pasa si es
    /// igual.
    fn is(&self, dir: &Path, commit: &str, ours: Option<(&String, &str)>) -> Result<bool, String> {
        if commit == self.head {
            let mut c = git(dir);
            c.args(["rev-parse", "--verify", &format!("{commit}^{{tree}}")]);
            return Ok(run(c)? == self.tree);
        }
        let Some((message, bot)) = ours else {
            return Ok(false);
        };
        let mut c = git(dir);
        c.args(["cat-file", "commit", commit]);
        let object = run(c)?;
        let (head, said) = object.split_once("\n\n").unwrap_or((&object, ""));
        let (name, email) = bot_identity(bot);
        let who = format!("{name} <{email}> ");
        let mut expected = vec![format!("tree {}", self.tree)];
        expected.extend(
            std::iter::once(&self.head)
                .chain(&self.merging)
                .map(|parent| format!("parent {parent}")),
        );
        let mut lines = head.lines();
        // Ninguna cabecera de más: también se envían.
        Ok(expected.iter().all(|line| lines.next() == Some(line))
            && ["author ", "committer "].iter().all(|kind| {
                let line = lines.next().and_then(|line| line.strip_prefix(kind));
                line.is_some_and(|line| line.starts_with(&who))
            })
            && lines.next().is_none()
            && same_message(said, message))
    }
}

/// Git quita los espacios del final de cada línea y las líneas vacías repetidas o de los extremos.
fn same_message(one: &str, other: &str) -> bool {
    let clean = |text: &str| {
        let mut lines: Vec<String> = Vec::new();
        for line in text.lines().map(str::trim_end) {
            if !(line.is_empty() && lines.last().is_none_or(String::is_empty)) {
                lines.push(line.to_owned());
            }
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    };
    clean(one) == clean(other)
}

/// Hace que `alias`, de un solo uso, sea `url` para Git y para nadie más: nada de la configuración
/// puede desviarlo. Va por el entorno, no en los argumentos, porque puede llevar una clave. Con
/// `stay`, tampoco se va a donde ese sitio mande: se prohíbe para esa dirección exacta, que gana a
/// cualquier ajuste más general del repositorio o de la persona.
fn aim(c: &mut Command, alias: &str, url: &str, kinds: &[&str], stay: bool) {
    let mut settings: Vec<(String, &str)> = kinds
        .iter()
        .map(|kind| (format!("url.{url}.{kind}"), alias))
        .collect();
    if stay {
        settings.push(("http.followRedirects".into(), "false"));
        settings.push((format!("http.{url}.followRedirects"), "false"));
    }
    c.env("GIT_CONFIG_COUNT", settings.len().to_string());
    for (n, (key, value)) in settings.iter().enumerate() {
        c.env(format!("GIT_CONFIG_KEY_{n}"), key)
            .env(format!("GIT_CONFIG_VALUE_{n}"), value);
    }
}

type Outgoing = (Vec<String>, Vec<String>);

/// Lo que se espera al destino. Menos que la tarjeta que lo enseña: cuando ella deja de esperar, ya
/// no queda una conexión abierta con la clave.
const ASKING: Duration = Duration::from_secs(15);

/// Las ramas que anuncia `url`, y solo él: con un alias de un solo uso nada de la configuración
/// puede desviarlo, y si responde que está en otro sitio, no se va allí.
fn announced(
    dir: &Path,
    url: &str,
    askpass: Option<&Askpass>,
    limit: Duration,
) -> Result<String, String> {
    let alias = format!("omabot-{}:", uuid::Uuid::now_v7());
    let mut c = git(dir);
    // Alguien espera la tarjeta: si no contesta en unos segundos, no se sabe y ya está.
    c.args(["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=10"]);
    c.args(["ls-remote", "--heads", &alias]);
    aim(&mut c, &alias, url, &["insteadOf"], true);
    if let Some(a) = askpass {
        a.apply(&mut c);
    }
    heavy(c, "git-ls-remote", Some(limit))
}

/// Lo que le falta al destino: los títulos de los commits y todos los archivos que tocan, también
/// los que uno añade y otro quita, y los de una fusión sin confirmar. Se le pregunta a él qué ramas
/// tiene: las copias locales pueden ser de algo que ya borró. `None` si no contesta o si no se le
/// puede preguntar todavía (ver [`PushDestination::may_be_asked`]).
pub(crate) fn outgoing(
    dir: &Path,
    credential: Option<&Credential>,
    destination: &PushDestination,
) -> Result<Option<Outgoing>, String> {
    if !destination.may_be_asked(credential) {
        return Ok(None);
    }
    let url = &destination.url;
    let askpass = askpass_for_url(url, credential)?;
    let Ok(listed) = announced(dir, url, askpass.as_ref(), ASKING) else {
        return Ok(None);
    };
    // De lo que tiene y aquí no está no se puede restar nada.
    let has: Vec<String> = listed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|sha| {
            let mut c = git(dir);
            c.args(["cat-file", "-e", &format!("{sha}^{{commit}}")]);
            run(c).is_ok()
        })
        .map(str::to_owned)
        .collect();
    let merging = Approved::now(dir)?.merging;
    let log = |args: &[&str]| {
        let mut c = git(dir);
        c.args(["-c", "core.quotePath=false", "log"]);
        c.args(args).arg("HEAD").args(&merging);
        c.arg("--not").args(&has);
        let lines = run(c)?.lines().map(str::to_owned).collect::<Vec<_>>();
        Ok::<_, String>(lines.into_iter().filter(|line| !line.is_empty()).collect())
    };
    let titles = log(&["--format=%s"])?;
    Ok(Some((titles, log(&["--format=", "--name-only", "-m"])?)))
}

/// Para `pr_create`: el trabajo está confirmado y empujado. Devuelve el SHA de cabecera.
pub fn pushed_head(dir: &Path, branch: &str) -> Result<String, String> {
    let mut c = git(dir);
    c.args(["status", "--porcelain"]);
    let dirty = run(c)?.lines().count();
    if dirty > 0 {
        return Err(format!(
            "hay {dirty} ficheros con cambios sin confirmar: usa antes task_commit_push"
        ));
    }
    let mut c = git(dir);
    c.args(["rev-parse", "HEAD"]);
    let head = run(c)?;
    let mut c = git(dir);
    c.args([
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("refs/remotes/{REMOTE}/{branch}"),
    ]);
    match run(c) {
        Ok(remote) if remote == head => Ok(head),
        Ok(_) => Err(format!(
            "la rama {branch} tiene commits sin empujar: usa antes task_commit_push"
        )),
        Err(_) => Err(format!(
            "la rama {branch} no está en {REMOTE}: usa antes task_commit_push"
        )),
    }
}

/// Huella del contenido del worktree: el árbol de git que saldría de confirmar todo ahora
/// (`git add -A` en un índice temporal y `git write-tree`). No cambia al confirmar ni al
/// empujar, solo al cambiar ficheros, así que sirve para no repetir controles sobre lo mismo.
/// Respeta `.gitignore` (`target/` y compañía no cuentan).
pub fn content_fingerprint(dir: &Path) -> Result<String, String> {
    let temp =
        tempfile::tempdir().map_err(|e| format!("no se pudo crear el índice temporal: {e}"))?;
    snapshot_tree(dir, &temp.path().join("index"), None)
}

/// Con un almacén temporal, también los blobs y árboles nuevos quedan fuera del repositorio.
pub(crate) fn snapshot_tree(
    dir: &Path,
    index: &Path,
    objects: Option<&Path>,
) -> Result<String, String> {
    let with_index = |args: &[&str]| {
        let mut c = if let Some(objects) = objects {
            let mut c = crate::safegit::git_for_inspection(dir);
            c.env("GIT_OBJECT_DIRECTORY", objects);
            c
        } else {
            git(dir)
        };
        c.env("GIT_INDEX_FILE", index);
        c.args(args);
        if matches!(args.first(), Some(&"add" | &"write-tree")) {
            run_heavy(c, "git-huella")
        } else {
            run(c)
        }
    };
    // Sin HEAD (repositorio vacío) se parte de un índice vacío.
    if with_index(&["read-tree", "HEAD"]).is_err() {
        with_index(&["read-tree", "--empty"])?;
    }
    with_index(&["add", "-A"])?;
    with_index(&["write-tree"])
}

/// Servidor (con puerto) de una URL `https://…`; `None` para SSH, rutas locales, etc.
pub fn https_host(url: &str) -> Option<String> {
    if !url.starts_with("https://") || url.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let parsed = reqwest::Url::parse(url).ok()?;
    if parsed.scheme() != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// ¿Es el servicio de la clave? Servidor y puerto exactos; solo `api.github.com` sirve git en
/// otro (`github.com`). Un `api.` de un servidor propio puede ser de otra gente.
fn same_host(remote: &str, forge: &str) -> bool {
    let origin = |host: &str| {
        let url = reqwest::Url::parse(&format!("https://{host}/")).ok()?;
        let name = match url.host_str()? {
            "api.github.com" => "github.com",
            name => name,
        };
        Some((name.to_owned(), url.port_or_known_default()))
    };
    origin(remote).is_some_and(|remote| origin(forge) == Some(remote))
}

/// La clave para leer de `origin`.
fn askpass_for(dir: &Path, credential: Option<&Credential>) -> Result<Option<Askpass>, String> {
    let mut c = git(dir);
    c.args(["remote", "get-url", REMOTE]);
    let remote_url = run(c).map_err(|_| format!("el repositorio no tiene remoto «{REMOTE}»"))?;
    askpass_for_url(&remote_url, credential)
}

/// La clave solo viaja a su servicio: se elige por la dirección que se va a usar.
fn askpass_for_url(url: &str, credential: Option<&Credential>) -> Result<Option<Askpass>, String> {
    credential
        .filter(|cred| https_host(url).is_some_and(|host| same_host(&host, &cred.host)))
        .map(Askpass::new)
        .transpose()
}

/// `GIT_ASKPASS` temporal: un guion sin secretos (lee el token del entorno del proceso git)
/// en un directorio privado que se borra al terminar.
struct Askpass {
    dir: PathBuf,
    script: PathBuf,
    username: String,
    token: String,
}

impl Askpass {
    fn new(cred: &Credential) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("omabot-askpass-{}", uuid::Uuid::now_v7()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("GIT_ASKPASS: {e}"))?;
        let script = dir.join("askpass.sh");
        let body = format!(
            "#!/bin/sh\ncase \"$1\" in\n  Username*|username*) printf '%s\\n' \"${ENV_USER}\" ;;\n  \
             *) printf '%s\\n' \"${ENV_PASS}\" ;;\nesac\n"
        );
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&script)
            .and_then(|mut f| f.write_all(body.as_bytes()));
        let askpass = Self {
            dir,
            script,
            username: cred.username.clone(),
            token: cred.token.clone(),
        };
        written.map_err(|e| format!("GIT_ASKPASS: {e}"))?;
        #[cfg(test)]
        tests::observe_askpass(&askpass);
        Ok(askpass)
    }

    fn apply(&self, c: &mut Command) {
        c.env("GIT_ASKPASS", &self.script)
            .env(ENV_USER, &self.username)
            .env(ENV_PASS, &self.token);
    }
}

impl Drop for Askpass {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::worktrees::tests::{Repo, git_in};
    use omabot_proto::TaskId;

    thread_local! {
        /// Lo que otro proceso haría justo después de la última comprobación del destino.
        pub(super) static AFTER_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
        pub(super) static AFTER_PUSH: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
        /// Cambio concurrente entre leer la ref y restaurarla tras un cambio de destino.
        pub(super) static AFTER_DESTINATION_TRACKING_REF_READ:
            std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
        /// Cambio concurrente de la ref después de leerla y antes del compare-and-swap.
        pub(super) static AFTER_TRACKING_REF_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
        pub(super) static AFTER_TRACKING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
        pub(super) static BEFORE_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Repo con remoto bare `origin` (con `main` empujada) y el worktree de una tarea.
    pub(crate) struct Setup {
        pub repo: Repo,
        pub remote: tempfile::TempDir,
        _root: tempfile::TempDir,
        pub wt: crate::worktrees::Created,
    }

    impl Setup {
        pub(crate) fn new() -> Self {
            let repo = Repo::new();
            let remote = tempfile::tempdir().unwrap();
            git_in(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
            git_in(
                repo.path(),
                &["remote", "add", "origin", &remote.path().to_string_lossy()],
            );
            git_in(repo.path(), &["push", "-q", "origin", "main"]);
            let root = tempfile::tempdir().unwrap();
            let wt = crate::worktrees::create(
                root.path(),
                repo.path(),
                TaskId::now_v7(),
                "Saludo",
                None,
            )
            .unwrap();
            Self {
                repo,
                remote,
                _root: root,
                wt,
            }
        }
    }

    fn info(message: &str) -> CommitInfo<'_> {
        CommitInfo {
            message,
            issue: Some(48),
            bot: "Pixel",
            engine: "fake",
        }
    }

    const AUTH_TEST: &str = "OMABOT_TEST_PUSH_HTTPS_HIJO";
    const AUTH_TOKEN: &str = "clave-ficticia-de-push";

    #[test]
    fn git_failure_hides_the_askpass_token() {
        for diagnostic in [
            "fatal: el remoto rechazó \"$OMABOT_GIT_PASSWORD\" >&2",
            "fatal: no se pudo acceder a \"https://usuario:clave%2Fficticia@host.invalid/repo\"",
        ] {
            let mut command = Command::new("sh");
            command
                .args(["-c", &format!("printf '%s\\n' {diagnostic}; exit 128")])
                .env(ENV_PASS, "clave/ficticia");
            let error = run_heavy(command, "git-push").unwrap_err();
            assert!(error.starts_with("fatal:"));
            assert!(
                !error.contains("clave/ficticia") && !error.contains("clave%2Fficticia"),
                "el diagnóstico contiene la credencial"
            );
            assert!(error.contains("[REDACTADO]"));
        }
    }

    fn failed_git_output(stderr: String) -> std::process::Output {
        use std::os::unix::process::ExitStatusExt as _;

        std::process::Output {
            status: std::process::ExitStatus::from_raw(128 << 8),
            stdout: Vec::new(),
            stderr: stderr.into_bytes(),
        }
    }

    #[test]
    fn git_failure_omits_output_for_short_credentials() {
        for (operation, token) in [("git-fetch", "a"), ("git-push", "éñ")] {
            let out = failed_git_output(format!("fatal: se rechazó {token}"));
            let expected = format!("{operation} falló ({})", out.status);
            assert_eq!(git_output(Ok(out), operation, Some(token)), Err(expected));
        }
    }

    #[test]
    fn git_failure_redacts_before_truncating_the_diagnostic() {
        let token = "inicio-marcador-ficticio-final";
        let suffix = "x".repeat(1498);
        let out = failed_git_output(format!("fatal: {token}{suffix}"));
        assert_eq!(
            git_output(Ok(out), "git-push", Some(token)),
            Err(format!("…O]{suffix}"))
        );
    }

    thread_local! {
        static ASKPASS_CREATED: std::cell::RefCell<Option<Vec<(PathBuf, String)>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(super) fn observe_askpass(askpass: &Askpass) {
        ASKPASS_CREATED.with_borrow_mut(|probe| {
            if let Some(paths) = probe {
                paths.push((
                    askpass.dir.clone(),
                    std::fs::read_to_string(&askpass.script).unwrap(),
                ));
            }
        });
    }

    struct HttpsServer(std::process::Child);

    impl Drop for HttpsServer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn authenticated_push_uses_temporary_askpass_only_for_its_https_host() {
        use std::time::Instant;

        if std::env::var_os(AUTH_TEST).is_none() {
            let home = tempfile::tempdir().unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    concat!(
                        module_path!(),
                        "::authenticated_push_uses_temporary_askpass_only_for_its_https_host"
                    )
                    .trim_start_matches("omabotd::"),
                ])
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("HOME", home.path())
                .env("TMPDIR", home.path())
                .env("LC_ALL", "C")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("OMABOT_HEAVY_GIT_TIMEOUT_SECS", "10")
                .env(AUTH_TEST, "1");
            let output = child.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
            return;
        }

        let s = Setup::new();
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        std::fs::create_dir(root.join("repos")).unwrap();
        let remote = root.join("repos/prueba.git");
        git_in(
            root,
            &[
                "clone",
                "-q",
                "--bare",
                s.remote.path().to_str().unwrap(),
                remote.to_str().unwrap(),
            ],
        );
        let cert = Command::new("openssl")
            .current_dir(root)
            .args([
                "req",
                "-config",
                "/dev/null",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=127.0.0.1",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-keyout",
                "key.pem",
                "-out",
                "cert.pem",
            ])
            .output()
            .unwrap();
        assert!(
            cert.status.success(),
            "no se pudo generar el certificado ficticio"
        );
        let mut server = HttpsServer(
            Command::new("python3")
                .args(["-IB", "-c", include_str!("devgit_test_https.py")])
                .arg(root)
                .spawn()
                .unwrap(),
        );
        let started = Instant::now();
        let port = loop {
            if let Ok(value) = std::fs::read_to_string(root.join("puerto"))
                && let Ok(port) = value.parse::<u16>()
            {
                break port;
            }
            assert!(
                server.0.try_wait().unwrap().is_none(),
                "no arrancó el servidor HTTPS local"
            );
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "el servidor HTTPS local no respondió"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let host = format!("127.0.0.1:{port}");
        let url = format!("https://{host}/repos/prueba.git");
        let wt = &s.wt.path;
        let branch = &s.wt.branch;
        git_in(wt, &["remote", "set-url", REMOTE, &url]);
        git_in(
            wt,
            &[
                "config",
                "http.sslCAInfo",
                root.join("cert.pem").to_str().unwrap(),
            ],
        );
        git_in(wt, &["config", "http.lowSpeedLimit", "1"]);
        git_in(wt, &["config", "http.lowSpeedTime", "4"]);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();

        let good = Credential {
            username: "bot-prueba".into(),
            token: AUTH_TOKEN.into(),
            host,
        };
        let wrong = Credential {
            token: "clave-ficticia-no-valida".into(),
            ..good.clone()
        };
        let foreign = Credential {
            host: "otra-forja.invalid".into(),
            ..good.clone()
        };
        let reference = format!("refs/heads/{branch}");
        let initial_refs = git_in(&remote, &["show-ref"]);
        for (credential, sent, succeeds) in [
            (None, false, false),
            (Some(&wrong), true, false),
            (Some(&foreign), false, false),
            (Some(&good), true, true),
        ] {
            std::fs::write(root.join("intentos"), "").unwrap();
            ASKPASS_CREATED.with_borrow_mut(|probe| *probe = Some(Vec::new()));
            let started = Instant::now();
            let result = commit_and_push(wt, branch, &info("Prueba HTTPS"), credential);
            assert!(
                started.elapsed() < Duration::from_secs(15),
                "el push no terminó a tiempo"
            );
            let captured = ASKPASS_CREATED.with_borrow_mut(|probe| probe.take().unwrap());
            assert_eq!(captured.len(), usize::from(sent));
            for (dir, body) in captured {
                assert!(
                    dir.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("omabot-askpass-")
                );
                assert!(!dir.exists());
                assert!(body.contains(ENV_PASS));
                assert!(!body.contains(AUTH_TOKEN) && !body.contains(&wrong.token));
            }
            let attempts = std::fs::read_to_string(root.join("intentos")).unwrap();
            assert!(attempts.lines().any(|a| a == "ausente"));
            if succeeds {
                let pushed = result.unwrap();
                assert!(pushed.askpass);
                assert_eq!(git_in(&remote, &["rev-parse", &reference]), pushed.head_sha);
                assert!(attempts.lines().any(|a| a == "correcta"));
                assert!(
                    git_in(&remote, &["show-ref"])
                        .lines()
                        .any(|line| initial_refs == line)
                );
            } else {
                let error = result.unwrap_err();
                assert!(error.contains("git push falló"));
                // El 401 de prueba no refleja la credencial. Esto comprueba que
                // el fallo normal no la expone, no que se redacte un diagnóstico
                // que ya la contenga.
                assert!(!error.contains(AUTH_TOKEN) && !error.contains(&wrong.token));
                assert_eq!(git_in(&remote, &["show-ref"]), initial_refs);
                assert!(!attempts.lines().any(|a| a == "correcta"));
                assert_eq!(attempts.lines().any(|a| a == "otra"), sent);
            }
            for value in [
                git_in(wt, &["config", "--list", "--show-origin"]),
                std::fs::read_to_string(s.repo.path().join(".git/config")).unwrap(),
                git_in(wt, &["remote", "get-url", REMOTE]),
            ] {
                assert!(!value.contains(AUTH_TOKEN) && !value.contains(&wrong.token));
            }
            assert_eq!(git_in(wt, &["remote", "get-url", REMOTE]), url);
        }
    }

    /// La huella cambia con el contenido, no con el commit, y no mira lo ignorado.
    #[test]
    fn fingerprint_follows_content_not_commits() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        let clean = content_fingerprint(wt).unwrap();
        assert_eq!(clean, git_in(wt, &["rev-parse", "HEAD^{tree}"]).trim());
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        let dirty = content_fingerprint(wt).unwrap();
        assert_ne!(dirty, clean);
        // El índice de verdad no se toca.
        assert!(
            git_in(wt, &["diff", "--cached", "--name-only"])
                .trim()
                .is_empty()
        );
        commit_and_push(wt, branch, &info("Añade saludo"), None).unwrap();
        assert_eq!(content_fingerprint(wt).unwrap(), dirty);
        std::fs::write(wt.join(".gitignore"), "target/\n").unwrap();
        let ignored = content_fingerprint(wt).unwrap();
        std::fs::create_dir_all(wt.join("target")).unwrap();
        std::fs::write(wt.join("target/x"), "binario").unwrap();
        assert_eq!(content_fingerprint(wt).unwrap(), ignored);
    }

    #[test]
    fn bot_identity_slug() {
        assert_eq!(
            bot_identity("Pixel"),
            ("Pixel (omaBOT)".into(), "pixel@bots.omabot.invalid".into())
        );
        assert_eq!(bot_identity("Señor Ñu 2").1, "seor-u-2@bots.omabot.invalid");
        assert_eq!(bot_identity("🐙").1, "bot@bots.omabot.invalid");
    }

    /// Una sustitución tardía de la rama no puede enviar una cabecera distinta.
    #[test]
    fn a_late_branch_change_aborts_without_push() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_CHECK.with(|hook| {
            let wt = wt.clone();
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(&wt, &["switch", "-c", "otra-rama"]);
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        assert!(commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).is_err());
        let remote_branches = git_in(s.remote.path(), &["branch", "--list"]);
        assert!(!remote_branches.contains(&s.wt.branch));
    }

    #[test]
    fn a_late_branch_tip_change_aborts_without_push() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_CHECK.with(|hook| {
            let wt = wt.clone();
            let branch = s.wt.branch.clone();
            *hook.borrow_mut() = Some(Box::new(move || {
                let parent = git_in(&wt, &["rev-parse", "HEAD^"]);
                git_in(
                    &wt,
                    &["update-ref", &format!("refs/heads/{branch}"), &parent],
                );
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        assert!(commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).is_err());
        assert!(!git_in(s.remote.path(), &["branch", "--list"]).contains(&s.wt.branch));
    }

    /// Aunque `origin` cambie tras la última comprobación, el envío va a la dirección permitida.
    #[test]
    fn a_late_change_of_origin_cannot_redirect_the_push() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let other = tempfile::tempdir().unwrap();
        git_in(other.path(), &["init", "-q", "--bare", "-b", "main"]);
        let allowed = PushDestination::of(wt).unwrap();
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        // El propio commit cambia la configuración: `insteadOf` desvía cualquier dirección
        // conocida y `get-url` lo vería, así que se prueba el envío con todo lo demás igual.
        let url = other.path().to_string_lossy();
        AFTER_CHECK.with(|hook| {
            let (wt, url) = (wt.clone(), url.to_string());
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(&wt, &["remote", "set-url", REMOTE, &url]);
                git_in(&wt, &["config", "--add", "remote.origin.pushurl", &url]);
                git_in(&wt, &["config", &format!("url.{url}.insteadOf"), "/"]);
                git_in(
                    &wt,
                    &["config", &format!("url.{url}.pushInsteadOf"), "omabot-"],
                );
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        let error = commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).unwrap_err();
        assert!(error.contains("ya se ha enviado"));
        let head_sha = git_in(wt, &["rev-parse", "HEAD"]);
        let head = |dir: &Path| git_in(dir, &["branch", "--list", "--format=%(objectname)"]);
        assert!(head(s.remote.path()).contains(&head_sha));
        assert!(!head(other.path()).contains(&head_sha));
        assert!(tracking_ref(wt, &format!("refs/remotes/origin/{}", s.wt.branch)).is_none());
    }

    /// Entre el commit y la lectura de su SHA, otro lo cambia por uno con el mismo contenido y los
    /// mismos padres, pero otro mensaje, autor o cabecera.
    #[test]
    fn a_replaced_commit_must_say_the_same() {
        let s = Setup::new();
        let wt = s.wt.path.as_path();
        std::fs::write(wt.join("uno.txt"), "uno").unwrap();
        let approved = Approved::now(wt).unwrap();
        let info = info("Uno");
        let full = commit_message(&info).unwrap();
        git_in(wt, &["add", "-A"]);
        let (name, email) = bot_identity(info.bot);
        let commit = |message: &str, author: &str| {
            let (user, mail) = (format!("user.name={author}"), format!("user.email={email}"));
            let tree = git_in(wt, &["write-tree"]);
            let args = ["-c", &user, "-c", &mail, "commit-tree", tree.trim(), "-p"];
            let mut args = args.to_vec();
            args.extend([approved.head.as_str(), "-m", message]);
            git_in(wt, &args).trim().to_owned()
        };
        let is = |sha: &str, ours| approved.is(wt, sha, ours).unwrap();
        let ours = Some((&full, info.bot));
        assert!(is(&commit(&full, &name), ours));
        assert!(
            !is(&commit(&full, &name), None),
            "no lo ha hecho esta operación"
        );
        assert!(!is(&commit("algo que no se enseñó", &name), ours));
        assert!(!is(&commit(&format!("{full}\nmás"), &name), ours));
        assert!(!is(&commit(&full, "Otra persona"), ours));
    }

    /// Antes de que la persona diga que sí no se abre ninguna conexión a un sitio que ella no ha
    /// conectado, ni con la clave de otro.
    #[test]
    fn an_unknown_destination_is_not_contacted_before_the_yes() {
        let s = Setup::new();
        let wt = s.wt.path.as_path();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let credential = |host: &str| Credential {
            username: "bot".into(),
            token: "ficticio".into(),
            host: host.into(),
        };
        let forge = credential("forja.ejemplo");
        // El mismo servidor, conectado en otro puerto, es otro servicio.
        let same_machine = credential("127.0.0.1");
        for url in [
            format!("https://127.0.0.1:{port}/a/b.git"),
            format!("ssh://git@127.0.0.1:{port}/a/b.git"),
        ] {
            let to = PushDestination { url };
            for credential in [None, Some(&forge), Some(&same_machine)] {
                assert_eq!(outgoing(wt, credential, &to).unwrap(), None);
            }
        }
        assert!(server.accept().is_err(), "ha recibido una conexión");
        for (url, asked) in [
            ("https://forja.ejemplo/a/b.git", true),
            ("https://forja.ejemplo:8443/a/b.git", false),
            ("https://forja.ejemplo.otro/a/b.git", false),
            ("http://forja.ejemplo/a/b.git", false),
            ("ssh://git@forja.ejemplo/a/b.git", false),
            ("ssh://git@forja.ejemplo:2222/a/b.git", false),
            ("git@forja.ejemplo:a/b.git", false),
            ("git@otra.ejemplo:forja.ejemplo/b.git", false),
        ] {
            let to = PushDestination { url: url.into() };
            assert_eq!(to.may_be_asked(Some(&forge)), asked, "{url}");
            assert!(!to.may_be_asked(None), "{url}");
        }
        // Dos direcciones que empiezan igual son dos servidores.
        let six = credential("[2001:db8::1]");
        for (url, asked) in [
            ("https://[2001:db8::1]/a/b.git", true),
            ("https://[2001:db8::2]/a/b.git", false),
            ("https://[2001:db8::1]:8443/a/b.git", false),
        ] {
            let to = PushDestination { url: url.into() };
            assert_eq!(to.may_be_asked(Some(&six)), asked, "{url}");
        }
    }

    /// El servicio permitido responde que está en otro sitio: no se va, ni al preguntar ni al enviar.
    #[test]
    fn a_redirect_is_not_followed() {
        use std::io::{Read, Write};
        use std::net::{SocketAddr, TcpListener};
        use std::sync::atomic::{AtomicUsize, Ordering};
        /// Contesta siempre `reply` y cuenta las conexiones.
        fn serve(reply: String) -> (SocketAddr, std::sync::Arc<AtomicUsize>) {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = server.local_addr().unwrap();
            let count = std::sync::Arc::new(AtomicUsize::new(0));
            let seen = count.clone();
            std::thread::spawn(move || {
                for mut stream in server.incoming().flatten() {
                    seen.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.read(&mut [0; 4096]);
                    let _ = stream.write_all(reply.as_bytes());
                }
            });
            (address, count)
        }
        let end = "Content-Length: 0\r\nConnection: close\r\n\r\n";
        let (elsewhere, reached) = serve(format!("HTTP/1.1 404 No\r\n{end}"));
        let (service, asked) = serve(format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{elsewhere}/a/b.git/info/refs\r\n{end}"
        ));
        let url = format!("http://{service}/a/b.git");
        let times = |count: &AtomicUsize| count.load(Ordering::SeqCst);
        let s = Setup::new();
        let wt = s.wt.path.as_path();
        // Un ajuste para ese servidor que las permite, en el repositorio.
        let setting = format!("http.http://{service}/.followRedirects");
        git_in(wt, &["config", &setting, "true"]);
        assert!(announced(wt, &url, None, ASKING).is_err());
        assert_eq!((times(&asked), times(&reached)), (1, 0), "al preguntar");

        // Se lee y se envía al mismo sitio: tras fallar el envío, se le consulta otra vez.
        git_in(wt, &["config", "remote.origin.url", &url]);
        std::fs::write(wt.join("uno.txt"), "uno").unwrap();
        let approved = Approved::now(wt).unwrap();
        let to = PushDestination { url };
        let info = info("Uno");
        assert!(commit_and_push_to(wt, &s.wt.branch, &info, None, &to, Some(&approved)).is_err());
        assert!(times(&asked) > 2, "faltan el envío o la consulta posterior");
        assert_eq!(times(&reached), 0, "al enviar");
    }

    /// Un servicio que contesta con cuentagotas no es lento para Git, pero tampoco se le espera: al
    /// vencer el plazo se corta la conexión, no solo la espera.
    #[test]
    fn asking_the_destination_is_cut_at_its_limit() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a/b.git", server.local_addr().unwrap());
        let (closed, seen) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n");
            while stream.write_all(b"X-Espera: otro poco\r\n").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = closed.send(());
        });
        let s = Setup::new();
        let started = std::time::Instant::now();
        assert!(announced(&s.wt.path, &url, None, Duration::from_secs(1)).is_err());
        assert!(started.elapsed() < Duration::from_secs(8));
        seen.recv_timeout(Duration::from_secs(5))
            .expect("la conexión sigue abierta");
    }

    /// Se cuenta lo que le falta al destino de verdad: no vale otro remoto, ni una copia local de
    /// una rama que ya borró. También lo de una fusión sin confirmar. Si no contesta, no se sabe.
    #[test]
    fn the_history_shown_is_the_one_the_destination_lacks() {
        let s = Setup::new();
        let wt = s.wt.path.as_path();
        let to = PushDestination::of(wt).unwrap();
        let commit = |file: &str, title: &str| {
            std::fs::write(wt.join(file), file).unwrap();
            git_in(wt, &["add", "-A"]);
            git_in(wt, &["commit", "-qm", title]);
        };
        assert_eq!(outgoing(wt, None, &to).unwrap(), Some(Default::default()));
        git_in(wt, &["branch", "lateral"]);
        commit("cero.txt", "Cero");
        git_in(wt, &["push", "-q", "origin", "HEAD:refs/heads/borrada"]);
        git_in(wt, &["fetch", "-q", "origin"]);
        assert_eq!(outgoing(wt, None, &to).unwrap(), Some(Default::default()));
        // La borran allí; aquí queda la copia.
        git_in(s.remote.path(), &["update-ref", "-d", "refs/heads/borrada"]);
        assert!(tracking_ref(wt, "refs/remotes/origin/borrada").is_some());
        commit("uno.txt", "Uno");
        git_in(wt, &["update-ref", "refs/remotes/otro/rama", "HEAD"]);
        git_in(wt, &["switch", "-q", "lateral"]);
        commit("dos.txt", "Dos");
        git_in(wt, &["switch", "-q", &s.wt.branch]);
        git_in(wt, &["merge", "-q", "--no-commit", "--no-ff", "lateral"]);
        let (mut titles, files) = outgoing(wt, None, &to).unwrap().unwrap();
        titles.sort();
        assert_eq!(titles, ["Cero", "Dos", "Uno"]);
        for file in ["cero.txt", "uno.txt", "dos.txt"] {
            assert!(files.contains(&file.into()), "{files:?}");
        }
        git_in(wt, &["config", "remote.origin.pushurl", "/no/existe"]);
        let gone = PushDestination::of(wt).unwrap();
        assert_eq!(outgoing(wt, None, &gone).unwrap(), None);
    }

    /// #1765: se envía justo lo que permitió la persona, o nada.
    #[test]
    fn only_the_approved_content_and_history_are_pushed() {
        let write = |wt: &Path, text: &str| std::fs::write(wt.join("uno.txt"), text).unwrap();
        // Lo que hace otro programa entre el sí y el envío, sin tomar ningún cerrojo.
        let changes: [&dyn Fn(&Path); 5] = [
            &|wt| write(wt, "otra cosa\n"),
            &|wt| {
                git_in(
                    wt,
                    &["commit", "-q", "--allow-empty", "-m", "historia nueva"],
                );
            },
            &|wt| {
                // Aparece y desaparece: el contenido final es el mismo.
                std::fs::write(wt.join("secreto.txt"), "x").unwrap();
                git_in(wt, &["add", "secreto.txt"]);
                git_in(wt, &["commit", "-qm", "con secreto"]);
                git_in(wt, &["rm", "-q", "secreto.txt"]);
                git_in(wt, &["commit", "-qm", "sin secreto"]);
            },
            &|wt| {
                // Justo ese contenido, pero con el mensaje de otro.
                git_in(wt, &["add", "-A"]);
                git_in(wt, &["commit", "-qm", "algo que no se enseñó"]);
            },
            &|_| (),
        ];
        for (n, change) in changes.iter().enumerate() {
            let s = Setup::new();
            let wt = s.wt.path.as_path();
            let allowed = PushDestination::of(wt).unwrap();
            write(wt, "permitido\n");
            let approved = Approved::now(wt).unwrap();
            change(wt);
            let info = info("Uno");
            let pushed =
                commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, Some(&approved));
            let remote = format!("refs/remotes/origin/{}", s.wt.branch);
            if n < 4 {
                let error = pushed.unwrap_err();
                assert!(error.contains("no se ha enviado nada"), "{n}: {error}");
                assert!(tracking_ref(wt, &remote).is_none(), "{n}");
                assert_ne!(Approved::default(), approved);
            } else {
                // Y ya enviado, otra vez lo mismo sigue siendo lo permitido.
                assert_eq!(pushed.unwrap().branch, s.wt.branch);
            }
        }
    }

    #[test]
    fn tracking_is_rolled_back_when_origin_changes_after_update() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        let other = tempfile::tempdir().unwrap();
        git_in(other.path(), &["init", "-q", "--bare", "-b", "main"]);
        let old = git_in(wt, &["rev-parse", "HEAD"]);
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        git_in(wt, &["update-ref", &reference, &old]);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_TRACKING.with(|hook| {
            let wt = wt.clone();
            let url = other.path().to_string_lossy().to_string();
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(&wt, &["remote", "set-url", REMOTE, &url]);
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        let error = commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).unwrap_err();
        assert!(error.contains("ya se ha enviado"));
        assert_eq!(tracking_ref(wt, &reference).as_deref(), Some(old.as_str()));
        assert_eq!(
            tracking_config(wt, &format!("branch.{}.remote", s.wt.branch)),
            None
        );
        assert_eq!(
            tracking_config(wt, &format!("branch.{}.merge", s.wt.branch)),
            None
        );
    }

    #[test]
    fn tracking_preserves_a_concurrent_advance() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        let old = git_in(wt, &["rev-parse", "HEAD"]);
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference, old) = (wt.clone(), reference.clone(), old.clone());
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(&wt, &["update-ref", &reference, &old]);
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        let error = commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).unwrap_err();
        assert!(error.contains("ya se ha enviado"));
        assert_eq!(tracking_ref(wt, &reference).as_deref(), Some(old.as_str()));
    }

    #[test]
    fn tracking_preserves_advance_between_read_and_update() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        let old = git_in(wt, &["rev-parse", "HEAD"]);
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        git_in(wt, &["update-ref", &reference, &old]);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference, old) = (wt.clone(), reference.clone(), old.clone());
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(&wt, &["update-ref", &reference, &old]);
            }));
        });
        AFTER_TRACKING_REF_READ.with(|hook| {
            let (wt, reference) = (wt.clone(), reference.clone());
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(
                    &wt,
                    &["commit", "--allow-empty", "-qm", "Avance concurrente"],
                );
                let advanced = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &advanced]);
            }));
        });
        let error = commit_and_push_to(wt, &s.wt.branch, &info("Saluda"), None, &allowed, None)
            .expect_err("un avance posterior a la lectura no se sobrescribe");
        assert!(error.contains("ya se ha enviado"));
        assert_eq!(
            tracking_ref(wt, &reference),
            Some(git_in(wt, &["rev-parse", "HEAD"]))
        );
    }

    #[test]
    fn push_updated_tracking_ref_is_accepted() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        assert!(tracking_ref(wt, &reference).is_none());
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference) = (wt.clone(), reference.clone());
            *hook.borrow_mut() = Some(Box::new(move || {
                let pushed_head = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &pushed_head]);
            }));
        });
        let pushed = commit_and_push_to(wt, &s.wt.branch, &info("Saluda"), None, &allowed, None)
            .expect("el push debe aceptar la ref de seguimiento que Git actualizó");
        assert_eq!(
            tracking_ref(wt, &reference).as_deref(),
            Some(pushed.head_sha.as_str())
        );
    }

    #[test]
    fn tracking_rejects_a_read_origin_change_with_fixed_pushurl() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let url = s.remote.path().to_string_lossy().to_string();
        git_in(wt, &["config", "remote.origin.pushurl", &url]);
        let allowed = PushDestination::of(wt).unwrap();
        let other = tempfile::tempdir().unwrap();
        git_in(other.path(), &["init", "-q", "--bare", "-b", "main"]);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference) = (wt.clone(), format!("refs/remotes/origin/{}", s.wt.branch));
            let url = other.path().to_string_lossy().to_string();
            *hook.borrow_mut() = Some(Box::new(move || {
                let pushed_head = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &pushed_head]);
                git_in(&wt, &["remote", "set-url", REMOTE, &url]);
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        let error = commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).unwrap_err();
        assert!(error.contains("ya se ha enviado"));
        assert!(tracking_ref(wt, &format!("refs/remotes/origin/{}", s.wt.branch)).is_none());
        assert_eq!(PushDestination::of(wt).unwrap().url, allowed.url);
    }

    #[test]
    fn destination_restore_preserves_advance_after_ref_read() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let url = s.remote.path().to_string_lossy().to_string();
        git_in(wt, &["config", "remote.origin.pushurl", &url]);
        let allowed = PushDestination::of(wt).unwrap();
        let other = tempfile::tempdir().unwrap();
        git_in(other.path(), &["init", "-q", "--bare", "-b", "main"]);
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference) = (wt.clone(), reference.clone());
            let other_url = other.path().to_string_lossy().to_string();
            *hook.borrow_mut() = Some(Box::new(move || {
                let pushed_head = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &pushed_head]);
                git_in(&wt, &["remote", "set-url", REMOTE, &other_url]);
            }));
        });
        AFTER_DESTINATION_TRACKING_REF_READ.with(|hook| {
            let (wt, reference) = (wt.clone(), reference.clone());
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(
                    &wt,
                    &["commit", "--allow-empty", "-qm", "Avance concurrente"],
                );
                let advanced = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &advanced]);
            }));
        });
        let error = commit_and_push_to(wt, &s.wt.branch, &info("Saluda"), None, &allowed, None)
            .expect_err("el cambio de destino tras el push debe avisar sin borrar el avance");
        assert!(error.contains("ya se ha enviado"));
        assert_eq!(
            tracking_ref(wt, &reference),
            Some(git_in(wt, &["rev-parse", "HEAD"]))
        );
    }

    #[test]
    fn destination_change_preserves_a_concurrent_tracking_advance() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        let other = tempfile::tempdir().unwrap();
        git_in(other.path(), &["init", "-q", "--bare", "-b", "main"]);
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference) = (wt.clone(), reference.clone());
            let url = other.path().to_string_lossy().to_string();
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(
                    &wt,
                    &["commit", "--allow-empty", "-qm", "Avance concurrente"],
                );
                let advanced = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &advanced]);
                git_in(&wt, &["remote", "set-url", REMOTE, &url]);
            }));
        });
        let error = commit_and_push_to(wt, &s.wt.branch, &info("Saluda"), None, &allowed, None)
            .expect_err("un cambio de destino concurrente deja el envío en estado de aviso");
        assert!(error.contains("ya se ha enviado"));
        assert_eq!(
            tracking_ref(wt, &reference),
            Some(git_in(wt, &["rev-parse", "HEAD"]))
        );
    }

    #[test]
    fn tracking_preserves_an_existing_ref_that_advanced() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let allowed = PushDestination::of(wt).unwrap();
        let old = git_in(wt, &["rev-parse", "HEAD"]);
        let reference = format!("refs/remotes/origin/{}", s.wt.branch);
        git_in(wt, &["update-ref", &reference, &old]);
        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        AFTER_PUSH.with(|hook| {
            let (wt, reference) = (wt.clone(), reference.clone());
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(
                    &wt,
                    &["commit", "--allow-empty", "-qm", "Avance concurrente"],
                );
                let new = git_in(&wt, &["rev-parse", "HEAD"]);
                git_in(&wt, &["update-ref", &reference, &new]);
            }));
        });
        let info = CommitInfo {
            message: "Saluda",
            issue: None,
            bot: "Pixel",
            engine: "fake",
        };
        let error = commit_and_push_to(wt, &s.wt.branch, &info, None, &allowed, None).unwrap_err();
        assert!(error.contains("ya se ha enviado"));
        assert_eq!(
            tracking_ref(wt, &reference),
            Some(git_in(wt, &["rev-parse", "HEAD"]))
        );
    }

    #[test]
    fn foreign_work_read_uses_the_selected_destination() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let other = tempfile::tempdir().unwrap();
        git_in(other.path(), &["init", "-q", "--bare", "-b", "main"]);
        let reference = format!("refs/heads/{}", s.wt.branch);
        std::fs::write(s.repo.path().join("ajeno"), "ajeno\n").unwrap();
        git_in(s.repo.path(), &["add", "ajeno"]);
        git_in(s.repo.path(), &["commit", "-qm", "Avanza otra persona"]);
        git_in(
            s.repo.path(),
            &["push", "-q", REMOTE, &format!("HEAD:{reference}")],
        );
        let selected = PushDestination::of(wt).unwrap();
        BEFORE_READ.with(|hook| {
            let wt = wt.clone();
            let url = other.path().to_string_lossy().to_string();
            *hook.borrow_mut() = Some(Box::new(move || {
                git_in(&wt, &["remote", "set-url", REMOTE, &url]);
            }));
        });
        assert!(remote_has_foreign_work(
            wt,
            &s.wt.branch,
            &selected.url,
            None
        ));
        assert_eq!(
            PushDestination::of(wt).unwrap().url,
            other.path().to_string_lossy().as_ref()
        );
    }

    /// #1767: se dice y se compara adónde va el código, no de dónde se lee ni con qué clave.
    #[test]
    fn the_push_destination_is_the_real_one_and_hides_credentials() {
        let s = Setup::new();
        let wt = &s.wt.path;
        for (url, expected) in [
            (
                "git@forja.invalid:equipo/web.git",
                "forja.invalid:equipo/web.git",
            ),
            (
                "ssh://git@forja.invalid:2222/equipo/web.git",
                "ssh://forja.invalid:2222/equipo/web.git",
            ),
            ("git@[::1]:equipo/web.git", "[::1]:equipo/web.git"),
            ("git:equipo/repo.git", "git:equipo/repo.git"),
            ("git:equipo/repo@v2.git", "git:equipo/repo@v2.git"),
            ("equipo/repo@v2.git", "equipo/repo@v2.git"),
            ("./equipo@local/repo.git", "./equipo@local/repo.git"),
            ("./equipo@local/repo:uno.git", "./equipo@local/repo:uno.git"),
            ("./equipo/repo:uno@v2.git", "./equipo/repo:uno@v2.git"),
            (
                "ssh://git@forja.invalid/equipo@v2/repo.git",
                "ssh://forja.invalid/equipo@v2/repo.git",
            ),
            ("http://forja.invalid/repo", "http://forja.invalid/repo"),
            ("https://forja.invalid/repo", "forja.invalid/repo"),
            ("/srv/web.git", "/srv/web.git"),
            ("/srv/equipo@local/repo.git", "/srv/equipo@local/repo.git"),
        ] {
            git_in(wt, &["config", "remote.origin.pushurl", url]);
            assert_eq!(PushDestination::of(wt).unwrap().shown(), expected);
        }
        // La clave del sitio donde se lee no viaja a otro donde se envía.
        git_in(
            wt,
            &["remote", "set-url", REMOTE, "https://forja.invalid/a/b.git"],
        );
        let credential = Credential {
            username: "bot".into(),
            token: "clave-ficticia".into(),
            host: "forja.invalid".into(),
        };
        for (push, sends) in [
            ("https://otra.invalid/a/b.git", false),
            ("https://forja.invalid/a/b.git", true),
        ] {
            git_in(wt, &["config", "remote.origin.pushurl", push]);
            let url = PushDestination::of(wt).unwrap().url;
            let key = askpass_for_url(&url, Some(&credential)).unwrap();
            assert_eq!(key.is_some(), sends, "{push}");
            // Para leer de su sitio, la clave sigue valiendo.
            assert!(askpass_for(wt, Some(&credential)).unwrap().is_some());
        }
        git_in(
            wt,
            &["config", "--add", "remote.origin.pushurl", "/srv/otra.git"],
        );
        let several = PushDestination::of(wt).err().unwrap();
        assert!(several.contains("varios sitios"));
        // En SSH, la ruta relativa y la absoluta son repositorios distintos.
        let [relative, absolute] =
            ["git@h:a/b.git", "ssh://git@h/a/b.git"].map(|url| PushDestination { url: url.into() });
        assert_ne!(relative.identity(), absolute.identity());
        assert_ne!(relative.shown(), absolute.shown());
    }

    #[test]
    fn commits_with_trailers_and_pushes_the_task_branch_only() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        assert_eq!(
            check_task_branch(wt, branch).unwrap().as_deref(),
            Some("main")
        );

        // Sin cambios: nada que empujar.
        let e = commit_and_push(wt, branch, &info("x"), None).unwrap_err();
        assert!(e.contains("no hay cambios"), "{e}");

        std::fs::write(wt.join("hola.txt"), "hola\n").unwrap();
        let e = pushed_head(wt, branch).unwrap_err();
        assert!(e.contains("sin confirmar"), "{e}");
        let p = commit_and_push(
            wt,
            branch,
            &info("Añade saludo\n\nRefs: #11\nBot: equivocado\nBOT: repetido\nrefs: #48\nEngine: otro"),
            None,
        ).unwrap();
        assert_eq!(p.files, 1);
        assert!(!p.askpass);
        assert_eq!(p.commit.as_deref(), Some(p.head_sha.as_str()));
        // El autor es el bot, aunque el repositorio tenga otra identidad configurada.
        let who = git_in(wt, &["log", "-1", "--format=%an <%ae>|%cn <%ce>"]);
        assert_eq!(
            who.trim(),
            "Pixel (omaBOT) <pixel@bots.omabot.invalid>|Pixel (omaBOT) <pixel@bots.omabot.invalid>"
        );
        let msg = git_in(wt, &["log", "-1", "--format=%B"]);
        assert!(
            msg.starts_with("Añade saludo\n\nRefs: #48\nBot: Pixel\nEngine: fake"),
            "{msg}"
        );
        assert_eq!(
            msg.trim(),
            "Añade saludo\n\nRefs: #48\nBot: Pixel\nEngine: fake"
        );
        let dates = git_in(wt, &["log", "-1", "--format=%ai%n%ci"]);
        assert!(dates.lines().all(|l| l.ends_with("+0000")));
        // La rama está en el remoto con ese commit, y main no se ha movido.
        let remote = s.remote.path();
        assert_eq!(git_in(remote, &["rev-parse", branch]), p.head_sha);
        assert_eq!(
            git_in(remote, &["rev-parse", "main"]),
            git_in(s.repo.path(), &["rev-parse", "main"])
        );
        assert_eq!(pushed_head(wt, branch).unwrap(), p.head_sha);

        // Si el remoto diverge, el push se rechaza (nunca se fuerza).
        let other = tempfile::tempdir().unwrap();
        git_in(
            other.path(),
            &["clone", "-q", "-b", branch, &remote.to_string_lossy(), "."],
        );
        std::fs::write(other.path().join("otro.txt"), "x").unwrap();
        git_in(other.path(), &["add", "."]);
        git_in(other.path(), &["commit", "-qm", "ajeno"]);
        git_in(other.path(), &["push", "-q", "origin", branch]);
        std::fs::write(wt.join("hola.txt"), "hola de nuevo\n").unwrap();
        let e = commit_and_push(wt, branch, &info("Más"), None).unwrap_err();
        assert!(
            e.contains("git push rechazado") && e.contains("task_sync_base"),
            "{e}"
        );
        assert_ne!(
            git_in(remote, &["rev-parse", branch]),
            git_in(wt, &["rev-parse", "HEAD"])
        );
    }

    #[test]
    fn refuses_other_branches() {
        let s = Setup::new();
        let wt = &s.wt.path;
        for bad in ["main", "master", "feat/x"] {
            let e = commit_and_push(wt, bad, &info("x"), None).unwrap_err();
            assert!(e.contains("no es una rama de tarea"), "{bad}: {e}");
        }
        // Una rama bot/… que no es la del worktree.
        let e = check_task_branch(wt, "bot/otra").unwrap_err();
        assert!(e.contains("no en la de la tarea"), "{e}");
    }

    #[test]
    fn sync_never_changes_main_another_branch_or_the_remote() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let branch = &s.wt.branch;
        let repo = s.repo.path();
        let remote = s.remote.path();
        let original = git_in(wt, &["rev-parse", "HEAD"]);
        git_in(wt, &["switch", "-qc", "bot/otra"]);
        for (dir, requested) in [
            (wt.as_path(), branch.as_str()),
            (repo, "main"),
            (repo, branch),
        ] {
            assert!(sync_base(dir, requested, &AUTHOR, None).is_err());
        }
        assert_eq!(git_in(wt, &["rev-parse", "bot/otra"]), original);
        git_in(wt, &["switch", "-q", branch]);
        std::fs::write(wt.join("cambio"), "sin confirmar").unwrap();
        assert!(
            sync_base(wt, branch, &AUTHOR, None)
                .unwrap_err()
                .contains("sin confirmar")
        );
        std::fs::remove_file(wt.join("cambio")).unwrap();
        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert!(!sync.merge_pending && sync.merge_commit.is_none());
        assert_eq!(sync.remote, RemoteSync::Unpublished);
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), original);

        std::fs::write(repo.join("nuevo"), "base").unwrap();
        git_in(repo, &["add", "nuevo"]);
        git_in(repo, &["commit", "-qm", "Base nueva"]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        let main = git_in(remote, &["rev-parse", "main"]);
        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert!(!sync.merge_pending && sync.conflicts.is_empty());
        assert_eq!(sync.remote, RemoteSync::Unpublished);
        // La fusión queda confirmada en HEAD, con la rama y la base como padres.
        let head = git_in(wt, &["rev-parse", "HEAD"]);
        assert_eq!(sync.merge_commit.as_deref(), Some(head.as_str()));
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^1"]), original);
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^2"]), main);
        assert!(!git_state(wt, "MERGE_HEAD").unwrap());
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        let message = git_in(wt, &["show", "-s", "--format=%B", "HEAD"]);
        assert!(message.starts_with("Integra origin/main"), "{message}");
        assert!(message.lines().any(|l| l == "Bot: Pixel"), "{message}");
        assert_eq!(
            git_in(wt, &["show", "-s", "--format=%an", "HEAD"]),
            "Pixel (omaBOT)"
        );
        // Ni main ni el remoto cambian: la fusión es local hasta task_commit_push.
        assert_eq!(git_in(repo, &["rev-parse", "main"]), main);
        assert_eq!(
            git_in(remote, &["for-each-ref", "--format=%(refname)"]),
            "refs/heads/main"
        );
        let pushed = commit_and_push(wt, branch, &info("Integra la base"), None).unwrap();
        assert_eq!(pushed.commit, None);
        assert_eq!(pushed.head_sha, head);
        assert_eq!(git_in(remote, &["rev-parse", branch]), head);
    }

    #[test]
    fn sync_recovers_missing_base_from_current_remote_default_branch() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let branch = &s.wt.branch;
        let repo = s.repo.path();
        let remote = s.remote.path();
        git_in(
            repo,
            &["config", "--unset", &format!("branch.{branch}.omabotbase")],
        );

        // La base avanza tras crear el worktree: la sincronización debe leer origin/HEAD.
        std::fs::write(repo.join("base-vigente"), "main actualizado\n").unwrap();
        git_in(repo, &["add", "base-vigente"]);
        git_in(repo, &["commit", "-qm", "Avanza main"]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        let expected = git_in(remote, &["rev-parse", "main"]);

        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert_eq!(sync.base, "main");
        assert_eq!(
            crate::worktrees::base_branch_of(wt, branch).as_deref(),
            Some("main")
        );
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^2"]), expected);
        assert!(sync.merge_commit.is_some());
        assert!(!sync.merge_pending);
    }

    #[test]
    fn sync_prefers_open_pr_base_to_remote_default_branch() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let branch = &s.wt.branch;
        let repo = s.repo.path();
        let remote = s.remote.path();
        assert_eq!(
            crate::worktrees::base_branch_of(wt, branch).as_deref(),
            Some("main")
        );
        git_in(repo, &["switch", "-qc", "release"]);
        std::fs::write(repo.join("release-base"), "base del PR\n").unwrap();
        git_in(repo, &["add", "release-base"]);
        git_in(repo, &["commit", "-qm", "Avanza release"]);
        git_in(repo, &["push", "-q", "origin", "release"]);
        let expected = git_in(remote, &["rev-parse", "release"]);
        git_in(repo, &["switch", "-q", "main"]);

        let sync = sync_base_with_pr_base(wt, branch, &AUTHOR, None, Some("release")).unwrap();
        assert_eq!(sync.base, "release");
        assert_eq!(
            crate::worktrees::base_branch_of(wt, branch).as_deref(),
            Some("release")
        );
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^2"]), expected);
        assert!(sync.merge_commit.is_some());
        assert!(!sync.merge_pending);
    }

    #[test]
    fn sync_does_not_register_invalid_pr_base() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let branch = &s.wt.branch;
        git_in(
            s.repo.path(),
            &["config", "--unset", &format!("branch.{branch}.omabotbase")],
        );

        let error =
            sync_base_with_pr_base(wt, branch, &AUTHOR, None, Some("bad..base")).unwrap_err();

        assert!(error.contains("no es válida"), "{error}");
        assert_eq!(crate::worktrees::base_branch_of(wt, branch), None);
    }

    const AUTHOR: SyncAuthor<'static> = SyncAuthor {
        issue: Some(48),
        bot: "Pixel",
        engine: "fake",
    };

    /// Base nueva en `origin/main` con `n` ficheros; devuelve su SHA tras traerla al worktree.
    fn push_big_base(s: &Setup, n: usize) -> String {
        let repo = s.repo.path();
        std::fs::create_dir_all(repo.join("masivo")).unwrap();
        for i in 0..n {
            std::fs::write(repo.join(format!("masivo/f{i}.txt")), format!("{i}\n")).unwrap();
        }
        git_in(repo, &["add", "masivo"]);
        git_in(repo, &["commit", "-qm", "Base masiva"]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        git_in(
            &s.wt.path,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        git_in(&s.wt.path, &["rev-parse", "origin/main"])
    }

    fn staged(wt: &Path) -> usize {
        git_in(wt, &["diff", "--cached", "--name-only"])
            .lines()
            .count()
    }

    /// Regresión de #1320: git devuelve éxito, HEAD no avanza, no hay fusión en curso y
    /// quedan cientos de ficheros preparados. No puede salir como integración limpia ni
    /// quedar listo para que task_commit_push suba una sustitución masiva.
    #[test]
    fn unconfirmed_merge_with_staged_files_is_rolled_back() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        let before = git_in(wt, &["rev-parse", "HEAD"]);
        let base = push_big_base(&s, 300);
        // Reproduce el estado: integración «correcta» sin commit de fusión.
        git_in(wt, &["merge", "-q", "--squash", "origin/main"]);
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), before);
        assert!(!git_state(wt, "MERGE_HEAD").unwrap());
        assert_eq!(staged(wt), 300);

        let e = settle_merge(wt, &before, &base, Ok(String::new()), &info("x")).unwrap_err();
        assert!(e.contains("sin commit de fusión"), "{e}");
        assert!(e.contains("300 fichero(s)"), "{e}");
        assert!(e.contains("como antes"), "{e}");
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), before);
        assert_eq!(staged(wt), 0);
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        assert!(!wt.join("masivo").exists());
        // Y task_commit_push no tiene nada que subir.
        let e = commit_and_push(wt, branch, &info("Sustitución"), None).unwrap_err();
        assert!(e.contains("no hay cambios"), "{e}");
        assert_eq!(
            git_in(s.remote.path(), &["for-each-ref", "--format=%(refname)"]),
            "refs/heads/main"
        );
    }

    /// Si git falla sin conflictos que resolver, se aborta la fusión y se restaura todo.
    #[test]
    fn failed_merge_without_conflicts_is_aborted() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        let before = git_in(wt, &["rev-parse", "HEAD"]);
        let base = push_big_base(&s, 200);
        git_in(
            wt,
            &["merge", "-q", "--no-ff", "--no-commit", "origin/main"],
        );
        assert!(git_state(wt, "MERGE_HEAD").unwrap());
        assert_eq!(staged(wt), 200);

        let e =
            settle_merge(wt, &before, &base, Err("fallo simulado".into()), &info("x")).unwrap_err();
        assert!(
            e.contains("fallo simulado") && e.contains("como antes"),
            "{e}"
        );
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), before);
        assert!(!git_state(wt, "MERGE_HEAD").unwrap());
        assert_eq!(staged(wt), 0);
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        let e = commit_and_push(wt, branch, &info("Sustitución"), None).unwrap_err();
        assert!(e.contains("no hay cambios"), "{e}");

        // Una fusión en curso que no es la de la base tampoco se confirma.
        git_in(
            wt,
            &["merge", "-q", "--no-ff", "--no-commit", "origin/main"],
        );
        let e = settle_merge(wt, &before, &before, Ok(String::new()), &info("x")).unwrap_err();
        assert!(e.contains("no es la esperada"), "{e}");
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), before);
        assert!(!git_state(wt, "MERGE_HEAD").unwrap());
        assert_eq!(staged(wt), 0);

        // Con la base en orden, la herramienta real deja la fusión confirmada.
        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^2"]), base);
        assert_eq!(sync.merge_commit, Some(git_in(wt, &["rev-parse", "HEAD"])));
        assert_eq!(staged(wt), 0);
    }

    #[test]
    fn sync_leaves_conflicts_and_a_resolution_equal_to_ours_still_commits() {
        let s = Setup::new();
        let wt = &s.wt.path;
        let branch = &s.wt.branch;
        let repo = s.repo.path();
        // Ambos lados añaden el mismo fichero con contenidos incompatibles.
        std::fs::write(wt.join("conflicto"), "tarea\n").unwrap();
        let first = commit_and_push(wt, branch, &info("Añade fichero"), None).unwrap();
        std::fs::write(repo.join("conflicto"), "base\n").unwrap();
        git_in(repo, &["add", "conflicto"]);
        git_in(repo, &["commit", "-qm", "Modifica base"]);
        git_in(repo, &["push", "-q", "origin", "main"]);

        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert!(sync.merge_pending && sync.merge_commit.is_none());
        assert_eq!(sync.remote, RemoteSync::UpToDate);
        assert_eq!(sync.conflicts, ["conflicto"]);
        assert!(
            std::fs::read_to_string(wt.join("conflicto"))
                .unwrap()
                .contains("<<<<<<<")
        );
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), first.head_sha);
        assert_eq!(
            git_in(s.remote.path(), &["rev-parse", branch]),
            first.head_sha
        );
        assert!(
            sync_base(wt, branch, &AUTHOR, None)
                .unwrap_err()
                .contains("en curso")
        );
        std::fs::write(wt.join("conflicto"), "tarea\n").unwrap();
        let merged = commit_and_push(wt, branch, &info("Integra la base"), None).unwrap();
        assert_eq!(merged.files, 0);
        assert_eq!(merged.commit.as_deref(), Some(merged.head_sha.as_str()));
        assert_eq!(
            git_in(wt, &["rev-parse", "HEAD^2"]),
            git_in(repo, &["rev-parse", "main"])
        );
        let message = git_in(wt, &["show", "-s", "--format=%B", "HEAD"]);
        assert!(
            message.lines().any(|line| line == "Bot: Pixel"),
            "{message}"
        );
        assert!(
            message.lines().any(|line| line == "Engine: fake"),
            "{message}"
        );
    }

    /// Otra copia (otro intento, otra sesión o una persona) empuja `file` a la rama de la
    /// tarea en `origin`. Devuelve el SHA remoto nuevo.
    fn push_from_elsewhere(s: &Setup, file: &str, content: &str) -> String {
        let branch = s.wt.branch.as_str();
        let other = tempfile::tempdir().unwrap();
        git_in(
            other.path(),
            &[
                "clone",
                "-q",
                "-b",
                branch,
                &s.remote.path().to_string_lossy(),
                ".",
            ],
        );
        std::fs::write(other.path().join(file), content).unwrap();
        git_in(other.path(), &["add", file]);
        git_in(other.path(), &["commit", "-qm", "Cambio desde otra copia"]);
        git_in(other.path(), &["push", "-q", "origin", branch]);
        git_in(s.remote.path(), &["rev-parse", branch])
    }

    /// Regresión de #1265: la rama remota de la tarea avanza y el worktree, sin trabajo
    /// propio nuevo, se pone al día por avance rápido.
    #[test]
    fn sync_fast_forwards_when_the_task_branch_advanced_remotely() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        std::fs::write(wt.join("propio"), "1\n").unwrap();
        commit_and_push(wt, branch, &info("Primer intento"), None).unwrap();
        let remote = push_from_elsewhere(&s, "ajeno", "remoto\n");

        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert_eq!(
            sync.remote,
            RemoteSync::FastForward {
                head: remote.clone()
            }
        );
        assert!(!sync.merge_pending && sync.conflicts.is_empty());
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), remote);
        assert_eq!(
            std::fs::read_to_string(wt.join("ajeno")).unwrap(),
            "remoto\n"
        );
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        // Ya al día: una segunda llamada no cambia nada.
        let again = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert_eq!(again.remote, RemoteSync::UpToDate);
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), remote);
        // Y el trabajo siguiente se empuja sin rechazo.
        std::fs::write(wt.join("propio"), "2\n").unwrap();
        let pushed = commit_and_push(wt, branch, &info("Sigue"), None).unwrap();
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^"]), remote);
        assert_eq!(
            git_in(s.remote.path(), &["rev-parse", branch]),
            pushed.head_sha
        );
    }

    /// Regresión de #1265: con commits locales y la remota avanzada, el push se rechaza con
    /// una pista; task_sync_base confirma la fusión (validada como en #1331) y el siguiente
    /// push entra sin force.
    #[test]
    fn diverged_task_branch_is_merged_and_then_pushes() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        std::fs::write(wt.join("propio"), "1\n").unwrap();
        commit_and_push(wt, branch, &info("Primer intento"), None).unwrap();
        let remote = push_from_elsewhere(&s, "ajeno", "remoto\n");
        std::fs::write(wt.join("propio"), "2\n").unwrap();
        let e = commit_and_push(wt, branch, &info("Trabajo local"), None).unwrap_err();
        assert!(e.contains("task_sync_base"), "{e}");
        let local = git_in(wt, &["rev-parse", "HEAD"]);
        assert_eq!(git_in(s.remote.path(), &["rev-parse", branch]), remote);

        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        let head = git_in(wt, &["rev-parse", "HEAD"]);
        assert_eq!(sync.remote, RemoteSync::Merged { commit: head });
        assert!(!sync.merge_pending && sync.conflicts.is_empty());
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^1"]), local);
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^2"]), remote);
        assert!(!git_state(wt, "MERGE_HEAD").unwrap());
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        let message = git_in(wt, &["show", "-s", "--format=%B", "HEAD"]);
        assert!(message.starts_with("Integra origin/"), "{message}");
        assert!(message.lines().any(|l| l == "Bot: Pixel"), "{message}");

        let pushed = commit_and_push(wt, branch, &info("Reintento"), None).unwrap();
        assert_eq!(pushed.commit, None);
        assert_eq!(
            git_in(s.remote.path(), &["rev-parse", branch]),
            pushed.head_sha
        );
    }

    /// Con conflictos con la propia rama remota, la base no se integra y la fusión queda en
    /// curso para resolverla; task_commit_push la confirma y empuja.
    #[test]
    fn conflicts_with_the_remote_task_branch_leave_the_base_alone() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        let repo = s.repo.path();
        std::fs::write(wt.join("propio"), "1\n").unwrap();
        commit_and_push(wt, branch, &info("Primer intento"), None).unwrap();
        let remote = push_from_elsewhere(&s, "propio", "remoto\n");
        std::fs::write(wt.join("propio"), "local\n").unwrap();
        git_in(wt, &["add", "propio"]);
        git_in(wt, &["commit", "-qm", "Local"]);
        let local = git_in(wt, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("nuevo"), "base").unwrap();
        git_in(repo, &["add", "nuevo"]);
        git_in(repo, &["commit", "-qm", "Base nueva"]);
        git_in(repo, &["push", "-q", "origin", "main"]);

        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert_eq!(
            sync.remote,
            RemoteSync::Conflicts {
                files: vec!["propio".into()]
            }
        );
        assert!(sync.merge_pending);
        assert_eq!(sync.conflicts, ["propio"]);
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), local);
        assert_eq!(git_in(wt, &["rev-parse", "MERGE_HEAD"]), remote);
        assert!(!wt.join("nuevo").exists());

        std::fs::write(wt.join("propio"), "resuelto\n").unwrap();
        let pushed = commit_and_push(wt, branch, &info("Resuelve"), None).unwrap();
        assert_eq!(git_in(wt, &["rev-parse", "HEAD^2"]), remote);
        assert_eq!(
            git_in(s.remote.path(), &["rev-parse", branch]),
            pushed.head_sha
        );
        // Después ya se puede integrar la base, que queda confirmada en HEAD.
        let sync = sync_base(wt, branch, &AUTHOR, None).unwrap();
        assert_eq!(sync.remote, RemoteSync::UpToDate);
        assert!(!sync.merge_pending && sync.conflicts.is_empty());
        assert_eq!(sync.merge_commit, Some(git_in(wt, &["rev-parse", "HEAD"])));
        assert!(wt.join("nuevo").exists());
    }

    /// La validación de #1331 también protege la rama remota: un «éxito» sin commit de
    /// fusión y con ficheros preparados se deshace.
    #[test]
    fn unconfirmed_remote_merge_with_staged_files_is_rolled_back() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        std::fs::write(wt.join("propio"), "1\n").unwrap();
        commit_and_push(wt, branch, &info("Primer intento"), None).unwrap();
        let remote = push_from_elsewhere(&s, "ajeno", "remoto\n");
        git_in(
            wt,
            &[
                "fetch",
                "-q",
                "origin",
                &format!("{branch}:refs/remotes/origin/{branch}"),
            ],
        );
        let before = git_in(wt, &["rev-parse", "HEAD"]);
        git_in(wt, &["merge", "-q", "--squash", &remote]);
        assert!(!git_in(wt, &["diff", "--cached", "--name-only"]).is_empty());

        let e = settle_merge(wt, &before, &remote, Ok(String::new()), &info("x")).unwrap_err();
        assert!(
            e.contains("sin commit de fusión") && e.contains("como antes"),
            "{e}"
        );
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), before);
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        assert!(!wt.join("ajeno").exists());
    }

    /// Lo mismo para la base: un «éxito» de git sin fusión en curso, con `HEAD` igual y
    /// ficheros preparados, se deshace y no deja nada que task_commit_push pueda subir.
    #[test]
    fn unconfirmed_base_merge_with_staged_files_is_rolled_back() {
        let s = Setup::new();
        let (wt, branch) = (&s.wt.path, s.wt.branch.as_str());
        let repo = s.repo.path();
        std::fs::write(wt.join("propio"), "1\n").unwrap();
        commit_and_push(wt, branch, &info("Primer intento"), None).unwrap();
        std::fs::write(repo.join("nuevo"), "base").unwrap();
        git_in(repo, &["add", "nuevo"]);
        git_in(repo, &["commit", "-qm", "Base nueva"]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        git_in(
            wt,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        let base = git_in(wt, &["rev-parse", "refs/remotes/origin/main"]);
        let before = git_in(wt, &["rev-parse", "HEAD"]);
        git_in(wt, &["merge", "-q", "--squash", &base]);
        assert!(!git_state(wt, "MERGE_HEAD").unwrap());
        assert!(!git_in(wt, &["diff", "--cached", "--name-only"]).is_empty());

        let e = settle_merge(wt, &before, &base, Ok(String::new()), &info("x")).unwrap_err();
        assert!(
            e.contains("sin commit de fusión") && e.contains("como antes"),
            "{e}"
        );
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), before);
        assert!(git_in(wt, &["status", "--porcelain"]).is_empty());
        assert!(!wt.join("nuevo").exists());
        let e = commit_and_push(wt, branch, &info("No debería subir"), None).unwrap_err();
        assert!(e.contains("no hay cambios"), "{e}");
        assert_eq!(git_in(s.remote.path(), &["rev-parse", branch]), before);
    }

    #[test]
    fn hosts_for_askpass() {
        assert_eq!(
            https_host("https://user@Forja.example:3000/equipo/x.git").as_deref(),
            Some("forja.example:3000")
        );
        assert_eq!(https_host("git@github.com:equipo/x.git"), None);
        assert_eq!(https_host("/tmp/remoto"), None);
        assert_eq!(
            https_host("https://otro.example?x=@github.com").as_deref(),
            Some("otro.example")
        );
        assert_eq!(
            https_host("https://otro.example#@github.com").as_deref(),
            Some("otro.example")
        );
        assert!(same_host("github.com", "api.github.com"));
        assert!(!same_host("github.com", "forja.example"));
        assert!(!same_host("forja.example", "api.forja.example"));
        assert!(!same_host("api.forja.example", "forja.example"));
        assert!(!same_host("forja.example:3000", "forja.example"));
        assert!(same_host("Forja.example:443", "forja.example"));
        let cred = Credential {
            username: "bot".into(),
            token: "secreto".into(),
            host: "github.com".into(),
        };
        assert!(
            askpass_for_url("https://otro.example?x=@github.com", Some(&cred))
                .unwrap()
                .is_none()
        );
        assert!(!format!("{cred:?}").contains("secreto"));
        let a = Askpass::new(&cred).unwrap();
        let script = std::fs::read_to_string(&a.script).unwrap();
        assert!(!script.contains("secreto"));
        // Con `sh` y no ejecutándolo directamente: otro test puede estar bifurcando mientras
        // se escribía el guion y su ejecución daría ETXTBSY (git lo lanza mucho después).
        let out = Command::new("sh")
            .arg(&a.script)
            .arg("Password for 'https://github.com': ")
            .env(ENV_PASS, "secreto")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "secreto\n");
        let dir = a.dir.clone();
        drop(a);
        assert!(!dir.exists());
    }

    #[test]
    fn transport_url_rejects_embedded_secrets_without_askpass() {
        for url in [
            "https://bot:clave-ficticia@forja.invalid/repo",
            "https://forja.invalid/repo?token=clave-ficticia",
            "ftp://bot:clave-ficticia@forja.invalid/repo",
            "ftps://bot:clave-ficticia@forja.invalid/repo",
            "https:///bot:clave-ficticia@forja.invalid/repo",
        ] {
            let error = validate_transport_url(url).unwrap_err();
            assert!(!error.contains("clave-ficticia"));
        }
        assert!(validate_transport_url("https://forja.invalid/repo").is_ok());
        assert!(validate_transport_url("https://bot@forja.invalid/repo").is_err());
        let s = Setup::new();
        for url in [
            "https://bot:clave-ficticia@forja.invalid/repo",
            "https://forja.invalid/repo?token=clave-ficticia",
            "ftp://bot:clave-ficticia@forja.invalid/repo",
            "ftps://bot:clave-ficticia@forja.invalid/repo",
            "https:///bot:clave-ficticia@forja.invalid/repo",
        ] {
            git_in(&s.wt.path, &["config", "remote.origin.pushurl", url]);
            let error = PushDestination::of(&s.wt.path).err().unwrap();
            assert!(!error.contains("clave-ficticia"));
            let allowed = PushDestination { url: url.into() };
            let info = CommitInfo {
                message: "Saluda",
                issue: None,
                bot: "Pixel",
                engine: "fake",
            };
            let error = commit_and_push_to(&s.wt.path, &s.wt.branch, &info, None, &allowed, None)
                .unwrap_err();
            assert!(!error.contains("clave-ficticia"));
        }
    }

    #[test]
    fn malformed_https_is_rejected_before_it_can_label_a_question() {
        let s = Setup::new();
        for url in [
            "https:///bot:clave-ficticia@forja.invalid/repo",
            "https:/bot:clave-ficticia@forja.invalid/repo",
            "https:\\bot:clave-ficticia@forja.invalid/repo",
            "https:\\\\bot:clave-ficticia@forja.invalid/repo",
            "usuario:clave-ficticia@forja.invalid/equipo/repo",
            "https//usuario:clave-ficticia@forja.invalid/equipo/repo",
            "nombre@dominio.invalid:clave-ficticia@forja.invalid/equipo/repo",
            "//usuario:clave-ficticia@forja.invalid/equipo/repo",
            "clave-ficticia@forja.invalid/equipo/repo",
            "//clave-ficticia@forja.invalid/equipo/repo",
            "clave-ficticia@forja.invalid/equipo:repo.git",
        ] {
            git_in(&s.wt.path, &["config", "remote.origin.pushurl", url]);
            let error = PushDestination::of(&s.wt.path).err().unwrap();
            assert!(!error.contains("clave-ficticia"));
            let destination = PushDestination { url: url.into() };
            assert!(!destination.shown().contains("clave-ficticia"));
        }
        assert!(validate_transport_url("ext::ayudante").is_err());
        let error = validate_transport_url("git@forja.invalid:equipo@v2/repo.git").unwrap_err();
        assert!(error.contains("ssh://"));
        let error = validate_transport_url("equipo/repo:uno@v2.git").unwrap_err();
        assert!(error.contains("./"));
        assert!(!error.contains("uno@v2"));
    }

    #[test]
    fn foreign_work_diagnostic_rejects_sensitive_url_without_askpass() {
        let s = Setup::new();
        for url in [
            "ftp://bot:clave-ficticia@forja.invalid/repo",
            "//usuario:clave-ficticia@forja.invalid/equipo/repo",
        ] {
            git_in(&s.wt.path, &["remote", "set-url", REMOTE, url]);
            let selected = PushDestination { url: url.into() };
            let invoked = std::rc::Rc::new(std::cell::Cell::new(false));
            BEFORE_READ.with(|hook| {
                let invoked = invoked.clone();
                *hook.borrow_mut() = Some(Box::new(move || invoked.set(true)));
            });
            assert!(!foreign_work_after_failure(
                &s.wt.path,
                &s.wt.branch,
                None,
                &selected,
                None
            ));
            assert!(!invoked.get());
            BEFORE_READ.with(|hook| *hook.borrow_mut() = None);
        }
    }
}
