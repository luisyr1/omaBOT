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
        "Sustituye tu bandeja de trabajo completa por esta lista. Usa ids estables; una lista idéntica no crea una revisión nueva. El contenido se muestra como texto y los enlaces deben ser http(s).",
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
                                "description": "Identificador estable de la tarea en su origen."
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
