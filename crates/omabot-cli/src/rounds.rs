//! `omabot ronda …` y `omabot sugerencias …`: rondas de los bots y sus propuestas (#219).

use std::collections::HashMap;
use std::io::Write;

use omabot_proto::{
    BotId, Event, Reply, Request, RoundConfig, RoundInfo, RoundOutcome, Suggestion,
    SuggestionState, now_ms, to_line,
};

use crate::routines::relative;
use crate::{Conn, Res, bot_by_ref, short_id, unexpected};

pub fn cmd_round(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("config") => cmd_config(&args[1..]),
        _ => cmd_show(args),
    }
}

pub fn round_text(r: &RoundInfo, bot: &str, now: i64) -> String {
    let mut s = format!(
        "{bot}: rondas {}{}\n    {}",
        if r.config.enabled {
            "encendidas"
        } else {
            "apagadas"
        },
        if r.custom { "" } else { " (de fábrica)" },
        r.config.describe()
    );
    if let (Some(at), Some(o)) = (r.last_check_ms, r.last_outcome) {
        s.push_str(&format!(
            "\n    última: {} ({})",
            relative(at, now),
            o.label()
        ));
        if let Some(n) = &r.last_note {
            s.push_str(&format!(" · {n}"));
        }
    }
    if let Some(at) = r.last_run_ms {
        s.push_str(&format!("\n    último turno: {}", relative(at, now)));
    }
    let watch = r.watch.trim();
    if watch.is_empty() {
        s.push_str(&format!(
            "\n    RONDA.md vacío: solo las señales de omaBOT ({})",
            r.watch_path
        ));
    } else {
        s.push_str(&format!("\n    RONDA.md ({}):", r.watch_path));
        for l in watch.lines() {
            s.push_str(&format!("\n      {l}"));
        }
    }
    s
}

fn cmd_show(args: &[String]) -> Res<()> {
    let (mut now_flag, mut json, mut bot) = (false, false, None);
    for a in args {
        match a.as_str() {
            "--ahora" => now_flag = true,
            "--json" => json = true,
            other if other.starts_with('-') => return Err(format!("opción desconocida: {other}")),
            other if bot.is_none() => bot = Some(other.to_owned()),
            other => return Err(format!("argumento de más: {other}")),
        }
    }
    let bot = bot.ok_or("uso: omabot ronda BOT [--ahora] [--json]")?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &bot)?;
    if !now_flag {
        let round = match c.request(Request::GetRound { bot_id: bot.id })? {
            Reply::Round { round } => round,
            other => return Err(unexpected(&other)),
        };
        if json {
            print!("{}", to_line(&*round));
        } else {
            println!("{}", round_text(&round, &bot.name, now_ms()));
        }
        return Ok(());
    }
    match c.request(Request::Subscribe { after_seq: None })? {
        Reply::Subscribed { .. } => {}
        other => return Err(unexpected(&other)),
    }
    let turn = match c.request(Request::RunRound { bot_id: bot.id })? {
        Reply::RoundStarted { turn_id, .. } => turn_id,
        other => return Err(unexpected(&other)),
    };
    println!("{} sale de ronda…", bot.name);
    let mut out = std::io::stdout().lock();
    loop {
        match c.next_event()? {
            Event::MessageDone {
                message_id, text, ..
            } if message_id == turn => {
                let _ = writeln!(out, "\n{text}");
            }
            Event::SuggestionChanged { suggestion }
                if suggestion.bot_id == bot.id && suggestion.state == SuggestionState::Pending =>
            {
                let _ = writeln!(
                    out,
                    "  propone ({}): {}  [{}]",
                    suggestion.kind.label(),
                    suggestion.title,
                    short_id(&suggestion.id)
                );
            }
            Event::RoutineProposalChanged { proposal } if proposal.proposed_by == bot.id => {
                let _ = writeln!(out, "  propone una rutina: {}", proposal.spec.name);
            }
            Event::RoundChanged { round }
                if round.bot_id == bot.id
                    && round
                        .last_outcome
                        .is_some_and(|o| o != RoundOutcome::Running) =>
            {
                let o = round.last_outcome.unwrap_or(RoundOutcome::Failed);
                let _ = writeln!(out, "Ronda terminada: {}", o.label());
                if let Some(n) = round
                    .last_note
                    .as_deref()
                    .filter(|_| o == RoundOutcome::Failed)
                {
                    let _ = writeln!(out, "  {n}");
                }
                return if o == RoundOutcome::Failed {
                    Err("la ronda falló".into())
                } else {
                    Ok(())
                };
            }
            _ => {}
        }
    }
}

