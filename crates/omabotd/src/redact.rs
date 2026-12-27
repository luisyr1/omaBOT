//! Redacción de secretos (#73).
//!
//! Antes de guardar o emitir argumentos y resultados de herramientas, salidas de órdenes,
//! errores de turno y la línea de tiempo, el texto pasa por [`redact`]: los patrones de
//! secretos conocidos se sustituyen por [`MARK`]. Es una función pura (salvo la lista de
//! valores exactos que se le pasa) y no asigna memoria si no encuentra nada.
//!
//! Patrones (inspirados en las reglas de gitleaks; el código es propio):
//!
//! | Qué | Ejemplo |
//! |---|---|
//! | Claves privadas PEM | `-----BEGIN OPENSSH PRIVATE KEY----- … -----END …` |
//! | Cabecera `Authorization` | `Authorization: token …`, `authorization=Basic …` |
//! | `Bearer` | `Bearer eyJ…` |
//! | Credenciales en URL | `https://usuario:clave@host`, `socks5://u:clave@proxy`, `redis://:clave@host` |
//! | Google (Gemini, OAuth) | `AIza…` (39 caracteres), `ya29.…`, `GOCSPX-…` |
//! | Cabeceras con guion | `x-api-key: …`, `X-Auth-Token: …`, `Proxy-Authorization` (Basic, Bearer…) |
//! | GitHub | `ghp_…`, `gho_…`, `ghu_…`, `ghs_…`, `ghr_…`, `github_pat_…` |
//! | Gitea | `token <40+ hex>` |
//! | OpenAI, Anthropic, OpenRouter | `sk-…`, `sk-ant-…`, `sk-or-v1-…` |
//! | xAI | `xai-…` |
//! | Telegram | `123456789:AA…` (token de bot, también dentro de `…/bot<token>/…`) |
//! | JWT | `eyJ….eyJ….firma` |
//! | Asignaciones | `password=…`, `"api_key": "…"`, `GITHUB_TOKEN=…`, `OMABOT_TOOL_TOKEN=…` |
//! | Valores exactos | secretos leídos del llavero y tokens de herramientas vivos |
//!
//! Los marcadores de redacción se conservan al volver a filtrar el texto.

use std::borrow::Cow;
use std::sync::{LazyLock, Mutex, Weak};

use regex::{Regex, RegexSet};

/// Lo que queda en lugar de un secreto.
pub const MARK: &str = "[redactado]";

/// Busca el cierre en el original. Admite escapes con barra y las comillas
/// simples duplicadas de YAML. Sin cierre, la siguiente línea sigue protegida.
fn quote_closed(value: &str, quote: char) -> bool {
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            chars.next();
        } else if ch == quote {
            if quote == '\'' && chars.next_if_eq(&quote).is_some() {
                continue;
            }
            return true;
        }
    }
    false
}

/// Delimita los valores en el original antes de copiar nada del texto filtrado.
pub(crate) fn file_content(original: &str, text: &str) -> String {
    static ASSIGNMENT: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)[A-Z0-9_\-]*(?:password|passwd|token|secret|api[_\-]?key|access[_\-]?key)["']?[ \t]*[:=][ \t]*"#,
        )
    });
    let Ok(pattern) = &*ASSIGNMENT else {
        return MARK.to_owned();
    };
    if !pattern.is_match(original) {
        return text.to_owned();
    }
    if original.split('\n').count() != text.split('\n').count() {
        return MARK.to_owned();
    }
    let mut result = String::new();
    let mut block = None;
    let mut open_quote = None;
    for (raw, safe) in original.split('\n').zip(text.split_inclusive('\n')) {
        let indent = raw.len() - raw.trim_start().len();
        let continued = open_quote.is_some()
            || block.is_some_and(|base| raw.trim().is_empty() || indent > base);
        let mut assignments = pattern.find_iter(raw);
        let prefix = assignments.next();
        // Una línea que se va a omitir también puede abrir otro valor.
        // En shell, una barra final sin escapar une incluso líneas sin sangría.
        if continued || prefix.is_some() {
            let line = raw.trim_end_matches('\r');
            let slashes = line.len() - line.trim_end_matches('\\').len();
            if (continued && prefix.is_some()) || assignments.next().is_some() || slashes % 2 == 1 {
                return MARK.to_owned();
            }
        }
        if let Some(quote) = open_quote {
            if quote_closed(raw, quote) {
                open_quote = None;
            }
            continue;
        }
        if continued {
            continue;
        }
        let Some(prefix) = prefix else {
            block = None;
            result.push_str(safe);
            continue;
        };
        // Cubre también bloques con etiquetas, anclas o cabeceras ambiguas.
        // Una cadena abierta continúa incluso si pierde la sangría.
        block = Some(indent);
        let mut value = &raw[prefix.end()..];
        // En shell se pueden concatenar fragmentos sin comillas y entrecomillados.
        // No interpretes el primer cierre como fin del valor ni quites prefijos
        // como «!» según las reglas de YAML antes de comprobar la asignación.
        if prefix.as_str().trim_end().ends_with('=')
            && value.contains(['"', '\'', '`'])
            && safe.ends_with('\n')
        {
            return MARK.to_owned();
        }
        while value.starts_with(['!', '&']) {
            value = value
                .trim_start_matches(|c: char| !c.is_whitespace())
                .trim_start();
        }
        if value.starts_with("\"\"\"") || value.starts_with("'''") {
            return MARK.to_owned();
        }
        if let Some(quote @ ('"' | '\'')) = value.chars().next()
            && !quote_closed(&value[1..], quote)
        {
            open_quote = Some(quote);
        }
        // Si otra regla alteró la clave, no intentes calcular el desplazamiento.
        if safe.starts_with(&raw[..prefix.end()]) {
            result.push_str(&safe[..prefix.end()]);
        }
        // Las comillas delimitan la marca incluso tras escapar el salto en JSON.
        result.push_str("'[redactado]'");
        if safe.ends_with('\n') {
            result.push('\n');
        }
    }
    result
}

