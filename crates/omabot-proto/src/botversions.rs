//! Configuración versionada de los bots y propuestas de cambio entre bots (#201).
//!
//! La **configuración** de un bot ([`BotConfig`]) es lo que decide cómo trabaja: su alma
//! (`SOUL.md`), sus instrucciones (`AGENTS.md`), su motor y modelo, sus capacidades y sus
//! reglas de permisos (#69). Cada
//! cambio queda como una **versión** numerada ([`BotVersion`]) con el diff respecto a la
//! anterior, y se puede volver a cualquiera (lo que crea otra versión más).
//!
//! Un bot con la capacidad `coordination` puede proponer cambios en otro (o en sí mismo) con
//! `bot_update`, pero nunca los aplica: quedan como [`BotProposal`] pendiente con su diff hasta
//! que una persona la acepta o la rechaza. Los cambios que tocan `dev`, `coordination` o `vault`, o
//! que añaden reglas `allow` o quitan `deny`/`ask`, se marcan como sensibles.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    BotId, CAP_COORDINATION, CAP_DEV, CAP_LOCAL_NOTES, CAP_VAULT, PermissionEffect, PermissionRule,
};

pub type BotProposalId = Uuid;

/// Caracteres que admite el motivo de una propuesta.
pub const MAX_BOT_PROPOSAL_REASON_CHARS: usize = 500;
/// Propuestas pendientes que puede tener a la vez un mismo bot proponente.
pub const MAX_PENDING_BOT_PROPOSALS: usize = 10;
/// Versiones que devuelve `list_bot_versions` si no se pide otra cosa, y el máximo.
pub const DEFAULT_BOT_VERSIONS: u32 = 50;
pub const MAX_BOT_VERSIONS: u32 = 500;
/// Capacidades cuyo cambio se resalta: dan poder sobre el código, el equipo o la bóveda.
pub const SENSITIVE_CAPABILITIES: [&str; 4] =
    [CAP_DEV, CAP_COORDINATION, CAP_VAULT, CAP_LOCAL_NOTES];

/// Líneas de contexto que se conservan alrededor de cada cambio en un diff de texto.
const DIFF_CONTEXT: usize = 2;
/// Por encima de estas celdas (líneas × líneas) el diff de texto no busca la subsecuencia
/// común y lo da todo por cambiado.
const DIFF_MAX_CELLS: usize = 4_000_000;

/// Lo que se versiona de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BotConfig {
    /// Motor (`default`, `claude`…).
    pub engine: String,
    /// Modelo del motor (`None`: el que elija el motor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Contenido de `SOUL.md` (sin espacios en los bordes).
    #[serde(default)]
    pub soul: String,
    /// Contenido de `AGENTS.md` (sin espacios en los bordes).
    #[serde(default)]
    pub instructions: String,
    /// Capacidades, en el orden en que las tiene el bot.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Reglas de permisos, en orden (#69). Las versiones de antes no las llevan: vacías.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<PermissionRule>,
    /// Esfuerzo de razonamiento (#370). `None`: el del motor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Configuración personal de las CLI (#372). `None` en las versiones de antes de #372:
    /// al volver a una de ellas, no se toca.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_config: Option<bool>,
}

/// Campo de [`BotConfig`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigField {
    Soul,
    Instructions,
    Engine,
    Model,
    Capabilities,
    Permissions,
    Effort,
    PersonalConfig,
}

impl ConfigField {
    pub fn as_str(self) -> &'static str {
        match self {
            ConfigField::Soul => "soul",
            ConfigField::Instructions => "instructions",
            ConfigField::Engine => "engine",
            ConfigField::Model => "model",
            ConfigField::Capabilities => "capabilities",
            ConfigField::Permissions => "permissions",
            ConfigField::Effort => "effort",
            ConfigField::PersonalConfig => "personal_config",
        }
    }

    /// Nombre para personas.
    pub fn label(self) -> &'static str {
        match self {
            ConfigField::Soul => "Alma (SOUL.md)",
            ConfigField::Instructions => "Instrucciones (AGENTS.md)",
            ConfigField::Engine => "Motor",
            ConfigField::Model => "Modelo",
            ConfigField::Capabilities => "Capacidades",
            ConfigField::Permissions => "Permisos",
            ConfigField::Effort => "Esfuerzo de razonamiento",
            ConfigField::PersonalConfig => "Configuración personal de las CLI",
        }
    }
}

