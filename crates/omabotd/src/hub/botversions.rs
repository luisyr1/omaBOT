//! Configuración versionada de los bots y propuestas de cambio entre bots (#201).
//!
//! - **Versiones**: cada cambio de la configuración de un bot ([`BotConfig`]: alma,
//!   instrucciones, motor, modelo y capacidades) queda en `bot_versions` con su número. Antes
//!   de cualquier cambio se registra lo que hay si difiere de la última versión (así entran
//!   también los bots de antes de #201 y los ficheros editados a mano), y después, lo nuevo.
//!   Volver a una versión anterior (`revert_bot`) crea una versión más.
//! - **Propuestas**: `bot_update` (capacidad `coordination`) nunca aplica nada; deja una
//!   propuesta pendiente con la configuración de antes y la propuesta. La persona la acepta
//!   (se aplica y crea una versión) o la rechaza (no cambia nada). Al aceptar, si alguno de
//!   los campos que cambia la propuesta ha cambiado entre medias, `conflict`: no se pisa lo
//!   que hizo la persona.
//! - Todo va con `config_lock` en mano: dos cambios a la vez no se cuelan entre la versión de
//!   antes y la de después.

use omabot_proto::{
    BOT_FILE_AGENTS, BOT_FILE_SOUL, Bot, BotConfig, BotId, BotProposal, BotProposalId,
    BotProposalState, BotSpec, BotVersion, BotVersionSource, ConfigField, DEFAULT_BOT_VERSIONS,
    ErrorCode, Event, MAX_BOT_PROPOSAL_REASON_CHARS, MAX_BOT_VERSIONS, MAX_PENDING_BOT_PROPOSALS,
    PermissionRule, Reply, diff_configs, now_ms,
};
use omabot_store::{StoredBotProposal, StoredBotVersion};

use super::{Failure, Hub, bad, identity_failure, lock, not_found};
use crate::memory::clean_text;

/// Lo que `bot_update` propone cambiar. `None` (o listas vacías): no se toca.
#[derive(Debug, Clone, Default)]
pub(crate) struct BotPatch {
    pub soul: Option<String>,
    pub instructions: Option<String>,
    pub engine: Option<String>,
    /// `Some("")` vuelve al modelo que elija el motor.
    pub model: Option<String>,
    pub add_capabilities: Vec<String>,
    pub remove_capabilities: Vec<String>,
    /// Reglas de permisos que añadir al final y que quitar (#69).
    pub add_permissions: Vec<PermissionRule>,
    pub remove_permissions: Vec<PermissionRule>,
}

/// `instructions` con `rule` como un punto más al final: seguido de la lista si el texto
/// acaba en una, o en un párrafo nuevo si no.
fn append_rule(instructions: &str, rule: &str) -> String {
    let base = instructions.trim_end();
    let rule = rule.trim().trim_start_matches(['-', '*']).trim();
    if base.is_empty() {
        return format!("- {rule}\n");
    }
    let last = base.lines().last().unwrap_or_default().trim_start();
    if last.starts_with("- ") || last.starts_with("* ") {
        format!("{base}\n- {rule}\n")
    } else {
        format!("{base}\n\n- {rule}\n")
    }
}

fn restore_files(files: &mut [crate::identity::PreparedText], failure: Failure) -> Failure {
    let mut errors = Vec::new();
    for file in files.iter_mut().rev() {
        if let Err(e) = file.restore() {
            errors.push(e.to_string());
        }
    }
    if errors.is_empty() {
        failure
    } else {
        (
            ErrorCode::Internal,
            format!(
                "{} No se pudo restaurar todo: {}. Revisa la recuperación antes de continuar.",
                failure.1,
                errors.join("; ")
            ),
        )
    }
}

/// Caracteres de una regla que un bot propone para sus instrucciones (#377).
pub(crate) const MAX_RULE_CHARS: usize = 500;

impl Hub {
    /// `instructions_propose` (#377): el bot propone añadir `rule` a **sus** instrucciones
    /// (`AGENTS.md`), como un punto más al final. Es una propuesta de `bot_update` como
    /// cualquier otra: queda pendiente, con su diff, hasta que la persona la acepte.
    pub(crate) fn propose_own_rule(
        &self,
        bot: &Bot,
        rule: &str,
        reason: &str,
    ) -> Result<BotProposal, Failure> {
        let rule = clean_text(rule, MAX_RULE_CHARS).map_err(|e| bad(format!("la regla: {e}")))?;
        let rule = rule.lines().collect::<Vec<_>>().join(" ");
        self.propose_config(bot, bot, reason, |before| BotPatch {
            instructions: Some(append_rule(&before.instructions, &rule)),
            ..Default::default()
        })
    }

    /// Configuración actual de un bot: motor, modelo y capacidades del store, y alma e
    /// instrucciones de sus ficheros (la fuente de verdad).
    pub(super) fn bot_config(&self, bot: &Bot) -> Result<BotConfig, Failure> {
        let text = |name| -> Result<String, Failure> {
            let file = self
                .identity
                .complete_bot_file(bot.id, name)
                .map_err(identity_failure)?;
            Ok(file.content.trim().to_owned())
        };
        self.bot_config_with_text(bot, text(BOT_FILE_SOUL)?, text(BOT_FILE_AGENTS)?)
    }

    pub(super) fn bot_config_with_text(
        &self,
        bot: &Bot,
        soul: String,
        instructions: String,
    ) -> Result<BotConfig, Failure> {
        Ok(BotConfig {
            engine: bot.engine.clone(),
            model: bot.model.clone(),
            soul,
            instructions,
            capabilities: bot.capabilities.clone(),
            permissions: self.dbx(|s| s.bot_permissions(bot.id))?,
            effort: bot.effort.clone(),
            personal_config: Some(bot.personal_config),
        })
    }

    /// Registra la configuración actual del bot `id` como versión nueva si difiere de la
    /// última (la primera de un bot es siempre `initial`). Devuelve la última versión.
    /// Quien la llama tiene `config_lock`.
    pub(super) fn record_version(
        &self,
        id: BotId,
        source: BotVersionSource,
        proposal_id: Option<BotProposalId>,
        reverted_to: Option<u32>,
    ) -> Result<StoredBotVersion, Failure> {
        let bot = self.active_bot(id)?;
        let config = self.bot_config(&bot)?;
        let latest = self.dbx(|s| s.latest_bot_version(id))?;
        let (source, proposal_id, reverted_to) = match &latest {
            Some(v) if v.config == config => return Ok(v.clone()),
            Some(_) => (source, proposal_id, reverted_to),
            None => (BotVersionSource::Initial, None, None),
        };
        let v =
            self.dbx(|s| s.insert_bot_version(id, &config, source, proposal_id, reverted_to))?;
        tracing::info!(bot = %id, version = v.version.version, source = source.as_str(),
            "versión de configuración registrada");
        Ok(v)
    }

    /// Antes de cambiar un bot: su configuración actual como versión (si no lo estaba ya).
    pub(super) fn ensure_version(&self, bot: &Bot) -> Result<StoredBotVersion, Failure> {
        self.record_version(bot.id, BotVersionSource::Manual, None, None)
    }

