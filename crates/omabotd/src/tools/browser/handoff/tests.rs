use omabot_proto::{Bot, BotState, CAP_BROWSER, CAP_OMABOT_PING, Event, Question, Reply, Request};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, path},
};

use super::*;
use crate::{
    hub::{After, EventRx, Hub},
    tools::{err_result, ok_result},
};

const SITE: &str = "http://sesion.invalid/entrada";
const OPENED_AND_CLOSED: &str = "Browser.setDownloadBehavior\nTarget.createTarget\n\
    Browser.getWindowForTarget\nBrowser.close\n";
const EVENT_TIMEOUT: Duration = Duration::from_secs(8);

struct DeadlineWatchdog {
    cancel: Option<std::sync::mpsc::Sender<()>>,
    clock_guard: Option<tokio::task::JoinHandle<()>>,
}

impl DeadlineWatchdog {
    fn stop_clock(&mut self) {
        if let Some(clock_guard) = self.clock_guard.take() {
            clock_guard.abort();
        }
    }

    fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

impl Drop for DeadlineWatchdog {
    fn drop(&mut self) {
        self.stop_clock();
        self.cancel();
    }
}

async fn event<T>(events: &mut EventRx, f: impl Fn(Event) -> Option<T>) -> T {
    tokio::time::timeout(EVENT_TIMEOUT, async { event_wait(events, f).await })
        .await
        .expect("evento del traspaso")
}

async fn event_wait<T>(events: &mut EventRx, f: impl Fn(Event) -> Option<T>) -> T {
    loop {
        if let Some(result) = f(events.recv().await.unwrap()) {
            return result;
        }
    }
}

async fn card(events: &mut EventRx, button: &str) -> Question {
    event(events, |e| match e {
        Event::QuestionAsked { question }
            if question.options.iter().any(|option| option == button) =>
        {
            assert_eq!(question.approval.as_ref().unwrap().action, HANDOFF_QUESTION);
            assert!(!question.grantable);
            assert!(!question.question.contains("/entrada"));
            Some(question)
        }
        _ => None,
    })
    .await
}

async fn card_wait(events: &mut EventRx, button: &str) -> Question {
    event_wait(events, |e| match e {
        Event::QuestionAsked { question }
            if question.options.iter().any(|option| option == button) =>
        {
            assert_eq!(question.approval.as_ref().unwrap().action, HANDOFF_QUESTION);
            assert!(!question.grantable);
            assert!(!question.question.contains("/entrada"));
            Some(question)
        }
        _ => None,
    })
    .await
}

async fn reply(hub: &Hub, q: &Question, answer: &str) -> Reply {
    hub.handle(Request::AnswerQuestion {
        id: q.id,
        answer: answer.into(),
        grant: None,
    })
    .await
    .0
}

async fn running_turn(hub: &Arc<Hub>, bot: &Bot) -> TurnId {
    let mut events = hub.subscribe();
    let (reply, after) = hub
        .handle(Request::SendMessage {
            channel: bot.channel_id.unwrap().to_string(),
            text: "/espera-sordo 60".into(),
            attachments: vec![],
            mode: Default::default(),
            client_id: None,
            in_reply_to: None,
            effort: None,
        })
        .await;
    let (Reply::MessageAccepted { reply_id, .. }, After::RunTurn(job)) = (reply, after) else {
        panic!("esperaba un turno");
    };
    tokio::spawn(hub.clone().run_turn(job));
    event(&mut events, |e| match e {
        Event::BotStateChanged {
            bot_id,
            state: BotState::Working,
        } if bot_id == bot.id => Some(()),
        _ => None,
    })
    .await;
    reply_id
}

fn start(
    hub: &Arc<Hub>,
    bot: &Bot,
    host: Arc<BrowserHost>,
    turn: TurnId,
) -> tokio::task::JoinHandle<Result<ToolOutput, String>> {
    let ctx = ToolCtx {
        bot: bot.clone(),
        hub: hub.clone(),
        authenticated_turn: None,
        round: false,
    };
    // El registro MCP adquiere el cerrojo del hub antes de invocar el manejador.
    tokio::spawn(async move {
        let _call = ctx.hub.browser.admit_tool(ctx.bot.id, true)?;
        let result = run(
            &ctx,
            &host,
            turn,
            Handoff {
                url: SITE.into(),
                reason: Reason::Login,
                purpose: Some("ver la «factura»\nde diciembre".into()),
            },
        )
        .await;
        ctx.hub.browser_handoff_working(ctx.bot.id, turn);
        result
    })
}

/// Doble deliberadamente estricto: no permite adjuntarse, leer, evaluar JS ni capturar.
fn visible_double(root: &Path) -> PathBuf {
    let p = root.join("chromium-doble");
    crate::test_scripts::write_executable(
        &p,
        r#"#!/usr/bin/env python3
import json, socket, sys
from pathlib import Path
profile = Path(next(s.split('=', 1)[1] for s in sys.argv if s.startswith('--user-data-dir=')))
assert '--headless' not in sys.argv
assert '--remote-debugging-pipe' in sys.argv
with open(3, 'rb', buffering=0) as src, open(4, 'wb', buffering=0) as dst:
    steps = ['Browser.setDownloadBehavior', 'Target.createTarget', 'Browser.getWindowForTarget', 'Browser.close']
    while steps:
        payload = bytearray()
        while (b := src.read(1)) != b'\0':
            if not b:
                sys.exit(1)
            payload += b
        call = json.loads(payload)
        method = call['method']
        assert 'sessionId' not in call
        if method == 'Browser.getWindowBounds':
            # Con «cerrada», la persona ha cerrado la ventana y Chromium sigue vivo sin ella.
            closed = Path(__file__).with_name('cerrada')
            answer = {'error': {}} if closed.exists() else {'result': {'bounds': {}}}
            dst.write(json.dumps({'id': call['id'], **answer}).encode() + b'\0')
            continue
        assert method == steps.pop(0)
        if method == 'Browser.close' and Path(__file__).with_name('cierra-mal').exists():
            sys.exit(1)
        with (profile / 'acciones-prueba').open('a') as log:
            log.write(method + '\n')
        gate = Path(__file__).with_name('arranque.sock')
        if method == 'Target.createTarget' and gate.exists():
            with socket.socket(socket.AF_UNIX) as control:
                control.connect(str(gate))
                assert control.recv(1) == b'+'
        dst.write(json.dumps({'id': call['id'], 'result': {'targetId': 'ficticio', 'windowId': 7}}).encode() + b'\0')
"#,
    );
    p
}

#[tokio::test]
async fn handoff_blocks_mcp_during_visible_window_and_closes_on_timeout() {
    let handoff_timeout = Duration::from_secs(1);
    let root = tempfile::tempdir().unwrap();
    let host = Arc::new(BrowserHost {
        program: visible_double(root.path()),
        network: Network::new("sesion.invalid"),
        screen: Some(vec![]),
        handoff_timeout,
        ..BrowserHost::new(root.path().join("browser"))
    });
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Navegante", &[CAP_BROWSER, CAP_OMABOT_PING]);
    let other = hub.test_bot("Otro bot", &[CAP_OMABOT_PING]);
    let turn = running_turn(&hub, &bot).await;
    // Impide que Tokio adelante el reloj al esperar el CDP de un proceso externo.
    // Si este se atasca, se libera el reloj y vuelven a operar los plazos del test.
    tokio::time::pause();
    let (release_clock, held) = std::sync::mpsc::channel::<()>();
    let keep_clock = tokio::task::spawn_blocking(move || {
        let _ = held.recv_timeout(EVENT_TIMEOUT);
    });
    let mut events = hub.subscribe();
    let mut task = start(&hub, &bot, host.clone(), turn);
    let take = card(&mut events, TAKE).await;
    let calls = host.profile(bot.id).unwrap().join("acciones-prueba");
    assert!(!calls.exists(), "Chromium no arranca antes de aceptar");
    assert!(matches!(
        reply(&hub, &take, "texto ficticio").await,
        Reply::Error { .. }
    ));
    assert!(hub.question(take.id).unwrap().unwrap().answer.is_none());
    assert!(matches!(
        reply(&hub, &take, TAKE).await,
        Reply::Question { .. }
    ));
    let back = tokio::select! {
        back = card(&mut events, RETURN) => back,
        result = &mut task => panic!(
            "el traspaso terminó antes de publicar «Listo»: {:?}",
            result.unwrap().err()
        ),
    };
    event(&mut events, |e| match e {
        Event::BotStateChanged {
            bot_id,
            state: BotState::WaitingApproval,
        } if bot_id == bot.id => Some(()),
        _ => None,
    })
    .await;
    for (name, args) in [
        ("browser_read", json!({})),
        ("browser_screenshot", json!({})),
        ("browser_open", json!({"url": SITE})),
        ("browser_click", json!({"selector":"#boton"})),
        (
            "browser_write",
            json!({"selector":"#campo","text":"ficticio"}),
        ),
        (TOOL, json!({"reason":"captcha","url": SITE})),
        ("omabot_ping", json!({})),
    ] {
        let error = err_result(hub.tools.call_as(&hub, &bot, name, args).await);
        assert!(error.contains("en pausa"), "{name}: {error}");
    }
    ok_result(
        hub.tools
            .call_as(&hub, &other, "omabot_ping", json!({}))
            .await,
    );
    tokio::time::advance(handoff_timeout / 2).await;
    assert!(hub.question(back.id).unwrap().unwrap().answer.is_none());
    assert!(!task.is_finished());
    tokio::time::advance(handoff_timeout).await;
    let expired = event(&mut events, |e| match e {
        Event::QuestionExpired { question } if question.id == back.id => Some(question),
        _ => None,
    })
    .await;
    assert_eq!(expired.answer.as_deref(), Some(UNABLE));
    // Se vuelve a ofrecer desde la tarjeta, con la ventana ya cerrada y el bot aún en pausa.
    let again = card(&mut events, AGAIN).await;
    drop(release_clock);
    keep_clock.await.unwrap();
    tokio::time::resume();
    assert!(again.question.starts_with("Se acabó el tiempo"));
    assert_eq!(again.options, [AGAIN, RETURN, UNABLE]);
    assert!(!task.is_finished());
    let paused = err_result(
        hub.tools
            .call_as(&hub, &bot, "browser_read", json!({}))
            .await,
    );
    assert!(paused.contains("en pausa"), "{paused}");
    reply(&hub, &again, UNABLE).await;
    let error = task.await.unwrap().unwrap_err();
    assert!(error.contains("No he podido"), "{error}");
    assert_eq!(fs::read_to_string(calls).unwrap(), OPENED_AND_CLOSED,);
    assert!(matches!(
        reply(&hub, &back, RETURN).await,
        Reply::Error { .. }
    ));
    ok_result(
        hub.tools
            .call_as(&hub, &bot, "omabot_ping", json!({}))
            .await,
    );
    hub.shutdown().await;
}

#[tokio::test]
async fn handoff_cancellation_closes_window_and_retires_card() {
    let root = tempfile::tempdir().unwrap();
    let host = Arc::new(BrowserHost {
        program: visible_double(root.path()),
        network: Network::new("sesion.invalid"),
        screen: Some(vec![]),
        ..BrowserHost::new(root.path().join("browser"))
    });
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Navegante", &[CAP_BROWSER]);
    let turn = running_turn(&hub, &bot).await;
    let mut events = hub.subscribe();
    let task = start(&hub, &bot, host.clone(), turn);
    let take = card(&mut events, TAKE).await;
    assert!(matches!(
        reply(&hub, &take, TAKE).await,
        Reply::Question { .. }
    ));
    let back = card(&mut events, RETURN).await;
    hub.shutdown().await;
    assert!(task.await.unwrap().unwrap_err().contains("terminó"));
    let calls = host.profile(bot.id).unwrap().join("acciones-prueba");
    assert!(
        fs::read_to_string(calls)
            .unwrap()
            .ends_with("Browser.close\n")
    );
    assert!(matches!(
        reply(&hub, &back, RETURN).await,
        Reply::Error { .. }
    ));
}

/// Un traspaso con el doble de Chromium, listo para pulsar sus tarjetas.
struct Scene {
    root: tempfile::TempDir,
    host: Arc<BrowserHost>,
    hub: Arc<Hub>,
    bot: Bot,
    turn: TurnId,
    events: EventRx,
}

impl Scene {
    async fn new(program: impl FnOnce(&Path) -> PathBuf) -> Self {
        Self::with(program, Hub::for_tests(), Duration::from_secs(600)).await
    }

