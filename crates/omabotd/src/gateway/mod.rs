//! Pasarelas de chat externas (#137): la capa común para hablar con los bots desde otra
//! aplicación de mensajería (hoy, Telegram, #138).
//!
//! Una pasarela es un adaptador del servicio ([`Gateway`]): sabe recibir lo que llega
//! (sondeo largo, sin abrir puertos) y mandar, editar y borrar mensajes, tarjetas con botones y
//! ficheros. Todo lo demás es común y vive en el `Hub` (`hub/gateways.rs`): quién puede hablar
//! (emparejamiento), a qué canal va cada mensaje, qué respuestas salen, las preguntas y el parte
//! diario. Aquí está también la parte pura: los códigos de emparejamiento, las órdenes del chat
//! y el troceado del texto.

pub mod discord;
pub mod slack;
mod socket;
pub mod telegram;

use async_trait::async_trait;
use omabot_proto::{GatewayChatKind, GatewayKind, PAIRING_CODE_LEN, SecretString};

/// Chat del otro lado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRef {
    pub id: String,
    pub kind: GatewayChatKind,
    /// Título del grupo o nombre de la persona.
    pub title: String,
    /// Hilo nativo dentro del chat autorizado.
    pub thread: Option<String>,
    /// Mención explícita al bot del servicio.
    pub mentioned: bool,
}

/// Quién escribe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderRef {
    pub id: String,
    pub name: String,
    /// Otro bot del servicio: nunca se le atiende.
    pub is_bot: bool,
}

/// Qué es un fichero que llega.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Document,
    Photo,
    Voice,
    Audio,
    Video,
}

/// Fichero que llega con un mensaje; se descarga con [`Gateway::fetch_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
    pub kind: FileKind,
}

/// Lo que llega del servicio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound {
    Message {
        chat: ChatRef,
        sender: SenderRef,
        /// Id del mensaje en el servicio.
        message_ref: String,
        text: String,
        /// Mensaje al que contesta, si contesta a uno (para responder a una tarjeta).
        reply_to: Option<String>,
        /// Lo que cita (#382): el pasaje que la persona eligió o, sin él, el texto del mensaje
        /// al que contesta. Le llega al bot como bloque citado.
        quote: Option<String>,
        files: Vec<RemoteFile>,
    },
    /// Botón pulsado en una tarjeta.
    Button {
        chat: ChatRef,
        sender: SenderRef,
        /// Id de la pulsación, para contestarla ([`Gateway::answer_button`]).
        callback_id: SecretString,
        data: String,
        message_ref: Option<String>,
    },
}

/// Un elemento recibido y el cursor que hay que guardar para no volver a recibirlo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub cursor: String,
    /// `None`: algo que no nos interesa (otro tipo de actualización); solo cuenta el cursor.
    pub item: Option<Inbound>,
}

/// Formato del texto que sale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextFormat {
    /// Markdown de los bots: el adaptador lo convierte al formato del servicio.
    #[default]
    Markdown,
    /// Tal cual (borradores en streaming, avisos).
    Plain,
}

/// Botón de una tarjeta.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Button {
    pub label: String,
    /// Lo que vuelve al pulsarlo (en Telegram, 64 bytes como mucho).
    pub data: String,
}

/// Un mensaje que sale (un trozo: el `Hub` ya lo ha partido a [`Gateway::max_text`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Outbound {
    pub text: String,
    pub format: TextFormat,
    /// Detalle en texto literal. Telegram lo muestra en una cita desplegable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expandable: Option<String>,
    /// Presentación del adaptador Telegram. Los demás adaptadores no la reciben.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram: Option<TelegramLayout>,
    /// Filas de botones.
    pub buttons: Vec<Vec<Button>>,
    /// Sin sonido ni vibración en el teléfono.
    pub silent: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TelegramLayout {
    pub heading: String,
    #[serde(default)]
    pub quote_body: bool,
    #[serde(default)]
    pub command: Option<String>,
    /// Si está presente, el cuerpo ya es código literal, incluso sin lenguaje.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_language: Option<String>,
    /// El cuerpo se entrega como un documento literal, no como texto autovinculable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub link_document: bool,
}

