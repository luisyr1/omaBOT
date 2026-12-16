//! Scopes transitorios del gestor de usuario, sin shell ni entorno del gestor.

use std::{
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::Duration,
    time::Instant,
};

use tokio::{
    process::Command,
    sync::{Mutex as AsyncMutex, OnceCell},
    time::timeout,
};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
const SYSTEMD_PROBE_TIMEOUT: Duration = Duration::from_secs(6);
const SYSTEMD_RETRY_DELAY: Duration = Duration::from_secs(30);
const BOT_SLICE: &str = "omabotbots.slice";
const DEFAULT_BOT_WEIGHT: u64 = 10;
const DEFAULT_BOT_CPU_PERCENT: u64 = 75;
const MIN_DEFAULT_BOT_QUOTA_USEC: u64 = 1_000_000;
const SLICE_DESCRIPTION: &str = "Procesos de trabajo de omaBOT";

#[derive(Debug, PartialEq, Eq)]
struct SlicePolicy {
    weight: u64,
    quota_usec: u64,
}

fn whole_machine_quota(percent: u64, threads: usize) -> u64 {
    percent
        .saturating_mul(threads as u64)
        .saturating_mul(10_000)
}

fn default_bot_quota(threads: usize) -> u64 {
    whole_machine_quota(DEFAULT_BOT_CPU_PERCENT, threads.max(1)).max(MIN_DEFAULT_BOT_QUOTA_USEC)
}

fn bot_quota(value: Option<&std::ffi::OsStr>, threads: usize) -> u64 {
    let Some(value) = value else {
        return default_bot_quota(threads);
    };
    if value.is_empty() || value == "off" {
        return u64::MAX;
    }
    if let Some(percent) = value.to_str().and_then(|value| parse_limit(value, 100)) {
        return whole_machine_quota(percent, threads.max(1));
    }
    tracing::warn!(
        variable = "OMABOT_BOTS_CPU_PERCENT",
        "límite de CPU de los bots no válido: se usa el valor por defecto"
    );
    default_bot_quota(threads)
}

impl SlicePolicy {
    fn from_env() -> Self {
        let weight = slice_limit("OMABOT_BOTS_CPU_WEIGHT", 10_000).unwrap_or(DEFAULT_BOT_WEIGHT);
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let quota_usec = bot_quota(
            std::env::var_os("OMABOT_BOTS_CPU_PERCENT").as_deref(),
            threads,
        );
        Self { weight, quota_usec }
    }

    fn properties(&self) -> [(&'static str, u64); 2] {
        [
            ("CPUWeight", self.weight),
            ("CPUQuotaPerSecUSec", self.quota_usec),
        ]
    }
}

fn slice_limit(name: &str, max: u64) -> Option<u64> {
    let value = std::env::var_os(name)?;
    if value.is_empty() || value == "off" {
        return None;
    }
    let parsed = value.to_str().and_then(|v| parse_limit(v, max));
    if parsed.is_none() {
        tracing::warn!(
            variable = name,
            "límite de CPU de los bots no válido: se ignora"
        );
    }
    parsed
}

#[derive(Default)]
struct Limits {
    cpu_weight: Option<u64>,
    memory_max: Option<u64>,
    tasks_max: Option<u64>,
}

impl Limits {
    fn from_env() -> Self {
        fn read(name: &str, max: u64) -> Option<u64> {
            let value = std::env::var_os(name)?;
            if value.is_empty() || value == "off" {
                return None;
            }
            let limit = value.to_str().and_then(|v| parse_limit(v, max));
            if limit.is_none() {
                tracing::warn!(variable = name, "límite de turno no válido: se ignora");
            }
            limit
        }

        Self {
            cpu_weight: read("OMABOT_TURN_CPU_WEIGHT", 10_000),
            memory_max: read("OMABOT_TURN_MEMORY_MAX", u64::MAX - 1),
            tasks_max: read("OMABOT_TURN_TASKS_MAX", u64::MAX - 1),
        }
    }

