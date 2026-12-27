//! Cuántos turnos del Coordinador cuestan cinco tareas que se cierran juntas (#1649).
//!
//! El guion usa el protocolo y las herramientas de verdad, con el motor `fake`: cinco bots
//! cierran su intento, a cada PR le piden cambios y luego se fusionan los cinco.

mod support;

use std::time::Duration;

use omabot_forge::{Account, Review, ReviewAction};
use omabot_proto::{
    Author, Bot, BotState, CAP_DEV, Delivery, Event, MessageId, Reply, Request, SendMode, TaskId,
    TaskState,
};
use serde_json::json;
use support::{Client, FakeForges, TempDir, TestDaemon, make_coordinator, save_plugin, uuid_after};

const TASKS: u64 = 5;

async fn send_to(c: &mut Client, bot: &Bot, text: &str, mode: SendMode) -> (MessageId, Delivery) {
    let Reply::MessageAccepted {
        reply_id, delivery, ..
    } = c
        .request(Request::SendMessage {
            in_reply_to: None,
            client_id: None,
            channel: bot.channel_id.unwrap().to_string(),
            text: text.into(),
            attachments: Vec::new(),
            mode,
            effort: None,
        })
        .await
    else {
        panic!("send_message")
    };
    (reply_id, delivery)
}

/// Turno largo que solo acaba con [`release`].
async fn hold(c: &mut Client, bot: &Bot) -> MessageId {
    let (turn, _) = send_to(c, bot, "/espera 60", SendMode::Queue).await;
    c.wait_event(|e| matches!(e, Event::MessageDelta { message_id, .. } if *message_id == turn))
        .await;
    turn
}

async fn release(c: &mut Client, bot: &Bot) {
    let (_, delivery) = send_to(c, bot, "acaba", SendMode::Steer).await;
    assert_eq!(delivery, Delivery::Steered);
}

async fn notices(c: &mut Client, bot: &Bot, text: &str, n: u64) {
    let channel = bot.channel_id.unwrap();
    for _ in 0..n {
        c.wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.channel_id == channel && message.author == Author::System
                    && message.text.contains(text))
        })
        .await;
    }
}

/// Espera a que `bot` se quede sin nada que hacer y devuelve cuántos turnos ha terminado
/// desde la última vez que se miró.
async fn settled_turns(c: &mut Client, bot: &Bot) -> usize {
    let mut quiet = 0;
    while quiet < 5 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let Reply::BotStates { states } = c.request(Request::BotStates).await else {
            panic!("bot_states")
        };
        let busy = states.iter().any(|s| {
            s.bot_id == bot.id
                && matches!(
                    s.state,
                    BotState::Thinking | BotState::Working | BotState::Listening
                )
        });
        let Reply::Queue { items } = c
            .request(Request::ListQueue {
                bot_id: Some(bot.id),
            })
            .await
        else {
            panic!("list_queue")
        };
        quiet = if busy || !items.is_empty() {
            0
        } else {
            quiet + 1
        };
    }
    let before = c.events.len();
    c.events
        .retain(|e| !matches!(e, Event::MessageDone { bot_id, .. } if *bot_id == bot.id));
    before - c.events.len()
}

/// Cierra las cinco tareas y devuelve los turnos que ha gastado el Coordinador en avisos.
async fn close_five(busy: bool) -> usize {
    let dir = TempDir::new("avisos");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.pr_sync_interval = Some(Duration::from_millis(100));
        // Con el Coordinador libre, cada turno suyo dura algo, como uno de verdad.
        cfg.fake_delay = Duration::from_millis(if busy { 0 } else { 15 });
    });
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let forge = save_plugin(&mut c, "Forja", None).await;
    let coordi = make_coordinator(&mut c, &[&forge]).await;
    let mut work: Vec<(TaskId, Bot, u64)> = Vec::new();
    for n in 1..=TASKS {
        let bot = c
            .create_bot(&format!("Obrera{n}"), &[CAP_DEV, &forge])
            .await;
        let args = json!({"title": format!("Tarea ficticia {n}"), "repo": "equipo/proyecto",
                          "assigned_bot": bot.name});
        let text = c.say(&format!("/tool task_create {args}")).await;
        let id = uuid_after(&text, "Tarea ");
        for args in [
            json!({"task_id": id, "state": "in_progress"}),
            json!({"task_id": id, "state": "pr_open", "pr_number": 100 + n}),
        ] {
            c.say(&format!("/tool task_update {args}")).await;
        }
        hold(&mut c, &bot).await;
        let report = json!({"status": "done", "summary": format!("Hecho lo de {n}")});
        let args = json!({"bot": bot.name, "task_id": id,
                          "prompt": format!("/tool task_report {report}")});
        let text = c.say(&format!("/tool bot_send {args}")).await;
        assert!(text.contains("Enviado"), "{text}");
        work.push((id, bot, 100 + n));
    }
    if busy {
        hold(&mut c, &coordi).await;
    }
    settled_or_held(&mut c, &coordi, busy).await;

    for (_, bot, _) in &work {
        release(&mut c, bot).await;
    }
    notices(&mut c, &coordi, "Intento 1 de la tarea", TASKS).await;
    for (_, _, pr) in &work {
        let mut f = forges.0.lock().unwrap();
        f.open_pr(*pr, &format!("bot/ficticia-{pr}"));
        f.reviews.insert(
            *pr,
            vec![Review {
                id: *pr,
                action: ReviewAction::RequestChanges,
                author: Some(Account {
                    login: "persona".into(),
                }),
                body: Some("Falta una prueba".into()),
                url: String::new(),
                commit_id: None,
            }],
        );
    }
    notices(&mut c, &coordi, "tiene cambios pedidos", TASKS).await;
    for (_, _, pr) in &work {
        forges.0.lock().unwrap().close_pr(*pr, true);
    }
    notices(&mut c, &coordi, "se ha fusionado", TASKS).await;
    if busy {
        release(&mut c, &coordi).await;
    }
    let turns = settled_turns(&mut c, &coordi).await - usize::from(busy);
    for (id, _, _) in &work {
        let Reply::Task { task } = c.request(Request::GetTask { id: *id }).await else {
            panic!("get_task")
        };
        assert_eq!(task.state, TaskState::Merged);
    }
    daemon.stop().await;
    turns
}

/// Olvida los turnos de la preparación.
async fn settled_or_held(c: &mut Client, bot: &Bot, held: bool) {
    if held {
        c.events
            .retain(|e| !matches!(e, Event::MessageDone { bot_id, .. } if *bot_id == bot.id));
    } else {
        settled_turns(c, bot).await;
    }
}

#[tokio::test]
async fn five_tasks_closing_together_cost_one_coordinator_turn() {
    let turns = close_five(true).await;
    println!("Coordinador ocupado: {turns} turnos por avisos");
    assert_eq!(turns, 1);
}

#[tokio::test]
async fn five_tasks_closing_with_a_free_coordinator_are_still_grouped() {
    let turns = close_five(false).await;
    println!("Coordinador libre: {turns} turnos por avisos");
    assert!((1..=8).contains(&turns), "{turns}");
}