/// Longitud mínima de un valor exacto para redactarlo (evita tapar palabras cortas).
const MIN_KNOWN_LEN: usize = 8;

/// Regla: patrón y plantilla de sustitución (`${pre}` conserva lo que va delante).
///
/// Los límites de palabra son ASCII (`(?-u:\b)`): con `\b` Unicode el DFA perezoso de
/// `regex` se rinde ante texto no ASCII y la búsqueda es unas 20 veces más lenta.
struct Rule {
    pattern: &'static str,
    replacement: &'static str,
}

// La cabecera distingue un marcador previo de un valor real: con el esquema opcional,
// la expresión podría retroceder y tratar «token» o «Bearer» como el propio secreto.
const AUTH_HEADER: usize = 1;

const RULES: &[Rule] = &[
    // Claves privadas PEM, hasta su final (o hasta el final del texto si está cortada).
    Rule {
        pattern: r"-----BEGIN[A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----(?s:.*?)(?:-----END[A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
        replacement: "[redactado: clave privada]",
    },
    // Cabecera Authorization, con o sin esquema (token, Basic, Bearer…).
    Rule {
        pattern: r#"(?i)(?P<pre>(?-u:\b)authorization["']?\s*[:=]\s*["']?(?:(?:bearer|basic|token|digest)\s+)?)(?:(?P<masked>\[redactado\])|[^\s"',;\[][^\s"',;]*)"#,
        replacement: "${pre}[redactado]",
    },
    Rule {
        pattern: r"(?i)(?P<pre>(?-u:\b)bearer\s+)[A-Za-z0-9._~+/\-]{8,}=*",
        replacement: "${pre}[redactado]",
    },
    // GitHub.
    Rule {
        pattern: r"(?-u:\b)(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})",
        replacement: "[redactado]",
    },
    // Credenciales en el tramo de usuario de una URL (`esquema://usuario:clave@host`).
    // Exige `://` y `:` antes de `@`: `git@host:org/repo`, `ssh://git@host` y los correos
    // no coinciden. La clave llega hasta la última `@` antes de `/`, `?`, `#` o un espacio.
    // Va antes de las asignaciones: con el usuario `x-access-token`, el host se conserva.
    Rule {
        pattern: r#"(?i)(?P<pre>(?-u:\b)[a-z][a-z0-9+.\-]*://[^\s:/?#@\[\]"'<>]*:)[^\s/?#@"'<>\[][^\s/?#"'<>]*@"#,
        replacement: "${pre}[redactado]@",
    },
    // Gitea: 40 o más hexadecimales tras «token».
    Rule {
        pattern: r#"(?i)(?P<pre>(?-u:\b)token["']?\s*[:=]?\s*["']?)[0-9a-f]{40,}(?-u:\b)"#,
        replacement: "${pre}[redactado]",
    },
    // OpenAI, Anthropic (`sk-ant-`), OpenRouter (`sk-or-`) y xAI.
    Rule {
        pattern: r"(?-u:\b)(?:sk|xai)-[A-Za-z0-9_\-]{16,}",
        replacement: "[redactado]",
    },
    // Google: clave de API (Gemini, Maps…; `AIza` y 35 caracteres), token de acceso
    // OAuth (`ya29.`) y secreto de cliente OAuth (`GOCSPX-`).
    Rule {
        pattern: r"(?-u:\b)(?:AIza[0-9A-Za-z_\-]{35}|ya29\.[0-9A-Za-z_\-]{20,}|GOCSPX-[0-9A-Za-z_\-]{20,})",
        replacement: "[redactado]",
    },
    // Token de bot de Telegram (#138): `<id numérico>:<35 caracteres>`, también pegado a
    // `bot` en las URL de la Bot API.
    Rule {
        pattern: r"(?P<pre>(?-u:\b)bot)?[0-9]{6,12}:[A-Za-z0-9_\-]{30,}",
        replacement: "${pre}[redactado]",
    },
    // JWT.
    Rule {
        pattern: r"(?-u:\b)eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
        replacement: "[redactado]",
    },
    // Asignaciones: `password=…`, `"api_key": "…"`, `XXX_TOKEN=…`, `client_secret: …`.
    // Primero las asignaciones sin longitud mínima. Una comilla escapada forma parte
    // del valor. Solo el marcador completo cuenta como una redacción anterior.
    Rule {
        pattern: r#"(?i)(?P<pre>(?-u:\b)[A-Z0-9_\-]*(?:password|passwd|client[_\-]?secret|api[_\-]?key|access[_\-]?key)["']?\s*[:=]\s*")(?P<value>(?:\\.|[^"\\\n])+)""#,
        replacement: "${pre}[redactado]\"",
    },
    Rule {
        pattern: r#"(?i)(?P<pre>(?-u:\b)[A-Z0-9_\-]*(?:password|passwd|client[_\-]?secret|api[_\-]?key|access[_\-]?key)["']?\s*[:=]\s*')(?P<value>(?:\\.|[^'\\\n])+)'"#,
        replacement: "${pre}[redactado]'",
    },
    Rule {
        pattern: r#"(?i)(?P<pre>(?-u:\b)[A-Z0-9_\-]*(?:password|passwd|client[_\-]?secret|api[_\-]?key|access[_\-]?key)["']?\s*[:=]\s*)(?P<value>[^\s"'&;,)}<][^\s"'&;,)}]*)"#,
        replacement: "${pre}[redactado]",
    },
    // Con el valor entre comillas, hasta la comilla de cierre. El nombre admite guion medio
    // para las cabeceras HTTP (`x-api-key`, `api-key`, `X-Auth-Token`).
    Rule {
        pattern: r#"(?i)(?P<pre>(?:(?-u:\b)(?:password|passwd)|[A-Z0-9_\-]*(?:token|secret|api[_\-]?key|access[_\-]?key))["']?\s*[:=]\s*")[^"\n\[][^"\n]{5,}""#,
        replacement: "${pre}[redactado]\"",
    },
    Rule {
        pattern: r#"(?i)(?P<pre>(?:(?-u:\b)(?:password|passwd)|[A-Z0-9_\-]*(?:token|secret|api[_\-]?key|access[_\-]?key))["']?\s*[:=]\s*')[^'\n\[][^'\n]{5,}'"#,
        replacement: "${pre}[redactado]'",
    },
    Rule {
        pattern: r#"(?i)(?P<pre>(?:(?-u:\b)(?:password|passwd)|[A-Z0-9_\-]*(?:token|secret|api[_\-]?key|access[_\-]?key))["']?\s*[:=]\s*["']?)[^\s"'&;,)}\]\[][^\s"'&;,)}\]]{5,}"#,
        replacement: "${pre}[redactado]",
    },
];

