//! Doble local para fijar el contrato que necesitaría un futuro adaptador de Teams.
//! No implementa ni simula el transporte de Microsoft.

use super::*;
use std::{
    collections::{HashSet, VecDeque},
    sync::Mutex,
};

const SEP: char = '|';

#[derive(Default)]
struct TeamsMemory {
    selected: HashSet<(String, String)>,
    batches: Mutex<VecDeque<GatewayResult<Vec<Received>>>>,
    polls: Mutex<Vec<Option<String>>>,
    sent: Mutex<Vec<(String, String, Outbound)>>,
}

impl TeamsMemory {
    fn select(&mut self, team: &str, channel: &str) {
        self.selected.insert((team.into(), channel.into()));
    }

    fn destination(team: &str, channel: &str, thread: &str) -> String {
        format!("{team}{SEP}{channel}{SEP}{thread}")
    }

    fn reject() -> GatewayError {
        GatewayError::new(
            GatewayErrorKind::Rejected,
            "destino de Teams fuera de la selección",
        )
    }

    fn check<'a>(&self, destination: &'a str) -> GatewayResult<(&'a str, &'a str, &'a str)> {
        let mut parts = destination.split(SEP);
        let (Some(team), Some(channel), Some(thread), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Self::reject());
        };
        if !self.selected.contains(&(team.into(), channel.into())) || thread.is_empty() {
            return Err(Self::reject());
        }
        Ok((team, channel, thread))
    }

    fn check_message_ref(&self, destination: &str, message_ref: &str) -> GatewayResult<()> {
        let (team, channel, thread) = self.check(destination)?;
        let expected = format!("{team}{SEP}{channel}{SEP}{thread}{SEP}");
        if message_ref
            .strip_prefix(&expected)
            .is_none_or(str::is_empty)
        {
            return Err(Self::reject());
        }
        Ok(())
    }
}

#[async_trait]
impl Gateway for TeamsMemory {
    // GatewayKind todavía no incluye Teams; el doble prueba las estructuras comunes sin
    // incorporar el proveedor al catálogo ni activar integración.
    fn kind(&self) -> GatewayKind {
        GatewayKind::Slack
    }
    fn max_text(&self) -> usize {
        4_000
    }
    async fn whoami(&self) -> GatewayResult<String> {
        Ok("@teams-local".into())
    }
    async fn poll(&self, cursor: Option<&str>) -> GatewayResult<Vec<Received>> {
        self.polls.lock().unwrap().push(cursor.map(str::to_owned));
        let batch = self
            .batches
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()))?;
        Ok(batch
            .into_iter()
            .map(|mut event| {
                let selected = match event.item.as_ref() {
                    Some(Inbound::Message { chat, .. }) => self
                        .check(&chat.id)
                        .is_ok_and(|(_, _, thread)| chat.thread.as_deref() == Some(thread)),
                    Some(_) => false,
                    None => true,
                };
                if !selected {
                    event.item = None;
                }
                event
            })
            .collect())
    }
    async fn send(&self, chat: &str, out: &Outbound) -> GatewayResult<String> {
        self.check(chat)?;
        self.sent
            .lock()
            .unwrap()
            .push((chat.into(), String::new(), out.clone()));
        Ok(format!("teams-message-{}", self.sent.lock().unwrap().len()))
    }
    async fn send_reply(
        &self,
        chat: &str,
        message_ref: &str,
        out: &Outbound,
    ) -> GatewayResult<String> {
        self.check_message_ref(chat, message_ref)?;
        self.sent
            .lock()
            .unwrap()
            .push((chat.into(), message_ref.into(), out.clone()));
        Ok(format!("teams-message-{}", self.sent.lock().unwrap().len()))
    }
    async fn edit(&self, chat: &str, message_ref: &str, _out: &Outbound) -> GatewayResult<()> {
        self.check_message_ref(chat, message_ref)
    }
    async fn delete(&self, chat: &str, message_ref: &str) -> GatewayResult<()> {
        self.check_message_ref(chat, message_ref)
    }
    async fn answer_button(&self, _callback_id: &str, _text: &str) -> GatewayResult<()> {
        Ok(())
    }
    async fn send_file(
        &self,
        chat: &str,
        _name: &str,
        _bytes: Vec<u8>,
        _caption: &str,
        _silent: bool,
    ) -> GatewayResult<String> {
        self.check(chat)?;
        Ok("teams-file-local".into())
    }
    async fn fetch_file(&self, _file: &RemoteFile, _max_bytes: u64) -> GatewayResult<Vec<u8>> {
        Ok(Vec::new())
    }
}

