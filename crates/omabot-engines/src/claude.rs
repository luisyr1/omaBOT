//! Motor de Claude Code: lanza la CLI `claude` en modo headless.
//!
//! Por turno se ejecuta:
//!
//! ```text
//! claude -p --output-format stream-json --verbose --include-partial-messages \
//!        [--resume <sesión> | --session-id <uuid nuevo>] [--model …] [--permission-mode …] \
//!        [--append-system-prompt …]
//! ```
//!
//! Entrada con `--input-format stream-json`: el prompt va por stdin como un mensaje de usuario
//! en una línea JSON (evita problemas con textos que empiezan por `-`; ver
//! [`ClaudeCodeEngine::stdin_for`]). Adjuntos: se listan con su ruta al final del prompt y su
//! directorio se añade con `--add-dir` para que la herramienta Read pueda abrirlos; las
//! imágenes con visión van además como bloques `image` en base64.
//!
//! Dirigir el turno (#357): stdin sigue abierto mientras dura el turno y cada mensaje que la
//! persona mete en él ([`crate::Steerer`]) se escribe como otro mensaje de usuario. Claude
//! Code lo incorpora tras el siguiente resultado de herramienta, sin cortar el turno. Si llega
//! cuando ya no quedan herramientas, lo atiende justo después en el mismo proceso, con otro
//! `result`: por eso, si se ha dirigido el turno, tras el primer `result` se cierra stdin y se
//! sigue leyendo hasta que el proceso termina, y la respuesta junta los dos textos. Sin
//! mensajes metidos, se cierra stdin con el primer `result`, como antes.
//!
//! stdout trae una línea JSON por evento: `system/init`, `stream_event` (deltas parciales), `assistant`
//! (mensajes completos, con `tool_use`), `user` (resultados de herramientas) y `result`.
//!
//! Permisos del motor (#70): si el servidor MCP de omaBOT trae herramienta de permisos, se
//! pasa `--permission-prompt-tool mcp__omabot__approval_prompt`. Lo que Claude Code no tiene
//! permitido de antemano (`--allowedTools`, el modo de permisos) no falla en silencio: se le
//! pregunta a esa herramienta, que lo convierte en una aprobación de omaBOT para la persona
//! (o el Coordinador) y devuelve `{"behavior": "allow" | "deny", …}`.
//!
//! TODO(claude): mantener un proceso vivo por bot con `--input-format stream-json` para
//! ahorrar el arranque de la CLI en cada turno.
//!
//! Cancelar: la CLI corre en su propio grupo de procesos y, si se suelta el flujo, se mata el
//! grupo entero (ver `process.rs`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::environment::{engine_command, extend_engine_env};
use crate::process::{Execution, KILL_GRACE};
use crate::{BoxFuture, Engine, EngineError, EngineEvent, EngineStream, Turn, TurnUsage};

/// Configuración del motor. `from_env` lee las variables `OMABOT_CLAUDE_*`.
#[derive(Debug, Clone)]
pub struct ClaudeCodeConfig {
    /// Ejecutable (`claude` por defecto, buscado en el `PATH`).
    pub program: PathBuf,
    pub model: Option<String>,
    /// `acceptEdits`, `plan`, `dontAsk`… Sin valor, el de la configuración del usuario.
    pub permission_mode: Option<String>,
    /// Argumentos extra al final de la línea de órdenes.
    pub extra_args: Vec<String>,
    /// Carpeta de configuración propia del bot (`CLAUDE_CONFIG_DIR`, #372). `None`: la de la
    /// persona, con su `CLAUDE.md`, hooks, MCP y ajustes.
    pub config_dir: Option<PathBuf>,
}

impl Default for ClaudeCodeConfig {
    fn default() -> Self {
        Self {
            program: PathBuf::from("claude"),
            model: None,
            permission_mode: None,
            extra_args: Vec::new(),
            config_dir: None,
        }
    }
}

impl ClaudeCodeConfig {
    /// `OMABOT_CLAUDE_BIN`, `OMABOT_CLAUDE_MODEL`, `OMABOT_CLAUDE_PERMISSION_MODE`.
    pub fn from_env() -> Self {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let mut c = Self::default();
        if let Some(p) = get("OMABOT_CLAUDE_BIN") {
            c.program = PathBuf::from(p);
        }
        c.model = get("OMABOT_CLAUDE_MODEL");
        c.permission_mode = get("OMABOT_CLAUDE_PERMISSION_MODE");
        c
    }
}

#[derive(Debug, Clone, Default)]
pub struct ClaudeCodeEngine {
    pub config: ClaudeCodeConfig,
}

/// Herramientas de Claude Code que un bot programador usa sin aprobación en el worktree de
/// su tarea: lectura y edición de ficheros, y órdenes de desarrollo acotadas. `git push`,
/// merges y resets duros no están: el push va por `task_commit_push` y el merge es humano.
pub const DEV_ALLOWED_TOOLS: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "Edit",
    "MultiEdit",
    "Write",
    "TodoWrite",
    "Bash(git status:*)",
    "Bash(git diff:*)",
    "Bash(git log:*)",
    "Bash(git show:*)",
    "Bash(git ls-files:*)",
    "Bash(git ls-tree:*)",
    "Bash(git grep:*)",
    "Bash(git blame:*)",
    "Bash(git fetch:*)",
    "Bash(git rev-parse:*)",
    "Bash(git branch --show-current:*)",
    "Bash(git add:*)",
    "Bash(git mv:*)",
    "Bash(git rm:*)",
    "Bash(git restore:*)",
    "Bash(cargo:*)",
    "Bash(npm ci:*)",
    "Bash(npm run:*)",
    "Bash(npm test:*)",
    "Bash(bash scripts/check.sh:*)",
    "Bash(scripts/check.sh:*)",
    "Bash(ls:*)",
    "Bash(cat:*)",
    "Bash(head:*)",
    "Bash(tail:*)",
    "Bash(wc:*)",
    "Bash(rg:*)",
    "Bash(grep:*)",
    "Bash(find:*)",
    "Bash(pwd)",
    "Bash(diff:*)",
    "Bash(mkdir:*)",
];

/// Prohibidas expresamente aunque otra regla las abriera.
pub const DEV_DISALLOWED_TOOLS: &[&str] = &[
    "Bash(git push:*)",
    "Bash(git merge:*)",
    "Bash(git rebase:*)",
    "Bash(git reset:*)",
    "Bash(git checkout:*)",
    "Bash(git switch:*)",
    "Bash(git commit:*)",
    "Bash(git remote:*)",
    "Bash(git config:*)",
];

/// Herramientas propias de Claude Code en un turno de solo lectura (ronda, #219).
pub const READ_ONLY_TOOLS: &[&str] = &["Read", "Glob", "Grep"];

/// Herramientas propias prohibidas en un turno de solo lectura, aunque la configuración del
/// usuario las permita: en Claude Code, `--disallowedTools` gana a todo.
pub const READ_ONLY_DISALLOWED: &[&str] = &[
    "Bash",
    "Edit",
    "MultiEdit",
    "Write",
    "NotebookEdit",
    "WebFetch",
    "WebSearch",
    "Task",
];

impl ClaudeCodeEngine {
    pub fn new(config: ClaudeCodeConfig) -> Self {
        Self { config }
    }

