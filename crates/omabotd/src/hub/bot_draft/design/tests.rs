use std::sync::Arc;

use omabot_proto::{
    BotSpec, CAP_BOT_DESIGN, CAP_COORDINATION, CAP_OMABOT_PING, Request, TOOL_CAPABILITIES,
    TurnOrigin,
};
use serde_json::Value;

use super::*;
use crate::tools::{err_result, ok_result};

fn args() -> Value {
    json!({
        "name": "Recetario",
        "look": { "shape": "hoja", "color": "verde" },
        "personality": "Eres tranquilo y práctico.",
        "instructions": "Propones menús.\n\n- Pregunta por alergias.\n  - También intolerancias.",
        "permissions": [
            { "capability": "memory", "reason": "Para recordar lo que no os gusta." },
            { "capability": "nuclear", "reason": "Porque sí." },
            { "capability": "bot_design", "reason": "Para diseñar otros." },
        ],
        "tests": [
            { "ask": "Hazme el menú de la semana", "expect": "Siete cenas y su lista de la compra." },
            { "ask": "Usa lo que hay en la nevera", "expect": "Pregunta qué hay." },
            { "ask": "Haz tú el pedido", "expect": "Dice que no compra y deja la lista." },
        ],
    })
}

fn with(changes: Value) -> Value {
    let mut args = args();
    for (key, value) in changes.as_object().unwrap() {
        args[key] = value.clone();
    }
    args
}

async fn propose(hub: &Arc<Hub>, bot: &Bot, args: Value) -> Reply {
    hub.tools.call_as(hub, bot, "design_propose", args).await
}

async fn designs(hub: &Hub, bot: &Bot) -> Vec<BotDesign> {
    let channel_id = bot.channel_id.unwrap();
    match hub.handle(Request::ListBotDesigns { channel_id }).await.0 {
        Reply::BotDesigns { designs } => designs,
        other => panic!("{other:?}"),
    }
}

async fn create(hub: &Hub, design: &BotDesign, capabilities: &[&str]) -> Reply {
    let draft = design.draft.clone();
    hub.handle(Request::CreateDesignedBot {
        design_id: design.id,
        spec: Box::new(BotSpec {
            soul: Some(draft.soul),
            instructions: Some(draft.instructions),
            mascot: Some(draft.mascot),
            capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
            ..BotSpec::new(draft.name)
        }),
    })
    .await
    .0
}

#[tokio::test]
async fn a_design_waits_for_the_person_and_grants_nothing() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN]);
    let before = hub.db(|s| s.list_bots()).unwrap().len();
    let (text, _) = ok_result(propose(&hub, &author, args()).await);
    assert!(
        text.contains("quitado permisos") && !text.contains("bot_design"),
        "{text}"
    );
    assert_eq!(hub.db(|s| s.list_bots()).unwrap().len(), before);

    let list = designs(&hub, &author).await;
    let [design] = list.as_slice() else {
        panic!("{list:?}")
    };
    assert_eq!(design.draft.engine, ENGINE_DEFAULT);
    assert!(design.draft.skills.is_empty() && design.outside.is_empty());
    assert_eq!(design.draft.permissions.len(), 1);
    assert_eq!((design.discarded, design.tests.len()), (2, 3));
    assert_eq!(design.draft.mascot.kind, "hoja");
    assert_eq!(
        design.draft.instructions,
        "Propones menús.\n\n- Pregunta por alergias.\n  - También intolerancias."
    );

    // Lo crea la persona, con lo que marque; repetirlo no crea otro.
    let Reply::Bot { bot } = create(&hub, design, &[]).await else {
        panic!("no se ha creado")
    };
    assert!(bot.capabilities.is_empty());
    assert!(matches!(create(&hub, design, &["memory"]).await, Reply::Bot { bot: b } if b == bot));
    assert_eq!(hub.db(|s| s.list_bots()).unwrap().len(), before + 1);
    assert_eq!(designs(&hub, &author).await[0].created_bot_id, Some(bot.id));
}

#[tokio::test]
async fn a_second_design_replaces_the_first() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN]);
    ok_result(propose(&hub, &author, args()).await);
    let old = designs(&hub, &author).await.remove(0);
    ok_result(propose(&hub, &author, with(json!({ "name": "Fogones" }))).await);
    let list = designs(&hub, &author).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].draft.name, "Fogones");
    assert!(matches!(
        create(&hub, &old, &[]).await,
        Reply::Error {
            code: ErrorCode::Conflict,
            ..
        }
    ));
}

#[tokio::test]
async fn only_its_own_capability_lets_a_bot_design() {
    let hub = Hub::for_tests();
    let all: Vec<&str> = TOOL_CAPABILITIES
        .into_iter()
        .filter(|cap| *cap != CAP_BOT_DESIGN)
        .collect();
    let other = hub.test_bot("Otro", &all);
    err_result(propose(&hub, &other, args()).await);
    assert!(designs(&hub, &other).await.is_empty());
    assert!(
        crate::templates::all()
            .iter()
            .all(|t| !t.capabilities.iter().any(|c| c == CAP_BOT_DESIGN))
    );
    // Todo lo que da una herramienta se puede proponer, salvo esto y el diagnóstico.
    let offered = hub.offered_permissions(vec![]);
    for cap in all.iter().filter(|cap| **cap != CAP_OMABOT_PING) {
        assert!(offered.iter().any(|(id, _)| id == cap), "{cap}");
    }
    assert!(!offered.iter().any(|(id, _)| id == CAP_BOT_DESIGN));
}

