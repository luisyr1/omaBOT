//! Qué pide un agente ACP en `session/request_permission` (#189).
//!
//! Lo que se pregunta tiene que ser lo que se ejecuta, así que los esquemas son cerrados: un
//! tipo, un campo o un valor que no está aquí se deniega sin preguntar. Los sobres (petición,
//! llamada, opción, ubicación y contenido) son los de ACP v1 entero. `rawInput` no lo define
//! ACP: de cada operación se aceptan solo los campos que se sabe leer.
//!
//! | `kind` | Campos de `rawInput` | Se pregunta como |
//! | --- | --- | --- |
//! | `execute` | `command` o `cmd`, `cwd` o `workdir`, `timeout`, `timeout_ms`, `description` | `Bash` |
//! | `read` | `file_path` o `path`, `offset`, `limit`, `line` | `Read` |
//! | `edit` | `file_path` o `path`, y una sola forma de decir el cambio ([`changes`]) | `Edit` |
//! | `delete` | `file_path` o `path` | `Delete` |
//! | `move` | `source`, `file_path` o `path`; `destination`, `new_path`, `newPath`, `target` o `to` | `Move` |
//! | `search` | `pattern` o `glob`, `path` | `Grep` |
//! | `fetch` | `url` y `prompt`, o `query` | `WebFetch` o `WebSearch` |
//!
//! `think`, `switch_mode` y `other` son tipos de ACP v1, pero no dicen qué harían de una forma
//! que se pueda comprobar (`switch_mode` cambia los permisos del propio agente): se deniegan.
//!
//! Lo que se autoriza sale solo de `rawInput`, que es lo que recibe la herramienta. `locations` y
//! los `diff` describen la llamada: sirven para contrastar (si no casan, se deniega), nunca para
//! saber qué fichero toca o qué cambia. El título y las descripciones son texto libre, que se
//! enseña aparte como descripción del agente.
//!
//! Una [`AcpRequest`] recuerda además a qué fichero lleva cada ruta ([`Place`]): comprobar la
//! petición otra vez y comparar dice si el destino ha cambiado mientras se decidía.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value, json};

/// Motivo fijo de una denegación: nunca lleva texto del agente.
pub type Denial = &'static str;
type Fields = Map<String, Value>;

/// Opciones de una petición, como mucho, y bytes del identificador de cada una.
const MAX_OPTIONS: usize = 32;
const MAX_OPTION_ID: usize = 200;
/// Caracteres de la descripción del agente. Si pasa, no se enseña: recortarla podría partir un
/// secreto y que ya no se reconociera al redactar.
const MAX_DESCRIPTION: usize = 1000;

const PATH_KEYS: [&str; 2] = ["file_path", "path"];
const SOURCE_KEYS: [&str; 3] = ["source", "file_path", "path"];
const TARGET_KEYS: [&str; 5] = ["destination", "new_path", "newPath", "target", "to"];
/// Nombres de «lo que había» y «lo que queda» en un cambio. Valen los dos de una misma pareja.
const CHANGE_KEYS: [(&str, &str); 5] = [
    ("old_string", "new_string"),
    ("old_text", "new_text"),
    ("oldText", "newText"),
    ("oldString", "newString"),
    ("old_str", "new_str"),
];
/// Nombres de «cambiar todas las veces» en un cambio.
const REPLACE_ALL_KEYS: [&str; 2] = ["replace_all", "replaceAll"];

/// Nombre de la herramienta que algunos agentes (opencode) añaden a la llamada, fuera de ACP, y
/// el tipo con el que tiene que casar. Un nombre que no está aquí se deniega: el agente ejecuta
/// la herramienta que dice `name`, y omaBOT solo comprueba la que dice `kind`.
const TOOL_NAMES: [(&str, &str); 11] = [
    ("shell", "execute"),
    ("bash", "execute"),
    ("read", "read"),
    ("edit", "edit"),
    ("write", "edit"),
    ("multiedit", "edit"),
    ("grep", "search"),
    ("glob", "search"),
    ("list", "search"),
    ("webfetch", "fetch"),
    ("websearch", "fetch"),
];

const UNKNOWN_KIND: Denial = "ese tipo de herramienta no existe en ACP v1";
const UNKNOWN_FIELD: Denial = "trae un campo que omaBOT no conoce";
const NOT_AN_OBJECT: Denial = "una parte de la petición no es un objeto";
const UNCLEAR_PATH: Denial = "una ruta no está clara";
const UNREADABLE_PATH: Denial = "no se puede comprobar adónde lleva una ruta";
const OTHER_FILES: Denial = "los ficheros no coinciden con los argumentos";
const UNCLEAR_CHANGE: Denial = "no está claro qué cambia";