/// Tipo de línea de un diff.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffOp {
    /// Sin cambios (contexto).
    Same,
    Add,
    Remove,
    /// Varias líneas sin cambios omitidas (`text` lo dice).
    Skip,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub op: DiffOp,
    pub text: String,
}

impl DiffLine {
    fn new(op: DiffOp, text: impl Into<String>) -> Self {
        Self {
            op,
            text: text.into(),
        }
    }

    /// La línea con su marca (`+`, `-`, ` ` o `…`), como en un diff unificado.
    pub fn render(&self) -> String {
        let mark = match self.op {
            DiffOp::Same => ' ',
            DiffOp::Add => '+',
            DiffOp::Remove => '-',
            DiffOp::Skip => '…',
        };
        format!("{mark} {}", self.text)
    }
}

/// Cambio en un campo de la configuración.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChange {
    pub field: ConfigField,
    pub diff: Vec<DiffLine>,
    /// Capacidades (o reglas, `allow Bash(ls)`) que se añaden y que se quitan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    /// Añade o quita una de [`SENSITIVE_CAPABILITIES`], o da más permiso (reglas).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

/// Diferencias entre dos configuraciones, campo a campo (solo los que cambian).
pub fn diff_configs(before: &BotConfig, after: &BotConfig) -> Vec<ConfigChange> {
    let mut out = Vec::new();
    let mut push = |field, diff| {
        out.push(ConfigChange {
            field,
            diff,
            added: vec![],
            removed: vec![],
            sensitive: false,
        })
    };
    if before.soul != after.soul {
        push(ConfigField::Soul, text_diff(&before.soul, &after.soul));
    }
    if before.instructions != after.instructions {
        push(
            ConfigField::Instructions,
            text_diff(&before.instructions, &after.instructions),
        );
    }
    if before.engine != after.engine {
        push(
            ConfigField::Engine,
            vec![
                DiffLine::new(DiffOp::Remove, &before.engine),
                DiffLine::new(DiffOp::Add, &after.engine),
            ],
        );
    }
    if before.model != after.model {
        let show = |m: &Option<String>| m.clone().unwrap_or_else(|| "(el del motor)".into());
        push(
            ConfigField::Model,
            vec![
                DiffLine::new(DiffOp::Remove, show(&before.model)),
                DiffLine::new(DiffOp::Add, show(&after.model)),
            ],
        );
    }
    if before.effort != after.effort {
        let show = |e: &Option<String>| e.clone().unwrap_or_else(|| "(el del motor)".into());
        push(
            ConfigField::Effort,
            vec![
                DiffLine::new(DiffOp::Remove, show(&before.effort)),
                DiffLine::new(DiffOp::Add, show(&after.effort)),
            ],
        );
    }
    // Una versión de antes de #372 (`None`) no dice nada: no cuenta como cambio.
    if let (Some(b), Some(a)) = (before.personal_config, after.personal_config)
        && b != a
    {
        let show = |on: bool| {
            if on {
                "carga la de la persona"
            } else {
                "aislada"
            }
        };
        out.push(ConfigChange {
            field: ConfigField::PersonalConfig,
            diff: vec![
                DiffLine::new(DiffOp::Remove, show(b)),
                DiffLine::new(DiffOp::Add, show(a)),
            ],
            added: vec![],
            removed: vec![],
            // Encenderla le da al bot los hooks, MCP y permisos de la persona.
            sensitive: a,
        });
    }
    let mut caps_before = before.capabilities.clone();
    let mut caps_after = after.capabilities.clone();
    caps_before.sort();
    caps_after.sort();
    if caps_before != caps_after {
        let added: Vec<String> = caps_after
            .iter()
            .filter(|c| !caps_before.contains(c))
            .cloned()
            .collect();
        let removed: Vec<String> = caps_before
            .iter()
            .filter(|c| !caps_after.contains(c))
            .cloned()
            .collect();
        let mut all: Vec<&String> = caps_before.iter().chain(&caps_after).collect();
        all.sort();
        all.dedup();
        let diff = all
            .into_iter()
            .map(|c| {
                let op = if added.contains(c) {
                    DiffOp::Add
                } else if removed.contains(c) {
                    DiffOp::Remove
                } else {
                    DiffOp::Same
                };
                DiffLine::new(op, c)
            })
            .collect();
        let sensitive = added
            .iter()
            .chain(&removed)
            .any(|c| SENSITIVE_CAPABILITIES.contains(&c.as_str()));
        out.push(ConfigChange {
            field: ConfigField::Capabilities,
            diff,
            added,
            removed,
            sensitive,
        });
    }
    if before.permissions != after.permissions {
        let lines = |rules: &[PermissionRule]| -> Vec<String> {
            rules.iter().map(PermissionRule::describe).collect()
        };
        let (a, b) = (lines(&before.permissions), lines(&after.permissions));
        let added: Vec<String> = b.iter().filter(|r| !a.contains(r)).cloned().collect();
        let removed: Vec<String> = a.iter().filter(|r| !b.contains(r)).cloned().collect();
        // Añadir review puede habilitar al juez. Quitarlo también puede descubrir un allow.
        let loosens = |r: &PermissionRule, gained: bool| {
            r.effect == PermissionEffect::Review || (r.effect == PermissionEffect::Allow) == gained
        };
        let sensitive = after
            .permissions
            .iter()
            .filter(|r| added.contains(&r.describe()))
            .any(|r| loosens(r, true))
            || before
                .permissions
                .iter()
                .filter(|r| removed.contains(&r.describe()))
                .any(|r| loosens(r, false));
        out.push(ConfigChange {
            field: ConfigField::Permissions,
            diff: text_diff(&a.join("\n"), &b.join("\n")),
            added,
            removed,
            sensitive,
        });
    }
    out
}

