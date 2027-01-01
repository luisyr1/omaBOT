//! Encierro de órdenes en el worktree de una tarea (#1765), con bubblewrap.
//!
//! Es la base del modo Autónomo: una orden solo puede ir sin preguntar si no puede salir de su
//! copia del proyecto. Este módulo no decide nada ni enciende ningún modo; solo ejecuta una
//! orden encerrada o dice por qué no puede. **Nunca** la ejecuta sin encierro.
//!
//! Dentro solo existen: el sistema (`/usr` y lo mínimo de `/etc`) y unas pocas herramientas de
//! la carpeta personal, de solo lectura; el worktree, escribible salvo `.git` y las rutas de
//! `protected.rs`; y un `/tmp` propio. No hay red, bus, sockets de omaBOT ni variables de
//! entorno heredadas.
//!
//! Un montaje no puede impedir que se **cree** un `AGENTS.md` donde no lo había, ni que se mueva
//! la carpeta que lo contiene. Por eso el lanzador apunta antes lo protegido y, cuando ya no
//! queda ningún proceso dentro, lo deja como estaba. Si matan al lanzador, el encierro muere con
//! él pero ese repaso no se hace. Con un permiso del daemon (`tickets`), lo hace el daemon.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::{Metadata, Permissions, ReadDir};
use std::io::{self, Read as _};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use rustix::fs::{AtFlags, Mode, OFlags};

use crate::anchored;
use crate::protected::{self, Protected};

pub mod probe;
pub mod tickets;
use tickets::Ticket;

/// Ruta fija: con el `PATH` se podría colar otro programa.
const BWRAP: &str = "/usr/bin/bwrap";
/// Tope de lo protegido que se guarda para reponerlo.
const SNAPSHOT_LIMIT: u64 = 32 * 1024 * 1024;
/// Salida cuando la orden no ha llegado a ejecutarse o no se ha podido reponer lo protegido.
pub(crate) const EXIT_NOT_CONFINED: u8 = 125;
/// Salida cuando la orden tocó algo protegido y se ha deshecho.
const EXIT_PROTECTED: u8 = 124;
/// Lo que se dice al pie de una orden muerta si omaBOT había pedido cortarla. No se sabe si murió por
/// eso o justo antes, y no se afirma.
const CUT: &str = "omaBOT ha pedido cortar esta orden, porque se ha apagado el modo Autónomo o se ha \
                   parado el trabajo. Puede que ya hubiera acabado antes por otra causa.";
/// Lo que se dice al pie de la primera orden encerrada de un turno.
const ISOLATED: &str = "omaBOT ha ejecutado esta orden aislada. En las que van así no hay red, y solo \
                        se guardan los cambios de la carpeta de la tarea: los de fuera, también en \
                        /tmp, se impiden o desaparecen al acabar. No cuentes como hecho un cambio de \
                        fuera.";

/// De `/etc`, lo que necesitan el cargador, los nombres de usuario y la hora.
const ETC: &[&str] = &[
    "alternatives",
    "fonts",
    "group",
    "ld.so.cache",
    "ld.so.conf",
    "ld.so.conf.d",
    "localtime",
    "nsswitch.conf",
    "passwd",
];

/// Herramientas de la carpeta personal. Lista cerrada y sin ficheros de credenciales:
/// `~/.cargo/credentials.toml` o `~/.npmrc` no están.
const HOME_TOOLS: &[&str] = &[
    ".cargo/bin",
    ".cargo/git",
    ".cargo/registry",
    ".local/share/mise/installs",
    ".nvm/versions",
    ".rustup/settings.toml",
    ".rustup/toolchains",
];

struct Confinement {
    worktree: PathBuf,
    /// Metadatos de Git fuera del worktree, si es uno enlazado. Los indica quien lanza: no se
    /// leen de `.git`, que vive en la carpeta del bot.
    git_common: Option<PathBuf>,
    home: PathBuf,
    path: OsString,
    /// Dónde empieza la orden: la carpeta de trabajo o una de dentro.
    start: PathBuf,
}

/// Algo protegido, tal como estaba antes de la orden.
enum Kept {
    File { content: Vec<u8>, mode: u32 },
    Dir { mode: u32 },
}

impl Kept {
    fn same(&self, anchor: &OwnedFd, rel: &Path, meta: &Metadata) -> bool {
        match self {
            Self::Dir { mode } => meta.is_dir() && bits(meta) == *mode,
            // El tamaño primero: lo que ha dejado la orden puede ser enorme.
            Self::File { content, mode } => {
                meta.is_file()
                    && bits(meta) == *mode
                    && meta.len() == content.len() as u64
                    && read_below(anchor, rel).is_ok_and(|now| now == *content)
            }
        }
    }
}

