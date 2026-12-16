//! Rutinas de extremo a extremo (#145, #146, #147): por el protocolo, con las herramientas de
//! los bots (motor falso → `omabotd mcp` → socket) y con la forja falsa.

mod support;

use std::time::Duration;

use omabot_forge::{Check, CheckState};
use omabot_proto::{
    Author, Bot, CAP_PAGE_PUBLISH, Event, EventFilter, Reply, Request, RoutineEventKind, RoutineId,
    RoutineRun, RoutineRunStatus, RoutineSpec, RoutineTrigger, RunReason,
};
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon, make_coordinator, save_plugin, uuid_after};

async fn connect(daemon: &TestDaemon) -> Client {
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    c
}

/// Espera el final de una ejecución de la rutina `id` que cumpla `pred`.
async fn wait_run(c: &mut Client, id: RoutineId, pred: impl Fn(&RoutineRun) -> bool) -> RoutineRun {
    let ev = tokio::time::timeout(
        Duration::from_secs(20),
        c.wait_event(|e| {
            matches!(e, Event::RoutineRun { run }
                if run.routine_id == id && run.status.is_finished() && pred(run))
        }),
    )
    .await
    .expect("la rutina no terminó a tiempo");
    let Event::RoutineRun { run } = ev else {
        unreachable!()
    };
    run
}

async fn system_messages(c: &mut Client, bot: &Bot) -> Vec<String> {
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
        .filter(|m| m.author == Author::System)
        .map(|m| m.text)
        .collect()
}

async fn runs(c: &mut Client, id: RoutineId) -> Vec<RoutineRun> {
    let Reply::RoutineRuns { runs } = c
        .request(Request::ListRoutineRuns { id, limit: None })
        .await
    else {
        panic!("list_routine_runs")
    };
    runs
}

/// Un bot propone y la persona acepta; «ejecutar ahora» despierta al bot con la instrucción.
/// Una espera propia del Coordinador se cumple al cambiar de estado una tarea.
#[tokio::test]
async fn bots_propose_people_accept_and_waits_wake_on_task_changes() {
    let dir = TempDir::new("rutinas-propuestas");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let coordi = make_coordinator(&mut c, &[]).await;
    let pixel = c.create_bot("Pixel", &[]).await;

    // 1. El Coordinador propone una rutina para Pixel: no existe hasta aceptarla.
    let args = json!({
        "name": "Triaje",
        "bot": "Pixel",
        "cron": "0 9 * * 1-5",
        "tz": "Europe/Madrid",
        "instruction": "Revisa las issues nuevas y etiquétalas.",
        "reason": "Para no dejar issues sin mirar.",
        "precheck": {"kind": "open_issues", "labels": ["triaje"]}
    });
    let text = c.say(&format!("/tool routine_propose {args}")).await;
    assert!(text.contains("Rutina propuesta"), "{text}");
    let proposal = uuid_after(&text, "Rutina propuesta ");
    let Reply::Routines { routines } = c.request(Request::ListRoutines { bot_id: None }).await
    else {
        panic!("list_routines")
    };
    assert!(routines.is_empty());
    let Reply::RoutineProposals { proposals } = c
        .request(Request::ListRoutineProposals { all: false })
        .await
    else {
        panic!("list_routine_proposals")
    };
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].proposed_by, coordi.id);
    let Reply::RoutineProposalAccepted { routine, .. } = c
        .request(Request::AcceptRoutineProposal { id: proposal })
        .await
    else {
        panic!("accept")
    };
    assert_eq!(routine.bot_id, pixel.id);
    assert!(routine.next_run_ms.is_some());

    // 2. «Ejecutar ahora» (sin precomprobación: la forja ni se mira).
    let Reply::RoutineRun { run } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    assert_eq!(run.status, RoutineRunStatus::Running);
    let done = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(done.status, RoutineRunStatus::Ok, "{done:?}");
    assert_eq!(done.reason, RunReason::Manual);
    assert!(done.turn_id.is_some());
    let notices = system_messages(&mut c, &pixel).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("Rutina «Triaje»"), "{}", notices[0]);
    assert!(
        notices[0].contains("Revisa las issues nuevas"),
        "{}",
        notices[0]
    );

    let text = c.say("/tool routine_list {}").await;
    assert!(text.contains("«Triaje» de Pixel"), "{text}");
    assert!(text.contains("última: ok"), "{text}");

    // 3. El Coordinador espera a que una tarea pase a en curso (con plazo).
    let args = json!({
        "instruction": "Comprueba que Pixel ha empezado.",
        "on": {"kind": "task_state", "state": "in_progress"},
        "in_minutes": 30
    });
    let text = c.say(&format!("/tool routine_wait {args}")).await;
    assert!(text.contains("Espera "), "{text}");
    let wait = uuid_after(&text, "Espera ");
    let args = json!({"title": "Saludo", "assigned_bot": "Pixel"});
    let text = c.say(&format!("/tool task_create {args}")).await;
    let task = uuid_after(&text, "Tarea ");
    let args = json!({"task_id": task, "state": "in_progress"});
    c.say(&format!("/tool task_update {args}")).await;
    let done = wait_run(&mut c, wait, |_| true).await;
    assert_eq!(done.reason, RunReason::Event);
    assert_eq!(done.status, RoutineRunStatus::Ok, "{done:?}");
    let notices = system_messages(&mut c, &coordi).await;
    assert!(
        notices
            .iter()
            .any(|n| n.contains("Comprueba que Pixel ha empezado") && n.contains("in_progress")),
        "{notices:?}"
    );
    // Cumplida, la espera se desactiva.
    let Reply::Routines { routines } = c
        .request(Request::ListRoutines {
            bot_id: Some(coordi.id),
        })
        .await
    else {
        panic!("list_routines")
    };
    assert!(!routines.iter().find(|r| r.id == wait).unwrap().enabled);
    daemon.stop().await;
}

