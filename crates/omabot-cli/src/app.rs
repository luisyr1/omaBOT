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
const RAPIDO_HELP: &str = "Uso: omabot rapido [--bot BOT] [TEXTO…]\nAbre o cierra el chat rápido; con texto lo abre con el texto escrito, sin enviarlo.\nUsa --help, -h o help para esta ayuda.";
const ABRIR_HELP: &str = "Uso: omabot abrir [ENLACE]\nEnfoca la app o la arranca; con ENLACE, lo abre en ella.\nUsa --help, -h o help para esta ayuda.";

/// `omabot rapido [--bot BOT] [TEXTO…]`: sin texto abre o cierra el chat rápido; con texto
/// lo abre con el texto escrito, sin enviarlo.
pub fn cmd_rapido(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{RAPIDO_HELP}");
        return Ok(());
    }
    send(&rapido_link(args)?)
}

/// `omabot abrir [ENLACE]`: enfoca la app (o la arranca); con ENLACE, lo abre en ella.
pub fn cmd_abrir(args: &[String]) -> Res<()> {
    if is_help(args) {
        println!("{ABRIR_HELP}");
        return Ok(());
    }
    validate_abrir(args)?;
    let link = match args {
        [] => AppLink::Abrir,
        [url] => AppLink::parse(url).map_err(|e| link_error(&e))?,
        _ => return Err("uso: omabot abrir [ENLACE]".into()),
    };
    send(&link)
}

fn link_error(e: &LinkError) -> String {
    format!("enlace no válido: {}", sanitize(e.to_string()))
}

fn is_help(args: &[String]) -> bool {
    matches!(args, [arg] if matches!(arg.as_str(), "--help" | "-h" | "help"))
}

fn validate_abrir(args: &[String]) -> Res<()> {
    match args {
        [] => Ok(()),
        [url] if !url.trim().is_empty() => Ok(()),
        [_] => Err("ENLACE no puede estar vacío; consulta omabot abrir --help".into()),
        _ => Err("demasiados argumentos; consulta omabot abrir --help".into()),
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
    format!(
        "la app de omaBOT no está abierta y no se pudo lanzar el programa; ábrela a mano o configura ${ENV_DESKTOP}"
    )
}

fn forward_error(error: &str) -> String {
    if error.starts_with("no se pudo hablar con la app:") {
        "no se pudo comunicar con la app de omaBOT; comprueba que siga abierta y vuelve a intentarlo".into()
    } else if error.starts_with("la app no contesta:") || error == "la app ha cerrado sin contestar"
    {
        "la app de omaBOT no contestó; vuelve a intentarlo".into()
    } else if is_link_rejection(error) {
        "la app de omaBOT rechazó el enlace; comprueba que sea válido y vuelve a intentarlo".into()
    } else {
        "la app de omaBOT recibió el enlace, pero no pudo procesarlo; comprueba que esté funcionando y vuelve a intentarlo".into()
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
                    return Err("opción --bot repetida; consulta omabot rapido --help".into());
                }
                let value = it
                    .next()
                    .ok_or("falta el valor de --bot; consulta omabot rapido --help")?;
                if value.trim().is_empty() || (value.starts_with('-') && value != "--") {
                    return Err("valor de --bot no válido; consulta omabot rapido --help".into());
                }
                bot = Some(value.clone());
            }
            other if !free => {
                if other.len() > 1 && other.starts_with('-') {
                    return Err("opción desconocida; consulta omabot rapido --help".into());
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
        return Err("los enlaces de escritorio no admiten --profile".into());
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
        assert!(forward_error("no se pudo hablar con la app: detalle").contains("comprueba"));
        assert!(forward_error("la app no contesta: detalle").contains("no contestó"));
        assert!(forward_error("no hay tal tarea\u{1b}[31m").contains("no pudo procesarlo"));
        assert!(!forward_error("no hay tal tarea\u{1b}[31m").contains("no hay tal tarea"));
        assert!(
            forward_error("no se pudo abrir el chat rápido: fallo de ventana")
                .contains("no pudo procesarlo")
        );
        assert!(
            !forward_error("no se pudo abrir el chat rápido: fallo de ventana")
                .contains("rechazó el enlace")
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
