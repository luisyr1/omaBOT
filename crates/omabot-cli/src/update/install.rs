//! Entrega del candidato al instalador de su revisión con espera segura.
//! El instalador de #745 admite «omabot versión (SHA)» desde #835.

use super::build::{Candidate, EXECUTABLES};
use omabot_proto::update::{
    UpdateAction, UpdateReply, UpdateRequest, UpdateState, require_update_support,
};
use omabot_proto::{MessageId as OperationId, Reply, Request, to_line};
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File};
use std::io::{self, BufRead, BufReader, Error, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Recursos de ejecución del paquete de scripts/release.py.
const ASSETS: &[&str] = &[
    "scripts/install.sh",
    "scripts/base-datos.py",
    "scripts/entorno-linux.sh",
    "packaging/desktop/install-links.sh",
    "packaging/desktop/install-links.py",
    "packaging/desktop/omabot.desktop",
    "packaging/systemd/omabotd.service",
    "packaging/systemd/restore-install-backup.py",
    "apps/desktop/src-tauri/icons/icon.svg",
    "apps/desktop/src-tauri/icons/32x32.png",
    "apps/desktop/src-tauri/icons/64x64.png",
    "apps/desktop/src-tauri/icons/128x128.png",
    "apps/desktop/src-tauri/icons/128x128@2x.png",
    "apps/desktop/src-tauri/icons/icon.png",
];

pub struct Profile<'a> {
    pub home: &'a Path,
    pub path: &'a OsStr,
    pub runtime: &'a Path,
    pub data: &'a Path,
    pub socket: &'a Path,
    pub id: &'a str,
}

fn digest(path: &Path) -> io::Result<Vec<u8>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(Error::other("El archivo del paquete no es regular"));
    }
    let output = Command::new("/usr/bin/sha256sum")
        .env_clear()
        .stdin(File::open(path)?)
        .output()?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(Error::other("No se pudo verificar el paquete"));
    }
    Ok(output.stdout)
}

// Mantener la conexión original. Nunca preparar ni cancelar en el daemon nuevo.
struct Wait<S: Read + Write> {
    socket: BufReader<S>,
    id: u64,
    operation: OperationId,
    prepared: bool,
}

impl<S: Read + Write> Wait<S> {
    fn connect(socket: S) -> io::Result<Self> {
        let mut wait = Self {
            socket: BufReader::new(socket),
            id: 0,
            operation: OperationId::now_v7(),
            prepared: false,
        };
        let hello: Reply = serde_json::from_value(wait.exchange(json!(Request::Hello {
            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
            client: "omabot-cli".into(),
            client_version: Some(env!("CARGO_PKG_VERSION").into()),
        }))?)?;
        require_update_support(&hello).map_err(|why| match hello {
            Reply::Hello { .. } => Error::new(io::ErrorKind::Unsupported, format!(
                "{why} Deja terminar los encargos, evita iniciar otros y actualiza manualmente una vez antes de volver a intentarlo."
            )),
            _ => Error::other(why),
        })?;
        Ok(wait)
    }

    fn exchange(&mut self, req: Value) -> io::Result<Value> {
        self.id += 1;
        let line = to_line(&json!({"id": self.id, "req": req}));
        self.socket.get_mut().write_all(line.as_bytes())?;
        let mut answer = String::new();
        self.socket.by_ref().take(65536).read_line(&mut answer)?;
        let mut msg: Value = serde_json::from_str(&answer)?;
        if !answer.ends_with('\n') || msg["kind"] != "reply" || msg["id"] != self.id {
            return Err(Error::other("Respuesta inesperada durante la espera"));
        }
        Ok(msg["reply"].take())
    }

    fn update(&mut self, action: UpdateAction) -> io::Result<UpdateState> {
        let request = UpdateRequest {
            action,
            operation_id: self.operation,
        };
        let reply: UpdateReply = serde_json::from_value(self.exchange(json!(request))?)?;
        reply.state_for(self.operation).map_err(Error::other)
    }

    fn ready(&mut self) -> io::Result<bool> {
        self.prepared = true;
        match self.update(UpdateAction::PrepareUpdate)? {
            UpdateState::Ready => Ok(true),
            UpdateState::Waiting => Ok(false),
            UpdateState::Cancelled => Err(Error::other("Espera cancelada")),
        }
    }

