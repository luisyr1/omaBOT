//! Enlaces `omabot://` de la app de escritorio (#94).
//!
//! Los abre la app (registrada como `x-scheme-handler/omabot`) y los manda la CLI
//! (`omabot rapido`, `omabot abrir`) por el socket de la app
//! ([`crate::paths::app_socket_path`]). Pueden venir de cualquier sitio (una página web, un
//! correo), así que se tratan como datos: solo se aceptan estos destinos, con tamaños
//! acotados, y **ninguno envía nada**: `prompt` deja el texto escrito en el chat rápido y es
//! la persona quien confirma el envío.
//!
//! | Enlace | Qué hace |
//! | --- | --- |
//! | `omabot://rapido` | Abre el chat rápido o lo cierra si ya está delante |
//! | `omabot://abrir` | Enfoca la ventana principal |
//! | `omabot://prompt?text=…&bot=…` | Abre el chat rápido con el texto escrito, sin enviarlo |
//! | `omabot://bot/<id>` | Abre la conversación con ese bot (id o nombre) |
//! | `omabot://chat/<canal>` | Abre un canal por id o nombre |
//! | `omabot://tarea/<id>` | Abre esa tarea en el tablero (id completo o corto) |

use std::fmt;
#[cfg(unix)]
use std::io::{BufRead, BufReader, ErrorKind, Write};
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[cfg(unix)]
use crate::transport::LocalStream;

/// Esquema de los enlaces.
pub const LINK_SCHEME: &str = "omabot";
/// Tipo MIME que registra el escritorio Linux.
pub const LINK_MIME: &str = "x-scheme-handler/omabot";
/// Largo máximo del enlace entero (bytes, antes de decodificar): da para el texto más largo
/// con todos sus caracteres codificados en `%XX`.
pub const MAX_LINK_LEN: usize = 32 * 1024;
/// Largo máximo del texto de `prompt` (caracteres, ya decodificado).
pub const MAX_PROMPT_CHARS: usize = 2000;
/// Largo máximo de un id de bot o de tarea (caracteres).
pub const MAX_LINK_ID_CHARS: usize = 64;

/// Qué pide un enlace `omabot://`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppLink {
    /// Abrir o cerrar el chat rápido.
    Rapido,
    /// Enfocar la ventana principal.
    Abrir,
    /// Chat rápido con `text` escrito (sin enviar); `bot`, con quién (si no, el Coordinador).
    Prompt {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot: Option<String>,
    },
    /// Conversación con un bot (id o nombre).
    Bot { id: String },
    /// Un canal por id o nombre.
    Chat { id: String },
    /// Una tarea del tablero (id completo o corto).
    Tarea { id: String },
}

/// Por qué no vale un enlace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    Empty,
    TooLong,
    NotOmabot,
    UnknownTarget(String),
    BadPath,
    BadEscape,
    MissingId,
    BadId,
    DuplicateParam(String),
    TextTooLong,
    HiddenChars,
    ControlChars,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "enlace vacío"),
            Self::TooLong => write!(f, "enlace demasiado largo (más de {MAX_LINK_LEN} bytes)"),
            Self::NotOmabot => write!(f, "no es un enlace omabot://"),
            Self::UnknownTarget(t) => write!(
                f,
                "destino desconocido «{}»: valen rapido, abrir, prompt, bot, chat y tarea",
                visible(t)
            ),
            Self::BadPath => write!(f, "ruta de más en el enlace"),
            Self::BadEscape => write!(f, "codificación %XX no válida en el enlace"),
            Self::MissingId => write!(f, "falta el id en el enlace"),
            Self::BadId => write!(
                f,
                "id no válido: letras, números, «-», «_» o «.», hasta {MAX_LINK_ID_CHARS}"
            ),
            Self::DuplicateParam(p) => write!(f, "el parámetro «{}» va repetido", visible(p)),
            Self::TextTooLong => write!(
                f,
                "texto demasiado largo (más de {MAX_PROMPT_CHARS} caracteres)"
            ),
            Self::HiddenChars => write!(
                f,
                "el texto lleva caracteres invisibles o de control de dirección; no se abre"
            ),
            Self::ControlChars => write!(f, "el texto lleva caracteres de control"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Un trozo del enlace para un mensaje de error: corto y sin caracteres raros.
fn visible(s: &str) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| !c.is_control() && !is_hidden(*c))
        .take(40)
        .collect();
    if s.chars().count() > 40 {
        out.push('…');
    }
    out
}

