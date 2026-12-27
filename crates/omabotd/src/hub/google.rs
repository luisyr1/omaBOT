//! Conectar Google y leer la agenda de hoy (#1654), solo para la pantalla de la persona.
//!
//! Nada de esto pasa por `Request`, eventos, línea de tiempo ni herramientas: el único acceso es
//! el canal privado de la aplicación instalada (`server::PrivateClient`). Los fallos son motivos
//! cerrados ([`GoogleProblem`]); un texto de Google no sale de aquí ni se registra.
//!
//! La llave y el permiso forman una sola entrada del llavero, así que se guardan y se borran a la
//! vez. El token de acceso solo vive en memoria.

mod agenda;
mod api;
mod door;
mod oauth;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use omabot_proto::google::{
    AGENDA_SECONDS, DISCONNECT_SECONDS, GoogleKey, GoogleProblem as Problem, GoogleReply as Reply,
    GoogleRequest as Request,
};
use omabot_proto::{KeyringStatus, ReceiptActor, SecretString, now_ms};
use omabot_store::{AccountConnection as Connection, ConnectionState};
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use uuid::Uuid;

use super::{Hub, lock, receipts::ReceiptDraft};
use crate::secrets;

const PROVIDER: &str = "google";
/// Lo que se espera a la persona en el navegador.
const PATIENCE: Duration = Duration::from_secs(300);
/// Como mucho lo que dura una espera de la aplicación antes de volver a preguntar.
const WAIT: Duration = Duration::from_secs(20);

/// Direcciones de Google. En un binario instalado son constantes: ni configuración ni variables
/// las cambian. Solo las pruebas de este módulo ponen otras.
#[derive(Clone)]
struct Endpoints {
    consent: String,
    token: String,
    revoke: String,
    calendar: String,
}

impl Endpoints {
    fn google() -> Self {
        Self {
            consent: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revoke: "https://oauth2.googleapis.com/revoke".into(),
            calendar: "https://www.googleapis.com/calendar/v3".into(),
        }
    }
}

/// Un recorrido abierto. Al soltarlo se cierra la puerta local.
struct Run {
    id: Uuid,
    auth_url: String,
    until: Instant,
    _stop: oneshot::Sender<()>,
}

#[derive(Default)]
struct Slot {
    run: Option<Run>,
    failed: Option<Failure>,
}

impl Slot {
    fn is(&self, id: Uuid) -> bool {
        self.run.as_ref().is_some_and(|run| run.id == id)
    }
}

/// Token de acceso vigente. Nunca se escribe.
struct Access {
    credential_ref: String,
    token: SecretString,
    until: Instant,
}

pub(super) struct Runtime {
    slot: Mutex<Slot>,
    changed: watch::Sender<()>,
    /// También ordena lo que cambia la cuenta: guardar, renovar y desconectar.
    access: tokio::sync::Mutex<Option<Access>>,
    http: std::sync::OnceLock<reqwest::Client>,
    #[cfg(test)]
    fake: std::sync::OnceLock<Endpoints>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            slot: Mutex::default(),
            changed: watch::Sender::new(()),
            access: tokio::sync::Mutex::default(),
            http: std::sync::OnceLock::new(),
            #[cfg(test)]
            fake: std::sync::OnceLock::new(),
        }
    }
}

impl Runtime {
    fn endpoints(&self) -> Endpoints {
        #[cfg(test)]
        if let Some(fake) = self.fake.get() {
            return fake.clone();
        }
        Endpoints::google()
    }

    /// Sin seguir redirecciones: un token no sale hacia otro servidor.
    fn http(&self) -> Result<&reqwest::Client, Failure> {
        if let Some(client) = self.http.get() {
            return Ok(client);
        }
        let builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20));
        #[cfg(not(test))]
        let builder = builder.https_only(true);
        #[cfg(test)]
        let builder = builder.https_only(self.fake.get().is_none()).no_proxy();
        let client = builder.build().map_err(|_| Problem::Local)?;
        Ok(self.http.get_or_init(|| client))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Failure {
    problem: Problem,
    keyring: Option<KeyringStatus>,
}

impl From<Problem> for Failure {
    fn from(problem: Problem) -> Self {
        Self {
            problem,
            keyring: None,
        }
    }
}