    fn properties(&self) -> impl Iterator<Item = String> {
        [
            ("CPUWeight", self.cpu_weight),
            ("MemoryMax", self.memory_max),
            ("TasksMax", self.tasks_max),
        ]
        .into_iter()
        .filter_map(|(name, value)| value.map(|v| format!("{name}={v}")))
    }
}

fn parse_limit(value: &str, max: u64) -> Option<u64> {
    value.parse().ok().filter(|v| (1..=max).contains(v))
}

pub(super) struct Systemd {
    runner: PathBuf,
    ctl: PathBuf,
    disable_expansion: bool,
    limits: Limits,
    slice: String,
    cgroup_parent: Option<super::LandlockPath>,
}

fn executable(name: &str) -> Option<PathBuf> {
    // No resolver herramientas de control desde el cwd ni el PATH de un bot.
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn unit_name(label: &str) -> String {
    let label: String = label
        .chars()
        .take(100)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("omabot-{label}-{}.scope", uuid::Uuid::now_v7().simple())
}

fn belongs_to(cgroup: &[u8], unit: &str) -> bool {
    let suffix = format!("/{unit}");
    cgroup
        .split(|byte| *byte == b'\n')
        .any(|line| line.ends_with(suffix.as_bytes()))
}

impl Systemd {
    async fn probe(
        slice: &str,
        policy: &SlicePolicy,
        limits: Limits,
    ) -> Result<Self, &'static str> {
        let runner = executable("systemd-run").ok_or("falta systemd-run")?;
        let ctl = executable("systemctl").ok_or("falta systemctl")?;
        let mut help = Command::new(&runner);
        help.arg("--help")
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        let help = timeout(CONTROL_TIMEOUT, help.output())
            .await
            .ok()
            .and_then(Result::ok)
            .filter(|out| out.status.success())
            .ok_or("no se pudo consultar systemd-run")?;
        let config = Self {
            runner,
            ctl,
            // Los scopes anteriores a systemd 254 no expandían las variables de argv.
            disable_expansion: String::from_utf8_lossy(&help.stdout)
                .contains("--expand-environment"),
            limits: Limits::default(),
            slice: slice.to_owned(),
            cgroup_parent: None,
        };
        install_slice(slice, policy).await?;
        let _reservation = config.reserve().await?;
        // Probar la creación real, no solo el binario o la existencia del socket.
        // No se aplican los límites del motor a la sonda.
        let unit = unit_name("sonda");
        let mut probe = config.launcher(&unit, false);
        probe
            .args(["/bin/cat", "/proc/self/cgroup"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let cgroup_parent = match timeout(CONTROL_TIMEOUT, probe.output()).await {
            Ok(Ok(out)) if out.status.success() && scope_in_slice(&out.stdout, slice, &unit) => {
                let cgroup = String::from_utf8_lossy(&out.stdout);
                let path = cgroup
                    .lines()
                    .find_map(|line| line.strip_prefix("0::/"))
                    .and_then(|path| std::path::Path::new(path).parent())
                    .ok_or("no se pudo comprobar el cgroup de los bots")?;
                let path = Path::new("/sys/fs/cgroup").join(path);
                let weight = tokio::fs::read_to_string(path.join("cpu.weight"))
                    .await
                    .ok()
                    .and_then(|value| value.trim().parse::<u64>().ok());
                let effective = read_slice_policy(slice).await?;
                if weight != Some(effective.weight) {
                    return Err(
                        "el gestor de usuario no aplica el peso de CPU al slice de los bots",
                    );
                }
                let quota = tokio::fs::read_to_string(path.join("cpu.max"))
                    .await
                    .map_err(|_| "no se pudo comprobar el tope de CPU de los bots")?;
                if !quota_matches(&quota, effective.quota_usec) {
                    return Err(
                        "el gestor de usuario no aplica el tope de CPU al slice de los bots",
                    );
                }
                path
            }
            _ => return Err("el gestor de usuario no permite crear scopes con systemd-run"),
        };
        Ok(Self {
            limits,
            cgroup_parent: super::LandlockPath::open_directory(&cgroup_parent).ok(),
            ..config
        })
    }

    pub(super) async fn available() -> Result<&'static Self, &'static str> {
        static PROBE: OnceLock<ProbeCache<Systemd>> = OnceLock::new();
        PROBE
            .get_or_init(ProbeCache::new)
            .get_or_probe(SYSTEMD_RETRY_DELAY, Instant::now, || async {
                let result = match timeout(
                    SYSTEMD_PROBE_TIMEOUT,
                    Self::probe(BOT_SLICE, &SlicePolicy::from_env(), Limits::from_env()),
                )
                .await
                {
                    Err(_) => Err("la comprobación completa de systemd agotó el plazo"),
                    Ok(Err(reason)) => Err(reason),
                    Ok(Ok(systemd)) => Ok(systemd),
                };
                if let Err(reason) = &result {
                    tracing::warn!(
                        reason,
                        retry_after_seconds = SYSTEMD_RETRY_DELAY.as_secs(),
                        "no se aplicará el límite global de CPU a los próximos motores; los que ya están en marcha no cambian"
                    );
                }
                result
            })
            .await
            .inspect_err(|reason| {
                if *reason == "sonda systemd interrumpida" {
                    tracing::warn!(
                        reason,
                        retry_after_seconds = SYSTEMD_RETRY_DELAY.as_secs(),
                        "se canceló la comprobación de systemd; no se aplicará el límite global de CPU a los próximos motores"
                    );
                }
            })
    }

    pub(super) async fn reserve(&self) -> Result<SliceReservation, &'static str> {
        reserve_slice(&self.slice, libc::LOCK_SH).await
    }

    fn launcher(&self, unit: &str, interactive: bool) -> Command {
        let mut command = Command::new(&self.runner);
        command
            .kill_on_drop(true)
            .args([
                "--user",
                "--scope",
                "--collect",
                "--quiet",
                "--no-ask-password",
                "--description=Ejecución de omaBOT",
                "--property=KillMode=control-group",
                "--property=TimeoutStopSec=2s",
            ])
            .arg(format!("--unit={unit}"))
            .arg(format!("--slice={}", self.slice));
        if self.disable_expansion {
            command.arg("--expand-environment=no");
        }
        for property in self.limits.properties() {
            if !interactive || !property.starts_with("CPUWeight=") {
                command.arg(format!("--property={property}"));
            }
        }
        if interactive {
            command.arg("--property=CPUWeight=10000");
        }
        command.arg("--");
        command
    }

    pub(super) fn wrap(
        &self,
        command: &Command,
        label: &str,
        clear_env: bool,
        interactive: bool,
    ) -> (Command, Scope) {
        let unit = unit_name(label);
        let mut wrapped = self.launcher(&unit, interactive);
        let original = command.as_std();
        if clear_env {
            wrapped.env_clear();
            // Si la conexión con el gestor requiere variables que el motor no pidió,
            // env las quita antes de ejecutar el motor, sin poner valores en argv.
            wrapped.arg("/usr/bin/env");
            let explicit = |key: &str| original.get_envs().any(|(k, _)| k == key);
            for key in [
                "XDG_RUNTIME_DIR",
                "DBUS_SESSION_BUS_ADDRESS",
                "SYSTEMD_BUS_ADDRESS",
            ] {
                if !explicit(key)
                    && let Some(value) = std::env::var_os(key)
                {
                    wrapped.env(key, value).args(["-u", key]);
                }
            }
            if !explicit("INVOCATION_ID") {
                wrapped.args(["-u", "INVOCATION_ID"]);
            }
            wrapped.arg("--");
        }
        wrapped
            .arg(original.get_program())
            .args(original.get_args());
        if let Some(dir) = original.get_current_dir() {
            wrapped.current_dir(dir);
        }
        for (key, value) in original.get_envs() {
            match value {
                Some(value) => {
                    wrapped.env(key, value);
                }
                None => {
                    wrapped.env_remove(key);
                }
            }
        }
        (
            wrapped,
            Scope {
                unit,
                ctl: self.ctl.clone(),
                cgroup_parent: self.cgroup_parent.clone(),
                observed: None,
                _reservation: None,
            },
        )
    }
}

/// Conserva solo los éxitos y limita los reintentos fallidos compartidos por todos los motores.
struct ProbeCache<T> {
    value: OnceCell<T>,
    attempt: AsyncMutex<()>,
    last_failure: Mutex<Option<(Instant, &'static str)>>,
}

struct ProbeAttemptGuard<'a, T> {
    cache: &'a ProbeCache<T>,
    now: &'a (dyn Fn() -> Instant + Sync),
    completed: bool,
}

impl<T> Drop for ProbeAttemptGuard<'_, T> {
    fn drop(&mut self) {
        if !self.completed {
            *self.cache.last_failure.lock().unwrap() =
                Some(((self.now)(), "sonda systemd interrumpida"));
        }
    }
}

impl<T> ProbeCache<T> {
    fn new() -> Self {
        Self {
            value: OnceCell::const_new(),
            attempt: AsyncMutex::new(()),
            last_failure: Mutex::new(None),
        }
    }

