//! Worktrees de git por tarea (#49): cada bot programador trabaja en su propia copia y nunca
//! en la del usuario.
//!
//! - [`create`]: `git worktree add -b bot/<tarea>-<slug> <datos>/worktrees/<tarea> <base>`.
//!   Después clona con reflink (`cp --reflink=always`) los directorios ignorados pesados del
//!   repositorio origen (`target/`, `node_modules/`) para no compilar desde cero. En btrfs o
//!   XFS es casi instantáneo (21 GB de `target/` en ~1,7 s); en ext4 o tmpfs no hay reflink y
//!   `node_modules` se copia de forma normal, hasta [`MAX_PLAIN_COPY_BYTES`] y dejando libre
//!   [`RESERVE_BYTES`]; `target/` se deja fuera.
//! - [`cleanup`]: `git worktree remove` solo si no hay cambios sin confirmar ni commits que no
//!   estén en ninguna otra rama, remota o etiqueta; si los hay, se conserva y se dice por qué.
//! - [`inspect`] y [`archive_and_remove`] (#312): estado de un worktree para
//!   `list_worktrees` y la limpieza de `prune_worktrees`, que archiva los cambios sin
//!   confirmar como parche antes de borrar y conserva las ramas con commits propios.
//! - [`main_checkout_warning`]: aviso si un bot va a trabajar en el worktree principal de un
//!   repositorio que tiene un omabotd de desarrollo corriendo.
//!
//! Todo es síncrono (procesos `git` y `cp`): el daemon lo llama con `spawn_blocking`.

use std::ffi::{OsStr, OsString};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use omabot_proto::TaskId;
use omabot_store::daily::RESERVE_BYTES;
use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::time::{Instant as Deadline, timeout_at};

/// Directorios ignorados que se clonan con reflink si existen en el repositorio origen.
pub const CACHE_DIRS: &[&str] = &["target", "node_modules"];
/// La única caché que se copia de forma normal si no hay reflink: sin ella
/// no se pueden pasar las pruebas de la app, y ocupa mucho menos que `target`.
const PLAIN_COPY_DIR: &str = "node_modules";
/// Tope de esa copia, por carpeta.
pub(crate) const MAX_PLAIN_COPY_BYTES: u64 = 500 * 1024 * 1024;
/// Serializa medida y copia para que varios worktrees no consuman la misma reserva.
static PLAIN_COPY_LOCK: Mutex<()> = Mutex::new(());
/// Profundidad máxima a la que se buscan (p. ej. `apps/desktop/node_modules` está a 3).
const CACHE_DEPTH: usize = 3;
/// Largo máximo del slug del título en el nombre de la rama.
const MAX_SLUG: usize = 40;
/// Commits que puede llevar `origin/main` por delante del punto en que la base de una tarea
/// nueva se separa de ella (#1320). Más atrás, el worktree no se crea: la rama nacería de un
/// código ya muy distinto y la primera integración traería cientos de ficheros.
pub const MAX_BASE_BEHIND: u32 = 500;

/// Worktree listo para una tarea.
#[derive(Debug, Clone, Serialize)]
pub struct Created {
    pub path: PathBuf,
    pub branch: String,
    /// Commit del que sale la rama.
    pub base_sha: String,
    /// Rama base contra la que se abrirá el PR (`pr_create`), si se pudo saber: la `base`
    /// pedida si es una rama o, sin `base`, la rama actual del repositorio. Se guarda en la
    /// configuración de git de la rama de la tarea (`branch.<rama>.omabotbase`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Ya existía (se llama dos veces a `task_start`): no se ha tocado.
    pub reused: bool,
    pub caches: Vec<CacheCopy>,
    /// Ficheros copiados de la copia principal (`include` de `.omabot/worktree.toml`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<crate::wtsetup::IncludeCopy>,
    /// El `setup` de `.omabot/worktree.toml`, si lo hay.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup: Option<crate::wtsetup::SetupResult>,
}

/// Resultado de clonar un directorio de caché.
#[derive(Debug, Clone, Serialize)]
pub struct CacheCopy {
    /// Ruta relativa a la raíz del repositorio (`target`, `apps/desktop/node_modules`…).
    pub dir: String,
    /// `false` sin `skipped`: copia normal sin reflink.
    pub reflinked: bool,
    pub millis: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// Qué ha pasado al limpiar el worktree de una tarea.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cleanup {
    Removed,
    /// Se conserva: tiene trabajo que se perdería.
    Kept {
        reason: String,
    },
    /// Ya no estaba.
    Missing,
}

/// Rama de una tarea: `bot/<id>-<slug del título>`.
pub fn branch_name(task: TaskId, title: &str) -> String {
    let slug = slug(title);
    if slug.is_empty() {
        format!("bot/{task}")
    } else {
        format!("bot/{task}-{slug}")
    }
}

/// Título → `minusculas-sin-acentos`, como mucho [`MAX_SLUG`] caracteres.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= MAX_SLUG {
            break;
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// `git -C dir` endurecido: sin hooks, fsmonitor ni filtros del repositorio (#339, ver
/// [`crate::safegit`]).
pub(crate) fn git(dir: &Path) -> Command {
    crate::safegit::git(dir)
}

