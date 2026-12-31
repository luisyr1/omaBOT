//! Motor de permisos por bot (#69): reglas ordenadas `allow` / `ask` / `deny` sobre una
//! herramienta y un alcance.
//!
//! Una regla se escribe como en Claude Code: `Herramienta` o `Herramienta(alcance)`.
//!
//! | Regla | Qué cubre |
//! | --- | --- |
//! | `Bash(git status*)` | órdenes que empiezan por `git status` (y no son compuestas, si es `allow`) |
//! | `Bash(git log:*)` | `git log` y `git log …` (la forma de Claude Code) |
//! | `Bash(cargo test)` | exactamente esa orden |
//! | `Edit(src/**)` | editar o escribir cualquier fichero bajo `src/` del directorio de trabajo |
//! | `Read(/etc/hosts)` | leer ese fichero (rutas absolutas empiezan por `/`) |
//! | `WebFetch(domain:docs.rs)` | descargar de `docs.rs` (`domain:*.docs.rs` para subdominios) |
//! | `WebFetch(https://docs.rs/serde*)` | URLs que empiezan así |
//! | `task_commit_push`, `pr_create(*)` | herramientas de omaBOT (alcance: su argumento principal) |
//! | `mcp__*` | cualquier herramienta MCP |
//!
//! Comodines: `*` es cualquier cosa (en rutas, sin cruzar `/`), `**` cruza directorios,
//! `**/` es «cero o más directorios» y `?` (solo en rutas) es un carácter. `\` escapa el
//! siguiente carácter. Un alcance vacío o `*` cubre cualquier petición de esa herramienta. La
//! herramienta se compara sin distinguir mayúsculas; `Edit` cubre también `Write`,
//! `MultiEdit` y `NotebookEdit`, y `Read`, también `Grep`, `Glob` y `LS`, como en Claude Code.
//!
//! **Evaluación** ([`evaluate`]): de las reglas que casan, gana `deny` sobre `ask` y `ask`
//! sobre `allow`; entre las del mismo efecto, la primera de la lista. Sin ninguna, `ask`. Lo
//! que el daemon nunca concede (fusionar, forzar un push, secretos…) se comprueba antes y
//! fuera de este crate: ninguna regla lo puede permitir.
//!
//! **Órdenes compuestas.** Una regla `allow` con comodines (o sin alcance) no casa con una orden con
//! operadores de shell (`;`, `&&`, `|`, redirecciones, `$(…)`…): `Bash(git status*)` no
//! permite `git status && rm -rf x`. Las reglas `deny` y `ask` casan con la orden entera o
//! con cualquiera de sus trozos, sin las asignaciones de variables del principio.
//!
//! **Origen del turno (#342).** Una regla puede valer solo para los turnos de ciertos
//! orígenes ([`TurnOrigin`]): `Bash(git push:*) @persona` permite empujar cuando lo pide la
//! persona en el chat, no cuando corre una rutina. Una regla sin `@…` vale para todos. Si no
//! se sabe el origen, las `allow` con origen no casan y las `deny`/`ask` con origen sí (lo
//! prudente).
//!
//! **Rutas.** Se normalizan (`.` y `..`) antes de comparar; una ruta relativa que sube por
//! encima de su base nunca casa con un `allow`. Las relativas son respecto al directorio de
//! trabajo del turno (el daemon las convierte); las que caen fuera van absolutas.

use std::fmt;

use serde::{Deserialize, Serialize};

mod origin;
pub use origin::TurnOrigin;

/// Caracteres máximos del patrón de herramienta y del alcance de una regla.
pub const MAX_TOOL_PATTERN: usize = 80;
pub const MAX_SCOPE_PATTERN: usize = 300;
/// Reglas máximas por bot.
pub const MAX_RULES: usize = 200;
/// Caracteres máximos de la nota de una regla.
pub const MAX_NOTE: usize = 200;

/// Qué hace una regla.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Se permite sin preguntar.
    Allow,
    /// El juez puede aprobar una petición apta del motor, si se ha activado para el bot.
    Review,
    /// Se pregunta siempre (ni las concesiones de sesión lo evitan).
    Ask,
    /// Se deniega sin preguntar.
    Deny,
}

