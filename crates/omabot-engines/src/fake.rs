//! Motor falso y determinista.
//!
//! Responde con un eco fijo troceado por palabras. Si el prompt empieza por `/fail`, emite
//! un trozo y luego un error, para probar la ruta de fallo.
//!
//! Con `/tool <nombre> [argumentos JSON]` llama a una herramienta de omaBOT a través del
//! primer servidor MCP del turno, con el mismo camino que un motor real (lanza el servidor
//! por stdio, `initialize`, `tools/list`, `tools/call`), y responde con lo que obtuvo.
//!
//! Con `/system` responde con su prompt de sistema y con `/cwd`, con su directorio de trabajo
//! (o `(ninguno)`): sirven para probar qué le llega al motor en cada turno.
//!
//! Con `/write <ruta> <contenido>` escribe un fichero dentro de su directorio de trabajo, como
//! haría un motor real al editar (solo con `write_access`, ruta relativa y sin `..`): sirve
//! para las pruebas de extremo a extremo del bot programador.
//!
//! Con `/reglas` responde con las reglas `allow` que le han llegado para el turno, una por
//! línea, y pide el puente como `/permiso`.
//!
//! Con `/permiso <herramienta> [entrada JSON]` pide permiso como Claude Code con
//! `--permission-prompt-tool`: llama a la herramienta de permisos del servidor MCP del turno
//! con `{tool_name, input}` y responde con la decisión (`allow` o `deny: <motivo>`). Solo esos
//! turnos piden el puente al daemon ([`Engine::permission_bridge`]). Vale también en una línea
//! cualquiera del prompt, como la instrucción del aviso de una rutina.
//!
//! Con `/limite <segundos>` simula el límite de uso de una suscripción (#39): anuncia
//! [`EngineEvent::UsageLimited`] con el reinicio dentro de esos segundos y termina con error.
//!
//! Con `/reloj` responde con la línea del reloj del turno (#337) que le añadió el daemon, o
//! `(sin reloj)`; esa línea se aparta del mensaje antes de mirar las demás órdenes.
//!
//! Con `/rechazo` termina con el HTTP 400 de «uso extra» que en realidad es un rechazo del
//! prompt (#338), sin hora de reinicio.
//!
//! Con `/cuota` termina con un error de cuota agotada del proveedor sin hora de reinicio, con
//! `/auth` con uno de credenciales rechazadas (HTTP 401) y con `/cuota-con-efectos` como
//! `/cuota` pero después de usar una herramienta. Con `/cuota-con-uso` informa de cinco tokens
//! de entrada antes del error, sin ejecutar herramientas. `/error-proveedor <texto>`
//! pasa el error simulado por el mismo clasificador que las CLI; `/error-tras-escribir <texto>`
//! falla con ese texto después de usar una herramienta.
//!
//! Con `/sesion-perdida` termina con el error de una CLI que ha perdido la sesión (#371).
//!
//! Con `/esfuerzo` responde con el esfuerzo de razonamiento del turno (#370) y con
//! `/contexto`, con el bloque de contexto del turno (#368) que el daemon añade al mensaje (o
//! `(sin contexto)`); `/system` lo devuelve también, detrás del prompt de sistema.
//!
//! Con `/sin-red` termina al momento con un error de red (no resuelve el host del proveedor),
//! como un motor que despierta sin conexión (#351).
//!
//! Con `/silencio <segundos>` abre la sesión y no dice nada durante esos segundos; luego
//! responde `Por fin.` (para el vigilante de turnos atascados, #359).
//!
//! Con `/plan <pasos>` simula el plan del turno (#363), como el `TodoWrite` de Claude Code:
//! pasos separados por `;`, con `x ` delante si están hechos y `> ` si están en curso.
//!
//! Con `/run <orden>` simula una herramienta `fake_bash` con su resultado (sin ejecutar nada).
//!
//! Cada turno «piensa en voz alta» con una herramienta `fake_think`, salvo los turnos sin
//! herramientas (solo lectura y sin servidor MCP, como el ordenado de la memoria, #374).
//!
//! Con `/bucle <n> <orden>` simula esa orden fallando igual `n` veces seguidas (para el
//! guardián de bucles del daemon).
//!
//! Con `/say <texto>` responde exactamente `<texto>`, con cada `(at)` cambiado por `@`: sirve
//! para que un bot mencione a otro en su respuesta sin que la mención esté ya en el mensaje
//! que recibe (pruebas de los traspasos en los chats de grupo).
//!
//! Con `/vacio` termina el turno sin texto ni herramientas; `/vacio-una` igual, pero solo si el
//! mensaje empieza así (un reintento con una nota delante ya responde). Con `/salida` el motor
//! se va sin respuesta ni error, como un proceso que muere (#360).
//!
//! Con `/env <NOMBRE>` responde `<NOMBRE> vale <valor>` con esa variable del entorno del turno
//! (los secretos del bot, #340), o `(sin <NOMBRE>)`.
//!
//! Con `/modo` responde `solo lectura` si el turno es de solo lectura (ronda, #219) y `normal`
//! si no.
//!
//! Si alguna línea del prompt empieza por `[fake] `, el resto de la última de ellas hace de
//! prompt para todo lo anterior: sirve para guionizar turnos cuyo prompt escribe el daemon (las
//! rondas llevan dentro el `RONDA.md` de la persona; la instrucción de una rutina va dentro de
//! su aviso).
//!
//! Con `/espera <segundos>` el turno dura hasta esos segundos (dice «trabajando» y espera) y
//! admite que la persona lo dirija (#357): el primer mensaje que le llegue lo acaba con
//! `Dirigido: «<texto>».`. `/espera-sordo <segundos>` espera igual pero no se deja dirigir,
//! como un motor que no sabe.
//!
//! Con `/uso <entrada> <salida> [dólares]` responde `Uso apuntado.` e informa de ese uso antes
//! del final ([`EngineEvent::Usage`], #38), con el modelo `fake-1`, una ventana de contexto de
//! 200 000 tokens y el coste solo si se indica.
//!
//! Si el turno trae adjuntos, la respuesta termina diciendo cuáles ha recibido
//! ([`FakeEngine::attachments_note`]).