impl From<super::Failure> for Failure {
    /// Del texto solo se aprovecha el motivo del llavero, si lo es.
    fn from((code, message): super::Failure) -> Self {
        let keyring = secrets::failure_status(code, &message);
        Self {
            problem: keyring.map_or(Problem::Local, |_| Problem::Keyring),
            keyring,
        }
    }
}

impl From<Failure> for Reply {
    fn from(failure: Failure) -> Self {
        Reply::Failed {
            problem: failure.problem,
            keyring: failure.keyring,
        }
    }
}

/// Lo que se guarda en el llavero, en una sola entrada. Sin `Debug`.
#[derive(Serialize, Deserialize, Clone)]
struct Credential {
    client_id: String,
    client_secret: SecretString,
    refresh_token: SecretString,
}

impl Hub {
    pub(crate) async fn google(&self, request: Request) -> Reply {
        let result = match request {
            Request::Status => self.google_state(),
            Request::Connect { key } => self.google_connect(key).await,
            Request::Wait => self.google_wait().await,
            Request::Cancel => {
                *lock(&self.google.slot) = Slot::default();
                self.google.changed.send_replace(());
                self.google_state()
            }
            Request::Confirm { account } => self.google_confirm(&account),
            Request::Agenda => {
                self.google_within(AGENDA_SECONDS, Problem::Unavailable, |hub| async move {
                    let agenda = hub.google_agenda().await?;
                    Ok(Reply::Agenda { agenda })
                })
                .await
            }
            Request::Disconnect => {
                self.google_within(DISCONNECT_SECONDS, Problem::Unfinished, |hub| async move {
                    hub.google_disconnect().await
                })
                .await
            }
        };
        result.unwrap_or_else(Reply::from)
    }

    /// Contesta antes de `seconds`. La operación va en su propia tarea y no se corta a medias: una
    /// renovación o un borrado llegan a su fin aunque ya no se espere.
    async fn google_within<F>(
        &self,
        seconds: u64,
        late: Problem,
        work: impl FnOnce(Arc<Hub>) -> F,
    ) -> Result<Reply, Failure>
    where
        F: Future<Output = Result<Reply, Failure>> + Send + 'static,
    {
        let task = tokio::spawn(work(self.arc()?));
        match tokio::time::timeout(Duration::from_secs(seconds), task).await {
            Ok(done) => done.unwrap_or_else(|_| Err(Problem::Local.into())),
            Err(_) => Err(late.into()),
        }
    }

    /// Cierra el recorrido abierto al apagar.
    pub(crate) fn stop_google(&self) {
        *lock(&self.google.slot) = Slot::default();
    }

    fn google_connection(&self) -> Result<Option<Connection>, Failure> {
        self.db(|s| s.connection(PROVIDER))
            .map_err(|_| Problem::Local.into())
    }

    fn google_state(&self) -> Result<Reply, Failure> {
        {
            let slot = lock(&self.google.slot);
            if let Some(run) = &slot.run {
                return Ok(Reply::Waiting {
                    auth_url: run.auth_url.clone(),
                    seconds_left: (run.until - Instant::now()).as_secs(),
                });
            }
            if let Some(failed) = slot.failed {
                return Err(failed);
            }
        }
        Ok(match self.google_connection()? {
            None => Reply::Disconnected,
            Some(connection) => Reply::Connected {
                needs_reconnect: connection.state != ConnectionState::Active,
                needs_key: connection.state == ConnectionState::NeedsKey,
                unconfirmed: !connection.confirmed,
                project: connection.project,
                account: connection.account,
            },
        })
    }

    /// Vale solo para la cuenta que la persona ha visto, no para la que haya ahora.
    fn google_confirm(&self, account: &str) -> Result<Reply, Failure> {
        self.db(|s| s.confirm_connection(PROVIDER, account, now_ms()))
            .map_err(|_| Problem::Local)?;
        self.google_state()
    }

    /// La cuenta, si la persona ya ha dicho que es suya.
    fn google_confirmed(&self) -> Result<Connection, Failure> {
        let connection = self.google_connection()?.ok_or(Problem::NotConnected)?;
        if !connection.confirmed {
            return Err(Problem::Unconfirmed.into());
        }
        Ok(connection)
    }

    async fn google_wait(&self) -> Result<Reply, Failure> {
        let mut changed = self.google.changed.subscribe();
        if lock(&self.google.slot).run.is_some() {
            let _ = tokio::time::timeout(WAIT, changed.changed()).await;
        }
        self.google_state()
    }