/// Diff por líneas de dos textos, con [`DIFF_CONTEXT`] líneas de contexto alrededor de cada
/// cambio y el resto de líneas iguales resumidas en una línea `skip`.
pub fn text_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = if before.is_empty() {
        vec![]
    } else {
        before.lines().collect()
    };
    let b: Vec<&str> = if after.is_empty() {
        vec![]
    } else {
        after.lines().collect()
    };
    // Prefijo y sufijo comunes fuera: la tabla solo cubre la parte que cambia.
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    let mut ops: Vec<(DiffOp, &str)> = a[..prefix].iter().map(|l| (DiffOp::Same, *l)).collect();
    if (ma.len() + 1).saturating_mul(mb.len() + 1) > DIFF_MAX_CELLS {
        ops.extend(ma.iter().map(|l| (DiffOp::Remove, *l)));
        ops.extend(mb.iter().map(|l| (DiffOp::Add, *l)));
    } else {
        // lcs[i][j]: longitud de la subsecuencia común más larga de ma[i..] y mb[j..].
        let w = mb.len() + 1;
        let mut lcs = vec![0u32; (ma.len() + 1) * w];
        for i in (0..ma.len()).rev() {
            for j in (0..mb.len()).rev() {
                lcs[i * w + j] = if ma[i] == mb[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < ma.len() && j < mb.len() {
            if ma[i] == mb[j] {
                ops.push((DiffOp::Same, ma[i]));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                ops.push((DiffOp::Remove, ma[i]));
                i += 1;
            } else {
                ops.push((DiffOp::Add, mb[j]));
                j += 1;
            }
        }
        ops.extend(ma[i..].iter().map(|l| (DiffOp::Remove, *l)));
        ops.extend(mb[j..].iter().map(|l| (DiffOp::Add, *l)));
    }
    ops.extend(a[a.len() - suffix..].iter().map(|l| (DiffOp::Same, *l)));

    // Contexto: se conservan las líneas iguales a DIFF_CONTEXT o menos de un cambio.
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| *op != DiffOp::Same)
        .map(|(i, _)| i)
        .collect();
    let near = |i: usize| changed.iter().any(|&c| c.abs_diff(i) <= DIFF_CONTEXT);
    let mut out = Vec::new();
    let mut skipped = 0usize;
    let flush = |out: &mut Vec<DiffLine>, skipped: &mut usize| {
        if *skipped > 0 {
            let s = if *skipped == 1 { "línea" } else { "líneas" };
            out.push(DiffLine::new(
                DiffOp::Skip,
                format!("{} {s} sin cambios", *skipped),
            ));
            *skipped = 0;
        }
    };
    for (i, (op, line)) in ops.iter().enumerate() {
        if *op == DiffOp::Same && !near(i) {
            skipped += 1;
            continue;
        }
        flush(&mut out, &mut skipped);
        out.push(DiffLine::new(*op, *line));
    }
    flush(&mut out, &mut skipped);
    out
}

/// De dónde sale una versión.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotVersionSource {
    /// La primera que se registra (al crear el bot o la primera vez que se versiona).
    Initial,
    /// Un cambio de la persona (app, CLI o ficheros editados a mano).
    Manual,
    /// Una propuesta de un bot aceptada por la persona.
    Proposal,
    /// Vuelta a una versión anterior.
    Revert,
    /// Regla `allow` creada al responder «siempre» a una petición de permiso (#69).
    Approval,
}

