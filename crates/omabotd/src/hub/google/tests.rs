//! El recorrido entero contra un Google de mentira en este mismo equipo, con datos inventados.
//! Hace de pantalla de permiso, canje, retirada y API, y comprueba lo que comprobaría el de verdad.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use jiff::{Timestamp, tz::TimeZone};
use omabot_proto::google::GoogleAgenda;
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wiremock::{Mock, MockServer, Request as Got, Respond, ResponseTemplate, matchers::any};

use super::*;
use crate::secrets::{MemoryStore, SecretError, SecretStore};

const CLIENT: &str = "482100-testigo.apps.googleusercontent.com";
const SECRET: &str = "GOCSPX-testigo-secreto";
const ACCOUNT: &str = "vega@ejemplo.test";
const TITLE: &str = "Testigo del dentista";
const PLACE: &str = "Calle Testigo 7";
/// Lo que no puede verse fuera del llavero.
const HIDDEN: [&str; 4] = [
    SECRET,
    "acceso-testigo",
    "renovar-testigo",
    "codigo-testigo",
];
const NOW: &str = "2026-12-22T10:00:00Z";

type Form = HashMap<String, String>;

#[derive(Default)]
struct World {
    /// Código dado → (desafío, dirección de vuelta, ámbitos).
    codes: HashMap<String, (String, String, String)>,
    refresh: HashSet<String>,
    access: HashSet<String>,
    made: usize,
    /// Respuestas forzadas por ruta, en orden.
    script: HashMap<&'static str, Vec<ResponseTemplate>>,
    calls: Vec<String>,
    rotate: bool,
    /// Con quién entra la persona en Google, si no es con la de siempre.
    account: Option<&'static str>,
    delay: Duration,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<World>>);

impl Fake {
    fn world(&self) -> std::sync::MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }

    fn count(&self, path: &str) -> usize {
        self.world().calls.iter().filter(|c| *c == path).count()
    }

    fn script(&self, path: &'static str, replies: impl IntoIterator<Item = ResponseTemplate>) {
        self.world()
            .script
            .insert(path, replies.into_iter().collect());
    }

    /// La pantalla de permiso: la persona pulsa «Permitir». Devuelve a dónde manda el navegador.
    fn allow(&self, auth_url: &str) -> Url {
        let scope = ask(auth_url, "scope");
        self.allow_only(auth_url, &scope)
    }

    fn allow_only(&self, auth_url: &str, scope: &str) -> Url {
        assert_eq!(ask(auth_url, "client_id"), CLIENT);
        assert_eq!(ask(auth_url, "response_type"), "code");
        assert_eq!(ask(auth_url, "code_challenge_method"), "S256");
        let mut world = self.world();
        world.made += 1;
        let code = format!("codigo-testigo-{}", world.made);
        let back = ask(auth_url, "redirect_uri");
        world.codes.insert(
            code.clone(),
            (ask(auth_url, "code_challenge"), back.clone(), scope.into()),
        );
        back_to(
            &back,
            &[("state", &ask(auth_url, "state")), ("code", &code)],
        )
    }

    fn token(&self, form: &Form) -> Result<Value, (u16, &'static str)> {
        let mut world = self.world();
        if form["client_id"] != CLIENT || form["client_secret"] != SECRET {
            return Err((401, "invalid_client"));
        }
        let mut reply = json!({"expires_in": 3600, "token_type": "Bearer"});
        world.made += 1;
        let made = world.made;
        let access = format!("acceso-testigo-{made}");
        let refresh = format!("renovar-testigo-{made}");
        if form["grant_type"] == "authorization_code" {
            let (challenge, back, scope) = world
                .codes
                .remove(&form["code"])
                .ok_or((400, "invalid_grant"))?;
            let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]));
            if proof != challenge || back != form["redirect_uri"] {
                return Err((400, "invalid_grant"));
            }
            let claims = json!({"iss": "https://accounts.google.com", "aud": CLIENT, "email": world.account.unwrap_or(ACCOUNT)});
            reply["id_token"] =
                format!("e30.{}.firma", URL_SAFE_NO_PAD.encode(claims.to_string())).into();
            reply["scope"] = scope.into();
            reply["refresh_token"] = refresh.clone().into();
            world.refresh.insert(refresh);
        } else {
            if !world.refresh.contains(&form["refresh_token"]) {
                return Err((400, "invalid_grant"));
            }
            if world.rotate {
                world.refresh.remove(&form["refresh_token"]);
                reply["refresh_token"] = refresh.clone().into();
                world.refresh.insert(refresh);
            }
        }
        reply["access_token"] = access.clone().into();
        world.access.insert(access);
        Ok(reply)
    }
}

