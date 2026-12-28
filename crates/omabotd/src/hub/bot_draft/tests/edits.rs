use super::*;
use omabot_proto::{BotSpec, FallbackConfig, bot_draft::BotEdit};

struct Capture {
    answer: Option<String>,
    turn: Mutex<Option<Turn>>,
    started: tokio::sync::Notify,
}

impl Engine for Capture {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn tool_free(&self) -> bool {
        true
    }
    fn start(
        &self,
        turn: Turn,
    ) -> futures_util::future::BoxFuture<'_, Result<EngineStream, EngineError>> {
        *lock(&self.turn) = Some(turn);
        self.started.notify_one();
        Box::pin(async {
            let Some(text) = self.answer.clone() else {
                return std::future::pending().await;
            };
            let (tx, stream) = EngineStream::channel();
            let _ = tx
                .send(EngineEvent::Done {
                    text,
                    session_id: None,
                })
                .await;
            Ok(stream)
        })
    }
}

async fn capture(hub: &Hub, answer: Option<&str>) -> Arc<Capture> {
    let engine = Arc::new(Capture {
        answer: answer.map(String::from),
        turn: Mutex::default(),
        started: Default::default(),
    });
    *lock(&hub.bot_edit_engine) = Some(engine.clone());
    choose(hub, ENTRY).await;
    engine
}

