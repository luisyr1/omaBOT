//! El diff del worktree de una tarea y las líneas que citan sus notas (#311).
//!
//! - [`task_diff`]: compara el contenido actual del worktree (lo confirmado, lo que no y los
//!   ficheros nuevos no ignorados: un árbol temporal) con el
//!   commit en el que la rama sale de su base (`merge-base`). La base es la rama apuntada por
//!   `task_start` (`branch.<rama>.omabotbase`, preferida en `origin`; ver [`resolve_base`])
//!   o, sin ella, la rama por defecto de `origin`.
//!   Con tope de tamaño: primero `--numstat` y luego el parche solo de lo que cabe; los
//!   binarios se nombran sin trozos.
//! - [`file_lines`]: las líneas de un fichero en un lado del diff (el nuevo, del disco del
//!   worktree; el viejo, de la base), para guardar y citar el texto de una nota y para saber si
//!   se ha quedado desfasada.
//!
//! Todo es síncrono (procesos `git`): el daemon lo llama con `spawn_blocking`.

use sha2::Digest;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs::File, io::Read};

use omabot_proto::{
    DiffFile, DiffFileStatus, DiffHunk, DiffSide, HunkLine, HunkLineKind, MAX_DIFF_LINE_CHARS,
    MAX_DIFF_LINES, TaskDiff, TaskId,
};

use crate::safegit::git_for_inspection as git;
use crate::worktrees::base_branch_of;

/// Ficheros, como mucho, cuyo parche se pide por ruta cuando el diff entero no cabe.
const MAX_PATHSPEC_FILES: usize = 500;
/// Limita el tamaño total de los argumentos de rutas para no superar `ARG_MAX` al invocar Git.
const MAX_PATHSPEC_BYTES: usize = 64 * 1024;
/// Número máximo de destinos de enlaces binarios que se leen por diff.
const MAX_BINARY_LINK_TARGETS: usize = 32;
/// Tamaño máximo de un destino extraído de un blob Git.
const MAX_BINARY_LINK_TARGET_BYTES: u64 = 4096;
/// Tamaño, como mucho, de un fichero del que se leen líneas (las notas de ficheros mayores no
/// citan código).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Tamaño máximo del Markdown que se abre en el editor.
pub const MAX_TASK_MARKDOWN_BYTES: u64 = 512 * 1024;

/// Ejecuta `git` y devuelve stdout tal cual (sin recortar: el último espacio de un diff
/// cuenta).
fn run_raw(mut c: Command) -> Result<Vec<u8>, String> {
    raw_output(c.stdin(Stdio::null()).output())
}

fn run_diff(c: Command) -> Result<Vec<u8>, String> {
    raw_output(omabot_engines::Execution::output_blocking(c, "git-diff"))
}

fn raw_output(out: std::io::Result<std::process::Output>) -> Result<Vec<u8>, String> {
    let out = out.map_err(|e| {
        if e.raw_os_error() == Some(libc::E2BIG) {
            "no se pudo ejecutar git: los argumentos y el entorno superan el límite del sistema; reduce las rutas o el tamaño del entorno".to_owned()
        } else {
            format!("no se pudo ejecutar git: {e}")
        }
    })?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "git falló: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn run_text(c: Command) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&run_raw(c)?).trim().to_owned())
}

/// Repositorio vacío y sin árbol de trabajo desde el que comparar dos objetos. Git lee
/// siempre los atributos del worktree (aunque compare commits) y los de `info/attributes`: un
/// `*.rs -diff` sin confirmar presentaría el código como binario. Aquí no hay ni atributos ni
/// configuración del repositorio, con cualquier versión de git (`--attr-source` pide la 2.41).
fn plain_repo(oid: &str) -> Result<tempfile::TempDir, String> {
    let fail = |e: std::io::Error| format!("no se pudo preparar el diff: {e}");
    let temp = tempfile::tempdir().map_err(fail)?;
    for name in ["objects", "refs"] {
        std::fs::create_dir(temp.path().join(name)).map_err(fail)?;
    }
    let config = if oid.len() == 64 {
        "[core]\n\trepositoryformatversion = 1\n\tbare = true\n[extensions]\n\tobjectFormat = sha256\n"
    } else {
        "[core]\n\trepositoryformatversion = 0\n\tbare = true\n"
    };
    std::fs::write(temp.path().join("config"), config).map_err(fail)?;
    std::fs::write(temp.path().join("HEAD"), "ref: refs/heads/main\n").map_err(fail)?;
    Ok(temp)
}

/// `git` sobre [`plain_repo`], con los objetos de `objects` y sin configuración ni atributos
/// del usuario que cambien la salida del diff.
fn git_diff_cmd(repo: &Path, objects: &Path) -> Command {
    let mut c = crate::safegit::git_dir(repo);
    c.env("GIT_OBJECT_DIRECTORY", objects)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env_remove("GIT_ATTR_SOURCE");
    c.args([
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "core.quotePath=false",
        "-c",
        "diff.noprefix=false",
        "-c",
        "diff.mnemonicPrefix=false",
        "-c",
        "diff.relative=false",
    ]);
    c
}

