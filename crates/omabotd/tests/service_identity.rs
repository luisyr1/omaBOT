//! Identidad del cliente con el daemon dentro del servicio de usuario (#1638).
//!
//! Arranca `omabotd` como unidad transitoria con las directivas de
//! `packaging/systemd/omabotd.service` y habla con él por el socket desde procesos de fuera.
//! Sin gestor de usuario se omite, salvo con `OMABOT_REQUIRE_SERVICE_TEST=1`.
#![cfg(target_os = "linux")]

use std::{
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use omabot_proto::{Task, TaskState};
use serde_json::{Value, json};

const UNIT: &str = include_str!("../../../packaging/systemd/omabotd.service");
const DAEMON: &str = env!("CARGO_BIN_EXE_omabotd");
/// Prefijo de lo que escribe el cliente, para separarlo de lo que escribe el ejecutor de pruebas.
const MARK: &str = "OB:";
const NOTICES: usize = 6;

// ───────────────────────────── Cliente ─────────────────────────────

/// No es una prueba: es el programa que hace de cliente cuando esta misma prueba lo lanza.
#[test]
fn client_process() {
    let Ok(mode) = std::env::var("OB_CLIENT_MODE") else {
        return;
    };
    let socket = std::env::var("OB_CLIENT_SOCKET").unwrap();
    if mode == "relay" {
        let fd = std::env::var("OB_CLIENT_FD").unwrap().parse().unwrap();
        // SAFETY: el descriptor es el que ha heredado este proceso y no lo usa nadie más.
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        // El par ya ha cambiado de programa cuando se envía la primera petición.
        std::thread::sleep(Duration::from_millis(500));
        return talk(stream);
    }
    say(json!("ready"));
    std::io::stdin().read_line(&mut String::new()).unwrap();
    let stream = UnixStream::connect(socket).unwrap();
    if mode == "google" {
        return talk_google(stream);
    }
    if mode == "exec" {
        let fd = stream.as_raw_fd();
        // SAFETY: descriptor propio y abierto; solo se le quita el cierre al ejecutar.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        // Nadie lo espera a propósito: este proceso se convierte en otro programa.
        #[allow(clippy::zombie_processes)]
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "client_process", "--nocapture"])
            .env("OB_CLIENT_MODE", "relay")
            .env("OB_CLIENT_FD", fd.to_string())
            .spawn()
            .unwrap();
        // Deja que se tome la identidad de este programa antes de cambiarlo por otro.
        std::thread::sleep(Duration::from_millis(300));
        let error = Command::new("/usr/bin/sleep").arg("20").exec();
        panic!("{error}");
    }
    talk(stream);
}

fn say(value: Value) {
    println!("\n{MARK}{value}");
}

fn talk(stream: UnixStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut id = 0;
    let mut ask = |request: Value| -> Value {
        id += 1;
        writeln!(writer, "{}", json!({"id": id, "req": request})).unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["reply"].take()
    };
    let started = Instant::now();
    let hello = ask(
        json!({"type": "hello", "protocol_version": omabot_proto::PROTOCOL_VERSION,
        "client": std::env::var("OB_CLIENT_NAME").unwrap_or("omabot-cli".into())}),
    );
    let hello_us = started.elapsed().as_micros() as u64;
    let bot = ask(json!({"type": "status"}))["onboarding_bot_id"].take();
    let update = ask(json!({"type": "query_update", "operation_id": uuid::Uuid::now_v7()}));
    let dismiss =
        ask(json!({"type": "dismiss_attention", "key": std::env::var("OB_CLIENT_KEY").unwrap()}));
    let onboarding = ask(json!({"type": "dismiss_onboarding", "bot_id": bot}));
    let links = ask(json!({"type": "manager_list"}));
    let clients = ask(json!({"type": "list_clients"}));
    say(
        json!({"hello": hello, "hello_us": hello_us, "update": update, "dismiss": dismiss,
        "onboarding": onboarding, "links": links, "clients": clients}),
    );
}

