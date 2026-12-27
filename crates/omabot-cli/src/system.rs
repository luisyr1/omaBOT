//! `omabot disco` (#388) y `omabot procesos` (#389).

use std::collections::HashMap;
use std::io::{IsTerminal, Write};

use omabot_proto::{
    BotId, BotProcess, DiskItemKind, DiskStatus, FreeKind, FreeSpacePlan, Reply, Request,
    StoppedProcess, to_line,
};

use crate::{Conn, Res, bot_by_ref, human_duration, human_size, unexpected};

const DISK_HELP: &str = "Uso: omabot disco [--json]\nomabot disco liberar [--target] [--si] [--json]\nomabot disco umbral [TAMAÑO] [PORCENTAJE%] | off\nMuestra el espacio, libera espacio recuperable o configura avisos.";
const PROCESSES_HELP: &str = "Uso: omabot procesos [--json]\nomabot procesos parar PID… | --bot BOT | --restos\nLista procesos de bots o los detiene.";

fn is_help(args: &[String]) -> bool {
    args.iter()
        .any(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
}

fn bot_not_found() -> String {
    "no se encontró el bot indicado (consulta `omabot bots` para ver los disponibles)".into()
}

fn classify_bot_lookup_error(error: String) -> String {
    if error.starts_with("no hay ningún bot «")
        || error.starts_with("todavía no hay bots en el equipo.")
    {
        bot_not_found()
    } else {
        error
    }
}

// ───────────────────────────── Disco ─────────────────────────────

pub fn cmd_disk(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{DISK_HELP}");
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("liberar" | "free") => return cmd_free(&args[1..]),
        Some("umbral" | "threshold") => return cmd_threshold(&args[1..]),
        _ => {}
    }
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            _ => return Err("argumento no válido para omabot disco".into()),
        }
    }
    let mut c = Conn::open()?;
    let disk = disk_of(c.request(Request::DiskStatus { breakdown: true })?)?;
    let mut out = std::io::stdout().lock();
    if json {
        let _ = out.write_all(to_line(&disk).as_bytes());
    } else {
        let _ = write!(out, "{}", disk_text(&disk));
    }
    Ok(())
}

fn disk_of(reply: Reply) -> Res<DiskStatus> {
    match reply {
        Reply::Disk { disk } => Ok(disk),
        other => Err(unexpected(&other)),
    }
}

fn item_label(kind: DiskItemKind) -> &'static str {
    match kind {
        DiskItemKind::Worktrees => "worktrees de tareas",
        DiskItemKind::Checkpoints => "puntos de control (tamaño lógico)",
        DiskItemKind::Targets => "  de ellos, target/",
        DiskItemKind::Archive => "parches archivados",
        DiskItemKind::Logs => "logs del daemon",
        DiskItemKind::Data => "resto de datos",
        DiskItemKind::Other => "otros",
    }
}

