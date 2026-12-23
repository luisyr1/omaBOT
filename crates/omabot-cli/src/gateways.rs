//! `omabot pasarela …`: las pasarelas de chat (#137), Telegram, Slack y Discord. Configura el token
//! (se lee sin eco y va al llavero del daemon), da el código de emparejamiento y enseña los
//! chats emparejados y los remitentes ignorados.

use omabot_proto::{
    GatewayChatKind, GatewayKind, GatewayState, GatewayStatus, Reply, Request, SecretString,
    display_pairing_code, now_ms, to_line,
};

use crate::secrets::read_secret;
use crate::{Conn, Res, unexpected};

pub fn cmd_gateway(args: &[String]) -> Res<()> {
    let (kind, rest) = match args.first().and_then(|a| GatewayKind::parse(a)) {
        Some(k) => (Some(k), &args[1..]),
        None => (None, args),
    };
    match (kind, rest.first().map(String::as_str)) {
        (_, None | Some("estado" | "--json")) => {
            let json = rest.iter().any(|a| a == "--json");
            cmd_status(kind, json)
        }
        (Some(k), Some("configurar")) => cmd_configure(k, &rest[1..]),
        (Some(k), Some("emparejar")) => cmd_pair(k),
        (Some(k), Some("desemparejar")) => cmd_unpair(k, &rest[1..]),
        (Some(k), Some("parte")) => cmd_brief(k, &rest[1..]),
        (Some(k), Some("quitar")) => cmd_remove(k),
        (None, Some(other)) => Err(format!(
            "pasarela desconocida: {other} (usa telegram, slack o discord)"
        )),
        (Some(_), Some(other)) => Err(format!(
            "orden desconocida: {other}; usa configurar, emparejar, estado, desemparejar, parte \
             o quitar"
        )),
    }
}

fn status_of(reply: Reply) -> Res<GatewayStatus> {
    match reply {
        Reply::Gateway { gateway } => Ok(gateway),
        other => Err(unexpected(&other)),
    }
}

pub(crate) fn ago(ms: i64) -> String {
    let s = ((now_ms() - ms) / 1000).max(0);
    match s {
        0..=59 => "hace un momento".into(),
        60..=3599 => format!("hace {} min", s / 60),
        3600..=86_399 => format!("hace {} h", s / 3600),
        86_400..=172_799 => "hace 1 día".into(),
        _ => format!("hace {} días", s / 86_400),
    }
}

fn state_text(s: &GatewayStatus) -> String {
    let base = match s.state {
        GatewayState::Off if !s.configured => "sin configurar".to_owned(),
        GatewayState::Off => "apagada".to_owned(),
        GatewayState::Connecting => "conectando".to_owned(),
        GatewayState::Connected => "conectada".to_owned(),
        GatewayState::Error => "parada por un error".to_owned(),
    };
    match &s.detail {
        Some(d) => format!("{base} ({d})"),
        None => base,
    }
}

