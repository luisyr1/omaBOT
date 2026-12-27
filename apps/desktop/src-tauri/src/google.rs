//! Conectar Google y ver la agenda de hoy (#1654): cada petición, por una conexión propia al
//! daemon. Protocolo y límites en `docs/protocolo-google.md`. Aquí no se registra nada, y a la
//! página solo le llega un estado o un motivo cerrado ([`Failure`]).

use std::path::PathBuf;
use std::time::Duration;

use omabot_proto::google::{
    AGENDA_SECONDS, DISCONNECT_SECONDS, GOOGLE_CAPABILITY, GoogleProblem, GoogleReply as Reply,
    GoogleRequest as Request,
};

use crate::manager::{Failure, Session};

pub(crate) struct Google(PathBuf);

/// Lo que se espera a cada respuesta, por encima de lo que se toma el daemon.
fn limit(request: &Request) -> Duration {
    Duration::from_secs(match request {
        Request::Status | Request::Cancel | Request::Confirm { .. } => 15,
        Request::Wait => 40,
        // Puede incluir la contraseña del llavero.
        Request::Connect { .. } => 90,
        Request::Agenda => AGENDA_SECONDS + 15,
        Request::Disconnect => DISCONNECT_SECONDS + 15,
    })
}

impl Google {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self(socket)
    }

    pub(crate) async fn run(&self, request: &Request) -> Result<Reply, Failure> {
        let session = Session::open(&self.0, GOOGLE_CAPABILITY).await?;
        let reply = session
            .once(request, limit(request))
            .await
            .ok_or(Failure::Unknown)?;
        // Un error del protocolo trae `type`, no `state`. Su texto no sale de aquí.
        if reply["state"].as_str().is_none() {
            return Err(Failure::Unsupported);
        }
        // Un estado de un daemon más nuevo no rompe la vista.
        Ok(serde_json::from_value(reply).unwrap_or(Reply::Failed {
            problem: GoogleProblem::Unavailable,
            keyring: None,
        }))
    }
}

/// Solo la ventana principal. Los errores no llevan el contenido de la petición.
#[tauri::command]
pub(crate) async fn google_account(
    window: tauri::WebviewWindow,
    google: tauri::State<'_, Google>,
    req: Request,
) -> Result<Reply, Failure> {
    from_window(window.label(), &google, req).await
}

async fn from_window(label: &str, google: &Google, req: Request) -> Result<Reply, Failure> {
    if label != crate::quick::MAIN {
        return Err(Failure::Unsupported);
    }
    google.run(&req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_transport::{Listener, LocalListener, LocalStream};
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Contesta a una conexión: el saludo con `capability` y luego `reply`, o cierra.
    async fn answer(listener: &Listener, capability: &str, reply: Option<Value>) -> Option<Value> {
        let (reader, mut writer) = listener.accept().await.unwrap().into_split();
        let mut lines = BufReader::new(reader).lines();
        let mut next = async || -> Option<Value> {
            serde_json::from_str(&lines.next_line().await.ok()??).ok()
        };
        let hello = next().await?;
        assert_eq!(hello["req"]["client"], "omabot-desktop");
        let line = json!({"kind":"reply","id":hello["id"],"reply":{"type":"hello","capabilities":[capability]}});
        writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        let asked = next().await?;
        if let Some(reply) = reply {
            let line = json!({"kind":"reply","id":asked["id"],"reply":reply});
            writer
                .write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
        }
        Some(asked["req"].clone())
    }

    #[tokio::test]
    async fn each_request_uses_its_own_connection_and_failures_are_closed_reasons() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        let listener = Listener::bind(&path).unwrap();
        let google = Google::new(path);
        let connect: Request = serde_json::from_value(
            json!({"type":"google_connect","key":{"client_id":"a","client_secret":"b"}}),
        )
        .unwrap();
        let waiting =
            json!({"state":"waiting","auth_url":"https://ejemplo.test/","seconds_left":300});
        let (reply, asked) = tokio::join!(
            google.run(&connect),
            answer(&listener, GOOGLE_CAPABILITY, Some(waiting))
        );
        assert!(matches!(reply, Ok(Reply::Waiting { .. })));
        assert_eq!(
            asked.unwrap(),
            json!({"type":"google_connect","key":{"client_id":"a","client_secret":"b"}})
        );
        for (capability, reply, expected) in [
            ("otra", None, Failure::Unsupported),
            (GOOGLE_CAPABILITY, None, Failure::Unknown),
            (
                GOOGLE_CAPABILITY,
                Some(json!({"type":"error","code":"forbidden","message":"x"})),
                Failure::Unsupported,
            ),
        ] {
            let (got, _) = tokio::join!(
                google.run(&Request::Status),
                answer(&listener, capability, reply)
            );
            assert_eq!(got.unwrap_err(), expected);
        }
        let (got, _) = tokio::join!(
            google.run(&Request::Status),
            answer(
                &listener,
                GOOGLE_CAPABILITY,
                Some(json!({"state":"del_futuro"}))
            )
        );
        assert!(matches!(
            got,
            Ok(Reply::Failed {
                problem: GoogleProblem::Unavailable,
                ..
            })
        ));
        let other = from_window("rapido", &google, Request::Status).await;
        assert_eq!(other.unwrap_err(), Failure::Unsupported);
        drop(listener);
        assert_eq!(
            google.run(&Request::Status).await.unwrap_err(),
            Failure::Offline
        );
    }
}
