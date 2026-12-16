//! Puntos de control del contenido del worktree, separados del Git del proyecto.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use omabot_proto::{Checkpoint, CheckpointKind, TaskId, now_ms};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const DIR: &str = ".checkpoints";
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const MAX_POINTS: usize = 8;
const DIFF_LIMIT: usize = 96 * 1024;

type Result<T> = std::result::Result<T, String>;

fn io_error(e: io::Error) -> String {
    format!("error de ficheros del punto de control: {e}")
}

fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.env("LC_ALL", "C");
    cmd
}

fn output(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output().map_err(io_error)?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        // Las rutas y el contenido de los ficheros no van al log.
        Err(format!("falló {:?} ({})", cmd.get_program(), out.status))
    }
}

fn btrfs(args: &[&str], paths: &[&Path]) -> Result<Vec<u8>> {
    output(command("btrfs").args(args).args(paths))
}

// La raíz de datos es de confianza. Por debajo de ella no se aceptan enlaces.
fn directory(path: &Path, create: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err("la carpeta de puntos de control no es un directorio real".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !create => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(path)
                .map_err(io_error)?;
            Ok(true)
        }
        Err(e) => Err(io_error(e)),
    }
}

fn task_dir(root: &Path, task: TaskId, create: bool) -> Result<Option<PathBuf>> {
    let root = root.join(DIR);
    if !directory(&root, create)? {
        return Ok(None);
    }
    let dir = root.join(task.to_string());
    Ok(directory(&dir, create)?.then_some(dir))
}

// Estas consultas necesitan el índice real y sus exclusiones estándar. Son
// órdenes de solo lectura y no invocan drivers, con fsmonitor explícitamente apagado.
fn project_git(path: &Path) -> Command {
    let mut cmd = command("git");
    for name in [
        "HOME",
        "XDG_CONFIG_HOME",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_SYSTEM",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.arg("-C")
        .arg(path)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ]);
    cmd
}

/// Solo el worktree enlazado y gestionado por el daemon, nunca una copia principal.
pub(crate) fn worktree(root: &Path, task: TaskId, path: &Path) -> Result<PathBuf> {
    validate_worktree(root, task, path, git_text)
}

fn validate_worktree(
    root: &Path,
    task: TaskId,
    path: &Path,
    inspect: impl Fn(&mut Command) -> Result<String>,
) -> Result<PathBuf> {
    let expected = root
        .canonicalize()
        .map_err(io_error)?
        .join(task.to_string());
    let resolved = path.canonicalize().map_err(io_error)?;
    if resolved != expected
        || !fs::symlink_metadata(root.join(task.to_string())).is_ok_and(|m| m.is_dir())
        || !fs::symlink_metadata(resolved.join(".git")).is_ok_and(|m| m.is_file())
        || Path::new(&inspect(
            project_git(&resolved).args(["rev-parse", "--show-toplevel"]),
        )?) != resolved
    {
        return Err("solo se admiten worktrees enlazados gestionados por omaBOT".into());
    }
    // Un .git regular también se puede encontrar en una copia principal con
    // --separate-git-dir. Solo se acepta el enlace de vuelta de un worktree de Git.
    let admin = inspect(project_git(&resolved).args(["rev-parse", "--absolute-git-dir"]))?;
    let backlink = fs::read_to_string(Path::new(&admin).join("gitdir")).map_err(io_error)?;
    if Path::new(backlink.trim_end()) != resolved.join(".git") {
        return Err("el enlace de Git no corresponde al worktree de la tarea".into());
    }
    Ok(resolved)
}

fn without_mounts(path: &Path) -> Result<()> {
    // Comprueba también bind mounts del mismo dispositivo. mountinfo escapa los cuatro
    // caracteres que pueden interferir con el formato.
    let mounts = fs::read("/proc/self/mountinfo").map_err(io_error)?;
    for line in mounts.split(|b| *b == b'\n') {
        let Some(field) = line.split(|b| *b == b' ').nth(4) else {
            continue;
        };
        let mut decoded = Vec::new();
        let mut rest = field;
        while let Some((&first, tail)) = rest.split_first() {
            if first == b'\\'
                && let [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', ..] = tail
            {
                decoded.push((a - b'0') * 64 + (b - b'0') * 8 + c - b'0');
                rest = &tail[3..];
            } else {
                decoded.push(first);
                rest = tail;
            }
        }
        let mount = Path::new(OsStr::from_bytes(&decoded));
        if mount != path && mount.starts_with(path) {
            return Err("el worktree contiene un montaje anidado".into());
        }
    }
    Ok(())
}

fn entries(path: &Path) -> Result<Vec<OsString>> {
    fs::read_dir(path)
        .map_err(io_error)?
        .map(|e| e.map(|e| e.file_name()).map_err(io_error))
        .collect()
}

fn extract(file: File, path: &Path) -> Result<()> {
    output(
        command("tar")
            .current_dir(path)
            .args([
                "--extract",
                "--file=-",
                "--no-same-owner",
                "--same-permissions",
                "--acls",
                "--xattrs",
            ])
            .stdin(file),
    )
    .map(|_| ())
}

fn git(dir: &Path) -> Command {
    let mut cmd = command("git");
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "omaBOT")
        .env(
            "GIT_AUTHOR_EMAIL",
            concat!("checkpoint", "@", "example.invalid"),
        )
        .env("GIT_COMMITTER_NAME", "omaBOT")
        .env(
            "GIT_COMMITTER_EMAIL",
            concat!("checkpoint", "@", "example.invalid"),
        )
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.filemode=true",
            "-c",
            "gc.auto=0",
            "-c",
            "commit.gpgSign=false",
        ])
        .arg("--git-dir")
        .arg(dir);
    cmd
}

fn git_text(cmd: &mut Command) -> Result<String> {
    String::from_utf8(output(cmd)?)
        .map(|s| s.trim().to_owned())
        .map_err(|_| "respuesta inesperada de Git".into())
}

fn reference(task: TaskId, point: Uuid) -> String {
    format!("refs/omabot/checkpoints/{task}/{point}")
}

