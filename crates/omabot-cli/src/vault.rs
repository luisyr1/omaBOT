//! Gestión local de la bóveda. No acepta valores como argumentos.
use omabot_proto::{BotId, Reply, Request, SecretString, vault::VaultCommand};

use crate::{Conn, Res, find_bot, secrets::read_secret, unexpected};

const USAGE: &str = "uso: omabot boveda [listar | guardar SITIO /PROGRAMA [ARG…] | borrar SITIO | conceder SITIO BOT | revocar SITIO BOT]\n\
  listar                    muestra los sitios guardados\n\
  guardar SITIO /PROGRAMA   guarda credenciales leídas de stdin\n\
  borrar SITIO              elimina un sitio\n\
  conceder SITIO BOT        permite al bot usar un sitio\n\
  revocar SITIO BOT         retira el permiso de un bot\n\
Usa -h o --help para esta ayuda; añade -h a un subcomando para su ayuda.";

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum ParsedArgs<'a> {
    Help(&'static str),
    List,
    Save {
        site: &'a str,
        program: &'a str,
        args: &'a [String],
    },
    Remove {
        site: &'a str,
    },
    Grant {
        site: &'a str,
        bot: &'a str,
    },
    Revoke {
        site: &'a str,
        bot: &'a str,
    },
}

fn is_help(args: &[String]) -> bool {
    matches!(args, [flag] if flag == "-h" || flag == "--help" || flag == "help")
}

fn validate_site(site: &str) -> Result<(), &'static str> {
    if site.trim().is_empty() {
        Err("SITIO no puede estar vacío")
    } else {
        Ok(())
    }
}

fn validate_bot(bot: &str) -> Result<(), &'static str> {
    if bot.trim().is_empty() {
        Err("BOT no puede estar vacío")
    } else {
        Ok(())
    }
}

fn validate_program(program: Option<&str>) -> Result<&str, &'static str> {
    let program = program.ok_or("falta /PROGRAMA")?;
    if program.is_empty() || !program.starts_with('/') {
        return Err("/PROGRAMA debe ser una ruta absoluta que empiece por /");
    }
    if program == "/" || program.chars().any(|c| c == '\0') {
        return Err("/PROGRAMA no puede ser / ni contener caracteres nulos");
    }
    Ok(program)
}

fn parse_args(args: &[String]) -> Result<ParsedArgs<'_>, &'static str> {
    match args {
        [] => Ok(ParsedArgs::List),
        [_arg] if is_help(args) => Ok(ParsedArgs::Help(USAGE)),
        [cmd] if cmd == "listar" => Ok(ParsedArgs::List),
        [cmd, flag] if cmd == "guardar" && (flag == "-h" || flag == "--help") => {
            Ok(ParsedArgs::Help(
                "uso: omabot boveda guardar SITIO /PROGRAMA [ARG…] (lee usuario y contraseña de stdin)",
            ))
        }
        [cmd, site] if cmd == "guardar" => {
            validate_site(site)?;
            validate_program(None)?;
            unreachable!()
        }
        [cmd, flag] if cmd == "listar" && (flag == "-h" || flag == "--help") => {
            Ok(ParsedArgs::Help("uso: omabot boveda listar"))
        }
        [cmd, site, program, tail @ ..] if cmd == "guardar" => {
            validate_site(site)?;
            validate_program(Some(program))?;
            Ok(ParsedArgs::Save {
                site,
                program,
                args: tail,
            })
        }
        [cmd, flag] if cmd == "borrar" && (flag == "-h" || flag == "--help") => {
            Ok(ParsedArgs::Help("uso: omabot boveda borrar SITIO"))
        }
        [cmd, site] if cmd == "borrar" => {
            validate_site(site)?;
            Ok(ParsedArgs::Remove { site })
        }
        [cmd, site, bot] if cmd == "conceder" || cmd == "revocar" => {
            validate_site(site)?;
            validate_bot(bot)?;
            if cmd == "conceder" {
                Ok(ParsedArgs::Grant { site, bot })
            } else {
                Ok(ParsedArgs::Revoke { site, bot })
            }
        }
        [cmd, flag]
            if (cmd == "conceder" || cmd == "revocar") && (flag == "-h" || flag == "--help") =>
        {
            if cmd == "conceder" {
                Ok(ParsedArgs::Help("uso: omabot boveda conceder SITIO BOT"))
            } else {
                Ok(ParsedArgs::Help("uso: omabot boveda revocar SITIO BOT"))
            }
        }
        _ => Err(USAGE),
    }
}

fn resolve_bot_lookup(result: Result<Reply, ()>, reference: &str) -> Result<BotId, &'static str> {
    let reply = result.map_err(|_| "no se pudo consultar la lista de bots")?;
    let Reply::Bots { bots } = reply else {
        return Err("respuesta inesperada al consultar los bots");
    };
    find_bot(&bots, reference)
        .map(|bot| bot.id)
        .map_err(|_| "no se encontró el bot indicado")
}

