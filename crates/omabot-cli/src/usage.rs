//! `omabot uso …`: uso, cuotas y coste de los motores (#38).

use omabot_proto::{
    BUDGET_WARN, Reply, Request, TurnOrigin, UsageBudget, UsageGroup, UsageRange, UsageReport,
    UsageTotals, fmt_tokens, to_line,
};

use crate::{Conn, Res, bot_by_ref, unexpected};

const USO: &str = "uso: omabot uso [--dia|--semana|--mes] [--por bot|motor|dia] [--json] | \
                   omabot uso limite MOTOR|@BOT dia|semana|mes [--tokens N] [--dolares X] | \
                   omabot uso limite MOTOR|@BOT dia|semana|mes --quitar";

pub fn cmd_usage(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        Some("limite" | "límite") => cmd_budget(&args[1..]),
        _ => cmd_report(args),
    }
}

/// Opciones del informe: ventana, agrupación y `--json`.
pub fn parse_report(args: &[String]) -> Res<(UsageRange, UsageGroup, bool)> {
    let (mut range, mut group, mut json) = (UsageRange::Day, UsageGroup::Engine, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dia" | "--día" | "--hoy" => range = UsageRange::Day,
            "--semana" => range = UsageRange::Week,
            "--mes" => range = UsageRange::Month,
            "--json" => json = true,
            "--por" => {
                group = match it.next().map(String::as_str) {
                    Some("bot" | "bots") => UsageGroup::Bot,
                    Some("motor" | "motores") => UsageGroup::Engine,
                    Some("dia" | "día" | "dias" | "días") => UsageGroup::Day,
                    Some(other) => return Err(format!("--por {other}: bot, motor o dia. {USO}")),
                    None => return Err(format!("falta el valor de --por. {USO}")),
                }
            }
            other => return Err(format!("opción desconocida: {other}. {USO}")),
        }
    }
    Ok((range, group, json))
}