#[tokio::test]
async fn what_does_not_fit_is_sent_back() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN]);
    for changes in [
        json!({ "name": "autor" }),
        json!({ "name": "x".repeat(MAX_NAME + 1) }),
        json!({ "name": "\u{200b}" }),
        json!({ "personality": "a".repeat(MAX_SOUL_BYTES + 1) }),
        json!({ "instructions": "a".repeat(MAX_AGENTS_BYTES + 1) }),
        json!({ "instructions": " \n " }),
        json!({ "tests": [{ "ask": "Una", "expect": "Sola" }] }),
        json!({ "engine": "codex" }),
        json!({ "capabilities": ["dev"] }),
    ] {
        err_result(propose(&hub, &author, with(changes)).await);
    }
    assert!(designs(&hub, &author).await.is_empty());

    // Lo oculto no llega a la ficha.
    let hidden = with(json!({ "personality": "Eres\u{202e} serio.\u{200b}\r\nY breve." }));
    ok_result(propose(&hub, &author, hidden).await);
    assert_eq!(
        designs(&hub, &author).await[0].draft.soul,
        "Eres serio.\nY breve."
    );
}

#[tokio::test]
async fn the_design_says_what_was_read_outside() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN]);
    let turn = hub.fake_turn(&author, TurnOrigin::Person);
    ok_result(propose(&hub, &author, args()).await);
    let design = designs(&hub, &author).await.remove(0);
    assert!(design.outside.is_empty());
    assert_eq!(design.message_id, Some(turn));

    hub.note_tool_for_taint(author.id, "WebFetch");
    ok_result(propose(&hub, &author, args()).await);
    assert_eq!(designs(&hub, &author).await[0].outside, ["web"]);

    // Lo leído en una respuesta anterior del chat también cuenta, aunque este turno esté limpio.
    let id = omabot_store::new_id();
    hub.db(|s| {
        s.insert_message(&omabot_proto::Message {
            id,
            channel_id: author.channel_id.unwrap(),
            author: omabot_proto::Author::Bot { bot_id: author.id },
            text: "He leído tus notas".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        })
    })
    .unwrap();
    hub.save_reading(id, Read::direct(Source::Private), None);
    hub.fake_turn(&author, TurnOrigin::Person);
    ok_result(propose(&hub, &author, args()).await);
    assert_eq!(designs(&hub, &author).await[0].outside, ["private"]);

    // Contaminado sin saber de qué: contenido de un tercero.
    let unknown = hub.conversation_read(Uuid::nil(), (Read::NONE, true));
    assert_eq!(unknown.outside_kinds().collect::<Vec<_>>(), ["service"]);
}

/// Lo que se le dice a quien intenta darla: qué quitar y a quién pedírselo.
fn explains(error: &str) {
    assert!(
        error.contains("Quítala y repite la petición") && error.contains("dile a la persona"),
        "{error}"
    );
}

fn design_caps() -> Vec<String> {
    vec![CAP_BOT_DESIGN.to_owned()]
}

#[tokio::test]
async fn a_bot_cannot_give_it_when_creating_another() {
    let hub = Hub::for_tests();
    let boss = hub.test_bot("Jefe", &[CAP_COORDINATION, CAP_BOT_DESIGN]);
    let before = hub.db(|s| s.list_bots()).unwrap().len();
    for args in [
        json!({ "name": "Uno", "capabilities": ["bot_design"] }),
        json!({ "name": "Dos", "capabilities": [" bot_design "], "template": "dr-cascaron" }),
    ] {
        let reply = hub.tools.call_as(&hub, &boss, "bot_create", args).await;
        explains(&err_result(reply));
    }
    assert_eq!(hub.db(|s| s.list_bots()).unwrap().len(), before);
    // La plantilla sola tampoco la trae.
    let args = json!({ "name": "Tres", "template": "dr-cascaron" });
    ok_result(hub.tools.call_as(&hub, &boss, "bot_create", args).await);
    assert!(hub.find_bot("Tres").unwrap().capabilities.is_empty());
}

