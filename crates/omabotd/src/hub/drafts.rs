//! Borradores de lo que un bot enviaría en nombre de la persona (#346).
//!
//! - **Cuándo.** Una herramienta que publica fuera con la cuenta de la persona (hoy,
//!   `issue_create` y `pr_review` por número de PR) mira el origen
//!   del turno ([`Hub::outward_draft_origin`]). Si no lo ha lanzado la persona ni otro bot
//!   (una rutina, una ronda, un suceso de la forja, una reanudación, un aviso del daemon), no
//!   publica: guarda un borrador y se lo dice al bot.
//! - **Bandeja.** Cada borrador abierto es un elemento `draft` de «Te necesita» con «Enviar» y
//!   «Descartar». Se puede editar antes de enviar.
//! - **Enviar** ([`Hub::send_draft`]) publica exactamente el título y el texto que manda la UI
//!   (lo que la persona ha revisado), no lo guardado. Si la forja falla, el borrador queda
//!   `failed` (sigue en la bandeja) con el error. Dos envíos a la vez del mismo borrador: el
//!   segundo recibe `conflict`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use omabot_forge::{NewReviewComment, PullRequest, ReviewAction};
use omabot_proto::{
    Bot, Draft, DraftId, DraftKind, DraftState, ErrorCode, Event, MAX_DRAFT_BODY_CHARS,
    MAX_DRAFT_TITLE_CHARS, MAX_PENDING_DRAFTS_PER_BOT, TaskId, TurnOrigin, now_ms,
};
use serde_json::{Value, json};

use super::{Failure, Hub, bad, lock, not_found};

/// Borradores que se están enviando ahora mismo (para no publicarlos dos veces).
#[derive(Default)]
pub(crate) struct DraftSending(Mutex<HashSet<DraftId>>);

/// Quita el borrador de los que se están enviando al acabar (también si se aborta).
struct SendingGuard<'a> {
    hub: &'a Hub,
    id: DraftId,
}

impl Drop for SendingGuard<'_> {
    fn drop(&mut self) {
        lock(&self.hub.drafts_sending.0).remove(&self.id);
    }
}

/// Lo que una herramienta quiere publicar fuera.
pub(crate) struct NewDraft {
    pub kind: DraftKind,
    pub target: String,
    pub title: String,
    pub body: String,
    pub payload: Value,
}

/// Texto que se le devuelve al bot cuando su envío queda como borrador.
pub(crate) fn draft_notice(d: &Draft) -> String {
    let origin = d
        .origin
        .map(|o| format!(" (este turno lo lanzó {})", o.label()))
        .unwrap_or_default();
    format!(
        "No se ha publicado nada: lo que sale con la cuenta de la persona sin que ella lo haya \
         pedido en el chat{origin} queda como borrador ({}) en su bandeja. Ella lo revisa y lo \
         envía o lo descarta; no lo vuelvas a intentar ni lo publiques por otro camino. Si \
         importa, menciónalo en tu mensaje.",
        d.id
    )
}

impl Hub {
    /// Si lo que `bot` publicaría fuera tiene que quedar como borrador, el origen del turno
    /// que lo pide: lo que no lanzan la persona ni otro bot. Fuera de un turno (o sin origen
    /// conocido), `None`: se publica como siempre. Un turno en marcha del que no se apuntó el
    /// origen cuenta como del daemon: borrador (#1665).
    pub(crate) fn outward_draft_origin(&self, bot_id: omabot_proto::BotId) -> Option<TurnOrigin> {
        let info = self.turn_info(bot_id);
        if info.unknown {
            return Some(TurnOrigin::System);
        }
        info.origin
            .filter(|o| !matches!(o, TurnOrigin::Person | TurnOrigin::Bot))
    }

