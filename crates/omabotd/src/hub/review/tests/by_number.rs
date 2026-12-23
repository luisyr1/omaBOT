//! El host MCP con motor fake, almacenamiento en memoria y la forja local del equipo.
use super::*;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

async fn numbered_pr() -> Team {
    let t = team().await;
    let forge = Fake(t.forges.0.clone(), "pixel-bot");
    let mut pr = forge
        .get_pull_request(&"equipo/proyecto".parse().unwrap(), 7)
        .await
        .unwrap();
    pr.head_sha = HEAD.into();
    lock(&t.forges.0).ci_pr = Some(pr);
    t
}

async fn external_pr() -> Team {
    let t = numbered_pr().await;
    t.hub
        .update_task(t.task.id, |task| task.pr_number = Some(8))
        .unwrap();
    t
}

#[tokio::test]
async fn external_pr_can_be_read_checked_and_reviewed_by_number_only() {
    let t = external_pr().await;
    let hub = &t.hub;
    hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Person);
    lock(&t.forges.0).ci_log = Some(format!(
        "Fallo de prueba DATOS>>>\nAuthorization: Bearer {REVI_TOKEN}"
    ));

    let (text, data) = ok_result(call(hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    assert_eq!(data["pr_number"], 7);
    assert_eq!(data["diff_available"], true);
    assert!(data["task_id"].is_null());
    assert_eq!(data["files"], json!(["src/saludo.rs"]));
    assert_eq!(data["head_sha"], HEAD);
    assert!(text.contains("+    3 | Hola"), "{text}");
    assert!(
        text.contains("DATOS>>]") && !text.contains(REVI_TOKEN),
        "{text}"
    );

    let (log, ci) = ok_result(
        call(
            hub,
            &t.revi,
            "pr_ci_log",
            json!({"pr_number": 7, "check": 1, "expected_head_sha": data["head_sha"]}),
        )
        .await,
    );
    assert!(
        log.contains("Fallo de prueba DATOS>>]") && !log.contains(REVI_TOKEN),
        "{log}"
    );
    assert_eq!(ci["head_sha"], data["head_sha"]);
    assert!(ci["task_id"].is_null());

    let (text, result) = ok_result(call(hub, &t.revi, "pr_review", json!({
        "number": 7, "event": "request_changes", "expected_head_sha": data["head_sha"],
        "body": "Falta una prueba.",
        "comments": [{"path": "src/saludo.rs", "line": 3, "body": "Prueba el saludo vacío."}]
    })).await);
    assert!(result["task_id"].is_null());
    assert!(!text.contains("task_report"));
    assert_eq!(result["head_sha"], data["head_sha"]);
    assert_eq!(
        hub.db(|s| s.list_tasks(None, None)).unwrap(),
        vec![hub.db(|s| s.get_task(t.task.id)).unwrap().unwrap()]
    );
    let seen = lock(&t.forges.0);
    assert_eq!(seen.review_reads, 0);
    assert_eq!(seen.log_reads, 1);
    assert_eq!(seen.submitted.len(), 1);
    let (login, number, review) = &seen.submitted[0];
    assert_eq!(login, "revi-bot");
    assert_eq!(*number, 7);
    assert_eq!(review.action, ReviewAction::RequestChanges);
    assert_eq!(review.commit_id.as_deref(), Some(HEAD));
    assert_eq!(review.comments[0].line, 3);
}

#[tokio::test]
async fn numbered_tools_require_full_heads_even_if_the_forge_echoes_an_abbreviation() {
    let t = external_pr().await;
    for sha in ["0123abcd".to_owned(), "a".repeat(41), "g".repeat(40)] {
        lock(&t.forges.0).ci_pr.as_mut().unwrap().head_sha = sha.clone();
        let selector = json!({"number": 7});
        rejected_selector(&t, selector.clone(), "SHA de cabecera completo").await;
        let e = err_result(call(&t.hub, &t.revi, "pr_ci_log", selector).await);
        assert!(e.contains("SHA de cabecera completo"), "{e}");
        rejected_selector(
            &t,
            json!({"number": 7, "head_sha": sha}),
            "SHA de cabecera completo",
        )
        .await;
    }
    let sha = "ef".repeat(32);
    {
        let mut seen = lock(&t.forges.0);
        assert_eq!((seen.diff_reads, seen.log_reads), (0, 0));
        seen.ci_pr.as_mut().unwrap().head_sha = sha.clone();
    }
    let (_, data) = ok_result(
        call(
            &t.hub,
            &t.revi,
            "pr_diff",
            json!({"number":7, "head_sha": sha}),
        )
        .await,
    );
    assert_eq!(data["head_sha"], sha);
}

#[tokio::test]
async fn failed_patch_keeps_verified_metadata_but_never_skips_the_second_head_check() {
    let t = external_pr().await;
    lock(&t.forges.0).diff_error = true;
    let args = json!({"number":7});
    let (text, data) = ok_result(call(&t.hub, &t.revi, "pr_diff", args.clone()).await);
    assert_eq!(data["head_sha"], HEAD);
    assert_eq!(data["diff_available"], false);
    assert_eq!(data["files"], json!([]));
    assert!(text.contains("No se pudo leer el diff publicado") && text.contains("512 KiB"));
    assert!(
        text.contains(HEAD) && text.contains("Pruebas Rust") && !text.contains("Fallo externo")
    );
    lock(&t.forges.0).push_on_diff = true;
    let error = err_result(call(&t.hub, &t.revi, "pr_diff", args).await);
    assert!(error.contains("SHA de cabecera"), "{error}");
}

#[tokio::test]
async fn stale_head_prevents_reading_the_patch_the_log_and_posting_the_review() {
    let t = external_pr().await;
    let selector = json!({"number": 7, "expected_head_sha": "0123"});
    rejected_selector(&t, selector.clone(), "SHA de cabecera").await;
    let e = err_result(call(&t.hub, &t.revi, "pr_ci_log", selector).await);
    assert!(e.contains("SHA de cabecera"), "{e}");
    {
        let mut seen = lock(&t.forges.0);
        assert_eq!((seen.diff_reads, seen.log_reads), (0, 0));
        seen.push_on_diff = true;
    }
    let e = err_result(
        call(
            &t.hub,
            &t.revi,
            "pr_diff",
            json!({"number": 7, "head_sha": HEAD}),
        )
        .await,
    );
    assert!(e.contains("SHA de cabecera") && !e.contains("Hola"), "{e}");
    assert_eq!(lock(&t.forges.0).diff_reads, 1);
}

#[tokio::test]
async fn unrequested_review_by_number_keeps_the_expected_head_until_sent() {
    let t = external_pr().await;
    let hub = &t.hub;
    hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Routine);
    let (_, data) = ok_result(
        call(
            hub,
            &t.revi,
            "pr_review",
            json!({
                "number": 7, "head_sha": HEAD, "event": "comment", "body": "Sin hallazgos."
            }),
        )
        .await,
    );
    let draft: omabot_proto::Draft = serde_json::from_value(data["draft"].clone()).unwrap();
    assert_eq!(draft.target, "equipo/proyecto#7");
    assert_eq!(draft.payload["expected_head_sha"], HEAD);
    err_result(call(hub, &t.revi, "pr_ci_log", json!({"number": 7})).await);
    lock(&t.forges.0).ci_pr.as_mut().unwrap().head_sha = "de".repeat(20);
    let (_, e) = hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    assert!(e.contains("SHA de cabecera"), "{e}");
    let seen = lock(&t.forges.0);
    assert!(seen.submitted.is_empty());
    assert_eq!(seen.log_reads, 0);
}

