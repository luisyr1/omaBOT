//! Ciclo completo con los controles en la CI (#582): el bot abre el PR en borrador y acaba su
//! turno, la CI falla, el bot sube una corrección y el PR pasa a listo con el verde de la
//! cabecera nueva. En este equipo solo se pasan los controles ligeros. Motor y forja falsos,
//! y un repositorio git temporal con remoto bare del que la forja lee la cabecera del PR.

mod support;

use std::path::Path;
use std::time::Duration;

use omabot_forge::{Check, CheckCounts, CheckState, CiEvidence, CiStatus, ResourceState};
use omabot_proto::{
    Author, Bot, CAP_DEV, Event, Reply, Request, ServerMessage, Task, TaskId, TaskState,
};
use serde_json::json;
use support::tmpdir::TempDir;
use support::{
    Client, FakeForges, TestDaemon, git, init_repo, issue, make_coordinator, save_plugin,
    uuid_after,
};

const PR: u64 = 101;
const CI_RED: &str = "La CI del PR #101";
const READY: &str = "está listo para fusionar";

async fn get_task(c: &mut Client, id: TaskId) -> Task {
    match c.request(Request::GetTask { id }).await {
        Reply::Task { task } => task,
        other => panic!("get_task: {other:?}"),
    }
}

/// Un turno entero de `bot`. `RunFinished` llega cuando ya no queda nada abierto del turno,
/// incluidos los controles del final.
async fn run_turn(c: &mut Client, bot: &Bot, text: String) {
    let reply = c
        .request(Request::RunMessage {
            bot_id: bot.id,
            text,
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

/// Espera el aviso de sistema con `text` en el canal de `bot`.
async fn wait_notice(c: &mut Client, bot: &Bot, text: &str) {
    let channel = bot.channel_id.unwrap();
    c.wait_event(|e| {
        matches!(e, Event::MessageCreated { message }
            if message.channel_id == channel
                && message.author == Author::System
                && message.text.contains(text))
    })
    .await;
}

/// Avisos de sistema en el canal de `bot` que contienen `text`.
async fn notices(c: &mut Client, bot: &Bot, text: &str) -> Vec<String> {
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel: bot.channel_id.unwrap().to_string(),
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

/// Espera a que el sondeo haya visto entero el estado actual de la forja. La lectura contada
/// está casi al final de cada sincronización: la primera puede ser de una ya empezada, la
/// segunda es de una que empezó después y la tercera prueba que esa acabó.
async fn synced(forges: &FakeForges) {
    let target = forges.0.lock().unwrap().review_comment_reads + 3;
    tokio::time::timeout(support::TIMEOUT, async {
        while forges.0.lock().unwrap().review_comment_reads < target {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("el sondeo no ha vuelto a leer el PR");
}

/// La CI falla en la cabecera `sha` por un error de compilación.
fn red(forges: &FakeForges, sha: &str) {
    let mut s = forges.0.lock().unwrap();
    s.checks.insert(
        sha.into(),
        vec![Check {
            name: "Rust".into(),
            state: CheckState::Failure,
            url: None,
            job_id: Some(7),
        }],
    );
    s.logs
        .insert(7, "error[E0308]: tipos incompatibles\n".into());
    s.set_head(PR, sha, CiStatus::Failure);
}

/// El estado combinado del PR sale en verde, con la evidencia de la CI en la cabecera `sha`.
fn green(forges: &FakeForges, sha: &str) {
    let mut s = forges.0.lock().unwrap();
    let pr = s.pulls.get_mut(&PR).unwrap();
    pr.ci_status = Some(CiStatus::Success);
    pr.checks = Some(CheckCounts {
        total: 1,
        success: 1,
        ..Default::default()
    });
    s.ci_evidence.insert(
        sha.into(),
        vec![CiEvidence {
            name: "Rust".into(),
            state: CheckState::Success,
            started_at: Some(jiff::Timestamp::now().to_string()),
            gitea_job: None,
        }],
    );
}

/// Guion de controles que apunta en `log` si lo llaman en modo ligero o completo.
fn recording_check(log: &Path) -> String {
    format!(
        "if [ \"$OMABOT_CHECK_LIGHT\" = 1 ]; then echo ligero; else echo completo; fi >> '{}'\n",
        log.display()
    )
}

#[tokio::test]
async fn red_then_green_ci_promotes_only_the_fixed_head_without_full_local_checks() {
    // SAFETY: este binario de test solo tiene este test y aún no hay otros hilos leyendo.
    unsafe { std::env::set_var("OMABOT_CHECK_WHERE", "ci") };

    // Ruta corta: la de un socket Unix tiene un límite que TMPDIR puede superar.
    let dir = TempDir::new_in(Path::new("/tmp"), "omabot-ci-cycle-");
    let check_log = dir.0.join("controles.log");
    let repo = init_repo(&dir.0);
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    std::fs::write(repo.join("scripts/check.sh"), recording_check(&check_log)).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "controles"]);
    git(&repo, &["push", "-q", "origin", "main"]);

    let forges = FakeForges::default();
    {
        let mut s = forges.0.lock().unwrap();
        let i = issue(2, &["bot-ready", "prio:p1"], "Saluda.", ResourceState::Open);
        s.issues.insert(2, i);
        s.remote = Some(dir.0.join("remoto.git"));
        s.branch_ci = Some(CiStatus::Success);
        s.required_ci = Some(vec!["Rust".into()]);
    }
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.pr_sync_interval = Some(Duration::from_millis(20));
        cfg.notice_turns = omabotd::NoticeTurns::None;
        cfg.dev_check_attempts = 3;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    let mut turn = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let forge_cap = save_plugin(&mut c, "Forja", None).await;
    let coordi = make_coordinator(&mut c, &[&forge_cap]).await;
    let pixel = c.create_bot("Pixel", &[CAP_DEV, &forge_cap]).await;
    let text = c
        .say(r#"/tool issue_assign {"issue":2,"bot":"Pixel"}"#)
        .await;
    let task_id = uuid_after(&text, "tarea ");
    let args = json!({"task_id": task_id, "repo_path": repo});
    let text = c.say(&format!("/tool task_start {args}")).await;
    assert!(text.contains("Creado el worktree"), "{text}");

    // 1. El bot abre el PR en borrador y su turno acaba con la CI aún pendiente.
    let push = |message: &str| format!("/tool task_commit_push {}", json!({"message": message}));
    run_turn(&mut turn, &pixel, "/write saludo.txt hola".into()).await;
    run_turn(&mut turn, &pixel, push("Añade un saludo")).await;
    let args = json!({"title": "Saludo", "body": "Añade saludo.txt."});
    run_turn(&mut turn, &pixel, format!("/tool pr_create {args}")).await;
    synced(&forges).await;
    let old = {
        let s = forges.0.lock().unwrap();
        let pr = &s.pulls[&PR];
        assert!(pr.draft);
        assert_eq!(pr.ci_status, Some(CiStatus::Pending));
        assert!(s.readied.is_empty());
        pr.head_sha.clone()
    };
    let task = get_task(&mut c, task_id).await;
    assert_eq!(task.state, TaskState::PrOpen);
    assert_eq!(task.pr_number, Some(PR));

    // 2. La CI falla: un solo aviso al bot, que gasta un intento. El contador guardado sube
    // uno y no cambia con más sondeos del mismo rojo.
    let store = omabot_store::Store::open(&daemon.cfg.data_dir).unwrap();
    let spent = || store.count_pr_feedback(task_id, "ci").unwrap();
    assert_eq!(spent(), 0);
    red(&forges, &old);
    wait_notice(&mut c, &pixel, "ronda 1 de 3").await;
    assert_eq!(spent(), 1);
    synced(&forges).await;
    assert_eq!(spent(), 1);
    let first = notices(&mut c, &pixel, CI_RED).await;
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].contains("error[E0308]"), "{first:?}");

    // Un primer arreglo también falla: otra cabecera en rojo gasta el segundo intento.
    run_turn(&mut turn, &pixel, "/write saludo.txt buenas".into()).await;
    run_turn(&mut turn, &pixel, push("Intenta corregir el saludo")).await;
    synced(&forges).await;
    let previous = old;
    let old = forges.0.lock().unwrap().pulls[&PR].head_sha.clone();
    assert_ne!(previous, old);
    red(&forges, &old);
    wait_notice(&mut c, &pixel, "ronda 2 de 3").await;
    synced(&forges).await;
    let reds = notices(&mut c, &pixel, CI_RED).await;
    assert_eq!(reds.len(), 2, "{reds:?}");
    assert_eq!(spent(), 2);
    assert_eq!(get_task(&mut c, task_id).await.state, TaskState::PrOpen);
    assert!(forges.0.lock().unwrap().pulls[&PR].draft);

    // 3. El bot sube la corrección. El verde tardío de la cabecera antigua no la promueve,
    // aunque la forja ya dé por verde el estado combinado del PR.
    run_turn(&mut turn, &pixel, "/write saludo.txt adiós".into()).await;
    run_turn(&mut turn, &pixel, push("Corrige el saludo")).await;
    synced(&forges).await;
    let new = forges.0.lock().unwrap().pulls[&PR].head_sha.clone();
    assert_ne!(old, new);
    green(&forges, &old);
    synced(&forges).await;
    {
        let s = forges.0.lock().unwrap();
        assert_eq!(s.pulls[&PR].head_sha, new);
        assert!(s.pulls[&PR].draft);
        assert!(s.readied.is_empty());
    }
    assert!(notices(&mut c, &coordi, READY).await.is_empty());
    assert_eq!(spent(), 2, "un verde ajeno no gasta ni devuelve intentos");

    // 4. Verde en la cabecera nueva: el PR pasa a listo, se avisa una sola vez y el contador
    // de intentos vuelve a cero.
    green(&forges, &new);
    wait_notice(&mut c, &coordi, READY).await;
    synced(&forges).await;
    assert_eq!(spent(), 0);
    let ready = notices(&mut c, &coordi, READY).await;
    assert_eq!(ready.len(), 1, "{ready:?}");
    assert!(ready[0].contains(&new), "{ready:?}");
    {
        let s = forges.0.lock().unwrap();
        assert!(!s.pulls[&PR].draft);
        assert_eq!(s.readied, [PR]);
        assert_eq!(s.merges, 0, "nadie fusiona");
    }
    assert_eq!(
        get_task(&mut c, task_id).await.state,
        TaskState::AwaitingMerge
    );
    assert_eq!(notices(&mut c, &pixel, CI_RED).await, reds);

    // 5. El guion se ha ejecutado, pero nunca con la batería completa.
    let runs = std::fs::read_to_string(&check_log).unwrap();
    assert!(
        !runs.is_empty() && runs.lines().all(|mode| mode == "ligero"),
        "{runs}"
    );
    daemon.stop().await;
}
