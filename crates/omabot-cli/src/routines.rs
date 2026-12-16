//! `omabot rutinas …`: rutinas de los bots (#145, #146, #147).

use std::collections::HashMap;
use std::io::Write;

use omabot_proto::{
    BotId, BotProposalState, EventFilter, Precheck, Reply, Request, Routine, RoutineEventKind,
    RoutineProposal, RoutineRun, RoutineSession, RoutineSpec, RoutineTrigger, TaskState, now_ms,
    to_line,
};

use crate::{Conn, Res, bot_by_ref, short_id, unexpected};

pub fn cmd_routines(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("crear") => cmd_create(&args[1..]),
        Some("activar") => cmd_enable(&args[1..], true),
        Some("desactivar") => cmd_enable(&args[1..], false),
        Some("borrar") => cmd_delete(&args[1..]),
        Some("ejecutar") => cmd_run(&args[1..]),
        Some("historial") => cmd_runs(&args[1..]),
        Some("propuestas") => cmd_proposals(&args[1..]),
        Some("aceptar") => cmd_decide(&args[1..], true),
        Some("rechazar") => cmd_decide(&args[1..], false),
        _ => cmd_list(args),
    }
}

fn list(c: &mut Conn, bot_id: Option<BotId>) -> Res<Vec<Routine>> {
    match c.request(Request::ListRoutines { bot_id })? {
        Reply::Routines { routines } => Ok(routines),
        other => Err(unexpected(&other)),
    }
}

/// «en 2 h 5 min», «hace 3 min».
pub fn relative(ms: i64, now: i64) -> String {
    let d = (ms - now).abs() / 1000;
    let span = if d < 60 {
        format!("{d} s")
    } else if d < 3600 {
        format!("{} min", d / 60)
    } else if d < 86_400 {
        format!("{} h {} min", d / 3600, (d % 3600) / 60)
    } else {
        format!("{} d {} h", d / 86_400, (d % 86_400) / 3600)
    };
    if ms >= now {
        format!("en {span}")
    } else {
        format!("hace {span}")
    }
}

pub fn routine_text(r: &Routine, names: &HashMap<BotId, String>, now: i64) -> String {
    let bot = names
        .get(&r.bot_id)
        .cloned()
        .unwrap_or_else(|| r.bot_id.to_string());
    let mut s = format!(
        "{}  {}  ({bot}){}\n    {}",
        short_id(&r.id),
        r.name,
        if r.enabled { "" } else { " · desactivada" },
        r.trigger.describe()
    );
    if let Some(p) = &r.precheck {
        s.push_str(&format!(", solo {}", p.describe()));
    }
    if r.session == RoutineSession::Fresh {
        s.push_str(", en una sesión nueva cada vez");
    }
    if let Some(u) = r.until_ms {
        s.push_str(&format!("\n    hasta: {}", relative(u, now)));
    }
    if let Some(n) = r.max_runs {
        s.push_str(&format!("\n    como mucho {n} ejecuciones"));
    }
    if r.engine.is_some() || r.model.is_some() {
        s.push_str(&format!(
            "\n    motor: {}, modelo: {}",
            r.engine.as_deref().unwrap_or("el del bot"),
            r.model.as_deref().unwrap_or("el de siempre")
        ));
    }
    if let Some(t) = &r.tools {
        s.push_str(&format!(
            "\n    herramientas: {}",
            if t.is_empty() {
                "ninguna".to_owned()
            } else {
                t.join(", ")
            }
        ));
    }
    if r.paused_by_failures() {
        s.push_str(&format!(
            "\n    pausada sola tras {} fallos seguidos: actívala cuando lo arregles",
            r.fail_streak
        ));
    } else if r.fail_streak > 0 {
        s.push_str(&format!("\n    {} fallos seguidos", r.fail_streak));
    }
    if let Some(n) = r.next_run_ms {
        s.push_str(&format!("\n    próxima: {}", relative(n, now)));
    }
    if let (Some(at), Some(st)) = (r.last_run_ms, r.last_status) {
        s.push_str(&format!(
            "\n    última: {} ({})",
            relative(at, now),
            st.label()
        ));
    }
    if r.created_by.is_some() {
        let who = r
            .created_by
            .and_then(|b| names.get(&b).cloned())
            .unwrap_or_default();
        s.push_str(&format!("\n    creada por el bot {who}"));
    }
    s
}