fn already_masked(c: &regex::Captures<'_>) -> bool {
    c.name("masked").is_some() || c.name("value").is_some_and(|v| v.as_str() == MARK)
}

/// Cierre de una clave privada PEM.
static KEY_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----END[A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----").expect("cierre de clave")
});

static COMPILED: LazyLock<(RegexSet, Vec<Regex>)> = LazyLock::new(|| {
    let set = RegexSet::new(RULES.iter().map(|r| r.pattern)).expect("patrones de redacción");
    let each = RULES
        .iter()
        .map(|r| Regex::new(r.pattern).expect("patrón de redacción"))
        .collect();
    (set, each)
});

/// Sustituye los secretos de `text` por [`MARK`]: los patrones conocidos y, además, cada
/// valor exacto de `known` (de al menos 8 caracteres). Sin nada que redactar devuelve el
/// mismo texto prestado.
pub fn redact<'a>(text: &'a str, known: &[String]) -> Cow<'a, str> {
    let (set, each) = &*COMPILED;
    let mut out = Cow::Borrowed(text);
    for value in known.iter().filter(|v| v.len() >= MIN_KNOWN_LEN) {
        if out.contains(value.as_str()) {
            out = Cow::Owned(out.replace(value.as_str(), MARK));
        }
    }
    let hits = set.matches(&out);
    if !hits.matched_any() {
        return out;
    }
    for i in hits.iter() {
        let (rule, re) = (&RULES[i], &each[i]);
        let replaced = if i == AUTH_HEADER {
            re.replace_all(&out, |c: &regex::Captures<'_>| {
                if c.name("masked").is_some() {
                    c[0].to_owned()
                } else {
                    format!("{}{MARK}", &c["pre"])
                }
            })
        } else {
            re.replace_all(&out, rule.replacement)
        };
        if let Cow::Owned(s) = replaced {
            out = Cow::Owned(s);
        }
    }
    out
}

/// Como [`redact`], sobre las líneas de un trozo (sin saltos dentro) y sin cambiar cuántas son:
/// un secreto de varias líneas deja una marca en cada una. Lo que se corta por el final, como
/// una clave privada sin cerrar, no pasa de este trozo. Si lo que falta es el principio, se
/// tapa desde el comienzo del trozo hasta su cierre.
pub(crate) fn redact_lines(lines: &[&str], known: &[String]) -> Vec<String> {
    let mut out = redact_whole_lines(lines, known);
    // Los cierres con su principio ya no están: el que queda es de una clave partida.
    if let Some(last) = out.iter().rposition(|line| KEY_END.is_match(line)) {
        for line in out.iter_mut().take(last + 1) {
            *line = MARK.to_owned();
        }
    }
    out
}

fn redact_whole_lines(lines: &[&str], known: &[String]) -> Vec<String> {
    let text = lines.join("\n");
    let whole = redact(&text, known);
    let whole: Vec<&str> = whole.split('\n').collect();
    if whole.len() == lines.len() {
        return whole.into_iter().map(str::to_owned).collect();
    }
    // Se han juntado líneas: las que no salen igual redactadas de una en una son del secreto.
    let mut out: Vec<String> = lines
        .iter()
        .map(|line| redact(line, known).into_owned())
        .collect();
    let first = out.iter().zip(&whole).take_while(|(a, b)| a == *b).count();
    let last = out
        .iter()
        .rev()
        .zip(whole.iter().rev())
        .take(whole.len().saturating_sub(first))
        .take_while(|(a, b)| a == *b)
        .count();
    let end = out.len().saturating_sub(last);
    for line in out.iter_mut().take(end).skip(first) {
        *line = MARK.to_owned();
    }
    out
}

/// Solo los valores exactos de `known` (de al menos 8 caracteres), sin los patrones: para el
/// texto de los bots en el chat (#340), donde un patrón taparía también lo que la persona
/// quiere ver (un ejemplo de cabecera, un `password=` de documentación).
pub fn redact_known<'a>(text: &'a str, known: &[String]) -> Cow<'a, str> {
    let mut out = Cow::Borrowed(text);
    for value in known.iter().filter(|v| v.len() >= MIN_KNOWN_LEN) {
        if out.contains(value.as_str()) {
            out = Cow::Owned(out.replace(value.as_str(), MARK));
        }
    }
    out
}