/// Comprueba que una base solicitada apunta a una rama publicada en `origin`.
pub(crate) fn validate_origin_base(repo: &Path, base: Option<&str>) -> Result<(), String> {
    let Some(base) = base.map(str::trim).filter(|base| !base.is_empty()) else {
        return Ok(());
    };
    let mut remotes = git(repo);
    remotes.arg("remote");
    let remotes = run(remotes)?;
    if !remotes.lines().any(|remote| remote == "origin") {
        return Ok(());
    }
    let name = base.strip_prefix("origin/").unwrap_or(base);
    let mut check_ref = git(repo);
    check_ref.args(["check-ref-format", "--branch", name]);
    if !check_ref
        .output()
        .map_err(|error| format!("no se pudo validar la base solicitada: {error}"))?
        .status
        .success()
    {
        return Err("el nombre de la base solicitada no es válido".into());
    }
    let reference = format!("refs/remotes/origin/{name}");
    let mut command = git(repo);
    command.args(["show-ref", "--verify", "--quiet", &reference]);
    let output = command
        .output()
        .map_err(|error| format!("no se pudo consultar las referencias de origin: {error}"))?;
    if output.status.success() {
        Ok(())
    } else if output.status.code() == Some(1) {
        Err(
            "la base solicitada no existe en origin; usa origin/main o publica antes esa rama"
                .into(),
        )
    } else {
        Err(format!(
            "no se pudieron consultar las referencias de origin: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Comprueba que el commit `base_sha` en que nacería una tarea parte de un `origin/main`
/// reciente (#1320): debe compartir historia con `origin/main` y separarse de ella como mucho
/// `max_behind` commits atrás. Sin remoto `origin` no hay con qué comparar y se acepta; con
/// `origin` configurado pero sin `origin/main` legible se rechaza, porque no se puede
/// comprobar. `base` es la base tal como se pidió, para el mensaje.
pub(crate) fn check_base_freshness(
    repo: &Path,
    base: &str,
    base_sha: &str,
    max_behind: u32,
) -> Result<(), String> {
    const REFERENCE: &str = "refs/remotes/origin/main";
    let mut remotes = git(repo);
    remotes.arg("remote");
    if !run(remotes)?.lines().any(|remote| remote == "origin") {
        return Ok(());
    }
    let mut c = git(repo);
    c.args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("{REFERENCE}^{{commit}}"));
    let out = c
        .output()
        .map_err(|e| format!("no se pudo leer origin/main: {e}"))?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let detail = if detail.is_empty() {
            "no existe o no apunta a un commit".to_owned()
        } else {
            detail
        };
        return Err(format!(
            "origin está configurado pero no se puede leer origin/main ({detail}): no se \
             crea el worktree sin comprobar la base. Actualiza la copia principal con \
             `git fetch origin main`"
        ));
    }
    let main = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let short = &base_sha[..base_sha.len().min(12)];
    let mut c = git(repo);
    c.args(["merge-base", base_sha, &main]);
    let out = c
        .output()
        .map_err(|e| format!("no se pudo comparar la base con origin/main: {e}"))?;
    if !out.status.success() {
        if out.status.code() == Some(1) && out.stderr.is_empty() {
            return Err(format!(
                "la base «{base}» ({short}) no comparte historia con origin/main: no se crea el \
                 worktree. Usa origin/main como base"
            ));
        }
        return Err(format!(
            "no se pudo comparar la base con origin/main: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let fork = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let mut c = git(repo);
    c.args(["rev-list", "--count"])
        .arg(format!("{fork}..{main}"));
    let behind: u32 = run(c)?
        .parse()
        .map_err(|e| format!("no se pudo contar la distancia a origin/main: {e}"))?;
    if behind > max_behind {
        return Err(format!(
            "la base «{base}» ({short}) se separa de origin/main {behind} commits atrás (máximo \
             {max_behind}): no se crea el worktree desde una base tan antigua. Usa origin/main \
             como base o actualiza la copia principal"
        ));
    }
    Ok(())
}

/// Directorios administrativos canónicos de una copia de Git.
pub(crate) fn checkout_query_deadline() -> Deadline {
    Deadline::now() + Duration::from_secs(3)
}

fn spawn_checkout_query(c: &mut tokio::process::Command) -> Option<tokio::process::Child> {
    use std::process::Stdio;
    c.process_group(0)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()
}

async fn checkout_query_output(
    mut child: tokio::process::Child,
    deadline: Deadline,
) -> Option<Output> {
    let group = i32::try_from(child.id()?).ok()?;
    let mut stdout = child.stdout.take()?;
    let mut stderr = child.stderr.take()?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    // Lee a la vez que espera. Conserva el líder sin recoger hasta cerrar el
    // pipe para que su identificador no se pueda reutilizar al matar el grupo.
    let result = timeout_at(deadline, async {
        tokio::try_join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))?;
        child.wait().await
    })
    .await;
    if let Ok(Ok(status)) = result {
        return Some(Output {
            status,
            stdout: out,
            stderr: err,
        });
    }
    // SAFETY: el hijo arrancó en su propio grupo; su PID identifica ese grupo.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    let _ = child.wait().await;
    None
}

async fn checkout_query(dir: &Path, args: &[&str], deadline: Deadline) -> Option<Output> {
    if Deadline::now() >= deadline {
        return None;
    }
    let mut c = crate::safegit::git_for_checkout_query(dir);
    c.args(args);
    checkout_query_output(spawn_checkout_query(&mut c)?, deadline).await
}

pub(crate) async fn checkout_paths(
    dir: &Path,
    deadline: Deadline,
) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let out = checkout_query(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
        deadline,
    )
    .await?;
    if !out.status.success() {
        return None;
    }
    let mut paths = out.stdout.split(|b| *b == b'\n');
    let mut next = || {
        Path::new(OsStr::from_bytes(paths.next()?))
            .canonicalize()
            .ok()
    };
    Some((next()?, next()?, next()?))
}

/// Raíz principal registrada por Git o acreditada por task_start. Git puede listar el
/// directorio administrativo como primera entrada con --separate-git-dir: comprueba
/// que la ruta candidata sea de verdad una copia de trabajo principal del mismo repo.
pub(crate) async fn task_main_checkout(
    worktree: &Path,
    origin: Option<&Path>,
    deadline: Deadline,
) -> Option<PathBuf> {
    let (_, _, common) = checkout_paths(worktree, deadline).await?;
    let verified = async |path: &Path| {
        let path = path.canonicalize().ok()?;
        let (top, git, shared) = checkout_paths(&path, deadline).await?;
        (top == path && git == common && shared == common).then_some(path)
    };
    if let Some(origin) = origin
        && let Some(path) = verified(origin).await
    {
        return Some(path);
    }
    let out = checkout_query(
        worktree,
        &["worktree", "list", "--porcelain", "-z"],
        deadline,
    )
    .await?;
    if !out.status.success() {
        return None;
    }
    let path = out
        .stdout
        .split(|b| *b == 0)
        .next()?
        .strip_prefix(b"worktree ")?;
    verified(Path::new(OsStr::from_bytes(path))).await
}

/// Ejecuta y devuelve stdout recortado, o el error con stderr.
pub(crate) fn run(mut command: Command) -> Result<String, String> {
    let out: Output = command
        .output()
        .map_err(|e| format!("no se pudo ejecutar {:?}: {e}", command.get_program()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        // Sin `-C <dir>`, `--git-dir <dir>` ni los `-c` del endurecimiento.
        let mut args = Vec::new();
        let mut it = command.get_args().map(OsStr::to_string_lossy);
        while let Some(a) = it.next() {
            if matches!(a.as_ref(), "-C" | "-c" | "--git-dir") {
                it.next();
            } else {
                args.push(a);
            }
        }
        Err(format!(
            "git {} falló: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Raíz del worktree que contiene `dir`.
pub(crate) fn toplevel(dir: &Path) -> Result<PathBuf, String> {
    let mut c = git(dir);
    c.args(["rev-parse", "--show-toplevel"]);
    run(c)
        .map(PathBuf::from)
        .map_err(|_| format!("{} no es un repositorio de git", dir.display()))
}

/// Crea (o reutiliza) el worktree de la tarea `task` en `<root>/<task>`, con las cachés de
/// [`CACHE_DIRS`].
pub fn create(
    root: &Path,
    repo: &Path,
    task: TaskId,
    title: &str,
    base: Option<&str>,
) -> Result<Created, String> {
    create_with(root, repo, task, title, base, CACHE_DIRS)
}

/// Como [`create`], con los nombres de los directorios de caché que se clonan con reflink
/// (`reflink` de `.omabot/worktree.toml`).
pub fn create_with<S: AsRef<str>>(
    root: &Path,
    repo: &Path,
    task: TaskId,
    title: &str,
    base: Option<&str>,
    cache_names: &[S],
) -> Result<Created, String> {
    let repo = toplevel(repo)?;
    std::fs::create_dir_all(root).map_err(|e| format!("creando {}: {e}", root.display()))?;
    // git da rutas reales: se compara con la ruta canónica.
    let root = root
        .canonicalize()
        .map_err(|e| format!("{}: {e}", root.display()))?;
    let path = root.join(task.to_string());
    let branch = branch_name(task, title);

    // ¿Ya existe? Si es un worktree de este repositorio, se reutiliza tal cual.
    if path.exists() {
        let top = toplevel(&path).ok();
        let current = {
            let mut c = git(&path);
            c.args(["branch", "--show-current"]);
            run(c).unwrap_or_default()
        };
        if top.as_deref() != Some(path.as_path()) {
            return Err(format!(
                "{} existe y no es un worktree de git: bórralo o revisa la tarea",
                path.display()
            ));
        }
        let mut c = git(&path);
        c.args(["rev-parse", "HEAD"]);
        let branch = if current.is_empty() { branch } else { current };
        return Ok(Created {
            base_sha: run(c)?,
            base_branch: base_branch_of(&path, &branch),
            branch,
            path,
            reused: true,
            caches: Vec::new(),
            includes: Vec::new(),
            setup: None,
        });
    }

    let requested = base.map(str::trim).filter(|b| !b.is_empty());
    let base = requested.unwrap_or("HEAD");
    let mut c = git(&repo);
    c.args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("{base}^{{commit}}"));
    let base_sha = run(c).map_err(|_| format!("la base «{base}» no existe en el repositorio"))?;

    let mut c = git(&repo);
    c.args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}"));
    let exists = run(c).is_ok();
    if !exists {
        // La rama nueva saldría de `base_sha`: no desde una base ajena o muy atrasada (#1320).
        check_base_freshness(&repo, base, &base_sha, MAX_BASE_BEHIND)?;
    }
    let mut c = git(&repo);
    c.args(["worktree", "add", "--quiet"]);
    if exists {
        // La rama sobrevivió a un worktree anterior de la misma tarea: se retoma.
        c.arg(&path).arg(&branch);
    } else {
        c.arg("-b").arg(&branch).arg(&path).arg(&base_sha);
    }
    let subvolume = crate::checkpoints::prepare_worktree(&root, &path, task);
    let checkout = omabot_engines::Execution::output_blocking(c, "git-worktree").and_then(|out| {
        if out.status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ))
        }
    });
    if let Err(e) = checkout {
        if subvolume {
            // Si Git no llegó a registrar el worktree, solo quita el subvolumen vacío.
            let _ = std::fs::remove_dir(&path);
        }
        return Err(format!("git worktree add falló: {e}"));
    }

    // Rama base para el PR: la pedida si es una rama (local o de `origin`) o la actual.
    let base_branch = match requested {
        Some(b) => {
            let name = b.strip_prefix("origin/").unwrap_or(b);
            let is_branch = |r: String| {
                let mut c = git(&repo);
                c.args(["rev-parse", "--verify", "--quiet", &r]);
                run(c).is_ok()
            };
            (is_branch(format!("refs/heads/{name}"))
                || is_branch(format!("refs/remotes/origin/{name}")))
            .then(|| name.to_owned())
        }
        None => {
            let mut c = git(&repo);
            c.args(["symbolic-ref", "--short", "-q", "HEAD"]);
            run(c).ok().filter(|b| !b.is_empty())
        }
    }
    .filter(|b| *b != branch);
    // Una tarea puede arrancar de un SHA detached. Solo asociamos la rama por defecto
    // cuando el SHA está contenido en ella; no inventamos una base para otros commits.
    let base_branch = base_branch.or_else(|| {
        let mut c = git(&repo);
        c.args(["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]);
        let candidates = run(c)
            .ok()
            .and_then(|head| head.strip_prefix("origin/").map(str::to_owned))
            .into_iter()
            .chain(std::iter::once("main".to_owned()));
        candidates.into_iter().find(|candidate| {
            let remote_ref = format!("refs/remotes/origin/{candidate}");
            let mut c = git(&repo);
            c.args(["merge-base", "--is-ancestor", &base_sha, &remote_ref]);
            run(c).is_ok()
        })
    });
    if let Some(b) = &base_branch {
        let mut c = git(&repo);
        c.args(["config", &format!("branch.{branch}.omabotbase"), b]);
        if let Err(e) = run(c) {
            tracing::warn!("no se pudo apuntar la rama base de {branch}: {e}");
        }
    }

    let caches = clone_caches(&repo, &path, cache_names, &CopyEnv::REAL);
    Ok(Created {
        path,
        branch,
        base_branch,
        base_sha,
        reused: false,
        caches,
        includes: Vec::new(),
        setup: None,
    })
}

/// Rama base apuntada por [`create`] para la rama `branch` del worktree `dir`.
pub fn base_branch_of(dir: &Path, branch: &str) -> Option<String> {
    let mut c = git(dir);
    c.args(["config", "--get", &format!("branch.{branch}.omabotbase")]);
    run(c).ok().filter(|b| !b.is_empty())
}

/// Directorios de caché ignorados por git en `repo` (relativos a él).
fn find_caches<S: AsRef<str>>(repo: &Path, names: &[S]) -> Vec<PathBuf> {
    fn walk<S: AsRef<str>>(
        repo: &Path,
        names: &[S],
        rel: &Path,
        depth: usize,
        out: &mut Vec<PathBuf>,
    ) {
        let Ok(entries) = std::fs::read_dir(repo.join(rel)) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name();
            if name == ".git" || !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let child = rel.join(&name);
            if names.iter().any(|c| OsStr::new(c.as_ref()) == name) {
                out.push(child);
            } else if depth > 1 {
                walk(repo, names, &child, depth - 1, out);
            }
        }
    }
    let mut found = Vec::new();
    walk(repo, names, Path::new(""), CACHE_DEPTH, &mut found);
    found.retain(|rel| {
        let mut c = git(repo);
        c.args(["check-ignore", "-q"]).arg(rel);
        c.output().is_ok_and(|o| o.status.success())
    });
    found
}

/// Cómo se pueden llevar ficheros de un directorio a otro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloneSupport {
    Reflink,
    /// Están en discos (sistemas de ficheros) distintos: no hay reflink posible.
    OtherDisk,
    /// Es el mismo, pero no admite reflink (ext4, tmpfs…).
    Unsupported,
}

/// Compara el disco de `source` con el del directorio `dest`.
///
/// No basta con `st_dev`: cada subvolumen de btrfs tiene el suyo (y el worktree puede ser uno,
/// ver [`crate::checkpoints::prepare_worktree`]) aunque entre ellos sí hay reflink. Por eso
/// decide el kernel, clonando un solo fichero: `EXDEV` es «otro sistema de ficheros».
pub(crate) fn clone_support(source: &Path, dest: &Path) -> CloneSupport {
    #[cfg(target_os = "linux")]
    {
        use rustix::io::Errno;
        match clone_one_file(source, dest) {
            Some(Ok(())) => return CloneSupport::Reflink,
            Some(Err(Errno::XDEV)) => return CloneSupport::OtherDisk,
            Some(Err(Errno::OPNOTSUPP | Errno::NOTTY | Errno::NOSYS)) => {
                return CloneSupport::Unsupported;
            }
            _ => {}
        }
    }
    // Sin una respuesta clara: `st_dev` y, si coincide, que lo intente `cp`.
    let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    if dev(source) == dev(dest) {
        CloneSupport::Reflink
    } else {
        CloneSupport::OtherDisk
    }
}

/// Clona el primer fichero de `source` en uno temporal sin nombre de `dest`. `None` si no hay
/// con qué probar.
#[cfg(target_os = "linux")]
fn clone_one_file(source: &Path, dest: &Path) -> Option<rustix::io::Result<()>> {
    let mut stack = vec![source.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                stack.push(e.path());
            } else if kind.is_file()
                && let Ok(from) = std::fs::File::open(e.path())
            {
                let to = tempfile::tempfile_in(dest).ok()?;
                return Some(rustix::fs::ioctl_ficlone(&to, &from));
            }
        }
    }
    None
}

/// Espacio libre para el daemon en el disco de `path`.
fn free_bytes(path: &Path) -> Option<u64> {
    let fs = rustix::fs::statvfs(path).ok()?;
    Some(fs.f_bavail.saturating_mul(fs.f_frsize))
}

/// Lo que ocupará una copia normal de `path`, o `None` si pasa de `max` (deja de contar).
fn copy_size(path: &Path, max: u64) -> std::io::Result<Option<u64>> {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir)? {
            let e = e?;
            let meta = std::fs::symlink_metadata(e.path())?;
            if meta.is_dir() {
                stack.push(e.path());
            }
            // Muchos ficheros pequeños ocupan más de lo que suman: cuentan los bloques.
            total = total.saturating_add(meta.len().max(meta.blocks().saturating_mul(512)));
            if total > max {
                return Ok(None);
            }
        }
    }
    Ok(Some(total))
}

/// Raíz abierta una vez, con su identidad y ruta canónica para detectar una sustitución.
struct AnchoredRoot {
    fd: OwnedFd,
    path: PathBuf,
    identity: (u128, u128),
}

impl AnchoredRoot {
    fn open(path: &Path) -> Result<Self, String> {
        let name = path
            .file_name()
            .ok_or_else(|| "la raíz no tiene un último componente seguro".to_owned())?;
        let parent_path = path
            .parent()
            .ok_or_else(|| "la raíz no tiene un directorio padre".to_owned())?
            .canonicalize()
            .map_err(|e| format!("no se pudo resolver la raíz: {e}"))?;
        let parent = crate::anchored::open_dir_no_symlinks(&parent_path)
            .map_err(|e| format!("no se pudo anclar el padre de la raíz: {e}"))?;
        let fd = crate::anchored::open_below(
            &parent,
            Path::new(name),
            crate::anchored::DIR,
            rustix::fs::Mode::empty(),
        )
        .map_err(|e| format!("no se pudo anclar la raíz sin seguir enlaces: {e}"))?;
        let path = parent_path.join(name);
        let stat =
            rustix::fs::fstat(&fd).map_err(|e| format!("no se pudo comprobar la raíz: {e}"))?;
        let identity = (stat.st_dev as u128, stat.st_ino as u128);
        if !path_has_identity(&path, identity) {
            return Err("cambió la raíz al anclarla".into());
        }
        Ok(Self { fd, path, identity })
    }