/// Ejecuta una consulta de `git` que sale con 1 cuando la respuesta es «no»: `Ok(None)` en ese
/// caso, `Ok(Some(stdout))` si acaba bien y `Err` con cualquier otro fallo de Git.
fn run_probe(mut c: Command) -> Result<Option<String>, String> {
    let out = c
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("no se pudo ejecutar git: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())),
        Some(1) => Ok(None),
        _ => Err(format!(
            "git falló: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// `git merge-base HEAD <rev>`: `Ok(None)` si no comparten historia; `Err` si Git falla.
fn merge_base_checked(dir: &Path, rev: &str) -> Result<Option<String>, String> {
    let mut c = git(dir);
    c.args(["merge-base", "HEAD", rev]);
    Ok(run_probe(c)?.filter(|sha| !sha.is_empty()))
}

/// `git merge-base HEAD <rev>`, si comparten historia (cualquier fallo cuenta como «no»).
fn merge_base_with(dir: &Path, rev: &str) -> Option<String> {
    merge_base_checked(dir, rev).ok().flatten()
}

/// ¿Existe la rama remota `origin/<rama>` (`refs/remotes/origin/<rama>`)? `Err` si Git falla.
fn remote_ref_exists(dir: &Path, remote: &str) -> Result<bool, String> {
    let mut c = git(dir);
    c.args([
        "show-ref",
        "--verify",
        "--quiet",
        &format!("refs/remotes/{remote}"),
    ]);
    Ok(run_probe(c)?.is_some())
}

/// El merge-base con la rama remota `origin/<rama>`, si existe. Falla cerrado: si existe pero no
/// comparte historia con la rama de la tarea (o Git falla), es un error y no se cae a la base
/// local, porque la forja compara el PR con la remota y el diff contaría otra cosa.
fn remote_merge_base(dir: &Path, remote: &str) -> Result<Option<String>, String> {
    let fail = |e: String| format!("no se pudo comparar la rama de la tarea con {remote}: {e}");
    if !remote_ref_exists(dir, remote).map_err(fail)? {
        return Ok(None);
    }
    match merge_base_checked(dir, remote).map_err(fail)? {
        Some(sha) => Ok(Some(sha)),
        None => Err(format!(
            "la rama de la tarea no comparte historia con su base ({remote})"
        )),
    }
}

/// Contra qué se compara: `(rama base, commit del merge-base)`.
///
/// Con la base apuntada como rama local (`main`), manda su copia de `origin` (`origin/main`),
/// que es contra la que la forja calcula el PR: la rama local de la copia principal puede estar
/// muy atrasada y el diff arrastraría todo lo integrado después. Si existe `origin/<base>`,
/// manda siempre, aunque la local lleve commits sin publicar que la rama ya contiene: la forja
/// también los cuenta en el PR. Sin `origin/<base>` se usa la local; si existe pero no comparte
/// historia con la rama, es un error (no se cae a la local: contaría ficheros distintos de los
/// del PR en la forja).
pub fn resolve_base(dir: &Path) -> Result<(String, String), String> {
    let mut c = git(dir);
    c.args(["branch", "--show-current"]);
    let branch = run_text(c).map_err(|_| format!("{} no es un worktree de git", dir.display()))?;
    let mut candidates = Vec::new();
    if let Some(base) = (!branch.is_empty())
        .then(|| base_branch_of(dir, &branch))
        .flatten()
    {
        if base.starts_with("origin/") {
            if let Some(r) = remote_merge_base(dir, &base)? {
                return Ok((base, r));
            }
            candidates.push(base);
        } else {
            let remote = format!("origin/{base}");
            // Sin `origin/<base>` se usa la local; si existe, tiene que ser comparable.
            if let Some(r) = remote_merge_base(dir, &remote)? {
                return Ok((remote, r));
            }
            if let Some(l) = merge_base_with(dir, &base) {
                return Ok((base, l));
            }
            candidates.push(base);
        }
    }
    let mut c = git(dir);
    c.args([
        "symbolic-ref",
        "--quiet",
        "--short",
        "refs/remotes/origin/HEAD",
    ]);
    if let Ok(def) = run_text(c)
        && !def.is_empty()
    {
        candidates.push(def);
    }
    for cand in &candidates {
        if let Some(sha) = merge_base_with(dir, cand) {
            return Ok((cand.clone(), sha));
        }
    }
    Err(if candidates.is_empty() {
        "no se sabe la rama base de la tarea (ni branch.<rama>.omabotbase ni origin/HEAD)".into()
    } else {
        format!(
            "la rama de la tarea no comparte historia con su base ({})",
            candidates.join(", ")
        )
    })
}

/// Una entrada de `git diff --numstat -z`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NumStat {
    path: String,
    old_path: Option<String>,
    additions: u32,
    deletions: u32,
    binary: bool,
}

fn parse_numstat(raw: &[u8]) -> Vec<NumStat> {
    let mut out = Vec::new();
    let mut fields = raw.split(|b| *b == 0).map(|f| String::from_utf8_lossy(f));
    while let Some(head) = fields.next() {
        if head.is_empty() {
            continue;
        }
        let mut parts = head.splitn(3, '\t');
        let (Some(add), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let binary = add == "-" && del == "-";
        let (path, old_path) = if path.is_empty() {
            // Renombrado: `add\tdel\t\0viejo\0nuevo\0`.
            let old = fields.next().map(|f| f.into_owned()).unwrap_or_default();
            let new = fields.next().map(|f| f.into_owned()).unwrap_or_default();
            (new, Some(old))
        } else {
            (path.to_owned(), None)
        };
        out.push(NumStat {
            path,
            old_path,
            additions: add.parse().unwrap_or(0),
            deletions: del.parse().unwrap_or(0),
            binary,
        });
    }
    out
}

/// Lo que `--numstat` no cuenta de un fichero: sus modos y si cambia de tipo.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct RawChange {
    old_mode: String,
    new_mode: String,
    new_oid: String,
    /// Un fichero que pasa a enlace (o al revés): su parche lleva dos secciones.
    type_changed: bool,
}

/// `git diff --raw -z`: `:modo modo sha sha estado\0ruta\0`, con dos rutas si se renombra.
fn parse_raw(raw: &[u8]) -> Vec<RawChange> {
    let mut out = Vec::new();
    let mut fields = raw.split(|b| *b == 0).map(|f| String::from_utf8_lossy(f));
    while let Some(head) = fields.next() {
        let Some(head) = head.strip_prefix(':') else {
            continue;
        };
        let parts: Vec<&str> = head.split(' ').collect();
        let [old_mode, new_mode, _, new_oid, status] = parts[..] else {
            continue;
        };
        out.push(RawChange {
            old_mode: old_mode.to_owned(),
            new_mode: new_mode.to_owned(),
            new_oid: new_oid.to_owned(),
            type_changed: status.starts_with('T'),
        });
        // Las rutas no se vuelven a mirar: una podría empezar por «:».
        fields.next();
        if status.starts_with(['R', 'C']) {
            fields.next();
        }
    }
    out
}

/// Qué decirle al revisor de los modos de un fichero, si no es lo de siempre.
fn mode_note(change: &RawChange) -> Option<String> {
    let kind = |mode: &str| match mode {
        "120000" => "enlace simbólico",
        "160000" => "submódulo",
        _ => "fichero",
    };
    let bits = |mode: &str| mode.strip_prefix("100").unwrap_or(mode).to_owned();
    let (old, new) = (change.old_mode.as_str(), change.new_mode.as_str());
    match (old, new) {
        _ if old == new => None,
        (_, "000000") | ("000000", "100644") => None,
        ("000000", "100755") => Some("ejecutable: 755".into()),
        ("000000", _) => Some(kind(new).into()),
        _ if kind(old) != kind(new) => Some(format!("pasa de {} a {}", kind(old), kind(new))),
        _ => Some(format!("permisos {} → {}", bits(old), bits(new))),
    }
}

/// Lee un destino solo después de comprobar el tamaño del blob, sin cargar objetos grandes.
fn read_link_target(repo: &Path, objects: &Path, oid: &str) -> Result<String, String> {
    let mut size_command = git_diff_cmd(repo, objects);
    size_command.args(["cat-file", "-s", oid]);
    let size = run_text(size_command)?
        .parse::<u64>()
        .map_err(|_| "Git devolvió un tamaño de destino no válido".to_owned())?;
    if size > MAX_BINARY_LINK_TARGET_BYTES {
        return Err(format!(
            "el destino supera {MAX_BINARY_LINK_TARGET_BYTES} bytes; se omite"
        ));
    }
    let mut blob_command = git_diff_cmd(repo, objects);
    blob_command.args(["cat-file", "blob", oid]);
    let bytes = run_raw(blob_command)?;
    if bytes.len() as u64 > MAX_BINARY_LINK_TARGET_BYTES {
        return Err(format!(
            "el destino supera {MAX_BINARY_LINK_TARGET_BYTES} bytes; se omite"
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Limita también las consultas fallidas: cada destino binario consume un intento.
fn collect_link_targets(
    changes: &[RawChange],
    stats: &[NumStat],
    mut read: impl FnMut(&str) -> Result<String, String>,
) -> Vec<Option<Result<String, String>>> {
    let mut attempted = 0;
    changes
        .iter()
        .zip(stats)
        .map(|(change, stat)| {
            (change.new_mode == "120000" && stat.binary).then(|| {
                if attempted >= MAX_BINARY_LINK_TARGETS {
                    return Err(format!(
                        "se omite el destino: el diff supera {MAX_BINARY_LINK_TARGETS} enlaces binarios"
                    ));
                }
                attempted += 1;
                read(&change.new_oid)
            })
        })
        .collect()
}

/// Agrupa rutas en lotes acotados por cantidad y bytes de argumentos.
fn pathspec_argument_bytes(file: &NumStat) -> usize {
    file.path.len() + 1 + file.old_path.as_ref().map_or(0, |p| p.len() + 1)
}

fn pathspec_batches<'a>(files: &[&'a NumStat]) -> Vec<Vec<&'a NumStat>> {
    let mut batches = Vec::new();
    let mut batch = Vec::new();
    let mut bytes = 0usize;
    for file in files {
        let file_bytes = pathspec_argument_bytes(file);
        if file_bytes > MAX_PATHSPEC_BYTES {
            continue;
        }
        if !batch.is_empty()
            && (batch.len() >= MAX_PATHSPEC_FILES
                || bytes.saturating_add(file_bytes) > MAX_PATHSPEC_BYTES)
        {
            batches.push(std::mem::take(&mut batch));
            bytes = 0;
        }
        batch.push(*file);
        bytes = bytes.saturating_add(file_bytes);
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// Lo que dice un parche de un fichero: estado, si es binario y sus trozos.
#[derive(Debug, Default)]
struct Section {
    added: bool,
    deleted: bool,
    renamed: bool,
    binary: bool,
    clipped: bool,
    hunks: Vec<DiffHunk>,
}

/// `@@ -a[,b] +c[,d] @@` → `(a, c)`.
pub(crate) fn hunk_starts(header: &str) -> Option<(u32, u32)> {
    let rest = header.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(' ')?;
    let new = rest.strip_prefix('+')?.split(' ').next()?;
    let start = |s: &str| s.split(',').next()?.parse::<u32>().ok();
    Some((start(old)?, start(new)?))
}

fn clip_line(text: &str) -> (String, bool) {
    crate::redact::clip(text, MAX_DIFF_LINE_CHARS)
}

/// Parte un parche en secciones (una por `diff --git`).
fn parse_patch(patch: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    let mut lines = patch.split('\n').peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("diff --git ") {
            out.push(Section::default());
            in_hunk = false;
            continue;
        }
        let Some(sec) = out.last_mut() else {
            continue;
        };
        if line.starts_with("@@ ") {
            if let Some((o, n)) = hunk_starts(line) {
                (old, new) = (o, n);
                in_hunk = true;
                let (header, clipped) = clip_line(line);
                sec.clipped |= clipped;
                sec.hunks.push(DiffHunk {
                    header,
                    lines: Vec::new(),
                });
            }
            continue;
        }
        if !in_hunk {
            if line.starts_with("new file mode") {
                sec.added = true;
            } else if line.starts_with("deleted file mode") {
                sec.deleted = true;
            } else if line.starts_with("rename from ") || line.starts_with("copy from ") {
                sec.renamed = true;
            } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
                sec.binary = true;
            }
            continue;
        }
        let Some(hunk) = sec.hunks.last_mut() else {
            continue;
        };
        // El último `\n` del parche deja una línea vacía que no es del diff.
        if line.is_empty() && lines.peek().is_none() {
            break;
        }
        let (kind, text) = match line.as_bytes().first() {
            Some(b'+') => (HunkLineKind::Add, &line[1..]),
            Some(b'-') => (HunkLineKind::Del, &line[1..]),
            Some(b' ') => (HunkLineKind::Context, &line[1..]),
            // «\ No newline at end of file».
            Some(b'\\') => continue,
            None => (HunkLineKind::Context, ""),
            Some(_) => {
                in_hunk = false;
                continue;
            }
        };
        let (o, n) = match kind {
            HunkLineKind::Add => (None, Some(new)),
            HunkLineKind::Del => (Some(old), None),
            HunkLineKind::Context => (Some(old), Some(new)),
        };
        if o.is_some() {
            old += 1;
        }
        if n.is_some() {
            new += 1;
        }
        let (text, clipped) = clip_line(text);
        sec.clipped |= clipped;
        hunk.lines.push(HunkLine {
            kind,
            old: o,
            new: n,
            text,
        });
    }
    out
}

/// No dejes que Git ascienda a un repositorio padre si se quitó el worktree.
fn require_git_root(dir: &Path) -> Result<(), String> {
    let root = crate::worktrees::toplevel(dir)?;
    if root
        .canonicalize()
        .ok()
        .zip(dir.canonicalize().ok())
        .is_some_and(|(root, requested)| root == requested)
    {
        Ok(())
    } else {
        Err("la carpeta de la tarea ya no es la raíz de un worktree de git".into())
    }
}

/// Lo que el revisor necesita saber y no lleva [`TaskDiff`]. Las notas y el panel conservan
/// su tratamiento de las líneas recortadas.
#[derive(Debug, Default)]
pub(crate) struct DiffDetail {
    /// Alguna línea pasa de [`MAX_DIFF_LINE_CHARS`] y va recortada.
    pub clipped: bool,
    /// Git dio las estadísticas, pero no el parche.
    pub patch_error: Option<String>,
    /// Cambio de permisos o de tipo de cada fichero, en el orden de `files`.
    pub modes: Vec<Option<String>>,
    /// Destino de un enlace nuevo cuando Git clasifica como binario su cambio de tipo.
    pub link_targets: Vec<Option<Result<String, String>>>,
}

/// Cabeceras cuyo parche falla a propósito: sin atributos ni configuración del repositorio no
/// queda una forma de que Git falle solo ahí.
#[cfg(test)]
pub(crate) static BROKEN_PATCHES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Cabeceras de prueba cuya salida tiene menos secciones que las estadísticas.
#[cfg(test)]
pub(crate) static MISALIGNED_PATCHES: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());

/// El diff del worktree `dir` de la tarea `task_id` contra su base (ver el módulo).
pub fn task_diff(dir: &Path, task_id: TaskId) -> Result<TaskDiff, String> {
    require_git_root(dir)?;
    let (base_ref, base_sha) = resolve_base(dir)?;
    let mut c = git(dir);
    c.args(["rev-parse", "HEAD"]);
    let head_sha = run_text(c)?;
    let temp = tempfile::tempdir().map_err(|e| format!("no se pudo preparar el diff: {e}"))?;
    let objects = temp.path().join("objects");
    let mut c = git(dir);
    c.args([
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ]);
    let original = run_raw(c)?;
    let original = original.strip_suffix(b"\n").unwrap_or(&original);
    if original.is_empty() || original.contains(&b'\n') {
        return Err("ruta del almacén de objetos no válida".into());
    }
    let info = objects.join("info");
    std::fs::create_dir_all(&info)
        .and_then(|_| std::fs::write(info.join("alternates"), original))
        .map_err(|e| format!("no se pudo preparar el almacén temporal del diff: {e}"))?;
    let tree = crate::devgit::snapshot_tree(dir, &temp.path().join("index"), Some(&objects))?;
    let mut c = git(dir);
    c.args(["status", "--porcelain"]);
    let uncommitted = run_text(c)?.lines().count() as u32;

    let (diff, detail) = diff_commits(
        task_id,
        base_ref,
        base_sha,
        tree,
        head_sha,
        uncommitted,
        &objects,
    )?;
    detail.patch_error.map_or(Ok(diff), Err)
}

/// Calcula y materializa el diff entre la base resuelta y el árbol/commit exacto indicado.
fn diff_commits(
    task_id: TaskId,
    base_ref: String,
    base_sha: String,
    target: String,
    head_sha: String,
    uncommitted: u32,
    objects: &Path,
) -> Result<(TaskDiff, DiffDetail), String> {
    let repo = plain_repo(&base_sha)?;
    // -U3 activa el parche incluso con --numstat. Con dos tabuladores, parte de ese
    // parche se interpretaría como una ruta y podría acabar en los argumentos de Git.
    let diff_cmd = |format: &[&str]| {
        let mut c = git_diff_cmd(repo.path(), objects);
        c.args(["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M"])
            .args(format)
            .arg(&base_sha)
            .arg(&target);
        c
    };
    let stats = parse_numstat(&run_diff(diff_cmd(&["--numstat", "-z"]))?);
    // Mismas entradas y en el mismo orden que `--numstat`.
    let mut changes = parse_raw(&run_diff(diff_cmd(&["--raw", "-z"]))?);
    if changes.len() != stats.len() {
        changes = vec![RawChange::default(); stats.len()];
    }

    // Qué ficheros caben (aproximado: añadidas y quitadas, sin contar el contexto).
    let mut budget = MAX_DIFF_LINES;
    let mut fits = Vec::with_capacity(stats.len());
    for s in &stats {
        let size = (s.additions + s.deletions) as usize;
        let ok = !s.binary && size <= budget;
        if ok {
            budget -= size;
        }
        fits.push(ok);
    }
    let all_fit = fits.iter().zip(&stats).all(|(ok, s)| *ok || s.binary);
    let selected: Vec<(usize, &NumStat)> = stats
        .iter()
        .enumerate()
        .zip(&fits)
        .filter(|((_, s), ok)| **ok || s.binary)
        .map(|((i, s), _)| (i, s))
        .take(if all_fit {
            usize::MAX
        } else {
            MAX_PATHSPEC_FILES
        })
        .collect();
    // Una ruta individual desproporcionada no debe bloquear los parches de los demás ficheros.
    // Se omite su trozo; la asignación posterior conserva los índices de los que sí se pidieron.
    let wanted: Vec<(usize, &NumStat)> = if all_fit {
        selected
    } else {
        selected
            .into_iter()
            .filter(|(_, s)| pathspec_argument_bytes(s) <= MAX_PATHSPEC_BYTES)
            .collect()
    };

    // Si falla un lote, ningún trozo parcial se usa para autorizar comentarios.
    let sections = read_sections(&wanted, all_fit, || diff_cmd(&["-U3"]));
    #[cfg(test)]
    let sections = if BROKEN_PATCHES.lock().unwrap().contains(&head_sha) {
        Err("git falló: parche de prueba".to_owned())
    } else {
        sections
    };
    #[cfg(test)]
    let sections = if MISALIGNED_PATCHES.lock().unwrap().contains(&head_sha) {
        sections.map(|mut sections| {
            sections.pop();
            sections
        })
    } else {
        sections
    };
    let (sections, mut patch_error) = match sections {
        Ok(sections) => (sections, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    // Las secciones salen en el mismo orden que `--numstat`, dos por cada cambio de tipo; si no
    // cuadran, mejor sin trozos que con los de otro fichero.
    let expected: usize = wanted
        .iter()
        .map(|(i, _)| if changes[*i].type_changed { 2 } else { 1 })
        .sum();
    let aligned = sections.len() == expected;
    if !aligned && patch_error.is_none() {
        patch_error = Some(format!(
            "Git devolvió {} secciones, pero se esperaban {expected}",
            sections.len()
        ));
    }
    let detail = DiffDetail {
        clipped: sections.iter().any(|s| s.clipped),
        patch_error,
        modes: changes.iter().map(mode_note).collect(),
        link_targets: collect_link_targets(&changes, &stats, |oid| {
            read_link_target(repo.path(), objects, oid)
        }),
    };
    let mut sections = sections.into_iter();
    let mut truncated = false;
    let mut wanted_mask = vec![false; stats.len()];
    for (i, _) in &wanted {
        wanted_mask[*i] = true;
    }
    let mut files = Vec::with_capacity(stats.len());
    for (i, s) in stats.into_iter().enumerate() {
        let in_patch = wanted_mask[i];
        let mut sec = if in_patch && aligned {
            sections.next()
        } else {
            None
        };
        if changes[i].type_changed
            && let Some(sec) = &mut sec
            && let Some(new) = sections.next()
        {
            // Se quita el de antes y se añade el nuevo, pero es el mismo fichero.
            (sec.added, sec.deleted) = (false, false);
            sec.binary |= new.binary;
            sec.hunks.extend(new.hunks);
        }
        let binary = s.binary || sec.as_ref().is_some_and(|x| x.binary);
        let file_truncated = !binary && sec.is_none();
        truncated |= file_truncated;
        let status = match &sec {
            Some(x) if x.added => DiffFileStatus::Added,
            Some(x) if x.deleted => DiffFileStatus::Deleted,
            _ if s.old_path.is_some() => DiffFileStatus::Renamed,
            Some(x) if x.renamed => DiffFileStatus::Renamed,
            _ => DiffFileStatus::Modified,
        };
        files.push(DiffFile {
            path: s.path,
            old_path: s.old_path,
            status,
            additions: s.additions,
            deletions: s.deletions,
            binary,
            truncated: file_truncated,
            hunks: if binary {
                Vec::new()
            } else {
                sec.map(|x| x.hunks).unwrap_or_default()
            },
        });
    }
    let diff = TaskDiff {
        task_id,
        base_ref,
        base_sha,
        head_sha,
        diff_id: target,
        uncommitted,
        files,
        truncated,
    };
    Ok((diff, detail))
}

fn read_sections(
    wanted: &[(usize, &NumStat)],
    all_fit: bool,
    command: impl Fn() -> Command,
) -> Result<Vec<Section>, String> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    if all_fit {
        let patch = run_diff(command())?;
        return Ok(parse_patch(&String::from_utf8_lossy(&patch)));
    }
    let mut sections = Vec::new();
    let pathspecs: Vec<_> = wanted.iter().map(|(_, s)| *s).collect();
    for batch in pathspec_batches(&pathspecs) {
        let mut c = command();
        c.env("GIT_LITERAL_PATHSPECS", "1").arg("--");
        for s in batch {
            c.arg(&s.path);
            if let Some(old) = &s.old_path {
                c.arg(old);
            }
        }
        sections.extend(parse_patch(&String::from_utf8_lossy(&run_diff(c)?)));
    }
    Ok(sections)
}

/// Diff del contenido publicado de un PR. Los dos extremos son commits explícitos: no se
/// inspecciona el índice ni el árbol de trabajo (las notas locales siguen usando `task_diff`).
/// Si Git solo puede dar las estadísticas, el diff va sin trozos y se dice por qué.
pub(crate) fn published_diff(
    dir: &Path,
    task_id: TaskId,
    base_ref: &str,
    head_sha: &str,
) -> Result<(TaskDiff, DiffDetail), String> {
    require_git_root(dir)?;
    let mut c = git(dir);
    c.args(["cat-file", "-e"])
        .arg(format!("{head_sha}^{{commit}}"));
    if run_text(c).is_err() {
        return Err(format!(
            "la cabecera publicada {} no está disponible localmente; no se muestra el worktree",
            &head_sha[..head_sha.len().min(7)]
        ));
    }
    let mut c = git(dir);
    c.args(["merge-base", base_ref, head_sha]);
    let base_sha = run_text(c)
        .map_err(|_| format!("no se pudo resolver la base {base_ref} con la cabecera publicada"))?;
    let mut c = git(dir);
    c.args([
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ]);
    let objects = PathBuf::from(run_text(c)?);
    diff_commits(
        task_id,
        base_ref.to_owned(),
        base_sha,
        head_sha.to_owned(),
        head_sha.to_owned(),
        0,
        &objects,
    )
}

/// Rutas relativas presentes en el worktree, sin recorrer destinos de enlaces.
pub fn worktree_files(dir: &Path) -> Result<(Vec<String>, bool), String> {
    const MAX_FILES: usize = 3000;
    require_git_root(dir)?;
    let mut c = git(dir);
    c.args([
        "ls-files",
        "-z",
        "-t",
        "--cached",
        "--deleted",
        "--others",
        "--exclude-standard",
    ]);
    let raw = run_raw(c)?;
    let mut paths = std::collections::BTreeMap::new();
    for entry in raw.split(|b| *b == 0) {
        if let [status, b' ', path @ ..] = entry
            && let Ok(path) = std::str::from_utf8(path)
        {
            // Si también sale como borrado, no se muestra en el árbol actual.
            let deleted = paths.entry(path).or_insert(false);
            *deleted |= *status == b'R';
        }
    }
    let mut paths = paths
        .into_iter()
        .filter(|(_, deleted)| !deleted)
        .map(|(path, _)| path);
    let list = paths.by_ref().take(MAX_FILES).map(str::to_owned).collect();
    Ok((list, paths.next().is_some()))
}

/// Lee un Markdown mediante descriptores anclados al worktree y sin seguir enlaces simbólicos.
pub fn read_task_markdown(dir: &Path, path: &str) -> Result<String, String> {
    let bytes = path.as_bytes();
    if path.contains('\\')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return Err("la ruta debe ser relativa al worktree".into());
    }
    let rel = relative(path)?;
    if !rel
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err("solo se pueden abrir ficheros Markdown (.md)".into());
    }
    let root = dir
        .canonicalize()
        .map_err(|e| format!("no se pudo abrir el worktree: {e}"))?;
    let mut file = open_beneath_without_symlinks(&root, &rel)?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_TASK_MARKDOWN_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("no se pudo leer el Markdown: {e}"))?;
    if bytes.len() as u64 > MAX_TASK_MARKDOWN_BYTES {
        return Err("el Markdown supera el tamaño máximo de apertura".into());
    }
    if bytes.contains(&0) {
        return Err("el fichero no es texto Markdown válido".into());
    }
    String::from_utf8(bytes).map_err(|_| "el fichero no es texto UTF-8 válido".into())
}

/// Hash de revisión para guardar condicionalmente y detectar cambios externos.
pub fn task_markdown_hash(content: &str) -> String {
    format!("{:x}", sha2::Sha256::digest(content.as_bytes()))
}

/// Guarda texto Markdown mediante fichero temporal en el mismo directorio y rename atómico.
/// `expected_hash=None` solo crea un destino que aún no existe.
#[cfg(unix)]
pub fn save_task_markdown(
    dir: &Path,
    path: &str,
    content: &str,
    expected_hash: Option<&str>,
) -> Result<String, String> {
    save_task_markdown_with_parent_hook(dir, path, content, expected_hash, || {})
}

#[cfg(unix)]
fn save_task_markdown_with_parent_hook(
    dir: &Path,
    path: &str,
    content: &str,
    expected_hash: Option<&str>,
    after_parent_open: impl FnOnce(),
) -> Result<String, String> {
    if content.len() as u64 > MAX_TASK_MARKDOWN_BYTES || content.contains('\0') {
        return Err("el Markdown es inválido o supera el tamaño máximo".into());
    }
    let rel = relative(path)?;
    if !rel
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err("solo se pueden guardar ficheros Markdown (.md)".into());
    }
    let root = dir
        .canonicalize()
        .map_err(|e| format!("no se pudo abrir el worktree: {e}"))?;
    let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
    let parent = open_directory_beneath(&root, parent_rel)?;
    after_parent_open();
    let target_name = std::ffi::CString::new(
        rel.file_name()
            .ok_or_else(|| "la ruta no apunta a un fichero".to_owned())?
            .as_encoded_bytes(),
    )
    .map_err(|_| "la ruta contiene un byte nulo".to_owned())?;
    let current = read_markdown_at(&parent, &target_name)?;
    let matches = match (expected_hash, current.as_deref()) {
        (None, None) => true,
        (Some(expected), Some(current)) => task_markdown_hash(current) == expected,
        _ => false,
    };
    if !matches {
        return Err(
            "conflicto: el documento cambió externamente; recárgalo o conserva tu borrador".into(),
        );
    }
    let temp_name = std::ffi::CString::new(format!(".omabot-{}.tmp", uuid::Uuid::now_v7()))
        .map_err(|_| "nombre temporal inválido".to_owned())?;
    let result = (|| {
        use std::io::Write;
        let mut file = openat_file(
            &parent,
            &temp_name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW,
            0o600,
        )
        .map_err(|e| format!("no se pudo crear el temporal: {e}"))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("no se pudo escribir el temporal: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("no se pudo sincronizar el temporal: {e}"))?;
        let latest = read_markdown_at(&parent, &target_name)?;
        let still_current = match (expected_hash, latest.as_deref()) {
            (None, None) => true,
            (Some(expected), Some(latest)) => task_markdown_hash(latest) == expected,
            _ => false,
        };
        if !still_current {
            return Err("conflicto: el documento cambió durante el guardado".into());
        }
        {
            use std::os::fd::AsRawFd;
            // El descriptor ancla el directorio validado: sustituir después un componente de
            // la ruta por un enlace simbólico no redirige el rename fuera de él.
            let rc = unsafe {
                libc::renameat(
                    parent.as_raw_fd(),
                    temp_name.as_ptr(),
                    parent.as_raw_fd(),
                    target_name.as_ptr(),
                )
            };
            if rc != 0 {
                return Err(format!(
                    "no se pudo guardar el Markdown: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(task_markdown_hash(content))
    })();
    if result.is_err() {
        {
            use std::os::fd::AsRawFd;
            unsafe { libc::unlinkat(parent.as_raw_fd(), temp_name.as_ptr(), 0) };
        }
    }
    result
}

#[cfg(not(unix))]
pub fn save_task_markdown(
    _dir: &Path,
    _path: &str,
    _content: &str,
    _expected_hash: Option<&str>,
) -> Result<String, String> {
    Err("la escritura segura de Markdown no está disponible en esta plataforma".into())
}

#[cfg(unix)]
fn openat_file(
    parent: &File,
    name: &std::ffi::CStr,
    flags: libc::c_int,
    // Argumento variádico de openat: mode_t es u16 en macOS y C lo promueve.
    mode: libc::c_uint,
) -> std::io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: el descriptor parent es válido y name está terminado en NUL.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fd es nuevo y pasa a ser propiedad exclusiva de File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(unix)]
fn open_directory_beneath(root: &Path, rel: &Path) -> Result<File, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    let mut parent = File::open(root).map_err(|e| format!("no se pudo abrir el worktree: {e}"))?;
    for component in rel.components() {
        let Component::Normal(name) = component else {
            return Err("la carpeta no es válida".into());
        };
        let name = CString::new(name.as_encoded_bytes())
            .map_err(|_| "la ruta contiene un byte nulo".to_owned())?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err("la carpeta no existe dentro del worktree".into());
        }
        // SAFETY: openat devuelve un descriptor nuevo que pasa a ser propiedad exclusiva de File.
        parent = unsafe { File::from_raw_fd(fd) };
    }
    Ok(parent)
}

#[cfg(unix)]
fn read_markdown_at(parent: &File, name: &std::ffi::CStr) -> Result<Option<String>, String> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        if e.kind() == std::io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(format!("no se pudo consultar el destino: {e}"));
    }
    // SAFETY: openat devuelve un descriptor nuevo que pasa a ser propiedad exclusiva de File.
    let mut file = unsafe { File::from_raw_fd(fd) };
    if !file
        .metadata()
        .map_err(|e| format!("no se pudo consultar el destino: {e}"))?
        .is_file()
    {
        return Err("el destino no es un fichero regular".into());
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_TASK_MARKDOWN_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("no se pudo leer el destino: {e}"))?;
    if bytes.len() as u64 > MAX_TASK_MARKDOWN_BYTES || bytes.contains(&0) {
        return Err("el destino no es texto Markdown válido o supera el tamaño máximo".into());
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "el destino no es texto UTF-8 válido".into())
}