#[derive(Debug, Clone, Copy)]
pub struct CheckpointPolicy {
    pub max_bytes: u64,
    pub timeout: Duration,
    pub required: bool,
}

impl Default for CheckpointPolicy {
    fn default() -> Self {
        Self {
            max_bytes: 512 * 1024 * 1024,
            timeout: Duration::from_secs(10),
            required: false,
        }
    }
}

impl CheckpointPolicy {
    pub(crate) fn from_env() -> anyhow::Result<Self> {
        fn number(name: &str, default: u64) -> anyhow::Result<u64> {
            match std::env::var(name) {
                Ok(value) => value
                    .trim()
                    .parse()
                    .map_err(|_| anyhow::anyhow!("{name}: tiene que ser un entero no negativo")),
                Err(std::env::VarError::NotPresent) => Ok(default),
                Err(std::env::VarError::NotUnicode(_)) => {
                    anyhow::bail!("{name}: se espera texto UTF-8")
                }
            }
        }
        let defaults = Self::default();
        let required = number("OMABOT_CHECKPOINT_REQUIRED", 0)?;
        anyhow::ensure!(required <= 1, "OMABOT_CHECKPOINT_REQUIRED: usa 0 o 1");
        Ok(Self {
            max_bytes: number("OMABOT_CHECKPOINT_MAX_BYTES", defaults.max_bytes)?,
            timeout: Duration::from_millis(number(
                "OMABOT_CHECKPOINT_TIMEOUT_MS",
                defaults.timeout.as_millis() as u64,
            )?),
            required: required == 1,
        })
    }
}

pub(crate) const TIME_LIMIT: &str = "se agotó el tiempo del punto de control";
const SIZE_LIMIT: &str = "se superó el tamaño máximo del punto de control";

struct Budget {
    started: Instant,
    timeout: Duration,
    max_bytes: u64,
}

impl Budget {
    fn check(&self) -> Result<()> {
        if self.started.elapsed() >= self.timeout {
            Err(TIME_LIMIT.into())
        } else {
            Ok(())
        }
    }

    // Los comandos de captura no ejecutan filtros ni hooks. El proceso se recoge
    // antes de devolver el aviso, para que no siga leyendo durante el turno.
    fn run(&self, dir: &Path, cmd: &mut Command) -> Result<File> {
        self.check()?;
        let mut file = tempfile::tempfile_in(dir).map_err(io_error)?;
        let mut child = cmd
            .stdout(file.try_clone().map_err(io_error)?)
            .stderr(Stdio::null())
            .spawn()
            .map_err(io_error)?;
        loop {
            if let Some(status) = child.try_wait().map_err(io_error)? {
                self.check()?;
                if !status.success() {
                    return Err(format!("falló {:?} ({status})", cmd.get_program()));
                }
                file.rewind().map_err(io_error)?;
                return Ok(file);
            }
            if let Err(e) = self.check() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            std::thread::sleep(
                self.timeout
                    .saturating_sub(self.started.elapsed())
                    .min(Duration::from_millis(4)),
            );
        }
    }

