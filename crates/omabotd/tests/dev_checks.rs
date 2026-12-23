//! Pruebas de extremo a extremo de los controles del bucle del programador (#50): el motor
//! falso escribe un fichero en el worktree (`/write`), el daemon pasa `scripts/check.sh` al
//! final de cada turno y, según el resultado, pasa el PR de borrador a listo o pide reintentos
//! hasta dar la tarea por fallida y avisar al Coordinador. Forja falsa y repositorio git
//! temporal con remoto bare.

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use omabot_forge::{CiStatus, ResourceState};
use omabot_proto::{
    Author, Bot, CAP_DEV, Event, Reply, Request, ServerMessage, Task, TaskState, ToolToken,
};
use serde_json::json;
use support::{
    Client, FakeForges, TempDir, TestDaemon, git, init_repo, issue, make_coordinator, save_plugin,
    uuid_after,
};

/// Repositorio con `scripts/check.sh` (`script`) en `main`, ya empujado.
fn repo_with_checks(dir: &Path, script: &str) -> std::path::PathBuf {
    let repo = init_repo(dir);
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::write(repo.join("scripts/check.sh"), script).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "controles"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    repo
}

fn forges_with_issue() -> FakeForges {
    let forges = FakeForges::default();
    let i = issue(2, &["bot-ready", "prio:p1"], "Saluda.", ResourceState::Open);
    forges.0.lock().unwrap().issues.insert(2, i);
    forges
}

