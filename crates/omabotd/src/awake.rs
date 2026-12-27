//! Mantener despierto el equipo mientras los bots trabajan (#386).
//!
//! Mientras haya turnos, controles del programador, ejecuciones de rutinas, rutinas a punto
//! de vencer o sesiones en la terminal, `omabotd` tiene tomado un inhibidor de logind con
//! `systemd-inhibit --what=sleep:handle-lid-switch --mode=block`: ni `systemctl suspend` (el
//! de hypridle, por ejemplo) ni cerrar la tapa suspenden el equipo. No se inhibe `idle`: la
//! pantalla se sigue bloqueando y apagando como siempre.
//!
//! Cada trabajo toma un [`AwakeHold`] (RAII) y lo suelta al acabar. Un hilo propio (las
//! operaciones son bloqueantes: lanzar y esperar procesos) toma el inhibidor al empezar el
//! trabajo y lo suelta cuando lleva [`KeepAwakeConfig::debounce`] sin trabajo, para no
//! encender y apagar entre un turno y el siguiente.
//!
//! Cada asa dice además de quién es (bot y detalle, [`AwakeHolder`]): `status` y el evento
//! `keep_awake_changed` (#412) lo llevan, para que la app explique por qué el equipo no se
//! suspende. El evento sale del hilo cuando cambia algo que se ve (tomado, trabajo, quién o
//! problema), no por el paso del tiempo.
//!
//! El inhibidor es `systemd-inhibit … cat` con la entrada conectada a una tubería del daemon:
//! si el daemon muere, `cat` ve el fin de fichero, termina y logind suelta el bloqueo.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{AwakeHolder, AwakeKind, AwakeWork, BotId, KeepAwakeMode, KeepAwakeStatus};

/// Espera por defecto sin trabajo antes de soltar el inhibidor.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_secs(30);
/// Batería mínima por defecto (descargando) para mantener despierto el equipo.
pub const DEFAULT_MIN_BATTERY: u8 = 15;
/// Lo que se adelanta el inhibidor a algo que va a pasar (una rutina que vence, el reinicio
/// del límite de uso de un motor): antes de eso, el equipo puede suspenderse.
pub(crate) const SOON: Duration = Duration::from_secs(5 * 60);
/// Cada cuánto se vuelve a mirar la batería y el inhibidor mientras hay trabajo.
const POLL: Duration = Duration::from_secs(60);
/// Lo que se espera tras lanzar `systemd-inhibit` para ver si ha fallado al empezar.
const STARTUP_GRACE: Duration = Duration::from_millis(200);
/// Lo que se espera a que `systemd-inhibit` termine solo al cerrarle la entrada.
const EXIT_GRACE: Duration = Duration::from_secs(1);

/// Configuración del inhibidor (`OMABOT_KEEP_AWAKE*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepAwakeConfig {
    /// `OMABOT_KEEP_AWAKE`: `auto` (por defecto), `sleep` u `off`.
    pub mode: KeepAwakeMode,
    /// Programa que toma el inhibidor (`systemd-inhibit`, buscado en el `PATH`).
    pub program: PathBuf,
    /// `OMABOT_KEEP_AWAKE_DEBOUNCE_S`: espera sin trabajo antes de soltarlo (30 s).
    pub debounce: Duration,
    /// `OMABOT_KEEP_AWAKE_MIN_BATTERY`: con la batería descargándose por debajo de este
    /// porcentaje no se impide la suspensión (15; `0` no mira la batería).
    pub min_battery: u8,
    /// Dónde mirar la batería (`/sys/class/power_supply`).
    pub power_supply: PathBuf,
}

impl Default for KeepAwakeConfig {
    /// Apagado: es lo que usan los tests que montan la configuración a mano. El daemon lee
    /// [`KeepAwakeConfig::from_env`], que por defecto es `auto`.
    fn default() -> Self {
        Self::off()
    }
}

impl KeepAwakeConfig {
    /// Sin inhibidor.
    pub fn off() -> Self {
        Self {
            mode: KeepAwakeMode::Off,
            program: PathBuf::from("systemd-inhibit"),
            debounce: DEFAULT_DEBOUNCE,
            min_battery: DEFAULT_MIN_BATTERY,
            power_supply: PathBuf::from("/sys/class/power_supply"),
        }
    }

    pub fn from_env() -> anyhow::Result<Self> {
        let mut c = Self::off();
        c.mode = match std::env::var("OMABOT_KEEP_AWAKE") {
            Ok(v) => KeepAwakeMode::parse(&v)
                .ok_or_else(|| anyhow::anyhow!("OMABOT_KEEP_AWAKE: usa auto, sleep u off"))?,
            Err(_) => KeepAwakeMode::Auto,
        };
        if let Ok(v) = std::env::var("OMABOT_KEEP_AWAKE_DEBOUNCE_S")
            && !v.trim().is_empty()
        {
            let s: u64 = v.trim().parse().map_err(|_| {
                anyhow::anyhow!("OMABOT_KEEP_AWAKE_DEBOUNCE_S: tiene que ser un entero")
            })?;
            c.debounce = Duration::from_secs(s);
        }
        if let Ok(v) = std::env::var("OMABOT_KEEP_AWAKE_MIN_BATTERY")
            && !v.trim().is_empty()
        {
            c.min_battery = v
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 100)
                .ok_or_else(|| {
                    anyhow::anyhow!("OMABOT_KEEP_AWAKE_MIN_BATTERY: tiene que ser de 0 a 100")
                })?;
        }
        Ok(c)
    }

    /// Lo que se pasa a `--what`.
    pub(crate) fn what(&self) -> &'static str {
        match self.mode {
            KeepAwakeMode::Sleep => "sleep",
            _ => "sleep:handle-lid-switch",
        }
    }
}

