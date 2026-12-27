//! Preparación de los worktrees de tarea por repositorio (#312): `.omabot/worktree.toml`.
//!
//! El fichero se lee de la copia **principal** del repositorio (la de `repo_path` en
//! `task_start`), nunca de la rama del bot: si no, un bot podría cambiar su propio setup.
//! Usa el mismo subconjunto de TOML que `template.toml` (ver `crate::templates`), más enteros:
//!
//! ```toml
//! # Una línea de shell (bash con `set -e`) que se ejecuta en el worktree recién creado.
//! setup = "npm ci --prefix apps/desktop"
//! setup_timeout_secs = 600          # de 1 a 3600; 600 por defecto
//! # Ficheros sin versionar que se copian de la copia principal (lista explícita).
//! include = [".env.example", "config/local.toml"]
//! # Ficheros que parecen secretos (.env, *.pem, *.key…): solo se copian si están aquí.
//! include_secrets = []
//! # Directorios ignorados que se clonan con reflink (por defecto, target y node_modules).
//! # Sin reflink, solo se copia node_modules de forma ordinaria y con un tope.
//! reflink = ["target", "node_modules"]
//! ```
//!
//! - **Aprobación.** El `setup` es código del repositorio que el daemon ejecuta, y
//!   `include_secrets` mete secretos donde un bot los puede leer: la primera vez (y cada vez
//!   que cambien) la persona lo aprueba con `ask_human`. Se recuerda la huella (SHA-256 del
//!   repositorio, el `setup` y `include_secrets`) en `<datos>/worktree-approvals.json`.
//! - **Setup.** Corre una vez por worktree (se apunta su huella en el directorio de git del
//!   worktree, fuera de la copia de trabajo) con `bash`, `set -e`, la salida de error unida a
//!   la normal, en su propio grupo de procesos, con plazo y un entorno mínimo: sin las
//!   variables del daemon (claves, tokens), solo `PATH`, `HOME`, idioma y las rutas de
//!   herramientas, más `OMABOT_ROOT_PATH`, `OMABOT_WORKTREE_PATH` y `OMABOT_TASK_ID`.
//! - **Ficheros incluidos.** Solo los de la lista, relativos al repositorio, sin `..`, sin
//!   enlaces simbólicos y sin salir del repositorio ni del worktree. Nunca se pisa un
//!   fichero que ya esté en el worktree (los versionados vienen con la rama).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use omabot_proto::TaskId;
use rustix::fd::OwnedFd;
use rustix::fs::{FileType, Mode, OFlags, fstat, mkdirat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use crate::anchored;
use crate::templates::{Value, parse_meta};

/// Ruta del fichero de configuración, relativa a la raíz del repositorio.
pub const CONFIG_FILE: &str = ".omabot/worktree.toml";
/// Plazo del setup si el fichero no dice otro.
pub const DEFAULT_SETUP_TIMEOUT: Duration = Duration::from_secs(600);
/// Plazo máximo que se admite.
pub const MAX_SETUP_TIMEOUT: Duration = Duration::from_secs(3600);
/// Tamaño máximo del fichero de configuración.
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
/// Caracteres de salida del setup que se guardan (el final).
pub const SETUP_OUTPUT: usize = 4000;
/// Fichero de aprobaciones, en el directorio de datos.
pub const APPROVALS_FILE: &str = "worktree-approvals.json";
/// Fichero con la huella del setup hecho, en el directorio de git del worktree.
const MARKER: &str = "omabot-setup";
/// Variables del entorno del daemon que pasan al setup.
pub(crate) const ENV_ALLOW: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TMPDIR",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "NVM_DIR",
];

/// PATH de los controles, del setup y de las precomprobaciones: el mismo que recibe el motor. El del
/// servicio no incluye Node ni otras herramientas instaladas con mise, nvm y parecidos.
pub(crate) async fn tool_path() -> Option<std::ffi::OsString> {
    tokio::task::spawn_blocking(omabot_engines::tool_path)
        .await
        .ok()
        .or_else(|| std::env::var_os("PATH"))
}

