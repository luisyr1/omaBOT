//! `omabot bandeja`: lo que te necesita en todos los bots y canales, y los no leídos (#83).

use std::collections::HashMap;
use std::io::Write;

use omabot_proto::{
    AttentionItem, AttentionKind, BotId, ChannelId, ChannelUnread, Reply, Request, SnoozeKind,
    Urgency, to_line,
};

use crate::{Conn, Res, unexpected};

const HELP: &str = "omabot bandeja — gestiona lo que te necesita\n\
Uso: omabot bandeja [--json]\n\
     omabot bandeja descartar ID\n\
     omabot bandeja limpiar\n\
     omabot bandeja posponer CANAL [MINUTOS]\n\
     omabot bandeja archivar CANAL\n\
     omabot bandeja despertar CANAL\n\
     omabot bandeja leido CANAL\n\
Ejemplos:\n\
  omabot bandeja\n\
  omabot bandeja posponer general 30\n\
  omabot bandeja archivar general\n\
  omabot bandeja despertar general\n\
  omabot bandeja leido general\n\
  omabot bandeja descartar task_failed:ID:GENERACIÓN:INTENTO\n\
  omabot bandeja limpiar\n\
Usa -h o --help tras bandeja o cualquier subcomando para ver esta ayuda.";

#[derive(Debug, PartialEq, Eq)]
enum Action<'a> {
    List {
        json: bool,
    },
    Snooze {
        channel: &'a str,
        minutes: Option<i64>,
        archive: bool,
    },
    Wake {
        channel: &'a str,
    },
    MarkRead {
        channel: &'a str,
    },
    Dismiss {
        key: &'a str,
    },
    Clear,
    Help,
}

fn parse(args: &[String]) -> Result<Action<'_>, &'static str> {
    let Some((verb, rest)) = args.split_first() else {
        return Ok(Action::List { json: false });
    };
    if matches!(verb.as_str(), "-h" | "--help") {
        return if rest.is_empty() {
            Ok(Action::Help)
        } else {
            Err("uso inválido; consulta omabot bandeja --help")
        };
    }
    if verb == "limpiar" {
        return if rest.is_empty() {
            Ok(Action::Clear)
        } else {
            Err("uso inválido; consulta omabot bandeja --help")
        };
    }
    if verb == "descartar" {
        return match rest {
            [key] if !key.is_empty() => Ok(Action::Dismiss { key }),
            _ => Err("indica el ID exacto del aviso; consulta omabot bandeja --help"),
        };
    }
    let (subcommand, params) = match verb.as_str() {
        "posponer" | "snooze" => (Some((false, 0)), rest),
        "archivar" | "archive" => (Some((true, 0)), rest),
        "despertar" | "wake" => (Some((false, 1)), rest),
        "leido" | "leído" | "read" => (Some((false, 2)), rest),
        _ => (None, args),
    };
    if let Some((archive, kind)) = subcommand {
        if params.iter().any(|a| a == "-h" || a == "--help") {
            return if params.len() == 1 {
                Ok(Action::Help)
            } else {
                Err("uso inválido; consulta omabot bandeja --help")
            };
        }
        let channel = params
            .first()
            .map(String::as_str)
            .filter(|s| !s.is_empty() && !s.starts_with('-'))
            .ok_or("canal no válido; indica un canal, por ejemplo general")?;
        return match kind {
            0 => match params {
                [_] if archive => Ok(Action::Snooze {
                    channel,
                    minutes: None,
                    archive,
                }),
                [_] => Ok(Action::Snooze {
                    channel,
                    minutes: None,
                    archive,
                }),
                [_, minutes] if !archive => {
                    let value = minutes.parse::<i64>().ok().filter(|n| *n > 0)
                        .ok_or("duración no válida; indica minutos enteros mayores que cero, por ejemplo 30")?;
                    if value
                        .checked_mul(60_000)
                        .and_then(|delta| omabot_proto::now_ms().checked_add(delta))
                        .is_none()
                    {
                        return Err(
                            "duración fuera de rango; indica una cantidad menor de minutos",
                        );
                    }
                    Ok(Action::Snooze {
                        channel,
                        minutes: Some(value),
                        archive,
                    })
                }
                _ => Err("argumentos no válidos; consulta omabot bandeja --help"),
            },
            1 if params.len() == 1 => Ok(Action::Wake { channel }),
            2 if params.len() == 1 => Ok(Action::MarkRead { channel }),
            _ => Err("argumentos no válidos; consulta omabot bandeja --help"),
        };
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return if args.len() == 1 {
            Ok(Action::Help)
        } else {
            Err("uso inválido; consulta omabot bandeja --help")
        };
    }
    let mut json = false;
    for arg in args {
        if arg == "--json" && !json {
            json = true;
        } else {
            return Err("opción no válida; usa --json o consulta omabot bandeja --help");
        }
    }
    Ok(Action::List { json })
}

