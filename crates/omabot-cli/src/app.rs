//! `omabot rapido` y `omabot abrir`: hablan con la app de escritorio, no con el daemon (#94).
//!
//! Le pasan un enlace `omabot://` por su socket ([`omabot_proto::paths::app_socket_path`]).
//! Si la app no está abierta, la lanzan con el enlace (`omabot-desktop omabot://…`, o el
//! programa de `$OMABOT_DESKTOP`) y vuelven en seguida. Pensado para un `bind` de Hyprland:
//! `bind = SUPER, B, exec, omabot rapido`.

use std::process::{Command, Stdio};

use omabot_proto::links::{Forward, forward_to_app};
use omabot_proto::{AppLink, LinkError};

use crate::Res;

/// Variable con el programa de la app (por defecto, `omabot-desktop` del PATH).
pub const ENV_DESKTOP: &str = "OMABOT_DESKTOP";
const RAPIDO_HELP: &str = "Uso: omabot rapido [--bot BOT] [TEXTO…]\nAbre o cierra el chat rápido; con texto lo abre con el texto escrito, sin enviarlo; con --bot lo dirige a ese bot.\nUn TEXTO que empiece por «-» va detrás de `--`: omabot rapido -- -texto.\nUsa --help, -h o help para esta ayuda.";
const ABRIR_HELP: &str = "Uso: omabot abrir [ENLACE]\nEnfoca la app o la arranca; con ENLACE, lo abre en ella.\nEnlaces: omabot://bot/ID, omabot://chat/CANAL, omabot://tarea/ID y omabot://prompt?text=…\nUsa --help, -h o help para esta ayuda.";
const RAPIDO_HELP_EN: &str = "Usage: omabot rapido [--bot BOT] [TEXT…]\nOpens or closes quick chat; with text, opens it with the text entered, without sending it; --bot directs it to that bot.\nPut TEXT beginning with «-» after `--`: omabot rapido -- -text.\nUse --help, -h or help for this help.";
const ABRIR_HELP_EN: &str = "Usage: omabot abrir [LINK]\nFocuses or starts the app; with LINK, opens it in the app.\nLinks: omabot://bot/ID, omabot://chat/CHANNEL, omabot://tarea/ID, and omabot://prompt?text=…\nUse --help, -h or help for this help.";

fn english() -> bool {
    crate::help_is_english(
        std::env::var("LC_ALL").ok().as_deref(),
        std::env::var("LC_MESSAGES").ok().as_deref(),
        std::env::var("LANG").ok().as_deref(),
    )
}

fn translated(en: bool, es: &'static str, english: &'static str) -> &'static str {
    if en { english } else { es }
}

pub(crate) fn command_help(command: &str) -> Option<&'static str> {
    match command {
        "rapido" => Some(translated(english(), RAPIDO_HELP, RAPIDO_HELP_EN)),
        "abrir" => Some(translated(english(), ABRIR_HELP, ABRIR_HELP_EN)),
        _ => None,
    }
}

/// `omabot rapido [--bot BOT] [TEXTO…]`: sin texto abre o cierra el chat rápido; con texto
/// lo abre con el texto escrito, sin enviarlo.
pub fn cmd_rapido(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{}", translated(english(), RAPIDO_HELP, RAPIDO_HELP_EN));
        return Ok(());
    }
    send(&rapido_link(args)?)
}

/// `omabot abrir [ENLACE]`: enfoca la app (o la arranca); con ENLACE, lo abre en ella.
pub fn cmd_abrir(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{}", translated(english(), ABRIR_HELP, ABRIR_HELP_EN));
        return Ok(());
    }
    validate_abrir(args)?;
    let link = match args {
        [] => AppLink::Abrir,
        [url] => AppLink::parse(url).map_err(|e| link_error(&e))?,
        _ => {
            return Err(translated(
                english(),
                "uso: omabot abrir [ENLACE]",
                "usage: omabot abrir [ENLACE]",
            )
            .into());
        }
    };
    send(&link)
}