    // ── Conectar ──

    async fn google_connect(&self, key: Option<GoogleKey>) -> Result<Reply, Failure> {
        if self.is_draining() {
            return Err(Problem::Local.into());
        }
        let saved = self.google_connection()?;
        // Antes de mandar a nadie a Google: sin llavero no habría dónde guardar el permiso.
        self.google_open_keyring().await?;
        let key = match (key, &saved) {
            (Some(_), Some(saved)) if saved.state == ConnectionState::Active => {
                return Err(Problem::AlreadyConnected.into());
            }
            (Some(key), _) => oauth::clean_key(key).ok_or(Problem::InvalidKey)?,
            (None, None) => return Err(Problem::NotConnected.into()),
            // Con la llave que Google ya no reconoce, el navegador no volvería nunca.
            (None, Some(saved)) if saved.state == ConnectionState::NeedsKey => {
                return Err(Problem::InvalidKey.into());
            }
            (None, Some(saved)) => {
                let credential = self.google_credential(&saved.credential_ref).await?;
                let credential = credential.ok_or(Problem::InvalidKey)?;
                GoogleKey {
                    client_id: credential.client_id,
                    client_secret: credential.client_secret,
                }
            }
        };
        self.timeline.remember_secret(key.client_secret.expose());
        let door = door::Door::open().await.map_err(|_| Problem::Local)?;
        let proof = oauth::Proof::new().map_err(|_| Problem::Local)?;
        let auth_url = oauth::consent_url(
            &self.google.endpoints().consent,
            &key.client_id,
            &door.address(),
            &proof,
        )
        .ok_or(Problem::Local)?;
        let (stop, stopped) = oneshot::channel();
        let id = Uuid::now_v7();
        let until = Instant::now() + PATIENCE;
        *lock(&self.google.slot) = Slot {
            run: Some(Run {
                id,
                auth_url,
                until,
                _stop: stop,
            }),
            failed: None,
        };
        self.google.changed.send_replace(());
        let hub = Arc::downgrade(&self.arc()?);
        tokio::spawn(journey(hub, id, key, proof, door, until, stopped));
        self.google_state()
    }

    /// Canjea el código y guarda la cuenta. Si algo falla o la persona lo dejó, no queda nada.
    async fn google_finish(
        &self,
        id: Uuid,
        key: GoogleKey,
        code: SecretString,
        proof: &oauth::Proof,
        address: &str,
    ) -> Result<(), Failure> {
        let endpoints = self.google.endpoints();
        let http = self.google.http()?;
        let grant = oauth::exchange(http, &endpoints, &key, &code, proof, address).await?;
        for secret in [&grant.refresh, &grant.access] {
            self.timeline.remember_secret(secret.expose());
        }
        let refresh = grant.refresh.clone();
        let kept = if grant.has_scopes() {
            self.google_keep(id, key, grant).await
        } else {
            Err(Problem::ScopeMissing.into())
        };
        if kept.is_err() {
            // Un permiso que no se guarda tampoco se deja vivo en Google.
            let _ = oauth::revoke(http, &endpoints, &refresh).await;
        }
        kept
    }

    async fn google_keep(
        &self,
        id: Uuid,
        key: GoogleKey,
        grant: oauth::Grant,
    ) -> Result<(), Failure> {
        let mut access = self.google.access.lock().await;
        let project = oauth::project_of(&key.client_id);
        let reference = self
            .google_stage(&Credential {
                client_id: key.client_id,
                client_secret: key.client_secret,
                refresh_token: grant.refresh.clone(),
            })
            .await?;
        let saved = {
            // Comprobar que sigue siendo el recorrido en marcha y escribir es un solo paso.
            let mut slot = lock(&self.google.slot);
            if slot.is(id) {
                self.google_replace(&reference, &grant, project)
                    .inspect(|_| {
                        *slot = Slot::default();
                    })
            } else {
                Err(Problem::Cancelled.into())
            }
        };
        match saved {
            Ok(old) => {
                *access = Some(Access {
                    credential_ref: reference,
                    until: grant.until,
                    token: grant.access,
                });
                drop(access);
                self.google.changed.send_replace(());
                if let Some(old) = old {
                    self.google_forget(old).await;
                }
                Ok(())
            }
            Err(error) => {
                self.google_forget(reference).await;
                Err(error)
            }
        }
    }

