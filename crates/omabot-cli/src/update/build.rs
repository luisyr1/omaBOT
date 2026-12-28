//! Preparación previa a la espera. El destino vive y se limpia con el árbol
//! exclusivo que devuelve Revision::download.

#[cfg(target_os = "linux")]
use rustix::fs::{MemfdFlags, SealFlags};
use rustix::fs::{Mode, OFlags};
use std::env;
use std::ffi::OsStr;
use std::fs::{DirBuilder, File};
#[cfg(target_os = "linux")]
use std::io::Seek;
use std::io::{self, Error};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Devuelve el directorio que acepta el instalador solo si el candidato
/// coincide con la versión y el SHA completos de la revisión elegida.
pub fn prepare(tree: &Path, version: &str, sha: &str) -> io::Result<PathBuf> {
    let path = env::var_os("PATH").ok_or_else(|| Error::other("Falta PATH"))?;
    let home = env::var_os("HOME").ok_or_else(|| Error::other("Falta HOME"))?;
    prepare_in(tree, version, sha, &path, &home)
}

pub(crate) fn prepare_in(
    tree: &Path,
    version: &str,
    sha: &str,
    path: &OsStr,
    home: &OsStr,
) -> io::Result<PathBuf> {
    Ok(prepare_candidate_in(tree, version, sha, path, home)?.release())
}

/// Solo la preparación puede construir este vínculo entre revisión y binarios.
pub struct Candidate {
    tree: PathBuf,
    sha: String,
    digests: Vec<(&'static str, Vec<u8>)>,
}

impl Candidate {
    pub fn tree(&self) -> &Path {
        &self.tree
    }

    pub fn release(&self) -> PathBuf {
        self.tree.join(".omabot-target/release")
    }

    pub fn sha(&self) -> &str {
        &self.sha
    }

    /// La identidad ya se consultó en copias selladas. Cotejar los mismos
    /// bytes evita volver a ejecutar rutas que pueden cambiar entre consultas.
    pub fn verify(&self, dir: &Path) -> io::Result<()> {
        for (name, expected) in &self.digests {
            let path = dir.join(name);
            let file = open_binary(&path)?;
            if rustix::fs::access(&path, rustix::fs::Access::EXEC_OK).is_err()
                || &sha256(&file)? != expected
            {
                return Err(Error::other(format!("Ha cambiado el ejecutable {name}")));
            }
        }
        Ok(())
    }
}

pub fn prepare_candidate_in(
    tree: &Path,
    version: &str,
    sha: &str,
    path: &OsStr,
    home: &OsStr,
) -> io::Result<Candidate> {
    let target = tree.join(".omabot-target");
    DirBuilder::new().mode(0o700).create(&target)?;
    // Mantener abierto el directorio impide que se reutilice su inodo si
    // una etapa lo elimina y crea otro en la misma ruta.
    let reserved = File::from(rustix::fs::open(
        &target,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let command = |program: &str| {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("PATH", path)
            .env("HOME", home)
            .current_dir(tree)
            .stdin(Stdio::null())
            .stdout(Stdio::from(io::stderr()));
        lower_priority(&mut cmd);
        cmd
    };

    // Mismo contrato que build_release en scripts/install.sh. `build` genera también la web.
    for args in [&["ci", "--no-audit", "--no-fund"][..], &["run", "build"]] {
        let status = command("npm")
            .current_dir(tree.join("apps/desktop"))
            .args(args)
            .status()?;
        if !status.success() {
            return Err(Error::other(format!("Falló npm {}", args[0])));
        }
    }
    validate_target(&target, &reserved)?;
    if target.read_dir()?.next().is_some() {
        return Err(Error::other("El destino de compilación ya no está vacío"));
    }
    // En Linux, Cargo y sus hijos pueden usar el descriptor de este proceso
    // aunque se renombre el destino. No volver a resolver la ruta de entrada.
    let cargo_target = descriptor_path(&reserved);
    let status = command("cargo")
        .env("CARGO_BUILD_BUILD_DIR", &cargo_target)
        .env("RUSTUP_AUTO_INSTALL", "0")
        // Sin la web dentro, la CLI nueva la buscaría en una carpeta ajena a la actualización.
        .env("OMABOT_REQUIRE_WEB", "1")
        .env("CARGO_BUILD_JOBS", build_jobs().to_string())
        .args(["build", "--release", "--locked", "--target-dir"])
        .arg(&cargo_target)
        .args([
            "-p",
            "omabotd",
            "-p",
            "omabot-cli",
            "-p",
            "omabot-desktop",
            "--features",
            "omabot-desktop/custom-protocol",
        ])
        .status()?;
    if !status.success() {
        return Err(Error::other("Falló la compilación con Cargo"));
    }

    let release = target.join("release");
    validate_release(&target, &reserved, &release)?;
    let mut candidates = Vec::new();
    let mut probes = Vec::new();
    // Fijar ambas versiones antes de ejecutar la primera consulta. La huella
    // final debe corresponder a los mismos bytes que ejecutó timeout.
    for name in EXECUTABLES {
        let mut file = open_binary(&release.join(name))?;
        let expected = match name {
            "omabot" => Some(format!("omabot {version} ({sha})")),
            "omabotd" => Some(format!("omabotd {version}")),
            _ => None,
        };
        let digest = if let Some(expected) = expected {
            let snapshot = sealed_copy(&mut file)?;
            let digest = sha256(&snapshot)?;
            probes.push((name, snapshot, expected));
            digest
        } else {
            sha256(&file)?
        };
        candidates.push((name, file, digest));
    }
    for (name, snapshot, expected) in probes {
        validate_release(&target, &reserved, &release)?;
        let output = command("timeout")
            .args(["--kill-after=1s", "5s"])
            .arg(descriptor_path(&snapshot))
            .arg("--version")
            .stdout(Stdio::piped())
            .output()?;
        if !output.status.success() || output.stdout.trim_ascii_end() != expected.as_bytes() {
            return Err(Error::other(format!("Identidad incorrecta de {name}")));
        }
    }
    validate_release(&target, &reserved, &release)?;
    let mut digests = Vec::new();
    for (name, original, digest) in candidates {
        let current = open_binary(&release.join(name))?;
        let before = original.metadata()?;
        let after = current.metadata()?;
        if before.dev() != after.dev() || before.ino() != after.ino() || sha256(&current)? != digest
        {
            return Err(Error::other(format!("Ha cambiado el ejecutable {name}")));
        }
        digests.push((name, digest));
    }
    Ok(Candidate {
        tree: tree.to_owned(),
        sha: sha.to_owned(),
        digests,
    })
}

/// La persona sigue usando el equipo mientras se compila: lo suyo va siempre primero.
fn lower_priority(cmd: &mut Command) {
    // SAFETY: tras el `fork` solo se llama a `setpriority`, que no reserva memoria ni usa cerrojos.
    unsafe {
        cmd.pre_exec(|| {
            // Si no se puede bajar, se compila igual: no es motivo para dejar de actualizar.
            libc::setpriority(libc::PRIO_PROCESS as _, 0, 19);
            Ok(())
        });
    }
}

/// Un cuarto de los núcleos: cada compilador ocupa memoria, y la prioridad no la libera.
fn build_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).max(1))
}