/// Texto de `omabot disco`.
pub(crate) fn disk_text(d: &DiskStatus) -> String {
    let mut out = String::new();
    for f in &d.filesystems {
        let mark = if f.low { "  ← poco disco" } else { "" };
        out.push_str(&format!(
            "{}: {} libres de {}{mark}\n",
            f.mount.as_deref().unwrap_or(&f.path),
            human_size(f.free_bytes),
            human_size(f.total_bytes),
        ));
    }
    if let Some(e) = &d.error {
        out.push_str(&format!("(no se pudo medir todo: {e})\n"));
    }
    let t = d.thresholds;
    if t.min_free_bytes == 0 || t.min_free_percent == 0 {
        out.push_str("Aviso de poco disco: apagado\n");
    } else {
        out.push_str(&format!(
            "Aviso por debajo de {} y del {} % del disco\n",
            human_size(t.min_free_bytes),
            t.min_free_percent
        ));
    }
    if !d.breakdown.is_empty() {
        out.push_str("\nLo que ocupa omaBOT:\n");
        for i in &d.breakdown {
            out.push_str(&format!(
                "  {:<22} {:>9}\n",
                item_label(i.kind),
                human_size(i.size_bytes)
            ));
        }
    }
    if let Some(n) = d.freeable_bytes {
        out.push_str(&format!(
            "\nSe pueden liberar {} sin perder trabajo: omabot disco liberar\n",
            human_size(n)
        ));
    }
    if let Some(b) = &d.backup {
        let last = b.last_at_ms.map_or_else(
            || {
                if b.error.is_some() {
                    "sin datos de la última".into()
                } else {
                    "aún no hay ninguna".to_owned()
                }
            },
            |at| {
                format!(
                    "la última, {} ({} {}, {})",
                    crate::gateways::ago(at),
                    b.count,
                    if b.count == 1 {
                        "guardada"
                    } else {
                        "guardadas"
                    },
                    human_size(b.total_bytes)
                )
            },
        );
        out.push_str(&format!("\nCopia diaria de tus datos: {last}\n"));
        if b.count > 0 {
            out.push_str(
                "  Lo que borres de la base sigue en estas copias hasta que se retiren.\n",
            );
        }
        if let Some(e) = &b.error {
            out.push_str(&format!("  El último intento falló: {e}\n"));
        }
    }
    out
}

/// Texto de un plan de «liberar espacio».
pub(crate) fn plan_text(p: &FreeSpacePlan) -> String {
    let mut out = String::new();
    if p.items.is_empty() {
        out.push_str(if p.dry_run {
            "No hay nada que borrar sin perder trabajo.\n"
        } else {
            "No se ha borrado nada.\n"
        });
    } else {
        out.push_str(if p.dry_run {
            "Se borraría:\n"
        } else {
            "Resultado:\n"
        });
    }
    for i in &p.items {
        let what = match i.kind {
            FreeKind::Worktree => "worktree",
            FreeKind::Target => "target/ ",
            FreeKind::Other => "otro    ",
        };
        let status = match (&i.error, i.removed, p.dry_run) {
            (Some(e), _, _) => format!("  ✗ {e}"),
            (None, true, _) => "  ✓ borrado".to_owned(),
            (None, false, false) => "  (no confirmado)".to_owned(),
            (None, false, true) => String::new(),
        };
        out.push_str(&format!(
            "  {what}  {:>9}  {}{status}\n",
            human_size(i.size_bytes),
            i.path
        ));
        if let Some(t) = &i.title {
            out.push_str(&format!("            {t} · {}\n", i.reason));
        } else {
            out.push_str(&format!("            {}\n", i.reason));
        }
    }
    if !p.kept.is_empty() {
        out.push_str("Se conserva:\n");
        for k in &p.kept {
            out.push_str(&format!("  {}  ({})\n", k.path, k.reason));
        }
    }
    out.push_str(&format!(
        "Total: {}{}\n",
        human_size(p.total_bytes),
        if p.dry_run {
            " (simulacro)"
        } else {
            " liberados"
        }
    ));
    out
}