impl Outbound {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            format: TextFormat::Plain,
            ..Self::default()
        }
    }

    pub fn markdown(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn silent(mut self, silent: bool) -> Self {
        self.silent = silent;
        self
    }
}

/// Qué ha fallado al hablar con el servicio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayErrorKind {
    /// Fallo transitorio que permite repetir un envío sin duplicarlo.
    Network,
    /// No se sabe si un envío ya tuvo efecto remoto. No se repite automáticamente.
    Uncertain,
    /// El servicio no acepta el token: no se reintenta.
    Unauthorized,
    /// Otro programa lee el mismo bot (o tiene un webhook): no se arregla solo.
    Conflict,
    /// Demasiadas peticiones: esperar estos segundos.
    RateLimited(u64),
    /// El servicio ha rechazado la petición (mensaje que no existe, formato…).
    Rejected,
}

/// Fallo de una pasarela. `detail` va en español y **nunca** lleva el token ni la URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayError {
    pub kind: GatewayErrorKind,
    pub detail: String,
}

impl GatewayError {
    pub fn new(kind: GatewayErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for GatewayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

pub type GatewayResult<T> = Result<T, GatewayError>;

/// Estado del turno que provocó un mensaje externo. Cada servicio elige sus propios emoji.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TurnReaction {
    Received,
    Thinking,
    Done,
    Stopped,
    Failed,
}

impl TurnReaction {
    fn emoji(self) -> &'static str {
        match self {
            Self::Received => "👀",
            Self::Thinking => "🤔",
            Self::Done => "👍",
            Self::Stopped => "😴",
            Self::Failed => "👎",
        }
    }
}

/// Adaptador de un servicio de mensajería.
#[async_trait]
pub trait Gateway: Send + Sync {
    fn kind(&self) -> GatewayKind;

    /// Caracteres como mucho por mensaje.
    fn max_text(&self) -> usize;

    /// Tamaño máximo de un fichero que se puede mandar (lo que pase se salta con una nota).
    fn max_upload(&self) -> u64 {
        u64::MAX
    }

    /// Comprueba el token y devuelve la cuenta del bot (`@nombre`).
    async fn whoami(&self) -> GatewayResult<String>;

    /// Lo que ha llegado después de `cursor` (espera un rato si no hay nada).
    async fn poll(&self, cursor: Option<&str>) -> GatewayResult<Vec<Received>>;

    /// Manda un mensaje y devuelve su id en el servicio.
    async fn send(&self, chat: &str, out: &Outbound) -> GatewayResult<String>;

    /// Manda un mensaje relacionado con el original, si el servicio puede enlazarlos.
    async fn send_reply(
        &self,
        chat: &str,
        _message_ref: &str,
        out: &Outbound,
    ) -> GatewayResult<String> {
        self.send(chat, out).await
    }

    /// Cambia el texto (y los botones) de un mensaje ya enviado.
    async fn edit(&self, chat: &str, message_ref: &str, out: &Outbound) -> GatewayResult<()>;

    async fn delete(&self, chat: &str, message_ref: &str) -> GatewayResult<()>;

    /// Pone una reacción del bot en el mensaje original.
    async fn react(
        &self,
        _chat: &str,
        _message_ref: &str,
        _state: TurnReaction,
    ) -> GatewayResult<()> {
        Ok(())
    }

    /// Retira la reacción anterior del bot. Telegram ya la reemplaza al poner la nueva.
    async fn unreact(
        &self,
        _chat: &str,
        _message_ref: &str,
        _state: TurnReaction,
    ) -> GatewayResult<()> {
        Ok(())
    }

    /// Contesta a la pulsación de un botón (un aviso breve en el teléfono).
    async fn answer_button(&self, callback_id: &str, text: &str) -> GatewayResult<()>;

