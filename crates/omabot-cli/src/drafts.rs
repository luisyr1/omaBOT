//! `omabot borradores …`: lo que un bot enviaría en nombre de la persona (#346).

use std::io::{Read, Write};

use omabot_proto::{Draft, DraftState, Reply, Request, now_ms, to_line};

use crate::routines::relative;
use crate::{Conn, Res, short_id, unexpected};

pub fn cmd_drafts(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("enviar") => cmd_send(&args[1..]),
        Some("descartar") => cmd_discard(&args[1..]),
        _ => cmd_list(args),
    }
}

fn list(c: &mut Conn, all: bool) -> Res<Vec<Draft>> {
    match c.request(Request::ListDrafts { all })? {
        Reply::Drafts { drafts } => Ok(drafts),
        other => Err(unexpected(&other)),
    }
}

fn find(c: &mut Conn, reference: &str) -> Res<Draft> {
    let r = reference.trim().to_ascii_lowercase();
    let items = list(c, false)?;
    let matches: Vec<&Draft> = items
        .iter()
        .filter(|d| {
            d.id.to_string() == r || (r.len() >= 4 && d.id.simple().to_string().ends_with(&r))
        })
        .collect();
    match matches.as_slice() {
        [d] => Ok((*d).clone()),
        [] => Err(format!("no hay ningún borrador abierto «{reference}»")),
        _ => Err(format!("«{reference}» es ambiguo: usa el id completo")),
    }
}

fn draft_text(d: &Draft, bot: &str, now: i64) -> String {
    let mut out = format!(
        "{}  [{}] {}  (de {bot}, {}{})",
        short_id(&d.id),
        d.kind.label(),
        d.target,
        relative(d.created_at_ms, now),
        d.origin
            .map(|o| format!(", turno de {}", o.label()))
            .unwrap_or_default()
    );
    if !d.title.is_empty() {
        out.push_str(&format!("\n    Título: {}", d.title));
    }
    for l in d.body.lines() {
        out.push_str(&format!("\n    {l}"));
    }
    if d.state != DraftState::Pending {
        out.push_str(&format!("\n    {}", d.state.as_str()));
        if let Some(r) = &d.result {
            out.push_str(&format!(": {r}"));
        }
    }
    out
}

fn cmd_list(args: &[String]) -> Res<()> {
    let (mut all, mut json) = (false, false);
    for a in args {
        match a.as_str() {
            "--todos" | "--all" => all = true,
            "--json" => json = true,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let items = list(&mut c, all)?;
    let mut out = std::io::stdout().lock();
    if json {
        for d in &items {
            let _ = out.write_all(to_line(d).as_bytes());
        }
        return Ok(());
    }
    if items.is_empty() {
        let _ = writeln!(out, "No hay borradores pendientes.");
        return Ok(());
    }
    let names = c.bot_names()?;
    let now = now_ms();
    for d in &items {
        let bot = names
            .get(&d.bot_id)
            .cloned()
            .unwrap_or_else(|| d.bot_id.to_string());
        let _ = writeln!(out, "{}", draft_text(d, &bot, now));
    }
    Ok(())
}

/// `enviar ID [--titulo T] [--texto-stdin]`: sin `--texto-stdin`, el texto que se ve en
/// `omabot borradores` (el guardado); con él, el que llegue por la entrada estándar.
fn cmd_send(args: &[String]) -> Res<()> {
    let mut reference = None;
    let mut title = None;
    let mut stdin = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--titulo" | "--título" => {
                title = Some(it.next().ok_or("falta el título tras --titulo")?.clone())
            }
            "--texto-stdin" => stdin = true,
            other if reference.is_none() => reference = Some(other.to_owned()),
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let reference =
        reference.ok_or("uso: omabot borradores enviar ID [--titulo T] [--texto-stdin]")?;
    let mut c = Conn::open()?;
    let d = find(&mut c, &reference)?;
    let body = if stdin {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("no se pudo leer la entrada: {e}"))?;
        s
    } else {
        d.body.clone()
    };
    let req = Request::SendDraft {
        id: d.id,
        title: title.unwrap_or_else(|| d.title.clone()),
        body,
    };
    match c.request(req)? {
        Reply::Draft { draft } => {
            println!("Enviado: {}", draft.result.unwrap_or_default());
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_discard(args: &[String]) -> Res<()> {
    let [reference] = args else {
        return Err("uso: omabot borradores descartar ID".into());
    };
    let mut c = Conn::open()?;
    let d = find(&mut c, reference)?;
    match c.request(Request::DiscardDraft { id: d.id })? {
        Reply::Draft { .. } => {
            println!("Descartado: no se envía nada");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}
