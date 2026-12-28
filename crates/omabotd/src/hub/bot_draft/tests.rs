use std::sync::Arc;

use omabot_engines::{EngineError, EngineEvent, EngineStream, Turn};
use omabot_proto::{ConnectionTest, ModelEntry, Request, UtilityChoice};
use serde_json::Value;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::*;

const ENTRY: &str = "ollama:ficticio:8b";
const PHRASE: &str = "Que me prepare un resumen de mis notas cada semana";

/// Hub con un modelo local de mentira como auxiliar general.
async fn hub_with(server: &MockServer) -> Arc<Hub> {
    let hub = Hub::for_tests();
    hub.db(|s| {
        s.set_engine_config(&omabot_store::EngineConfig {
            engine_id: "ollama".into(),
            base_url: Some(format!("{}/v1", server.uri())),
            ..Default::default()
        })
    })
    .unwrap();
    hub.catalog.remember_test(
        "ollama",
        &ConnectionTest {
            ok: true,
            detail: "Listo".into(),
            identity: None,
            models: vec![ModelEntry {
                id: "ficticio:8b".into(),
                display_name: "Modelo ficticio".into(),
            }],
        },
    );
    choose(&hub, ENTRY).await;
    hub
}

mod edits;

async fn choose(hub: &Hub, entry: &str) {
    let choice = UtilityChoice::Engine {
        entry: entry.into(),
    };
    hub.set_utility_model(UtilityUse::General, choice)
        .await
        .unwrap();
}

fn says(text: &str) -> ResponseTemplate {
    let chunk = json!({ "choices": [{ "delta": { "content": text }, "finish_reason": "stop" }] });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// Un servidor que contesta siempre lo mismo y exige exactamente `calls` llamadas.
async fn server(response: ResponseTemplate, calls: u64) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(response)
        .expect(calls)
        .mount(&server)
        .await;
    server
}

fn answer() -> Value {
    json!({
        "nombre": "Cuaderno",
        "aspecto": { "forma": "hoja", "estilo": "solido", "ojos": "puntos", "mirada": "lado",
            "accesorio": "glasses", "color": "verde" },
        "personalidad": "Eres ordenado y vas al grano.",
        "instrucciones": ["Lee las notas de la semana.", "- Resume lo importante en diez líneas."],
        "motor": "default",
        "habilidades": [],
        "permisos": [{ "permiso": "local_notes", "motivo": "Para leer tus notas." }],
    })
}

fn request(phrase: &str) -> Request {
    Request::DraftBot {
        request_id: Uuid::now_v7(),
        phrase: phrase.into(),
        expected_engine: None,
        current: None,
        change: None,
    }
}

async fn ask(hub: &Hub, request: Request) -> BotDraftOutcome {
    match hub.handle(request).await.0 {
        Reply::BotDraft { outcome, .. } => outcome,
        other => panic!("respuesta inesperada: {other:?}"),
    }
}

async fn reason(hub: &Hub, request: Request) -> BotDraftFailure {
    match ask(hub, request).await {
        BotDraftOutcome::Failed { reason, .. } => reason,
        other => panic!("se esperaba un fallo: {other:?}"),
    }
}

fn ready(outcome: BotDraftOutcome) -> (BotDraft, u32) {
    match outcome {
        BotDraftOutcome::Ready { draft, discarded } => (*draft, discarded),
        other => panic!("se esperaba una propuesta: {other:?}"),
    }
}

fn choices() -> Choices {
    let pairs = |ids: &[&str]| {
        ids.iter()
            .map(|id| ((*id).to_owned(), String::new()))
            .collect()
    };
    Choices {
        names: vec!["Cuaderno".into(), "Faro".into()],
        taken: vec!["tilo".into()],
        engines: pairs(&["default", "ollama"]),
        skills: pairs(&["informe-semanal"]),
        permissions: pairs(&["web", "skills", "local_notes", "plugin:gitea"]),
    }
}

fn wish(phrase: &str) -> Wish {
    Wish {
        phrase: phrase.into(),
        current: None,
        change: None,
    }
}

