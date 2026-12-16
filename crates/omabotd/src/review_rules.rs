//! Reglas de revisión listas para el bot revisor (#412).
//!
//! Cada conjunto es un fichero `prompts/review-rules/<id>.md` con la cabecera
//! `<!-- omabot-prompt: review-rules.<id> vN -->`. Se embeben en el binario y viajan con
//! `list_templates` ([`omabot_proto::Reply::Templates`]): la app los ofrece en el editor de un
//! bot con la capacidad `review` y mete el elegido en su `AGENTS.md`, entre las marcas de
//! [`omabot_proto::review_rules_open`] y [`omabot_proto::review_rules_close`]. El daemon no
//! hace nada más con ellos: lo que cuenta es el `AGENTS.md` del bot, que la persona puede
//! seguir editando.
//!
//! Para añadir uno: crea su fichero y añádelo a [`CATALOG`] con su nombre y su descripción.
//! El test `every_file_is_in_the_catalog` avisa si se olvida.

use std::sync::LazyLock;

use omabot_proto::ReviewRuleSet;

/// Un conjunto tal como se embebe: id, nombre, descripción y fichero.
struct RawRules {
    id: &'static str,
    name: &'static str,
    blurb: &'static str,
    raw: &'static str,
}

macro_rules! rules {
    ($($id:literal, $name:literal, $blurb:literal;)*) => {
        [$(RawRules {
            id: $id,
            name: $name,
            blurb: $blurb,
            raw: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"), "/../../prompts/review-rules/", $id, ".md"
            )),
        }),*]
    };
}

/// Conjuntos embebidos, en el orden en que se ofrecen.
static CATALOG: [RawRules; 4] = rules!(
    "rust-estricto", "Rust estricto",
        "Sin unwrap en producción, errores con contexto, nada bloqueante en async";
    "seguridad", "Seguridad",
        "Secretos, entradas de fuera, inyección, rutas y dependencias";
    "docs-espanol", "Docs en español",
        "Documentación y mensajes en español claro, al día con el cambio";
    "pruebas", "Pruebas",
        "Un test por arreglo, sin depender del reloj, la red ni la máquina";
);

/// Tamaño máximo de un conjunto: tiene que caber de sobra en `AGENTS.md`.
const MAX_RULES_BYTES: usize = 4 * 1024;

static RULES: LazyLock<Vec<ReviewRuleSet>> = LazyLock::new(|| {
    CATALOG
        .iter()
        .filter_map(|raw| match parse(raw) {
            Ok(r) => Some(r),
            Err(e) => {
                // Los tests lo impiden; si aun así pasa, mejor uno menos que caerse.
                tracing::error!("reglas de revisión {} inválidas: {e}", raw.id);
                None
            }
        })
        .collect()
});

/// Todos los conjuntos válidos.
pub(crate) fn all() -> &'static [ReviewRuleSet] {
    &RULES
}

fn parse(raw: &RawRules) -> Result<ReviewRuleSet, String> {
    let (id, version, text) = crate::prompts::parse(raw.raw)?;
    let expected = format!("review-rules.{}", raw.id);
    if id != expected {
        return Err(format!(
            "la cabecera dice «{id}» y debería ser «{expected}»"
        ));
    }
    if text.trim().is_empty() {
        return Err("está vacío".into());
    }
    if text.len() > MAX_RULES_BYTES {
        return Err(format!("pasa de {} KiB", MAX_RULES_BYTES / 1024));
    }
    if text.contains("omabot-review-rules") {
        return Err("no puede llevar las marcas de inicio y fin".into());
    }
    Ok(ReviewRuleSet {
        id: raw.id.to_owned(),
        name: raw.name.to_owned(),
        blurb: raw.blurb.to_owned(),
        version,
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_set_is_valid() {
        for raw in &CATALOG {
            let r = parse(raw).unwrap_or_else(|e| panic!("{}: {e}", raw.id));
            assert!(r.version >= 1);
            assert!(r.text.starts_with("## Reglas de revisión: "), "{}", r.id);
            assert!(
                r.text.contains(&r.name),
                "{}: el título no dice «{}»",
                r.id,
                r.name
            );
        }
        assert_eq!(all().len(), CATALOG.len());
        let ids: Vec<&str> = all().iter().map(|r| r.id.as_str()).collect();
        assert!(ids.contains(&"rust-estricto") && ids.contains(&"seguridad"));
        assert!(ids.contains(&"docs-espanol"));
    }

    #[test]
    fn every_file_is_in_the_catalog() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../prompts/review-rules");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        let mut known: Vec<String> = CATALOG.iter().map(|r| format!("{}.md", r.id)).collect();
        known.sort();
        assert_eq!(files, known);
    }

    #[test]
    fn rule_sets_have_no_personal_data() {
        for r in all() {
            for bad in ["/home/", "@", "http://", "https://"] {
                assert!(!r.text.contains(bad), "{}: contiene «{bad}»", r.id);
            }
        }
    }

    #[test]
    fn bad_rule_sets_are_rejected() {
        let raw = |raw: &'static str| RawRules {
            id: "x",
            name: "X",
            blurb: "x",
            raw,
        };
        assert!(parse(&raw("sin cabecera")).is_err());
        assert!(parse(&raw("<!-- omabot-prompt: review-rules.y v1 -->\nhola")).is_err());
        assert!(parse(&raw("<!-- omabot-prompt: review-rules.x v1 -->\n  \n")).is_err());
        assert!(
            parse(&raw(
                "<!-- omabot-prompt: review-rules.x v1 -->\n<!-- omabot-review-rules: x v1 -->"
            ))
            .is_err()
        );
        let ok = parse(&raw("<!-- omabot-prompt: review-rules.x v3 -->\n- Regla")).unwrap();
        assert_eq!((ok.version, ok.text.as_str()), (3, "- Regla"));
    }
}
