//! Origen y contaminación de los turnos (#342).
//!
//! - Cada turno sabe quién lo lanzó ([`TurnOrigin`]): la persona en el chat, otro bot, una
//!   rutina, una ronda, un suceso de la forja, una reanudación o un aviso del daemon. Se fija
//!   al crear el [`TurnJob`](super::TurnJob) y vive en memoria mientras dura el turno.
//! - Un turno es **desatendido** si nadie está delante ([`TurnOrigin::is_unattended`]): lo que
//!   pediría permiso no se queda esperando. Con `OMABOT_UNATTENDED=strict` se deniega al
//!   momento; si no, se espera como mucho `OMABOT_UNATTENDED_APPROVAL_S` segundos (120 por
//!   defecto; ver `crate::config::UnattendedPolicy`) y luego se deniega con aviso. En los dos casos la tarjeta se queda en la bandeja:
//!   si la persona la permite más tarde, al bot le llega en otro turno (de la persona) y lo
//!   puede reintentar.
//! - Un turno queda **contaminado** cuando trae o lee contenido de fuera (un suceso de la
//!   forja, una web, una issue o un PR) o el escáner avisa de la CI de la tarea:
//!   desde ahí, las reglas `allow` no permiten solas
//!   órdenes de shell ni ediciones que lleguen al puente, y no valen las concesiones de sesión
//!   ni «siempre». La línea de tiempo lo apunta.
//! - **Denegar sin reintento** (#345): lo que la persona deniega en un turno se recuerda
//!   mientras dura ese turno. Si el bot lo vuelve a pedir igual (misma acción y alcance), se
//!   le deniega solo, sin otra tarjeta, y se le dice que no insista. El siguiente mensaje de la
//!   persona abre otro turno y la memoria empieza de cero.
//! - El origen va en el mensaje que abre el turno en la línea de tiempo y en las tarjetas de
//!   aprobación (`Question::origin`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use omabot_proto::{BotId, TurnOrigin};

use super::{Hub, TurnId, lock};

/// Herramientas del motor que traen texto de fuera.
const EXTERNAL_ENGINE_TOOLS: &[&str] = &["WebFetch", "WebSearch"];
/// Denegaciones que se recuerdan como mucho por turno.
const MAX_DENIED_PER_TURN: usize = 64;

/// Lo que se sabe del turno.
#[derive(Debug, Clone)]
struct TurnCtx {
    origin: TurnOrigin,
    request_message: Option<omabot_proto::MessageId>,
    native_permission_inputs: bool,
    /// Por qué está contaminado, si lo está.
    tainted: Option<String>,
    /// Lo que la persona (o el Coordinador) ha denegado en este turno (#345): si se vuelve a
    /// pedir igual, se deniega solo, sin preguntar.
    denied: Vec<omabot_proto::Approval>,
}

/// Turnos en marcha y ajustes del modo desatendido.
pub(crate) struct Origins {
    turns: Mutex<HashMap<TurnId, TurnCtx>>,
    strict: AtomicBool,
    wait: Mutex<Duration>,
}

impl Origins {
    pub(crate) fn new(policy: crate::config::UnattendedPolicy) -> Self {
        Self {
            turns: Mutex::new(HashMap::new()),
            strict: AtomicBool::new(policy.strict),
            wait: Mutex::new(policy.wait),
        }
    }
}

/// Lo que el puente de permisos necesita saber del turno en curso de un bot.
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnInfo {
    pub origin: Option<TurnOrigin>,
    pub native_permission_inputs: bool,
    pub tainted: Option<String>,
}

impl TurnInfo {
    /// ¿Nadie delante?
    pub(crate) fn unattended(&self) -> bool {
        self.origin.is_some_and(TurnOrigin::is_unattended)
    }

    /// «turno de una rutina» (o nada si no se sabe).
    pub(crate) fn label(&self) -> Option<String> {
        self.origin.map(|o| format!("turno de {}", o.label()))
    }
}

/// Olvida el turno al acabar `run_turn` (también si se aborta).
pub(super) struct OriginGuard<'a> {
    pub(super) hub: &'a Hub,
    pub(super) turn: TurnId,
}

impl Drop for OriginGuard<'_> {
    fn drop(&mut self) {
        lock(&self.hub.origins.turns).remove(&self.turn);
    }
}