    fn text(&self, dir: &Path, cmd: &mut Command) -> Result<String> {
        let mut data = String::new();
        self.run(dir, cmd)?
            .read_to_string(&mut data)
            .map_err(io_error)?;
        Ok(data.trim().to_owned())
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Entry {
    // Git admite nombres que no sean UTF-8.
    name: Vec<u8>,
    kind: EntryKind,
}

impl Entry {
    fn path(&self) -> &Path {
        Path::new(OsStr::from_bytes(&self.name))
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
enum EntryKind {
    File { mode: u32, link: Option<usize> },
    Symlink,
    EmptyDir { mode: u32 },
}

fn checked_name(bytes: &[u8]) -> Result<&Path> {
    let path = Path::new(OsStr::from_bytes(bytes));
    if bytes.is_empty()
        || bytes
            .split(|&b| b == b'/')
            .any(|p| p.is_empty() || p == b"." || p == b".." || p.eq_ignore_ascii_case(b".git"))
    {
        return Err("el punto de control contiene una entrada reservada".into());
    }
    Ok(path)
}

fn nul_names(file: File) -> impl Iterator<Item = Result<Vec<u8>>> {
    BufReader::new(file)
        .split(0)
        .map(|name| name.map_err(io_error))
}

// Consulta el índice real en solo lectura y las reglas de exclusión del árbol
// indicado. Nunca se usa la config del proyecto para crear objetos privados.
fn selection(
    project: &Path,
    source: &Path,
    scratch: &Path,
    omit: Option<&OsStr>,
    budget: &Budget,
) -> Result<Vec<Entry>> {
    without_mounts(source)?;
    let listing = |args: &[&str]| {
        budget.run(
            scratch,
            project_git(project)
                .env("GIT_WORK_TREE", source)
                .current_dir(source)
                .args(args),
        )
    };
    let files = listing(&[
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ])?;
    let dirs = listing(&[
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        "--directory",
    ])?;
    let dev = fs::metadata(source).map_err(io_error)?.dev();
    let mut result = BTreeMap::new();
    let mut links = HashMap::new();
    let mut bytes = 0u64;
    let mut seen_dirs = HashSet::new();
    for (list, dirs) in [(files, false), (dirs, true)] {
        for name in nul_names(list) {
            budget.check()?;
            let mut name = name?;
            if dirs && name.pop() != Some(b'/') {
                continue;
            }
            let rel = checked_name(&name)?;
            if rel.components().next().map(|c| c.as_os_str()) == omit || result.contains_key(&name)
            {
                continue;
            }
            // lstat de arriba abajo: jamás se abre un hijo a través de un enlace.
            let mut rel_parent = PathBuf::new();
            let mut parents_ok = true;
            for part in rel.parent().into_iter().flat_map(Path::components) {
                rel_parent.push(part);
                if seen_dirs.contains(&rel_parent) {
                    continue;
                }
                match fs::symlink_metadata(source.join(&rel_parent)) {
                    Ok(m) if m.is_dir() => {
                        check_device(&m, dev)?;
                        seen_dirs.insert(rel_parent.clone());
                    }
                    Ok(_) => {
                        parents_ok = false;
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        parents_ok = false;
                        break;
                    }
                    Err(e) => return Err(io_error(e)),
                }
            }
            if !parents_ok {
                continue;
            }
            let full = source.join(rel);
            let meta = match fs::symlink_metadata(&full) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_error(e)),
            };
            check_device(&meta, dev)?;
            let mode = meta.mode() & 0o7777;
            let kind = if meta.is_dir() {
                if fs::symlink_metadata(full.join(".git")).is_ok() {
                    return Err("no se admite un repositorio anidado en el punto de control".into());
                }
                if !dirs || fs::read_dir(&full).map_err(io_error)?.next().is_some() {
                    continue;
                }
                EntryKind::EmptyDir { mode }
            } else if meta.is_symlink() {
                bytes = bytes.saturating_add(meta.len());
                EntryKind::Symlink
            } else if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                let link = (meta.nlink() > 1).then(|| {
                    let next = links.len();
                    *links.entry(meta.ino()).or_insert(next)
                });
                EntryKind::File { mode, link }
            } else {
                return Err("el punto de control contiene un socket, dispositivo o tubería".into());
            };
            if bytes > budget.max_bytes {
                return Err(SIZE_LIMIT.into());
            }
            result.insert(name.clone(), Entry { name, kind });
        }
    }
    // Normaliza los grupos de enlaces duros: el identificador no depende del
    // orden de ls-files ni de enlaces que solo existan fuera del punto.
    let mut groups = HashMap::new();
    for entry in result.values() {
        if let EntryKind::File {
            link: Some(link), ..
        } = entry.kind
        {
            *groups.entry(link).or_insert(0usize) += 1;
        }
    }
    let mut ids = HashMap::new();
    for entry in result.values_mut() {
        if let EntryKind::File { link, .. } = &mut entry.kind
            && let Some(group) = *link
        {
            let next = ids.len();
            *link = (groups[&group] > 1).then(|| *ids.entry(group).or_insert(next));
        }
    }
    Ok(result.into_values().collect())
}

fn check_device(meta: &fs::Metadata, dev: u64) -> Result<()> {
    if meta.dev() != dev || (meta.is_dir() && meta.ino() == 2) {
        return Err("no se admite un subvolumen o montaje anidado".into());
    }
    Ok(())
}

fn private_repo(dir: &Path, budget: &Budget) -> Result<PathBuf> {
    let repo = dir.join("git");
    if !directory(&repo, false)? {
        let temp = tempfile::tempdir_in(dir).map_err(io_error)?;
        let pending = temp.path().join("git");
        budget.run(
            dir,
            git(&pending).args(["init", "--bare", "--quiet", "--template="]),
        )?;
        fs::rename(pending, &repo).map_err(io_error)?;
    }
    // info/attributes tiene precedencia sobre los atributos del worktree.
    // Se guardan los bytes reales incluso con EOL, ident o encoding configurados.
    fs::create_dir_all(repo.join("info")).map_err(io_error)?;
    fs::write(
        repo.join("info/attributes"),
        b"* -filter -text -crlf -eol -ident -working-tree-encoding\n",
    )
    .map_err(io_error)?;
    Ok(repo)
}

fn input_file(dir: &Path, write: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<File> {
    let mut file = tempfile::tempfile_in(dir).map_err(io_error)?;
    {
        let mut buffer = BufWriter::new(&mut file);
        write(&mut buffer)?;
        buffer.flush().map_err(io_error)?;
    }
    file.rewind().map_err(io_error)?;
    Ok(file)
}

fn capture_tree(dir: &Path, source: &Path, entries: &[Entry], budget: &Budget) -> Result<String> {
    let repo = private_repo(dir, budget)?;
    // Se conserva la caché stat del último índice privado. Se trabaja sobre una
    // copia para que una cancelación no deje un index.lock ni un índice parcial.
    let temp = tempfile::tempdir_in(dir).map_err(io_error)?;
    let index = temp.path().join("index");
    let cache = dir.join("index-captura");
    match fs::copy(&cache, &index) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(e)),
    }
    let command = || {
        let mut cmd = git(&repo);
        cmd.env("GIT_INDEX_FILE", &index)
            .env("GIT_WORK_TREE", source)
            .current_dir(source);
        cmd
    };
    let files: Vec<_> = entries
        .iter()
        .filter(|e| !matches!(e.kind, EntryKind::EmptyDir { .. }))
        .collect();
    let previous = budget.run(dir, command().args(["ls-files", "-z"]))?;
    let remove = input_file(dir, |file| {
        for name in nul_names(previous) {
            let name = name?;
            budget.check()?;
            if files.binary_search_by(|e| e.name.cmp(&name)).is_err() {
                file.write_all(&name)
                    .and_then(|_| file.write_all(b"\0"))
                    .map_err(io_error)?;
            }
        }
        Ok(())
    })?;
    budget.run(
        dir,
        command()
            .args(["update-index", "--force-remove", "-z", "--stdin"])
            .stdin(remove),
    )?;
    if !files.is_empty() {
        let paths = input_file(dir, |file| {
            for entry in &files {
                budget.check()?;
                file.write_all(&entry.name)
                    .and_then(|_| file.write_all(b"\0"))
                    .map_err(io_error)?;
            }
            Ok(())
        })?;
        budget.run(
            dir,
            command()
                .args(["update-index", "--add", "--replace", "-z", "--stdin"])
                .stdin(paths),
        )?;
    }
    let tree = budget.text(dir, command().arg("write-tree"))?;
    let actual = budget.run(dir, git(&repo).args(["ls-tree", "-r", "-l", "-z", &tree]))?;
    let mut total = 0u64;
    let mut count = 0;
    for name in nul_names(actual) {
        budget.check()?;
        let name = name?;
        let sep = name
            .iter()
            .position(|&b| b == b'\t')
            .ok_or("respuesta inesperada de Git")?;
        let (header, name) = (&name[..sep], &name[sep + 1..]);
        let expected = files
            .binary_search_by(|e| e.name.as_slice().cmp(name))
            .map_err(|_| "cambió el árbol durante la captura")?;
        count += 1;
        let mut fields = header
            .split(|b| b.is_ascii_whitespace())
            .filter(|f| !f.is_empty());
        let mode = fields.next();
        let kind = fields.next();
        let size = fields
            .nth(1)
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|v| v.parse::<u64>().ok());
        let mode_ok = match files[expected].kind {
            EntryKind::File { .. } => matches!(mode, Some(b"100644" | b"100755")),
            EntryKind::Symlink => mode == Some(b"120000"),
            EntryKind::EmptyDir { .. } => false,
        };
        if !mode_ok || kind != Some(b"blob") {
            return Err("cambió el árbol durante la captura".into());
        }
        total = total.saturating_add(size.ok_or("respuesta inesperada de Git")?);
        if total > budget.max_bytes {
            return Err(SIZE_LIMIT.into());
        }
    }
    if count != files.len() {
        return Err("cambió el árbol durante la captura".into());
    }
    fs::rename(index, cache).map_err(io_error)?;
    Ok(tree)
}