fn link_error(e: &LinkError) -> String {
    if !english() {
        return format!("enlace no válido: {}", sanitize(e.to_string()));
    }
    use omabot_proto::links::{MAX_LINK_ID_CHARS, MAX_LINK_LEN, MAX_PROMPT_CHARS, is_hidden};
    let visible = |s: &str| {
        let mut out: String = s
            .chars()
            .filter(|c| !c.is_control() && !is_hidden(*c))
            .take(40)
            .collect();
        if s.chars().count() > 40 {
            out.push('…');
        }
        out
    };
    let detail = match e {
        LinkError::Empty => "empty link".into(),
        LinkError::TooLong => format!("link too long (over {MAX_LINK_LEN} bytes)"),
        LinkError::NotOmabot => "not an omabot:// link".into(),
        LinkError::UnknownTarget(t) => format!(
            "unknown target «{}»: use rapido, abrir, prompt, bot, chat or tarea",
            visible(t)
        ),
        LinkError::BadPath => "extra path in link".into(),
        LinkError::BadEscape => "invalid %XX encoding in link".into(),
        LinkError::MissingId => "missing id in link".into(),
        LinkError::BadId => {
            format!("invalid id: letters, numbers, «-», «_» or «.», up to {MAX_LINK_ID_CHARS}")
        }
        LinkError::DuplicateParam(p) => format!("duplicate parameter «{}»", visible(p)),
        LinkError::TextTooLong => format!("text too long (over {MAX_PROMPT_CHARS} characters)"),
        LinkError::HiddenChars => {
            "text contains invisible or directional control characters; it will not be opened"
                .into()
        }
        LinkError::ControlChars => "text contains control characters".into(),
    };
    format!("invalid link: {detail}")
}

fn is_help(args: &[String]) -> bool {
    matches!(args, [arg] if matches!(arg.as_str(), "--help" | "-h" | "help"))
}

fn validate_abrir(args: &[String]) -> Res<()> {
    match args {
        [] => Ok(()),
        [url] if !url.trim().is_empty() => Ok(()),
        [_] => Err(translated(
            english(),
            "ENLACE no puede estar vacío; consulta omabot abrir --help",
            "LINK cannot be empty; see omabot abrir --help",
        )
        .into()),
        _ => Err(translated(
            english(),
            "demasiados argumentos; consulta omabot abrir --help",
            "too many arguments; see omabot abrir --help",
        )
        .into()),
    }
}

fn sanitize(input: impl AsRef<str>) -> String {
    input.as_ref().chars().filter(|c| !c.is_control()).collect()
}

fn desktop_program(value: Option<&str>) -> &str {
    value
        .filter(|p| !p.trim().is_empty())
        .unwrap_or("omabot-desktop")
}

fn launch_error() -> String {
    if english() {
        return format!(
            "the omaBOT app is not open and the program could not be launched; open it manually or set ${ENV_DESKTOP}"
        );
    }
    format!(
        "la app de omaBOT no está abierta y no se pudo lanzar el programa; ábrela a mano o configura ${ENV_DESKTOP}"
    )
}

fn forward_error(error: &str) -> String {
    if error.starts_with("no se pudo hablar con la app:") {
        translated(english(), "no se pudo comunicar con la app de omaBOT; comprueba que siga abierta y vuelve a intentarlo", "could not communicate with the omaBOT app; check that it is still open and try again").into()
    } else if error.starts_with("la app no contesta:") || error == "la app ha cerrado sin contestar"
    {
        translated(
            english(),
            "la app de omaBOT no contestó; vuelve a intentarlo",
            "the omaBOT app did not respond; try again",
        )
        .into()
    } else if is_link_rejection(error) {
        translated(
            english(),
            "la app de omaBOT rechazó el enlace; comprueba que sea válido y vuelve a intentarlo",
            "the omaBOT app rejected the link; check that it is valid and try again",
        )
        .into()
    } else {
        translated(english(), "la app de omaBOT recibió el enlace, pero no pudo procesarlo; comprueba que esté funcionando y vuelve a intentarlo", "the omaBOT app received the link but could not process it; check that it is working and try again").into()
    }
}

fn is_link_rejection(error: &str) -> bool {
    matches!(
        error,
        "enlace vacío"
            | "no es un enlace omabot://"
            | "ruta de más en el enlace"
            | "codificación %XX no válida en el enlace"
            | "falta el id en el enlace"
            | "id no válido: letras, números, «-», «_» o «.», hasta 64"
            | "texto demasiado largo (más de 4096 caracteres)"
            | "el texto lleva caracteres invisibles o de control de dirección; no se abre"
            | "el texto lleva caracteres de control"
    ) || error.starts_with("enlace demasiado largo (más de ")
        || error.starts_with("destino desconocido «")
        || error.starts_with("el parámetro «") && error.ends_with(" va repetido")
}

