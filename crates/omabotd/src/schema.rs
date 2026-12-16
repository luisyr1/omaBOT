//! Validación de JSON Schema para el informe de un intento (#364).
//!
//! Un subconjunto pequeño y suficiente para los informes que pide el Coordinador, sin
//! dependencias: `type` (uno o una lista: `object`, `array`, `string`, `number`, `integer`,
//! `boolean`, `null`), `properties`, `required`, `additionalProperties: false`, `items`,
//! `enum`, `const`, `minItems`/`maxItems`, `minLength`/`maxLength` y `minimum`/`maximum`. Las
//! demás palabras clave se ignoran (no fallan). Los errores llevan la ruta del dato
//! (`/pr/number`) para que el trabajador sepa qué corregir.

use serde_json::Value;

/// Tamaño máximo del esquema serializado.
pub const MAX_SCHEMA_BYTES: usize = 8 * 1024;
/// Errores que se devuelven como mucho (el resto se cuenta).
const MAX_ERRORS: usize = 20;
/// Profundidad máxima que se recorre.
const MAX_DEPTH: usize = 32;

const TYPES: [&str; 7] = [
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// Comprueba que `schema` sirve: un objeto, no muy grande y con tipos conocidos.
pub fn check_schema(schema: &Value) -> Result<(), String> {
    if !schema.is_object() {
        return Err("el esquema tiene que ser un objeto JSON Schema".into());
    }
    if schema.to_string().len() > MAX_SCHEMA_BYTES {
        return Err(format!(
            "el esquema es demasiado grande (máximo {MAX_SCHEMA_BYTES} bytes)"
        ));
    }
    check_types(schema, 0)
}

fn check_types(schema: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("el esquema anida demasiado".into());
    }
    let Some(obj) = schema.as_object() else {
        return Ok(());
    };
    if let Some(t) = obj.get("type") {
        let names: Vec<&Value> = match t {
            Value::Array(list) => list.iter().collect(),
            other => vec![other],
        };
        for n in names {
            match n.as_str() {
                Some(name) if TYPES.contains(&name) => {}
                _ => return Err(format!("tipo desconocido en el esquema: {n}")),
            }
        }
    }
    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        for p in props.values() {
            check_types(p, depth + 1)?;
        }
    }
    if let Some(items) = obj.get("items") {
        check_types(items, depth + 1)?;
    }
    Ok(())
}

