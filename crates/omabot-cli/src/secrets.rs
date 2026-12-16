//! `omabot secretos …`: los secretos de los bots (#340). Lista nombres y para qué (nunca
//! valores), los revoca y da el valor de una petición pendiente sin que pase por el chat.

use std::io::{BufRead, IsTerminal, Write};

use omabot_proto::{BotSecret, Question, Reply, Request, SecretString};

use crate::{Conn, Res, find_question, list_questions, short_id, unexpected};

pub fn cmd_secrets(args: &[String]) -> Res<()> {
    if help_requested(args) {
        print_help(args.first().map(String::as_str));
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("dar") => cmd_give(&args[1..]),
        Some("revocar") => cmd_revoke(&args[1..]),
        Some("pendientes") => cmd_pending(&args[1..]),
        Some("forja") => cmd_forge(&args[1..]),
        Some("motor") => cmd_engine(&args[1..]),
        _ => cmd_list(args),
    }
}

fn help_requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--help" || arg == "-h")
}

fn print_help(command: Option<&str>) {
    let usage = match command {
        Some("dar") => "Uso: omabot secretos dar ID",
        Some("revocar") => "Uso: omabot secretos revocar BOT NOMBRE",
        Some("pendientes") => "Uso: omabot secretos pendientes",
        Some("forja") => "Uso: omabot secretos forja BOT ID-COMPLEMENTO [--revocar]",
        Some("motor") => "Uso: omabot secretos motor claude [--revocar]",
        _ => {
            "Uso: omabot secretos [BOT] | dar ID | revocar BOT NOMBRE | pendientes | forja BOT ID-COMPLEMENTO [--revocar] | motor claude [--revocar]"
        }
    };
    let secret_notice = matches!(command, Some("dar" | "forja" | "motor"))
        .then_some(SECRET_INPUT_NOTICE)
        .unwrap_or("");
    println!("{usage}\nUsa -h o --help para esta ayuda. {secret_notice}");
}

const USAGE_ERROR: &str = "argumentos no válidos; consulta 'omabot secretos --help'";
const SECRET_INPUT_NOTICE: &str = "El valor se lee por entrada estándar sin eco: nunca lo pases como argumento para no dejar rastro en el historial del shell.";

fn invalid_usage() -> String {
    USAGE_ERROR.to_owned()
}

fn secret_bot_by_ref(c: &mut Conn, reference: &str) -> Res<crate::Bot> {
    secret_bot_from_list(c.request(Request::ListBots), reference)
}

fn secret_bot_from_list(result: Res<Reply>, reference: &str) -> Res<crate::Bot> {
    let bots = match result {
        Ok(Reply::Bots { bots }) => bots,
        Ok(_) => {
            return Err("el daemon devolvió una respuesta inesperada al consultar los bots".into());
        }
        Err(_) => return Err("no se pudo consultar la lista de bots".into()),
    };
    let normalized = reference.trim().trim_start_matches('@');
    bots.iter()
        .find(|bot| bot.id.to_string() == normalized)
        .or_else(|| {
            bots.iter()
                .find(|bot| bot.name.eq_ignore_ascii_case(normalized))
        })
        .cloned()
        .ok_or_else(|| "no se encontró ese bot".into())
}

fn safe_revoke_result(result: Res<Reply>) -> Res<Vec<BotSecret>> {
    let reply = result.map_err(|_| "no se pudo revocar el secreto solicitado".to_owned())?;
    secrets_of(reply)
        .map_err(|_| "el daemon devolvió una respuesta inesperada al revocar el secreto".into())
}

fn validate_give_args(args: &[String]) -> Res<()> {
    parse_valid(args.len() == 1)
}

fn validate_revoke_args(args: &[String]) -> Res<()> {
    parse_valid(args.len() == 2)
}

fn validate_pending_args(args: &[String]) -> Res<()> {
    parse_valid(args.is_empty())
}

fn validate_forge_args(args: &[String]) -> Res<()> {
    parse_valid(matches!(args, [_, _]) || matches!(args, [_, _, flag] if flag == "--revocar"))
}

fn validate_engine_args(args: &[String]) -> Res<()> {
    parse_valid(
        matches!(args, [engine] if engine == "claude")
            || matches!(args, [engine, flag] if engine == "claude" && flag == "--revocar"),
    )
}

