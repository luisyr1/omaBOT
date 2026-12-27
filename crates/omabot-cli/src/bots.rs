//! Alta de bots por el mismo protocolo que usa la app.

use omabot_proto::{BotSpec, BotTemplate, Reply, Request};

use crate::{Conn, Res, unexpected};

const BOTS_HELP: &str = "\
omabot bots — consulta los bots del equipo

Uso:
  omabot bots                         Lista los bots
  omabot bots create --name NOMBRE --engine MOTOR [--role PLANTILLA | --template PLANTILLA]
  omabot bots -h | --help             Muestra esta ayuda
  omabot bots create -h | --help      Muestra la ayuda de alta

Ejemplo:
  omabot bots create --name Lumi --engine claude-code --role developer

Las capacidades sugeridas por una plantilla se conceden aparte.
";

const CREATE_HELP: &str = "\
omabot bots create — crea un bot

Uso:
  omabot bots create --name NOMBRE --engine MOTOR [--role PLANTILLA | --template PLANTILLA]

Ejemplo:
  omabot bots create --name Lumi --engine claude-code --role developer

Las capacidades sugeridas por una plantilla se conceden aparte.
";

const BOTS_HELP_EN: &str = "\
omabot bots — view the team's bots

Usage:
  omabot bots                         List bots
  omabot bots create --name NAME --engine ENGINE [--role TEMPLATE | --template TEMPLATE]
  omabot bots -h | --help             Show this help
  omabot bots create -h | --help      Show creation help

Example:
  omabot bots create --name Lumi --engine claude-code --role developer

Capabilities suggested by a template are granted separately.
";

const CREATE_HELP_EN: &str = "\
omabot bots create — create a bot

Usage:
  omabot bots create --name NAME --engine ENGINE [--role TEMPLATE | --template TEMPLATE]

Example:
  omabot bots create --name Lumi --engine claude-code --role developer

Capabilities suggested by a template are granted separately.
";

fn language() -> bool {
    crate::help_is_english(
        std::env::var("LC_ALL").ok().as_deref(),
        std::env::var("LC_MESSAGES").ok().as_deref(),
        std::env::var("LANG").ok().as_deref(),
    )
}

fn help(args: &[String], english: bool) -> &'static str {
    match (args.first().is_some_and(|arg| arg == "create"), english) {
        (true, true) => CREATE_HELP_EN,
        (true, false) => CREATE_HELP,
        (false, true) => BOTS_HELP_EN,
        (false, false) => BOTS_HELP,
    }
}

fn created_message(name: &str, id: &str, english: bool) -> String {
    format!(
        "{}: {name} ({id})",
        if english { "Bot created" } else { "Bot creado" }
    )
}

fn is_help(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "-h" || arg == "--help")
}

fn unknown_action(action: &str, english: bool) -> String {
    if english {
        return format!(
            "unknown bots subcommand: {action}. Use `omabot bots --help` to see available commands."
        );
    }
    format!(
        "subcomando de bots desconocido: {action}. Usa `omabot bots --help` para ver los comandos disponibles."
    )
}