/// Caracteres que no se ven o que dan la vuelta al texto (Trojan Source, ASCII oculto en
/// etiquetas Unicode): un enlace que los lleva no se abre.
pub fn is_hidden(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}'
    )
}

/// Decodifica `%XX` (y `+` como espacio si `plus`). El resultado tiene que ser UTF-8.
fn decode(s: &str, plus: bool) -> Result<String, LinkError> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = b.get(i + 1..i + 3).ok_or(LinkError::BadEscape)?;
                let hex = std::str::from_utf8(hex).map_err(|_| LinkError::BadEscape)?;
                let v = u8::from_str_radix(hex, 16).map_err(|_| LinkError::BadEscape)?;
                out.push(v);
                i += 3;
            }
            b'+' if plus => {
                out.push(b' ');
                i += 1;
            }
            x => {
                out.push(x);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| LinkError::BadEscape)
}

/// Codifica para un enlace: deja tal cual lo no reservado y `%XX` todo lo demás.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn check_id(raw: &str) -> Result<String, LinkError> {
    let id = decode(raw, false)?;
    if id.is_empty() {
        return Err(LinkError::MissingId);
    }
    let ok = id.chars().count() <= MAX_LINK_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.');
    if ok { Ok(id) } else { Err(LinkError::BadId) }
}

/// El texto de `prompt`: acotado, sin caracteres ocultos ni de control (salvo saltos de
/// línea y tabuladores) y con los finales de línea normalizados.
fn check_text(text: String) -> Result<String, LinkError> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.chars().count() > MAX_PROMPT_CHARS {
        return Err(LinkError::TextTooLong);
    }
    if text.chars().any(is_hidden) {
        return Err(LinkError::HiddenChars);
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(LinkError::ControlChars);
    }
    Ok(text)
}

impl AppLink {
    /// Lee un enlace `omabot://…`. Rechaza destinos desconocidos, ids raros, textos largos y
    /// textos con caracteres ocultos.
    pub fn parse(url: &str) -> Result<Self, LinkError> {
        let url = url.trim();
        if url.is_empty() {
            return Err(LinkError::Empty);
        }
        if url.len() > MAX_LINK_LEN {
            return Err(LinkError::TooLong);
        }
        let (scheme, rest) = url.split_once(':').ok_or(LinkError::NotOmabot)?;
        if !scheme.eq_ignore_ascii_case(LINK_SCHEME) {
            return Err(LinkError::NotOmabot);
        }
        // `omabot://x`, y también `omabot:x` (algunos lanzadores quitan las barras).
        let rest = rest.strip_prefix("//").unwrap_or(rest);
        // El fragmento no se usa.
        let rest = rest.split_once('#').map_or(rest, |(a, _)| a);
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut segs = path.split('/').filter(|s| !s.is_empty());
        let target = decode(segs.next().unwrap_or_default(), false)?.to_lowercase();
        let arg = segs.next();
        if segs.next().is_some() {
            return Err(LinkError::BadPath);
        }
        let no_arg = |link: AppLink| match arg {
            Some(_) => Err(LinkError::BadPath),
            None => Ok(link),
        };
        match target.as_str() {
            "rapido" | "rápido" => no_arg(Self::Rapido),
            "abrir" | "open" => no_arg(Self::Abrir),
            "bot" => Ok(Self::Bot {
                id: check_id(arg.ok_or(LinkError::MissingId)?)?,
            }),
            "chat" => Ok(Self::Chat {
                id: check_id(arg.ok_or(LinkError::MissingId)?)?,
            }),
            "tarea" | "task" => Ok(Self::Tarea {
                id: check_id(arg.ok_or(LinkError::MissingId)?)?,
            }),
            "prompt" => {
                if arg.is_some() {
                    return Err(LinkError::BadPath);
                }
                let mut text: Option<String> = None;
                let mut bot: Option<String> = None;
                for pair in query.split('&').filter(|p| !p.is_empty()) {
                    let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                    match decode(k, true)?.as_str() {
                        "text" | "texto" => {
                            if text.is_some() {
                                return Err(LinkError::DuplicateParam("text".into()));
                            }
                            text = Some(check_text(decode(v, true)?)?);
                        }
                        "bot" => {
                            if bot.is_some() {
                                return Err(LinkError::DuplicateParam("bot".into()));
                            }
                            // `bot=` vacío: el de siempre.
                            if !v.is_empty() {
                                bot = Some(check_id(v)?);
                            }
                        }
                        // Parámetros que no conocemos: se ignoran.
                        _ => {}
                    }
                }
                Ok(Self::Prompt {
                    text: text.unwrap_or_default(),
                    bot,
                })
            }
            "" => Err(LinkError::UnknownTarget(String::new())),
            _ => Err(LinkError::UnknownTarget(target)),
        }
    }