/// Opciones de `omabot ronda config`.
#[derive(Debug, Default, PartialEq)]
pub struct ConfigOpts {
    pub bot: String,
    pub enabled: Option<bool>,
    pub interval_min: Option<u32>,
    pub hours: Option<(String, String)>,
    /// `Some(None)`: la zona del sistema.
    pub tz: Option<Option<String>>,
    pub watch: Option<String>,
}

pub fn parse_config(args: &[String]) -> Res<ConfigOpts> {
    let mut o = ConfigOpts::default();
    let mut bot = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |flag: &str| -> Res<String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("falta el valor de {flag}"))
        };
        match a.as_str() {
            "--on" => o.enabled = Some(true),
            "--off" => o.enabled = Some(false),
            "--cada" => {
                let v = val(a)?;
                o.interval_min = Some(v.parse().map_err(|_| format!("minutos inválidos: {v}"))?);
            }
            "--horas" => {
                let v = val(a)?;
                let (from, to) = v
                    .split_once('-')
                    .ok_or_else(|| format!("horas «{v}»: usa DESDE-HASTA, p. ej. 09:00-21:00"))?;
                o.hours = Some((from.trim().to_owned(), to.trim().to_owned()));
            }
            "--zona" => o.tz = Some(Some(val(a)?)),
            "--zona-sistema" => o.tz = Some(None),
            "--vigila" => o.watch = Some(val(a)?),
            "--vigila-fichero" => {
                let path = val(a)?;
                o.watch = Some(
                    std::fs::read_to_string(&path).map_err(|e| format!("leyendo {path}: {e}"))?,
                );
            }
            "--sin-vigilar" => o.watch = Some(String::new()),
            other if other.starts_with('-') => return Err(format!("opción desconocida: {other}")),
            other if bot.is_none() => bot = Some(other.to_owned()),
            other => return Err(format!("argumento de más: {other}")),
        }
    }
    o.bot = bot.ok_or("uso: omabot ronda config BOT [--on|--off] [--cada MIN] …")?;
    Ok(o)
}

impl ConfigOpts {
    /// Aplica las opciones sobre la configuración actual.
    pub fn apply(&self, mut c: RoundConfig) -> RoundConfig {
        if let Some(e) = self.enabled {
            c.enabled = e;
        }
        if let Some(m) = self.interval_min {
            c.interval_min = m;
        }
        if let Some((from, to)) = &self.hours {
            c.active_from = from.clone();
            c.active_to = to.clone();
        }
        if let Some(tz) = &self.tz {
            c.tz = tz.clone();
        }
        c
    }
}

fn cmd_config(args: &[String]) -> Res<()> {
    let o = parse_config(args)?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &o.bot)?;
    let current = match c.request(Request::GetRound { bot_id: bot.id })? {
        Reply::Round { round } => round,
        other => return Err(unexpected(&other)),
    };
    let round = match c.request(Request::SetRound {
        bot_id: bot.id,
        config: o.apply(current.config.clone()),
        watch: o.watch.clone(),
        watch_base: None,
    })? {
        Reply::Round { round } => round,
        other => return Err(unexpected(&other)),
    };
    println!("{}", round_text(&round, &bot.name, now_ms()));
    Ok(())
}

// ───────────────────────────── Sugerencias ─────────────────────────────

pub fn cmd_suggestions(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("ver") => cmd_show_suggestion(&args[1..]),
        Some("aceptar") => cmd_decide(&args[1..], true),
        Some("descartar") => cmd_decide(&args[1..], false),
        _ => cmd_list(args),
    }
}

fn list(c: &mut Conn, all: bool) -> Res<Vec<Suggestion>> {
    match c.request(Request::ListSuggestions { all })? {
        Reply::Suggestions { suggestions } => Ok(suggestions),
        other => Err(unexpected(&other)),
    }
}

pub fn suggestion_text(s: &Suggestion, names: &HashMap<BotId, String>, now: i64) -> String {
    let name = |id: &BotId| names.get(id).cloned().unwrap_or_else(|| id.to_string());
    let mut out = format!(
        "{}  [{}] {}  (de {}, {}{})",
        short_id(&s.id),
        s.kind.label(),
        s.title,
        name(&s.bot_id),
        relative(s.created_at_ms, now),
        if s.from_round { ", en una ronda" } else { "" }
    );
    if let Some(t) = &s.target_bot_id {
        out.push_str(&format!("\n    para {}", name(t)));
    }
    if !s.detail.is_empty() {
        for l in s.detail.lines() {
            out.push_str(&format!("\n    {l}"));
        }
    }
    if s.state != SuggestionState::Pending {
        out.push_str(&format!("\n    {}", s.state.as_str()));
        if let Some(r) = &s.result {
            out.push_str(&format!(": {r}"));
        }
    }
    out
}

