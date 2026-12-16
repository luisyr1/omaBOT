use super::*;
use crate::{EngineLandlock, LandlockPath, LaunchTemp, Turn};
use std::{
    cell::Cell,
    fs, io,
    os::unix::{
        fs::MetadataExt,
        net::{UnixListener, UnixStream},
    },
    sync::Arc,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[path = "../../../../../omabotd/tests/support/landlock_socket.rs"]
mod landlock_socket;

const CHECKS: [&str; 9] = [
    "socket",
    "motor",
    "descendientes",
    "normal",
    "forzada",
    "conserva",
    "grupo",
    "limpieza",
    "discos",
];
const ALLOWED: [&str; 3] = ["worktree", "datos/estado", "tmp"];
const DENIED: [&str; 4] = ["datos/otro-bot", "datos", "repo/.git", "casa"];
const FAKE: &str = "process::scope::tests::manual_landlock::fake_motor";

#[test]
#[ignore = "motor ficticio auxiliar"]
fn fake_motor() {
    let Some(depth) = std::env::var("PRUEBA_NIVEL")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
    else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("PRUEBA_RAIZ").unwrap());
    if std::env::var_os("PRUEBA_FORZADA").is_some() {
        // SAFETY: solo modifica la disposición de señal del motor ficticio.
        unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    }
    let marker = format!("nivel-{depth}");
    let allowed = ALLOWED.iter().fold(true, |valid, name| {
        let dir = match *name {
            "tmp" => PathBuf::from(std::env::var_os("TMPDIR").unwrap()),
            "worktree" => std::env::current_dir().unwrap(),
            _ => root.join(name),
        };
        fs::write(dir.join(&marker), b"ficticio").is_ok() && valid
    });
    let mut denied = true;
    for name in DENIED {
        denied &= fs::write(root.join(name).join(&marker), b"ficticio")
            .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
    }
    println!(
        "prueba {depth} {} {} {}",
        std::process::id(),
        landlock_socket::only_tools(&root),
        allowed && denied
    );
    let mut child = if depth < 2 {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--ignored", "--exact", FAKE, "--nocapture"]);
        child.env("PRUEBA_NIVEL", (depth + 1).to_string());
        Some(child.spawn().unwrap())
    } else {
        None
    };
    if depth == 0 {
        let mut line = String::new();
        io::stdin().read_line(&mut line).unwrap();
    } else if let Some(child) = &mut child {
        assert!(child.wait().unwrap().success());
    } else {
        std::thread::sleep(Duration::from_secs(30));
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Normal,
    Forced,
    Live,
    Unconfirmed,
    Group,
}

type Interrupted = tokio::sync::watch::Receiver<bool>;

struct Trial {
    sockets: bool,
    motor: bool,
    descendants: bool,
    cleanup: bool,
}

// Desde el intento de spawn, solo una prueba positiva permite borrar.
struct TrialDirs<'a> {
    dirs: Option<(tempfile::TempDir, tempfile::TempDir)>,
    scope: Option<String>,
    invocation: Option<String>,
    clean: &'a Cell<bool>,
}

impl TrialDirs<'_> {
    fn finish(&mut self, confirmed: bool) {
        if confirmed && let Some((data, worktree)) = self.dirs.take() {
            for dir in [worktree, data] {
                let path = dir.path().to_owned();
                if dir.close().is_err() {
                    self.clean.set(false);
                    println!(
                        "Aviso Landlock — no se pudo borrar {}; retíralo manualmente.",
                        path.display()
                    );
                }
            }
        }
    }
}

impl Drop for TrialDirs<'_> {
    fn drop(&mut self) {
        if let Some((data, worktree)) = self.dirs.take() {
            self.clean.set(false);
            let data = data.keep();
            let worktree = worktree.keep();
            if let Some(scope) = &self.scope {
                println!(
                    "Aviso Landlock — {}",
                    scope_notice(scope, self.invocation.as_deref())
                );
            }
            println!(
                "Aviso Landlock — carpetas conservadas: {} y {}.",
                data.display(),
                worktree.display()
            );
        }
    }
}