    // La autorización se consume una sola vez. Si falla una renovación,
    // cerrar el canal impide parar aunque el instalador todavía esté preparando.
    fn authorize_stop(&mut self, mut channel: File, mut renewed: Instant) -> io::Result<()> {
        let denied = || Error::other("Se perdió la espera segura antes de parar omaBOT");
        loop {
            // #822 concede 60 s. No recuperar una reserva caducada con PrepareUpdate.
            if renewed.elapsed() >= Duration::from_secs(30) {
                return Err(denied());
            }
            if renewed.elapsed() >= Duration::from_secs(10) {
                renewed = Instant::now();
                if !self.ready()? {
                    return Err(denied());
                }
                continue;
            }
            let mut request = [0];
            match channel.read(&mut request) {
                Ok(1) if request[0] == b'?' => {
                    if self.update(UpdateAction::QueryUpdate)? != UpdateState::Ready
                        || renewed.elapsed() >= Duration::from_secs(30)
                    {
                        return Err(denied());
                    }
                    return channel.write_all(b"ready\n");
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => return Err(denied()),
            }
        }
    }
}

impl<S: Read + Write> Drop for Wait<S> {
    fn drop(&mut self) {
        if self.prepared {
            let _ = self.update(UpdateAction::CancelUpdate);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    /// Conexión compatible, antes de pedir la espera, aunque sea inmediata.
    Waiting,
    /// Instalador lanzado. Aún puede denegarse la parada.
    Installing,
    /// Comprobación del reinicio, no el instante de arranque. En modo
    /// --paquete-cli con servicio activo, el instalador solo termina bien
    /// tras arrancarlo y obtener respuesta. No hay señal durante el arranque
    /// ni en la recuperación. Falta verificar el servicio desde la CLI.
    Restarting,
}

#[cfg(test)]
pub static TEST_SERVICE: std::sync::OnceLock<File> = std::sync::OnceLock::new();

#[cfg(test)]
fn connect_service(_: &Path) -> io::Result<File> {
    TEST_SERVICE
        .get()
        .ok_or_else(|| Error::other("Falta el doble del servicio"))?
        .try_clone()
}

#[cfg(not(test))]
fn connect_service(path: &Path) -> io::Result<UnixStream> {
    let socket = UnixStream::connect(path)?;
    let timeout = Some(Duration::from_secs(5));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    Ok(socket)
}

/// El llamador puede cancelar hasta la entrega. Desde entonces la copia y
/// la recuperación pertenecen al instalador, incluso si se pierde el socket.
pub fn reinstall(
    candidate: Candidate,
    profile: &Profile<'_>,
    checkpoint: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    reinstall_with(candidate, profile, checkpoint, connect_service)
}

/// El observador debe volver enseguida y no cancela. Si se aceptan
/// cancelaciones entre checkpoints, usar reinstall_with_handoff.
pub fn reinstall_with_progress(
    candidate: Candidate,
    profile: &Profile<'_>,
    checkpoint: impl FnMut() -> io::Result<()>,
    progress: impl FnMut(Stage),
) -> io::Result<()> {
    reinstall_with_handoff(candidate, profile, checkpoint, || Ok(()), progress)
}

/// Para #847, handoff debe retirar atómicamente el marcador de espera tras
/// lanzar el hijo, antes de Installing. Si ya se aceptó una cancelación,
/// debe devolver error. Solo se consulta checkpoint durante Waiting.
pub fn reinstall_with_handoff(
    candidate: Candidate,
    profile: &Profile<'_>,
    checkpoint: impl FnMut() -> io::Result<()>,
    handoff: impl FnOnce() -> io::Result<()>,
    progress: impl FnMut(Stage),
) -> io::Result<()> {
    reinstall_observed(
        candidate,
        profile,
        checkpoint,
        handoff,
        progress,
        connect_service,
        Command::spawn,
    )
}

pub(crate) fn reinstall_with<S: Read + Write>(
    candidate: Candidate,
    profile: &Profile<'_>,
    checkpoint: impl FnMut() -> io::Result<()>,
    connect: impl FnOnce(&Path) -> io::Result<S>,
) -> io::Result<()> {
    reinstall_observed(
        candidate,
        profile,
        checkpoint,
        || Ok(()),
        |_| {},
        connect,
        Command::spawn,
    )
}

pub(crate) fn reinstall_observed<S: Read + Write>(
    candidate: Candidate,
    profile: &Profile<'_>,
    mut checkpoint: impl FnMut() -> io::Result<()>,
    handoff: impl FnOnce() -> io::Result<()>,
    mut progress: impl FnMut(Stage),
    connect: impl FnOnce(&Path) -> io::Result<S>,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> io::Result<()> {
    let tree = candidate.tree();
    let sha = candidate.sha();
    let hex = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    if !matches!(sha.len(), 40 | 64)
        || !hex(sha)
        || profile.id.len() != 32
        || !hex(profile.id)
        || !profile.data.is_absolute()
        || !profile.socket.is_absolute()
        || !profile.home.is_absolute()
        || !profile.runtime.is_absolute()
        || !tree.is_absolute()
    {
        return Err(Error::other("Revisión o perfil de instalación inválido"));
    }

    // DIRECTORIO solo publica archivos. El ciclo completo de #745 requiere
    // install.sh junto a los tres binarios, sin DIRECTORIO ni --build.
    let package = tree.join(".omabot-package");
    DirBuilder::new().mode(0o700).create(&package)?;
    let mut files = Vec::new();
    let mut installer = Vec::new();
    for &asset in ASSETS {
        // Leer el objeto elegido, aunque la compilación haya alterado el checkout.
        let blob = Command::new("git")
            .current_dir(tree)
            .env_clear()
            .env("PATH", profile.path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args(["--no-replace-objects", "cat-file", "blob"])
            .arg(format!("{sha}:{asset}"))
            .output()?;
        if !blob.status.success() || blob.stdout.is_empty() {
            return Err(Error::other(format!(
                "Falta {asset} en la revisión elegida"
            )));
        }
        let name = if asset == "scripts/install.sh" {
            "install.sh"
        } else {
            asset
        };
        let dest = package.join(name);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, &blob.stdout)?;
        if name == "install.sh" {
            installer = blob.stdout;
        }
        if name.ends_with(".sh") {
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o700))?;
        }
        files.push((name, digest(&dest)?));
    }
    let release = candidate.release();
    for name in EXECUTABLES {
        let source = release.join(name);
        let meta = source.symlink_metadata()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return Err(Error::other(format!("Candidato inválido: {name}")));
        }
        let dest = package.join(name);
        fs::copy(source, &dest)?;
    }