fn manifest_input(dir: &Path, entries: &[Entry]) -> Result<File> {
    input_file(dir, |file| {
        serde_json::to_writer(file, entries)
            .map_err(|e| format!("no se pudo escribir el manifiesto del punto: {e}"))
    })
}

fn capture_git(
    dir: &Path,
    path: &Path,
    task: TaskId,
    point: Uuid,
    entries: &[Entry],
    budget: &Budget,
) -> Result<()> {
    let tree = capture_tree(dir, path, entries, budget)?;
    let repo = dir.join("git");
    let manifest = budget.text(
        dir,
        git(&repo)
            .args(["hash-object", "-w", "--stdin"])
            .stdin(manifest_input(dir, entries)?),
    )?;
    let wrapper = input_file(dir, |file| {
        writeln!(
            file,
            "040000 tree {tree}\tficheros\n100644 blob {manifest}\tmanifiesto"
        )
        .map_err(io_error)
    })?;
    let wrapper = budget.text(dir, git(&repo).arg("mktree").stdin(wrapper))?;
    let commit = budget.text(
        dir,
        git(&repo).args(["commit-tree", &wrapper, "-m", "Punto de control de omaBOT"]),
    )?;
    budget.check()?;
    // Publicación atómica: nunca se anuncia un punto parcial.
    output(git(&repo).args(["update-ref", &reference(task, point), &commit]))?;
    Ok(())
}

fn btrfs_available(dir: &Path) -> bool {
    if dir.join("btrfs-disponible").is_file() {
        return true;
    }
    if dir.join("btrfs-no-disponible").is_file() {
        return false;
    }
    // No dejamos una instantánea con contenido si el montaje no permite eliminarla.
    let probe = dir.join(format!("prueba-{}", Uuid::now_v7()));
    let ok = btrfs(&["subvolume", "create"], &[&probe]).is_ok()
        && btrfs(&["subvolume", "delete"], &[&probe]).is_ok();
    let _ = fs::remove_dir(&probe); // Un subvolumen vacío se puede quitar con rmdir.
    let _ = File::create(dir.join(if ok {
        "btrfs-disponible"
    } else {
        "btrfs-no-disponible"
    }));
    ok
}

pub(crate) fn prepare_worktree(root: &Path, path: &Path, task: TaskId) -> bool {
    if !output(command("stat").args(["-f", "-c", "%T", "--"]).arg(root))
        .is_ok_and(|fs| fs == b"btrfs\n")
    {
        return false;
    }
    task_dir(root, task, true)
        .ok()
        .flatten()
        .is_some_and(|dir| {
            btrfs_available(&dir) && btrfs(&["subvolume", "create"], &[path]).is_ok()
        })
}

pub(crate) fn create(
    root: &Path,
    task: TaskId,
    path: &Path,
    id: Uuid,
    policy: CheckpointPolicy,
) -> Result<Option<String>> {
    let budget = Budget {
        started: Instant::now(),
        timeout: policy.timeout,
        max_bytes: policy.max_bytes,
    };
    let capture = || {
        budget.check()?;
        let dir = task_dir(root, task, true)?.ok_or("falta la carpeta de puntos de control")?;
        let path = validate_worktree(root, task, path, |cmd| budget.text(&dir, cmd))?;
        let entries = selection(&path, &path, &dir, None, &budget)?;
        let snapshot = dir.join(id.to_string());
        if fs::metadata(&path).map_err(io_error)?.ino() == 256 && btrfs_available(&dir) {
            match budget.run(
                &dir,
                command("btrfs")
                    .args(["subvolume", "snapshot", "-r"])
                    .arg(&path)
                    .arg(&snapshot),
            ) {
                Ok(_) => {
                    let result = manifest_input(&dir, &entries).and_then(|mut data| {
                        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
                        io::copy(&mut data, &mut file).map_err(io_error)?;
                        file.persist(dir.join(format!("{id}.manifest")))
                            .map_err(|e| io_error(e.error))?;
                        Ok(())
                    });
                    if let Err(e) = result {
                        let _ = btrfs(&["subvolume", "delete"], &[&snapshot]);
                        return Err(e);
                    }
                    return Ok(dir);
                }
                Err(e) if e == TIME_LIMIT => {
                    if snapshot.is_dir() {
                        let _ = btrfs(&["subvolume", "delete"], &[&snapshot]);
                    }
                    return Err(e);
                }
                Err(_) => {}
            }
        }
        if let Err(e) = capture_git(&dir, &path, task, id, &entries, &budget) {
            if dir.join("git").is_dir() {
                let _ = File::create(dir.join("git-limpieza-pendiente"));
            }
            return Err(e);
        }
        Ok(dir)
    };
    match capture() {
        Ok(dir) => {
            if prune_one(&dir, task, false, false, false).is_err() {
                tracing::warn!(task = %task, "no se pudieron limpiar los puntos de control antiguos");
            }
            Ok(None)
        }
        Err(e) if !policy.required && matches!(e.as_str(), TIME_LIMIT | SIZE_LIMIT) => Ok(Some(e)),
        Err(e) => Err(e),
    }
}

