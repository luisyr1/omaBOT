//! `ask_human`: preguntar a la persona cuando hace falta una decisión suya. La da la capacidad
//! `coordination`.
//!
//! La pregunta se guarda (sobrevive a reinicios), la mascota pasa a `waiting_approval` y la
//! llamada espera la respuesta (`answer_question` desde la app o `omabot answer`) o el plazo.
//! Cada pregunta caduca (`expires_in_s`) y entonces se resuelve con su respuesta segura, nunca
//! con un «sí». Con `approval` es una aprobación repetible: la persona puede «permitirla para
//! esta sesión» y las siguientes iguales se aprueban sin preguntar (ver `hub/approvals.rs`).
//!
//! Preguntas ricas (#380): con `multi` la persona marca varias opciones; con `fields`, varias
//! preguntas a la vez (un formulario, con valores por defecto) o, con `steps`, una por pantalla.
//! La respuesta llega como texto («etiqueta: valor» por línea) y, en `data.values`, campo a
//! campo. Las apps antiguas ven los campos como texto y responden con texto libre.

use std::time::Duration;

use omabot_proto::{Approval, FormField, FormFieldKind, QuestionForm, Urgency};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::{AskOptions, AskOutcome};

/// Espera por defecto y máxima de la llamada.
const ASK_DEFAULT_S: u64 = 900;
const ASK_MAX_S: u64 = 3600;
/// Tope del plazo de la pregunta (el de `hub/approvals.rs`, en segundos).
const EXPIRY_MAX_S: u64 = 7 * 24 * 3600;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalArgs {
    action: String,
    #[serde(default)]
    scope: String,
}

/// Valor por defecto de un campo: uno solo o varios (en `multi`).
#[derive(Deserialize)]
#[serde(untagged)]
enum DefaultArg {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldArgs {
    #[serde(default)]
    id: Option<String>,
    label: String,
    #[serde(default)]
    kind: Option<FormFieldKind>,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    default: Option<DefaultArg>,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    other: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskArgs {
    question: String,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    urgency: Urgency,
    #[serde(default)]
    timeout_s: Option<u64>,
    #[serde(default)]
    expires_in_s: Option<u64>,
    #[serde(default)]
    on_expiry: Option<String>,
    #[serde(default)]
    approval: Option<ApprovalArgs>,
    #[serde(default)]
    multi: bool,
    #[serde(default)]
    fields: Vec<FieldArgs>,
    #[serde(default)]
    steps: bool,
}

/// El formulario que piden los argumentos (#380), si piden uno. Las opciones de `multi` pasan a
/// su único campo; `options` y `fields` no van juntos.
fn form_from(a: &mut AskArgs) -> Result<Option<QuestionForm>, String> {
    if a.fields.is_empty() {
        if a.steps {
            return Err("steps va con fields (las preguntas de cada paso)".into());
        }
        if !a.multi {
            return Ok(None);
        }
        let options = std::mem::take(&mut a.options);
        return Ok(Some(QuestionForm {
            skippable: false,
            prompt: String::new(),
            fields: vec![FormField {
                id: "respuesta".into(),
                label: a.question.trim().to_owned(),
                kind: FormFieldKind::Multi,
                options,
                default: Vec::new(),
                optional: false,
                other: false,
            }],
            steps: false,
            values: None,
        }));
    }
    if a.multi {
        return Err("multi va con options; en fields, usa kind «multi» en el campo".into());
    }
    if !a.options.is_empty() {
        return Err("con fields, las opciones van en cada campo".into());
    }
    let fields = std::mem::take(&mut a.fields)
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let kind = f.kind.unwrap_or(if f.options.is_empty() {
                FormFieldKind::Text
            } else {
                FormFieldKind::Choice
            });
            FormField {
                id: f
                    .id
                    .map(|id| id.trim().to_owned())
                    .filter(|id| !id.is_empty())
                    .unwrap_or_else(|| format!("campo_{}", i + 1)),
                label: f.label.trim().to_owned(),
                kind,
                options: f.options.into_iter().map(|o| o.trim().to_owned()).collect(),
                default: match f.default {
                    None => Vec::new(),
                    Some(DefaultArg::One(v)) => vec![v.trim().to_owned()],
                    Some(DefaultArg::Many(v)) => {
                        v.into_iter().map(|x| x.trim().to_owned()).collect()
                    }
                }
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect(),
                optional: f.optional,
                other: f.other,
            }
        })
        .collect();
    Ok(Some(QuestionForm {
        skippable: false,
        prompt: String::new(),
        fields,
        steps: a.steps,
        values: None,
    }))
}

