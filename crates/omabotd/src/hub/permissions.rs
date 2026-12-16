//! Reglas de permisos por bot (#69).
//!
//! Cada bot tiene una lista ordenada de reglas `allow` / `review` / `ask` / `deny` (ver el crate
//! `omabot-permissions`) que forma parte de su configuración versionada (#201):
//!
//! - la persona las lista y cambia (`list_permission_rules`, `set_permission_rules`, la CLI y
//!   la app); cada cambio queda como versión `manual`;
//! - «siempre» al responder una petición de permiso del motor crea una regla `allow` exacta y
//!   una versión `approval`;
//! - un bot solo puede proponerlas con `bot_update` (la persona acepta o rechaza);
//! - lo que [`grant_forbidden`] prohíbe se deniega antes de mirar las reglas, y ninguna regla
//!   `allow` lo puede cubrir (ni se acepta al guardarla).
//!
//! Se aplican en el puente de permisos del motor (`approval_prompt`), en las herramientas de
//! omaBOT (antes de llamarlas) y, las que se traducen 1:1, en los argumentos de Claude Code
//! (`--allowedTools`, `--disallowedTools` y la lista `ask` de `--settings`).

use std::sync::Arc;

use std::time::Duration;

use omabot_proto::permissions::{
    self as perms, Effect, Target, claude_allowed_tools, claude_rule, evaluate_scoped,
};
use omabot_proto::{
    Approval, Bot, BotId, BotSpec, BotVersionSource, Event, PermissionRule, Question,
    QuestionState, Reply, TurnOrigin, Urgency,
};
use serde_json::Value;

use super::approvals::{grant_forbidden, is_affirmative};
use super::origin::TurnInfo;
use super::{AskOptions, AskOutcome, Failure, Hub, bad, lock, not_found};
use crate::floor::explain::{CommandExplanation, explain_command};
use crate::prompts::Role;

/// Prefijo de la acción de las aprobaciones que vienen del motor (`tool:Bash`).
pub(crate) const ENGINE_ACTION_PREFIX: &str = "tool:";
/// Opciones de las preguntas por una regla `ask` (la segura, la última).
const ALLOW: &str = "Permitir";
const DENY: &str = "Denegar";
/// Aprobaciones de la persona que hacen falta para sugerir una regla (#345).
pub(crate) const SUGGEST_AFTER: usize = 3;
/// Ventana en la que se cuentan (y en la que una sugerencia rechazada no se repite).
const SUGGEST_WINDOW_MS: i64 = 30 * 24 * 3600 * 1000;
/// Argumentos que hacen de alcance de una herramienta de omaBOT, por orden de preferencia.
const OMABOT_SCOPE_KEYS: &[&str] = &[
    "repo", "bot", "channel", "path", "url", "branch", "task_id", "task", "name",
];

/// Motivo por el que lo que pide `tool` sobre `scope` nunca se concede (fusionar, secretos…,
/// o el suelo de seguridad, #58, que tampoco deja permitir lo que siempre se pregunta).
pub(crate) fn forbidden_reason(tool: &str, scope: &str) -> Option<String> {
    let canonical = perms::canonical_tool(tool);
    let ctx = crate::floor::FloorCtx::ambient();
    if let Some(why) = crate::floor::check_scope(&canonical, scope, &ctx).reason() {
        return Some(format!("suelo de seguridad: {why}"));
    }
    match canonical.as_str() {
        "Bash" => explain_command(scope, None)
            .forbidden(scope)
            .map(str::to_owned),
        "Edit" => None,
        _ => {
            let approval = Approval {
                action: format!("{ENGINE_ACTION_PREFIX}{tool}"),
                scope: scope.to_owned(),
            };
            grant_forbidden(&approval, "").map(str::to_owned)
        }
    }
}

