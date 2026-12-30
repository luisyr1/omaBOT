//! Permisos por herramienta de los servidores MCP de la persona en `codex exec` (#1768).
//!
//! `codex exec` no puede preguntar durante el turno: con `approval_policy=never`, Codex rechaza
//! por su cuenta las herramientas MCP que piden aprobación. Una regla `allow` exacta del bot se
//! traduce, al lanzar, a `mcp_servers.<servidor>.tools={"<herramienta>"={approval_mode="approve"}}`:
//! solo esa herramienta, nunca el servidor, y sin tocar la configuración de la persona.
//!
//! Antes se le pregunta al propio Codex (`codex app-server`, sin modelo ni cuota) si el servidor
//! existe, qué declara la herramienta y si esa versión entiende el ajuste. Una que declara que
//! escribe no se concede; una que no declara nada se devuelve marcada, para que el daemon exija
//! que la persona lo sepa. Ante cualquier duda, no se concede.
//!
//! La versión y la configuración se miran siempre: no arrancan ningún servidor. Lo que dicen los
//! servidores se guarda [`CACHE_TTL`] mientras no cambien ni una ni otra, salvo que una herramienta
//! se fuese a conceder por declarar que solo consulta: eso se pregunta en cada mensaje.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Child;
use tokio::time::timeout;

use crate::codex::CodexConfig;
use crate::codex_app::Rpc;
use crate::environment::{engine_command, extend_engine_env};
use crate::process::{Execution, KILL_GRACE, ProcessGroup};
use crate::{ENGINE_CODEX, Turn};

/// Primera versión de Codex en la que se ha comprobado el ajuste por herramienta.
const MIN_VERSION: (u64, u64, u64) = (0, 177, 1);
/// Tope de toda la comprobación.
const CHECK_WAIT: Duration = Duration::from_secs(20);
/// Tope de lo que esperan entre todos los servidores MCP de las reglas del bot.
const SERVERS_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 12 });
/// Cuánto vale lo que dijo un servidor, también que no respondió.
const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
/// Respuestas que se guardan como mucho.
const MAX_CACHED: usize = 256;
/// Lo que se espera a que `codex app-server` salga solo.
const EXIT_WAIT: Duration = Duration::from_millis(500);
/// Herramientas que se comprueban como mucho por turno.
const MAX_WANTED: usize = 32;
const MAX_NAME: usize = 128;

/// Una herramienta de un servidor MCP de la persona, con nombres ya comprobados: caben en una
/// clave TOML entre comillas y forman un único `mcp__<servidor>__<herramienta>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct McpToolRef {
    server: String,
    tool: String,
}

impl McpToolRef {
    /// `None` si algún nombre no es seguro o el conjunto sería ambiguo (`a__b` + `c` y `a` +
    /// `b__c` se escribirían igual).
    pub fn new(server: &str, tool: &str) -> Option<Self> {
        let fits = |s: &str| !s.is_empty() && s.len() <= MAX_NAME;
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        let valid = fits(server)
            && fits(tool)
            && server.chars().all(plain)
            && !server.contains("__")
            && !server.ends_with('_')
            && tool.chars().all(|c| plain(c) || c == '.');
        valid.then(|| Self {
            server: server.to_owned(),
            tool: tool.to_owned(),
        })
    }

    /// Lee `mcp__<servidor>__<herramienta>`, el nombre que usan las reglas.
    pub fn parse(name: &str) -> Option<Self> {
        let (server, tool) = name.strip_prefix("mcp__")?.split_once("__")?;
        Self::new(server, tool)
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn tool(&self) -> &str {
        &self.tool
    }

    /// `mcp__<servidor>__<herramienta>`.
    pub fn rule_name(&self) -> String {
        format!("mcp__{}__{}", self.server, self.tool)
    }
}

/// Por qué una herramienta no se puede permitir en `codex exec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpRefusal {
    /// Nombre raro o que casa con más de una herramienta.
    Name,
    /// El servidor no está (o está apagado) en la configuración de Codex de este bot.
    NoServer,
    /// El servidor está, pero no ha dado su lista de herramientas.
    ServerDown,
    /// El servidor no ofrece esa herramienta.
    NoTool,
    /// Declara que puede cambiar cosas, o su declaración no se entiende.
    Writes,
    /// Esta versión de Codex no admite el ajuste (con la versión, si se sabe).
    Unsupported(Option<String>),
}

