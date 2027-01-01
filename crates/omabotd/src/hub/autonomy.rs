//! Encendido del modo Autónomo (#1765, ADR 0010).
//!
//! Aquí se guarda si está encendido, para quién y hasta cuándo. Qué órdenes van solas lo decide
//! `autonomy_run`. `OMABOT_AUTONOMY_PREVIEW` está apagado, así que no se puede encender.

use std::time::Instant;

use omabot_proto::{
    Bot, BotId, TaskId,
    autonomy::{AUTONOMY_HOURS, AutonomyReply, AutonomyRequest},
};
use omabot_store::Store;

use super::{Failure, Hub, approval_mode, bad, lock, now_ms};
use crate::human_act::{AUTONOMY_ACTION, Polkit, Subject};

const HOLD_MS: u64 = AUTONOMY_HOURS * 60 * 60 * 1000;
/// Tras una petición sin confirmar no se abre otra enseguida: nadie puede acosar con diálogos.
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

fn key(bot: BotId) -> String {
    format!("autonomy:bot:{bot}")
}

fn task_key(task: TaskId) -> String {
    format!("autonomy:task:{task}")
}

/// La hora y, aparte, el tiempo desde que arrancó el equipo: mover el reloj no lo alarga.
#[derive(Clone, PartialEq, Eq)]
struct Clock {
    now_ms: i64,
    boot: String,
    uptime_ms: u64,
}