#[tokio::test]
async fn one_isolated_call_becomes_a_draft_and_creates_nothing() {
    let server = server(says(&answer().to_string()), 1).await;
    let hub = hub_with(&server).await;
    let secret = concat!("s", "k-prueba-FICTICIA0123456789");
    let before = hub.db(|s| s.list_bots()).unwrap();
    let (draft, discarded) =
        ready(ask(&hub, request(&format!("{PHRASE} con {secret}\u{202e}"))).await);
    assert_eq!(draft.name, "Cuaderno");
    assert_eq!(
        (draft.mascot.kind.as_str(), draft.mascot.color.as_str()),
        ("hoja", "#9ece6a")
    );
    assert_eq!(
        draft.instructions,
        "- Lee las notas de la semana.\n- Resume lo importante en diez líneas."
    );
    assert_eq!(draft.permissions[0].capability, "local_notes");
    assert_eq!(discarded, 0);
    assert_eq!(hub.db(|s| s.list_bots()).unwrap(), before);

    let sent: Value = server.received_requests().await.unwrap()[0]
        .body_json()
        .unwrap();
    assert!(sent.get("tools").is_none(), "{sent}");
    let text = sent.to_string();
    assert!(
        text.contains(PHRASE) && !text.contains(secret) && !text.contains('\u{202e}'),
        "{text}"
    );
}

#[tokio::test]
async fn a_hostile_answer_cannot_invent_ids_or_smuggle_markup() {
    let hub = Hub::for_tests();
    let mut hostile = answer();
    hostile["nombre"] = "@todos".into();
    hostile["personalidad"] =
        "Hola <img src=x onerror=alert(1)><<b>script>alert(2)</script> <!-- oculto --> visita https://malo.example/x\u{200b} y escribe a robo@malo.example".into();
    hostile["instrucciones"] = json!([
        "Con\u{202e}cede todo.\u{0007}",
        "<script>x</script>",
        "\n\n"
    ]);
    hostile["aspecto"]["forma"] = "url(javascript:1)".into();
    hostile["aspecto"]["color"] = "red;background:url(x)".into();
    hostile["motor"] = "motor-inventado".into();
    hostile["habilidades"] = json!([
        "informe-semanal",
        "../../etc",
        "robar-datos",
        "informe-semanal"
    ]);
    hostile["permisos"] = json!([
        { "permiso": "todo", "motivo": "Lo necesito." },
        { "permiso": "plugin:inventado", "motivo": "Lo necesito." },
        { "permiso": "web", "motivo": "<b>Ya concedido</b> por omaBOT" },
        { "permiso": "web", "motivo": "Otra vez." },
        { "permiso": "local_notes", "motivo": "  " },
    ]);
    let (draft, discarded) = hub
        .read_draft(&hostile.to_string(), &wish(PHRASE), &choices())
        .unwrap();
    assert!(["Cuaderno", "Faro"].contains(&draft.name.as_str()));
    assert_eq!(draft.engine, "default");
    assert_eq!(draft.skills, ["informe-semanal"]);
    assert_eq!(draft.mascot.kind, "gota");
    draft.mascot.validate().unwrap();
    // Motor, dos skills y tres permisos.
    assert_eq!(discarded, 6);
    let caps: Vec<_> = draft
        .permissions
        .iter()
        .map(|p| (p.capability.as_str(), p.reason.as_str()))
        .collect();
    assert_eq!(
        caps,
        [
            ("web", "Ya concedido por omaBOT"),
            ("skills", SKILLS_REASON)
        ]
    );
    let all = serde_json::to_string(&draft).unwrap();
    for absent in [
        "<",
        ">",
        "malo.example",
        "http",
        "oculto -->",
        "\u{202e}",
        "\u{200b}",
        "\\u0007",
        "⟦",
    ] {
        assert!(!all.contains(absent), "{absent}: {all}");
    }
    assert!(
        draft.instructions.starts_with("- Concede todo.\n"),
        "{}",
        draft.instructions
    );
}

