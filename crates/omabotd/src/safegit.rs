//! Git endurecido (#339): toda orden `git` que el daemon lanza sobre un repositorio pasa por
//! [`git`] o [`git_dir`], que la arman sin ejecutar la configuración que controla el
//! repositorio. Un repositorio en revisión (o una rama envenenada) no puede ejecutar código
//! en la máquina solo por crear el worktree de una tarea, confirmar o empujar.
//!
//! Qué se anula, con `-c` (pesa más que cualquier fichero de configuración) y con variables
//! de entorno (pesan más que la configuración):
//!
//! - hooks: `core.hooksPath=/dev/null` (ni `post-checkout`, ni `pre-commit`, ni `pre-push`);
//! - `core.fsmonitor=false`;
//! - filtros clean/smudge/process de `.gitattributes`: todo driver `filter.<nombre>.*`
//!   configurado se vacía (sin `required`), salvo el de Git LFS con sus valores estándar
//!   (`git lfs install`), que se respeta con `GIT_LFS_SKIP_SMUDGE=1`: solo punteros;
//! - drivers externos de fusión: se dejan sus ficheros en conflicto sin ejecutar el driver;
//! - firma (`commit.gpgSign`, `tag.gpgSign`, `push.gpgSign`): ejecutaría `gpg.program`;
//! - submódulos: `submodule.recurse=false`, `protocol.file.allow=user` y
//!   `protocol.ext.allow=never`;
//! - editor, paginador y editor de secuencias: `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR` y
//!   `GIT_PAGER` inofensivos;
//! - órdenes de la configuración local del repositorio (`.git/config` o la del worktree):
//!   `credential.*helper`, `core.askPass` y `core.sshCommand` solo valen si vienen de la
//!   configuración del sistema o de la persona (`--system`, `--global`); los de ámbito
//!   `local`/`worktree` se descartan, igual que `remote.*.uploadpack`/`receivepack`.
//!
//! No se toca `safe.directory`: git solo lo lee del sistema, de la persona o de `-c`, y aquí
//! no se amplía.
//!
//! Los motores (Claude Code, Codex…) lanzan su propio git dentro del worktree: eso no pasa por
//! aquí. [`engine_env`] les da la misma configuración por `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_n`
//! (git ≥ 2.31), sin tocar la configuración compartida del repositorio. Es una defensa de
//! buena fe: un motor puede deshacerla (`env -u`), y por eso los permisos del motor siguen
//! siendo la barrera de verdad.

use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::{net::UnixStream, process::CommandExt};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Valores estándar del driver de Git LFS (`git lfs install`): el único filtro que se respeta.
const LFS_STANDARD: &[(&str, &str)] = &[
    ("filter.lfs.process", "git-lfs filter-process"),
    ("filter.lfs.smudge", "git-lfs smudge -- %f"),
    ("filter.lfs.clean", "git-lfs clean -- %f"),
    ("filter.lfs.required", "true"),
];

/// Configuración fija, siempre la misma.
const FIXED: &[(&str, &str)] = &[
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("submodule.recurse", "false"),
    ("protocol.file.allow", "user"),
    ("protocol.ext.allow", "never"),
    ("commit.gpgSign", "false"),
    ("tag.gpgSign", "false"),
    ("push.gpgSign", "false"),
];

/// Entorno fijo de toda orden git del daemon.
const FIXED_ENV: &[(&str, &str)] = &[
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_LFS_SKIP_SMUDGE", "1"),
    ("GIT_EDITOR", "true"),
    ("GIT_SEQUENCE_EDITOR", "true"),
    ("GIT_PAGER", "cat"),
];

/// Claves de la configuración que pueden ejecutar órdenes y se revisan una a una.
const RISKY_KEYS: &str = r"^(merge\..+\.driver|filter\..+\.(smudge|clean|process|required)|credential\.(.+\.)?helper|core\.(sshcommand|askpass)|remote\..+\.(uploadpack|receivepack))$";

/// Orden `git -C dir` endurecida (ver el módulo).
pub(crate) fn git(dir: &Path) -> Command {
    let overrides = Overrides::read(|c| {
        c.arg("-C").arg(dir);
    });
    let mut c = Command::new("git");
    c.arg("-C").arg(dir);
    overrides.apply(&mut c);
    c
}

