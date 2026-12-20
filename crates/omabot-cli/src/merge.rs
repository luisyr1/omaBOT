//! `omabot merge TAREA`: el PR listo de una tarea y la aprobación humana del merge, ligada a la
//! cabecera que se ha revisado (#68).

use std::io::{BufRead, IsTerminal, Write};

use omabot_proto::{
    MergeApproval, MergeOutcomeKind, MergeReadiness, MergeRequestState, Reply, Request, now_ms,
    short_sha, to_line,
};

use crate::routines::relative;
use crate::{Conn, Res, find_task, short_id, unexpected};

#[derive(Debug)]
struct Opts {
    reference: String,
    sha: Option<String>,
    yes: bool,
    json: bool,
}

const USAGE: &str = "uso: omabot merge TAREA [--sha SHA] [--si] [--json]";
const HELP: &str = "Fusiona el PR listo asociado a una tarea, tras aprobación humana.\n\n\
Uso: omabot merge TAREA [opciones]\n\n\
Opciones:\n\
  --sha SHA   Aprobar solo si coincide con esta cabecera (4–40 caracteres hexadecimales)\n\
  --si        Confirmar el merge sin pregunta interactiva\n\
  --json      Mostrar solo el estado JSON; no aprueba ningún merge\n\
  -h, --help  Mostrar esta ayuda\n\n\
También puede usarse: omabot merge help";

fn is_help(args: &[String]) -> bool {
    args.len() == 1 && matches!(args[0].as_str(), "-h" | "--help" | "help")
}

fn valid_sha(sha: &str) -> bool {
    (4..=40).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse(args: &[String]) -> Res<Opts> {
    let usage = USAGE;
    let mut reference = None;
    let mut sha = None;
    let mut yes = false;
    let mut json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sha" => {
                if sha.is_some() {
                    return Err("--sha solo puede indicarse una vez".into());
                }
                let value = it
                    .next()
                    .ok_or_else(|| format!("falta el SHA tras --sha; {usage}"))?;
                if value.starts_with('-') || !valid_sha(value) {
                    return Err(
                        "SHA no válido: debe tener entre 4 y 40 caracteres hexadecimales".into(),
                    );
                }
                sha = Some(value.clone());
            }
            value if value.starts_with("--sha=") => {
                if sha.is_some() {
                    return Err("--sha solo puede indicarse una vez".into());
                }
                let value = &value[6..];
                if !valid_sha(value) {
                    return Err(
                        "SHA no válido: debe tener entre 4 y 40 caracteres hexadecimales".into(),
                    );
                }
                sha = Some(value.to_owned());
            }
            "--si" | "--sí" | "--yes" | "-y" => yes = true,
            "--json" => json = true,
            other if other.starts_with('-') => {
                return Err(format!("opción desconocida; {usage}"));
            }
            other if reference.is_none() => reference = Some(other.to_owned()),
            _ => return Err(format!("sobra un argumento; {usage}")),
        }
    }
    if json && (yes || sha.is_some()) {
        return Err(
            "--json solo muestra el estado y no se puede combinar con --si ni --sha".into(),
        );
    }
    let reference = reference.ok_or_else(|| format!("falta la tarea; {usage}"))?;
    if reference.trim().is_empty() {
        return Err("la referencia de tarea no puede estar vacía".into());
    }
    Ok(Opts {
        reference,
        sha,
        yes,
        json,
    })
}

