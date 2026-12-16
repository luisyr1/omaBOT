//! `omabot memoria …`: la memoria de un bot, su ordenado periódico y deshacer (#374).

use std::io::Write;

use omabot_proto::{
    BotMemory, Event, MemoryChange, MemoryChangeKind, MemoryTidyConfig, MemoryTidyInfo,
    MemoryTidyOutcome, Reply, Request, SuggestionKind, SuggestionState, now_ms, to_line,
};

use crate::routines::relative;
use crate::{Conn, Res, bot_by_ref, unexpected};

pub fn cmd_memory(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("ordenar") => cmd_tidy(&args[1..]),
        Some("deshacer") => cmd_undo(&args[1..]),
        Some("fijar") => cmd_pin(&args[1..], true),
        Some("soltar") => cmd_pin(&args[1..], false),
        _ => cmd_show(args),
    }
}

/// Una entrada en una línea: `id [fecha · origen · fijada · hasta …] texto`.
pub fn memory_text(m: &BotMemory, bot: &str) -> String {
    if m.entries.is_empty() {
        return format!("{bot}: memoria vacía ({})", m.path);
    }
    let mut s = format!(
        "{bot}: {} entradas, {} de {} KiB; en el prompt, las {} más recientes\n    {}",
        m.entries.len(),
        m.bytes.div_ceil(1024),
        m.max_bytes / 1024,
        m.in_prompt,
        m.path
    );
    for e in &m.entries {
        let mut meta = Vec::new();
        if let Some(d) = &e.date {
            meta.push(d.clone());
        }
        if let Some(o) = e.origin {
            meta.push(o.as_file_str().to_owned());
        }
        if e.pinned {
            meta.push("fijada".into());
        }
        if let Some(u) = &e.until {
            meta.push(format!("hasta {u}"));
        }
        let meta = if meta.is_empty() {
            String::new()
        } else {
            format!(" [{}]", meta.join(" · "))
        };
        let lock = if e.protected { " 🔒" } else { "" };
        s.push_str(&format!(
            "\n  {}{meta}{lock} {}",
            e.id,
            e.text.replace('\n', " ")
        ));
    }
    s
}

pub fn tidy_text(t: &MemoryTidyInfo, now: i64) -> String {
    let mut s = format!(
        "Ordenado: {}{}",
        if t.config.enabled {
            t.config.describe()
        } else {
            "apagado".to_owned()
        },
        if t.custom { "" } else { " (de fábrica)" }
    );
    if let (Some(at), Some(o)) = (t.last_run_ms, t.last_outcome) {
        s.push_str(&format!(
            "\n    último: {} ({})",
            relative(at, now),
            o.label()
        ));
        if let Some(n) = &t.last_note {
            s.push_str(&format!(" · {n}"));
        }
    }
    if let Some(next) = t.next_run_ms.filter(|_| t.config.enabled) {
        s.push_str(&format!("\n    próximo: {}", relative(next, now)));
    }
    if let Some(p) = t.pending {
        s.push_str(&format!(
            "\n    propuesta sin decidir: omabot sugerencias aceptar {p} (o descartar)"
        ));
    }
    if t.snapshots.is_empty() {
        s.push_str("\n    nada que deshacer");
    } else {
        s.push_str(&format!(
            "\n    copias para deshacer: {}; la última, {} ({}, {} entradas antes)",
            t.snapshots.len(),
            relative(t.snapshots[0].created_at_ms, now),
            t.snapshots[0].reason,
            t.snapshots[0].entries
        ));
    }
    s
}

/// Diff de una propuesta: `-` lo que sale, `+` lo que entra, `!` las contradicciones.
pub fn changes_text(changes: &[MemoryChange]) -> String {
    let mut s = String::new();
    for c in changes {
        s.push_str(&format!("  {}", c.kind.label()));
        if let Some(n) = &c.note {
            s.push_str(&format!(": {n}"));
        }
        s.push('\n');
        let mark = if c.kind == MemoryChangeKind::Contradiction {
            '!'
        } else {
            '-'
        };
        for b in &c.before {
            s.push_str(&format!(
                "    {mark} {}\n",
                b.strip_prefix("- ").unwrap_or(b)
            ));
        }
        if let Some(a) = &c.after {
            s.push_str(&format!("    + {}\n", a.strip_prefix("- ").unwrap_or(a)));
        }
    }
    s
}

fn cmd_show(args: &[String]) -> Res<()> {
    let (mut json, mut bot) = (false, None);
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            other if other.starts_with('-') => return Err(format!("opción desconocida: {other}")),
            other if bot.is_none() => bot = Some(other.to_owned()),
            other => return Err(format!("argumento de más: {other}")),
        }
    }
    let bot = bot.ok_or("uso: omabot memoria BOT [--json]")?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &bot)?;
    let memory = match c.request(Request::ListMemory { bot_id: bot.id })? {
        Reply::Memory { memory } => memory,
        other => return Err(unexpected(&other)),
    };
    if json {
        print!("{}", to_line(&memory));
    } else {
        println!("{}", memory_text(&memory, &bot.name));
    }
    Ok(())
}