fn cmd_list(args: &[String]) -> Res<()> {
    let (mut all, mut json) = (false, false);
    for a in args {
        match a.as_str() {
            "--todas" | "--all" => all = true,
            "--json" => json = true,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let items = list(&mut c, all)?;
    let mut out = std::io::stdout().lock();
    if json {
        for s in &items {
            let _ = out.write_all(to_line(s).as_bytes());
        }
        return Ok(());
    }
    if items.is_empty() {
        let _ = writeln!(out, "No hay sugerencias pendientes.");
        return Ok(());
    }
    let names = c.bot_names()?;
    let now = now_ms();
    for s in &items {
        let _ = writeln!(out, "{}", suggestion_text(s, &names, now));
    }
    Ok(())
}

pub(crate) fn skill_preview(draft: &omabot_proto::SkillDraft) -> String {
    let mut out = format!("Skill «{}»\n", draft.name);
    if let Some(previous) = &draft.previous {
        out.push_str("Cambios en SKILL.md (− anterior, + propuesto):\n");
        for (old, new) in [
            (&previous.description, &draft.description),
            (&previous.body, &draft.body),
        ] {
            if old != new {
                for (prefix, text) in [("- ", old), ("+ ", new)] {
                    for line in text.lines() {
                        out.push_str(&format!("{prefix}{line}\n"));
                    }
                }
            }
        }
    }
    out.push_str(&format!("{}\n\n{}", draft.description, draft.body));
    out
}

fn find_suggestion<'a>(items: &'a [Suggestion], reference: &str) -> Res<&'a Suggestion> {
    let r = reference.trim().to_ascii_lowercase();
    let matches: Vec<&Suggestion> = items
        .iter()
        .filter(|s| {
            s.id.to_string() == r || (r.len() >= 4 && s.id.simple().to_string().ends_with(&r))
        })
        .collect();
    match matches.as_slice() {
        [s] => Ok(s),
        [] => Err(format!("no hay ninguna sugerencia pendiente «{reference}»")),
        _ => Err(format!("«{reference}» es ambiguo: usa el id completo")),
    }
}

fn cmd_show_suggestion(args: &[String]) -> Res<()> {
    let [reference] = args else {
        return Err("uso: omabot sugerencias ver ID".into());
    };
    let mut c = Conn::open()?;
    let items = list(&mut c, false)?;
    let suggestion = find_suggestion(&items, reference)?;
    println!("{}", suggestion_text(suggestion, &c.bot_names()?, now_ms()));
    if let Some(skill) = &suggestion.skill {
        println!("\n{}", skill_preview(skill));
    }
    Ok(())
}

fn cmd_decide(args: &[String], accept: bool) -> Res<()> {
    let verb = if accept { "aceptar" } else { "descartar" };
    let [reference] = args else {
        return Err(format!("uso: omabot sugerencias {verb} ID"));
    };
    let mut c = Conn::open()?;
    let items = list(&mut c, false)?;
    let id = find_suggestion(&items, reference)?.id;
    let req = if accept {
        Request::AcceptSuggestion { id }
    } else {
        Request::RejectSuggestion { id }
    };
    match c.request(req)? {
        Reply::Suggestion { suggestion } => {
            match suggestion.result.as_deref() {
                Some(r) if accept => println!("Aceptada: {r}"),
                _ if accept => println!("Aceptada"),
                _ => println!("Descartada: no se volverá a ofrecer en unos días"),
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn config_options() {
        let o = parse_config(&a(&[
            "Coordi",
            "--on",
            "--cada",
            "30",
            "--horas",
            "08:00-20:00",
            "--zona",
            "Europe/Madrid",
            "--vigila",
            "Mira el canal de soporte",
        ]))
        .unwrap();
        assert_eq!(o.bot, "Coordi");
        let c = o.apply(RoundConfig::defaults_for(false));
        assert!(c.enabled);
        assert_eq!(c.interval_min, 30);
        assert_eq!(
            (c.active_from.as_str(), c.active_to.as_str()),
            ("08:00", "20:00")
        );
        assert_eq!(c.tz.as_deref(), Some("Europe/Madrid"));
        assert_eq!(o.watch.as_deref(), Some("Mira el canal de soporte"));
        let off = parse_config(&a(&["Pixel", "--off", "--zona-sistema", "--sin-vigilar"])).unwrap();
        let c = off.apply(RoundConfig {
            tz: Some("UTC".into()),
            ..RoundConfig::defaults_for(true)
        });
        assert!(!c.enabled && c.tz.is_none());
        assert_eq!(off.watch.as_deref(), Some(""));
        assert!(parse_config(&a(&["--on"])).is_err());
        assert!(parse_config(&a(&["X", "--horas", "9"])).is_err());
        assert!(parse_config(&a(&["X", "--raro"])).is_err());
    }
}
