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

fn is_help(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "-h" || arg == "--help")
}

fn unknown_action(action: &str) -> String {
    format!(
        "subcomando de bots desconocido: {action}. Usa `omabot bots --help` para ver los comandos disponibles."
    )
}

fn parse_create(args: &[String]) -> Res<BotSpec> {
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
                return Err(format!(
                    "opción desconocida: {flag}. Consulta `omabot bots create --help`."
                ));
            }
        };
        if target.is_some() {
            return Err(format!(
                "opción repetida: {flag}. Consulta `omabot bots create --help`."
            ));
        }
        let value = args.next().map(|s| s.trim()).filter(|s| !s.is_empty() && !s.starts_with('-'))
            .ok_or_else(|| format!("falta el valor de {flag}. Ejemplo: `omabot bots create --name Lumi --engine claude-code`."))?;
        *target = Some(value.to_owned());
    }
    let name = name.ok_or_else(|| {
        "falta --name NOMBRE. Ejemplo: `omabot bots create --name Lumi --engine claude-code`."
            .to_owned()
    })?;
    let engine = engine.ok_or_else(|| {
        "falta --engine MOTOR. Ejemplo: `omabot bots create --name Lumi --engine claude-code`."
            .to_owned()
    })?;
    let mut spec = BotSpec::new(name);
    spec.engine = Some(engine);
    spec.template = template;
    Ok(spec)
}

fn apply_template(spec: &mut BotSpec, templates: Vec<BotTemplate>, id: &str) -> Res<()> {
    let Some(template) = templates.iter().find(|template| template.id == id) else {
        let mut available = templates
            .iter()
            .map(|template| template.id.as_str())
            .collect::<Vec<_>>();
        available.sort_unstable();
        let choices = if available.is_empty() {
            "ninguna".to_owned()
        } else {
            available.join(", ")
        };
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
    if is_help(args) {
        println!(
            "{}",
            if args.first().is_some_and(|arg| arg == "create") {
                CREATE_HELP
            } else {
                BOTS_HELP
            }
        );
        return Ok(());
    }
    let Some((action, rest)) = args.split_first() else {
        return crate::cmd_bots();
    };
    if action != "create" {
        return Err(unknown_action(action));
    }
    let mut spec = parse_create(rest)?;
    let mut conn = Conn::open()?;
    if let Some(id) = spec.template.clone() {
        let Reply::Templates { templates, .. } = conn.request(Request::ListTemplates)? else {
            return Err("el daemon no devolvió el catálogo de plantillas".into());
        };
        apply_template(&mut spec, templates, &id)?;
    }
    match conn.request(Request::CreateBot(spec))? {
        Reply::Bot { bot } => {
            println!("Bot creado: {} ({})", bot.name, bot.id);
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
        parse_create(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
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
        assert!(unknown_action("listar").contains("omabot bots --help"));
    }

    #[test]
    fn applies_template_without_implicit_capabilities_or_front_status() {
        let mut spec = BotSpec::new("Lumi");
        spec.capabilities = vec!["worker".into()];
        spec.is_front = true;
        apply_template(&mut spec, vec![template("developer")], "developer").unwrap();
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
        )
        .unwrap_err();
        assert!(error.contains("developer, writer"));
        assert!(error.contains("omabot bots create --help"));
    }
}