    /// Argumentos de la línea de órdenes para un turno (sin el programa).
    pub fn args_for(&self, turn: &Turn, new_session_id: &str) -> Vec<String> {
        let mut a: Vec<String> = [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if let Some(cap) = turn.max_cost_micros {
            a.extend([
                "--max-budget-usd".into(),
                format!("{}.{:06}", cap / 1_000_000, cap % 1_000_000),
            ]);
            // Sin hooks, complementos ni MCP heredados de la configuración local o del proyecto.
            a.extend([
                "--setting-sources".into(),
                String::new(),
                "--strict-mcp-config".into(),
                "--no-session-persistence".into(),
                "--no-chrome".into(),
            ]);
            let tools = if turn.read_only {
                ""
            } else {
                "Bash,Read,Grep,Glob,Edit,Write,MultiEdit,NotebookEdit,TodoWrite,TaskCreate,TaskList,TaskUpdate,TaskGet"
            };
            a.extend(["--tools".into(), tools.into()]);
        }
        if turn.max_cost_micros.is_none() {
            match &turn.session_id {
                Some(s) => a.extend(["--resume".into(), s.clone()]),
                None => a.extend(["--session-id".into(), new_session_id.to_owned()]),
            }
        }
        a.extend(["--input-format".into(), "stream-json".into()]);
        let mut dirs: Vec<String> = Vec::new();
        for dir in turn.attachments.iter().filter_map(|a| a.dir()) {
            let dir = dir.display().to_string();
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        // Skills activas del bot (#190): Claude Code carga las de `.claude/skills` de cada
        // carpeta de `--add-dir`.
        if let Some(dir) = &turn.skills_dir {
            let dir = dir.display().to_string();
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        for dir in dirs {
            a.extend(["--add-dir".into(), dir]);
        }
        if let Some(m) = &self.config.model {
            a.extend(["--model".into(), m.clone()]);
        }
        // Esfuerzo de razonamiento (#370): Claude Code admite todos los niveles de omaBOT.
        if let Some(effort) = turn.effort.as_deref().filter(|e| crate::valid_effort(e)) {
            a.extend(["--effort".into(), effort.to_owned()]);
        }
        match (&self.config.permission_mode, turn.write_access) {
            // Ronda (#219): el modo de siempre, sea cual sea el configurado; lo que no está en
            // `--allowedTools` se deniega (en `-p` no hay a quién preguntar).
            _ if turn.read_only || turn.managed_developer_permissions => {
                a.extend(["--permission-mode".into(), "default".into()]);
            }
            _ if turn.max_cost_micros.is_some() => a.extend([
                "--permission-mode".into(),
                if turn.write_access {
                    "acceptEdits"
                } else {
                    "default"
                }
                .into(),
            ]),
            (Some(p), _) => a.extend(["--permission-mode".into(), p.clone()]),
            // Ediciones dentro del directorio de trabajo (el worktree de la tarea) sin pedir
            // aprobación; las órdenes de shell, solo las de `DEV_ALLOWED_TOOLS`.
            (None, true) => a.extend(["--permission-mode".into(), "acceptEdits".into()]),
            (None, false) => {}
        }
        let mut allowed: Vec<String> = Vec::new();
        let mut denied: Vec<String> = Vec::new();
        if turn.write_access {
            if turn.managed_developer_permissions {
                allowed.extend(READ_ONLY_TOOLS.iter().map(|t| t.to_string()));
                allowed.push("TodoWrite".into());
            } else {
                allowed.extend(DEV_ALLOWED_TOOLS.iter().map(|t| t.to_string()));
            }
            denied.extend(
                DEV_DISALLOWED_TOOLS
                    .iter()
                    .filter(|&&t| !turn.managed_developer_permissions || t != "Bash(git commit:*)")
                    .map(|t| t.to_string()),
            );
        }
        if turn.read_only {
            // Ronda (#219): solo leer ficheros y las herramientas de omaBOT que ya trae el
            // servidor MCP (las de solo lectura); nada de shell, ediciones, web ni subagentes,
            // digan lo que digan las reglas `allow` del bot.
            if turn.max_cost_micros.is_none() {
                allowed.extend(READ_ONLY_TOOLS.iter().map(|t| t.to_string()));
            }
            denied.extend(READ_ONLY_DISALLOWED.iter().map(|t| t.to_string()));
        }
        if turn.max_cost_micros.is_some() && !turn.read_only {
            denied.extend(
                [
                    "Agent",
                    "Task",
                    "SendMessage",
                    "TeamCreate",
                    "CronCreate",
                    "ScheduleWakeup",
                    "WebFetch",
                    "WebSearch",
                ]
                .map(str::to_owned),
            );
        }
        // Reglas `deny` y `ask` del bot (#69): en Claude Code ganan a cualquier `allow`.
        for t in &turn.denied_tools {
            if !denied.contains(t) {
                denied.push(t.clone());
            }
        }
        if !denied.is_empty() {
            a.extend(["--disallowedTools".into(), denied.join(",")]);
        }
        // En una ronda no se pregunta nada: lo que no está permitido, no se hace.
        // Las skills son datos (#190): sus órdenes `!`…`` no se ejecutan al cargarlas (se
        // saltarían los hooks del suelo de seguridad). Las de la persona en `~/.claude` y las
        // del repositorio, tampoco, en los turnos de los bots.
        let mut settings = serde_json::json!({"disableSkillShellExecution": true});
        #[cfg(target_os = "linux")]
        if let Some(path) = launch_temp_path(turn) {
            settings["env"] = serde_json::json!({"TMPDIR": path, "CLAUDE_CODE_TMPDIR": path});
        }
        if !turn.ask_tools.is_empty() && !turn.read_only {
            settings["permissions"] = serde_json::json!({"ask": turn.ask_tools});
        }
        a.extend(["--settings".into(), settings.to_string()]);
        // Reglas `allow` del bot que se traducen 1:1 (#69): ni siquiera pregunta al puente.
        for t in turn.allowed_tools.iter().filter(|_| !turn.read_only) {
            if !allowed.contains(t) {
                allowed.push(t.clone());
            }
        }
        if !turn.mcp_servers.is_empty() {
            // Herramientas de omaBOT: el JSON no lleva secretos (el entorno lo hereda el
            // servidor del proceso `claude`) y solo se autorizan las herramientas del bot.
            let servers: serde_json::Map<String, Value> = turn
                .mcp_servers
                .iter()
                .map(|s| (s.name.clone(), s.claude_entry()))
                .collect();
            let config = serde_json::json!({ "mcpServers": servers });
            a.extend(["--mcp-config".into(), config.to_string()]);
            allowed.extend(turn.mcp_servers.iter().flat_map(|s| s.claude_tool_names()));
            // Puente de permisos (#70). La herramienta no entra en `--allowedTools`: el modelo
            // no debe llamarla por su cuenta.
            if let Some(tool) = turn
                .mcp_servers
                .iter()
                .find_map(|s| s.claude_permission_prompt_tool())
            {
                a.extend(["--permission-prompt-tool".into(), tool]);
            }
        }
        if !allowed.is_empty() {
            a.extend(["--allowedTools".into(), allowed.join(",")]);
        }
        if let Some(sp) = &turn.system_prompt {
            let flag = if turn.read_only && turn.max_cost_micros.is_some() {
                "--system-prompt"
            } else {
                "--append-system-prompt"
            };
            a.extend([flag.into(), sp.clone()]);
        }
        if turn.max_cost_micros.is_none() {
            a.extend(self.config.extra_args.iter().cloned());
        }
        a
    }

    /// Orden interactiva para la terminal (#313): `claude --resume <id>` (o `--session-id`
    /// con un id nuevo si el bot aún no tiene sesión), el modelo del bot y el mismo servidor
    /// MCP de omaBOT (sin su `env`: el token va en el entorno). Sin `--allowedTools`, modo de
    /// permisos ni puente de permisos: en la terminal aprueba la persona.
    pub fn terminal_args(&self, session: &crate::TerminalSession) -> crate::TerminalCommand {
        // Un bot aislado (#372) guarda sus sesiones en su carpeta: la terminal la necesita.
        let mut argv = match &self.config.config_dir {
            Some(dir) => vec![
                "env".to_owned(),
                format!("CLAUDE_CONFIG_DIR={}", dir.display()),
            ],
            None => Vec::new(),
        };
        argv.push(self.config.program.to_string_lossy().into_owned());
        let (session_id, resumed) = match &session.session_id {
            Some(id) => {
                argv.extend(["--resume".into(), id.clone()]);
                (id.clone(), true)
            }
            None => {
                argv.extend(["--session-id".into(), session.new_session_id.clone()]);
                (session.new_session_id.clone(), false)
            }
        };
        if let Some(m) = &self.config.model {
            argv.extend(["--model".into(), m.clone()]);
        }
        if !session.mcp_servers.is_empty() {
            let servers: serde_json::Map<String, Value> = session
                .mcp_servers
                .iter()
                .map(|s| (s.name.clone(), s.claude_entry()))
                .collect();
            let config = serde_json::json!({ "mcpServers": servers });
            argv.extend(["--mcp-config".into(), config.to_string()]);
        }
        crate::TerminalCommand {
            argv,
            session_id,
            resumed,
        }
    }

    /// El turno lleva imágenes que Claude puede ver directamente.
    fn multimodal(turn: &Turn) -> bool {
        turn.attachments.iter().any(|a| a.is_vision_image())
    }

    /// Lo que se escribe en stdin: una línea `stream-json` con un mensaje de usuario con el
    /// prompt y, si hay imágenes con visión, sus bloques `image`.
    pub fn stdin_for(&self, turn: &Turn) -> String {
        let multimodal = Self::multimodal(turn);
        let text = crate::prompt_with_attachments(&turn.prompt, &turn.attachments, multimodal);
        let mut content = vec![serde_json::json!({"type": "text", "text": text})];
        for a in turn.attachments.iter().filter(|a| a.is_vision_image()) {
            if let Some(data) = a.read_base64() {
                content.push(serde_json::json!({
                    "type": "image",
                    "source": {"type": "base64", "media_type": a.mime, "data": data},
                }));
            }
        }
        let message = serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": content},
        });
        format!("{message}\n")
    }
}

#[cfg(target_os = "linux")]
fn launch_temp_path(turn: &Turn) -> Option<&str> {
    turn.landlock
        .as_ref()?
        .launch_temp
        .as_ref()?
        .root()
        .path()
        .to_str()
}

impl Engine for ClaudeCodeEngine {
    fn name(&self) -> &'static str {
        crate::ENGINE_CLAUDE
    }