use std::time::Duration;

use crate::{BoxFuture, Engine, EngineError, EngineEvent, EngineStream, Turn};

/// Error de `/rechazo`: un HTTP 400 de Claude con suscripción que parece de facturación pero
/// no trae hora de reinicio (#338).
const REJECTED_400: &str = concat!(
    "API Error: 400 {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",",
    "\"message\":\"You're out of extra usage. Add more at claude.ai/settings/usage.\"}}"
);

/// Error de `/cuota`: cuota de la cuenta agotada, sin hora de reinicio (#40).
const QUOTA_ERROR: &str = "You exceeded your current quota, please check your plan and billing \
                           details (resource_exhausted)";
/// Error de `/sin-red`: el motor no llega al proveedor (#351).
pub const NETWORK_ERROR: &str =
    "fake: error sending request: Could not resolve host: proveedor.invalid";
/// Error de `/auth`: credenciales rechazadas (#40).
const AUTH_401: &str = concat!(
    "API Error: 401 {\"type\":\"error\",\"error\":{\"type\":\"authentication_error\",",
    "\"message\":\"invalid x-api-key\"}}"
);

/// Error de `/sesion-perdida`: la CLI ha perdido la sesión (#371), como Claude Code.
const SIGNED_OUT: &str = "Not logged in · Please run /login";

#[derive(Debug, Clone, Default)]
pub struct FakeEngine {
    /// Pausa entre trozos (cero en tests; útil para ver el streaming en una UI).
    pub chunk_delay: Duration,
}

impl FakeEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_delay(chunk_delay: Duration) -> Self {
        Self { chunk_delay }
    }

    /// Texto exacto que responderá a `prompt`.
    pub fn reply_for(prompt: &str) -> String {
        format!("Recibido: «{}». Soy el motor de pruebas.", prompt.trim())
    }

    /// Lo que añade a la respuesta un turno con adjuntos: nombre, tipo, tamaño, si el
    /// fichero está en disco y si llegó su texto. Vacío sin adjuntos.
    pub fn attachments_note(attachments: &[crate::TurnAttachment]) -> String {
        if attachments.is_empty() {
            return String::new();
        }
        let list: Vec<String> = attachments
            .iter()
            .map(|a| {
                format!(
                    "{} ({}, {} B, {}{}{})",
                    a.name,
                    a.mime,
                    a.size,
                    if a.image { "imagen, " } else { "" },
                    if a.path.is_absolute() && a.path.is_file() {
                        "en disco"
                    } else {
                        "NO está en disco"
                    },
                    if a.text.is_some() { ", con texto" } else { "" },
                )
            })
            .collect();
        format!(" Adjuntos: {}.", list.join("; "))
    }
}

