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

use crate::peer_process::{Denial, PeerProcess, ProcessReader};

use super::{Hub, lock};

/// Registro de conexiones del daemon.
#[derive(Default)]
pub(crate) struct Clients {
    next: AtomicU64,
    open: std::sync::Mutex<BTreeMap<u64, ClientRecord>>,
}

struct ClientRecord {
    info: ClientInfo,
    process: Option<PeerProcess>,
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
            .ok_or(Denial::Unreadable)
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
        process: Option<PeerProcess>,
    ) -> ClientGuard {
        let conn_id = self.clients.next.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.clients.open).insert(
            conn_id,
            ClientRecord {
                info: ClientInfo {
                    conn_id,
                    client: String::new(),
                    client_version: None,
                    pid,
                    process_start_ticks: process.as_ref().map(|p| p.image.start_ticks),
                    process_executable: process
                        .as_ref()
                        .map(|p| clean(&p.image.exe.to_string_lossy())),
                    connected_at_ms: now_ms(),
                },
                process,
            },
        );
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

    pub(crate) fn client_process(&self, conn_id: u64) -> Option<PeerProcess> {
        lock(&self.clients.open).get(&conn_id)?.process.clone()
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
