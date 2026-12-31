//! Caducidad de las preguntas y concesiones «permitir para esta sesión» (#210).
//!
//! - **Caducidad.** Cada pregunta de `ask_human` caduca: el bot puede pedir un plazo
//!   (`expires_in_s`) y, si no, vale el de [`ENV_QUESTION_EXPIRY_S`] (una hora por defecto),
//!   con un tope de [`MAX_EXPIRY`]. Al caducar se resuelve sola con su respuesta segura
//!   (`on_expiry`: denegar o «no», nunca un «sí»), pasa a `expired` y se emite
//!   `question_expired`. Si el `ask_human` sigue esperando, recibe `expired`; si no, al bot
//!   le llega un mensaje y se lanza su turno, como con las respuestas tardías.
//! - **Concesiones.** Una pregunta con `approval` (acción y alcance) admite «permitir para
//!   esta sesión» salvo que [`grant_forbidden`] lo impida (fusionar, forzar un push, secretos…).
//!   La concesión vive en memoria, durante `ttl_s` o hasta que se reinicia el daemon, y da por
//!   aprobadas las siguientes preguntas del mismo bot con la misma acción y alcance. La
//!   persona las ve y las revoca desde la app (`list_grants`, `revoke_grant`).
//!
//! - **Permisos del motor (#70).** Lo que Claude Code pide por `--permission-prompt-tool`
//!   llega a `approval_prompt` (ver `tools/engine_approval.rs`) y se pregunta aquí como una
//!   aprobación con acción `tool:<herramienta>`. Ajustes: [`ENV_ENGINE_APPROVALS`] (encendido
//!   por defecto), [`ENV_ENGINE_APPROVAL_S`] (plazo; al caducar, se deniega) y
//!   [`ENV_COORDINATOR_APPROVES`] (también se le avisa al bot principal, que puede responder
//!   con `approval_answer`; gana la primera respuesta).
//!
//! Las funciones que dependen de la hora reciben `now_ms`, para probarlas con un reloj
//! simulado.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{
    Approval, Author, BotId, ErrorCode, Event, Grant, GrantId, GrantRequest, Question, QuestionId,
    QuestionState, Reply, Task, TaskGrantOffer, TaskId, TaskState, now_ms,
};
use omabot_store::approval_stats::{ApprovalOpening, ApprovalResolver};
use uuid::Uuid;

use super::{After, Failure, Hub, TurnId, WorktreeIdentity, bad, lock, not_found};

/// Variable con el plazo por defecto de las preguntas, en segundos.
pub(crate) const ENV_QUESTION_EXPIRY_S: &str = "OMABOT_QUESTION_EXPIRY_S";
/// Variable que apaga el puente de permisos del motor (`0`, `off`, `false`, `no`).
pub(crate) const ENV_ENGINE_APPROVALS: &str = "OMABOT_ENGINE_APPROVALS";
/// Variable con el plazo de las peticiones de permiso del motor, en segundos.
pub(crate) const ENV_ENGINE_APPROVAL_S: &str = "OMABOT_ENGINE_APPROVAL_S";
/// Variable que deja al Coordinador (el bot principal) responder a las peticiones de permiso
/// del motor de los demás bots (`1`, `on`, `true`, `yes`).
pub(crate) const ENV_COORDINATOR_APPROVES: &str = "OMABOT_COORDINATOR_APPROVES";
/// Plazo por defecto de una petición de permiso del motor: el motor está parado esperando.
pub(crate) const DEFAULT_ENGINE_EXPIRY: Duration = Duration::from_secs(600);
/// Plazo por defecto de una pregunta.
pub(crate) const DEFAULT_EXPIRY: Duration = Duration::from_secs(3600);
/// Tope del plazo de una pregunta (también del que fija la variable).
pub(crate) const MAX_EXPIRY: Duration = Duration::from_secs(7 * 24 * 3600);
/// Tope de la duración de una concesión con plazo.
pub(crate) const MAX_GRANT_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const TASK_GRANT_TTL: Duration = Duration::from_secs(8 * 60 * 60);
const TASK_GRANT_TTL_MS: i64 = TASK_GRANT_TTL.as_millis() as i64;
/// Cada cuánto se buscan preguntas caducadas.
const SWEEP_EVERY: Duration = Duration::from_secs(15);
/// Largo máximo de la acción y del alcance de una aprobación.
const MAX_ACTION: usize = 80;
const MAX_SCOPE: usize = 300;
/// Respuesta segura cuando la pregunta no da otra.
pub(crate) const SAFE_NO: &str = "No";

/// Opciones de una pregunta además del texto (ver `Hub::ask_human`).
#[derive(Debug, Clone, Default)]
pub(crate) struct AskOptions {
    /// Plazo pedido; sin él, el por defecto. Siempre con el tope [`MAX_EXPIRY`].
    pub expires_in: Option<Duration>,
    /// Respuesta al caducar. Sin ella, la primera opción que sea una negativa o «No».
    pub on_expiry: Option<String>,
    /// Qué aprueba, si es una aprobación repetible (admite «permitir para esta sesión»).
    pub approval: Option<Approval>,
    /// Apertura original del puente y confirmación de que la pregunta quedó registrada.
    pub measurement: Option<(
        ApprovalOpening,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    )>,
    /// Bot al que además se le avisa de la pregunta con un mensaje de sistema que lanza su
    /// turno (el Coordinador, en las peticiones de permiso del motor de otro bot).
    pub announce_to: Option<(omabot_proto::Bot, String)>,
    /// El aviso de `announce_to` no lanza turno (quien lo recibe ya espera a este bot).
    pub announce_quiet: bool,
    /// A quién va la pregunta (la persona o el Coordinador, #310).
    pub audience: omabot_proto::QuestionAudience,
    /// Ni «permitir para esta sesión» ni «siempre»: la pide una regla `ask` (#69), que se
    /// pregunta cada vez.
    pub no_grant: bool,
    /// Turno de la credencial MCP. Sin él solo se admiten las concesiones existentes.
    pub authenticated_turn: Option<TurnId>,
    /// Si se suelta la espera sin respuesta (el agente retiró la petición o acabó su turno),
    /// la pregunta caduca: nadie puede aprobarla después.
    pub withdrawable: bool,
    /// Origen de la pregunta para la bandeja cuando no se deduce de ella (p. ej.
    /// `worktree_setup`, que es una aprobación sin `approval`).
    pub source: Option<&'static str>,
    /// Quien pregunta ya tiene el turno en pausa y recuperará él la plaza al acabar. Si pasa
    /// `false`, `ask_human` intentaría ceder otra vez la plaza y podría quedarse esperando.
    pub seat_held: bool,
    /// Petición de secreto (`secret_request`, #340): la pregunta se responde con
    /// `provide_secret` y nunca admite concesiones.
    pub secret: Option<omabot_proto::SecretAsk>,
    /// Origen del turno (#342) para la tarjeta. Sin él, el del turno en curso del bot.
    pub origin: Option<omabot_proto::TurnOrigin>,
    /// Explicación de una petición de permiso del motor (#341) para la tarjeta.
    pub explain: Option<omabot_proto::ApprovalExplain>,
    pub describe_command: bool,
    /// Pregunta rica (#380): selección múltiple, pasos o formulario. Su `prompt` lo pone el
    /// daemon (la pregunta del bot); nunca con `approval`, `secret` ni opciones sueltas.
    pub form: Option<omabot_proto::QuestionForm>,
}

/// Cómo termina un `ask_human`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AskOutcome {
    /// La persona ha respondido.
    Answered(String),
    /// Ha caducado y se ha resuelto con la respuesta segura.
    Expired(String),
    /// Una concesión la ha aprobado sin preguntar.
    Granted {
        answer: String,
        grant: GrantId,
        task_id: Option<TaskId>,
    },
    /// Se ha agotado la espera de la llamada pero la pregunta sigue viva.
    Pending,
}

/// Plazo por defecto y concesiones vivas.
pub(crate) struct ApprovalSettings {
    default_expiry: Mutex<Duration>,
    grants: Mutex<Vec<ActiveGrant>>,
    task_offers: Mutex<HashMap<QuestionId, TaskOffer>>,
    /// Puente de permisos del motor encendido.
    engine_bridge: AtomicBool,
    /// Plazo de las peticiones de permiso del motor.
    engine_expiry: Mutex<Duration>,
    /// El Coordinador también puede responderlas.
    coordinator_approves: AtomicBool,
}

#[derive(Clone)]
struct TaskOffer {
    task_id: TaskId,
    turn_id: TurnId,
    until: i64,
    approval: Approval,
}

struct ActiveGrant {
    grant: Grant,
    task_deadline: Option<Instant>,
    worktree_identity: Option<WorktreeIdentity>,
}

impl ActiveGrant {
    fn is_live(&self, now: i64) -> bool {
        self.grant.expires_at_ms.is_none_or(|at| at > now)
            && self.task_deadline.is_none_or(|at| at > Instant::now())
    }

    fn replace(grants: &mut Vec<Self>, grant: Grant, worktree_identity: Option<WorktreeIdentity>) {
        grants.retain(|g| {
            !(g.grant.task_id == grant.task_id
                && g.grant.bot_id == grant.bot_id
                && g.grant.approval == grant.approval)
        });
        let task_deadline = grant.task_id.map(|_| Instant::now() + TASK_GRANT_TTL);
        grants.push(Self {
            grant,
            task_deadline,
            worktree_identity,
        });
    }
}

/// Interruptor de una variable: `None` si no está o no se entiende.
fn env_switch(name: &str) -> Option<bool> {
    let v = std::env::var(name).ok()?;
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" | "si" | "sí" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => {
            tracing::warn!("{name}: se esperaba 1 o 0; se usa el valor por defecto");
            None
        }
    }
}

/// Segundos de una variable (de 1 al tope), o el por defecto.
fn env_secs(name: &str, default: Duration) -> Duration {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(|s| Duration::from_secs(s).min(MAX_EXPIRY))
        .unwrap_or(default)
}

