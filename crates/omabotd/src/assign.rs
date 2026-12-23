//! Selector de issues para los bots programadores (#48).
//!
//! Reglas (las de CONTRIBUTING.md):
//!
//! - abiertas y con la etiqueta [`LABEL_READY`] (`bot-ready`);
//! - sin [`LABEL_IN_PROGRESS`] (`en-curso`), [`LABEL_BLOCKED`] (`bloqueada`) ni
//!   [`LABEL_NEEDS_HUMAN`] (`necesita-humano`);
//! - con todas sus dependencias cerradas: las líneas `- Depende de #N` del cuerpo;
//! - en orden de prioridad (`prio:p0` primero; sin prioridad, al final) y, a igual prioridad,
//!   por antigüedad (el número de issue, que la forja da en orden de creación);
//! - abiertas por un autor de confianza ([`Trust`], #71): con [`UntrustedPolicy::Skip`] (por
//!   defecto) las demás se descartan; con [`UntrustedPolicy::Flag`] siguen, marcadas.
//!
//! Todo es puro: las tablas de estado las monta quien llama ([`crate::tools`]).

use std::collections::{HashMap, HashSet};

use omabot_forge::{Issue, ResourceState};
use omabot_proto::{Bot, BotId, CAP_DEV, Task, TaskState};
use serde::Serialize;

/// Una tarea parada conserva su issue y su worktree, pero deja libre al bot (#1268).
pub(crate) fn is_busy(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Pending
            | TaskState::Assigned
            | TaskState::InProgress
            | TaskState::ChangesRequested
    )
}

/// El límite cuenta programadores, no tareas ni los encargos de otros perfiles.
pub(crate) struct DevBots {
    pub bots: Vec<Bot>,
    pub busy: HashSet<BotId>,
    /// Bots con una tarea en curso o por empezar, y su título. Unos cambios pedidos en un PR
    /// anterior no cuentan: ya conviven con la tarea siguiente, y retomarla no lo empeora.
    pub working: HashMap<BotId, String>,
    pub occupied: usize,
}

impl DevBots {
    pub fn new(mut bots: Vec<Bot>, tasks: Vec<Task>) -> Self {
        bots.retain(|b| b.capabilities.iter().any(|c| c == CAP_DEV));
        let (mut busy, mut working) = (HashSet::new(), HashMap::new());
        for task in tasks.into_iter().filter(|t| is_busy(t.state)) {
            let Some(bot) = task.assigned_bot_id else {
                continue;
            };
            busy.insert(bot);
            if task.state != TaskState::ChangesRequested {
                working.insert(bot, task.title);
            }
        }
        let occupied = bots.iter().filter(|b| busy.contains(&b.id)).count();
        Self {
            bots,
            busy,
            working,
            occupied,
        }
    }

    pub fn check_limit(&self, limit: usize) -> Result<(), String> {
        if self.occupied >= limit {
            return Err(format!(
                "ya hay {} bots programadores trabajando (límite {limit}): espera a que quede una plaza",
                self.occupied
            ));
        }
        Ok(())
    }
}

pub const LABEL_READY: &str = "bot-ready";
pub const LABEL_IN_PROGRESS: &str = "en-curso";
pub const LABEL_BLOCKED: &str = "bloqueada";
pub const LABEL_NEEDS_HUMAN: &str = "necesita-humano";
/// Etiquetas que sacan una issue de la selección.
pub const EXCLUDING_LABELS: [&str; 3] = [LABEL_IN_PROGRESS, LABEL_BLOCKED, LABEL_NEEDS_HUMAN];
/// Prioridad de las issues sin etiqueta `prio:`: detrás de `p3`.
pub const NO_PRIORITY: u8 = 9;

/// Estado conocido de una dependencia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepState {
    Open,
    Closed,
    /// No se pudo saber (no existe, es un PR o la forja falló): bloquea por prudencia.
    Unknown,
}