fn point(id: Uuid, kind: CheckpointKind) -> Option<Checkpoint> {
    let at = id.get_timestamp()?.to_unix();
    Some(Checkpoint {
        id,
        kind,
        created_at_ms: i64::try_from(at.0).ok()? * 1000 + i64::from(at.1 / 1_000_000),
    })
}

fn list_in(dir: &Path, task: TaskId) -> Result<Vec<Checkpoint>> {
    let mut points = Vec::new();
    for entry in fs::read_dir(dir).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        if entry.file_type().map_err(io_error)?.is_dir()
            && let Ok(id) = entry.file_name().to_string_lossy().parse::<Uuid>()
            && let Some(point) = point(id, CheckpointKind::Btrfs)
        {
            points.push(point);
        }
    }
    let repo = dir.join("git");
    if directory(&repo, false)? {
        let prefix = format!("refs/omabot/checkpoints/{task}/");
        let refs = git_text(git(&repo).args(["for-each-ref", "--format=%(refname)", &prefix]))?;
        points.extend(refs.lines().filter_map(|line| {
            point(
                line.strip_prefix(&prefix)?.parse().ok()?,
                CheckpointKind::Git,
            )
        }));
    }
    points.sort_unstable_by_key(|p| std::cmp::Reverse(p.id));
    Ok(points)
}

pub(crate) fn list(root: &Path, task: TaskId) -> Result<Vec<Checkpoint>> {
    match task_dir(root, task, false)? {
        Some(dir) => list_in(&dir, task),
        None => Ok(Vec::new()),
    }
}

fn prune_one(dir: &Path, task: TaskId, closed: bool, low: bool, gc: bool) -> Result<bool> {
    let points = list_in(dir, task)?;
    let oldest = now_ms() - MAX_AGE_MS;
    let (mut removed, mut collect_git) = (false, false);
    for (i, p) in points.iter().enumerate() {
        if !(closed || p.created_at_ms < oldest || i >= MAX_POINTS || (low && i > 0)) {
            continue;
        }
        match p.kind {
            CheckpointKind::Btrfs => {
                let snapshot = dir.join(p.id.to_string());
                without_mounts(&snapshot)?;
                btrfs(&["subvolume", "delete"], &[&snapshot])?;
                match fs::remove_file(dir.join(format!("{}.manifest", p.id))) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(io_error(e)),
                }
            }
            CheckpointKind::Git => {
                output(git(&dir.join("git")).args(["update-ref", "-d", &reference(task, p.id)]))?;
                collect_git = true;
            }
        }
        removed = true;
    }
    if closed {
        without_mounts(dir)?;
        fs::remove_dir_all(dir).map_err(io_error)?;
    } else {
        let pending = dir.join("git-limpieza-pendiente");
        if collect_git {
            File::create(&pending).map_err(io_error)?;
        }
        if gc && pending.is_file() {
            collect_git_objects(dir)?;
            fs::remove_file(pending).map_err(io_error)?;
            removed = true;
        }
    }
    Ok(removed)
}

fn collect_git_objects(dir: &Path) -> Result<()> {
    match fs::remove_file(dir.join("index-captura")) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(e)),
    }
    let repo = dir.join("git");
    output(git(&repo).args(["reflog", "expire", "--expire=now", "--all"]))?;
    output(git(&repo).args(["prune", "--expire=now"]))?;
    Ok(())
}

pub(crate) fn purge(root: &Path, task: TaskId) -> Result<()> {
    if let Some(dir) = task_dir(root, task, false)? {
        prune_one(&dir, task, true, false, false)?;
    }
    Ok(())
}

pub(crate) fn maintain(
    root: &Path,
    active: &std::collections::HashSet<TaskId>,
    low: bool,
) -> Result<bool> {
    let dir = root.join(DIR);
    if !directory(&dir, false)? {
        return Ok(false);
    }
    let mut removed = false;
    for name in entries(&dir)? {
        if let Ok(task) = name.to_string_lossy().parse::<TaskId>()
            && let Some(dir) = task_dir(root, task, false)?
        {
            match prune_one(&dir, task, !active.contains(&task), low, true) {
                Ok(changed) => removed |= changed,
                Err(_) => {
                    tracing::warn!(task = %task, "no se pudieron limpiar los puntos de control")
                }
            }
        }
    }
    Ok(removed)
}

fn read_manifest(repo: &Path, spec: &str, dir: &Path) -> Result<Vec<Entry>> {
    let file = tempfile::tempfile_in(dir).map_err(io_error)?;
    output(
        git(repo)
            .args(["cat-file", "blob", spec])
            .stdout(file.try_clone().map_err(io_error)?),
    )?;
    let mut file = file;
    file.rewind().map_err(io_error)?;
    parse_manifest(file)
}

fn parse_manifest(file: File) -> Result<Vec<Entry>> {
    let entries: Vec<Entry> = serde_json::from_reader(BufReader::new(file))
        .map_err(|_| "no se pudo leer el manifiesto del punto".to_owned())?;
    for entry in &entries {
        checked_name(&entry.name)?;
    }
    Ok(entries)
}

fn checkout_tree(dir: &Path, tree: &str, dest: &Path, entries: &[Entry]) -> Result<()> {
    let repo = dir.join("git");
    let temp = tempfile::tempdir_in(dir).map_err(io_error)?;
    let index = temp.path().join("index");
    let mut prefix = dest.as_os_str().to_os_string();
    prefix.push("/");
    let cmd = || {
        let mut cmd = git(&repo);
        cmd.env("GIT_INDEX_FILE", &index)
            .env("GIT_WORK_TREE", dest)
            .current_dir(dest);
        cmd
    };
    output(cmd().args(["read-tree", tree]))?;
    output(
        cmd()
            .args(["checkout-index", "--all", "--prefix"])
            .arg(prefix),
    )?;
    let mut links = HashMap::new();
    for entry in entries {
        let path = dest.join(entry.path());
        match entry.kind {
            EntryKind::EmptyDir { mode } => {
                fs::create_dir_all(&path).map_err(io_error)?;
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(io_error)?;
            }
            EntryKind::Symlink => {}
            EntryKind::File { mode, link } => {
                if let Some(link) = link {
                    match links.entry(link) {
                        std::collections::hash_map::Entry::Vacant(slot) => {
                            slot.insert(path.clone());
                        }
                        std::collections::hash_map::Entry::Occupied(slot) => {
                            fs::remove_file(&path).map_err(io_error)?;
                            fs::hard_link(slot.get(), &path).map_err(io_error)?;
                        }
                    }
                }
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(io_error)?;
            }
        }
    }
    Ok(())
}