    async fn with(
        program: impl FnOnce(&Path) -> PathBuf,
        hub: Arc<Hub>,
        handoff_timeout: Duration,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let host = Arc::new(BrowserHost {
            program: program(root.path()),
            network: Network::new("sesion.invalid"),
            screen: Some(vec![]),
            handoff_timeout,
            ..BrowserHost::new(root.path().join("browser"))
        });
        let bot = hub.test_bot("Navegante", &[CAP_BROWSER]);
        let turn = running_turn(&hub, &bot).await;
        let events = hub.subscribe();
        Self {
            root,
            host,
            hub,
            bot,
            turn,
            events,
        }
    }

    fn start(&self) -> tokio::task::JoinHandle<Result<ToolOutput, String>> {
        start(&self.hub, &self.bot, self.host.clone(), self.turn)
    }

    async fn press(&mut self, button: &str) -> Question {
        let question = card(&mut self.events, button).await;
        let reply = reply(&self.hub, &question, button).await;
        assert!(matches!(reply, Reply::Question { .. }));
        question
    }
}

#[tokio::test]
async fn cards_say_who_where_why_and_what_to_do_with_the_checked_site_first() {
    let mut scene = Scene::new(visible_double).await;
    let task = scene.start();
    let ask = scene.press(TAKE).await;
    assert_eq!(
        ask.question,
        "Navegante necesita entrar en sesion.invalid (sin cifrar) (dice que para «ver la \"factura\" \
         de diciembre»): abre su navegador, escribe tu usuario y tu contraseña y pulsa «Listo, \
         sigue tú»."
    );
    assert_eq!(
        ask.approval.as_ref().unwrap().scope,
        "http://sesion.invalid"
    );
    assert_eq!(ask.options, [TAKE, LATER]);
    let time = |q: &Question| q.expires_at_ms.unwrap() - q.created_at_ms;
    assert!(time(&ask) >= 600_000);
    let control = scene.press(MORE).await;
    assert!(control.question.contains("Navegante no ve ni toca nada"));
    assert!(time(&control) >= 600_000);
    // Más tiempo: otra tarjeta con el plazo entero y la misma ventana.
    let more = scene.press(UNABLE).await;
    assert_ne!(more.id, control.id);
    assert_eq!(time(&more), time(&control));
    task.await.unwrap().unwrap_err();
    let profile = scene.host.profile(scene.bot.id).unwrap();
    let calls = fs::read_to_string(profile.join("acciones-prueba")).unwrap();
    assert_eq!(calls, OPENED_AND_CLOSED);
    scene.hub.shutdown().await;
}

#[tokio::test]
async fn a_closed_window_is_noticed_and_opens_again_from_the_card() {
    let mut scene = Scene::new(visible_double).await;
    let task = scene.start();
    scene.press(TAKE).await;
    card(&mut scene.events, RETURN).await;
    let closed = scene.root.path().join("cerrada");
    fs::write(&closed, "").unwrap();
    let again = card(&mut scene.events, AGAIN).await;
    assert!(again.question.starts_with("Se ha cerrado la ventana"));
    assert_eq!(again.options, [AGAIN, RETURN, UNABLE]);
    assert!(
        !task.is_finished(),
        "el bot sigue esperando en el mismo punto"
    );
    fs::remove_file(&closed).unwrap();
    reply(&scene.hub, &again, AGAIN).await;
    scene.press(UNABLE).await;
    task.await.unwrap().unwrap_err();
    let profile = scene.host.profile(scene.bot.id).unwrap();
    let calls = fs::read_to_string(profile.join("acciones-prueba")).unwrap();
    assert_eq!(calls, OPENED_AND_CLOSED.repeat(2));
    scene.hub.shutdown().await;
}

/// Con un solo turno a la vez y otro bot en la plaza, la cesión no espera a nadie; el bot, sí.
#[tokio::test]
async fn the_window_and_the_buttons_do_not_wait_for_the_seat_but_the_bot_does() {
    let hub = Hub::for_tests_with(|config| {
        config.turn_limits.global = 1;
        config.checks.pressure = Some(false);
        config.checks.min_mem_mb = Some(0);
    });
    let mut scene = Scene::with(visible_double, hub, Duration::from_secs(2)).await;
    let task = scene.start();
    let take = card(&mut scene.events, TAKE).await;
    let other = scene.hub.test_bot("Otro bot", &[]);
    let busy = running_turn(&scene.hub, &other).await;
    reply(&scene.hub, &take, TAKE).await;
    scene.press(MORE).await;
    // Caduca: la tarjeta siguiente solo sale con la ventana ya cerrada.
    let again = card(&mut scene.events, AGAIN).await;
    assert!(again.question.starts_with("Se acabó el tiempo"));
    let profile = scene.host.profile(scene.bot.id).unwrap();
    let calls = fs::read_to_string(profile.join("acciones-prueba")).unwrap();
    assert_eq!(calls, OPENED_AND_CLOSED);
    reply(&scene.hub, &again, UNABLE).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!task.is_finished(), "el bot no sigue sin su plaza");
    scene
        .hub
        .handle(Request::CancelTurn {
            bot_id: None,
            turn_id: Some(busy),
        })
        .await;
    let error = tokio::time::timeout(EVENT_TIMEOUT, task)
        .await
        .expect("recupera la plaza")
        .unwrap()
        .unwrap_err();
    assert!(error.contains("No he podido"), "{error}");
    scene.hub.shutdown().await;
}