    fn cost_limit(&self) -> bool {
        true
    }

    fn read_only(&self) -> bool {
        true
    }

    fn enforces_permission_rules(&self) -> bool {
        true
    }

    fn native_skills(&self) -> bool {
        true
    }

    fn supports_effort(&self) -> bool {
        true
    }

    /// Siempre: lo que no tiene permitido se pregunta con `--permission-prompt-tool`.
    fn permission_inputs_are_native(&self) -> bool {
        true
    }

    fn permission_bridge(&self, _prompt: &str) -> bool {
        true
    }

    fn terminal_command(
        &self,
        session: &crate::TerminalSession,
    ) -> Result<crate::TerminalCommand, String> {
        Ok(self.terminal_args(session))
    }

    fn latest_session(
        &self,
        cwd: &std::path::Path,
        since: std::time::SystemTime,
    ) -> Option<String> {
        let projects = match &self.config.config_dir {
            Some(dir) => dir.join("projects"),
            None => crate::claude_projects_dir()?,
        };
        crate::latest_claude_session(&projects, cwd, since)
    }

    fn config_home(&self) -> Option<&std::path::Path> {
        self.config.config_dir.as_deref()
    }

    fn start(&self, turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
        Box::pin(async move {
            let new_session = uuid::Uuid::now_v7().to_string();
            let args = self.args_for(&turn, &new_session);
            let mut cmd = engine_command(&self.config.program, self.name(), &[])?;
            cmd.args(&args);
            if let Some(cwd) = &turn.cwd {
                cmd.current_dir(cwd);
            }
            for server in &turn.mcp_servers {
                extend_engine_env(&mut cmd, &server.env);
            }
            extend_engine_env(&mut cmd, &turn.env);
            #[cfg(target_os = "linux")]
            if let Some(path) = launch_temp_path(&turn) {
                cmd.env("CLAUDE_CODE_TMPDIR", path);
            }
            if turn
                .mcp_servers
                .iter()
                .any(crate::McpServer::has_browser_handoff)
            {
                // Debe esperar en este turno; dejar la cesión en segundo plano no lo pausa.
                cmd.env("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS", "0");
            }
            if let Some(dir) = &self.config.config_dir {
                cmd.env("CLAUDE_CONFIG_DIR", dir);
            }
            tracing::debug!(program = %self.config.program.display(), ?args, "lanzando claude");
            let (mut cmd, execution) = Execution::prepare_engine(cmd, &turn, true).await?;
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let (mut child, mut group) = execution.spawn(cmd)?;

            let mut stdin = child.stdin.take().expect("stdin con pipe");
            let stdout = child.stdout.take().expect("stdout con pipe");
            let stderr = child.stderr.take().expect("stderr con pipe");

            // stderr: se drena siempre (si no, el hijo podría bloquearse) y se guarda la cola
            // para explicar errores.
            let stderr_tail = tokio::spawn(async move {
                let mut tail = VecDeque::with_capacity(20);
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if tail.len() == 20 {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
                Vec::from(tail).join("\n")
            });

            let prompt = self.stdin_for(&turn);
            let (tx, mut stream) = EngineStream::channel();
            stream.native_edit_pid = child.id();
            let exit = stream.exit_guard();
            let mut steering = stream.steering();
            tokio::spawn(async move {
                let _exit = exit;
                group.observe_scope(&child).await;
                // El prompt, en una línea: `claude` empieza sin esperar al final de stdin.
                let write = async {
                    stdin.write_all(prompt.as_bytes()).await?;
                    stdin.flush().await
                };
                let written = tokio::select! {
                    biased;
                    () = tx.closed() => return group.terminate(&mut child, KILL_GRACE).await,
                    result = write => result,
                };
                if let Err(e) = written {
                    group.terminate(&mut child, KILL_GRACE).await;
                    let _ = tx
                        .send(EngineEvent::Error(format!(
                            "no se pudo escribir el prompt: {e}"
                        )))
                        .await;
                    return;
                }
                // Abierto mientras se pueda dirigir el turno (#357).
                let mut stdin = Some(stdin);
                let mut steered = false;
                // Con el turno dirigido, el `Done` se guarda hasta que termina el proceso (puede
                // venir otro `result` que atiende lo metido a última hora).
                let mut held_done: Option<EngineEvent> = None;
                let mut terminal = None;
                let mut status = None;

                let mut parser = ClaudeStreamParser::for_session(
                    turn.session_id.filter(|_| turn.max_cost_micros.is_none()),
                );
                let mut lines = BufReader::new(stdout).lines();
                loop {
                    let next = tokio::select! {
                        biased;
                        // Turno cancelado: se mata todo el grupo de la CLI.
                        () = tx.closed() => return group.terminate(&mut child, KILL_GRACE).await,
                        req = steering.recv(), if stdin.is_some() => {
                            let Some(req) = req else { continue };
                            let ok = match stdin.as_mut() {
                                Some(w) => tokio::select! {
                                    biased;
                                    () = tx.closed() => return group.terminate(&mut child, KILL_GRACE).await,
                                    result = write_steer(w, &req.text) => result,
                                },
                                None => false,
                            };
                            steered |= ok;
                            // Un fallo de escritura puede ocurrir después de escribir
                            // parte del mensaje. No emitir un rechazo concluyente.
                            if ok {
                                let _ = req.ack.send(true);
                            }
                            continue;
                        }
                        result = child.wait(), if status.is_none() => {
                            group.finish_scope(result.is_ok()).await;
                            status = Some(result);
                            continue;
                        }
                        next = lines.next_line() => next,
                    };
                    let line = match next {
                        Ok(Some(l)) => l,
                        Ok(None) => break,
                        Err(e) => {
                            tracing::warn!("leyendo stdout de claude: {e}");
                            break;
                        }
                    };
                    for ev in parser.handle_line(&line) {
                        let ev = match ev {
                            EngineEvent::Done { .. } if steered => {
                                held_done = Some(ev);
                                continue;
                            }
                            // Ya hay respuesta: un fallo al atender lo metido al final no la
                            // tira.
                            EngineEvent::Error(e) if held_done.is_some() => {
                                tracing::warn!("claude, tras dirigir el turno: {e}");
                                continue;
                            }
                            ev @ (EngineEvent::Done { .. } | EngineEvent::Error(_)) => {
                                terminal = Some(ev);
                                continue;
                            }
                            ev => ev,
                        };
                        if tx.send(ev).await.is_err() {
                            // Turno cancelado: se mata todo el grupo de la CLI.
                            return group.terminate(&mut child, KILL_GRACE).await;
                        }
                    }
                    if parser.finished() {
                        // Turno acabado: ya no se mete nada más; lo que esperaba, a la cola.
                        // Sin stdin, `claude` termina en cuanto no le queda nada que atender.
                        stdin = None;
                        steering.close();
                        while let Ok(req) = steering.try_recv() {
                            let _ = req.ack.send(false);
                        }
                        if held_done.is_none() {
                            break;
                        }
                        parser.resume();
                    }
                }
                drop(stdin);
                let status = match status {
                    Some(status) => status,
                    None => tokio::select! {
                        biased;
                        () = tx.closed() => return group.terminate(&mut child, KILL_GRACE).await,
                        result = group.wait(&mut child) => result,
                    },
                };
                group.disarm();
                if let Some(event) = terminal.or(held_done) {
                    let _ = tx.send(event).await;
                    return;
                }
                if !parser.finished() {
                    let tail = stderr_tail.await.unwrap_or_default();
                    let why = match status {
                        Ok(s) => format!("claude terminó sin resultado ({s})"),
                        Err(e) => format!("claude: {e}"),
                    };
                    let msg = if tail.is_empty() {
                        why
                    } else {
                        format!("{why}: {tail}")
                    };
                    for ev in crate::limits::first_use_events(crate::ENGINE_CLAUDE, msg) {
                        let _ = tx.send(ev).await;
                    }
                }
            });
            Ok(stream)
        })
    }
}

/// Escribe en stdin un mensaje de la persona para el turno en curso (#357).
async fn write_steer(stdin: &mut tokio::process::ChildStdin, text: &str) -> bool {
    let message = serde_json::json!({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "text", "text": text}]},
    });
    let line = format!("{message}\n");
    stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok()
}

/// Traduce las líneas `stream-json` de Claude Code a [`EngineEvent`]. Sin E/S: testeable.
#[derive(Debug, Default)]
pub struct ClaudeStreamParser {
    resumed: Option<String>,
    restores_cost: Option<bool>,
    previous_cost: Option<(Option<String>, u64)>,
    /// Texto acumulado de todos los deltas emitidos.
    text: String,
    /// Se han recibido deltas parciales desde el último mensaje `assistant` completo.
    partial_seen: bool,
    session_id: Option<String>,
    finished: bool,
    /// Nombre de cada herramienta por su `tool_use_id`, para nombrar sus resultados.
    tool_names: std::collections::HashMap<String, String>,
    /// Modelo que anuncia el `system/init` (#38).
    model: Option<String>,
    /// Tokens que ocupaba el contexto en la última llamada al modelo (#38).
    context_tokens: Option<u64>,
}

