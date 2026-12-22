use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
};

use omabot_proto::{
    Reply, Request,
    sharing::{ExternalAgent, ExternalAgentFormat, MAX_SHARE_BYTES, ShareGrant, ShareSource},
};

use crate::{Conn, Res, bot_by_ref, unexpected};

const USAGE: &str = "omabot plantillas exportar bot BOT FICHERO
omabot plantillas exportar equipo FICHERO [CANAL]
omabot plantillas exportar desarrollo FICHERO
omabot plantillas importar FICHERO
omabot plantillas importar FICHERO --aplicar HUELLA [--cap N:CAPACIDAD]…
omabot plantillas convertir FORMATO FICHERO [--nombre NOMBRE] [--skill SKILL.md] [--guardar SALIDA HUELLA]

Formatos de convertir: claude-code, agents-md, openai-assistant, soul-md.
Convertir solo genera un borrador, sin crear bots. Revisa la vista previa antes de guardarlo.

Sin --aplicar solo se muestra la vista previa. Copia su huella para aplicar exactamente
ese fichero. N es la posición del bot, empezando en 1. Sin --cap no se concede nada.";

pub fn run(args: &[String]) -> Res<()> {
    match args {
        [cmd] if is_help(cmd) || cmd == "help" => {
            println!("{USAGE}");
            Ok(())
        }
        [cmd, help, ..]
            if is_help(help) && matches!(cmd.as_str(), "exportar" | "importar" | "convertir") =>
        {
            println!("{USAGE}");
            Ok(())
        }
        [cmd, kind, rest @ ..] if cmd == "exportar" => export(kind, rest),
        [cmd, file, rest @ ..] if cmd == "importar" => import(file, rest),
        [cmd, format, file, rest @ ..] if cmd == "convertir" => convert(format, file, rest),
        _ => Err(USAGE.into()),
    }
}

fn is_help(arg: &str) -> bool {
    matches!(arg, "-h" | "--help")
}

fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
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

fn export(kind: &str, args: &[String]) -> Res<()> {
    let (bot, path, channel) = match (kind, args) {
        ("bot", [bot, path]) if non_empty(bot) && non_empty(path) => {
            (Some(bot.as_str()), path.as_str(), None)
        }
        ("equipo", [path]) if non_empty(path) => (None, path.as_str(), None),
        ("equipo", [path, channel]) if non_empty(path) && non_empty(channel) => {
            (None, path.as_str(), Some(channel.as_str()))
        }
        ("desarrollo", [path]) if non_empty(path) => (None, path.as_str(), None),
        _ => return Err(format!("argumentos de exportar no válidos.\n{USAGE}")),
    };
    let mut conn = Conn::open()?;
    let source = match kind {
        "bot" => ShareSource::Bot {
            id: bot_by_ref(&mut conn, bot.unwrap_or_default())
                .map_err(classify_bot_lookup_error)?
                .id,
        },
        "equipo" => ShareSource::Team {
            channel: channel.map(str::to_owned),
        },
        "desarrollo" => ShareSource::Development,
        _ => unreachable!("el tipo ya se validó"),
    };
    save(conn.request(Request::ExportTemplate { source })?, path)
}

