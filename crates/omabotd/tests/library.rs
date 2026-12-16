//! Biblioteca por el socket y copias reales de adjuntos con motor falso.
#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::os::unix::{fs::symlink, net::UnixListener};
use std::path::Path;

use base64::Engine as _;
use omabot_proto::{
    Bot, BotId, BotLibrary, BotSpec, CAP_ATTACH_FILE, ErrorCode, Event, LibraryFileRef,
    MAX_DOWNLOAD_CHUNK, MessageId, Reply, Request,
};
use support::{Client, FakeForges, TempDir, TestDaemon};

async fn bot_with_workdir(c: &mut Client, name: &str, workdir: &Path) -> Bot {
    let Reply::Bot { bot } = c
        .request(Request::CreateBot(BotSpec {
            capabilities: vec![CAP_ATTACH_FILE.into()],
            workdir: Some(workdir.display().to_string()),
            ..BotSpec::new(name)
        }))
        .await
    else {
        panic!("no se pudo crear el bot")
    };
    bot
}

async fn list(c: &mut Client, bot_id: BotId) -> BotLibrary {
    let reply = c.request(Request::ListBotLibrary { bot_id }).await;
    let Reply::BotLibrary { library } = reply else {
        panic!("{reply:?}")
    };
    library
}

async fn read(c: &mut Client, bot_id: BotId, file: LibraryFileRef, offset: u64) -> Reply {
    c.request(Request::ReadBotLibraryFile {
        bot_id,
        file,
        offset,
    })
    .await
}

fn workdir(path: impl Into<String>) -> LibraryFileRef {
    LibraryFileRef::Workdir { path: path.into() }
}

fn message_path(message_id: MessageId, path: impl Into<String>) -> LibraryFileRef {
    LibraryFileRef::MessagePath {
        message_id,
        path: path.into(),
    }
}

fn rejected(reply: Reply) {
    assert!(
        matches!(
            reply,
            Reply::Error {
                code: ErrorCode::Forbidden | ErrorCode::BadRequest,
                ..
            }
        ),
        "{reply:?}"
    );
}

fn bytes(data: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap()
}

async fn say(c: &mut Client, bot: &Bot, text: &str) -> Event {
    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: bot.channel_id.unwrap().to_string(),
            text: text.into(),
            attachments: Vec::new(),
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("no se pudo enviar el mensaje")
    };
    c.wait_event(|e| matches!(e, Event::MessageDone { message_id, .. } if *message_id == reply_id))
        .await
}

#[tokio::test]
async fn catalogs_workspace_and_reads_bounded_chunks() {
    let dir = TempDir::new("biblioteca-lista");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    let work = dir.0.join("trabajo");
    fs::create_dir_all(work.join("salida")).unwrap();
    let bot = bot_with_workdir(&mut c, "Escriba", &work).await;
    let workspace = daemon.cfg.data_dir.join("bots").join(bot.id.to_string());
    let filename = "salida/informe.md";
    fs::write(workspace.join("notas.txt"), "notas").unwrap();
    fs::write(work.join(filename), vec![b'x'; MAX_DOWNLOAD_CHUNK + 10]).unwrap();
    fs::write(work.join(".oculto"), "no se lista").unwrap();
    let library = list(&mut c, bot.id).await;
    assert!(!library.limited);
    assert_eq!(
        library
            .files
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["notas.txt", "informe.md"]
    );
    let local = LibraryFileRef::Workspace {
        path: "notas.txt".into(),
    };
    let Reply::BotLibraryFileData {
        data, eof: true, ..
    } = read(&mut c, bot.id, local, 0).await
    else {
        panic!("no se pudo leer el workspace")
    };
    assert_eq!(bytes(&data), b"notas");

    let Reply::BotLibraryFileData {
        data,
        eof: false,
        revision,
        ..
    } = read(&mut c, bot.id, workdir(filename), 0).await
    else {
        panic!("falta el primer trozo")
    };
    assert_eq!(bytes(&data).len(), MAX_DOWNLOAD_CHUNK);
    let Reply::BotLibraryFileData {
        data,
        eof: true,
        revision: last,
        ..
    } = read(&mut c, bot.id, workdir(filename), MAX_DOWNLOAD_CHUNK as u64).await
    else {
        panic!("falta el último trozo")
    };
    assert_eq!(last, revision);
    assert_eq!(bytes(&data), vec![b'x'; 10]);
    fs::write(work.join(filename), b"editado").unwrap();
    let Reply::BotLibraryFileData {
        revision: edited, ..
    } = read(&mut c, bot.id, workdir(filename), 0).await
    else {
        panic!("falta el fichero editado")
    };
    assert_ne!(edited, revision);
    daemon.stop().await;
}