/// `.omabot/worktree.toml` ya validado.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoConfig {
    pub setup: Option<String>,
    pub setup_timeout: Duration,
    pub include: Vec<String>,
    pub include_secrets: Vec<String>,
    /// Directorios de caché; `None`: los de siempre (`crate::worktrees::CACHE_DIRS`).
    pub reflink: Option<Vec<String>>,
}

impl RepoConfig {
    /// Lee `<repo>/.omabot/worktree.toml` de la copia principal. `Ok(None)` si no existe.
    pub fn load(repo: &Path) -> Result<Option<Self>, String> {
        let root = open_root(repo).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;
        let fd = match open_below(&root, Path::new(CONFIG_FILE), anchored::PATH, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(None),
            Err(e) => return Err(format!("{CONFIG_FILE}: {e}")),
        };
        let file = read_regular(&fd).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;
        let mut raw = Vec::new();
        file.take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|e| format!("{CONFIG_FILE}: {e}"))?;
        if raw.len() as u64 > MAX_CONFIG_BYTES {
            return Err(format!(
                "{CONFIG_FILE} pasa de {} KiB",
                MAX_CONFIG_BYTES / 1024
            ));
        }
        let raw = std::str::from_utf8(&raw).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;
        Self::parse(raw)
            .map(Some)
            .map_err(|e| format!("{CONFIG_FILE}: {e}"))
    }

    /// Valida el contenido del fichero. Una clave desconocida es un error.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut meta: HashMap<String, Value> = parse_meta(raw)?;
        let mut cfg = RepoConfig {
            setup_timeout: DEFAULT_SETUP_TIMEOUT,
            ..Self::default()
        };
        match meta.remove("setup") {
            None => {}
            Some(Value::Str(s)) => cfg.setup = Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
            Some(_) => return Err("«setup» tiene que ser una cadena".into()),
        }
        match meta.remove("setup_timeout_secs") {
            None => {}
            Some(Value::Int(n)) if n >= 1 && n <= MAX_SETUP_TIMEOUT.as_secs() => {
                cfg.setup_timeout = Duration::from_secs(n);
            }
            Some(_) => {
                return Err(format!(
                    "«setup_timeout_secs» tiene que ser un entero de 1 a {}",
                    MAX_SETUP_TIMEOUT.as_secs()
                ));
            }
        }
        let list = |meta: &mut HashMap<String, Value>, key: &str| -> Result<Vec<String>, String> {
            match meta.remove(key) {
                None => Ok(Vec::new()),
                Some(Value::List(l)) => {
                    for p in &l {
                        safe_rel(p).map_err(|e| format!("«{key}»: {e}"))?;
                    }
                    Ok(l)
                }
                Some(_) => Err(format!("«{key}» tiene que ser una lista de rutas")),
            }
        };
        cfg.include = list(&mut meta, "include")?;
        cfg.include_secrets = list(&mut meta, "include_secrets")?;
        if meta.contains_key("reflink") {
            let names = list(&mut meta, "reflink")?;
            if let Some(bad) = names.iter().find(|n| n.contains('/') || n.starts_with('.')) {
                return Err(format!(
                    "«reflink»: «{bad}» tiene que ser un nombre de directorio, sin «/» ni «.» delante"
                ));
            }
            cfg.reflink = Some(names);
        }
        if let Some(key) = meta.keys().next() {
            return Err(format!("clave desconocida: {key}"));
        }
        Ok(cfg)
    }

    /// ¿Hace falta que la persona lo apruebe? Sí si ejecuta algo o copia secretos.
    pub fn needs_approval(&self) -> bool {
        self.setup.is_some() || !self.include_secrets.is_empty()
    }

    /// Huella de lo que se aprueba: el repositorio, el `setup` y los secretos copiados.
    pub fn approval_hash(&self, repo: &Path) -> String {
        let mut h = Sha256::new();
        h.update(repo.to_string_lossy().as_bytes());
        h.update([0]);
        h.update(self.setup.as_deref().unwrap_or_default().as_bytes());
        h.update([0]);
        h.update(self.setup_timeout.as_secs().to_string().as_bytes());
        for s in &self.include_secrets {
            h.update([0]);
            h.update(s.as_bytes());
        }
        hex(&h.finalize())
    }

    /// Huella del setup (la que se apunta en el worktree al terminar bien).
    pub fn setup_hash(&self) -> Option<String> {
        let setup = self.setup.as_deref()?;
        Some(hex(&Sha256::digest(setup.as_bytes())))
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Ruta relativa segura: no vacía, sin `/` inicial, sin `..` ni `.` y fuera de `.git`.
pub fn safe_rel(p: &str) -> Result<PathBuf, String> {
    let path = Path::new(p);
    if p.trim().is_empty() || p.contains('\0') {
        return Err("ruta vacía".into());
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => out.push(n),
            _ => {
                return Err(format!(
                    "«{p}» tiene que ser relativa al repositorio, sin «..» ni «/» inicial"
                ));
            }
        }
    }
    if out
        .components()
        .next()
        .is_some_and(|c| c.as_os_str() == ".git")
    {
        return Err(format!("«{p}» está dentro de .git"));
    }
    Ok(out)
}

