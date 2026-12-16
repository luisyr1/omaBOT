//! `omabot inyeccion BOT …`: el modo del escáner de inyección de un bot (#71).

use omabot_proto::{InjectionMode, Reply, Request, to_line};

use crate::{Conn, Res, bot_by_ref, unexpected};

const USO: &str = "uso: omabot inyeccion BOT [--json] | omabot inyeccion BOT avisar|bloquear";

pub fn cmd_injection(args: &[String]) -> Res<()> {
    let Some((reference, rest)) = args.split_first() else {
        return Err(format!("falta el bot. {USO}"));
    };
    if reference.starts_with('-') {
        return Err(format!("falta el bot antes de «{reference}». {USO}"));
    }
    let mut json = false;
    let mut mode = None;
    for a in rest {
        match a.as_str() {
            "--json" => json = true,
            "avisar" | "aviso" | "warn" => mode = Some(InjectionMode::Warn),
            "bloquear" | "bloqueo" | "block" => mode = Some(InjectionMode::Block),
            other => return Err(format!("sobra «{other}». {USO}")),
        }
    }
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, reference)?;
    let req = match mode {
        Some(mode) => Request::SetInjectionMode {
            bot_id: bot.id,
            mode,
        },
        None => Request::GetInjectionMode { bot_id: bot.id },
    };
    let mode = match c.request(req)? {
        Reply::InjectionMode { mode, .. } => mode,
        other => return Err(unexpected(&other)),
    };
    if json {
        print!(
            "{}",
            to_line(&serde_json::json!({ "bot_id": bot.id, "mode": mode }))
        );
        return Ok(());
    }
    println!("{}", render(&bot.name, mode));
    Ok(())
}

fn render(name: &str, mode: InjectionMode) -> String {
    match mode {
        InjectionMode::Warn => format!(
            "{name}: avisar. El contenido externo que parece una inyección le llega cercado como \
             dato, con un aviso delante, y queda en la línea de tiempo."
        ),
        InjectionMode::Block => format!(
            "{name}: bloquear. Lo que el escáner ve con confianza alta no le llega (queda en la \
             línea de tiempo); lo dudoso, con aviso."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_explains_each_mode() {
        assert!(render("Pixel", InjectionMode::Warn).contains("avisar"));
        assert!(render("Pixel", InjectionMode::Block).contains("no le llega"));
    }
}
