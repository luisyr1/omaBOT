//! Rondas de extremo a extremo (#219): por el protocolo, con el motor falso y las herramientas
//! reales (motor → `omabotd mcp` → socket). El guion del motor va en RONDA.md: la última línea
//! `[fake] …` hace de aviso.

mod support;

use std::time::Duration;

use omabot_proto::permissions::Effect;
use omabot_proto::{
    Bot, Event, PermissionRule, Reply, Request, RoundOutcome, SuggestionKind, SuggestionState,
    TaskState,
};
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon, make_coordinator};

async fn connect(daemon: &TestDaemon) -> Client {
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    c
}

/// Escribe RONDA.md con `script` y lanza una ronda a mano; devuelve cómo acabó y, si publicó,
/// el texto.
async fn round(c: &mut Client, bot: &Bot, script: &str) -> (RoundOutcome, Option<String>) {
    let Reply::Round { round } = c.request(Request::GetRound { bot_id: bot.id }).await else {
        panic!("get_round")
    };
    let reply = c
        .request(Request::SetRound {
            bot_id: bot.id,
            config: round.config.clone(),
            watch: Some(format!("[fake] {script}")),
            watch_base: None,
        })
        .await;
    assert!(matches!(reply, Reply::Round { .. }), "{reply:?}");
    let Reply::RoundStarted { turn_id, .. } = c.request(Request::RunRound { bot_id: bot.id }).await
    else {
        panic!("run_round")
    };
    let mut text = None;
    // El primer cambio que cuenta es el de «en marcha»: los de antes (al guardar RONDA.md)
    // traen el resultado de la ronda anterior.
    let mut started = false;
    let outcome = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match c.wait_event(|_| true).await {
                Event::MessageDone {
                    message_id,
                    text: t,
                    ..
                } if message_id == turn_id => text = Some(t),
                Event::RoundChanged { round } if round.bot_id == bot.id => {
                    match round.last_outcome {
                        Some(RoundOutcome::Running) => started = true,
                        Some(o) if started => return o,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("la ronda no terminó a tiempo");
    (outcome, text)
}

#[tokio::test]
async fn rounds_only_look_and_propose_and_the_person_decides() {
    let dir = TempDir::new("rondas");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = connect(&daemon).await;
    let coordi = make_coordinator(&mut c, &[]).await;
    let pixel = c.create_bot("Pixel", &[]).await;

    // Encendida de fábrica para el Coordinador; apagada para los demás.
    let Reply::Round { round: r } = c.request(Request::GetRound { bot_id: coordi.id }).await else {
        panic!()
    };
    assert!(r.config.enabled && !r.custom && r.watch.is_empty());
    let Reply::Round { round: r } = c.request(Request::GetRound { bot_id: pixel.id }).await else {
        panic!()
    };
    assert!(!r.config.enabled);

    // El motor recibe el turno en solo lectura.
    let (o, text) = round(&mut c, &coordi, "/modo").await;
    assert_eq!(o, RoundOutcome::Posted);
    assert_eq!(text.as_deref(), Some("solo lectura"));

    // Solo las herramientas de mirar y proponer: crear una tarea, no.
    let args = json!({"title": "Algo por mi cuenta"});
    let (_, text) = round(&mut c, &coordi, &format!("/tool task_create {args}")).await;
    let text = text.unwrap();
    assert!(text.contains("no se puede usar en una ronda"), "{text}");
    assert!(!text.contains("task_create,"), "{text}");
    assert!(text.contains("suggestion_propose"), "{text}");
    let Reply::Tasks { tasks } = c
        .request(Request::ListTasks {
            state: None,
            bot_id: None,
        })
        .await
    else {
        panic!("list_tasks")
    };
    assert!(tasks.is_empty());
    let (_, text) = round(&mut c, &coordi, "/tool task_list {}").await;
    assert!(text.unwrap().contains("task_list → "));

    // Propone una tarea para Pixel; la segunda vez, igual, se rechaza.
    let args = json!({
        "kind": "task",
        "title": "Documentar las rondas",
        "detail": "Falta en docs/app.md.",
        "bot": "Pixel"
    });
    let (_, text) = round(&mut c, &coordi, &format!("/tool suggestion_propose {args}")).await;
    assert!(text.unwrap().contains("Propuesta "));
    let (_, text) = round(&mut c, &coordi, &format!("/tool suggestion_propose {args}")).await;
    assert!(text.unwrap().contains("no lo repitas"));
    let Reply::Suggestions { suggestions } =
        c.request(Request::ListSuggestions { all: false }).await
    else {
        panic!("list_suggestions")
    };
    assert_eq!(suggestions.len(), 1);
    let s = &suggestions[0];
    assert_eq!(s.kind, SuggestionKind::Task);
    assert!(s.from_round);
    assert_eq!(s.target_bot_id, Some(pixel.id));

    // La persona la acepta: ahora sí, la tarea existe.
    let Reply::Suggestion { suggestion } = c.request(Request::AcceptSuggestion { id: s.id }).await
    else {
        panic!("accept_suggestion")
    };
    assert_eq!(suggestion.state, SuggestionState::Accepted);
    let Reply::Tasks { tasks } = c
        .request(Request::ListTasks {
            state: None,
            bot_id: Some(pixel.id),
        })
        .await
    else {
        panic!("list_tasks")
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Documentar las rondas");
    assert_eq!(tasks[0].state, TaskState::Assigned);

    // Las reglas del bot (#69) también cuentan en ronda: un `deny` la para y un `ask` no
    // pregunta a la persona, se deniega.
    let rules = vec![
        PermissionRule::parse(Effect::Deny, "task_list").unwrap(),
        PermissionRule::parse(Effect::Ask, "bot_list").unwrap(),
    ];
    let reply = c
        .request(Request::SetPermissionRules {
            bot_id: coordi.id,
            rules,
        })
        .await;
    assert!(!matches!(reply, Reply::Error { .. }), "{reply:?}");
    let (_, text) = round(&mut c, &coordi, "/tool task_list {}").await;
    assert!(text.unwrap().contains("denegada para ti"));
    let (_, text) = round(&mut c, &coordi, "/tool bot_list {}").await;
    assert!(text.unwrap().contains("en una ronda no se pregunta"));
    let Reply::Questions { questions } = c.request(Request::ListQuestions { all: false }).await
    else {
        panic!("list_questions")
    };
    assert!(
        questions.iter().all(|q| q.bot_id != coordi.id),
        "{questions:?}"
    );

    // NO_REPLY: la ronda acaba en silencio y no deja mensaje.
    let (o, text) = round(&mut c, &coordi, "/say NO_REPLY").await;
    assert_eq!(o, RoundOutcome::Silent);
    assert_eq!(text, None);
    daemon.stop().await;
}
