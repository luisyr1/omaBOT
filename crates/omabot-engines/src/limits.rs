//! Límites de uso de la suscripción (#39).
//!
//! Claude Code, Codex o Grok con una suscripción pueden agotar su límite de uso («5-hour limit
//! reached ∙ resets 6pm», «You've hit your usage limit… try again in 2 hours»). No es un fallo
//! del trabajo: el daemon espera al reinicio y retoma el turno. Aquí se reconoce ese caso en el
//! texto del error del motor y se calcula, si se puede, la hora del reinicio. Las funciones son
//! puras (reciben la hora actual) para probarlas con textos grabados.

use std::time::{SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use crate::EngineEvent;

/// Milisegundos desde la época Unix.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Frases de un límite de uso de horas o de la cuenta (no de un *rate limit* de segundos).
const MARKERS: &[&str] = &[
    "claude ai usage limit reached",
    "usage limit reached for this account",
    "usage limit reached, resets",
    "account usage limit exceeded",
    "hit your usage limit",
    "hour limit reached",
    "hit your limit · resets",
    "out of extra usage",
    "insufficient_quota",
    "usage_limit_reached",
    "weekly limit reached",
];

// No interpretar un fragmento de otro identificador como código del proveedor.
fn has_marker(lower: &str, markers: &[&str]) -> bool {
    let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_';
    markers.iter().any(|marker| {
        lower.match_indices(marker).any(|(i, _)| {
            !lower[..i].ends_with(identifier) && !lower[i + marker.len()..].starts_with(identifier)
        })
    })
}

/// Señales de un HTTP 400 (petición inválida) en el texto del error de un motor: la CLI de
/// Claude Code (`API Error: 400 {…invalid_request_error…}`), los motores HTTP de omaBOT
/// (`… (HTTP 400)`) y formas habituales de otros clientes.
const HTTP_400: [&str; 6] = [
    "invalid_request_error",
    "api error: 400",
    "http 400",
    "status 400",
    "status code 400",
    "400 bad request",
];

/// Parte fija del aviso de [`first_use_error`] cuando el motor ya no tiene la sesión.
const LOST_SESSION_MARK: &str = "ya no tiene la sesión";

/// ¿Dice el motor que no tiene la sesión que se le pidió retomar?
pub fn lost_session(error: &str) -> bool {
    let error = error.to_lowercase();
    [
        LOST_SESSION_MARK,
        "no conversation found with session id",
        "no rollout found for thread id",
        "thread not found",
        "session not found",
    ]
    .iter()
    .any(|p| error.contains(p))
}

/// ¿Es `text` un rechazo de la petición por su contenido, un HTTP 400 (#338)?
///
/// Con la suscripción de Claude por OAuth, el proveedor ha llegado a rechazar peticiones por
/// una frase concreta del prompt de sistema con un 400 que parece de facturación («You're out
/// of extra usage»). Ese 400 no trae hora de reinicio: esperar no sirve, hay que mirar el
/// prompt (ver `docs/desarrollo.md`). Un texto así no es un límite de uso para
/// [`usage_limit_reset`] salvo que diga cuándo se reinicia.
pub fn prompt_rejected(text: &str) -> bool {
    let lower = text.to_lowercase();
    HTTP_400.iter().any(|m| {
        lower.match_indices(m).any(|(at, _)| {
            // `http 4000` no es un 400: detrás del código no puede venir otra cifra.
            !lower[at + m.len()..].starts_with(|c: char| c.is_ascii_digit())
        })
    })
}

/// ¿Es `text` un límite de uso? Si lo es, devuelve la hora del reinicio en ms desde la época
/// Unix, si el texto la dice (`Some(None)` si no). `now` fija «ahora» y la zona horaria local.
///
/// Un HTTP 400 ([`prompt_rejected`]) sin hora de reinicio **no** es un límite de uso aunque
/// lo parezca («out of extra usage»): es un rechazo de la petición (#338).
pub fn usage_limit_reset(text: &str, now: &ZonedDateTime) -> Option<Option<u64>> {
    let lower = text.to_lowercase();
    if !has_marker(&lower, MARKERS) || excludes_quota(&lower) {
        return None;
    }
    let reset = epoch_suffix(&lower)
        .or_else(|| relative_reset(&lower, now))
        .or_else(|| clock_reset(&lower, now));
    if reset.is_none() && prompt_rejected(&lower) {
        return None;
    }
    Some(reset)
}

/// Fallo del proveedor que no se arregla reintentando en el mismo motor (#40): la cuenta no
/// entra, no paga o se ha quedado sin cuota. Son los errores que dejan pasar el turno al motor
/// de respaldo del bot; un fallo cualquiera (el modelo se equivoca, un fichero no existe…) no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderFailure {
    /// Cuota de la cuenta agotada (sin hora de reinicio conocida).
    Quota,
    /// Credenciales rechazadas: clave inválida, sesión caducada, sin iniciar sesión.
    Auth,
    /// Facturación: sin crédito, pago pendiente.
    Billing,
    /// La CLI del motor ha perdido la sesión (#371): no hay login o ha caducado, y se arregla
    /// volviendo a iniciarla ([`login_command`]).
    SignedOut,
}