/// ¿Parece un secreto por el nombre? `.env` (no `.env.example` y parecidos), claves y
/// certificados, credenciales y ficheros de autenticación de herramientas.
pub fn looks_secret(rel: &Path) -> bool {
    let Some(name) = rel.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
        return false;
    };
    let examples = [".example", ".sample", ".template", ".dist", ".tpl"];
    if name == ".env" || name.starts_with(".env.") || name.ends_with(".env") {
        return !examples.iter().any(|e| name.ends_with(e));
    }
    let ext = Path::new(&name)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "kdbx" | "gpg" | "asc"
    ) || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
        || [".npmrc", ".pypirc", ".netrc", ".pgpass", ".git-credentials"].contains(&name.as_str())
        || ["secret", "credential", "token", "password", "passwd"]
            .iter()
            .any(|w| name.contains(w))
}

/// Resultado de copiar un fichero de `include`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IncludeCopy {
    pub path: String,
    pub copied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// Copia los ficheros de `include` (y `include_secrets`) de la copia principal `repo` al
/// worktree `dest`. Lo que no se puede o no se debe copiar se salta con el motivo.
pub fn copy_includes(repo: &Path, dest: &Path, cfg: &RepoConfig) -> Vec<IncludeCopy> {
    let roots = open_root(repo)
        .map_err(|e| format!("abriendo la copia principal: {e}"))
        .and_then(|repo| {
            open_root(dest)
                .map(|dest| (repo, dest))
                .map_err(|e| format!("abriendo el worktree: {e}"))
        });
    let entries = cfg
        .include
        .iter()
        .map(|p| (p, false))
        .chain(cfg.include_secrets.iter().map(|p| (p, true)));
    let mut out = Vec::new();
    for (p, secret_ok) in entries {
        let result = match &roots {
            Ok((repo, dest)) => copy_one(
                repo,
                dest,
                p,
                secret_ok,
                #[cfg(test)]
                || {},
            ),
            Err(reason) => Err(reason.clone()),
        };
        if let Err(reason) = &result {
            tracing::info!(path = %p, "fichero incluido sin copiar: {reason}");
        }
        out.push(IncludeCopy {
            path: p.clone(),
            copied: result.is_ok(),
            skipped: result.err(),
        });
    }
    out
}

const DIR_FLAGS: OFlags = anchored::DIR;

/// Abre una raíz (copia principal o worktree). Su ruta la pone el daemon y puede pasar por
/// enlaces de la persona (p. ej. `~/Projects` enlazado): se siguen. Lo que se ancla es lo
/// que hay por debajo, con `open_below`.
fn open_root(path: &Path) -> rustix::io::Result<OwnedFd> {
    anchored::open_dir_following(path)
}

/// Sin salir de `root`, sin enlaces y sin cruzar montajes (ver [`crate::anchored`]).
fn open_below(
    root: &OwnedFd,
    rel: &Path,
    flags: OFlags,
    mode: Mode,
) -> rustix::io::Result<OwnedFd> {
    anchored::open_below(root, rel, flags, mode)
}

fn read_regular(fd: &OwnedFd) -> Result<File, String> {
    let stat = fstat(fd).map_err(|e| e.to_string())?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err("no es un fichero normal".into());
    }
    // Se abre el mismo inodo que se comprobó, no su nombre en el repositorio.
    anchored::reopen_for_read(fd).map_err(|e| format!("abriendo el fichero comprobado: {e}"))
}

