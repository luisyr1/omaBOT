//! Discord Gateway v10: identifica la sesión, mantiene latidos y reanuda por secuencia.

use std::{collections::HashMap, time::Duration};

use async_trait::async_trait;
use omabot_proto::{GatewayChatKind as ChatKind, GatewayKind, SecretString};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    ChatRef, FileKind, Gateway, GatewayResult, Inbound, Outbound, Received, RemoteFile, SenderRef,
    TurnReaction, socket::*,
};

pub const API: &str = "https://discord.com/api/v10";

#[derive(Clone)]
struct DiscordApi {
    http: reqwest::Client,
    base: String,
    token: SecretString,
}

pub struct Discord {
    api: DiscordApi,
    inbox: Inbox,
}

impl Discord {
    pub fn new(base: &str, token: SecretString) -> Result<Self, String> {
        if !opaque(token.expose()) {
            return Err("eso no parece un token de bot de Discord".into());
        }
        Ok(Self {
            api: DiscordApi {
                http: client()?,
                base: base.into(),
                token,
            },
            inbox: Inbox::default(),
        })
    }

    async fn send_text(
        &self,
        chat: &str,
        reply_to: Option<&str>,
        out: &Outbound,
    ) -> GatewayResult<String> {
        let mut body = message(out);
        if out.silent {
            body["flags"] = json!(4096);
        }
        if let Some(id) = reply_to {
            body["message_reference"] = json!({"message_id":id, "fail_if_not_exists":false});
            body["allowed_mentions"]["replied_user"] = json!(false);
        }
        let res = request(
            self.api
                .request(
                    reqwest::Method::POST,
                    &format!("channels/{}/messages", destination(chat)),
                )
                .json(&body),
            true,
        )
        .await?;
        field(&response_json(res, true).await?, "id")
            .map(str::to_owned)
            .ok_or_else(uncertain)
    }

    async fn reaction(
        &self,
        method: reqwest::Method,
        chat: &str,
        message_ref: &str,
        state: TurnReaction,
    ) -> GatewayResult<()> {
        let channel = destination(chat);
        if !snowflake(channel) || !snowflake(message_ref) {
            return Err(rejected("mensaje de reacción ilegible"));
        }
        // reqwest codifica el emoji Unicode al construir la URL.
        let path = format!(
            "channels/{channel}/messages/{message_ref}/reactions/{}/@me",
            state.emoji()
        );
        request(self.api.request(method, &path), true)
            .await
            .map(|_| ())
    }
}

#[derive(Default)]
struct Session {
    bot: String,
    resume: Option<(String, reqwest::Url)>,
    seq: Option<u64>,
    channels: HashMap<String, Channel>,
}

enum Channel {
    Room,
    Thread(String),
}

impl Session {
    fn channel(&mut self, data: &Value) {
        let Some(id) = field(data, "id").filter(|s| snowflake(s)) else {
            return;
        };
        let channel = match data["type"].as_u64() {
            Some(0 | 5 | 15 | 16) => Some(Channel::Room),
            Some(10..=12) => field(data, "parent_id")
                .filter(|s| snowflake(s))
                .map(|s| Channel::Thread(s.into())),
            _ => None,
        };
        if let Some(channel) = channel {
            self.channels.insert(id.into(), channel);
        }
    }

    fn chat(&self, id: &str, group: bool, mentioned: bool) -> Option<ChatRef> {
        if !snowflake(id) {
            return None;
        }
        let (base, thread) = if group {
            match self.channels.get(id)? {
                Channel::Room => (id, None),
                Channel::Thread(parent) => (parent.as_str(), Some(id.into())),
            }
        } else {
            (id, None)
        };
        Some(ChatRef {
            id: base.into(),
            kind: if group {
                ChatKind::Group
            } else {
                ChatKind::Direct
            },
            title: base.into(),
            thread,
            mentioned,
        })
    }
}

