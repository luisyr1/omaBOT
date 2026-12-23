//! Descubrimiento sin inferencia y fábrica de motores a partir de configuración por bot.

use std::{io, path::Path, process::Stdio, time::Duration};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use tokio::time::{Instant, timeout, timeout_at};

use crate::environment::probe_command;
use crate::executable::{LookupError, Search};
use crate::install::InstallHint;
use crate::{
    AcpConfig, AcpEngine, ClaudeCodeConfig, ClaudeCodeEngine, CodexAppConfig, CodexAppEngine,
    CodexConfig, CodexEngine, ENGINE_ACP, ENGINE_CLAUDE, ENGINE_CODEX, ENGINE_CODEX_APP,
    ENGINE_GROK, ENGINE_HERMES, ENGINE_OLLAMA, ENGINE_OPENAI_COMPAT, ENGINE_OPENCODE, Engine,
    EngineError, GrokConfig, GrokEngine, OpenAiCompatEngine, Secret,
};

const OLLAMA_URL: &str = "http://127.0.0.1:11434";
const PROBE_TIMEOUT: Duration = Duration::from_millis(750);
/// Segunda oportunidad, en segundo plano, de la CLI que no contestó en [`PROBE_TIMEOUT`] (#1668).
const PATIENT_TIMEOUT: Duration = Duration::from_secs(10);
const TIMED_OUT: &str = "El motor no respondió a tiempo.";
const MAX_PROBE_OUTPUT: u64 = 16 * 1024;
static PROBE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const HOSTED_APIS: [(&str, &str, &str); 3] = [
    ("openai", "OpenAI", "https://api.openai.com/v1"),
    ("openrouter", "OpenRouter", "https://openrouter.ai/api/v1"),
    ("xai", "xAI API", "https://api.x.ai/v1"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    Cli,
    Api,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EngineStatus {
    Ready,
    NotInstalled,
    NeedsLogin,
    Broken { detail: String },
    NeedsApiKey,
    Unchecked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub id: String,
    pub display_name: String,
    pub kind: EngineKind,
    pub available: bool,
    pub status: EngineStatus,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub personal_session_only: bool,
    pub version: Option<String>,
    pub models: Vec<ModelInfo>,
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    /// Comando sugerido para instalar o actualizar la CLI (#230). No se ejecuta nunca.
    pub install: Option<InstallHint>,
}

impl EngineInfo {
    fn new(id: &str, display_name: &str, kind: EngineKind, status: EngineStatus) -> Self {
        let detail = match &status {
            EngineStatus::Broken { detail } => Some(detail.clone()),
            _ => None,
        };
        Self {
            id: id.into(),
            display_name: display_name.into(),
            kind,
            available: matches!(status, EngineStatus::Ready | EngineStatus::Unchecked),
            status,
            personal_session_only: false,
            version: None,
            models: Vec::new(),
            detail,
            next_step: None,
            install: None,
        }
    }
}

/// Configuración persistible de un bot. La clave se inyecta en memoria tras deserializar.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EngineSpec {
    pub engine_id: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    #[serde(skip)]
    pub api_key: Option<Secret>,
    #[serde(default)]
    pub extra: Map<String, Value>,
    /// Carpeta de configuración propia del bot para las CLI que saben aislarse (#372, ver
    /// [`crate::homes`]). La pone el daemon; nunca viene de la ficha.
    #[serde(skip)]
    pub config_home: Option<std::path::PathBuf>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ClaudeOptions {
    program: Option<std::path::PathBuf>,
    permission_mode: Option<String>,
    extra_args: Vec<String>,
}

fn options<T: DeserializeOwned>(spec: &EngineSpec) -> Result<T, EngineError> {
    serde_json::from_value(Value::Object(spec.extra.clone()))
        .map_err(|_| EngineError::InvalidConfig("opciones extra desconocidas o inválidas".into()))
}

/// Construye un motor sin acceder a la red ni arrancar la CLI.
pub fn build_engine(spec: &EngineSpec) -> Result<Box<dyn Engine>, EngineError> {
    match spec.engine_id.as_str() {
        ENGINE_CLAUDE => {
            let extra: ClaudeOptions = options(spec)?;
            let mut config = ClaudeCodeConfig::from_env();
            config.program = extra.program.unwrap_or(config.program);
            config.model = spec.model.clone().or(config.model);
            config.permission_mode = extra.permission_mode.or(config.permission_mode);
            config.extra_args = extra.extra_args;
            config.config_dir = spec.config_home.clone();
            Ok(Box::new(ClaudeCodeEngine::new(config)))
        }
        ENGINE_CODEX => {
            let mut config: CodexConfig = options(spec)?;
            config.model = spec.model.clone().or(config.model);
            config.home = spec.config_home.clone();
            Ok(Box::new(CodexEngine::new(config)))
        }
        ENGINE_CODEX_APP => {
            let mut config: CodexAppConfig = options(spec)?;
            config.model = spec.model.clone().or(config.model);
            config.home = spec.config_home.clone();
            Ok(Box::new(CodexAppEngine::new(config)))
        }
        ENGINE_GROK => {
            let mut config: GrokConfig = options(spec)?;
            config.model = spec.model.clone().or(config.model);
            Ok(Box::new(GrokEngine::new(config)))
        }
        // ACP: el agente lo elige la configuración local (variables de entorno del daemon),
        // nunca la ficha del bot.
        ENGINE_ACP => {
            let config = AcpConfig::from_env().ok_or_else(|| {
                EngineError::Unavailable("falta OMABOT_ACP_COMMAND para el motor ACP".into())
            })?;
            Ok(Box::new(AcpEngine::from_config(ENGINE_ACP, config)?))
        }
        ENGINE_HERMES => Ok(Box::new(AcpEngine::from_config(
            ENGINE_HERMES,
            AcpConfig::hermes(),
        )?)),
        // opencode da herramientas (órdenes, ficheros, MCP de omaBOT) a modelos de API propios.
        ENGINE_OPENCODE => Ok(Box::new(AcpEngine::from_config(
            ENGINE_OPENCODE,
            AcpConfig::opencode(spec.model.clone()),
        )?)),
        #[cfg(feature = "debug-engine")]
        crate::ENGINE_FAKE => Ok(Box::new(crate::FakeEngine::new())),
        id => {
            let (id, default_url, needs_key) = match id {
                ENGINE_OPENAI_COMPAT => (ENGINE_OPENAI_COMPAT, None, false),
                ENGINE_OLLAMA => (ENGINE_OLLAMA, Some("http://localhost:11434/v1"), false),
                "lm-studio" => ("lm-studio", Some("http://localhost:1234/v1"), false),
                id => {
                    let Some(&(id, _, url)) = HOSTED_APIS.iter().find(|entry| entry.0 == id) else {
                        return Err(EngineError::InvalidConfig(
                            "identificador de motor desconocido".into(),
                        ));
                    };
                    (id, Some(url), true)
                }
            };
            let url =
                spec.base_url.as_deref().or(default_url).ok_or_else(|| {
                    EngineError::InvalidConfig("falta base_url para la API".into())
                })?;
            let model = spec
                .model
                .clone()
                .ok_or_else(|| EngineError::InvalidConfig("falta el modelo de la API".into()))?;
            if needs_key && spec.api_key.is_none() {
                return Err(EngineError::Unavailable("falta la clave de API".into()));
            }
            Ok(Box::new(OpenAiCompatEngine::with_id(
                id,
                url,
                model,
                spec.api_key.clone(),
            )?))
        }
    }
}

/// Sondea en paralelo las CLI y Ollama. Las API alojadas requieren una clave en la ficha del bot.
pub async fn detect_engines(claude_program: &Path, acp: Option<&AcpConfig>) -> Vec<EngineInfo> {
    let hermes_program = AcpConfig::hermes().program;
    let opencode_program = AcpConfig::opencode(None).program;
    let (claude, codex, grok, ollama, lm_studio, hermes, opencode, acp) = tokio::join!(
        probe_cli_with_hint(ENGINE_CLAUDE, "Claude Code", claude_program, PROBE_TIMEOUT),
        probe_cli_with_hint(ENGINE_CODEX, "Codex", Path::new("codex"), PROBE_TIMEOUT),
        probe_cli_with_hint(ENGINE_GROK, "Grok Build", Path::new("grok"), PROBE_TIMEOUT),
        probe_ollama(OLLAMA_URL),
        probe_lm_studio("http://localhost:1234/v1"),
        probe_cli_with_hint(
            ENGINE_HERMES,
            "Hermes (ACP)",
            &hermes_program,
            PROBE_TIMEOUT
        ),
        probe_cli_with_hint(
            ENGINE_OPENCODE,
            "opencode (ACP)",
            &opencode_program,
            PROBE_TIMEOUT
        ),
        async {
            match acp {
                Some(acp) => Some(probe_acp(acp).await),
                None => None,
            }
        },
    );
    // Codex por app-server (#369): misma CLI que `codex`, opcional y experimental.
    let codex_app = codex_app_info(&codex);
    let mut engines = vec![claude, codex, codex_app, grok, ollama, lm_studio];
    engines.push(hermes);
    engines.push(opencode);
    engines.extend(acp);
    engines.extend(HOSTED_APIS.map(|(id, name, _)| {
        EngineInfo::new(id, name, EngineKind::Api, EngineStatus::NeedsApiKey)
    }));
    #[cfg(feature = "debug-engine")]
    engines.push(EngineInfo::new(
        crate::ENGINE_FAKE,
        "Motor de pruebas",
        EngineKind::Cli,
        EngineStatus::Ready,
    ));
    engines
}

impl EngineInfo {
    /// Está instalado, pero no contestó dentro del plazo de la detección.
    pub fn timed_out(&self) -> bool {
        self.id != ENGINE_CODEX_APP && self.detail.as_deref() == Some(TIMED_OUT)
    }
}

/// Vuelve a sondear, con un plazo largo, una CLI que no contestó a tiempo. Devuelve su ficha y, con
/// Codex, también la de `codex-app`.
pub async fn probe_slow_engine(slow: &EngineInfo, claude_program: &Path) -> Vec<EngineInfo> {
    let program = match slow.id.as_str() {
        ENGINE_CLAUDE => claude_program.to_owned(),
        ENGINE_CODEX => "codex".into(),
        ENGINE_GROK => "grok".into(),
        ENGINE_HERMES => AcpConfig::hermes().program,
        ENGINE_OPENCODE => AcpConfig::opencode(None).program,
        _ => return Vec::new(),
    };
    let info = probe_cli_with_hint(&slow.id, &slow.display_name, &program, PATIENT_TIMEOUT).await;
    let app = (info.id == ENGINE_CODEX).then(|| codex_app_info(&info));
    std::iter::once(info).chain(app).collect()
}

/// `codex-app` usa la misma CLI que `codex`: hereda su estado, versión y login.
fn codex_app_info(codex: &EngineInfo) -> EngineInfo {
    let mut info = codex.clone();
    info.id = ENGINE_CODEX_APP.into();
    info.display_name = "Codex (app-server)".into();
    let note = "experimental: codex app-server, con aprobaciones por omaBOT";
    info.detail = Some(match &codex.detail {
        Some(detail) => format!("{note}; {detail}"),
        None => note.into(),
    });
    info
}

/// ACP no define una consulta común de versión ni de sesión.
async fn probe_acp(config: &AcpConfig) -> EngineInfo {
    let id = ENGINE_ACP;
    let name = "Agente ACP";
    match Search::for_user().resolve(&config.program) {
        Ok(_) => cli_info(
            id,
            name,
            EngineStatus::Unchecked,
            "Se encontró el agente; ACP no permite comprobar su versión ni su sesión de forma común.",
            "Comprueba el estado en la CLI del agente configurado en OMABOT_ACP_COMMAND.",
        ),
        Err(error) => lookup_failure(id, name, error),
    }
}

fn cli_info(id: &str, name: &str, status: EngineStatus, detail: &str, next: &str) -> EngineInfo {
    let mut info = EngineInfo::new(id, name, EngineKind::Cli, status);
    info.detail = Some(detail.into());
    info.next_step = Some(next.into());
    info
}

fn cli_broken(id: &str, name: &str, detail: &str, next: &str) -> EngineInfo {
    cli_info(
        id,
        name,
        EngineStatus::Broken {
            detail: detail.into(),
        },
        detail,
        next,
    )
}

fn lookup_failure(id: &str, name: &str, error: LookupError) -> EngineInfo {
    if matches!(error, LookupError::Missing) {
        // Nombra la CLI: los pasos de instalación pueden hablar de otras herramientas (#765).
        let detail = format!("No se encontró la CLI de {name} en las rutas de búsqueda.");
        cli_info(
            id,
            name,
            EngineStatus::NotInstalled,
            &detail,
            error.next_step(),
        )
    } else {
        cli_broken(id, name, &error.detail(), error.next_step())
    }
}

async fn cli_output(
    search: &Search,
    id: &str,
    program: &Path,
    args: &[&str],
    deadline: Instant,
) -> io::Result<std::process::Output> {
    cli_output_with_slots(search, id, program, args, deadline, &PROBE_SLOTS).await
}

async fn cli_output_with_slots(
    search: &Search,
    id: &str,
    program: &Path,
    args: &[&str],
    deadline: Instant,
    slots: &'static tokio::sync::Semaphore,
) -> io::Result<std::process::Output> {
    let slot = before_probe_deadline(deadline, slots.acquire())
        .await?
        .map_err(io::Error::other)?;
    let mut command = probe_command(search, program, id);
    command.env("LC_ALL", "C");
    command
        .args(args)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::process::isolate(&mut command);
    // Si se cancela la petición, la sonda conserva su plaza hasta limpiar el hijo.
    let mut worker = tokio::spawn(async move {
        let _slot = slot;
        if Instant::now() >= deadline {
            return Err(probe_timeout());
        }
        let mut child = command.spawn()?;
        #[cfg(unix)]
        let group = crate::process::ProcessGroup::of(&child);
        let result = before_probe_deadline(deadline, async {
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("falta stdout"))?;
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("falta stderr"))?;
            let (stdout, stderr) = tokio::try_join!(probe_pipe(stdout), probe_pipe(stderr))?;
            #[cfg(unix)]
            {
                group.observe_exit().await?;
                Ok((stdout, stderr))
            }
            #[cfg(not(unix))]
            {
                let status = child.wait().await?;
                Ok((stdout, stderr, status))
            }
        })
        .await
        .and_then(|result| result);
        #[cfg(unix)]
        let (stdout, stderr, status) = {
            let status = group.reap_probe(&mut child).await;
            let (stdout, stderr) = result?;
            (stdout, stderr, status?)
        };
        #[cfg(not(unix))]
        let (stdout, stderr, status) = {
            if result.is_err() {
                let _ = child.kill().await;
            }
            let status = child.wait().await?;
            let (stdout, stderr) = result?;
            (stdout, stderr, status)
        };
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    });
    match timeout_at(deadline, &mut worker).await {
        Ok(result) => result.map_err(io::Error::other)?,
        Err(_) => {
            // El worker es dueño del hijo y del grupo. Al vencer el plazo conserva la
            // responsabilidad de matarlos y recoger al líder antes de devolver el timeout.
            let _ = worker.await;
            Err(probe_timeout())
        }
    }
}

