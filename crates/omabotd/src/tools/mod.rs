//! Herramientas de los bots y su puente MCP.
//!
//! ```text
//! motor (claude, codex…) ──stdio MCP──▶ omabotd mcp --bot <id> ──socket──▶ omabotd
//!                                        (token en el entorno)    tool_list / tool_call
//! ```
//!
//! - [`registry`]: qué herramientas hay (nombre, descripción, esquema y manejador).
//! - [`permissions`]: qué herramientas dan las capacidades de cada bot (`Bot::capabilities`,
//!   guardadas en el store; provisional hasta `sec-perms`).
//! - [`tokens`]: tokens efímeros por turno que identifican al bot ante el daemon.
//! - `crate::mcp`: el servidor MCP por stdio que lanza el motor.
//!
//! Ver `docs/herramientas.md`.

mod ask;
mod assign;
pub(crate) mod automatic_permissions;
pub(crate) mod bots;
pub(crate) mod browser;
mod channels;
mod designs;
pub(crate) mod dev;
mod dispatch;
pub(crate) mod engine_approval;
mod files;
pub(crate) mod forge;
mod local_notes;
mod memory;
mod pages;
pub(crate) mod permissions;
mod ping;
mod plan;
mod profile;
mod quick_permission;
mod registry;
mod review;
mod routines;
mod search;
mod secrets;
mod skills;
mod suggestions;
pub(crate) mod tasks;
mod tokens;
mod vault;
mod web;
mod work_inbox;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use omabot_engines::{McpServer, Turn};
use omabot_proto::{
    Bot, BotId, ClientMessage, ENV_TOOL_TOKEN, ErrorCode, Reply, Request, ServerMessage, ToolToken,
    to_line,
};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::hub::Hub;

pub(crate) use dev::task_prompt;
pub(crate) use permissions::allows;
pub use registry::{Registry, Tool, ToolCtx, ToolOutput};
pub(crate) use suggestions::SUGGESTION_TOOL;
pub use tokens::{Grant, Tokens};

/// Nombre del servidor MCP de omaBOT dentro de cada motor (`mcp__omabot__…` en Claude).
pub const MCP_SERVER_NAME: &str = "omabot";

/// Herramienta interna que responde a las peticiones de permiso del motor (#70). No la da
/// ninguna capacidad ni sale en `tool_list`: solo la usa Claude Code con
/// `--permission-prompt-tool` en los turnos con el puente encendido.
pub const APPROVAL_PROMPT_TOOL: &str = "approval_prompt";

use crate::hub::approval_writer::Sample;
use std::cell::RefCell;

tokio::task_local! {
    static APPROVAL_SAMPLE: RefCell<Option<Sample>>;
}

fn stage_approval_sample(sample: Sample) {
    let _ = APPROVAL_SAMPLE.try_with(|slot| slot.replace(Some(sample)));
}

/// Variable que fuerza el ejecutable que sirve MCP (por defecto, el propio `omabotd`).
pub const ENV_MCP_BIN: &str = "OMABOT_MCP_BIN";

/// Estado de las herramientas del daemon. Vive en el `Hub`.
pub struct ToolHost {
    registry: Registry,
    tokens: Tokens,
    /// Socket al que se conecta el puente: el de herramientas, no el principal (#113).
    socket_path: PathBuf,
    /// Ejecutable con el subcomando `mcp`.
    program: Mutex<PathBuf>,
    /// Peticiones de permiso que el agente puede retirar (#189).
    withdrawals: engine_approval::Withdrawals,
}

