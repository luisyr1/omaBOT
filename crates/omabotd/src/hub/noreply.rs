//! Ningún turno termina en silencio (#360).
//!
//! Al cerrar cada turno, el hub mira cómo ha acabado (`drive_engine`, `run_locked`):
//!
//! - **Vacío**: el motor termina sin texto, sin adjuntos y sin haber usado ninguna herramienta
//!   de omaBOT que la persona vea (`channel_post`, `ask_human`, `task_report`…). Si además no
//!   usó herramientas, se reintenta **una vez** solo, con una nota delante; si vuelve a salir
//!   vacío (o había usado herramientas), es un fallo.
//! - **Fallo** (error del motor, el proceso que muere sin respuesta, cuota, guardián de
//!   bucles…): además del evento `error` y la entrada de la línea de tiempo, se deja en el
//!   canal un aviso del sistema, «El turno de X terminó sin respuesta: …», con el id del turno
//!   y `in_reply_to` apuntando al mensaje al que no respondió. Las UIs lo pintan en el sitio de
//!   la respuesta y ofrecen «Reintentar» (`retry_turn`).
//! - El silencio a propósito no cuenta: un `NO_REPLY` de una rutina o una ronda (#348) sigue
//!   sin publicar nada. En avisos del equipo solo se omite la respuesta (#594).
//! - Los fallos de un trabajador con un intento abierto llegan además al Coordinador como
//!   incidencia (`after_dispatch_turn`, #310).

use omabot_proto::{Author, Bot, Channel, ErrorCode, Event, Message, MessageId, Reply, now_ms};

use super::{After, Failure, Hub, TURN_NOTICE_REASON_CHARS, TurnId, TurnJob, bad, not_found};

/// Motivo de un turno sin respuesta: en llano y con qué hacer si se reconoce el fallo, y detrás lo
/// que dijo el motor, que la app pliega (#1668). Lo que no se reconoce va tal cual. `from_account`:
/// el proveedor rechazó la cuenta o llegó a su límite; sin eso, un 401 puede ser de cualquier otra
/// cosa y solo se explica el fallo de red del motor.
fn failure_text(reason: &str, from_account: bool) -> String {
    let clip = |text: &str| crate::redact::clip(text, TURN_NOTICE_REASON_CHARS).0;
    // La sesión perdida ya llega explicada, con la orden para volver a iniciarla.
    let (what, original) = match reason.split_once(SIGNED_OUT_DETAIL) {
        Some((what, original)) if what.contains("ha perdido la sesión") => {
            (Some(what.to_owned()), original)
        }
        _ => (
            (from_account || omabot_engines::limits::provider_failure(reason).is_none())
                .then(|| {
                    let now = jiff::ZonedDateTime::now();
                    omabot_engines::limits::plain_explanation(reason, &now)
                })
                .flatten(),
            reason,
        ),
    };
    match what {
        Some(what) => format!("{what}\n\nMensaje original: {}", clip(original)),
        None => clip(reason),
    }
}

/// Lo que separa la explicación de `Hub::signed_out_turn` del error del motor.
const SIGNED_OUT_DETAIL: &str = " Detalle: ";