/// Criterio de #147: «cuando falle la CI en main, que un bot lo investigue». Con la
/// sincronización encendida, el daemon vigila la rama de la forja y dispara la rutina una
/// vez por cada CI en rojo, no en cada pasada.
#[tokio::test]
async fn ci_red_on_main_wakes_the_routine_once_per_run() {
    let dir = TempDir::new("rutinas-ci-main");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.pr_sync_interval = Some(Duration::from_millis(100));
    });
    let mut c = connect(&daemon).await;
    let forge = save_plugin(&mut c, "Forja", None).await;
    let coordi = make_coordinator(&mut c, &[&forge]).await;
    let spec = RoutineSpec {
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
        bot_id: coordi.id,
        name: "CI de main".into(),
        instruction: "Investiga por qué falla la CI de main.".into(),
        trigger: RoutineTrigger::Event {
            on: EventFilter {
                repo: Some("equipo/proyecto".into()),
                branch: Some("main".into()),
                ..EventFilter::new(RoutineEventKind::CiFailed)
            },
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        session: Default::default(),
        until_ms: None,
    };
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    let red = |url: &str| {
        vec![Check {
            name: "test".into(),
            state: CheckState::Failure,
            url: Some(url.into()),
            job_id: None,
        }]
    };
    forges
        .0
        .lock()
        .unwrap()
        .checks
        .insert("main".into(), red("https://forja.example/run/1"));
    let first = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(first.status, RoutineRunStatus::Ok, "{first:?}");
    assert_eq!(first.reason, RunReason::Event);
    // Varias pasadas más con la misma CI en rojo: ninguna ejecución nueva.
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(runs(&mut c, routine.id).await.len(), 1);
    let notices = system_messages(&mut c, &coordi).await;
    let notice = notices
        .iter()
        .find(|n| n.contains("CI de main"))
        .expect("aviso de la rutina");
    assert!(notice.contains("Investiga por qué falla"), "{notice}");
    assert!(notice.contains("<<<DATOS"), "{notice}");
    assert!(notice.contains("https://forja.example/run/1"), "{notice}");

    // Otra CI en rojo (otra ejecución): otra vez.
    forges
        .0
        .lock()
        .unwrap()
        .checks
        .insert("main".into(), red("https://forja.example/run/2"));
    let second = wait_run(&mut c, routine.id, |r| r.id != first.id).await;
    assert_eq!(second.status, RoutineRunStatus::Ok);
    assert_eq!(runs(&mut c, routine.id).await.len(), 2);
    daemon.stop().await;
}