#[cfg(unix)]
fn open_beneath_without_symlinks(root: &Path, rel: &Path) -> Result<File, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};

    let root_file = File::open(root).map_err(|e| format!("no se pudo abrir el worktree: {e}"))?;
    let mut parent = root_file;
    let mut components = rel
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .peekable();
    while let Some(component) = components.next() {
        let name = CString::new(component.as_encoded_bytes())
            .map_err(|_| "la ruta contiene un byte nulo".to_owned())?;
        let final_component = components.peek().is_none();
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if final_component {
                0
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: parent mantiene abierto el descriptor y name es una cadena C terminada en NUL.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err("no se encontró un fichero regular dentro del worktree".into());
        }
        // SAFETY: openat devuelve un descriptor nuevo que pasa a ser propiedad exclusiva de File.
        let opened = unsafe { File::from_raw_fd(fd) };
        if final_component {
            if !opened
                .metadata()
                .map_err(|e| format!("no se pudo consultar el Markdown: {e}"))?
                .is_file()
            {
                return Err("la ruta no apunta a un fichero del worktree".into());
            }
            return Ok(opened);
        }
        parent = opened;
    }
    Err("la ruta no apunta a un fichero del worktree".into())
}

#[cfg(not(unix))]
fn open_beneath_without_symlinks(_root: &Path, _rel: &Path) -> Result<File, String> {
    Err("la lectura segura de Markdown no está disponible en esta plataforma".into())
}

