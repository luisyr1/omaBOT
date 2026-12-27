//! Catálogo cerrado de entradas que podemos verificar sin ejecutar la petición.
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::floor::FloorCtx;

#[derive(Clone, Debug)]
pub(crate) struct AutomaticAction {
    paths: Vec<CheckedPath>,
    pub(crate) use_judge: bool,
    git: Option<GitRead>,
    pub(crate) reason: &'static str,
}

#[derive(Clone, Debug)]
struct CheckedPath {
    original: PathBuf,
    resolved: PathBuf,
    kind: PathKind,
}

#[derive(Clone, Copy, Debug)]
enum PathKind {
    File,
    TaskFile,
    Item,
    Directory,
    Listed,
    Tree,
    Write,
    SourceWrite,
    ProjectFile,
    ProjectTree,
}

impl PathKind {
    fn is_sensitive(self, original: &Path, resolved: &Path, ctx: &FloorCtx) -> bool {
        match self {
            Self::SourceWrite => ctx.protects_source_edit(original, resolved),
            Self::ProjectFile | Self::ProjectTree => {
                ctx.protects_source_edit(original, resolved)
                    || [original, resolved]
                        .into_iter()
                        .any(secret_name_outside_code)
            }
            _ => ctx.protects_automatic_read(original, resolved),
        }
    }
}

/// Nombres de credencial en cualquier componente de una lectura del proyecto. La única
/// excepción es un fichero `.rs` (`tokens.rs` es código): los guiones, la documentación y los
/// demás lenguajes se usan también para guardar valores. No depende de la excepción de edición.
fn secret_name_outside_code(path: &Path) -> bool {
    let code = path.extension().is_some_and(|ext| ext == "rs");
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        if code && components.peek().is_none() {
            continue;
        }
        let name = component.as_os_str().to_string_lossy().to_lowercase();
        if name.contains("token")
            || name.contains("credential")
            || crate::hub::approvals::mentions_secrets(&name)
        {
            return true;
        }
    }
    false
}

/// Carpeta configurada del bot o del canal que el turno solo puede leer (#656), con la
/// identidad del directorio que había al empezar.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectRoot {
    path: PathBuf,
    id: (u64, u64),
}

impl ProjectRoot {
    /// `path`, ya canónica.
    pub(crate) fn new(path: PathBuf) -> Option<Self> {
        let id = Self::id(&path)?;
        Some(Self { path, id })
    }