/// Al arrancar, las rutinas de `daemon_started` se disparan.
#[tokio::test]
async fn daemon_start_fires_its_routines() {
    let dir = TempDir::new("rutinas-arranque");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let Reply::Bots { bots } = c.request(Request::ListBots).await else {
        panic!("list_bots")
    };
    let front = bots.into_iter().find(|b| b.is_front).unwrap();
    let spec = RoutineSpec {
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
        bot_id: front.id,
        name: "Buenos días".into(),
        instruction: "Repasa lo pendiente.".into(),
        trigger: RoutineTrigger::Event {
            on: EventFilter::new(RoutineEventKind::DaemonStarted),
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        session: Default::default(),
        until_ms: None,
    };
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    drop(c);
    daemon.stop().await;

    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    // Puede acabar antes de suscribirse: se mira el historial.
    let mut run = None;
    for _ in 0..200 {
        if let Some(r) = runs(&mut c, routine.id)
            .await
            .into_iter()
            .find(|r| r.status.is_finished())
        {
            run = Some(r);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let run = run.expect("la rutina de arranque no se disparó");
    assert_eq!(run.reason, RunReason::Event);
    assert_eq!(run.status, RoutineRunStatus::Ok, "{run:?}");
    daemon.stop().await;
}

/// Criterio de #336: borrar una rutina con una ejecución en marcha cancela su turno (aquí,
/// colgado esperando un permiso del motor), cierra ese permiso con la respuesta segura y
/// deja la ejecución como `cancelled` con su motivo, sin contarla como fallo.
#[tokio::test]
async fn deleting_a_routine_cancels_its_hung_turn_and_closes_its_permission() {
    let dir = TempDir::new("rutinas-borrar");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let vigia = c.create_bot("Vigía", &[]).await;
    let spec = RoutineSpec {
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
        bot_id: vigia.id,
        name: "Desbocada".into(),
        // El motor falso pide permiso y espera: el turno queda colgado.
        instruction: r#"/permiso Bash {"command":"make limpieza"}"#.into(),
        trigger: RoutineTrigger::Cron {
            expr: "0 9 * * *".into(),
            tz: Some("Europe/Madrid".into()),
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        session: Default::default(),
        until_ms: None,
    };
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    let Reply::RoutineRun { .. } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    let Event::QuestionAsked { question } = c
        .wait_event(
            |e| matches!(e, Event::QuestionAsked { question } if question.bot_id == vigia.id && question.approval.is_some()),
        )
        .await
    else {
        unreachable!()
    };
    let Event::RoutineRun { run } = c
        .wait_event(|e| {
            matches!(e, Event::RoutineRun { run }
                if run.routine_id == routine.id && run.turn_id.is_some())
        })
        .await
    else {
        unreachable!()
    };
    let turn = run.turn_id.unwrap();

    assert!(matches!(
        c.request(Request::DeleteRoutine {
            id: routine.id,
            expected_updated_at_ms: None
        })
        .await,
        Reply::RoutineDeleted { .. }
    ));
    let done = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(done.status, RoutineRunStatus::Cancelled, "{done:?}");
    assert_eq!(done.note.as_deref(), Some("rutina borrada"));
    assert_eq!(done.turn_id, Some(turn));
    c.wait_event(|e| matches!(e, Event::TurnCancelled { message_id, .. } if *message_id == turn))
        .await;
    let Event::QuestionExpired { question: closed } = c
        .wait_event(|e| matches!(e, Event::QuestionExpired { question: q } if q.id == question.id))
        .await
    else {
        unreachable!()
    };
    let answer = closed.answer.unwrap_or_default().to_lowercase();
    assert!(answer.contains("deneg"), "respuesta segura: {answer}");
    c.wait_event(|e| matches!(e, Event::RoutineDeleted { id } if *id == routine.id))
        .await;
    let notices = system_messages(&mut c, &vigia).await;
    assert!(
        notices
            .iter()
            .any(|n| n.contains("«Desbocada»: rutina borrada") && n.contains(&turn.to_string())),
        "{notices:?}"
    );
    // Ni la rutina ni su historial siguen ahí, y el turno no se cuenta como fallo.
    let Reply::Routines { routines } = c.request(Request::ListRoutines { bot_id: None }).await
    else {
        panic!("list_routines")
    };
    assert!(routines.iter().all(|r| r.id != routine.id));
    assert!(!c.events.iter().any(|e| matches!(e,
        Event::Error { message_id: Some(m), .. } if *m == turn)));
    daemon.stop().await;
}

/// Criterio de #342 con el motor falso: una rutina sin nadie delante que pide permiso no se
/// queda colgada. En modo estricto se deniega al momento, el bot sigue y la tarjeta queda en
/// la bandeja con el origen; la línea de tiempo dice quién lanzó el turno.
#[tokio::test]
async fn an_unattended_routine_is_denied_at_once_and_leaves_the_card() {
    let dir = TempDir::new("rutinas-desatendida");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.unattended = omabotd::config::UnattendedPolicy {
            strict: true,
            wait: Duration::from_secs(600),
        };
    });
    let mut c = connect(&daemon).await;
    let vigia = c.create_bot("Vigía", &[]).await;
    let spec = RoutineSpec {
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
        bot_id: vigia.id,
        name: "Limpieza".into(),
        instruction: r#"/permiso Bash {"command":"make limpieza"}"#.into(),
        trigger: RoutineTrigger::Cron {
            expr: "0 9 * * *".into(),
            tz: Some("Europe/Madrid".into()),
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        session: Default::default(),
        until_ms: None,
    };
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    let Reply::RoutineRun { .. } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    let run = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(run.status, RoutineRunStatus::Ok, "{run:?}");

    // El motor recibió la negativa con el porqué y siguió.
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel: vigia.channel_id.unwrap().to_string(),
            limit: None,
        })
        .await
    else {
        panic!("list_messages")
    };
    let reply = messages
        .iter()
        .rev()
        .find(|m| matches!(m.author, Author::Bot { .. }))
        .expect("respuesta del bot");
    assert!(
        reply.text.contains("Permiso para Bash: deny") && reply.text.contains("rutina"),
        "{}",
        reply.text
    );
    // La tarjeta sigue en la bandeja, con el origen.
    let Reply::Questions { questions } = c.request(Request::ListQuestions { all: false }).await
    else {
        panic!("list_questions")
    };
    let q = questions
        .iter()
        .find(|q| q.bot_id == vigia.id && q.approval.is_some())
        .expect("tarjeta pendiente");
    assert_eq!(q.origin, Some(omabot_proto::TurnOrigin::Routine));
    assert!(q.question.contains("al momento"), "{}", q.question);
    // La línea de tiempo apunta el origen en el mensaje que abre el turno.
    let Reply::Timeline { entries, .. } = c
        .request(Request::BotTimeline {
            bot_id: vigia.id,
            limit: None,
            before: None,
        })
        .await
    else {
        panic!("bot_timeline")
    };
    assert!(
        entries.iter().any(|e| matches!(
            &e.item,
            omabot_proto::TimelineItem::Message { origin: Some(o), .. }
                if *o == omabot_proto::TurnOrigin::Routine
        )),
        "{entries:?}"
    );
    daemon.stop().await;
}

/// #351: el bot marca su ejecución como fallida con `routine_report_failure`: la ejecución
/// queda `failed` con su motivo, cuenta para la racha y avisa una vez en su canal. Fuera de una
/// rutina la herramienta no marca nada.
#[tokio::test]
async fn a_bot_marks_its_own_run_as_failed() {
    let dir = TempDir::new("rutinas-fallida");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let vigia = c.create_bot("Vigía", &["worker"]).await;
    let spec = RoutineSpec {
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
        bot_id: vigia.id,
        name: "Copias".into(),
        instruction: format!(
            "Comprueba las copias.\n[fake] /tool routine_report_failure {}",
            json!({"reason": "el disco de copias no está montado"})
        ),
        trigger: RoutineTrigger::Cron {
            expr: "0 9 * * *".into(),
            tz: Some("Europe/Madrid".into()),
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        session: Default::default(),
        until_ms: None,
    };
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    let Reply::RoutineRun { .. } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    let run = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(run.status, RoutineRunStatus::Failed, "{run:?}");
    assert!(
        run.note
            .as_deref()
            .is_some_and(|n| n.contains("marcado como fallida")
                && n.contains("disco de copias no está montado")),
        "{run:?}"
    );
    let Reply::Routines { routines } = c
        .request(Request::ListRoutines {
            bot_id: Some(vigia.id),
        })
        .await
    else {
        panic!("list_routines")
    };
    assert_eq!(routines[0].fail_streak, 1);
    let notices: Vec<String> = system_messages(&mut c, &vigia)
        .await
        .into_iter()
        .filter(|t| t.contains("Rutina «Copias»: ha fallado"))
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");

    // En un turno normal no hay ejecución que marcar.
    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: vigia.channel_id.unwrap().to_string(),
            text: r#"/tool routine_report_failure {"reason":"x"}"#.into(),
            attachments: vec![],
            mode: Default::default(),
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    let text = c.wait_done(reply_id).await;
    assert!(text.contains("no es la ejecución de una rutina"), "{text}");
    daemon.stop().await;
}

fn daily(bot: &Bot, name: &str, instruction: String) -> RoutineSpec {
    RoutineSpec {
        bot_id: bot.id,
        name: name.into(),
        instruction,
        trigger: RoutineTrigger::Cron {
            expr: "0 9 * * *".into(),
            tz: Some("Europe/Madrid".into()),
        },
        precheck: None,
        enabled: true,
        catch_up: true,
        session: Default::default(),
        until_ms: None,
        max_runs: None,
        engine: None,
        model: None,
        tools: None,
    }
}

/// #354 de extremo a extremo: una rutina con `tools` corre con esas herramientas y ninguna
/// más (el servidor MCP del turno solo anuncia esas y las demás se deniegan aunque el bot las
/// tenga); una lista más ancha que el bot se rechaza; y la ejecución dice el motor.
#[tokio::test]
async fn routine_tools_narrow_the_bot_over_mcp() {
    let dir = TempDir::new("rutinas-estrechas");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let vigia = c
        .create_bot(
            "Vigía",
            &["coordination", "memory", "dev", "review", CAP_PAGE_PUBLISH],
        )
        .await;

    let mut wide = daily(&vigia, "Ancha", "x".into());
    wide.tools = Some(vec!["memory".into(), "browser".into()]);
    let Reply::Error { code, message, .. } =
        c.request(Request::CreateRoutine { routine: wide }).await
    else {
        panic!("una rutina no puede dar más herramientas")
    };
    assert_eq!(code, omabot_proto::ErrorCode::Forbidden, "{message}");

    let mut handoff = daily(
        &vigia,
        "Cesión sin capacidad",
        "[fake] /tool browser_handoff {}".into(),
    );
    handoff.tools = Some(vec!["memory".into()]);
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: handoff }).await
    else {
        panic!("create_routine")
    };
    assert!(matches!(
        c.request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None
        })
        .await,
        Reply::RoutineRun { .. }
    ));
    let run = wait_run(&mut c, routine.id, |_| true).await;
    assert!(
        run.report
            .unwrap_or_default()
            .contains("no tiene la capacidad para usar browser_handoff")
    );

    let mut narrow = daily(
        &vigia,
        "Estrecha",
        "Mira tu memoria.\n[fake] /tool routine_list {}".into(),
    );
    narrow.tools = Some(vec!["memory".into()]);
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: narrow }).await
    else {
        panic!("create_routine")
    };
    let Reply::RoutineRun { .. } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    let run = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(run.status, RoutineRunStatus::Ok, "{run:?}");
    assert_eq!(run.engine.as_deref(), Some("fake"), "{run:?}");
    let report = run.report.unwrap_or_default();
    assert!(
        report.contains(
            "Herramientas: [instructions_propose, memory_add, memory_edit, memory_forget, memory_list"
        ),
        "{report}"
    );
    for excluded in [
        "bot_create",
        "task_sync_base",
        "pr_update",
        "pr_ci_log",
        "issue_read",
        CAP_PAGE_PUBLISH,
    ] {
        assert!(!report.contains(excluded), "{report}");
    }
    assert!(
        report.contains("routine_list → ERROR") && report.contains("no tiene la capacidad"),
        "{report}"
    );

    // Fuera de la rutina, el bot sigue con todas las suyas.
    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            channel: vigia.channel_id.unwrap().to_string(),
            text: "/tool routine_list {}".into(),
            attachments: vec![],
            mode: Default::default(),
            client_id: None,
            in_reply_to: None,
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    let text = c.wait_done(reply_id).await;
    assert!(text.contains("«Estrecha» de Vigía"), "{text}");
    daemon.stop().await;
}