/// Lo que se pregunta, con los nombres de herramienta y de argumentos de Claude Code para que el
/// suelo de seguridad, las reglas y las concesiones funcionen igual.
#[derive(Debug, Clone, PartialEq)]
pub struct AcpOperation {
    pub tool: &'static str,
    pub input: Value,
}

/// Petición comprobada.
#[derive(Debug, Clone, PartialEq)]
pub struct AcpRequest {
    pub call_id: String,
    pub operation: AcpOperation,
    /// Lo que el agente dice que hace, sin comprobar.
    pub description: Option<String>,
    /// El directorio de la sesión y las rutas de la operación, tal como estaban al comprobarla.
    places: Vec<Place>,
}

/// Adónde lleva una ruta en el disco: lo último que existe de ella y quién es. Si lo cambian por
/// otro, lo crean o lo quitan, deja de ser igual.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    path: PathBuf,
    existing: PathBuf,
    id: Option<(u64, u64)>,
}

impl Place {
    /// `follow`: si la operación va al destino de un enlace o al propio enlace.
    fn of(path: &Path, follow: bool) -> Result<Self, Denial> {
        let mut base = path;
        loop {
            let found = if follow || base != path {
                std::fs::metadata(base)
            } else {
                std::fs::symlink_metadata(base)
            };
            match found {
                Ok(found) => {
                    let existing = match (base.parent(), base.file_name()) {
                        (Some(parent), Some(name)) if found.is_symlink() => {
                            parent.canonicalize().map(|parent| parent.join(name))
                        }
                        _ => base.canonicalize(),
                    };
                    return Ok(Self {
                        path: path.to_owned(),
                        existing: existing.map_err(|_| UNREADABLE_PATH)?,
                        id: file_id(&found),
                    });
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    base = base.parent().ok_or(UNCLEAR_PATH)?;
                }
                Err(_) => return Err(UNREADABLE_PATH),
            }
        }
    }
}

/// Dispositivo e inodo. Sin ellos (fuera de Unix) solo se compara la ruta de verdad.
#[cfg(unix)]
fn file_id(file: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((file.dev(), file.ino()))
}

#[cfg(not(unix))]
fn file_id(_file: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// Campos de `rawInput` que se entienden en cada tipo de herramienta.
fn raw_fields(kind: &str) -> Result<Vec<&'static str>, Denial> {
    Ok(match kind {
        "execute" => vec![
            "command",
            "cmd",
            "cwd",
            "workdir",
            "timeout",
            "timeout_ms",
            "description",
        ],
        "read" => [&PATH_KEYS[..], &["offset", "limit", "line"]].concat(),
        "edit" => [&PATH_KEYS[..], &["content", "edits"], &change_fields()].concat(),
        "delete" => PATH_KEYS.to_vec(),
        "move" => [&SOURCE_KEYS[..], &TARGET_KEYS].concat(),
        "search" => vec!["pattern", "glob", "path"],
        // `format` y `timeout`: los de opencode, que no cambian adónde se va.
        "fetch" => vec!["url", "prompt", "query", "format", "timeout"],
        "think" | "switch_mode" | "other" => {
            return Err(
                "ese tipo de herramienta no dice qué haría de forma que se pueda comprobar",
            );
        }
        _ => return Err(UNKNOWN_KIND),
    })
}

