//! `omabot_ping`: herramienta de prueba del camino motor → MCP → daemon.

use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput};

pub fn tool() -> Tool {
    Tool::new(
        "omabot_ping",
        "Comprueba la conexión con omaBOT. Devuelve «pong» y el identificador del bot que llama.",
        json!({
            "type": "object",
            "properties": {
                "message": {
                    "type": "string",
                    "description": "Texto opcional que se devuelve tal cual."
                }
            },
            "additionalProperties": false
        }),
        ping,
    )
}

async fn ping(ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
    // Validación según el esquema: solo `message`, y de texto.
    if let Some(extra) = args
        .as_object()
        .and_then(|m| m.keys().find(|k| *k != "message"))
    {
        return Err(format!("argumento desconocido: {extra}"));
    }
    let message = match args.get("message") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err("«message» debe ser texto".into()),
    };
    let bot = &ctx.bot;
    let mut text = format!("pong (bot {} «{}»)", bot.id, bot.name);
    if let Some(m) = &message {
        text.push_str(&format!(": {m}"));
    }
    Ok(ToolOutput::text(text).with_data(json!({
        "pong": true,
        "bot_id": bot.id,
        "bot_name": bot.name,
        "is_front": bot.is_front,
        "message": message,
    })))
}