    fn is_current(&self) -> bool {
        self.path
            .canonicalize()
            .is_ok_and(|current| current == self.path)
            && path_has_identity(&self.path, self.identity)
    }

    fn open_dir(&self, rel: &Path) -> rustix::io::Result<OwnedFd> {
        if rel.as_os_str().is_empty() || rel == Path::new(".") {
            rustix::io::fcntl_dupfd_cloexec(&self.fd, 3)
        } else {
            crate::anchored::open_below(
                &self.fd,
                rel,
                crate::anchored::DIR,
                rustix::fs::Mode::empty(),
            )
        }
    }
}

fn path_has_identity(path: &Path, expected: (u128, u128)) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| (meta.dev() as u128, meta.ino() as u128) == expected)
}

fn fd_identity(fd: &OwnedFd) -> Result<(u128, u128), String> {
    rustix::fs::fstat(fd)
        .map(|stat| (stat.st_dev as u128, stat.st_ino as u128))
        .map_err(|e| format!("no se pudo comprobar el directorio anclado: {e}"))
}

/// Temporal privado dentro del padre anclado. El nombre solo se elimina mientras siga apuntando
/// al mismo directorio que abrimos; un sustituto queda intacto.
struct CacheStaging<'a> {
    parent: &'a OwnedFd,
    name: OsString,
    fd: OwnedFd,
    identity: (u128, u128),
}

impl<'a> CacheStaging<'a> {
    fn create(parent: &'a OwnedFd) -> Result<Self, String> {
        for _ in 0..8 {
            let name = OsString::from(format!(".omabot-cache-{}", TaskId::now_v7()));
            match rustix::fs::mkdirat(parent, &name, rustix::fs::Mode::from_raw_mode(0o700)) {
                Ok(()) => {}
                Err(rustix::io::Errno::EXIST) => continue,
                Err(e) => return Err(format!("no se pudo crear la copia temporal: {e}")),
            }
            let fd = crate::anchored::open_below(
                parent,
                Path::new(&name),
                crate::anchored::DIR,
                rustix::fs::Mode::empty(),
            )
            .map_err(|e| format!("no se pudo anclar la copia temporal: {e}"))?;
            let stat = rustix::fs::fstat(&fd)
                .map_err(|e| format!("no se pudo comprobar la copia temporal: {e}"))?;
            let identity = (stat.st_dev as u128, stat.st_ino as u128);
            if !entry_matches(parent, &name, identity) {
                return Err("cambió la copia temporal al crearla".into());
            }
            return Ok(Self {
                parent,
                name,
                fd,
                identity,
            });
        }
        Err("no se pudo reservar un nombre para la copia temporal".into())
    }

    /// Retira la copia solo si el nombre sigue designando el directorio que abrimos antes de
    /// `cp`. Si hay sustitución o queda una entrada dudosa, no recorre ni borra ese contenido.
    fn discard_owned_child(&self, name: &OsStr, identity: (u128, u128), child: &OwnedFd) -> bool {
        if fd_identity(child).ok() != Some(identity) || !entry_matches(&self.fd, name, identity) {
            return false;
        }
        clear_owned_copy_dir(child);
        fd_identity(child).ok() == Some(identity)
            && entry_matches(&self.fd, name, identity)
            && rustix::fs::unlinkat(&self.fd, name, rustix::fs::AtFlags::REMOVEDIR).is_ok()
    }
}

impl Drop for CacheStaging<'_> {
    fn drop(&mut self) {
        if !entry_matches(self.parent, &self.name, self.identity) {
            return;
        }
        // Aparta el nombre de forma atómica antes de quitarlo. Si alguien lo sustituyó entre
        // la comprobación y el rename, se restaura la entrada dudosa y no se borra.
        let quarantine = OsString::from(format!(".omabot-cache-cleanup-{}", TaskId::now_v7()));
        if rustix::fs::renameat_with(
            self.parent,
            &self.name,
            self.parent,
            &quarantine,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .is_err()
        {
            return;
        }
        if !entry_matches(self.parent, &quarantine, self.identity) {
            let _ = rustix::fs::renameat_with(
                self.parent,
                &quarantine,
                self.parent,
                &self.name,
                rustix::fs::RenameFlags::NOREPLACE,
            );
            return;
        }
        // `rmdir` solo quita el staging si está vacío. Un hijo parcial o sustituido queda
        // conservado para no borrar contenido que ya no podamos atribuir con certeza.
        if entry_matches(self.parent, &quarantine, self.identity) {
            let _ = rustix::fs::unlinkat(self.parent, &quarantine, rustix::fs::AtFlags::REMOVEDIR);
        }
    }
}

fn entry_matches(dir: &OwnedFd, name: &OsStr, identity: (u128, u128)) -> bool {
    rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|stat| (stat.st_dev as u128, stat.st_ino as u128) == identity)
}

/// Limpia una copia que conserva el descriptor e identidad capturados antes de copiar.
/// Nunca sigue enlaces. Si una entrada cambia durante el recorrido, se deja en el directorio y
/// el `rmdir` del hijo falla de forma segura.
fn clear_owned_copy_dir(dir: &OwnedFd) {
    let Ok(entries) = std::fs::read_dir(descriptor_path(dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        match crate::anchored::open_below(
            dir,
            Path::new(&name),
            crate::anchored::DIR,
            rustix::fs::Mode::empty(),
        ) {
            Ok(child) => {
                let Ok(identity) = fd_identity(&child) else {
                    continue;
                };
                if !entry_matches(dir, &name, identity) {
                    continue;
                }
                clear_owned_copy_dir(&child);
                if entry_matches(dir, &name, identity) {
                    let _ = rustix::fs::unlinkat(dir, &name, rustix::fs::AtFlags::REMOVEDIR);
                }
            }
            Err(_) => {
                let Ok(stat) =
                    rustix::fs::statat(dir, &name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
                else {
                    continue;
                };
                let identity = (stat.st_dev as u128, stat.st_ino as u128);
                if entry_matches(dir, &name, identity) {
                    let _ = rustix::fs::unlinkat(dir, &name, rustix::fs::AtFlags::empty());
                }
            }
        }
    }
}

/// Copia mediante un temporal privado anclado y publica únicamente un directorio real.
fn copy_dir(
    args: &[&str],
    source: &OwnedFd,
    parent: &OwnedFd,
    target_name: &OsStr,
    ensure_current: impl Fn() -> Result<(), String>,
    validate: impl FnOnce(&Path, &OwnedFd, &OsStr) -> Result<(), String>,
) -> Result<(), String> {
    ensure_current()?;
    let staging = CacheStaging::create(parent)?;
    rustix::fs::mkdirat(
        &staging.fd,
        target_name,
        rustix::fs::Mode::from_raw_mode(0o700),
    )
    .map_err(|e| format!("no se pudo reservar el directorio temporal: {e}"))?;
    let staged_dir = crate::anchored::open_below(
        &staging.fd,
        Path::new(target_name),
        crate::anchored::DIR,
        rustix::fs::Mode::empty(),
    )
    .map_err(|e| format!("no se pudo anclar el directorio temporal: {e}"))?;
    let staged_identity = fd_identity(&staged_dir)?;
    if !entry_matches(&staging.fd, target_name, staged_identity) {
        return Err("cambió el directorio temporal al reservarlo".into());
    }
    let child_source_fd = duplicate_cloexec_fd(source)?;
    let child_staging_fd = duplicate_cloexec_fd(&staged_dir)?;
    let child_target = descriptor_path(&child_staging_fd).join(".");
    ensure_current()?;
    let pass_fds = [child_source_fd.as_raw_fd(), child_staging_fd.as_raw_fd()];
    let mut command = Command::new("cp");
    command
        .args(args)
        .arg(descriptor_path(&child_source_fd).join("."))
        .arg(&child_target);
    // Los duplicados siguen siendo CLOEXEC en el daemon. Solo el hijo de cp los abre antes
    // de exec, así no se filtran a otros procesos lanzados mientras dura la copia.
    unsafe {
        command.pre_exec(move || {
            for raw_fd in pass_fds {
                let fd = BorrowedFd::borrow_raw(raw_fd);
                rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::empty())
                    .map_err(|e| std::io::Error::from_raw_os_error(e.raw_os_error()))?;
            }
            Ok(())
        });
    }
    let result = match command.output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            Err(stderr.lines().next().unwrap_or("cp falló").to_owned())
        }
        Err(e) => Err(e.to_string()),
    };
    match result {
        Ok(()) => {
            if !entry_matches(&staging.fd, target_name, staged_identity) {
                return Err("cambió el directorio temporal antes de publicarlo".into());
            }
            if let Err(detail) = validate(&descriptor_path(&staged_dir), &staging.fd, target_name) {
                // La copia medida es nuestra mientras coincidan tanto el descriptor como la
                // entrada abierta antes de cp; en ese caso se recupera espacio tras rechazarla.
                if staging.discard_owned_child(target_name, staged_identity, &staged_dir) {
                    return Err(detail);
                }
                return Err(format!(
                    "{detail}; el temporal puede haberse conservado porque no se pudo confirmar su limpieza"
                ));
            }
            if !entry_matches(&staging.fd, target_name, staged_identity) {
                return Err("cambió el directorio temporal antes de publicarlo".into());
            }
            ensure_current()?;
            if !entry_matches(&staging.fd, target_name, staged_identity) {
                return Err("cambió el directorio temporal antes de publicarlo".into());
            }
            rustix::fs::renameat_with(
                &staging.fd,
                target_name,
                parent,
                target_name,
                rustix::fs::RenameFlags::NOREPLACE,
            )
            .map_err(|e| format!("no se pudo publicar la copia: {e}"))
        }
        Err(detail) => Err(detail),
    }
}

fn duplicate_cloexec_fd(fd: &OwnedFd) -> Result<OwnedFd, String> {
    rustix::io::fcntl_dupfd_cloexec(fd, 3)
        .map_err(|e| format!("no se pudo pasar el directorio anclado a cp: {e}"))
}

fn descriptor_path(fd: &OwnedFd) -> PathBuf {
    Path::new("/dev/fd").join(fd.as_raw_fd().to_string())
}

/// De qué depende copiar las cachés; las pruebas ponen dobles.
#[derive(Clone, Copy)]
struct CopyEnv {
    support: fn(&Path, &Path) -> CloneSupport,
    free: fn(&Path) -> Option<u64>,
    max_bytes: u64,
}

impl CopyEnv {
    const REAL: Self = Self {
        support: clone_support,
        free: free_bytes,
        max_bytes: MAX_PLAIN_COPY_BYTES,
    };
}

/// Lleva las cachés de `repo` al worktree `dest`: con reflink o, sin reflink, solo
/// `node_modules` con una copia normal (ver el módulo). Deja una línea en el log por carpeta.
fn clone_caches<S: AsRef<str>>(
    repo: &Path,
    dest: &Path,
    names: &[S],
    env: &CopyEnv,
) -> Vec<CacheCopy> {
    let mut out = Vec::new();
    let repo_root = AnchoredRoot::open(repo);
    let worktree_root = AnchoredRoot::open(dest);
    let rels = find_caches(repo, names);
    for rel in rels {
        let dir = rel.to_string_lossy().into_owned();
        let started = Instant::now();
        let copied = match (&repo_root, &worktree_root) {
            (Ok(repo_root), Ok(worktree_root)) => {
                clone_cache_anchored(repo_root, worktree_root, &rel, env)
            }
            (Err(error), _) => Err(error.clone()),
            (_, Err(error)) => Err(error.clone()),
        };
        let millis = started.elapsed().as_millis() as u64;
        out.push(match copied {
            Ok(reflinked) => {
                let how = if reflinked {
                    "clonada con reflink"
                } else {
                    "copiada sin reflink"
                };
                tracing::info!(dir, millis, "caché {how}");
                CacheCopy {
                    dir,
                    reflinked,
                    millis,
                    skipped: None,
                }
            }
            Err(reason) => {
                tracing::info!(dir, "caché sin copiar: {reason}");
                CacheCopy {
                    dir,
                    reflinked: false,
                    millis: 0,
                    skipped: Some(reason),
                }
            }
        });
    }
    out
}