/// La aplicación empieza a conectar Google y el navegador vuelve. Google no interviene: basta con la
/// respuesta de quien cancela, que no necesita canje.
fn talk_google(stream: UnixStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut ask = |request: Value| -> Value {
        writeln!(writer, "{}", json!({"id": 1, "req": request})).unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["reply"].take()
    };
    let hello = ask(
        json!({"type": "hello", "protocol_version": omabot_proto::PROTOCOL_VERSION, "client": "omabot-desktop"}),
    );
    let started = ask(json!({"type": "google_connect", "key":
        {"client_id": "1-inventado.apps.googleusercontent.com", "client_secret": "GOCSPX-inventado"}}));
    let url = started["auth_url"].as_str().unwrap().to_owned();
    let part = |name: &str| {
        let from = url.find(&format!("{name}=")).unwrap() + name.len() + 1;
        url[from..].split('&').next().unwrap().to_owned()
    };
    // http%3A%2F%2F127.0.0.1%3APUERTO%2F
    let port = part("redirect_uri")
        .trim_end_matches("%2F")
        .rsplit("%3A")
        .next()
        .unwrap()
        .to_owned();
    let host = format!("127.0.0.1:{port}");
    let visit = |state: &str| {
        let mut page = String::new();
        let mut browser = std::net::TcpStream::connect(&host).unwrap();
        write!(
            browser,
            "GET /?error=access_denied&state={state} HTTP/1.1\r\nHost: {host}\r\n\r\n"
        )
        .unwrap();
        std::io::Read::read_to_string(&mut browser, &mut page).unwrap();
        page.lines().next().unwrap().to_owned()
    };
    let stranger = visit("otro");
    let back = visit(&part("state"));
    let after = ask(json!({"type": "google_wait"}));
    let closed = std::net::TcpStream::connect(&host).is_err();
    say(
        json!({"hello": hello, "url": url, "stranger": stranger, "back": back, "after": after,
        "closed": closed}),
    );
}

struct Client(Child, BufReader<std::process::ChildStdout>);

impl Client {
    fn start(
        service: &Service,
        exe: &Path,
        mode: &str,
        notice: usize,
        env: &[(&str, &str)],
    ) -> Self {
        let mut child = Command::new(exe)
            .args(["--exact", "client_process", "--nocapture"])
            // `cargo test` pone LD_LIBRARY_PATH, que es justo lo que se niega.
            .env_clear()
            .env("OB_CLIENT_MODE", mode)
            .env("OB_CLIENT_SOCKET", &service.socket)
            .env("OB_CLIENT_KEY", &service.keys[notice])
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self(child, output);
        assert_eq!(client.next(), "ready");
        client
    }

    fn next(&mut self) -> Value {
        let mut line = String::new();
        while self.1.read_line(&mut line).unwrap() > 0 {
            if let Some(value) = line.trim().strip_prefix(MARK) {
                return serde_json::from_str(value).unwrap();
            }
            line.clear();
        }
        panic!("el cliente ha terminado sin responder")
    }

