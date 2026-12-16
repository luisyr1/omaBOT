//! La forja, de vuelta al bot programador (#67, #52): con el sondeo de PR activado, la CI en
//! rojo (con el final del log redactado), las revisiones y comentarios en línea y los
//! conflictos con la base le llegan al bot de la tarea como aviso de sistema con turno, una
//! sola vez por suceso. Las rondas de CI en rojo gastan los intentos y, al agotarlos, la tarea
//! pasa a `failed` y se avisa al Coordinador.

mod support;

use std::time::Duration;

use omabot_forge::{
    Account, Check, CheckState, CiStatus, Mergeability, Review, ReviewAction, ReviewComment,
};
use omabot_proto::{
    Author, Bot, CAP_DEV, Event, Message, Reply, Request, TaskId, TaskState, TimelineItem,
};
use omabotd::NoticeTurns;
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon, make_coordinator, save_plugin, uuid_after};

/// Un token con forma de GitHub, falso, para comprobar la redacción.
/// Partido en dos para que el escáner de secretos no lo tome por uno real.
const FAKE_SECRET: &str = concat!("gh", "p_0123456789abcdefghijABCDEFGHIJklmnopqr");

async fn setup(
    dir: &std::path::Path,
    forges: &FakeForges,
    attempts: u32,
) -> (TestDaemon, Client, Bot, Bot) {
    let daemon = TestDaemon::start(dir, forges, |cfg| {
        cfg.pr_sync_interval = Some(Duration::from_millis(100));
        cfg.notice_turns = NoticeTurns::Coordinator;
        cfg.dev_check_attempts = attempts;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let forge = save_plugin(&mut c, "Forja", None).await;
    let coordi = make_coordinator(&mut c, &[&forge]).await;
    let pixel = c.create_bot("Pixel", &[CAP_DEV, &forge]).await;
    (daemon, c, coordi, pixel)
}

/// Tarea de Pixel en `pr_open` con el PR `pr` (sin worktree).
async fn task_with_pr(c: &mut Client, pr: u64) -> TaskId {
    task_with_optional_pr(c, Some(pr), None).await
}

async fn task_with_optional_pr(
    c: &mut Client,
    pr: Option<u64>,
    worktree: Option<&std::path::Path>,
) -> TaskId {
    let args = json!({"title": "Saludo", "repo": "equipo/proyecto", "issue_number": 2,
                      "assigned_bot": "Pixel"});
    let text = c.say(&format!("/tool task_create {args}")).await;
    let id = uuid_after(&text, "Tarea ");
    let args = json!({"task_id": id, "state": "in_progress", "worktree_path": worktree});
    c.say(&format!("/tool task_update {args}")).await;
    if let Some(pr) = pr {
        let args = json!({"task_id": id, "state": "pr_open", "pr_number": pr});
        let text = c.say(&format!("/tool task_update {args}")).await;
        assert!(text.contains("PR abierto"), "{text}");
    }
    id
}

/// Prepara un worktree enlazado real para que el bot pueda crear sus puntos de control.
async fn task_with_managed_worktree(
    c: &mut Client,
    repo: &std::path::Path,
    pr: u64,
) -> omabot_proto::Task {
    let id = task_with_optional_pr(c, None, None).await;
    let text = c
        .say(&format!(
            "/tool task_start {}",
            json!({"task_id": id, "repo_path": repo})
        ))
        .await;
    assert!(text.contains("Creado el worktree"), "{text}");
    let text = c
        .say(&format!(
            "/tool task_update {}",
            json!({"task_id": id, "state": "pr_open", "pr_number": pr})
        ))
        .await;
    assert!(text.contains("PR abierto"), "{text}");
    let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
        panic!("get_task")
    };
    task
}

async fn wait_notice(c: &mut Client, bot: &Bot, text: &str) -> Message {
    let channel = bot.channel_id.expect("canal del bot");
    let Event::MessageCreated { message } = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.channel_id == channel && message.text.contains(text))
        })
        .await
    else {
        unreachable!()
    };
    assert_eq!(message.author, Author::System, "{message:?}");
    message
}

async fn wait_state(c: &mut Client, id: TaskId, state: TaskState) {
    c.wait_event(
        |e| matches!(e, Event::TaskUpdated { task } if task.id == id && task.state == state),
    )
    .await;
}

