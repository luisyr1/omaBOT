use omabot_proto::{
    BOT_FILE_MEMORY, ErrorCode, MemoryOrigin, Reply, Request, SearchHit, SearchHitKind,
    SearchScope, snippet_text,
};

use crate::hub::Hub;

async fn search(hub: &Hub, query: &str, scope: SearchScope) -> Vec<SearchHit> {
    match hub
        .handle(Request::Search {
            query: query.into(),
            scope,
            limit: None,
            channel: None,
        })
        .await
        .0
    {
        Reply::SearchResults { hits, .. } => hits,
        other => panic!("esperaba SearchResults: {other:?}"),
    }
}

fn text(h: &SearchHit) -> String {
    snippet_text(&h.snippet, "[", "]")
}

#[tokio::test]
async fn search_messages_memory_and_jump_to_the_message() {
    let hub = Hub::for_tests();
    let lumi = hub.test_bot("Lumi", &[]);
    let dm = lumi.channel_id.unwrap();
    let id = hub.test_message(dm, "¿Qué decidimos sobre la migración del índice?");
    for i in 0..5 {
        hub.test_message(dm, &format!("relleno {i}"));
    }

    let hits = search(&hub, "migracion indice", SearchScope::All).await;
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].kind, SearchHitKind::Message);
    assert_eq!(hits[0].message_id, Some(id));
    assert_eq!(hits[0].channel_id, Some(dm));
    assert_eq!(
        text(&hits[0]),
        "¿Qué decidimos sobre la [migración] del [índice]?"
    );

    // Saltar al mensaje: él, los de antes (ninguno) y los de después.
    let Reply::Messages {
        channel_id,
        messages,
        ..
    } = hub
        .handle(Request::ListMessagesAround {
            message_id: id,
            before: Some(10),
        })
        .await
        .0
    else {
        panic!("esperaba Messages")
    };
    assert_eq!(channel_id, dm);
    assert_eq!(messages.len(), 6);
    assert_eq!(messages[0].id, id);

    // La memoria apuntada desde la app entra en el índice al momento…
    hub.add_memory(
        lumi.id,
        "Las migraciones, siempre con copia",
        MemoryOrigin::Person,
    )
    .unwrap();
    let hits = search(&hub, "migraciones", SearchScope::Memory).await;
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].bot_id, Some(lumi.id));
    let entry = hub.bot_memory(lumi.id).unwrap().entries[0].id.clone();
    assert_eq!(hits[0].memory_entry_id.as_deref(), Some(entry.as_str()));

    // …y lo que se edita a mano en el fichero, en la siguiente búsqueda.
    let path = hub.config.data_dir.join("bots").join(lumi.id.to_string());
    std::fs::write(
        path.join(BOT_FILE_MEMORY),
        "- [2026-01-02 · persona] Le gusta el ajedrez\n",
    )
    .unwrap();
    assert!(
        search(&hub, "migraciones", SearchScope::Memory)
            .await
            .is_empty()
    );
    let hits = search(&hub, "ajedrez", SearchScope::All).await;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, SearchHitKind::Memory);

    // Sin nada buscable no hay error: no hay resultados.
    assert!(search(&hub, "  \"\" ", SearchScope::All).await.is_empty());
}