/// Filtro de los deltas del motor. No publica un sufijo que aún pueda formar un
/// secreto con el próximo delta. Si el turno se corta, descarta ese sufijo.
#[derive(Default)]
pub(crate) struct KnownStream {
    pending: String,
}

impl KnownStream {
    pub(crate) fn push(
        &mut self,
        delta: &str,
        known: &[String],
        inspect: impl FnOnce(&str),
    ) -> String {
        let mut input = std::mem::take(&mut self.pending);
        input.push_str(delta);
        inspect(&input);
        let mut rest = input.as_str();
        let mut out = String::new();
        let values = || known.iter().filter(|v| v.len() >= MIN_KNOWN_LEN);
        // El límite más temprano de los prefijos incompletos. Comparar bytes
        // evita cortar un carácter: un prefijo de un &str válido solo puede
        // empezar por un byte inicial y el sufijo termina en un límite UTF-8.
        let pending = values()
            .filter_map(|v| {
                let bytes = rest.as_bytes();
                let key = v.as_bytes();
                let from = bytes.len().saturating_sub(key.len() - 1);
                (from..bytes.len()).find(|&at| key.starts_with(&bytes[at..]))
            })
            .min()
            .unwrap_or(rest.len());
        let mut consumed = 0;
        loop {
            let hit = values()
                .filter_map(|v| rest.find(v.as_str()).map(|at| (at, v.len())))
                .min_by_key(|&(at, len)| (at, std::cmp::Reverse(len)));
            let Some((at, len)) = hit.filter(|&(at, _)| consumed + at < pending) else {
                let safe = pending.saturating_sub(consumed);
                out.push_str(&rest[..safe]);
                self.pending.push_str(&rest[safe..]);
                return out;
            };
            out.push_str(&rest[..at]);
            out.push_str(MARK);
            consumed += at + len;
            rest = &rest[at + len..];
        }
    }
}

/// Coincidencia literal de un secreto conocido según el umbral del filtro del motor.
pub(crate) fn contains_known(text: &str, value: &str) -> bool {
    value.len() >= MIN_KNOWN_LEN && text.contains(value)
}

/// ¿Lleva `bytes` alguno de los valores exactos de `known` (de al menos 8 caracteres)?
pub fn holds_known(bytes: &[u8], known: &[String]) -> bool {
    known
        .iter()
        .filter(|v| v.len() >= MIN_KNOWN_LEN)
        .any(|v| bytes.windows(v.len()).any(|w| w == v.as_bytes()))
}

/// Valores exactos incluso en binarios, y patrones sobre el texto legible.
pub fn holds_secret(bytes: &[u8], known: &[String]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let exact = match &text {
        Cow::Borrowed(s) => known
            .iter()
            .filter(|v| v.len() >= MIN_KNOWN_LEN)
            .any(|v| s.contains(v.as_str())),
        Cow::Owned(_) => holds_known(bytes, known),
    };
    exact || has_pattern(&text)
}

fn has_pattern(text: &str) -> bool {
    let (set, rules) = &*COMPILED;
    set.matches(text)
        .iter()
        .any(|i| rules[i].captures_iter(text).any(|c| !already_masked(&c)))
}

/// Redacta el contenido estructurado de MCP sin convertir toda la respuesta en texto.
/// Se miran también las claves y las asignaciones repartidas entre una clave y su valor.
pub fn model_json(value: serde_json::Value, known: &[String]) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(redact(&s, known).into_owned()),
        Value::Number(n) if holds_known(n.to_string().as_bytes(), known) => {
            Value::String(MARK.into())
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| model_json(v, known)).collect())
        }
        Value::Object(map) => {
            let mut safe = serde_json::Map::new();
            let mut renamed = Vec::new();
            // Reserva primero todos los nombres inocuos, incluso los que parecen marcas.
            for (key, value) in map {
                let sensitive_name = sensitive_json_name(&key);
                let sensitive_field = sensitive_name
                    || matches!(value, Value::String(_) | Value::Number(_))
                        && sensitive_json_field(&key, &value);
                let value = if sensitive_field {
                    Value::String(MARK.into())
                } else {
                    model_json(value, known)
                };
                let redacted_key = redact(&key, known);
                let redacted_key = if redacted_key == key && sensitive_name {
                    Cow::Owned(MARK.to_owned())
                } else {
                    redacted_key
                };
                match redacted_key {
                    Cow::Borrowed(_) => {
                        safe.insert(key, value);
                    }
                    Cow::Owned(name) => renamed.push((name, value)),
                }
            }
            // Un contador por objeto evita recorrer de nuevo los sufijos ocupados.
            let mut suffix = 2;
            for (name, value) in renamed {
                let mut key = name.clone();
                while safe.contains_key(&key) {
                    key = format!("{name}_{suffix}");
                    suffix += 1;
                }
                safe.insert(key, value);
            }
            Value::Object(safe)
        }
        other => other,
    }
}

/// Si un patrón empieza en la clave y abarca el separador, el valor entero se tapa.
/// Si solo coincide dentro del valor, se conserva su contexto como en cualquier texto.
pub(crate) fn sensitive_json_field(key: &str, value: &serde_json::Value) -> bool {
    use std::fmt::Write as _;
    let mut field = serde_json::Value::String(key.to_owned()).to_string();
    let separator = field.len();
    let _ = write!(field, ":{value}");
    let (set, rules) = &*COMPILED;
    set.matches(&field).iter().any(|i| {
        rules[i].captures_iter(&field).any(|c| {
            !already_masked(&c)
                && c.get(0)
                    .is_some_and(|m| m.start() < separator && m.end() > separator + 1)
        })
    })
}