/// Errores de `value` frente a `schema` (vacío si lo cumple).
pub fn validate(schema: &Value, value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    walk(schema, value, "", 0, &mut errors);
    if errors.len() > MAX_ERRORS {
        let more = errors.len() - MAX_ERRORS;
        errors.truncate(MAX_ERRORS);
        errors.push(format!("… y {more} errores más"));
    }
    errors
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_type(v: &Value, name: &str) -> bool {
    let t = type_of(v);
    t == name || (name == "number" && t == "integer")
}

fn at(path: &str) -> String {
    if path.is_empty() {
        "la raíz".into()
    } else {
        path.to_owned()
    }
}

fn walk(schema: &Value, value: &Value, path: &str, depth: usize, out: &mut Vec<String>) {
    let Some(s) = schema.as_object() else {
        return;
    };
    if depth > MAX_DEPTH || out.len() > MAX_ERRORS {
        return;
    }
    if let Some(t) = s.get("type") {
        let names: Vec<&str> = match t {
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            other => other.as_str().into_iter().collect(),
        };
        if !names.is_empty() && !names.iter().any(|n| is_type(value, n)) {
            out.push(format!(
                "{}: se esperaba {} y llega {}",
                at(path),
                names.join(" o "),
                type_of(value)
            ));
            return;
        }
    }
    if let Some(options) = s.get("enum").and_then(Value::as_array)
        && !options.contains(value)
    {
        out.push(format!(
            "{}: tiene que ser uno de los valores permitidos por enum",
            at(path)
        ));
    }
    if let Some(c) = s.get("const")
        && c != value
    {
        out.push(format!("{}: no coincide con el valor de const", at(path)));
    }
    let num = |k: &str| s.get(k).and_then(Value::as_f64);
    let count = |k: &str| s.get(k).and_then(Value::as_u64);
    match value {
        Value::Object(map) => {
            if let Some(req) = s.get("required").and_then(Value::as_array) {
                for k in req.iter().filter_map(Value::as_str) {
                    if !map.contains_key(k) {
                        out.push(format!("{}: falta la propiedad «{k}»", at(path)));
                    }
                }
            }
            let props = s.get("properties").and_then(Value::as_object);
            for (k, v) in map {
                let child = format!("{path}/{k}");
                match props.and_then(|p| p.get(k)) {
                    Some(sub) => walk(sub, v, &child, depth + 1, out),
                    None => match s.get("additionalProperties") {
                        Some(Value::Bool(false)) => {
                            out.push(format!("{}: sobra la propiedad «{k}»", at(path)))
                        }
                        Some(sub @ Value::Object(_)) => walk(sub, v, &child, depth + 1, out),
                        _ => {}
                    },
                }
            }
        }
        Value::Array(list) => {
            if let Some(min) = count("minItems")
                && (list.len() as u64) < min
            {
                out.push(format!("{}: necesita al menos {min} elementos", at(path)));
            }
            if let Some(max) = count("maxItems")
                && (list.len() as u64) > max
            {
                out.push(format!("{}: admite como mucho {max} elementos", at(path)));
            }
            if let Some(items) = s.get("items") {
                for (i, v) in list.iter().enumerate() {
                    walk(items, v, &format!("{path}/{i}"), depth + 1, out);
                }
            }
        }
        Value::String(text) => {
            let n = text.chars().count() as u64;
            if let Some(min) = count("minLength")
                && n < min
            {
                out.push(format!("{}: necesita al menos {min} caracteres", at(path)));
            }
            if let Some(max) = count("maxLength")
                && n > max
            {
                out.push(format!("{}: admite como mucho {max} caracteres", at(path)));
            }
        }
        Value::Number(n) => {
            if let (Some(min), Some(x)) = (num("minimum"), n.as_f64())
                && x < min
            {
                out.push(format!("{}: tiene que ser al menos {min}", at(path)));
            }
            if let (Some(max), Some(x)) = (num("maximum"), n.as_f64())
                && x > max
            {
                out.push(format!("{}: tiene que ser como mucho {max}", at(path)));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "pr": {"type": "integer", "minimum": 1},
                "checks": {"type": "string", "enum": ["verde", "rojo"]},
                "files": {"type": "array", "items": {"type": "string", "minLength": 1}, "maxItems": 2}
            },
            "required": ["pr", "checks"],
            "additionalProperties": false
        })
    }

    #[test]
    fn valid_values_pass() {
        assert!(check_schema(&schema()).is_ok());
        let ok = json!({"pr": 7, "checks": "verde", "files": ["a.rs"]});
        assert_eq!(validate(&schema(), &ok), Vec::<String>::new());
        // Un entero vale como número; los tipos en lista, también.
        assert!(validate(&json!({"type": "number"}), &json!(3)).is_empty());
        assert!(validate(&json!({"type": ["string", "null"]}), &json!(null)).is_empty());
        // Palabras clave que no conoce: se ignoran.
        assert!(validate(&json!({"format": "email"}), &json!("x")).is_empty());
    }

    #[test]
    fn errors_name_the_path_and_the_problem() {
        let bad = json!({"pr": 0, "checks": "amarillo", "files": ["", "b", "c"], "extra": 1});
        let errors = validate(&schema(), &bad);
        let all = errors.join("\n");
        assert!(all.contains("/pr: tiene que ser al menos 1"), "{all}");
        assert!(all.contains("/checks: tiene que ser uno de"), "{all}");
        assert!(all.contains("/files: admite como mucho 2"), "{all}");
        assert!(all.contains("/files/0: necesita al menos 1"), "{all}");
        assert!(all.contains("la raíz: sobra la propiedad «extra»"), "{all}");
        let missing = validate(&schema(), &json!({"pr": 2}));
        assert_eq!(missing, ["la raíz: falta la propiedad «checks»"]);
        let wrong = validate(&schema(), &json!("texto"));
        assert_eq!(wrong, ["la raíz: se esperaba object y llega string"]);
    }

    #[test]
    fn diagnostics_omit_const_and_enum_literals() {
        let marker = "FICTICIO-REGLA\"\\\nfin";
        let errors = validate(&json!({"const": marker, "enum": [marker]}), &json!("otro"));
        assert_eq!(errors.len(), 2);
        assert!(errors.iter().all(|e| !e.contains("FICTICIO-REGLA")));
    }

    #[test]
    fn bad_schemas_are_refused() {
        assert!(check_schema(&json!("objeto")).is_err());
        assert!(check_schema(&json!({"type": "fecha"})).is_err());
        assert!(check_schema(&json!({"properties": {"a": {"type": ["string", 3]}}})).is_err());
        let huge = json!({"description": "x".repeat(MAX_SCHEMA_BYTES)});
        assert!(check_schema(&huge).is_err());
    }
}