impl ToolHost {
    pub fn new(socket_path: PathBuf) -> Self {
        let program = std::env::var_os(ENV_MCP_BIN)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| PathBuf::from("omabotd"));
        let mut registry = Registry::default();
        registry.register(ping::tool());
        registry.register(ask::tool());
        registry.register(files::tool());
        registry.register(channels::tool());
        registry.register(pages::tool());
        registry.register(work_inbox::tool());
        registry.register(designs::tool());
        registry.register(profile::tool());
        for tool in [
            bots::tools(),
            tasks::tools(),
            forge::tools(),
            review::tools(),
            assign::tools(),
            plan::tools(),
            dev::tools(),
            memory::tools(),
            engine_approval::tools(),
            routines::tools(),
            search::tools(),
            dispatch::tools(),
            suggestions::tools(),
            skills::tools(),
            secrets::tools(),
            vault::tools(),
            vec![local_notes::tool()],
            web::tools(),
            browser::tools(),
        ]
        .into_iter()
        .flatten()
        {
            registry.register(tool);
        }
        Self {
            registry,
            tokens: Tokens::default(),
            socket_path,
            program: Mutex::new(program),
            withdrawals: Default::default(),
        }
    }

    pub fn set_program(&self, program: PathBuf) {
        *self.program.lock().unwrap_or_else(|p| p.into_inner()) = program;
    }

    /// ¿Hay una herramienta de omaBOT con ese nombre?
    pub(crate) fn has_tool(&self, name: &str) -> bool {
        self.registry.get(name).is_some()
    }

    /// Tokens de herramientas vivos (para la redacción de secretos).
    pub(crate) fn live_tokens(&self) -> Vec<String> {
        self.tokens.live_values()
    }

    /// Herramientas que `bot` puede usar según sus capacidades (nunca la de permisos del
    /// motor, que no es de ninguna capacidad).
    fn allowed_for<'a>(&'a self, bot: &'a Bot) -> impl Iterator<Item = &'a Tool> + 'a {
        self.registry.iter().filter(move |t| {
            t.name != APPROVAL_PROMPT_TOOL && permissions::allows(&bot.capabilities, t.name)
        })
    }

    /// Acuña un token para `bot` y describe el servidor MCP que lo usa.
    pub fn open_session(&self, bot: &Bot) -> std::io::Result<ToolSession> {
        self.open_session_with(bot, false)
    }

    /// Como [`Self::open_session`]; con `bridge`, el servidor lleva además la herramienta de
    /// permisos del motor (#70).
    pub fn open_session_with(&self, bot: &Bot, bridge: bool) -> std::io::Result<ToolSession> {
        self.open_session_ttl(bot, bridge, tokens::MAX_TOKEN_TTL)
    }

    /// Sesión de herramientas para la terminal de la persona (#313): sin puente de permisos y
    /// con un token que vive `ttl` como mucho. `None` si el bot no tiene herramientas.
    pub fn open_terminal_session(
        &self,
        bot: &Bot,
        ttl: std::time::Duration,
    ) -> std::io::Result<Option<ToolSession>> {
        if self.allowed_for(bot).next().is_none() {
            return Ok(None);
        }
        self.open_session_ttl(bot, false, ttl.min(tokens::MAX_TOKEN_TTL))
            .map(Some)
    }

    /// Herramientas de `bot` en un turno de ronda (#219): las de sus capacidades que solo
    /// leen o proponen ([`permissions::ROUND_TOOLS`]).
    fn round_tools_for<'a>(&'a self, bot: &'a Bot) -> impl Iterator<Item = &'a Tool> + 'a {
        self.allowed_for(bot)
            .filter(|t| permissions::round_allows(t.name))
    }

    /// Prepara un turno de ronda (#219): servidor MCP con un token de ronda, que solo deja
    /// leer y proponer, y sin puente de permisos (nada que aprobar).
    pub fn attach_round(&self, bot: &Bot, mut turn: Turn) -> (Turn, Option<ToolSession>) {
        if self.round_tools_for(bot).next().is_none() {
            return (turn, None);
        }
        let session = self
            .tokens
            .mint_round(bot.id, tokens::MAX_TOKEN_TTL)
            .map(|grant| self.session(bot, grant, false, true));
        match session {
            Ok(session) => {
                turn.mcp_servers.push(session.server.clone());
                (turn, Some(session))
            }
            Err(e) => {
                tracing::warn!(bot = %bot.id, "ronda sin herramientas: {e}");
                (turn, None)
            }
        }
    }

    fn open_session_ttl(
        &self,
        bot: &Bot,
        bridge: bool,
        ttl: std::time::Duration,
    ) -> std::io::Result<ToolSession> {
        self.open_session_narrowed(bot, bridge, ttl, None)
    }

    fn open_session_narrowed(
        &self,
        bot: &Bot,
        bridge: bool,
        ttl: std::time::Duration,
        only: Option<Vec<String>>,
    ) -> std::io::Result<ToolSession> {
        let grant = self.tokens.mint_narrowed(bot.id, ttl, bridge, only)?;
        Ok(self.session(bot, grant, bridge, false))
    }

    fn session(&self, bot: &Bot, grant: Grant, bridge: bool, round: bool) -> ToolSession {
        let program = self
            .program
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let server = McpServer {
            name: MCP_SERVER_NAME.to_owned(),
            command: program,
            args: vec![
                "mcp".into(),
                "--bot".into(),
                bot.id.to_string(),
                "--socket".into(),
                self.socket_path.to_string_lossy().into_owned(),
            ],
            env: vec![(ENV_TOOL_TOKEN.to_owned(), grant.token().expose().to_owned())],
            tools: if round {
                self.round_tools_for(bot)
                    .map(|t| t.name.to_owned())
                    .collect()
            } else {
                self.allowed_for(bot).map(|t| t.name.to_owned()).collect()
            },
            permission_prompt_tool: bridge.then(|| APPROVAL_PROMPT_TOOL.to_owned()),
        };
        ToolSession {
            server,
            _grant: grant,
        }
    }

    /// Prepara el turno de `bot`: si tiene alguna herramienta permitida o lleva el puente de
    /// permisos del motor (`bridge`, #70), le añade el servidor MCP de omaBOT. La sesión
    /// devuelta revoca el token al soltarse: hay que mantenerla viva hasta que acabe el turno.
    #[cfg(test)]
    pub fn attach(&self, bot: &Bot, turn: Turn, bridge: bool) -> (Turn, Option<ToolSession>) {
        self.attach_narrowed(bot, turn, bridge, None)
    }

    /// Como [`Self::attach`]; con `only` (turno de rutina con herramientas propias, #354), el
    /// token estrecha las capacidades del bot en cada uso, aunque se lean de nuevo del store.
    /// `bot` ya viene estrechado (la lista de herramientas del servidor sale de él).
    pub fn attach_narrowed(
        &self,
        bot: &Bot,
        mut turn: Turn,
        bridge: bool,
        only: Option<Vec<String>>,
    ) -> (Turn, Option<ToolSession>) {
        if !bridge && self.allowed_for(bot).next().is_none() {
            return (turn, None);
        }
        match self.open_session_narrowed(bot, bridge, tokens::MAX_TOKEN_TTL, only) {
            Ok(session) => {
                turn.mcp_servers.push(session.server.clone());
                (turn, Some(session))
            }
            Err(e) => {
                tracing::warn!(bot = %bot.id, "sin herramientas en este turno: {e}");
                (turn, None)
            }
        }
    }

    /// Sesión del adaptador de un motor (#189): su token solo vale para la herramienta de
    /// permisos, y el agente no lo recibe.
    pub fn open_adapter_session(&self, bot: &Bot) -> std::io::Result<ToolSession> {
        let grant = self.tokens.mint_adapter(bot.id, tokens::MAX_TOKEN_TTL)?;
        let mut session = self.session(bot, grant, true, false);
        session.server.tools.clear();
        Ok(session)
    }

    /// Da al adaptador del motor su servidor de permisos (#189), aparte de los del agente. Sin
    /// él, el motor deniega todo lo que pida permiso. La sesión se mantiene viva como la de
    /// [`Self::attach_narrowed`].
    pub fn attach_approvals(&self, bot: &Bot, mut turn: Turn) -> (Turn, Option<ToolSession>) {
        match self.open_adapter_session(bot) {
            Ok(session) => {
                turn.approval_server = Some(session.server.clone());
                (turn, Some(session))
            }
            Err(e) => {
                tracing::warn!(bot = %bot.id, "sin permisos del motor en este turno: {e}");
                (turn, None)
            }
        }
    }

    /// Atiende `tool_list` y `tool_call`. El bot y sus capacidades se leen del store en cada
    /// petición: un cambio de capacidades surte efecto sin reiniciar nada.
    pub async fn handle(&self, hub: &Arc<Hub>, req: Request) -> Reply {
        match self.try_handle(hub, req).await {
            Ok(r) => r,
            Err((code, message)) => Reply::Error {
                code,
                message: hub.redact(&message),
                keyring_status: None,
            },
        }
    }

    async fn measured_reply(&self, hub: &Arc<Hub>, req: Request) -> (Reply, Option<Sample>) {
        APPROVAL_SAMPLE
            .scope(RefCell::new(None), async {
                let reply = self.handle(hub, req).await;
                (reply, APPROVAL_SAMPLE.with(RefCell::take))
            })
            .await
    }

    async fn try_handle(&self, hub: &Arc<Hub>, req: Request) -> Result<Reply, (ErrorCode, String)> {
        match req {
            Request::ToolList { token, bot_id } => {
                let bot = self.authenticate(hub.as_ref(), &token, bot_id)?;
                let mut tools: Vec<_> = if self.tokens.is_adapter(&token) {
                    Vec::new()
                } else if self.tokens.is_round(&token) {
                    self.round_tools_for(&bot).map(Tool::spec).collect()
                } else {
                    self.allowed_for(&bot).map(Tool::spec).collect()
                };
                // Claude Code solo acepta como `--permission-prompt-tool` una herramienta que
                // el servidor anuncia; al modelo no se le autoriza (`--allowedTools`).
                if self.tokens.bridges(&token)
                    && let Some(t) = self.registry.get(APPROVAL_PROMPT_TOOL)
                {
                    tools.push(t.spec());
                }
                Ok(Reply::Tools { tools })
            }
            Request::ToolCall {
                token,
                bot_id,
                name,
                args,
            } => {
                self.tokens.note_invocation(&token, bot_id);
                let bot = self.authenticate(hub.as_ref(), &token, bot_id)?;
                let tool = self.registry.get(&name).ok_or_else(|| {
                    (
                        ErrorCode::NotFound,
                        format!("herramienta desconocida: {name}"),
                    )
                })?;
                // Un turno cancelado (reasignación de su tarea, parar, apagado; #1402) ya no
                // actúa: lo que llegue tarde, mientras muere el motor, se rechaza sin ejecutarse.
                if let Some(turn) = self.tokens.turn(&token)
                    && hub.turn_stopping(turn)
                {
                    tracing::info!(bot = %bot.id, tool = %name, turn = %turn,
                        "llamada de un turno cancelado rechazada");
                    return Ok(Reply::ToolResult {
                        text: format!(
                            "{name} no se ejecuta: este turno se ha cancelado (la tarea se ha \
                             reasignado o lo han parado). No sigas con el trabajo."
                        ),
                        data: None,
                        is_error: true,
                    });
                }
                let round = self.tokens.is_round(&token);
                let adapter = self.tokens.is_adapter(&token);
                let allowed = if name == APPROVAL_PROMPT_TOOL {
                    // Las peticiones con identificador son las de los adaptadores (#189), y se
                    // deciden con más límites. Quién pregunta lo dice su credencial, no la
                    // llamada: si no casan, no se atiende.
                    let identified = args.get("request_id").is_some_and(|id| !id.is_null());
                    self.tokens.bridges(&token) && identified == adapter
                } else {
                    !adapter
                        && permissions::allows(&bot.capabilities, &name)
                        && (!round || permissions::round_allows(&name))
                };
                if !allowed {
                    hub.receipt(
                        crate::hub::receipts::ReceiptDraft::new("aprobacion", "denegada")
                            .operation(tool.name)
                            .bot(bot.id)
                            .actor(omabot_proto::ReceiptActor::Daemon)
                            .task(hub.turn_of(bot.id).1),
                    );
                }
                if round && !allowed {
                    tracing::info!(bot = %bot.id, tool = %name, "herramienta denegada en ronda");
                    return Err((
                        ErrorCode::Forbidden,
                        format!(
                            "{name} no se puede usar en una ronda: en las rondas solo se mira y se propone \
                             (suggestion_propose, routine_propose, skill_propose)"
                        ),
                    ));
                }
                if !allowed {
                    tracing::info!(bot = %bot.id, tool = %name, "herramienta denegada");
                    return Err((
                        ErrorCode::Forbidden,
                        format!("el bot {} no tiene la capacidad para usar {name}", bot.name),
                    ));
                }
                let _call = match hub
                    .browser
                    .admit_tool(bot_id, name == browser::HANDOFF_TOOL)
                {
                    Ok(call) => call,
                    Err(text) => {
                        return Ok(Reply::ToolResult {
                            text,
                            data: None,
                            is_error: true,
                        });
                    }
                };
                let args = match args {
                    Value::Null => Value::Object(Default::default()),
                    Value::Object(m) => Value::Object(m),
                    _ => {
                        return Err((
                            ErrorCode::BadRequest,
                            "los argumentos deben ser un objeto JSON".into(),
                        ));
                    }
                };
                tracing::info!(bot = %bot.id, tool = %name, "llamada a herramienta");
                let (bot_id, started) = (bot.id, std::time::Instant::now());
                // Para la línea de tiempo (el manejador se queda con los argumentos).
                let call_args = args.clone();
                // Reglas de permisos del bot (#69): un `deny` la para y un `ask` pregunta antes.
                // La de permisos del motor aplica las reglas ella misma.
                let ruled = if name == APPROVAL_PROMPT_TOOL {
                    Ok(())
                } else {
                    // Y, si el turno ha leído algo de fuera, la tabla de salidas (#1653).
                    match hub.check_omabot_tool_rules(&bot, &name, &args, round).await {
                        // Estas herramientas resuelven su destino antes de preguntar, dentro
                        // del manejador que conserva esa misma forja y repositorio.
                        Ok(())
                            if matches!(
                                name.as_str(),
                                "pr_create" | "pr_update" | "pr_review" | "task_commit_push"
                            ) =>
                        {
                            Ok(())
                        }
                        Ok(()) => hub.check_outflow(&bot, &name, &args, round).await,
                        denied => denied,
                    }
                };
                let ctx = ToolCtx {
                    bot: bot.clone(),
                    hub: hub.clone(),
                    authenticated_turn: self.tokens.turn(&token),
                    round,
                };
                let (turn, task) = hub.turn_of(bot_id);
                let receipt = crate::hub::receipts::ReceiptDraft::new("herramienta", "iniciada")
                    .operation(tool.name)
                    .bot(bot_id)
                    .task(task)
                    .reference(Some(turn.unwrap_or_else(uuid::Uuid::now_v7)));
                let result = match ruled {
                    // Lo que trae contenido de fuera pasa por el escáner de inyección (#71).
                    Ok(()) => {
                        // Las lecturas que contaminan siempre lo hacen desde que se inician.
                        hub.note_tool_for_taint(bot_id, &name);
                        let call = crate::hub::outflow::acting(turn, (tool.handler)(ctx, args));
                        // Estas dos herramientas dejan recibos específicos.
                        let executed = if name == APPROVAL_PROMPT_TOOL {
                            engine_approval::run_prompt(
                                &self.withdrawals,
                                hub,
                                bot_id,
                                &call_args,
                                call,
                            )
                            .await
                        } else if name == "task_commit_push" {
                            call.await
                        } else {
                            hub.receipt_action(receipt, call).await
                        };
                        executed
                            .map(|out| hub.guard_tool_output(&bot, turn, &name, out))
                            .map_err(|message| {
                                if crate::injection::SCAN_TAINT_TOOLS.contains(&name.as_str()) {
                                    // También los errores de la forja pueden traer texto externo.
                                    let body = crate::hub::feedback::fence(
                                        &crate::hub::feedback::defang(&hub.redact(&message)),
                                    );
                                    hub.guard_tool_output(&bot, turn, &name, ToolOutput::text(body))
                                        .text
                                } else {
                                    message
                                }
                            })
                    }
                    Err(message) => {
                        hub.receipt(receipt.with_outcome("denegada"));
                        Err(message)
                    }
                };
                let known = crate::redact::KnownSecrets::known_secrets(hub.as_ref());
                let redact = |s: &str| crate::redact::redact(s, &known).into_owned();
                if let Ok(out) = &result {
                    // Lo escrito en una tarea lleva lo leído por quien lo escribe (#1665).
                    hub.seed_reading(&bot, &name, &call_args, out.data.as_ref());
                }
                let reply = match result {
                    Ok(out) if name == "notes_read" => local_notes::safe_reply(out, &known),
                    Ok(out) => Reply::ToolResult {
                        text: redact(&out.text),
                        data: out.data.map(|v| crate::redact::model_json(v, &known)),
                        is_error: false,
                    },
                    Err(message) => Reply::ToolResult {
                        text: redact(&message),
                        data: None,
                        is_error: true,
                    },
                };
                // La de permisos se apunta ella misma, con la petición y la decisión.
                if let Reply::ToolResult { text, is_error, .. } = &reply
                    && name != APPROVAL_PROMPT_TOOL
                {
                    // Un formulario puede contener datos privados. No se guarda el texto
                    // escrito ni el contenido del perfil en la línea de tiempo de llamadas.
                    let browser = browser::NAMES.contains(&name.as_str());
                    let safe_args = timeline_args(&name, &call_args, browser);
                    let safe_result = timeline_result(&name, text, *is_error, browser);
                    hub.record_omabot_tool(
                        bot_id,
                        &name,
                        &safe_args,
                        &safe_result,
                        *is_error,
                        started.elapsed(),
                    );
                }
                Ok(reply)
            }
            other => Err((
                ErrorCode::BadRequest,
                format!("no es una petición de herramientas: {other:?}"),
            )),
        }
    }

    /// Token válido para `bot_id` y bot que sigue existiendo (si se borró, el token no vale).
    fn authenticate(
        &self,
        bots: &dyn BotSource,
        token: &ToolToken,
        bot_id: BotId,
    ) -> Result<Bot, (ErrorCode, String)> {
        let bot = self
            .tokens
            .validate(token, bot_id)
            .then(|| bots.bot(bot_id))
            .flatten()
            .map(|mut bot| {
                // Turno de rutina con herramientas propias (#354): nunca más que estas.
                if let Some(only) = self.tokens.only(token) {
                    bot.capabilities = permissions::narrow(&bot.capabilities, &only);
                }
                bot
            });
        bot.ok_or_else(|| {
            tracing::info!(bot = %bot_id, "token de herramientas rechazado");
            (
                ErrorCode::Unauthorized,
                "token de herramientas inválido o caducado".into(),
            )
        })
    }
}

