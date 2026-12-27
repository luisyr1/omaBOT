//! Conexión privada para vincular entradas de 1Password (#1619). Protocolo y límites en
//! `docs/protocolo-referencias-gestor.md`.
//!
//! Va por su propia conexión y no por la de [`crate::bridge`]: el daemon cancela el listado con
//! cualquier dato que entre por ella, y cerrarla basta para soltarlo. La página solo puede pedir
//! las cinco operaciones de [`Request`]. Aquí no se registra nada: ni títulos, ni sitios, ni errores
//! con contenido. A la página solo le llega un motivo cerrado ([`Failure`]).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use omabot_proto::vault::{MANAGER_CAPABILITY, ManagerReply as Reply, ManagerRequest as Request};
use omabot_transport::{LocalStream, Stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;

type Reader = BufReader<<Stream as LocalStream>::Reader>;
type Writer = <Stream as LocalStream>::Writer;

/// Hasta 500 coincidencias con sus identificadores caben de sobra.
const MAX_LINE: u64 = 4 * 1024 * 1024;
const SHORT: Duration = Duration::from_secs(15);
/// El daemon corta a los 60 s. Este margen solo salta si deja de contestar.
const LISTING: Duration = Duration::from_secs(70);
/// Lo que se espera a saber si la cancelación llegó antes que la escritura.
const CANCEL: Duration = Duration::from_secs(3);

#[derive(Debug, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    /// No hay conexión con el daemon.
    Offline,
    /// El daemon no anuncia la capacidad a esta aplicación, o rechaza la petición.
    Unsupported,
    /// Ya hay una búsqueda en marcha, aquí o en otra conexión.
    Busy,
    /// Falta la herramienta de línea de órdenes del gestor.
    NotInstalled,
    /// Se envió y no hay respuesta: puede haberse hecho o no.
    Unknown,
}

pub(crate) struct Manager {
    socket: PathBuf,
    slot: Mutex<Slot>,
    /// Una operación cancelada lo tiene hasta que el daemon la suelta: buscar otra vez enseguida
    /// no debe chocar con ella.
    turn: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Slot {
    next: u64,
    /// La operación en marcha y cómo pararla.
    running: Option<(u64, oneshot::Sender<()>)>,
    /// La conexión que hizo el último listado: el vínculo tiene que ir por ella.
    selected: Option<Session>,
}

pub(crate) struct Session {
    reader: Reader,
    writer: Writer,
    next: u64,
}

/// Lo único que se mira de una línea del daemon. Los eventos y lo demás se saltan.
#[derive(Deserialize)]
struct Line {
    id: Option<u64>,
    reply: Option<Value>,
}

impl Manager {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            slot: Mutex::default(),
            turn: tokio::sync::Mutex::default(),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Para lo que haya en marcha y suelta la selección, que cierra su conexión.
    pub(crate) fn cancel(&self) {
        let mut slot = self.slot();
        slot.selected = None;
        if let Some((_, stop)) = slot.running.take() {
            let _ = stop.send(());
        }
    }

    pub(crate) async fn run(&self, request: Request) -> Result<Reply, Failure> {
        match request {
            Request::Cancel => {
                self.cancel();
                Ok(Reply::Cancelled)
            }
            Request::List | Request::Unlink { .. } => {
                let (_keep, mut stop) = oneshot::channel();
                let work = async {
                    let mut session = Session::open(&self.socket, MANAGER_CAPABILITY).await?;
                    session.ask(&request, &mut stop, SHORT).await
                };
                work.await
            }
            Request::Select { .. } | Request::Link { .. } => self.interactive(&request).await,
        }
    }

