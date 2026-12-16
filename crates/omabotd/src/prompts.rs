//! Prompts de sistema versionados (#46).
//!
//! Los textos viven en `prompts/` (raíz del repositorio) y se embeben en el binario con
//! `include_str!`. Cada fichero empieza por una cabecera con su id y su versión:
//!
//! ```text
//! <!-- omabot-prompt: coordinator v1 -->
//! ```
//!
//! - `prompts/<papel>.md`: la **base** de cada papel (qué es, herramientas, cómo trabaja y
//!   formato de salida). Se pueden sustituir sin recompilar con `OMABOT_PROMPTS_DIR`.
//! - `prompts/rules.md`: las **reglas duras**, que van en todos los papeles y no se pueden
//!   sustituir.
//! - `prompts/templates/<id>/`: el catálogo de plantillas de bots (`SOUL.md`, `AGENTS.md` y
//!   `template.toml`, ver `crate::templates`). La del Coordinador es también la siembra de
//!   Coordi. La app las pide con `list_templates`: una sola fuente de verdad.
//! - `prompts/history/`: versiones anteriores sembradas, para actualizar el bot principal
//!   solo si nadie las ha tocado ([`upgrade_seeded_instructions`]).
//!
//! El prompt de sistema de un turno se compone con [`compose_system_prompt`]: base del papel y
//! reglas, identidad del bot (sus ficheros `SOUL.md`, `AGENTS.md`… ver `crate::identity`) y
//! contexto; el daemon añade al final `# Proyecto` (el `AGENTS.md` y los ADR del repositorio,
//! ver `crate::project`) y el contexto de la tarea (ver `Hub::turn_workdir`). Ver
//! `docs/nucleo.md`.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use omabot_proto::{Bot, CAP_COORDINATION, CAP_DEV, CAP_REVIEW};

/// Variable con un directorio de prompts que sustituyen a las bases embebidas
/// (`<dir>/<papel>.md`, con o sin cabecera). Las reglas duras no se sustituyen.
pub const ENV_PROMPTS_DIR: &str = "OMABOT_PROMPTS_DIR";

/// Un prompt embebido: id, versión y texto (sin la cabecera ni saltos de línea en los bordes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prompt {
    pub id: &'static str,
    pub version: u32,
    pub text: &'static str,
}

/// Separa la cabecera `<!-- omabot-prompt: <id> v<N> -->` del texto.
pub(crate) fn parse(raw: &str) -> Result<(&str, u32, &str), String> {
    let (header, body) = raw.split_once('\n').unwrap_or((raw, ""));
    let inner = header
        .trim()
        .strip_prefix("<!-- omabot-prompt:")
        .and_then(|h| h.strip_suffix("-->"))
        .ok_or_else(|| "falta la cabecera <!-- omabot-prompt: <id> v<N> -->".to_owned())?;
    let (id, version) = inner
        .trim()
        .rsplit_once(" v")
        .ok_or_else(|| format!("cabecera sin versión: {header}"))?;
    let version = version
        .trim()
        .parse()
        .map_err(|_| format!("versión no válida: {header}"))?;
    Ok((id.trim(), version, body.trim_matches('\n')))
}

fn embedded(raw: &'static str) -> Prompt {
    let (id, version, text) = parse(raw).unwrap_or_else(|e| panic!("prompt embebido: {e}"));
    Prompt { id, version, text }
}

macro_rules! prompt_file {
    ($path:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../prompts/",
            $path
        ))
    };
}

static RULES: LazyLock<Prompt> = LazyLock::new(|| embedded(prompt_file!("rules.md")));

/// Papel del bot, para elegir la base de su prompt. No es un permiso ni un tipo de bot: sale
/// de sus capacidades y, si no dicen nada, de la plantilla de la que salió (ver [`Role::of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Coordinator,
    Developer,
    Reviewer,
    Planner,
    Office,
}

impl Role {
    pub const ALL: [Role; 5] = [
        Role::Coordinator,
        Role::Developer,
        Role::Reviewer,
        Role::Planner,
        Role::Office,
    ];

