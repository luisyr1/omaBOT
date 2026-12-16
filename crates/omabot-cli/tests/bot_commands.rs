use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use omabot_proto::{ClientMessage, Reply, Request, ServerMessage, to_line};
use serde_json::json;

const FRONT: &str = "00000000-0000-7000-8000-000000000001";
const BOT: &str = "00000000-0000-7000-8000-000000000002";
const DM: &str = "00000000-0000-7000-8000-000000000003";
const TEAM: &str = "00000000-0000-7000-8000-000000000004";

fn channel() -> serde_json::Value {
    json!({"id": DM, "name": "dm-prueba", "bot_id": BOT, "created_at_ms": 0})
}

fn run(
    dir: &Path,
    args: &[&str],
    input: &str,
    handle: impl FnMut(Request) -> Reply + Send + 'static,
) -> Output {
    let default_socket = dir.join("daemon.sock");
    let socket = if let ["--profile", name, ..] = args {
        let run = dir.join(format!("omabot-{name}"));
        std::fs::create_dir(&run).unwrap();
        run.join("omabotd.sock")
    } else {
        default_socket.clone()
    };
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let mut handle = handle;
        let (mut stream, _) = listener.accept().unwrap();
        // El socket sigue abierto sin enviar eventos. Si la CLI espera después de dirigir,
        // acaba con error al vencer el plazo, en vez de colgar la suite.
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        for line in BufReader::new(stream.try_clone().unwrap()).lines() {
            let Ok(line) = line else { break };
            let ClientMessage { id, req } = serde_json::from_str(&line).unwrap();
            let reply = match req {
                Request::Hello {
                    protocol_version, ..
                } => Reply::Hello {
                    protocol_version,
                    daemon_version: "0".into(),
                    min_supported: None,
                    capabilities: vec![],
                },
                Request::ListBots => serde_json::from_value(json!({
                    "type": "bots", "bots": [
                        {"id": FRONT, "name": "Principal", "is_front": true, "engine": "fake",
                         "mascot_seed": 1, "created_at_ms": 0},
                        {"id": BOT, "name": "Forja", "engine": "fake",
                         "mascot_seed": 2, "created_at_ms": 0}
                    ]
                }))
                .unwrap(),
                Request::ListChannels => Reply::Channels {
                    channels: vec![serde_json::from_value(channel()).unwrap()],
                },
                other => handle(other),
            };
            stream
                .write_all(to_line(&ServerMessage::Reply { id, reply }).as_bytes())
                .unwrap();
        }
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_omabot"))
        .args(args)
        .env("OMABOT_SOCKET", &default_socket)
        .env("XDG_RUNTIME_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !input.is_empty() {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    server.join().unwrap();
    std::fs::remove_file(socket).unwrap();
    output
}

#[test]
fn cli_profile_selects_its_socket_even_with_an_override() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["--profile", "prueba", "bots"], "", |req| {
        panic!("{req:?}")
    });
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Principal"));
}

#[test]
fn delete_bot_requires_confirmation_and_can_replace_the_front() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["bot", "borrar", "Forja"], "no\n", |req| {
        panic!("{req:?}")
    });
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("No se ha retirado"));
    let out = run(
        dir.path(),
        &["bot", "borrar", "Forja"],
        "sí\n",
        |req| match req {
            Request::DeleteBot {
                id,
                new_front: None,
            } if id.to_string() == BOT => Reply::Done,
            other => panic!("{other:?}"),
        },
    );
    assert!(out.status.success());
    let out = run(
        dir.path(),
        &["bot", "borrar", "Principal", "--si"],
        "",
        |req| panic!("{req:?}"),
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--nuevo-principal"));
    let out = run(
        dir.path(),
        &[
            "bot",
            "borrar",
            "Principal",
            "--nuevo-principal",
            "forja",
            "--si",
        ],
        "",
        |req| match req {
            Request::DeleteBot {
                id,
                new_front: Some(new),
            } if id.to_string() == FRONT && new.to_string() == BOT => Reply::Done,
            other => panic!("{other:?}"),
        },
    );
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Nuevo bot principal: Forja"));
}

