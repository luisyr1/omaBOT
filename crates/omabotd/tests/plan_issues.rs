//! Prueba de extremo a extremo de `plan_issues` (#47): el Coordinador convierte una petición en
//! un plan y el plan en issues enlazadas. Cada paso es un turno del motor falso con guion
//! `/tool …` por el camino completo (motor → `omabotd mcp` → socket → herramienta), con una
//! forja falsa. Comprueba que sin confirmación no se crea nada, que con ella se crean en orden
//! topológico con las dependencias reales y que todas llevan las secciones de la plantilla.

mod support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use omabot_forge::ResourceState;
use omabot_proto::{
    BotSpec, CAP_COORDINATION, Event, PluginConfig, PluginKind, Reply, Request, SecretString,
    plugin_capability,
};
use omabotd::{Config, Daemon, SecretsBackend};
use serde_json::{Value, json};
use support::{Client, FakeForges, MCP_BIN, TempDir, issue};
use tokio::sync::oneshot;

/// Secciones de la plantilla de issues del equipo.
const SECTIONS: [&str; 3] = [
    "## Contexto",
    "## Qué hay que hacer",
    "## Criterios de aceptación",
];

/// «Añade soporte para Telegram», desordenado a propósito: `bot` depende de `api`, que depende
/// de `token`; `docs` necesita una decisión humana.
fn telegram_plan() -> Value {
    json!([
        {"key": "bot", "title": "Bot de Telegram", "context": "La persona quiere hablar con el equipo desde Telegram.",
         "todo": ["Recibir mensajes", "Enviarlos a #general"], "acceptance": ["Test de ida y vuelta"],
         "depends_on": ["api", "#1"], "priority": "p1", "labels": ["tipo:feature"]},
        {"key": "api", "title": "Cliente de la API de Telegram", "context": "Hace falta hablar con la API.",
         "todo": "Cliente HTTP con long polling", "acceptance": "Test con un servidor falso",
         "depends_on": ["token"], "priority": "p1"},
        {"key": "token", "title": "Token de Telegram en el llavero", "context": "El token es un secreto.",
         "todo": ["Guardar el token en el llavero"], "acceptance": ["No aparece en el log"], "priority": "p0"},
        {"key": "docs", "title": "Decidir qué chats se aceptan", "context": "Hace falta una decisión.",
         "todo": ["Elegir la política"], "acceptance": ["Política escrita en docs"],
         "needs_human": true, "priority": "p3"}
    ])
}

fn plan_call(args: Value) -> String {
    format!("/tool plan_issues {args}")
}