    /// Manda un fichero.
    async fn send_file(
        &self,
        chat: &str,
        name: &str,
        bytes: Vec<u8>,
        caption: &str,
        silent: bool,
    ) -> GatewayResult<String>;

    /// Descarga un fichero recibido (como mucho `max_bytes`).
    async fn fetch_file(&self, file: &RemoteFile, max_bytes: u64) -> GatewayResult<Vec<u8>>;

    /// Publica el menú de órdenes del chat. Por defecto, nada.
    async fn set_commands(&self, _commands: &[(&str, &str)]) -> GatewayResult<()> {
        Ok(())
    }
}

// ───────────────────────────── Emparejamiento ─────────────────────────────

/// Alfabeto de los códigos: sin 0/O ni 1/I, que se confunden al copiarlos.
const PAIRING_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Código de emparejamiento nuevo, de [`PAIRING_CODE_LEN`] caracteres al azar (del sistema).
pub fn new_pairing_code() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; PAIRING_CODE_LEN];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(pairing_code_from(&bytes))
}

/// 256 es múltiplo de 32: el módulo no sesga.
fn pairing_code_from(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| PAIRING_ALPHABET[(*b as usize) % PAIRING_ALPHABET.len()] as char)
        .collect()
}

/// Compara dos códigos sin cortar en la primera diferencia.
pub fn same_code(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

// ───────────────────────────── Órdenes del chat ─────────────────────────────

/// Órdenes que entiende la pasarela. Lo demás (también otras que empiezan por `/`) va al bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatCommand {
    /// `/start [CÓDIGO]` (lo manda Telegram al abrir el bot; con código, empareja).
    Start(Option<String>),
    Help,
    /// `/bot` lista los bots; `/bot NOMBRE` cambia de bot.
    Bot(Option<String>),
    /// `/parar`: para el turno del bot en cascada (#358); `/parar todo`, el de todos, y deja
    /// en pausa las rutinas y las rondas.
    Stop {
        all: bool,
    },
    /// `/reanudar`: reanuda las rutinas y las rondas tras «parar todo».
    Resume,
    /// `/estado`: con quién hablas y qué espera.
    Status,
    /// `/pendientes`: vuelve a mandar las tarjetas de las preguntas pendientes.
    Pending,
    /// `/parte` (dice cómo está), `/parte si` o `/parte no`.
    Brief(Option<bool>),
    /// Solo admite volver a preguntar; cualquier otro argumento muestra el uso.
    PermissionMode {
        disable: bool,
    },
}

/// Menú de órdenes (nombre y descripción) para el servicio.
pub const COMMANDS: &[(&str, &str)] = &[
    ("bot", "Con qué bot hablas (o /bot NOMBRE para cambiar)"),
    (
        "parar",
        "Para el turno del bot y lo que encargó (/parar todo: todos)",
    ),
    (
        "reanudar",
        "Reanuda las rutinas y las rondas tras /parar todo",
    ),
    ("pendientes", "Preguntas y aprobaciones que te esperan"),
    ("estado", "Con quién hablas y qué está pasando"),
    ("parte", "Recibir el parte diario: /parte si o /parte no"),
    (
        "permisos",
        "Desactiva los permisos automáticos con /permisos preguntar",
    ),
    ("ayuda", "Qué se puede hacer desde aquí"),
];

