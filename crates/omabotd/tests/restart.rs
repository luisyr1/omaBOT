//! Reanudación al arrancar (#25), de extremo a extremo: el daemon se para con una tarea en curso
//! y su intento abierto (como si se hubiera caído en mitad del turno), vuelve a arrancar y deja
//! las dos cosas en un estado coherente y avisa al Coordinador una sola vez.

mod support;

use omabot_proto::{
    Author, Bot, CAP_WORKER, Dispatch, DispatchState, Reply, Request, Task, TaskId, TaskState,
    now_ms,
};
use support::{Client, FakeForges, TempDir, TestDaemon};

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

async fn front(c: &mut Client) -> Bot {
    let Reply::Bots { bots } = c.request(Request::ListBots).await else {
        panic!("list_bots")
    };
    bots.into_iter()
        .find(|b| b.is_front)
        .expect("bot principal")
}

#[tokio::test]
async fn restart_recovers_the_task_in_progress_and_its_open_attempt() {
    let dir = TempDir::new("restart");
    let forges = FakeForges::default();

    // Primera ejecución: Coordi y un trabajador.
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    let coordi = front(&mut c).await;
    let worker = c.create_bot("Pixel", &[CAP_WORKER]).await;
    drop(c);
    let cfg = daemon.cfg.clone();
    daemon.stop().await;

    // Lo que habría quedado en la base de datos si el daemon se hubiera caído a mitad del
    // turno del trabajador: la tarea en curso y su intento abierto.
    let task_id = TaskId::now_v7();
    let dispatch_id = uuid::Uuid::now_v7();
    {
        let store = omabot_store::Store::open(&cfg.data_dir).unwrap();
        let now = now_ms();
        store
            .insert_task(&Task {
                id: task_id,
                title: "Arreglar el login".into(),
                description: None,
                state: TaskState::InProgress,
                repo: None,
                issue_number: None,
                assigned_bot_id: Some(worker.id),
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: Some(coordi.id),
                created_at_ms: now,
                updated_at_ms: now,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
        store
            .insert_dispatch(&Dispatch {
                id: dispatch_id,
                task_id,
                bot_id: worker.id,
                dispatched_by: Some(coordi.id),
                kind: omabot_proto::DispatchKind::Work,
                attempt: 1,
                state: DispatchState::Running,
                summary: None,
                next: None,
                turn_id: None,
                reminded: false,
                started_at_ms: now,
                ended_at_ms: None,
                report_schema: None,
                result: None,
                schema_errors: Vec::new(),
            })
            .unwrap();
    }

    // Segunda ejecución: todo queda en un estado coherente.
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    let Reply::Task { task } = c.request(Request::GetTask { id: task_id }).await else {
        panic!("get_task")
    };
    assert_eq!(task.state, TaskState::Assigned);
    let Reply::Dispatches { dispatches } = c.request(Request::ListDispatches { task_id }).await
    else {
        panic!("list_dispatches")
    };
    assert_eq!(dispatches.len(), 1);
    assert_eq!(dispatches[0].id, dispatch_id);
    assert_eq!(dispatches[0].state, DispatchState::Cancelled);
    let notices = system_messages(&mut c, &coordi).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("Arreglar el login"), "{}", notices[0]);
    assert!(notices[0].contains("Intento 1"), "{}", notices[0]);
    drop(c);
    daemon.stop().await;

    // Tercera ejecución: ya no queda nada a medias y no se repite el aviso.
    let daemon = TestDaemon::start(&dir.0, &forges, |_| {});
    let mut c = Client::connect(&daemon.cfg).await;
    assert_eq!(system_messages(&mut c, &coordi).await.len(), 1);
    drop(c);
    daemon.stop().await;
}