impl BotVersionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            BotVersionSource::Initial => "initial",
            BotVersionSource::Manual => "manual",
            BotVersionSource::Proposal => "proposal",
            BotVersionSource::Revert => "revert",
            BotVersionSource::Approval => "approval",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "initial" => BotVersionSource::Initial,
            "manual" => BotVersionSource::Manual,
            "proposal" => BotVersionSource::Proposal,
            "revert" => BotVersionSource::Revert,
            "approval" => BotVersionSource::Approval,
            _ => return None,
        })
    }
}

/// Una versión de la configuración de un bot. La configuración completa se queda en el
/// daemon; por el cable va el diff respecto a la versión anterior.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotVersion {
    pub bot_id: BotId,
    /// 1, 2, 3… por bot.
    pub version: u32,
    pub source: BotVersionSource,
    /// Propuesta aceptada que la creó (`source = proposal`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<BotProposalId>,
    /// Versión a la que se volvió (`source = revert`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverted_to: Option<u32>,
    pub created_at_ms: i64,
    /// Cambios respecto a la versión anterior (vacío en la primera).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<ConfigChange>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotProposalState {
    Pending,
    Accepted,
    Rejected,
}

impl BotProposalState {
    pub fn as_str(self) -> &'static str {
        match self {
            BotProposalState::Pending => "pending",
            BotProposalState::Accepted => "accepted",
            BotProposalState::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => BotProposalState::Pending,
            "accepted" => BotProposalState::Accepted,
            "rejected" => BotProposalState::Rejected,
            _ => return None,
        })
    }
}

/// Propuesta de un bot para cambiar la configuración de otro (o la suya), pendiente de que
/// una persona la acepte o la rechace.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProposal {
    pub id: BotProposalId,
    /// Bot al que se le cambiaría la configuración.
    pub bot_id: BotId,
    /// Bot que lo propone.
    pub proposed_by: BotId,
    /// Por qué (ya redactado).
    pub reason: String,
    pub state: BotProposalState,
    /// Versión sobre la que se propuso.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<u32>,
    /// Versión que creó al aceptarla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_version: Option<u32>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
    /// El diff: qué cambiaría.
    #[serde(default)]
    pub changes: Vec<ConfigChange>,
}

impl BotProposal {
    /// En el cable v1 el UUID nulo reserva el origen humano sin inventar un bot.
    pub fn from_phrase(&self) -> bool {
        self.proposed_by.is_nil()
    }