    // Bash recibe los bytes del objeto Git, nunca vuelve a abrir install.sh.
    // El directorio actual conserva la raíz del paquete también al verificar.
    let command = || {
        let mut cmd = Command::new("/bin/bash");
        cmd.arg("-c")
            .arg(OsStr::from_bytes(&installer))
            .args(["./install.sh", "--paquete-cli"])
            .env_clear()
            .env("HOME", profile.home)
            .env("PATH", profile.path)
            .env("XDG_RUNTIME_DIR", profile.runtime)
            .current_dir(&package)
            .stdin(Stdio::null());
        cmd
    };
    let check_package = || -> io::Result<()> {
        for (name, expected) in &files {
            if &digest(&package.join(name))? != expected {
                return Err(Error::other(format!("Ha cambiado {name}")));
            }
        }
        candidate.verify(&package)
    };
    let verify_service = || -> io::Result<()> {
        if !command()
            .arg("--verificar-servicio")
            .arg(profile.data)
            .arg(profile.socket)
            .arg(profile.id)
            .status()?
            .success()
        {
            return Err(Error::other("No se pudo verificar el servicio y su perfil"));
        }
        Ok(())
    };
    check_package()?;
    let mut wait = Wait::connect(connect(profile.socket)?)?;
    progress(Stage::Waiting);
    while !wait.ready()? {
        checkpoint()?;
        std::thread::sleep(Duration::from_millis(250));
    }
    checkpoint()?;
    check_package()?;
    verify_service()?;
    // Una sola entrega. La copia y la recuperación pertenecen al instalador,
    // que puede haber migrado ya la base. Conservar su diagnóstico en stderr.
    checkpoint()?;
    let renewed = Instant::now();
    if !wait.ready()? {
        return Err(Error::other("El equipo ya no está preparado"));
    }
    check_package()?;
    let (parent, child_side) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    let mut child = spawn(command().arg("--yes").stdin(OwnedFd::from(child_side)))?;
    if let Err(error) = handoff() {
        // El hijo puede estar esperando la autorización para parar.
        drop(parent);
        child.wait()?;
        return Err(error);
    }
    progress(Stage::Installing);
    let authorization = wait.authorize_stop(File::from(OwnedFd::from(parent)), renewed);
    // Esperar siempre la recuperación. Tras autorizar, el cierre del socket
    // del daemon anterior forma parte del reinicio normal.
    let status = child.wait()?;
    authorization?;
    if !status.success() {
        return Err(Error::other("Falló la reinstalación de omaBOT"));
    }
    check_package()?;
    // La verificación del servicio ejecuta la CLI publicada.
    let installed = profile.home.join(".local/bin");
    candidate.verify(&installed)?;
    progress(Stage::Restarting);
    verify_service()?;
    candidate.verify(&installed)
}
