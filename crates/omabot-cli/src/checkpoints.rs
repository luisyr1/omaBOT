//! Lista puntos de control y confirma la restauración de un worktree.
use std::io::{self, Write};

use omabot_proto::{CheckpointKind, Reply, Request};

use crate::{Conn, Res, find_task, unexpected};

pub fn run(args: &[String]) -> Res<()> {
    let (task_ref, action) = args
        .split_first()
        .ok_or("Uso: omabot puntos TAREA [deshacer PUNTO]")?;
    let mut conn = Conn::open()?;
    let tasks = match conn.request(Request::ListTasks {
        state: None,
        bot_id: None,
    })? {
        Reply::Tasks { tasks } => tasks,
        other => return Err(unexpected(&other)),
    };
    let task_id = find_task(&tasks, task_ref)?.id;
    let points = match conn.request(Request::ListCheckpoints { task_id })? {
        Reply::Checkpoints { checkpoints } => checkpoints,
        other => return Err(unexpected(&other)),
    };
    let [verb, reference] = action else {
        if !action.is_empty() {
            return Err("Uso: omabot puntos TAREA [deshacer PUNTO]".into());
        }
        if points.is_empty() {
            println!("No hay puntos de control.");
        }
        for p in points {
            let when = crate::routines::relative(p.created_at_ms, omabot_proto::now_ms());
            let method = match p.kind {
                CheckpointKind::Btrfs => "btrfs",
                CheckpointKind::Git => "Git",
            };
            println!("{}  {when}  {method}", p.id);
        }
        return Ok(());
    };
    if verb != "deshacer" {
        return Err("Uso: omabot puntos TAREA [deshacer PUNTO]".into());
    }
    let id = if reference == "ultimo" || reference == "último" {
        points.first().map(|p| p.id)
    } else {
        points
            .iter()
            .find(|p| p.id.to_string() == *reference)
            .map(|p| p.id)
    }
    .ok_or("no existe ese punto de control")?;
    let (token, diff, truncated) = match conn.request(Request::PreviewCheckpoint {
        task_id,
        checkpoint_id: id,
    })? {
        Reply::CheckpointPreview {
            token,
            diff,
            truncated,
        } => (token, diff, truncated),
        other => return Err(unexpected(&other)),
    };
    println!("Cambios al restaurar {id}:\n{diff}");
    if diff.is_empty() {
        println!("Sin diferencias de Git visibles. Pueden cambiar metadatos o directorios vacíos.");
    }
    if truncated {
        println!("La vista previa se ha recortado.");
    }
    print!("Se reemplazará el contenido del worktree. Escribe «sí» para confirmar: ");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if answer.trim() != "sí" {
        println!("Restauración cancelada.");
        return Ok(());
    }
    match conn.request(Request::RestoreCheckpoint {
        task_id,
        checkpoint_id: id,
        token,
    })? {
        Reply::CheckpointRestored { .. } => println!("Worktree restaurado."),
        other => return Err(unexpected(&other)),
    }
    Ok(())
}
