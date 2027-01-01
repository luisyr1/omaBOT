//! Encender, ver y apagar el modo Autónomo de un bot (#1765, ADR 0010): cada petición, por una
//! conexión propia al daemon. La contraseña la pide el sistema; por aquí no pasa.

use std::path::PathBuf;
use std::time::Duration;

use omabot_proto::autonomy::{
    AUTONOMY_CAPABILITY, AutonomyReply as Reply, AutonomyRequest as Request,
};

use crate::manager::{Failure, Session};

pub(crate) struct Autonomy(PathBuf);

/// Lo que se espera a cada respuesta, por encima de lo que se toma el daemon.
fn limit(request: &Request) -> Duration {
    Duration::from_secs(match request {
        // La comprobación del encierro y dos minutos para escribir la contraseña.
        Request::SetAutonomy { on: true, .. } => 200,
        _ => 15,
    })
}

impl Autonomy {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self(socket)
    }

    async fn run(&self, request: &Request) -> Result<Reply, Failure> {
        let session = Session::open(&self.0, AUTONOMY_CAPABILITY).await?;
        let reply = session
            .once(request, limit(request))
            .await
            .ok_or(Failure::Unknown)?;
        // Un error del protocolo, o un estado de un daemon más nuevo: no se inventa si está puesto.
        serde_json::from_value(reply).map_err(|_| Failure::Unknown)
    }
}

/// Solo la ventana principal.
#[tauri::command]
pub(crate) async fn bot_autonomy(
    window: tauri::WebviewWindow,
    autonomy: tauri::State<'_, Autonomy>,
    req: Request,
) -> Result<Reply, Failure> {
    from_window(window.label(), &autonomy, req).await
}

async fn from_window(label: &str, autonomy: &Autonomy, req: Request) -> Result<Reply, Failure> {
    if label != crate::quick::MAIN {
        return Err(Failure::Unsupported);
    }
    autonomy.run(&req).await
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
    async fn it_asks_the_daemon_and_never_guesses_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        let listener = Listener::bind(&path).unwrap();
        let autonomy = Autonomy::new(path);
        let bot = "01a2cc49-fa35-70ea-be97-fb4b8aad1598";
        let request = |kind: &str| -> Request {
            let mut value = json!({"type": kind, "bot_id": bot});
            if kind == "set_autonomy" {
                value["on"] = true.into();
                value["pass"] = "visto".into();
            }
            serde_json::from_value(value).unwrap()
        };
        let on = request("set_autonomy");
        assert_eq!(limit(&on), Duration::from_secs(200));
        let (reply, asked) = tokio::join!(
            autonomy.run(&on),
            answer(
                &listener,
                AUTONOMY_CAPABILITY,
                Some(json!({"state":"on","until_ms":5}))
            )
        );
        assert_eq!(reply, Ok(Reply::On { until_ms: 5 }));
        assert_eq!(
            asked.unwrap(),
            json!({"type":"set_autonomy","bot_id":bot,"on":true,"pass":"visto"})
        );
        let get = request("get_autonomy");
        for (capability, reply, expected) in [
            // Un daemon que no lo tiene, uno que se corta, un error y un estado del futuro.
            ("otra", None, Failure::Unsupported),
            (AUTONOMY_CAPABILITY, None, Failure::Unknown),
            (
                AUTONOMY_CAPABILITY,
                Some(json!({"type":"error","code":"forbidden","message":"x"})),
                Failure::Unknown,
            ),
            (
                AUTONOMY_CAPABILITY,
                Some(json!({"state":"a_medias"})),
                Failure::Unknown,
            ),
        ] {
            let (got, _) = tokio::join!(autonomy.run(&get), answer(&listener, capability, reply));
            assert_eq!(got.unwrap_err(), expected);
        }
        let other = from_window("rapido", &autonomy, request("get_autonomy")).await;
        assert_eq!(other.unwrap_err(), Failure::Unsupported);
        drop(listener);
        assert_eq!(autonomy.run(&get).await.unwrap_err(), Failure::Offline);
    }
}
