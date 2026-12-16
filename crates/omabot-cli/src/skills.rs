//! `omabot skills …`: la biblioteca de skills `SKILL.md` y las activas de cada bot (#190).

use std::io::Read;

use omabot_proto::{Reply, Request, SkillDetail, SkillInfo, SkillLesson, SkillSource, to_line};

use crate::{Conn, Res, bot_by_ref, unexpected};

pub fn cmd_skills(args: &[String]) -> Res<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_text(args.first().map(String::as_str)));
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("ensenar" | "enseñar") => cmd_teach(&args[1..]),
        Some("ver") => cmd_show(&args[1..]),
        Some("nueva") => cmd_new(&args[1..]),
        Some("importar") => cmd_import(&args[1..]),
        Some("borrar") => cmd_delete(&args[1..]),
        Some("activar") => cmd_toggle(&args[1..], true),
        Some("desactivar") => cmd_toggle(&args[1..], false),
        _ => cmd_list(args),
    }
}

fn help_text(command: Option<&str>) -> &'static str {
    match command {
        Some("ver") => "Uso: omabot skills ver NOMBRE\nMuestra una skill de la biblioteca.",
        Some("nueva") => {
            "Uso: omabot skills nueva NOMBRE --desc DESCRIPCIÓN [--fichero CUERPO.md] [--sustituir]\nCrea una skill. Sin --fichero, lee el cuerpo de stdin."
        }
        Some("importar") => {
            "Uso: omabot skills importar RUTA [--nombre NOMBRE] [--sustituir]\nImporta una carpeta que contiene SKILL.md."
        }
        Some("borrar") => "Uso: omabot skills borrar NOMBRE\nBorra una skill de la biblioteca.",
        Some("activar") => "Uso: omabot skills activar BOT NOMBRE…\nActiva skills para un bot.",
        Some("desactivar") => {
            "Uso: omabot skills desactivar BOT NOMBRE…\nDesactiva skills para un bot."
        }
        Some("ensenar" | "enseñar") => {
            "Uso: omabot skills ensenar tarea TAREA | conversacion UUID\nPropone una skill a partir de una tarea o respuesta."
        }
        _ => {
            "Uso: omabot skills [--bot BOT] [--json]\n       omabot skills ver NOMBRE\n       omabot skills nueva NOMBRE --desc DESCRIPCIÓN [--fichero CUERPO.md] [--sustituir]\n       omabot skills importar RUTA [--nombre NOMBRE] [--sustituir]\n       omabot skills borrar NOMBRE\n       omabot skills activar BOT NOMBRE…\n       omabot skills desactivar BOT NOMBRE…\n       omabot skills ensenar tarea TAREA | conversacion UUID\nUsa --help o -h en cualquier subcomando para mostrar esta ayuda."
        }
    }
}

fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

fn option_value(value: &str) -> bool {
    valid_text(value) && !value.starts_with('-')
}

fn parse_list(args: &[String]) -> Res<(bool, Option<String>)> {
    let (mut json, mut bot) = (false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" if !json => json = true,
            "--bot" if bot.is_none() => {
                let value = it
                    .next()
                    .filter(|v| option_value(v))
                    .ok_or("falta un nombre válido tras --bot")?;
                bot = Some(value.clone());
            }
            _ => return Err("opciones inválidas para omabot skills".into()),
        }
    }
    Ok((json, bot))
}

fn parse_name<'a>(args: &'a [String], usage: &str) -> Res<&'a str> {
    match args {
        [name] if !name.starts_with('-') && valid_text(name) => Ok(name),
        _ => Err(format!("uso: {usage}")),
    }
}

enum TeachSource {
    Task(String),
    Conversation(SkillLesson),
}

fn parse_teach(args: &[String]) -> Res<TeachSource> {
    let usage = "uso: omabot skills ensenar tarea TAREA | conversacion UUID";
    let [kind, reference] = args else {
        return Err(usage.into());
    };
    if !option_value(reference) {
        return Err(usage.into());
    }
    match kind.as_str() {
        "tarea" => Ok(TeachSource::Task(reference.clone())),
        "conversacion" | "conversación" => {
            Ok(TeachSource::Conversation(SkillLesson::Conversation {
                message_id: reference
                    .parse()
                    .map_err(|_| "indica un UUID válido de respuesta")?,
            }))
        }
        _ => Err(usage.into()),
    }
}

