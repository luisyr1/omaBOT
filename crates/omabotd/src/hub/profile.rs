//! Perfil de la persona compartido entre bots (#218): propuestas de los bots para `USER.md`.
//!
//! `USER.md` lo escribe la persona y lo leen todos los bots en cada turno (ver
//! `crate::identity`). Un bot no lo puede cambiar: con `user_profile_propose` deja una
//! propuesta pendiente en el store, y la persona la acepta (tal cual o editada: se añade al
//! final del fichero y vale desde el siguiente turno de cualquier bot) o la rechaza.
//!
//! - El texto y el motivo pasan por la redacción de secretos antes de guardarse, y el texto
//!   editado por la persona, también.
//! - Aceptar es leer, añadir y escribir `USER.md` con `profile_lock` en mano, el mismo que
//!   toma `put_user_file`: la app y una aceptación no se pisan.
//! - Cada propuesta nueva, aceptada o rechazada emite `profile_proposal_changed` (solo en
//!   vivo).

use omabot_proto::{
    Bot, ErrorCode, Event, IdentityFile, MAX_PENDING_PROFILE_PROPOSALS, MAX_PROFILE_PROPOSAL_CHARS,
    MAX_PROFILE_REASON_CHARS, ProfileProposal, ProfileProposalId, ProfileProposalState, now_ms,
};

use super::{Failure, Hub, bad, identity_failure, lock, not_found};
use crate::identity;
use crate::memory::clean_text;

impl Hub {
    /// `user_profile_propose`: guarda una propuesta pendiente del bot para `USER.md`.
    pub(crate) fn propose_profile(
        &self,
        bot: &Bot,
        text: &str,
        reason: &str,
    ) -> Result<ProfileProposal, Failure> {
        let text = self.redact(&clean(text, MAX_PROFILE_PROPOSAL_CHARS, "el texto")?);
        let reason = self.redact(&clean(reason, MAX_PROFILE_REASON_CHARS, "el motivo")?);
        let current = self.identity.user_file().map_err(identity_failure)?;
        if current.content.contains(&text) {
            return Err(bad(
                "eso ya está en el perfil de la persona (USER.md): no hace falta proponerlo",
            ));
        }
        let pending = self.dbx(|s| s.list_profile_proposals(true))?;
        if pending.iter().any(|p| p.text == text) {
            return Err((
                ErrorCode::Conflict,
                "ya hay una propuesta igual pendiente: la persona la revisará".into(),
            ));
        }
        let mine = pending.iter().filter(|p| p.bot_id == bot.id).count();
        if mine >= MAX_PENDING_PROFILE_PROPOSALS {
            return Err(bad(format!(
                "ya tienes {mine} propuestas pendientes para el perfil: espera a que la persona \
                 las revise antes de proponer más"
            )));
        }
        let proposal = ProfileProposal {
            id: omabot_store::new_id(),
            bot_id: bot.id,
            text,
            reason,
            state: ProfileProposalState::Pending,
            accepted_text: None,
            created_at_ms: now_ms(),
            decided_at_ms: None,
        };
        self.dbx(|s| s.insert_profile_proposal(&proposal))?;
        tracing::info!(bot = %bot.id, proposal = %proposal.id, "propuesta para USER.md");
        self.emit(Event::ProfileProposalChanged {
            proposal: proposal.clone(),
        });
        Ok(proposal)
    }

    /// Propuestas pendientes (o todas), de la más antigua a la más nueva.
    pub(crate) fn profile_proposals(&self, all: bool) -> Result<Vec<ProfileProposal>, Failure> {
        self.dbx(|s| s.list_profile_proposals(!all))
    }

    /// Escribe `USER.md` entero (`put_user_file`), con el mismo cerrojo que las aceptaciones.
    pub(crate) fn put_user_file(&self, content: &str) -> Result<IdentityFile, Failure> {
        let _guard = lock(&self.profile_lock);
        self.identity
            .write_user_file(content)
            .map_err(identity_failure)
    }

    /// Acepta una propuesta pendiente: añade su texto (o `edited_text`) al final de `USER.md`.
    /// Si no cabe, `bad_request` y la propuesta sigue pendiente.
    pub(crate) fn accept_profile_proposal(
        &self,
        id: ProfileProposalId,
        edited_text: Option<&str>,
    ) -> Result<(ProfileProposal, IdentityFile), Failure> {
        let _guard = lock(&self.profile_lock);
        let proposal = self.pending_proposal(id)?;
        let text = match edited_text {
            Some(t) => self.redact(&clean(t, MAX_PROFILE_PROPOSAL_CHARS, "el texto")?),
            None => proposal.text.clone(),
        };
        let current = self.identity.user_file().map_err(identity_failure)?;
        let content = identity::append_to_profile(&current.content, &text);
        let file = self
            .identity
            .write_user_file(&content)
            .map_err(identity_failure)?;
        // Con el cerrojo en mano nadie la ha decidido entre medias.
        let proposal = self
            .dbx(|s| {
                s.decide_profile_proposal(id, ProfileProposalState::Accepted, Some(text.as_str()))
            })?
            .ok_or_else(|| decided(&proposal))?;
        tracing::info!(proposal = %id, "propuesta aceptada: USER.md actualizado");
        self.emit(Event::ProfileProposalChanged {
            proposal: proposal.clone(),
        });
        Ok((proposal, file))
    }