fn parse_create(args: &[String], english: bool) -> Res<BotSpec> {
    let mut name = None;
    let mut engine = None;
    let mut template = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let target = match flag.as_str() {
            "--name" => &mut name,
            "--engine" => &mut engine,
            "--role" | "--template" => &mut template,
            _ => {
                if english {
                    return Err(format!(
                        "unknown option: {flag}. See `omabot bots create --help`."
                    ));
                }
                return Err(format!(
                    "opción desconocida: {flag}. Consulta `omabot bots create --help`."
                ));
            }
        };
        if target.is_some() {
            if english {
                return Err(format!(
                    "repeated option: {flag}. See `omabot bots create --help`."
                ));
            }
            return Err(format!(
                "opción repetida: {flag}. Consulta `omabot bots create --help`."
            ));
        }
        let value = args.next().map(|s| s.trim()).filter(|s| !s.is_empty() && !s.starts_with('-'))
            .ok_or_else(|| if english {
                format!("missing value for {flag}. Example: `omabot bots create --name Lumi --engine claude-code`.")
            } else {
                format!("falta el valor de {flag}. Ejemplo: `omabot bots create --name Lumi --engine claude-code`.")
            })?;
        *target = Some(value.to_owned());
    }
    let name = name.ok_or_else(|| {
        if english {
            "missing --name NAME. Example: `omabot bots create --name Lumi --engine claude-code`."
        } else {
            "falta --name NOMBRE. Ejemplo: `omabot bots create --name Lumi --engine claude-code`."
        }
        .to_owned()
    })?;
    let engine = engine.ok_or_else(|| {
        if english { "missing --engine ENGINE. Example: `omabot bots create --name Lumi --engine claude-code`." } else { "falta --engine MOTOR. Ejemplo: `omabot bots create --name Lumi --engine claude-code`." }
            .to_owned()
    })?;
    let mut spec = BotSpec::new(name);
    spec.engine = Some(engine);
    spec.template = template;
    Ok(spec)
}