/// Opciones de `omabot memoria ordenar`.
#[derive(Debug, Default, PartialEq)]
pub struct TidyOpts {
    pub bot: String,
    pub now: bool,
    pub json: bool,
    pub enabled: Option<bool>,
    pub every_days: Option<u32>,
    /// `Some(None)`: el motor del bot.
    pub engine: Option<Option<String>>,
}

impl TidyOpts {
    fn changes_config(&self) -> bool {
        self.enabled.is_some() || self.every_days.is_some() || self.engine.is_some()
    }
}

pub fn parse_tidy(args: &[String]) -> Res<TidyOpts> {
    let mut o = TidyOpts::default();
    let mut bot = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--ahora" => o.now = true,
            "--json" => o.json = true,
            "--on" => o.enabled = Some(true),
            "--off" => o.enabled = Some(false),
            "--cada" => {
                let v = it.next().ok_or("--cada necesita un número de días")?;
                o.every_days = Some(
                    v.parse()
                        .map_err(|_| format!("--cada: «{v}» no es un número de días"))?,
                );
            }
            "--motor" => {
                let v = it
                    .next()
                    .ok_or("--motor necesita un motor (p. ej. ollama:qwen3)")?;
                o.engine = Some(Some(v.clone()));
            }
            "--motor-del-bot" => o.engine = Some(None),
            other if other.starts_with('-') => return Err(format!("opción desconocida: {other}")),
            other if bot.is_none() => bot = Some(other.to_owned()),
            other => return Err(format!("argumento de más: {other}")),
        }
    }
    o.bot = bot.ok_or(
        "uso: omabot memoria ordenar BOT [--ahora] [--on|--off] [--cada DÍAS] \
         [--motor MOTOR[:MODELO] | --motor-del-bot] [--json]",
    )?;
    Ok(o)
}

fn cmd_tidy(args: &[String]) -> Res<()> {
    let o = parse_tidy(args)?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &o.bot)?;
    let mut tidy = match c.request(Request::GetMemoryTidy { bot_id: bot.id })? {
        Reply::MemoryTidy { tidy } => tidy,
        other => return Err(unexpected(&other)),
    };
    if o.changes_config() {
        let config = MemoryTidyConfig {
            enabled: o.enabled.unwrap_or(tidy.config.enabled),
            every_days: o.every_days.unwrap_or(tidy.config.every_days),
            engine: o.engine.clone().unwrap_or(tidy.config.engine.clone()),
        };
        tidy = match c.request(Request::SetMemoryTidy {
            bot_id: bot.id,
            config,
        })? {
            Reply::MemoryTidy { tidy } => tidy,
            other => return Err(unexpected(&other)),
        };
    }
    if !o.now {
        if o.json {
            print!("{}", to_line(&*tidy));
        } else {
            println!("{}: {}", bot.name, tidy_text(&tidy, now_ms()));
        }
        return Ok(());
    }
    match c.request(Request::Subscribe { after_seq: None })? {
        Reply::Subscribed { .. } => {}
        other => return Err(unexpected(&other)),
    }
    match c.request(Request::RunMemoryTidy { bot_id: bot.id })? {
        Reply::MemoryTidy { .. } => {}
        other => return Err(unexpected(&other)),
    }
    println!("Ordenando la memoria de {}…", bot.name);
    let mut out = std::io::stdout().lock();
    loop {
        match c.next_event()? {
            Event::SuggestionChanged { suggestion }
                if suggestion.bot_id == bot.id
                    && suggestion.kind == SuggestionKind::Memory
                    && suggestion.state == SuggestionState::Pending =>
            {
                let _ = writeln!(out, "{}", suggestion.title);
                if let Some(d) = suggestion.memory.as_deref() {
                    if !d.summary.is_empty() {
                        let _ = writeln!(out, "  {}", d.summary);
                    }
                    let _ = write!(out, "{}", changes_text(&d.changes));
                    if !d.dropped.is_empty() {
                        let _ = writeln!(
                            out,
                            "  ({} cambios descartados por omaBOT: {})",
                            d.dropped.len(),
                            d.dropped.join("; ")
                        );
                    }
                }
                let _ = writeln!(
                    out,
                    "Acéptala con: omabot sugerencias aceptar {}  (o descartar)",
                    suggestion.id
                );
            }
            Event::MemoryTidyChanged { tidy }
                if tidy.bot_id == bot.id
                    && tidy
                        .last_outcome
                        .is_some_and(|o| o != MemoryTidyOutcome::Running) =>
            {
                let o = tidy.last_outcome.unwrap_or(MemoryTidyOutcome::Failed);
                let _ = writeln!(out, "Ordenado terminado: {}", o.label());
                if let Some(n) = tidy
                    .last_note
                    .as_deref()
                    .filter(|_| o != MemoryTidyOutcome::Proposed)
                {
                    let _ = writeln!(out, "  {n}");
                }
                return if o == MemoryTidyOutcome::Failed {
                    Err("el ordenado falló".into())
                } else {
                    Ok(())
                };
            }
            _ => {}
        }
    }
}

