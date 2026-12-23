//! Consulta el canal sin extraer archivos. La descarga posterior usa el mismo
//! origen y el identificador completo, aunque la rama ya apunte a otro commit.

use omabot_config::UpdateSettings;
use std::env;
use std::fs::{self, DirBuilder};
use std::io::{self, Error, ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const QUERY_TIMEOUT: Duration = Duration::from_secs(30);
/// Con llavero, la descarga puede quedarse esperando a que alguien lo desbloquee.
const KEYRING_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

// Solo el proceso aislado de la prueba de extremo a extremo sustituye Git.
#[cfg(test)]
pub static TEST_GIT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[derive(Debug)]
pub struct Revision {
    origin: UpdateSettings,
    sha: String,
    version: String,
    cache: PathBuf,
}

impl Revision {
    pub fn origin(&self) -> &UpdateSettings {
        &self.origin
    }

    pub fn sha(&self) -> &str {
        &self.sha
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// Devuelve un árbol nuevo con HEAD separado. El llamante se encarga
    /// de eliminarlo cuando termine de usarlo.
    pub fn download(&self) -> io::Result<PathBuf> {
        let mut tree = Scratch::new(&self.cache)?;
        tree.deadline = self
            .origin
            .keyring
            .then(|| Instant::now() + KEYRING_DOWNLOAD_TIMEOUT);
        if tree.fetch(&self.origin, &self.sha)? != self.sha {
            return Err(Error::other("La descarga no coincide con la revisión"));
        }
        tree.git(&["checkout", "--detach", &self.sha])?;
        Ok(tree.keep())
    }
}

/// Recibe la configuración validada por omabot-config. Las órdenes Git de
/// consulta comparten 30 segundos. La descarga posterior es independiente.
pub fn query(origin: &UpdateSettings) -> io::Result<Revision> {
    let cache = env::var_os("XDG_CACHE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|s| !s.is_empty())
                .map(|home| PathBuf::from(home).join(".cache"))
        })
        .ok_or_else(|| Error::other("Falta la ruta de caché"))?;
    query_in(origin, &cache)
}

pub(crate) fn query_in(origin: &UpdateSettings, cache: &Path) -> io::Result<Revision> {
    query_with(origin, cache, Path::new("git"), QUERY_TIMEOUT)
}

pub(super) fn query_with(
    origin: &UpdateSettings,
    cache: &Path,
    git: &Path,
    timeout: Duration,
) -> io::Result<Revision> {
    let deadline = Instant::now() + timeout;
    let mut tree = Scratch::new(cache)?;
    tree.git_path = git.to_owned();
    tree.deadline = Some(deadline);
    let branch = format!("refs/heads/{}", origin.branch);
    tree.git(&["check-ref-format", &branch])?;
    let sha = tree.fetch(origin, &branch)?;
    // Leer el manifiesto como datos. Ni Cargo ni scripts del repositorio.
    let bytes = tree.git(&["cat-file", "blob", &format!("{sha}:Cargo.toml")])?;
    let manifest: toml::Value =
        toml::from_slice(&bytes).map_err(|_| Error::other("Cargo.toml de origen inválido"))?;
    let version = manifest
        .get("workspace")
        .and_then(|v| v.get("package"))
        .and_then(|v| v.get("version"))
        .and_then(|v| v.as_str())
        .filter(|v| semver::Version::parse(v).is_ok())
        .ok_or_else(|| Error::other("Versión de origen inválida"))?;
    Ok(Revision {
        origin: origin.clone(),
        sha,
        version: version.into(),
        cache: cache.into(),
    })
}

/// Ayudante de Git para Secret Service, donde lo dejan las distribuciones.
const KEYRING_HELPERS: [&str; 2] = [
    "/usr/lib/git-core/git-credential-libsecret",
    "/usr/libexec/git-core/git-credential-libsecret",
];

/// Git también pide a su ayudante que guarde o borre: aquí solo puede leer. Sin redirecciones, el
/// acceso no sale del servidor configurado.
pub(crate) fn credential_args(helper: &Path) -> [String; 4] {
    [
        "-c".into(),
        "http.followRedirects=false".into(),
        "-c".into(),
        format!(
            "credential.helper=!f() {{ test \"$1\" = get && exec {} get; }}; f",
            helper.display()
        ),
    ]
}

struct Scratch {
    path: PathBuf,
    git_path: PathBuf,
    deadline: Option<Instant>,
}

impl Scratch {
    fn new(cache: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = cache.join("omabot/updates");
        if cache.parent().is_none()
            || !cache.is_absolute()
            || cache.components().any(|c| c == Component::ParentDir)
        {
            return Err(Error::other("Ruta de caché insegura"));
        }
        // SAFETY: geteuid no recibe argumentos ni requiere precondiciones.
        let uid = unsafe { libc::geteuid() };
        let system_uid = fs::metadata("/")?.uid();
        let mut dir = PathBuf::new();
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        for component in root.components() {
            dir.push(component);
            match builder.create(&dir) {
                Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
            let meta = dir.symlink_metadata()?;
            let git = dir.join(".git");
            if !meta.is_dir()
                || (meta.uid() != uid && (dir.starts_with(cache) || meta.uid() != system_uid))
                || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
                || git.is_file()
                || git.join("HEAD").try_exists()?
                || (dir.join("HEAD").try_exists()? && dir.join("objects").try_exists()?)
            {
                return Err(Error::other("Directorio de caché inseguro o dentro de Git"));
            }
        }
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("src-{}-{id}", std::process::id()));
            match builder.create(&path) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        git_path: "git".into(),
                        deadline: None,
                    });
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn git(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        self.git_with(args, None)
    }

    /// `helper` es el único acceso posible a una credencial, y solo lo recibe la descarga.
    fn git_with(&self, args: &[&str], helper: Option<&Path>) -> io::Result<Vec<u8>> {
        // Sin configuración heredada, credenciales, plantillas ni hooks.
        let git = &self.git_path;
        #[cfg(test)]
        let git = TEST_GIT.get().unwrap_or(git);
        let mut command = Command::new(git);
        command
            .current_dir(&self.path)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/dev/null")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env(
                "GIT_ALLOW_PROTOCOL",
                if cfg!(test) { "file" } else { "https" },
            )
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "fetch.fsckObjects=true",
            ]);
        if let Some(helper) = helper {
            command.args(credential_args(helper));
            for name in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"] {
                if let Some(value) = env::var_os(name) {
                    command.env(name, value);
                }
            }
        }
        command
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        let (status, stdout) = if let Some(deadline) = self.deadline {
            query_output(command, deadline)?
        } else {
            let output = command.output()?;
            (output.status, output.stdout)
        };
        if !status.success() {
            return Err(Error::other(format!("Falló git {}", args[0])));
        }
        Ok(stdout)
    }

    fn fetch(&self, origin: &UpdateSettings, reference: &str) -> io::Result<String> {
        self.git(&["init", "--template="])?;
        let helper = if origin.keyring {
            Some(
                KEYRING_HELPERS
                    .iter()
                    .map(Path::new)
                    .find(|path| path.is_file())
                    .ok_or_else(|| Error::other("Falta el ayudante de Git para el llavero"))?,
            )
        } else {
            None
        };
        self.git_with(
            &[
                "fetch",
                "--depth=1",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                &origin.url,
                reference,
            ],
            helper,
        )?;
        let sha = String::from_utf8(self.git(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?)
            .map_err(|_| Error::other("Revisión inválida"))?;
        let sha = sha.trim();
        // Solo archivos regulares. Nunca materializar enlaces ni submódulos.
        let entries = self.git(&["ls-tree", "-rz", sha])?;
        if entries.split(|&b| b == 0).any(|entry| {
            !entry.is_empty()
                && !entry.starts_with(b"100644 blob ")
                && !entry.starts_with(b"100755 blob ")
        }) {
            return Err(Error::other("El árbol contiene rutas inseguras"));
        }
        Ok(sha.into())
    }

    fn keep(mut self) -> PathBuf {
        std::mem::take(&mut self.path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

// Un único plazo para todas las órdenes de consulta. Leer sin bloquear evita
// esperar indefinidamente tanto por una salida grande como por un auxiliar
// de Git que conserve la tubería abierta después de salir el proceso padre.
fn query_output(
    mut command: Command,
    deadline: Instant,
) -> io::Result<(std::process::ExitStatus, Vec<u8>)> {
    let expired = || Error::new(ErrorKind::TimedOut, "Se agotó el plazo de consulta");
    if Instant::now() >= deadline {
        return Err(expired());
    }
    let mut child = command.process_group(0).stdout(Stdio::piped()).spawn()?;
    let result = (|| {
        let mut pipe = child
            .stdout
            .take()
            .ok_or_else(|| Error::other("Falta la salida de Git"))?;
        rustix::fs::fcntl_setfl(&pipe, rustix::fs::OFlags::NONBLOCK)?;
        let mut stdout = Vec::new();
        let mut buffer = [0; 16384];
        loop {
            if Instant::now() >= deadline {
                return Err(expired());
            }
            match pipe.read(&mut buffer) {
                Ok(0) => {
                    if let Some(status) = child.try_wait()? {
                        return Ok((status, stdout));
                    }
                }
                Ok(n) => {
                    stdout.extend_from_slice(&buffer[..n]);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    })();
    if result.is_err() {
        // SAFETY: el hijo creó su propio grupo y aún no se ha recogido.
        // Su PID no se puede reutilizar hasta wait.
        if unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) } != 0 {
            child.kill()?;
        }
        child.wait()?;
    }
    result
}