impl Effect {
    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Allow => "allow",
            Effect::Ask => "ask",
            Effect::Review => "review",
            Effect::Deny => "deny",
        }
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            Effect::Allow => "Permitir",
            Effect::Ask => "Preguntar",
            Effect::Review => "Auto-revisar",
            Effect::Deny => "Denegar",
        }
    }

    /// Acepta el nombre del cable y el español (`permitir`, `preguntar`, `denegar`).
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "allow" | "permitir" | "permite" => Effect::Allow,
            "ask" | "preguntar" | "pregunta" => Effect::Ask,
            "review" | "revisar" => Effect::Review,
            "deny" | "denegar" | "deniega" => Effect::Deny,
            _ => return None,
        })
    }

    /// Precedencia: `deny` > `ask` > `review` > `allow`.
    fn rank(self) -> u8 {
        match self {
            Effect::Allow => 0,
            Effect::Review => 1,
            Effect::Ask => 2,
            Effect::Deny => 3,
        }
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error de una regla mal formada (mensaje en español).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError(pub String);

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RuleError {}

fn err<T>(msg: impl Into<String>) -> Result<T, RuleError> {
    Err(RuleError(msg.into()))
}

/// Una regla de permisos de un bot.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PermissionRule {
    /// Patrón de herramienta (`Bash`, `Edit`, `mcp__*`, `task_commit_push`…).
    pub tool: String,
    /// Patrón de alcance (orden, ruta, `domain:…`, URL o texto). Vacío: cualquiera.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    pub effect: Effect,
    /// De dónde sale (p. ej. «siempre» en una pregunta), para la persona.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Orígenes de turno en los que vale (#342). Vacío: en todos.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<TurnOrigin>,
}