fn target(dir: &Path, task: TaskId, path: &Path, id: Uuid, dest: &Path) -> Result<Vec<Entry>> {
    let snapshot = dir.join(id.to_string());
    let repo = dir.join("git");
    let rf = reference(task, id);
    if !directory(&snapshot, false)?
        && git_text(git(&repo).args(["cat-file", "-t", &format!("{rf}:ficheros")]))
            .is_ok_and(|ty| ty == "tree")
    {
        let entries = read_manifest(&repo, &format!("{rf}:manifiesto"), dir)?;
        checkout_tree(dir, &format!("{rf}:ficheros"), dest, &entries)?;
        return Ok(entries);
    }

    // Los puntos existentes siguen siendo legibles. Para btrfs se prepara
    // solo la proyección no ignorada, conservando ACL y atributos extendidos.
    let old = tempfile::tempdir_in(dir).map_err(io_error)?;
    let source = if snapshot.is_dir() {
        snapshot.as_path()
    } else {
        let mut file = tempfile::tempfile_in(dir).map_err(io_error)?;
        output(
            git(&repo)
                .args(["cat-file", "blob", &format!("{rf}:worktree.tar")])
                .stdout(file.try_clone().map_err(io_error)?),
        )
        .map_err(|_| "el punto de control ya no está disponible".to_owned())?;
        file.rewind().map_err(io_error)?;
        extract(file, old.path())?;
        old.path()
    };
    without_mounts(source)?;
    let entries = match File::open(dir.join(format!("{id}.manifest"))) {
        Ok(file) => parse_manifest(file)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            selection(path, source, dir, None, &preview_budget())?
        }
        Err(e) => return Err(io_error(e)),
    };
    let names = input_file(dir, |file| {
        for entry in &entries {
            file.write_all(&entry.name)
                .and_then(|_| file.write_all(b"\0"))
                .map_err(io_error)?;
        }
        Ok(())
    })?;
    let mut file = tempfile::tempfile_in(dir).map_err(io_error)?;
    output(
        command("tar")
            .current_dir(source)
            .args([
                "--create",
                "--file=-",
                "--acls",
                "--xattrs",
                "--no-recursion",
                "--null",
                "--files-from=-",
            ])
            .stdin(names)
            .stdout(file.try_clone().map_err(io_error)?),
    )?;
    file.rewind().map_err(io_error)?;
    extract(file, dest)?;
    Ok(entries)
}

fn preview_budget() -> Budget {
    Budget {
        started: Instant::now(),
        timeout: Duration::MAX,
        max_bytes: u64::MAX,
    }
}

fn current(
    dir: &Path,
    task: TaskId,
    path: &Path,
    id: Uuid,
    omit: Option<&OsStr>,
) -> Result<(Vec<Entry>, String, String)> {
    let budget = preview_budget();
    let entries = selection(path, path, dir, omit, &budget)?;
    let tree = capture_tree(dir, path, &entries, &budget)?;
    let mut hash = Sha256::new();
    hash.update(task.as_bytes());
    hash.update(id.as_bytes());
    hash.update(tree.as_bytes());
    io::copy(&mut manifest_input(dir, &entries)?, &mut hash).map_err(io_error)?;
    Ok((entries, tree, format!("{:x}", hash.finalize())))
}

