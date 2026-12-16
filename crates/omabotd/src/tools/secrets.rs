//! `secret_request` y `secret_list` (#340), con la capacidad `secrets` (nunca por defecto).
//!
//! `secret_request` pide a la persona un secreto con una tarjeta de campo enmascarado; el
//! valor va directo al llavero y el bot solo recibe «guardado como `$NOMBRE`». Desde su
//! siguiente turno lo tiene como variable de entorno en las órdenes que ejecute. Ver
//! `hub/botsecrets.rs`.

use std::time::Duration;

use omabot_proto::{
    MAX_SECRET_PURPOSE_CHARS, MAX_SECRET_SCOPE_CHARS, SecretAsk, Urgency, secret_name_error,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::{AskOptions, AskOutcome};

/// Espera por defecto y máxima de la llamada.
const WAIT_DEFAULT_S: u64 = 900;
const WAIT_MAX_S: u64 = 3600;
/// Plazo por defecto de la petición (la persona puede tardar en tener la clave a mano).
const EXPIRY_DEFAULT_S: u64 = 24 * 3600;
const EXPIRY_MAX_S: u64 = 7 * 24 * 3600;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestArgs {
    name: String,
    purpose: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    timeout_s: Option<u64>,
    #[serde(default)]
    expires_in_s: Option<u64>,
}

pub fn tools() -> Vec<Tool> {
    vec![request_tool(), list_tool()]
}

fn request_tool() -> Tool {
    Tool::new(
        "secret_request",
        "Pide a la persona un secreto (una clave de API, un token, una contraseña) con una \
         tarjeta privada: ella lo escribe en un campo enmascarado y omaBOT lo guarda en el \
         llavero del sistema. Tú nunca ves el valor: recibes «guardado como $NOMBRE» y, desde tu \
         siguiente turno, la variable de entorno NOMBRE en las órdenes que ejecutes. Úsala en \
         vez de pedir que te peguen una clave en el chat. Si ya tenías un secreto con ese \
         nombre, el nuevo lo sustituye. Si se agota tu espera (timeout_s), la petición sigue \
         pendiente y te llegará el aviso como mensaje.",
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Nombre de la variable de entorno, en mayúsculas: «NOTION_TOKEN». No puede pisar variables del sistema, de git ni de los motores."
                },
                "purpose": {"type": "string", "description": "Para qué lo necesitas, en una frase que entienda la persona."},
                "scope": {"type": "string", "description": "Dónde se usará: el servicio, el dominio o la cuenta (opcional)."},
                "timeout_s": {
                    "type": "integer", "minimum": 0, "maximum": WAIT_MAX_S,
                    "description": format!("Segundos que esperas en esta llamada (por defecto {WAIT_DEFAULT_S}).")
                },
                "expires_in_s": {
                    "type": "integer", "minimum": 1, "maximum": EXPIRY_MAX_S,
                    "description": "Segundos hasta que la petición caduca sin respuesta (por defecto, un día)."
                }
            },
            "required": ["name", "purpose"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: RequestArgs = parse_args(args)?;
            let name = a.name.trim().to_owned();
            if let Some(why) = secret_name_error(&name) {
                return Err(why);
            }
            let purpose = a.purpose.trim().to_owned();
            if purpose.is_empty() {
                return Err("di para qué lo necesitas (purpose)".into());
            }
            if purpose.chars().count() > MAX_SECRET_PURPOSE_CHARS {
                return Err(format!(
                    "purpose no puede pasar de {MAX_SECRET_PURPOSE_CHARS} caracteres"
                ));
            }
            let scope = a.scope.trim().to_owned();
            if scope.chars().count() > MAX_SECRET_SCOPE_CHARS || scope.contains('\n') {
                return Err(format!(
                    "scope es una línea de {MAX_SECRET_SCOPE_CHARS} caracteres como mucho"
                ));
            }
            if a.expires_in_s == Some(0) {
                return Err("expires_in_s tiene que ser al menos 1".into());
            }
            let replaces = ctx
                .hub
                .list_bot_secrets(ctx.bot.id)
                .map_err(|(_, m)| m)?
                .iter()
                .any(|s| s.name == name);
            let mut question = format!("{} te pide el secreto ${name}: {purpose}", ctx.bot.name);
            if !scope.is_empty() {
                question.push_str(&format!(" (para {scope})"));
            }
            if replaces {
                question.push_str(". Ya tiene uno con ese nombre: el nuevo lo sustituye");
            }
            let secs = a.timeout_s.unwrap_or(WAIT_DEFAULT_S).min(WAIT_MAX_S);
            let opts = AskOptions {
                expires_in: Some(Duration::from_secs(
                    a.expires_in_s.unwrap_or(EXPIRY_DEFAULT_S).min(EXPIRY_MAX_S),
                )),
                no_grant: true,
                secret: Some(SecretAsk {
                    name: name.clone(),
                    purpose,
                    scope,
                }),
                ..Default::default()
            };
            let (q, outcome) = ctx
                .hub
                .ask_human(
                    &ctx.bot,
                    question,
                    Vec::new(),
                    Urgency::Normal,
                    Duration::from_secs(secs),
                    opts,
                )
                .await
                .map_err(|(_, m)| m)?;
            Ok(match outcome {
                AskOutcome::Answered(answer)
                    if answer == crate::hub::secret_saved_answer(&name) =>
                {
                    ToolOutput::text(format!(
                        "La persona lo ha guardado en el llavero: {answer}. Lo tendrás como \
                         variable de entorno ${name} en las órdenes de tu próximo turno (en este \
                         todavía no). No imprimas su valor."
                    ))
                    .with_data(json!({"question_id": q.id, "status": "saved", "name": name}))
                }
                AskOutcome::Answered(answer) | AskOutcome::Granted { answer, .. } => {
                    ToolOutput::text(format!(
                        "La persona no te ha dado el secreto ${name}: «{answer}». No insistas \
                         ni lo pidas por el chat; sigue sin él o explícale qué no puedes hacer."
                    ))
                    .with_data(json!({"question_id": q.id, "status": "refused", "name": name}))
                }
                AskOutcome::Expired(_) => ToolOutput::text(format!(
                    "Nadie ha dado el secreto ${name} a tiempo y la petición ha caducado. Sigue \
                     sin él; si aún hace falta, vuelve a pedirlo más adelante."
                ))
                .with_data(json!({"question_id": q.id, "status": "expired", "name": name})),
                AskOutcome::Pending => ToolOutput::text(format!(
                    "La petición del secreto ${name} sigue pendiente (pregunta {}). Cuando la \
                     persona lo guarde te llegará «guardado como ${name}» como mensaje y lo \
                     tendrás como variable de entorno en tu siguiente turno.",
                    q.id
                ))
                .with_data(json!({
                    "question_id": q.id,
                    "status": "pending",
                    "name": name,
                    "expires_at_ms": q.expires_at_ms,
                })),
            })
        },
    )
}

fn list_tool() -> Tool {
    Tool::new(
        "secret_list",
        "Lista tus secretos guardados: el nombre de cada variable de entorno, para qué es y \
         dónde se usa. Nunca devuelve valores.",
        json!({"type": "object", "properties": {}, "additionalProperties": false}),
        |ctx: ToolCtx, _args: Value| async move {
            let list = ctx.hub.list_bot_secrets(ctx.bot.id).map_err(|(_, m)| m)?;
            let text = if list.is_empty() {
                "No tienes ningún secreto guardado. Pídelo con secret_request.".to_owned()
            } else {
                let mut out = String::from("Tus secretos (variables de entorno):");
                for s in &list {
                    out.push_str(&format!("\n- ${}", s.name));
                    if !s.purpose.is_empty() {
                        out.push_str(&format!(": {}", s.purpose));
                    }
                    if !s.scope.is_empty() {
                        out.push_str(&format!(" ({})", s.scope));
                    }
                }
                out
            };
            Ok(ToolOutput::text(text).with_data(json!({ "secrets": list })))
        },
    )
}
