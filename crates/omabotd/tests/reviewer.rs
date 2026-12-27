//! Bot revisor de extremo a extremo (#51): el bucle del programador pasa el PR a listo, el
//! Coordinador recibe el aviso con los revisores posibles, le encarga la revisión a Revi
//! (`bot_send` con `task_id`), Revi lee el diff con `pr_diff` y publica con `pr_review` y su
//! propia cuenta de forja (nunca aprueba), la tarea pasa a `changes_requested` y la revisión
//! le llega una sola vez al programador. Motor falso por MCP, forja falsa y repositorio git
//! temporal con remoto bare.

mod support;

use std::path::Path;
use std::time::Duration;

use omabot_forge::{CiStatus, ResourceState, ReviewAction};
use omabot_proto::{
    Author, Bot, CAP_DEV, CAP_REVIEW, Event, Reply, Request, Task, TaskId, TaskState,
};
use omabotd::NoticeTurns;
use serde_json::json;
use support::{
    Client, FakeForges, REVIEWER_TOKEN, TempDir, TestDaemon, git, init_repo, issue,
    make_coordinator, save_plugin, save_plugin_with, uuid_after,
};

/// Repositorio con `scripts/check.sh` en `main` que pide `saludo.txt`, ya empujado.
fn repo_with_checks(dir: &Path) -> std::path::PathBuf {
    let repo = init_repo(dir);
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::write(
        repo.join("scripts/check.sh"),
        "test -f saludo.txt || { echo 'error: falta saludo.txt' >&2; exit 1; }\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "controles"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    repo
}

async fn get_task(c: &mut Client, id: TaskId) -> Task {
    match c.request(Request::GetTask { id }).await {
        Reply::Task { task } => task,
        other => panic!("get_task: {other:?}"),
    }
}

/// Aviso de sistema en el canal de `bot` que contiene `text`.
async fn wait_notice(c: &mut Client, bot: &Bot, text: &str) -> String {
    let channel = bot.channel_id.expect("canal del bot");
    let Event::MessageCreated { message } = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.channel_id == channel
                    && message.author == Author::System
                    && message.text.contains(text))
        })
        .await
    else {
        unreachable!()
    };
    message.text
}

/// Avisos de sistema en el canal de `bot` que contienen `text`.
async fn notices(c: &mut Client, bot: &Bot, text: &str) -> Vec<String> {
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel: bot.channel_id.expect("canal").to_string(),
            limit: None,
        })
        .await
    else {
        panic!("list_messages")
    };
    messages
        .into_iter()
        .filter(|m| m.author == Author::System && m.text.contains(text))
        .map(|m| m.text)
        .collect()
}

async fn wait_state(c: &mut Client, id: TaskId, state: TaskState) {
    c.wait_event(
        |e| matches!(e, Event::TaskUpdated { task } if task.id == id && task.state == state),
    )
    .await;
}

#[tokio::test]
async fn reviewer_reads_and_publishes_an_external_pr_by_number_without_a_task() {
    let dir = TempDir::new("revisor-externo");
    let forges = FakeForges::default();
    let sha = "0123456789abcdef0123456789abcdef01234567";
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(27, "saludo");
        s.set_head(27, sha, CiStatus::Failure);
        s.diffs.insert(27, "diff --git a/saludo.txt b/saludo.txt\n--- a/saludo.txt\n+++ b/saludo.txt\n@@ -0,0 +1 @@\n+Hola\n".into());
        s.checks.insert(
            sha.into(),
            vec![omabot_forge::Check {
                name: "Prueba de saludo".into(),
                state: omabot_forge::CheckState::Failure,
                url: None,
                job_id: Some(5),
            }],
        );
        s.logs.insert(5, "Falta el nombre en el saludo".into());
    }
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    c.request(Request::Subscribe { after_seq: None }).await;
    let plugin = save_plugin_with(&mut c, "Forja", None, REVIEWER_TOKEN).await;
    make_coordinator(&mut c, &[]).await;
    c.create_bot("Revi", &[CAP_REVIEW, &plugin]).await;
    let text = c
        .delegate("Revi", r#"/tool pr_diff {"number":27}"#.into())
        .await;
    assert!(
        text.contains("+    1 | Hola") && text.contains(sha),
        "{text}"
    );
    let args = json!({"number": 27, "expected_head_sha": sha});
    let text = c.delegate("Revi", format!("/tool pr_ci_log {args}")).await;
    assert!(text.contains("Falta el nombre en el saludo"), "{text}");
    let args = json!({"number": 27, "expected_head_sha": sha,
        "event": "request_changes", "body": "Falta el nombre."});
    let text = c.delegate("Revi", format!("/tool pr_review {args}")).await;
    assert!(
        text.contains("Revisión publicada en el PR #27 de equipo/proyecto"),
        "{text}"
    );
    {
        let s = forges.0.lock().unwrap();
        assert_eq!(s.log_reads, [5]);
        assert_eq!(s.submitted.len(), 1);
        let (number, login, review) = &s.submitted[0];
        assert_eq!((*number, login.as_str()), (27, "revi-bot"));
        assert_eq!(review.action, ReviewAction::RequestChanges);
        assert_eq!(review.commit_id.as_deref(), Some(sha));
        assert_eq!(s.merges, 0);
    }
    daemon.stop().await;
}