#[tokio::test]
async fn a_window_that_closes_badly_is_not_taken_as_finished_and_never_keeps_passwords() {
    let mut scene = Scene::new(visible_double).await;
    let bad = scene.root.path().join("cierra-mal");
    fs::write(&bad, "").unwrap();
    let task = scene.start();
    scene.press(TAKE).await;
    let control = card(&mut scene.events, RETURN).await;
    let file = scene.host.profile(scene.bot.id).unwrap();
    let saved = fs::read(file.join("Default/Preferences")).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    assert_eq!(saved["credentials_enable_service"], false);
    assert_eq!(saved["profile"]["password_manager_enabled"], false);
    reply(&scene.hub, &control, RETURN).await;
    let failed = card(&mut scene.events, AGAIN).await;
    assert!(
        failed.question.contains("no se cerró bien"),
        "{}",
        failed.question
    );
    assert_eq!(failed.options, [AGAIN, UNABLE]);
    reply(&scene.hub, &failed, UNABLE).await;
    task.await.unwrap().unwrap_err();
    scene.hub.shutdown().await;
}

#[test]
fn a_no_covers_the_site_with_and_without_encryption() {
    let refused = |scope: &str| {
        refusal(&Approval {
            action: HANDOFF_QUESTION.into(),
            scope: scope.into(),
        })
    };
    assert_eq!(refused("http://a.example"), refused("https://a.example"));
    assert_ne!(refused("https://a.example"), refused("https://b.example"));
}

