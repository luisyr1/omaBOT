//! `omabot permisos BOT …`: las reglas de permisos de un bot (#69).

use std::io::Write;

use omabot_proto::{
    BotId, PermissionEffect, PermissionMode, PermissionRule, Reply, Request, to_line,
};

use crate::{Conn, Res, bot_by_ref, unexpected};

const USO: &str = "uso: omabot permisos BOT [--json] | añadir [--pos N] EFECTO REGLA | \
                   editar N EFECTO REGLA | quitar N | programador";
const AYUDA: &str = "Uso: omabot permisos BOT [--json] | añadir [--pos N] EFECTO REGLA | editar N EFECTO REGLA | quitar N | programador\n\
       omabot permisos --global [auto|preguntar]\n\n\
Lista reglas con `omabot permisos BOT`; usa `--json` para JSON.\n\
Ejemplos:\n\
  omabot permisos --global preguntar\n\
  omabot permisos Pixel auto\n\
  omabot permisos Pixel\n\
  omabot permisos Pixel añadir --pos 1 permitir Bash(git status)\n\
  omabot permisos Pixel editar 1 revisar Bash(git push)\n\
  omabot permisos Pixel quitar 1\n\
  omabot permisos Pixel programador\n\
  omabot bot Pixel permisos heredar";

pub fn cmd_bot_permissions(args: &[String]) -> Res<()> {
    match args {
        [_, command, rest @ ..] if command == "permisos" && help_requested(rest) => {
            println!("{AYUDA}");
            Ok(())
        }
        [bot, command, rest @ ..] if command == "permisos" => cmd_mode(Some(bot), rest),
        _ => Err("uso: omabot bot BOT permisos [auto|preguntar|heredar]".into()),
    }
}

