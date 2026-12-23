//! PR listo y aprobación humana del merge ligada al SHA (#68, #82, #53), con la forja falsa:
//! el Coordinador recibe el aviso de PR listo y resume; la aprobación con una cabecera vieja o
//! con la CI en rojo se niega; con la cabecera actual en verde se fusiona en ese SHA; y los
//! bots no pueden aprobar.

mod support;

use std::time::Duration;

use omabot_forge::{
    Account, CheckCounts, CheckState, CiEvidence, CiStatus, Mergeability, Review, ReviewAction,
};
use omabot_proto::{
    Author, Bot, CAP_DEV, ErrorCode, Event, MergeOutcomeKind, MergeReadiness, MergeRequestState,
    MergeReviewAction, Message, Reply, Request, TaskId, TaskState,
};
use omabotd::NoticeTurns;
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon, make_coordinator, save_plugin, uuid_after};

const OLD: &str = "1111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "2222222bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

async fn wait_state(c: &mut Client, id: TaskId, state: TaskState) {
    c.wait_event(
        |e| matches!(e, Event::TaskUpdated { task } if task.id == id && task.state == state),
    )
    .await;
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
    message
}

async fn readiness(c: &mut Client, id: TaskId) -> MergeReadiness {
    match c.request(Request::MergeReadiness { task_id: id }).await {
        Reply::MergeReadiness { readiness } => *readiness,
        other => panic!("merge_readiness: {other:?}"),
    }
}

async fn approve(c: &mut Client, id: TaskId, sha: &str) -> Reply {
    c.request(Request::ApproveMerge {
        task_id: id,
        head_sha: sha.into(),
    })
    .await
}

fn conflict_with(r: &Reply, text: &str) {
    match r {
        Reply::Error {
            code: ErrorCode::Conflict,
            message,
            ..
        } => assert!(message.contains(text), "{message}"),
        other => panic!("se esperaba conflict: {other:?}"),
    }
}