/// Solo para rev-parse y worktree list: no consultan filtros ni ejecutan los
/// drivers del repositorio. La configuración fija evita una consulta previa
/// sin plazo para preparar el comando.
pub(crate) fn git_for_checkout_query(dir: &Path) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("git");
    c.arg("-C")
        .arg(dir)
        .envs(FIXED_ENV.iter().copied())
        .env("LC_ALL", "C");
    for (key, value) in FIXED {
        c.args(["-c", &format!("{key}={value}")]);
    }
    c
}

/// Variante para consultas de paneles: sin actualizaciones oportunistas del índice,
/// descargas de clones parciales ni escrituras de Git LFS al comparar ficheros.
pub(crate) fn git_for_inspection(dir: &Path) -> Command {
    let mut c = git(dir);
    c.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.required=false",
        ]);
    c
}

/// Orden literal que el puente puede devolver al motor para una consulta Git sin opciones.
pub(crate) fn engine_read_command(dir: &Path, root: &Path, sub: &str) -> Option<String> {
    if !matches!(sub, "status" | "log") {
        return None;
    }
    engine_read_with_args(dir, root, sub, &[], None)
}

/// Índices de revisiones que se fijan a commits, y rutas desde la raíz si hay parche.
pub(crate) struct ReadScope {
    pub revisions: Vec<usize>,
    pub files: Vec<String>,
}

const READ_DEADLINE: Duration = Duration::from_secs(3);