    async fn get_or_probe<F, Fut>(
        &self,
        retry_delay: Duration,
        now: impl Fn() -> Instant + Sync,
        probe: F,
    ) -> Result<&T, &'static str>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<T, &'static str>>,
    {
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        // El intento activo tiene su propio plazo. Acota también la espera
        // del candidato, aunque se demore en tomar el cerrojo.
        let _attempt = timeout(SYSTEMD_PROBE_TIMEOUT, self.attempt.lock())
            .await
            .map_err(|_| "se agotó el plazo al esperar la sonda de systemd")?;
        if let Some(value) = self.value.get() {
            return Ok(value);
        }
        let current = now();
        if let Some((failed_at, reason)) = *self.last_failure.lock().unwrap()
            && current.saturating_duration_since(failed_at) < retry_delay
        {
            return Err(reason);
        }
        *self.last_failure.lock().unwrap() = Some((current, "sonda systemd interrumpida"));
        let mut attempt = ProbeAttemptGuard {
            cache: self,
            now: &now,
            completed: false,
        };
        match probe().await {
            Ok(value) => {
                *self.last_failure.lock().unwrap() = None;
                let _ = self.value.set(value);
                let result = self
                    .value
                    .get()
                    .ok_or("no se pudo guardar el resultado de systemd");
                attempt.completed = true;
                result
            }
            Err(reason) => {
                *self.last_failure.lock().unwrap() = Some((now(), reason));
                attempt.completed = true;
                Err(reason)
            }
        }
    }
}

fn manager_runtime() -> PathBuf {
    // SAFETY: geteuid no tiene argumentos ni modifica el proceso.
    PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() }))
}

pub(super) struct SliceReservation(File);

impl Drop for SliceReservation {
    fn drop(&mut self) {
        // SAFETY: el descriptor sigue abierto. La liberación explícita evita
        // que un fork concurrente conserve el cerrojo hasta su exec.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn try_slice_lock(
    runtime: &Path,
    slice: &str,
    mode: libc::c_int,
) -> std::io::Result<Option<SliceReservation>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(runtime.join(format!("{slice}.lock")))?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(
            "el cerrojo del slice no es un fichero",
        ));
    }
    // SAFETY: file mantiene vivo el descriptor y flock no retiene punteros.
    if unsafe { libc::flock(file.as_raw_fd(), mode | libc::LOCK_NB) } == 0 {
        let reservation = SliceReservation(file);
        match std::fs::symlink_metadata(policy_pending_path(runtime, slice)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Some(reservation)),
            Ok(_) => Err(std::io::Error::other(
                "hay un cambio de política sin confirmar",
            )),
            Err(error) => Err(error),
        }
    } else {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(error)
        }
    }
}

fn policy_pending_path(runtime: &Path, slice: &str) -> PathBuf {
    runtime.join(format!("{slice}.policy-pending"))
}

/// Bajo reserva exclusiva. No se retira la marca al cancelar o perder la respuesta:
/// terminar el cliente de D-Bus no cancela lo que el gestor pudo haber recibido.
async fn confirm_policy_change(
    runtime: &Path,
    slice: &str,
    change: impl std::future::Future<Output = Result<(), &'static str>>,
) -> Result<(), &'static str> {
    let pending = policy_pending_path(runtime, slice);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&pending)
        .map_err(|_| "no se pudo registrar el cambio pendiente de política de CPU")?;
    change.await?;
    std::fs::remove_file(pending)
        .map_err(|_| "no se pudo retirar la marca de política de CPU pendiente")
}

async fn reserve_slice(slice: &str, mode: libc::c_int) -> Result<SliceReservation, &'static str> {
    let runtime = manager_runtime();
    timeout(CONTROL_TIMEOUT, async {
        loop {
            if let Some(lock) = try_slice_lock(&runtime, slice, mode)
                .map_err(|_| "no se pudo reservar el slice de los bots o hay un cambio de política sin confirmar")?
            {
                return Ok(lock);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| "venció el plazo para reservar el slice de los bots")?
}

fn scope_in_slice(cgroup: &[u8], slice: &str, unit: &str) -> bool {
    belongs_to(cgroup, &format!("{slice}/{unit}"))
}

fn quota_matches(cpu_max: &str, requested_usec: u64) -> bool {
    let mut fields = cpu_max.split_ascii_whitespace();
    let Some(quota) = fields.next() else {
        return false;
    };
    if requested_usec == u64::MAX {
        return quota == "max";
    }
    let Some(quota) = quota.parse::<u64>().ok() else {
        return false;
    };
    let Some(period) = fields
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
    else {
        return false;
    };
    // cgroup usa microsegundos por periodo, systemd expresa la cuota por segundo.
    // Puede redondear a la unidad de microsegundo al cambiar de periodo.
    (u128::from(requested_usec) * u128::from(period))
        .div_ceil(1_000_000)
        .abs_diff(u128::from(quota))
        <= 1
}

async fn bus_call(bus: &std::path::Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new(bus);
    command
        .kill_on_drop(true)
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let output = match timeout(CONTROL_TIMEOUT, command.output()).await {
        Err(_) => {
            tracing::warn!(
                failure = "timeout",
                "falló una consulta al gestor systemd de usuario"
            );
            return None;
        }
        Ok(Err(_)) => {
            tracing::warn!(
                failure = "start_error",
                "falló una consulta al gestor systemd de usuario"
            );
            return None;
        }
        Ok(Ok(output)) if !output.status.success() => {
            tracing::warn!(
                failure = "exit_error",
                "falló una consulta al gestor systemd de usuario"
            );
            return None;
        }
        Ok(Ok(output)) => output,
    };
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

const DEST: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const SLICE: &str = "org.freedesktop.systemd1.Slice";

async fn slice_unit(bus: &Path, slice: &str) -> Result<String, &'static str> {
    let unit = bus_call(
        bus,
        &["call", DEST, MANAGER_PATH, MANAGER, "GetUnit", "s", slice],
    )
    .await
    .ok_or("no se pudo identificar el slice transitorio de los bots")?;
    unit.strip_prefix("o \"")
        .and_then(|v| v.strip_suffix('"'))
        .map(str::to_owned)
        .ok_or("no se pudo identificar el slice de los bots")
}

async fn read_policy(bus: &Path, unit: &str) -> Result<SlicePolicy, &'static str> {
    async fn number(bus: &Path, unit: &str, name: &str) -> Option<u64> {
        bus_call(bus, &["get-property", DEST, unit, SLICE, name])
            .await?
            .strip_prefix("t ")?
            .parse()
            .ok()
    }
    let missing = "no se pudo leer la política efectiva de CPU de los bots";
    Ok(SlicePolicy {
        weight: number(bus, unit, "CPUWeight").await.ok_or(missing)?,
        quota_usec: number(bus, unit, "CPUQuotaPerSecUSec")
            .await
            .ok_or(missing)?,
    })
}

async fn read_slice_policy(slice: &str) -> Result<SlicePolicy, &'static str> {
    let bus = executable("busctl").ok_or("falta busctl")?;
    let unit = slice_unit(&bus, slice).await?;
    read_policy(&bus, &unit).await
}