impl Respond for Fake {
    fn respond(&self, got: &Got) -> ResponseTemplate {
        let path = got.url.path().to_owned();
        {
            let mut world = self.world();
            world.calls.push(path.clone());
            if let Some(replies) = world.script.get_mut(path.as_str())
                && !replies.is_empty()
            {
                return replies.remove(0);
            }
        }
        // Nada secreto en una dirección.
        assert!(HIDDEN.iter().all(|h| !got.url.as_str().contains(h)));
        let form: Form = Url::parse(&format!("http://x/?{}", String::from_utf8_lossy(&got.body)))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        let delay = self.world().delay;
        let reply = match path.as_str() {
            "/token" => match self.token(&form) {
                Ok(reply) => ResponseTemplate::new(200).set_body_json(reply),
                Err((status, error)) => refusal(status, error),
            },
            "/revoke" => {
                let mut world = self.world();
                if world.refresh.remove(&form["token"]) || world.access.contains(&form["token"]) {
                    world.access.clear();
                    ResponseTemplate::new(200)
                } else {
                    refusal(400, "invalid_token")
                }
            }
            api => {
                let bearer = got
                    .headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok());
                let token = bearer.and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
                if !self.world().access.contains(token) {
                    return ResponseTemplate::new(401);
                }
                calendar(api, &got.url)
            }
        };
        reply.set_delay(delay)
    }
}

/// La API: dos calendarios a la vista y uno que no, con una repetición y una cita cancelada.
fn calendar(path: &str, url: &Url) -> ResponseTemplate {
    let q: Form = url.query_pairs().into_owned().collect();
    let reply = match path {
        "/cal/users/me/calendarList" => json!({"items": [
            {"id": "trabajo#1/2@group", "summary": "Trabajo", "selected": true},
            {"id": "oculto", "summary": "Oculto"},
            {"id": ACCOUNT, "summary": ACCOUNT, "summaryOverride": "Personal", "primary": true},
        ]}),
        "/cal/calendars/vega@ejemplo.test/events" => {
            assert_eq!(q["singleEvents"], "true");
            assert_eq!(q["timeMin"], "2026-12-20T23:00:00Z");
            assert_eq!(q["timeMax"], "2026-12-23T23:00:00Z");
            if !q.contains_key("pageToken") {
                json!({"nextPageToken": "dos", "items": [
                    {"iCalUID": "a", "summary": TITLE, "location": PLACE,
                     "start": {"dateTime": "2026-12-22T17:30:00+01:00"}, "end": {"dateTime": "2026-12-22T18:00:00+01:00"}},
                    {"iCalUID": "b", "status": "cancelled", "summary": "Cancelada",
                     "start": {"dateTime": "2026-12-22T12:00:00+01:00"}, "end": {"dateTime": "2026-12-22T13:00:00+01:00"}},
                ]})
            } else {
                json!({"items": [
                    {"iCalUID": "c", "summary": "Fiesta", "start": {"date": "2026-12-22"}, "end": {"date": "2026-12-23"}},
                ]})
            }
        }
        "/cal/calendars/trabajo%231%2F2@group/events" => json!({"items": [
            {"iCalUID": "serie", "summary": "Reunión diaria",
             "start": {"dateTime": "2026-12-21T04:00:00-05:00"}, "end": {"dateTime": "2026-12-21T04:15:00-05:00"}},
            {"iCalUID": "serie", "summary": "Reunión diaria",
             "start": {"dateTime": "2026-12-22T04:00:00-05:00"}, "end": {"dateTime": "2026-12-22T04:15:00-05:00"}},
        ]}),
        other => panic!("ruta inesperada: {other}"),
    };
    ResponseTemplate::new(200).set_body_json(reply)
}

fn refusal(status: u16, error: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .set_body_json(json!({"error": error, "error_description": "texto-de-google"}))
}

fn api_refusal(status: u16, reason: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(
        json!({"error": {"code": status, "message": "texto-de-google", "errors": [{"reason": reason}]}}),
    )
}

fn ask(url: &str, name: &str) -> String {
    let url = Url::parse(url).unwrap();
    let mut all = url.query_pairs().filter(|(key, _)| key == name);
    let value = all.next().unwrap_or_else(|| panic!("falta {name}")).1;
    assert!(all.next().is_none());
    value.into_owned()
}

fn back_to(address: &str, query: &[(&str, &str)]) -> Url {
    Url::parse_with_params(address, query).unwrap()
}

#[derive(Default)]
struct Keys {
    inner: MemoryStore,
    names: Mutex<HashSet<String>>,
    broken: AtomicBool,
    /// La persona cierra la ventana del llavero sin abrirlo.
    refuses: AtomicBool,
    asked: std::sync::atomic::AtomicUsize,
}

impl Keys {
    fn check(&self) -> secrets::Result<()> {
        if self.broken.load(SeqCst) {
            Err(SecretError(KeyringStatus::Locked))
        } else {
            Ok(())
        }
    }
    fn all(&self) -> Vec<String> {
        let names = self.names.lock().unwrap().clone();
        names
            .iter()
            .filter_map(|n| self.inner.get(n).unwrap())
            .collect()
    }
}

impl SecretStore for Keys {
    fn get(&self, reference: &str) -> secrets::Result<Option<String>> {
        self.check()?;
        self.inner.get(reference)
    }
    fn set(&self, reference: &str, label: &str, value: &str) -> secrets::Result<()> {
        self.check()?;
        assert!(!label.contains(ACCOUNT));
        self.names.lock().unwrap().insert(reference.into());
        self.inner.set(reference, label, value)
    }
    fn unlock(&self) -> secrets::Result<()> {
        if self.broken.load(SeqCst) {
            self.asked.fetch_add(1, SeqCst);
            if self.refuses.load(SeqCst) {
                return Err(SecretError(KeyringStatus::Cancelled));
            }
            self.broken.store(false, SeqCst);
        }
        Ok(())
    }
    fn delete(&self, reference: &str) -> secrets::Result<()> {
        self.check()?;
        self.inner.delete(reference)
    }
}