#[cfg(test)]
impl ToolHost {
    pub(crate) fn registry_names(&self) -> Vec<&'static str> {
        self.registry.iter().map(|t| t.name).collect()
    }

    /// Llama a una herramienta como `bot` en un turno (token propio, revocado al terminar).
    pub(crate) async fn call_as(
        &self,
        hub: &Arc<Hub>,
        bot: &Bot,
        name: &str,
        args: Value,
    ) -> Reply {
        let session = self.open_session(bot).expect("sesión");
        let token = ToolToken::new(&session.server().env[0].1);
        self.handle(
            hub,
            Request::ToolCall {
                token,
                bot_id: bot.id,
                name: name.into(),
                args,
            },
        )
        .await
    }
}

/// Texto y datos de un `tool_result` correcto (para tests).
#[cfg(test)]
pub(crate) fn ok_result(r: Reply) -> (String, Value) {
    match r {
        Reply::ToolResult {
            text,
            data,
            is_error: false,
        } => (text, data.unwrap_or(Value::Null)),
        other => panic!("se esperaba un resultado correcto: {other:?}"),
    }
}

/// Texto de un `tool_result` con `is_error` (para tests).
#[cfg(test)]
pub(crate) fn err_result(r: Reply) -> String {
    match r {
        Reply::ToolResult {
            text,
            is_error: true,
            ..
        } => text,
        Reply::Error { message, .. } => message,
        other => panic!("se esperaba un error: {other:?}"),
    }
}