    /// El enlace como texto (lo que lee [`AppLink::parse`]).
    pub fn to_url(&self) -> String {
        match self {
            Self::Rapido => format!("{LINK_SCHEME}://rapido"),
            Self::Abrir => format!("{LINK_SCHEME}://abrir"),
            Self::Bot { id } => format!("{LINK_SCHEME}://bot/{}", encode(id)),
            Self::Chat { id } => format!("{LINK_SCHEME}://chat/{}", encode(id)),
            Self::Tarea { id } => format!("{LINK_SCHEME}://tarea/{}", encode(id)),
            Self::Prompt { text, bot } => {
                let mut url = format!("{LINK_SCHEME}://prompt?text={}", encode(text));
                if let Some(b) = bot {
                    url.push_str("&bot=");
                    url.push_str(&encode(b));
                }
                url
            }
        }
    }
}

// ─────────────── Pasarle un enlace a la app que ya corre ───────────────

/// Espera máxima de la otra app al pasarle un enlace.
#[cfg(unix)]
pub const FORWARD_TIMEOUT: Duration = Duration::from_secs(3);

/// Qué pasó al intentar pasarle un enlace a la app que ya corre.
#[derive(Debug)]
pub enum Forward {
    /// La otra app lo ha recibido (y contesta `ok` o un error).
    Done(Result<(), String>),
    /// No hay ninguna app escuchando: esta es la primera.
    NoApp,
}

/// Pasa `url` a la app que escucha en `path`.
#[cfg(unix)]
pub fn forward_to_app(path: &Path, url: &str) -> Forward {
    let mut s = match LocalStream::connect(path) {
        Ok(s) => s,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            return Forward::NoApp;
        }
        Err(e) => return Forward::Done(Err(format!("no se pudo hablar con la app: {e}"))),
    };
    let _ = s.set_read_timeout(Some(FORWARD_TIMEOUT));
    let _ = s.set_write_timeout(Some(FORWARD_TIMEOUT));
    if let Err(e) = s.write_all(format!("{}\n", url.trim()).as_bytes()) {
        return Forward::Done(Err(format!("no se pudo hablar con la app: {e}")));
    }
    let mut line = String::new();
    match BufReader::new(s).read_line(&mut line) {
        Ok(_) => Forward::Done(reply(&line)),
        Err(e) => Forward::Done(Err(format!("la app no contesta: {e}"))),
    }
}

