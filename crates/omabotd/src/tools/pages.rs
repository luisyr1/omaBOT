use omabot_proto::CAP_PAGE_PUBLISH;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    channel: String,
    page_id: Option<Uuid>,
    title: String,
    markdown: String,
}

pub fn tool() -> Tool {
    Tool::new(
        CAP_PAGE_PUBLISH,
        "Publica una página Markdown en uno de tus canales. Sin page_id crea una página. \
         Para actualizar una página tuya del mismo canal, usa su page_id con el título \
         y el Markdown completos. Conserva el ID y añade una revisión. No envía mensajes.",
        json!({
            "type": "object",
            "properties": {
                "channel": {"type": "string", "description": "Nombre (con o sin #) o ID del canal."},
                "page_id": {"type": "string", "format": "uuid", "description": "ID de tu página al actualizar."},
                "title": {"type": "string", "description": "Título en una línea."},
                "markdown": {"type": "string", "description": "Contenido completo en Markdown."}
            },
            "required": ["channel", "title", "markdown"],
            "additionalProperties": false
        }),
        publish,
    )
}

async fn publish(ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
    let args: Args = parse_args(args)?;
    let (page_id, version) = ctx
        .hub
        .publish_channel_page(
            &ctx.bot,
            &args.channel,
            args.page_id,
            &args.title,
            &args.markdown,
        )
        .map_err(|(_, message)| message)?;
    Ok(ToolOutput::text(format!(
        "Página publicada (ID {page_id}, versión {version})."
    ))
    .with_data(json!({"page_id": page_id, "version": version})))
}