fn parse_new(args: &[String]) -> Res<(String, String, Option<String>, bool)> {
    let usage =
        "uso: omabot skills nueva NOMBRE --desc DESCRIPCIÓN [--fichero CUERPO.md] [--sustituir]";
    let (mut name, mut desc, mut file, mut overwrite) = (None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--desc" if desc.is_none() => {
                desc = Some(
                    it.next()
                        .filter(|v| option_value(v))
                        .cloned()
                        .ok_or(usage)?,
                )
            }
            "--fichero" if file.is_none() => {
                file = Some(
                    it.next()
                        .filter(|v| option_value(v))
                        .cloned()
                        .ok_or(usage)?,
                )
            }
            "--sustituir" if !overwrite => overwrite = true,
            other if !other.starts_with('-') && name.is_none() && valid_text(other) => {
                name = Some(other.to_owned())
            }
            _ => return Err(usage.into()),
        }
    }
    Ok((name.ok_or(usage)?, desc.ok_or(usage)?, file, overwrite))
}

fn parse_import(args: &[String]) -> Res<(String, Option<String>, bool)> {
    let usage = "uso: omabot skills importar RUTA [--nombre NOMBRE] [--sustituir]";
    let (mut path, mut name, mut overwrite) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--nombre" if name.is_none() => {
                name = Some(
                    it.next()
                        .filter(|v| option_value(v))
                        .cloned()
                        .ok_or(usage)?,
                )
            }
            "--sustituir" if !overwrite => overwrite = true,
            other if !other.starts_with('-') && path.is_none() && valid_text(other) => {
                path = Some(other.to_owned())
            }
            _ => return Err(usage.into()),
        }
    }
    Ok((path.ok_or(usage)?, name, overwrite))
}

fn parse_toggle(args: &[String], on: bool) -> Res<(String, Vec<String>)> {
    let usage = format!(
        "uso: omabot skills {} BOT NOMBRE…",
        if on { "activar" } else { "desactivar" }
    );
    let Some((bot, names)) = args.split_first() else {
        return Err(usage);
    };
    if !option_value(bot) || names.is_empty() || names.iter().any(|n| !option_value(n)) {
        return Err(usage);
    }
    Ok((bot.clone(), names.to_vec()))
}

