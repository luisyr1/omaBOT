//! `omabot respaldo BOT …`: los motores de respaldo de un bot (#40).

use omabot_proto::{BotId, FallbackConfig, Reply, Request, to_line};

use crate::{Conn, Res, bot_by_ref, unexpected};

const USO: &str = "uso: omabot respaldo BOT [--json] | omabot respaldo BOT [MOTOR[:MODELO]…] \
                   [--esperar | --cambiar] | omabot respaldo BOT --ninguno";
const AYUDA: &str = "uso: omabot respaldo BOT [--json] | omabot respaldo BOT MOTOR[:MODELO][,…] [--esperar|--cambiar] | omabot respaldo BOT --ninguno\nConsulta o configura motores de respaldo. --esperar espera al reinicio ante límites; --cambiar cambia de motor. --ninguno quita la lista.";

#[derive(Debug)]
struct Options {
    reference: String,
    json: bool,
    none: bool,
    wait: Option<bool>,
    engines: Vec<String>,
}

fn parse(args: &[String]) -> Res<Options> {
    let Some((reference, rest)) = args.split_first() else {
        return Err(format!("falta el bot. {USO}"));
    };
    if !valid(reference) || reference.starts_with('-') {
        return Err(format!("referencia de bot no válida. {USO}"));
    }
    let (mut json, mut none, mut wait) = (false, false, None);
    let mut engines = Vec::new();
    for arg in rest {
        match arg.as_str() {
            "--json" if !json => json = true,
            "--ninguno" | "--none" if !none => none = true,
            "--esperar" if wait.is_none() => wait = Some(true),
            "--cambiar" if wait.is_none() => wait = Some(false),
            other if other.starts_with('-') => {
                return Err(format!("opciones de respaldo no válidas. {USO}"));
            }
            other if !valid(other) => return Err(format!("motor de respaldo no válido. {USO}")),
            other => {
                let values: Vec<_> = other.split(',').map(str::trim).collect();
                if values.iter().any(|v| !valid(v)) {
                    return Err(format!("motor de respaldo no válido. {USO}"));
                }
                engines.extend(values.into_iter().map(str::to_owned));
            }
        }
    }
    if none && (!engines.is_empty() || wait.is_some()) {
        return Err(format!("opciones de respaldo incompatibles. {USO}"));
    }
    Ok(Options {
        reference: reference.clone(),
        json,
        none,
        wait,
        engines,
    })
}

fn valid(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

pub fn cmd_fallback(args: &[String]) -> Res<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{AYUDA}");
        return Ok(());
    }
    let Options {
        reference,
        json,
        none,
        wait,
        engines,
    } = parse(args)?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &reference)?;
    let mut current = get(&mut c, bot.id)?;
    let change = none || wait.is_some() || !engines.is_empty();
    if change {
        if none {
            current.engines.clear();
        } else if !engines.is_empty() {
            current.engines = engines;
        }
        if let Some(w) = wait {
            current.wait_for_reset = w;
        }
        current = set(&mut c, bot.id, current)?;
    }
    if json {
        print!("{}", to_line(&current));
        return Ok(());
    }
    print!("{}", render(&bot.name, &current));
    Ok(())
}

fn get(c: &mut Conn, bot_id: BotId) -> Res<FallbackConfig> {
    match c.request(Request::GetFallback { bot_id })? {
        Reply::Fallback { fallback, .. } => Ok(fallback),
        other => Err(unexpected(&other)),
    }
}

fn set(c: &mut Conn, bot_id: BotId, fallback: FallbackConfig) -> Res<FallbackConfig> {
    match c.request(Request::SetFallback { bot_id, fallback })? {
        Reply::Fallback { fallback, .. } => Ok(fallback),
        other => Err(unexpected(&other)),
    }
}

fn render(name: &str, f: &FallbackConfig) -> String {
    if f.engines.is_empty() {
        return format!(
            "{name} no tiene motores de respaldo: ante un límite de uso espera al reinicio.\n"
        );
    }
    let mut out = format!("Motores de respaldo de {name}, en orden:\n");
    for (i, e) in f.engines.iter().enumerate() {
        out.push_str(&format!("  {}. {e}\n", i + 1));
    }
    out.push_str(if f.quota_only {
        "Solo ante cuota agotada, un único intento sin repetir acciones.\n"
    } else if f.wait_for_reset {
        "Ante un límite de uso espera al reinicio; cambia de motor si falla la cuenta (cuota, \
         credenciales o facturación).\n"
    } else {
        "Cambia de motor ante un límite de uso o si falla la cuenta (cuota, credenciales o \
         facturación).\n"
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_says_what_happens_on_a_limit() {
        assert!(render("Pixel", &FallbackConfig::default()).contains("no tiene motores"));
        let f = FallbackConfig {
            engines: vec!["codex".into(), "ollama:qwen3".into()],
            wait_for_reset: true,
            quota_only: false,
        };
        let text = render("Pixel", &f);
        assert!(
            text.contains("1. codex") && text.contains("2. ollama:qwen3"),
            "{text}"
        );
        assert!(text.contains("espera al reinicio"), "{text}");
    }

    #[test]
    fn validates_conflicts_empty_values_and_controls() {
        for args in [
            vec!["bot", "--ninguno", "claude"],
            vec!["bot", "--esperar", "--cambiar"],
            vec!["bot", ",,"],
            vec!["\u{1b}[31mbot", "codex"],
            vec!["bot", "  "],
            vec![" ", "codex"],
        ] {
            let err = parse(&args.into_iter().map(str::to_owned).collect::<Vec<_>>()).unwrap_err();
            assert!(!err.contains('\u{1b}'));
        }
    }

    #[test]
    fn parses_valid_fallback_options() {
        let parsed = parse(&["bot".into(), "claude,codex".into(), "--esperar".into()]).unwrap();
        assert_eq!(parsed.engines, ["claude", "codex"]);
    }
}