struct Bench {
    hub: Arc<Hub>,
    fake: Fake,
    keys: Arc<Keys>,
    server: MockServer,
    dir: tempfile::TempDir,
}

fn hub_at(dir: &std::path::Path, keys: &Arc<Keys>, server: &str) -> Arc<Hub> {
    let store = omabot_store::Store::open(dir).unwrap();
    let hub = Hub::for_tests_in_with_secrets(dir.into(), store, |_| {}, Some(keys.clone()));
    let at = |path: &str| format!("{server}{path}");
    let fake = Endpoints {
        consent: at("/consent"),
        token: at("/token"),
        revoke: at("/revoke"),
        calendar: at("/cal"),
    };
    assert!(hub.google.fake.set(fake).is_ok());
    hub
}

fn key() -> GoogleKey {
    GoogleKey {
        client_id: format!(" {CLIENT}\n"),
        client_secret: SecretString::new(format!("{SECRET} ")),
    }
}

/// El navegador de la persona.
async fn visit(url: Url) -> Option<(u16, String)> {
    let browser = reqwest::Client::builder().no_proxy().build().unwrap();
    let reply = browser.get(url).send().await.ok()?;
    let status = reply.status().as_u16();
    assert_eq!(reply.headers()["cache-control"], "no-store");
    assert_eq!(reply.headers()["referrer-policy"], "no-referrer");
    let csp = reply.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("default-src 'none'"));
    let page = reply.text().await.unwrap();
    assert!(HIDDEN.iter().all(|h| !page.contains(h)), "{page}");
    Some((status, page))
}

impl Bench {
    async fn new() -> Self {
        let server = MockServer::start().await;
        let fake = Fake(Arc::default());
        Mock::given(any())
            .respond_with(fake.clone())
            .mount(&server)
            .await;
        let dir = Hub::test_tempdir("omabot-google-");
        let keys = Arc::new(Keys::default());
        let hub = hub_at(dir.path(), &keys, &server.uri());
        Self {
            hub,
            fake,
            keys,
            server,
            dir,
        }
    }

    /// Otro daemon con los mismos datos y el mismo llavero.
    async fn restart(self) -> Self {
        let Bench {
            hub,
            fake,
            keys,
            server,
            dir,
        } = self;
        hub.close_database().await;
        drop(hub);
        let hub = hub_at(dir.path(), &keys, &server.uri());
        Bench {
            hub,
            fake,
            keys,
            server,
            dir,
        }
    }

    async fn start(&self) -> String {
        self.start_with(Some(key())).await
    }

    async fn start_with(&self, key: Option<GoogleKey>) -> String {
        match self.hub.google(Request::Connect { key }).await {
            Reply::Waiting {
                auth_url,
                seconds_left,
            } => {
                assert!((290..=300).contains(&seconds_left));
                auth_url
            }
            other => panic!("{}", shown(&other)),
        }
    }

    async fn connected() -> Self {
        let bench = Self::new().await;
        let url = bench.start().await;
        let (status, page) = visit(bench.fake.allow(&url)).await.unwrap();
        assert_eq!(status, 200);
        assert!(page.contains("Listo"), "{page}");
        assert_eq!(bench.state().await, "unconfirmed");
        bench.confirm(ACCOUNT).await;
        assert_eq!(bench.state().await, "connected");
        bench
    }

    /// La persona pulsa «Sí, es la mía» sobre `account`.
    async fn confirm(&self, account: &str) -> String {
        let account = account.into();
        shown(&self.hub.google(Request::Confirm { account }).await)
    }

    async fn state(&self) -> String {
        shown(&self.hub.google(Request::Status).await)
    }

    async fn wait(&self) -> String {
        shown(&self.hub.google(Request::Wait).await)
    }

    async fn agenda(&self) -> Result<GoogleAgenda, Problem> {
        let zone = TimeZone::get("Europe/Madrid").unwrap();
        self.hub
            .google_agenda_at(NOW.parse::<Timestamp>().unwrap(), &zone)
            .await
            .map_err(|failure| failure.problem)
    }

    fn nothing_saved(&self) {
        assert!(self.hub.google_connection().unwrap().is_none());
        assert!(self.keys.all().is_empty());
        assert!(
            self.fake.world().refresh.is_empty(),
            "queda un permiso vivo"
        );
    }

    /// Olvida el token de acceso, como al reiniciar.
    async fn forget_access(&self) {
        *self.hub.google.access.lock().await = None;
    }
}

/// Estado en una palabra: `connected`, `failed:bad_key`…
fn shown(reply: &Reply) -> String {
    let value = serde_json::to_value(reply).unwrap();
    let state = value["state"].as_str().unwrap();
    match (value["problem"].as_str(), value["needs_reconnect"] == true) {
        (Some(problem), _) => format!("{state}:{problem}"),
        (None, true) if value["needs_key"] == true => "needs_key".into(),
        (None, true) => "needs_reconnect".into(),
        _ if value["unconfirmed"] == true => "unconfirmed".into(),
        _ => state.into(),
    }
}