    fn id(path: &Path) -> Option<(u64, u64)> {
        let metadata = fs::symlink_metadata(path).ok()?;
        metadata
            .is_dir()
            .then_some((metadata.dev(), metadata.ino()))
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// ¿Sigue siendo el mismo directorio, sin enlaces nuevos por el camino?
    fn unchanged(&self) -> bool {
        self.path.canonicalize().is_ok_and(|p| p == self.path)
            && Self::id(&self.path) == Some(self.id)
    }
}

/// Si es una consulta de solo lectura dentro de `root` (#656), la petición con la ruta ya
/// resuelta, que es la que se comprobó. Todo lo dudoso devuelve `None`, y entonces se pregunta:
/// enlaces que salen, secretos, rutas protegidas, otros repositorios y los datos del daemon,
/// también si una búsqueda llegaría a ellos recorriendo carpetas.
///
/// No confina la apertura: la hace el motor después, y otro proceso puede cambiar el sistema de
/// ficheros entre medias. Es el mismo límite del modo automático (`docs/invariantes.md`).
pub(super) fn project_read(
    tool: &str,
    input: &Value,
    root: &ProjectRoot,
    ctx: &FloorCtx,
) -> Option<Value> {
    let fields = input.as_object()?;
    let raw = |k: &str| fields.get(k)?.as_str();
    let (key, allowed): (_, &[&str]) = match tool {
        "Read" => (
            "file_path",
            &["file_path", "limit", "offset", "pages", "description"],
        ),
        "Glob" if local_glob(raw("pattern")?) => ("path", &["path", "pattern"]),
        "Grep" => (
            "path",
            &[
                "path",
                "pattern",
                "glob",
                "type",
                "output_mode",
                "-i",
                "-n",
                "-o",
                "-A",
                "-B",
                "-C",
                "context",
                "multiline",
                "head_limit",
                "offset",
            ],
        ),
        _ => return None,
    };
    if !fields.keys().all(|k| allowed.contains(&k.as_str())) || !root.unchanged() {
        return None;
    }
    let path = raw(key)?;
    let dir = root.path();
    let resolved = Path::new(path).canonicalize().ok()?;
    // Antes de recorrer nada: la raíz entera contiene `data/` y no se explora.
    let overlaps_data = [&ctx.data_dir, &ctx.socket]
        .into_iter()
        .flatten()
        .filter_map(|p| p.canonicalize().ok().or_else(|| missing_path(p)))
        .filter_map(|p| Some(dir.join(p.strip_prefix(dir).ok()?.components().next()?)))
        .chain([dir.join("data")].into_iter().filter(|p| p.exists()))
        .any(|p| resolved.starts_with(&p) || p.starts_with(&resolved));
    if !resolved.starts_with(dir)
        || overlaps_data
        || resolved
            .ancestors()
            .take_while(|p| *p != dir)
            .any(|p| p.join(".git").exists())
    {
        return None;
    }
    let kind = if tool == "Read" || resolved.is_file() {
        PathKind::ProjectFile
    } else {
        PathKind::ProjectTree
    };
    // Tras recorrer el árbol, la ruta y la raíz tienen que seguir siendo las mismas.
    if CheckedPath::new(path, kind, ctx)?.resolved != resolved || !root.unchanged() {
        return None;
    }
    let mut input = input.clone();
    input[key] = Value::String(resolved.to_str()?.to_owned());
    Some(input)
}

impl AutomaticAction {
    pub(crate) fn from_request(tool: &str, input: &Value, ctx: &FloorCtx) -> Option<Self> {
        let fields = input.as_object()?;
        let only = |allowed: &[&str]| fields.keys().all(|k| allowed.contains(&k.as_str()));
        let raw = |k: &str| fields.get(k)?.as_str();
        let text = |k: &str| raw(k).is_some_and(|s| !s.is_empty() && s.len() <= 4096);
        let optional_text = |k: &str| !fields.contains_key(k) || text(k);
        let size = |k: &str| {
            fields
                .get(k)
                .is_none_or(|v| v.as_u64().is_some_and(|n| (1..=100_000).contains(&n)))
        };
        let single = |key, kind, use_judge, reason| {
            Some(Self {
                paths: vec![CheckedPath::new(raw(key)?, kind, ctx)?],
                use_judge,
                git: None,
                reason,
            })
        };
        match tool {
            "Read"
                if only(&["file_path", "limit", "offset", "description"])
                    && size("limit")
                    && size("offset")
                    && optional_text("description") =>
            {
                single(
                    "file_path",
                    PathKind::File,
                    fields.len() > 1,
                    "lectura de fichero no sensible",
                )
            }
            "NotebookRead" if only(&["notebook_path"]) => single(
                "notebook_path",
                PathKind::File,
                true,
                "consulta local de cuaderno",
            ),
            "LS" if only(&["path"]) => single(
                "path",
                PathKind::Directory,
                false,
                "listado local no sensible",
            ),
            "Glob" if only(&["path", "pattern"]) && raw("pattern").is_some_and(local_glob) => {
                single(
                    "path",
                    PathKind::Tree,
                    false,
                    "búsqueda de nombres en árbol no sensible",
                )
            }
            "Grep"
                if only(&[
                    "path",
                    "pattern",
                    "glob",
                    "type",
                    "output_mode",
                    "-i",
                    "-n",
                    "head_limit",
                    "offset",
                ]) && text("pattern")
                    && fields
                        .get("glob")
                        .is_none_or(|v| v.as_str().is_some_and(local_glob))
                    && fields.get("type").is_none_or(|v| {
                        v.as_str().is_some_and(|s| {
                            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric())
                        })
                    })
                    && fields.get("output_mode").is_none_or(|v| {
                        matches!(v.as_str(), Some("content" | "files_with_matches" | "count"))
                    })
                    && ["-i", "-n"]
                        .iter()
                        .all(|k| fields.get(*k).is_none_or(Value::is_boolean))
                    && size("head_limit")
                    && size("offset") =>
            {
                let key = "path";
                let path = raw(key)?;
                let kind = if Path::new(path).is_file() {
                    PathKind::File
                } else {
                    PathKind::Tree
                };
                single(key, kind, false, "búsqueda de texto local no sensible")
            }
            "Write" if only(&["file_path", "content"]) && raw("content").is_some() => single(
                "file_path",
                PathKind::Write,
                false,
                "escritura dentro del espacio del bot",
            ),
            "Edit"
                if only(&["file_path", "old_string", "new_string", "replace_all"])
                    && text("old_string")
                    && raw("new_string").is_some()
                    && fields.get("replace_all").is_none_or(Value::is_boolean) =>
            {
                single(
                    "file_path",
                    PathKind::Write,
                    false,
                    "edición dentro del espacio del bot",
                )
            }
            "MultiEdit"
                if only(&["file_path", "edits"])
                    && fields
                        .get("edits")
                        .and_then(Value::as_array)
                        .is_some_and(|edits| !edits.is_empty() && edits.iter().all(valid_edit)) =>
            {
                single(
                    "file_path",
                    PathKind::Write,
                    false,
                    "edición múltiple dentro del espacio del bot",
                )
            }
            "NotebookEdit"
                if only(&[
                    "notebook_path",
                    "new_source",
                    "cell_id",
                    "cell_type",
                    "edit_mode",
                ]) && raw("new_source").is_some()
                    && optional_text("cell_id")
                    && fields
                        .get("cell_type")
                        .is_none_or(|v| matches!(v.as_str(), Some("code" | "markdown")))
                    && fields.get("edit_mode").is_none_or(|v| {
                        matches!(v.as_str(), Some("replace" | "insert" | "delete"))
                    }) =>
            {
                single(
                    "notebook_path",
                    PathKind::Write,
                    false,
                    "edición de cuaderno dentro del espacio del bot",
                )
            }
            "Bash" if valid_bash_input(fields, 120_000) => {
                let (base, command) = read_command_prefix(raw("command")?, ctx)?;
                Some(Self {
                    paths: simple_read_command(command, base, ctx)?,
                    use_judge: false,
                    git: None,
                    reason: "orden literal de solo lectura",
                })
            }
            _ => None,
        }
    }