/// Ejecuta `/tool <nombre> [json]` y describe el resultado en una línea.
async fn scripted_tool_call(servers: &[crate::McpServer], call: &str) -> String {
    let (name, args) = call.trim().split_once(' ').unwrap_or((call.trim(), "{}"));
    let Some(server) = servers.first() else {
        return "Sin servidor MCP en este turno.".into();
    };
    let args = match serde_json::from_str(args) {
        Ok(v) => v,
        Err(e) => return format!("Argumentos inválidos: {e}"),
    };
    let timeout = if name == "browser_handoff" {
        crate::mcp::BROWSER_HANDOFF_WAIT
    } else {
        Duration::from_secs(10)
    };
    match crate::mcp::call_tool(server, name, args, timeout).await {
        Ok(out) => format!(
            "Herramientas: [{}]. {name} → {}{}",
            out.listed.join(", "),
            if out.is_error { "ERROR: " } else { "" },
            out.text
        ),
        Err(e) => format!("Fallo MCP: {e}"),
    }
}

/// Ejecuta `/permiso <herramienta> [json]` como lo haría Claude Code y describe la decisión.
/// Lo que sigue a `/permiso ` al principio del prompt o, si no, al principio de alguna de sus
/// líneas (p. ej. la instrucción dentro del aviso de una rutina).
fn permission_spec(prompt: &str) -> Option<&str> {
    let prompt = without_task_context(prompt);
    prompt.trim_start().strip_prefix("/permiso ").or_else(|| {
        prompt
            .lines()
            .find_map(|l| l.trim_start().strip_prefix("/permiso "))
    })
}

fn without_task_context(prompt: &str) -> &str {
    prompt
        .split_once("\n\n---\nContexto de tarea (generado por omaBOT):")
        .map_or(prompt, |(message, _)| message)
}

async fn scripted_permission(servers: &[crate::McpServer], spec: &str) -> String {
    let (tool, input) = spec.trim().split_once(' ').unwrap_or((spec.trim(), "{}"));
    let Some((server, prompt_tool)) = servers
        .iter()
        .find_map(|s| s.permission_prompt_tool.clone().map(|t| (s, t)))
    else {
        return "Sin puente de permisos en este turno.".into();
    };
    let input: serde_json::Value = match serde_json::from_str(input) {
        Ok(v) => v,
        Err(e) => return format!("Entrada inválida: {e}"),
    };
    let args = serde_json::json!({"tool_name": tool, "input": input, "tool_use_id": "fake-1"});
    // El permiso espera a la persona: sin el tope corto de `/tool`.
    let out =
        match crate::mcp::call_tool(server, &prompt_tool, args, Duration::from_secs(3600)).await {
            Ok(out) => out,
            Err(e) => return format!("Fallo MCP: {e}"),
        };
    let decision: serde_json::Value = match serde_json::from_str(&out.text) {
        Ok(v) => v,
        Err(_) => return format!("Respuesta de permisos inválida: {}", out.text),
    };
    match decision["behavior"].as_str() {
        Some("allow") => format!("Permiso para {tool}: allow {}", decision["updatedInput"]),
        Some("deny") => format!(
            "Permiso para {tool}: deny: {}",
            decision["message"].as_str().unwrap_or_default()
        ),
        _ => format!("Respuesta de permisos inválida: {}", out.text),
    }
}

/// Trocea en palabras conservando los espacios, para que concatenar dé el original.
fn chunks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if c == ' ' {
            out.push(&text[start..=i]);
            start = i + 1;
        }
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// `/write <ruta> <contenido>`: escribe `contenido` (más un salto de línea) en `ruta`, relativa
/// al directorio de trabajo del turno. Devuelve lo que ha hecho o por qué no.
fn write_file(turn: &Turn, spec: &str) -> String {
    let (rel, content) = spec.trim().split_once(' ').unwrap_or((spec.trim(), ""));
    let path = std::path::Path::new(rel);
    if !turn.write_access || turn.read_only {
        return format!("No puedo escribir {rel}: el turno no tiene permiso de escritura");
    }
    let Some(cwd) = turn.cwd.as_ref() else {
        return format!("No puedo escribir {rel}: el turno no tiene directorio de trabajo");
    };
    if rel.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return format!("No puedo escribir {rel}: la ruta tiene que ser relativa y sin ..");
    }
    let target = cwd.join(path);
    let written = target
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&target, format!("{content}\n")));
    match written {
        Ok(()) => format!("Escrito {rel}"),
        Err(e) => format!("No puedo escribir {rel}: {e}"),
    }
}

/// `/espera <segundos>` (se deja dirigir) o `/espera-sordo <segundos>` (no).
fn waiting(prompt: &str) -> Option<(u64, bool)> {
    let p = prompt.trim();
    let (rest, steerable) = match p.strip_prefix("/espera-sordo") {
        Some(rest) => (rest, false),
        None => (p.strip_prefix("/espera")?, true),
    };
    // Solo la primera línea: detrás puede ir otro mensaje de la persona, juntado en la cola.
    Some((rest.lines().next()?.trim().parse().ok()?, steerable))
}

