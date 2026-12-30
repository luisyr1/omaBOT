//! Capacidades de herramientas (provisional, hasta el motor de permisos `sec-perms`).
//!
//! No hay roles cableados: cada bot guarda en el store su lista `Bot::capabilities`, que es
//! la fuente de verdad. Las capacidades de herramienta son:
//!
//! - grupos con nombre ([`GROUPS`]): `coordination` → `bot_*`, las `task_*` del tablero,
//!   `issue_*`, `plan_issues`, `pr_status`, `ask_human`, `approval_answer` y `routine_*` (rutinas:
//!   proponer, que aprueba la persona, y esperas propias, #145) (las de forja actúan además
//!   con un complemento `plugin:<id>`) y `question_answer` y `question_escalate`; `dev` → `task_commit_push`,
//!   `task_check`, `task_sync_base`, `pr_create`, `pr_update`, `pr_ci_log` e `issue_read`,
//!   acotadas a la tarea activa con worktree del bot, más
//!   `task_report`, `task_note` y `ask_coordinator` (#310, #363); `worker` → solo
//!   `task_report`, `task_note` y `ask_coordinator`; `review` → `pr_diff`, `pr_ci_log` y `pr_review`
//!   (revisar el PR de una tarea de otro bot con su propio complemento de forja; nunca
//!   aprobar ni fusionar, #51), más
//!   `task_report`, `task_note` y `ask_coordinator`; `dev`, `worker` y `review` dan además
//!   `routine_report_failure` (marcar fallida la ejecución de rutina en curso, #351, que
//!   `coordination` da con `routine_*`); `memory` → `memory_add`, `memory_list`,
//!   `memory_edit` y `memory_forget`, siempre sobre la memoria del propio bot,
//!   `instructions_propose` (una propuesta de `bot_update` que añade una regla permanente a
//!   sus propias instrucciones, #377), `user_profile_propose`,
//!   que solo deja una propuesta para `USER.md` que la persona aprueba (#218), y
//!   `session_search`, que busca en sus canales, su memoria y sus tareas y rutinas (#129);
//!   `skills` → `skill_read` (el cuerpo de sus skills activas) y `skill_propose` (una
//!   tarjeta para que la persona guarde una skill nueva, #190); `secrets` → `secret_request`
//!   (pedir un secreto que va directo al llavero y le llega como variable de entorno) y
//!   `secret_list` (sus nombres, nunca valores) (#340), que no se concede por defecto;
//!   `background` → `command_background` (lanzar una orden larga en segundo plano y despertar
//!   al acabar, #353), que tampoco se concede por defecto; `bot_design` → `design_propose`
//!   (proponer a la persona un bot nuevo, que solo crea ella, #1771), que tampoco. `dev`, `worker` y `review` dan
//!   también `routine_done` (dar por terminada la rutina en curso, #352);
//! - nombres de herramienta sueltos que el daemon acepta como capacidad
//!   (`omabot_ping`, `attach_file`, `channel_post` y `page_publish`, ver `omabot_proto::TOOL_CAPABILITIES`).
//!   `attach_file` y `channel_post` también van en `coordination`.
//!
//! Las capacidades `plugin:<id>` son de complementos y no dan herramientas por ahora.
//! Un bot sin capacidades de herramienta no ve ninguna y su motor no recibe servidor MCP.

use omabot_proto::{
    CAP_BACKGROUND, CAP_BOT_DESIGN, CAP_BROWSER, CAP_COORDINATION, CAP_DEV, CAP_LOCAL_NOTES,
    CAP_MEMORY, CAP_REVIEW, CAP_SECRETS, CAP_SKILLS, CAP_VAULT, CAP_WEB, CAP_WORK_INBOX,
    CAP_WORKER,
};

/// Grupos de capacidades: nombre → patrones de herramienta (nombre exacto o prefijo `x_*`).
pub const GROUPS: &[(&str, &[&str])] = &[
    (
        CAP_COORDINATION,
        &[
            "bot_*",
            "task_create",
            "task_update",
            "task_list",
            "task_start",
            "task_cancel_dispatch",
            "task_note",
            "issue_create",
            "issue_update",
            "issue_next",
            "issue_assign",
            "plan_issues",
            "pr_status",
            "ask_human",
            "approval_answer",
            "question_answer",
            "question_escalate",
            "attach_file",
            "channel_post",
            "routine_*",
            "suggestion_propose",
        ],
    ),
    (
        CAP_DEV,
        &[
            "task_commit_push",
            "task_check",
            "pr_create",
            "task_sync_base",
            "pr_update",
            "pr_ci_log",
            "issue_read",
            "task_report",
            "task_note",
            "ask_coordinator",
            "routine_report_failure",
            "routine_done",
        ],
    ),
    (
        CAP_WORKER,
        &[
            "task_report",
            "task_note",
            "ask_coordinator",
            "routine_report_failure",
            "routine_done",
        ],
    ),
    (
        CAP_REVIEW,
        &[
            "pr_diff",
            "pr_review",
            "pr_ci_log",
            "task_report",
            "task_note",
            "ask_coordinator",
            "routine_report_failure",
            "routine_done",
        ],
    ),
    (
        CAP_MEMORY,
        &[
            "memory_*",
            "user_profile_propose",
            "session_search",
            "instructions_propose",
        ],
    ),
    (CAP_SKILLS, &["skill_read", "skill_propose"]),
    (CAP_SECRETS, &["secret_request", "secret_list"]),
    (CAP_BACKGROUND, &["command_background"]),
    (CAP_WEB, &["web_search", "web_fetch"]),
    (CAP_BROWSER, super::browser::NAMES),
    (CAP_VAULT, &["vault_login"]),
    (CAP_LOCAL_NOTES, &["notes_read"]),
    (CAP_BOT_DESIGN, &["design_propose"]),
];