/// Texto del estado de una pasarela (para la CLI).
pub fn describe(s: &GatewayStatus) -> String {
    let mut out = format!("{}: {}", s.kind.label(), state_text(s));
    if let Some(a) = &s.account {
        out.push_str(&format!(" · bot {a}"));
    }
    out.push_str(if s.dm_only {
        " · solo chats privados"
    } else {
        " · admite grupos"
    });
    if !s.dm_only && s.kind != GatewayKind::Telegram {
        out.push_str(if s.mentions_only {
            " · solo menciones en salas"
        } else {
            " · todos los mensajes del usuario emparejado"
        });
    }
    if s.delivery_paused_since_ms.is_some() {
        out.push_str("\n  Envíos en pausa por fallos seguidos");
    }
    if let Some(exp) = s.pairing_expires_at_ms {
        let min = ((exp - now_ms()) / 60_000).max(0);
        out.push_str(&format!(
            "\n  Código de emparejamiento pendiente ({min} min)"
        ));
    }
    if s.chats.is_empty() {
        if s.configured {
            out.push_str(&format!(
                "\n  Ningún chat emparejado: omabot pasarela {} emparejar",
                s.kind.as_str()
            ));
        }
    } else {
        out.push_str("\n  Chats emparejados:");
        for c in &s.chats {
            let kind = match c.kind {
                GatewayChatKind::Direct => "privado",
                GatewayChatKind::Group => "grupo",
            };
            out.push_str(&format!("\n    {}  {} ({kind})", c.chat_id, c.name));
            if c.brief {
                out.push_str(" · parte diario");
            }
            if let Some(seen) = c.last_seen_ms {
                out.push_str(&format!(" · {}", ago(seen)));
            }
        }
    }
    if !s.rejected.is_empty() {
        out.push_str("\n  Remitentes ignorados:");
        for r in &s.rejected {
            let who = if r.name.is_empty() {
                r.sender_id.clone()
            } else {
                format!("{} ({})", r.name, r.sender_id)
            };
            out.push_str(&format!(
                "\n    {who}: {} · {} {} · {}",
                r.reason,
                r.count,
                if r.count == 1 { "vez" } else { "veces" },
                ago(r.last_at_ms)
            ));
        }
    }
    out
}

fn cmd_status(kind: Option<GatewayKind>, json: bool) -> Res<()> {
    let mut c = Conn::open()?;
    let reply = c.request(Request::GatewayStatus)?;
    let Reply::Gateways { gateways } = &reply else {
        return Err(unexpected(&reply));
    };
    let list: Vec<&GatewayStatus> = gateways
        .iter()
        .filter(|g| kind.is_none_or(|k| g.kind == k))
        .collect();
    if json {
        for g in list {
            print!("{}", to_line(g));
        }
        return Ok(());
    }
    for g in list {
        println!("{}", describe(g));
    }
    Ok(())
}

fn cmd_configure(kind: GatewayKind, args: &[String]) -> Res<()> {
    let (mut ask_token, mut enabled, mut dm_only) = (false, None, None);
    let mut mentions_only = None;
    for a in args {
        match a.as_str() {
            "--token" => ask_token = true,
            "--on" => enabled = Some(true),
            "--off" => enabled = Some(false),
            "--solo-privados" => dm_only = Some(true),
            "--grupos" => dm_only = Some(false),
            "--menciones" => mentions_only = Some(true),
            "--todos" => mentions_only = Some(false),
            _ => return Err(
                "opción desconocida; para introducir credenciales usa --token y escríbelas cuando se pidan".into()
            ),
        }
    }
    if args.is_empty() {
        ask_token = true;
        enabled = Some(true);
    }
    let token = if ask_token {
        let prompt = match kind {
            GatewayKind::Telegram => "Token del bot de Telegram (de @BotFather, no se muestra): ",
            GatewayKind::Slack => "Token del bot de Slack (xoxb, no se muestra): ",
            GatewayKind::Discord => "Token del bot de Discord (no se muestra): ",
        };
        let t = read_secret(prompt)?;
        if t.trim().is_empty() {
            return Err("no has escrito nada: no se guarda".into());
        }
        let value = if kind == GatewayKind::Slack {
            let app = read_secret("Token de aplicación de Slack (xapp, no se muestra): ")?;
            format!("{} {}", t.trim(), app.trim())
        } else {
            t.trim().to_owned()
        };
        Some(SecretString::new(value))
    } else {
        None
    };
    let mut c = Conn::open()?;
    let s = status_of(c.request(Request::GatewayConfigure {
        gateway: kind,
        token,
        enabled,
        dm_only,
        mentions_only,
    })?)?;
    println!("{}", describe(&s));
    if s.enabled && s.chats.is_empty() {
        println!(
            "\nAhora empareja tu chat: omabot pasarela {} emparejar",
            kind.as_str()
        );
    }
    Ok(())
}