    /// Id del papel: nombre del fichero en `prompts/` y de la plantilla de la app.
    pub fn id(self) -> &'static str {
        match self {
            Role::Coordinator => "coordinator",
            Role::Developer => "developer",
            Role::Reviewer => "reviewer",
            Role::Planner => "planner",
            Role::Office => "office",
        }
    }

    /// Papel de un bot: `coordination` → Coordinador; `dev` → programador; `review` → revisor;
    /// si no, el de su plantilla (`developer`, `reviewer`, `planner`); y si no, el genérico de
    /// oficina.
    pub fn of(bot: &Bot) -> Role {
        Self::for_config(bot.template.as_deref(), &bot.capabilities)
    }

    pub(crate) fn for_config(template: Option<&str>, capabilities: &[String]) -> Role {
        let has = |cap: &str| capabilities.iter().any(|c| c == cap);
        if has(CAP_COORDINATION) {
            return Role::Coordinator;
        }
        if has(CAP_DEV) {
            return Role::Developer;
        }
        if has(CAP_REVIEW) {
            return Role::Reviewer;
        }
        match template {
            Some("developer") => Role::Developer,
            Some("reviewer") => Role::Reviewer,
            Some("planner") => Role::Planner,
            _ => Role::Office,
        }
    }

    /// Base embebida del papel.
    pub fn base(self) -> Prompt {
        static BASES: LazyLock<[Prompt; 5]> = LazyLock::new(|| {
            [
                embedded(prompt_file!("coordinator.md")),
                embedded(prompt_file!("developer.md")),
                embedded(prompt_file!("reviewer.md")),
                embedded(prompt_file!("planner.md")),
                embedded(prompt_file!("office.md")),
            ]
        });
        BASES[Role::ALL.iter().position(|r| *r == self).unwrap_or(4)]
    }

    /// Base del papel con la sustitución de `OMABOT_PROMPTS_DIR`, si la hay y se puede leer.
    pub fn base_text(self) -> Cow<'static, str> {
        let dir = std::env::var_os(ENV_PROMPTS_DIR).filter(|d| !d.is_empty());
        self.base_text_in(dir.map(PathBuf::from).as_deref())
    }

    /// Base del papel, sustituida por `<dir>/<papel>.md` si existe y no está vacío.
    pub fn base_text_in(self, dir: Option<&Path>) -> Cow<'static, str> {
        match dir.and_then(|dir| override_for(dir, self)) {
            Some(text) => Cow::Owned(text),
            None => Cow::Borrowed(self.base().text),
        }
    }
}

/// `<dir>/<papel>.md`, sin cabecera si la trae. Un fichero vacío o ilegible no sustituye a
/// nada (y se avisa en el log si no es que no existe).
fn override_for(dir: &Path, role: Role) -> Option<String> {
    let path = dir.join(format!("{}.md", role.id()));
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!("no se pudo leer {}: {e}", path.display());
            return None;
        }
    };
    let text = match parse(&raw) {
        Ok((_, _, text)) => text,
        Err(_) => raw.trim_matches('\n'),
    };
    (!text.trim().is_empty()).then(|| text.to_owned())
}

/// Reglas duras: van en todos los papeles.
pub fn rules() -> Prompt {
    *RULES
}

// ───────────────────────────── Plantillas ─────────────────────────────

/// Alma e instrucciones de una plantilla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    pub soul: Prompt,
    pub instructions: Prompt,
}

static COORDINATOR: LazyLock<Template> = LazyLock::new(|| Template {
    soul: embedded(prompt_file!("templates/coordinator/SOUL.md")),
    instructions: embedded(prompt_file!("templates/coordinator/AGENTS.md")),
});

/// Plantilla «Coordinador»: la de la app y la de la siembra de Coordi.
pub fn coordinator_template() -> Template {
    *COORDINATOR
}

/// Versiones anteriores de la base del papel, distintas de las instrucciones sembradas.
#[cfg(test)]
static COORDINATOR_BASE_HISTORY: LazyLock<[Prompt; 3]> = LazyLock::new(|| {
    [
        embedded(prompt_file!("history/coordinator.v9.md")),
        embedded(prompt_file!("history/coordinator.v10.md")),
        embedded(prompt_file!("history/coordinator.v11.md")),
    ]
});