pub fn cmd_vault(args: &[String]) -> Res<()> {
    let parsed = parse_args(args).map_err(str::to_owned)?;
    if let ParsedArgs::Help(help) = parsed {
        println!("{help}");
        return Ok(());
    }
    let c = &mut Conn::open()?;
    let request = match parsed {
        ParsedArgs::List => Request::VaultList,
        ParsedArgs::Save {
            site,
            program,
            args,
        } => {
            eprintln!(
                "El programa debe ser de confianza. Guardar o sustituir borra las concesiones."
            );
            let username = read_secret("Usuario (no se muestra): ")?;
            let password = read_secret("Contraseña (no se muestra): ")?;
            Request::VaultSave {
                site: site.to_owned(),
                command: VaultCommand {
                    program: program.to_owned(),
                    args: args.to_vec(),
                },
                username: SecretString::new(username),
                password: SecretString::new(password),
            }
        }
        ParsedArgs::Remove { site } => Request::VaultRemove {
            site: site.to_owned(),
        },
        ParsedArgs::Grant { site, bot } | ParsedArgs::Revoke { site, bot } => {
            let revoke = matches!(parsed, ParsedArgs::Revoke { .. });
            let bot_id = if revoke {
                bot.parse().or_else(|_| lookup_bot_id(c, bot))?
            } else {
                lookup_bot_id(c, bot)?
            };
            Request::VaultGrant {
                site: site.to_owned(),
                bot_id,
                allow: !revoke,
            }
        }
        ParsedArgs::Help(_) => unreachable!(),
    };
    match c.request(request)? {
        Reply::VaultEntries { entries } => {
            if entries.is_empty() {
                println!("La bóveda no tiene sitios guardados.");
            }
            for entry in entries {
                println!(
                    "«secreto:{}»  {:?} {:?}",
                    entry.site, entry.command.program, entry.command.args
                );
                for bot in entry.grants {
                    println!("  uso sin preguntar: {bot}");
                }
            }
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn lookup_bot_id(c: &mut Conn, reference: &str) -> Result<BotId, &'static str> {
    let result = c.request(Request::ListBots).map_err(|_| ());
    resolve_bot_lookup(result, reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn help_and_subcommand_help_parse_without_connection() {
        for args in [
            &["-h"][..],
            &["--help"],
            &["help"],
            &["listar", "-h"],
            &["guardar", "--help"],
            &["borrar", "-h"],
            &["conceder", "--help"],
            &["revocar", "-h"],
        ] {
            assert!(matches!(parse_args(&a(args)), Ok(ParsedArgs::Help(_))));
        }
    }

    #[test]
    fn parses_every_subcommand() {
        assert_eq!(parse_args(&a(&["listar"])).unwrap(), ParsedArgs::List);
        assert!(matches!(
            parse_args(&a(&["guardar", "sitio", "/bin/app", "--x"])),
            Ok(ParsedArgs::Save { .. })
        ));
        assert!(matches!(
            parse_args(&a(&["borrar", "sitio"])),
            Ok(ParsedArgs::Remove { .. })
        ));
        assert!(matches!(
            parse_args(&a(&["conceder", "sitio", "bot"])),
            Ok(ParsedArgs::Grant { .. })
        ));
        assert!(matches!(
            parse_args(&a(&["revocar", "sitio", "bot"])),
            Ok(ParsedArgs::Revoke { .. })
        ));
    }

    #[test]
    fn rejects_invalid_and_extra_arguments_without_echo() {
        for args in [
            &["guardar", "  ", "/bin/app"][..],
            &["borrar", " "],
            &["conceder", "site", " "],
            &["revocar", " ", "bot"],
            &["guardar", "site", "relative"],
            &["desconocido", "dato-privado"],
            &["borrar", "site", "extra"],
        ] {
            let error = parse_args(&a(args)).unwrap_err();
            assert!(!error.contains("dato-privado"));
        }
        assert_eq!(validate_program(None), Err("falta /PROGRAMA"));
        assert!(validate_program(Some("/")).is_err());
        assert!(validate_program(Some("/bin/\0app")).is_err());
    }

    #[test]
    fn bot_lookup_distinguishes_request_failure_unexpected_reply_and_missing_bot() {
        assert_eq!(
            resolve_bot_lookup(Err(()), "dato privado"),
            Err("no se pudo consultar la lista de bots")
        );
        assert_eq!(
            resolve_bot_lookup(Ok(Reply::Bots { bots: vec![] }), "dato privado"),
            Err("no se encontró el bot indicado")
        );
        assert_eq!(
            resolve_bot_lookup(Ok(Reply::VaultEntries { entries: vec![] }), "dato privado"),
            Err("respuesta inesperada al consultar los bots")
        );
    }
}
