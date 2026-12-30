use std::path::Path;
use std::time::Duration;

use omabot_engines::{CodexConfig, CodexEngine};
use omabot_proto::{
    Author, BotProposalState, CAP_COORDINATION, QuestionState, Reply, Request, TimelineItem,
};
use serde_json::{Value, json};

use super::super::{After, TurnStatus};
use super::*;

const BLOCKED: &str = "Codex ha bloqueado «lista» de «notas». No lo ha bloqueado omaBOT.";

/// Codex sintético: `app-server` da la configuración y las herramientas; `exec` llama a la que
/// diga ./herramienta y, como codex-cli 0.177.1, la rechaza si no lleva su aprobación. Guarda en
/// ./ordenes los argumentos de cada `exec`.
const DOBLE: &str = r#"#!/bin/sh
set -eu
d=$(dirname "$0")
case "$1" in
app-server)
    echo x >> "$d/comprobaciones"
    ajuste=
    for a do case "$a" in mcp_servers.notas.tools=*)
        ajuste=',"tools":{"lista":{"approval_mode":"approve"}}' ;; esac; done
    while IFS= read -r l; do
        id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
        case "$l" in
        *'"initialize"'*) r="{\"userAgent\":\"omabot/$(cat "$d/version") (prueba)\"}" ;;
        *'"config/read"'*) r="{\"config\":{\"mcp_servers\":{\"notas\":{\"enabled\":true$ajuste}}}}" ;;
        *'"mcpServerStatus/list"'*) r='{"data":[{"name":"notas","serverInfo":{"name":"n"},"toolsError":'"$(cat "$d/fallo")"',"tools":{"lista":{"annotations":{'"$(cat "$d/declara")"'}},"escribe":{"annotations":{"readOnlyHint":false}}}}]}' ;;
        *) continue ;;
        esac
        printf '{"id":%s,"result":%s}\n' "$id" "$r"
    done ;;
exec)
    cat > /dev/null
    t=$(cat "$d/herramienta")
    fin='"error":{"message":"MCP tool call requires approval, but approval policy is never"},"status":"failed"'
    for a do
        printf '%s\n' "$a" >> "$d/ordenes"
        case "$a" in mcp_servers.notas.tools=*"\"$t\"={approval_mode=\"approve\"}"*)
            fin='"error":null,"status":"completed"' ;; esac
    done
    echo '{"type":"thread.started","thread_id":"hilo-ficticio"}'
    i="\"id\":\"i\",\"type\":\"mcp_tool_call\",\"server\":\"notas\",\"tool\":\"$t\",\"arguments\":{}"
    echo "{\"type\":\"item.started\",\"item\":{$i,\"status\":\"in_progress\"}}"
    echo "{\"type\":\"item.completed\",\"item\":{$i,$fin}}"
    echo '{"type":"item.completed","item":{"id":"m","type":"agent_message","text":"Listo."}}'
    echo '{"type":"turn.completed","usage":{}}' ;;
esac
"#;

struct Lab {
    hub: Arc<Hub>,
    bot: Bot,
    dir: tempfile::TempDir,
}

