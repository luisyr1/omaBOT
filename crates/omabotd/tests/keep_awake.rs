//! Mantener despierto el equipo (#386): el binario `omabotd` de verdad, con un
//! `systemd-inhibit` falso en el `PATH` que apunta cuándo se toma y se suelta el inhibidor.
//! Con un turno en marcha lo toma; sin trabajo lo suelta pasado el plazo; si el daemon muere
//! de golpe, el inhibidor se suelta solo (fin de fichero en su entrada).
#![cfg(target_os = "linux")]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use omabot_proto::{AwakeKind, Event, KeepAwakeMode, KeepAwakeStatus, Reply, Request};
use omabotd::Config;
use support::{Client, MCP_BIN, TempDir};

/// `systemd-inhibit` falso: apunta sus argumentos, espera a que se cierre su entrada (como
/// el `cat` que le pasa el daemon) y apunta que lo suelta. Tarda un poco en terminar después
/// (menos que la gracia del daemon) para que el test no confunda el log con el estado.
const STUB: &str = "#!/bin/sh\n\
    log=\"$(dirname \"$0\")/inhibit.log\"\n\
    printf 'toma %s\\n' \"$*\" >> \"$log\"\n\
    cat > /dev/null\n\
    printf 'suelta\\n' >> \"$log\"\n\
    sleep 0.5\n";