impl ProviderFailure {
    /// Motivo en una frase, para «… porque claude <motivo>».
    pub fn reason(self) -> &'static str {
        match self {
            Self::Quota => "se quedó sin cuota",
            Self::Auth => "rechazó la cuenta (error de autenticación)",
            Self::Billing => "tiene un problema de facturación o de crédito",
            Self::SignedOut => "ha perdido la sesión (hay que volver a iniciarla)",
        }
    }
}

/// Señales de que la CLI de un motor ha perdido la sesión (#371), en minúsculas: Claude Code
/// («Not logged in · Please run /login», «OAuth token has expired»), Codex («Please log in»,
/// el token que ya no se puede renovar), Grok y los agentes ACP (`-32000 Authentication
/// required`).
const SIGNED_OUT: [&str; 18] = [
    "not logged in",
    "please run /login",
    "oauth token has expired",
    "oauth session expired",
    "token has been revoked",
    "please log in",
    "please login",
    "please sign in",
    "login required",
    "not signed in",
    "not authenticated",
    "sign in again",
    "log in again",
    "logged out",
    "could not be refreshed",
    "refresh_token_reused",
    "authentication required",
    // Los diagnósticos seguros de first_use_error deben seguir clasificándose como
    // sesión perdida cuando el daemon decide si puede reconciliar y reintentar.
    "no tiene una sesión iniciada",
];

/// ¿Dice `text` (el error de una CLI) que el motor ha perdido la sesión (#371)?
pub fn signed_out(text: &str) -> bool {
    if prompt_rejected(text) {
        return false;
    }
    let lower = text.to_lowercase();
    SIGNED_OUT.iter().any(|m| lower.contains(m))
}

/// Orden para volver a iniciar la sesión de la CLI de `engine` (#371), si se sabe.
pub fn login_command(engine: &str) -> Option<&'static str> {
    match engine {
        crate::ENGINE_CLAUDE => Some("claude auth login"),
        crate::ENGINE_CODEX | crate::ENGINE_CODEX_APP => Some("codex login"),
        crate::ENGINE_GROK => Some("grok login"),
        crate::ENGINE_HERMES => Some("hermes login"),
        crate::ENGINE_OPENCODE => Some("opencode auth login"),
        _ => None,
    }
}