/// Lee una orden del chat. `/orden@CuentaDelBot args` también vale (grupos).
pub fn parse_command(text: &str) -> Option<ChatCommand> {
    let text = text.trim();
    let rest = text.strip_prefix('/')?;
    let (head, args) = match rest.split_once(char::is_whitespace) {
        Some((h, a)) => (h, a.trim()),
        None => (rest, ""),
    };
    let name = head.split('@').next().unwrap_or(head).to_lowercase();
    let arg = (!args.is_empty()).then(|| args.to_owned());
    Some(match name.as_str() {
        "start" | "empezar" => ChatCommand::Start(arg),
        "ayuda" | "help" => ChatCommand::Help,
        "bot" | "bots" => ChatCommand::Bot(arg),
        "parar" | "stop" | "cancelar" => ChatCommand::Stop {
            all: matches!(args.to_lowercase().as_str(), "todo" | "todos" | "all"),
        },
        "reanudar" | "resume" => ChatCommand::Resume,
        "estado" | "status" => ChatCommand::Status,
        "pendientes" | "bandeja" => ChatCommand::Pending,
        "permisos" => ChatCommand::PermissionMode {
            disable: args.eq_ignore_ascii_case("preguntar"),
        },
        "parte" => ChatCommand::Brief(match args.to_lowercase().as_str() {
            "" => None,
            "si" | "sí" | "on" | "1" | "activar" => Some(true),
            "no" | "off" | "0" | "desactivar" => Some(false),
            _ => return Some(ChatCommand::Help),
        }),
        _ => return None,
    })
}

/// Texto de `/ayuda`.
pub const HELP: &str = "Hablas con tu equipo de omaBOT. Escribe y te responde el bot con el que \
estás (el Coordinador, por defecto).\n\n/bot — con qué bot hablas; /bot NOMBRE para cambiar\n\
/parar — para el turno del bot y lo que encargó; /parar todo, el de todos\n/reanudar — \
reanuda las rutinas y las rondas tras /parar todo\n/pendientes — preguntas y aprobaciones que te \
esperan\n/estado — con quién hablas y qué está pasando\n/parte si|no — recibir el parte diario\n/permisos preguntar — desactivar permisos automáticos\n\n\
Para contestar a una pregunta, pulsa un botón o responde a su mensaje. Los secretos no se dan \
desde aquí: abre la app.";

// ───────────────────────────── Troceado ─────────────────────────────

/// Parte `text` en trozos de como mucho `max` caracteres, por párrafos, líneas o espacios, y
/// sin romper los bloques de código: si uno queda partido, se cierra al final del trozo y se
/// vuelve a abrir (con su lenguaje) al principio del siguiente.
pub fn split_text(text: &str, max: usize) -> Vec<String> {
    // Margen para la valla que se añade al cerrar y reabrir un bloque.
    let max = max.max(64);
    let budget = max - 16;
    let mut out = Vec::new();
    let mut rest = text.trim_end().to_owned();
    let mut reopen: Option<String> = None;
    while !rest.is_empty() {
        let mut chunk = String::new();
        if let Some(fence) = reopen.take() {
            chunk.push_str(&fence);
            chunk.push('\n');
        }
        let room = budget.saturating_sub(chunk.chars().count()).max(1);
        if rest.chars().count() <= room {
            chunk.push_str(&rest);
            rest.clear();
        } else {
            let cut = cut_point(&rest, room);
            chunk.push_str(rest[..cut].trim_end());
            rest = rest[cut..].trim_start_matches([' ', '\n']).to_owned();
        }
        if let Some(open) = open_fence(&chunk) {
            chunk.push_str("\n```");
            reopen = Some(open);
        }
        out.push(chunk);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Byte en el que cortar para quedarse con como mucho `room` caracteres: el último salto de
/// párrafo, de línea o espacio de la segunda mitad; si no hay, a pelo.
fn cut_point(text: &str, room: usize) -> usize {
    let hard = text
        .char_indices()
        .nth(room)
        .map(|(i, _)| i)
        .unwrap_or(text.len());
    let window = &text[..hard];
    let half = hard / 2;
    for sep in ["\n\n", "\n", " "] {
        if let Some(i) = window.rfind(sep)
            && i > half
        {
            return i + sep.len();
        }
    }
    hard
}

/// Si `chunk` deja un bloque de código abierto, la valla con la que se abrió (```` ```rust ````).
fn open_fence(chunk: &str) -> Option<String> {
    let mut open: Option<String> = None;
    for line in chunk.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            open = match open {
                Some(_) => None,
                None => Some(t.trim_end().to_owned()),
            };
        }
    }
    open
}