    /// Después de un cambio que ya se ha aplicado: si no se puede versionar, se avisa en el
    /// log pero el cambio no se deshace.
    pub(super) fn record_version_logged(&self, id: BotId, source: BotVersionSource) {
        if let Err((_, e)) = self.record_version(id, source, None, None) {
            tracing::warn!(bot = %id, "no se pudo registrar la versión de configuración: {e}");
        }
    }

    /// `update_bot` de la persona (app o CLI): se aplica y queda como versión `manual`.
    pub(super) fn update_bot(&self, id: BotId, spec: BotSpec) -> Result<Reply, Failure> {
        let _guard = lock(&self.config_lock);
        self.update_bot_locked(id, spec)
    }

    pub(super) fn update_bot_checked(
        &self,
        id: BotId,
        spec: BotSpec,
        expected: &Bot,
    ) -> Result<Reply, Failure> {
        if spec.soul.is_some() || spec.instructions.is_some() {
            return Err(bad(
                "Para modificar los archivos de identidad usa el guardado compuesto.",
            ));
        }
        let _guard = lock(&self.config_lock);
        let current = self.active_bot(id)?;
        if &current != expected {
            return Err((
                ErrorCode::Conflict,
                "La configuración del agente ha cambiado. Revisa antes de guardar.".into(),
            ));
        }
        let previous = self.bot_config(&current)?;
        let bot = self.apply_bot_spec_checked(id, spec, Some(expected), Some(&previous))?;
        self.record_version_logged(id, BotVersionSource::Manual);
        Ok(Reply::Bot { bot })
    }

    pub(super) fn update_bot_composite(
        &self,
        id: BotId,
        spec: BotSpec,
        expected: &Bot,
        expected_files: [&omabot_proto::IdentitySnapshot; 2],
        texts: [&str; 2],
    ) -> Result<Reply, Failure> {
        self.update_bot_composite_with(id, spec, expected, expected_files, texts, || Ok(()))
    }

    fn update_bot_composite_with(
        &self,
        id: BotId,
        mut spec: BotSpec,
        expected: &Bot,
        expected_files: [&omabot_proto::IdentitySnapshot; 2],
        texts: [&str; 2],
        before_transaction: impl FnOnce() -> Result<(), Failure>,
    ) -> Result<Reply, Failure> {
        let _guard = lock(&self.config_lock);
        let current = self.active_bot(id)?;
        if &current != expected {
            return Err((
                ErrorCode::Conflict,
                "La configuración ha cambiado. Revisa antes de guardar.".into(),
            ));
        }
        let names = [BOT_FILE_SOUL, BOT_FILE_AGENTS];
        let check_files = || -> Result<(), Failure> {
            for (name, expected) in names.iter().zip(expected_files) {
                let file = self
                    .identity
                    .complete_bot_file(id, name)
                    .map_err(identity_failure)?;
                if file.exists != expected.exists || file.content != expected.content {
                    return Err((
                        ErrorCode::Conflict,
                        format!("{name} ha cambiado. Revisa antes de guardar."),
                    ));
                }
            }
            Ok(())
        };
        check_files()?;
        let previous = self.bot_config(&current)?;
        let mut files = Vec::new();
        for ((name, expected), text) in names.iter().zip(expected_files).zip(texts) {
            if expected.content != text {
                files.push(
                    self.identity
                        .prepare_snapshot(id, name, expected, text)
                        .map_err(identity_failure)?,
                );
            }
        }
        check_files()?;
        let result = (|| {
            for file in &mut files {
                file.install().map_err(identity_failure)?;
            }
            before_transaction()?;
            // Los archivos instalados son la fuente de verdad; no se vuelven a escribir.
            spec.soul = None;
            spec.instructions = None;
            self.apply_bot_spec_checked(id, spec, Some(expected), Some(&previous))
        })();
        match result {
            Ok(bot) => {
                for file in files {
                    file.commit();
                }
                self.record_version_logged(id, BotVersionSource::Manual);
                Ok(Reply::Bot { bot })
            }
            Err(failure) => Err(restore_files(&mut files, failure)),
        }
    }

    /// Variante para quien ya tiene el cerrojo de configuración.
    pub(super) fn update_bot_locked(&self, id: BotId, spec: BotSpec) -> Result<Reply, Failure> {
        if let Ok(bot) = self.active_bot(id) {
            self.ensure_version(&bot)?;
        }
        let bot = self.apply_bot_spec(id, spec)?;
        self.record_version_logged(id, BotVersionSource::Manual);
        Ok(Reply::Bot { bot })
    }

    /// Aplica `config` a `bot` (lo demás de su configuración no cambia).
    fn apply_config(&self, bot: &Bot, config: &BotConfig) -> Result<Bot, Failure> {
        if self.dbx(|s| s.bot_permissions(bot.id))? != config.permissions {
            super::permissions::check_rules(&config.permissions)?;
            self.store_permission_rules(bot.id, &config.permissions)?;
        }
        let spec = BotSpec {
            engine: Some(config.engine.clone()),
            model: config.model.clone(),
            soul: Some(config.soul.clone()),
            instructions: Some(config.instructions.clone()),
            capabilities: config.capabilities.clone(),
            effort: Some(config.effort.clone().unwrap_or_default()),
            // Una versión de antes de #372 no la dice: se deja como está.
            personal_config: config.personal_config,
            // La mascota no se versiona: se queda la guardada.
            keep_mascot: true,
            ..BotSpec::from(bot)
        };
        self.apply_bot_spec(bot.id, spec)
    }

    // ───────────────────────────── Propuestas ─────────────────────────────

    /// `bot_update`: guarda una propuesta pendiente de `proposer` para cambiar la
    /// configuración de `target` (id o nombre). No aplica nada.
    pub(crate) fn propose_bot_update(
        &self,
        proposer: &Bot,
        target: &str,
        patch: BotPatch,
        reason: &str,
    ) -> Result<BotProposal, Failure> {
        let target = self.find_bot(target)?;
        self.propose_config(proposer, &target, reason, |_| patch)
    }

    /// Compone el cambio de bienvenida sobre la versión actual, bajo el mismo
    /// cerrojo que la edición manual, para conservar el texto de la plantilla.
    pub(super) fn propose_welcome_preferences(
        &self,
        bot: &Bot,
        goal: Option<&str>,
        tone: Option<&str>,
        reason: &str,
    ) -> Result<BotProposal, Failure> {
        self.propose_config(bot, bot, reason, |before| BotPatch {
            soul: goal.map(|text| append_rule(&before.soul, &format!("Mi cometido: {text}"))),
            instructions: tone.map(|text| {
                append_rule(
                    &before.instructions,
                    &format!("Estilo de respuesta: {text}."),
                )
            }),
            ..BotPatch::default()
        })
    }

