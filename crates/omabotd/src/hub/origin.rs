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
//! - Además de ese sí o no, el turno apunta **de dónde viene** lo leído
//!   ([`Read`](super::outflow::Read)), suyo o del bot que le hizo el encargo: lo mira la tabla
//!   de [`super::outflow`] para lo que saca datos fuera o usa un permiso ya concedido (#1665,
//!   #1653). Un turno del que no se conoce el origen se da por contaminado.
//! - **Denegar sin reintento** (#345): lo que la persona deniega en un turno se recuerda
//!   mientras dura ese turno. Si el bot lo vuelve a pedir igual (misma acción y alcance), se
//!   le deniega solo, sin otra tarjeta, y se le dice que no insista. El siguiente mensaje de la
//!   persona abre otro turno y la memoria empieza de cero.
//! - El origen va en el mensaje que abre el turno en la línea de tiempo y en las tarjetas de
//!   aprobación (`Question::origin`).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use omabot_proto::{BotId, TurnOrigin};

use super::outflow::{Read, Source};
use super::{Hub, TurnId, lock};

/// Herramientas del motor que traen texto de fuera.
const EXTERNAL_ENGINE_TOOLS: &[&str] = &["WebFetch", "WebSearch"];
/// Denegaciones que se recuerdan como mucho por turno.
const MAX_DENIED_PER_TURN: usize = 64;
/// Turnos que pueden esperar a empezar con lo leído ya apuntado.
const MAX_BORN: usize = 1024;
/// Lo que se dice de un turno en marcha del que no se apuntó el origen.
const UNKNOWN_ORIGIN: &str = "no se conoce el origen de este turno";
/// Cuánto vale lo que había leído el turno antes de la llamada que lo contamina: lo justo
/// para que su petición de permiso, que llega enseguida, se decida con ello.
const FRESH_TTL: Duration = Duration::from_secs(10);
/// Cuánto se guarda lo leído por un mensaje o un turno para quien lo herede más tarde.
const READING_KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Mensajes del canal cuyo autor cuenta al pasar la conversación a una sesión nueva.
const RECENT_INHERITED: usize = 40;
/// Permisos tardíos que se recuerdan como mucho.
const MAX_PERMITTED: usize = 256;

/// Lo que había leído el turno justo antes de la llamada del motor que lo ha contaminado
/// (#1665): esa misma llamada se decide con esto, no con lo que ella va a traer.
#[derive(Debug, Clone)]
struct Fresh {
    tool: String,
    detail: String,
    at: Instant,
    read: Read,
    tainted: Option<String>,
    sole: Option<String>,
}

/// Lo que se sabe del turno.
#[derive(Debug, Clone)]
struct TurnCtx {
    origin: TurnOrigin,
    request_message: Option<omabot_proto::MessageId>,
    native_permission_inputs: bool,
    /// Por qué está contaminado, si lo está.
    tainted: Option<String>,
    /// De dónde viene lo que ha leído, él o quien le hizo el encargo.
    read: Read,
    /// Cuántas veces ha leído algo privado o de un tercero.
    closed_reads: u32,
    /// Lo que la persona (o el Coordinador) ha denegado en este turno (#345): si se vuelve a
    /// pedir igual, se deniega solo, sin preguntar.
    denied: Vec<omabot_proto::Approval>,
    /// Salidas que la persona ha permitido en este turno (#1653): no se vuelven a preguntar.
    allowed: Vec<omabot_proto::Approval>,
    /// Canal en el que responde el turno: escribir ahí es responder, no sacar nada.
    channel: Option<omabot_proto::ChannelId>,
    /// El MCP externo del que sale todo lo leído de terceros, si es uno solo: volver a
    /// llamarlo no saca nada a un sitio nuevo.
    sole: Option<String>,
    fresh: Option<Fresh>,
    /// Llamadas del motor que el puente decidió antes de que llegara su aviso de uso.
    ahead: Vec<String>,
}