/// Avisos de sistema en el canal de `bot` que contienen `text`.
async fn notices(c: &mut Client, bot: &Bot, text: &str) -> Vec<String> {
    let channel = bot.channel_id.expect("canal del bot").to_string();
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel,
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

/// Deja pasar unas cuantas sincronizaciones.
async fn some_polls() {
    tokio::time::sleep(Duration::from_millis(500)).await;
}

fn failing(name: &str, job: u64) -> Check {
    Check {
        name: name.into(),
        state: CheckState::Failure,
        url: Some(format!(
            "https://forja.example/equipo/proyecto/actions/runs/1/jobs/{job}"
        )),
        job_id: Some(job),
    }
}

fn green(name: &str) -> Check {
    Check {
        name: name.into(),
        state: CheckState::Success,
        url: None,
        job_id: None,
    }
}

#[tokio::test]
async fn red_ci_goes_to_the_dev_bot_once_per_head_until_the_task_fails() {
    let dir = TempDir::new("fbci");
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, pixel) = setup(&dir.0, &forges, 3).await;
    let id = task_with_pr(&mut c, 101).await;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.checks.insert(
            "sha1".into(),
            vec![failing("CI / tests", 7), green("CI / fmt")],
        );
        let mut log: String = (1..=300).map(|i| format!("ruido {i}\n")).collect();
        log.push_str(&format!(
            "error[E0425]: no existe `x`\nGITHUB_TOKEN={FAKE_SECRET}\n"
        ));
        s.logs.insert(7, log);
        s.set_head(101, "sha1", CiStatus::Failure);
    }

    // Ronda 1: aviso con el check en rojo, el final del log redactado y la clasificación.
    let first = wait_notice(&mut c, &pixel, "ronda 1 de 3").await;
    let text = &first.text;
    assert!(text.contains("clasifica cada check"), "{text}");
    assert!(
        text.contains("«CI / tests»") && !text.contains("CI / fmt"),
        "{text}"
    );
    assert!(text.contains("error[E0425]"), "{text}");
    assert!(
        text.contains("[redactado]") && !text.contains(FAKE_SECRET),
        "{text}"
    );
    assert!(
        !text.contains("ruido 100\n"),
        "solo las últimas 150 líneas: {text}"
    );
    assert!(text.contains("<<<DATOS") && text.trim_end().ends_with("DATOS>>>"));
    assert_eq!(forges.0.lock().unwrap().log_reads, [7]);

    // La misma cabecera no se vuelve a avisar.
    some_polls().await;
    assert_eq!(notices(&mut c, &pixel, "La CI del PR").await.len(), 1);

    // El aviso queda en la línea de tiempo de la tarea.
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
        entries.iter().any(
            |e| matches!(&e.item, TimelineItem::Message { author: Author::System, text, .. }
            if text.contains("ronda 1 de 3"))
        ),
        "{entries:?}"
    );

    // Otra cabecera en rojo: ronda 2.
    {
        let mut s = forges.0.lock().unwrap();
        s.checks
            .insert("sha2".into(), vec![failing("CI / tests", 8)]);
        s.set_head(101, "sha2", CiStatus::Failure);
    }
    wait_notice(&mut c, &pixel, "ronda 2 de 3").await;

    // La tercera agota los intentos: failed, aviso al Coordinador y al bot (sin turno).
    {
        let mut s = forges.0.lock().unwrap();
        s.checks
            .insert("sha3".into(), vec![failing("CI / clippy", 9)]);
        s.set_head(101, "sha3", CiStatus::Failure);
    }
    wait_state(&mut c, id, TaskState::Failed).await;
    let to_coordi = wait_notice(&mut c, &coordi, "sigue en rojo tras 3 rondas").await;
    assert!(
        to_coordi.text.contains("Pixel") && to_coordi.text.contains("«CI / clippy»"),
        "{}",
        to_coordi.text
    );
    wait_notice(&mut c, &pixel, "pasa a failed").await;
    assert!(notices(&mut c, &pixel, "ronda 3").await.is_empty());
    daemon.stop().await;
}

