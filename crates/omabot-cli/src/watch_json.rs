//! Salida estable para clientes ligeros. Los eventos invalidan la vista, no se vuelcan.

use std::io::{self, BufRead, Write};
use std::os::fd::AsRawFd;

use omabot_proto::{
    AttentionItem, AttentionKind, Author, BotId, BotMessagePreview, BotState, ErrorCode, Event,
    MascotLook, Reply, Request, ServerMessage,
};
use serde::Serialize;

use crate::decide::Card;
use crate::{Conn, Res};

const VERSION: u32 = 1;
const INITIAL_WAIT_MS: i32 = 100;
const MAX_WAIT_MS: i32 = 5_000;
/// Mensajes del bot principal en `recent_messages`.
const RECENT: u32 = 3;

#[derive(Debug, PartialEq, Eq, Serialize)]
struct PendingItem {
    id: String,
    bot_id: Option<BotId>,
    title: &'static str,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
struct Pending {
    count: usize,
    items: Vec<PendingItem>,
}

impl Pending {
    fn new(items: &[AttentionItem], kind: AttentionKind, title: &'static str) -> Self {
        let mut items: Vec<_> = items
            .iter()
            .filter(|item| item.kind == kind)
            .map(|item| PendingItem {
                id: item.ref_id.clone().unwrap_or_else(|| item.key.clone()),
                bot_id: item.bot_id,
                title,
            })
            .collect();
        items.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Self {
            count: items.len(),
            items,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct BotSummary {
    id: BotId,
    name: String,
    state: BotState,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Snapshot {
    bots: Vec<BotSummary>,
    questions: Pending,
    approvals: Pending,
    front_bot_id: Option<BotId>,
    front_mascot: Option<MascotLook>,
    last_message: Option<String>,
    /// Solo con `--detalle`.
    #[serde(flatten)]
    detail: Option<Detail>,
}

/// Lo que hace falta para decidir sin abrir la app. Lleva órdenes y textos de los bots, así que
/// solo sale si se pide.
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Detail {
    cards: Vec<Card>,
    recent_messages: Vec<BotMessagePreview>,
}

#[derive(Serialize)]
struct Frame<'a> {
    version: u32,
    connected: bool,
    state: Option<&'a Snapshot>,
}

struct Session {
    conn: Conn,
    last_message_supported: bool,
    detail: bool,
}

impl Snapshot {
    fn load(session: &mut Session) -> Res<Self> {
        let conn = &mut session.conn;
        let Reply::Bots { bots } = request(conn, Request::ListBots)? else {
            return Err("respuesta inesperada a list_bots".into());
        };
        let front = bots.iter().find(|bot| bot.is_front);
        let front_bot_id = front.map(|bot| bot.id);
        let front_mascot = front.and_then(|bot| bot.mascot.clone());
        let Reply::BotStates { states } = request(conn, Request::BotStates)? else {
            return Err("respuesta inesperada a bot_states".into());
        };
        let states: std::collections::HashMap<_, _> = states
            .into_iter()
            .map(|entry| (entry.bot_id, entry.state))
            .collect();
        let mut bots: Vec<_> = bots
            .into_iter()
            .map(|bot| BotSummary {
                id: bot.id,
                name: bot.name,
                state: states.get(&bot.id).copied().unwrap_or(BotState::Idle),
            })
            .collect();
        bots.sort_unstable_by_key(|bot| bot.id);
        let Reply::Attention { items, .. } = request(conn, Request::Attention)? else {
            return Err("respuesta inesperada a attention".into());
        };
        let cards = if session.detail {
            let Reply::Questions { questions } =
                request(conn, Request::ListQuestions { all: false })?
            else {
                return Err("respuesta inesperada a list_questions".into());
            };
            Some(crate::decide::cards(&items, &questions))
        } else {
            None
        };
        let (last_message, recent_messages) = if let Some(bot_id) = front_bot_id {
            let recent = session.detail.then_some(RECENT);
            last_message(conn, bot_id, recent, &mut session.last_message_supported)?
        } else {
            (None, Vec::new())
        };
        Ok(Self {
            bots,
            // Un título libre puede contener una orden breve completa o texto privado.
            questions: Pending::new(&items, AttentionKind::Question, "Pregunta pendiente"),
            approvals: Pending::new(&items, AttentionKind::Approval, "Aprobación pendiente"),
            front_bot_id,
            front_mascot,
            last_message,
            detail: cards.map(|cards| Detail {
                cards,
                recent_messages,
            }),
        })
    }

    fn affected(&self, ev: &Event) -> bool {
        match ev {
            Event::BotCreated { .. }
            | Event::BotUpdated { .. }
            | Event::BotDeleted { .. }
            | Event::BotStateChanged { .. }
            | Event::AttentionChanged { .. }
            | Event::QuestionAsked { .. }
            | Event::QuestionAnswered { .. }
            | Event::QuestionExpired { .. } => true,
            // Cambia la explicación de una tarjeta que se está viendo.
            Event::QuestionExplanation { .. } => self.detail.is_some(),
            // El reenviador avisa de un hueco con un error sin bot, turno ni tarea.
            Event::Error {
                bot_id: None,
                message_id: None,
                task_id: None,
                ..
            } => true,
            Event::MessageCreated { message } | Event::MessageUpdated { message } => {
                matches!(message.author, Author::Bot { bot_id } if self.front_bot_id == Some(bot_id))
            }
            Event::MessageDone { bot_id, .. } | Event::TurnCancelled { bot_id, .. } => {
                self.front_bot_id == Some(*bot_id)
            }
            _ => false,
        }
    }
}

pub(crate) fn run(detail: bool) -> Res<()> {
    // SAFETY: restaura SIG_IGN para que una carrera al escribir devuelva BrokenPipe.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    match run_loop(&mut io::stdout().lock(), detail) {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other.map_err(|err| err.to_string()),
    }
}

fn run_loop(out: &mut impl Write, detail: bool) -> io::Result<()> {
    let mut wait_ms = INITIAL_WAIT_MS;
    let mut announced_offline = false;
    loop {
        if !wait_for_io(None, 0)? {
            return Ok(());
        }
        if let Ok((mut session, mut snapshot)) = connect(detail) {
            emit(out, Some(&snapshot))?;
            announced_offline = false;
            wait_ms = INITIAL_WAIT_MS;
            while next_change(&mut session.conn, &snapshot).is_ok() {
                let Ok(next) = Snapshot::load(&mut session) else {
                    break;
                };
                if next != snapshot {
                    emit(out, Some(&next))?;
                    snapshot = next;
                }
            }
        }
        if !wait_for_io(None, 0)? {
            return Ok(());
        }
        if !announced_offline {
            emit(out, None)?;
            announced_offline = true;
        }
        if !wait_for_io(None, wait_ms)? {
            return Ok(());
        }
        wait_ms = (wait_ms * 2).min(MAX_WAIT_MS);
    }
}

fn emit(out: &mut impl Write, state: Option<&Snapshot>) -> io::Result<()> {
    serde_json::to_writer(
        &mut *out,
        &Frame {
            version: VERSION,
            connected: state.is_some(),
            state,
        },
    )?;
    writeln!(out)?;
    out.flush()
}

fn connect(detail: bool) -> Res<(Session, Snapshot)> {
    let stream = crate::doctor::connect().map_err(|err| err.to_string())?;
    let mut conn = Conn::from_stream(stream)?;
    let Reply::Hello {
        min_supported,
        capabilities,
        ..
    } = request(
        &mut conn,
        Request::Hello {
            protocol_version: omabot_proto::version::CLIENT_PROTOCOL_VERSION,
            client: "omabot-cli".into(),
            client_version: Some(env!("CARGO_PKG_VERSION").into()),
        },
    )?
    else {
        return Err("respuesta inesperada a hello".into());
    };
    if !matches!(
        request(&mut conn, Request::Subscribe { after_seq: None })?,
        Reply::Subscribed { .. }
    ) {
        return Err("respuesta inesperada a subscribe".into());
    }
    // Los daemons anteriores a la negociación no anuncian capacidades.
    // En ese caso mantenemos la consulta de compatibilidad una vez por conexión.
    let last_message_supported = (min_supported.is_none() && capabilities.is_empty())
        || capabilities
            .iter()
            .any(|cap| cap == omabot_proto::version::CAP_LAST_BOT_MESSAGE);
    if !last_message_supported {
        warn_missing_last_message();
    }
    let mut session = Session {
        conn,
        last_message_supported,
        detail,
    };
    let snapshot = Snapshot::load(&mut session)?;
    Ok((session, snapshot))
}

fn request(conn: &mut Conn, req: Request) -> Res<Reply> {
    conn.request_with_reader(req, read)
}

fn warn_missing_last_message() {
    let _ = writeln!(
        io::stderr().lock(),
        "omabot watch: este daemon no admite last_bot_message; último mensaje no disponible"
    );
}

fn last_message(
    conn: &mut Conn,
    bot_id: BotId,
    recent: Option<u32>,
    supported: &mut bool,
) -> Res<(Option<String>, Vec<BotMessagePreview>)> {
    if !*supported {
        return Ok((None, Vec::new()));
    }
    let nothing = || Reply::LastBotMessage {
        text: None,
        recent: Vec::new(),
    };
    let request = Request::LastBotMessage { bot_id, recent };
    let response = conn.request_with_reader(request, |conn| {
        match read(conn)? {
            ServerMessage::Reply {
                id,
                reply:
                    Reply::Error {
                        code: ErrorCode::BadRequest,
                        message,
                        ..
                    },
            } if id == conn.next_id
                && message
                    .starts_with("petición inválida: unknown variant \x60last_bot_message\x60") =>
            {
                *supported = false;
                warn_missing_last_message();
                Ok(ServerMessage::Reply {
                    id,
                    reply: nothing(),
                })
            }
            ServerMessage::Reply {
                id,
                reply:
                    Reply::Error {
                        code: ErrorCode::Forbidden,
                        ..
                    },
            } if id == conn.next_id => {
                // El principal pudo cambiar desde list_bots. Su evento recargará la vista.
                Ok(ServerMessage::Reply {
                    id,
                    reply: nothing(),
                })
            }
            other => Ok(other),
        }
    })?;
    match response {
        Reply::LastBotMessage { text, recent } => Ok((text, recent)),
        _ => Err("respuesta inesperada a last_bot_message".into()),
    }
}

fn next_change(conn: &mut Conn, snapshot: &Snapshot) -> Res<()> {
    if std::mem::take(&mut conn.backlog)
        .iter()
        .any(|ev| snapshot.affected(ev))
    {
        return Ok(());
    }
    loop {
        if let ServerMessage::Event { event, .. } = read(conn)?
            && snapshot.affected(&event)
        {
            return Ok(());
        }
    }
}

fn read(conn: &mut Conn) -> Res<ServerMessage> {
    let mut line = Vec::new();
    loop {
        if conn.reader.buffer().is_empty()
            && !wait_for_io(Some(conn.reader.get_ref().as_raw_fd()), -1)
                .map_err(|err| err.to_string())?
        {
            return Err("salida cerrada".into());
        }
        let buf = conn.reader.fill_buf().map_err(|err| err.to_string())?;
        if buf.is_empty() {
            return Err("el daemon cerró la conexión".into());
        }
        let newline = buf.iter().position(|&b| b == b'\n');
        let n = newline.map_or(buf.len(), |i| i + 1);
        line.extend_from_slice(&buf[..n]);
        conn.reader.consume(n);
        if newline.is_some() {
            if let Some(frame) = decode(&line)? {
                return Ok(frame);
            }
            line.clear();
        }
    }
}

fn decode(line: &[u8]) -> Res<Option<ServerMessage>> {
    match serde_json::from_slice(line) {
        Ok(ServerMessage::Event {
            event: Event::Unknown,
            ..
        }) => Ok(None),
        Ok(msg) => Ok(Some(msg)),
        Err(err) => Err(format!("respuesta ilegible: {err}")),
    }
}

/// Sin sondeo: espera al socket o al cierre del lector de stdout, incluso sin eventos.
fn wait_for_io(socket: Option<i32>, timeout_ms: i32) -> io::Result<bool> {
    let mut fds = [
        libc::pollfd {
            fd: libc::STDOUT_FILENO,
            events: 0,
            revents: 0,
        },
        libc::pollfd {
            fd: socket.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        // SAFETY: el array de dos pollfd vive durante la llamada y poll no retiene el puntero.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) } >= 0 {
            return Ok(fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) == 0);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_v1() {
        let id = "00000000-0000-0000-0000-000000000001".parse().unwrap();
        let mut question =
            AttentionItem::new("question:2", AttentionKind::Question, "Texto privado", 0);
        question.ref_id = Some("2".into());
        question.bot_id = Some(id);
        let mut approval =
            AttentionItem::new("question:3", AttentionKind::Approval, "Orden privada", 0);
        approval.ref_id = Some("3".into());
        approval.detail = Some("Argumentos privados".into());
        approval.bot_id = Some(id);
        let items = [question, approval];
        let snapshot = Snapshot {
            bots: vec![BotSummary {
                id,
                name: "Coordi".into(),
                state: BotState::WaitingApproval,
            }],
            questions: Pending::new(&items, AttentionKind::Question, "Pregunta pendiente"),
            approvals: Pending::new(&items, AttentionKind::Approval, "Aprobación pendiente"),
            front_bot_id: Some(id),
            front_mascot: Some(MascotLook::new("nube", "solido", "#7aa2f7")),
            last_message: Some("Hola\nmundo".into()),
            detail: None,
        };
        let mut out = Vec::new();
        emit(&mut out, Some(&snapshot)).unwrap();
        emit(&mut out, None).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(
                r##"{"version":1,"connected":true,"state":{"bots":[{"id":"00000000-0000-0000-0000-000000000001","name":"Coordi","state":"waiting_approval"}],"questions":{"count":1,"items":[{"id":"2","bot_id":"00000000-0000-0000-0000-000000000001","title":"Pregunta pendiente"}]},"approvals":{"count":1,"items":[{"id":"3","bot_id":"00000000-0000-0000-0000-000000000001","title":"Aprobación pendiente"}]},"front_bot_id":"00000000-0000-0000-0000-000000000001","front_mascot":{"kind":"pompon","material":"felt","color":"#7aa2f7","accessory":"none","shape":"nube","style":"solido","eyes":"pastillas","gaze":"frente"},"last_message":"Hola\nmundo"}}"##,
                "\n",
                r#"{"version":1,"connected":false,"state":null}"#,
                "\n",
            )
        );
    }

    #[test]
    fn unknown_events_do_not_interrupt_the_stream() {
        assert!(
            decode(br#"{"kind":"event","event":{"type":"future_event"}}"#)
                .unwrap()
                .is_none()
        );
        assert!(decode(br#"{"kind":"reply","reply":{"type":"future_reply"}}"#).is_err());
        assert!(decode(br#"{"kind":"event","event":{"type":"bot_state_changed"}}"#).is_err());
        assert!(
            decode(br#"{"kind":"event","event":{"type":"bot_state_changed","bot_id":"00000000-0000-0000-0000-000000000001","state":"future"}}"#)
                .is_err()
        );
    }
}