fn cmd_list(args: &[String]) -> Res<()> {
    let mut json = false;
    let mut bot = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--bot" => bot = Some(it.next().ok_or("falta el bot tras --bot")?.clone()),
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let bot_id = match bot {
        Some(b) => Some(bot_by_ref(&mut c, &b)?.id),
        None => None,
    };
    let routines = list(&mut c, bot_id)?;
    let mut out = std::io::stdout().lock();
    if json {
        for r in &routines {
            let _ = out.write_all(to_line(r).as_bytes());
        }
        return Ok(());
    }
    if routines.is_empty() {
        let _ = writeln!(out, "No hay rutinas.");
        return Ok(());
    }
    let names = c.bot_names()?;
    let now = now_ms();
    for r in &routines {
        let _ = writeln!(out, "{}", routine_text(r, &names, now));
    }
    Ok(())
}

/// Busca por id completo o por el corto (los últimos caracteres).
fn find<'a, T>(
    items: &'a [T],
    id: impl Fn(&T) -> omabot_proto::RoutineId,
    reference: &str,
) -> Res<&'a T> {
    let r = reference.trim().to_ascii_lowercase();
    let matches: Vec<&T> = items
        .iter()
        .filter(|t| {
            let i = id(t);
            i.to_string() == r || (r.len() >= 4 && i.simple().to_string().ends_with(&r))
        })
        .collect();
    match matches.as_slice() {
        [t] => Ok(t),
        [] => Err(format!("no hay ninguna «{reference}»")),
        _ => Err(format!("«{reference}» es ambiguo: usa el id completo")),
    }
}

fn one_ref(args: &[String], usage: &str) -> Res<String> {
    match args {
        [r] => Ok(r.clone()),
        _ => Err(format!("uso: {usage}")),
    }
}

fn find_routine(c: &mut Conn, reference: &str) -> Res<Routine> {
    let all = list(c, None)?;
    find(&all, |r| r.id, reference).cloned()
}

fn expected_version(supported: bool, updated_at_ms: i64) -> Option<i64> {
    supported.then_some(updated_at_ms)
}

/// Lo que se puede decir con opciones al crear.
#[derive(Debug, Default, PartialEq)]
pub struct CreateOpts {
    pub bot: Option<String>,
    pub name: Option<String>,
    /// Repositorio: del suceso o, sin suceso, de `--si-issues`.
    pub repo: Option<String>,
    pub cron: Option<String>,
    pub tz: Option<String>,
    pub event: Option<EventFilter>,
    pub in_minutes: Option<u64>,
    pub issue_labels: Option<Vec<String>>,
    pub command: Option<String>,
    /// Con `--si-orden`: solo si su salida cambia (#349).
    pub on_change: bool,
    /// Sesión del motor nueva en cada ejecución (#350).
    pub fresh: bool,
    /// Días que dura (fecha de fin, #352).
    pub days: Option<u32>,
    /// Ejecuciones como mucho (#352).
    pub max_runs: Option<u32>,
    /// Motor, modelo y herramientas propios (#354).
    pub engine: Option<String>,
    pub model: Option<String>,
    pub tools: Option<Vec<String>>,
    pub catch_up: bool,
    pub enabled: bool,
    pub instruction: String,
}