#[tokio::test]
async fn denies_traversal_symlinks_hardlinks_and_special_files() {
    let dir = TempDir::new("biblioteca-rutas");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    let work = dir.0.join("trabajo");
    fs::create_dir_all(work.join("dentro")).unwrap();
    let bot = bot_with_workdir(&mut c, "Escriba", &work).await;
    let other_workspace = daemon.cfg.data_dir.join("bots").join(bot.id.to_string());
    fs::write(other_workspace.join("privado.txt"), "no se comparte").unwrap();
    let overlapping = bot_with_workdir(&mut c, "Otro", &other_workspace).await;
    assert!(list(&mut c, overlapping.id).await.files.is_empty());
    rejected(read(&mut c, overlapping.id, workdir("privado.txt"), 0).await);
    // El resto de la prueba comprueba el listado sin los datos de este ejemplo.
    fs::remove_file(other_workspace.join("privado.txt")).unwrap();
    let outside = dir.0.join("fuera.txt");
    fs::write(&outside, "no se lee").unwrap();
    symlink(&outside, work.join("salto.txt")).unwrap();
    symlink(&dir.0, work.join("salto")).unwrap();
    fs::hard_link(&outside, work.join("enlace-fisico.txt")).unwrap();
    let _socket = UnixListener::bind(work.join("canal.sock")).unwrap();
    fs::write(work.join("dentro/valido.txt"), "dentro").unwrap();
    symlink("dentro/valido.txt", work.join("interno.txt")).unwrap();
    for path in [
        "../fuera.txt",
        "dentro/../dentro/valido.txt",
        "dentro/./valido.txt",
        "dentro//valido.txt",
        "salto.txt",
        "salto/fuera.txt",
        "enlace-fisico.txt",
        "canal.sock",
        "interno.txt",
        "dentro\\valido.txt",
        "dentro",
        outside.to_str().unwrap(),
    ] {
        rejected(read(&mut c, bot.id, workdir(path), 0).await);
    }
    rejected(
        read(
            &mut c,
            bot.id,
            LibraryFileRef::Workspace {
                path: "SOUL.md".into(),
            },
            0,
        )
        .await,
    );
    let library = list(&mut c, bot.id).await;
    assert_eq!(
        library
            .files
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        ["valido.txt"]
    );

    // No se vuelve a abrir la ruta de un listado como si fuese confiable.
    fs::rename(&work, dir.0.join("original")).unwrap();
    symlink(&dir.0, &work).unwrap();
    rejected(read(&mut c, bot.id, workdir("fuera.txt"), 0).await);
    assert!(list(&mut c, bot.id).await.files.is_empty());
    daemon.stop().await;
}

#[tokio::test]
async fn indexes_bot_messages_and_checks_attachment_ownership() {
    let dir = TempDir::new("biblioteca-adjuntos");
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let work = dir.0.join("trabajo");
    fs::create_dir(&work).unwrap();
    let bot = bot_with_workdir(&mut c, "Escriba", &work.join("")).await;
    let other = c.create_bot("Otro", &[]).await;
    fs::write(work.join("informe.md"), b"# Informe").unwrap();
    fs::write(work.join("borrador.txt"), b"Borrador").unwrap();
    let Event::MessageDone {
        message_id: link_message,
        ..
    } = say(
        &mut c,
        &bot,
        "Ver https://ejemplo.invalid/artefacto y ./borrador.txt",
    )
    .await
    else {
        panic!("sin respuesta")
    };
    let Event::MessageDone {
        message_id,
        attachments,
        ..
    } = say(&mut c, &bot, "/tool attach_file {\"path\":\"informe.md\"}").await
    else {
        panic!("sin respuesta")
    };
    let id = attachments[0].id;
    let attached = LibraryFileRef::Attachment { id };
    fs::remove_file(work.join("informe.md")).unwrap();

    let library = list(&mut c, bot.id).await;
    assert!(
        library
            .files
            .iter()
            .any(|f| f.file == attached && f.message_id == Some(message_id))
    );
    assert_eq!(library.links.len(), 1);
    assert_eq!(library.links[0].url, "https://ejemplo.invalid/artefacto");
    assert_eq!(library.links[0].message_id, link_message);
    let other_library = list(&mut c, other.id).await;
    assert!(other_library.links.is_empty());
    assert!(other_library.files.is_empty());

    for (reference, expected) in [
        (attached.clone(), &b"# Informe"[..]),
        (message_path(message_id, "informe.md"), &b"# Informe"[..]),
        (
            message_path(link_message, "./borrador.txt"),
            &b"Borrador"[..],
        ),
        (
            message_path(
                link_message,
                work.join("borrador.txt").display().to_string(),
            ),
            &b"Borrador"[..],
        ),
    ] {
        let reply = read(&mut c, bot.id, reference, 0).await;
        let Reply::BotLibraryFileData {
            data, eof: true, ..
        } = reply
        else {
            panic!("{reply:?}")
        };
        assert_eq!(bytes(&data), expected);
    }
    rejected(read(&mut c, other.id, attached.clone(), 0).await);
    rejected(read(&mut c, other.id, message_path(message_id, "informe.md"), 0).await);
    rejected(
        read(
            &mut c,
            bot.id,
            message_path(
                link_message,
                work.join("../fuera.txt").display().to_string(),
            ),
            0,
        )
        .await,
    );

    let stored = daemon
        .cfg
        .data_dir
        .join("attachments")
        .join(id.to_string())
        .join("informe.md");
    fs::remove_file(&stored).unwrap();
    symlink(work.join("borrador.txt"), stored).unwrap();
    rejected(read(&mut c, bot.id, attached, 0).await);
    daemon.stop().await;
}