    fn go(mut self) -> Value {
        writeln!(self.0.stdin.as_mut().unwrap()).unwrap();
        self.next()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ───────────────────────────── Servicio ─────────────────────────────

struct Service {
    unit: String,
    socket: PathBuf,
    keys: Vec<String>,
    pid: String,
    _runtime: tempfile::TempDir,
}

fn systemctl(args: &[&str]) -> Option<String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl Service {
    /// `None` si aquí no hay un gestor de usuario con el que probar.
    fn start(daemon: &Path) -> Option<Self> {
        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        systemctl(&["show", "--property=Version"])?;
        // `PrivateTmp` escondería el socket si estuviera en `/tmp`.
        let dir = tempfile::Builder::new()
            .prefix("ob-ident-")
            .tempdir_in(&runtime)
            .unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        let keys = {
            let store = omabot_store::Store::open(&data).unwrap();
            // Con la guía abierta, como en una instalación nueva.
            let channel = store.create_channel("general").unwrap();
            let coordinator = omabot_proto::BotSpec {
                template: Some("coordinator".into()),
                is_front: true,
                ..omabot_proto::BotSpec::new("Coordi")
            };
            store.seed_coordinator(&coordinator, channel.id).unwrap();
            (0..NOTICES).map(|_| ready_task(&store)).collect()
        };
        let mut service = Self {
            unit: format!(
                "omabot-prueba-identidad-{}.service",
                uuid::Uuid::now_v7().simple()
            ),
            socket: dir.path().join("s/omabotd.sock"),
            keys,
            pid: String::new(),
            _runtime: dir,
        };
        let home = std::env::var("HOME").unwrap();
        let mut command = Command::new("systemd-run");
        command.args(["--user", "--quiet", "--collect", "--unit", &service.unit]);
        for line in UNIT.lines().filter(|line| is_hardening(line)) {
            let line = line
                .replace("%h", &home)
                .replace("%t", runtime.to_str().unwrap());
            command.args(["-p", &line]);
        }
        let own = |name: &str| service._runtime.path().join(name).display().to_string();
        for (name, value) in [
            ("OMABOT_ENGINE", "fake".into()),
            ("OMABOT_SECRETS", "memory".into()),
            ("OMABOT_KEEP_AWAKE", "off".into()),
            ("OMABOT_DATA_DIR", own("data")),
            ("OMABOT_SOCKET", service.socket.display().to_string()),
            ("HOME", own("home")),
            ("XDG_CONFIG_HOME", own("home/config")),
            ("XDG_DATA_HOME", own("home/share")),
            ("XDG_STATE_HOME", own("home/state")),
            ("XDG_CACHE_HOME", own("home/cache")),
        ] {
            command.arg(format!("--setenv={name}={value}"));
        }
        assert!(command.arg("--").arg(daemon).status().unwrap().success());
        let deadline = Instant::now() + Duration::from_secs(20);
        while UnixStream::connect(&service.socket).is_err() {
            assert!(Instant::now() < deadline, "el servicio no ha arrancado");
            std::thread::sleep(Duration::from_millis(50));
        }
        service.pid = systemctl(&["show", "--property=MainPID", "--value", &service.unit]).unwrap();
        Some(service)
    }

    /// ¿Está el daemon en otro espacio de nombres de usuario que esta prueba?
    fn isolated(&self) -> bool {
        let ns = |pid: &str| std::fs::read_link(format!("/proc/{pid}/ns/user")).ok();
        ns(&self.pid) != ns("self")
    }

    /// Unidades auxiliares de este daemon que siguen cargadas.
    fn helpers(&self) -> String {
        let pattern = format!("omabot-identidad-{}-*", self.pid);
        systemctl(&["list-units", "--all", "--no-legend", "--plain", &pattern]).unwrap()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        systemctl(&["stop", &self.unit]);
        systemctl(&["reset-failed", &self.unit]);
    }
}

/// Las directivas de aislamiento de la unidad que se distribuye.
fn is_hardening(line: &str) -> bool {
    [
        "NoNewPrivileges=",
        "PrivateTmp=",
        "ProtectSystem=",
        "ReadWritePaths=",
        "RestrictAddressFamilies=",
        "RestrictRealtime=",
        "SystemCallFilter=",
        "SystemCallErrorNumber=",
    ]
    .iter()
    .any(|name| line.starts_with(name))
}

/// Guarda una tarea con el PR listo y devuelve la clave de su aviso.
fn ready_task(store: &omabot_store::Store) -> String {
    let task = Task {
        id: uuid::Uuid::now_v7(),
        title: "Tarea ficticia".into(),
        description: None,
        state: TaskState::AwaitingMerge,
        repo: Some("equipo/proyecto".into()),
        issue_number: None,
        assigned_bot_id: None,
        worktree_path: None,
        branch: None,
        pr_number: Some(9),
        head_sha: Some("abc1234".into()),
        created_by_bot_id: None,
        created_at_ms: 1,
        updated_at_ms: omabot_proto::now_ms(),
        waiting_for_check: None,
        note: None,
    };
    store.insert_task(&task).unwrap();
    format!("pr_ready:{}:abc1234", task.id)
}

// ───────────────────────────── Pruebas ─────────────────────────────

fn has_capability(answers: &Value, name: &str) -> bool {
    answers["hello"]["capabilities"]
        .as_array()
        .is_some_and(|all| all.iter().any(|one| one == name))
}

fn assert_denied(what: &str, answers: &Value, reason: &str) {
    assert_eq!(answers["hello"]["type"], "hello", "{what}: {answers}");
    assert!(
        !has_capability(answers, omabot_proto::update::UPDATE_CAPABILITY),
        "{what}: {answers}"
    );
    for request in ["update", "dismiss", "onboarding"] {
        let reply = &answers[request];
        assert_eq!(reply["code"], "forbidden", "{what}, {request}: {reply}");
        let message = reply["message"].as_str().unwrap();
        assert!(message.contains(reason), "{what}, {request}: {message}");
    }
    assert_eq!(answers["links"]["code"], "forbidden", "{what}: {answers}");
}

/// `None`, y lo dice, si aquí no se puede probar.
fn isolated_service(daemon: &Path) -> Option<Service> {
    let service = Service::start(daemon).filter(Service::isolated);
    if service.is_none() {
        assert!(
            std::env::var_os("OMABOT_REQUIRE_SERVICE_TEST").is_none(),
            "falta el gestor de usuario o no aísla el servicio"
        );
        let mut stderr = std::io::stderr().lock();
        writeln!(
            stderr,
            "OMITIDA: sin gestor de usuario que aísle el servicio"
        )
        .unwrap();
    }
    service
}

/// Conectar Google con omaBOT instalado como servicio (#1654): la puerta de vuelta se abre dentro
/// del aislamiento y el navegador, que está fuera, llega a ella.
#[test]
fn the_browser_comes_back_to_the_service() {
    let copies = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let daemon = copies.path().join("omabotd");
    std::fs::copy(DAEMON, &daemon).unwrap();
    // La aplicación instalada es la que está junto al daemon.
    let app = copies.path().join("omabot-desktop");
    std::fs::copy(std::env::current_exe().unwrap(), &app).unwrap();
    let Some(service) = isolated_service(&daemon) else {
        return;
    };
    let answers = Client::start(&service, &app, "google", 0, &[]).go();
    assert!(
        has_capability(&answers, omabot_proto::google::GOOGLE_CAPABILITY),
        "{answers}"
    );
    let url = answers["url"].as_str().unwrap();
    assert!(
        url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"),
        "{url}"
    );
    assert_eq!(answers["stranger"], "HTTP/1.1 400 Bad Request", "{answers}");
    assert_eq!(answers["back"], "HTTP/1.1 200 OK", "{answers}");
    assert_eq!(
        answers["after"],
        json!({"state": "failed", "problem": "cancelled"})
    );
    assert_eq!(answers["closed"], true, "{answers}");
}

#[test]
fn the_service_identifies_its_clients() {
    let Some(service) = isolated_service(Path::new(DAEMON)) else {
        return;
    };
    let me = std::env::current_exe().unwrap();
    let copies = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let copy = |name: &str| {
        let path = copies.path().join(name);
        std::fs::copy(&me, &path).unwrap();
        path
    };

    // Los que hay que negar van primero: la guía sigue abierta para todos.
    let preload = [("LD_PRELOAD", "")];
    let answers = Client::start(&service, &me, "talk", 0, &preload).go();
    assert_denied("LD_PRELOAD", &answers, "cargador dinámico");

    let gone = copy("cliente");
    let client = Client::start(&service, &gone, "talk", 1, &[]);
    std::fs::remove_file(&gone).unwrap();
    assert_denied("borrado", &client.go(), "borrado");

    let answers = Client::start(&service, &copy("omabotd"), "talk", 2, &[]).go();
    assert_denied("omabotd", &answers, "es omabotd");

    let bridge = [("OB_CLIENT_NAME", "omabotd-mcp")];
    let answers = Client::start(&service, &me, "talk", 3, &bridge).go();
    assert_denied("puente", &answers, "");

    let answers = Client::start(&service, &me, "exec", 4, &[]).go();
    assert_denied("cambio de programa", &answers, "cambió la identidad");

    let answers = Client::start(&service, &me, "talk", 5, &[]).go();
    eprintln!("hello: {} µs", answers["hello_us"]);
    assert!(
        has_capability(&answers, omabot_proto::update::UPDATE_CAPABILITY),
        "{answers}"
    );
    // Autorizada, pero no hay ninguna espera que consultar.
    assert_eq!(answers["update"]["code"], "conflict", "{answers}");
    assert_eq!(answers["dismiss"]["type"], "attention", "{answers}");
    assert_eq!(answers["onboarding"]["type"], "done", "{answers}");
    // 1Password es solo para la aplicación instalada junto al daemon.
    assert_eq!(answers["links"]["code"], "forbidden", "{answers}");
    // La lista recorta la ruta.
    let exe: String = me
        .display()
        .to_string()
        .chars()
        .take(omabot_proto::MAX_CLIENT_FIELD_CHARS)
        .collect();
    let listed = answers["clients"]["clients"].as_array().unwrap();
    assert!(
        listed.iter().any(|c| c["process_executable"] == *exe),
        "{listed:?}"
    );

    let helpers = service.helpers();
    assert_eq!(helpers.lines().count(), 1, "un solo ayudante: {helpers}");
    // El instalador no lo confunde con un daemon en marcha, ni otro proceso lo puede leer.
    let unit = helpers.split_whitespace().next().unwrap();
    let pid = systemctl(&["show", "--property=MainPID", "--value", unit]).unwrap();
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap();
    assert_eq!(name.trim(), "omabot-peer");
    assert!(std::fs::read_dir(format!("/proc/{pid}/fd")).is_err());
    systemctl(&["stop", &service.unit]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !service.helpers().is_empty() {
        assert!(
            Instant::now() < deadline,
            "quedan restos: {}",
            service.helpers()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