impl ClaudeStreamParser {
    /// Sesión solicitada con --resume, que puede diferir de la sesión efectiva.
    pub fn for_session(resumed: Option<String>) -> Self {
        Self {
            session_id: resumed.clone(),
            resumed,
            ..Self::default()
        }
    }

    fn restores_cost(version: &str) -> Option<bool> {
        let mut parts = version.split('.');
        let mut part = || parts.next()?.parse::<u32>().ok();
        Some((part()?, part()?, part()?) >= (2, 1, 277))
    }

    // Con entrada stream-json, usage es del turno y total_cost_usd suma los
    // resultados del proceso. Desde 2.1.277 se restaura también entre procesos.
    fn cost(&mut self, total: Option<u64>) -> (Option<u64>, Option<crate::SessionCost>) {
        let Some(total) = total else {
            return (None, None);
        };
        let previous = self
            .previous_cost
            .replace((self.session_id.clone(), total))
            .filter(|(id, _)| id == &self.session_id);
        let resumed = self.resumed.is_some() && self.resumed == self.session_id;
        let checkpoint = self
            .session_id
            .as_ref()
            .filter(|_| self.restores_cost == Some(true))
            .map(|session_id| crate::SessionCost {
                session_id: session_id.clone(),
                total_micros: total,
                resumed,
            });
        let cost = match previous {
            Some((_, before)) => Some(total.checked_sub(before).unwrap_or(total)),
            // Falta la referencia del daemon. Una versión desconocida tampoco
            // permite atribuir todo el histórico al primer turno reanudado.
            None if resumed && self.restores_cost != Some(false) => None,
            None => Some(total),
        };
        (cost, checkpoint)
    }