/// Coordinador con forja, bot Pixel (`dev`), issue #2 asignada y empezada en `repo`.
async fn start_task(c: &mut Client, repo: &Path) -> (uuid::Uuid, Bot, Bot) {
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let forge_cap = save_plugin(c, "Forja", None).await;
    let coordinator = make_coordinator(c, &[&forge_cap]).await;
    let pixel = c.create_bot("Pixel", &[CAP_DEV, &forge_cap]).await;
    let text = c
        .say(r#"/tool issue_assign {"issue":2,"bot":"Pixel"}"#)
        .await;
    let task_id = uuid_after(&text, "tarea ");
    let args = json!({"task_id": task_id, "repo_path": repo});
    let text = c.say(&format!("/tool task_start {args}")).await;
    assert!(text.contains("Creado el worktree"), "{text}");
    (task_id, pixel, coordinator)
}

async fn get_task(c: &mut Client, id: uuid::Uuid) -> Task {
    match c.request(Request::GetTask { id }).await {
        Reply::Task { task } => task,
        other => panic!("get_task: {other:?}"),
    }
}

/// #1268: parar una tarea libera al programador, pero conserva la issue y su trabajo.
#[tokio::test]
async fn stopping_a_task_frees_the_bot_for_another_issue() {
    use omabot_proto::{DispatchState, ErrorCode};

    let dir = TempDir::new("parar-asignar");
    let repo = init_repo(&dir.0);
    let forges = forges_with_issue();
    for n in [3, 4] {
        let next = issue(n, &["bot-ready"], "", ResourceState::Open);
        forges.0.lock().unwrap().issues.insert(n, next);
    }
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, pixel, _) = start_task(&mut c, &repo).await;
    let original = get_task(&mut c, task_id).await;
    assert_eq!(original.state, TaskState::InProgress);
    // El borrador puede quedar abierto varios días esperando a la persona.
    let sha = git(&repo, &["rev-parse", "HEAD"]);
    {
        let mut forge = forges.0.lock().unwrap();
        forge.open_pr(101, original.branch.as_deref().unwrap());
        forge.set_head(101, &sha, CiStatus::NoChecks);
        forge.pulls.get_mut(&101).unwrap().draft = true;
    }
    let linked = json!({"task_id": task_id, "pr_number": 101, "head_sha": sha});
    c.say(&format!("/tool task_update {linked}")).await;
    let active = get_task(&mut c, task_id).await;
    assert_eq!(active.pr_number, Some(101));
    assert_eq!(active.state, TaskState::InProgress);
    let assign = r#"/tool issue_assign {"issue":3,"bot":"Pixel"}"#;
    let text = c.say(assign).await;
    assert!(text.contains("ya tiene una tarea"), "{text}");

    let args = json!({"bot": "Pixel", "task_id": task_id, "prompt": "/espera-sordo 60"});
    let text = c.say(&format!("/tool bot_send {args}")).await;
    assert!(text.contains("Abierto el intento 1"), "{text}");
    // Espera al motor, no a la apertura del turno. Antes de producir la primera
    // respuesta todavía se están verificando la tarea y su directorio.
    let turn = uuid_after(&text, "Turno: ");
    c.wait_event(|e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == turn))
        .await;
    let Reply::Stopped { stop } = c
        .request(Request::Stop {
            bot_id: Some(pixel.id),
            all: false,
        })
        .await
    else {
        panic!("no se pudo parar a Pixel");
    };
    assert_eq!(stop.tasks, [task_id]);
    let event = c
        .wait_event(|e| {
            matches!(e, Event::DispatchUpdated { dispatch }
            if dispatch.task_id == task_id && dispatch.state != DispatchState::Running)
        })
        .await;
    let Event::DispatchUpdated { dispatch } = event else {
        unreachable!()
    };
    assert_eq!(
        dispatch.state,
        DispatchState::Cancelled,
        "{:?}",
        dispatch.summary
    );

    // Incluso si la forja pierde la etiqueta, el tablero impide duplicar la issue.
    {
        let mut forge = forges.0.lock().unwrap();
        let first = forge.issues.get_mut(&2).unwrap();
        assert!(first.has_label("en-curso"));
        first.labels.retain(|label| label != "en-curso");
    }
    let text = c.say("/tool issue_next {}").await;
    assert!(text.contains("libres: Pixel · ocupados 0/"), "{text}");
    assert!(text.contains("#2 (ya tiene una tarea abierta"), "{text}");
    let text = c.say(assign).await;
    assert!(text.contains("Issue #3 asignada a Pixel"), "{text}");
    let second = uuid_after(&text, "tarea ");

    // Mientras dure el nuevo encargo, ni una tercera issue ni retomar la primera.
    let text = c
        .say(r#"/tool issue_assign {"issue":4,"bot":"Pixel"}"#)
        .await;
    assert!(text.contains("ya tiene una tarea"), "{text}");
    let reply = c.request(Request::ResumeTask { task_id }).await;
    assert!(
        matches!(
            reply,
            Reply::Error {
                code: ErrorCode::Conflict,
                ..
            }
        ),
        "{reply:?}"
    );
    let text = c.say(&format!("/tool bot_send {args}")).await;
    assert!(
        text.contains("ERROR") && text.contains("otra tarea en curso"),
        "{text}"
    );
    let stopped = get_task(&mut c, task_id).await;
    assert_eq!(stopped.state, TaskState::Stopped);
    assert_eq!(stopped.assigned_bot_id, Some(pixel.id));
    assert_eq!(stopped.worktree_path, original.worktree_path);
    assert_eq!(stopped.branch, original.branch);
    assert_eq!(stopped.pr_number, Some(101));
    assert_eq!(stopped.head_sha.as_deref(), Some(sha.as_str()));
    assert!(forges.0.lock().unwrap().pulls[&101].draft);

    let cancel = json!({"task_id": second, "state": "cancelled"});
    let text = c.say(&format!("/tool task_update {cancel}")).await;
    assert!(text.contains("cancelled"), "{text}");
    let reply = c.request(Request::ResumeTask { task_id }).await;
    assert!(matches!(reply, Reply::Task { task } if task.state == TaskState::InProgress));
    daemon.stop().await;
}