impl Hub {
    /// Apunta el origen de un turno que empieza. Un origen de fuera lo deja contaminado.
    pub(super) fn begin_origin(&self, turn: TurnId, origin: TurnOrigin) {
        let tainted = origin
            .is_external()
            .then(|| format!("lo lanzó {}", origin.label()));
        lock(&self.origins.turns).insert(
            turn,
            TurnCtx {
                origin,
                request_message: None,
                native_permission_inputs: false,
                tainted,
                denied: Vec::new(),
            },
        );
    }

    pub(crate) fn set_approval_request_message(&self, turn: TurnId, id: omabot_proto::MessageId) {
        if let Some(ctx) = lock(&self.origins.turns).get_mut(&turn) {
            ctx.request_message = Some(id);
        }
    }

    pub(crate) fn set_native_permission_inputs(&self, turn: TurnId) {
        if let Some(ctx) = lock(&self.origins.turns).get_mut(&turn) {
            ctx.native_permission_inputs = true;
        }
    }

    /// Las garantías de los argumentos nativos y el proceso de edición son del
    /// adaptador anterior. Las denegaciones, el origen y la contaminación son del turno.
    pub(super) fn reset_engine_authority(&self, turn: TurnId) {
        if let Some(ctx) = lock(&self.origins.turns).get_mut(&turn) {
            ctx.native_permission_inputs = false;
        }
        if let Some(entry) = lock(&self.turns).get_mut(&turn) {
            entry.edit_scope = None;
        }
    }

    pub(super) fn approval_request_text(&self, turn: TurnId) -> Option<String> {
        let id = lock(&self.origins.turns).get(&turn)?.request_message?;
        let message = self.db(|s| s.get_message(id)).ok()??;
        if !matches!(message.author, omabot_proto::Author::Human) {
            return None;
        }
        let text: String = message.text.chars().take(4000).collect();
        Some(crate::injection::approval_text(&self.redact(&text)).0)
    }

    /// Origen de un turno en marcha.
    pub(crate) fn turn_origin(&self, turn: TurnId) -> Option<TurnOrigin> {
        lock(&self.origins.turns).get(&turn).map(|t| t.origin)
    }

    pub(super) fn clean_person_turn(&self, turn: TurnId) -> bool {
        lock(&self.origins.turns)
            .get(&turn)
            .is_some_and(|t| t.origin == TurnOrigin::Person && t.tainted.is_none())
    }

    /// Origen y contaminación del turno en curso de un bot (vacío si no está en un turno).
    pub(crate) fn turn_info(&self, bot_id: BotId) -> TurnInfo {
        let Some(turn) = self.current_turn(bot_id) else {
            return TurnInfo::default();
        };
        lock(&self.origins.turns)
            .get(&turn)
            .map(|t| TurnInfo {
                origin: Some(t.origin),
                native_permission_inputs: t.native_permission_inputs,
                tainted: t.tainted.clone(),
            })
            .unwrap_or_default()
    }

    /// Fija el punto de decisión frente a una contaminación o denegación concurrente.
    /// No se espera al motor con el lock cogido.
    pub(super) fn with_clean_review_turn<T>(
        &self,
        bot: BotId,
        turn: TurnId,
        approval: &omabot_proto::Approval,
        decide: impl FnOnce() -> T,
    ) -> Option<T> {
        self.with_clean_origin_turn(bot, turn, approval, TurnOrigin::Person, decide)
    }

    pub(super) fn with_clean_origin_turn<T>(
        &self,
        bot: BotId,
        turn: TurnId,
        approval: &omabot_proto::Approval,
        origin: TurnOrigin,
        decide: impl FnOnce() -> T,
    ) -> Option<T> {
        if self.current_turn(bot) != Some(turn)
            || self.cancel_signal(turn).is_some_and(|c| *c.borrow())
        {
            return None;
        }
        let turns = lock(&self.origins.turns);
        let current = turns.get(&turn)?;
        (current.origin == origin
            && current.tainted.is_none()
            && !current.denied.contains(approval))
        .then(decide)
    }

    /// Marca el turno en curso del bot como contaminado (la primera vez lo apunta en la línea
    /// de tiempo).
    pub(crate) fn taint_turn(&self, bot_id: BotId, why: &str) {
        let Some(turn) = self.current_turn(bot_id) else {
            return;
        };
        self.taint_turn_id(bot_id, turn, why);
    }