/// Clase de trabajo que mantiene despierto el equipo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    Turn,
    Check,
    Routine,
    RoutineSoon,
    Terminal,
}

impl Work {
    fn kind(self) -> AwakeKind {
        match self {
            Work::Turn => AwakeKind::Turn,
            Work::Check => AwakeKind::Check,
            Work::Routine => AwakeKind::Routine,
            Work::RoutineSoon => AwakeKind::RoutineSoon,
            Work::Terminal => AwakeKind::Terminal,
        }
    }
}

fn slot(work: &mut AwakeWork, w: Work) -> &mut u32 {
    match w {
        Work::Turn => &mut work.turns,
        Work::Check => &mut work.checks,
        Work::Routine => &mut work.routines,
        Work::RoutineSoon => &mut work.routines_soon,
        Work::Terminal => &mut work.terminals,
    }
}

/// Motivo que ve `systemd-inhibit --list`.
fn reason(work: &AwakeWork) -> String {
    format!("Bots de omaBOT trabajando: {}", work.summary())
}

// ───────────────────────────── Máquina de estados ─────────────────────────────

/// Qué tiene que hacer el hilo con el inhibidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Nothing,
    /// Tomarlo (o cambiarlo por uno con este motivo).
    Take(String),
    Release,
}

/// Recuento de trabajos y espera antes de soltar, sin efectos: el reloj llega de fuera.
#[derive(Debug)]
pub(crate) struct Machine {
    work: AwakeWork,
    debounce: Duration,
    /// Motivo del inhibidor tomado, si lo hay.
    held: Option<String>,
    /// Desde cuándo no hay trabajo con el inhibidor tomado.
    idle_since: Option<Instant>,
    /// No se pudo tomar: no se reintenta hasta que se acabe el trabajo y vuelva a empezar.
    failed: bool,
}

impl Machine {
    pub(crate) fn new(debounce: Duration) -> Self {
        Self {
            work: AwakeWork::default(),
            debounce,
            held: None,
            idle_since: None,
            failed: false,
        }
    }

    pub(crate) fn add(&mut self, w: Work) {
        *slot(&mut self.work, w) += 1;
    }

    pub(crate) fn sub(&mut self, w: Work) {
        let n = slot(&mut self.work, w);
        *n = n.saturating_sub(1);
    }

    pub(crate) fn work(&self) -> AwakeWork {
        self.work
    }

    pub(crate) fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// ¿Hace falta mirar la batería y el inhibidor?
    fn busy(&self) -> bool {
        self.work.total() > 0 || self.held.is_some()
    }

    /// Lo siguiente que hacer a `now`, y cuándo volver a mirar (si hay un plazo en marcha).
    /// `allowed`: si se puede mantener despierto el equipo (batería).
    pub(crate) fn step(&mut self, now: Instant, allowed: bool) -> (Step, Option<Instant>) {
        let total = self.work.total();
        if total == 0 {
            self.failed = false;
        }
        if !allowed {
            self.idle_since = None;
            let step = if self.held.is_some() {
                Step::Release
            } else {
                Step::Nothing
            };
            return (step, None);
        }
        if total > 0 {
            self.idle_since = None;
            let why = reason(&self.work);
            if self.failed || self.held.as_deref() == Some(why.as_str()) {
                return (Step::Nothing, None);
            }
            return (Step::Take(why), None);
        }
        if self.held.is_none() {
            self.idle_since = None;
            return (Step::Nothing, None);
        }
        let at = *self.idle_since.get_or_insert(now) + self.debounce;
        if now >= at {
            (Step::Release, None)
        } else {
            (Step::Nothing, Some(at))
        }
    }

    pub(crate) fn taken(&mut self, why: String) {
        self.held = Some(why);
    }

    pub(crate) fn released(&mut self) {
        self.held = None;
        self.idle_since = None;
    }

    pub(crate) fn failed(&mut self) {
        self.failed = true;
    }

    /// Cuánto falta para soltarlo, si está esperando sin trabajo.
    fn release_in(&self, now: Instant) -> Option<Duration> {
        let since = self.idle_since?;
        self.held.as_ref()?;
        Some((since + self.debounce).saturating_duration_since(now))
    }
}

// ───────────────────────────── Inhibidores ─────────────────────────────

