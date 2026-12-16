//! CDP por tuberías privadas. Chromium nunca escucha en un puerto de depuración.

use std::{ffi::OsString, path::Path, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

const MAX_MESSAGE: usize = 8 * 1024 * 1024;
const PIPE_ERROR: &str = "se perdió la conexión privada con Chromium";

pub(super) struct Cdp {
    child: Child,
    group: Option<omabot_engines::ProcessGroup>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
    pub session: Option<String>,
}

impl Cdp {
    pub async fn start(program: &Path, profile: &Path, visible: bool) -> Result<Self, String> {
        // CDP espera fd 3 (entrada) y fd 4 (salida). Nunca abre un puerto.
        let mut profile_arg = OsString::from("--user-data-dir=");
        profile_arg.push(profile);
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                r#"exec 3<&0 4>&1; exec "$@" </dev/null >/dev/null"#,
                "omabot-cdp",
            ])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", profile)
            .env("XDG_CONFIG_HOME", profile.join("config"))
            .env("XDG_CACHE_HOME", profile.join("cache"))
            .env("XDG_DATA_HOME", profile.join("data"));
        if visible {
            // Solo la ventana humana usa la red normal y recibe el entorno gráfico.
            for key in [
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "XDG_RUNTIME_DIR",
                "XAUTHORITY",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            if std::env::var_os("XAUTHORITY").is_none()
                && let Some(home) = std::env::var_os("HOME")
            {
                command.env("XAUTHORITY", Path::new(&home).join(".Xauthority"));
            }
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                command.env("XDG_SESSION_TYPE", "wayland");
            }
        } else {
            // Ni las pestañas no controladas ni los servicios de fondo pueden usar la red.
            command.args(["unshare", "--user", "--map-current-user", "--net", "--"]);
        }
        command.arg(program);
        if !visible {
            command.arg("--headless");
        }
        command
            .args([
                "--remote-debugging-pipe",
                // Conserva también las cookies de sesión sin restaurar las pestañas humanas.
                "--no-startup-window",
                "--restore-last-session",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-mode",
                "--disable-background-networking",
                "--disable-component-update",
                "--disable-extensions",
                "--disable-sync",
                "--disable-domain-reliability",
                "--no-pings",
                "--no-proxy-server",
                "--password-store=basic",
            ])
            .arg(profile_arg);
        let contained = !visible && cfg!(target_os = "linux");
        let (mut command, execution) =
            omabot_engines::Execution::prepare(command, contained.then_some("navegador"), true)
                .await;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let (mut child, group) = if !contained {
            (
                command
                    .spawn()
                    .map_err(|_| "no se pudo arrancar Chromium")?,
                None,
            )
        } else {
            let (child, group) = execution
                .spawn(command)
                .map_err(|_| "no se pudo arrancar Chromium")?;
            (child, Some(group))
        };
        let input = child.stdin.take().ok_or(PIPE_ERROR)?;
        let output = child.stdout.take().ok_or(PIPE_ERROR)?;
        Ok(Self {
            child,
            group,
            input,
            output: BufReader::new(output),
            id: 0,
            session: None,
        })
    }

    /// Solo para órdenes a nivel de navegador, sin suscribirse a páginas.
    pub async fn browser_command(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(method, params).await?;
        loop {
            let message = self.next().await?;
            if message["id"].as_u64() == Some(id) {
                return Self::result(message, method);
            }
        }
    }

    pub async fn exited(&mut self) {
        let _ = self.wait().await;
    }

    async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        if let Some(group) = &mut self.group {
            let status = group.wait(&mut self.child).await;
            if let Some(group) = self.group.take() {
                group.disarm();
            }
            status
        } else {
            self.child.wait().await
        }
    }

    /// No se abre otro proceso con este perfil hasta recoger al anterior.
    /// `false` indica que no se pudo confirmar el cierre ordenado.
    pub async fn close(mut self) -> bool {
        self.session = None;
        let graceful = tokio::time::timeout(Duration::from_secs(3), async {
            let _ = self.send("Browser.close", json!({})).await;
            self.wait().await.is_ok_and(|status| status.success())
        })
        .await
        .unwrap_or(false);
        if !graceful {
            if let Some(group) = self.group.take() {
                group
                    .terminate(&mut self.child, omabot_engines::KILL_GRACE)
                    .await;
            } else {
                let _ = self.child.kill().await;
            }
        }
        graceful
    }

    pub async fn send(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.id += 1;
        let mut message = json!({"id":self.id,"method":method,"params":params});
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        let mut bytes = message.to_string().into_bytes();
        bytes.push(0);
        self.input.write_all(&bytes).await.map_err(|_| PIPE_ERROR)?;
        Ok(self.id)
    }

    pub async fn next(&mut self) -> Result<Value, String> {
        let mut message = Vec::new();
        loop {
            let buffer = self.output.fill_buf().await.map_err(|_| PIPE_ERROR)?;
            if buffer.is_empty() {
                return Err(PIPE_ERROR.into());
            }
            let end = buffer.iter().position(|&b| b == 0);
            let len = end.unwrap_or(buffer.len());
            if len > MAX_MESSAGE - message.len() {
                return Err("Chromium devolvió una respuesta demasiado grande".into());
            }
            message.extend_from_slice(&buffer[..len]);
            self.output.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                return serde_json::from_slice(&message).map_err(|_| PIPE_ERROR.into());
            }
        }
    }

    pub fn result(message: Value, method: &str) -> Result<Value, String> {
        if message.get("error").is_some() {
            Err(format!("Chromium rechazó la operación {method}"))
        } else {
            Ok(message.get("result").cloned().unwrap_or(Value::Null))
        }
    }
}