fn validate_list_args(args: &[String]) -> Res<()> {
    parse_valid(args.len() <= 1 && args.first().is_none_or(|b| !b.starts_with('-')))
}

fn find_secret_question<'a>(questions: &'a [Question], reference: &str) -> Res<&'a Question> {
    find_question(questions, reference)
        .map_err(|_| "no se encontró una petición de secreto única con ese ID".into())
}

fn parse_valid(valid: bool) -> Res<()> {
    if valid { Ok(()) } else { Err(invalid_usage()) }
}

fn cmd_engine(args: &[String]) -> Res<()> {
    validate_engine_args(args)?;
    let revoke = match args {
        [engine] if engine == "claude" => false,
        [engine, flag] if engine == "claude" && flag == "--revocar" => true,
        _ => return Err("uso: omabot secretos motor claude [--revocar]".into()),
    };
    let mut c = Conn::open()?;
    let token = if revoke {
        None
    } else {
        let value = read_secret("Token de claude setup-token (no se muestra): ")?;
        validate_secret_value(&value)?;
        Some(SecretString::new(value))
    };
    match c.request(Request::SetClaudeSetupToken { token })? {
        Reply::Done => {
            println!(
                "{}",
                if revoke {
                    "Token revocado. Claude vuelve a usar su autenticación habitual."
                } else {
                    "Token de Claude guardado en el llavero."
                }
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

fn cmd_forge(args: &[String]) -> Res<()> {
    validate_forge_args(args)?;
    let (bot, plugin, revoke) = match args {
        [bot, plugin] => (bot, plugin, false),
        [bot, plugin, flag] if flag == "--revocar" => (bot, plugin, true),
        _ => return Err("uso: omabot secretos forja BOT ID-COMPLEMENTO [--revocar]".into()),
    };
    let mut c = Conn::open()?;
    let bot = secret_bot_by_ref(&mut c, bot)?;
    let token = if revoke {
        None
    } else {
        let value = read_secret("Token de forja (no se muestra): ")?;
        validate_secret_value(&value)?;
        Some(SecretString::new(value))
    };
    match c.request(Request::SetBotForgeToken {
        bot_id: bot.id,
        plugin_id: plugin.to_owned(),
        token,
    })? {
        Reply::Done => {
            println!(
                "{}",
                if revoke {
                    "Token revocado. Se usará el del complemento."
                } else {
                    "Token de forja del bot guardado en el llavero."
                }
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// Una línea por secreto: `$NOMBRE  para qué (dónde)`.
pub fn secret_line(s: &BotSecret) -> String {
    let mut line = format!("${}", s.name);
    if !s.purpose.is_empty() {
        line.push_str(&format!("  {}", s.purpose));
    }
    if !s.scope.is_empty() {
        line.push_str(&format!(" ({})", s.scope));
    }
    line
}

fn secrets_of(reply: Reply) -> Res<Vec<BotSecret>> {
    match reply {
        Reply::BotSecrets { secrets, .. } => Ok(secrets),
        other => Err(unexpected(&other)),
    }
}

/// `omabot secretos [BOT]`: los de un bot o, sin BOT, los de todos.
fn cmd_list(args: &[String]) -> Res<()> {
    validate_list_args(args)?;
    let mut c = Conn::open()?;
    let bots = match args.first() {
        Some(b) if !b.starts_with('-') => vec![secret_bot_by_ref(&mut c, b)?],
        Some(_) => return Err(invalid_usage()),
        None => match c.request(Request::ListBots)? {
            Reply::Bots { bots } => bots,
            other => return Err(unexpected(&other)),
        },
    };
    let mut out = std::io::stdout().lock();
    let mut any = false;
    for bot in &bots {
        let list = secrets_of(c.request(Request::ListBotSecrets { bot_id: bot.id })?)?;
        if list.is_empty() {
            if bots.len() == 1 {
                let _ = writeln!(out, "{} no tiene secretos guardados.", bot.name);
            }
            continue;
        }
        any = true;
        let _ = writeln!(out, "{}:", bot.name);
        for s in &list {
            let _ = writeln!(out, "  {}", secret_line(s));
        }
    }
    if !any && bots.len() != 1 {
        let _ = writeln!(out, "Ningún bot tiene secretos guardados.");
    }
    Ok(())
}

/// Peticiones de secreto pendientes.
fn pending(c: &mut Conn) -> Res<Vec<Question>> {
    Ok(list_questions(c, false)?
        .into_iter()
        .filter(|q| q.secret.is_some())
        .collect())
}

fn cmd_pending(args: &[String]) -> Res<()> {
    validate_pending_args(args)?;
    let mut c = Conn::open()?;
    let list = pending(&mut c)?;
    if list.is_empty() {
        println!("No hay peticiones de secreto pendientes.");
        return Ok(());
    }
    let names = c.bot_names()?;
    for q in &list {
        let who = names.get(&q.bot_id).cloned().unwrap_or_default();
        let ask = q.secret.as_ref().map(|a| a.name.as_str()).unwrap_or("");
        println!("{}  {who} pide ${ask}: {}", short_id(&q.id), q.question);
    }
    println!("Dalo con: omabot secretos dar ID (lo lee sin mostrarlo)");
    Ok(())
}

/// Apaga el eco del terminal mientras vive (para leer el secreto sin mostrarlo).
struct NoEcho {
    fd: libc::c_int,
    old: libc::termios,
}

impl NoEcho {
    fn new() -> Option<Self> {
        let fd = libc::STDIN_FILENO;
        // SAFETY: `termios` es un struct C plano; `tcgetattr` lo rellena entero o falla.
        let mut old: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut old) } != 0 {
            return None;
        }
        let mut raw = old;
        raw.c_lflag &= !libc::ECHO;
        raw.c_lflag |= libc::ECHONL;
        // SAFETY: `raw` es una copia válida de la configuración actual.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return None;
        }
        Some(Self { fd, old })
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        // SAFETY: restaura la configuración leída en `new`.
        unsafe {
            libc::tcsetattr(self.fd, libc::TCSANOW, &self.old);
        }
    }
}

/// Lee una línea de stdin; en un terminal, sin eco.
pub(crate) fn read_secret(prompt: &str) -> Res<String> {
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    let _echo = if tty {
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        Some(NoEcho::new().ok_or("no se pudo ocultar lo que escribes en este terminal")?)
    } else {
        None
    };
    read_secret_line(&mut stdin.lock())
}

fn read_secret_line(reader: &mut impl BufRead) -> Res<String> {
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

fn validate_secret_value(value: &str) -> Res<()> {
    if value.trim().is_empty() {
        Err("el valor no puede estar vacío o contener solo espacios".into())
    } else {
        Ok(())
    }
}

/// `omabot secretos dar ID`: el valor se lee de stdin (sin eco en un terminal) y va directo al
/// llavero del daemon. Nunca como argumento: quedaría en el historial del shell.
fn cmd_give(args: &[String]) -> Res<()> {
    validate_give_args(args)?;
    let [reference] = args else { unreachable!() };
    let mut c = Conn::open()?;
    let list = pending(&mut c)?;
    let q = find_secret_question(&list, reference)?;
    let name = q
        .secret
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_default();
    let value = read_secret(&format!("Valor de ${name} (no se muestra): "))?;
    validate_secret_value(&value).map_err(|_| "no has escrito nada: no se guarda")?;
    match c.request(Request::ProvideSecret {
        question_id: q.id,
        value: SecretString::new(value),
    })? {
        Reply::Question { question } => {
            println!(
                "Guardado en el llavero. El bot recibe: {}",
                question.answer.unwrap_or_default()
            );
            Ok(())
        }
        other => Err(unexpected(&other)),
    }
}

/// `omabot secretos revocar BOT NOMBRE`: lo borra del llavero.
fn cmd_revoke(args: &[String]) -> Res<()> {
    validate_revoke_args(args)?;
    let [bot, name] = args else { unreachable!() };
    let mut c = Conn::open()?;
    let bot = secret_bot_by_ref(&mut c, bot)?;
    let name = name.trim_start_matches('$').to_owned();
    let left = safe_revoke_result(c.request(Request::RevokeBotSecret {
        bot_id: bot.id,
        name: name.clone(),
    }))?;
    println!(
        "Revocado ${name} de {}: borrado del llavero. Le quedan {}.",
        bot.name,
        left.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn help_is_recognized_at_every_level_without_connecting() {
        for args in [
            vec!["--help"],
            vec!["-h"],
            vec!["dar", "--help"],
            vec!["dar", "-h"],
            vec!["revocar", "--help"],
            vec!["revocar", "-h"],
            vec!["pendientes", "--help"],
            vec!["pendientes", "-h"],
            vec!["forja", "--help"],
            vec!["forja", "-h"],
            vec!["motor", "--help"],
            vec!["motor", "-h"],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert!(help_requested(&args));
        }
    }

    #[test]
    fn argument_validation_never_echoes_rejected_values() {
        let secret = "sensitive-example".to_owned();
        type ValidationCase = (Vec<String>, fn(&[String]) -> Res<()>);
        let cases: [ValidationCase; 8] = [
            (vec![secret.clone(), "extra".into()], validate_list_args),
            (vec![secret.clone(), "extra".into()], validate_give_args),
            (vec![secret.clone()], validate_revoke_args),
            (vec![secret.clone()], validate_pending_args),
            (vec![secret.clone()], validate_forge_args),
            (
                vec!["bot".into(), "plugin".into(), secret.clone()],
                validate_forge_args,
            ),
            (vec![secret.clone()], validate_engine_args),
            (vec!["claude".into(), secret.clone()], validate_engine_args),
        ];
        for (args, validate) in cases {
            let error = validate(&args).unwrap_err();
            assert!(!error.contains(&secret));
            assert_eq!(error, USAGE_ERROR);
        }
    }

    #[test]
    fn secret_bot_lookup_errors_never_echo_references() {
        let reference = "secret-example-reference";
        let query_error =
            secret_bot_from_list(Err(format!("error para {reference}")), reference).unwrap_err();
        assert_eq!(query_error, "no se pudo consultar la lista de bots");
        assert!(!query_error.contains(reference));

        let unexpected =
            secret_bot_from_list(Ok(Reply::Clients { clients: vec![] }), reference).unwrap_err();
        assert_eq!(
            unexpected,
            "el daemon devolvió una respuesta inesperada al consultar los bots"
        );
        assert!(!unexpected.contains(reference));

        let missing =
            secret_bot_from_list(Ok(Reply::Bots { bots: vec![] }), reference).unwrap_err();
        assert_eq!(missing, "no se encontró ese bot");
        assert!(!missing.contains(reference));
    }

    #[test]
    fn revoke_rejection_never_echoes_secret_name() {
        let secret = "sensitive-example-name";
        let error =
            safe_revoke_result(Err(format!("ese bot no tiene el secreto {secret}"))).unwrap_err();
        assert!(!error.contains(secret));
        assert_eq!(error, "no se pudo revocar el secreto solicitado");
    }

    #[test]
    fn missing_or_ambiguous_secret_question_error_does_not_echo_reference() {
        let secret = "sensitive-example";
        let questions = Vec::new();
        let error = find_secret_question(&questions, secret);
        let error = error.unwrap_err();
        assert!(!error.contains(secret));
        assert_eq!(
            error,
            "no se encontró una petición de secreto única con ese ID"
        );
    }

    #[test]
    fn empty_and_whitespace_secret_values_are_rejected() {
        for value in ["", " ", "  \t  "] {
            assert!(validate_secret_value(value).is_err());
        }
        assert!(validate_secret_value("token").is_ok());
    }

    #[test]
    fn pure_secret_reader_removes_newlines_and_handles_eof() {
        assert_eq!(
            read_secret_line(&mut Cursor::new(b"token\r\n" as &[u8])).unwrap(),
            "token"
        );
        assert_eq!(
            read_secret_line(&mut Cursor::new(b"token\n" as &[u8])).unwrap(),
            "token"
        );
        assert_eq!(
            read_secret_line(&mut Cursor::new(b"token" as &[u8])).unwrap(),
            "token"
        );
        assert_eq!(
            read_secret_line(&mut Cursor::new(b"" as &[u8])).unwrap(),
            ""
        );
    }

    #[test]
    fn lines_show_name_purpose_and_scope_never_values() {
        let s = BotSecret {
            name: "NOTION_TOKEN".into(),
            purpose: "leer tus lecturas".into(),
            scope: "notion.so".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        assert_eq!(
            secret_line(&s),
            "$NOTION_TOKEN  leer tus lecturas (notion.so)"
        );
    }

    #[test]
    fn secret_line_handles_optional_fields() {
        let s = BotSecret {
            name: "TOKEN".into(),
            purpose: String::new(),
            scope: String::new(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        assert_eq!(secret_line(&s), "$TOKEN");
    }
}
