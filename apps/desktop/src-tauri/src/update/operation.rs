//! Transporte de #799. La instancia la elige el proceso, nunca la webview.
use super::*;
use omabot_proto::MessageId;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex;

#[derive(Deserialize, PartialEq)]
pub(crate) struct Origin {
    channel: String,
    url: String,
    branch: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum Request {
    Check,
    Install { origin: Origin, sha: String },
    Result { id: MessageId },
    Cancel { id: MessageId },
}

const DEFAULT_INSTANCE: &str = "omabot";

#[tauri::command]
pub(crate) fn update_profile() -> &'static str {
    omabot_proto::paths::instance_name()
}

#[tauri::command]
pub(crate) async fn run_update(
    window: tauri::WebviewWindow,
    operation: Request,
    progress: tauri::ipc::Channel<Value>,
) -> Option<Value> {
    static OFFER: Mutex<Option<(Origin, String)>> = Mutex::const_new(None);
    if window.label() != crate::quick::MAIN {
        return None;
    }
    let command = Command::new(std::env::current_exe().ok()?.with_file_name("omabot"));
    dispatch(command, update_profile(), &OFFER, operation, |event| {
        let _ = progress.send(event);
    })
    .await
}

fn target(result: &Value) -> Option<(Origin, String)> {
    let origin: Origin = serde_json::from_value(result.get("origin")?.clone()).ok()?;
    let installed = result["installed"]["sha"].as_str()?;
    let candidate = result["candidate"]["sha"].as_str()?;
    let valid_sha = |s: &str| {
        matches!(s.len(), 40 | 64)
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    };
    (result["schema"] == 1
        && result["type"] == "result"
        && result["status"] == "available"
        && result["can_install"] == true
        && result.get("operation_id").is_none()
        && origin.channel == "development"
        && origin.url.starts_with("https://")
        && !origin.branch.is_empty()
        && valid_sha(installed)
        && valid_sha(candidate)
        && installed != candidate
        && [
            &result["message"],
            &result["installed"]["version"],
            &result["candidate"]["version"],
        ]
        .iter()
        .all(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())))
    .then(|| (origin, candidate.to_owned()))
}

async fn dispatch(
    mut command: Command,
    instance: &str,
    offer: &Mutex<Option<(Origin, String)>>,
    request: Request,
    progress: impl FnMut(Value),
) -> Option<Value> {
    select_profile(&mut command, instance);
    match request {
        Request::Check => {
            let mut slot = offer.lock().await;
            *slot = None;
            let result = query(command, Duration::from_secs(35)).await?;
            // Un perfil explícito nunca queda autorizado, aunque la CLI lo permita.
            *slot = (instance == DEFAULT_INSTANCE)
                .then(|| target(&result))
                .flatten();
            return Some(result);
        }
        Request::Install { origin, sha } => {
            let (approved, revision) = offer.lock().await.take()?;
            if approved != origin || revision != sha {
                return None;
            }
            command.args([
                "actualizar",
                "--si",
                "--canal",
                &origin.channel,
                "--url",
                &origin.url,
                "--rama",
                &origin.branch,
                "--sha",
                &sha,
            ]);
        }
        Request::Result { id } => {
            command
                .args(["actualizar", "--resultado"])
                .arg(id.to_string());
        }
        Request::Cancel { id } => {
            command
                .args(["actualizar", "--cancelar"])
                .arg(id.to_string());
        }
    }
    let mut child = command
        .arg("--json")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let result = read_events(child.stdout.take()?, progress).await;
    // El código 1 también transporta resultados recuperables.
    let code = child.wait().await.ok()?.code()?;
    let result = result?;
    let success = matches!(
        result["status"].as_str()?,
        "installed" | "up_to_date" | "cancel_requested"
    );
    (code == i32::from(!success)).then_some(result)
}

async fn read_events(
    stdout: tokio::process::ChildStdout,
    mut progress: impl FnMut(Value),
) -> Option<Value> {
    let mut stdout = BufReader::new(stdout);
    let mut result = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut stdout)
            .take(16385)
            .read_until(b'\n', &mut line)
            .await
            .ok()?;
        if size == 0 {
            break;
        }
        if size > 16384 || !line.ends_with(b"\n") || result.is_some() {
            return None;
        }
        let event: Value = serde_json::from_slice(&line).ok()?;
        match event["type"].as_str()? {
            "progress" => progress(event),
            "result" => result = Some(event),
            _ => return None,
        }
    }
    result
}

