//! Skills (#190). Capacidad `skills`.
//!
//! - `skill_read`: el cuerpo de una de **sus** skills activas (o uno de sus ficheros de apoyo),
//!   para cargarla cuando la necesita (divulgación progresiva: en el prompt solo va el índice).
//! - `skill_propose`: propone guardar como skill un procedimiento que le ha funcionado. Queda
//!   como tarjeta (una sugerencia de tipo `skill`) que la persona acepta o descarta; **nunca**
//!   escribe en la biblioteca por su cuenta.
//!
//! Idea de las skills de Hermes Agent (MIT), Grok Bot y OpenBot (solo la idea); sin código
//! (ver `docs/procedencia.md`).

use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

pub fn tools() -> Vec<Tool> {
    vec![skill_read(), skill_propose()]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    name: String,
    #[serde(default)]
    file: Option<String>,
}

fn skill_read() -> Tool {
    Tool::new(
        "skill_read",
        "Carga una de tus skills activas (las de la sección «Skills» de tu prompt): devuelve el \
         procedimiento de su SKILL.md y la lista de sus ficheros de apoyo. Con `file`, lee uno \
         de esos ficheros. Úsala antes de empezar una tarea a la que se aplique la skill.",
        json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "Nombre de la skill (p. ej. informe-semanal)."},
                "file": {"type": "string", "description": "Fichero de apoyo de la skill (ruta relativa), si quieres leer uno."}
            },
            "required": ["name"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: ReadArgs = parse_args(args)?;
            let text = ctx.hub.read_bot_skill(
                &ctx.bot,
                a.name.trim(),
                a.file.as_deref().map(str::trim),
            )?;
            Ok(ToolOutput::text(text))
        },
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeArgs {
    name: String,
    description: String,
    body: String,
    #[serde(default)]
    reason: String,
}

fn skill_propose() -> Tool {
    Tool::new(
        "skill_propose",
        "Propón a la persona guardar como skill un procedimiento que te ha funcionado y que \
         servirá otras veces (pasos concretos, comprobaciones, qué devolver). Queda como \
         tarjeta: si la acepta, se guarda en la biblioteca de skills y se te activa; hasta \
         entonces no existe. Para mejorar una skill que ya existe, usa su mismo nombre. No \
         metas secretos ni datos personales.",
        json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "Nombre corto: minúsculas, cifras y guiones (p. ej. informe-semanal)."},
                "description": {"type": "string", "description": "Qué hace y cuándo usarla, en una o dos frases (1024 caracteres como mucho)."},
                "body": {"type": "string", "description": "El procedimiento en Markdown: pasos, comprobaciones y qué devolver."},
                "reason": {"type": "string", "description": "Por qué merece la pena guardarla (breve)."}
            },
            "required": ["name", "description", "body"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: ProposeArgs = parse_args(args)?;
            let name = a.name.trim().to_owned();
            let mut s = ctx
                .hub
                .propose_skill(&ctx.bot, name.clone(), a.description, a.body, a.reason)
                .map_err(|(_, e)| e)?;
            // La comparación es para la persona. Proponer no da acceso a una skill inactiva.
            if let Some(draft) = &mut s.skill {
                draft.previous = None;
            }
            Ok(ToolOutput::text(format!(
                "Propuesta {} («{name}»). Queda como tarjeta para la persona: hasta que la \
                 acepte, nada cambia en la biblioteca.",
                s.id
            ))
            .with_data(json!({"suggestion": s})))
        },
    )
}
