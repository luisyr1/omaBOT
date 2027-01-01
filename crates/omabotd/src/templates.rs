//! Catálogo de plantillas de bots (#256).
//!
//! Cada plantilla es una carpeta de `prompts/templates/<id>/` con tres ficheros:
//!
//! - `SOUL.md`: el alma (voz y forma de ser), con la cabecera `<!-- omabot-prompt: <id>.soul vN -->`.
//! - `AGENTS.md`: las instrucciones, con la cabecera `<!-- omabot-prompt: <id>.instructions vN -->`.
//! - `template.toml`: nombre, grupo, una línea de descripción, capacidades sugeridas y mascota.
//!
//! Se embeben en el binario y se sirven con `list_templates`: la app no tiene copia propia, así
//! que el daemon y la app no se pueden desincronizar. Una plantilla solo rellena un bot nuevo;
//! después todo es editable y el daemon no decide nada según ella (salvo la base del prompt
//! cuando las capacidades no dicen nada, ver `crate::prompts::Role::of`).
//!
//! `template.toml` usa un subconjunto mínimo de TOML, sin dependencias: comentarios con `#` y
//! claves de una línea con una cadena (`clave = "valor"`) o una lista de cadenas
//! (`clave = ["a", "b"]`). Una clave desconocida es un error, para que una errata no pase.
//!
//! Para añadir una plantilla: crea su carpeta con los tres ficheros y añade su id a
//! [`CATALOG`]. El test `every_template_folder_is_in_the_catalog` avisa si se olvida.

use std::collections::HashMap;
use std::sync::LazyLock;

use omabot_proto::{
    BotTemplate, MAX_AGENTS_BYTES, MAX_SOUL_BYTES, MascotLook, TEMPLATE_GROUPS, TOOL_CAPABILITIES,
    TemplateGroup,
};

/// Ficheros de una plantilla tal como se embeben.
struct RawTemplate {
    id: &'static str,
    meta: &'static str,
    soul: &'static str,
    agents: &'static str,
}

macro_rules! catalog {
    ($($id:literal),* $(,)?) => {
        [$(RawTemplate {
            id: $id,
            meta: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"), "/../../prompts/templates/", $id, "/template.toml"
            )),
            soul: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"), "/../../prompts/templates/", $id, "/SOUL.md"
            )),
            agents: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"), "/../../prompts/templates/", $id, "/AGENTS.md"
            )),
        }),*]
    };
}

/// Plantillas embebidas. Dentro de cada grupo, la galería respeta este orden.
static CATALOG: [RawTemplate; 16] = catalog!(
    "assistant",
    "organizer",
    "writer",
    "researcher",
    "analyst",
    "campaigns",
    "mailing",
    "social",
    "companion",
    "home",
    "tutor",
    "developer",
    "reviewer",
    "planner",
    "coordinator",
    "dr-cascaron",
);

static TEMPLATES: LazyLock<Vec<BotTemplate>> = LazyLock::new(|| {
    let mut list: Vec<BotTemplate> = CATALOG
        .iter()
        .filter_map(|raw| match parse(raw) {
            Ok(t) => Some(t),
            Err(e) => {
                // Los tests lo impiden; si aun así pasa, mejor una plantilla menos que caerse.
                tracing::error!("plantilla {} inválida: {e}", raw.id);
                None
            }
        })
        .collect();
    let group_pos = |g: &str| TEMPLATE_GROUPS.iter().position(|(id, _)| *id == g);
    list.sort_by_key(|t| group_pos(&t.group));
    list
});

/// Catálogo de plantillas, en el orden de la galería (por grupo).
pub fn all() -> &'static [BotTemplate] {
    &TEMPLATES
}

/// Una plantilla por su id.
pub fn by_id(id: &str) -> Option<&'static BotTemplate> {
    all().iter().find(|t| t.id == id)
}

/// Grupos de la galería, en orden.
pub fn groups() -> Vec<TemplateGroup> {
    TEMPLATE_GROUPS
        .iter()
        .map(|(id, name)| TemplateGroup {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
        })
        .collect()
}

/// Valor de una clave de `template.toml` (y de `.omabot/worktree.toml`, ver
/// `crate::wtsetup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Str(String),
    List(Vec<String>),
    /// Entero sin signo (`clave = 600`).
    Int(u64),
}