/// La rutina puede actualizar la misma página por ID sin ampliar sus permisos.
#[tokio::test]
async fn routine_revises_a_page_with_opt_in() {
    let dir = TempDir::new("rutinas-paginas");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let bot = c.create_bot("Relator", &[CAP_PAGE_PUBLISH]).await;
    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            channel: bot.channel_id.unwrap().to_string(),
            text: r#"/tool page_publish {"channel":"general","title":"Parte","markdown":"Ayer"}"#
                .into(),
            attachments: vec![],
            mode: Default::default(),
            client_id: None,
            in_reply_to: None,
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    let text = c.wait_done(reply_id).await;
    let page_id = uuid_after(&text, "(ID ");
    let args =
        json!({"channel": "general", "page_id": page_id, "title": "Parte", "markdown": "Hoy"});
    let mut spec = daily(
        &bot,
        "Parte diario",
        format!("[fake] /tool page_publish {args}"),
    );
    spec.tools = Some(vec![CAP_PAGE_PUBLISH.into()]);
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    let Reply::RoutineRun { .. } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    let run = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(run.status, RoutineRunStatus::Ok, "{run:?}");
    let Reply::ChannelPage { page } = c
        .request(Request::GetChannelPage {
            channel: "general".into(),
            page_id,
        })
        .await
    else {
        panic!("get_channel_page")
    };
    assert_eq!(page.summary.version, 2);
    assert_eq!(page.markdown, "Hoy");
    daemon.stop().await;
}

