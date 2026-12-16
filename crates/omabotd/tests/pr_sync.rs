//! Sincronización de las tareas con su PR (#300): con el sondeo activado, un PR fusionado pasa
//! la tarea a `merged` y borra su worktree sin intervención, uno cerrado sin fusionar la pasa
//! a `cancelled` y una petición de cambios, a `changes_requested`. Con el sondeo apagado,
//! `task_check` hace la misma comprobación. Los avisos llegan como mensajes de sistema (#306) y
//! `OMABOT_NOTICE_TURNS` decide si despiertan al bot.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use omabot_forge::{Account, Check, CheckState, CiStatus, Review, ReviewAction};
use omabot_proto::{
    Author, Bot, CAP_DEV, Event, Message, Reply, Request, SecretString, TaskId, TaskState,
};
use omabotd::NoticeTurns;
use serde_json::json;
use support::{
    Client, FakeForges, TempDir, TestDaemon, init_repo, make_coordinator, save_plugin, uuid_after,
};

/// Daemon con la forja falsa, el Coordinador y Pixel (programador), los dos con la forja.
async fn setup(
    dir: &Path,
    forges: &FakeForges,
    sync: Option<Duration>,
    notice_turns: NoticeTurns,
) -> (TestDaemon, Client, Bot, Bot) {
    let daemon = TestDaemon::start(dir, forges, |cfg| {
        cfg.pr_sync_interval = sync;
        cfg.notice_turns = notice_turns;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    assert!(matches!(
        c.request(Request::Subscribe { after_seq: None }).await,
        Reply::Subscribed { .. }
    ));
    let forge = save_plugin(&mut c, "Forja", None).await;
    let coordi = make_coordinator(&mut c, &[&forge]).await;
    let pixel = c.create_bot("Pixel", &[CAP_DEV, &forge]).await;
    (daemon, c, coordi, pixel)
}

/// El Coordinador crea una tarea para Pixel y la lleva a `pr_open` con el PR `pr`. Con
/// `repo`, antes le da un worktree. Devuelve la tarea y su worktree.
async fn task_with_pr(
    c: &mut Client,
    title: &str,
    repo: Option<&Path>,
    pr: u64,
) -> (TaskId, Option<PathBuf>) {
    let args = json!({"title": title, "repo": "equipo/proyecto", "issue_number": 2,
                      "assigned_bot": "Pixel"});
    let text = c.say(&format!("/tool task_create {args}")).await;
    let id = uuid_after(&text, "Tarea ");
    let mut worktree = None;
    if let Some(repo) = repo {
        let args = json!({"task_id": id, "repo_path": repo});
        let text = c.say(&format!("/tool task_start {args}")).await;
        assert!(text.contains("Creado el worktree"), "{text}");
        let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
            panic!("get_task")
        };
        worktree = task.worktree_path.map(PathBuf::from);
    } else {
        let args = json!({"task_id": id, "state": "in_progress"});
        c.say(&format!("/tool task_update {args}")).await;
    }
    let args = json!({"task_id": id, "state": "pr_open", "pr_number": pr});
    let text = c.say(&format!("/tool task_update {args}")).await;
    assert!(text.contains("PR abierto"), "{text}");
    (id, worktree)
}

async fn wait_state(c: &mut Client, id: TaskId, state: TaskState) {
    c.wait_event(
        |e| matches!(e, Event::TaskUpdated { task } if task.id == id && task.state == state),
    )
    .await;
}

/// Espera un mensaje en el canal de `bot` que contenga `text`.
async fn wait_notice(c: &mut Client, bot: &Bot, text: &str) -> Message {
    let channel = bot.channel_id.expect("canal del bot");
    let Event::MessageCreated { message } = c
        .wait_event(|e| {
            matches!(e, Event::MessageCreated { message }
                if message.channel_id == channel && message.text.contains(text))
        })
        .await
    else {
        unreachable!()
    };
    message
}

/// Historial del canal directo de `bot`.
async fn messages_of(c: &mut Client, bot: &Bot) -> Vec<Message> {
    let channel = bot.channel_id.expect("canal del bot").to_string();
    let Reply::Messages { messages, .. } = c
        .request(Request::ListMessages {
            channel,
            limit: None,
        })
        .await
    else {
        panic!("list_messages")
    };
    messages
}

/// Un aviso del daemon: autor sistema y sin el prefijo de antes, que lo hacía pasar por la
/// persona.
fn assert_system(notice: &Message) {
    assert_eq!(notice.author, Author::System, "{notice:?}");
    assert!(!notice.text.starts_with('['), "{}", notice.text);
}

async fn wait_gone(path: &Path) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("el worktree debía borrarse");
}