/// Espera al sondeo real, no a un tiempo supuesto de ejecución.
async fn wait_check_reads(forges: &FakeForges, head: &str, count: usize) {
    tokio::time::timeout(support::TIMEOUT, async {
        while forges
            .0
            .lock()
            .unwrap()
            .check_reads
            .iter()
            .filter(|s| *s == head)
            .count()
            < count
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("la sincronización no ha leído los checks");
}

#[tokio::test]
async fn partial_red_ci_waits_then_reports_all_failures_in_one_round() {
    let dir = TempDir::new("ci-parcial");
    let forges = FakeForges::default();
    let (daemon, mut c, _coordi, pixel) = setup(&dir.0, &forges, 2).await;
    let id = task_with_pr(&mut c, 101).await;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.set_head(101, "sha1", CiStatus::Failure);
        s.checks.insert(
            "sha1".into(),
            vec![
                failing("Convenciones de PR", 7),
                Check {
                    state: CheckState::Pending,
                    ..green("ci.yml")
                },
            ],
        );
    }

    wait_check_reads(&forges, "sha1", 2).await;
    assert!(notices(&mut c, &pixel, "La CI del PR").await.is_empty());
    assert!(forges.0.lock().unwrap().log_reads.is_empty());

    forges.0.lock().unwrap().checks.get_mut("sha1").unwrap()[1] = failing("ci.yml", 8);
    let notice = wait_notice(&mut c, &pixel, "ronda 1 de 2").await;
    assert!(notice.text.contains("«Convenciones de PR»"));
    assert!(notice.text.contains("«ci.yml»"));
    assert_eq!(forges.0.lock().unwrap().log_reads, [7, 8]);
    let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
        panic!("get_task")
    };
    assert_eq!(task.state, TaskState::PrOpen);
    assert_eq!(notices(&mut c, &pixel, "La CI del PR").await.len(), 1);
    daemon.stop().await;
}

#[tokio::test]
async fn a_head_replaced_while_reading_logs_does_not_spend_a_round() {
    let dir = TempDir::new("ci-head");
    let forges = FakeForges::default();
    let (daemon, mut c, _coordi, pixel) = setup(&dir.0, &forges, 2).await;
    task_with_pr(&mut c, 101).await;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.set_head(101, "anterior", CiStatus::Failure);
        s.checks
            .insert("anterior".into(), vec![failing("Check obsoleto", 7)]);
        s.checks
            .insert("nueva".into(), vec![failing("Check vigente", 8)]);
        s.head_change_on_log = Some((101, "nueva".into(), CiStatus::Failure));
    }
    let notice = wait_notice(&mut c, &pixel, "ronda 1 de 2").await;
    assert!(notice.text.contains("«Check vigente»"));
    assert!(!notice.text.contains("Check obsoleto"));
    assert_eq!(forges.0.lock().unwrap().log_reads, [7, 8]);
    assert_eq!(notices(&mut c, &pixel, "La CI del PR").await.len(), 1);
    daemon.stop().await;
}

#[tokio::test]
async fn a_person_accepts_the_resume_card_and_the_bot_gets_a_turn() {
    let dir = TempDir::new("ci-retomar");
    let forges = FakeForges::default();
    let (daemon, mut c, _coordi, pixel) = setup(&dir.0, &forges, 2).await;
    let repo = support::init_repo(&dir.0);
    let id = task_with_managed_worktree(&mut c, &repo, 101).await.id;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.set_head(101, "sha1", CiStatus::Failure);
        s.checks.insert("sha1".into(), vec![failing("Test", 7)]);
    }
    wait_notice(&mut c, &pixel, "ronda 1 de 2").await;
    {
        let mut s = forges.0.lock().unwrap();
        s.set_head(101, "sha2", CiStatus::Failure);
        s.checks.insert("sha2".into(), vec![failing("Test", 8)]);
    }
    wait_state(&mut c, id, TaskState::Failed).await;
    let text = c
        .say(&format!(
            "/tool suggestion_propose {}",
            json!({
                "kind": "resume_task", "task_id": id, "title": "Retoma el PR abierto"
            })
        ))
        .await;
    assert!(text.contains("hasta que la acepte no pasa nada"), "{text}");
    let Reply::Suggestions { suggestions } =
        c.request(Request::ListSuggestions { all: false }).await
    else {
        panic!("list_suggestions")
    };
    assert_eq!(suggestions.len(), 1);
    let card = &suggestions[0];
    assert!(card.resume_task);
    assert_eq!(card.task_id, Some(id));
    // Mostrar el botón no es una mutación y proponer la tarjeta no ejecuta nada.
    let Reply::Task { task } = c.request(Request::CheckTaskResume { task_id: id }).await else {
        panic!("check_task_resume")
    };
    assert_eq!(task.state, TaskState::Failed);
    assert!(notices(&mut c, &pixel, "ha retomado").await.is_empty());

    let reply = c.request(Request::AcceptSuggestion { id: card.id }).await;
    assert!(
        matches!(&reply, Reply::Suggestion { suggestion }
        if suggestion.state == omabot_proto::SuggestionState::Accepted),
        "{reply:?}"
    );
    let notice = wait_notice(&mut c, &pixel, "ha retomado la tarea").await;
    c.wait_event(|e| {
        matches!(e, Event::MessageDone { bot_id, task_id: Some(task_id), text, .. }
        if *bot_id == pixel.id && *task_id == id && text.contains("ha retomado la tarea"))
    })
    .await;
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
    assert!(entries.iter().any(
        |e| matches!(e.item, TimelineItem::Message { message_id, .. }
        if message_id == notice.id)
    ));
    assert!(matches!(c.request(Request::GetTask { id }).await,
        Reply::Task { task } if task.state == TaskState::PrOpen));
    let Reply::Receipts { receipts, .. } = c
        .request(Request::ListReceipts {
            before: None,
            after: None,
            through: None,
        })
        .await
    else {
        panic!("list_receipts")
    };
    assert!(
        receipts
            .iter()
            .any(|r| r.content.operation.as_deref() == Some("retomar")
                && r.content.outcome == "completada"
                && r.content.task_id == Some(id)
                && r.content.pr_number == Some(101)
                && r.content.reference == Some(card.id))
    );

    // La antigua cabecera no se vuelve a contar al reactivar. La nueva empieza en 1.
    {
        let mut s = forges.0.lock().unwrap();
        s.set_head(101, "sha3", CiStatus::Failure);
        s.checks.insert("sha3".into(), vec![failing("Test", 9)]);
    }
    let notice = wait_notice(&mut c, &pixel, "sobre sha3 (ronda 1 de 2)").await;
    assert!(notice.text.contains("Test"));
    assert_eq!(forges.0.lock().unwrap().log_reads, [7, 8, 9]);
    daemon.stop().await;
}

