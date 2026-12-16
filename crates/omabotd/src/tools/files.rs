//! `attach_file`: el bot adjunta a su respuesta un fichero de su directorio de trabajo.

use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
}

pub fn tool() -> Tool {
    Tool::new(
        "attach_file",
        "Adjunta un fichero a tu respuesta para que la persona lo vea en el chat (una imagen se \
         muestra como miniatura). `path` es relativo a tu directorio de trabajo, o absoluto pero \
         dentro de él. Llámala antes de terminar la respuesta.",
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Ruta del fichero dentro de tu directorio de trabajo."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        }),
        attach,
    )
}

async fn attach(ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
    let Args { path } = parse_args(args)?;
    if path.trim().is_empty() {
        return Err("falta «path»".into());
    }
    let (hub, bot) = (ctx.hub.clone(), ctx.bot.clone());
    // Copiar el fichero es E/S de disco: fuera del runtime.
    let attachment = tokio::task::spawn_blocking(move || hub.attach_from_bot(&bot, &path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|(_, m)| m)?;
    Ok(ToolOutput::text(format!(
        "Adjuntado «{}» ({}, {} bytes): la persona lo verá en tu respuesta.",
        attachment.name, attachment.mime, attachment.size
    ))
    .with_data(json!({ "attachment": attachment })))
}