fn cmd_teach(args: &[String]) -> Res<()> {
    let source = parse_teach(args)?;
    let mut c = Conn::open()?;
    let source = match source {
        TeachSource::Task(reference) => {
            let tasks = match c.request(Request::ListTasks {
                state: None,
                bot_id: None,
            })? {
                Reply::Tasks { tasks } => tasks,
                other => return Err(unexpected(&other)),
            };
            SkillLesson::Task {
                task_id: crate::find_task(&tasks, &reference)?.id,
            }
        }
        TeachSource::Conversation(lesson) => lesson,
    };
    match c.request(Request::LearnSkill { source })? {
        Reply::Suggestion { suggestion } => {
            if let Some(skill) = &suggestion.skill {
                println!("{}", crate::rounds::skill_preview(skill));
            }
            println!(
                "Borrador pendiente {}. No se ha guardado ni activado.",
                suggestion.id
            );
            println!(
                "Revisa el texto y decide con `omabot sugerencias aceptar ID` o `omabot sugerencias descartar ID`."
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// Una línea por skill: `● nombre  (origen)  descripción`.
pub fn skill_line(s: &SkillInfo, marks: bool) -> String {
    let mark = match (marks, s.active) {
        (false, _) => "",
        (true, true) => "● ",
        (true, false) => "○ ",
    };
    let source = match s.source {
        SkillSource::Library => "",
        SkillSource::External => " (solo lectura)",
    };
    let mut d: String = s
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if d.chars().count() > 90 {
        d = d.chars().take(89).collect::<String>() + "…";
    }
    let files = if s.files.is_empty() {
        String::new()
    } else {
        format!(" [+{} ficheros]", s.files.len())
    };
    format!("{mark}{}{source}{files}\n    {d}", s.name)
}

fn skills_of(reply: Reply) -> Res<Vec<SkillInfo>> {
    match reply {
        Reply::Skills { skills } => Ok(skills),
        other => Err(unexpected(&other)),
    }
}

fn detail_of(reply: Reply) -> Res<Box<SkillDetail>> {
    match reply {
        Reply::Skill { skill } => Ok(skill),
        other => Err(unexpected(&other)),
    }
}

fn cmd_list(args: &[String]) -> Res<()> {
    let (json, bot) = parse_list(args)?;
    let mut c = Conn::open()?;
    let bot = bot.map(|b| bot_by_ref(&mut c, &b)).transpose()?;
    let skills = skills_of(c.request(Request::ListSkills {
        bot_id: bot.as_ref().map(|b| b.id),
    })?)?;
    if json {
        print!("{}", to_line(&skills));
        return Ok(());
    }
    if skills.is_empty() {
        println!(
            "No hay skills. Crea una con `omabot skills nueva` o importa una carpeta con \
             SKILL.md con `omabot skills importar`."
        );
        return Ok(());
    }
    if let Some(b) = &bot {
        let n = skills.iter().filter(|s| s.active).count();
        println!("{}: {n} activas (●)", b.name);
    }
    for s in &skills {
        println!("{}", skill_line(s, bot.is_some()));
    }
    Ok(())
}

fn cmd_show(args: &[String]) -> Res<()> {
    let name = parse_name(args, "omabot skills ver NOMBRE")?;
    let mut c = Conn::open()?;
    let s = detail_of(c.request(Request::GetSkill {
        name: name.to_owned(),
        file: None,
    })?)?;
    println!("{}", skill_line(&s.info, false));
    println!("    {}", s.info.path);
    if let Some(l) = &s.info.license {
        println!("    licencia: {l}");
    }
    for f in &s.info.files {
        println!("    · {f}");
    }
    println!("\n{}", s.body);
    Ok(())
}

fn cmd_new(args: &[String]) -> Res<()> {
    let (name, desc, file, overwrite) = parse_new(args)?;
    let body = match file {
        Some(f) => {
            std::fs::read_to_string(&f).map_err(|_| "no se pudo leer el fichero indicado")?
        }
        None => {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("leyendo stdin: {e}"))?;
            s
        }
    };
    let mut c = Conn::open()?;
    let s = detail_of(c.request(Request::CreateSkill {
        name,
        description: desc,
        body,
        overwrite,
    })?)?;
    println!("✓ skill «{}» guardada en {}", s.info.name, s.info.path);
    Ok(())
}

fn cmd_import(args: &[String]) -> Res<()> {
    let (path, name, overwrite) = parse_import(args)?;
    let abs = std::path::Path::new(&path)
        .canonicalize()
        .map_err(|_| "no se pudo resolver la ruta de importación")?;
    let mut c = Conn::open()?;
    let s = detail_of(c.request(Request::ImportSkill {
        path: abs.display().to_string(),
        name,
        overwrite,
    })?)?;
    println!(
        "✓ skill «{}» importada en {}{}",
        s.info.name,
        s.info.path,
        if s.info.files.is_empty() {
            String::new()
        } else {
            format!(
                " con {} ficheros de apoyo (sin permisos de ejecución)",
                s.info.files.len()
            )
        }
    );
    if let Some(l) = &s.info.license {
        println!("  licencia: {l} (anota la procedencia si la vas a compartir)");
    }
    Ok(())
}

fn cmd_delete(args: &[String]) -> Res<()> {
    let name = parse_name(args, "omabot skills borrar NOMBRE")?;
    let mut c = Conn::open()?;
    match c.request(Request::DeleteSkill {
        name: name.to_owned(),
    })? {
        Reply::Done => {
            println!("✓ skill «{name}» borrada (y desactivada en todos los bots)");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_toggle(args: &[String], on: bool) -> Res<()> {
    let (bot, names) = parse_toggle(args, on)?;
    let mut c = Conn::open()?;
    let bot = bot_by_ref(&mut c, &bot)?;
    let current = skills_of(c.request(Request::ListSkills {
        bot_id: Some(bot.id),
    })?)?;
    let mut active: Vec<String> = current
        .iter()
        .filter(|s| s.active)
        .map(|s| s.name.clone())
        .collect();
    for n in &names {
        if on {
            if !active.contains(n) {
                active.push(n.clone());
            }
        } else {
            active.retain(|a| a != n);
        }
    }
    let after = skills_of(c.request(Request::SetBotSkills {
        bot_id: bot.id,
        skills: active,
    })?)?;
    let list: Vec<&str> = after
        .iter()
        .filter(|s| s.active)
        .map(|s| s.name.as_str())
        .collect();
    println!(
        "✓ {}: {}",
        bot.name,
        if list.is_empty() {
            "sin skills activas".to_owned()
        } else {
            format!("skills activas: {}", list.join(", "))
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).into()).collect()
    }

    #[test]
    fn lines() {
        let s = SkillInfo {
            name: "informe".into(),
            description: "Cómo   hago\nel informe".into(),
            source: SkillSource::External,
            path: "/x".into(),
            files: vec!["a.md".into()],
            bytes: 1,
            license: None,
            active: true,
        };
        assert_eq!(
            skill_line(&s, true),
            "● informe (solo lectura) [+1 ficheros]\n    Cómo hago el informe"
        );
        assert!(skill_line(&s, false).starts_with("informe"));
    }

    #[test]
    fn help_exists_for_every_command_and_alias() {
        for command in [
            None,
            Some("ver"),
            Some("nueva"),
            Some("importar"),
            Some("borrar"),
            Some("activar"),
            Some("desactivar"),
            Some("ensenar"),
            Some("enseñar"),
        ] {
            let help = help_text(command);
            assert!(help.starts_with("Uso:") || help.starts_with("Uso: omabot"));
            assert!(help.contains("omabot skills"));
        }
        for command in [
            "ver",
            "nueva",
            "importar",
            "borrar",
            "activar",
            "desactivar",
            "ensenar",
            "enseñar",
        ] {
            assert!(cmd_skills(&args(&[command, "--help"])).is_ok());
            assert!(cmd_skills(&args(&[command, "-h"])).is_ok());
        }
        assert!(cmd_skills(&args(&["--help"])).is_ok());
        assert!(cmd_skills(&args(&["-h"])).is_ok());
    }

    #[test]
    fn parsers_cover_valid_and_invalid_arguments() {
        assert_eq!(
            parse_list(&args(&["--json", "--bot", "luz"])).unwrap(),
            (true, Some("luz".into()))
        );
        assert!(parse_list(&args(&["--bot"])).is_err());
        assert!(parse_list(&args(&["--bot", "--json"])).is_err());
        assert!(parse_list(&args(&["--bot", "a", "--bot", "b"])).is_err());
        assert_eq!(parse_name(&args(&["luz"]), "uso").unwrap(), "luz");
        assert!(parse_name(&args(&[]), "uso").is_err());
        assert!(parse_new(&args(&["luz", "--desc", "Descripción", "--sustituir"])).is_ok());
        assert!(parse_new(&args(&["luz", "--desc"])).is_err());
        assert!(parse_new(&args(&["luz", "--desc", "x", "--desc", "y"])).is_err());
        assert!(parse_import(&args(&["carpeta", "--nombre", "luz"])).is_ok());
        assert!(parse_import(&args(&[])).is_err());
        assert!(parse_toggle(&args(&["bot", "luz"]), true).is_ok());
        assert!(parse_toggle(&args(&["bot"]), false).is_err());
        assert!(parse_teach(&args(&["tarea", "abc123"])).is_ok());
        assert!(parse_teach(&args(&["conversacion", "no-es-uuid"])).is_err());
    }

    #[test]
    fn invalid_control_text_is_not_echoed_in_errors() {
        let hostile = "nombre\u{1b}[31m\n";
        for result in [
            parse_list(&args(&["--bot", hostile])).map(|_| ()),
            parse_name(&args(&[hostile]), "uso").map(|_| ()),
            parse_new(&args(&[hostile, "--desc", "ok"])).map(|_| ()),
            parse_import(&args(&[hostile])).map(|_| ()),
            parse_toggle(&args(&["bot", hostile]), true).map(|_| ()),
            parse_teach(&args(&["conversacion", hostile])).map(|_| ()),
        ] {
            let error = result.expect_err("texto de control debe rechazarse");
            assert!(!error.contains('\u{1b}') && !error.contains('\n'));
        }
    }
}