    fn propose_config(
        &self,
        proposer: &Bot,
        target: &Bot,
        reason: &str,
        patch: impl FnOnce(&BotConfig) -> BotPatch,
    ) -> Result<BotProposal, Failure> {
        let reason = clean_text(reason, MAX_BOT_PROPOSAL_REASON_CHARS).map_err(|_| {
            if reason.trim().is_empty() {
                bad("falta el motivo: explica a la persona por qué propones el cambio")
            } else {
                bad(format!(
                    "el motivo no puede pasar de {MAX_BOT_PROPOSAL_REASON_CHARS} caracteres"
                ))
            }
        })?;
        let reason = self.redact(&reason);
        let _guard = lock(&self.config_lock);
        let target = self.active_bot(target.id)?;
        let base = self.ensure_version(&target)?;
        let before = base.config.clone();
        let patch = patch(&before);

        let mut after = before.clone();
        if let Some(soul) = patch.soul {
            after.soul = self.redact(soul.trim());
        }
        if let Some(instructions) = patch.instructions {
            after.instructions = self.redact(instructions.trim());
        }
        if let Some(engine) = patch.engine {
            after.engine = engine;
        }
        if let Some(model) = patch.model {
            after.model = Some(model);
        }
        for cap in patch.remove_capabilities {
            let cap = cap.trim();
            if !after.capabilities.iter().any(|c| c == cap) {
                return Err(bad(format!(
                    "{} no tiene la capacidad «{cap}»",
                    target.name
                )));
            }
            after.capabilities.retain(|c| c != cap);
        }
        after.capabilities.extend(
            patch
                .add_capabilities
                .into_iter()
                .map(|c| c.trim().to_owned()),
        );
        for rule in patch.remove_permissions {
            let before_len = after.permissions.len();
            after.permissions.retain(|r| {
                !(r.effect == rule.effect
                    && r.tool == rule.tool.trim()
                    && r.scope == rule.scope.trim())
            });
            if after.permissions.len() == before_len {
                return Err(bad(format!(
                    "{} no tiene la regla «{}»",
                    target.name,
                    rule.describe()
                )));
            }
        }
        for mut rule in patch.add_permissions {
            rule.tool = rule.tool.trim().to_owned();
            rule.scope = rule.scope.trim().to_owned();
            // Esa nota solo la pone omaBOT, con su aviso en el motivo (#1768).
            if !rule.accepts_undeclared() {
                rule.note = Some(format!("Propuesta de {}", proposer.name)).map(|n| {
                    n.chars()
                        .take(omabot_proto::permissions::MAX_NOTE)
                        .collect()
                });
            }
            if !after
                .permissions
                .iter()
                .any(|r| r.effect == rule.effect && r.tool == rule.tool && r.scope == rule.scope)
            {
                after.permissions.push(rule);
            }
        }
        super::permissions::check_rules(&after.permissions)?;
        let permissions = after.permissions.clone();
        // La misma validación que al editar el bot (motor conocido, capacidades que existen,
        // tamaños…), y sus valores normalizados.
        let spec = self.validate_spec_keeping(
            BotSpec {
                engine: Some(after.engine.clone()),
                model: after.model.clone(),
                soul: Some(after.soul.clone()),
                instructions: Some(after.instructions.clone()),
                capabilities: after.capabilities.clone(),
                ..BotSpec::from(&target)
            },
            &before.capabilities,
        )?;
        let after = BotConfig {
            engine: spec.engine.unwrap_or_default(),
            model: spec.model,
            soul: spec.soul.unwrap_or_default(),
            instructions: spec.instructions.unwrap_or_default(),
            capabilities: spec.capabilities,
            permissions,
            // Un bot no propone esfuerzo ni configuración personal: se quedan como están.
            effort: before.effort.clone(),
            personal_config: before.personal_config,
        };
        if diff_configs(&before, &after).is_empty() {
            return Err(bad(format!(
                "la propuesta no cambia nada de la configuración de {}",
                target.name
            )));
        }

        self.store_config_proposal(proposer.id, &target, reason, base, after)
    }

    pub(super) fn store_config_proposal(
        &self,
        proposer: BotId,
        target: &Bot,
        reason: String,
        base: StoredBotVersion,
        after: BotConfig,
    ) -> Result<BotProposal, Failure> {
        let pending = self.dbx(|s| s.list_bot_proposals(true, None))?;
        if pending
            .iter()
            .any(|p| p.proposal.bot_id == target.id && p.after == after)
        {
            return Err((
                ErrorCode::Conflict,
                "ya hay una propuesta igual pendiente: la persona la revisará".into(),
            ));
        }
        let mine = pending
            .iter()
            .filter(|p| p.proposal.proposed_by == proposer)
            .count();
        if mine >= MAX_PENDING_BOT_PROPOSALS {
            return Err(bad(format!(
                "ya tienes {mine} propuestas de configuración pendientes: espera a que la \
                 persona las revise antes de proponer más"
            )));
        }
        let stored = StoredBotProposal {
            proposal: BotProposal {
                id: omabot_store::new_id(),
                bot_id: target.id,
                proposed_by: proposer,
                reason,
                state: BotProposalState::Pending,
                base_version: Some(base.version.version),
                applied_version: None,
                created_at_ms: now_ms(),
                decided_at_ms: None,
                changes: vec![],
            },
            before: base.config,
            after,
        };
        self.dbx(|s| s.insert_bot_proposal(&stored))?;
        let proposal = with_changes(stored);
        tracing::info!(%proposer, bot = %target.id, proposal = %proposal.id,
            sensitive = proposal.sensitive(), "propuesta de configuración");
        self.emit(Event::BotProposalChanged {
            proposal: proposal.clone(),
        });
        Ok(proposal)
    }

    /// Propuestas pendientes (o todas), de la más antigua a la más nueva.
    pub(crate) fn bot_proposals(
        &self,
        all: bool,
        bot: Option<BotId>,
    ) -> Result<Vec<BotProposal>, Failure> {
        Ok(self
            .dbx(|s| s.list_bot_proposals(!all, bot))?
            .into_iter()
            .map(with_changes)
            .collect())
    }

    /// Acepta una propuesta pendiente: aplica los campos que cambia y registra la versión.
    pub(crate) fn accept_bot_proposal(
        &self,
        id: BotProposalId,
    ) -> Result<(BotProposal, Bot), Failure> {
        self.decide_config(id, false)
    }

    pub(super) fn decide_config(
        &self,
        id: BotProposalId,
        phrase: bool,
    ) -> Result<(BotProposal, Bot), Failure> {
        let _guard = lock(&self.config_lock);
        let stored = self.pending_bot_proposal(id)?;
        if stored.proposal.from_phrase() != phrase {
            return Err(bad(
                "Revisa la propuesta en el historial con una aplicación actualizada.",
            ));
        }
        let target = self.active_bot(stored.proposal.bot_id).map_err(|_| {
            (
                ErrorCode::Conflict,
                "el bot de esa propuesta ya no está en el equipo: recházala".to_owned(),
            )
        })?;
        let current = self.bot_config(&target)?;
        let next = if phrase {
            self.merge_bot_edit(&target, &stored.before, &stored.after, &current)?
        } else {
            Self::merge_config(&stored, &target, &current)?
        };
        // Aceptar una propuesta no concede lo que solo se da en la ficha.
        super::only_person_grants(&next.capabilities, &current.capabilities)?;
        if self.ensure_version(&target)?.config != current {
            return Err((
                ErrorCode::Conflict,
                "La configuración ha cambiado durante la revisión.".into(),
            ));
        }
        if phrase && next != current {
            return self.apply_phrase(id, &target, &current, &next);
        }
        let bot = if next == current {
            target
        } else {
            self.apply_config(&target, &next)?
        };
        let version = self.record_version(bot.id, BotVersionSource::Proposal, Some(id), None)?;
        let decided = self
            .dbx(|s| {
                s.decide_bot_proposal(
                    id,
                    BotProposalState::Accepted,
                    Some(version.version.version),
                )
            })?
            .ok_or_else(|| decided(stored.proposal.state))?;
        let proposal = with_changes(decided);
        tracing::info!(proposal = %id, bot = %bot.id, version = version.version.version,
            "propuesta de configuración aceptada");
        self.emit(Event::BotProposalChanged {
            proposal: proposal.clone(),
        });
        Ok((proposal, bot))
    }