/// Una herramienta que `codex exec` puede llevar aprobada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOffer {
    pub tool: McpToolRef,
    /// El servidor declara que solo consulta. Si no, no dice nada: podría cambiar datos.
    pub declares_read_only: bool,
}

/// Resultado de preguntar a Codex por unas herramientas, en el mismo orden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCheck {
    pub version: Option<String>,
    pub tools: Vec<Result<McpOffer, McpRefusal>>,
}

/// Lo que declara una herramienta en sus anotaciones MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declared {
    ReadOnly,
    /// No aclara si solo consulta.
    Nothing,
    Writes,
}

impl Declared {
    fn of(tool: &Value) -> Self {
        let hints = &tool["annotations"];
        let absent = hints.is_null() || hints.is_object();
        match (&hints["readOnlyHint"], &hints["destructiveHint"]) {
            _ if !absent => Self::Writes,
            (Value::Bool(true), Value::Null | Value::Bool(false)) => Self::ReadOnly,
            (Value::Null, Value::Null | Value::Bool(false)) => Self::Nothing,
            _ => Self::Writes,
        }
    }
}

type Catalog = BTreeMap<String, Declared>;

/// Lo ya respondido, por huella de todo lo que podría cambiar la respuesta.
#[derive(Debug, Clone)]
enum Known {
    /// Herramientas de un servidor; `None`, no respondió.
    Catalog(Option<Catalog>),
    /// Codex entiende este ajuste.
    Accepted,
}

#[derive(Default)]
struct Cache(HashMap<u64, (Instant, Known)>);

impl Cache {
    fn get(&self, key: u64, now: Instant) -> Option<Known> {
        let (at, known) = self.0.get(&key)?;
        (now.saturating_duration_since(*at) < CACHE_TTL).then(|| known.clone())
    }

    fn put(&mut self, key: u64, known: Known, now: Instant) {
        if self.0.len() >= MAX_CACHED {
            self.0
                .retain(|_, (at, _)| now.saturating_duration_since(*at) < CACHE_TTL);
        }
        if self.0.len() >= MAX_CACHED {
            self.0.clear();
        }
        self.0.insert(key, (now, known));
    }
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);
static HASHER: LazyLock<RandomState> = LazyLock::new(RandomState::new);

fn recall(key: u64) -> Option<Known> {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(key, Instant::now())
}

fn remember(key: u64, known: Known) {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .put(key, known, Instant::now());
}