fn bits(meta: &Metadata) -> u32 {
    meta.permissions().mode() & 0o7777
}

/// Sockets, tuberías y dispositivos: un socket con nombre atraviesa la falta de red.
fn is_special(meta: &Metadata) -> bool {
    let kind = meta.file_type();
    !kind.is_dir() && !kind.is_file() && !kind.is_symlink()
}

struct Found<'a> {
    rel: PathBuf,
    meta: &'a Metadata,
    /// Protegido por su nombre o por estar dentro de una carpeta protegida.
    guarded: bool,
    /// Lo primero protegido de su rama: ahí va el montaje.
    outermost: bool,
}

/// Ruta de un descriptor ya abierto: lleva a esa misma carpeta aunque cambien su nombre.
fn by_descriptor(dir: &OwnedFd) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

fn open_root(root: &Path) -> Result<OwnedFd, String> {
    anchored::open_dir_no_symlinks(root)
        .map_err(|e| format!("no se pudo abrir la carpeta de trabajo: {e}"))
}

fn open_dir(anchor: &OwnedFd, rel: &Path) -> io::Result<OwnedFd> {
    let rel = if rel.as_os_str().is_empty() {
        Path::new(".")
    } else {
        rel
    };
    Ok(anchored::open_below(
        anchor,
        rel,
        anchored::DIR,
        Mode::empty(),
    )?)
}

fn read_below(anchor: &OwnedFd, rel: &Path) -> io::Result<Vec<u8>> {
    let file = anchored::open_below(anchor, rel, anchored::PATH, Mode::empty())?;
    let mut content = Vec::new();
    anchored::reopen_for_read(&file)?.read_to_end(&mut content)?;
    Ok(content)
}

/// Permisos que tenían las carpetas abiertas para el repaso; al acabar se les devuelven.
///
/// Con `journal`, se apuntan en disco **antes** de abrir cada una: si muere quien repasa, el
/// siguiente repaso sabe cómo estaban.
#[derive(Default)]
struct Opened {
    modes: BTreeMap<PathBuf, u32>,
    journal: Option<PathBuf>,
}

/// Lee una carpeta. Con `opened`, abre antes la que esté cerrada y lo apunta.
fn list(
    anchor: &OwnedFd,
    dir: &Path,
    opened: Option<&mut Opened>,
) -> io::Result<(OwnedFd, ReadDir)> {
    let open = open_dir(anchor, dir)?;
    let path = by_descriptor(&open);
    if let Some(opened) = opened {
        let mode = bits(&std::fs::metadata(&path)?);
        if mode & 0o500 != 0o500 {
            unlock(&open, dir, opened)?;
        }
    }
    let entries = std::fs::read_dir(path)?;
    Ok((open, entries))
}