/// #537: los datos de la tarjeta «PR listo» llegan si la forja los da, van ausentes si no, y ni
/// tumban `merge_readiness` al fallar ni cambian lo que hace falta para fusionar.
#[tokio::test]
async fn extra_data_informs_without_deciding() {
    let dir = TempDir::new("merge-info");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| cfg.pr_sync_interval = None);
    let mut c = Client::connect(&daemon.cfg).await;
    c.request(Request::Subscribe { after_seq: None }).await;
    let forge = save_plugin(&mut c, "Forja", None).await;
    let _coordi = make_coordinator(&mut c, &[&forge]).await;
    let _pixel = c.create_bot("Pixel", &[CAP_DEV, &forge]).await;
    let args = json!({"title": "Saludo", "repo": "equipo/proyecto", "issue_number": 2,
                      "assigned_bot": "Pixel"});
    let id = uuid_after(&c.say(&format!("/tool task_create {args}")).await, "Tarea ");
    {
        let mut f = forges.0.lock().unwrap();
        f.open_pr(301, "bot/saludo");
        f.set_head(301, NEW, CiStatus::Success);
    }
    for args in [
        json!({"task_id": id, "state": "in_progress"}),
        json!({"task_id": id, "state": "pr_open", "pr_number": 301}),
    ] {
        c.say(&format!("/tool task_update {args}")).await;
    }

    // Todo en verde sin omitidos ni protección visible: el PR sigue listo.
    let r = readiness(&mut c, id).await;
    assert!(r.ready, "{r:?}");
    assert_eq!((r.behind, r.behind_by), (None, None));
    assert_eq!((r.review_count, r.limitations), (Some(0), None));
    assert!(r.review.is_none());
    // La forja aún no sabe si hay conflictos: se dice, sin cambiar `conflicts`.
    assert_eq!((r.conflicts, r.conflicts_known), (false, Some(false)));

    // Completa: una revisión de la versión anterior no cuenta como de esta.
    {
        let mut f = forges.0.lock().unwrap();
        f.commits_behind = Some(2);
        let pr = f.pulls.get_mut(&301).unwrap();
        pr.body = Some("Saludo.\n\n## Limitaciones\n\n- Sin capturas.\n- Solo español.".into());
        pr.mergeability = Mergeability::Mergeable;
        f.reviews.insert(
            301,
            vec![Review {
                id: 1,
                action: ReviewAction::RequestChanges,
                author: Some(Account {
                    login: "revisor".into(),
                }),
                body: None,
                url: String::new(),
                commit_id: Some(OLD.into()),
            }],
        );
    }
    let r = readiness(&mut c, id).await;
    assert!(r.ready && !r.changes_requested, "{r:?}");
    assert_eq!(r.jobs.map(|j| (j.success, j.total)), Some((1, 1)));
    assert_eq!((r.conflicts, r.conflicts_known), (false, Some(true)));
    assert_eq!((r.behind, r.behind_by), (Some(true), Some(2)));
    assert_eq!((r.review_count, r.limitations), (Some(1), Some(2)));
    let review = r.review.unwrap();
    assert_eq!(review.author.as_deref(), Some("revisor"));
    assert_eq!(review.action, MergeReviewAction::RequestChanges);
    assert_eq!(
        (review.head_sha.as_deref(), review.current),
        (Some(OLD), Some(false))
    );

    // Falla la consulta de más: solo falta ese dato.
    let before = {
        let mut f = forges.0.lock().unwrap();
        f.compare_fails = true;
        f.compares
    };
    let r = readiness(&mut c, id).await;
    assert!(r.ready && r.jobs.is_some() && r.review.is_some(), "{r:?}");
    assert_eq!((r.behind, r.behind_by), (None, None));
    assert_eq!(forges.0.lock().unwrap().compares, before + 1);

    // El PR está listo manualmente y conserva el agregado verde. Sin esperar al sondeo,
    // tanto la tarjeta como la aprobación comprueban los controles del SHA solicitado.
    use CheckState::{Failure, Pending, Skipped, Success};
    let set_evidence = |required: Option<&[&str]>, states: &[(&str, CheckState)]| {
        let mut f = forges.0.lock().unwrap();
        f.required_ci = required.map(|names| names.iter().map(|name| (*name).into()).collect());
        f.ci_evidence.insert(
            NEW.into(),
            states
                .iter()
                .map(|(name, state)| CiEvidence {
                    name: (*name).into(),
                    state: *state,
                    started_at: None,
                    gitea_job: None,
                })
                .collect(),
        );
    };
    for (required, states, reason) in [
        (
            Some(&["Rust", "Imagen"][..]),
            &[("Rust", Success), ("Imagen", Skipped)][..],
            "no acredita controles",
        ),
        (
            Some(&[][..]),
            &[("Imagen", Skipped)][..],
            "no acredita controles",
        ),
        (Some(&[][..]), &[][..], "no acredita controles"),
        (
            Some(&[][..]),
            &[("Rust", Success), ("Imagen", Failure)][..],
            "no acredita controles",
        ),
        (
            Some(&[][..]),
            &[("Rust", Success), ("Imagen", Pending)][..],
            "no acredita controles",
        ),
        (
            None,
            &[("Rust", Success), ("Imagen", Skipped)][..],
            "no informa de la protección de la rama base",
        ),
    ] {
        set_evidence(required, states);
        let r = readiness(&mut c, id).await;
        assert!(
            !r.ready && r.blockers.iter().any(|b| b.contains(reason)),
            "{r:?}"
        );
        conflict_with(&approve(&mut c, id, NEW).await, reason);
    }
    set_evidence(Some(&["Rust"]), &[("Rust", Success), ("Imagen", Skipped)]);
    {
        let mut f = forges.0.lock().unwrap();
        let evidence = f.ci_evidence.remove(NEW).unwrap();
        f.ci_evidence.insert(OLD.into(), evidence);
    }
    assert!(!readiness(&mut c, id).await.ready);
    conflict_with(&approve(&mut c, id, NEW).await, "falta evidencia completa");

    set_evidence(Some(&["Rust"]), &[("Rust", Success), ("Imagen", Skipped)]);
    {
        let mut f = forges.0.lock().unwrap();
        f.ci_evidence_fails = true;
    }
    let r = readiness(&mut c, id).await;
    let unavailable = "no se pudieron consultar los controles de la cabecera";
    assert!(!r.ready && r.blockers.iter().any(|b| b.contains(unavailable)));
    conflict_with(&approve(&mut c, id, NEW).await, unavailable);
    assert!(forges.0.lock().unwrap().merged.is_empty());

    // Un verde agregado no oculta un pendiente con el mismo nombre que un omitido.
    forges.0.lock().unwrap().ci_evidence_fails = false;
    set_evidence(
        Some(&["Rust"]),
        &[("Rust", Success), ("Imagen", Skipped), ("Imagen", Pending)],
    );
    assert!(!readiness(&mut c, id).await.ready);
    conflict_with(&approve(&mut c, id, NEW).await, "no acredita controles");
    // Un omitido opcional no permite pasar por alto el agregado.
    let set_summary = |status| {
        forges.0.lock().unwrap().set_head(301, NEW, status);
    };
    set_evidence(Some(&["Rust"]), &[("Rust", Success), ("Imagen", Skipped)]);
    for status in [CiStatus::Failure, CiStatus::Pending, CiStatus::Unknown] {
        set_summary(status);
        assert!(!readiness(&mut c, id).await.ready);
        conflict_with(
            &approve(&mut c, id, NEW).await,
            "el estado agregado no está en verde",
        );
    }
    // Sin CI (#1646) la regla es la misma, pero se dice qué pasa y cómo seguir.
    set_summary(CiStatus::NoChecks);
    let r = readiness(&mut c, id).await;
    assert!(!r.ready && r.ci == omabot_proto::MergeCi::NoChecks);
    let [why] = &r.blockers[..] else {
        panic!("un solo motivo: {:?}", r.blockers);
    };
    assert!(why.contains("no tiene CI") && why.contains("fusiónalo tú en la forja"));
    conflict_with(&approve(&mut c, id, NEW).await, "no tiene CI");
    set_summary(CiStatus::Success);
    set_evidence(Some(&["Rust"]), &[("Rust", Success), ("Imagen", Skipped)]);
    let set_counts = |checks| {
        forges.0.lock().unwrap().pulls.get_mut(&301).unwrap().checks = checks;
    };
    let green_counts = |n| CheckCounts {
        total: n,
        success: n,
        pending: 0,
        failure: 0,
    };
    for checks in [None, Some(green_counts(2))] {
        set_counts(checks);
        let r = readiness(&mut c, id).await;
        assert!(!r.ready && r.blockers.iter().any(|b| b.contains("recuento")));
        conflict_with(&approve(&mut c, id, NEW).await, "recuento");
    }
    set_counts(Some(green_counts(1)));
    assert!(forges.0.lock().unwrap().merged.is_empty());
    let r = readiness(&mut c, id).await;
    assert!(r.ready && r.ci == omabot_proto::MergeCi::Success, "{r:?}");
    // Aprobar no mira los datos informativos: no se niega por ir por detrás.
    let compares = forges.0.lock().unwrap().compares;
    assert!(matches!(
        approve(&mut c, id, NEW).await,
        Reply::MergeApproved { .. }
    ));
    assert_eq!(forges.0.lock().unwrap().compares, compares);
    assert_eq!(forges.0.lock().unwrap().merged, vec![(301, NEW.to_owned())]);
    daemon.stop().await;
}