impl Clock {
    /// `None` donde no se puede saber: allí no se enciende.
    fn read() -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        // Cuenta también el tiempo suspendido.
        let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
        let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
        Some(Self {
            now_ms: now_ms(),
            boot: boot.trim().to_owned(),
            uptime_ms: (seconds * 1000.0) as u64,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Grant {
    engine: String,
    /// Cualquier cambio del modo de permisos, también la pausa por negativas, la deja atrás.
    epoch: approval_mode::Epoch,
    since_ms: i64,
    until_ms: i64,
    boot: String,
    since_uptime_ms: u64,
}

impl Grant {
    fn new(engine: &str, epoch: approval_mode::Epoch, clock: &Clock) -> Self {
        Self {
            engine: engine.to_owned(),
            epoch,
            since_ms: clock.now_ms,
            until_ms: clock.now_ms.saturating_add_unsigned(HOLD_MS),
            boot: clock.boot.clone(),
            since_uptime_ms: clock.uptime_ms,
        }
    }

    fn live(&self, engine: &str, epoch: approval_mode::Epoch, clock: &Clock) -> bool {
        self.engine == engine
            && self.epoch == epoch
            && self.boot == clock.boot
            && (self.since_ms..self.until_ms).contains(&clock.now_ms)
            && clock
                .uptime_ms
                .checked_sub(self.since_uptime_ms)
                .is_some_and(|spent| spent < HOLD_MS)
    }
}

fn refused(message: &str) -> AutonomyReply {
    AutonomyReply::Refused {
        message: message.to_owned(),
    }
}

/// Con qué se comprueba a quien pide encenderlo y dónde va a trabajar.
pub(crate) struct Checks<'a, S, C> {
    /// El proceso de la aplicación instalada, si es ella quien pide.
    pub(crate) app: Option<Subject>,
    /// La vuelve a comprobar después del diálogo.
    pub(crate) still_app: S,
    /// Prueba el encierro en este equipo. El error es para la persona: sin rutas ni textos ajenos.
    pub(crate) confined: C,
    pub(crate) polkit: &'a Polkit,
}

/// Un diálogo a la vez en todo el daemon, y cuándo se dejó sin confirmar el último.
#[derive(Default)]
pub(super) struct Dialog {
    open: tokio::sync::Mutex<()>,
    failed: std::sync::Mutex<Option<Instant>>,
    /// Veces que se ha encendido o apagado cada bot: apagarlo con el diálogo abierto anula ese
    /// diálogo, y lo que se pidió con lo que se veía antes ya no vale.
    ends: std::sync::Mutex<std::collections::HashMap<BotId, u64>>,
    /// De este daemon: al reiniciarlo la cuenta empieza de nuevo.
    run: std::sync::OnceLock<uuid::Uuid>,
}

impl Dialog {
    fn ends(&self, bot: BotId) -> u64 {
        lock(&self.ends).get(&bot).copied().unwrap_or_default()
    }

    fn pass(&self, ends: u64) -> String {
        format!("{}-{ends}", self.run.get_or_init(uuid::Uuid::now_v7))
    }
}

impl Hub {
    pub(crate) async fn autonomy<F, G>(
        &self,
        ask: AutonomyRequest,
        checks: Checks<'_, impl FnOnce() -> F, impl FnOnce() -> G>,
    ) -> Result<AutonomyReply, Failure>
    where
        F: Future<Output = bool>,
        G: Future<Output = Result<(), &'static str>>,
    {
        match ask {
            AutonomyRequest::GetAutonomy { bot_id } => {
                self.active_bot(bot_id)?;
                // Antes de mirar: si alguien lo apaga entre medias, este ya no vale.
                let pass = self.autonomy_pass(bot_id);
                Ok(match self.autonomy_until(bot_id) {
                    Some(until_ms) => AutonomyReply::On { until_ms },
                    None => AutonomyReply::Off { pass },
                })
            }
            AutonomyRequest::SetAutonomy {
                bot_id, on: false, ..
            } => {
                self.active_bot(bot_id)?;
                self.end_autonomy(bot_id)?;
                Ok(AutonomyReply::Off {
                    pass: self.autonomy_pass(bot_id),
                })
            }
            AutonomyRequest::SetAutonomy {
                bot_id,
                on: true,
                pass,
            } => self.start_autonomy(bot_id, pass.as_deref(), checks).await,
        }
    }

    /// Lo que hace falta enseñar para encenderlo ahora.
    fn autonomy_pass(&self, bot: BotId) -> String {
        self.autonomy_dialog.pass(self.autonomy_dialog.ends(bot))
    }

    /// Prueba de verdad el encierro con un proyecto ficticio en los datos del daemon.
    #[cfg(target_os = "linux")]
    pub(crate) async fn probe_confinement(&self) -> Result<(), &'static str> {
        use crate::confine::probe::{Fault, probe};
        let data_dir = self.config.data_dir.clone();
        let internal = |detail: String| Fault {
            public: "la comprobación ha fallado por dentro",
            detail,
        };
        let done = tokio::task::spawn_blocking(move || {
            let program = std::env::current_exe().map_err(|e| internal(e.to_string()))?;
            probe(&program, &data_dir)
        })
        .await
        .unwrap_or_else(|e| Err(internal(e.to_string())));
        done.map_err(|Fault { public, detail }| {
            tracing::warn!("el encierro de órdenes no vale en este equipo: {public}. {detail}");
            public
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) async fn probe_confinement(&self) -> Result<(), &'static str> {
        Err("solo está disponible en Linux")
    }

    /// Apunta que en la carpeta de `task` se ha trabajado sin preguntar. Va **antes** de la primera
    /// orden y no se quita: lo que dejó ahí sigue estando aunque se apague el modo.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn mark_worked_alone(&self, task: TaskId) -> Result<(), Failure> {
        self.dbx(|s| s.put_setting(&task_key(task), "1"))
    }

    /// Ante la duda, error: quien pregunta no debe ejecutar nada de esa carpeta sin encerrar.
    pub(crate) fn worked_alone(&self, task: TaskId) -> Result<bool, String> {
        self.db(|s| s.get_setting(&task_key(task)))
            .map(|value| value.is_some_and(|value| !value.is_empty()))
            .map_err(|_| "no comprobado: no se ha podido leer cómo se trabajó en la tarea".into())
    }

    /// Metadatos de Git del repositorio de la tarea, apuntados por el daemon al crear su carpeta.
    /// No se leen del `.git` de ahí, que el bot ha podido cambiar.
    #[cfg(target_os = "linux")]
    pub(super) fn task_git_dir(&self, task: TaskId) -> Option<std::path::PathBuf> {
        let origin = self
            .db(|s| s.get_setting(&Self::task_checkout_key(task)))
            .ok()??;
        let git = std::path::Path::new(&origin)
            .join(".git")
            .canonicalize()
            .ok()?;
        git.is_dir().then_some(git)
    }

    /// ¿Van encerradas las órdenes de este turno? Con el modo encendido, y también después en
    /// esa tarea: lo que una regla permita ejecutaría fuera lo que el bot dejó sin preguntar.
    pub(crate) fn orders_are_confined(&self, bot: BotId, task: Option<TaskId>) -> bool {
        self.autonomy_until(bot).is_some()
            || task.is_some_and(|task| self.worked_alone(task).unwrap_or(true))
    }

    pub(crate) fn autonomy_available(&self) -> bool {
        self.config.autonomy_preview && cfg!(target_os = "linux")
    }

    /// Motor y modo con los que se puede encender ahora, o por qué no.
    fn autonomy_ready(&self, bot: &Bot) -> Result<approval_mode::Epoch, AutonomyReply> {
        if self.resolve_engine(&bot.engine) != omabot_engines::ENGINE_CLAUDE {
            return Err(refused(
                "De momento solo funciona con bots que usan Claude Code.",
            ));
        }
        match self.db(|s| approval_mode::epoch(s, bot.id)) {
            Ok(Some(epoch)) => Ok(epoch),
            Ok(None) => Err(refused(
                "Este bot está en «Preguntar». Ponlo primero en «Automático».",
            )),
            Err(_) => Err(refused("No se han podido leer los permisos del bot.")),
        }
    }

    async fn start_autonomy<F, G>(
        &self,
        id: BotId,
        pass: Option<&str>,
        checks: Checks<'_, impl FnOnce() -> F, impl FnOnce() -> G>,
    ) -> Result<AutonomyReply, Failure>
    where
        F: Future<Output = bool>,
        G: Future<Output = Result<(), &'static str>>,
    {
        let Checks {
            app,
            still_app,
            confined,
            polkit,
        } = checks;
        let bot = self.active_bot(id)?;
        if !self.autonomy_available() {
            return Ok(refused("El modo Autónomo todavía no está disponible."));
        }
        let Some(app) = app else {
            return Ok(refused(
                "Solo se puede encender desde la aplicación de omaBOT.",
            ));
        };
        let epoch = match self.autonomy_ready(&bot) {
            Ok(epoch) => epoch,
            Err(refusal) => return Ok(refusal),
        };
        let Ok(_open) = self.autonomy_dialog.open.try_lock() else {
            return Ok(refused("Ya hay una petición de contraseña abierta."));
        };
        if lock(&self.autonomy_dialog.failed).is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return Ok(refused("Espera medio minuto antes de volver a intentarlo."));
        }
        let changed = || refused("Algo ha cambiado mientras confirmabas. Vuelve a intentarlo.");
        let ends = self.autonomy_dialog.ends(id);
        // Lo apagaron después de pedir esto, aunque llegue ahora.
        if pass != Some(self.autonomy_dialog.pass(ends).as_str()) {
            return Ok(changed());
        }
        // Antes de molestar a la persona: sin encierro no hay nada que encender.
        if let Err(why) = confined().await {
            return Ok(refused(&format!(
                "En este equipo no se pueden encerrar las órdenes del bot: {why}."
            )));
        }
        if let Err(refusal) = polkit.confirm(AUTONOMY_ACTION, app).await {
            *lock(&self.autonomy_dialog.failed) = Some(Instant::now());
            return Ok(refused(refusal.message()));
        }
        if !still_app().await {
            return Ok(changed());
        }
        let Some(clock) = Clock::read() else {
            return Ok(refused(
                "No se puede saber cuánto tiempo pasa en este equipo.",
            ));
        };
        // Mismo cerrojo que al guardar la ficha: el motor no cambia entre mirar y apuntar.
        let saved = {
            let _guard = lock(&self.config_lock);
            let bot = self.active_bot(id)?;
            if self.autonomy_ready(&bot).ok() != Some(epoch)
                || self.autonomy_dialog.ends(id) != ends
            {
                return Ok(changed());
            }
            let grant = Grant::new(self.resolve_engine(&bot.engine), epoch, &clock);
            self.dbx(|s| s.put_setting(&key(id), &serde_json::to_string(&grant)?))?;
            // El pase se gasta: «apagado» con el mismo pase es que aún no se ha encendido con él.
            *lock(&self.autonomy_dialog.ends).entry(id).or_default() += 1;
            grant.until_ms
        };
        self.record_notice(
            id,
            &format!("Modo Autónomo encendido con tu contraseña durante {AUTONOMY_HOURS} horas."),
        );
        Ok(AutonomyReply::On { until_ms: saved })
    }

