//! Notas por línea sobre el diff de una tarea, por el socket (#311): el Coordinador le da a
//! Pixel una tarea con worktree; la persona lee el diff (lo confirmado y lo que no, con un
//! binario), apunta notas, las manda en un solo aviso que despierta a Pixel y quedan como
//! enviadas; si la línea cambia después, la nota sale desfasada.

mod support;

use std::path::PathBuf;

use omabot_proto::{
    Author, CAP_DEV, DiffSide, ErrorCode, Event, Reply, Request, TaskId, TimelineItem,
};
use serde_json::json;
use support::{
    Client, FakeForges, TempDir, TestDaemon, git, init_repo, make_coordinator, uuid_after,
};

async fn add(
    c: &mut Client,
    task_id: TaskId,
    path: &str,
    line: u32,
    side: DiffSide,
    body: &str,
) -> Reply {
    c.request(Request::AddDiffNote {
        task_id,
        path: path.into(),
        line,
        side,
        body: body.into(),
    })
    .await
}

#[tokio::test]
async fn notes_on_the_task_diff_reach_the_dev_bot_in_one_notice() {
    let dir = TempDir::new("notas");
    let repo = init_repo(&dir.0);
    std::fs::write(repo.join("lib.rs"), "fn uno() {}\nfn dos() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "lib"]);
    // El diff se calcula contra origin/main: la base remota debe tener ya este commit.
    git(&repo, &["push", "-q", "origin", "main"]);
    let daemon = TestDaemon::start(&dir.0, &FakeForges::default(), |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    make_coordinator(&mut c, &[]).await;
    let pixel = c.create_bot("Pixel", &[CAP_DEV]).await;

    let args = json!({"title": "Saludo", "assigned_bot": "Pixel"});
    let text = c.say(&format!("/tool task_create {args}")).await;
    let id = uuid_after(&text, "Tarea ");
    // Sin worktree no hay diff.
    let Reply::Error { code, .. } = c.request(Request::TaskDiff { task_id: id }).await else {
        panic!("task_diff sin worktree")
    };
    assert_eq!(code, ErrorCode::BadRequest);
    let args = json!({"task_id": id, "repo_path": repo});
    let text = c.say(&format!("/tool task_start {args}")).await;
    assert!(text.contains("Creado el worktree"), "{text}");
    let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
        panic!("get_task")
    };
    let wt = PathBuf::from(task.worktree_path.unwrap());

    // Un commit del bot y cambios sin confirmar, uno de ellos binario.
    std::fs::write(wt.join("lib.rs"), "fn uno() {}\nfn dos() { hola() }\n").unwrap();
    git(&wt, &["commit", "-qam", "dos"]);
    std::fs::write(wt.join("README.md"), "# Proyecto\n\nCon notas.\n").unwrap();
    std::fs::write(wt.join("logo.bin"), [0u8, 159, 146, 150]).unwrap();

    let Reply::TaskDiff { diff } = c.request(Request::TaskDiff { task_id: id }).await else {
        panic!("task_diff")
    };
    let paths: Vec<&str> = diff.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "lib.rs", "logo.bin"]);
    assert_eq!(diff.base_ref, "origin/main");
    assert_eq!(diff.uncommitted, 2);
    assert!(diff.files[2].binary && diff.files[2].hunks.is_empty());

    let Reply::DiffNote { note: a } =
        add(&mut c, id, "lib.rs", 2, DiffSide::New, "Nombre mejor").await
    else {
        panic!("add_diff_note")
    };
    assert_eq!(a.line_text, "fn dos() { hola() }");
    assert_eq!(a.commit_sha, diff.head_sha);
    c.wait_event(|e| matches!(e, Event::DiffNotesChanged { task_id } if *task_id == id))
        .await;
    let Reply::DiffNote { .. } = add(&mut c, id, "lib.rs", 2, DiffSide::Old, "¿Por qué?").await
    else {
        panic!("add_diff_note")
    };
    let Reply::DiffNote { .. } = add(&mut c, id, "README.md", 3, DiffSide::New, "Ojo").await else {
        panic!("add_diff_note")
    };
    // Un binario no admite notas por línea.
    let Reply::Error { code, message, .. } =
        add(&mut c, id, "logo.bin", 1, DiffSide::New, "x").await
    else {
        panic!("nota en un binario")
    };
    assert_eq!(code, ErrorCode::BadRequest, "{message}");

    // El README cambia: su nota queda desfasada.
    std::fs::write(wt.join("README.md"), "# Proyecto\n\nCon otras notas.\n").unwrap();
    let Reply::DiffNotes { notes } = c.request(Request::ListDiffNotes { task_id: id }).await else {
        panic!("list_diff_notes")
    };
    let stale: Vec<bool> = notes.iter().map(|n| n.outdated).collect();
    assert_eq!(stale, [false, false, true]);

    let Reply::DiffNotesSent { sent } = c
        .request(Request::SendDiffNotes {
            task_id: id,
            extra: Some("Lo demás, bien.".into()),
        })
        .await
    else {
        panic!("send_diff_notes")
    };
    assert_eq!(sent.bot_id, pixel.id);
    assert_eq!(sent.notes.len(), 3);
    let turn = sent.turn_id.expect("turno lanzado");
    // Un solo aviso de sistema en el canal de Pixel, con las tres notas como datos.
    let channel = pixel.channel_id.unwrap();
    let Event::MessageCreated { message } = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
            if message.channel_id == channel && message.author == Author::System)
        })
        .await
    else {
        unreachable!()
    };
    let text = &message.text;
    assert_eq!(text.matches("<<<DATOS").count(), 1, "{text}");
    assert!(text.contains("## Nota 1: lib.rs:2 (lado nuevo)"), "{text}");
    assert!(text.contains("## Nota 2: lib.rs:2 (lado viejo)"), "{text}");
    assert!(
        text.contains("## Nota 3: README.md:3 (lado nuevo)"),
        "{text}"
    );
    assert!(text.contains("DESFASADA"), "{text}");
    assert!(
        text.contains("## Comentario general\nLo demás, bien."),
        "{text}"
    );
    // Pixel hace su turno.
    c.wait_done(turn).await;

    let Reply::DiffNotes { notes } = c.request(Request::ListDiffNotes { task_id: id }).await else {
        panic!("list_diff_notes")
    };
    assert!(notes.iter().all(|n| n.sent_at_ms.is_some()), "{notes:?}");
    let Reply::Error { message, .. } = c
        .request(Request::SendDiffNotes {
            task_id: id,
            extra: None,
        })
        .await
    else {
        panic!("nada que mandar")
    };
    assert!(message.contains("no hay notas pendientes"), "{message}");

    // El envío queda en la línea de tiempo de la tarea.
    let Reply::Timeline { entries, .. } = c
        .request(Request::TaskTimeline {
            task_id: id,
            limit: None,
            before: None,
        })
        .await
    else {
        panic!("task_timeline")
    };
    assert!(
        entries.iter().any(|e| matches!(&e.item,
            TimelineItem::Tool { tool, args, .. } if tool == "diff_notes_send" && args == "3 notas")),
        "{entries:?}"
    );

    // Borrar una nota.
    let Reply::DiffNoteDeleted { .. } = c.request(Request::DeleteDiffNote { id: a.id }).await
    else {
        panic!("delete_diff_note")
    };
    let Reply::DiffNotes { notes } = c.request(Request::ListDiffNotes { task_id: id }).await else {
        panic!("list_diff_notes")
    };
    assert_eq!(notes.len(), 2);

    daemon.stop().await;
}