    /// Las consultas Git sin contenido requieren poder sustituir la orden.
    pub(crate) fn task_git(input: &Value, ctx: &FloorCtx, task_root: &Path) -> Option<Self> {
        let fields = input.as_object()?;
        if !valid_bash_input(fields, 120_000) {
            return None;
        }
        let (base, command) = read_command_prefix(fields.get("command")?.as_str()?, ctx)?;
        if command.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return None;
        }
        let mut words = command.split_ascii_whitespace();
        let program = words.next()?;
        let sub = words.next()?;
        if !matches!(program, "git" | "/usr/bin/git" | "/bin/git")
            || !matches!(sub, "status" | "log")
            || words.next().is_some()
        {
            return None;
        }
        let root = CheckedPath::new(task_root.to_str()?, PathKind::Item, ctx)?;
        let dir = base.unwrap_or(task_root);
        let path = CheckedPath::new(dir.to_str()?, PathKind::Item, ctx)?;
        if !path.resolved.starts_with(&root.resolved) {
            return None;
        }
        let command = crate::safegit::engine_read_command(&path.resolved, &root.resolved, sub)?;
        Some(Self {
            git: Some(GitRead {
                command,
                sub: sub.to_owned(),
            }),
            paths: vec![path, root],
            use_judge: false,
            reason: "consulta de Git sin extensiones, filtros ni descargas",
        })
    }

    pub(crate) fn updated_input(&self, mut input: Value) -> Value {
        if let Some(git) = &self.git {
            input["command"] = Value::String(git.command.clone());
        }
        input
    }

    /// Cada ruta que tocaría, como se pidió y ya resuelta.
    pub(super) fn targets(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.paths
            .iter()
            .map(|p| (p.original.as_path(), p.resolved.as_path()))
    }

    pub(crate) fn still_safe(&self, ctx: &FloorCtx) -> bool {
        self.paths
            .iter()
            .all(|p| checked_path(&p.original, p.kind, ctx).as_ref() == Some(&p.resolved))
            && self.git.as_ref().is_none_or(|git| {
                let [dir, root] = self.paths.as_slice() else {
                    return false;
                };
                crate::safegit::engine_read_command(&dir.resolved, &root.resolved, &git.sub)
                    .as_ref()
                    == Some(&git.command)
            })
    }

    pub(crate) fn is_task_edit(&self, ctx: &FloorCtx) -> bool {
        matches!(&self.paths[..], [path]
            if matches!(path.kind, PathKind::Write)
                && path.original.to_str().is_some_and(|p| worktree_edit(p, ctx)))
    }
}

#[derive(Clone, Debug)]
struct GitRead {
    command: String,
    sub: String,
}