/// Patrones de herramienta que concede una capacidad de grupo (vacío si no es un grupo).
pub fn expand(capability: &str) -> &'static [&'static str] {
    GROUPS
        .iter()
        .find(|(name, _)| *name == capability)
        .map(|(_, patterns)| *patterns)
        .unwrap_or(&[])
}

/// ¿Permiten estas capacidades usar la herramienta `tool`?
pub fn allows(capabilities: &[String], tool: &str) -> bool {
    capabilities.iter().any(|cap| {
        cap == tool
            || (cap == CAP_WORK_INBOX && tool == "work_inbox_publish")
            || expand(cap)
                .iter()
                .any(|pattern| pattern_matches(pattern, tool))
    })
}

/// Capacidades de un turno con la lista `tools` de una rutina (#354): de cada entrada, la que
/// sea una capacidad del bot o una herramienta que sus capacidades ya dan (que queda como
/// capacidad suelta). Nunca más que `capabilities`; lo que no encaja se descarta.
pub fn narrow(capabilities: &[String], tools: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tools.iter().map(|t| t.trim()) {
        let ok = capabilities.iter().any(|c| c == t)
            || (!t.contains('*') && !t.contains(':') && allows(capabilities, t));
        if ok && !out.iter().any(|o| o == t) {
            out.push(t.to_owned());
        }
    }
    out
}

fn pattern_matches(pattern: &str, tool: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => tool.starts_with(prefix),
        None => pattern == tool,
    }
}

/// Herramientas que se pueden usar en un turno de ronda (#219), si además las dan las
/// capacidades del bot: las que solo leen y las que solo proponen algo que decide la persona.
/// Lo impone el daemon con el token del turno, no el modelo.
pub const ROUND_TOOLS: &[&str] = &[
    "bot_list",
    "bot_transcript",
    "task_list",
    "pr_status",
    "routine_list",
    "memory_list",
    "session_search",
    "routine_propose",
    "suggestion_propose",
    "skill_read",
    "skill_propose",
];