async fn start_transient_slice(bus: &Path, slice: &str, requested: &SlicePolicy) -> Option<String> {
    let [(_, weight), (_, quota)] = requested.properties();
    bus_call(
        bus,
        &[
            "call",
            DEST,
            MANAGER_PATH,
            MANAGER,
            "StartTransientUnit",
            "ssa(sv)a(sa(sv))",
            slice,
            "fail",
            "3",
            "Description",
            "s",
            SLICE_DESCRIPTION,
            "CPUWeight",
            "t",
            &weight.to_string(),
            "CPUQuotaPerSecUSec",
            "t",
            &quota.to_string(),
            "0",
        ],
    )
    .await
}

async fn slice_empty(bus: &Path, unit: &str) -> bool {
    let Some(cgroup) = bus_call(bus, &["get-property", DEST, unit, SLICE, "ControlGroup"]).await
    else {
        return false;
    };
    let Some(path) = cgroup
        .strip_prefix("s \"/")
        .and_then(|v| v.strip_suffix('"'))
    else {
        return false;
    };
    // populated incluye los descendientes, no solo el propio slice. Ante ausencia
    // de datos no se cambia nada. La reserva excluye otros lanzadores de omaBOT.
    tokio::fs::read_to_string(Path::new("/sys/fs/cgroup").join(path).join("cgroup.events"))
        .await
        .is_ok_and(|events| events.lines().any(|line| line == "populated 0"))
}

/// La unidad pertenece al gestor de usuario, no a un daemon concreto.
async fn install_slice(slice: &str, requested: &SlicePolicy) -> Result<(), &'static str> {
    let bus = executable("busctl").ok_or("falta busctl")?;
    let exclusive = try_slice_lock(&manager_runtime(), slice, libc::LOCK_EX).map_err(
        |_| "no se pudo reservar el slice de los bots o hay un cambio de política sin confirmar",
    )?;
    let _shared = if exclusive.is_none() {
        Some(reserve_slice(slice, libc::LOCK_SH).await?)
    } else {
        None
    };
    if exclusive.is_some()
        && start_transient_slice(&bus, slice, requested)
            .await
            .is_some()
    {
        return Ok(());
    }
    let unit = slice_unit(&bus, slice).await?;
    if bus_call(&bus, &["get-property", DEST, &unit, UNIT, "Transient"])
        .await
        .as_deref()
        != Some("b true")
    {
        return Err("el slice de los bots ya existe y no es transitorio");
    }
    if bus_call(&bus, &["get-property", DEST, &unit, UNIT, "Description"])
        .await
        .as_deref()
        != Some(format!("s \"{SLICE_DESCRIPTION}\"").as_str())
    {
        return Err("el slice existente no pertenece a omaBOT");
    }
    let effective = read_policy(&bus, &unit).await?;
    if &effective == requested {
        return Ok(());
    }
    if exclusive.is_none() || !slice_empty(&bus, &unit).await {
        tracing::warn!(
            ?effective,
            ?requested,
            "se conserva la política de CPU observada en el slice de los bots: hay trabajo activo, una reserva o no se pudo confirmar que esté vacío"
        );
        return Ok(());
    }
    confirm_policy_change(&manager_runtime(), slice, async {
        bus_call(
            &bus,
            &[
                "call",
                DEST,
                MANAGER_PATH,
                MANAGER,
                "SetUnitProperties",
                "sba(sv)",
                slice,
                "true",
                "2",
                "CPUWeight",
                "t",
                &requested.weight.to_string(),
                "CPUQuotaPerSecUSec",
                "t",
                &requested.quota_usec.to_string(),
            ],
        )
        .await
        .ok_or("systemd no confirmó el cambio de política; no se reutilizará el slice")?;
        if read_policy(&bus, &unit).await.ok().as_ref() != Some(requested) {
            return Err(
                "no se pudo verificar la política tras cambiarla; no se reutilizará el slice",
            );
        }
        Ok(())
    })
    .await
}

pub(super) struct Scope {
    unit: String,
    ctl: PathBuf,
    cgroup_parent: Option<super::LandlockPath>,
    observed: Option<super::LandlockPath>,
    // Se mantiene desde antes de lanzar hasta que se recoge el scope.
    _reservation: Option<SliceReservation>,
}

impl Scope {
    pub(super) fn hold_reservation(&mut self, lock: SliceReservation) {
        self._reservation = Some(lock);
    }