/// Sustituye los errores de primer uso de una CLI por una instrucción segura y accionable.
/// No copia la salida del proveedor: puede contener credenciales o rutas privadas.
pub(crate) fn first_use_error(engine: &str, text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let nombre = match engine {
        crate::ENGINE_CLAUDE => "Claude Code",
        crate::ENGINE_CODEX | crate::ENGINE_CODEX_APP => "Codex",
        crate::ENGINE_GROK => "Grok",
        crate::ENGINE_HERMES => "Hermes",
        crate::ENGINE_OPENCODE => "opencode",
        _ => "el motor",
    };
    if lost_session(text) {
        // De la salida solo se copia el id: con él, el daemon olvida esa sesión y abre otra.
        let id = text
            .split(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
            .find_map(|t| uuid::Uuid::parse_str(t).ok())
            .map(|id| format!(" {id}"))
            .unwrap_or_default();
        return Some(format!(
            "{nombre} {LOST_SESSION_MARK}{id}. Vuelve a intentarlo."
        ));
    }
    if signed_out(text) {
        return Some(match login_command(engine) {
            Some(command) => format!(
                "{nombre} no tiene una sesión iniciada o ha caducado. Inicia sesión con `{command}` y vuelve a intentarlo."
            ),
            None => format!(
                "{nombre} requiere autenticación. Inicia sesión en su CLI y vuelve a intentarlo."
            ),
        });
    }
    if lower.contains("invalid api key")
        || lower.contains("invalid_api_key")
        || lower.contains("incorrect api key")
        || lower.contains("authentication_error")
        || lower.contains("http 401")
        || lower.contains("401 unauthorized")
    {
        return Some(format!(
            "{nombre} rechazó las credenciales. Comprueba la clave API configurada y actualízala en los ajustes del motor; no la compartas en mensajes."
        ));
    }
    if lower.contains("insufficient_quota")
        || lower.contains("quota exceeded")
        || lower.contains("exceeded your current quota")
        || lower.contains("you've hit your usage limit")
        || lower.contains("you have hit your usage limit")
        || lower.contains("usage limit reached")
    {
        return Some(format!(
            "Se agotó la cuota de {nombre}. Revisa el uso y la facturación de la cuenta o espera a que se restablezca el límite."
        ));
    }
    if lower.contains("timed out") || lower.contains("timeout") || lower.contains("time out") {
        return Some(format!(
            "Se agotó el tiempo de espera al conectar con {nombre}. Comprueba la conexión y vuelve a intentarlo."
        ));
    }
    None
}

/// Señales de credenciales rechazadas en el error de un motor.
const AUTH: [&str; 14] = [
    "authentication_error",
    "authentication failed",
    "invalid api key",
    "invalid_api_key",
    "incorrect api key",
    "invalid x-api-key",
    "api error: 401",
    "http 401",
    "status 401",
    "401 unauthorized",
    "not logged in",
    "please run /login",
    "oauth token has expired",
    "token has been revoked",
];

/// Señales de facturación.
const BILLING: [&str; 8] = [
    "credit balance is too low",
    "insufficient credits",
    "insufficient_credits",
    "billing_error",
    "payment required",
    "http 402",
    "status 402",
    "api error: 402",
];

// Tanto los errores de CLI como los cuerpos de API pueden mezclar una cuota
// con un rechazo de acceso o un límite transitorio. La contradicción prevalece.
pub(crate) fn excludes_quota(lower: &str) -> bool {
    // También «status code: 403», JSON y variantes con puntuación. Un código
    // ambiguo impide el relevo, pero no coincide dentro de una fecha Unix.
    if lower
        .split(|c: char| !c.is_ascii_digit())
        .any(|n| matches!(n, "401" | "402" | "403"))
    {
        return true;
    }
    if AUTH
        .iter()
        .chain(&SIGNED_OUT)
        .chain(&BILLING)
        .any(|m| lower.contains(m))
    {
        return true;
    }
    let words = lower.replace(['_', '-'], " ");
    [
        "permission denied",
        "access denied",
        "forbidden",
        "unauthorized",
        "unauthenticated",
        "rate limit",
        "ratelimit",
        "concurrency limit",
        "context limit",
        "context window",
        "too many requests",
        "per minute",
        "per second",
        "requests/min",
        "tokens/min",
        "throttl",
        "billing hard limit",
    ]
    .iter()
    .any(|s| words.contains(s))
        || (words.contains("second") && (words.contains("retry") || words.contains("try again")))
}

/// «RESOURCE_EXHAUSTED» o «quota exceeded» por sí solos también pueden
/// referirse a peticiones por minuto. Se exige una señal de la cuenta.
const QUOTA: [&str; 3] = [
    "exceeded your current quota",
    "account quota exceeded",
    "quota exceeded for this account",
];

/// Señales de que el motor no llegó al proveedor por la red (sin conexión, DNS, rechazo de la
/// conexión). En minúsculas.
const NETWORK: [&str; 18] = [
    "could not resolve host",
    "temporary failure in name resolution",
    "name or service not known",
    "failed to lookup address",
    "dns error",
    "getaddrinfo",
    "enotfound",
    "eai_again",
    "network is unreachable",
    "enetunreach",
    "no route to host",
    "ehostunreach",
    "connection refused",
    "econnrefused",
    "failed to connect",
    "unable to connect",
    "error sending request",
    "fetch failed",
];

/// ¿Es `text` el error de un motor que no llegó al proveedor porque no hay red (#351)? Sirve
/// para reintentar una rutina que despierta sin conexión en vez de darla por fallida.
pub fn network_failure(text: &str) -> bool {
    let lower = text.to_lowercase();
    NETWORK.iter().any(|m| lower.contains(m))
}

/// ¿Es `text` un fallo del proveedor de los que pasan al motor de respaldo (#40)?
///
/// Un rechazo de la petición por su contenido ([`prompt_rejected`], un HTTP 400) **nunca** lo
/// es: otro motor no lo arreglaría y se gastaría su cuota en lo mismo. Los límites de uso con
/// reinicio llegan aparte, con [`EngineEvent::UsageLimited`].
pub fn provider_failure(text: &str) -> Option<ProviderFailure> {
    if prompt_rejected(text) {
        return None;
    }
    let lower = text.to_lowercase();
    let has = |markers: &[&str]| markers.iter().any(|m| lower.contains(m));
    if has(&BILLING) {
        Some(ProviderFailure::Billing)
    } else if has(&SIGNED_OUT) {
        Some(ProviderFailure::SignedOut)
    } else if has(&AUTH) {
        Some(ProviderFailure::Auth)
    } else if excludes_quota(&lower) {
        None
    } else if has_marker(&lower, &QUOTA) || has_marker(&lower, MARKERS) {
        Some(ProviderFailure::Quota)
    } else {
        None
    }
}

/// Señales de que la conexión que falló es la del motor con su proveedor, y no la de una
/// herramienta que el motor cita en su error (Docker, una base de datos…).
const PROVIDER_CALL: [&str; 5] = [
    "error sending request",
    "api error: connection error",
    "unable to connect to api",
    "unable to connect to anthropic",
    "stream disconnected before completion",
];

/// Servicios que no son la IA: un error que los nombra no se atribuye a ella.
const OTHER_SERVICES: [&str; 14] = [
    "docker",
    "podman",
    "github",
    "gitlab",
    "gitea",
    "git",
    "ssh",
    "npm",
    "registry",
    "postgres",
    "postgresql",
    "mysql",
    "redis",
    "crates.io",
];

/// Explica en llano un fallo del motor que se reconoce: qué ha pasado y qué hacer (#1668). Quien
/// lo enseña debe dejar `text` a mano; si no se reconoce o hay duda, `None`, y se enseña `text`
/// tal cual. Más estricto que [`provider_failure`] y [`network_failure`], que deciden reintentos.
pub fn plain_explanation(text: &str, now: &ZonedDateTime) -> Option<String> {
    let lower = text.to_lowercase();
    if has_marker(&lower, &OTHER_SERVICES) {
        return None;
    }
    if let Some(Some(reset)) = usage_limit_reset(text, now) {
        let at = i64::try_from(reset)
            .ok()
            .and_then(|ms| Timestamp::from_millisecond(ms).ok())
            .map(|t| t.to_zoned_datetime(now.time_zone().clone()));
        let when = match at {
            Some(at) if at.date() == now.date() => at.strftime(" a las %H:%M").to_string(),
            Some(at) => at.strftime(" el %d/%m a las %H:%M").to_string(),
            None => String::new(),
        };
        return Some(format!(
            "se ha llegado al límite de uso de la IA. Se reinicia{when}: espera hasta entonces."
        ));
    }
    let fixed = match provider_failure(text) {
        Some(ProviderFailure::Quota) => {
            "se ha agotado lo que tu cuenta de IA te deja usar. Mira tu plan en la web del \
             proveedor o elige otro motor para el bot."
        }
        Some(ProviderFailure::Billing) => {
            "tu cuenta de IA no tiene saldo o tiene un pago pendiente. Revísalo en la web del \
             proveedor."
        }
        Some(ProviderFailure::Auth) => {
            "la IA no ha aceptado la clave o la sesión. Revísala en Ajustes, en «Motores»."
        }
        Some(ProviderFailure::SignedOut) => {
            "la sesión con la IA no está iniciada o ha caducado. Vuelve a iniciarla."
        }
        None if network_failure(text) && PROVIDER_CALL.iter().any(|m| lower.contains(m)) => {
            "no se ha podido conectar con la IA. Revisa tu conexión a internet o, si el modelo \
             está en este equipo, que esté en marcha."
        }
        None => return None,
    };
    Some(fixed.into())
}

/// Clase de fallo que se reconoce en `text`, como una frase fija sin nada de `text`. La frase
/// se clasifica igual que él, así que quien solo ve el error (el daemon) decide lo mismo.
pub(crate) fn failure_class(text: &str) -> Option<&'static str> {
    if usage_limit_reset(text, &ZonedDateTime::now()).is_some() {
        return Some("usage limit reached for this account");
    }
    if prompt_rejected(text) {
        return Some("petición no válida (HTTP 400)");
    }
    match provider_failure(text) {
        Some(ProviderFailure::Billing) => Some("payment required"),
        Some(ProviderFailure::SignedOut) => Some("authentication required"),
        Some(ProviderFailure::Auth) => Some("authentication failed"),
        Some(ProviderFailure::Quota) => Some("exceeded your current quota"),
        None => network_failure(text).then_some("network is unreachable"),
    }
}