/// Recorre la carpeta sin entrar en su `.git`. Cada paso va anclado a la raíz y no atraviesa
/// enlaces, aunque alguien los ponga mientras tanto. No se detiene ante un error: los devuelve
/// todos, para que un fichero ilegible no esconda los demás.
fn walk(
    anchor: &OwnedFd,
    root: &Path,
    extra: &[String],
    mut opened: Option<&mut Opened>,
    mut visit: impl FnMut(Found<'_>),
) -> Vec<String> {
    let mut errors = Vec::new();
    // Una pila y no recursión: la orden puede dejar carpetas anidadas sin fin.
    let mut pending = vec![(PathBuf::new(), false)];
    while let Some((dir, inside)) = pending.pop() {
        let mut fail = |path: &Path, e: &io::Error| {
            errors.push(format!("no se pudo revisar {}: {e}", path.display()));
        };
        // El descriptor vive mientras se leen sus entradas: `metadata` va por él.
        let (_open, entries) = match list(anchor, &dir, opened.as_deref_mut()) {
            Ok(found) => found,
            Err(e) => {
                fail(&dir, &e);
                continue;
            }
        };
        for entry in entries {
            let (rel, meta) = match entry.and_then(|entry| {
                let meta = entry.metadata()?;
                Ok((dir.join(entry.file_name()), meta))
            }) {
                Ok(found) => found,
                Err(e) => {
                    fail(&dir, &e);
                    continue;
                }
            };
            if rel == Path::new(".git") {
                continue;
            }
            let guarded = inside || is_protected(root, &rel, extra);
            if meta.is_dir() {
                pending.push((rel.clone(), guarded));
            }
            visit(Found {
                rel,
                meta: &meta,
                guarded,
                outermost: guarded && !inside,
            });
        }
    }
    errors
}

/// Lo que se apunta antes de ejecutar.
struct Before {
    /// Rutas relativas que se montan de solo lectura.
    mounts: Vec<PathBuf>,
    kept: BTreeMap<PathBuf, Kept>,
}

impl Before {
    /// Falla ante cualquier cosa que permitiera salir de la carpeta o no se pudiera reponer.
    fn of(root: &Path, extra: &[String]) -> Result<Self, String> {
        let anchor = open_root(root)?;
        let mut mounts = Vec::new();
        let mut kept = BTreeMap::new();
        let mut bytes = 0_u64;
        let mut refused = Vec::new();
        // Por cada inodo con varios nombres: cuántos tiene, cuántos se han visto y uno de ellos.
        let mut names: HashMap<(u64, u64), (u64, u64, PathBuf)> = HashMap::new();
        let errors = walk(&anchor, root, extra, None, |found| {
            let Found {
                rel,
                meta,
                guarded,
                outermost,
            } = found;
            let shown = rel.display();
            if is_special(meta) {
                refused.push(format!("{shown} comunica con el exterior"));
            } else if meta.is_file() && meta.nlink() > 1 {
                // Escribir por otro nombre cambia el mismo fichero aunque este sea de solo lectura.
                if guarded {
                    refused.push(format!("{shown} está protegido y tiene otro nombre"));
                }
                names
                    .entry((meta.dev(), meta.ino()))
                    .or_insert_with(|| (meta.nlink(), 0, rel.clone()))
                    .1 += 1;
            }
            if !guarded {
                return;
            }
            if meta.file_type().is_symlink() {
                // Un enlace no se puede montar encima: se podría cambiar por otra cosa.
                refused.push(format!("{shown} es un enlace y no se puede proteger"));
                return;
            }
            if outermost {
                mounts.push(rel.clone());
            }
            let mode = bits(meta);
            if meta.is_dir() {
                kept.insert(rel, Kept::Dir { mode });
            } else if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                if bytes > SNAPSHOT_LIMIT {
                    refused.push("hay demasiados ficheros protegidos en esta carpeta".into());
                    return;
                }
                match read_below(&anchor, &rel) {
                    Ok(content) => {
                        kept.insert(rel, Kept::File { content, mode });
                    }
                    Err(e) => refused.push(format!("no se pudo leer {shown}: {e}")),
                }
            }
        });
        // Dentro de la carpeta es normal (Cargo lo hace); con un nombre fuera, saldría de ella.
        refused.extend(
            names
                .values()
                .filter(|(all, seen, _)| all != seen)
                .map(|(_, _, rel)| {
                    format!(
                        "{} es también un fichero de fuera de la carpeta",
                        rel.display()
                    )
                }),
        );
        match errors.into_iter().chain(refused).next() {
            Some(reason) => Err(reason),
            None => Ok(Self { mounts, kept }),
        }
    }

    /// Deja lo protegido como estaba. Solo se llama cuando no queda nadie dentro del encierro.
    /// Devuelve lo que la orden había tocado y lo que no se ha podido reponer; un fallo no
    /// impide reponer lo demás.
    /// Se puede repetir desde cualquier punto en que se quede a medias.
    fn restore(
        &self,
        root: &Path,
        extra: &[String],
        mut opened: Opened,
    ) -> (BTreeSet<PathBuf>, Vec<String>) {
        let anchor = match open_root(root) {
            Ok(anchor) => anchor,
            Err(e) => return (BTreeSet::new(), vec![e]),
        };
        let mut intact = BTreeSet::new();
        let mut wrong = BTreeMap::new();
        let mut errors = walk(&anchor, root, extra, Some(&mut opened), |found| {
            if is_special(found.meta) {
                wrong.insert(found.rel, false);
            } else if found.guarded {
                let same = self
                    .kept
                    .get(&found.rel)
                    .is_some_and(|kept| kept.same(&anchor, &found.rel, found.meta));
                if same {
                    intact.insert(found.rel);
                } else {
                    wrong.insert(found.rel, found.meta.is_dir());
                }
            }
        });
        let mut touched = BTreeSet::new();
        // Al revés: primero lo de dentro.
        for (rel, is_dir) in wrong.iter().rev() {
            // Una carpeta que ya estaba solo ha cambiado de permisos: se arreglan al final.
            let stays = *is_dir && matches!(self.kept.get(rel), Some(Kept::Dir { .. }));
            if !stays && let Err(e) = remove(&anchor, rel, *is_dir, &mut opened) {
                errors.push(format!("no se pudo quitar {}: {e}", rel.display()));
            }
            touched.insert(rel.clone());
        }
        let missing: Vec<_> = self
            .kept
            .iter()
            .filter(|(rel, _)| !intact.contains(*rel))
            .collect();
        for (rel, kept) in &missing {
            let done = match kept {
                Kept::Dir { .. } => make_dirs(&anchor, rel).map(drop),
                Kept::File { content, mode } => create(&anchor, rel, content, *mode, &mut opened),
            };
            if let Err(e) = done {
                errors.push(format!("no se pudo reponer {}: {e}", rel.display()));
            }
            touched.insert((*rel).clone());
        }
        // Los permisos, al final y de dentro afuera.
        let mut modes = opened.modes;
        for (rel, kept) in &self.kept {
            if let Kept::Dir { mode } = kept
                && (!intact.contains(rel) || modes.contains_key(rel))
            {
                modes.insert(rel.clone(), *mode);
            }
        }
        for (rel, mode) in modes.iter().rev() {
            match open_dir(&anchor, rel).and_then(|dir| allow(&dir, *mode)) {
                Ok(()) => {}
                // Una carpeta que había creado la orden y ya se ha quitado.
                Err(e) if e.kind() == io::ErrorKind::NotFound && !self.kept.contains_key(rel) => {}
                Err(e) => errors.push(format!("no se pudo reponer {}: {e}", rel.display())),
            }
        }
        (touched, errors)
    }
}