/// Indica si el nombre de una propiedad es en sí mismo sensible. Los nombres genéricos
/// `password` y `passwd` describen el campo, pero no identifican un secreto concreto.
pub(crate) fn sensitive_json_name(key: &str) -> bool {
    if matches!(key.to_ascii_lowercase().as_str(), "password" | "passwd") {
        return false;
    }
    sensitive_json_field(key, &serde_json::Value::String("FICTICIO".to_owned()))
}

/// Algo que conoce secretos vivos (el `Hub`: secretos leídos del llavero y tokens de
/// herramientas). El log del daemon los redacta tal cual.
///
/// `known_secrets` se llama desde el writer del log: no debe emitir eventos de `tracing`
/// ni hacerlo nadie mientras tenga tomados los cerrojos que usa (se bloquearía el hilo).
pub trait KnownSecrets: Send + Sync {
    fn known_secrets(&self) -> Vec<String>;
}

/// Fuentes de secretos vivos del proceso. Débiles: un hub que se suelta deja de contar.
static SOURCES: Mutex<Vec<Weak<dyn KnownSecrets>>> = Mutex::new(Vec::new());

/// Secretos del proceso que no viven en ningún hub (el token de `omabotd mcp`).
static PROCESS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Registra una fuente de secretos vivos para la redacción del log.
pub fn register_source(source: Weak<dyn KnownSecrets>) {
    let mut sources = lock(&SOURCES);
    sources.retain(|s| s.strong_count() > 0);
    sources.push(source);
}

/// Recuerda un secreto del proceso para redactarlo en el log.
pub fn remember_process_secret(value: &str) {
    let mut known = lock(&PROCESS);
    if value.len() >= MIN_KNOWN_LEN && !known.iter().any(|k| k == value) {
        known.push(value.to_owned());
    }
}

/// Todos los secretos vivos del proceso: los de [`remember_process_secret`] y los de cada
/// fuente registrada que siga viva.
pub fn process_known() -> Vec<String> {
    let mut known = lock(&PROCESS).clone();
    // Se sueltan los cerrojos antes de preguntar a las fuentes.
    let alive: Vec<_> = lock(&SOURCES).iter().filter_map(Weak::upgrade).collect();
    for source in alive {
        known.extend(source.known_secrets());
    }
    known
}

/// Redacta con los patrones y con todos los secretos vivos del proceso (para el log).
pub fn redact_process(text: &str) -> Cow<'_, str> {
    redact(text, &process_known())
}

