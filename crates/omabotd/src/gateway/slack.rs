//! Slack Socket Mode: conexión saliente con el token de aplicación y Web API con el del bot.

use std::time::Duration;

use async_trait::async_trait;
use omabot_proto::{GatewayChatKind as ChatKind, GatewayKind, SecretString};
use serde_json::{Value, json};

use super::{
    ChatRef, FileKind, Gateway, GatewayError, GatewayErrorKind, GatewayResult, Inbound, Outbound,
    Received, RemoteFile, SenderRef, TextFormat, TurnReaction, socket::*,
};

pub const API: &str = "https://slack.com/api";

#[derive(Clone)]
struct SlackApi {
    http: reqwest::Client,
    base: String,
    bot: SecretString,
    app: SecretString,
}

pub struct Slack {
    api: SlackApi,
    inbox: Inbox,
}

impl Slack {
    /// Los dos tokens se guardan juntos en una sola entrada del llavero.
    pub fn new(base: &str, token: SecretString) -> Result<Self, String> {
        let Some((bot, app)) = token.expose().split_once(' ') else {
            return Err(
                "Slack necesita el token de bot y el de aplicación separados por un espacio".into(),
            );
        };
        let valid = |token: &str, prefix: &str| token.strip_prefix(prefix).is_some_and(opaque);
        if !valid(bot, "xoxb-") || !valid(app, "xapp-") {
            return Err("Slack necesita un token de bot (xoxb) y otro de aplicación (xapp)".into());
        }
        Ok(Self {
            api: SlackApi {
                http: client()?,
                base: base.into(),
                bot: SecretString::new(bot),
                app: SecretString::new(app),
            },
            inbox: Inbox::default(),
        })
    }
}

impl SlackApi {
    async fn call(&self, method: &str, body: Value, writes: bool) -> GatewayResult<Value> {
        let mut req = self.http.post(format!("{}/{method}", self.base));
        if method == "apps.connections.open" {
            req = req
                .bearer_auth(self.app.expose())
                .header("content-type", "application/x-www-form-urlencoded");
        } else if method == "files.getUploadURLExternal" {
            req = req.bearer_auth(self.bot.expose()).form(&body);
        } else {
            req = req.bearer_auth(self.bot.expose()).json(&body);
        }
        let value = response_json(request(req, writes).await?, writes).await?;
        if value["ok"].as_bool() == Some(true) {
            return Ok(value);
        }
        Err(match value["error"].as_str() {
            Some("already_reacted") if method == "reactions.add" => return Ok(value),
            Some("no_reaction") if method == "reactions.remove" => return Ok(value),
            Some(
                "invalid_auth"
                | "not_authed"
                | "token_revoked"
                | "account_inactive"
                | "not_allowed_token_type",
            ) => unauthorized(),
            Some("missing_scope") if !writes => unauthorized(),
            Some("internal_error" | "fatal_error") if writes => uncertain(),
            Some("internal_error" | "fatal_error") => network("Slack no está disponible"),
            Some("ratelimited") => GatewayError::new(
                GatewayErrorKind::RateLimited(5),
                "límite de peticiones de Slack",
            ),
            Some(_) => rejected("Slack rechazó la operación"),
            None if writes => uncertain(),
            None => network("respuesta ilegible de Slack"),
        })
    }

    async fn socket_url(&self) -> GatewayResult<reqwest::Url> {
        let open = self.call("apps.connections.open", json!({}), false).await?;
        provider_url(
            field(&open, "url").ok_or_else(|| network("Slack no dio una dirección de conexión"))?,
            &self.base,
            "wss",
            &[
                "wss-primary.slack.com",
                "wss-backup.slack.com",
                "wss.slack.com",
            ],
        )
    }

    async fn reaction(
        &self,
        method: &str,
        chat: &str,
        message_ref: &str,
        state: TurnReaction,
    ) -> GatewayResult<()> {
        let name = match state {
            TurnReaction::Received => "eyes",
            TurnReaction::Thinking => "thinking_face",
            TurnReaction::Done => "thumbsup",
            TurnReaction::Stopped => "sleeping",
            TurnReaction::Failed => "thumbsdown",
        };
        let channel = chat.split('/').next().unwrap_or(chat);
        self.call(
            method,
            json!({"channel":channel, "timestamp":message_ref, "name":name}),
            true,
        )
        .await
        .map(|_| ())
    }

    async fn listen(self, tx: Queue) {
        let mut delay = Duration::from_secs(1);
        loop {
            let error = match self.session(&tx, &mut delay).await {
                Ok(()) => network("Slack pidió reconectar"),
                Err(error) => error,
            };
            if !retry(&tx, error, &mut delay).await {
                break;
            }
        }
    }