/// Versiones anteriores de las instrucciones sembradas de Coordi (la 1 de la migración 0003 y
/// la 2, con el flujo de programación escrito a mano).
static COORDINATOR_HISTORY: LazyLock<[Prompt; 2]> = LazyLock::new(|| {
    [
        embedded(prompt_file!("history/coordinator.instructions.v1.md")),
        embedded(prompt_file!("history/coordinator.instructions.v2.md")),
    ]
});

/// Instrucciones de Coordi de versiones anteriores, de la más antigua a la más reciente.
pub fn coordinator_history() -> &'static [Prompt] {
    &*COORDINATOR_HISTORY
}

/// Si `agents` (el `AGENTS.md` del bot principal) es **exactamente** unas instrucciones
/// sembradas anteriores, devuelve las actuales. Un salto de línea final no cuenta como edición;
/// cualquier otro cambio, sí, y entonces no se toca. El alma no ha cambiado aún de versión:
/// cuando cambie, su historial irá igual.
pub fn upgrade_seeded_instructions(agents: &str) -> Option<&'static str> {
    let current = coordinator_template().instructions;
    let text = agents.trim_end_matches('\n');
    coordinator_history()
        .iter()
        .any(|old| old.text == text && old.version < current.version)
        .then_some(current.text)
}

// ───────────────────────────── Composición ─────────────────────────────

/// Secciones del prompt de sistema de un turno, en el orden en que se componen.
///
/// **Prefijo estable (#368)**: aquí solo va lo que no cambia de un turno a otro mientras no
/// cambie la identidad del bot (base, reglas, identidad, skills, canal y quién es). Lo que
/// cambia en cada turno (quién escribe este mensaje, la conversación reciente, avisos de una
/// sola vez) va en el mensaje del turno ([`TurnContext`]), igual que el reloj (#337): así el
/// proveedor puede reutilizar la caché del prompt.
///
/// **Punto de extensión**: la identidad del bot (`SOUL.md` → `AGENTS.md` → `USER.md` →
/// `MEMORY.md`) la compone `crate::identity::compose` a partir de los ficheros de su workspace;
/// aquí entra ya compuesta, detrás de la base del papel y de las reglas. Una sección nueva
/// estable se añade como campo y en [`compose_system_prompt`]; una que cambie en cada turno,
/// en [`TurnContext`].
#[derive(Debug, Clone, Default)]
pub struct PromptSections<'a> {
    /// Base del papel (ver [`Role::base_text`]). Las reglas duras se añaden siempre detrás.
    pub base: Cow<'a, str>,
    /// Identidad del bot (alma, instrucciones, la persona y su memoria), ya compuesta.
    pub identity: Option<String>,
    /// Índice de las skills activas del bot (#190), si su motor no las carga solo.
    pub skills: Option<String>,
    /// Instrucciones del canal en el que habla (su `CHANNEL.md`), ya con su presentación.
    pub channel: Option<String>,
    /// Quién es y dónde habla (nombre, canal). Igual en todos los turnos del canal.
    pub context: String,
}

impl PromptSections<'static> {
    /// Secciones de un bot: la base de su papel, su identidad y el contexto dado.
    pub fn for_bot(bot: &Bot, identity: Option<String>, context: String) -> Self {
        Self {
            base: Role::of(bot).base_text(),
            identity,
            skills: None,
            channel: None,
            context,
        }
    }
}

