//! `omabot terminal BOT [--canal CANAL]`: abre la sesión del motor de un bot en esta terminal
//! y se la devuelve a omaBOT al salir (#313).
//!
//! Pide `session_handoff`, lanza la orden que devuelve el daemon en su directorio, con el token
//! de herramientas en el entorno (`$OMABOT_TOOL_TOKEN`, nunca en la línea de órdenes) y, cuando
//! termina, pide `session_return` con una conexión nueva (el daemon pudo reiniciarse mientras
//! tanto). Mientras corre la orden, este proceso ignora Ctrl+C, Ctrl+\ y el cierre de la
//! ventana: así la sesión se devuelve aunque la persona salga a las bravas.

use std::io::Write;
use std::process::Command;

use omabot_proto::{ENV_TOOL_TOKEN, Reply, Request, SessionHandoff, SessionReturn};

use crate::{Conn, Res, find_bot, unexpected};

#[derive(Debug, Default, PartialEq)]
struct Args {
    bot: String,
    channel: Option<String>,
    minutes: Option<u32>,
    task: Option<omabot_proto::TaskId>,
    /// Solo devolver la sesión (p. ej. si la terminal se cerró sin hacerlo).
    give_back: bool,
    /// Esperar Intro antes de salir si algo falla (para la ventana que abre la app).
    wait_on_error: bool,
}

fn parse(args: &[String]) -> Res<Args> {
    let mut a = Args::default();
    let mut it = args.iter();
    let mut bot: Vec<&str> = Vec::new();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-c" | "--canal" | "--channel" => {
                a.channel = Some(it.next().ok_or("falta el canal tras --canal")?.clone());
            }
            "--minutos" => {
                let m = it.next().ok_or("falta el número tras --minutos")?;
                a.minutes = Some(
                    m.parse::<u32>()
                        .ok()
                        .filter(|m| *m > 0)
                        .ok_or_else(|| format!("--minutos espera un número positivo: {m}"))?,
                );
            }
            "--tarea" => {
                a.task = Some(
                    it.next()
                        .ok_or("falta el id tras --tarea")?
                        .parse()
                        .map_err(|_| "id de tarea inválido")?,
                );
            }
            "--devolver" => a.give_back = true,
            "--esperar" => a.wait_on_error = true,
            other if other.starts_with('-') => {
                return Err(format!("argumento desconocido: {other}"));
            }
            other => bot.push(other),
        }
    }
    a.bot = bot.join(" ");
    if a.bot.trim().is_empty() {
        return Err("uso: omabot terminal BOT [--canal CANAL] [--minutos N] [--devolver]".into());
    }
    Ok(a)
}

pub fn cmd_terminal(args: &[String]) -> Res<()> {
    let a = parse(args)?;
    let result = run(&a);
    if result.is_err() && a.wait_on_error {
        if let Err(e) = &result {
            eprintln!("omabot: {e}");
        }
        eprint!("Pulsa Intro para cerrar.");
        let _ = std::io::stderr().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
        // El error ya se ha enseñado.
        std::process::exit(1);
    }
    result
}

