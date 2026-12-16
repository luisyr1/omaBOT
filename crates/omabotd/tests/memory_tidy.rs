//! Ordenado de la memoria de extremo a extremo (#374): por el protocolo, con el motor falso.
//! El guion del motor va en una entrada de la memoria: su línea `[fake] /say <json>` hace que
//! el motor responda exactamente ese JSON.

mod support;

use std::time::Duration;

use omabot_proto::{
    Event, MemoryChangeKind, MemoryTidyOutcome, Reply, Request, SuggestionKind, SuggestionState,
};
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon};

async fn memory(c: &mut Client, req: Request) -> omabot_proto::BotMemory {
    match c.request(req).await {
        Reply::Memory { memory } => memory,
        other => panic!("esperaba Memory: {other:?}"),
    }
}

#[tokio::test]
async fn tidy_proposes_one_card_that_applies_and_undoes() {
    let dir = TempDir::new("ordenado");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let lumi = c.create_bot("Lumi", &[]).await;
    // La memoria, escrita como la dejaría el bot; la persona añade una suya y el guion.
    let reply = c
        .request(Request::PutBotFile {
            bot_id: lumi.id,
            name: "MEMORY.md".into(),
            content: "- [2026-11-01 · bot] Le gusta el café solo.\n\
                      - [2026-11-01 · bot] Toma el café sin azúcar.\n\
                      - [2026-11-01 · bot] Está revisando el PR #12.\n"
                .into(),
        })
        .await;
    assert!(matches!(reply, Reply::BotFile { .. }), "{reply:?}");
    let m = memory(
        &mut c,
        Request::AddMemory {
            bot_id: lumi.id,
            text: "Vive en Lugo.".into(),
            until: None,
        },
    )
    .await;
    let ids: Vec<String> = m.entries.iter().map(|e| e.id.clone()).collect();
    assert!(!m.entries[0].protected && m.entries[3].protected);
    let answer = json!({
        "summary": "Junto lo del café y archivo el PR.",
        "changes": [
            {"op": "merge", "ids": [ids[0], ids[1]], "text": "Café solo, sin azúcar."},
            {"op": "archive", "id": ids[2], "reason": "terminado"},
            // De la persona: el daemon lo descarta.
            {"op": "archive", "id": ids[3]},
        ]
    });
    memory(
        &mut c,
        Request::AddMemory {
            bot_id: lumi.id,
            text: format!("Guion:\n[fake] /say {answer}"),
            until: None,
        },
    )
    .await;

    let reply = c.request(Request::RunMemoryTidy { bot_id: lumi.id }).await;
    let Reply::MemoryTidy { tidy } = reply else {
        panic!("run_memory_tidy: {reply:?}")
    };
    assert_eq!(tidy.last_outcome, Some(MemoryTidyOutcome::Running));
    let card = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Event::SuggestionChanged { suggestion } = c.wait_event(|_| true).await
                && suggestion.kind == SuggestionKind::Memory
            {
                return suggestion;
            }
        }
    })
    .await
    .expect("sin propuesta");
    assert_eq!(card.bot_id, lumi.id);
    assert_eq!(card.state, SuggestionState::Pending);
    let draft = card.memory.as_deref().unwrap();
    let kinds: Vec<_> = draft.changes.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [MemoryChangeKind::Merge, MemoryChangeKind::Archive]);
    assert_eq!(draft.dropped.len(), 1, "{:?}", draft.dropped);
    assert_eq!((draft.entries_before, draft.entries_after), (5, 3));
    assert!(card.detail.contains("+ ["), "{}", card.detail);
    // Hasta aceptarla, la memoria no cambia.
    let m = memory(&mut c, Request::ListMemory { bot_id: lumi.id }).await;
    assert_eq!(m.entries.len(), 5);

    let reply = c.request(Request::AcceptSuggestion { id: card.id }).await;
    let Reply::Suggestion { suggestion } = reply else {
        panic!("accept: {reply:?}")
    };
    assert_eq!(suggestion.state, SuggestionState::Accepted);
    let m = memory(&mut c, Request::ListMemory { bot_id: lumi.id }).await;
    let texts: Vec<&str> = m.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts[..2], ["Café solo, sin azúcar.", "Vive en Lugo."]);
    assert_eq!(m.entries.len(), 3);
    let archive = std::fs::read_dir(
        std::path::Path::new(&m.path)
            .parent()
            .unwrap()
            .join("memory/archive"),
    )
    .unwrap()
    .flatten()
    .map(|f| std::fs::read_to_string(f.path()).unwrap())
    .collect::<String>();
    assert!(archive.contains("Está revisando el PR #12."), "{archive}");
    let Reply::MemoryTidy { tidy } = c.request(Request::GetMemoryTidy { bot_id: lumi.id }).await
    else {
        panic!("get_memory_tidy")
    };
    assert_eq!(tidy.pending, None);
    assert_eq!(tidy.snapshots.len(), 1);

    // Deshacer vuelve a la memoria de antes y quita lo archivado.
    let m = memory(&mut c, Request::UndoMemory { bot_id: lumi.id }).await;
    assert_eq!(m.entries.len(), 5);
    assert_eq!(m.entries[2].text, "Está revisando el PR #12.");
    let reply = c.request(Request::UndoMemory { bot_id: lumi.id }).await;
    assert!(
        matches!(
            reply,
            Reply::Error {
                code: omabot_proto::ErrorCode::NotFound,
                ..
            }
        ),
        "{reply:?}"
    );

    // Fijar con caducidad por el protocolo.
    let m = memory(
        &mut c,
        Request::PinMemory {
            bot_id: lumi.id,
            id: ids[2].clone(),
            pinned: true,
            until: Some("2999-12-31".into()),
        },
    )
    .await;
    let e = m.entries.iter().find(|e| e.pinned).unwrap();
    assert_eq!(e.until.as_deref(), Some("2999-12-31"));
    assert!(e.protected);
    let reply = c
        .request(Request::SetMemoryTidy {
            bot_id: lumi.id,
            config: omabot_proto::MemoryTidyConfig {
                enabled: false,
                every_days: 3,
                engine: Some("fake".into()),
            },
        })
        .await;
    let Reply::MemoryTidy { tidy } = reply else {
        panic!("set_memory_tidy: {reply:?}")
    };
    assert!(!tidy.config.enabled && tidy.custom);
    assert_eq!(tidy.next_run_ms, None);
}
