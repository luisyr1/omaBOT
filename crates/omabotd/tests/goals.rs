//! Alta, consumo y consulta del modo objetivo por el socket, con un daemon temporal.

mod support;

use std::time::Duration;

use omabot_proto::{BotSpec, GoalSpec, GoalState, Reply, Request, Task, TaskState};
use omabot_store::Store;
use support::{Client, FakeForges, TIMEOUT, TempDir, TestDaemon};
use uuid::Uuid;

#[tokio::test]
async fn goal_over_the_socket_stops_at_the_cost_cap_and_keeps_its_status() {
    let dir = TempDir::new("objetivo");
    let id = Uuid::now_v7();
    {
        let store = Store::open(&dir.0.join("data")).unwrap();
        let (bot, _) = store
            .create_bot_with_channel(&BotSpec::new("Probador"))
            .unwrap();
        store
            .insert_task(&Task {
                id,
                title: "Comprobar el resultado".into(),
                state: TaskState::InProgress,
                assigned_bot_id: Some(bot.id),
                description: None,
                repo: None,
                issue_number: None,
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
    }
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |c| c.utility_engine = Some("fake".into()));
    let mut client = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        client.request(Request::GetTaskGoal { task_id: id }).await,
        Reply::TaskGoal { goal: None }
    ));
    let spec = GoalSpec {
        objective: "Verificar un caso\n[fake] /uso 10 5 0.000010".into(),
        criteria: "Aportar resultado".into(),
        max_iterations: 3,
        timeout_s: 20,
        max_cost_micros: 10,
    };
    let reply = client
        .request(Request::StartTaskGoal { task_id: id, spec })
        .await;
    assert!(
        matches!(reply, Reply::TaskGoal { goal: Some(ref goal) } if goal.state == GoalState::Running),
        "{reply:?}"
    );
    drop(client); // El ciclo no pertenece a la conexión que lo inició.
    let mut client = Client::connect(&daemon.cfg).await;
    let goal = tokio::time::timeout(TIMEOUT, async {
        loop {
            let Reply::TaskGoal { goal: Some(goal) } =
                client.request(Request::GetTaskGoal { task_id: id }).await
            else {
                panic!("falta el modo objetivo");
            };
            if goal.state != GoalState::Running {
                break goal;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        (goal.state, goal.iteration, goal.cost_micros, goal.verdict),
        (GoalState::CostLimit, 1, 10, None)
    );
    assert!(forges.0.lock().unwrap().prs.is_empty());
    drop(client);
    daemon.stop().await;
    let daemon = TestDaemon::start(&dir.0, &forges, |c| c.utility_engine = Some("fake".into()));
    let mut client = Client::connect(&daemon.cfg).await;
    assert_eq!(
        client.request(Request::GetTaskGoal { task_id: id }).await,
        Reply::TaskGoal { goal: Some(goal) }
    );
    daemon.stop().await;
}
