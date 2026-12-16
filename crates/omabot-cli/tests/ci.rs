//! CLI real contra un daemon aislado, sin motores ni cuentas reales.

#[cfg(target_os = "linux")]
use std::io::{self, Read, Seek, Write};
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::Child;
use std::process::{Output, Stdio};
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::Instant;

use omabot_proto::{
    Bot, BotSpec, CAP_COORDINATION, ClientMessage, PROTOCOL_VERSION, Reply, Request, Routine,
    ServerMessage, to_line,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;

#[path = "mvp/cases.rs"]
mod mvp;
#[path = "support/daemon.rs"]
mod test_daemon;
use mvp::{case_mvp_bots, case_mvp_tasks};

const LIMIT: Duration = Duration::from_secs(20);
#[cfg(target_os = "linux")]
const SLOW: Duration = Duration::from_secs(2);
#[cfg(target_os = "linux")]
const CHILD_CASE: &str = "OMABOT_CI_TEST_CHILD";
#[cfg(target_os = "linux")]
const PHASE_MARKER: &str = "fase-ci ";
#[cfg(target_os = "linux")]
const COMPLETION: &str = "caso-completado";
#[cfg(target_os = "linux")]
const READY: &str = "caso-listo";
#[cfg(target_os = "linux")]
const CLEANUP: Duration = Duration::from_millis(500);

#[cfg(target_os = "linux")]
struct Phase(&'static str, Instant);
#[cfg(not(target_os = "linux"))]
struct Phase;

#[cfg(target_os = "linux")]
impl Phase {
    fn start(name: &'static str) -> Self {
        eprintln!("{PHASE_MARKER}inicio {name}");
        Self(name, Instant::now())
    }
}

#[cfg(not(target_os = "linux"))]
impl Phase {
    fn start(_: &'static str) -> Self {
        Self
    }
}

#[cfg(target_os = "linux")]
impl Drop for Phase {
    fn drop(&mut self) {
        eprintln!(
            "{PHASE_MARKER}fin {} {} ms",
            self.0,
            self.1.elapsed().as_millis()
        );
    }
}

#[cfg(target_os = "linux")]
fn poll_until(deadline: Instant, mut ready: impl FnMut() -> io::Result<bool>) -> io::Result<bool> {
    loop {
        if ready()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(target_os = "linux")]
fn signal_group(group: i32) -> io::Result<()> {
    // SAFETY: el llamador aún posee el hijo sin recoger y este es líder del grupo.
    if unsafe { libc::kill(-group, libc::SIGKILL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}

#[cfg(target_os = "linux")]
fn leader_status(pid: i32) -> io::Result<Option<bool>> {
    // SAFETY: siginfo_t se inicializa a cero para WNOHANG y waitid escribe en
    // un puntero válido. WNOWAIT observa la salida sin liberar el PID.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) == 0 {
            let exited = info.si_pid() != 0;
            Ok(exited.then(|| info.si_code == libc::CLD_EXITED && info.si_status() == 0))
        } else {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                Ok(None)
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn live_descendants(group: i32) -> io::Result<bool> {
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if pid == group {
            continue;
        }
        let stat = match std::fs::read(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ESRCH) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        // El nombre puede contener espacios y paréntesis. Después del último
        // paréntesis vienen el estado, el padre y el grupo.
        let stat = String::from_utf8_lossy(&stat);
        let mut fields = stat
            .rsplit_once(')')
            .map(|(_, rest)| rest.split_whitespace())
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        let state = fields.next();
        let pgrp = fields
            .nth(1)
            .and_then(|field| field.parse::<i32>().ok())
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        if pgrp == group && !matches!(state, Some("Z" | "X" | "x")) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
struct End {
    leader_ok: Option<bool>,
    timed_out: bool,
    awaiting_ready: bool,
    leaked: bool,
    cleanup_failed: bool,
    elapsed: Duration,
}

#[cfg(target_os = "linux")]
enum Budget {
    Total(Duration),
    Split { startup: Duration, case: Duration },
}

#[cfg(target_os = "linux")]
impl From<Duration> for Budget {
    fn from(total: Duration) -> Self {
        Self::Total(total)
    }
}

#[cfg(target_os = "linux")]
fn signal_ready() {
    // Marca atómica en el directorio privado que el supervisor asigna al hijo.
    std::fs::create_dir(READY).unwrap();
}

#[cfg(target_os = "linux")]
fn finish_child(child: &mut Child, started: Instant, budget: Budget, ready: PathBuf) -> End {
    let group = i32::try_from(child.id()).unwrap();
    let mut leader_ok = None;
    let mut exited = || {
        leader_ok = leader_status(group)?;
        Ok(leader_ok.is_some())
    };
    let mut awaiting_ready = false;
    let observed = match budget {
        Budget::Total(total) => poll_until(started + total, exited),
        Budget::Split { startup, case } => {
            awaiting_ready = true;
            let prepared = poll_until(started + startup, || {
                let done = exited()?;
                awaiting_ready = !ready.is_dir();
                Ok(done || !awaiting_ready)
            });
            if matches!(prepared, Ok(true)) && !awaiting_ready {
                poll_until(Instant::now() + case, exited)
            } else {
                prepared
            }
        }
    };
    let mut end = End {
        leader_ok,
        timed_out: matches!(observed, Ok(false)),
        awaiting_ready,
        leaked: false,
        cleanup_failed: true,
        elapsed: started.elapsed(),
    };
    // Si waitid no confirma que aún poseemos el líder, no se puede señalizar.
    let Ok(exited) = observed else {
        return end;
    };
    // Señala aun si la prueba terminó bien: puede haber salido antes que sus CLI.
    // No recojas al líder hasta confirmar que ningún miembro puede seguir escribiendo.
    let leaked = if exited {
        live_descendants(group)
    } else {
        Ok(false)
    };
    end.leaked = matches!(leaked, Ok(true));
    if signal_group(group).is_ok()
        && matches!(
            poll_until(Instant::now() + CLEANUP, || {
                Ok(leader_status(group)?.is_some() && !live_descendants(group)?)
            }),
            Ok(true)
        )
        && matches!(child.try_wait(), Ok(Some(_)))
    {
        end.cleanup_failed = leaked.is_err();
    }
    end
}

#[cfg(target_os = "linux")]
struct ChildRun {
    ok: bool,
    confirmed: bool,
    end: End,
    phases: String,
}

#[cfg(target_os = "linux")]
fn run_child(name: &str, budget: impl Into<Budget>) -> ChildRun {
    // El supervisor posee el temporal: lo recoge incluso si el hijo no puede
    // ejecutar sus destructores. /tmp también evita sockets demasiado largos.
    let dir = tempfile::Builder::new()
        .prefix("omaci-supervisor-")
        .tempdir_in("/tmp")
        .unwrap();
    let mut trace = tempfile::tempfile_in(dir.path()).unwrap();
    let started = Instant::now();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env_clear()
        .env(CHILD_CASE, name)
        .env("HOME", dir.path())
        .env("TMPDIR", dir.path())
        .env("XDG_CONFIG_HOME", dir.path().join("config"))
        .env("XDG_DATA_HOME", dir.path().join("data"))
        .env("XDG_STATE_HOME", dir.path().join("state"))
        .env("XDG_RUNTIME_DIR", dir.path().join("runtime"))
        .current_dir(dir.path())
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::from(trace.try_clone().unwrap()))
        .spawn()
        .unwrap();
    let end = finish_child(&mut child, started, budget.into(), dir.path().join(READY));
    let path = dir.path().to_owned();
    if end.cleanup_failed {
        let _retained = dir.keep();
    }
    let confirmed =
        std::fs::read(path.join(COMPLETION)).is_ok_and(|bytes| bytes == name.as_bytes());
    trace.rewind().unwrap();
    let mut data = Vec::new();
    trace.take(64 * 1024).read_to_end(&mut data).unwrap();
    let phases = String::from_utf8_lossy(&data)
        .lines()
        .filter(|line| line.starts_with(PHASE_MARKER))
        .collect::<Vec<_>>()
        .join("\n");
    ChildRun {
        ok: end.leader_ok == Some(true)
            && !end.awaiting_ready
            && confirmed
            && !end.leaked
            && !end.cleanup_failed,
        confirmed,
        end,
        phases,
    }
}

#[cfg(target_os = "linux")]
fn failure_diagnostic(end: &End, confirmed: bool, phases: &str) -> String {
    let original = if end.timed_out && end.awaiting_ready {
        "se agotó el plazo de arranque"
    } else if end.timed_out {
        "se agotó el plazo del proceso de prueba"
    } else if end.leader_ok == Some(false) {
        "falló el proceso de prueba"
    } else if end.leaked {
        "el líder salió dejando descendientes vivos"
    } else if end.leader_ok.is_none() {
        "no se pudo observar la salida del líder"
    } else if end.awaiting_ready {
        "el proceso terminó sin señalar disponibilidad"
    } else if !confirmed {
        "el proceso no confirmó que terminó el caso"
    } else {
        "el caso terminó correctamente"
    };
    let cleanup = if end.cleanup_failed {
        "\nLimpieza: no se pudo confirmar la salida del grupo; se conserva el temporal"
    } else {
        ""
    };
    format!(
        "{original} ({} ms)\n{phases}{cleanup}",
        end.elapsed.as_millis()
    )
}

#[cfg(target_os = "linux")]
fn supervised(name: &str, budget: impl Into<Budget>, case: impl Future<Output = ()>) {
    if std::env::var(CHILD_CASE).as_deref() == Ok(name) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(case);
        {
            let _phase = Phase::start("cierre runtime");
            drop(runtime);
        }
        std::fs::write(COMPLETION, name).unwrap();
        return;
    }
    let ChildRun {
        ok,
        confirmed,
        end,
        phases,
    } = run_child(name, budget);
    if ok && end.elapsed >= SLOW {
        // Escribe fuera de la captura de libtest: una prueba lenta puede pasar.
        let _ = writeln!(
            std::io::stderr(),
            "{name}: {} ms\n{phases}",
            end.elapsed.as_millis()
        );
    }
    assert!(
        ok,
        "{name}: {}",
        failure_diagnostic(&end, confirmed, &phases)
    );
}

macro_rules! cases {
    ($($name:ident => $body:ident, $limit:expr;)*) => {$(
        #[cfg(target_os = "linux")]
        #[test]
        fn $name() {
            supervised(stringify!($name), $limit, $body());
        }
        #[cfg(not(target_os = "linux"))]
        #[tokio::test]
        async fn $name() {
            $body().await;
        }
    )*};
}

cases! {
    run_streams_real_events_and_finishes => case_streams, LIMIT;
    run_reports_a_failed_turn => case_failed_turn, LIMIT;
    run_timeout_does_not_cancel_or_merge_waiting_messages => case_run_timeout,
        Budget::Split { startup: LIMIT, case: Duration::from_secs(9) };
    run_deadline_includes_the_handshake => case_handshake, LIMIT;
    run_reports_explicit_cancellation => case_cancellation, LIMIT;
    team_plans_before_writing_and_reconciles_exact_capabilities => case_team, LIMIT;
    invalid_team_is_rejected_before_updating_any_bot => case_invalid_team, LIMIT;
    receipts_cli_exports_and_detects_tampering => case_receipts, LIMIT;
    audit_cli_filters_pages_and_shows_only_safe_metadata => case_audit, LIMIT;
    mvp_bots_create_uses_app_validation_and_no_capabilities => case_mvp_bots, LIMIT;
    mvp_tasks_json_status_and_merge_rejection => case_mvp_tasks, LIMIT;
}

// Fuera de `cases!`: sin proceso hijo escribiría en el estado de quien lanza las pruebas.
#[cfg(target_os = "linux")]
#[test]
fn mvp_logs_reads_what_the_daemon_wrote() {
    supervised(
        "mvp_logs_reads_what_the_daemon_wrote",
        LIMIT,
        mvp::case_mvp_logs(),
    );
}

#[cfg(target_os = "linux")]
#[test]
fn watchdog_stops_synchronous_work() {
    let name = "watchdog_stops_synchronous_work";
    if std::env::var(CHILD_CASE).as_deref() == Ok(name) {
        let _phase = Phase::start("arranque simulado");
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    let result = run_child(
        name,
        Budget::Split {
            startup: Duration::from_secs(2),
            case: Duration::from_secs(9),
        },
    );
    assert!(result.end.timed_out && result.phases.contains("inicio arranque simulado"));
    assert!(result.end.awaiting_ready && !result.end.cleanup_failed);
    assert!(result.end.elapsed < Duration::from_secs(9));
}

#[cfg(target_os = "linux")]
#[test]
fn watchdog_allows_startup_longer_than_the_case_budget() {
    let name = "watchdog_allows_startup_longer_than_the_case_budget";
    let budget = Budget::Split {
        startup: Duration::from_secs(6),
        case: Duration::from_secs(1),
    };
    if std::env::var(CHILD_CASE).as_deref() == Ok(name) {
        supervised(name, budget, async {
            std::thread::sleep(Duration::from_millis(1200));
            signal_ready();
        });
        return;
    }
    let result = run_child(name, budget);
    assert!(
        result.ok,
        "{}",
        failure_diagnostic(&result.end, result.confirmed, &result.phases)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn watchdog_stops_a_blocked_case_after_readiness() {
    let name = "watchdog_stops_a_blocked_case_after_readiness";
    if std::env::var(CHILD_CASE).as_deref() == Ok(name) {
        signal_ready();
        let _phase = Phase::start("espera simulada");
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    let result = run_child(
        name,
        Budget::Split {
            startup: Duration::from_secs(9),
            case: Duration::from_secs(1),
        },
    );
    assert!(result.end.timed_out && result.phases.contains("inicio espera simulada"));
    assert!(!result.end.awaiting_ready && !result.end.cleanup_failed);
    assert!(result.end.elapsed < Duration::from_secs(9));
}

#[cfg(target_os = "linux")]
#[test]
fn watchdog_stops_blocking_runtime_shutdown() {
    let name = "watchdog_stops_blocking_runtime_shutdown";
    if std::env::var(CHILD_CASE).as_deref() == Ok(name) {
        supervised(name, LIMIT, async {
            let (started, ready) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                std::thread::sleep(Duration::from_secs(30));
            });
            ready.await.unwrap();
        });
        return;
    }
    let result = run_child(name, Duration::from_secs(2));
    assert!(result.end.timed_out && result.phases.contains("inicio cierre runtime"));
}

#[cfg(target_os = "linux")]
#[test]
fn watchdog_rejects_an_unknown_case() {
    let result = run_child("caso_que_no_existe", Duration::from_secs(2));
    assert_eq!(result.end.leader_ok, Some(true));
    assert!(!result.confirmed && !result.ok && !result.end.timed_out);
}

#[cfg(target_os = "linux")]
#[test]
fn watchdog_reports_the_initial_timeout_and_a_cleanup_failure() {
    let end = End {
        leader_ok: None,
        timed_out: true,
        awaiting_ready: false,
        leaked: false,
        cleanup_failed: true,
        elapsed: Duration::from_secs(2),
    };
    let phases = "fase-ci inicio cierre runtime";
    let message = failure_diagnostic(&end, false, phases);
    assert!(message.starts_with("se agotó el plazo del proceso de prueba"));
    assert!(message.contains(phases));
    assert!(message.contains("\nLimpieza: no se pudo confirmar la salida del grupo"));
}

#[cfg(target_os = "linux")]
#[test]
#[allow(
    clippy::zombie_processes,
    reason = "la prueba simula que el líder abandona a su hijo"
)]
fn watchdog_cleans_descendants_when_the_leader_exits_first() {
    let name = "watchdog_cleans_descendants_when_the_leader_exits_first";
    match std::env::var(CHILD_CASE).as_deref() {
        Ok("descendiente-simulado") => std::thread::sleep(Duration::from_secs(30)),
        Ok(case) if case == name => {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env(CHILD_CASE, "descendiente-simulado")
                .spawn()
                .unwrap();
            std::fs::write(COMPLETION, name).unwrap();
        }
        _ => {
            let result = run_child(name, Duration::from_secs(2));
            assert_eq!(result.end.leader_ok, Some(true));
            assert!(result.confirmed && !result.end.cleanup_failed);
            assert!(result.end.leaked && !result.ok && !result.end.timed_out);
        }
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    socket: PathBuf,
    serving: tokio::task::JoinHandle<()>,
}

impl Fixture {
    fn new() -> Self {
        let _phase = Phase::start("arranque Daemon::bind");
        let dir = tempfile::Builder::new().prefix("omaci-").tempdir().unwrap();
        let socket = dir.path().join("run/d.sock");
        let daemon = test_daemon::bind_fake(dir.path(), socket.clone());
        let serving = tokio::spawn(async move {
            daemon.serve(std::future::pending()).await.unwrap();
        });
        Self {
            dir,
            socket,
            serving,
        }
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_omabot"));
        cmd.args(args)
            .env("OMABOT_SOCKET", &self.socket)
            .kill_on_drop(true);
        cmd
    }

    async fn output(&self, args: &[&str]) -> Output {
        let _phase = Phase::start("petición CLI");
        tokio::time::timeout(LIMIT, self.cli(args).output())
            .await
            .unwrap()
            .unwrap()
    }

    async fn request(&self, req: Request) -> Reply {
        let _phase = Phase::start("petición socket");
        async fn exchange(socket: &mut BufReader<UnixStream>, id: u64, req: Request) -> Reply {
            socket
                .get_mut()
                .write_all(to_line(&ClientMessage { id, req }).as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            match serde_json::from_str(&line).unwrap() {
                ServerMessage::Reply { id: rid, reply } if rid == id => reply,
                other => panic!("respuesta inesperada: {other:?}"),
            }
        }
        tokio::time::timeout(LIMIT, async {
            let mut socket = BufReader::new(UnixStream::connect(&self.socket).await.unwrap());
            assert!(matches!(
                exchange(
                    &mut socket,
                    1,
                    Request::Hello {
                        protocol_version: PROTOCOL_VERSION,
                        client: "prueba-ci".into(),
                        client_version: None,
                    }
                )
                .await,
                Reply::Hello { .. }
            ));
            exchange(&mut socket, 2, req).await
        })
        .await
        .unwrap()
    }

    async fn bots(&self) -> Vec<Bot> {
        match self.request(Request::ListBots).await {
            Reply::Bots { bots } => bots,
            other => panic!("respuesta inesperada: {other:?}"),
        }
    }

    async fn routines(&self) -> Vec<Routine> {
        match self.request(Request::ListRoutines { bot_id: None }).await {
            Reply::Routines { routines } => routines,
            other => panic!("respuesta inesperada: {other:?}"),
        }
    }

    async fn add_bot(&self, name: &str, caps: &[&str]) -> Bot {
        let mut spec = BotSpec::new(name);
        spec.skip_welcome = true;
        spec.capabilities = caps.iter().map(|cap| (*cap).into()).collect();
        match self.request(Request::CreateBot(spec)).await {
            Reply::Bot { bot } => bot,
            other => panic!("respuesta inesperada: {other:?}"),
        }
    }

    fn manifest(&self, contents: &str) -> PathBuf {
        let path = self.dir.path().join("equipo.toml");
        std::fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _phase = Phase::start("solicitud de cierre daemon");
        self.serving.abort();
    }
}

fn code(out: &Output, expected: i32) {
    assert_eq!(
        out.status.code(),
        Some(expected),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn jsonl(bytes: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

async fn case_streams() {
    let f = Fixture::new();
    let bot = f.add_bot("Agenda", &[]).await;
    let out = f
        .output(&[
            "run",
            &bot.id.to_string(),
            "/say Hola equipo",
            "--wait",
            "--json",
        ])
        .await;
    code(&out, 0);
    assert!(out.stderr.is_empty());
    let events = jsonl(&out.stdout);
    assert_eq!(events[0]["type"], "run_started");
    let id = &events[0]["turn_id"];
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "message_delta" && &e["message_id"] == id)
    );
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "message_done" && e["text"] == "Hola equipo")
    );
    let done = events.last().unwrap();
    assert_eq!(done["type"], "run_finished");
    assert_eq!(done["status"], "done");
    assert_eq!(done["outcome"]["succeeded"], 1);
    // Las frases de control del chat son texto literal cuando se envían a run.
    code(
        &f.output(&["run", "agenda", "parar todo", "--wait"]).await,
        0,
    );
    assert!(matches!(
        f.request(Request::Status).await,
        Reply::Status {
            scheduler_paused_since_ms: None,
            ..
        }
    ));
}

async fn case_failed_turn() {
    let f = Fixture::new();
    f.add_bot("Agenda", &[]).await;
    let out = f
        .output(&["run", "Agenda", "/fail prueba", "--wait", "--json"])
        .await;
    code(&out, 2);
    let events = jsonl(&out.stdout);
    assert!(events.iter().any(|e| e["type"] == "error"));
    assert_eq!(events.last().unwrap()["status"], "failed");
    assert_eq!(events.last().unwrap()["outcome"]["failed"], 1);
}

async fn case_run_timeout() {
    let f = Fixture::new();
    let bot = f.add_bot("Agenda", &[]).await;
    // Crear el bot confirma que el daemon ya atiende peticiones por el socket.
    #[cfg(target_os = "linux")]
    signal_ready();
    let _phase = Phase::start("espera de mensajes");
    let first = f
        .output(&[
            "run",
            "Agenda",
            "/espera-sordo 3",
            "--wait",
            "--json",
            "--timeout",
            "1",
        ])
        .await;
    code(&first, 124);
    let events = jsonl(&first.stdout);
    assert_eq!(events.last().unwrap()["status"], "timeout");
    let next = f
        .output(&[
            "run",
            "Agenda",
            "/say Siguiente",
            "--wait",
            "--json",
            "--timeout",
            "10",
        ])
        .await;
    code(&next, 0);
    let next_events = jsonl(&next.stdout);
    assert_eq!(next_events[0]["type"], "run_started");
    assert_ne!(events[0]["turn_id"], next_events[0]["turn_id"]);
    let distinct_response = next_events
        .iter()
        .any(|event| event["type"] == "message_done" && event["text"] == "Siguiente");
    assert!(distinct_response);
    let reply = f
        .request(Request::ListMessages {
            channel: bot.channel_id.unwrap().to_string(),
            limit: None,
        })
        .await;
    let Reply::Messages { messages, .. } = reply else {
        panic!("{reply:?}");
    };
    let first_turn = events[0]["turn_id"].as_str().unwrap();
    assert!(
        messages
            .iter()
            .any(|m| m.id.to_string() == first_turn && !m.text.contains("cancel"))
    );
}

async fn case_handshake() {
    let _phase = Phase::start("petición handshake");
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_omabot"));
    cli.args([
        "run",
        "Agenda",
        "hola",
        "--wait",
        "--json",
        "--timeout",
        "1",
    ])
    .env("OMABOT_SOCKET", &socket)
    .kill_on_drop(true);
    let serve = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut lines = BufReader::new(stream).lines();
        assert!(
            lines
                .next_line()
                .await
                .unwrap()
                .unwrap()
                .contains("\"hello\"")
        );
        // No se responde a hello; el cliente debe cerrar por su propio plazo.
        assert!(lines.next_line().await.unwrap().is_none());
    };
    let (_, out) = tokio::time::timeout(LIMIT, async { tokio::join!(serve, cli.output()) })
        .await
        .unwrap();
    let out = out.unwrap();
    code(&out, 124);
    assert_eq!(
        jsonl(&out.stdout),
        [json!({"type": "run_finished", "status": "timeout"})]
    );
}

async fn case_cancellation() {
    let f = Fixture::new();
    let _phase = Phase::start("petición CLI cancelación");
    f.add_bot("Agenda", &[]).await;
    let mut child = f
        .cli(&["run", "Agenda", "/espera-sordo 30", "--wait", "--json"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let start: Value = serde_json::from_str(
        &tokio::time::timeout(LIMIT, lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(start["turn_id"].is_string());
    let cancelled = f.output(&["cancel", "Agenda"]).await;
    code(&cancelled, 0);
    assert!(String::from_utf8_lossy(&cancelled.stdout).contains("1 turno cancelado"));
    let rest = tokio::time::timeout(LIMIT, async {
        let mut values = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            values.push(serde_json::from_str::<Value>(&line).unwrap());
        }
        values
    })
    .await
    .unwrap();
    assert_eq!(rest.last().unwrap()["status"], "cancelled");
    assert_eq!(
        tokio::time::timeout(LIMIT, child.wait())
            .await
            .unwrap()
            .unwrap()
            .code(),
        Some(3)
    );
}

async fn case_team() {
    let f = Fixture::new();
    let other = f.add_bot("Intacto", &[CAP_COORDINATION]).await;
    let manifest = f.manifest(
        r#"
[[bots]]
name = "Agenda"
role = "developer"
engine = "fake"
capabilities = ["omabot_ping"]

[[bots.routines]]
name = "Recordatorio"
instruction = "Prepara el parte."
trigger = { kind = "cron", expr = "0 9 * * *", tz = "Europe/Madrid" }
"#,
    );
    let path = manifest.to_str().unwrap();
    let before = f.bots().await;
    code(&f.output(&["team", "apply", path, "--check"]).await, 4);
    let preview = f.output(&["team", "apply", path, "--dry-run"]).await;
    code(&preview, 0);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Agenda / omabot_ping"));
    code(&f.output(&["team", "apply", path]).await, 5);
    assert_eq!(f.bots().await, before);
    assert!(f.routines().await.is_empty());

    code(
        &f.output(&["team", "apply", path, "--allow-capabilities"])
            .await,
        0,
    );
    let bots = f.bots().await;
    let bot = bots.iter().find(|b| b.name == "Agenda").unwrap();
    assert_eq!(bot.capabilities, ["omabot_ping"]);
    assert_eq!(bot.engine, "fake");
    assert_eq!(bot.template.as_deref(), Some("developer"));
    assert!(bot.instructions.is_some());
    let routines = f.routines().await;
    assert_eq!(routines.len(), 1);
    assert_eq!(routines[0].bot_id, bot.id);
    assert!(!routines[0].enabled);
    code(&f.output(&["team", "apply", path, "--check"]).await, 0);
    code(&f.output(&["team", "apply", path]).await, 0);
    assert_eq!(f.bots().await, bots);
    assert_eq!(f.routines().await, routines);

    f.manifest("[[bots]]\nname = \"Agenda\"\nengine = \"default\"\n");
    code(&f.output(&["team", "apply", path]).await, 0);
    let bots = f.bots().await;
    assert!(bots.contains(&other));
    let updated = bots.iter().find(|b| b.id == bot.id).unwrap();
    assert_eq!(updated.engine, "default");
    assert!(updated.capabilities.is_empty());
    assert_eq!(f.routines().await, routines);
}

async fn case_invalid_team() {
    let f = Fixture::new();
    let before = f.bots().await;
    let manifest = f.manifest(
        r#"
[[bots]]
name = "Agenda"
[[bots]]
name = "Otra"
[[bots.routines]]
name = "Inválida"
instruction = "Prepara el parte."
trigger = { kind = "cron", expr = "* * * * *" }
"#,
    );
    let path = manifest.to_str().unwrap();
    code(&f.output(&["team", "apply", path, "--check"]).await, 1);
    code(&f.output(&["team", "apply", path]).await, 1);
    assert_eq!(f.bots().await, before);
    assert!(f.routines().await.is_empty());
}

async fn case_receipts() {
    let f = Fixture::new();
    let empty = f.output(&["recibos", "verificar"]).await;
    assert!(empty.status.success(), "{empty:?}");
    assert!(String::from_utf8_lossy(&empty.stdout).contains("1 recibos"));
    assert!(matches!(
        f.request(Request::VaultRemove {
            site: "sitio-ficticio".into()
        })
        .await,
        Reply::Error { .. }
    ));
    let checked = f.output(&["audit", "verify"]).await;
    assert!(checked.status.success(), "{checked:?}");
    assert!(String::from_utf8_lossy(&checked.stdout).contains("5 recibos"));

    let exported = f.output(&["recibos", "exportar"]).await;
    assert!(exported.status.success(), "{exported:?}");
    let payload = String::from_utf8(exported.stdout).unwrap();
    assert!(!payload.contains("sitio-ficticio"));
    let lines: Vec<Value> = payload
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[0]["head"]["seq"], 6);
    assert_eq!(lines[1]["content"]["action"], "conexion");
    assert_eq!(lines[1]["content"]["actor"], "cliente");
    assert_eq!(lines[4]["content"]["outcome"], "fallida");
    for pair in lines[1..].windows(2) {
        assert_eq!(pair[0]["hash"], pair[1]["previous_hash"]);
    }
    assert_eq!(lines[6]["hash"], lines[0]["head"]["hash"]);

    let conn = rusqlite::Connection::open(f.dir.path().join("data/omabot.sqlite")).unwrap();
    conn.execute_batch("DROP TRIGGER action_receipts_no_update")
        .unwrap();
    conn.execute(
        "UPDATE action_receipts SET hash = 'adulterado' WHERE seq = 1",
        [],
    )
    .unwrap();
    let broken = f.output(&["recibos", "verificar"]).await;
    assert!(!broken.status.success(), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stderr).contains("recibo #1"));
    let export = f.output(&["recibos", "exportar"]).await;
    assert!(!export.status.success(), "{export:?}");
    assert!(export.stdout.is_empty());
}

async fn case_audit() {
    let f = Fixture::new();
    let bot = f.add_bot("Operador", &[]).await;
    let other = f.add_bot("Otro", &[]).await;
    let set = |bot_id| Request::SetCompactionThreshold {
        bot_id,
        percent: 75,
    };
    assert!(matches!(
        f.request(set(other.id)).await,
        Reply::CompactionThreshold { .. }
    ));
    assert!(matches!(
        f.request(set(bot.id)).await,
        Reply::CompactionThreshold { .. }
    ));

    assert!(matches!(
        f.request(Request::CreateSkill {
            name: "auditoria-de-prueba".into(),
            description: "DESCRIPCION-PRIVADA".into(),
            body: "CUERPO-PRIVADO".into(),
            overwrite: false,
        })
        .await,
        Reply::Skill { .. }
    ));
    // La primera entrada que cumple los filtros está en una página anterior.
    for _ in 0..omabot_proto::RECEIPT_PAGE_SIZE {
        assert!(matches!(
            f.request(Request::Status).await,
            Reply::Status { .. }
        ));
    }
    assert!(matches!(
        f.request(set(bot.id)).await,
        Reply::CompactionThreshold { .. }
    ));
    let output = f
        .output(&[
            "audit",
            "--bot",
            "Operador",
            "--type",
            "audit.configuracion",
            "--since",
            "2000-01-01",
            "--json",
        ])
        .await;
    code(&output, 0);
    let entries: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(entries.len(), 2);
    for entry in &entries {
        assert_eq!(entry["bot_id"], bot.id.to_string());
        assert_eq!(entry["operation"], "compactacion");
        assert_eq!(entry["outcome"], "completada");
        assert_eq!(entry["actor"], "cliente");
    }
    assert!(entries[0]["seq"].as_i64() < entries[1]["seq"].as_i64());
    let output = f.output(&["audit", "--type", "instalacion"]).await;
    code(&output, 0);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("audit.instalacion") && text.contains("skill") && text.contains("completada")
    );
    for hidden in [
        "auditoria-de-prueba",
        "DESCRIPCION-PRIVADA",
        "CUERPO-PRIVADO",
    ] {
        assert!(!text.contains(hidden));
    }
    let output = f
        .output(&["audit", "--since", "2999-01-01T00:00:00Z", "--json"])
        .await;
    code(&output, 0);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!([])
    );
    let invalid = f.output(&["audit", "--since", "2026-02-30"]).await;
    code(&invalid, 1);
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("Fecha inválida"));
}