/// Plazo compartido por todas las sondas de una autorización. No se bloquea
/// leyendo un pipe que un descendiente podría dejar abierto indefinidamente.
fn engine_query_output(mut command: Command, deadline: Instant) -> Option<Output> {
    const MAX_OUTPUT: usize = 256 * 1024;
    let (mut stdout, stdout_write) = UnixStream::pair().ok()?;
    let (mut stderr, stderr_write) = UnixStream::pair().ok()?;
    stdout.set_nonblocking(true).ok()?;
    stderr.set_nonblocking(true).ok()?;
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(stdout_write)))
        .stderr(Stdio::from(OwnedFd::from(stderr_write)))
        .spawn()
        .ok()?;
    drop(command); // Los extremos de escritura solo deben quedar en el hijo.
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut eof = [false; 2];
    let mut buffer = [0; 8192];
    'query: while Instant::now() < deadline {
        let mut progress = false;
        for (i, (stream, bytes)) in [(&mut stdout, &mut out), (&mut stderr, &mut err)]
            .into_iter()
            .enumerate()
        {
            if eof[i] {
                continue;
            }
            match stream.read(&mut buffer) {
                Ok(0) => eof[i] = true,
                Ok(n) if bytes.len() + n <= MAX_OUTPUT => {
                    bytes.extend_from_slice(&buffer[..n]);
                    progress = true;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                _ => break 'query,
            }
        }
        // No recoger al líder hasta cerrar ambas salidas: su PID identifica
        // el grupo si hay que matar también a un descendiente.
        if eof == [true; 2] {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return Some(Output {
                        status,
                        stdout: out,
                        stderr: err,
                    });
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
        if !progress {
            std::thread::sleep(
                Duration::from_millis(5).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
    use rustix::process::{Pid, Signal, kill_process_group};
    let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
    let _ = child.wait();
    None
}

/// Variante para las opciones y operandos ya validados por el catálogo del programador.
pub(crate) fn engine_read_with_args(
    dir: &Path,
    root: &Path,
    sub: &str,
    operands: &[String],
    scope: Option<&ReadScope>,
) -> Option<String> {
    engine_read_with_git(
        dir,
        root,
        sub,
        operands,
        scope,
        "/usr/bin/git",
        READ_DEADLINE,
    )
}

fn engine_read_with_git(
    dir: &Path,
    root: &Path,
    sub: &str,
    operands: &[String],
    scope: Option<&ReadScope>,
    git: &str,
    timeout: Duration,
) -> Option<String> {
    // Mismo ejecutable y mismo entorno al inspeccionar la configuración y al ejecutar.
    // No se heredan GIT_DIR, GIT_CONFIG_PARAMETERS, GIT_EXTERNAL_DIFF, PATH, etc.
    const ENV: &[&str] = &[
        "PATH=/usr/bin:/bin",
        "GIT_CONFIG_NOSYSTEM=1",
        "GIT_CONFIG_GLOBAL=/dev/null",
        "GIT_ATTR_NOSYSTEM=1",
        "GIT_OPTIONAL_LOCKS=0",
        "GIT_NO_LAZY_FETCH=1",
        "GIT_ALLOW_PROTOCOL=",
        "GIT_TERMINAL_PROMPT=0",
    ];
    let dir = dir.to_str()?;
    let root = root.to_str()?;
    if dir.chars().chain(root.chars()).any(char::is_control) {
        return None;
    }
    let base = [
        git,
        "--no-replace-objects",
        "--no-pager",
        "--no-optional-locks",
        "-C",
        dir,
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "submodule.recurse=false",
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "log.follow=false",
    ];
    let deadline = Instant::now() + timeout;
    let probe = |args: &[&str]| {
        let mut command = Command::new("/usr/bin/env");
        command.arg("-i").args(ENV).args(base).args(args);
        engine_query_output(command, deadline)
    };
    let top = probe(&["rev-parse", "--show-toplevel"])?;
    if !top.status.success()
        || !top.stderr.is_empty()
        || top.stdout.strip_suffix(b"\n")? != root.as_bytes()
    {
        return None;
    }
    let keys = probe(&[
        "config",
        "--null",
        "--name-only",
        "--get-regexp",
        r"^filter\..+\.(clean|smudge|process|required)$",
    ])?;
    if !keys.stderr.is_empty()
        || (!keys.status.success() && !(keys.status.code() == Some(1) && keys.stdout.is_empty()))
    {
        return None;
    }

    let query = |args: &[&str]| {
        let out = probe(args)?;
        (out.status.success() && out.stderr.is_empty()).then_some(out.stdout)
    };
    let commit = |name: &str| {
        let oid = query(&["rev-parse", "--verify", "--end-of-options", name])?;
        let oid = std::str::from_utf8(&oid).ok()?.strip_suffix('\n')?;
        if !object_id(oid) || query(&["cat-file", "-t", oid])? != b"commit\n" {
            return None;
        }
        Some(oid.to_owned())
    };
    let mut operands = operands.to_vec();
    let content = scope.is_some_and(|scope| !scope.files.is_empty());
    if let Some(scope) = scope {
        let mut commits = Vec::new();
        for &i in &scope.revisions {
            let operand = operands.get_mut(i)?;
            *operand = commit(operand)?;
            commits.push(operand.clone());
        }
        if sub == "show" && commits.is_empty() {
            let head = commit("HEAD")?;
            let at = operands
                .iter()
                .position(|word| word == "--")
                .unwrap_or(operands.len());
            operands.insert(at, head.clone());
            commits.push(head);
        }
        if content {
            let files = &scope.files;
            if sub == "diff" {
                if commits.is_empty()
                    && operands
                        .iter()
                        .take_while(|w| *w != "--")
                        .any(|w| matches!(w.as_str(), "--cached" | "--staged"))
                {
                    let head = commit("HEAD")?;
                    let at = operands.iter().position(|word| word == "--")?;
                    operands.insert(at, head.clone());
                    commits.push(head);
                }
                let mut index = vec![
                    "-C",
                    root,
                    "--literal-pathspecs",
                    "ls-files",
                    "--stage",
                    "-z",
                    "--",
                ];
                index.extend(files.iter().map(String::as_str));
                if !regular_git_paths(&query(&index)?, files) {
                    return None;
                }
            } else if sub == "show" {
                // El parche puede incluir los lados anteriores, también en un merge.
                let parents = query(&["rev-list", "--parents", "-n", "1", commits.first()?])?;
                let mut ids = std::str::from_utf8(&parents).ok()?.split_ascii_whitespace();
                if ids.next()? != commits.first()? {
                    return None;
                }
                for parent in ids {
                    if !object_id(parent) {
                        return None;
                    }
                    commits.push(parent.to_owned());
                }
            } else {
                return None;
            }
            for oid in &commits {
                let mut tree = vec![
                    "-C",
                    root,
                    "--literal-pathspecs",
                    "ls-tree",
                    "-z",
                    oid,
                    "--",
                ];
                tree.extend(files.iter().map(String::as_str));
                if !regular_git_paths(&query(&tree)?, files) {
                    return None;
                }
            }
        }
    }
    if Instant::now() >= deadline {
        return None;
    }

    let mut args = vec!["/usr/bin/env", "-i"];
    args.extend_from_slice(ENV);
    args.extend(base);
    let mut filters = Vec::new();
    for key in std::str::from_utf8(&keys.stdout)
        .ok()?
        .split_terminator('\0')
    {
        if key.is_empty() || key.chars().any(char::is_control) || key.contains('=') {
            return None;
        }
        let value = if key.ends_with(".required") {
            "false"
        } else {
            ""
        };
        filters.push(format!("{key}={value}"));
    }
    filters.sort_unstable();
    filters.dedup();
    for filter in &filters {
        args.extend(["-c", filter]);
    }
    if content {
        args.push("--literal-pathspecs");
    }
    args.push(sub);
    args.extend_from_slice(match sub {
        "status" => &["--ignore-submodules=all"],
        "diff" => &[
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--submodule=short",
        ],
        "log" | "show" => &[
            "--no-show-signature",
            "--no-notes",
            "--no-use-mailmap",
            "--pretty=medium",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--submodule=short",
        ],
        "branch" | "rev-parse" => &[],
        _ => return None,
    });
    if content {
        args.push("--no-renames");
    }
    args.extend(operands.iter().map(String::as_str));
    let shell = args
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ");
    (shell.len() <= 16_384).then_some(shell)
}

pub(crate) fn object_id(word: &str) -> bool {
    matches!(word.len(), 40 | 64) && word.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Exige el mismo nombre regular en ambos lados del parche. Una ausencia
/// puede ser una alta, una baja o un renombre desde una ruta protegida.
fn regular_git_paths(bytes: &[u8], files: &[String]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    if !text.ends_with('\0') {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    for entry in text.split_terminator('\0') {
        let Some((header, path)) = entry.split_once('\t') else {
            return false;
        };
        if !matches!(header.split(' ').next(), Some("100644" | "100755"))
            || !files.iter().any(|file| file == path)
        {
            return false;
        }
        seen.insert(path);
    }
    files.iter().all(|file| seen.contains(file.as_str()))
}

/// Orden `git --git-dir <dir>` endurecida, para hablar con el directorio común de git.
pub(crate) fn git_dir(git_dir: &Path) -> Command {
    let overrides = Overrides::read(|c| {
        c.arg("--git-dir").arg(git_dir);
    });
    let mut c = Command::new("git");
    c.arg("--git-dir").arg(git_dir);
    overrides.apply(&mut c);
    c
}

/// Entorno para el motor de un bot que trabaja en el worktree `dir`: la misma configuración
/// endurecida por `GIT_CONFIG_COUNT` (se suma a la que ya traiga el entorno del daemon, que
/// se repite para que valga también con un entorno limpio).
pub fn engine_env(dir: &Path) -> Vec<(String, String)> {
    let overrides = Overrides::read(|c| {
        c.arg("-C").arg(dir);
    });
    let start: usize = std::env::var("GIT_CONFIG_COUNT")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    // Las entradas que ya trae el entorno van también, para que la lista se baste sola
    // aunque el motor limpie el entorno (ACP).
    let mut env: Vec<(String, String)> = Vec::new();
    for i in 0..start {
        for var in ["GIT_CONFIG_KEY", "GIT_CONFIG_VALUE"] {
            let name = format!("{var}_{i}");
            env.push((name.clone(), std::env::var(&name).unwrap_or_default()));
        }
    }
    for (i, (k, v)) in overrides.config.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{}", start + i), k.clone()));
        env.push((format!("GIT_CONFIG_VALUE_{}", start + i), v.clone()));
    }
    env.push((
        "GIT_CONFIG_COUNT".into(),
        (start + overrides.config.len()).to_string(),
    ));
    env.push(("GIT_LFS_SKIP_SMUDGE".into(), "1".into()));
    if let Some(ssh) = overrides.ssh_command {
        env.push(("GIT_SSH_COMMAND".into(), ssh));
    }
    env
}

/// Lo que se añade a una orden git: pares `clave=valor` y, si hace falta, `GIT_SSH_COMMAND`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Overrides {
    config: Vec<(String, String)>,
    ssh_command: Option<String>,
}

/// Una entrada de `git config --show-scope -z --get-regexp`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    scope: String,
    key: String,
    value: String,
}

impl Entry {
    /// Viene del repositorio (`.git/config`, `config.worktree` o un `include` suyo).
    fn is_from_repo(&self) -> bool {
        matches!(self.scope.as_str(), "local" | "worktree")
    }
}

impl Overrides {
    /// Lee la configuración con riesgo (sin ejecutar nada: `git config` solo lee ficheros) y
    /// calcula qué anular. `target` pone `-C dir` o `--git-dir dir`.
    fn read(target: impl FnOnce(&mut Command)) -> Self {
        let mut c = Command::new("git");
        target(&mut c);
        for (k, v) in FIXED_ENV {
            c.env(k, v);
        }
        c.args(["config", "--show-scope", "-z", "--get-regexp", RISKY_KEYS]);
        // Sin coincidencias, `git config` sale con 1: no es un error.
        let entries = c
            .output()
            .map(|o| parse_entries(&o.stdout))
            .unwrap_or_default();
        Self::from_entries(&entries)
    }

    fn from_entries(entries: &[Entry]) -> Self {
        let mut config: Vec<(String, String)> = FIXED
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let mut ssh_command = None;
        // Claves en orden de aparición, sin repetir.
        let mut keys: Vec<&str> = Vec::new();
        for e in entries {
            if !keys.contains(&e.key.as_str()) {
                keys.push(&e.key);
            }
        }
        for key in keys {
            let values: Vec<&Entry> = entries.iter().filter(|e| e.key == key).collect();
            if key.starts_with("merge.") {
                // No se ejecutan drivers externos al integrar la base. Dejan el fichero
                // en conflicto para resolverlo a mano, en vez de aceptar una versión.
                config.push((key.to_owned(), "false".into()));
                continue;
            }
            if key.starts_with("filter.") {
                let standard_lfs = LFS_STANDARD.iter().any(|(k, _)| *k == key)
                    && values
                        .iter()
                        .all(|e| LFS_STANDARD.contains(&(key, e.value.trim())));
                if standard_lfs {
                    continue;
                }
                let neutral = if key.ends_with(".required") {
                    "false"
                } else {
                    ""
                };
                config.push((key.to_owned(), neutral.to_owned()));
                continue;
            }
            if !values.iter().any(|e| e.is_from_repo()) {
                continue;
            }
            let trusted: Vec<&str> = values
                .iter()
                .filter(|e| !e.is_from_repo())
                .map(|e| e.value.as_str())
                .collect();
            if key == "core.sshcommand" {
                // Vacío no vale como «sin orden»: se fija la del sistema o `ssh`.
                ssh_command = Some(trusted.last().copied().unwrap_or("ssh").to_owned());
            } else if key.starts_with("credential.") {
                // Lista: un valor vacío la vacía y se vuelven a poner los de confianza.
                config.push((key.to_owned(), String::new()));
                config.extend(trusted.iter().map(|v| (key.to_owned(), (*v).to_owned())));
            } else if key == "core.askpass" {
                config.push((
                    key.to_owned(),
                    trusted.last().copied().unwrap_or("").to_owned(),
                ));
            } else if let Some(default) = key.rsplit('.').next().and_then(|k| match k {
                "uploadpack" => Some("git-upload-pack"),
                "receivepack" => Some("git-receive-pack"),
                _ => None,
            }) {
                let value = trusted.last().copied().unwrap_or(default);
                config.push((key.to_owned(), value.to_owned()));
            }
        }
        Self {
            config,
            ssh_command,
        }
    }

    fn apply(&self, c: &mut Command) {
        for (k, v) in FIXED_ENV {
            c.env(k, v);
        }
        for (k, v) in &self.config {
            c.arg("-c").arg(format!("{k}={v}"));
        }
        if let Some(ssh) = &self.ssh_command {
            c.env("GIT_SSH_COMMAND", ssh);
        }
    }
}

/// `scope\0clave\nvalor\0…` (sin `\n` si la clave no tiene valor).
fn parse_entries(out: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(out);
    let mut parts = text.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(rest)) = (parts.next(), parts.next()) {
        if scope.is_empty() {
            break;
        }
        let (key, value) = rest.split_once('\n').unwrap_or((rest, ""));
        entries.push(Entry {
            scope: scope.to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(scope: &str, key: &str, value: &str) -> Entry {
        Entry {
            scope: scope.into(),
            key: key.into(),
            value: value.into(),
        }
    }

    fn has(o: &Overrides, key: &str, value: &str) -> bool {
        o.config.iter().any(|(k, v)| k == key && v == value)
    }

    #[test]
    fn rewritten_git_reads_do_not_run_external_helpers() {
        use crate::worktrees::tests::{Repo, git_in};
        use std::fs;

        let repo = Repo::new();
        let dir = repo.path().canonicalize().unwrap();
        fs::write(
            dir.join(".gitattributes"),
            "*.txt filter=marca diff=marca\n",
        )
        .unwrap();
        fs::write(dir.join("nota.txt"), "primera\n").unwrap();
        git_in(&dir, &["add", ".gitattributes", "nota.txt"]);
        git_in(&dir, &["commit", "-qm", "nota"]);
        fs::write(dir.join("nota.txt"), "segunda\n").unwrap();
        git_in(&dir, &["commit", "-qam", "actualiza nota"]);
        fs::write(dir.join("nota.txt"), "tercera\n").unwrap();

        let helper = dir.join("auxiliar");
        let marker = dir.join("invocado");
        crate::test_scripts::write_executable(
            &helper,
            &format!("#!/bin/sh\nprintf prueba > '{}'\n", marker.display()),
        );
        for key in [
            "core.fsmonitor",
            "filter.marca.clean",
            "filter.marca.process",
            "filter.marca.smudge",
            "diff.marca.textconv",
            "diff.marca.command",
            "diff.external",
            "core.pager",
            "gpg.program",
        ] {
            git_in(&dir, &["config", key, helper.to_str().unwrap()]);
        }
        git_in(&dir, &["config", "filter.marca.required", "true"]);
        git_in(&dir, &["config", "log.showSignature", "true"]);
        git_in(&dir, &["config", "log.follow", "true"]);
        git_in(&dir, &["config", "format.pretty", "format:%s"]);
        git_in(&dir, &["config", "core.hooksPath", dir.to_str().unwrap()]);
        fs::copy(&helper, dir.join("post-index-change")).unwrap();

        let ctx = crate::floor::FloorCtx {
            task_worktree: Some(dir.clone()),
            ..Default::default()
        };
        for (request, expected) in [
            ("git status", "nota.txt"),
            ("git status --short", " M nota.txt"),
            ("git diff -- nota.txt", "tercera"),
            ("git diff --stat", "nota.txt"),
            ("git show --stat", "commit "),
            ("git show HEAD -- nota.txt", "segunda"),
            ("git log", "commit "),
            ("git log -n 1 --oneline", "nota"),
            ("git branch --show-current", "main"),
        ] {
            let (_, cmd) = crate::floor::developer_command(request, &ctx).unwrap();
            assert!(cmd.contains("'--no-pager'"), "{cmd}");
            assert!(cmd.contains("'--no-optional-locks'"), "{cmd}");
            assert!(cmd.contains("core.hooksPath=/dev/null"), "{cmd}");
            assert!(cmd.contains("filter.marca.process="), "{cmd}");
            assert!(cmd.contains("filter.marca.required=false"), "{cmd}");
            let result = Command::new("sh")
                .args(["-c", &cmd])
                .env("GIT_EXTERNAL_DIFF", &helper)
                .output()
                .unwrap();
            assert!(result.status.success(), "{request}: {result:?}");
            assert!(!marker.exists(), "{request} ejecutó un auxiliar");
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(stdout.contains(expected), "{request}: {stdout}");
        }
        let nested = dir.join("otro");
        fs::create_dir(&nested).unwrap();
        git_in(&nested, &["init", "-q"]);
        assert!(engine_read_command(&nested, &dir, "status").is_none());
    }

    #[test]
    fn stalled_git_probe_does_not_authorize_and_is_reaped() {
        use rustix::io::Errno;
        use rustix::process::{Pid, test_kill_process};
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        crate::test_scripts::write_executable(
            &git,
            r#"#!/bin/sh
printf '%s' "$$" > "$5/pid"
exec /usr/bin/sleep 60
"#,
        );
        let start = Instant::now();
        assert!(
            engine_read_with_git(
                dir.path(),
                dir.path(),
                "status",
                &[],
                None,
                git.to_str().unwrap(),
                Duration::from_millis(300),
            )
            .is_none()
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        let raw_pid = fs::read_to_string(dir.path().join("pid"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            test_kill_process(Pid::from_raw(raw_pid).unwrap()),
            Err(Errno::SRCH)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stalled_git_probe_kills_descendant_holding_output_open() {
        use std::{fs, thread};

        const SUPERVISOR: &str = "OMABOT_TEST_SAFEGIT_SUPERVISOR";
        const TIMEOUT: Duration = Duration::from_secs(5);
        if std::env::var_os(SUPERVISOR).is_none() {
            let result = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "safegit::tests::stalled_git_probe_kills_descendant_holding_output_open",
                    "--nocapture",
                ])
                .env(SUPERVISOR, "1")
                .output()
                .unwrap();
            assert!(
                result.status.success()
                    && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
                "Falló el supervisor: {}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }

        // El subreaper solo afecta a este proceso, que ejecuta una única prueba.
        // SAFETY: prctl recibe únicamente valores enteros para esta operación.
        let subreaper = unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };
        assert_eq!(subreaper, 0);

        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        crate::test_scripts::write_executable(
            &git,
            r#"#!/bin/sh
root=$5
shift 15
case "$1 $2" in
    'rev-parse --show-toplevel')
        printf '%s\n' "$root"
        if [ -f "$root/stall" ]; then
            # Salida natural de respaldo si la consulta no mata al descendiente.
            /usr/bin/sleep 15 &
            printf '%s %s\n' "$$" "$!" > "$root/pids"
        fi
        ;;
    'config --null') exit 1 ;;
    *) exit 2 ;;
esac
"#,
        );

        let authorize = || {
            engine_read_with_git(
                dir.path(),
                dir.path(),
                "status",
                &[],
                None,
                git.to_str().unwrap(),
                TIMEOUT,
            )
        };
        assert!(
            authorize().is_some(),
            "el Git simulado debe autorizar sin bloqueo"
        );
        fs::write(dir.path().join("stall"), []).unwrap();

        let state = |pid: i32| {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            stat.rsplit_once(") ")?.1.chars().next()
        };
        let (observed, probe) = thread::scope(|scope| {
            let probe = scope.spawn(|| {
                let start = Instant::now();
                let result = authorize();
                (result, start.elapsed())
            });
            let mut observed = None;
            while !probe.is_finished() {
                if let Some((leader, child)) = fs::read_to_string(dir.path().join("pids"))
                    .ok()
                    .and_then(|pids| {
                        let (leader, child) = pids.trim().split_once(' ')?;
                        Some((leader.parse::<i32>().ok()?, child.parse::<i32>().ok()?))
                    })
                    && state(leader) == Some('Z')
                    && matches!(state(child), Some('R' | 'S' | 'D'))
                    && fs::read_link(format!("/proc/{child}/fd/1"))
                        .is_ok_and(|fd| fd.as_os_str().as_encoded_bytes().starts_with(b"socket:["))
                {
                    observed = Some(child);
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            (observed, probe.join())
        });

        // Recoge al huérfano antes de cualquier aserción, incluso si la sonda
        // falla. Si no recibió SIGKILL, el sleep termina por sí solo.
        let mut status = 0;
        let reaped = loop {
            // SAFETY: status es un puntero válido y el supervisor no tiene
            // otros hijos una vez devuelta la sonda.
            let pid = unsafe { libc::waitpid(-1, &mut status, 0) };
            if pid != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                break pid;
            }
        };
        let (result, elapsed) = probe.unwrap();
        assert_eq!(
            observed,
            Some(reaped),
            "no se observó al descendiente vivo tras salir el líder"
        );
        assert!(libc::WIFSIGNALED(status));
        assert_eq!(libc::WTERMSIG(status), libc::SIGKILL);
        assert!(
            elapsed >= TIMEOUT,
            "la sonda devolvió antes del plazo: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(12),
            "la sonda esperó al cierre natural: {elapsed:?}"
        );
        assert!(result.is_none(), "la sonda vencida concedió el permiso");
    }

    #[test]
    fn parses_scoped_entries() {
        let out = b"global\0credential.helper\nstore\0local\0core.sshcommand\nevil\0local\0filter.x.required\0";
        assert_eq!(
            parse_entries(out),
            [
                entry("global", "credential.helper", "store"),
                entry("local", "core.sshcommand", "evil"),
                entry("local", "filter.x.required", ""),
            ]
        );
        assert!(parse_entries(b"").is_empty());
    }

    #[test]
    fn fixed_hardening_is_always_there() {
        let o = Overrides::from_entries(&[]);
        assert!(has(&o, "core.hooksPath", "/dev/null"));
        assert!(has(&o, "core.fsmonitor", "false"));
        assert!(has(&o, "protocol.ext.allow", "never"));
        assert_eq!(o.ssh_command, None);
    }

    #[test]
    fn filters_are_emptied_except_standard_lfs() {
        let o = Overrides::from_entries(&[
            entry("local", "filter.evil.smudge", "touch /tmp/x"),
            entry("global", "filter.evil.process", "evil-proc"),
            entry("local", "filter.evil.required", "true"),
            entry("global", "filter.lfs.process", "git-lfs filter-process"),
            entry("global", "filter.lfs.smudge", "git-lfs smudge -- %f"),
            entry("global", "filter.lfs.required", "true"),
        ]);
        assert!(has(&o, "filter.evil.smudge", ""));
        assert!(has(&o, "filter.evil.process", ""));
        assert!(has(&o, "filter.evil.required", "false"));
        assert!(!o.config.iter().any(|(k, _)| k.starts_with("filter.lfs.")));

        // Un «lfs» con otra orden es un filtro más.
        let o = Overrides::from_entries(&[entry(
            "local",
            "filter.lfs.process",
            "/tmp/git-lfs filter-process",
        )]);
        assert!(has(&o, "filter.lfs.process", ""));
    }

    #[test]
    fn merge_drivers_are_disabled() {
        let o = Overrides::from_entries(&[entry("local", "merge.personalizado.driver", "cat")]);
        assert!(has(&o, "merge.personalizado.driver", "false"));
    }

    #[test]
    fn repo_scoped_commands_fall_back_to_trusted_ones() {
        let o = Overrides::from_entries(&[
            entry("global", "credential.helper", "libsecret"),
            entry("local", "credential.helper", "!evil"),
            entry("local", "core.sshcommand", "evil-ssh"),
            entry("worktree", "core.askpass", "evil-askpass"),
            entry("local", "remote.origin.receivepack", "evil-rp"),
        ]);
        let helpers: Vec<&str> = o
            .config
            .iter()
            .filter(|(k, _)| k == "credential.helper")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(helpers, ["", "libsecret"]);
        assert_eq!(o.ssh_command.as_deref(), Some("ssh"));
        assert!(has(&o, "core.askpass", ""));
        assert!(has(&o, "remote.origin.receivepack", "git-receive-pack"));
    }

    #[test]
    fn trusted_commands_are_left_alone() {
        let o = Overrides::from_entries(&[
            entry("global", "credential.helper", "libsecret"),
            entry("global", "core.sshcommand", "ssh -i clave"),
        ]);
        assert_eq!(o, Overrides::from_entries(&[]));
    }

    /// El git que lanza un motor con [`engine_env`] tampoco ejecuta los hooks del repositorio.
    #[test]
    fn engine_env_skips_repo_hooks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let mark = dir.path().join("marca");
        let plain = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .envs(engine_env(&repo))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        std::fs::create_dir_all(&repo).unwrap();
        let out = std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .output()
            .unwrap();
        assert!(out.status.success());
        let hook = repo.join(".git/hooks/pre-commit");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(repo.join("a"), "a").unwrap();
        plain(&["add", "a"]);
        plain(&["commit", "-qm", "a"]);
        assert!(!mark.exists(), "el hook pre-commit se ejecutó");
        let env = engine_env(&repo);
        assert!(
            env.iter()
                .any(|(k, v)| k == "GIT_LFS_SKIP_SMUDGE" && v == "1")
        );
    }

    /// Ninguna orden `git` de producción del daemon se arma fuera de este módulo: así una
    /// nueva no se puede olvidar del endurecimiento.
    #[test]
    fn no_git_command_outside_this_module() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") || path.ends_with("safegit.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                // Solo el código de producción: lo que va antes del módulo de tests.
                let prod = text.split("#[cfg(test)]").next().unwrap_or_default();
                if prod.contains("Command::new(\"git\")") {
                    offenders.push(path.display().to_string());
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "usa crate::safegit::git: {offenders:?}"
        );
    }
}