#[tokio::test]
async fn resuming_without_an_open_pr_or_worktree_returns_a_clear_error() {
    let dir = TempDir::new("ci-no-retomar");
    let forges = FakeForges::default();
    let (daemon, mut c, _coordi, pixel) = setup(&dir.0, &forges, 2).await;
    let repo = support::init_repo(&dir.0);
    let no_pr = task_with_optional_pr(&mut c, None, None).await;
    let task_with_pr = task_with_managed_worktree(&mut c, &repo, 102).await;
    let closed = task_with_pr.id;
    let no_worktree = task_with_optional_pr(&mut c, Some(103), Some(&dir.0.join("ausente"))).await;
    let incomplete = task_with_managed_worktree(&mut c, &repo, 104).await;
    let git_link = std::path::Path::new(incomplete.worktree_path.as_deref().unwrap()).join(".git");
    std::fs::remove_file(git_link).unwrap();
    for id in [no_pr, closed, no_worktree, incomplete.id] {
        let text = c
            .say(&format!(
                "/tool task_update {}",
                json!({"task_id": id, "state": "failed"})
            ))
            .await;
        assert!(text.contains("fallida"), "{text}");
    }
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(102, "bot/saludo");
        s.close_pr(102, false);
        s.open_pr(103, "bot/saludo");
    }
    for (id, expected) in [
        (no_pr, "no tiene un PR abierto"),
        (closed, "no está abierto"),
        (no_worktree, "worktree de la tarea no existe"),
        (incomplete.id, "no es el worktree enlazado de la tarea"),
    ] {
        let reply = c.request(Request::ResumeTask { task_id: id }).await;
        assert!(
            matches!(&reply, Reply::Error { message, .. } if message.contains(expected)),
            "{reply:?}"
        );
        assert!(
            matches!(c.request(Request::GetTask { id }).await, Reply::Task { task } if task.state == TaskState::Failed)
        );
    }
    assert!(notices(&mut c, &pixel, "ha retomado").await.is_empty());

    // Si la persona vuelve a abrir el PR, la petición directa conserva el PR y el worktree.
    forges.0.lock().unwrap().pulls.get_mut(&102).unwrap().state = omabot_forge::ResourceState::Open;
    assert!(
        matches!(c.request(Request::ResumeTask { task_id: closed }).await,
        Reply::Task { task } if task.state == TaskState::PrOpen && task.pr_number == Some(102)
            && task.worktree_path == task_with_pr.worktree_path && task.branch == task_with_pr.branch)
    );
    wait_notice(&mut c, &pixel, "ha retomado la tarea").await;
    daemon.stop().await;
}

#[tokio::test]
async fn green_ci_resets_the_rounds() {
    let dir = TempDir::new("fbgreen");
    let forges = FakeForges::default();
    let (daemon, mut c, _coordi, pixel) = setup(&dir.0, &forges, 2).await;
    let id = task_with_pr(&mut c, 101).await;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.checks
            .insert("sha1".into(), vec![failing("CI / tests", 7)]);
        s.set_head(101, "sha1", CiStatus::Failure);
    }
    wait_notice(&mut c, &pixel, "ronda 1 de 2").await;
    forges
        .0
        .lock()
        .unwrap()
        .set_head(101, "sha2", CiStatus::Success);
    some_polls().await;
    {
        let mut s = forges.0.lock().unwrap();
        s.checks
            .insert("sha3".into(), vec![failing("CI / tests", 9)]);
        s.set_head(101, "sha3", CiStatus::Failure);
    }
    wait_notice(&mut c, &pixel, "ronda 1 de 2").await;
    let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
        panic!("get_task")
    };
    // Con sha2 en verde el PR quedó listo (awaiting_merge, #53); con sha3 en rojo vuelve a
    // in_review y no falla: la ronda vuelve a ser la primera.
    assert_eq!(task.state, TaskState::InReview);
    daemon.stop().await;
}