/// Qué hacer con las issues de autores que no son de confianza (#71).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UntrustedPolicy {
    /// Se descartan: el selector no las ofrece e `issue_assign` no las acepta.
    #[default]
    Skip,
    /// Siguen, marcadas como de autor no confiable (su texto ya va cercado como datos).
    Flag,
}

impl UntrustedPolicy {
    /// `skip`/`ignorar` o `flag`/`marcar` (sin distinguir mayúsculas).
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "skip" | "ignorar" | "descartar" => Some(Self::Skip),
            "flag" | "marcar" | "avisar" => Some(Self::Flag),
            _ => None,
        }
    }
}

/// Autores de confianza de un repositorio (#71): cuentas (sin distinguir mayúsculas) y qué
/// hacer con las demás.
#[derive(Debug, Clone, Default)]
pub struct Trust {
    logins: HashSet<String>,
    pub policy: UntrustedPolicy,
}

impl Trust {
    pub fn new<I, S>(logins: I, policy: UntrustedPolicy) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self {
            logins: logins
                .into_iter()
                .map(|l| l.as_ref().trim().to_lowercase())
                .filter(|l| !l.is_empty())
                .collect(),
            policy,
        }
    }

    /// ¿La abrió alguien de confianza? Sin autor conocido, no.
    pub fn trusts(&self, issue: &Issue) -> bool {
        issue
            .author
            .as_ref()
            .is_some_and(|a| self.logins.contains(&a.login.to_lowercase()))
    }

    /// Cuentas de confianza, en orden.
    pub fn logins(&self) -> Vec<String> {
        let mut v: Vec<String> = self.logins.iter().cloned().collect();
        v.sort();
        v
    }
}

/// Autor de la issue, o «desconocido».
pub fn author_of(issue: &Issue) -> String {
    issue
        .author
        .as_ref()
        .map_or_else(|| "desconocido".to_owned(), |a| a.login.clone())
}

/// Por qué una issue no es candidata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Skip {
    Closed,
    NotReady,
    Label {
        label: String,
    },
    /// Ya hay una tarea abierta en el tablero para ella.
    Taken,
    OpenDependency {
        number: u64,
    },
    UnknownDependency {
        number: u64,
    },
    /// La abrió alguien que no es de confianza (#71).
    UntrustedAuthor {
        author: String,
    },
}

impl Skip {
    pub fn describe(&self) -> String {
        match self {
            Skip::Closed => "está cerrada".into(),
            Skip::NotReady => format!("no tiene {LABEL_READY}"),
            Skip::Label { label } => format!("tiene {label}"),
            Skip::Taken => "ya tiene una tarea abierta en el tablero".into(),
            Skip::OpenDependency { number } => format!("depende de #{number}, que sigue abierta"),
            Skip::UnknownDependency { number } => {
                format!("depende de #{number}, cuyo estado no se conoce")
            }
            Skip::UntrustedAuthor { author } => {
                format!("la abrió {author}, que no es un autor de confianza")
            }
        }
    }
}

/// Resultado del selector: candidatas en orden y descartadas con su motivo.
#[derive(Debug, Default)]
pub struct Selection {
    pub ready: Vec<Issue>,
    pub skipped: Vec<(u64, Skip)>,
    /// Candidatas de autor no confiable ([`UntrustedPolicy::Flag`]).
    pub flagged: HashSet<u64>,
}

/// Números de las líneas `- Depende de #N` (también `* `, sin distinguir mayúsculas y con
/// varios números: `- Depende de #4 y #5`).
pub fn dependencies(body: &str) -> Vec<u64> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.trim_start();
        let Some(rest) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .map(str::trim_start)
        else {
            continue;
        };
        let lower = rest.to_lowercase();
        let Some(tail) = lower.strip_prefix("depende de") else {
            continue;
        };
        for part in tail.split('#').skip(1) {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse::<u64>()
                && !out.contains(&n)
            {
                out.push(n);
            }
        }
    }
    out
}