#[tokio::test]
async fn a_window_that_does_not_open_is_told_to_the_person_and_can_be_retried() {
    let mut scene = Scene::new(|root| root.join("no-existe")).await;
    let task = scene.start();
    scene.press(TAKE).await;
    let failed = card(&mut scene.events, AGAIN).await;
    assert!(
        failed
            .question
            .starts_with("No he podido abrir la ventana de sesion.invalid")
    );
    assert_eq!(failed.options, [AGAIN, UNABLE]);
    fs::rename(
        visible_double(scene.root.path()),
        scene.root.path().join("no-existe"),
    )
    .unwrap();
    reply(&scene.hub, &failed, AGAIN).await;
    scene.press(UNABLE).await;
    task.await.unwrap().unwrap_err();
    scene.hub.shutdown().await;
}

#[tokio::test]
async fn a_no_is_final_for_the_turn_and_keeps_the_page_of_the_bot() {
    let mut scene = Scene::new(visible_double).await;
    let task = scene.start();
    scene.press(LATER).await;
    let error = task.await.unwrap().unwrap_err();
    assert!(
        error.contains("Ahora no") && error.contains("No vuelvas a pedirlo"),
        "{error}"
    );
    // Ni ventana ni otra tarjeta: el daemon rechaza la insistencia.
    let error = scene.start().await.unwrap().unwrap_err();
    assert!(error.contains("no insistas"), "{error}");
    assert!(
        !scene
            .host
            .profile(scene.bot.id)
            .unwrap()
            .join("acciones-prueba")
            .exists()
    );
    scene.hub.shutdown().await;
}

