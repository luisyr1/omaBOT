//! Conexiones abiertas y el cliente que se presentó en cada una (#187).
//!
//! El servidor da de alta cada conexión al aceptarla ([`Hub::connect_client`]), apunta el nombre
//! y la versión que trae su `hello` ([`Hub::identify_client`]) y la da de baja al cerrarse (al
//! soltar el [`ClientGuard`]). `list_clients` las devuelve por orden de llegada. Solo en
//! memoria: es para depurar qué hay conectado (app, widget, CLI, móvil…).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use omabot_proto::{BotId, ClientInfo, ErrorCode, MAX_CLIENT_FIELD_CHARS, Reply, now_ms};

use crate::peer_process::{Capture, Denial, PeerProcess, ProcessReader, View, deadline};

use super::{Hub, lock};

/// Registro de conexiones del daemon.
#[derive(Default)]
pub(crate) struct Clients {
    next: AtomicU64,
    open: std::sync::Mutex<BTreeMap<u64, ClientRecord>>,
}

struct ClientRecord {
    info: ClientInfo,
    process: Capture,
}

impl ClientRecord {
    fn set_process(&mut self, process: Capture) {
        if let Capture::Ready(process) = &process {
            self.info.process_start_ticks = Some(process.image.start_ticks);
            self.info.process_executable = Some(clean(&process.image.exe.to_string_lossy()));
        }
        self.process = process;
    }
}

/// Da de baja la conexión al soltarse.
pub(crate) struct ClientGuard {
    hub: Arc<Hub>,
    pub(crate) conn_id: u64,
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        lock(&self.hub.clients.open).remove(&self.conn_id);
    }
}

/// Nombre o versión de un cliente tal como se guarda: sin caracteres de control, sin espacios en
/// los bordes y como mucho [`MAX_CLIENT_FIELD_CHARS`] caracteres.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_CLIENT_FIELD_CHARS)
        .collect()
}

impl Hub {
    /// La misma guarda de proceso que limita las acciones locales a `omabot-desktop`.
    /// Los binarios escribibles se admiten para instalaciones de usuario; el resto de
    /// denegaciones del ADR 0007 se mantiene.
    fn is_desktop_process(&self, conn_id: u64, reader: &impl ProcessReader) -> bool {
        let expected = std::env::current_exe()
            .ok()
            .map(|path| path.with_file_name("omabot-desktop"));
        let Some(process) = self.client_process(conn_id).ok() else {
            return false;
        };
        if Some(&process.image.exe) != expected.as_ref() {
            return false;
        }
        match process.verify(reader) {
            Ok(()) | Err(Denial::WritableExecutable) => true,
            Err(_) => false,
        }
    }

    /// Cancela una tarea sin bot solo desde la app de escritorio presentada y ligada a su proceso.
    pub(crate) fn cancel_unassigned_task_from(
        &self,
        conn_id: u64,
        task_id: omabot_proto::TaskId,
        reader: &impl ProcessReader,
    ) -> Reply {
        let forbidden = |message: &str| Reply::Error {
            code: ErrorCode::Forbidden,
            message: message.into(),
            keyring_status: None,
        };
        match self.client_info(conn_id) {
            Some(c) if c.client == super::merge::MCP_CLIENT => {
                return forbidden("el puente MCP no puede cancelar tareas desde la interfaz");
            }
            Some(c) if c.client == "omabot-desktop" => {}
            _ => return forbidden("cancelar tareas requiere la app de escritorio presentada"),
        }
        if !self.is_desktop_process(conn_id, reader) {
            return forbidden("solo la app de escritorio puede cancelar tareas");
        }
        self.cancel_unassigned_task(task_id)
            .map(|task| Reply::Task { task })
            .unwrap_or_else(|(code, message)| Reply::Error {
                code,
                message: self.redact(&message),
                keyring_status: None,
            })
    }

    /// Asigna una tarea pendiente con la misma guarda de proceso que la cancelación local.
    pub(crate) fn assign_unassigned_task_from(
        &self,
        conn_id: u64,
        task_id: omabot_proto::TaskId,
        bot_id: BotId,
        expected_updated_at_ms: i64,
        reader: &impl ProcessReader,
    ) -> Reply {
        let forbidden = |message: &str| Reply::Error {
            code: ErrorCode::Forbidden,
            message: message.into(),
            keyring_status: None,
        };
        match self.client_info(conn_id) {
            Some(c) if c.client == super::merge::MCP_CLIENT => {
                return forbidden("el puente MCP no puede asignar tareas desde la interfaz");
            }
            Some(c) if c.client == "omabot-desktop" => {}
            _ => return forbidden("asignar tareas requiere la app de escritorio presentada"),
        }
        if !self.is_desktop_process(conn_id, reader) {
            return forbidden("solo la app de escritorio puede asignar tareas");
        }
        self.assign_unassigned_task(task_id, bot_id, expected_updated_at_ms)
            .map(|task| Reply::Task { task })
            .unwrap_or_else(|(code, message)| Reply::Error {
                code,
                message: self.redact(&message),
                keyring_status: None,
            })
    }

