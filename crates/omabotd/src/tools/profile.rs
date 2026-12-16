//! `user_profile_propose`: el bot propone mejorar el perfil de la persona (`USER.md`, #218).
//! Capacidad `memory`.
//!
//! Nunca escribe en `USER.md`: deja una propuesta pendiente (texto y motivo, redactados y con
//! límite de tamaño) que la persona acepta, edita y acepta, o rechaza desde «Sobre ti». Lo
//! aceptado lo ven todos los bots desde su siguiente turno.

use omabot_proto::{MAX_PROFILE_PROPOSAL_CHARS, MAX_PROFILE_REASON_CHARS};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};

pub fn tool() -> Tool {
    Tool::new(
        "user_profile_propose",
        "Propón añadir algo al perfil de la persona (USER.md), el que leen todos los bots: un \
         dato estable sobre ella (idioma, zona horaria, a qué se dedica, cómo prefiere que le \
         hablen). No se guarda solo: queda pendiente hasta que la persona lo acepte, lo edite o \
         lo rechace, así que no lo des por hecho. Para lo que solo te sirve a ti, usa \
         memory_add. Nunca contraseñas ni claves.",
        json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "description": format!(
                        "Lo que propones añadir, tal como quedaría en USER.md: corto, en tercera \
                         persona y una idea por propuesta ({MAX_PROFILE_PROPOSAL_CHARS} caracteres \
                         como mucho)."
                    )
                },
                "reason": {
                    "type": "string",
                    "description": format!(
                        "Por qué lo propones (de dónde lo sacas), para que la persona decida \
                         ({MAX_PROFILE_REASON_CHARS} caracteres como mucho)."
                    )
                }
            },
            "required": ["text", "reason"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                text: String,
                reason: String,
            }
            let Args { text, reason } = parse_args(args)?;
            let proposal = ctx
                .hub
                .propose_profile(&ctx.bot, &text, &reason)
                .map_err(|(_, m)| m)?;
            Ok(ToolOutput::text(format!(
                "Propuesta {} pendiente: «{}». La persona la verá en «Sobre ti» y decidirá; hasta \
                 que la acepte no estará en USER.md.",
                proposal.id, proposal.text
            ))
            .with_data(json!({ "proposal": proposal })))
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::hub::{After, Hub, TurnStatus};
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{
        Bot, CAP_COORDINATION, CAP_MEMORY, Event, ProfileProposalState, Reply, Request,
    };
    use serde_json::json;

    /// Escribe `text` en el canal directo de `bot`, corre el turno con el motor falso y
    /// devuelve su respuesta.
    async fn turn(hub: &Arc<Hub>, bot: &Bot, text: &str) -> String {
        let channel = bot.channel_id.expect("canal directo").to_string();
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel,
                text: text.into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("esperaba MessageAccepted: {reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        hub.clone().run_turn(job).await;
        match hub
            .await_turn(reply_id, std::time::Duration::from_secs(5))
            .await
            .unwrap()
            .1
        {
            TurnStatus::Done { text } => text,
            other => panic!("turno: {other:?}"),
        }
    }

    /// Criterio de aceptación de #218: lo propuesto no entra en el prompt hasta que la persona
    /// lo acepta, y lo aceptado lo ven todos los bots desde su siguiente turno (motor falso,
    /// `/system` devuelve el prompt de sistema).
    #[tokio::test]
    async fn accepted_proposal_reaches_every_bot_next_turn() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let otro = hub.test_bot("Otro", &[]);
        let mut events = hub.subscribe();

        let (text, data) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &lumi,
                    "user_profile_propose",
                    json!({"text": "Vive en Lugo.", "reason": "Lo dijo al hablar del tiempo."}),
                )
                .await,
        );
        assert!(text.contains("pendiente"), "{text}");
        assert_eq!(data["proposal"]["state"], "pending");
        assert_eq!(data["proposal"]["bot_id"], lumi.id.to_string());
        let id = data["proposal"]["id"].as_str().unwrap().parse().unwrap();
        assert!(matches!(
            events.try_recv(),
            Ok(Event::ProfileProposalChanged { proposal })
                if proposal.id == id && proposal.state == ProfileProposalState::Pending
        ));

        // Pendiente: ningún bot lo ve.
        for bot in [&lumi, &otro] {
            let system = turn(&hub, bot, "/system").await;
            assert!(!system.contains("Lugo"), "{system}");
        }

        // Aceptada (editada por la persona): entra en el siguiente turno de todos.
        let reply = hub
            .handle(Request::AcceptProfileProposal {
                id,
                edited_text: Some("Vive en Lugo (Galicia).".into()),
            })
            .await
            .0;
        assert!(
            matches!(reply, Reply::ProfileProposalAccepted { .. }),
            "{reply:?}"
        );
        for bot in [&lumi, &otro] {
            let system = turn(&hub, bot, "/system").await;
            assert!(system.contains("## Sobre la persona (USER.md)"), "{system}");
            assert!(system.contains("Vive en Lugo (Galicia)."), "{system}");
        }
    }

    #[tokio::test]
    async fn needs_the_memory_capability_and_valid_args() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        assert!(coordi.capabilities.iter().any(|c| c == CAP_COORDINATION));
        let e = err_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "user_profile_propose",
                    json!({"text": "x", "reason": "y"}),
                )
                .await,
        );
        assert!(e.contains("capacidad"), "{e}");

        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        for args in [
            json!({"text": "x"}),
            json!({"text": "x", "reason": "y", "bot": coordi.id.to_string()}),
        ] {
            let e = err_result(
                hub.tools
                    .call_as(&hub, &lumi, "user_profile_propose", args)
                    .await,
            );
            assert!(e.contains("argumentos inválidos"), "{e}");
        }
        let e = err_result(
            hub.tools
                .call_as(
                    &hub,
                    &lumi,
                    "user_profile_propose",
                    json!({"text": " ", "reason": "y"}),
                )
                .await,
        );
        assert!(e.contains("vacío"), "{e}");
        assert!(hub.profile_proposals(true).unwrap().is_empty());
    }
}
