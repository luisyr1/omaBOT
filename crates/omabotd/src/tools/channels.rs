//! `channel_post`: un bot escribe en un canal del equipo del que es miembro (#200).
//!
//! Lo que escribe se reparte como en un chat de grupo (ver `hub/groups.rs`): responden los
//! miembros que menciona o, si no menciona a nadie, quien diga el modo del canal. Nunca él
//! mismo, y con el límite de respuestas encadenadas del canal.

use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    channel: String,
    text: String,
}

pub fn tool() -> Tool {
    Tool::new(
        "channel_post",
        "Escribe un mensaje en un canal del equipo del que eres miembro, como un mensaje más del \
         chat. Menciona con @nombre a quien quieras que responda (o @todos); sin menciones, \
         responde quien diga el modo del canal. Los demás responden después, sin que los \
         esperes, con el límite de respuestas encadenadas del canal.",
        json!({
            "type": "object",
            "properties": {
                "channel": {"type": "string", "description": "Nombre (con o sin #) o id del canal."},
                "text": {"type": "string", "description": "El mensaje (Markdown)."}
            },
            "required": ["channel", "text"],
            "additionalProperties": false
        }),
        post,
    )
}

async fn post(ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
    let Args { channel, text } = parse_args(args)?;
    let posted = ctx
        .hub
        .post_from_bot(&ctx.bot, &channel, text, None)
        .map_err(|(_, m)| m)?;
    let names: Vec<String> = posted
        .responders
        .iter()
        .map(|r| ctx.hub.bot_name(r.bot_id))
        .collect();
    let mut out = format!("Publicado en #{}.", posted.channel.name);
    if names.is_empty() {
        out.push_str(" No va a responder nadie.");
    } else {
        out.push_str(&format!(" Responderán: {}.", names.join(", ")));
    }
    if posted.limited {
        out.push_str(" Alguno no responderá: se ha llegado al límite de respuestas encadenadas.");
    }
    Ok(ToolOutput::text(out).with_data(json!({
        "channel_id": posted.channel.id,
        "message_id": posted.message_id,
        "responders": posted.responders,
        "limited": posted.limited,
    })))
}