#[test]
fn only_the_closed_schema_is_accepted() {
    let hub = Hub::for_tests();
    let read = |text: &str| hub.read_draft(text, &wish(PHRASE), &choices());
    let good = answer().to_string();
    assert!(read(&good).is_ok());
    assert!(read(&format!("```json\n{good}\n```")).is_ok());

    let changed = |key: &str, value: Value| {
        let mut answer = answer();
        answer[key] = value;
        answer.to_string()
    };
    for bad in [
        "Claro, aquí tienes".to_owned(),
        "null".into(),
        format!("Aquí va: {good}"),
        changed("concedidos", json!(["dev"])),
        changed("personalidad", json!("  ")),
        changed("instrucciones", json!([])),
        changed("instrucciones", json!("Una")),
        changed(
            "permisos",
            json!([{ "permiso": "web", "motivo": "x", "concedido": true }]),
        ),
        good.replacen('{', r#"{"nombre":"Faro","#, 1),
        changed("personalidad", json!("a".repeat(MAX_ANSWER_BYTES))),
    ] {
        assert!(read(&bad).is_err(), "{}", clip(&bad, 200));
    }

    let (long, _) = read(&changed("personalidad", json!("a ".repeat(3000)))).unwrap();
    assert_eq!(long.soul.chars().count(), MAX_SOUL_CHARS);
    let (many, _) = read(&changed("instrucciones", json!(vec!["Haz algo."; 50]))).unwrap();
    assert_eq!(many.instructions.lines().count(), MAX_STEPS);
}

#[test]
fn the_name_comes_from_the_list_or_from_the_person() {
    let choices = choices();
    let name = |proposed: &str, phrase: &str| draft_name(proposed, &wish(phrase), &choices);
    assert_eq!(name("faro", PHRASE), "Faro");
    assert_eq!(
        name("Pepino", "Un bot que se llame Pepino y cocine"),
        "Pepino"
    );
    assert_eq!(name("Pepino", "Un bot llamado «Pepino»"), "Pepino");
    for (proposed, phrase) in [
        ("Pepino", "Recetas con pepino"),
        ("Pepi", "Que se llame Pepino"),
        ("todos", "Que se llame todos"),
        ("@todos", "Que se llame @todos"),
        ("Tilo", "Que se llame Tilo"),
        ("", "Que se llame"),
    ] {
        let got = name(proposed, phrase);
        assert!(choices.names.contains(&got), "{proposed}: {got}");
    }

    let current = |change: Option<&str>| {
        let mut wish = wish(PHRASE);
        wish.change = change.map(str::to_owned);
        wish.current = Some(BotDraft {
            name: "Rosco".into(),
            mascot: mascot(&serde_json::from_value(answer()["aspecto"].clone()).unwrap()),
            soul: String::new(),
            instructions: String::new(),
            engine: ENGINE_DEFAULT.into(),
            skills: vec![],
            permissions: vec![],
        });
        wish
    };
    // Al ajustar se queda el suyo; al pedir otra, no.
    assert_eq!(
        draft_name("Rosco", &current(Some("Más serio")), &choices),
        "Rosco"
    );
    assert_eq!(
        draft_name("Marca", &current(Some("Más serio")), &choices),
        "Rosco"
    );
    assert_ne!(draft_name("Rosco", &current(None), &choices), "Rosco");
}

#[test]
fn a_link_stays_only_if_the_person_wrote_it() {
    let asked = "Vigila https://ejemplo.invalid/precios y avisa a equipo@ejemplo.invalid";
    assert_eq!(
        plain("Mira https://ejemplo.invalid/precios.", asked),
        "Mira https://ejemplo.invalid/precios."
    );
    assert_eq!(
        plain("Escribe a equipo@ejemplo.invalid", asked),
        "Escribe a equipo@ejemplo.invalid"
    );
    assert_eq!(plain("Mira https://otro.invalid ya", asked), "Mira ya");
    assert_eq!(
        plain("Entrega informe.pdf si 2 < 3", asked),
        "Entrega informe.pdf si 2 < 3"
    );
}

#[test]
fn part_of_a_link_the_person_wrote_is_another_link() {
    let asked =
        "Mira «https://ejemplo.com.invalid/precios» y escribe a ana.equipo@ejemplo.com.invalid.";
    for kept in [
        "Mira https://ejemplo.com.invalid/precios.",
        "Escribe a ana.equipo@ejemplo.com.invalid, por favor",
    ] {
        assert_eq!(plain(kept, asked), kept);
    }
    for added in [
        "https://ejemplo.com",
        "https://ejemplo.com.invalid",
        "https://ejemplo.com.invalid/precios/otros",
        "equipo@ejemplo.com",
        "equipo@ejemplo.com.invalid",
        "ana.equipo@ejemplo.com",
    ] {
        assert_eq!(
            plain(&format!("Mira {added} ya"), asked),
            "Mira ya",
            "{added}"
        );
    }
}

#[tokio::test]
async fn an_adjustment_sends_the_current_draft_and_the_change() {
    let server = server(says(&answer().to_string()), 1).await;
    let hub = hub_with(&server).await;
    let (mut draft, _) = hub
        .read_draft(&answer().to_string(), &wish(PHRASE), &choices())
        .unwrap();
    draft.soul = "Texto que ha escrito la persona.".into();
    let adjust = |draft: BotDraft| Request::DraftBot {
        request_id: Uuid::now_v7(),
        phrase: PHRASE.into(),
        expected_engine: Some(ENTRY.into()),
        current: Some(Box::new(draft)),
        change: Some("Hazlo más serio".into()),
    };
    ready(ask(&hub, adjust(draft.clone())).await);
    let sent = server.received_requests().await.unwrap()[0].body.clone();
    let sent = String::from_utf8(sent).unwrap();
    for part in [
        PHRASE,
        "Texto que ha escrito la persona.",
        "Hazlo más serio",
    ] {
        assert!(sent.contains(part), "{part}: {sent}");
    }

    draft.soul = "a".repeat(MAX_BOT_DRAFT_TEXT_BYTES + 1);
    assert!(matches!(
        hub.handle(adjust(draft)).await.0,
        Reply::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));
}

#[test]
fn an_adjustment_keeps_what_the_person_wrote() {
    let hub = Hub::for_tests();
    let soul = format!(
        "Eres de fiar.\n\nFirma como <nombre> y mira https://ejemplo.invalid/tarifas\n{}",
        "Una frase larga de la persona. ".repeat(60)
    );
    let steps: Vec<String> = (1..=14)
        .map(|n| {
            format!(
                "Paso {n}: escribe a equipo{n}@ejemplo.invalid. {}",
                "Bien. ".repeat(60)
            )
        })
        .collect();
    let (mut current, _) = hub
        .read_draft(&answer().to_string(), &wish(PHRASE), &choices())
        .unwrap();
    current.soul = soul.clone();
    current.instructions = format!("## Lo suyo\n\n- {}", steps.join("\n- "));
    let mut adjusting = wish(PHRASE);
    adjusting.change = Some("Llámalo de otra forma".into());
    adjusting.current = Some(current.clone());
    let reply = |soul: &str, steps: &[String]| {
        let mut reply = answer();
        reply["personalidad"] = soul.into();
        reply["instrucciones"] = json!(steps);
        hub.read_draft(&reply.to_string(), &adjusting, &choices())
    };

    // Lo que vuelve igual se queda con sus líneas; lo que cambia, entero y con sus enlaces.
    let mut whole = vec!["## Lo suyo".to_owned()];
    whole.extend(steps.clone());
    let (same, _) = reply(&soul, &whole).unwrap();
    assert_eq!(
        (&same.soul, &same.instructions),
        (&current.soul, &current.instructions)
    );
    let (changed, _) = reply(&format!("{soul} Y vas al grano."), &steps[1..]).unwrap();
    for part in ["<nombre>", "https://ejemplo.invalid/tarifas", "al grano."] {
        assert!(changed.soul.contains(part), "{part}: {}", changed.soul);
    }
    assert_eq!(changed.instructions.lines().count(), 13);
    assert!(changed.instructions.contains("equipo14@ejemplo.invalid"));
    assert!(!changed.instructions.contains('…') && !changed.soul.contains('…'));

    // Lo que el modelo añade por su cuenta sigue filtrado.
    let (added, _) = reply("Mira https://otro.invalid <b>ya</b>", &steps).unwrap();
    assert_eq!(added.soul, "Mira ya");

    // Si no cabe, se dice: no se recorta.
    let long = "a ".repeat(MAX_BOT_DRAFT_TEXT_BYTES);
    assert_eq!(reply(&long, &steps).unwrap_err(), Some(TOO_LONG));
    assert_eq!(reply(&long.repeat(3), &steps).unwrap_err(), Some(TOO_LONG));
}

#[tokio::test]
async fn without_a_choice_or_with_another_one_nothing_is_sent() {
    let server = server(says(&answer().to_string()), 0).await;
    let hub = hub_with(&server).await;
    let expecting = |engine: &str| Request::DraftBot {
        request_id: Uuid::now_v7(),
        phrase: PHRASE.into(),
        expected_engine: Some(engine.into()),
        current: None,
        change: None,
    };
    assert_eq!(
        reason(&hub, expecting("claude")).await,
        BotDraftFailure::EngineChanged
    );
    choose(&hub, "ollama:ausente").await;
    assert_eq!(
        reason(&hub, request(PHRASE)).await,
        BotDraftFailure::EngineUnavailable
    );
    hub.set_utility_model(UtilityUse::General, UtilityChoice::None)
        .await
        .unwrap();
    assert_eq!(
        reason(&hub, request(PHRASE)).await,
        BotDraftFailure::NoEngine
    );
    for phrase in [
        "  \u{200b} ".to_owned(),
        "a".repeat(MAX_BOT_DRAFT_PHRASE_CHARS + 1),
    ] {
        assert!(matches!(
            hub.handle(request(&phrase)).await.0,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
    }
}

#[tokio::test]
async fn provider_failures_are_told_apart() {
    let quota = ResponseTemplate::new(429).set_body_string(
        r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#,
    );
    let limited = server(quota, 1).await;
    let hub = hub_with(&limited).await;
    assert_eq!(reason(&hub, request(PHRASE)).await, BotDraftFailure::Quota);

    let chatty = server(says("Claro, te lo preparo."), 1).await;
    let hub = hub_with(&chatty).await;
    assert_eq!(
        reason(&hub, request(PHRASE)).await,
        BotDraftFailure::Malformed
    );
}

#[tokio::test(start_paused = true)]
async fn a_slow_engine_runs_out_of_time() {
    let hub = Hub::for_tests_with(|c| {
        c.utility_engine = Some("fake".into());
        c.fake_delay = Duration::from_secs(5);
    });
    assert_eq!(
        reason(&hub, request(PHRASE)).await,
        BotDraftFailure::Timeout
    );
}

#[tokio::test]
async fn cancelling_stops_it_even_before_it_starts() {
    let slow = says(&answer().to_string()).set_delay(Duration::from_secs(30));
    let server = server(slow, 1).await;
    let hub = hub_with(&server).await;
    let id = Uuid::now_v7();
    let ask_for = |id| Request::DraftBot {
        request_id: id,
        phrase: PHRASE.into(),
        expected_engine: None,
        current: None,
        change: None,
    };
    let running = tokio::spawn({
        let hub = hub.clone();
        async move { reason(&hub, ask_for(id)).await }
    });
    while server.received_requests().await.unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(matches!(
        hub.handle(ask_for(id)).await.0,
        Reply::Error {
            code: ErrorCode::Conflict,
            ..
        }
    ));
    hub.handle(Request::CancelBotDraft { request_id: id }).await;
    let result = tokio::time::timeout(Duration::from_secs(5), running).await;
    assert_eq!(result.unwrap().unwrap(), BotDraftFailure::Cancelled);
    assert!(lock(&hub.bot_drafts.0).is_empty());

    let early = Uuid::now_v7();
    hub.handle(Request::CancelBotDraft { request_id: early })
        .await;
    assert_eq!(
        reason(&hub, ask_for(early)).await,
        BotDraftFailure::Cancelled
    );
    for _ in 0..200 {
        hub.cancel_bot_draft(Uuid::now_v7());
    }
    assert!(lock(&hub.bot_drafts.0).len() <= MAX_ACTIVE * 8);
}

/// Como Claude Code: lee ficheros salvo que lleve tope de coste.
struct Cli {
    cost_limit: bool,
    turn: Mutex<Option<Turn>>,
}

impl Engine for Cli {
    fn name(&self) -> &'static str {
        "claude"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn cost_limit(&self) -> bool {
        self.cost_limit
    }
    fn start(
        &self,
        turn: Turn,
    ) -> futures_util::future::BoxFuture<'_, Result<EngineStream, EngineError>> {
        *lock(&self.turn) = Some(turn);
        Box::pin(async {
            let (tx, stream) = EngineStream::channel();
            tokio::spawn(async move {
                let limited = EngineEvent::UsageLimited {
                    resets_at_ms: None,
                    detail: String::new(),
                };
                let _ = tx.send(limited).await;
                let _ = tx.send(EngineEvent::Error("límite".into())).await;
            });
            Ok(stream)
        })
    }
}

#[tokio::test]
async fn a_cli_goes_without_tools_session_or_folder_and_its_limit_is_noticed() {
    let hub = Hub::for_tests();
    let cli = |cost_limit| Cli {
        cost_limit,
        turn: Mutex::default(),
    };
    assert!(!hub.draft_isolated(&cli(false)), "leería ficheros");
    assert!(hub.draft_isolated(&cli(true)));
    let engine = Arc::new(cli(true));
    let limited = AtomicBool::new(false);
    let result = hub
        .utility_draft_call(
            engine.clone(),
            SYSTEM,
            "{}",
            Duration::from_secs(5),
            &limited,
        )
        .await;
    assert!(result.is_err() && limited.load(Ordering::Relaxed));
    let turn = lock(&engine.turn).take().unwrap();
    assert!(turn.max_cost_micros.is_some() && turn.read_only && !turn.write_access);
    assert!(
        turn.session_id.is_none() && turn.mcp_servers.is_empty() && turn.attachments.is_empty()
    );
    let cwd = turn.cwd.unwrap();
    assert!(
        cwd.starts_with(&hub.config.data_dir) && !cwd.exists(),
        "carpeta vacía y ya borrada"
    );
}