impl PermissionRule {
    pub fn new(effect: Effect, tool: impl Into<String>, scope: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            scope: scope.into(),
            effect,
            note: None,
            origins: Vec::new(),
        }
    }

    /// Lee `Herramienta`, `Herramienta(alcance)` y, detrás, opcionalmente, los orígenes en
    /// los que vale (`@persona`, `@persona,bot`), y la valida.
    pub fn parse(effect: Effect, text: &str) -> Result<Self, RuleError> {
        check_single_rule(text)?;
        let (text, origins) = split_origins(text.trim())?;
        let (tool, scope) = match text.find('(') {
            None => (text, ""),
            Some(i) => {
                let Some(inner) = text[i + 1..].strip_suffix(')') else {
                    return err(format!("falta el «)» final en «{text}»"));
                };
                (&text[..i], inner)
            }
        };
        let mut rule = Self::new(effect, tool.trim(), scope.trim());
        rule.origins = origins;
        rule.validate()?;
        Ok(rule)
    }

    /// ¿Vale en un turno de `origin` (#342)? Sin orígenes, en todos. Con origen desconocido,
    /// solo las `deny` y `ask` (lo prudente).
    pub fn applies_to(&self, origin: Option<TurnOrigin>) -> bool {
        if self.origins.is_empty() {
            return true;
        }
        match origin {
            Some(o) => self.origins.contains(&o),
            None => self.effect != Effect::Allow,
        }
    }

    /// ` @persona,bot` si la regla tiene orígenes; vacío si no.
    pub fn origins_suffix(&self) -> String {
        if self.origins.is_empty() {
            return String::new();
        }
        let names: Vec<&str> = self.origins.iter().map(|o| o.as_str()).collect();
        format!(" @{}", names.join(","))
    }

    /// La regla escrita: `Herramienta` o `Herramienta(alcance)`.
    pub fn pattern(&self) -> String {
        if self.scope.is_empty() {
            self.tool.clone()
        } else {
            format!("{}({})", self.tool, self.scope)
        }
    }

    /// `allow Bash(git status*)` (con ` @persona` si solo vale para ciertos orígenes y, detrás,
    /// si la persona aceptó que pueda cambiar datos).
    pub fn describe(&self) -> String {
        let undeclared = if self.accepts_undeclared() {
            " (podría cambiar datos)"
        } else {
            ""
        };
        format!(
            "{} {}{}{undeclared}",
            self.effect,
            self.pattern(),
            self.origins_suffix()
        )
    }

    /// Nota de una regla que la persona aceptó tras leer que el servidor MCP no aclara si la
    /// herramienta solo consulta (#1768). Lleva el nombre: no vale para otra herramienta.
    pub fn undeclared_note(tool: &str) -> String {
        format!("Aceptada con aviso: {tool} no aclara si solo consulta y podría cambiar datos.")
    }

    /// ¿Aceptó la persona esta regla después de ese aviso? Las anteriores no llevan la nota, así
    /// que no.
    pub fn accepts_undeclared(&self) -> bool {
        self.effect == Effect::Allow
            && self.scope.is_empty()
            && self.tool.starts_with("mcp__")
            && !has_wildcards(&self.tool, false)
            && self.note.as_deref() == Some(Self::undeclared_note(&self.tool).as_str())
    }

    /// Solo vale tras verificar el worktree de la tarea en el puente de permisos.
    pub fn worktree_only(&self) -> bool {
        self.scope.starts_with("worktree:")
    }

    /// Patrón sin el calificador de worktree, para el puente una vez acotada la petición.
    pub fn matching_scope(&self) -> &str {
        self.scope.strip_prefix("worktree:").unwrap_or(&self.scope)
    }

    /// Comprueba la forma de la regla (no si tiene sentido).
    pub fn validate(&self) -> Result<(), RuleError> {
        check_single_rule(&self.pattern())?;
        if self.worktree_only()
            && (self.effect != Effect::Allow
                || !matches!(self.tool.as_str(), "Edit" | "Bash")
                || self.matching_scope().trim().is_empty())
        {
            return err("el límite al worktree solo se puede usar al permitir Bash o Edit");
        }
        let tool = &self.tool;
        if tool.is_empty() {
            return err("falta la herramienta (p. ej. Bash, Edit, WebFetch, task_commit_push)");
        }
        if tool.chars().count() > MAX_TOOL_PATTERN {
            return err(format!(
                "la herramienta no puede pasar de {MAX_TOOL_PATTERN} caracteres"
            ));
        }
        if let Some(c) = tool
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '*' | '.' | ':' | '-')))
        {
            return err(format!(
                "carácter «{c}» no válido en la herramienta «{tool}»"
            ));
        }
        if self.scope.chars().count() > MAX_SCOPE_PATTERN {
            return err(format!(
                "el alcance no puede pasar de {MAX_SCOPE_PATTERN} caracteres"
            ));
        }
        if self.scope.chars().any(char::is_control) {
            return err("el alcance tiene que ser una sola línea");
        }
        if self.scope != self.scope.trim() {
            return err("el alcance no puede empezar ni acabar con espacios");
        }
        if tokenize(&self.scope, true).is_none() {
            return err("el alcance acaba en «\\» sin nada que escapar");
        }
        if let Some(d) = self.scope.strip_prefix("domain:")
            && (d.is_empty() || d.contains(['/', ' ']))
        {
            return err("domain: lleva un dominio sin ruta (p. ej. domain:docs.rs)");
        }
        if let Some(note) = &self.note
            && note.chars().count() > MAX_NOTE
        {
            return err(format!("la nota no puede pasar de {MAX_NOTE} caracteres"));
        }
        for (i, o) in self.origins.iter().enumerate() {
            if self.origins[..i].contains(o) {
                return err(format!("el origen «{}» está repetido", o.as_str()));
            }
        }
        Ok(())
    }

    /// ¿Casa con la petición de `tool` sobre `target`?
    pub fn matches(&self, tool: &str, target: &Target) -> bool {
        self.matches_scoped(tool, target, false)
    }

    fn matches_scoped(&self, tool: &str, target: &Target, verified_worktree: bool) -> bool {
        (!self.worktree_only() || verified_worktree)
            && tool_matches(&self.tool, tool)
            && scope_matches(self.matching_scope(), self.effect, target)
    }

    /// ¿Cubre un único alcance, escrito entero (sin comodines ni `:*`)? Es lo que crea
    /// «siempre»: la persona aprobó ese texto tal cual (#341).
    pub fn is_exact(&self) -> bool {
        let scope = self.matching_scope().trim();
        !scope.is_empty() && !has_wildcards(scope, tool_kind(&self.tool) == ToolKind::Path)
    }
}

impl fmt::Display for PermissionRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.pattern())
    }
}

