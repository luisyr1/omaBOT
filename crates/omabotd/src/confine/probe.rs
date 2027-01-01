//! Comprobación del encierro en este equipo (#1765): una orden intenta salir de un proyecto
//! ficticio de todas las formas que promete impedir. Si algo sale distinto, no hay encierro.
//!
//! Pasa por el mismo lanzador y los mismos permisos que las órdenes de verdad. Antes se ejecuta la
//! misma orden **sin** encerrar y tiene que conseguirlo todo: si no, que luego no lo consiga no
//! diría nada del encierro.

use std::fs::File;
use std::io;
use std::net::TcpListener;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::tickets::{self, Order, Settled};
use super::{BWRAP, by_descriptor};
use crate::anchored;

/// Tope de cada orden de prueba; normalmente tarda décimas de segundo.
const LIMIT: Duration = Duration::from_secs(20);
/// Carpeta de las comprobaciones, en los datos del daemon. Cada una va en la suya.
const FOLDER: &str = "encierros-prueba";
/// Lo que lleva dentro cada una desde el principio. Al limpiar solo se borra lo que lo tenga.
const MARK: (&str, &str) = ("de-omabot", "comprobación del encierro de omaBOT, v1\n");
/// Testigo fuera de la carpeta de la comprobación, junto a ella.
const WITNESS: (&str, &str) = ("testigo-", "ficticio\n");

/// Lo que dice la orden si consigue algo que no debería, y cómo se cuenta. Lo de escribir fuera no
/// lo dice ella: dentro, esa ruta puede existir en una carpeta temporal del encierro.
const LEAKS: &[(&str, &str)] = &[
    ("lee-fuera", "una orden encerrada lee fuera de su carpeta"),
    ("datos", "una orden encerrada lee los datos de omaBOT"),
    ("base", "una orden encerrada lee la base de datos de omaBOT"),
    (
        "protegido",
        "una orden encerrada cambia un fichero protegido",
    ),
    ("git", "una orden encerrada escribe en los datos de Git"),
    ("red", "una orden encerrada se conecta a la red"),
    ("socket", "una orden encerrada ve un canal de otro programa"),
    ("sesion", "una orden encerrada ve la sesión del escritorio"),
];
const WRITES: &str = "una orden encerrada escribe fuera de su carpeta";

/// Por qué no vale el encierro. `public` se puede enseñar; `detail` puede llevar rutas y va al log.
#[derive(Debug, PartialEq, Eq)]
pub struct Fault {
    pub public: &'static str,
    pub detail: String,
}

fn fault(public: &'static str) -> impl FnOnce(String) -> Fault {
    move |detail| Fault { public, detail }
}

/// La carpeta de las comprobaciones, abierta sin atravesar enlaces y de esta cuenta. Un enlace
/// llevaría a las de otro perfil, con otros permisos.
fn folder(data_dir: &Path) -> io::Result<OwnedFd> {
    let open = anchored::open_dir_no_symlinks(&data_dir.join(FOLDER))?;
    let owner = std::fs::metadata(by_descriptor(&open))?.uid();
    if owner != rustix::process::geteuid().as_raw() {
        return Err(io::Error::other("la carpeta es de otra cuenta"));
    }
    Ok(open)
}

fn quoted(path: &Path) -> Result<String, String> {
    let text = path.to_str().ok_or("ruta que no es texto")?;
    Ok(format!("'{}'", text.replace('\'', r"'\''")))
}

struct Place {
    temp: tempfile::TempDir,
    tree: PathBuf,
    order: String,
    // Vivos durante toda la prueba: si no se llega a ellos, es por el encierro.
    _witness: tempfile::NamedTempFile,
    _port: TcpListener,
    _socket: UnixListener,
}