fn rapido_link(args: &[String]) -> Res<AppLink> {
    let mut bot: Option<String> = None;
    let mut words: Vec<&str> = Vec::new();
    let mut it = args.iter();
    let mut free = false;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" if !free => free = true,
            "-b" | "--bot" if !free => {
                if bot.is_some() {
                    return Err(translated(
                        english(),
                        "opción --bot repetida; consulta omabot rapido --help",
                        "duplicate --bot option; see omabot rapido --help",
                    )
                    .into());
                }
                let value = it.next().ok_or(translated(
                    english(),
                    "falta el valor de --bot; consulta omabot rapido --help",
                    "missing --bot value; see omabot rapido --help",
                ))?;
                if value.trim().is_empty() || (value.starts_with('-') && value != "--") {
                    return Err(translated(
                        english(),
                        "valor de --bot no válido; consulta omabot rapido --help",
                        "invalid --bot value; see omabot rapido --help",
                    )
                    .into());
                }
                bot = Some(value.clone());
            }
            other if !free => {
                if other.len() > 1 && other.starts_with('-') {
                    return Err(translated(
                        english(),
                        "opción desconocida; consulta omabot rapido --help",
                        "unknown option; see omabot rapido --help",
                    )
                    .into());
                }
                words.push(other);
            }
            other => words.push(other),
        }
    }
    let text = words.join(" ");
    if text.is_empty() && bot.is_none() {
        return Ok(AppLink::Rapido);
    }
    // Se valida igual que si viniera de fuera: mismo tope y mismos caracteres prohibidos.
    let link = AppLink::Prompt { text, bot };
    AppLink::parse(&link.to_url()).map_err(|e| link_error(&e))
}

fn send(link: &AppLink) -> Res<()> {
    if omabot_proto::paths::has_profile() {
        return Err(translated(
            english(),
            "los enlaces de escritorio no admiten --profile",
            "desktop links do not support --profile",
        )
        .into());
    }
    let url = link.to_url();
    let path = omabot_proto::paths::app_socket_path();
    match forward_to_app(&path, &url) {
        Forward::Done(r) => r.map_err(|e| forward_error(&e)),
        Forward::NoApp => launch(&url),
    }
}