/// `omabot disco liberar [--target] [--si] [--json]`: enseña el plan y, tras confirmar, borra.
fn cmd_free(args: &[String]) -> Res<()> {
    let (mut targets, mut yes, mut json) = (false, false, false);
    for a in args {
        match a.as_str() {
            "--target" | "--targets" => targets = true,
            "--si" | "--sí" | "--yes" | "-y" => yes = true,
            "--json" => json = true,
            _ => return Err("argumentos no válidos para omabot disco liberar".into()),
        }
    }
    let mut c = Conn::open()?;
    let plan = plan_of(c.request(Request::FreeSpace {
        dry_run: true,
        include_targets: targets,
        paths: Vec::new(),
    })?)?;
    let mut out = std::io::stdout().lock();
    if json && !yes {
        let _ = out.write_all(to_line(&plan).as_bytes());
        return Ok(());
    }
    if !json {
        let _ = write!(out, "{}", plan_text(&plan));
    }
    if plan.items.is_empty() {
        return Ok(());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(
                "sin terminal para confirmar: añade --si para borrar lo de la lista".into(),
            );
        }
        let _ = write!(
            out,
            "¿Borrar todo lo de la lista? Escribe «si» para confirmar: "
        );
        let _ = out.flush();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| e.to_string())?;
        if !matches!(
            answer.trim().to_lowercase().as_str(),
            "si" | "sí" | "s" | "yes"
        ) {
            let _ = writeln!(out, "No se ha borrado nada.");
            return Ok(());
        }
    }
    let done = plan_of(c.request(Request::FreeSpace {
        dry_run: false,
        include_targets: targets,
        paths: plan.items.iter().map(|i| i.path.clone()).collect(),
    })?)?;
    if json {
        let _ = out.write_all(to_line(&done).as_bytes());
    } else {
        let _ = write!(out, "{}", plan_text(&done));
    }
    if done.items.iter().any(|i| i.error.is_some()) {
        return Err("no se ha podido borrar todo".into());
    }
    Ok(())
}

fn plan_of(reply: Reply) -> Res<FreeSpacePlan> {
    match reply {
        Reply::SpaceFreed { plan } => Ok(plan),
        other => Err(unexpected(&other)),
    }
}

/// Tamaño con unidad: `10G`, `500M`, `2048` (bytes).
pub(crate) fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_uppercase();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (number, suffix) = s.split_at(split);
    let multiplier: u64 = match suffix {
        "" => 1,
        "K" | "KB" | "KIB" => 1 << 10,
        "M" | "MB" | "MIB" => 1 << 20,
        "G" | "GB" | "GIB" => 1 << 30,
        "T" | "TB" | "TIB" => 1 << 40,
        _ => return None,
    };
    let number = number.trim().replace(',', ".");
    if suffix.is_empty() && !number.contains('.') {
        return number.parse::<u64>().ok();
    }
    let n: f64 = number.parse().ok()?;
    let bytes = n * multiplier as f64;
    (n.is_finite() && n >= 0.0 && bytes.is_finite() && bytes < 18_446_744_073_709_551_616.0)
        .then_some(bytes as u64)
}

/// `omabot disco umbral [TAMAÑO] [PORCENTAJE%] | off`.
fn cmd_threshold(args: &[String]) -> Res<()> {
    let usage = "uso: omabot disco umbral [TAMAÑO] [PORCENTAJE%] | off   (p. ej. 20G 5%)";
    let (bytes, pct) = parse_threshold(args).ok_or_else(|| usage.to_owned())?;
    let mut c = Conn::open()?;
    let disk = if bytes.is_none() && pct.is_none() {
        disk_of(c.request(Request::DiskStatus { breakdown: false })?)?
    } else {
        disk_of(c.request(Request::SetDiskThresholds {
            min_free_bytes: bytes,
            min_free_percent: pct,
        })?)?
    };
    let _ = write!(std::io::stdout().lock(), "{}", disk_text(&disk));
    Ok(())
}

fn parse_threshold(args: &[String]) -> Option<(Option<u64>, Option<u8>)> {
    if args.len() == 1 && matches!(args[0].as_str(), "off" | "apagado") {
        return Some((Some(0), Some(0)));
    }
    let (mut bytes, mut pct) = (None, None);
    for arg in args {
        if matches!(arg.as_str(), "off" | "apagado") {
            return None;
        }
        if let Some(value) = arg.strip_suffix('%') {
            if pct.is_some() {
                return None;
            }
            let value = value.trim().parse::<u16>().ok()?;
            if value > 100 {
                return None;
            }
            pct = Some(value as u8);
        } else {
            if bytes.is_some() {
                return None;
            }
            bytes = Some(parse_size(arg)?);
        }
    }
    Some((bytes, pct))
}