    /// Escribe la fila y devuelve la credencial a la que sustituye.
    fn google_replace(
        &self,
        reference: &str,
        grant: &oauth::Grant,
        project: String,
    ) -> Result<Option<String>, Failure> {
        let old = self.google_connection()?;
        let now = now_ms();
        // Otra cuenta es otra conexión: nada de lo que se ate a la anterior vale para ella.
        let same = old.as_ref().filter(|old| old.account == grant.account);
        let connection = Connection {
            id: same.map_or_else(|| Uuid::now_v7().to_string(), |old| old.id.clone()),
            account: grant.account.clone(),
            scopes: grant.scopes.clone(),
            credential_ref: reference.to_owned(),
            state: ConnectionState::Active,
            project,
            confirmed: same.is_some_and(|old| old.confirmed),
            created_at_ms: same.map_or(now, |old| old.created_at_ms),
        };
        self.db(|s| s.put_connection(PROVIDER, &connection, now))
            .map_err(|_| Problem::Local)?;
        Ok(old.map(|old| old.credential_ref))
    }

    // ── Llavero ──

    /// Comprueba que hay llavero y, si está bloqueado, pide a la persona que lo abra.
    async fn google_open_keyring(&self) -> Result<(), Failure> {
        let keyring = secrets::probe(self.config.secrets).await;
        if matches!(
            keyring,
            KeyringStatus::NoProvider | KeyringStatus::NoDbus | KeyringStatus::NoCollection
        ) {
            return Err(Failure {
                problem: Problem::Keyring,
                keyring: Some(keyring),
            });
        }
        Ok(self.with_secrets(|s| s.unlock()).await?)
    }

    async fn google_credential(&self, reference: &str) -> Result<Option<Credential>, Failure> {
        let value = self.read_secret(Some(reference.to_owned())).await?;
        let credential: Option<Credential> =
            value.and_then(|value| serde_json::from_str(&value).ok());
        if let Some(credential) = &credential {
            self.timeline
                .remember_secret(credential.client_secret.expose());
            self.timeline
                .remember_secret(credential.refresh_token.expose());
        }
        Ok(credential)
    }

    async fn google_stage(&self, credential: &Credential) -> Result<String, Failure> {
        let value = serde_json::to_string(credential).map_err(|_| Problem::Local)?;
        let reference = secrets::new_reference();
        let stored = reference.clone();
        self.with_secrets(move |s| s.stage(&stored, "Cuenta de Google conectada a omaBOT", &value))
            .await?;
        Ok(reference)
    }

    async fn google_forget(&self, reference: String) -> bool {
        self.with_secrets(move |s| s.delete(&reference))
            .await
            .is_ok()
    }

    // ── Usar ──

    /// Un token válido ahora. `stale` es el que Google acaba de rechazar. Varias lecturas a la vez
    /// hacen una sola renovación.
    async fn google_token(&self, stale: Option<&SecretString>) -> Result<SecretString, Failure> {
        let mut access = self.google.access.lock().await;
        // La fila se lee con el cerrojo: puede haberse desconectado mientras se esperaba.
        let connection = self.google_connection()?.ok_or(Problem::NotConnected)?;
        if connection.state != ConnectionState::Active {
            return Err(Problem::NeedsReconnect.into());
        }
        if let Some(now) = access.as_ref()
            && now.credential_ref == connection.credential_ref
            && now.until > Instant::now()
            && stale != Some(&now.token)
        {
            return Ok(now.token.clone());
        }
        *access = None;
        let mut reference = connection.credential_ref;
        let Some(mut credential) = self.google_credential(&reference).await? else {
            // El llavero contesta y no la tiene: alguien la borró. No hay nada que renovar.
            self.google_expired(&reference, ConnectionState::NeedsKey);
            return Err(Problem::NeedsReconnect.into());
        };
        let renewed = oauth::renew(
            self.google.http()?,
            &self.google.endpoints(),
            &credential.client_id,
            &credential.client_secret,
            &credential.refresh_token,
        )
        .await;
        let renewed = match renewed {
            Ok(renewed) => renewed,
            Err(Problem::BadKey) => {
                self.google_expired(&reference, ConnectionState::NeedsKey);
                return Err(Problem::NeedsReconnect.into());
            }
            Err(Problem::NeedsReconnect) => {
                self.google_expired(&reference, ConnectionState::NeedsReconnect);
                return Err(Problem::NeedsReconnect.into());
            }
            Err(problem) => return Err(problem.into()),
        };
        self.timeline.remember_secret(renewed.access.expose());
        if let Some(refresh) = renewed.refresh
            && refresh != credential.refresh_token
        {
            self.timeline.remember_secret(refresh.expose());
            credential.refresh_token = refresh;
            let next = self.google_stage(&credential).await?;
            let swapped = self
                .db(|s| s.swap_connection_credential(&reference, &next, now_ms()))
                .unwrap_or(false);
            if !swapped {
                self.google_forget(next).await;
                return Err(Problem::Local.into());
            }
            self.google_forget(std::mem::replace(&mut reference, next))
                .await;
        }
        *access = Some(Access {
            credential_ref: reference,
            token: renewed.access.clone(),
            until: renewed.until,
        });
        Ok(renewed.access)
    }