/// De dónde se leen los bots (el store, a través del `Hub`).
pub trait BotSource: Send + Sync {
    fn bot(&self, id: BotId) -> Option<Bot>;
}

/// Token vivo y servidor MCP que lo usa. Al soltarlo, el token deja de valer.
pub struct ToolSession {
    server: McpServer,
    _grant: Grant,
}

impl ToolSession {
    pub(crate) fn revoke_unused(&self) -> bool {
        self._grant.revoke_unused()
    }

    /// La credencial se liga al turno antes de entregársela al motor.
    pub(crate) fn bind_turn(&self, turn: omabot_proto::MessageId) {
        self._grant.bind_turn(turn);
    }

    /// Servidor MCP para lanzar (`omabotd mcp …` con el token en `env`).
    pub fn server(&self) -> &McpServer {
        &self.server
    }

    #[cfg(test)]
    pub(crate) fn credential(&self) -> ToolToken {
        self._grant.token().clone()
    }
}

/// Acceso a las sesiones de herramientas desde fuera del daemon (tests, app incrustada).
#[derive(Clone)]
pub struct ToolSessions(pub(crate) Arc<ToolHost>);

impl ToolSessions {
    /// Abre una sesión para `bot` como si empezara un turno suyo.
    pub fn open(&self, bot: &Bot) -> std::io::Result<ToolSession> {
        self.0.open_session(bot)
    }