pub fn parse_create(args: &[String]) -> Res<CreateOpts> {
    let mut o = CreateOpts {
        catch_up: true,
        enabled: true,
        ..CreateOpts::default()
    };
    let mut repo = None;
    let mut branch = None;
    let mut task = None;
    let mut pr = None;
    let mut state = None;
    let mut kind = None;
    let mut words = Vec::new();
    let mut it = args.iter();
    let mut rest = false;
    while let Some(a) = it.next() {
        if rest {
            words.push(a.clone());
            continue;
        }
        let mut val = |flag: &str| -> Res<String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("falta el valor de {flag}"))
        };
        match a.as_str() {
            "--" => rest = true,
            "--bot" => o.bot = Some(val(a)?),
            "--nombre" => o.name = Some(val(a)?),
            "--cron" => o.cron = Some(val(a)?),
            "--tz" => o.tz = Some(val(a)?),
            "--suceso" => {
                let v = val(a)?;
                kind = Some(
                    RoutineEventKind::parse(&v)
                        .ok_or_else(|| format!("suceso desconocido: {v}"))?,
                );
            }
            "--repo" => repo = Some(val(a)?),
            "--rama" => branch = Some(val(a)?),
            "--tarea" => {
                let v = val(a)?;
                task = Some(
                    v.parse()
                        .map_err(|_| format!("id de tarea inválido: {v}"))?,
                );
            }
            "--pr" => {
                let v = val(a)?;
                pr = Some(
                    v.parse()
                        .map_err(|_| format!("número de PR inválido: {v}"))?,
                );
            }
            "--estado" => {
                let v = val(a)?;
                state =
                    Some(TaskState::parse(&v).ok_or_else(|| format!("estado desconocido: {v}"))?);
            }
            "--en-minutos" => {
                let v = val(a)?;
                o.in_minutes = Some(v.parse().map_err(|_| format!("minutos inválidos: {v}"))?);
            }
            "--si-issues" => {
                o.issue_labels = Some(
                    val(a)?
                        .split(',')
                        .map(|l| l.trim().to_owned())
                        .filter(|l| !l.is_empty())
                        .collect(),
                )
            }
            "--si-orden" => o.command = Some(val(a)?),
            "--si-cambia" => o.on_change = true,
            "--sesion-nueva" => o.fresh = true,
            "--durante" => {
                let v = val(a)?;
                o.days = Some(
                    v.parse()
                        .ok()
                        .filter(|d| *d > 0)
                        .ok_or_else(|| format!("días inválidos: {v}"))?,
                );
            }
            "--veces" => {
                let v = val(a)?;
                o.max_runs = Some(
                    v.parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| format!("número de ejecuciones inválido: {v}"))?,
                );
            }
            "--motor" => o.engine = Some(val(a)?),
            "--modelo" => o.model = Some(val(a)?),
            "--herramientas" => {
                o.tools = Some(
                    val(a)?
                        .split(',')
                        .map(|t| t.trim().to_owned())
                        .filter(|t| !t.is_empty())
                        .collect(),
                )
            }
            "--sin-recuperar" => o.catch_up = false,
            "--desactivada" => o.enabled = false,
            other if other.len() > 1 && other.starts_with('-') => {
                return Err(format!("opción desconocida: {other}"));
            }
            _ => words.push(a.clone()),
        }
    }
    o.repo = repo;
    match kind {
        Some(kind) => {
            o.event = Some(EventFilter {
                job: None,
                kind,
                repo: o.repo.clone(),
                branch,
                task_id: task,
                pr,
                state,
            })
        }
        None if branch.is_some() || task.is_some() || pr.is_some() || state.is_some() => {
            return Err("--rama, --tarea, --pr y --estado van con --suceso".into());
        }
        None => {}
    }
    o.instruction = words.join(" ");
    if o.instruction.trim().is_empty() {
        return Err("falta la INSTRUCCIÓN: qué tiene que hacer el bot".into());
    }
    if o.issue_labels.as_ref().is_some_and(Vec::is_empty) {
        return Err("--si-issues necesita al menos una etiqueta".into());
    }
    if o.repo.is_some() && o.event.is_none() && o.issue_labels.is_none() {
        return Err("--repo va con --suceso o --si-issues".into());
    }
    if o.issue_labels.is_some() && o.command.is_some() {
        return Err("una sola precomprobación: --si-issues o --si-orden".into());
    }
    let ok = matches!(
        (o.cron.is_some(), o.event.is_some(), o.in_minutes.is_some()),
        (true, false, false) | (false, true, _) | (false, false, true)
    );
    if !ok {
        return Err(
            "di cuándo: --cron, --suceso o --en-minutos (con --suceso, --en-minutos es el plazo)"
                .into(),
        );
    }
    if o.tz.is_some() && o.cron.is_none() {
        return Err("--tz va con --cron".into());
    }
    if o.on_change && o.command.is_none() {
        return Err("--si-cambia va con --si-orden".into());
    }
    if o.days.is_some() && o.in_minutes.is_some() {
        return Err("--durante no vale para una espera de un solo uso".into());
    }
    if o.max_runs.is_some() && o.in_minutes.is_some() {
        return Err("--veces no vale para una espera de un solo uso".into());
    }
    Ok(o)
}

