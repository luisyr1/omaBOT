//! Permisos de un solo uso para órdenes encerradas (#1765).
//!
//! El daemon apunta la orden exacta en una carpeta propia y da a ejecutar solo la dirección de
//! esa carpeta. Así puede cortarla y, si matan al lanzador, reponer lo protegido por él.
//!
//! En la carpeta: `lock`, cogido mientras alguien lo usa, consulta o repone; `alive`, cogido solo
//! por el lanzador y mientras vive; `cut`, con algo escrito si se ha pedido cortarla; `order.json`, que pasa a `taken.json`
//! al usarse; `before`, lo protegido antes de la orden; `inside`, el primer proceso del encierro;
//! `opened`, las carpetas abiertas para reponer; y `code`, cómo acabó. Mientras `before` exista,
//! queda algo por comprobar o reponer: ver [`blocked`].

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{FlockOperation, flock};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use serde::{Deserialize, Serialize};

use super::{Before, Opened};
use crate::outside_run::start_ticks;

/// Lo que se espera a que el motor empiece la orden ya permitida.
const VALID: Duration = Duration::from_secs(60);
/// Lo que se espera a que muera un encierro y su lanzador reponga lo protegido.
const SETTLE: Duration = Duration::from_secs(10);

/// Una orden permitida y dónde.
#[derive(Clone, Serialize, Deserialize)]
pub struct Order {
    pub worktree: PathBuf,
    /// Metadatos de Git, si el worktree es uno enlazado.
    pub git: Option<PathBuf>,
    pub order: String,
    /// Explicar al acabar, a quien lee la salida, que ha ido aislada.
    #[serde(default)]
    pub explain: bool,
}

#[derive(Serialize, Deserialize)]
struct Issued {
    #[serde(flatten)]
    order: Order,
    /// Desde el arranque del equipo: no depende del reloj.
    until_ms: u64,
    boot: String,
}

impl Issued {
    fn valid(&self) -> Result<bool, String> {
        Ok(self.boot == boot_id()? && uptime_ms()? <= self.until_ms)
    }
}

#[derive(Serialize, Deserialize)]
struct Inside {
    pid: i32,
    start_ticks: u64,
    /// Tras reiniciar el equipo, el mismo número y arranque pueden ser de otro proceso.
    boot: String,
}

/// Cómo ha quedado un permiso.
#[derive(Debug, PartialEq, Eq)]
pub enum Settled {
    /// Aún se puede usar y no se pidió retirarlo.
    Pending,
    /// Sigue en marcha y no se pidió cortarlo.
    Running,
    /// No llegó a empezar; ya no vale.
    Unused,
    /// Acabó por sí mismo, con este código.
    Ended(u8),
    /// Lo mataron y no queda nada dentro. Lo protegido está como estaba; aquí, lo que se repuso.
    Repaired(Vec<PathBuf>),
}

fn boot_id() -> Result<String, String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map_err(named("identificar este arranque"))?;
    Ok(id.trim().to_owned())
}

fn uptime_ms() -> Result<u64, String> {
    let read = || -> Option<u64> {
        let uptime = fs::read_to_string("/proc/uptime").ok()?;
        let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
        Some((seconds * 1000.0) as u64)
    };
    read().ok_or_else(|| "no se puede saber cuánto tiempo pasa".into())
}

fn named(what: &str) -> impl FnOnce(io::Error) -> String {
    move |e| format!("no se pudo {what}: {e}")
}

/// Escribe el fichero entero o no lo deja: nadie lee uno a medias.
fn write_whole(path: &Path, content: &[u8]) -> io::Result<()> {
    let draft = path.with_extension("tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&draft)?;
    file.write_all(content)?;
    file.sync_all()?;
    fs::rename(draft, path)
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(content) => Ok(Some(content)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Solo falta lo que consta que falta: cualquier otro error al mirar es un error, no una ausencia.
fn present(dir: &Path, name: &str) -> Result<bool, String> {
    match dir.join(name).symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(named("mirar el permiso")(e)),
    }
}

fn json<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|e| format!("no se pudo apuntar el permiso: {e}"))
}

fn parse<T: for<'a> Deserialize<'a>>(content: &[u8]) -> Result<T, String> {
    serde_json::from_slice(content).map_err(|_| "el permiso no se entiende".into())
}

/// El cerrojo de un permiso. Se suelta a propósito: al cerrarlo sin más, seguiría cogido mientras
/// lo tuviera un programa que este proceso estuviera lanzando justo entonces.
struct Held(File);