fn run(a: &Args) -> Res<()> {
    let mut c = Conn::open()?;
    let bots = match c.request(Request::ListBots)? {
        Reply::Bots { bots } => bots,
        other => return Err(unexpected(&other)),
    };
    let bot = find_bot(&bots, &a.bot)?.clone();
    let channel = a
        .channel
        .as_deref()
        .map(|name| crate::resolve_cli_channel(&mut c, name))
        .transpose()?;
    if a.give_back {
        let returned = give_back(&mut c, bot.id, channel)?;
        say(&returned_text(&bot.name, &returned));
        return Ok(());
    }
    let request = match a.task {
        Some(task_id) => Request::TaskSessionHandoff {
            task_id,
            bot_id: bot.id,
            channel: channel.clone(),
            minutes: a.minutes,
        },
        None => Request::SessionHandoff {
            bot_id: bot.id,
            channel: channel.clone(),
            minutes: a.minutes,
        },
    };
    let handoff = match c.request(request)? {
        Reply::SessionHandoff { handoff } => handoff,
        other => return Err(unexpected(&other)),
    };
    drop(c);
    say(&format!(
        "Sesión de {} ({}{}) en {}.\nAl salir, omaBOT la recupera (si no, caduca en {} min).\n",
        bot.name,
        handoff.engine,
        if handoff.resumed {
            format!(", {}", handoff.session_id)
        } else {
            ", nueva".into()
        },
        handoff.cwd,
        (handoff.expires_at_ms - handoff.started_at_ms) / 60_000,
    ));
    let launched = launch(&handoff);
    // Se devuelve pase lo que pase con la orden.
    let back = Conn::open().and_then(|mut c| give_back(&mut c, bot.id, channel));
    let status = launched?;
    match back {
        Ok(returned) => say(&returned_text(&bot.name, &returned)),
        Err(e) if e.ends_with("(NotFound)") => {
            say("omaBOT ya había recuperado la sesión (caducó mientras tanto).");
        }
        Err(e) => {
            return Err(format!(
                "no se pudo devolver la sesión: {e}\n  vuelve a intentarlo con \
                 `omabot terminal --devolver {}`; si no, caduca sola",
                bot.name
            ));
        }
    }
    if !status.success() {
        say(&format!("(la orden terminó con {status})"));
    }
    Ok(())
}

fn give_back(
    c: &mut Conn,
    bot_id: omabot_proto::BotId,
    channel: Option<String>,
) -> Res<SessionReturn> {
    match c.request(Request::SessionReturn { bot_id, channel })? {
        Reply::SessionReturned { returned } => Ok(returned),
        other => Err(unexpected(&other)),
    }
}

/// Escribe sin fallar si la terminal ya no está (la ventana se cerró).
fn say(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn returned_text(bot: &str, r: &SessionReturn) -> String {
    let mut s = format!("Sesión devuelta a {bot} ({} min).", r.duration_ms / 60_000);
    if r.session_changed {
        s.push_str(" Sigue en la sesión que has dejado abierta.");
    }
    if r.queued > 0 {
        s.push_str(&format!(" Atiende ahora {} mensaje(s) en cola.", r.queued));
    }
    s
}

/// Ignora una señal mientras vive y la restaura al soltarse.
struct IgnoreSignals(Vec<(libc::c_int, libc::sighandler_t)>);

impl IgnoreSignals {
    fn new(signals: &[libc::c_int]) -> Self {
        // SAFETY: `signal` con `SIG_IGN` no ejecuta código nuestro; se restaura al soltar.
        Self(
            signals
                .iter()
                .map(|&s| (s, unsafe { libc::signal(s, libc::SIG_IGN) }))
                .collect(),
        )
    }
}

impl Drop for IgnoreSignals {
    fn drop(&mut self) {
        for &(s, old) in &self.0 {
            // SAFETY: vuelve a poner el manejador que había.
            unsafe {
                libc::signal(s, old);
            }
        }
    }
}

/// Lanza la orden en primer plano y espera a que termine.
fn launch(h: &SessionHandoff) -> Res<std::process::ExitStatus> {
    let (program, args) = h
        .argv
        .split_first()
        .ok_or("el daemon no devolvió ninguna orden")?;
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(&h.cwd);
    if let Some(token) = &h.tool_token {
        cmd.env(ENV_TOOL_TOKEN, token.expose());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("no se pudo lanzar {program}: {e}"))?;
    // Después de lanzarla: la orden hereda las señales normales.
    let _ignore = IgnoreSignals::new(&[libc::SIGINT, libc::SIGQUIT, libc::SIGHUP]);
    child
        .wait()
        .map_err(|e| format!("esperando a {program}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_options() {
        assert_eq!(
            parse(&v(&["Pixel", "--canal", "general", "--minutos", "30"])).unwrap(),
            Args {
                bot: "Pixel".into(),
                channel: Some("general".into()),
                minutes: Some(30),
                ..Default::default()
            }
        );
        let a = parse(&v(&["--devolver", "Pixel", "--esperar"])).unwrap();
        assert!(a.give_back && a.wait_on_error);
        assert!(parse(&v(&[])).is_err());
        assert!(parse(&v(&["Pixel", "--minutos", "0"])).is_err());
        assert!(parse(&v(&["Pixel", "--raro"])).is_err());
    }
}