// ──────────────────────────── Procesos ────────────────────────────

pub fn cmd_processes(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{PROCESSES_HELP}");
        return Ok(());
    }
    if let Some("parar" | "stop") = args.first().map(String::as_str) {
        return cmd_stop(&args[1..]);
    }
    let mut json = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            _ => return Err("argumento no válido para omabot procesos".into()),
        }
    }
    let mut c = Conn::open()?;
    let list = match c.request(Request::ListProcesses)? {
        Reply::Processes { processes } => processes,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if json {
        for p in &list {
            let _ = out.write_all(to_line(p).as_bytes());
        }
        return Ok(());
    }
    let names = c.bot_names()?;
    let _ = write!(
        out,
        "{}",
        processes_text(&list, &names, omabot_proto::now_ms())
    );
    Ok(())
}

/// Texto de `omabot procesos`: agrupados por bot.
pub(crate) fn processes_text(
    list: &[BotProcess],
    names: &HashMap<BotId, String>,
    now_ms: i64,
) -> String {
    if list.is_empty() {
        return "No queda ningún proceso de los bots.\n".to_owned();
    }
    let mut out = String::new();
    let mut current: Option<Option<BotId>> = None;
    for p in list {
        if current != Some(p.bot_id) {
            current = Some(p.bot_id);
            let name = p
                .bot_id
                .map(|b| names.get(&b).cloned().unwrap_or_else(|| b.to_string()))
                .unwrap_or_else(|| "(sin bot)".into());
            out.push_str(&format!("{name}\n"));
        }
        let state = if p.active { "en marcha" } else { "suelto" };
        let age = p
            .started_at_ms
            .map(|s| format!("hace {}", human_duration((now_ms - s).max(0) as u64)))
            .unwrap_or_default();
        let mem = p.rss_bytes.map(human_size).unwrap_or_default();
        out.push_str(&format!(
            "  {:>7}  {:<9} {:<22} {:>9}  {age}\n",
            p.pid,
            state,
            p.kind.label(),
            mem
        ));
        out.push_str(&format!("           {}\n", p.command));
        if let Some(cwd) = &p.cwd {
            out.push_str(&format!("           en {cwd}\n"));
        }
    }
    let loose = list.iter().filter(|p| !p.active).count();
    out.push_str(&format!(
        "{} procesos, {loose} sueltos. Para pararlos: omabot procesos parar PID… | --bot BOT | --restos\n",
        list.len()
    ));
    out
}

/// `omabot procesos parar PID… | --bot BOT | --restos`.
fn cmd_stop(args: &[String]) -> Res<()> {
    let usage = "uso: omabot procesos parar PID… | --bot BOT | --restos";
    let parsed = parse_stop(args).ok_or_else(|| usage.to_owned())?;
    let (pids, bot, leftovers) = parsed;
    let mut c = Conn::open()?;
    let bot_id = match bot {
        Some(r) => Some(
            bot_by_ref(&mut c, &r)
                .map_err(classify_bot_lookup_error)?
                .id,
        ),
        None => None,
    };
    let stopped: Vec<StoppedProcess> = match c.request(Request::StopProcesses {
        pids,
        bot_id,
        leftovers,
    })? {
        Reply::ProcessesStopped { stopped } => stopped,
        other => return Err(unexpected(&other)),
    };
    let mut out = std::io::stdout().lock();
    if stopped.is_empty() {
        let _ = writeln!(out, "No había nada que parar.");
    }
    for s in &stopped {
        match &s.error {
            None => {
                let _ = writeln!(out, "  {:>7}  parado", s.pid);
            }
            Some(e) => {
                let _ = writeln!(out, "  {:>7}  {e}", s.pid);
            }
        }
    }
    if stopped.iter().any(|s| !s.stopped) {
        return Err("no se ha podido parar todo".into());
    }
    Ok(())
}