// Las operaciones van ancladas a la carpeta de trabajo y no atraviesan enlaces: la orden pudo
// cambiar una carpeta por uno que lleva fuera.
//
// Límite: un descriptor sigue a su carpeta si alguien la mueve después de abrirla. Dentro ya no
// queda nadie, así que solo puede hacerlo otro programa de la misma cuenta y sin encerrar, que
// ya podía tocar esos ficheros por sí mismo. Linux no ofrece cómo impedirlo; ver
// `docs/invariantes.md`.

/// Abre `rel` como carpeta, creando lo que falte.
fn make_dirs(anchor: &OwnedFd, rel: &Path) -> io::Result<OwnedFd> {
    let mut dir = open_dir(anchor, Path::new(""))?;
    for part in rel.components() {
        let name = Path::new(part.as_os_str());
        match rustix::fs::mkdirat(&dir, name, Mode::from_raw_mode(0o755)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        dir = anchored::open_below(&dir, name, anchored::DIR, Mode::empty())?;
    }
    Ok(dir)
}

fn allow(dir: &OwnedFd, mode: u32) -> io::Result<()> {
    std::fs::set_permissions(by_descriptor(dir), Permissions::from_mode(mode))
}

/// Abre una carpeta cerrada y apunta los permisos que tenía la primera vez.
fn unlock(dir: &OwnedFd, rel: &Path, opened: &mut Opened) -> io::Result<()> {
    let mode = bits(&std::fs::metadata(by_descriptor(dir))?);
    if !opened.modes.contains_key(rel) {
        opened.modes.insert(rel.to_path_buf(), mode);
        if let Err(e) = opened.save() {
            // Que no parezca apuntada en el siguiente intento.
            opened.modes.remove(rel);
            return Err(e);
        }
    }
    allow(dir, mode | 0o700)
}

fn parent_and_name(rel: &Path) -> io::Result<(&Path, &OsStr)> {
    rel.parent()
        .zip(rel.file_name())
        .ok_or_else(|| io::Error::other("ruta no válida"))
}

fn remove(anchor: &OwnedFd, rel: &Path, is_dir: bool, opened: &mut Opened) -> io::Result<()> {
    let (parent, name) = parent_and_name(rel)?;
    let dir = make_dirs(anchor, parent)?;
    let flags = if is_dir {
        AtFlags::REMOVEDIR
    } else {
        AtFlags::empty()
    };
    match rustix::fs::unlinkat(&dir, name, flags) {
        // La orden pudo quitar el permiso de escritura a la carpeta.
        Err(rustix::io::Errno::ACCESS) => {
            unlock(&dir, parent, opened)?;
            Ok(rustix::fs::unlinkat(&dir, name, flags)?)
        }
        done => Ok(done?),
    }
}

fn create(
    anchor: &OwnedFd,
    rel: &Path,
    content: &[u8],
    mode: u32,
    opened: &mut Opened,
) -> io::Result<()> {
    use std::io::Write as _;
    let (parent, name) = parent_and_name(rel)?;
    let dir = make_dirs(anchor, parent)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let open = || rustix::fs::openat(&dir, name, flags, Mode::from_raw_mode(0o600));
    let file = match open() {
        Err(rustix::io::Errno::ACCESS) => {
            unlock(&dir, parent, opened)?;
            open()?
        }
        file => file?,
    };
    let mut file = std::fs::File::from(file);
    file.write_all(content)?;
    file.set_permissions(Permissions::from_mode(mode))
}

fn is_protected(root: &Path, rel: &Path, extra: &[String]) -> bool {
    let rules = Protected {
        home: None,
        data_dir: None,
        extra,
    };
    // Por separado: la ruta del propio worktree puede llevar una carpeta con nombre protegido.
    let listed = |path: &Path| protected::reason(&path.to_string_lossy(), None, &rules).is_some();
    listed(rel)
        || extra
            .iter()
            .any(|path| path.starts_with('/') && root.join(rel).starts_with(path))
}

impl Confinement {
    /// Las herramientas que hay. Un enlace llevaría a una carpeta que no está en la lista.
    fn tools(&self) -> Vec<PathBuf> {
        HOME_TOOLS
            .iter()
            .map(|name| self.home.join(name))
            .filter(|path| path.canonicalize().ok().as_deref() == Some(path))
            .collect()
    }

    fn check(&self) -> Result<(), String> {
        let owner = rustix::process::geteuid().as_raw();
        if owner == 0 {
            return Err("no se encierran órdenes de root".into());
        }
        let private = |path: &Path, what: &str| {
            let meta = path
                .symlink_metadata()
                .map_err(|e| format!("no se puede usar {what}: {e}"))?;
            if !meta.is_dir() || meta.uid() != owner {
                return Err(format!("{what} no es una carpeta de esta cuenta"));
            }
            if path.canonicalize().ok().as_deref() != Some(path) {
                return Err(format!("la ruta de {what} pasa por un enlace"));
            }
            // Montar la carpeta personal o una que la contenga lo enseñaría todo.
            if self.home.starts_with(path) || system_path(path) {
                return Err(format!("{what} abarca demasiado"));
            }
            Ok(())
        };
        private(&self.worktree, "la carpeta de trabajo")?;
        let git = self
            .worktree
            .join(".git")
            .symlink_metadata()
            .map_err(|_| "la carpeta de trabajo no tiene .git".to_owned())?;
        if git.file_type().is_symlink() {
            return Err(".git es un enlace".into());
        }
        let metadata = match &self.git_common {
            Some(common) => {
                private(common, "la carpeta de Git")?;
                // Con otro Git, el `.git` de aquí solo puede ser el fichero que lo señala: una
                // carpeta se montaría sin haberla revisado.
                if !git.is_file() {
                    return Err(".git no es el fichero de un worktree enlazado".into());
                }
                common.clone()
            }
            None if git.is_dir() => self.worktree.join(".git"),
            None => return Err("falta la carpeta de Git de este worktree".into()),
        };
        // El worktree se monta al final y escribible: taparía lo de solo lectura que contuviera.
        let overlap =
            |path: &Path| path.starts_with(&self.worktree) || self.worktree.starts_with(path);
        if self.git_common.as_deref().is_some_and(overlap)
            || self.tools().iter().any(|tool| overlap(tool))
        {
            return Err("la carpeta de trabajo se mezcla con la de Git o las herramientas".into());
        }
        check_git(&metadata)?;
        for tool in self.tools().iter().filter(|path| path.is_dir()) {
            without_sockets(tool)?;
        }
        Ok(())
    }

    fn arguments(&self, before: &Before) -> Vec<OsString> {
        let mut args: Vec<OsString> = [
            "--unshare-all",
            "--unshare-user",
            "--disable-userns",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
        ]
        .map(OsString::from)
        .to_vec();
        // `/bin`, `/lib`…: enlaces a `/usr` en unas distribuciones y carpetas en otras.
        for name in ["/bin", "/sbin", "/lib", "/lib64"] {
            if let Ok(target) = std::fs::read_link(name) {
                args.extend(["--symlink".into(), target.into(), name.into()]);
            } else if Path::new(name).is_dir() {
                read_only(&mut args, Path::new(name));
            }
        }
        for name in ETC {
            let path = Path::new("/etc").join(name);
            if path.exists() {
                read_only(&mut args, &path);
            }
        }
        args.extend(["--tmpfs".into(), self.home.clone().into()]);
        for path in self.tools() {
            read_only(&mut args, &path);
        }
        if let Some(common) = &self.git_common {
            read_only(&mut args, common);
        }
        args.extend([
            "--bind".into(),
            self.worktree.clone().into(),
            self.worktree.clone().into(),
        ]);
        read_only(&mut args, &self.worktree.join(".git"));
        for rel in &before.mounts {
            read_only(&mut args, &self.worktree.join(rel));
        }
        for (name, value) in [
            ("HOME", self.home.as_os_str()),
            ("PATH", self.path.as_os_str()),
            ("LANG", OsStr::new("C.UTF-8")),
            ("TERM", OsStr::new("dumb")),
            ("TMPDIR", OsStr::new("/tmp")),
            ("CARGO_NET_OFFLINE", OsStr::new("true")),
            ("GIT_OPTIONAL_LOCKS", OsStr::new("0")),
            ("OMABOT_CONFINED", OsStr::new("1")),
        ] {
            args.extend(["--setenv".into(), name.into(), value.into()]);
        }
        args.extend(["--chdir".into(), self.start.clone().into()]);
        args
    }

    /// Ejecuta la orden encerrada y repone lo protegido.
    fn run(&self, order: &OsStr, ticket: Option<&Ticket>) -> Result<u8, String> {
        self.check()?;
        let extra: Vec<String> = protected::extra_from_env()
            .into_iter()
            .map(|path| match path.strip_prefix("~/") {
                Some(rest) => self.home.join(rest).to_string_lossy().into_owned(),
                None => path,
            })
            .collect();
        let before = Before::of(&self.worktree, &extra)?;
        close_inherited_files()?;
        let mut command = Command::new(BWRAP);
        command.args(self.arguments(&before));
        let gate = ticket
            .map(|ticket| {
                ticket.started(&before, &extra)?;
                Gate::new(&mut command)
            })
            .transpose()?;
        let mut child = command
            .args(["--", "/usr/bin/bash", "--noprofile", "--norc", "-c"])
            .arg(order)
            .env_clear()
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("no se pudo iniciar bubblewrap: {e}"))?;
        let opened = ticket
            .zip(gate)
            .map_or(Ok(()), |(ticket, gate)| gate.open(ticket));
        if opened.is_err() {
            // La orden sigue parada en la puerta: no ha hecho nada.
            let _ = child.kill();
        }
        let status = child
            .wait()
            .map_err(|e| format!("no se pudo esperar a la orden: {e}"))?;
        let (touched, errors) = before.restore(
            &self.worktree,
            &extra,
            ticket.map_or_else(Opened::default, Ticket::opened),
        );
        if !touched.is_empty() {
            let list: Vec<_> = touched.iter().map(|p| p.display().to_string()).collect();
            eprintln!(
                "omaBOT ha deshecho cambios en ficheros protegidos: {}",
                list.join(", ")
            );
        }
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        use std::os::unix::process::ExitStatusExt as _;
        let code = if opened.is_err() {
            EXIT_NOT_CONFINED
        } else if !touched.is_empty() {
            EXIT_PROTECTED
        } else {
            status
                .code()
                .or_else(|| status.signal().map(|signal| 128 + signal))
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1)
        };
        // Quien la pidió solo vería que la mataron y creería que ha fallado. Con otro final no se
        // dice: acabó por sí misma, aunque fuera mal y a la vez.
        let killed = status.code() == Some(128 + 9) || status.signal() == Some(9);
        if killed && ticket.is_some_and(Ticket::was_cut) {
            eprintln!("{CUT}");
        }
        if opened.is_ok() && ticket.is_some_and(|ticket| ticket.explain) {
            eprintln!("{ISOLATED}");
        }
        if let Some(ticket) = ticket {
            ticket.finished(code)?;
        }
        opened.map(|()| code)
    }
}