/// El editor acepta una sola regla. Las comas del alcance y de @origen,origen no separan reglas.
fn check_single_rule(text: &str) -> Result<(), RuleError> {
    let (mut depth, mut quote, mut escaped, mut origins) = (0usize, None, false, false);
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '\'' | '"' if depth > 0 => quote = Some(c),
            '@' if depth == 0 => origins = true,
            ',' if depth == 0 => {
                let next = text[i + 1..].split(',').next().unwrap_or_default().trim();
                if !origins || TurnOrigin::parse(next).is_none() {
                    return err("contiene varias reglas: añade cada regla por separado");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Separa los orígenes del final (` @persona,rutina`) del resto de la regla. Solo cuenta un
/// `@` que va detrás del `)` final o, sin alcance, detrás del nombre de la herramienta.
fn split_origins(text: &str) -> Result<(&str, Vec<TurnOrigin>), RuleError> {
    let Some(at) = text.rfind('@') else {
        return Ok((text, Vec::new()));
    };
    let (head, tail) = (text[..at].trim_end(), &text[at + 1..]);
    let after_scope = head.ends_with(')');
    let bare_tool = !head.contains('(') && !head.is_empty();
    if tail.contains(')') || !(after_scope || bare_tool) {
        return Ok((text, Vec::new()));
    }
    let mut origins = Vec::new();
    for name in tail.split(',').map(str::trim) {
        let Some(o) = TurnOrigin::parse(name) else {
            return err(format!(
                "origen «{name}» desconocido (valen: {})",
                TurnOrigin::ALL
                    .iter()
                    .map(|o| o.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        if !origins.contains(&o) {
            origins.push(o);
        }
    }
    Ok((head, origins))
}

/// Comprueba una lista de reglas: cada una y el tope [`MAX_RULES`].
pub fn validate_rules(rules: &[PermissionRule]) -> Result<(), RuleError> {
    if rules.len() > MAX_RULES {
        return err(format!("como mucho {MAX_RULES} reglas por bot"));
    }
    for (i, r) in rules.iter().enumerate() {
        r.validate()
            .map_err(|e| RuleError(format!("regla {}: {e}", i + 1)))?;
    }
    Ok(())
}

// ───────────────────────────── Peticiones ─────────────────────────────

/// Cómo se interpreta el alcance de una herramienta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// Orden de shell (`Bash`).
    Command,
    /// Ruta de fichero (`Edit`, `Write`, `Read`…).
    Path,
    /// URL (`WebFetch`).
    Url,
    /// Texto (el resto: herramientas de omaBOT, MCP, `WebSearch`…).
    Text,
}

/// Herramientas de Claude Code que editan ficheros (las cubre una regla `Edit`).
pub const EDIT_TOOLS: &[&str] = &["Edit", "MultiEdit", "Write", "NotebookEdit"];
/// Herramientas que leen ficheros (las cubre una regla `Read`).
pub const READ_TOOLS: &[&str] = &["Read", "Grep", "Glob", "LS", "NotebookRead"];

/// Otras herramientas de Claude Code con nombre conocido (para escribirlas como él).
const OTHER_TOOLS: &[&str] = &["Bash", "WebFetch", "WebSearch", "Task", "TodoWrite"];

/// El nombre de una herramienta de Claude Code como lo escribe él (`bash` → `Bash`); las
/// demás, tal cual.
pub fn canonical_tool(tool: &str) -> String {
    EDIT_TOOLS
        .iter()
        .chain(READ_TOOLS)
        .chain(OTHER_TOOLS)
        .chain(OTHER_PATH_TOOLS)
        .find(|t| t.eq_ignore_ascii_case(tool))
        .map_or_else(|| tool.to_owned(), |t| (*t).to_owned())
}

/// Herramientas de los agentes ACP (#330) que actúan sobre una ruta sin ser de Claude Code.
pub const OTHER_PATH_TOOLS: &[&str] = &["Delete", "Move"];

/// Tipo de alcance de una herramienta (sin distinguir mayúsculas).
pub fn tool_kind(tool: &str) -> ToolKind {
    let tool = canonical_tool(tool);
    let tool = tool.as_str();
    if tool == "Bash" {
        ToolKind::Command
    } else if tool == "WebFetch" {
        ToolKind::Url
    } else if EDIT_TOOLS.contains(&tool)
        || READ_TOOLS.contains(&tool)
        || OTHER_PATH_TOOLS.contains(&tool)
    {
        ToolKind::Path
    } else {
        ToolKind::Text
    }
}

/// Sobre qué se pide algo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Sin alcance: solo casan las reglas sin alcance (o con `*`).
    None,
    Command(String),
    Path(String),
    Url(String),
    Text(String),
}

impl Target {
    /// El alcance de `tool` según su tipo ([`tool_kind`]). Vacío: [`Target::None`].
    pub fn for_tool(tool: &str, value: &str) -> Self {
        let value = value.trim();
        if value.is_empty() {
            return Target::None;
        }
        let v = value.to_owned();
        match tool_kind(tool) {
            ToolKind::Command => Target::Command(v),
            ToolKind::Path => Target::Path(v),
            ToolKind::Url => Target::Url(v),
            ToolKind::Text => Target::Text(v),
        }
    }
}

/// Resultado de evaluar: el efecto y la regla que lo decide (índice en la lista). Sin regla,
/// el efecto por defecto (`ask`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision<'a> {
    pub effect: Effect,
    pub rule: Option<(usize, &'a PermissionRule)>,
}

/// Evalúa las reglas: `deny` > `ask` > `review` > `allow`, la primera de cada efecto, y `ask` si ninguna
/// casa. Sin origen de turno: ver [`evaluate_for`].
pub fn evaluate<'a>(rules: &'a [PermissionRule], tool: &str, target: &Target) -> Decision<'a> {
    evaluate_for(rules, tool, target, None)
}

/// Como [`evaluate`], solo con las reglas que valen en un turno de `origin`
/// ([`PermissionRule::applies_to`]). Los índices son los de la lista entera.
pub fn evaluate_for<'a>(
    rules: &'a [PermissionRule],
    tool: &str,
    target: &Target,
    origin: Option<TurnOrigin>,
) -> Decision<'a> {
    evaluate_scoped(rules, tool, target, origin, false)
}

/// Evalúa también las reglas acotadas, solo si el llamante ha verificado el worktree.
pub fn evaluate_scoped<'a>(
    rules: &'a [PermissionRule],
    tool: &str,
    target: &Target,
    origin: Option<TurnOrigin>,
    verified_worktree: bool,
) -> Decision<'a> {
    let mut best: Option<(usize, &PermissionRule)> = None;
    for (i, r) in rules.iter().enumerate() {
        if !r.applies_to(origin) || !r.matches_scoped(tool, target, verified_worktree) {
            continue;
        }
        if best.is_none_or(|(_, b)| r.effect.rank() > b.effect.rank()) {
            best = Some((i, r));
        }
    }
    Decision {
        effect: best.map_or(Effect::Ask, |(_, r)| r.effect),
        rule: best,
    }
}

