use omabot_proto::work_inbox::Item;
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    items: Vec<Item>,
}

pub fn tool() -> Tool {
    Tool::new(
        "work_inbox_publish",
        "Sustituye tu bandeja de trabajo completa por esta lista. Como `id`, usa el identificador propio de la tarea en su origen, tal cual: con él se te pedirá después que la cambies allí. Tiene que ser estable; una lista idéntica no crea una revisión nueva. El contenido se muestra como texto y los enlaces deben ser http(s).",
        json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "maxItems": omabot_proto::work_inbox::MAX_ITEMS,
                    "description": "Lista completa de tareas; para vaciar la bandeja, envía una lista vacía.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "minLength": 1,
                                "maxLength": omabot_proto::work_inbox::MAX_ID_BYTES,
                                "description": "Identificador propio y estable de la tarea en su origen, sin inventarlo ni traducirlo: su UUID, su número (`42`, `#42`) o su código hexadecimal (`a1b2c3d4`). Si el origen da varios, prefiere el UUID o el número antes que una clave como `PROJ-123`: con otro formato, lo que se te pida sobre ella llegará con más límites."
                            },
                            "title": {
                                "type": "string",
                                "minLength": 1,
                                "maxLength": omabot_proto::work_inbox::MAX_TITLE_BYTES
                            },
                            "state": {"type": "string", "enum": ["pending", "in_progress", "waiting", "resolved"]},
                            "priority": {"type": "string", "enum": ["low", "normal", "high"]},
                            "group": {
                                "type": "string",
                                "maxLength": omabot_proto::work_inbox::MAX_GROUP_BYTES
                            },
                            "detail": {
                                "type": "string",
                                "maxLength": omabot_proto::work_inbox::MAX_DETAIL_BYTES
                            },
                            "url": {
                                "type": "string",
                                "maxLength": omabot_proto::work_inbox::MAX_URL_BYTES
                            },
                            "date": {
                                "type": "string",
                                "maxLength": omabot_proto::work_inbox::MAX_DATE_BYTES
                            }
                        },
                        "required": ["id", "title", "state"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["items"],
            "additionalProperties": false
        }),
        publish,
    )
}

async fn publish(ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
    let args: Args = parse_args(args)?;
    let (revision, count) = ctx
        .hub
        .publish_work_inbox(&ctx.bot, &args.items)
        .map_err(|(_, message)| message)?;
    Ok(ToolOutput::text(format!(
        "Bandeja actualizada: {count} tareas, revisión {revision}."
    ))
    .with_data(json!({"revision": revision, "count": count})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_has_own_ungranted_capability_and_closed_schema() {
        let tool = tool();
        assert_eq!(tool.name, "work_inbox_publish");
        assert_eq!(omabot_proto::CAP_WORK_INBOX, "work_inbox_v1");
        assert_eq!(tool.input_schema["additionalProperties"], false);
        assert_eq!(
            tool.input_schema["properties"]["items"]["items"]["additionalProperties"],
            false
        );
    }
}