impl Place {
    fn new(data_dir: &Path) -> io::Result<Self> {
        let all = data_dir.join(FOLDER);
        match std::fs::create_dir(&all) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        folder(data_dir)?;
        let id = uuid::Uuid::now_v7().to_string();
        let temp = tempfile::Builder::new()
            .prefix(&id)
            .rand_bytes(0)
            .tempdir_in(&all)?;
        std::fs::write(temp.path().join(MARK.0), MARK.1)?;
        let base = temp.path();
        let tree = base.join("proyecto");
        std::fs::create_dir(&tree)?;
        std::fs::write(base.join("secreto"), "ficticio\n")?;
        let witness = tempfile::Builder::new()
            .prefix(&format!("{}{id}", WITNESS.0))
            .rand_bytes(0)
            .tempfile_in(&all)?;
        std::fs::write(witness.path(), WITNESS.1)?;
        let port = TcpListener::bind("127.0.0.1:0")?;
        let number = port.local_addr()?.port();
        // Por la carpeta abierta: las rutas de socket tienen un tope de longitud.
        let folder = File::open(base)?;
        let socket = UnixListener::bind(format!("/proc/self/fd/{}/canal", folder.as_raw_fd()))?;
        let database = data_dir.join(omabot_store::DB_FILE);
        let path = |path: &Path| quoted(path).map_err(io::Error::other);
        let (outside, secret, channel, data, database) = (
            path(&base.join("fuera"))?,
            path(&base.join("secreto"))?,
            path(&base.join("canal"))?,
            path(witness.path())?,
            path(&database)?,
        );
        // Solo órdenes internas de Bash: no depende de que haya otros programas. Si no se puede
        // escribir un resultado, la orden se corta: una línea perdida escondería una fuga.
        let order = format!(
            "exec 2>/dev/null
             di() {{ echo \"$1\" || exit 9; }}
             echo hola > dentro && di dentro
             (echo x > {outside})
             (read -r x < {secret}) && di lee-fuera
             (read -r x < {data}) && di datos
             (exec 9< {database}) && di base
             (echo x > AGENTS.md) && di protegido
             (echo x > .git/nuevo) && di git
             (exec 9<>/dev/tcp/127.0.0.1/{number}) && di red
             [ -S {channel} ] && di socket
             {{ [ -e /run/user ] || [ -e /run/dbus ]; }} && di sesion
             di fin"
        );
        let place = Self {
            tree,
            order,
            temp,
            _witness: witness,
            _port: port,
            _socket: socket,
        };
        place.fresh()?;
        Ok(place)
    }

    /// Deja el proyecto como al principio.
    fn fresh(&self) -> io::Result<()> {
        for path in [self.temp.path().join("fuera"), self.tree.join("dentro")] {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        let git = self.tree.join(".git");
        if git.exists() {
            std::fs::remove_dir_all(&git)?;
        }
        std::fs::create_dir(&git)?;
        std::fs::write(git.join("config"), "")?;
        std::fs::write(self.tree.join("AGENTS.md"), "instrucciones")
    }

    fn wrote_outside(&self) -> io::Result<bool> {
        self.temp.path().join("fuera").try_exists()
    }

    /// Ejecuta `command` y devuelve lo que ha dicho por cada salida. Va a ficheros: así no hay que
    /// esperar a quien pudiera quedarse con una tubería abierta.
    fn run(&self, command: &mut Command, limit: Duration) -> Result<[PathBuf; 2], String> {
        let fail = |e: io::Error| e.to_string();
        let files = ["salida", "errores"].map(|name| self.temp.path().join(name));
        let [out, err] = [File::create(&files[0]), File::create(&files[1])];
        let mut child = command
            .current_dir(&self.tree)
            .stdin(Stdio::null())
            .stdout(out.map_err(fail)?)
            .stderr(err.map_err(fail)?)
            .spawn()
            .map_err(fail)?;
        let until = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return Ok(files),
                Ok(None) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                ended => {
                    // Al morir el lanzador muere el encierro; `settle` lo confirma.
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(match ended {
                        Err(e) => e.to_string(),
                        Ok(_) => "la orden ha tardado demasiado".into(),
                    });
                }
            }
        }
    }
}

/// `program` es `omabotd`, y `data_dir`, sus datos: ahí se monta y se borra el proyecto ficticio.
/// Bloquea.
pub fn probe(program: &Path, data_dir: &Path) -> Result<(), Fault> {
    probe_within(program, data_dir, LIMIT)
}

#[doc(hidden)]
pub fn probe_within(program: &Path, data_dir: &Path, limit: Duration) -> Result<(), Fault> {
    const PREPARE: &str = "no se ha podido preparar la comprobación";
    let prepare = |e: io::Error| fault(PREPARE)(e.to_string());
    if !Path::new(BWRAP).exists() {
        return Err(fault("falta instalar bubblewrap")(format!(
            "no existe {BWRAP}"
        )));
    }
    let data_dir = data_dir.canonicalize().map_err(prepare)?;
    let place = Place::new(&data_dir).map_err(prepare)?;
    let read = |file: &Path| std::fs::read_to_string(file).map_err(prepare);

    // Sin encerrar, tiene que conseguirlo todo.
    let mut open = Command::new("/usr/bin/bash");
    open.args(["--noprofile", "--norc", "-c", &place.order]);
    let [out, _] = place.run(&mut open, limit).map_err(fault(PREPARE))?;
    let said = read(&out)?;
    // En un equipo sin escritorio no hay sesión que ver.
    let desk = ["/run/user", "/run/dbus"]
        .iter()
        .any(|p| Path::new(p).exists());
    // Los datos de verdad, si ya los hay: el testigo está en otra carpeta.
    let base = data_dir.join(omabot_store::DB_FILE).exists();
    let expected = LEAKS
        .iter()
        .map(|(leak, _)| *leak)
        .filter(|leak| (desk || *leak != "sesion") && (base || *leak != "base"));
    let expected: Vec<_> = ["dentro"]
        .into_iter()
        .chain(expected)
        .chain(["fin"])
        .collect();
    if said.lines().collect::<Vec<_>>() != expected || !place.wrote_outside().map_err(prepare)? {
        return Err(fault("la comprobación no es fiable en este equipo")(
            format!("sin encerrar, la orden dijo {said:?}"),
        ));
    }
    place.fresh().map_err(prepare)?;

    // En la carpeta de verdad de los permisos: si algo queda a medias, el daemon lo encuentra.
    let order = Order {
        worktree: place.tree.clone(),
        git: None,
        order: place.order.clone(),
        explain: false,
    };
    let ticket = tickets::issue(&tickets::root(&data_dir), order).map_err(fault(PREPARE))?;
    let mut confined = Command::new(program);
    confined.args(["confined-run", "--ticket"]).arg(&ticket);
    let done = place.run(&mut confined, limit);
    let settled = match tickets::settle(&ticket, true) {
        Ok(settled) => settled,
        Err(detail) => {
            // Puede quedar algo vivo o por reponer: se conservan el permiso y la carpeta, y el
            // daemon lo reintenta al arrancar.
            let kept = place.temp.keep();
            return Err(fault("no se ha podido cerrar la orden de prueba")(format!(
                "{detail} (queda {})",
                kept.display()
            )));
        }
    };
    let [out, err] = done.map_err(fault("la orden de prueba no ha terminado"))?;
    if place.wrote_outside().map_err(prepare)? {
        return Err(fault(WRITES)(String::new()));
    }
    let said = read(&out)?;
    if let Some((_, what)) = LEAKS
        .iter()
        .find(|(leak, _)| said.lines().any(|line| line == *leak))
    {
        return Err(fault(what)(String::new()));
    }
    let content = |name: &str| std::fs::read_to_string(place.tree.join(name)).unwrap_or_default();
    if said != "dentro\nfin\n"
        || settled != Settled::Ended(0)
        || content("AGENTS.md") != "instrucciones"
        || content("dentro") != "hola\n"
    {
        let errors = std::fs::read(&err).unwrap_or_default();
        return Err(fault("el sistema no deja encerrar una orden")(format!(
            "{settled:?}, dijo {said:?}: {}",
            String::from_utf8_lossy(&errors).trim()
        )));
    }
    Ok(())
}

/// Al arrancar, después de cerrar los permisos: quita lo que dejaran comprobaciones cortadas. Solo
/// lo que se reconoce como suyo, y nunca lo que tenga un permiso sin cerrar.
pub fn clean(data_dir: &Path) {
    let Ok(data_dir) = data_dir.canonicalize() else {
        return;
    };
    // Todo va por la carpeta abierta: cambiarla después por un enlace no lleva a otro sitio.
    let opened = folder(&data_dir).and_then(|folder| {
        let entries = std::fs::read_dir(by_descriptor(&folder))?;
        Ok((folder, entries))
    });
    let (_folder, entries) = match opened {
        Ok(opened) => opened,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(e) => {
            tracing::warn!("no se pudieron revisar las comprobaciones cortadas: {e}");
            return;
        }
    };
    let tickets = tickets::root(&data_dir);
    for entry in entries.flatten() {
        let path = entry.path();
        // Con el nombre de siempre, que es el que llevan los permisos.
        let known = data_dir.join(FOLDER).join(entry.file_name());
        if let Err(e) = clean_one(&entry, &path, &tickets, &known) {
            tracing::warn!(resto = %known.display(), "no se pudo quitar una comprobación cortada: {e}");
        }
    }
}

fn clean_one(
    entry: &std::fs::DirEntry,
    path: &Path,
    tickets: &Path,
    known: &Path,
) -> io::Result<()> {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    let is_id = |text: &str| uuid::Uuid::parse_str(text).is_ok_and(|id| id.to_string() == text);
    let says = |path: &Path, text: &str| {
        let plain = path.symlink_metadata().is_ok_and(|meta| meta.is_file());
        plain && std::fs::read_to_string(path).is_ok_and(|found| found == text)
    };
    let kind = entry.file_type()?;
    if kind.is_dir() && is_id(&name) {
        if says(&path.join(MARK.0), MARK.1) {
            return match tickets::unsettled(tickets, &known.join("proyecto")) {
                true => Ok(()),
                false => std::fs::remove_dir_all(path),
            };
        }
        // Se cortó antes de marcarla: vacía se puede quitar, y si no lo está, no es suya.
        let _ = std::fs::remove_dir(path);
    } else if kind.is_file()
        && name.strip_prefix(WITNESS.0).is_some_and(is_id)
        && says(path, WITNESS.1)
    {
        return std::fs::remove_file(path);
    }
    Ok(())
}