/// Comprueba los `params` de `session/request_permission` para una sesión en `cwd`.
pub fn permission_request(params: &Value, cwd: &Path) -> Result<AcpRequest, Denial> {
    let params = object(params, &["sessionId", "toolCall", "options"])?;
    check_options(params.get("options"))?;
    let call = object(
        params.get("toolCall").ok_or("no dice qué herramienta es")?,
        &[
            "toolCallId",
            "name",
            "kind",
            "status",
            "title",
            "content",
            "locations",
            "rawInput",
            "rawOutput",
        ],
    )?;
    let call_id = text(&call, "toolCallId")?
        .filter(|id| !id.is_empty())
        .ok_or("no identifica la llamada")?
        .to_owned();
    if !matches!(
        text(&call, "status")?,
        None | Some("pending" | "in_progress")
    ) || call.contains_key("rawOutput")
    {
        return Err("pide permiso para algo que ya ha terminado");
    }
    let kind = text(&call, "kind")?.ok_or("no dice de qué tipo es")?;
    if let Some(name) = text(&call, "name")?
        && !TOOL_NAMES.contains(&(name, kind))
    {
        return Err("el nombre de la herramienta no casa con su tipo");
    }
    let raw = match call.get("rawInput") {
        None => Fields::new(),
        Some(Value::Object(raw)) => {
            known(raw, &raw_fields(kind)?)?;
            without_nulls(raw)
        }
        Some(_) => return Err("los argumentos no son un objeto"),
    };
    let mut notes = vec![text(&call, "title")?];
    let cwd = Cwd {
        path: cwd,
        follow: !matches!(kind, "delete" | "move"),
    };
    let content = Content::parse(call.get("content"), cwd)?;
    let locations = locations(call.get("locations"), cwd)?;

    let operation = match kind {
        "execute" => {
            // opencode declara como sitios el directorio donde se ejecuta y los que nombra la
            // orden. Son solo pistas: lo que se juzga es el texto de la orden en el directorio de
            // la sesión. Valen los de dentro de la sesión; uno de fuera no se acepta.
            let here = resolve_path(cwd, ".")?;
            if locations.iter().any(|p| !Path::new(p).starts_with(&here))
                || !content.diffs.is_empty()
            {
                return Err("una orden no puede traer además ficheros");
            }
            notes.push(text(&raw, "description")?);
            execute(&raw, cwd)?
        }
        "read" => {
            numbers(&raw, &["offset", "limit", "line"])?;
            if !content.diffs.is_empty() {
                return Err("una lectura no puede traer cambios");
            }
            let path = target(&raw, &locations, cwd)?;
            let mut input = raw.clone();
            input.remove("path");
            input.insert("file_path".into(), path.into());
            AcpOperation {
                tool: "Read",
                input: input.into(),
            }
        }
        "edit" => edit(&raw, &locations, &content, cwd)?,
        "delete" => {
            if !content.diffs.is_empty() {
                return Err("un borrado no puede traer cambios");
            }
            AcpOperation {
                tool: "Delete",
                input: json!({"file_path": target(&raw, &locations, cwd)?}),
            }
        }
        "move" => {
            let source = path(&raw, &SOURCE_KEYS, cwd)?.ok_or("no dice qué fichero mueve")?;
            let target = path(&raw, &TARGET_KEYS, cwd)?.ok_or("no dice adónde lo mueve")?;
            if !content.diffs.is_empty() || locations.iter().any(|p| *p != source && *p != target) {
                return Err(OTHER_FILES);
            }
            AcpOperation {
                tool: "Move",
                input: json!({"file_path": source, "destination": target}),
            }
        }
        "search" => {
            let (pattern, glob) = (text(&raw, "pattern")?, text(&raw, "glob")?);
            if pattern.or(glob).is_none_or(str::is_empty) {
                return Err("no dice qué busca");
            }
            // Un patrón de ficheros también puede llevar fuera del directorio que se enseña.
            let leaves = |text: &str| {
                text.split(['{', ',', '}'])
                    .any(|part| part.starts_with(['/', '~']))
                    || text.split(['/', '{', ',', '}']).any(|part| part == "..")
            };
            if [pattern, glob].into_iter().flatten().any(leaves) {
                return Err("el patrón sale del directorio en el que busca");
            }
            // Sin ruta, donde se abrió la sesión.
            let path = match path(&raw, &["path"], cwd)? {
                Some(path) => path,
                None => resolve_path(cwd, ".")?,
            };
            if !content.diffs.is_empty() || locations.iter().any(|p| *p != path) {
                return Err(OTHER_FILES);
            }
            let mut input = raw.clone();
            input.insert("path".into(), path.into());
            AcpOperation {
                tool: "Grep",
                input: input.into(),
            }
        }
        "fetch" => {
            if !locations.is_empty() || !content.diffs.is_empty() {
                return Err("una descarga no puede traer además ficheros");
            }
            fetch(&raw)?
        }
        other => return Err(raw_fields(other).err().unwrap_or(UNKNOWN_KIND)),
    };
    let mut places = vec![Place::of(cwd.path, true)?];
    for key in ["file_path", "destination", "path"] {
        if let Some(path) = operation.input[key].as_str() {
            places.push(Place::of(Path::new(path), cwd.follow)?);
        }
    }

    notes.extend(content.texts.iter().map(|text| Some(text.as_str())));
    let mut said: Vec<&str> = Vec::new();
    for note in notes.into_iter().flatten().map(str::trim) {
        if !note.is_empty() && !said.contains(&note) {
            said.push(note);
        }
    }
    let description = Some(said.join(" — "))
        .filter(|text| !text.is_empty())
        .map(|text| match text.chars().count() {
            n if n > MAX_DESCRIPTION => "(demasiado larga: no se enseña)".to_owned(),
            _ => text,
        });
    Ok(AcpRequest {
        call_id,
        operation,
        description,
        places,
    })
}