    /// Igual que al quitar una tarjeta, exige un cliente presentado y ligado a su proceso.
    pub(crate) fn dismiss_onboarding_from(
        &self,
        conn_id: u64,
        bot_id: BotId,
        reader: &impl ProcessReader,
    ) -> Reply {
        let forbidden = |message: &str| Reply::Error {
            code: ErrorCode::Forbidden,
            message: message.into(),
            keyring_status: None,
        };
        match self.client_info(conn_id) {
            Some(c) if c.client == super::merge::MCP_CLIENT => {
                return forbidden("el puente MCP no puede cerrar la guía");
            }
            Some(c) if !c.client.is_empty() => {}
            _ => return forbidden("dismiss_onboarding necesita un cliente presentado con hello"),
        }
        let checked = self
            .client_process(conn_id)
            .and_then(|process| process.verify(reader));
        if let Err(reason) = checked
            && reason != Denial::WritableExecutable
        {
            return forbidden(reason.message());
        }
        match self.dbx(|s| s.dismiss_onboarding(bot_id)) {
            Ok(()) => Reply::Done,
            Err((code, message)) => Reply::Error {
                code,
                message: self.redact(&message),
                keyring_status: None,
            },
        }
    }

    /// Da de alta una conexión nueva (aún sin presentarse).
    pub(crate) fn connect_client(
        self: &Arc<Self>,
        pid: Option<i32>,
        process: impl Into<Capture>,
    ) -> ClientGuard {
        let conn_id = self.clients.next.fetch_add(1, Ordering::Relaxed) + 1;
        let mut record = ClientRecord {
            info: ClientInfo {
                conn_id,
                client: String::new(),
                client_version: None,
                pid,
                process_start_ticks: None,
                process_executable: None,
                connected_at_ms: now_ms(),
            },
            process: Capture::Failed(Denial::Unreadable),
        };
        record.set_process(process.into());
        lock(&self.clients.open).insert(conn_id, record);
        ClientGuard {
            hub: self.clone(),
            conn_id,
        }
    }

    /// Apunta el cliente y la versión del `hello` de la conexión `conn_id`.
    pub(crate) fn identify_client(&self, conn_id: u64, client: &str, version: Option<&str>) {
        if let Some(record) = lock(&self.clients.open).get_mut(&conn_id) {
            let info = &mut record.info;
            info.client = clean(client);
            info.client_version = version.map(clean).filter(|v| !v.is_empty());
        }
    }

    /// Cliente de la conexión `conn_id`, si sigue abierta.
    pub(crate) fn client_info(&self, conn_id: u64) -> Option<ClientInfo> {
        lock(&self.clients.open)
            .get(&conn_id)
            .map(|r| r.info.clone())
    }

    /// Proceso atado a la conexión. Mientras no se sepa cuál es, no hay ninguno.
    pub(crate) fn client_process(&self, conn_id: u64) -> Result<PeerProcess, Denial> {
        match lock(&self.clients.open).get(&conn_id).map(|r| &r.process) {
            Some(Capture::Ready(process)) => Ok(process.clone()),
            Some(Capture::Failed(reason)) => Err(*reason),
            Some(Capture::Pending(_)) | None => Err(Denial::Unreadable),
        }
    }