pub(super) fn valid_bash_input(fields: &serde_json::Map<String, Value>, max_timeout: u64) -> bool {
    fields.keys().all(|k| {
        matches!(
            k.as_str(),
            "command"
                | "description"
                | "timeout"
                | "run_in_background"
                | "dangerouslyDisableSandbox"
        )
    }) && fields
        .get("description")
        .is_none_or(|v| v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 4096))
        && fields
            .get("timeout")
            .is_none_or(|v| v.as_u64().is_some_and(|n| (1..=max_timeout).contains(&n)))
        && ["run_in_background", "dangerouslyDisableSandbox"]
            .iter()
            .all(|k| fields.get(*k).is_none_or(|v| v.as_bool() == Some(false)))
}

/// Para reglas del puente, no para el catálogo automático. Conserva todas las
/// comprobaciones de confinamiento al distinguir un nombre de código de un secreto.
pub(super) fn worktree_edit(path: &str, ctx: &FloorCtx) -> bool {
    let Some(root) = ctx.task_worktree.as_deref() else {
        return false;
    };
    Path::new(path)
        .strip_prefix(root)
        .is_ok_and(|rel| !rel.as_os_str().is_empty())
        && CheckedPath::new(path, PathKind::SourceWrite, ctx).is_some()
}

fn valid_edit(value: &Value) -> bool {
    value.as_object().is_some_and(|v| {
        v.keys()
            .all(|k| matches!(k.as_str(), "old_string" | "new_string" | "replace_all"))
            && v.get("old_string")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            && v.get("new_string").is_some_and(Value::is_string)
            && v.get("replace_all").is_none_or(Value::is_boolean)
    })
}

fn local_glob(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 300
        && !s.starts_with('/')
        && !s.split('/').any(|p| matches!(p, "." | ".." | ""))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-*?".contains(&b))
}

impl CheckedPath {
    fn new(raw: &str, kind: PathKind, ctx: &FloorCtx) -> Option<Self> {
        let path = Path::new(raw);
        // La shell del motor puede cambiar su cwd durante el turno. No se adivina.
        if !path.is_absolute()
            || raw.trim() != raw
            || raw.chars().any(char::is_control)
            || path.components().any(|c| matches!(c, Component::ParentDir))
        {
            return None;
        }
        let resolved = checked_path(path, kind, ctx)?;
        Some(Self {
            original: path.to_owned(),
            resolved,
            kind,
        })
    }
}

fn checked_path(path: &Path, kind: PathKind, ctx: &FloorCtx) -> Option<PathBuf> {
    let resolved = match (path.canonicalize(), kind) {
        (Ok(resolved), _) => resolved,
        (Err(_), PathKind::Write | PathKind::SourceWrite)
            if fs::symlink_metadata(path)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            missing_path(path)?
        }
        _ => return None,
    };
    if kind.is_sensitive(path, &resolved, ctx) {
        return None;
    }
    let metadata = resolved.metadata();
    let regular = |m: &fs::Metadata| m.is_file() && m.nlink() == 1;
    match kind {
        PathKind::File | PathKind::ProjectFile if !metadata.as_ref().is_ok_and(regular) => {
            return None;
        }
        PathKind::TaskFile => {
            let task = ctx.task_worktree.as_ref()?;
            let root = task.canonicalize().ok()?;
            let relative = path
                .strip_prefix(task)
                .or_else(|_| path.strip_prefix(&root))
                .ok()?;
            if !resolved.starts_with(&root)
                || !metadata.as_ref().is_ok_and(regular)
                || !crate::floor::symlink_free(&root, relative)
            {
                return None;
            }
        }
        PathKind::Item if !metadata.as_ref().is_ok_and(|m| regular(m) || m.is_dir()) => {
            return None;
        }
        PathKind::Listed if metadata.as_ref().is_ok_and(regular) => {}
        PathKind::Directory | PathKind::Listed | PathKind::Tree | PathKind::ProjectTree => {
            if !metadata.as_ref().is_ok_and(|m| m.is_dir())
                || !safe_listing(path, &resolved, kind, ctx)
            {
                return None;
            }
        }
        PathKind::Write | PathKind::SourceWrite => {
            let cwd = ctx.cwd.as_ref()?;
            let root = cwd.canonicalize().ok()?;
            let relative = path
                .strip_prefix(cwd)
                .or_else(|_| path.strip_prefix(&root))
                .ok()?;
            // En desarrollo, la copia principal contiene el directorio de datos y su
            // worktree. Solo un worktree de tarea verificado por el hub separa ambos.
            let managed = ctx.task_worktree.as_deref() == Some(cwd.as_path());
            if !crate::floor::symlink_free(&root, relative)
                || !resolved.starts_with(&root)
                || resolved == root
                || ctx.checkouts.iter().any(|p| {
                    resolved.starts_with(p) && !(managed && root != *p && root.starts_with(p))
                })
                || [path, resolved.as_path()].into_iter().any(|p| {
                    p.components().any(|c| {
                        matches!(
                            c.as_os_str()
                                .to_str()
                                .map(str::to_ascii_lowercase)
                                .as_deref(),
                            Some(
                                ".claude"
                                    | ".claude.json"
                                    | ".codex"
                                    | ".grok"
                                    | ".gemini"
                                    | ".mcp.json"
                            )
                        )
                    })
                })
                || !match metadata {
                    Ok(ref m) => regular(m),
                    Err(ref e) => e.kind() == std::io::ErrorKind::NotFound,
                }
            {
                return None;
            }
        }
        _ => {}
    }
    Some(resolved)
}

