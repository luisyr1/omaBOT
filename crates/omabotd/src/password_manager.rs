//! Selector privado por conexión. Ninguna operación resuelve campos ni concede uso.
use std::{collections::HashSet, process::Stdio, time::Duration};

use omabot_proto::{
    now_ms,
    vault::{ManagerChoice, ManagerReply as Reply, ManagerRequest as Request},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    time::{Instant, timeout},
};
use uuid::Uuid;

use crate::hub::{Hub, vault::site_key};

trait Runner {
    async fn run(&self, args: &[&str]) -> Result<Vec<u8>, Reply>;
}

struct Op<'a> {
    program: &'a std::path::Path,
    /// Ejecutarlo fuera del servicio. Si ahí no se puede, la consulta falla: dentro no tendría el
    /// setgid y 1Password lo rechazaría con un motivo que no es el suyo.
    #[cfg(target_os = "linux")]
    outside: bool,
}

impl Op<'static> {
    /// El de verdad. Dónde se ejecuta lo decide solo el entorno del daemon.
    #[cfg(not(test))]
    fn installed() -> Self {
        Self {
            program: std::path::Path::new("/usr/bin/op"),
            #[cfg(target_os = "linux")]
            outside: crate::outside_run::needed(),
        }
    }
}

impl<'a> Op<'a> {
    /// Un programa falso, que no necesita setgid: siempre directo, para que las pruebas den lo mismo
    /// en un contenedor con `NoNewPrivs`. La vía de fuera la prueba `outside_run`.
    #[cfg(test)]
    fn fake(program: &'a std::path::Path) -> Self {
        Self {
            program,
            #[cfg(target_os = "linux")]
            outside: false,
        }
    }
}

impl Runner for Op<'_> {
    async fn run(&self, args: &[&str]) -> Result<Vec<u8>, Reply> {
        const LIMIT: u64 = 4 * 1024 * 1024;
        let env = [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
        ]
        .into_iter()
        .filter_map(|key| Some((key.to_owned(), std::env::var_os(key)?)));
        // Dentro del servicio perdería el setgid con el que lo reconoce la app de 1Password.
        #[cfg(target_os = "linux")]
        if self.outside {
            use crate::outside_run::Failure;
            return crate::outside_run::run(self.program, args, env.collect(), LIMIT as usize)
                .await
                .map(|output| output.data)
                .map_err(|failure| match failure {
                    Failure::NotInstalled => Reply::NotInstalled,
                    Failure::Failed | Failure::Unavailable => Reply::Unavailable,
                });
        }
        let mut cmd = Command::new(self.program);
        cmd.env_clear().current_dir("/").args(args).envs(env);
        // Grupo propio sin envoltorio de sesión: solo se hereda la lista anterior.
        let (mut cmd, execution) = omabot_engines::Execution::prepare(cmd, None, true).await;
        cmd.stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let (mut child, mut group) = execution.spawn(cmd).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => Reply::NotInstalled,
            _ => Reply::Unavailable,
        })?;
        let mut data = Vec::new();
        child
            .stdout
            .take()
            .ok_or(Reply::Unavailable)?
            .take(LIMIT + 1)
            .read_to_end(&mut data)
            .await
            .map_err(|_| Reply::Unavailable)?;
        if data.len() as u64 > LIMIT {
            return Err(Reply::Unavailable);
        }
        if !group
            .wait(&mut child)
            .await
            .map_err(|_| Reply::Unavailable)?
            .success()
        {
            return Err(Reply::Unavailable);
        }
        Ok(data)
    }
}

// Serde descarta todo lo ajeno a esta proyección, incluidos correos y notas.
#[derive(Deserialize)]
struct Account {
    account_name: Option<String>,
    account_uuid: Option<String>,
    user_uuid: Option<String>,
}
#[derive(Deserialize)]
struct Vault {
    id: String,
}
#[derive(Deserialize)]
struct Item {
    id: String,
    title: String,
    category: String,
    vault: Vault,
    #[serde(default)]
    urls: Vec<ItemUrl>,
}
#[derive(Deserialize)]
struct ItemUrl {
    href: String,
}