fn create_parents(root: &OwnedFd, path: &Path) -> rustix::io::Result<()> {
    let mut dir = None;
    let mut prefix = PathBuf::new();
    for name in path {
        prefix.push(name);
        let fd = match open_below(root, &prefix, DIR_FLAGS, Mode::empty()) {
            Err(Errno::NOENT) => {
                match mkdirat(
                    dir.as_ref().unwrap_or(root),
                    name,
                    Mode::from_raw_mode(0o777),
                ) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(e) => return Err(e),
                }
                open_below(root, &prefix, DIR_FLAGS, Mode::empty())?
            }
            other => other?,
        };
        dir = Some(fd);
    }
    Ok(())
}

fn copy_one(
    repo: &OwnedFd,
    dest: &OwnedFd,
    p: &str,
    secret_ok: bool,
    #[cfg(test)] before_copy: impl FnOnce(),
) -> Result<(), String> {
    let rel = safe_rel(p)?;
    if !secret_ok && looks_secret(&rel) {
        return Err(
            "parece un secreto: solo se copia si está en include_secrets (y se aprueba)".into(),
        );
    }
    let src = open_below(repo, &rel, anchored::PATH, Mode::empty()).map_err(|e| match e {
        Errno::NOENT => "no existe en la copia principal".into(),
        Errno::LOOP | Errno::XDEV => "es un enlace simbólico o sale del repositorio".into(),
        _ => format!("abriendo el fichero de la copia principal: {e}"),
    })?;
    let mut input = read_regular(&src)?;
    let permissions = input.metadata().map_err(|e| e.to_string())?.permissions();
    create_parents(dest, rel.parent().ok_or("ruta sin directorio")?).map_err(target_error)?;
    #[cfg(test)]
    before_copy();
    // Se resuelve la ruta completa bajo la raíz al crear el fichero. No se
    // escribe en un directorio que se haya apartado tras preparar los padres.
    let mut output = File::from(
        open_below(
            dest,
            &rel,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
            Mode::from_raw_mode(0o600),
        )
        .map_err(target_error)?,
    );
    io::copy(&mut input, &mut output)
        .and_then(|_| output.set_permissions(permissions))
        .map_err(|e| format!("no se pudo copiar: {e}"))?;
    Ok(())
}

fn target_error(e: Errno) -> String {
    match e {
        Errno::EXIST => "ya existe en el worktree".into(),
        Errno::LOOP | Errno::XDEV => "es un enlace simbólico o sale del worktree".into(),
        _ => format!("preparando el destino en el worktree: {e}"),
    }
}

// ───────────────────────────── Setup hecho ─────────────────────────────

fn marker_path(worktree: &Path) -> Option<PathBuf> {
    let mut c = crate::worktrees::git(worktree);
    c.args(["rev-parse", "--path-format=absolute", "--git-dir"]);
    crate::worktrees::run(c)
        .ok()
        .map(|d| PathBuf::from(d).join(MARKER))
}

/// ¿Ya se hizo en este worktree el setup con esta huella?
pub fn setup_done(worktree: &Path, hash: &str) -> bool {
    marker_path(worktree)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .is_some_and(|h| h.trim() == hash)
}

/// Apunta que el setup con esta huella terminó bien.
pub fn mark_setup_done(worktree: &Path, hash: &str) -> Result<(), String> {
    let p = marker_path(worktree).ok_or("sin directorio de git")?;
    std::fs::write(&p, hash).map_err(|e| format!("{}: {e}", p.display()))
}

// ───────────────────────────── Aprobaciones ─────────────────────────────

