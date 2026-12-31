//! Herramientas `task_*`: el tablero de tareas del equipo (ver `omabot_proto::tasks`). Las da
//! la capacidad `coordination`.

use omabot_proto::{BotId, Task, TaskId, TaskState};
use serde::Deserialize;
use serde_json::{Value, json};

use super::registry::{Tool, ToolCtx, ToolOutput, parse_args};
use crate::hub::Hub;

pub fn tools() -> Vec<Tool> {
    vec![
        task_create(),
        task_update(),
        task_list(),
        task_start(),
        task_cancel_dispatch(),
        task_note(),
    ]
}

fn fail((_, message): (omabot_proto::ErrorCode, String)) -> String {
    message
}

/// Estados para el esquema JSON.
fn state_names() -> Vec<&'static str> {
    TaskState::ALL.iter().map(|s| s.as_str()).collect()
}

/// Una línea legible con lo esencial de la tarea.
pub(crate) fn describe(hub: &Hub, t: &Task) -> String {
    let mut parts = vec![format!(
        "Tarea {} «{}» · {} ({})",
        t.id,
        t.title,
        t.state.label(),
        t.state.as_str()
    )];
    if let Some(r) = &t.repo {
        parts.push(r.clone());
    }
    if let Some(n) = t.issue_number {
        parts.push(format!("issue #{n}"));
    }
    if let Some(n) = t.pr_number {
        parts.push(format!("PR #{n}"));
    }
    if let Some(b) = &t.branch {
        parts.push(format!("rama {b}"));
    }
    if let Some(b) = t.assigned_bot_id {
        parts.push(format!("asignada a {}", hub.bot_name(b)));
    }
    parts.join(" · ")
}

fn resolve_bot(hub: &Hub, reference: Option<String>) -> Result<Option<BotId>, String> {
    reference
        .map(|r| hub.find_bot(&r).map(|b| b.id).map_err(fail))
        .transpose()
}

// ───────────────────────────── task_create ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    issue_number: Option<u64>,
    #[serde(default)]
    assigned_bot: Option<String>,
}

fn task_create() -> Tool {
    Tool::new(
        "task_create",
        "Crea una tarea en el tablero del equipo, enlazada si quieres a una issue de la forja \
         (repo + issue_number) y asignada a un bot. Empieza en pending (o assigned si tiene bot).",
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "description": {"type": "string"},
                "repo": {"type": "string", "description": "propietario/nombre"},
                "issue_number": {"type": "integer", "minimum": 1},
                "assigned_bot": {"type": "string", "description": "Id o nombre del bot."}
            },
            "required": ["title"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: CreateArgs = parse_args(args)?;
            let assigned_bot_id = resolve_bot(&ctx.hub, a.assigned_bot)?;
            let task = ctx
                .hub
                .create_task(Task {
                    id: TaskId::nil(),
                    title: a.title,
                    description: a.description.filter(|d| !d.trim().is_empty()),
                    state: TaskState::Pending,
                    repo: a.repo,
                    issue_number: a.issue_number,
                    assigned_bot_id,
                    worktree_path: None,
                    branch: None,
                    pr_number: None,
                    head_sha: None,
                    created_by_bot_id: Some(ctx.bot.id),
                    created_at_ms: 0,
                    updated_at_ms: 0,
                    waiting_for_check: None,
                    note: None,
                })
                .map_err(fail)?;
            Ok(
                ToolOutput::text(format!("Creada. {}", describe(&ctx.hub, &task)))
                    .with_data(json!({ "task": task })),
            )
        },
    )
}

// ───────────────────────────── task_update ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    task_id: TaskId,
    #[serde(default)]
    state: Option<TaskState>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    issue_number: Option<u64>,
    #[serde(default)]
    assigned_bot: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    worktree_path: Option<String>,
    #[serde(default)]
    pr_number: Option<u64>,
    #[serde(default)]
    head_sha: Option<String>,
    #[serde(default)]
    unassign: bool,
    #[serde(default)]
    reason: Option<String>,
}

