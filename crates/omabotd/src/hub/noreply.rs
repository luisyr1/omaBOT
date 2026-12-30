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
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: Some(prompt.id),
            // Conserva los mensajes agrupados, excepto los destinos de una respuesta de bot
            // usada como traspaso. Los avisos agrupados de sistema tienen su propia ruta.
            replies_to: (!matches!(prompt.author, Author::Bot { .. }))
                .then(|| prompt.replies_to.clone())
                .flatten(),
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
        // Para que «Reintentar» no pierda quién lo lanzó ni lo que había leído (#1665).
        if let Some(saved) = self.turn_provenance(reply_id)
            && let Err(e) = self.db(|s| s.set_turn_notice_origin(notice.id, &saved))
        {
            tracing::warn!(turn = %reply_id, "no se pudo guardar el origen del turno: {e}");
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
        let mut prompt = self
            .dbx(|s| s.get_message(prompt_id))?
            .ok_or_else(|| not_found("el mensaje al que respondía ya no existe"))?;
        let bot = self
            .dbx(|s| s.get_bot(bot_id))?
            .ok_or_else(|| not_found("ese bot ya no está en el equipo"))?;
        let channel = self
            .dbx(|s| s.find_channel(&prompt.channel_id.to_string()))?
            .ok_or_else(|| not_found("ese canal ya no existe"))?;
        if matches!(prompt.author, Author::Human)
            && let Some(ids) = notice.replies_to.as_ref().filter(|ids| ids.len() > 1)
        {
            let mut messages = ids
                .iter()
                .map(|id| {
                    self.dbx(|s| s.get_message(*id))?
                        .ok_or_else(|| not_found("un mensaje del turno ya no existe"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !ids.contains(&prompt.id)
                || messages.iter().any(|message| {
                    message.channel_id != channel.id || !matches!(message.author, Author::Human)
                })
            {
                return Err(bad("los mensajes del turno ya no pertenecen a este canal"));
            }
            messages.sort_by_key(|message| message.id);
            prompt.text = messages
                .iter()
                .filter(|message| !message.text.trim().is_empty())
                .map(|message| {
                    self.with_reply_context(bot_id, message.in_reply_to, message.text.trim())
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            prompt.attachments = messages
                .into_iter()
                .flat_map(|message| message.attachments)
                .collect();
            prompt.in_reply_to = None;
            prompt.replies_to = Some(ids.clone());
        }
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
        let prompt = if prompt.author == Author::System {
            self.retry_prompt(prompt, notice.replies_to.as_deref())?
        } else {
            prompt
        };
        // El reintento es el mismo turno otra vez (#1665): mismo origen y lo mismo leído. Si
        // no se guardó (avisos anteriores), nace contaminado.
        let saved = self
            .dbx(|s| s.turn_notice_origin(message_id))?
            .as_deref()
            .and_then(Self::parse_provenance);
        let (origin, read, strict) = saved.unwrap_or_else(|| {
            let origin = if team_notice {
                // Tras una caída puede quedar solo la traza de entrada. Conservar
                // el origen externo del lote sin conceder autoridad de la persona.
                self.db(|s| s.timeline_of_turn(message_id))
                    .unwrap_or_default()
                    .into_iter()
                    .find_map(|e| match e.item {
                        omabot_proto::TimelineItem::Message {
                            message_id: id,
                            author: Author::System,
                            origin: Some(origin),
                            ..
                        } if origin.is_external()
                            && (id == prompt.id
                                || prompt
                                    .replies_to
                                    .as_ref()
                                    .is_some_and(|ids| ids.contains(&id))) =>
                        {
                            Some(origin)
                        }
                        _ => None,
                    })
                    .unwrap_or(omabot_proto::TurnOrigin::System)
            } else if matches!(prompt.author, Author::Human) {
                omabot_proto::TurnOrigin::Person
            } else {
                omabot_proto::TurnOrigin::System
            };
            (
                origin,
                super::outflow::Read::direct(super::outflow::Source::Third),
                Some("reintenta un turno del que no se guardó el origen".into()),
            )
        });
        let reply_id = self.new_turn(bot.id);
        self.born_reading(reply_id, read, strict);
        self.bind_turn_task(reply_id, task);
        if team_notice {
            self.mark_published_notice(reply_id);
            let ids = prompt.replies_to.clone().unwrap_or_else(|| vec![prompt.id]);
            self.restore_reading(message_id, reply_id);
            for id in &ids {
                self.restore_reading(*id, reply_id);
            }
            self.link_pending(reply_id, ids);
        }
        tracing::info!(bot = %bot.id, turn = %reply_id, notice = %message_id, "reintento de un turno sin respuesta");
        Ok((
            Reply::TurnRetried {
                bot_id: bot.id,
                channel_id: channel.id,
                reply_id,
            },
            // Lo pide la persona desde la app, pero lo que se repite es el turno de quien lo
            // lanzó (#1665).
            After::RunTurn(Box::new(TurnJob {
                bot,
                channel,
                prompt,
                reply_id,
                origin,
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
                    engine: None,
                    model: None,
                    notice_for: None,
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
    async fn retry_replays_every_message_from_a_failed_batch_in_order_once() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let channel_id = bot.channel_id.unwrap();
        let parent = Message {
            id: uuid::Uuid::now_v7(),
            channel_id,
            author: Author::Human,
            text: "mensaje anterior al que responde el segundo".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        hub.db(|s| s.insert_message(&parent)).unwrap();
        let Reply::Attachment { attachment } = hub
            .handle(Request::UploadAttachment {
                upload_id: None,
                name: "informe.txt".into(),
                mime: Some("text/plain".into()),
                size: 4,
                offset: 0,
                data: "aG9sYQ==".into(),
                last: true,
            })
            .await
            .0
        else {
            panic!("falta el adjunto de prueba");
        };
        let make_message = |text: &str| Message {
            id: uuid::Uuid::now_v7(),
            channel_id,
            author: Author::Human,
            text: text.into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let first = make_message("primer mensaje del lote");
        let second = Message {
            in_reply_to: Some(parent.id),
            attachments: vec![attachment.clone()],
            ..make_message("segundo mensaje del lote")
        };
        hub.db(|s| s.insert_message(&first)).unwrap();
        hub.db(|s| s.insert_message(&second)).unwrap();
        let combined = Message {
            text: format!(
                "{}\n\n{}",
                hub.with_reply_context(bot.id, first.in_reply_to, first.text.trim()),
                hub.with_reply_context(bot.id, second.in_reply_to, second.text.trim())
            ),
            replies_to: Some(vec![first.id, second.id]),
            ..second.clone()
        };
        let failed = hub.new_turn(bot.id);
        hub.begin_origin(failed, omabot_proto::TurnOrigin::Person);
        let channel = hub
            .db(|s| s.find_channel(&channel_id.to_string()))
            .unwrap()
            .unwrap();
        hub.post_turn_failed(&bot, &channel, &combined, failed, "fallo ficticio", true);

        let (Reply::TurnRetried { .. }, After::RunTurn(job)) = hub.retry_turn(failed).unwrap()
        else {
            panic!("esperaba un reintento");
        };
        assert_eq!(job.prompt.text, combined.text);
        assert_eq!(job.prompt.replies_to, Some(vec![first.id, second.id]));
        assert_eq!(job.prompt.text.matches("mensaje del lote").count(), 2);
        assert_eq!(
            job.prompt
                .text
                .matches("mensaje anterior al que responde el segundo")
                .count(),
            1
        );
        assert_eq!(job.prompt.attachments, vec![attachment]);
        assert_eq!(job.prompt.in_reply_to, None);
        assert_eq!(
            hub.decorate_prompt(bot.id, job.prompt.clone()).text,
            job.prompt.text
        );

        let reply_id = job.reply_id;
        let slot = hub.hold_dispatch_turn_for_tests(bot.id).await;
        let worker = tokio::spawn(hub.clone().run_turn(job));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !hub
                .queue_of(bot.id)
                .iter()
                .any(|queued| queued.id == reply_id)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("el reintento no entró en la cola");
        assert!(hub.clean_person_turn(reply_id));
        assert!(hub.approval_request_text(reply_id).is_none());
        drop(slot);
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn retry_keeps_system_batch_metadata_without_treating_it_as_human_messages() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let channel_id = bot.channel_id.unwrap();
        let make_notice = |text: &str| Message {
            id: uuid::Uuid::now_v7(),
            channel_id,
            author: Author::System,
            text: text.into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let first = make_notice("primer aviso agrupado");
        let mut last = make_notice("último aviso agrupado");
        last.replies_to = Some(vec![first.id, last.id]);
        hub.db(|s| s.insert_message(&first)).unwrap();
        hub.db(|s| s.insert_message(&last)).unwrap();
        let channel = hub
            .db(|s| s.find_channel(&channel_id.to_string()))
            .unwrap()
            .unwrap();
        let failed = hub.new_turn(bot.id);
        hub.post_turn_failed(&bot, &channel, &last, failed, "fallo ficticio", true);

        let notice = hub.db(|s| s.get_message(failed)).unwrap().unwrap();
        assert_eq!(notice.replies_to, Some(vec![first.id, last.id]));
        let (Reply::TurnRetried { .. }, After::RunTurn(job)) = hub.retry_turn(failed).unwrap()
        else {
            panic!("el lote de sistema no debe rechazarse como lote humano");
        };
        assert_eq!(job.prompt.id, last.id);
    }

    #[tokio::test]
    async fn retry_does_not_copy_reply_targets_from_a_bot_handoff() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let channel_id = bot.channel_id.unwrap();
        let human = Message {
            id: uuid::Uuid::now_v7(),
            channel_id,
            author: Author::Human,
            text: "petición original".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        let handoff = Message {
            id: uuid::Uuid::now_v7(),
            channel_id,
            author: Author::Bot { bot_id: bot.id },
            text: "traspaso al bot".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: Some(human.id),
            replies_to: Some(vec![human.id]),
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        hub.db(|s| s.insert_message(&human)).unwrap();
        hub.db(|s| s.insert_message(&handoff)).unwrap();
        let channel = hub
            .db(|s| s.find_channel(&channel_id.to_string()))
            .unwrap()
            .unwrap();
        let failed = hub.new_turn(bot.id);
        hub.post_turn_failed(&bot, &channel, &handoff, failed, "fallo ficticio", true);
        let notice = hub.db(|s| s.get_message(failed)).unwrap().unwrap();
        assert_eq!(notice.replies_to, None);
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
    async fn an_empty_turn_after_a_failed_mcp_call_is_not_replayed() {
        for command in ["/mcp-fail-empty", "/mcp-open-empty"] {
            let hub = Hub::for_tests();
            let bot = hub.test_bot("Agenda", &[]);
            let (_, status) = say(&hub, &bot, command).await;
            assert!(
                matches!(status, TurnStatus::Failed { ref error } if error.contains("sin texto")),
                "{command}: {status:?}"
            );
            let entries = hub.db(|s| s.bot_timeline(bot.id, None, 50)).unwrap().0;
            assert!(
                !entries.iter().any(|entry| matches!(
                    &entry.item,
                    TimelineItem::Tool { tool, .. } if tool == super::super::EMPTY_RETRY_TOOL
                )),
                "{command}: {entries:?}"
            );
            let mcp_rows = entries
                .iter()
                .filter(|entry| {
                    matches!(
                        &entry.item,
                        TimelineItem::Tool { tool, .. } if tool == "mcp_tool_call"
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(mcp_rows.len(), 1, "{command}: {entries:?}");
            if command == "/mcp-fail-empty" {
                assert!(
                    matches!(
                        &mcp_rows[0].item,
                        TimelineItem::Tool {
                            is_error: true,
                            result: Some(_),
                            ..
                        }
                    ),
                    "{command}: {entries:?}"
                );
            } else {
                assert!(
                    matches!(&mcp_rows[0].item, TimelineItem::Tool { result: None, .. }),
                    "{command}: {entries:?}"
                );
            }
        }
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

    /// #1665, punto 2: «Reintentar» repite el turno de quien lo lanzó, con lo que había leído;
    /// no lo convierte en un turno limpio de la persona.
    #[tokio::test]
    async fn a_retry_keeps_the_origin_and_what_the_turn_had_read() {
        use crate::hub::outflow::{Read, Source};
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Agenda", &[]);
        let turn = hub
            .post_notice(&bot, "Aviso de la forja\n[fake] /fail prueba".into(), true)
            .unwrap()
            .unwrap();
        hub.born_reading(
            turn,
            Read::of(Source::Forge),
            Some("trae una revisión de fuera".into()),
        );
        let (_, status) = hub
            .await_turn(turn, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(matches!(status, TurnStatus::Failed { .. }), "{status:?}");
        let (reply, after) = hub.handle(Request::RetryTurn { message_id: turn }).await;
        let Reply::TurnRetried { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        assert_eq!(job.origin, TurnOrigin::System);
        assert_eq!(
            hub.reading_for_tests(reply_id),
            Some((
                Read::of(Source::Forge),
                Some("trae una revisión de fuera".into())
            ))
        );
        // Un aviso anterior, sin origen guardado: el reintento nace contaminado.
        hub.db(|s| s.set_turn_notice_origin(turn, "ilegible"))
            .unwrap();
        let (reply, after) = hub.handle(Request::RetryTurn { message_id: turn }).await;
        let Reply::TurnRetried { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        assert!(matches!(after, After::RunTurn(_)));
        let (read, strict) = hub.reading_for_tests(reply_id).unwrap();
        assert!(read.has(Source::Third) && strict.is_some());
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