/// Recorta `text` a `max` caracteres (en un límite de carácter) y dice si lo ha recortado.
pub fn clip(text: &str, max: usize) -> (String, bool) {
    match text.char_indices().nth(max) {
        None => (text.to_owned(), false),
        Some((cut, _)) => (format!("{}…", &text[..cut]), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{prelude::*, test_runner::RngSeed};

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            rng_seed: RngSeed::Fixed(446),
            ..ProptestConfig::default()
        })]

        // #344 / #421 (b6098aa): los secretos no cruzan el límite del modelo,
        // aunque sean binarios o lleguen como cadenas JSON con escapes Unicode.
        #[test]
        fn model_redacts_known_values_across_supported_representations(
            value in "[a-z0-9]{8,48}",
            copies in 1..12usize,
            depth in 0..5usize,
            padding in 0..128usize,
        ) {
            use std::fmt::Write as _;
            use serde_json::json;

            let secret = format!("é{value}ñ");
            let known = [secret.clone()];
            let prefix = "·".repeat(padding);
            let text = format!("{prefix}«{secret}»").repeat(copies);
            let safe = format!("{prefix}«{MARK}»").repeat(copies);
            prop_assert_eq!(redact(&text, &known), safe);

            let mut wire = String::new();
            for unit in secret.encode_utf16() {
                write!(wire, r"\u{unit:04x}").unwrap();
            }
            let mut input = serde_json::from_str(&format!(r#"{{"{wire}":"{wire}"}}"#)).unwrap();
            let mut expected = json!({ MARK: MARK });
            for _ in 0..depth {
                input = json!([input, {"visible": true}]);
                expected = json!([expected, {"visible": true}]);
            }
            prop_assert_eq!(model_json(input, &known), expected);

            let mut bytes = vec![0xff; padding + 1];
            prop_assert!(!holds_secret(&bytes, &known));
            bytes.extend_from_slice(secret.as_bytes());
            prop_assert!(holds_secret(&bytes, &known));
        }
    }

    fn r(s: &str) -> String {
        redact(s, &[]).into_owned()
    }

    #[test]
    fn redacted_lines_keep_their_number_and_what_surrounds_the_secret() {
        let begin = concat!("-----BEGIN PRIV", "ATE KEY-----");
        let end = concat!("-----END PRIV", "ATE KEY-----");
        let key = r(begin);
        let lines = |l: &[&str]| redact_lines(l, &[]);
        assert_eq!(lines(&["uno", "", "dos"]), ["uno", "", "dos"]);
        assert_eq!(
            lines(&["antes", begin, "AAAA", "BBBB", end, "después", "fin"]),
            ["antes", key.as_str(), MARK, MARK, MARK, "después", "fin"]
        );
        // Sin cerrar, tapa hasta el final del trozo, pero no se come ninguna línea.
        assert_eq!(
            lines(&["antes", begin, "codigo();", "fin"]),
            ["antes", key.as_str(), MARK, MARK]
        );
        // Sin su principio, tapa desde el comienzo del trozo hasta el cierre.
        assert_eq!(
            lines(&["AAAA", "BBBB", end, "después"]),
            [MARK, MARK, MARK, "después"]
        );
        assert_eq!(
            lines(&["AAAA", end, "medio", begin, "CCCC", end, "fin"]),
            [MARK, MARK, "medio", key.as_str(), MARK, MARK, "fin"]
        );
        // Un secreto conocido de varias líneas también se tapa entero.
        let known = ["secreto-uno\nsecreto-dos".to_owned()];
        assert_eq!(
            redact_lines(&["a", "secreto-uno", "secreto-dos", "b"], &known),
            ["a", MARK, MARK, "b"]
        );
    }

    /// Un ejemplo (falso) por patrón: el secreto desaparece y el contexto se conserva.
    #[test]
    fn one_fake_example_per_pattern() {
        let cases = [
            // Telegram, suelto y dentro de la URL de la Bot API
            (
                concat!("TG=12345", "6789:AAHfakeFAKEfake_fakeFAKEfake-fake12"),
                "AAHfake",
            ),
            (
                concat!(
                    "https://api.telegram.org/bot12345",
                    "6789:AAHfakeFAKEfake_fakeFAKEfake-fake12/getMe"
                ),
                "AAHfake",
            ),
            // GitHub
            (
                concat!(
                    "git clone https://gh",
                    "p_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8@github.com/o/r"
                ),
                "ghp_A1b2",
            ),
            (
                concat!("GH=gh", "o_abcdefghijklmnopqrstuvwx123456"),
                "gho_abcd",
            ),
            (
                concat!(
                    "usa github",
                    "_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz"
                ),
                "github_pat_11",
            ),
            // Gitea: 40 hex tras «token»
            (
                concat!(
                    "curl -H 'X: 1' --data tok",
                    "en 0123456789abcdef0123456789abcdef01234567"
                ),
                "0123456789abcdef",
            ),
            (
                concat!(
                    r#"{"tok"#,
                    r#"en":"0123456789abcdef0123456789abcdef01234567"}"#
                ),
                "0123456789abcdef",
            ),
            // OpenAI / Anthropic / OpenRouter / xAI
            (
                concat!("OPENAI=s", "k-proj-AbCdEfGhIjKlMnOpQrStUv"),
                "sk-proj-AbCd",
            ),
            (
                concat!("clave s", "k-ant-api03-AbCdEfGhIjKlMnOpQrSt"),
                "sk-ant-api03",
            ),
            (
                concat!("clave s", "k-or-v1-0123456789abcdef0123"),
                "sk-or-v1-0123",
            ),
            (
                concat!("--api-key xa", "i-AbCdEfGhIjKlMnOpQrStUvWx"),
                "xai-AbCd",
            ),
            // Bearer y Authorization
            (
                concat!(
                    "curl -H 'Authorization: Bea",
                    "rer abc.def-ghi_jkl' https://x"
                ),
                "abc.def-ghi_jkl",
            ),
            ("Authorization: token deadbeefcafe", "deadbeefcafe"),
            ("authorization=Basic dXNlcjpwYXNz", "dXNlcjpwYXNz"),
            ("Bearer ZXlKaGJHY2lPaUpJVXpJMU5pSjk", "ZXlKaGJH"),
            // password= y asignaciones
            ("mysql -u root password=hunter2hunter2", "hunter2hunter2"),
            (r#"{"password": "correcto caballo"}"#, "caballo"),
            (
                concat!("export GITHUB_TOK", "EN=abc123def456ghi"),
                "abc123def456ghi",
            ),
            (
                concat!(
                    "OMABOT_TOOL_TOK",
                    "EN=00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff"
                ),
                "00ff00ff",
            ),
            (
                concat!("client_sec", "ret: \"s3cr3t-value\""),
                "s3cr3t-value",
            ),
            // JWT
            (
                concat!(
                    "jwt eyJhbGciOiJIUzI1NiJ9",
                    ".eyJzdWIiOiIxMjM0NTY3ODkwIn0",
                    ".dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"
                ),
                "dozjgNryP4J3",
            ),
            // PEM
            (
                concat!(
                    "-----BEGIN OPENSSH PRIV",
                    "ATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nAAAA\n-----END OPENSSH PRIV",
                    "ATE KEY-----\nfin"
                ),
                "b3BlbnNzaC1rZXkt",
            ),
            (
                concat!(
                    "-----BEGIN RSA PRIV",
                    "ATE KEY-----\nMIIEowIBAAKCAQEA (cortada"
                ),
                "MIIEowIBAAKCAQEA",
            ),
        ];
        for (input, secret) in cases {
            let out = r(input);
            assert!(!out.contains(secret), "«{input}» → «{out}»");
            assert!(out.contains("[redactado"), "«{input}» → «{out}»");
        }
        // El contexto se conserva.
        for header in [
            "Authorization: token [redactado]",
            "Authorization: Bearer [redactado]",
        ] {
            assert_eq!(r(header), header);
            assert!(!holds_secret(header.as_bytes(), &[]));
        }
        assert_eq!(
            r("Authorization: token deadbeefcafe y sigue"),
            "Authorization: token [redactado] y sigue"
        );
        assert_eq!(r("password=hunter2hunter2 &x"), "password=[redactado] &x");
        assert_eq!(
            r(r#"{"password": "correcto caballo", "user": "ana"}"#),
            r#"{"password": "[redactado]", "user": "ana"}"#
        );
        assert_eq!(
            r(concat!(
                r#"{"tok"#,
                r#"en":"0123456789abcdef0123456789abcdef01234567"}"#
            )),
            r#"{"token":"[redactado]"}"#
        );
        assert!(
            r(concat!(
                "-----BEGIN EC PRIV",
                "ATE KEY-----\nAAA\n-----END EC PRIV",
                "ATE KEY-----\nfin"
            ))
            .ends_with("]\nfin")
        );
    }

    /// Cada entrada (ficticia, partida con `concat!`) da exactamente la salida esperada, y
    /// redactar otra vez la salida la deja igual.
    fn expect_exact(cases: &[(&str, &str)]) {
        for &(input, expected) in cases {
            let once = r(input);
            assert_eq!(once, expected, "«{input}»");
            assert_eq!(r(&once), once, "idempotencia de «{input}»");
        }
    }

    #[test]
    fn url_userinfo_credentials() {
        expect_exact(&[
            (
                concat!(
                    "git clone https://ana:clave-fict",
                    "icia-01@forja.test/org/repo.git"
                ),
                "git clone https://ana:[redactado]@forja.test/org/repo.git",
            ),
            (
                concat!("ALL_PROXY=socks5://usuario:falsa", "-123@proxy.test:1080"),
                "ALL_PROXY=socks5://usuario:[redactado]@proxy.test:1080",
            ),
            (
                concat!("redis://:clave", "-falsa@cache.test:6379/0"),
                "redis://:[redactado]@cache.test:6379/0",
            ),
            (
                concat!("SSH://git:fal", "sa@forja.test:2222/org/repo"),
                "SSH://git:[redactado]@forja.test:2222/org/repo",
            ),
            // Una `@` dentro de la clave no deja ver el resto.
            (
                concat!("HTTPS_PROXY=http://u:p", "@ss-falsa@proxy.test:3128 y más"),
                "HTTPS_PROXY=http://u:[redactado]@proxy.test:3128 y más",
            ),
            // Con un token de GitHub como clave, el host sigue visible.
            (
                concat!(
                    "https://x-access-token:gh",
                    "s_A1b2C3d4E5f6G7h8I9j0K1l2M3n4@github.com/o/r"
                ),
                "https://x-access-token:[redactado]@github.com/o/r",
            ),
        ]);
    }

    #[test]
    fn hyphenated_headers_and_keys() {
        expect_exact(&[
            (
                concat!(
                    "curl -H 'x-api-k",
                    "ey: valor-ficticio-123' https://api.test"
                ),
                "curl -H 'x-api-key: [redactado]' https://api.test",
            ),
            (
                concat!("api-k", "ey: valor-ficticio-123"),
                "api-key: [redactado]",
            ),
            (
                concat!("X-Auth-Tok", "en: valor-ficticio-123"),
                "X-Auth-Token: [redactado]",
            ),
            (
                concat!(r#"{"x-api-k"#, r#"ey": "valor ficticio 123"}"#),
                r#"{"x-api-key": "[redactado]"}"#,
            ),
            (
                concat!("https://api.test/v1?api-k", "ey=valor123456&x=1"),
                "https://api.test/v1?api-key=[redactado]&x=1",
            ),
            (
                concat!("--acce", "ss-k", "ey=valor-ficticio-123"),
                "--access-key=[redactado]",
            ),
            (
                concat!("Proxy-Authoriz", "ation: Basic dXN1YXJpbzpmYWxzbw=="),
                "Proxy-Authorization: Basic [redactado]",
            ),
            (
                concat!("proxy-authoriz", "ation: Bea", "rer valor.ficticio-123"),
                "proxy-authorization: Bearer [redactado]",
            ),
        ]);
    }

    #[test]
    fn google_keys() {
        expect_exact(&[
            (
                concat!(
                    "https://generativelanguage.test/v1/models?key=AI",
                    "zaSyFAKEfake0123456789_FAKEfake-01234&alt=sse"
                ),
                "https://generativelanguage.test/v1/models?key=[redactado]&alt=sse",
            ),
            (
                concat!(
                    "x-goog-api-k",
                    "ey: AI",
                    "zaSyFAKEfake0123456789_FAKEfake-01234"
                ),
                "x-goog-api-key: [redactado]",
            ),
            (
                concat!("acceso: ya", "29.a0FAKEfakeFAKEfake0123456789"),
                "acceso: [redactado]",
            ),
            (
                concat!("cliente GOC", "SPX-FAKEfakeFAKEfake01234567"),
                "cliente [redactado]",
            ),
        ]);
    }

    /// Lo ya redactado no cambia ni cuenta como secreto.
    #[test]
    fn already_redacted_text_is_stable() {
        for s in [
            "[redactado]",
            "password=[redactado]",
            "x-api-key: [redactado]",
            r#"{"x-api-key": "[redactado]"}"#,
            "https://ana:[redactado]@forja.test/org/repo",
            "redis://:[redactado]@cache.test:6379/0",
            "Proxy-Authorization: Basic [redactado]",
            "[redactado: clave privada]",
        ] {
            assert_eq!(r(s), s);
            assert!(!holds_secret(s.as_bytes(), &[]), "«{s}»");
        }
    }

    /// URL normales, correos, direcciones git, hashes y código no se tocan.
    #[test]
    fn urls_mail_and_code_are_untouched() {
        for s in [
            "https://ejemplo.test/ruta?x=1&y=2",
            "https://ejemplo.test:8443/ruta#ancla",
            "http://localhost:3000/api/v1",
            "https://[::1]:8080/ruta",
            "https://ejemplo.test/perfil/@ana",
            "https://ejemplo.test/buscar?q=a:b@c",
            "https://ana@forja.test/org/repo.git",
            "git@forja.test:org/repo.git",
            "ssh://git@forja.test:2222/org/repo.git",
            "escribe a ana@ejemplo.test o a mailto:ana@ejemplo.test",
            "registro.test/img:1.0@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "std::fmt::Write y a::b@c",
            "--api-key-file ruta/clave.txt",
            "x-api-key: <tu clave>",
            "max-tokens: 1000",
            "AIzado no es ninguna clave",
            "ya29 o ya29.5 grados",
            "GOCSPX-corto",
            "la clave caducó: pídela de nuevo",
        ] {
            assert!(
                matches!(redact(s, &[]), Cow::Borrowed(_)),
                "«{s}» → «{}»",
                redact(s, &[])
            );
        }
    }

    #[test]
    fn harmless_text_is_untouched_and_borrowed() {
        for s in [
            "cargo test --workspace",
            "max_tokens: 1000",
            "Leer README.md",
            "el token caducó",
            "sk-corto",
            "git log --oneline 0123456789abcdef0123456789abcdef01234567",
            "skeleton-key-loader",
        ] {
            assert!(
                matches!(redact(s, &[]), Cow::Borrowed(_)),
                "«{s}» → «{}»",
                redact(s, &[])
            );
        }
    }

    #[test]
    fn known_values_are_redacted_exactly() {
        let known = vec!["mi-clave-del-llavero".to_owned(), "corto".to_owned()];
        assert_eq!(
            redact("usa mi-clave-del-llavero y corto", &known),
            "usa [redactado] y corto"
        );
    }

    #[test]
    fn known_stream_redacts_at_every_pair_of_utf8_boundaries() {
        let value = concat!("clave ficticia", " 🧪 ámbar");
        let known = [value.to_owned()];
        let input = format!("antes {value}, {value} después");
        let expected = format!("antes {MARK}, {MARK} después");
        let positions: Vec<_> = input.char_indices().map(|(i, _)| i).collect();
        for &a in &positions {
            for &b in positions.iter().filter(|&&b| b >= a) {
                let mut stream = KnownStream::default();
                let out: String = [&input[..a], &input[a..b], &input[b..]]
                    .into_iter()
                    .map(|part| stream.push(part, &known, |_| {}))
                    .collect();
                assert_eq!(out, expected, "cortes {a}, {b}");
            }
        }
        let mut interrupted = KnownStream::default();
        assert_eq!(
            interrupted.push("texto clave ficticia", &known, |_| {}),
            "texto "
        );
        drop(interrupted); // No se publica el prefijo si se cancela el turno.
    }

    #[test]
    fn exact_values_only_for_chat_text() {
        let known = vec!["valor-del-llavero-1".to_owned(), "corto".to_owned()];
        assert_eq!(
            redact_known(
                "el token es valor-del-llavero-1 y password=hunter2hunter2",
                &known
            ),
            "el token es [redactado] y password=hunter2hunter2"
        );
        assert!(matches!(redact_known("nada", &known), Cow::Borrowed(_)));
        assert!(holds_known(b"x\x00valor-del-llavero-1\xff", &known));
        assert!(!holds_known(b"corto y valor-del-llavero", &known));
    }

    #[test]
    fn model_json_masks_nested_content_and_keeps_safe_fields() {
        use serde_json::json;
        let known = vec!["valor-de-prueba-en-json".to_owned()];
        let pattern = concat!("s", "k-prueba-FICTICIA0123456789");
        let value = json!({
            "items": [
                {"text": format!("antes {pattern} y {}", known[0])},
                {"password": format!("frase con comillas \" y {pattern}")},
                {&known[0]: "sin cambios"},
                {"count": 10, "ok": true}
            ]
        });
        assert_eq!(
            model_json(value, &known),
            json!({"items": [
                {"text": "antes [redactado] y [redactado]"},
                {"password": "[redactado]"},
                {"[redactado]": "sin cambios"},
                {"count": 10, "ok": true}
            ]})
        );
        assert!(holds_secret(format!("\0{pattern}").as_bytes(), &[]));
        assert!(holds_secret(b"\xffvalor-de-prueba-en-json\0", &known));
        assert!(!holds_secret(b"notas normales\x00", &known));
    }

    #[test]
    fn clip_on_char_boundaries() {
        assert_eq!(clip("hola", 10), ("hola".to_owned(), false));
        assert_eq!(clip("ñandú", 3), ("ñan…".to_owned(), true));
    }

    /// #73 pide menos de 50 µs por KB. Medido (2026-12, 64 KiB con un secreto y texto no
    /// ASCII): unos 3 µs/KB, también en los tests (las dependencias van optimizadas en dev).
    #[test]
    fn fast_enough() {
        let chunk = "línea normal de salida de cargo build: Compiling omabot v0.0.1 (ruta)\n";
        let mut text = String::new();
        while text.len() < 64 * 1024 {
            text.push_str(chunk);
        }
        text.push_str("Authorization: Bearer abcdefghijklmnop\n");
        let _ = redact("calentar", &[]);
        // Mejor de varias rondas: en un runner compartido una sola medida puede caer en
        // una expropiación del planificador y multiplicar el tiempo sin que el código cambie.
        let per_kb = (0..20)
            .map(|_| {
                let start = std::time::Instant::now();
                let out = redact(&text, &[]);
                assert!(out.contains(MARK));
                start.elapsed().as_secs_f64() * 1e6 / 64.0
            })
            .fold(f64::INFINITY, f64::min);
        eprintln!("redacción: {per_kb:.1} µs/KB");
        assert!(per_kb < 50.0, "{per_kb:.1} µs/KB");
    }
}