/// JSON con las claves en orden: Codex no las da siempre igual.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(fields) => {
            let sorted: BTreeMap<_, _> = fields.iter().collect();
            out.push('{');
            for (key, value) in sorted {
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(value, out);
                out.push(',');
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for item in items {
                canonical(item, out);
                out.push(',');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Huella de `server` tal como lo ve este turno. Se guarda la huella y no el texto, que puede
/// llevar claves de la persona.
fn fingerprint(
    config: &CodexConfig,
    turn: &Turn,
    version: Option<&str>,
    server: &str,
    settings: &Value,
) -> u64 {
    let mut text = String::new();
    canonical(settings, &mut text);
    // Del entorno, solo lo que nombra su configuración: lo demás cambia en cada turno.
    let env: Vec<_> = turn
        .env
        .iter()
        .filter(|(name, _)| text.contains(name.as_str()))
        .collect();
    HASHER.hash_one((
        &config.program,
        &config.home,
        &turn.cwd,
        version,
        server,
        &text,
        env,
    ))
}

/// Los `-c` que aprueban `grants`, uno por servidor. Codex mezcla la tabla con la de la persona:
/// lo que ella haya puesto a otras herramientas se conserva.
pub(crate) fn overrides(grants: &[McpToolRef]) -> Vec<String> {
    let mut servers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for g in grants {
        let tools = servers.entry(&g.server).or_default();
        if !tools.contains(&g.tool.as_str()) {
            tools.push(&g.tool);
        }
    }
    servers
        .into_iter()
        .map(|(server, tools)| {
            let tools: Vec<String> = tools
                .iter()
                .map(|t| format!("\"{t}\"={{approval_mode=\"approve\"}}"))
                .collect();
            format!("mcp_servers.{server}.tools={{{}}}", tools.join(","))
        })
        .collect()
}

/// El único elemento de `names` igual a `wanted` sin distinguir mayúsculas: las reglas creadas
/// desde una tarjeta van en minúsculas y Codex sí las distingue.
fn only<'a>(names: impl Iterator<Item = &'a String>, wanted: &str) -> Result<&'a str, bool> {
    let mut found = names.filter(|n| n.eq_ignore_ascii_case(wanted));
    match (found.next(), found.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err(false),
        _ => Err(true),
    }
}

/// `omabot/0.177.1 (…)` → `0.177.1`.
fn version_of(user_agent: &str) -> Option<String> {
    let version = user_agent.split_once('/')?.1.split_whitespace().next()?;
    (version.len() <= 40
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')))
    .then(|| version.to_owned())
}

fn supported(version: Option<&str>) -> bool {
    let Some(version) = version else { return false };
    // Una versión preliminar de la mínima (`0.177.1-alpha`) aún no está comprobada.
    let mut parts = version.split('.').map(str::parse::<u64>);
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(Ok(a)), Some(Ok(b)), Some(Ok(c)), None) => (a, b, c) >= MIN_VERSION,
        _ => false,
    }
}

/// Pregunta a Codex por `wanted` (nombres `mcp__servidor__herramienta`) con la configuración,
/// la carpeta y el entorno del turno. Con `fresh` no vale lo guardado. `Err`: no se pudo
/// comprobar.
pub(crate) async fn check(
    config: &CodexConfig,
    turn: &Turn,
    wanted: &[String],
    fresh: bool,
) -> Result<McpCheck, String> {
    // La política de Landlock lleva recursos de un solo arranque: la comprobación los gastaría.
    if turn.landlock.is_some() {
        return Err("no se puede comprobar con el confinamiento experimental encendido".into());
    }
    timeout(CHECK_WAIT, inspect(config, turn, wanted, fresh))
        .await
        .map_err(|_| "Codex tardó demasiado en responder".to_owned())?
}

async fn inspect(
    config: &CodexConfig,
    turn: &Turn,
    wanted: &[String],
    fresh: bool,
) -> Result<McpCheck, String> {
    let mut probe = Probe::open(config, turn, &[]).await?;
    let version = probe.version.clone();
    let looked = look(&mut probe, config, turn, wanted, fresh).await;
    probe.close().await;
    let (mut tools, mut key) = looked?;
    let grants: Vec<McpToolRef> = tools.iter().flatten().map(|o| o.tool.clone()).collect();
    if !grants.is_empty() {
        let extra = overrides(&grants);
        key = HASHER.hash_one((key, &extra));
        let known = !fresh && matches!(recall(key), Some(Known::Accepted));
        if !known {
            if accepted(config, turn, &grants, &extra).await {
                remember(key, Known::Accepted);
            } else {
                for t in tools.iter_mut().filter(|t| t.is_ok()) {
                    *t = Err(McpRefusal::Unsupported(version.clone()));
                }
            }
        }
    }
    Ok(McpCheck { version, tools })
}