    /// La salida de una lectura asíncrona solo puede contaminar el turno que la pidió.
    pub(super) fn taint_turn_id(&self, bot_id: BotId, turn: TurnId, why: &str) {
        if self.current_turn(bot_id) != Some(turn) {
            return;
        }
        let first = {
            let mut turns = lock(&self.origins.turns);
            match turns.get_mut(&turn) {
                Some(t) if t.tainted.is_none() => {
                    t.tainted = Some(why.to_owned());
                    true
                }
                Some(_) => false,
                None => {
                    // No debería pasar. Queda dicho y, desde aquí, este turno pregunta.
                    tracing::error!(bot = %bot_id, turn = %turn, "turno sin origen al contaminarse");
                    turns.insert(
                        turn,
                        TurnCtx {
                            origin: TurnOrigin::System,
                            request_message: None,
                            native_permission_inputs: false,
                            tainted: Some(why.to_owned()),
                            denied: Vec::new(),
                        },
                    );
                    true
                }
            }
        };
        if first {
            tracing::info!(bot = %bot_id, turn = %turn, "turno contaminado: {why}");
            self.record_notice(
                bot_id,
                &format!(
                    "Turno contaminado: {why}. Desde aquí, las órdenes y ediciones que lleguen al \
                     puente de permisos se preguntan aunque una regla las permita."
                ),
            );
        }
    }

    /// Apunta que en el turno en curso de `bot_id` se ha denegado `approval` (#345).
    pub(crate) fn remember_denial(&self, bot_id: BotId, approval: &omabot_proto::Approval) {
        let Some(turn) = self.current_turn(bot_id) else {
            return;
        };
        if let Some(t) = lock(&self.origins.turns).get_mut(&turn)
            && !t.denied.contains(approval)
            && t.denied.len() < MAX_DENIED_PER_TURN
        {
            t.denied.push(approval.clone());
        }
    }

    /// ¿Se ha denegado ya `approval` en el turno en curso de `bot_id`?
    pub(crate) fn denied_in_turn(&self, bot_id: BotId, approval: &omabot_proto::Approval) -> bool {
        let Some(turn) = self.current_turn(bot_id) else {
            return false;
        };
        lock(&self.origins.turns)
            .get(&turn)
            .is_some_and(|t| t.denied.contains(approval))
    }

    /// Turno en curso de un bot.
    pub(super) fn current_turn(&self, bot_id: BotId) -> Option<TurnId> {
        self.turn_of(bot_id).0
    }

    /// Contamina al iniciar una lectura externa, salvo la salida local de git
    /// y las lecturas de forja vinculadas a una tarea que se evalúan al escanear su resultado.
    pub(crate) fn note_tool_for_taint(&self, bot_id: BotId, tool: &str) {
        let name = tool.rsplit("__").next().unwrap_or(tool);
        let external_mcp = tool.starts_with("mcp__") && !crate::timeline::is_omabot_tool(tool, "");
        if EXTERNAL_ENGINE_TOOLS.contains(&name)
            || (crate::injection::EXTERNAL_TOOLS.contains(&name)
                && (external_mcp
                    || (name != "task_sync_base"
                        && !crate::injection::SCAN_TAINT_TOOLS.contains(&name))))
        {
            self.taint_turn(bot_id, &format!("solicitó contenido de fuera con {name}"));
        } else if external_mcp {
            self.taint_turn(bot_id, "solicitó contenido externo con MCP");
        }
    }

    /// Modo estricto del turno desatendido.
    pub(crate) fn unattended_strict(&self) -> bool {
        self.origins.strict.load(Ordering::Relaxed)
    }

    /// Cuánto espera un turno desatendido (cero en modo estricto).
    pub(crate) fn unattended_wait(&self) -> Duration {
        if self.unattended_strict() {
            Duration::ZERO
        } else {
            *lock(&self.origins.wait)
        }
    }

    /// Ajustes del modo desatendido (tests).
    #[cfg(test)]
    pub(crate) fn set_unattended(&self, strict: bool, wait: Duration) {
        self.origins.strict.store(strict, Ordering::Relaxed);
        *lock(&self.origins.wait) = wait;
    }

    /// Hace como si `bot` estuviera en un turno de `origin` (tests del puente de permisos, que
    /// llaman a las herramientas sin lanzar un turno). Devuelve su id.
    #[cfg(test)]
    pub(crate) fn fake_turn(&self, bot: &omabot_proto::Bot, origin: TurnOrigin) -> TurnId {
        let turn = uuid::Uuid::now_v7();
        self.begin_origin(turn, origin);
        self.set_current_turn_for_tests(bot.id, turn);
        turn
    }
}