    /// Guarda un borrador nuevo de `bot` y avisa (bandeja y `draft_changed`).
    pub(crate) fn create_draft(&self, bot: &Bot, new: NewDraft) -> Result<Draft, Failure> {
        let title = new.title.trim().to_owned();
        let body = new.body.trim().to_owned();
        check_texts(new.kind, &title, &body)?;
        let open = self.dbx(|s| s.open_drafts(bot.id))?;
        if open >= MAX_PENDING_DRAFTS_PER_BOT {
            return Err(bad(format!(
                "ya hay {open} borradores tuyos esperando a la persona: no publiques más hasta \
                 que los revise"
            )));
        }
        let draft = Draft {
            id: omabot_store::new_id(),
            bot_id: bot.id,
            kind: new.kind,
            target: new.target,
            title: self.redact(&title),
            body: self.redact(&body),
            payload: new.payload,
            state: DraftState::Pending,
            origin: self.turn_info(bot.id).origin,
            result: None,
            created_at_ms: now_ms(),
            decided_at_ms: None,
        };
        self.dbx(|s| s.insert_draft(&draft))?;
        tracing::info!(bot = %bot.id, draft = %draft.id, kind = draft.kind.as_str(),
            "envío en nombre de la persona: queda como borrador");
        self.record_notice(
            bot.id,
            &format!(
                "Borrador ({}) para {}: queda en la bandeja hasta que la persona lo envíe o lo \
                 descarte.",
                draft.kind.label(),
                draft.target
            ),
        );
        self.emit(Event::DraftChanged {
            draft: Box::new(draft.clone()),
        });
        Ok(draft)
    }

    /// Borradores abiertos (o todos).
    pub(crate) fn list_drafts(&self, all: bool) -> Result<Vec<Draft>, Failure> {
        self.dbx(|s| s.list_drafts(!all))
    }

    fn open_draft(&self, id: DraftId) -> Result<Draft, Failure> {
        let d = self
            .dbx(|s| s.get_draft(id))?
            .ok_or_else(|| not_found(format!("no existe el borrador {id}")))?;
        if !d.state.is_open() {
            return Err((
                ErrorCode::Conflict,
                format!("ese borrador ya está {}", state_label(d.state)),
            ));
        }
        Ok(d)
    }

    /// La persona descarta un borrador.
    pub(crate) fn discard_draft(&self, id: DraftId) -> Result<Draft, Failure> {
        self.open_draft(id)?;
        if lock(&self.drafts_sending.0).contains(&id) {
            return Err((ErrorCode::Conflict, "ese borrador se está enviando".into()));
        }
        let d = self
            .dbx(|s| s.decide_draft(id, DraftState::Discarded, None, None, now_ms()))?
            .ok_or_else(|| {
                (
                    ErrorCode::Conflict,
                    "ese borrador ya está cerrado".to_owned(),
                )
            })?;
        tracing::info!(draft = %id, "borrador descartado");
        self.emit(Event::DraftChanged {
            draft: Box::new(d.clone()),
        });
        Ok(d)
    }

    /// La persona envía un borrador con el título y el texto que ha revisado: se publica
    /// exactamente eso.
    pub(crate) async fn send_draft(
        self: &Arc<Self>,
        id: DraftId,
        title: String,
        body: String,
    ) -> Result<Draft, Failure> {
        let d = self.open_draft(id)?;
        let title = title.trim().to_owned();
        let body = body.trim().to_owned();
        check_texts(d.kind, &title, &body)?;
        if !lock(&self.drafts_sending.0).insert(id) {
            return Err((
                ErrorCode::Conflict,
                "ese borrador ya se está enviando".into(),
            ));
        }
        let _guard = SendingGuard { hub: self, id };
        let bot = self.active_bot(d.bot_id)?;
        let sent = match d.kind {
            DraftKind::Issue => self.send_issue(&bot, &d, &title, &body).await,
            DraftKind::Review => self.send_review(&bot, &d, &body).await,
        };
        let (state, result) = match &sent {
            Ok(url) => (DraftState::Sent, url.clone()),
            Err(e) => (DraftState::Failed, e.clone()),
        };
        let reviewed = (state == DraftState::Sent).then_some((title.as_str(), body.as_str()));
        let decided = self
            .dbx(|s| s.decide_draft(id, state, reviewed, Some(&result), now_ms()))?
            .ok_or_else(|| {
                (
                    ErrorCode::Conflict,
                    "ese borrador ya está cerrado".to_owned(),
                )
            })?;
        self.emit(Event::DraftChanged {
            draft: Box::new(decided.clone()),
        });
        match sent {
            Ok(url) => {
                tracing::info!(draft = %id, "borrador enviado");
                self.record_notice(
                    bot.id,
                    &format!(
                        "La persona ha enviado tu borrador ({}) para {}: {url}",
                        d.kind.label(),
                        d.target
                    ),
                );
                Ok(decided)
            }
            Err(e) => {
                tracing::warn!(draft = %id, "no se pudo enviar el borrador: {e}");
                Err((ErrorCode::Internal, format!("no se pudo enviar: {e}")))
            }
        }
    }

