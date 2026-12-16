//! Alta y consulta del modo objetivo desde el mismo socket que el tablero.

use omabot_proto::{GoalSpec, Reply, Request, to_line};

use crate::{Conn, Res, find_task, unexpected};

pub fn cmd_goal(args: &[String]) -> Res<()> {
    let Some((reference, rest)) = args.split_first() else {
        return Err("uso: omabot objetivo TAREA [--json | iniciar OBJETIVO CRITERIOS ITERACIONES SEGUNDOS COSTE_MICROS]".into());
    };
    let mut c = Conn::open()?;
    let tasks = match c.request(Request::ListTasks {
        state: None,
        bot_id: None,
    })? {
        Reply::Tasks { tasks } => tasks,
        other => return Err(unexpected(&other)),
    };
    let task_id = find_task(&tasks, reference)?.id;
    let (request, json) = match rest {
        [] => (Request::GetTaskGoal { task_id }, false),
        [flag] if flag == "--json" => (Request::GetTaskGoal { task_id }, true),
        [start, objective, criteria, iterations, seconds, micros] if start == "iniciar" => (
            Request::StartTaskGoal {
                task_id,
                spec: GoalSpec {
                    objective: objective.clone(),
                    criteria: criteria.clone(),
                    max_iterations: iterations.parse().map_err(|_| "iteraciones no válidas")?,
                    timeout_s: seconds.parse().map_err(|_| "segundos no válidos")?,
                    max_cost_micros: micros.parse().map_err(|_| "coste no válido")?,
                },
            },
            false,
        ),
        _ => return Err("uso: omabot objetivo TAREA [--json | iniciar OBJETIVO CRITERIOS ITERACIONES SEGUNDOS COSTE_MICROS]".into()),
    };
    let goal = match c.request(request)? {
        Reply::TaskGoal { goal } => goal,
        other => return Err(unexpected(&other)),
    };
    if json {
        print!("{}", to_line(&goal));
    } else if let Some(g) = goal {
        println!(
            "{} · {}/{} iteraciones · {} de {} · plazo {} s",
            g.state.label(),
            g.iteration,
            g.spec.max_iterations,
            usd(g.cost_micros),
            usd(g.spec.max_cost_micros),
            g.spec.timeout_s
        );
        println!(
            "Objetivo — {}\nCriterios — {}\n{}",
            g.spec.objective, g.spec.criteria, g.reason
        );
        if let (Some(done), Some(reason)) = (g.verdict, g.verdict_reason) {
            println!(
                "Último veredicto — {}. {reason}",
                if done { "hecho" } else { "no hecho" }
            );
        }
    } else {
        println!("La tarea no tiene objetivo.");
    }
    Ok(())
}

fn usd(micros: u64) -> String {
    format!("{},{:06} USD", micros / 1_000_000, micros % 1_000_000)
}