#[tokio::test]
async fn refuses_changed_target_and_replay_even_after_failure_without_id() {
    let sha = "a".repeat(40);
    let origin = || Origin {
        channel: "development".into(),
        url: "https://example.invalid/r".into(),
        branch: "next".into(),
    };
    let offer = Mutex::new(Some((origin(), sha.clone())));
    let failure = serde_json::json!({
        "schema":1,"type":"result","status":"state_error","can_install":false
    });
    let attempt = |branch: &str| {
        let mut command = Command::new("sh");
        command
            .env_clear()
            .env("result", failure.to_string())
            .args(["-c", r#"echo "$result"; exit 1"#, "omabot"]);
        let request = Request::Install {
            origin: Origin {
                branch: branch.into(),
                ..origin()
            },
            sha: sha.clone(),
        };
        dispatch(command, "omabot", &offer, request, |_| {})
    };
    assert_eq!(attempt("other").await, None);
    assert_eq!(attempt("next").await, None);
    *offer.lock().await = Some((origin(), sha.clone()));
    assert_eq!(attempt("next").await, Some(failure.clone()));
    assert_eq!(attempt("next").await, None);
}

#[tokio::test]
async fn fake_cli_receives_profile_target_and_operation() {
    use serde_json::json;
    let id = "00000000-0000-0000-0000-000000000001";
    let sha = "a".repeat(40);
    let offer = Mutex::new(None);
    let available = json!({
        "schema":1,"type":"result","status":"available","can_install":true,"message":"Disponible",
        "origin":{"channel":"development","url":"https://example.invalid/r","branch":"next"},
        "installed":{"version":"1","sha":"b".repeat(40)},"candidate":{"version":"1","sha":sha}
    });
    let printed = available.to_string();
    let check = |expected: &str| {
        let mut check = Command::new("sh");
        check
            .env_clear()
            .env("offer", &printed)
            .env("expected", expected)
            .args([
                "-c",
                r#"test "$*" = "$expected" && echo "$offer""#,
                "omabot",
            ]);
        check
    };
    // El perfil explícito ve el aviso, pero no deja destino autorizado.
    let explicit = check("--profile demo actualizar --comprobar --json");
    assert_eq!(
        dispatch(explicit, "omabot-demo", &offer, Request::Check, |_| {}).await,
        Some(available.clone())
    );
    assert!(offer.lock().await.is_none());
    let default = check("actualizar --comprobar --json");
    assert_eq!(
        dispatch(default, "omabot", &offer, Request::Check, |_| {}).await,
        Some(available)
    );
    assert!(offer.lock().await.is_some());
    for (request, args, status, code) in [
        (
            json!({"action":"install","origin":{"channel":"development","url":"https://example.invalid/r","branch":"next"},"sha":sha}),
            format!(
                "--si --canal development --url https://example.invalid/r --rama next --sha {sha}"
            ),
            "cancelled",
            1,
        ),
        (
            json!({"action":"cancel","id":id}),
            format!("--cancelar {id}"),
            "cancel_requested",
            0,
        ),
        (
            json!({"action":"result","id":id}),
            format!("--resultado {id}"),
            "cancelled",
            1,
        ),
    ] {
        let mut command = Command::new("sh");
        command.env_clear().args([
            "-c",
            r#"test "$*" = "$expected" || exit 2
               if test "$2" = "--si"; then echo "$waiting"; fi
               echo "$result"
               exit "$code""#,
            "omabot",
        ]);
        let waiting = json!({"schema":1,"type":"progress","stage":"waiting","operation_id":id});
        let result = json!({"schema":1,"type":"result","status":status,"operation_id":id,"can_install":false});
        command
            .env("expected", format!("actualizar {args} --json"))
            .env("waiting", waiting.to_string())
            .env("result", result.to_string())
            .env("code", code.to_string());
        let mut events = Vec::new();
        let request = serde_json::from_value(request).unwrap();
        let output = dispatch(command, "omabot", &offer, request, |e| events.push(e)).await;
        assert_eq!(output, Some(result));
        if args.starts_with("--si") {
            assert_eq!(events, [waiting]);
            assert!(offer.lock().await.is_none());
        } else {
            assert!(events.is_empty());
        }
    }
}