/// Lee el subconjunto de TOML de `template.toml` (ver la documentación del módulo), más
/// enteros sin signo.
pub(crate) fn parse_meta(raw: &str) -> Result<HashMap<String, Value>, String> {
    let mut out = HashMap::new();
    for (n, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let err = |m: &str| format!("línea {}: {m}", n + 1);
        let (key, value) = line.split_once('=').ok_or_else(|| err("falta «=»"))?;
        let key = key.trim();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return Err(err("clave no válida"));
        }
        let value = value.trim();
        let parsed = if let Some(inner) = value.strip_prefix('[') {
            let inner = inner
                .strip_suffix(']')
                .ok_or_else(|| err("lista sin cerrar"))?;
            let mut items = Vec::new();
            let mut rest = inner.trim();
            while !rest.is_empty() {
                let (item, after) = string(rest).map_err(|e| err(&e))?;
                items.push(item);
                rest = after.trim_start();
                rest = match rest.strip_prefix(',') {
                    Some(r) => r.trim_start(),
                    None if rest.is_empty() => rest,
                    None => return Err(err("falta «,» entre elementos")),
                };
            }
            Value::List(items)
        } else if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            Value::Int(value.parse().map_err(|_| err("número demasiado grande"))?)
        } else {
            let (s, after) = string(value).map_err(|e| err(&e))?;
            let after = after.trim();
            if !after.is_empty() && !after.starts_with('#') {
                return Err(err("texto de más tras la cadena"));
            }
            Value::Str(s)
        };
        if out.insert(key.to_owned(), parsed).is_some() {
            return Err(err("clave repetida"));
        }
    }
    Ok(out)
}

/// Una cadena entre comillas dobles al principio de `s` (con `\"` y `\\`). Devuelve la cadena y
/// lo que queda detrás.
fn string(s: &str) -> Result<(String, &str), String> {
    let body = s
        .strip_prefix('"')
        .ok_or_else(|| "se esperaba una cadena entre comillas".to_owned())?;
    let mut out = String::new();
    let mut chars = body.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Ok((out, &body[i + 1..])),
            '\\' => match chars.next() {
                Some((_, '"')) => out.push('"'),
                Some((_, '\\')) => out.push('\\'),
                _ => return Err("escape no admitido (solo \\\" y \\\\)".into()),
            },
            c => out.push(c),
        }
    }
    Err("cadena sin cerrar".into())
}

