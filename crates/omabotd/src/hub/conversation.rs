//! Nueva conversación con un bot (#378): olvida la sesión del motor del bot en un canal y deja
//! un aviso que hace de separador. El historial sigue en el canal; la memoria, los ficheros,
//! las rutinas y la configuración no se tocan.
//!
//! Un turno que ya estaba en marcha guardaría su sesión al acabar y la conversación vieja
//! volvería. Para que no pase, cada (bot, canal) lleva una época: el turno la anota al empezar
//! y solo guarda su sesión si nadie la ha cambiado entretanto.

use std::collections::HashMap;
use std::sync::Mutex;

use omabot_proto::{
    Author, BotId, ChannelId, Event, Message, NEW_CONVERSATION_MARK, Reply, now_ms,
};

use super::{After, Failure, Hub, lock, not_found};

/// Épocas de las sesiones por (bot, canal): sube con cada nueva conversación.
#[derive(Default)]
pub(super) struct SessionEpochs(Mutex<HashMap<(BotId, ChannelId), u64>>);

impl SessionEpochs {
    pub(super) fn current(&self, bot: BotId, channel: ChannelId) -> u64 {
        lock(&self.0).get(&(bot, channel)).copied().unwrap_or(0)
    }

    pub(super) fn bump(&self, bot: BotId, channel: ChannelId) {
        *lock(&self.0).entry((bot, channel)).or_insert(0) += 1;
    }
}

/// Texto del separador.
pub(crate) fn separator_text(bot_name: &str) -> String {
    format!(
        "{NEW_CONVERSATION_MARK} {bot_name} empieza de cero: no recuerda lo hablado arriba, pero \
         conserva su memoria, sus ficheros y sus rutinas."
    )
}

/// ¿Es `m` el separador de una conversación nueva?
pub(crate) fn is_separator(m: &Message) -> bool {
    m.author == Author::System && m.text.starts_with(NEW_CONVERSATION_MARK)
}

impl Hub {
    /// `new_conversation`: olvida las sesiones del bot en el canal y deja el separador.
    pub(super) fn new_conversation(
        &self,
        bot_id: BotId,
        channel_id: Option<ChannelId>,
    ) -> Result<(Reply, After), Failure> {
        let bot = self.active_bot(bot_id)?;
        let channel_id = channel_id
            .or(bot.channel_id)
            .ok_or_else(|| not_found(format!("{} no tiene canal", bot.name)))?;
        let channel = self
            .dbx(|s| s.find_channel(&channel_id.to_string()))?
            .ok_or_else(|| not_found(format!("no existe el canal {channel_id}")))?;
        let message = Message {
            id: omabot_store::new_id(),
            channel_id: channel.id,
            author: Author::System,
            text: separator_text(&bot.name),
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
        self.dbx(|s| {
            s.commit_conversation_change(
                bot.id,
                &message,
                None,
                &super::compaction::key(bot.id, channel.id),
                None,
            )?;
            self.session_epochs.bump(bot.id, channel.id);
            Ok(())
        })?;
        tracing::info!(bot = %bot.id, channel = %channel.id, "nueva conversación");
        self.emit(Event::MessageCreated {
            message: message.clone(),
        });
        Ok((
            Reply::ConversationReset {
                bot_id: bot.id,
                channel_id: channel.id,
                message,
            },
            After::Nothing,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{Bot, ErrorCode, Request};
    use std::sync::Arc;
    use std::time::Duration;
    use uuid::Uuid;

    async fn send_and_wait(hub: &Arc<Hub>, bot: &Bot, text: &str) {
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
        if let After::RunTurn(job) = after {
            tokio::spawn(hub.clone().run_turn(job));
        }
        hub.await_turn(reply_id, Duration::from_secs(5))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn new_conversation_forgets_the_session_and_keeps_history_and_memory() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[omabot_proto::CAP_MEMORY]);
        let ch = bot.channel_id.unwrap();
        // Un turno guarda su sesión: el siguiente la reanudaría.
        send_and_wait(&hub, &bot, "hola").await;
        let before = hub.db(|s| s.engine_session(bot.id, ch, "fake")).unwrap();
        assert!(before.is_some());
        hub.add_memory(
            bot.id,
            "Le gusta el té.",
            omabot_proto::MemoryOrigin::Person,
        )
        .unwrap();
        let history = hub.db(|s| s.recent_messages(ch, 50)).unwrap().len();

        let mut events = hub.subscribe();
        let (reply, _) = hub
            .handle(Request::NewConversation {
                bot_id: bot.id,
                channel_id: None,
            })
            .await;
        let Reply::ConversationReset {
            message,
            channel_id,
            ..
        } = reply
        else {
            panic!("{reply:?}")
        };
        assert_eq!(channel_id, ch);
        assert!(is_separator(&message), "{}", message.text);
        assert!(matches!(
            events.try_recv(),
            Ok(Event::MessageCreated { .. })
        ));
        // Sin sesión: el siguiente turno no reanuda la anterior.
        assert_eq!(
            hub.db(|s| s.engine_session(bot.id, ch, "fake")).unwrap(),
            None
        );
        // El historial sigue, con el separador al final; la memoria, intacta.
        let msgs = hub.db(|s| s.recent_messages(ch, 50)).unwrap();
        assert_eq!(msgs.len(), history + 1);
        assert!(is_separator(msgs.last().unwrap()));
        assert_eq!(hub.bot_memory(bot.id).unwrap().entries.len(), 1);

        // El turno siguiente empieza una sesión nueva.
        send_and_wait(&hub, &bot, "¿seguimos?").await;
        let after = hub.db(|s| s.engine_session(bot.id, ch, "fake")).unwrap();
        assert!(after.is_some() && after != before, "{before:?} → {after:?}");

        // Un bot que no existe.
        let (reply, _) = hub
            .handle(Request::NewConversation {
                bot_id: Uuid::now_v7(),
                channel_id: None,
            })
            .await;
        assert!(matches!(
            reply,
            Reply::Error {
                code: ErrorCode::NotFound,
                ..
            }
        ));
    }

    #[test]
    fn a_turn_started_before_the_reset_does_not_bring_its_session_back() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lumi", &[]);
        let ch = bot.channel_id.unwrap();
        let epoch = hub.session_epochs.current(bot.id, ch);
        hub.new_conversation(bot.id, None).unwrap();
        let channel = hub
            .db(|s| s.find_channel(&ch.to_string()))
            .unwrap()
            .unwrap();
        // El turno viejo acaba ahora: su sesión no se guarda.
        let scope = super::super::session_scope(None, None, false);
        hub.save_session(&bot, &channel, ("fake", &scope), "vieja", epoch);
        assert_eq!(
            hub.db(|s| s.engine_session(bot.id, ch, "fake")).unwrap(),
            None
        );
        let now = hub.session_epochs.current(bot.id, ch);
        hub.save_session(&bot, &channel, ("fake", &scope), "nueva", now);
        assert_eq!(
            hub.db(|s| s.engine_session(bot.id, ch, "fake"))
                .unwrap()
                .as_deref(),
            Some("nueva")
        );
    }
}