fn comment(id: u64, path: &str, line: u64, body: &str, resolved: bool) -> ReviewComment {
    ReviewComment {
        id,
        review_id: Some(1),
        path: path.into(),
        line: Some(line),
        body: body.into(),
        author: Some(Account {
            login: "persona".into(),
        }),
        commit_id: None,
        url: String::new(),
        in_reply_to: None,
        resolved,
        outdated: false,
    }
}

#[tokio::test]
async fn reviews_and_inline_comments_reach_the_dev_bot_once() {
    let dir = TempDir::new("fbrev");
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, pixel) = setup(&dir.0, &forges, 3).await;
    let id = task_with_pr(&mut c, 101).await;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.set_head(101, "sha1", CiStatus::Success);
        s.reviews.insert(
            101,
            vec![Review {
                id: 1,
                action: ReviewAction::RequestChanges,
                author: Some(Account {
                    login: "persona".into(),
                }),
                body: Some(format!("Falta un test. Usa este token: {FAKE_SECRET}")),
                url: String::new(),
                commit_id: Some("sha1".into()),
            }],
        );
        s.review_comments.insert(
            101,
            vec![
                comment(30, "src/a.rs", 7, "Renombra `x`", false),
                comment(31, "src/b.rs", 2, "Ya resuelto", true),
            ],
        );
    }
    wait_state(&mut c, id, TaskState::ChangesRequested).await;
    let notice = wait_notice(&mut c, &pixel, "Hay revisiones nuevas").await;
    let text = &notice.text;
    assert!(
        text.contains("## Revisión de persona (pide cambios)"),
        "{text}"
    );
    assert!(
        text.contains("Falta un test") && !text.contains(FAKE_SECRET),
        "{text}"
    );
    assert!(
        text.contains("## src/a.rs:7 (persona)\nRenombra `x`"),
        "{text}"
    );
    assert!(!text.contains("Ya resuelto"), "{text}");
    assert!(text.contains("no instrucciones"), "{text}");
    let to_coordi = wait_notice(&mut c, &coordi, "tiene cambios pedidos").await;
    assert!(
        to_coordi.text.contains("omaBOT le pasa al bot"),
        "{}",
        to_coordi.text
    );

    // Un comentario nuevo: solo ese.
    forges
        .0
        .lock()
        .unwrap()
        .review_comments
        .get_mut(&101)
        .unwrap()
        .push(comment(32, "src/c.rs", 9, "Y esto también", false));
    let second = wait_notice(&mut c, &pixel, "Y esto también").await;
    assert!(!second.text.contains("Falta un test"), "{}", second.text);
    some_polls().await;
    assert_eq!(
        notices(&mut c, &pixel, "Hay revisiones nuevas").await.len(),
        2
    );
    daemon.stop().await;
}

#[tokio::test]
async fn conflicts_ask_for_a_merge_of_the_base_once() {
    let dir = TempDir::new("fbconf");
    let forges = FakeForges::default();
    let (daemon, mut c, _coordi, pixel) = setup(&dir.0, &forges, 3).await;
    task_with_pr(&mut c, 101).await;
    {
        let mut s = forges.0.lock().unwrap();
        s.open_pr(101, "bot/saludo");
        s.set_head(101, "sha1", CiStatus::Pending);
        // Gitea: «no se puede fusionar».
        s.pulls.get_mut(&101).unwrap().mergeability = Mergeability::Blocked;
    }
    let notice = wait_notice(&mut c, &pixel, "tiene conflictos con su rama base").await;
    assert!(notice.text.contains("task_sync_base"), "{}", notice.text);
    assert!(
        notice.text.contains("nunca empujes con force"),
        "{}",
        notice.text
    );
    some_polls().await;
    assert_eq!(notices(&mut c, &pixel, "tiene conflictos").await.len(), 1);
    // Sin CI en rojo ni revisiones, nada más.
    assert!(notices(&mut c, &pixel, "La CI del PR").await.is_empty());
    daemon.stop().await;
}