fn cmd_mode(bot: Option<&str>, args: &[String]) -> Res<()> {
    if help_requested(args) {
        println!("{AYUDA}");
        return Ok(());
    }
    let mode = parse_mode(bot, args)?;
    let mut c = Conn::open()?;
    let bot_id = bot
        .map(|reference| {
            bot_by_ref(&mut c, reference)
                .map(|bot| bot.id)
                .map_err(classify_bot_lookup_error)
        })
        .transpose()?;
    let request = match mode {
        Some(mode) => Request::SetPermissionMode { bot_id, mode },
        None => Request::GetPermissionMode { bot_id },
    };
    match c.request(request)? {
        Reply::PermissionMode {
            effective,
            override_mode,
            ..
        } => {
            let mode = match effective {
                PermissionMode::Ask => "Preguntar",
                PermissionMode::Auto => "Automático",
            };
            let inheritance = if bot_id.is_some() && override_mode.is_none() {
                " (heredado)"
            } else {
                ""
            };
            println!("{mode}{inheritance}");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn parse_mode(bot: Option<&str>, args: &[String]) -> Res<Option<Option<PermissionMode>>> {
    match args {
        [] => Ok(None),
        [mode] if mode == "auto" => Ok(Some(Some(PermissionMode::Auto))),
        [mode] if mode == "preguntar" => Ok(Some(Some(PermissionMode::Ask))),
        [mode] if mode == "heredar" && bot.is_some() => Ok(Some(None)),
        _ => Err(if bot.is_none() {
            "modo global no válido: usa auto o preguntar; heredar solo está disponible para bots"
                .into()
        } else {
            "modo no válido: usa auto, preguntar o heredar (solo para bots)".into()
        }),
    }
}

pub fn cmd_permissions(args: &[String]) -> Res<()> {
    if help_requested(args) {
        println!("{AYUDA}");
        return Ok(());
    }
    if let [global, rest @ ..] = args
        && global == "--global"
    {
        return cmd_mode(None, rest);
    }
    let Some((reference, rest)) = args.split_first() else {
        return Err(format!("falta el bot. {AYUDA}"));
    };
    if reference.starts_with('-') {
        return Err(format!("falta el bot antes del argumento. {AYUDA}"));
    }
    validate_bot_args(rest)?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, reference).map_err(classify_bot_lookup_error)?;
    if rest.first().is_some_and(|command| command == "programador") {
        if rest.len() != 1 {
            return Err(USO.into());
        }
        return match c.request(Request::ApplyDeveloperPermissionRules { bot_id: bot.id })? {
            Reply::PermissionRules {
                rules,
                claude_allowed_tools,
                ..
            } => {
                println!("Reglas de programador aplicadas a {}.", bot.name);
                print!("{}", render(&bot.name, &rules, &claude_allowed_tools));
                Ok(())
            }
            other => Err(unexpected(&other)),
        };
    }
    let (rules, claude) = list(&mut c, bot.id)?;
    match rest.first().map(String::as_str) {
        Some("añadir" | "anadir" | "add") => {
            let (pos, words) = take_pos(&rest[1..])?;
            let rule = parse_rule(words)?;
            let mut next = rules;
            let at = pos.map_or(next.len(), |p| p.saturating_sub(1).min(next.len()));
            next.insert(at, rule.clone());
            save(&mut c, bot.id, next)?;
            println!(
                "Regla {} añadida a {}: {}",
                at + 1,
                bot.name,
                rule.describe()
            );
            Ok(())
        }
        Some("editar" | "edit") => {
            let (n, words) = rest[1..]
                .split_first()
                .ok_or_else(|| format!("falta el número de la regla. {USO}"))?;
            let i = index(n, rules.len())?;
            let rule = parse_rule(words)?;
            let mut next = rules;
            next[i] = rule.clone();
            save(&mut c, bot.id, next)?;
            println!("Regla {} de {}: {}", i + 1, bot.name, rule.describe());
            Ok(())
        }
        Some("quitar" | "borrar" | "rm") => {
            let [n] = &rest[1..] else {
                return Err(format!("falta el número de la regla. {USO}"));
            };
            let i = index(n, rules.len())?;
            let mut next = rules;
            let gone = next.remove(i);
            save(&mut c, bot.id, next)?;
            println!("Quitada de {}: {}", bot.name, gone.describe());
            Ok(())
        }
        _ => {
            let mut json = false;
            for a in rest {
                match a.as_str() {
                    "--json" => json = true,
                    other => return Err(format!("sobra «{other}». {USO}")),
                }
            }
            let mut out = std::io::stdout().lock();
            if json {
                for r in &rules {
                    let _ = out.write_all(to_line(r).as_bytes());
                }
                return Ok(());
            }
            let _ = out.write_all(render(&bot.name, &rules, &claude).as_bytes());
            Ok(())
        }
    }
}

fn help_requested(args: &[String]) -> bool {
    args.iter().any(|a| a == "-h" || a == "--help")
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

/// Comprueba toda la gramática antes de abrir el socket. Los textos de error no incluyen argumentos.
fn validate_bot_args(args: &[String]) -> Res<()> {
    match args.first().map(String::as_str) {
        None | Some("--json") if args.len() <= 1 => Ok(()),
        Some("auto" | "preguntar" | "heredar") if args.len() == 1 => Err(
            "modo de permisos no válido aquí: usa `omabot bot BOT permisos auto|preguntar|heredar`"
                .into(),
        ),
        Some("programador") if args.len() == 1 => Ok(()),
        Some("añadir" | "anadir" | "add") => {
            let (pos, words) = take_pos(&args[1..])?;
            let _ = pos;
            parse_rule(words).map(|_| ())
        }
        Some("editar" | "edit") => {
            let Some((n, words)) = args[1..].split_first() else {
                return Err(format!("falta el número de la regla. {AYUDA}"));
            };
            if n.parse::<usize>().ok().filter(|n| *n > 0).is_none() {
                return Err("número de regla inválido; indica un entero positivo, por ejemplo: editar 1 permitir Bash(git status)".into());
            }
            parse_rule(words).map(|_| ())
        }
        Some("quitar" | "borrar" | "rm")
            if args.len() == 2 && args[1].parse::<usize>().ok().filter(|n| *n > 0).is_some() =>
        {
            Ok(())
        }
        None => Ok(()),
        _ if args.iter().all(|a| a == "--json") => Ok(()),
        _ => Err(format!("argumentos de permisos no válidos. {USO}")),
    }
}

fn list(c: &mut Conn, bot_id: BotId) -> Res<(Vec<PermissionRule>, Vec<String>)> {
    match c.request(Request::ListPermissionRules { bot_id })? {
        Reply::PermissionRules {
            rules,
            claude_allowed_tools,
            ..
        } => Ok((rules, claude_allowed_tools)),
        other => Err(unexpected(&other)),
    }
}

fn save(c: &mut Conn, bot_id: BotId, rules: Vec<PermissionRule>) -> Res<()> {
    match c.request(Request::SetPermissionRules { bot_id, rules })? {
        Reply::PermissionRules { .. } => Ok(()),
        other => Err(unexpected(&other)),
    }
}

/// `--pos N` delante de la regla.
fn take_pos(args: &[String]) -> Res<(Option<usize>, &[String])> {
    match args {
        [flag, n, rest @ ..] if flag == "--pos" => {
            let n = n
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| "posición inválida: indica un entero positivo".to_owned())?;
            Ok((Some(n), rest))
        }
        _ => Ok((None, args)),
    }
}

/// `EFECTO REGLA…` (la regla puede venir en varias palabras: `Bash(git status*)`).
fn parse_rule(words: &[String]) -> Res<PermissionRule> {
    let Some((effect, rule)) = words.split_first().filter(|(_, r)| !r.is_empty()) else {
        return Err(format!("falta el efecto o la regla. {USO}"));
    };
    let effect = PermissionEffect::parse(effect).ok_or_else(|| {
        "efecto desconocido: usa permitir, revisar, preguntar o denegar (allow, review, ask, deny)"
            .to_owned()
    })?;
    PermissionRule::parse(effect, &rule.join(" ")).map_err(|error| {
        let error = error.to_string();
        if error == "contiene varias reglas: añade cada regla por separado" {
            error
        } else {
            "regla no válida: revisa la herramienta, los paréntesis y el alcance".into()
        }
    })
}

fn index(n: &str, len: usize) -> Res<usize> {
    n.parse::<usize>()
        .ok()
        .filter(|n| (1..=len).contains(n))
        .map(|n| n - 1)
        .ok_or_else(|| format!("no hay regla {n} (hay {len})"))
}

/// Lista legible: número, efecto, regla y nota; y lo que va a Claude Code tal cual.
pub(crate) fn render(bot: &str, rules: &[PermissionRule], claude: &[String]) -> String {
    if rules.is_empty() {
        return format!(
            "{bot} no tiene reglas de permisos: lo que pida su motor se pregunta y las \
             herramientas de omaBOT van según sus capacidades.\n"
        );
    }
    let mut out = format!(
        "Reglas de {bot} (gana deny sobre ask y ask sobre allow; sin regla, se pregunta):\n"
    );
    for (i, r) in rules.iter().enumerate() {
        out.push_str(&format!(
            "{:>3}. {:<9} {}{}",
            i + 1,
            r.effect.label(),
            r.pattern(),
            r.origins_suffix()
        ));
        if r.worktree_only() {
            out.push_str("  · Solo en el worktree de la tarea");
        }
        if let Some(note) = &r.note {
            out.push_str(&format!("  · {note}"));
        }
        out.push('\n');
    }
    if !claude.is_empty() {
        out.push_str(&format!(
            "A Claude Code de antemano (--allowedTools): {}\n",
            claude.join(", ")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &[&str]) -> Vec<String> {
        s.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn parses_effect_and_rule_in_several_words() {
        let r = parse_rule(&words(&["permitir", "Bash(git", "status*)"])).unwrap();
        assert_eq!(r.describe(), "allow Bash(git status*)");
        let r = parse_rule(&words(&["deny", "pr_create"])).unwrap();
        assert_eq!(r.describe(), "deny pr_create");
        assert!(parse_rule(&words(&["quizá", "Bash"])).is_err());
        assert!(parse_rule(&words(&["allow"])).is_err());
        assert!(parse_rule(&words(&["allow", "Bash(x"])).is_err());
        // Con origen (#342).
        let r = parse_rule(&words(&["permitir", "Bash(git", "push:*)", "@persona"])).unwrap();
        assert_eq!(r.describe(), "allow Bash(git push:*) @person");
        let args = words(&["--pos", "2", "ask", "Edit"]);
        let (pos, rest) = take_pos(&args).unwrap();
        assert_eq!((pos, rest.len()), (Some(2), 2));
        assert!(take_pos(&words(&["--pos", "0", "ask"])).is_err());
        assert_eq!(index("1", 1), Ok(0));
        assert!(index("2", 1).is_err());
    }

    #[test]
    fn pasted_rules_get_an_actionable_error_without_splitting_arguments() {
        let error = parse_rule(&words(&["permitir", "Bash(a:*), Bash(b:*)"])).unwrap_err();
        assert!(error.contains("cada regla por separado"), "{error}");
        let rule = parse_rule(&words(&[
            "permitir",
            "Bash(cargo test --features a,b) @persona,bot",
        ]))
        .unwrap();
        assert_eq!(rule.scope, "cargo test --features a,b");
        assert_eq!(rule.origins.len(), 2);
    }

    #[test]
    fn renders_rules() {
        assert!(render("Pixel", &[], &[]).contains("no tiene reglas"));
        let mut r = PermissionRule::parse(PermissionEffect::Allow, "Bash(cargo test)").unwrap();
        r.note = Some("«Siempre» en la pregunta x".into());
        let text = render(
            "Pixel",
            &[
                r,
                PermissionRule::parse(PermissionEffect::Deny, "Bash(rm*)").unwrap(),
            ],
            &["Bash(cargo test)".into()],
        );
        assert!(
            text.contains("  1. Permitir  Bash(cargo test)  · «Siempre»"),
            "{text}"
        );
        assert!(text.contains("  2. Denegar   Bash(rm*)"), "{text}");
        assert!(text.contains("--allowedTools): Bash(cargo test)"), "{text}");
    }

    #[test]
    fn help_and_usage_validation_are_pure() {
        assert!(help_requested(&words(&["--help"])));
        assert!(help_requested(&words(&["-h"])));
        assert!(!help_requested(&words(&["--json"])));
        assert!(AYUDA.contains("omabot permisos --global"));
        assert!(AYUDA.contains("programador"));
        assert!(validate_bot_args(&words(&["--json"])).is_ok());
        assert!(
            validate_bot_args(&words(&[
                "añadir",
                "--pos",
                "2",
                "permitir",
                "Bash(git status)"
            ]))
            .is_ok()
        );
        assert!(validate_bot_args(&words(&["editar", "x", "allow", "Bash(x)"])).is_err());
        assert!(validate_bot_args(&words(&["quitar", "0"])).is_err());
        assert!(validate_bot_args(&words(&["--json", "extra"])).is_err());
    }

    #[test]
    fn global_inherit_has_actionable_rejection() {
        let error = parse_mode(None, &words(&["heredar"])).unwrap_err();
        assert!(error.contains("solo está disponible para bots"));
        assert_eq!(
            parse_mode(Some("Pixel"), &words(&["heredar"])).unwrap(),
            Some(None)
        );
    }

    #[test]
    fn invalid_arguments_and_bot_lookup_errors_do_not_echo_input() {
        let injected = "--unknown\n\x1b[31mSECRET\x1b[0m";
        for error in [
            validate_bot_args(&words(&[injected])).unwrap_err(),
            validate_bot_args(&words(&["--json", injected])).unwrap_err(),
            take_pos(&words(&["--pos", injected])).unwrap_err(),
            parse_rule(&words(&[injected, "Bash(*)"])).unwrap_err(),
            parse_rule(&words(&["permitir", &format!("Bash({injected}")])).unwrap_err(),
            classify_bot_lookup_error(format!(
                "no hay ningún bot «{injected}» (mira `omabot bots`)"
            )),
        ] {
            assert!(!error.contains(injected));
            assert!(!error.contains('\n'));
            assert!(!error.contains('\x1b'));
            assert!(!error.contains("SECRET"));
        }
    }

    #[test]
    fn bot_lookup_classification_preserves_operational_errors() {
        let empty_team = "todavía no hay bots en el equipo. Crea el primero".to_owned();
        let absent_bot = "no hay ningún bot «Pixel» (mira `omabot bots`)".to_owned();
        let transport = "fallo al conectar con el socket".to_owned();
        let unexpected = "respuesta inesperada: Error".to_owned();

        assert_eq!(classify_bot_lookup_error(empty_team), bot_not_found());
        assert_eq!(classify_bot_lookup_error(absent_bot), bot_not_found());
        assert_eq!(classify_bot_lookup_error(transport.clone()), transport);
        assert_eq!(classify_bot_lookup_error(unexpected.clone()), unexpected);
    }
}