    /// Rechaza una propuesta pendiente. `USER.md` no cambia.
    pub(crate) fn reject_profile_proposal(
        &self,
        id: ProfileProposalId,
    ) -> Result<ProfileProposal, Failure> {
        let _guard = lock(&self.profile_lock);
        let proposal = self.pending_proposal(id)?;
        let proposal = self
            .dbx(|s| s.decide_profile_proposal(id, ProfileProposalState::Rejected, None))?
            .ok_or_else(|| decided(&proposal))?;
        tracing::info!(proposal = %id, "propuesta rechazada");
        self.emit(Event::ProfileProposalChanged {
            proposal: proposal.clone(),
        });
        Ok(proposal)
    }

    /// La propuesta `id` si sigue pendiente; si no existe, `not_found`; si ya se decidió,
    /// `conflict`.
    fn pending_proposal(&self, id: ProfileProposalId) -> Result<ProfileProposal, Failure> {
        let proposal = self
            .dbx(|s| s.get_profile_proposal(id))?
            .ok_or_else(|| not_found(format!("no existe la propuesta {id}")))?;
        if proposal.state != ProfileProposalState::Pending {
            return Err(decided(&proposal));
        }
        Ok(proposal)
    }
}

fn decided(p: &ProfileProposal) -> Failure {
    let what = match p.state {
        ProfileProposalState::Accepted => "aceptada",
        _ => "rechazada",
    };
    (ErrorCode::Conflict, format!("esa propuesta ya está {what}"))
}

