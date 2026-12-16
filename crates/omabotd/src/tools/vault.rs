//! Una sola entrada para el bot. El destino y la credencial se eligen fuera del modelo.
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    site: String,
}

pub fn tools() -> Vec<Tool> {
    vec![Tool::new(
        "vault_login",
        "Usa el login de un sitio con el destino que ha configurado la persona. Envía solo          el dominio exacto en site (por ejemplo sitio.invalid), nunca el usuario ni la contraseña.          Identifica el login en el chat como «secreto:sitio.invalid». No devuelve la salida          del programa ni admite que cambies el destino.",
        json!({
            "type": "object",
            "properties": {"site": {"type": "string", "description": "Dominio exacto del sitio"}},
            "required": ["site"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: Login = parse_args(args)?;
            ctx.hub
                .vault_login(&ctx.bot, &a.site)
                .await
                .map(ToolOutput::text)
                .map_err(|(_, message)| message)
        },
    )]
}
