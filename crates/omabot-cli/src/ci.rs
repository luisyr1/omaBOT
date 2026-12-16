//! Comandos no interactivos, con códigos estables para CI.

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use omabot_proto::{Event, Reply, Request, ServerMessage, ci::TeamManifest};
use serde_json::json;

use crate::{Conn, Res, find_bot, free_word, unexpected};

const DRIFT: u8 = 4;
const CONFIRMATION: u8 = 5;
const TIMEOUT: u8 = 124;
const RUN_USAGE: &str = "uso: omabot run BOT TEXTO --wait [--json] [--timeout SEGUNDOS]";
const TEAM_USAGE: &str =
    "uso: omabot team apply FICHERO [--dry-run | --check | --allow-capabilities]";

pub fn exit(result: Res<u8>) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("omabot: {error}");
            ExitCode::FAILURE
        }
    }
}

pub fn run(args: &[String]) -> Res<u8> {
    let Some((bot, args)) = args.split_first() else {
        return Err(RUN_USAGE.into());
    };
    let mut wait = false;
    let mut json = false;
    let mut seconds = 300;
    let mut words = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" => {
                words.extend(args);
                break;
            }
            "--wait" => wait = true,
            "--json" => json = true,
            "--timeout" => {
                seconds = args
                    .next()
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|seconds| *seconds > 0)
                    .ok_or("--timeout requiere un número positivo de segundos")?;
            }
            word => {
                free_word(word, "run BOT --wait")?;
                words.push(arg);
            }
        }
    }
    let text = words
        .into_iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    if !wait || bot.starts_with('-') || text.trim().is_empty() {
        return Err(RUN_USAGE.into());
    }
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(seconds))
        .ok_or("--timeout demasiado grande")?;
    let mut out = io::stdout().lock();
    match wait_for_run(bot, text, json, deadline, &mut out) {
        Ok(code) => Ok(code),
        Err(_) if Instant::now() >= deadline => {
            if json {
                line(
                    &mut out,
                    &json!({"type": "run_finished", "status": "timeout"}),
                )?;
            }
            eprintln!("omabot: se agotó el plazo de {seconds} s; no se ha cancelado el trabajo");
            Ok(TIMEOUT)
        }
        Err(error) => {
            if json {
                line(
                    &mut out,
                    &json!({"type": "run_finished", "status": "error"}),
                )?;
            }
            Err(error)
        }
    }
}

fn wait_for_run(
    bot: &str,
    text: String,
    json_output: bool,
    deadline: Instant,
    out: &mut impl Write,
) -> Res<u8> {
    let mut conn = Conn::open_until(Some(deadline))?;
    let bots = match conn.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let bot_id = find_bot(&bots, bot)?.id;
    let reply_id = match conn.request(Request::RunMessage { bot_id, text })? {
        Reply::MessageAccepted { reply_id, .. } => reply_id,
        other => return Err(unexpected(&other)),
    };
    let id = conn.next_id;
    if json_output {
        line(
            out,
            &json!({"type": "run_started", "turn_id": reply_id, "bot_id": bot_id}),
        )?;
    }
    loop {
        let ServerMessage::Reply { id: rid, reply } = conn.read()? else {
            continue;
        };
        if rid != id {
            continue;
        }
        match reply {
            Reply::RunEvent { event } => {
                if json_output {
                    line(out, &*event)?;
                } else {
                    match *event {
                        Event::MessageDone { text, .. } if !text.is_empty() => {
                            writeln!(out, "{text}").map_err(output_error)?;
                            out.flush().map_err(output_error)?;
                        }
                        Event::Error { message, .. } => eprintln!("omabot: {message}"),
                        _ => {}
                    }
                }
            }
            Reply::RunFinished { outcome } => {
                let (status, code) = if outcome.failed > 0
                    || outcome.incomplete_dispatches > 0
                    || outcome.failed_checks > 0
                {
                    ("failed", 2)
                } else if outcome.cancelled > 0 {
                    ("cancelled", 3)
                } else {
                    ("done", 0)
                };
                if json_output {
                    line(
                        out,
                        &json!({"type": "run_finished", "status": status, "turn_id": reply_id, "outcome": outcome}),
                    )?;
                } else if outcome.failed_checks > 0 {
                    eprintln!("omabot: se agotaron los reintentos de controles de desarrollo");
                } else if outcome.incomplete_dispatches > 0 {
                    eprintln!(
                        "omabot: {} intento(s) de tarea sin resultado satisfactorio",
                        outcome.incomplete_dispatches
                    );
                } else if code == 3 {
                    eprintln!("omabot: se canceló un turno de la ejecución");
                }
                return Ok(code);
            }
            Reply::Error { code, message, .. } => return Err(format!("{message} ({code:?})")),
            other => return Err(unexpected(&other)),
        }
    }
}

fn output_error(e: io::Error) -> String {
    format!("escribiendo la salida: {e}")
}

fn line(out: &mut impl Write, value: &impl serde::Serialize) -> Res<()> {
    serde_json::to_writer(&mut *out, value).map_err(|e| format!("escribiendo JSONL: {e}"))?;
    writeln!(out)
        .and_then(|()| out.flush())
        .map_err(output_error)
}

pub fn team(args: &[String]) -> Res<u8> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let ["apply", path, flags @ ..] = args.as_slice() else {
        return Err(TEAM_USAGE.into());
    };
    let (dry_run, check, allow_capabilities) = match flags {
        [] => (false, false, false),
        ["--dry-run"] => (true, false, false),
        ["--check"] => (true, true, false),
        ["--allow-capabilities"] => (false, false, true),
        _ => return Err(TEAM_USAGE.into()),
    };
    let contents = std::fs::read_to_string(path).map_err(|e| format!("leyendo «{path}»: {e}"))?;
    let team: TeamManifest =
        toml::from_str(&contents).map_err(|e| format!("TOML no válido: {e}"))?;
    let mut conn = Conn::open()?;
    match conn.request(Request::ApplyTeam {
        team,
        dry_run,
        allow_capabilities,
    })? {
        Reply::TeamPlan {
            changes,
            grants,
            applied,
        } => {
            if changes.is_empty() {
                println!("El equipo coincide con el fichero.");
                return Ok(0);
            }
            for change in changes {
                println!("{change}");
            }
            if !grants.is_empty() {
                println!("Nuevas capacidades que requieren confirmación:");
                for grant in grants {
                    println!("  {grant}");
                }
            }
            if check {
                Ok(DRIFT)
            } else if dry_run {
                Ok(0)
            } else if applied {
                println!("Equipo aplicado.");
                Ok(0)
            } else {
                eprintln!(
                    "omabot: no se aplicó ningún cambio; revisa el plan y confirma con --allow-capabilities"
                );
                Ok(CONFIRMATION)
            }
        }
        other => Err(unexpected(&other)),
    }
}