fn probe_timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "se agotó el plazo de la sonda")
}

async fn before_probe_deadline<T>(
    deadline: Instant,
    future: impl Future<Output = T>,
) -> io::Result<T> {
    timeout_at(deadline, future)
        .await
        .map_err(|_| probe_timeout())
}

async fn probe_pipe(pipe: impl tokio::io::AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut bytes = Vec::new();
    pipe.take(MAX_PROBE_OUTPUT + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_PROBE_OUTPUT {
        return Err(io::Error::other(
            "la CLI excedió el límite de salida de la sonda",
        ));
    }
    Ok(bytes)
}
/// [`probe_cli_in`] más el comando sugerido para instalarla o actualizarla (#230).
async fn probe_cli_with_hint(
    id: &str,
    name: &str,
    program: &Path,
    probe_timeout: Duration,
) -> EngineInfo {
    let mut info = probe_cli_in(&Search::for_user(), id, name, program, probe_timeout).await;
    let installed = info.status != EngineStatus::NotInstalled;
    let (hint, manual) = crate::install::install_hint(id, program, installed).await;
    info.install = hint;
    if !installed {
        let install = match &info.install {
            Some(hint) => {
                let note = hint
                    .note
                    .as_deref()
                    .map_or_else(String::new, |note| format!(" {note}"));
                Some(format!(
                    "Si no, instala la CLI con `{}` y vuelve a comprobar.{note}",
                    hint.command,
                ))
            }
            None => manual,
        };
        if let Some(install) = install {
            info.next_step = Some(format!(
                "Si ya lo instalaste, enlaza el ejecutable real desde ~/.local/bin. {install}",
            ));
        }
    }
    info
}

fn cli_timed_out(id: &str, name: &str, version: Option<String>) -> EngineInfo {
    let mut info = cli_info(
        id,
        name,
        EngineStatus::Unchecked,
        TIMED_OUT,
        "Puedes volver a comprobarlo.",
    );
    // Un plazo agotado no equivale a una CLI verificada sin sonda de sesión.
    info.available = false;
    info.version = version;
    info
}

async fn probe_cli_in(
    search: &Search,
    id: &str,
    name: &str,
    program: &Path,
    probe_timeout: Duration,
) -> EngineInfo {
    // Versión y sesión comparten presupuesto, incluida la cola y la recogida.
    let deadline = Instant::now() + probe_timeout;
    let program = match search.resolve(program) {
        Ok(program) => program,
        Err(error) => return lookup_failure(id, name, error),
    };
    let output = match cli_output(search, id, &program, &["--version"], deadline).await {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // No publicar la salida de una CLI: puede incluir configuración o secretos.
            if stderr.contains("node") && stderr.contains("No such file or directory") {
                return cli_broken(
                    id,
                    name,
                    "El ejecutable se encontró, pero no encuentra Node.js.",
                    "Instala Node.js en el sistema o con mise y vuelve a comprobar.",
                );
            }
            if stderr.contains("shim fallback recursion") {
                return cli_broken(
                    id,
                    name,
                    "El wrapper de mise se invoca a sí mismo.",
                    "Enlaza el ejecutable real del motor desde ~/.local/bin en vez del shim de mise.",
                );
            }
            let detail = format!(
                "El ejecutable se encontró, pero --version falló ({}).",
                output.status
            );
            return cli_broken(
                id,
                name,
                &detail,
                "Ejecuta la CLI con --version en tu terminal y corrige el error que indique.",
            );
        }
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return cli_timed_out(id, name, None);
        }
        Err(error) => {
            let (detail, next) = match error.kind() {
                io::ErrorKind::NotFound => (
                    "El ejecutable se encontró, pero no se pudo abrir su intérprete o cargador.",
                    "Reinstala la CLI y su intérprete, y vuelve a comprobar.",
                ),
                io::ErrorKind::PermissionDenied => (
                    "El sistema no permitió arrancar el ejecutable.",
                    "Revisa los permisos de ejecución y que el disco permita ejecutar programas.",
                ),
                _ => (
                    "No se pudo arrancar el ejecutable para comprobar su versión.",
                    "Prueba --version en tu terminal o reinstala la CLI.",
                ),
            };
            return cli_broken(id, name, detail, next);
        }
    };
    let version = version_number(&output.stdout);
    let login_args: Option<&[&str]> = match id {
        ENGINE_CLAUDE => Some(&["auth", "status"]),
        ENGINE_CODEX => Some(&["login", "status"]),
        _ => None,
    };
    let login = if let Some(args) = login_args {
        match cli_output(search, id, &program, args, deadline).await {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                return cli_timed_out(id, name, version);
            }
            Err(_) => None,
            Ok(output) if id == ENGINE_CLAUDE => claude_login(output.status.code(), &output.stdout),
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                codex_login(output.status.code(), stdout.lines().chain(stderr.lines()))
            }
        }
    } else {
        None
    };
    let mut info = match login {
        Some(true) => cli_info(
            id,
            name,
            EngineStatus::Ready,
            "Sesión personal comprobada con la CLI configurada. La sesión efectiva de cada bot no se ha comprobado.",
            "Si el turno no arranca, comprueba el programa y las credenciales configuradas para ese bot.",
        ),
        Some(false) => cli_info(
            id,
            name,
            EngineStatus::NeedsLogin,
            "La CLI configurada está instalada, pero no hay sesión personal iniciada. La sesión efectiva de cada bot no se ha comprobado.",
            if id == ENGINE_CODEX {
                "Ejecuta codex login y vuelve a comprobar."
            } else {
                "Ejecuta claude auth login y vuelve a comprobar."
            },
        ),
        None => cli_info(
            id,
            name,
            EngineStatus::Unchecked,
            if id == ENGINE_HERMES {
                "CLI instalada; no se puede comprobar la sesión. La memoria externa es de Hermes y omaBOT no la copia."
            } else {
                "CLI instalada; no se puede comprobar la sesión."
            },
            "Comprueba el inicio de sesión desde la propia CLI del motor.",
        ),
    };
    info.personal_session_only = login.is_some();
    info.version = version;
    if id == ENGINE_CODEX && info.available {
        info.models = codex_catalog().await;
    }
    info
}