/// ¿Arranca esta versión con el ajuste y lo entiende como aprobado? Si no lo conociera, el
/// turno entero fallaría al lanzar.
async fn accepted(
    config: &CodexConfig,
    turn: &Turn,
    grants: &[McpToolRef],
    extra: &[String],
) -> bool {
    let Ok(mut probe) = Probe::open(config, turn, extra).await else {
        return false;
    };
    let read = probe.servers(turn).await;
    probe.close().await;
    read.is_ok_and(|servers| {
        grants
            .iter()
            .all(|g| servers[&g.server]["tools"][&g.tool]["approval_mode"] == "approve")
    })
}

type Looked = (Vec<Result<McpOffer, McpRefusal>>, u64);

/// Lo que se puede decir de cada herramienta y la huella de los servidores mirados.
async fn look(
    probe: &mut Probe,
    config: &CodexConfig,
    turn: &Turn,
    wanted: &[String],
    fresh: bool,
) -> Result<Looked, String> {
    let configured = probe.servers(turn).await?;
    let version = probe.version.clone();
    let supported = supported(version.as_deref());
    let enabled: Vec<String> = configured
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, server)| {
            server["enabled"] != false && !turn.mcp_servers.iter().any(|own| own.name == **name)
        })
        .map(|(name, _)| name.clone())
        .collect();
    let deadline = tokio::time::Instant::now() + SERVERS_WAIT;
    let mut catalogs: BTreeMap<String, (u64, Option<Catalog>)> = BTreeMap::new();
    let mut out = Vec::with_capacity(wanted.len());
    for (i, name) in wanted.iter().enumerate() {
        let Some(asked) = McpToolRef::parse(name).filter(|_| i < MAX_WANTED) else {
            out.push(Err(McpRefusal::Name));
            continue;
        };
        let server = match only(enabled.iter(), asked.server()) {
            Ok(server) => server.to_owned(),
            Err(many) => {
                out.push(Err(if many {
                    McpRefusal::Name
                } else {
                    McpRefusal::NoServer
                }));
                continue;
            }
        };
        if !supported {
            out.push(Err(McpRefusal::Unsupported(version.clone())));
            continue;
        }
        if !catalogs.contains_key(&server) {
            let settings = &configured[&server];
            let key = fingerprint(config, turn, version.as_deref(), &server, settings);
            let catalog = match recall(key) {
                Some(Known::Catalog(known))
                    if !fresh && !relies_on_read_only(known.as_ref(), wanted, &server) =>
                {
                    known
                }
                _ => {
                    // Uno que no responde no deja sin permiso a los demás ni frena el mensaje.
                    let asked = tokio::time::timeout_at(deadline, probe.catalog(&server)).await;
                    let catalog = match asked {
                        Ok(answer) => answer?,
                        Err(_) => None,
                    };
                    remember(key, Known::Catalog(catalog.clone()));
                    catalog
                }
            };
            catalogs.insert(server.clone(), (key, catalog));
        }
        out.push(match catalogs.get(&server) {
            Some((_, Some(catalog))) => classify(&server, catalog, asked.tool()),
            _ => Err(McpRefusal::ServerDown),
        });
    }
    let keys: Vec<u64> = catalogs.values().map(|(key, _)| *key).collect();
    Ok((out, HASHER.hash_one(keys)))
}

/// ¿Se concedería alguna de `wanted` porque `server` dijo que solo consulta? Eso no vale
/// guardado: podría haber pasado a escribir. Las que no aclaran nada solo se conceden si la
/// persona aceptó que podían cambiar datos.
fn relies_on_read_only(catalog: Option<&Catalog>, wanted: &[String], server: &str) -> bool {
    catalog.is_some_and(|catalog| {
        wanted
            .iter()
            .filter_map(|name| McpToolRef::parse(name))
            .filter(|asked| asked.server().eq_ignore_ascii_case(server))
            .any(|asked| {
                only(catalog.keys(), asked.tool())
                    .is_ok_and(|name| catalog.get(name) == Some(&Declared::ReadOnly))
            })
    })
}