/// Mantiene la orden parada, con el encierro ya montado, hasta que se apunta su proceso. Así
/// nunca hay una orden en marcha que el daemon no sepa cortar.
struct Gate {
    info: io::PipeReader,
    /// El extremo que hereda `bwrap`; se suelta en cuanto arranca.
    info_end: io::PipeWriter,
    door: std::fs::File,
}

impl Gate {
    fn new(command: &mut Command) -> Result<Self, String> {
        let fail = |e: io::Error| format!("no se pudo preparar el encierro: {e}");
        let (info, info_end) = io::pipe().map_err(fail)?;
        let (door, _) = io::pipe().map_err(fail)?;
        // Lectura y escritura en el mismo descriptor: si muere el lanzador, la puerta no se abre
        // por quedarse sin nadie al otro lado.
        let door = std::fs::File::options()
            .read(true)
            .write(true)
            .open(format!("/proc/self/fd/{}", door.as_raw_fd()))
            .map_err(fail)?;
        for (flag, fd) in [
            ("--info-fd", info_end.as_raw_fd()),
            ("--block-fd", door.as_raw_fd()),
        ] {
            command.args([flag, &fd.to_string()]);
        }
        rustix::io::fcntl_setfd(&info_end, rustix::io::FdFlags::empty())
            .and_then(|()| rustix::io::fcntl_setfd(&door, rustix::io::FdFlags::empty()))
            .map_err(|e| fail(e.into()))?;
        Ok(Self {
            info,
            info_end,
            door,
        })
    }