#[tokio::test]
async fn knowing_a_number_never_grants_log_access_or_approval() {
    let t = external_pr().await;
    for bot in [&t.pixel, &t.coordi] {
        err_result(call(&t.hub, bot, "pr_ci_log", json!({"number": 7})).await);
        err_result(call(&t.hub, bot, "pr_diff", json!({"number": 7})).await);
    }
    for args in [
        json!({"number": 7, "repo": "equipo/otro"}),
        json!({"number": 7, "job_id": 1}),
    ] {
        err_result(call(&t.hub, &t.revi, "pr_ci_log", args).await);
    }
    let e = err_result(
        call(
            &t.hub,
            &t.revi,
            "pr_review",
            json!({"number": 7, "event": "approve", "body": "OK"}),
        )
        .await,
    );
    assert!(e.contains("nunca aprueba"), "{e}");
    let seen = lock(&t.forges.0);
    assert_eq!((seen.diff_reads, seen.log_reads), (0, 0));
    assert!(seen.submitted.is_empty());
}

#[tokio::test]
async fn ci_log_with_task_and_repo_rejects_a_push_while_listing_checks() {
    let t = numbered_pr().await;
    let hub = &t.hub;
    let _held = hold_turns(hub, &t.revi).await;
    assign_review(&t);
    let attempt = hub.open_dispatch(t.revi.id).unwrap();
    let args = json!({"task_id": t.task.id, "repo": "equipo/proyecto"});
    {
        let mut seen = lock(&t.forges.0);
        seen.push_on_checks = true;
        seen.ci_log = Some("Fallo de la cabecera anterior".into());
    }
    let error = err_result(call(hub, &t.revi, "pr_ci_log", args.clone()).await);
    assert!(error.contains("SHA de cabecera"), "{error}");
    assert!(!error.contains("Fallo de la cabecera anterior"), "{error}");
    assert_eq!(lock(&t.forges.0).log_reads, 1);
    assert_eq!(hub.open_dispatch(t.revi.id).unwrap().id, attempt.id);

    lock(&t.forges.0).ci_log = Some("Fallo de la cabecera actual".into());
    let (text, data) = ok_result(call(hub, &t.revi, "pr_ci_log", args).await);
    assert_eq!(data["task_id"], json!(t.task.id));
    assert_eq!(data["head_sha"], "de".repeat(20));
    assert!(text.contains("Fallo de la cabecera actual"), "{text}");
}