fn cmd_report(args: &[String]) -> Res<()> {
    let (range, group_by, json) = parse_report(args)?;
    let mut c = Conn::open()?;
    let reply = c.request(Request::Usage {
        range: Some(range),
        group_by: Some(group_by),
    })?;
    let Reply::Usage { report } = &reply else {
        return Err(unexpected(&reply));
    };
    if json {
        print!("{}", to_line(&reply));
        return Ok(());
    }
    print!("{}", render(report, now_ms()));
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// «12 turnos · 1,2 M tokens · 40 k de caché · 0,42 $ · 3 min».
fn totals_line(t: &UsageTotals) -> String {
    let mut s = format!(
        "{} {} · {} tokens ({} entrada, {} salida)",
        t.turns,
        if t.turns == 1 { "turno" } else { "turnos" },
        fmt_tokens(t.tokens()),
        fmt_tokens(t.input_tokens),
        fmt_tokens(t.output_tokens),
    );
    let cache = t.cache_read_tokens + t.cache_write_tokens;
    if cache > 0 {
        s.push_str(&format!(" · {} de caché", fmt_tokens(cache)));
    }
    s.push_str(&format!(" · {}", t.cost_text()));
    if t.unverified_turns > 0 {
        s.push_str(&format!(
            " · uso no fiable ({} informes)",
            t.unverified_turns
        ));
    }
    if t.duration_ms >= 60_000 {
        s.push_str(&format!(" · {} min", t.duration_ms / 60_000));
    }
    s
}

/// Barra de texto de `used` (0–1) con la marca de ritmo `pace` («|»).
pub fn bar(used: f64, pace: f64, width: usize) -> String {
    let fill = ((used.clamp(0.0, 1.0)) * width as f64).round() as usize;
    let mark = ((pace.clamp(0.0, 1.0)) * width as f64).round() as usize;
    (0..width)
        .map(|i| match (i == mark.min(width - 1), i < fill) {
            (true, _) => '|',
            (false, true) => '█',
            (false, false) => '░',
        })
        .collect()
}

pub fn render(r: &UsageReport, now: i64) -> String {
    let by = match r.group_by {
        UsageGroup::Bot => "bot",
        UsageGroup::Engine => "motor",
        UsageGroup::Day => "día",
    };
    let mut out = format!("Uso de {} por {by}\n", r.range.label());
    if r.rows.is_empty() {
        out.push_str("  Sin turnos con uso informado.\n");
    }
    let width = r
        .rows
        .iter()
        .map(|row| row.label.chars().count())
        .max()
        .unwrap_or(0);
    for row in &r.rows {
        out.push_str(&format!(
            "  {:<width$}  {}\n",
            row.label,
            totals_line(&row.totals)
        ));
    }
    if r.rows.len() > 1 {
        out.push_str(&format!(
            "  {:<width$}  {}\n",
            "Total",
            totals_line(&r.total)
        ));
    }
    if !r.origins.is_empty() {
        let sum = |person: bool| -> u32 {
            r.origins
                .iter()
                .filter(|o| (o.origin == TurnOrigin::Person) == person)
                .map(|o| o.turns)
                .sum()
        };
        let mut why: Vec<(&str, u32)> = Vec::new();
        for origin in TurnOrigin::ALL {
            let n = r
                .origins
                .iter()
                .filter(|o| o.origin == origin && origin != TurnOrigin::Person)
                .map(|o| o.turns)
                .sum();
            if n > 0 {
                why.push((origin.label(), n));
            }
        }
        let why: Vec<String> = why.iter().map(|(l, n)| format!("{n} por {l}")).collect();
        out.push_str(&format!(
            "  Turnos pedidos por ti: {} · automáticos: {}{}\n",
            sum(true),
            sum(false),
            if why.is_empty() {
                String::new()
            } else {
                format!(" ({})", why.join(", "))
            }
        ));
    }
    if r.total.unpriced > 0 || r.rows.iter().any(|row| row.totals.unpriced > 0) {
        out.push_str("  «—»: el motor no informa del coste (omaBOT no inventa precios).\n");
    }
    if !r.budgets.is_empty() {
        out.push_str("\nLímites (| = ritmo: lo que ha pasado de la ventana)\n");
        for b in &r.budgets {
            let warn = if b.used_fraction >= 1.0 {
                " · AGOTADO"
            } else if b.used_fraction >= BUDGET_WARN {
                " · cerca del límite"
            } else if b.used_fraction > b.elapsed_fraction {
                " · por delante del ritmo"
            } else {
                ""
            };
            out.push_str(&format!(
                "  {} {:>3.0} %  {} ({}){warn}{}\n",
                bar(b.used_fraction, b.elapsed_fraction, 20),
                b.used_fraction * 100.0,
                b.label,
                b.budget.describe(),
                if b.used.unverified_turns > 0 {
                    " · incluye uso no fiable"
                } else {
                    ""
                },
            ));
        }
    }
    for l in &r.limits {
        let when = match l.resets_at_ms {
            Some(at) => format!(
                "se reinicia en {} min",
                ((at - now).max(0) as u64).div_ceil(60_000)
            ),
            None => "sin hora de reinicio conocida".into(),
        };
        out.push_str(&format!(
            "\n{}: límite de uso de la suscripción agotado, {when}.",
            l.engine
        ));
    }
    if !r.limits.is_empty() {
        out.push('\n');
    }
    out
}

fn parse_window(w: &str) -> Res<UsageRange> {
    match w {
        "dia" | "día" | "diario" => Ok(UsageRange::Day),
        "semana" | "semanal" => Ok(UsageRange::Week),
        "mes" | "mensual" => Ok(UsageRange::Month),
        other => Err(format!("ventana «{other}»: dia, semana o mes. {USO}")),
    }
}

/// Dólares con punto o coma decimal a millonésimas.
fn parse_usd(s: &str) -> Res<u64> {
    let v: f64 = s
        .replace(',', ".")
        .parse()
        .map_err(|_| format!("«{s}» no es una cantidad de dólares"))?;
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("«{s}» no es una cantidad de dólares"));
    }
    Ok((v * 1_000_000.0).round() as u64)
}

