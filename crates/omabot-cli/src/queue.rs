//! `omabot cola`: lo que espera turno en los bots (#357), y editarlo, quitarlo o vaciarlo.

use std::collections::HashMap;
use std::io::Write;

use omabot_proto::{BotId, QueueOrigin, QueuedMessage, Reply, Request, to_line};

use crate::{Conn, Res, bot_by_ref, short_id, unexpected};

const USO: &str = "uso: omabot cola [BOT] [-c CANAL|BOT] [--json] | editar ID TEXTO… | ya ID | quitar ID | vaciar BOT";
const AYUDA: &str = "omabot cola [BOT] [-c CANAL|BOT] [--json]\nomabot cola editar ID TEXTO…\nomabot cola ya ID\nomabot cola quitar ID\nomabot cola vaciar BOT";

const BOT_NOT_FOUND: &str = "no se encontró el bot indicado";
const CHANNEL_NOT_FOUND: &str = "no se encontró el canal indicado";

fn classify_bot_lookup_error(error: String) -> String {
    if error.starts_with("no hay ningún bot «")
        || error.starts_with("todavía no hay bots en el equipo.")
    {
        BOT_NOT_FOUND.into()
    } else {
        error
    }
}

fn classify_channel_lookup_error(error: String) -> String {
    if error.starts_with("no existe el canal ") {
        CHANNEL_NOT_FOUND.into()
    } else {
        error
    }
}

pub fn cmd_queue(args: &[String]) -> Res<()> {
    if args.iter().any(|arg| is_help(arg)) && help_position(args) {
        println!("{AYUDA}");
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("editar" | "edit") => {
            let (reference, text) = parse_edit(&args[1..])?;
            let mut c = Conn::open()?;
            let item = find(&mut c, reference)?;
            let items = expect_queue(c.request(Request::EditQueued { id: item.id, text })?)?;
            println!("Editado. {}", summary(&items));
            Ok(())
        }
        Some("ya" | "ahora" | "now") => {
            let reference = parse_reference(&args[1..], "ya")?;
            let mut c = Conn::open()?;
            let item = find(&mut c, reference)?;
            expect_queue(c.request(Request::SendQueuedNow { id: item.id })?)?;
            println!("Enviado ahora: se para el turno en curso y se atiende el primero.");
            Ok(())
        }
        Some("quitar" | "borrar" | "rm") => {
            let reference = parse_reference(&args[1..], "quitar")?;
            let mut c = Conn::open()?;
            let item = find(&mut c, reference)?;
            let items = expect_queue(c.request(Request::RemoveQueued { id: item.id })?)?;
            println!("Quitado. {}", summary(&items));
            Ok(())
        }
        Some("vaciar" | "clear") => {
            let reference = parse_clear(&args[1..])?;
            let mut c = Conn::open()?;
            let bot = bot_by_ref(&mut c, &reference).map_err(classify_bot_lookup_error)?;
            expect_queue(c.request(Request::ClearQueue { bot_id: bot.id })?)?;
            println!("Cola de {} vacía", bot.name);
            Ok(())
        }
        _ => {
            let (json, channel, reference) = parse_list(args)?;
            let mut c = Conn::open()?;
            let bot_id = match reference.as_slice() {
                [] => None,
                words => Some(
                    bot_by_ref(&mut c, &words.join(" "))
                        .map_err(classify_bot_lookup_error)?
                        .id,
                ),
            };
            let channel_id = if let Some(name) = channel {
                let channel = crate::resolve_cli_channel(&mut c, name)?;
                match c
                    .request(Request::GetChannel { channel })
                    .map_err(classify_channel_lookup_error)?
                {
                    Reply::ChannelInfo { channel, .. } => Some(channel.id),
                    other => return Err(unexpected(&other)),
                }
            } else {
                None
            };
            let mut items = expect_queue(c.request(Request::ListQueue { bot_id })?)?;
            if let Some(id) = channel_id {
                items.retain(|q| q.channel_id == id);
            }
            let mut out = std::io::stdout().lock();
            if json {
                for q in &items {
                    let _ = out.write_all(to_line(q).as_bytes());
                }
                return Ok(());
            }
            let names = c.bot_names()?;
            let _ = out.write_all(render(&items, &names).as_bytes());
            Ok(())
        }
    }
}