#[test]
fn the_profile_keeps_no_passwords_and_nothing_else_changes() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("perfil");
    private_dir(&profile).unwrap();
    keep_no_passwords(&profile).unwrap();
    let file = profile.join("Default/Preferences");
    fs::write(
        &file,
        r#"{"profile":{"name":"Uno","password_manager_enabled":true},"otra":1}"#,
    )
    .unwrap();
    keep_no_passwords(&profile).unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["credentials_enable_service"], false);
    assert_eq!(
        saved["profile"],
        json!({"name":"Uno","password_manager_enabled":false})
    );
    assert_eq!(saved["autofill"]["profile_enabled"], false);
    assert_eq!(saved["otra"], 1);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

/// Chromium de verdad. Solo el ejecutable de prueba resuelve el dominio ficticio al
/// servidor de prueba y solo el transporte de prueba del daemon admite ese servidor.
#[tokio::test]
#[ignore = "requiere Chromium con unshare y una sesión Wayland o X11"]
async fn handoff_visible_reopens_with_session_cookie_and_without_human_tab() {
    real_handoff("").await;
}

/// Cerrar la ventana al terminar es lo natural: se nota aunque Chromium siga vivo sin ella, y
/// «Listo, sigue tú» conserva la sesión si la web le puso fecha (las otras cookies las olvida
/// Chromium al cerrarse su última ventana).
#[tokio::test]
#[ignore = "requiere Chromium con unshare y una sesión Wayland o X11"]
async fn handoff_visible_keeps_dated_cookies_when_the_person_closes_the_window() {
    real_handoff("<script>setTimeout(() => window.close(), 1500)</script>").await;
}

