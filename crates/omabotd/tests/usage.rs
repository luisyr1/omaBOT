//! Uso, cuotas y coste de extremo a extremo (#38): por el protocolo, con el motor falso.

mod support;

use omabot_proto::{Event, Reply, Request, UsageBudget, UsageGroup, UsageRange};
use support::{Client, FakeForges, TempDir, TestDaemon};

#[tokio::test]
async fn usage_is_recorded_reported_and_limited() {
    let dir = TempDir::new("uso");
    let forges = FakeForges::default();
    // Sin esperas al reinicio: un límite agotado hace fallar el turno enseguida.
    let daemon = TestDaemon::start(&dir.0, &forges, |c| c.usage_limit.max_waits = 0);
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));

    assert_eq!(c.say("/uso 1500 500 0.25").await, "Uso apuntado.");
    let Event::UsageRecorded { usage } = c
        .wait_event(|e| matches!(e, Event::UsageRecorded { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(
        (
            usage.engine.as_str(),
            usage.input_tokens,
            usage.output_tokens
        ),
        ("fake", 1500, 500)
    );
    assert_eq!(usage.cost_micros, Some(250_000));
    // Sin informe de uso, nada (ni coste inventado).
    c.say("hola").await;

    let Reply::Usage { report } = c
        .request(Request::Usage {
            range: Some(UsageRange::Month),
            group_by: Some(UsageGroup::Bot),
        })
        .await
    else {
        panic!("usage")
    };
    assert_eq!(report.range, UsageRange::Month);
    assert_eq!(report.total.turns, 1);
    assert_eq!(report.total.tokens(), 2000);
    assert_eq!(report.rows.len(), 1);
    assert!(report.since_ms < report.until_ms);

    let Reply::LastUsage { usage: Some(last) } = c
        .request(Request::LastUsage {
            bot_id: usage.bot_id,
            channel_id: usage.channel_id,
        })
        .await
    else {
        panic!("last_usage")
    };
    assert_eq!(last.context_window, Some(200_000));

    // Límite de 0,20 $ al día para el motor: ya se ha pasado, el turno siguiente falla.
    let Reply::UsageBudgets { budgets } = c
        .request(Request::SetUsageBudgets {
            budgets: vec![UsageBudget {
                engine: Some("fake".into()),
                bot_id: None,
                window: UsageRange::Day,
                max_tokens: None,
                max_cost_micros: Some(200_000),
            }],
        })
        .await
    else {
        panic!("set_usage_budgets")
    };
    assert_eq!(budgets.len(), 1);
    let turn = c.send("otra vez").await;
    let Event::Error { message, .. } = c
        .wait_event(|e| matches!(e, Event::Error { message_id: Some(id), .. } if *id == turn))
        .await
    else {
        unreachable!()
    };
    assert!(message.contains("Agotado el límite diario"), "{message}");

    let Reply::Usage { report } = c
        .request(Request::Usage {
            range: None,
            group_by: None,
        })
        .await
    else {
        panic!("usage")
    };
    let b = &report.budgets[0];
    assert!(b.used_fraction >= 1.0);
    assert!(b.elapsed_fraction > 0.0);
    daemon.stop().await;
}