/// Prioridad de la issue: 0 para `prio:p0`… 3 para `prio:p3`; [`NO_PRIORITY`] sin etiqueta.
/// Si tiene varias, la más urgente.
pub fn priority(issue: &Issue) -> u8 {
    issue
        .labels
        .iter()
        .filter_map(|l| {
            let l = l.to_ascii_lowercase();
            l.strip_prefix("prio:p")?.parse::<u8>().ok()
        })
        .min()
        .unwrap_or(NO_PRIORITY)
}

/// ¿Puede un bot coger esta issue? `require_ready`: exigir `bot-ready` (el modo manual, en
/// el que la persona elige la issue, no lo exige).
pub fn check(
    issue: &Issue,
    deps: &dyn Fn(u64) -> DepState,
    taken: &HashSet<u64>,
    require_ready: bool,
) -> Result<(), Skip> {
    if issue.state != ResourceState::Open {
        return Err(Skip::Closed);
    }
    if require_ready && !issue.has_label(LABEL_READY) {
        return Err(Skip::NotReady);
    }
    if let Some(label) = EXCLUDING_LABELS.iter().find(|l| issue.has_label(l)) {
        return Err(Skip::Label {
            label: (*label).to_owned(),
        });
    }
    if taken.contains(&issue.number) {
        return Err(Skip::Taken);
    }
    for number in dependencies(issue.body.as_deref().unwrap_or_default()) {
        match deps(number) {
            DepState::Closed => {}
            DepState::Open => return Err(Skip::OpenDependency { number }),
            DepState::Unknown => return Err(Skip::UnknownDependency { number }),
        }
    }
    Ok(())
}

/// ¿Vale el autor de la issue según `trust`? Con [`UntrustedPolicy::Flag`] siempre vale (y
/// devuelve `Ok(true)` si hay que marcarla).
pub fn check_author(issue: &Issue, trust: &Trust) -> Result<bool, Skip> {
    if trust.trusts(issue) {
        return Ok(false);
    }
    match trust.policy {
        UntrustedPolicy::Flag => Ok(true),
        UntrustedPolicy::Skip => Err(Skip::UntrustedAuthor {
            author: author_of(issue),
        }),
    }
}

/// Elige y ordena las issues candidatas. `deps` dice el estado de cada dependencia;
/// `taken`, qué issues tienen ya una tarea abierta en el tablero; `trust`, de qué autores
/// fiarse.
pub fn select(
    issues: &[Issue],
    deps: &dyn Fn(u64) -> DepState,
    taken: &HashSet<u64>,
    trust: &Trust,
) -> Selection {
    let mut selection = Selection::default();
    for issue in issues {
        match check(issue, deps, taken, true).and_then(|()| check_author(issue, trust)) {
            Ok(flag) => {
                if flag {
                    selection.flagged.insert(issue.number);
                }
                selection.ready.push(issue.clone());
            }
            Err(skip) => selection.skipped.push((issue.number, skip)),
        }
    }
    selection
        .ready
        .sort_by_key(|issue| (priority(issue), issue.number));
    selection
}