// ───────────────────────────── Herramientas ─────────────────────────────

fn tool_matches(pattern: &str, tool: &str) -> bool {
    let (p, t) = (pattern.to_lowercase(), tool.to_lowercase());
    if glob(&p, &t, false) {
        return true;
    }
    // Familias de Claude Code: `Edit` cubre las que editan; `Read`, las que leen.
    let family: &[&str] = match p.as_str() {
        "edit" => EDIT_TOOLS,
        "read" => READ_TOOLS,
        _ => return false,
    };
    family.iter().any(|f| f.eq_ignore_ascii_case(tool))
}

// ───────────────────────────── Alcances ─────────────────────────────

fn scope_matches(pattern: &str, effect: Effect, target: &Target) -> bool {
    let any = pattern.is_empty() || pattern == "*" || pattern == "**";
    if let Target::Command(c) = target {
        // Un `allow` de todo tampoco cubre las órdenes compuestas.
        return command_matches(if any { "*" } else { pattern }, effect, c);
    }
    if any {
        return true;
    }
    match target {
        Target::None => false,
        Target::Text(t) => glob(pattern, t, false),
        Target::Url(url) => match pattern.strip_prefix("domain:") {
            Some(d) => glob(&d.to_lowercase(), &host_of(url), false),
            None => glob(pattern, url.trim(), false),
        },
        Target::Command(cmd) => command_matches(pattern, effect, cmd),
        Target::Path(path) => path_matches(pattern, effect, path),
    }
}

/// Dominio de una URL, sin usuario, puerto ni punto final, en minúsculas. Si no es una URL,
/// el texto tal cual (en minúsculas): `docs.rs`.
pub fn host_of(url: &str) -> String {
    let url = url.trim();
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = if let Some(v6) = host.strip_prefix('[') {
        v6.split(']').next().unwrap_or_default()
    } else {
        host.split(':').next().unwrap_or_default()
    };
    host.trim_end_matches('.').to_lowercase()
}

/// Orden en una línea con los espacios normalizados.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// ¿Lleva operadores de shell (encadenar, tuberías, redirecciones, subórdenes)?
pub fn is_compound(cmd: &str) -> bool {
    cmd.contains([';', '&', '|', '`', '>', '<', '\n', '\r']) || cmd.contains("$(")
}

/// Trozos de una orden compuesta, sin asignaciones `VAR=valor` al principio de cada uno.
fn segments(cmd: &str) -> Vec<String> {
    cmd.split([';', '|', '&', '\n', '\r', '`', '(', ')', '<', '>'])
        .map(|s| strip_env(s.trim().trim_end_matches('$').trim()))
        .filter(|s| !s.is_empty())
        .collect()
}

fn strip_env(segment: &str) -> String {
    let words: Vec<&str> = segment.split_whitespace().collect();
    let skip = words
        .iter()
        .take_while(|w| {
            w.split_once('=').is_some_and(|(k, _)| {
                !k.is_empty()
                    && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !k.starts_with(|c: char| c.is_ascii_digit())
            })
        })
        .count();
    words[skip..].join(" ")
}