    async fn session(&self, tx: &Queue, delay: &mut Duration) -> GatewayResult<()> {
        let auth = self.call("auth.test", json!({}), false).await?;
        let bot_id =
            field(&auth, "user_id").ok_or_else(|| network("Slack no identificó al bot"))?;
        let team_id =
            field(&auth, "team_id").ok_or_else(|| network("Slack no identificó el espacio"))?;
        let mut ws = connect(self.socket_url().await?).await?;
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(90), receive(&mut ws))
                .await
                .map_err(|_| network("Slack dejó de enviar tramas"))??;
            let frame = match frame {
                Frame::Json(frame) => frame,
                Frame::Closed(_) => return Ok(()),
                Frame::Control => continue,
            };
            match field(&frame, "type") {
                Some("hello") => {
                    *delay = Duration::from_secs(1);
                    let _ = tx.try_send(Ok(Vec::new()));
                }
                Some("disconnect") => return Ok(()),
                _ => {}
            }
            if let Some(envelope) = field(&frame, "envelope_id") {
                if let Some(item) = inbound(&frame, bot_id, team_id) {
                    enqueue(tx, item)?;
                }
                send(&mut ws, &json!({"envelope_id": envelope})).await?;
            }
        }
    }
}

fn chat(id: &str, thread: Option<&str>, mentioned: bool) -> Option<ChatRef> {
    (opaque(id) && thread.is_none_or(opaque)).then(|| ChatRef {
        id: id.into(),
        kind: if id.starts_with('D') {
            ChatKind::Direct
        } else {
            ChatKind::Group
        },
        title: id.into(),
        thread: thread.map(str::to_owned),
        mentioned,
    })
}

fn inbound(frame: &Value, bot_id: &str, team_id: &str) -> Option<Received> {
    let payload = &frame["payload"];
    let (cursor, item) = match field(frame, "type")? {
        "events_api" if field(payload, "team_id") == Some(team_id) => {
            let event = &payload["event"];
            if field(event, "type") != Some("message")
                || !matches!(
                    field(event, "subtype"),
                    None | Some("file_share" | "thread_broadcast")
                )
                || event["is_ext_shared_channel"].as_bool() == Some(true)
                || payload["is_ext_shared_channel"].as_bool() == Some(true)
            {
                return None;
            }
            let user = field(event, "user")?;
            if user == bot_id || field(event, "bot_id").is_some() {
                return None;
            }
            let ts = field(event, "ts").filter(|s| opaque(s))?;
            let thread = field(event, "thread_ts").filter(|root| *root != ts);
            let text = event["text"].as_str().unwrap_or_default();
            let mention = format!("<@{bot_id}>");
            let mentioned = text.contains(&mention);
            let text = text.replace(&mention, "");
            let text = text
                .trim()
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&");
            let files = event["files"]
                .as_array()
                .into_iter()
                .flatten()
                .take(10)
                .filter_map(|f| {
                    Some(RemoteFile {
                        id: field(f, "url_private_download")
                            .or_else(|| field(f, "url_private"))?
                            .into(),
                        name: field(f, "name").unwrap_or("adjunto").into(),
                        size: f["size"].as_u64(),
                        kind: FileKind::Document,
                    })
                })
                .collect();
            (
                field(payload, "event_id")?.to_owned(),
                Inbound::Message {
                    chat: chat(field(event, "channel")?, thread, mentioned)?,
                    sender: SenderRef {
                        id: user.into(),
                        name: user.into(),
                        is_bot: false,
                    },
                    message_ref: ts.into(),
                    text,
                    reply_to: thread.map(str::to_owned),
                    quote: None,
                    files,
                },
            )
        }
        "interactive"
            if field(payload, "type") == Some("block_actions")
                && field(&payload["team"], "id") == Some(team_id) =>
        {
            let action = payload["actions"].as_array()?.first()?;
            if !field(action, "action_id")?.starts_with("omabot_") {
                return None;
            }
            let channel = field(&payload["channel"], "id")?;
            let user = field(&payload["user"], "id")?;
            let cursor = format!("{channel}:{user}:{}", field(action, "action_ts")?);
            (
                cursor.clone(),
                Inbound::Button {
                    chat: chat(channel, field(&payload["message"], "thread_ts"), false)?,
                    sender: SenderRef {
                        id: user.into(),
                        name: user.into(),
                        is_bot: user == bot_id,
                    },
                    callback_id: SecretString::new(cursor),
                    data: field(action, "value")?.into(),
                    message_ref: field(&payload["container"], "message_ts").map(str::to_owned),
                },
            )
        }
        _ => return None,
    };
    Some(Received {
        cursor,
        item: Some(item),
    })
}