#[test]
fn say_by_bot_name_steers_and_exits_without_waiting_for_an_event() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        &["say", "-c", "Forja", "--modo", "dirigir", "Retoma"],
        "",
        |req| match req {
            Request::Subscribe { .. } => Reply::Subscribed {
                last_seq: None,
                resync_required: false,
            },
            Request::SendMessage {
                channel,
                mode: omabot_proto::SendMode::Steer,
                text,
                ..
            } if channel == DM && text == "Retoma" => Reply::MessageAccepted {
                message_id: TEAM.parse().unwrap(),
                channel_id: DM.parse().unwrap(),
                bot_id: BOT.parse().unwrap(),
                reply_id: FRONT.parse().unwrap(),
                responders: Vec::new(),
                delivery: omabot_proto::Delivery::Steered,
                note: None,
            },
            other => panic!("{other:?}"),
        },
    );
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("turno en curso"));
}

#[test]
fn queue_by_bot_name_filters_the_direct_channel_not_all_the_bots_messages() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        &["cola", "-c", "Forja", "--json"],
        "",
        |req| match req {
            Request::GetChannel { channel: reference } if reference == DM => Reply::ChannelInfo {
                channel: serde_json::from_value(channel()).unwrap(),
                instructions: omabot_proto::IdentityFile {
                    name: "CHANNEL.md".into(),
                    content: String::new(),
                    exists: false,
                    max_bytes: 4096,
                    path: "/pruebas/CHANNEL.md".into(),
                },
            },
            Request::ListQueue { bot_id: None } => {
                let item = |ch, text| {
                    serde_json::from_value(json!({
                        "id": FRONT, "bot_id": BOT, "channel_id": ch, "origin": "human",
                        "text": text, "created_at_ms": 0
                    }))
                    .unwrap()
                };
                Reply::Queue {
                    items: vec![item(DM, "directo"), item(TEAM, "equipo")],
                }
            }
            other => panic!("{other:?}"),
        },
    );
    assert!(out.status.success(), "{out:?}");
    let output = String::from_utf8_lossy(&out.stdout);
    assert!(
        output.contains("directo") && !output.contains("equipo"),
        "{output}"
    );
}

#[test]
fn pages_lists_all_batches_and_reads_markdown() {
    let dir = tempfile::tempdir().unwrap();
    let first = omabot_proto::ChannelPageSummary {
        id: TEAM.parse().unwrap(),
        title: "Parte de hoy".into(),
        version: 2,
    };
    let second = omabot_proto::ChannelPageSummary {
        id: DM.parse().unwrap(),
        title: "Notas anteriores".into(),
        version: 1,
    };
    let summary = first.clone();
    let out = run(
        dir.path(),
        &["paginas", "listar", "#taller"],
        "",
        move |req| {
            let Request::ListChannelPages { channel, before } = req else {
                panic!("{req:?}");
            };
            assert_eq!(channel, "#taller");
            match before {
                None => Reply::ChannelPages {
                    pages: vec![first.clone()],
                    next_before: Some(first.id),
                },
                Some(id) if id == first.id => Reply::ChannelPages {
                    pages: vec![second.clone()],
                    next_before: None,
                },
                other => panic!("{other:?}"),
            }
        },
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{TEAM}  v2  Parte de hoy\n{DM}  v1  Notas anteriores\n")
    );
    let out = run(
        dir.path(),
        &["paginas", "leer", "#taller", TEAM],
        "",
        move |req| {
            let Request::GetChannelPage { channel, page_id } = req else {
                panic!("{req:?}");
            };
            assert_eq!(channel, "#taller");
            assert_eq!(page_id, summary.id);
            Reply::ChannelPage {
                page: omabot_proto::ChannelPage {
                    summary: summary.clone(),
                    markdown: "# Parte de hoy\n\n**Listo**".into(),
                },
            }
        },
    );
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"# Parte de hoy\n\n**Listo**");
}
