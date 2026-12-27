//! Órdenes largas en segundo plano (#353): «avísame cuando acabe el build».
//!
//! Un bot con la capacidad `background` lanza una orden con `command_background`. El daemon la
//! corre como hijo suyo (así sabe su código de salida), con `bash -c`, en el worktree de su
//! tarea activa o en su directorio de trabajo, con el entorno mínimo de los setups de
//! worktree, en su propio grupo de procesos y con plazo: al agotarlo se mata el grupo. Antes
//! pasa por el suelo de seguridad (#58), como las precomprobaciones, y por las reglas de
//! permisos del bot como si fuera `Bash` de su motor, con el análisis endurecido de #341: sin
//! nadie a quien preguntar, solo se lanza lo que permite una regla `allow` (#69).
//!
//! Al terminar, manda el suceso `process_exited` con la clave `process_exited:<id>`: código
//! de salida, duración y el final de la salida (redactado) como **datos**. Lo recoge la
//! espera `once` que crea la herramienta (o una de `routine_wait` sobre esa orden) y despierta
//! al bot con origen `event`. Si el daemon se para, la orden muere con él y la espera vence a
//! su hora. El suceso no sale hasta que la espera está creada ([`JobArm`]), para que una orden
//! muy corta no se adelante.
//!
//! Los resultados se recuerdan un rato ([`FINISHED_TTL_MS`]) para que `routine_wait` sobre una
//! orden ya terminada responda al momento.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use omabot_proto::{
    Bot, BotId, ErrorCode, JobId, MAX_BACKGROUND_COMMAND_CHARS, MAX_BACKGROUND_JOBS_PER_BOT,
    ProcessKind, RoutineEvent, RoutineEventKind, now_ms,
};
use tokio::sync::oneshot;

use super::{Failure, Hub, bad, lock};
use crate::routines::run_precheck_command;

/// Cuánto se recuerda el resultado de una orden terminada.
const FINISHED_TTL_MS: i64 = 24 * 3600 * 1000;
/// Resultados recordados, como mucho.
const MAX_FINISHED: usize = 100;
/// Caracteres del final de la salida que recibe el bot.
const OUTPUT_TAIL: usize = 3000;

/// Una orden en marcha.
struct Running {
    bot_id: BotId,
    /// Al parar el daemon se suelta la tarea y su grupo de procesos muere con ella.
    _task: tokio::task::AbortHandle,
}

/// Cómo terminó una orden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JobResult {
    pub(crate) bot_id: BotId,
    pub(crate) cmd: String,
    pub(crate) code: Option<i32>,
    pub(crate) timed_out: bool,
    pub(crate) duration_ms: u64,
    /// Final de la salida, redactado.
    pub(crate) output: String,
    pub(crate) ended_at_ms: i64,
}

impl JobResult {
    /// Resumen escrito por el daemon (fiable).
    pub(crate) fn summary(&self) -> String {
        let secs = self.duration_ms / 1000;
        let took = if secs >= 120 {
            format!("{} min", secs / 60)
        } else {
            format!("{secs} s")
        };
        if self.timed_out {
            format!(
                "La orden «{}» no terminó en su plazo ({took}) y omaBOT la ha parado.",
                self.cmd
            )
        } else {
            match self.code {
                Some(c) => format!(
                    "La orden «{}» ha terminado con código de salida {c} en {took}.",
                    self.cmd
                ),
                None => format!(
                    "La orden «{}» ha terminado por una señal, sin código de salida, en {took}.",
                    self.cmd
                ),
            }
        }
    }
}

/// Órdenes en marcha y terminadas hace poco.
#[derive(Default)]
pub(crate) struct Jobs {
    running: Mutex<HashMap<JobId, Running>>,
    finished: Mutex<HashMap<JobId, JobResult>>,
}

/// Suelta el suceso de fin de la orden: hasta que no se arma (o se suelta), la orden puede
/// terminar pero el suceso espera.
pub(crate) struct JobArm(Option<oneshot::Sender<()>>);