fn classify(server: &str, catalog: &Catalog, wanted: &str) -> Result<McpOffer, McpRefusal> {
    let name = only(catalog.keys(), wanted).map_err(|many| {
        if many {
            McpRefusal::Name
        } else {
            McpRefusal::NoTool
        }
    })?;
    let declares_read_only = match catalog.get(name) {
        Some(Declared::ReadOnly) => true,
        Some(Declared::Nothing) => false,
        Some(Declared::Writes) | None => return Err(McpRefusal::Writes),
    };
    Ok(McpOffer {
        tool: McpToolRef::new(server, name).ok_or(McpRefusal::Name)?,
        declares_read_only,
    })
}

/// Un `codex app-server` de usar y tirar, sin hilo ni modelo.
struct Probe {
    io: Rpc,
    child: Child,
    group: ProcessGroup,
    version: Option<String>,
    next: u64,
}

impl Probe {
    async fn open(config: &CodexConfig, turn: &Turn, extra: &[String]) -> Result<Self, String> {
        let mut command = engine_command(&config.program, ENGINE_CODEX, &[])
            .map_err(|e| format!("no se encontró Codex: {e}"))?;
        command.arg("app-server");
        for o in extra {
            command.args(["-c", o]);
        }
        extend_engine_env(&mut command, &turn.env);
        if let Some(home) = &config.home {
            command.env("CODEX_HOME", home);
        }
        let label = turn
            .execution_id
            .as_ref()
            .map(|id| format!("{id}-permisos"));
        let (mut command, execution) = Execution::prepare(command, label.as_deref(), true).await;
        if let Some(cwd) = &turn.cwd {
            command.current_dir(cwd);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let (mut child, group) = execution
            .spawn(command)
            .map_err(|e| format!("no se pudo iniciar Codex: {e}"))?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("Codex no tiene tuberías".into());
        };
        let mut probe = Self {
            io: Rpc {
                input: Some(input),
                lines: BufReader::new(output).lines(),
            },
            child,
            group,
            version: None,
            next: 1,
        };
        let hello = probe
            .call(
                "initialize",
                json!({"clientInfo": {
                    "name": "omabot", "title": "omaBOT", "version": env!("CARGO_PKG_VERSION"),
                }}),
            )
            .await?;
        probe.version = hello["userAgent"].as_str().and_then(version_of);
        probe
            .io
            .send(&json!({"jsonrpc": "2.0", "method": "initialized"}))
            .await?;
        Ok(probe)
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next;
        self.next += 1;
        self.io.request(id, method, params).await?;
        // El texto del error puede citar la configuración de la persona: no se propaga.
        self.io
            .response(id)
            .await?
            .map_err(|_| format!("Codex rechazó {method}"))
    }

    /// Servidores MCP de la configuración efectiva. No arranca ninguno.
    async fn servers(&mut self, turn: &Turn) -> Result<Value, String> {
        let read = self
            .call(
                "config/read",
                json!({"cwd": turn.cwd, "includeLayers": false}),
            )
            .await?;
        Ok(read["config"]["mcp_servers"].clone())
    }

    /// Qué declara cada herramienta de `server`, o `None` si no las ha dado.
    async fn catalog(&mut self, server: &str) -> Result<Option<Catalog>, String> {
        let list = self
            .call(
                "mcpServerStatus/list",
                json!({"serverName": server, "detail": "toolsAndAuthOnly"}),
            )
            .await?;
        Ok(list["data"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["name"] == server)
            .filter(|s| s["toolsError"].is_null() && !s["serverInfo"].is_null())
            .and_then(|s| s["tools"].as_object())
            .map(|tools| {
                tools
                    .iter()
                    .map(|(name, tool)| (name.clone(), Declared::of(tool)))
                    .collect()
            }))
    }

    async fn close(mut self) {
        drop(self.io.input.take());
        let _ = timeout(EXIT_WAIT, self.child.wait()).await;
        self.group.terminate(&mut self.child, KILL_GRACE).await;
    }
}

#[cfg(test)]
mod tests;