pub fn cmd_merge(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{HELP}");
        return Ok(());
    }
    let o = parse(args)?;
    let mut c = Conn::open()?;
    let tasks = match c.request(Request::ListTasks {
        state: None,
        bot_id: None,
    })? {
        Reply::Tasks { tasks } => tasks,
        other => return Err(unexpected(&other)),
    };
    let task = find_task(&tasks, &o.reference)?.clone();
    let r = match c.request(Request::MergeReadiness { task_id: task.id })? {
        Reply::MergeReadiness { readiness } => *readiness,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if o.json {
        let _ = out.write_all(to_line(&r).as_bytes());
        return Ok(());
    }
    let _ = writeln!(out, "{}  {}", short_id(&task.id), task.title);
    let _ = writeln!(out, "{}", readiness_text(&r, now_ms()));
    if r.merged {
        return Ok(());
    }
    if !r.ready {
        let blockers = blocker_summary(&r.blockers);
        return Err(format!(
            "el PR #{} no está listo para fusionar: {blockers}",
            r.pr_number
        ));
    }
    let sha = o.sha.clone().unwrap_or_else(|| r.head_sha.clone());
    if !r
        .head_sha
        .to_ascii_lowercase()
        .starts_with(&sha.to_ascii_lowercase())
    {
        // Se manda igual: el daemon lo niega y queda apuntado.
        let _ = writeln!(
            out,
            "Ojo: has revisado {} y la cabecera ahora es {}.",
            short_sha(&sha),
            short_sha(&r.head_sha)
        );
    }
    if !o.yes {
        if !std::io::stdin().is_terminal() {
            return Err("sin terminal para confirmar: añade --si para aprobar el merge".into());
        }
        let _ = write!(
            out,
            "¿Apruebas el merge del PR #{} en {}? Escribe «si» para confirmar: ",
            r.pr_number,
            short_sha(&sha)
        );
        let _ = out.flush();
        let mut answer = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(
            answer.trim().to_lowercase().as_str(),
            "si" | "sí" | "s" | "yes"
        ) {
            let _ = writeln!(out, "No se fusiona nada.");
            return Ok(());
        }
    }
    let approval = match c.request(Request::ApproveMerge {
        task_id: task.id,
        head_sha: sha,
    })? {
        Reply::MergeApproved { approval } => approval,
        other => return Err(unexpected(&other)),
    };
    let _ = writeln!(out, "{}", approval_text(&approval, now_ms()));
    Ok(())
}

fn blocker_summary(blockers: &[String]) -> String {
    if blockers.is_empty() {
        "el daemon no indicó el motivo".into()
    } else {
        blockers.join(", ")
    }
}

/// El PR para la persona: cabecera, CI, lo que lo bloquea, el resumen del Coordinador y las
/// aprobaciones.
pub fn readiness_text(r: &MergeReadiness, now: i64) -> String {
    let mut s = format!(
        "PR #{} · {}\n{}\nRama {} → {} · cabecera {}\nCI {} · {} · {}",
        r.pr_number,
        r.pr_title,
        r.pr_url,
        r.head,
        r.base,
        short_sha(&r.head_sha),
        r.ci.label(),
        if r.conflicts {
            "con conflictos"
        } else {
            "sin conflictos"
        },
        if r.changes_requested {
            "con cambios pedidos"
        } else {
            "sin cambios pedidos"
        }
    );
    if r.merged {
        s.push_str("\nYa está fusionado.");
    } else if r.ready {
        s.push_str("\nListo para fusionar.");
    } else {
        s.push_str(&format!(
            "\nNo está listo: {}.",
            blocker_summary(&r.blockers)
        ));
    }
    if let Some(q) = &r.request {
        let state = match q.state {
            MergeRequestState::Open => "abierta",
            MergeRequestState::Invalidated => "anulada",
            MergeRequestState::Approved => "aprobada",
        };
        s.push_str(&format!(
            "\nSolicitud de merge {} en {}",
            state,
            short_sha(&q.head_sha)
        ));
        if let Some(summary) = &q.summary {
            s.push_str("\n\nResumen del Coordinador:");
            for line in summary.lines() {
                s.push_str(&format!("\n  {line}"));
            }
        }
    }
    if !r.approvals.is_empty() {
        s.push_str("\n\nAprobaciones:");
        for a in &r.approvals {
            s.push_str(&format!("\n  {}", approval_text(a, now)));
        }
    }
    s
}

