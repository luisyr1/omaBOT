//! Contención de ejecuciones del daemon: scope de usuario en Linux, o grupo de procesos.

#[cfg(target_os = "linux")]
mod landlock;
#[cfg(target_os = "linux")]
mod launch_temp;
#[cfg(target_os = "linux")]
mod scope;

use std::time::Duration;

use tokio::process::{Child, Command};

#[cfg(target_os = "linux")]
pub use landlock::launch_landlock;
#[cfg(target_os = "linux")]
pub use launch_temp::LaunchTemp;

/// Rutas acreditadas por el daemon para un único arranque de motor.
#[derive(Clone, Debug)]
pub struct EngineLandlock {
    pub launcher: std::path::PathBuf,
    pub tools_socket: LandlockPath,
    pub writable_dirs: Vec<LandlockPath>,
    #[cfg(target_os = "linux")]
    pub launch_temp: Option<std::sync::Arc<LaunchTemp>>,
}

/// Identidad acreditada, no una ruta que se pueda volver a acreditar al lanzar.
#[derive(Clone, Debug)]
pub struct LandlockPath {
    path: std::path::PathBuf,
    #[cfg(target_os = "linux")]
    id: String,
    #[cfg(target_os = "linux")]
    _directory: Option<std::sync::Arc<std::fs::File>>,
}