fn valid_id(id: &str) -> bool {
    id.len() == 26 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn label(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 160
        && !value.chars().any(char::is_control)
        && !value.to_ascii_lowercase().contains("op://")
        && crate::injection::approval_text(value).1.is_none()
}

fn matches_site(url: &ItemUrl, site: &str) -> bool {
    reqwest::Url::parse(&url.href).is_ok_and(|u| {
        u.scheme() == "https"
            && u.domain() == Some(site)
            && u.port().is_none()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

struct Candidate {
    row: ManagerChoice,
    // Solo en memoria. Detecta cambios incluso de ruta sin guardar la URL.
    urls: [u8; 32],
}

struct Catalog {
    entries: Vec<Candidate>,
    skipped: usize,
}

async fn catalog(hub: &Hub, runner: &impl Runner, site: &str) -> Result<Catalog, Reply> {
    let _guard = hub.manager_lock.try_lock().map_err(|_| Reply::Busy)?;
    let accounts: Vec<Account> =
        serde_json::from_slice(&runner.run(&["account", "list", "--format=json"]).await?)
            .map_err(|_| Reply::Unavailable)?;
    let mut accounts_seen = HashSet::new();
    let mut shared = HashSet::new();
    for id in accounts.iter().filter_map(|a| a.account_uuid.as_ref()) {
        if !accounts_seen.insert(id.clone()) {
            shared.insert(id.clone());
        }
    }
    let mut seen = HashSet::new();
    let mut choices = Vec::new();
    let mut skipped = 0;
    for account in accounts {
        let user_id = account.user_uuid;
        let account_id = account
            .account_uuid
            .or_else(|| user_id.clone())
            .ok_or(Reply::Unavailable)?;
        if !valid_id(&account_id) || user_id.as_ref().is_some_and(|id| !valid_id(id)) {
            return Err(Reply::Unavailable);
        }
        // La CLI debe poder resolver el perfil sin usar el correo ni la URL.
        let profile = if shared.contains(&account_id) {
            user_id.as_deref().ok_or(Reply::Ambiguous)?
        } else {
            &account_id
        };
        if !seen.insert(profile.to_owned()) {
            return Err(Reply::Ambiguous);
        }
        let mut entries = HashSet::new();
        let items: Vec<Item> = serde_json::from_slice(
            &runner
                .run(&[
                    "item",
                    "list",
                    "--account",
                    profile,
                    "--categories",
                    "Login",
                    "--format=json",
                    "--cache=false",
                ])
                .await?,
        )
        .map_err(|_| Reply::Unavailable)?;
        for item in items {
            if item.category != "LOGIN" || !valid_id(&item.id) || !valid_id(&item.vault.id) {
                return Err(Reply::Unavailable);
            }
            if !entries.insert((item.vault.id.clone(), item.id.clone())) {
                return Err(Reply::Ambiguous);
            }
            if item.urls.iter().any(|url| matches_site(url, site)) {
                if !label(&item.title) {
                    skipped += 1;
                    continue;
                }
                if choices.len() >= 500 {
                    return Err(Reply::Unavailable);
                }
                let mut hash = Sha256::new();
                for url in &item.urls {
                    hash.update((url.href.len() as u64).to_le_bytes());
                    hash.update(url.href.as_bytes());
                }
                choices.push(Candidate {
                    urls: hash.finalize().into(),
                    row: ManagerChoice {
                        account_name: account
                            .account_name
                            .as_ref()
                            .filter(|name| {
                                label(name) && !name.contains(['@', '/', ':', '.', '\\'])
                            })
                            .cloned(),
                        user_id: user_id.clone(),
                        choice: Uuid::now_v7().to_string(),
                        account_id: account_id.clone(),
                        vault_id: item.vault.id,
                        item_id: item.id,
                        title: item.title,
                    },
                });
            }
        }
    }
    Ok(Catalog {
        entries: choices,
        skipped,
    })
}

#[derive(Default)]
pub(crate) struct Selector(Option<(Instant, String, Vec<Candidate>)>);

impl Selector {
    pub(crate) async fn handle(
        &mut self,
        hub: &Hub,
        req: Request,
        reader: &mut (impl AsyncBufRead + Unpin),
    ) -> std::io::Result<Option<Reply>> {
        #[cfg(not(test))]
        let op = Op::installed();
        #[cfg(test)]
        let executable = hub.fake_op_path();
        #[cfg(test)]
        let op = Op::fake(&executable);
        self.interruptible(hub, req, &op, reader).await
    }

    async fn interruptible(
        &mut self,
        hub: &Hub,
        req: Request,
        runner: &impl Runner,
        reader: &mut (impl AsyncBufRead + Unpin),
    ) -> std::io::Result<Option<Reply>> {
        if !matches!(req, Request::Select { .. } | Request::Link { .. }) {
            return Ok(Some(self.dispatch(hub, req, runner).await));
        }
        // Conexión dedicada. Cualquier petición entrante interrumpe el listado.
        // fill_buf no consume la línea: el servidor vuelve a autorizarla y contestarla.
        let closed = tokio::select! {
            biased;
            next = reader.fill_buf() => next?.is_empty(),
            reply = self.dispatch(hub, req, runner) => return Ok(Some(reply)),
        };
        self.0 = None;
        Ok((!closed).then_some(Reply::Cancelled))
    }

    async fn dispatch(&mut self, hub: &Hub, req: Request, runner: &impl Runner) -> Reply {
        let prior = self.0.take();
        match req {
            Request::Cancel => Reply::Cancelled,
            Request::List => hub
                .db(omabot_store::Store::password_manager_links)
                .map_or(Reply::Unavailable, |links| Reply::Links { links }),
            Request::Unlink { id } => match hub.db(|s| s.unlink_password_manager_item(&id)) {
                Ok(true) => Reply::Unlinked,
                Ok(false) => Reply::NotFound,
                Err(_) => Reply::Unavailable,
            },
            Request::Select { site } => {
                let Ok(site) = site_key(&site) else {
                    return Reply::InvalidSelection;
                };
                match timeout(Duration::from_secs(60), catalog(hub, runner, &site)).await {
                    Ok(Ok(Catalog { entries, skipped })) => {
                        let items = entries.iter().map(|e| e.row.clone()).collect();
                        self.0 = Some((Instant::now(), site, entries));
                        Reply::Choices { items, skipped }
                    }
                    Ok(Err(state)) => state,
                    Err(_) => Reply::Timeout,
                }
            }
            Request::Link { choice, alias } => {
                let Some((start, site, items)) = prior else {
                    return Reply::InvalidSelection;
                };
                if start.elapsed() >= Duration::from_secs(120) || !label(&alias) {
                    return Reply::InvalidSelection;
                }
                let Some(selected) = items.iter().find(|i| i.row.choice == choice) else {
                    return Reply::InvalidSelection;
                };
                // La selección caduca también si se bloqueó el gestor o cambió la fila.
                let current =
                    match timeout(Duration::from_secs(60), catalog(hub, runner, &site)).await {
                        Ok(Ok(items)) => items,
                        Ok(Err(Reply::Unavailable)) => return Reply::RevalidationFailed,
                        Ok(Err(state)) => return state,
                        Err(_) => return Reply::Timeout,
                    };
                let item = &selected.row;
                if !current.entries.iter().any(|entry| {
                    let i = &entry.row;
                    i.account_id == item.account_id
                        && i.user_id == item.user_id
                        && i.vault_id == item.vault_id
                        && i.item_id == item.item_id
                        && i.title == item.title
                        && entry.urls == selected.urls
                }) {
                    return Reply::InvalidSelection;
                }
                // Vuelve a sondear el socket antes de entrar en la escritura síncrona.
                tokio::task::yield_now().await;
                if start.elapsed() >= Duration::from_secs(120) {
                    return Reply::InvalidSelection;
                }
                let profile = match &item.user_id {
                    Some(user) if user != &item.account_id => format!("{}:{user}", item.account_id),
                    _ => item.account_id.clone(),
                };
                hub.db(|s| {
                    s.link_password_manager_item(
                        &profile,
                        &item.vault_id,
                        &item.item_id,
                        &site,
                        alias.trim(),
                        now_ms(),
                    )
                })
                .map_or_else(
                    |error| match error {
                        omabot_store::StoreError::Closed => Reply::SaveFailed,
                        _ => Reply::WriteUnknown,
                    },
                    |(link, created)| Reply::Linked {
                        link,
                        created: Some(created),
                    },
                )
            }
        }
    }
}

// Sin implementación para Op ni entrada desde el protocolo. El transporte de campos
// debe escribir directamente en el búfer prestado, nunca en el Vec de metadatos.
#[allow(dead_code)]
mod private_reader {
    use super::*;

    pub(super) trait FieldRunner: Runner {
        async fn read_into(&self, args: &[&str], out: &mut [u8]) -> Result<usize, ()>;
    }

    pub(super) enum Field {
        Username,
        Password,
    }

    pub(super) struct Intent<'a> {
        pub link: &'a str,
        pub site: &'a str,
        pub profile: &'a str,
        pub vault: &'a str,
        pub item: &'a str,
        pub version: u64,
    }

    #[derive(Deserialize)]
    struct Revision {
        id: String,
        vault: Vault,
        category: String,
        #[serde(default)]
        urls: Vec<ItemUrl>,
        version: Option<u64>,
    }

    impl Intent<'_> {
        fn live(&self, hub: &Hub) -> bool {
            hub.db(|s| {
                s.matches_password_manager_link(
                    self.link,
                    self.site,
                    self.profile,
                    self.vault,
                    self.item,
                )
            })
            .unwrap_or(false)
        }

        async fn verify(&self, hub: &Hub, runner: &impl Runner) -> Result<String, ()> {
            let accounts: Vec<Account> = serde_json::from_slice(
                &runner
                    .run(&["account", "list", "--format=json"])
                    .await
                    .map_err(|_| ())?,
            )
            .map_err(|_| ())?;
            let (account, user) = self
                .profile
                .split_once(':')
                .unwrap_or((self.profile, self.profile));
            if !valid_id(account)
                || !valid_id(user)
                || (account == user && self.profile.contains(':'))
            {
                return Err(());
            }
            // Un perfil compuesto siempre se dirige al usuario, incluso si desaparece
            // el otro miembro. Rechazar cualquier colisión del selector de la CLI.
            let mut profiles = accounts.iter().filter(|a| {
                a.account_uuid.as_deref() == Some(user) || a.user_uuid.as_deref() == Some(user)
            });
            let selected = profiles.next().ok_or(())?;
            if profiles.next().is_some()
                || selected
                    .account_uuid
                    .as_deref()
                    .or(selected.user_uuid.as_deref())
                    != Some(account)
                || selected.user_uuid.as_deref().unwrap_or(account) != user
            {
                return Err(());
            }
            let rows: Vec<Revision> = serde_json::from_slice(
                &runner
                    .run(&[
                        "item",
                        "list",
                        "--account",
                        user,
                        "--vault",
                        self.vault,
                        "--categories",
                        "Login",
                        "--format=json",
                        "--cache=false",
                    ])
                    .await
                    .map_err(|_| ())?,
            )
            .map_err(|_| ())?;
            let mut matches = rows.iter().filter(|r| r.id == self.item);
            let row = matches.next().ok_or(())?;
            if matches.next().is_some()
                || row.vault.id != self.vault
                || row.category != "LOGIN"
                || row.version != Some(self.version)
                || !row.urls.iter().any(|url| matches_site(url, self.site))
                || !self.live(hub)
            {
                return Err(());
            }
            Ok(user.to_owned())
        }
    }

    struct Buffer(Box<[u8]>);
    impl Drop for Buffer {
        fn drop(&mut self) {
            self.0.fill(0);
            std::hint::black_box(&mut self.0[..]);
        }
    }

    pub(super) async fn use_login(
        hub: &Hub,
        runner: &impl FieldRunner,
        intent: &Intent<'_>,
        field: Field,
        cancel: impl Future<Output = ()>,
        sink: impl FnOnce(&[u8]),
    ) -> Result<(), ()> {
        let _guard = hub.manager_lock.try_lock().map_err(|_| ())?;
        if intent.version == 0
            || !valid_id(intent.item)
            || !valid_id(intent.vault)
            || site_key(intent.site).as_deref().ok() != Some(intent.site)
            || !intent.live(hub)
        {
            return Err(());
        }
        let name = match field {
            Field::Username => "username",
            Field::Password => "password",
        };
        let reference = format!("op://{}/{}/{name}", intent.vault, intent.item);
        const LIMIT: usize = 4096;
        let mut buf = Buffer(vec![0; LIMIT + 1].into_boxed_slice());
        let read = async {
            let profile = intent.verify(hub, runner).await?;
            let n = runner
                .read_into(
                    &[
                        "read",
                        &reference,
                        "--account",
                        &profile,
                        "--no-newline",
                        "--cache=false",
                    ],
                    &mut buf.0,
                )
                .await?;
            if !(1..=LIMIT).contains(&n)
                || std::str::from_utf8(&buf.0[..n]).is_err()
                || buf.0[..n].contains(&0)
                || intent.verify(hub, runner).await? != profile
            {
                return Err(());
            }
            Ok(n)
        };
        tokio::pin!(cancel);
        let n = tokio::select! {
            biased;
            _ = &mut cancel => return Err(()),
            result = timeout(Duration::from_secs(60), read) => result.map_err(|_| ())??,
        };
        tokio::select! {
            biased;
            _ = cancel => return Err(()),
            _ = std::future::ready(()) => (),
        }
        if !intent.live(hub) {
            return Err(());
        }
        sink(&buf.0[..n]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBB";
    const C: &str = "CcCcCcCcCcCcCcCcCcCcCcCc12";
    const MARKER: &str = "contenido_descartado";

    enum Double {
        Normal,
        Shared,
        Titles,
        ChangedTitle,
        ChangedUrl,
        Locked,
        Duplicate,
        Invalid,
    }

    impl Runner for Double {
        async fn run(&self, args: &[&str]) -> Result<Vec<u8>, Reply> {
            let value = match args {
                ["account", "list", "--format=json"] => match self {
                    Double::Shared => {
                        json!([{"account_uuid":C,"user_uuid":A,"account_name":"Trabajo"},{"account_uuid":C,"user_uuid":B,"account_name":"a@b"}])
                    }
                    Double::Titles => json!([{"account_uuid":C}]),
                    _ => json!([{"account_uuid":A,"account_name":"EtiquetaFicticia"},
                        {"url":MARKER,"email":MARKER,"user_uuid":B,"account_name":"portal.example"}]),
                },
                [
                    "item",
                    "list",
                    "--account",
                    account,
                    "--categories",
                    "Login",
                    "--format=json",
                    "--cache=false",
                ] if [A, B, C].contains(account) => {
                    let mut item = json!({"id":A, "vault":{"id":B,"name":MARKER}, "category":"LOGIN",
                        "title":"Portal", "urls":[{"href":format!("https://portal.example/{MARKER}")}],
                        "notesPlain":MARKER, "fields":[{"value":MARKER}]});
                    match self {
                        Double::Locked => return Err(Reply::Locked),
                        Double::Duplicate => json!([item, item]),
                        Double::Invalid => return Ok(MARKER.as_bytes().to_vec()),
                        Double::Normal | Double::Shared => json!([item]),
                        Double::Titles => {
                            let mut long = item.clone();
                            long["id"] = json!(B);
                            long["title"] = json!("x".repeat(161));
                            let mut hidden = item.clone();
                            hidden["id"] = json!(C);
                            hidden["title"] = json!("oculto\u{202e}");
                            item["urls"] = json!([{"href":"https://otro.example"},{"href":"https://portal.example:443/a"}]);
                            json!([long, hidden, item])
                        }
                        Double::ChangedTitle => {
                            item["title"] = json!("Otro");
                            json!([item])
                        }
                        Double::ChangedUrl => {
                            item["urls"] = json!([{"href":"https://portal.example/cambio"}]);
                            json!([item])
                        }
                    }
                }
                _ => panic!("orden fuera de los dos listados autorizados"),
            };
            Ok(serde_json::to_vec(&value).unwrap())
        }
    }

    fn select() -> Request {
        Request::Select {
            site: "portal.example".into(),
        }
    }
    fn link(choice: &str) -> Request {
        Request::Link {
            choice: choice.into(),
            alias: "Casa".into(),
        }
    }

    #[tokio::test]
    async fn private_choices_are_single_use_and_never_copy_the_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("trace.log");
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(std::sync::Mutex::new(std::fs::File::create(&log).unwrap()))
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        tracing::info!("inicio_selector");
        let db = omabot_store::Store::open(dir.path()).unwrap();
        let hub = Hub::for_tests_owned_with(db, |_| {});
        let events = hub.events_for_tests();
        let mut selector = Selector::default();
        for index in 0..2 {
            let result = selector.dispatch(&hub, select(), &Double::Normal).await;
            assert!(!serde_json::to_string(&result).unwrap().contains(MARKER));
            assert!(!format!("{result:?}").contains("Portal"));
            let Reply::Choices { items, .. } = result else {
                panic!()
            };
            assert_eq!(items[0].title, items[1].title);
            assert_eq!(items[0].account_name.as_deref(), Some("EtiquetaFicticia"));
            assert!(items[1].account_name.is_none());
            assert_ne!(items[0].account_id, items[1].account_id);
            assert_eq!(items[1].user_id.as_deref(), Some(B));
            let key = &items[index].choice;
            let response = selector.dispatch(&hub, link(key), &Double::Normal).await;
            let wire = serde_json::to_string(&response).unwrap();
            assert!(matches!(
                response,
                Reply::Linked {
                    created: Some(true),
                    ..
                }
            ));
            for hidden in [MARKER, A, B, key.as_str(), "Portal", "EtiquetaFicticia"] {
                assert!(!wire.contains(hidden));
                assert!(!format!("{:?}", link(key)).contains(hidden));
            }
            assert!(matches!(
                selector.dispatch(&hub, link(key), &Double::Normal).await,
                Reply::InvalidSelection
            ));
        }
        let Reply::Links { links } = selector
            .dispatch(&hub, Request::List, &Double::Locked)
            .await
        else {
            panic!()
        };
        assert_eq!(links.len(), 2);
        let id = links[0].id.clone();
        assert!(matches!(
            selector
                .dispatch(&hub, Request::Unlink { id }, &Double::Locked)
                .await,
            Reply::Unlinked
        ));
        assert_eq!(
            hub.db(omabot_store::Store::password_manager_links)
                .unwrap()
                .len(),
            1
        );
        assert!(events.is_empty());
        drop(hub);
        assert!(
            std::fs::read_to_string(log)
                .unwrap()
                .contains("inicio_selector")
        );
        for file in std::fs::read_dir(dir.path()).unwrap().flatten() {
            if file.path().is_file() {
                let bytes = std::fs::read(file.path()).unwrap();
                for hidden in [MARKER, "Portal", "EtiquetaFicticia"] {
                    assert!(!bytes.windows(hidden.len()).any(|w| w == hidden.as_bytes()));
                }
            }
        }
    }

    #[tokio::test]
    async fn failures_and_cancellation_leave_no_links() {
        let hub = Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
        let mut selector = Selector::default();
        for double in [
            Double::Normal,
            Double::Locked,
            Double::Duplicate,
            Double::Invalid,
        ] {
            let Reply::Choices { items, .. } =
                selector.dispatch(&hub, select(), &Double::Normal).await
            else {
                panic!()
            };
            if matches!(double, Double::Normal) {
                assert!(matches!(
                    selector.dispatch(&hub, Request::Cancel, &double).await,
                    Reply::Cancelled
                ));
            }
            let result = selector
                .dispatch(&hub, link(&items[0].choice), &double)
                .await;
            assert!(!format!("{result:?}").contains(MARKER));
            assert!(matches!(
                (double, result),
                (Double::Normal, Reply::InvalidSelection)
                    | (Double::Locked, Reply::Locked)
                    | (Double::Duplicate, Reply::Ambiguous)
                    | (Double::Invalid, Reply::RevalidationFailed)
            ));
        }
        assert!(
            hub.db(omabot_store::Store::password_manager_links)
                .unwrap()
                .is_empty()
        );
        for href in [
            "http://portal.example",
            "https://sub.portal.example",
            "https://portal.example.otro.test",
            "https://portal.example.",
            "https://pórtal.example",
            "https://portal.example:8443",
            "https://x@portal.example",
        ] {
            assert!(!matches_site(
                &ItemUrl { href: href.into() },
                "portal.example"
            ));
        }
    }
    #[tokio::test]
    async fn shared_accounts_and_partial_results() {
        let hub = Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
        let mut selector = Selector::default();
        for index in 0..2 {
            let Reply::Choices { items, skipped: 0 } =
                selector.dispatch(&hub, select(), &Double::Shared).await
            else {
                panic!()
            };
            assert_eq!(items[0].account_id, C);
            assert_eq!(items[1].account_id, C);
            assert_ne!(items[0].user_id, items[1].user_id);
            assert_eq!(items[0].account_name.as_deref(), Some("Trabajo"));
            assert!(items[1].account_name.is_none());
            assert!(matches!(
                selector
                    .dispatch(&hub, link(&items[index].choice), &Double::Shared)
                    .await,
                Reply::Linked { .. }
            ));
        }
        assert_eq!(
            hub.db(omabot_store::Store::password_manager_links)
                .unwrap()
                .len(),
            2
        );
        let Reply::Choices { items, skipped: 2 } =
            selector.dispatch(&hub, select(), &Double::Titles).await
        else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Portal");
        assert!(matches_site(
            &ItemUrl {
                href: "https://bücher.example".into()
            },
            "xn--bcher-kva.example"
        ));
        assert!(site_key("bücher.example").is_err());
        assert!(site_key("portal.example.").is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn expired_changed_or_busy() {
        let hub = Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
        let mut selector = Selector::default();
        for double in [Double::ChangedTitle, Double::ChangedUrl, Double::Normal] {
            let Reply::Choices { items, .. } =
                selector.dispatch(&hub, select(), &Double::Normal).await
            else {
                panic!()
            };
            if matches!(double, Double::Normal) {
                tokio::time::advance(Duration::from_secs(120)).await;
            }
            assert!(matches!(
                selector
                    .dispatch(&hub, link(&items[0].choice), &double)
                    .await,
                Reply::InvalidSelection
            ));
        }
        assert!(
            hub.db(omabot_store::Store::password_manager_links)
                .unwrap()
                .is_empty()
        );
        let _busy = hub.manager_lock.lock().await;
        let start = Instant::now();
        assert!(matches!(
            selector.dispatch(&hub, select(), &Double::Normal).await,
            Reply::Busy
        ));
        assert_eq!(start.elapsed(), Duration::ZERO);
        drop(_busy);
        assert!(matches!(
            selector
                .dispatch(&hub, select(), &Pending(tokio::sync::Notify::new()))
                .await,
            Reply::Timeout
        ));
        assert_eq!(start.elapsed(), Duration::from_secs(60));
    }

    struct Pending(tokio::sync::Notify);
    impl Runner for Pending {
        async fn run(&self, _: &[&str]) -> Result<Vec<u8>, Reply> {
            self.0.notify_one();
            std::future::pending().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn revalidation_timeout_and_closed_storage_are_distinct() {
        let hub = Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
        let mut selector = Selector::default();
        let Reply::Choices { items, .. } = selector.dispatch(&hub, select(), &Double::Normal).await
        else {
            panic!()
        };
        assert!(matches!(
            selector
                .dispatch(
                    &hub,
                    link(&items[0].choice),
                    &Pending(tokio::sync::Notify::new())
                )
                .await,
            Reply::Timeout
        ));
        let Reply::Choices { items, .. } = selector.dispatch(&hub, select(), &Double::Normal).await
        else {
            panic!()
        };
        hub.close_database().await;
        assert!(matches!(
            selector
                .dispatch(&hub, link(&items[0].choice), &Double::Normal)
                .await,
            Reply::SaveFailed
        ));
    }

    #[tokio::test]
    async fn failed_confirmation_after_insert_keeps_the_write_uncertain() {
        let dir = tempfile::tempdir().unwrap();
        let store = omabot_store::Store::open(dir.path()).unwrap();
        let db = rusqlite::Connection::open(dir.path().join(omabot_store::DB_FILE)).unwrap();
        // El INSERT termina, pero la lectura que confirma el vínculo no puede decodificar la fecha.
        db.execute_batch(
            "CREATE TRIGGER break_confirmation AFTER INSERT ON password_manager_links
             BEGIN
               UPDATE password_manager_links SET created_at_ms = 'ilegible' WHERE id = NEW.id;
             END;",
        )
        .unwrap();
        let hub = Hub::for_tests_owned_with(store, |_| {});
        let mut selector = Selector::default();
        let Reply::Choices { items, .. } = selector.dispatch(&hub, select(), &Double::Normal).await
        else {
            panic!()
        };
        let reply = selector
            .dispatch(&hub, link(&items[0].choice), &Double::Normal)
            .await;
        assert!(matches!(reply, Reply::WriteUnknown));
        let count: i64 = db
            .query_row("SELECT count(*) FROM password_manager_links", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn disconnect_or_cancel_during_link_drops_the_listing() {
        use tokio::io::{AsyncWriteExt, BufReader};
        let hub = Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
        for close in [true, false] {
            let mut selector = Selector::default();
            let Reply::Choices { items, .. } =
                selector.dispatch(&hub, select(), &Double::Normal).await
            else {
                panic!()
            };
            let (mut client, stream) = tokio::io::duplex(128);
            let mut reader = BufReader::new(stream);
            let pending = Pending(tokio::sync::Notify::new());
            let request =
                selector.interruptible(&hub, link(&items[0].choice), &pending, &mut reader);
            let interrupt = async {
                pending.0.notified().await;
                assert!(hub.manager_lock.try_lock().is_err());
                if close {
                    client.shutdown().await.unwrap();
                } else {
                    client
                        .write_all(b"{\"id\":9,\"req\":{\"type\":\"manager_cancel\"}}\n")
                        .await
                        .unwrap();
                }
            };
            let (reply, ()) = tokio::join!(request, interrupt);
            assert!(matches!(
                (close, reply.unwrap()),
                (true, None) | (false, Some(Reply::Cancelled))
            ));
            if !close {
                assert!(!reader.fill_buf().await.unwrap().is_empty());
            }
            assert!(selector.0.is_none());
            assert!(hub.manager_lock.try_lock().is_ok());
            assert!(
                hub.db(omabot_store::Store::password_manager_links)
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[cfg(target_os = "linux")]
    async fn start_fake_list<T>(
        mut spawn: impl FnMut() -> std::io::Result<T>,
    ) -> std::io::Result<(T, usize)> {
        use std::io::ErrorKind::ExecutableFileBusy;

        let mut retries = 0;
        loop {
            match spawn() {
                Err(err) if err.kind() == ExecutableFileBusy && retries < 9 => {
                    retries += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                result => return result.map(|child| (child, retries)),
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(start_paused = true)]
    async fn fake_list_retries_only_busy_starts() {
        use std::io::ErrorKind::{ExecutableFileBusy, PermissionDenied};

        let mut results = [Err(ExecutableFileBusy), Ok(())].into_iter();
        let start = Instant::now();
        let ((), retries) = start_fake_list(|| results.next().unwrap().map_err(Into::into))
            .await
            .unwrap();
        assert_eq!(retries, 1);
        assert_eq!(start.elapsed(), Duration::from_millis(20));

        for (kind, expected, millis) in [(PermissionDenied, 1, 0), (ExecutableFileBusy, 10, 180)] {
            let mut attempts = 0;
            let start = Instant::now();
            let result = start_fake_list::<()>(|| {
                attempts += 1;
                Err(kind.into())
            })
            .await;
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(attempts, expected);
            assert_eq!(start.elapsed(), Duration::from_millis(millis));
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn fake_executable_limits_environment_output_and_group_lifetime() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("fake-list");
        fs::write(
            &executable,
            r#"#!/bin/sh
case "$1" in
  ready) exit 0 ;;
  env) /usr/bin/env | /usr/bin/cut -d= -f1 ;;
  exact) /usr/bin/head -c 4194304 /dev/zero ;;
  overflow) /usr/bin/head -c 4194305 /dev/zero ;;
  fail) echo '[]'; exit 7 ;;
  wait) /usr/bin/sleep 30 & echo "$!" > "$2"; wait ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        // Op traduce varios errores a Unavailable. Comprobar el arranque por separado
        // permite distinguir ETXTBSY sin repetir ninguna operación bajo prueba.
        let mut probe = Command::new(&executable);
        probe.env_clear().arg("ready");
        let (mut child, retries) = start_fake_list(|| probe.spawn())
            .await
            .expect("No arrancó fake-list");
        if retries > 0 {
            eprintln!("fake-list ready: ETXTBSY={retries}");
        }
        let status = child.wait().await.unwrap();
        assert!(status.success(), "Comprobación de fake-list: {status}");
        fn failure(reply: Reply) -> &'static str {
            match reply {
                Reply::Unavailable => "Unavailable",
                Reply::NotInstalled => "NotInstalled",
                _ => "respuesta inesperada",
            }
        }
        fn summary(result: Result<Vec<u8>, Reply>) -> Result<usize, &'static str> {
            result.map(|data| data.len()).map_err(failure)
        }
        let op = Op::fake(&executable);
        let output = op.run(&["env"]).await.map_err(failure).expect("env");
        let names = std::str::from_utf8(&output).unwrap();
        assert!(names.lines().any(|name| name == "PWD"));
        assert!(names.lines().all(|n| matches!(
            n,
            "HOME"
                | "XDG_CONFIG_HOME"
                | "XDG_RUNTIME_DIR"
                | "DBUS_SESSION_BUS_ADDRESS"
                | "PWD"
                | "SHLVL"
                | "_"
        )));
        assert_eq!(summary(op.run(&["exact"]).await), Ok(4 * 1024 * 1024));
        for case in ["overflow", "fail"] {
            assert_eq!(summary(op.run(&[case]).await), Err("Unavailable"), "{case}");
        }
        let pidfile = dir.path().join("child");
        let args = ["wait", pidfile.to_str().unwrap()];
        let pid = {
            let run = op.run(&args);
            tokio::pin!(run);
            let ready = async {
                loop {
                    if let Some(pid) = fs::read_to_string(&pidfile)
                        .ok()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                    {
                        return pid;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let pid = tokio::select! {
                result = &mut run => {
                    panic!("Salida prematura de fake-list en wait: {:?}", summary(result));
                }
                pid = timeout(Duration::from_secs(5), ready) => pid.unwrap(),
            };
            assert!(timeout(Duration::from_millis(50), run).await.is_err());
            pid
        };
        timeout(Duration::from_secs(5), async {
            while let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
                if stat.contains(") Z ") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(target_os = "linux")]
    mod fields {
        use super::{private_reader::*, *};
        use std::{fs, os::unix::fs::PermissionsExt, path::Path};

        struct Fake<'a>(&'a Path);
        impl Runner for Fake<'_> {
            async fn run(&self, args: &[&str]) -> Result<Vec<u8>, Reply> {
                Op::fake(self.0).run(args).await
            }
        }
        impl FieldRunner for Fake<'_> {
            async fn read_into(&self, args: &[&str], out: &mut [u8]) -> Result<usize, ()> {
                let mut cmd = Command::new(self.0);
                cmd.env_clear()
                    .current_dir("/")
                    .args(args)
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .stdout(Stdio::piped());
                let (cmd, execution) = omabot_engines::Execution::prepare(cmd, None, true).await;
                let (mut child, mut group) = execution.spawn(cmd).map_err(|_| ())?;
                let mut pipe = child.stdout.take().ok_or(())?;
                let mut n = 0;
                loop {
                    let count = pipe.read(&mut out[n..]).await.map_err(|_| ())?;
                    if count == 0 {
                        break;
                    }
                    n += count;
                    if n == out.len() {
                        return Err(());
                    }
                }
                if !group.wait(&mut child).await.map_err(|_| ())?.success() {
                    return Err(());
                }
                Ok(n)
            }
        }

        #[tokio::test]
        async fn private_field_is_bound_single_use_and_never_published() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let log = root.join("trace.log");
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_writer(std::sync::Mutex::new(fs::File::create(&log).unwrap()))
                .finish();
            let _guard = tracing::subscriber::set_default(subscriber);
            tracing::info!("inicio_lector");
            let db = omabot_store::Store::open(root).unwrap();
            let profile = format!("{C}:{A}");
            let site = "portal.example";
            let (link, created) = db
                .link_password_manager_item(&profile, B, A, site, "Casa", 1)
                .unwrap();
            assert!(created);
            assert!(
                !db.link_password_manager_item(&profile, B, A, site, "Otra", 1)
                    .unwrap()
                    .1
            );
            let hub = Hub::for_tests_owned_with(db, |_| {});
            let events = hub.events_for_tests();
            let intent = Intent {
                link: &link.id,
                site,
                profile: &profile,
                vault: B,
                item: A,
                version: 7,
            };
            let exe = root.join("fake");
            fs::write(&exe, format!(r#"#!/bin/sh
d=${{0%/*}}
mode=$(/usr/bin/cat "$d/mode")
# Testigo sintético construido en memoria, ausente del fichero.
v=prueba_
v=${{v}}privada
case "$* $(/usr/bin/env)" in *"$v"*) touch "$d/leak"; exit 1;; esac
case "$*" in
  'account list --format=json')
    if [ "$mode" = switched ] && [ -f "$d/read" ]; then
      echo '[{{"account_uuid":"{C}","user_uuid":"{B}"}}]'
      exit 0
    fi
    echo '[{{"account_uuid":"{C}","user_uuid":"{A}"}},{{"account_uuid":"{C}","user_uuid":"{B}"}}]' ;;
  'item list --account {A} --vault {B} --categories Login --format=json --cache=false')
    revision=7
    [ "$mode" = missing ] && revision=null
    [ "$mode" = stale ] && revision=6
    if [ -f "$d/read" ]; then
      [ "$mode" = changed ] && revision=8
      [ "$mode" = lost ] && revision=null
    fi
    echo '[{{"id":"{A}","vault":{{"id":"{B}"}},"category":"LOGIN","title":"Portal","urls":[{{"href":"https://portal.example/"}}],"version":'"$revision"'}}]' ;;
  'read op://{B}/{A}/username --account {A} --no-newline --cache=false'|'read op://{B}/{A}/password --account {A} --no-newline --cache=false')
    case "$mode:$2" in
      user:*/username|password:*/password) ;;
      user:*|password:*) exit 1 ;;
    esac
    touch "$d/read"
    echo "$v" >&2
    /usr/bin/sleep 30 >/dev/null &
    echo "$!" > "$d/pid"
    case "$mode" in
      wait) printf %s "$v"; wait ;;
      fail) printf %s "$v"; exit 7 ;;
      large) /usr/bin/head -c 4097 /dev/zero ;;
      empty) exit 0 ;;
      *) printf %s "$v" ;;
    esac ;;
  *) exit 1 ;;
esac
"#)).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
            let runner = Fake(&exe);
            let marker = "prueba_privada";
            for mode in [
                "user", "password", "changed", "lost", "missing", "stale", "fail", "large",
                "empty", "switched", "wait", "unlinked",
            ] {
                let read = root.join("read");
                let pidfile = root.join("pid");
                for file in [&read, &pidfile] {
                    if file.exists() {
                        fs::remove_file(file).unwrap();
                    }
                }
                fs::write(root.join("mode"), mode).unwrap();
                if mode == "unlinked" {
                    assert!(
                        hub.db(|s| s.unlink_password_manager_item(&link.id))
                            .unwrap()
                    );
                }
                let cancel = async {
                    if mode != "wait" {
                        std::future::pending::<()>().await;
                    }
                    while !fs::read_to_string(&pidfile).is_ok_and(|s| !s.is_empty()) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                };
                let mut called = false;
                let field = if mode == "user" {
                    Field::Username
                } else {
                    Field::Password
                };
                let result = timeout(
                    Duration::from_secs(5),
                    use_login(&hub, &runner, &intent, field, cancel, |bytes| {
                        assert!(bytes == marker.as_bytes());
                        called = true;
                    }),
                )
                .await
                .unwrap();
                assert_eq!(called, matches!(mode, "user" | "password"), "{mode}");
                assert_eq!(result.is_ok(), called);
                assert!(!format!("{result:?}").contains(marker));
                assert_eq!(
                    read.exists(),
                    !matches!(mode, "missing" | "stale" | "unlinked")
                );
                assert!(hub.manager_lock.try_lock().is_ok());
                if read.exists() {
                    let pid = fs::read_to_string(&pidfile)
                        .unwrap()
                        .trim()
                        .parse::<u32>()
                        .unwrap();
                    timeout(Duration::from_secs(3), async {
                        while let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
                            if stat.contains(") Z ") {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    })
                    .await
                    .unwrap();
                }
            }
            let reply = Selector::default()
                .dispatch(&hub, Request::List, &runner)
                .await;
            assert!(!serde_json::to_string(&reply).unwrap().contains(marker));
            assert!(events.is_empty());
            assert!(!root.join("leak").exists());
            assert!(fs::read_to_string(log).unwrap().contains("inicio_lector"));
            assert!(root.join("omabot.sqlite-wal").exists());
            for file in fs::read_dir(root).unwrap() {
                let path = file.unwrap().path();
                if path.is_file() {
                    assert!(
                        !fs::read(path)
                            .unwrap()
                            .windows(marker.len())
                            .any(|w| w == marker.as_bytes())
                    );
                }
            }
        }
    }
}