impl Lab {
    fn new() -> Self {
        let hub = Hub::for_tests();
        let mut bot = hub.test_bot("Agenda", &[CAP_COORDINATION]);
        bot.engine = ENGINE_CODEX.into();
        let spec = omabot_proto::BotSpec::from(&bot);
        hub.db(|s| s.update_bot(bot.id, &spec)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("codex");
        crate::test_scripts::write_executable(&program, DOBLE);
        let lab = Self { hub, bot, dir };
        lab.write("version", "0.177.1");
        lab.write("herramienta", "lista");
        lab.write("declara", r#""readOnlyHint":true"#);
        lab.write("fallo", "null");
        lab.engine();
        lab
    }

    /// El motor se vuelve a construir cuando cambia la configuración del bot.
    fn engine(&self) {
        let engine = CodexEngine::new(CodexConfig {
            program: self.dir.path().join("codex"),
            ..Default::default()
        });
        lock(&self.hub.engines).insert(self.bot.id, Arc::new(engine));
    }

    /// Acepta la única propuesta pendiente y devuelve su motivo.
    fn accept(&self) -> String {
        let pending = self.hub.bot_proposals(false, Some(self.bot.id)).unwrap();
        assert_eq!(pending.len(), 1);
        self.hub.accept_bot_proposal(pending[0].id).unwrap();
        self.engine();
        pending[0].reason.clone()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn rules(&self, rules: &[(Effect, &str)]) {
        let rules = rules
            .iter()
            .map(|(e, r)| PermissionRule::parse(*e, r).unwrap())
            .collect();
        self.hub.set_permission_rules(self.bot.id, rules).unwrap();
        self.engine();
    }

    /// Un turno de la persona. Devuelve los argumentos con los que se lanzó Codex.
    async fn say(&self) -> String {
        self.turn(|_| {}).await
    }

    async fn turn(&self, before: impl FnOnce(TurnId)) -> String {
        let _ = std::fs::remove_file(self.dir.path().join("ordenes"));
        let (reply, after) = self
            .hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: self.bot.channel_id.unwrap().to_string(),
                text: "Mira la lista".into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        before(reply_id);
        self.hub.clone().run_turn(job).await;
        let (_, status) = self
            .hub
            .await_turn(reply_id, Duration::from_secs(10))
            .await
            .unwrap();
        assert!(matches!(status, TurnStatus::Done { .. }), "{status:?}");
        self.read("ordenes")
    }

    fn notes(&self) -> Vec<String> {
        self.hub
            .db(|s| s.recent_messages(self.bot.channel_id.unwrap(), 100))
            .unwrap()
            .into_iter()
            .filter(|m| matches!(m.author, Author::System))
            .map(|m| m.text)
            .collect()
    }

    /// Espera a que haya `n` avisos (se escriben fuera del turno).
    async fn wait_notes(&self, n: usize) -> Vec<String> {
        for _ in 0..200 {
            if self.notes().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let notes = self.notes();
        assert_eq!(notes.len(), n, "{notes:?}");
        notes
    }

    /// Espera a que terminen las comprobaciones en curso.
    async fn settle(&self) {
        let mut last = usize::MAX;
        loop {
            let now = self.read("comprobaciones").len();
            if now == last {
                return;
            }
            last = now;
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
    }

    /// Llama a una herramienta de omaBOT como lo haría el bot.
    async fn call(&self, name: &str, args: Value) -> String {
        let session = self.hub.tools.open_session_with(&self.bot, false).unwrap();
        let token = omabot_proto::ToolToken::new(&session.server().env[0].1);
        let request = Request::ToolCall {
            token,
            bot_id: self.bot.id,
            name: name.into(),
            args,
        };
        format!("{:?}", self.hub.tools.handle(&self.hub, request).await)
    }
}

fn granted(args: &str) -> bool {
    args.contains(r#"mcp_servers.notas.tools={"lista"={approval_mode="approve"}}"#)
}

fn last_result(lab: &Lab) -> (String, bool) {
    lab.hub
        .db(|s| s.bot_timeline(lab.bot.id, None, 50))
        .unwrap()
        .0
        .into_iter()
        .rev()
        .find_map(|e| match e.item {
            TimelineItem::Tool {
                tool,
                result: Some(result),
                is_error,
                ..
            } if tool == "mcp_tool_call" => Some((result, is_error)),
            _ => None,
        })
        .unwrap()
}

#[tokio::test]
async fn accepting_the_permission_unblocks_only_that_tool_until_it_is_removed() {
    let lab = Lab::new();
    // Bloqueada: el aviso dice quién y deja una propuesta para esa herramienta.
    assert!(!lab.say().await.contains("approve\"}}"));
    let notes = lab.wait_notes(1).await;
    assert!(notes[0].starts_with(BLOCKED), "{notes:?}");
    assert!(notes[0].contains("Falta tu permiso"), "{notes:?}");
    let (result, is_error) = last_result(&lab);
    assert!(
        is_error && result.starts_with("Codex ha bloqueado"),
        "{result}"
    );
    let pending = lab.hub.bot_proposals(false, Some(lab.bot.id)).unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].reason.contains("solo consulta"));

    // Aceptada: vale en el siguiente mensaje y no hay más avisos.
    lab.hub.accept_bot_proposal(pending[0].id).unwrap();
    lab.engine();
    let rules = lab.hub.permission_rules(lab.bot.id).unwrap();
    assert_eq!(rules[0].describe(), "allow mcp__notas__lista");
    let args = lab.say().await;
    assert!(granted(&args), "{args}");
    assert!(!args.contains("mcp_servers.notas.default_tools"));
    assert!(!last_result(&lab).1);
    lab.settle().await;
    lab.wait_notes(1).await;

    // Quitada: el siguiente lanzamiento ya no la lleva, y se vuelve a explicar.
    lab.rules(&[]);
    assert!(!granted(&lab.say().await));
    lab.wait_notes(2).await;
}

#[tokio::test]
async fn the_same_block_is_not_asked_again_until_something_changes() {
    let lab = Lab::new();
    lab.say().await;
    lab.wait_notes(1).await;
    let pending = lab.hub.bot_proposals(false, Some(lab.bot.id)).unwrap();
    lab.hub.reject_bot_proposal(pending[0].id).unwrap();
    lab.say().await;
    lab.settle().await;
    lab.wait_notes(1).await;
    let all = lab.hub.bot_proposals(true, Some(lab.bot.id)).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].state, BotProposalState::Rejected);
    // Otra versión de Codex: se vuelve a explicar.
    lab.write("version", "0.178.0");
    lab.say().await;
    lab.wait_notes(2).await;
}

#[tokio::test]
async fn a_tool_that_writes_or_an_old_codex_is_never_offered() {
    let lab = Lab::new();
    lab.write("herramienta", "escribe");
    // Ni siquiera con la regla puesta.
    lab.rules(&[(Effect::Allow, "mcp__notas__escribe")]);
    assert!(!lab.say().await.contains("notas"));
    let notes = lab.wait_notes(1).await;
    assert!(
        notes[0].contains("declara que esta herramienta puede cambiar cosas"),
        "{notes:?}"
    );
    assert!(notes[0].contains("Codex (app-server)"), "{notes:?}");

    let lab = Lab::new();
    lab.write("version", "0.150.0");
    lab.say().await;
    let notes = lab.wait_notes(1).await;
    assert!(notes[0].contains("Actualiza Codex"), "{notes:?}");
    assert!(lab.hub.bot_proposals(false, None).unwrap().is_empty());
}

#[tokio::test]
async fn tainted_or_unattended_turns_do_not_carry_the_permission() {
    let lab = Lab::new();
    lab.rules(&[(Effect::Allow, "mcp__notas__lista")]);
    let args = lab
        .turn(|turn| {
            lab.hub.born_reading(
                turn,
                super::super::outflow::Read::direct(super::super::outflow::Source::Web),
                Some("leyó una web".into()),
            );
        })
        .await;
    assert!(!granted(&args), "{args}");
    let notes = lab.wait_notes(1).await;
    assert!(notes[0].contains("Tu permiso está puesto"), "{notes:?}");

    let engine = CodexEngine::new(CodexConfig {
        program: lab.dir.path().join("codex"),
        ..Default::default()
    });
    let launch = |origin, attended, read_only| {
        let turn_id = omabot_store::new_id();
        lab.hub.begin_origin(turn_id, origin);
        let turn = Turn {
            read_only,
            ..Default::default()
        };
        let (hub, bot, engine) = (&lab.hub, &lab.bot, &engine);
        let channel = hub
            .db(|s| s.find_channel(&bot.channel_id.unwrap().to_string()))
            .unwrap()
            .unwrap();
        async move {
            hub.codex_mcp_launch(bot, &channel, engine, &turn, turn_id, attended)
                .await
                .grants
                .len()
        }
    };
    assert_eq!(launch(TurnOrigin::Person, true, false).await, 1);
    assert_eq!(launch(TurnOrigin::Person, false, false).await, 0);
    assert_eq!(launch(TurnOrigin::Person, true, true).await, 0);
    for origin in TurnOrigin::ALL {
        if origin != TurnOrigin::Person {
            assert_eq!(launch(origin, true, false).await, 0, "{origin:?}");
        }
    }
}

/// #1777: el encargo de la bandeja lleva la concesión solo si no trae texto ajeno.
#[tokio::test]
async fn an_inbox_order_carries_the_permission_only_without_foreign_text() {
    use omabot_proto::work_inbox::{Action, Item, Priority, State};
    for (id, carries) in [("#4217", true), ("T-1", false)] {
        let lab = Lab::new();
        let mut bot = lab.bot.clone();
        bot.capabilities = vec![omabot_proto::CAP_WORK_INBOX.into()];
        let spec = omabot_proto::BotSpec::from(&bot);
        lab.hub.db(|s| s.update_bot(bot.id, &spec)).unwrap();
        lab.rules(&[(Effect::Allow, "mcp__notas__lista")]);
        let item = Item {
            id: id.into(),
            title: "Zanahoria".into(),
            state: State::Pending,
            priority: Priority::Normal,
            group: None,
            detail: None,
            url: None,
            date: None,
        };
        lab.hub.publish_work_inbox(&bot, &[item]).unwrap();
        let (reply, _) = lab
            .hub
            .handle(Request::WorkInboxAsk {
                bot_id: bot.id,
                item_id: id.into(),
                action: Action::Done,
            })
            .await;
        assert!(matches!(reply, Reply::WorkInbox { .. }), "{reply:?}");
        let mut finished = false;
        for _ in 0..400 {
            let inbox = lab.hub.db(|s| s.work_inbox_get(bot.id)).unwrap().unwrap();
            finished = inbox.requests[0].failure.is_some();
            if finished {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(finished, "{id}: el turno no termina");
        let args = lab.read("ordenes");
        assert_eq!(granted(&args), carries, "{id}: {args}");
        // Lo que devuelve Codex: completada o bloqueada.
        assert_eq!(last_result(&lab).1, !carries, "{id}");
    }
}

#[tokio::test]
async fn what_a_granted_tool_brings_counts_as_outside_content() {
    let lab = Lab::new();
    lab.rules(&[(Effect::Allow, "mcp__notas__lista")]);
    let turn = std::cell::Cell::new(None);
    lab.turn(|id| turn.set(Some(id))).await;
    let read = lab.hub.stored_reading(turn.get().unwrap()).unwrap();
    assert!(read.0.outside(), "{read:?}");
}

#[test]
fn only_an_exact_and_unrestricted_rule_is_a_candidate() {
    let rules = |list: &[(Effect, &str)]| -> Vec<PermissionRule> {
        list.iter()
            .map(|(e, r)| PermissionRule::parse(*e, r).unwrap())
            .collect()
    };
    let allow = (Effect::Allow, "mcp__notas__lista");
    assert_eq!(candidates(&rules(&[allow])), ["mcp__notas__lista"]);
    for tool in [
        "mcp__notas__*",
        "mcp__*__lista",
        "mcp__*",
        "*",
        "mcp__notas",
        "mcp__notas__lista(dato)",
        "mcp__notas__lista(*)",
        "mcp__notas__lista @bot",
        "mcp__omabot__bot_send",
        "Bash",
    ] {
        assert!(
            candidates(&rules(&[(Effect::Allow, tool)])).is_empty(),
            "{tool}"
        );
    }
    // Cualquier regla que la recorte, aunque sea para unos datos, la deja fuera.
    for (effect, rule) in [
        (Effect::Deny, "mcp__notas__lista"),
        (Effect::Ask, "mcp__*"),
        (Effect::Review, "*"),
        (Effect::Deny, "mcp__notas__lista(privado*)"),
        (Effect::Ask, "MCP__NOTAS__LISTA @persona"),
    ] {
        assert!(
            candidates(&rules(&[allow, (effect, rule)])).is_empty(),
            "{rule}"
        );
    }
    assert_eq!(
        candidates(&rules(&[allow, (Effect::Deny, "mcp__otro__*")])).len(),
        1
    );
}

#[tokio::test]
async fn the_bot_cannot_ask_for_a_permission_that_would_do_nothing() {
    let lab = Lab::new();
    let ask = |question: &str, approval: Option<&str>| {
        let approval = approval.map(|action| Approval {
            action: action.into(),
            scope: String::new(),
        });
        lab.hub
            .useless_codex_card(&lab.bot, question, approval.as_ref())
    };
    for action in [
        "mcp__notas__lista",
        "tool:mcp__notas__lista",
        "MCP__Notas__Lista",
    ] {
        assert!(ask("¿Puedo?", Some(action)).is_some(), "{action}");
    }
    assert!(
        ask("¿Permites usar lista?", None).is_none(),
        "aún no hay bloqueo"
    );
    lab.say().await;
    assert!(ask("¿Me permites usar lista?", None).is_some());
    assert!(ask("¿Sigo?", Some("lista")).is_some());
    // Otras preguntas siguen llegando.
    for question in ["¿Qué lista prefieres?", "¿Permites usar listados?"] {
        assert!(ask(question, None).is_none(), "{question}");
    }
    assert!(ask("¿Publico?", Some("deploy_preview")).is_none());
    // Por la herramienta de verdad: sin tarjeta.
    let error = lab
        .call(
            "ask_human",
            json!({"question": "¿Puedo usarla?", "approval": {"action": "mcp__notas__lista"}}),
        )
        .await;
    assert!(error.contains("no desbloquearía"), "{error}");
    let cards = lab.hub.db(|s| s.list_questions(false)).unwrap();
    assert!(cards.iter().all(|q| q.state != QuestionState::Pending));
    // Con un motor que sí pregunta, no se toca.
    let mut other = lab.bot.clone();
    other.engine = "codex-app".into();
    assert!(
        lab.hub
            .useless_codex_card(&other, "¿Me permites usar lista?", None)
            .is_none()
    );
}

#[tokio::test]
async fn combining_two_servers_is_told_in_the_permission() {
    let lab = Lab::new();
    lab.rules(&[(Effect::Allow, "mcp__agenda__busca")]);
    lab.say().await;
    lab.wait_notes(1).await;
    let pending = lab.hub.bot_proposals(false, Some(lab.bot.id)).unwrap();
    assert!(
        pending[0].reason.contains("ya tiene permitido «agenda»"),
        "{}",
        pending[0].reason
    );
}

fn add(rule: &str) -> BotPatch {
    BotPatch {
        add_permissions: vec![PermissionRule::parse(Effect::Allow, rule).unwrap()],
        ..Default::default()
    }
}

#[tokio::test]
async fn an_unclear_tool_needs_a_warned_yes_and_stops_when_it_starts_writing() {
    let lab = Lab::new();
    lab.write("declara", "");
    assert!(!granted(&lab.say().await));
    let notes = lab.wait_notes(1).await;
    assert!(notes[0].contains("no aclara si solo consulta"), "{notes:?}");
    // El aviso, delante del todo en lo que se acepta, y a la vista en el cambio.
    let pending = lab.hub.bot_proposals(false, Some(lab.bot.id)).unwrap();
    assert!(pending[0].sensitive());
    assert!(pending[0].changes[0].added[0].ends_with("(podría cambiar datos)"));
    let reason = lab.accept();
    assert!(
        reason.starts_with(
            "«lista» de «notas» no aclara si solo consulta: también podría cambiar datos. Si la \
             permites, Agenda podrá usarla sin preguntarte cada vez."
        ),
        "{reason}"
    );
    assert!(granted(&lab.say().await));

    // Pasa a declarar que escribe: el permiso ya no vale, y se dice una vez.
    lab.write("declara", r#""readOnlyHint":false"#);
    lab.write("version", "0.177.2");
    for _ in 0..2 {
        assert!(!granted(&lab.say().await));
        lab.settle().await;
        let notes = lab.wait_notes(2).await;
        assert!(notes[1].contains("no vale en este mensaje"), "{notes:?}");
        assert!(notes[1].contains("puede cambiar cosas"), "{notes:?}");
    }
}

#[tokio::test]
async fn a_rule_from_before_the_warning_does_not_open_an_unclear_tool() {
    let lab = Lab::new();
    lab.write("declara", "");
    lab.rules(&[(Effect::Allow, "mcp__notas__lista @persona")]);
    assert!(!granted(&lab.say().await));
    let notes = lab.wait_notes(1).await;
    assert!(notes[0].contains("no lo avisaba"), "{notes:?}");
    lab.accept();
    // La sustituye, sin ensanchar para quién vale.
    let rules = lab.hub.permission_rules(lab.bot.id).unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].origins, [TurnOrigin::Person]);
    assert!(rules[0].accepts_undeclared());
    assert!(granted(&lab.say().await));
}

#[tokio::test]
async fn a_read_only_tool_that_stops_saying_so_needs_the_warning() {
    let lab = Lab::new();
    lab.rules(&[(Effect::Allow, "mcp__notas__lista")]);
    assert!(granted(&lab.say().await));
    lab.write("declara", "");
    lab.write("version", "0.177.2");
    assert!(!granted(&lab.say().await));
    let notes = lab.wait_notes(1).await;
    assert!(notes[0].contains("no aclara si solo consulta"), "{notes:?}");
}

#[test]
fn the_warned_yes_is_only_for_its_tool() {
    let mut rule = PermissionRule::new(Effect::Allow, "mcp__notas__lista", "");
    assert!(!rule.accepts_undeclared());
    rule.note = Some(PermissionRule::undeclared_note("mcp__notas__lista"));
    assert!(rule.accepts_undeclared());
    for (tool, scope) in [
        ("mcp__notas__borra", ""),
        ("mcp__notas__*", ""),
        ("mcp__notas__lista", "dato"),
        ("Bash", ""),
    ] {
        let other = PermissionRule {
            tool: tool.into(),
            scope: scope.into(),
            ..rule.clone()
        };
        assert!(!other.accepts_undeclared(), "{tool}");
    }
}

#[tokio::test]
async fn a_server_that_does_not_answer_does_not_stop_the_message() {
    let lab = Lab::new();
    lab.rules(&[(Effect::Allow, "mcp__notas__lista")]);
    lab.write("fallo", r#""no arranca""#);
    for _ in 0..2 {
        assert!(!granted(&lab.say().await));
        lab.settle().await;
        let notes = lab.wait_notes(1).await;
        assert!(notes[0].contains("no vale en este mensaje"), "{notes:?}");
        assert!(notes[0].contains("no ha respondido"), "{notes:?}");
    }
}

#[tokio::test]
async fn a_bot_proposal_for_an_unclear_tool_carries_the_warning() {
    let lab = Lab::new();
    lab.write("declara", "");
    let engine = CodexEngine::new(CodexConfig {
        program: lab.dir.path().join("codex"),
        ..Default::default()
    });
    let mut patch = add("mcp__notas__lista");
    let wanted = vec![(0, patch.add_permissions[0].clone())];
    let no = |_: &PermissionRule, why: &str| why.to_owned();
    let reason = lab
        .hub
        .advise_codex_rules(&lab.bot, &engine, &mut patch, &wanted, "x".repeat(490), no)
        .await
        .unwrap();
    assert!(
        reason.starts_with("«lista» de «notas» no aclara"),
        "{reason}"
    );
    assert_eq!(
        reason.chars().count(),
        omabot_proto::MAX_BOT_PROPOSAL_REASON_CHARS
    );
    lab.hub
        .propose_bot_update(&lab.bot, "Agenda", patch, &reason)
        .unwrap();
    lab.accept();
    assert!(lab.hub.permission_rules(lab.bot.id).unwrap()[0].accepts_undeclared());
}

#[test]
fn the_warning_is_never_cut_from_a_proposal() {
    assert_eq!(with_warning("motivo", ""), "motivo");
    let long = with_warning(&"á".repeat(600), " Ojo: aviso.");
    assert_eq!(
        long.chars().count(),
        omabot_proto::MAX_BOT_PROPOSAL_REASON_CHARS
    );
    assert!(long.ends_with(" Ojo: aviso."));
}

#[tokio::test]
async fn a_proposed_rule_is_checked_before_reaching_the_person() {
    let lab = Lab::new();
    let checked = |rule: &'static str, engine: Option<&str>| {
        let mut patch = add(rule);
        patch.engine = engine.map(str::to_owned);
        let hub = lab.hub.clone();
        async move {
            hub.check_codex_rule_proposal("Agenda", &mut patch, "Motivo.".into())
                .await
        }
    };
    for rule in ["mcp__notas__*", "mcp__notas__lista(dato)"] {
        let error = checked(rule, None).await.unwrap_err();
        assert!(error.contains("nombre exacto"), "{error}");
    }
    // Lo demás no se toca: ni otras reglas ni otros motores.
    for (rule, engine) in [
        ("Bash(git status)", None),
        ("mcp__omabot__bot_send", None),
        ("mcp__notas__*", Some("codex-app")),
    ] {
        assert_eq!(checked(rule, engine).await, Ok("Motivo.".into()), "{rule}");
    }
    let reply = lab
        .call(
            "bot_update",
            json!({"bot": "Agenda", "reason": "Para mirar la lista.",
                "add_permissions": [{"effect": "allow", "rule": "mcp__notas__*"}]}),
        )
        .await;
    assert!(reply.contains("No le he pedido ese permiso"), "{reply}");
    assert!(lab.hub.bot_proposals(true, None).unwrap().is_empty());
}

/// Con el Codex de verdad y un servidor MCP ficticio. No abre ninguna conversación: ni modelo, ni
/// cuota, ni cuenta.
#[tokio::test]
#[ignore = "usa el Codex instalado"]
async fn humo_codex_real_reconoce_la_herramienta() {
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("servidor");
    crate::test_scripts::write_executable(
        &server,
        r#"#!/bin/sh
while IFS= read -r l; do
    id=$(printf '%s' "$l" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$l" in
    *'"initialize"'*) r='{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"n","version":"1"}}' ;;
    *'"tools/list"'*) r='{"tools":[{"name":"lee","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}},{"name":"muda","inputSchema":{"type":"object"}},{"name":"borra","inputSchema":{"type":"object"},"annotations":{"destructiveHint":true}}]}' ;;
    *) [ -n "$id" ] || continue
       printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"no"}}\n' "$id"; continue ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$r"
done
"#,
    );
    let home = dir.path().join("casa");
    std::fs::create_dir(&home).unwrap();
    let config = format!("[mcp_servers.notas]\ncommand = \"{}\"\n", server.display());
    std::fs::write(home.join("config.toml"), &config).unwrap();
    let engine = CodexEngine::new(CodexConfig {
        home: Some(home.clone()),
        ..Default::default()
    });
    let turn = Turn {
        cwd: Some(Path::new(dir.path()).to_path_buf()),
        ..Default::default()
    };
    let wanted = [
        "mcp__notas__LEE",
        "mcp__notas__muda",
        "mcp__notas__borra",
        "mcp__otro__lee",
    ]
    .map(String::from);
    let check = engine
        .check_mcp_tools(&turn, &wanted, false)
        .unwrap()
        .await
        .unwrap();
    assert_eq!(
        check.tools,
        [
            Ok(McpOffer {
                tool: McpToolRef::new("notas", "lee").unwrap(),
                declares_read_only: true
            }),
            Ok(McpOffer {
                tool: McpToolRef::new("notas", "muda").unwrap(),
                declares_read_only: false
            }),
            Err(McpRefusal::Writes),
            Err(McpRefusal::NoServer),
        ]
    );
    // La configuración de la persona queda como estaba.
    let after = std::fs::read_to_string(home.join("config.toml")).unwrap();
    assert_eq!(after, config);
}