pub fn cmd_inbox(args: &[String]) -> Res<()> {
    match parse(args)? {
        Action::Help => {
            println!("{HELP}");
            Ok(())
        }
        Action::Snooze {
            channel,
            minutes,
            archive,
        } => run_snooze(channel, minutes, archive),
        Action::Wake { channel } => run_wake(channel),
        Action::MarkRead { channel } => run_mark_read(channel),
        Action::Dismiss { key } => {
            run_attention_action(Request::DismissAttention { key: key.into() })
        }
        Action::Clear => run_attention_action(Request::ClearAttention),
        Action::List { json } => run_list(json),
    }
}

fn run_attention_action(request: Request) -> Res<()> {
    let mut c = Conn::open()?;
    match c.request(request)? {
        Reply::Attention { items, .. } => {
            println!("Bandeja actualizada: {} avisos restantes.", items.len());
            Ok(())
        }
        Reply::AttentionCleared { keys } => {
            println!("Avisos descartados: {}.", keys.len());
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn run_list(json: bool) -> Res<()> {
    let mut c = Conn::open()?;
    let (count, items, unread, snoozes) = match c.request(Request::Attention)? {
        Reply::Attention {
            count,
            items,
            unread,
            snoozes,
        } => (count, items, unread, snoozes),
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        let all = serde_json::json!({
            "count": count,
            "items": items,
            "unread": unread,
            "snoozes": snoozes,
        });
        let _ = out.write_all(to_line(&all).as_bytes());
        return Ok(());
    }
    let names = c.bot_names()?;
    let channels = match c.request(Request::ListChannels)? {
        Reply::Channels { channels } => channels
            .into_iter()
            .map(|ch| (ch.id, ch.name))
            .collect::<HashMap<_, _>>(),
        other => return Err(unexpected(&other)),
    };
    let _ = write!(
        out,
        "{}",
        render(&items, &unread, &names, &channels, omabot_proto::now_ms())
    );
    if !snoozes.is_empty() {
        let list = snoozes
            .iter()
            .map(|s| {
                let name = channels
                    .get(&s.channel_id)
                    .cloned()
                    .unwrap_or_else(|| s.channel_id.to_string());
                match (s.kind, s.until_ms) {
                    (SnoozeKind::Archived, _) => format!("#{name} (archivado)"),
                    (_, Some(until)) => format!("#{name} (vuelve en {})", left(until)),
                    (_, None) => format!("#{name} (hasta que te necesite)"),
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(out, "Pospuestos: {list}");
    }
    Ok(())
}

/// Cuánto falta para `ms`, para personas («12 min», «3 h 5 min»).
fn left(ms: i64) -> String {
    let min = ((ms - omabot_proto::now_ms()).max(0) + 59_999) / 60_000;
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// `omabot bandeja posponer CANAL [MINUTOS]` y `omabot bandeja archivar CANAL` (#381).
fn run_snooze(channel: &str, minutes: Option<i64>, archive: bool) -> Res<()> {
    let until_ms = minutes
        .and_then(|m| m.checked_mul(60_000))
        .and_then(|m| omabot_proto::now_ms().checked_add(m));
    if minutes.is_some() && until_ms.is_none() {
        return Err("duración fuera de rango; indica una cantidad menor de minutos".into());
    }
    let mut c = Conn::open()?;
    match c.request(Request::SnoozeChannel {
        channel: channel.to_owned(),
        until_ms,
        archive,
    })? {
        Reply::Snoozes { .. } => {
            let name = channel.trim_start_matches('#');
            match (archive, until_ms) {
                (true, _) => println!("#{name} archivado: vuelve si un bot te necesita."),
                (false, Some(u)) => println!(
                    "#{name} pospuesto: vuelve en {} (o antes, si un bot te necesita).",
                    left(u)
                ),
                (false, None) => println!("#{name} pospuesto hasta que un bot te necesite."),
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// `omabot bandeja despertar CANAL`: lo devuelve a la lista.
fn run_wake(channel: &str) -> Res<()> {
    let mut c = Conn::open()?;
    match c.request(Request::WakeChannel {
        channel: channel.to_owned(),
    })? {
        Reply::Snoozes { .. } => {
            println!("#{} vuelve a la lista.", channel.trim_start_matches('#'));
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// `omabot bandeja leido CANAL`: marca el canal como leído (para todos los clientes).
fn run_mark_read(channel: &str) -> Res<()> {
    let mut c = Conn::open()?;
    match c.request(Request::MarkRead {
        channel: channel.to_owned(),
        message_id: None,
    })? {
        Reply::Unread { unread } => {
            println!(
                "#{} leído ({} sin leer).",
                channel.trim_start_matches('#'),
                unread.unread
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// Últimos 8 caracteres de un id (lo que admite `omabot answer`).
fn short(id: &str) -> &str {
    let id = id.trim();
    let simple = id.len().saturating_sub(8);
    // Los UUID con guiones acaban en 12 hex: los 8 últimos sirven igual.
    &id[simple..]
}

/// Bandeja legible: una línea por elemento, con qué hacer, y los no leídos al final.
fn render(
    items: &[AttentionItem],
    unread: &[ChannelUnread],
    names: &HashMap<BotId, String>,
    channels: &HashMap<ChannelId, String>,
    now_ms: i64,
) -> String {
    let mut s = String::new();
    if items.is_empty() {
        s.push_str("Nada te necesita ahora mismo.\n");
    } else {
        s.push_str(&format!("Te necesita ({}):\n", items.len()));
    }
    for i in items {
        let who = i
            .bot_id
            .and_then(|b| names.get(&b).cloned())
            .map(|n| format!("{n}: "))
            .unwrap_or_default();
        let urgency = match i.urgency {
            _ if i.kind == AttentionKind::Approval
                && omabot_proto::questions::approval_expiring_soon(i.expires_at_ms, now_ms) =>
            {
                " ¡urgente!"
            }
            Urgency::High if i.kind == AttentionKind::Approval => " · prioridad alta",
            Urgency::High => " ¡urgente!",
            _ => "",
        };
        s.push_str(&format!(
            "  {:<14} {who}{}{urgency}\n",
            i.kind.label(),
            i.title
        ));
        for (n, o) in i.options.iter().enumerate() {
            s.push_str(&format!("                   {}. {o}\n", n + 1));
        }
        let hint = match (i.kind, i.ref_id.as_deref(), i.source.as_str()) {
            (AttentionKind::Approval | AttentionKind::Question, Some(id), _) => {
                Some(format!("omabot answer {} …", short(id)))
            }
            (AttentionKind::Proposal, Some(id), "bot_config") => {
                Some(format!("omabot accept {} / reject", short(id)))
            }
            (AttentionKind::Proposal, Some(id), "routine") => {
                Some(format!("omabot rutinas aceptar {} / rechazar", short(id)))
            }
            (AttentionKind::Suggestion, Some(id), _) => Some(format!(
                "omabot sugerencias aceptar {} / descartar",
                short(id)
            )),
            (AttentionKind::Draft, Some(id), _) => Some(format!(
                "omabot borradores enviar {} / descartar",
                short(id)
            )),
            (AttentionKind::PrReady, _, _) => i
                .pr_number
                .map(|n| format!("PR #{n} en {}", i.repo.as_deref().unwrap_or("la forja"))),
            (AttentionKind::DiskLow, _, _) => {
                Some("omabot disco (desglose) · omabot disco liberar".to_owned())
            }
            (AttentionKind::TaskFailed, Some(id), _) => {
                Some(format!("omabot dispatches {}", short(id)))
            }
            _ => None,
        };
        if let Some(h) = hint {
            s.push_str(&format!("                   → {h}\n"));
        }
    }
    let mut pending: Vec<String> = unread
        .iter()
        .filter(|u| u.unread > 0)
        .map(|u| {
            let name = channels
                .get(&u.channel_id)
                .cloned()
                .unwrap_or_else(|| u.channel_id.to_string());
            format!("#{name} {}", u.unread)
        })
        .collect();
    if !pending.is_empty() {
        pending.sort();
        s.push_str(&format!("Sin leer: {}\n", pending.join(" · ")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_help_and_existing_aliases_without_a_connection() {
        assert_eq!(parse(&a(&["--help"])), Ok(Action::Help));
        for verb in [
            "posponer",
            "snooze",
            "archivar",
            "archive",
            "despertar",
            "wake",
            "leido",
            "leído",
            "read",
        ] {
            assert_eq!(parse(&a(&[verb, "-h"])), Ok(Action::Help));
        }
        assert!(HELP.contains("Ejemplos:"));
        assert!(HELP.contains("omabot bandeja posponer general 30"));
        assert_eq!(parse(&a(&["--json"])), Ok(Action::List { json: true }));
        assert_eq!(
            parse(&a(&["snooze", "general", "15"])),
            Ok(Action::Snooze {
                channel: "general",
                minutes: Some(15),
                archive: false
            })
        );
        assert_eq!(
            parse(&a(&["archive", "general"])),
            Ok(Action::Snooze {
                channel: "general",
                minutes: None,
                archive: true
            })
        );
        assert_eq!(
            parse(&a(&["wake", "general"])),
            Ok(Action::Wake { channel: "general" })
        );
        assert_eq!(
            parse(&a(&["read", "general"])),
            Ok(Action::MarkRead { channel: "general" })
        );
    }

    #[test]
    fn parses_attention_dismiss_and_clear() {
        assert_eq!(
            parse(&a(&["descartar", "task_failed:abc:123"])),
            Ok(Action::Dismiss {
                key: "task_failed:abc:123"
            })
        );
        assert_eq!(parse(&a(&["limpiar"])), Ok(Action::Clear));
        assert!(parse(&a(&["descartar"])).is_err());
        assert!(parse(&a(&["limpiar", "extra"])).is_err());
        assert!(HELP.contains("omabot bandeja descartar ID"));
        assert!(HELP.contains("omabot bandeja limpiar"));
    }

    #[test]
    fn rejects_invalid_usage_before_connection_without_echoing_arguments() {
        for args in [
            a(&["--unknown-sensitive-value"]),
            a(&["--json", "--json"]),
            a(&["posponer"]),
            a(&["posponer", "general", "0"]),
            a(&["posponer", "general", "sensitive-value"]),
            a(&["archivar", "general", "30"]),
            a(&["despertar", "--private"]),
            a(&["leído", "general", "extra"]),
            a(&["--help", "--json"]),
        ] {
            let error = parse(&args).unwrap_err();
            for sensitive in ["unknown-sensitive-value", "sensitive-value", "--private"] {
                assert!(
                    !error.contains(sensitive),
                    "se filtró un argumento sensible: {error}"
                );
            }
        }
        assert!(
            parse(&a(&["posponer", "general", "0"]))
                .unwrap_err()
                .contains("minutos")
        );
    }

    #[test]
    fn renders_items_hints_and_unread() {
        let bot = BotId::from_u128(1);
        let ch = ChannelId::from_u128(2);
        let names = HashMap::from([(bot, "Pixel".to_owned())]);
        let channels = HashMap::from([(ch, "general".to_owned())]);
        let qid = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
        let mut q = AttentionItem::new(
            format!("question:{qid}"),
            AttentionKind::Approval,
            "Bash: cargo publish",
            1,
        );
        q.bot_id = Some(bot);
        q.ref_id = Some(qid.into());
        q.urgency = Urgency::High;
        q.options = vec!["Permitir".into(), "Denegar".into()];
        let mut pr = AttentionItem::new("pr_ready:1", AttentionKind::PrReady, "PR #9 listo", 2);
        pr.pr_number = Some(9);
        pr.repo = Some("equipo/proyecto".into());
        let unread = vec![ChannelUnread {
            channel_id: ch,
            unread: 2,
            last_read: None,
        }];
        let text = render(&[q.clone(), pr], &unread, &names, &channels, 0);
        assert_eq!(
            text,
            "Te necesita (2):\n\
             \x20 aprobación     Pixel: Bash: cargo publish · prioridad alta\n\
             \x20                  1. Permitir\n\
             \x20                  2. Denegar\n\
             \x20                  → omabot answer 2e3f4a5b …\n\
             \x20 PR listo       PR #9 listo\n\
             \x20                  → PR #9 en equipo/proyecto\n\
             Sin leer: #general 2\n"
        );
        q.expires_at_ms = Some(61_000);
        assert!(
            render(std::slice::from_ref(&q), &[], &names, &channels, 1_000).contains("¡urgente!")
        );
        assert!(!render(&[q], &[], &names, &channels, 61_000).contains("¡urgente!"));
        assert_eq!(
            render(&[], &[], &names, &channels, 0),
            "Nada te necesita ahora mismo.\n"
        );
    }
}