/// Texto limpio (sin líneas en blanco ni espacios sobrantes) y dentro del límite.
fn clean(text: &str, max: usize, what: &str) -> Result<String, Failure> {
    clean_text(text, max).map_err(|_| {
        if text.trim().is_empty() {
            bad(format!("{what} está vacío"))
        } else {
            bad(format!(
                "{what} no puede pasar de {max} caracteres: resúmelo"
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{CAP_MEMORY, MAX_USER_BYTES, Reply, Request};
    use uuid::Uuid;

    #[tokio::test]
    async fn propose_list_accept_edit_and_reject() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let mut events = hub.subscribe();
        hub.put_user_file("# Ana\n\n- Té, no café.\n").unwrap();

        let a = hub
            .propose_profile(
                &lumi,
                "  Vive en Lugo.\n\n",
                "Lo dijo al hablar del tiempo.",
            )
            .unwrap();
        assert_eq!(a.text, "Vive en Lugo.");
        assert_eq!(a.state, ProfileProposalState::Pending);
        assert!(matches!(
            events.try_recv(),
            Ok(Event::ProfileProposalChanged { proposal }) if proposal.id == a.id
        ));
        // Proponer no toca USER.md.
        let user = hub.identity.user_file().unwrap().content;
        assert!(!user.contains("Lugo"), "{user}");
        let b = hub
            .propose_profile(&lumi, "Trabaja de noche.", "Escribe a las 3:00.")
            .unwrap();
        let c = hub
            .propose_profile(&lumi, "Habla gallego.", "Saluda con «bos días».")
            .unwrap();

        let Reply::ProfileProposals { proposals } = hub
            .handle(Request::ListProfileProposals { all: false })
            .await
            .0
        else {
            panic!("esperaba ProfileProposals")
        };
        assert_eq!(
            proposals.iter().map(|p| p.id).collect::<Vec<_>>(),
            [a.id, b.id, c.id]
        );

        while events.try_recv().is_ok() {}

        // Aceptar tal cual: un punto más de la lista.
        let Reply::ProfileProposalAccepted { proposal, file } = hub
            .handle(Request::AcceptProfileProposal {
                id: a.id,
                edited_text: None,
            })
            .await
            .0
        else {
            panic!("esperaba ProfileProposalAccepted")
        };
        assert_eq!(proposal.state, ProfileProposalState::Accepted);
        assert_eq!(proposal.accepted_text.as_deref(), Some("Vive en Lugo."));
        assert_eq!(file.content, "# Ana\n\n- Té, no café.\n- Vive en Lugo.\n");
        assert!(matches!(
            events.try_recv(),
            Ok(Event::ProfileProposalChanged { proposal }) if proposal.id == a.id
                && proposal.state == ProfileProposalState::Accepted
        ));

        // Editar y aceptar: entra lo editado (redactado), no lo propuesto.
        let (proposal, file) = hub
            .accept_profile_proposal(
                b.id,
                Some(concat!(
                    "Trabaja de tarde. Clave: gh",
                    "p_abcdefghijklmnopqrstuvwxyz0123456789"
                )),
            )
            .unwrap();
        let accepted = proposal.accepted_text.unwrap();
        assert!(accepted.starts_with("Trabaja de tarde."), "{accepted}");
        assert!(accepted.contains("[redactado]") && !accepted.contains("ghp_"));
        assert_eq!(proposal.text, "Trabaja de noche.");
        assert!(
            file.content.contains("- Trabaja de tarde."),
            "{}",
            file.content
        );
        assert!(!file.content.contains("noche"), "{}", file.content);

        // Rechazar: USER.md no cambia.
        let before = hub.identity.user_file().unwrap().content;
        let Reply::ProfileProposal { proposal } = hub
            .handle(Request::RejectProfileProposal { id: c.id })
            .await
            .0
        else {
            panic!("esperaba ProfileProposal")
        };
        assert_eq!(proposal.state, ProfileProposalState::Rejected);
        assert_eq!(hub.identity.user_file().unwrap().content, before);

        // Ya decididas: conflict; desconocida: not_found.
        for (req, code) in [
            (
                Request::AcceptProfileProposal {
                    id: c.id,
                    edited_text: None,
                },
                ErrorCode::Conflict,
            ),
            (
                Request::RejectProfileProposal { id: a.id },
                ErrorCode::Conflict,
            ),
            (
                Request::RejectProfileProposal { id: Uuid::now_v7() },
                ErrorCode::NotFound,
            ),
        ] {
            assert!(
                matches!(hub.handle(req).await.0, Reply::Error { code: c, .. } if c == code),
                "{code:?}"
            );
        }
        assert!(hub.profile_proposals(false).unwrap().is_empty());
        assert_eq!(hub.profile_proposals(true).unwrap().len(), 3);
    }

    #[tokio::test]
    async fn limits_redaction_and_duplicates() {
        let hub = Hub::for_tests();
        let lumi = hub.test_bot("Lumi", &[CAP_MEMORY]);
        let long = "a".repeat(MAX_PROFILE_PROPOSAL_CHARS + 1);
        let long_reason = "a".repeat(MAX_PROFILE_REASON_CHARS + 1);
        for (text, reason) in [
            ("   ", "motivo"),
            (long.as_str(), "motivo"),
            ("Vive en Lugo.", " "),
            ("Vive en Lugo.", long_reason.as_str()),
        ] {
            let e = hub.propose_profile(&lumi, text, reason).unwrap_err();
            assert_eq!(e.0, ErrorCode::BadRequest, "{}", e.1);
        }
        let p = hub
            .propose_profile(
                &lumi,
                concat!("Su clave es sk-", "abcdefghijklmnopqrstuvwxyz0123"),
                concat!("Me pasó password=", "aaaaaaaaaaaa"),
            )
            .unwrap();
        assert!(!p.text.contains("sk-abc") && p.text.contains("[redactado]"));
        assert!(!p.reason.contains("aaaaaaaa"), "{}", p.reason);

        // La misma propuesta dos veces, o algo que ya está en USER.md: no.
        let e = hub.propose_profile(&lumi, &p.text, "otra vez").unwrap_err();
        assert_eq!(e.0, ErrorCode::Conflict);
        hub.put_user_file("Vive en Lugo.").unwrap();
        let e = hub
            .propose_profile(&lumi, "Vive en Lugo.", "lo sé")
            .unwrap_err();
        assert!(e.1.contains("ya está"), "{}", e.1);

        // Como mucho MAX_PENDING_PROFILE_PROPOSALS pendientes por bot.
        for n in 1..MAX_PENDING_PROFILE_PROPOSALS {
            hub.propose_profile(&lumi, &format!("Dato {n}."), "x")
                .unwrap();
        }
        let e = hub.propose_profile(&lumi, "Uno más.", "x").unwrap_err();
        assert!(e.1.contains("pendientes"), "{}", e.1);
        // Otro bot sí puede.
        let otro = hub.test_bot("Otro", &[CAP_MEMORY]);
        hub.propose_profile(&otro, "Uno más.", "x").unwrap();

        // Si no cabe en USER.md, la propuesta sigue pendiente y el fichero no cambia.
        hub.put_user_file(&"b".repeat(MAX_USER_BYTES - 5)).unwrap();
        let e = hub.accept_profile_proposal(p.id, None).unwrap_err();
        assert_eq!(e.0, ErrorCode::BadRequest, "{}", e.1);
        assert_eq!(
            hub.identity.user_file().unwrap().content.len(),
            MAX_USER_BYTES - 5
        );
        assert_eq!(
            hub.dbx(|s| s.get_profile_proposal(p.id))
                .unwrap()
                .unwrap()
                .state,
            ProfileProposalState::Pending
        );
    }
}