fn is_help(arg: &str) -> bool {
    matches!(arg, "--help" | "-h" | "help")
}

fn help_position(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some(
            "editar" | "edit" | "ya" | "ahora" | "now" | "quitar" | "borrar" | "rm" | "vaciar"
            | "clear",
        ) => args.len() == 2,
        _ => args.len() == 1,
    }
}

fn parse_edit(args: &[String]) -> Res<(&str, String)> {
    let Some((reference, words)) = args.split_first() else {
        return Err(format!("argumentos de editar no válidos. {USO}"));
    };
    if !valid_reference(reference) {
        return Err(format!("referencia de cola no válida. {USO}"));
    }
    let words = if words.first().is_some_and(|word| word == "--") {
        &words[1..]
    } else {
        words
    };
    let text = words.join(" ");
    if !non_empty(&text) {
        return Err(format!("texto nuevo no válido. {USO}"));
    }
    Ok((reference, text))
}

fn parse_reference<'a>(args: &'a [String], command: &str) -> Res<&'a str> {
    match args {
        [reference] if valid_reference(reference) => Ok(reference),
        _ => Err(format!("argumentos de {command} no válidos. {USO}")),
    }
}

fn parse_clear(args: &[String]) -> Res<String> {
    if args.is_empty()
        || args
            .iter()
            .any(|arg| arg.starts_with('-') || has_control(arg))
    {
        return Err(format!("argumentos de vaciar no válidos. {USO}"));
    }
    let reference = args.join(" ");
    if !non_empty(&reference) {
        return Err(format!("argumentos de vaciar no válidos. {USO}"));
    }
    Ok(reference)
}

fn parse_list(args: &[String]) -> Res<(bool, Option<&str>, Vec<&str>)> {
    let mut json = false;
    let mut channel = None;
    let mut reference = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" if !json => json = true,
            "--json" => return Err(format!("opciones de cola no válidas. {USO}")),
            "-c" | "--canal" | "--channel" if channel.is_none() => {
                let Some(value) = args.get(index + 1) else {
                    return Err(format!("opciones de cola no válidas. {USO}"));
                };
                if !valid_reference(value) || value.starts_with('-') {
                    return Err(format!("opciones de cola no válidas. {USO}"));
                }
                channel = Some(value.as_str());
                index += 1;
            }
            "-c" | "--canal" | "--channel" => {
                return Err(format!("opciones de cola no válidas. {USO}"));
            }
            other if other.starts_with('-') => {
                return Err(format!("opciones de cola no válidas. {USO}"));
            }
            other if has_control(other) => {
                return Err(format!("referencia de bot no válida. {USO}"));
            }
            other => reference.push(other),
        }
        index += 1;
    }
    Ok((json, channel, reference))
}

fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn valid_reference(value: &str) -> bool {
    non_empty(value) && !has_control(value)
}

fn expect_queue(reply: Reply) -> Res<Vec<QueuedMessage>> {
    match reply {
        Reply::Queue { items } => Ok(items),
        other => Err(unexpected(&other)),
    }
}

fn summary(items: &[QueuedMessage]) -> String {
    match items.len() {
        0 => "La cola del bot está vacía".into(),
        1 => "Queda 1 en la cola del bot".into(),
        n => format!("Quedan {n} en la cola del bot"),
    }
}

/// Busca en todas las colas por id completo o por el corto de la lista.
fn find(c: &mut Conn, reference: &str) -> Res<QueuedMessage> {
    let items = expect_queue(c.request(Request::ListQueue { bot_id: None })?)?;
    resolve(&items, reference)
}

