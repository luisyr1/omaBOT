//! La credencial de una forja no sale hacia otra dirección (#625). Las forjas son servidores
//! HTTP ficticios: se mira lo que les llega de verdad.

use omabot_proto::{CAP_DEV, plugin_capability};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{any, header, method, path},
};

use super::*;

const OLD: &str = "credencial-ficticia-anterior";
const NEW: &str = "credencial-ficticia-nueva";

#[tokio::test]
async fn doctor_uses_each_bots_forge_account_only_in_local_report() {
    let server = MockServer::start().await;
    let hub = Hub::for_tests();
    let id = connected(&hub, &server.uri()).await;
    let cap = plugin_capability(&id);
    let first = hub.test_bot("Uno", &[&cap]);
    let second = hub.test_bot("Dos", &[&cap]);
    let shared = hub.test_bot("General", &[&cap]);
    let broken = hub.test_bot("Fallo", &[&cap]);
    let failing = "credencial-ficticia-rechazada";
    for (bot, token) in [(&first, OLD), (&second, NEW), (&broken, failing)] {
        hub.set_bot_forge_token(bot.id, id.clone(), Some(SecretString::new(token)))
            .await
            .unwrap();
    }
    let plugin = stored(&hub, &id);
    let common = "credencial-ficticia-general";
    let reference = plugin.secret_refs.get(plugins::TOKEN).unwrap().clone();
    hub.secrets.set(&reference, "general", common).unwrap();
    // Una referencia conocida y un token reflejados en la respuesta no deben salir.
    let echo = format!("cuenta-dos-{NEW}-{reference}");
    for (token, login) in [
        (OLD, "cuenta-uno"),
        (NEW, echo.as_str()),
        (common, "cuenta-general"),
    ] {
        Mock::given(method("GET"))
            .and(path("/api/v1/user"))
            .and(header("authorization", format!("token {token}").as_str()))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "login": login })),
            )
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/api/v1/user"))
        .and(header("authorization", format!("token {failing}").as_str()))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(serde_json::json!({ "message": failing })),
        )
        .mount(&server)
        .await;

    let (reply, _) = hub
        .handle(Request::Doctor {
            include_forge_accounts: true,
        })
        .await;
    let Reply::Doctor { report } = reply else {
        panic!("falta el informe local")
    };
    for (bot, source, who) in [
        (&first, "propia", "cuenta-uno"),
        (&second, "propia", "cuenta-dos-[redactado]-[redactado]"),
        (&shared, "general", "cuenta-general"),
    ] {
        let check = report
            .checks
            .iter()
            .find(|c| c.id == format!("forge_account.{id}.{}", bot.id))
            .unwrap();
        assert_eq!(check.status, omabot_proto::DoctorStatus::Ok);
        assert!(
            check
                .detail
                .contains(&format!("cuenta {source}: @{who}; whoami responde"))
        );
    }
    assert!(
        report
            .checks
            .iter()
            .any(|c| c.id == format!("forge_account.{id}.{}", broken.id)
                && c.status == omabot_proto::DoctorStatus::Warning
                && c.detail.contains("cuenta propia"))
    );
    let mut calls = seen(&server).await;
    calls.sort();
    let mut expected = [OLD, NEW, common, failing].map(|token| format!("token {token}"));
    expected.sort();
    assert_eq!(calls, expected);
    let json = serde_json::to_string(&report).unwrap();
    for secret in [OLD, NEW, common, failing]
        .into_iter()
        .chain(plugin.secret_refs.values().map(String::as_str))
    {
        assert!(!json.contains(secret));
    }

    // Formato original que usa bugreport, también con un CLI anterior.
    let req: omabot_proto::ClientMessage =
        serde_json::from_str(r#"{"id":1,"req":{"type":"doctor"}}"#).unwrap();
    let shared_report = serde_json::to_string(&hub.handle(req.req).await.0).unwrap();
    let bug_report = serde_json::to_string(&hub.bug_report(Some(0)).await.unwrap()).unwrap();
    for report in [shared_report, bug_report] {
        for account in [
            "cuenta-uno",
            "cuenta-dos",
            "cuenta-general",
            "forge_account.",
        ] {
            assert!(!report.contains(account));
        }
    }
    assert_eq!(
        seen(&server).await.len(),
        5,
        "compartir no prueba tokens propios"
    );
    for (bot, prefix) in [(&first, "cuenta-uno"), (&second, "cuenta-dos")] {
        let (forge, _, personal) = hub.forge_for_pr(bot, Some(&id)).await.unwrap();
        assert!(personal);
        assert!(forge.whoami().await.unwrap().login.starts_with(prefix));
    }
    let calls = seen(&server).await;
    assert_eq!(calls[5..], [format!("token {OLD}"), format!("token {NEW}")]);
}