fn received(cursor: &str, team: &str, channel: &str, thread: &str) -> Received {
    let destination = TeamsMemory::destination(team, channel, thread);
    Received {
        cursor: cursor.into(),
        item: Some(Inbound::Message {
            chat: ChatRef {
                id: destination.clone(),
                kind: GatewayChatKind::Group,
                title: format!("{team}/{channel}"),
                thread: Some(thread.into()),
                mentioned: false,
            },
            sender: SenderRef {
                id: "user-local".into(),
                name: "Persona local".into(),
                is_bot: false,
            },
            message_ref: format!("{destination}{SEP}message-{cursor}"),
            text: format!("mensaje-{cursor}"),
            reply_to: None,
            quote: None,
            files: Vec::new(),
        }),
    }
}

#[tokio::test]
async fn aisla_equipo_canal_hilo_conserva_cursor_y_reintenta_sondeo() {
    let mut gateway = TeamsMemory::default();
    for (team, channel) in [
        ("equipo-a", "canal-a"),
        ("equipo-a", "canal-b"),
        ("equipo-b", "canal-a"),
    ] {
        gateway.select(team, channel);
    }
    gateway.batches.lock().unwrap().extend([
        Err(GatewayError::new(
            GatewayErrorKind::Network,
            "fallo local recuperable",
        )),
        Ok(vec![
            received("c1", "equipo-a", "canal-a", "hilo-1"),
            received("c2", "equipo-a", "canal-a", "hilo-2"),
            received("c3", "equipo-a", "canal-b", "hilo-1"),
            received("c4", "equipo-b", "canal-a", "hilo-1"),
            received("c5", "equipo-ajeno", "canal-a", "hilo-1"),
            received("c6", "equipo-a", "canal-ajeno", "hilo-1"),
        ]),
    ]);
    assert_eq!(
        gateway.poll(Some("cursor-previo")).await.unwrap_err().kind,
        GatewayErrorKind::Network
    );
    let events = gateway.poll(Some("cursor-previo")).await.unwrap();
    assert_eq!(
        *gateway.polls.lock().unwrap(),
        [Some("cursor-previo".into()), Some("cursor-previo".into())]
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.cursor.as_str())
            .collect::<Vec<_>>(),
        ["c1", "c2", "c3", "c4", "c5", "c6"]
    );
    assert!(events[4].item.is_none());
    assert!(events[5].item.is_none());
    let chats = events[..4]
        .iter()
        .map(|event| match event.item.as_ref().unwrap() {
            Inbound::Message {
                chat, message_ref, ..
            } => (chat.id.clone(), chat.thread.clone(), message_ref.clone()),
            _ => panic!("mensaje esperado"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        chats
            .iter()
            .map(|(id, thread, _)| (id.as_str(), thread.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("equipo-a|canal-a|hilo-1", Some("hilo-1")),
            ("equipo-a|canal-a|hilo-2", Some("hilo-2")),
            ("equipo-a|canal-b|hilo-1", Some("hilo-1")),
            ("equipo-b|canal-a|hilo-1", Some("hilo-1")),
        ]
    );
    for (id, _, message_ref) in &chats {
        gateway
            .send_reply(id, message_ref, &Outbound::plain("respuesta local"))
            .await
            .unwrap();
    }
    assert_eq!(
        gateway
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(destination, reference, _)| (destination.as_str(), reference.as_str()))
            .collect::<Vec<_>>(),
        chats
            .iter()
            .map(|(id, _, reference)| (id.as_str(), reference.as_str()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        gateway
            .send(
                &TeamsMemory::destination("equipo-ajeno", "canal-a", "hilo-1"),
                &Outbound::plain("no enviar")
            )
            .await
            .unwrap_err()
            .kind,
        GatewayErrorKind::Rejected
    );
    assert_eq!(
        gateway
            .send_reply(
                &TeamsMemory::destination("equipo-a", "canal-a", "hilo-1"),
                &chats[2].2,
                &Outbound::plain("referencia cruzada")
            )
            .await
            .unwrap_err()
            .kind,
        GatewayErrorKind::Rejected
    );
    let selected_chat = &chats[0];
    for result in [
        gateway
            .edit(
                &selected_chat.0,
                &chats[2].2,
                &Outbound::plain("referencia cruzada"),
            )
            .await,
        gateway.delete(&selected_chat.0, &chats[2].2).await,
    ] {
        assert_eq!(result.unwrap_err().kind, GatewayErrorKind::Rejected);
    }
}