/// Alcance de una llamada a una herramienta de omaBOT: el primero de
/// [`OMABOT_SCOPE_KEYS`] que traiga como texto (o número), o nada.
pub(crate) fn omabot_scope(args: &Value) -> String {
    OMABOT_SCOPE_KEYS
        .iter()
        .find_map(|k| match args.get(*k)? {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Cómo ha quedado una petición tras mirar las reglas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuleVerdict {
    /// Ninguna regla casa: lo de siempre (preguntar, en el motor; usarla, en omaBOT).
    NoRule,
    /// Una regla la permite (su índice, 0 el primero, y la regla).
    Allow(usize, PermissionRule),
    /// Una regla pide auto-revisión si es posible, o pregunta a la persona.
    Review(usize, PermissionRule),
    /// Una regla obliga a preguntar, sin concesiones de sesión.
    Ask(usize, PermissionRule),
    /// Una regla la deniega.
    Deny(usize, PermissionRule),
}

impl RuleVerdict {
    /// «la regla 2 (deny Bash(rm*))».
    pub(crate) fn rule_text(&self) -> String {
        match self {
            RuleVerdict::NoRule => String::new(),
            RuleVerdict::Allow(i, r)
            | RuleVerdict::Review(i, r)
            | RuleVerdict::Ask(i, r)
            | RuleVerdict::Deny(i, r) => {
                format!("la regla {} ({})", i + 1, r.describe())
            }
        }
    }
}

/// Reglas del bot `rules` para `tool` sobre `target` en un turno de `origin` (#342: las
/// reglas con `@origen` solo valen en esos turnos).
pub(crate) fn verdict(
    rules: &[PermissionRule],
    tool: &str,
    target: &Target,
    origin: Option<TurnOrigin>,
) -> RuleVerdict {
    verdict_scoped(rules, tool, target, origin, false)
}

pub(crate) fn verdict_scoped(
    rules: &[PermissionRule],
    tool: &str,
    target: &Target,
    origin: Option<TurnOrigin>,
    verified_worktree: bool,
) -> RuleVerdict {
    let d = evaluate_scoped(rules, tool, target, origin, verified_worktree);
    match d.rule {
        None => RuleVerdict::NoRule,
        Some((i, r)) => match d.effect {
            Effect::Allow => RuleVerdict::Allow(i, r.clone()),
            Effect::Ask => RuleVerdict::Ask(i, r.clone()),
            Effect::Review => RuleVerdict::Review(i, r.clone()),
            Effect::Deny => RuleVerdict::Deny(i, r.clone()),
        },
    }
}

/// Reglas del bot para una orden de shell (#341), mirando también lo que de verdad se
/// ejecuta ([`CommandExplanation`]):
///
/// - una regla `deny` o `ask` vale si casa con la orden entera o con cualquiera de las
///   órdenes de dentro, ya desenvueltas (`sudo rm …`, `sh -c 'rm …'`, `$(rm …)`);
/// - una regla `allow` exacta (lo que crea «siempre») cubre esa orden tal cual, si se ha
///   podido leer entera;
/// - una regla `allow` con comodines solo la cubre si se ha podido leer entera, no esconde lo
///   que ejecuta (`eval "$X"`, `base64 -d | sh`, un programa en una variable…) y cada orden de
///   dentro que va envuelta o anidada la permite también una regla: `Bash(env:*)` no permite
///   `env X=1 sh -c 'rm …'`;
/// - sin regla para la orden entera, una regla de la orden de dentro la cubre si solo lleva
///   delante asignaciones o envoltorios que no cambian lo que hace (`RUST_LOG=1 cargo test`,
///   `timeout 60 cargo test`), sin redirecciones a ficheros.
///
/// Devuelve el veredicto y, si una regla `allow` no ha bastado, por qué (para la tarjeta).
pub(crate) fn command_verdict(
    rules: &[PermissionRule],
    tool: &str,
    cmd: &str,
    expl: &CommandExplanation,
    origin: Option<TurnOrigin>,
) -> (RuleVerdict, Option<String>) {
    command_verdict_scoped(rules, tool, cmd, expl, origin, false)
}

pub(crate) fn command_verdict_scoped(
    rules: &[PermissionRule],
    tool: &str,
    cmd: &str,
    expl: &CommandExplanation,
    origin: Option<TurnOrigin>,
    verified_worktree: bool,
) -> (RuleVerdict, Option<String>) {
    let verdict = |target: &Target| verdict_scoped(rules, tool, target, origin, verified_worktree);
    let base = verdict(&Target::for_tool(tool, cmd));
    let rank = |v: &RuleVerdict| match v {
        RuleVerdict::NoRule => 0,
        RuleVerdict::Allow(..) => 1,
        RuleVerdict::Review(..) => 2,
        RuleVerdict::Ask(..) => 3,
        RuleVerdict::Deny(..) => 4,
    };
    // Lo que dicen las reglas de cada orden de dentro (por su nombre y como se escribió).
    let inner: Vec<RuleVerdict> = expl
        .parts
        .iter()
        .map(|p| {
            let a = verdict(&Target::Command(p.canonical.clone()));
            let b = verdict(&Target::Command(p.text.clone()));
            if rank(&b) > rank(&a) { b } else { a }
        })
        .collect();
    if matches!(base, RuleVerdict::Deny(..)) {
        return (base, None);
    }
    if let Some(d) = inner.iter().find(|v| matches!(v, RuleVerdict::Deny(..))) {
        return (d.clone(), None);
    }
    if matches!(base, RuleVerdict::Ask(..)) {
        return (base, None);
    }
    if let Some(a) = inner.iter().find(|v| matches!(v, RuleVerdict::Ask(..))) {
        return (a.clone(), None);
    }
    if matches!(base, RuleVerdict::Review(..)) {
        return (base, None);
    }
    if let Some(r) = inner.iter().find(|v| matches!(v, RuleVerdict::Review(..))) {
        return (r.clone(), None);
    }
    match &base {
        RuleVerdict::Allow(_, rule) => {
            let why = if !expl.parsed {
                Some(format!(
                    "{} la permitiría, pero la orden no se puede leer entera{}",
                    base.rule_text(),
                    expl.problem
                        .as_deref()
                        .map(|p| format!(" ({p})"))
                        .unwrap_or_default()
                ))
            } else if rule.is_exact() {
                None
            } else if let Some(o) = expl.opaque.first() {
                Some(format!("{} la permitiría, pero {o}", base.rule_text()))
            } else {
                expl.parts
                    .iter()
                    .zip(&inner)
                    .find(|(p, v)| {
                        (p.nested || !p.wrappers.is_empty() || expl.parts.len() > 1)
                            && !matches!(v, RuleVerdict::Allow(..))
                    })
                    .map(|(p, _)| {
                        format!(
                            "{} cubre la orden por fuera, pero dentro se ejecuta «{}», que                              ninguna regla permite",
                            base.rule_text(),
                            p.text
                        )
                    })
            };
            match why {
                Some(w) => (RuleVerdict::NoRule, Some(w)),
                None => (base, None),
            }
        }
        _ => {
            // Desenvuelta: `RUST_LOG=1 timeout 60 cargo test` con `Bash(cargo test:*)`.
            if let ([part], [v @ RuleVerdict::Allow(..)]) =
                (expl.parts.as_slice(), inner.as_slice())
                && expl.parsed
                && expl.opaque.is_empty()
                && !part.redirects
                && part.plainly_wrapped()
            {
                return (v.clone(), None);
            }
            (RuleVerdict::NoRule, None)
        }
    }
}

/// Reglas en la sintaxis de Claude Code para un turno: `allow` (1:1 y sin lo prohibido),
/// `deny` y `ask`.
pub(crate) struct ClaudeLists {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub ask: Vec<String>,
}

/// Las listas de Claude Code para un turno de `origin`: solo las reglas que valen en él, ya
/// sin el origen (#342).
pub(crate) fn claude_lists_for(
    rules: &[PermissionRule],
    origin: Option<TurnOrigin>,
) -> ClaudeLists {
    let rules: Vec<PermissionRule> = rules
        .iter()
        .filter(|r| r.applies_to(origin))
        .map(|r| PermissionRule {
            origins: Vec::new(),
            ..r.clone()
        })
        .collect();
    claude_lists(&rules)
}

pub(crate) fn claude_lists(rules: &[PermissionRule]) -> ClaudeLists {
    let allow = claude_allowed_tools(rules, |tool, scope| {
        forbidden_reason(tool, scope).is_some()
            || (tool == "Edit" && super::approvals::prose_forbidden(scope).is_some())
    });
    let mut deny = Vec::new();
    let mut ask = Vec::new();
    for r in rules {
        let Some(t) = claude_rule(r) else { continue };
        let list = if r.effect == Effect::Deny {
            &mut deny
        } else {
            &mut ask
        };
        if !list.contains(&t) {
            list.push(t);
        }
    }
    ClaudeLists { allow, deny, ask }
}

/// Comprueba una lista de reglas antes de guardarla: forma, tope y que ningún `allow` cubra
/// algo que nunca se concede.
pub(crate) fn check_rules(rules: &[PermissionRule]) -> Result<(), Failure> {
    perms::validate_rules(rules).map_err(|e| bad(e.to_string()))?;
    for (i, r) in rules.iter().enumerate() {
        if r.effect == Effect::Allow
            && let Some(why) = forbidden_reason(&r.tool, r.matching_scope())
        {
            return Err(bad(format!(
                "regla {} ({}): no se puede permitir, {why}",
                i + 1,
                r.describe()
            )));
        }
    }
    Ok(())
}

const DEVELOPER_PATHS: &[&str] = &[
    "crates/**",
    "apps/**",
    "docs/**",
    "prompts/**",
    "scripts/**",
    "packaging/**",
    "Cargo.toml",
    "Cargo.lock",
    "*.md",
    "deny.toml",
];

fn developer_rules() -> Vec<PermissionRule> {
    DEVELOPER_PATHS
        .iter()
        .map(|&scope| PermissionRule::new(Effect::Allow, "Edit", format!("worktree:{scope}")))
        .chain(
            crate::floor::developer_commands()
                .map(|cmd| PermissionRule::new(Effect::Allow, "Bash", format!("worktree:{cmd}:*"))),
        )
        .collect()
}

pub(super) fn initial_rules(spec: &BotSpec) -> Result<Vec<PermissionRule>, Failure> {
    let rules = if Role::for_config(spec.template.as_deref(), &spec.capabilities) == Role::Developer
    {
        developer_rules()
    } else {
        Vec::new()
    };
    check_rules(&rules)?;
    Ok(rules)
}

impl Hub {
    /// Reglas de un bot activo, en orden.
    pub(crate) fn permission_rules(&self, bot_id: BotId) -> Result<Vec<PermissionRule>, Failure> {
        self.active_bot(bot_id)?;
        self.dbx(|s| s.bot_permissions(bot_id))
    }

    /// Reglas para decidir (sin fallar: si no se pueden leer, ninguna, y se avisa).
    pub(crate) fn rules_or_none(&self, bot_id: BotId) -> Vec<PermissionRule> {
        self.dbx(|s| s.bot_permissions(bot_id))
            .unwrap_or_else(|(_, e)| {
                tracing::warn!(bot = %bot_id, "no se pudieron leer las reglas de permisos: {e}");
                vec![]
            })
    }

    pub(crate) fn permission_rules_reply(&self, bot_id: BotId) -> Result<Reply, Failure> {
        let rules = self.permission_rules(bot_id)?;
        // Lo que se le pasa a Claude Code en un turno de la persona.
        let claude_allowed_tools = claude_lists_for(&rules, Some(TurnOrigin::Person)).allow;
        Ok(Reply::PermissionRules {
            bot_id,
            rules,
            claude_allowed_tools,
        })
    }

    /// Guarda las reglas del bot (ya comprobadas) y avisa. Quien la llama tiene `config_lock`
    /// y registra las versiones.
    pub(super) fn store_permission_rules(
        &self,
        bot_id: BotId,
        rules: &[PermissionRule],
    ) -> Result<(), Failure> {
        if !self.dbx(|s| s.set_bot_permissions(bot_id, rules))? {
            return Err(not_found(format!("no existe el bot {bot_id}")));
        }
        self.emit(Event::PermissionRulesChanged {
            bot_id,
            rules: rules.to_vec(),
        });
        Ok(())
    }

    /// `set_permission_rules` de la persona: sustituye la lista y queda como versión `manual`.
    pub(crate) fn set_permission_rules(
        &self,
        bot_id: BotId,
        rules: Vec<PermissionRule>,
    ) -> Result<Reply, Failure> {
        let rules: Vec<PermissionRule> = rules.into_iter().map(clean_rule).collect();
        check_rules(&rules)?;
        let bot = self.active_bot(bot_id)?;
        {
            let _guard = lock(&self.config_lock);
            self.ensure_version(&bot)?;
            self.store_permission_rules(bot_id, &rules)?;
            self.record_version_logged(bot_id, BotVersionSource::Manual);
        }
        tracing::info!(bot = %bot_id, rules = rules.len(), "reglas de permisos cambiadas");
        self.permission_rules_reply(bot_id)
    }

    pub(super) fn apply_developer_permission_rules(&self, bot_id: BotId) -> Result<Reply, Failure> {
        let _guard = lock(&self.config_lock);
        let bot = self.active_bot(bot_id)?;
        if Role::of(&bot) != Role::Developer {
            return Err(bad(
                "las reglas de programador solo se aplican a bots programadores",
            ));
        }
        let mut rules = self.dbx(|s| s.bot_permissions(bot_id))?;
        let missing: Vec<_> = developer_rules()
            .into_iter()
            .filter(|candidate| {
                !rules.iter().any(|r| {
                    r.effect == candidate.effect
                        && r.tool.eq_ignore_ascii_case(&candidate.tool)
                        && r.matching_scope() == candidate.matching_scope()
                        && r.origins.is_empty()
                })
            })
            .collect();
        if !missing.is_empty() {
            check_rules(&missing)?;
            if rules.len() + missing.len() > perms::MAX_RULES {
                return Err(bad(format!(
                    "como mucho {} reglas por bot",
                    perms::MAX_RULES
                )));
            }
            rules.extend(missing);
            self.ensure_version(&bot)?;
            self.store_permission_rules(bot_id, &rules)?;
            self.record_version_logged(bot_id, BotVersionSource::Manual);
            tracing::info!(bot = %bot_id, rules = rules.len(), "reglas de programador aplicadas");
        }
        self.permission_rules_reply(bot_id)
    }

    /// Regla `allow` que crearía «siempre» en esta pregunta, o por qué no se puede. No cambia
    /// nada.
    pub(crate) fn always_rule_for(
        &self,
        q: &Question,
        approval: &Approval,
    ) -> Result<PermissionRule, Failure> {
        let not_allowed = |why: &str| bad(format!("esta pregunta no admite «siempre»: {why}"));
        let Some(tool) = approval.action.strip_prefix(ENGINE_ACTION_PREFIX) else {
            return Err(not_allowed(
                "solo las peticiones de permiso del motor se convierten en regla",
            ));
        };
        let scope = approval.scope.as_str();
        if scope.contains(crate::redact::MARK) || scope.contains("[redactado") {
            return Err(not_allowed("el alcance lleva datos ocultos"));
        }
        if scope.contains("…#") {
            return Err(not_allowed(
                "el alcance es demasiado largo para una regla exacta",
            ));
        }
        let mut rule = perms::rule_for_request(tool, scope)
            .ok_or_else(|| not_allowed("no se puede expresar como regla"))?;
        if let Some(why) = forbidden_reason(&rule.tool, &rule.scope) {
            return Err(not_allowed(&why));
        }
        rule.note = Some(clip(
            &format!("«Siempre» en la pregunta {}", q.id),
            perms::MAX_NOTE,
        ));
        Ok(rule)
    }

    /// Regla sugerida de la pregunta (#345) que la persona acepta con «siempre»: tiene que
    /// ser exactamente la de `explain.suggested_rule` (el cliente no puede pedir otra), cubrir
    /// la petición y poderse permitir.
    pub(crate) fn suggested_rule_for(
        &self,
        q: &Question,
        approval: &Approval,
        requested: &str,
    ) -> Result<PermissionRule, Failure> {
        let not_allowed = |why: &str| bad(format!("no se puede crear esa regla: {why}"));
        let offered = q
            .explain
            .as_ref()
            .and_then(|e| e.suggested_rule.as_deref())
            .ok_or_else(|| not_allowed("esta pregunta no sugiere ninguna regla"))?;
        if offered.trim() != requested.trim() {
            return Err(not_allowed("no es la regla que sugiere la pregunta"));
        }
        let Some(tool) = approval.action.strip_prefix(ENGINE_ACTION_PREFIX) else {
            return Err(not_allowed(
                "solo las peticiones de permiso del motor se convierten en regla",
            ));
        };
        let mut rule = PermissionRule::parse(perms::Effect::Allow, offered)
            .map_err(|e| not_allowed(&e.to_string()))?;
        if !rule.matches(tool, &Target::for_tool(tool, &approval.scope)) {
            return Err(not_allowed("no cubre lo que se pide"));
        }
        if let Some(why) = forbidden_reason(&rule.tool, &rule.scope) {
            return Err(not_allowed(&why));
        }
        rule.note = Some(clip(
            &format!("Regla sugerida aceptada en la pregunta {}", q.id),
            perms::MAX_NOTE,
        ));
        Ok(rule)
    }

    /// #345: si la persona ha aprobado ya [`SUGGEST_AFTER`] veces (en los últimos
    /// [`SUGGEST_WINDOW_MS`]) peticiones que cubriría `rule`, se le propone añadirla a las
    /// reglas del bot como una propuesta de configuración (la acepta o la rechaza ella). No se
    /// repite si ya hay una igual pendiente o la rechazó hace poco.
    pub(crate) fn propose_rule_from_history(&self, bot: &Bot, action: &str, rule: &PermissionRule) {
        let since = omabot_proto::now_ms() - SUGGEST_WINDOW_MS;
        let Ok(history) = self.dbx(|s| s.answered_approvals(bot.id, action, since, 200)) else {
            return;
        };
        let tool = action.strip_prefix(ENGINE_ACTION_PREFIX).unwrap_or(action);
        let approved = history
            .iter()
            .filter(|(scope, answer)| {
                is_affirmative(answer) && rule.matches(tool, &Target::for_tool(tool, scope))
            })
            .count();
        if approved < SUGGEST_AFTER {
            return;
        }
        let same = |r: &PermissionRule| {
            r.effect == rule.effect && r.tool == rule.tool && r.scope == rule.scope
        };
        if self.rules_or_none(bot.id).iter().any(same) {
            return;
        }
        // Una igual rechazada hace poco (o pendiente) no se vuelve a proponer.
        if let Ok(all) = self.dbx(|s| s.list_bot_proposals(false, Some(bot.id))) {
            let seen = all.iter().any(|p| {
                p.after.permissions.iter().any(same)
                    && (p.proposal.state == omabot_proto::BotProposalState::Pending
                        || p.proposal.created_at_ms >= since)
            });
            if seen {
                return;
            }
        }
        let patch = super::botversions::BotPatch {
            add_permissions: vec![PermissionRule {
                note: None,
                ..rule.clone()
            }],
            ..Default::default()
        };
        let reason = format!(
            "Sugerencia de omaBOT: has permitido {approved} veces en los últimos 30 días \
             peticiones que cubre «{}». Si la aceptas, {} no te las volverá a preguntar.",
            rule.pattern(),
            bot.name
        );
        match self.propose_bot_update(bot, &bot.id.to_string(), patch, &reason) {
            Ok(p) => tracing::info!(bot = %bot.id, proposal = %p.id, rule = %rule.describe(),
                "regla sugerida por el historial de aprobaciones"),
            Err((_, e)) => tracing::debug!(bot = %bot.id, "no se sugiere la regla: {e}"),
        }
    }

    /// Añade una regla a partir de una aprobación (si no la tenía ya) y la registra como versión
    /// `approval`.
    pub(crate) fn add_approval_rule(
        &self,
        bot_id: BotId,
        rule: PermissionRule,
    ) -> Result<PermissionRule, Failure> {
        let bot = self.active_bot(bot_id)?;
        let _guard = lock(&self.config_lock);
        self.ensure_version(&bot)?;
        let mut rules = self.dbx(|s| s.bot_permissions(bot_id))?;
        let same = |r: &PermissionRule| {
            r.effect == rule.effect && r.tool == rule.tool && r.scope == rule.scope
        };
        if !rules.iter().any(same) {
            rules.push(rule.clone());
            check_rules(&rules)?;
            self.store_permission_rules(bot_id, &rules)?;
            self.record_version_logged(bot_id, BotVersionSource::Approval);
            tracing::info!(bot = %bot_id, rule = %rule.describe(), "regla creada desde una aprobación");
        }
        Ok(rule)
    }

    /// Reglas para una herramienta de omaBOT antes de llamarla. `Ok(())`: adelante.
    /// `Err(texto)`: la regla la deniega o la persona ha dicho que no (el texto es para el
    /// modelo). Con una regla `ask`, pregunta a la persona (sin concesiones de sesión) y
    /// espera como mucho el plazo de los permisos del motor.
    pub(crate) async fn check_omabot_tool_rules(
        self: &Arc<Self>,
        bot: &Bot,
        tool: &str,
        args: &Value,
        round: bool,
    ) -> Result<(), String> {
        let rules = self.rules_or_none(bot.id);
        if rules.is_empty() {
            return Ok(());
        }
        let info = self.turn_info(bot.id);
        let scope = omabot_scope(args);
        let target = Target::for_tool(tool, &scope);
        let v = verdict(&rules, tool, &target, info.origin);
        let status = match &v {
            RuleVerdict::Allow(..) => Some("permitida"),
            RuleVerdict::Deny(..) => Some("denegada"),
            RuleVerdict::Ask(..) | RuleVerdict::Review(..) if round => Some("denegada"),
            _ => None,
        };
        if let Some(status) = status {
            self.receipt(
                super::receipts::ReceiptDraft::new("aprobacion", status)
                    .operation("regla_herramienta")
                    .bot(bot.id)
                    .actor(omabot_proto::ReceiptActor::Daemon)
                    .task(self.turn_of(bot.id).1),
            );
        }
        match &v {
            RuleVerdict::NoRule | RuleVerdict::Allow(..) => Ok(()),
            RuleVerdict::Deny(..) => {
                tracing::info!(bot = %bot.id, tool, rule = %v.rule_text(), "denegada por regla");
                Err(format!(
                    "{tool} está denegada para ti por {} que ha puesto la persona. No lo \
                     intentes de otra forma; si lo necesitas, pregúntale con ask_human.",
                    v.rule_text()
                ))
            }
            RuleVerdict::Ask(..) | RuleVerdict::Review(..) if round => {
                // En una ronda (#219) no se pregunta a la persona: lo que pide permiso, no se hace.
                tracing::info!(bot = %bot.id, tool, rule = %v.rule_text(), "ronda: regla ask, denegada");
                Err(format!(
                    "{tool} pide permiso por {} y en una ronda no se pregunta: si hace falta, \
                     propónlo con suggestion_propose o cuéntalo en tu mensaje.",
                    v.rule_text()
                ))
            }
            RuleVerdict::Ask(..) | RuleVerdict::Review(..) => {
                let scope = self.redact(&scope);
                // Lo invisible o bidi, a la vista (#71).
                let (visible, hidden) = crate::injection::approval_text(&scope);
                let shown = if visible.is_empty() {
                    format!("«{tool}»")
                } else {
                    format!("«{tool}» ({visible})")
                };
                let hidden = hidden.map(|w| format!(" {w}.")).unwrap_or_default();
                let plan = self.ask_plan(&info);
                let approval = Approval {
                    action: clip(tool, 80),
                    scope: clip(&scope, 300),
                };
                if plan.unattended && self.pending_same_approval(bot.id, &approval) {
                    return Err(plan.denial(&info, &shown));
                }
                // Denegar sin reintento (#345).
                if self.denied_in_turn(bot.id, &approval) {
                    return Err(format!(
                        "Ya se te ha denegado {shown} en este turno: no lo vuelvas a pedir ni \
                         lo intentes de otra forma. Sigue sin ello o explica en tu mensaje por \
                         qué hace falta."
                    ));
                }
                let question = format!(
                    "{} quiere usar {shown}.{hidden} Lo pide {}. ¿Lo permites?{}",
                    bot.name,
                    v.rule_text(),
                    plan.note(&info, &bot.name)
                );
                let opts = AskOptions {
                    expires_in: Some(plan.expires_in),
                    on_expiry: Some(DENY.into()),
                    approval: Some(approval.clone()),
                    no_grant: true,
                    ..Default::default()
                };
                let asked = self
                    .ask_human(
                        bot,
                        question,
                        vec![ALLOW.into(), DENY.into()],
                        Urgency::High,
                        plan.wait,
                        opts,
                    )
                    .await;
                match asked {
                    Ok((_, AskOutcome::Answered(a))) if is_affirmative(&a) => Ok(()),
                    Ok((_, AskOutcome::Answered(a))) => {
                        self.remember_denial(bot.id, &approval);
                        Err(format!(
                            "La persona no ha permitido {shown} ({a}). Sigue sin ello o \
                             pregúntale con ask_human."
                        ))
                    }
                    Ok((_, AskOutcome::Expired(a))) => Err(format!(
                        "La persona no ha permitido {shown} ({a}). Sigue sin ello o pregúntale \
                         con ask_human."
                    )),
                    Ok((_, AskOutcome::Pending)) if plan.unattended => {
                        Err(plan.denial(&info, &shown))
                    }
                    Ok((_, other)) => Err(format!("Sin permiso para {shown}: {other:?}.")),
                    Err((_, e)) => Err(format!("no se pudo preguntar el permiso: {e}")),
                }
            }
        }
    }

    /// Listas de Claude Code de las reglas del bot, para un turno de la persona.
    #[cfg(test)]
    pub(crate) fn claude_rule_lists(&self, bot_id: BotId) -> ClaudeLists {
        self.claude_rule_lists_for(bot_id, Some(TurnOrigin::Person))
    }

    /// Listas de Claude Code de las reglas del bot, para un turno de `origin`.
    pub(crate) fn claude_rule_lists_for(
        &self,
        bot_id: BotId,
        origin: Option<TurnOrigin>,
    ) -> ClaudeLists {
        claude_lists_for(&self.rules_or_none(bot_id), origin)
    }

    /// Cómo preguntar un permiso en el turno `info` (#342): con la persona delante, el plazo
    /// de los permisos del motor; desatendido, una espera corta (o ninguna, en modo estricto)
    /// y la tarjeta viva en la bandeja el plazo normal de las preguntas.
    pub(crate) fn ask_plan(&self, info: &TurnInfo) -> AskPlan {
        let attended = self.engine_approval_expiry();
        if !info.unattended() {
            return AskPlan {
                wait: attended,
                expires_in: attended,
                unattended: false,
            };
        }
        AskPlan {
            wait: self.unattended_wait().min(attended),
            expires_in: self.question_expiry(None).max(attended),
            unattended: true,
        }
    }

    /// ¿Tiene ya `bot_id` una pregunta pendiente con la misma aprobación? (Un turno
    /// desatendido no llena la bandeja con la misma tarjeta.)
    pub(crate) fn pending_same_approval(&self, bot_id: BotId, approval: &Approval) -> bool {
        // Como se guarda (acción en minúsculas…).
        let Ok(approval) = super::approvals::normalize_approval(approval.clone()) else {
            return false;
        };
        let approval = &approval;
        self.db(|s| s.list_questions(true))
            .unwrap_or_default()
            .iter()
            .any(|q| {
                q.bot_id == bot_id
                    && q.state == QuestionState::Pending
                    && q.approval.as_ref() == Some(approval)
            })
    }
}

/// Cómo se pregunta un permiso según el turno (ver [`Hub::ask_plan`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct AskPlan {
    /// Cuánto se espera la respuesta.
    pub wait: Duration,
    /// Cuánto vive la tarjeta.
    pub expires_in: Duration,
    /// Turno sin nadie delante.
    pub unattended: bool,
}

impl AskPlan {
    /// Lo que se añade a la pregunta en un turno desatendido (vacío si no lo es).
    pub(crate) fn note(&self, info: &TurnInfo, bot: &str) -> String {
        if !self.unattended {
            return String::new();
        }
        let who = info.label().unwrap_or_else(|| "turno desatendido".into());
        if self.wait.is_zero() {
            format!(
                " ({who}, sin nadie delante: se ha denegado al momento. Si lo permites, se lo \
                 diré a {bot} para que lo reintente.)"
            )
        } else {
            format!(
                " ({who}, sin nadie delante: si nadie responde en {} s, se deniega y la tarjeta \
                 se queda aquí; si la permites luego, se lo diré a {bot} para que lo reintente.)",
                self.wait.as_secs()
            )
        }
    }

    /// Lo que recibe el bot cuando un turno desatendido no obtiene respuesta.
    pub(crate) fn denial(&self, info: &TurnInfo, shown: &str) -> String {
        let who = info.label().unwrap_or_else(|| "turno desatendido".into());
        format!(
            "Nadie puede responder ahora ({who}, sin persona delante) y se ha denegado {shown}. \
             La petición se queda en la bandeja de la persona: si la permite, te llegará en otro \
             turno. Sigue sin ello y cuéntalo en tu respuesta."
        )
    }
}

/// La regla sin espacios de sobra en la herramienta, el alcance y la nota.
fn clean_rule(mut r: PermissionRule) -> PermissionRule {
    r.tool = r.tool.trim().to_owned();
    r.scope = r.scope.trim().to_owned();
    r.note = r
        .note
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty());
    r
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::BotPatch;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::{
        BotVersionSource, CAP_COORDINATION, ConfigField, ErrorCode, GrantRequest, Request,
    };
    use serde_json::json;

    fn rule(effect: Effect, text: &str) -> PermissionRule {
        PermissionRule::parse(effect, text).unwrap()
    }

    async fn next_question(events: &mut crate::hub::EventRx) -> Question {
        loop {
            if let Event::QuestionAsked { question } = events.recv().await.unwrap() {
                return question;
            }
        }
    }

    #[test]
    fn omabot_scope_takes_the_main_argument() {
        assert_eq!(
            omabot_scope(&json!({"repo": "org/x", "bot": "Pixel"})),
            "org/x"
        );
        assert_eq!(omabot_scope(&json!({"bot": " Pixel "})), "Pixel");
        assert_eq!(omabot_scope(&json!({"task_id": 7})), "7");
        assert_eq!(omabot_scope(&json!({"text": "hola"})), "");
        assert_eq!(omabot_scope(&json!(null)), "");
    }

    #[tokio::test]
    async fn developer_pack_is_seeded_and_application_is_idempotent() {
        let hub = Hub::for_tests();
        for (template, caps, expected) in [
            ("developer", vec![], true),
            ("office", vec![omabot_proto::CAP_DEV.into()], true),
            ("reviewer", vec![], false),
            ("planner", vec![], false),
            ("developer", vec![CAP_COORDINATION.into()], false),
        ] {
            let bot = hub
                .create_bot(BotSpec {
                    template: Some(template.into()),
                    capabilities: caps,
                    ..BotSpec::new(template.to_owned() + if expected { "-sí" } else { "-no" })
                })
                .unwrap();
            let saved = hub.permission_rules(bot.id).unwrap();
            assert_eq!(saved, if expected { developer_rules() } else { vec![] });
            let initial = hub.bot_versions(bot.id, None).unwrap();
            let snapshot = hub
                .db(|s| s.get_bot_version(bot.id, initial[0].version))
                .unwrap()
                .unwrap();
            assert_eq!(snapshot.config.permissions, saved);
            if !expected {
                let (reply, _) = hub
                    .handle(Request::ApplyDeveloperPermissionRules { bot_id: bot.id })
                    .await;
                assert!(matches!(
                    reply,
                    Reply::Error {
                        code: ErrorCode::BadRequest,
                        ..
                    }
                ));
                continue;
            }

            // Como un programador ya existente: conserva el permiso equivalente, su nota
            // y su denegación. Repetir no añade reglas ni otra versión.
            let mut existing = rule(Effect::Allow, "Bash(cargo test:*)");
            existing.note = Some("Regla de la persona".into());
            let before = vec![existing, rule(Effect::Deny, "Bash(git commit:*)")];
            hub.set_permission_rules(bot.id, before.clone()).unwrap();
            for _ in 0..2 {
                let (reply, _) = hub
                    .handle(Request::ApplyDeveloperPermissionRules { bot_id: bot.id })
                    .await;
                let Reply::PermissionRules {
                    rules,
                    claude_allowed_tools,
                    ..
                } = reply
                else {
                    panic!("{reply:?}");
                };
                assert_eq!(&rules[..2], &before);
                assert_eq!(rules.len(), developer_rules().len() + 1);
                assert_eq!(
                    rules
                        .iter()
                        .filter(|r| r.matching_scope() == "cargo test:*")
                        .count(),
                    1
                );
                assert!(!rules.iter().any(|r| r.scope.contains("merge")));
                assert!(claude_allowed_tools.is_empty());
            }
            assert_eq!(
                hub.bot_versions(bot.id, None).unwrap().len(),
                initial.len() + 2
            );
        }
    }

    #[tokio::test]
    async fn person_edits_rules_and_each_change_is_a_version() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &[]);
        let mut events = hub.subscribe();
        let (reply, _) = hub
            .handle(Request::ListPermissionRules { bot_id: bot.id })
            .await;
        assert!(
            matches!(&reply, Reply::PermissionRules { rules, .. } if rules.is_empty()),
            "{reply:?}"
        );
        let rules = vec![
            rule(Effect::Deny, "Bash(rm*)"),
            rule(Effect::Allow, "Bash(cargo test)"),
        ];
        let (reply, _) = hub
            .handle(Request::SetPermissionRules {
                bot_id: bot.id,
                rules: rules.clone(),
            })
            .await;
        let Reply::PermissionRules {
            rules: saved,
            claude_allowed_tools,
            ..
        } = reply
        else {
            panic!("{reply:?}");
        };
        assert_eq!(saved, rules);
        assert_eq!(claude_allowed_tools, ["Bash(cargo test)"]);
        loop {
            if let Event::PermissionRulesChanged { bot_id, rules: r } = events.recv().await.unwrap()
            {
                assert_eq!((bot_id, r), (bot.id, rules.clone()));
                break;
            }
        }
        let versions = hub.bot_versions(bot.id, None).unwrap();
        assert_eq!(versions[0].source, BotVersionSource::Manual);
        assert_eq!(versions[0].changes[0].field, ConfigField::Permissions);
        // Quitarlas todas también es una versión, y volver atrás las recupera.
        hub.set_permission_rules(bot.id, vec![]).unwrap();
        let v = hub.bot_versions(bot.id, None).unwrap()[1].version;
        hub.revert_bot(bot.id, v).unwrap();
        assert_eq!(hub.permission_rules(bot.id).unwrap(), rules);
        // Reglas mal formadas o de un bot que no existe.
        let mut bad_rule = rule(Effect::Allow, "Bash(ls)");
        bad_rule.scope = "ls\nrm".into();
        let r = hub.set_permission_rules(bot.id, vec![bad_rule]);
        assert!(matches!(r, Err((ErrorCode::BadRequest, _))), "{r:?}");
        let r = hub.set_permission_rules(uuid::Uuid::now_v7(), vec![]);
        assert!(matches!(r, Err((ErrorCode::NotFound, _))), "{r:?}");
    }

    #[tokio::test]
    async fn always_only_for_engine_requests() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &["coordination"]);
        let mut events = hub.subscribe();
        let call = {
            let (hub, bot) = (hub.clone(), bot.clone());
            tokio::spawn(async move {
                hub.tools
                    .call_as(
                        &hub,
                        &bot,
                        "ask_human",
                        json!({
                            "question": "¿Despliego la vista previa?",
                            "options": ["Sí", "No"],
                            "approval": {"action": "deploy_preview", "scope": "web"}
                        }),
                    )
                    .await
            })
        };
        let q = next_question(&mut events).await;
        assert!(q.grantable);
        let (reply, _) = hub
            .handle(Request::AnswerQuestion {
                id: q.id,
                answer: "Sí".into(),
                grant: Some(GrantRequest {
                    always: true,
                    ..Default::default()
                }),
            })
            .await;
        let Reply::Error { code, message, .. } = reply else {
            panic!("{reply:?}");
        };
        assert_eq!(code, ErrorCode::BadRequest);
        assert!(message.contains("siempre"), "{message}");
        // Sigue pendiente y se puede responder sin más.
        hub.handle(Request::AnswerQuestion {
            id: q.id,
            answer: "Sí".into(),
            grant: None,
        })
        .await;
        ok_result(call.await.unwrap());
        assert!(hub.permission_rules(bot.id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn rules_gate_omabot_tools() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Pixel", &["omabot_ping"]);
        // Sin reglas, como siempre.
        ok_result(
            hub.tools
                .call_as(&hub, &bot, "omabot_ping", json!({}))
                .await,
        );
        // `deny`: no se llama y el modelo sabe por qué; queda en la línea de tiempo.
        hub.set_permission_rules(bot.id, vec![rule(Effect::Deny, "omabot_*")])
            .unwrap();
        let text = err_result(
            hub.tools
                .call_as(&hub, &bot, "omabot_ping", json!({}))
                .await,
        );
        assert!(text.contains("la regla 1 (deny omabot_*)"), "{text}");
        let entries = hub.db(|s| s.bot_timeline(bot.id, None, 10)).unwrap().0;
        assert!(entries.iter().any(|e| matches!(&e.item,
            omabot_proto::TimelineItem::Tool { tool, is_error: true, result: Some(r), .. }
                if tool == "omabot_ping" && r.contains("deny omabot_*"))));
        // `allow` no da herramientas que las capacidades no dan.
        hub.set_permission_rules(bot.id, vec![rule(Effect::Allow, "bot_list")])
            .unwrap();
        let r = hub.tools.call_as(&hub, &bot, "bot_list", json!({})).await;
        assert!(
            matches!(
                r,
                Reply::Error {
                    code: ErrorCode::Forbidden,
                    ..
                }
            ),
            "{r:?}"
        );
        // `ask`: se pregunta (sin concesiones) y la respuesta decide.
        hub.set_permission_rules(bot.id, vec![rule(Effect::Ask, "omabot_ping")])
            .unwrap();
        let mut events = hub.subscribe();
        for (answer, ok) in [("Permitir", true), ("Denegar", false)] {
            let call = {
                let (hub, bot) = (hub.clone(), bot.clone());
                tokio::spawn(async move {
                    hub.tools
                        .call_as(&hub, &bot, "omabot_ping", json!({}))
                        .await
                })
            };
            let q = next_question(&mut events).await;
            assert!(!q.grantable);
            assert!(
                q.question.contains("la regla 1 (ask omabot_ping)"),
                "{}",
                q.question
            );
            // Y sale en la bandeja «Te necesita» (#331) como aprobación.
            let (items, _) = hub.attention().unwrap();
            let id = q.id.to_string();
            assert!(
                items
                    .iter()
                    .any(|i| i.ref_id.as_deref() == Some(id.as_str())
                        && i.kind == omabot_proto::AttentionKind::Approval),
                "{items:?}"
            );
            hub.handle(Request::AnswerQuestion {
                id: q.id,
                answer: answer.into(),
                grant: None,
            })
            .await;
            let r = call.await.unwrap();
            if ok {
                ok_result(r);
            } else {
                assert!(err_result(r).contains("no ha permitido"));
            }
        }
        let (Reply::Receipts { receipts, .. }, _) = hub
            .handle(Request::ListReceipts {
                before: None,
                after: None,
                through: None,
            })
            .await
        else {
            panic!("faltan recibos de permisos")
        };
        for outcome in ["permitida", "denegada"] {
            assert!(receipts.iter().any(|r| r.content.action == "aprobacion"
                && r.content.operation.as_deref() == Some("permiso")
                && r.content.outcome == outcome
                && r.content.bot_id == Some(bot.id)
                && r.content.actor == Some(omabot_proto::ReceiptActor::Human)));
        }
        assert!(receipts.iter().any(|r| r.content.action == "aprobacion"
            && r.content.operation.as_deref() == Some("regla_herramienta")
            && r.content.outcome == "denegada"
            && r.content.actor == Some(omabot_proto::ReceiptActor::Daemon)));
        // Si se cierra sin respuesta (caduca, o se borra la rutina de su turno, #392), vale
        // la respuesta segura: se deniega y las reglas no cambian.
        let call = {
            let (hub, bot) = (hub.clone(), bot.clone());
            tokio::spawn(async move {
                hub.tools
                    .call_as(&hub, &bot, "omabot_ping", json!({}))
                    .await
            })
        };
        let q = next_question(&mut events).await;
        hub.expire_question(q.id, omabot_proto::now_ms()).unwrap();
        assert!(err_result(call.await.unwrap()).contains("Denegar"));
        assert_eq!(
            hub.permission_rules(bot.id).unwrap(),
            vec![rule(Effect::Ask, "omabot_ping")]
        );
    }

    /// Un bot no se da reglas a sí mismo: solo las propone, y la persona decide.
    #[tokio::test]
    async fn bots_only_propose_rules() {
        let hub = Hub::for_tests();
        let coord = hub.test_bot("Coordinador", &[CAP_COORDINATION]);
        let dev = hub.test_bot("Programador", &[]);
        let patch = BotPatch {
            add_permissions: vec![rule(Effect::Allow, "Edit(src/**)")],
            ..BotPatch::default()
        };
        for target in [&dev, &coord] {
            let p = hub
                .propose_bot_update(&coord, &target.name, patch.clone(), "Para que edite.")
                .unwrap();
            assert!(p.sensitive());
            assert_eq!(p.changes[0].field, ConfigField::Permissions);
            assert!(hub.permission_rules(target.id).unwrap().is_empty());
        }
        let pending = hub.bot_proposals(false, Some(dev.id)).unwrap();
        let (_, _) = hub.accept_bot_proposal(pending[0].id).unwrap();
        let rules = hub.permission_rules(dev.id).unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].describe(), "allow Edit(src/**)");
        assert!(rules[0].note.as_deref().unwrap().contains("Coordinador"));
        let v = &hub.bot_versions(dev.id, None).unwrap()[0];
        assert_eq!(v.source, BotVersionSource::Proposal);
        // Quitar una que no tiene, o proponer un `allow` de lo prohibido: no.
        let patch = BotPatch {
            remove_permissions: vec![rule(Effect::Deny, "Bash")],
            ..BotPatch::default()
        };
        assert!(
            hub.propose_bot_update(&coord, "Programador", patch, "x")
                .is_err()
        );
        let patch = BotPatch {
            add_permissions: vec![rule(Effect::Allow, "Bash(git merge*)")],
            ..BotPatch::default()
        };
        let r = hub.propose_bot_update(&coord, "Programador", patch, "x");
        assert!(matches!(r, Err((ErrorCode::BadRequest, _))), "{r:?}");
        // Quitar la que tiene sí se puede proponer.
        let patch = BotPatch {
            remove_permissions: vec![rule(Effect::Allow, "Edit(src/**)")],
            ..BotPatch::default()
        };
        let p = hub
            .propose_bot_update(&coord, "Programador", patch, "Ya no hace falta.")
            .unwrap();
        assert!(!p.sensitive());
    }
}