impl LandlockPath {
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    #[cfg(target_os = "linux")]
    pub fn published_socket(path: std::path::PathBuf, dev: u64, ino: u64) -> Self {
        Self {
            path,
            id: format!("{dev}:{ino}"),
            _directory: None,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn open_directory(path: &std::path::Path) -> std::io::Result<Self> {
        let (directory, id) = landlock::pin_directory(path)?;
        Ok(Self {
            path: path.to_owned(),
            id,
            _directory: Some(std::sync::Arc::new(directory)),
        })
    }

    #[cfg(target_os = "linux")]
    fn from_directory(path: std::path::PathBuf, directory: std::fs::File) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = directory.metadata()?;
        Ok(Self {
            path,
            id: format!("{}:{}", meta.dev(), meta.ino()),
            _directory: Some(std::sync::Arc::new(directory)),
        })
    }

    #[cfg(target_os = "linux")]
    fn directory(&self) -> std::io::Result<&std::fs::File> {
        self._directory
            .as_deref()
            .ok_or_else(|| std::io::Error::other("falta un descriptor de directorio acreditado"))
    }

    /// Recorre una ruta administrada sin seguir enlaces, conservando el descriptor final.
    #[cfg(target_os = "linux")]
    pub fn managed_directory(
        data: &std::path::Path,
        path: &std::path::Path,
        create: bool,
    ) -> std::io::Result<Self> {
        let (directory, id) = landlock::pin_managed_directory(data, path, create)?;
        Ok(Self {
            path: path.to_owned(),
            id,
            _directory: Some(std::sync::Arc::new(directory)),
        })
    }

    #[cfg(target_os = "linux")]
    pub fn verify(&self) -> std::io::Result<()> {
        landlock::verify_identity(&self.path, &self.id)
    }
}

#[cfg(target_os = "linux")]
impl EngineLandlock {
    fn wrap(
        &self,
        command: Command,
        clear_env: bool,
        confirmation_fd: Option<i32>,
    ) -> std::io::Result<Command> {
        let original = command.as_std();
        let mut wrapped = Command::new(&self.launcher);
        self.tools_socket.verify().map_err(|error| {
            std::io::Error::other(format!(
                "Landlock no pudo comprobar el socket de herramientas: {error}"
            ))
        })?;
        wrapped
            .arg("engine-landlock")
            .arg(self.tools_socket.path())
            .arg(&self.tools_socket.id);
        if let Some(fd) = confirmation_fd {
            wrapped.arg("--confirm-fd").arg(fd.to_string());
        }
        if let Some(temp) = &self.launch_temp {
            let root = temp.root();
            root.verify()?;
            wrapped.arg("--temp").arg(root.path()).arg(&root.id);
        }
        for root in &self.writable_dirs {
            root.verify().map_err(|error| {
                std::io::Error::other(format!(
                    "Landlock no pudo comprobar una raíz de escritura: {error}"
                ))
            })?;
            wrapped.arg(root.path()).arg(&root.id);
        }
        wrapped
            .arg("--")
            .arg(original.get_program())
            .args(original.get_args());
        if clear_env {
            wrapped.env_clear();
        }
        for (key, value) in original.get_envs() {
            if let Some(value) = value {
                wrapped.env(key, value);
            } else {
                wrapped.env_remove(key);
            }
        }
        if let Some(temp) = &self.launch_temp {
            wrapped.env("TMPDIR", temp.root().path());
        }
        if let Some(dir) = original.get_current_dir() {
            wrapped.current_dir(dir);
        }
        Ok(wrapped)
    }
}

/// Gracia entre SIGTERM y SIGKILL al cancelar un turno.
pub const KILL_GRACE: Duration = Duration::from_secs(2);

/// Prepara `command` para lanzarse en su propio grupo de procesos.
pub fn isolate(command: &mut Command) {
    // Si todo lo demás falla, al menos el hijo directo muere con su `Child`.
    command.kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
}

/// Preparación de una ejecución. Configurar stdin/stdout/stderr después de prepararla.
#[derive(Default)]
pub struct Execution(
    #[cfg(target_os = "linux")] Option<scope::Scope>,
    #[cfg(target_os = "linux")] Vec<LandlockPath>,
    #[cfg(target_os = "linux")] Option<std::sync::Arc<LaunchTemp>>,
);

impl Execution {
    /// Coloca el lanzador dentro de la contención habitual del motor. El llamante
    /// configura las tuberías en la orden devuelta, igual que con `prepare`.
    pub async fn prepare_engine(
        command: Command,
        turn: &crate::Turn,
        clear_env: bool,
    ) -> std::io::Result<(Command, Self)> {
        #[cfg(target_os = "linux")]
        let confirmation = turn
            .landlock
            .as_ref()
            .and_then(|policy| policy.launch_temp.as_ref())
            .and_then(|temp| temp.recovery_confirmation());
        let command = if let Some(policy) = &turn.landlock {
            #[cfg(not(target_os = "linux"))]
            {
                let _ = policy;
                return Err(std::io::Error::other("Landlock requiere Linux"));
            }
            #[cfg(target_os = "linux")]
            {
                policy.wrap(
                    command,
                    clear_env,
                    confirmation.as_ref().map(|ack| ack.fd()),
                )?
            }
        } else {
            command
        };
        let (command, execution) = Self::prepare_with_priority(
            command,
            turn.execution_id.as_deref(),
            clear_env,
            turn.cpu_interactive,
        )
        .await;
        #[cfg(target_os = "linux")]
        let command = match confirmation {
            Some(ack) => ack.watch(command),
            None => command,
        };
        #[cfg(target_os = "linux")]
        let execution = Self(
            execution.0,
            turn.landlock
                .as_ref()
                .map_or_else(Vec::new, |policy| policy.writable_dirs.clone()),
            turn.landlock
                .as_ref()
                .and_then(|policy| policy.launch_temp.clone()),
        );
        Ok((command, execution))
    }

    /// Opción explícita de lanzamiento directo con Landlock. Las raíces son
    /// directorios existentes, también permitidos para sockets Unix por ruta.
    /// Sin ABI 3 se avisa y se arranca sin Landlock. Desde ABI 9 se deniegan
    /// conexiones a sockets externos al dominio que estén fuera de esas raíces.
    /// No usa un scope de systemd: ese lanzador necesita su propio socket Unix.
    pub fn prepare_with_landlock(
        mut command: Command,
        writable_dirs: &[&std::path::Path],
    ) -> std::io::Result<(Command, Self)> {
        #[cfg(target_os = "linux")]
        landlock::configure(&mut command, writable_dirs)?;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (&mut command, writable_dirs);
            tracing::warn!(
                "Landlock no está disponible en esta plataforma: el motor arranca sin esa protección"
            );
        }
        Ok((command, Self::default()))
    }

    /// Conserva los argumentos, el directorio y las modificaciones de entorno de la orden.
    /// Si la orden usa env_clear, indicarlo aquí para conservar esa política en el scope.
    pub async fn prepare(
        command: Command,
        label: Option<&str>,
        clear_env: bool,
    ) -> (Command, Self) {
        Self::prepare_with_priority(command, label, clear_env, false).await
    }