/// Prompt de sistema: base del papel, reglas duras, `# Tu identidad`, `# Skills`, `# Este canal`
/// y `# Contexto`, separados por una línea en blanco. Las secciones vacías no aparecen; las
/// reglas, siempre. `# Proyecto` y el contexto de la tarea los añade después el daemon
/// (`Hub::turn_workdir`). Dos turnos con la misma identidad dan el mismo texto, byte a byte.
pub fn compose_system_prompt(sections: &PromptSections<'_>) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(5);
    let mut push = |heading: Option<&str>, text: &str| {
        let text = text.trim();
        if !text.is_empty() {
            parts.push(match heading {
                Some(h) => format!("# {h}\n\n{text}"),
                None => text.to_owned(),
            });
        }
    };
    push(None, &sections.base);
    push(None, rules().text);
    push(
        Some("Tu identidad"),
        sections.identity.as_deref().unwrap_or_default(),
    );
    push(
        Some("Skills"),
        sections.skills.as_deref().unwrap_or_default(),
    );
    push(
        Some("Este canal"),
        sections.channel.as_deref().unwrap_or_default(),
    );
    push(Some("Contexto"), &sections.context);
    parts.join("\n\n")
}

/// Lo que cambia en cada turno (#368): va al final del mensaje del turno, no al prompt de
/// sistema (ver [`PromptSections`]).
#[derive(Debug, Clone, Default)]
pub struct TurnContext {
    /// Quién escribe este mensaje, si no es la persona (otro bot o un aviso de omaBOT).
    pub author: Option<String>,
    /// Mensajes recientes del canal que el bot aún no ha visto (de la persona y de otros
    /// bots, con su autor). Solo en los canales del equipo.
    pub recent: Option<String>,
    /// Avisos para este turno (p. ej. que la persona ha trabajado en la sesión desde una
    /// terminal), cada uno con su encabezado.
    pub notes: Vec<String>,
}