fn command_matches(pattern: &str, effect: Effect, cmd: &str) -> bool {
    let compound = is_compound(cmd);
    let cmd = one_line(cmd);
    let prefix = pattern
        .strip_suffix(":*")
        .filter(|b| !b.ends_with('\\') && !b.is_empty());
    let check = |c: &str| match prefix {
        Some(base) => glob(base, c, false) || glob(&format!("{base} *"), c, false),
        None => glob(pattern, c, false),
    };
    if effect == Effect::Allow {
        if compound {
            // Solo la orden exacta: un comodín no puede tapar lo que va detrás del `&&`.
            return prefix.is_none() && !has_wildcards(pattern, false) && check(&cmd);
        }
        return check(&cmd);
    }
    check(&cmd) || segments(&cmd).iter().any(|s| check(s))
}

/// Normaliza `.` y `..`. `None` si una ruta relativa sube por encima de su base.
pub fn normalize_path(path: &str) -> Option<String> {
    let path = path.trim();
    let abs = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() && !abs {
                    return None;
                }
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    Some(if abs { format!("/{joined}") } else { joined })
}

fn path_matches(pattern: &str, effect: Effect, path: &str) -> bool {
    let p = pattern.strip_prefix("./").unwrap_or(pattern);
    let p = if p.ends_with('/') {
        format!("{p}**")
    } else {
        p.to_owned()
    };
    let anywhere = !pattern.starts_with("./") && p.starts_with("**");
    let abs_pattern = p.starts_with('/');
    let check = |t: &str| (anywhere || t.starts_with('/') == abs_pattern) && glob(&p, t, true);
    let raw = path.trim();
    match normalize_path(raw) {
        Some(n) => check(&n) || (effect != Effect::Allow && check(raw)),
        None => effect != Effect::Allow && check(raw),
    }
}

// ───────────────────────────── Globs ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    Lit(char),
    /// `*`: cualquier cosa (en rutas, sin `/`).
    Star,
    /// `?` en rutas: un carácter que no es `/`.
    One,
    /// `**`: cualquier cosa, también `/`.
    Deep,
    /// `**/`: nada o cualquier cosa que acabe en `/`.
    DeepDir,
}

/// Fichas de un patrón. En rutas, `**`, `**/`, `*` y `?`; fuera, `*` lo es todo y `?` es
/// literal. `None` si acaba en un `\` suelto.
fn tokenize(pattern: &str, path: bool) -> Option<Vec<Tok>> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                out.push(Tok::Lit(*chars.get(i + 1)?));
                i += 2;
                continue;
            }
            '*' if !path => {
                if out.last() != Some(&Tok::Deep) {
                    out.push(Tok::Deep);
                }
            }
            '*' if chars.get(i + 1) == Some(&'*') => {
                if chars.get(i + 2) == Some(&'/') {
                    out.push(Tok::DeepDir);
                    i += 3;
                } else {
                    out.push(Tok::Deep);
                    i += 2;
                }
                continue;
            }
            '*' => out.push(Tok::Star),
            '?' if path => out.push(Tok::One),
            c => out.push(Tok::Lit(c)),
        }
        i += 1;
    }
    Some(out)
}

fn has_wildcards(pattern: &str, path: bool) -> bool {
    tokenize(pattern, path).is_none_or(|t| t.iter().any(|t| !matches!(t, Tok::Lit(_))))
}

/// ¿Casa el texto entero con el patrón? Tiempo proporcional a patrón × texto.
fn glob(pattern: &str, text: &str, path: bool) -> bool {
    let Some(toks) = tokenize(pattern, path) else {
        return false;
    };
    let text: Vec<char> = text.chars().collect();
    let n = text.len();
    let mut dp = vec![false; n + 1];
    dp[0] = true;
    for tok in toks {
        let mut next = vec![false; n + 1];
        match tok {
            Tok::Lit(c) => {
                for j in 0..n {
                    next[j + 1] = dp[j] && text[j] == c;
                }
            }
            Tok::One => {
                for j in 0..n {
                    next[j + 1] = dp[j] && text[j] != '/';
                }
            }
            Tok::Star => {
                for j in 0..=n {
                    next[j] = dp[j] || (j > 0 && next[j - 1] && text[j - 1] != '/');
                }
            }
            Tok::Deep => {
                for j in 0..=n {
                    next[j] = dp[j] || (j > 0 && next[j - 1]);
                }
            }
            Tok::DeepDir => {
                let mut seen = false;
                next[0] = dp[0];
                for k in 0..n {
                    seen |= dp[k];
                    next[k + 1] = dp[k + 1] || (seen && text[k] == '/');
                }
            }
        }
        if !next.iter().any(|b| *b) {
            return false;
        }
        dp = next;
    }
    dp[n]
}

