//! Pasar la sesión de un bot a la terminal (#313), de extremo a extremo: daemon en el propio
//! proceso, Claude Code como motor (la orden de terminal solo se compone) y el servidor MCP
//! real (`omabotd mcp`) con el token que recibe la terminal.

use std::path::PathBuf;
use std::time::Duration;

use omabot_engines::McpServer;
use omabot_proto::{
    Bot, BotSpec, CAP_OMABOT_PING, ClientMessage, ENV_TOOL_TOKEN, ErrorCode, Event,
    PROTOCOL_VERSION, Reply, Request, ServerMessage, SessionHandoff, to_line,
};
use omabotd::{Config, Daemon, SecretsBackend};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::oneshot;

const TIMEOUT: Duration = Duration::from_secs(10);
const MCP_BIN: &str = env!("CARGO_BIN_EXE_omabotd");
/// `claude` inexistente: la bienvenida acaba con su saludo local, y el traspaso no lo lanza.
const CLAUDE: &str = "/nonexistent/omabot-test/claude";

mod tmpdir;

/// Directorio de la prueba con ruta corta (ver `tests/tmpdir`, #455).
struct TempDir(PathBuf, #[allow(dead_code)] tmpdir::TempDir);

impl TempDir {
    fn new() -> Self {
        let t = tmpdir::TempDir::new("omabot-t-");
        Self(t.0.clone(), t)
    }
}

struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
    next_id: u64,
}

impl Client {
    async fn connect(cfg: &Config) -> Self {
        let (r, w) = UnixStream::connect(&cfg.socket_path)
            .await
            .unwrap()
            .into_split();
        let mut c = Self {
            lines: BufReader::new(r).lines(),
            writer: w,
            next_id: 0,
        };
        let r = c
            .request(Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: "test-terminal".into(),
                client_version: None,
            })
            .await;
        assert!(matches!(r, Reply::Hello { .. }), "{r:?}");
        c
    }

    async fn request(&mut self, req: Request) -> Reply {
        self.next_id += 1;
        let id = self.next_id;
        let line = to_line(&ClientMessage { id, req });
        self.writer.write_all(line.as_bytes()).await.unwrap();
        loop {
            let line = tokio::time::timeout(TIMEOUT, self.lines.next_line())
                .await
                .expect("timeout leyendo del daemon")
                .unwrap()
                .expect("conexión cerrada");
            match serde_json::from_str(&line).unwrap() {
                ServerMessage::Reply { id: rid, reply } if rid == id => return reply,
                _ => {}
            }
        }
    }

    async fn create_bot(&mut self, spec: BotSpec) -> Bot {
        let Reply::Bot { bot } = self.request(Request::CreateBot(spec)).await else {
            panic!("create_bot")
        };
        // El traspaso requiere un bot libre. Espera al saludo sin confundirlo con una
        // sesión que se pueda reanudar en la terminal.
        let is_welcome = |q: &omabot_proto::Question| {
            q.bot_id == bot.id && q.form.as_ref().is_some_and(|f| f.skippable)
        };
        let Reply::Questions { questions } =
            self.request(Request::ListQuestions { all: false }).await
        else {
            panic!("list_questions")
        };
        if !questions.iter().any(is_welcome) {
            tokio::time::timeout(TIMEOUT, async {
                loop {
                    let line = self
                        .lines
                        .next_line()
                        .await
                        .unwrap()
                        .expect("conexión cerrada");
                    if matches!(serde_json::from_str::<ServerMessage>(&line).unwrap(),
                        ServerMessage::Event { event: Event::QuestionAsked { question }, .. }
                            if is_welcome(&question))
                    {
                        break;
                    }
                }
            })
            .await
            .expect("la presentación no terminó");
        }
        bot
    }
}

