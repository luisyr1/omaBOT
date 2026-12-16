//! Contrato editorial de la referencia: una fila por variante con una trama completa.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{ClientMessage, ServerMessage};

const REFERENCE: &str = include_str!("../../../../docs/protocolo.md");
// Solo se enumeran las familias, nunca sus variantes.
const FAMILIES: [(&str, &str, &str); 4] = [
    ("Peticiones", "Request", "/req/type"),
    ("Respuestas", "Reply", "/reply/type"),
    ("Eventos", "Event", "/event/type"),
    ("Errores", "ErrorCode", "/reply/code"),
];

fn expected(schema: &Value, definition: &str) -> BTreeSet<String> {
    schema["definitions"][definition]["oneOf"]
        .as_array()
        .expect("la familia se define como una unión de variantes")
        .iter()
        .filter_map(|variant| {
            if definition == "ErrorCode" {
                variant.get("enum")
            } else {
                // La rama abierta de Event no es una variante de salida conocida.
                variant.pointer("/properties/type/enum")
            }
        })
        .flat_map(|tags| tags.as_array().expect("discriminadores enumerados"))
        .map(|tag| tag.as_str().expect("discriminador de texto").to_owned())
        .collect()
}

fn check(document: &str, schema: &Value) -> Result<(), String> {
    let mut section = "";
    let mut seen: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (number, line) in document.lines().enumerate() {
        if let Some(heading) = line.strip_prefix("## ") {
            section = heading;
        }
        let Some((_, definition, pointer)) = FAMILIES.iter().find(|f| f.0 == section) else {
            continue;
        };
        let Some(line) = line.strip_prefix("| `") else {
            continue;
        };
        let at = number + 1;
        let (tag, rest) = line
            .split_once("` | `")
            .ok_or_else(|| format!("{section}, línea {at}: falta la columna de ejemplo"))?;
        let (example, _) = rest
            .split_once("` |")
            .ok_or_else(|| format!("{section}, {tag}: falta cerrar el ejemplo"))?;
        let value: Value = serde_json::from_str(example)
            .map_err(|e| format!("{section}, {tag}: ejemplo JSON inválido: {e}"))?;

        match *definition {
            "Request" => serde_json::from_value::<ClientMessage>(value.clone()).map(|_| ()),
            _ => serde_json::from_value::<ServerMessage>(value.clone()).map(|_| ()),
        }
        .map_err(|e| format!("{section}, {tag}: trama incompatible con omabot-proto: {e}"))?;
        if value.pointer(pointer).and_then(Value::as_str) != Some(tag) {
            return Err(format!(
                "{section}, {tag}: el ejemplo no muestra esa variante"
            ));
        }
        if *definition == "ErrorCode"
            && value.pointer("/reply/type").and_then(Value::as_str) != Some("error")
        {
            return Err(format!(
                "{section}, {tag}: se esperaba una respuesta de error"
            ));
        }
        if !seen.entry(section).or_default().insert(tag.to_owned()) {
            return Err(format!("{section}: variante duplicada: {tag}"));
        }
    }

    for (heading, definition, _) in FAMILIES {
        let documented = seen.remove(heading).unwrap_or_default();
        let required = expected(schema, definition);
        let missing: Vec<_> = required.difference(&documented).collect();
        let extra: Vec<_> = documented.difference(&required).collect();
        if !missing.is_empty() || !extra.is_empty() {
            return Err(format!(
                "{heading}: faltan {missing:?}; sobran {extra:?}. Actualiza docs/protocolo.md."
            ));
        }
    }
    Ok(())
}

fn schema() -> Value {
    serde_json::from_str(&super::generated()).unwrap()
}

#[test]
fn protocol_reference_covers_all_variants_with_valid_frames() {
    if let Err(problem) = check(REFERENCE, &schema()) {
        panic!("{problem}");
    }
}

#[test]
fn protocol_reference_rejects_an_undocumented_variant() {
    let omitted = REFERENCE
        .lines()
        .find(|line| line.starts_with("| `list_messages` |"))
        .unwrap();
    let without_variant = REFERENCE.replacen(omitted, "", 1);
    let error = check(&without_variant, &schema()).unwrap_err();
    assert!(
        error.contains("Peticiones: faltan [\"list_messages\"]"),
        "{error}"
    );
}