impl TurnCtx {
    fn new(origin: TurnOrigin, read: Read, tainted: Option<String>) -> Self {
        Self {
            origin,
            request_message: None,
            native_permission_inputs: false,
            tainted,
            read,
            closed_reads: 0,
            denied: Vec::new(),
            allowed: Vec::new(),
            channel: None,
            sole: None,
            fresh: None,
            ahead: Vec::new(),
        }
    }

    fn info(&self) -> TurnInfo {
        TurnInfo {
            origin: Some(self.origin),
            native_permission_inputs: self.native_permission_inputs,
            tainted: self.tainted.clone(),
            read: self.read,
            closed_reads: self.closed_reads,
            unknown: false,
            channel: self.channel,
            sole: self.sole.clone(),
        }
    }
}

/// Lo leído con lo que nace un turno que aún no ha empezado.
type Born = (Read, Option<String>);

/// Razón de la marca de un turno cuando no se pudo leer lo guardado.
const UNREADABLE_WHY: &str = "no se pudo comprobar qué había leído quien lo escribió";

/// Turnos en marcha y ajustes del modo desatendido.
pub(crate) struct Origins {
    turns: Mutex<HashMap<TurnId, TurnCtx>>,
    /// Se coge siempre después de `turns`.
    born: Mutex<BTreeMap<TurnId, Born>>,
    /// Salidas que la persona permitió tarde: el turno que abre su «sí» y qué permitió,
    /// acción y destino exactos.
    permitted: Mutex<Vec<(TurnId, omabot_proto::Approval)>>,
    strict: AtomicBool,
    wait: Mutex<Duration>,
}