pub fn approval_text(a: &MergeApproval, now: i64) -> String {
    let what = match a.outcome {
        MergeOutcomeKind::Merged => "fusionado",
        MergeOutcomeKind::Queued => "en la cola de merge de la forja",
        MergeOutcomeKind::Refused => "negado",
        MergeOutcomeKind::Failed => "ha fallado",
    };
    let mut s = format!(
        "{} · {} · {what} ({}, {})",
        relative(a.created_at_ms, now),
        short_sha(&a.head_sha),
        a.approved_by,
        a.repo
    );
    if let Some(d) = &a.detail {
        s.push_str(&format!(": {d}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::MergeCi;
    use omabot_proto::{MergeApprovalId, TaskId};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_options() {
        let o = parse(&s(&["abcd1234", "--sha", "deadbee", "--si"])).unwrap();
        assert_eq!(o.reference, "abcd1234");
        assert_eq!(o.sha.as_deref(), Some("deadbee"));
        assert!(o.yes && !o.json);
        assert!(parse(&s(&["--sha"])).is_err());
        assert!(parse(&s(&[])).is_err());
        assert!(parse(&s(&["a", "b"])).is_err());
        assert!(parse(&s(&["a", "--fuerza"])).is_err());
    }

    #[test]
    fn parse_errors_do_not_echo_untrusted_arguments() {
        let option = "--desconocida\n\x1b[2Jmensaje falsificado";
        let error = parse(&s(&["t", option])).unwrap_err();
        assert!(error.starts_with("opción desconocida;"), "{error:?}");
        assert!(!error.contains(option), "{error:?}");
        assert!(!error.contains("mensaje falsificado"), "{error:?}");

        let extra = "valor\n\x1b[2Jmensaje falsificado";
        let error = parse(&s(&["t", extra])).unwrap_err();
        assert!(error.starts_with("sobra un argumento;"), "{error:?}");
        assert!(!error.contains(extra), "{error:?}");
        assert!(!error.contains("mensaje falsificado"), "{error:?}");
    }

    #[test]
    fn help_and_validation_are_pure() {
        assert!(is_help(&s(&["-h"])));
        assert!(is_help(&s(&["--help"])));
        assert!(is_help(&s(&["help"])));
        assert!(HELP.contains("--json") && HELP.contains("no aprueba ningún merge"));
        assert!(
            parse(&s(&[" "]))
                .unwrap_err()
                .contains("no puede estar vacía")
        );
        for args in [
            vec!["t", "--sha", ""],
            vec!["t", "--sha", "--si"],
            vec!["t", "--sha", "xyz!"],
            vec!["t", "--sha", "abc"],
            vec!["t", "--sha", "01234567890123456789012345678901234567890"],
            vec!["t", "--sha", "abcd", "--sha", "abcd"],
            vec!["t", "--json", "--si"],
            vec!["t", "--json", "--sha", "abcd"],
        ] {
            assert!(parse(&s(&args)).is_err(), "args: {args:?}");
        }
        assert_eq!(
            parse(&s(&["t", "--sha=ABCD"])).unwrap().sha.as_deref(),
            Some("ABCD")
        );
    }

    #[test]
    fn readiness_reads_well() {
        let task_id = TaskId::nil();
        let r = MergeReadiness {
            task_id,
            repo: "equipo/proyecto".into(),
            pr_number: 7,
            pr_url: "https://forja.example/equipo/proyecto/pulls/7".into(),
            pr_title: "Saludo".into(),
            head: "bot/saludo".into(),
            base: "main".into(),
            head_sha: "abcdef0123".into(),
            draft: false,
            merged: false,
            open: true,
            ci: MergeCi::Failure,
            conflicts: false,
            changes_requested: false,
            ready: false,
            blockers: vec!["la CI de la cabecera está en rojo".into()],
            jobs: None,
            test_report: None,
            review_count: None,
            review: None,
            behind: None,
            behind_by: None,
            conflicts_known: None,
            limitations: None,
            request: None,
            approvals: vec![MergeApproval {
                id: MergeApprovalId::nil(),
                task_id,
                repo: "equipo/proyecto".into(),
                pr_number: 7,
                head_sha: "0123456789".into(),
                approved_by: "omabot-cli".into(),
                outcome: MergeOutcomeKind::Refused,
                detail: Some("la cabecera ha cambiado".into()),
                created_at_ms: 0,
            }],
        };
        let text = readiness_text(&r, 0);
        assert!(text.contains("PR #7 · Saludo"), "{text}");
        assert!(text.contains("cabecera abcdef0"), "{text}");
        assert!(text.contains("CI en rojo"), "{text}");
        assert!(text.contains("No está listo: la CI"), "{text}");
        assert!(text.contains("0123456 · negado (omabot-cli"), "{text}");
        let mut no_blockers = r.clone();
        no_blockers.blockers.clear();
        let text = readiness_text(&no_blockers, 0);
        assert!(!text.contains("No está listo: ."), "{text}");
        assert!(
            text.contains("No está listo: el daemon no indicó el motivo."),
            "{text}"
        );
        let mut ready = r.clone();
        ready.ready = true;
        assert!(readiness_text(&ready, 0).contains("Listo para fusionar."));
        let mut merged = r.clone();
        merged.merged = true;
        assert!(readiness_text(&merged, 0).contains("Ya está fusionado."));
        let mut requested = r;
        requested.request = Some(omabot_proto::MergeRequest {
            task_id,
            pr_number: 7,
            head_sha: "abcdef0123".into(),
            state: MergeRequestState::Open,
            summary_message_id: None,
            summary: Some("Revisado por el Coordinador".into()),
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        let text = readiness_text(&requested, 0);
        assert!(text.contains("Solicitud de merge abierta"), "{text}");
        assert!(
            text.contains("Resumen del Coordinador:\n  Revisado por el Coordinador"),
            "{text}"
        );
    }
}
