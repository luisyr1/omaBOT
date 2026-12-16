//! Reconciliación de credenciales de una CLI de prueba por el socket real, sin cuentas.
#![cfg(unix)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use omabot_proto::{Bot, BotSpec, Event, Reply, Request, SecretString};
use omabotd::Config;
use support::{Client, MCP_BIN, TIMEOUT, TempDir};
use tokio::process::Command;

const VALUE: &str = concat!("valor-ficticio-", "solo-para-pruebas");
const AUTH: &str = ".credentials.json";

const SCRIPT: &str = r#"#!/bin/sh
set -eu
root=${0%/*}
case "${1:-}" in
    --version) echo 'Claude Code de prueba'; exit 0 ;;
esac
IFS= read -r ignored
printf 'turno\n' >> "$root/arranques"
case "$(cat "$root/modo")" in
    renueva)
        echo '{"type":"system","subtype":"init","session_id":"sesion-que-no-llego-a-crearse"}'
        test -L "$CLAUDE_CONFIG_DIR/.credentials.json"
        cp "$root/renovada" "$CLAUDE_CONFIG_DIR/temporal"
        mv "$CLAUDE_CONFIG_DIR/temporal" "$CLAUDE_CONFIG_DIR/.credentials.json"
        printf 'normal\n' > "$root/modo"
        ;;
    sin-sesion)
        echo '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["OAuth session expired and could not be refreshed"]}'
        exit 1
        ;;
    con-efecto)
        echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"ejemplo"}}]}}'
        ;;
    normal)
        case " $* " in *" --resume "*) exit 7 ;; esac
        test -L "$CLAUDE_CONFIG_DIR/.credentials.json"
        test -z "${CLAUDE_CODE_OAUTH_TOKEN:-}"
        echo '{"type":"result","subtype":"success","is_error":false,"result":"sesión compartida"}'
        exit 0
        ;;
    token)
        test ! -e "$CLAUDE_CONFIG_DIR/.credentials.json"
        esperado=$(cat "$root/token-ficticio")
        test "${CLAUDE_CODE_OAUTH_TOKEN:-}" = "$esperado"
        case "$*" in *"$esperado"*) exit 7 ;; esac
        echo '{"type":"result","subtype":"success","is_error":false,"result":"sesión por entorno"}'
        exit 0
        ;;
esac
echo 'OAuth session expired and could not be refreshed' >&2
exit 1
"#;

fn credentials(expiry: i64) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"claudeAiOauth": {
        "accessToken": format!("acceso-de-prueba-{expiry}"),
        "refreshToken": format!("renovacion-de-prueba-{expiry}"),
        "expiresAt": expiry,
    }}))
    .unwrap()
}

fn starts(root: &Path) -> usize {
    fs::read_to_string(root.join("arranques"))
        .unwrap()
        .lines()
        .count()
}

async fn send(client: &mut Client, bot: &Bot) -> uuid::Uuid {
    let Reply::MessageAccepted { reply_id, .. } = client
        .request(Request::SendMessage {
            client_id: None,
            channel: bot.channel_id.unwrap().to_string(),
            text: "mensaje de prueba".into(),
            in_reply_to: None,
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("mensaje no aceptado");
    };
    reply_id
}

#[tokio::test]
async fn restores_rotated_session_retries_once_and_can_use_a_keyring_token() {
    let tmp = TempDir::new("auth");
    let root = &tmp.0;
    let personal = root.join("claude-personal");
    let codex = root.join("codex-personal");
    let fake_home = root.join("home");
    for path in [&personal, &codex, &fake_home] {
        fs::create_dir(path).unwrap();
    }
    let script = root.join("claude");
    fs::write(&script, SCRIPT).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let older = credentials(2_000_000_000_000);
    let renewed = credentials(2_000_000_001_000);
    fs::write(personal.join(AUTH), &older).unwrap();
    fs::write(root.join("renovada"), &renewed).unwrap();
    fs::write(root.join("token-ficticio"), VALUE).unwrap();
    fs::write(root.join("modo"), "renueva").unwrap();

    let mut config = Config::from_env().unwrap();
    config.socket_path = root.join("run/omabotd.sock");
    config.data_dir = root.join("datos");
    let mut daemon = Command::new(MCP_BIN)
        .current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &fake_home)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("CLAUDE_CONFIG_DIR", &personal)
        .env("CODEX_HOME", codex)
        .env("OMABOT_CLAUDE_BIN", &script)
        .env("OMABOT_SOCKET", &config.socket_path)
        .env("OMABOT_DATA_DIR", &config.data_dir)
        .env("OMABOT_ENGINE", "fake")
        .env("OMABOT_SECRETS", "memory")
        .env("OMABOT_WELCOME", "off")
        .env("OMABOT_GATEWAYS", "off")
        .env("OMABOT_KEEP_AWAKE", "off")
        .env("OMABOT_LOG_SINK", "stderr")
        .stdout(Stdio::null())
        .stderr(Stdio::from(
            fs::File::create(root.join("daemon.log")).unwrap(),
        ))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(TIMEOUT, async {
        while tokio::net::UnixStream::connect(&config.socket_path)
            .await
            .is_err()
        {
            assert!(daemon.try_wait().unwrap().is_none(), "el daemon no arrancó");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("el socket no apareció");
    let mut client = Client::connect(&config).await;
    assert!(matches!(
        client.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. },
    ));
    let Reply::Bot { bot } = client
        .request(Request::CreateBot(BotSpec {
            engine: Some("claude".into()),
            ..BotSpec::new("Motor de prueba")
        }))
        .await
    else {
        panic!("no se pudo crear el bot");
    };
    let local = config
        .data_dir
        .join("engine-homes")
        .join(bot.id.to_string())
        .join("claude")
        .join(AUTH);

    let reply_id = send(&mut client, &bot).await;
    assert_eq!(client.wait_done(reply_id).await, "sesión compartida");
    assert_eq!(starts(root), 2);
    assert!(fs::read(personal.join(AUTH)).unwrap() == renewed);
    assert!(local.is_symlink());
    assert!(!client.events.iter().any(|e| matches!(
        e, Event::ToolActivity { message_id, tool, .. }
            if *message_id == reply_id && tool == "engine_signed_out"
    )));

    // Aunque conserva el mismo motor en caché, repara el enlace antes de arrancar.
    fs::remove_file(&local).unwrap();
    fs::write(&local, &older).unwrap();
    let reply_id = send(&mut client, &bot).await;
    assert_eq!(client.wait_done(reply_id).await, "sesión compartida");
    assert_eq!(starts(root), 3);
    assert!(local.is_symlink());

    fs::write(root.join("modo"), "sin-sesion").unwrap();
    let reply_id = send(&mut client, &bot).await;
    client
        .wait_event(|e| {
            matches!(e, Event::ToolActivity { message_id, tool, .. }
            if *message_id == reply_id && tool == "engine_signed_out")
        })
        .await;
    assert_eq!(starts(root), 5);

    // Una herramienta puede haber tenido efectos. El mismo aviso sin repetir turno.
    fs::write(root.join("modo"), "con-efecto").unwrap();
    let reply_id = send(&mut client, &bot).await;
    client
        .wait_event(|e| {
            matches!(e, Event::ToolActivity { message_id, tool, .. }
            if *message_id == reply_id && tool == "engine_signed_out")
        })
        .await;
    assert_eq!(starts(root), 6);

    assert!(matches!(
        client
            .request(Request::SetClaudeSetupToken {
                token: Some(SecretString::new(VALUE)),
            })
            .await,
        Reply::Done,
    ));
    fs::write(root.join("modo"), "token").unwrap();
    let reply_id = send(&mut client, &bot).await;
    assert_eq!(client.wait_done(reply_id).await, "sesión por entorno");
    assert_eq!(starts(root), 7);
    assert!(!local.is_symlink());
    assert!(fs::read(personal.join(AUTH)).unwrap() == renewed);
    assert!(!format!("{:?}", client.events).contains(VALUE));

    assert!(matches!(
        client
            .request(Request::SetClaudeSetupToken { token: None })
            .await,
        Reply::Done,
    ));
    fs::write(root.join("modo"), "normal").unwrap();
    let reply_id = send(&mut client, &bot).await;
    assert_eq!(client.wait_done(reply_id).await, "sesión compartida");
    assert_eq!(starts(root), 8);
    assert!(local.is_symlink());

    daemon.kill().await.unwrap();
    let logs = fs::read_to_string(root.join("daemon.log")).unwrap();
    assert!(!logs.contains(VALUE));
}