pub(crate) const EXECUTABLES: [&str; 3] = ["omabot", "omabotd", "omabot-desktop"];

fn descriptor_path(file: &File) -> String {
    format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd())
}

#[cfg(target_os = "linux")]
fn sealed_copy(source: &mut File) -> io::Result<File> {
    let mut snapshot = File::from(rustix::fs::memfd_create(
        "omabot-version",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?);
    io::copy(source, &mut snapshot)?;
    rustix::fs::fcntl_add_seals(
        &snapshot,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )?;
    snapshot.rewind()?;
    Ok(snapshot)
}

/// Sin `memfd` sellado no se puede ejecutar el mismo binario que se verificó: copiarlo a
/// un fichero normal dejaría un hueco entre la huella y la ejecución. Se rechaza (#636).
#[cfg(not(target_os = "linux"))]
fn sealed_copy(_source: &mut File) -> io::Result<File> {
    Err(Error::new(
        io::ErrorKind::Unsupported,
        "Actualizar desde el código necesita Linux: este sistema no tiene memfd sellado",
    ))
}

fn open_binary(path: &Path) -> io::Result<File> {
    let file = File::from(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Err(Error::other("El candidato no es un archivo regular"));
    }
    Ok(file)
}

// Como en el instalador, leer por stdin para que la huella no incluya la ruta.
fn sha256(file: &File) -> io::Result<Vec<u8>> {
    let output = Command::new("/usr/bin/sha256sum")
        .env_clear()
        .stdin(file.try_clone()?)
        .output()?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(Error::other("No se pudo calcular la huella del candidato"));
    }
    Ok(output.stdout)
}

fn validate_target(target: &Path, reserved: &File) -> io::Result<()> {
    let original = reserved.metadata()?;
    let current = target.symlink_metadata()?;
    if !current.is_dir()
        || current.dev() != original.dev()
        || current.ino() != original.ino()
        || current.mode() & 0o7777 != 0o700
    {
        return Err(Error::other("El destino de compilación ha cambiado"));
    }
    Ok(())
}

fn validate_release(target: &Path, reserved: &File, release: &Path) -> io::Result<()> {
    validate_target(target, reserved)?;
    if !release.symlink_metadata()?.is_dir() {
        return Err(Error::other("Directorio de compilación inválido"));
    }
    for name in EXECUTABLES {
        let file = release.join(name);
        if !file.symlink_metadata().is_ok_and(|m| m.is_file())
            || rustix::fs::access(&file, rustix::fs::Access::EXEC_OK).is_err()
        {
            return Err(Error::other(format!("Falta el ejecutable {name}")));
        }
    }
    Ok(())
}