fn task_update() -> Tool {
    Tool::new(
        "task_update",
        "Cambia el estado o los datos de una tarea. Los cambios de estado se validan: p. ej. de \
         pending a assigned o in_progress; merged solo con un PR abierto (la fusión la hace \
         siempre una persona). No se puede cancelar con el PR abierto ni cerrar (cancelled, \
         merged) con trabajo vivo: un intento abierto, un bot trabajando en ella o una \
         pregunta suya sin responder (responde conflict con los motivos). Reasignar \
         (assigned_bot a otro bot, o unassign para devolvérsela a la persona) cierra el \
         intento del anterior y lo apunta en su línea de tiempo con reason; la rama, el \
         worktree y el PR se quedan. Si juntas una reasignación y el cambio de una tarea \
         fallida a pending, la reasignación ocurre primero: si el bot ya está ocupado, el \
         cambio de estado da conflict y la tarea queda reasignada pero sigue fallida. \
         Consulta task_list antes de reintentar. Los campos que no pases no cambian.",
        json!({
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "state": {"type": "string", "enum": state_names()},
                "title": {"type": "string"},
                "description": {"type": "string"},
                "repo": {"type": "string", "description": "propietario/nombre"},
                "issue_number": {"type": "integer", "minimum": 1},
                "assigned_bot": {"type": "string", "description": "Id o nombre del bot."},
                "branch": {"type": "string"},
                "worktree_path": {"type": "string"},
                "pr_number": {"type": "integer", "minimum": 1},
                "head_sha": {"type": "string"},
                "unassign": {"type": "boolean", "description": "Devuelve la tarea a la persona (sin bot)."},
                "reason": {"type": "string", "description": "Por qué la reasignas (queda en su línea de tiempo)."}
            },
            "required": ["task_id"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: UpdateArgs = parse_args(args)?;
            let closes = a.state.is_some_and(TaskState::is_terminal);
            let assigned = resolve_bot(&ctx.hub, a.assigned_bot)?;
            if a.unassign && assigned.is_some() {
                return Err("pasa assigned_bot o unassign, no los dos".into());
            }
            let current = ctx.hub.get_task_for_tool(a.task_id).map_err(fail)?;
            // Guarda de cierre (#365): ni con el PR abierto ni con trabajo vivo.
            if let Some(next) = a.state {
                let why = ctx.hub.close_blockers(&current, next, ctx.bot.id);
                if !why.is_empty() {
                    return Err(format!(
                        "conflict: no se puede pasar la tarea «{}» a {}: {}.",
                        current.title,
                        next.as_str(),
                        why.join("; ")
                    ));
                }
            }
            // Reasignar (#365): de un bot a otro o a la persona, con nota en la línea de
            // tiempo. La primera asignación es un cambio más.
            let reassign = if a.unassign {
                Some(None)
            } else {
                assigned
                    .filter(|b| current.assigned_bot_id.is_some_and(|c| c != *b))
                    .map(Some)
            };
            if let Some(to) = reassign {
                ctx.hub
                    .reassign_task(a.task_id, to, &ctx.bot, a.reason.as_deref())
                    .await
                    .map_err(fail)?;
            }
            let task = ctx
                .hub
                .update_task(a.task_id, |t| {
                    if let Some(v) = a.state {
                        t.state = v;
                    }
                    if let Some(v) = a.title {
                        t.title = v;
                    }
                    if let Some(v) = a.description {
                        t.description = Some(v).filter(|d| !d.trim().is_empty());
                    }
                    t.repo = a.repo.or(t.repo.take());
                    t.issue_number = a.issue_number.or(t.issue_number);
                    t.assigned_bot_id = assigned.or(t.assigned_bot_id);
                    t.branch = a.branch.or(t.branch.take());
                    t.worktree_path = a.worktree_path.or(t.worktree_path.take());
                    t.pr_number = a.pr_number.or(t.pr_number);
                    t.head_sha = a.head_sha.or(t.head_sha.take());
                })
                .map_err(fail)?;
            if closes {
                // Fusionada o cancelada: fuera su worktree (si no queda trabajo sin empujar).
                let _cleanup = ctx.hub.cleanup_task_worktree(&task);
            }
            if a.state.is_some() {
                // Fallida o cancelada: fuera `en-curso` de su issue (en segundo plano).
                ctx.hub.release_issue_label(&task);
            }
            Ok(
                ToolOutput::text(format!("Actualizada. {}", describe(&ctx.hub, &task)))
                    .with_data(json!({ "task": task })),
            )
        },
    )
}

// ───────────────────────────── task_list ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    #[serde(default)]
    state: Option<TaskState>,
    #[serde(default)]
    assigned_bot: Option<String>,
}

