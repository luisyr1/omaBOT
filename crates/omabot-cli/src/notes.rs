//! `omabot notas TAREA …`: el diff de una tarea y las notas por línea para su bot (#311).

use std::collections::HashMap;
use std::io::Write;

use omabot_proto::{
    DiffFileStatus, DiffNote, DiffSide, HunkLineKind, Reply, Request, Task, TaskDiff, now_ms,
    to_line,
};

use crate::routines::relative;
use crate::{Conn, Res, find_task, free_word, short_id, unexpected};

pub fn cmd_notes(args: &[String]) -> Res<()> {
    let Some((reference, rest)) = args.split_first() else {
        return Err("falta la tarea. Uso: omabot notas TAREA [diff|nueva|borrar|enviar]".into());
    };
    if reference.starts_with('-') {
        return Err(format!(
            "falta la tarea antes de «{reference}». Uso: omabot notas TAREA …"
        ));
    }
    let mut c = Conn::open()?;
    let tasks = match c.request(Request::ListTasks {
        state: None,
        bot_id: None,
    })? {
        Reply::Tasks { tasks } => tasks,
        other => return Err(unexpected(&other)),
    };
    let task = find_task(&tasks, reference)?.clone();
    match rest.first().map(String::as_str) {
        Some("diff") => cmd_diff(&mut c, &task, &rest[1..]),
        Some("nueva" | "add") => cmd_add(&mut c, &task, &rest[1..]),
        Some("borrar" | "rm") => cmd_delete(&mut c, &task, &rest[1..]),
        Some("enviar" | "send") => cmd_send(&mut c, &task, &rest[1..]),
        Some("lista" | "list") => cmd_list(&mut c, &task, &rest[1..]),
        _ => cmd_list(&mut c, &task, rest),
    }
}

fn list(c: &mut Conn, task: &Task) -> Res<Vec<DiffNote>> {
    match c.request(Request::ListDiffNotes { task_id: task.id })? {
        Reply::DiffNotes { notes } => Ok(notes),
        other => Err(unexpected(&other)),
    }
}

fn json_flag(args: &[String], cmd: &str) -> Res<bool> {
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            other => return Err(format!("sobra «{other}»: uso: omabot notas TAREA {cmd}")),
        }
    }
    Ok(json)
}

/// Una nota legible: id corto, sitio, estado y texto.
pub fn note_text(n: &DiffNote, now: i64) -> String {
    let side = match n.side {
        DiffSide::New => "",
        DiffSide::Old => " (lado viejo)",
    };
    let state = match n.sent_at_ms {
        Some(at) => format!("enviada {}", relative(at, now)),
        None => "pendiente".to_owned(),
    };
    let stale = if n.outdated { " · DESFASADA" } else { "" };
    let mut s = format!(
        "{}  {}:{}{side} · {state}{stale}",
        short_id(&n.id),
        n.path,
        n.line
    );
    if !n.line_text.is_empty() {
        s.push_str(&format!("\n    │ {}", n.line_text.trim_end()));
    }
    for line in n.body.lines() {
        s.push_str(&format!("\n    {line}"));
    }
    s
}

fn cmd_list(c: &mut Conn, task: &Task, args: &[String]) -> Res<()> {
    let json = json_flag(args, "[--json]")?;
    let notes = list(c, task)?;
    let mut out = std::io::stdout().lock();
    if json {
        for n in &notes {
            let _ = out.write_all(to_line(n).as_bytes());
        }
        return Ok(());
    }
    let _ = writeln!(out, "{}  {}", short_id(&task.id), task.title);
    if notes.is_empty() {
        let _ = writeln!(
            out,
            "Sin notas. Mira el diff con `omabot notas TAREA diff` y apunta una con `nueva`."
        );
        return Ok(());
    }
    let now = now_ms();
    for n in &notes {
        let _ = writeln!(out, "{}", note_text(n, now));
    }
    let pending = notes.iter().filter(|n| n.is_pending()).count();
    if pending > 0 {
        let _ = writeln!(
            out,
            "{pending} pendientes: mándalas al bot con `omabot notas TAREA enviar`."
        );
    }
    Ok(())
}