impl Hub {
    /// Ningún turno termina en silencio (#360): deja en el canal un aviso del sistema con el
    /// motivo. Tiene el id del turno (`reply_id`) y responde (`in_reply_to`) al mensaje al que
    /// el bot no contestó, así que las UIs lo pintan en el sitio de la respuesta y pueden
    /// reintentarlo con `retry_turn`. No lanza ningún turno.
    pub(super) fn post_turn_failed(
        &self,
        bot: &Bot,
        channel: &Channel,
        prompt: &Message,
        reply_id: TurnId,
        reason: &str,
        from_account: bool,
    ) {
        let reason = failure_text(self.redact(reason.trim()).trim(), from_account);
        let notice = Message {
            id: reply_id,
            channel_id: channel.id,
            author: Author::System,
            text: format!("El turno de {} terminó sin respuesta: {reason}", bot.name),
            client_id: None,
            recipient_bot_id: None,
            in_reply_to: Some(prompt.id),
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        // El mensaje al que respondía puede no estar guardado (un aviso retenido de una rutina
        // que no llegó a publicarse): entonces no hay nada que reintentar ni dónde avisar.
        if !self
            .db(|s| s.get_message(prompt.id))
            .is_ok_and(|m| m.is_some())
        {
            tracing::debug!(bot = %bot.id, turn = %reply_id, "turno sin respuesta: sin mensaje al que avisar");
            return;
        }
        let task = self.bound_turn_task(reply_id).flatten();
        if let Err(e) = self.db(|s| s.insert_turn_notice(&notice, bot.id, task)) {
            tracing::warn!(bot = %bot.id, turn = %reply_id, "no se pudo avisar del turno sin respuesta: {e}");
            return;
        }
        tracing::info!(bot = %bot.id, turn = %reply_id, "aviso de turno sin respuesta");
        self.emit(Event::MessageCreated { message: notice });
    }

    /// `retry_turn` (#360): el bot del aviso vuelve a responder al mismo mensaje, en un turno
    /// nuevo (por la cola del bot, como cualquier otro).
    pub(super) fn retry_turn(&self, message_id: MessageId) -> Result<(Reply, After), Failure> {
        let bot_id = self
            .dbx(|s| s.turn_notice_bot(message_id))?
            .ok_or_else(|| bad("ese mensaje no es el aviso de un turno sin respuesta"))?;
        let notice = self
            .dbx(|s| s.get_message(message_id))?
            .ok_or_else(|| not_found(format!("no existe el mensaje {message_id}")))?;
        let prompt_id = notice
            .in_reply_to
            .ok_or_else(|| bad("ese aviso no dice a qué mensaje respondía"))?;
        let prompt = self
            .dbx(|s| s.get_message(prompt_id))?
            .ok_or_else(|| not_found("el mensaje al que respondía ya no existe"))?;
        let bot = self
            .dbx(|s| s.get_bot(bot_id))?
            .ok_or_else(|| not_found("ese bot ya no está en el equipo"))?;
        let channel = self
            .dbx(|s| s.find_channel(&prompt.channel_id.to_string()))?
            .ok_or_else(|| not_found("ese canal ya no existe"))?;
        if channel.archived {
            return Err(bad(format!(
                "#{} está archivado: recupéralo para reintentar",
                channel.name
            )));
        }
        let _admission = self.update.admit()?;
        if self.is_draining() {
            return Err((
                ErrorCode::Conflict,
                "omabotd se está apagando: reinténtalo cuando vuelva".into(),
            ));
        }
        let task = self.dbx(|s| s.turn_notice_task(message_id))?;
        let team_notice = self.dbx(|s| s.is_team_notice(prompt.id))?;
        let reply_id = self.new_turn(bot.id);
        self.bind_turn_task(reply_id, task);
        if team_notice {
            self.mark_published_notice(reply_id);
        }
        tracing::info!(bot = %bot.id, turn = %reply_id, notice = %message_id, "reintento de un turno sin respuesta");
        Ok((
            Reply::TurnRetried {
                bot_id: bot.id,
                channel_id: channel.id,
                reply_id,
            },
            // Lo reintenta la persona desde la app (#342: turno suyo).
            After::RunTurn(Box::new(TurnJob {
                bot,
                channel,
                prompt,
                reply_id,
                origin: omabot_proto::TurnOrigin::Person,
            })),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use omabot_proto::{Author, Bot, Request, TimelineItem};

    use super::*;
    use crate::hub::TurnStatus;

    async fn two_retry_tasks(
        hub: &Arc<Hub>,
        bot: &Bot,
    ) -> (crate::worktrees::tests::Repo, Vec<omabot_proto::TaskId>) {
        use omabot_proto::{Task, TaskId, TaskState};
        let repo = crate::worktrees::tests::Repo::new();
        let mut tasks = Vec::new();
        for title in ["Primera tarea", "Segunda tarea"] {
            let task = hub
                .create_task(Task {
                    id: TaskId::nil(),
                    title: title.into(),
                    description: None,
                    state: TaskState::Pending,
                    repo: None,
                    issue_number: None,
                    assigned_bot_id: Some(bot.id),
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
            let task = hub
                .start_task(
                    task.id,
                    repo.path().to_string_lossy().into_owned(),
                    None,
                    None,
                )
                .await
                .unwrap()
                .0;
            tasks.push(task.id);
        }
        (repo, tasks)
    }

    #[tokio::test]
    async fn worktree_scope_retry_after_reopening_preserves_scope_and_team_notice() {
        let tmp = Hub::test_tempdir("omabot-tests-");
        let open = || {
            Hub::for_tests_in(
                tmp.path().to_path_buf(),
                omabot_store::Store::open(tmp.path()).unwrap(),
            )
        };
        let (failed_ids, task_id, _repo) = {
            let hub = open();
            let bot = hub.test_bot("Agenda", &[omabot_proto::CAP_DEV]);
            let (repo, tasks) = two_retry_tasks(&hub, &bot).await;
            let channel_id = bot.channel_id.unwrap();
            let channel = hub
                .db(|s| s.find_channel(&channel_id.to_string()))
                .unwrap()
                .unwrap();
            // Preparamos el mismo aviso de fallo que se habría guardado ante un error del
            // proveedor. Al reintentar, el motor falso ya puede devolver el marcador.
            let failed_ids = [true, false].map(|automatic| {
                let prompt = Message {
                    id: uuid::Uuid::now_v7(),
                    channel_id,
                    author: Author::System,
                    text: "[fake] /say NO_REPLY".into(),
                    client_id: None,
                    recipient_bot_id: None,
                    in_reply_to: None,
                    replies_to: None,
                    created_at_ms: now_ms(),
                    attachments: vec![],
                };
                hub.db(|s| {
                    if automatic {
                        s.insert_team_notice(&prompt)
                    } else {
                        s.insert_message(&prompt)
                    }
                })
                .unwrap();
                let failed = hub.new_turn(bot.id);
                hub.bind_turn_task(failed, automatic.then_some(tasks[0]));
                hub.post_turn_failed(&bot, &channel, &prompt, failed, "fallo ficticio", true);
                failed
            });
            (failed_ids, tasks[0], repo)
        };
        let hub = open();
        for (message_id, silent) in failed_ids.into_iter().zip([true, false]) {
            let mut events = hub.subscribe();
            let (reply, after) = hub.handle(Request::RetryTurn { message_id }).await;
            let Reply::TurnRetried { reply_id, .. } = reply else {
                panic!("{reply:?}")
            };
            let After::RunTurn(job) = after else {
                panic!("esperaba un turno");
            };
            hub.clone().run_turn(job).await;
            assert_eq!(
                hub.bound_turn_task(reply_id),
                Some(silent.then_some(task_id))
            );
            let (_, status) = hub
                .await_turn(reply_id, std::time::Duration::from_secs(5))
                .await
                .unwrap();
            assert!(matches!(status, TurnStatus::Done { .. }), "{status:?}");
            assert_eq!(
                hub.db(|s| s.get_message(reply_id)).unwrap().is_none(),
                silent
            );
            let mut published = false;
            while let Ok(event) = events.try_recv() {
                published |= matches!(event,
                    Event::MessageDelta { message_id, .. } | Event::MessageDone { message_id, .. }
                    if message_id == reply_id);
            }
            assert_eq!(published, !silent);
        }
    }

    /// Manda `text` al canal directo de `bot` y espera al final de su turno.
    async fn say(hub: &Arc<Hub>, bot: &Bot, text: &str) -> (TurnId, TurnStatus) {
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: text.into(),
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
        hub.clone().run_turn(job).await;
        let (_, status) = hub
            .await_turn(reply_id, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        (reply_id, status)
    }

    fn thread(hub: &Hub, bot: &Bot) -> Vec<Message> {
        hub.db(|s| s.recent_messages(bot.channel_id.unwrap(), 100))
            .unwrap()
    }

    #[tokio::test]
    async fn worktree_scope_retry_keeps_the_original_task_after_restart_and_reassignment() {
        use omabot_proto::{CAP_DEV, TaskState};
        let tmp = Hub::test_tempdir("omabot-retry-scope-");
        let open = || {
            Hub::for_tests_in(
                tmp.path().to_owned(),
                omabot_store::Store::open(tmp.path()).unwrap(),
            )
        };
        let hub = open();
        let bot = hub.test_bot("Agenda", &[CAP_DEV]);
        let (_repo, tasks) = two_retry_tasks(&hub, &bot).await;
        let original = hub
            .post_task_notice_after(
                &bot,
                "/vacio".into(),
                true,
                omabot_proto::TurnOrigin::System,
                None,
                Some(Some(tasks[0])),
            )
            .unwrap()
            .unwrap();
        let (_, status) = hub
            .await_turn(original, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(matches!(status, TurnStatus::Failed { .. }), "{status:?}");
        assert_eq!(
            hub.db(|s| s.turn_notice_task(original)).unwrap(),
            Some(tasks[0])
        );
        drop(hub);
        let hub = open();
        let (Reply::TurnRetried { reply_id, .. }, After::RunTurn(job)) =
            hub.retry_turn(original).unwrap()
        else {
            panic!("esperaba un reintento");
        };
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let worker = tokio::spawn(hub.clone().run_turn(job));
        tokio::task::yield_now().await;
        hub.update_task(tasks[1], |t| t.state = TaskState::InProgress)
            .unwrap();
        hub.update_task(tasks[0], |t| t.assigned_bot_id = None)
            .unwrap();
        drop(slot);
        worker.await.unwrap();
        assert_eq!(hub.bound_turn_task(reply_id), Some(Some(tasks[0])));
        let (_, status) = hub
            .await_turn(reply_id, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(
            matches!(status, TurnStatus::Failed { error } if error.contains("ya no está activa"))
        );
    }

    #[tokio::test]
    async fn an_empty_turn_is_retried_once_and_then_answers() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let (_, status) = say(&hub, &bot, "/vacio-una hola").await;
        assert!(matches!(status, TurnStatus::Done { .. }), "{status:?}");
        let msgs = thread(&hub, &bot);
        assert_eq!(msgs.len(), 2, "{msgs:?}");
        assert!(matches!(msgs[1].author, Author::Bot { .. }));
        assert!(!msgs[1].text.trim().is_empty());
        // El reintento queda en la línea de tiempo.
        let entries = hub.db(|s| s.bot_timeline(bot.id, None, 50)).unwrap().0;
        assert!(entries.iter().any(|e| matches!(
            &e.item,
            TimelineItem::Tool { tool, .. } if tool == super::super::EMPTY_RETRY_TOOL
        )));
    }

    #[tokio::test]
    async fn an_empty_turn_twice_leaves_a_notice_that_can_be_retried() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let mut events = hub.subscribe();
        let (reply_id, status) = say(&hub, &bot, "/vacio").await;
        let TurnStatus::Failed { error } = status else {
            panic!("{status:?}")
        };
        assert!(error.contains("sin texto"), "{error}");
        let msgs = thread(&hub, &bot);
        // La persona y el aviso, en el sitio de la respuesta; ninguna respuesta vacía.
        assert_eq!(msgs.len(), 2, "{msgs:?}");
        let notice = &msgs[1];
        assert_eq!(notice.author, Author::System);
        assert_eq!(notice.id, reply_id);
        assert_eq!(notice.in_reply_to, Some(msgs[0].id));
        assert!(
            notice
                .text
                .starts_with("El turno de Agenda terminó sin respuesta:"),
            "{}",
            notice.text
        );
        // Se anunció y queda el error en la línea de tiempo.
        let mut created = false;
        while let Ok(ev) = events.0.try_recv() {
            if let Event::MessageCreated { message } = ev.event
                && message.id == reply_id
            {
                created = true;
            }
        }
        assert!(created);
        let entries = hub.db(|s| s.bot_timeline(bot.id, None, 50)).unwrap().0;
        assert!(
            entries
                .iter()
                .any(|e| matches!(&e.item, TimelineItem::Error { .. }))
        );

        // Reintentar: el mismo bot responde al mismo mensaje en un turno nuevo.
        let (r, after) = hub
            .handle(Request::RetryTurn {
                message_id: notice.id,
            })
            .await;
        let Reply::TurnRetried {
            bot_id,
            reply_id: again,
            ..
        } = r
        else {
            panic!("{r:?}")
        };
        assert_eq!(bot_id, bot.id);
        assert_ne!(again, reply_id);
        assert_eq!(hub.bound_turn_task(again), Some(None));
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        assert_eq!(job.prompt.id, msgs[0].id);
        // Un mensaje cualquiera no se puede reintentar.
        let (r, _) = hub
            .handle(Request::RetryTurn {
                message_id: msgs[0].id,
            })
            .await;
        assert!(matches!(r, Reply::Error { .. }), "{r:?}");
    }

    #[tokio::test]
    async fn an_engine_that_dies_or_fails_leaves_a_notice() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        for (text, reason) in [
            ("/salida", "el motor terminó sin respuesta"),
            ("/fail ya", "fallo simulado"),
        ] {
            let (reply_id, status) = say(&hub, &bot, text).await;
            assert!(matches!(status, TurnStatus::Failed { .. }), "{status:?}");
            let notice = thread(&hub, &bot).pop().unwrap();
            assert_eq!(notice.id, reply_id);
            assert_eq!(notice.author, Author::System);
            assert!(notice.text.contains(reason), "{}", notice.text);
        }
    }

    #[tokio::test]
    async fn known_failures_say_what_to_do_and_keep_the_original() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        for (text, what, original) in [
            ("/sin-red", "Revisa tu conexión", "Could not resolve host"),
            ("/cuota", "Mira tu plan", "exceeded your current quota"),
            ("/auth", "Revísala en Ajustes", "invalid x-api-key"),
        ] {
            say(&hub, &bot, text).await;
            let notice = thread(&hub, &bot).pop().unwrap().text;
            let (head, detail) = notice.split_once("\n\nMensaje original: ").unwrap();
            assert!(
                head.starts_with("El turno de Agenda terminó sin respuesta: "),
                "{head}"
            );
            assert!(head.contains(what), "{head}");
            assert!(!head.contains(original), "{head}");
            assert!(detail.contains(original), "{detail}");
        }
        // Lo que no se reconoce no se esconde ni se adorna.
        assert_eq!(
            failure_text("fallo raro del motor", true),
            "fallo raro del motor"
        );
        // Lo que no viene del motor no se atribuye a la IA.
        let own = "no se pudo preparar la carpeta: HTTP 401";
        assert_eq!(failure_text(own, false), own);
        // La sesión perdida conserva su orden, sin una segunda explicación.
        assert_eq!(
            failure_text(
                "El motor codex ha perdido la sesión: vuelve a iniciarla con `codex login` en una \
                 terminal y reintenta el mensaje. No es un fallo del bot. Detalle: Please log in",
                true
            ),
            "El motor codex ha perdido la sesión: vuelve a iniciarla con `codex login` en una \
             terminal y reintenta el mensaje. No es un fallo del bot.\n\nMensaje original: Please log in"
        );
    }

    #[tokio::test]
    async fn silence_on_purpose_is_not_a_failure() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let mode = crate::silence::TurnMode {
            may_be_silent: true,
            fresh_session: true,
        };
        let turn = hub
            .post_quiet_notice(&bot, "Rutina de prueba\n[fake] /vacio".into(), mode)
            .unwrap();
        let (_, status) = hub
            .await_turn(turn, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(matches!(status, TurnStatus::Done { .. }), "{status:?}");
        // Ni el aviso retenido ni ningún aviso de fallo.
        let t = thread(&hub, &bot);
        assert!(t.is_empty(), "{t:?}");
    }

    #[test]
    fn visible_tools_count_as_an_answer() {
        use super::super::visible_tool;
        assert!(visible_tool("mcp__omabot__channel_post", ""));
        assert!(visible_tool("mcp__omabot__task_report", "{}"));
        assert!(visible_tool("mcp_tool_call", "omabot:ask_human {\"q\":1}"));
        assert!(!visible_tool("mcp__omabot__task_list", ""));
        assert!(!visible_tool("Bash", "echo"));
        assert!(!visible_tool("mcp_tool_call", "otro:channel_post"));
    }

    #[tokio::test]
    async fn a_team_notice_is_retryable_on_actual_failure_but_not_on_no_reply() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        for (command, silent) in [("/say NO_REPLY", true), ("/fail prueba", false)] {
            let turn = hub
                .post_notice(&bot, format!("Aviso de equipo\n[fake] {command}"), true)
                .unwrap()
                .unwrap();
            let (_, status) = hub
                .await_turn(turn, std::time::Duration::from_secs(5))
                .await
                .unwrap();
            assert_eq!(matches!(status, TurnStatus::Done { .. }), silent);
            assert_eq!(matches!(status, TurnStatus::Failed { .. }), !silent);
            let (reply, _) = hub.handle(Request::RetryTurn { message_id: turn }).await;
            assert_eq!(matches!(reply, Reply::TurnRetried { .. }), !silent);
        }
    }
}