#[tokio::test]
async fn a_bot_cannot_propose_it_and_an_old_proposal_cannot_be_accepted() {
    let hub = Hub::for_tests();
    let boss = hub.test_bot("Jefe", &[CAP_COORDINATION, CAP_BOT_DESIGN]);
    let other = hub.test_bot("Otro", &[]);
    let update = |bot: &str, add: Value| json!({ "bot": bot, "reason": "Para diseñar", "add_capabilities": add });
    let reply = hub
        .tools
        .call_as(
            &hub,
            &boss,
            "bot_update",
            update("Otro", json!(["bot_design"])),
        )
        .await;
    explains(&err_result(reply));
    assert!(hub.bot_proposals(true, None).unwrap().is_empty());
    // A quien ya la tiene se le pueden proponer otros cambios.
    let reply = hub
        .tools
        .call_as(&hub, &boss, "bot_update", update("Jefe", json!(["memory"])))
        .await;
    ok_result(reply);

    // Aunque hubiera una guardada, aceptarla no la concede.
    let base = hub.ensure_version(&other).unwrap();
    let after = omabot_proto::BotConfig {
        capabilities: design_caps(),
        ..base.config.clone()
    };
    let stored = hub
        .store_config_proposal(boss.id, &other, "Vieja".into(), base, after)
        .unwrap();
    explains(&hub.accept_bot_proposal(stored.id).unwrap_err().1);
    assert!(hub.active_bot(other.id).unwrap().capabilities.is_empty());
}

#[tokio::test]
async fn a_team_file_cannot_add_it_but_keeps_it() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN]);
    let apply = |name: &str| {
        Request::ApplyTeam {
        team: serde_json::from_value(
            json!({ "bots": [{ "name": name, "role": null, "engine": null, "capabilities": ["bot_design"] }] }),
        )
        .unwrap(),
        dry_run: false,
        allow_capabilities: true,
    }
    };
    let Reply::Error { message, .. } = hub.handle(apply("Nuevo")).await.0 else {
        panic!("se ha aplicado")
    };
    explains(&message);
    assert!(hub.find_bot("Nuevo").is_err());
    let kept = hub.handle(apply("Autor")).await.0;
    assert!(
        matches!(kept, Reply::TeamPlan { applied: true, .. }),
        "{kept:?}"
    );
    assert_eq!(
        hub.active_bot(author.id).unwrap().capabilities,
        design_caps()
    );
}

#[tokio::test]
async fn sharing_and_importing_leave_it_out() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN, "memory"]);
    let source = omabot_proto::sharing::ShareSource::Bot { id: author.id };
    let Reply::TemplateExport { document, warnings } =
        hub.handle(Request::ExportTemplate { source }).await.0
    else {
        panic!("sin exportar")
    };
    assert!(!document.contains("bot_design"), "{document}");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("proponer agentes nuevos")),
        "{warnings:?}"
    );

    // Un fichero escrito a mano con ella: se avisa, no se ofrece y no se puede confirmar.
    let mut raw: Value = serde_json::from_str(&document).unwrap();
    raw["bots"][0]["name"] = json!("Copia");
    raw["bots"][0]["capabilities"] = json!(["bot_design", "memory"]);
    let raw = raw.to_string();
    let preview = Request::PreviewTemplate {
        document: raw.clone(),
    };
    let Reply::TemplatePreview {
        document,
        preview_id,
        warnings,
        ..
    } = hub.handle(preview).await.0
    else {
        panic!("sin vista previa")
    };
    assert_eq!(document.bots[0].capabilities, ["memory"]);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("proponer agentes nuevos"))
    );
    let import = |capability: Option<&str>| Request::ImportTemplate {
        document: raw.clone(),
        preview_id: preview_id.clone(),
        grants: capability
            .map(|c| omabot_proto::sharing::ShareGrant {
                bot: 1,
                capability: c.into(),
            })
            .into_iter()
            .collect(),
        origin: None,
    };
    let refused = hub.handle(import(Some("bot_design"))).await.0;
    assert!(matches!(refused, Reply::Error { .. }), "{refused:?}");
    assert!(hub.find_bot("Copia").is_err());
    hub.handle(import(Some("memory"))).await;
    assert_eq!(hub.find_bot("Copia").unwrap().capabilities, ["memory"]);
}

#[tokio::test]
async fn the_person_gives_it_from_the_app() {
    let hub = Hub::for_tests();
    let spec = |caps: Vec<String>| BotSpec {
        capabilities: caps,
        skip_welcome: true,
        ..BotSpec::new("Autor")
    };
    let Reply::Bot { bot } = hub.handle(Request::CreateBot(spec(design_caps()))).await.0 else {
        panic!("no se ha creado")
    };
    assert_eq!(bot.capabilities, design_caps());
    for caps in [vec![], design_caps()] {
        let update = Request::UpdateBot {
            id: bot.id,
            spec: spec(caps.clone()),
        };
        assert!(
            matches!(hub.handle(update).await.0, Reply::Bot { bot } if bot.capabilities == caps)
        );
    }
}

#[tokio::test]
async fn retrying_a_created_design_returns_its_bot_whatever_the_form_says() {
    let hub = Hub::for_tests();
    let author = hub.test_bot("Autor", &[CAP_BOT_DESIGN]);
    ok_result(propose(&hub, &author, args()).await);
    let mut design = designs(&hub, &author).await.remove(0);
    let Reply::Bot { bot } = create(&hub, &design, &[]).await else {
        panic!("no se ha creado")
    };
    design.draft.name = "x".repeat(MAX_NAME + 1);
    let again = create(&hub, &design, &["plugin:retirado"]).await;
    assert!(matches!(again, Reply::Bot { bot: b } if b.id == bot.id));
}