/// Lanza la app con el enlace, desacoplada de esta terminal, y no la espera.
fn launch(url: &str) -> Res<()> {
    let configured = std::env::var(ENV_DESKTOP).ok();
    let program = desktop_program(configured.as_deref());
    let mut cmd = Command::new(program);
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    {
        use std::os::unix::process::CommandExt;
        // Su propio grupo: no muere con la terminal ni con el Ctrl+C de quien la lanzó.
        cmd.process_group(0);
    }
    cmd.spawn().map(|_| ()).map_err(|_| launch_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn localized_messages_without_app() {
        if let Ok(language) = std::env::var("OMABOT_TEST_APP_LANGUAGE") {
            let en = language == "en";
            assert_eq!(english(), en);
            assert!(translated(en, RAPIDO_HELP, RAPIDO_HELP_EN).contains(if en {
                "Usage:"
            } else {
                "Uso:"
            }));
            assert!(translated(en, ABRIR_HELP, ABRIR_HELP_EN).contains(if en {
                "Focuses"
            } else {
                "Enfoca"
            }));
            for help in ["--help", "-h", "help"] {
                assert!(cmd_rapido(&args(&[help])).is_ok());
                assert!(cmd_abrir(&args(&[help])).is_ok());
            }
            for command in ["rapido", "abrir"] {
                for help in ["--help", "-h"] {
                    assert!(crate::wants_help(&args(&[help])));
                    let output = crate::command_help(command).unwrap();
                    assert!(output.starts_with(if en { "Usage:" } else { "Uso:" }));
                    assert!(output.contains(&format!("omabot {command}")));
                }
            }
            let rapido_help = command_help("rapido").unwrap();
            assert!(rapido_help.contains(translated(
                en,
                "con --bot lo dirige a ese bot",
                "--bot directs it to that bot"
            )));
            let abrir_help = command_help("abrir").unwrap();
            assert!(abrir_help.contains(translated(
                en,
                "Enlaces: omabot://bot/ID",
                "Links: omabot://bot/ID"
            )));
            for input in [
                vec!["--bot"],
                vec!["--bot", ""],
                vec!["--bot", "a", "-b", "b"],
                vec!["--unknown"],
            ] {
                let error = rapido_link(&args(&input)).unwrap_err();
                assert!(error.contains(if en { "see omabot" } else { "consulta omabot" }));
            }
            for input in [vec![""], vec!["a", "b"]] {
                let error = validate_abrir(&args(&input)).unwrap_err();
                assert!(error.contains(if en { "see omabot" } else { "consulta omabot" }));
            }
            let empty_link = validate_abrir(&args(&[""])).unwrap_err();
            assert!(empty_link.contains(if en {
                "LINK cannot be empty"
            } else {
                "ENLACE no puede estar vacío"
            }));
            assert!(link_error(&LinkError::NotOmabot).starts_with(if en {
                "invalid link:"
            } else {
                "enlace no válido:"
            }));
            assert!(!forward_error("private detail").contains("private detail"));
            return;
        }
        for (locale, expected) in [("en_US.UTF-8", "en"), ("es_ES.UTF-8", "es")] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "app::tests::localized_messages_without_app"])
                .env("OMABOT_TEST_APP_LANGUAGE", expected)
                .env("LC_ALL", locale)
                .env("LC_MESSAGES", if expected == "en" { "es" } else { "en" })
                .env("LANG", if expected == "en" { "es" } else { "en" })
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
        }
    }

    #[test]
    fn rapido_without_text_toggles() {
        assert_eq!(rapido_link(&[]), Ok(AppLink::Rapido));
    }

    #[test]
    fn rapido_with_text_prefills() {
        assert_eq!(
            rapido_link(&args(&["--bot", "lupe", "mira", "esto"])),
            Ok(AppLink::Prompt {
                text: "mira esto".into(),
                bot: Some("lupe".into())
            })
        );
        assert_eq!(
            rapido_link(&args(&["--", "-x", "--bot"])),
            Ok(AppLink::Prompt {
                text: "-x --bot".into(),
                bot: None
            })
        );
        assert!(rapido_link(&args(&["--raro"])).is_err());
        assert!(rapido_link(&args(&["--bot"])).is_err());
    }

    #[test]
    fn rapido_applies_link_limits() {
        let long = "x".repeat(omabot_proto::links::MAX_PROMPT_CHARS + 1);
        assert!(rapido_link(&args(&[&long])).is_err());
        assert!(rapido_link(&args(&["a\u{202E}b"])).is_err());
        assert!(rapido_link(&args(&["--bot", "a/b", "hola"])).is_err());
    }

    #[test]
    fn help_and_validation_are_pure() {
        for help in ["--help", "-h", "help"] {
            assert!(is_help(&args(&[help])));
        }
        assert!(validate_abrir(&args(&[""])).is_err());
        assert!(validate_abrir(&args(&["  "])).is_err());
        assert!(validate_abrir(&args(&["a", "b"])).is_err());
        assert!(validate_abrir(&args(&["omabot://abrir"])).is_ok());
    }

    #[test]
    fn rapido_validates_bot_and_preserves_separator() {
        for invalid in [
            vec!["--bot", "uno", "-b", "dos"],
            vec!["--bot", ""],
            vec!["-b", "  "],
            vec!["--bot", "--help"],
            vec!["--bot", "uno\ndos"],
            vec!["--bot", "uno\u{1b}[31m"],
        ] {
            assert!(rapido_link(&args(&invalid)).is_err());
        }
        assert_eq!(
            rapido_link(&args(&["--bot", "uno", "--", "--help"])),
            Ok(AppLink::Prompt {
                text: "--help".into(),
                bot: Some("uno".into())
            })
        );
    }

    #[test]
    fn error_helpers_strip_controls_and_resolve_desktop() {
        assert_eq!(sanitize("x\u{1b}[31m\ny"), "x[31my");
        assert!(!launch_error().contains('\n'));
        assert_eq!(desktop_program(Some("  ")), "omabot-desktop");
        assert_eq!(desktop_program(Some("/path/app")), "/path/app");
        assert!(
            forward_error("no se pudo hablar con la app: detalle").contains(translated(
                english(),
                "comprueba",
                "check"
            ))
        );
        assert!(
            forward_error("la app no contesta: detalle").contains(translated(
                english(),
                "no contestó",
                "did not respond"
            ))
        );
        let processing_error = translated(english(), "no pudo procesarlo", "could not process it");
        assert!(forward_error("no hay tal tarea\u{1b}[31m").contains(processing_error));
        assert!(!forward_error("no hay tal tarea\u{1b}[31m").contains("no hay tal tarea"));
        assert!(
            forward_error("no se pudo abrir el chat rápido: fallo de ventana")
                .contains(processing_error)
        );
        assert!(
            !forward_error("no se pudo abrir el chat rápido: fallo de ventana").contains(
                translated(english(), "rechazó el enlace", "rejected the link")
            )
        );
        assert!(
            link_error(&LinkError::UnknownTarget("\u{1b}[31m\n".into()))
                .chars()
                .all(|c| !c.is_control())
        );
    }

    #[test]
    fn abrir_rejects_foreign_links() {
        assert!(cmd_abrir(&args(&["https://example.org"])).is_err());
        assert!(cmd_abrir(&args(&["omabot://borrar"])).is_err());
        assert!(cmd_abrir(&args(&["a", "b"])).is_err());
    }
}