async fn state_of(c: &mut Client, id: TaskId) -> TaskState {
    let Reply::Task { task } = c.request(Request::GetTask { id }).await else {
        panic!("get_task")
    };
    task.state
}

#[tokio::test]
async fn polling_follows_merged_closed_and_reviewed_prs() {
    let dir = TempDir::new("prsync");
    let repo = init_repo(&dir.0);
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, pixel) = setup(
        &dir.0,
        &forges,
        Some(Duration::from_millis(100)),
        NoticeTurns::Coordinator,
    )
    .await;

    let (id, worktree) = task_with_pr(&mut c, "Saludo", Some(&repo), 101).await;
    let worktree = worktree.expect("worktree");
    forges.0.lock().unwrap().open_pr(101, "bot/saludo");

    // Una persona pide cambios en la forja: changes_requested y aviso al Coordinador.
    forges.0.lock().unwrap().reviews.insert(
        101,
        vec![Review {
            id: 1,
            action: ReviewAction::RequestChanges,
            author: Some(Account {
                login: "persona".into(),
            }),
            body: Some("Falta un test".into()),
            url: String::new(),
            commit_id: None,
        }],
    );
    wait_state(&mut c, id, TaskState::ChangesRequested).await;
    let notice = wait_notice(&mut c, &coordi, "tiene cambios pedidos").await;
    assert_system(&notice);
    assert!(
        notice.text.contains("PR #101") && notice.text.contains("Pixel"),
        "{}",
        notice.text
    );

    // La fusiona: merged (pasando por in_review), worktree borrado y avisos a los dos.
    forges.0.lock().unwrap().close_pr(101, true);
    wait_state(&mut c, id, TaskState::Merged).await;
    wait_gone(&worktree).await;
    let notice = wait_notice(&mut c, &pixel, "se ha fusionado").await;
    assert_system(&notice);
    assert!(notice.text.contains("PR #101"), "{}", notice.text);
    let to_coordi = wait_notice(&mut c, &coordi, "se ha fusionado").await;
    assert_system(&to_coordi);
    // Con `coordinator` (por defecto), solo el principal responde al aviso.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let history = messages_of(&mut c, &coordi).await;
            let after = history.iter().skip_while(|m| m.id != to_coordi.id).skip(1);
            if after
                .clone()
                .any(|m| m.author == Author::Bot { bot_id: coordi.id })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("el principal debía responder al aviso");
    let history = messages_of(&mut c, &pixel).await;
    assert_eq!(history.last().map(|m| m.id), Some(notice.id));

    // Otra tarea cuyo PR se cierra sin fusionar: cancelled.
    let (other, _) = task_with_pr(&mut c, "Descartada", None, 102).await;
    forges.0.lock().unwrap().open_pr(102, "bot/descartada");
    forges.0.lock().unwrap().close_pr(102, false);
    wait_state(&mut c, other, TaskState::Cancelled).await;
    wait_notice(&mut c, &coordi, "se ha cerrado sin fusionar").await;

    assert_eq!(state_of(&mut c, id).await, TaskState::Merged);
    assert_eq!(
        forges.0.lock().unwrap().merges,
        0,
        "nadie fusiona desde omaBOT"
    );
    daemon.stop().await;
}

#[tokio::test]
async fn task_check_syncs_when_polling_is_off() {
    let dir = TempDir::new("prcheck");
    let repo = init_repo(&dir.0);
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, _pixel) =
        setup(&dir.0, &forges, None, NoticeTurns::Coordinator).await;

    let (id, worktree) = task_with_pr(&mut c, "Saludo", Some(&repo), 101).await;
    let worktree = worktree.expect("worktree");
    forges.0.lock().unwrap().open_pr(101, "bot/saludo");
    forges.0.lock().unwrap().close_pr(101, true);

    // Sondeo apagado: nada cambia solo.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(state_of(&mut c, id).await, TaskState::PrOpen);

    // task_check del bot lo ve: tarea cerrada, worktree fuera y sin pasar los controles.
    let text = c.delegate("Pixel", "/tool task_check {}".into()).await;
    assert!(
        text.contains("ya está fusionado") && text.contains("merged"),
        "{text}"
    );
    assert_eq!(state_of(&mut c, id).await, TaskState::Merged);
    wait_gone(&worktree).await;
    wait_notice(&mut c, &coordi, "se ha fusionado").await;
    daemon.stop().await;
}