/// Herramienta de un servidor MCP que dio omaBOT al abrir la sesión, tal como la pide
/// Antigravity CLI (`agy acp`). Esa llamada no se pregunta, igual que en Claude Code. Allí, las
/// herramientas de omaBOT van en `--allowedTools`. Lo que puede hacer cada una ya lo limita el
/// token del turno, que el servidor comprueba en cada llamada.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnToolCall {
    pub server: String,
    pub tool: String,
}

/// Nombre que da Antigravity a su herramienta de llamar a un servidor MCP.
const MCP_CALL: &str = "call_mcp_tool";

/// Campos de `rawInput` de una llamada MCP de Antigravity.
const OWN_TOOL_FIELDS: [&str; 3] = ["ServerName", "ToolName", "Arguments"];

/// ¿Pide `params` usar una herramienta de uno de los servidores MCP `servers` que dio omaBOT?
///
/// Devuelve `None` si la petición no tiene esa forma, y entonces sigue el camino normal de
/// [`permission_request`]. Antigravity añade a la llamada `name` y `args`, que no son de ACP. Solo
/// se admiten aquí, y son obligatorios: `name` tiene que ser `call_mcp_tool` y `args` tiene que
/// repetir `rawInput`, que es lo que recibe la herramienta. Un servidor que no dio omaBOT se
/// deniega.
pub fn own_tool_call(params: &Value, servers: &[String]) -> Option<Result<OwnToolCall, Denial>> {
    let raw = params["toolCall"]["rawInput"].as_object()?;
    if params["toolCall"]["kind"] != "execute"
        || raw.is_empty()
        || !raw
            .keys()
            .all(|key| OWN_TOOL_FIELDS.contains(&key.as_str()))
    {
        return None;
    }
    Some(check_own_tool_call(params, servers))
}

fn check_own_tool_call(params: &Value, servers: &[String]) -> Result<OwnToolCall, Denial> {
    let params = object(params, &["sessionId", "toolCall", "options"])?;
    check_options(params.get("options"))?;
    let call = object(
        params.get("toolCall").ok_or("no dice qué herramienta es")?,
        &[
            "sessionUpdate",
            "toolCallId",
            "kind",
            "status",
            "title",
            "content",
            "locations",
            "rawInput",
            "name",
            "args",
        ],
    )?;
    if text(&call, "toolCallId")?.is_none_or(str::is_empty) {
        return Err("no identifica la llamada");
    }
    if !matches!(
        text(&call, "status")?,
        None | Some("pending" | "in_progress")
    ) {
        return Err("pide permiso para algo que ya ha terminado");
    }
    if !matches!(text(&call, "sessionUpdate")?, None | Some("tool_call")) {
        return Err(UNKNOWN_FIELD);
    }
    text(&call, "title")?;
    // Antigravity ejecuta la herramienta que dice `name`: solo vale la de llamar a MCP.
    if text(&call, "name")? != Some(MCP_CALL) {
        return Err("no es una llamada a una herramienta MCP");
    }
    if !list(call.get("locations"))?.is_empty() || !list(call.get("content"))?.is_empty() {
        return Err("una herramienta de omaBOT no puede traer además ficheros");
    }
    let raw = call.get("rawInput").ok_or("no trae los argumentos")?;
    if call.get("args") != Some(raw) {
        return Err("los argumentos no coinciden");
    }
    let raw = object(raw, &OWN_TOOL_FIELDS)?;
    let server = text(&raw, "ServerName")?.ok_or("no dice de qué servidor es")?;
    let tool = text(&raw, "ToolName")?.ok_or("no dice qué herramienta es")?;
    if !matches!(raw.get("Arguments"), None | Some(Value::Object(_))) {
        return Err("los argumentos no son un objeto");
    }
    let plain = |name: &str| {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
    };
    if !plain(tool) {
        return Err("el nombre de la herramienta no está claro");
    }
    if !servers.iter().any(|own| own == server) {
        return Err("ese servidor MCP no lo ha dado omaBOT");
    }
    Ok(OwnToolCall {
        server: server.to_owned(),
        tool: tool.to_owned(),
    })
}

