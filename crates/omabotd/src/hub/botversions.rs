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
        let current = self.ensure_version(bot)?.config.instructions;
        let instructions = append_rule(&current, &rule);
        self.propose_bot_update(
            bot,
            &bot.id.to_string(),
            BotPatch {
                instructions: Some(instructions),
                ..Default::default()
            },
            reason,
        )
    }

    /// Configuración actual de un bot: motor, modelo y capacidades del store, y alma e
    /// instrucciones de sus ficheros (la fuente de verdad).
    fn bot_config(&self, bot: &Bot) -> Result<BotConfig, Failure> {
        let text = |name| -> Result<String, Failure> {
            let file = self
                .identity
                .bot_file(bot.id, name)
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
        let base = self.ensure_version(target)?;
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
            rule.note = Some(format!("Propuesta de {}", proposer.name)).map(|n| {
                n.chars()
                    .take(omabot_proto::permissions::MAX_NOTE)
                    .collect()
            });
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
        let spec = self.validate_spec(BotSpec {
            engine: Some(after.engine.clone()),
            model: after.model.clone(),
            soul: Some(after.soul.clone()),
            instructions: Some(after.instructions.clone()),
            capabilities: after.capabilities.clone(),
            ..BotSpec::from(target)
        })?;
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
            .filter(|p| p.proposal.proposed_by == proposer.id)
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
                proposed_by: proposer.id,
                reason,
                state: BotProposalState::Pending,
                base_version: Some(base.version.version),
                applied_version: None,
                created_at_ms: now_ms(),
                decided_at_ms: None,
                changes: vec![],
            },
            before,
            after,
        };
        self.dbx(|s| s.insert_bot_proposal(&stored))?;
        let proposal = with_changes(stored);
        tracing::info!(proposer = %proposer.id, bot = %target.id, proposal = %proposal.id,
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
        let _guard = lock(&self.config_lock);
        let stored = self.pending_bot_proposal(id)?;
        let target = self.active_bot(stored.proposal.bot_id).map_err(|_| {
            (
                ErrorCode::Conflict,
                "el bot de esa propuesta ya no está en el equipo: recházala".to_owned(),
            )
        })?;
        let current = self.ensure_version(&target)?.config;
        let mut next = current.clone();
        for change in diff_configs(&stored.before, &stored.after) {
            let field = change.field;
            let (now, was, wanted) = (
                field_value(&current, field),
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
        let bot = if next != current {
            self.apply_config(&target, &next)?
        } else {
            target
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
        let bot = self.active_bot(bot_id)?;
        let limit = limit
            .unwrap_or(DEFAULT_BOT_VERSIONS)
            .clamp(1, MAX_BOT_VERSIONS);
        let _guard = lock(&self.config_lock);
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
        let bot = self.active_bot(bot_id)?;
        let _guard = lock(&self.config_lock);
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