impl ApprovalSettings {
    /// Lee [`ENV_QUESTION_EXPIRY_S`] (segundos, de 1 al tope; si no es válida, la por
    /// defecto).
    /// También [`ENV_ENGINE_APPROVALS`], [`ENV_ENGINE_APPROVAL_S`] y
    /// [`ENV_COORDINATOR_APPROVES`].
    pub(crate) fn from_env() -> Self {
        Self {
            default_expiry: Mutex::new(env_secs(ENV_QUESTION_EXPIRY_S, DEFAULT_EXPIRY)),
            grants: Mutex::new(Vec::new()),
            task_offers: Mutex::new(HashMap::new()),
            engine_bridge: AtomicBool::new(env_switch(ENV_ENGINE_APPROVALS).unwrap_or(true)),
            engine_expiry: Mutex::new(env_secs(ENV_ENGINE_APPROVAL_S, DEFAULT_ENGINE_EXPIRY)),
            coordinator_approves: AtomicBool::new(
                env_switch(ENV_COORDINATOR_APPROVES).unwrap_or(false),
            ),
        }
    }
}

// ───────────────────────────── Reglas ─────────────────────────────

/// Palabras en minúsculas (letras y números) de un texto.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// ¿Prohíben las reglas conceder «permitir para esta sesión» a esta aprobación? Devuelve el
/// motivo. Mira la acción, el alcance y el texto de la pregunta, así que «¿Fusiono el PR?»
/// no se puede conceder aunque la acción se llame de otra forma. Nunca se conceden:
///
/// - fusionar (`merge`, «fusionar»): siempre es una decisión humana;
/// - forzar un push o empujar a `main`/`master`;
/// - nada que toque secretos (tokens, contraseñas, credenciales);
/// - reiniciar o desplegar el daemon;
/// - los planes de `plan_issues`: cada plan se confirma.
///
/// Va antes que las reglas de permisos de cada bot (#69): ninguna regla lo permite.
pub(crate) fn grant_forbidden(approval: &Approval, question: &str) -> Option<&'static str> {
    prose_forbidden(&format!(
        "{} {} {question}",
        approval.action, approval.scope
    ))
}

pub(crate) fn prose_forbidden(text: &str) -> Option<&'static str> {
    let ws = words(text);
    let any = |prefixes: &[&str]| ws.iter().any(|w| prefixes.iter().any(|p| w.starts_with(p)));
    let lower = text.to_lowercase();
    if lower.contains("plan_issues") {
        return Some("cada plan de plan_issues se confirma");
    }
    if any(&["merge", "fusion", "fusión", "fusiona"]) {
        return Some("fusionar es siempre una decisión humana");
    }
    if any(&["push", "empuj"]) && any(&["force", "forza", "forzando"]) {
        return Some("forzar un push no se concede");
    }
    if any(&["push", "empuj"]) && ws.iter().any(|w| w == "main" || w == "master") {
        return Some("empujar a la rama principal no se concede");
    }
    if ws.iter().any(|w| secret_word(w)) {
        return Some(SECRET_FORBIDDEN);
    }
    if any(&["daemon", "omabotd"])
        && any(&["reinici", "restart", "despleg", "deploy", "parar", "stop"])
    {
        return Some("reiniciar o desplegar el daemon es una decisión humana");
    }
    None
}

pub(crate) const SECRET_FORBIDDEN: &str = "nada que toque secretos se concede";

fn secret_word(word: &str) -> bool {
    [
        "secret",
        "token",
        "password",
        "contraseña",
        "credencial",
        "credential",
        "llavero",
        "keyring",
    ]
    .iter()
    .any(|p| word.starts_with(p))
}

pub(crate) fn mentions_secrets(text: &str) -> bool {
    words(text).iter().any(|w| secret_word(w))
}

/// ¿Es una negativa? («No», «Mejor no», «Denegar», «Cancelar»…). Nunca lo es un «sí».
pub(crate) fn is_negative(answer: &str) -> bool {
    if looks_affirmative(answer) {
        return false;
    }
    words(answer).iter().any(|w| {
        ["no", "nunca", "never"].contains(&w.as_str())
            || ["deny", "deneg", "denieg", "rechaz", "cancel", "reject"]
                .iter()
                .any(|p| w.starts_with(p))
    })
}

/// Detección conservadora de un posible «sí», nunca para conceder un permiso.
pub(super) fn looks_affirmative(answer: &str) -> bool {
    let ws = words(answer);
    let Some(first) = ws.first() else {
        return false;
    };
    [
        "sí", "si", "yes", "ok", "vale", "adelante", "aprueb", "aprobar", "approve", "permit",
        "allow", "acept", "hazlo", "dale", "claro", "confirm",
    ]
    .iter()
    .any(|p| first == p || (p.len() > 3 && first.starts_with(p)))
}

/// Solo respuestas completas. Se conservan las interrogaciones, los puntos
/// suspensivos y los separadores interiores, que pueden cambiar el sentido.
pub(crate) fn is_affirmative(answer: &str) -> bool {
    let normalized = answer.trim().trim_start_matches('¡').trim_end_matches('!');
    let normalized = normalized
        .strip_suffix('.')
        .unwrap_or(normalized)
        .to_lowercase()
        .replace('í', "i")
        .replace('\u{301}', "");
    let normalized = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(
        normalized.as_str(),
        "si" | "yes"
            | "ok"
            | "vale"
            | "adelante"
            | "permitir"
            | "aprobar"
            | "allow"
            | "approve"
            | "aceptar"
            | "hazlo"
            | "dale"
            | "claro"
            | "si, claro"
    )
}

/// Las aprobaciones dejan la tarjeta pendiente si no hay una decisión clara.
pub(super) fn permission_answer<'a>(q: &Question, answer: &'a str) -> Result<&'a str, Failure> {
    use crate::tools::browser;

    let Some(approval) = &q.approval else {
        return Ok(answer);
    };
    if approval.action == browser::SUBMIT_QUESTION {
        return if answer == browser::ALLOW || is_affirmative(answer) {
            Ok(browser::ALLOW)
        } else if answer == browser::DENY || is_permission_denial(answer) {
            Ok(browser::DENY)
        } else {
            Err(bad(
                "no se ha autorizado el envío: elige «Enviar una vez» o «No enviar», o responde «Sí» o «No»",
            ))
        };
    }
    if !q.options.iter().any(|o| o == answer)
        && !is_affirmative(answer)
        && !is_permission_denial(answer)
    {
        // Quien escribe «permitir siempre» no ha dicho que no: explica por qué no vale aquí.
        if answer.to_lowercase().contains("siempre") {
            return Err(bad(if q.grantable {
                "todavía no se ha permitido nada. Con «Para esta sesión», en la tarjeta de la \
                 aplicación, no se vuelve a preguntar hasta que omaBOT se reinicie o lo quites"
            } else if !approval.action.starts_with(super::outflow::ACTION_PREFIX) {
                "aquí no se puede permitir siempre: hay que preguntarlo cada vez. No se ha \
                 permitido nada: elige una opción de la tarjeta"
            } else {
                "aquí no se puede permitir siempre, porque lo que ha leído cambia cada vez. No se \
                 ha permitido nada: elige una opción de la tarjeta"
            }));
        }
        return Err(bad(
            "no se ha permitido nada: elige una opción de la tarjeta o responde «Sí» o «No»",
        ));
    }
    Ok(answer)
}

fn is_permission_denial(answer: &str) -> bool {
    let answer = answer.trim().to_lowercase();
    matches!(
        answer.trim_end_matches(['.', '!', '…']).trim_end(),
        "no" | "denegar" | "deniego" | "deny" | "cancelar" | "denegar (coordinador)"
    ) || answer.starts_with("no,")
        || answer.starts_with("denegar (coordinador): ")
}

fn matches_grant_choice(options: &[String], answer: &str) -> bool {
    if options.is_empty() {
        is_affirmative(answer)
    } else {
        options.iter().any(|o| o == answer)
    }
}

/// Respuesta segura de una pregunta: la pedida (que no puede ser un «sí» y, si hay opciones,
/// tiene que ser una de ellas) o la primera opción negativa o, si no hay, «No».
pub(crate) fn safe_answer(
    options: &[String],
    requested: Option<String>,
) -> Result<String, Failure> {
    if let Some(r) = requested {
        let r = r.trim().to_owned();
        if r.is_empty() || r.contains(['\n', '\r']) {
            return Err(bad("on_expiry tiene que ser una respuesta de una línea"));
        }
        if looks_affirmative(&r) || is_affirmative(&r) {
            return Err(bad(format!(
                "on_expiry «{r}» es un «sí»: al caducar solo se puede denegar o decir que no"
            )));
        }
        if !options.is_empty() && !options.contains(&r) {
            return Err(bad(format!("on_expiry «{r}» no es una de las opciones")));
        }
        return Ok(r);
    }
    Ok(options
        .iter()
        .find(|o| is_negative(o))
        .cloned()
        .unwrap_or_else(|| SAFE_NO.to_owned()))
}

/// Acción y alcance limpios (sin espacios a los lados, en minúsculas y de una línea), para
/// comparar aprobaciones.
pub(crate) fn normalize_approval(a: Approval) -> Result<Approval, Failure> {
    let action = a.action.trim().to_lowercase();
    let scope = a.scope.trim().to_lowercase();
    if action.is_empty() {
        return Err(bad("approval.action está vacía"));
    }
    if action.chars().count() > MAX_ACTION || scope.chars().count() > MAX_SCOPE {
        return Err(bad(format!(
            "approval.action admite {MAX_ACTION} caracteres y approval.scope {MAX_SCOPE}"
        )));
    }
    if action.contains(['\n', '\r']) || scope.contains(['\n', '\r']) {
        return Err(bad("approval.action y approval.scope son de una línea"));
    }
    Ok(Approval { action, scope })
}

// ─────────────────────────── En el daemon ───────────────────────────

impl Hub {
    /// Plazo de una pregunta: el pedido o el por defecto, entre 1 s y el tope.
    pub(crate) fn question_expiry(&self, requested: Option<Duration>) -> Duration {
        requested
            .unwrap_or_else(|| *lock(&self.approvals.default_expiry))
            .clamp(Duration::from_secs(1), MAX_EXPIRY)
    }