    async fn interactive(&self, request: &Request) -> Result<Reply, Failure> {
        let (ticket, mut stop, kept) = {
            let mut slot = self.slot();
            if slot.running.is_some() {
                return Err(Failure::Busy);
            }
            let kept = slot.selected.take();
            let kept = match (request, kept) {
                // El daemon solo admite el vínculo en la conexión que hizo el listado.
                (Request::Link { .. }, None) => return Ok(Reply::InvalidSelection),
                (Request::Link { .. }, kept) => kept,
                _ => None,
            };
            slot.next += 1;
            let ticket = slot.next;
            let (tx, rx) = oneshot::channel();
            slot.running = Some((ticket, tx));
            (ticket, rx, kept)
        };
        let result = async {
            let _turn = tokio::select! {
                turn = self.turn.lock() => turn,
                _ = &mut stop => return Ok((Reply::Cancelled, None)),
            };
            let mut session = match kept {
                Some(session) => session,
                None => tokio::select! {
                    session = Session::open(&self.socket, MANAGER_CAPABILITY) => session?,
                    _ = &mut stop => return Ok((Reply::Cancelled, None)),
                },
            };
            let reply = session.ask(request, &mut stop, LISTING).await?;
            Ok((reply, Some(session)))
        }
        .await;
        let mut slot = self.slot();
        // Si ya no es la operación en marcha, se canceló justo al terminar.
        let current = slot.running.as_ref().is_some_and(|(id, _)| *id == ticket);
        if current {
            slot.running = None;
        }
        let (reply, session) = result?;
        if matches!(reply, Reply::Choices { .. }) {
            if !current {
                return Ok(Reply::Cancelled);
            }
            slot.selected = session;
        }
        Ok(reply)
    }
}

impl Session {
    /// Conexión propia con el daemon, si anuncia `capability` a esta aplicación.
    pub(crate) async fn open(socket: &Path, capability: &str) -> Result<Self, Failure> {
        let hello = async {
            let stream = Stream::connect(socket)
                .await
                .map_err(|_| Failure::Offline)?;
            let (reader, writer) = stream.into_split();
            let mut session = Self {
                reader: BufReader::new(reader),
                writer,
                next: 1,
            };
            session
                .send(
                    1,
                    &json!({
                        "type": "hello",
                        "protocol_version": omabot_proto::version::CLIENT_PROTOCOL_VERSION,
                        "client": "omabot-desktop",
                        "client_version": env!("CARGO_PKG_VERSION"),
                    }),
                )
                .await
                .map_err(|()| Failure::Offline)?;
            let reply = answer(&mut session.reader, 1)
                .await
                .ok_or(Failure::Offline)?;
            let offered = reply["capabilities"]
                .as_array()
                .is_some_and(|all| all.iter().any(|c| c == capability));
            offered.then_some(session).ok_or(Failure::Unsupported)
        };
        tokio::time::timeout(SHORT, hello)
            .await
            .unwrap_or(Err(Failure::Offline))
    }

    /// Una petición suelta de otro canal privado y su respuesta. `None` si se pierde.
    #[cfg(target_os = "linux")]
    pub(crate) async fn exchange(
        &mut self,
        req: &impl Serialize,
        limit: Duration,
    ) -> Option<Value> {
        self.next += 1;
        let id = self.next;
        self.send(id, req).await.ok()?;
        tokio::time::timeout(limit, answer(&mut self.reader, id))
            .await
            .ok()?
    }

    async fn send(&mut self, id: u64, req: &impl Serialize) -> Result<(), ()> {
        write(&mut self.writer, id, req).await
    }

    /// Una pregunta suelta. `None`: se envió y no hay respuesta.
    pub(crate) async fn once(mut self, req: &impl Serialize, limit: Duration) -> Option<Value> {
        self.next += 1;
        let id = self.next;
        tokio::time::timeout(limit, async {
            self.send(id, req).await.ok()?;
            answer(&mut self.reader, id).await
        })
        .await
        .ok()?
    }