/// Ruta relativa sin `..`, sin raíz y sin nada raro.
fn relative(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    if path.is_empty()
        || !p
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(format!("ruta no válida: {path}"));
    }
    Ok(p.to_path_buf())
}

fn split_lines(bytes: &[u8]) -> Result<Vec<String>, String> {
    if bytes.contains(&0) {
        return Err("es un fichero binario".into());
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_suffix('\n').unwrap_or(&text);
    if text.is_empty() {
        return Ok(Vec::new());
    }
    Ok(text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect())
}

/// Líneas del fichero `path` en el lado `side` (el nuevo, del disco del worktree `dir`; el
/// viejo, del commit `base_sha`). `Ok(None)` si en ese lado no existe.
pub fn file_lines(
    dir: &Path,
    base_sha: &str,
    path: &str,
    side: DiffSide,
) -> Result<Option<Vec<String>>, String> {
    let rel = relative(path)?;
    match side {
        DiffSide::New => {
            let root = dir
                .canonicalize()
                .map_err(|e| format!("{}: {e}", dir.display()))?;
            let full = match root.join(&rel).canonicalize() {
                Ok(f) => f,
                Err(_) => return Ok(None),
            };
            // Un enlace simbólico no puede sacar la lectura del worktree.
            if !full.starts_with(&root) || !full.is_file() {
                return Ok(None);
            }
            let meta = std::fs::metadata(&full).map_err(|e| format!("{path}: {e}"))?;
            if meta.len() > MAX_FILE_BYTES {
                return Err(format!("{path} es demasiado grande para citarlo"));
            }
            let bytes = std::fs::read(&full).map_err(|e| format!("{path}: {e}"))?;
            split_lines(&bytes).map(Some)
        }
        DiffSide::Old => {
            let spec = format!("{base_sha}:{}", rel.to_string_lossy());
            let mut c = git(dir);
            c.args(["cat-file", "-s", &spec]);
            let Ok(size) = run_text(c) else {
                return Ok(None);
            };
            if size.parse::<u64>().unwrap_or(u64::MAX) > MAX_FILE_BYTES {
                return Err(format!("{path} es demasiado grande para citarlo"));
            }
            let mut c = git(dir);
            c.args(["cat-file", "blob", &spec]);
            split_lines(&run_raw(c)?).map(Some)
        }
    }
}

/// El texto de la línea `line` (desde 1) de `lines`, si existe.
pub fn line_of(lines: &[String], line: u32) -> Option<&str> {
    let i = (line as usize).checked_sub(1)?;
    lines.get(i).map(String::as_str)
}

/// Las líneas de `line - radius` a `line + radius`, con su número.
pub fn context(lines: &[String], line: u32, radius: u32) -> Vec<(u32, String)> {
    let from = line.saturating_sub(radius).max(1);
    let to = line.saturating_add(radius);
    (from..=to)
        .filter_map(|n| line_of(lines, n).map(|t| (n, clip_line(t).0)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::tests::{Repo, git_in};

    /// Worktree de tarea (con su base apuntada) sobre un repositorio temporal.
    fn worktree(repo: &Repo) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let created = crate::worktrees::create(
            root.path(),
            repo.path(),
            uuid::Uuid::now_v7(),
            "Notas",
            None,
        )
        .unwrap();
        (root, created.path)
    }

    fn file<'a>(d: &'a TaskDiff, path: &str) -> &'a DiffFile {
        d.files
            .iter()
            .find(|f| f.path == path)
            .unwrap_or_else(|| panic!("sin {path}: {:?}", d.files))
    }

    #[test]
    fn task_markdown_is_limited_to_utf8_markdown_inside_the_worktree() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("docs")).unwrap();
        std::fs::write(root.path().join("docs/guía.md"), "# Sintético\n").unwrap();
        std::fs::write(outside.path().join("privado.md"), "no revelar").unwrap();
        assert_eq!(
            read_task_markdown(root.path(), "docs/guía.md").unwrap(),
            "# Sintético\n"
        );
        for path in [
            "../privado.md",
            "C:\\privado\\secreto.md",
            outside.path().join("privado.md").to_str().unwrap(),
            "docs/guía.txt",
        ] {
            assert!(read_task_markdown(root.path(), path).is_err(), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                outside.path().join("privado.md"),
                root.path().join("docs/alias.md"),
            )
            .unwrap();
            assert!(read_task_markdown(root.path(), "docs/alias.md").is_err());
        }
    }

    #[test]
    fn task_markdown_enforces_size_and_text_boundaries() {
        let root = tempfile::tempdir().unwrap();
        let exact_limit = "x".repeat(MAX_TASK_MARKDOWN_BYTES as usize);
        std::fs::write(root.path().join("limite.md"), &exact_limit).unwrap();
        assert_eq!(
            read_task_markdown(root.path(), "limite.md").unwrap().len(),
            MAX_TASK_MARKDOWN_BYTES as usize
        );

        std::fs::write(
            root.path().join("grande.md"),
            "x".repeat(MAX_TASK_MARKDOWN_BYTES as usize + 1),
        )
        .unwrap();
        assert!(
            read_task_markdown(root.path(), "grande.md")
                .unwrap_err()
                .contains("tamaño máximo")
        );

        std::fs::write(root.path().join("utf8.md"), [0xff, 0xfe]).unwrap();
        assert!(
            read_task_markdown(root.path(), "utf8.md")
                .unwrap_err()
                .contains("UTF-8")
        );
        std::fs::write(root.path().join("nul.md"), b"texto\0oculto").unwrap();
        assert!(
            read_task_markdown(root.path(), "nul.md")
                .unwrap_err()
                .contains("texto Markdown")
        );
    }

    #[test]
    fn task_markdown_save_is_atomic_and_rejects_external_changes_and_links() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("docs")).unwrap();
        let path = "docs/nota.md";
        let first = save_task_markdown(root.path(), path, "base", None).unwrap();
        assert_eq!(read_task_markdown(root.path(), path).unwrap(), "base");
        assert!(
            save_task_markdown(root.path(), path, "stale", None)
                .unwrap_err()
                .contains("conflicto")
        );
        std::fs::write(root.path().join(path), "externo").unwrap();
        assert!(
            save_task_markdown(root.path(), path, "local", Some(&first))
                .unwrap_err()
                .contains("conflicto")
        );
        let external = task_markdown_hash("externo");
        save_task_markdown(root.path(), path, "guardado", Some(&external)).unwrap();
        assert_eq!(read_task_markdown(root.path(), path).unwrap(), "guardado");
        assert!(save_task_markdown(root.path(), "../fuera.md", "x", None).is_err());
        assert!(save_task_markdown(root.path(), "nota.txt", "x", None).is_err());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("real.md"), "privado").unwrap();
            std::os::unix::fs::symlink(
                outside.path().join("real.md"),
                root.path().join("docs/alias.md"),
            )
            .unwrap();
            assert!(
                save_task_markdown(
                    root.path(),
                    "docs/alias.md",
                    "no",
                    Some(&task_markdown_hash("privado"))
                )
                .is_err()
            );
        }
        assert!(
            std::fs::read_dir(root.path().join("docs"))
                .unwrap()
                .all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn task_markdown_save_does_not_follow_parent_replaced_by_symlink() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("docs")).unwrap();
        std::fs::write(root.path().join("docs/nota.md"), "base").unwrap();
        std::fs::write(outside.path().join("nota.md"), "privado").unwrap();
        let expected = task_markdown_hash("base");

        save_task_markdown_with_parent_hook(
            root.path(),
            "docs/nota.md",
            "guardado",
            Some(&expected),
            || {
                std::fs::rename(root.path().join("docs"), root.path().join("docs-movida")).unwrap();
                std::os::unix::fs::symlink(outside.path(), root.path().join("docs")).unwrap();
            },
        )
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(outside.path().join("nota.md")).unwrap(),
            "privado"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("docs-movida/nota.md")).unwrap(),
            "guardado"
        );
    }

    #[test]
    fn reports_argument_limit_when_git_cannot_be_spawned() {
        // En Linux, un valor de entorno individual mayor que MAX_ARG_STRLEN reproduce E2BIG.
        let mut command = Command::new("true");
        command.env("OMABOT_TEST_LARGE_ENV", "x".repeat(200 * 1024));
        let error = raw_output(command.output()).unwrap_err();
        assert!(error.contains("argumentos y el entorno superan el límite del sistema"));
    }

    #[test]
    fn pathspec_batches_bound_git_argument_size() {
        // Emula muchos pathspecs largos: todos juntos superarían el límite habitual de argv.
        let stats: Vec<_> = (0..700)
            .map(|i| NumStat {
                path: format!("{i:04}-{}", "x".repeat(3900)),
                old_path: None,
                additions: 1,
                deletions: 0,
                binary: false,
            })
            .collect();
        let refs: Vec<_> = stats.iter().collect();
        let batches = pathspec_batches(&refs);
        assert!(batches.len() > 1);
        assert!(batches.iter().all(|batch| {
            batch.len() <= MAX_PATHSPEC_FILES
                && batch.iter().map(|s| s.path.len() + 1).sum::<usize>() <= MAX_PATHSPEC_BYTES
        }));
        assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), stats.len());
    }

    #[test]
    fn pathspec_batches_respect_file_count() {
        let stats: Vec<_> = (0..=MAX_PATHSPEC_FILES)
            .map(|i| NumStat {
                path: format!("f{i}.txt"),
                old_path: None,
                additions: 1,
                deletions: 0,
                binary: false,
            })
            .collect();
        let refs: Vec<_> = stats.iter().collect();
        let batches = pathspec_batches(&refs);
        assert_eq!(
            batches.iter().map(Vec::len).collect::<Vec<_>>(),
            [MAX_PATHSPEC_FILES, 1]
        );
    }

    #[test]
    fn pathspec_batches_count_both_rename_paths() {
        let stats = [
            NumStat {
                path: "a".repeat(30 * 1024),
                old_path: None,
                additions: 1,
                deletions: 0,
                binary: false,
            },
            NumStat {
                path: "b".repeat(20 * 1024),
                old_path: Some("c".repeat(20 * 1024)),
                additions: 1,
                deletions: 0,
                binary: false,
            },
        ];
        let batches = pathspec_batches(&[&stats[0], &stats[1]]);
        assert_eq!(batches.len(), 2);
        assert_eq!(pathspec_argument_bytes(batches[1][0]), 40 * 1024 + 2);
    }

    #[test]
    fn pathspec_batches_skip_an_individually_oversized_path() {
        let stats = [
            NumStat {
                path: "x".repeat(MAX_PATHSPEC_BYTES),
                old_path: None,
                additions: 1,
                deletions: 0,
                binary: false,
            },
            NumStat {
                path: "ok.txt".into(),
                old_path: None,
                additions: 1,
                deletions: 0,
                binary: false,
            },
        ];
        let batches = pathspec_batches(&[&stats[0], &stats[1]]);
        assert_eq!(
            batches.iter().flatten().copied().collect::<Vec<_>>(),
            [&stats[1]]
        );
    }

    #[test]
    fn diff_has_committed_uncommitted_untracked_and_binary_files() {
        let repo = Repo::new();
        std::fs::write(repo.path().join("app/lib.rs"), "uno\ndos\ntres\n").unwrap();
        std::fs::write(repo.path().join("viejo.txt"), "se va\n").unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base"]);
        let (_root, wt) = worktree(&repo);
        let base = git_in(&wt, &["rev-parse", "HEAD"]);

        // Confirmado: cambia una línea y borra un fichero.
        std::fs::write(wt.join("app/lib.rs"), "uno\nDOS\ntres\n").unwrap();
        git_in(&wt, &["rm", "-q", "viejo.txt"]);
        git_in(&wt, &["commit", "-qam", "cambio"]);
        // Sin confirmar: otro cambio, un fichero nuevo sin añadir y un binario.
        std::fs::write(wt.join("app/main.rs"), "fn main() {\n    hola();\n}\n").unwrap();
        std::fs::write(wt.join("nuevo.md"), "# Nuevo\n").unwrap();
        std::fs::write(wt.join("logo.bin"), [0u8, 1, 2, 0, 255]).unwrap();
        // Lo ignorado no cuenta.
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        std::fs::write(wt.join("target/debug/otra.bin"), "x").unwrap();

        let d = task_diff(&wt, uuid::Uuid::nil()).unwrap();
        assert_eq!(d.base_ref, "main");
        assert_eq!(d.base_sha, base);
        assert_eq!(d.head_sha, git_in(&wt, &["rev-parse", "HEAD"]));
        assert_eq!(d.uncommitted, 3);
        assert!(!d.truncated);
        let paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "app/lib.rs",
                "app/main.rs",
                "logo.bin",
                "nuevo.md",
                "viejo.txt"
            ]
        );

        let lib = file(&d, "app/lib.rs");
        assert_eq!(lib.status, DiffFileStatus::Modified);
        assert_eq!((lib.additions, lib.deletions), (1, 1));
        let lines = &lib.hunks[0].lines;
        assert_eq!(lines[0].kind, HunkLineKind::Context);
        assert_eq!((lines[0].old, lines[0].new), (Some(1), Some(1)));
        let del = lines.iter().find(|l| l.kind == HunkLineKind::Del).unwrap();
        assert_eq!(
            (del.old, del.new, del.text.as_str()),
            (Some(2), None, "dos")
        );
        let add = lines.iter().find(|l| l.kind == HunkLineKind::Add).unwrap();
        assert_eq!(
            (add.old, add.new, add.text.as_str()),
            (None, Some(2), "DOS")
        );

        let main = file(&d, "app/main.rs");
        assert!(main.hunks[0].lines.iter().any(|l| l.text == "    hola();"));
        assert_eq!(file(&d, "nuevo.md").status, DiffFileStatus::Added);
        assert_eq!(file(&d, "viejo.txt").status, DiffFileStatus::Deleted);
        let bin = file(&d, "logo.bin");
        assert!(bin.binary && bin.hunks.is_empty() && !bin.truncated);

        // El contenido manda: otro cambio cambia la identidad del diff.
        std::fs::write(wt.join("nuevo.md"), "# Otro\n").unwrap();
        let d2 = task_diff(&wt, uuid::Uuid::nil()).unwrap();
        assert_ne!(d.diff_id, d2.diff_id);
        assert_eq!(d.head_sha, d2.head_sha);
    }

    #[test]
    fn published_diff_ignores_dirty_worktree_and_reports_missing_head() {
        let repo = Repo::new();
        std::fs::write(repo.path().join("archivo.txt"), "base\n").unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base"]);
        let (_root, wt) = worktree(&repo);
        std::fs::write(wt.join("archivo.txt"), "publicado\n").unwrap();
        git_in(&wt, &["commit", "-qam", "publicado"]);
        let head = git_in(&wt, &["rev-parse", "HEAD"]);
        std::fs::write(wt.join("archivo.txt"), "worktree sin confirmar\n").unwrap();
        std::fs::write(wt.join("local.txt"), "solo local\n").unwrap();

        let (d, detail) = published_diff(&wt, uuid::Uuid::nil(), "main", &head).unwrap();
        assert!(!detail.clipped && detail.patch_error.is_none());
        assert_eq!(d.head_sha, head);
        assert_eq!(d.uncommitted, 0);
        assert_eq!(
            d.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["archivo.txt"]
        );
        assert!(
            d.files[0]
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .any(|line| line.text.contains("publicado"))
        );
        assert!(
            !d.files[0]
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .any(|line| line.text.contains("worktree sin confirmar"))
        );

        let error = published_diff(&wt, uuid::Uuid::nil(), "main", &"f".repeat(40)).unwrap_err();
        assert!(error.contains("no está disponible localmente"), "{error}");
    }

    #[test]
    fn local_attributes_never_hide_published_code() {
        let repo = Repo::new();
        let (_root, wt) = worktree(&repo);
        std::fs::write(wt.join("app/main.rs"), "fn main() {\n    nuevo();\n}\n").unwrap();
        git_in(&wt, &["commit", "-qam", "publicado"]);
        let head = git_in(&wt, &["rev-parse", "HEAD"]);
        // Ni en el worktree sin confirmar ni en los atributos locales del clon.
        std::fs::write(wt.join(".gitattributes"), "*.rs -diff\n").unwrap();
        let info = repo.path().join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("attributes"), "*.rs binary\n").unwrap();
        // El propio git sí los obedece: sin aislarlo, el fichero saldría como binario.
        let plain = git_in(&wt, &["diff", "--numstat", "main", &head]);
        assert!(plain.starts_with('-'), "{plain}");

        let (d, _) = published_diff(&wt, uuid::Uuid::nil(), "main", &head).unwrap();
        for d in [d, task_diff(&wt, uuid::Uuid::nil()).unwrap()] {
            let code = file(&d, "app/main.rs");
            assert!(!code.binary && !code.truncated, "{code:?}");
            assert!(
                code.hunks
                    .iter()
                    .flat_map(|h| &h.lines)
                    .any(|l| l.text.contains("nuevo();"))
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn type_and_mode_changes_keep_every_patch_in_its_file() {
        use std::os::unix::fs::PermissionsExt;
        let repo = Repo::new();
        for (name, text) in [
            ("a.txt", "uno\n"),
            ("guion.sh", "echo\n"),
            ("tipo", "viejo\n"),
            ("z.txt", "uno\n"),
        ] {
            std::fs::write(repo.path().join(name), text).unwrap();
        }
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base"]);
        let (_root, wt) = worktree(&repo);
        std::fs::write(wt.join("a.txt"), "uno\ndos\n").unwrap();
        std::fs::write(wt.join("z.txt"), "uno\ntres\n").unwrap();
        std::fs::set_permissions(wt.join("guion.sh"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::remove_file(wt.join("tipo")).unwrap();
        std::os::unix::fs::symlink("a.txt", wt.join("tipo")).unwrap();
        git_in(&wt, &["add", "."]);
        git_in(&wt, &["commit", "-qm", "cambios"]);
        let head = git_in(&wt, &["rev-parse", "HEAD"]);

        let (d, detail) = published_diff(&wt, uuid::Uuid::nil(), "main", &head).unwrap();
        assert!(!d.truncated, "{d:?}");
        let texts = |path: &str| -> Vec<(HunkLineKind, String)> {
            file(&d, path)
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind != HunkLineKind::Context)
                .map(|l| (l.kind, l.text.clone()))
                .collect()
        };
        assert_eq!(texts("a.txt"), [(HunkLineKind::Add, "dos".to_owned())]);
        assert_eq!(texts("z.txt"), [(HunkLineKind::Add, "tres".to_owned())]);
        assert_eq!(
            texts("tipo"),
            [
                (HunkLineKind::Del, "viejo".to_owned()),
                (HunkLineKind::Add, "a.txt".to_owned())
            ]
        );
        assert_eq!(file(&d, "tipo").status, DiffFileStatus::Modified);
        let modes: Vec<_> = d
            .files
            .iter()
            .zip(&detail.modes)
            .filter_map(|(f, m)| Some((f.path.as_str(), m.as_deref()?)))
            .collect();
        assert_eq!(
            modes,
            [
                ("guion.sh", "permisos 644 → 755"),
                ("tipo", "pasa de fichero a enlace simbólico")
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn published_diff_keeps_symlink_target_when_replacing_binary() {
        let repo = Repo::new();
        std::fs::write(repo.path().join("artefacto"), [0, 1, 2, 255]).unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base binaria"]);
        let (_root, wt) = worktree(&repo);
        std::fs::remove_file(wt.join("artefacto")).unwrap();
        std::os::unix::fs::symlink("recursos/actual.bin", wt.join("artefacto")).unwrap();
        git_in(&wt, &["add", "."]);
        git_in(&wt, &["commit", "-qm", "cambia a enlace"]);
        let head = git_in(&wt, &["rev-parse", "HEAD"]);

        let (diff, detail) = published_diff(&wt, uuid::Uuid::nil(), "main", &head).unwrap();
        let index = diff
            .files
            .iter()
            .position(|file| file.path == "artefacto")
            .unwrap();
        assert!(diff.files[index].binary, "{:?}", diff.files[index]);
        assert_eq!(
            detail.link_targets[index]
                .as_ref()
                .and_then(|target| target.as_ref().ok())
                .map(String::as_str),
            Some("recursos/actual.bin")
        );
    }

    #[test]
    fn oversized_link_target_is_rejected_before_reading_the_blob() {
        let repo = Repo::new();
        std::fs::write(repo.path().join("destino"), vec![b'x'; 2 * 1024 * 1024]).unwrap();
        let oid = git_in(repo.path(), &["hash-object", "-w", "destino"]);
        let isolated = plain_repo(&oid).unwrap();
        let objects = repo.path().join(".git/objects");
        let error = read_link_target(isolated.path(), &objects, &oid).unwrap_err();
        assert!(error.contains("supera 4096 bytes"), "{error}");
    }

    #[test]
    fn link_target_size_limit_allows_4096_and_rejects_4097_bytes() {
        let repo = Repo::new();
        for size in [4096, 4097] {
            let path = repo.path().join(format!("destino-{size}"));
            std::fs::write(&path, vec![b'x'; size]).unwrap();
            let oid = git_in(
                repo.path(),
                &[
                    "hash-object",
                    "-w",
                    path.file_name().unwrap().to_str().unwrap(),
                ],
            );
            let isolated = plain_repo(&oid).unwrap();
            let objects = repo.path().join(".git/objects");
            let result = read_link_target(isolated.path(), &objects, &oid);
            if size == 4096 {
                assert_eq!(result.unwrap().len(), size);
            } else {
                assert!(result.unwrap_err().contains("supera 4096 bytes"));
            }
        }
    }

    #[test]
    fn link_target_query_limit_allows_32_and_marks_the_33rd_omitted() {
        let changes: Vec<_> = (0..35)
            .map(|index| RawChange {
                old_mode: if index == 1 { "100644" } else { "120000" }.into(),
                new_mode: if index == 0 { "100644" } else { "120000" }.into(),
                new_oid: format!("oid-{index}"),
                type_changed: true,
            })
            .collect();
        let stats: Vec<_> = (0..35)
            .map(|index| NumStat {
                path: format!("path-{index}"),
                old_path: None,
                additions: 0,
                deletions: 0,
                binary: index != 1,
            })
            .collect();
        let mut calls = 0;
        let targets = collect_link_targets(&changes, &stats, |_| {
            calls += 1;
            if calls == 1 {
                Err("fallo simulado".into())
            } else {
                Ok("destino".into())
            }
        });

        assert_eq!(calls, 32);
        assert_eq!(targets[0], None, "el fichero normal no consume intento");
        assert_eq!(targets[1], None, "el enlace no binario no consume intento");
        assert!(matches!(targets[2].as_ref(), Some(Err(error)) if error == "fallo simulado"));
        assert!(
            targets[3..34]
                .iter()
                .all(|target| matches!(target, Some(Ok(_))))
        );
        assert!(matches!(
            targets[34].as_ref(),
            Some(Err(error)) if error.contains("32 enlaces binarios")
        ));
    }

    #[test]
    fn missing_link_target_object_returns_a_diagnostic() {
        let repo = Repo::new();
        let oid = "f".repeat(40);
        let isolated = plain_repo(&oid).unwrap();
        let objects = repo.path().join(".git/objects");
        let error = read_link_target(isolated.path(), &objects, &oid).unwrap_err();
        assert!(error.contains("git falló"), "{error}");
    }

    #[test]
    fn published_diff_marks_misaligned_sections_as_git_failure() {
        let repo = Repo::new();
        std::fs::write(repo.path().join("archivo"), "uno\ndos\n").unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base"]);
        let (_root, wt) = worktree(&repo);
        std::fs::write(wt.join("archivo"), "uno\ntres\n").unwrap();
        git_in(&wt, &["add", "."]);
        git_in(&wt, &["commit", "-qm", "cambio"]);
        let head = git_in(&wt, &["rev-parse", "HEAD"]);
        MISALIGNED_PATCHES.lock().unwrap().push(head.clone());

        let (diff, detail) = published_diff(&wt, uuid::Uuid::nil(), "main", &head).unwrap();
        assert!(
            detail
                .patch_error
                .as_deref()
                .is_some_and(|error| error.contains("secciones"))
        );
        assert!(diff.files[0].truncated && diff.files[0].hunks.is_empty());
        MISALIGNED_PATCHES
            .lock()
            .unwrap()
            .retain(|value| value != &head);
    }

    #[test]
    fn raw_changes_skip_the_paths_even_if_they_look_like_entries() {
        let raw = b":100644 100644 a b R090\0:viejo\0:nuevo\0:000000 100755 0 c A\0x\0\
            :100644 120000 d e T\0y\0:100755 000000 f 0 D\0z\0";
        let changes = parse_raw(raw);
        assert_eq!(changes.len(), 4);
        assert_eq!(
            changes.iter().map(|c| c.type_changed).collect::<Vec<_>>(),
            [false, false, true, false]
        );
        assert_eq!(
            changes.iter().map(mode_note).collect::<Vec<_>>(),
            [
                None,
                Some("ejecutable: 755".to_owned()),
                Some("pasa de fichero a enlace simbólico".to_owned()),
                None
            ]
        );
    }

    #[test]
    fn published_diff_preserves_renamed_file_status() {
        let repo = Repo::new();
        std::fs::write(
            repo.path().join("anterior.txt"),
            "uno\ndos\ntres\ncuatro\ncinco\nseis\nsiete\nocho\n",
        )
        .unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base"]);
        let (_root, wt) = worktree(&repo);
        git_in(&wt, &["mv", "anterior.txt", "nuevo.txt"]);
        std::fs::write(
            wt.join("nuevo.txt"),
            "uno\ndos\ntres\ncuatro\ncinco\nseis\nsiete\nnuevo contenido\n",
        )
        .unwrap();
        let large: String = (0..MAX_DIFF_LINES + 1)
            .map(|line| format!("línea {line}\n"))
            .collect();
        std::fs::write(wt.join("a-grande.txt"), large).unwrap();
        git_in(&wt, &["add", "."]);
        git_in(&wt, &["commit", "-qm", "renombra"]);
        let head = git_in(&wt, &["rev-parse", "HEAD"]);

        let (diff, _) = published_diff(&wt, uuid::Uuid::nil(), "main", &head).unwrap();
        let renamed = file(&diff, "nuevo.txt");
        assert_eq!(renamed.status, DiffFileStatus::Renamed);
        assert_eq!(renamed.old_path.as_deref(), Some("anterior.txt"));
        assert!(renamed.hunks.iter().flat_map(|h| &h.lines).any(|line| {
            line.kind == HunkLineKind::Add && line.text.contains("nuevo contenido")
        }));
        assert!(
            renamed
                .hunks
                .iter()
                .flat_map(|h| &h.lines)
                .any(|line| { line.kind == HunkLineKind::Del && line.text.contains("ocho") })
        );
    }

    #[test]
    fn stale_local_base_does_not_leak_upstream_changes() {
        // La `main` local de la copia principal se queda atrás; `origin/main` lleva un commit
        // ajeno y la tarea sale de `origin/main`. El diff solo debe tener lo de la tarea.
        let repo = Repo::new();
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "-q", "--bare"]);
        let url = remote.path().to_str().unwrap();
        git_in(repo.path(), &["remote", "add", "origin", url]);
        git_in(repo.path(), &["push", "-q", "origin", "main"]);
        let stale = git_in(repo.path(), &["rev-parse", "main"]);
        git_in(repo.path(), &["checkout", "-q", "-b", "otro"]);
        std::fs::write(repo.path().join("ajeno.txt"), "de otro PR\n").unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "otro PR"]);
        git_in(repo.path(), &["push", "-q", "origin", "otro:main"]);
        git_in(repo.path(), &["checkout", "-q", "main"]);
        git_in(repo.path(), &["fetch", "-q", "origin"]);
        let upstream = git_in(repo.path(), &["rev-parse", "origin/main"]);
        assert_eq!(git_in(repo.path(), &["rev-parse", "main"]), stale);

        let root = tempfile::tempdir().unwrap();
        let wt = crate::worktrees::create(
            root.path(),
            repo.path(),
            uuid::Uuid::now_v7(),
            "Notas",
            Some("origin/main"),
        )
        .unwrap()
        .path;
        std::fs::write(wt.join("mio.txt"), "de la tarea\n").unwrap();
        git_in(&wt, &["add", "."]);
        git_in(&wt, &["commit", "-qm", "tarea"]);

        // Antes se probaba primero la `main` local: su merge-base es el commit atrasado y el
        // diff incluía `ajeno.txt`.
        assert_eq!(
            merge_base_with(&wt, "main").as_deref(),
            Some(stale.as_str())
        );
        let d = task_diff(&wt, uuid::Uuid::nil()).unwrap();
        assert_eq!(
            (d.base_ref.as_str(), d.base_sha.as_str()),
            ("origin/main", upstream.as_str())
        );
        let paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["mio.txt"]);

        // Si la `main` local lleva un commit sin publicar y la rama lo contiene, sigue mandando
        // `origin/main`: la forja compara el PR con ella y también cuenta ese fichero.
        git_in(repo.path(), &["merge", "-q", "--ff-only", "origin/main"]);
        std::fs::write(repo.path().join("local.txt"), "sin publicar\n").unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "local"]);
        git_in(&wt, &["merge", "-q", "--no-edit", "main"]);
        let d = task_diff(&wt, uuid::Uuid::nil()).unwrap();
        assert_eq!(
            (d.base_ref.as_str(), d.base_sha.as_str()),
            ("origin/main", upstream.as_str())
        );
        let mut paths: Vec<&str> = d.files.iter().map(|f| f.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["local.txt", "mio.txt"]);
        let forge = git_in(&wt, &["diff", "--name-only", "origin/main...HEAD"]);
        let mut forge: Vec<&str> = forge.lines().collect();
        forge.sort_unstable();
        assert_eq!(paths, forge);
    }

    #[test]
    fn unrelated_remote_base_fails_closed() {
        // Sin `origin/main`, la base local vale.
        let repo = Repo::new();
        let (_root, wt) = worktree(&repo);
        let local = git_in(repo.path(), &["rev-parse", "main"]);
        let (base_ref, base_sha) = resolve_base(&wt).unwrap();
        assert_eq!(
            (base_ref.as_str(), base_sha.as_str()),
            ("main", local.as_str())
        );

        // `origin/main` existe pero no comparte historia con la tarea: error, no la local.
        let remote = tempfile::tempdir().unwrap();
        git_in(remote.path(), &["init", "-q", "--bare"]);
        let url = remote.path().to_str().unwrap();
        git_in(repo.path(), &["remote", "add", "origin", url]);
        git_in(repo.path(), &["checkout", "-q", "--orphan", "ajena"]);
        git_in(repo.path(), &["commit", "-qm", "otra historia"]);
        git_in(repo.path(), &["push", "-q", "origin", "ajena:main"]);
        git_in(repo.path(), &["checkout", "-q", "main"]);
        git_in(repo.path(), &["fetch", "-q", "origin"]);
        assert_eq!(
            merge_base_with(&wt, "main").as_deref(),
            Some(local.as_str())
        );
        assert_eq!(merge_base_with(&wt, "origin/main"), None);
        let err = resolve_base(&wt).unwrap_err();
        assert!(err.contains("origin/main"), "{err}");
        assert!(task_diff(&wt, uuid::Uuid::nil()).is_err());
    }

    #[test]
    fn big_diffs_are_capped_and_renames_detected() {
        let repo = Repo::new();
        let body: String = (1..=40).map(|i| format!("línea {i}\n")).collect();
        std::fs::write(repo.path().join("antes.txt"), &body).unwrap();
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-qm", "base"]);
        let (_root, wt) = worktree(&repo);
        git_in(&wt, &["mv", "antes.txt", "despues.txt"]);
        // El parche descartado supera 128 KiB y contiene tabuladores, pero no es una ruta.
        let huge = "uno\tdos\ttres\n".repeat(MAX_DIFF_LINES + 10);
        std::fs::write(wt.join("enorme.txt"), huge).unwrap();
        std::fs::write(wt.join("zeta.txt"), "pequeño\n").unwrap();
        let d = task_diff(&wt, uuid::Uuid::nil()).unwrap();
        assert!(d.truncated);
        assert_eq!(d.files.len(), 3);
        let big = file(&d, "enorme.txt");
        assert!(big.truncated && big.hunks.is_empty());
        assert_eq!(big.additions as usize, MAX_DIFF_LINES + 10);
        // Lo que cabe sigue con sus trozos.
        let small = file(&d, "zeta.txt");
        assert!(!small.truncated && small.hunks.len() == 1, "{small:?}");
        let moved = file(&d, "despues.txt");
        assert_eq!(moved.status, DiffFileStatus::Renamed);
        assert_eq!(moved.old_path.as_deref(), Some("antes.txt"));
    }

    #[test]
    fn file_lines_by_side_and_no_escape() {
        let repo = Repo::new();
        let (_root, wt) = worktree(&repo);
        let (_, base) = resolve_base(&wt).unwrap();
        std::fs::write(wt.join("app/main.rs"), "fn main() {\n    adiós();\n}\n").unwrap();
        let new = file_lines(&wt, &base, "app/main.rs", DiffSide::New)
            .unwrap()
            .unwrap();
        assert_eq!(line_of(&new, 2), Some("    adiós();"));
        assert_eq!(line_of(&new, 0), None);
        assert_eq!(line_of(&new, 4), None);
        let old = file_lines(&wt, &base, "app/main.rs", DiffSide::Old)
            .unwrap()
            .unwrap();
        assert_eq!(old, vec!["fn main() {}"]);
        assert_eq!(
            context(&new, 1, 2),
            vec![
                (1, "fn main() {".to_owned()),
                (2, "    adiós();".to_owned()),
                (3, "}".to_owned())
            ]
        );
        assert!(
            file_lines(&wt, &base, "no-existe.rs", DiffSide::New)
                .unwrap()
                .is_none()
        );
        assert!(
            file_lines(&wt, &base, "no-existe.rs", DiffSide::Old)
                .unwrap()
                .is_none()
        );
        for bad in ["../fuera", "/etc/passwd", ""] {
            assert!(file_lines(&wt, &base, bad, DiffSide::New).is_err(), "{bad}");
        }
        // Un enlace que sale del worktree no se lee.
        std::os::unix::fs::symlink("/etc/hostname", wt.join("enlace")).unwrap();
        assert!(
            file_lines(&wt, &base, "enlace", DiffSide::New)
                .unwrap()
                .is_none()
        );
        std::fs::write(wt.join("b.bin"), [1u8, 0, 2]).unwrap();
        assert!(file_lines(&wt, &base, "b.bin", DiffSide::New).is_err());
    }

    #[test]
    fn numstat_and_hunk_headers() {
        let raw = b"1\t2\ta.rs\0-\t-\tlogo.png\x000\t0\t\0viejo.rs\0nuevo.rs\0";
        let s = parse_numstat(raw);
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].additions, s[0].deletions), (1, 2));
        assert!(s[1].binary);
        assert_eq!(s[2].path, "nuevo.rs");
        assert_eq!(s[2].old_path.as_deref(), Some("viejo.rs"));
        assert_eq!(hunk_starts("@@ -1,3 +1,4 @@ fn main"), Some((1, 1)));
        assert_eq!(hunk_starts("@@ -0,0 +1 @@"), Some((0, 1)));
        assert_eq!(hunk_starts("@@ roto"), None);
    }
}