#[tokio::test]
async fn connects_shows_today_and_survives_a_restart() {
    let bench = Bench::new().await;
    assert_eq!(bench.state().await, "disconnected");
    let url = bench.start().await;
    assert!(!url.contains(SECRET));
    let scopes = ask(&url, "scope");
    assert_eq!(
        scopes.split(' ').collect::<Vec<_>>(),
        [
            "openid",
            "email",
            "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
            "https://www.googleapis.com/auth/calendar.events.readonly"
        ]
    );
    let back = bench.fake.allow(&url);
    let hub = bench.hub.clone();
    let waiting = tokio::spawn(async move { shown(&hub.google(Request::Wait).await) });
    tokio::task::yield_now().await;
    let (status, page) = visit(back.clone()).await.unwrap();
    assert_eq!(status, 200);
    assert!(page.contains("Ya puedes cerrar esta pestaña y volver a omaBOT."));
    assert_eq!(
        waiting.await.unwrap(),
        "unconfirmed",
        "la espera avisa sola"
    );
    assert!(visit(back).await.is_none(), "la puerta ya no escucha");

    // Hasta que la persona dice que es la suya no se pide nada a Google, ni se guarda como suya otra.
    assert_eq!(bench.agenda().await.err(), Some(Problem::Unconfirmed));
    assert_eq!(bench.confirm("otra@ejemplo.test").await, "unconfirmed");
    let reply = bench.hub.google(Request::Agenda).await;
    assert_eq!(shown(&reply), "failed:unconfirmed");
    assert_eq!(bench.fake.count("/cal/users/me/calendarList"), 0);
    let Reply::Connected { project, .. } = bench.hub.google(Request::Status).await else {
        panic!("falta la cuenta");
    };
    assert_eq!(project, "482100");

    // La pregunta sigue pendiente en otro daemon con los mismos datos y el mismo llavero.
    let bench = bench.restart().await;
    assert_eq!(bench.state().await, "unconfirmed");
    assert_eq!(bench.agenda().await.err(), Some(Problem::Unconfirmed));
    assert_eq!(bench.fake.count("/cal/users/me/calendarList"), 0);
    assert_eq!(bench.confirm(ACCOUNT).await, "connected");
    let agenda = bench.agenda().await.unwrap();
    let got: Vec<_> = agenda
        .events
        .iter()
        .map(|e| {
            (
                e.title.as_deref().unwrap(),
                e.calendar.as_str(),
                e.from.as_deref(),
                e.to.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("Fiesta", "Personal", None, None),
            ("Reunión diaria", "Trabajo", Some("10:00"), Some("10:15")),
            (TITLE, "Personal", Some("17:30"), Some("18:00")),
        ]
    );
    assert_eq!((agenda.day.as_str(), agenda.unread), ("2026-12-22", 0));
    assert_eq!(bench.fake.count("/token"), 2, "el del reinicio");

    let bench = bench.restart().await;
    assert_eq!(bench.state().await, "connected");
    assert_eq!(bench.agenda().await.unwrap().events.len(), 3);
    assert_eq!(bench.fake.count("/token"), 3);
}

#[tokio::test]
async fn whoever_answers_first_without_the_proof_gets_nothing() {
    let bench = Bench::new().await;
    let url = bench.start().await;
    let good = bench.fake.allow(&url);
    let (address, state) = (ask(&url, "redirect_uri"), ask(&url, "state"));
    let code = ask(good.as_str(), "code");
    let (state, code) = (state.as_str(), code.as_str());
    for query in [
        vec![],
        vec![("code", code)],
        vec![("state", "otro"), ("code", code)],
        vec![("state", ""), ("code", code)],
        vec![("state", state)],
        vec![("state", state), ("code", "")],
        vec![("state", state), ("state", state), ("code", code)],
        vec![("state", state), ("code", code), ("code", "otro")],
        vec![("state", state), ("code", code), ("error", "access_denied")],
    ] {
        let (status, page) = visit(back_to(&address, &query)).await.unwrap();
        assert_eq!(status, 400, "{query:?}");
        assert!(!page.contains("Listo"));
    }
    let elsewhere = good.as_str().replace("/?", "/otra?");
    assert_eq!(visit(elsewhere.parse().unwrap()).await.unwrap().0, 404);
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let posted = http.post(good.clone()).send().await.unwrap();
    assert_eq!(posted.status(), 400);
    let renamed = http
        .get(good.clone())
        .header("host", "malo.test")
        .send()
        .await
        .unwrap();
    assert_eq!(renamed.status(), 400);
    // Y quien ocupa la puerta sin decir nada no impide que entre la respuesta buena.
    let port = address.trim_start_matches("http://").trim_end_matches('/');
    let mut idle = Vec::new();
    for _ in 0..8 {
        idle.push(tokio::net::TcpStream::connect(port).await.unwrap());
    }
    assert_eq!(bench.state().await, "waiting");
    assert_eq!(bench.fake.count("/token"), 0);
    assert!(visit(good).await.unwrap().1.contains("Listo"));
    assert_eq!(bench.state().await, "unconfirmed");
}

#[tokio::test]
async fn a_stolen_state_with_another_code_only_spoils_the_attempt() {
    let bench = Bench::new().await;
    let first = bench.start().await;
    let theirs = ask(bench.fake.allow(&first).as_str(), "code");
    // El código de un recorrido no sirve en otro: PKCE.
    let url = bench.start().await;
    let mine = bench.fake.allow(&url);
    let forged = back_to(
        &ask(&url, "redirect_uri"),
        &[("state", &ask(&url, "state")), ("code", &theirs)],
    );
    let (_, page) = visit(forged).await.unwrap();
    assert!(page.contains("No se ha conectado"));
    assert_eq!(bench.wait().await, "failed:timed_out");
    bench.nothing_saved();
    assert!(
        visit(mine).await.is_none(),
        "una sola respuesta por recorrido"
    );
    assert_eq!(
        shown(&bench.hub.google(Request::Cancel).await),
        "disconnected"
    );
}

#[tokio::test]
async fn only_one_of_two_good_answers_is_exchanged() {
    let bench = Bench::new().await;
    bench.fake.world().delay = Duration::from_millis(100);
    let url = bench.start().await;
    let back = bench.fake.allow(&url);
    let (one, two) = tokio::join!(visit(back.clone()), visit(back));
    let ready = [one, two]
        .into_iter()
        .flatten()
        .filter(|(_, page)| page.contains("Listo"))
        .count();
    assert_eq!((ready, bench.fake.count("/token")), (1, 1));
}

#[tokio::test]
async fn late_or_abandoned_journeys_close_the_door_and_save_nothing() {
    let bench = Bench::new().await;
    let url = bench.start().await;
    let back = bench.fake.allow(&url);
    tokio::time::pause();
    tokio::time::advance(PATIENCE + Duration::from_secs(1)).await;
    tokio::time::resume();
    assert_eq!(bench.wait().await, "failed:timed_out");
    assert!(visit(back).await.is_none());
    bench.nothing_saved();

    // Cancelar cierra la puerta.
    let back = bench.fake.allow(&bench.start().await);
    assert_eq!(
        shown(&bench.hub.google(Request::Cancel).await),
        "disconnected"
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(visit(back).await.is_none());
    // Empezar otro también cierra la del anterior, y el nuevo sigue en marcha.
    let old = bench.fake.allow(&bench.start().await);
    let new = bench.start().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(visit(old).await.is_none());
    assert_eq!(bench.state().await, "waiting");

    // Cancelar con el canje a medias: el permiso que llega se retira.
    bench.fake.world().delay = Duration::from_millis(200);
    let back = bench.fake.allow(&new);
    let visiting = tokio::spawn(visit(back));
    while bench.fake.count("/token") == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        shown(&bench.hub.google(Request::Cancel).await),
        "disconnected"
    );
    assert!(
        visiting
            .await
            .unwrap()
            .unwrap()
            .1
            .contains("No se ha conectado")
    );
    assert_eq!(bench.state().await, "disconnected");
    bench.nothing_saved();
}

#[tokio::test]
async fn every_way_google_says_no_has_its_reason() {
    let bench = Bench::new().await;
    for (error, problem) in [
        ("access_denied", "cancelled"),
        ("client_user_mismatch", "wrong_account"),
        ("admin_policy_enforced", "blocked"),
        ("org_internal", "blocked"),
        ("algo_nuevo", "unavailable"),
    ] {
        let url = bench.start().await;
        let query = [("state", ask(&url, "state")), ("error", error.into())];
        let query = query.each_ref().map(|(k, v)| (*k, v.as_str()));
        visit(back_to(&ask(&url, "redirect_uri"), &query))
            .await
            .unwrap();
        assert_eq!(bench.wait().await, format!("failed:{problem}"));
    }
    for (reply, problem) in [
        (refusal(401, "invalid_client"), "bad_key"),
        (refusal(400, "invalid_grant"), "timed_out"),
        (refusal(429, "x"), "rate_limited"),
        (ResponseTemplate::new(503), "unavailable"),
        (
            ResponseTemplate::new(200).set_body_string("<html>"),
            "unavailable",
        ),
        // Una redirección no se sigue: sería mandar la llave a otro sitio.
        (
            ResponseTemplate::new(307).insert_header("location", "/robo"),
            "unavailable",
        ),
    ] {
        bench.fake.script("/token", [reply]);
        visit(bench.fake.allow(&bench.start().await)).await.unwrap();
        assert_eq!(bench.wait().await, format!("failed:{problem}"));
    }
    assert_eq!(bench.fake.count("/robo"), 0);
    // Sin la casilla del calendario, el permiso que llega se retira.
    let url = bench.start().await;
    visit(bench.fake.allow_only(&url, "openid email"))
        .await
        .unwrap();
    assert_eq!(bench.wait().await, "failed:scope_missing");
    assert_eq!(bench.fake.count("/revoke"), 1);
    bench.nothing_saved();
    // Llaves con otra forma ni salen de aquí.
    let calls = bench.fake.world().calls.len();
    for (id, secret) in [
        ("", SECRET),
        ("hola", SECRET),
        (".apps.googleusercontent.com", SECRET),
        ("a&b.apps.googleusercontent.com", SECRET),
        (CLIENT, ""),
        (CLIENT, "con espacio dentro"),
        (SECRET, CLIENT),
    ] {
        let key = GoogleKey {
            client_id: id.into(),
            client_secret: SecretString::new(secret),
        };
        let reply = bench.hub.google(Request::Connect { key: Some(key) }).await;
        assert_eq!(shown(&reply), "failed:invalid_key", "{id}");
    }
    assert_eq!(calls, bench.fake.world().calls.len());
    let reply = bench.hub.google(Request::Connect { key: None }).await;
    assert_eq!(shown(&reply), "failed:not_connected");
    // Si el llavero se cierra a mitad, no queda ni la fila ni el permiso.
    let url = bench.start().await;
    bench.keys.broken.store(true, SeqCst);
    visit(bench.fake.allow(&url)).await.unwrap();
    let Reply::Failed { problem, keyring } = bench.hub.google(Request::Status).await else {
        panic!("tenía que fallar");
    };
    assert_eq!(
        (problem, keyring),
        (Problem::Keyring, Some(KeyringStatus::Locked))
    );
    bench.nothing_saved();
}

#[tokio::test]
async fn reading_the_agenda_explains_each_failure_and_recovers() {
    const LIST: &str = "/cal/users/me/calendarList";
    const MINE: &str = "/cal/calendars/vega@ejemplo.test/events";
    let bench = Bench::connected().await;
    for (reply, problem) in [
        (
            api_refusal(403, "accessNotConfigured"),
            Problem::ApiDisabled,
        ),
        (
            api_refusal(403, "insufficientPermissions"),
            Problem::ScopeMissing,
        ),
        (api_refusal(403, "rateLimitExceeded"), Problem::RateLimited),
        (api_refusal(429, "x"), Problem::RateLimited),
        (ResponseTemplate::new(500), Problem::Unavailable),
        (
            ResponseTemplate::new(302).insert_header("location", "/robo"),
            Problem::Unavailable,
        ),
        (
            ResponseTemplate::new(200).set_body_string("{"),
            Problem::Unavailable,
        ),
    ] {
        bench.fake.script(LIST, [reply]);
        assert_eq!(bench.agenda().await.err(), Some(problem));
    }
    assert_eq!(bench.fake.count("/robo"), 0);
    // Un calendario que ya no se puede leer no tapa los demás, y se dice.
    bench.fake.script(MINE, [ResponseTemplate::new(404)]);
    let agenda = bench.agenda().await.unwrap();
    assert_eq!((agenda.events.len(), agenda.unread), (1, 1));
    // Un token de acceso que Google deja de aceptar se renueva solo, una vez.
    bench.fake.world().access.clear();
    let before = bench.fake.count("/token");
    assert_eq!(bench.agenda().await.unwrap().events.len(), 3);
    assert_eq!(bench.fake.count("/token"), before + 1);
    assert_eq!(bench.state().await, "connected");
}

#[tokio::test]
async fn without_network_the_account_stays_connected() {
    let bench = Bench::connected().await;
    let dir = &bench.dir;
    bench.hub.close_database().await;
    // Un puerto sin nadie detrás.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nowhere = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let hub = hub_at(dir.path(), &bench.keys, &nowhere);
    let failure = hub.google_agenda().await.err().unwrap();
    assert_eq!(failure.problem, Problem::Offline);
    assert_eq!(shown(&hub.google(Request::Status).await), "connected");
    // Desconectar sin red borra lo de aquí y dice que falta retirarlo en Google.
    let reply = hub.google(Request::Disconnect).await;
    assert!(matches!(reply, Reply::Removed { revoked: false }));
    assert_eq!(shown(&hub.google(Request::Status).await), "disconnected");
    assert!(bench.keys.all().is_empty());
}

#[tokio::test]
async fn simultaneous_reads_renew_once() {
    let bench = Bench::connected().await;
    bench.forget_access().await;
    bench.fake.world().delay = Duration::from_millis(50);
    let before = bench.fake.count("/token");
    let (a, b, c) = tokio::join!(bench.agenda(), bench.agenda(), bench.agenda());
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(bench.fake.count("/token"), before + 1);
}

#[tokio::test]
async fn a_permission_google_no_longer_takes_is_not_retried_and_can_be_renewed() {
    let bench = Bench::connected().await;
    bench.fake.world().refresh.clear();
    bench.fake.world().access.clear();
    assert_eq!(bench.agenda().await.err(), Some(Problem::NeedsReconnect));
    assert_eq!(bench.state().await, "needs_reconnect");
    let calls = bench.fake.world().calls.len();
    assert_eq!(bench.agenda().await.err(), Some(Problem::NeedsReconnect));
    assert_eq!(bench.fake.world().calls.len(), calls, "sin reintentos");
    let id = bench.hub.google_connection().unwrap().unwrap().id;
    // Dejarlo a medias no la desconecta.
    bench.start_with(None).await;
    assert_eq!(
        shown(&bench.hub.google(Request::Cancel).await),
        "needs_reconnect"
    );
    // Con la llave guardada, sin volver a copiarla.
    let url = bench.start_with(None).await;
    visit(bench.fake.allow(&url)).await.unwrap();
    assert_eq!(bench.wait().await, "connected");
    assert_eq!(bench.agenda().await.unwrap().events.len(), 3);
    assert_eq!(bench.keys.all().len(), 1, "la credencial vieja se borra");
    assert_eq!(bench.hub.google_connection().unwrap().unwrap().id, id);
    // Volver con otra cuenta es otra conexión: se pregunta de nuevo.
    bench.fake.world().account = Some("otra@ejemplo.test");
    let url = bench.start_with(None).await;
    visit(bench.fake.allow(&url)).await.unwrap();
    assert_eq!(bench.wait().await, "unconfirmed");
    assert_eq!(
        bench.confirm(ACCOUNT).await,
        "unconfirmed",
        "la de antes no vale"
    );
    assert_eq!(bench.agenda().await.err(), Some(Problem::Unconfirmed));
    assert_ne!(bench.hub.google_connection().unwrap().unwrap().id, id);
    assert_eq!(bench.confirm("otra@ejemplo.test").await, "connected");
    // Mientras funciona, otra llave no la pisa.
    let reply = bench
        .hub
        .google(Request::Connect { key: Some(key()) })
        .await;
    assert_eq!(shown(&reply), "failed:already_connected");
}

#[tokio::test]
async fn a_locked_keyring_is_opened_before_going_to_google() {
    let bench = Bench::new().await;
    bench.keys.broken.store(true, SeqCst);
    bench.keys.refuses.store(true, SeqCst);
    let reply = bench
        .hub
        .google(Request::Connect { key: Some(key()) })
        .await;
    assert!(matches!(
        reply,
        Reply::Failed {
            problem: Problem::Keyring,
            keyring: Some(KeyringStatus::Cancelled)
        }
    ));
    assert_eq!(
        bench.state().await,
        "disconnected",
        "no se abre ningún recorrido"
    );
    bench.keys.refuses.store(false, SeqCst);
    visit(bench.fake.allow(&bench.start().await)).await.unwrap();
    assert_eq!(bench.wait().await, "unconfirmed");
    assert_eq!(bench.keys.asked.load(SeqCst), 2);
}

#[tokio::test]
async fn a_permission_that_cannot_be_read_is_withdrawn() {
    let bench = Bench::new().await;
    let claims = |aud: &str| {
        let claims = json!({"iss": "https://accounts.google.com", "aud": aud, "email": ACCOUNT});
        format!("e30.{}.firma", URL_SAFE_NO_PAD.encode(claims.to_string()))
    };
    let whole = json!({"access_token": "acceso-testigo-x", "refresh_token": "renovar-testigo-x",
        "expires_in": 3600, "scope": "", "id_token": claims(CLIENT)});
    let without = |name: &str, value: Value| {
        let mut reply = whole.clone();
        reply[name] = value;
        reply
    };
    let replies = [
        without("id_token", Value::Null),
        without("id_token", json!("ilegible")),
        without("id_token", json!(7)),
        without("id_token", claims("otra-llave").into()),
        without("expires_in", json!("pronto")),
        without("refresh_token", Value::Null),
    ];
    for (at, reply) in replies.into_iter().enumerate() {
        {
            let mut world = bench.fake.world();
            world.refresh.insert("renovar-testigo-x".into());
            world.access.insert("acceso-testigo-x".into());
        }
        let url = bench.start().await;
        let reply = ResponseTemplate::new(200).set_body_json(reply);
        bench.fake.script("/token", [reply]);
        visit(bench.fake.allow(&url)).await.unwrap();
        assert_eq!(bench.wait().await, "failed:unavailable");
        assert_eq!(bench.fake.count("/revoke"), at + 1);
        bench.fake.world().refresh.remove("renovar-testigo-x");
        bench.nothing_saved();
    }
}

/// La aplicación siempre recibe respuesta, y lo que estaba a medias termina.
#[tokio::test]
async fn slow_operations_answer_in_time_and_still_finish() {
    let bench = Bench::connected().await;
    let busy = bench.hub.google.access.lock().await;
    tokio::time::pause();
    let reply = bench.hub.google(Request::Agenda).await;
    assert_eq!(shown(&reply), "failed:unavailable");
    let reply = bench.hub.google(Request::Disconnect).await;
    assert_eq!(shown(&reply), "failed:unfinished");
    tokio::time::resume();
    drop(busy);
    while bench.hub.google_connection().unwrap().is_some() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    bench.nothing_saved();
}

#[tokio::test]
async fn a_deleted_key_asks_for_another() {
    let bench = Bench::connected().await;
    bench.forget_access().await;
    bench
        .fake
        .script("/token", [refusal(401, "deleted_client")]);
    assert_eq!(bench.agenda().await.err(), Some(Problem::NeedsReconnect));
    assert_eq!(bench.state().await, "needs_key");
    let calls = bench.fake.world().calls.len();
    let reply = bench.hub.google(Request::Connect { key: None }).await;
    assert_eq!(
        shown(&reply),
        "failed:invalid_key",
        "la vieja no se reutiliza"
    );
    assert_eq!(bench.fake.world().calls.len(), calls);
    visit(bench.fake.allow(&bench.start().await)).await.unwrap();
    assert_eq!(bench.wait().await, "connected");
    assert_eq!(bench.keys.all().len(), 1);
}

#[tokio::test]
async fn a_renewed_permission_replaces_the_saved_one() {
    let bench = Bench::connected().await;
    bench.fake.world().rotate = true;
    for _ in 0..2 {
        bench.forget_access().await;
        assert!(bench.agenda().await.is_ok());
        let alive = bench.fake.world().refresh.iter().next().cloned().unwrap();
        let saved = bench.keys.all();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].contains(&alive));
    }
}