fn snowflake(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

impl DiscordApi {
    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}/{path}", self.base))
            .header("authorization", format!("Bot {}", self.token.expose()))
    }

    async fn get(&self, path: &str) -> GatewayResult<Value> {
        response_json(
            request(self.request(reqwest::Method::GET, path), false).await?,
            false,
        )
        .await
    }

    fn socket_url(&self, url: &str) -> GatewayResult<reqwest::Url> {
        let mut url = provider_url(url, &self.base, "wss", &["gateway.discord.gg"])?;
        url.set_query(Some("v=10&encoding=json"));
        Ok(url)
    }

    async fn listen(self, tx: Queue) {
        let mut session = Session::default();
        let mut delay = Duration::from_secs(1);
        loop {
            let error = match self.session(&tx, &mut session, &mut delay).await {
                Ok(()) => network("Discord pidió reconectar"),
                Err(error) => error,
            };
            if !retry(&tx, error, &mut delay).await {
                break;
            }
        }
    }

    async fn session(
        &self,
        tx: &Queue,
        session: &mut Session,
        delay: &mut Duration,
    ) -> GatewayResult<()> {
        let (url, login) = match (&session.resume, session.seq) {
            (Some((id, url)), Some(seq)) => (
                url.clone(),
                json!({"op":6,"d":{
                    "token":self.token.expose(),"session_id":id,"seq":seq
                }}),
            ),
            _ => {
                *session = Session::default();
                let gateway = self.get("gateway/bot").await?;
                let url = self.socket_url(
                    field(&gateway, "url")
                        .ok_or_else(|| network("Discord no dio una dirección de conexión"))?,
                )?;
                // GUILDS, GUILD_MESSAGES, DIRECT_MESSAGES y MESSAGE_CONTENT.
                (
                    url,
                    json!({"op":2,"d":{"token":self.token.expose(),"intents":(1 | (1 << 9) | (1 << 12) | (1 << 15)),
                    "properties":{"os":std::env::consts::OS,"browser":"omabot","device":"omabot"}}}),
                )
            }
        };
        let mut ws = connect(url).await?;
        let Frame::Json(hello) = tokio::time::timeout(TIMEOUT, receive(&mut ws))
            .await
            .map_err(|_| network("Discord no envió el saludo"))??
        else {
            return Err(network("Discord cerró el socket antes del saludo"));
        };
        let ms = hello["d"]["heartbeat_interval"]
            .as_u64()
            .filter(|ms| (10..=300_000).contains(ms) && hello["op"] == 10)
            .ok_or_else(|| network("saludo de Discord ilegible"))?;
        let jitter = u64::from(uuid::Uuid::now_v7().as_bytes()[15]) * ms / 256;
        let mut tick = tokio::time::interval_at(
            Instant::now() + Duration::from_millis(jitter),
            Duration::from_millis(ms),
        );
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ack = true;
        let mut connected = false;
        let started = Instant::now();
        send(&mut ws, &login).await?;
        loop {
            let frame = tokio::select! {
                _ = tokio::time::sleep_until(started + TIMEOUT), if !connected => {
                    return Err(network("Discord no confirmó la identificación"));
                }
                next = receive(&mut ws) => next?,
                _ = tick.tick() => {
                    if !ack { return Err(network("Discord no confirmó el latido")); }
                    send(&mut ws,&json!({"op":1,"d":session.seq})).await?;
                    ack = false;
                    continue;
                }
            };
            let frame = match frame {
                Frame::Json(frame) => frame,
                Frame::Control => continue,
                Frame::Closed(code) => {
                    match code {
                        4004 | 4010..=4014 => return Err(unauthorized()),
                        4003 | 4005 | 4007 | 4009 => session.resume = None,
                        4008 => {
                            return Err(super::GatewayError::new(
                                super::GatewayErrorKind::RateLimited(5),
                                "límite de conexión de Discord",
                            ));
                        }
                        _ => {}
                    }
                    return Ok(());
                }
            };
            match frame["op"].as_u64() {
                Some(0) => {
                    let data = &frame["d"];
                    match field(&frame, "t") {
                        Some("READY") => {
                            session.bot = field(&data["user"], "id")
                                .ok_or_else(|| network("Discord no identificó al bot"))?
                                .into();
                            let id = field(data, "session_id")
                                .ok_or_else(|| network("Discord no identificó la sesión"))?;
                            let url = self.socket_url(
                                field(data, "resume_gateway_url")
                                    .ok_or_else(|| network("Discord no indicó cómo reanudar"))?,
                            )?;
                            session.resume = Some((id.into(), url));
                            connected = true;
                            *delay = Duration::from_secs(1);
                            let _ = tx.try_send(Ok(Vec::new()));
                        }
                        Some("RESUMED") => {
                            connected = true;
                            *delay = Duration::from_secs(1);
                            let _ = tx.try_send(Ok(Vec::new()));
                        }
                        Some("GUILD_CREATE" | "THREAD_LIST_SYNC") => {
                            for entry in ["channels", "threads"]
                                .into_iter()
                                .flat_map(|key| data[key].as_array().into_iter().flatten())
                            {
                                session.channel(entry);
                            }
                        }
                        Some(
                            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE",
                        ) => session.channel(data),
                        Some("CHANNEL_DELETE" | "THREAD_DELETE") => {
                            if let Some(id) = field(data, "id") {
                                session.channels.remove(id);
                            }
                        }
                        Some("MESSAGE_CREATE" | "INTERACTION_CREATE") => {
                            if let Some(item) = inbound(&frame, session) {
                                enqueue(tx, item)?;
                            }
                        }
                        _ => {}
                    }
                    session.seq = frame["s"].as_u64().or(session.seq);
                }
                Some(1) => {
                    send(&mut ws, &json!({"op":1,"d":session.seq})).await?;
                    ack = false;
                }
                Some(7) => return Ok(()),
                Some(9) => {
                    if frame["d"].as_bool() != Some(true) {
                        session.resume = None;
                    }
                    *delay = (*delay).max(Duration::from_secs(2));
                    return Ok(());
                }
                Some(11) => ack = true,
                _ => {}
            }
        }
    }
}