    /// Hasta cuándo está encendido. `None` si no lo está o si no se puede comprobar algo.
    pub(crate) fn autonomy_until(&self, id: BotId) -> Option<i64> {
        self.autonomy_until_at(id, Clock::read)
    }

    /// Lo que deja de valer se borra al verlo: corregir el reloj después no lo enciende otra vez.
    /// Todo pasa con la base de datos cogida, y la hora se mira dentro: no se puede borrar un
    /// encendido posterior.
    fn autonomy_until_at(&self, id: BotId, clock: impl FnOnce() -> Option<Clock>) -> Option<i64> {
        if !self.autonomy_available() {
            return None;
        }
        let read = |s: &Store| {
            let Some(saved) = s.get_setting(&key(id))?.filter(|v| !v.is_empty()) else {
                return Ok(None);
            };
            let until = (|| {
                let grant: Grant = serde_json::from_str(&saved).ok()?;
                let bot = s.get_bot(id).ok()??;
                let epoch = approval_mode::epoch(s, id).ok()??;
                grant
                    .live(self.resolve_engine(&bot.engine), epoch, &clock()?)
                    .then_some(grant.until_ms)
            })();
            if until.is_none() {
                s.put_setting(&key(id), "")?;
            }
            Ok(until)
        };
        self.db(read).ok()?
    }