fn one_bot(args: &[String], usage: &str) -> Res<String> {
    match args {
        [bot] if !bot.starts_with('-') => Ok(bot.clone()),
        _ => Err(format!("uso: {usage}")),
    }
}

fn cmd_undo(args: &[String]) -> Res<()> {
    let bot = one_bot(args, "omabot memoria deshacer BOT")?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &bot)?;
    let memory = match c.request(Request::UndoMemory { bot_id: bot.id })? {
        Reply::Memory { memory } => memory,
        other => return Err(unexpected(&other)),
    };
    println!(
        "Deshecho el último cambio automático de la memoria de {}: vuelve a tener {} entradas.",
        bot.name,
        memory.entries.len()
    );
    Ok(())
}

fn cmd_pin(args: &[String], pinned: bool) -> Res<()> {
    let (verb, usage) = if pinned {
        ("Fijada", "omabot memoria fijar BOT ID")
    } else {
        ("Soltada", "omabot memoria soltar BOT ID")
    };
    let [bot, id] = args else {
        return Err(format!("uso: {usage}"));
    };
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, bot)?;
    match c.request(Request::PinMemory {
        bot_id: bot.id,
        id: id.clone(),
        pinned,
        until: None,
    })? {
        Reply::Memory { .. } => {}
        other => return Err(unexpected(&other)),
    }
    println!("{verb} la entrada {id} de la memoria de {}.", bot.name);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::BotId as Uuid;
    use omabot_proto::{MemoryEntry, MemoryOrigin, MemorySnapshotInfo};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn tidy_options() {
        let o = parse_tidy(&s(&[
            "Lumi",
            "--ahora",
            "--cada",
            "3",
            "--motor",
            "ollama:qwen3",
        ]))
        .unwrap();
        assert_eq!(o.bot, "Lumi");
        assert!(o.now && o.changes_config());
        assert_eq!(o.every_days, Some(3));
        assert_eq!(o.engine, Some(Some("ollama:qwen3".into())));
        let o = parse_tidy(&s(&["--off", "Lumi", "--motor-del-bot"])).unwrap();
        assert_eq!(o.enabled, Some(false));
        assert_eq!(o.engine, Some(None));
        assert!(!parse_tidy(&s(&["Lumi"])).unwrap().changes_config());
        for bad in [
            &["--ahora"][..],
            &["Lumi", "--cada", "x"],
            &["Lumi", "--raro"],
            &["A", "B"],
        ] {
            assert!(parse_tidy(&s(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn texts() {
        let m = BotMemory {
            bot_id: Uuid::nil(),
            entries: vec![MemoryEntry {
                id: "abc".into(),
                date: Some("2026-12-01".into()),
                origin: Some(MemoryOrigin::Bot),
                text: "De viaje\nhasta el lunes".into(),
                pinned: true,
                until: Some("2026-12-07".into()),
                protected: true,
            }],
            bytes: 100,
            max_bytes: 16384,
            in_prompt: 1,
            prompt_limit_chars: 6000,
            path: "/x/MEMORY.md".into(),
        };
        let t = memory_text(&m, "Lumi");
        assert!(
            t.contains(
                "abc [2026-12-01 · bot · fijada · hasta 2026-12-07] 🔒 De viaje hasta el lunes"
            ),
            "{t}"
        );
        let info = MemoryTidyInfo {
            bot_id: Uuid::nil(),
            config: MemoryTidyConfig::default(),
            custom: false,
            last_run_ms: Some(0),
            last_outcome: Some(MemoryTidyOutcome::Unchanged),
            last_note: None,
            next_run_ms: Some(1000),
            pending: Some(Uuid::nil()),
            snapshots: vec![MemorySnapshotInfo {
                id: "1".into(),
                created_at_ms: 0,
                reason: "ordenado".into(),
                entries: 4,
            }],
        };
        let t = tidy_text(&info, 0);
        assert!(t.contains("cada 7 días (de fábrica)"), "{t}");
        assert!(t.contains("sin cambios"), "{t}");
        assert!(t.contains("omabot sugerencias aceptar"), "{t}");
        assert!(t.contains("copias para deshacer: 1"), "{t}");
        let d = changes_text(&[MemoryChange {
            kind: MemoryChangeKind::Merge,
            ids: vec!["a".into(), "b".into()],
            before: vec!["- [x · bot] uno".into(), "- [x · bot] dos".into()],
            after: Some("- [y · bot] uno y dos".into()),
            value: None,
            note: None,
        }]);
        assert_eq!(
            d,
            "  fusionar\n    - [x · bot] uno\n    - [x · bot] dos\n    + [y · bot] uno y dos\n"
        );
    }
}