/// El diff con números de línea (viejo y nuevo) y las notas debajo de su línea.
pub fn diff_text(d: &TaskDiff, notes: &[DiffNote]) -> String {
    let short = |s: &str| s.get(..7).unwrap_or(s).to_owned();
    let mut out = format!(
        "Contra {} ({}) · HEAD {} · {} ficheros sin confirmar\n",
        d.base_ref,
        short(&d.base_sha),
        short(&d.head_sha),
        d.uncommitted
    );
    if d.files.is_empty() {
        out.push_str("Sin cambios.\n");
        return out;
    }
    let mut by_line: HashMap<(&str, DiffSide, u32), Vec<&DiffNote>> = HashMap::new();
    for n in notes {
        by_line
            .entry((n.path.as_str(), n.side, n.line))
            .or_default()
            .push(n);
    }
    for f in &d.files {
        let tag = match f.status {
            DiffFileStatus::Added => "A",
            DiffFileStatus::Modified => "M",
            DiffFileStatus::Deleted => "D",
            DiffFileStatus::Renamed => "R",
        };
        let from = f
            .old_path
            .as_deref()
            .map(|o| format!("{o} → "))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n{tag} {from}{} (+{} −{})",
            f.path, f.additions, f.deletions
        ));
        if f.binary {
            out.push_str(" · binario\n");
            continue;
        }
        if f.truncated {
            out.push_str(" · demasiado grande: sin trozos\n");
            continue;
        }
        out.push('\n');
        let old_path = f.old_path.as_deref().unwrap_or(&f.path);
        for h in &f.hunks {
            out.push_str(&format!("  {}\n", h.header));
            for l in &h.lines {
                let num = |n: Option<u32>| n.map(|n| format!("{n:>5}")).unwrap_or(" ".repeat(5));
                let sign = match l.kind {
                    HunkLineKind::Add => '+',
                    HunkLineKind::Del => '-',
                    HunkLineKind::Context => ' ',
                };
                out.push_str(&format!(
                    "{} {} {sign} {}\n",
                    num(l.old),
                    num(l.new),
                    l.text
                ));
                let mut here: Vec<&DiffNote> = Vec::new();
                if let Some(n) = l.new {
                    here.extend(
                        by_line
                            .get(&(f.path.as_str(), DiffSide::New, n))
                            .into_iter()
                            .flatten(),
                    );
                }
                if let Some(o) = l.old {
                    here.extend(
                        by_line
                            .get(&(old_path, DiffSide::Old, o))
                            .into_iter()
                            .flatten(),
                    );
                }
                for n in here {
                    let first = n.body.lines().next().unwrap_or_default();
                    out.push_str(&format!(
                        "            ✎ {} {first}{}\n",
                        short_id(&n.id),
                        if n.is_pending() { "" } else { " (enviada)" }
                    ));
                }
            }
        }
    }
    if d.truncated {
        out.push_str("\nEl diff es grande: algunos ficheros van sin trozos.\n");
    }
    out
}

fn cmd_diff(c: &mut Conn, task: &Task, args: &[String]) -> Res<()> {
    let json = json_flag(args, "diff [--json]")?;
    let diff = match c.request(Request::TaskDiff { task_id: task.id })? {
        Reply::TaskDiff { diff } => diff,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        let _ = out.write_all(to_line(&diff).as_bytes());
        return Ok(());
    }
    let notes = list(c, task)?;
    let _ = out.write_all(diff_text(&diff, &notes).as_bytes());
    Ok(())
}

/// `RUTA:LÍNEA` → `(ruta, línea)`; la ruta puede llevar `:`.
pub fn parse_place(s: &str) -> Res<(String, u32)> {
    let (path, line) = s
        .rsplit_once(':')
        .ok_or_else(|| format!("«{s}»: se esperaba RUTA:LÍNEA (p. ej. src/main.rs:12)"))?;
    let line: u32 = line
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("«{line}» no es un número de línea"))?;
    if path.is_empty() {
        return Err(format!("«{s}»: falta la ruta"));
    }
    Ok((path.to_owned(), line))
}

fn cmd_add(c: &mut Conn, task: &Task, args: &[String]) -> Res<()> {
    let mut side = DiffSide::New;
    let mut place = None;
    let mut words = Vec::new();
    let mut rest = false;
    for a in args {
        match a.as_str() {
            _ if rest => words.push(a.clone()),
            "--" => rest = true,
            "--viejo" | "--old" => side = DiffSide::Old,
            other if place.is_none() => {
                free_word(other, "notas TAREA nueva")?;
                place = Some(parse_place(other)?);
            }
            other => {
                free_word(other, "notas TAREA nueva RUTA:LÍNEA")?;
                words.push(other.to_owned());
            }
        }
    }
    let (path, line) =
        place.ok_or("falta RUTA:LÍNEA. Uso: omabot notas TAREA nueva RUTA:LÍNEA TEXTO…")?;
    let body = words.join(" ");
    if body.trim().is_empty() {
        return Err("falta el texto de la nota".into());
    }
    let note = match c.request(Request::AddDiffNote {
        task_id: task.id,
        path,
        line,
        side,
        body,
    })? {
        Reply::DiffNote { note } => note,
        other => return Err(unexpected(&other)),
    };
    println!("{}", note_text(&note, now_ms()));
    Ok(())
}