#[tokio::test]
async fn the_coordinator_assigns_a_reviewer_who_publishes_and_the_dev_gets_it_once() {
    let dir = TempDir::new("revisor");
    let repo = repo_with_checks(&dir.0);
    let forges = FakeForges::default();
    forges
        .0
        .lock()
        .unwrap()
        .issues
        .insert(2, issue(2, &["bot-ready"], "Saluda.", ResourceState::Open));
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.dev_check_attempts = 2;
        cfg.pr_sync_interval = Some(Duration::from_millis(100));
        cfg.notice_turns = NoticeTurns::Coordinator;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    // Dos cuentas de forja: la de los programadores y la del revisor.
    let dev_forge = save_plugin(&mut c, "Forja", None).await;
    let review_forge = save_plugin_with(&mut c, "Forja revisor", None, REVIEWER_TOKEN).await;
    let coordi = make_coordinator(&mut c, &[&dev_forge]).await;
    let pixel = c.create_bot("Pixel", &[CAP_DEV, &dev_forge]).await;
    c.create_bot("Revi", &[CAP_REVIEW, &review_forge]).await;

    // La forja observa el SHA publicado. El daemon decide el borrador según
    // si ya terminó el control del turno anterior.
    forges.0.lock().unwrap().remote = Some(dir.0.join("remoto.git"));
    let text = c
        .say(r#"/tool issue_assign {"issue":2,"bot":"Pixel"}"#)
        .await;
    let task_id = uuid_after(&text, "tarea ");
    let args = json!({"task_id": task_id, "repo_path": repo});
    assert!(
        c.say(&format!("/tool task_start {args}"))
            .await
            .contains("Creado el worktree")
    );
    c.delegate("Pixel", "/write saludo.txt hola".into()).await;
    let args = json!({"message": "Añade un saludo"});
    c.delegate("Pixel", format!("/tool task_commit_push {args}"))
        .await;
    let args = json!({"title": "Saludo", "body": "Añade saludo.txt."});
    let text = c.delegate("Pixel", format!("/tool pr_create {args}")).await;
    assert!(text.contains("PR #101 abierto"), "{text}");

    // Controles en verde: el PR pasa a listo y el Coordinador sabe a quién encargar la revisión.
    let ready = wait_notice(&mut c, &coordi, "listo para revisión").await;
    assert!(ready.contains("pueden revisar: Revi."), "{ready}");
    assert!(ready.contains(&task_id.to_string()), "{ready}");
    assert!(!forges.0.lock().unwrap().pulls[&101].draft);
    let worktree = get_task(&mut c, task_id).await.worktree_path.unwrap();
    let head = git(Path::new(&worktree), &["rev-parse", "HEAD"]);
    forges
        .0
        .lock()
        .unwrap()
        .set_head(101, &head, CiStatus::Success);

    // Revi ve solo sus herramientas y lee el diff con la línea del lado nuevo.
    let args = json!({"task_id": task_id});
    let text = c.delegate("Revi", format!("/tool pr_diff {args}")).await;
    assert!(
        text.contains("Herramientas: [ask_coordinator, pr_ci_log, pr_diff, pr_review, routine_done, routine_report_failure, task_note, task_report]"),
        "{text}"
    );
    assert!(!text.contains("issue_read"), "{text}");
    assert!(!text.contains(omabot_proto::CAP_PAGE_PUBLISH), "{text}");
    assert!(text.contains("PR #101 de equipo/proyecto"), "{text}");
    assert!(text.contains("CI en verde"), "{text}");
    assert!(
        text.lines()
            .any(|line| line.contains("PR #101 de equipo/proyecto")
                && line.contains(&format!("cabecera {head}"))),
        "{text}"
    );
    assert!(text.contains("### saludo.txt (added, +1 −0)"), "{text}");
    assert!(text.contains("+    1 | hola"), "{text}");
    assert!(text.contains("<<<DATOS"), "{text}");

    for action in ["browser_read", "browser_handoff"] {
        let text = c.delegate("Revi", format!("/tool {action} {{}}")).await;
        assert!(
            text.contains(&format!("no tiene la capacidad para usar {action}")),
            "{text}"
        );
    }

    // Aprobar no se puede; el programador no publica revisiones.
    let approve = json!({"task_id": task_id, "event": "approve", "body": "Todo bien"});
    let text = c
        .delegate("Revi", format!("/tool pr_review {approve}"))
        .await;
    assert!(
        text.contains("ERROR") && text.contains("nunca aprueba"),
        "{text}"
    );
    let text = c
        .delegate("Pixel", format!("/tool pr_review {approve}"))
        .await;
    assert!(
        text.contains("no tiene la capacidad para usar pr_review"),
        "{text}"
    );

    // El Coordinador le encarga la revisión: intento de revisión y tarea en revisión.
    let review = json!({
        "task_id": task_id,
        "expected_head_sha": head,
        "event": "request_changes",
        "body": "[bloqueante] El saludo no dice a quién saluda.",
        "comments": [
            {"path": "saludo.txt", "line": 1, "body": "[bloqueante] «hola» ¿a quién?"},
            {"path": "otro.rs", "line": 9, "body": "[menor] Esto no está en el diff."}
        ]
    });
    let args = json!({"bot": "Revi", "task_id": task_id,
                      "prompt": format!("/tool pr_review {review}")});
    let text = c.say(&format!("/tool bot_send {args}")).await;
    assert!(text.contains("Abierto el intento"), "{text}");
    let turn = uuid_after(&text, "Turno: ");
    wait_state(&mut c, task_id, TaskState::InReview).await;
    let text = c
        .say(&format!(
            r#"/tool bot_await_turn {{"turn_id":"{turn}","timeout_s":8}}"#
        ))
        .await;
    assert!(
        text.contains("Revisión publicada en el PR #101 de equipo/proyecto"),
        "{text}"
    );
    assert!(
        text.contains("pide cambios; 1 comentario(s) en línea"),
        "{text}"
    );
    assert!(text.contains("no caen en líneas del diff"), "{text}");

    {
        let s = forges.0.lock().unwrap();
        assert_eq!(s.submitted.len(), 1, "una sola revisión");
        let (pr, login, published) = &s.submitted[0];
        assert_eq!(
            (*pr, login.as_str()),
            (101, "revi-bot"),
            "con la cuenta del revisor"
        );
        assert_eq!(published.action, ReviewAction::RequestChanges);
        assert_eq!(published.commit_id.as_deref(), Some(head.as_str()));
        assert_eq!(published.comments.len(), 1);
        assert_eq!(
            (
                published.comments[0].path.as_str(),
                published.comments[0].line
            ),
            ("saludo.txt", 1)
        );
        assert!(
            published.body.contains("Fuera del diff"),
            "{}",
            published.body
        );
        assert!(published.body.contains("`otro.rs:9`"), "{}", published.body);
        assert_eq!(s.merges, 0, "nadie fusiona");
    }

    // Cambios pedidos: la tarea lo refleja y Pixel recibe la revisión, una vez.
    wait_state(&mut c, task_id, TaskState::ChangesRequested).await;
    let got = wait_notice(&mut c, &pixel, "Hay revisiones nuevas").await;
    assert!(got.contains("revi-bot (pide cambios)"), "{got}");
    assert!(got.contains("## saludo.txt:1 (revi-bot)"), "{got}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        notices(&mut c, &pixel, "Hay revisiones nuevas").await.len(),
        1,
        "una sola vez aunque se sondee"
    );

    // La revisión queda en la línea de tiempo de la tarea.
    let Reply::Timeline { entries, .. } = c
        .request(Request::TaskTimeline {
            task_id,
            limit: None,
            before: None,
        })
        .await
    else {
        panic!("task_timeline")
    };
    assert!(
        entries
            .iter()
            .any(|e| format!("{:?}", e.item).contains("pr_review")
                && format!("{:?}", e.item).contains("Revisión publicada")),
        "{entries:?}"
    );

    // Revi no informa (el motor falso no llama a task_report): tras el recordatorio, el
    // intento de revisión queda sin informe, pero no es un fallo de la tarea.
    let text = wait_notice(&mut c, &coordi, "Era una revisión").await;
    assert!(text.contains("no cuenta como fallo"), "{text}");
    let task = get_task(&mut c, task_id).await;
    assert_eq!(task.state, TaskState::ChangesRequested);
    {
        let s = forges.0.lock().unwrap();
        assert!(
            s.reviews[&101]
                .iter()
                .all(|r| r.action != ReviewAction::Approve)
        );
        assert_eq!(s.merges, 0);
    }
    daemon.stop().await;
}