#[tokio::test]
async fn notices_without_turns_spend_nothing() {
    let dir = TempDir::new("prnone");
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, pixel) = setup(
        &dir.0,
        &forges,
        Some(Duration::from_millis(100)),
        NoticeTurns::None,
    )
    .await;

    let (id, _) = task_with_pr(&mut c, "Callada", None, 201).await;
    forges.0.lock().unwrap().open_pr(201, "bot/callada");
    forges.0.lock().unwrap().close_pr(201, true);
    wait_state(&mut c, id, TaskState::Merged).await;
    let to_pixel = wait_notice(&mut c, &pixel, "se ha fusionado").await;
    let to_coordi = wait_notice(&mut c, &coordi, "se ha fusionado").await;
    assert_system(&to_pixel);
    assert_system(&to_coordi);

    // Con `none` nadie responde: el motor falso contestaría en milisegundos.
    tokio::time::sleep(Duration::from_millis(400)).await;
    for (bot, notice) in [(&pixel, &to_pixel), (&coordi, &to_coordi)] {
        let history = messages_of(&mut c, bot).await;
        assert_eq!(
            history.last().map(|m| m.id),
            Some(notice.id),
            "{} no debía responder al aviso",
            bot.name
        );
    }
    let Reply::BotStates { states } = c.request(Request::BotStates).await else {
        panic!("bot_states")
    };
    assert!(
        states
            .iter()
            .all(|s| s.state == omabot_proto::BotState::Idle
                || (s.bot_id == pixel.id && s.state == omabot_proto::BotState::Celebrating)),
        "{states:?}"
    );
    daemon.stop().await;
}

const WEBHOOK_SECRET: &str = concat!("secreto-ficticio-", "solo-para-pruebas");
const WEBHOOK_SHA: &str = "0123456789abcdef0123456789abcdef01234567";

async fn webhook_url(c: &mut Client, bot: &Bot) -> String {
    let Reply::ForgeWebhookStatus { status } = c.request(Request::ForgeWebhookStatus).await else {
        panic!("estado del receptor")
    };
    assert!(!status.enabled && status.url.is_none());
    let plugin = bot
        .capabilities
        .iter()
        .find_map(|s| s.strip_prefix("plugin:"))
        .unwrap();
    let Reply::ForgeWebhookStatus { status } = c
        .request(Request::ForgeWebhookEnable {
            plugin: plugin.into(),
            repos: vec!["equipo/proyecto".into()],
            bind: Some("127.0.0.1:0".parse().unwrap()),
            secret: SecretString::new(WEBHOOK_SECRET),
        })
        .await
    else {
        panic!("no se pudo activar el receptor")
    };
    assert!(status.enabled);
    assert!(
        !serde_json::to_string(&status)
            .unwrap()
            .contains(WEBHOOK_SECRET)
    );
    let url = status.url.unwrap();
    assert!(url.starts_with("http://127.0.0.1:") && url.ends_with("/webhooks/gitea"));
    url
}

fn webhook_signature(body: &[u8]) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(WEBHOOK_SECRET.as_bytes()).unwrap();
    mac.update(body);
    format!("{:x}", mac.finalize().into_bytes())
}