    fn apply_phrase(
        &self,
        id: BotProposalId,
        target: &Bot,
        current: &BotConfig,
        next: &BotConfig,
    ) -> Result<(BotProposal, Bot), Failure> {
        self.apply_phrase_with(id, target, current, next, || Ok(()))
    }

    fn apply_phrase_with(
        &self,
        id: BotProposalId,
        target: &Bot,
        current: &BotConfig,
        next: &BotConfig,
        before_transaction: impl FnOnce() -> Result<(), Failure>,
    ) -> Result<(BotProposal, Bot), Failure> {
        super::check_chosen_folder(
            target.workdir.as_deref(),
            target.workdir.as_deref(),
            super::writes_in_folder(&next.capabilities),
        )?;
        let mut files = Vec::new();
        for (name, old, new) in [
            (BOT_FILE_SOUL, &current.soul, &next.soul),
            (BOT_FILE_AGENTS, &current.instructions, &next.instructions),
        ] {
            if old != new {
                files.push(
                    self.identity
                        .prepare_text(target.id, name, old, new)
                        .map_err(identity_failure)?,
                );
            }
        }
        if self.bot_config(target)? != *current {
            return Err((ErrorCode::Conflict, "La configuración ha cambiado.".into()));
        }
        // Hasta confirmar la transacción, cualquier salida anticipada restaura
        // los originales y no se anuncia ningún cambio a los clientes.
        let result = (|| {
            for file in &mut files {
                file.install().map_err(identity_failure)?;
            }
            before_transaction()?;
            self.dbx(|s| s.accept_bot_edit(id, target.id, target, next))?
                .ok_or_else(|| (ErrorCode::Conflict, "Revisa de nuevo la propuesta.".into()))
        })();
        let (stored, bot) = result.map_err(|failure| restore_files(&mut files, failure))?;
        for file in files {
            file.commit();
        }
        lock(&self.engines).remove(&bot.id);
        self.emit(Event::BotUpdated { bot: bot.clone() });
        let proposal = with_changes(stored);
        self.emit(Event::BotProposalChanged {
            proposal: proposal.clone(),
        });
        Ok((proposal, bot))
    }

    fn merge_config(
        stored: &StoredBotProposal,
        target: &Bot,
        current: &BotConfig,
    ) -> Result<BotConfig, Failure> {
        let mut next = current.clone();
        for change in diff_configs(&stored.before, &stored.after) {
            let field = change.field;
            let (now, was, wanted) = (
                field_value(current, field),
                field_value(&stored.before, field),
                field_value(&stored.after, field),
            );
            if now != was && now != wanted {
                return Err((
                    ErrorCode::Conflict,
                    format!(
                        "{} de {} ha cambiado desde la propuesta: recházala y pide otra sobre \
                         la configuración actual",
                        field.label(),
                        target.name
                    ),
                ));
            }
            set_field(&mut next, &stored.after, field);
        }
        Ok(next)
    }

    /// Rechaza una propuesta pendiente. La configuración no cambia.
    pub(crate) fn reject_bot_proposal(&self, id: BotProposalId) -> Result<BotProposal, Failure> {
        let _guard = lock(&self.config_lock);
        let stored = self.pending_bot_proposal(id)?;
        let decided = self
            .dbx(|s| s.decide_bot_proposal(id, BotProposalState::Rejected, None))?
            .ok_or_else(|| decided(stored.proposal.state))?;
        let proposal = with_changes(decided);
        tracing::info!(proposal = %id, "propuesta de configuración rechazada");
        self.emit(Event::BotProposalChanged {
            proposal: proposal.clone(),
        });
        Ok(proposal)
    }

    fn pending_bot_proposal(&self, id: BotProposalId) -> Result<StoredBotProposal, Failure> {
        let stored = self
            .dbx(|s| s.get_bot_proposal(id))?
            .ok_or_else(|| not_found(format!("no existe la propuesta {id}")))?;
        if stored.proposal.state != BotProposalState::Pending {
            return Err(decided(stored.proposal.state));
        }
        Ok(stored)
    }

    // ───────────────────────────── Historial ─────────────────────────────

    /// Versiones de un bot, de la más nueva a la más antigua, con el diff de cada una
    /// respecto a la anterior. Si la configuración actual aún no estaba registrada, se
    /// registra antes (el historial nunca está vacío).
    pub(crate) fn bot_versions(
        &self,
        bot_id: BotId,
        limit: Option<u32>,
    ) -> Result<Vec<BotVersion>, Failure> {
        let limit = limit
            .unwrap_or(DEFAULT_BOT_VERSIONS)
            .clamp(1, MAX_BOT_VERSIONS);
        let _guard = lock(&self.config_lock);
        let bot = self.active_bot(bot_id)?;
        self.ensure_version(&bot)?;
        // Una más para el diff de la más antigua que se devuelve.
        let stored = self.dbx(|s| s.list_bot_versions(bot_id, limit + 1))?;
        Ok(stored
            .iter()
            .enumerate()
            .take(limit as usize)
            .map(|(i, v)| {
                let mut version = v.version.clone();
                if let Some(prev) = stored.get(i + 1) {
                    version.changes = diff_configs(&prev.config, &v.config);
                }
                version
            })
            .collect())
    }

    /// Vuelve a la configuración de la versión `version`, lo que registra una versión nueva
    /// (`revert`). Solo la pide la persona.
    pub(crate) fn revert_bot(
        &self,
        bot_id: BotId,
        version: u32,
    ) -> Result<(Bot, BotVersion), Failure> {
        let _guard = lock(&self.config_lock);
        let bot = self.active_bot(bot_id)?;
        let current = self.ensure_version(&bot)?;
        let target = self
            .dbx(|s| s.get_bot_version(bot_id, version))?
            .ok_or_else(|| not_found(format!("{} no tiene versión {version}", bot.name)))?;
        if target.config == current.config {
            return Err(bad(format!(
                "{} ya tiene la configuración de la versión {version}",
                bot.name
            )));
        }
        let bot = self.apply_config(&bot, &target.config)?;
        let mut recorded =
            self.record_version(bot_id, BotVersionSource::Revert, None, Some(version))?;
        recorded.version.changes = diff_configs(&current.config, &recorded.config);
        tracing::info!(bot = %bot_id, to = version, version = recorded.version.version,
            "configuración revertida");
        Ok((bot, recorded.version))
    }
}

