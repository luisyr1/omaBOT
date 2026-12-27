//! OAuth de Google para una app de escritorio: código de autorización con PKCE (RFC 8252 y 7636).
//! Los secretos viajan en el cuerpo, nunca en la dirección, y ningún error lleva lo recibido.

use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use omabot_proto::SecretString;
use omabot_proto::google::{GoogleKey, GoogleProblem as Problem};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::time::Instant;

use super::Endpoints;

const CALENDAR_SCOPES: [&str; 2] = [
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
    "https://www.googleapis.com/auth/calendar.events.readonly",
];
/// Las respuestas de OAuth son pequeñas.
const MAX_REPLY: usize = 64 * 1024;

/// Lo que solo sabe quien empezó el recorrido.
pub(super) struct Proof {
    state: String,
    verifier: String,
}

impl Proof {
    pub(super) fn new() -> Result<Self, getrandom::Error> {
        let random = || {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map(|()| URL_SAFE_NO_PAD.encode(bytes))
        };
        Ok(Self {
            state: random()?,
            verifier: random()?,
        })
    }

    /// Lo único que la puerta necesita saber.
    pub(super) fn checker(&self) -> Checker {
        Checker(self.state.clone())
    }

    fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier))
    }
}

pub(super) struct Checker(String);

impl Checker {
    pub(super) fn is_state(&self, value: &str) -> bool {
        self.0.as_bytes().ct_eq(value.as_bytes()).into()
    }
}

/// La llave sin los espacios que arrastra copiar y pegar, si tiene su forma.
pub(super) fn clean_key(key: GoogleKey) -> Option<GoogleKey> {
    let client_id = key.client_id.trim();
    let secret = key.client_secret.expose().trim();
    let name = client_id.strip_suffix(".apps.googleusercontent.com")?;
    let id = !name.is_empty()
        && client_id.len() <= 200
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let secret_ok =
        (8..=200).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic());
    (id && secret_ok).then(|| GoogleKey {
        client_id: client_id.to_owned(),
        client_secret: SecretString::new(secret),
    })
}

/// Número del proyecto de Google al que pertenece la llave: lo que va antes del primer guion.
pub(super) fn project_of(client_id: &str) -> String {
    let number = client_id.split('-').next().unwrap_or_default();
    let real = number.len() >= 4 && number.bytes().all(|b| b.is_ascii_digit());
    if real { number.into() } else { String::new() }
}

pub(super) fn consent_url(
    base: &str,
    client_id: &str,
    address: &str,
    proof: &Proof,
) -> Option<String> {
    let mut url = reqwest::Url::parse(base).ok()?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", address)
        .append_pair("response_type", "code")
        .append_pair(
            "scope",
            &format!("openid email {}", CALENDAR_SCOPES.join(" ")),
        )
        .append_pair("code_challenge", &proof.challenge())
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &proof.state)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "select_account consent");
    Some(url.into())
}

/// Permiso recién dado. Sin `Debug`.
pub(super) struct Grant {
    pub(super) account: String,
    pub(super) scopes: String,
    pub(super) refresh: SecretString,
    pub(super) access: SecretString,
    pub(super) until: Instant,
}

impl Grant {
    /// En la pantalla de Google cada permiso es una casilla que se puede quitar.
    pub(super) fn has_scopes(&self) -> bool {
        CALENDAR_SCOPES
            .iter()
            .all(|wanted| self.scopes.split_whitespace().any(|given| given == *wanted))
    }
}

pub(super) struct Renewed {
    pub(super) access: SecretString,
    pub(super) until: Instant,
    pub(super) refresh: Option<SecretString>,
}

#[derive(Deserialize)]
struct RenewedReply {
    access_token: SecretString,
    expires_in: u64,
    refresh_token: Option<SecretString>,
}