/// Resuelve el prefijo existente más largo, sin reinterpretar enlaces rotos.
fn missing_path(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut suffix = Vec::new();
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => {
                let mut resolved = existing.canonicalize().ok()?;
                if !resolved.is_dir() {
                    return None;
                }
                resolved.extend(suffix.into_iter().rev());
                return Some(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                suffix.push(existing.file_name()?);
                existing = existing.parent()?;
            }
            Err(_) => return None,
        }
    }
}

/// Una raíz pública no basta: Glob/Grep/find pueden alcanzar hijos sensibles.
/// Limita el coste, no sigue enlaces de descendientes y pregunta si no puede acotar el árbol.
fn safe_listing(path: &Path, resolved: &Path, kind: PathKind, ctx: &FloorCtx) -> bool {
    let recursive = matches!(kind, PathKind::Tree | PathKind::ProjectTree);
    let mut remaining = 4096usize;
    let mut pending = vec![(path.to_owned(), resolved.to_owned())];
    while let Some((original, resolved)) = pending.pop() {
        let Ok(entries) = fs::read_dir(resolved) else {
            return false;
        };
        for entry in entries {
            if remaining == 0 {
                return false;
            }
            remaining -= 1;
            let Ok(entry) = entry else { return false };
            let Ok(ty) = entry.file_type() else {
                return false;
            };
            let original = original.join(entry.file_name());
            let actual = entry.path();
            if ty.is_symlink()
                || kind.is_sensitive(&original, &actual, ctx)
                || ty.is_file() && !entry.metadata().is_ok_and(|m| m.nlink() == 1)
                || !ty.is_file() && !ty.is_dir()
            {
                return false;
            }
            if ty.is_dir() && recursive {
                pending.push((original, actual));
            }
        }
    }
    true
}

/// Un solo `cd` absoluto al principio. No se supone el directorio real de la shell.
fn read_command_prefix<'a>(raw: &'a str, ctx: &FloorCtx) -> Option<(Option<&'a Path>, &'a str)> {
    if raw.len() > 4096 {
        return None;
    }
    let Some((prefix, command)) = raw.split_once("&&") else {
        return Some((None, raw));
    };
    let prefix = prefix.trim_matches([' ', '\t']);
    let mut parts = prefix.splitn(2, [' ', '\t']);
    if parts.next()? != "cd" {
        return None;
    }
    let literal = parts.next()?.trim_start_matches([' ', '\t']);
    let literal = literal
        .strip_prefix("-- ")
        .unwrap_or(literal)
        .trim_start_matches([' ', '\t']);
    let (path, quoted) = match literal.as_bytes().first()? {
        b'\'' => (literal.strip_prefix('\'')?.strip_suffix('\'')?, true),
        b'"' => (literal.strip_prefix('"')?.strip_suffix('"')?, true),
        _ => (literal, false),
    };
    if !path
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b) || quoted && b == b' ')
    {
        return None;
    }
    let checked = CheckedPath::new(path, PathKind::Item, ctx)?;
    let cwd = ctx.cwd.as_ref()?;
    let root = cwd.canonicalize().ok()?;
    if !(checked.original.starts_with(cwd) || checked.original.starts_with(&root))
        || !checked.resolved.starts_with(&root)
        || !checked.resolved.is_dir()
    {
        return None;
    }
    Some((Some(Path::new(path)), command))
}