/// `ending`: lo que hace la página humana tras cargarse.
async fn real_handoff(ending: &str) {
    let root = tempfile::tempdir().unwrap();
    let mock = MockServer::start().await;
    Mock::given(path("/entrada"))
        .and(header("cookie", "sesion=activa"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw("Sesión iniciada", "text/html; charset=utf-8"),
        )
        .expect(1)
        .mount(&mock)
        .await;
    Mock::given(path("/entrada"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(
                    format!("<p>Formulario ficticio</p><input value='campo-solo-humano'><img src='/ventana-lista'>{ending}"),
                    "text/html; charset=utf-8",
                )
                .append_header(
                    "Set-Cookie",
                    if ending.is_empty() {
                        "sesion=activa; HttpOnly; Path=/"
                    } else {
                        "sesion=activa; HttpOnly; Path=/; Max-Age=3600"
                    },
                ),
        )
        .expect(1)
        .mount(&mock)
        .await;
    let mut network = Network::new("sesion.invalid").unwrap();
    network.mock_origin = Some(Url::parse(&mock.uri()).unwrap());
    let program = root.path().join("chromium-prueba");
    crate::test_scripts::write_executable(
        &program,
        &format!(
            "#!/bin/sh\nexec chromium \"$@\" '--host-resolver-rules=MAP sesion.invalid {}'\n",
            mock.address(),
        ),
    );
    let host = Arc::new(BrowserHost {
        program,
        network: Ok(network),
        ..BrowserHost::new(root.path().join("browser"))
    });
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Navegante", &[CAP_BROWSER]);
    let turn = running_turn(&hub, &bot).await;
    let ctx = ToolCtx {
        bot: bot.clone(),
        hub: hub.clone(),
        authenticated_turn: None,
        round: false,
    };
    // Había un proceso previo. Chromium no arrancaría la ventana sobre ese mismo perfil.
    let slot = host.slot(bot.id);
    let old = Session::start(&host.program, &host.profile(bot.id).unwrap())
        .await
        .unwrap();
    *slot.lock().await = Some(old);
    let mut events = hub.subscribe();
    let task = start(&hub, &bot, host.clone(), turn);
    let take = card(&mut events, TAKE).await;
    assert!(matches!(
        reply(&hub, &take, TAKE).await,
        Reply::Question { .. }
    ));
    let mut back = card(&mut events, RETURN).await;
    // Espera al recurso cargado por la pestaña humana, no al simple arranque del proceso.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if mock
                .received_requests()
                .await
                .unwrap()
                .iter()
                .any(|r| r.url.path() == "/ventana-lista")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("carga completa de la ventana visible");
    if !ending.is_empty() {
        back = card(&mut events, AGAIN).await;
        assert!(back.question.starts_with("Se ha cerrado la ventana"));
    }
    assert!(matches!(
        reply(&hub, &back, RETURN).await,
        Reply::Question { .. }
    ));
    let result = task.await.unwrap().unwrap();
    assert!(result.data.is_none());
    let content = run_with(ctx, Action::Read, &host).await.unwrap();
    assert!(content.text.contains("Sesión iniciada"), "{}", content.text);
    assert!(!content.text.contains("campo-solo-humano"));
    host.close().await;
    hub.shutdown().await;
    mock.verify().await;
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config {
        cases: 64,
        rng_seed: proptest::test_runner::RngSeed::Fixed(446),
        ..proptest::test_runner::Config::default()
    })]

    // #445 (f65e616): Chromium puede tardar más que el plazo humano, y
    // «Listo» debe conservar todo ese plazo desde su publicación.
    #[test]
    fn slow_start_leaves_the_full_human_deadline(
        human_ms in 1000..5000u64,
        extra_ms in 100..8000u64,
    ) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all().start_paused(true).build().unwrap()
            .block_on(check_deadline(human_ms, extra_ms))?;
    }
}

