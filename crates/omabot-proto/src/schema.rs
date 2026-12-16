//! Esquema de las tramas del socket, compilado solo al probar este crate.

use std::{fs, path::Path};

use schemars::{
    JsonSchema,
    r#gen::{SchemaGenerator, SchemaSettings},
    schema::Schema,
};
use serde_json::{Value, json};

use crate::{ClientMessage, MascotLook, MascotWire, ServerMessage};

mod reference;

// Schemars 0.8 no sigue `serde(from, into)`. Mantén el nombre de la definición
// pública, pero deriva sus campos y valores por defecto del tipo del cable.
impl JsonSchema for MascotLook {
    fn schema_name() -> String {
        "MascotLook".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        MascotWire::json_schema(generator)
    }
}

const REGENERATE: &str =
    "cargo test --locked -p omabot-proto schema::regenerate_protocol_schema -- --ignored";

fn schema_path() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/protocol.schema.json"
    ))
}

fn generated() -> String {
    let mut generator = SchemaSettings::draft07().into_generator();
    let client = generator.subschema_for::<ClientMessage>();
    let server = generator.subschema_for::<ServerMessage>();
    let mut document = json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "Protocolo del socket local de omaBOT",
        "description": "Un mensaje JSON por línea. Peticiones del cliente, respuestas y eventos del daemon.",
        "anyOf": [client, server],
        "definitions": generator.definitions(),
    });

    // serde(other) representa un discriminador desconocido, no un literal «unknown».
    // Excluir los tipos conocidos de esta rama evita aceptar sus cuerpos malformados.
    let event = &mut document["definitions"]["Event"];
    let variants = event["oneOf"]
        .as_array_mut()
        .expect("Event usa variantes con discriminador interno");
    let known: Vec<Value> = variants
        .iter()
        .map(|schema| {
            let names = schema
                .pointer("/properties/type/enum")
                .and_then(Value::as_array)
                .expect("cada variante declara su discriminador type");
            assert_eq!(names.len(), 1);
            assert!(names[0].is_string());
            names[0].clone()
        })
        .collect();
    variants.push(json!({
        "description": "Evento de tipo desconocido que los clientes compatibles ignoran.",
        "type": "object",
        "required": ["type"],
        "properties": {"type": {"type": "string", "not": {"enum": known}}},
    }));

    // Normaliza recursivamente incluso si otro crate activa preserve_order de serde_json.
    document.sort_all_objects();
    serde_json::to_string_pretty(&document).unwrap() + "\n"
}

#[test]
fn protocol_schema_is_current() {
    let expected = fs::read_to_string(schema_path()).unwrap_or_default();
    assert!(
        expected == generated(),
        "docs/protocol.schema.json no coincide con los tipos. Regenera con: {REGENERATE}"
    );
}

#[test]
fn keyring_failure_is_compatible_in_both_directions() {
    #[derive(serde::Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum LegacyReply {
        Error {
            code: crate::ErrorCode,
            message: String,
        },
    }

    let old = json!({"type": "error", "code": "internal", "message": "fallo"});
    let reply: crate::Reply = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(
        reply,
        crate::Reply::Error {
            keyring_status: None,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(reply).unwrap(), old);

    for (status, wire) in [
        (crate::KeyringStatus::Locked, "locked"),
        (crate::KeyringStatus::WriteUncertain, "write_uncertain"),
    ] {
        let payload = serde_json::to_value(crate::Reply::Error {
            code: crate::ErrorCode::Internal,
            message: "fallo".into(),
            keyring_status: Some(status),
        })
        .unwrap();
        assert_eq!(payload["keyring_status"], wire);
        let LegacyReply::Error { code, message } = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(code, crate::ErrorCode::Internal);
        assert_eq!(message, "fallo");
        assert!(matches!(
            serde_json::from_value::<crate::Reply>(payload).unwrap(),
            crate::Reply::Error { keyring_status: Some(value), .. } if value == status
        ));
    }
}