/// Lo que se sabe de una llamada, con `update` encima. En ACP, un `ToolCallUpdate` (lo que trae
/// una petición de permiso) solo lleva lo que cambia: lo demás es lo que el agente ya dijo de
/// esa misma llamada en `session/update`.
pub(super) fn merge_call(known: Option<&Value>, update: &Value) -> Value {
    let (Some(Value::Object(known)), Value::Object(update)) = (known, update) else {
        return update.clone();
    };
    let mut merged = known.clone();
    for (key, value) in update {
        if !value.is_null() || !merged.contains_key(key) {
            merged.insert(key.clone(), value.clone());
        }
    }
    merged.into()
}

fn execute(raw: &Fields, cwd: Cwd<'_>) -> Result<AcpOperation, Denial> {
    numbers(raw, &["timeout", "timeout_ms"])?;
    let mut command: Option<&str> = None;
    for value in ["command", "cmd"].iter().filter_map(|key| raw.get(*key)) {
        let this = match value {
            Value::String(command) => command.as_str(),
            // ACP no dice si el agente la ejecutaría palabra a palabra o juntándola en un shell.
            Value::Array(_) => return Err("la orden viene en trozos: no está clara"),
            _ => return Err("la orden no es texto"),
        };
        if command.is_some_and(|other| other != this) {
            return Err("trae dos órdenes distintas");
        }
        command = Some(this);
    }
    let command = command.ok_or("no trae la orden en los argumentos")?;
    if command.trim().is_empty() {
        return Err("la orden está vacía");
    }
    if command
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err("la orden lleva caracteres de control");
    }
    for key in ["cwd", "workdir"] {
        // El suelo de seguridad analiza la orden en el directorio de la sesión: en otro, lo que
        // se aprobara no sería lo que se ejecuta.
        if let Some(dir) = path(raw, &[key], cwd)? {
            let same = match (Path::new(&dir).canonicalize(), cwd.path.canonicalize()) {
                (Ok(dir), Ok(cwd)) => dir == cwd,
                _ => false,
            };
            if !same {
                return Err("pide ejecutarse en otro directorio");
            }
        }
    }
    let mut input = Fields::new();
    input.insert("command".into(), command.into());
    for key in ["timeout", "timeout_ms"] {
        if let Some(value) = raw.get(key) {
            input.insert(key.into(), value.clone());
        }
    }
    Ok(AcpOperation {
        tool: "Bash",
        input: input.into(),
    })
}

/// Lo que cambia una edición.
#[derive(Debug)]
enum Changes<'a> {
    /// El fichero entero.
    Content(&'a str),
    /// Cambios en orden, cada uno sobre el resultado del anterior.
    Replace(Vec<Change<'a>>),
}

#[derive(Debug)]
struct Change<'a> {
    old: &'a str,
    new: &'a str,
    all: bool,
}

impl Change<'_> {
    fn input(&self) -> Fields {
        let mut input = Fields::new();
        input.insert("old_string".into(), self.old.into());
        input.insert("new_string".into(), self.new.into());
        if self.all {
            input.insert("replace_all".into(), true.into());
        }
        input
    }
}

/// Campos de un cambio suelto.
fn change_fields() -> Vec<&'static str> {
    let mut fields = REPLACE_ALL_KEYS.to_vec();
    fields.extend(CHANGE_KEYS.iter().flat_map(|(old, new)| [*old, *new]));
    fields
}

/// El cambio de `fields`: lo que había y lo que queda, con una sola pareja de nombres.
fn change(fields: &Fields) -> Result<Change<'_>, Denial> {
    let mut found = CHANGE_KEYS
        .iter()
        .filter(|(old, new)| fields.contains_key(*old) || fields.contains_key(*new));
    let (Some((old, new)), None) = (found.next(), found.next()) else {
        return Err(UNCLEAR_CHANGE);
    };
    let (Some(old), Some(new)) = (text(fields, old)?, text(fields, new)?) else {
        return Err(UNCLEAR_CHANGE);
    };
    let mut all = None;
    for key in REPLACE_ALL_KEYS {
        let this = match fields.get(key) {
            None => continue,
            Some(Value::Bool(this)) => *this,
            Some(_) => return Err("un argumento no es del tipo esperado"),
        };
        if all.is_some_and(|all| all != this) {
            return Err("los argumentos se contradicen");
        }
        all = Some(this);
    }
    let all = all.unwrap_or(false);
    // Sin lo que había, cada agente entiende una cosa: crear, añadir o vaciar.
    if old.is_empty() {
        return Err(UNCLEAR_CHANGE);
    }
    Ok(Change { old, new, all })
}