/// Espera (consultando) a que se cumpla `cond`.
async fn eventually<F: Fn() -> bool>(what: &str, cond: F) {
    let start = Instant::now();
    while !cond() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "no ha pasado: {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn manual_draft_stays_draft_when_checks_pass() {
    let dir = TempDir::new("checks-ok");
    let repo = repo_with_checks(
        &dir.0,
        "test -f saludo.txt || { echo 'error: falta saludo.txt' >&2; exit 1; }\n",
    );
    let forges = forges_with_issue();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| cfg.dev_check_attempts = 2);
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, pixel, _) = start_task(&mut c, &repo).await;

    // El motor falso escribe el fichero en su worktree.
    let text = c.delegate("Pixel", "/write saludo.txt hola".into()).await;
    assert!(text.contains("Escrito saludo.txt"), "{text}");
    let worktree = get_task(&mut c, task_id).await.worktree_path.unwrap();
    assert_eq!(
        std::fs::read_to_string(Path::new(&worktree).join("saludo.txt")).unwrap(),
        "hola\n"
    );

    let text = c
        .delegate(
            "Pixel",
            format!(
                "/tool task_commit_push {}",
                json!({"message": "Añade un saludo"})
            ),
        )
        .await;
    assert!(text.contains("task_commit_push → Commit"), "{text}");

    // La decisión explícita de mantener el borrador sobrevive al verde local.
    let text = c
        .delegate(
            "Pixel",
            format!(
                "/tool pr_create {}",
                json!({"title": "Saludo", "body": "Añade saludo.txt.", "draft": true})
            ),
        )
        .await;
    assert!(text.contains("PR #101 abierto en borrador"), "{text}");
    assert!(forges.0.lock().unwrap().prs[0].1.draft);
    assert!(text.contains("borrador manual"), "{text}");
    let head = git(Path::new(&worktree), &["rev-parse", "HEAD"]);
    forges
        .0
        .lock()
        .unwrap()
        .set_head(101, &head, CiStatus::NoChecks);
    let mut turn = Client::connect(&daemon.cfg).await;
    finish_dev_turn(&mut turn, &pixel).await;
    assert!(forges.0.lock().unwrap().readied.is_empty());
    assert!(forges.0.lock().unwrap().pulls[&101].draft);
    let task = get_task(&mut c, task_id).await;
    assert_eq!(task.state, TaskState::PrOpen);
    assert_eq!(forges.0.lock().unwrap().merges, 0, "nadie fusiona");
    // Ningún aviso de controles en rojo.
    assert!(!c.events.iter().any(|e| matches!(
        e,
        Event::MessageCreated { message } if message.text.contains("fallan")
    )));
    daemon.stop().await;
}

/// RunFinished espera también al control de fin de turno, incluso si no hubo aviso.
async fn finish_dev_turn(c: &mut Client, bot: &Bot) {
    let reply = c
        .request(Request::RunMessage {
            bot_id: bot.id,
            text: "/say Hecho".into(),
        })
        .await;
    assert!(matches!(reply, Reply::MessageAccepted { .. }), "{reply:?}");
    loop {
        match c.read().await {
            ServerMessage::Reply {
                reply: Reply::RunEvent { .. },
                ..
            } => {}
            ServerMessage::Reply {
                reply: Reply::RunFinished { outcome },
                ..
            } => {
                assert_eq!(outcome.succeeded, 1, "{outcome:?}");
                assert_eq!(outcome.failed_checks, 0, "{outcome:?}");
                return;
            }
            other => panic!("respuesta inesperada del turno: {other:?}"),
        }
    }
}

async fn review_ready_notices(c: &mut Client, coordinator: &Bot) -> Vec<String> {
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel: coordinator.channel_id.unwrap().to_string(),
            limit: None,
        })
        .await
    else {
        panic!("no se pudo leer el canal del Coordinador");
    };
    messages
        .into_iter()
        .filter(|m| m.author == Author::System && m.text.contains("listo para revisión"))
        .map(|m| m.text)
        .collect()
}