/// Una caché: `Ok(true)` con reflink, `Ok(false)` con copia normal, o por qué no se copia.
#[cfg(test)]
fn clone_cache(repo: &Path, worktree: &Path, rel: &Path, env: &CopyEnv) -> Result<bool, String> {
    let repo_root = AnchoredRoot::open(repo)?;
    let worktree_root = AnchoredRoot::open(worktree)?;
    clone_cache_anchored(&repo_root, &worktree_root, rel, env)
}

fn clone_cache_anchored(
    repo_root: &AnchoredRoot,
    worktree_root: &AnchoredRoot,
    rel: &Path,
    env: &CopyEnv,
) -> Result<bool, String> {
    if !repo_root.is_current() || !worktree_root.is_current() {
        return Err("cambió la raíz antes de copiar la caché".into());
    }
    let source = repo_root
        .open_dir(rel)
        .map_err(|e| format!("no se pudo anclar la caché origen: {e}"))?;
    let source_identity = fd_identity(&source)?;
    let source_path = descriptor_path(&source);
    let parent_rel = rel
        .parent()
        .ok_or_else(|| "el destino sale del worktree".to_owned())?;
    let parent = safe_cache_parent(worktree_root, rel)?;
    let parent_identity = fd_identity(&parent)?;
    let target_name = rel
        .file_name()
        .ok_or_else(|| "el destino no tiene nombre".to_owned())?;
    match crate::anchored::open_below(
        &parent,
        Path::new(target_name),
        crate::anchored::PATH,
        rustix::fs::Mode::empty(),
    ) {
        Ok(_) => return Err("ya existe en el worktree".into()),
        Err(rustix::io::Errno::NOENT) => {}
        Err(e) => return Err(format!("no se pudo comprobar el destino: {e}")),
    }
    let parent_path = descriptor_path(&parent);
    let support = (env.support)(&source_path, &parent_path);
    let ensure_current = || {
        if !repo_root.is_current()
            || !worktree_root.is_current()
            || !root_entry_matches(worktree_root, parent_rel, parent_identity)
            || !root_entry_matches(repo_root, rel, source_identity)
        {
            return Err("cambió la raíz o el directorio anclado antes de publicar".into());
        }
        Ok(())
    };
    match support {
        CloneSupport::Reflink => copy_dir(
            &["-a", "--reflink=always"],
            &source,
            &parent,
            target_name,
            ensure_current,
            |_, _, _| Ok(()),
        )
        .map(|()| true)
        .map_err(|e| format!("no se pudo clonar con reflink ({e}): se compilará desde cero")),
        CloneSupport::OtherDisk | CloneSupport::Unsupported
            if rel.file_name() != Some(OsStr::new(PLAIN_COPY_DIR)) =>
        {
            let reason = match support {
                CloneSupport::Unsupported => "el sistema de ficheros no admite reflink",
                _ => "está en otro disco",
            };
            Err(format!(
                "{reason} y solo se copia {PLAIN_COPY_DIR}: se compilará desde cero"
            ))
        }
        CloneSupport::OtherDisk | CloneSupport::Unsupported => {
            let _reservation = PLAIN_COPY_LOCK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            use omabot_proto::fmt_bytes;
            let size = copy_size(&source_path, env.max_bytes)
                .map_err(|e| format!("sin reflink y no se pudo medir: {e}"))?
                .ok_or_else(|| {
                    format!(
                        "sin reflink y pasa del tope de {}",
                        fmt_bytes(env.max_bytes)
                    )
                })?;
            let free = (env.free)(&parent_path)
                .ok_or("sin reflink y no se pudo saber el espacio libre")?;
            if free < size.saturating_add(RESERVE_BYTES) {
                return Err(format!(
                    "sin reflink y no hay sitio: ocupa {}, quedan {} y se reservan {}",
                    fmt_bytes(size),
                    fmt_bytes(free),
                    fmt_bytes(RESERVE_BYTES)
                ));
            }
            ensure_current()?;
            copy_dir(&["-a"], &source, &parent, target_name, ensure_current, |staged, _, _| {
                let _final_size = copy_size(staged, env.max_bytes)
                    .map_err(|e| format!("sin reflink y no se pudo medir la copia: {e}"))?
                    .ok_or_else(|| {
                        format!(
                            "sin reflink y la copia supera el tope de {}",
                            fmt_bytes(env.max_bytes)
                        )
                    })?;
                let free = (env.free)(&parent_path)
                    .ok_or("sin reflink y no se pudo volver a medir el espacio libre")?;
                if free < RESERVE_BYTES {
                    return Err(format!(
                        "sin reflink y la copia dejaría poco espacio: quedan {} y se reservan {}",
                        fmt_bytes(free),
                        fmt_bytes(RESERVE_BYTES)
                    ));
                }
                Ok(())
            })
                .map(|()| false)
                .map_err(|e| format!("sin reflink y falló la copia: {e}"))
        }
    }
}

/// Abre el padre de `rel` por debajo de la raíz del worktree, sin seguir enlaces ni cruzar
/// montajes. El descriptor conserva el directorio comprobado aunque cambie su nombre.
fn safe_cache_parent(worktree_root: &AnchoredRoot, rel: &Path) -> Result<OwnedFd, String> {
    let relative_parent = rel
        .parent()
        .ok_or_else(|| "el destino sale del worktree".to_owned())?;
    worktree_root
        .open_dir(relative_parent)
        .map_err(|e| format!("el destino contiene un enlace o sale del worktree: {e}"))
}

fn root_entry_matches(root: &AnchoredRoot, rel: &Path, identity: (u128, u128)) -> bool {
    root.is_current()
        && root
            .open_dir(rel)
            .is_ok_and(|fd| fd_identity(&fd).ok() == Some(identity))
}

/// Limpia el worktree `path` de una tarea (y su rama, si no tiene nada propio).
pub fn cleanup(path: &Path, branch: Option<&str>) -> Result<Cleanup, String> {
    let Ok(path) = path.canonicalize() else {
        return Ok(Cleanup::Missing);
    };
    let path = path.as_path();
    if !path.is_dir() {
        return Ok(Cleanup::Missing);
    }
    if toplevel(path).ok().as_deref() != Some(path) {
        return Ok(Cleanup::Kept {
            reason: format!("{} no es un worktree de git", path.display()),
        });
    }
    let dirty = dirty_count(path)?;
    if dirty > 0 {
        return Ok(Cleanup::Kept {
            reason: format!("{dirty} ficheros con cambios sin confirmar"),
        });
    }
    let branch = branch
        .map(str::to_owned)
        .unwrap_or_else(|| current_branch(path));
    let unpushed = unpushed_count(path, &branch)?;
    if unpushed > 0 {
        return Ok(Cleanup::Kept {
            reason: format!("{unpushed} commits sin empujar en la rama {branch}"),
        });
    }
    remove_worktree(path, &branch, false)?;
    Ok(Cleanup::Removed)
}

/// Solo acepta el worktree secundario directo que corresponde a la tarea.
pub(crate) fn checked_task_worktree(root: &Path, task: TaskId, path: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let expected = root.join(task.to_string());
    if !std::fs::symlink_metadata(path).ok()?.is_dir()
        || path.canonicalize().ok()? != expected
        || !std::fs::symlink_metadata(expected.join(".git"))
            .ok()?
            .is_file()
        || toplevel(&expected).ok()? != expected
    {
        return None;
    }
    Some(expected)
}

/// No ocupa ni elimina una ruta que el repositorio use para fuentes.
#[cfg(target_os = "linux")]
pub(crate) fn generated_target_allowed(worktree: &Path) -> bool {
    let path = "target";
    let mut tracked = git(worktree);
    tracked.args(["ls-files", "--", path]);
    let mut ignored = git(worktree);
    ignored.args(["check-ignore", "--quiet", "--", path]);
    run(tracked).is_ok_and(|files| files.is_empty()) && run(ignored).is_ok()
}

/// Ficheros con cambios sin confirmar (incluidos los nuevos que no estén ignorados).
pub(crate) fn dirty_count(path: &Path) -> Result<u32, String> {
    let mut c = git(path);
    c.args(["status", "--porcelain"]);
    Ok(run(c)?.lines().count() as u32)
}