/// La ficha de la propuesta con su diff.
fn with_changes(stored: StoredBotProposal) -> BotProposal {
    let mut p = stored.proposal;
    p.changes = diff_configs(&stored.before, &stored.after);
    p
}

fn decided(state: BotProposalState) -> Failure {
    let what = match state {
        BotProposalState::Accepted => "aceptada",
        _ => "decidida",
    };
    (ErrorCode::Conflict, format!("esa propuesta ya está {what}"))
}

/// Valor de un campo, comparable entre configuraciones (capacidades sin orden).
fn field_value(c: &BotConfig, field: ConfigField) -> String {
    match field {
        ConfigField::Soul => c.soul.clone(),
        ConfigField::Instructions => c.instructions.clone(),
        ConfigField::Engine => c.engine.clone(),
        ConfigField::Model => c.model.clone().unwrap_or_default(),
        ConfigField::Capabilities => {
            let mut caps = c.capabilities.clone();
            caps.sort();
            caps.join("\n")
        }
        ConfigField::Permissions => serde_json::to_string(&c.permissions).unwrap_or_default(),
        ConfigField::Effort => c.effort.clone().unwrap_or_default(),
        ConfigField::PersonalConfig => c
            .personal_config
            .map(|on| on.to_string())
            .unwrap_or_default(),
    }
}

