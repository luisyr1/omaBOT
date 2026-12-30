//! Presentación de un bot nuevo (#367). El motor solo redacta el saludo en un turno
//! aislado. El daemon controla el formulario y convierte sus respuestas en propuestas.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use omabot_engines::{EngineEvent, Turn};
use omabot_proto::{
    Author, Bot, BotId, BotSpec, BotState, Channel, Event, FormField, FormFieldKind, Message,
    Question, QuestionAudience, QuestionForm, QuestionState, RoutineSession, RoutineSpec,
    RoutineTrigger, TurnOrigin, Urgency, now_ms,
};
use tokio::sync::watch;

use super::{Failure, Hub, TurnId, TurnStatus, cancel_requested};

pub(super) const SKIP: &str = "Saltar";
const WELCOME_TIMEOUT: Duration = Duration::from_secs(15);
const WEEKDAYS: &str = "De lunes a viernes a las 9:00";
const WEEKLY: &str = "Los lunes a las 9:00";
const REASON: &str = "Preferencias de la primera conversación";
const GREETING_INSTRUCTION: &str = "Preséntate en primera persona, en español y en dos frases como máximo. \
     Saluda por tu nombre y menciona en qué puedes ayudar. No prometas acciones \
     ni hagas preguntas: omaBOT enseñará un formulario aparte.";
const ROUTINE_INSTRUCTION: &str = "Recuerda a la persona que puede revisar sus prioridades. \
                                   No ejecutes tareas ni uses herramientas.";

fn key(bot: BotId) -> String {
    format!("welcome.{bot}")
}

fn field(id: &str, label: &str, options: &[&str]) -> FormField {
    FormField {
        id: id.into(),
        label: label.into(),
        kind: if options.is_empty() {
            FormFieldKind::Text
        } else {
            FormFieldKind::Choice
        },
        options: options.iter().map(|x| (*x).to_owned()).collect(),
        default: vec![],
        optional: true,
        other: false,
    }
}

fn welcome_form() -> QuestionForm {
    QuestionForm {
        prompt: "¿Cómo quieres que trabaje contigo? Puedes saltar este paso. Lo que envíes \
                 quedará como propuesta para que decidas si lo aplicas."
            .into(),
        fields: vec![
            field("goal", "¿En qué quieres que te ayude principalmente?", &[]),
            field(
                "tone",
                "¿Cómo prefieres que te responda?",
                &["Breve y directo", "Con contexto", "Paso a paso"],
            ),
            field(
                "routine",
                "¿Quieres proponer un recordatorio para revisar tus prioridades? (hora local)",
                &[WEEKDAYS, WEEKLY],
            ),
        ],
        steps: false,
        skippable: true,
        values: None,
    }
}

impl Hub {
    /// Alta que manda la persona.
    pub(super) fn create_bot_and_welcome(&self, spec: BotSpec) -> Result<Bot, Failure> {
        if !self.config.welcome_enabled || spec.skip_welcome {
            return self.create_bot_from_person(spec, None);
        }
        let hub = self.arc()?;
        let bot = self.create_bot_from_person(spec, None)?;
        if let Err(e) = hub.start_welcome_turn(&bot, GREETING_INSTRUCTION.into()) {
            tracing::warn!(bot = %bot.id, "no se pudo iniciar la presentación: {e}");
        }
        Ok(bot)
    }

