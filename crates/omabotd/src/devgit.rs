//! Git del bot programador (#50): confirmar y empujar la rama de su tarea.
//!
//! Reglas que no se pueden saltar desde una herramienta:
//!
//! - solo se trabaja en el worktree de la tarea y en su rama, que tiene que ser `bot/…`,
//!   la actual del worktree y distinta de la base y de `main`/`master`;
//! - el push va a `origin` con un refspec explícito `rama:rama`, **nunca** con `--force` ni
//!   `+`: si la rama remota ha divergido, git lo rechaza y el bot tiene que integrarla;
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
    let token = c
        .get_envs()
        .find_map(|(key, value)| (key == ENV_PASS).then_some(value).flatten())
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    git_output(
        omabot_engines::Execution::output_blocking(c, label),
        label,
        token.as_deref(),
    )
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

/// Resultado local de integrar la base. No se crea ningún commit ni se empuja.
#[derive(Debug, Serialize)]
pub struct BaseSync {
    pub base: String,
    pub merge_pending: bool,
    pub conflicts: Vec<String>,
}

pub fn sync_base(
    dir: &Path,
    branch: &str,
    credential: Option<&Credential>,
) -> Result<BaseSync, String> {
    let base = check_task_branch(dir, branch)?.ok_or("la tarea no tiene rama base registrada")?;
    let source = format!("refs/heads/{base}");
    let target = format!("refs/remotes/{REMOTE}/{base}");
    let mut c = git(dir);
    c.args(["check-ref-format", &source]);
    run(c).map_err(|_| "la rama base registrada no es válida")?;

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
    let mut c = git(dir);
    // El refmap vacío desactiva los refspecs configurados: solo se actualiza esta base.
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
    if let Some(a) = &askpass {
        a.apply(&mut c);
    }
    run_heavy(c, "git-fetch").map_err(|e| format!("no se pudo traer la base: {e}"))?;
    check_task_branch(dir, branch)?;
    let mut c = git(dir);
    c.args([
        "-c",
        &format!("branch.{branch}.mergeOptions="),
        "-c",
        "rerere.enabled=false",
        "-c",
        "merge.autoStash=false",
        "merge",
        "--no-ff",
        "--no-squash",
        "--no-commit",
        "--no-edit",
        "--no-autostash",
        "--no-verify-signatures",
        "--strategy=ort",
        "--",
        &target,
    ]);
    // Git exige identidad aunque todavía no vaya a crear un commit.
    set_identity(&mut c, "omaBOT");
    let merged = run_heavy(c, "git-merge");
    let merge_pending = git_state(dir, "MERGE_HEAD")?;
    let mut c = git(dir);
    c.args(["diff", "--name-only", "--diff-filter=U"]);
    let conflicts: Vec<_> = run(c)?.lines().map(str::to_owned).collect();
    if let Err(e) = merged
        && (!merge_pending || conflicts.is_empty())
    {
        return Err(format!("no se pudo integrar la base: {e}"));
    }
    Ok(BaseSync {
        base,
        merge_pending,
        conflicts,
    })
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

/// `git add -A`, commit con trailers (si hay cambios) y push de la rama a `origin`.
pub fn commit_and_push(
    dir: &Path,
    branch: &str,
    info: &CommitInfo<'_>,
    credential: Option<&Credential>,
) -> Result<Pushed, String> {
    check_task_branch(dir, branch)?;
    let full = commit_message(info)?;
    let askpass = askpass_for(dir, credential)?;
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

    // Push explícito rama:rama, sin --force ni «+».
    let mut c = git(dir);
    c.args([
        "push",
        "--porcelain",
        "--no-follow-tags",
        "--set-upstream",
        REMOTE,
        &format!("refs/heads/{branch}:refs/heads/{branch}"),
    ]);
    if let Some(a) = &askpass {
        a.apply(&mut c);
    }
    run_heavy(c, "git-push").map_err(|e| format!("git push falló: {e}"))?;

    let mut c = git(dir);
    c.args(["rev-parse", "HEAD"]);
    Ok(Pushed {
        branch: branch.to_owned(),
        commit,
        head_sha: run(c)?,
        files,
        askpass: askpass.is_some(),
    })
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
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split('/').next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// `api.github.com` sirve git en `github.com`.
fn same_host(remote: &str, forge: &str) -> bool {
    let norm = |h: &str| {
        let h = h.to_ascii_lowercase();
        h.strip_prefix("api.").map(str::to_owned).unwrap_or(h)
    };
    norm(remote) == norm(forge)
}

fn askpass_for(dir: &Path, credential: Option<&Credential>) -> Result<Option<Askpass>, String> {
    let mut c = git(dir);
    c.args(["remote", "get-url", REMOTE]);
    let remote_url = run(c).map_err(|_| format!("el repositorio no tiene remoto «{REMOTE}»"))?;
    credential
        .filter(|cred| https_host(&remote_url).is_some_and(|h| same_host(&h, &cred.host)))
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
        use std::time::{Duration, Instant};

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
        assert!(e.contains("git push falló"), "{e}");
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
            assert!(sync_base(dir, requested, None).is_err());
        }
        assert_eq!(git_in(wt, &["rev-parse", "bot/otra"]), original);
        git_in(wt, &["switch", "-q", branch]);
        std::fs::write(wt.join("cambio"), "sin confirmar").unwrap();
        assert!(
            sync_base(wt, branch, None)
                .unwrap_err()
                .contains("sin confirmar")
        );
        std::fs::remove_file(wt.join("cambio")).unwrap();
        assert!(!sync_base(wt, branch, None).unwrap().merge_pending);

        std::fs::write(repo.join("nuevo"), "base").unwrap();
        git_in(repo, &["add", "nuevo"]);
        git_in(repo, &["commit", "-qm", "Base nueva"]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        let main = git_in(remote, &["rev-parse", "main"]);
        let sync = sync_base(wt, branch, None).unwrap();
        assert!(sync.merge_pending && sync.conflicts.is_empty());
        assert_eq!(git_in(wt, &["rev-parse", "HEAD"]), original);
        assert_eq!(git_in(wt, &["rev-parse", "MERGE_HEAD"]), main);
        assert_eq!(git_in(repo, &["rev-parse", "main"]), main);
        assert_eq!(
            git_in(remote, &["for-each-ref", "--format=%(refname)"]),
            "refs/heads/main"
        );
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

        let sync = sync_base(wt, branch, None).unwrap();
        assert!(sync.merge_pending);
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
            sync_base(wt, branch, None)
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

    #[test]
    fn hosts_for_askpass() {
        assert_eq!(
            https_host("https://user@Forja.example:3000/equipo/x.git").as_deref(),
            Some("forja.example:3000")
        );
        assert_eq!(https_host("git@github.com:equipo/x.git"), None);
        assert_eq!(https_host("/tmp/remoto"), None);
        assert!(same_host("github.com", "api.github.com"));
        assert!(!same_host("github.com", "forja.example"));
        let cred = Credential {
            username: "bot".into(),
            token: "secreto".into(),
            host: "github.com".into(),
        };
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
}