fn spec_from(o: CreateOpts, bot_id: BotId) -> RoutineSpec {
    let repo_for_issues = o.repo.clone();
    let trigger = match (o.cron, o.event, o.in_minutes) {
        (Some(expr), _, _) => RoutineTrigger::Cron { expr, tz: o.tz },
        (None, Some(on), None) => RoutineTrigger::Event { on },
        (None, on, Some(m)) => RoutineTrigger::Once {
            at_ms: now_ms() + (m as i64) * 60_000,
            on,
        },
        // `parse_create` ya lo ha descartado.
        (None, None, None) => RoutineTrigger::Once { at_ms: 0, on: None },
    };
    let precheck = match (o.issue_labels, o.command) {
        (Some(labels), _) => Some(Precheck::OpenIssues {
            repo: repo_for_issues,
            labels,
        }),
        (None, Some(cmd)) => Some(Precheck::Command {
            cmd,
            timeout_s: None,
            on_change: o.on_change,
        }),
        (None, None) => None,
    };
    let name = o.name.unwrap_or_else(|| {
        let first: String = o.instruction.chars().take(40).collect();
        first
    });
    RoutineSpec {
        max_runs: o.max_runs,
        engine: o.engine,
        model: o.model,
        tools: o.tools,
        bot_id,
        name,
        instruction: o.instruction,
        trigger,
        precheck,
        enabled: o.enabled,
        catch_up: o.catch_up,
        session: if o.fresh {
            RoutineSession::Fresh
        } else {
            RoutineSession::Continue
        },
        until_ms: o.days.map(|d| now_ms() + i64::from(d) * 24 * 3600 * 1000),
    }
}