fn cmd_budget(args: &[String]) -> Res<()> {
    let (Some(target), Some(window)) = (args.first(), args.get(1)) else {
        return Err(format!("faltan el motor o el bot y la ventana. {USO}"));
    };
    let window = parse_window(window)?;
    let (mut tokens, mut usd, mut remove) = (None, None, false);
    let mut it = args[2..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--tokens" => {
                let v = it.next().ok_or("falta el valor de --tokens")?;
                tokens = Some(
                    v.replace(['.', '_'], "")
                        .parse::<u64>()
                        .map_err(|_| format!("«{v}» no es un número de tokens"))?,
                );
            }
            "--dolares" | "--dólares" => {
                usd = Some(parse_usd(it.next().ok_or("falta el valor de --dolares")?)?);
            }
            "--quitar" => remove = true,
            other => return Err(format!("opción desconocida: {other}. {USO}")),
        }
    }
    let mut c = Conn::open()?;
    let (engine, bot_id) = match target.strip_prefix('@') {
        Some(name) => (None, Some(bot_by_ref(&mut c, name)?.id)),
        None => (Some(target.clone()), None),
    };
    let reply = c.request(Request::Usage {
        range: None,
        group_by: None,
    })?;
    let Reply::Usage { report } = reply else {
        return Err(unexpected(&reply));
    };
    let mut budgets: Vec<UsageBudget> = report.budgets.into_iter().map(|b| b.budget).collect();
    let new = UsageBudget {
        engine,
        bot_id,
        window,
        max_tokens: tokens,
        max_cost_micros: usd,
    };
    budgets.retain(|b| !b.same_target(&new));
    if !remove {
        if tokens.is_none() && usd.is_none() {
            return Err(format!("di --tokens, --dolares o --quitar. {USO}"));
        }
        budgets.push(new.clone());
    }
    let reply = c.request(Request::SetUsageBudgets { budgets })?;
    let Reply::UsageBudgets { .. } = reply else {
        return Err(unexpected(&reply));
    };
    if remove {
        println!("Límite {} de {target} quitado.", window.adjective());
    } else {
        println!("Límite de {target}: {}.", new.describe());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{BudgetStatus, EngineLimit, UsageRow};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn parses_windows_and_groups() {
        assert_eq!(
            parse_report(&s(&[])).unwrap(),
            (UsageRange::Day, UsageGroup::Engine, false)
        );
        assert_eq!(
            parse_report(&s(&["--semana", "--por", "bot", "--json"])).unwrap(),
            (UsageRange::Week, UsageGroup::Bot, true)
        );
        assert_eq!(
            parse_report(&s(&["--mes", "--por", "dia"])).unwrap().1,
            UsageGroup::Day
        );
        assert!(parse_report(&s(&["--por", "luna"])).is_err());
        assert!(parse_report(&s(&["--por"])).is_err());
        assert_eq!(parse_usd("2,5").unwrap(), 2_500_000);
        assert!(parse_usd("-1").is_err());
        assert_eq!(parse_window("semana").unwrap(), UsageRange::Week);
    }

    #[test]
    fn renders_rows_budgets_pace_and_limits() {
        let t = |turns, input, cost| UsageTotals {
            turns,
            input_tokens: input,
            output_tokens: 1000,
            cost_micros: cost,
            unpriced: if cost.is_none() { turns } else { 0 },
            ..Default::default()
        };
        let report = UsageReport {
            range: UsageRange::Day,
            group_by: UsageGroup::Engine,
            since_ms: 0,
            until_ms: 86_400_000,
            total: t(3, 21_000, Some(420_000)),
            rows: vec![
                UsageRow {
                    key: "claude".into(),
                    label: "claude".into(),
                    totals: t(2, 20_000, Some(420_000)),
                },
                UsageRow {
                    key: "ollama".into(),
                    label: "ollama".into(),
                    totals: t(1, 1_000, None),
                },
            ],
            budgets: vec![BudgetStatus {
                budget: UsageBudget {
                    engine: Some("claude".into()),
                    bot_id: None,
                    window: UsageRange::Day,
                    max_tokens: Some(25_000),
                    max_cost_micros: None,
                },
                label: "claude".into(),
                window_start_ms: 0,
                window_end_ms: 86_400_000,
                used: t(2, 20_000, Some(420_000)),
                used_fraction: 0.88,
                elapsed_fraction: 0.5,
            }],
            limits: vec![EngineLimit {
                engine: "codex".into(),
                at_ms: 0,
                resets_at_ms: Some(30 * 60_000),
            }],
            origins: [(TurnOrigin::Person, 1), (TurnOrigin::System, 2)]
                .map(|(origin, turns)| omabot_proto::TurnsByOrigin {
                    bot_id: Default::default(),
                    origin,
                    turns,
                })
                .into(),
        };
        let text = render(&report, 0);
        assert!(text.starts_with("Uso de hoy por motor\n"), "{text}");
        assert!(
            text.contains("claude  2 turnos · 21 k tokens (20 k entrada, 1 k salida) · 0,42 $"),
            "{text}"
        );
        assert!(
            text.contains("ollama  1 turno · 2 k tokens (1 k entrada, 1 k salida) · —"),
            "{text}"
        );
        assert!(text.contains("omaBOT no inventa precios"), "{text}");
        assert!(
            text.contains("Turnos pedidos por ti: 1 · automáticos: 2 (2 por un aviso del daemon)"),
            "{text}"
        );
        assert!(
            text.contains(" 88 %  claude (25 k tokens al día) · cerca del límite"),
            "{text}"
        );
        assert!(
            text.contains("codex: límite de uso de la suscripción agotado, se reinicia en 30 min."),
            "{text}"
        );
        assert_eq!(bar(0.5, 0.25, 8), "██|█░░░░");
        assert_eq!(bar(0.0, 1.0, 4), "░░░|");
    }
}