async fn check_deadline(human_ms: u64, extra_ms: u64) -> proptest::test_runner::TestCaseResult {
    use proptest::{prop_assert, prop_assert_eq};
    use tokio::{io::AsyncWriteExt as _, net::UnixListener};

    let root = tempfile::tempdir().unwrap();
    let gate = UnixListener::bind(root.path().join("arranque.sock")).unwrap();
    let timeout = Duration::from_millis(human_ms);
    let host = Arc::new(BrowserHost {
        program: visible_double(root.path()),
        network: Network::new("sesion.invalid"),
        screen: Some(vec![]),
        handoff_timeout: timeout,
        ..BrowserHost::new(root.path().join("browser"))
    });
    let hub = Hub::for_tests();
    let bot = hub.test_bot("Navegante", &[CAP_BROWSER]);
    // Solo un cortafuegos de test si el proceso externo falla. El intervalo que
    // verifica la propiedad avanza explícitamente mediante el reloj de Tokio.
    let turn = running_turn(&hub, &bot).await;
    let mut events = hub.subscribe();
    let (watchdog_done, watchdog_wait) = std::sync::mpsc::channel();
    let mut watchdog = tokio::task::spawn_blocking(move || {
        watchdog_wait.recv_timeout(Duration::from_secs(30)).is_err()
    });
    // Impide que Tokio adelante el reloj pausado mientras espera el round-trip
    // CDP del proceso externo: ese avance vencería IO_TIME antes de la señal.
    let clock_guard = tokio::spawn(async {
        loop {
            tokio::task::yield_now().await;
        }
    });
    let mut deadline = DeadlineWatchdog {
        cancel: Some(watchdog_done),
        clock_guard: Some(clock_guard),
    };
    let mut task = start(&hub, &bot, host, turn);
    let take = tokio::select! {
        take = card_wait(&mut events, TAKE) => take,
        result = &mut task => return Err(proptest::test_runner::TestCaseError::fail(
            format!("el traspaso terminó antes de publicar «Tomar»: {:?}", result.unwrap().err())
        )),
        expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("Chromium no publicó «Tomar» antes del watchdog: {:?}", expired)
        )),
    };
    let answer = tokio::select! {
        answer = reply(&hub, &take, TAKE) => answer,
        expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("Chromium no respondió a «Tomar» antes del watchdog: {:?}", expired)
        )),
    };
    assert!(matches!(answer, Reply::Question { .. }));
    let (mut control, _) = tokio::select! {
        accepted = gate.accept() => {
            accepted.unwrap()
        },
        result = &mut task => return Err(proptest::test_runner::TestCaseError::fail(
            format!("el traspaso terminó antes de conectar el navegador: {:?}", result.unwrap().err())
        )),
        expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("el navegador no conectó antes del watchdog: {:?}", expired)
        )),
    };
    tokio::time::advance(timeout + Duration::from_millis(extra_ms)).await;
    let write = tokio::select! {
        write = control.write_all(b"+") => write,
        expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("Chromium no recibió la respuesta antes del watchdog: {:?}", expired)
        )),
    };
    write.unwrap();
    let back = tokio::select! {
        back = card_wait(&mut events, RETURN) => back,
        result = &mut task => return Err(proptest::test_runner::TestCaseError::fail(
            format!("no se publicó «Listo»: {:?}", result.unwrap().err())
        )),
        expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("Chromium no completó el arranque antes del watchdog: {:?}", expired)
        )),
    };
    // El intercambio CDP ya terminó: ahora se permite el avance virtual
    // explícito, pero el watchdog real sigue cubriendo la expiración final.
    deadline.stop_clock();
    prop_assert_eq!(
        back.expires_at_ms.unwrap() - back.created_at_ms,
        human_ms as i64
    );

    tokio::time::advance(timeout - Duration::from_millis(10)).await;
    prop_assert!(!task.is_finished());
    prop_assert!(hub.question(back.id).unwrap().unwrap().answer.is_none());
    tokio::time::advance(Duration::from_millis(20)).await;
    let expired = tokio::select! {
        biased;
        expired = event_wait(&mut events, |e| match e {
            Event::QuestionExpired { question } if question.id == back.id => Some(question),
            _ => None,
        }) => expired,
        result = &mut task => return Err(proptest::test_runner::TestCaseError::fail(
            format!("el traspaso terminó antes de caducar la pregunta: {:?}", result.unwrap().err())
        )),
        watchdog_expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("la pregunta no caducó antes del watchdog: {:?}", watchdog_expired)
        )),
    };
    prop_assert_eq!(expired.answer.as_deref(), Some(UNABLE));
    let again = tokio::select! {
        again = card_wait(&mut events, AGAIN) => again,
        watchdog_expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("no se volvió a ofrecer la ventana antes del watchdog: {:?}", watchdog_expired)
        )),
    };
    reply(&hub, &again, UNABLE).await;
    let result = tokio::select! {
        result = &mut task => result,
        watchdog_expired = &mut watchdog => return Err(proptest::test_runner::TestCaseError::fail(
            format!("el traspaso no terminó antes del watchdog: {:?}", watchdog_expired)
        )),
    };
    prop_assert!(result.unwrap().is_err());
    deadline.cancel();
    Ok(())
}