/// Los últimos `max` caracteres de `text` (para el borrador en streaming), con «…» delante si
/// se recorta.
pub fn tail(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_owned();
    }
    let skip = n - max + 1;
    let mut out = String::from("…");
    out.extend(text.chars().skip(skip));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_codes_use_the_unambiguous_alphabet() {
        let code = new_pairing_code().unwrap();
        assert_eq!(code.len(), PAIRING_CODE_LEN);
        assert!(
            code.bytes().all(|b| PAIRING_ALPHABET.contains(&b)),
            "{code}"
        );
        assert!(!code.contains(['0', 'O', '1', 'I']));
        assert_eq!(pairing_code_from(&[0, 31, 32, 255, 1, 2, 3, 4]), "A9A9BCDE");
        assert_ne!(new_pairing_code().unwrap(), code);
        assert!(same_code("ABCD2345", "ABCD2345"));
        assert!(!same_code("ABCD2345", "ABCD2346"));
        assert!(!same_code("ABCD", "ABCD2345"));
    }

    #[test]
    fn commands_are_parsed_and_the_rest_goes_to_the_bot() {
        assert_eq!(parse_command("/start"), Some(ChatCommand::Start(None)));
        assert_eq!(
            parse_command("/start ABCD-EFGH"),
            Some(ChatCommand::Start(Some("ABCD-EFGH".into())))
        );
        assert_eq!(
            parse_command("/bot@omabot_bot Pixel Dev"),
            Some(ChatCommand::Bot(Some("Pixel Dev".into())))
        );
        assert_eq!(parse_command("/bot"), Some(ChatCommand::Bot(None)));
        assert_eq!(
            parse_command(" /PARAR "),
            Some(ChatCommand::Stop { all: false })
        );
        assert_eq!(
            parse_command("/parar todo"),
            Some(ChatCommand::Stop { all: true })
        );
        assert_eq!(parse_command("/reanudar"), Some(ChatCommand::Resume));
        assert_eq!(
            parse_command("/parte sí"),
            Some(ChatCommand::Brief(Some(true)))
        );
        assert_eq!(
            parse_command("/parte no"),
            Some(ChatCommand::Brief(Some(false)))
        );
        assert_eq!(parse_command("/parte"), Some(ChatCommand::Brief(None)));
        assert_eq!(parse_command("/parte quizá"), Some(ChatCommand::Help));
        assert_eq!(parse_command("/pendientes"), Some(ChatCommand::Pending));
        assert_eq!(parse_command("/say hola"), None);
        assert_eq!(parse_command("hola /bot"), None);
        for (name, desc) in COMMANDS {
            assert!(parse_command(&format!("/{name}")).is_some(), "{name}");
            assert!((3..=256).contains(&desc.chars().count()));
        }
    }

    #[test]
    fn long_text_is_split_without_breaking_code_blocks() {
        assert_eq!(split_text("hola", 100), vec!["hola"]);
        let para = "palabra ".repeat(30);
        let text = format!("{para}\n\n{para}");
        let parts = split_text(&text, 300);
        assert!(parts.len() >= 2, "{parts:?}");
        assert!(parts.iter().all(|p| p.chars().count() <= 300));
        let code = format!("Mira:\n```rust\n{}```\nFin.", "let x = 1;\n".repeat(60));
        let parts = split_text(&code, 200);
        assert!(parts.len() > 2);
        for p in &parts {
            assert!(p.chars().count() <= 200, "{p}");
            assert_eq!(p.matches("```").count() % 2, 0, "valla sin cerrar: {p}");
        }
        assert!(parts[1].starts_with("```rust\n"), "{}", parts[1]);
        assert!(parts.last().unwrap().ends_with("Fin."));
        // Sin espacios: a pelo, sin perder caracteres.
        let blob = "ñ".repeat(500);
        let parts = split_text(&blob, 100);
        assert_eq!(parts.concat(), blob);
    }

    #[test]
    fn tail_keeps_the_end() {
        assert_eq!(tail("hola", 10), "hola");
        assert_eq!(tail("abcdefghij", 5), "…ghij");
    }
}