async fn signed_post(url: &str, event: &str, body: impl Into<Vec<u8>>) -> reqwest::Response {
    let body = body.into();
    reqwest::Client::new()
        .post(url)
        .header("X-Gitea-Event", event)
        .header("X-Gitea-Signature", webhook_signature(&body))
        .body(body)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn signed_webhook_reconciles_only_the_allowed_pr_without_polling() {
    use reqwest::StatusCode as S;
    let dir = TempDir::new("webhook-pr");
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, _) = setup(&dir.0, &forges, None, NoticeTurns::None).await;
    let url = webhook_url(&mut c, &coordi).await;
    let (id, _) = task_with_pr(&mut c, "Webhooks", None, 101).await;
    let (other, _) = task_with_pr(&mut c, "Otro PR", None, 102).await;
    {
        let mut forge = forges.0.lock().unwrap();
        for n in [101, 102] {
            forge.open_pr(n, "bot/ejemplo");
            forge.close_pr(n, true);
        }
    }

    // El estado declarado es falso: decide el GET a la forja, no la carga firmada.
    let payload = json!({"repository": {"full_name":"equipo/proyecto"},
        "number": 101, "pull_request": {"number": 101, "merged": false}})
    .to_string();
    let client = reqwest::Client::new();
    let missing = client
        .post(&url)
        .body(payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), S::UNAUTHORIZED);
    assert!(missing.bytes().await.unwrap().is_empty());
    let invalid = client
        .post(&url)
        .header("X-Gitea-Event", "pull_request")
        .header("X-Gitea-Signature", webhook_signature(b"cuerpo diferente"))
        .body(payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), S::UNAUTHORIZED);
    assert!(invalid.bytes().await.unwrap().is_empty());
    assert_eq!(
        signed_post(&url, "push", payload.clone()).await.status(),
        S::NO_CONTENT
    );
    let unrelated = payload.replace("equipo/proyecto", "equipo/otro");
    assert_eq!(
        signed_post(&url, "pull_request", unrelated).await.status(),
        S::NO_CONTENT
    );
    assert_eq!(
        signed_post(&url, "pull_request", vec![b'x'; 1024 * 1024 + 1])
            .await
            .status(),
        S::PAYLOAD_TOO_LARGE
    );
    // Sin Content-Length: el límite también cuenta los bytes recibidos por fragmentos.
    assert_chunked_body_limit(&url).await;
    assert_eq!(state_of(&mut c, id).await, TaskState::PrOpen);
    assert_eq!(
        signed_post(&url, "pull_request", payload.clone())
            .await
            .status(),
        S::ACCEPTED
    );
    wait_state(&mut c, id, TaskState::Merged).await;
    assert_eq!(state_of(&mut c, other).await, TaskState::PrOpen);
    assert_eq!(
        signed_post(&url, "pull_request", payload).await.status(),
        S::NO_CONTENT
    );

    let Reply::ForgeWebhookStatus { status } = c.request(Request::ForgeWebhookDisable).await else {
        panic!("no se pudo desactivar el receptor")
    };
    assert!(!status.enabled && status.url.is_none());
    // El puerto efímero puede reutilizarlo otro test en paralelo: lo que importa es que
    // nuestro receptor ya no acepte el webhook firmado, no que nadie escuche ahí.
    let body = b"{}".to_vec();
    let after = reqwest::Client::new()
        .post(&url)
        .header("X-Gitea-Event", "pull_request")
        .header("X-Gitea-Signature", webhook_signature(&body))
        .body(body)
        .send()
        .await;
    assert!(after.map_or(true, |r| {
        ![S::ACCEPTED, S::NO_CONTENT].contains(&r.status())
    }));
    daemon.stop().await;
}

#[tokio::test]
async fn webhook_routes_ci_by_observed_head_and_handles_gitea_review_subtypes() {
    use reqwest::StatusCode as S;
    let dir = TempDir::new("webhook-ci");
    let forges = FakeForges::default();
    let (daemon, mut c, coordi, dev) = setup(&dir.0, &forges, None, NoticeTurns::None).await;
    let url = webhook_url(&mut c, &coordi).await;
    let (id, _) = task_with_pr(&mut c, "CI", None, 101).await;
    {
        let mut forge = forges.0.lock().unwrap();
        forge.open_pr(101, "bot/ejemplo");
        forge.set_head(101, WEBHOOK_SHA, CiStatus::Pending);
    }
    let payload = json!({"repository": {"full_name":"equipo/proyecto"}, "number": 101}).to_string();
    assert_eq!(
        signed_post(&url, "pull_request_sync", payload.clone())
            .await
            .status(),
        S::ACCEPTED
    );
    c.wait_event(|e| {
        matches!(e, Event::TaskUpdated { task }
        if task.id == id && task.head_sha.as_deref() == Some(WEBHOOK_SHA))
    })
    .await;
    {
        let mut forge = forges.0.lock().unwrap();
        forge.set_head(101, WEBHOOK_SHA, CiStatus::Failure);
        forge.checks.insert(
            WEBHOOK_SHA.into(),
            vec![Check {
                name: "CI / pruebas".into(),
                state: CheckState::Failure,
                url: None,
                job_id: None,
            }],
        );
    }
    let ci = json!({"repository": {"full_name":"equipo/proyecto"},
        "sha": WEBHOOK_SHA, "state": "success"})
    .to_string();
    assert_eq!(signed_post(&url, "status", ci).await.status(), S::ACCEPTED);
    wait_notice(&mut c, &dev, "La CI del PR").await;

    forges.0.lock().unwrap().reviews.insert(
        101,
        vec![Review {
            id: 8,
            author: Some(Account {
                login: "revisor".into(),
            }),
            action: ReviewAction::RequestChanges,
            body: None,
            url: String::new(),
            commit_id: Some(WEBHOOK_SHA.into()),
        }],
    );
    let review = json!({"repository": {"full_name":"equipo/proyecto"}, "number": 101,
        "action": "reviewed"})
    .to_string();
    let response = reqwest::Client::new()
        .post(&url)
        .header("X-Gitea-Event", "pull_request_review")
        .header("X-Gitea-Event-Type", "pull_request_review_rejected")
        .header("X-Gitea-Signature", webhook_signature(review.as_bytes()))
        .body(review)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), S::ACCEPTED);
    wait_state(&mut c, id, TaskState::ChangesRequested).await;
    daemon.stop().await;
}