    pub async fn prepare_with_priority(
        command: Command,
        label: Option<&str>,
        clear_env: bool,
        interactive: bool,
    ) -> (Command, Self) {
        #[cfg(target_os = "linux")]
        if let Some(label) = label {
            if let Ok(systemd) = scope::Systemd::available().await {
                match systemd.reserve().await {
                    Ok(lock) => {
                        let (command, mut scope) =
                            systemd.wrap(&command, label, clear_env, interactive);
                        scope.hold_reservation(lock);
                        return (command, Self(Some(scope), Vec::new(), None));
                    }
                    Err(reason) => {
                        static NOTICE: std::sync::Once = std::sync::Once::new();
                        NOTICE.call_once(|| tracing::warn!(reason, "no se pudo reservar el slice de los bots: se conserva la prioridad reducida"));
                    }
                }
            }
            return Self::fallback_linux(command);
        }
        #[cfg(not(target_os = "linux"))]
        if label.is_some() {
            static NOTICE: std::sync::Once = std::sync::Once::new();
            NOTICE.call_once(|| tracing::warn!(
                "sin scopes de systemd en esta plataforma: se conserva el control de procesos habitual, sin límites de cgroup"
            ));
        }
        let _ = (clear_env, interactive);
        (command, Self::default())
    }

    #[cfg(target_os = "linux")]
    fn fallback_linux(mut command: Command) -> (Command, Self) {
        // Equivalente a nice -n 10 / ionice -c 3, sin depender de esos binarios ni
        // rechazar el arranque en entornos que no permiten ajustar prioridades.
        // SAFETY: el callback solo ejecuta las llamadas del núcleo y no usa cerrojos.
        unsafe {
            command.pre_exec(|| {
                libc::nice(10);
                const IOPRIO_CLASS_IDLE: libc::c_int = 3 << 13;
                const IOPRIO_WHO_PROCESS: libc::c_int = 1;
                libc::syscall(
                    libc::SYS_ioprio_set,
                    IOPRIO_WHO_PROCESS,
                    0,
                    IOPRIO_CLASS_IDLE,
                );
                Ok(())
            });
        }
        (command, Self::default())
    }

    /// Para las pocas operaciones pesadas de Git que ya se esperan en un
    /// trabajador síncrono. No se toca el grupo del llamante ni su entorno.
    pub fn output_blocking(
        command: std::process::Command,
        label: &str,
    ) -> std::io::Result<std::process::Output> {
        let seconds = std::env::var("OMABOT_HEAVY_GIT_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| (1..=86_400).contains(v))
            .unwrap_or(3600);
        Self::output_blocking_within(command, label, Duration::from_secs(seconds))
    }

    /// Como [`Execution::output_blocking`], con su propio plazo: al vencer se mata el proceso con
    /// todo su grupo. Fuera de Linux no hay plazo.
    pub fn output_blocking_within(
        command: std::process::Command,
        label: &str,
        limit: Duration,
    ) -> std::io::Result<std::process::Output> {
        #[cfg(target_os = "linux")]
        {
            let label = label.to_owned();
            std::thread::Builder::new()
                .name("omabot-execution".into())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    runtime.block_on(async move {
                        let (command, execution) =
                            Self::prepare(Command::from(command), Some(&label), false).await;
                        execution
                            .output_limited(command, limit, Duration::from_secs(5))
                            .await
                    })
                })?
                .join()
                .map_err(|_| std::io::Error::other("falló el trabajador de la ejecución"))?
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (label, limit);
            let mut command = command;
            command.output()
        }
    }

    #[cfg(target_os = "linux")]
    async fn output_limited(
        self,
        mut command: Command,
        process_timeout: Duration,
        pipe_timeout: Duration,
    ) -> std::io::Result<std::process::Output> {
        use std::{
            io::{Error, ErrorKind},
            process::Stdio,
        };
        use tokio::{io::AsyncReadExt, sync::oneshot, time::timeout};
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, mut group) = self.spawn(command)?;
        let missing = || Error::other("faltan las tuberías de la ejecución");
        let mut stdout = child.stdout.take().ok_or_else(missing)?;
        let mut stderr = child.stderr.take().ok_or_else(missing)?;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let (done, lost) = oneshot::channel();
        let wait = async {
            let status = timeout(process_timeout, group.wait(&mut child))
                .await
                .map_err(|_| Error::new(ErrorKind::TimedOut, "venció el plazo de Git pesado"))?;
            let _ = done.send(());
            status
        };
        let drain = async {
            let pipes = async {
                tokio::try_join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))
            };
            tokio::pin!(pipes);
            tokio::select! {
                result = &mut pipes => result,
                _ = lost => timeout(pipe_timeout, &mut pipes).await
                    .map_err(|_| Error::new(ErrorKind::TimedOut, "las tuberías de Git siguen abiertas tras terminar el proceso"))?,
            }
        };
        match tokio::try_join!(wait, drain) {
            Ok((status, _)) => {
                group.disarm();
                Ok(std::process::Output {
                    status,
                    stdout: out,
                    stderr: err,
                })
            }
            Err(error) => {
                group.terminate(&mut child, KILL_GRACE).await;
                Err(error)
            }
        }
    }

    pub fn spawn(self, mut command: Command) -> std::io::Result<(Child, ProcessGroup)> {
        isolate(&mut command);
        #[cfg(target_os = "linux")]
        if let Some(temp) = &self.2 {
            temp.claim()?;
        }
        // Tokio también puede fallar después de crear el hijo.
        let child = command.spawn()?;
        let mut group = ProcessGroup::of(&child);
        #[cfg(target_os = "linux")]
        {
            group.scope = self.0;
            group._landlock_roots = self.1;
            group.launch_temp = self.2;
        }
        let _ = &mut group;
        Ok((child, group))
    }
}