fn command_prompt(prompt: &str) -> &str {
    without_task_context(prompt).trim()
}

/// Turno de `/espera`: «trabajando», y espera a que pase el tiempo o a que lo dirijan.
async fn wait_turn(
    tx: &tokio::sync::mpsc::Sender<EngineEvent>,
    turn: &Turn,
    secs: u64,
    steering: Option<tokio::sync::mpsc::Receiver<crate::SteerRequest>>,
) {
    let session = turn
        .session_id
        .clone()
        .unwrap_or_else(|| format!("fake-{}", uuid::Uuid::now_v7()));
    let start = [
        EngineEvent::SessionStarted {
            session_id: session.clone(),
        },
        EngineEvent::ToolUse {
            tool: "fake_wait".into(),
            detail: format!("{secs} s"),
        },
        EngineEvent::Delta("trabajando".into()),
    ];
    for ev in start {
        if tx.send(ev).await.is_err() {
            return;
        }
    }
    let steered = async {
        match steering {
            Some(mut rx) => match rx.recv().await {
                Some(req) => {
                    let _ = req.ack.send(true);
                    Some(req.text)
                }
                None => std::future::pending().await,
            },
            None => std::future::pending().await,
        }
    };
    let tail = tokio::select! {
        text = steered => format!(". Dirigido: «{}».", text.unwrap_or_default().trim()),
        () = tokio::time::sleep(Duration::from_secs(secs)) => ". Hecho.".to_owned(),
    };
    let _ = tx.send(EngineEvent::Delta(tail.clone())).await;
    let _ = tx
        .send(EngineEvent::Done {
            text: format!("trabajando{tail}"),
            session_id: Some(session),
        })
        .await;
}

