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
    for method in ('Browser.setDownloadBehavior', 'Target.createTarget', 'Browser.close'):
        payload = bytearray()
        while (b := src.read(1)) != b'\0':
            if not b:
                sys.exit(1)
            payload += b
        call = json.loads(payload)
        assert call['method'] == method and 'sessionId' not in call
        with (profile / 'acciones-prueba').open('a') as log:
            log.write(method + '\n')
        gate = Path(__file__).with_name('arranque.sock')
        if method == 'Target.createTarget' and gate.exists():
            with socket.socket(socket.AF_UNIX) as control:
                control.connect(str(gate))
                assert control.recv(1) == b'+'
        dst.write(json.dumps({'id': call['id'], 'result': {'targetId': 'ficticio'}}).encode() + b'\0')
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
            "el traspaso terminó antes de publicar «Devolver»: {:?}",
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
    assert_eq!(expired.answer.as_deref(), Some(CANCEL));
    let error = task.await.unwrap().unwrap_err();
    drop(release_clock);
    keep_clock.await.unwrap();
    tokio::time::resume();
    assert!(error.contains("caducó"), "{error}");
    assert_eq!(
        fs::read_to_string(calls).unwrap(),
        "Browser.setDownloadBehavior\nTarget.createTarget\nBrowser.close\n",
    );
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

/// Chromium de verdad. Solo el ejecutable de prueba resuelve el dominio ficticio al
/// servidor de prueba y solo el transporte de prueba del daemon admite ese servidor.
#[tokio::test]
#[ignore = "requiere Chromium con unshare y una sesión Wayland o X11"]
async fn handoff_visible_reopens_with_session_cookie_and_without_human_tab() {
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
                    "<p>Formulario ficticio</p><input value='campo-solo-humano'><img src='/ventana-lista'>",
                    "text/html; charset=utf-8",
                )
                .append_header("Set-Cookie", "sesion=activa; HttpOnly; Path=/"),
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
    let back = card(&mut events, RETURN).await;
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
    // «Devolver» debe conservar todo ese plazo desde su publicación.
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
            format!("no se publicó «Devolver»: {:?}", result.unwrap().err())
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
    prop_assert_eq!(expired.answer.as_deref(), Some(CANCEL));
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