#[tokio::test]
async fn green_check_before_push_notifies_only_new_ready_heads() {
    let dir = TempDir::new("checks-review-ready");
    let repo = repo_with_checks(&dir.0, "exit 0\n");
    let forges = forges_with_issue();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.dev_check_attempts = 2;
        cfg.pr_sync_interval = None;
        cfg.notice_turns = omabotd::NoticeTurns::None;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    let mut turn = Client::connect(&daemon.cfg).await;
    let (task_id, pixel, coordinator) = start_task(&mut c, &repo).await;
    let task = get_task(&mut c, task_id).await;
    let wt = std::path::PathBuf::from(task.worktree_path.unwrap());
    let branch = task.branch.unwrap();
    let old = git(&wt, &["rev-parse", "HEAD"]);
    forges.0.lock().unwrap().open_pr(101, &branch);
    forges
        .0
        .lock()
        .unwrap()
        .set_head(101, &old, CiStatus::NoChecks);
    let args = json!({"task_id": task_id, "state": "pr_open", "pr_number": 101});
    let text = c.say(&format!("/tool task_update {args}")).await;
    assert!(text.contains("PR abierto"), "{text}");

    finish_dev_turn(&mut turn, &pixel).await;
    let previous = review_ready_notices(&mut c, &coordinator).await;
    assert_eq!(previous.len(), 1, "{previous:?}");
    assert!(previous[0].contains(&old[..7]), "{previous:?}");

    // Dos llamadas MCP del programador sin que se ejecute el final de turno entre ellas.
    std::fs::write(wt.join("saludo.txt"), "hola\n").unwrap();
    let session = daemon.tools.open(&pixel).unwrap();
    for (name, args) in [
        ("task_check", json!({})),
        ("task_commit_push", json!({"message": "Corrige el saludo"})),
    ] {
        let reply = c
            .request(Request::ToolCall {
                token: ToolToken::new(&session.server().env[0].1),
                bot_id: pixel.id,
                name: name.into(),
                args,
            })
            .await;
        let Reply::ToolResult {
            is_error: false,
            data: Some(data),
            ..
        } = reply
        else {
            panic!("{name}: {reply:?}");
        };
        if name == "task_check" {
            assert_eq!(data["ok"], true);
        }
    }
    let head = git(
        &dir.0.join("remoto.git"),
        &["rev-parse", &format!("refs/heads/{branch}")],
    );
    assert_ne!(old, head);
    forges
        .0
        .lock()
        .unwrap()
        .set_head(101, &head, CiStatus::NoChecks);
    assert_eq!(review_ready_notices(&mut c, &coordinator).await, previous);

    finish_dev_turn(&mut turn, &pixel).await;
    let notices = review_ready_notices(&mut c, &coordinator).await;
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert_eq!(notices.iter().filter(|n| n.contains(&head[..7])).count(), 1);

    finish_dev_turn(&mut turn, &pixel).await;
    assert_eq!(review_ready_notices(&mut c, &coordinator).await, notices);

    // Una cabecera inédita en borrador no debe avisarse ni marcarse a listo.
    {
        let mut forge = forges.0.lock().unwrap();
        forge.set_head(101, "c0ffee123456", CiStatus::NoChecks);
        forge.pulls.get_mut(&101).unwrap().draft = true;
    }
    finish_dev_turn(&mut turn, &pixel).await;
    assert_eq!(review_ready_notices(&mut c, &coordinator).await, notices);
    assert!(forges.0.lock().unwrap().pulls[&101].draft);
    daemon.stop().await;
}