fn task_list() -> Tool {
    Tool::new(
        "task_list",
        "Lista las tareas del tablero, de la más reciente a la más antigua, con filtros \
         opcionales por estado y por bot asignado.",
        json!({
            "type": "object",
            "properties": {
                "state": {"type": "string", "enum": state_names()},
                "assigned_bot": {"type": "string", "description": "Id o nombre del bot."}
            },
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: ListArgs = parse_args(args)?;
            let bot = resolve_bot(&ctx.hub, a.assigned_bot)?;
            let tasks = ctx.hub.list_tasks(a.state, bot).map_err(fail)?;
            let text = if tasks.is_empty() {
                "No hay tareas.".to_owned()
            } else {
                tasks
                    .iter()
                    .map(|t| format!("- {}", describe(&ctx.hub, t)))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(ToolOutput::text(text).with_data(json!({ "tasks": tasks })))
        },
    )
}

// ───────────────────────────── task_start ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartArgs {
    task_id: TaskId,
    repo_path: String,
    #[serde(default)]
    base: Option<String>,
}

fn task_start() -> Tool {
    Tool::new(
        "task_start",
        "Empieza una tarea asignada: crea un worktree de git propio para ella (rama \
         bot/<tarea>-<título>, desde base o desde el HEAD del repositorio) a partir del repo \
         local repo_path, con target/ y node_modules/ clonados con reflink si se puede, y la \
         pasa a in_progress. Si la copia principal tiene .omabot/worktree.toml, copia sus \
         ficheros include y corre su setup (la primera vez, o si cambia, la persona lo \
         aprueba); si el setup falla, la tarea no se entrega. Desde el siguiente turno, el bot \
         asignado trabaja en ese worktree y nunca en la copia principal. Si ya existía, lo \
         reutiliza. Si la tarea es tuya, el resultado dice si recibes otro turno en ella al \
         terminar este: sirve también para pasar de una de tus tareas a otra.",
        json!({
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "repo_path": {"type": "string", "description": "Ruta absoluta (o ~/…) a un repositorio git local."},
                "base": {"type": "string", "description": "Rama, etiqueta o commit de partida (por defecto, HEAD)."}
            },
            "required": ["task_id", "repo_path"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: StartArgs = parse_args(args)?;
            let (task, wt) = ctx
                .hub
                .start_task(a.task_id, a.repo_path, a.base, Some(&ctx.bot))
                .await
                .map_err(fail)?;
            let caches = if wt.caches.is_empty() {
                String::new()
            } else {
                let list: Vec<String> = wt
                    .caches
                    .iter()
                    .map(|c| match &c.skipped {
                        None if c.reflinked => {
                            format!("{}/ clonado con reflink en {} ms", c.dir, c.millis)
                        }
                        None => format!("{}/ copiado sin reflink en {} ms", c.dir, c.millis),
                        Some(why) => format!("{}/ sin copiar ({why})", c.dir),
                    })
                    .collect();
                format!(" Cachés: {}.", list.join("; "))
            };
            let includes = if wt.includes.is_empty() {
                String::new()
            } else {
                let list: Vec<String> = wt
                    .includes
                    .iter()
                    .map(|c| match &c.skipped {
                        None => format!("{} copiado", c.path),
                        Some(why) => format!("{} sin copiar ({why})", c.path),
                    })
                    .collect();
                format!(" Ficheros incluidos: {}.", list.join("; "))
            };
            let setup = match &wt.setup {
                None => String::new(),
                Some(s) if !s.ran => " Setup: ya hecho en este worktree.".to_owned(),
                Some(s) => format!(" Setup: correcto en {} s.", s.millis / 1000),
            };
            let verb = if wt.reused {
                "Ya existía el"
            } else {
                "Creado el"
            };
            // Este turno no puede escribir ahí: si la tarea es suya, le llega otro que sí (#1643).
            let next = if task.assigned_bot_id == Some(ctx.bot.id)
                && ctx.hub.continue_own_task(&ctx.bot, &task)
            {
                " La tarea es tuya: termina este turno y omaBOT te abre otro en su worktree."
            } else {
                ""
            };
            let text = format!(
                "{verb} worktree {} (rama {}, desde {}).{caches}{includes}{setup}{next} {}",
                wt.path.display(),
                wt.branch,
                &wt.base_sha[..wt.base_sha.len().min(12)],
                describe(&ctx.hub, &task)
            );
            Ok(ToolOutput::text(text).with_data(json!({ "task": task, "worktree": wt })))
        },
    )
}

// ─────────────────────────── task_cancel_dispatch ───────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelDispatchArgs {
    task_id: TaskId,
    reason: String,
}

fn task_cancel_dispatch() -> Tool {
    Tool::new(
        "task_cancel_dispatch",
        "Cierra como cancelado el intento abierto de una tarea asignada. Indica un motivo; \
         no se puede cerrar mientras el turno de ese intento esté en ejecución o en cola. \
         No cambia la asignación de la tarea.",
        json!({
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "reason": {"type": "string", "description": "Motivo obligatorio del cierre."}
            },
            "required": ["task_id", "reason"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: CancelDispatchArgs = parse_args(args)?;
            let reason = a.reason.trim();
            if reason.is_empty() {
                return Err("el motivo del cierre no puede estar vacío".to_owned());
            }
            let dispatch = ctx
                .hub
                .cancel_task_dispatch(a.task_id, &ctx.bot, reason)
                .map_err(fail)?;
            Ok(ToolOutput::text(format!(
                "Intento {} de la tarea {} cancelado. La tarea sigue asignada al mismo bot.",
                dispatch.attempt, dispatch.task_id
            ))
            .with_data(json!({ "dispatch": dispatch })))
        },
    )
}

// ───────────────────────────── task_note ─────────────────────────────

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteArgs {
    text: String,
    #[serde(default)]
    task_id: Option<TaskId>,
}

fn task_note() -> Tool {
    Tool::new(
        "task_note",
        "Deja en la tarea una nota de progreso (en qué estás, qué falta), en una o dos frases. \
         No lanza turnos ni avisa a nadie: la persona y el Coordinador la ven en la tarjeta de \
         la tarea y en su línea de tiempo. Cada nota sustituye a la anterior. Sin task_id, va a \
         tu intento abierto o a tu tarea activa. Úsala en los trabajos largos, en vez de \
         escribir al Coordinador para contar que sigues.",
        json!({
            "type": "object",
            "properties": {
                "text": {"type": "string", "description": format!("La nota (hasta {} caracteres).", crate::hub::MAX_TASK_NOTE)},
                "task_id": {"type": "string", "description": "Tarea (opcional: por defecto, la tuya en curso)."}
            },
            "required": ["text"],
            "additionalProperties": false
        }),
        |ctx: ToolCtx, args: Value| async move {
            let a: NoteArgs = parse_args(args)?;
            let hub = &ctx.hub;
            let task_id = a
                .task_id
                .or_else(|| hub.open_dispatch(ctx.bot.id).map(|d| d.task_id))
                .or_else(|| hub.turn_of(ctx.bot.id).1)
                .ok_or_else(|| "no tienes ninguna tarea en curso: indica task_id".to_owned())?;
            let task = hub.get_task_for_tool(task_id).map_err(fail)?;
            let coordinates = ctx
                .bot
                .capabilities
                .iter()
                .any(|c| c == omabot_proto::CAP_COORDINATION);
            let mine = task.assigned_bot_id == Some(ctx.bot.id)
                || hub
                    .open_dispatch(ctx.bot.id)
                    .is_some_and(|d| d.task_id == task.id);
            if !coordinates && !mine {
                return Err(format!(
                    "la tarea «{}» no es tuya: solo dejas notas en las tareas que te han \
                     asignado o encargado",
                    task.title
                ));
            }
            let task = hub
                .note_task(task.id, Some(&ctx.bot), &a.text)
                .map_err(fail)?;
            Ok(ToolOutput::text(format!(
                "Nota guardada en la tarea «{}». No se avisa a nadie: sigue con tu trabajo.",
                task.title
            ))
            .with_data(json!({ "task": task })))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{err_result, ok_result};
    use omabot_proto::Event;

    #[tokio::test]
    async fn create_update_and_list_with_validated_transitions() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let dev = hub.test_bot("Dev", &[]);
        let mut events = hub.subscribe();
        let call = |name: &'static str, args: Value| {
            let (hub, coordi) = (hub.clone(), coordi.clone());
            async move { hub.tools.call_as(&hub, &coordi, name, args).await }
        };

        let e = err_result(call("task_create", json!({"title": "  "})).await);
        assert!(e.contains("título"), "{e}");
        let e = err_result(call("task_create", json!({"title": "x", "repo": "sin-barra"})).await);
        assert!(e.contains("propietario/nombre"), "{e}");

        let (text, data) = ok_result(
            call(
                "task_create",
                json!({"title": "Telegram", "repo": "equipo/proyecto", "issue_number": 24}),
            )
            .await,
        );
        let task: Task = serde_json::from_value(data["task"].clone()).unwrap();
        assert_eq!(task.state, TaskState::Pending);
        assert_eq!(task.created_by_bot_id, Some(coordi.id));
        assert!(text.contains("issue #24"), "{text}");
        let ev = events.recv().await.unwrap();
        assert!(matches!(ev, Event::TaskCreated { task: ref t } if t.id == task.id));

        // Transición inválida: no cambia nada.
        let e = err_result(
            call(
                "task_update",
                json!({"task_id": task.id, "state": "merged"}),
            )
            .await,
        );
        assert!(e.contains("no se puede pasar"), "{e}");
        let e = err_result(
            call(
                "task_update",
                json!({"task_id": task.id, "state": "fusionada"}),
            )
            .await,
        );
        assert!(e.contains("argumentos inválidos"), "{e}");

        let (_, data) = ok_result(
            call(
                "task_update",
                json!({"task_id": task.id, "state": "assigned", "assigned_bot": "dev"}),
            )
            .await,
        );
        assert_eq!(data["task"]["state"], "assigned");
        assert_eq!(data["task"]["assigned_bot_id"], dev.id.to_string());
        let ev = events.recv().await.unwrap();
        assert!(matches!(ev, Event::TaskUpdated { task: ref t } if t.state == TaskState::Assigned));

        for (state, extra) in [
            ("in_progress", json!({"branch": "feat/telegram"})),
            ("pr_open", json!({"pr_number": 7, "head_sha": "abc"})),
        ] {
            let mut args = json!({"task_id": task.id, "state": state});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            ok_result(call("task_update", args).await);
        }
        // Asignada con bot: entra como `assigned`.
        ok_result(
            call(
                "task_create",
                json!({"title": "Otra", "assigned_bot": dev.name}),
            )
            .await,
        );

        let (text, data) = ok_result(call("task_list", json!({"state": "pr_open"})).await);
        assert_eq!(data["tasks"].as_array().unwrap().len(), 1, "{text}");
        assert!(
            text.contains("PR #7") && text.contains("rama feat/telegram"),
            "{text}"
        );
        let (_, data) = ok_result(call("task_list", json!({"assigned_bot": "Dev"})).await);
        assert_eq!(data["tasks"].as_array().unwrap().len(), 2);
        assert_eq!(data["tasks"][0]["state"], "assigned");
        let (text, _) = ok_result(call("task_list", json!({"state": "merged"})).await);
        assert_eq!(text, "No hay tareas.");
    }

    #[tokio::test]
    async fn task_start_creates_worktree_and_cleans_it_on_close() {
        use crate::worktrees::tests::{Repo, git_in};
        use std::path::{Path, PathBuf};

        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        let dev = hub.test_bot("Dev", &[]);
        let repo = Repo::new();
        let mut events = hub.subscribe();
        let call = |name: &'static str, args: Value| {
            let (hub, coordi) = (hub.clone(), coordi.clone());
            async move { hub.tools.call_as(&hub, &coordi, name, args).await }
        };

        // Sin bot asignado no se empieza.
        let (_, data) = ok_result(call("task_create", json!({"title": "Sin dueño"})).await);
        let e = err_result(
            call(
                "task_start",
                json!({"task_id": data["task"]["id"], "repo_path": repo.path()}),
            )
            .await,
        );
        assert!(e.contains("no tiene bot asignado"), "{e}");

        let (_, data) = ok_result(
            call(
                "task_create",
                json!({"title": "Añadir Telegram", "assigned_bot": "Dev"}),
            )
            .await,
        );
        let id = data["task"]["id"].clone();
        let e = err_result(
            call(
                "task_start",
                json!({"task_id": id, "repo_path": "/no/existe/omabot"}),
            )
            .await,
        );
        assert!(e.contains("no existe"), "{e}");

        let (text, data) = ok_result(
            call(
                "task_start",
                json!({"task_id": id, "repo_path": repo.path(), "base": "main"}),
            )
            .await,
        );
        let task: Task = serde_json::from_value(data["task"].clone()).unwrap();
        assert_eq!(task.state, TaskState::InProgress);
        let path = PathBuf::from(task.worktree_path.clone().unwrap());
        let branch = task.branch.clone().unwrap();
        assert!(branch.starts_with("bot/") && branch.ends_with("-anadir-telegram"));
        assert!(path.join("app/main.rs").exists());
        assert_eq!(path.parent().unwrap().file_name().unwrap(), "worktrees");
        assert!(text.contains("Creado el worktree"), "{text}");
        assert_eq!(git_in(&path, &["branch", "--show-current"]), branch);

        // Idempotente.
        let (text, _) = ok_result(
            call(
                "task_start",
                json!({"task_id": id, "repo_path": repo.path()}),
            )
            .await,
        );
        assert!(text.contains("Ya existía"), "{text}");

        // El bot asignado trabaja ahí y se le dice en el prompt de sistema, con los acuerdos
        // del repositorio (su AGENTS.md) justo antes del contexto de la tarea (#153).
        assert_eq!(hub.active_task_with_worktree(dev.id).unwrap().id, task.id);
        let mut system = String::new();
        assert_eq!(
            hub.turn_workdir(&dev, None, &mut system).await,
            Some(path.clone())
        );
        assert!(
            system.contains(&branch) && system.contains("worktree"),
            "{system}"
        );
        assert!(!system.contains("# Proyecto"), "sin AGENTS.md: {system}");
        std::fs::write(path.join("AGENTS.md"), "Los tests van junto al código.\n").unwrap();
        let mut system = String::new();
        hub.turn_workdir(&dev, None, &mut system).await;
        let project = system.find("# Proyecto").expect("sección de proyecto");
        let agents = system.find("Los tests van junto al código.").unwrap();
        let task_text = system.find("Trabajas en la tarea").unwrap();
        assert!(project < agents && agents < task_text, "{system}");
        std::fs::remove_file(path.join("AGENTS.md")).unwrap();
        assert_eq!(hub.active_task_with_worktree(coordi.id), None);

        // Con trabajo sin confirmar, cancelar la tarea conserva el worktree y avisa.
        std::fs::write(path.join("nuevo.txt"), "a medias").unwrap();
        ok_result(call("task_update", json!({"task_id": id, "state": "cancelled"})).await);
        let warning = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Ok(Event::Error { message, .. }) = events.recv().await {
                    return message;
                }
            }
        })
        .await
        .expect("aviso de worktree conservado");
        assert!(
            warning.contains("Se conserva") && warning.contains("sin confirmar"),
            "{warning}"
        );
        assert!(path.exists());
        // Una tarea cerrada ya no es la activa del bot.
        assert_eq!(hub.active_task_with_worktree(dev.id), None);

        // Otra tarea sin cambios: al cerrarse, su worktree desaparece.
        let (_, data) = ok_result(
            call(
                "task_create",
                json!({"title": "Limpia", "assigned_bot": "Dev"}),
            )
            .await,
        );
        let (_, data) = ok_result(
            call(
                "task_start",
                json!({"task_id": data["task"]["id"], "repo_path": repo.path()}),
            )
            .await,
        );
        let clean = PathBuf::from(data["task"]["worktree_path"].as_str().unwrap());
        ok_result(
            call(
                "task_update",
                json!({"task_id": data["task"]["id"], "state": "cancelled"}),
            )
            .await,
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while clean.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("el worktree limpio debía borrarse");

        // Limpieza del directorio de datos del hub de pruebas.
        let data_dir: &Path = path.parent().unwrap().parent().unwrap();
        let _ = std::fs::remove_dir_all(data_dir);
    }
}