fn cmd_delete(c: &mut Conn, task: &Task, args: &[String]) -> Res<()> {
    let [reference] = args else {
        return Err("uso: omabot notas TAREA borrar ID".into());
    };
    let r = reference.trim().to_ascii_lowercase();
    let notes = list(c, task)?;
    let matches: Vec<&DiffNote> = notes
        .iter()
        .filter(|n| n.id.to_string() == r || n.id.simple().to_string().ends_with(&r))
        .collect();
    let note = match matches.as_slice() {
        [n] => *n,
        [] => return Err(format!("la tarea no tiene ninguna nota «{reference}»")),
        _ => return Err(format!("«{reference}» es ambiguo: usa el id completo")),
    };
    match c.request(Request::DeleteDiffNote { id: note.id })? {
        Reply::DiffNoteDeleted { .. } => {
            println!("Nota {} borrada.", short_id(&note.id));
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_send(c: &mut Conn, task: &Task, args: &[String]) -> Res<()> {
    let mut words = Vec::new();
    let mut rest = false;
    for a in args {
        if rest {
            words.push(a.clone());
        } else if a == "--" {
            rest = true;
        } else {
            free_word(a, "notas TAREA enviar")?;
            words.push(a.clone());
        }
    }
    let extra = Some(words.join(" ")).filter(|e| !e.trim().is_empty());
    let sent = match c.request(Request::SendDiffNotes {
        task_id: task.id,
        extra,
    })? {
        Reply::DiffNotesSent { sent } => sent,
        other => return Err(unexpected(&other)),
    };
    let names = c.bot_names()?;
    let bot = names
        .get(&sent.bot_id)
        .cloned()
        .unwrap_or_else(|| sent.bot_id.to_string());
    let stale = sent.notes.iter().filter(|n| n.outdated).count();
    println!(
        "{} notas enviadas a {bot} en un aviso{}{}.",
        sent.notes.len(),
        if stale > 0 {
            format!(" ({stale} desfasadas)")
        } else {
            String::new()
        },
        if sent.turn_id.is_some() {
            "; ya tiene el turno"
        } else {
            ""
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{DiffFile, DiffHunk, DiffNoteId, HunkLine};

    #[test]
    fn places() {
        assert_eq!(parse_place("src/a.rs:12").unwrap(), ("src/a.rs".into(), 12));
        assert_eq!(parse_place("c:/x.rs:3").unwrap(), ("c:/x.rs".into(), 3));
        assert!(parse_place("src/a.rs").is_err());
        assert!(parse_place("src/a.rs:0").is_err());
        assert!(parse_place(":4").is_err());
    }

    #[test]
    fn diff_with_line_numbers_and_notes_under_their_line() {
        let note = DiffNote {
            id: DiffNoteId::now_v7(),
            task_id: DiffNoteId::nil(),
            path: "a.rs".into(),
            line: 2,
            side: DiffSide::New,
            body: "Renombra\nY más".into(),
            line_text: "let y = 2;".into(),
            commit_sha: "c".into(),
            diff_id: "d".into(),
            created_at_ms: 0,
            sent_at_ms: None,
            outdated: true,
        };
        let d = TaskDiff {
            task_id: DiffNoteId::nil(),
            base_ref: "main".into(),
            base_sha: "base1234567".into(),
            head_sha: "cabeza12345".into(),
            diff_id: "arbol".into(),
            uncommitted: 1,
            files: vec![
                DiffFile {
                    path: "a.rs".into(),
                    old_path: None,
                    status: DiffFileStatus::Modified,
                    additions: 1,
                    deletions: 1,
                    binary: false,
                    truncated: false,
                    hunks: vec![DiffHunk {
                        header: "@@ -1,2 +1,2 @@".into(),
                        lines: vec![
                            HunkLine {
                                kind: HunkLineKind::Context,
                                old: Some(1),
                                new: Some(1),
                                text: "fn f() {".into(),
                            },
                            HunkLine {
                                kind: HunkLineKind::Del,
                                old: Some(2),
                                new: None,
                                text: "let x = 1;".into(),
                            },
                            HunkLine {
                                kind: HunkLineKind::Add,
                                old: None,
                                new: Some(2),
                                text: "let y = 2;".into(),
                            },
                        ],
                    }],
                },
                DiffFile {
                    path: "logo.png".into(),
                    old_path: None,
                    status: DiffFileStatus::Added,
                    additions: 0,
                    deletions: 0,
                    binary: true,
                    truncated: false,
                    hunks: vec![],
                },
            ],
            truncated: false,
        };
        let text = diff_text(&d, std::slice::from_ref(&note));
        assert!(
            text.starts_with("Contra main (base123) · HEAD cabeza1 · 1 ficheros"),
            "{text}"
        );
        assert!(text.contains("M a.rs (+1 −1)\n"), "{text}");
        assert!(text.contains("    1     1   fn f() {\n"), "{text}");
        assert!(text.contains("    2       - let x = 1;\n"), "{text}");
        assert!(
            text.contains(&format!(
                "          2 + let y = 2;\n            ✎ {} Renombra\n",
                short_id(&note.id)
            )),
            "{text}"
        );
        assert!(text.contains("A logo.png (+0 −0) · binario"), "{text}");
        let listed = note_text(&note, 0);
        assert!(
            listed.contains("a.rs:2 · pendiente · DESFASADA"),
            "{listed}"
        );
        assert!(listed.ends_with("    Renombra\n    Y más"), "{listed}");
    }
}