    /// Cambia el plazo por defecto (tests).
    #[cfg(test)]
    pub(crate) fn set_default_expiry(&self, d: Duration) {
        *lock(&self.approvals.default_expiry) = d;
    }

    /// ¿Está encendido el puente de permisos del motor?
    pub(crate) fn engine_bridge(&self) -> bool {
        self.approvals.engine_bridge.load(Ordering::Relaxed)
    }

    /// Plazo de una petición de permiso del motor.
    pub(crate) fn engine_approval_expiry(&self) -> Duration {
        *lock(&self.approvals.engine_expiry)
    }

    /// ¿Puede el Coordinador responder a las peticiones de permiso del motor?
    pub(crate) fn coordinator_approves(&self) -> bool {
        self.approvals.coordinator_approves.load(Ordering::Relaxed)
    }

    /// Ajustes del puente de permisos (tests).
    #[cfg(test)]
    pub(crate) fn set_engine_approvals(
        &self,
        bridge: bool,
        expiry: Duration,
        coordinator_approves: bool,
    ) {
        self.approvals
            .engine_bridge
            .store(bridge, Ordering::Relaxed);
        *lock(&self.approvals.engine_expiry) = expiry;
        self.approvals
            .coordinator_approves
            .store(coordinator_approves, Ordering::Relaxed);
    }

    /// Pone plazo a las preguntas pendientes de antes de la caducidad: el por defecto, a
    /// contar desde ahora (no caducan de golpe al actualizar).
    pub(super) fn backfill_question_expiry(&self) {
        let at = now_ms() + self.question_expiry(None).as_millis() as i64;
        match self.db(|s| s.backfill_question_expiry(at)) {
            Ok(0) => {}
            Ok(n) => tracing::info!(n, "preguntas antiguas con plazo nuevo"),
            Err(e) => tracing::warn!("no se pudo poner plazo a las preguntas antiguas: {e}"),
        }
    }

    // ───────────────────────────── Caducidad ─────────────────────────────

    /// Marca la pregunta como caducada (con su respuesta segura) y emite `question_expired`.
    /// `None` si ya no estaba pendiente.
    pub(super) fn mark_expired(
        &self,
        id: QuestionId,
        now_ms: i64,
    ) -> Result<Option<Question>, Failure> {
        self.mark_expired_with(id, now_ms, false)
    }

    pub(super) fn mark_expired_with(
        &self,
        id: QuestionId,
        now_ms: i64,
        due_only: bool,
    ) -> Result<Option<Question>, Failure> {
        let q = self.dbx(|s| {
            s.with_approval_measurement(
                || {
                    if due_only {
                        s.expire_due_question(id, now_ms)
                    } else {
                        s.expire_question(id, now_ms)
                    }
                },
                |expired| {
                    if expired.is_some() {
                        s.resolve_approval(
                            id,
                            omabot_store::approval_stats::ApprovalResolver::Expiry,
                            false,
                            now_ms,
                        )?;
                    }
                    Ok(())
                },
                || self.approval_measurements.lose_request(id),
            )
        })?;
        let Some(q) = q else {
            return Ok(None);
        };
        tracing::info!(question = %id, answer = ?q.answer, "pregunta caducada");
        self.emit(Event::QuestionExpired {
            question: q.clone(),
        });
        Ok(Some(q))
    }

    /// Caduca una pregunta. Si su `ask_human` espera, recibe `expired`; si no, al bot le
    /// llega un mensaje y se lanza su turno (lo que devuelve en `After`).
    pub(crate) fn expire_question(
        &self,
        id: QuestionId,
        now_ms: i64,
    ) -> Result<Option<(Question, After)>, Failure> {
        self.expire_question_with(id, now_ms, false)
    }

    fn expire_question_with(
        &self,
        id: QuestionId,
        now_ms: i64,
        due_only: bool,
    ) -> Result<Option<(Question, After)>, Failure> {
        let _admission = self.admit_question(id)?;
        let Some(q) = self.mark_expired_with(id, now_ms, due_only)? else {
            return Ok(None);
        };
        let answer = q.answer.clone().unwrap_or_else(|| SAFE_NO.to_owned());
        let waiter = lock(&self.question_waiters).remove(&id);
        let delivered = waiter.is_some_and(|tx| tx.send(AskOutcome::Expired(answer)).is_ok());
        let after = if delivered {
            After::Nothing
        } else {
            self.deliver_expiry_notice(&q)?
        };
        Ok(Some((q, after)))
    }

    /// Aviso de caducidad para el bot que preguntó, cuando ya no espera. Es un mensaje de
    /// sistema (no lo escribe la persona, #306), pero siempre lanza su turno, sea cual sea
    /// `OMABOT_NOTICE_TURNS`: es su propia pregunta y lo necesita para seguir.
    fn deliver_expiry_notice(&self, q: &Question) -> Result<After, Failure> {
        if super::stall::is_stall_question(q)
            || q.approval
                .as_ref()
                .is_some_and(|a| a.action == crate::tools::browser::HANDOFF_QUESTION)
            || self.is_welcome_question(q)?
        {
            return Ok(After::Nothing);
        }
        let text = format!(
            "Tu pregunta «{}» ha caducado sin respuesta y se ha resuelto como «{}». No sigas \
             con lo que preguntabas; si aún hace falta, vuelve a preguntar.",
            q.question,
            q.answer.as_deref().unwrap_or(SAFE_NO)
        );
        self.deliver_question_message(q, Author::System, text)
    }

    /// Caduca las preguntas pendientes vencidas en `now_ms`. Se salta las que tienen un
    /// `ask_human` esperando: ese las caduca él mismo al acabar su espera.
    pub(crate) fn expire_due_questions(&self, now_ms: i64) -> Vec<(Question, After)> {
        if self.update.blocked() {
            return Vec::new();
        }
        let due = match self.dbx(|s| s.due_questions(now_ms)) {
            Ok(ids) => ids,
            Err((_, e)) => {
                tracing::warn!("caducidad: no se pudieron leer las preguntas: {e}");
                return Vec::new();
            }
        };
        let waiting: HashSet<QuestionId> = lock(&self.question_waiters).keys().copied().collect();
        let mut out = Vec::new();
        for id in due.into_iter().filter(|id| !waiting.contains(id)) {
            match self.expire_question_with(id, now_ms, true) {
                Ok(Some(done)) => out.push(done),
                Ok(None) => {}
                Err((_, e)) => tracing::warn!(question = %id, "caducidad: {e}"),
            }
        }
        out
    }