fn scope_notice(scope: &str, invocation: Option<&str>) -> String {
    let query =
        format!("Consulta systemctl --user show -p InvocationID -p ControlGroup -- {scope}.");
    if let Some(invocation) = invocation {
        format!(
            "{query} La marca acreditada de esta prueba es InvocationID={invocation}. Solo si coincide justo antes de parar, guarda ControlGroup y usa systemctl --user stop -- {scope}. Antes de borrar, comprueba que la parada fue correcta y que el cgroup original bajo /sys/fs/cgroup desapareció o que su fichero cgroup.events indica populated 0. Si no coincide o tienes dudas, no lo toques y avisa."
        )
    } else {
        format!(
            "{query} No se acreditó ninguna marca propia para este scope. Su nombre por sí solo no basta: no lo toques y avisa. No borres las carpetas."
        )
    }
}

#[test]
fn cleanup_notice_requires_the_exact_scope_and_its_mark() {
    let scope = "omabottest-ejemplo.scope";
    let mark = "0123456789abcdef0123456789abcdef";
    let query = format!("systemctl --user show -p InvocationID -p ControlGroup -- {scope}");
    let stop = format!("systemctl --user stop -- {scope}");
    let uncertain = scope_notice(scope, None);
    assert!(uncertain.contains(&query));
    assert!(uncertain.contains("no lo toques y avisa"));
    assert!(!uncertain.contains("systemctl --user stop"));
    let confirmed = scope_notice(scope, Some(mark));
    assert!(confirmed.find(&query).unwrap() < confirmed.find(&stop).unwrap());
    assert!(confirmed.contains(&format!("InvocationID={mark}. Solo si coincide")));
    assert!(confirmed.contains("populated 0"));
    assert!(confirmed.contains("no lo toques y avisa"));
    assert!(!confirmed.contains('*'));
}

#[test]
fn trial_dirs_require_positive_cleanup_confirmation() {
    let parent = tempfile::tempdir().unwrap();
    for (accredited, stopped, interrupted) in [
        (false, true, false),
        (true, false, false),
        (false, false, true),
        (true, true, false),
    ] {
        let confirmed = accredited && stopped && !interrupted;
        let clean = Cell::new(true);
        let data = tempfile::tempdir_in(parent.path()).unwrap();
        let worktree = tempfile::tempdir_in(parent.path()).unwrap();
        let paths = [data.path().to_owned(), worktree.path().to_owned()];
        let mut dirs = TrialDirs {
            dirs: Some((data, worktree)),
            scope: None,
            invocation: None,
            clean: &clean,
        };
        dirs.finish(confirmed);
        drop(dirs);
        assert_eq!(clean.get(), confirmed);
        assert!(paths.iter().all(|path| path.exists() != confirmed));
    }
}