/// ¿Se puede usar `tool` en un turno de ronda?
pub fn round_allows(tool: &str) -> bool {
    ROUND_TOOLS.contains(&tool)
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{CAP_OMABOT_PING, plugin_capability};

    fn caps(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn coordination_group() {
        let c = caps(&[CAP_COORDINATION]);
        for t in [
            "bot_create",
            "bot_await_turn",
            "task_create",
            "issue_create",
            "issue_update",
            "issue_next",
            "issue_assign",
            "plan_issues",
            "pr_status",
            "ask_human",
            "approval_answer",
            "question_answer",
            "question_escalate",
            "attach_file",
            "channel_post",
            "routine_list",
            "routine_propose",
            "routine_wait",
            "routine_wait_cancel",
            "suggestion_propose",
        ] {
            assert!(allows(&c, t), "{t}");
        }
        assert!(!allows(&caps(&[CAP_DEV]), "routine_propose"));
        assert!(!allows(&caps(&[CAP_MEMORY]), "routine_wait"));
        // Informar y preguntar al Coordinador: dev y worker, no coordination.
        for t in ["task_report", "ask_coordinator"] {
            assert!(!allows(&c, t), "{t}");
            assert!(allows(&caps(&[CAP_DEV]), t), "{t}");
            assert!(allows(&caps(&[CAP_WORKER]), t), "{t}");
        }
        // La nota de progreso (#363): todos los que trabajan en tareas y el Coordinador.
        for cap in [CAP_COORDINATION, CAP_DEV, CAP_WORKER, CAP_REVIEW] {
            assert!(allows(&caps(&[cap]), "task_note"), "{cap}");
        }
        assert!(!allows(&caps(&[CAP_MEMORY]), "task_note"));
        assert!(!allows(&caps(&[CAP_WORKER]), "task_commit_push"));
        assert!(!allows(&caps(&[CAP_WORKER]), "question_answer"));
        for c in [
            caps(&[]),
            caps(&[CAP_WORKER]),
            caps(&[CAP_DEV]),
            caps(&[CAP_REVIEW]),
        ] {
            assert!(!allows(&c, "question_escalate"));
        }
        // La de permisos del motor no la da ninguna capacidad (#70).
        assert!(!allows(&c, "approval_prompt"));
        assert!(!allows(&c, "ask_humans"));
        // Las del programador no van con coordination (ni al revés).
        for t in ["task_commit_push", "task_check", "pr_create", "issue_read"] {
            assert!(!allows(&c, t), "{t}");
            assert!(allows(&caps(&[CAP_DEV]), t), "{t}");
        }
        for cap in [CAP_DEV, CAP_WORKER, CAP_REVIEW, CAP_MEMORY] {
            assert!(!allows(&caps(&[cap]), "issue_update"), "{cap}");
        }
        assert!(!allows(&caps(&[CAP_DEV]), "task_update"));
        assert!(!allows(&caps(&[CAP_DEV]), "merge_pull_request"));
        assert!(!allows(&c, "omabot_ping"));
        assert!(!allows(&c, "merge_pull_request"));
    }

    #[test]
    fn review_group_reviews_and_reports_but_never_merges() {
        let r = caps(&[CAP_REVIEW]);
        for t in ["pr_diff", "pr_review", "task_report", "ask_coordinator"] {
            assert!(allows(&r, t), "{t}");
        }
        for t in [
            "task_commit_push",
            "pr_create",
            "task_update",
            "bot_send",
            "merge_pull_request",
        ] {
            assert!(!allows(&r, t), "{t}");
        }
        // Publicar revisiones es solo de review: ni coordination, ni dev, ni worker.
        for cap in [CAP_COORDINATION, CAP_DEV, CAP_WORKER, CAP_MEMORY] {
            assert!(!allows(&caps(&[cap]), "pr_review"), "{cap}");
            assert!(!allows(&caps(&[cap]), "pr_diff"), "{cap}");
        }
    }

    #[test]
    fn memory_group_is_separate() {
        let m = caps(&[CAP_MEMORY]);
        for t in [
            "memory_add",
            "memory_list",
            "memory_forget",
            "user_profile_propose",
        ] {
            assert!(allows(&m, t), "{t}");
            assert!(!allows(&caps(&[CAP_COORDINATION]), t), "{t}");
            assert!(!allows(&caps(&[CAP_DEV]), t), "{t}");
        }
        assert!(!allows(&m, "bot_create"));
        assert!(!allows(&m, "attach_file"));
    }

    #[test]
    fn single_tools_and_nothing() {
        assert!(allows(&caps(&[CAP_OMABOT_PING]), "omabot_ping"));
        assert!(!allows(&caps(&[CAP_OMABOT_PING]), "bot_create"));
        assert!(allows(&caps(&["attach_file"]), "attach_file"));
        assert!(!allows(&caps(&["attach_file"]), "bot_create"));
        assert!(allows(&caps(&["channel_post"]), "channel_post"));
        assert!(!allows(&caps(&["channel_post"]), "bot_send"));
        assert!(!allows(&[], "omabot_ping"));
        // Las de complemento no dan herramientas; un patrón suelto tampoco es capacidad.
        assert!(!allows(&[plugin_capability("gh")], "bot_create"));
        assert!(!allows(&caps(&["bot_*"]), "bot_create"));
    }

    #[test]
    fn routine_tools_only_narrow() {
        let bot = caps(&[CAP_COORDINATION, CAP_MEMORY]);
        // Una capacidad del bot, una herramienta que ya da otra suya: valen.
        let n = narrow(&bot, &caps(&[CAP_MEMORY, "routine_wait"]));
        assert_eq!(n, caps(&[CAP_MEMORY, "routine_wait"]));
        assert!(allows(&n, "routine_wait") && allows(&n, "memory_add"));
        assert!(!allows(&n, "routine_list") && !allows(&n, "bot_create"));
        // Lo que el bot no tiene, nunca: ni la capacidad ni sus herramientas.
        assert!(narrow(&bot, &caps(&[CAP_DEV, "task_commit_push", "omabot_ping"])).is_empty());
        assert!(narrow(&bot, &caps(&["bot_*", "plugin:gh"])).is_empty());
        assert!(narrow(&[], &caps(&[CAP_MEMORY])).is_empty());
        // Si el bot pierde una capacidad, el turno también.
        let less = caps(&[CAP_MEMORY]);
        assert_eq!(narrow(&less, &n), caps(&[CAP_MEMORY]));
    }

    #[test]
    fn every_group_is_a_known_capability() {
        for (name, _) in GROUPS {
            assert!(omabot_proto::TOOL_CAPABILITIES.contains(name), "{name}");
        }
    }

    #[test]
    fn local_notes_capability_is_separate_and_not_granted_by_default() {
        use omabot_proto::CAP_LOCAL_NOTES;

        assert_eq!(expand(CAP_LOCAL_NOTES), &["notes_read"]);
        assert!(!allows(&[], "notes_read"));
        assert!(!allows(&caps(&[CAP_MEMORY]), "notes_read"));
        assert!(allows(&caps(&[CAP_LOCAL_NOTES]), "notes_read"));
    }

    #[test]
    fn work_inbox_publication_has_its_own_opt_in_capability() {
        assert!(!allows(&[], "work_inbox_publish"));
        assert!(allows(
            &caps(&[omabot_proto::CAP_WORK_INBOX]),
            "work_inbox_publish"
        ));
        assert!(!allows(&caps(&[CAP_COORDINATION]), "work_inbox_publish"));
    }
}