/// Eventos con los que termina un turno fallido con `message`: un
/// [`EngineEvent::UsageLimited`] delante si es un límite de uso, y el error.
pub(crate) fn error_events(message: String) -> Vec<EngineEvent> {
    let mut out = Vec::with_capacity(2);
    if let Some(resets_at_ms) = usage_limit_reset(&message, &ZonedDateTime::now()) {
        out.push(EngineEvent::UsageLimited {
            resets_at_ms,
            detail: message.chars().take(300).collect(),
        });
    }
    out.push(EngineEvent::Error(message));
    out
}

/// Añade las señales de cuota antes de reemplazar el texto crudo por un diagnóstico seguro.
pub(crate) fn first_use_events(engine: &str, message: String) -> Vec<EngineEvent> {
    let diagnostic = first_use_error(engine, &message);
    let mut events = Vec::with_capacity(2);
    if let Some(resets_at_ms) = usage_limit_reset(&message, &ZonedDateTime::now()) {
        events.push(EngineEvent::UsageLimited {
            resets_at_ms,
            detail: diagnostic
                .clone()
                .unwrap_or_else(|| "Se agotó el límite de uso del motor.".into()),
        });
    }
    events.push(EngineEvent::Error(diagnostic.unwrap_or_else(|| {
        format!(
            "El motor {engine} devolvió un error. Revisa su configuración y vuelve a intentarlo."
        )
    })));
    events
}