// El índice real protege los ignorados que sí están bajo seguimiento.
fn exclude_ignored(path: &Path, dir: &Path, entries: &mut Vec<Entry>) -> Result<()> {
    // check-ignore rechaza una ruta que atraviesa un enlace. En ese caso se
    // consulta el primer ancestro no directorio, sin seguirlo. Si está
    // incluido, la restauración puede sustituirlo por un directorio.
    let mut queries = Vec::with_capacity(entries.len());
    for entry in entries.iter() {
        let mut ancestor = PathBuf::new();
        let mut query = entry.name.clone();
        for part in entry.path().parent().into_iter().flat_map(Path::components) {
            ancestor.push(part);
            match fs::symlink_metadata(path.join(&ancestor)) {
                Ok(m) if !m.is_dir() => {
                    query = ancestor.as_os_str().as_bytes().to_vec();
                    break;
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(io_error(e)),
            }
        }
        // El prefijo ./ fuerza un nombre literal incluso si comienza por dos puntos.
        let mut literal = b"./".to_vec();
        literal.extend(query);
        queries.push(literal);
    }
    let names = input_file(dir, |file| {
        for query in &queries {
            file.write_all(query)
                .and_then(|_| file.write_all(b"\0"))
                .map_err(io_error)?;
        }
        Ok(())
    })?;
    let mut ignored = tempfile::tempfile_in(dir).map_err(io_error)?;
    let status = project_git(path)
        .args(["check-ignore", "-z", "--stdin"])
        .stdin(names)
        .stdout(ignored.try_clone().map_err(io_error)?)
        .stderr(Stdio::null())
        .status()
        .map_err(io_error)?;
    if !matches!(status.code(), Some(0 | 1)) {
        return Err("no se pudieron comprobar los ignorados antes de restaurar".into());
    }
    ignored.rewind().map_err(io_error)?;
    let ignored = nul_names(ignored).collect::<Result<HashSet<_>>>()?;
    let mut queries = queries.iter();
    entries.retain(|_| queries.next().is_some_and(|query| !ignored.contains(query)));
    Ok(())
}

fn move_without_replacing(from: &Path, to: &Path) -> io::Result<()> {
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        from,
        rustix::fs::CWD,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(Into::into)
}

fn ensure_parents(root: &Path, rel: &Path, made: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut pos = root.to_path_buf();
    for part in rel.parent().into_iter().flat_map(Path::components) {
        pos.push(part);
        match fs::symlink_metadata(&pos) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(io::Error::from(io::ErrorKind::NotADirectory)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&pos)?;
                made.push(pos.clone());
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub(crate) fn preview(
    root: &Path,
    task: TaskId,
    path: &Path,
    id: Uuid,
) -> Result<(String, String, bool)> {
    let dir = task_dir(root, task, false)?.ok_or("no hay puntos de control para esta tarea")?;
    let (entries, tree, token) = current(&dir, task, path, id, None)?;
    let temp = tempfile::tempdir_in(&dir).map_err(io_error)?;
    let actual = temp.path().join("actual");
    let wanted = temp.path().join("restaurado");
    fs::create_dir(&actual).map_err(io_error)?;
    fs::create_dir(&wanted).map_err(io_error)?;
    checkout_tree(&dir, &tree, &actual, &entries)?;
    let mut expected = target(&dir, task, path, id, &wanted)?;
    let all = expected.clone();
    exclude_ignored(path, &dir, &mut expected)?;
    let keep: HashSet<_> = expected.iter().map(|e| e.path()).collect();
    for entry in &all {
        if !keep.contains(entry.path()) {
            if matches!(entry.kind, EntryKind::EmptyDir { .. }) {
                fs::remove_dir(wanted.join(entry.path())).map_err(io_error)?;
            } else {
                fs::remove_file(wanted.join(entry.path())).map_err(io_error)?;
            }
        }
    }
    let mut child = git(&dir.join("git"))
        .current_dir(temp.path())
        .args([
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--",
            "actual",
            "restaurado",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(io_error)?;
    let mut buffer = Vec::new();
    let mut stdout = child.stdout.take().ok_or("no se pudo leer el diff")?;
    let read = (&mut stdout)
        .take((DIFF_LIMIT + 1) as u64)
        .read_to_end(&mut buffer);
    let drain = io::copy(&mut stdout, &mut io::sink());
    let status = child.wait().map_err(io_error)?;
    read.map_err(io_error)?;
    drain.map_err(io_error)?;
    if !matches!(status.code(), Some(0 | 1)) {
        return Err("no se pudo calcular el diff del punto de control".into());
    }
    let truncated = buffer.len() > DIFF_LIMIT;
    buffer.truncate(DIFF_LIMIT);
    let diff = String::from_utf8_lossy(&buffer)
        .chars()
        .filter(|&c| c == '\n' || c == '\t' || !c.is_control())
        .collect();
    Ok((token, diff, truncated))
}

pub(crate) fn restore(root: &Path, task: TaskId, path: &Path, id: Uuid, token: &str) -> Result<()> {
    let dir = task_dir(root, task, false)?.ok_or("no hay puntos de control para esta tarea")?;
    // El respaldo queda en el mismo subvolumen. Solo se mueven hojas incluidas,
    // nunca se renombra un árbol que pueda contener ficheros ignorados.
    let staging = tempfile::Builder::new()
        .prefix(".omabot-restaurar-")
        .tempdir_in(path)
        .map_err(io_error)?;
    let old = staging.path().join("anterior");
    let new = staging.path().join("nuevo");
    fs::create_dir(&old).map_err(io_error)?;
    fs::create_dir(&new).map_err(io_error)?;
    let mut wanted = target(&dir, task, path, id, &new)?;
    exclude_ignored(path, &dir, &mut wanted)?;
    let (entries, _, actual_token) = current(&dir, task, path, id, staging.path().file_name())?;
    if token != actual_token {
        return Err("el worktree ha cambiado. Vuelve a abrir la vista previa".into());
    }

    let mut moved_old = Vec::new();
    let mut moved_new = Vec::new();
    let mut made = Vec::new();
    let mut removed = BTreeMap::new();
    let mut parents = std::collections::BTreeSet::new();
    let result: io::Result<()> = (|| {
        for entry in &entries {
            let rel = entry.path();
            let from = path.join(rel);
            let back = old.join(rel);
            ensure_parents(&old, rel, &mut Vec::new())?;
            if matches!(entry.kind, EntryKind::EmptyDir { .. })
                && fs::read_dir(&from)?.next().is_some()
            {
                return Err(io::Error::from(io::ErrorKind::DirectoryNotEmpty));
            }
            move_without_replacing(&from, &back)?;
            moved_old.push(rel);
            parents.extend(
                rel.ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty()),
            );
        }
        // Solo se retiran directorios que impiden colocar una hoja del punto.
        // Si hay algo ignorado debajo, remove_dir falla y se revierte todo.
        for rel in parents.into_iter().rev() {
            if !wanted
                .iter()
                .any(|e| rel.starts_with(e.path()) && !matches!(e.kind, EntryKind::EmptyDir { .. }))
            {
                continue;
            }
            let full = path.join(rel);
            let mode = fs::symlink_metadata(&full)?.permissions();
            fs::remove_dir(&full)?;
            removed.insert(full, mode);
        }
        for entry in &wanted {
            let rel = entry.path();
            ensure_parents(path, rel, &mut made)?;
            // Una carpeta existente puede contener ignorados. No se toca.
            if matches!(entry.kind, EntryKind::EmptyDir { .. })
                && fs::symlink_metadata(path.join(rel)).is_ok_and(|m| m.is_dir())
            {
                continue;
            }
            move_without_replacing(&new.join(rel), &path.join(rel))?;
            moved_new.push(rel);
        }
        Ok(())
    })();
    if let Err(e) = result {
        let mut recovered = true;
        for rel in moved_new.into_iter().rev() {
            recovered &= move_without_replacing(&path.join(rel), &new.join(rel)).is_ok();
        }
        for folder in made.into_iter().rev() {
            recovered &= fs::remove_dir(folder).is_ok();
        }
        for folder in removed.keys() {
            recovered &= fs::create_dir(folder).is_ok();
        }
        for rel in moved_old {
            recovered &= move_without_replacing(&old.join(rel), &path.join(rel)).is_ok();
        }
        for (folder, mode) in removed.into_iter().rev() {
            recovered &= fs::set_permissions(folder, mode).is_ok();
        }
        if !recovered {
            let path = staging.keep();
            return Err(format!(
                "restauración incompleta. Se conservó el respaldo en {}",
                path.display()
            ));
        }
        return Err(io_error(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashSet,
        time::{Duration, Instant},
    };

    #[test]
    fn retention_removes_old_points_and_reclaims_git_objects_under_pressure() {
        let root = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let task = Uuid::now_v7();
        let dir = task_dir(root.path(), task, true).unwrap().unwrap();
        let git_dir = dir.join("git");
        crate::worktrees::tests::git_in(wt.path(), &["init", "-q"]);
        let time = Duration::from_secs(u64::try_from(now_ms() - MAX_AGE_MS - 1000).unwrap() / 1000);
        let expired = Uuid::new_v7(uuid::Timestamp::from_unix(
            uuid::NoContext,
            time.as_secs(),
            0,
        ));
        let current = Uuid::now_v7();
        let latest = Uuid::now_v7();
        for (i, id) in [expired, current, latest].into_iter().enumerate() {
            fs::write(wt.path().join("fichero"), i.to_string()).unwrap();
            let budget = preview_budget();
            let entries = selection(wt.path(), wt.path(), &dir, None, &budget).unwrap();
            capture_git(&dir, wt.path(), task, id, &entries, &budget).unwrap();
        }
        let old_commit =
            git_text(git(&git_dir).args(["rev-parse", &reference(task, current)])).unwrap();
        let active = HashSet::from([task]);
        assert!(maintain(root.path(), &active, false).unwrap());
        assert_eq!(
            list(root.path(), task)
                .unwrap()
                .iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            [latest, current]
        );
        assert!(maintain(root.path(), &active, true).unwrap());
        assert_eq!(list(root.path(), task).unwrap()[0].id, latest);
        assert!(git_text(git(&git_dir).args(["cat-file", "-t", &old_commit])).is_err());
        assert!(maintain(root.path(), &HashSet::new(), false).unwrap());
        assert!(!dir.exists());
    }

    #[test]
    fn unchanged_files_share_blobs_across_points() {
        let root = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        crate::worktrees::tests::git_in(wt.path(), &["init", "-q"]);
        let task = Uuid::now_v7();
        let dir = task_dir(root.path(), task, true).unwrap().unwrap();
        let repo = dir.join("git");
        let stable = wt.path().join("sin cambios");
        fs::write(stable, b"conservar exactamente\r\n").unwrap();
        let change = wt.path().join("cambio");
        let capture = |text| {
            fs::write(&change, text).unwrap();
            let id = Uuid::now_v7();
            let budget = preview_budget();
            let entries = selection(wt.path(), wt.path(), &dir, None, &budget).unwrap();
            capture_git(&dir, wt.path(), task, id, &entries, &budget).unwrap();
            let resolve = |name| {
                git_text(git(&repo).args([
                    "rev-parse",
                    &format!("{}:ficheros/{name}", reference(task, id)),
                ]))
                .unwrap()
            };
            (resolve("sin cambios"), resolve("cambio"))
        };
        let (old_stable, old_changed) = capture("antes");
        let (new_stable, new_changed) = capture("después");
        assert_eq!(old_stable, new_stable);
        assert_ne!(old_changed, new_changed);
    }

    #[test]
    fn time_budget_kills_a_running_capture_command() {
        let dir = tempfile::tempdir().unwrap();
        let budget = Budget {
            started: Instant::now(),
            timeout: Duration::from_millis(50),
            max_bytes: u64::MAX,
        };
        let error = budget
            .run(dir.path(), command("sleep").arg("30"))
            .unwrap_err();
        assert_eq!(error, TIME_LIMIT);
    }

    #[test]
    fn tracked_socket_is_rejected_before_hashing() {
        let dir = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        crate::worktrees::tests::git_in(wt.path(), &["init", "-q"]);
        let file = wt.path().join("fichero");
        fs::write(&file, "contenido").unwrap();
        crate::worktrees::tests::git_in(wt.path(), &["add", "fichero"]);
        fs::remove_file(&file).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(file).unwrap();
        let error =
            selection(wt.path(), wt.path(), dir.path(), None, &preview_budget()).unwrap_err();
        assert!(error.contains("socket"));
    }

    #[test]
    #[ignore = "requiere btrfs con creación y borrado de instantáneas sin privilegios"]
    fn native_snapshot_is_read_only_restorable_and_under_100_ms() {
        let root = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        crate::worktrees::tests::git_in(repo.path(), &["init", "-q"]);
        fs::write(repo.path().join("fichero"), "original").unwrap();
        crate::worktrees::tests::git_in(repo.path(), &["add", "."]);
        crate::worktrees::tests::git_in(repo.path(), &["commit", "-qm", "inicio"]);
        let task = Uuid::now_v7();
        let wt = crate::worktrees::create(root.path(), repo.path(), task, "Prueba", None)
            .unwrap()
            .path;
        let dir = task_dir(root.path(), task, true).unwrap().unwrap();
        assert!(
            btrfs_available(&dir),
            "el montaje no permite borrar instantáneas sin privilegios"
        );
        let id = Uuid::now_v7();
        let start = Instant::now();
        create(root.path(), task, &wt, id, CheckpointPolicy::default()).unwrap();
        let elapsed = start.elapsed();
        eprintln!("Punto btrfs completo: {} ms", elapsed.as_millis());
        assert!(elapsed < Duration::from_millis(100), "{elapsed:?}");
        assert_eq!(
            list(root.path(), task).unwrap()[0].kind,
            CheckpointKind::Btrfs
        );
        assert_eq!(
            btrfs(
                &["property", "get"],
                &[&dir.join(id.to_string()), Path::new("ro")]
            )
            .unwrap(),
            b"ro=true\n"
        );
        fs::write(wt.join("fichero"), "cambio").unwrap();
        let (token, _, _) = preview(root.path(), task, &wt, id).unwrap();
        restore(root.path(), task, &wt, id, &token).unwrap();
        assert_eq!(fs::read_to_string(wt.join("fichero")).unwrap(), "original");
        purge(root.path(), task).unwrap();
    }
}