/// Toma inhibidores de suspensión (simulable en tests).
pub(crate) trait Inhibitor: Send {
    fn take(&self, why: &str) -> Result<Box<dyn InhibitLock>, String>;
}

/// Un inhibidor tomado: se suelta al descartarlo.
pub(crate) trait InhibitLock: Send {
    /// `Err` si se ha caído solo.
    fn check(&mut self) -> Result<(), String>;
}

/// `systemd-inhibit … cat`.
struct SystemdInhibit {
    program: PathBuf,
    what: &'static str,
}

impl Inhibitor for SystemdInhibit {
    fn take(&self, why: &str) -> Result<Box<dyn InhibitLock>, String> {
        let mut child = Command::new(&self.program)
            .arg(format!("--what={}", self.what))
            .arg("--who=omaBOT")
            .arg(format!("--why={why}"))
            .arg("--mode=block")
            .arg("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => format!(
                    "no está {}: no se puede impedir la suspensión",
                    self.program.display()
                ),
                _ => format!("no se pudo lanzar {}: {e}", self.program.display()),
            })?;
        let stdin = child.stdin.take();
        let mut lock = ChildLock { child, stdin };
        std::thread::sleep(STARTUP_GRACE);
        lock.check()?;
        Ok(Box::new(lock))
    }
}

struct ChildLock {
    child: Child,
    /// Mientras esté abierta, `cat` sigue esperando.
    stdin: Option<ChildStdin>,
}

impl InhibitLock for ChildLock {
    fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(status)) => {
                let mut err = String::new();
                if let Some(mut e) = self.child.stderr.take() {
                    let _ = e.read_to_string(&mut err);
                }
                let err: String = err.trim().chars().take(300).collect();
                Err(if err.is_empty() {
                    format!("systemd-inhibit terminó ({status})")
                } else {
                    format!("systemd-inhibit terminó ({status}): {err}")
                })
            }
            Err(e) => Err(format!("no se pudo mirar systemd-inhibit: {e}")),
        }
    }
}

impl Drop for ChildLock {
    fn drop(&mut self) {
        // Al cerrar la entrada, `cat` termina y `systemd-inhibit` suelta el bloqueo.
        drop(self.stdin.take());
        let deadline = Instant::now() + EXIT_GRACE;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                _ => return,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `Some(motivo)` si la batería se está descargando por debajo de `min` %.
pub(crate) fn low_battery(dir: &Path, min: u8) -> Option<String> {
    if min == 0 {
        return None;
    }
    let read = |p: PathBuf| std::fs::read_to_string(p).ok().map(|s| s.trim().to_owned());
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if read(p.join("type")).as_deref() != Some("Battery")
            || read(p.join("status")).as_deref() != Some("Discharging")
        {
            continue;
        }
        if let Some(cap) = read(p.join("capacity")).and_then(|c| c.parse::<u8>().ok())
            && cap < min
        {
            return Some(format!(
                "batería al {cap} %, por debajo del {min} %: se deja suspender"
            ));
        }
    }
    None
}

// ───────────────────────────── Hilo y asas ─────────────────────────────

struct Shared {
    machine: Machine,
    /// Desde cuándo está tomado el inhibidor ahora, si lo está.
    held_since: Option<Instant>,
    /// Tiempo con el inhibidor tomado en las veces anteriores.
    held_total: Duration,
    /// Algo ha cambiado desde la última vuelta del hilo.
    dirty: bool,
    shutdown: bool,
    problem: Option<String>,
    /// Quién tiene un asa: (id del asa, quién, en pausa).
    holders: Vec<(u64, AwakeHolder, bool)>,
    next_holder: u64,
}

/// A quién avisar cuando cambia lo que se ve del estado (el evento `keep_awake_changed`).
pub(crate) type Notifier = Arc<dyn Fn(KeepAwakeStatus) + Send + Sync>;

/// El estado tal como se publica.
fn snapshot(mode: KeepAwakeMode, st: &Shared) -> KeepAwakeStatus {
    let now = st.held_since.map(|t| t.elapsed()).unwrap_or(Duration::ZERO);
    KeepAwakeStatus {
        mode,
        holding: st.machine.holding(),
        work: st.machine.work(),
        release_in_ms: st
            .machine
            .release_in(Instant::now())
            .map(|d| d.as_millis() as u64),
        problem: st.problem.clone(),
        held_ms: (st.held_total + now).as_millis() as u64,
        holders: st
            .holders
            .iter()
            .filter(|(_, _, paused)| !paused)
            .map(|(_, h, _)| h.clone())
            .collect(),
    }
}

/// Lo que cuenta para avisar: sin los tiempos, que cambian solos.
fn visible(s: &KeepAwakeStatus) -> KeepAwakeStatus {
    KeepAwakeStatus {
        release_in_ms: None,
        held_ms: 0,
        ..s.clone()
    }
}

struct Inner {
    state: Mutex<Shared>,
    wake: Condvar,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shared {
    /// Suma al total el rato que lleva tomado el inhibidor y lo da por soltado.
    fn settle_held(&mut self) {
        if let Some(t) = self.held_since.take() {
            self.held_total += t.elapsed();
        }
    }
}

impl Inner {
    /// Despierta al hilo para que mire lo que ha cambiado.
    fn poke(&self) {
        lock(&self.state).dirty = true;
        self.wake.notify_all();
    }
}

type BatteryCheck = Box<dyn Fn() -> Option<String> + Send>;

/// Lo que hace el hilo en cada vuelta: aplica la máquina al inhibidor.
struct Driver {
    inner: Arc<Inner>,
    mode: KeepAwakeMode,
    notify: Option<Notifier>,
    /// Lo último que se avisó.
    announced: Option<KeepAwakeStatus>,
    inhibitor: Box<dyn Inhibitor>,
    battery: BatteryCheck,
    held: Option<Box<dyn InhibitLock>>,
    /// Último problema apuntado en el log (para no repetirlo).
    logged: Option<String>,
}

impl Driver {
    fn problem(&mut self, p: Option<String>) {
        if let Some(text) = &p
            && self.logged.as_ref() != Some(text)
        {
            tracing::warn!("mantener despierto: {text}");
            self.logged = Some(text.clone());
        }
        lock(&self.inner.state).problem = p;
    }