impl JobArm {
    pub(crate) fn arm(mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

impl Hub {
    /// Bot dueño de la orden `id`, si está en marcha o terminó hace poco.
    pub(crate) fn job_owner(&self, id: JobId) -> Option<BotId> {
        lock(&self.jobs.running)
            .get(&id)
            .map(|r| r.bot_id)
            .or_else(|| lock(&self.jobs.finished).get(&id).map(|r| r.bot_id))
    }

    /// ¿Tiene el bot alguna orden en segundo plano en marcha?
    pub(crate) fn has_background_job(&self, bot: BotId) -> bool {
        lock(&self.jobs.running).values().any(|r| r.bot_id == bot)
    }

    /// Hace como si `bot` tuviera una orden en marcha.
    #[cfg(test)]
    pub(crate) fn fake_background_job(&self, bot: BotId) {
        let task = tokio::spawn(std::future::pending::<()>());
        lock(&self.jobs.running).insert(
            JobId::now_v7(),
            Running {
                bot_id: bot,
                _task: task.abort_handle(),
            },
        );
    }

    /// Resultado de una orden terminada hace poco.
    pub(crate) fn finished_job(&self, id: JobId) -> Option<JobResult> {
        lock(&self.jobs.finished).get(&id).cloned()
    }

    /// Directorio en el que corre una orden de `bot`: el worktree de su tarea activa, su
    /// directorio de trabajo o el suyo de omaBOT.
    fn job_dir(&self, bot: &Bot) -> PathBuf {
        if self.turn_of(bot.id).0.is_some() {
            return self
                .turn_cwd(bot.id)
                .unwrap_or_else(|| self.identity.bot_dir(bot.id));
        }
        self.task_for_dev_tool(bot.id)
            .and_then(|t| t.worktree_path)
            .map(PathBuf::from)
            .or_else(|| {
                bot.workdir
                    .as_deref()
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
            })
            .unwrap_or_else(|| self.identity.bot_dir(bot.id))
    }

    /// Lanza `cmd` en segundo plano para `bot` con el id `id` y el plazo `timeout`. Devuelve
    /// el directorio en que corre y con qué armar el suceso de fin.
    pub(crate) fn start_background_job(
        self: &Arc<Self>,
        bot: &Bot,
        id: JobId,
        cmd: &str,
        timeout: Duration,
    ) -> Result<(PathBuf, JobArm), Failure> {
        let cmd = cmd.trim().to_owned();
        if cmd.is_empty() {
            return Err(bad("falta la orden"));
        }
        if cmd.chars().count() > MAX_BACKGROUND_COMMAND_CHARS || cmd.contains('\0') {
            return Err(bad(format!(
                "la orden es de {MAX_BACKGROUND_COMMAND_CHARS} caracteres como mucho y sin \
                 caracteres nulos"
            )));
        }
        let dir = self.job_dir(bot);
        let floor = crate::floor::check_command(&cmd, &self.floor_ctx(Some(dir.clone())));
        if let Some(why) = floor.reason() {
            return Err((
                ErrorCode::Forbidden,
                format!("el suelo de seguridad de omaBOT no deja correr la orden: {why}"),
            ));
        }
        self.background_rules_allow(bot, &cmd, &dir)?;
        let mut running = lock(&self.jobs.running);
        let mine = running.values().filter(|r| r.bot_id == bot.id).count();
        if mine >= MAX_BACKGROUND_JOBS_PER_BOT {
            return Err((
                ErrorCode::Conflict,
                format!(
                    "ya tienes {MAX_BACKGROUND_JOBS_PER_BOT} órdenes en segundo plano: espera a \
                     que acabe alguna"
                ),
            ));
        }
        let (tx, rx) = oneshot::channel();
        let hub = self.clone();
        let bot_id = bot.id;
        let cwd = dir.clone();
        let job_ref = id.to_string();
        let tag = self.process_tag(Some(bot_id), ProcessKind::Job, &job_ref);
        let run = self.track_process_run(&job_ref);
        let task = tokio::spawn(async move {
            let _run = run;
            let started = Instant::now();
            let check = run_precheck_command(&cmd, &cwd, timeout, &[tag]).await;
            let result = JobResult {
                bot_id,
                cmd: crate::devgit::tail(&hub.redact(&cmd), 300),
                code: check.as_ref().ok().and_then(|c| c.code),
                timed_out: check.as_ref().is_ok_and(|c| c.timed_out),
                duration_ms: started.elapsed().as_millis() as u64,
                output: match &check {
                    Ok(c) => crate::devgit::tail(&hub.redact(&c.body), OUTPUT_TAIL),
                    Err(e) => hub.redact(e),
                },
                ended_at_ms: now_ms(),
            };
            tracing::info!(job = %id, bot = %bot_id, code = ?result.code,
                timed_out = result.timed_out, "orden en segundo plano terminada");
            // El suceso sale cuando su espera ya existe (o si nadie la va a crear).
            let _ = rx.await;
            hub.job_finished(id, result);
        });
        running.insert(
            id,
            Running {
                bot_id,
                _task: task.abort_handle(),
            },
        );
        tracing::info!(job = %id, bot = %bot_id, "orden en segundo plano lanzada");
        Ok((dir, JobArm(Some(tx))))
    }

    /// Las reglas del bot para la orden, como si la pidiera su motor con `Bash` (#69, #341):
    /// con el análisis endurecido (`command_verdict`), así que una orden envuelta, anidada, que
    /// no se lee entera o que esconde lo que ejecuta no la cubre una regla `allow` con
    /// comodines. En segundo plano no hay a quién preguntar en el momento: solo se lanza lo
    /// que una regla `allow` permite, y nunca en un turno contaminado (#342).
    fn background_rules_allow(
        &self,
        bot: &Bot,
        cmd: &str,
        dir: &std::path::Path,
    ) -> Result<(), Failure> {
        use crate::hub::permissions::{RuleVerdict, command_verdict};
        let rules = self.rules_or_none(bot.id);
        let info = self.turn_info(bot.id);
        let expl = crate::floor::explain::explain_command(cmd, Some(dir));
        let (verdict, hardened) = command_verdict(&rules, "Bash", cmd, &expl, info.origin);
        let refuse = |why: String| {
            Err((
                ErrorCode::Forbidden,
                format!(
                    "{why}. Las órdenes en segundo plano no se preguntan: solo se lanza lo que \
                     permite una regla `allow` de Bash del bot. Pídele a la persona esa regla, o \
                     lánzala desde tu terminal, donde se pregunta."
                ),
            ))
        };
        match &verdict {
            RuleVerdict::Deny(..) => Err((
                ErrorCode::Forbidden,
                format!(
                    "Denegado por {} de omaBOT. No lo intentes de otra forma.",
                    verdict.rule_text()
                ),
            )),
            RuleVerdict::Ask(..) | RuleVerdict::Review(..) => {
                refuse(format!("hace falta permiso por {}", verdict.rule_text()))
            }
            RuleVerdict::Allow(..) => {
                use crate::hub::outflow::{Act, Verdict};
                if info.verdict(&Act::Background) == Verdict::Continue {
                    return Ok(());
                }
                let why = info
                    .tainted
                    .clone()
                    .unwrap_or_else(|| format!("ha leído {}", info.read.label()));
                refuse(format!(
                    "turno contaminado ({why}): {} lo permitiría, pero no sin preguntar",
                    verdict.rule_text()
                ))
            }
            RuleVerdict::NoRule => refuse(
                hardened.unwrap_or_else(|| format!("ninguna regla de {} lo permite", bot.name)),
            ),
        }
    }

    /// Apunta el resultado y manda el suceso `process_exited`.
    fn job_finished(&self, id: JobId, result: JobResult) {
        lock(&self.jobs.running).remove(&id);
        let now = now_ms();
        {
            let mut finished = lock(&self.jobs.finished);
            finished.retain(|_, r| now - r.ended_at_ms < FINISHED_TTL_MS);
            if finished.len() >= MAX_FINISHED
                && let Some(oldest) = finished
                    .iter()
                    .min_by_key(|(_, r)| r.ended_at_ms)
                    .map(|(k, _)| *k)
            {
                finished.remove(&oldest);
            }
            finished.insert(id, result.clone());
        }
        let data = if result.output.trim().is_empty() {
            String::new()
        } else {
            format!("Final de la salida:\n{}", result.output)
        };
        self.routine_event(RoutineEvent {
            key: Some(format!("process_exited:{id}")),
            job: Some(id),
            data,
            ..RoutineEvent::new(RoutineEventKind::ProcessExited, result.summary())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::outflow::{Read, Source};
    use omabot_proto::{PermissionEffect, PermissionRule, TurnOrigin};

    /// Una regla `allow` lanza en segundo plano también cuando el Coordinador encarga tras
    /// repartir issues; no cuando el turno, o quien le encarga, ha leído una web o un tercero.
    #[tokio::test]
    async fn a_rule_still_launches_in_the_background_after_a_forge_errand() {
        let hub = Hub::for_tests();
        let bot = hub.test_bot("Programador", &[]);
        hub.set_permission_rules(
            bot.id,
            vec![PermissionRule::parse(PermissionEffect::Allow, "Bash(cargo:*)").unwrap()],
        )
        .unwrap();
        let dir = std::env::temp_dir();
        let allowed = |hub: &Hub| hub.background_rules_allow(&bot, "cargo build", &dir);
        let turn = hub.fake_turn(&bot, TurnOrigin::Bot);
        assert!(allowed(&hub).is_ok());
        hub.born_reading(turn, Read::of(Source::Forge), None);
        assert!(allowed(&hub).is_ok(), "{:?}", allowed(&hub));
        // Una web que leyó alguien más atrás en la cadena de encargos: sigue.
        hub.born_reading(turn, Read::of(Source::Web), None);
        assert!(allowed(&hub).is_ok(), "{:?}", allowed(&hub));
        // Si se la pasa quien la leyó, el turno nace estricto: no.
        hub.born_reading(
            turn,
            Read::NONE,
            Some("se lo encarga quien leyó una web".into()),
        );
        assert!(allowed(&hub).is_err());
        // Lo que lee él mismo, como siempre.
        hub.fake_turn(&bot, TurnOrigin::Bot);
        hub.note_tool_for_taint(bot.id, "mcp__omabot__issue_next");
        assert!(allowed(&hub).is_err());
    }
}