fn message(chat: &str, out: &Outbound) -> Value {
    let (chat, thread) = chat
        .split_once('/')
        .map_or((chat, None), |(c, t)| (c, Some(t)));
    // No resuelve menciones, ni expande enlaces con peticiones de Slack.
    let text = out
        .text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut body = json!({"channel":chat, "text":text, "unfurl_links":false, "unfurl_media":false,
        "mrkdwn":out.format == TextFormat::Markdown, "blocks":[]});
    if let Some(thread) = thread {
        body["thread_ts"] = json!(thread);
    }
    let blocks: Vec<Value> = out
        .buttons
        .iter()
        .filter(|row| !row.is_empty())
        .enumerate()
        .map(|(i, row)| {
            let elements: Vec<Value> = row
                .iter()
                .enumerate()
                .map(|(j, b)| {
                    json!({
                        "type":"button", "action_id":format!("omabot_{i}_{j}"), "value":b.data,
                        "text":{"type":"plain_text","text":b.label}
                    })
                })
                .collect();
            json!({"type":"actions","elements":elements})
        })
        .collect();
    if !blocks.is_empty() {
        let section = if out.format == TextFormat::Markdown {
            json!({"type":"mrkdwn","text":text,"verbatim":true})
        } else {
            json!({"type":"plain_text","text":text})
        };
        let mut all = vec![json!({"type":"section","text":section})];
        all.extend(blocks);
        body["blocks"] = json!(all);
    }
    body
}