#[tokio::test]
async fn evaluates_search_console_csv_without_persisting_or_sending_it() {
    let hub = Hub::for_tests();
    let sentinel = "CSV_SENTINEL_NO_PERSIST_7c9f3b";
    let before =
        format!("query,page,clicks,impressions\n{sentinel},https://ejemplo.test/a,20,500\n");
    let after =
        format!("query,page,clicks,impressions\n{sentinel},https://ejemplo.test/a,10,500\n");
    let reply = hub
        .handle(Request::SearchReportEvaluate {
            previous_name: "antes.csv".into(),
            previous_csv: before.into(),
            current_name: "ahora.csv".into(),
            current_csv: after.into(),
            small_sample_threshold: 100,
            volume: 1000,
        })
        .await
        .0;
    let Reply::SearchReportEvaluated { report, .. } = reply else {
        panic!("esperaba SearchReportEvaluated: {reply:?}")
    };
    assert_eq!(report.comparisons.len(), 1);
    assert!(report.comparisons[0].clicks_decline);
    assert!(!report.comparisons[0].high_volume_low_ctr);
    assert!(!report.comparisons[0].small_sample);
    assert_eq!(report.total_comparisons, 1);
    let debug = format!(
        "{:?}",
        Request::SearchReportEvaluate {
            previous_name: "antes.csv".into(),
            previous_csv: sentinel.into(),
            current_name: "ahora.csv".into(),
            current_csv: "otro dato privado".into(),
            small_sample_threshold: 100,
            volume: 1000,
        }
    );
    assert!(debug.contains("bytes"));
    assert!(!debug.contains(sentinel), "{debug}");
    assert!(!debug.contains("otro dato privado"), "{debug}");

    fn assert_no_sentinel(path: &std::path::Path, sentinel: &str) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                assert_no_sentinel(&path, sentinel);
            } else if let Ok(bytes) = std::fs::read(&path) {
                assert!(
                    !bytes
                        .windows(sentinel.len())
                        .any(|window| window == sentinel.as_bytes()),
                    "el CSV se persistió en {}",
                    path.display()
                );
            }
        }
    }
    assert_no_sentinel(&hub.config.data_dir, sentinel);

    let Reply::Error { message, .. } = hub
        .handle(Request::SearchReportEvaluate {
            previous_name: "grande.csv".into(),
            previous_csv: "x".repeat(512 * 1024 + 1).into(),
            current_name: "vacío.csv".into(),
            current_csv: "".into(),
            small_sample_threshold: 100,
            volume: 1000,
        })
        .await
        .0
    else {
        panic!("el tamaño excesivo debe devolver Error")
    };
    assert!(message.contains("512 KiB"), "{message}");
}

#[tokio::test]
async fn search_report_caps_at_500_and_puts_flagged_rows_first() {
    let hub = Hub::for_tests();
    let mut before = String::from("query,page,clicks,impressions\n");
    let mut after = String::from("query,page,clicks,impressions\n");
    for index in 0..600 {
        before.push_str(&format!(
            "q{index:03},https://example.test/{index},20,500\n"
        ));
        let clicks = if index == 599 { 10 } else { 20 };
        after.push_str(&format!(
            "q{index:03},https://example.test/{index},{clicks},500\n"
        ));
    }
    let reply = hub
        .handle(Request::SearchReportEvaluate {
            previous_name: "antes.csv".into(),
            previous_csv: before.into(),
            current_name: "ahora.csv".into(),
            current_csv: after.into(),
            small_sample_threshold: 100,
            volume: 1000,
        })
        .await
        .0;
    let Reply::SearchReportEvaluated { report, .. } = reply else {
        panic!("esperaba SearchReportEvaluated: {reply:?}")
    };
    assert_eq!(report.total_comparisons, 600);
    assert_eq!(report.comparisons.len(), 500);
    assert_eq!(report.comparisons[0].key.query.as_deref(), Some("q599"));
    assert!(report.comparisons[0].clicks_decline);
    assert!(!report.comparisons[1].clicks_decline);
}

#[tokio::test]
async fn secrets_never_reach_the_index() {
    let hub = Hub::for_tests();
    let general = hub.db(|s| s.find_channel("general")).unwrap().unwrap();
    let token = concat!("ghp_", "abcdefghij", "ABCDEFGHIJ", "0123456789");
    hub.test_message(general.id, &format!("el token de la forja es {token} ojo"));
    assert!(
        search(&hub, "ghp_abcdefghij", SearchScope::All)
            .await
            .is_empty()
    );
    assert!(
        search(&hub, "abcdefghijABCDEFGHIJ0123456789", SearchScope::All)
            .await
            .is_empty()
    );
    let hits = search(&hub, "forja", SearchScope::All).await;
    assert_eq!(hits.len(), 1);
    let t = text(&hits[0]);
    assert!(!t.contains("abcdefghij"), "{t}");
    assert!(t.contains("[redactado]"), "{t}");
}

