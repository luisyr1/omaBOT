//! Procesos que dejan los bots (#389): lista y parada.
//!
//! La etiqueta y el recorrido de `/proc` están en `crate::procs`. Aquí, qué sigue en marcha:
//! cada lanzamiento (turno, orden en segundo plano, setup, precomprobación) se apunta mientras
//! dura ([`Hub::track_process_run`]); un proceso cuya etiqueta apunta a algo que ya terminó es
//! un **resto** (`active: false`): un servidor de desarrollo, un watcher, un `cargo` colgado…

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use omabot_proto::{BotId, BotProcess, ProcessKind, StoppedProcess};

use super::{Failure, Hub, bad, lock};
use crate::procs::{self, ENV_PROCESS_TAG, STOP_GRACE, Tag};

/// Caracteres de la orden que se muestran.
const COMMAND_CHARS: usize = 300;

#[derive(Default)]
pub(crate) struct ProcsState {
    instance: OnceLock<String>,
    /// Lanzamientos en marcha (el `ref_id` de su etiqueta).
    running: Arc<Mutex<HashSet<String>>>,
}

/// Mientras vive, el lanzamiento cuenta como en marcha.
pub(crate) struct RunGuard {
    running: Arc<Mutex<HashSet<String>>>,
    id: String,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        lock(&self.running).remove(&self.id);
    }
}

impl Hub {
    /// Clave de esta instalación en las etiquetas.
    pub(crate) fn process_instance(&self) -> String {
        self.procs
            .instance
            .get_or_init(|| procs::instance_key(&self.config.data_dir))
            .clone()
    }

    /// Variable de entorno que etiqueta lo que se lanza por `bot` (ver `crate::procs`).
    pub(crate) fn process_tag(
        &self,
        bot: Option<BotId>,
        kind: ProcessKind,
        ref_id: &str,
    ) -> (String, String) {
        let tag = Tag {
            instance: self.process_instance(),
            bot,
            kind,
            ref_id: Some(ref_id.to_owned()),
        };
        (ENV_PROCESS_TAG.to_owned(), tag.value())
    }

    /// Apunta un lanzamiento en marcha hasta que se suelta el guardián.
    pub(crate) fn track_process_run(&self, ref_id: &str) -> RunGuard {
        lock(&self.procs.running).insert(ref_id.to_owned());
        RunGuard {
            running: self.procs.running.clone(),
            id: ref_id.to_owned(),
        }
    }

    /// Lo que llevan gastado los procesos del turno o la orden `ref_id` (#1649).
    pub(super) async fn process_activity(&self, ref_id: String) -> Option<procs::Activity> {
        let instance = self.process_instance();
        tokio::task::spawn_blocking(move || procs::activity(&instance, &ref_id))
            .await
            .ok()
    }

    /// `list_processes`: por bot y de los más antiguos a los más nuevos.
    pub(crate) async fn list_processes(&self) -> Vec<BotProcess> {
        let instance = self.process_instance();
        let found = tokio::task::spawn_blocking(move || procs::scan(&instance))
            .await
            .unwrap_or_default();
        let running = lock(&self.procs.running).clone();
        let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
        let tilde = |s: &str| match &home {
            Some(h) => omabot_proto::paths::tilde_home(s, h),
            None => s.to_owned(),
        };
        let mut out: Vec<BotProcess> = found
            .into_iter()
            .map(|f| {
                let active = f.tag.ref_id.as_ref().is_some_and(|r| running.contains(r));
                let command = tilde(&self.redact(&f.command));
                BotProcess {
                    pid: f.pid,
                    ppid: f.ppid,
                    pgid: f.pgid,
                    bot_id: f.tag.bot,
                    kind: f.tag.kind,
                    ref_id: f.tag.ref_id,
                    command: truncate(&command, COMMAND_CHARS),
                    cwd: f.cwd.map(|c| tilde(&c.to_string_lossy())),
                    started_at_ms: f.started_at_ms,
                    rss_bytes: f.rss_bytes,
                    active,
                }
            })
            .collect();
        out.sort_by_key(|p| (p.bot_id, p.started_at_ms, p.pid));
        out
    }