fn cmd_create(args: &[String]) -> Res<()> {
    let o = parse_create(args)?;
    let bot_ref = o
        .bot
        .clone()
        .ok_or("falta --bot BOT: qué bot ejecuta la rutina")?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &bot_ref)?;
    let spec = spec_from(o, bot.id);
    match c.request(Request::CreateRoutine { routine: spec })? {
        Reply::Routine { routine } => {
            let names = c.bot_names()?;
            println!("Creada:\n{}", routine_text(&routine, &names, now_ms()));
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_enable(args: &[String], enabled: bool) -> Res<()> {
    let mut c = Conn::open()?;
    cmd_enable_with_conn(args, enabled, &mut c)
}

fn cmd_enable_with_conn(args: &[String], enabled: bool, c: &mut Conn) -> Res<()> {
    let verb = if enabled { "activar" } else { "desactivar" };
    let reference = one_ref(args, &format!("omabot rutinas {verb} ID"))?;
    let r = find_routine(c, &reference)?;
    let mut spec = r.spec();
    spec.enabled = enabled;
    if enabled
        && let RoutineTrigger::Once { at_ms, .. } = spec.trigger
        && at_ms <= now_ms()
    {
        return Err("esa espera ya venció: crea otra".into());
    }
    match c.request(Request::UpdateRoutine {
        id: r.id,
        routine: spec,
        expected_updated_at_ms: expected_version(c.routine_expected_version, r.updated_at_ms),
    })? {
        Reply::Routine { routine } => {
            println!(
                "{} «{}»",
                if routine.enabled {
                    "Activada"
                } else {
                    "Desactivada"
                },
                routine.name
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_delete(args: &[String]) -> Res<()> {
    let mut c = Conn::open()?;
    cmd_delete_with_conn(args, &mut c)
}

fn cmd_delete_with_conn(args: &[String], c: &mut Conn) -> Res<()> {
    let reference = one_ref(args, "omabot rutinas borrar ID")?;
    let r = find_routine(c, &reference)?;
    match c.request(Request::DeleteRoutine {
        id: r.id,
        expected_updated_at_ms: expected_version(c.routine_expected_version, r.updated_at_ms),
    })? {
        Reply::RoutineDeleted { .. } => {
            println!("Borrada «{}» con su historial", r.name);
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_run(args: &[String]) -> Res<()> {
    let mut c = Conn::open()?;
    cmd_run_with_conn(args, &mut c)
}

fn cmd_run_with_conn(args: &[String], c: &mut Conn) -> Res<()> {
    let reference = one_ref(args, "omabot rutinas ejecutar ID")?;
    let r = find_routine(c, &reference)?;
    match c.request(Request::RunRoutineNow {
        id: r.id,
        expected_updated_at_ms: expected_version(c.routine_expected_version, r.updated_at_ms),
    })? {
        Reply::RoutineRun { run } => {
            println!(
                "Disparada «{}» (ejecución {}): el bot recibe el aviso y empieza su turno",
                r.name,
                short_id(&run.id)
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

pub fn run_text(run: &RoutineRun, now: i64) -> String {
    let mut s = format!(
        "{}  {:<16}  {:<9}  {}",
        short_id(&run.id),
        run.status.label(),
        run.reason.as_str(),
        relative(run.started_at_ms, now)
    );
    if let Some(end) = run.ended_at_ms {
        s.push_str(&format!(" ({} s)", (end - run.started_at_ms).max(0) / 1000));
    }
    if let Some(note) = &run.note {
        s.push_str(&format!("\n    {note}"));
    }
    if let Some(report) = &run.report {
        let first = report.lines().next().unwrap_or_default();
        let more = if report.lines().nth(1).is_some() {
            " […]"
        } else {
            ""
        };
        s.push_str(&format!("\n    informe: {first}{more}"));
    }
    s
}

fn cmd_runs(args: &[String]) -> Res<()> {
    let mut json = false;
    let mut limit = None;
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "-n" | "--limit" => {
                let n = it.next().ok_or("falta el número tras --limit")?;
                limit = Some(
                    n.parse::<u32>()
                        .map_err(|_| format!("número inválido: {n}"))?,
                );
            }
            other => words.push(other.to_owned()),
        }
    }
    let reference = one_ref(&words, "omabot rutinas historial [--limit N] [--json] ID")?;
    let mut c = Conn::open()?;
    let r = find_routine(&mut c, &reference)?;
    let runs = match c.request(Request::ListRoutineRuns { id: r.id, limit })? {
        Reply::RoutineRuns { runs } => runs,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        for run in &runs {
            let _ = out.write_all(to_line(run).as_bytes());
        }
        return Ok(());
    }
    if runs.is_empty() {
        let _ = writeln!(out, "«{}» no se ha ejecutado todavía.", r.name);
    }
    let now = now_ms();
    for run in &runs {
        let _ = writeln!(out, "{}", run_text(run, now));
    }
    Ok(())
}

fn list_proposals(c: &mut Conn, all: bool) -> Res<Vec<RoutineProposal>> {
    match c.request(Request::ListRoutineProposals { all })? {
        Reply::RoutineProposals { proposals } => Ok(proposals),
        other => Err(unexpected(&other)),
    }
}

pub fn proposal_text(p: &RoutineProposal, names: &HashMap<BotId, String>) -> String {
    let name = |id: &BotId| names.get(id).cloned().unwrap_or_else(|| id.to_string());
    let state = match p.state {
        BotProposalState::Pending => "",
        BotProposalState::Accepted => " · aceptada",
        BotProposalState::Rejected => " · rechazada",
    };
    if let Some(target) = p.replaces {
        // #355: un cambio de una rutina que ya existe, campo a campo.
        let mut s = format!(
            "{}  {} propone cambiar la rutina {} «{}»{state}\n    Motivo: {}",
            short_id(&p.id),
            name(&p.proposed_by),
            short_id(&target),
            p.base
                .as_ref()
                .map(|b| b.name.as_str())
                .unwrap_or(&p.spec.name),
            p.reason
        );
        for c in &p.changes {
            s.push_str(&format!(
                "\n    {}:\n      antes: {}\n      ahora: {}",
                c.label,
                if c.before.is_empty() {
                    "(nada)"
                } else {
                    &c.before
                },
                if c.after.is_empty() {
                    "(nada)"
                } else {
                    &c.after
                }
            ));
        }
        if matches!(p.spec.precheck, Some(Precheck::Command { .. })) {
            s.push_str("\n    ¡LLEVA UNA ORDEN DE SHELL!");
        }
        return s;
    }
    let mut s = format!(
        "{}  {} propone «{}» para {}{state}\n    Cuándo: {}",
        short_id(&p.id),
        name(&p.proposed_by),
        p.spec.name,
        name(&p.spec.bot_id),
        p.spec.trigger.describe()
    );
    if let Some(pc) = &p.spec.precheck {
        s.push_str(&format!("\n    Solo {}", pc.describe()));
        if matches!(pc, Precheck::Command { .. }) {
            s.push_str("  ¡ORDEN DE SHELL!");
        }
    }
    if p.spec.engine.is_some() || p.spec.model.is_some() {
        s.push_str(&format!(
            "\n    Motor: {}, modelo: {}",
            p.spec.engine.as_deref().unwrap_or("el del bot"),
            p.spec.model.as_deref().unwrap_or("el de siempre")
        ));
    }
    if let Some(t) = &p.spec.tools {
        s.push_str(&format!("\n    Solo con: {}", t.join(", ")));
    }
    s.push_str(&format!(
        "\n    Motivo: {}\n    Instrucción: {}",
        p.reason, p.spec.instruction
    ));
    s
}

fn cmd_proposals(args: &[String]) -> Res<()> {
    let mut all = false;
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--all" | "-a" => all = true,
            "--json" => json = true,
            other => return Err(format!("argumento desconocido: {other}")),
        }
    }
    let mut c = Conn::open()?;
    let proposals = list_proposals(&mut c, all)?;
    let mut out = std::io::stdout().lock();
    if json {
        for p in &proposals {
            let _ = out.write_all(to_line(p).as_bytes());
        }
        return Ok(());
    }
    if proposals.is_empty() {
        let _ = writeln!(out, "No hay rutinas propuestas pendientes.");
        return Ok(());
    }
    let names = c.bot_names()?;
    for p in &proposals {
        let _ = writeln!(out, "{}", proposal_text(p, &names));
    }
    Ok(())
}

fn cmd_decide(args: &[String], accept: bool) -> Res<()> {
    let verb = if accept { "aceptar" } else { "rechazar" };
    let reference = one_ref(args, &format!("omabot rutinas {verb} ID"))?;
    let mut c = Conn::open()?;
    let proposals = list_proposals(&mut c, false)?;
    let id = find(&proposals, |p| p.id, &reference)?.id;
    let req = if accept {
        Request::AcceptRoutineProposal { id }
    } else {
        Request::RejectRoutineProposal { id }
    };
    match c.request(req)? {
        Reply::RoutineProposalAccepted { proposal, routine } => {
            println!(
                "Aceptada: rutina «{}» {} ({})",
                routine.name,
                if proposal.replaces.is_some() {
                    "cambiada y aprobada de nuevo"
                } else {
                    "creada"
                },
                short_id(&routine.id)
            );
            Ok(())
        }
        Reply::RoutineProposal { .. } => {
            println!("Rechazada: no se crea nada");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    use omabot_proto::{ClientMessage, ErrorCode, ServerMessage, to_line, transport::LocalStream};

    #[test]
    fn expected_version_only_targets_daemons_that_advertise_support() {
        assert_eq!(expected_version(true, 42), Some(42));
        assert_eq!(expected_version(false, 42), None);
    }

    #[test]
    fn mutation_commands_read_the_routine_and_send_the_negotiated_version_once() {
        let id = "00000000-0000-4000-8000-000000000001";
        let routine: Routine = serde_json::from_value(serde_json::json!({
            "id": id, "bot_id": "00000000-0000-4000-8000-000000000002",
            "name": "Prueba", "instruction": "Instrucción ficticia",
            "trigger": {"kind": "cron", "expr": "0 9 * * *"},
            "enabled": true, "catch_up": false, "created_at_ms": 1,
            "updated_at_ms": 42
        }))
        .unwrap();

        for supports_version in [false, true] {
            for action in ["activar", "borrar", "ejecutar"] {
                let (client, mut server) = LocalStream::pair().unwrap();
                let version = supports_version.then_some(42);
                let routine = routine.clone();
                let peer = std::thread::spawn(move || {
                    let mut reader = BufReader::new(server.try_clone().unwrap());
                    let hello = read_request(&mut reader);
                    assert!(matches!(
                        hello.req,
                        Request::Hello { client, .. } if client == "omabot-cli"
                    ));
                    write_reply(
                        &mut server,
                        hello.id,
                        Reply::Hello {
                            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
                            daemon_version: "prueba".into(),
                            min_supported: None,
                            capabilities: if supports_version {
                                vec![omabot_proto::version::CAP_ROUTINE_EXPECTED_VERSION.into()]
                            } else {
                                vec![]
                            },
                        },
                    );

                    let listing = read_request(&mut reader);
                    assert!(matches!(
                        listing.req,
                        Request::ListRoutines { bot_id: None }
                    ));
                    write_reply(
                        &mut server,
                        listing.id,
                        Reply::Routines {
                            routines: vec![routine],
                        },
                    );

                    let mutation = read_request(&mut reader);
                    let (mutation_id, expected) = match mutation.req {
                        Request::UpdateRoutine {
                            id,
                            expected_updated_at_ms,
                            ..
                        }
                        | Request::DeleteRoutine {
                            id,
                            expected_updated_at_ms,
                        } => (id, expected_updated_at_ms),
                        Request::RunRoutineNow {
                            id,
                            expected_updated_at_ms,
                        } => (id, expected_updated_at_ms),
                        request => panic!("mutación inesperada: {request:?}"),
                    };
                    assert_eq!(mutation_id.to_string(), id);
                    assert_eq!(expected, version, "{action}, capability={supports_version}");
                    write_reply_error(
                        &mut server,
                        mutation.id,
                        ErrorCode::Conflict,
                        "la rutina ha cambiado desde que la leíste",
                    );
                });

                let mut conn = Conn::from_stream(client).unwrap();
                conn.hello().unwrap();
                let args = vec![id.to_owned()];
                let result = match action {
                    "activar" => cmd_enable_with_conn(&args, true, &mut conn),
                    "borrar" => cmd_delete_with_conn(&args, &mut conn),
                    _ => cmd_run_with_conn(&args, &mut conn),
                };
                assert!(result.unwrap_err().contains("la rutina ha cambiado"));
                peer.join().unwrap();
            }
        }
    }

    fn read_request(reader: &mut BufReader<LocalStream>) -> ClientMessage {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn write_reply(stream: &mut LocalStream, id: u64, reply: Reply) {
        stream
            .write_all(to_line(&ServerMessage::Reply { id, reply }).as_bytes())
            .unwrap();
    }

    fn write_reply_error(stream: &mut LocalStream, id: u64, code: ErrorCode, message: &str) {
        write_reply(
            stream,
            id,
            Reply::Error {
                code,
                message: message.into(),
                keyring_status: None,
            },
        );
    }

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn engine_tools_and_runs_options() {
        let o = parse_create(&a(&[
            "--bot",
            "P",
            "--cron",
            "@daily",
            "--veces",
            "3",
            "--motor",
            "ollama",
            "--modelo",
            "qwen3",
            "--herramientas",
            "memory, routine_wait",
            "Resume",
        ]))
        .unwrap();
        assert_eq!(o.max_runs, Some(3));
        assert_eq!(o.engine.as_deref(), Some("ollama"));
        assert_eq!(o.model.as_deref(), Some("qwen3"));
        assert_eq!(
            o.tools,
            Some(vec!["memory".to_owned(), "routine_wait".to_owned()])
        );
        let spec = spec_from(o, BotId::nil());
        assert_eq!(spec.max_runs, Some(3));
        assert_eq!(spec.tools.as_ref().map(Vec::len), Some(2));
        assert!(parse_create(&a(&["--en-minutos", "5", "--veces", "2", "x"])).is_err());
        assert!(parse_create(&a(&["--cron", "@daily", "--veces", "0", "x"])).is_err());
    }

    #[test]
    fn create_options() {
        let o = parse_create(&a(&[
            "--bot",
            "Pixel",
            "--cron",
            "0 9 * * 1-5",
            "--tz",
            "Europe/Madrid",
            "--si-issues",
            "triaje,bug",
            "Mira",
            "las",
            "issues",
        ]))
        .unwrap();
        assert_eq!(o.cron.as_deref(), Some("0 9 * * 1-5"));
        assert_eq!(o.issue_labels, Some(vec!["triaje".into(), "bug".into()]));
        assert_eq!(o.instruction, "Mira las issues");
        assert!(o.catch_up && o.enabled);

        let o = parse_create(&a(&[
            "--bot",
            "Coordi",
            "--suceso",
            "ci_failed",
            "--repo",
            "equipo/proyecto",
            "--rama",
            "main",
            "--sin-recuperar",
            "Investiga",
            "la",
            "CI",
        ]))
        .unwrap();
        let ev = o.event.clone().unwrap();
        assert_eq!(ev.kind, RoutineEventKind::CiFailed);
        assert_eq!(ev.branch.as_deref(), Some("main"));
        assert!(!o.catch_up);

        // Espera: suceso con plazo.
        let o = parse_create(&a(&[
            "--bot",
            "Pixel",
            "--suceso",
            "task_state",
            "--estado",
            "merged",
            "--en-minutos",
            "60",
            "Avisa",
        ]))
        .unwrap();
        let spec = spec_from(o, omabot_proto::RoutineId::nil());
        assert!(matches!(
            spec.trigger,
            RoutineTrigger::Once { on: Some(_), .. }
        ));
        assert_eq!(spec.name, "Avisa");

        // #349, #350, #352: solo si cambia, sesión nueva y fecha de fin.
        let o = parse_create(&a(&[
            "--bot",
            "Pixel",
            "--cron",
            "@hourly",
            "--si-orden",
            "curl -s https://ejemplo.invalid/estado",
            "--si-cambia",
            "--sesion-nueva",
            "--durante",
            "3",
            "Cuenta",
            "qué",
            "ha",
            "cambiado",
        ]))
        .unwrap();
        let spec = spec_from(o, omabot_proto::RoutineId::nil());
        assert!(spec.precheck.as_ref().unwrap().on_change());
        assert_eq!(spec.session, RoutineSession::Fresh);
        let left = spec.until_ms.unwrap() - now_ms();
        assert!(left > 2 * 86_400_000 && left <= 3 * 86_400_000, "{left}");

        for bad in [
            &["--bot", "P", "Sin cuándo"][..],
            &["--bot", "P", "--cron", "@daily"][..],
            &[
                "--bot",
                "P",
                "--cron",
                "@daily",
                "--suceso",
                "pr_merged",
                "x",
            ][..],
            &["--bot", "P", "--en-minutos", "5", "--tz", "UTC", "x"][..],
            &[
                "--bot",
                "P",
                "--cron",
                "@daily",
                "--si-issues",
                "a",
                "--si-orden",
                "true",
                "x",
            ][..],
            &["--bot", "P", "--cron", "@daily", "--pr", "3", "x"][..],
            &["--bot", "P", "--cron", "@daily", "--nada", "x"][..],
            &["--bot", "P", "--cron", "@daily", "--si-cambia", "x"][..],
            &["--bot", "P", "--cron", "@daily", "--durante", "0", "x"][..],
            &["--bot", "P", "--en-minutos", "5", "--durante", "2", "x"][..],
        ] {
            assert!(parse_create(&a(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn relative_times() {
        assert_eq!(relative(61_000, 0), "en 1 min");
        assert_eq!(relative(0, 7_200_000), "hace 2 h 0 min");
        assert_eq!(relative(90_000_000, 0), "en 1 d 1 h");
    }
}