/// Solo tokens literales y tuberías de una lista cerrada. Los flags se enumeran por programa.
fn simple_read_command(raw: &str, base: Option<&Path>, ctx: &FloorCtx) -> Option<Vec<CheckedPath>> {
    if !raw
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b" /._-\t|=".contains(&c))
    {
        return None;
    }
    let mut paths = Vec::new();
    if let Some(base) = base {
        paths.push(CheckedPath::new(base.to_str()?, PathKind::Item, ctx)?);
    }
    for (stage, part) in raw.split('|').enumerate() {
        let mut words = part.split_ascii_whitespace();
        let written = words.next()?;
        let program = written
            .strip_prefix("/usr/bin/")
            .or_else(|| written.strip_prefix("/bin/"))
            .unwrap_or(written);
        let mut args: Vec<_> = words.collect();
        let stdin = stage != 0;
        let mut add = |arg: &str, kind| {
            let path = Path::new(arg);
            if arg.starts_with('-') {
                return None;
            }
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                base?.join(path)
            };
            let resolved = CheckedPath::new(path.to_str()?, kind, ctx)?;
            if matches!(kind, PathKind::Item) && program == "git" && !resolved.resolved.is_dir() {
                return None;
            }
            paths.push(resolved);
            Some(())
        };
        let (options, allow_stdin, kind) = match program {
            "pwd" if args.is_empty() || matches!(args.as_slice(), ["-P" | "-L"]) => continue,
            "uname"
                if args
                    .iter()
                    .all(|a| matches!(*a, "-a" | "-s" | "-r" | "-m" | "-v" | "-p" | "-o")) =>
            {
                continue;
            }
            "cat" => (&["-n", "-b", "-s"][..], true, PathKind::File),
            "head" | "tail" => {
                if args.first() == Some(&"-n") {
                    let n = args.get(1)?.parse::<u32>().ok()?;
                    if n > 100_000 {
                        return None;
                    }
                    args.drain(..2);
                }
                (&[][..], true, PathKind::File)
            }
            "wc" => (&["-l", "-c", "-w", "-m", "-L"][..], true, PathKind::File),
            "stat" => (&["-L"][..], false, PathKind::Item),
            "file" => (
                &["-b", "-L", "--mime", "--mime-type"][..],
                false,
                PathKind::File,
            ),
            "ls" => (
                &["-l", "-a", "-la", "-al", "-1", "-h"][..],
                false,
                PathKind::Listed,
            ),
            "grep" | "rg" => {
                if program == "rg" {
                    // RIPGREP_CONFIG_PATH puede inyectar opciones activas como --pre.
                    if args.first() != Some(&"--no-config") {
                        return None;
                    }
                    args.remove(0);
                }
                let opts = ["-n", "-i", "-F", "-v", "-c", "-l", "-w", "-x"];
                while args.first().is_some_and(|a| opts.contains(a)) {
                    args.remove(0);
                }
                if args.first() == Some(&"--") {
                    args.remove(0);
                }
                let pattern = *args.first()?;
                if pattern.starts_with('-') || pattern.contains('/') || pattern.contains('=') {
                    return None;
                }
                args.remove(0);
                (&[][..], false, PathKind::TaskFile)
            }
            "find" => {
                let [path, rest @ ..] = args.as_slice() else {
                    return None;
                };
                if !matches!(
                    rest,
                    [] | ["-print"] | ["-type", "f" | "d"] | ["-type", "f" | "d", "-print"]
                ) {
                    return None;
                }
                add(path, PathKind::Tree)?;
                continue;
            }
            "git" => {
                // Las demás consultas Git requieren la reescritura de safegit.
                let [
                    "--no-pager",
                    "--no-optional-locks",
                    "-C",
                    dir,
                    "rev-parse",
                    "--show-toplevel" | "--is-inside-work-tree" | "HEAD",
                ] = args.as_slice()
                else {
                    return None;
                };
                add(dir, PathKind::Item)?;
                continue;
            }
            _ => return None,
        };
        while args.first().is_some_and(|a| options.contains(a)) {
            args.remove(0);
        }
        if args.first() == Some(&"--") {
            args.remove(0);
        }
        if args.is_empty() && !(allow_stdin && stdin) {
            return None;
        }
        for arg in args {
            add(arg, kind)?;
        }
    }
    Some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    #[test]
    fn cd_is_literal_scoped_and_rechecked_with_its_relative_operands() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let cwd = root.path().join("turno");
        let sub = cwd.join("sub con espacios");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("nota.txt"), "texto ficticio").unwrap();
        fs::write(sub.join(".env"), "VALOR=ficticio").unwrap();
        symlink(outside.path(), cwd.join("fuera")).unwrap();
        let ctx = FloorCtx {
            cwd: Some(cwd.clone()),
            ..Default::default()
        };
        let request = |command: String| {
            AutomaticAction::from_request("Bash", &json!({"command": command}), &ctx)
        };
        let ok = format!("cd '{}' && cat nota.txt | wc -l", sub.display());
        let action = request(ok).unwrap();
        assert!(action.still_safe(&ctx));
        for command in [
            "cat nota.txt".to_owned(),
            "cd turno && cat nota.txt".to_owned(),
            format!(
                "cd '{}' && cd {} && cat nota.txt",
                sub.display(),
                cwd.display()
            ),
            format!("cd '{}' && cat ../nota.txt", sub.display()),
            format!("cd '{}' && cat .env", sub.display()),
            format!("cd '{}' && cat nota.txt > salida", sub.display()),
            format!("cd '{}' && cat -", sub.display()),
            format!("cd {} && pwd", cwd.join("fuera").display()),
            format!("cd {} && pwd", outside.path().display()),
        ] {
            assert!(request(command.clone()).is_none(), "{command}");
        }
        fs::rename(&sub, cwd.join("antes")).unwrap();
        symlink(outside.path(), &sub).unwrap();
        assert!(!action.still_safe(&ctx));
    }

    #[test]
    fn shell_only_accepts_literal_reads_and_closed_pipelines() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap();
        let ctx = FloorCtx {
            task_worktree: Some(dir.path().to_owned()),
            ..Default::default()
        };
        fs::write(dir.path().join("nota"), "ficticio").unwrap();
        for cmd in [
            "cat {p}/nota",
            "head -n 2 -- {p}/nota",
            "wc {p}/nota",
            "stat {p}/nota",
            "file --mime {p}/nota",
            "ls -la {p}",
            "grep -n dato {p}/nota",
            "rg --no-config dato {p}/nota",
            "/usr/bin/cat {p}/nota",
            "find {p} -type f -print",
            "pwd",
            "uname -r",
            "grep dato {p}/nota | wc -l",
            "git --no-pager --no-optional-locks -C {p} rev-parse --show-toplevel",
        ] {
            let cmd = cmd.replace("{p}", base);
            assert!(simple_read_command(&cmd, None, &ctx).is_some(), "{cmd}");
        }
        fs::write(dir.path().join(".env.example"), "ficticio").unwrap();
        symlink(".env.example", dir.path().join("alias")).unwrap();
        symlink("nota", dir.path().join("alias-publico")).unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        let outside_search = format!("grep dato {}", outside.path().display());
        assert!(simple_read_command(&outside_search, None, &ctx).is_none());
        let inside_search = format!("grep dato {base}/nota");
        assert!(simple_read_command(&inside_search, None, &FloorCtx::default()).is_none());
        for cmd in [
            "cat",
            "cat nota",
            "cat --",
            "cat -",
            "cat {p}/./../nota",
            "cat {p}/alias",
            "cat {p}/.env.example",
            "ls {p}",
            "find {p}",
            "cat {p}/nota; uname",
            "cat {p}/nota && uname",
            "cat {p}/nota || uname",
            "cat {p}/nota | sh",
            "cat {p}/nota |",
            "| wc",
            "cat {p}/nota |& wc",
            "cat {p}/nota > out",
            "cat < {p}/nota",
            "cat $(uname)",
            "cat `uname`",
            "cat <(uname)",
            "cat(){ uname; }; cat",
            "alias cat=sh",
            "./cat {p}/nota",
            "command cat {p}/nota",
            "PATH=bin cat {p}/nota",
            "cat\nnota",
            "cat {p}/nota &",
            "cat {p}/no*",
            "cat {p}/no?a",
            "cat {p}/no[ta]",
            "cat {p}/nota # comenta",
            "cat '{p}/nota'",
            "cat {p}/no\\ta",
            "cat ~/nota",
            "cat $VAR",
            "find {p} -exec sh",
            "find {p} -execdir sh",
            "find {p} -delete",
            "find {p} -fprint out",
            "find {p} -fprintf out name",
            "sudo cat {p}/nota",
            "tail -f {p}/nota",
            "grep -f {p}/.env.example {p}/nota",
            "cat {p}/nota | grep dato",
            "rg dato {p}/nota",
            "rg --no-config --pre=sh dato {p}/nota",
            "rg --no-config dato {p}",
            "grep -r dato {p}/nota",
            "grep dato {p}/alias-publico",
            "git status",
            "git --no-pager --no-optional-locks -C {p} --no-lazy-fetch log --oneline --no-show-signature --no-patch",
            "git branch nueva",
            "git --no-pager --no-optional-locks -C {p} branch nueva",
            "git --no-pager --no-optional-locks -C {p}/.git rev-parse HEAD",
        ] {
            let cmd = cmd.replace("{p}", base);
            assert!(simple_read_command(&cmd, None, &ctx).is_none(), "{cmd}");
        }
    }

    #[test]
    fn canonicalizes_native_reads_and_checks_recursive_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let public = root.join("public");
        fs::create_dir(&public).unwrap();
        fs::write(public.join("note"), "ficticio").unwrap();
        let ctx = FloorCtx {
            home: Some(root.into()),
            data_dir: Some(root.join("data")),
            ..Default::default()
        };
        for (tool, input) in [
            ("Read", json!({"file_path": public.join("note")})),
            ("LS", json!({"path": public})),
            ("Glob", json!({"path": public, "pattern": "**/*.txt"})),
            ("Grep", json!({"path": public, "pattern": "ficticio"})),
        ] {
            let action = AutomaticAction::from_request(tool, &input, &ctx).unwrap();
            assert!(action.still_safe(&ctx));
            fs::create_dir(public.join(".ssh")).unwrap();
            if tool != "Read" {
                assert!(!action.still_safe(&ctx), "{tool}");
            }
            fs::remove_dir(public.join(".ssh")).unwrap();
        }
        assert!(
            AutomaticAction::from_request(
                "Glob",
                &json!({"path": public, "pattern": "../*"}),
                &ctx
            )
            .is_none()
        );

        for path in [".ssh", ".gnupg", ".config/chromium", "keyrings", "data"] {
            fs::create_dir_all(root.join(path)).unwrap();
            fs::write(root.join(path).join("item"), "ficticio").unwrap();
            for (tool, input) in [
                ("Read", json!({"file_path": root.join(path).join("item")})),
                ("LS", json!({"path": root.join(path)})),
                ("Glob", json!({"path": root.join(path), "pattern": "*"})),
                ("Grep", json!({"path": root.join(path), "pattern": "item"})),
            ] {
                assert!(AutomaticAction::from_request(tool, &input, &ctx).is_none());
            }
        }
        symlink(root.join(".ssh"), public.join("alias")).unwrap();
        assert!(
            AutomaticAction::from_request(
                "Grep",
                &json!({"path": public, "pattern": "item"}),
                &ctx
            )
            .is_none()
        );
        let target = public.join("note");
        let a = AutomaticAction::from_request("Read", &json!({"file_path": target}), &ctx).unwrap();
        fs::remove_file(&target).unwrap();
        fs::hard_link(root.join(".ssh/item"), &target).unwrap();
        assert!(!a.still_safe(&ctx));
    }

    #[test]
    fn native_edit_targets_are_confined_even_when_the_file_does_not_exist() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("bot");
        let out = dir.path().join("outside");
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(&out).unwrap();
        fs::create_dir(cwd.join(".git")).unwrap();
        fs::create_dir(cwd.join(".codex")).unwrap();
        symlink(&out, cwd.join("escape")).unwrap();
        symlink(out.join("missing"), cwd.join("dangling")).unwrap();
        let ctx = FloorCtx {
            cwd: Some(cwd.clone()),
            ..Default::default()
        };
        let file = cwd.join("nota");
        for (tool, input) in [
            ("Write", json!({"file_path": file, "content": "nuevo"})),
            (
                "Edit",
                json!({"file_path": file, "old_string": "viejo", "new_string": "nuevo"}),
            ),
            (
                "MultiEdit",
                json!({"file_path": file, "edits": [{"old_string": "viejo", "new_string": "nuevo"}]}),
            ),
            (
                "NotebookEdit",
                json!({"notebook_path": file, "new_source": "", "edit_mode": "delete"}),
            ),
        ] {
            assert!(
                AutomaticAction::from_request(tool, &input, &ctx)
                    .unwrap()
                    .still_safe(&ctx)
            );
        }
        for file in [
            out.join("nota"),
            cwd.join("escape/nota"),
            cwd.join("dangling"),
            cwd.join(".git/config"),
            cwd.join(".git/index"),
            cwd.join(".codex/config.toml"),
            cwd.join(".env.example"),
            cwd.join("foo/../nota"),
            cwd.join(".mcp.json"),
        ] {
            assert!(
                AutomaticAction::from_request(
                    "Write",
                    &json!({"file_path": file, "content": "ficticio"}),
                    &ctx
                )
                .is_none(),
                "{file:?}"
            );
        }
        let write = json!({"file_path": file, "content": "ficticio"});
        let action = AutomaticAction::from_request("Write", &write, &ctx).unwrap();
        symlink(out.join("new"), file).unwrap();
        assert!(!action.still_safe(&ctx));
    }
}