fn parse_stop(args: &[String]) -> Option<(Vec<u32>, Option<String>, bool)> {
    let (mut pids, mut bot, mut leftovers) = (Vec::new(), None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--restos" | "--sueltos" | "--leftovers" => leftovers = true,
            "--bot" => {
                if bot.is_some() {
                    return None;
                }
                let value = it.next()?;
                if value.trim().is_empty()
                    || value.starts_with('-')
                    || value.chars().any(char::is_control)
                {
                    return None;
                }
                bot = Some(value.clone());
            }
            other => {
                let pid = other.parse::<u32>().ok()?;
                if pid == 0 {
                    return None;
                }
                pids.push(pid);
            }
        }
    }
    if pids.is_empty() && bot.is_none() && !leftovers {
        return None;
    }
    Some((pids, bot, leftovers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{
        BackupStatus, DiskThresholds, DiskUsageItem, FilesystemUsage, FreeSpaceItem, ProcessKind,
    };

    #[test]
    fn sizes_with_units() {
        assert_eq!(parse_size("10G"), Some(10 << 30));
        assert_eq!(parse_size("512mb"), Some(512 << 20));
        assert_eq!(parse_size("1,5GiB"), Some(3 << 29));
        assert_eq!(parse_size("2048"), Some(2048));
        assert_eq!(parse_size("muchos"), None);
        for invalid in [
            "inf",
            "infinity",
            "NaN",
            "-1",
            "10IBIB",
            "10BB",
            "18446744073709551616",
        ] {
            assert_eq!(parse_size(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn help_and_validation_are_pure() {
        for args in [["--help"], ["-h"], ["help"]] {
            let args = words(&args);
            assert!(is_help(&args));
        }
        assert_eq!(
            parse_threshold(&words(&["10G", "5%"])),
            Some((Some(10 << 30), Some(5)))
        );
        assert_eq!(parse_threshold(&words(&["off"])), Some((Some(0), Some(0))));
        for args in [
            &["101%"][..],
            &["1%", "2%"],
            &["1G", "2G"],
            &["off", "2%"],
            &["apagado", "1G"],
            &["x\u{1b}[31m\n"],
        ] {
            assert!(parse_threshold(&words(args)).is_none(), "{args:?}");
        }
        assert!(parse_stop(&words(&["0"])).is_none());
        for args in [
            &["--bot"][..],
            &["--bot", "  "],
            &["--bot", "nombre\nsecreto"],
            &["--bot", "nombre\u{1b}[31m"],
            &["--bot", "x", "--bot", "y"],
            &["--bot", "--restos"],
            &["--nope"],
        ] {
            assert!(parse_stop(&words(args)).is_none(), "{args:?}");
        }
        let malicious = words(&["\u{1b}[31msecret\nvalue"]);
        let err = cmd_disk(&malicious).unwrap_err();
        assert!(!err.contains("secret") && !err.contains('\u{1b}') && !err.contains('\n'));
        let err = cmd_processes(&malicious).unwrap_err();
        assert!(!err.contains("secret") && !err.contains('\u{1b}') && !err.contains('\n'));

        let injected = "nombre\n\u{1b}[31msecreto\u{1b}[0m";
        let absent = classify_bot_lookup_error(format!(
            "no hay ningún bot «{injected}» (mira `omabot bots`)"
        ));
        assert_eq!(absent, bot_not_found());
        assert!(!absent.contains(injected));
        assert!(!absent.contains('\n') && !absent.contains('\u{1b}'));
        let transport = "fallo al conectar con el socket".to_owned();
        let protocol = "respuesta inesperada: Error".to_owned();
        assert_eq!(classify_bot_lookup_error(transport.clone()), transport);
        assert_eq!(classify_bot_lookup_error(protocol.clone()), protocol);
    }

    fn words(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn disk_and_plan_texts() {
        let d = DiskStatus {
            filesystems: vec![FilesystemUsage {
                path: "/datos".into(),
                mount: Some("/".into()),
                total_bytes: 100 << 30,
                free_bytes: 3 << 30,
                low: true,
            }],
            low: true,
            thresholds: DiskThresholds::default(),
            breakdown: vec![DiskUsageItem {
                kind: DiskItemKind::Worktrees,
                path: "/datos/worktrees".into(),
                size_bytes: 40 << 30,
            }],
            freeable_bytes: Some(12 << 30),
            checked_at_ms: 0,
            error: None,
            backup: Some(BackupStatus {
                last_at_ms: Some(omabot_proto::now_ms() - 5 * 3_600_000 - 1000),
                count: 7,
                total_bytes: 70 << 20,
                error: Some("no hay sitio en el disco".into()),
            }),
        };
        let t = disk_text(&d);
        assert!(
            t.contains("Copia diaria de tus datos: la última, hace 5 h (7 guardadas, 70.0 MB)"),
            "{t}"
        );
        assert!(t.contains("falló: no hay sitio en el disco"), "{t}");
        assert!(
            t.contains("/: 3.0 GB libres de 100.0 GB  ← poco disco"),
            "{t}"
        );
        assert!(t.contains("worktrees de tareas"), "{t}");
        assert!(t.contains("Se pueden liberar 12.0 GB"), "{t}");
        let p = FreeSpacePlan {
            dry_run: true,
            items: vec![FreeSpaceItem {
                path: "/datos/worktrees/x".into(),
                kind: FreeKind::Worktree,
                task_id: None,
                task_state: None,
                title: Some("Arreglar".into()),
                branch: None,
                size_bytes: 1 << 20,
                reason: "tarea fusionada".into(),
                removed: false,
                error: None,
            }],
            kept: Vec::new(),
            total_bytes: 1 << 20,
        };
        let t = plan_text(&p);
        assert!(t.starts_with("Se borraría:"), "{t}");
        assert!(t.contains("(simulacro)"), "{t}");
    }

    #[test]
    fn backup_line_says_what_stays_and_when_there_are_none() {
        let disk = |backup| DiskStatus {
            filesystems: Vec::new(),
            low: false,
            thresholds: DiskThresholds::default(),
            breakdown: Vec::new(),
            freeable_bytes: None,
            checked_at_ms: 0,
            error: None,
            backup: Some(backup),
        };
        let none = disk_text(&disk(BackupStatus {
            last_at_ms: None,
            count: 0,
            total_bytes: 0,
            error: None,
        }));
        assert!(
            none.contains("Copia diaria de tus datos: aún no hay ninguna"),
            "{none}"
        );
        assert!(!none.contains("sigue en estas copias"), "{none}");

        let some = disk_text(&disk(BackupStatus {
            last_at_ms: Some(omabot_proto::now_ms()),
            count: 1,
            total_bytes: 1 << 20,
            error: None,
        }));
        assert!(some.contains("la última, "), "{some}");
        assert!(
            some.contains("Lo que borres de la base sigue en estas copias"),
            "{some}"
        );
    }

    #[test]
    fn processes_grouped_by_bot() {
        let bot = BotId::now_v7();
        let names = HashMap::from([(bot, "Dev".to_owned())]);
        let p = BotProcess {
            pid: 4242,
            ppid: 1,
            pgid: 4242,
            bot_id: Some(bot),
            kind: ProcessKind::Turn,
            ref_id: None,
            command: "npm run dev".into(),
            cwd: Some("~/proyecto".into()),
            started_at_ms: Some(0),
            rss_bytes: Some(1 << 20),
            active: false,
        };
        let t = processes_text(&[p], &names, 60_000);
        assert!(t.starts_with("Dev\n"), "{t}");
        assert!(t.contains("4242  suelto"), "{t}");
        assert!(t.contains("npm run dev"), "{t}");
        assert!(t.contains("1 procesos, 1 sueltos"), "{t}");
    }
}