/// `Claude AI usage limit reached|1733335200`: segundos Unix tras la barra.
fn epoch_suffix(text: &str) -> Option<u64> {
    let (_, rest) = text.rsplit_once('|')?;
    let digits: String = rest
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let secs: u64 = digits.parse().ok().filter(|s| *s > 1_000_000_000)?;
    secs.checked_mul(1000)
}

/// `try again in 2 days 3 hours 4 minutes` (o `in 1h 30m`).
fn relative_reset(text: &str, now: &ZonedDateTime) -> Option<u64> {
    let start = text
        .find("try again in ")
        .map(|i| i + "try again in ".len())?;
    let mut total: u64 = 0;
    let mut found = false;
    let mut words = text[start..]
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty() && *w != "and")
        .peekable();
    while let Some(word) = words.next() {
        let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
        let Ok(n) = digits.parse::<u64>() else { break };
        let mut unit = word[digits.len()..].to_owned();
        if unit.is_empty() {
            unit = words.next().unwrap_or_default().to_owned();
        }
        let unit = unit.trim_end_matches(['.', ';']);
        let secs = match unit {
            "d" | "day" | "days" => 86_400,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            _ => break,
        };
        total = total.saturating_add(n.saturating_mul(secs));
        found = true;
    }
    found.then(|| ms_of(now.timestamp()).saturating_add(total.saturating_mul(1000)))
}

/// `resets 6pm`, `resets 6:30 pm (Europe/Madrid)`, `reset at 18:00`, `try again at 6:05 PM`:
/// la próxima vez que el reloj de esa zona (o de la local) marque esa hora.
fn clock_reset(text: &str, now: &ZonedDateTime) -> Option<u64> {
    let start = ["resets at ", "reset at ", "resets ", "try again at "]
        .iter()
        .find_map(|k| text.find(k).map(|i| i + k.len()))?;
    let rest = text[start..].trim_start();
    let hour_digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let mut hour: i8 = hour_digits.parse().ok()?;
    let mut rest = &rest[hour_digits.len()..];
    let mut minute: i8 = 0;
    if let Some(after) = rest.strip_prefix(':') {
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        minute = digits.parse().ok()?;
        rest = &after[digits.len()..];
    }
    let rest = rest.trim_start();
    if let Some(after) = rest
        .strip_prefix("pm")
        .or_else(|| rest.strip_prefix("p.m."))
    {
        hour = if hour == 12 { 12 } else { hour + 12 };
        rest_tz(after, now, hour, minute)
    } else if let Some(after) = rest
        .strip_prefix("am")
        .or_else(|| rest.strip_prefix("a.m."))
    {
        hour = if hour == 12 { 0 } else { hour };
        rest_tz(after, now, hour, minute)
    } else if hour_digits.len() <= 2 && text[start..].contains(':') {
        rest_tz(rest, now, hour, minute)
    } else {
        None
    }
}