    fn google_expired(&self, reference: &str, state: ConnectionState) {
        if self
            .db(|s| s.set_connection_state(reference, state, now_ms()))
            .is_err()
        {
            tracing::warn!("no se pudo apuntar que hay que volver a conectar Google");
        }
    }

    // ── Desconectar ──

    async fn google_disconnect(&self) -> Result<Reply, Failure> {
        *lock(&self.google.slot) = Slot::default();
        self.google.changed.send_replace(());
        let mut access = self.google.access.lock().await;
        let Some(connection) = self.google_connection()? else {
            return Err(Problem::NotConnected.into());
        };
        // Con el llavero cerrado no se puede retirar ni borrar: se deja todo como está.
        self.google_open_keyring().await?;
        let credential = self.google_credential(&connection.credential_ref).await?;
        *access = None;
        let revoked = match credential {
            Some(credential) => oauth::revoke(
                self.google.http()?,
                &self.google.endpoints(),
                &credential.refresh_token,
            )
            .await
            .is_ok(),
            None => false,
        };
        let reference = connection.credential_ref.clone();
        // Si el llavero falla aquí, la fila se queda para poder repetirlo.
        self.with_secrets(move |s| s.delete(&reference)).await?;
        self.db(|s| s.delete_connection(&connection.id))
            .map_err(|_| Problem::Local)?;
        drop(access);
        self.google_receipt("google_desconectar", "completada")
            .await;
        Ok(Reply::Removed { revoked })
    }

    async fn google_receipt(&self, operation: &'static str, outcome: &'static str) {
        self.persist_receipt(
            ReceiptDraft::new("conexion", outcome)
                .operation(operation)
                .actor(ReceiptActor::Client),
        )
        .await;
    }
}

/// El recorrido, desde que se abre la puerta hasta que se guarda la cuenta o se deja.
async fn journey(
    hub: Weak<Hub>,
    id: Uuid,
    key: GoogleKey,
    proof: oauth::Proof,
    mut door: door::Door,
    until: Instant,
    stopped: oneshot::Receiver<()>,
) {
    let address = door.address();
    let answer = tokio::select! {
        answer = door.answer(&proof) => Some(answer),
        () = tokio::time::sleep_until(until) => None,
        // Cancelar, empezar otro o apagar: nadie espera ya este resultado.
        _ = stopped => return,
    };
    // Desde aquí el puerto ya no escucha: solo se contesta a quien trajo la respuesta.
    let visitor = door.close();
    let (result, page) = match answer {
        None => (Err(Problem::TimedOut.into()), None),
        Some(door::Answer { code, page }) => {
            let Some(hub) = hub.upgrade() else { return };
            let result = match code {
                Ok(code) => hub.google_finish(id, key, code, &proof, &address).await,
                Err(problem) => Err(problem.into()),
            };
            (result, Some(page))
        }
    };
    if let Some(page) = page {
        let _ = page.send(result.is_ok());
    }
    if let Some(hub) = hub.upgrade() {
        if let Err(failure) = result {
            let mut slot = lock(&hub.google.slot);
            if slot.is(id) {
                *slot = Slot {
                    run: None,
                    failed: Some(failure),
                };
            }
            drop(slot);
            hub.google.changed.send_replace(());
            tracing::info!(motivo = ?failure.problem, "no se ha conectado Google");
        }
        let outcome = if result.is_ok() {
            "completada"
        } else {
            "fallida"
        };
        hub.google_receipt("google_conectar", outcome).await;
    }
    visitor.leave().await;
}