/// Salida de `git status --short` (una línea por fichero con cambios sin confirmar). A
/// diferencia de [`run`], no recorta el principio: la primera columna dice si está preparado.
pub(crate) fn status_short(path: &Path) -> Result<String, String> {
    let mut c = git(path);
    c.args(["status", "--short", "--untracked-files=all"]);
    let out = c
        .output()
        .map_err(|e| format!("no se pudo ejecutar git status: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git status falló: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

/// Rama actual del worktree (vacía con el `HEAD` suelto o si no es un worktree).
fn current_branch(path: &Path) -> String {
    let mut c = git(path);
    c.args(["branch", "--show-current"]);
    run(c).unwrap_or_default()
}

/// Commits de `HEAD` que no están en ninguna otra rama local, remota ni etiqueta.
fn unpushed_count(path: &Path, branch: &str) -> Result<u32, String> {
    let mut c = git(path);
    c.args(["rev-list", "--count", "HEAD", "--not"]);
    if !branch.is_empty() {
        c.arg(format!("--exclude={branch}"));
    }
    c.args(["--branches", "--remotes", "--tags"]);
    Ok(run(c)?.parse().unwrap_or(0))
}

/// `git worktree remove` (con `--force` si `force`) y, si `branch` no está vacía, borra la
/// rama: quien llama ya ha comprobado que sus commits están en otro sitio.
fn remove_worktree(path: &Path, branch: &str, force: bool) -> Result<(), String> {
    let mut c = git(path);
    c.args(["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    let common = PathBuf::from(run(c)?);
    let git_common = |args: &[&OsStr]| {
        let mut c = crate::safegit::git_dir(&common);
        c.args(args);
        run(c)
    };
    let mut args = vec![OsStr::new("worktree"), OsStr::new("remove")];
    if force {
        args.push(OsStr::new("--force"));
    }
    args.push(path.as_os_str());
    git_common(&args)?;
    if !branch.is_empty() {
        // Sus commits están en otras ramas: borrarla no pierde nada.
        if let Err(e) = git_common(&[OsStr::new("branch"), OsStr::new("-D"), OsStr::new(branch)]) {
            tracing::warn!("no se pudo borrar la rama {branch}: {e}");
        }
    }
    Ok(())
}

/// Estado de un directorio de `<datos>/worktrees` (ver [`inspect`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inspection {
    /// Es la raíz de un worktree de git. Si no, el resto va a cero.
    pub is_worktree: bool,
    /// Rama actual (`None` con el `HEAD` suelto).
    pub branch: Option<String>,
    pub dirty: u32,
    pub unpushed: u32,
    pub size_bytes: u64,
    /// Última modificación del índice de git del worktree (o del directorio).
    pub modified_ms: Option<i64>,
}

/// Mira un worktree sin tocarlo: rama, cambios, commits sin empujar, tamaño y fecha.
pub fn inspect(path: &Path) -> Inspection {
    let size_bytes = dir_size(path);
    let mtime = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
    };
    let canonical = path.canonicalize().ok();
    let is_worktree = canonical
        .as_deref()
        .is_some_and(|p| toplevel(p).ok().as_deref() == Some(p));
    if !is_worktree {
        return Inspection {
            size_bytes,
            modified_ms: mtime(path),
            ..Inspection::default()
        };
    }
    let branch = Some(current_branch(path)).filter(|b| !b.is_empty());
    let index = {
        let mut c = git(path);
        c.args(["rev-parse", "--path-format=absolute", "--git-path", "index"]);
        run(c).ok().map(PathBuf::from)
    };
    Inspection {
        is_worktree,
        dirty: dirty_count(path).unwrap_or(0),
        unpushed: unpushed_count(path, branch.as_deref().unwrap_or_default()).unwrap_or(0),
        branch,
        size_bytes,
        modified_ms: index.as_deref().and_then(mtime).or_else(|| mtime(path)),
    }
}

/// Tamaño aparente de un directorio (sin seguir enlaces simbólicos).
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

/// Qué ha pasado al archivar y borrar un worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archived {
    /// Parche con los cambios sin confirmar, si los había.
    pub patch: Option<PathBuf>,
    /// La rama tenía commits que no están en otro sitio: se conserva.
    pub branch_kept: bool,
    pub branch: Option<String>,
}

/// Borra el worktree `path` sin perder nada: los cambios sin confirmar (y los ficheros
/// nuevos no ignorados) van antes a `<archive_dir>/<nombre>-<ms>.patch` (aplicable con
/// `git apply --index`), y la rama solo se borra si sus commits están en otra rama, remota
/// o etiqueta. Si no se puede escribir el parche, no se borra nada.
pub fn archive_and_remove(
    path: &Path,
    archive_dir: &Path,
    now_ms: i64,
) -> Result<Archived, String> {
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let path = path.as_path();
    if toplevel(path).ok().as_deref() != Some(path) {
        return Err(format!("{} no es un worktree de git", path.display()));
    }
    let branch = current_branch(path);
    let mut patch = None;
    if dirty_count(path)? > 0 {
        // Al índice del worktree (que se va a borrar) para que el parche lleve los nuevos.
        let mut c = git(path);
        c.args(["add", "-A"]);
        run(c)?;
        let out = git(path)
            .args(["diff", "--cached", "--binary", "HEAD"])
            .output()
            .map_err(|e| format!("git diff: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "git diff falló: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        std::fs::create_dir_all(archive_dir)
            .map_err(|e| format!("creando {}: {e}", archive_dir.display()))?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "worktree".into());
        let file = archive_dir.join(format!("{name}-{now_ms}.patch"));
        std::fs::write(&file, &out.stdout)
            .map_err(|e| format!("escribiendo {}: {e}", file.display()))?;
        patch = Some(file);
    }
    let branch_kept = !branch.is_empty() && unpushed_count(path, &branch)? > 0;
    let delete = if branch_kept { "" } else { branch.as_str() };
    remove_worktree(path, delete, true)?;
    Ok(Archived {
        patch,
        branch_kept,
        branch: Some(branch).filter(|b| !b.is_empty()),
    })
}

/// Temporales privados de un turno. El llamante retiene el guardián hasta que sale el motor.
pub(crate) fn turn_temp(worktree: &Path) -> Result<tempfile::TempDir, String> {
    use std::io::Write;
    const PREFIX: &str = ".omabot-tmp-";
    const PATTERN: &str = "/.omabot-tmp-*/";
    static EXCLUDE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    let result = || -> Result<_, String> {
        let root = worktree.canonicalize().map_err(|e| e.to_string())?;
        let mut c = git(&root);
        c.args([
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ]);
        let exclude = PathBuf::from(run(c)?);
        if !exclude.is_absolute() {
            return Err("Git no devolvió una ruta absoluta para info/exclude".into());
        }
        let info = exclude.parent().ok_or("falta la carpeta de info/exclude")?;
        let lock = EXCLUDE
            .lock()
            .map_err(|_| "no se pudo bloquear info/exclude")?;
        std::fs::create_dir_all(info).map_err(|e| e.to_string())?;
        if std::fs::symlink_metadata(info).is_ok_and(|m| m.is_symlink())
            || std::fs::symlink_metadata(&exclude).is_ok_and(|m| !m.is_file())
        {
            return Err("info/exclude no es un fichero local ordinario".into());
        }
        let existing = match std::fs::read(&exclude) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        if !existing
            .split(|b| *b == b'\n')
            .any(|line| line == PATTERN.as_bytes())
        {
            let rule = format!("\n{PATTERN}\n");
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(exclude)
                .and_then(|mut file| file.write_all(rule.as_bytes()))
                .map_err(|e| e.to_string())?;
        }
        drop(lock);

        let temp = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(&root)
            .map_err(|e| e.to_string())?;
        let mut c = git(&root);
        c.args(["check-ignore", "--quiet", "--"]).arg(temp.path());
        run(c)?;
        Ok(temp)
    };
    result().map_err(|e| format!("no se pudo preparar TMPDIR en el worktree de la tarea: {e}"))
}

/// Aviso si `dir` está en el worktree principal de un repositorio con un omabotd de
/// desarrollo en marcha: un bot trabajando ahí puede romper el daemon que lo ejecuta.
///
/// Se considera «daemon de desarrollo» el que apunta `scripts/dev.sh` en
/// `data/dev/run/omabotd.pid` o cualquier `omabotd` cuyo ejecutable esté dentro del repo.
pub(crate) async fn main_checkout_warning(
    dir: &Path,
    deadline: Deadline,
) -> Option<Option<String>> {
    let out = checkout_query(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
        deadline,
    )
    .await?;
    if !out.status.success() {
        // Git usa 128 también para otros fallos, p. ej. al leer la configuración.
        return (out.status.code() == Some(128)
            && out.stdout.is_empty()
            && out
                .stderr
                .starts_with(b"fatal: not a git repository (or any "))
        .then_some(None);
    }
    let mut lines = out.stdout.split(|b| *b == b'\n');
    let (top, git_dir, common) = (lines.next()?, lines.next()?, lines.next()?);
    if git_dir != common {
        return Some(None); // Es un worktree secundario: bien.
    }
    let top = PathBuf::from(OsStr::from_bytes(top));
    timeout_at(
        deadline,
        tokio::task::spawn_blocking(move || {
            dev_daemon_pid(&top).map(|pid| {
        format!(
            "{} es el worktree principal de un repositorio con un omabotd de desarrollo en marcha \
         (pid {pid}). Un bot no debería trabajar ahí: dale un worktree propio con task_start.",
            top.display()
        )
    })
        }),
    )
    .await
    .ok()?
    .ok()
}

fn dev_daemon_pid(top: &Path) -> Option<u32> {
    let pidfile = top.join("data/dev/run/omabotd.pid");
    if pidfile.is_file()
        && let Some(pid) = std::fs::read_to_string(pidfile)
            .ok()
            .and_then(|p| p.trim().parse::<u32>().ok())
        && Path::new(&format!("/proc/{pid}")).exists()
    {
        return Some(pid);
    }
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if let Ok(exe) = std::fs::read_link(entry.path().join("exe"))
            && exe.starts_with(top)
            && exe
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("omabotd"))
        {
            return Some(pid);
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Repositorio temporal con un commit, `target/` ignorado y una caché dentro.
    pub(crate) struct Repo {
        dir: tempfile::TempDir,
    }

    impl Repo {
        fn new_in(parent: &Path) -> Self {
            let dir = tempfile::tempdir_in(parent).unwrap();
            let r = Self { dir };
            r.git(&["init", "-q", "-b", "main"]);
            std::fs::write(r.path().join(".gitignore"), "target/\nnode_modules/\n").unwrap();
            std::fs::create_dir_all(r.path().join("app")).unwrap();
            std::fs::write(r.path().join("app/main.rs"), "fn main() {}\n").unwrap();
            std::fs::create_dir_all(r.path().join("target/debug")).unwrap();
            std::fs::write(
                r.path().join("target/debug/cache.bin"),
                vec![7u8; 64 * 1024],
            )
            .unwrap();
            std::fs::create_dir_all(r.path().join("app/node_modules/x")).unwrap();
            std::fs::write(r.path().join("app/node_modules/x/index.js"), "1").unwrap();
            r.git(&["add", "."]);
            r.git(&["commit", "-q", "-m", "inicio"]);
            r
        }

        pub(crate) fn new() -> Self {
            Self::new_in(&std::env::temp_dir())
        }

        pub(crate) fn path(&self) -> &Path {
            self.dir.path()
        }

        fn git(&self, args: &[&str]) -> String {
            git_in(self.path(), args)
        }
    }

    pub(crate) fn git_in(dir: &Path, args: &[&str]) -> String {
        let mut c = git(dir);
        c.args([
            "-c",
            "user.name=omaBOT",
            "-c",
            "user.email=omabot@example.invalid",
        ])
        .args(args);
        run(c).unwrap()
    }

    #[test]
    fn validates_requested_base_against_origin_refs() {
        let repo = Repo::new();
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "-q", "--bare"]);
        git_in(
            repo.path(),
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        git_in(repo.path(), &["push", "-q", "origin", "main"]);
        git_in(repo.path(), &["fetch", "-q", "origin", "main"]);

        assert_eq!(validate_origin_base(repo.path(), Some("main")), Ok(()));
        assert_eq!(
            validate_origin_base(repo.path(), Some("origin/main")),
            Ok(())
        );
        assert_eq!(
            validate_origin_base(repo.path(), Some("feature/missing")),
            Err(
                "la base solicitada no existe en origin; usa origin/main o publica antes esa rama"
                    .into()
            )
        );
        assert_eq!(
            validate_origin_base(repo.path(), Some("feature/bad\n\u{1b}[31m")),
            Err("el nombre de la base solicitada no es válido".into())
        );
    }

    /// `repo` con un remoto `origin` desnudo al que se ha empujado `main`.
    fn with_origin(repo: &Repo) -> tempfile::TempDir {
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "-q", "--bare"]);
        repo.git(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
        repo.git(&["push", "-q", "origin", "main"]);
        remote
    }

    fn empty_commits(repo: &Repo, n: usize) {
        for i in 0..n {
            repo.git(&["commit", "-q", "--allow-empty", "-m", &format!("paso {i}")]);
        }
    }

    #[test]
    fn base_far_behind_origin_main_is_rejected() {
        // Caso de #1320: la tarea nació en 768d75c, 2373 commits por detrás de origin/main,
        // sin aviso. Aquí, a escala: la base antigua queda 4 commits atrás con un máximo de 3.
        let repo = Repo::new();
        let _remote = with_origin(&repo);
        let old = repo.git(&["rev-parse", "HEAD"]);
        empty_commits(&repo, 3);
        repo.git(&["push", "-q", "origin", "main"]);
        // En el límite todavía vale.
        assert_eq!(check_base_freshness(repo.path(), "x", &old, 3), Ok(()));
        empty_commits(&repo, 1);
        repo.git(&["push", "-q", "origin", "main"]);
        let e = check_base_freshness(repo.path(), &old[..7], &old, 3).unwrap_err();
        assert_eq!(
            e,
            format!(
                "la base «{}» ({}) se separa de origin/main 4 commits atrás (máximo 3): no se \
                 crea el worktree desde una base tan antigua. Usa origin/main como base o \
                 actualiza la copia principal",
                &old[..7],
                &old[..12]
            )
        );
        // El propio origin/main y una base por delante (commits locales) valen.
        let head = repo.git(&["rev-parse", "HEAD"]);
        assert_eq!(check_base_freshness(repo.path(), "main", &head, 3), Ok(()));
        empty_commits(&repo, 2);
        let ahead = repo.git(&["rev-parse", "HEAD"]);
        assert_eq!(check_base_freshness(repo.path(), "HEAD", &ahead, 0), Ok(()));
        // Una rama que sale de un origin/main reciente, aunque no sea ancestro, también.
        repo.git(&["checkout", "-q", "-b", "feature", &head]);
        empty_commits(&repo, 1);
        let feature = repo.git(&["rev-parse", "HEAD"]);
        assert_eq!(
            check_base_freshness(repo.path(), "feature", &feature, 0),
            Ok(())
        );
        // Pedido como SHA explícito, ni siquiera pasa la validación de task_start.
        assert!(validate_origin_base(repo.path(), Some(&old[..7])).is_err());
    }

    #[test]
    fn base_without_history_in_origin_main_creates_no_worktree() {
        let repo = Repo::new();
        let _remote = with_origin(&repo);
        repo.git(&["checkout", "-q", "--orphan", "ajena"]);
        repo.git(&["commit", "-q", "-m", "otra historia"]);
        let alien = repo.git(&["rev-parse", "HEAD"]);
        repo.git(&["checkout", "-q", "main"]);
        let root = tempfile::tempdir().unwrap();
        let task = TaskId::now_v7();
        let e = create(root.path(), repo.path(), task, "Ajena", Some(&alien)).unwrap_err();
        assert_eq!(
            e,
            format!(
                "la base «{alien}» ({}) no comparte historia con origin/main: no se crea el \
                 worktree. Usa origin/main como base",
                &alien[..12]
            )
        );
        assert!(!root.path().join(task.to_string()).exists());
        assert!(
            repo.git(&["branch", "--list", &branch_name(task, "Ajena")])
                .is_empty()
        );
        // Con la base al día, la misma tarea se crea sin problema.
        let wt = create(root.path(), repo.path(), task, "Ajena", Some("origin/main")).unwrap();
        assert_eq!(wt.base_sha, repo.git(&["rev-parse", "origin/main"]));
    }

    #[test]
    fn base_freshness_is_not_checked_without_origin_main() {
        let repo = Repo::new();
        let old = repo.git(&["rev-parse", "HEAD"]);
        empty_commits(&repo, 2);
        assert_eq!(check_base_freshness(repo.path(), "x", &old, 0), Ok(()));
    }

    #[test]
    fn base_is_rejected_when_origin_has_no_main_tracking_ref() {
        // `origin` configurado pero sin `origin/main` (copia sin actualizar): no se acepta a
        // ciegas ni se crea rama ni worktree.
        let repo = Repo::new();
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "-q", "--bare"]);
        repo.git(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
        let head = repo.git(&["rev-parse", "HEAD"]);
        let expected = "origin está configurado pero no se puede leer origin/main (no existe \
                        o no apunta a un commit): no se crea el worktree sin comprobar la base. \
                        Actualiza la copia principal con `git fetch origin main`";
        let assert_rejected = |title: &str| {
            let e = check_base_freshness(repo.path(), "HEAD", &head, 10).unwrap_err();
            assert_eq!(e, expected);
            let root = tempfile::tempdir().unwrap();
            let task = TaskId::now_v7();
            assert_eq!(
                create(root.path(), repo.path(), task, title, None).unwrap_err(),
                expected
            );
            assert!(!root.path().join(task.to_string()).exists());
            assert!(
                repo.git(&["branch", "--list", &branch_name(task, title)])
                    .is_empty()
            );
        };
        assert_rejected("Sin ref");
        // Referencia rota: apunta a un objeto que no existe. Tampoco se da por buena.
        let refs = repo.path().join(".git/refs/remotes/origin");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(refs.join("main"), format!("{}\n", "deadbeef".repeat(5))).unwrap();
        assert_rejected("Ref rota");
    }

    #[test]
    fn accepts_requested_base_when_origin_is_not_configured() {
        let repo = Repo::new();
        assert_eq!(
            validate_origin_base(repo.path(), Some("feature/local")),
            Ok(())
        );
    }

    fn reflink_supported(dir: &Path) -> bool {
        let probe = tempfile::tempdir_in(dir).unwrap();
        std::fs::write(probe.path().join("a"), "x").unwrap();
        Command::new("cp")
            .args(["--reflink=always"])
            .arg(probe.path().join("a"))
            .arg(probe.path().join("b"))
            .output()
            .is_ok_and(|o| o.status.success())
    }

    #[test]
    fn turn_temp_is_ignored_and_cleaned_without_removing_the_worktree() {
        let repo = Repo::new();
        let parent = tempfile::tempdir().unwrap();
        let task = TaskId::now_v7();
        let wt = create(parent.path(), repo.path(), task, "Prueba", None).unwrap();
        let first = turn_temp(&wt.path).unwrap();
        let second = turn_temp(&wt.path).unwrap();
        let path = first.path().to_owned();
        assert_ne!(path, second.path());
        assert_eq!(path.parent(), Some(wt.path.as_path()));
        std::fs::write(path.join("medicion"), "ficticia").unwrap();
        assert!(git_in(&wt.path, &["status", "--porcelain"]).is_empty());
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".git/info/exclude"))
                .unwrap()
                .lines()
                .filter(|line| *line == "/.omabot-tmp-*/")
                .count(),
            1
        );
        drop(first);
        assert!(!path.exists());
        assert!(second.path().is_dir());
        drop(second);
        assert!(wt.path.is_dir());
        assert!(git_in(&wt.path, &["status", "--porcelain"]).is_empty());
    }

    #[test]
    fn branch_names_and_slugs() {
        let id = TaskId::nil();
        assert_eq!(
            branch_name(id, "Añadir soporte para Telegram (v2)!"),
            format!("bot/{id}-anadir-soporte-para-telegram-v2")
        );
        assert_eq!(branch_name(id, "¿?"), format!("bot/{id}"));
        assert!(slug(&"palabra ".repeat(20)).len() <= MAX_SLUG);
        assert!(!slug(&"palabra ".repeat(20)).ends_with('-'));
    }

    #[test]
    fn create_reuse_and_cleanup_clean_worktree() {
        let repo = Repo::new();
        let root = tempfile::tempdir().unwrap();
        let task = TaskId::now_v7();
        let head = repo.git(&["rev-parse", "HEAD"]);
        let wt = create(root.path(), &repo.path().join("app"), task, "Probar", None).unwrap();
        assert_eq!(wt.path, root.path().join(task.to_string()));
        assert_eq!(wt.branch, format!("bot/{task}-probar"));
        assert_eq!(wt.base_sha, head);
        assert_eq!(wt.base_branch.as_deref(), Some("main"));
        assert_eq!(
            base_branch_of(&wt.path, &wt.branch).as_deref(),
            Some("main")
        );
        assert!(!wt.reused);
        assert!(wt.path.join("app/main.rs").exists());
        assert_eq!(git_in(&wt.path, &["branch", "--show-current"]), wt.branch);
        // Se encontraron las dos cachés ignoradas (copiadas o no, según el sistema de ficheros).
        let dirs: Vec<_> = wt.caches.iter().map(|c| c.dir.as_str()).collect();
        assert_eq!(dirs, ["app/node_modules", "target"]);

        // Segunda llamada: el mismo worktree, sin tocarlo.
        let again = create(root.path(), repo.path(), task, "Probar", None).unwrap();
        assert!(again.reused);
        assert_eq!(again.base_branch.as_deref(), Some("main"));
        assert_eq!(again.path, wt.path);

        // Limpio y sin commits propios: se borra el worktree y la rama.
        assert_eq!(
            cleanup(&wt.path, Some(&wt.branch)).unwrap(),
            Cleanup::Removed
        );
        assert!(!wt.path.exists());
        assert!(repo.git(&["branch", "--list", &wt.branch]).is_empty());
        assert_eq!(
            cleanup(&wt.path, Some(&wt.branch)).unwrap(),
            Cleanup::Missing
        );
    }

    #[test]
    fn detached_sha_registers_remote_default_only_when_it_contains_the_sha() {
        let repo = Repo::new();
        repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        repo.git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        let sha = repo.git(&["rev-parse", "HEAD"]);
        let root = tempfile::tempdir().unwrap();
        let wt = create(
            root.path(),
            repo.path(),
            TaskId::now_v7(),
            "SHA",
            Some(&sha),
        )
        .unwrap();
        assert_eq!(wt.base_branch.as_deref(), Some("main"));

        repo.git(&["checkout", "-q", "--orphan", "fuera"]);
        repo.git(&["rm", "-q", "-rf", "."]);
        std::fs::write(repo.path().join("fuera.txt"), "fuera").unwrap();
        repo.git(&["add", "."]);
        repo.git(&["commit", "-q", "-m", "fuera"]);
        let outside = repo.git(&["rev-parse", "HEAD"]);
        let wt = create(
            root.path(),
            repo.path(),
            TaskId::now_v7(),
            "Fuera",
            Some(&outside),
        )
        .unwrap();
        assert_eq!(wt.base_branch, None);
    }

    #[test]
    fn fallback_without_reflink_copies_node_modules_with_fixed_reserve() {
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: |_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };
        let (caches, _, dest) = clone_with(env);
        assert!(caches[0].skipped.is_none());
        assert!(!caches[0].reflinked);
        assert!(dest.path().join("app/node_modules/x/index.js").exists());
        assert!(caches[1].skipped.is_some());
        assert!(!dest.path().join("target").exists());
    }

    #[test]
    fn caches_are_reflinked_when_the_filesystem_allows_it() {
        // `target/` de cargo está en el disco del proyecto (btrfs en Omarchy).
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&parent).unwrap();
        if !reflink_supported(&parent) {
            eprintln!("{} no admite reflink: prueba omitida", parent.display());
            return;
        }
        let repo = Repo::new_in(&parent);
        let root = tempfile::tempdir_in(&parent).unwrap();
        let wt = create(root.path(), repo.path(), TaskId::now_v7(), "x", None).unwrap();
        assert!(wt.caches.iter().all(|c| c.reflinked), "{:?}", wt.caches);
        assert_eq!(
            std::fs::read(wt.path.join("target/debug/cache.bin")).unwrap(),
            vec![7u8; 64 * 1024]
        );
        assert!(wt.path.join("app/node_modules/x/index.js").exists());
        // Las cachés son ignoradas: no impiden limpiar.
        assert_eq!(
            cleanup(&wt.path, Some(&wt.branch)).unwrap(),
            Cleanup::Removed
        );
    }

    /// Líneas del log que deja `f` en este hilo.
    fn logged<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        use std::io::{Read, Seek};
        let mut file = tempfile::tempfile().unwrap();
        let writer = file.try_clone().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.try_clone().unwrap())
            .finish();
        let value = tracing::subscriber::with_default(subscriber, f);
        let mut text = String::new();
        file.rewind().unwrap();
        file.read_to_string(&mut text).unwrap();
        (value, text.lines().map(str::to_owned).collect())
    }

    #[test]
    fn node_modules_is_copied_from_another_disk_with_one_log_line_per_dir() {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&parent).unwrap();
        let shm = Path::new("/dev/shm");
        if !shm
            .metadata()
            .is_ok_and(|m| m.dev() != parent.metadata().unwrap().dev())
        {
            eprintln!("/dev/shm no es otro disco: prueba omitida");
            return;
        }
        let repo = Repo::new_in(shm);
        for n in 0..20 {
            let file = format!("app/node_modules/x/{n}.js");
            std::fs::write(repo.path().join(file), "1").unwrap();
        }
        let root = tempfile::tempdir_in(&parent).unwrap();
        let (wt, log) =
            logged(|| create(root.path(), repo.path(), TaskId::now_v7(), "x", None).unwrap());
        assert!(
            wt.path.join("app/node_modules/x/19.js").exists(),
            "{:?}",
            wt.caches
        );
        assert!(!wt.path.join("target").exists());
        assert_eq!(log.len(), 2, "{log:#?}");
        assert!(log[0].contains("copiada sin reflink"), "{log:#?}");
        assert!(log[1].contains("otro disco"), "{log:#?}");
    }

    #[test]
    fn node_modules_is_copied_on_same_tmpfs_without_reflink() {
        let shm = Path::new("/dev/shm");
        if !shm.is_dir() {
            eprintln!("/dev/shm no está disponible: prueba omitida");
            return;
        }
        let repo = Repo::new_in(shm);
        std::fs::write(repo.path().join("app/node_modules/x/index.js"), "synthetic").unwrap();
        std::fs::write(repo.path().join("target/build-artifact"), "synthetic").unwrap();
        let root = tempfile::tempdir_in(shm).unwrap();
        std::fs::create_dir(root.path().join("app")).unwrap();
        let source = repo.path().join("app/node_modules");
        let support = clone_support(&source, root.path());
        if support == CloneSupport::Reflink {
            eprintln!("/dev/shm admite reflink: prueba omitida");
            return;
        }
        assert_eq!(
            support,
            CloneSupport::Unsupported,
            "/dev/shm en el mismo sistema de archivos no debe clasificarse como otro disco"
        );
        let env = CopyEnv {
            support: clone_support,
            free: |_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };
        let (caches, log) = logged(|| clone_caches(repo.path(), root.path(), CACHE_DIRS, &env));
        assert!(
            root.path().join("app/node_modules/x/index.js").exists(),
            "{caches:?}"
        );
        assert!(!root.path().join("target").exists());
        assert_eq!(log.len(), 2, "{log:#?}");
        assert!(log[0].contains("copiada sin reflink"), "{log:#?}");
        assert!(log[1].contains("no admite reflink"), "{log:#?}");
    }

    #[test]
    fn root_level_node_modules_is_copied_without_reflink() {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.path().join("node_modules/pkg")).unwrap();
        std::fs::write(repo.path().join("node_modules/pkg/index.js"), "synthetic").unwrap();
        let dest = tempfile::tempdir().unwrap();
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: |_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };
        let (caches, _) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
        let node_modules = caches
            .iter()
            .find(|cache| cache.dir == "node_modules")
            .unwrap();
        assert!(node_modules.skipped.is_none(), "{caches:#?}");
        assert!(dest.path().join("node_modules/pkg/index.js").exists());
        assert!(!dest.path().join("target").exists());
    }

    #[test]
    fn anchored_root_rejects_a_symlink_as_the_checkout_root() {
        let parent = tempfile::tempdir().unwrap();
        let real = tempfile::tempdir_in(parent.path()).unwrap();
        let linked = parent.path().join("linked-root");
        std::os::unix::fs::symlink(real.path(), &linked).unwrap();
        assert!(AnchoredRoot::open(&linked).is_err());
    }

    #[test]
    fn root_level_cache_parent_is_the_anchored_worktree_root() {
        let worktree = tempfile::tempdir().unwrap();
        let root = AnchoredRoot::open(worktree.path()).unwrap();
        let parent = safe_cache_parent(&root, Path::new("target")).unwrap();
        assert_eq!(fd_identity(&parent).unwrap(), root.identity);
    }

    #[test]
    fn duplicate_cache_descriptors_are_not_inherited_by_other_children() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::anchored::open_dir_following(dir.path()).unwrap();
        let duplicated = duplicate_cloexec_fd(&root).unwrap();
        assert!(
            rustix::io::fcntl_getfd(&duplicated)
                .unwrap()
                .contains(rustix::io::FdFlags::CLOEXEC)
        );
        let child = Command::new("sh")
            .arg("-c")
            .arg(format!("test ! -e /dev/fd/{}", duplicated.as_raw_fd()))
            .status()
            .unwrap();
        assert!(child.success());
    }

    #[test]
    fn symlink_in_destination_does_not_copy_outside_worktree() {
        let repo = Repo::new();
        let dest = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(outside.path(), dest.path().join("app")).unwrap();
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: |_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };
        let (caches, _) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
        assert!(
            caches[0]
                .skipped
                .as_deref()
                .is_some_and(|why| why.contains("enlace"))
        );
        assert_eq!(
            std::fs::read_to_string(outside.path().join("keep.txt")).unwrap(),
            "outside"
        );
        assert!(!outside.path().join("node_modules").exists());
    }

    #[test]
    fn parent_moved_outside_after_measurement_is_rejected() {
        static SWAP: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);
        fn swap_parent(_: &Path) -> Option<u64> {
            if let Some((parent, outside)) = SWAP.lock().unwrap().take() {
                let moved = outside.join("app-moved");
                std::fs::rename(&parent, moved).unwrap();
                std::os::unix::fs::symlink(outside, parent).unwrap();
            }
            Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES)
        }

        let repo = Repo::new();
        let dest = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(dest.path().join("app")).unwrap();
        std::fs::write(dest.path().join("app/witness"), "keep").unwrap();
        *SWAP.lock().unwrap() = Some((dest.path().join("app"), outside.path().to_path_buf()));
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: swap_parent,
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };

        let (caches, _) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
        assert!(!outside.path().join("app-moved/node_modules").exists());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("app-moved/witness")).unwrap(),
            "keep"
        );
        assert!(caches[0].skipped.is_some(), "{caches:#?}");
    }

    #[test]
    fn worktree_root_redirect_does_not_copy_outside_the_checkout() {
        static SWAP: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);
        fn redirect_root(_: &Path) -> Option<u64> {
            if let Some((root, outside)) = SWAP.lock().unwrap().take() {
                std::fs::rename(&root, outside.join("moved-worktree")).unwrap();
                std::os::unix::fs::symlink(outside, root).unwrap();
            }
            Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES)
        }

        let repo = Repo::new();
        let dest = tempfile::tempdir().unwrap();
        std::fs::create_dir(dest.path().join("app")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("witness"), "keep").unwrap();
        let moved_root = outside.path().join("moved-worktree");
        *SWAP.lock().unwrap() = Some((dest.path().to_path_buf(), outside.path().to_path_buf()));
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: redirect_root,
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };

        let (caches, _) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
        assert!(caches[0].skipped.is_some(), "{caches:#?}");
        assert!(!moved_root.join("app/node_modules").exists());
        assert!(!outside.path().join("app/node_modules").exists());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("witness")).unwrap(),
            "keep"
        );

        std::fs::remove_file(dest.path()).unwrap();
        std::fs::rename(&moved_root, dest.path()).unwrap();
    }

    #[test]
    fn source_swap_after_measurement_is_rejected_without_copying_external_data() {
        static SWAP: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);
        fn swap_source(_: &Path) -> Option<u64> {
            if let Some((source, outside)) = SWAP.lock().unwrap().take() {
                let moved = source.with_file_name("node_modules-anchored");
                std::fs::rename(&source, moved).unwrap();
                std::os::unix::fs::symlink(outside, source).unwrap();
            }
            Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES)
        }

        let repo = Repo::new();
        let dest = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(dest.path().join("app")).unwrap();
        std::fs::write(outside.path().join("outside.js"), "outside").unwrap();
        *SWAP.lock().unwrap() = Some((
            repo.path().join("app/node_modules"),
            outside.path().to_path_buf(),
        ));
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: swap_source,
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };

        let (caches, _) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
        assert!(!dest.path().join("app/node_modules").exists());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("outside.js")).unwrap(),
            "outside"
        );
        assert!(caches[0].skipped.is_some(), "{caches:#?}");
    }

    #[test]
    fn staging_cleanup_preserves_replacement_after_failure_or_publish() {
        for publish in [false, true] {
            let parent_dir = tempfile::tempdir().unwrap();
            let parent = crate::anchored::open_dir_following(parent_dir.path()).unwrap();
            let staging = CacheStaging::create(&parent).unwrap();
            if publish {
                rustix::fs::mkdirat(
                    &staging.fd,
                    "node_modules",
                    rustix::fs::Mode::from_raw_mode(0o700),
                )
                .unwrap();
                rustix::fs::renameat_with(
                    &staging.fd,
                    "node_modules",
                    &parent,
                    "node_modules",
                    rustix::fs::RenameFlags::NOREPLACE,
                )
                .unwrap();
            } else {
                std::fs::write(descriptor_path(&staging.fd).join("partial"), "partial").unwrap();
            }
            let replaced = staging.name.clone();
            let saved = replaced.to_string_lossy().to_string() + "-owned";
            rustix::fs::renameat_with(
                &parent,
                &replaced,
                &parent,
                saved.as_str(),
                rustix::fs::RenameFlags::NOREPLACE,
            )
            .unwrap();
            rustix::fs::mkdirat(&parent, &replaced, rustix::fs::Mode::from_raw_mode(0o700))
                .unwrap();
            std::fs::write(
                descriptor_path(&parent).join(&replaced).join("witness"),
                "keep",
            )
            .unwrap();

            drop(staging);

            assert_eq!(
                std::fs::read_to_string(descriptor_path(&parent).join(&replaced).join("witness"))
                    .unwrap(),
                "keep"
            );
        }
    }

    #[test]
    fn staged_replacement_during_final_root_check_is_never_published() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let parent_dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let parent = crate::anchored::open_dir_following(parent_dir.path()).unwrap();
        let source = crate::anchored::open_dir_following(source_dir.path()).unwrap();
        std::fs::write(outside.path().join("witness"), "keep").unwrap();
        std::fs::write(source_dir.path().join("file"), "synthetic").unwrap();
        let outside_path = outside.path().to_path_buf();
        let checks = AtomicUsize::new(0);
        let ensure_current = || {
            if checks.fetch_add(1, Ordering::SeqCst) == 2 {
                let staging_name = std::fs::read_dir(descriptor_path(&parent))
                    .unwrap()
                    .find_map(|entry| {
                        let name = entry.unwrap().file_name();
                        let is_staging = name.to_string_lossy().starts_with(".omabot-cache-");
                        is_staging.then_some(name)
                    })
                    .unwrap();
                let staging = crate::anchored::open_below(
                    &parent,
                    Path::new(&staging_name),
                    crate::anchored::DIR,
                    rustix::fs::Mode::empty(),
                )
                .unwrap();
                rustix::fs::renameat_with(
                    &staging,
                    "node_modules",
                    &staging,
                    "owned-original",
                    rustix::fs::RenameFlags::NOREPLACE,
                )
                .unwrap();
                rustix::fs::symlinkat(&outside_path, &staging, "node_modules").unwrap();
            }
            Ok(())
        };
        let result = copy_dir(
            &["-a"],
            &source,
            &parent,
            OsStr::new("node_modules"),
            ensure_current,
            |_, _, _| Ok(()),
        );
        assert!(result.is_err());
        assert!(!parent_dir.path().join("node_modules").exists());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("witness")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn replacing_staged_directory_during_validation_preserves_unowned_data() {
        for replace_with_link in [false, true] {
            let parent_dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let source_dir = tempfile::tempdir().unwrap();
            let parent = crate::anchored::open_dir_following(parent_dir.path()).unwrap();
            let source = crate::anchored::open_dir_following(source_dir.path()).unwrap();
            std::fs::write(outside.path().join("witness"), "keep").unwrap();
            std::fs::write(source_dir.path().join("file"), "synthetic").unwrap();
            let outside_path = outside.path().to_path_buf();
            let result = copy_dir(
                &["-a"],
                &source,
                &parent,
                OsStr::new("node_modules"),
                || Ok(()),
                move |_, staging, name| {
                    rustix::fs::renameat_with(
                        staging,
                        name,
                        staging,
                        "owned-original",
                        rustix::fs::RenameFlags::NOREPLACE,
                    )
                    .map_err(|e| e.to_string())?;
                    if replace_with_link {
                        rustix::fs::symlinkat(&outside_path, staging, name)
                            .map_err(|e| e.to_string())?;
                    } else {
                        rustix::fs::mkdirat(staging, name, rustix::fs::Mode::from_raw_mode(0o700))
                            .map_err(|e| e.to_string())?;
                        std::fs::write(descriptor_path(staging).join(name).join("witness"), "keep")
                            .map_err(|e| e.to_string())?;
                    }
                    Err("rechazo simulado por reserva".into())
                },
            );
            let reason = result.unwrap_err();
            assert!(reason.contains("rechazo simulado por reserva"), "{reason}");
            assert!(
                reason.contains("temporal puede haberse conservado"),
                "{reason}"
            );
            assert!(!parent_dir.path().join("node_modules").exists());
            assert_eq!(
                std::fs::read_to_string(outside.path().join("witness")).unwrap(),
                "keep"
            );
            if !replace_with_link {
                let staging = std::fs::read_dir(parent_dir.path())
                    .unwrap()
                    .find_map(|entry| {
                        let entry = entry.unwrap();
                        (entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".omabot-cache-cleanup-"))
                        .then_some(entry.path())
                    })
                    .expect("el staging dudoso se conserva");
                assert_eq!(
                    std::fs::read_to_string(staging.join("node_modules/witness")).unwrap(),
                    "keep"
                );
            }
        }
    }

    #[test]
    fn plain_copy_accepts_exact_reserve_and_rejects_one_byte_less() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static CHECKS: AtomicUsize = AtomicUsize::new(0);
        static ONE_BYTE_SHORT: AtomicUsize = AtomicUsize::new(0);
        fn shrinking_free(_: &Path) -> Option<u64> {
            if CHECKS.fetch_add(1, Ordering::SeqCst) == 0 {
                Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES)
            } else if ONE_BYTE_SHORT.load(Ordering::SeqCst) == 1 {
                Some(RESERVE_BYTES - 1)
            } else {
                Some(RESERVE_BYTES)
            }
        }

        for one_byte_short in [false, true] {
            CHECKS.store(0, Ordering::SeqCst);
            ONE_BYTE_SHORT.store(usize::from(one_byte_short), Ordering::SeqCst);
            let repo = Repo::new();
            let dest = tempfile::tempdir().unwrap();
            std::fs::create_dir(dest.path().join("app")).unwrap();
            let env = CopyEnv {
                support: |_, _| CloneSupport::Unsupported,
                free: shrinking_free,
                max_bytes: MAX_PLAIN_COPY_BYTES,
            };
            let (caches, _) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
            if one_byte_short {
                assert!(
                    caches[0]
                        .skipped
                        .as_deref()
                        .is_some_and(|why| why.contains("dejaría poco espacio"))
                );
                assert!(!dest.path().join("app/node_modules").exists());
                assert!(
                    std::fs::read_dir(dest.path().join("app"))
                        .unwrap()
                        .all(|entry| !entry
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".omabot-cache")),
                    "la copia rechazada por espacio debe liberar su temporal"
                );
            } else {
                assert!(caches[0].skipped.is_none(), "{caches:#?}");
                assert!(dest.path().join("app/node_modules/x/index.js").exists());
            }
        }
    }

    #[test]
    fn concurrent_plain_copies_serialize_the_reservation_check() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
        static MAX_ACTIVE: AtomicUsize = AtomicUsize::new(0);
        static CHECKS: AtomicUsize = AtomicUsize::new(0);
        fn measured_free(_: &Path) -> Option<u64> {
            let active = ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
            MAX_ACTIVE.fetch_max(active, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(25));
            ACTIVE.fetch_sub(1, Ordering::SeqCst);
            match CHECKS.fetch_add(1, Ordering::SeqCst) {
                0 | 1 => Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
                _ => Some(RESERVE_BYTES),
            }
        }

        let repo = Repo::new();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        std::fs::create_dir(first.path().join("app")).unwrap();
        std::fs::create_dir(second.path().join("app")).unwrap();
        let env = CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: measured_free,
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };
        let destinations = [first, second];
        let start = Arc::new(Barrier::new(destinations.len() + 1));
        let handles: Vec<_> = destinations
            .iter()
            .map(|dest| {
                let source_repo = repo.path().to_path_buf();
                let dest_path = dest.path().to_path_buf();
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    clone_cache(
                        &source_repo,
                        &dest_path,
                        Path::new("app/node_modules"),
                        &env,
                    )
                })
            })
            .collect();
        start.wait();
        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(
            results
                .iter()
                .filter(|result| **result == Ok(false))
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(reason) if reason.contains("no hay sitio")))
                .count(),
            1
        );
        assert_eq!(CHECKS.load(Ordering::SeqCst), 3);
        assert_eq!(MAX_ACTIVE.load(Ordering::SeqCst), 1);
    }

    /// `clone_caches` con dobles sobre un worktree vacío: el resultado, el log y el destino.
    fn clone_with(env: CopyEnv) -> (Vec<CacheCopy>, Vec<String>, tempfile::TempDir) {
        let repo = Repo::new();
        let dest = tempfile::tempdir().unwrap();
        std::fs::create_dir(dest.path().join("app")).unwrap();
        let (caches, log) = logged(|| clone_caches(repo.path(), dest.path(), CACHE_DIRS, &env));
        assert_eq!(log.len(), caches.len(), "{log:#?}");
        (caches, log, dest)
    }

    #[test]
    fn another_disk_copies_only_node_modules_within_cap_and_reserve() {
        let env = |support| CopyEnv {
            support,
            free: |_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
            max_bytes: MAX_PLAIN_COPY_BYTES,
        };
        let node_modules = "app/node_modules/x/index.js";

        let (caches, _, dest) = clone_with(env(|_, _| CloneSupport::OtherDisk));
        assert_eq!(caches[0].dir, "app/node_modules");
        assert!(!caches[0].reflinked && caches[0].skipped.is_none());
        assert!(dest.path().join(node_modules).exists());
        assert!(caches[1].skipped.is_some());
        assert!(!dest.path().join("target").exists());

        let over_cap = CopyEnv {
            max_bytes: 0,
            ..env(|_, _| CloneSupport::OtherDisk)
        };
        // Cabe el fichero, pero no sin tocar la reserva.
        let no_space = CopyEnv {
            free: |_| Some(RESERVE_BYTES),
            ..env(|_, _| CloneSupport::OtherDisk)
        };
        let unknown_space = CopyEnv {
            free: |_| None,
            ..env(|_, _| CloneSupport::OtherDisk)
        };
        for (env, why) in [
            (over_cap, "pasa del tope"),
            (no_space, "no hay sitio"),
            (unknown_space, "no se pudo saber el espacio libre"),
        ] {
            let (caches, log, dest) = clone_with(env);
            let reason = caches[0].skipped.as_deref().unwrap();
            assert!(reason.contains(why), "{reason}");
            assert!(log[0].contains(why), "{log:#?}");
            assert!(!dest.path().join("app/node_modules").exists());
        }

        let unsupported = |free, max_bytes| CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free,
            max_bytes,
        };
        for (env, why) in [
            (
                unsupported(|_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES), 0),
                "pasa del tope",
            ),
            (
                unsupported(|_| Some(RESERVE_BYTES), MAX_PLAIN_COPY_BYTES),
                "no hay sitio",
            ),
        ] {
            let (caches, _, dest) = clone_with(env);
            assert!(caches[0].skipped.as_deref().unwrap().contains(why));
            assert!(!dest.path().join("app/node_modules").exists());
        }
    }

    #[test]
    fn without_reflink_copies_only_node_modules_and_each_dir_logs_once() {
        // Tanto si se sabe antes de copiar como si falla `cp` fichero a fichero.
        let (caches, log, dest) = clone_with(CopyEnv {
            support: |_, _| CloneSupport::Unsupported,
            free: |_| Some(RESERVE_BYTES + MAX_PLAIN_COPY_BYTES),
            ..CopyEnv::REAL
        });
        assert!(caches[0].skipped.is_none());
        assert!(dest.path().join("app/node_modules/x/index.js").exists());
        assert!(caches[1].skipped.is_some());
        assert!(!dest.path().join("target").exists());
        assert_eq!(log.len(), 2, "{log:#?}");
        assert!(log[1].contains("no admite reflink"), "{log:#?}");

        // Con una opción falsa, `cp` escribe varias líneas.
        let dir = tempfile::tempdir().unwrap();
        let parent = crate::anchored::open_dir_following(dir.path()).unwrap();
        let source = crate::anchored::open_dir_following(dir.path()).unwrap();
        let error = copy_dir(
            &["--opcion-falsa"],
            &source,
            &parent,
            OsStr::new("copy"),
            || Ok(()),
            |_, _, _| Ok(()),
        );
        assert_eq!(error.unwrap_err().lines().count(), 1);
    }

    #[test]
    fn work_in_progress_is_kept_until_pushed() {
        let repo = Repo::new();
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "-q", "--bare"]);
        repo.git(&["remote", "add", "origin", &remote.path().to_string_lossy()]);
        repo.git(&["push", "-q", "origin", "main"]);
        let root = tempfile::tempdir().unwrap();
        let wt = create(
            root.path(),
            repo.path(),
            TaskId::now_v7(),
            "Cambio",
            Some("main"),
        )
        .unwrap();

        // Cambios sin confirmar.
        std::fs::write(wt.path.join("app/main.rs"), "fn main() { todo!() }\n").unwrap();
        let Cleanup::Kept { reason } = cleanup(&wt.path, Some(&wt.branch)).unwrap() else {
            panic!("debía conservarse");
        };
        assert!(reason.contains("sin confirmar"), "{reason}");

        // Confirmados pero sin empujar.
        git_in(&wt.path, &["commit", "-qam", "trabajo"]);
        let Cleanup::Kept { reason } = cleanup(&wt.path, Some(&wt.branch)).unwrap() else {
            panic!("debía conservarse");
        };
        assert!(reason.contains("1 commits sin empujar"), "{reason}");
        assert!(wt.path.exists());

        // Empujados: ya se puede limpiar.
        git_in(&wt.path, &["push", "-q", "origin", &wt.branch]);
        assert_eq!(
            cleanup(&wt.path, Some(&wt.branch)).unwrap(),
            Cleanup::Removed
        );
        assert!(!wt.path.exists());
    }

    #[test]
    fn bad_repo_or_base() {
        let root = tempfile::tempdir().unwrap();
        let not_repo = tempfile::tempdir().unwrap();
        let e = create(root.path(), not_repo.path(), TaskId::now_v7(), "x", None).unwrap_err();
        assert!(e.contains("no es un repositorio"), "{e}");
        let repo = Repo::new();
        let e = create(
            root.path(),
            repo.path(),
            TaskId::now_v7(),
            "x",
            Some("no-existe"),
        )
        .unwrap_err();
        assert!(e.contains("no-existe"), "{e}");
    }

    #[tokio::test]
    async fn worktree_scope_warns_only_for_main_checkout_with_dev_daemon() {
        let repo = Repo::new();
        let not_repo = tempfile::tempdir().unwrap();
        assert_eq!(
            main_checkout_warning(not_repo.path(), checkout_query_deadline()).await,
            Some(None)
        );
        // Sin daemon de desarrollo: nada que avisar.
        assert_eq!(
            main_checkout_warning(repo.path(), checkout_query_deadline()).await,
            Some(None)
        );
        // Con `data/dev/run/omabotd.pid` vivo (este mismo proceso hace de daemon).
        let run_dir = repo.path().join("data/dev/run");
        std::fs::create_dir_all(&run_dir).unwrap();
        std::fs::write(run_dir.join("omabotd.pid"), std::process::id().to_string()).unwrap();
        let w = main_checkout_warning(&repo.path().join("app"), checkout_query_deadline())
            .await
            .unwrap()
            .expect("aviso");
        assert!(
            w.contains("worktree principal") && w.contains("task_start"),
            "{w}"
        );
        // En un worktree de tarea, nunca.
        let root = tempfile::tempdir().unwrap();
        let wt = create(root.path(), repo.path(), TaskId::now_v7(), "x", None).unwrap();
        assert_eq!(
            main_checkout_warning(&wt.path, checkout_query_deadline()).await,
            Some(None)
        );
    }

    #[tokio::test]
    async fn worktree_scope_reaps_a_stalled_checkout_query() {
        let mut fake = tokio::process::Command::new("sh");
        fake.args(["-c", "printf x; sleep 60 & wait", "git"]);
        let mut child = spawn_checkout_query(&mut fake).unwrap();
        let pid = i32::try_from(child.id().unwrap()).unwrap();
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(5),
                child.stdout.as_mut().unwrap().read_u8()
            )
            .await
            .unwrap()
            .unwrap(),
            b'x'
        );
        let deadline = Deadline::now() + Duration::from_millis(100);
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            checkout_query_output(child, deadline),
        )
        .await
        .expect("la consulta debe terminar al vencer su plazo");
        assert!(result.is_none());
        // SAFETY: señal 0 solo comprueba si el PID sigue existiendo.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[tokio::test]
    async fn worktree_scope_git_error_is_not_an_unversioned_directory() {
        let repo = Repo::new();
        std::fs::write(repo.path().join(".git/config"), "[configuración rota\n").unwrap();
        assert_eq!(
            main_checkout_warning(repo.path(), checkout_query_deadline()).await,
            None
        );
    }
}