/// Escapa los comodines: el patrón resultante solo casa con `text` tal cual.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '?') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// ───────────────────────────── «Siempre» ─────────────────────────────

/// Regla `allow` exacta para una petición de permiso del motor que la persona ha permitido
/// «siempre»: la orden exacta, el fichero exacto (las ediciones, como `Edit`), el dominio de
/// la URL o, sin alcance, la herramienta. `None` si no se puede expresar.
pub fn rule_for_request(tool: &str, scope: &str) -> Option<PermissionRule> {
    let scope = scope.trim();
    let tool = canonical_tool(tool);
    let tool = tool.as_str();
    let rule = match tool_kind(tool) {
        ToolKind::Command if !scope.is_empty() => {
            PermissionRule::new(Effect::Allow, tool, escape(&one_line(scope)))
        }
        ToolKind::Path if !scope.is_empty() => {
            let path = normalize_path(scope)?;
            let tool = if EDIT_TOOLS.contains(&tool) {
                "Edit"
            } else {
                tool
            };
            PermissionRule::new(Effect::Allow, tool, escape(&path))
        }
        ToolKind::Url if !scope.is_empty() => {
            PermissionRule::new(Effect::Allow, tool, format!("domain:{}", host_of(scope)))
        }
        ToolKind::Text => PermissionRule::new(Effect::Allow, tool, escape(scope)),
        _ => return None,
    };
    rule.validate().ok()?;
    Some(rule)
}

/// Regla `allow` por prefijo para una orden simple que la persona aprueba a menudo (#345):
/// el programa y, si el segundo trozo es un subcomando (`test`, `run`, `status`…), también
/// él: `cargo test --all` → `Bash(cargo test:*)`, `ls -la` → `Bash(ls:*)`. `None` si el
/// programa no es una palabra limpia (variables, comodines, comillas, asignaciones).
pub fn suggest_command_rule(words: &[&str]) -> Option<PermissionRule> {
    let clean = |w: &str| {
        !w.is_empty()
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '+'))
    };
    let prog = *words.first()?;
    if !clean(prog) || prog.starts_with('-') {
        return None;
    }
    let sub = words.get(1).copied().filter(|w| {
        w.len() <= 30
            && w.starts_with(|c: char| c.is_ascii_lowercase())
            && w.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    });
    let base = match sub {
        Some(sub) => format!("{} {}", escape(prog), escape(sub)),
        None => escape(prog),
    };
    let rule = PermissionRule::new(Effect::Allow, "Bash", format!("{base}:*"));
    rule.validate().ok()?;
    Some(rule)
}

// ───────────────────────────── Claude Code ─────────────────────────────