    /// Pregunta y espera. Al pararla, avisa al daemon y espera un poco a la respuesta de la propia
    /// operación: si el vínculo ya estaba escrito, quien llama se entera y puede quitarlo.
    async fn ask(
        &mut self,
        request: &Request,
        stop: &mut oneshot::Receiver<()>,
        limit: Duration,
    ) -> Result<Reply, Failure> {
        self.next += 1;
        let id = self.next;
        let writes = matches!(request, Request::Link { .. } | Request::Unlink { .. });
        // Un listado perdido no deja nada; de una escritura perdida no se sabe.
        let lost = |other| if writes { Failure::Unknown } else { other };
        self.send(id, request)
            .await
            .map_err(|()| lost(Failure::Offline))?;
        let Self {
            reader,
            writer,
            next,
        } = self;
        let reply = answer(reader, id);
        tokio::pin!(reply);
        let reply = tokio::select! {
            reply = &mut reply => reply.ok_or(lost(Failure::Offline))?,
            _ = stop => {
                *next += 1;
                let settled = async {
                    write(writer, *next, &Request::Cancel).await.ok()?;
                    reply.await
                };
                match tokio::time::timeout(CANCEL, settled).await {
                    Ok(Some(reply)) => reply,
                    _ if writes => return Err(Failure::Unknown),
                    _ => return Ok(Reply::Cancelled),
                }
            }
            // Solo el daemon puede confirmar que venció el plazo del gestor.
            () = tokio::time::sleep(limit) => return Err(lost(Failure::Offline)),
        };
        // Un error del protocolo trae `type`, no `state`. Su texto no sale de aquí.
        match reply["state"].as_str() {
            None => Err(Failure::Unsupported),
            Some("busy") => Err(Failure::Busy),
            Some("not_installed") => Err(Failure::NotInstalled),
            // Un estado de un daemon más nuevo no rompe la vista.
            Some(_) => Ok(serde_json::from_value(reply).unwrap_or(Reply::Unavailable)),
        }
    }
}

async fn write(writer: &mut Writer, id: u64, req: &impl Serialize) -> Result<(), ()> {
    let line = format!("{}\n", json!({"id": id, "req": req}));
    writer.write_all(line.as_bytes()).await.map_err(drop)
}

/// La respuesta a `id`, o `None` si se cierra la conexión o llega algo que no es el protocolo.
async fn answer(reader: &mut Reader, id: u64) -> Option<Value> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        (&mut *reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut buf)
            .await
            .ok()?;
        if buf.last() != Some(&b'\n') {
            return None;
        }
        let line: Line = serde_json::from_slice(&buf).ok()?;
        if line.id == Some(id) && line.reply.is_some() {
            return line.reply;
        }
    }
}

/// Solo la ventana principal. Los errores no llevan el contenido de la petición.
#[tauri::command]
pub(crate) async fn password_manager(
    window: tauri::WebviewWindow,
    manager: tauri::State<'_, Manager>,
    req: Request,
) -> Result<Reply, Failure> {
    from_window(window.label(), &manager, req).await
}