fn set_field(c: &mut BotConfig, from: &BotConfig, field: ConfigField) {
    match field {
        ConfigField::Soul => c.soul.clone_from(&from.soul),
        ConfigField::Instructions => c.instructions.clone_from(&from.instructions),
        ConfigField::Engine => c.engine.clone_from(&from.engine),
        ConfigField::Model => c.model.clone_from(&from.model),
        ConfigField::Capabilities => c.capabilities.clone_from(&from.capabilities),
        ConfigField::Permissions => c.permissions.clone_from(&from.permissions),
        ConfigField::Effort => c.effort.clone_from(&from.effort),
        ConfigField::PersonalConfig => c.personal_config = from.personal_config,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{CAP_COORDINATION, CAP_DEV, CAP_MEMORY, Request};
    use uuid::Uuid;

    #[test]
    fn phrase_rejects_plugin_removal_during_commit_and_restores_files() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[]);
        let mut spec = BotSpec::from(&bot);
        spec.capabilities.push("plugin:prueba".into());
        let target = hub.dbx(|s| s.update_bot(bot.id, &spec)).unwrap().unwrap();
        let current = hub.bot_config(&target).unwrap();
        let original_soul = hub
            .identity
            .complete_bot_file(bot.id, BOT_FILE_SOUL)
            .unwrap();
        let original_agents = hub
            .identity
            .complete_bot_file(bot.id, BOT_FILE_AGENTS)
            .unwrap();
        let mut next = current.clone();
        next.soul = "Alma nueva".into();
        next.instructions = "Reglas nuevas".into();
        let base = hub.ensure_version(&target).unwrap();
        let proposal = hub
            .store_config_proposal(Uuid::nil(), &target, "Editar".into(), base, next.clone())
            .unwrap();
        let result = hub.apply_phrase_with(proposal.id, &target, &current, &next, || {
            hub.dbx(|s| s.delete_plugin("prueba"))?;
            Ok(())
        });
        assert!(matches!(result, Err((ErrorCode::Conflict, _))));
        assert!(
            !hub.active_bot(bot.id)
                .unwrap()
                .capabilities
                .contains(&"plugin:prueba".into())
        );
        assert_eq!(
            hub.identity
                .complete_bot_file(bot.id, BOT_FILE_SOUL)
                .unwrap(),
            original_soul
        );
        assert_eq!(
            hub.identity
                .complete_bot_file(bot.id, BOT_FILE_AGENTS)
                .unwrap(),
            original_agents
        );
        assert!(
            hub.bot_proposals(false, Some(bot.id))
                .unwrap()
                .iter()
                .any(|p| p.id == proposal.id)
        );
    }

    #[test]
    fn phrase_reports_failed_recovery_and_keeps_proposal_pending() {
        let hub = Hub::for_tests();
        let target = hub.test_bot("Faro", &[]);
        hub.identity
            .write_bot_file(target.id, BOT_FILE_SOUL, "Alma original")
            .unwrap();
        let current = hub.bot_config(&target).unwrap();
        let mut next = current.clone();
        next.soul = "Alma nueva".into();
        let base = hub.ensure_version(&target).unwrap();
        let proposal = hub
            .store_config_proposal(Uuid::nil(), &target, "Editar".into(), base, next.clone())
            .unwrap();
        let path = hub.identity.bot_dir(target.id).join(BOT_FILE_SOUL);
        let result = hub.apply_phrase_with(proposal.id, &target, &current, &next, || {
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            Err(bad("fallo simulado"))
        });
        assert!(
            matches!(result, Err((ErrorCode::Internal, message)) if message.contains("copia de recuperación"))
        );
        assert_eq!(hub.active_bot(target.id).unwrap(), target);
        assert!(
            hub.bot_proposals(false, Some(target.id))
                .unwrap()
                .iter()
                .any(|p| p.id == proposal.id)
        );
        assert!(
            std::fs::read_dir(hub.identity.bot_dir(target.id))
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| std::fs::read_to_string(entry.path())
                    .is_ok_and(|text| text == "Alma original"))
        );
    }

    #[test]
    fn review_own_rule_uses_current_config_instead_of_stale_bot() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[omabot_proto::CAP_VAULT]);
        hub.put_bot_file(bot.id, BOT_FILE_AGENTS.into(), "Reglas vigentes".into())
            .unwrap();
        let current = hub.active_bot(bot.id).unwrap();
        let mut spec = BotSpec::from(&current);
        spec.capabilities.clear();
        hub.update_bot(bot.id, spec).unwrap();
        let proposal = hub
            .propose_own_rule(&bot, "Añadir una regla", "Actualizar")
            .unwrap();
        let stored = hub
            .dbx(|s| s.get_bot_proposal(proposal.id))
            .unwrap()
            .unwrap();
        assert_eq!(stored.before.instructions, "Reglas vigentes");
        assert!(stored.before.capabilities.is_empty());
        assert!(stored.after.instructions.contains("Añadir una regla"));
    }

    #[test]
    fn review_revert_preserves_current_name_and_workdir() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[]);
        hub.put_bot_file(bot.id, BOT_FILE_AGENTS.into(), "Antes".into())
            .unwrap();
        let version = hub.bot_versions(bot.id, None).unwrap()[0].version;
        hub.put_bot_file(bot.id, BOT_FILE_AGENTS.into(), "Después".into())
            .unwrap();
        let current = hub.active_bot(bot.id).unwrap();
        let mut renamed = BotSpec::from(&current);
        renamed.name = "Faro nuevo".into();
        hub.update_bot(bot.id, renamed).unwrap();
        let (restored, _) = hub.revert_bot(bot.id, version).unwrap();
        assert_eq!(restored.name, "Faro nuevo");
        assert_eq!(restored.workdir, current.workdir);
        assert_eq!(
            hub.identity
                .complete_bot_file(bot.id, BOT_FILE_AGENTS)
                .unwrap()
                .content,
            "Antes"
        );
    }

    #[test]
    fn review_checked_update_rejects_identity_texts_without_changing_state() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[omabot_proto::CAP_VAULT]);
        let file = hub
            .identity
            .complete_bot_file(bot.id, BOT_FILE_SOUL)
            .unwrap();
        let before = hub.bot_versions(bot.id, None).unwrap();
        for is_soul in [true, false] {
            let mut spec = BotSpec::from(&bot);
            spec.soul = is_soul.then(|| "Otra alma".into());
            spec.instructions = (!is_soul).then(|| "Otras reglas".into());
            spec.capabilities.clear();
            assert!(hub.update_bot_checked(bot.id, spec, &bot).is_err());
            assert_eq!(hub.active_bot(bot.id).unwrap(), bot);
            assert_eq!(
                hub.identity
                    .complete_bot_file(bot.id, BOT_FILE_SOUL)
                    .unwrap(),
                file
            );
            assert_eq!(hub.bot_versions(bot.id, None).unwrap(), before);
        }
    }

    #[test]
    fn review_composite_and_front_grant_preserve_capability_changes_in_both_orders() {
        use omabot_proto::IdentitySnapshot;
        use std::sync::{Arc, Barrier};
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[omabot_proto::CAP_VAULT]);
        let guard = lock(&hub.config_lock);
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = barrier.clone();
        let worker_hub = hub.clone();
        let id = bot.id;
        let worker = std::thread::spawn(move || {
            worker_barrier.wait();
            worker_hub.set_front(id, true)
        });
        barrier.wait();
        let mut removed = BotSpec::from(&bot);
        removed.capabilities.clear();
        hub.dbx(|s| s.update_bot(bot.id, &removed)).unwrap();
        drop(guard);
        worker.join().unwrap().unwrap();
        let current = hub.active_bot(bot.id).unwrap();
        assert!(current.capabilities.contains(&CAP_COORDINATION.to_owned()));
        assert!(
            !current
                .capabilities
                .contains(&omabot_proto::CAP_VAULT.to_owned())
        );
        let snapshot = |name| {
            let f = hub.identity.complete_bot_file(bot.id, name).unwrap();
            IdentitySnapshot {
                exists: f.exists,
                content: f.content,
            }
        };
        let soul = snapshot(BOT_FILE_SOUL);
        let agents = snapshot(BOT_FILE_AGENTS);
        assert!(matches!(
            hub.update_bot_composite(
                bot.id,
                removed,
                &bot,
                [&soul, &agents],
                [&soul.content, &agents.content]
            ),
            Err((ErrorCode::Conflict, _))
        ));
        assert_eq!(hub.active_bot(bot.id).unwrap(), current);
    }

    #[test]
    fn review_composite_reports_failed_restore_and_preserves_backup_and_database() {
        use omabot_proto::IdentitySnapshot;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[]);
        hub.identity
            .write_bot_file(bot.id, BOT_FILE_SOUL, "Alma original")
            .unwrap();
        let snapshot = |name| {
            let f = hub.identity.complete_bot_file(bot.id, name).unwrap();
            IdentitySnapshot {
                exists: f.exists,
                content: f.content,
            }
        };
        let soul = snapshot(BOT_FILE_SOUL);
        let agents = snapshot(BOT_FILE_AGENTS);
        let before = hub.bot_versions(bot.id, None).unwrap();
        let path = hub.identity.bot_dir(bot.id).join(BOT_FILE_SOUL);
        let result = hub.update_bot_composite_with(
            bot.id,
            BotSpec::from(&bot),
            &bot,
            [&soul, &agents],
            ["Alma nueva", "Reglas nuevas"],
            || {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
                Err(bad("fallo simulado"))
            },
        );
        assert!(
            matches!(result, Err((ErrorCode::Internal, message)) if message.contains("copia de recuperación"))
        );
        assert_eq!(hub.active_bot(bot.id).unwrap(), bot);
        assert_eq!(snapshot(BOT_FILE_AGENTS), agents);
        assert!(
            std::fs::read_dir(hub.identity.bot_dir(bot.id))
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| std::fs::read_to_string(entry.path())
                    .is_ok_and(|text| text == soul.content))
        );
        std::fs::remove_dir(&path).unwrap();
        hub.identity
            .write_bot_file(bot.id, BOT_FILE_SOUL, &soul.content)
            .unwrap();
        assert_eq!(hub.bot_versions(bot.id, None).unwrap(), before);
    }

    #[test]
    fn composite_save_commits_both_files_and_keeps_history() {
        use omabot_proto::IdentitySnapshot;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[]);
        let snapshot = |name| {
            let file = hub.identity.complete_bot_file(bot.id, name).unwrap();
            IdentitySnapshot {
                exists: file.exists,
                content: file.content,
            }
        };
        let before = hub.bot_versions(bot.id, None).unwrap();
        let soul = snapshot(BOT_FILE_SOUL);
        let agents = snapshot(BOT_FILE_AGENTS);
        let mut spec = BotSpec::from(&bot);
        spec.name = "Faro nuevo".into();
        let result = hub
            .update_bot_composite(
                bot.id,
                spec,
                &bot,
                [&soul, &agents],
                ["Alma nueva", "Reglas nuevas"],
            )
            .unwrap();
        assert!(matches!(result, Reply::Bot { bot } if bot.name == "Faro nuevo"));
        assert_eq!(snapshot(BOT_FILE_SOUL).content, "Alma nueva");
        assert_eq!(snapshot(BOT_FILE_AGENTS).content, "Reglas nuevas");
        assert_ne!(hub.bot_versions(bot.id, None).unwrap(), before);
    }

    #[test]
    fn composite_save_sees_capability_removal_while_waiting_for_lock() {
        use omabot_proto::IdentitySnapshot;
        use std::sync::{Arc, Barrier};
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[omabot_proto::CAP_VAULT]);
        let snapshot = |name| {
            let file = hub.identity.complete_bot_file(bot.id, name).unwrap();
            IdentitySnapshot {
                exists: file.exists,
                content: file.content,
            }
        };
        let soul = snapshot(BOT_FILE_SOUL);
        let agents = snapshot(BOT_FILE_AGENTS);
        let guard = lock(&hub.config_lock);
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = barrier.clone();
        let worker_hub = hub.clone();
        let expected = bot.clone();
        let worker = std::thread::spawn(move || {
            worker_barrier.wait();
            worker_hub.update_bot_composite(
                expected.id,
                BotSpec::from(&expected),
                &expected,
                [&soul, &agents],
                ["Alma nueva", "Reglas nuevas"],
            )
        });
        barrier.wait();
        let mut removal = BotSpec::from(&bot);
        removal.capabilities.clear();
        hub.dbx(|store| store.update_bot(bot.id, &removal)).unwrap();
        drop(guard);
        assert!(matches!(
            worker.join().unwrap(),
            Err((ErrorCode::Conflict, _))
        ));
        assert!(hub.active_bot(bot.id).unwrap().capabilities.is_empty());
    }

    #[test]
    fn composite_save_checks_files_and_restores_them_on_database_failure() {
        use omabot_proto::IdentitySnapshot;
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Faro", &[]);
        hub.test_bot("Nombre ocupado", &[]);
        let snapshot = |name| {
            let file = hub.identity.complete_bot_file(bot.id, name).unwrap();
            IdentitySnapshot {
                exists: file.exists,
                content: file.content,
            }
        };
        let soul = snapshot(BOT_FILE_SOUL);
        let agents = snapshot(BOT_FILE_AGENTS);
        let before = hub.bot_versions(bot.id, None).unwrap();
        let mut duplicate = BotSpec::from(&bot);
        duplicate.name = "Nombre ocupado".into();
        assert!(
            hub.update_bot_composite(
                bot.id,
                duplicate,
                &bot,
                [&soul, &agents],
                ["Alma nueva", "Reglas nuevas"]
            )
            .is_err()
        );
        assert_eq!(snapshot(BOT_FILE_SOUL), soul);
        assert_eq!(snapshot(BOT_FILE_AGENTS), agents);
        assert_eq!(hub.active_bot(bot.id).unwrap(), bot);
        assert_eq!(hub.bot_versions(bot.id, None).unwrap(), before);

        hub.identity
            .write_bot_file(bot.id, BOT_FILE_AGENTS, "Cambio concurrente")
            .unwrap();
        let result = hub.update_bot_composite(
            bot.id,
            BotSpec::from(&bot),
            &bot,
            [&soul, &agents],
            ["Alma nueva", "Reglas nuevas"],
        );
        assert!(matches!(result, Err((ErrorCode::Conflict, _))));
        assert_eq!(snapshot(BOT_FILE_SOUL), soul);
        assert_eq!(snapshot(BOT_FILE_AGENTS).content, "Cambio concurrente");
        assert_eq!(hub.active_bot(bot.id).unwrap(), bot);
    }

    #[tokio::test]
    async fn checked_editor_never_restores_a_capability_removed_by_another_client() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let bot = hub.test_bot("Faro", &[omabot_proto::CAP_VAULT]);
        let proposal = hub
            .propose_bot_update(
                &coordi,
                "Faro",
                BotPatch {
                    remove_capabilities: vec![omabot_proto::CAP_VAULT.into()],
                    ..Default::default()
                },
                "Retirar acceso",
            )
            .unwrap();
        let (_, updated) = hub.accept_bot_proposal(proposal.id).unwrap();
        let before = hub.bot_versions(bot.id, None).unwrap();
        let mut stale = BotSpec::from(&bot);
        stale.name = "Faro nuevo".into();
        let failure = hub.update_bot_checked(bot.id, stale, &bot).unwrap_err();
        assert_eq!(failure.0, ErrorCode::Conflict);
        assert_eq!(hub.active_bot(bot.id).unwrap(), updated);
        assert_eq!(hub.bot_versions(bot.id, None).unwrap(), before);
        assert!(
            !updated
                .capabilities
                .contains(&omabot_proto::CAP_VAULT.into())
        );
        let result = hub
            .update_bot_checked(bot.id, BotSpec::from(&updated), &updated)
            .unwrap();
        assert!(matches!(result, Reply::Bot { bot } if bot == updated));
    }

    fn caps_patch(add: &[&str]) -> BotPatch {
        BotPatch {
            add_capabilities: add.iter().map(|c| c.to_string()).collect(),
            ..BotPatch::default()
        }
    }

    /// Criterio de #201: una propuesta no se aplica hasta aprobarla; al aceptarla se aplica y
    /// queda como versión; rechazar no toca nada.
    #[tokio::test]
    async fn proposal_applies_only_when_accepted() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let pixel = hub.test_bot("Pixel", &[CAP_MEMORY]);
        let mut events = hub.subscribe();

        let p = hub
            .propose_bot_update(
                &coordi,
                "pixel",
                BotPatch {
                    instructions: Some("Programa y prueba antes de abrir el PR.".into()),
                    add_capabilities: vec![CAP_DEV.into()],
                    ..BotPatch::default()
                },
                "Va a programar la issue 7.",
            )
            .unwrap();
        assert_eq!(p.state, BotProposalState::Pending);
        assert_eq!(p.bot_id, pixel.id);
        assert_eq!(p.proposed_by, coordi.id);
        assert!(p.sensitive(), "añadir dev se resalta");
        assert_eq!(
            p.changes.iter().map(|c| c.field).collect::<Vec<_>>(),
            [ConfigField::Instructions, ConfigField::Capabilities]
        );
        assert!(matches!(
            events.try_recv(),
            Ok(Event::BotProposalChanged { proposal }) if proposal.id == p.id
        ));

        // Pendiente: nada cambia.
        let now = hub.active_bot(pixel.id).unwrap();
        assert_eq!(now.capabilities, [CAP_MEMORY]);
        assert_eq!(hub.bot_config(&now).unwrap().instructions, "");

        let Reply::BotProposals { proposals } = hub
            .handle(Request::ListBotProposals {
                all: false,
                bot_id: Some(pixel.id),
            })
            .await
            .0
        else {
            panic!("esperaba BotProposals")
        };
        assert_eq!(proposals, vec![p.clone()]);

        // Aceptada: se aplica y queda como versión.
        let Reply::BotProposalAccepted { proposal, bot } =
            hub.handle(Request::AcceptBotProposal { id: p.id }).await.0
        else {
            panic!("esperaba BotProposalAccepted")
        };
        assert_eq!(proposal.state, BotProposalState::Accepted);
        assert_eq!(bot.capabilities, [CAP_MEMORY, CAP_DEV]);
        assert_eq!(
            hub.bot_config(&bot).unwrap().instructions,
            "Programa y prueba antes de abrir el PR."
        );
        let versions = hub.bot_versions(pixel.id, None).unwrap();
        assert_eq!(versions[0].source, BotVersionSource::Proposal);
        assert_eq!(versions[0].proposal_id, Some(p.id));
        assert_eq!(Some(versions[0].version), proposal.applied_version);
        assert_eq!(versions[0].changes, p.changes);
        assert_eq!(versions[1].source, BotVersionSource::Initial);

        // Rechazada: la configuración no cambia ni se versiona.
        let q = hub
            .propose_bot_update(
                &coordi,
                "Pixel",
                BotPatch {
                    engine: Some("claude".into()),
                    ..BotPatch::default()
                },
                "Mejor motor.",
            )
            .unwrap();
        let before = hub.active_bot(pixel.id).unwrap();
        let Reply::BotProposal { proposal } =
            hub.handle(Request::RejectBotProposal { id: q.id }).await.0
        else {
            panic!("esperaba BotProposal")
        };
        assert_eq!(proposal.state, BotProposalState::Rejected);
        assert_eq!(hub.active_bot(pixel.id).unwrap(), before);
        assert_eq!(hub.bot_versions(pixel.id, None).unwrap().len(), 2);

        // Ya decididas: conflict; desconocida: not_found.
        for (req, code) in [
            (Request::AcceptBotProposal { id: q.id }, ErrorCode::Conflict),
            (Request::RejectBotProposal { id: p.id }, ErrorCode::Conflict),
            (
                Request::AcceptBotProposal { id: Uuid::now_v7() },
                ErrorCode::NotFound,
            ),
        ] {
            assert!(
                matches!(hub.handle(req).await.0, Reply::Error { code: c, .. } if c == code),
                "{code:?}"
            );
        }
        assert!(hub.bot_proposals(false, None).unwrap().is_empty());
        assert_eq!(hub.bot_proposals(true, None).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn self_grant_needs_approval_and_conflicts_are_detected() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        // Coordi se propone a sí misma `dev`: queda pendiente y resaltada, no se aplica.
        let p = hub
            .propose_bot_update(
                &coordi,
                &coordi.id.to_string(),
                caps_patch(&[CAP_DEV]),
                "Para programar yo.",
            )
            .unwrap();
        assert!(p.sensitive());
        assert_eq!(
            hub.active_bot(coordi.id).unwrap().capabilities,
            [CAP_COORDINATION]
        );

        // Si la persona cambia el mismo campo entre medias, aceptar da conflict y no pisa.
        hub.test_set_caps(&coordi, &[CAP_COORDINATION, CAP_MEMORY]);
        let e = hub.accept_bot_proposal(p.id).unwrap_err();
        assert_eq!(e.0, ErrorCode::Conflict, "{}", e.1);
        assert_eq!(
            hub.active_bot(coordi.id).unwrap().capabilities,
            [CAP_COORDINATION, CAP_MEMORY]
        );
        assert_eq!(
            hub.dbx(|s| s.get_bot_proposal(p.id))
                .unwrap()
                .unwrap()
                .proposal
                .state,
            BotProposalState::Pending
        );
        // Un cambio en otro campo no impide aceptarla.
        let pixel = hub.test_bot("Pixel", &[]);
        let q = hub
            .propose_bot_update(
                &coordi,
                "Pixel",
                BotPatch {
                    model: Some("sonnet".into()),
                    ..BotPatch::default()
                },
                "Más rápido.",
            )
            .unwrap();
        hub.put_bot_file(pixel.id, BOT_FILE_SOUL.into(), "Alegre.".into())
            .unwrap();
        let (_, bot) = hub.accept_bot_proposal(q.id).unwrap();
        assert_eq!(bot.model.as_deref(), Some("sonnet"));
        assert_eq!(hub.bot_config(&bot).unwrap().soul, "Alegre.");
    }

    #[tokio::test]
    async fn invalid_or_empty_proposals_are_refused() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        hub.test_bot("Pixel", &[CAP_MEMORY]);
        for (patch, reason) in [
            (BotPatch::default(), "nada"),
            (caps_patch(&[CAP_MEMORY]), "ya la tiene"),
            (caps_patch(&["volar"]), "desconocida"),
            (
                BotPatch {
                    engine: Some("inventado".into()),
                    ..BotPatch::default()
                },
                "motor",
            ),
            (
                BotPatch {
                    remove_capabilities: vec![CAP_DEV.into()],
                    ..BotPatch::default()
                },
                "no la tiene",
            ),
            (caps_patch(&[CAP_DEV]), " "),
        ] {
            let e = hub
                .propose_bot_update(&coordi, "Pixel", patch, reason)
                .unwrap_err();
            assert_eq!(e.0, ErrorCode::BadRequest, "{reason}: {}", e.1);
        }
        let e = hub
            .propose_bot_update(&coordi, "Nadie", caps_patch(&[CAP_DEV]), "x")
            .unwrap_err();
        assert_eq!(e.0, ErrorCode::NotFound);
        hub.propose_bot_update(&coordi, "Pixel", caps_patch(&[CAP_DEV]), "x")
            .unwrap();
        let e = hub
            .propose_bot_update(&coordi, "Pixel", caps_patch(&[CAP_DEV]), "otra vez")
            .unwrap_err();
        assert_eq!(e.0, ErrorCode::Conflict);
        // Secretos fuera del texto propuesto y del motivo.
        let p = hub
            .propose_bot_update(
                &coordi,
                "Pixel",
                BotPatch {
                    instructions: Some(
                        concat!("Usa la clave gh", "p_abcdefghijklmnopqrstuvwxyz0123456789").into(),
                    ),
                    ..BotPatch::default()
                },
                concat!("password=", "aaaaaaaaaaaa"),
            )
            .unwrap();
        let text = serde_json::to_string(&p).unwrap();
        assert!(
            !text.contains("ghp_abc") && !text.contains("aaaaaaaa"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn history_records_manual_changes_and_revert_creates_a_version() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        hub.put_bot_file(bot.id, BOT_FILE_AGENTS.into(), "Uno.".into())
            .unwrap();
        hub.put_bot_file(bot.id, BOT_FILE_AGENTS.into(), "Dos.".into())
            .unwrap();
        // La memoria no es configuración.
        hub.put_bot_file(
            bot.id,
            omabot_proto::BOT_FILE_MEMORY.into(),
            "- nota".into(),
        )
        .unwrap();
        let versions = hub.bot_versions(bot.id, None).unwrap();
        assert_eq!(
            versions
                .iter()
                .map(|v| (v.version, v.source))
                .collect::<Vec<_>>(),
            [
                (3, BotVersionSource::Manual),
                (2, BotVersionSource::Manual),
                (1, BotVersionSource::Initial)
            ]
        );
        assert!(versions[2].changes.is_empty());
        let rendered: Vec<String> = versions[0].changes[0]
            .diff
            .iter()
            .map(|l| l.render())
            .collect();
        assert_eq!(rendered, ["- Uno.", "+ Dos."]);
        // Con límite, la más antigua devuelta trae su diff igualmente.
        let two = hub.bot_versions(bot.id, Some(2)).unwrap();
        assert_eq!(two.len(), 2);
        assert!(!two[1].changes.is_empty());

        // Revertir a la 2 crea la 4 y deja el fichero como estaba.
        let Reply::BotReverted {
            bot: reverted,
            version,
        } = hub
            .handle(Request::RevertBot {
                bot_id: bot.id,
                version: 2,
            })
            .await
            .0
        else {
            panic!("esperaba BotReverted")
        };
        assert_eq!(version.version, 4);
        assert_eq!(version.source, BotVersionSource::Revert);
        assert_eq!(version.reverted_to, Some(2));
        assert_eq!(hub.bot_config(&reverted).unwrap().instructions, "Uno.");
        assert_eq!(reverted.instructions.as_deref(), Some("Uno."));
        // A la misma configuración: bad_request; a una que no existe: not_found.
        for (v, code) in [(2, ErrorCode::BadRequest), (9, ErrorCode::NotFound)] {
            let r = hub
                .handle(Request::RevertBot {
                    bot_id: bot.id,
                    version: v,
                })
                .await
                .0;
            assert!(
                matches!(r, Reply::Error { code: c, .. } if c == code),
                "{r:?}"
            );
        }
        // Un cambio a mano en disco entra como versión al mirar el historial.
        std::fs::write(
            hub.identity.bot_file(bot.id, BOT_FILE_AGENTS).unwrap().path,
            "Tres.",
        )
        .unwrap();
        let versions = hub.bot_versions(bot.id, None).unwrap();
        assert_eq!(versions[0].version, 5);
        assert_eq!(versions[0].source, BotVersionSource::Manual);
    }
}