    fn control(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.ctl);
        command
            .args(["--user", "--quiet", "--no-ask-password"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    pub(super) async fn stop(&self) -> bool {
        let mut command = Command::from(self.control());
        command.kill_on_drop(true).args(["stop", "--", &self.unit]);
        matches!(timeout(CONTROL_TIMEOUT, command.status()).await, Ok(Ok(s)) if s.success())
    }

    /// La llamada conserva al hijo sin recoger durante toda la observación.
    pub(super) async fn observe(&mut self, pid: u32) {
        if self.cgroup_parent.is_none() {
            return;
        }
        let proc = PathBuf::from(format!("/proc/{pid}/cgroup"));
        let _ = timeout(Duration::from_millis(500), async {
            while let Ok(membership) = tokio::fs::read_to_string(&proc).await {
                if self.observe_membership(Path::new("/sys/fs/cgroup"), &membership) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
    }

    fn observe_membership(&mut self, mount: &Path, membership: &str) -> bool {
        let Some(parent) = &self.cgroup_parent else {
            return false;
        };
        let unit = parent.path().join(&self.unit);
        let Ok(expected) = unit.strip_prefix(mount) else {
            return false;
        };
        if parent.verify().is_err()
            || !membership
                .lines()
                .filter_map(|line| line.strip_prefix("0::/"))
                .any(|value| Path::new(value) == expected)
        {
            return false;
        }
        self.observed = super::LandlockPath::open_directory(&unit).ok();
        self.observed.is_some()
    }

    /// La ausencia solo prueba el drenaje de una unidad observada bajo el mismo
    /// padre. Un nombre calculado nunca es evidencia de que hubo un scope.
    pub(super) async fn drained(&self) -> bool {
        let (Some(parent), Some(unit)) = (&self.cgroup_parent, &self.observed) else {
            return false;
        };
        if parent.verify().is_err() {
            return false;
        }
        match unit.verify() {
            Ok(()) => {
                let Ok(directory) = unit.directory() else {
                    return false;
                };
                tokio::fs::read_to_string(format!(
                    "/proc/self/fd/{}/cgroup.events",
                    directory.as_raw_fd()
                ))
                .await
                .is_ok_and(|events| events.lines().any(|line| line == "populated 0"))
                    && unit.verify().is_ok()
                    && parent.verify().is_ok()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Un cgroup movido no es un cgroup recogido.
                unit.directory()
                    .and_then(File::metadata)
                    .is_ok_and(|meta| meta.nlink() == 0)
                    && parent.verify().is_ok()
            }
            Err(_) => false,
        }
    }

    pub(super) fn stop_detached(&self) {
        // Red de seguridad para Drop, incluso si ya no hay runtime Tokio.
        let mut command = self.control();
        command.args(["--no-block", "stop", "--", &self.unit]);
        let _ = std::thread::Builder::new().spawn(move || {
            let _ = command.status();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EngineEvent, KILL_GRACE, cli,
        process::{Execution, tests::wait_dead},
    };

    #[path = "manual_landlock.rs"]
    mod manual_landlock;

    #[path = "../retry_tests.rs"]
    mod retry_tests;

    fn test_limits() -> Limits {
        Limits {
            cpu_weight: Some(50),
            memory_max: Some(201_326_592),
            tasks_max: Some(32),
        }
    }

    // El control ficticio acredita la parada sin exigir un gestor de usuario ni ABI 9.
    #[tokio::test]
    async fn launch_temp_cleans_only_after_observed_exit_or_stop() {
        use crate::{LandlockPath, LaunchTemp, process::tests::write_script};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let parent = LandlockPath::open_directory(dir.path()).unwrap();
        let ctl = dir.path().join("systemctl");
        write_script(&ctl, "#!/bin/sh\nexit 0\n");
        let unit = dir.path().join("omabottest.scope");
        std::fs::create_dir(&unit).unwrap();
        std::fs::write(unit.join("cgroup.events"), "populated 0\n").unwrap();
        for mode in [
            "fallo al lanzar",
            "salida fallida",
            "parada",
            "sin scope",
            "sin acreditar",
        ] {
            let temp = Arc::new(LaunchTemp::create(&parent, "run-").unwrap());
            let path = temp.root().path().to_owned();
            let scope = (mode != "sin scope").then(|| {
                let mut scope = Scope {
                    unit: "omabottest.scope".into(),
                    ctl: ctl.clone(),
                    cgroup_parent: Some(parent.clone()),
                    observed: None,
                    _reservation: None,
                };
                if mode != "sin acreditar" {
                    assert!(scope.observe_membership(dir.path(), "0::/omabottest.scope\n"));
                }
                scope
            });
            let execution = Execution(scope, Vec::new(), Some(temp));
            let mut command = Command::new(if mode == "fallo al lanzar" {
                dir.path().join("no-existe")
            } else {
                "/bin/sh".into()
            });
            if mode == "parada" {
                // El gestor es ficticio, así que el hijo termina por su cuenta.
                command.args(["-c", "sleep 0.1"]);
            } else {
                command.args(["-c", "exit 1"]);
            }
            match execution.spawn(command) {
                Err(e) if mode == "fallo al lanzar" => {
                    assert_eq!(e.kind(), std::io::ErrorKind::NotFound)
                }
                Ok((mut child, group)) if mode == "parada" => {
                    group.terminate(&mut child, KILL_GRACE).await;
                }
                Ok((mut child, mut group)) => {
                    assert!(!group.wait(&mut child).await.unwrap().success());
                    group.disarm();
                }
                Err(e) => panic!("{e}"),
            }
            assert_eq!(
                path.exists(),
                !matches!(mode, "salida fallida" | "parada"),
                "{mode}"
            );
        }
    }

    #[tokio::test]
    async fn launch_temp_requires_evidence_when_scope_has_been_collected() {
        let dir = tempfile::tempdir().unwrap();
        let slice = dir.path().join("slice");
        std::fs::create_dir(&slice).unwrap();
        let mut scope = Scope {
            unit: "omabottest.scope".into(),
            ctl: dir.path().join("no-usado"),
            cgroup_parent: Some(crate::LandlockPath::open_directory(&slice).unwrap()),
            observed: None,
            _reservation: None,
        };
        assert!(!scope.drained().await);
        std::fs::write(slice.join("cgroup.events"), "populated 1\n").unwrap();
        assert!(!scope.drained().await);
        let unit = slice.join(&scope.unit);
        std::fs::create_dir(&unit).unwrap();
        assert!(!scope.observe_membership(dir.path(), "0::/slice/otro.scope\n"));
        assert!(scope.observe_membership(dir.path(), "0::/slice/omabottest.scope\n"));
        assert!(!scope.drained().await);
        // Una unidad que existe, pero no se puede leer como cgroup, no está acreditada.
        std::fs::create_dir(unit.join("cgroup.events")).unwrap();
        assert!(!scope.drained().await);
        std::fs::remove_dir(unit.join("cgroup.events")).unwrap();
        std::fs::write(unit.join("cgroup.events"), "populated 1\n").unwrap();
        assert!(!scope.drained().await);
        std::fs::write(unit.join("cgroup.events"), "populated 0\n").unwrap();
        assert!(scope.drained().await);
        let moved = slice.join("movida.scope");
        std::fs::rename(&unit, &moved).unwrap();
        assert!(!scope.drained().await);
        std::fs::rename(&moved, &unit).unwrap();
        std::fs::remove_dir_all(&unit).unwrap();
        assert!(scope.drained().await);
        std::fs::create_dir(&unit).unwrap();
        std::fs::write(unit.join("cgroup.events"), "populated 0\n").unwrap();
        assert!(!scope.drained().await);
        std::fs::rename(&slice, dir.path().join("anterior")).unwrap();
        std::fs::create_dir(&slice).unwrap();
        assert!(!scope.drained().await);
    }

    #[test]
    fn builds_scope_without_expansion_or_secrets_in_arguments() {
        let systemd = Systemd {
            runner: "/bin/systemd-run".into(),
            ctl: "/bin/systemctl".into(),
            disable_expansion: true,
            limits: test_limits(),
            slice: "omabottest.slice".into(),
            cgroup_parent: None,
        };
        let mut cmd = Command::new("motor");
        cmd.args(["--literal", "${FICTICIO}"])
            .current_dir("/tmp/turno")
            .env_clear()
            .env("XDG_RUNTIME_DIR", "/tmp/runtime-ficticio")
            .env("FICTICIO", "valor solo en entorno");
        let (wrapped, scope) = systemd.wrap(&cmd, "bot/turno", true, false);
        let wrapped = wrapped.as_std();
        let args: Vec<_> = wrapped
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(wrapped.get_program(), "/bin/systemd-run");
        assert_eq!(wrapped.get_current_dir(), cmd.as_std().get_current_dir());
        for option in [
            "--user",
            "--scope",
            "--collect",
            "--slice=omabottest.slice",
            "--expand-environment=no",
            "--property=KillMode=control-group",
            "--property=TimeoutStopSec=2s",
            "--property=CPUWeight=50",
            "--property=MemoryMax=201326592",
            "--property=TasksMax=32",
            "INVOCATION_ID",
        ] {
            assert!(args.contains(&option), "falta {option} en {args:?}");
        }
        assert!(args.ends_with(&["--", "motor", "--literal", "${FICTICIO}"]));
        assert!(scope.unit.starts_with("omabot-bot-turno-"));
        assert!(scope.unit.ends_with(".scope"));
        assert!(wrapped.get_envs().any(|(k, v)| {
            k == "XDG_RUNTIME_DIR" && v == Some("/tmp/runtime-ficticio".as_ref())
        }));
        assert!(!args.contains(&"XDG_RUNTIME_DIR"));
        for key in ["DBUS_SESSION_BUS_ADDRESS", "SYSTEMD_BUS_ADDRESS"] {
            if let Some(value) = std::env::var_os(key) {
                assert!(
                    wrapped
                        .get_envs()
                        .any(|(k, v)| k == key && v == Some(&value))
                );
                assert!(args.windows(2).any(|pair| pair == ["-u", key]));
            }
        }
        assert!(
            wrapped
                .get_envs()
                .any(|(k, v)| k == "FICTICIO" && v == Some("valor solo en entorno".as_ref()))
        );
        assert!(
            args.iter()
                .all(|arg| !arg.contains("valor solo en entorno"))
        );
        let (interactive, _) = systemd.wrap(&cmd, "bot/turno", true, true);
        let args: Vec<_> = interactive.as_std().get_args().collect();
        assert!(args.contains(&"--property=CPUWeight=10000".as_ref()));
        assert!(!args.contains(&"--property=CPUWeight=50".as_ref()));
        assert!(args.contains(&"--slice=omabottest.slice".as_ref()));
    }

    #[test]
    fn scope_launches_landlock_before_the_engine() {
        let systemd = Systemd {
            runner: "/bin/systemd-run".into(),
            ctl: "/bin/systemctl".into(),
            disable_expansion: true,
            limits: test_limits(),
            slice: "omabottest.slice".into(),
            cgroup_parent: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let tools_socket = dir.path().join("ficticio.sock.mcp");
        std::fs::File::create(&tools_socket).unwrap();
        use std::os::unix::fs::MetadataExt;
        let meta = tools_socket.symlink_metadata().unwrap();
        let parent = crate::LandlockPath::open_directory(dir.path()).unwrap();
        let temp = std::sync::Arc::new(crate::LaunchTemp::create(&parent, "run-").unwrap());
        let policy = crate::EngineLandlock {
            launcher: "/bin/omabotd".into(),
            tools_socket: crate::LandlockPath::published_socket(
                tools_socket.clone(),
                meta.dev(),
                meta.ino(),
            ),
            writable_dirs: vec![temp.root().clone()],
            launch_temp: Some(temp.clone()),
        };
        let mut command = Command::new("motor");
        command
            .arg("${FICTICIO}")
            .env_clear()
            .env("FICTICIO", "literal")
            .env("TMPDIR", "/temporal-ficticio")
            .current_dir("/tmp/turno");
        let (wrapped, _) = systemd.wrap(
            &policy.wrap(command, true, None).unwrap(),
            "bot/turno",
            true,
            false,
        );
        let wrapped = wrapped.as_std();
        let args: Vec<_> = wrapped.get_args().collect();
        assert_eq!(wrapped.get_program(), "/bin/systemd-run");
        assert!(args.contains(&std::ffi::OsStr::new("--scope")));
        let launch = &args[args.len() - 12..];
        assert_eq!(
            launch[0..3],
            [
                std::ffi::OsStr::new("/bin/omabotd"),
                "engine-landlock".as_ref(),
                tools_socket.as_os_str()
            ]
        );
        assert_eq!(launch[4], "--temp");
        assert_eq!(launch[5], temp.root().path().as_os_str());
        assert_eq!(launch[7], temp.root().path().as_os_str());
        assert_eq!(
            launch[9..],
            ["--", "motor", "${FICTICIO}"].map(std::ffi::OsStr::new)
        );
        assert_eq!(
            wrapped.get_current_dir(),
            Some(std::path::Path::new("/tmp/turno"))
        );
        assert!(
            wrapped
                .get_envs()
                .any(|(key, value)| key == "FICTICIO" && value == Some("literal".as_ref()))
        );
        assert!(
            wrapped.get_envs().any(
                |(key, value)| key == "TMPDIR" && value == Some(temp.root().path().as_os_str())
            )
        );
    }

    #[test]
    fn defaults_add_no_limits_and_values_are_bounded() {
        assert_eq!(Limits::default().properties().count(), 0);
        for value in ["", "off", "0", "10001", "5%;"] {
            assert_eq!(parse_limit(value, 10_000), None);
        }
        assert_eq!(parse_limit("10000", 10_000), Some(10_000));
        assert_eq!(default_bot_quota(1), 1_000_000);
        assert_eq!(default_bot_quota(2), 1_500_000);
        assert_eq!(default_bot_quota(3), 2_250_000);
        assert_eq!(default_bot_quota(16), 12_000_000);
        assert_eq!(bot_quota(None, 8), 6_000_000);
        assert_eq!(bot_quota(Some(std::ffi::OsStr::new("25")), 8), 2_000_000);
        assert_eq!(bot_quota(Some(std::ffi::OsStr::new("off")), 8), u64::MAX);
        assert_eq!(bot_quota(Some(std::ffi::OsStr::new("bad")), 8), 6_000_000);
        let default_policy = SlicePolicy {
            weight: DEFAULT_BOT_WEIGHT,
            quota_usec: default_bot_quota(16),
        };
        assert_eq!(
            default_policy.properties(),
            [("CPUWeight", 10), ("CPUQuotaPerSecUSec", 12_000_000)]
        );
        assert!(quota_matches("200000 100000", 2_000_000));
        assert!(quota_matches("max 100000", u64::MAX));
        assert!(!quota_matches("max 100000", 2_000_000));
        assert!(scope_in_slice(
            b"0::/omabottest.slice/uno.scope\n",
            "omabottest.slice",
            "uno.scope"
        ));
        assert!(!scope_in_slice(
            b"0::/otro.slice/uno.scope\n",
            "omabottest.slice",
            "uno.scope"
        ));
    }

    #[tokio::test]
    async fn transient_slice_requests_expected_cpu_properties_from_fake_systemd() {
        let dir = tempfile::tempdir().unwrap();
        let bus = dir.path().join("busctl-falso");
        crate::process::tests::write_script(&bus, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
        let policy = SlicePolicy {
            weight: DEFAULT_BOT_WEIGHT,
            quota_usec: default_bot_quota(16),
        };

        let args = start_transient_slice(&bus, BOT_SLICE, &policy)
            .await
            .unwrap();
        let args: Vec<_> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["CPUWeight", "t"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["CPUQuotaPerSecUSec", "t"])
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["10", "CPUQuotaPerSecUSec"])
        );
        assert!(args.windows(2).any(|pair| pair == ["t", "12000000"]));
        assert!(args.contains(&BOT_SLICE));
    }

    #[tokio::test]
    async fn fallback_runs_directly_in_a_process_group_without_systemd() {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", r#"printf '%s %s\n' "$PRUEBA" "$$""#])
            .env("PRUEBA", "degradado");
        let (mut command, execution) = Execution::fallback_linux(command);
        assert!(execution.0.is_none());
        assert_eq!(command.as_std().get_program(), "/bin/sh");
        command.stdout(Stdio::piped());
        let (child, group) = execution.spawn(command).unwrap();
        let pid = child.id().unwrap();
        // SAFETY: getpgid solo consulta el grupo del hijo, que aún no se ha recogido.
        assert_eq!(
            unsafe { libc::getpgid(pid as libc::pid_t) },
            pid as libc::pid_t
        );
        let output = child.wait_with_output().await.unwrap();
        group.disarm();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("degradado {pid}\n")
        );
    }

    struct PrivateSlice(String);

    #[tokio::test]
    async fn policy_write_without_reply_blocks_other_launchers_even_after_late_application() {
        let runtime = tempfile::tempdir().unwrap();
        let path = runtime.path();
        let slice = "omabottest.slice";
        let (queued, received) = tokio::sync::oneshot::channel();
        let (apply, delayed) = tokio::sync::oneshot::channel();
        let manager = tokio::spawn(async move {
            delayed.await.unwrap();
            SlicePolicy {
                weight: 20,
                quota_usec: 2_000_000,
            }
        });
        {
            let _writer = try_slice_lock(path, slice, libc::LOCK_EX).unwrap().unwrap();
            let write = confirm_policy_change(path, slice, async {
                queued.send(()).unwrap();
                std::future::pending::<Result<(), &'static str>>().await
            });
            tokio::pin!(write);
            tokio::select! {
                sent = received => sent.unwrap(),
                _ = &mut write => panic!("el gestor no debería confirmar la escritura"),
            }
            // Caen el escritor y su cliente tras encolar la llamada.
        }
        assert!(try_slice_lock(path, slice, libc::LOCK_SH).is_err());
        apply.send(()).unwrap();
        assert_eq!(manager.await.unwrap().weight, 20);
        assert!(try_slice_lock(path, slice, libc::LOCK_SH).is_err());
        assert!(try_slice_lock(path, slice, libc::LOCK_EX).is_err());

        let clean = "omabotconfirmado.slice";
        let writer = try_slice_lock(path, clean, libc::LOCK_EX).unwrap().unwrap();
        confirm_policy_change(path, clean, async { Ok(()) })
            .await
            .unwrap();
        drop(writer);
        assert!(
            try_slice_lock(path, clean, libc::LOCK_SH)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn shared_reservation_and_policy_write_are_mutually_exclusive() {
        let runtime = tempfile::tempdir().unwrap();
        let path = runtime.path();
        let slice = "omabottest.slice";
        let first = try_slice_lock(path, slice, libc::LOCK_SH).unwrap().unwrap();
        let second = try_slice_lock(path, slice, libc::LOCK_SH).unwrap().unwrap();
        assert!(
            try_slice_lock(path, slice, libc::LOCK_EX)
                .unwrap()
                .is_none()
        );
        drop(first);
        assert!(
            try_slice_lock(path, slice, libc::LOCK_EX)
                .unwrap()
                .is_none()
        );
        drop(second);
        let writer = try_slice_lock(path, slice, libc::LOCK_EX).unwrap().unwrap();
        assert!(
            try_slice_lock(path, slice, libc::LOCK_SH)
                .unwrap()
                .is_none()
        );
        drop(writer);
        assert!(
            try_slice_lock(path, slice, libc::LOCK_SH)
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn git_output_deadlines_cover_the_leader_and_open_descendant_pipe() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "/bin/sleep 30 & printf inicio"]);
        let error = Execution::default()
            .output_limited(command, Duration::from_secs(3), Duration::from_millis(100))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("las tuberías"));

        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        let error = Execution::default()
            .output_limited(command, Duration::from_millis(100), Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("el plazo de Git"));
    }

    impl PrivateSlice {
        fn new() -> Self {
            Self(format!("omabottest{}.slice", uuid::Uuid::now_v7().simple()))
        }
    }

    impl Drop for PrivateSlice {
        fn drop(&mut self) {
            if let Some(ctl) = executable("systemctl") {
                let _ = std::process::Command::new(ctl)
                    .args(["--user", "--no-block", "stop", "--", &self.0])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            let _ = std::fs::remove_file(manager_runtime().join(format!("{}.lock", self.0)));
            let _ = std::fs::remove_file(policy_pending_path(&manager_runtime(), &self.0));
        }
    }

    #[tokio::test]
    #[ignore = "OMITIDA por defecto: requiere gestor de usuario real; ejecutar solo en un entorno de prueba"]
    async fn shared_slice_policy_and_contention() {
        async fn busy(
            systemd: &Systemd,
            cpu: &str,
        ) -> (tokio::process::Child, crate::ProcessGroup, String) {
            let mut command = Command::new(executable("taskset").expect("falta taskset"));
            command.args([
                "--cpu-list",
                cpu,
                "/bin/sh",
                "-c",
                "ulimit -t 4; while :; do :; done",
            ]);
            let (mut command, mut scope) = systemd.wrap(&command, "prueba-cpu", false, false);
            scope.hold_reservation(systemd.reserve().await.unwrap());
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let unit = scope.unit.clone();
            let (child, group) = Execution(Some(scope), Vec::new(), None)
                .spawn(command)
                .unwrap();
            let pid = child.id().unwrap();
            let parent = timeout(CONTROL_TIMEOUT, async {
                loop {
                    if let Ok(data) = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
                        && scope_in_slice(data.as_bytes(), &systemd.slice, &unit)
                    {
                        break data
                            .lines()
                            .find_map(|line| line.strip_prefix("0::"))
                            .unwrap()
                            .rsplit_once('/')
                            .unwrap()
                            .0
                            .to_owned();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            (child, group, parent)
        }

        fn usage(parent: &str) -> u64 {
            std::fs::read_to_string(format!("/sys/fs/cgroup{parent}/cpu.stat"))
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("usage_usec "))
                .unwrap()
                .parse()
                .unwrap()
        }
        let bots = PrivateSlice::new();
        let interactive = PrivateSlice::new();
        let first_policy = SlicePolicy {
            weight: 10,
            quota_usec: 1_000_000,
        };
        let second_policy = SlicePolicy {
            weight: 100,
            quota_usec: u64::MAX,
        };
        let high = SlicePolicy {
            weight: 1000,
            quota_usec: u64::MAX,
        };
        let first = Systemd::probe(&bots.0, &first_policy, Limits::default())
            .await
            .unwrap();
        let other = Systemd::probe(&interactive.0, &high, Limits::default())
            .await
            .unwrap();
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let cpu = status
            .lines()
            .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
            .unwrap()
            .trim()
            .split([',', '-'])
            .next()
            .unwrap();
        let (mut bot_child, bot_group, bot_parent) = busy(&first, cpu).await;
        // Segunda instancia: una petición sin cuota no elimina el tope de la primera.
        let _second = Systemd::probe(&bots.0, &second_policy, Limits::default())
            .await
            .unwrap();
        assert_eq!(read_slice_policy(&bots.0).await.unwrap(), first_policy);
        let (mut ui_child, ui_group, ui_parent) = busy(&other, cpu).await;
        assert_eq!(
            Path::new(&bot_parent).parent(),
            Path::new(&ui_parent).parent()
        );
        let before = (usage(&bot_parent), usage(&ui_parent));
        tokio::time::sleep(Duration::from_secs(2)).await;
        let bot_delta = usage(&bot_parent) - before.0;
        let ui_delta = usage(&ui_parent) - before.1;
        assert!(bot_child.try_wait().unwrap().is_none());
        assert!(ui_child.try_wait().unwrap().is_none());
        assert!(
            bot_delta > 0 && ui_delta > bot_delta.saturating_mul(2),
            "CPU de bots: {bot_delta} µs; hermano interactivo: {ui_delta} µs"
        );
        bot_group.terminate(&mut bot_child, KILL_GRACE).await;
        ui_group.terminate(&mut ui_child, KILL_GRACE).await;
        let _second = Systemd::probe(&bots.0, &second_policy, Limits::default())
            .await
            .unwrap();
        assert_eq!(read_slice_policy(&bots.0).await.unwrap(), second_policy);
    }

    #[tokio::test]
    #[ignore = "OMITIDA por defecto: requiere un gestor de usuario real; la CI no la acredita"]
    async fn scope_cleans_descendants_on_cancel_and_normal_exit() {
        let private = PrivateSlice::new();
        let slice = private.0.clone();
        let policy = SlicePolicy {
            weight: 20,
            quota_usec: 2_000_000,
        };
        let config = Systemd::probe(&slice, &policy, Limits::default())
            .await
            .unwrap();
        let mut env_command = Command::new("/usr/bin/env");
        env_command.env_clear().env("FICTICIO", "solo el motor");
        let (mut env_command, _) = config.wrap(&env_command, "bot-prueba-entorno", true, false);
        let env_output = timeout(CONTROL_TIMEOUT, env_command.output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            env_output.status.success(),
            "{}",
            String::from_utf8_lossy(&env_output.stderr)
        );
        assert_eq!(env_output.stdout, b"FICTICIO=solo el motor\n");
        let held = {
            let mut command = Command::new("/bin/sleep");
            command.arg("30");
            config.wrap(&command, "bot-prueba-concurrente", false, true)
        };
        let held_unit = held.1.unit.clone();
        let (mut held_child, held_group) = Execution(Some(held.1), Vec::new(), None)
            .spawn(held.0)
            .unwrap();
        let held_path = format!("/proc/{}/cgroup", held_child.id().unwrap());
        timeout(CONTROL_TIMEOUT, async {
            loop {
                if std::fs::read(&held_path)
                    .is_ok_and(|data| scope_in_slice(&data, &slice, &held_unit))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let ours = std::fs::read_to_string("/proc/self/cgroup").unwrap();
        assert!(
            !ours
                .lines()
                .any(|line| line.split('/').any(|part| part == slice))
        );

        let systemd = Systemd {
            runner: config.runner.clone(),
            ctl: config.ctl.clone(),
            disable_expansion: config.disable_expansion,
            limits: test_limits(),
            slice: slice.clone(),
            cgroup_parent: None,
        };
        let dir = tempfile::tempdir().unwrap();
        for cancel in [true, false] {
            let release = dir.path().join("terminar");
            let mut command = Command::new("/bin/sh");
            // El nieto conserva stdout abierto, ignora SIGTERM y lidera su propia sesión.
            command
                .args([
                    "-c",
                    r#"
                /usr/bin/setsid /bin/sh -c 'trap "" TERM; echo $$; exec sleep 300' &
                while [ ! -e "$1" ]; do sleep 0.02; done
                echo fin
            "#,
                    "motor-doble",
                ])
                .arg(&release);
            let (command, scope) = systemd.wrap(&command, "bot-prueba-turno", false, false);
            let unit = scope.unit.clone();
            let execution = Execution(Some(scope), Vec::new(), None);
            let mut stream =
                cli::run_json_cli(command, execution, None, "motor-doble", None, |pid| {
                    if pid == "fin" {
                        vec![EngineEvent::Done {
                            text: "fin".to_owned(),
                            session_id: None,
                        }]
                    } else {
                        vec![EngineEvent::Delta(pid.to_owned())]
                    }
                })
                .unwrap();
            let Some(EngineEvent::Delta(pid)) = timeout(Duration::from_secs(5), stream.next())
                .await
                .unwrap()
            else {
                panic!("el motor doble no publicó el PID del nieto");
            };
            let pid: libc::pid_t = pid.parse().unwrap();
            // SAFETY: getsid solo consulta la sesión, no toca memoria ni señala procesos.
            assert_eq!(unsafe { libc::getsid(pid) }, pid);
            let cgroup = std::fs::read(format!("/proc/{pid}/cgroup")).unwrap();
            assert!(
                std::fs::read(&held_path)
                    .is_ok_and(|data| scope_in_slice(&data, &slice, &held_unit))
            );
            assert!(
                scope_in_slice(&cgroup, &slice, &unit),
                "{}",
                String::from_utf8_lossy(&cgroup)
            );
            let mut output = Command::new(&systemd.ctl);
            output
                .args([
                    "--user",
                    "show",
                    "-p",
                    "CPUWeight",
                    "-p",
                    "MemoryMax",
                    "-p",
                    "TasksMax",
                    &unit,
                ])
                .kill_on_drop(true);
            let properties = timeout(Duration::from_secs(3), output.output())
                .await
                .unwrap()
                .unwrap();
            assert!(properties.status.success());
            let properties = String::from_utf8_lossy(&properties.stdout);
            for expected in test_limits().properties() {
                assert!(
                    properties.lines().any(|line| line == expected),
                    "{properties}"
                );
            }
            if cancel {
                timeout(Duration::from_secs(6), stream.cancel())
                    .await
                    .unwrap();
            } else {
                std::fs::write(&release, "").unwrap();
                assert!(matches!(
                    timeout(Duration::from_secs(6), stream.next())
                        .await
                        .unwrap(),
                    Some(EngineEvent::Done { .. })
                ));
            }
            wait_dead(&[pid as u32]).await;
        }
        held_group
            .terminate(&mut held_child, Duration::from_secs(2))
            .await;
    }
}