/// Forja que responde a todo como si fuera `whoami`.
async fn forge(login: &str, delay: Duration) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "login": login }))
                .set_delay(delay),
        )
        .mount(&server)
        .await;
    server
}

/// Cabeceras de autorización que ha recibido `server`.
async fn seen(server: &MockServer) -> Vec<String> {
    let requests = server.received_requests().await.unwrap();
    requests
        .iter()
        .map(|r| {
            r.headers
                .get("authorization")
                .map_or(String::new(), |v| v.to_str().unwrap().to_owned())
        })
        .collect()
}

fn config(url: &str) -> PluginConfig {
    PluginConfig {
        base_url: Some(url.into()),
        default_repo: Some("equipo/proyecto".into()),
        login: None,
    }
}

/// La petición tal como llega de cualquier cliente.
async fn save(hub: &Hub, id: &str, name: &str, url: &str, new: Option<&str>) -> Reply {
    // Igual que la mandaría un cliente por el socket: JSON, sin pasar por la app.
    let mut request = serde_json::json!({
        "type": "save_plugin",
        "id": id,
        "kind": "gitea",
        "display_name": name,
        "enabled": true,
        "config": config(url),
    });
    if let Some(new) = new {
        request[plugins::TOKEN] = new.into();
    }
    hub.handle(serde_json::from_value(request).unwrap()).await.0
}

async fn connected(hub: &Hub, url: &str) -> String {
    hub.test_save_plugin(PluginKind::Gitea, config(url), Some(SecretString::new(OLD)))
        .await
        .id
}

async fn probe(hub: &Hub, id: &str) -> ConnectionTest {
    match hub.handle(Request::TestPlugin { id: id.into() }).await.0 {
        Reply::ConnectionTest { result } => result,
        other => panic!("{other:?}"),
    }
}

fn stored(hub: &Hub, id: &str) -> StoredPlugin {
    hub.db(|s| s.get_plugin(id)).unwrap().unwrap()
}

#[tokio::test]
async fn another_destination_without_a_token_never_gets_the_stored_one() {
    let (a, b) = (
        forge("cuenta-a", Duration::ZERO).await,
        forge("cuenta-b", Duration::ZERO).await,
    );
    let hub = Hub::for_tests();
    let id = connected(&hub, &a.uri()).await;
    let bot = hub.test_bot("Pixel", &[CAP_DEV, &plugin_capability(&id)]);
    assert!(probe(&hub, &id).await.ok);
    let before = stored(&hub, &id);

    let Reply::Error { code, message, .. } = save(&hub, &id, "Forja", &b.uri(), None).await else {
        panic!("se esperaba un rechazo")
    };
    assert_eq!(code, ErrorCode::BadRequest);
    assert!(message.contains("token nuevo"), "{message}");
    assert!(!message.contains(OLD), "{message}");

    // Ni al probar, ni en segundo plano (todo lo demás pasa por estas dos funciones).
    probe(&hub, &id).await;
    let (forge, _) = hub.forge_for(&bot, None).await.unwrap();
    forge.whoami().await.unwrap();
    let (forge, _, _) = hub.forge_for_pr(&bot, None).await.unwrap();
    forge.whoami().await.unwrap();

    assert_eq!(seen(&b).await, Vec::<String>::new());
    // La conexión anterior sigue igual y funcionando.
    assert_eq!(stored(&hub, &id), before);
    let calls = seen(&a).await;
    assert!(calls.len() >= 3, "{}", calls.len());
    assert!(calls.iter().all(|c| c == &format!("token {OLD}")));
}