    /// Lo apaga. No depende de que siga vigente ni de que esté disponible.
    pub(crate) fn end_autonomy(&self, id: BotId) -> Result<(), Failure> {
        let was_on = self.autonomy_until(id).is_some();
        let _guard = lock(&self.config_lock);
        self.forget_autonomy(id)?;
        if was_on {
            self.record_notice(id, "Modo Autónomo apagado.");
        }
        Ok(())
    }

    /// Con el cerrojo de configuración ya cogido.
    pub(super) fn forget_autonomy(&self, id: BotId) -> Result<(), Failure> {
        *lock(&self.autonomy_dialog.ends).entry(id).or_default() += 1;
        let done = self.dbx(|s| {
            if s.get_setting(&key(id))?.is_some_and(|v| !v.is_empty()) {
                s.put_setting(&key(id), "")?;
            }
            Ok(())
        });
        // Después de apagarlo: así ninguna orden nueva se cuela tras el corte.
        #[cfg(target_os = "linux")]
        let done = self.cut_alone_orders(id).map_err(|e| {
            tracing::error!(bot = %id, "no se pudo anular una orden encerrada: {e}");
            bad("El modo Autónomo está apagado, pero no se ha podido anular una orden que ya tenía \
                 permiso. Para al bot.")
        }).and(done);
        done
    }

