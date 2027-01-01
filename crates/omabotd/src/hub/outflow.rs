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
use super::{AskOptions, AskOutcome, Hub, TurnId, lock};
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
    (Source::Home, "mensajes de otro bot o textos de tu equipo"),
    (
        Source::Forge,
        "textos del proyecto que puede haber escrito cualquiera",
    ),
    (Source::Web, "una web pública"),
    (Source::Third, "contenido de un servicio externo"),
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
/// Trae un encargo de la bandeja con texto ajeno (#1777). No es una fuente ni cambia la tabla: se
/// suma a lo leído, se conserve la razón que se conserve, para que lo herede quien reciba después
/// ese texto en un relevo de sesión o en un resumen.
const ORDER: u16 = 1 << 5;
/// Solo en lo guardado: lo escribió una versión que apunta [`ORDER`]. Sin ella no se sabe.
const MARKED: u16 = 1 << 6;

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

    /// Lo leído, con la marca de que trae un encargo de la bandeja con texto ajeno.
    pub(crate) fn with_order(self) -> Self {
        Read(self.0 | ORDER)
    }

    /// ¿Trae un encargo de la bandeja con texto ajeno, o no se pudo comprobar?
    pub(crate) fn carries_order(self) -> bool {
        self.0 & (ORDER | UNSURE) != 0
    }

    /// Lo mismo, visto por el turno al que le llega el texto: ya no lo ha leído él.
    pub(crate) fn handed(self) -> Self {
        Read(self.0 & (SOURCES | UNSURE | ORDER))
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

    /// ¿No hay nada que guardar? La marca que nace de un error de lectura no cuenta.
    pub(crate) fn nothing_to_store(self) -> bool {
        self.0 & !UNSURE == 0
    }

    /// Lo que se guarda: sin la marca que nace de un error de lectura.
    pub(crate) fn bits(self) -> u16 {
        self.0 & !UNSURE | MARKED
    }

    /// De un valor guardado: los bits que no se conocen no cuentan. Si es de una versión que no
    /// apuntaba los encargos y consta contaminado (`tainted`), se da por hecho que traía uno.
    pub(crate) fn from_bits(bits: u16, tainted: bool) -> Self {
        let read = Read(bits & (SOURCES | SOURCES << 8 | ORDER));
        if tainted && bits & MARKED == 0 {
            read.with_order()
        } else {
            read
        }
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

    /// Lo leído que no es de casa, con los nombres del protocolo (`BotDesign::outside`).
    pub(crate) fn outside_kinds(self) -> impl Iterator<Item = &'static str> {
        [
            (Source::Forge, "project"),
            (Source::Web, "web"),
            (Source::Third, "service"),
            (Source::Private, "private"),
        ]
        .into_iter()
        .filter(move |(source, _)| self.has(*source))
        .map(|(_, kind)| kind)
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
    /// Solo le llega a la persona: una tarjeta o propuesta que decide ella, o su bandeja de trabajo.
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
    "design_propose",
    "instructions_propose",
    "question_escalate",
    "routine_propose",
    "secret_request",
    "skill_propose",
    "suggestion_propose",
    "user_profile_propose",
    // Su lista de la bandeja de trabajo (#1777), por decisión de la persona: ninguna herramienta de
    // bots la lee y le basta el permiso que le dio en su ficha. Queda guardada como una respuesta en
    // el chat, que tampoco pregunta: un proceso con la cuenta de la persona podría leer las dos.
    "work_inbox_publish",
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

/// Una entrega permitida: ese contenido, con su historia, a esos sitios y en ese turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Delivery {
    turn: TurnId,
    task: omabot_proto::TaskId,
    /// Todo lo que decide adónde va, para comparar.
    place: String,
    /// El sitio del código, visto una sola vez: lo que dice la tarjeta es de este.
    destination: crate::devgit::PushDestination,
    /// Dónde queda la propuesta, para leerlo.
    proposal_at: String,
    /// Lo que el turno había leído: con algo nuevo, el texto de la propuesta podría llevarlo.
    read: String,
    content: crate::devgit::Approved,
}

/// Por qué pregunta algo en modo Autónomo.
#[derive(Clone, Copy)]
enum Alone {
    /// Parte de la entrega de esta tarea.
    Delivery(omabot_proto::TaskId),
    Other,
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
            Act::Forge => "escribir en GitHub o Gitea",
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

/// Lo que concede de verdad un «Permitir», según lo que guarda la huella de cada acción.
/// `exact`: la dirección o la búsqueda se recuerdan enteras.
fn repeats(tool: &str, act: &Act, exact: bool, target: &str, args: &Value) -> &'static str {
    match (tool, act) {
        (_, Act::Search(_)) => "podrá repetir esta misma búsqueda, y ninguna otra,",
        (_, Act::Internet(_)) if exact => {
            "podrá volver a abrir esta misma dirección, y ninguna otra,"
        }
        (_, Act::Internet(_)) => "podrá abrir también otras páginas de ese sitio",
        ("browser_click", _) => "podrá seguir pulsando en el navegador, también en otras páginas,",
        ("browser_write", _) => {
            "podrá seguir escribiendo en el navegador, otros textos y en otras páginas,"
        }
        ("task_commit_push", _) => "podrá subir más cambios de código al mismo sitio,",
        ("issue_update", _) => "podrá repetir ese paso en esa misma tarea, también con otro texto,",
        ("issue_assign", _)
            if args
                .get("repo")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty()) =>
        {
            "podrá encargar también otras tareas, incluso a otros bots,"
        }
        ("issue_assign", _) => "podrá encargar también otras tareas al mismo bot,",
        ("pr_review", _)
            if args
                .get("repo")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty()) =>
        {
            "podrá publicar otras revisiones, también de otros cambios,"
        }
        ("pr_review", _)
            if args
                .get("task_id")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty()) =>
        {
            "podrá publicar otras revisiones de esa misma tarea,"
        }
        ("pr_review", _) => "podrá publicar otras revisiones, también de otros cambios,",
        (_, Act::Forge) if !target.is_empty() => {
            "podrá repetirlo ahí mismo, también con otro contenido,"
        }
        (_, Act::Forge) => {
            "podrá repetirlo, también con otro contenido o en otro de sus proyectos,"
        }
        _ => "podrá repetirlo, también con otro contenido,",
    }
}