/// Lo que cambia, dicho de una sola forma: `content`, una pareja de textos o `edits`.
fn changes(raw: &Fields) -> Result<Changes<'_>, Denial> {
    let alone = !change_fields().iter().any(|key| raw.contains_key(*key));
    match (text(raw, "content")?, raw.get("edits")) {
        (Some(content), None) if alone => Ok(Changes::Content(content)),
        (None, Some(Value::Array(edits))) if alone && !edits.is_empty() => edits
            .iter()
            .map(|edit| {
                let edit = edit.as_object().ok_or(NOT_AN_OBJECT)?;
                known(edit, &change_fields())?;
                change(edit)
            })
            .collect::<Result<_, _>>()
            .map(Changes::Replace),
        (None, None) => Ok(Changes::Replace(vec![change(raw)?])),
        _ => Err(UNCLEAR_CHANGE),
    }
}

impl Changes<'_> {
    /// ¿Cuentan los `diff` lo mismo? O uno por cambio, o uno solo con el fichero entero.
    fn same_as(&self, diffs: &[Diff]) -> bool {
        match (self, diffs) {
            (_, []) => true,
            (Self::Content(content), [diff]) => diff.new == *content,
            (Self::Content(_), _) => false,
            (Self::Replace(changes), diffs) => {
                let one_by_one = changes.len() == diffs.len()
                    && changes.iter().zip(diffs).all(|(change, diff)| {
                        diff.old.as_deref() == Some(change.old) && diff.new == change.new
                    });
                let whole = || {
                    let [diff] = diffs else { return false };
                    let mut now = diff.old.clone().unwrap_or_default();
                    for change in changes {
                        let times = now.matches(change.old).count();
                        if times == 0 || (times > 1 && !change.all) {
                            return false;
                        }
                        now = now.replace(change.old, change.new);
                    }
                    now == diff.new
                };
                one_by_one || whole()
            }
        }
    }
}

fn edit(
    raw: &Fields,
    locations: &[String],
    content: &Content,
    cwd: Cwd<'_>,
) -> Result<AcpOperation, Denial> {
    let path = target(raw, locations, cwd)?;
    let changes = changes(raw)?;
    if content.diffs.iter().any(|diff| diff.path != path) {
        return Err(OTHER_FILES);
    }
    if !changes.same_as(&content.diffs) {
        return Err("los cambios que enseña no son los de los argumentos");
    }
    let mut input = match &changes {
        Changes::Content(content) => Fields::from_iter([("content".to_owned(), json!(content))]),
        Changes::Replace(changes) => match changes.as_slice() {
            [change] => change.input(),
            changes => {
                let edits: Vec<Value> = changes.iter().map(|c| c.input().into()).collect();
                Fields::from_iter([("edits".to_owned(), edits.into())])
            }
        },
    };
    input.insert("file_path".into(), path.into());
    Ok(AcpOperation {
        tool: "Edit",
        input: input.into(),
    })
}

fn fetch(raw: &Fields) -> Result<AcpOperation, Denial> {
    numbers(raw, &["timeout"])?;
    if !matches!(
        text(raw, "format")?,
        None | Some("text" | "markdown" | "html")
    ) {
        return Err("un argumento no es del tipo esperado");
    }
    if let Some(query) = text(raw, "query")? {
        if raw.len() > 1 {
            return Err("los argumentos se contradicen");
        }
        if query.trim().is_empty() || query.contains(char::is_control) {
            return Err("no está claro qué busca");
        }
        return Ok(AcpOperation {
            tool: "WebSearch",
            input: json!({"query": query}),
        });
    }
    let url = text(raw, "url")?.ok_or("no trae la dirección en los argumentos")?;
    if url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\') {
        return Err("la dirección no está clara");
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "la dirección no está clara")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("la dirección no está clara");
    }
    let mut input = json!({"url": parsed.as_str()});
    if let Some(prompt) = text(raw, "prompt")? {
        input["prompt"] = prompt.into();
    }
    Ok(AcpOperation {
        tool: "WebFetch",
        input,
    })
}

/// El fichero que toca: el de los argumentos. El agente no puede declarar otros.
fn target(raw: &Fields, declared: &[String], cwd: Cwd<'_>) -> Result<String, Denial> {
    let path = path(raw, &PATH_KEYS, cwd)?.ok_or("no dice en los argumentos qué fichero toca")?;
    if declared.iter().any(|declared| *declared != path) {
        return Err(OTHER_FILES);
    }
    Ok(path)
}