#[async_trait]
impl Gateway for Slack {
    fn kind(&self) -> GatewayKind {
        GatewayKind::Slack
    }
    fn max_text(&self) -> usize {
        590
    }
    fn max_upload(&self) -> u64 {
        FILE_LIMIT
    }
    async fn whoami(&self) -> GatewayResult<String> {
        let auth = self.api.call("auth.test", json!({}), false).await?;
        self.api.socket_url().await?;
        Ok(format!("@{}", field(&auth, "user").unwrap_or("Slack")))
    }
    async fn poll(&self, _: Option<&str>) -> GatewayResult<Vec<Received>> {
        self.inbox.poll(|tx| self.api.clone().listen(tx)).await
    }
    async fn send(&self, chat: &str, out: &Outbound) -> GatewayResult<String> {
        let result = self
            .api
            .call("chat.postMessage", message(chat, out), true)
            .await?;
        field(&result, "ts")
            .map(str::to_owned)
            .ok_or_else(uncertain)
    }
    async fn send_reply(
        &self,
        chat: &str,
        message_ref: &str,
        out: &Outbound,
    ) -> GatewayResult<String> {
        if chat.contains('/') {
            self.send(chat, out).await
        } else {
            self.send(&format!("{chat}/{message_ref}"), out).await
        }
    }
    async fn edit(&self, chat: &str, r: &str, out: &Outbound) -> GatewayResult<()> {
        let mut body = message(chat, out);
        body["ts"] = json!(r);
        body["as_user"] = json!(true);
        if let Some(obj) = body.as_object_mut() {
            obj.remove("thread_ts");
            obj.remove("unfurl_links");
            obj.remove("unfurl_media");
            obj.remove("mrkdwn");
        }
        self.api.call("chat.update", body, true).await.map(|_| ())
    }
    async fn delete(&self, chat: &str, r: &str) -> GatewayResult<()> {
        let channel = chat.split('/').next().unwrap_or(chat);
        self.api
            .call("chat.delete", json!({"channel":channel, "ts":r}), true)
            .await
            .map(|_| ())
    }
    async fn react(&self, chat: &str, r: &str, state: TurnReaction) -> GatewayResult<()> {
        self.api.reaction("reactions.add", chat, r, state).await
    }
    async fn unreact(&self, chat: &str, r: &str, state: TurnReaction) -> GatewayResult<()> {
        self.api.reaction("reactions.remove", chat, r, state).await
    }
    async fn answer_button(&self, _: &str, _: &str) -> GatewayResult<()> {
        // El sobre ya se confirmó por el socket y el Hub actualiza la tarjeta.
        Ok(())
    }
    async fn send_file(
        &self,
        chat: &str,
        name: &str,
        bytes: Vec<u8>,
        caption: &str,
        _: bool,
    ) -> GatewayResult<String> {
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(rejected("el adjunto supera el límite de subida"));
        }
        let start = self
            .api
            .call(
                "files.getUploadURLExternal",
                json!({"filename":name, "length":bytes.len()}),
                false,
            )
            .await?;
        let id = field(&start, "file_id").ok_or_else(|| network("Slack no preparó el adjunto"))?;
        let url = provider_url(
            field(&start, "upload_url").ok_or_else(|| network("Slack no preparó el adjunto"))?,
            &self.api.base,
            "https",
            &["files.slack.com"],
        )?;
        request(
            self.api
                .http
                .post(url)
                .header("content-type", "application/octet-stream")
                .body(bytes),
            false,
        )
        .await?;
        let (channel, thread) = chat
            .split_once('/')
            .map_or((chat, None), |(c, t)| (c, Some(t)));
        let mut body = json!({"channel_id":channel, "files":[{"id":id,"title":name}],"initial_comment":caption});
        if let Some(thread) = thread {
            body["thread_ts"] = json!(thread);
        }
        self.api
            .call("files.completeUploadExternal", body, true)
            .await?;
        Ok(id.into())
    }
    async fn fetch_file(&self, file: &RemoteFile, max: u64) -> GatewayResult<Vec<u8>> {
        let url = provider_url(&file.id, &self.api.base, "https", &["files.slack.com"])?;
        download(
            self.api.http.get(url).bearer_auth(self.api.bot.expose()),
            file,
            max,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::{
        Button,
        socket::tests::{Peer, received},
    };
    use tokio::net::TcpListener;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    const BOT: &str = concat!("xoxb-", "bot-ficticio");
    const APP: &str = concat!("xapp-", "app-ficticia");

    fn slack(server: &MockServer) -> Slack {
        Slack::new(&server.uri(), SecretString::new(format!("{BOT} {APP}"))).unwrap()
    }

    #[tokio::test]
    async fn slack_progress_reacts_to_the_child_and_replies_in_the_root_thread() {
        let http = MockServer::start().await;
        for (api, name, no_change) in [
            ("reactions.add", "thumbsup", "already_reacted"),
            ("reactions.remove", "eyes", "no_reaction"),
        ] {
            Mock::given(method("POST"))
                .and(path(format!("/{api}")))
                .and(body_json(
                    json!({"channel":"C1","timestamp":"164.0","name":name}),
                ))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"ok":false,"error":no_change})),
                )
                .expect(1)
                .mount(&http)
                .await;
        }
        Mock::given(method("POST"))
            .and(path("/chat.postMessage"))
            .and(body_json(json!({
                "channel":"C1", "text":"Turno en curso", "thread_ts":"163.0",
                "unfurl_links":false, "unfurl_media":false, "mrkdwn":false,
                "blocks":[
                    {"type":"section","text":{"type":"plain_text","text":"Turno en curso"}},
                    {"type":"actions","elements":[{"type":"button","action_id":"omabot_0_0",
                        "text":{"type":"plain_text","text":"Parar"},"value":"s:prueba"}]}
                ]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true,"ts":"165.0"})))
            .expect(2)
            .mount(&http)
            .await;
        let gw = slack(&http);
        gw.react("C1/163.0", "164.0", TurnReaction::Done)
            .await
            .unwrap();
        gw.unreact("C1/163.0", "164.0", TurnReaction::Received)
            .await
            .unwrap();
        let mut panel = Outbound::plain("Turno en curso").silent(true);
        panel.buttons = vec![vec![Button {
            label: "Parar".into(),
            data: "s:prueba".into(),
        }]];
        assert_eq!(
            gw.send_reply("C1/163.0", "164.0", &panel).await.unwrap(),
            "165.0"
        );
        assert_eq!(gw.send_reply("C1", "163.0", &panel).await.unwrap(), "165.0");
    }

    #[tokio::test]
    async fn slack_socket_acks_envelopes_and_reopens_without_a_webhook() {
        let http = MockServer::start().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        Mock::given(method("POST"))
            .and(path("/auth.test"))
            .and(header("authorization", format!("Bearer {BOT}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok":true,"user_id":"UBOT","team_id":"TPRUEBA","user":"pruebas"
            })))
            .expect(2)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/apps.connections.open"))
            .and(header("authorization", format!("Bearer {APP}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok":true,"url":format!("ws://{}",listener.local_addr().unwrap())
            })))
            .expect(2)
            .mount(&http)
            .await;
        let peer = tokio::spawn(async move {
            let mut first = Peer::accept(&listener).await;
            first.send(json!({"type":"hello"})).await;
            first.send(json!({"type":"events_api","envelope_id":"ignorado","payload":{
                "team_id":"OTRO","event_id":"fuera","event":{"type":"message","channel":"D1","user":"U1","ts":"163.0","text":"intruso"}
            }})).await;
            assert_eq!(first.recv().await, json!({"envelope_id":"ignorado"}));
            first
                .send(json!({"type":"disconnect","reason":"refresh_requested"}))
                .await;
            drop(first);
            let mut second = Peer::accept(&listener).await;
            second.send(json!({"type":"hello"})).await;
            second.send(json!({"type":"events_api","envelope_id":"sobre","payload":{
                "team_id":"TPRUEBA","event_id":"evento","event":{"type":"message","channel":"C1","user":"U1","ts":"164.0",
                "thread_ts":"163.0","text":"<@UBOT> hola &amp; mundo","files":[{"url_private":"https://files.slack.com/f","name":"nota.txt","size":12}]}
            }})).await;
            assert_eq!(second.recv().await, json!({"envelope_id":"sobre"}));
            second.send(json!({"type":"interactive","envelope_id":"boton","payload":{
                "type":"block_actions","team":{"id":"TPRUEBA"},"user":{"id":"U1"},"channel":{"id":"D1"},
                "actions":[{"action_id":"omabot_0_0","action_ts":"165.0","value":"q:prueba:0"}],
                "container":{"message_ts":"164.0"}
            }})).await;
            assert_eq!(second.recv().await, json!({"envelope_id":"boton"}));
        });
        let slack = slack(&http);
        let item = received(&slack).await;
        assert_eq!(item.cursor, "evento");
        let Inbound::Message {
            chat, text, files, ..
        } = item.item.unwrap()
        else {
            panic!("mensaje esperado")
        };
        assert_eq!(
            (chat.id.as_str(), chat.thread.as_deref(), chat.mentioned),
            ("C1", Some("163.0"), true)
        );
        assert_eq!(text, "hola & mundo");
        assert_eq!(files[0].name, "nota.txt");
        let button = received(&slack).await;
        assert!(
            matches!(button.item, Some(Inbound::Button { chat, data, message_ref, .. })
            if chat.kind == ChatKind::Direct && data == "q:prueba:0"
                && message_ref.as_deref() == Some("164.0"))
        );
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn slack_rest_posts_card_and_uploads_in_thread_and_bounds_download() {
        let http = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat.postMessage"))
            .and(header("authorization", format!("Bearer {BOT}").as_str()))
            .and(body_json(message(
                "C1/163.0",
                &Outbound {
                    buttons: vec![vec![Button {
                        label: "Una opción".into(),
                        data: "q:prueba:0".into(),
                    }]],
                    ..Outbound::markdown("Hola <@U1>")
                },
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true,"ts":"164.0"})))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/files.getUploadURLExternal"))
            .and(header("content-type", "application/x-www-form-urlencoded"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"ok":true,"file_id":"F1","upload_url":format!("{}/upload",http.uri())}),
            ))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/upload"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("POST"))
            .and(path("/files.completeUploadExternal"))
            .and(body_json(json!({"channel_id":"C1","thread_ts":"163.0",
                "files":[{"id":"F1","title":"nota.txt"}],"initial_comment":""})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true})))
            .expect(1)
            .mount(&http)
            .await;
        Mock::given(method("GET"))
            .and(path("/download"))
            .and(header("authorization", format!("Bearer {BOT}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_string("12345"))
            .expect(2)
            .mount(&http)
            .await;
        let slack = slack(&http);
        let out = Outbound {
            buttons: vec![vec![Button {
                label: "Una opción".into(),
                data: "q:prueba:0".into(),
            }]],
            ..Outbound::markdown("Hola <@U1>")
        };
        let payload = message("C1/163.0", &out);
        assert_eq!(payload["text"], "Hola &lt;@U1&gt;");
        assert_eq!(payload["blocks"][1]["elements"][0]["value"], "q:prueba:0");
        assert_eq!(slack.send("C1/163.0", &out).await.unwrap(), "164.0");
        assert_eq!(
            slack
                .send_file("C1/163.0", "nota.txt", vec![42], "", true)
                .await
                .unwrap(),
            "F1"
        );
        let file = RemoteFile {
            id: format!("{}/download", http.uri()),
            name: "nota.txt".into(),
            size: None,
            kind: FileKind::Document,
        };
        assert_eq!(
            slack.fetch_file(&file, 4).await.unwrap_err().kind,
            GatewayErrorKind::Rejected
        );
        assert_eq!(slack.fetch_file(&file, 5).await.unwrap(), b"12345");
    }
}