/// Próxima hora `hour:minute` en la zona entre paréntesis (si la hay y se conoce) o la de `now`.
fn rest_tz(rest: &str, now: &ZonedDateTime, hour: i8, minute: i8) -> Option<u64> {
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let zone = rest
        .trim_start()
        .strip_prefix('(')
        .and_then(|r| r.split_once(')'))
        .map(|(name, _)| name.trim())
        .and_then(|name| {
            // La zona va en minúsculas: se busca sin distinguir mayúsculas.
            TimeZone::get(name).ok().or_else(|| {
                let titled = name
                    .split('/')
                    .map(|part| {
                        let mut chars = part.chars();
                        chars.next().map_or_else(String::new, |c| {
                            c.to_uppercase().collect::<String>() + chars.as_str()
                        })
                    })
                    .collect::<Vec<_>>()
                    .join("/");
                TimeZone::get(&titled).ok()
            })
        })
        .unwrap_or_else(|| now.time_zone().clone());
    let local = now.with_time_zone(zone);
    let today = local
        .with()
        .hour(hour)
        .minute(minute)
        .second(0)
        .subsec_nanosecond(0)
        .build()
        .ok()?;
    let at = if today.timestamp() > local.timestamp() {
        today
    } else {
        today.tomorrow().ok()?
    };
    Some(ms_of(at.timestamp()))
}

