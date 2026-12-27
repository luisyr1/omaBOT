//! Tarjetas para decidir desde un complemento de escritorio (#92) y `omabot decidir`.
//!
//! La clasificación (`AttentionItem.quick`) la hace el daemon. Aquí se prepara lo que se enseña,
//! con una huella de todo ello, y al decidir se vuelve a leer: si ya no espera, ha caducado o ha
//! cambiado, no se responde nada. La decisión sale por `answer_question`, como en la app o en
//! `omabot answer`, y nunca concede para la sesión ni para siempre.

use std::time::{Duration, Instant};

use omabot_proto::{
    ApprovalEffect, ApprovalRisk, AttentionItem, AttentionKind, BotId, ErrorCode, Question,
    QuestionId, QuestionState, QuickAnswer, Reply, Request, ServerMessage, now_ms,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{Conn, Res};

/// Lo que cabe en un panel. Lo que pase de aquí se recorta y ya no se puede permitir desde él.
const MAX_ACTION: usize = 1200;
const MAX_ACTION_LINES: usize = 30;
const MAX_TEXT: usize = 300;
const MAX_WARNINGS: usize = 6;
/// Lo que se espera a un daemon que no contesta.
const LIMIT: Duration = Duration::from_secs(5);
/// Se envió, pero no se sabe si llegó (como `omabot say`).
const UNCONFIRMED: u8 = 75;

const ALLOW: &str = "Permitir";
const DENY: &str = "Denegar";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Card {
    pub id: String,
    pub bot_id: Option<BotId>,
    /// `approval` o `question`.
    kind: &'static str,
    /// Qué se puede hacer sin abrir la app: `open` (nada), `deny` o `decide`.
    can: QuickAnswer,
    /// La orden, la ruta, el destino y el cambio, o la pregunta.
    action: String,
    /// Falta algo de lo que habría que leer.
    clipped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    /// Qué se le pide a una página de internet.
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    /// Carpeta en la que se ejecutaría una orden.
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    /// `None` si no está clasificado.
    #[serde(skip_serializing_if = "Option::is_none")]
    risk: Option<ApprovalRisk>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effect: Option<ApprovalEffect>,
    /// La tarea y lo que dice el bot: nada de esto lo ha comprobado omaBOT.
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    said: Option<String>,
    /// Por qué se pregunta.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
    /// Respuestas que sugiere una pregunta. Solo para leerlas: se contesta en la app.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    options: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_ms: Option<i64>,
    /// Huella de todo lo anterior: `omabot decidir` la exige.
    view: String,
}

/// Recorta por caracteres y líneas. Anota en `clipped` si ha quitado algo.
fn fit(text: &str, chars: usize, lines: usize, clipped: &mut bool) -> String {
    let text = text.trim_end();
    let mut end = text.len();
    if let Some((i, _)) = text.char_indices().nth(chars) {
        end = i;
    }
    if let Some((i, _)) = text.match_indices('\n').nth(lines - 1) {
        end = end.min(i);
    }
    if end == text.len() {
        return text.to_owned();
    }
    *clipped = true;
    format!("{}…", &text[..end])
}

impl Card {
    fn new(item: &AttentionItem, q: &Question) -> Self {
        let mut clipped = false;
        let mut can = item.quick;
        let mut card = Self {
            id: q.id.to_string(),
            bot_id: item.bot_id,
            kind: if item.kind == AttentionKind::Approval {
                "approval"
            } else {
                "question"
            },
            can,
            action: String::new(),
            clipped: false,
            summary: None,
            prompt: None,
            cwd: None,
            risk: None,
            effect: None,
            task: None,
            said: None,
            why: None,
            warnings: Vec::new(),
            options: Vec::new(),
            expires_at_ms: q.expires_at_ms,
            view: String::new(),
        };
        if let Some(e) = &q.explain {
            let mut line = |text: &str| {
                (!text.trim().is_empty()).then(|| fit(text, MAX_TEXT, 6, &mut clipped))
            };
            card.summary = line(&e.summary);
            card.task = line(e.task_title.as_deref().unwrap_or_default());
            card.said = line(e.description.as_deref().unwrap_or_default());
            card.why = line(&e.why);
            card.warnings = e.warnings.iter().filter_map(|w| line(w)).collect();
            card.prompt = line(e.prompt.as_deref().unwrap_or_default());
            card.cwd = line(e.cwd.as_deref().unwrap_or_default());
            clipped |= card.warnings.len() > MAX_WARNINGS;
            card.warnings.truncate(MAX_WARNINGS);
            card.risk = (!e.unclassified).then_some(e.risk);
            card.effect = e.effect;
            card.action = fit(&e.request, MAX_ACTION, MAX_ACTION_LINES, &mut clipped);
        } else {
            // Como en la bandeja: redactado por el daemon.
            let text = item.detail.as_deref().unwrap_or(&item.title);
            card.action = fit(text, MAX_ACTION, MAX_ACTION_LINES, &mut clipped);
            if card.kind == "question" {
                card.options = q
                    .options
                    .iter()
                    .map(|o| fit(o, MAX_TEXT, 1, &mut clipped))
                    .collect();
            }
        }
        // Las preguntas se contestan en la app, diga lo que diga el campo.
        if card.kind != "approval" {
            can = QuickAnswer::Open;
        }
        // Negarse a lo que no se ve entero es seguro. Permitirlo, no.
        if clipped && can == QuickAnswer::Decide {
            can = QuickAnswer::Deny;
        }
        card.can = can;
        card.clipped = clipped;
        // serde_json escribe los campos siempre en el mismo orden.
        let seen = serde_json::to_vec(&card).unwrap_or_default();
        card.view = format!("{:x}", Sha256::digest(seen));
        card
    }
}

/// Las tarjetas de lo que espera, en el orden de la bandeja.
pub(crate) fn cards(items: &[AttentionItem], questions: &[Question]) -> Vec<Card> {
    items
        .iter()
        .filter(|i| matches!(i.kind, AttentionKind::Approval | AttentionKind::Question))
        .filter_map(|i| {
            let id: QuestionId = i.ref_id.as_deref()?.parse().ok()?;
            Some(Card::new(i, questions.iter().find(|q| q.id == id)?))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Allow,
    Deny,
}

/// En qué ha quedado. Los clientes tratan uno que no conozcan como `unknown`.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
enum Outcome {
    /// Respondida ahora, con esto.
    Done { answer: String },
    /// Ya la había resuelto otro.
    Gone {
        #[serde(skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    },
    /// Caducó: no se ha enviado nada.
    Expired,
    /// Ya no es lo que se había visto: no se ha enviado nada.
    Changed,
    /// Esto se decide en la app.
    App,
    /// No se ha enviado nada: omaBOT no contesta.
    Offline,
    /// Se envió, pero no se sabe si llegó.
    Unknown,
}

const USAGE: &str = "uso: omabot decidir ID --vista HUELLA permitir|denegar";

fn parse(args: &[String]) -> Res<(QuestionId, String, Choice)> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let [id, "--vista", view, choice @ ..] = args.as_slice() else {
        return Err(USAGE.into());
    };
    // El id entero: uno corto podría ser de otra.
    let id = id.parse().map_err(|_| USAGE.to_owned())?;
    let choice = match choice {
        ["permitir"] => Choice::Allow,
        ["denegar"] => Choice::Deny,
        _ => return Err(USAGE.into()),
    };
    Ok((id, (*view).to_owned(), choice))
}

/// `omabot decidir`. Siempre escribe una línea JSON con el resultado.
pub(crate) fn run(args: &[String]) -> Res<u8> {
    let (id, view, choice) = parse(args)?;
    let outcome = decide(id, &view, choice);
    println!(
        "{}",
        serde_json::to_string(&outcome).map_err(|e| e.to_string())?
    );
    Ok(match outcome {
        Outcome::Done { .. } => 0,
        Outcome::Unknown => UNCONFIRMED,
        _ => 1,
    })
}

/// Lo que se respondería con `choice`, si la tarjeta lo admite.
fn answer_for(card: &Card, q: &Question, choice: Choice) -> Option<&'static str> {
    let answer = match (choice, card.can) {
        (Choice::Allow, QuickAnswer::Decide) => ALLOW,
        (Choice::Deny, QuickAnswer::Decide | QuickAnswer::Deny) => DENY,
        _ => return None,
    };
    (card.kind == "approval" && q.options.iter().any(|o| o == answer)).then_some(answer)
}

fn decide(id: QuestionId, view: &str, choice: Choice) -> Outcome {
    let look = || -> Res<_> {
        let mut c = Conn::open_until(Some(Instant::now() + LIMIT))?;
        let Reply::Attention { items, .. } = c.request(Request::Attention)? else {
            return Err("respuesta inesperada a attention".into());
        };
        let questions = crate::list_questions(&mut c, false)?;
        Ok((c, items, questions))
    };
    let Ok((mut c, items, questions)) = look() else {
        return Outcome::Offline;
    };
    let Some(q) = questions.iter().find(|q| q.id == id) else {
        return how_it_ended(&mut c, id);
    };
    if q.expires_at_ms.is_some_and(|until| until <= now_ms()) {
        return Outcome::Expired;
    }
    let cards = cards(&items, &questions);
    let Some(card) = cards.iter().find(|card| card.id == id.to_string()) else {
        return Outcome::Changed;
    };
    if card.view != view {
        return Outcome::Changed;
    }
    let Some(answer) = answer_for(card, q, choice) else {
        return Outcome::App;
    };

    let mut lost = false;
    let mut refused = None;
    let sent = c.request_with_reader(
        Request::AnswerQuestion {
            id,
            answer: answer.into(),
            grant: None,
        },
        |c| {
            let message = c.read().inspect_err(|_| lost = true)?;
            if let ServerMessage::Reply {
                reply: Reply::Error { code, .. },
                ..
            } = &message
            {
                refused = Some(*code);
            }
            Ok(message)
        },
    );
    match (sent, refused) {
        (Ok(Reply::Question { question }), _) => Outcome::Done {
            answer: question.answer.unwrap_or_else(|| answer.into()),
        },
        (Err(_), Some(ErrorCode::Conflict | ErrorCode::NotFound)) => how_it_ended(&mut c, id),
        // El daemon no quiere que lo decida este cliente (ADR 0007): no se insiste.
        (Err(_), Some(ErrorCode::Forbidden | ErrorCode::BadRequest)) => Outcome::App,
        (Err(_), None) if !lost => Outcome::Offline,
        _ => Outcome::Unknown,
    }
}

/// Cómo acabó una pregunta que ya no espera.
fn how_it_ended(c: &mut Conn, id: QuestionId) -> Outcome {
    c.deadline = Some(Instant::now() + LIMIT);
    let ended = crate::list_questions(c, true)
        .ok()
        .and_then(|all| all.into_iter().find(|q| q.id == id));
    match ended {
        Some(q) if q.state == QuestionState::Expired => Outcome::Expired,
        Some(q) => Outcome::Gone { answer: q.answer },
        None => Outcome::Gone { answer: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::ApprovalExplain;

    fn pair(kind: AttentionKind, quick: QuickAnswer) -> (AttentionItem, Question) {
        let id = "018f0000-0000-7000-8000-000000000001";
        let options = if kind == AttentionKind::Approval {
            vec![ALLOW, DENY]
        } else {
            vec!["Azul", "Verde"]
        };
        let q = serde_json::from_value(serde_json::json!({
            "id": id, "bot_id": "018f0000-0000-7000-8000-000000000002", "question": "¿Qué color?",
            "options": options, "state": "pending", "created_at_ms": 1, "expires_at_ms": 9,
        }))
        .unwrap();
        let mut item = AttentionItem::new(format!("question:{id}"), kind, "Título", 1);
        item.ref_id = Some(id.into());
        item.detail = Some("Lo que cuenta la bandeja".into());
        item.quick = quick;
        (item, q)
    }

    fn permission(change: impl FnOnce(&mut ApprovalExplain)) -> Card {
        let (item, mut q) = pair(AttentionKind::Approval, QuickAnswer::Decide);
        let mut e = ApprovalExplain {
            request: "ls docs".into(),
            summary: "Enumera el contenido de «docs».".into(),
            ..Default::default()
        };
        change(&mut e);
        q.explain = Some(e);
        cards(&[item], &[q]).remove(0)
    }

    #[test]
    fn anything_shown_changes_the_view_and_anything_cut_cannot_be_allowed() {
        let base = permission(|_| {});
        assert_eq!((base.can, base.clipped), (QuickAnswer::Decide, false));
        assert_eq!(base.view, permission(|_| {}).view);
        for other in [
            permission(|e| e.request = "ls docs ".to_owned() + "~"),
            permission(|e| e.risk = ApprovalRisk::Medium),
            permission(|e| e.why = "otra regla".into()),
            permission(|e| e.warnings = vec!["va a internet".into()]),
        ] {
            assert_ne!(base.view, other.view, "{other:?}");
        }
        for cut in [
            permission(|e| e.request = "ñ".repeat(MAX_ACTION + 1)),
            permission(|e| e.request = "x\n".repeat(MAX_ACTION_LINES) + "rm"),
            permission(|e| e.warnings = vec!["a".into(); MAX_WARNINGS + 1]),
            permission(|e| e.warnings = vec!["a".repeat(MAX_TEXT + 1)]),
        ] {
            assert_eq!((cut.can, cut.clipped), (QuickAnswer::Deny, true));
        }
        let exact = permission(|e| e.request = "ñ".repeat(MAX_ACTION));
        assert_eq!(exact.can, QuickAnswer::Decide);
    }

    #[test]
    fn only_what_the_daemon_allows_gets_an_answer() {
        use AttentionKind::{Approval, Question};
        use Choice::{Allow, Deny as No};
        use QuickAnswer::{Decide, Deny, Open};
        for (kind, quick, choice, expected) in [
            (Approval, Decide, Allow, Some("Permitir")),
            (Approval, Decide, No, Some("Denegar")),
            (Approval, Deny, Allow, None),
            (Approval, Deny, No, Some("Denegar")),
            (Approval, Open, Allow, None),
            (Approval, Open, No, None),
            // Una pregunta no se contesta aquí ni aunque el daemon dijera que sí.
            (Question, Decide, Allow, None),
            (Question, Decide, No, None),
        ] {
            let (item, mut q) = pair(kind, quick);
            if kind == Question {
                q.options = vec![ALLOW.into(), DENY.into()];
            }
            let card = cards(&[item], std::slice::from_ref(&q)).remove(0);
            assert_eq!(
                answer_for(&card, &q, choice),
                expected,
                "{kind:?} {quick:?}"
            );
        }
    }

    #[test]
    fn what_opens_in_the_app_shows_only_the_redacted_text_of_the_inbox() {
        let (item, q) = pair(AttentionKind::Question, QuickAnswer::Open);
        let card = cards(&[item], &[q]).remove(0);
        assert_eq!(card.action, "Lo que cuenta la bandeja");
        assert_eq!(card.options, ["Azul", "Verde"]);
        // Un daemon anterior no manda `quick`: vale como `open`.
        let old: AttentionItem = serde_json::from_value(serde_json::json!({
            "key": "k", "kind": "approval", "title": "t", "created_at_ms": 0
        }))
        .unwrap();
        assert_eq!(old.quick, QuickAnswer::Open);
    }

    #[test]
    fn arguments_are_strict() {
        let parse = |args: &str| parse(&args.split(' ').map(str::to_owned).collect::<Vec<_>>());
        let id = "018f0000-0000-7000-8000-000000000001";
        assert!(parse(&format!("{id} --vista abc permitir")).is_ok());
        for bad in [
            "00000001 --vista abc permitir".to_owned(),
            format!("{id} permitir"),
            format!("{id} --vista abc"),
            format!("{id} --vista abc siempre"),
            format!("{id} --vista abc permitir siempre"),
            format!("{id} --vista abc opcion 1"),
            format!("{id} --vista abc texto"),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }
}