    fn open(self, ticket: &Ticket) -> Result<(), String> {
        use std::io::Write as _;
        let Self {
            info,
            info_end,
            mut door,
        } = self;
        drop(info_end);
        ticket.entered(tickets::read_child_pid(info)?)?;
        door.write_all(b"1")
            .map_err(|e| format!("no se pudo empezar la orden: {e}"))
    }
}

fn read_only(args: &mut Vec<OsString>, path: &Path) {
    args.extend(["--ro-bind".into(), path.into(), path.into()]);
}

fn system_path(path: &Path) -> bool {
    ["/usr", "/etc", "/proc", "/dev", "/sys", "/run", "/boot"]
        .iter()
        .any(|dir| path.starts_with(dir))
        || path == Path::new("/")
        || path == Path::new("/tmp")
}

/// Los metadatos de Git se leen desde dentro: sin claves en la configuración ni sockets.
fn check_git(dir: &Path) -> Result<(), String> {
    let config = std::fs::read_to_string(dir.join("config"))
        .map_err(|e| format!("no se pudo leer la configuración de Git: {e}"))?;
    let secret = config.lines().any(|line| {
        let line = line.to_lowercase();
        line.contains("extraheader")
            || line.split_once("://").is_some_and(|(_, rest)| {
                rest.split('/').next().is_some_and(|host| {
                    host.split_once('@')
                        .is_some_and(|(user, _)| user.contains(':'))
                })
            })
    });
    if secret {
        return Err("la configuración de Git del proyecto guarda una clave".into());
    }
    without_sockets(dir)
}