fn resolve(items: &[QueuedMessage], reference: &str) -> Res<QueuedMessage> {
    let r = reference.trim().to_ascii_lowercase();
    if r.is_empty() {
        return Err("referencia de cola no válida".into());
    }
    let matches: Vec<&QueuedMessage> = items
        .iter()
        .filter(|q| q.id.to_string() == r || q.id.simple().to_string().ends_with(&r))
        .collect();
    match matches.as_slice() {
        [q] => Ok((*q).clone()),
        [] => Err("no hay nada en cola con esa referencia".into()),
        _ => Err("la referencia es ambigua: usa el id completo".into()),
    }
}

fn render(items: &[QueuedMessage], names: &HashMap<BotId, String>) -> String {
    if items.is_empty() {
        return "No hay nada en cola\n".into();
    }
    let mut out = String::new();
    let mut current = None;
    let mut n = 0;
    for q in items {
        if current != Some(q.bot_id) {
            current = Some(q.bot_id);
            n = 0;
            let name = names
                .get(&q.bot_id)
                .cloned()
                .unwrap_or_else(|| q.bot_id.to_string());
            out.push_str(&format!("{name}:\n"));
        }
        n += 1;
        let who = match q.origin {
            QueueOrigin::Human if q.urgent => "tú (interrumpe)",
            QueueOrigin::Human => "tú",
            QueueOrigin::Bot => "bot",
            QueueOrigin::Api => "API local",
            QueueOrigin::System => "aviso",
        };
        let text = q.text.lines().next().unwrap_or("").trim();
        let clip: String = text.chars().take(100).collect();
        let more = if clip.len() < text.len() { "…" } else { "" };
        let files = if q.attachments.is_empty() {
            String::new()
        } else {
            format!(" [+{} adjunto(s)]", q.attachments.len())
        };
        out.push_str(&format!(
            "  {n}. {}  {who}: {clip}{more}{files}\n",
            short_id(&q.id)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::MessageId;

    fn argv(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).into()).collect()
    }

    #[test]
    fn lookup_errors_sanitize_only_confirmed_missing_references() {
        let missing_bot = classify_bot_lookup_error(
            "no hay ningún bot «\u{1b}[31munknown\nforged» (mira `omabot bots`)".into(),
        );
        assert_eq!(missing_bot, BOT_NOT_FOUND);
        for operational in ["fallo de transporte", "respuesta inesperada del daemon"] {
            assert_eq!(classify_bot_lookup_error(operational.into()), operational);
        }

        let missing_channel =
            classify_channel_lookup_error("no existe el canal \u{1b}[31munknown\nforged".into());
        assert_eq!(missing_channel, CHANNEL_NOT_FOUND);
        for operational in ["fallo de transporte", "respuesta inesperada del daemon"] {
            assert_eq!(
                classify_channel_lookup_error(operational.into()),
                operational
            );
        }
    }

    #[test]
    fn bot_and_channel_controls_are_rejected_before_connection() {
        for control in ["\n", "\u{1b}[31m"] {
            let bot_error = parse_list(&argv(&["bot", control])).unwrap_err();
            assert!(!bot_error.contains(control) && !bot_error.contains('\n'));
            let clear_error = parse_clear(&argv(&["bot", control])).unwrap_err();
            assert!(!clear_error.contains(control) && !clear_error.contains('\n'));

            let channel_error = parse_list(&argv(&["-c", &format!("canal{control}")])).unwrap_err();
            assert!(!channel_error.contains(control) && !channel_error.contains('\n'));
        }
    }

    #[test]
    fn help_is_recognized_only_in_command_positions() {
        for help in ["--help", "-h", "help"] {
            assert!(is_help(help));
            assert!(help_position(&argv(&[help])));
            for command in ["editar", "ya", "quitar", "vaciar"] {
                assert!(help_position(&argv(&[command, help])));
            }
            assert!(!help_position(&argv(&["ya", "id", help])));
        }
    }

    #[test]
    fn edit_and_reference_arguments_are_validated_without_connection() {
        assert_eq!(
            parse_edit(&argv(&["id", "texto", "nuevo"])).unwrap().1,
            "texto nuevo"
        );
        assert_eq!(
            parse_edit(&argv(&["id", "--", "texto"])).unwrap().1,
            "texto"
        );
        assert_eq!(
            parse_edit(&argv(&["id", "--", "parte", "--", "--", "parte"]))
                .unwrap()
                .1,
            "parte -- -- parte"
        );
        assert_eq!(
            parse_edit(&argv(&["id", "parte", "--", "parte"]))
                .unwrap()
                .1,
            "parte -- parte"
        );
        for args in [
            &[][..],
            &[" "][..],
            &["id"][..],
            &["id", "--"][..],
            &["id", "  "][..],
        ] {
            assert!(parse_edit(&argv(args)).is_err());
        }
        for command in ["ya", "quitar"] {
            assert!(parse_reference(&argv(&["id"]), command).is_ok());
            for args in [&[][..], &[" "][..], &["id", "extra"][..]] {
                let error = parse_reference(&argv(args), command).unwrap_err();
                assert!(!error.contains("extra"));
            }
        }
    }

    #[test]
    fn clear_and_list_arguments_are_validated_without_connection() {
        assert_eq!(parse_clear(&argv(&["bot", "name"])).unwrap(), "bot name");
        for args in [&[][..], &[" "][..], &["--json"][..], &["-c", "canal"][..]] {
            assert!(parse_clear(&argv(args)).is_err());
        }
        assert!(parse_list(&argv(&["-c", "canal", "--json"])).unwrap().0);
        for args in [
            &["-c"][..],
            &["-c", " "][..],
            &["-c", "--json"][..],
            &["-c", "a", "--channel", "b"][..],
            &["--desconocida"][..],
            &["--json", "--json"][..],
        ] {
            let error = parse_list(&argv(args)).unwrap_err();
            assert!(!error.contains("desconocida"));
        }
    }

    #[test]
    fn resolve_reports_absence_and_ambiguity_without_echoing_input() {
        let bot = MessageId::from_u128(1);
        let item = |id| QueuedMessage {
            id: MessageId::from_u128(id),
            bot_id: bot,
            channel_id: MessageId::from_u128(2),
            origin: QueueOrigin::Human,
            text: "x".into(),
            attachments: vec![],
            created_at_ms: 0,
            urgent: false,
            editable: true,
            in_reply_to: None,
        };
        let items = [item(0xabcd_0001), item(0x1234_0001)];
        let error = resolve(&items, "\u{1b}[31mmissing\nforged").unwrap_err();
        assert_eq!(error, "no hay nada en cola con esa referencia");
        assert!(!error.contains("\u{1b}") && !error.contains('\n'));
        assert!(resolve(&items, "0001").unwrap_err().contains("ambigua"));
        assert_eq!(
            resolve(&items, &items[0].id.to_string()).unwrap().id,
            items[0].id
        );
    }

    #[test]
    fn render_groups_by_bot_with_who_and_short_ids() {
        let bot = MessageId::from_u128(1);
        let next = std::cell::Cell::new(10u128);
        let item = |origin, urgent, text: &str| QueuedMessage {
            id: {
                next.set(next.get() + 1);
                MessageId::from_u128(0xabcd_0000_0000 + next.get())
            },
            bot_id: bot,
            channel_id: MessageId::from_u128(2),
            origin,
            text: text.into(),
            attachments: vec![],
            created_at_ms: 0,
            urgent,
            editable: origin == QueueOrigin::Human,
            in_reply_to: None,
        };
        let items = vec![
            item(QueueOrigin::Human, true, "para y mira esto"),
            item(QueueOrigin::Human, false, "y luego esto\nsegunda línea"),
            item(QueueOrigin::System, false, "Aviso de rutina"),
        ];
        let names = HashMap::from([(bot, "Coordi".to_owned())]);
        let text = render(&items, &names);
        assert!(text.starts_with("Coordi:\n  1. "), "{text}");
        assert!(text.contains("tú (interrumpe): para y mira esto"));
        assert!(text.contains("2. ") && text.contains("tú: y luego esto\n"));
        assert!(text.contains("3. ") && text.contains("aviso: Aviso de rutina"));
        assert!(text.contains(&short_id(&items[1].id)));
        assert_eq!(render(&[], &names), "No hay nada en cola\n");
    }
}