fn apply_template(
    spec: &mut BotSpec,
    templates: Vec<BotTemplate>,
    id: &str,
    english: bool,
) -> Res<()> {
    let Some(template) = templates.iter().find(|template| template.id == id) else {
        let mut available = templates
            .iter()
            .map(|template| template.id.as_str())
            .collect::<Vec<_>>();
        available.sort_unstable();
        let choices = if available.is_empty() {
            if english { "none" } else { "ninguna" }.to_owned()
        } else {
            available.join(", ")
        };
        if english {
            return Err(format!(
                "unknown template: {id}. Available templates: {choices}. See `omabot bots create --help`."
            ));
        }
        return Err(format!(
            "plantilla desconocida: {id}. Plantillas disponibles: {choices}. Consulta `omabot bots create --help`."
        ));
    };
    spec.soul = Some(template.soul.clone());
    spec.instructions = Some(template.instructions.clone());
    spec.mascot = Some(template.mascot.clone());
    // Las capacidades sugeridas por la plantilla se conceden aparte.
    spec.capabilities.clear();
    spec.is_front = false;
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Res<()> {
    let english = language();
    if is_help(args) {
        println!("{}", help(args, english));
        return Ok(());
    }
    let Some((action, rest)) = args.split_first() else {
        return crate::cmd_bots();
    };
    if action != "create" {
        return Err(unknown_action(action, english));
    }
    let mut spec = parse_create(rest, english)?;
    let mut conn = Conn::open()?;
    if let Some(id) = spec.template.clone() {
        let Reply::Templates { templates, .. } = conn.request(Request::ListTemplates)? else {
            return Err(if english {
                "the daemon did not return the template catalog"
            } else {
                "el daemon no devolvió el catálogo de plantillas"
            }
            .into());
        };
        apply_template(&mut spec, templates, &id, english)?;
    }
    match conn.request(Request::CreateBot(spec))? {
        Reply::Bot { bot } => {
            println!(
                "{}",
                created_message(&bot.name, &bot.id.to_string(), english)
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::MascotLook;

    fn parse(args: &[&str]) -> Res<BotSpec> {
        parse_create(
            &args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>(),
            false,
        )
    }

    fn template(id: &str) -> BotTemplate {
        BotTemplate {
            id: id.into(),
            name: id.into(),
            short: None,
            group: "test".into(),
            blurb: "ficticia".into(),
            soul: "alma".into(),
            instructions: "instrucciones".into(),
            capabilities: vec!["dev".into()],
            mascot: MascotLook::new("owl", "flat", "#336699"),
        }
    }

    #[test]
    fn help_is_explicit_for_both_commands() {
        for help in ["-h", "--help"] {
            assert!(is_help(&[help.into()]));
            assert!(is_help(&["create".into(), help.into()]));
        }
        assert!(BOTS_HELP.contains("omabot bots create --name NOMBRE"));
        assert!(CREATE_HELP.contains("capacidades"));
    }

    #[test]
    fn create_errors_are_actionable() {
        assert!(parse(&[]).unwrap_err().contains("--name"));
        assert!(parse(&["--name", "Lumi"]).unwrap_err().contains("--engine"));
        assert!(
            parse(&["--name", "Lumi", "--name", "Otra", "--engine", "fake"])
                .unwrap_err()
                .contains("repetida")
        );
        assert!(
            parse(&["--name", "Lumi", "--engine", "fake", "--extra"])
                .unwrap_err()
                .contains("desconocida")
        );
        assert!(unknown_action("listar", false).contains("omabot bots --help"));
    }

    #[test]
    fn localized_help_and_errors_are_deterministic() {
        let args = |values: &[&str]| values.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        for (locale, english) in [("es_ES.UTF-8", false), ("en_US.UTF-8", true)] {
            let selected = crate::help_is_english(Some(locale), Some("fr"), Some("fr"));
            assert_eq!(selected, english);
            assert!(help(&args(&["--help"]), selected).contains(if english {
                "List bots"
            } else {
                "Lista los bots"
            }));
            assert!(
                help(&args(&["create", "--help"]), selected).contains(if english {
                    "create a bot"
                } else {
                    "crea un bot"
                })
            );
            for (input, es, en) in [
                (vec![], "falta --name NOMBRE", "missing --name NAME"),
                (
                    vec!["--name", "Lumi"],
                    "falta --engine MOTOR",
                    "missing --engine ENGINE",
                ),
                (
                    vec!["--name"],
                    "falta el valor de --name",
                    "missing value for --name",
                ),
                (
                    vec!["--bad"],
                    "opción desconocida: --bad",
                    "unknown option: --bad",
                ),
                (
                    vec!["--name", "Lumi", "--name"],
                    "opción repetida: --name",
                    "repeated option: --name",
                ),
            ] {
                assert!(
                    parse_create(&args(&input), selected)
                        .unwrap_err()
                        .contains(if english { en } else { es })
                );
            }
            assert!(unknown_action("bad", selected).contains(if english {
                "unknown bots subcommand"
            } else {
                "subcomando de bots desconocido"
            }));
            let error =
                apply_template(&mut BotSpec::new("Lumi"), vec![], "missing", selected).unwrap_err();
            assert!(error.contains(if english {
                "Available templates: none"
            } else {
                "Plantillas disponibles: ninguna"
            }));
        }
        assert!(crate::help_is_english(Some(""), Some("en_GB"), Some("es")));
        assert!(!crate::help_is_english(Some("es"), Some("en"), Some("en")));
        assert!(crate::help_is_english(None, None, Some("en")));
    }

    #[test]
    fn creation_output_preserves_name_and_id_in_both_languages() {
        assert_eq!(
            created_message(
                "Lumi Original",
                "00000000-0000-0000-0000-000000000127",
                false
            ),
            "Bot creado: Lumi Original (00000000-0000-0000-0000-000000000127)"
        );
        assert_eq!(
            created_message(
                "Lumi Original",
                "00000000-0000-0000-0000-000000000127",
                true
            ),
            "Bot created: Lumi Original (00000000-0000-0000-0000-000000000127)"
        );
    }

    #[test]
    fn applies_template_without_implicit_capabilities_or_front_status() {
        let mut spec = BotSpec::new("Lumi");
        spec.capabilities = vec!["worker".into()];
        spec.is_front = true;
        apply_template(&mut spec, vec![template("developer")], "developer", false).unwrap();
        assert_eq!(spec.soul.as_deref(), Some("alma"));
        assert_eq!(spec.instructions.as_deref(), Some("instrucciones"));
        assert!(spec.capabilities.is_empty());
        assert!(!spec.is_front);
    }

    #[test]
    fn invalid_template_lists_sorted_available_ids() {
        let mut spec = BotSpec::new("Lumi");
        let error = apply_template(
            &mut spec,
            vec![template("writer"), template("developer")],
            "missing",
            false,
        )
        .unwrap_err();
        assert!(error.contains("developer, writer"));
        assert!(error.contains("omabot bots create --help"));
    }
}