fn server_from(h: &SessionHandoff) -> McpServer {
    let i = h.argv.iter().position(|a| a == "--mcp-config").unwrap();
    let config: Value = serde_json::from_str(&h.argv[i + 1]).unwrap();
    let entry = &config["mcpServers"]["omabot"];
    McpServer {
        name: "omabot".into(),
        command: PathBuf::from(entry["command"].as_str().unwrap()),
        args: entry["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_owned())
            .collect(),
        env: h
            .tool_token
            .iter()
            .map(|t| (ENV_TOOL_TOKEN.to_owned(), t.expose().to_owned()))
            .collect(),
        ..Default::default()
    }
}

async fn ping(server: &McpServer) -> Result<String, String> {
    omabot_engines::mcp::call_tool(server, "omabot_ping", Value::Null, TIMEOUT)
        .await
        .and_then(|o| if o.is_error { Err(o.text) } else { Ok(o.text) })
}

#[tokio::test]
async fn claude_session_goes_to_the_terminal_with_tools_and_comes_back() {
    let dir = TempDir::new();
    let workdir = dir.0.join("proyecto");
    std::fs::create_dir_all(&workdir).unwrap();
    let mut cfg = Config::from_env().expect("config");
    cfg.keep_awake = omabotd::KeepAwakeConfig::off();
    cfg.skill_dirs = Vec::new();
    cfg.socket_path = dir.0.join("run").join("omabotd.sock");
    cfg.data_dir = dir.0.join("data");
    cfg.default_engine = "claude".into();
    cfg.claude.program = PathBuf::from(CLAUDE);
    cfg.claude.model = None;
    cfg.secrets = SecretsBackend::Memory;
    let daemon = Daemon::bind(cfg.clone()).expect("bind");
    daemon.tool_sessions().set_program(PathBuf::from(MCP_BIN));
    let (stop, rx) = oneshot::channel::<()>();
    // Retiene el directorio de la prueba hasta soltarse, también si el test falla.
    let task = tmpdir::spawn_serve(
        &cfg.data_dir,
        daemon.serve(async {
            let _ = rx.await;
        }),
    );

    let mut c = Client::connect(&cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let bot = c
        .create_bot(BotSpec {
            capabilities: vec![CAP_OMABOT_PING.into()],
            workdir: Some(workdir.to_string_lossy().into_owned()),
            ..BotSpec::new("Pinger")
        })
        .await;
    // La acción ligada a una tarea no abre el workdir general si ya no está activa.
    let rejected = c
        .request(Request::TaskSessionHandoff {
            task_id: uuid::Uuid::now_v7(),
            bot_id: bot.id,
            channel: None,
            minutes: None,
        })
        .await;
    assert!(matches!(
        rejected,
        Reply::Error {
            code: ErrorCode::Conflict,
            ..
        }
    ));
    // El rechazo tampoco se queda con el turno: el paso normal de abajo sigue funcionando.
    let h = match c
        .request(Request::SessionHandoff {
            bot_id: bot.id,
            channel: None,
            minutes: Some(30),
        })
        .await
    {
        Reply::SessionHandoff { handoff } => handoff,
        other => panic!("{other:?}"),
    };
    assert_eq!(h.engine, "claude");
    assert_eq!(h.channel_id, bot.channel_id.unwrap());
    assert_eq!(h.cwd, workdir.to_string_lossy());
    // Un bot nuevo tiene la configuración de su CLI aislada (#372): la orden la lleva.
    assert_eq!(h.argv[0], "env");
    let home = h.argv[1].strip_prefix("CLAUDE_CONFIG_DIR=").unwrap();
    assert!(home.contains("engine-homes"), "{home}");
    assert_eq!(h.argv[2], CLAUDE);
    // Sin sesión previa: una nueva con id elegido.
    assert!(!h.resumed);
    assert!(
        h.argv
            .windows(2)
            .any(|w| w[0] == "--session-id" && w[1] == h.session_id)
    );
    assert_eq!(h.expires_at_ms - h.started_at_ms, 30 * 60_000);
    // El token va aparte, nunca en la orden; tampoco los permisos del bot.
    let token = h.tool_token.clone().expect("token de herramientas");
    assert!(!h.argv.iter().any(|a| a.contains(token.expose())));
    for flag in [
        "-p",
        "--allowedTools",
        "--permission-prompt-tool",
        "--append-system-prompt",
    ] {
        assert!(!h.argv.iter().any(|a| a == flag), "{flag}: {:?}", h.argv);
    }
    // Con ese token, las herramientas de omaBOT funcionan desde la terminal.
    let server = server_from(&h);
    assert_eq!(server.command, PathBuf::from(MCP_BIN));
    let text = ping(&server).await.expect("omabot_ping desde la terminal");
    assert!(text.contains("pong"), "{text}");

    // Otra vez: conflicto. Un bot con un motor sin terminal: error claro.
    match c
        .request(Request::SessionHandoff {
            bot_id: bot.id,
            channel: None,
            minutes: None,
        })
        .await
    {
        Reply::Error { code, .. } => assert_eq!(code, ErrorCode::Conflict),
        other => panic!("{other:?}"),
    }
    let api = c
        .create_bot(BotSpec {
            // Un motor HTTP sin URL: prueba el rechazo sin consultar servicios locales.
            engine: Some("openai-compat".into()),
            ..BotSpec::new("Local")
        })
        .await;
    match c
        .request(Request::SessionHandoff {
            bot_id: api.id,
            channel: None,
            minutes: None,
        })
        .await
    {
        Reply::Error { code, message, .. } => {
            assert_eq!(code, ErrorCode::BadRequest);
            assert!(message.contains("no puede abrir"), "{message}");
        }
        other => panic!("{other:?}"),
    }

    // Vuelta: la sesión nueva no llegó a guardarse (no hay transcripción) y el token caduca.
    match c
        .request(Request::SessionReturn {
            bot_id: bot.id,
            channel: None,
        })
        .await
    {
        Reply::SessionReturned { returned } => {
            assert_eq!(returned.session_id, None);
            assert!(!returned.session_changed);
            assert_eq!(returned.queued, 0);
        }
        other => panic!("{other:?}"),
    }
    assert!(ping(&server).await.is_err(), "el token debe caducar");

    let _ = stop.send(());
    task.await.unwrap().unwrap();
}