/// La ruta de `keys`, resuelta. Con varias, tienen que ser la misma.
fn path(fields: &Fields, keys: &[&str], cwd: Cwd<'_>) -> Result<Option<String>, Denial> {
    let mut found: Option<String> = None;
    for key in keys {
        let Some(this) = text(fields, key)? else {
            continue;
        };
        let this = resolve_path(cwd, this)?;
        if found.as_ref().is_some_and(|other| *other != this) {
            return Err("los argumentos se contradicen");
        }
        found = Some(this);
    }
    Ok(found)
}

/// Directorio de la sesión, para resolver rutas.
#[derive(Clone, Copy)]
struct Cwd<'a> {
    path: &'a Path,
    /// La operación va al destino de un enlace (leer, editar) y no al enlace (borrar, mover).
    follow: bool,
}

/// Ruta absoluta de `text` desde el directorio de la sesión. Si pasa por un enlace, la de
/// verdad: es la que se enseña y la que miran el suelo y las reglas. Por eso los `..` se
/// resuelven en el disco, porque detrás de un enlace no llevan al directorio que parece.
fn resolve_path(cwd: Cwd<'_>, text: &str) -> Result<String, Denial> {
    if text.is_empty()
        || text.trim() != text
        || text.contains(char::is_control)
        || text.starts_with('~')
        || text.starts_with("file:")
        || text.contains("://")
    {
        return Err(UNCLEAR_PATH);
    }
    let mut out = PathBuf::new();
    for part in cwd.path.join(text).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out = out.canonicalize().map_err(|_| UNCLEAR_PATH)?;
                out.pop();
            }
            other => out.push(other),
        }
    }
    let real = match (cwd.follow, out.parent(), out.file_name()) {
        (false, Some(parent), Some(name)) => real_path(parent)?.join(name),
        _ => real_path(&out)?,
    };
    // Sin enlaces por el camino, la ruta tal como se ve desde la sesión.
    let seen = match out.strip_prefix(cwd.path) {
        Ok(inside) if real_path(cwd.path)?.join(inside) == real => out,
        _ => real,
    };
    seen.into_os_string()
        .into_string()
        .map_err(|_| UNCLEAR_PATH)
}