/// Convierte los ficheros de una plantilla en su ficha, comprobando el formato.
fn parse(raw: &RawTemplate) -> Result<BotTemplate, String> {
    let mut meta = parse_meta(raw.meta).map_err(|e| format!("template.toml: {e}"))?;
    let mut take_str = |key: &str, required: bool| -> Result<Option<String>, String> {
        match meta.remove(key) {
            Some(Value::Str(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
            Some(Value::Str(_)) | None if !required => Ok(None),
            Some(Value::List(_) | Value::Int(_)) => {
                Err(format!("«{key}» tiene que ser una cadena"))
            }
            _ => Err(format!("falta «{key}»")),
        }
    };
    let name = take_str("name", true)?.unwrap_or_default();
    let short = take_str("short", false)?;
    let group = take_str("group", true)?.unwrap_or_default();
    let blurb = take_str("blurb", true)?.unwrap_or_default();
    // Los valores de la familia anterior (#117) se siguen aceptando: se traducen (#544).
    let mascot = MascotLook {
        kind: take_str("mascot", true)?.unwrap_or_default(),
        material: take_str("material", true)?.unwrap_or_default(),
        color: take_str("color", true)?.unwrap_or_default(),
        accessory: take_str("accessory", false)?.unwrap_or_default(),
        eyes: take_str("eyes", false)?.unwrap_or_default(),
        gaze: take_str("gaze", false)?.unwrap_or_default(),
    }
    .normalized();
    let capabilities = match meta.remove("capabilities") {
        None => Vec::new(),
        Some(Value::List(l)) => l,
        Some(Value::Str(_) | Value::Int(_)) => {
            return Err("«capabilities» tiene que ser una lista".into());
        }
    };
    if let Some(key) = meta.keys().next() {
        return Err(format!("clave desconocida en template.toml: {key}"));
    }
    if !TEMPLATE_GROUPS.iter().any(|(g, _)| *g == group) {
        return Err(format!("grupo desconocido: {group}"));
    }
    mascot.validate()?;
    if let Some(cap) = capabilities
        .iter()
        .find(|c| !TOOL_CAPABILITIES.contains(&c.as_str()))
    {
        return Err(format!(
            "capacidad desconocida: {cap} (los complementos no van en plantillas)"
        ));
    }
    let body = |file: &str, text: &str, kind: &str, max: usize| -> Result<String, String> {
        let (id, _, body) = crate::prompts::parse(text).map_err(|e| format!("{file}: {e}"))?;
        let expected = format!("{}.{kind}", raw.id);
        if id != expected {
            return Err(format!(
                "{file}: la cabecera dice «{id}» y debería ser «{expected}»"
            ));
        }
        if body.trim().is_empty() {
            return Err(format!("{file} está vacío"));
        }
        if body.len() > max {
            return Err(format!("{file} pasa de {} KiB", max / 1024));
        }
        Ok(body.to_owned())
    };
    Ok(BotTemplate {
        id: raw.id.to_owned(),
        name,
        short,
        group,
        blurb,
        soul: body("SOUL.md", raw.soul, "soul", MAX_SOUL_BYTES)?,
        instructions: body("AGENTS.md", raw.agents, "instructions", MAX_AGENTS_BYTES)?,
        capabilities,
        mascot,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{CAP_COORDINATION, CAP_DEV};

    #[test]
    fn dr_cascaron_is_an_unprivileged_team_template() {
        let t = by_id("dr-cascaron").unwrap();
        assert_eq!(t.group, "team");
        assert!(t.capabilities.is_empty());
        assert_eq!(t.mascot.kind, "alubia");
        assert_eq!(t.mascot.material, "mixto");
        assert_eq!(t.mascot.color, "#FFCE63");
        assert_eq!(t.mascot.eyes, "rendija");
        assert_eq!(t.mascot.gaze, "lado");
    }

    #[test]
    fn every_template_is_valid() {
        for raw in &CATALOG {
            parse(raw).unwrap_or_else(|e| panic!("{}: {e}", raw.id));
        }
        assert_eq!(all().len(), CATALOG.len());
        assert!(all().len() >= 10, "el catálogo mínimo tiene 10 plantillas");
        // Ordenadas por grupo, en el orden de la galería, y sin ids repetidos.
        let pos = |g: &str| TEMPLATE_GROUPS.iter().position(|(id, _)| *id == g).unwrap();
        assert!(
            all()
                .windows(2)
                .all(|w| pos(&w[0].group) <= pos(&w[1].group))
        );
        let mut ids: Vec<_> = all().iter().map(|t| t.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all().len());
        for group in groups() {
            assert!(
                all().iter().any(|t| t.group == group.id),
                "{} vacío",
                group.id
            );
        }
    }

    /// Las mascotas del catálogo usan el sistema de #544, escrito tal cual (sin traducir),
    /// y cada plantilla tiene su propia forma.
    #[test]
    fn template_mascots_use_the_new_system() {
        let mut shapes = std::collections::BTreeSet::new();
        for raw in &CATALOG {
            let meta = parse_meta(raw.meta).unwrap();
            let t = parse(raw).unwrap();
            for (key, value) in [
                ("mascot", &t.mascot.kind),
                ("material", &t.mascot.material),
                ("eyes", &t.mascot.eyes),
                ("gaze", &t.mascot.gaze),
            ] {
                assert_eq!(
                    meta.get(key),
                    Some(&Value::Str(value.clone())),
                    "{}: {key}",
                    raw.id
                );
            }
            assert!(shapes.insert(t.mascot.kind), "{}: forma repetida", raw.id);
        }
    }

    #[test]
    fn every_template_folder_is_in_the_catalog() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../prompts/templates");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                entry.file_type().unwrap().is_dir(),
                "prompts/templates/{name}: solo carpetas de plantillas"
            );
            assert!(
                CATALOG.iter().any(|t| t.id == name),
                "prompts/templates/{name} no está en CATALOG"
            );
        }
    }

    /// Las plantillas no dan capacidades peligrosas por defecto: `dev` (commit, push y PR)
    /// solo el Programador, `coordination` solo el Coordinador y `review` (publicar
    /// revisiones) solo el Revisor.
    #[test]
    fn dangerous_capabilities_only_where_expected() {
        for t in all() {
            let has = |c: &str| t.capabilities.iter().any(|x| x == c);
            assert_eq!(has(CAP_DEV), t.id == "developer", "{}", t.id);
            assert_eq!(has(CAP_COORDINATION), t.id == "coordinator", "{}", t.id);
            assert_eq!(
                has(omabot_proto::CAP_REVIEW),
                t.id == "reviewer",
                "{}",
                t.id
            );
        }
    }

    /// Nada personal en las plantillas: ni rutas de casa ni correos.
    #[test]
    fn personal_and_office_templates_can_receive_tasks() {
        // Sin `task_report`, `task_start` rechaza el primer encargo de docs/instalar.md.
        for id in [
            "writer",
            "assistant",
            "researcher",
            "analyst",
            "organizer",
            "tutor",
            "home",
            "companion",
            "campaigns",
            "mailing",
            "social",
        ] {
            let caps = &by_id(id).unwrap().capabilities;
            assert!(crate::tools::allows(caps, "task_report"), "{id}");
            assert!(!crate::tools::allows(caps, "task_commit_push"), "{id}");
        }
    }

    #[test]
    fn templates_have_no_personal_data() {
        for t in all() {
            for text in [&t.soul, &t.instructions, &t.name, &t.blurb] {
                assert!(!text.contains("/home/"), "{}", t.id);
                assert!(
                    !text
                        .split_whitespace()
                        .any(|w| w.contains('@') && w.contains('.')),
                    "{}: parece un correo",
                    t.id
                );
            }
        }
    }

    #[test]
    fn coordinator_template_is_the_seed() {
        let t = by_id("coordinator").unwrap();
        let seed = crate::prompts::coordinator_template();
        assert_eq!(t.soul, seed.soul.text);
        assert_eq!(t.instructions, seed.instructions.text);
        assert!(by_id("nope").is_none());
    }

    #[test]
    fn meta_parser_accepts_the_subset_and_rejects_the_rest() {
        let m = parse_meta(
            "# comentario\n\nname = \"Un \\\"nombre\\\"\"  # nota\ncapabilities = [\"a\", \"b\",]\nempty = []\n",
        )
        .unwrap();
        assert_eq!(m["name"], Value::Str("Un \"nombre\"".into()));
        assert_eq!(m["capabilities"], Value::List(vec!["a".into(), "b".into()]));
        assert_eq!(m["empty"], Value::List(vec![]));
        for bad in [
            "name",
            "name = sin_comillas",
            "name = \"abierta",
            "name = \"a\" b",
            "list = [\"a\" \"b\"]",
            "list = [\"a\"",
            "Name = \"x\"",
            "a = \"1\"\na = \"2\"",
            "a = \"\\n\"",
        ] {
            assert!(parse_meta(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parse_rejects_bad_templates() {
        let ok_meta = "name = \"X\"\ngroup = \"office\"\nblurb = \"b\"\nmascot = \"gota\"\nmaterial = \"felt\"\ncolor = \"#ffffff\"\naccessory = \"none\"\n";
        let raw = |meta: &'static str, soul: &'static str| RawTemplate {
            id: "x",
            meta,
            soul,
            agents: "<!-- omabot-prompt: x.instructions v1 -->\nReglas.",
        };
        assert!(parse(&raw(ok_meta, "<!-- omabot-prompt: x.soul v1 -->\nAlma.")).is_ok());
        // La familia anterior se traduce; la nueva, con ojos y mirada, y sin accesorio.
        let t = parse(&raw(ok_meta, "<!-- omabot-prompt: x.soul v1 -->\nAlma.")).unwrap();
        assert_eq!(
            (t.mascot.kind.as_str(), t.mascot.material.as_str()),
            ("gota", "solido")
        );
        let new_meta = "name = \"X\"\ngroup = \"office\"\nblurb = \"b\"\nmascot = \"hoja\"\nmaterial = \"mixto\"\ncolor = \"#ffffff\"\neyes = \"rendija\"\ngaze = \"lado\"\n";
        let t = parse(&raw(new_meta, "<!-- omabot-prompt: x.soul v1 -->\nAlma.")).unwrap();
        assert_eq!(t.mascot.eyes, "rendija");
        assert_eq!(t.mascot.accessory, "none");
        // Cabecera de otra plantilla, sin cabecera o vacío.
        for soul in [
            "<!-- omabot-prompt: y.soul v1 -->\nAlma.",
            "Alma sin cabecera.",
            "<!-- omabot-prompt: x.soul v1 -->\n\n",
        ] {
            assert!(parse(&raw(ok_meta, soul)).is_err(), "{soul}");
        }
        let soul = "<!-- omabot-prompt: x.soul v1 -->\nAlma.";
        let with = |extra: &str| -> String { format!("{ok_meta}{extra}") };
        for meta in [
            with("capabilities = [\"plugin:x\"]\n"),
            with("capabilities = [\"rm_rf\"]\n"),
            with("engine = \"claude\"\n"),
            ok_meta.replace("office", "garaje"),
            ok_meta.replace("#ffffff", "blanco"),
            ok_meta.replace("name = \"X\"\n", ""),
            with("eyes = \"tres\"\n"),
            ok_meta.replace("gota", "dragón"),
        ] {
            let meta: &'static str = Box::leak(meta.into_boxed_str());
            assert!(parse(&raw(meta, soul)).is_err(), "{meta}");
        }
    }
}