fn cmd_pair(kind: GatewayKind) -> Res<()> {
    let mut c = Conn::open()?;
    let reply = c.request(Request::GatewayPair { gateway: kind })?;
    let Reply::GatewayPairing {
        code,
        expires_at_ms,
        ..
    } = reply
    else {
        return Err(unexpected(&reply));
    };
    let min = ((expires_at_ms - now_ms()) / 60_000).max(1);
    let shown = display_pairing_code(&code);
    println!("Código: {shown}  (vale {min} min)");
    if kind != GatewayKind::Telegram {
        println!(
            "Manda {shown} a tu bot en un chat privado. Si emparejas una sala, menciónalo junto al código y usa una sala de confianza."
        );
        return Ok(());
    }
    println!(
        "\nAbre tu bot en {} desde el chat privado y mándale:\n\n  /start {shown}\n\nSolo ese chat \
         (y solo tú en él) podrá hablar con omaBOT. Cinco códigos equivocados anulan este.",
        kind.label()
    );
    Ok(())
}

fn cmd_unpair(kind: GatewayKind, args: &[String]) -> Res<()> {
    let [chat] = args else {
        return Err(format!(
            "uso: omabot pasarela {} desemparejar CHAT",
            kind.as_str()
        ));
    };
    let mut c = Conn::open()?;
    let s = status_of(c.request(Request::GatewayUnpair {
        gateway: kind,
        chat_id: chat.clone(),
    })?)?;
    println!("Chat {chat} desemparejado.\n\n{}", describe(&s));
    Ok(())
}

fn cmd_brief(kind: GatewayKind, args: &[String]) -> Res<()> {
    let usage = || format!("uso: omabot pasarela {} parte CHAT si|no", kind.as_str());
    let [chat, on] = args else {
        return Err(usage());
    };
    let brief = match on.as_str() {
        "si" | "sí" | "on" => true,
        "no" | "off" => false,
        _ => return Err(usage()),
    };
    let mut c = Conn::open()?;
    let s = status_of(c.request(Request::GatewayUpdateChat {
        gateway: kind,
        chat_id: chat.clone(),
        brief: Some(brief),
    })?)?;
    println!("{}", describe(&s));
    Ok(())
}

fn cmd_remove(kind: GatewayKind) -> Res<()> {
    let mut c = Conn::open()?;
    status_of(c.request(Request::GatewayRemove { gateway: kind })?)?;
    println!(
        "Pasarela de {} quitada: token borrado del llavero y chats olvidados.",
        kind.label()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{GatewayChat, GatewayRejection};

    #[test]
    fn status_lists_chats_and_ignored_senders_without_secrets() {
        let mut s = GatewayStatus::off(GatewayKind::Telegram);
        assert_eq!(
            describe(&s),
            "Telegram: sin configurar · solo chats privados"
        );
        s.configured = true;
        s.enabled = true;
        s.state = GatewayState::Connected;
        s.account = Some("@omabot_pruebas_bot".into());
        s.chats.push(GatewayChat {
            chat_id: "4242".into(),
            user_id: "4242".into(),
            name: "Persona".into(),
            kind: GatewayChatKind::Direct,
            paired_at_ms: 0,
            bot_id: None,
            brief: true,
            last_seen_ms: None,
        });
        s.rejected.push(GatewayRejection {
            sender_id: "777".into(),
            name: String::new(),
            chat_kind: GatewayChatKind::Direct,
            reason: "chat sin emparejar".into(),
            count: 2,
            first_at_ms: 0,
            last_at_ms: now_ms(),
        });
        let text = describe(&s);
        assert!(
            text.contains("conectada · bot @omabot_pruebas_bot"),
            "{text}"
        );
        assert!(
            text.contains("4242  Persona (privado) · parte diario"),
            "{text}"
        );
        assert!(text.contains("777: chat sin emparejar · 2 veces"), "{text}");
    }
}