    /// Una vuelta. Devuelve cuándo volver a mirar como muy tarde (`None`: cuando cambie algo).
    fn turn(&mut self, now: Instant) -> Option<Instant> {
        let busy = lock(&self.inner.state).machine.busy();
        let low = if busy { (self.battery)() } else { None };
        // ¿Se ha caído el inhibidor tomado?
        let mut died = None;
        if let Some(l) = self.held.as_mut()
            && let Err(e) = l.check()
        {
            died = Some(e);
        }
        if let Some(e) = &died {
            self.held = None;
            let mut st = lock(&self.inner.state);
            st.machine.released();
            st.settle_held();
            st.machine.failed();
            drop(st);
            self.problem(Some(e.clone()));
        }
        let (step, at) = lock(&self.inner.state).machine.step(now, low.is_none());
        // Con poca batería se apunta el motivo; se limpia al volver a tomarlo.
        if low.is_some() {
            self.problem(low);
        }
        match step {
            Step::Nothing => {}
            Step::Take(why) => match self.inhibitor.take(&why) {
                Ok(l) => {
                    let first = self.held.is_none();
                    // El nuevo antes de soltar el viejo: sin hueco entre los dos.
                    self.held = Some(l);
                    if first {
                        tracing::info!("mantener despierto: inhibidor tomado ({why})");
                    }
                    let mut st = lock(&self.inner.state);
                    st.machine.taken(why);
                    st.held_since.get_or_insert_with(Instant::now);
                    drop(st);
                    self.logged = None;
                    lock(&self.inner.state).problem = None;
                }
                Err(e) => {
                    lock(&self.inner.state).machine.failed();
                    self.problem(Some(e));
                }
            },
            Step::Release => {
                self.held = None;
                let mut st = lock(&self.inner.state);
                st.machine.released();
                st.settle_held();
                drop(st);
                tracing::info!("mantener despierto: inhibidor soltado");
            }
        }
        self.announce();
        let busy = lock(&self.inner.state).machine.busy();
        match (at, busy) {
            (Some(at), _) => Some(at.min(now + POLL)),
            (None, true) => Some(now + POLL),
            (None, false) => None,
        }
    }

    /// Avisa si ha cambiado lo que se ve del estado desde el último aviso.
    fn announce(&mut self) {
        let Some(notify) = self.notify.clone() else {
            return;
        };
        let status = snapshot(self.mode, &lock(&self.inner.state));
        let seen = visible(&status);
        if self.announced.as_ref() == Some(&seen) {
            return;
        }
        self.announced = Some(seen);
        notify(status);
    }