async fn trial(
    systemd: Option<&Systemd>,
    launcher: &Path,
    other_fs: Option<&Path>,
    mode: Mode,
    mut interrupted: Interrupted,
    clean: &Cell<bool>,
) -> Option<Trial> {
    if *interrupted.borrow() {
        return None;
    }
    let dir = tempfile::Builder::new()
        .prefix("omabottest-")
        .tempdir_in("/tmp")
        .ok()?;
    let root = dir.path();
    for sub in ["datos/estado", "datos/otro-bot", "repo/.git", "casa"] {
        fs::create_dir_all(root.join(sub)).ok()?;
    }
    let worktree = tempfile::Builder::new()
        .prefix("omabottest-worktree-")
        .tempdir_in(other_fs.unwrap_or(root))
        .ok()?;
    // Los señuelos deben ser escribibles antes de aplicar la política.
    for sub in DENIED {
        fs::write(root.join(sub).join("control"), b"ficticio").ok()?;
    }
    let main = root.join("omabot.sock");
    let tools = root.join("omabot.sock.mcp");
    let (_main, _tools) = (
        UnixListener::bind(&main).ok()?,
        UnixListener::bind(&tools).ok()?,
    );
    // Control positivo sin confinar: ambos destinos son sockets que aceptan conexiones.
    for path in [&main, &tools] {
        UnixStream::connect(path).ok()?;
    }
    let meta = tools.symlink_metadata().ok()?;
    let temp = Arc::new(LaunchTemp::create_managed(&root.join("datos")).ok()?);
    let temp_path = temp.root().path().to_owned();
    let writable_dirs = [
        worktree.path().to_owned(),
        root.join("datos/estado"),
        temp_path.clone(),
    ]
    .iter()
    .map(|path| LandlockPath::open_directory(path))
    .collect::<Result<Vec<_>, _>>()
    .ok()?;
    let turn = Turn {
        landlock: Some(EngineLandlock {
            launcher: launcher.into(),
            tools_socket: LandlockPath::published_socket(tools, meta.dev(), meta.ino()),
            writable_dirs,
            launch_temp: Some(temp),
        }),
        ..Default::default()
    };
    let mut command = Command::new(std::env::current_exe().ok()?);
    let control_double = root.join("parada-simulada");
    if matches!(mode, Mode::Live) {
        crate::process::tests::write_script(&control_double, "#!/bin/sh\nexit 0\n");
    }
    command
        .env_clear()
        .env("PRUEBA_NIVEL", "0")
        .env("PRUEBA_RAIZ", root)
        .env("HOME", root.join("casa"))
        .current_dir(worktree.path())
        .args(["--ignored", "--exact", FAKE, "--nocapture"]);
    if matches!(mode, Mode::Forced) {
        command.env("PRUEBA_FORZADA", "1");
    }
    let (mut command, execution) = Execution::prepare_engine(command, &turn, true).await.ok()?;
    drop(turn);
    let mut pending_scope = if let Some(systemd) = systemd {
        let (wrapped, scope) = systemd.wrap(&command, &systemd.slice, true, false);
        if !free_unit(&systemd.ctl, &scope.unit).await {
            return None;
        }
        command = wrapped;
        Some(scope)
    } else {
        None
    };
    command
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut dirs = TrialDirs {
        dirs: Some((dir, worktree)),
        scope: pending_scope.as_ref().map(|scope| scope.unit.clone()),
        invocation: None,
        clean,
    };
    let (mut child, mut group) = execution.spawn(command).ok()?;
    let pgid = group.pgid;
    let mut input = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let mut results = [None; 3];
    let readiness = timeout(Duration::from_secs(8), async {
        let mut count = 0;
        while let Some(line) = lines.next_line().await? {
            if let Some((_, fields)) = line.split_once("prueba ")
                && let [depth, pid, socket, writes] =
                    fields.split_whitespace().collect::<Vec<_>>().as_slice()
                && let Some(result) = depth.parse::<usize>().ok().and_then(|i| results.get_mut(i))
                && let Ok(pid) = pid.parse::<u32>()
                && result.is_none()
            {
                *result = Some((pid, *socket == "true", *writes == "true"));
                count += 1;
                if count == results.len() {
                    return Ok::<_, io::Error>(true);
                }
            }
        }
        Ok(false)
    });
    let ready = tokio::select! {
        biased;
        _ = interrupted.changed() => false,
        result = readiness => result.is_ok_and(|r| r.unwrap_or(false)),
    };
    if let Some(mut scope) = pending_scope.take() {
        if let Some(pid) = child.id() {
            scope.observe(pid).await;
        }
        // No entregar a ProcessGroup un nombre no acreditado: su Drop lo pararía.
        if scope.observed.is_none() {
            group.disarm();
            return None;
        }
        dirs.invocation = unit_property(&scope.ctl, &scope.unit, "InvocationID")
            .await
            .filter(|id| {
                id.len() == 32
                    && id.bytes().all(|b| b.is_ascii_hexdigit())
                    && id.bytes().any(|b| b != b'0')
            });
        if !scope
            .observed
            .as_ref()
            .is_some_and(|dir| dir.verify().is_ok())
        {
            dirs.invocation = None;
            group.disarm();
            return None;
        }
        group.scope = Some(scope);
    }
    let observed = group.scope.as_mut().and_then(|scope| {
        if matches!(mode, Mode::Unconfirmed) {
            // Conserva una prueba independiente para limpiar el escenario, no para el lanzador.
            scope.observed.take()
        } else {
            scope.observed.clone()
        }
    });
    let populated = |dir: &LandlockPath| {
        fs::read_to_string(dir.path().join("cgroup.events"))
            .is_ok_and(|s| s.lines().any(|line| line == "populated 1"))
    };
    let in_scope = group
        .scope
        .as_ref()
        .zip(systemd)
        .is_some_and(|(scope, systemd)| {
            results.iter().all(|result| {
                result.is_some_and(|(pid, _, _)| {
                    fs::read(format!("/proc/{pid}/cgroup"))
                        .is_ok_and(|data| scope_in_slice(&data, &systemd.slice, &scope.unit))
                })
            })
        });
    let before = in_scope && temp_path.is_dir() && observed.as_ref().is_some_and(populated);
    // Solo el acuse de parada se simula. El cgroup y los nietos siguen siendo reales.
    let live_stop = if matches!(mode, Mode::Live) && ready && before {
        let scope = group.scope.as_mut()?;
        let ctl = std::mem::replace(&mut scope.ctl, control_double);
        Some(Scope {
            unit: scope.unit.clone(),
            ctl,
            cgroup_parent: scope.cgroup_parent.clone(),
            observed: scope.observed.clone(),
            _reservation: None,
        })
    } else {
        None
    };
    let exited = if matches!(mode, Mode::Forced | Mode::Group) || !ready {
        timeout(
            Duration::from_secs(8),
            group.terminate(&mut child, KILL_GRACE),
        )
        .await
        .is_ok()
            && child
                .try_wait()
                .ok()
                .flatten()
                .is_some_and(|s| !s.success())
    } else {
        let released = input.write_all(b"fin\n").await.is_ok();
        let status = timeout(Duration::from_secs(8), group.wait(&mut child)).await;
        drop(group);
        released && status.is_ok_and(|s| s.is_ok_and(|s| s.success()))
    };
    let empty = || {
        observed.as_ref().is_some_and(|dir| {
            (dir.verify().is_ok()
                && fs::read_to_string(dir.path().join("cgroup.events"))
                    .is_ok_and(|s| s.lines().any(|line| line == "populated 0")))
                || dir
                    .directory()
                    .and_then(std::fs::File::metadata)
                    .is_ok_and(|m| m.nlink() == 0)
        })
    };
    let cleanup = ready
        && exited
        && if matches!(mode, Mode::Live) {
            before && temp_path.is_dir() && observed.as_ref().is_some_and(populated)
        } else if matches!(mode, Mode::Unconfirmed) {
            before && temp_path.is_dir() && empty()
        } else {
            before && !temp_path.exists() && empty()
        };
    let live_reaped = if let Some(scope) = live_stop {
        let _ = scope.stop().await;
        scope.drained().await
    } else {
        true
    };
    let drained = if matches!(mode, Mode::Group) {
        if let Some(pgid) = pgid {
            timeout(Duration::from_secs(3), async {
                while crate::process::group_alive(pgid) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .is_ok()
        } else {
            false
        }
    } else {
        live_reaped && empty()
    };
    dirs.finish(drained && child.try_wait().is_ok_and(|status| status.is_some()));
    let tested = ready
        && (before
            || matches!(mode, Mode::Unconfirmed)
            || matches!(mode, Mode::Group) && drained && exited);
    Some(Trial {
        sockets: tested
            && results
                .iter()
                .all(|r| r.is_some_and(|(_, socket, _)| socket)),
        motor: tested && results[0].is_some_and(|(_, _, writes)| writes),
        descendants: tested
            && results[1..]
                .iter()
                .all(|r| r.is_some_and(|(_, _, writes)| writes)),
        cleanup: cleanup && drained,
    })
}

async fn free_unit(ctl: &Path, unit: &str) -> bool {
    let mut command = Command::new(ctl);
    command.kill_on_drop(true).args([
        "--user",
        "show",
        "--property=LoadState",
        "--value",
        "--",
        unit,
    ]);
    timeout(CONTROL_TIMEOUT, command.output())
        .await
        .is_ok_and(|r| r.is_ok_and(|o| o.stdout == b"not-found\n"))
}

async fn unit_property(ctl: &Path, unit: &str, property: &str) -> Option<String> {
    let mut command = Command::new(ctl);
    command.kill_on_drop(true).args([
        "--user",
        "show",
        "--property",
        property,
        "--value",
        "--",
        unit,
    ]);
    let out = timeout(CONTROL_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

struct ManualSlice {
    name: String,
    description: String,
}

impl ManualSlice {
    fn new() -> Self {
        let token = uuid::Uuid::now_v7().simple();
        Self {
            name: format!("omabottest{token}.slice"),
            description: format!("Prueba Landlock {token}"),
        }
    }

    async fn property(&self, ctl: &Path, property: &str) -> Option<String> {
        unit_property(ctl, &self.name, property).await
    }

    async fn start(&self, ctl: PathBuf) -> Option<Systemd> {
        let runner = executable("systemd-run")?;
        let bus = executable("busctl")?;
        let mut help = Command::new(&runner);
        help.kill_on_drop(true).arg("--help");
        let help = timeout(CONTROL_TIMEOUT, help.output()).await.ok()?.ok()?;
        if !help.status.success() {
            return None;
        }
        // A diferencia del slice compartido, nunca se readmite una unidad existente
        // ni se crean sus auxiliares de reserva en el directorio del gestor.
        bus_call(
            &bus,
            &[
                "call",
                DEST,
                MANAGER_PATH,
                MANAGER,
                "StartTransientUnit",
                "ssa(sv)a(sa(sv))",
                &self.name,
                "fail",
                "1",
                "Description",
                "s",
                &self.description,
                "0",
            ],
        )
        .await?;
        let cgroup_parent = timeout(CONTROL_TIMEOUT, async {
            loop {
                if self.property(&ctl, "Description").await.as_deref() == Some(&self.description)
                    && let Some(control_group) = self.property(&ctl, "ControlGroup").await
                    && let Ok(relative) = Path::new(&control_group).strip_prefix("/")
                    && relative
                        .file_name()
                        .is_some_and(|name| name == self.name.as_str())
                    && relative
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))
                    && let Ok(parent) =
                        LandlockPath::open_directory(&Path::new("/sys/fs/cgroup").join(relative))
                {
                    break parent;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .ok()?;
        Some(Systemd {
            runner,
            ctl,
            disable_expansion: String::from_utf8_lossy(&help.stdout)
                .contains("--expand-environment"),
            limits: Limits::default(),
            slice: self.name.clone(),
            cgroup_parent: Some(cgroup_parent),
        })
    }

    async fn stop(&self, systemd: &Systemd, confirmed: bool) -> bool {
        if !confirmed {
            return false;
        }
        if free_unit(&systemd.ctl, &self.name).await {
            return true;
        }
        let empty = systemd.cgroup_parent.as_ref().is_some_and(|parent| {
            parent.verify().is_ok()
                && fs::read_to_string(parent.path().join("cgroup.events"))
                    .is_ok_and(|events| events.lines().any(|line| line == "populated 0"))
        });
        if !empty
            || self.property(&systemd.ctl, "Description").await.as_deref()
                != Some(&self.description)
        {
            return false;
        }
        let mut stop = Command::new(&systemd.ctl);
        stop.kill_on_drop(true)
            .args(["--user", "stop", "--", &self.name]);
        if !timeout(CONTROL_TIMEOUT, stop.output())
            .await
            .is_ok_and(|out| out.is_ok_and(|out| out.status.success()))
        {
            return false;
        }
        timeout(CONTROL_TIMEOUT, async {
            while !free_unit(&systemd.ctl, &self.name).await {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .is_ok()
    }

    fn warn(&self) {
        println!(
            "Aviso Landlock — no se confirmó la retirada de {}. Usa systemctl --user status {} y luego systemctl --user stop -- {} solo si su descripción es «{}» y no queda trabajo ajeno.",
            self.name, self.name, self.name, self.description
        );
    }
}

#[test]
fn private_slices_get_distinct_names_even_when_allocated_together() {
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(ManualSlice::new);
        let b = s.spawn(ManualSlice::new);
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_ne!(a.name, b.name);
    assert_ne!(a.description, b.description);
}

type Results = [Option<(bool, &'static str)>; CHECKS.len()];

fn write_results(mut out: impl io::Write, results: Results, reason: &str) -> io::Result<()> {
    for (name, check) in CHECKS.into_iter().zip(results) {
        let (label, detail) = match check {
            Some((true, detail)) => ("bien", detail),
            Some((false, detail)) => ("mal", detail),
            None => ("no-comprobado", reason),
        };
        writeln!(out, "{name}|{label}|{detail}")?;
    }
    out.flush()
}

#[test]
fn manual_landlock_writes_exactly_one_record_per_check() {
    let mut out = Vec::new();
    write_results(&mut out, [None; CHECKS.len()], "prueba simulada").unwrap();
    let records = String::from_utf8(out).unwrap();
    assert_eq!(records.lines().count(), CHECKS.len());
    for (record, id) in records.lines().zip(CHECKS) {
        assert_eq!(record, format!("{id}|no-comprobado|prueba simulada"));
    }
}

#[tokio::test]
#[ignore = "prueba manual con sockets reales y gestor de usuario"]
async fn manual_landlock() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut int = signal(SignalKind::interrupt()).unwrap();
    let mut term = signal(SignalKind::terminate()).unwrap();
    let (notify, interrupted) = tokio::sync::watch::channel(false);
    let watcher = tokio::spawn(async move {
        tokio::select! {
            _ = int.recv() => {},
            _ = term.recv() => {},
        }
        let _ = notify.send(true);
    });
    let mut results = [None; CHECKS.len()];
    let reason = run_manual(&mut results, interrupted.clone()).await;
    let stopped = *interrupted.borrow();
    watcher.abort();
    if stopped && results[7].is_some_and(|(passed, _)| passed) {
        results[7] = None;
    }
    if let Some(path) = std::env::var_os("PRUEBA_LANDLOCK_RESULTADOS") {
        let out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        write_results(
            out,
            results,
            if stopped {
                "prueba interrumpida"
            } else {
                reason
            },
        )
        .unwrap();
    }
}

async fn run_manual(results: &mut Results, interrupted: Interrupted) -> &'static str {
    let Some(launcher) = std::env::var_os("PRUEBA_LANDLOCK_LANZADOR").map(PathBuf::from) else {
        return "ejecuta la orden documentada";
    };
    // SAFETY: consulta de ABI, sin atributos.
    let abi = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0_usize, 0_usize, 1_u32) };
    if abi < 9 {
        return "se requiere Landlock ABI 9 o superior";
    }
    let capture = LogCapture::default();
    let log = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || log.clone())
        .finish();
    let _logs = tracing::subscriber::set_default(subscriber);
    let Some(ctl) = executable("systemctl") else {
        return "no se encontró systemctl";
    };
    let private = ManualSlice::new();
    if !free_unit(&ctl, &private.name).await {
        return "el gestor de usuario no está disponible o el nombre no es exclusivo";
    }
    let Some(active) = std::env::var_os("PRUEBA_LANDLOCK_ACTIVA") else {
        return "ejecuta la orden documentada";
    };
    if fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&active)
        .is_err()
    {
        return "no se pudo reservar el indicador de actividad";
    }
    let Some(systemd) = private.start(ctl).await else {
        private.warn();
        return "no se pudo crear el scope privado de prueba";
    };
    let clean = Cell::new(true);
    let reason = run_cases(results, interrupted, &systemd, &launcher, &capture, &clean).await;
    let removed = private.stop(&systemd, clean.get()).await;
    if !removed {
        private.warn();
    }
    let removed = removed && fs::remove_file(active).is_ok();
    results[7] = Some(if removed {
        (true, "no quedan unidades ni carpetas pendientes")
    } else {
        (
            false,
            "quedaron recursos sin confirmar; consulta los avisos",
        )
    });
    reason
}

async fn run_cases(
    results: &mut Results,
    interrupted: Interrupted,
    systemd: &Systemd,
    launcher: &Path,
    capture: &LogCapture,
    clean: &Cell<bool>,
) -> &'static str {
    let Some(normal) = trial(
        Some(systemd),
        launcher,
        None,
        Mode::Normal,
        interrupted.clone(),
        clean,
    )
    .await
    else {
        return "no se pudo preparar el motor ficticio o los sockets Unix";
    };
    let yes = |passed, detail| Some((passed, detail));
    results[0] = yes(
        normal.sockets,
        "conexión a .mcp y rechazo del socket principal",
    );
    results[1] = yes(normal.motor, "raíces permitidas y rutas ficticias ajenas");
    results[2] = yes(normal.descendants, "mismas reglas en dos generaciones");
    results[3] = yes(
        normal.cleanup,
        "temporal presente durante el turno y retirado tras vaciar el scope",
    );
    if let Some(forced) = trial(
        Some(systemd),
        launcher,
        None,
        Mode::Forced,
        interrupted.clone(),
        clean,
    )
    .await
    {
        results[4] = yes(
            forced.cleanup,
            "cancelación del scope y retirada del temporal",
        );
    }
    capture.0.lock().unwrap().clear();
    let live = trial(
        Some(systemd),
        launcher,
        None,
        Mode::Live,
        interrupted.clone(),
        clean,
    )
    .await;
    if let Some(unconfirmed) = trial(
        Some(systemd),
        launcher,
        None,
        Mode::Unconfirmed,
        interrupted.clone(),
        clean,
    )
    .await
    {
        let log = capture.0.lock().unwrap();
        let logged = String::from_utf8_lossy(&log)
            .matches("se conserva el temporal del motor")
            .count()
            == 2;
        results[5] = yes(
            live.is_some_and(|run| run.cleanup) && unconfirmed.cleanup && logged,
            "con un descendiente vivo o sin acreditar el scope, se comprueban la conservación y el registro",
        );
    }
    if let Some(group) = trial(
        None,
        launcher,
        None,
        Mode::Group,
        interrupted.clone(),
        clean,
    )
    .await
    {
        results[6] = yes(
            group.motor && group.descendants,
            "mismas reglas de escritura en un grupo de procesos",
        );
    }
    let other = Path::new("/dev/shm");
    let distinct = fs::metadata("/tmp")
        .ok()
        .zip(fs::metadata(other).ok())
        .is_some_and(|(a, b)| a.dev() != b.dev());
    if distinct {
        results[8] = match trial(
            Some(systemd),
            launcher,
            Some(other),
            Mode::Normal,
            interrupted,
            clean,
        )
        .await
        {
            Some(split) => yes(
                split.motor && split.descendants && split.sockets && split.cleanup,
                "datos en /tmp y worktree en un segundo dispositivo",
            ),
            None => yes(
                false,
                "segundo dispositivo detectado, pero la prueba no pudo ejecutarse",
            ),
        };
    }
    if !distinct {
        "no hay un segundo dispositivo de prueba en /dev/shm"
    } else {
        "no se pudo preparar o ejecutar la comprobación"
    }
}

#[derive(Clone, Default)]
struct LogCapture(Arc<std::sync::Mutex<Vec<u8>>>);

impl io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