fn ms_of(t: Timestamp) -> u64 {
    u64::try_from(t.as_millisecond()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_failures_are_explained_and_the_rest_are_not() {
        let now: jiff::ZonedDateTime = "2026-12-22T22:50:00[UTC]".parse().unwrap();
        for (text, start) in [
            (
                "You exceeded your current quota, please check your plan",
                "se ha agotado",
            ),
            (
                "API Error: 401 authentication_error",
                "la IA no ha aceptado",
            ),
            ("Your credit balance is too low", "tu cuenta de IA no tiene"),
            ("Not logged in · Please run /login", "la sesión con la IA"),
            (
                "error sending request: Could not resolve host: x",
                "no se ha podido conectar",
            ),
            (
                "Claude AI usage limit reached|1798066500",
                "se ha llegado al límite de uso de la IA. Se reinicia el 23/12 a las 22:55:",
            ),
        ] {
            let said = super::plain_explanation(text, &now).unwrap_or_else(|| panic!("{text}"));
            assert!(said.starts_with(start), "{said}");
        }
        for text in [
            "panicked at src/main.rs",
            "API Error: 400 invalid",
            "",
            // No es la IA, o no se sabe.
            "falló la herramienta docker: failed to connect to the docker API at unix:///run/docker.sock",
            "connect ECONNREFUSED 127.0.0.1:5432",
            "git fetch: Could not resolve host: forja.invalid",
            "npm ERR! 401 Unauthorized - please log in",
        ] {
            assert_eq!(super::plain_explanation(text, &now), None, "{text}");
        }
    }

    #[test]
    fn network_failures_are_recognized() {
        for e in [
            "curl: (6) Could not resolve host: api.ejemplo.invalid",
            "API Error: Connection error. (fetch failed)",
            "error sending request for url (https://ejemplo.invalid/v1): dns error",
            "connect ECONNREFUSED 127.0.0.1:443",
            "getaddrinfo EAI_AGAIN ejemplo.invalid",
            "Network is unreachable (os error 101)",
        ] {
            assert!(network_failure(e), "{e}");
        }
        for e in [
            "fallo simulado del motor falso",
            "You exceeded your current quota",
            "error: no existe",
        ] {
            assert!(!network_failure(e), "{e}");
        }
    }

    #[test]
    fn signed_out_is_recognised_with_the_command_to_log_in_again() {
        for text in [
            "claude terminó sin resultado (exit status: 1): Not logged in · Please run /login",
            "OAuth token has expired. Please obtain a new token or refresh your existing token.",
            "OAuth session expired and could not be refreshed",
            "Error: You are not logged in. Please log in with `codex login`.",
            "Your access token could not be refreshed because your refresh token was already used",
            "ACP -32000: Authentication required",
        ] {
            assert!(signed_out(text), "{text}");
            assert_eq!(
                provider_failure(text),
                Some(ProviderFailure::SignedOut),
                "{text}"
            );
        }
        for text in [
            "HTTP 401 Unauthorized: invalid_api_key",
            "Credit balance is too low",
            "fallo simulado del motor falso",
            "API Error: 400 {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"not logged in\"}}",
        ] {
            assert!(!signed_out(text), "{text}");
        }
        assert_eq!(login_command("claude"), Some("claude auth login"));
        assert_eq!(login_command("codex-app"), Some("codex login"));
        assert_eq!(login_command("ollama"), None);
    }

    #[test]
    fn provider_failures_are_classified_and_400_is_never_one() {
        use ProviderFailure::*;
        for (text, kind) in [
            (
                "API Error: 401 {\"type\":\"error\",\"error\":{\"type\":\"authentication_error\"}}",
                Auth,
            ),
            ("Invalid API key · Please run /login", SignedOut),
            ("HTTP 401 Unauthorized: invalid_api_key", Auth),
            ("Not logged in · Please run /login", SignedOut),
            ("Credit balance is too low", Billing),
            ("HTTP 402 Payment Required", Billing),
            (
                "You exceeded your current quota, please check your plan",
                Quota,
            ),
            ("insufficient_quota", Quota),
        ] {
            assert_eq!(provider_failure(text), Some(kind), "{text}");
        }
        for text in [
            "fallo simulado del motor falso",
            "el motor terminó sin respuesta",
            "error: no such file or directory",
            // El 400 de «uso extra» es un rechazo del prompt (#338), no un fallo de la cuenta.
            "API Error: 400 {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"You're out of extra usage.\"}}",
            "HTTP 400: invalid api key format in the request body",
        ] {
            assert_eq!(provider_failure(text), None, "{text}");
        }
    }

    use super::*;

    /// 2026-12-04 10:00 en Madrid (09:00 UTC).
    fn now() -> ZonedDateTime {
        "2026-12-04T10:00:00+01:00[Europe/Madrid]".parse().unwrap()
    }

    fn at(s: &str) -> u64 {
        ms_of(s.parse::<ZonedDateTime>().unwrap().timestamp())
    }

    #[test]
    fn ambiguous_limits_never_trigger_quota_handoff() {
        for error in [
            "HTTP 401 unauthorized: usage limit reached",
            "HTTP 403 forbidden: insufficient_quota",
            "Permission denied: quota exceeded",
            "rate limit reached",
            "context limit reached",
            "HTTP 402 payment required: quota exceeded",
            "HTTP 429 RESOURCE_EXHAUSTED: too many requests per minute, retry in 2 seconds",
            "status code 403: quota exceeded",
            "status code 401: quota exceeded",
            "status code 401: insufficient_quota",
            "status code: 403: exceeded your current quota",
            r#"{"status":402,"error":"usage_limit_reached"}"#,
            "RESOURCE_EXHAUSTED",
            "resource has been exhausted",
            "quota exceeded",
            "HTTP 429: usage limit reached per minute",
            "HTTP 429: usage limit reached",
            "HTTP 429: insufficient_quota, requests per minute",
            "not_insufficient_quota",
            "context window: usage_limit_reached",
            "too_many_requests: exceeded your current quota",
            "Rate-limit: insufficient_quota",
            "Usage limit reached. Retry in 2 seconds",
        ] {
            assert_eq!(usage_limit_reset(error, &now()), None, "{error}");
            assert_ne!(
                provider_failure(error),
                Some(ProviderFailure::Quota),
                "{error}"
            );
        }
    }

    #[test]
    fn not_a_usage_limit() {
        for text in [
            "claude: error_max_turns",
            "Authentication required",
            "stream disconnected before completion",
            "la API limitó temporalmente las peticiones (HTTP 429)",
        ] {
            assert_eq!(usage_limit_reset(text, &now()), None, "{text}");
        }
    }

    #[test]
    fn claude_epoch_suffix() {
        assert_eq!(
            usage_limit_reset("Claude AI usage limit reached|1796403600", &now()),
            Some(Some(1_796_403_600_000))
        );
    }

    #[test]
    fn claude_clock_with_and_without_zone() {
        assert_eq!(
            usage_limit_reset("5-hour limit reached ∙ resets 6pm", &now()),
            Some(Some(at("2026-12-04T18:00:00+01:00[Europe/Madrid]")))
        );
        // Una hora ya pasada hoy es la de mañana; la zona del texto manda.
        assert_eq!(
            usage_limit_reset(
                "You've hit your limit · resets 3:30am (America/New_York)",
                &now()
            ),
            Some(Some(at("2026-12-05T03:30:00-05:00[America/New_York]")))
        );
        assert_eq!(
            usage_limit_reset("Weekly limit reached · resets 12pm", &now()),
            Some(Some(at("2026-12-04T12:00:00+01:00[Europe/Madrid]")))
        );
    }

    #[test]
    fn codex_relative_and_unknown() {
        assert_eq!(
            usage_limit_reset(
                "You've hit your usage limit. Upgrade to Pro or try again in 2 hours 5 minutes.",
                &now()
            ),
            Some(Some(at("2026-12-04T12:05:00+01:00[Europe/Madrid]")))
        );
        assert_eq!(
            usage_limit_reset("You've hit your usage limit. Try again in 1d 2h.", &now()),
            Some(Some(at("2026-12-05T12:00:00+01:00[Europe/Madrid]")))
        );
        assert_eq!(
            usage_limit_reset("You've hit your usage limit. Try again at 6:05 PM.", &now()),
            Some(Some(at("2026-12-04T18:05:00+01:00[Europe/Madrid]")))
        );
        assert_eq!(
            usage_limit_reset("Usage limit reached for this account", &now()),
            Some(None)
        );
    }

    /// #338: el 400 de «uso extra» que provocaba una frase del prompt con la suscripción de
    /// Claude (visto en Hermes Agent) no es un límite de uso: no trae reinicio.
    #[test]
    fn extra_usage_400_without_reset_is_a_prompt_rejection() {
        let claude = concat!(
            "API Error: 400 {\"type\":\"error\",\"error\":{\"type\":",
            "\"invalid_request_error\",\"message\":\"You're out of extra usage. ",
            "Add more at claude.ai/settings/usage and keep going.\"}}"
        );
        assert!(prompt_rejected(claude));
        assert_eq!(usage_limit_reset(claude, &now()), None);
        assert_eq!(
            error_events(claude.into()),
            [EngineEvent::Error(claude.into())]
        );
        // El 400 de un motor HTTP de omaBOT, también.
        assert!(prompt_rejected("la API rechazó la petición (HTTP 400)"));
        // Con hora de reinicio sigue siendo un límite de uso, aunque venga con un 400.
        assert_eq!(
            usage_limit_reset("API Error: 400 out of extra usage · resets 6pm", &now()),
            Some(Some(at("2026-12-04T18:00:00+01:00[Europe/Madrid]")))
        );
        // Sin 400, «out of extra usage» sigue siendo un límite (sin hora conocida).
        assert_eq!(
            usage_limit_reset("You're out of extra usage", &now()),
            Some(None)
        );
        for text in [
            "Claude AI usage limit reached|1796403600",
            "la API limitó temporalmente las peticiones (HTTP 429)",
            "claude terminó sin resultado (exit status: 1)",
            "HTTP 4000 bytes",
        ] {
            assert!(!prompt_rejected(text), "{text}");
        }
    }

    #[test]
    fn error_events_put_the_limit_first() {
        let evs = error_events("Claude AI usage limit reached|1796403600".into());
        assert!(matches!(
            evs.as_slice(),
            [
                EngineEvent::UsageLimited {
                    resets_at_ms: Some(1_796_403_600_000),
                    ..
                },
                EngineEvent::Error(_)
            ]
        ));
        assert_eq!(
            error_events("otro fallo".into()),
            [EngineEvent::Error("otro fallo".into())]
        );
    }

    #[test]
    fn first_use_diagnostics_are_actionable_and_do_not_echo_provider_text() {
        let cases = [
            (
                crate::ENGINE_CLAUDE,
                "Not logged in; please run /login. token=sk-ficticia",
                "claude auth login",
            ),
            (
                crate::ENGINE_CODEX,
                "invalid_api_key sk-ficticia",
                "clave API",
            ),
            (crate::ENGINE_GROK, "You've hit your usage limit", "cuota"),
            (crate::ENGINE_CODEX, "request timed out", "tiempo de espera"),
        ];
        for (engine, raw, expected) in cases {
            let message = first_use_error(engine, raw).expect("diagnóstico esperado");
            assert!(message.contains(expected), "{message}");
            assert!(!message.contains("sk-ficticia"), "{message}");
        }
        assert_eq!(
            first_use_error(crate::ENGINE_GROK, "fallo desconocido"),
            None
        );
    }

    #[test]
    fn safe_spanish_signed_out_diagnostic_keeps_retry_classification() {
        let error = first_use_error(
            crate::ENGINE_CLAUDE,
            "OAuth session expired and could not be refreshed",
        )
        .expect("diagnóstico de sesión");
        assert!(signed_out(&error));
        assert_eq!(provider_failure(&error), Some(ProviderFailure::SignedOut));
    }

    #[test]
    fn first_use_limit_events_do_not_expose_provider_tokens() {
        let token = "sk-token-sintetico";
        let events = first_use_events(
            crate::ENGINE_CLAUDE,
            format!("Claude AI usage limit reached|1796403600 api_key={token}"),
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, EngineEvent::UsageLimited { .. }))
        );
        for event in events {
            let rendered = format!("{event:?}");
            assert!(!rendered.contains(token), "{rendered}");
        }
    }

    #[test]
    fn first_use_unclassified_limit_events_do_not_expose_provider_tokens() {
        let token = "sk-token-sintetico";
        let events = first_use_events(
            crate::ENGINE_CLAUDE,
            format!("account usage limit exceeded api_key={token}"),
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, EngineEvent::UsageLimited { .. }))
        );
        for event in events {
            let rendered = format!("{event:?}");
            assert!(!rendered.contains(token), "{rendered}");
        }
    }
}