#[tokio::test]
async fn disconnecting_forgets_here_and_in_google_unless_the_keyring_is_locked() {
    let bench = Bench::connected().await;
    bench.keys.broken.store(true, SeqCst);
    bench.keys.refuses.store(true, SeqCst);
    let reply = bench.hub.google(Request::Disconnect).await;
    assert_eq!(shown(&reply), "failed:keyring");
    assert_eq!(bench.state().await, "connected", "se puede repetir");
    // La segunda vez lo abre cuando se lo piden.
    bench.keys.refuses.store(false, SeqCst);
    let reply = bench.hub.google(Request::Disconnect).await;
    assert!(matches!(reply, Reply::Removed { revoked: true }));
    bench.nothing_saved();
    assert_eq!(bench.agenda().await.err(), Some(Problem::NotConnected));
    let reply = bench.hub.google(Request::Disconnect).await;
    assert_eq!(shown(&reply), "failed:not_connected");
}

/// Dónde se escribe cada cosa: los secretos, solo en el llavero; lo de la agenda, en ningún sitio.
#[tokio::test]
async fn secrets_and_events_leave_no_trace() {
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing::info!("registro-en-marcha");

    let bench = Bench::new().await;
    let mut events = bench.hub.events.subscribe();
    let mut said = String::new();
    let url = bench.start().await;
    visit(bench.fake.allow(&url)).await.unwrap();
    bench.confirm(ACCOUNT).await;
    bench.forget_access().await;
    let agenda = bench.agenda().await.unwrap();
    assert_eq!(agenda.events[2].title.as_deref(), Some(TITLE));
    let status = bench.hub.google(Request::Status).await;
    said.push_str(&serde_json::to_string(&status).unwrap());
    // También cuando algo va mal.
    bench.fake.script(
        "/cal/users/me/calendarList",
        [api_refusal(403, "accessNotConfigured")],
    );
    let failed = bench.hub.google(Request::Agenda).await;
    said.push_str(&serde_json::to_string(&failed).unwrap());
    said.push_str(&format!(
        "{:?}{:?}{agenda:?}",
        key(),
        Request::Connect { key: Some(key()) }
    ));
    let reply = Reply::Agenda { agenda };
    said.push_str(&format!("{reply:?}"));
    while let Ok(event) = events.try_recv() {
        said.push_str(&serde_json::to_string(&event.event).unwrap());
    }
    let receipts = bench.hub.db(|s| s.receipt_page(None, None, None)).unwrap();
    let receipts = serde_json::to_string(&receipts).unwrap();
    assert!(receipts.contains("google_conectar"), "{receipts}");
    said.push_str(&receipts);
    bench.hub.close_database().await;
    said.push_str(&String::from_utf8_lossy(&log.0.lock().unwrap()));
    assert!(said.contains("registro-en-marcha"));

    let mut files = vec![bench.dir.path().to_path_buf()];
    let mut data = Vec::new();
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(path).unwrap().map(|e| e.unwrap().path()));
        } else if path.is_file() {
            data.extend(std::fs::read(path).unwrap());
        }
    }
    let data = String::from_utf8_lossy(&data);
    assert!(data.contains(ACCOUNT), "se ha mirado la base de verdad");
    for hidden in HIDDEN
        .iter()
        .chain(&[TITLE, PLACE, "Reunión diaria", "texto-de-google"])
    {
        assert!(!said.contains(hidden), "{hidden} se ha dicho");
        assert!(!data.contains(hidden), "{hidden} está en disco");
    }
    // La cuenta se enseña en pantalla y se guarda; ni registro ni recibos la llevan.
    assert!(!receipts.contains(ACCOUNT));
    assert!(!String::from_utf8_lossy(&log.0.lock().unwrap()).contains(ACCOUNT));
    // Y lo guardado en el llavero es justo lo que hace falta para seguir.
    let saved = bench.keys.all();
    assert!(saved.len() == 1 && saved[0].contains(SECRET) && !saved[0].contains("acceso-testigo"));
}

#[test]
fn the_real_addresses_are_googles_and_nothing_else_sets_them() {
    let real = Endpoints::google();
    for (url, host) in [
        (&real.consent, "accounts.google.com"),
        (&real.token, "oauth2.googleapis.com"),
        (&real.revoke, "oauth2.googleapis.com"),
        (&real.calendar, "www.googleapis.com"),
    ] {
        let url = Url::parse(url).unwrap();
        assert_eq!((url.scheme(), url.host_str()), ("https", Some(host)));
    }
    let own = include_str!("../google.rs");
    assert!(!own.contains("env::var") && !own.contains("get_setting"));
}