#[derive(Deserialize)]
struct Claims {
    aud: String,
    iss: String,
    email: String,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

/// Motivo de un código de error de OAuth, venga en la redirección o en la respuesta.
pub(super) fn problem_of(error: &str) -> Problem {
    match error {
        "access_denied" => Problem::Cancelled,
        "invalid_client" | "unauthorized_client" | "deleted_client" | "redirect_uri_mismatch" => {
            Problem::BadKey
        }
        "client_user_mismatch" => Problem::WrongAccount,
        "admin_policy_enforced" | "org_internal" | "access_not_configured" => Problem::Blocked,
        _ => Problem::Unavailable,
    }
}

pub(super) fn network_problem(error: &reqwest::Error) -> Problem {
    if error.is_connect() || error.is_timeout() {
        Problem::Offline
    } else {
        Problem::Unavailable
    }
}

/// El cuerpo, con un tope: un servidor que no acaba no llena la memoria.
pub(super) async fn body(mut reply: reqwest::Response, max: usize) -> Result<Vec<u8>, Problem> {
    let mut data = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|e| network_problem(&e))? {
        if data.len() + chunk.len() > max {
            return Err(Problem::Unavailable);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

/// `Err(Ok(código))` es un rechazo de Google con su código de error.
async fn post<const N: usize>(
    http: &reqwest::Client,
    url: &str,
    form: [(&str, &str); N],
) -> Result<Vec<u8>, Result<String, Problem>> {
    let reply = http
        .post(url)
        .form(form.as_slice())
        .send()
        .await
        .map_err(|e| Err(network_problem(&e)))?;
    let status = reply.status();
    if status.as_u16() == 429 {
        return Err(Err(Problem::RateLimited));
    }
    let data = body(reply, MAX_REPLY).await.map_err(Err)?;
    if status.is_success() {
        return Ok(data);
    }
    Err(if status.is_client_error() {
        serde_json::from_slice::<Refusal>(&data)
            .map(|refusal| refusal.error)
            .map_err(|_| Problem::Unavailable)
    } else {
        Err(Problem::Unavailable)
    })
}

/// Hasta un minuto antes de caducar.
fn until(expires_in: u64) -> Instant {
    Instant::now() + Duration::from_secs(expires_in.min(24 * 3600).saturating_sub(60))
}

pub(super) async fn exchange(
    http: &reqwest::Client,
    endpoints: &Endpoints,
    key: &GoogleKey,
    code: &SecretString,
    proof: &Proof,
    address: &str,
) -> Result<Grant, Problem> {
    let data = post(
        http,
        &endpoints.token,
        [
            ("grant_type", "authorization_code"),
            ("client_id", &key.client_id),
            ("client_secret", key.client_secret.expose()),
            ("code", code.expose()),
            ("code_verifier", &proof.verifier),
            ("redirect_uri", address),
        ],
    )
    .await
    .map_err(|refused| match refused {
        // Código usado, caducado o de otro recorrido: no ha llegado ningún permiso.
        Ok(error) if error == "invalid_grant" => Problem::TimedOut,
        Ok(error) => problem_of(&error),
        Err(problem) => problem,
    })?;
    let grant = grant_of(&data, &key.client_id);
    if let Err(Some(orphan)) = &grant {
        // Google dio permiso y no se va a guardar: se retira.
        let _ = revoke(http, endpoints, orphan).await;
    }
    grant.map_err(|_| Problem::Unavailable)
}

/// Lee la respuesta del canje. Si le falta algo, devuelve el permiso que sí traía, para retirarlo.
fn grant_of(data: &[u8], client_id: &str) -> Result<Grant, Option<SecretString>> {
    let reply: serde_json::Value = serde_json::from_slice(data).map_err(|_| None)?;
    let text = |name: &str| reply[name].as_str().filter(|value| !value.is_empty());
    let refresh = text("refresh_token").map(SecretString::new);
    let access = text("access_token").map(SecretString::new);
    let whole = || {
        Some(Grant {
            account: account_of(text("id_token")?, client_id)?,
            scopes: text("scope").unwrap_or_default().to_owned(),
            until: until(reply["expires_in"].as_u64()?),
            refresh: refresh.clone()?,
            access: access.clone()?,
        })
    };
    whole().ok_or_else(|| refresh.clone().or_else(|| access.clone()))
}

/// La dirección de la cuenta. La ficha llega de Google por TLS en el propio canje, así que su firma
/// no añade nada (OpenID Connect Core, 3.1.3.7); sí se mira que sea para esta llave.
fn account_of(token: &str, client_id: &str) -> Option<String> {
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let claims: Claims = serde_json::from_slice(&payload).ok()?;
    let issuer = matches!(
        claims.iss.as_str(),
        "https://accounts.google.com" | "accounts.google.com"
    );
    let email = claims.email.len() <= 254
        && claims.email.contains('@')
        && !claims
            .email
            .chars()
            .any(|c| c.is_control() || c.is_whitespace());
    (issuer && claims.aud == client_id && email).then_some(claims.email)
}

pub(super) async fn renew(
    http: &reqwest::Client,
    endpoints: &Endpoints,
    client_id: &str,
    client_secret: &SecretString,
    refresh: &SecretString,
) -> Result<Renewed, Problem> {
    let data = post(
        http,
        &endpoints.token,
        [
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("client_secret", client_secret.expose()),
            ("refresh_token", refresh.expose()),
        ],
    )
    .await
    .map_err(|refused| match refused {
        Ok(error) if error == "invalid_grant" => Problem::NeedsReconnect,
        Ok(error) => problem_of(&error),
        Err(problem) => problem,
    })?;
    let reply: RenewedReply = serde_json::from_slice(&data).map_err(|_| Problem::Unavailable)?;
    Ok(Renewed {
        until: until(reply.expires_in),
        access: reply.access_token,
        refresh: reply.refresh_token,
    })
}

/// Un permiso que Google ya no conoce cuenta como retirado.
pub(super) async fn revoke(
    http: &reqwest::Client,
    endpoints: &Endpoints,
    refresh: &SecretString,
) -> Result<(), Problem> {
    match post(http, &endpoints.revoke, [("token", refresh.expose())]).await {
        Ok(_) => Ok(()),
        Err(Ok(error)) if error == "invalid_token" => Ok(()),
        Err(Ok(_)) => Err(Problem::Unavailable),
        Err(Err(problem)) => Err(problem),
    }
}