/// Minutos (o segundos) legibles.
fn human_secs(secs: u64) -> String {
    if secs >= 120 {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

pub fn tool() -> Tool {
    Tool::new(
        "ask_human",
        "Pregunta a la persona y espera su respuesta. Úsala solo cuando haga falta una decisión \
         humana. Puedes proponer opciones (se muestran como botones), aunque puede responder \
         otra cosa. La pregunta caduca (expires_in_s): si nadie responde a tiempo se resuelve \
         con la respuesta segura (on_expiry; por defecto «No») y debes tomarla como una \
         negativa. Si se agota tu espera (timeout_s) antes, la pregunta sigue pendiente y la \
         respuesta te llegará más tarde como un mensaje. Para aprobaciones que se repiten \
         (la misma acción sobre lo mismo), pasa approval {action, scope}: la persona puede \
         permitirlas para esta sesión y las siguientes iguales se aprueban sin preguntar. \
         Fusionar y lo que las reglas prohíben nunca se aprueba así. Para ahorrar idas y \
         vueltas: multi con options deja marcar varias; fields pregunta varias cosas a la vez \
         (un formulario, con los valores que ya sepas como default, así la persona responde de \
         un clic) y con steps las enseña una por pantalla. La respuesta llega como «etiqueta: \
         valor» por línea y, campo a campo, en values. Nunca pidas secretos así: usa \
         secret_request.",
        json!({
            "type": "object",
            "properties": {
                "question": {"type": "string", "description": "La pregunta, clara y autocontenida."},
                "options": {
                    "type": "array", "items": {"type": "string"}, "maxItems": 10,
                    "description": "Respuestas sugeridas (opcional)."
                },
                "urgency": {"type": "string", "enum": ["low", "normal", "high"], "default": "normal"},
                "timeout_s": {
                    "type": "integer", "minimum": 0, "maximum": ASK_MAX_S,
                    "description": format!("Segundos que esperas la respuesta en esta llamada (por defecto {ASK_DEFAULT_S}).")
                },
                "expires_in_s": {
                    "type": "integer", "minimum": 1, "maximum": EXPIRY_MAX_S,
                    "description": "Segundos hasta que la pregunta caduca (por defecto, el del daemon: una hora)."
                },
                "on_expiry": {
                    "type": "string",
                    "description": "Respuesta con la que se resuelve si caduca: una negativa de las opciones (nunca un «sí»). Por defecto, la primera opción negativa o «No»."
                },
                "multi": {
                    "type": "boolean",
                    "description": "Con options: la persona puede marcar varias (al menos una)."
                },
                "fields": {
                    "type": "array", "maxItems": omabot_proto::questions::MAX_FORM_FIELDS,
                    "description": "Varias preguntas a la vez (formulario). Sin options sueltas ni approval.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string", "description": "Clave en values: minúsculas, cifras y «_» (por defecto campo_1, campo_2…)."},
                            "label": {"type": "string", "description": "Lo que se pregunta en este campo."},
                            "kind": {"type": "string", "enum": ["text", "choice", "multi"], "description": "text (libre), choice (una opción) o multi (varias). Por defecto, choice si hay options y text si no."},
                            "options": {"type": "array", "items": {"type": "string"}, "maxItems": omabot_proto::questions::MAX_FORM_OPTIONS},
                            "default": {
                                "description": "Valor por defecto (el que ya sepas): un texto, o una lista en multi.",
                                "anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}}]
                            },
                            "optional": {"type": "boolean", "description": "Se puede dejar vacío."},
                            "other": {"type": "boolean", "description": "En choice o multi, admite además una respuesta propia."}
                        },
                        "required": ["label"],
                        "additionalProperties": false
                    }
                },
                "steps": {
                    "type": "boolean",
                    "description": "Con fields: una pregunta por pantalla, con Siguiente y Atrás."
                },
                "approval": {
                    "type": "object",
                    "description": "Si es una aprobación repetible: qué acción o herramienta y sobre qué alcance.",
                    "properties": {
                        "action": {"type": "string", "description": "Acción o herramienta, p. ej. «deploy_preview»."},
                        "scope": {"type": "string", "description": "Sobre qué: un repositorio, una carpeta… (opcional)."}
                    },
                    "required": ["action"],
                    "additionalProperties": false
                }
            },
            "required": ["question"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let mut a: AskArgs = parse_args(args)?;
            if a.approval.as_ref().is_some_and(|a| {
                a.action
                    .trim()
                    .eq_ignore_ascii_case(super::browser::HANDOFF_QUESTION)
            }) {
                return Err("la tarjeta de traspaso solo la crea browser_handoff".into());
            }
            let approval = a.approval.as_ref().map(|ap| Approval {
                action: ap.action.clone(),
                scope: ap.scope.clone(),
            });
            // Una tarjeta que la persona aceptaría para nada (#1768).
            if let Some(why) = ctx
                .hub
                .useless_codex_card(&ctx.bot, &a.question, approval.as_ref())
            {
                return Err(why);
            }
            let form = form_from(&mut a)?;
            if form.is_some() && a.approval.is_some() {
                return Err("una aprobación no lleva formulario (ni multi ni fields)".into());
            }
            if a.expires_in_s == Some(0) {
                return Err("expires_in_s tiene que ser al menos 1".into());
            }
            let secs = a.timeout_s.unwrap_or(ASK_DEFAULT_S).min(ASK_MAX_S);
            let opts = AskOptions {
                expires_in: a
                    .expires_in_s
                    .map(|s| Duration::from_secs(s.min(EXPIRY_MAX_S))),
                on_expiry: a.on_expiry,
                approval: a.approval.map(|ap| Approval {
                    action: ap.action,
                    scope: ap.scope,
                }),
                announce_to: None,
                form,
                authenticated_turn: ctx.authenticated_turn,
                ..Default::default()
            };
            let (q, outcome) = ctx
                .hub
                .ask_human(
                    &ctx.bot,
                    a.question,
                    a.options,
                    a.urgency,
                    Duration::from_secs(secs),
                    opts,
                )
                .await
                .map_err(|(_, m)| m)?;
            let on_expiry = q.on_expiry.clone().unwrap_or_default();
            Ok(match outcome {
                AskOutcome::Answered(answer) => {
                    // Del formulario (#380), además los valores campo a campo.
                    let values = q
                        .form
                        .as_ref()
                        .and_then(|_| ctx.hub.question(q.id).ok().flatten())
                        .and_then(|q| q.form)
                        .and_then(|f| f.values);
                    let sep = if answer.contains('\n') { "\n" } else { " " };
                    ToolOutput::text(format!("La persona responde:{sep}{answer}")).with_data(
                        json!({
                            "question_id": q.id,
                            "status": "answered",
                            "answer": answer,
                            "values": values,
                        }),
                    )
                }
                AskOutcome::Granted {
                    answer,
                    grant,
                    task_id,
                } => ToolOutput::text(format!(
                    "Aprobado sin preguntar por una concesión de {}: {answer}",
                    if task_id.is_some() {
                        "esta tarea"
                    } else {
                        "esta sesión"
                    }
                ))
                .with_data(json!({
                    "question_id": q.id,
                    "status": "answered",
                    "answer": answer,
                    "granted": true,
                    "grant_id": grant,
                })),
                AskOutcome::Expired(answer) => ToolOutput::text(format!(
                    "Nadie ha respondido a tiempo: la pregunta {} ha caducado y se resuelve como \
                     «{answer}». Tómalo como una negativa y no hagas lo que preguntabas; si aún \
                     hace falta, vuelve a preguntar más adelante.",
                    q.id
                ))
                .with_data(json!({
                    "question_id": q.id,
                    "status": "expired",
                    "answer": answer,
                })),
                AskOutcome::Pending => {
                    let left = q
                        .expires_at_ms
                        .map(|at| ((at - omabot_proto::now_ms()).max(0) / 1000) as u64)
                        .unwrap_or_default();
                    ToolOutput::text(format!(
                        "Sin respuesta tras {secs} s. La pregunta {} sigue pendiente: cuando la \
                         persona responda, te llegará como mensaje. Si nadie responde en {}, \
                         caducará y se resolverá como «{on_expiry}».",
                        q.id,
                        human_secs(left)
                    ))
                    .with_data(json!({
                        "question_id": q.id,
                        "status": "pending",
                        "expires_at_ms": q.expires_at_ms,
                        "on_expiry": on_expiry,
                    }))
                }
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::Hub;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{BotState, Event, Reply, Request};

    #[tokio::test]
    async fn asks_waits_and_gets_the_answer() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let mut events = hub.subscribe();
        let call = {
            let (hub, coordi) = (hub.clone(), coordi.clone());
            tokio::spawn(async move {
                hub.tools
                    .call_as(
                        &hub,
                        &coordi,
                        "ask_human",
                        json!({"question": "¿Fusiono el PR #7?", "options": ["Sí", "No", "Sí"],
                               "urgency": "high", "timeout_s": 10}),
                    )
                    .await
            })
        };
        let Event::QuestionAsked { question } = events.recv().await.unwrap() else {
            panic!("se esperaba question_asked")
        };
        assert_eq!(question.options, ["Sí", "No"]);
        assert_eq!(question.urgency, Urgency::High);
        assert_eq!(question.channel_id, coordi.channel_id);
        assert_eq!(
            events.recv().await.unwrap(),
            Event::BotStateChanged {
                bot_id: coordi.id,
                state: BotState::WaitingApproval
            }
        );
        let r = hub.handle(Request::ListQuestions { all: false }).await.0;
        assert_eq!(
            r,
            Reply::Questions {
                questions: vec![question.clone()]
            }
        );

        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: question.id,
                answer: " No ".into(),
                grant: None,
            })
            .await;
        let Reply::Question { question: answered } = r else {
            panic!("{r:?}")
        };
        assert_eq!(answered.answer.as_deref(), Some("No"));
        let (text, data) = ok_result(call.await.unwrap());
        assert_eq!(text, "La persona responde: No");
        assert_eq!(data["status"], "answered");
        assert!(matches!(
            events.recv().await.unwrap(),
            Event::QuestionAnswered { .. }
        ));
        assert_eq!(
            events.recv().await.unwrap(),
            Event::BotStateChanged {
                bot_id: coordi.id,
                state: BotState::Working
            }
        );
        // Ya respondida.
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: question.id,
                answer: "Sí".into(),
                grant: None,
            })
            .await;
        assert!(matches!(
            r,
            Reply::Error {
                code: omabot_proto::ErrorCode::Conflict,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn timeout_leaves_it_pending_and_validates_args() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let (text, data) = ok_result(
            hub.tools
                .call_as(
                    &hub,
                    &coordi,
                    "ask_human",
                    json!({"question": "¿Y?", "timeout_s": 0}),
                )
                .await,
        );
        assert_eq!(data["status"], "pending", "{text}");
        let r = hub.handle(Request::ListQuestions { all: false }).await.0;
        assert!(matches!(r, Reply::Questions { ref questions } if questions.len() == 1));
        for bad in [
            json!({"question": "  "}),
            json!({"question": "x", "urgency": "ya"}),
            json!({"question": "x", "options": ["a\nb"]}),
            json!({"pregunta": "x"}),
        ] {
            err_result(hub.tools.call_as(&hub, &coordi, "ask_human", bad).await);
        }
    }

    /// Lanza `ask_human` con `args` y devuelve la pregunta anunciada y la llamada en curso.
    async fn ask(
        hub: &std::sync::Arc<Hub>,
        args: Value,
    ) -> (
        omabot_proto::Question,
        tokio::task::JoinHandle<omabot_proto::Reply>,
    ) {
        let coordi = hub.test_front();
        let mut events = hub.subscribe();
        let call = {
            let hub = hub.clone();
            tokio::spawn(async move { hub.tools.call_as(&hub, &coordi, "ask_human", args).await })
        };
        loop {
            if let Event::QuestionAsked { question } = events.recv().await.unwrap() {
                return (question, call);
            }
        }
    }

    #[tokio::test]
    async fn a_form_with_defaults_is_answered_in_one_step() {
        let hub = Hub::for_tests();
        let (q, call) = ask(
            &hub,
            json!({
                "question": "¿Cómo preparo el viaje?",
                "fields": [
                    {"id": "destino", "label": "Destino", "default": "Lugo"},
                    {"id": "dias", "label": "Días", "options": ["1", "2", "3"], "default": "2"},
                    {"id": "extras", "label": "Extras", "kind": "multi",
                     "options": ["hotel", "coche"], "default": ["hotel"], "optional": true}
                ],
                "timeout_s": 10
            }),
        )
        .await;
        let form = q.form.clone().expect("formulario");
        assert_eq!(form.prompt, "¿Cómo preparo el viaje?");
        assert_eq!(form.fields[1].kind, FormFieldKind::Choice);
        assert!(q.options.is_empty(), "sin botones sueltos: {:?}", q.options);
        // Un cliente antiguo la ve entera como texto.
        assert!(
            q.question
                .starts_with("¿Cómo preparo el viaje?\n\n1. Destino"),
            "{}",
            q.question
        );
        assert!(q.question.contains("[por defecto: Lugo]"), "{}", q.question);
        // Ni 👍 ni «responder en grupo».
        assert!(omabot_proto::reaction_answer(&q, omabot_proto::REACTION_YES).is_err());
        let (r, _) = hub
            .handle(Request::AnswerQuestions {
                ids: vec![q.id],
                answer: "No".into(),
                skip_stale: false,
            })
            .await;
        assert!(matches!(r, Reply::Error { .. }), "{r:?}");
        // Valores mal puestos: sigue pendiente.
        let (r, _) = hub
            .handle(Request::AnswerForm {
                id: q.id,
                values: omabot_proto::FormValues::from([("dias".into(), vec!["9".into()])]),
            })
            .await;
        assert!(matches!(r, Reply::Error { .. }), "{r:?}");
        // Un paso: sin tocar nada, valen los valores por defecto.
        let (r, _) = hub
            .handle(Request::AnswerForm {
                id: q.id,
                values: Default::default(),
            })
            .await;
        let Reply::Question { question } = r else {
            panic!("{r:?}")
        };
        assert_eq!(
            question.answer.as_deref(),
            Some("Destino: Lugo\nDías: 2\nExtras: hotel")
        );
        let (text, data) = ok_result(call.await.unwrap());
        assert_eq!(
            text,
            "La persona responde:\nDestino: Lugo\nDías: 2\nExtras: hotel"
        );
        assert_eq!(data["values"]["dias"], json!(["2"]));
        assert_eq!(data["values"]["extras"], json!(["hotel"]));
        // Ya respondida.
        let (r, _) = hub
            .handle(Request::AnswerForm {
                id: q.id,
                values: Default::default(),
            })
            .await;
        assert!(matches!(r, Reply::Error { .. }), "{r:?}");
    }

    #[tokio::test]
    async fn old_clients_answer_forms_with_text_and_multi_works() {
        let hub = Hub::for_tests();
        let (q, call) = ask(
            &hub,
            json!({"question": "¿Qué colores?", "options": ["rojo", "azul", "verde"],
                   "multi": true, "timeout_s": 10}),
        )
        .await;
        let form = q.form.clone().unwrap();
        assert_eq!(form.fields.len(), 1);
        assert_eq!(form.fields[0].kind, FormFieldKind::Multi);
        assert_eq!(form.fields[0].options, ["rojo", "azul", "verde"]);
        // Un cliente antiguo responde con texto libre: vale.
        let (r, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "rojo y verde".into(),
                grant: None,
            })
            .await;
        assert!(matches!(r, Reply::Question { .. }), "{r:?}");
        let (text, data) = ok_result(call.await.unwrap());
        assert_eq!(text, "La persona responde: rojo y verde");
        assert!(data["values"].is_null());

        // Por pasos y marcando varias.
        let (q, call) = ask(
            &hub,
            json!({"question": "Dos cosas", "steps": true, "timeout_s": 10, "fields": [
                {"label": "¿Qué colores?", "kind": "multi", "options": ["rojo", "azul"]},
                {"label": "¿Algo más?", "optional": true}
            ]}),
        )
        .await;
        assert!(q.form.as_ref().unwrap().steps);
        let (r, _) = hub
            .handle(Request::AnswerForm {
                id: q.id,
                values: omabot_proto::FormValues::from([(
                    "campo_1".into(),
                    vec!["rojo".into(), "azul".into()],
                )]),
            })
            .await;
        assert!(matches!(r, Reply::Question { .. }), "{r:?}");
        let (_, data) = ok_result(call.await.unwrap());
        assert_eq!(data["values"]["campo_1"], json!(["rojo", "azul"]));
        assert_eq!(
            data["answer"],
            "¿Qué colores?: rojo, azul\n¿Algo más?: (nada)"
        );

        // Una pregunta normal no se responde con answer_form.
        let (q, _call) = ask(
            &hub,
            json!({"question": "¿Sí?", "options": ["Sí", "No"], "timeout_s": 10}),
        )
        .await;
        let (r, _) = hub
            .handle(Request::AnswerForm {
                id: q.id,
                values: Default::default(),
            })
            .await;
        assert!(matches!(r, Reply::Error { .. }), "{r:?}");
    }

    #[tokio::test]
    async fn bad_forms_are_rejected() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        for bad in [
            json!({"question": "x", "multi": true}),
            json!({"question": "x", "multi": true, "options": ["a"]}),
            json!({"question": "x", "steps": true}),
            json!({"question": "x", "options": ["a", "b"], "fields": [{"label": "y"}]}),
            json!({"question": "x", "fields": [{"label": "y", "options": ["a", "b"], "default": "c"}]}),
            json!({"question": "x", "fields": [{"id": "a", "label": "y"}, {"id": "a", "label": "z"}]}),
            json!({"question": "x", "fields": [{"label": "y"}], "approval": {"action": "deploy"}}),
            json!({"question": "x", "fields": [{"label": "y", "secreto": true}]}),
        ] {
            err_result(hub.tools.call_as(&hub, &coordi, "ask_human", bad).await);
        }
        let r = hub.handle(Request::ListQuestions { all: false }).await.0;
        assert!(
            matches!(r, Reply::Questions { ref questions } if questions.is_empty()),
            "{r:?}"
        );
    }
}