/// #353 y #352 de extremo a extremo: el bot lanza una orden en segundo plano y le despierta su
/// final con el código de salida; en el turno de una rutina, `routine_done` la da por
/// terminada sin cortar el turno.
#[tokio::test]
async fn background_commands_and_routine_done_over_mcp() {
    let dir = TempDir::new("rutinas-orden");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let obrera = c.create_bot("Obrera", &["background", "worker"]).await;
    let args = json!({"cmd": "echo listo; exit 2", "instruction": "Cuenta cómo ha ido el build."});

    // Sin una regla `allow` de Bash, nada: en segundo plano no se pregunta (#341).
    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            channel: obrera.channel_id.unwrap().to_string(),
            text: format!("/tool command_background {args}"),
            attachments: vec![],
            mode: Default::default(),
            client_id: None,
            in_reply_to: None,
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    let text = c.wait_done(reply_id).await;
    assert!(text.contains("ninguna regla"), "{text}");
    let rule = |text: &str| {
        omabot_proto::PermissionRule::parse(omabot_proto::PermissionEffect::Allow, text).unwrap()
    };
    let r = c
        .request(Request::SetPermissionRules {
            bot_id: obrera.id,
            rules: vec![rule("Bash(echo listo; exit 2)")],
        })
        .await;
    assert!(matches!(r, Reply::PermissionRules { .. }), "{r:?}");

    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            channel: obrera.channel_id.unwrap().to_string(),
            text: format!("/tool command_background {args}"),
            attachments: vec![],
            mode: Default::default(),
            client_id: None,
            in_reply_to: None,
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    let text = c.wait_done(reply_id).await;
    assert!(text.contains("lanzada en segundo plano"), "{text}");
    let wait = uuid_after(&text, "(espera ");
    let run = wait_run(&mut c, wait, |_| true).await;
    assert_eq!(run.reason, RunReason::Event, "{run:?}");
    let notice = system_messages(&mut c, &obrera)
        .await
        .into_iter()
        .find(|t| t.contains("Cuenta cómo ha ido el build"))
        .expect("aviso de fin");
    assert!(notice.contains("código de salida 2"), "{notice}");
    assert!(notice.contains("listo"), "{notice}");

    // Sin la capacidad, nada.
    let otra = c.create_bot("Otra", &["worker"]).await;
    let Reply::MessageAccepted { reply_id, .. } = c
        .request(Request::SendMessage {
            channel: otra.channel_id.unwrap().to_string(),
            text: format!("/tool command_background {args}"),
            attachments: vec![],
            mode: Default::default(),
            client_id: None,
            in_reply_to: None,
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    let text = c.wait_done(reply_id).await;
    assert!(text.contains("no tiene la capacidad"), "{text}");

    // routine_done en el turno de una rutina.
    let spec = daily(
        &obrera,
        "Vigilar el PR",
        format!(
            "Mira si ya se fusionó.\n[fake] /tool routine_done {}",
            json!({"reason": "el PR ya está fusionado"})
        ),
    );
    let Reply::Routine { routine } = c.request(Request::CreateRoutine { routine: spec }).await
    else {
        panic!("create_routine")
    };
    let Reply::RoutineRun { .. } = c
        .request(Request::RunRoutineNow {
            id: routine.id,
            expected_updated_at_ms: None,
        })
        .await
    else {
        panic!("run_routine_now")
    };
    let run = wait_run(&mut c, routine.id, |_| true).await;
    assert_eq!(run.status, RoutineRunStatus::Ok, "{run:?}");
    assert!(
        run.note
            .as_deref()
            .is_some_and(|n| n.contains("da por terminada: el PR ya está fusionado")),
        "{run:?}"
    );
    let Reply::Routines { routines } = c
        .request(Request::ListRoutines {
            bot_id: Some(obrera.id),
        })
        .await
    else {
        panic!("list_routines")
    };
    let r = routines.iter().find(|r| r.id == routine.id).unwrap();
    assert!(!r.enabled && r.next_run_ms.is_none(), "{r:?}");
    daemon.stop().await;
}

/// #355 de extremo a extremo: un bot propone cambiar una rutina con `routine_propose`
/// (`routine`); la rutina no cambia hasta que la persona acepta, y la propuesta trae el diff.
#[tokio::test]
async fn bots_propose_changes_with_a_diff() {
    let dir = TempDir::new("rutinas-cambio");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let _coordi = make_coordinator(&mut c, &[]).await;
    let pixel = c.create_bot("Pixel", &[]).await;
    let Reply::Routine { routine } = c
        .request(Request::CreateRoutine {
            routine: daily(&pixel, "Triaje", "Revisa las issues.".into()),
        })
        .await
    else {
        panic!("create_routine")
    };
    let args = json!({
        "routine": routine.id,
        "instruction": "Revisa las issues y etiquétalas.",
        "cron": "0 10 * * *",
        "tz": "Europe/Madrid",
        "reason": "Mejor a las diez."
    });
    let text = c.say(&format!("/tool routine_propose {args}")).await;
    assert!(text.contains("Cambio propuesto"), "{text}");
    let id = uuid_after(&text, "Cambio propuesto ");
    let Reply::RoutineProposals { proposals } = c
        .request(Request::ListRoutineProposals { all: false })
        .await
    else {
        panic!("list_routine_proposals")
    };
    let p = proposals.iter().find(|p| p.id == id).unwrap();
    assert_eq!(p.replaces, Some(routine.id));
    let fields: Vec<&str> = p.changes.iter().map(|c| c.field.as_str()).collect();
    assert_eq!(fields, ["instruction", "trigger"]);
    let Reply::Routines { routines } = c.request(Request::ListRoutines { bot_id: None }).await
    else {
        panic!("list_routines")
    };
    assert_eq!(routines[0].instruction, "Revisa las issues.");
    let Reply::RoutineProposalAccepted {
        routine: changed, ..
    } = c.request(Request::AcceptRoutineProposal { id }).await
    else {
        panic!("accept")
    };
    assert_eq!(changed.id, routine.id);
    assert_eq!(changed.instruction, "Revisa las issues y etiquétalas.");
    daemon.stop().await;
}