#[tokio::test]
async fn failing_checks_retry_then_fail_the_task_and_tell_the_coordinator() {
    let dir = TempDir::new("checks-ko");
    let repo = repo_with_checks(&dir.0, "echo 'error: tests en rojo' >&2\nexit 1\n");
    let forges = forges_with_issue();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| cfg.dev_check_attempts = 2);
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, _, _) = start_task(&mut c, &repo).await;
    assert!(forges.0.lock().unwrap().issues[&2].has_label("en-curso"));

    let text = c.delegate("Pixel", "/write notas.txt algo".into()).await;
    assert!(text.contains("Escrito notas.txt"), "{text}");

    // 1.ª ronda en rojo: aviso de sistema y turno de reintento para Pixel.
    let retry = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.author == Author::System && message.text.contains("intento 1 de 2"))
        })
        .await;
    let Event::MessageCreated { message } = retry else {
        unreachable!()
    };
    assert!(message.text.contains("tests en rojo"), "{}", message.text);

    // 2.ª ronda (el motor falso no arregla nada): la tarea falla y se avisa al Coordinador.
    let notice = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.author == Author::System && message.text.contains("han fallado 2 veces"))
        })
        .await;
    let Event::MessageCreated { message } = notice else {
        unreachable!()
    };
    assert!(
        message.text.contains("Pixel") && message.text.contains("tests en rojo"),
        "{}",
        message.text
    );
    let task = get_task(&mut c, task_id).await;
    assert_eq!(task.state, TaskState::Failed);
    assert!(forges.0.lock().unwrap().prs.is_empty());
    // La issue queda libre para volver a cogerla: sin en-curso y con las demás etiquetas.
    eventually("quitar en-curso al fallar", || {
        !forges.0.lock().unwrap().issues[&2].has_label("en-curso")
    })
    .await;
    assert!(forges.0.lock().unwrap().issues[&2].has_label("bot-ready"));
    daemon.stop().await;
}

/// Cancelar la tarea con task_update quita en-curso de su issue (best-effort, en segundo plano).
#[tokio::test]
async fn cancelling_a_task_releases_its_issue() {
    let dir = TempDir::new("cancel-label");
    let repo = repo_with_checks(&dir.0, "exit 0\n");
    let forges = forges_with_issue();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    let (task_id, _, _) = start_task(&mut c, &repo).await;
    assert!(forges.0.lock().unwrap().issues[&2].has_label("en-curso"));

    // El formulario opcional de Pixel no cuenta como trabajo vivo de la tarea.
    c.wait_event(|e| {
        matches!(e, Event::QuestionAsked { question }
            if question.form.as_ref().is_some_and(|f| f.skippable))
    })
    .await;
    let args = json!({"task_id": task_id, "state": "cancelled"});
    let text = c.say(&format!("/tool task_update {args}")).await;
    assert!(text.contains("task_update → Actualizada."), "{text}");
    assert_eq!(get_task(&mut c, task_id).await.state, TaskState::Cancelled);
    eventually("quitar en-curso al cancelar", || {
        !forges.0.lock().unwrap().issues[&2].has_label("en-curso")
    })
    .await;
    let labels = forges.0.lock().unwrap().issues[&2].labels.clone();
    assert!(labels.iter().any(|l| l == "prio:p1"), "{labels:?}");
    daemon.stop().await;
}