impl Drop for Held {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn hold(dir: &Path, name: &str, how: FlockOperation) -> Result<Option<Held>, String> {
    let file = File::open(dir.join(name)).map_err(named("abrir el permiso"))?;
    loop {
        return match flock(&file, how) {
            Ok(()) => Ok(Some(Held(file))),
            Err(rustix::io::Errno::INTR) => continue,
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
            Err(e) => Err(named("abrir el permiso")(e.into())),
        };
    }
}

/// Coge el cerrojo sin esperar. `None`: lo tiene otro.
fn lock(dir: &Path) -> Result<Option<Held>, String> {
    hold(dir, "lock", FlockOperation::NonBlockingLockExclusive)
}

/// ¿Vive el lanzador? Compartido: dos que miran a la vez no se confunden con él.
fn alive(dir: &Path) -> Result<bool, String> {
    Ok(hold(dir, "alive", FlockOperation::NonBlockingLockShared)?.is_none())
}

/// Carpeta de los permisos en los datos del daemon.
pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("encierros")
}

fn all(root: &Path) -> io::Result<Vec<PathBuf>> {
    // Un enlace llevaría a los permisos de otro perfil.
    if root.symlink_metadata().is_ok_and(|meta| !meta.is_dir()) {
        return Err(io::Error::other("la carpeta de permisos no es una carpeta"));
    }
    match fs::read_dir(root) {
        Ok(entries) => entries.map(|entry| Ok(entry?.path())).collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// La orden de un permiso, usado o no.
fn issued(dir: &Path) -> Result<Issued, String> {
    let read = |name: &str| read_optional(&dir.join(name)).map_err(named("leer el permiso"));
    // En este orden: mientras se mira puede pasar del primero a uno de los otros.
    let mut found = None;
    for name in ["order.json", "taken.json", "revoked.json"] {
        found = read(name)?;
        if found.is_some() {
            break;
        }
    }
    parse(&found.ok_or("falta la orden de este permiso")?)
}

/// Anula un permiso sin usar, al momento: o lo coge antes el lanzador, o ya no lo coge nadie.
/// `false`: ya se había cogido (o no está) y hay que cortarlo con [`settle`].
pub fn revoke(dir: &Path) -> Result<bool, String> {
    match fs::rename(dir.join("order.json"), dir.join("revoked.json")) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(named("anular el permiso")(e)),
    }
}

/// ¿Queda en `worktree` algo protegido por reponer, o se está reponiendo por un lanzador muerto?
/// Ahí no se debe trabajar hasta que un repaso termine bien. Lo dice la copia que nadie ha
/// retirado: no depende de haber podido escribir nada después del fallo. Ante la duda, sí; y si no
/// se sabe la carpeta, vale por todas.
pub fn blocked(root: &Path, worktree: &Path) -> bool {
    let Ok(dirs) = all(root) else { return true };
    let pending = |dir: &&PathBuf| present(dir, "before").unwrap_or(true);
    dirs.iter()
        .filter(pending)
        .filter(|dir| !matches!(alive(dir), Ok(true)))
        // Pudo acabar bien entre una mirada y otra.
        .filter(pending)
        .any(|dir| issued(dir).map_or(true, |issued| issued.order.worktree == worktree))
}

/// ¿Hay algún permiso sin cerrar de `worktree`, aunque su lanzador siga vivo? Ante la duda, sí.
pub(super) fn unsettled(root: &Path, worktree: &Path) -> bool {
    let Ok(dirs) = all(root) else { return true };
    dirs.iter()
        .any(|dir| issued(dir).map_or(true, |issued| issued.order.worktree == worktree))
}

/// Apunta `order` en `root` y devuelve la carpeta del permiso. Solo uno a la vez por worktree, y
/// ninguno mientras quede algo por reponer en él. Quien llama no lo hace a la vez dos veces.
pub fn issue(root: &Path, order: Order) -> Result<PathBuf, String> {
    for dir in all(root).map_err(named("leer los permisos"))? {
        // Se quedó a medio apuntar: no llegó a existir.
        if !present(&dir, "order.json")? && !present(&dir, "taken.json")? {
            continue;
        }
        if issued(&dir)?.order.worktree != order.worktree {
            continue;
        }
        match settle(&dir, false) {
            Ok(Settled::Pending | Settled::Running) => {
                return Err("ya hay una orden en marcha en esta carpeta".into());
            }
            Ok(_) => {}
            Err(e) => return Err(format!("queda algo por reponer en esta carpeta: {e}")),
        }
    }
    let make = |dir: &Path, all: bool| {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(all)
            .create(dir)
            .map_err(named("apuntar el permiso"))
    };
    make(root, true)?;
    let dir = root.join(uuid::Uuid::now_v7().to_string());
    make(&dir, false)?;
    for name in ["alive", "lock", "cut"] {
        write_whole(&dir.join(name), b"").map_err(named("apuntar el permiso"))?;
    }
    let boot = boot_id()?;
    let until_ms = uptime_ms()? + VALID.as_millis() as u64;
    // Lo último: hasta aquí el permiso no existe.
    write_whole(
        &dir.join("order.json"),
        &json(&Issued {
            order,
            until_ms,
            boot,
        })?,
    )
    .map_err(named("apuntar el permiso"))?;
    Ok(dir)
}

/// El permiso que está usando este lanzador.
pub(super) struct Ticket {
    dir: PathBuf,
    pub(super) explain: bool,
    _lock: Held,
    _alive: Held,
}

impl Ticket {
    /// Gasta el permiso: no se puede coger dos veces.
    pub(super) fn take(dir: &Path) -> Result<(Self, Order), String> {
        let until = Instant::now() + SETTLE;
        let lock = loop {
            if let Some(lock) = lock(dir)? {
                break lock;
            }
            // Si sigue sin usarse, el cerrojo lo tiene un momento quien lo consulta.
            if !present(dir, "order.json")? || Instant::now() >= until {
                return Err("este permiso ya se ha usado".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // Esto sí espera: solo lo comparten un instante quienes miran si vive.
        let alive = hold(dir, "alive", FlockOperation::LockExclusive)?
            .ok_or("no se pudo usar el permiso")?;
        let taken = dir.join("taken.json");
        fs::rename(dir.join("order.json"), &taken)
            .map_err(|_| "este permiso ya se ha usado".to_owned())?;
        let issued: Issued = parse(&fs::read(&taken).map_err(named("leer el permiso"))?)?;
        if !issued.valid()? {
            return Err("este permiso ha caducado".into());
        }
        let ticket = Self {
            dir: dir.into(),
            explain: issued.order.explain,
            _lock: lock,
            _alive: alive,
        };
        Ok((ticket, issued.order))
    }

    /// Antes de que la orden pueda tocar nada.
    pub(super) fn started(&self, before: &Before, extra: &[String]) -> Result<(), String> {
        before.save(&self.dir.join("before"), extra)
    }

    /// Lo que se abra para reponer queda apuntado en el permiso.
    pub(super) fn opened(&self) -> Opened {
        Opened {
            journal: Some(self.dir.join("opened")),
            ..Opened::default()
        }
    }

    /// Con el encierro montado y la orden todavía parada.
    pub(super) fn entered(&self, pid: i32) -> Result<(), String> {
        let start_ticks = start_ticks(pid).map_err(named("identificar el encierro"))?;
        let boot = boot_id()?;
        let inside = Inside {
            pid,
            start_ticks,
            boot,
        };
        write_whole(&self.dir.join("inside"), &json(&inside)?).map_err(named("apuntar el encierro"))
    }

    /// ¿La ha cortado omaBOT?
    pub(super) fn was_cut(&self) -> bool {
        fs::metadata(self.dir.join("cut")).is_ok_and(|meta| meta.len() > 0)
    }

    /// Todo repuesto.
    pub(super) fn finished(&self, code: u8) -> Result<(), String> {
        write_whole(&self.dir.join("code"), &json(&code)?).map_err(named("apuntar el final"))?;
        fs::remove_file(self.dir.join("before")).map_err(named("apuntar el final"))
    }
}

/// Apunta que se va a cortar, para que el lanzador pueda decirlo. No crea el fichero: otro puede
/// estar borrando la carpeta. Si no se puede, se corta igual.
fn mark_cut(dir: &Path) {
    let marked = OpenOptions::new()
        .write(true)
        .open(dir.join("cut"))
        .and_then(|mut file| file.write_all(b"1"));
    if let Err(e) = marked {
        tracing::debug!("no se pudo apuntar el corte de una orden: {e}");
    }
}

/// Mata el encierro y espera a que no quede nadie: el kernel no da por acabado al primer proceso
/// hasta que han muerto los demás. `Ok` también si ya había muerto; ante la duda, error.
fn kill_inside(dir: &Path, until: Instant) -> Result<(), String> {
    let Some(inside) = read_optional(&dir.join("inside")).map_err(named("leer el encierro"))?
    else {
        return Ok(());
    };
    let Inside {
        pid,
        start_ticks: start,
        boot,
    } = parse(&inside)?;
    if boot != boot_id()? {
        return Ok(());
    }
    let process = Pid::from_raw(pid).ok_or("el encierro apuntado no es válido")?;
    let handle = match pidfd_open(process, PidfdFlags::empty()) {
        Ok(handle) => handle,
        Err(rustix::io::Errno::SRCH) => return Ok(()),
        Err(e) => return Err(named("abrir el encierro")(e.into())),
    };
    // Con el descriptor ya abierto: si el número es de otro proceso, este ya no existe.
    match start_ticks(pid) {
        Ok(now) if now == start => {}
        Ok(_) => return Ok(()),
        // Murió entre medias: sin `/proc/<pid>` o a medio leer.
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) => {
            return Ok(());
        }
        Err(e) => return Err(named("identificar el encierro")(e)),
    }
    match pidfd_send_signal(&handle, Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => {}
        Err(e) => return Err(named("cortar la orden")(e.into())),
    }
    wait_exit(&handle, until)
}

fn wait_exit(handle: &OwnedFd, until: Instant) -> Result<(), String> {
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let mut poll = libc::pollfd {
            fd: handle.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: un solo `pollfd` válido durante la llamada, con un descriptor abierto.
        let ready = unsafe { libc::poll(&mut poll, 1, left.as_millis() as libc::c_int) };
        if ready > 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if ready == 0 {
            return Err("la orden no termina de morir".into());
        }
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(named("esperar a la orden")(error));
        }
    }
}

/// Pone al día un permiso y, si ya no hace falta, borra su carpeta. Con `stop` corta la orden que
/// siga en marcha. Bloquea hasta diez segundos.
///
/// Si falla, la carpeta se queda para volver a intentarlo: puede faltar algo por reponer, y
/// [`blocked`] lo dice hasta que un repaso lo consiga.
pub fn settle(dir: &Path, stop: bool) -> Result<Settled, String> {
    let until = Instant::now() + SETTLE;
    let _lock = loop {
        if let Some(lock) = lock(dir)? {
            break lock;
        }
        if !stop {
            return Ok(Settled::Running);
        }
        // Antes de matarla: el lanzador lo mira en cuanto muere.
        mark_cut(dir);
        // Puede estar aún montándose, sin nada que matar todavía: se vuelve a mirar.
        kill_inside(dir, until)?;
        if Instant::now() >= until {
            return Err("el lanzador de la orden no termina".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let done = || {
        // Primero la copia: si el borrado se corta después, lo que quede ya no cierra nada.
        match fs::remove_file(dir.join("before")) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => fs::remove_dir_all(dir),
        }
        .map_err(named("borrar el permiso"))
    };
    let read = |name: &str| read_optional(&dir.join(name)).map_err(named("leer el permiso"));
    if !stop && present(dir, "order.json")? && issued(dir)?.valid()? {
        return Ok(Settled::Pending);
    }
    if !present(dir, "before")? {
        let settled = match read("code")? {
            Some(code) => Settled::Ended(parse(&code)?),
            None => Settled::Unused,
        };
        done()?;
        return Ok(settled);
    }
    // El lanzador murió a medias. Primero, que no quede nadie dentro.
    kill_inside(dir, until)?;
    let worktree = issued(dir)?.order.worktree;
    if let Err(e) = worktree.symlink_metadata()
        && e.kind() == io::ErrorKind::NotFound
    {
        // Se borró entera: no hay nada que reponer.
        done()?;
        return Ok(Settled::Repaired(Vec::new()));
    }
    let (before, extra) = Before::load(&dir.join("before"))?;
    let opened = Opened::load(&dir.join("opened")).map_err(named("leer lo abierto"))?;
    let (touched, errors) = before.restore(&worktree, &extra, opened);
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    done()?;
    Ok(Settled::Repaired(touched.into_iter().collect()))
}

/// Al arrancar el daemon: ningún permiso de antes vale, y lo que quedara a medias se repone.
/// Devuelve lo que no se ha podido dejar bien.
pub fn settle_all(root: &Path) -> Vec<(PathBuf, String)> {
    let dirs = match all(root) {
        Ok(dirs) => dirs,
        Err(e) => return vec![(root.into(), e.to_string())],
    };
    let mut failed = Vec::new();
    for dir in dirs {
        // Se quedó a medio apuntar: no llegó a existir.
        let settled = present(&dir, "lock").and_then(|made| {
            if made {
                settle(&dir, true).map(drop)
            } else {
                fs::remove_dir_all(&dir).map_err(named("borrar el permiso"))
            }
        });
        if let Err(e) = settled {
            failed.push((dir, e));
        }
    }
    failed
}

/// Primera línea de `before`: lo que hay detrás, en orden.
#[derive(Serialize, Deserialize)]
struct Index {
    extra: Vec<String>,
    kept: Vec<(PathBuf, u32, Option<usize>)>,
}

impl Opened {
    /// Lo que quedó apuntado en `journal`, y dónde seguir apuntando.
    pub(super) fn load(journal: &Path) -> io::Result<Self> {
        let modes = match read_optional(journal)? {
            Some(saved) => serde_json::from_slice(&saved)?,
            None => Default::default(),
        };
        Ok(Self {
            modes,
            journal: Some(journal.into()),
        })
    }

    pub(super) fn save(&self) -> io::Result<()> {
        match &self.journal {
            Some(path) => write_whole(path, &serde_json::to_vec(&self.modes)?),
            None => Ok(()),
        }
    }
}

impl Before {
    fn save(&self, path: &Path, extra: &[String]) -> Result<(), String> {
        let index = Index {
            extra: extra.to_vec(),
            kept: self
                .kept
                .iter()
                .map(|(rel, kept)| match kept {
                    super::Kept::Dir { mode } => (rel.clone(), *mode, None),
                    super::Kept::File { content, mode } => {
                        (rel.clone(), *mode, Some(content.len()))
                    }
                })
                .collect(),
        };
        let mut all = json(&index)?;
        all.push(b'\n');
        for kept in self.kept.values() {
            if let super::Kept::File { content, .. } = kept {
                all.extend_from_slice(content);
            }
        }
        write_whole(path, &all).map_err(named("guardar lo protegido"))
    }

    fn load(path: &Path) -> Result<(Self, Vec<String>), String> {
        let broken = || "la copia de lo protegido no se entiende".to_owned();
        let all = fs::read(path).map_err(named("leer lo protegido"))?;
        let end = all.iter().position(|b| *b == b'\n').ok_or_else(broken)?;
        let index: Index = serde_json::from_slice(&all[..end]).map_err(|_| broken())?;
        let mut rest = &all[end + 1..];
        let mut kept = std::collections::BTreeMap::new();
        for (rel, mode, size) in index.kept {
            let item = match size {
                None => super::Kept::Dir { mode },
                Some(size) => {
                    let (content, after) = rest.split_at_checked(size).ok_or_else(broken)?;
                    rest = after;
                    super::Kept::File {
                        content: content.to_vec(),
                        mode,
                    }
                }
            };
            kept.insert(rel, item);
        }
        if !rest.is_empty() {
            return Err(broken());
        }
        let before = Self {
            mounts: Vec::new(),
            kept,
        };
        Ok((before, index.extra))
    }
}

/// Tubería por la que `bwrap` cuenta cuál es su primer proceso.
pub(super) fn read_child_pid(mut info: io::PipeReader) -> Result<i32, String> {
    #[derive(Deserialize)]
    struct Info {
        #[serde(rename = "child-pid")]
        child_pid: i32,
    }
    let mut said = Vec::new();
    let mut chunk = [0_u8; 512];
    // No se espera al final: el otro extremo puede quedarse abierto.
    while !said.contains(&b'}') {
        match info.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => said.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(named("identificar el encierro")(e)),
        }
    }
    let info: Info =
        serde_json::from_slice(&said).map_err(|_| "bubblewrap no ha podido encerrar la orden")?;
    Ok(info.child_pid)
}

/// La orden de shell que se entrega al motor en lugar de la que pidió.
pub fn command(program: &Path, ticket: &Path) -> Option<String> {
    let quoted = |path: &Path| {
        let text = path.to_str()?;
        path.is_absolute()
            .then(|| format!("'{}'", text.replace('\'', r"'\''")))
    };
    // Un salto de línea en la ruta complicaría lo que se enseña y no hace ninguna falta.
    let plain = |path: &Path| !path.as_os_str().as_bytes().iter().any(u8::is_ascii_control);
    (plain(program) && plain(ticket)).then_some(())?;
    Some(format!(
        "{} confined-run --ticket {}",
        quoted(program)?,
        quoted(ticket)?
    ))
}