    async fn send_issue(
        &self,
        bot: &Bot,
        d: &Draft,
        title: &str,
        body: &str,
    ) -> Result<String, String> {
        let p = &d.payload;
        let plugin = p.get("plugin").and_then(Value::as_str);
        let repo = p.get("repo").and_then(Value::as_str).unwrap_or(&d.target);
        let labels: Vec<String> = p
            .get("labels")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let (forge, _) = self.forge_for(bot, plugin).await.map_err(|(_, e)| e)?;
        let repo: omabot_forge::RepoRef = repo
            .parse()
            .map_err(|_| format!("repositorio «{repo}» no válido"))?;
        let (issue, warning) =
            crate::tools::forge::create_labeled_issue(forge.as_ref(), &repo, title, body, labels)
                .await?;
        Ok(match warning {
            Some(w) => format!("{} (aviso: {w})", issue.url),
            None => issue.url,
        })
    }

    async fn send_review(
        self: &Arc<Self>,
        bot: &Bot,
        d: &Draft,
        body: &str,
    ) -> Result<String, String> {
        let p = &d.payload;
        let action = match p.get("event").and_then(Value::as_str) {
            Some("request_changes") => ReviewAction::RequestChanges,
            _ => ReviewAction::Comment,
        };
        let comments: Vec<NewReviewComment> = p
            .get("comments")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| format!("comentarios del borrador: {e}"))?
            .unwrap_or_default();
        // Un null explícito fija un PR externo. En los borradores antiguos faltaban
        // tanto esta elección como el SHA y no se pueden reconstruir al enviar.
        let incomplete = format!(
            "el borrador de la revisión de {} es de una versión anterior de omaBOT y no guarda \
             qué commit se revisó, así que no se puede enviar. Hay que rehacerlo: copia el texto \
             si te sirve, descarta el borrador y pide a {} que lea otra vez el PR con pr_diff y \
             prepare la revisión de nuevo",
            d.target, bot.name
        );
        let field = |key: &str| {
            p.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| incomplete.clone())
        };
        let task_id = p.get("task_id").ok_or_else(|| incomplete.clone())?;
        let task_id = serde_json::from_value::<Option<TaskId>>(task_id.clone())
            .map_err(|_| "tarea inválida en el borrador")?;
        let number = p
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| incomplete.clone())?;
        let head = field("expected_head_sha")?;
        if !crate::safegit::object_id(head) {
            return Err(incomplete);
        }
        let req = super::review::ReviewRequest {
            task_id,
            external_draft: task_id.is_none(),
            number: Some(number),
            expected_head_sha: Some(head.to_owned()),
            expected_base: p.get("base").and_then(Value::as_str).map(str::to_owned),
            repo: Some(field("repo")?.to_owned()),
            plugin: Some(field("plugin")?.to_owned()),
            action,
            body: body.to_owned(),
            comments,
        };
        let published = self.publish_review(bot, req, None).await?;
        Ok(if published.review.url.is_empty() {
            published.pr.url
        } else {
            published.review.url
        })
    }
}

/// Lo que se guardaría de una revisión de PR para enviarla luego.
pub(crate) fn review_payload(
    task_id: Option<TaskId>,
    number: u64,
    repo: &str,
    plugin: &str,
    pr: &PullRequest,
    action: ReviewAction,
    comments: &[NewReviewComment],
) -> Value {
    json!({
        "task_id": task_id,
        "number": number,
        "expected_head_sha": pr.head_sha,
        "base": pr.base,
        "repo": repo,
        "plugin": plugin,
        "event": match action {
            ReviewAction::RequestChanges => "request_changes",
            _ => "comment",
        },
        "comments": comments,
    })
}

fn check_texts(kind: DraftKind, title: &str, body: &str) -> Result<(), Failure> {
    if kind == DraftKind::Issue && title.is_empty() {
        return Err(bad("la issue necesita título"));
    }
    if body.is_empty() && kind == DraftKind::Issue {
        return Err(bad("el borrador está vacío"));
    }
    if title.chars().count() > MAX_DRAFT_TITLE_CHARS {
        return Err(bad(format!(
            "el título no puede pasar de {MAX_DRAFT_TITLE_CHARS} caracteres"
        )));
    }
    if body.chars().count() > MAX_DRAFT_BODY_CHARS {
        return Err(bad(format!(
            "el texto no puede pasar de {MAX_DRAFT_BODY_CHARS} caracteres"
        )));
    }
    Ok(())
}

fn state_label(s: DraftState) -> &'static str {
    match s {
        DraftState::Pending => "pendiente",
        DraftState::Sent => "enviado",
        DraftState::Discarded => "descartado",
        DraftState::Failed => "fallido",
    }
}
