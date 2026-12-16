//! `omabot buscar CONSULTA…`: búsqueda de texto completo en conversaciones, memoria, tareas,
//! rutinas (#129) y skills (#412). FTS5 en el daemon, sin LLM.

use std::collections::HashMap;
use std::io::Write;

use omabot_proto::{
    Author, BotId, ChannelId, MAX_SEARCH_LIMIT, Reply, Request, SearchHit, SearchHitKind,
    SearchScope, now_ms, to_line,
};

use crate::routines::relative;
use crate::{Conn, Res, unexpected};

const USAGE: &str = "uso: omabot buscar [--en ÁMBITO] [--canal CANAL] [-n N] [--json] CONSULTA…";
const HELP: &str = "Uso: omabot buscar [OPCIONES] CONSULTA…\n\
Busca texto en conversaciones, memoria, tareas, rutinas y skills.\n\
\n\
Opciones:\n\
  --en, --scope ÁMBITO  todo, mensajes, memoria, tareas, rutinas o skills\n\
  --canal, -c CANAL     limita la búsqueda a un canal\n\
  -n, --limit N         máximo de resultados (1–100)\n\
  --json                imprime los resultados en JSON\n\
\n\
La consulta puede incluir frases entre comillas y -palabra para excluir.\n\
Usa -- para buscar literalmente palabras que empiezan por guion (por ejemplo: -- --help).";

fn wants_help(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
}