    /// Ya se ha emitido `Done` o `Error`.
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Sigue tras un `result` (#357): lo que venga se añade a la misma respuesta.
    pub fn resume(&mut self) {
        self.finished = false;
        self.partial_seen = false;
    }

    pub fn handle_line(&mut self, line: &str) -> Vec<EngineEvent> {
        let line = line.trim();
        if line.is_empty() || self.finished {
            return Vec::new();
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                tracing::debug!("línea no JSON de claude ignorada");
                return Vec::new();
            }
        };
        let mut out = Vec::new();
        match str_at(&v, "type") {
            "system" => {
                if str_at(&v, "subtype") == "init"
                    && let Some(m) = v.get("model").and_then(Value::as_str)
                {
                    self.model = Some(m.to_owned());
                }
                if str_at(&v, "subtype") == "init"
                    && let Some(s) = v.get("session_id").and_then(Value::as_str)
                {
                    self.restores_cost = Self::restores_cost(str_at(&v, "claude_code_version"));
                    self.session_id = Some(s.to_owned());
                    out.push(EngineEvent::SessionStarted {
                        session_id: s.to_owned(),
                    });
                }
            }
            "stream_event" => {
                let ev = &v["event"];
                match str_at(ev, "type") {
                    "content_block_start" if str_at(&ev["content_block"], "type") == "text" => {
                        self.separate_blocks(&mut out);
                    }
                    "content_block_delta" if str_at(&ev["delta"], "type") == "text_delta" => {
                        let t = str_at(&ev["delta"], "text");
                        if !t.is_empty() {
                            self.partial_seen = true;
                            self.push_delta(t, &mut out);
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => {
                // Lo que ocupa el contexto: la entrada entera de esta llamada (con la caché)
                // más lo que ha escrito.
                let u = &v["message"]["usage"];
                if u.is_object() {
                    let n = |k: &str| u[k].as_u64().unwrap_or(0);
                    self.context_tokens = Some(
                        n("input_tokens")
                            + n("cache_creation_input_tokens")
                            + n("cache_read_input_tokens")
                            + n("output_tokens"),
                    );
                }
                let blocks = v["message"]["content"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                for b in &blocks {
                    match str_at(b, "type") {
                        // Sin parciales (CLI antigua o flag ausente) el texto llega aquí entero.
                        "text" if !self.partial_seen => {
                            self.separate_blocks(&mut out);
                            self.push_delta(str_at(b, "text"), &mut out);
                        }
                        "tool_use" => {
                            if let Some(id) = b["id"].as_str() {
                                self.tool_names
                                    .insert(id.to_owned(), str_at(b, "name").to_owned());
                            }
                            out.push(EngineEvent::ToolUse {
                                tool: str_at(b, "name").to_owned(),
                                detail: summarize_tool_input(&b["input"]),
                            });
                            if str_at(b, "name") == "TodoWrite"
                                && let Some(plan) = todo_plan(&b["input"])
                            {
                                out.push(EngineEvent::Plan(plan));
                            }
                        }
                        _ => {}
                    }
                }
                self.partial_seen = false;
            }
            // Resultados de las herramientas: llegan como mensaje del usuario.
            "user" => {
                let blocks = v["message"]["content"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                for b in blocks.iter().filter(|b| str_at(b, "type") == "tool_result") {
                    let Some((id, tool)) = b["tool_use_id"]
                        .as_str()
                        .and_then(|id| Some((id, self.tool_names.remove(id)?)))
                    else {
                        continue;
                    };
                    out.push(EngineEvent::ToolResult {
                        id: Some(id.to_owned()),
                        tool,
                        output: crate::clip_tool_output(&tool_result_text(&b["content"])),
                        is_error: b["is_error"].as_bool().unwrap_or(false),
                    });
                }
            }
            "result" => {
                self.finished = true;
                if let Some(s) = v.get("session_id").and_then(Value::as_str) {
                    self.session_id = Some(s.to_owned());
                }
                let is_error =
                    v["is_error"].as_bool().unwrap_or(false) || str_at(&v, "subtype") != "success";
                if let Some(usage) = self.result_usage(&v) {
                    out.push(EngineEvent::Usage(usage));
                }
                if is_error {
                    // Al retomar una sesión que ya no existe, el motivo solo llega en `errors`.
                    let lost = v["errors"].as_array().and_then(|errors| {
                        errors
                            .iter()
                            .filter_map(Value::as_str)
                            .find(|e| crate::limits::lost_session(e))
                    });
                    let msg = match str_at(&v, "result") {
                        "" if let Some(lost) = lost => format!("claude: {lost}"),
                        "" if v["errors"].as_array().is_some_and(|errors| {
                            errors
                                .iter()
                                .filter_map(Value::as_str)
                                .any(crate::limits::signed_out)
                        }) =>
                        {
                            "claude: authentication required".to_owned()
                        }
                        "" => format!("claude: {}", str_at(&v, "subtype")),
                        r => r.to_owned(),
                    };
                    out.extend(crate::limits::first_use_events(crate::ENGINE_CLAUDE, msg));
                } else {
                    if self.text.is_empty() {
                        // Nada en streaming: usar el texto final como único delta.
                        let r = str_at(&v, "result").to_owned();
                        self.push_delta(&r, &mut out);
                    }
                    out.push(EngineEvent::Done {
                        text: self.text.clone(),
                        session_id: self.session_id.clone(),
                    });
                }
            }
            _ => {}
        }
        out
    }

    /// Uso de un `result` (#38): `usage` suma el bucle principal del turno; `total_cost_usd`
    /// es lo que calcula la propia CLI (con suscripción, lo que costaría por API);
    /// `modelUsage` trae el tamaño de la ventana de contexto de cada modelo.
    fn result_usage(&mut self, v: &Value) -> Option<TurnUsage> {
        let u = &v["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let models = v["modelUsage"].as_object();
        // El modelo principal: el anunciado o, si no, el que más salida ha escrito.
        let model = self.model.clone().or_else(|| {
            models?
                .iter()
                .max_by_key(|(_, m)| m["outputTokens"].as_u64().unwrap_or(0))
                .map(|(k, _)| k.clone())
        });
        let context_window = models.and_then(|m| {
            model
                .as_deref()
                .and_then(|id| m.get(id))
                .or_else(|| m.values().next())
                .and_then(|m| m["contextWindow"].as_u64())
        });
        let (cost_micros, session_cost) =
            self.cost(v["total_cost_usd"].as_f64().and_then(crate::usd_to_micros));
        let usage = TurnUsage {
            model,
            input_tokens: n("input_tokens"),
            output_tokens: n("output_tokens"),
            cache_read_tokens: n("cache_read_input_tokens"),
            cache_write_tokens: n("cache_creation_input_tokens"),
            cost_micros,
            session_cost,
            context_tokens: self.context_tokens,
            context_window,
        };
        (!usage.is_empty()).then_some(usage)
    }

    fn push_delta(&mut self, t: &str, out: &mut Vec<EngineEvent>) {
        if t.is_empty() {
            return;
        }
        self.text.push_str(t);
        out.push(EngineEvent::Delta(t.to_owned()));
    }

    /// Separa con una línea en blanco bloques de texto distintos dentro del mismo turno.
    fn separate_blocks(&mut self, out: &mut Vec<EngineEvent>) {
        if !self.text.is_empty() && !self.text.ends_with("\n\n") {
            let sep = if self.text.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            self.push_delta(sep, out);
        }
    }
}

fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Resumen corto de la entrada de una herramienta (orden, fichero, patrón…).
/// Texto del contenido de un `tool_result`: una cadena o una lista de bloques `text`.
fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Plan de un `TodoWrite` (#363): `{"todos": [{"content", "status", "activeForm"}]}`. Del
/// paso en curso se muestra `activeForm` si lo trae («Escribiendo los tests»).
fn todo_plan(input: &Value) -> Option<Vec<crate::PlanItem>> {
    let todos = input["todos"].as_array()?;
    Some(
        todos
            .iter()
            .filter_map(|t| {
                let status = str_at(t, "status");
                let text = match (status, str_at(t, "activeForm")) {
                    ("in_progress", a) if !a.trim().is_empty() => a,
                    _ => str_at(t, "content"),
                };
                (!text.trim().is_empty()).then(|| crate::PlanItem {
                    text: text.trim().to_owned(),
                    status: status.to_owned(),
                })
            })
            .collect(),
    )
}

fn summarize_tool_input(input: &Value) -> String {
    const KEYS: [&str; 7] = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
    ];
    let s = KEYS
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .unwrap_or("");
    let first_line = s.lines().next().unwrap_or("");
    if first_line.chars().count() > 120 {
        let cut: String = first_line.chars().take(119).collect();
        format!("{cut}…")
    } else {
        first_line.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(lines: &[&str]) -> Vec<EngineEvent> {
        let mut p = ClaudeStreamParser::default();
        lines.iter().flat_map(|l| p.handle_line(l)).collect()
    }

    const INIT: &str = r#"{"type":"system","subtype":"init","session_id":"abc","tools":[]}"#;

    #[test]
    fn partial_deltas_then_result() {
        let evs = feed(&[
            INIT,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ho"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"la"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hola"}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"hola","session_id":"abc"}"#,
        ]);
        assert_eq!(
            evs,
            vec![
                EngineEvent::SessionStarted {
                    session_id: "abc".into()
                },
                EngineEvent::Delta("ho".into()),
                EngineEvent::Delta("la".into()),
                EngineEvent::Done {
                    text: "hola".into(),
                    session_id: Some("abc".into())
                },
            ]
        );
    }

    #[test]
    fn todo_write_becomes_a_live_plan() {
        let evs = feed(&[
            INIT,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"TodoWrite","input":{"todos":[{"content":"Leer el código","status":"completed","activeForm":"Leyendo el código"},{"content":"Escribir los tests","status":"in_progress","activeForm":"Escribiendo los tests"},{"content":"Abrir el PR","status":"pending","activeForm":"Abriendo el PR"},{"content":"  ","status":"pending"}]}}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"abc"}"#,
        ]);
        let plan = evs
            .iter()
            .find_map(|e| match e {
                EngineEvent::Plan(p) => Some(p.clone()),
                _ => None,
            })
            .expect("plan");
        let item = |text: &str, status: &str| crate::PlanItem {
            text: text.into(),
            status: status.into(),
        };
        assert_eq!(
            plan,
            vec![
                item("Leer el código", "completed"),
                item("Escribiendo los tests", "in_progress"),
                item("Abrir el PR", "pending"),
            ]
        );
        // La herramienta se sigue viendo como siempre.
        assert!(
            evs.iter()
                .any(|e| matches!(e, EngineEvent::ToolUse { tool, .. } if tool == "TodoWrite"))
        );
    }

    #[test]
    fn tool_use_and_multiple_text_blocks() {
        let evs = feed(&[
            INIT,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Miro."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls -la\necho x"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"..."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hecho."}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Hecho.","session_id":"abc"}"#,
        ]);
        assert!(evs.contains(&EngineEvent::ToolUse {
            tool: "Bash".into(),
            detail: "ls -la".into()
        }));
        assert!(evs.contains(&EngineEvent::ToolResult {
            id: Some("t1".into()),
            tool: "Bash".into(),
            output: "...".into(),
            is_error: false
        }));
        // Resultado en bloques y con error.
        let more = feed(&[
            INIT,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t9","name":"Read","input":{"file_path":"/x"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t9","is_error":true,"content":[{"type":"text","text":"no existe"}]}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"otro","content":"x"}]}}"#,
        ]);
        assert_eq!(
            more.last(),
            Some(&EngineEvent::ToolResult {
                id: Some("t9".into()),
                tool: "Read".into(),
                output: "no existe".into(),
                is_error: true
            })
        );
        assert_eq!(
            evs.last(),
            Some(&EngineEvent::Done {
                text: "Miro.\n\nHecho.".into(),
                session_id: Some("abc".into())
            })
        );
    }

    #[test]
    fn usage_streaming_separates_cost_of_steering_and_old_versions() {
        // Secuencias ficticias. Los tokens ya son del turno aunque el coste crezca.
        for (version, first) in [("2.1.276", Some(70)), ("2.1.277", None), ("?", None)] {
            let mut parser = ClaudeStreamParser::for_session(Some("a".into()));
            parser.handle_line(
                &serde_json::json!({"type":"system","subtype":"init",
                "session_id":"a","claude_code_version":version})
                .to_string(),
            );
            for (id, total, expected) in [
                ("a", 70, first),
                ("a", 90, Some(20)),
                ("a", 90, Some(0)),
                ("a", 15, Some(15)),
                ("b", 38, Some(38)),
            ] {
                let events = parser.handle_line(
                    &serde_json::json!({"type":"result","subtype":"success",
                    "session_id":id,"total_cost_usd":f64::from(total) / 1e6,
                    "usage":{"input_tokens":8,"output_tokens":5}})
                    .to_string(),
                );
                let EngineEvent::Usage(u) = &events[0] else {
                    panic!("falta uso")
                };
                assert_eq!(u.cost_micros, expected);
                assert_eq!((u.input_tokens, u.output_tokens), (8, 5));
                assert_eq!(u.session_cost.is_some(), version == "2.1.277");
                parser.resume();
            }
        }
    }

    #[test]
    fn result_reports_usage_cost_and_context() {
        let evs = feed(&[
            r#"{"type":"system","subtype":"init","session_id":"abc","model":"claude-sonnet-x","tools":[]}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hola"}],"usage":{"input_tokens":3,"cache_creation_input_tokens":1000,"cache_read_input_tokens":20000,"output_tokens":12}}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"hola","session_id":"abc","total_cost_usd":0.0123456,"usage":{"input_tokens":5,"cache_creation_input_tokens":1000,"cache_read_input_tokens":40000,"output_tokens":30},"modelUsage":{"claude-sonnet-x":{"inputTokens":5,"outputTokens":30,"contextWindow":200000,"costUSD":0.0123456}}}"#,
        ]);
        let usage = evs
            .iter()
            .find_map(|e| match e {
                EngineEvent::Usage(u) => Some(u.clone()),
                _ => None,
            })
            .expect("uso");
        assert_eq!(
            usage,
            TurnUsage {
                model: Some("claude-sonnet-x".into()),
                input_tokens: 5,
                output_tokens: 30,
                cache_read_tokens: 40000,
                cache_write_tokens: 1000,
                cost_micros: Some(12346),
                session_cost: None,
                context_tokens: Some(21015),
                context_window: Some(200000),
            }
        );
        // El uso va justo antes del final.
        assert!(matches!(evs[evs.len() - 2], EngineEvent::Usage(_)));
        assert!(matches!(evs.last(), Some(EngineEvent::Done { .. })));
        // Sin `usage` ni coste no se inventa nada.
        let evs = feed(&[r#"{"type":"result","subtype":"success","is_error":false,"result":"x"}"#]);
        assert!(!evs.iter().any(|e| matches!(e, EngineEvent::Usage(_))));
    }

    #[test]
    fn result_only_and_garbage() {
        let evs = feed(&[
            "no soy json",
            r#"{"type":"result","subtype":"success","is_error":false,"result":"hola"}"#,
        ]);
        assert_eq!(
            evs,
            vec![
                EngineEvent::Delta("hola".into()),
                EngineEvent::Done {
                    text: "hola".into(),
                    session_id: None
                }
            ]
        );
    }

    #[test]
    fn error_result() {
        let evs = feed(&[
            INIT,
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"session_id":"abc"}"#,
        ]);
        assert_eq!(
            evs.last(),
            Some(&EngineEvent::Error(
                "El motor claude devolvió un error. Revisa su configuración y vuelve a intentarlo."
                    .into()
            ))
        );
    }

    /// Forma del `result` al retomar una sesión que la CLI ya no tiene: el motivo va en `errors`.
    #[test]
    fn a_lost_session_keeps_its_id_and_nothing_else() {
        let id = "01a2a00c-1443-77c4-b83f-099aebae4de5";
        let line = format!(
            r#"{{"type":"result","subtype":"error_during_execution","is_error":true,"session_id":"otra","result":"","errors":["No conversation found with session ID: {id} (/ruta/privada)"]}}"#
        );
        let Some(EngineEvent::Error(error)) = feed(&[&line]).pop() else {
            panic!("esperaba un error")
        };
        assert!(crate::limits::lost_session(&error), "{error}");
        assert!(error.contains(id) && !error.contains("privada"), "{error}");
        // Y los demás errores no se confunden.
        let other = feed(&[
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["fallo"]}"#,
        ]);
        assert!(
            matches!(other.last(), Some(EngineEvent::Error(e)) if !crate::limits::lost_session(e))
        );
    }

    #[test]
    fn args_new_and_resume() {
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            model: Some("sonnet".into()),
            ..Default::default()
        });
        let mut t = Turn {
            prompt: "x".into(),
            system_prompt: Some("Eres el coordinador".into()),
            ..Default::default()
        };
        let a = e.args_for(&t, "new-id");
        assert!(a.windows(2).any(|w| w == ["--session-id", "new-id"]));
        assert!(a.windows(2).any(|w| w == ["--model", "sonnet"]));
        assert!(
            a.windows(2)
                .any(|w| w == ["--append-system-prompt", "Eres el coordinador"])
        );
        t.session_id = Some("old".into());
        let a = e.args_for(&t, "new-id");
        assert!(a.windows(2).any(|w| w == ["--resume", "old"]));
        assert!(!a.iter().any(|x| x == "--session-id"));
        assert!(!a.iter().any(|x| x == "--mcp-config"));
    }

    #[test]
    fn terminal_command_resumes_with_tools_but_no_secrets_or_bot_permissions() {
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            model: Some("sonnet".into()),
            permission_mode: Some("acceptEdits".into()),
            extra_args: vec!["--verbose".into()],
            ..Default::default()
        });
        let server = crate::McpServer {
            name: "omabot".into(),
            command: PathBuf::from("/opt/omabot/omabotd"),
            args: vec!["mcp".into(), "--bot".into(), "b1".into()],
            env: vec![("OMABOT_TOOL_TOKEN".into(), "valor-de-prueba".into())],
            tools: vec!["omabot_ping".into()],
            permission_prompt_tool: Some("approval_prompt".into()),
        };
        let mut s = crate::TerminalSession {
            session_id: Some("s-vieja".into()),
            new_session_id: "s-nueva".into(),
            mcp_servers: vec![server],
        };
        let c = e.terminal_args(&s);
        assert!(c.resumed);
        assert_eq!(c.session_id, "s-vieja");
        assert_eq!(c.argv[0], "claude");
        assert!(c.argv.windows(2).any(|w| w == ["--resume", "s-vieja"]));
        assert!(c.argv.windows(2).any(|w| w == ["--model", "sonnet"]));
        let i = c.argv.iter().position(|x| x == "--mcp-config").unwrap();
        assert!(c.argv[i + 1].contains("omabotd"));
        assert!(!c.argv.iter().any(|a| a.contains("valor-de-prueba")));
        for flag in [
            "-p",
            "--allowedTools",
            "--permission-mode",
            "--permission-prompt-tool",
            "--append-system-prompt",
            "--verbose",
        ] {
            assert!(!c.argv.iter().any(|a| a == flag), "{flag} en {:?}", c.argv);
        }
        s.session_id = None;
        s.mcp_servers.clear();
        let c = e.terminal_args(&s);
        assert!(!c.resumed);
        assert_eq!(c.session_id, "s-nueva");
        assert!(c.argv.windows(2).any(|w| w == ["--session-id", "s-nueva"]));
        assert!(!c.argv.iter().any(|x| x == "--mcp-config"));
    }

    #[test]
    fn read_only_turn_only_reads_whatever_the_config_says() {
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            permission_mode: Some("bypassPermissions".into()),
            ..ClaudeCodeConfig::default()
        });
        let t = Turn {
            read_only: true,
            mcp_servers: vec![crate::McpServer {
                name: "omabot".into(),
                command: "omabotd".into(),
                args: vec![],
                env: vec![],
                tools: vec!["task_list".into()],
                permission_prompt_tool: None,
            }],
            // Las reglas `allow`/`ask` del bot no abren nada en una ronda; las `deny`, sí cuentan.
            allowed_tools: vec!["Bash(cargo test)".into()],
            ask_tools: vec!["Edit(./x)".into()],
            denied_tools: vec!["Grep".into()],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert_eq!(a.iter().filter(|x| *x == "--disallowedTools").count(), 1);
        assert!(settings_of(&a).get("permissions").is_none(), "{a:?}");
        let value = |flag: &str| {
            let i = a.iter().position(|x| x == flag).unwrap();
            a[i + 1].clone()
        };
        assert_eq!(value("--permission-mode"), "default");
        assert_eq!(a.iter().filter(|x| *x == "--permission-mode").count(), 1);
        let allowed = value("--allowedTools");
        assert!(allowed.contains("Read") && allowed.contains("mcp__omabot__task_list"));
        assert!(
            !allowed.contains("Bash") && !allowed.contains("Edit"),
            "{allowed}"
        );
        let denied = value("--disallowedTools");
        for t in ["Bash", "Edit", "Write", "WebFetch", "Task", "Grep"] {
            assert!(denied.split(',').any(|d| d == t), "{denied}");
        }
        assert!(!a.iter().any(|x| x == "--permission-prompt-tool"));
        assert!(e.read_only());
    }

    #[test]
    fn goal_budget_and_no_tools_cannot_be_overridden_by_cli_config() {
        let engine = ClaudeCodeEngine::new(ClaudeCodeConfig {
            permission_mode: Some("bypassPermissions".into()),
            extra_args: vec!["--dangerously-skip-permissions".into()],
            ..Default::default()
        });
        let mut turn = Turn {
            read_only: true,
            max_cost_micros: Some(12_345),
            system_prompt: Some("juez fijo".into()),
            ..Default::default()
        };
        let args = engine.args_for(&turn, "s");
        assert!(
            args.windows(2)
                .any(|w| w == ["--max-budget-usd", "0.012345"])
        );
        assert!(args.windows(2).any(|w| w == ["--tools", ""]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--system-prompt", "juez fijo"])
        );
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(!args.iter().any(|a| matches!(
            a.as_str(),
            "--allowedTools" | "--dangerously-skip-permissions" | "--mcp-config"
        )));
        turn.read_only = false;
        turn.write_access = true;
        let args = engine.args_for(&turn, "s");
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"])
        );
        assert!(!args.iter().any(|a| a == "bypassPermissions"));
        let tools = args.windows(2).find(|w| w[0] == "--tools").unwrap()[1]
            .split(',')
            .collect::<Vec<_>>();
        assert!(
            tools.contains(&"Bash") && !tools.contains(&"WebFetch") && !tools.contains(&"Agent")
        );
    }

    #[test]
    fn managed_developer_tools_reach_the_daemon_instead_of_native_allows() {
        let engine = ClaudeCodeEngine::new(ClaudeCodeConfig {
            permission_mode: Some("acceptEdits".into()),
            ..Default::default()
        });
        let args = engine.args_for(
            &Turn {
                managed_developer_permissions: true,
                write_access: true,
                ask_tools: vec!["Bash".into(), "Edit".into(), "Write".into()],
                ..Default::default()
            },
            "id",
        );
        let value = |key| &args.windows(2).find(|pair| pair[0] == key).unwrap()[1];
        assert_eq!(value("--permission-mode"), "default");
        assert!(!value("--allowedTools").contains("Bash"));
        assert!(!value("--allowedTools").contains("Edit"));
        assert!(
            !value("--allowedTools")
                .split(',')
                .any(|tool| tool == "Write")
        );
        assert!(value("--disallowedTools").contains("Bash(git merge:*)"));
        assert!(!value("--disallowedTools").contains("Bash(git commit:*)"));
        let settings: Value = serde_json::from_str(value("--settings")).unwrap();
        assert_eq!(
            settings["permissions"]["ask"],
            serde_json::json!(["Bash", "Edit", "Write"])
        );
    }

    #[test]
    fn write_access_opens_edits_and_dev_commands_but_never_push() {
        let e = ClaudeCodeEngine::default();
        let mut t = Turn {
            prompt: "x".into(),
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(!a.iter().any(|x| x == "--permission-mode"), "{a:?}");
        assert!(!a.iter().any(|x| x == "--allowedTools"), "{a:?}");

        t.write_access = true;
        let a = e.args_for(&t, "id");
        assert!(
            a.windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"])
        );
        let value = |flag: &str| {
            let i = a.iter().position(|x| x == flag).unwrap();
            a[i + 1].clone()
        };
        let allowed = value("--allowedTools");
        assert!(allowed.contains("Edit") && allowed.contains("Bash(cargo:*)"));
        assert!(!allowed.contains("git push") && !allowed.contains("git merge"));
        assert!(value("--disallowedTools").contains("Bash(git push:*)"));

        // Una configuración explícita manda sobre la de por defecto.
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            permission_mode: Some("default".into()),
            ..Default::default()
        });
        let a = e.args_for(&t, "id");
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "default"]));
    }

    #[test]
    fn args_with_mcp_server() {
        let e = ClaudeCodeEngine::default();
        let t = Turn {
            mcp_servers: vec![crate::McpServer {
                name: "omabot".into(),
                command: PathBuf::from("/opt/omabotd"),
                args: vec!["mcp".into()],
                env: vec![("OMABOT_TOOL_TOKEN".into(), "secreto".into())],
                tools: vec!["omabot_ping".into(), "bot_send".into()],
                permission_prompt_tool: None,
            }],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(!a.iter().any(|x| x == "--permission-prompt-tool"));
        let i = a.iter().position(|x| x == "--mcp-config").unwrap();
        let cfg: Value = serde_json::from_str(&a[i + 1]).unwrap();
        assert_eq!(cfg["mcpServers"]["omabot"]["command"], "/opt/omabotd");
        assert!(a.windows(2).any(|w| w
            == [
                "--allowedTools",
                "mcp__omabot__omabot_ping,mcp__omabot__bot_send"
            ]));
        assert!(!a.iter().any(|x| x.contains("secreto")));
    }

    #[test]
    fn permission_prompt_tool_bridges_engine_permissions() {
        let e = ClaudeCodeEngine::default();
        let t = Turn {
            write_access: true,
            mcp_servers: vec![crate::McpServer {
                name: "omabot".into(),
                command: PathBuf::from("/opt/omabotd"),
                args: vec!["mcp".into()],
                env: vec![],
                tools: vec![],
                permission_prompt_tool: Some("approval_prompt".into()),
            }],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(
            a.windows(2)
                .any(|w| w == ["--permission-prompt-tool", "mcp__omabot__approval_prompt"])
        );
        // Sigue habiendo servidor MCP aunque el bot no tenga herramientas, y la de permisos
        // no queda autorizada para el modelo.
        assert!(a.iter().any(|x| x == "--mcp-config"));
        let i = a.iter().position(|x| x == "--allowedTools").unwrap();
        assert!(!a[i + 1].contains("approval_prompt"));
    }

    #[test]
    fn rule_allowed_tools_go_to_allowed_tools() {
        let e = ClaudeCodeEngine::default();
        // Sin servidor MCP ni modo programador: solo las de las reglas.
        let t = Turn {
            allowed_tools: vec!["Bash(cargo test)".into(), "WebFetch(domain:docs.rs)".into()],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(a.windows(2).any(|w| w
            == [
                "--allowedTools",
                "Bash(cargo test),WebFetch(domain:docs.rs)"
            ]));
        // Con modo programador se suman, sin repetir, y lo prohibido sigue en
        // `--disallowedTools` (que en Claude Code gana a `--allowedTools`).
        let t = Turn {
            write_access: true,
            allowed_tools: vec!["Edit".into(), "Edit(./src/main.rs)".into()],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        let i = a.iter().position(|x| x == "--allowedTools").unwrap();
        let allowed: Vec<&str> = a[i + 1].split(',').collect();
        assert_eq!(allowed.iter().filter(|x| **x == "Edit").count(), 1);
        assert!(allowed.contains(&"Edit(./src/main.rs)"));
        assert!(a.iter().any(|x| x == "--disallowedTools"));
        assert!(settings_of(&a).get("permissions").is_none());
    }

    /// `--settings` del turno (siempre va: al menos, sin órdenes en las skills).
    fn settings_of(a: &[String]) -> Value {
        let i = a
            .iter()
            .position(|x| x == "--settings")
            .expect("--settings");
        let v: Value = serde_json::from_str(&a[i + 1]).unwrap();
        assert_eq!(v["disableSkillShellExecution"], true, "{v}");
        v
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn launch_temp_overrides_claude_settings_only_with_landlock() {
        let dir = tempfile::tempdir().unwrap();
        let parent = crate::LandlockPath::open_directory(dir.path()).unwrap();
        let temp = std::sync::Arc::new(crate::LaunchTemp::create(&parent, "run-").unwrap());
        let engine = ClaudeCodeEngine::new(ClaudeCodeConfig::default());
        assert!(
            settings_of(&engine.args_for(&Turn::default(), "s"))
                .get("env")
                .is_none()
        );
        let turn = Turn {
            landlock: Some(crate::EngineLandlock {
                launcher: "/bin/omabotd".into(),
                tools_socket: parent,
                writable_dirs: vec![temp.root().clone()],
                launch_temp: Some(temp.clone()),
            }),
            ..Turn::default()
        };
        let settings = settings_of(&engine.args_for(&turn, "s"));
        let path = temp.root().path().to_str().unwrap();
        assert_eq!(settings["env"]["TMPDIR"], path);
        assert_eq!(settings["env"]["CLAUDE_CODE_TMPDIR"], path);
    }

    #[test]
    fn skills_dir_goes_to_add_dir_once() {
        let e = ClaudeCodeEngine::default();
        let t = Turn {
            skills_dir: Some(PathBuf::from("/datos/run/skills/t1")),
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(
            a.windows(2)
                .any(|w| w == ["--add-dir", "/datos/run/skills/t1"])
        );
        assert_eq!(a.iter().filter(|x| *x == "--add-dir").count(), 1);
        settings_of(&a);
        assert!(e.native_skills());
    }

    #[test]
    fn rule_deny_and_ask_reach_claude() {
        let e = ClaudeCodeEngine::default();
        let t = Turn {
            write_access: true,
            denied_tools: vec!["Bash(cargo publish:*)".into(), "Bash(git push:*)".into()],
            ask_tools: vec!["Edit(./Cargo.toml)".into()],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        let value = |flag: &str| {
            let i = a.iter().position(|x| x == flag).unwrap();
            a[i + 1].clone()
        };
        let denied = value("--disallowedTools");
        assert!(denied.contains("Bash(git reset:*)"), "{denied}");
        assert!(denied.ends_with(",Bash(cargo publish:*)"), "{denied}");
        assert_eq!(denied.matches("Bash(git push:*)").count(), 1, "{denied}");
        let settings: Value = serde_json::from_str(&value("--settings")).unwrap();
        assert_eq!(
            settings,
            serde_json::json!({
                "disableSkillShellExecution": true,
                "permissions": {"ask": ["Edit(./Cargo.toml)"]}
            })
        );
        // Sin modo programador, solo las de las reglas.
        let t = Turn {
            denied_tools: vec!["WebFetch".into()],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(a.windows(2).any(|w| w == ["--disallowedTools", "WebFetch"]));
    }

    #[test]
    fn attachments_go_as_paths_or_images() {
        let tmp = tempfile::Builder::new()
            .prefix("omabot-claude-att-")
            .tempdir()
            .unwrap();
        let dir = tmp.path();
        let png = dir.join("captura.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nfalso").unwrap();
        let pdf = crate::TurnAttachment {
            path: dir.join("informe.pdf"),
            name: "informe.pdf".into(),
            mime: "application/pdf".into(),
            size: 10,
            image: false,
            text: None,
        };
        let e = ClaudeCodeEngine::default();

        // Solo un PDF: texto con la ruta y permiso de lectura de su directorio.
        let t = Turn {
            prompt: "Resume".into(),
            attachments: vec![pdf.clone()],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(
            a.windows(2)
                .any(|w| w == ["--add-dir", dir.to_str().unwrap()])
        );
        assert!(a.windows(2).any(|w| w == ["--input-format", "stream-json"]));
        let stdin = e.stdin_for(&t);
        let v: Value = serde_json::from_str(stdin.trim_end()).unwrap();
        let text = v["message"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Resume\n\nAdjuntos"));
        assert!(text.contains(&pdf.path.display().to_string()));
        assert_eq!(v["message"]["content"].as_array().unwrap().len(), 1);

        // Con una imagen: stream-json con un bloque de texto y otro de imagen.
        let image = crate::TurnAttachment {
            path: png.clone(),
            name: "captura.png".into(),
            mime: "image/png".into(),
            size: 13,
            image: true,
            text: None,
        };
        let t = Turn {
            prompt: "¿Qué ves?".into(),
            attachments: vec![image, pdf],
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(a.windows(2).any(|w| w == ["--input-format", "stream-json"]));
        assert_eq!(a.iter().filter(|x| *x == "--add-dir").count(), 1);
        let stdin = e.stdin_for(&t);
        assert!(stdin.ends_with('\n') && stdin.lines().count() == 1);
        let v: Value = serde_json::from_str(stdin.trim_end()).unwrap();
        assert_eq!(v["type"], "user");
        let content = v["message"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert!(
            content[0]["text"]
                .as_str()
                .unwrap()
                .contains("[imagen incluida")
        );
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "iVBORw0KGgpmYWxzbw==");
    }

    /// Un `claude` inexistente debe fallar al lanzar, no colgarse.
    #[tokio::test]
    async fn missing_binary_fails_fast() {
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            program: PathBuf::from("/nonexistent/omabot-claude"),
            ..Default::default()
        });
        assert!(matches!(
            e.start(Turn::default()).await,
            Err(EngineError::Spawn(_))
        ));
    }

    /// Simula la CLI con un script de shell que escupe stream-json.
    #[cfg(unix)]
    #[tokio::test]
    async fn fake_cli_process() {
        // El directorio se borra al final, después de soltar el proceso (`s`).
        let tmp = tempfile::Builder::new()
            .prefix("omabot-claude-test-")
            .tempdir()
            .unwrap();
        let script = tmp.path().join("claude");
        crate::process::tests::write_script(
            &script,
            "#!/bin/sh\nhead -n 1 >/dev/null\n\
             echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}'\n\
             echo '{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hola\"}}}'\n\
             echo '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"hola\",\"session_id\":\"s1\"}'\n",
        );

        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            program: script,
            ..Default::default()
        });
        let turn = Turn {
            prompt: "hola".into(),
            ..Default::default()
        };
        let mut s = crate::process::tests::start_retrying(&e, turn).await;
        let mut evs = Vec::new();
        while let Some(ev) = s.next().await {
            evs.push(ev);
        }
        assert_eq!(
            evs.last(),
            Some(&EngineEvent::Done {
                text: "hola".into(),
                session_id: Some("s1".into())
            })
        );
    }
    /// CLI falsa para dirigir el turno (#357): lee el prompt, dice «trabajando» y espera otra
    /// línea. Con `tarde`, responde antes de leerla (como Claude cuando ya no quedan
    /// herramientas) y atiende lo metido con un segundo `result`.
    #[cfg(unix)]
    fn steer_cli(dir: &std::path::Path, late: bool) -> PathBuf {
        let script = dir.join(if late {
            "claude-tarde"
        } else {
            "claude-dirigido"
        });
        let init = r#"echo '{"type":"system","subtype":"init","session_id":"s1"}'"#;
        let delta = |t: &str| {
            format!(
                r#"echo '{{"type":"stream_event","event":{{"type":"content_block_start","content_block":{{"type":"text"}}}}}}'
echo '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{t}"}}}}}}'"#
            )
        };
        let result = r#"echo '{"type":"result","subtype":"success","is_error":false,"result":"x","session_id":"s1"}'"#;
        let extract = r#"sed -n 's/.*"text":"\([^"]*\)".*/\1/p'"#;
        let body = if late {
            format!(
                "#!/bin/sh
head -n 1 >/dev/null
{init}
{}
sleep 1
{result}
                 if IFS= read -r l; then t=$(printf '%s' \"$l\" | {extract}); {}
{result}
fi
                 cat >/dev/null
",
                delta("trabajando"),
                delta(r#"visto '"$t"'"#),
            )
        } else {
            format!(
                "#!/bin/sh
head -n 1 >/dev/null
{init}
{}
                 IFS= read -r l; t=$(printf '%s' \"$l\" | {extract})
{}
{result}
cat >/dev/null
",
                delta("trabajando"),
                delta(r#" y '"$t"'"#),
            )
        };
        crate::process::tests::write_script(&script, &body.replace("\\\"", "\""));
        script
    }

    #[cfg(unix)]
    async fn steered_turn(late: bool) -> (Vec<EngineEvent>, bool) {
        let dir = tempfile::tempdir().unwrap();
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            program: steer_cli(dir.path(), late),
            ..Default::default()
        });
        let turn = Turn {
            prompt: "hola".into(),
            ..Default::default()
        };
        let mut s = crate::process::tests::start_retrying(&e, turn).await;
        let steer = s.steerer().expect("claude se deja dirigir");
        let mut evs = Vec::new();
        // Espera a «trabajando» y mete el mensaje.
        while let Some(ev) = s.next().await {
            let working = ev == EngineEvent::Delta("trabajando".into());
            evs.push(ev);
            if working {
                break;
            }
        }
        let ok = steer.steer("BANANA".into()).await;
        while let Some(ev) = s.next().await {
            evs.push(ev);
        }
        // Acabado el turno, ya no se puede meter nada.
        assert!(!steer.steer("tarde".into()).await);
        (evs, ok)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn steering_writes_a_user_message_into_the_running_turn() {
        let (evs, ok) = steered_turn(false).await;
        assert!(ok);
        assert_eq!(
            evs.last(),
            Some(&EngineEvent::Done {
                text: "trabajando\n\n y BANANA".into(),
                session_id: Some("s1".into())
            }),
            "{evs:?}"
        );
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, EngineEvent::Done { .. }))
                .count(),
            1
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_late_steer_is_answered_in_the_same_reply() {
        let (evs, ok) = steered_turn(true).await;
        assert!(ok);
        let finals: Vec<_> = evs
            .iter()
            .filter(|e| matches!(e, EngineEvent::Done { .. } | EngineEvent::Error(_)))
            .collect();
        assert_eq!(
            finals,
            [&EngineEvent::Done {
                text: "trabajando\n\nvisto BANANA".into(),
                session_id: Some("s1".into())
            }],
            "{evs:?}"
        );
    }

    #[test]
    fn effort_goes_to_effort_flag_only_when_valid() {
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig::default());
        let mut t = Turn {
            effort: Some("xhigh".into()),
            ..Default::default()
        };
        let a = e.args_for(&t, "id");
        assert!(a.windows(2).any(|w| w == ["--effort", "xhigh"]), "{a:?}");
        t.effort = Some("turbo".into());
        assert!(!e.args_for(&t, "id").iter().any(|x| x == "--effort"));
        t.effort = None;
        assert!(!e.args_for(&t, "id").iter().any(|x| x == "--effort"));
        assert!(e.supports_effort());
    }

    #[test]
    fn isolated_config_dir_reaches_the_terminal_and_its_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            config_dir: Some(tmp.path().to_path_buf()),
            ..Default::default()
        });
        let c = e.terminal_args(&crate::TerminalSession {
            session_id: Some("s-1".into()),
            new_session_id: "s-2".into(),
            mcp_servers: vec![],
        });
        assert_eq!(c.argv[0], "env");
        assert_eq!(
            c.argv[1],
            format!("CLAUDE_CONFIG_DIR={}", tmp.path().display())
        );
        assert_eq!(c.argv[2], "claude");
        // Las sesiones del bot aislado están en su carpeta, no en la de la persona.
        let cwd = std::path::Path::new("/srv/proyecto");
        let since = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
        let project = tmp
            .path()
            .join("projects")
            .join(crate::claude_project_key(cwd));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("s-nueva.jsonl"), "{}").unwrap();
        assert_eq!(e.latest_session(cwd, since).as_deref(), Some("s-nueva"));
    }

    /// El proceso de `claude` recibe `CLAUDE_CONFIG_DIR` y `--effort` (#370, #372).
    #[cfg(unix)]
    #[tokio::test]
    async fn isolated_process_gets_its_config_dir_and_effort() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("claude");
        crate::process::tests::write_script(
            &script,
            "#!/bin/sh\nhead -n 1 >/dev/null\n\
             e=none\nwhile [ $# -gt 0 ]; do [ \"$1\" = --effort ] && e=$2; shift; done\n\
             echo \"{\\\"type\\\":\\\"result\\\",\\\"subtype\\\":\\\"success\\\",\\\"is_error\\\":false,\\\"result\\\":\\\"$CLAUDE_CONFIG_DIR $e\\\",\\\"session_id\\\":\\\"s1\\\"}\"\n",
        );
        let home = tmp.path().join("home-del-bot");
        let e = ClaudeCodeEngine::new(ClaudeCodeConfig {
            program: script,
            config_dir: Some(home.clone()),
            ..Default::default()
        });
        let turn = Turn {
            prompt: "hola".into(),
            effort: Some("low".into()),
            ..Default::default()
        };
        let mut s = crate::process::tests::start_retrying(&e, turn).await;
        let mut last = None;
        while let Some(ev) = s.next().await {
            last = Some(ev);
        }
        assert_eq!(
            last,
            Some(EngineEvent::Done {
                text: format!("{} low", home.display()),
                session_id: Some("s1".into()),
            })
        );
    }
}
