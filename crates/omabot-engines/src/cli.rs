//! E/S común para los motores con salida JSONL.

use std::io;
use std::path::Path;
use std::process::Stdio;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::process::{Execution, KILL_GRACE};
use crate::{EngineError, EngineEvent, EngineStream};

pub(crate) fn text_at<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub(crate) fn push_delta(text: &mut String, delta: &str, events: &mut Vec<EngineEvent>) {
    if !delta.is_empty() {
        text.push_str(delta);
        events.push(EngineEvent::Delta(delta.to_owned()));
    }
}

pub(crate) fn run_json_cli(
    mut command: Command,
    execution: Execution,
    cwd: Option<&Path>,
    name: &'static str,
    input: Option<String>,
    mut parse: impl FnMut(&str) -> Vec<EngineEvent> + Send + 'static,
) -> Result<EngineStream, EngineError> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let (mut child, mut group) = execution.spawn(command)?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().expect("stdout con pipe");
    let stderr = child.stderr.take().expect("stderr con pipe");
    let (tx, mut stream) = EngineStream::channel();
    let exit = stream.exit_guard();

    tokio::spawn(async move {
        let _exit = exit;
        group.observe_scope(&child).await;
        let run = async {
            let write = async {
                if let (Some(mut stdin), Some(input)) = (stdin, input) {
                    stdin.write_all(input.as_bytes()).await?;
                    stdin.shutdown().await?;
                }
                Ok::<_, io::Error>(())
            };
            let read = async {
                let mut terminal = None;
                let mut lines = BufReader::new(stdout).lines();
                while let Some(line) = lines.next_line().await? {
                    if terminal.is_some() {
                        continue;
                    }
                    for event in parse(&line) {
                        if matches!(event, EngineEvent::Done { .. } | EngineEvent::Error(_)) {
                            terminal = Some(event);
                            break;
                        }
                        if tx.send(event).await.is_err() {
                            return Ok(None);
                        }
                    }
                }
                Ok::<_, io::Error>(terminal)
            };
            let (write, terminal, stderr, status) =
                tokio::join!(write, read, stderr_tail(stderr), group.wait(&mut child));
            match (terminal, status) {
                (Ok(Some(event @ EngineEvent::Error(_))), _) => event,
                (Ok(Some(event)), Ok(status)) if status.success() => event,
                (terminal, status) => {
                    let reason = match (terminal, status, write) {
                        (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                            error.to_string()
                        }
                        (_, Ok(status), _) if status.success() => {
                            "terminó sin evento final".to_owned()
                        }
                        (_, Ok(status), _) => format!("terminó con {status}"),
                    };
                    // stderr puede incluir configuración local o credenciales. Solo se usa
                    // para reconocer casos conocidos; nunca se copia al mensaje visible.
                    let diagnostic = format!("{reason}: {}", stderr.trim());
                    EngineEvent::Error(crate::limits::first_use_error(name, &diagnostic)
                        .unwrap_or_else(|| format!("{name}: {reason}. Comprueba que la CLI está instalada, tiene permiso de ejecución y vuelve a intentarlo.")))
                }
            }
        };
        let cancelled = tokio::select! {
            biased;
            () = tx.closed() => true,
            event = run => {
                // Un límite de uso de la suscripción se anuncia antes del error (#39).
                let events = match event {
                    EngineEvent::Error(message) => crate::limits::first_use_events(name, message),
                    event => vec![event],
                };
                for event in events {
                    let _ = tx.send(event).await;
                }
                false
            }
        };
        // Cancelado (el consumidor soltó el flujo): se mata todo el grupo de la CLI.
        if cancelled {
            group.terminate(&mut child, KILL_GRACE).await;
        } else {
            group.disarm();
        }
    });

    Ok(stream)
}

/// Drena stderr conservando solo los últimos bytes para diagnosticar fallos.
pub(crate) async fn stderr_tail(mut stderr: impl AsyncRead + Unpin) -> String {
    const LIMIT: usize = 4096;
    let mut tail = Vec::new();
    let mut chunk = [0; LIMIT];
    while let Ok(size @ 1..) = stderr.read(&mut chunk).await {
        let discard = (tail.len() + size).saturating_sub(LIMIT);
        tail.drain(..discard);
        tail.extend_from_slice(&chunk[..size]);
    }
    String::from_utf8_lossy(&tail).into_owned()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{path::PathBuf, time::Duration};

    use tokio::time::{sleep, timeout};

    use super::*;

    #[tokio::test]
    async fn dropping_idle_stream_kills_child() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo $$; exec sleep 30"]);
        let mut stream = run_json_cli(command, Execution::default(), None, "test", None, |pid| {
            vec![EngineEvent::Delta(pid.to_owned())]
        })
        .unwrap();
        let Some(EngineEvent::Delta(pid)) = timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
        else {
            panic!("el proceso de prueba no publicó su PID");
        };
        let process = PathBuf::from("/proc").join(pid);
        assert!(process.exists());
        drop(stream);
        timeout(Duration::from_secs(2), async {
            while process.exists() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("el hijo se quedó vivo tras soltar el flujo");
    }
}
