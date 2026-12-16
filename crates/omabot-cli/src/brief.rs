//! `omabot parte …`: el parte diario (#356).

use omabot_proto::{BriefConfig, Reply, Request, to_line};

use crate::{Conn, Res, unexpected};

pub fn cmd_brief(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("config") => cmd_config(&args[1..]),
        _ => cmd_show(args),
    }
}

fn config_line(c: &BriefConfig) -> String {
    format!(
        "Parte diario {}: {}",
        if c.enabled { "encendido" } else { "apagado" },
        c.describe()
    )
}

fn cmd_show(args: &[String]) -> Res<()> {
    let (mut now, mut json) = (false, false);
    for a in args {
        match a.as_str() {
            "--ahora" => now = true,
            "--json" => json = true,
            other => return Err(format!("opción desconocida: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let req = if now {
        Request::RunBrief
    } else {
        Request::GetBrief
    };
    let reply = c.request(req)?;
    let Reply::Brief {
        brief,
        text,
        config,
    } = &reply
    else {
        return Err(unexpected(&reply));
    };
    if json {
        print!("{}", to_line(&reply));
        return Ok(());
    }
    println!("{}", config_line(config));
    match (brief, text) {
        (Some(_), Some(text)) => println!("\n{text}"),
        (Some(b), None) => println!("\nEl parte del {} ya no tiene mensaje.", b.day),
        _ => println!("\nAún no hay ningún parte (omabot parte --ahora lo hace ya)."),
    }
    Ok(())
}

/// Aplica las opciones de `omabot parte config` sobre la configuración actual.
pub fn apply_config(args: &[String], mut c: BriefConfig) -> Res<BriefConfig> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |flag: &str| -> Res<String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("falta el valor de {flag}"))
        };
        match a.as_str() {
            "--on" => c.enabled = true,
            "--off" => c.enabled = false,
            "--hora" => c.at = val(a)?,
            "--zona" => c.tz = Some(val(a)?),
            "--zona-sistema" => c.tz = None,
            "--comentario" => c.comment = true,
            "--sin-comentario" => c.comment = false,
            other => return Err(format!("opción desconocida: {other}")),
        }
    }
    Ok(c)
}

fn cmd_config(args: &[String]) -> Res<()> {
    let mut c = Conn::open()?;
    let current = match c.request(Request::GetBrief)? {
        Reply::Brief { config, .. } => config,
        other => return Err(unexpected(&other)),
    };
    let config = apply_config(args, current)?;
    match c.request(Request::SetBriefConfig { config })? {
        Reply::Brief { config, .. } => println!("{}", config_line(&config)),
        other => return Err(unexpected(&other)),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn config_flags_change_only_what_they_say() {
        let base = BriefConfig::default();
        let c = apply_config(
            &args("--hora 09:15 --zona Europe/Madrid --comentario"),
            base.clone(),
        )
        .unwrap();
        assert_eq!(c.at, "09:15");
        assert_eq!(c.tz.as_deref(), Some("Europe/Madrid"));
        assert!(c.comment && c.enabled);
        let c = apply_config(&args("--off --zona-sistema --sin-comentario"), c).unwrap();
        assert!(!c.enabled && !c.comment && c.tz.is_none());
        assert_eq!(c.at, "09:15");
        assert!(apply_config(&args("--hora"), base.clone()).is_err());
        assert!(apply_config(&args("--cada 5"), base).is_err());
        assert!(config_line(&BriefConfig::default()).contains("a las 08:30"));
    }
}