/// Lo que se monta de solo lectura no puede llevar sockets ni tuberías: se puede conectar con
/// uno aunque el montaje no deje escribir. Uno creado después de mirar no se detecta; tendría
/// que ponerlo un programa de fuera del encierro.
fn without_sockets(tree: &Path) -> Result<(), String> {
    let mut pending = vec![tree.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let fail = |e: io::Error| format!("no se pudo revisar {}: {e}", dir.display());
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            // Git y Cargo borran temporales mientras se mira.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(fail(e)),
        };
        for entry in entries {
            let entry = entry.map_err(fail)?;
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(fail(e)),
            };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if !kind.is_file() && !kind.is_symlink() {
                return Err(format!(
                    "{} comunica con el exterior",
                    entry.path().display()
                ));
            }
        }
    }
    Ok(())
}

/// Nada abierto por quien lanza pasa dentro, salvo la salida.
fn close_inherited_files() -> Result<(), String> {
    // SAFETY: solo marca descriptores para cerrarlos al ejecutar; no toca memoria.
    let done = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3_u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        Err(format!(
            "no se pudieron cerrar los ficheros heredados: {}",
            io::Error::last_os_error()
        ))
    }
}

/// Del `PATH` recibido, solo lo que existirá dentro.
fn inner_path(received: &OsStr, home: &Path) -> OsString {
    let kept = std::env::split_paths(received).filter(|dir| {
        dir.starts_with("/usr")
            || HOME_TOOLS
                .iter()
                .any(|tool| dir.starts_with(home.join(tool)))
    });
    let mut dirs: Vec<PathBuf> = kept.collect();
    for dir in ["/usr/local/bin", "/usr/bin"] {
        if !dirs.iter().any(|known| known == Path::new(dir)) {
            dirs.push(dir.into());
        }
    }
    // Solo falla si una ruta lleva `:`, y ninguna salida de `split_paths` lo lleva.
    std::env::join_paths(dirs).unwrap_or_else(|_| "/usr/bin".into())
}

/// Qué ejecutar, dónde y, si la ha permitido el daemon, con qué permiso.
fn parse(args: &[OsString]) -> Result<(Confinement, OsString, Option<Ticket>), String> {
    let usage = || {
        "uso: omabotd confined-run (--ticket DIR | --worktree DIR [--git DIR] -- ORDEN)".to_owned()
    };
    let (worktree, git_common, order, ticket) = match args {
        [t, dir] if t == "--ticket" => {
            let (ticket, order) = Ticket::take(Path::new(dir))?;
            (order.worktree, order.git, order.order.into(), Some(ticket))
        }
        [w, worktree, end, order] if w == "--worktree" && end == "--" => {
            (worktree.into(), None, order.clone(), None)
        }
        [w, worktree, g, git, end, order] if w == "--worktree" && g == "--git" && end == "--" => {
            (worktree.into(), Some(git.into()), order.clone(), None)
        }
        _ => return Err(usage()),
    };
    if order.as_bytes().is_empty() {
        return Err(usage());
    }
    let home = dirs::home_dir()
        .and_then(|home| home.canonicalize().ok())
        .ok_or("no se encuentra la carpeta personal")?;
    let path = inner_path(&std::env::var_os("PATH").unwrap_or_default(), &home);
    // La shell del motor puede estar en una carpeta de dentro; `current_dir` la da sin enlaces.
    let start = std::env::current_dir()
        .ok()
        .filter(|dir| dir.starts_with(&worktree))
        .unwrap_or_else(|| worktree.clone());
    let confinement = Confinement {
        worktree,
        git_common,
        home,
        path,
        start,
    };
    Ok((confinement, order, ticket))
}