/// El control automático tiene ocupado el único hueco. task_check espera en el mismo
/// semáforo, conserva estado y nota, y arranca con la prioridad y los hilos configurados.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn automatic_and_manual_checks_share_the_queue_without_a_stall_alert() {
    let dir = TempDir::new("checks-queue");
    let repo = repo_with_checks(
        &dir.0,
        r#"
[ -f señal/activar ] || exit 0
{
  printf 'jobs=%s\n' "$CARGO_BUILD_JOBS"
  ps -o ni= -p "$$"
  ionice -p "$$"
} > señal/atributos
touch señal/iniciado
for i in {1..300}; do
  [ ! -f señal/salir ] || exit 0
  sleep 0.05
done
exit 9
"#,
    );
    std::fs::write(repo.join(".gitignore"), "señal/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-qm", "Ignora las señales del doble"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let forges = forges_with_issue();
    forges.0.lock().unwrap().issues.insert(
        3,
        issue(
            3,
            &["bot-ready", "prio:p1"],
            "Comprueba.",
            ResourceState::Open,
        ),
    );
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.checks.parallel = 1;
        cfg.checks.jobs = 3;
        cfg.stall.stuck_after = Some(Duration::from_millis(500));
        cfg.stall.stuck_tool_after = Duration::from_millis(500);
    });
    let mut c = Client::connect(&daemon.cfg).await;
    let (first, _, _) = start_task(&mut c, &repo).await;
    let second_bot = c.create_bot("Brújula", &[CAP_DEV]).await;
    let assigned = c
        .say(r#"/tool issue_assign {"issue":3,"bot":"Brújula"}"#)
        .await;
    let second = uuid_after(&assigned, "tarea ");
    let args = json!({"task_id":second, "repo_path":repo});
    assert!(
        c.say(&format!("/tool task_start {args}"))
            .await
            .contains("Creado el worktree")
    );
    let args = json!({"task_id":second, "text":"Revisión en curso"});
    assert!(
        c.say(&format!("/tool task_note {args}"))
            .await
            .contains("task_note → ")
    );
    let first_signal =
        Path::new(&get_task(&mut c, first).await.worktree_path.unwrap()).join("señal");
    let second_signal =
        Path::new(&get_task(&mut c, second).await.worktree_path.unwrap()).join("señal");
    for signal in [&first_signal, &second_signal] {
        std::fs::create_dir(signal).unwrap();
        std::fs::write(signal.join("activar"), "").unwrap();
    }

    assert!(
        c.delegate("Pixel", "/write cambio.txt hola".into())
            .await
            .contains("Escrito")
    );
    eventually("arranca el primer guion", || {
        first_signal.join("iniciado").is_file()
    })
    .await;
    let args = json!({"bot":"Brújula", "prompt":"/tool task_check"});
    let manual = uuid_after(&c.say(&format!("/tool bot_send {args}")).await, "Turno: ");
    let queued = c
        .wait_event(|e| {
            matches!(e, Event::TaskUpdated { task }
        if task.id == second && task.waiting_for_check == Some(true))
        })
        .await;
    let Event::TaskUpdated { task } = queued else {
        unreachable!()
    };
    assert_eq!(task.state, TaskState::InProgress);
    assert_eq!(task.note.unwrap().text, "Revisión en curso");
    assert_eq!(get_task(&mut c, second).await.waiting_for_check, Some(true));
    let Reply::Tasks { tasks } = c
        .request(Request::ListTasks {
            state: None,
            bot_id: Some(second_bot.id),
        })
        .await
    else {
        panic!("no se pudo listar la tarea");
    };
    assert_eq!(tasks[0].waiting_for_check, Some(true));

    // Rebasamos el plazo reducido del vigilante con el primer guion aún retenido.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!second_signal.join("iniciado").exists());
    let Reply::Questions { questions } = c.request(Request::ListQuestions { all: true }).await
    else {
        panic!("no se pudo leer la bandeja");
    };
    assert!(
        !questions
            .iter()
            .any(|q| q.bot_id == second_bot.id && q.question.contains("sin respuesta del modelo"))
    );
    assert_eq!(get_task(&mut c, second).await.state, TaskState::InProgress);

    std::fs::write(first_signal.join("salir"), "").unwrap();
    c.wait_event(|e| {
        matches!(e, Event::TaskUpdated { task }
        if task.id == second && task.waiting_for_check.is_none())
    })
    .await;
    eventually("arranca el segundo guion", || {
        second_signal.join("iniciado").is_file()
    })
    .await;
    let started = get_task(&mut c, second).await;
    assert_eq!(started.waiting_for_check, None);
    assert_eq!(started.note.unwrap().text, "Revisión en curso");
    for path in [&first_signal, &second_signal] {
        let attributes = std::fs::read_to_string(path.join("atributos")).unwrap();
        assert_eq!(
            attributes.split_whitespace().collect::<Vec<_>>(),
            ["jobs=3", "19", "idle"]
        );
    }
    std::fs::write(second_signal.join("salir"), "").unwrap();
    assert!(c.wait_done(manual).await.contains("Controles PASAN"));
    daemon.stop().await;
}