/// Reglas `allow` que se pueden pasar a Claude Code en `--allowedTools` sin que permita nada
/// que estas reglas no permitan, y sin saltarse lo que nunca se concede (`forbidden`, que
/// recibe la herramienta y el alcance concreto). Solo las que se traducen 1:1:
///
/// - `Bash(orden exacta)` sin operadores de shell → `Bash(orden exacta)`;
/// - `Edit(ruta exacta)` / `Read(ruta exacta)` → `Edit(./ruta)` / `Edit(//ruta absoluta)`;
/// - `WebFetch(domain:dominio)` sin comodines → igual, si ninguna regla `deny` o `ask` toca
///   `WebFetch`.
///
/// Las que tienen comodines no se pasan: Claude Code las pregunta al puente de permisos, que
/// aplica estas mismas reglas (y lo prohibido) sin molestar a la persona.
pub fn claude_allowed_tools(
    rules: &[PermissionRule],
    forbidden: impl Fn(&str, &str) -> bool,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let allowed_everywhere = |tools: &[&str], target: &Target| {
        tools
            .iter()
            .all(|t| evaluate(rules, t, target).effect == Effect::Allow)
    };
    for r in rules.iter().filter(|r| r.effect == Effect::Allow) {
        if r.worktree_only() || r.scope.is_empty() || has_wildcards(&r.tool, false) {
            continue;
        }
        let tool = canonical_tool(&r.tool);
        let mapped = match tool.as_str() {
            "Bash" => {
                let Some(cmd) = literal(&r.scope, false) else {
                    continue;
                };
                if cmd != one_line(&cmd)
                    || is_compound(&cmd)
                    || cmd.contains(['(', ')'])
                    || cmd.ends_with(":*")
                    || forbidden("Bash", &cmd)
                    || !allowed_everywhere(&["Bash"], &Target::Command(cmd.clone()))
                {
                    continue;
                }
                format!("Bash({cmd})")
            }
            "Edit" | "Read" => {
                let Some(path) = literal(&r.scope, true) else {
                    continue;
                };
                let tools = if tool == "Edit" {
                    EDIT_TOOLS
                } else {
                    READ_TOOLS
                };
                if normalize_path(&path).as_deref() != Some(path.as_str())
                    || path.is_empty()
                    || path.chars().any(|c| {
                        c.is_whitespace() || matches!(c, '[' | ']' | '{' | '}' | '!' | '(' | ')')
                    })
                    || forbidden(&tool, &path)
                    || !allowed_everywhere(tools, &Target::Path(path.clone()))
                {
                    continue;
                }
                let shown = if path.starts_with('/') {
                    format!("/{path}")
                } else {
                    format!("./{path}")
                };
                format!("{tool}({shown})")
            }
            "WebFetch" => {
                let Some(domain) = r.scope.strip_prefix("domain:") else {
                    continue;
                };
                let domain = domain.to_lowercase();
                let touched = rules
                    .iter()
                    .any(|o| o.effect != Effect::Allow && tool_matches(&o.tool, "WebFetch"));
                if has_wildcards(&domain, false)
                    || domain.contains(['\\', '(', ')'])
                    || touched
                    || forbidden("WebFetch", &domain)
                {
                    continue;
                }
                format!("WebFetch(domain:{domain})")
            }
            _ => continue,
        };
        if !out.contains(&mapped) {
            out.push(mapped);
        }
    }
    out
}

/// Regla `deny` o `ask` en la sintaxis de Claude Code, para `--disallowedTools` o la lista
/// `ask` de `--settings`: así ganan también a lo que Claude Code tiene permitido de antemano
/// (las órdenes de desarrollo, `acceptEdits`), que nunca llega al puente. Solo si Claude Code
/// la entiende igual (o más amplia): herramienta concreta sin alcance, `Bash(orden)` o
/// `Bash(prefijo*)` → `Bash(prefijo:*)`, rutas de `Edit`/`Read` sin escapes y
/// `WebFetch(domain:dominio)` exacto. `None` para un `allow` o lo que no se traduce.
pub fn claude_rule(rule: &PermissionRule) -> Option<String> {
    if rule.effect == Effect::Allow || has_wildcards(&rule.tool, false) {
        return None;
    }
    let tool = canonical_tool(&rule.tool);
    let tool = tool.as_str();
    if tool.starts_with("mcp__") || tool.contains(':') || !tool.starts_with(char::is_uppercase) {
        // Herramientas de omaBOT y MCP: las filtra el daemon.
        return None;
    }
    let scope = rule.scope.as_str();
    if scope.is_empty() || scope == "*" || scope == "**" {
        return Some(tool.to_owned());
    }
    match tool {
        "Bash" => {
            let (base, prefix) = match scope.strip_suffix(":*") {
                Some(b) => (b, true),
                None => match scope.strip_suffix('*') {
                    Some(b) => (b, true),
                    None => (scope, false),
                },
            };
            let base = literal(base, false)?;
            let base = base.trim_end();
            if base.is_empty() || base.contains(['(', ')']) || base != one_line(base) {
                return None;
            }
            Some(if prefix {
                format!("Bash({base}:*)")
            } else {
                format!("Bash({base})")
            })
        }
        "Edit" | "Read" => {
            if scope.contains(['\\', '(', ')', '[', ']', '{', '}', '!', ' ']) {
                return None;
            }
            let p = scope.strip_prefix("./").unwrap_or(scope);
            let shown = if p.starts_with("**") {
                p.to_owned()
            } else if p.starts_with('/') {
                format!("/{p}")
            } else {
                format!("./{p}")
            };
            Some(format!("{tool}({shown})"))
        }
        "WebFetch" => {
            let d = scope.strip_prefix("domain:")?.to_lowercase();
            (!has_wildcards(&d, false) && !d.contains(['\\', '(', ')']))
                .then(|| format!("WebFetch(domain:{d})"))
        }
        _ => None,
    }
}

/// El texto de un patrón sin comodines (con los escapes resueltos).
fn literal(pattern: &str, path: bool) -> Option<String> {
    tokenize(pattern, path)?
        .into_iter()
        .map(|t| match t {
            Tok::Lit(c) => Some(c),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