/// Grupo de procesos de un turno. Su id es el PID del líder (la CLI del motor).
pub struct ProcessGroup {
    // Evita que el inodo acreditado se reutilice antes de que el lanzador instale las reglas.
    #[cfg(target_os = "linux")]
    _landlock_roots: Vec<LandlockPath>,
    #[cfg(target_os = "linux")]
    launch_temp: Option<std::sync::Arc<LaunchTemp>>,
    #[cfg(target_os = "linux")]
    scope: Option<scope::Scope>,
    #[cfg(unix)]
    pgid: Option<libc::pid_t>,
}

impl ProcessGroup {
    pub(crate) async fn observe_scope(&mut self, child: &Child) {
        #[cfg(not(target_os = "linux"))]
        let _ = child;
        #[cfg(target_os = "linux")]
        if self.launch_temp.is_some()
            && let (Some(scope), Some(pid)) = (&mut self.scope, child.id())
        {
            scope.observe(pid).await;
        }
    }

    /// Grupo del hijo recién lanzado con [`isolate`].
    pub fn of(child: &Child) -> Self {
        #[cfg(unix)]
        {
            Self {
                #[cfg(target_os = "linux")]
                _landlock_roots: Vec::new(),
                #[cfg(target_os = "linux")]
                launch_temp: None,
                #[cfg(target_os = "linux")]
                scope: None,
                pgid: child.id().and_then(|id| libc::pid_t::try_from(id).ok()),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = child;
            Self {}
        }
    }

    /// El turno ha terminado por su cuenta: no se mata a nadie.
    pub fn disarm(mut self) {
        #[cfg(unix)]
        {
            self.pgid = None;
        }
        #[cfg(not(unix))]
        {
            let _ = &mut self;
        }
    }

    /// Para sondas sin scope: observa la salida sin recoger al líder, de modo
    /// que el núcleo no pueda reutilizar el PGID antes de limpiar el grupo.
    #[cfg(unix)]
    pub(crate) async fn observe_exit(&self) -> std::io::Result<()> {
        let pid = self
            .pgid
            .ok_or_else(|| std::io::Error::other("falta el grupo de la sonda"))?;
        loop {
            // SAFETY: waitid recibe un siginfo_t escribible e inicializado. Con
            // WNOWAIT no consume el estado que recogerá Tokio.
            let exited = unsafe {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                if libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                ) == 0
                {
                    info.si_signo != 0
                } else {
                    let error = std::io::Error::last_os_error();
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(error);
                }
            };
            if exited {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Señala a todo el grupo antes de recoger al líder. No vuelve a usar su
    /// identidad después de wait, ni siquiera si quedan auxiliares zombis.
    #[cfg(unix)]
    pub(crate) async fn reap_probe(
        mut self,
        child: &mut Child,
    ) -> std::io::Result<std::process::ExitStatus> {
        if let Some(pgid) = self.pgid.take() {
            signal_group(pgid, libc::SIGKILL);
        }
        child.wait().await
    }

    /// Espera al líder y, si usó scope, lo vacía aunque un nieto conserve las tuberías.
    /// Se puede esperar a la vez que se drenan stdout/stderr.
    pub async fn wait(&mut self, child: &mut Child) -> std::io::Result<std::process::ExitStatus> {
        let status = child.wait().await;
        self.finish_scope(status.is_ok()).await;
        status
    }

    pub(crate) async fn finish_scope(&mut self, reaped: bool) {
        #[cfg(not(target_os = "linux"))]
        let _ = reaped;
        #[cfg(target_os = "linux")]
        if let Some(scope) = &self.scope {
            // Si el cgroup ya se vació, --collect puede haber retirado la unidad.
            let stopped = scope.stop().await;
            if !stopped {
                tracing::debug!(
                    "el scope del proceso terminado no se pudo parar o ya fue recogido"
                );
            }
            if reaped
                && let Some(temp) = &self.launch_temp
                && scope.drained().await
            {
                temp.finished();
            }
            self.scope = None;
            self.pgid = None;
        }
    }

    /// Cancela: SIGTERM a todo el grupo, espera hasta `grace` a que se vacíe y, si no, SIGKILL.
    /// Recoge al líder para que no quede zombi.
    pub async fn terminate(mut self, child: &mut Child, grace: Duration) {
        #[cfg(target_os = "linux")]
        if let Some(scope) = &self.scope {
            let reaped = if !scope.stop().await {
                // La cancelación puede ganar la carrera al registro del scope. Cerrar el
                // lanzador (que se sustituye por el motor con exec) impide que arranque tarde.
                if child.id().is_some()
                    && let Some(pgid) = self.pgid
                {
                    signal_group(pgid, libc::SIGKILL);
                }
                let reaped = child.kill().await.is_ok();
                let stopped = scope.stop().await;
                if !stopped {
                    tracing::debug!("el scope cancelado no se pudo parar o ya fue recogido");
                }
                reaped
            } else {
                child.wait().await.is_ok()
            };
            if reaped
                && let Some(temp) = &self.launch_temp
                && scope.drained().await
            {
                temp.finished();
            }
            self.scope = None;
            self.pgid = None;
            return;
        }
        #[cfg(unix)]
        if let Some(pgid) = self.pgid.take() {
            use std::time::Instant;
            use tokio::time::sleep;

            signal_group(pgid, libc::SIGTERM);
            let deadline = Instant::now() + grace;
            loop {
                // Recoger al líder si ya ha muerto: un zombi sigue contando como miembro.
                let _ = child.try_wait();
                if !group_alive(pgid) {
                    return;
                }
                if Instant::now() >= deadline {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
            tracing::debug!(pgid, "el grupo sigue vivo tras SIGTERM: SIGKILL");
            signal_group(pgid, libc::SIGKILL);
            let _ = child.wait().await;
            // SIGKILL es inmediato, pero el núcleo tarda un instante en retirar a los demás.
            for _ in 0..50 {
                if !group_alive(pgid) {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            return;
        }
        let _ = (&mut self, grace);
        let _ = child.kill().await;
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid.take() {
            signal_group(pgid, libc::SIGKILL);
        }
        #[cfg(target_os = "linux")]
        if let Some(scope) = self.scope.take() {
            scope.stop_detached();
        }
    }
}

#[cfg(unix)]
fn signal_group(pgid: libc::pid_t, signal: libc::c_int) {
    // SAFETY: `kill` no toca memoria; un grupo inexistente solo devuelve ESRCH.
    unsafe {
        libc::kill(-pgid, signal);
    }
}

/// Señal para [`signal_process`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

/// Manda una señal a **un** proceso (no a su grupo). `Err` con el motivo si no existe o no
/// se puede (permisos). Quien llama comprueba antes que el proceso es suyo: este módulo no
/// lo sabe.
pub fn signal_process(pid: u32, signal: Signal) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let pid = libc::pid_t::try_from(pid)
            .ok()
            .filter(|p| *p > 1)
            .ok_or_else(|| std::io::Error::other("PID no válido"))?;
        let sig = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: `kill` no toca memoria; un PID positivo nunca señala a un grupo.
        if unsafe { libc::kill(pid, sig) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, signal);
        Err(std::io::Error::other("no disponible en este sistema"))
    }
}

/// ¿Queda algún proceso (vivo o zombi) en el grupo?
#[cfg(unix)]
fn group_alive(pgid: libc::pid_t) -> bool {
    // SAFETY: la señal 0 solo comprueba la existencia y los permisos.
    let r = unsafe { libc::kill(-pgid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use std::path::Path;
    use std::process::Stdio;
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::time::{sleep, timeout};

    use super::*;

    /// ¿Sigue vivo el proceso `pid`? Un zombi cuenta como muerto.
    #[cfg(not(target_os = "linux"))]
    pub(crate) fn alive(pid: u32) -> bool {
        // Sin /proc: `ps` da el estado; «Z» es un zombi y sin salida ya no existe.
        std::process::Command::new("ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|state| state.trim().chars().next())
            .is_some_and(|state| state != 'Z')
    }

    /// ¿Sigue vivo el proceso `pid`? Un zombi cuenta como muerto.
    #[cfg(target_os = "linux")]
    pub(crate) fn alive(pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            // El estado va tras el nombre entre paréntesis: «pid (comm) S …».
            Ok(stat) => stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.trim_start().chars().next())
                .is_some_and(|state| state != 'Z' && state != 'X'),
            Err(_) => false,
        }
    }

    pub(crate) async fn wait_dead(pids: &[u32]) {
        timeout(Duration::from_secs(5), async {
            while pids.iter().any(|p| alive(*p)) {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("quedan procesos vivos: {pids:?}"));
    }

    /// Lanza `sh -c script` aislado y lee de stdout los PID que imprime (uno por línea).
    async fn spawn(script: &str, pids: usize) -> (Child, Vec<u32>) {
        let mut command = Command::new("sh");
        command.args(["-c", script]).stdout(Stdio::piped());
        isolate(&mut command);
        let mut child = command.spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut out = Vec::new();
        while out.len() < pids {
            let line = timeout(Duration::from_secs(5), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .expect("el script no imprimió sus PID");
            out.push(line.trim().parse().unwrap());
        }
        (child, out)
    }

    #[tokio::test]
    async fn terminate_kills_the_whole_group() {
        // El líder lanza un nieto que duerme y luego duerme él también.
        let (mut child, pids) = spawn("sleep 300 & echo $!; echo $$; wait", 2).await;
        assert!(pids.iter().all(|p| alive(*p)));
        ProcessGroup::of(&child)
            .terminate(&mut child, Duration::from_secs(2))
            .await;
        wait_dead(&pids).await;
    }

    #[tokio::test]
    async fn sigkill_after_grace_when_sigterm_is_ignored() {
        let (mut child, pids) = spawn(
            "trap '' TERM; (trap '' TERM; while :; do sleep 0.05; done) & echo $!; echo $$; \
             while :; do sleep 0.05; done",
            2,
        )
        .await;
        let started = std::time::Instant::now();
        ProcessGroup::of(&child)
            .terminate(&mut child, Duration::from_millis(300))
            .await;
        assert!(started.elapsed() >= Duration::from_millis(300));
        wait_dead(&pids).await;
    }

    #[tokio::test]
    async fn drop_kills_the_group() {
        let (child, pids) = spawn("sleep 300 & echo $!; echo $$; wait", 2).await;
        drop(ProcessGroup::of(&child));
        drop(child);
        wait_dead(&pids).await;
    }

    /// Escribe un script ejecutable en `path` desde un `sh` aparte. Si lo escribiera este
    /// proceso, otro test que hiciera `fork` a la vez heredaría el descriptor de escritura y el
    /// `exec` del script fallaría con ETXTBSY («Text file busy»).
    pub(crate) fn write_script(path: &Path, body: &str) {
        use std::io::Write;
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(body.as_bytes()).unwrap();
        drop(stdin);
        assert!(
            child.wait().unwrap().success(),
            "no se pudo escribir el script"
        );
    }

    /// Directorio temporal con un `claude` falso que anuncia la sesión, deja un nieto
    /// durmiendo, apunta los PID y se queda esperando.
    fn fake_claude() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("claude");
        write_script(
            &script,
            &format!(
                "#!/bin/sh\nhead -n 1 >/dev/null\n\
                 echo '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}}'\n\
                 sleep 300 &\nhijo=$!\ntrap 'wait \"$hijo\"; exit 0' TERM\necho \"$hijo\" > {d}/nieto.tmp && mv {d}/nieto.tmp {d}/nieto\n\
                 echo $$ > {d}/cli.tmp && mv {d}/cli.tmp {d}/cli\nwait \"$hijo\"\n",
                d = dir.path().display()
            ),
        );
        dir
    }

    /// Arranca un turno reintentando si el script recién escrito da ETXTBSY: pasa cuando
    /// otro test hace `fork` justo mientras se escribía y el hijo aún hereda el descriptor.
    pub(crate) async fn start_retrying(
        engine: &dyn crate::Engine,
        turn: crate::Turn,
    ) -> crate::EngineStream {
        for _ in 0..50 {
            match engine.start(turn.clone()).await {
                Err(crate::EngineError::Spawn(e))
                    if e.kind() == std::io::ErrorKind::ExecutableFileBusy =>
                {
                    sleep(Duration::from_millis(20)).await
                }
                other => return other.unwrap(),
            }
        }
        panic!("el script sigue ocupado (ETXTBSY)");
    }

    async fn read_pids(dir: &Path) -> Vec<u32> {
        timeout(Duration::from_secs(5), async {
            loop {
                let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok();
                if let (Some(a), Some(b)) = (read("cli"), read("nieto")) {
                    return vec![a.trim().parse().unwrap(), b.trim().parse().unwrap()];
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("el script no apuntó sus PID")
    }

    #[tokio::test]
    async fn cancelling_claude_turn_leaves_no_orphans() {
        use crate::{ClaudeCodeConfig, ClaudeCodeEngine, EngineEvent, Turn};
        let dir = fake_claude();
        let engine = ClaudeCodeEngine::new(ClaudeCodeConfig {
            program: dir.path().join("claude"),
            ..Default::default()
        });
        let turn = Turn {
            prompt: "hola".into(),
            ..Default::default()
        };
        let mut stream = start_retrying(&engine, turn).await;
        assert!(matches!(
            stream.next().await,
            Some(EngineEvent::SessionStarted { .. })
        ));
        let pids = read_pids(dir.path()).await;
        assert!(pids.iter().all(|p| alive(*p)));
        // `cancel` vuelve con el grupo ya muerto (sleep muere con SIGTERM, sin esperar la gracia).
        timeout(Duration::from_secs(1), stream.cancel())
            .await
            .expect("cancelar tardó demasiado");
        for p in &pids {
            assert!(!alive(*p), "{p} sigue vivo");
        }
    }

    #[tokio::test]
    async fn cancelling_json_cli_turn_leaves_no_orphans() {
        let mut command = Command::new("sh");
        // El padre recolecta a su hijo con TERM aunque el runner no tenga init.
        command.args([
            "-c",
            r#"sleep 300 & hijo=$!; trap 'wait "$hijo"; exit 0' TERM; echo "$hijo"; echo $$; wait "$hijo""#,
        ]);
        let mut stream =
            crate::cli::run_json_cli(command, Execution::default(), None, "test", None, |pid| {
                vec![crate::EngineEvent::Delta(pid.to_owned())]
            })
            .unwrap();
        let mut pids = Vec::new();
        while pids.len() < 2 {
            let Some(crate::EngineEvent::Delta(pid)) = stream.next().await else {
                panic!("faltan PID");
            };
            pids.push(pid.trim().parse::<u32>().unwrap());
        }
        assert!(pids.iter().all(|p| alive(*p)));
        timeout(Duration::from_secs(1), stream.cancel())
            .await
            .expect("cancelar tardó demasiado");
        for p in &pids {
            assert!(!alive(*p), "{p} sigue vivo");
        }
    }
}