    /// Encendido de verdad, sin pasar por el diálogo.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn grant_autonomy_for_tests(&self, id: BotId) {
        let epoch = self.db(|s| approval_mode::epoch(s, id)).unwrap().unwrap();
        let grant = Grant::new(
            omabot_engines::ENGINE_CLAUDE,
            epoch,
            &Clock::read().unwrap(),
        );
        let grant = serde_json::to_string(&grant).unwrap();
        self.db(|s| s.put_setting(&key(id), &grant)).unwrap();
        assert!(self.autonomy_until(id).is_some());
    }

    #[cfg(test)]
    pub(super) fn autonomy_ends(&self, bot: BotId) -> u64 {
        self.autonomy_dialog.ends(bot)
    }

    /// «Parar» también lo apaga: a un bot o a todos.
    pub(super) fn end_autonomy_on_stop(&self, bot: Option<BotId>) -> Result<(), Failure> {
        let bots = match bot {
            Some(id) => vec![id],
            None => self
                .dbx(|s| s.list_bots())?
                .into_iter()
                .map(|b| b.id)
                .collect(),
        };
        let mut failed = false;
        for id in bots {
            if let Err((_, e)) = self.end_autonomy(id) {
                tracing::warn!(bot = %id, "no se pudo apagar el modo Autónomo al parar: {e}");
                failed = true;
            }
        }
        if failed {
            return Err(bad(
                "Se ha parado, pero no se ha podido apagar el modo Autónomo. Apágalo en la ficha del bot.",
            ));
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::sync::Arc;

    use omabot_proto::PermissionMode;

    use super::*;
    use crate::human_act::fixture;

    const APP: Subject = Subject {
        pid: 41,
        start_ticks: 123,
        uid: 1000,
    };

    fn hub(preview: bool) -> (Arc<Hub>, BotId) {
        let hub = Hub::for_tests_owned_with(Store::open_in_memory().unwrap(), |config| {
            config.autonomy_preview = preview;
            config.default_engine = omabot_engines::ENGINE_CLAUDE.into();
        });
        let bot = hub.test_front().id;
        (hub, bot)
    }

    async fn turn_on(
        hub: &Hub,
        bot_id: BotId,
        app: Option<Subject>,
        polkit: &Polkit,
    ) -> AutonomyReply {
        let ask = AutonomyRequest::SetAutonomy {
            bot_id,
            on: true,
            pass: Some(hub.autonomy_pass(bot_id)),
        };
        hub.autonomy(ask, checks(app, true, polkit)).await.unwrap()
    }

    fn checks(
        app: Option<Subject>,
        still: bool,
        polkit: &Polkit,
    ) -> Checks<
        '_,
        impl FnOnce() -> std::future::Ready<bool>,
        impl FnOnce() -> std::future::Ready<Result<(), &'static str>>,
    > {
        Checks {
            app,
            still_app: move || std::future::ready(still),
            confined: || std::future::ready(Ok(())),
            polkit,
        }
    }

    fn is_refused(reply: &AutonomyReply, text: &str) -> bool {
        matches!(reply, AutonomyReply::Refused { message } if message.contains(text))
    }

    #[tokio::test]
    async fn the_password_turns_it_on_and_everything_that_should_turns_it_off() {
        let dir = tempfile::tempdir().unwrap();
        let polkit = fixture::polkit(dir.path(), 2, 0, "");
        let (hub, bot) = hub(true);
        let set = |mode| hub.permission_mode_settings(Some(bot), Some(mode)).unwrap();
        for end in [
            "apagar",
            "preguntar",
            "automático",
            "global",
            "pasarela",
            "parar",
            "todos",
        ] {
            set(None);
            let reply = turn_on(&hub, bot, Some(APP), &polkit).await;
            let AutonomyReply::On { until_ms } = reply else {
                panic!("{end}: {reply:?}")
            };
            let left = until_ms - now_ms();
            assert!((HOLD_MS as i64 - 60_000..=HOLD_MS as i64).contains(&left));
            assert_eq!(hub.autonomy_until(bot), Some(until_ms));
            match end {
                "apagar" => {
                    // Desde cualquier cliente y sin contraseña.
                    let ask = AutonomyRequest::SetAutonomy {
                        bot_id: bot,
                        on: false,
                        pass: None,
                    };
                    let reply = hub.autonomy(ask, checks(None, false, &polkit)).await;
                    assert!(matches!(reply.unwrap(), AutonomyReply::Off { .. }));
                }
                "preguntar" => drop(set(Some(PermissionMode::Ask))),
                "automático" => drop(set(Some(PermissionMode::Auto))),
                "global" => drop(
                    hub.permission_mode_settings(None, Some(Some(PermissionMode::Auto)))
                        .unwrap(),
                ),
                "pasarela" => hub.disable_remote_automatic(bot).unwrap(),
                "parar" => drop(hub.stop_and_wait(Some(bot), false).await.unwrap()),
                _ => drop(hub.stop_and_wait(None, true).await.unwrap()),
            }
            assert_eq!(hub.autonomy_until(bot), None, "{end}");
            // Volver a «Automático» no lo resucita.
            set(None);
            assert_eq!(hub.autonomy_until(bot), None, "{end}");
        }
    }

    #[tokio::test]
    async fn nobody_else_can_turn_it_on() {
        let dir = tempfile::tempdir().unwrap();
        let polkit = fixture::polkit(dir.path(), 2, 0, "");
        let (off, bot) = hub(false);
        let reply = turn_on(&off, bot, Some(APP), &polkit).await;
        assert!(
            is_refused(&reply, "todavía no está disponible"),
            "{reply:?}"
        );

        let (hub, bot) = hub(true);
        let reply = turn_on(&hub, bot, None, &polkit).await;
        assert!(is_refused(&reply, "desde la aplicación"), "{reply:?}");
        hub.permission_mode_settings(Some(bot), Some(Some(PermissionMode::Ask)))
            .unwrap();
        let reply = turn_on(&hub, bot, Some(APP), &polkit).await;
        assert!(is_refused(&reply, "«Preguntar»"), "{reply:?}");
        let (codex, other) = {
            let hub = Hub::for_tests_owned_with(Store::open_in_memory().unwrap(), |config| {
                config.autonomy_preview = true;
                config.default_engine = "codex".into();
            });
            let bot = hub.test_front().id;
            (hub, bot)
        };
        let reply = turn_on(&codex, other, Some(APP), &polkit).await;
        assert!(is_refused(&reply, "Claude Code"), "{reply:?}");
        let (hub, bot) = self::hub(true);
        let broken = Checks {
            app: Some(APP),
            still_app: || std::future::ready(true),
            confined: || std::future::ready(Err("falta una pieza")),
            polkit: &polkit,
        };
        let ask = AutonomyRequest::SetAutonomy {
            bot_id: bot,
            on: true,
            pass: Some(hub.autonomy_pass(bot)),
        };
        let reply = hub.autonomy(ask, broken).await.unwrap();
        assert!(is_refused(&reply, "falta una pieza"), "{reply:?}");
        // En ninguno de estos casos se ha llegado a molestar a la persona.
        assert!(fixture::calls(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn a_refused_password_leaves_it_off_and_does_not_ask_again_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let polkit = fixture::polkit(dir.path(), 2, 3, "");
        let (hub, bot) = hub(true);
        let reply = turn_on(&hub, bot, Some(APP), &polkit).await;
        assert!(is_refused(&reply, "Has cerrado"), "{reply:?}");
        let asked = fixture::calls(dir.path()).len();
        let reply = turn_on(&hub, bot, Some(APP), &polkit).await;
        assert!(is_refused(&reply, "medio minuto"), "{reply:?}");
        assert_eq!(fixture::calls(dir.path()).len(), asked);
        assert_eq!(hub.autonomy_until(bot), None);
    }

    #[tokio::test]
    async fn one_dialog_at_a_time_and_changes_meanwhile_void_it() {
        let dir = tempfile::tempdir().unwrap();
        let go = dir.path().join("go");
        let wait = format!("while [ ! -e '{}' ]; do sleep 0.02; done", go.display());
        let polkit = fixture::polkit(dir.path(), 2, 0, &wait);
        let (hub, bot) = hub(true);
        let second = async {
            while fixture::calls(dir.path()).len() < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let reply = turn_on(&hub, bot, Some(APP), &polkit).await;
            assert!(is_refused(&reply, "abierta"), "{reply:?}");
            hub.permission_mode_settings(Some(bot), Some(Some(PermissionMode::Auto)))
                .unwrap();
            std::fs::write(&go, "").unwrap();
        };
        let (reply, ()) = tokio::join!(turn_on(&hub, bot, Some(APP), &polkit), second);
        assert!(is_refused(&reply, "ha cambiado"), "{reply:?}");
        assert_eq!(hub.autonomy_until(bot), None);

        // La aplicación que lo pidió ya no es la misma.
        let ask = AutonomyRequest::SetAutonomy {
            bot_id: bot,
            on: true,
            pass: Some(hub.autonomy_pass(bot)),
        };
        let reply = hub.autonomy(ask, checks(Some(APP), false, &polkit)).await;
        assert!(is_refused(&reply.unwrap(), "ha cambiado"));
        assert_eq!(hub.autonomy_until(bot), None);
    }

    /// Se pide encenderlo y después apagarlo, pero llega antes lo segundo: el «apagado» ya contestado
    /// sigue siendo verdad y no se pide ninguna contraseña. Tampoco si entre medias se reinicia.
    #[tokio::test]
    async fn turning_it_off_beats_an_earlier_request_that_arrives_later() {
        let dir = tempfile::tempdir().unwrap();
        let polkit = fixture::polkit(dir.path(), 2, 0, "");
        let (hub, bot) = hub(true);
        let ask = async |hub: &Hub, req| hub.autonomy(req, checks(Some(APP), true, &polkit)).await;
        let set = |bot_id, on, pass| AutonomyRequest::SetAutonomy { bot_id, on, pass };
        let seen = ask(&hub, AutonomyRequest::GetAutonomy { bot_id: bot }).await;
        let Ok(AutonomyReply::Off { pass: early }) = seen else {
            panic!("{seen:?}")
        };
        let done = ask(&hub, set(bot, false, None)).await;
        let Ok(AutonomyReply::Off { pass: fresh }) = done else {
            panic!("{done:?}")
        };
        let (restarted, same) = self::hub(true);
        for (hub, bot, pass) in [
            (&hub, bot, Some(early)),
            (&hub, bot, None),
            (&restarted, same, Some(fresh.clone())),
        ] {
            let reply = ask(hub, set(bot, true, pass)).await.unwrap();
            assert!(is_refused(&reply, "ha cambiado"), "{reply:?}");
            assert_eq!(hub.autonomy_until(bot), None);
        }
        assert!(fixture::calls(dir.path()).is_empty());
        // Apagar otro bot no cuenta.
        hub.end_autonomy(BotId::now_v7()).unwrap();
        let reply = ask(&hub, set(bot, true, Some(fresh.clone())))
            .await
            .unwrap();
        assert!(matches!(reply, AutonomyReply::On { .. }), "{reply:?}");
        // Al caducar solo, el pase con el que se encendió ya está gastado.
        hub.db(|s| s.put_setting(&key(bot), "")).unwrap();
        let reply = ask(&hub, set(bot, true, Some(fresh))).await.unwrap();
        assert!(is_refused(&reply, "ha cambiado"), "{reply:?}");
    }

    /// Estaba encendido, se pide renovarlo y se para al bot con el diálogo abierto: se apaga ya,
    /// y contestar después al diálogo no lo enciende.
    #[tokio::test]
    async fn stopping_ends_it_and_voids_the_open_dialog() {
        for all in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let go = dir.path().join("go");
            let wait = format!("while [ ! -e '{}' ]; do sleep 0.02; done", go.display());
            let polkit = fixture::polkit(dir.path(), 2, 0, &wait);
            let (hub, bot) = hub(true);
            hub.grant_autonomy_for_tests(bot);
            let stop = async {
                while fixture::calls(dir.path()).len() < 2 {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                assert!(hub.autonomy_until(bot).is_some());
                hub.stop_and_wait((!all).then_some(bot), all).await.unwrap();
                assert_eq!(hub.autonomy_until(bot), None);
                std::fs::write(&go, "").unwrap();
            };
            let (reply, ()) = tokio::join!(turn_on(&hub, bot, Some(APP), &polkit), stop);
            assert!(is_refused(&reply, "ha cambiado"), "{reply:?}");
            assert_eq!(hub.autonomy_until(bot), None);
        }
    }

    #[tokio::test]
    async fn it_ends_after_eight_hours_whatever_the_clock_says() {
        let dir = tempfile::tempdir().unwrap();
        let polkit = fixture::polkit(dir.path(), 2, 0, "");
        let (hub, bot) = hub(true);
        let start = Clock::read().unwrap();
        let reply = turn_on(&hub, bot, Some(APP), &polkit).await;
        assert!(matches!(reply, AutonomyReply::On { .. }), "{reply:?}");
        let saved = hub.db(|s| s.get_setting(&key(bot))).unwrap().unwrap();
        let at = |wall: i64, uptime: i64, boot: &str| {
            let clock = Clock {
                now_ms: start.now_ms + wall,
                boot: boot.into(),
                uptime_ms: start.uptime_ms.saturating_add_signed(uptime),
            };
            // Cada caso parte de la misma concesión.
            hub.db(|s| s.put_setting(&key(bot), &saved)).unwrap();
            let on = hub.autonomy_until_at(bot, || Some(clock)).is_some();
            // Si se ha visto apagado, sigue apagado aunque el reloj vuelva a su sitio.
            assert_eq!(hub.autonomy_until(bot).is_some(), on);
            on
        };
        let (minute, hold) = (60_000, HOLD_MS as i64);
        assert!(at(minute, minute, &start.boot));
        assert!(at(hold - minute, hold - minute, &start.boot));
        assert!(!at(hold + minute, hold + minute, &start.boot));
        // Reloj atrasado a mano: manda el tiempo que lleva encendido el equipo.
        assert!(!at(minute, hold + minute, &start.boot));
        assert!(!at(-minute, minute, &start.boot));
        assert!(!at(hold + minute, minute, &start.boot));
        // Tras reiniciar el equipo hay que volver a encenderlo.
        assert!(!at(minute, minute, "otro-arranque"));
        assert!(at(minute, minute, &start.boot));
        // Otro motor lo apaga, y volver al de antes no lo enciende.
        for engine in ["codex", omabot_engines::ENGINE_CLAUDE] {
            let spec = omabot_proto::BotSpec {
                engine: Some(engine.into()),
                ..omabot_proto::BotSpec::from(&hub.active_bot(bot).unwrap())
            };
            hub.update_bot(bot, spec).unwrap();
            assert_eq!(hub.autonomy_until(bot), None, "{engine}");
        }
        // Lo guardado no se entiende: apagado.
        hub.db(|s| s.put_setting(&key(bot), "{}")).unwrap();
        assert_eq!(hub.autonomy_until(bot), None);
    }
}