#[tokio::test]
async fn a_new_token_moves_the_connection_and_forgets_the_old_one() {
    let (a, b) = (
        forge("cuenta-a", Duration::ZERO).await,
        forge("cuenta-b", Duration::ZERO).await,
    );
    let hub = Hub::for_tests();
    let id = connected(&hub, &a.uri()).await;
    // Lo que tendría leído una tarea de segundo plano justo antes del cambio.
    let snapshot = stored(&hub, &id);
    let old = snapshot.secret_refs.get(plugins::TOKEN).cloned();

    let reply = save(&hub, &id, "Forja", &b.uri(), Some(NEW)).await;
    assert!(matches!(reply, Reply::Plugin { .. }), "{reply:?}");
    assert_eq!(probe(&hub, &id).await.identity.as_deref(), Some("cuenta-b"));
    assert_eq!(seen(&b).await, [format!("token {NEW}")]);

    // Con la dirección anterior no puede leer el token nuevo, y el viejo ya no está.
    assert_eq!(hub.read_secret(old).await.unwrap(), None);
    assert!(seen(&a).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn idle_forge_wakes_each_time_ci_is_reenabled() {
    use omabot_proto::{CheckSettingsPatch, CheckWhere};

    let hub = Hub::for_tests_with(|cfg| {
        cfg.pr_sync_interval = None;
        cfg.checks.where_from_env = None;
    });
    let id = connected(&hub, "https://forja.example").await;
    hub.note_ci_provider(&stored(&hub, &id).plugin);
    let wake = || tokio::time::timeout(Duration::ZERO, hub.forge_wake.notified());
    for mode in [CheckWhere::Ci, CheckWhere::Local, CheckWhere::Ci] {
        hub.set_check_settings(CheckSettingsPatch {
            check_where: Some(mode),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(hub.checks_in_ci(), mode == CheckWhere::Ci);
        assert_eq!(wake().await.is_ok(), mode == CheckWhere::Ci);
    }
}

#[tokio::test]
async fn ci_observation_survives_rejection_and_equivalent_gitea_url_then_clears_on_move() {
    let hub = Hub::for_tests();
    let id = connected(&hub, "https://forja.example").await;
    let before = stored(&hub, &id);
    let key = super::check_pressure::ci_observation_key(&id);
    let legacy =
        serde_json::to_string(&(before.plugin.kind.as_str(), &before.plugin.config.base_url))
            .unwrap();
    hub.db(|s| s.put_setting(&key, &legacy)).unwrap();
    assert_eq!(hub.check_settings().ci_available, Some(true));

    let rejected = save(&hub, &id, "Forja", "https://otra.example", None).await;
    assert!(matches!(rejected, Reply::Error { .. }));
    assert_eq!(stored(&hub, &id), before);
    assert_eq!(
        hub.db(|s| s.get_setting(&key)).unwrap().as_deref(),
        Some(legacy.as_str())
    );
    assert_eq!(hub.check_settings().ci_available, Some(true));

    let equivalent = save(&hub, &id, "Forja", "https://forja.example/api/v1", None).await;
    assert!(matches!(equivalent, Reply::Plugin { .. }), "{equivalent:?}");
    assert_eq!(
        hub.db(|s| s.get_setting(&key)).unwrap().as_deref(),
        Some(legacy.as_str())
    );
    assert_eq!(hub.check_settings().ci_available, Some(true));

    let moved = save(&hub, &id, "Forja", "https://nueva.example", Some(NEW)).await;
    assert!(matches!(moved, Reply::Plugin { .. }), "{moved:?}");
    assert_eq!(
        hub.db(|s| s.get_setting(&key)).unwrap().as_deref(),
        Some("")
    );
    assert_eq!(hub.check_settings().ci_available, Some(false));
}

#[tokio::test]
async fn other_changes_keep_the_token() {
    let a = forge("cuenta-a", Duration::ZERO).await;
    let hub = Hub::for_tests();
    let id = connected(&hub, &a.uri()).await;
    assert!(probe(&hub, &id).await.ok);
    let before = stored(&hub, &id);

    // Otro nombre y la misma dirección escrita de otra forma.
    let url = format!("{}/api/v1/", a.uri().replace("http://", "HTTP://"));
    let reply = save(&hub, &id, "Otro nombre", &url, None).await;
    let Reply::Plugin { plugin } = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(plugin.display_name, "Otro nombre");
    assert_eq!(plugin.identity.as_deref(), Some("cuenta-a"));
    assert_eq!(stored(&hub, &id).secret_refs, before.secret_refs);
    assert!(probe(&hub, &id).await.ok);
}

#[tokio::test]
async fn bot_tokens_never_move_to_another_destination() {
    let (a, b) = (
        forge("cuenta-a", Duration::ZERO).await,
        forge("cuenta-b", Duration::ZERO).await,
    );
    let hub = Hub::for_tests();
    let id = connected(&hub, &a.uri()).await;
    let bot = hub.test_bot("Pixel", &[CAP_DEV, &plugin_capability(&id)]);
    let personal = SecretString::new("credencial-ficticia-de-pixel");
    hub.set_bot_forge_token(bot.id, id.clone(), Some(personal))
        .await
        .unwrap();

    // Ni siquiera con un token común nuevo.
    let reply = save(&hub, &id, "Forja", &b.uri(), Some(NEW)).await;
    assert!(
        matches!(&reply, Reply::Error { message, .. } if message.contains("revoca")),
        "{reply:?}"
    );
    let (forge, _, personal) = hub.forge_for_pr(&bot, None).await.unwrap();
    assert!(personal);
    forge.whoami().await.unwrap();
    assert!(seen(&b).await.is_empty());
    assert_eq!(seen(&a).await.len(), 1);
}

#[tokio::test]
async fn a_test_in_flight_does_not_undo_a_new_connection() {
    let (a, b) = (
        forge("cuenta-a", Duration::from_millis(500)).await,
        forge("cuenta-b", Duration::ZERO).await,
    );
    let hub = Hub::for_tests();
    let id = connected(&hub, &a.uri()).await;
    let change = async {
        while seen(&a).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        save(&hub, &id, "Forja", &b.uri(), Some(NEW)).await
    };
    let (_, reply) = tokio::join!(probe(&hub, &id), change);
    assert!(matches!(reply, Reply::Plugin { .. }), "{reply:?}");

    let now = stored(&hub, &id);
    assert_eq!(now.plugin.config.base_url, Some(b.uri()));
    assert_eq!(now.plugin.identity, None, "la cuenta es de la otra forja");
    probe(&hub, &id).await;
    assert_eq!(seen(&a).await, [format!("token {OLD}")]);
    assert_eq!(seen(&b).await, [format!("token {NEW}")]);
}

#[tokio::test]
async fn removing_the_token_does_not_move_the_connection() {
    let (a, b) = (
        forge("cuenta-a", Duration::ZERO).await,
        forge("cuenta-b", Duration::ZERO).await,
    );
    let hub = Hub::for_tests();
    let id = connected(&hub, &a.uri()).await;
    assert!(probe(&hub, &id).await.ok);
    let before = stored(&hub, &id);
    let clear = async |url: String| {
        hub.save_plugin(
            Some(id.clone()),
            PluginKind::Gitea,
            "Forja".into(),
            true,
            config(&url),
            None,
            true,
        )
        .await
    };

    // Con otra dirección se rechaza y no se pierde nada: URL, referencia, valor e identidad.
    let (code, message) = clear(b.uri()).await.unwrap_err();
    assert_eq!(code, ErrorCode::BadRequest, "{message}");
    assert_eq!(stored(&hub, &id), before);
    assert_eq!(before.plugin.identity.as_deref(), Some("cuenta-a"));
    assert!(probe(&hub, &id).await.ok);

    // Con la de ahora se retira; ya sin token, la conexión puede cambiar de sitio.
    clear(a.uri()).await.unwrap();
    assert!(stored(&hub, &id).secret_refs.is_empty());
    clear(b.uri()).await.unwrap();
    assert!(!probe(&hub, &id).await.ok);
    assert!(seen(&b).await.is_empty());
}

#[tokio::test]
async fn answers_never_repeat_credentials() {
    // Una forja que devuelve el token como nombre de cuenta.
    let echo = forge(OLD, Duration::ZERO).await;
    let hub = Hub::for_tests();
    let id = connected(&hub, &echo.uri()).await;
    let result = probe(&hub, &id).await;
    assert!(result.ok);
    assert!(!format!("{result:?}").contains(OLD), "{result:?}");
    assert!(!format!("{:?}", stored(&hub, &id).plugin).contains(OLD));

    // Y otra que lo repite en la respuesta de error, al leer la cuenta y al mirar el repositorio.
    for status in [500, 403] {
        echo.reset().await;
        let body = serde_json::json!({ "message": format!("rechazado: {OLD}") });
        Mock::given(any())
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&echo)
            .await;
        let result = probe(&hub, &id).await;
        assert!(!result.ok);
        let expected = if status == 403 {
            "permisos insuficientes"
        } else {
            "la forja no pudo completar la solicitud"
        };
        assert!(result.detail.contains(expected), "{result:?}");
        assert!(!result.detail.contains("rechazado"), "{result:?}");
        assert!(!result.detail.contains(OLD), "{result:?}");
        assert!(!format!("{result:?}").contains(OLD), "{result:?}");
    }

    // URL con credenciales, bien y mal formada.
    for url in [
        "https://usuaria:ficticia@forja.example",
        "https://usuaria:ficticia@forja.example:puerto",
    ] {
        let reply = save(&hub, &id, "Forja", url, None).await;
        assert!(matches!(reply, Reply::Error { .. }), "{reply:?}");
        assert!(!format!("{reply:?}").contains("ficticia"), "{reply:?}");
    }
}