fn claude_login(code: Option<i32>, stdout: &[u8]) -> Option<bool> {
    #[derive(Deserialize)]
    struct LoginStatus {
        #[serde(rename = "loggedIn")]
        logged_in: bool,
    }
    let LoginStatus { logged_in } = serde_json::from_slice(stdout).ok()?;
    match (code, logged_in) {
        (Some(0), true) | (Some(1), false) => Some(logged_in),
        _ => None,
    }
}

fn codex_login<'a>(code: Option<i32>, lines: impl Iterator<Item = &'a str>) -> Option<bool> {
    for line in lines.map(str::trim) {
        match (code, line) {
            (Some(1), "Not logged in") => return Some(false),
            (Some(0), "Logged in using ChatGPT" | "Logged in using an API key") => {
                return Some(true);
            }
            (Some(0), line)
                if line.starts_with("Logged in using an API key - ")
                    || line.starts_with("API key configured - ") =>
            {
                return Some(true);
            }
            _ => {}
        }
    }
    None
}

fn version_number(stdout: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(stdout).ok()?.lines().next()?;
    line.split_ascii_whitespace()
        .find(|word| {
            let number = word.trim_start_matches('v');
            (3..=32).contains(&number.len())
                && number.split('.').count() >= 2
                && number
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_owned)
}

/// Solo la lista visible que la propia CLI ya obtuvo para la cuenta. No cargar el
/// resto de la configuración personal ni usar el catálogo de otra cuenta al cerrar sesión.
async fn codex_catalog() -> Vec<ModelInfo> {
    use tokio::io::AsyncReadExt;
    const MAX_CATALOG: u64 = 4 * 1024 * 1024;
    let Some(home) = crate::homes::personal_home(ENGINE_CODEX) else {
        return Vec::new();
    };
    let read = async {
        let path = home.join("models_cache.json");
        if !tokio::fs::metadata(&path)
            .await
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_CATALOG)
        {
            return None;
        }
        let mut bytes = Vec::new();
        tokio::fs::File::open(path)
            .await
            .ok()?
            .take(MAX_CATALOG + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        Some(codex_models(&bytes))
    };
    timeout(PROBE_TIMEOUT, read)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn codex_models(bytes: &[u8]) -> Vec<ModelInfo> {
    #[derive(Deserialize)]
    struct CachedCatalog {
        models: Vec<CachedModel>,
    }
    #[derive(Deserialize)]
    struct CachedModel {
        slug: String,
        display_name: String,
        visibility: String,
    }
    let Ok(catalog) = serde_json::from_slice::<CachedCatalog>(bytes) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    catalog
        .models
        .into_iter()
        .filter(|model| {
            model.visibility == "list"
                && !model.slug.is_empty()
                && model.slug.len() <= 200
                && model
                    .slug
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && seen.insert(model.slug.clone())
        })
        .map(|model| ModelInfo {
            id: model.slug,
            display_name: model.display_name,
        })
        .collect()
}

#[derive(Deserialize)]
struct OllamaTags {
    models: Vec<OllamaModel>,
}

#[derive(Deserialize)]
struct OllamaModel {
    name: String,
}

async fn probe_ollama(base_url: &str) -> EngineInfo {
    probe_ollama_with_timeout(base_url, PROBE_TIMEOUT).await
}

async fn probe_ollama_with_timeout(base_url: &str, probe_timeout: Duration) -> EngineInfo {
    let probe = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        client
            .get(format!("{base_url}/api/tags"))
            .send()
            .await?
            .error_for_status()?
            .json::<OllamaTags>()
            .await
    };
    match timeout(probe_timeout, probe).await {
        Err(_) => ollama_unavailable(
            "Ollama no respondió en 750 ms; puede que el servicio esté iniciándose o bloqueado.",
            "Inicia el servicio con `ollama serve` y vuelve a comprobar. Si ya está activo, revisa `systemctl --user status ollama`.",
        ),
        Ok(Err(error)) if error.is_connect() => ollama_unavailable(
            "No se pudo conectar con Ollama en localhost:11434; el servicio local no está disponible.",
            "Inicia Ollama con `ollama serve` y vuelve a comprobar que escucha en el puerto 11434.",
        ),
        Ok(Err(_)) => ollama_unavailable(
            "Ollama respondió con un error al consultar su lista de modelos (/api/tags).",
            "Comprueba el servicio con `ollama list`; reinícialo con `ollama serve` si no responde.",
        ),
        Ok(Ok(tags)) => {
            let mut info = EngineInfo::new(
                ENGINE_OLLAMA,
                "Ollama",
                EngineKind::Api,
                EngineStatus::Ready,
            );
            info.models = tags
                .models
                .into_iter()
                .map(|model| ModelInfo {
                    display_name: model.name.clone(),
                    id: model.name,
                })
                .collect();
            if info.models.is_empty() {
                info.detail = Some("Ollama está activo, pero no hay modelos descargados.".into());
                info.next_step = Some(
                    "Descarga un modelo con `ollama pull llama3.2` y vuelve a comprobar.".into(),
                );
            }
            info
        }
    }
}

fn ollama_unavailable(detail: &str, next_step: &str) -> EngineInfo {
    let mut info = EngineInfo::new(
        ENGINE_OLLAMA,
        "Ollama",
        EngineKind::Api,
        EngineStatus::Broken {
            detail: detail.into(),
        },
    );
    info.next_step = Some(next_step.into());
    info
}

async fn probe_lm_studio(base_url: &str) -> EngineInfo {
    #[derive(Deserialize)]
    struct Models {
        data: Vec<Model>,
    }
    #[derive(Deserialize)]
    struct Model {
        id: String,
    }
    let probe = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        client
            .get(format!("{base_url}/models"))
            .send()
            .await?
            .error_for_status()?
            .json::<Models>()
            .await
    };
    let mut info = EngineInfo::new(
        "lm-studio",
        "LM Studio",
        EngineKind::Api,
        EngineStatus::Broken {
            detail: "No se pudo consultar /v1/models en el servicio local de LM Studio".into(),
        },
    );
    if let Ok(Ok(models)) = timeout(PROBE_TIMEOUT, probe).await {
        info.available = true;
        info.status = EngineStatus::Ready;
        info.detail = None;
        info.models = models
            .data
            .into_iter()
            .map(|m| ModelInfo {
                display_name: m.id.clone(),
                id: m.id,
            })
            .collect();
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    #[cfg(target_os = "linux")]
    const TEST_PROBE_TIMEOUT: Duration = Duration::from_secs(30);

    #[tokio::test]
    async fn probe_stream_enforces_output_limit() {
        assert!(probe_pipe(tokio::io::repeat(0)).await.is_err());
        assert_eq!(probe_pipe(&b"1.2.3"[..]).await.unwrap(), b"1.2.3");
    }

    #[tokio::test]
    async fn probe_deadline_includes_waiting_for_a_slot() {
        let slots = tokio::sync::Semaphore::new(1);
        let _slot = slots.acquire().await.unwrap();
        let deadline = Instant::now() + Duration::from_millis(10);
        let error = before_probe_deadline(deadline, slots.acquire())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn probe_times_out_with_a_child_holding_the_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("wrapper");
        crate::process::tests::write_script(&wrapper, "#!/bin/sh\n/bin/sleep 30 &\n");
        let search = Search::default();
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let probe = || cli_output(&search, ENGINE_CLAUDE, &wrapper, &["--version"], deadline);
        let result = timeout(Duration::from_secs(8), async {
            tokio::join!(probe(), probe(), probe())
        })
        .await
        .unwrap();
        for error in [result.0, result.1, result.2] {
            assert_eq!(error.unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn probe_timeout_waits_until_its_child_group_is_cleaned() {
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("wrapper");
        let pid_file = dir.path().join("child-pid");
        crate::process::tests::write_script(
            &wrapper,
            &format!(
                "#!/bin/sh\n/bin/sleep 30 >/dev/null 2>&1 &\necho $! > '{}'\nwait\n",
                pid_file.display()
            ),
        );

        let result = cli_output_with_slots(
            &Search::default(),
            ENGINE_CLAUDE,
            &wrapper,
            &[],
            Instant::now() + Duration::from_secs(2),
            &SLOTS,
        )
        .await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let pid: u32 = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let stopped = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit_once(") ")
                .is_some_and(|(_, tail)| tail.starts_with("Z ") || tail.starts_with("X ")),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        assert!(stopped, "la sonda devolvió timeout con el hijo {pid} vivo");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn successful_probe_cleans_up_child_that_closed_its_pipes() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("wrapper");
        crate::process::tests::write_script(
            &wrapper,
            "#!/bin/sh\n/bin/sleep 30 >/dev/null 2>&1 &\nprintf '%s\\n' \"$!\"\nexit 0\n",
        );
        let output = cli_output(
            &Search::default(),
            ENGINE_CLAUDE,
            &wrapper,
            &[],
            Instant::now() + Duration::from_secs(3),
        )
        .await
        .unwrap();
        assert!(output.status.success());
        let pid: u32 = std::str::from_utf8(&output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        timeout(Duration::from_secs(2), async {
            loop {
                match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                    // El proceso ya no puede ejecutar, aunque su nuevo padre
                    // todavía no lo haya recogido.
                    Ok(stat)
                        if stat
                            .rsplit_once(") ")
                            .is_some_and(|(_, tail)| tail.starts_with("Z ")) =>
                    {
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                    Err(error) => panic!("{error}"),
                    Ok(_) => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("el auxiliar de una sonda exitosa sigue vivo");
    }

    #[test]
    fn codex_login_requires_a_known_local_status() {
        for (code, message, expected) in [
            (0, "Logged in using ChatGPT", Some(true)),
            (0, "API key configured - valor-ficticio", Some(true)),
            (1, "Not logged in", Some(false)),
            (0, "Not logged in", None),
            (1, "Error checking login status", None),
            (0, "Salida desconocida", None),
        ] {
            assert_eq!(codex_login(Some(code), message.lines()), expected);
        }
    }

    #[test]
    fn codex_catalog_only_offers_visible_unique_models() {
        let models = codex_models(
            br#"{"models":[
            {"slug":"modelo-prueba","display_name":"Prueba","visibility":"list"},
            {"slug":"modelo-prueba","display_name":"Repetido","visibility":"list"},
            {"slug":"interno","display_name":"Interno","visibility":"hide"}
        ]}"#,
        );
        assert_eq!(
            models,
            vec![ModelInfo {
                id: "modelo-prueba".into(),
                display_name: "Prueba".into()
            }]
        );
        assert!(codex_models(b"roto").is_empty());
    }

    #[tokio::test]
    async fn lm_studio_lists_the_models_of_its_local_service() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "modelo-ficticio"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let info = probe_lm_studio(&format!("{}/v1", server.uri())).await;
        assert!(info.available);
        assert_eq!(info.models[0].id, "modelo-ficticio");
    }

    #[test]
    fn specs_round_trip_without_credentials() {
        let spec = EngineSpec {
            engine_id: ENGINE_OPENAI_COMPAT.into(),
            model: Some("local".into()),
            base_url: Some("http://localhost:1234/v1".into()),
            api_key: Some(Secret::new("mock-token")),
            ..EngineSpec::default()
        };
        let json = serde_json::to_string(&spec).unwrap();
        assert!(!json.contains("api_key"));
        assert!(!format!("{spec:?}").contains("mock-token"));
        let restored: EngineSpec = serde_json::from_str(&json).unwrap();
        assert!(restored.api_key.is_none());
        assert_eq!(
            build_engine(&restored).unwrap().name(),
            ENGINE_OPENAI_COMPAT
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn grok_shim_failure_preserves_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("grok");
        let diagnostic = "mise ERROR shim fallback recursion detected for grok";
        crate::process::tests::write_script(
            &executable,
            &format!("#!/bin/sh\necho '{diagnostic}' >&2\nexit 1\n"),
        );

        let info = probe_cli_in(
            &Search::default(),
            ENGINE_GROK,
            "Grok Build",
            &executable,
            TEST_PROBE_TIMEOUT,
        )
        .await;
        assert!(!info.available);
        assert_eq!(info.version, None);
        assert_eq!(
            info.status,
            EngineStatus::Broken {
                detail: "El wrapper de mise se invoca a sí mismo.".into()
            }
        );
        assert!(info.next_step.unwrap().contains("ejecutable real"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn recheck_finds_new_engine_runtime_and_login() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bin = home.join(".local/bin");
        let runtime = home.join(".local/share/mise/installs/node/26.0.0/bin");
        let program = Path::new("claude-double");
        let check = async |search: &Search| {
            probe_cli_in(
                search,
                ENGINE_CLAUDE,
                "Claude Code",
                program,
                TEST_PROBE_TIMEOUT,
            )
            .await
        };
        let missing = check(&Search::new(Some(home), None, |_| None)).await;
        assert_eq!(missing.status, EngineStatus::NotInstalled);
        // Nombra la CLI del motor, no otras herramientas (#765).
        assert_eq!(
            missing.detail.as_deref(),
            Some("No se encontró la CLI de Claude Code en las rutas de búsqueda.")
        );

        std::fs::create_dir_all(&bin).unwrap();
        crate::process::tests::write_script(&bin.join(program), "#!/usr/bin/env node\n");
        let info = check(&Search::new(Some(home), None, |_| None)).await;
        assert!(matches!(info.status, EngineStatus::Broken { .. }));
        assert!(info.detail.unwrap().contains("Node.js"));

        std::fs::create_dir_all(&runtime).unwrap();
        crate::process::tests::write_script(
            &runtime.join("node"),
            "#!/bin/sh\ncase \"$2 $3\" in\n'--version ') echo '1.2.3 doble';;\n'auth status') echo '{\"loggedIn\":false}'; exit 1;;\nesac\n",
        );
        let search = Search::new(Some(home), None, |_| None);
        let info = check(&search).await;
        assert_eq!(info.status, EngineStatus::NeedsLogin);
        assert!(info.personal_session_only);
        assert_eq!(info.version.as_deref(), Some("1.2.3"));

        crate::process::tests::write_script(
            &runtime.join("node"),
            "#!/bin/sh\ncase \"$2 $3\" in\n'--version ') echo '1.2.3 doble';;\n'auth status') echo '{\"loggedIn\":true,\"test_secret\":\"no-divulgar\"}';;\nesac\n",
        );
        let info = check(&search).await;
        assert_eq!(info.status, EngineStatus::Ready);
        assert!(info.personal_session_only);
        assert!(
            !serde_json::to_string(&info)
                .unwrap()
                .contains("no-divulgar")
        );
    }

    /// Con un `hermes-acp` sintético en un directorio temporal: nunca se busca el real.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn hermes_probe_reports_version_and_external_memory() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("hermes-acp");
        let search = Search::default();
        let check = || {
            probe_cli_in(
                &search,
                ENGINE_HERMES,
                "Hermes (ACP)",
                &program,
                TEST_PROBE_TIMEOUT,
            )
        };
        let info = check().await;
        assert_eq!(info.status, EngineStatus::NotInstalled);

        crate::process::tests::write_script(
            &program,
            "#!/bin/sh\n[ \"$*\" = --version ] || exit 9\necho 'hermes-acp 0.0.0'\n",
        );
        let info = check().await;
        assert_eq!(info.status, EngineStatus::Unchecked);
        assert!(info.available);
        assert_eq!(info.version.as_deref(), Some("0.0.0"));
        let detail = info.detail.unwrap();
        assert!(detail.contains("memoria externa"), "{detail}");
        assert!(
            detail.contains("no se puede comprobar la sesión"),
            "{detail}"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn cli_probe_timeout_is_retryable_not_broken() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("hermes-acp");
        crate::process::tests::write_script(&program, "#!/bin/sh\nexec /bin/sleep 30\n");
        let info = probe_cli_in(
            &Search::default(),
            ENGINE_HERMES,
            "Hermes (ACP)",
            &program,
            Duration::from_millis(10),
        )
        .await;
        assert_eq!(info.status, EngineStatus::Unchecked);
        assert!(!info.available);
        assert_eq!(
            info.detail.as_deref(),
            Some("El motor no respondió a tiempo.")
        );
        assert_eq!(
            info.next_step.as_deref(),
            Some("Puedes volver a comprobarlo.")
        );
    }

    #[tokio::test]
    async fn ollama_discovers_local_models() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/tags"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "models": [{"name": "local:latest", "model": "local:latest"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let info = probe_ollama(&server.uri()).await;
        assert!(info.available, "{info:?}");
        assert_eq!(info.models[0].id, "local:latest");
        assert_eq!(info.status, EngineStatus::Ready);
    }

    #[tokio::test]
    async fn ollama_without_models_suggests_download_command() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/tags"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "models": []
            })))
            .expect(1)
            .mount(&server)
            .await;

        let info = probe_ollama(&server.uri()).await;

        assert_eq!(info.status, EngineStatus::Ready);
        assert!(info.models.is_empty());
        assert_eq!(
            info.detail.as_deref(),
            Some("Ollama está activo, pero no hay modelos descargados.")
        );
        assert!(info.next_step.unwrap().contains("ollama pull llama3.2"));
    }

    #[tokio::test]
    async fn ollama_http_error_has_recovery_step() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/tags"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;

        let info = probe_ollama(&server.uri()).await;

        assert!(matches!(info.status, EngineStatus::Broken { .. }));
        assert!(info.detail.unwrap().contains("/api/tags"));
        assert!(info.next_step.unwrap().contains("ollama list"));
    }

    #[tokio::test]
    async fn ollama_timeout_is_reported_as_unavailable_without_waiting_for_server() {
        const PROBE_TIMEOUT: Duration = Duration::from_millis(300);
        const SERVER_DELAY: Duration = Duration::from_secs(5);

        // El servidor anota cuándo recibe la petición, antes de aplicar el
        // retardo de la respuesta.
        let arrived_at = Arc::new(Mutex::new(None::<Instant>));
        let server = MockServer::start().await;
        let recorder = Arc::clone(&arrived_at);
        Mock::given(method("GET"))
            .and(path("/api/tags"))
            .respond_with(move |_: &wiremock::Request| {
                recorder.lock().unwrap().get_or_insert_with(Instant::now);
                ResponseTemplate::new(200).set_delay(SERVER_DELAY)
            })
            .expect(1)
            .mount(&server)
            .await;

        // El plazo deja margen de sobra para conectar y enviar la petición aunque
        // la máquina esté cargada; la respuesta llega mucho después de la cota.
        let started = Instant::now();
        let info = probe_ollama_with_timeout(&server.uri(), PROBE_TIMEOUT).await;
        let elapsed = started.elapsed();

        // La llegada se lee justo al acabar la sonda, sin esperar más: una
        // petición tardía no cuenta. Tuvo que llegar antes de que venciera el
        // plazo, es decir, con la sonda esperando una respuesta que descartó.
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "el servidor tiene que haber recibido justo una petición al acabar la sonda"
        );
        let arrived_at = arrived_at
            .lock()
            .unwrap()
            .expect("la petición de la sonda no llegó al servidor antes de que acabara");
        assert!(
            arrived_at.duration_since(started) < PROBE_TIMEOUT,
            "la petición llegó después de que venciera el plazo de la sonda"
        );
        assert!(elapsed < Duration::from_secs(2));
        assert!(elapsed < SERVER_DELAY);
        assert!(matches!(info.status, EngineStatus::Broken { .. }));
        assert!(info.detail.unwrap().contains("no respondió"));
    }
}