impl Engine for FakeEngine {
    fn name(&self) -> &'static str {
        crate::ENGINE_FAKE
    }

    fn permission_inputs_are_native(&self) -> bool {
        true
    }

    fn permission_bridge(&self, prompt: &str) -> bool {
        permission_spec(prompt).is_some() || prompt.trim() == "/reglas"
    }

    fn cost_limit(&self) -> bool {
        true
    }

    fn tool_free(&self) -> bool {
        true
    }

    fn read_only(&self) -> bool {
        true
    }

    /// Para poder probar el respaldo (#40) con un bot que tiene reglas de permisos.
    fn enforces_permission_rules(&self) -> bool {
        true
    }

    /// `/esfuerzo` responde con el que le llega (#370).
    fn supports_effort(&self) -> bool {
        true
    }

    /// Para probar el paso a la terminal (#313): retoma la sesión con `true`, que sale al
    /// momento sin tocar nada. Como Codex y Grok, necesita una sesión previa.
    fn terminal_command(
        &self,
        session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        let id = session
            .session_id
            .clone()
            .ok_or_else(|| crate::terminal::no_session("el motor de pruebas"))?;
        Ok(crate::TerminalCommand {
            argv: vec!["true".into()],
            session_id: id,
            resumed: true,
        })
    }

    fn start(&self, mut turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        let delay = self.chunk_delay;
        // El reloj del turno (#337) va al final del mensaje: se aparta para que las órdenes
        // sigan funcionando, y `/reloj` lo devuelve.
        let (message, clock) = crate::clock::split_turn_clock(&turn.prompt);
        let clock = clock.map(str::to_owned);
        // Igual con el contexto del turno (#368): `/system` lo devuelve detrás del prompt de
        // sistema y `/contexto`, solo.
        let (message, context) = crate::clock::split_turn_context(message);
        let context = context.map(str::to_owned);
        turn.prompt = message.to_owned();
        Box::pin(async move {
            // Extrae una sola vez el texto original antes de interpretar cualquier orden.
            let mut turn = turn;
            turn.prompt = command_prompt(&turn.prompt).to_owned();
            let (tx, mut stream) = EngineStream::channel();
            let exit = stream.exit_guard();
            let wait = waiting(&turn.prompt);
            let steering = match wait {
                Some((_, true)) => Some(stream.steering()),
                _ => None,
            };
            tokio::spawn(async move {
                let _exit = exit;
                if let Some((secs, _)) = wait {
                    tokio::select! {
                        biased;
                        () = tx.closed() => {}
                        () = wait_turn(&tx, &turn, secs, steering) => {}
                    }
                    return;
                }
                // La última línea `[fake] …` hace de guion (para guionizar avisos que escribe el
                // daemon, como el de las rondas, desde RONDA.md).
                if let Some(script) = turn
                    .prompt
                    .lines()
                    .rev()
                    .find_map(|l| l.trim().strip_prefix("[fake] "))
                {
                    turn.prompt = script.to_owned();
                }
                let run = async {
                    let session = turn
                        .session_id
                        .clone()
                        .unwrap_or_else(|| format!("fake-{}", uuid::Uuid::now_v7()));
                    let fail = turn.prompt.starts_with("/fail");
                    if let Some(secs) = turn.prompt.strip_prefix("/limite") {
                        let secs: u64 = secs.trim().parse().unwrap_or(0);
                        let events = [
                            EngineEvent::SessionStarted {
                                session_id: session.clone(),
                            },
                            EngineEvent::UsageLimited {
                                resets_at_ms: Some(crate::limits::now_ms() + secs * 1000),
                                detail: "límite de uso simulado".into(),
                            },
                            EngineEvent::Error("límite de uso simulado del motor falso".into()),
                        ];
                        for ev in events {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    let command = turn.prompt.as_str();
                    if command.starts_with("/mcp-fail-empty")
                        || command.starts_with("/mcp-open-empty")
                    {
                        let mut events = vec![EngineEvent::McpToolStarted {
                            correlation_id: Some("fake-mcp-call".into()),
                            tool: None,
                        }];
                        if command.starts_with("/mcp-fail-empty") {
                            events.push(EngineEvent::McpToolFinished {
                                correlation_id: Some("fake-mcp-call".into()),
                                status: crate::McpCallStatus::Failed,
                            });
                        }
                        events.push(EngineEvent::Done {
                            text: String::new(),
                            session_id: Some(session),
                        });
                        for event in events {
                            if tx.send(event).await.is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    if let Some(message) = command.strip_prefix("/error-tras-escribir ") {
                        let events = [
                            EngineEvent::ToolUse {
                                tool: "fake_bash".into(),
                                detail: "touch hecho".into(),
                            },
                            EngineEvent::Error(message.to_owned()),
                        ];
                        for event in events {
                            if tx.send(event).await.is_err() {
                                break;
                            }
                        }
                        return;
                    }
                    if let Some(message) = command.strip_prefix("/error-proveedor ") {
                        for event in crate::limits::error_events(message.to_owned()) {
                            if tx.send(event).await.is_err() {
                                break;
                            }
                        }
                        return;
                    }
                    let provider_error = match command {
                        "/cuota" | "/cuota-con-efectos" | "/cuota-con-uso" => Some(QUOTA_ERROR),
                        "/auth" => Some(AUTH_401),
                        "/sesion-perdida" => Some(SIGNED_OUT),
                        _ => None,
                    };
                    if let Some(error) = provider_error {
                        let mut events = vec![EngineEvent::SessionStarted {
                            session_id: session.clone(),
                        }];
                        if command == "/cuota-con-uso" {
                            events.push(EngineEvent::Usage(scripted_usage("5 0")));
                        }
                        if command == "/cuota-con-efectos" {
                            events.push(EngineEvent::ToolUse {
                                tool: "fake_bash".into(),
                                detail: "touch hecho".into(),
                            });
                            events.push(EngineEvent::ToolResult {
                                id: None,
                                tool: "fake_bash".into(),
                                output: "$ touch hecho".into(),
                                is_error: false,
                            });
                        }
                        events.push(EngineEvent::Error(error.into()));
                        for ev in events {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    if command == "/sin-red" {
                        let _ = tx.send(EngineEvent::Error(NETWORK_ERROR.into())).await;
                        return;
                    }
                    if let Some(secs) = command.strip_prefix("/silencio") {
                        // Sesión abierta y nada más hasta que pasen los segundos (#359).
                        let secs: u64 = secs.trim().parse().unwrap_or(0);
                        let started = EngineEvent::SessionStarted {
                            session_id: session.clone(),
                        };
                        if tx.send(started).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_secs(secs)).await;
                        for ev in [
                            EngineEvent::Delta("Por fin.".into()),
                            EngineEvent::Done {
                                text: "Por fin.".into(),
                                session_id: Some(session),
                            },
                        ] {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    // `/vacio` (en cualquier línea): termina sin texto y sin herramientas;
                    // `/vacio-una`, solo si el mensaje empieza así (al reintentarlo, el daemon
                    // le pone una nota delante y ya responde). `/salida`: el motor se va sin
                    // respuesta ni error, como un proceso que muere (#360).
                    let empty = turn.prompt.lines().any(|l| l.trim() == "/vacio")
                        || turn.prompt.starts_with("/vacio-una");
                    if empty || command == "/salida" {
                        let mut events = vec![EngineEvent::SessionStarted {
                            session_id: session.clone(),
                        }];
                        if empty {
                            events.push(EngineEvent::Done {
                                text: String::new(),
                                session_id: Some(session),
                            });
                        }
                        for ev in events {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    if turn.prompt.trim() == "/rechazo" {
                        // El 400 de «uso extra» que en realidad es un rechazo del prompt (#338).
                        let events = [
                            EngineEvent::SessionStarted {
                                session_id: session.clone(),
                            },
                            EngineEvent::Error(REJECTED_400.into()),
                        ];
                        for ev in events {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    let text = if turn.read_only
                        && turn.system_prompt.as_deref().is_some_and(|s| {
                            s.starts_with("Redactas un borrador de skill reutilizable")
                        }) {
                        // Respuesta del doble para una transcripción de una reunión ficticia.
                        serde_json::json!({
                            "name": "acta-de-reunion",
                            "description": "Resume decisiones cuando tengas una transcripción de reunión.",
                            "steps": ["Lee la transcripción.", "Enumera decisiones y tareas."],
                            "tools": [],
                            "checks": ["Comprueba cada decisión contra la transcripción."]
                        }).to_string()
                    } else if let Some(call) = turn.prompt.trim_start().strip_prefix("/tool ") {
                        scripted_tool_call(&turn.mcp_servers, call).await
                    } else if let Some(spec) = permission_spec(&turn.prompt) {
                        scripted_permission(&turn.mcp_servers, spec).await
                    } else if let Some(said) = turn.prompt.trim_start().strip_prefix("/say ") {
                        said.trim().replace("(at)", "@")
                    } else if let Some(spec) = turn.prompt.trim_start().strip_prefix("/write ") {
                        write_file(&turn, spec)
                    } else if let Some(name) = command.strip_prefix("/env ") {
                        // El valor de una variable del entorno del turno (#340): sirve para
                        // probar que llega y que el daemon lo tapa si el bot lo repite.
                        turn.env
                            .iter()
                            .find(|(k, _)| k == name.trim())
                            .map(|(_, v)| format!("{} vale {v}", name.trim()))
                            .unwrap_or_else(|| format!("(sin {})", name.trim()))
                    } else if command.starts_with("/uso ") {
                        "Uso apuntado.".to_owned()
                    } else if command == "/modo" {
                        if turn.read_only {
                            "solo lectura"
                        } else {
                            "normal"
                        }
                        .to_owned()
                    } else if command == "/reloj" {
                        clock.clone().unwrap_or_else(|| "(sin reloj)".into())
                    } else if command == "/contexto" {
                        context.clone().unwrap_or_else(|| "(sin contexto)".into())
                    } else if command == "/esfuerzo" {
                        match &turn.effort {
                            Some(e) => format!("esfuerzo: {e}"),
                            None => "(sin esfuerzo)".into(),
                        }
                    } else if command.ends_with("/system") {
                        let mut text = turn.system_prompt.clone().unwrap_or_default();
                        if let Some(context) = &context {
                            text.push_str("\n\n");
                            text.push_str(context);
                        }
                        text
                    } else if command.trim() == "/reglas" {
                        match turn.allowed_tools.as_slice() {
                            [] => "(ninguna)".into(),
                            rules => rules.join("\n"),
                        }
                    } else if command.ends_with("/cwd") {
                        turn.cwd
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "(ninguno)".into())
                    } else {
                        Self::reply_for(&turn.prompt)
                    } + &Self::attachments_note(&turn.attachments);

                    let mut events = vec![EngineEvent::SessionStarted {
                        session_id: session.clone(),
                    }];
                    // Un turno sin herramientas (solo lectura y sin servidor MCP, como el ordenado
                    // de la memoria, #374) no «piensa en voz alta» con una herramienta.
                    if !(turn.read_only && turn.mcp_servers.is_empty()) {
                        events.push(EngineEvent::ToolUse {
                            tool: "fake_think".into(),
                            detail: "pensando en voz alta".into(),
                        });
                    }
                    // `/run <orden>`: simula una orden del motor con su salida (para la línea de
                    // tiempo y la redacción de secretos).
                    if let Some(cmd) = turn.prompt.trim_start().strip_prefix("/run ") {
                        events.push(EngineEvent::ToolUse {
                            tool: "fake_bash".into(),
                            detail: cmd.trim().to_owned(),
                        });
                        events.push(EngineEvent::ToolResult {
                            id: None,
                            tool: "fake_bash".into(),
                            output: format!("$ {}\nhecho", cmd.trim()),
                            is_error: false,
                        });
                    }
                    // `/bucle <n> <orden>`: la orden falla igual `n` veces seguidas (para el
                    // guardián de bucles del daemon).
                    if let Some(spec) = turn.prompt.trim_start().strip_prefix("/bucle ") {
                        let spec = spec.trim();
                        let (n, cmd) = spec.split_once(' ').unwrap_or((spec, "false"));
                        for _ in 0..n.parse::<usize>().unwrap_or(1) {
                            events.push(EngineEvent::ToolUse {
                                tool: "fake_bash".into(),
                                detail: cmd.trim().to_owned(),
                            });
                            events.push(EngineEvent::ToolResult {
                                id: None,
                                tool: "fake_bash".into(),
                                output: format!("$ {}\nerror: no existe", cmd.trim()),
                                is_error: true,
                            });
                        }
                    }
                    if let Some(spec) = command.strip_prefix("/uso ") {
                        let mut usage = scripted_usage(spec);
                        if let Some((cost, cap)) = usage.cost_micros.zip(turn.max_cost_micros) {
                            usage.cost_micros = Some(cost.min(cap));
                        }
                        events.push(EngineEvent::Usage(usage));
                    }
                    // `/plan a; > b; c`: un plan como el `TodoWrite` de Claude Code (#363).
                    if let Some(spec) = command.strip_prefix("/plan ") {
                        events.push(EngineEvent::ToolUse {
                            tool: "TodoWrite".into(),
                            detail: String::new(),
                        });
                        events.push(EngineEvent::Plan(scripted_plan(spec)));
                    }
                    let pieces = chunks(&text);
                    if fail {
                        events.push(EngineEvent::Delta(pieces[0].to_owned()));
                        events.push(EngineEvent::Error("fallo simulado del motor falso".into()));
                    } else {
                        events.extend(pieces.iter().map(|p| EngineEvent::Delta((*p).to_owned())));
                        events.push(EngineEvent::Done {
                            text,
                            session_id: Some(session),
                        });
                    }

                    for ev in events {
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        if tx.send(ev).await.is_err() {
                            return; // Cancelado: nadie escucha.
                        }
                    }
                };
                // Si se suelta el flujo (cancelación), se suelta también lo que esté en marcha,
                // como el servidor MCP de `/tool`.
                tokio::select! {
                    biased;
                    () = tx.closed() => {}
                    () = run => {}
                }
            });
            Ok(stream)
        })
    }
}

/// Plan de `/plan`: pasos separados por `;`; `x ` delante, hecho; `> `, en curso.
fn scripted_plan(spec: &str) -> Vec<crate::PlanItem> {
    spec.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|step| {
            let (status, text) = if let Some(t) = step.strip_prefix("x ") {
                ("completed", t)
            } else if let Some(t) = step.strip_prefix("> ") {
                ("in_progress", t)
            } else {
                ("pending", step)
            };
            crate::PlanItem {
                text: text.trim().to_owned(),
                status: status.into(),
            }
        })
        .collect()
}

/// Uso de `/uso <entrada> <salida> [dólares]`.
fn scripted_usage(spec: &str) -> crate::TurnUsage {
    let mut it = spec.split_whitespace();
    let mut num = || it.next().and_then(|n| n.parse::<f64>().ok());
    let input = num().unwrap_or(0.0) as u64;
    let output = num().unwrap_or(0.0) as u64;
    crate::TurnUsage {
        model: Some("fake-1".into()),
        input_tokens: input,
        output_tokens: output,
        cost_micros: num().and_then(crate::usd_to_micros),
        context_tokens: Some(input + output),
        context_window: Some(200_000),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_only_inside_the_workdir_with_write_access() {
        let dir = tempfile::tempdir().unwrap();
        let mut turn = Turn {
            cwd: Some(dir.path().to_path_buf()),
            write_access: true,
            ..Default::default()
        };
        assert_eq!(
            write_file(&turn, "src/hola.txt hola mundo"),
            "Escrito src/hola.txt"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/hola.txt")).unwrap(),
            "hola mundo\n"
        );
        for bad in ["../fuera.txt x", "/etc/x x", "./a/../../b x"] {
            assert!(write_file(&turn, bad).starts_with("No puedo"), "{bad}");
        }
        turn.write_access = false;
        assert!(write_file(&turn, "otro.txt x").contains("permiso"));
        assert!(!dir.path().join("otro.txt").exists());
    }

    async fn collect(engine: &FakeEngine, prompt: &str) -> Vec<EngineEvent> {
        let mut s = engine
            .start(Turn {
                prompt: prompt.into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let mut out = Vec::new();
        while let Some(ev) = s.next().await {
            out.push(ev);
        }
        out
    }

    #[test]
    fn chunks_concat_to_original() {
        let t = "hola  mundo cruel ";
        assert_eq!(chunks(t).concat(), t);
        assert_eq!(chunks("x"), ["x"]);
    }

    #[tokio::test]
    async fn deterministic_reply() {
        let evs = collect(&FakeEngine::new(), "hola").await;
        let deltas: String = evs
            .iter()
            .filter_map(|e| match e {
                EngineEvent::Delta(d) => Some(d.as_str()),
                _ => None,
            })
            .collect();
        let expected = FakeEngine::reply_for("hola");
        assert_eq!(deltas, expected);
        assert!(matches!(
            evs.first(),
            Some(EngineEvent::SessionStarted { .. })
        ));
        match evs.last() {
            Some(EngineEvent::Done { text, session_id }) => {
                assert_eq!(text, &expected);
                assert!(session_id.as_deref().unwrap().starts_with("fake-"));
            }
            other => panic!("esperaba Done, llegó {other:?}"),
        }
    }

    #[tokio::test]
    async fn task_context_is_not_part_of_fake_commands_or_replies() {
        let engine = FakeEngine::new();
        let contextual = |message: &str| {
            format!(
                "{message}\n\n---\nContexto de tarea (generado por omaBOT):\ntask_id: completo\n---"
            )
        };
        let done = |evs: Vec<EngineEvent>| match evs.last() {
            Some(EngineEvent::Done { text, .. }) => text.clone(),
            other => panic!("esperaba Done, llegó {other:?}"),
        };

        assert_eq!(
            done(collect(&engine, &contextual("/say respuesta original")).await),
            "respuesta original"
        );
        assert_eq!(
            done(collect(&engine, &contextual("texto original")).await),
            FakeEngine::reply_for("texto original")
        );
        let run = collect(&engine, &contextual("/run echo hola")).await;
        assert!(run.iter().any(|event| matches!(
            event,
            EngineEvent::ToolResult { output, .. } if output == "$ echo hola\nhecho"
        )));
        let looped = collect(&engine, &contextual("/bucle 2 false")).await;
        assert_eq!(
            looped
                .iter()
                .filter(|event| matches!(event, EngineEvent::ToolUse { tool, detail } if tool == "fake_bash" && detail == "false"))
                .count(),
            2
        );
        assert_eq!(
            done(collect(&engine, &contextual("/write note.txt original")).await),
            "No puedo escribir note.txt: el turno no tiene permiso de escritura"
        );
        assert_eq!(
            done(collect(&engine, &contextual("/tool buscar {} ")).await),
            "Sin servidor MCP en este turno."
        );
        assert_eq!(
            done(collect(&engine, &contextual("/espera-sordo 0")).await),
            "trabajando. Hecho."
        );
        let rejected = collect(&engine, &contextual("/rechazo")).await;
        assert!(
            matches!(rejected.last(), Some(EngineEvent::Error(message)) if message == REJECTED_400)
        );
        let failed = collect(&engine, &contextual("/fail ya")).await;
        assert!(matches!(failed.last(), Some(EngineEvent::Error(_))));
        let limited = collect(&engine, &contextual("/limite 5")).await;
        assert!(
            limited
                .iter()
                .any(|event| matches!(event, EngineEvent::UsageLimited { .. }))
        );
        assert!(engine.permission_bridge(&contextual("/permiso fake_bash {}")));
    }

    #[tokio::test]
    async fn system_and_cwd_echo_the_turn() {
        let done = |evs: Vec<EngineEvent>| match evs.last() {
            Some(EngineEvent::Done { text, .. }) => text.clone(),
            other => panic!("esperaba Done, llegó {other:?}"),
        };
        let turn = |prompt: &str| Turn {
            prompt: prompt.into(),
            system_prompt: Some("Eres Pixel.".into()),
            cwd: Some("/tmp/x".into()),
            ..Default::default()
        };
        let engine = FakeEngine::new();
        let mut evs = Vec::new();
        let mut s = engine.start(turn("@pixel /system")).await.unwrap();
        while let Some(ev) = s.next().await {
            evs.push(ev);
        }
        assert_eq!(done(evs), "Eres Pixel.");
        let mut evs = Vec::new();
        let mut s = engine.start(turn("/cwd")).await.unwrap();
        while let Some(ev) = s.next().await {
            evs.push(ev);
        }
        assert_eq!(done(evs), "/tmp/x");
        assert_eq!(done(collect(&engine, "/cwd").await), "(ninguno)");
        // `/say` va antes que `/system`: dice el texto tal cual, con `(at)` → `@`.
        assert_eq!(
            done(collect(&engine, "/say Te lo paso, (at)Lumi /system").await),
            "Te lo paso, @Lumi /system"
        );
    }

    #[tokio::test]
    async fn fail_path_ends_with_error() {
        let evs = collect(&FakeEngine::new(), "/fail ya").await;
        assert!(matches!(evs.last(), Some(EngineEvent::Error(_))));
        assert!(!evs.iter().any(|e| matches!(e, EngineEvent::Done { .. })));
    }
}