    /// Bucle de la caducidad: cada [`SWEEP_EVERY`], caduca preguntas y limpia concesiones.
    pub(crate) fn spawn_question_expiry(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let hub = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(SWEEP_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut prune_stats_at = tokio::time::Instant::now();
            loop {
                tick.tick().await;
                let now = now_ms();
                for (_, after) in hub.expire_due_questions(now) {
                    if let After::RunTurn(job) = after {
                        tokio::spawn(hub.clone().run_turn(job));
                    }
                }
                hub.prune_grants(now);
                let instant = tokio::time::Instant::now();
                if instant >= prune_stats_at {
                    prune_stats_at = instant + Duration::from_secs(60);
                    hub.prune_approval_stats(now);
                }
            }
        })
    }

    // ───────────────────────────── Concesiones ─────────────────────────────

    /// Quita las concesiones vencidas; si alguna lo estaba, emite `grants_changed`.
    pub(crate) fn prune_grants(&self, now_ms: i64) {
        lock(&self.approvals.task_offers).retain(|_, offer| offer.until > now_ms);
        let changed = {
            let mut grants = lock(&self.approvals.grants);
            let before = grants.len();
            grants.retain(|g| g.is_live(now_ms));
            grants.len() != before
        };
        if changed {
            self.emit_grants();
        }
    }

    pub(super) fn emit_grants(&self) {
        // El cierre de una tarea y la publicación toman el store antes de leer concesiones.
        // Así un aviso atrasado nunca vuelve a mostrar una concesión ya revocada.
        let _ = self.db(|s| {
            self.publish_locked(
                s,
                Event::GrantsChanged {
                    grants: self.grant_snapshot(),
                },
            );
            Ok(())
        });
    }

    /// Concesiones vigentes en `now_ms`.
    pub(crate) fn list_grants(&self, now_ms: i64) -> Vec<Grant> {
        self.prune_grants(now_ms);
        self.grant_snapshot()
    }

    fn grant_snapshot(&self) -> Vec<Grant> {
        lock(&self.approvals.grants)
            .iter()
            .map(|g| g.grant.clone())
            .collect()
    }

    /// Revoca una concesión: las siguientes aprobaciones iguales vuelven a preguntarse.
    pub(crate) fn revoke_grant(&self, id: GrantId) -> Result<Vec<Grant>, Failure> {
        let removed = {
            let mut grants = lock(&self.approvals.grants);
            let before = grants.len();
            grants.retain(|g| g.grant.id != id);
            grants.len() != before
        };
        if !removed {
            return Err(not_found(format!("no existe la concesión {id}")));
        }
        tracing::info!(grant = %id, "concesión revocada");
        self.emit_grants();
        Ok(self.list_grants(now_ms()))
    }

    /// Comprueba antes de responder que la pregunta admite «permitir para esta sesión» con
    /// esa respuesta. No cambia nada.
    pub(super) fn check_grant(&self, q: &Question, answer: &str) -> Result<Approval, Failure> {
        let not_allowed = |why: &str| {
            Err((
                ErrorCode::BadRequest,
                format!("esta pregunta no admite «permitir para esta sesión»: {why}"),
            ))
        };
        let Some(approval) = q.approval.clone() else {
            return not_allowed("no es una aprobación repetible");
        };
        if q.explain.is_none()
            && let Some(why) = grant_forbidden(&approval, &q.question)
        {
            return not_allowed(why);
        }
        if !q.grantable {
            return not_allowed("se preguntó sin admitirla");
        }
        if is_negative(answer)
            || is_permission_denial(answer)
            || q.on_expiry.as_deref() == Some(answer)
        {
            return not_allowed("solo se concede una aprobación, no una negativa");
        }
        if !matches_grant_choice(&q.options, answer) {
            return not_allowed(if q.options.is_empty() {
                "responde con un «Sí» claro"
            } else {
                "la respuesta tiene que ser una de las opciones"
            });
        }
        Ok(approval)
    }

    /// Crea la concesión de una pregunta ya respondida (validada con [`Hub::check_grant`]).
    /// Sustituye a la que hubiera para el mismo bot, acción y alcance.
    pub(super) fn create_grant(
        &self,
        q: &Question,
        approval: Approval,
        answer: &str,
        req: GrantRequest,
        now_ms: i64,
    ) -> Result<Grant, Failure> {
        let expires_at_ms = match req.ttl_s {
            None => None,
            Some(0) => return Err(bad("ttl_s tiene que ser mayor que 0")),
            Some(s) => Some(now_ms + Duration::from_secs(s).min(MAX_GRANT_TTL).as_millis() as i64),
        };
        let grant = Grant {
            id: Uuid::now_v7(),
            bot_id: q.bot_id,
            task_id: None,
            approval,
            answer: answer.to_owned(),
            question_id: q.id,
            question: q.question.clone(),
            created_at_ms: now_ms,
            expires_at_ms,
            uses: 0,
        };
        ActiveGrant::replace(&mut lock(&self.approvals.grants), grant.clone(), None);
        tracing::info!(grant = %grant.id, bot = %grant.bot_id, action = %grant.approval.action,
            scope = %grant.approval.scope, "concesión de sesión creada");
        self.emit_grants();
        Ok(grant)
    }

    /// Concesión vigente que cubre esta aprobación del bot, y la cuenta como usada. Su
    /// respuesta tiene que ser una de las opciones (si las hay) y la pregunta no puede ser
    /// de las que nunca se conceden.
    pub(super) fn use_grant(
        &self,
        bot_id: BotId,
        approval: &Approval,
        free_question: Option<&str>,
        options: &[String],
        now_ms: i64,
    ) -> Option<Grant> {
        if free_question.is_some_and(|q| grant_forbidden(approval, q).is_some()) {
            return None;
        }
        self.prune_grants(now_ms);
        let used = {
            let mut grants = lock(&self.approvals.grants);
            let g = grants.iter_mut().map(|g| &mut g.grant).find(|g| {
                g.task_id.is_none()
                    && g.bot_id == bot_id
                    && &g.approval == approval
                    && matches_grant_choice(options, &g.answer)
            })?;
            g.uses += 1;
            g.clone()
        };
        self.emit_grants();
        Some(used)
    }

    fn task_can_grant(task: &Task, bot: BotId) -> bool {
        task.assigned_bot_id == Some(bot)
            && !task.state.is_terminal()
            && !matches!(
                task.state,
                TaskState::Pending | TaskState::Assigned | TaskState::Stopped | TaskState::Failed
            )
    }

    // Siempre bajo el cerrojo del store, compartido con los cambios de tarea.
    fn grant_turn_task(
        &self,
        store: &omabot_store::Store,
        bot: BotId,
        turn: TurnId,
    ) -> omabot_store::Result<Option<(TaskId, WorktreeIdentity)>> {
        let (current_turn, Some(id)) = self.turn_of(bot) else {
            return Ok(None);
        };
        if current_turn != Some(turn)
            || self.bound_turn_task(turn) != Some(Some(id))
            || !self.turn_is_live(turn)
        {
            return Ok(None);
        }
        let Some(task) = store.get_task(id)?.filter(|t| Self::task_can_grant(t, bot)) else {
            return Ok(None);
        };
        let path = self.valid_task_worktree(&task);
        let identity = path.as_deref().and_then(WorktreeIdentity::open);
        self.revoke_replaced_worktree_grants(store, id, identity.as_ref());
        let (Some(path), Some(identity)) = (path, identity) else {
            return Ok(None);
        };
        Ok(lock(&self.turn_files)
            .get(&bot)
            .filter(|s| s.reply_id == turn && s.cwd.as_ref() == Some(&path))
            .and_then(|s| s.worktree_identity.as_ref())
            .filter(|turn_identity| turn_identity.matches(&identity))
            .map(|_| (id, identity)))
    }

    fn revoke_replaced_worktree_grants(
        &self,
        store: &omabot_store::Store,
        task: TaskId,
        current: Option<&WorktreeIdentity>,
    ) {
        let changed = {
            let mut grants = lock(&self.approvals.grants);
            let before = grants.len();
            grants.retain(|g| {
                g.grant.task_id != Some(task)
                    || g.worktree_identity
                        .as_ref()
                        .zip(current)
                        .is_some_and(|(granted, current)| granted.matches(current))
            });
            grants.len() != before
        };
        if changed {
            self.publish_locked(
                store,
                Event::GrantsChanged {
                    grants: self.grant_snapshot(),
                },
            );
        }
    }

    /// Un turno sin descriptor no puede ofrecer ni usar concesiones de tarea.
    pub(super) fn invalidate_task_grants_for_unverifiable_worktree(&self, task: TaskId) {
        lock(&self.approvals.task_offers).retain(|_, offer| offer.task_id != task);
        let changed = {
            let mut grants = lock(&self.approvals.grants);
            let before = grants.len();
            grants.retain(|grant| grant.grant.task_id != Some(task));
            grants.len() != before
        };
        if changed {
            self.emit_grants();
        }
    }

    /// La oferta nace con la pregunta, no cuando el cliente la consulta.
    pub(super) fn remember_task_offer(
        &self,
        q: &Question,
        turn: Option<TurnId>,
        approval: Option<Approval>,
    ) -> Result<(), Failure> {
        if !q.grantable || q.audience == omabot_proto::QuestionAudience::Coordinator {
            return Ok(());
        }
        let (Some(turn_id), Some(approval)) = (turn, approval) else {
            return Ok(());
        };
        self.dbx(|s| {
            if let Some((task_id, _)) = self.grant_turn_task(s, q.bot_id, turn_id)?
                && let Some(until) = q.expires_at_ms
            {
                lock(&self.approvals.task_offers).insert(
                    q.id,
                    TaskOffer {
                        task_id,
                        turn_id,
                        until,
                        approval,
                    },
                );
            }
            Ok(())
        })
    }

    fn live_task_offer(
        &self,
        store: &omabot_store::Store,
        q: &Question,
        now: i64,
    ) -> omabot_store::Result<Option<(TaskOffer, WorktreeIdentity)>> {
        let offer = lock(&self.approvals.task_offers).get(&q.id).cloned();
        let Some(offer) =
            offer.filter(|o| q.state == QuestionState::Pending && q.grantable && o.until > now)
        else {
            return Ok(None);
        };
        Ok(self
            .grant_turn_task(store, q.bot_id, offer.turn_id)?
            .filter(|(id, _)| *id == offer.task_id)
            .map(|(_, identity)| (offer, identity)))
    }

    pub(super) fn task_grant_offer(
        &self,
        id: QuestionId,
    ) -> Result<Option<TaskGrantOffer>, Failure> {
        self.dbx(|s| {
            let Some(q) = s.get_question(id)? else {
                return Ok(None);
            };
            let now = now_ms();
            Ok(self
                .live_task_offer(s, &q, now)?
                .map(|(offer, _)| TaskGrantOffer {
                    task_id: offer.task_id,
                    approval: offer.approval,
                    expires_at_ms: now + TASK_GRANT_TTL_MS,
                }))
        })
    }

    pub(super) fn answer_question_for_task(
        &self,
        id: QuestionId,
        answer: String,
    ) -> Result<(Reply, After), Failure> {
        let answer = answer.trim();
        if answer.is_empty() || answer.chars().count() > super::MAX_TEXT {
            return Err(bad("respuesta vacía o demasiado larga"));
        }
        let _admission = self.admit_question(id)?;
        let (question, grant) = self.dbx(|s| {
            let missing = || bad("esta pregunta no admite una concesión para la tarea en curso");
            let now = now_ms();
            let Some(q) = s.get_question(id)? else {
                return Ok(Err(missing()));
            };
            let Some((offer, identity)) = self.live_task_offer(s, &q, now)? else {
                return Ok(Err(missing()));
            };
            if let Err(e) = self.check_grant(&q, answer) {
                return Ok(Err(e));
            }
            let Some(question) = s.with_approval_measurement(
                || s.answer_question_for(id, answer, None),
                |stored| {
                    if let Some(q) = stored {
                        s.resolve_approval(
                            q.id,
                            ApprovalResolver::Human,
                            true,
                            q.answered_at_ms.unwrap_or(now),
                        )?;
                    }
                    Ok(())
                },
                || self.approval_measurements.lose_request(id),
            )?
            else {
                return Ok(Err(missing()));
            };
            let grant = Grant {
                id: Uuid::now_v7(),
                bot_id: q.bot_id,
                task_id: Some(offer.task_id),
                approval: offer.approval,
                answer: answer.to_owned(),
                question_id: id,
                question: q.question,
                created_at_ms: now,
                expires_at_ms: Some(now + TASK_GRANT_TTL_MS),
                uses: 0,
            };
            ActiveGrant::replace(
                &mut lock(&self.approvals.grants),
                grant.clone(),
                Some(identity),
            );
            lock(&self.approvals.task_offers).remove(&id);
            Ok(Ok((question, grant)))
        })??;
        tracing::info!(grant = %grant.id, bot = %grant.bot_id, task = ?grant.task_id,
            action = %grant.approval.action, scope = %grant.approval.scope, "concesión de tarea creada");
        self.emit_grants();
        self.publish_question_answer(question, None, None, None)
    }

    /// Selecciona y registra la aprobación antes de que pueda cambiar el estado de la tarea.
    pub(super) fn use_task_grant(
        &self,
        q: &mut Question,
        turn: Option<TurnId>,
        approval: Option<&Approval>,
        measurement: Option<&ApprovalOpening>,
    ) -> Result<Option<Grant>, Failure> {
        self.use_task_grant_with_store_hook(q, turn, approval, measurement, || {})
    }

    #[cfg(test)]
    pub(super) fn use_task_grant_with_test_store_hook(
        &self,
        q: &mut Question,
        turn: Option<TurnId>,
        approval: Option<&Approval>,
        measurement: Option<&ApprovalOpening>,
        before_turn_lookup: impl FnOnce(),
    ) -> Result<Option<Grant>, Failure> {
        self.use_task_grant_with_store_hook(q, turn, approval, measurement, before_turn_lookup)
    }

    fn use_task_grant_with_store_hook(
        &self,
        q: &mut Question,
        turn: Option<TurnId>,
        approval: Option<&Approval>,
        measurement: Option<&ApprovalOpening>,
        before_turn_lookup: impl FnOnce(),
    ) -> Result<Option<Grant>, Failure> {
        let (Some(turn), Some(approval)) = (turn.filter(|_| q.grantable), approval) else {
            return Ok(None);
        };
        let used = self.dbx(|s| {
            before_turn_lookup();
            let Some((task_id, identity)) = self.grant_turn_task(s, q.bot_id, turn)? else {
                return Ok(None);
            };
            let now = now_ms();
            let mut grants = lock(&self.approvals.grants);
            let Some(g) = grants
                .iter_mut()
                .filter(|g| {
                    g.is_live(now)
                        && g.worktree_identity
                            .as_ref()
                            .is_some_and(|id| id.matches(&identity))
                })
                .map(|g| &mut g.grant)
                .find(|g| {
                    g.task_id == Some(task_id)
                        && g.bot_id == q.bot_id
                        && &g.approval == approval
                        && matches_grant_choice(&q.options, &g.answer)
                })
            else {
                return Ok(None);
            };
            q.state = QuestionState::Answered;
            q.answer = Some(g.answer.clone());
            q.answered_at_ms = Some(now);
            q.granted_by = Some(g.id);
            self.insert_granted_question(s, q, measurement, now, &g.answer)?;
            g.uses += 1;
            Ok(Some(g.clone()))
        })?;
        if used.is_some() {
            self.emit_grants();
        }
        Ok(used)
    }

    pub(super) fn insert_granted_question(
        &self,
        store: &omabot_store::Store,
        question: &Question,
        measurement: Option<&ApprovalOpening>,
        now: i64,
        answer: &str,
    ) -> omabot_store::Result<()> {
        let Some(m) = measurement else {
            return store.insert_question(question);
        };
        store.with_approval_measurement(
            || store.insert_question(question),
            |_| {
                store.record_unshown_approval(
                    m,
                    ApprovalResolver::Grant,
                    is_affirmative(answer),
                    now,
                )
            },
            || self.approval_measurements.lose_day(m.day.clone()),
        )
    }

    /// Se llama bajo el cerrojo del store, antes de publicar el cambio de tarea.
    pub(super) fn invalidate_task_grants(&self, task: &Task, previous: &Task) -> bool {
        if task.assigned_bot_id == previous.assigned_bot_id
            && task.worktree_path == previous.worktree_path
            && task
                .assigned_bot_id
                .is_some_and(|bot| Self::task_can_grant(task, bot))
        {
            return false;
        }
        lock(&self.approvals.task_offers).retain(|_, o| o.task_id != task.id);
        let mut grants = lock(&self.approvals.grants);
        let before = grants.len();
        grants.retain(|g| g.grant.task_id != Some(task.id));
        grants.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(action: &str, scope: &str) -> Approval {
        Approval {
            action: action.into(),
            scope: scope.into(),
        }
    }

    #[test]
    fn never_grantable() {
        let ok = approval("deploy_preview", "o/r");
        assert_eq!(grant_forbidden(&ok, "¿Despliego la vista previa?"), None);
        assert_eq!(grant_forbidden(&ok, "¿Te confunde la confusión?"), None);
        for (a, q) in [
            (approval("merge_pr", "o/r"), "¿Sigo?"),
            (approval("pr", "o/r"), "¿Fusiono el PR #7?"),
            (approval("pr", "o/r"), "¿Lo fusionamos?"),
            (approval("plan_issues", ""), "¿Creo el plan?"),
            (approval("git", "rama x"), "¿Hago push --force?"),
            (approval("git", ""), "¿Empujo a main?"),
            (approval("leer", "llavero"), "¿Leo el token de Gitea?"),
            (approval("servicio", ""), "¿Reinicio el daemon?"),
            (approval("tool:Bash", "cargo test"), "¿Reinicio el daemon?"),
        ] {
            assert!(grant_forbidden(&a, q).is_some(), "{a:?} {q}");
        }
    }

    #[test]
    fn permission_requires_a_complete_answer() {
        for answer in [
            "Si queda tiempo",
            "Sí?",
            "Sí…",
            "Sí...",
            "¡Sí...!",
            "Sí, pero no hoy",
            "Confirma primero",
        ] {
            assert!(!is_affirmative(answer), "{answer}");
        }
        for answer in [
            "Permitir",
            "SÍ.",
            "¡Sí!",
            " si\u{301} ",
            "yes!",
            " Vale ",
            "sí, claro",
        ] {
            assert!(is_affirmative(answer), "{answer}");
        }
        assert!(!is_affirmative("Denegar"));
    }

    #[test]
    fn safe_answers_are_never_yes() {
        let opts = |o: &[&str]| o.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(safe_answer(&opts(&["Sí", "No"]), None).unwrap(), "No");
        assert_eq!(
            safe_answer(&opts(&["Aprobar", "Denegar"]), None).unwrap(),
            "Denegar"
        );
        assert_eq!(safe_answer(&opts(&["Mañana", "Hoy"]), None).unwrap(), "No");
        assert_eq!(safe_answer(&[], None).unwrap(), "No");
        assert_eq!(
            safe_answer(&opts(&["Sí", "Esperar"]), Some("Esperar".into())).unwrap(),
            "Esperar"
        );
        for bad in [
            "Sí",
            "Sí…",
            "sí, claro",
            "Vale",
            "OK",
            "Aprobar",
            "Sí, pero no hoy",
        ] {
            assert!(safe_answer(&opts(&[]), Some(bad.into())).is_err(), "{bad}");
        }
        assert!(safe_answer(&opts(&["Sí", "No"]), Some("Quizá".into())).is_err());
        assert!(is_negative("No, gracias") && is_negative("Denegar") && !is_negative("Nota"));
        assert!(is_negative("Mejor no") && !is_negative("Sí, no hay problema"));
        assert!(looks_affirmative("Sí, créalas"));
        assert!(!looks_affirmative("Siguiente semana"));
    }

    #[test]
    fn approvals_are_normalized() {
        assert_eq!(
            normalize_approval(approval("  Deploy_Preview ", " O/R ")).unwrap(),
            approval("deploy_preview", "o/r")
        );
        assert!(normalize_approval(approval(" ", "x")).is_err());
        assert!(normalize_approval(approval("a\nb", "")).is_err());
    }

    // ─────────────────────────── En el daemon ───────────────────────────

    use crate::tools::{err_result, ok_result};
    use omabot_proto::{QuestionState, Reply, Request, Urgency};
    use serde_json::{Value, json};

    async fn ask(hub: &Arc<Hub>, bot: &omabot_proto::Bot, args: Value) -> (String, Value) {
        ok_result(hub.tools.call_as(hub, bot, "ask_human", args).await)
    }

    fn pending(hub: &Hub) -> Vec<Question> {
        hub.db(|s| s.list_questions(true)).unwrap()
    }

    fn task_worktree(hub: &Hub, bot: BotId) -> (TaskId, std::path::PathBuf) {
        let id = Uuid::now_v7();
        let cwd = hub.worktrees_root().join(id.to_string());
        std::fs::create_dir_all(&cwd).unwrap();
        hub.db(|s| {
            s.insert_task(&Task {
                id,
                title: "Prueba de permisos".into(),
                state: TaskState::InProgress,
                assigned_bot_id: Some(bot),
                worktree_path: Some(cwd.to_str().unwrap().into()),
                description: None,
                repo: None,
                issue_number: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
        })
        .unwrap();
        (id, cwd)
    }

    fn bind_test_turn(hub: &Hub, bot: &omabot_proto::Bot, task: TaskId, cwd: &std::path::Path) {
        hub.fake_turn(bot, omabot_proto::TurnOrigin::Person);
        hub.test_bind_task_turn(bot.id, task);
        hub.test_turn_cwd(bot.id, cwd.to_owned());
    }

    async fn preview(
        hub: &Arc<Hub>,
        bot: &omabot_proto::Bot,
        scope: &str,
        no_grant: bool,
    ) -> (Question, AskOutcome) {
        hub.ask_human(
            bot,
            "¿Publico la vista previa?".into(),
            vec!["Sí".into(), "No".into()],
            Urgency::Normal,
            Duration::ZERO,
            AskOptions {
                approval: Some(approval("preview", scope)),
                no_grant,
                authenticated_turn: hub.turn_of(bot.id).0,
                ..Default::default()
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn task_grant_matches_only_verified_turns_and_never_revives() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let other_bot = hub.test_bot("Otro bot", &[]);
        let (task, cwd) = task_worktree(&hub, bot.id);
        let (other_task, other_cwd) = task_worktree(&hub, bot.id);
        let (other_bot_task, other_bot_cwd) = task_worktree(&hub, other_bot.id);
        bind_test_turn(&hub, &other_bot, other_bot_task, &other_bot_cwd);
        let (q, _) = preview(&hub, &bot, "tema", false).await;
        assert!(q.grantable);
        assert!(hub.task_grant_offer(q.id).unwrap().is_none());
        assert!(hub.answer_question_for_task(q.id, "Sí".into()).is_err());
        assert_eq!(
            hub.question(q.id).unwrap().unwrap().state,
            QuestionState::Pending
        );
        bind_test_turn(&hub, &bot, task, &cwd);
        assert!(hub.task_grant_offer(q.id).unwrap().is_none());
        let (q, _) = preview(&hub, &bot, "tema", false).await;
        let (reply, _) = hub.handle(Request::GetTaskGrantOffer { id: q.id }).await;
        assert!(matches!(reply, Reply::TaskGrantOffer { offer: Some(offer) }
            if offer.task_id == task && offer.approval == approval("preview", "tema")));
        let before = now_ms();
        let (reply, _) = hub
            .handle(Request::AnswerQuestionForTask {
                id: q.id,
                answer: "Sí".into(),
            })
            .await;
        assert!(matches!(reply, Reply::Question { .. }), "{reply:?}");
        let grant = hub.list_grants(now_ms()).pop().unwrap();
        assert_eq!(grant.task_id, Some(task));
        assert!(grant.created_at_ms >= before);
        assert_eq!(
            grant.expires_at_ms,
            Some(grant.created_at_ms + TASK_GRANT_TTL_MS)
        );
        let old_turn = hub.turn_of(bot.id).0;
        bind_test_turn(&hub, &bot, task, &cwd);
        let mut stale_request = q;
        stale_request.id = Uuid::now_v7();
        let exact = approval("preview", "tema");
        assert!(
            hub.use_task_grant(&mut stale_request, old_turn, Some(&exact), None)
                .unwrap()
                .is_none()
        );
        assert!(
            hub.use_task_grant(&mut stale_request, None, Some(&exact), None)
                .unwrap()
                .is_none()
        );
        let (used, outcome) = preview(&hub, &bot, "tema", false).await;
        assert!(matches!(outcome, AskOutcome::Granted { grant: id, .. } if id == grant.id));
        assert_eq!(
            hub.question(used.id).unwrap().unwrap().granted_by,
            Some(grant.id)
        );
        for state in [
            TaskState::PrOpen,
            TaskState::InReview,
            TaskState::ChangesRequested,
        ] {
            hub.update_task(task, |t| t.state = state).unwrap();
            assert!(matches!(
                preview(&hub, &bot, "tema", false).await.1,
                AskOutcome::Granted { grant: id, .. } if id == grant.id
            ));
        }
        for (request_bot, scope, no_grant) in [
            (&bot, "otro", false),
            (&bot, "Tema", false),
            (&bot, "tema", true),
            (&other_bot, "tema", false),
        ] {
            assert_eq!(
                preview(&hub, request_bot, scope, no_grant).await.1,
                AskOutcome::Pending
            );
        }
        bind_test_turn(&hub, &bot, other_task, &other_cwd);
        assert_eq!(
            preview(&hub, &bot, "tema", false).await.1,
            AskOutcome::Pending
        );
        bind_test_turn(&hub, &bot, task, &other_cwd);
        assert_eq!(
            preview(&hub, &bot, "tema", false).await.1,
            AskOutcome::Pending
        );
        bind_test_turn(&hub, &bot, task, &cwd);
        lock(&hub.approvals.grants)
            .first_mut()
            .unwrap()
            .task_deadline = Some(Instant::now());
        assert_eq!(
            preview(&hub, &bot, "tema", false).await.1,
            AskOutcome::Pending
        );
        ActiveGrant::replace(
            &mut lock(&hub.approvals.grants),
            grant,
            WorktreeIdentity::open(&cwd),
        );
        hub.update_task(task, |t| t.assigned_bot_id = Some(other_bot.id))
            .unwrap();
        hub.update_task(task, |t| t.assigned_bot_id = Some(bot.id))
            .unwrap();
        assert!(hub.list_grants(now_ms()).is_empty());
        let (q, _) = preview(&hub, &bot, "tema", false).await;
        hub.answer_question_for_task(q.id, "Sí".into()).unwrap();
        hub.update_task(task, |t| t.state = TaskState::Stopped)
            .unwrap();
        hub.update_task(task, |t| t.state = TaskState::InProgress)
            .unwrap();
        assert_eq!(
            preview(&hub, &bot, "tema", false).await.1,
            AskOutcome::Pending
        );
    }

    #[tokio::test]
    async fn missing_turn_worktree_descriptor_disables_task_grants_only() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (task, cwd) = task_worktree(&hub, bot.id);
        bind_test_turn(&hub, &bot, task, &cwd);

        let (task_question, _) = preview(&hub, &bot, "tarea", false).await;
        hub.answer_question_for_task(task_question.id, "Sí".into())
            .unwrap();
        let (session_question, _) = preview(&hub, &bot, "sesion", false).await;
        let (reply, _) = hub
            .handle(Request::AnswerQuestion {
                id: session_question.id,
                answer: "Sí".into(),
                grant: Some(GrantRequest::default()),
            })
            .await;
        assert!(matches!(reply, Reply::Question { .. }), "{reply:?}");
        assert_eq!(hub.list_grants(now_ms()).len(), 2);

        // Representa un turno preparado cuyo descriptor opcional no se pudo abrir.
        lock(&hub.turn_files)
            .get_mut(&bot.id)
            .unwrap()
            .worktree_identity = None;
        hub.invalidate_task_grants_for_unverifiable_worktree(task);
        assert_eq!(
            lock(&hub.turn_files).get(&bot.id).unwrap().cwd.as_deref(),
            Some(cwd.as_path())
        );
        let remaining = hub.list_grants(now_ms());
        assert_eq!(remaining.len(), 1);
        assert!(remaining[0].task_id.is_none());

        let (task_question, outcome) = preview(&hub, &bot, "tarea", false).await;
        assert_eq!(outcome, AskOutcome::Pending);
        assert!(hub.task_grant_offer(task_question.id).unwrap().is_none());
        assert!(
            hub.answer_question_for_task(task_question.id, "Sí".into())
                .is_err()
        );
        assert!(matches!(
            preview(&hub, &bot, "sesion", false).await.1,
            AskOutcome::Granted { .. }
        ));
    }

    async fn assert_task_grant_revoked_after_worktree_change(
        change: impl FnOnce(&std::path::Path),
        check_offer_first: bool,
    ) {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (task, cwd) = task_worktree(&hub, bot.id);
        bind_test_turn(&hub, &bot, task, &cwd);
        let (granted, _) = preview(&hub, &bot, "tema", false).await;
        hub.answer_question_for_task(granted.id, "Sí".into())
            .unwrap();
        let (pending, _) = preview(&hub, &bot, "otro", false).await;
        assert!(hub.task_grant_offer(pending.id).unwrap().is_some());

        change(&cwd);
        if !check_offer_first {
            assert_eq!(
                preview(&hub, &bot, "tema", false).await.1,
                AskOutcome::Pending
            );
            assert!(hub.list_grants(now_ms()).is_empty());
        }
        assert!(hub.task_grant_offer(pending.id).unwrap().is_none());
        assert!(hub.list_grants(now_ms()).is_empty());
        assert!(
            hub.answer_question_for_task(pending.id, "Sí".into())
                .is_err()
        );
        let (new_question, outcome) = preview(&hub, &bot, "tema", false).await;
        assert_eq!(outcome, AskOutcome::Pending);
        assert!(hub.task_grant_offer(new_question.id).unwrap().is_none());

        // Ni un turno nuevo sobre un directorio válido revive la concesión.
        if cwd.is_symlink() {
            std::fs::remove_file(&cwd).unwrap();
            std::fs::rename(cwd.with_extension("anterior"), &cwd).unwrap();
        } else if !cwd.exists() {
            std::fs::create_dir(&cwd).unwrap();
        }
        bind_test_turn(&hub, &bot, task, &cwd);
        let (new_question, outcome) = preview(&hub, &bot, "tema", false).await;
        assert_eq!(outcome, AskOutcome::Pending);
        assert!(hub.task_grant_offer(new_question.id).unwrap().is_some());
    }

    #[tokio::test]
    async fn task_grant_rejects_replaced_worktree_at_same_path() {
        use omabot_proto::approval_stats::DailyApprovalStats;

        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (task, cwd) = task_worktree(&hub, bot.id);
        bind_test_turn(&hub, &bot, task, &cwd);
        let now = now_ms();
        let ask = async || {
            let registered = Arc::new(AtomicBool::new(false));
            let result = hub
                .ask_human(
                    &bot,
                    "¿Publico la vista previa?".into(),
                    vec!["Sí".into(), "No".into()],
                    Urgency::Normal,
                    Duration::ZERO,
                    AskOptions {
                        approval: Some(approval("preview", "tema")),
                        authenticated_turn: hub.turn_of(bot.id).0,
                        measurement: Some((
                            hub.approval_opening(Uuid::now_v7(), now),
                            Arc::clone(&registered),
                        )),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            // El puente no debe registrar otra decisión para la misma petición.
            assert!(registered.load(Ordering::Relaxed));
            result
        };

        let (granted, outcome) = ask().await;
        assert_eq!(outcome, AskOutcome::Pending);
        let (reply, _) = hub
            .handle(Request::AnswerQuestionForTask {
                id: granted.id,
                answer: "Sí".into(),
            })
            .await;
        assert!(matches!(reply, Reply::Question { .. }), "{reply:?}");
        assert!(
            hub.answer_question_for_task(granted.id, "Sí".into())
                .is_err()
        );
        let grant = hub.list_grants(now_ms()).pop().unwrap();
        for _ in 0..2 {
            let (_, outcome) = ask().await;
            assert!(matches!(outcome, AskOutcome::Granted { grant: id, .. } if id == grant.id));
        }
        assert!(pending(&hub).is_empty());

        std::fs::rename(&cwd, cwd.with_extension("anterior")).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        bind_test_turn(&hub, &bot, task, &cwd);

        // Registrar el turno nuevo no debe revocar la concesión antes de usarla.
        let grants = hub.list_grants(now_ms());
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].task_id, Some(task));
        assert_eq!(grants[0].uses, 2);

        let (question, outcome) = ask().await;
        assert_eq!(outcome, AskOutcome::Pending);
        assert!(hub.list_grants(now_ms()).is_empty());
        assert!(hub.task_grant_offer(question.id).unwrap().is_some());
        assert_eq!(pending(&hub).len(), 1);
        assert_eq!(
            hub.approval_stats(now).unwrap().last().unwrap(),
            &DailyApprovalStats {
                date: hub.approval_day(now).to_string(),
                has_data: true,
                human_received: 2,
                human_allowed: 1,
                human_pending: 1,
                automatic_allowed: 2,
                ..Default::default()
            }
        );
    }

    #[tokio::test]
    async fn task_grant_rejects_symlink_to_original_worktree() {
        assert_task_grant_revoked_after_worktree_change(
            |cwd| {
                let original = cwd.with_extension("anterior");
                std::fs::rename(cwd, &original).unwrap();
                std::os::unix::fs::symlink(original, cwd).unwrap();
            },
            false,
        )
        .await;
    }

    #[tokio::test]
    async fn task_grant_rejects_deleted_or_recreated_worktree() {
        for recreate in [false, true] {
            assert_task_grant_revoked_after_worktree_change(
                |cwd| {
                    std::fs::remove_dir(cwd).unwrap();
                    if recreate {
                        std::fs::create_dir(cwd).unwrap();
                    }
                },
                false,
            )
            .await;
        }
    }

    #[tokio::test]
    async fn task_grant_close_races_with_use_and_invalidates_pending_offers() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (task, cwd) = task_worktree(&hub, bot.id);
        bind_test_turn(&hub, &bot, task, &cwd);
        let (q, _) = preview(&hub, &bot, "tema", false).await;
        hub.answer_question_for_task(q.id, "Sí".into()).unwrap();
        let (offer, _) = preview(&hub, &bot, "otro", false).await;
        let barrier = std::sync::Barrier::new(2);
        let mut candidate = q;
        candidate.id = Uuid::now_v7();
        let result = std::thread::scope(|s| {
            let close = s.spawn(|| {
                barrier.wait();
                hub.update_task(task, |t| t.state = TaskState::Cancelled)
                    .unwrap();
            });
            barrier.wait();
            let used = hub
                .use_task_grant(
                    &mut candidate,
                    hub.turn_of(bot.id).0,
                    Some(&approval("preview", "tema")),
                    None,
                )
                .unwrap();
            close.join().unwrap();
            used
        });
        assert_eq!(
            hub.question(candidate.id)
                .unwrap()
                .and_then(|q| q.granted_by),
            result.map(|g| g.id)
        );
        assert!(hub.list_grants(now_ms()).is_empty());
        assert!(hub.task_grant_offer(offer.id).unwrap().is_none());
        assert!(hub.answer_question_for_task(offer.id, "Sí".into()).is_err());
        assert_eq!(
            hub.question(offer.id).unwrap().unwrap().state,
            QuestionState::Pending
        );
        assert_eq!(
            preview(&hub, &bot, "tema", false).await.1,
            AskOutcome::Pending
        );
    }

    #[tokio::test]
    async fn task_grants_and_offers_do_not_survive_reopening_the_store() {
        let dir = Hub::test_tempdir("concesiones-");
        let open = || {
            Hub::for_tests_in(
                dir.path().to_owned(),
                omabot_store::Store::open(dir.path()).unwrap(),
            )
        };
        let hub = open();
        let bot = hub.test_front();
        let (task, cwd) = task_worktree(&hub, bot.id);
        bind_test_turn(&hub, &bot, task, &cwd);
        let (answered, _) = preview(&hub, &bot, "tema", false).await;
        hub.answer_question_for_task(answered.id, "Sí".into())
            .unwrap();
        let (offer, _) = preview(&hub, &bot, "otro", false).await;
        hub.close_database().await;
        drop(hub);
        let hub = open();
        bind_test_turn(&hub, &bot, task, &cwd);
        assert!(hub.list_grants(now_ms()).is_empty());
        assert!(hub.task_grant_offer(offer.id).unwrap().is_none());
        assert!(hub.answer_question_for_task(offer.id, "Sí".into()).is_err());
        assert_eq!(
            preview(&hub, &bot, "tema", false).await.1,
            AskOutcome::Pending
        );
    }

    #[tokio::test(start_paused = true)]
    async fn update_wait_allows_an_active_listener_to_finish() {
        use omabot_proto::update::{UpdateAction, UpdateRequest};

        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (q, call) = ask_approval(&hub, &bot, "¿Sigo?", "tema").await;
        hub.update_status(UpdateRequest {
            action: UpdateAction::PrepareUpdate,
            operation_id: Uuid::now_v7(),
        })
        .unwrap();
        assert!(matches!(
            hub.answer_question(q.id, "Sí".into(), None),
            Ok((_, After::Nothing))
        ));
        let (_, data) = ok_result(call.await.unwrap());
        assert_eq!(data["status"], "answered");
    }

    #[tokio::test(start_paused = true)]
    async fn update_wait_preserves_late_answers_and_expiry_notices() {
        use omabot_proto::update::{UpdateAction, UpdateReply, UpdateRequest, UpdateState};

        for cancel in [true, false] {
            let hub = Hub::for_tests();
            let bot = hub.test_front();
            for question in ["¿Sigo?", "¿Espero?"] {
                ask(&hub, &bot, json!({"question": question, "timeout_s": 0})).await;
            }
            let [first, second] = pending(&hub).try_into().unwrap();
            let operation_id = Uuid::now_v7();
            let update = |action| {
                hub.update_status(UpdateRequest {
                    action,
                    operation_id,
                })
                .unwrap()
            };
            assert!(matches!(
                update(UpdateAction::PrepareUpdate),
                UpdateReply::UpdateStatus {
                    state: UpdateState::Ready,
                    ..
                }
            ));
            let answer = || hub.answer_question(first.id, "Sí".into(), None);
            assert!(matches!(answer(), Err((ErrorCode::Conflict, _))));
            assert!(hub.expire_due_questions(i64::MAX).is_empty());
            assert_eq!(pending(&hub).len(), 2);

            if cancel {
                update(UpdateAction::CancelUpdate);
            } else {
                tokio::time::advance(Duration::from_secs(61)).await;
            }
            assert!(matches!(answer(), Ok((_, After::RunTurn(_)))));
            assert!(answer().is_err());
            let notices = hub.expire_due_questions(i64::MAX);
            assert!(matches!(
                notices.as_slice(),
                [(q, After::RunTurn(_))] if q.id == second.id
            ));
            assert!(hub.expire_due_questions(i64::MAX).is_empty());
            assert!(pending(&hub).is_empty());
        }
    }

    #[tokio::test]
    async fn sweeper_expires_with_a_simulated_clock_and_tells_the_bot() {
        let hub = Hub::for_tests();
        hub.set_default_expiry(Duration::from_secs(60));
        let coordi = hub.test_front();
        // Espera 0: la llamada vuelve enseguida y la pregunta sigue viva.
        let (text, data) = ask(
            &hub,
            &coordi,
            json!({"question": "¿Borro la rama vieja?", "options": ["Sí", "Mejor no"],
                   "timeout_s": 0}),
        )
        .await;
        assert_eq!(data["status"], "pending", "{text}");
        assert_eq!(
            data["on_expiry"], "Mejor no",
            "la opción negativa es la segura"
        );
        assert!(text.contains("se resolverá como «Mejor no»"), "{text}");
        let [q] = pending(&hub).try_into().unwrap();
        assert_eq!(q.expires_at_ms, Some(q.created_at_ms + 60_000));

        let mut events = hub.subscribe();
        // Antes del plazo no pasa nada.
        assert!(
            hub.expire_due_questions(q.created_at_ms + 59_999)
                .is_empty()
        );
        let mut done = hub.expire_due_questions(q.created_at_ms + 60_000);
        assert_eq!(done.len(), 1);
        let (expired, after) = done.remove(0);
        assert_eq!(expired.state, QuestionState::Expired);
        assert_eq!(expired.answer.as_deref(), Some("Mejor no"));
        assert_eq!(expired.answered_at_ms, Some(q.created_at_ms + 60_000));
        assert!(pending(&hub).is_empty());
        // Nadie esperaba: al bot le llega un mensaje y se lanza su turno.
        let After::RunTurn(job) = after else {
            panic!("se esperaba un turno")
        };
        assert_eq!(job.bot.id, coordi.id);
        assert_eq!(
            job.prompt.author,
            Author::System,
            "no se hace pasar por la persona"
        );
        assert!(
            job.prompt.text.contains("ha caducado sin respuesta")
                && job.prompt.text.contains("«Mejor no»"),
            "{}",
            job.prompt.text
        );
        let Event::QuestionExpired { question } = events.recv().await.unwrap() else {
            panic!("se esperaba question_expired")
        };
        assert_eq!(question, expired);
        // Ya no se puede responder, y no caduca dos veces.
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "Sí".into(),
                grant: None,
            })
            .await;
        assert!(
            matches!(r, Reply::Error { code: ErrorCode::Conflict, ref message, .. } if message.contains("caducado")),
            "{r:?}"
        );
        assert!(hub.expire_due_questions(i64::MAX).is_empty());
    }

    #[tokio::test]
    async fn a_waiting_call_gets_expired_and_never_yes() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let (text, data) = ask(
            &hub,
            &coordi,
            json!({"question": "¿Publico la versión?", "options": ["Aprobar", "Denegar"],
                   "timeout_s": 30, "expires_in_s": 1}),
        )
        .await;
        assert_eq!(data["status"], "expired", "{text}");
        assert_eq!(data["answer"], "Denegar");
        assert!(text.contains("caducado"), "{text}");
        let q = hub
            .question(data["question_id"].as_str().unwrap().parse().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(q.state, QuestionState::Expired);
        // Un «sí» no puede ser la respuesta al caducar, ni algo fuera de las opciones.
        for bad in [
            json!({"question": "¿Y?", "on_expiry": "Sí"}),
            json!({"question": "¿Y?", "options": ["Aprobar", "Denegar"], "on_expiry": "Aprobar"}),
            json!({"question": "¿Y?", "options": ["Aprobar", "Denegar"], "on_expiry": "Luego"}),
            json!({"question": "¿Y?", "expires_in_s": 0}),
            json!({"question": "¿Y?", "approval": {"action": " "}}),
        ] {
            err_result(hub.tools.call_as(&hub, &coordi, "ask_human", bad).await);
        }
    }

    /// Lanza un `ask_human` con aprobación y devuelve la pregunta que ve la persona.
    async fn ask_approval(
        hub: &Arc<Hub>,
        bot: &omabot_proto::Bot,
        question: &str,
        scope: &str,
    ) -> (Question, tokio::task::JoinHandle<Reply>) {
        let mut events = hub.subscribe();
        let call = {
            let (hub, bot) = (hub.clone(), bot.clone());
            let args = json!({"question": question, "options": ["Sí", "No"], "timeout_s": 10,
                              "approval": {"action": "Deploy_Preview", "scope": scope}});
            tokio::spawn(async move { hub.tools.call_as(&hub, &bot, "ask_human", args).await })
        };
        loop {
            if let Event::QuestionAsked { question } = events.recv().await.unwrap() {
                return (question, call);
            }
        }
    }

    #[tokio::test]
    async fn repeatable_approvals_require_a_decision_even_without_options() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        for options in [
            vec![],
            vec!["Activar la vista previa".into(), "Denegar".into()],
        ] {
            let (q, _) = hub
                .ask_human(
                    &bot,
                    "¿Activo la vista previa?".into(),
                    options,
                    Urgency::Normal,
                    Duration::ZERO,
                    AskOptions {
                        approval: Some(approval("preview", "proyecto/demo")),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert!(q.grantable);
            for answer in [
                "Sí, si acaba la prueba",
                "¿Sí?",
                "Sí, pero no ahora",
                "Luego",
            ] {
                for grant in [None, Some(GrantRequest::default())] {
                    let result = hub.answer_question(q.id, answer.into(), grant);
                    assert!(
                        matches!(result, Err((ErrorCode::BadRequest, _))),
                        "{answer}"
                    );
                    assert_eq!(
                        hub.question(q.id).unwrap().unwrap().state,
                        QuestionState::Pending
                    );
                }
                assert!(hub.check_grant(&q, answer).is_err(), "{answer}");
            }
            assert!(hub.check_grant(&q, "No").is_err());
            assert!(hub.list_grants(now_ms()).is_empty());
            if q.options.is_empty() {
                assert!(hub.check_grant(&q, "¡Sí!").is_ok());
                hub.answer_question(q.id, "No".into(), None).unwrap();
                assert_eq!(
                    hub.question(q.id).unwrap().unwrap().answer.as_deref(),
                    Some("No")
                );
            } else {
                let answer = &q.options[0];
                hub.answer_question(q.id, answer.clone(), Some(GrantRequest::default()))
                    .unwrap();
                let [grant] = hub.list_grants(now_ms()).try_into().unwrap();
                assert_eq!(&grant.answer, answer);
                assert_eq!(grant.approval.scope, "proyecto/demo");
                assert!(
                    hub.use_grant(bot.id, &grant.approval, None, &[], now_ms())
                        .is_none()
                );
            }
        }
    }

    #[tokio::test]
    async fn allow_for_this_session_covers_the_same_approval_until_revoked() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let (q, call) = ask_approval(&hub, &coordi, "¿Despliego la vista previa?", "o/r").await;
        assert!(q.grantable);
        assert_eq!(
            q.approval,
            Some(Approval {
                action: "deploy_preview".into(),
                scope: "o/r".into()
            })
        );
        // Una negativa no se concede (y la pregunta sigue pendiente).
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "No".into(),
                grant: Some(GrantRequest::default()),
            })
            .await;
        assert!(
            matches!(
                r,
                Reply::Error {
                    code: ErrorCode::BadRequest,
                    ..
                }
            ),
            "{r:?}"
        );
        let mut events = hub.subscribe();
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "Sí".into(),
                grant: Some(GrantRequest::default()),
            })
            .await;
        assert!(matches!(r, Reply::Question { .. }), "{r:?}");
        let (_, data) = ok_result(call.await.unwrap());
        assert_eq!(data["status"], "answered");
        let grants = loop {
            if let Event::GrantsChanged { grants } = events.recv().await.unwrap() {
                break grants;
            }
        };
        let [grant] = grants.try_into().unwrap();
        assert_eq!((grant.bot_id, grant.answer.as_str()), (coordi.id, "Sí"));
        assert_eq!(grant.expires_at_ms, None, "sin plazo: hasta reiniciar");

        // La siguiente igual no pregunta.
        let (text, data) = ask(
            &hub,
            &coordi,
            json!({"question": "¿Despliego otra vez?", "options": ["Sí", "No"],
                   "approval": {"action": "deploy_preview", "scope": "O/R"}}),
        )
        .await;
        assert_eq!(data["status"], "answered", "{text}");
        assert_eq!(data["granted"], true);
        assert_eq!(data["grant_id"], grant.id.to_string());
        assert!(pending(&hub).is_empty());
        let stored = hub
            .question(data["question_id"].as_str().unwrap().parse().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(stored.granted_by, Some(grant.id));
        let r = hub.handle(Request::ListGrants).await.0;
        let Reply::Grants { grants } = r else {
            panic!("{r:?}")
        };
        assert_eq!(grants[0].uses, 1);

        // Otro alcance u otro bot sí preguntan.
        let (_, data) = ask(
            &hub,
            &coordi,
            json!({"question": "¿Despliego?", "options": ["Sí", "No"], "timeout_s": 0,
                   "approval": {"action": "deploy_preview", "scope": "o/otro"}}),
        )
        .await;
        assert_eq!(data["status"], "pending");
        let other = hub.test_bot("Otro", &["coordination"]);
        let (_, data) = ask(
            &hub,
            &other,
            json!({"question": "¿Despliego?", "options": ["Sí", "No"], "timeout_s": 0,
                   "approval": {"action": "deploy_preview", "scope": "o/r"}}),
        )
        .await;
        assert_eq!(data["status"], "pending");

        // Revocada, vuelve a preguntar.
        let (r, _) = hub.handle(Request::RevokeGrant { id: grant.id }).await;
        assert_eq!(r, Reply::Grants { grants: vec![] });
        let (r, _) = hub.handle(Request::RevokeGrant { id: grant.id }).await;
        assert!(
            matches!(
                r,
                Reply::Error {
                    code: ErrorCode::NotFound,
                    ..
                }
            ),
            "{r:?}"
        );
        let (_, data) = ask(
            &hub,
            &coordi,
            json!({"question": "¿Despliego?", "options": ["Sí", "No"], "timeout_s": 0,
                   "approval": {"action": "deploy_preview", "scope": "o/r"}}),
        )
        .await;
        assert_eq!(data["status"], "pending");
    }

    #[tokio::test]
    async fn grants_with_a_ttl_expire_on_the_simulated_clock() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let (q, call) = ask_approval(&hub, &coordi, "¿Despliego?", "").await;
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "Sí".into(),
                grant: Some(GrantRequest {
                    ttl_s: Some(600),
                    ..Default::default()
                }),
            })
            .await;
        assert!(matches!(r, Reply::Question { .. }), "{r:?}");
        call.await.unwrap();
        let [grant] = hub.list_grants(now_ms()).try_into().unwrap();
        let until = grant.expires_at_ms.expect("con plazo");
        assert!(until - grant.created_at_ms == 600_000);
        assert_eq!(hub.list_grants(until - 1).len(), 1);
        assert!(hub.list_grants(until).is_empty());
        // Vencida, no cubre nada.
        let approval = q.approval.unwrap();
        assert!(
            hub.use_grant(coordi.id, &approval, Some("¿Despliego?"), &[], until + 1)
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_free_restart_question_cannot_claim_engine_semantics() {
        let hub = Hub::for_tests();
        let bot = hub.test_front();
        let (q, _) = hub
            .ask_human(
                &bot,
                "¿Reinicio el daemon?".into(),
                vec!["Sí".into(), "No".into()],
                Urgency::Normal,
                Duration::ZERO,
                AskOptions {
                    approval: Some(approval("tool:Bash", "cargo test")),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(!q.grantable);
        let Err((ErrorCode::BadRequest, why)) = hub.check_grant(&q, "Sí") else {
            panic!("el veto de la pregunta libre debe mantenerse");
        };
        assert!(why.contains("daemon"), "{why}");
    }

    #[tokio::test]
    async fn merging_is_never_granted() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let mut events = hub.subscribe();
        let call = {
            let (hub, coordi) = (hub.clone(), coordi.clone());
            tokio::spawn(async move {
                hub.tools
                    .call_as(
                        &hub,
                        &coordi,
                        "ask_human",
                        json!({"question": "¿Fusiono el PR #7?", "options": ["Sí", "No"],
                               "timeout_s": 10, "approval": {"action": "pr", "scope": "o/r"}}),
                    )
                    .await
            })
        };
        let q = loop {
            if let Event::QuestionAsked { question } = events.recv().await.unwrap() {
                break question;
            }
        };
        assert!(!q.grantable, "fusionar nunca admite concesión");
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "Sí".into(),
                grant: Some(GrantRequest::default()),
            })
            .await;
        assert!(
            matches!(r, Reply::Error { code: ErrorCode::BadRequest, ref message, .. } if message.contains("fusionar")),
            "{r:?}"
        );
        assert!(hub.list_grants(now_ms()).is_empty());
        // Sigue pendiente y se responde como siempre.
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "Sí".into(),
                grant: None,
            })
            .await;
        assert!(matches!(r, Reply::Question { .. }), "{r:?}");
        let (_, data) = ok_result(call.await.unwrap());
        assert_eq!(data["status"], "answered");
        assert!(data.get("granted").is_none());
        // Ni siquiera una concesión metida a mano cubre una fusión.
        let approval = q.approval.unwrap();
        ActiveGrant::replace(
            &mut lock(&hub.approvals.grants),
            Grant {
                id: Uuid::now_v7(),
                bot_id: coordi.id,
                task_id: None,
                approval: approval.clone(),
                answer: "Sí".into(),
                question_id: q.id,
                question: "x".into(),
                created_at_ms: 0,
                expires_at_ms: None,
                uses: 0,
            },
            None,
        );
        assert!(
            hub.use_grant(
                coordi.id,
                &approval,
                Some("¿Fusiono el PR #8?"),
                &[],
                now_ms()
            )
            .is_none()
        );
    }
}