/// Dependencias de estas issues que no están entre ellas (hay que preguntar a la forja).
pub fn unknown_dependencies(issues: &[Issue]) -> Vec<u64> {
    let known: HashSet<u64> = issues.iter().map(|i| i.number).collect();
    let mut out = Vec::new();
    for issue in issues {
        for n in dependencies(issue.body.as_deref().unwrap_or_default()) {
            if !known.contains(&n) && !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// Tabla de estados: las issues listadas más las consultadas aparte.
pub fn dep_table(issues: &[Issue], extra: HashMap<u64, DepState>) -> HashMap<u64, DepState> {
    let mut table = extra;
    for issue in issues {
        table.insert(
            issue.number,
            match issue.state {
                ResourceState::Open => DepState::Open,
                ResourceState::Closed => DepState::Closed,
            },
        );
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(number: u64, labels: &[&str], body: &str) -> Issue {
        Issue {
            number,
            revision: None,
            content_version: None,
            title: format!("Issue {number}"),
            body: Some(body.into()),
            state: ResourceState::Open,
            author: Some(omabot_forge::Account {
                login: "persona".into(),
            }),
            assignees: vec![],
            labels: labels.iter().map(|l| l.to_string()).collect(),
            url: format!("https://forja.example/equipo/proyecto/issues/{number}"),
        }
    }

    /// Confianza en los autores de todas estas issues.
    fn everyone(issues: &[Issue]) -> Trust {
        Trust::new(issues.iter().map(author_of), UntrustedPolicy::Skip)
    }

    fn by(mut issue: Issue, login: Option<&str>) -> Issue {
        issue.author = login.map(|l| omabot_forge::Account { login: l.into() });
        issue
    }

    /// Criterio de #71: una issue de un autor no confiable no la ofrece el selector (o va
    /// marcada, si así se configura). Sin autor conocido tampoco es de confianza.
    #[test]
    fn untrusted_authors_are_skipped_or_flagged() {
        let issues = vec![
            by(issue(1, &[LABEL_READY, "prio:p0"], ""), Some("Intrusa")),
            by(issue(2, &[LABEL_READY, "prio:p1"], ""), Some("PERSONA")),
            by(issue(3, &[LABEL_READY, "prio:p0"], ""), None),
            by(issue(4, &[LABEL_READY], ""), Some("omabot-bot")),
        ];
        let deps = |_| DepState::Closed;
        let trust = Trust::new(["persona", "omabot-bot"], UntrustedPolicy::Skip);
        let s = select(&issues, &deps, &HashSet::new(), &trust);
        let order: Vec<u64> = s.ready.iter().map(|i| i.number).collect();
        assert_eq!(order, [2, 4]);
        let skipped: HashMap<u64, Skip> = s.skipped.into_iter().collect();
        assert_eq!(
            skipped[&1],
            Skip::UntrustedAuthor {
                author: "Intrusa".into()
            }
        );
        assert!(
            skipped[&1]
                .describe()
                .contains("no es un autor de confianza")
        );
        assert_eq!(
            skipped[&3],
            Skip::UntrustedAuthor {
                author: "desconocido".into()
            }
        );
        assert!(s.flagged.is_empty());

        let flag = Trust::new(["persona"], UntrustedPolicy::Flag);
        let s = select(&issues, &deps, &HashSet::new(), &flag);
        let order: Vec<u64> = s.ready.iter().map(|i| i.number).collect();
        assert_eq!(order, [1, 3, 2, 4]);
        assert_eq!(s.flagged, HashSet::from([1, 3, 4]));
        assert_eq!(
            UntrustedPolicy::parse(" Marcar "),
            Some(UntrustedPolicy::Flag)
        );
        assert_eq!(UntrustedPolicy::parse("skip"), Some(UntrustedPolicy::Skip));
        assert_eq!(UntrustedPolicy::parse("quizá"), None);
    }

    #[test]
    fn parses_dependency_lines() {
        let body = "## Dependencias\n- Depende de #44\n- depende de #8 y #66\n  * Depende de #8\n\
                    - Bloquea #50\nDepende de #99 (no es una línea de lista)\n- Depende de nada";
        assert_eq!(dependencies(body), [44, 8, 66]);
        assert!(dependencies("").is_empty());
    }

    #[test]
    fn priority_from_labels() {
        assert_eq!(priority(&issue(1, &["prio:p2", "PRIO:P0"], "")), 0);
        assert_eq!(priority(&issue(1, &["prio:p3"], "")), 3);
        assert_eq!(priority(&issue(1, &["tipo:feature"], "")), NO_PRIORITY);
    }

    /// Conjunto de ejemplo con cada caso de las reglas.
    #[test]
    fn selects_ready_issues_by_priority_and_age() {
        let mut closed = issue(1, &[LABEL_READY, "prio:p0"], "");
        closed.state = ResourceState::Closed;
        let issues = vec![
            closed,
            issue(2, &[LABEL_READY, "prio:p1"], "- Depende de #1"),
            issue(3, &[LABEL_READY, "prio:p0"], "- Depende de #9"),
            issue(4, &[LABEL_READY, "prio:p0", "En-Curso"], ""),
            issue(5, &[LABEL_READY, "prio:p2"], ""),
            issue(6, &[LABEL_READY, "prio:p1"], "Sin dependencias."),
            issue(7, &[LABEL_READY, "bloqueada"], ""),
            issue(8, &[LABEL_READY, "necesita-humano"], ""),
            issue(9, &["prio:p0"], ""),
            issue(10, &[LABEL_READY], "- Depende de #500"),
            issue(11, &[LABEL_READY], ""),
            issue(12, &[LABEL_READY, "prio:p0"], "- Depende de #400"),
            issue(13, &[LABEL_READY, "prio:p0"], ""),
        ];
        let table = dep_table(&issues, HashMap::from([(400, DepState::Closed)]));
        let deps = |n: u64| table.get(&n).copied().unwrap_or(DepState::Unknown);
        let taken = HashSet::from([13]);
        assert_eq!(unknown_dependencies(&issues), [500, 400]);

        let s = select(&issues, &deps, &taken, &everyone(&issues));
        let order: Vec<u64> = s.ready.iter().map(|i| i.number).collect();
        // p0 (12), p1 por antigüedad (2, 6), p2 (5) y sin prioridad (11).
        assert_eq!(order, [12, 2, 6, 5, 11]);
        let skipped: HashMap<u64, Skip> = s.skipped.into_iter().collect();
        assert_eq!(skipped[&1], Skip::Closed);
        assert_eq!(skipped[&3], Skip::OpenDependency { number: 9 });
        assert_eq!(
            skipped[&4],
            Skip::Label {
                label: LABEL_IN_PROGRESS.into()
            }
        );
        assert_eq!(
            skipped[&7],
            Skip::Label {
                label: LABEL_BLOCKED.into()
            }
        );
        assert_eq!(
            skipped[&8],
            Skip::Label {
                label: LABEL_NEEDS_HUMAN.into()
            }
        );
        assert_eq!(skipped[&9], Skip::NotReady);
        assert_eq!(skipped[&10], Skip::UnknownDependency { number: 500 });
        assert_eq!(skipped[&13], Skip::Taken);
        assert!(skipped[&3].describe().contains("#9"));
    }

    /// Criterio de #48: nunca se elige una issue con dependencias abiertas.
    #[test]
    fn never_selects_with_open_dependencies() {
        let issues = vec![
            issue(
                20,
                &[LABEL_READY, "prio:p0"],
                "- Depende de #21\n- Depende de #22",
            ),
            issue(21, &[], ""),
        ];
        let mut closed22 = HashMap::from([(22, DepState::Closed)]);
        let table = dep_table(&issues, closed22.clone());
        let deps = |n: u64| table.get(&n).copied().unwrap_or(DepState::Unknown);
        assert!(
            select(&issues, &deps, &HashSet::new(), &everyone(&issues))
                .ready
                .is_empty()
        );
        // Modo manual: sin bot-ready vale, pero las dependencias siguen mandando.
        assert_eq!(
            check(&issues[0], &deps, &HashSet::new(), false),
            Err(Skip::OpenDependency { number: 21 })
        );
        // Cerrada la 21, ya es candidata.
        let mut done = issues.clone();
        done[1].state = ResourceState::Closed;
        closed22.insert(21, DepState::Closed);
        let table = dep_table(&done, closed22);
        let deps = |n: u64| table.get(&n).copied().unwrap_or(DepState::Unknown);
        assert_eq!(
            select(&done, &deps, &HashSet::new(), &everyone(&done)).ready[0].number,
            20
        );
        assert_eq!(
            check(&issue(30, &[], ""), &deps, &HashSet::new(), false),
            Ok(())
        );
    }
}