/// Manda una llamada a `plan_issues` que pregunta, responde `answer` y devuelve el texto final.
async fn ask_and_answer(c: &mut Client, args: Value, answer: &str) -> String {
    // Fuera los eventos ya vistos (p. ej. la pregunta que quedó pendiente antes).
    c.events.clear();
    let reply_id = c.send(&plan_call(args)).await;
    let Event::QuestionAsked { question } = c
        .wait_event(|e| matches!(e, Event::QuestionAsked { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(question.options, ["Sí, créalas", "No"]);
    for title in [
        "«Token de Telegram en el llavero»",
        "«Bot de Telegram»",
        "necesita-humano",
    ] {
        assert!(question.question.contains(title), "{}", question.question);
    }
    // Un plan nunca admite «permitir para esta sesión» (#210): cada plan se confirma.
    assert!(!question.grantable && question.approval.is_none());
    assert_eq!(question.on_expiry.as_deref(), Some("No"));
    let r = c
        .request(Request::AnswerQuestion {
            id: question.id,
            answer: "Sí, créalas".into(),
            grant: Some(omabot_proto::GrantRequest::default()),
        })
        .await;
    assert!(
        matches!(
            r,
            Reply::Error {
                code: omabot_proto::ErrorCode::BadRequest,
                ..
            }
        ),
        "{r:?}"
    );
    let r = c
        .request(Request::AnswerQuestion {
            id: question.id,
            answer: answer.into(),
            grant: None,
        })
        .await;
    assert!(matches!(r, Reply::Question { .. }), "{r:?}");
    c.wait_done(reply_id).await
}

#[tokio::test]
async fn coordinator_turns_a_request_into_linked_issues_only_after_confirmation() {
    let dir = TempDir::new("plan");
    // Forja falsa con una issue ya cerrada (#1) de la que depende el plan.
    let forges = FakeForges::default();
    forges
        .0
        .lock()
        .unwrap()
        .issues
        .insert(1, issue(1, &[], "", ResourceState::Closed));

    let mut cfg = Config::from_env().expect("config");
    cfg.keep_awake = omabotd::KeepAwakeConfig::off();
    cfg.skill_dirs = Vec::new();
    cfg.socket_path = dir.0.join("run").join("omabotd.sock");
    cfg.data_dir = dir.0.join("data");
    cfg.default_engine = "fake".into();
    cfg.fake_delay = Duration::ZERO;
    cfg.secrets = SecretsBackend::Memory;
    let daemon = Daemon::bind(cfg.clone()).expect("bind");
    daemon.set_forge_factory(Arc::new(forges.clone()));
    daemon.tool_sessions().set_program(PathBuf::from(MCP_BIN));
    let (stop, rx) = oneshot::channel::<()>();
    let server = tokio::spawn(daemon.serve(async {
        let _ = rx.await;
    }));

    let mut c = Client::connect(&cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let Reply::Plugin { plugin } = c
        .request(Request::SavePlugin {
            id: None,
            kind: PluginKind::Gitea,
            display_name: "Forja".into(),
            enabled: true,
            config: PluginConfig {
                base_url: Some("https://forja.example".into()),
                default_repo: Some("equipo/proyecto".into()),
                login: None,
            },
            token: Some(SecretString::new("token-falso")),
            clear_token: false,
        })
        .await
    else {
        panic!("save_plugin")
    };
    let Reply::Bots { bots } = c.request(Request::ListBots).await else {
        panic!("list_bots")
    };
    let front = bots.into_iter().find(|b| b.is_front).unwrap();
    let spec = BotSpec {
        is_front: true,
        capabilities: vec![CAP_COORDINATION.into(), plugin_capability(&plugin.id)],
        ..BotSpec::new(front.name.clone())
    };
    assert!(matches!(
        c.request(Request::UpdateBot { id: front.id, spec }).await,
        Reply::Bot { .. }
    ));
    let created = |forges: &FakeForges| forges.0.lock().unwrap().created.clone();

    // 1. Un plan con un ciclo no llega a preguntar ni crea nada.
    let mut cyclic = telegram_plan();
    cyclic[2]["depends_on"] = json!(["bot"]);
    let text = c.say(&plan_call(json!({"plan": cyclic}))).await;
    assert!(text.contains("ERROR") && text.contains("ciclo"), "{text}");
    let Reply::Questions { questions } = c.request(Request::ListQuestions { all: true }).await
    else {
        panic!("list_questions")
    };
    assert!(questions.is_empty());

    // 2. Sin respuesta (plazo agotado): pendiente y nada creado.
    let pending_args = json!({"plan": telegram_plan(), "repo": "equipo/otro", "timeout_s": 0});
    let text = c.say(&plan_call(pending_args.clone())).await;
    assert!(text.contains("no se ha creado nada"), "{text}");
    assert!(created(&forges).is_empty());
    let Reply::Questions { questions } = c.request(Request::ListQuestions { all: false }).await
    else {
        panic!("list_questions")
    };
    let pending = questions[0].id;

    // 3. La persona dice que no: nada creado.
    let text = ask_and_answer(&mut c, json!({"plan": telegram_plan()}), "No").await;
    assert!(text.contains("no ha confirmado"), "{text}");
    // «confirm: false» sin el modo automático pregunta igual; un «sí, pero…» tampoco vale.
    let text = ask_and_answer(
        &mut c,
        json!({"plan": telegram_plan(), "confirm": false}),
        "Sí, pero quita la de docs",
    )
    .await;
    assert!(text.contains("no ha confirmado"), "{text}");
    assert!(
        created(&forges).is_empty(),
        "sin confirmación no se crea nada"
    );

    // 4. La persona confirma: se crean en orden topológico con las dependencias reales.
    let text = ask_and_answer(&mut c, json!({"plan": telegram_plan()}), "Sí, créalas").await;
    assert!(
        text.contains("Creadas 4 issues en equipo/proyecto"),
        "{text}"
    );
    {
        let s = forges.0.lock().unwrap();
        assert_eq!(s.created, [2, 3, 4, 5]);
        let title = |n: u64| s.issues[&n].title.clone();
        assert_eq!(
            [title(2), title(3), title(4), title(5)],
            [
                "Token de Telegram en el llavero",
                "Cliente de la API de Telegram",
                "Bot de Telegram",
                "Decidir qué chats se aceptan"
            ]
        );
        for n in [2, 3, 4, 5] {
            let body = s.issues[&n].body.as_deref().unwrap();
            for section in SECTIONS {
                assert!(body.contains(section), "#{n} sin {section}: {body}");
            }
        }
        let body = |n: u64| s.issues[&n].body.clone().unwrap();
        assert!(!body(2).contains("Depende de"), "{}", body(2));
        assert!(body(3).contains("- Depende de #2\n"), "{}", body(3));
        assert!(
            body(4).contains("## Dependencias\n- Depende de #3\n- Depende de #1\n"),
            "{}",
            body(4)
        );
        let labels = |n: u64| s.issues[&n].labels.clone();
        assert_eq!(labels(2), ["bot-ready", "prio:p0"]);
        assert_eq!(labels(4), ["bot-ready", "prio:p1", "tipo:feature"]);
        assert_eq!(labels(5), ["necesita-humano", "prio:p3"]);
        assert_eq!(s.merges, 0);
    }
    // El resumen para el chat lleva enlaces.
    assert!(
        text.contains("[#4 Bot de Telegram](https://forja.example/equipo/proyecto/issues/4)"),
        "{text}"
    );
    assert!(text.contains("depende de #3, #1"), "{text}");

    // El selector ya ve las dependencias: solo #2 está lista; #5 necesita a una persona.
    let text = c.say("/tool issue_next {}").await;
    assert!(text.contains("#2 «"), "{text}");
    for n in [3, 4, 5] {
        assert!(!text.contains(&format!("#{n} «")), "#{n}: {text}");
    }

    // 5. La confirmación pendiente del paso 2 llega tarde: con su question_id se crea ese plan
    //    (y no otro).
    let r = c
        .request(Request::AnswerQuestion {
            id: pending,
            answer: "Sí".into(),
            grant: None,
        })
        .await;
    assert!(matches!(r, Reply::Question { .. }), "{r:?}");
    let mut other = pending_args.clone();
    other["plan"][0]["title"] = json!("Otro título");
    other["question_id"] = json!(pending);
    let text = c.say(&plan_call(other)).await;
    assert!(
        text.contains("ERROR") && text.contains("otro plan"),
        "{text}"
    );
    let mut late = pending_args;
    late["question_id"] = json!(pending);
    let text = c.say(&plan_call(late)).await;
    assert!(text.contains("Creadas 4 issues en equipo/otro"), "{text}");
    assert_eq!(created(&forges), [2, 3, 4, 5, 6, 7, 8, 9]);

    let _ = stop.send(());
    let _ = tokio::time::timeout(Duration::from_secs(10), server).await;
}