/// Escribe el doble desde un `sh` aparte: si lo escribiera este proceso, otro test que hiciera
/// `fork` a la vez heredaría el descriptor y el `exec` fallaría con ETXTBSY.
fn write_stub(dir: &Path) {
    let ok = Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s' \"$1\" > \"$2\" && chmod 700 \"$2\"",
            "sh",
        ])
        .arg(STUB)
        .arg(dir.join("systemd-inhibit"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

fn start_daemon(root: &Path, bin: &Path) -> (Child, Config) {
    start_daemon_with(root, bin, &[])
}

fn start_daemon_with(root: &Path, bin: &Path, env: &[(&str, &str)]) -> (Child, Config) {
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let socket = root.join("run").join("omabotd.sock");
    let child = Command::new(MCP_BIN)
        .current_dir(root)
        .env("PATH", path)
        .env("HOME", root)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("OMABOT_ENGINE", "fake")
        .env("OMABOT_FAKE_DELAY_MS", "100")
        .env("OMABOT_SECRETS", "memory")
        .env("OMABOT_DATA_DIR", root.join("data"))
        .env("OMABOT_SOCKET", &socket)
        .env("OMABOT_PR_SYNC_SECS", "0")
        .env("OMABOT_LOG_SINK", "stderr")
        .env("OMABOT_KEEP_AWAKE", "auto")
        .env("OMABOT_KEEP_AWAKE_DEBOUNCE_S", "1")
        .env("OMABOT_KEEP_AWAKE_MIN_BATTERY", "0")
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("no se pudo lanzar omabotd");
    let deadline = Instant::now() + support::TIMEOUT;
    while !socket.exists() {
        assert!(Instant::now() < deadline, "omabotd no abrió el socket");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut cfg = Config::from_env().expect("config");
    cfg.keep_awake = omabotd::KeepAwakeConfig::off();
    cfg.skill_dirs = Vec::new();
    cfg.socket_path = socket;
    (child, cfg)
}

fn log(bin: &Path) -> Vec<String> {
    std::fs::read_to_string(bin.join("inhibit.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Espera a que el log del doble cumpla `pred`.
async fn wait_log(bin: &Path, pred: impl Fn(&[String]) -> bool) -> Vec<String> {
    let deadline = Instant::now() + support::TIMEOUT;
    loop {
        let lines = log(bin);
        if pred(&lines) {
            return lines;
        }
        assert!(Instant::now() < deadline, "el log no llegó: {lines:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn keep_awake(c: &mut Client) -> KeepAwakeStatus {
    match c.request(Request::Status).await {
        Reply::Status {
            keep_awake: Some(k),
            ..
        } => k,
        other => panic!("status: {other:?}"),
    }
}

fn long_message() -> String {
    "palabra ".repeat(40)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_holds_the_inhibitor_and_idle_releases_it() {
    let dir = TempDir::new("despierto");
    let bin: PathBuf = dir.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_stub(&bin);
    let (mut daemon, cfg) = start_daemon(&dir.0, &bin);
    let mut c = Client::connect(&cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));

    let st = keep_awake(&mut c).await;
    assert_eq!(st.mode, KeepAwakeMode::Auto);
    assert!(!st.holding, "{st:?}");
    assert!(log(&bin).is_empty(), "sin trabajo no hay inhibidor");

    // Con un turno en marcha, lo toma.
    let turn = c.send(&long_message()).await;
    let lines = wait_log(&bin, |l| !l.is_empty()).await;
    let first = &lines[0];
    for arg in [
        "--what=sleep:handle-lid-switch",
        "--who=omaBOT",
        "--why=Bots de omaBOT trabajando: 1 turno",
        "--mode=block",
    ] {
        assert!(first.contains(arg), "falta {arg}: {first}");
    }
    // El daemon da el inhibidor por tomado tras ver que no falla al arrancar.
    let deadline = Instant::now() + support::TIMEOUT;
    let st = loop {
        let st = keep_awake(&mut c).await;
        if st.holding || Instant::now() > deadline {
            break st;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(st.holding, "{st:?}");
    assert_eq!(st.work.turns, 1);
    assert_eq!(st.line(), "manteniendo despierto: 1 turno");
    // Dice de quién es el turno (#412)…
    assert_eq!(st.holders.len(), 1, "{st:?}");
    assert_eq!(st.holders[0].kind, AwakeKind::Turn);
    assert!(st.holders[0].bot_id.is_some(), "{st:?}");
    // …y la app se entera en vivo, sin preguntar.
    let ev = c
        .wait_event(|e| matches!(e, Event::KeepAwakeChanged { keep_awake } if keep_awake.holding))
        .await;
    let Event::KeepAwakeChanged { keep_awake: live } = ev else {
        unreachable!()
    };
    assert_eq!(live.holders, st.holders);

    // Al acabar, lo suelta pasado el plazo (1 s).
    c.wait_done(turn).await;
    let lines = wait_log(&bin, |l| l.iter().any(|x| x == "suelta")).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    // El doble apunta «suelta» antes de terminar, y el daemon no lo da por soltado hasta
    // ver que el proceso ha terminado: la señal de que acabó es el aviso, no el log.
    c.wait_event(|e| matches!(e, Event::KeepAwakeChanged { keep_awake } if !keep_awake.holding))
        .await;
    let st = keep_awake(&mut c).await;
    assert!(!st.holding, "{st:?}");
    assert_eq!(st.work.total(), 0);
    assert!(st.holders.is_empty(), "{st:?}");

    // Si el daemon muere de golpe con el inhibidor tomado, se suelta solo.
    c.send(&long_message()).await;
    wait_log(&bin, |l| l.len() == 3).await;
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let lines = wait_log(&bin, |l| l.len() == 4).await;
    assert_eq!(lines[3], "suelta");
}

/// #1649: un turno atascado, o que espera un buen rato a la persona, deja suspender el equipo
/// aunque siga abierto; si vuelve a trabajar, lo vuelve a tomar.
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_or_waiting_turn_releases_the_inhibitor() {
    let dir = TempDir::new("atascado");
    let bin: PathBuf = dir.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_stub(&bin);
    let (mut daemon, cfg) = start_daemon_with(&dir.0, &bin, &[("OMABOT_STUCK_MINUTES", "0.02")]);
    let mut c = Client::connect(&cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    // Callado: se toma al empezar, se suelta al darlo por atascado y, con el turno acabado, se
    // queda suelto.
    let turn = c.send("/silencio 6").await;
    let lines = wait_log(&bin, |l| l.iter().any(|x| x == "suelta")).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        !c.events
            .iter()
            .any(|e| matches!(e, Event::MessageDone { message_id, .. } if *message_id == turn)),
        "el turno seguía abierto"
    );
    c.wait_done(turn).await;

    // Esperando un permiso: el puente aguanta la hora de la pregunta.
    c.send(r#"/permiso Bash {"command":"cargo publish --dry-run"}"#)
        .await;
    let Event::QuestionAsked { question } = c
        .wait_event(
            |e| matches!(e, Event::QuestionAsked { question } if question.approval.is_some()),
        )
        .await
    else {
        unreachable!()
    };
    let released = |l: &[String]| l.iter().rev().take_while(|x| *x == "suelta").count() > 0;
    wait_log(&bin, |l| released(l)).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(released(&log(&bin)));
    assert_eq!(keep_awake(&mut c).await.work.turns, 0);
    c.request(Request::AnswerQuestion {
        id: question.id,
        answer: "Denegar".into(),
        grant: None,
    })
    .await;
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}