impl Origins {
    pub(crate) fn new(policy: crate::config::UnattendedPolicy) -> Self {
        Self {
            turns: Mutex::new(HashMap::new()),
            born: Mutex::new(BTreeMap::new()),
            permitted: Mutex::new(Vec::new()),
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
    /// De dónde viene lo leído (ver [`super::outflow`]).
    pub read: Read,
    /// Cuántas veces ha leído algo privado o de un tercero: sube aunque ya hubiera leído de ahí.
    pub closed_reads: u32,
    /// Hay turno, pero no se apuntó quién lo lanzó: se trata como contaminado.
    pub unknown: bool,
    /// Canal en el que responde el turno.
    pub channel: Option<omabot_proto::ChannelId>,
    /// El único MCP externo del que sale lo leído de terceros, si es uno solo.
    pub sole: Option<String>,
}

impl TurnInfo {
    /// ¿Nadie delante?
    pub(crate) fn unattended(&self) -> bool {
        self.origin.is_some_and(TurnOrigin::is_unattended)
    }

    /// «turno de una rutina» (o nada si no se sabe).
    pub(crate) fn label(&self) -> Option<String> {
        if self.unknown {
            return Some("turno de origen desconocido".into());
        }
        self.origin.map(|o| format!("turno de {}", o.label()))
    }
}

/// De dónde trae texto cada lectura que contamina. Lo que no está aquí cuenta como de un
/// tercero: es lo más estricto sin llegar a datos privados.
pub(crate) fn source_of_tool(name: &str) -> Source {
    match name {
        "WebFetch" | "WebSearch" | "web_fetch" | "web_search" | "browser_read"
        | "browser_screenshot" => Source::Web,
        "issue_assign" | "issue_next" | "issue_read" | "pr_ci_log" | "pr_diff" | "pr_status" => {
            Source::Forge
        }
        "bot_await_turn" | "bot_transcript" | "session_search" | "skill_read" => Source::Home,
        "notes_read" => Source::Private,
        _ => Source::Third,
    }
}

/// Si la herramienta `tool` trae texto de fuera al iniciarse: de dónde y cómo se cuenta. No
/// están la salida local de git ni las lecturas de la forja que se evalúan al escanear su
/// resultado.
fn reads_outside(tool: &str) -> Option<(Source, String)> {
    let name = tool.rsplit("__").next().unwrap_or(tool);
    let external_mcp = tool.starts_with("mcp__") && !crate::timeline::is_omabot_tool(tool, "");
    if EXTERNAL_ENGINE_TOOLS.contains(&name)
        || (crate::injection::EXTERNAL_TOOLS.contains(&name)
            && (external_mcp
                || (name != "task_sync_base"
                    && !crate::injection::SCAN_TAINT_TOOLS.contains(&name))))
    {
        let source = if external_mcp {
            Source::Third
        } else {
            source_of_tool(name)
        };
        Some((source, format!("solicitó contenido de fuera con {name}")))
    } else if external_mcp {
        Some((Source::Third, "solicitó contenido externo con MCP".into()))
    } else {
        None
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
        lock(&self.hub.origins.born).remove(&self.turn);
        // El permiso tardío era para este turno: lo haya usado o no, se acaba con él.
        lock(&self.hub.origins.permitted).retain(|(t, _)| *t != self.turn);
    }
}

impl Hub {
    /// Apunta el origen de un turno que empieza. Un origen de fuera lo deja contaminado, y
    /// lo que se apuntó con [`Hub::born_reading`] antes de empezar, también.
    pub(super) fn begin_origin(&self, turn: TurnId, origin: TurnOrigin) {
        let mut tainted = origin
            .is_external()
            .then(|| format!("lo lanzó {}", origin.label()));
        let mut read = match origin {
            TurnOrigin::Event => Read::direct(Source::Forge),
            TurnOrigin::Api => Read::direct(Source::Third),
            _ => Read::NONE,
        };
        let mut turns = lock(&self.origins.turns);
        if let Some((more, why)) = lock(&self.origins.born).remove(&turn) {
            read = read.union(more);
            tainted = tainted.or(why);
        }
        let keep = (!read.is_empty() || tainted.is_some()).then(|| (read, tainted.clone()));
        let mut ctx = TurnCtx::new(origin, read, tainted);
        // Lo que la persona permitió tarde vale en este turno, que abrió su «sí», y solo en él.
        lock(&self.origins.permitted).retain(|(t, approval)| {
            if *t == turn {
                ctx.allowed.push(approval.clone());
            }
            *t != turn
        });
        turns.insert(turn, ctx);
        drop(turns);
        if let Some((read, why)) = keep {
            self.save_reading(turn, read, why.as_deref());
        }
    }

    /// Canal en el que responde el turno `turn`.
    pub(super) fn set_turn_channel(&self, turn: TurnId, channel: omabot_proto::ChannelId) {
        if let Some(ctx) = lock(&self.origins.turns).get_mut(&turn) {
            ctx.channel = Some(channel);
        }
    }

    /// Guarda lo leído por el turno o el mensaje `id` para quien lo herede cuando ya no esté
    /// en memoria: el turno que responde a ese mensaje, el que lo retoma tras un reinicio.
    pub(crate) fn save_reading(&self, id: uuid::Uuid, read: Read, why: Option<&str>) {
        // La marca que nace de no poder leer lo guardado no se guarda: es de ese fallo.
        let why = why.filter(|w| *w != UNREADABLE_WHY);
        if read.nothing_to_store() && why.is_none() {
            return;
        }
        let now = omabot_proto::now_ms();
        let why = why.map(|w| w.chars().take(300).collect::<String>());
        if let Err(e) =
            self.db(|s| s.add_reading(id, read.bits(), why.as_deref(), now, now - READING_KEEP_MS))
        {
            tracing::warn!(%id, "no se pudo guardar lo leído: {e}");
        }
    }

    /// Lo que guardó [`Hub::save_reading`]. Si no se puede leer, no se sabe qué había: cuenta
    /// como contenido de un tercero, nunca como «nada leído».
    pub(crate) fn stored_reading(&self, id: uuid::Uuid) -> Option<Born> {
        match self.db(|s| s.reading(id)) {
            Ok(found) => found.map(|(bits, why)| (Read::from_bits(bits, why.is_some()), why)),
            Err(e) => {
                tracing::warn!(%id, "no se pudo leer lo que se había leído: {e}");
                Some((Read::unreadable(), Some(UNREADABLE_WHY.into())))
            }
        }
    }

    /// Lo leído por el turno `turn`, esté en marcha o haya acabado ya. Un turno contaminado
    /// del que no se sabe qué leyó cuenta como de un tercero.
    fn reading_of(&self, turn: TurnId) -> Option<Born> {
        let live = lock(&self.origins.turns)
            .get(&turn)
            .map(|ctx| (ctx.read, ctx.tainted.clone()));
        let (read, why) = live
            .or_else(|| lock(&self.origins.born).get(&turn).cloned())
            .or_else(|| self.stored_reading(turn))?;
        if why.is_some() && read.is_empty() {
            return Some((read.union(Read::direct(Source::Third)), why));
        }
        Some((read, why))
    }

    /// El turno `turn` trae leído `read` desde que nace (#1665): el aviso que lo abre lleva
    /// texto de la forja, lo hereda de quien le hizo el encargo o reintenta un turno que ya lo
    /// había leído. Con `strict`, además, queda contaminado como si lo hubiera leído él. Vale
    /// tanto si el turno ya ha empezado como si aún no.
    pub(crate) fn born_reading(&self, turn: TurnId, read: Read, strict: Option<String>) {
        if read.is_empty() && strict.is_none() {
            return;
        }
        let mut turns = lock(&self.origins.turns);
        if let Some(ctx) = turns.get_mut(&turn) {
            ctx.read = ctx.read.union(read);
            if read.closed() {
                ctx.sole = None;
            }
            if ctx.tainted.is_none() {
                ctx.tainted = strict.clone();
            }
            drop(turns);
            self.save_reading(turn, read, strict.as_deref());
            return;
        }
        let mut born = lock(&self.origins.born);
        while born.len() >= MAX_BORN {
            born.pop_first();
        }
        let entry = born.entry(turn).or_default();
        entry.0 = entry.0.union(read);
        if entry.1.is_none() {
            entry.1 = strict;
        }
    }

    /// El turno `child`, que encarga el turno `parent`, hereda lo que este ha leído (#1665):
    /// siempre para la tabla de salidas y, si ese turno leyó **él mismo** una web, un tercero o
    /// algo privado, también como contaminación estricta. Lo que a `parent` le llegó de otro
    /// bot sigue contando para las salidas, pero no se reexporta como estricto: si no, una
    /// consulta web contaminaría en cadena a todo el equipo.
    pub(crate) fn inherit_read(&self, parent: TurnId, child: TurnId) {
        if parent == child {
            return;
        }
        let Some((read, _)) = self.reading_of(parent) else {
            return;
        };
        let strict = read
            .exports_strict()
            .then(|| format!("se lo encarga un bot que había leído {}", read.label()));
        self.born_reading(child, read.handed(), strict);
    }

    /// El turno `child` responde al mensaje `id`, trabaja la tarea `id` o lee como reciente
    /// el mensaje `id`: hereda lo que había leído quien lo escribió, igual que un encargo.
    pub(super) fn inherit_stored(&self, id: uuid::Uuid, child: TurnId) {
        if id == child {
            return;
        }
        let Some((read, _)) = self.stored_reading(id) else {
            return;
        };
        let strict = read
            .exports_strict()
            .then(|| format!("responde a un bot que había leído {}", read.label()));
        self.born_reading(child, read.handed(), strict);
    }

    /// El turno `child` recibe como contexto lo último dicho en el canal: hereda lo que
    /// habían leído los turnos de bots que lo escribieron.
    pub(super) fn inherit_recent(&self, channel: omabot_proto::ChannelId, child: TurnId) {
        for m in self
            .db(|s| s.recent_messages(channel, RECENT_INHERITED))
            .unwrap_or_default()
        {
            if matches!(m.author, omabot_proto::Author::Bot { .. }) {
                self.inherit_stored(m.id, child);
            } else if super::work_inbox::carries_outside(&m) {
                self.taint_from_order(child);
            }
        }
    }

    /// El turno en curso de `bot_id` recibe la respuesta del turno `other` (lo esperaba):
    /// hereda lo que ese turno leyó, sin rebajarlo a «de casa».
    pub(crate) fn learn_from_turn(&self, bot_id: BotId, other: TurnId) {
        if let Some(turn) = self.current_turn(bot_id) {
            self.inherit_read(other, turn);
        }
    }

    /// El turno `child` es del mismo bot que `parent` y sigue con su tarea: es el mismo
    /// trabajo en otro turno, así que sigue igual. Lo que leyó sigue siendo suyo (quien reciba
    /// después su texto queda tan contaminado como si no hubiera cambiado de turno) y es
    /// estricto solo si ya lo era, con la misma razón: leer sus notas y seguir no le hace
    /// preguntar por todo.
    pub(super) fn continue_read(&self, parent: TurnId, child: TurnId) {
        if parent == child {
            return;
        }
        if let Some((read, why)) = self.reading_of(parent) {
            self.born_reading(child, read, why);
        }
    }

    /// El turno `new` sigue el trabajo del turno `old` del mismo bot (lo cortó un reinicio, o
    /// continúa su tarea): sigue con lo mismo leído, como suyo, y igual de contaminado.
    pub(super) fn restore_reading(&self, old: TurnId, new: TurnId) {
        if let Some((read, why)) = self.reading_of(old) {
            self.born_reading(new, read, why);
        }
    }

    /// Conserva en el mensaje de un aviso la lectura de su turno causante.
    pub(super) fn save_notice_reading(&self, parent: TurnId, message: omabot_proto::MessageId) {
        if let Some((read, why)) = self.reading_of(parent) {
            self.save_reading(message, read, why.as_deref());
        }
    }

    /// Lo que el mensaje `id` deja escrito lo firma el turno en curso de `bot_id`: quien
    /// responda a ese mensaje hereda lo leído.
    pub(super) fn sign_message(&self, bot_id: BotId, id: omabot_proto::MessageId) {
        let Some((read, _)) = self.current_turn(bot_id).and_then(|t| self.reading_of(t)) else {
            return;
        };
        self.save_reading(id, read, None);
    }

    /// La persona ha permitido, tarde, una salida que se negó sin nadie delante, y su «sí»
    /// abre el turno `turn`: vale ahí para esa acción y ese destino exactos, y se borra al
    /// acabar ese turno, lo use o no.
    pub(super) fn permit_in_turn(&self, turn: TurnId, approval: omabot_proto::Approval) {
        if let Some(ctx) = lock(&self.origins.turns).get_mut(&turn) {
            if !ctx.allowed.contains(&approval) {
                ctx.allowed.push(approval);
            }
            return;
        }
        let mut permitted = lock(&self.origins.permitted);
        if permitted.len() >= MAX_PERMITTED {
            permitted.remove(0);
        }
        permitted.push((turn, approval));
    }

    /// Lo que hay que guardar de un turno para reintentarlo sin perder de dónde venía.
    pub(super) fn turn_provenance(&self, turn: TurnId) -> Option<String> {
        let turns = lock(&self.origins.turns);
        let ctx = turns.get(&turn)?;
        Some(
            serde_json::json!({
                "origin": ctx.origin.as_str(),
                "read": ctx.read.bits(),
                "why": ctx.tainted,
            })
            .to_string(),
        )
    }

    /// Lo que guardó [`Hub::turn_provenance`]. Si no se entiende, `None`: quien reintenta lo
    /// trata como contaminado.
    pub(super) fn parse_provenance(saved: &str) -> Option<(TurnOrigin, Read, Option<String>)> {
        let value: serde_json::Value = serde_json::from_str(saved).ok()?;
        let origin = TurnOrigin::parse(value.get("origin")?.as_str()?)?;
        let why: Option<String> = value
            .get("why")
            .and_then(|w| w.as_str())
            .map(|w| w.chars().take(300).collect());
        let bits = u16::try_from(value.get("read")?.as_u64()?).ok()?;
        let read = Read::from_bits(bits, why.is_some());
        Some((origin, read, why))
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

    /// ¿Ha nacido el turno `turn` contaminado, o con algo leído que no es de casa?
    pub(super) fn born_outside(&self, turn: TurnId) -> bool {
        lock(&self.origins.turns)
            .get(&turn)
            .is_some_and(|t| t.tainted.is_some() || t.read.outside())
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

    /// Origen y contaminación del turno en curso de un bot. Sin turno, lo que haya leído su
    /// sesión en la terminal (vacío si tampoco la hay). Con turno pero sin origen apuntado, no
    /// se sabe de dónde viene: se da por contaminado, para que un olvido no lo deje limpio.
    pub(crate) fn turn_info(&self, bot_id: BotId) -> TurnInfo {
        let Some(turn) = self.current_turn(bot_id) else {
            let (read, tainted) = self.terminal_reading(bot_id);
            return TurnInfo {
                tainted,
                read,
                ..TurnInfo::default()
            };
        };
        lock(&self.origins.turns)
            .get(&turn)
            .map(TurnCtx::info)
            .unwrap_or_else(Self::unknown_info)
    }

    fn unknown_info() -> TurnInfo {
        TurnInfo {
            origin: None,
            native_permission_inputs: false,
            tainted: Some(UNKNOWN_ORIGIN.into()),
            read: Read::direct(Source::Third),
            closed_reads: 0,
            unknown: true,
            channel: None,
            sole: None,
        }
    }

    /// Como [`Hub::turn_info`], para decidir en el puente la llamada del motor `tool`: si esa
    /// misma llamada es la que acaba de contaminar el turno (su aviso de uso llega antes que
    /// su petición de permiso), se decide con lo leído **antes** de ella. Así la primera
    /// página no se juzga como ya leída ni el primer MCP se bloquea a sí mismo.
    pub(crate) fn turn_info_before(
        &self,
        bot_id: BotId,
        tool: &str,
        input: &serde_json::Value,
    ) -> TurnInfo {
        let Some(turn) = self.current_turn(bot_id) else {
            return self.turn_info(bot_id);
        };
        let mut turns = lock(&self.origins.turns);
        let Some(ctx) = turns.get_mut(&turn) else {
            return Self::unknown_info();
        };
        let mut info = ctx.info();
        // El aviso de uso puede traer la dirección recortada: basta con su principio.
        let url: Option<String> = input
            .get("url")
            .and_then(serde_json::Value::as_str)
            .map(|u| u.chars().take(60).collect());
        let matches = ctx.fresh.as_ref().is_some_and(|f| {
            f.tool == tool
                && f.at.elapsed() < FRESH_TTL
                && url.as_ref().is_none_or(|u| f.detail.contains(u.as_str()))
        });
        if matches {
            if let Some(f) = ctx.fresh.take() {
                info.read = f.read;
                info.tainted = f.tainted;
                info.sole = f.sole;
            }
        } else if reads_outside(tool).is_some() && ctx.ahead.len() < MAX_DENIED_PER_TURN {
            // El aviso de uso de esta llamada aún no ha llegado: cuando llegue, no deja nada
            // para la siguiente.
            ctx.ahead.push(tool.to_owned());
        }
        info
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
    /// de tiempo). Sin decir de dónde viene lo leído, cuenta como de un tercero.
    pub(crate) fn taint_turn(&self, bot_id: BotId, why: &str) {
        self.taint_turn_from(bot_id, Source::Third, why);
    }

    /// Como [`Hub::taint_turn`], diciendo de dónde viene lo leído. Sin turno, lo apunta la
    /// sesión que el bot tenga en la terminal.
    pub(crate) fn taint_turn_from(&self, bot_id: BotId, source: Source, why: &str) {
        let Some(turn) = self.current_turn(bot_id) else {
            self.taint_terminal(bot_id, source, why);
            return;
        };
        self.taint_turn_id(bot_id, turn, source, why);
    }

    /// La salida de una lectura asíncrona solo puede contaminar el turno que la pidió.
    pub(super) fn taint_turn_id(&self, bot_id: BotId, turn: TurnId, source: Source, why: &str) {
        self.taint_with(bot_id, turn, source, why, None, None);
    }

    /// `server`: el MCP externo del que viene lo leído. `call`: la llamada del motor (nombre
    /// y argumentos) que lo trae, para decidirla con lo leído antes de ella.
    fn taint_with(
        &self,
        bot_id: BotId,
        turn: TurnId,
        source: Source,
        why: &str,
        server: Option<&str>,
        call: Option<(&str, &str)>,
    ) {
        if self.current_turn(bot_id) != Some(turn) {
            return;
        }
        let first = {
            let mut turns = lock(&self.origins.turns);
            match turns.get_mut(&turn) {
                Some(t) => {
                    let before = (t.read, t.tainted.clone(), t.sole.clone());
                    let was_closed = t.read.closed();
                    t.read = t.read.union(Read::direct(source));
                    if Read::of(source).closed() {
                        t.closed_reads = t.closed_reads.saturating_add(1);
                        t.sole = match (was_closed, server) {
                            (false, Some(s)) => Some(s.to_owned()),
                            (true, Some(s)) if t.sole.as_deref() == Some(s) => t.sole.take(),
                            _ => None,
                        };
                    }
                    let first = t.tainted.is_none();
                    if first {
                        t.tainted = Some(why.to_owned());
                    }
                    if let Some((tool, detail)) = call {
                        if let Some(i) = t.ahead.iter().position(|a| a == tool) {
                            // El puente ya decidió esta llamada con lo de antes.
                            t.ahead.remove(i);
                        } else if first || before.0 != t.read {
                            t.fresh = Some(Fresh {
                                tool: tool.to_owned(),
                                detail: detail.to_owned(),
                                at: Instant::now(),
                                read: before.0,
                                tainted: before.1,
                                sole: before.2,
                            });
                        }
                    }
                    first
                }
                None => {
                    // No debería pasar. Queda dicho y, desde aquí, este turno pregunta.
                    tracing::error!(bot = %bot_id, turn = %turn, "turno sin origen al contaminarse");
                    turns.insert(
                        turn,
                        TurnCtx::new(
                            TurnOrigin::System,
                            Read::direct(source).union(Read::direct(Source::Third)),
                            Some(why.to_owned()),
                        ),
                    );
                    true
                }
            }
        };
        self.save_reading(turn, Read::direct(source), Some(why));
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

    /// Apunta que la persona ha permitido la salida `approval` en el turno en curso (#1653).
    pub(crate) fn remember_allowed(&self, bot_id: BotId, approval: &omabot_proto::Approval) {
        let Some(turn) = self.current_turn(bot_id) else {
            return;
        };
        if let Some(t) = lock(&self.origins.turns).get_mut(&turn)
            && !t.allowed.contains(approval)
            && t.allowed.len() < MAX_DENIED_PER_TURN
        {
            t.allowed.push(approval.clone());
        }
    }

    /// ¿Ha permitido ya la persona la salida `approval` en el turno en curso?
    pub(crate) fn allowed_in_turn(&self, bot_id: BotId, approval: &omabot_proto::Approval) -> bool {
        let Some(turn) = self.current_turn(bot_id) else {
            return false;
        };
        lock(&self.origins.turns)
            .get(&turn)
            .is_some_and(|t| t.allowed.contains(approval))
    }

    /// Turno en curso de un bot.
    pub(super) fn current_turn(&self, bot_id: BotId) -> Option<TurnId> {
        self.turn_of(bot_id).0
    }

    /// Contamina al iniciar una lectura externa, salvo la salida local de git
    /// y las lecturas de forja vinculadas a una tarea que se evalúan al escanear su resultado.
    pub(crate) fn note_tool_for_taint(&self, bot_id: BotId, tool: &str) {
        self.note_call_for_taint(bot_id, tool, None);
    }

    /// Como [`Hub::note_tool_for_taint`], para el aviso de uso de una herramienta del motor:
    /// con sus argumentos, la petición de permiso de esa misma llamada se decide con lo
    /// leído antes de ella ([`Hub::turn_info_before`]).
    pub(crate) fn note_engine_tool_for_taint(&self, bot_id: BotId, tool: &str, detail: &str) {
        self.note_call_for_taint(bot_id, tool, Some(detail));
    }

    fn note_call_for_taint(&self, bot_id: BotId, tool: &str, detail: Option<&str>) {
        let name = tool.rsplit("__").next().unwrap_or(tool);
        let external_mcp = tool.starts_with("mcp__") && !crate::timeline::is_omabot_tool(tool, "");
        if name == "notes_read" && !external_mcp {
            // Las notas son de la persona: no la contaminan como un texto de cualquiera,
            // pero lo que salga después lleva datos suyos.
            if let Some(turn) = self.current_turn(bot_id) {
                self.born_reading(turn, Read::direct(Source::Private), None);
            } else {
                self.taint_terminal(bot_id, Source::Private, "leyó notas de la persona");
            }
            return;
        }
        let Some((source, why)) = reads_outside(tool) else {
            return;
        };
        let Some(turn) = self.current_turn(bot_id) else {
            self.taint_terminal(bot_id, source, &why);
            return;
        };
        let server = super::outflow::mcp_server(tool);
        self.taint_with(
            bot_id,
            turn,
            source,
            &why,
            server,
            detail.map(|d| (tool, d)),
        );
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

    #[cfg(test)]
    pub(crate) fn set_turn_channel_for_tests(
        &self,
        turn: TurnId,
        channel: omabot_proto::ChannelId,
    ) {
        self.set_turn_channel(turn, channel);
    }

    /// Olvida el turno `turn`, como al acabar (tests).
    #[cfg(test)]
    pub(crate) fn forget_turn_for_tests(&self, turn: TurnId) {
        lock(&self.origins.turns).remove(&turn);
    }

    /// Lo leído con lo que nace o corre el turno `turn` (tests).
    #[cfg(test)]
    pub(crate) fn reading_for_tests(&self, turn: TurnId) -> Option<(Read, Option<String>)> {
        let turns = lock(&self.origins.turns);
        turns
            .get(&turn)
            .map(|t| (t.read, t.tainted.clone()))
            .or_else(|| lock(&self.origins.born).get(&turn).cloned())
    }

    /// Hace como si `bot` estuviera en un turno de `origin` (tests del puente de permisos, que
    /// llaman a las herramientas sin lanzar un turno). Devuelve su id.
    #[cfg(test)]
    /// Un turno de `bot` que trabaja la tarea `task`: hereda lo escrito en ella (tests).
    #[cfg(test)]
    pub(crate) fn task_turn_for_tests(&self, bot: &omabot_proto::Bot, task: uuid::Uuid) -> TurnId {
        let turn = self.fake_turn(bot, TurnOrigin::System);
        self.inherit_stored(task, turn);
        turn
    }

    /// Da origen a un turno de prueba ya abierto: sin origen contaría como contaminado.
    #[cfg(test)]
    pub(crate) fn origin_for_tests(&self, turn: TurnId, origin: TurnOrigin) {
        self.begin_origin(turn, origin);
    }

    #[cfg(test)]
    pub(crate) fn fake_turn(&self, bot: &omabot_proto::Bot, origin: TurnOrigin) -> TurnId {
        let turn = uuid::Uuid::now_v7();
        self.begin_origin(turn, origin);
        self.set_current_turn_for_tests(bot.id, turn);
        turn
    }
}