#[test]
fn desktop_bridge_preserves_legacy_check_settings_fields() {
    // El puente lee ServerMessage del socket y entrega su Reply serializado a la interfaz.
    let frame = json!({
        "kind": "reply",
        "id": 1,
        "reply": {
            "type": "status", "daemon_version": "0.1.0", "protocol_version": 1,
            "uptime_ms": 0, "bots": 0, "channels": 0, "default_engine": "fake",
            "check_settings": {
                "parallel": 1, "running_parallel": 1, "jobs": 2, "low_priority": true,
                "min_mem_mb": 0, "pressure": false, "memory_avg10": 10, "cpu_avg10": 25,
                "linux": true, "environment": [], "limits": {"parallel": 2, "jobs": 4, "min_mem_mb": 8192}
            }
        }
    });
    for fields in [None, Some(("local", false))] {
        let mut frame = frame.clone();
        if let Some((where_, available)) = fields {
            frame["reply"]["check_settings"]["check_where"] = json!(where_);
            frame["reply"]["check_settings"]["ci_available"] = json!(available);
        }
        let ServerMessage::Reply { reply, .. } = serde_json::from_str(&frame.to_string()).unwrap()
        else {
            panic!("se esperaba una respuesta del daemon");
        };
        let output = serde_json::to_value(reply).unwrap();
        let settings = output["check_settings"].as_object().unwrap();
        assert_eq!(
            settings.get("check_where"),
            fields.map(|(where_, _)| json!(where_)).as_ref()
        );
        assert_eq!(
            settings.get("ci_available"),
            fields.map(|(_, ci)| json!(ci)).as_ref()
        );
    }
}

#[test]
#[ignore = "reescribe el fichero versionado"]
fn regenerate_protocol_schema() {
    fs::write(schema_path(), generated()).unwrap();
}

#[test]
fn mascot_schema_matches_legacy_and_current_wire_values() {
    let document: Value = serde_json::from_str(&generated()).unwrap();
    let mascot = &document["definitions"]["MascotLook"];
    let properties = mascot["properties"].as_object().unwrap();
    let required = mascot["required"].as_array().unwrap();
    assert_eq!(required.len(), 3);
    for key in ["kind", "material", "color"] {
        assert!(required.contains(&json!(key)));
    }
    for key in ["accessory", "eyes", "gaze", "shape", "style"] {
        assert!(
            properties.contains_key(key),
            "{key} debe figurar en el esquema"
        );
        assert!(!required.contains(&json!(key)));
    }

    let legacy = json!({"kind": "pompon", "material": "felt", "color": "#7aa2f7"});
    let mut look = MascotLook::new("hoja", "trazo", "#7aa2f7");
    look.eyes = "uno".into();
    look.gaze = "lado".into();
    let current = serde_json::to_value(&look).unwrap();
    assert_eq!(current["shape"], "hoja");
    assert_eq!(current["style"], "trazo");
    assert_eq!(
        serde_json::from_value::<MascotLook>(current.clone()).unwrap(),
        look
    );

    for value in [legacy, current] {
        serde_json::from_value::<MascotLook>(value.clone()).unwrap();
        let fields = value.as_object().unwrap();
        for field in required {
            assert!(fields.contains_key(field.as_str().unwrap()));
        }
        for (key, value) in fields {
            let ty = &properties[key]["type"];
            assert!(
                value.is_string() && (ty == "string" || ty == &json!(["string", "null"])),
                "{key}"
            );
        }
    }
}

#[test]
fn event_schema_keeps_known_payloads_and_accepts_future_tags() {
    let document: Value = serde_json::from_str(&generated()).unwrap();
    let variants = document["definitions"]["Event"]["oneOf"]
        .as_array()
        .unwrap();
    let (fallback, known) = variants.split_last().unwrap();
    let rejected_tags = fallback["properties"]["type"]["not"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(fallback["properties"]["type"]["type"], "string");
    assert_eq!(fallback["required"], json!(["type"]));
    assert_eq!(rejected_tags.len(), known.len());
    assert!(!rejected_tags.contains(&json!("tipo_futuro")));
    for variant in known {
        assert!(rejected_tags.contains(&variant["properties"]["type"]["enum"][0]));
    }

    let delta = known
        .iter()
        .find(|variant| variant["properties"]["type"]["enum"] == json!(["message_delta"]))
        .unwrap();
    assert!(
        delta["required"]
            .as_array()
            .unwrap()
            .contains(&json!("delta"))
    );
    assert_ne!(delta["additionalProperties"], false);
    assert_ne!(fallback["additionalProperties"], false);
}