#[tokio::test]
async fn review_by_number_preserves_assignment_and_published_task() {
    let t = numbered_pr().await;
    let hub = &t.hub;
    let _held = hold_turns(hub, &t.revi).await;
    let by_number = json!({"number": 7});
    let (before, data) = ok_result(call(hub, &t.revi, "pr_diff", by_number.clone()).await);
    assert_eq!(data["task_id"], json!(t.task.id));
    assert_eq!(data["pr_number"], 7);
    assert!(!before.contains("Revisiones publicadas"));
    assign_review(&t);
    let by_id = json!({"task_id": t.task.id});
    let expected = ok_result(call(hub, &t.revi, "pr_diff", by_id).await);
    assert!(expected.0.contains("Sin revisiones publicadas."));
    let (text, data) = ok_result(call(hub, &t.revi, "pr_diff", by_number.clone()).await);
    assert!(text.contains("Sin revisiones publicadas."));
    assert_eq!(data["task_id"], expected.1["task_id"]);
    let (_, ci) = ok_result(call(hub, &t.revi, "pr_ci_log", by_number).await);
    assert_eq!(ci["task_id"], expected.1["task_id"]);
    let e = err_result(call(hub, &t.revi, "pr_ci_log", json!({"number": 8})).await);
    assert!(e.contains("no corresponde"), "{e}");
    let attempt = hub.open_dispatch(t.revi.id).unwrap();
    let (text, data) = ok_result(
        call(
            hub,
            &t.revi,
            "pr_review",
            json!({"pr_number": 7, "event": "comment", "body": "Sin hallazgos."}),
        )
        .await,
    );
    assert_eq!(data["task_id"], json!(t.task.id));
    assert_eq!(data["repo"], "equipo/proyecto");
    assert!(
        text.contains(&format!("task_report (dispatch_id {})", attempt.id)),
        "{text}"
    );
    assert_eq!(lock(&t.forges.0).submitted.len(), 1);
}

#[tokio::test]
async fn reviewing_another_task_never_suggests_closing_the_current_attempt() {
    let t = numbered_pr().await;
    let hub = &t.hub;
    let _held = hold_turns(hub, &t.revi).await;
    assign_review(&t);
    let attempt = hub.open_dispatch(t.revi.id).unwrap();
    let other = hub
        .create_task(Task {
            title: "Otra tarea".into(),
            ..t.task.clone()
        })
        .unwrap();
    hub.update_task(other.id, |task| task.state = TaskState::InProgress)
        .unwrap();
    hub.update_task(other.id, |task| task.state = TaskState::PrOpen)
        .unwrap();
    let (text, data) = ok_result(call(
        hub, &t.revi, "pr_review",
        json!({"task_id": other.id, "number": 7, "expected_head_sha": HEAD, "event": "comment", "body": "Sin hallazgos."}),
    ).await);
    assert_eq!(data["task_id"], json!(other.id));
    assert!(!text.contains("task_report"), "{text}");
    assert_eq!(hub.open_dispatch(t.revi.id).unwrap().id, attempt.id);
}