fn save(reply: Reply, path: &str) -> Res<()> {
    match reply {
        Reply::TemplateExport { document, warnings } => {
            // No sobrescribe ficheros ni sigue enlaces simbólicos en el destino.
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
                .map_err(|e| format!("no se pudo crear el fichero: {e}"))?;
            if let Err(e) = write!(file, "{document}") {
                let _ = std::fs::remove_file(path);
                return Err(format!("no se pudo escribir la plantilla: {e}"));
            }
            for warning in warnings {
                eprintln!("Aviso: {warning}");
            }
            println!("Plantilla guardada.");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn convert(format: &str, path: &str, mut args: &[String]) -> Res<()> {
    let format = match format {
        "claude-code" => ExternalAgentFormat::ClaudeCode,
        "agents-md" => ExternalAgentFormat::AgentsMd,
        "openai-assistant" => ExternalAgentFormat::OpenAiAssistant,
        "soul-md" => ExternalAgentFormat::SoulMd,
        _ => return Err(format!("formato de convertir no válido.\n{USAGE}")),
    };
    if !non_empty(path) {
        return Err("la ruta de entrada no puede estar vacía".into());
    }
    let (mut name, mut output) = (None, None);
    let mut skill_path = None;
    while !args.is_empty() {
        args = match args {
            [flag, value, rest @ ..]
                if flag == "--nombre" && name.is_none() && non_empty(value) =>
            {
                name = Some(value.clone());
                rest
            }
            [flag, value, rest @ ..]
                if flag == "--skill" && skill_path.is_none() && non_empty(value) =>
            {
                skill_path = Some(value.clone());
                rest
            }
            [flag, output_path, id, rest @ ..]
                if flag == "--guardar"
                    && output.is_none()
                    && non_empty(output_path)
                    && non_empty(id) =>
            {
                output = Some((output_path, id));
                rest
            }
            _ => return Err(format!("opciones de convertir no válidas.\n{USAGE}")),
        };
    }
    let skill = skill_path.map(|path| read_file(&path)).transpose()?;
    let source = ExternalAgent {
        format,
        content: read_file(path)?,
        name,
        skill,
    };
    let mut conn = Conn::open()?;
    if let Some((path, id)) = output {
        save(
            conn.request(Request::PrepareExternalDraft {
                source,
                preview_id: id.clone(),
            })?,
            path,
        )?;
        println!("Borrador inactivo. Usa «omabot plantillas importar» si quieres crear el bot.");
        return Ok(());
    }

    show_preview(
        conn.request(Request::PreviewExternalAgent { source })?,
        true,
    )
}

fn parse_grants(args: &[String]) -> Res<Vec<ShareGrant>> {
    let mut grants = Vec::new();
    let (pairs, rest) = args.as_chunks::<2>();
    if !rest.is_empty() {
        return Err("cada --cap debe ir seguido de N:CAPACIDAD".into());
    }
    for [flag, selector] in pairs {
        let (bot, cap) = selector
            .split_once(':')
            .ok_or("formato inválido para --cap; usa N:CAPACIDAD")?;
        if flag != "--cap" || bot.is_empty() || !non_empty(cap) || cap.contains(':') {
            return Err(
                "formato inválido para --cap; usa N:CAPACIDAD con capacidad no vacía".into(),
            );
        }
        let bot = bot
            .parse::<usize>()
            .map_err(|_| "el número de bot de --cap debe ser un entero desde 1")?;
        if bot == 0 {
            return Err("el número de bot de --cap debe ser desde 1".into());
        }
        grants.push(ShareGrant {
            bot,
            capability: cap.into(),
        });
    }
    Ok(grants)
}

fn read_file(path: &str) -> Res<String> {
    let mut data = String::new();
    File::open(path)
        .and_then(|f| f.take(MAX_SHARE_BYTES as u64 + 1).read_to_string(&mut data))
        .map_err(|e| format!("no se pudo leer el fichero como UTF-8: {e}"))?;
    if data.len() > MAX_SHARE_BYTES {
        return Err("la plantilla supera 128 KiB".into());
    }
    Ok(data)
}

fn import(path: &str, args: &[String]) -> Res<()> {
    let apply = match args {
        [] => None,
        [flag, id, rest @ ..] if flag == "--aplicar" && non_empty(id) => {
            Some((id.as_str(), parse_grants(rest)?))
        }
        _ => return Err("opciones de importar no válidas; la huella no puede estar vacía".into()),
    };
    if !non_empty(path) {
        return Err("la ruta de entrada no puede estar vacía".into());
    }
    let data = read_file(path)?;
    let req = match apply {
        None => Request::PreviewTemplate { document: data },
        Some((id, grants)) => Request::ImportTemplate {
            document: data,
            preview_id: id.into(),
            grants,
            origin: None,
        },
    };
    match Conn::open()?.request(req)? {
        reply @ Reply::TemplatePreview { .. } => show_preview(reply, false),
        Reply::TemplateImported { bots, warnings, .. } => {
            println!("Se han importado {} bots.", bots.len());
            for warning in warnings {
                eprintln!("Aviso: {warning}");
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn show_preview(reply: Reply, draft: bool) -> Res<()> {
    match reply {
        Reply::TemplatePreview {
            document,
            preview_id,
            warnings,
            blocked,
        } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&document).map_err(|e| e.to_string())?
            );
            for warning in warnings {
                eprintln!("Aviso: {warning}");
            }
            if blocked {
                return Err("plantilla bloqueada; corrige el fichero y vuelve a revisarlo".into());
            }
            if draft {
                println!(
                    "Borrador inactivo. Las capacidades listadas son propuestas. No se crea ningún bot."
                );
            } else {
                println!("Rutinas en pausa, skills sin asignar y MCP desconectado.");
                println!("Las capacidades listadas son propuestas, no permisos concedidos.");
            }
            println!("Huella de la vista previa: {preview_id}");
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_numbered_grants() {
        let parse = |a: &[&str]| parse_grants(&a.iter().map(|s| (*s).into()).collect::<Vec<_>>());
        assert!(parse(&[]).unwrap().is_empty());
        assert_eq!(
            parse(&["--cap", "2:review"]).unwrap(),
            [ShareGrant {
                bot: 2,
                capability: "review".into()
            }]
        );
        assert!(parse(&["--cap", "review"]).is_err());
        assert!(parse(&["--cap"]).is_err());
        assert!(parse(&["--si", "2:review"]).is_err());
        assert!(
            parse(&["--cap", "0:review"])
                .unwrap_err()
                .contains("desde 1")
        );
        assert!(parse(&["--cap", "1:"]).is_err());
        assert!(parse(&["--cap", "1:   "]).is_err());
        assert!(
            parse(&["--cap", "x:review"])
                .unwrap_err()
                .contains("entero")
        );
        assert!(parse(&["--cap", "1:review:extra"]).is_err());
    }

    #[test]
    fn help_does_not_need_daemon_or_files() {
        for args in [vec!["help"], vec!["-h"], vec!["--help"]] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(run(&args).is_ok());
        }
        for command in ["exportar", "importar", "convertir"] {
            for flag in ["-h", "--help"] {
                assert!(run(&[command.into(), flag.into()]).is_ok());
            }
        }
    }

    #[test]
    fn invalid_arguments_are_rejected_before_io() {
        assert!(export("otro", &[]).is_err());
        assert!(export("bot", &[" ".into(), "destino.json".into()]).is_err());
        assert!(export("bot", &["bot".into(), "  ".into()]).is_err());
        assert!(export("equipo", &["destino.json".into(), " ".into()]).is_err());
        assert!(export("desarrollo", &["".into()]).is_err());

        assert!(import("entrada.json", &["--aplicar".into(), "  ".into()]).is_err());
        assert!(import("", &[]).is_err());
        assert!(import(" ", &["--aplicar".into(), "huella".into(), "--cap".into()]).is_err());

        assert!(convert("bad-format", "entrada.json", &[]).is_err());
        assert!(convert("agents-md", " ", &[]).is_err());
        assert!(
            convert(
                "agents-md",
                "entrada.json",
                &["--nombre".into(), " ".into()]
            )
            .is_err()
        );
        assert!(convert("agents-md", "entrada.json", &["--skill".into(), "".into()]).is_err());
        assert!(
            convert(
                "agents-md",
                "entrada.json",
                &["--guardar".into(), " ".into(), "huella".into()]
            )
            .is_err()
        );
        assert!(
            convert(
                "agents-md",
                "entrada.json",
                &["--guardar".into(), "salida".into(), " ".into()]
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_arguments_and_bot_lookup_errors_do_not_echo_input() {
        let injected = "--unknown\n\x1b[31mSECRET\x1b[0m";
        let args = [injected.to_owned()];
        let errors = [
            run(&args).unwrap_err(),
            export("desarrollo", &["destino".into(), injected.into()]).unwrap_err(),
            convert(injected, "entrada", &[]).unwrap_err(),
            parse_grants(&["--cap".into(), injected.into()]).unwrap_err(),
            classify_bot_lookup_error(format!(
                "no hay ningún bot «{injected}» (mira `omabot bots)"
            )),
        ];
        for error in errors {
            assert!(!error.contains(injected));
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
