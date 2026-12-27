//! Qué se puede decidir desde un cliente ligero (el panel de la barra, #92) sin abrir la app.
//!
//! Solo permisos del motor, que el puente ya clasifica con la entrada original
//! (`tools/quick_permission.rs`). Las preguntas de los bots se contestan en la app: su texto lo
//! escribe el bot y no hay forma fiable de saber qué se está concediendo al responder. Es una
//! guía para el cliente, no una autorización: responder pasa por `answer_question`, con las
//! comprobaciones de siempre.

use omabot_proto::{ApprovalRisk, Question, QuestionAudience, QuestionState, QuickAnswer};

use crate::tools::engine_approval::{ALLOW, DENY};

/// `source` es la de su tarjeta en la bandeja.
pub(super) fn quick_answer(q: &Question, source: &str) -> QuickAnswer {
    let Some(e) = &q.explain else {
        return QuickAnswer::Open;
    };
    if source != "engine"
        || q.state != QuestionState::Pending
        || q.audience != QuestionAudience::Human
        || q.secret.is_some()
        || q.form.is_some()
        || q.options != [ALLOW, DENY]
        || e.unclassified
    {
        return QuickAnswer::Open;
    }
    match e.quick {
        // Lo guardado no basta para permitir algo de riesgo alto.
        QuickAnswer::Decide if e.risk >= ApprovalRisk::High => QuickAnswer::Deny,
        quick => quick,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{Approval, ApprovalExplain, now_ms};
    use uuid::Uuid;

    fn permission(change: impl FnOnce(&mut Question, &mut ApprovalExplain)) -> Question {
        let mut q: Question = serde_json::from_value(serde_json::json!({
            "id": Uuid::now_v7(), "bot_id": Uuid::now_v7(), "question": "Lince quiere usar Bash",
            "options": [ALLOW, DENY], "state": "pending", "created_at_ms": now_ms(),
        }))
        .unwrap();
        q.approval = Some(Approval {
            action: "tool:Bash".into(),
            scope: "cargo test".into(),
        });
        let mut e = ApprovalExplain {
            tool: "Bash".into(),
            request: "cargo test".into(),
            groupable: true,
            quick: QuickAnswer::Decide,
            ..Default::default()
        };
        change(&mut q, &mut e);
        q.explain = Some(e);
        q
    }

    #[test]
    fn only_pending_engine_permissions_keep_what_the_bridge_said() {
        let quick = |q: &Question| quick_answer(q, "engine");
        assert_eq!(quick(&permission(|_, _| {})), QuickAnswer::Decide);
        for q in [
            permission(|_, e| e.risk = ApprovalRisk::High),
            permission(|_, e| e.quick = QuickAnswer::Deny),
        ] {
            assert_eq!(quick(&q), QuickAnswer::Deny, "{q:?}");
        }
        for q in [
            permission(|_, e| e.quick = QuickAnswer::Open),
            permission(|_, e| e.unclassified = true),
            permission(|q, _| q.options.push("Siempre".into())),
            permission(|q, _| q.audience = QuestionAudience::Coordinator),
            permission(|q, _| q.state = QuestionState::Expired),
        ] {
            assert_eq!(quick(&q), QuickAnswer::Open, "{q:?}");
        }
        for source in [
            "ask_human",
            "approval",
            "worktree_setup",
            "secret_request",
            "form",
        ] {
            assert_eq!(
                quick_answer(&permission(|_, _| {}), source),
                QuickAnswer::Open
            );
        }
        // Una pregunta de un bot no trae explicación, la redacte como la redacte.
        let mut question = permission(|_, _| {});
        question.explain = None;
        assert_eq!(quick_answer(&question, "engine"), QuickAnswer::Open);
    }
}