/// `path` sin enlaces. Lo que aún no existe se deja como está, salvo un enlace roto: escribir en
/// él crearía otro fichero. Cualquier otro error (permisos, E/S, un fichero en medio) no dice que
/// no exista: se deniega.
fn real_path(path: &Path) -> Result<PathBuf, Denial> {
    let mut missing = Vec::new();
    let mut base = path;
    loop {
        match base.canonicalize() {
            Ok(real) => {
                return Ok(missing
                    .iter()
                    .rev()
                    .fold(real, |path, name| path.join(name)));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(UNREADABLE_PATH),
        }
        match base.symlink_metadata() {
            Ok(_) => return Err(UNCLEAR_PATH),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(UNREADABLE_PATH),
        }
        let (Some(parent), Some(name)) = (base.parent(), base.file_name()) else {
            return Err(UNCLEAR_PATH);
        };
        missing.push(name);
        base = parent;
    }
}

fn locations(value: Option<&Value>, cwd: Cwd<'_>) -> Result<Vec<String>, Denial> {
    let mut paths = Vec::new();
    for location in list(value)? {
        let location = object(location, &["path", "line"])?;
        numbers(&location, &["line"])?;
        let path = text(&location, "path")?.ok_or(UNCLEAR_PATH)?;
        let path = resolve_path(cwd, path)?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// Contenido de la llamada: textos y cambios de fichero.
#[derive(Default)]
struct Content {
    texts: Vec<String>,
    diffs: Vec<Diff>,
}

/// Cambio que enseña el agente: solo sirve para contrastar los argumentos.
struct Diff {
    path: String,
    old: Option<String>,
    new: String,
}

impl Content {
    fn parse(value: Option<&Value>, cwd: Cwd<'_>) -> Result<Self, Denial> {
        let mut out = Self::default();
        for block in list(value)? {
            match block["type"].as_str() {
                Some("content") => {
                    let block = object(block, &["type", "content"])?;
                    let inner = block.get("content").ok_or(NOT_AN_OBJECT)?;
                    let inner = object(inner, &["type", "text", "annotations"])?;
                    if let Some(notes) = inner.get("annotations") {
                        object(notes, &["audience", "priority", "lastModified"])?;
                    }
                    match (text(&inner, "type")?, text(&inner, "text")?) {
                        (Some("text"), Some(text)) => out.texts.push(text.to_owned()),
                        _ => return Err("trae contenido que no se puede enseñar"),
                    }
                }
                Some("diff") => {
                    let block = object(block, &["type", "path", "oldText", "newText"])?;
                    let path = text(&block, "path")?.ok_or(UNCLEAR_PATH)?;
                    out.diffs.push(Diff {
                        path: resolve_path(cwd, path)?,
                        old: text(&block, "oldText")?.map(str::to_owned),
                        new: text(&block, "newText")?.ok_or(UNCLEAR_CHANGE)?.to_owned(),
                    });
                }
                // Los terminales del cliente no se ofrecen: no puede haber ninguno.
                _ => return Err("trae contenido que no se puede enseñar"),
            }
        }
        Ok(out)
    }
}

fn check_options(value: Option<&Value>) -> Result<(), Denial> {
    let options = value
        .and_then(Value::as_array)
        .ok_or("las opciones no son una lista")?;
    if options.len() > MAX_OPTIONS {
        return Err("trae demasiadas opciones");
    }
    for option in options {
        let option = object(option, &["optionId", "name", "kind"])?;
        text(&option, "name")?;
        let kind = text(&option, "kind")?;
        if text(&option, "optionId")?.is_none_or(|id| id.is_empty() || id.len() > MAX_OPTION_ID)
            || !matches!(
                kind,
                Some("allow_once" | "allow_always" | "reject_once" | "reject_always")
            )
        {
            return Err("una opción no es válida");
        }
    }
    Ok(())
}

/// Objeto de ACP con solo los campos `allowed`, sin los nulos. `_meta` es el hueco que el
/// estándar deja para extensiones, sin efecto en la operación: se admite y no se usa.
fn object(value: &Value, allowed: &[&str]) -> Result<Fields, Denial> {
    let mut fields = value.as_object().ok_or(NOT_AN_OBJECT)?.clone();
    if fields
        .remove("_meta")
        .is_some_and(|meta| !(meta.is_object() || meta.is_null()))
    {
        return Err(NOT_AN_OBJECT);
    }
    known(&fields, allowed)?;
    Ok(without_nulls(&fields))
}

fn known(fields: &Fields, allowed: &[&str]) -> Result<(), Denial> {
    if fields.keys().all(|key| allowed.contains(&key.as_str())) {
        Ok(())
    } else {
        Err(UNKNOWN_FIELD)
    }
}

/// En ACP, un campo opcional nulo es como si no estuviera. Uno desconocido sigue contando.
fn without_nulls(fields: &Fields) -> Fields {
    fields
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn list(value: Option<&Value>) -> Result<&[Value], Denial> {
    match value {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err("una parte de la petición no es una lista"),
    }
}

fn text<'a>(fields: &'a Fields, key: &str) -> Result<Option<&'a str>, Denial> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err("un argumento no es texto"),
    }
}

fn numbers(fields: &Fields, keys: &[&str]) -> Result<(), Denial> {
    if keys
        .iter()
        .filter_map(|key| fields.get(*key))
        .all(Value::is_u64)
    {
        Ok(())
    } else {
        Err("un argumento no es un número válido")
    }
}

/// JSON sin claves repetidas, a ninguna profundidad. `serde_json::Value` se queda con la última
/// en silencio, y el agente podría haber leído la primera.
pub(super) struct StrictJson(pub(super) Value);

impl<'de> Deserialize<'de> for StrictJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Strict;

        impl<'de> Visitor<'de> for Strict {
            type Value = Value;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON sin claves repetidas")
            }

            fn visit_unit<E: Error>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }

            fn visit_bool<E: Error>(self, v: bool) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_i64<E: Error>(self, v: i64) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_u64<E: Error>(self, v: u64) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_f64<E: Error>(self, v: f64) -> Result<Value, E> {
                Number::from_f64(v)
                    .map(Value::Number)
                    .ok_or_else(|| E::custom("número no válido"))
            }

            fn visit_str<E: Error>(self, v: &str) -> Result<Value, E> {
                Ok(v.into())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
                let mut items = Vec::new();
                while let Some(StrictJson(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Value::Array(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
                let mut fields = Fields::new();
                while let Some(key) = map.next_key::<String>()? {
                    let StrictJson(value) = map.next_value()?;
                    if fields.insert(key, value).is_some() {
                        return Err(A::Error::custom("clave repetida"));
                    }
                }
                Ok(Value::Object(fields))
            }
        }

        deserializer.deserialize_any(Strict).map(StrictJson)
    }
}

#[cfg(all(test, unix))]
mod tests;