#[tokio::test]
async fn channel_filter_and_limits() {
    let hub = Hub::for_tests();
    let general = hub.db(|s| s.find_channel("general")).unwrap().unwrap();
    for i in 0..30 {
        hub.test_message(general.id, &format!("aviso repetido {i}"));
    }
    let ask = |channel: Option<&str>, scope, limit| {
        hub.handle(Request::Search {
            query: "aviso".into(),
            scope,
            limit,
            channel: channel.map(str::to_owned),
        })
    };
    let Reply::SearchResults { hits, .. } = ask(None, SearchScope::All, None).await.0 else {
        panic!()
    };
    assert_eq!(hits.len(), omabot_proto::DEFAULT_SEARCH_LIMIT as usize);
    let Reply::SearchResults { hits, .. } =
        ask(Some("#general"), SearchScope::All, Some(3)).await.0
    else {
        panic!()
    };
    assert_eq!(hits.len(), 3);
    let Reply::Error { code, .. } = ask(Some("no-existe"), SearchScope::All, None).await.0 else {
        panic!()
    };
    assert_eq!(code, ErrorCode::NotFound);
    let Reply::Error { code, .. } = ask(Some("general"), SearchScope::Tasks, None).await.0 else {
        panic!()
    };
    assert_eq!(code, ErrorCode::BadRequest);
    let Reply::Error { code, .. } = hub
        .handle(Request::Search {
            query: "x".repeat(omabot_proto::MAX_SEARCH_QUERY_CHARS + 1),
            scope: SearchScope::All,
            limit: None,
            channel: None,
        })
        .await
        .0
    else {
        panic!()
    };
    assert_eq!(code, ErrorCode::BadRequest);
}

#[tokio::test]
async fn skills_are_found_by_the_person_and_follow_the_library() {
    let hub = Hub::for_tests();
    let lumi = hub.test_bot("Lumi", &[]);
    hub.create_skill(
        "informe-semanal",
        "Prepara el informe de los lunes",
        "1. Junta las tareas cerradas.\n2. Resume la semana en cinco líneas.",
        false,
    )
    .unwrap();

    // Por el cuerpo, por la descripción y por el nombre.
    let hits = search(&hub, "cinco lineas", SearchScope::All).await;
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].kind, SearchHitKind::Skill);
    assert_eq!(hits[0].skill_name.as_deref(), Some("informe-semanal"));
    assert_eq!(hits[0].title.as_deref(), Some("informe-semanal"));
    assert!(hits[0].bot_id.is_none());
    assert_eq!(text(&hits[0]).matches('[').count(), 2, "{}", text(&hits[0]));
    assert_eq!(search(&hub, "lunes", SearchScope::Skills).await.len(), 1);
    assert!(
        search(&hub, "lunes", SearchScope::Messages)
            .await
            .is_empty()
    );

    // Un bot no ve la biblioteca en session_search.
    let (bot_hits, _) = hub
        .search(
            super::SearchArgs {
                query: "lunes",
                scope: SearchScope::All,
                limit: None,
                channel: None,
            },
            super::Viewer::Bot(&lumi),
        )
        .unwrap();
    assert!(bot_hits.is_empty(), "{bot_hits:?}");

    // Editada a mano en su carpeta: la siguiente búsqueda ya lo sabe.
    let file = hub
        .config
        .data_dir
        .join("skills")
        .join("informe-semanal")
        .join("SKILL.md");
    std::fs::write(
        &file,
        "---\nname: informe-semanal\ndescription: Prepara el informe de los viernes\n---\n\nSin pasos.\n",
    )
    .unwrap();
    assert!(search(&hub, "lunes", SearchScope::All).await.is_empty());
    assert_eq!(search(&hub, "viernes", SearchScope::All).await.len(), 1);

    // Borrada: fuera del índice al momento.
    hub.delete_skill("informe-semanal").unwrap();
    assert!(search(&hub, "viernes", SearchScope::All).await.is_empty());
}