fn inbound(frame: &Value, session: &Session) -> Option<Received> {
    let d = &frame["d"];
    let guild = !d["guild_id"].is_null();
    let id = field(d, "id").filter(|s| snowflake(s))?;
    let item = match field(frame, "t")? {
        "MESSAGE_CREATE" => {
            if field(d, "webhook_id").is_some() || !matches!(d["type"].as_u64(), Some(0 | 19)) {
                return None;
            }
            let sender = sender(&d["author"], &session.bot)?;
            let mentioned = d["mentions"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|m| field(m, "id") == Some(&session.bot));
            let text = d["content"]
                .as_str()
                .unwrap_or_default()
                .replace(&format!("<@{}>", session.bot), "")
                .replace(&format!("<@!{}>", session.bot), "")
                .trim()
                .to_owned();
            let files = d["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .take(10)
                .filter_map(|f| {
                    Some(RemoteFile {
                        id: field(f, "url")?.into(),
                        name: field(f, "filename").unwrap_or("adjunto").into(),
                        size: f["size"].as_u64(),
                        kind: FileKind::Document,
                    })
                })
                .collect();
            Inbound::Message {
                chat: session.chat(field(d, "channel_id")?, guild, mentioned)?,
                sender,
                message_ref: id.into(),
                text,
                reply_to: field(&d["message_reference"], "message_id").map(str::to_owned),
                quote: field(&d["referenced_message"], "content").map(str::to_owned),
                files,
            }
        }
        "INTERACTION_CREATE" if d["type"] == 3 && d["data"]["component_type"] == 2 => {
            let user = if guild {
                &d["member"]["user"]
            } else {
                &d["user"]
            };
            let token = field(d, "token").filter(|s| opaque(s))?;
            Inbound::Button {
                chat: session.chat(
                    field(d, "channel_id").or_else(|| field(&d["channel"], "id"))?,
                    guild,
                    false,
                )?,
                sender: sender(user, &session.bot)?,
                callback_id: SecretString::new(format!("{id}/{token}")),
                data: field(&d["data"], "custom_id")?.into(),
                message_ref: field(&d["message"], "id").map(str::to_owned),
            }
        }
        _ => return None,
    };
    Some(Received {
        cursor: id.into(),
        item: Some(item),
    })
}

fn sender(user: &Value, bot: &str) -> Option<SenderRef> {
    let id = field(user, "id")?;
    let is_bot =
        id == bot || user["bot"].as_bool() == Some(true) || user["system"].as_bool() == Some(true);
    (!is_bot).then(|| SenderRef {
        id: id.into(),
        name: field(user, "username").unwrap_or(id).into(),
        is_bot,
    })
}

fn destination(chat: &str) -> &str {
    chat.split_once('/').map_or(chat, |(_, thread)| thread)
}

fn message(out: &Outbound) -> Value {
    // Discord limita a cinco filas de cinco botones.
    let flat: Vec<_> = out.buttons.iter().flatten().take(25).collect();
    let components: Vec<Value> = flat.chunks(5).map(|row| json!({"type":1,
        "components":row.iter().map(|b| json!({"type":2,"style":2,"label":b.label,"custom_id":b.data})).collect::<Vec<_>>()
    })).collect();
    json!({"content":out.text,"allowed_mentions":{"parse":[]},"components":components})
}

#[async_trait]
impl Gateway for Discord {
    fn kind(&self) -> GatewayKind {
        GatewayKind::Discord
    }
    // Aun con 2000 caracteres representados por pares UTF-16 no se supera el límite.
    fn max_text(&self) -> usize {
        1000
    }
    fn max_upload(&self) -> u64 {
        FILE_LIMIT
    }
    async fn whoami(&self) -> GatewayResult<String> {
        let me = self.api.get("users/@me").await?;
        Ok(format!(
            "@{}",
            field(&me, "username").ok_or_else(|| network("Discord no identificó al bot"))?
        ))
    }
    async fn poll(&self, _: Option<&str>) -> GatewayResult<Vec<Received>> {
        self.inbox.poll(|tx| self.api.clone().listen(tx)).await
    }
    async fn send(&self, chat: &str, out: &Outbound) -> GatewayResult<String> {
        self.send_text(chat, None, out).await
    }
    async fn send_reply(
        &self,
        chat: &str,
        message_ref: &str,
        out: &Outbound,
    ) -> GatewayResult<String> {
        self.send_text(chat, Some(message_ref), out).await
    }
    async fn edit(&self, chat: &str, r: &str, out: &Outbound) -> GatewayResult<()> {
        request(
            self.api
                .request(
                    reqwest::Method::PATCH,
                    &format!("channels/{}/messages/{r}", destination(chat)),
                )
                .json(&message(out)),
            true,
        )
        .await
        .map(|_| ())
    }
    async fn delete(&self, chat: &str, r: &str) -> GatewayResult<()> {
        request(
            self.api.request(
                reqwest::Method::DELETE,
                &format!("channels/{}/messages/{r}", destination(chat)),
            ),
            true,
        )
        .await
        .map(|_| ())
    }
    async fn react(&self, chat: &str, r: &str, state: TurnReaction) -> GatewayResult<()> {
        self.reaction(reqwest::Method::PUT, chat, r, state).await
    }
    async fn unreact(&self, chat: &str, r: &str, state: TurnReaction) -> GatewayResult<()> {
        self.reaction(reqwest::Method::DELETE, chat, r, state).await
    }
    async fn answer_button(&self, callback: &str, text: &str) -> GatewayResult<()> {
        let (id, token) = callback
            .split_once('/')
            .ok_or_else(|| rejected("pulsación ilegible"))?;
        let payload = if text.is_empty() {
            json!({"type":6})
        } else {
            json!({"type":4,"data":{"content":text,"flags":64,"allowed_mentions":{"parse":[]}}})
        };
        // El token de interacción autoriza esta petición. No se guarda ni se registra.
        request(
            self.api
                .http
                .post(format!(
                    "{}/interactions/{id}/{token}/callback",
                    self.api.base
                ))
                .json(&payload),
            true,
        )
        .await
        .map(|_| ())
    }
    async fn send_file(
        &self,
        chat: &str,
        name: &str,
        bytes: Vec<u8>,
        caption: &str,
        silent: bool,
    ) -> GatewayResult<String> {
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(rejected("el adjunto supera el límite de subida"));
        }
        let mut body = message(&Outbound::plain(caption));
        if silent {
            body["flags"] = json!(4096);
        }
        let form = reqwest::multipart::Form::new()
            .text("payload_json", body.to_string())
            .part(
                "files[0]",
                reqwest::multipart::Part::bytes(bytes).file_name(name.to_owned()),
            );
        let res = request(
            self.api
                .request(
                    reqwest::Method::POST,
                    &format!("channels/{}/messages", destination(chat)),
                )
                .multipart(form),
            true,
        )
        .await?;
        field(&response_json(res, true).await?, "id")
            .map(str::to_owned)
            .ok_or_else(uncertain)
    }
    async fn fetch_file(&self, file: &RemoteFile, max: u64) -> GatewayResult<Vec<u8>> {
        let url = provider_url(
            &file.id,
            &self.api.base,
            "https",
            &["cdn.discordapp.com", "media.discordapp.net"],
        )?;
        download(self.api.http.get(url), file, max).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{
        Button, GatewayErrorKind,
        socket::tests::{Peer, received},
    };
    use tokio::net::TcpListener;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    const TOKEN: &str = concat!("bot.", "discord.", "ficticio");

    fn discord(server: &MockServer) -> Discord {
        Discord::new(&server.uri(), SecretString::new(TOKEN)).unwrap()
    }

    #[tokio::test]
    async fn discord_progress_reacts_to_the_original_inside_its_thread() {
        let http = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/channels/22/messages/31/reactions/%F0%9F%91%8D/@me"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/channels/22/messages/31/reactions/%F0%9F%91%80/@me"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/channels/22/messages"))
            .and(body_json(json!({
                "content":"Turno en curso", "flags":4096,
                "message_reference":{"message_id":"31","fail_if_not_exists":false},
                "allowed_mentions":{"parse":[],"replied_user":false},
                "components":[{"type":1,"components":[{"type":2,"style":2,"label":"Parar","custom_id":"s:prueba"}]}]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"32"})))
            .expect(1)
            .mount(&http)
            .await;
        let gw = discord(&http);
        gw.react("21/22", "31", TurnReaction::Done).await.unwrap();
        gw.unreact("21/22", "31", TurnReaction::Received)
            .await
            .unwrap();
        let mut panel = Outbound::plain("Turno en curso").silent(true);
        panel.buttons = vec![vec![Button {
            label: "Parar".into(),
            data: "s:prueba".into(),
        }]];
        assert_eq!(gw.send_reply("21/22", "31", &panel).await.unwrap(), "32");
    }
    #[tokio::test]
    async fn discord_gateway_identifies_beats_and_resumes_a_thread() {
        let http = MockServer::start().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        Mock::given(method("GET"))
            .and(path("/gateway/bot"))
            .and(header("authorization", format!("Bot {TOKEN}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"url":url})))
            .expect(1)
            .mount(&http)
            .await;
        let peer = tokio::spawn(async move {
            let hello = json!({"op":10,"d":{"heartbeat_interval":500}});
            let mut first = Peer::accept(&listener).await;
            first.send(hello.clone()).await;
            let identify = first.recv().await;
            assert_eq!(identify["op"], 2);
            assert_eq!(identify["d"]["token"], TOKEN);
            assert_eq!(identify["d"]["intents"], 37377);
            first.send(json!({"op":0,"s":1,"t":"READY","d":{"session_id":"prueba","resume_gateway_url":url,"user":{"id":"99"}}})).await;
            first.send(json!({"op":0,"s":2,"t":"GUILD_CREATE","d":{"channels":[{"id":"21","type":0}],"threads":[{"id":"22","type":11,"parent_id":"21"}]}})).await;
            assert_eq!(first.recv().await["op"], 1);
            first.send(json!({"op":11})).await;
            first.send(json!({"op":7})).await;
            drop(first);
            let mut resumed = Peer::accept(&listener).await;
            resumed.send(hello).await;
            let resume = resumed.recv().await;
            assert_eq!(resume["op"], 6);
            assert_eq!(resume["d"]["session_id"], "prueba");
            assert_eq!(resume["d"]["seq"], 2);
            resumed.send(json!({"op":0,"s":3,"t":"MESSAGE_CREATE","d":{"id":"31","type":0,"guild_id":"20",
                "channel_id":"22","author":{"id":"45","username":"Persona"},"mentions":[{"id":"99"}],
                "content":"<@99> hola"
            }})).await;
            resumed
                .send(json!({"op":0,"s":4,"t":"INTERACTION_CREATE","d":{
                    "id":"32","type":3,"guild_id":"20","channel_id":"22",
                    "member":{"user":{"id":"45"}},"token":"interaccion-ficticia",
                    "message":{"id":"30"},"data":{"component_type":2,"custom_id":"s:prueba"}
                }}))
                .await;
            resumed
                .send(json!({"op":0,"s":5,"t":"RESUMED","d":{}}))
                .await;
            loop {
                let heartbeat = resumed.recv().await;
                assert_eq!(heartbeat["op"], 1);
                resumed.send(json!({"op":11})).await;
                if heartbeat["d"] == 5 {
                    break;
                }
            }
        });
        let discord = discord(&http);
        let item = received(&discord).await;
        assert_eq!(item.cursor, "31");
        let Inbound::Message { chat, text, .. } = item.item.unwrap() else {
            panic!("mensaje esperado")
        };
        assert_eq!(
            (chat.id.as_str(), chat.thread.as_deref(), chat.mentioned),
            ("21", Some("22"), true)
        );
        assert_eq!(text, "hola");
        let pressed = received(&discord).await;
        assert_eq!(pressed.cursor, "32");
        assert!(
            matches!(pressed.item, Some(Inbound::Button { chat, sender, callback_id, data, message_ref })
            if chat.id == "21" && chat.thread.as_deref() == Some("22") && sender.id == "45"
                && callback_id.expose() == "32/interaccion-ficticia" && data == "s:prueba"
                && message_ref.as_deref() == Some("30"))
        );
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn discord_rest_handles_components_limits_and_uncertain_sends() {
        let http = MockServer::start().await;
        let out = Outbound {
            buttons: vec![vec![Button {
                data: "q:prueba:0".into(),
                label: "Sí".into(),
            }]],
            ..Outbound::plain("Hola @everyone").silent(true)
        };
        let mut body = message(&out);
        assert_eq!(
            body["components"][0]["components"][0]["custom_id"],
            "q:prueba:0"
        );
        assert_eq!(body["allowed_mentions"]["parse"], json!([]));
        body["flags"] = json!(4096);
        Mock::given(method("POST"))
            .and(path("/channels/22/messages"))
            .and(body_json(body))
            .and(header("authorization", format!("Bot {TOKEN}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"33"})))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/channels/23/messages"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1.5"))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/channels/24/messages"))
            .respond_with(ResponseTemplate::new(502))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST")).and(path("/interactions/42/callback-ficticio/callback"))
            .and(body_json(json!({"type":4,"data":{"content":"Respondido","flags":64,"allowed_mentions":{"parse":[]}}})))
            .respond_with(ResponseTemplate::new(204)).expect(1).mount(&http).await;
        Mock::given(method("POST"))
            .and(path("/channels/25/messages"))
            .and(wiremock::matchers::header_exists("content-type"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"34"})))
            .expect(1)
            .mount(&http)
            .await;
        let discord = discord(&http);
        assert_eq!(discord.send("21/22", &out).await.unwrap(), "33");
        assert_eq!(
            discord.send("23", &out).await.unwrap_err().kind,
            GatewayErrorKind::RateLimited(2)
        );
        assert_eq!(
            discord.send("24", &out).await.unwrap_err().kind,
            GatewayErrorKind::Uncertain
        );
        assert_eq!(
            discord
                .send_file("25", "nota.txt", b"hola".to_vec(), "", true)
                .await
                .unwrap(),
            "34"
        );
        discord
            .answer_button("42/callback-ficticio", "Respondido")
            .await
            .unwrap();
    }
}