async fn from_window(label: &str, manager: &Manager, req: Request) -> Result<Reply, Failure> {
    if label != crate::quick::MAIN {
        return Err(Failure::Unsupported);
    }
    manager.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_transport::{Listener, LocalListener};
    use std::sync::Arc;

    const CHOICES: &str = r#"{"state":"choices","skipped":0,"items":[]}"#;
    const LINKED: &str = r#"{"state":"linked","link":{"id":"L","site":"portal.example","alias":"Casa","created_at_ms":42}}"#;

    struct Peer {
        reader: Reader,
        writer: Writer,
    }

    impl Peer {
        async fn accept(listener: &Listener, capability: &str) -> Self {
            let (reader, writer) = listener.accept().await.unwrap().into_split();
            let mut peer = Self {
                reader: BufReader::new(reader),
                writer,
            };
            let (id, req) = peer.next().await.unwrap();
            assert_eq!(req["client"], "omabot-desktop");
            peer.reply(
                id,
                &format!(r#"{{"type":"hello","capabilities":["{capability}"]}}"#),
            )
            .await;
            peer
        }
        async fn next(&mut self) -> Option<(u64, Value)> {
            let mut line = String::new();
            self.reader.read_line(&mut line).await.ok()?;
            let value: Value = serde_json::from_str(&line).ok()?;
            Some((value["id"].as_u64()?, value["req"].clone()))
        }
        async fn reply(&mut self, id: u64, reply: &str) {
            let line = format!("{{\"kind\":\"reply\",\"id\":{id},\"reply\":{reply}}}\n");
            self.writer.write_all(line.as_bytes()).await.unwrap();
        }
    }

    fn setup() -> (tempfile::TempDir, Listener, Arc<Manager>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        let listener = Listener::bind(&path).unwrap();
        (dir, listener, Arc::new(Manager::new(path)))
    }
    fn select() -> Request {
        Request::Select {
            site: "portal.example".into(),
        }
    }
    fn link() -> Request {
        Request::Link {
            choice: "c".into(),
            alias: "Casa".into(),
        }
    }
    fn start(
        manager: &Arc<Manager>,
        req: Request,
    ) -> tokio::task::JoinHandle<Result<Reply, Failure>> {
        let manager = manager.clone();
        tokio::spawn(async move { manager.run(req).await })
    }

    #[tokio::test]
    async fn link_goes_through_the_connection_that_listed_and_only_once() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, req) = peer.next().await.unwrap();
        assert_eq!(
            req,
            json!({"type":"manager_select","site":"portal.example"})
        );
        // Un evento y una respuesta ajena no confunden al lector.
        peer.writer
            .write_all(b"{\"kind\":\"event\",\"event\":{}}\n")
            .await
            .unwrap();
        peer.reply(99, LINKED).await;
        peer.reply(id, CHOICES).await;
        assert!(matches!(task.await.unwrap(), Ok(Reply::Choices { .. })));

        let task = start(&manager, link());
        let (id, req) = peer.next().await.unwrap();
        assert_eq!(
            req,
            json!({"type":"manager_link","choice":"c","alias":"Casa"})
        );
        peer.reply(id, LINKED).await;
        assert!(matches!(task.await.unwrap(), Ok(Reply::Linked { .. })));
        assert!(
            peer.next().await.is_none(),
            "al terminar se cierra la conexión"
        );
        assert!(matches!(
            manager.run(link()).await,
            Ok(Reply::InvalidSelection)
        ));
    }

    #[tokio::test]
    async fn cancelling_a_listing_tells_the_daemon_and_closes() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        assert_eq!(manager.run(select()).await.unwrap_err(), Failure::Busy);
        assert!(matches!(
            manager.run(Request::Cancel).await,
            Ok(Reply::Cancelled)
        ));
        assert_eq!(
            peer.next().await.unwrap().1,
            json!({"type":"manager_cancel"})
        );
        peer.reply(id, r#"{"state":"cancelled"}"#).await;
        assert!(matches!(task.await.unwrap(), Ok(Reply::Cancelled)));
        assert!(peer.next().await.is_none());
        assert!(matches!(
            manager.run(link()).await,
            Ok(Reply::InvalidSelection)
        ));
    }

    #[tokio::test]
    async fn cancelling_after_the_write_reports_what_was_written() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        peer.reply(id, CHOICES).await;
        task.await.unwrap().unwrap();
        let task = start(&manager, link());
        let (id, _) = peer.next().await.unwrap();
        manager.cancel();
        peer.reply(id, LINKED).await;
        assert!(matches!(task.await.unwrap(), Ok(Reply::Linked { .. })));
    }

    #[tokio::test]
    async fn closing_the_view_drops_a_waiting_selection() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        peer.reply(id, CHOICES).await;
        task.await.unwrap().unwrap();
        manager.cancel();
        assert!(peer.next().await.is_none());
    }

    #[tokio::test]
    async fn newer_states_are_understood_and_unknown_ones_are_unavailable() {
        let (_dir, listener, manager) = setup();
        for (state, expected) in [
            ("busy", Some(Failure::Busy)),
            ("not_installed", Some(Failure::NotInstalled)),
            ("estado_futuro", None),
        ] {
            let task = start(&manager, select());
            let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
            let (id, _) = peer.next().await.unwrap();
            peer.reply(id, &format!(r#"{{"state":"{state}"}}"#)).await;
            match (task.await.unwrap(), expected) {
                (Err(failure), Some(expected)) => assert_eq!(failure, expected),
                (Ok(Reply::Unavailable), None) => {}
                other => panic!("{state}: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn searching_right_after_cancelling_waits_for_the_daemon_to_let_go() {
        let (_dir, listener, manager) = setup();
        let first = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        manager.cancel();
        let second = start(&manager, select());
        assert_eq!(
            peer.next().await.unwrap().1,
            json!({"type":"manager_cancel"})
        );
        let early = tokio::time::timeout(Duration::from_millis(50), listener.accept()).await;
        assert!(early.is_err(), "no se conecta hasta que acaba la anterior");
        peer.reply(id, r#"{"state":"cancelled"}"#).await;
        assert!(matches!(first.await.unwrap(), Ok(Reply::Cancelled)));
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        peer.reply(id, CHOICES).await;
        assert!(matches!(second.await.unwrap(), Ok(Reply::Choices { .. })));
    }

    #[tokio::test]
    async fn failures_are_closed_reasons_without_daemon_text() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, Request::List);
        let _peer = Peer::accept(&listener, "otra").await;
        assert_eq!(task.await.unwrap().unwrap_err(), Failure::Unsupported);

        let task = start(&manager, Request::List);
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        peer.reply(
            id,
            r#"{"type":"error","code":"forbidden","message":"texto ajeno"}"#,
        )
        .await;
        assert_eq!(task.await.unwrap().unwrap_err(), Failure::Unsupported);

        // Se envió la baja y se cortó: no se sabe si se hizo.
        let task = start(&manager, Request::Unlink { id: "L".into() });
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        peer.next().await.unwrap();
        drop(peer);
        assert_eq!(task.await.unwrap().unwrap_err(), Failure::Unknown);

        drop(listener);
        let gone = Manager::new("/nonexistent/s".into());
        assert_eq!(gone.run(Request::List).await.unwrap_err(), Failure::Offline);
    }

    #[tokio::test]
    async fn link_failures_keep_the_daemon_state() {
        let (_dir, listener, manager) = setup();
        for state in [
            "revalidation_failed",
            "timeout",
            "save_failed",
            "write_unknown",
            "unavailable",
        ] {
            let task = start(&manager, select());
            let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
            let (id, _) = peer.next().await.unwrap();
            peer.reply(id, CHOICES).await;
            task.await.unwrap().unwrap();
            let task = start(&manager, link());
            let (id, _) = peer.next().await.unwrap();
            peer.reply(id, &json!({"state": state}).to_string()).await;
            assert_eq!(json!(task.await.unwrap().unwrap())["state"], state);
        }
    }

    #[tokio::test]
    async fn lost_link_response_is_uncertain() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        peer.reply(id, CHOICES).await;
        task.await.unwrap().unwrap();
        let task = start(&manager, link());
        peer.next().await.unwrap();
        drop(peer);
        assert_eq!(task.await.unwrap().unwrap_err(), Failure::Unknown);
    }

    #[tokio::test]
    async fn the_quick_chat_window_cannot_use_the_bridge_nor_cancel_the_main_one() {
        let (_dir, listener, manager) = setup();
        let task = start(&manager, select());
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        for req in [
            Request::List,
            select(),
            link(),
            Request::Unlink { id: "L".into() },
            Request::Cancel,
        ] {
            let reply = from_window(crate::quick::LABEL, &manager, req).await;
            assert_eq!(reply.unwrap_err(), Failure::Unsupported);
        }
        let opened = tokio::time::timeout(Duration::from_millis(50), listener.accept()).await;
        assert!(opened.is_err(), "ni siquiera se conecta");
        peer.reply(id, CHOICES).await;
        assert!(matches!(task.await.unwrap(), Ok(Reply::Choices { .. })));

        let main = manager.clone();
        let task =
            tokio::spawn(
                async move { from_window(crate::quick::MAIN, &main, Request::List).await },
            );
        let mut peer = Peer::accept(&listener, MANAGER_CAPABILITY).await;
        let (id, _) = peer.next().await.unwrap();
        peer.reply(id, r#"{"state":"links","links":[]}"#).await;
        assert!(matches!(task.await.unwrap(), Ok(Reply::Links { .. })));
    }

    #[test]
    fn the_page_can_only_ask_for_the_five_operations() {
        for bad in [
            json!({"type":"manager_read","id":"x"}),
            json!({"type":"manager_select","site":"portal.example","extra":1}),
            json!({"type":"status"}),
        ] {
            assert!(serde_json::from_value::<Request>(bad).is_err());
        }
        // Serde deja pasar campos de más en las operaciones sin datos, pero no viajan.
        let list: Request =
            serde_json::from_value(json!({"type":"manager_list","extra":1})).unwrap();
        assert_eq!(json!(list), json!({"type":"manager_list"}));
    }
}