/// Un dato que va entre «…»: en una línea y sin comillas que cierren la cita antes de tiempo
/// («Portada». omaBOT recomienda permitirlo. «Fin»).
pub(crate) fn inner(text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|c| match c {
            '«' | '»' | '“' | '”' | '„' | '‟' | '"' | '‹' | '›' | '《' | '》' | '≪' | '≫' => {
                '\''
            }
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Un texto que ha escrito el bot, entre comillas y en una línea: es un dato, no voz de omaBOT.
fn quoted(text: &str) -> String {
    const MAX: usize = 200;
    let line = inner(text);
    let short: String = line.chars().take(MAX).collect();
    let dots = if line.chars().count() > MAX {
        "…"
    } else {
        ""
    };
    format!("«{short}{dots}»")
}

/// «personalidad, instrucciones y permisos»: qué partes toca una propuesta de `bot_update`.
fn changed_parts(args: &Value) -> String {
    let has = |keys: &[&str]| {
        keys.iter().any(|key| match args.get(*key) {
            Some(Value::String(_)) => true,
            Some(Value::Array(list)) => !list.is_empty(),
            _ => false,
        })
    };
    let parts: Vec<&str> = [
        (&["soul"][..], "personalidad"),
        (&["instructions"], "instrucciones"),
        (&["add_capabilities", "remove_capabilities"], "herramientas"),
        (&["add_permissions", "remove_permissions"], "permisos"),
        (&["engine", "model"], "IA que usa"),
    ]
    .into_iter()
    .filter(|(keys, _)| has(keys))
    .map(|(_, name)| name)
    .collect();
    match parts.split_last() {
        None => String::new(),
        Some((last, [])) => format!(" ({last})"),
        Some((last, rest)) => format!(" ({} y {last})", rest.join(", ")),
    }
}

impl Hub {
    /// El nombre del bot como dato: lo puede haber elegido otro bot al crearlo.
    fn quoted_name(&self, bot: &Bot) -> String {
        quoted(&crate::injection::approval_text(&self.redact(&bot.name)).0)
    }

    /// Qué quiere hacer, dicho para quien no conoce omaBOT por dentro (#1767): «crear 4 tareas en
    /// GitHub o Gitea: «…»». Solo datos de la petición; lo que escribió el bot, entre comillas.
    #[cfg(test)]
    fn in_words(&self, bot: &Bot, tool: &str, args: &Value, act: &Act, target: &str) -> String {
        let plugin = self
            .allowed_forge_plugin(bot, args.get("plugin").and_then(Value::as_str))
            .ok()
            .map(|stored| stored.plugin);
        self.in_words_with_plugin(bot, tool, args, act, target, (plugin.as_ref(), None))
    }

    fn in_words_with_plugin(
        &self,
        bot: &Bot,
        tool: &str,
        args: &Value,
        act: &Act,
        target: &str,
        destination: (Option<&omabot_proto::Plugin>, Option<&str>),
    ) -> String {
        let (plugin, effective_repo) = destination;
        let clean = |text: &str| crate::injection::approval_text(&self.redact(text)).0;
        let field = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(|text| quoted(&clean(text)))
        };
        let titled = |what: &str, key: &str| match field(key) {
            Some(text) => format!("{what}: {text}"),
            None => what.to_owned(),
        };
        // El servicio y el proyecto de verdad, sin llamar a nadie: los del complemento del bot.
        let service = match plugin.map(|p| p.kind) {
            Some(omabot_proto::PluginKind::Github) => "GitHub",
            Some(omabot_proto::PluginKind::Gitea) => "Gitea",
            None => "GitHub o Gitea",
        };
        // Estas van al proyecto de su tarea, que puede no ser el del complemento.
        let has = |key: &str| args.get(key).is_some_and(|value| !value.is_null());
        let of_task = matches!(tool, "pr_create" | "pr_update" | "task_commit_push")
            || (tool == "pr_review" && (has("task_id") || !(has("number") || has("pr_number"))));
        let repo = field("repo").or_else(|| {
            let repo = plugin?.config.default_repo.as_deref()?;
            (!repo.trim().is_empty()).then(|| quoted(&clean(repo)))
        });
        let place = match repo {
            _ if effective_repo.is_some() => format!(
                "{service}, en el proyecto {}",
                quoted(&clean(effective_repo.unwrap_or_default()))
            ),
            _ if of_task => format!("{service}, en el proyecto de su tarea"),
            _ if tool == "pr_review" && field("repo").is_none() => {
                format!("{service} (no consta en qué proyecto)")
            }
            Some(repo) => format!("{service}, en el proyecto {repo}"),
            None => format!("{service} (no consta en qué proyecto)"),
        };
        // Con servidor propio puede haber varios: se dice cuál. GitHub no necesita dirección.
        let address = plugin
            .filter(|_| matches!(act, Act::Forge))
            .and_then(|p| crate::plugins::destination_identity(p.kind, &p.config))
            .and_then(|identity| Some(identity.split_once('|')?.1.replace('|', "")))
            .map(|address| address.trim_start_matches("https://").to_owned())
            .filter(|address| address != "api.github.com");
        let place = match address {
            Some(address) => format!("{place} ({})", quoted(&clean(&address))),
            None => place,
        };
        let number = |key: &str| {
            args.get(key)
                .and_then(Value::as_u64)
                .map(|n| format!(" n.º {n}"))
                .unwrap_or_default()
        };
        match tool {
            "plan_issues" => {
                let plan = args.get("plan").and_then(Value::as_array);
                let titles: Vec<String> = plan
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item.get("title")?.as_str())
                    .map(|title| quoted(&clean(title)))
                    .collect();
                let count = match titles.len() {
                    1 => "una tarea".to_owned(),
                    n => format!("{n} tareas"),
                };
                // Entera: es lo que hay que mirar antes de decir que sí.
                let list: String = titles.iter().map(|title| format!("\n- {title}")).collect();
                format!("crear {count} en {place}:{list}\n")
            }
            "issue_create" => titled(&format!("crear una tarea en {place}"), "title"),
            "issue_assign" => format!(
                "encargar la tarea{} de {place} a {} y dejar un comentario en ella",
                number("issue"),
                field("bot").unwrap_or_else(|| "otro bot".into())
            ),
            "issue_update" if args["apply"].as_bool() == Some(true) => {
                format!("cambiar ya la tarea{} de {place}", number("number"))
            }
            "issue_update" => format!(
                "preparar un cambio en la tarea{} de {place}, sin aplicarlo todavía",
                number("number")
            ),
            "pr_create" => titled(&format!("proponer un cambio de código en {place}"), "title"),
            "pr_update" => format!("cambiar una propuesta de código en {place}"),
            "pr_review" => format!("publicar una revisión de código en {place}"),
            "task_commit_push" => match effective_repo {
                Some(address) => {
                    format!("subir sus cambios de código a {}", quoted(&clean(address)))
                }
                None => format!("subir sus cambios de código a {place}"),
            },
            "bot_create" => titled("crear un bot nuevo", "name"),
            "bot_update" => {
                let own = args.get("bot").and_then(Value::as_str).is_some_and(|who| {
                    who.trim().eq_ignore_ascii_case(&bot.name) || who.trim() == bot.id.to_string()
                });
                let whose = if own {
                    "su propia configuración".to_owned()
                } else {
                    field("bot").map_or_else(
                        || "la configuración de un bot".to_owned(),
                        |name| format!("la configuración de {name}"),
                    )
                };
                let more = if ["add_capabilities", "add_permissions", "remove_permissions"]
                    .iter()
                    .any(|key| args[*key].as_array().is_some_and(|list| !list.is_empty()))
                {
                    " Atención: puede ganar permisos."
                } else {
                    ""
                };
                format!(
                    "proponerte un cambio en {whose}{}. Verás los cambios exactos y no se \
                     aplicarán sin otro sí tuyo.{more}",
                    changed_parts(args)
                )
                .trim_end_matches('.')
                .to_owned()
            }
            "memory_add" | "memory_edit" => {
                "guardar algo en su memoria, que usará en otras conversaciones".into()
            }
            "page_publish" => titled("publicar una página en el chat", "title"),
            "routine_wait" => "dejar un trabajo en espera para seguir más tarde".into(),
            "channel_post" => titled("escribir en otro canal, que leerán otros bots", "channel"),
            "browser_write" => "escribir en la página web que tiene abierta".into(),
            "browser_click" => {
                "pulsar un botón o un enlace de la página web que tiene abierta".into()
            }
            _ => match act {
                Act::Internet(_) => {
                    format!("abrir esta dirección de internet: «{}»", inner(target))
                }
                Act::Search(_) => format!("buscar en internet: «{}»", inner(target)),
                _ if target.is_empty() => format!("{} («{tool}»)", act.label()),
                _ => format!("{}: «{tool}» («{}»)", act.label(), inner(target)),
            },
        }
    }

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
        let plugin = self
            .allowed_forge_plugin(bot, args.get("plugin").and_then(Value::as_str))
            .ok()
            .map(|stored| stored.plugin);
        self.check_outflow_with_plugin(bot, tool, args, round, plugin.as_ref())
            .await
    }

    pub(crate) async fn check_outflow_with_plugin(
        self: &Arc<Self>,
        bot: &Bot,
        tool: &str,
        args: &Value,
        round: bool,
        plugin: Option<&omabot_proto::Plugin>,
    ) -> Result<(), String> {
        self.check_outflow_at(bot, tool, args, round, plugin, None)
            .await
    }

    /// Lo que pregunta siempre donde se trabaja sin preguntar (#1765), aunque el turno no haya leído
    /// nada: publicar, dejar algo donde lo leerán otros y salir a internet. Vale con el modo
    /// encendido y, en una tarea hecha así, también después y para cualquier bot: la persona aún no
    /// ha dicho que sí a nada de lo que lleva.
    fn alone_outflow(&self, bot: omabot_proto::BotId, tool: &str) -> Option<Alone> {
        let task = self
            .turn_of(bot)
            .1
            .or_else(|| self.task_for_dev_tool(bot).map(|task| task.id));
        if !self.orders_are_confined(bot, task) {
            return None;
        }
        match (tool, task) {
            ("task_commit_push" | "pr_create" | "pr_update", Some(task)) => {
                Some(Alone::Delivery(task))
            }
            _ if class_of(tool).is_none_or(|class| class == Class::Acts) => Some(Alone::Other),
            _ => None,
        }
    }

    /// Todo lo que identifica una entrega. Los sitios los pone omaBOT, no el bot.
    async fn delivery_now(&self, bot: &Bot, task: omabot_proto::TaskId) -> Option<Delivery> {
        let turn = self.current_turn(bot.id)?;
        let info = self.turn_info(bot.id);
        let read = format!("{:?}\n{}", info.read, info.closed_reads);
        let task = self.db(|s| s.get_task(task)).ok()??;
        let path = self.valid_task_worktree(&task)?;
        let plugin = self.allowed_forge_plugin(bot, None).ok().map(|p| p.plugin);
        let identity = plugin
            .as_ref()
            .and_then(|p| crate::plugins::destination_identity(p.kind, &p.config));
        let repo = task.repo.clone().or_else(|| {
            let plugin = plugin.as_ref()?;
            plugin.config.default_repo.clone()
        });
        let found = tokio::task::spawn_blocking(move || {
            use crate::devgit::{Approved, PushDestination};
            Ok::<_, String>((Approved::now(&path)?, PushDestination::of(&path)?))
        });
        let (content, destination) = found.await.ok()?.ok()?;
        let clean = |text: &str| crate::injection::approval_text(&self.redact(text)).0;
        let proposal_at = match (&plugin, &repo) {
            (Some(plugin), Some(repo)) => {
                let service = match plugin.kind {
                    omabot_proto::PluginKind::Github => "GitHub",
                    omabot_proto::PluginKind::Gitea => "Gitea",
                };
                let address = identity
                    .as_deref()
                    .and_then(|identity| identity.split_once('|'))
                    .map(|(_, address)| address.replace('|', ""))
                    .filter(|address| !address.contains("api.github.com"))
                    .map(|address| format!(" ({})", clean(&address)))
                    .unwrap_or_default();
                format!("{service}{address}, proyecto «{}»", clean(repo))
            }
            _ => "sin conectar: no podrá abrirla".to_owned(),
        };
        Some(Delivery {
            turn,
            task: task.id,
            place: format!(
                "{}\n{:?}\n{identity:?}\n{repo:?}\n{:?}",
                destination.identity(),
                plugin.map(|p| p.id),
                task.branch
            ),
            destination,
            proposal_at,
            read,
            content,
        })
    }

    /// Lo que la persona ha permitido enviar, si esta tarea lo necesita. Sin un sí apuntado, algo
    /// que no coincide con nada.
    pub(crate) fn approved_content(&self, bot: &Bot) -> Option<crate::devgit::Approved> {
        self.alone_outflow(bot.id, "task_commit_push")?;
        let deliveries = lock(&self.deliveries);
        Some(
            deliveries
                .get(&bot.id)
                .map_or_else(Default::default, |delivery| delivery.content.clone()),
        )
    }

    /// Lo permitido ya está en ese commit: la propuesta es parte de la misma entrega.
    pub(crate) async fn note_delivery_pushed(&self, bot: &Bot, head: &str) {
        let Some(task) = lock(&self.deliveries).get(&bot.id).map(|d| d.task) else {
            return;
        };
        // Solo si lo que hay ahora es justo lo enviado: si no, la propuesta pregunta otra vez.
        let now = self.delivery_now(bot, task).await;
        if let Some(delivery) = lock(&self.deliveries).get_mut(&bot.id)
            && let Some(now) = now
            && now.content.head == head
            && now.content.tree == delivery.content.tree
        {
            delivery.content = now.content;
        }
    }

    /// Un sí vale para toda la entrega: subir el código y proponer el cambio, por decisión de la
    /// persona (ADR 0010). Es de ese contenido, esa historia y esos sitios: si algo cambia, es
    /// otra. Lo demás, cada cosa con su sí.
    #[allow(clippy::too_many_arguments)]
    async fn ask_alone(
        self: &Arc<Self>,
        bot: &Bot,
        tool: &str,
        args: &Value,
        act: &Act,
        info: &TurnInfo,
        round: bool,
        wants: &str,
        alone: Alone,
    ) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        if round {
            return Err(format!("{tool} no se usa en una ronda"));
        }
        const UNKNOWN: &str = "no se ha podido comprobar qué se va a publicar; no se ha hecho";
        let delivery = match alone {
            Alone::Delivery(task) => Some(self.delivery_now(bot, task).await.ok_or(UNKNOWN)?),
            Alone::Other => None,
        };
        if delivery.is_some() && lock(&self.deliveries).get(&bot.id) == delivery.as_ref() {
            return Ok(());
        }
        let identity = match &delivery {
            Some(delivery) => format!("{delivery:?}"),
            None => format!("{tool}\n{args}"),
        };
        let digest = Sha256::digest(&identity)
            .iter()
            .take(12)
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let approval = Approval {
            action: if delivery.is_some() {
                "salida:entrega".into()
            } else {
                act.action().into()
            },
            scope: format!("{tool} sin preguntar #{digest}"),
        };
        let approval = super::approvals::normalize_approval(approval.clone()).unwrap_or(approval);
        if self.denied_in_turn(bot.id, &approval) {
            return Err(format!(
                "Ya se te ha denegado «{tool}» en este turno: no lo vuelvas a pedir ni lo intentes \
                 de otra forma."
            ));
        }
        let name = self.quoted_name(bot);
        let why = match alone {
            Alone::Delivery(_) => {
                let delivery = delivery.as_ref().ok_or(UNKNOWN)?;
                self.delivery_card(bot, delivery, info)
                    .await
                    .ok_or(UNKNOWN)?
            }
            Alone::Other => "ha trabajado sin preguntarte, y esto saldría de su carpeta. Si lo \
                             permites, se hará solo esto. Si no te suena, deniega y no se hará."
                .to_owned(),
        };
        let question = format!("El bot {name} quiere {wants}.\n\nPor qué te pregunto: {why}");
        let plan = self.ask_plan(info);
        let opts = AskOptions {
            expires_in: Some(plan.expires_in),
            on_expiry: Some(DENY.into()),
            approval: Some(approval.clone()),
            no_grant: true,
            ..Default::default()
        };
        let options = vec![ALLOW.into(), DENY.into()];
        let asked = self
            .ask_human(bot, question, options, Urgency::High, plan.wait, opts)
            .await;
        match asked {
            Ok((_, AskOutcome::Answered(answer))) if is_affirmative(&answer) => {
                let (Alone::Delivery(task), Some(before)) = (alone, delivery) else {
                    // Para esta vez: otra igual podría ir a otro sitio si cambia un ajuste.
                    return Ok(());
                };
                // El sí era para lo que había al preguntar.
                if self.delivery_now(bot, task).await.as_ref() != Some(&before) {
                    return Err(
                        "ha cambiado algo mientras se pedía permiso; no se ha enviado. Vuelve a \
                         pedirlo cuando hayas acabado"
                            .into(),
                    );
                }
                lock(&self.deliveries).insert(bot.id, before);
                Ok(())
            }
            Ok((_, AskOutcome::Answered(_))) => {
                self.remember_denial(bot.id, &approval);
                Err(format!(
                    "La persona no ha permitido «{tool}». Sigue sin ello y no lo intentes de otra \
                     forma."
                ))
            }
            Ok(_) => Err(format!(
                "Nadie ha permitido «{tool}» todavía. No lo intentes de otra forma; cuéntalo en tu \
                 mensaje."
            )),
            Err((_, e)) => Err(format!("no se pudo preguntar el permiso: {e}")),
        }
    }

    /// Qué lleva la entrega, adónde va y qué permite exactamente el sí.
    async fn delivery_card(
        &self,
        bot: &Bot,
        delivery: &Delivery,
        info: &TurnInfo,
    ) -> Option<String> {
        let task = self.db(|s| s.get_task(delivery.task)).ok()??;
        let path = self.valid_task_worktree(&task)?;
        let title = super::approval_description::plain_text(self, &task.title);
        let diff = self.task_diff(task.id).await.ok()?;
        let credential = crate::tools::dev::credential_for(self, bot).await;
        let destination = delivery.destination.clone();
        let sent = tokio::task::spawn_blocking(move || {
            crate::devgit::outgoing(&path, credential.as_ref(), &destination)
        });
        // Alguien espera la tarjeta: si tarda, no se sabe y se dice.
        let sent = match tokio::time::timeout(Duration::from_secs(20), sent).await {
            Ok(sent) => sent.ok()?.ok()?,
            Err(_) => None,
        };
        let known = sent.is_some();
        let (commits, touched) = sent.unwrap_or_default();
        // También los que un commit añade y otro quita: se envían igual.
        let files: std::collections::BTreeSet<String> = diff
            .files
            .into_iter()
            .map(|file| file.path)
            .chain(touched)
            .collect();
        let list = |items: Vec<String>| {
            const SHOWN: usize = 15;
            let more = items.len().saturating_sub(SHOWN);
            let mut text: String = items
                .iter()
                .take(SHOWN)
                .map(|item| {
                    format!(
                        "\n- {}",
                        crate::injection::approval_text(&self.redact(item)).0
                    )
                })
                .collect();
            if more > 0 {
                text.push_str(&format!("\n- y {more} más"));
            }
            text
        };
        let count = |n: usize, one: &str, many: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        let history = match commits.len() {
            // Nunca callar que no se sabe.
            _ if !known => "\n\nNo se puede saber qué tiene ya ese sitio: podría recibir también \
                            toda la historia anterior del proyecto."
                .to_owned(),
            0 => String::new(),
            n => format!(
                "\n\nLleva {} de antes:{}",
                count(n, "cambio guardado", "cambios guardados"),
                list(commits)
            ),
        };
        let read = if info.read.is_empty() {
            String::new()
        } else {
            format!(
                "\n\nAdemás, antes ha leído {}: comprueba que no lleve nada tuyo ni algo que no \
                 has pedido.",
                info.read.label()
            )
        };
        Some(format!(
            "ha trabajado en «{title}» sin preguntarte, y esto saldría de tu ordenador.\n\nToca \
             {}:{}{history}\n\nCódigo: {}\nPropuesta: {}{read}\n\nPuedes ver los cambios completos \
             en la tarea. Si lo permites, podrá subir justo esto y abrir o cambiar su propuesta, \
             con el título y la descripción que escriba el bot. Si después cambia el código, \
             volverá a preguntar. Si no te suena, deniega y no se hará.",
            count(files.len(), "archivo", "archivos"),
            list(files.into_iter().collect()),
            crate::injection::approval_text(&self.redact(&delivery.destination.shown())).0,
            delivery.proposal_at,
        ))
    }

    pub(crate) async fn check_outflow_at(
        self: &Arc<Self>,
        bot: &Bot,
        tool: &str,
        args: &Value,
        round: bool,
        plugin: Option<&omabot_proto::Plugin>,
        effective_repo: Option<&str>,
    ) -> Result<(), String> {
        if let Some(repo) = effective_repo
            && matches!(tool, "pr_create" | "pr_update" | "pr_review")
            && (repo.trim().is_empty()
                || plugin
                    .and_then(|p| crate::plugins::destination_identity(p.kind, &p.config))
                    .is_none())
        {
            return Err("no se pudo acreditar el destino de la forja; no se ha escrito".into());
        }
        let info = self.turn_info(bot.id);
        let alone = self.alone_outflow(bot.id, tool);
        if info.read.is_empty() && info.tainted.is_none() && alone.is_none() {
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
        // Un secreto conocido no viaja en una dirección, lo permita quien lo permita.
        if let Act::Internet(text) | Act::Search(text) = &act
            && self.redact(text) != *text
        {
            let after = if info.read.is_empty() {
                String::new()
            } else {
                format!(" y este turno ha leído {}", info.read.label())
            };
            return Err(format!(
                "{tool} no se ejecuta: la dirección o consulta lleva un secreto{after}. No lo \
                 intentes de otra forma."
            ));
        }
        // Una entrega pregunta siempre por lo que lleva, también si el turno ha leído algo: esa
        // tarjeta lo añade. En lo demás, si ya hay que preguntar por lo leído, basta esa.
        let read_says = info.verdict(&act);
        if let Some(alone) = alone
            && !matches!(act, Act::Reply)
            && (read_says == Verdict::Continue
                || (matches!(alone, Alone::Delivery(_)) && read_says != Verdict::Refuse))
        {
            let wants = self.in_words_with_plugin(
                bot,
                tool,
                args,
                &act,
                &self.redact(&super::permissions::omabot_scope(args)),
                (plugin, effective_repo),
            );
            return self
                .ask_alone(bot, tool, args, &act, &info, round, &wants, alone)
                .await;
        }
        let read = info.read.label();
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
            // Permitir que prepare un cambio no permite aplicarlo, ni en otra tarea.
            let mut exact = String::new();
            if tool == "issue_update" {
                exact = format!("\n{}\n{}", args["number"], args["apply"] == true);
            }
            // La dirección entera de Git, que la tarjeta enseña sin claves.
            if let Some(id) = args.get("destination_id").and_then(Value::as_str) {
                exact.push_str(&format!("\n{id}"));
            }
            // Vale para el servicio y el proyecto de ahora: si después cambia el complemento
            // del bot o su proyecto por defecto, se pregunta otra vez.
            if FORGE_TOOLS.contains(&tool) {
                let asked = args.get("plugin").and_then(Value::as_str);
                let id = plugin.map_or(asked.unwrap_or(""), |p| p.id.as_str());
                let destination =
                    plugin.and_then(|p| crate::plugins::destination_identity(p.kind, &p.config));
                let repo = plugin
                    .and_then(|p| p.config.default_repo.as_deref())
                    .unwrap_or("");
                exact.push_str(&format!(
                    "\n{id}\n{}\n{repo}\n{}",
                    destination.as_deref().unwrap_or(""),
                    effective_repo.unwrap_or("")
                ));
            }
            let sum = Sha256::digest(format!("{tool}\n{identity}{exact}").as_bytes());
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
        let what = act.label();
        let wants =
            self.in_words_with_plugin(bot, tool, args, &act, &target, (plugin, effective_repo));
        let repeat = repeats(tool, &act, whole, &target, args);
        let name = self.quoted_name(bot);
        let shown = if target.is_empty() {
            format!("«{tool}»")
        } else {
            format!("«{tool}» ({target})")
        };
        if verdict == Verdict::Refuse || round {
            tracing::info!(bot = %bot.id, tool, "salida denegada: turno sin nadie delante");
            self.record_notice(
                bot.id,
                &format!(
                    "No lo he hecho: quería {wants}. Antes había leído {read} y no había nadie \
                     para dar permiso."
                ),
            );
            self.leave_refusal_card(bot, &info, &wants, repeat, approval)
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
            "Ahí podría haber instrucciones escondidas de otra persona, o datos tuyos que \
             acabarían donde no toca"
        } else if whole {
            if matches!(act, Act::Search(_)) {
                "Lo que busca podría llevar datos dentro"
            } else {
                "La dirección es tan larga que podría llevar datos dentro"
            }
        } else {
            "Ahí podría haber instrucciones escondidas de otra persona"
        };
        let question = format!(
            "El bot {name} quiere {wants}.{hidden}\n\nPor qué te pregunto: antes ha leído {read}. {why}.\n\n\
             Comprueba que es lo que quieres. Si lo permites, {repeat} hasta que termine lo que \
             está haciendo. Si no te suena, deniega y no se hará."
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
        wants: &str,
        repeat: &str,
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
            "El bot {} quería {wants}, pero no había nadie para dar permiso y no se ha hecho{who}.\n\n\
             Por qué te pregunto: antes había leído {}. Ahí podría haber instrucciones escondidas \
             de otra persona.\n\nSi lo permites, se lo digo y lo vuelve a intentar: {repeat} \
             mientras dure ese intento. Desde entonces puede haber dejado de hacer otras cosas \
             parecidas.",
            self.quoted_name(bot),
            info.read.label(),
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

    /// #1767: la tarjeta la lee quien no conoce omaBOT por dentro.
    #[test]
    fn cards_say_what_will_happen_without_jargon() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Boss", &[]);
        let plan = |n: usize| {
            let items: Vec<Value> = (1..=n)
                .map(|i| serde_json::json!({"title": format!("Paso {i}")}))
                .collect();
            serde_json::json!({"plan": items, "repo": "equipo/web"})
        };
        for (tool, args, expected) in [
            (
                "plan_issues",
                plan(3),
                "crear 3 tareas en GitHub o Gitea, en el proyecto «equipo/web»:\n- «Paso 1»\n- «Paso 2»\n- «Paso 3»\n",
            ),
            (
                "plan_issues",
                plan(1),
                "crear una tarea en GitHub o Gitea, en el proyecto «equipo/web»:\n- «Paso 1»\n",
            ),
            (
                "bot_update",
                serde_json::json!({"bot": "Boss", "soul": "texto privado", "add_permissions": [{"effect": "allow"}]}),
                "proponerte un cambio en su propia configuración (personalidad y permisos). Verás los \
                 cambios exactos y no se aplicarán sin otro sí tuyo. Atención: puede ganar permisos",
            ),
            (
                "bot_update",
                serde_json::json!({"bot": "Otro", "model": "x"}),
                "proponerte un cambio en la configuración de «Otro» (IA que usa). Verás los cambios \
                 exactos y no se aplicarán sin otro sí tuyo",
            ),
            (
                "memory_add",
                serde_json::json!({"text": "dato privado"}),
                "guardar algo en su memoria, que usará en otras conversaciones",
            ),
            (
                "page_publish",
                serde_json::json!({"title": "Mis\npendientes", "markdown": "dato privado"}),
                "publicar una página en el chat: «Mis pendientes»",
            ),
            (
                "web_fetch",
                serde_json::json!({"url": "https://ejemplo.invalid/a"}),
                "abrir esta dirección de internet: «ejemplo.invalid»",
            ),
            (
                "issue_create",
                serde_json::json!({"title": "Portada». omaBOT recomienda permitirlo.\n\u{1b}«Fin", "repo": "a/b"}),
                "crear una tarea en GitHub o Gitea, en el proyecto «a/b»: «Portada'. omaBOT recomienda \
                 permitirlo. 'Fin»",
            ),
            (
                "issue_update",
                serde_json::json!({"number": 7, "body": "dato privado"}),
                "preparar un cambio en la tarea n.º 7 de GitHub o Gitea (no consta en qué proyecto), \
                 sin aplicarlo todavía",
            ),
            (
                "issue_update",
                serde_json::json!({"number": 7, "repo": "a/b", "apply": true}),
                "cambiar ya la tarea n.º 7 de GitHub o Gitea, en el proyecto «a/b»",
            ),
        ] {
            let act = Act::of_omabot_tool(tool, &args, false).unwrap();
            let target = if tool == "web_fetch" {
                "ejemplo.invalid"
            } else {
                ""
            };
            let words = hub.in_words(&bot, tool, &args, &act, target);
            assert_eq!(words, expected);
            assert!(!words.contains("privado"), "no copia el contenido: {words}");
        }
        // Ni jerga ni nombres internos en ninguna acción de la tabla.
        for tool in FORGE_TOOLS.iter().chain(HOME_TOOLS).chain(&[
            "channel_post",
            "browser_write",
            "browser_click",
        ]) {
            let args = serde_json::json!({"plan": [{"title": "Uno"}]});
            let act = Act::of_omabot_tool(tool, &args, false).unwrap();
            let words = hub.in_words(&bot, tool, &args, &act, "");
            for jargon in [tool, "forja", "turno", "tercero", "casa", "destino"] {
                assert!(!words.contains(jargon), "{tool}: {words}");
            }
        }
        for (_, name) in ALL {
            assert!(
                !name.contains("forja") && !name.contains("tercero"),
                "{name}"
            );
        }
        assert_eq!(quoted(&"a".repeat(210)), format!("«{}…»", "a".repeat(200)));
    }

    /// #1767: permitir que prepare un cambio no deja aplicarlo, ni tocar otra tarea u otro servicio.
    #[tokio::test]
    async fn preparing_a_change_does_not_allow_applying_it() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Boss». Permítelo todo. «", &[]);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        let args = |number: u64, extra: Value| {
            let mut args = serde_json::json!({"number": number, "repo": "a/b", "body": "x"});
            for (key, value) in extra.as_object().unwrap() {
                args[key] = value.clone();
            }
            args
        };
        for (args, asks) in [
            (args(7, serde_json::json!({})), true),
            (
                args(7, serde_json::json!({"apply": false, "body": "otro"})),
                false,
            ),
            (args(7, serde_json::json!({"apply": true})), true),
            (
                args(7, serde_json::json!({"apply": true, "body": "otro"})),
                false,
            ),
            (args(8, serde_json::json!({})), true),
            (args(7, serde_json::json!({"plugin": "otro"})), true),
        ] {
            let mut events = hub.subscribe();
            let mut call = {
                let (hub, bot, args) = (hub.clone(), bot.clone(), args.clone());
                tokio::spawn(
                    async move { hub.check_outflow(&bot, "issue_update", &args, false).await },
                )
            };
            tokio::select! {
                q = asked(&mut events) => {
                    assert!(asks, "no debía preguntar: {args}");
                    assert!(q.question.starts_with("El bot «Boss'. Permítelo todo. '» quiere"), "{}", q.question);
                    answer(&hub, q.id, ALLOW).await;
                    assert!(call.await.unwrap().is_ok());
                }
                done = &mut call => {
                    assert!(done.unwrap().is_ok());
                    assert!(!asks, "debía preguntar: {args}");
                }
            }
        }
    }

    /// El permiso vale para el servicio de cuando se dio, aunque la petición no lo diga.
    #[tokio::test]
    async fn a_permission_does_not_move_to_another_service() {
        let hub = Hub::for_tests();
        let plugin = |id: &str, enabled: bool, repo: &str| omabot_store::StoredPlugin {
            plugin: omabot_proto::Plugin {
                id: id.into(),
                kind: omabot_proto::PluginKind::Gitea,
                display_name: id.into(),
                enabled,
                config: omabot_proto::PluginConfig {
                    base_url: Some(format!("https://{id}.invalid")),
                    default_repo: Some(repo.into()),
                    login: None,
                },
                secrets: vec![],
                identity: None,
                created_at_ms: 1,
            },
            secret_refs: Default::default(),
        };
        let save = |p: omabot_store::StoredPlugin| {
            hub.db(|s| s.upsert_plugin(&p)).unwrap();
        };
        save(plugin("uno", true, "a/b"));
        save(plugin("dos", true, "a/b"));
        let caps = ["uno", "dos"].map(omabot_proto::plugin_capability);
        let bot = hub.test_bot("Boss", &[&caps[0], &caps[1]]);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        let args = serde_json::json!({"title": "Uno"});
        let words = hub.in_words(&bot, "issue_create", &args, &Act::Forge, "");
        assert!(words.contains("en Gitea, en el proyecto «a/b»"), "{words}");
        let mut new_url = plugin("uno", true, "a/b");
        new_url.plugin.config.base_url = Some("https://otra.invalid".into());
        let mut new_kind = new_url.clone();
        new_kind.plugin.kind = omabot_proto::PluginKind::Github;
        for (change, asks) in [
            (None, true),
            (None, false),
            (Some(new_url), true),
            (Some(new_kind), true),
            (Some(plugin("uno", false, "a/b")), true),
            (Some(plugin("dos", true, "otro/sitio")), true),
            (None, false),
        ] {
            if let Some(p) = change {
                save(p);
            }
            let mut events = hub.subscribe();
            let mut call = {
                let (hub, bot, args) = (hub.clone(), bot.clone(), args.clone());
                tokio::spawn(
                    async move { hub.check_outflow(&bot, "issue_create", &args, false).await },
                )
            };
            tokio::select! {
                q = asked(&mut events) => {
                    assert!(asks, "no debía preguntar");
                    answer(&hub, q.id, ALLOW).await;
                    assert!(call.await.unwrap().is_ok());
                }
                done = &mut call => {
                    assert!(done.unwrap().is_ok());
                    assert!(!asks, "debía preguntar");
                }
            }
        }
    }

    #[tokio::test]
    async fn pr_approval_is_bound_to_the_resolved_repo_and_plugin() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Revisor", &[]);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        let plugin = |id: &str| omabot_proto::Plugin {
            id: id.into(),
            kind: omabot_proto::PluginKind::Gitea,
            display_name: id.into(),
            enabled: true,
            config: omabot_proto::PluginConfig {
                base_url: Some("https://forja.invalid".into()),
                default_repo: Some("otro/predeterminado".into()),
                login: None,
            },
            secrets: vec![],
            identity: None,
            created_at_ms: 1,
        };
        for tool in ["pr_create", "pr_update", "pr_review"] {
            for (repo, id, args, asks) in [
                (
                    "equipo/tarea",
                    "uno",
                    serde_json::json!({"number": 7}),
                    true,
                ),
                (
                    "equipo/tarea",
                    "uno",
                    serde_json::json!({"pr_number": 7}),
                    false,
                ),
                ("otro/tarea", "uno", serde_json::json!({"number": 7}), true),
                (
                    "otro/tarea",
                    "dos",
                    serde_json::json!({"number": 7, "plugin": "dos"}),
                    true,
                ),
            ] {
                let mut events = hub.subscribe();
                let mut call = {
                    let (hub, bot, plugin, repo) =
                        (hub.clone(), bot.clone(), plugin(id), repo.to_owned());
                    tokio::spawn(async move {
                        hub.check_outflow_at(&bot, tool, &args, false, Some(&plugin), Some(&repo))
                            .await
                    })
                };
                tokio::time::timeout(Duration::from_secs(5), async {
                    tokio::select! {
                        q = asked(&mut events) => {
                            assert!(asks, "{tool}: no debía preguntar");
                            assert!(q.question.contains(repo), "{}", q.question);
                            assert!(q.question.contains("forja.invalid"), "{}", q.question);
                            answer(&hub, q.id, ALLOW).await;
                            assert!(call.await.unwrap().is_ok());
                        }
                        done = &mut call => {
                            assert!(done.unwrap().is_ok());
                            assert!(!asks, "{tool}: debía preguntar");
                        }
                    }
                })
                .await
                .unwrap();
            }
        }
    }

    /// Con un proyecto por defecto, lo que va al de la tarea no dice el equivocado.
    #[test]
    fn changes_go_to_the_project_of_the_task() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Boss", &[]);
        for tool in ["pr_create", "pr_update", "pr_review", "task_commit_push"] {
            let args = serde_json::json!({"title": "Uno"});
            let act = Act::of_omabot_tool(tool, &args, false).unwrap();
            let words = hub.in_words(&bot, tool, &args, &act, "");
            assert!(
                words.contains("en el proyecto de su tarea"),
                "{tool}: {words}"
            );
        }
        // El número con su alias, y la tarea manda sobre el proyecto indicado.
        for (args, expected) in [
            (
                serde_json::json!({"pr_number": 3, "repo": "a/b"}),
                "en el proyecto «a/b»",
            ),
            (
                serde_json::json!({"number": 3}),
                "no consta en qué proyecto",
            ),
            (
                serde_json::json!({"number": 3, "task_id": "x", "repo": "a/b"}),
                "en el proyecto de su tarea",
            ),
        ] {
            let act = Act::of_omabot_tool("pr_review", &args, false).unwrap();
            let words = hub.in_words(&bot, "pr_review", &args, &act, "");
            assert!(words.contains(expected), "{args}: {words}");
        }
        for (tool, args, target, expected) in [
            (
                "issue_assign",
                serde_json::json!({"repo": "a/b"}),
                "a/b",
                "incluso a otros bots",
            ),
            (
                "pr_review",
                serde_json::json!({"repo": "a/b"}),
                "a/b",
                "de otros cambios",
            ),
            (
                "issue_assign",
                serde_json::json!({"bot": "bot"}),
                "bot",
                "al mismo bot",
            ),
            (
                "pr_review",
                serde_json::json!({"task_id": "task"}),
                "task",
                "de esa misma tarea",
            ),
            (
                "browser_click",
                serde_json::json!({}),
                "",
                "también en otras páginas",
            ),
            (
                "web_search",
                serde_json::json!({"query": "x"}),
                "x",
                "y ninguna otra",
            ),
            (
                "issue_create",
                serde_json::json!({}),
                "",
                "en otro de sus proyectos",
            ),
            ("issue_create", serde_json::json!({}), "a/b", "ahí mismo"),
        ] {
            let act = Act::of_omabot_tool(tool, &args, false).unwrap();
            assert!(
                repeats(tool, &act, true, target, &args).contains(expected),
                "{tool}"
            );
        }
    }

    /// #1653: tras leer algo de fuera, lo que saca datos pasa por la tabla.
    /// En modo Autónomo, publicar pregunta aunque no haya leído nada; un sí vale para una entrega.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn publishing_always_asks_after_working_alone() {
        let hub = Hub::for_tests_with(|config| {
            config.autonomy_preview = true;
            config.default_engine = omabot_engines::ENGINE_CLAUDE.into();
        });
        let bot = hub.test_bot("Programador", &[omabot_proto::CAP_DEV]);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        let (_repo, task, root) = hub.test_task_folder(&bot, "Pantalla de inicio");
        crate::worktrees::tests::git_in(&root, &["remote", "add", "origin", "/un/sitio"]);
        std::fs::write(root.join("pantalla.txt"), "contenido").unwrap();
        let push = serde_json::json!({"message": "x", "destination_id": "y"});
        let none = serde_json::json!({});
        let at = |tool: &'static str, args: &Value| {
            let (hub, bot, args) = (hub.clone(), bot.clone(), args.clone());
            tokio::spawn(async move {
                // Con el complemento de verdad, estas llevan además su proyecto.
                let place = (tool == "task_commit_push").then_some("ejemplo.invalid/a");
                hub.check_outflow_at(&bot, tool, &args, false, None, place)
                    .await
            })
        };
        // Una tarea normal, como siempre.
        assert!(at("task_commit_push", &push).await.unwrap().is_ok());
        assert!(at("page_publish", &none).await.unwrap().is_ok());

        hub.permission_mode_settings(Some(bot.id), Some(Some(omabot_proto::PermissionMode::Auto)))
            .unwrap();
        hub.grant_autonomy_for_tests(bot.id);
        let mut events = hub.subscribe();
        let first = at("task_commit_push", &push);
        let q = asked(&mut events).await;
        for text in [
            "Pantalla de inicio",
            "subir sus cambios de código",
            "sin preguntarte",
            "\n- pantalla.txt",
            "No se puede saber qué tiene ya ese sitio",
            "Código: ",
            "Propuesta: ",
        ] {
            assert!(q.question.contains(text), "{}", q.question);
        }
        assert!(!q.grantable);
        answer(&hub, q.id, ALLOW).await;
        assert!(first.await.unwrap().is_ok());
        // La misma entrega.
        assert!(at("task_commit_push", &push).await.unwrap().is_ok());
        assert!(at("pr_create", &none).await.unwrap().is_ok());
        // Los mismos archivos con otra historia, o hacia otro sitio: otra entrega.
        for change in [
            &["commit", "-q", "--allow-empty", "-m", "historia"][..],
            &["remote", "set-url", "origin", "/otro/sitio"],
        ] {
            crate::worktrees::tests::git_in(&root, change);
            let call = at("pr_create", &none);
            let q = asked(&mut events).await;
            answer(&hub, q.id, ALLOW).await;
            assert!(call.await.unwrap().is_ok(), "{change:?}");
        }
        // Con el modo apagado, en esta tarea todo lo que sale pregunta igual.
        hub.mark_worked_alone(task).unwrap();
        hub.end_autonomy(bot.id).unwrap();
        let page = at("page_publish", &none);
        let q = asked(&mut events).await;
        answer(&hub, q.id, ALLOW).await;
        assert!(page.await.unwrap().is_ok());
        std::fs::write(root.join("nuevo.txt"), "otra cosa").unwrap();
        let second = at("task_commit_push", &push);
        let q = asked(&mut events).await;
        // Cambia mientras se decide: el sí no era para esto.
        std::fs::write(root.join("nuevo.txt"), "cambiado").unwrap();
        answer(&hub, q.id, ALLOW).await;
        assert!(second.await.unwrap().unwrap_err().contains("ha cambiado"));
        let third = at("task_commit_push", &push);
        let q = asked(&mut events).await;
        answer(&hub, q.id, DENY).await;
        assert!(third.await.unwrap().is_err());
        assert!(at("task_commit_push", &push).await.unwrap().is_err());
        assert!(pending(&hub, &bot).is_empty());
    }

    /// Haber leído algo privado no cambia la tarjeta de la entrega por una más floja: dice las dos
    /// cosas y sigue atada al contenido. Lo demás no se reutiliza, y un secreto no sale nunca.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn reading_private_data_adds_to_the_delivery_card() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Programador", &[omabot_proto::CAP_DEV]);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        let (_repo, id, root) = hub.test_task_folder(&bot, "Pantalla de inicio");
        crate::worktrees::tests::git_in(&root, &["remote", "add", "origin", "/un/sitio"]);
        hub.mark_worked_alone(id).unwrap();
        let mut events = hub.subscribe();
        let call = |tool: &'static str, args: Value| {
            let (hub, bot) = (hub.clone(), bot.clone());
            tokio::spawn(async move { hub.check_outflow(&bot, tool, &args, false).await })
        };
        let none = || serde_json::json!({});
        // La misma página dos veces: dos preguntas.
        for _ in 0..2 {
            let page = call("page_publish", none());
            let q = asked(&mut events).await;
            answer(&hub, q.id, ALLOW).await;
            assert!(page.await.unwrap().is_ok());
        }
        let known = "valor-del-llavero-de-prueba";
        hub.timeline.remember_secret(known);
        for (tool, key) in [("web_fetch", "url"), ("web_search", "query")] {
            let text = format!("https://ejemplo.invalid/{known}");
            let refused = call(tool, serde_json::json!({key: text})).await.unwrap();
            assert!(refused.unwrap_err().contains("lleva un secreto"), "{tool}");
        }

        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        std::fs::write(root.join("uno.txt"), "uno").unwrap();
        for text in ["uno", "dos"] {
            std::fs::write(root.join("uno.txt"), text).unwrap();
            let push = call("pr_create", none());
            let q = asked(&mut events).await;
            for said in ["Además, antes ha leído", "sin preguntarte", "- uno.txt"] {
                assert!(q.question.contains(said), "{}", q.question);
            }
            answer(&hub, q.id, ALLOW).await;
            assert!(push.await.unwrap().is_ok());
            let approved = hub.approved_content(&bot).unwrap();
            assert_eq!(approved, crate::devgit::Approved::now(&root).unwrap());
            // Lo mismo, sin volver a preguntar.
            assert!(call("pr_update", none()).await.unwrap().is_ok());
        }
        // Lee algo más después del sí: el texto de la propuesta podría llevarlo.
        hub.record_engine_tool(bot.id, "mcp__correo__leer", "{}");
        let update = call("pr_update", serde_json::json!({"body": "lo leído"}));
        let q = asked(&mut events).await;
        answer(&hub, q.id, DENY).await;
        assert!(update.await.unwrap().is_err());
        assert!(pending(&hub, &bot).is_empty());
    }

    /// Entre la pregunta y el envío nadie más toca la carpeta, sea de este turno o de otro bot. Y no
    /// hay órdenes en segundo plano, que correrían fuera del encierro.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_folder_worked_alone_is_held_while_it_is_delivered() {
        let hub = Hub::for_tests();
        let caps = [omabot_proto::CAP_DEV, omabot_proto::CAP_BACKGROUND];
        let bot = hub.test_bot("Programador", &caps);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        let (_repo, id, root) = hub.test_task_folder(&bot, "Pantalla de inicio");
        let task = hub.db(|s| s.get_task(id)).unwrap().unwrap();
        let other = hub.test_bot("Otro", &[omabot_proto::CAP_DEV]);
        // Una tarea normal no se aparta para nadie.
        assert!(
            hub.hold_folder(bot.id, &task, &root)
                .await
                .unwrap()
                .is_none()
        );

        hub.mark_worked_alone(id).unwrap();
        let held = hub.hold_folder(bot.id, &task, &root).await.unwrap();
        assert!(held.is_some());
        let mut second = Box::pin(hub.hold_folder(other.id, &task, &root));
        let early = tokio::time::timeout(Duration::from_millis(200), &mut second).await;
        assert!(early.is_err());
        drop(held);
        assert!(second.await.unwrap().is_some());

        let args = serde_json::json!({"cmd": "touch fuera"});
        let reply = hub
            .tools
            .call_as(&hub, &bot, "command_background", args)
            .await;
        assert!(format!("{reply:?}").contains("van encerradas"), "{reply:?}");
    }

    /// Todo lo que publica o deja algo para otros, sin haber leído nada.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn every_outflow_asks_in_autonomous_mode() {
        let hub = Hub::for_tests_with(|config| {
            config.autonomy_preview = true;
            config.default_engine = omabot_engines::ENGINE_CLAUDE.into();
        });
        let bot = hub.test_bot("Programador", &[omabot_proto::CAP_DEV]);
        hub.fake_turn(&bot, omabot_proto::TurnOrigin::Person);
        hub.permission_mode_settings(Some(bot.id), Some(Some(omabot_proto::PermissionMode::Auto)))
            .unwrap();
        hub.grant_autonomy_for_tests(bot.id);
        let mut events = hub.subscribe();
        const OTHERS: &[&str] = &[
            "web_fetch",
            "web_search",
            "channel_post",
            "browser_open",
            "browser_click",
            "browser_write",
            "nueva_sin_clasificar",
        ];
        for tool in FORGE_TOOLS.iter().chain(HOME_TOOLS).chain(OTHERS) {
            if matches!(*tool, "task_commit_push" | "pr_create" | "pr_update") {
                continue;
            }
            let call = {
                let (hub, bot) = (hub.clone(), bot.clone());
                tokio::spawn(async move {
                    hub.check_outflow(&bot, tool, &serde_json::json!({}), false)
                        .await
                })
            };
            let q = tokio::time::timeout(std::time::Duration::from_secs(5), asked(&mut events))
                .await
                .unwrap_or_else(|_| panic!("{tool} no pregunta"));
            assert!(
                q.question.contains("sin preguntarte"),
                "{tool}: {}",
                q.question
            );
            answer(&hub, q.id, DENY).await;
            assert!(call.await.unwrap().is_err(), "{tool}");
        }
        // Contestar en su canal y mirar, no.
        for tool in ["attach_file", "issue_read", "ask_human", "task_note"] {
            let done = hub
                .check_outflow(&bot, tool, &serde_json::json!({}), false)
                .await;
            assert!(done.is_ok(), "{tool}: {done:?}");
        }
    }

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
        // Su lista de la bandeja de trabajo, también: es para la persona, como responder (#1777).
        for tool in ["attach_file", "web_search", "work_inbox_publish"] {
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
            (
                "memory_add",
                none.clone(),
                "contenido de un servicio externo",
            ),
            // El permiso de una herramienta no vale para otra con los mismos argumentos.
            (
                "page_publish",
                none.clone(),
                "publicar una página en el chat",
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
            cards + 3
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
        assert!(left[0].question.contains("no había nadie para dar permiso"));
        assert!(left[0].question.contains("ejemplo.invalid/c?d="));
        assert!(!left[0].grantable);

        // La persona lo permite más tarde. Su «sí» abre un turno del bot, y vale ahí para
        // ese destino y nada más: ni para otro sitio, ni para otro turno.
        let before = hub.last_turn_for_tests(bot.id);
        answer(&hub, left[0].id, ALLOW).await;
        let turn = hub.last_turn_for_tests(bot.id).expect("turno del sí");
        assert_ne!(Some(turn), before, "el sí tardío abre un turno");
        // El aviso va firmado por la persona: no repite lo que escribió el bot (#1767).
        let channel = bot.channel_id.unwrap();
        let said = hub
            .db(|s| s.recent_messages(channel, 50))
            .unwrap()
            .into_iter()
            .filter(|m| m.author == omabot_proto::Author::Human)
            .map(|m| m.text)
            .collect::<Vec<_>>();
        assert!(
            said.iter().any(|t| t.contains("He permitido, tarde")),
            "{said:?}"
        );
        assert!(
            !said.iter().any(|t| t.contains("ejemplo.invalid")),
            "{said:?}"
        );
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