#[tokio::test]
async fn credential_hint_stops_before_the_auxiliary_engine() {
    let hub = Hub::for_tests();
    let engine = capture(&hub, Some(r#"{"soul":"Breve."}"#)).await;
    let bot = hub.test_bot("Faro", &[]);
    for label in ["contraseña", "CONTRASENA", "Contraseña"] {
        let phrase = format!("Usa {label}: MARCADOR_FICTICIO");
        assert!(
            hub.draft_bot_edit(Uuid::now_v7(), bot.id, &phrase, ENTRY)
                .await
                .is_err()
        );
        assert!(lock(&engine.turn).is_none());
    }
}

#[tokio::test]
async fn short_known_secret_never_reaches_the_auxiliary_engine() {
    let hub = Hub::for_tests();
    let engine = capture(&hub, Some(r#"{"soul":"Breve."}"#)).await;
    let bot = hub.test_bot("Faro", &[]);
    hub.timeline.remember_secret("4827");
    hub.timeline.remember_secret("48 27");
    for phrase in ["Usa 4827 al resumir", "Usa 48\n27 al resumir"] {
        assert!(
            hub.draft_bot_edit(Uuid::now_v7(), bot.id, phrase, ENTRY)
                .await
                .is_err()
        );
    }
    assert!(lock(&engine.turn).is_none());
}

#[tokio::test]
async fn oversized_external_edit_never_becomes_a_partial_backup() {
    let hub = Hub::for_tests();
    let engine = capture(&hub, Some(r#"{"soul":"Breve."}"#)).await;
    let bot = hub.test_bot("Faro", &[]);
    let path = hub
        .identity
        .bot_dir(bot.id)
        .join(omabot_proto::BOT_FILE_AGENTS);
    let original = "x".repeat(omabot_proto::MAX_AGENTS_BYTES);
    let long = format!("{original}FINAL_FICTICIO");
    let ask = |id| hub.draft_bot_edit(id, bot.id, PHRASE, ENTRY);
    std::fs::write(&path, &long).unwrap();
    assert!(ask(Uuid::now_v7()).await.is_err());
    assert!(lock(&engine.turn).is_none());
    std::fs::write(&path, &original).unwrap();
    let id = Uuid::now_v7();
    let Reply::BotEditDraft { mut edit, .. } = ask(id).await.unwrap() else {
        panic!()
    };
    edit.instructions = Some("Texto corto".into());
    std::fs::write(&path, &long).unwrap();
    assert!(hub.propose_bot_edit(bot.id, id, *edit.clone()).is_err());
    std::fs::write(&path, &original).unwrap();
    let proposal = hub.propose_bot_edit(bot.id, id, *edit).unwrap();
    let versions = hub.dbx(|s| s.list_bot_versions(bot.id, 10)).unwrap();
    std::fs::write(&path, &long).unwrap();
    assert!(hub.decide_config(proposal.id, true).is_err());
    hub.reject_bot_proposal(proposal.id).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), long);
    assert_eq!(
        hub.dbx(|s| s.list_bot_versions(bot.id, 10)).unwrap(),
        versions
    );
}

#[tokio::test]
async fn failed_file_or_decision_keeps_permissions_and_texts_until_retry() {
    use omabot_store::{DB_FILE, Store};
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::for_tests_in(dir.path().into(), Store::open(dir.path()).unwrap());
    let db = rusqlite::Connection::open(dir.path().join(DB_FILE)).unwrap();
    capture(
        &hub,
        Some(r#"{"soul":"Breve.","instructions":"Resume.","add":["web"]}"#),
    )
    .await;
    let bot = hub.test_bot("Faro", &[]);
    let root = hub.identity.bot_dir(bot.id);
    let agents = root.join(omabot_proto::BOT_FILE_AGENTS);
    let soul = root.join(omabot_proto::BOT_FILE_SOUL);
    std::fs::write(&agents, "  Inicial.\n").unwrap();
    let original = std::fs::read(&soul).unwrap();
    for reject in [true, false] {
        let id = Uuid::now_v7();
        let Reply::BotEditDraft { edit, .. } =
            hub.draft_bot_edit(id, bot.id, PHRASE, ENTRY).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(edit.add, [CAP_WEB]);
        let p = hub.propose_bot_edit(bot.id, id, *edit).unwrap();
        let versions = hub.bot_versions(bot.id, None).unwrap();
        if reject {
            // Se puede leer, pero no se debe sustituir un enlace.
            let saved = root.join("original");
            std::fs::rename(&agents, &saved).unwrap();
            std::os::unix::fs::symlink(&saved, &agents).unwrap();
            assert!(hub.decide_config(p.id, true).is_err());
            assert!(agents.is_symlink());
            std::fs::rename(saved, &agents).unwrap();
        } else {
            db.execute_batch(
                "CREATE TRIGGER fail_decision BEFORE UPDATE ON bot_proposals
                BEGIN SELECT RAISE(ABORT, 'fallo simulado'); END;",
            )
            .unwrap();
            assert!(hub.decide_config(p.id, true).is_err());
            db.execute_batch("DROP TRIGGER fail_decision").unwrap();
        }
        assert_eq!(std::fs::read(&soul).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&agents).unwrap(), "  Inicial.\n");
        assert_eq!(hub.bot_versions(bot.id, None).unwrap(), versions);
        assert_eq!(hub.bot_proposals(false, Some(bot.id)).unwrap()[0].id, p.id);
        assert!(hub.active_bot(bot.id).unwrap().capabilities.is_empty());
        if reject {
            hub.reject_bot_proposal(p.id).unwrap();
            assert!(hub.active_bot(bot.id).unwrap().capabilities.is_empty());
        } else {
            let (_, updated) = hub.decide_config(p.id, true).unwrap();
            assert_eq!(updated.capabilities, [CAP_WEB]);
            assert!(
                std::fs::read_to_string(&agents)
                    .unwrap()
                    .contains("Resume.")
            );
            assert_eq!(
                hub.bot_versions(bot.id, None).unwrap().len(),
                versions.len() + 1
            );
        }
    }
}

#[tokio::test]
async fn edits_stay_local_until_confirmed_and_keep_independent_changes() {
    let hub = Hub::for_tests();
    let engine = capture(
        &hub,
        Some(
            r#"{"instructions":"Resume en tres puntos.","add":["web","dev"],"remove":["memory"]}"#,
        ),
    )
    .await;
    let long = "contenido privado ".repeat(600);
    let bot = hub
        .create_bot(BotSpec {
            instructions: Some(long.clone()),
            capabilities: vec![CAP_MEMORY.into()],
            ..BotSpec::new("Faro")
        })
        .unwrap();
    let id = Uuid::now_v7();
    let phrase = "Resume el documento de /privado/ejemplo";
    let Reply::BotEditDraft { edit, .. } =
        hub.draft_bot_edit(id, bot.id, phrase, ENTRY).await.unwrap()
    else {
        panic!()
    };
    let sent = lock(&engine.turn).take().unwrap();
    assert!(sent.read_only && sent.strict_text && sent.session_id.is_none());
    assert!(sent.mcp_servers.is_empty() && sent.attachments.is_empty());
    let payload = sent.prompt;
    assert!(!payload.contains("contenido privado") && !payload.contains("privado/ejemplo"));
    assert!(edit.instructions.as_ref().unwrap().starts_with(long.trim()));
    assert!(hub.bot_proposals(false, None).unwrap().is_empty());
    let mut chosen = BotEdit {
        instructions: edit.instructions.clone(),
        add: vec!["background".into()],
        ..Default::default()
    };
    assert!(hub.propose_bot_edit(bot.id, id, chosen.clone()).is_err());
    chosen.add = vec!["web".into()];
    assert!(
        hub.propose_bot_edit(Uuid::now_v7(), id, chosen.clone())
            .is_err()
    );
    let proposal = hub.propose_bot_edit(bot.id, id, chosen.clone()).unwrap();
    assert!(hub.propose_bot_edit(bot.id, id, chosen).is_err());
    assert!(proposal.from_phrase() && !proposal.reason.contains(phrase));
    assert!(
        hub.attention()
            .unwrap()
            .0
            .iter()
            .any(|i| i.source == "bot_edit" && i.bot_id == Some(bot.id))
    );
    assert!(hub.accept_bot_proposal(proposal.id).is_err());
    assert_eq!(
        hub.active_bot(bot.id).unwrap().capabilities,
        bot.capabilities
    );
    hub.update_bot(
        bot.id,
        BotSpec {
            soul: Some("Cambio independiente".into()),
            capabilities: vec![CAP_MEMORY.into(), CAP_WORKER.into()],
            ..BotSpec::from(&bot)
        },
    )
    .unwrap();
    let (accepted, updated) = hub.decide_config(proposal.id, true).unwrap();
    assert_eq!(updated.soul.as_deref(), Some("Cambio independiente"));
    assert_eq!(updated.capabilities, [CAP_MEMORY, CAP_WORKER, CAP_WEB]);
    assert_eq!(updated.instructions, edit.instructions);
    assert!(hub.dbx(|s| s.bot_permissions(bot.id)).unwrap().is_empty());
    assert_eq!(
        hub.bot_versions(bot.id, None).unwrap()[0].proposal_id,
        Some(accepted.id)
    );
    assert!(hub.reject_bot_proposal(accepted.id).is_err());
    assert!(hub.decide_config(accepted.id, true).is_err());
}

#[tokio::test]
async fn edits_recheck_snapshot_on_both_sides_of_review_and_reject_without_writes() {
    let hub = Hub::for_tests();
    capture(&hub, Some(r#"{"soul":"Sé breve."}"#)).await;
    let bot = hub.test_bot("Tilo", &[]);
    for (i, text) in ["Cambio durante el borrador", "Cambio durante la revisión"]
        .iter()
        .enumerate()
    {
        let id = Uuid::now_v7();
        let Reply::BotEditDraft { edit, .. } =
            hub.draft_bot_edit(id, bot.id, PHRASE, ENTRY).await.unwrap()
        else {
            panic!()
        };
        let change = || {
            hub.update_bot(
                bot.id,
                BotSpec {
                    soul: Some(text.to_string()),
                    ..BotSpec::from(&bot)
                },
            )
            .unwrap()
        };
        if i == 0 {
            change();
            assert_eq!(
                hub.propose_bot_edit(bot.id, id, *edit).unwrap_err().0,
                ErrorCode::Conflict
            );
            hub.cancel_bot_draft(id);
        } else {
            let p = hub.propose_bot_edit(bot.id, id, *edit).unwrap();
            change();
            assert_eq!(
                hub.decide_config(p.id, true).unwrap_err().0,
                ErrorCode::Conflict
            );
            let versions = hub.bot_versions(bot.id, None).unwrap();
            hub.reject_bot_proposal(p.id).unwrap();
            assert!(
                hub.draft_bot_edit(Uuid::now_v7(), bot.id, PHRASE, "otro")
                    .await
                    .is_err()
            );
            assert_eq!(versions, hub.bot_versions(bot.id, None).unwrap());
            assert!(hub.bot_proposals(false, None).unwrap().is_empty());
        }
        assert_eq!(hub.active_bot(bot.id).unwrap().soul.as_deref(), Some(*text));
    }
}

#[tokio::test]
async fn cancelled_and_superseded_edits_cannot_create_another_proposal() {
    let hub = Hub::for_tests();
    capture(&hub, Some(r#"{"soul":"Sé breve.","add":["web"]}"#)).await;
    let bot = hub.test_bot("Faro", &[]);
    let original = hub.bot_config(&bot).unwrap();
    let versions = hub.bot_versions(bot.id, None).unwrap();
    let ask = |id| hub.draft_bot_edit(id, bot.id, PHRASE, ENTRY);
    let cancelled = Uuid::now_v7();
    let first = Uuid::now_v7();
    let other = Uuid::now_v7();
    for id in [cancelled, first, other] {
        ask(id).await.unwrap();
    }
    let correction = || BotEdit {
        soul: Some("Responde en dos frases.".into()),
        ..Default::default()
    };
    hub.cancel_bot_draft(cancelled);
    assert_eq!(
        hub.propose_bot_edit(bot.id, cancelled, correction())
            .unwrap_err()
            .0,
        ErrorCode::Conflict
    );
    assert!(hub.bot_proposals(false, Some(bot.id)).unwrap().is_empty());
    let proposal = hub.propose_bot_edit(bot.id, first, correction()).unwrap();
    assert_eq!(proposal.changes.len(), 1);
    assert_eq!(proposal.changes[0].field, omabot_proto::ConfigField::Soul);
    assert_eq!(
        ask(Uuid::now_v7()).await.unwrap_err().0,
        ErrorCode::Conflict
    );
    hub.reject_bot_proposal(proposal.id).unwrap();
    assert_eq!(
        hub.propose_bot_edit(bot.id, other, correction())
            .unwrap_err()
            .0,
        ErrorCode::Conflict
    );
    assert_eq!(
        hub.bot_config(&hub.active_bot(bot.id).unwrap()).unwrap(),
        original
    );
    assert_eq!(hub.bot_versions(bot.id, None).unwrap(), versions);
    let fresh = Uuid::now_v7();
    ask(fresh).await.unwrap();
    let next = hub.propose_bot_edit(bot.id, fresh, correction()).unwrap();
    assert_ne!(next.id, proposal.id);
}

#[tokio::test]
async fn edits_refuse_hostile_answers_and_cancel_in_flight() {
    for answer in [
        r#"{"soul":"<script>hola</script>"}"#,
        r#"{"permissions":[]}"#,
        r#"{"add":["inventada"]}"#,
    ] {
        let hub = Hub::for_tests();
        capture(&hub, Some(answer)).await;
        let bot = hub.test_bot("Faro", &[]);
        assert!(
            hub.draft_bot_edit(Uuid::now_v7(), bot.id, PHRASE, ENTRY)
                .await
                .is_err()
        );
        assert!(lock(&hub.bot_edits).is_empty());
    }
    let hub = Hub::for_tests();
    let engine = capture(&hub, None).await;
    let bot = hub.test_bot("Faro", &[]);
    let id = Uuid::now_v7();
    let task = tokio::spawn({
        let hub = hub.clone();
        async move { hub.draft_bot_edit(id, bot.id, PHRASE, ENTRY).await }
    });
    tokio::time::timeout(Duration::from_secs(5), engine.started.notified())
        .await
        .unwrap();
    assert!(hub.config_lock.try_lock().is_ok());
    hub.cancel_bot_draft(id);
    assert!(task.await.unwrap().is_err());
    assert!(lock(&hub.bot_edits).is_empty());
}

#[tokio::test]
async fn edits_check_engine_and_model_together_and_quota_account() {
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Faro", &[]);
    let base = hub.bot_config(&bot).unwrap();
    let mut wanted = base.clone();
    wanted.engine = "codex".into();
    let mut changed = base.clone();
    changed.model = Some("otro".into());
    assert_eq!(
        hub.merge_bot_edit(&bot, &base, &wanted, &changed)
            .unwrap_err()
            .0,
        ErrorCode::Conflict
    );
    assert_eq!(
        hub.merge_bot_edit(&bot, &base, &wanted, &wanted).unwrap(),
        wanted
    );
    hub.dbx(|s| {
        s.set_bot_fallback(
            bot.id,
            &FallbackConfig {
                engines: vec!["codex-app".into()],
                quota_only: true,
                wait_for_reset: false,
            },
        )
    })
    .unwrap();
    assert!(hub.merge_bot_edit(&bot, &base, &wanted, &base).is_err());
}
