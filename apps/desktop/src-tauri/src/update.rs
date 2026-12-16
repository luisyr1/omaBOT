//! Consulta de solo lectura, independiente del puente con el daemon.
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::OnceCell;

// Una sola consulta por proceso, incluso si se recarga la webview.
static CHECK: OnceCell<Option<Value>> = OnceCell::const_new();

#[tauri::command]
pub async fn check_update() -> Option<Value> {
    CHECK
        .get_or_init(|| async {
            // Se instalan juntos. No buscar otro ejecutable en el PATH al arrancar.
            let cli = std::env::current_exe().ok()?.with_file_name("omabot");
            // La CLI dispone de 30 segundos para consultar el origen.
            let mut command = Command::new(cli);
            select_profile(&mut command, omabot_proto::paths::instance_name());
            query(command, Duration::from_secs(35)).await
        })
        .await
        .clone()
}

fn select_profile(command: &mut Command, instance: &str) {
    if let Some(name) = instance.strip_prefix("omabot-") {
        command.args(["--profile", name]);
    }
}

// Instalación con el contrato de #799. En otras plataformas queda el aviso de solo lectura.
#[cfg(unix)]
pub(crate) mod operation;

async fn query(mut command: Command, limit: Duration) -> Option<Value> {
    let child = command
        .args(["actualizar", "--comprobar", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    collect(child, limit).await
}

async fn collect(mut child: Child, limit: Duration) -> Option<Value> {
    const MAX_BYTES: u64 = 16 * 1024;
    let result = tokio::time::timeout(limit, async {
        let mut stdout = child.stdout.take()?.take(MAX_BYTES + 1);
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).await.ok()?;
        if bytes.len() as u64 > MAX_BYTES || !child.wait().await.ok()?.success() {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    })
    .await;
    // Si la lectura o el plazo interrumpieron la espera, recoger al hijo
    // aquí mismo. kill_on_drop solo cubre la cancelación de la tarea.
    if child.id().is_some() {
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    result.ok()?
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    async fn fake(script: &str) -> Option<Value> {
        let mut command = Command::new("sh");
        command.args(["-c", script, "omabot"]);
        query(command, Duration::from_millis(500)).await
    }

    #[tokio::test]
    async fn only_reads_one_successful_json_result() {
        assert_eq!(
            fake(r#"test "$#" = 3 && test "$*" = "actualizar --comprobar --json" && echo '{}'"#)
                .await,
            Some(serde_json::json!({}))
        );
        for script in [
            "echo ayuda",
            "echo '{}'; exit 1",
            "echo '{}{}'",
            "printf '%20000s{}' ''",
            "exec sleep 5",
        ] {
            assert_eq!(fake(script).await, None);
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn reaps_child_before_returning_on_timeout_or_excess_output() {
        for script in ["exec sleep 5", "printf '%20000s{}' ''; exec sleep 5"] {
            let child = Command::new("sh")
                .args(["-c", script])
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let pid = child.id().unwrap();
            let result = collect(child, Duration::from_millis(500)).await;
            assert_eq!(result, None);
            let entry = std::path::PathBuf::from(format!("/proc/{pid}"));
            assert!(!entry.try_exists().unwrap(), "Hijo sin recoger: {pid}");
        }
    }
}