#[derive(Debug, Default, Serialize, Deserialize)]
struct Approvals {
    #[serde(default)]
    approved: Vec<ApprovalEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ApprovalEntry {
    hash: String,
    repo: String,
    at_ms: i64,
}

fn read_approvals(data_dir: &Path) -> Approvals {
    std::fs::read(data_dir.join(APPROVALS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// ¿Aprobó la persona esta huella?
pub fn is_approved(data_dir: &Path, hash: &str) -> bool {
    read_approvals(data_dir)
        .approved
        .iter()
        .any(|a| a.hash == hash)
}

/// Guarda la aprobación de una huella (escritura atómica).
pub fn approve(data_dir: &Path, hash: &str, repo: &Path, now_ms: i64) -> Result<(), String> {
    let mut all = read_approvals(data_dir);
    if all.approved.iter().any(|a| a.hash == hash) {
        return Ok(());
    }
    all.approved.push(ApprovalEntry {
        hash: hash.to_owned(),
        repo: repo.to_string_lossy().into_owned(),
        at_ms: now_ms,
    });
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let file = data_dir.join(APPROVALS_FILE);
    let tmp = data_dir.join(format!("{APPROVALS_FILE}.tmp"));
    let json = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &file).map_err(|e| format!("{}: {e}", file.display()))
}

// ───────────────────────────── Ejecutar ─────────────────────────────

/// Cómo fue el setup de un worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetupResult {
    /// `false`: ya estaba hecho en este worktree con la misma huella.
    pub ran: bool,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    pub millis: u64,
    /// Final de la salida (stdout y stderr juntos), sin redactar: quien la muestre redacta.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub output: String,
}

/// Ejecuta `setup` en el worktree con plazo y entorno mínimo (ver el módulo). `Err` solo si
/// no se pudo lanzar.
pub async fn run_setup(
    setup: &str,
    repo: &Path,
    worktree: &Path,
    task: TaskId,
    timeout: Duration,
    env: &[(String, String)],
) -> Result<SetupResult, String> {
    let started = Instant::now();
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg("-c")
        .arg(format!("set -e\nexec 2>&1\n{setup}\n"))
        .current_dir(worktree)
        .env_clear();
    for key in ENV_ALLOW {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    if let Some(path) = tool_path().await {
        cmd.env("PATH", path);
    }
    cmd.env("OMABOT_ROOT_PATH", repo)
        .env("OMABOT_WORKTREE_PATH", worktree)
        .env("OMABOT_TASK_ID", task.to_string());
    // La etiqueta de los procesos de omaBOT (#389).
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    let label = format!("setup-{task}");
    let (mut cmd, execution) = omabot_engines::Execution::prepare(
        cmd,
        cfg!(target_os = "linux").then_some(label.as_str()),
        true,
    )
    .await;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, mut group) = execution
        .spawn(cmd)
        .map_err(|e| format!("no se pudo ejecutar el setup con bash: {e}"))?;
    let mut stdout = child.stdout.take();
    let reader = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(out) = stdout.as_mut() {
            let mut chunk = [0u8; 8192];
            loop {
                match out.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        // Solo interesa el final.
                        if buf.len() > 256 * 1024 {
                            buf.drain(..buf.len() - 64 * 1024);
                        }
                    }
                }
            }
        }
        buf
    });
    let (status, timed_out) = match tokio::time::timeout(timeout, group.wait(&mut child)).await {
        Ok(status) => {
            group.disarm();
            (status.ok(), false)
        }
        Err(_) => {
            group
                .terminate(&mut child, omabot_engines::KILL_GRACE)
                .await;
            (None, true)
        }
    };
    // Un nieto que se escape del grupo podría dejar la tubería abierta: no se le espera.
    let output = tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let mut output = String::from_utf8_lossy(&output).trim().to_owned();
    if timed_out {
        output.push_str(&format!(
            "\n[omaBOT] el setup no terminó en {} s y se ha parado",
            timeout.as_secs()
        ));
    }
    Ok(SetupResult {
        ran: true,
        ok: !timed_out && status.is_some_and(|s| s.success()),
        code: status.and_then(|s| s.code()),
        timed_out,
        millis: started.elapsed().as_millis() as u64,
        output: crate::devgit::tail(output.trim(), SETUP_OUTPUT),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_the_config() {
        let cfg = RepoConfig::parse(
            "# comentario\nsetup = \"npm ci\"\nsetup_timeout_secs = 30\n\
             include = [\".env.example\", \"config/local.toml\"]\nreflink = [\"target\"]\n",
        )
        .unwrap();
        assert_eq!(cfg.setup.as_deref(), Some("npm ci"));
        assert_eq!(cfg.setup_timeout, Duration::from_secs(30));
        assert_eq!(cfg.include, [".env.example", "config/local.toml"]);
        assert!(cfg.include_secrets.is_empty());
        assert_eq!(cfg.reflink, Some(vec!["target".to_owned()]));
        assert!(cfg.needs_approval());

        let empty = RepoConfig::parse("include = [\"a.txt\"]\n").unwrap();
        assert_eq!(empty.setup_timeout, DEFAULT_SETUP_TIMEOUT);
        assert_eq!(empty.reflink, None);
        assert!(!empty.needs_approval());
        let secrets = RepoConfig::parse("include_secrets = [\".env\"]\n").unwrap();
        assert!(secrets.needs_approval());

        for (raw, want) in [
            ("setupp = \"x\"", "clave desconocida"),
            ("setup = [\"x\"]", "cadena"),
            ("setup_timeout_secs = 0", "de 1 a 3600"),
            ("setup_timeout_secs = 99999", "de 1 a 3600"),
            ("include = [\"../fuera\"]", "relativa"),
            ("include = [\"/etc/hosts\"]", "relativa"),
            ("include = [\".git/config\"]", ".git"),
            ("include = \"a\"", "lista"),
            ("reflink = [\"a/b\"]", "nombre de directorio"),
        ] {
            let e = RepoConfig::parse(raw).unwrap_err();
            assert!(e.contains(want), "{raw}: {e}");
        }
    }

    #[test]
    fn approval_hash_changes_with_what_is_approved() {
        let a = RepoConfig::parse("setup = \"make\"").unwrap();
        let b = RepoConfig::parse("setup = \"make all\"").unwrap();
        let c = RepoConfig::parse("setup = \"make\"\ninclude = [\"x.txt\"]").unwrap();
        let d = RepoConfig::parse("setup = \"make\"\ninclude_secrets = [\".env\"]").unwrap();
        let repo = Path::new("/repo");
        assert_ne!(a.approval_hash(repo), b.approval_hash(repo));
        assert_ne!(a.approval_hash(repo), a.approval_hash(Path::new("/otro")));
        assert_ne!(a.approval_hash(repo), d.approval_hash(repo));
        // Los ficheros no secretos no cambian lo aprobado.
        assert_eq!(a.approval_hash(repo), c.approval_hash(repo));

        let data = tempfile::tempdir().unwrap();
        let h = a.approval_hash(repo);
        assert!(!is_approved(data.path(), &h));
        approve(data.path(), &h, repo, 1).unwrap();
        approve(data.path(), &h, repo, 2).unwrap();
        assert!(is_approved(data.path(), &h));
        assert!(!is_approved(data.path(), &b.approval_hash(repo)));
        assert_eq!(read_approvals(data.path()).approved.len(), 1);
    }

    #[test]
    fn secret_names() {
        for s in [
            ".env",
            ".env.local",
            "prod.env",
            "server.key",
            "cert.pem",
            "id_ed25519",
            ".npmrc",
            "aws_credentials",
            "api-token.txt",
            "config/secrets.toml",
        ] {
            assert!(looks_secret(Path::new(s)), "{s}");
        }
        for s in [
            ".env.example",
            ".env.sample",
            "config/local.toml",
            "README.md",
            "data.json",
        ] {
            assert!(!looks_secret(Path::new(s)), "{s}");
        }
    }

    #[test]
    fn copies_only_safe_listed_files() {
        let repo = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let r = repo.path();
        std::fs::write(r.join(".env.example"), "PUERTO=1\n").unwrap();
        std::fs::write(r.join(".env"), "CLAVE=ficticia\n").unwrap();
        std::fs::create_dir_all(r.join("config")).unwrap();
        std::fs::write(r.join("config/local.toml"), "x = 1\n").unwrap();
        std::fs::write(r.join("ya.txt"), "principal\n").unwrap();
        std::fs::write(wt.path().join("ya.txt"), "rama\n").unwrap();
        std::fs::write(outside.path().join("fuera.txt"), "no\n").unwrap();
        std::os::unix::fs::symlink(outside.path().join("fuera.txt"), r.join("enlace.txt")).unwrap();
        std::os::unix::fs::symlink(outside.path(), r.join("dir-enlazado")).unwrap();
        // La rama del worktree trae un directorio enlazado hacia fuera.
        std::os::unix::fs::symlink(outside.path(), wt.path().join("config2")).unwrap();
        std::fs::create_dir_all(r.join("config2")).unwrap();
        std::fs::write(r.join("config2/a.toml"), "a\n").unwrap();

        let cfg = RepoConfig {
            include: [
                ".env.example",
                ".env",
                "config/local.toml",
                "ya.txt",
                "no-existe.txt",
                "enlace.txt",
                "dir-enlazado/fuera.txt",
                "config",
                "config2/a.toml",
            ]
            .map(String::from)
            .to_vec(),
            ..RepoConfig::default()
        };
        let out = copy_includes(r, wt.path(), &cfg);
        let by = |p: &str| out.iter().find(|c| c.path == p).unwrap().clone();
        assert!(by(".env.example").copied);
        assert!(by("config/local.toml").copied);
        assert_eq!(
            std::fs::read_to_string(wt.path().join("config/local.toml")).unwrap(),
            "x = 1\n"
        );
        for (p, why) in [
            (".env", "secreto"),
            ("ya.txt", "ya existe"),
            ("no-existe.txt", "no existe"),
            ("enlace.txt", "enlace"),
            ("dir-enlazado/fuera.txt", "sale del repositorio"),
            ("config", "no es un fichero"),
            ("config2/a.toml", "sale del worktree"),
        ] {
            let c = by(p);
            assert!(!c.copied, "{p}");
            assert!(c.skipped.as_deref().unwrap().contains(why), "{p}: {c:?}");
        }
        assert!(!wt.path().join(".env").exists());
        assert_eq!(
            std::fs::read_to_string(wt.path().join("ya.txt")).unwrap(),
            "rama\n"
        );
        assert!(!outside.path().join("a.toml").exists());

        // Con include_secrets sí.
        let cfg = RepoConfig {
            include_secrets: vec![".env".into()],
            ..RepoConfig::default()
        };
        let out = copy_includes(r, wt.path(), &cfg);
        assert!(out[0].copied, "{out:?}");
        assert!(wt.path().join(".env").exists());
    }

    #[test]
    fn copy_reads_the_checked_source_after_a_directory_swap() {
        let repo = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let rel = "config/settings.toml";
        std::fs::create_dir(repo.path().join("config")).unwrap();
        std::fs::write(repo.path().join(rel), "original").unwrap();
        std::fs::write(outside.path().join("settings.toml"), "exterior").unwrap();

        copy_one(
            &open_root(repo.path()).unwrap(),
            &open_root(wt.path()).unwrap(),
            rel,
            false,
            || {
                std::fs::rename(repo.path().join("config"), repo.path().join("apartado")).unwrap();
                std::os::unix::fs::symlink(outside.path(), repo.path().join("config")).unwrap();
            },
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(wt.path().join(rel)).unwrap(),
            "original"
        );
        assert_eq!(
            std::fs::read_to_string(outside.path().join("settings.toml")).unwrap(),
            "exterior"
        );
    }

    #[test]
    fn copy_does_not_write_to_a_swapped_destination_directory() {
        let repo = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let rel = "config/settings.toml";
        std::fs::create_dir(repo.path().join("config")).unwrap();
        std::fs::write(repo.path().join(rel), "original").unwrap();
        std::fs::write(outside.path().join("settings.toml"), "intacto").unwrap();

        let err = copy_one(
            &open_root(repo.path()).unwrap(),
            &open_root(wt.path()).unwrap(),
            rel,
            false,
            || {
                // El padre que se acaba de preparar ya no está bajo la raíz del worktree.
                std::fs::rename(wt.path().join("config"), outside.path().join("apartado")).unwrap();
                std::os::unix::fs::symlink(outside.path(), wt.path().join("config")).unwrap();
            },
        )
        .unwrap_err();
        assert!(err.contains("sale del worktree"), "{err}");
        assert_eq!(
            std::fs::read_to_string(outside.path().join("settings.toml")).unwrap(),
            "intacto"
        );
        assert!(!outside.path().join("apartado/settings.toml").exists());
    }

    #[test]
    fn copy_does_not_overwrite_a_destination_created_before_copying() {
        let repo = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let rel = "settings.toml";
        std::fs::write(repo.path().join(rel), "principal").unwrap();
        let err = copy_one(
            &open_root(repo.path()).unwrap(),
            &open_root(wt.path()).unwrap(),
            rel,
            false,
            || std::fs::write(wt.path().join(rel), "rama").unwrap(),
        )
        .unwrap_err();
        assert!(err.contains("ya existe"), "{err}");
        assert_eq!(
            std::fs::read_to_string(wt.path().join(rel)).unwrap(),
            "rama"
        );
    }

    #[test]
    fn roots_reached_through_a_link_still_work() {
        let base = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("settings.toml"), "principal").unwrap();
        let linked = base.path().join("enlazado");
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        let cfg = RepoConfig {
            include: vec!["settings.toml".into()],
            ..Default::default()
        };
        let out = copy_includes(&linked, wt.path(), &cfg);
        assert!(out.iter().all(|c| c.copied), "{out:?}");
        assert_eq!(
            std::fs::read_to_string(wt.path().join("settings.toml")).unwrap(),
            "principal"
        );
    }

    #[test]
    fn load_config_rejects_links_and_caps_the_read() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        assert_eq!(RepoConfig::load(repo.path()).unwrap(), None);
        std::fs::write(outside.path().join("worktree.toml"), "include = []").unwrap();
        let dir = repo.path().join(".omabot");
        std::os::unix::fs::symlink(outside.path(), &dir).unwrap();
        assert!(RepoConfig::load(repo.path()).is_err());
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir(dir).unwrap();
        let config = repo.path().join(CONFIG_FILE);
        std::os::unix::fs::symlink(outside.path().join("worktree.toml"), &config).unwrap();
        assert!(RepoConfig::load(repo.path()).is_err());
        std::fs::remove_file(&config).unwrap();
        std::fs::write(&config, "include = []").unwrap();
        assert!(RepoConfig::load(repo.path()).unwrap().is_some());
        std::fs::write(&config, vec![b' '; MAX_CONFIG_BYTES as usize + 1]).unwrap();
        assert!(
            RepoConfig::load(repo.path())
                .unwrap_err()
                .contains("64 KiB")
        );
    }

    #[tokio::test]
    async fn setup_runs_with_minimal_env_timeout_and_output() {
        let repo = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        let task = TaskId::nil();
        let run = run_setup(
            "echo hola; echo aviso >&2; echo \"$OMABOT_TASK_ID\" > marca; \
             env | cut -d= -f1 | sed 's/^/var:/'; \
             test \"$OMABOT_WORKTREE_PATH\" = \"$PWD\"",
            repo.path(),
            wt.path(),
            task,
            Duration::from_secs(30),
            &[],
        )
        .await
        .unwrap();
        assert!(run.ok && run.ran && !run.timed_out, "{run:?}");
        assert!(run.output.contains("hola") && run.output.contains("aviso"));
        // Solo pasan las variables permitidas, las de omaBOT y las que pone bash.
        let vars: Vec<&str> = run
            .output
            .lines()
            .filter_map(|l| l.strip_prefix("var:"))
            .collect();
        assert!(vars.contains(&"OMABOT_ROOT_PATH"), "{vars:?}");
        for v in vars {
            assert!(
                ENV_ALLOW.contains(&v)
                    || v.starts_with("OMABOT_")
                    || ["PWD", "SHLVL", "_", "OLDPWD"].contains(&v),
                "variable de más en el setup: {v}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(wt.path().join("marca")).unwrap(),
            format!("{task}\n")
        );

        // `set -e`: el primer fallo para el guion.
        let run = run_setup(
            "false; echo no-llega",
            repo.path(),
            wt.path(),
            task,
            Duration::from_secs(30),
            &[],
        )
        .await
        .unwrap();
        assert!(!run.ok && run.code == Some(1), "{run:?}");
        assert!(!run.output.contains("no-llega"));

        // Plazo: se mata el grupo entero (también el `sleep` hijo).
        let started = Instant::now();
        let run = run_setup(
            "echo empieza; sleep 30",
            repo.path(),
            wt.path(),
            task,
            Duration::from_millis(300),
            &[],
        )
        .await
        .unwrap();
        assert!(!run.ok && run.timed_out, "{run:?}");
        assert!(run.output.contains("empieza") && run.output.contains("no terminó"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