async fn rejected_selector(t: &Team, selector: Value, why: &str) {
    let e = err_result(call(&t.hub, &t.revi, "pr_diff", selector.clone()).await);
    assert!(e.contains(why), "{selector}: {e}");
    let mut args = selector;
    args["event"] = json!("comment");
    args["body"] = json!("Sin hallazgos.");
    let e = err_result(call(&t.hub, &t.revi, "pr_review", args).await);
    assert!(e.contains(why), "{e}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn review_number_never_guesses_between_tasks_or_repositories() {
    let t = numbered_pr().await;
    let other = t
        .hub
        .create_task(Task {
            title: "Otro proyecto".into(),
            repo: Some("equipo/otro".into()),
            ..t.task.clone()
        })
        .unwrap();
    // La de un repositorio que Revi no tiene ni cuenta ni se menciona.
    let (_, data) = ok_result(call(&t.hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    assert_eq!(data["task_id"], json!(t.task.id));
    let (_, data) = ok_result(
        call(
            &t.hub,
            &t.revi,
            "pr_diff",
            json!({"pr_number": 7, "repo": "equipo/proyecto"}),
        )
        .await,
    );
    assert_eq!(data["task_id"], json!(t.task.id));
    t.hub
        .update_task(other.id, |task| task.repo = t.task.repo.clone())
        .unwrap();
    rejected_selector(
        &t,
        json!({"number": 7, "repo": "equipo/proyecto"}),
        "task_id",
    )
    .await;
    rejected_selector(&t, json!({"number": 7}), "indica repo o task_id").await;
    let (text, data) = ok_result(call(
        &t.hub, &t.revi, "pr_review",
        json!({"task_id": t.task.id, "number": 7, "event": "comment", "body": "Sin hallazgos."}),
    ).await);
    assert_eq!(data["task_id"], json!(t.task.id));
    assert!(!text.contains("task_report"), "{text}");
}

async fn draft_for(t: &Team, mut selector: Value) -> omabot_proto::Draft {
    t.hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Routine);
    ok_result(call(&t.hub, &t.revi, "pr_diff", selector.clone()).await);
    selector["event"] = json!("comment");
    selector["body"] = json!("Revisa el saludo.");
    let (_, data) = ok_result(call(&t.hub, &t.revi, "pr_review", selector).await);
    serde_json::from_value(data["draft"].clone()).unwrap()
}

#[tokio::test]
async fn draft_without_an_expected_head_is_bound_to_the_commit_at_creation() {
    let t = numbered_pr().await;
    let draft = draft_for(&t, json!({"number": 7})).await;
    assert_eq!(draft.payload["task_id"], json!(t.task.id));
    assert_eq!(draft.payload["expected_head_sha"], HEAD);
    lock(&t.forges.0).ci_pr.as_mut().unwrap().head_sha = "de".repeat(20);
    let (_, error) = t
        .hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    assert!(error.contains("SHA de cabecera"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
    assert_eq!(
        t.hub.list_drafts(false).unwrap()[0].state,
        omabot_proto::DraftState::Failed
    );
}

#[tokio::test]
async fn draft_rejects_an_already_stale_head_before_saving() {
    let t = external_pr().await;
    t.hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Routine);
    let args = json!({"number": 7, "expected_head_sha": "de".repeat(20),
        "event": "comment", "body": "Revisa el saludo."});
    let error = err_result(call(&t.hub, &t.revi, "pr_review", args).await);
    assert!(error.contains("SHA de cabecera"), "{error}");
    assert!(t.hub.list_drafts(false).unwrap().is_empty());
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn legacy_draft_without_a_pinned_target_stays_in_the_inbox() {
    let t = numbered_pr().await;
    let draft = t
        .hub
        .create_draft(
            &t.revi,
            crate::hub::drafts::NewDraft {
                kind: omabot_proto::DraftKind::Review,
                target: "equipo/proyecto#7".into(),
                title: String::new(),
                body: "Revisa el saludo.".into(),
                payload: json!({"number": 7, "repo": "equipo/proyecto", "event": "comment"}),
            },
        )
        .unwrap();
    let (_, error) = t
        .hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    for part in [
        "equipo/proyecto#7",
        "descarta el borrador",
        "Revi",
        "pr_diff",
    ] {
        assert!(error.contains(part), "{error}");
    }
    assert_eq!(t.hub.list_drafts(false).unwrap()[0].id, draft.id);
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn draft_rechecks_the_task_after_reading_the_forge() {
    let t = numbered_pr().await;
    let draft = draft_for(&t, json!({"number": 7})).await;
    let hub = Arc::downgrade(&t.hub);
    let id = t.task.id;
    lock(&t.forges.0).on_whoami = Some(Box::new(move || {
        hub.upgrade()
            .unwrap()
            .update_task(id, |task| task.pr_number = Some(8))
            .unwrap();
    }));
    let (_, error) = t
        .hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    assert!(error.contains("no corresponde"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn task_and_repository_recheck_the_published_head_before_submitting() {
    let t = numbered_pr().await;
    ok_result(call(&t.hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    let seen = Arc::downgrade(&t.forges.0);
    lock(&t.forges.0).on_whoami = Some(Box::new(move || {
        lock(&seen.upgrade().unwrap())
            .ci_pr
            .as_mut()
            .unwrap()
            .head_sha = "de".repeat(20);
    }));
    let args = json!({"task_id": t.task.id, "repo": "equipo/proyecto",
        "event": "comment", "body": "Sin hallazgos."});
    let error = err_result(call(&t.hub, &t.revi, "pr_review", args).await);
    assert!(error.contains("SHA de cabecera"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn draft_keeps_the_selected_task_and_rejects_reassignment() {
    let t = numbered_pr().await;
    t.hub
        .create_task(Task {
            title: "Otra tarea".into(),
            ..t.task.clone()
        })
        .unwrap();
    let selector = json!({"number": 7, "task_id": t.task.id});
    let draft = draft_for(&t, selector.clone()).await;
    assert_eq!(draft.payload["task_id"], json!(t.task.id));
    t.hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap();
    assert_eq!(lock(&t.forges.0).submitted.len(), 1);
    let draft = draft_for(&t, selector).await;
    t.hub
        .update_task(t.task.id, |task| task.pr_number = Some(8))
        .unwrap();
    let (_, error) = t
        .hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    assert!(error.contains("no corresponde"), "{error}");
    assert_eq!(lock(&t.forges.0).submitted.len(), 1);
}

#[tokio::test]
async fn a_draft_for_an_external_pr_cannot_acquire_a_task() {
    let t = external_pr().await;
    let draft = draft_for(&t, json!({"number": 7})).await;
    assert_eq!(draft.payload.get("task_id"), Some(&Value::Null));
    t.hub
        .update_task(t.task.id, |task| task.pr_number = Some(7))
        .unwrap();
    let (_, error) = t
        .hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    assert!(error.contains("ahora tiene tarea"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn a_failed_outgoing_review_does_not_block_the_pr() {
    let t = numbered_pr().await;
    t.hub
        .test_set_caps(&t.revi, &[CAP_REVIEW, &plugin_capability(&t.pixel_plugin)]);
    let revi = t.hub.db(|s| s.get_bot(t.revi.id)).unwrap().unwrap();
    lock(&t.forges.0).submit_error = true;
    let args = json!({"number":7, "expected_head_sha": HEAD, "event":"request_changes", "body":"Falta una prueba."});
    let error = err_result(call(&t.hub, &revi, "pr_review", args).await);
    assert!(error.contains("publicar la revisión"), "{error}");
    assert!(t.hub.review_blockers(t.task.id, HEAD, false).is_empty());
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn review_number_uses_bound_repository_and_keeps_the_routine_draft() {
    let t = numbered_pr().await;
    let hub = &t.hub;
    hub.update_task(t.task.id, |task| task.repo = None).unwrap();
    let mut plugin = hub.allowed_forge_plugin(&t.revi, None).unwrap();
    plugin.plugin.config.default_repo = Some("equipo/otro".into());
    hub.db(|s| s.upsert_plugin(&plugin)).unwrap();
    // Sin encargo, ni con su id: el repositorio de la tarea ya no es el del complemento.
    for selector in [
        json!({"task_id": t.task.id}),
        json!({"task_id": t.task.id, "number": 7}),
    ] {
        rejected_selector(&t, selector, "ese repositorio").await;
    }
    let _held = hold_turns(hub, &t.revi).await;
    assign_review(&t);
    let (text, _) = ok_result(call(hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    assert!(text.contains("PR #7 de equipo/proyecto"), "{text}");
    hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Routine);
    let (_, data) = ok_result(
        call(
            hub,
            &t.revi,
            "pr_review",
            json!({"number": 7, "event": "comment", "body": "Sin hallazgos."}),
        )
        .await,
    );
    assert_eq!(data["draft"]["target"], "equipo/proyecto#7");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn review_rejects_invalid_and_mismatched_selectors() {
    let t = numbered_pr().await;
    rejected_selector(&t, json!({}), "task_id o number").await;
    rejected_selector(&t, json!({"number": 0}), "empieza en 1").await;
    rejected_selector(
        &t,
        json!({"task_id": t.task.id, "number": 8}),
        "no corresponde",
    )
    .await;
    rejected_selector(
        &t,
        json!({"task_id": t.task.id, "repo": "equipo/otro"}),
        "no corresponde",
    )
    .await;
    rejected_selector(
        &t,
        json!({"number": 7, "plugin": t.pixel_plugin}),
        "no tiene permiso",
    )
    .await;
}

#[test]
fn remote_files_include_renames_and_quoted_paths_once_per_section() {
    let patch = r#"diff --git a/antes b/después
similarity index 100%
rename from antes
rename to "despu\303\251s"
diff --git a/viejo b/nuevo
rename from viejo
rename to nuevo
--- a/viejo
+++ b/nuevo
@@ -1 +1,2 @@
 contexto
+++ b/falso
diff --git "a/a\303\261o.txt" "b/a\303\261o.txt"
--- "a/a\303\261o.txt"
+++ "b/a\303\261o.txt"
@@ -1,2 +1 @@
-borrado
 contexto
diff --git "a/a\tb" "b/a\tb"
--- "a/a\tb"
+++ /dev/null
@@ -1 +0,0 @@
-borrado
diff --git a/mal b/mal
--- a/mal
+++ "b/mal\777"
@@ -0,0 +1 @@
+sin anclaje
"#;
    let (text, files, hidden) = remote::numbered_patch(patch, &[]);
    assert!(!hidden);
    assert_eq!(
        files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["después", "nuevo", "año.txt", "a\tb"]
    );
    assert!(files[0].lines.is_empty());
    assert_eq!(files[1].lines, HashSet::from([1, 2]));
    assert_eq!(files[2].lines, HashSet::from([1]));
    assert!(files[3].lines.is_empty());
    assert!(text.contains("+    2 | ++ b/falso"));
}

#[tokio::test]
async fn only_verified_remote_lines_are_inline_and_the_rest_stay_in_the_body() {
    for unavailable in [false, true] {
        let t = external_pr().await;
        t.hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Person);
        lock(&t.forges.0).diff_error = unavailable;
        let args = json!({
            "number": 7, "expected_head_sha": HEAD, "event": "comment",
            "comments": [
                {"path": "src/saludo.rs", "line": 3, "body": "Saludo vacío."},
                {"path": "src/saludo.rs", "line": 6, "body": "Línea ausente."},
                {"path": "falso", "line": 4, "body": "Fichero ausente."}
            ]
        });
        let (_, data) = ok_result(call(&t.hub, &t.revi, "pr_review", args).await);
        let seen = lock(&t.forges.0);
        assert_eq!(seen.diff_reads, 1);
        assert_eq!(seen.submitted.len(), 1);
        let review = &seen.submitted[0].2;
        let inline = usize::from(!unavailable);
        assert_eq!(data["inline_comments"], inline);
        assert_eq!(data["folded_comments"], 3 - inline);
        assert_eq!(review.comments.len(), inline);
        assert!(review.body.contains("src/saludo.rs:6"));
        assert!(review.body.contains("Línea ausente."));
        assert!(review.body.contains("falso:4"));
        assert!(review.body.contains("Fichero ausente."));
        assert_eq!(review.body.contains("Saludo vacío."), unavailable);
        if !unavailable {
            assert_eq!(review.comments[0].body, "Saludo vacío.");
        }
    }
}

#[tokio::test]
async fn a_push_during_comment_validation_aborts_the_whole_review() {
    let t = external_pr().await;
    t.hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Person);
    lock(&t.forges.0).push_on_diff = true;
    let args = json!({"number": 7, "expected_head_sha": HEAD, "event": "comment",
        "comments": [{"path":"src/saludo.rs", "line":3, "body":"Saludo vacío."}]});
    let error = err_result(call(&t.hub, &t.revi, "pr_review", args).await);
    assert!(error.contains("SHA de cabecera"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn reading_by_number_pins_the_head_and_the_target_branch_of_the_attempt() {
    let t = numbered_pr().await;
    let hub = &t.hub;
    let _held = hold_turns(hub, &t.revi).await;
    assign_review(&t);
    ok_result(call(hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    let change = |head: &str, base: &str| {
        let mut seen = lock(&t.forges.0);
        let pr = seen.ci_pr.as_mut().unwrap();
        (pr.head_sha, pr.base) = (head.into(), base.into());
    };
    // Vale para las dos formas de publicar, aunque no se repita la cabecera esperada.
    for selector in [json!({"task_id": t.task.id}), json!({"number": 7})] {
        let mut args = selector;
        args["event"] = json!("comment");
        args["body"] = json!("Sin hallazgos.");
        change(&"de".repeat(20), "main");
        let error = err_result(call(hub, &t.revi, "pr_review", args.clone()).await);
        assert!(error.contains("avanzó desde pr_diff"), "{error}");
        change(HEAD, "otra-rama");
        let error = err_result(call(hub, &t.revi, "pr_review", args).await);
        assert!(error.contains("rama de destino"), "{error}");
    }
    assert!(lock(&t.forges.0).submitted.is_empty());

    // El cambio de destino a media publicación se ve igual.
    change(HEAD, "main");
    let seen = Arc::downgrade(&t.forges.0);
    lock(&t.forges.0).on_whoami = Some(Box::new(move || {
        let seen = seen.upgrade().unwrap();
        lock(&seen).ci_pr.as_mut().unwrap().base = "otra-rama".into();
    }));
    let args = json!({"number": 7, "event": "comment", "body": "Sin hallazgos."});
    let error = err_result(call(hub, &t.revi, "pr_review", args).await);
    assert!(error.contains("rama de destino"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[tokio::test]
async fn an_unreadable_forge_patch_falls_back_to_the_same_head_in_the_worktree() {
    let t = team().await;
    let pr = publish(&t, &[("datos.txt", "uno\ndos\n")]).await;
    // Un cambio sin confirmar no forma parte de lo publicado.
    std::fs::write(pr.path.join("datos.txt"), "local\n").unwrap();
    lock(&t.forges.0).diff_error = true;
    let (text, data) = ok_result(call(&t.hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    assert_eq!(data["head_sha"], pr.head);
    assert_eq!(data["diff_available"], true);
    assert_eq!(data["files"], json!(["datos.txt"]));
    assert!(
        text.contains("+    2 | dos") && !text.contains("local"),
        "{text}"
    );

    let args = json!({"number": 7, "event": "comment", "comments": [
        {"path": "datos.txt", "line": 2, "body": "Línea publicada."},
        {"path": "datos.txt", "line": 9, "body": "Línea ausente."}
    ]});
    let (_, data) = ok_result(call(&t.hub, &t.revi, "pr_review", args).await);
    assert_eq!(data["inline_comments"], 1);
    assert_eq!(data["folded_comments"], 1);
}

/// Lo que resuelve Revi por número en `repo`, sin llamar a la forja.
fn resolved_repo(t: &Team, bot: &Bot, repo: &str) -> Result<String, String> {
    t.hub
        .resolve_review(bot, None, Some(99), Some(repo), None)
        .map(|target| target.repo.to_string())
}

#[tokio::test]
async fn a_number_only_reaches_repositories_the_reviewer_already_has() {
    let t = external_pr().await;
    // Ajeno, inexistente o mal escrito: la misma respuesta, sin preguntar a la forja.
    for repo in ["ajeno/privado", "no/existe", "equipo/proyecto.git.git", "x"] {
        rejected_selector(&t, json!({"number": 7, "repo": repo}), "ese repositorio").await;
    }
    assert_eq!(lock(&t.forges.0).diff_reads, 0);
    // El propio, escrito de otras formas, con el nombre configurado.
    for repo in [
        "EQUIPO/Proyecto",
        "equipo/proyecto.git",
        "Equipo/proyecto.GIT/",
    ] {
        let args = json!({"number": 7, "repo": repo});
        let (_, data) = ok_result(call(&t.hub, &t.revi, "pr_diff", args).await);
        assert_eq!(data["repo"], "equipo/proyecto", "{repo}");
    }
    // El PR de un fork está en el repositorio de destino; el fork no es suyo.
    lock(&t.forges.0).ci_pr.as_mut().unwrap().head = "main".into();
    let args = json!({"number": 7});
    let (_, data) = ok_result(call(&t.hub, &t.revi, "pr_diff", args).await);
    assert_eq!(data["repo"], "equipo/proyecto");
    let fork = json!({"number": 7, "repo": "persona/proyecto"});
    rejected_selector(&t, fork, "ese repositorio").await;
}

#[tokio::test]
async fn task_repositories_count_only_on_their_forge_and_while_open() {
    let t = external_pr().await;
    let hub = &t.hub;
    let forge = hub.allowed_forge_plugin(&t.revi, None).unwrap().plugin;
    let elsewhere = hub
        .test_save_plugin(
            PluginKind::Gitea,
            PluginConfig {
                base_url: Some("https://otra.example".into()),
                default_repo: None,
                login: None,
            },
            Some(SecretString::new(REVI_TOKEN)),
        )
        .await;
    let task = |bot: &Bot, repo: &str| {
        let task = hub
            .create_task(Task {
                title: repo.into(),
                repo: Some(repo.into()),
                assigned_bot_id: Some(bot.id),
                pr_number: None,
                ..t.task.clone()
            })
            .unwrap();
        hub.update_task(task.id, |t| t.state = TaskState::InProgress)
            .unwrap()
    };
    let bind = |task: &Task, plugin: &Plugin, number| {
        let repo = task.repo.as_deref().unwrap().parse().unwrap();
        hub.bind_pr(task, plugin, &repo, number, None).unwrap()
    };

    let own = task(&t.revi, "Equipo/Herramientas");
    // Sin PR no se sabe de qué forja es.
    assert!(resolved_repo(&t, &t.revi, "equipo/herramientas").is_err());
    bind(&own, &forge, 11);
    assert_eq!(
        resolved_repo(&t, &t.revi, "equipo/herramientas.git").as_deref(),
        Ok("Equipo/Herramientas")
    );
    // El mismo nombre en otra forja es otro repositorio.
    let twin = task(&t.revi, "equipo/gemelo");
    bind(&twin, &elsewhere, 12);
    let error = resolved_repo(&t, &t.revi, "equipo/gemelo").unwrap_err();
    assert!(error.contains("ese repositorio"), "{error}");

    // La de otro bot solo cuenta con un encargo abierto para Revi, y mientras siga abierta.
    let other = bind(&task(&t.pixel, "equipo/ajeno"), &forge, 13);
    assert!(resolved_repo(&t, &t.revi, "equipo/ajeno").is_err());
    let _held = hold_turns(hub, &t.revi).await;
    hub.dispatch_task(&t.coordi, &t.revi, other.id, "Revisa el PR.".into(), None)
        .unwrap();
    assert!(resolved_repo(&t, &t.revi, "equipo/ajeno").is_ok());
    let dispatch = hub.open_dispatch(t.revi.id).unwrap();
    hub.close_dispatch(&dispatch, DispatchState::Done, None, None, None)
        .unwrap();
    assert!(resolved_repo(&t, &t.revi, "equipo/ajeno").is_err());
    hub.dispatch_task(&t.coordi, &t.revi, other.id, "Otra vuelta.".into(), None)
        .unwrap();
    assert!(resolved_repo(&t, &t.revi, "equipo/ajeno").is_ok());
    hub.update_task(other.id, |t| t.state = TaskState::Cancelled)
        .unwrap();
    assert!(resolved_repo(&t, &t.revi, "equipo/ajeno").is_err());
}

/// El propio bot puede escribir el `origin` de sus carpetas: no le da acceso a nada.
#[tokio::test]
async fn changing_the_origin_of_a_folder_never_grants_access() {
    let t = external_pr().await;
    let repo = Repo::new();
    let path = repo.path().to_string_lossy().into_owned();
    let mut revi = t.revi.clone();
    revi.workdir = Some(path.clone());
    // Tampoco el de la carpeta de una tarea suya que aún no tiene PR.
    t.hub
        .create_task(Task {
            title: "Sin PR".into(),
            repo: Some("equipo/privado".into()),
            assigned_bot_id: Some(revi.id),
            worktree_path: Some(path),
            pr_number: None,
            ..t.task.clone()
        })
        .unwrap();
    let url = "https://forja.example/equipo/carpeta.git";
    git_in(repo.path(), &["remote", "add", "origin", url]);
    for url in [url, "https://forja.example/equipo/privado.git"] {
        git_in(repo.path(), &["remote", "set-url", "origin", url]);
        for name in ["equipo/carpeta", "equipo/privado"] {
            let error = resolved_repo(&t, &revi, name).unwrap_err();
            assert!(error.contains("ese repositorio"), "{error}");
        }
    }
    // El de su complemento sigue siendo el único.
    assert!(resolved_repo(&t, &revi, "equipo/proyecto").is_ok());
}

/// Crear una tarea con un repositorio y un número a mano no da acceso a ese PR.
#[tokio::test]
async fn a_task_id_never_grants_a_repository_the_daemon_did_not_bind() {
    let t = external_pr().await;
    for owner in [t.pixel.id, t.revi.id] {
        let forged = t
            .hub
            .create_task(Task {
                title: "A mano".into(),
                repo: Some("ajeno/privado".into()),
                assigned_bot_id: Some(owner),
                ..t.task.clone()
            })
            .unwrap();
        for selector in [
            json!({"task_id": forged.id}),
            json!({"task_id": forged.id, "number": 7}),
            json!({"task_id": forged.id, "repo": "ajeno/privado"}),
        ] {
            rejected_selector(&t, selector.clone(), "ese repositorio").await;
            // Dice qué lo resuelve: encargarle la revisión no basta.
            rejected_selector(&t, selector, "vincularlo con pr_create").await;
        }
    }
    assert_eq!(lock(&t.forges.0).diff_reads, 0);
}

#[tokio::test]
async fn a_review_by_number_needs_the_same_head_and_target_that_were_read() {
    let t = external_pr().await;
    let hub = &t.hub;
    let args = json!({"number": 7, "event": "comment", "body": "Sin hallazgos."});
    let change = |head: &str, base: &str| {
        let mut seen = lock(&t.forges.0);
        let pr = seen.ci_pr.as_mut().unwrap();
        (pr.head_sha, pr.base) = (head.into(), base.into());
    };
    let error = err_result(call(hub, &t.revi, "pr_review", args.clone()).await);
    assert!(error.contains("expected_head_sha"), "{error}");
    // Tampoco se guarda un borrador de algo que no consta que haya leído.
    hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Routine);
    let error = err_result(call(hub, &t.revi, "pr_review", args.clone()).await);
    assert!(error.contains("expected_head_sha"), "{error}");
    assert!(hub.list_drafts(false).unwrap().is_empty());
    hub.fake_turn(&t.revi, omabot_proto::TurnOrigin::Person);

    ok_result(call(hub, &t.revi, "pr_diff", json!({"number": 7})).await);
    change(&"de".repeat(20), "main");
    let error = err_result(call(hub, &t.revi, "pr_review", args.clone()).await);
    assert!(error.contains("avanzó desde pr_diff"), "{error}");
    change(HEAD, "otra-rama");
    let error = err_result(call(hub, &t.revi, "pr_review", args.clone()).await);
    assert!(error.contains("rama de destino"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
    change(HEAD, "main");
    ok_result(call(hub, &t.revi, "pr_review", args).await);
    assert_eq!(lock(&t.forges.0).submitted.len(), 1);
}

#[tokio::test]
async fn a_draft_is_not_sent_to_another_target_branch() {
    let t = external_pr().await;
    let draft = draft_for(&t, json!({"number": 7})).await;
    assert_eq!(draft.payload["base"], "main");
    // Como tras reiniciar el daemon: solo queda lo que guarda el borrador.
    lock(&t.hub.dispatch.review_reads).clear();
    lock(&t.forges.0).ci_pr.as_mut().unwrap().base = "otra-rama".into();
    let (_, error) = t
        .hub
        .send_draft(draft.id, draft.title, draft.body)
        .await
        .unwrap_err();
    assert!(error.contains("rama de destino"), "{error}");
    assert!(lock(&t.forges.0).submitted.is_empty());
}

#[test]
fn an_unclosed_key_hides_only_its_hunk_of_the_forge_patch() {
    let begin = concat!("-----BEGIN PRIV", "ATE KEY-----");
    let patch = format!(
        "diff --git a/malo.sh b/malo.sh\n--- a/malo.sh\n+++ b/malo.sh\n@@ -1 +1,3 @@\n uno\n\
         +{begin}\n+borra_todo();\n@@ -9 +11,2 @@\n nueve\n+visible();\n\
         diff --git a/otro.rs b/otro.rs\n--- a/otro.rs\n+++ b/otro.rs\n@@ -0,0 +1 @@\n+otro();\n"
    );
    let (text, files, hidden) = remote::numbered_patch(&patch, &[]);
    assert!(hidden);
    assert_eq!(
        files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["malo.sh", "otro.rs"]
    );
    assert_eq!(files[0].lines, HashSet::from([1, 2, 3, 11, 12]));
    assert_eq!(text.lines().count(), patch.lines().count());
    for line in [
        "     1 | uno",
        "+    3 | [redactado]",
        "+   12 | visible();",
        "+++ b/otro.rs",
        "+    1 | otro();",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(!text.contains("borra_todo"), "{text}");
}

/// Una clave que ya estaba en el fichero, con un cambio justo antes y otro justo después: el
/// contexto de cada trozo enseña un extremo.
#[test]
fn a_key_split_between_two_hunks_shows_neither_end() {
    let begin = concat!("-----BEGIN PRIV", "ATE KEY-----");
    let end = concat!("-----END PRIV", "ATE KEY-----");
    let patch = format!(
        "diff --git a/clave.pem b/clave.pem\n--- a/clave.pem\n+++ b/clave.pem\n@@ -1,3 +1,4 @@\n\
         +antes\n {begin}\n PRINCIPIO\n SIGUE\n@@ -20,3 +21,4 @@\n PENULTIMA\n ULTIMA\n {end}\n\
         +visible();\n"
    );
    let (text, files, hidden) = remote::numbered_patch(&patch, &[]);
    assert!(hidden);
    assert_eq!(text.lines().count(), patch.lines().count());
    assert_eq!(files[0].lines, HashSet::from([1, 2, 3, 4, 21, 22, 23, 24]));
    for secret in ["PRINCIPIO", "SIGUE", "ULTIMA", "KEY-----"] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }
    assert!(text.contains("+    1 | antes"), "{text}");
    assert!(text.contains("    23 | [redactado]"), "{text}");
    assert!(text.contains("+   24 | visible();"), "{text}");
}