    fn run(mut self) {
        loop {
            let next = self.turn(Instant::now());
            let mut st = lock(&self.inner.state);
            while !st.dirty && !st.shutdown {
                let now = Instant::now();
                match next {
                    Some(at) if at <= now => break,
                    Some(at) => {
                        st = self
                            .inner
                            .wake
                            .wait_timeout(st, at - now)
                            .unwrap_or_else(|p| p.into_inner())
                            .0;
                    }
                    None => st = self.inner.wake.wait(st).unwrap_or_else(|p| p.into_inner()),
                }
            }
            if st.shutdown {
                break;
            }
            st.dirty = false;
        }
        if self.held.take().is_some() {
            tracing::info!("mantener despierto: inhibidor soltado al apagar");
        }
    }
}

/// Inhibidor de suspensión del daemon.
pub(crate) struct KeepAwake {
    mode: KeepAwakeMode,
    inner: Option<Arc<Inner>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl KeepAwake {
    pub(crate) fn new(config: &KeepAwakeConfig, notify: Option<Notifier>) -> Self {
        if config.mode == KeepAwakeMode::Off {
            return Self {
                mode: config.mode,
                inner: None,
                thread: None,
            };
        }
        let (dir, min) = (config.power_supply.clone(), config.min_battery);
        let (inner, mut driver) = Self::driver(
            config.debounce,
            Box::new(SystemdInhibit {
                program: config.program.clone(),
                what: config.what(),
            }),
            Box::new(move || low_battery(&dir, min)),
        );
        driver.mode = config.mode;
        driver.notify = notify;
        let thread = std::thread::Builder::new()
            .name("omabot-despierto".into())
            .spawn(move || driver.run())
            .inspect_err(|e| tracing::warn!("mantener despierto: no se pudo lanzar el hilo: {e}"))
            .ok();
        Self {
            mode: config.mode,
            inner: thread.is_some().then_some(inner),
            thread,
        }
    }

    fn driver(
        debounce: Duration,
        inhibitor: Box<dyn Inhibitor>,
        battery: BatteryCheck,
    ) -> (Arc<Inner>, Driver) {
        let inner = Arc::new(Inner {
            state: Mutex::new(Shared {
                machine: Machine::new(debounce),
                held_since: None,
                held_total: Duration::ZERO,
                dirty: false,
                shutdown: false,
                problem: None,
                holders: Vec::new(),
                next_holder: 0,
            }),
            wake: Condvar::new(),
        });
        let driver = Driver {
            inner: inner.clone(),
            mode: KeepAwakeMode::Auto,
            notify: None,
            announced: None,
            inhibitor,
            battery,
            held: None,
            logged: None,
        };
        (inner, driver)
    }

    /// Apunta un trabajo en marcha (sin decir de quién) hasta que se descarte el asa.
    pub(crate) fn hold(&self, work: Work) -> AwakeHold {
        self.hold_for(work, None, None)
    }

    /// Apunta un trabajo en marcha de `bot` (con un detalle, como el nombre de la rutina)
    /// hasta que se descarte el asa.
    pub(crate) fn hold_for(
        &self,
        work: Work,
        bot: Option<BotId>,
        detail: Option<String>,
    ) -> AwakeHold {
        let mut id = 0;
        if let Some(inner) = &self.inner {
            let mut st = lock(&inner.state);
            st.next_holder += 1;
            id = st.next_holder;
            st.holders.push((
                id,
                AwakeHolder {
                    kind: work.kind(),
                    bot_id: bot,
                    detail,
                },
                false,
            ));
            st.machine.add(work);
            drop(st);
            inner.poke();
        }
        AwakeHold {
            inner: self.inner.clone(),
            work,
            id,
        }
    }

    pub(crate) fn status(&self) -> KeepAwakeStatus {
        match &self.inner {
            Some(inner) => snapshot(self.mode, &lock(&inner.state)),
            None => KeepAwakeStatus {
                mode: self.mode,
                ..Default::default()
            },
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(inner) = &self.inner {
            lock(&inner.state).shutdown = true;
            inner.wake.notify_all();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Parte una espera larga (el reinicio del límite de uso de un motor, #39) en lo que se duerme
/// sin mantener despierto el equipo y lo que se duerme con él, los últimos [`SOON`].
pub(crate) fn split_wait(wait: Duration) -> (Duration, Duration) {
    let awake = wait.min(SOON);
    (wait - awake, awake)
}

impl KeepAwake {
    /// Deja de contar un trabajo en marcha de `bot` (de los que tiene `hold_for`) hasta que se
    /// descarte la pausa: un turno dormido esperando al reinicio del límite de uso, atascado o
    /// a la espera de la persona (#1649) no mantiene despierto el equipo ni sale entre los que
    /// lo justifican. Sin un trabajo suyo que cuente (ya en pausa, por ejemplo), no hace nada.
    pub(crate) fn pause(&self, work: Work, bot: Option<BotId>) -> AwakePause {
        let mut paused = None;
        if let Some(inner) = &self.inner {
            let mut st = lock(&inner.state);
            if let Some(h) = st
                .holders
                .iter_mut()
                .find(|(_, h, p)| !p && h.kind == work.kind() && h.bot_id == bot)
            {
                h.2 = true;
                paused = Some(h.0);
                st.machine.sub(work);
            }
            drop(st);
            inner.poke();
        }
        AwakePause {
            inner: self.inner.clone(),
            work,
            holder: paused,
        }
    }
}

impl KeepAwake {
    /// Pausa el turno de `bot` y la rutina que lo lanzó, si es de una.
    pub(crate) fn rest(&self, bot: BotId) -> [AwakePause; 2] {
        [Work::Turn, Work::Routine].map(|work| self.pause(work, Some(bot)))
    }
}

/// Un trabajo en pausa: al descartarla vuelve a contar.
pub(crate) struct AwakePause {
    inner: Option<Arc<Inner>>,
    work: Work,
    holder: Option<u64>,
}

impl Drop for AwakePause {
    fn drop(&mut self) {
        if let Some(inner) = &self.inner {
            // Si el trabajo acabó durante la pausa, ya no hay nada que volver a contar.
            if let Some(id) = self.holder {
                let mut st = lock(&inner.state);
                if let Some(h) = st.holders.iter_mut().find(|h| h.0 == id) {
                    h.2 = false;
                    st.machine.add(self.work);
                }
            }
            inner.poke();
        }
    }
}

/// Un trabajo en marcha: al descartarlo deja de contar.
pub(crate) struct AwakeHold {
    inner: Option<Arc<Inner>>,
    work: Work,
    id: u64,
}

impl Drop for AwakeHold {
    fn drop(&mut self) {
        if let Some(inner) = &self.inner {
            let mut st = lock(&inner.state);
            // En pausa ya no contaba.
            let paused = st.holders.iter().any(|h| h.0 == self.id && h.2);
            st.holders.retain(|h| h.0 != self.id);
            if !paused {
                st.machine.sub(self.work);
            }
            drop(st);
            inner.poke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const DEBOUNCE: Duration = Duration::from_secs(30);

    #[test]
    fn takes_on_work_swaps_reason_and_releases_after_the_debounce() {
        let t0 = Instant::now();
        let mut m = Machine::new(DEBOUNCE);
        assert_eq!(m.step(t0, true), (Step::Nothing, None));

        m.add(Work::Turn);
        let (Step::Take(why), None) = m.step(t0, true) else {
            panic!("tenía que tomarlo");
        };
        assert_eq!(why, "Bots de omaBOT trabajando: 1 turno");
        m.taken(why);
        assert_eq!(m.step(t0, true), (Step::Nothing, None));

        // Otro trabajo cambia el motivo.
        m.add(Work::Routine);
        assert_eq!(
            m.step(t0, true).0,
            Step::Take("Bots de omaBOT trabajando: 1 turno, 1 rutina".into())
        );
        m.taken("Bots de omaBOT trabajando: 1 turno, 1 rutina".into());

        // Sin trabajo: espera el plazo antes de soltarlo, y no cambia el motivo.
        m.sub(Work::Turn);
        m.sub(Work::Routine);
        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(m.step(t1, true), (Step::Nothing, Some(t1 + DEBOUNCE)));
        assert_eq!(
            m.release_in(t1 + Duration::from_secs(10)),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            m.step(t1 + Duration::from_secs(29), true),
            (Step::Nothing, Some(t1 + DEBOUNCE))
        );
        assert_eq!(m.step(t1 + DEBOUNCE, true).0, Step::Release);
        m.released();
        assert_eq!(m.step(t1 + DEBOUNCE, true), (Step::Nothing, None));
    }

    #[test]
    fn work_within_the_debounce_keeps_the_same_lock() {
        let t0 = Instant::now();
        let mut m = Machine::new(DEBOUNCE);
        m.add(Work::Turn);
        let (Step::Take(why), _) = m.step(t0, true) else {
            panic!()
        };
        m.taken(why);
        m.sub(Work::Turn);
        assert!(matches!(m.step(t0, true), (Step::Nothing, Some(_))));
        // Vuelve el trabajo a los 10 s: mismo motivo, nada que hacer; el plazo se reinicia.
        m.add(Work::Turn);
        assert_eq!(
            m.step(t0 + Duration::from_secs(10), true),
            (Step::Nothing, None)
        );
        m.sub(Work::Turn);
        let t2 = t0 + Duration::from_secs(40);
        assert_eq!(m.step(t2, true), (Step::Nothing, Some(t2 + DEBOUNCE)));
    }

    #[test]
    fn failures_wait_for_new_work_and_low_battery_releases() {
        let t0 = Instant::now();
        let mut m = Machine::new(DEBOUNCE);
        m.add(Work::Check);
        assert!(matches!(m.step(t0, true).0, Step::Take(_)));
        m.failed();
        m.add(Work::Turn);
        assert_eq!(m.step(t0, true).0, Step::Nothing, "no reintenta en bucle");
        m.sub(Work::Check);
        m.sub(Work::Turn);
        assert_eq!(m.step(t0, true).0, Step::Nothing);
        m.add(Work::Terminal);
        assert!(
            matches!(m.step(t0, true).0, Step::Take(_)),
            "trabajo nuevo: reintenta"
        );
        m.taken("x".into());
        assert_eq!(
            m.step(t0, false).0,
            Step::Release,
            "batería baja: lo suelta"
        );
        m.released();
        assert_eq!(m.step(t0, false).0, Step::Nothing);
        assert!(
            matches!(m.step(t0, true).0, Step::Take(_)),
            "con batería: vuelve"
        );
    }

    /// Inhibidor falso: apunta lo tomado y cuántos siguen vivos.
    #[derive(Clone, Default)]
    struct Fake {
        taken: Arc<Mutex<Vec<String>>>,
        live: Arc<Mutex<u32>>,
        fail: Arc<AtomicBool>,
        dead: Arc<AtomicBool>,
    }

    struct FakeLock(Fake);

    impl Inhibitor for Fake {
        fn take(&self, why: &str) -> Result<Box<dyn InhibitLock>, String> {
            if self.fail.load(Ordering::SeqCst) {
                return Err("no está systemd-inhibit".into());
            }
            self.taken.lock().unwrap().push(why.to_owned());
            *self.live.lock().unwrap() += 1;
            Ok(Box::new(FakeLock(self.clone())))
        }
    }

    impl InhibitLock for FakeLock {
        fn check(&mut self) -> Result<(), String> {
            if self.0.dead.load(Ordering::SeqCst) {
                Err("se cayó".into())
            } else {
                Ok(())
            }
        }
    }

    impl Drop for FakeLock {
        fn drop(&mut self) {
            *self.0.live.lock().unwrap() -= 1;
        }
    }

    fn keep_awake(fake: &Fake, battery: Arc<Mutex<Option<String>>>) -> (KeepAwake, Driver) {
        let (inner, driver) = KeepAwake::driver(
            DEBOUNCE,
            Box::new(fake.clone()),
            Box::new(move || battery.lock().unwrap().clone()),
        );
        let ka = KeepAwake {
            mode: KeepAwakeMode::Auto,
            inner: Some(inner),
            thread: None,
        };
        (ka, driver)
    }

    #[test]
    fn driver_applies_holds_to_the_inhibitor() {
        let fake = Fake::default();
        let battery = Arc::new(Mutex::new(None));
        let (ka, mut d) = keep_awake(&fake, battery.clone());
        let t0 = Instant::now();
        assert_eq!(d.turn(t0), None);
        assert_eq!(*fake.live.lock().unwrap(), 0);

        let a = ka.hold(Work::Turn);
        let b = ka.hold(Work::Turn);
        assert_eq!(d.turn(t0), Some(t0 + POLL));
        assert_eq!(*fake.live.lock().unwrap(), 1);
        let st = ka.status();
        assert!(st.holding);
        assert_eq!(st.line(), "manteniendo despierto: 2 turnos");

        drop(a);
        d.turn(t0);
        assert_eq!(
            *fake.live.lock().unwrap(),
            1,
            "el cambio de motivo no deja dos"
        );
        drop(b);
        assert_eq!(d.turn(t0), Some(t0 + DEBOUNCE));
        assert!(ka.status().holding);
        assert_eq!(d.turn(t0 + DEBOUNCE), None);
        assert_eq!(*fake.live.lock().unwrap(), 0);
        assert_eq!(
            *fake.taken.lock().unwrap(),
            [
                "Bots de omaBOT trabajando: 2 turnos",
                "Bots de omaBOT trabajando: 1 turno"
            ]
        );

        // Poca batería: lo suelta y lo dice.
        let _c = ka.hold(Work::Check);
        d.turn(t0);
        assert_eq!(*fake.live.lock().unwrap(), 1);
        *battery.lock().unwrap() = Some("batería al 9 %".into());
        d.turn(t0);
        assert_eq!(*fake.live.lock().unwrap(), 0);
        let st = ka.status();
        assert!(!st.holding);
        assert_eq!(st.problem.as_deref(), Some("batería al 9 %"));
    }

    #[test]
    fn missing_or_dead_inhibitor_is_reported_without_retrying_in_a_loop() {
        let fake = Fake::default();
        fake.fail.store(true, Ordering::SeqCst);
        let (ka, mut d) = keep_awake(&fake, Arc::new(Mutex::new(None)));
        let t0 = Instant::now();
        let h = ka.hold(Work::Turn);
        d.turn(t0);
        d.turn(t0);
        let st = ka.status();
        assert!(!st.holding);
        assert_eq!(st.problem.as_deref(), Some("no está systemd-inhibit"));
        drop(h);
        d.turn(t0);

        fake.fail.store(false, Ordering::SeqCst);
        let _h = ka.hold(Work::Turn);
        d.turn(t0);
        assert!(ka.status().holding);
        assert_eq!(ka.status().problem, None);
        fake.dead.store(true, Ordering::SeqCst);
        d.turn(t0);
        let st = ka.status();
        assert!(!st.holding);
        assert_eq!(st.problem.as_deref(), Some("se cayó"));
        assert_eq!(*fake.live.lock().unwrap(), 0);
    }

    #[test]
    fn long_usage_waits_sleep_without_the_lock_until_the_last_minutes() {
        let h = Duration::from_secs(3600);
        assert_eq!(split_wait(h), (h - SOON, SOON));
        let short = Duration::from_secs(90);
        assert_eq!(split_wait(short), (Duration::ZERO, short));

        // Durante la pausa, el turno no cuenta: sin más trabajo, se suelta tras el plazo.
        let fake = Fake::default();
        let (ka, mut d) = keep_awake(&fake, Arc::new(Mutex::new(None)));
        let t0 = Instant::now();
        let turn = ka.hold(Work::Turn);
        d.turn(t0);
        assert_eq!(*fake.live.lock().unwrap(), 1);
        let pause = ka.pause(Work::Turn, None);
        assert_eq!(ka.status().work.total(), 0);
        assert_eq!(d.turn(t0), Some(t0 + DEBOUNCE));
        assert_eq!(d.turn(t0 + DEBOUNCE), None);
        assert_eq!(*fake.live.lock().unwrap(), 0, "dormido, no lo mantiene");
        // A falta de poco para el reinicio vuelve a contar y lo toma otra vez.
        drop(pause);
        d.turn(t0 + DEBOUNCE);
        assert_eq!(*fake.live.lock().unwrap(), 1);
        assert_eq!(ka.status().work.turns, 1);
        drop(turn);
        assert_eq!(ka.status().work.total(), 0);
    }

    /// Pausas que se solapan o que duran más que el trabajo (#1649) no descuadran la cuenta.
    #[test]
    fn overlapping_or_late_pauses_keep_the_count() {
        let fake = Fake::default();
        let (ka, _d) = keep_awake(&fake, Arc::new(Mutex::new(None)));
        let bot = uuid::Uuid::from_u128(1);
        let count = || ka.status().work.total();
        // Sin nada que pausar, nada.
        drop(ka.rest(bot));
        assert_eq!(count(), 0);
        let other = ka.hold_for(Work::Turn, Some(uuid::Uuid::from_u128(2)), None);
        let turn = ka.hold_for(Work::Turn, Some(bot), None);
        let routine = ka.hold_for(Work::Routine, Some(bot), None);
        assert_eq!(count(), 3);
        let first = ka.rest(bot);
        let second = ka.rest(bot);
        assert_eq!(count(), 1);
        drop(second);
        assert_eq!(count(), 1);
        // El turno acaba en pausa: al soltarla no vuelve a contar.
        drop(turn);
        assert_eq!(count(), 1);
        drop(first);
        assert_eq!(count(), 2);
        drop((routine, other));
        assert_eq!(count(), 0);
    }

    #[test]
    fn says_who_holds_it_and_announces_only_visible_changes() {
        let fake = Fake::default();
        let (ka, mut d) = keep_awake(&fake, Arc::new(Mutex::new(None)));
        let seen: Arc<Mutex<Vec<KeepAwakeStatus>>> = Arc::default();
        let sink = seen.clone();
        d.notify = Some(Arc::new(move |st| sink.lock().unwrap().push(st)));
        let lumi = uuid::Uuid::from_u128(1);
        let pixel = uuid::Uuid::from_u128(2);
        let t0 = Instant::now();

        let turn = ka.hold_for(Work::Turn, Some(lumi), None);
        let routine = ka.hold_for(Work::Routine, Some(pixel), Some("Parte diario".into()));
        d.turn(t0);
        let st = ka.status();
        assert!(st.holding);
        assert_eq!(
            st.holders,
            vec![
                AwakeHolder {
                    kind: AwakeKind::Turn,
                    bot_id: Some(lumi),
                    detail: None
                },
                AwakeHolder {
                    kind: AwakeKind::Routine,
                    bot_id: Some(pixel),
                    detail: Some("Parte diario".into())
                },
            ]
        );
        // Un aviso por cambio visible; sin cambios, ninguno más.
        assert_eq!(seen.lock().unwrap().len(), 1);
        d.turn(t0);
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Dormido esperando el límite de uso: no sale entre los que lo justifican.
        let pause = ka.pause(Work::Turn, Some(lumi));
        d.turn(t0);
        assert_eq!(ka.status().holders.len(), 1);
        assert_eq!(seen.lock().unwrap().last().unwrap().holders.len(), 1);
        drop(pause);
        d.turn(t0);
        assert_eq!(ka.status().holders.len(), 2);

        drop(routine);
        drop(turn);
        d.turn(t0);
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert!(
            last.holders.is_empty() && last.holding,
            "aún en el plazo: {last:?}"
        );
        d.turn(t0 + DEBOUNCE);
        let last = seen.lock().unwrap().last().unwrap().clone();
        assert!(!last.holding, "{last:?}");
    }

    #[test]
    fn off_mode_counts_nothing() {
        let ka = KeepAwake::new(&KeepAwakeConfig::off(), None);
        let _h = ka.hold(Work::Turn);
        let st = ka.status();
        assert_eq!(st.mode, KeepAwakeMode::Off);
        assert!(!st.holding);
        assert_eq!(st.work.total(), 0);
    }

    #[test]
    fn battery_is_read_from_sysfs() {
        let tmp = tempfile::Builder::new()
            .prefix("omabot-bat-")
            .tempdir()
            .unwrap();
        let dir = tmp.path().to_path_buf();
        let bat = dir.join("BAT0");
        let ac = dir.join("AC");
        std::fs::create_dir_all(&bat).unwrap();
        std::fs::create_dir_all(&ac).unwrap();
        std::fs::write(ac.join("type"), "Mains\n").unwrap();
        std::fs::write(bat.join("type"), "Battery\n").unwrap();
        std::fs::write(bat.join("capacity"), "9\n").unwrap();
        std::fs::write(bat.join("status"), "Charging\n").unwrap();
        assert_eq!(low_battery(&dir, 15), None, "cargando: da igual");
        std::fs::write(bat.join("status"), "Discharging\n").unwrap();
        assert!(low_battery(&dir, 15).unwrap().contains("9 %"));
        assert_eq!(low_battery(&dir, 0), None, "0: no se mira");
        assert_eq!(low_battery(&dir, 5), None);
        assert_eq!(low_battery(&dir.join("no-existe"), 15), None);
    }
}
