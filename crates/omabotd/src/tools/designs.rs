//! `design_propose` (#1771): propone a la persona un bot nuevo. No crea ni concede nada.

use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::bot_draft::{DesignArgs, design_schema};

pub fn tool() -> Tool {
    Tool::new(
        "design_propose",
        "Enseña a la persona la ficha del bot que habéis diseñado hablando. No crea el bot ni le \
         da permisos: ella la revisa, la cambia si quiere y pulsa «Crear agente». Úsala cuando el \
         diseño esté completo. Para corregirla, vuelve a llamarla con la ficha entera: sustituye a \
         la anterior que siga sin crear.",
        design_schema(),
        |ctx: ToolCtx, args: Value| async move {
            let args: DesignArgs = parse_args(args)?;
            let (design, unknown) = ctx
                .hub
                .propose_design(&ctx.bot, args)
                .map_err(|(_, message)| message)?;
            let mut text = format!(
                "Ficha de «{}» lista. La persona la tiene en el chat y decide si lo crea: no digas \
                 que ya existe ni que tiene permisos.",
                design.draft.name
            );
            if !unknown.is_empty() {
                text.push_str(&format!(
                    " He quitado permisos que no existen. Los que hay: {unknown}."
                ));
            }
            Ok(ToolOutput::text(text).with_data(json!({ "design_id": design.id })))
        },
    )
}