    /// `stop_processes`: los `pids` pedidos, los de `bot_id` o los restos (`leftovers`).
    pub(crate) async fn stop_processes(
        &self,
        pids: Vec<u32>,
        bot_id: Option<BotId>,
        leftovers: bool,
    ) -> Result<Vec<StoppedProcess>, Failure> {
        if pids.is_empty() && bot_id.is_none() && !leftovers {
            return Err(bad(
                "di qué parar: unos PID, un bot o los restos (los que ya no son de nada en marcha)",
            ));
        }
        let listed = self.list_processes().await;
        let mut chosen: Vec<u32> = listed
            .iter()
            .filter(|p| {
                if !pids.is_empty() {
                    return pids.contains(&p.pid);
                }
                bot_id.is_none_or(|b| p.bot_id == Some(b)) && (!leftovers || !p.active)
            })
            .map(|p| p.pid)
            .collect();
        // Un PID pedido que no está en la lista también sale en el resultado (con su error).
        for pid in &pids {
            if !chosen.contains(pid) {
                chosen.push(*pid);
            }
        }
        let instance = self.process_instance();
        let stopped =
            tokio::task::spawn_blocking(move || procs::stop(&chosen, &instance, STOP_GRACE))
                .await
                .map_err(|e| (omabot_proto::ErrorCode::Internal, e.to_string()))?;
        let n = stopped.iter().filter(|s| s.stopped).count();
        if n > 0 {
            tracing::info!(n, "procesos de los bots parados");
        }
        Ok(stopped)
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    fn spawn_tagged(hub: &Hub, bot: BotId, kind: ProcessKind, ref_id: &str) -> std::process::Child {
        let (k, v) = hub.process_tag(Some(bot), kind, ref_id);
        Command::new("sleep")
            .arg("30")
            .env(k, v)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    /// El motor de un turno recibe la etiqueta con el bot y la respuesta del turno.
    #[tokio::test]
    async fn turns_carry_the_tag() {
        use crate::hub::After;
        use omabot_proto::{Reply, Request};
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Dev", &[]);
        let (reply, after) = hub
            .handle(Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: bot.channel_id.unwrap().to_string(),
                text: "/env OMABOT_PROCESS_TAG".into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            })
            .await;
        let Reply::MessageAccepted { reply_id, .. } = reply else {
            panic!("{reply:?}")
        };
        let After::RunTurn(job) = after else {
            panic!("esperaba un turno")
        };
        hub.clone().run_turn(job).await;
        let text = hub.db(|s| s.get_message(reply_id)).unwrap().unwrap().text;
        let expected = format!("v1:{}:{}:turn:{reply_id}", hub.process_instance(), bot.id);
        assert!(text.contains(&expected), "{text}");
        // El turno ha terminado: ya no cuenta como en marcha.
        assert!(lock(&hub.procs.running).is_empty());
    }

    /// Solo se lanzan y se paran `sleep` del propio test, con la etiqueta de este hub.
    #[tokio::test]
    async fn lists_and_stops_leftovers_only() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Dev", &[]);
        let mut leftover = spawn_tagged(&hub, bot.id, ProcessKind::Turn, "turno-acabado");
        let running = hub.track_process_run("orden-viva");
        let mut live = spawn_tagged(&hub, bot.id, ProcessKind::Job, "orden-viva");

        let instance = hub.process_instance();
        crate::procs::wait_for_tagged_sleep(&mut leftover, &instance);
        crate::procs::wait_for_tagged_sleep(&mut live, &instance);
        let list = hub.list_processes().await;
        assert_eq!(list.len(), 2, "{list:?}");
        let by = |pid: u32| list.iter().find(|p| p.pid == pid).unwrap();
        assert!(!by(leftover.id()).active);
        assert!(by(live.id()).active);
        assert_eq!(by(live.id()).kind, ProcessKind::Job);
        assert_eq!(by(leftover.id()).bot_id, Some(bot.id));
        assert!(by(leftover.id()).command.starts_with("sleep 30"));

        assert!(hub.stop_processes(Vec::new(), None, false).await.is_err());
        // Solo los restos: el de la orden viva sigue.
        let stopped = hub.stop_processes(Vec::new(), None, true).await.unwrap();
        assert_eq!(stopped.len(), 1, "{stopped:?}");
        assert_eq!(stopped[0].pid, leftover.id());
        assert!(stopped[0].stopped);
        assert!(leftover.wait().is_ok());
        assert!(live.try_wait().unwrap().is_none());

        // Un PID ajeno no se toca.
        let stranger = std::process::id();
        let res = hub
            .stop_processes(vec![stranger], None, false)
            .await
            .unwrap();
        assert!(!res[0].stopped);

        // Al acabar la orden, su proceso pasa a resto; parar por bot lo para.
        drop(running);
        assert!(!hub.list_processes().await[0].active);
        let res = hub
            .stop_processes(Vec::new(), Some(bot.id), false)
            .await
            .unwrap();
        assert!(res.iter().all(|r| r.stopped), "{res:?}");
        assert!(live.wait().is_ok());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(hub.list_processes().await.is_empty());
    }
}