#[tokio::test]
async fn ready_pr_is_summarized_and_merged_only_at_the_approved_head() {
    let dir = TempDir::new("merge");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.pr_sync_interval = Some(Duration::from_millis(100));
        cfg.notice_turns = NoticeTurns::Coordinator;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let forge = save_plugin(&mut c, "Forja", None).await;
    let coordi = make_coordinator(&mut c, &[&forge]).await;
    let _pixel = c.create_bot("Pixel", &[CAP_DEV, &forge]).await;

    // Tarea de Pixel con el PR #301, todavía con la CI en curso.
    let args = json!({"title": "Saludo", "repo": "equipo/proyecto", "issue_number": 2,
                      "assigned_bot": "Pixel"});
    let id = uuid_after(&c.say(&format!("/tool task_create {args}")).await, "Tarea ");
    {
        let mut f = forges.0.lock().unwrap();
        f.open_pr(301, "bot/saludo");
        f.set_head(301, OLD, CiStatus::Pending);
    }
    c.say(&format!(
        "/tool task_update {}",
        json!({"task_id": id, "state": "in_progress"})
    ))
    .await;
    let args = json!({"task_id": id, "state": "pr_open", "pr_number": 301});
    assert!(
        c.say(&format!("/tool task_update {args}"))
            .await
            .contains("PR abierto")
    );

    // Sin la CI en verde no está listo y no se puede aprobar.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = readiness(&mut c, id).await;
    assert!(!r.ready && r.request.is_none(), "{r:?}");
    assert_eq!(r.head_sha, OLD);
    conflict_with(
        &approve(&mut c, id, OLD).await,
        "la CI de la cabecera está en curso",
    );

    // CI en verde: awaiting_merge y aviso al Coordinador con enlace y SHA corto.
    forges
        .0
        .lock()
        .unwrap()
        .set_head(301, OLD, CiStatus::Success);
    wait_state(&mut c, id, TaskState::AwaitingMerge).await;
    let notice = wait_notice(&mut c, &coordi, "está listo para fusionar").await;
    assert_eq!(notice.author, Author::System);
    assert!(
        notice
            .text
            .contains("https://forja.example/equipo/proyecto/pulls/301")
    );
    assert!(notice.text.contains("1111111") && notice.text.contains("omabot merge"));
    // El Coordinador responde (su resumen) y queda enlazado a la solicitud.
    let summary = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let r = readiness(&mut c, id).await;
            if let Some(s) = r.request.as_ref().and_then(|q| q.summary.clone()) {
                assert!(r.ready);
                let q = r.request.unwrap();
                assert_eq!(
                    (q.head_sha.as_str(), q.state),
                    (OLD, MergeRequestState::Open)
                );
                break s;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("el Coordinador debía resumir el PR");
    assert!(!summary.is_empty());

    // Llega un commit nuevo: la solicitud se invalida y la aprobación de la vieja se niega.
    forges
        .0
        .lock()
        .unwrap()
        .set_head(301, NEW, CiStatus::Pending);
    wait_state(&mut c, id, TaskState::InReview).await;
    let notice = wait_notice(&mut c, &coordi, "ya no está listo para fusionar").await;
    assert!(
        notice.text.contains("commit nuevo (2222222)"),
        "{}",
        notice.text
    );
    conflict_with(&approve(&mut c, id, OLD).await, "ha cambiado");
    let r = readiness(&mut c, id).await;
    assert_eq!(
        r.request.as_ref().map(|q| q.state),
        Some(MergeRequestState::Invalidated)
    );

    // CI en rojo sobre la nueva: también se niega.
    forges
        .0
        .lock()
        .unwrap()
        .set_head(301, NEW, CiStatus::Failure);
    tokio::time::sleep(Duration::from_millis(300)).await;
    conflict_with(&approve(&mut c, id, NEW).await, "en rojo");
    assert!(
        forges.0.lock().unwrap().merged.is_empty(),
        "nada fusionado aún"
    );

    // Los bots no pueden: ni presentándose como el puente MCP ni sin presentarse, ni con una
    // herramienta.
    let mut bot_conn = Client::connect_as(&daemon.cfg, Some("omabotd-mcp")).await;
    assert!(matches!(
        approve(&mut bot_conn, id, NEW).await,
        Reply::Error {
            code: ErrorCode::Forbidden,
            ..
        }
    ));
    let mut anon = Client::connect_as(&daemon.cfg, None).await;
    assert!(matches!(
        approve(&mut anon, id, NEW).await,
        Reply::Error {
            code: ErrorCode::Forbidden,
            ..
        }
    ));
    for tool in ["approve_merge", "merge_pull_request", "pr_merge"] {
        let text = c
            .say(&format!("/tool {tool} {}", json!({"task_id": id})))
            .await;
        assert!(text.contains("desconocida"), "{tool}: {text}");
    }

    // Verde otra vez: nueva solicitud, aviso, y la persona aprueba con el SHA corto.
    forges
        .0
        .lock()
        .unwrap()
        .set_head(301, NEW, CiStatus::Success);
    wait_state(&mut c, id, TaskState::AwaitingMerge).await;
    wait_notice(&mut c, &coordi, "2222222").await;

    // El cliente de este fixture y el daemon corren en la misma imagen. Quitar se
    // deniega aunque el hello no sea MCP, sin cambiar la autorización de fusión.
    let dismiss = || Request::DismissAttention {
        key: format!("pr_ready:{id}:{NEW}"),
    };
    for conn in [&mut bot_conn, &mut anon, &mut c] {
        assert!(matches!(
            conn.request(dismiss()).await,
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
    }
    // Todos los controles en verde y ninguno omitido: no hace falta conocer la protección.
    assert!(forges.0.lock().unwrap().required_ci.is_none());
    let Reply::MergeApproved { approval } = approve(&mut c, id, "2222222").await else {
        panic!("approve_merge")
    };
    assert_eq!(approval.outcome, MergeOutcomeKind::Merged);
    assert_eq!(approval.head_sha, NEW);
    assert_eq!(approval.approved_by, "test-dev-loop");
    assert_eq!(forges.0.lock().unwrap().merged, vec![(301, NEW.to_owned())]);
    wait_state(&mut c, id, TaskState::Merged).await;
    wait_notice(&mut c, &coordi, "se ha fusionado").await;

    let Reply::Receipts { receipts, .. } = c
        .request(Request::ListReceipts {
            before: None,
            after: None,
            through: None,
        })
        .await
    else {
        panic!("faltan recibos de merge")
    };
    assert!(receipts.iter().any(|r| r.content.action == "fusion"
        && r.content.outcome == "merged"
        && r.content.actor == Some(omabot_proto::ReceiptActor::Human)
        && r.content.reference == Some(approval.id)));
    assert!(receipts.iter().any(|r| r.content.action == "aprobacion"
        && r.content.outcome == "denegada"
        && r.content.task_id == Some(id)));

    // Auditoría: el merge y los tres intentos negados, del más nuevo al más antiguo.
    let r = readiness(&mut c, id).await;
    let outcomes: Vec<_> = r
        .approvals
        .iter()
        .map(|a| (a.outcome, a.head_sha.as_str()))
        .collect();
    assert_eq!(
        outcomes,
        vec![
            (MergeOutcomeKind::Merged, NEW),
            (MergeOutcomeKind::Refused, NEW),
            (MergeOutcomeKind::Refused, OLD),
            (MergeOutcomeKind::Refused, OLD),
        ]
    );
    assert_eq!(
        r.request.map(|q| q.state),
        Some(MergeRequestState::Approved)
    );
    // Ya fusionado: otra aprobación no vuelve a llamar a la forja.
    conflict_with(&approve(&mut c, id, NEW).await, "ya está");
    assert_eq!(forges.0.lock().unwrap().merges, 1);
    daemon.stop().await;
}