    /// ¿Toca alguna capacidad sensible (`dev`, `coordination`)?
    pub fn sensitive(&self) -> bool {
        self.changes.iter().any(|c| c.sensitive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(lines: &[DiffLine]) -> Vec<String> {
        lines.iter().map(DiffLine::render).collect()
    }

    #[test]
    fn text_diff_marks_changes_with_context() {
        let before = "a\nb\nc\nd\ne\nf\ng\nh\ni";
        let after = "a\nb\nc\nd\nE\nf\ng\nh\ni\nj";
        assert_eq!(
            render(&text_diff(before, after)),
            [
                "… 2 líneas sin cambios",
                "  c",
                "  d",
                "- e",
                "+ E",
                "  f",
                "  g",
                "  h",
                "  i",
                "+ j",
            ]
        );
        assert_eq!(render(&text_diff("", "hola")), ["+ hola"]);
        assert_eq!(render(&text_diff("hola", "")), ["- hola"]);
        assert!(
            text_diff("igual", "igual")
                .iter()
                .all(|l| l.op != DiffOp::Add)
        );
        // Inserción en medio: no marca como cambiado lo que solo se ha desplazado.
        assert_eq!(
            render(&text_diff("1\n2\n3", "1\nX\n2\n3")),
            ["  1", "+ X", "  2", "  3"]
        );
    }

    #[test]
    fn config_diff_and_sensitive_capabilities() {
        let before = BotConfig {
            engine: "claude".into(),
            model: None,
            soul: "Amable.".into(),
            instructions: "Programa.".into(),
            capabilities: vec!["memory".into()],
            permissions: vec![],
            effort: None,
            personal_config: None,
        };
        let mut after = before.clone();
        assert!(diff_configs(&before, &after).is_empty());
        after.capabilities = vec!["memory".into(), "attach_file".into()];
        let changes = diff_configs(&before, &after);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].added, ["attach_file"]);
        assert!(!changes[0].sensitive);
        after.capabilities = vec!["memory".into(), CAP_LOCAL_NOTES.into()];
        assert!(diff_configs(&before, &after)[0].sensitive);
        after.capabilities = vec!["dev".into()];
        after.model = Some("sonnet".into());
        after.instructions = "Programa y prueba.".into();
        let changes = diff_configs(&before, &after);
        assert_eq!(
            changes.iter().map(|c| c.field).collect::<Vec<_>>(),
            [
                ConfigField::Instructions,
                ConfigField::Model,
                ConfigField::Capabilities
            ]
        );
        let caps = &changes[2];
        assert_eq!(caps.added, ["dev"]);
        assert_eq!(caps.removed, ["memory"]);
        assert!(caps.sensitive);
        assert_eq!(render(&caps.diff), ["+ dev", "- memory"]);
        assert_eq!(render(&changes[1].diff), ["- (el del motor)", "+ sonnet"]);
        // El orden de las capacidades no es un cambio.
        let mut a = before.clone();
        a.capabilities = vec!["x".into(), "y".into()];
        let mut b = before.clone();
        b.capabilities = vec!["y".into(), "x".into()];
        assert!(diff_configs(&a, &b).is_empty());
    }

    #[test]
    fn permission_rules_diff_and_sensitivity() {
        let rule = |e, t: &str| PermissionRule::parse(e, t).unwrap();
        let before = BotConfig {
            permissions: vec![rule(PermissionEffect::Deny, "Bash(rm*)")],
            ..BotConfig::default()
        };
        // Configuración guardada antes de #69: sin reglas.
        let old: BotConfig = serde_json::from_str(r#"{"engine":"claude"}"#).unwrap();
        assert!(old.permissions.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("permissions"));
        // Añadir un `deny` no es sensible; un `allow`, sí; quitar un `deny`, también.
        let mut after = before.clone();
        after
            .permissions
            .push(rule(PermissionEffect::Deny, "Bash(curl*)"));
        let c = &diff_configs(&before, &after)[0];
        assert_eq!(c.field, ConfigField::Permissions);
        assert_eq!(c.added, ["deny Bash(curl*)"]);
        assert!(!c.sensitive);
        assert_eq!(render(&c.diff), ["  deny Bash(rm*)", "+ deny Bash(curl*)"]);
        let mut after = before.clone();
        after
            .permissions
            .push(rule(PermissionEffect::Allow, "Bash(ls)"));
        assert!(diff_configs(&before, &after)[0].sensitive);
        let mut review = before.clone();
        review
            .permissions
            .push(rule(PermissionEffect::Review, "Read"));
        assert!(diff_configs(&before, &review)[0].sensitive);
        assert!(diff_configs(&review, &before)[0].sensitive);
        let after = BotConfig::default();
        let c = &diff_configs(&before, &after)[0];
        assert_eq!(c.removed, ["deny Bash(rm*)"]);
        assert!(c.sensitive);
    }

    #[test]
    fn wire_names() {
        for s in [
            BotVersionSource::Initial,
            BotVersionSource::Manual,
            BotVersionSource::Proposal,
            BotVersionSource::Revert,
            BotVersionSource::Approval,
        ] {
            assert_eq!(
                serde_json::to_string(&s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
            assert_eq!(BotVersionSource::parse(s.as_str()), Some(s));
        }
        for s in [
            BotProposalState::Pending,
            BotProposalState::Accepted,
            BotProposalState::Rejected,
        ] {
            assert_eq!(
                serde_json::to_string(&s).unwrap(),
                format!("\"{}\"", s.as_str())
            );
            assert_eq!(BotProposalState::parse(s.as_str()), Some(s));
        }
        let line = serde_json::to_string(&DiffLine::new(DiffOp::Remove, "x")).unwrap();
        assert_eq!(line, r#"{"op":"remove","text":"x"}"#);
    }
}