/// `ok` → bien; `error: …` → el error.
fn reply(line: &str) -> Result<(), String> {
    let line = line.trim();
    if line == "ok" {
        Ok(())
    } else {
        Err(line
            .strip_prefix("error: ")
            .unwrap_or(if line.is_empty() {
                "la app ha cerrado sin contestar"
            } else {
                line
            })
            .to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<AppLink, LinkError> {
        AppLink::parse(s)
    }

    #[test]
    fn parses_known_targets() {
        assert_eq!(p("omabot://rapido"), Ok(AppLink::Rapido));
        assert_eq!(p("  OMABOT://Rapido/ \n"), Ok(AppLink::Rapido));
        assert_eq!(p("omabot:rapido"), Ok(AppLink::Rapido));
        assert_eq!(p("omabot://r%C3%A1pido"), Ok(AppLink::Rapido));
        assert_eq!(p("omabot://abrir"), Ok(AppLink::Abrir));
        assert_eq!(
            p("omabot://bot/coordi"),
            Ok(AppLink::Bot {
                id: "coordi".into()
            })
        );
        assert_eq!(
            p("omabot://tarea/3f2a9c1e-7b"),
            Ok(AppLink::Tarea {
                id: "3f2a9c1e-7b".into()
            })
        );
        assert_eq!(
            p("omabot://bot/Pe%C3%B1a#x"),
            Ok(AppLink::Bot { id: "Peña".into() })
        );
    }

    #[test]
    fn prompt_decodes_text_and_bot() {
        assert_eq!(
            p("omabot://prompt?text=hola+mundo%21%0A%C2%BFqu%C3%A9%3F&bot=lupe&utm=x"),
            Ok(AppLink::Prompt {
                text: "hola mundo!\n¿qué?".into(),
                bot: Some("lupe".into())
            })
        );
        assert_eq!(
            p("omabot://prompt"),
            Ok(AppLink::Prompt {
                text: String::new(),
                bot: None
            })
        );
        assert_eq!(
            p("omabot://prompt?text=a%0D%0Ab&bot="),
            Ok(AppLink::Prompt {
                text: "a\nb".into(),
                bot: None
            })
        );
    }

    #[test]
    fn rejects_unknown_hosts_and_schemes() {
        assert_eq!(
            p("omabot://borrar?todo=1"),
            Err(LinkError::UnknownTarget("borrar".into()))
        );
        assert_eq!(p("omabot://"), Err(LinkError::UnknownTarget(String::new())));
        assert_eq!(p("https://rapido"), Err(LinkError::NotOmabot));
        assert_eq!(p("rapido"), Err(LinkError::NotOmabot));
        assert_eq!(p(""), Err(LinkError::Empty));
        assert_eq!(p("omabot://rapido/x"), Err(LinkError::BadPath));
        assert_eq!(p("omabot://bot/a/b"), Err(LinkError::BadPath));
        assert_eq!(p("omabot://prompt/x?text=a"), Err(LinkError::BadPath));
    }

    #[test]
    fn rejects_bad_ids() {
        assert_eq!(p("omabot://chat"), Err(LinkError::MissingId));
        assert_eq!(p("omabot://chat/a%2Fb"), Err(LinkError::BadId));
        assert_eq!(p("omabot://bot"), Err(LinkError::MissingId));
        assert_eq!(p("omabot://tarea/"), Err(LinkError::MissingId));
        assert_eq!(p("omabot://bot/..%2Fetc"), Err(LinkError::BadId));
        assert_eq!(p("omabot://bot/a%20b"), Err(LinkError::BadId));
        assert_eq!(p("omabot://bot/%3Cscript%3E"), Err(LinkError::BadId));
        let long = "a".repeat(MAX_LINK_ID_CHARS + 1);
        assert_eq!(p(&format!("omabot://bot/{long}")), Err(LinkError::BadId));
        let ok = "a".repeat(MAX_LINK_ID_CHARS);
        assert!(p(&format!("omabot://bot/{ok}")).is_ok());
        assert_eq!(p("omabot://prompt?bot=a%2Fb"), Err(LinkError::BadId));
    }

    #[test]
    fn caps_lengths() {
        let text = "x".repeat(MAX_PROMPT_CHARS);
        assert!(p(&format!("omabot://prompt?text={text}")).is_ok());
        let text = "x".repeat(MAX_PROMPT_CHARS + 1);
        assert_eq!(
            p(&format!("omabot://prompt?text={text}")),
            Err(LinkError::TextTooLong)
        );
        // Cuenta caracteres, no bytes: 2000 «ñ» valen.
        let text = "%C3%B1".repeat(MAX_PROMPT_CHARS);
        assert!(p(&format!("omabot://prompt?text={text}")).is_ok());
        let url = format!("omabot://prompt?text={}", "x".repeat(MAX_LINK_LEN));
        assert_eq!(p(&url), Err(LinkError::TooLong));
    }

    #[test]
    fn rejects_hidden_and_control_chars() {
        // Control de dirección (Trojan Source), espacio de ancho cero y etiqueta Unicode.
        assert_eq!(
            p("omabot://prompt?text=a%E2%80%AEb"),
            Err(LinkError::HiddenChars)
        );
        assert_eq!(
            p("omabot://prompt?text=a%E2%80%8Bb"),
            Err(LinkError::HiddenChars)
        );
        assert_eq!(
            p("omabot://prompt?text=%F3%A0%81%81"),
            Err(LinkError::HiddenChars)
        );
        assert_eq!(
            p("omabot://prompt?text=a%1Bb"),
            Err(LinkError::ControlChars)
        );
        assert_eq!(p("omabot://prompt?text=%ZZ"), Err(LinkError::BadEscape));
        assert_eq!(p("omabot://prompt?text=%FF"), Err(LinkError::BadEscape));
        assert_eq!(p("omabot://prompt?text=%E"), Err(LinkError::BadEscape));
        assert_eq!(
            p("omabot://prompt?text=a&text=b"),
            Err(LinkError::DuplicateParam("text".into()))
        );
    }

    #[test]
    fn to_url_round_trips() {
        for link in [
            AppLink::Rapido,
            AppLink::Abrir,
            AppLink::Bot { id: "Peña".into() },
            AppLink::Chat {
                id: "equipo".into(),
            },
            AppLink::Tarea { id: "ab12".into() },
            AppLink::Prompt {
                text: "¿hola & adiós? 100% +1\nlínea".into(),
                bot: Some("lupe".into()),
            },
            AppLink::Prompt {
                text: String::new(),
                bot: None,
            },
        ] {
            assert_eq!(p(&link.to_url()), Ok(link.clone()), "{}", link.to_url());
        }
    }

    #[test]
    fn error_messages_do_not_echo_hidden_chars() {
        let e = p("omabot://x\u{202E}y").unwrap_err();
        assert!(!e.to_string().contains('\u{202E}'));
    }
    #[test]
    fn reply_reads_ok_and_errors() {
        assert_eq!(reply("ok\n"), Ok(()));
        assert_eq!(
            reply("error: destino desconocido\n"),
            Err("destino desconocido".into())
        );
        assert_eq!(reply(""), Err("la app ha cerrado sin contestar".into()));
    }

    #[cfg(unix)]
    #[test]
    fn forward_without_app_says_so() {
        let tmp = tempdir("omabot-applink-");
        let path = tmp.path().join("no-hay.sock");
        assert!(matches!(
            forward_to_app(&path, "omabot://rapido"),
            Forward::NoApp
        ));
        // Un socket huérfano (nadie escucha) cuenta como «no hay app».
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        drop(l);
        assert!(matches!(
            forward_to_app(&path, "omabot://rapido"),
            Forward::NoApp
        ));
    }

    /// Directorio temporal que se borra al soltarlo (#455).
    #[cfg(unix)]
    fn tempdir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn forward_reads_the_answer() {
        // Se suelta el último: después de cerrar el hilo que escucha en el socket.
        let tmp = tempdir("omabot-applink-ok-");
        let path = tmp.path().join("app.sock");
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let t = std::thread::spawn(move || {
            for answer in ["ok\n", "error: no\n"] {
                let (s, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                assert_eq!(line, "omabot://rapido\n");
                (&s).write_all(answer.as_bytes()).unwrap();
            }
        });
        assert!(matches!(
            forward_to_app(&path, " omabot://rapido "),
            Forward::Done(Ok(()))
        ));
        assert!(
            matches!(forward_to_app(&path, "omabot://rapido"), Forward::Done(Err(e)) if e == "no")
        );
        t.join().unwrap();
    }
}