/// `omabotd confined-run`: ejecuta una orden encerrada, o explica por qué no.
pub fn serve_confined_run(args: &[OsString]) -> ExitCode {
    let code = parse(args)
        .and_then(|(confinement, order, ticket)| confinement.run(&order, ticket.as_ref()));
    ExitCode::from(code.unwrap_or_else(|error| {
        eprintln!("omaBOT no ha podido encerrar la orden: {error}");
        EXIT_NOT_CONFINED
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Otro proceso cambia sin parar una carpeta cerrada por un enlace que lleva fuera.
    #[test]
    fn repasar_no_toca_lo_de_fuera_aunque_cambien_una_carpeta_por_un_enlace() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (root, outside) = (base.join("raiz"), base.join("fuera"));
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(outside.join("b")).unwrap();
        for dir in [&outside, &outside.join("b")] {
            std::fs::write(dir.join("AGENTS.md"), "ajeno").unwrap();
            std::fs::set_permissions(dir, Permissions::from_mode(0o100)).unwrap();
        }
        symlink(&outside, root.join("enlace")).unwrap();
        let before = Before {
            mounts: Vec::new(),
            kept: BTreeMap::new(),
        };
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let swapper = scope.spawn(|| {
                let mut swaps = 0;
                while !stop.load(Ordering::Relaxed) {
                    // Intercambio atómico y en la misma carpeta: así basta el permiso de esta.
                    swaps += usize::from(
                        rustix::fs::renameat_with(
                            rustix::fs::CWD,
                            root.join("a"),
                            rustix::fs::CWD,
                            root.join("enlace"),
                            rustix::fs::RenameFlags::EXCHANGE,
                        )
                        .is_ok(),
                    );
                }
                swaps
            });
            let mut entered = 0;
            for _ in 0..3000 {
                for dir in [root.join("a"), root.join("enlace")] {
                    if dir.symlink_metadata().is_ok_and(|meta| meta.is_dir())
                        && let Ok(open) = anchored::open_dir_no_symlinks(&dir)
                    {
                        let _ = allow(&open, 0o000);
                    }
                }
                let (_, errors) = before.restore(&root, &[], Opened::default());
                entered += usize::from(errors.is_empty());
            }
            stop.store(true, Ordering::Relaxed);
            // Si nunca hubiera entrado en la carpeta, la prueba no diría nada.
            assert!(entered > 0 && swapper.join().unwrap() > 0);
        });
        for dir in [&outside, &outside.join("b")] {
            assert_eq!(bits(&dir.metadata().unwrap()), 0o100);
            assert_eq!(
                std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(),
                "ajeno"
            );
            std::fs::set_permissions(dir, Permissions::from_mode(0o700)).unwrap();
        }
    }

    /// Muere quien repasa justo después de abrir una carpeta cerrada: el siguiente repaso, sin
    /// memoria del anterior, la deja con sus permisos.
    #[test]
    fn una_carpeta_abierta_a_medias_recupera_sus_permisos() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("raiz");
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("AGENTS.md"), "nuevo").unwrap();
        std::fs::set_permissions(&docs, Permissions::from_mode(0o500)).unwrap();
        let journal = base.join("opened");
        let before = Before {
            mounts: Vec::new(),
            kept: BTreeMap::new(),
        };
        // Dos veces: muere el lanzador y también quien repasa por él.
        for _ in 0..2 {
            let mut opened = Opened::load(&journal).unwrap();
            let dir = open_dir(&open_root(&root).unwrap(), Path::new("docs")).unwrap();
            unlock(&dir, Path::new("docs"), &mut opened).unwrap();
            assert_eq!(bits(&docs.metadata().unwrap()), 0o700);
        }
        let (touched, errors) = before.restore(&root, &[], Opened::load(&journal).unwrap());
        assert_eq!(errors, Vec::<String>::new());
        assert!(touched.contains(Path::new("docs/AGENTS.md")));
        assert_eq!(bits(&docs.metadata().unwrap()), 0o500);
        // Sin poder apuntarlo, no se abre.
        let mut blind = Opened {
            modes: BTreeMap::new(),
            journal: Some(base.join("no-existe/opened")),
        };
        let dir = open_dir(&open_root(&root).unwrap(), Path::new("docs")).unwrap();
        for _ in 0..2 {
            assert!(unlock(&dir, Path::new("docs"), &mut blind).is_err());
        }
        assert_eq!(bits(&docs.metadata().unwrap()), 0o500);
    }
}