    /// Los trozos de un intento fallido no se publican. El segundo intento corre en una
    /// sesión nueva y, si tampoco hay saludo, queda uno local junto al mismo formulario.
    pub(super) async fn run_welcome(
        &self,
        bot: &Bot,
        channel: &Channel,
        prompt: &Message,
        reply_id: TurnId,
        cancel: &mut watch::Receiver<bool>,
    ) {
        self.set_turn(reply_id, TurnStatus::Running);
        self.set_state(bot.id, BotState::Thinking);
        let mut seat_cancel = cancel.clone();
        let result = tokio::select! {
            biased;
            () = cancel_requested(cancel) => None,
            result = self.welcome_text(bot, prompt, reply_id, &mut seat_cancel) => result,
        };
        let Some((text, engine, model)) = result else {
            self.finish_cancelled(bot, channel, reply_id, String::new(), true);
            return;
        };
        let message = Message {
            id: reply_id,
            channel_id: channel.id,
            author: Author::Bot { bot_id: bot.id },
            text: self.redact(&text),
            client_id: None,
            engine: engine.clone(),
            model: model.clone(),
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let form = welcome_form();
        let question = Question {
            id: omabot_store::new_id(),
            bot_id: bot.id,
            channel_id: Some(channel.id),
            question: format!("{}\n\n{}", form.prompt, form.fallback_text()),
            options: vec![],
            urgency: Urgency::default(),
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now_ms(),
            answered_at_ms: None,
            expires_at_ms: Some(now_ms() + self.question_expiry(None).as_millis() as i64),
            on_expiry: Some(SKIP.into()),
            approval: None,
            grantable: false,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: Some(TurnOrigin::System),
            explain: None,
            form: Some(form),
        };
        match self.db(|s| s.insert_welcome(&key(bot.id), &message, &question)) {
            Ok(true) => {
                self.record_message(bot.id, &message);
                self.emit(Event::MessageDone {
                    engine,
                    model,
                    message_id: message.id,
                    channel_id: channel.id,
                    bot_id: bot.id,
                    text: message.text.clone(),
                    attachments: vec![],
                    task_id: None,
                });
                self.emit(Event::QuestionAsked { question });
                self.set_turn(reply_id, TurnStatus::Done { text: message.text });
                self.set_state(bot.id, BotState::Idle);
            }
            Ok(false) => {
                self.set_turn(reply_id, TurnStatus::Cancelled);
                self.set_state(bot.id, BotState::Idle);
            }
            Err(e) => {
                self.fail_turn(
                    bot,
                    reply_id,
                    &format!("no se pudo guardar la presentación: {e}"),
                );
            }
        }
    }

    async fn welcome_text(
        &self,
        bot: &Bot,
        prompt: &Message,
        turn: TurnId,
        cancel: &mut watch::Receiver<bool>,
    ) -> Option<(String, Option<String>, Option<String>)> {
        for attempt in 1..=2 {
            let result = match self.engine_for(bot).await {
                Ok(engine) => {
                    if !engine.read_only()
                        || self.budget_block(bot, Some(engine.name())).is_some()
                        || self.budget_block(bot, None).is_some()
                    {
                        break;
                    }
                    let seat = self
                        .turn_seat(bot, turn, engine.name(), engine.turn_transport(), cancel)
                        .await
                        .ok()?;
                    let permit = seat
                        .as_ref()
                        .and_then(super::turn_queue::Lease::transport_permit);
                    let priority = seat
                        .as_ref()
                        .is_some_and(super::turn_queue::Lease::priority);
                    tokio::time::timeout(
                        WELCOME_TIMEOUT,
                        self.welcome_attempt(bot, prompt, engine.as_ref(), permit, priority),
                    )
                    .await
                }
                Err(e) => Ok(Err(e)),
            };
            match result {
                Ok(Ok(Some(result))) => return Some(result),
                Ok(Ok(None)) => break,
                outcome => {
                    let why = match outcome {
                        Ok(Err(e)) => self.redact(&e),
                        _ => "se agotó el plazo del saludo".into(),
                    };
                    tracing::warn!(bot = %bot.id, attempt, "falló la presentación: {why}");
                }
            }
        }
        Some((
            format!(
                "¡Hola! Soy {}. Si quieres, podemos ajustar cómo te ayudo.",
                bot.name
            ),
            None,
            None,
        ))
    }

    async fn welcome_attempt(
        &self,
        bot: &Bot,
        prompt: &Message,
        engine: &dyn omabot_engines::Engine,
        transport_permit: Option<Arc<tokio::sync::OwnedSemaphorePermit>>,
        priority: bool,
    ) -> Result<Option<(String, Option<String>, Option<String>)>, String> {
        let landlock = self.engine_landlock(engine, Some(bot.id), None).await?;
        let cwd = tempfile::tempdir().map_err(|e| e.to_string())?;
        let started = Instant::now();
        let mut stream = engine
            .start(Turn {
                landlock,
                priority,
                transport_permit,
                execution_id: Some(format!("bot-{}-bienvenida", bot.id)),
                cpu_interactive: bot.is_front,
                prompt: prompt.text.clone(),
                system_prompt: Some(format!(
                    "Tu nombre es {}. Contexto de tu papel: {}",
                    bot.name,
                    self.redact(bot.soul.as_deref().unwrap_or_default())
                )),
                cwd: Some(cwd.path().to_path_buf()),
                read_only: true,
                ..Turn::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        let mut model = None;
        while let Some(event) = stream.next().await {
            match event {
                EngineEvent::Done { text, .. } if !text.trim().is_empty() => {
                    let name = crate::config::KNOWN_ENGINES
                        .contains(&engine.name())
                        .then(|| engine.name().to_owned());
                    let model = name.as_ref().and(model);
                    return Ok(Some((
                        text.trim().chars().take(1000).collect(),
                        name,
                        model,
                    )));
                }
                EngineEvent::Done { .. } => break,
                EngineEvent::Error(error) => return Err(error),
                EngineEvent::ToolUse { .. } => {
                    return Err("la presentación no admite herramientas".into());
                }
                EngineEvent::McpToolStarted { .. } => {
                    return Err("la presentación no admite herramientas MCP".into());
                }
                EngineEvent::UsageLimited { resets_at_ms, .. } => {
                    self.note_engine_limit(engine.name(), resets_at_ms);
                }
                EngineEvent::Usage(usage) => {
                    if let Some(value) = usage.model.as_deref() {
                        model = self.safe_response_model(value);
                    }
                    self.record_usage(
                        bot,
                        Some(prompt.channel_id),
                        None,
                        engine.name(),
                        bot.model.as_deref(),
                        started,
                        usage,
                    )
                }
                _ => {}
            }
        }
        Err("el motor no terminó con un saludo".into())
    }

    pub(super) fn is_welcome_question(&self, q: &Question) -> Result<bool, Failure> {
        if !q.form.as_ref().is_some_and(|f| f.skippable) {
            return Ok(false);
        }
        Ok(self.dbx(|s| s.get_setting(&key(q.bot_id)))?.as_deref() == Some(&q.id.to_string()))
    }

    pub(super) fn propose_welcome_setup(&self, q: &Question) {
        let Some(values) = q.form.as_ref().and_then(|f| f.values.as_ref()) else {
            return;
        };
        let value = |key| values.get(key).and_then(|v| v.first()).map(String::as_str);
        let (goal, tone, cadence) = (value("goal"), value("tone"), value("routine"));
        if goal.is_none() && tone.is_none() && cadence.is_none() {
            return;
        }
        let report = |(_, error): Failure| {
            let error = self.redact(&error);
            tracing::warn!(bot = %q.bot_id, "no se pudo proponer el cambio de bienvenida: {error}");
            self.emit(Event::Error {
                message: format!("No se pudo proponer el cambio de bienvenida: {error}"),
                bot_id: Some(q.bot_id),
                message_id: None,
                task_id: None,
            });
        };
        let bot = match self.active_bot(q.bot_id) {
            Ok(bot) => bot,
            Err(e) => return report(e),
        };
        if (goal.is_some() || tone.is_some())
            && let Err(e) = self.propose_welcome_preferences(&bot, goal, tone, REASON)
        {
            report(e);
        }
        let expr = match cadence {
            Some(WEEKDAYS) => "0 9 * * MON-FRI",
            Some(WEEKLY) => "0 9 * * MON",
            _ => return,
        };
        if let Err(e) = self.propose_routine_change(
            &bot,
            None,
            RoutineSpec {
                bot_id: bot.id,
                name: "Revisar prioridades".into(),
                instruction: ROUTINE_INSTRUCTION.into(),
                trigger: RoutineTrigger::Cron {
                    expr: expr.into(),
                    tz: None,
                },
                precheck: None,
                enabled: true,
                catch_up: false,
                session: RoutineSession::Fresh,
                until_ms: None,
                max_runs: None,
                engine: None,
                model: None,
                tools: Some(vec![]),
            },
            REASON,
        ) {
            report(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use omabot_engines::{BoxFuture, Engine, EngineError, EngineStream, FakeEngine};

    use super::*;
    use crate::hub::lock;

    #[test]
    fn welcome_texts_have_single_spaces() {
        let form = welcome_form();
        let fallback = form.fallback_text();
        for text in [
            form.prompt.as_str(),
            &fallback,
            GREETING_INSTRUCTION,
            ROUTINE_INSTRUCTION,
        ] {
            assert!(!text.contains("  "), "{text:?}");
        }
    }

    #[tokio::test]
    async fn disabling_welcome_creates_the_bot_without_scheduling_a_turn() {
        for (welcome_enabled, skip_welcome) in [(false, false), (true, true)] {
            let hub = Hub::for_tests_with(|config| config.welcome_enabled = welcome_enabled);
            let bot = hub
                .create_bot_and_welcome(BotSpec {
                    skip_welcome,
                    ..BotSpec::new("Nube")
                })
                .unwrap();
            assert!(bot.channel_id.is_some());
            assert!(lock(&hub.turns).is_empty());
            assert!(
                hub.dbx(|store| store.get_setting(&key(bot.id)))
                    .unwrap()
                    .is_none()
            );
        }
    }

    /// Guioniza fallos auténticos del falso (emite texto parcial y luego un error).
    struct ScriptedWelcome {
        count: AtomicUsize,
        failures: usize,
    }

    impl Engine for ScriptedWelcome {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn read_only(&self) -> bool {
            true
        }

        fn start(&self, mut turn: Turn) -> BoxFuture<'_, Result<EngineStream, EngineError>> {
            assert!(turn.read_only);
            assert!(!turn.write_access);
            assert!(turn.session_id.is_none());
            assert!(turn.mcp_servers.is_empty());
            assert!(turn.env.is_empty());
            let i = self.count.fetch_add(1, Ordering::Relaxed);
            turn.prompt = if i < self.failures {
                "/fail".into()
            } else {
                "/say ¡Hola! Soy Nube y organizo ideas.".into()
            };
            Box::pin(async move { FakeEngine::with_delay(Duration::ZERO).start(turn).await })
        }
    }

    async fn check_retry(failures: usize, greeting: &str) {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Nube", &[]);
        let engine = Arc::new(ScriptedWelcome {
            count: AtomicUsize::new(0),
            failures,
        });
        lock(&hub.engines).insert(bot.id, engine.clone());
        let mut events = hub.subscribe();
        let id = hub.start_welcome_turn(&bot, "Presentación".into()).unwrap();
        let (_, status) = hub.await_turn(id, Duration::from_secs(5)).await.unwrap();
        assert!(matches!(status, TurnStatus::Done { text } if text.starts_with(greeting)));
        assert_eq!(engine.count.load(Ordering::Relaxed), 2);
        let mut greetings = 0;
        let mut forms = 0;
        while let Ok(event) = events.try_recv() {
            match event {
                Event::MessageDone { text, .. } => {
                    assert!(text.starts_with(greeting), "{text}");
                    greetings += 1;
                }
                Event::QuestionAsked { question } => {
                    assert!(question.form.unwrap().skippable);
                    forms += 1;
                }
                Event::MessageDelta { .. } => panic!("se ha publicado texto parcial"),
                _ => {}
            }
        }
        assert_eq!((greetings, forms), (1, 1));
    }

    #[tokio::test]
    async fn first_failure_retries_once_and_only_publishes_success() {
        check_retry(1, "¡Hola! Soy Nube y organizo ideas.").await;
    }

    #[tokio::test]
    async fn second_failure_uses_local_greeting_without_third_attempt() {
        check_retry(2, "¡Hola! Soy Nube. Si quieres").await;
    }

    #[tokio::test]
    async fn expiry_skips_the_setup_without_waking_the_bot() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Nube", &[]);
        let mut events = hub.subscribe();
        let id = hub.start_welcome_turn(&bot, "Presentación".into()).unwrap();
        let (_, status) = hub.await_turn(id, Duration::from_secs(5)).await.unwrap();
        assert!(matches!(status, TurnStatus::Done { .. }));
        let q = std::iter::from_fn(|| events.try_recv().ok())
            .find_map(|e| match e {
                Event::QuestionAsked { question } => Some(question),
                _ => None,
            })
            .unwrap();
        let (expired, after) = hub
            .expire_question(q.id, q.expires_at_ms.unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(expired.answer.as_deref(), Some(SKIP));
        assert!(matches!(after, crate::hub::After::Nothing));
        assert!(hub.bot_proposals(true, Some(bot.id)).unwrap().is_empty());
        assert!(hub.list_routine_proposals(true).unwrap().is_empty());
    }
}