    /// Como [`Self::open`], con el puente de permisos del motor (#70).
    pub fn open_bridged(&self, bot: &Bot) -> std::io::Result<ToolSession> {
        self.0.open_session_with(bot, true)
    }

    /// Ejecutable que sirve MCP (por defecto, el binario actual o `$OMABOT_MCP_BIN`).
    pub fn set_program(&self, program: PathBuf) {
        self.0.set_program(program)
    }
}

/// ¿Es una petición que atiende este módulo? También es la lista de permitidas del socket de
/// herramientas (#113): todo lo que no esté aquí se rechaza en él, incluido lo que se añada al
/// protocolo más adelante.
pub fn is_tool_request(req: &Request) -> bool {
    matches!(req, Request::ToolList { .. } | Request::ToolCall { .. })
}

fn timeline_args(name: &str, args: &Value, browser: bool) -> Value {
    if name == "work_inbox_publish" {
        serde_json::json!({"count": args["items"].as_array().map_or(0, Vec::len)})
    } else if name == "design_propose" {
        serde_json::json!({"name": args["name"]})
    } else if browser {
        Value::Null
    } else {
        args.clone()
    }
}

fn timeline_result(name: &str, text: &str, is_error: bool, browser: bool) -> String {
    if name == "work_inbox_publish" && is_error {
        "No se pudo actualizar la bandeja.".to_owned()
    } else if browser && !is_error {
        "Acción de navegador completada.".to_owned()
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod private_protocol_tests {
    use super::*;

    #[test]
    fn work_inbox_timeline_keeps_only_count_and_revision() {
        let args = serde_json::json!({"items": [{"id": "x", "title": "dato privado"}]});
        let safe = timeline_args("work_inbox_publish", &args, false);
        assert_eq!(safe, serde_json::json!({"count": 1}));
        let result = timeline_result(
            "work_inbox_publish",
            "Bandeja actualizada: 1 tareas, revisión 2.",
            false,
            false,
        );
        assert_eq!(result, "Bandeja actualizada: 1 tareas, revisión 2.");
        assert!(
            !serde_json::json!({"safe": safe, "result": result})
                .to_string()
                .contains("dato privado")
        );
        assert_eq!(
            timeline_result("work_inbox_publish", "error con datos", true, false),
            "No se pudo actualizar la bandeja."
        );
    }

    #[test]
    fn work_inbox_requests_are_client_socket_only() {
        assert!(!is_tool_request(&Request::WorkInboxList));
        assert!(!is_tool_request(&Request::WorkInboxGet {
            bot_id: BotId::nil()
        }));
        // Un bot no puede hacerse pasar por la persona para encargarle algo a otro.
        assert!(!is_tool_request(&Request::WorkInboxAsk {
            bot_id: BotId::nil(),
            item_id: "x".into(),
            action: omabot_proto::work_inbox::Action::Done,
        }));
        // Ni crear el bot que él mismo ha propuesto.
        assert!(!is_tool_request(&Request::CreateDesignedBot {
            design_id: BotId::nil(),
            spec: Box::new(omabot_proto::BotSpec::new("x")),
        }));
    }
}

/// Atiende la petición aparte: una herramienta puede tardar (p. ej. esperar el turno de
/// otro bot) y no debe bloquear la conexión.
pub(crate) struct Outgoing {
    pub(crate) line: String,
    sample: Option<(std::sync::Weak<Hub>, Sample)>,
}

impl Outgoing {
    pub(crate) fn written(mut self) {
        if let Some((hub, sample)) = self.sample.take()
            && let Some(hub) = hub.upgrade()
        {
            hub.approval_measurements.record(sample);
        }
    }
}

impl Drop for Outgoing {
    fn drop(&mut self) {
        if let Some((hub, sample)) = self.sample.take()
            && let Some(hub) = hub.upgrade()
        {
            hub.approval_measurements.lose_day(sample.opening.day);
        }
    }
}

#[derive(Clone)]
pub(crate) struct ReplySender(mpsc::Sender<Outgoing>);

impl ReplySender {
    pub(crate) fn channel() -> (Self, mpsc::Receiver<Outgoing>) {
        let (tx, rx) = mpsc::channel(256);
        (Self(tx), rx)
    }

    pub(crate) async fn send(&self, line: String) -> Result<(), mpsc::error::SendError<Outgoing>> {
        self.0.send(Outgoing { line, sample: None }).await
    }
}

pub(crate) fn spawn_request(hub: Arc<Hub>, msg: ClientMessage, out: ReplySender) {
    tokio::spawn(async move {
        let (reply, sample) = hub.tools.measured_reply(&hub, msg.req).await;
        let _ = out
            .0
            .send(Outgoing {
                line: to_line(&ServerMessage::Reply { id: msg.id, reply }),
                sample: sample.map(|sample| (Arc::downgrade(&hub), sample)),
            })
            .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{CAP_COORDINATION, CAP_OMABOT_PING};
    use serde_json::json;

    fn token_of(s: &ToolSession) -> ToolToken {
        ToolToken::new(&s.server().env[0].1)
    }

    fn call(token: &ToolToken, bot: &Bot, name: &str, args: Value) -> Request {
        Request::ToolCall {
            token: token.clone(),
            bot_id: bot.id,
            name: name.into(),
            args,
        }
    }

    fn forbidden(r: &Reply) -> bool {
        matches!(
            r,
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        )
    }

    /// Los errores salen redactados (#73): aquí el nombre de la herramienta trae un token.
    #[tokio::test]
    async fn error_messages_are_redacted() {
        let hub = Hub::for_tests();
        let b = hub.test_bot("Pinger", &[CAP_OMABOT_PING]);
        let s = hub.tools.open_session(&b).unwrap();
        let fake = concat!("gh", "p_", "abcabcabcabcabcabcabcabcabcabc");
        let r = hub
            .tools
            .handle(&hub, call(&token_of(&s), &b, fake, Value::Null))
            .await;
        let Reply::Error { message, .. } = r else {
            panic!("{r:?}")
        };
        assert_eq!(message, "herramienta desconocida: [redactado]");
    }

    #[tokio::test]
    async fn bot_with_ping_lists_and_calls() {
        let hub = Hub::for_tests();
        let h = &hub.tools;
        let b = hub.test_bot("Pinger", &[CAP_OMABOT_PING]);
        let s = h.open_session(&b).unwrap();
        assert_eq!(s.server().tools, ["omabot_ping"]);
        assert!(s.server().args.contains(&b.id.to_string()));
        let token = token_of(&s);

        let r = h
            .handle(
                &hub,
                Request::ToolList {
                    token: token.clone(),
                    bot_id: b.id,
                },
            )
            .await;
        let Reply::Tools { tools } = r else {
            panic!("{r:?}")
        };
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "omabot_ping");

        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", Value::Null))
            .await;
        let Reply::ToolResult {
            text,
            data,
            is_error: false,
        } = r
        else {
            panic!("{r:?}")
        };
        assert!(text.starts_with("pong"));
        assert_eq!(data.unwrap()["bot_id"], b.id.to_string());

        // Argumentos que no son objeto o que no casan con el esquema.
        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", json!([1])))
            .await;
        assert!(matches!(
            r,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", json!({"nope": 1})))
            .await;
        assert!(matches!(r, Reply::ToolResult { is_error: true, .. }));
        let r = h
            .handle(&hub, call(&token, &b, "no_existe", Value::Null))
            .await;
        assert!(matches!(
            r,
            Reply::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn capabilities_are_read_on_every_call() {
        let hub = Hub::for_tests();
        let h = &hub.tools;
        // Sin capacidades de herramienta: ni servidor MCP en el turno.
        let plain = hub.test_bot("Oficina", &[]);
        let (turn, session) = h.attach(&plain, Turn::default(), false);
        assert!(session.is_none() && turn.mcp_servers.is_empty());

        // `coordination` da las herramientas de coordinación, pero no `omabot_ping`.
        let b = hub.test_bot("Coord2", &[CAP_COORDINATION]);
        let (turn, session) = h.attach(&b, Turn::default(), false);
        assert!(session.is_some());
        let tools = &turn.mcp_servers[0].tools;
        assert!(tools.iter().any(|t| t == "bot_create"), "{tools:?}");
        assert!(!tools.iter().any(|t| t == "omabot_ping"), "{tools:?}");

        let s = h.open_session(&b).unwrap();
        let token = token_of(&s);
        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", Value::Null))
            .await;
        assert!(forbidden(&r), "{r:?}");
        // Se concede en el store: vale ya, sin token nuevo.
        hub.test_set_caps(&b, &[CAP_COORDINATION, CAP_OMABOT_PING]);
        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", Value::Null))
            .await;
        assert!(matches!(
            r,
            Reply::ToolResult {
                is_error: false,
                ..
            }
        ));
        // Y se retira igual (también las de coordinación).
        hub.test_set_caps(&b, &[]);
        for name in ["omabot_ping", "bot_list"] {
            let r = h.handle(&hub, call(&token, &b, name, Value::Null)).await;
            assert!(forbidden(&r), "{name}: {r:?}");
        }
        // Bot borrado: el token deja de valer.
        hub.test_delete(&b);
        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", Value::Null))
            .await;
        assert!(matches!(
            r,
            Reply::Error {
                code: ErrorCode::Unauthorized,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn direct_mcp_calls_cannot_use_any_registered_tool_without_a_capability() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Sin permisos", &[]);
        let h = &hub.tools;
        let session = h.open_session(&bot).unwrap();
        let token = token_of(&session);
        assert!(matches!(
            h.handle(
                &hub,
                Request::ToolList {
                    token: token.clone(),
                    bot_id: bot.id,
                },
            )
            .await,
            Reply::Tools { tools } if tools.is_empty()
        ));
        // No confiar en tools/list ni en el esquema de argumentos del puente.
        for name in h.registry_names() {
            let reply = h.handle(&hub, call(&token, &bot, name, json!({}))).await;
            assert!(forbidden(&reply), "{name}: {reply:?}");
        }
    }

    #[tokio::test]
    async fn attach_revokes_when_session_drops() {
        let hub = Hub::for_tests();
        let h = &hub.tools;
        let b = hub.test_bot("Pinger", &[CAP_OMABOT_PING]);
        let (turn, session) = h.attach(&b, Turn::default(), false);
        let server = &turn.mcp_servers[0];
        assert_eq!(server.name, MCP_SERVER_NAME);
        let token = ToolToken::new(&server.env[0].1);
        assert!(h.tokens.validate(&token, b.id));
        drop(session);
        let r = h
            .handle(&hub, call(&token, &b, "omabot_ping", Value::Null))
            .await;
        assert!(matches!(
            r,
            Reply::Error {
                code: ErrorCode::Unauthorized,
                ..
            }
        ));
    }
}