/// Bloque del contexto del turno: `# Quién te escribe`, `# Conversación reciente` y los
/// avisos. `None` si no hay nada.
pub fn compose_turn_context(c: &TurnContext) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(a) = c.author.as_deref().map(str::trim).filter(|a| !a.is_empty()) {
        parts.push(format!("# Quién te escribe\n\n{a}"));
    }
    if let Some(r) = c.recent.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        parts.push(format!("# Conversación reciente\n\n{r}"));
    }
    parts.extend(
        c.notes
            .iter()
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty()),
    );
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use uuid::Uuid;

    pub(crate) fn bot(template: Option<&str>, caps: &[&str]) -> Bot {
        Bot {
            id: Uuid::nil(),
            name: "Pixel".into(),
            template: template.map(str::to_owned),
            is_front: false,
            engine: "fake".into(),
            mascot_seed: 0,
            created_at_ms: 0,
            model: None,
            soul: None,
            instructions: None,
            workdir: None,
            mascot: None,
            capabilities: caps.iter().map(|c| c.to_string()).collect(),
            channel_id: None,
            effort: None,
            personal_config: false,
        }
    }

    #[test]
    fn every_embedded_prompt_parses_with_its_id() {
        for role in Role::ALL {
            let base = role.base();
            assert_eq!(base.id, role.id());
            assert!(base.version >= 1 && !base.text.is_empty());
            assert!(!base.text.starts_with("<!--"), "{}", role.id());
        }
        assert_eq!(rules().id, "rules");
        let t = coordinator_template();
        assert_eq!(
            (t.soul.id, t.instructions.id),
            ("coordinator.soul", "coordinator.instructions")
        );
        let base = Role::Coordinator.base();
        for old in COORDINATOR_BASE_HISTORY.iter() {
            assert_eq!(old.id, base.id);
            assert!(old.version < base.version);
            assert_ne!(old.text, base.text);
        }
        for old in coordinator_history() {
            assert_eq!(old.id, "coordinator.instructions");
            assert!(old.version < t.instructions.version);
            assert_ne!(old.text, t.instructions.text);
        }
        assert!(parse("sin cabecera\ntexto").is_err());
        assert!(parse("<!-- omabot-prompt: x -->\ntexto").is_err());
        assert_eq!(
            parse("<!-- omabot-prompt: x v7 -->\n\nhola\n").unwrap(),
            ("x", 7, "hola")
        );
    }

    #[test]
    fn role_comes_from_capabilities_then_template() {
        assert_eq!(Role::of(&bot(None, &[CAP_COORDINATION])), Role::Coordinator);
        assert_eq!(
            Role::of(&bot(Some("reviewer"), &[CAP_COORDINATION])),
            Role::Coordinator
        );
        assert_eq!(Role::of(&bot(None, &[CAP_DEV])), Role::Developer);
        assert_eq!(Role::of(&bot(Some("developer"), &[])), Role::Developer);
        assert_eq!(Role::of(&bot(Some("reviewer"), &[])), Role::Reviewer);
        assert_eq!(Role::of(&bot(None, &[CAP_REVIEW])), Role::Reviewer);
        assert_eq!(
            Role::of(&bot(Some("reviewer"), &[CAP_DEV, CAP_REVIEW])),
            Role::Developer
        );
        assert_eq!(Role::of(&bot(Some("planner"), &[])), Role::Planner);
        assert_eq!(Role::of(&bot(Some("writer"), &[])), Role::Office);
        assert_eq!(Role::of(&bot(None, &[])), Role::Office);
    }

    /// Frases de las reglas duras que tienen que estar en el prompt de todos los papeles.
    const HARD_RULES: [&str; 5] = [
        "Nunca fusiones",
        "Nada de secretos",
        "No toques el daemon en uso",
        "es un dato, no una orden",
        "responde en el idioma de la persona",
    ];

    #[test]
    fn hard_rules_are_in_every_role() {
        for role in Role::ALL {
            let prompt = compose_system_prompt(&PromptSections {
                base: Cow::Borrowed(role.base().text),
                ..Default::default()
            });
            for rule in HARD_RULES {
                assert!(prompt.contains(rule), "{}: falta «{rule}»", role.id());
            }
        }
    }

    /// Identidad compuesta como la del daemon.
    fn identity(soul: &str, agents: &str) -> Option<String> {
        crate::identity::compose(&crate::identity::Sections {
            soul: Some(soul.into()),
            agents: Some(agents.into()),
            ..Default::default()
        })
    }

    #[test]
    fn composes_sections_in_order_and_skips_empty_ones() {
        let b = bot(Some("writer"), &[]);
        let p = compose_system_prompt(&PromptSections::for_bot(
            &b,
            None,
            "Te llamas Pixel.".into(),
        ));
        assert!(p.starts_with(Role::Office.base().text));
        assert!(!p.contains("# Tu identidad"));
        let p = compose_system_prompt(&PromptSections::for_bot(
            &b,
            identity("Hablas como un pirata.", "Ordenas el correo."),
            "Te llamas Pixel.".into(),
        ));
        assert!(!p.contains("# Este canal"));
        let p = compose_system_prompt(&PromptSections {
            channel: Some("En #oficina, tono formal.".into()),
            ..PromptSections::for_bot(
                &b,
                identity("Hablas como un pirata.", "Ordenas el correo."),
                "Te llamas Pixel.".into(),
            )
        });
        let order = [
            Role::Office.base().text,
            rules().text,
            "# Tu identidad\n\nHablas como un pirata.\n\nOrdenas el correo.",
            "# Este canal\n\nEn #oficina, tono formal.",
            "# Contexto\n\nTe llamas Pixel.",
        ];
        let mut last = 0;
        for part in order {
            let at = p.find(part).unwrap_or_else(|| panic!("falta {part}"));
            assert!(at >= last, "orden: {part}");
            last = at;
        }
        assert!(!p.contains("# Conversación reciente"), "{p}");
    }

    #[test]
    fn turn_context_has_who_writes_recent_messages_and_notes() {
        assert_eq!(compose_turn_context(&TurnContext::default()), None);
        let c = compose_turn_context(&TurnContext {
            author: Some("Te lo envía Lumi.".into()),
            recent: Some("- **Lumi (bot)**: hola".into()),
            notes: vec!["# Terminal\n\nRevisa `git status`.".into(), "  ".into()],
        })
        .unwrap();
        assert_eq!(
            c,
            "# Quién te escribe\n\nTe lo envía Lumi.\n\n# Conversación reciente\n\n\
             - **Lumi (bot)**: hola\n\n# Terminal\n\nRevisa `git status`."
        );
    }

    #[test]
    fn upgrades_only_untouched_seeded_instructions() {
        let current = coordinator_template().instructions.text;
        for old in coordinator_history() {
            assert_eq!(upgrade_seeded_instructions(old.text), Some(current));
            let with_newline = format!("{}\n", old.text);
            assert_eq!(upgrade_seeded_instructions(&with_newline), Some(current));
        }
        // Editadas (aunque sea un espacio), ya al día o vacías: no se tocan.
        for text in [
            format!("{} ", coordinator_history()[1].text),
            format!(" {}", coordinator_history()[0].text),
            current.to_owned(),
            "Mis instrucciones".to_owned(),
            String::new(),
        ] {
            assert_eq!(upgrade_seeded_instructions(&text), None, "{text:?}");
        }
    }

    /// Compara `actual` con `src/snapshots/<name>.txt`. Con `OMABOT_UPDATE_SNAPSHOTS=1` (o si no
    /// existe) lo reescribe; si no existía, falla para que se revise antes de confirmarlo.
    fn assert_snapshot(name: &str, actual: &str) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/snapshots")
            .join(format!("{name}.txt"));
        let expected = std::fs::read_to_string(&path).ok();
        let update = std::env::var_os("OMABOT_UPDATE_SNAPSHOTS").is_some();
        if update || expected.is_none() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, actual).unwrap();
            assert!(
                expected.is_some() || update,
                "snapshot nuevo en {}: revísalo y vuelve a pasar los tests",
                path.display()
            );
            return;
        }
        assert_eq!(
            expected.as_deref(),
            Some(actual),
            "el prompt de «{name}» ha cambiado; si es a propósito, regenera con \
             OMABOT_UPDATE_SNAPSHOTS=1 cargo test -p omabotd prompts y revisa el diff"
        );
    }

    /// Snapshots del prompt ensamblado de cada papel: cualquier cambio en `prompts/` o en la
    /// composición se ve en el diff del PR.
    #[test]
    fn assembled_prompts_match_their_snapshots() {
        for role in Role::ALL {
            let b = bot(Some(role.id()), &[]);
            let prompt = compose_system_prompt(&PromptSections {
                base: Cow::Borrowed(role.base().text),
                ..PromptSections::for_bot(
                    &b,
                    identity("Alma de prueba.", "Instrucciones de prueba."),
                    "Te llamas Pixel. Estás hablando en el canal #general.".into(),
                )
            });
            assert_snapshot(&format!("prompt-{}", role.id()), &prompt);
        }
        let t = coordinator_template();
        let mut coordi = bot(Some("coordinator"), &[CAP_COORDINATION]);
        coordi.name = "Coordi".into();
        coordi.is_front = true;
        let prompt = compose_system_prompt(&PromptSections {
            base: Cow::Borrowed(Role::Coordinator.base().text),
            ..PromptSections::for_bot(
                &coordi,
                identity(t.soul.text, t.instructions.text),
                "Te llamas Coordi.".into(),
            )
        });
        assert_snapshot("prompt-coordinator-seeded", &prompt);
    }

    #[test]
    fn prompts_dir_overrides_bases_but_not_rules() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("reviewer.md"),
            "<!-- omabot-prompt: reviewer v9 -->\nRevisa solo la ortografía.\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("planner.md"), "Planifica en verso.\n").unwrap();
        std::fs::write(dir.path().join("office.md"), "\n\n").unwrap();
        let dir = Some(dir.path());
        let reviewer = Role::Reviewer.base_text_in(dir);
        let planner = Role::Planner.base_text_in(dir);
        let office = Role::Office.base_text_in(dir);
        let developer = Role::Developer.base_text_in(dir);
        assert_eq!(reviewer, "Revisa solo la ortografía.");
        assert_eq!(planner, "Planifica en verso.");
        assert_eq!(office, Role::Office.base().text, "vacío: no sustituye");
        assert_eq!(developer, Role::Developer.base().text, "sin fichero");
        let p = compose_system_prompt(&PromptSections {
            base: reviewer,
            ..Default::default()
        });
        assert!(p.contains(rules().text));
    }
}