    /// Lo que se ve ahora del proceso de la conexión, para comprobarlo al servir una petición.
    /// Antes espera a que termine de identificarse, si se preguntó al aceptarla. Solo hace
    /// esperar a esa conexión, con un único plazo para las dos preguntas.
    pub(crate) async fn observe_client<'a, R: ProcessReader>(
        &self,
        conn_id: u64,
        direct: &'a R,
    ) -> View<'a, R> {
        let until = deadline();
        let pending = match lock(&self.clients.open).get_mut(&conn_id) {
            Some(record) if matches!(record.process, Capture::Pending(_)) => {
                std::mem::replace(&mut record.process, Capture::Failed(Denial::Unattested))
            }
            _ => Capture::Failed(Denial::Unattested),
        };
        if let Capture::Pending(pending) = pending {
            let settled = pending.settle(until).await;
            if let Some(record) = lock(&self.clients.open).get_mut(&conn_id) {
                record.set_process(settled);
            }
        }
        View::of(self.client_process(conn_id).ok(), direct, until).await
    }

    /// Conexiones abiertas, por orden de llegada.
    pub(crate) fn list_clients(&self) -> Vec<ClientInfo> {
        lock(&self.clients.open)
            .values()
            .map(|r| r.info.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_presented_person_client_can_cancel_an_unassigned_task() {
        use crate::peer_process::fixture::FakeProcess;
        use omabot_proto::{Task, TaskId, TaskState};
        let hub = Hub::for_tests();
        let make_task = |title: &str| {
            hub.create_task(Task {
                id: TaskId::nil(),
                title: title.into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap()
        };
        let person_task = make_task("Tarea de la persona");
        let mcp_task = make_task("Tarea para proteger");
        let mut reader = FakeProcess::app();
        let expected_exe = std::env::current_exe()
            .unwrap()
            .with_file_name("omabot-desktop");
        reader.image.as_mut().unwrap().exe = expected_exe.clone();
        let person = hub.connect_client(Some(41), PeerProcess::capture_fake(41, &reader));
        hub.identify_client(person.conn_id, "omabot-desktop", None);
        assert!(matches!(
            hub.cancel_unassigned_task_from(person.conn_id, person_task.id, &reader),
            Reply::Task { task } if task.state == TaskState::Cancelled
        ));

        let mcp = hub.connect_client(Some(42), PeerProcess::capture_fake(42, &reader));
        hub.identify_client(mcp.conn_id, super::super::merge::MCP_CLIENT, None);
        assert!(matches!(
            hub.cancel_unassigned_task_from(mcp.conn_id, mcp_task.id, &reader),
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        assert_eq!(
            hub.get_task_for_tool(mcp_task.id).unwrap().state,
            TaskState::Pending
        );

        let mut impostor_reader = FakeProcess::app();
        let image = impostor_reader.image.as_mut().unwrap();
        image.exe = "/usr/bin/python3".into();
        (image.device, image.inode) = (7, 8);
        let impersonated =
            hub.connect_client(Some(43), PeerProcess::capture_fake(43, &impostor_reader));
        hub.identify_client(impersonated.conn_id, "omabot-desktop", None);
        let spoof_task = make_task("Tarea protegida de otro proceso");
        assert!(matches!(
            hub.cancel_unassigned_task_from(impersonated.conn_id, spoof_task.id, &impostor_reader),
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        assert_eq!(
            hub.get_task_for_tool(spoof_task.id).unwrap().state,
            TaskState::Pending
        );
    }

    #[test]
    fn only_the_verified_desktop_can_assign_a_pending_task() {
        use crate::peer_process::fixture::FakeProcess;
        use omabot_proto::{CAP_DEV, Reply, Task, TaskId, TaskState};
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Desarrollador", &[CAP_DEV]);
        let task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea para asignar".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
        let expected = task.updated_at_ms;
        let mut reader = FakeProcess::app();
        let expected_exe = std::env::current_exe()
            .unwrap()
            .with_file_name("omabot-desktop");
        reader.image.as_mut().unwrap().exe = expected_exe.clone();
        let person = hub.connect_client(Some(41), PeerProcess::capture_fake(41, &reader));
        hub.identify_client(person.conn_id, "omabot-desktop", None);
        assert!(matches!(
            hub.assign_unassigned_task_from(person.conn_id, task.id, bot.id, expected, &reader),
            Reply::Task { task } if task.state == TaskState::Assigned && task.assigned_bot_id == Some(bot.id)
        ));

        let writable_bot = hub.test_bot("Desarrollador alternativo", &[CAP_DEV]);
        let writable_task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea con ejecutable escribible".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
        let mut writable_reader = FakeProcess::app();
        writable_reader.image.as_mut().unwrap().exe = expected_exe;
        writable_reader.writable = true;
        let writable_client =
            hub.connect_client(Some(44), PeerProcess::capture_fake(44, &writable_reader));
        hub.identify_client(writable_client.conn_id, "omabot-desktop", None);
        assert!(matches!(
            hub.assign_unassigned_task_from(
                writable_client.conn_id,
                writable_task.id,
                writable_bot.id,
                writable_task.updated_at_ms,
                &writable_reader
            ),
            Reply::Task { task } if task.state == TaskState::Assigned && task.assigned_bot_id == Some(writable_bot.id)
        ));

        let blocked_task = hub
            .create_task(Task {
                id: TaskId::nil(),
                title: "Tarea protegida".into(),
                description: None,
                state: TaskState::Pending,
                repo: None,
                issue_number: None,
                assigned_bot_id: None,
                worktree_path: None,
                branch: None,
                pr_number: None,
                head_sha: None,
                created_by_bot_id: None,
                created_at_ms: 0,
                updated_at_ms: 0,
                waiting_for_check: None,
                note: None,
            })
            .unwrap();
        let bot_client = hub.connect_client(Some(42), PeerProcess::capture_fake(42, &reader));
        hub.identify_client(bot_client.conn_id, "omabot-bot", None);
        assert!(matches!(
            hub.assign_unassigned_task_from(
                bot_client.conn_id,
                blocked_task.id,
                bot.id,
                blocked_task.updated_at_ms,
                &reader
            ),
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        let mcp = hub.connect_client(Some(42), PeerProcess::capture_fake(42, &reader));
        hub.identify_client(mcp.conn_id, super::super::merge::MCP_CLIENT, None);
        assert!(matches!(
            hub.assign_unassigned_task_from(
                mcp.conn_id,
                blocked_task.id,
                bot.id,
                blocked_task.updated_at_ms,
                &reader
            ),
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        assert_eq!(
            hub.get_task_for_tool(blocked_task.id).unwrap().state,
            TaskState::Pending
        );

        let mut impostor_reader = FakeProcess::app();
        let image = impostor_reader.image.as_mut().unwrap();
        image.exe = "/usr/bin/python3".into();
        (image.device, image.inode) = (7, 8);
        let impostor =
            hub.connect_client(Some(43), PeerProcess::capture_fake(43, &impostor_reader));
        hub.identify_client(impostor.conn_id, "omabot-desktop", None);
        assert!(matches!(
            hub.assign_unassigned_task_from(
                impostor.conn_id,
                blocked_task.id,
                bot.id,
                blocked_task.updated_at_ms,
                &impostor_reader
            ),
            Reply::Error {
                code: ErrorCode::Forbidden,
                ..
            }
        ));
        assert_eq!(
            hub.get_task_for_tool(blocked_task.id).unwrap().state,
            TaskState::Pending
        );
    }

    #[test]
    fn registers_identifies_and_forgets_connections() {
        let hub = Hub::for_tests();
        let reader = crate::peer_process::fixture::FakeProcess::app();
        let a = hub.connect_client(Some(41), PeerProcess::capture_fake(41, &reader));
        let b = hub.connect_client(None, None);
        assert!(b.conn_id > a.conn_id);
        hub.identify_client(a.conn_id, "  omabot-cli\n", Some("0.0.1"));
        hub.identify_client(b.conn_id, &"x".repeat(500), Some("  "));
        hub.identify_client(999, "fantasma", None);
        let list = hub.list_clients();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].client, "omabot-cli");
        assert_eq!(list[0].client_version.as_deref(), Some("0.0.1"));
        assert_eq!(list[0].pid, Some(41));
        assert_eq!(list[0].process_start_ticks, Some(123));
        assert_eq!(
            list[0].process_executable.as_deref(),
            Some("/prueba/omabot-desktop")
        );
        assert_eq!(list[1].process_executable, None);
        assert_eq!(list[1].client.chars().count(), MAX_CLIENT_FIELD_CHARS);
        assert_eq!(
            list[1].client_version, None,
            "versión en blanco: sin versión"
        );
        drop(a);
        let list = hub.list_clients();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].conn_id, b.conn_id);
    }

    /// La identidad y la comprobación de una petición comparten plazo.
    #[tokio::test(start_paused = true)]
    async fn both_questions_of_a_request_share_one_deadline() {
        use crate::peer_process::fixture::{FakeOutside, FakeProcess};
        use std::time::Duration;
        let hub = Hub::for_tests();
        let inside = FakeProcess {
            image: None,
            ..FakeProcess::app()
        };
        let outside = FakeOutside::new(FakeProcess::app());
        outside.hang();
        let capture = PeerProcess::capture_fake_outside(41, &inside, Some(outside.clone()));
        let conn = hub.connect_client(Some(41), capture);
        let started = tokio::time::Instant::now();
        let release = async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            outside.release();
            outside.hang();
        };
        let (seen, ()) = tokio::join!(hub.observe_client(conn.conn_id, &inside), release);
        assert_eq!(outside.asked(), 2);
        assert_eq!(started.elapsed().as_secs(), 4);
        let process = hub.client_process(conn.conn_id).unwrap();
        assert_eq!(process.verify(&seen), Err(Denial::Unattested));
    }

    #[test]
    fn executable_for_diagnostics_does_not_expose_controls_or_unbounded_text() {
        let hub = Hub::for_tests();
        let mut reader = crate::peer_process::fixture::FakeProcess::app();
        let raw = format!("/prueba/\n{}", "x".repeat(MAX_CLIENT_FIELD_CHARS));
        reader.image.as_mut().unwrap().exe = raw.clone().into();
        let guard = hub.connect_client(Some(41), PeerProcess::capture_fake(41, &reader));
        let list = hub.list_clients();
        let public = list[0].process_executable.as_deref().unwrap();
        assert!(!public.chars().any(char::is_control));
        assert_eq!(public.chars().count(), MAX_CLIENT_FIELD_CHARS);
        let process = hub.client_process(guard.conn_id).unwrap();
        assert_eq!(process.image.exe, std::path::PathBuf::from(raw));
        assert_eq!(process.verify(&reader), Ok(()));
    }
}