fn safe(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_control() {
                format!("\\u{{{:x}}}", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[derive(Debug)]
struct Opts {
    query: String,
    scope: SearchScope,
    channel: Option<String>,
    limit: Option<u32>,
    json: bool,
}

fn parse(args: &[String]) -> Res<Opts> {
    if args.iter().any(|arg| arg.chars().any(char::is_control)) {
        return Err("los argumentos contienen caracteres de control (\\u{…})".into());
    }
    let mut o = Opts {
        query: String::new(),
        scope: SearchScope::All,
        channel: None,
        limit: None,
        json: false,
    };
    let mut words: Vec<&str> = Vec::new();
    let mut it = args.iter();
    let mut literal = false;
    let mut seen_scope = false;
    let mut seen_channel = false;
    let mut seen_limit = false;
    while let Some(a) = it.next() {
        if literal {
            words.push(a);
            continue;
        }
        match a.as_str() {
            "--" => literal = true,
            "--json" => o.json = true,
            "--en" | "--scope" => {
                if seen_scope {
                    return Err("opción --en repetida".into());
                }
                seen_scope = true;
                let v = it
                    .next()
                    .ok_or(format!("falta el ámbito tras {a}. {USAGE}"))?;
                o.scope = SearchScope::parse(v).ok_or(format!(
                    "ámbito desconocido: {} (todo, mensajes, memoria, tareas, rutinas o skills)",
                    safe(v)
                ))?;
            }
            "--canal" | "-c" => {
                if seen_channel {
                    return Err("opción --canal repetida".into());
                }
                seen_channel = true;
                let v = it
                    .next()
                    .ok_or(format!("falta el canal tras {a}. {USAGE}"))?;
                if v.starts_with('-') {
                    return Err("falta el nombre del canal tras --canal".into());
                }
                if v.trim().is_empty() {
                    return Err("el canal no puede estar vacío".into());
                }
                if v.chars().any(char::is_control) {
                    return Err(format!("nombre de canal inválido: {}", safe(v)));
                }
                o.channel = Some(v.clone());
            }
            "-n" | "--limit" => {
                if seen_limit {
                    return Err("opción -n repetida".into());
                }
                seen_limit = true;
                let v = it
                    .next()
                    .ok_or(format!("falta el número tras {a}. {USAGE}"))?;
                let n: u32 = v
                    .parse()
                    .ok()
                    .filter(|n| (1..=MAX_SEARCH_LIMIT).contains(n))
                    .ok_or(format!(
                        "-n: se requiere un número de 1 a {MAX_SEARCH_LIMIT} (recibido: {})",
                        safe(v)
                    ))?;
                o.limit = Some(n);
            }
            other => {
                // `-palabra` excluye: solo es una opción si parece una opción larga.
                if other.starts_with("--") {
                    return Err(format!(
                        "opción desconocida: {}. Usa -- para buscarla literalmente",
                        safe(other)
                    ));
                }
                words.push(other);
            }
        }
    }
    o.query = words.join(" ");
    if o.query.trim().is_empty() {
        return Err(format!("falta qué buscar. {USAGE}"));
    }
    if o.query.chars().any(char::is_control) {
        return Err(format!(
            "la consulta contiene caracteres de control: {}",
            safe(&o.query)
        ));
    }
    Ok(o)
}

pub fn cmd_search(args: &[String]) -> Res<()> {
    if wants_help(args) {
        println!("{HELP}");
        return Ok(());
    }
    let o = parse(args)?;
    let mut c = Conn::open()?;
    let channel = o
        .channel
        .as_deref()
        .map(|name| crate::resolve_cli_channel(&mut c, name))
        .transpose()?;
    let (hits, took_ms) = match c.request(Request::Search {
        query: o.query.clone(),
        scope: o.scope,
        limit: o.limit,
        channel,
    })? {
        Reply::SearchResults { hits, took_ms } => (hits, took_ms),
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if o.json {
        let all = serde_json::json!({"hits": hits, "took_ms": took_ms});
        let _ = out.write_all(to_line(&all).as_bytes());
        return Ok(());
    }
    let names = c.bot_names()?;
    let channels = match c.request(Request::ListChannels)? {
        Reply::Channels { channels } => channels
            .into_iter()
            .map(|ch| (ch.id, (ch.name, ch.bot_id)))
            .collect::<HashMap<_, _>>(),
        other => return Err(unexpected(&other)),
    };
    let _ = write!(
        out,
        "{}",
        render(&o.query, &hits, took_ms, &names, &channels, now_ms())
    );
    Ok(())
}

type Channels = HashMap<ChannelId, (String, Option<BotId>)>;

/// Texto de los resultados: dónde y cuándo, el fragmento con «» y el id para ir a él.
pub fn render(
    query: &str,
    hits: &[SearchHit],
    took_ms: u32,
    names: &HashMap<BotId, String>,
    channels: &Channels,
    now: i64,
) -> String {
    if hits.is_empty() {
        return format!("Nada sobre «{query}».\n");
    }
    let name = |b: &BotId| names.get(b).cloned().unwrap_or_else(|| "bot".into());
    let mut s = format!(
        "{} {} para «{query}» ({took_ms} ms)\n",
        hits.len(),
        if hits.len() == 1 {
            "resultado"
        } else {
            "resultados"
        }
    );
    for h in hits {
        let when = relative(h.created_at_ms, now);
        let (head, id) = match h.kind {
            SearchHitKind::Message => {
                let place = match h.channel_id.and_then(|c| channels.get(&c)) {
                    Some((_, Some(bot))) => format!("directo con {}", name(bot)),
                    Some((n, None)) => format!("#{n}"),
                    None => "canal archivado".into(),
                };
                let who = match &h.author {
                    Some(Author::Bot { bot_id }) => name(bot_id),
                    Some(Author::System) => "aviso".into(),
                    _ => "tú".into(),
                };
                (
                    format!("{place} · {who} · {when}"),
                    format!("mensaje {}", opt(h.message_id)),
                )
            }
            SearchHitKind::Memory => (
                format!(
                    "memoria de {} · {when}",
                    h.bot_id.as_ref().map(name).unwrap_or_default()
                ),
                format!("entrada {}", h.memory_entry_id.clone().unwrap_or_default()),
            ),
            SearchHitKind::Task => (
                format!("tarea «{}» · {when}", h.title.clone().unwrap_or_default()),
                format!("tarea {}", opt(h.task_id)),
            ),
            SearchHitKind::Routine => (
                format!(
                    "rutina «{}» de {}",
                    h.title.clone().unwrap_or_default(),
                    h.bot_id.as_ref().map(name).unwrap_or_default()
                ),
                format!("rutina {}", opt(h.routine_id)),
            ),
            SearchHitKind::Skill => {
                let name = h.skill_name.clone().unwrap_or_default();
                (
                    format!("skill «{name}» · {when}"),
                    format!("omabot skills ver {name}"),
                )
            }
        };
        s.push_str(&format!(
            "\n  {head}\n    {}\n    {id}\n",
            h.snippet_text("«", "»")
        ));
    }
    s
}

fn opt(id: Option<omabot_proto::TaskId>) -> String {
    id.map(|u| u.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::parse_snippet;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn options() {
        let o = parse(&s(&[
            "qué",
            "decidimos",
            "--en",
            "mensajes",
            "-n",
            "5",
            "-redis",
        ]))
        .unwrap();
        assert_eq!(o.query, "qué decidimos -redis");
        assert_eq!(o.scope, SearchScope::Messages);
        assert_eq!(o.limit, Some(5));
        let o = parse(&s(&["--canal", "#general", "--json", "--", "--literal"])).unwrap();
        assert_eq!(o.channel.as_deref(), Some("#general"));
        assert!(o.json);
        assert_eq!(o.query, "--literal");
        assert!(parse(&s(&["--en", "nada", "x"])).is_err());
        assert!(parse(&s(&["-n", "0", "x"])).is_err());
        assert!(
            parse(&s(&["--json"]))
                .unwrap_err()
                .contains("falta qué buscar")
        );
        assert!(parse(&s(&["--raro", "x"])).is_err());
    }

    #[test]
    fn help_detection_respects_literal_separator() {
        assert!(wants_help(&s(&["--help"])));
        assert!(wants_help(&s(&["-h"])));
        assert!(!wants_help(&s(&["--", "--help"])));
        assert!(!wants_help(&s(&["--", "-h"])));
        assert_eq!(parse(&s(&["--", "--help"])).unwrap().query, "--help");
        assert_eq!(parse(&s(&["--", "-h"])).unwrap().query, "-h");
        assert!(HELP.contains("--en, --scope"));
        assert!(HELP.contains("--canal, -c"));
        assert!(HELP.contains("-n, --limit"));
        assert!(HELP.contains("--json"));
        assert!(HELP.contains("-palabra"));
        assert!(HELP.contains("comillas"));
    }

    #[test]
    fn validates_options_without_echoing_controls() {
        assert_eq!(
            parse(&s(&["--en", "mensajes", "hola"])).unwrap().scope,
            SearchScope::Messages
        );
        for bad in ["\u{1b}[31mno\u{1b}[0m", "mensajes\n"] {
            let err = parse(&s(&["--en", bad, "hola"])).unwrap_err();
            assert!(!err.contains('\u{1b}') && !err.contains('\n'));
            assert!(err.contains("\\u{"));
        }
        for args in [
            s(&["--canal"]),
            s(&["--canal", "--json", "hola"]),
            s(&["-c", " \t", "hola"]),
            s(&["-c", "#a\u{1b}[2J", "hola"]),
        ] {
            let err = parse(&args).unwrap_err();
            assert!(!err.contains('\u{1b}') && !err.contains('\n'));
        }
        for n in ["0", "101"] {
            assert!(parse(&s(&["-n", n, "hola"])).is_err());
        }
        assert!(parse(&s(&["hola", "--en", "mensajes", "--en", "todo"])).is_err());
        assert!(parse(&s(&["--canal", "#x", "--canal", "#y", "hola"])).is_err());
        assert!(parse(&s(&["-n", "1", "-n", "2", "hola"])).is_err());
        for bad in ["hola\nmal", "hola\u{1b}[31m"] {
            let err = parse(&s(&[bad])).unwrap_err();
            assert!(!err.contains('\u{1b}') && !err.contains('\n'));
        }
        assert!(parse(&s(&["   "])).is_err());
        assert_eq!(
            parse(&s(&["café", "\"buenos días\"", "-palabra"]))
                .unwrap()
                .query,
            "café \"buenos días\" -palabra"
        );
        let err = parse(&s(&["--\u{1b}[31m", "hola"])).unwrap_err();
        assert!(!err.contains('\u{1b}') && !err.contains('\n'));
    }

    #[test]
    fn render_text() {
        let bot = BotId::nil();
        let ch = ChannelId::from_u128(1);
        let names = HashMap::from([(bot, "Lumi".to_string())]);
        let channels: Channels = HashMap::from([(ch, ("general".to_string(), None))]);
        let hit = SearchHit {
            kind: SearchHitKind::Message,
            channel_id: Some(ch),
            message_id: Some(ChannelId::from_u128(2)),
            task_id: None,
            routine_id: None,
            memory_entry_id: None,
            skill_name: None,
            bot_id: Some(bot),
            author: Some(Author::Bot { bot_id: bot }),
            title: None,
            snippet: parse_snippet("la \u{2}caché\u{3} va en SQLite"),
            created_at_ms: 0,
        };
        let text = render("cache", &[hit], 3, &names, &channels, 60_000);
        assert!(
            text.starts_with("1 resultado para «cache» (3 ms)"),
            "{text}"
        );
        assert!(text.contains("#general · Lumi · hace 1 min"), "{text}");
        assert!(text.contains("la «caché» va en SQLite"), "{text}");
        assert!(
            text.contains("mensaje 00000000-0000-0000-0000-000000000002"),
            "{text}"
        );
        assert_eq!(
            render("x", &[], 0, &names, &channels, 0),
            "Nada sobre «x».\n"
        );
        let skill = SearchHit {
            kind: SearchHitKind::Skill,
            channel_id: None,
            message_id: None,
            task_id: None,
            routine_id: None,
            memory_entry_id: None,
            skill_name: Some("informe-semanal".into()),
            bot_id: None,
            author: None,
            title: Some("informe-semanal".into()),
            snippet: parse_snippet("Junta las \u{2}tareas\u{3} cerradas"),
            created_at_ms: 0,
        };
        let text = render("tareas", &[skill], 1, &names, &channels, 60_000);
        assert!(text.contains("skill «informe-semanal»"), "{text}");
        assert!(text.contains("omabot skills ver informe-semanal"), "{text}");
        assert!(parse(&s(&["--en", "skills", "x"])).is_ok());
    }
}