async fn assert_chunked_body_limit(url: &str) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let addr = reqwest::Url::parse(url).unwrap();
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", addr.port().unwrap()))
        .await
        .unwrap();
    let body = vec![b'x'; 1024 * 1024];
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\
         X-Gitea-Signature: {}\r\nX-Gitea-Event: pull_request\r\n\r\n100000\r\n",
        addr.path(),
        webhook_signature(&body),
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    socket.write_all(&body).await.unwrap();
    socket.write_all(b"\r\n1\r\nx\r\n0\r\n\r\n").await.unwrap();
    let mut reply = String::new();
    let mut socket = BufReader::new(socket);
    tokio::time::timeout(Duration::from_secs(5), socket.read_line(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert!(reply.starts_with("HTTP/1.1 413 "), "{reply}");
}

#[tokio::test]
async fn github_webhook_route_requires_the_sha256_prefix_and_uses_its_plugin() {
    use omabot_proto::{PluginConfig, PluginKind};
    use reqwest::StatusCode as S;

    let dir = TempDir::new("webhook-github");
    let forges = FakeForges::default();
    let daemon = TestDaemon::start(&dir.0, &forges, |cfg| {
        cfg.pr_sync_interval = None;
        cfg.notice_turns = NoticeTurns::None;
    });
    let mut c = Client::connect(&daemon.cfg).await;
    c.request(Request::Subscribe { after_seq: None }).await;
    let Reply::Plugin { plugin } = c
        .request(Request::SavePlugin {
            id: None,
            kind: PluginKind::Github,
            display_name: "Forja".into(),
            enabled: true,
            config: PluginConfig::default(),
            token: Some(SecretString::new("token-falso")),
            clear_token: false,
        })
        .await
    else {
        panic!("no se pudo guardar el complemento")
    };
    let cap = omabot_proto::plugin_capability(&plugin.id);
    let coordi = make_coordinator(&mut c, &[&cap]).await;
    c.create_bot("Pixel", &[CAP_DEV, &cap]).await;
    let Reply::ForgeWebhookStatus { status } = c
        .request(Request::ForgeWebhookEnable {
            plugin: plugin.id,
            repos: vec!["equipo/proyecto".into()],
            bind: Some("127.0.0.1:0".parse().unwrap()),
            secret: SecretString::new(WEBHOOK_SECRET),
        })
        .await
    else {
        panic!("no se pudo activar el receptor de GitHub")
    };
    let url = status.url.unwrap();
    assert!(url.ends_with("/webhooks/github"));
    let (id, _) = task_with_pr(&mut c, "GitHub", None, 101).await;
    {
        let mut forge = forges.0.lock().unwrap();
        forge.open_pr(101, "bot/ejemplo");
        forge.close_pr(101, false);
    }
    let body = json!({"repository": {"full_name":"equipo/proyecto"},
        "pull_request": {"number": 101}, "action": "closed"})
    .to_string();
    let digest = webhook_signature(body.as_bytes());
    let client = reqwest::Client::new();
    let post = |sig: String| {
        client
            .post(&url)
            .header("X-GitHub-Event", "pull_request")
            .header("X-Hub-Signature-256", sig)
            .body(body.clone())
            .send()
    };
    assert_eq!(
        post(digest.clone()).await.unwrap().status(),
        S::UNAUTHORIZED
    );
    assert_eq!(
        post(format!("sha256={digest}")).await.unwrap().status(),
        S::ACCEPTED
    );
    wait_state(&mut c, id, TaskState::Cancelled).await;
    wait_notice(&mut c, &coordi, "se ha cerrado sin fusionar").await;
    daemon.stop().await;
}
