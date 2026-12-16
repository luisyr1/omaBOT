//! Sugerencias desde los bots (#219). Capacidad `coordination`.
//!
//! - `suggestion_propose`: propone una tarjeta que la persona acepta o descarta con un clic:
//!   una tarea, un empujón a un bot, un seguimiento o retomar un PR. **Nunca** actúa:
//!   al aceptarla, el daemon hace lo que dice. La misma propuesta no se repite en
//!   24 h y una descartada no vuelve durante unos días.
//!
//! Se puede usar en un turno normal (al acabar una tarea, por ejemplo) y en las rondas, que
//! solo dejan leer y proponer. Idea de las «Suggested routine» de Grok Bot (propietario: solo
//! la idea) y del `suggest_task` de OpenClaw (MIT); sin código (ver `docs/procedencia.md`).

use omabot_proto::{SuggestionKind, now_ms};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::NewSuggestion;

/// Nombre de la herramienta (las rondas lo miran para decirle al bot si puede proponer).
pub const SUGGESTION_TOOL: &str = "suggestion_propose";

pub fn tools() -> Vec<Tool> {
    vec![suggestion_propose()]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeArgs {
    kind: String,
    title: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    bot: Option<String>,
    #[serde(default)]
    task_id: Option<uuid::Uuid>,
}

fn suggestion_propose() -> Tool {
    Tool::new(
        SUGGESTION_TOOL,
        "Propón a la persona un paso siguiente como tarjeta, que ella acepta o descarta con un \
         clic: kind=task (crear una tarea en el tablero, para `bot` si lo dices), kind=nudge (dar \
         un empujón a `bot`, que está atascado o parado) o kind=follow_up (que tú hagas un \
         seguimiento de algo que la persona dejó pendiente), o kind=resume_task (retomar una \
         tarea fallida por su task_id, si aún tiene PR abierto y worktree). No hace nada hasta que la persona \
         la acepte: no la des por hecha. No repitas propuestas: una igual en las últimas 24 h, \
         o una que la persona descartó hace poco, se rechaza. Para algo que se repite, usa \
         routine_propose.",
        json!({
            "type": "object",
            "properties": {
                "kind": {"type": "string", "enum": ["task", "nudge", "follow_up", "resume_task"]},
                "title": {"type": "string", "description": "Una línea, en imperativo (120 caracteres como mucho)."},
                "detail": {"type": "string", "description": "Qué y por qué, breve (1000 caracteres como mucho): la persona lo lee para decidir."},
                "bot": {"type": "string", "description": "Bot al que va (nombre o id): el de la tarea o el del empujón."},
                "task_id": {"type": "string", "description": "Tarea de la que hablas, si la hay."}
            },
            "required": ["kind", "title"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: ProposeArgs = parse_args(args)?;
            let resume_task = a.kind == "resume_task";
            let kind = if resume_task {
                SuggestionKind::Nudge
            } else {
                SuggestionKind::parse(&a.kind).ok_or_else(|| {
                    format!(
                        "tipo «{}» desconocido: task, nudge, follow_up o resume_task",
                        a.kind
                    )
                })?
            };
            let target = match &a.bot {
                Some(b) => Some(ctx.hub.find_bot(b).map_err(|(_, e)| e)?.id),
                None => None,
            };
            let s = ctx
                .hub
                .propose_suggestion(
                    &ctx.bot,
                    NewSuggestion {
                        kind,
                        title: a.title,
                        detail: a.detail,
                        target,
                        task_id: a.task_id,
                        resume_task,
                        skill: None,
                    },
                    now_ms(),
                )
                .map_err(|(_, e)| e)?;
            Ok(ToolOutput::text(format!(
                "Propuesta {} ({}: «{}»). Queda como tarjeta para la persona: hasta que la \
                 acepte no pasa nada.",
                s.id,
                s.kind.label(),
                s.title
            ))
            .with_data(json!({"suggestion": s})))
        },
    )
}
