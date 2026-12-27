//! `doctor` y `bug_report` (#26, #27): el hub junta sus datos y `crate::doctor` decide.
//!
//! `doctor` mira el directorio de datos, el esquema de SQLite, los motores (detección de
//! siempre, sin turnos), las forjas (`whoami` con el token del llavero, cuenta solo por petición
//! explícita del diagnóstico local), las carpetas de trabajo que son repositorios, los destinos del
//! log, git, el llavero, el espacio en disco y el reflink. `bug_report` añade versiones, las
//! últimas líneas del log y los errores recientes de los bots. Todo texto que sale pasa por la
//! redacción del hub y lleva `~` en lugar del directorio personal.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures_util::future::join_all;
use omabot_proto::{
    Bot, BugReportData, BugReportError, ConnectionTest, DEFAULT_BUGREPORT_LOG_LINES,
    DOCTOR_FORGE_ACCOUNT_PREFIX, DoctorCheck, DoctorReport, DoctorStatus, MAX_BUGREPORT_LOG_LINES,
    PROTOCOL_VERSION, plugin_capability,
};
use tokio::time::Instant;

use super::{DAEMON_VERSION, Failure, Hub, StoredPlugin, lock};
use crate::doctor::{self, ForgeProbe};
use crate::{logging, plugins};

/// Errores recientes que van en un informe.
const BUGREPORT_ERRORS: usize = 20;
/// Plazo de `journalctl`.
const JOURNAL_TIMEOUT: Duration = Duration::from_secs(5);
const FORGE_TIMEOUT: Duration = Duration::from_secs(10);
const FORGE_REPORT_TIMEOUT: Duration = Duration::from_secs(20);

impl Hub {
    /// `~` en lugar del directorio personal y redacción con los secretos vivos.
    fn shareable(&self, text: &str) -> String {
        let text = self.redact(text);
        match dirs::home_dir() {
            Some(home) => omabot_proto::paths::tilde_home(&text, &home.to_string_lossy()),
            None => text,
        }
    }

    pub(crate) async fn doctor_report(&self, include_forge_accounts: bool) -> DoctorReport {
        let mut checks: Vec<DoctorCheck> = Vec::new();

        let data_dir = self.config.data_dir.clone();
        checks.push(
            tokio::task::spawn_blocking(move || doctor::data_dir_check(&data_dir))
                .await
                .unwrap_or_else(|_| {
                    doctor::check(
                        "data_dir",
                        omabot_proto::DoctorStatus::Failed,
                        true,
                        "No se pudo comprobar el directorio de datos.",
                        None,
                    )
                }),
        );
        checks.push(doctor::database_check(
            self.db(|s| s.schema_version()).ok(),
            omabot_store::latest_schema_version(),
        ));

        // Motores: la detección de la app, recién hecha.
        let bots = self.dbx(|s| s.list_bots()).unwrap_or_default();
        let default_engine = self.config.default_engine.as_str();
        let (_, detected) = self.catalog.detected(true).await;
        checks.extend(doctor::engine_checks(
            default_engine,
            bots.iter().map(|b| b.engine.as_str()),
            &detected,
            |t| self.shareable(t),
        ));
        // El del bot principal, con lo ya detectado: de él depende poder empezar.
        let configs = self.dbx(|s| s.list_engine_configs()).unwrap_or_default();
        let entries = self.catalog.entries(&detected, &configs);
        let front_engine = bots.iter().find(|b| b.is_front).map(|b| {
            doctor::front_engine(b, self.resolve_engine(&b.engine), &entries, |t| {
                self.shareable(t)
            })
        });
        // Bots dormidos por el límite de uso de su motor, por motor.
        let sleeping: Vec<(String, String)> = {
            let states = lock(&self.states);
            bots.iter()
                .filter(|b| states.get(&b.id) == Some(&omabot_proto::BotState::Sleeping))
                .map(|b| {
                    let engine = if b.engine.is_empty() || b.engine == "default" {
                        default_engine.to_owned()
                    } else {
                        b.engine.clone()
                    };
                    (engine, b.name.clone())
                })
                .collect()
        };
        let mut limited: BTreeSet<&str> = BTreeSet::new();
        limited.extend(sleeping.iter().map(|(e, _)| e.as_str()));
        for engine in limited {
            let names: Vec<String> = sleeping
                .iter()
                .filter(|(e, _)| e == engine)
                .map(|(_, n)| n.clone())
                .collect();
            checks.push(doctor::usage_limit_check(engine, &names));
        }

        checks.extend(self.doctor_forges(&bots, include_forge_accounts).await);

        // Carpetas de trabajo de bots y canales que son repositorios.
        let channels = self.dbx(|s| s.list_channels()).unwrap_or_default();
        let workdirs: BTreeSet<PathBuf> = bots
            .iter()
            .filter_map(|b| b.workdir.as_deref())
            .chain(
                channels
                    .iter()
                    .filter(|c| !c.archived)
                    .filter_map(|c| c.workdir.as_deref()),
            )
            .filter(|w| !w.trim().is_empty())
            .map(expand_tilde)
            .collect();
        // De dónde salen los worktrees: esas carpetas y las copias principales de las tareas.
        let mut repos: BTreeSet<PathBuf> = self
            .dbx(|s| s.list_tasks(None, None))
            .unwrap_or_default()
            .iter()
            .filter(|t| !t.state.is_terminal() && t.worktree_path.is_some())
            .filter_map(|t| {
                self.db(|s| s.get_setting(&Self::task_checkout_key(t.id)))
                    .ok()?
            })
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .collect();
        let mut scripts = Vec::new();
        for dir in workdirs {
            let shown = self.shareable(&dir.display().to_string());
            if let Some(why) = crate::service_view::folder_problem(&dir) {
                checks.push(doctor::unusable_workdir_check(&self.shareable(&why)));
            } else if !dir.is_dir() {
                checks.push(doctor::missing_workdir_check(&shown));
            } else if dir.join(".git").exists() {
                scripts.push(dir.join(crate::tools::dev::CHECK_SCRIPT));
                checks.push(doctor::repo_check(
                    &shown,
                    crate::tools::dev::has_checks(&dir),
                ));
                repos.insert(dir);
            }
        }

        checks.extend(
            doctor::service_checks(scripts)
                .await
                .into_iter()
                .map(|mut check| {
                    check.detail = self.shareable(&check.detail);
                    // Es una orden para pegar: la terminal no expande `~` entre comillas.
                    check.suggestion = check.suggestion.map(|text| {
                        let home = dirs::home_dir().unwrap_or_default();
                        self.redact(&text)
                            .replace(&format!("'{}/", home.display()), "\"$HOME\"/'")
                    });
                    check
                }),
        );
        checks.push(doctor::client_identity_check(
            crate::peer_process::self_test().await,
        ));
        checks.push(doctor::log_check(logging::sink_status().as_ref()));
        checks.extend(doctor::host_checks(&self.config, repos.into_iter().collect()).await);
        // Umbral de poco disco con desglose (#388), restos de procesos (#389) y peticiones
        // condicionales a la forja (#390).
        let disk = self.check_disk(true).await;
        checks.push(doctor::disk_threshold_check(&disk));
        checks.push(doctor::processes_check(&self.list_processes().await));
        checks.push(doctor::forge_cache_check(omabot_forge::cache_stats()));
        checks.push(doctor::keep_awake_check(
            &self.awake.status(),
            doctor::inhibit_probe(&self.config.keep_awake).await,
        ));
        // Rondas de los bots (#219): solo lo guardado.
        checks.push(self.round_doctor_check());
        checks.push(self.brief_doctor_check());
        DoctorReport {
            front_engine,
            ..DoctorReport::new(checks)
        }
    }

    async fn doctor_forges(&self, bots: &[Bot], include_accounts: bool) -> Vec<DoctorCheck> {
        let stored = self.dbx(|s| s.list_plugins()).unwrap_or_default();
        if stored.is_empty() {
            return vec![doctor::no_forge_check()];
        }
        let deadline = Instant::now() + FORGE_REPORT_TIMEOUT;
        let mut checks = Vec::new();
        for batch in stored.chunks(4) {
            let mut probes = Vec::new();
            for plugin in batch {
                probes.push(self.doctor_plugin(plugin, bots, include_accounts, deadline));
            }
            checks.extend(join_all(probes).await.into_iter().flatten());
        }
        checks
    }

    async fn doctor_plugin(
        &self,
        p: &StoredPlugin,
        bots: &[Bot],
        include_accounts: bool,
        deadline: Instant,
    ) -> Vec<DoctorCheck> {
        let cap = plugin_capability(&p.plugin.id);
        let users: Vec<_> = bots
            .iter()
            .filter(|b| b.capabilities.contains(&cap))
            .collect();
        let probe = if p.plugin.enabled {
            self.doctor_forge_probe(p, p.secret_refs.get(plugins::TOKEN), false, deadline)
                .await
        } else {
            ForgeProbe::Disabled
        };
        let mut checks = Vec::new();
        if include_accounts {
            let common = forge_identity(&probe);
            for batch in users.chunks(8) {
                let mut probes = Vec::new();
                for bot in batch {
                    probes.push(self.doctor_forge_account(p, bot, common, deadline));
                }
                checks.extend(join_all(probes).await);
            }
        }
        checks.insert(
            0,
            doctor::forge_check(
                &p.plugin.id,
                &p.plugin.display_name,
                users.len(),
                probe,
                |t| self.shareable(t),
            ),
        );
        checks
    }

    async fn doctor_forge_account(
        &self,
        p: &StoredPlugin,
        bot: &Bot,
        common: Option<&str>,
        deadline: Instant,
    ) -> DoctorCheck {
        let personal = Self::personal_forge_reference(p, bot.id);
        let personal_probe;
        let (origin, who) = match personal {
            Some(reference) if p.plugin.enabled => {
                personal_probe = self
                    .doctor_forge_probe(p, Some(reference), true, deadline)
                    .await;
                ("propia", forge_identity(&personal_probe))
            }
            Some(_) => ("propia", None),
            None => ("general", common),
        };
        let (status, result) = if let Some(who) = who {
            (DoctorStatus::Ok, format!("@{who}; whoami responde"))
        } else if p.plugin.enabled {
            (
                DoctorStatus::Warning,
                "cuenta sin verificar; whoami no confirmado".into(),
            )
        } else {
            (
                DoctorStatus::Unavailable,
                "cuenta sin verificar; forja desactivada".into(),
            )
        };
        doctor::check(
            &format!("{DOCTOR_FORGE_ACCOUNT_PREFIX}{}.{}", p.plugin.id, bot.id),
            status,
            false,
            self.shareable(&format!(
                "{} · {} · cuenta {origin}: {result}.",
                bot.name, p.plugin.display_name
            )),
            None,
        )
    }

    /// La respuesta remota y los errores del llavero son datos no fiables. No se registran
    /// ni se devuelven tal cual, aunque el servidor los rellene con la credencial.
    async fn doctor_forge_probe(
        &self,
        stored: &StoredPlugin,
        reference: Option<&String>,
        personal: bool,
        deadline: Instant,
    ) -> ForgeProbe {
        let fail = |detail: &str| {
            ForgeProbe::Tested(ConnectionTest {
                ok: false,
                detail: detail.into(),
                identity: None,
                models: Vec::new(),
            })
        };
        let Some(reference) = reference.cloned() else {
            return ForgeProbe::MissingToken;
        };
        if Instant::now() >= deadline {
            return fail("se agotó el plazo del diagnóstico de forjas");
        }
        let run = async {
            let secrets = self.secrets.clone();
            let token = match tokio::task::spawn_blocking(move || secrets.get(&reference)).await {
                Ok(Ok(Some(token))) => token,
                Ok(Ok(None)) => return ForgeProbe::MissingToken,
                _ => return fail("no se pudo leer la credencial del llavero"),
            };
            self.timeline.remember_secret(&token);
            let p = &stored.plugin;
            let (ok, identity) = if personal {
                match plugins::build_forge(p.kind, &p.config, &token) {
                    Ok(forge) => match forge.whoami().await {
                        Ok(account) => (true, Some(account.login)),
                        Err(_) => (false, None),
                    },
                    Err(_) => (false, None),
                }
            } else {
                // Mantener la comprobación general de acceso al repo para tokens sin read:user.
                let result = plugins::test(p.kind, &p.config, &token).await;
                (result.ok, result.identity)
            };
            let identity = identity.map(|who| {
                let who = if token.is_empty() {
                    who
                } else {
                    who.replace(&token, crate::redact::MARK)
                };
                let mut who = self.shareable(&who);
                for reference in stored.secret_refs.values() {
                    who = who.replace(reference, crate::redact::MARK);
                }
                who.chars().filter(|c| !c.is_control()).take(120).collect()
            });
            if ok {
                ForgeProbe::Tested(ConnectionTest {
                    ok,
                    detail: String::new(),
                    identity,
                    models: Vec::new(),
                })
            } else {
                fail("la forja no pudo verificar la conexión")
            }
        };
        tokio::time::timeout_at(deadline.min(Instant::now() + FORGE_TIMEOUT), run)
            .await
            .unwrap_or_else(|_| fail("la forja no respondió a tiempo"))
    }

    pub(crate) async fn bug_report(
        &self,
        log_lines: Option<u32>,
    ) -> Result<BugReportData, Failure> {
        let n = log_lines
            .unwrap_or(DEFAULT_BUGREPORT_LOG_LINES)
            .min(MAX_BUGREPORT_LOG_LINES) as usize;
        let (log_source, lines) = recent_log(n).await;
        let bots = self.dbx(|s| s.list_bots())?;
        let errors = self.dbx(|s| s.recent_timeline_errors(BUGREPORT_ERRORS))?;
        let recent_errors = errors
            .into_iter()
            .filter_map(|e| match e.item {
                omabot_proto::TimelineItem::Error { message } => Some(BugReportError {
                    ts_ms: e.ts_ms,
                    bot: e
                        .bot_id
                        .and_then(|id| bots.iter().find(|b| b.id == id))
                        .map(|b| b.name.clone()),
                    message: self.shareable(&message),
                }),
                _ => None,
            })
            .collect();
        Ok(BugReportData {
            daemon_version: DAEMON_VERSION.to_owned(),
            protocol_version: PROTOCOL_VERSION,
            schema_version: self.dbx(|s| s.schema_version())?,
            latest_schema_version: omabot_store::latest_schema_version(),
            default_engine: self.config.default_engine.clone(),
            log_source: log_source.into(),
            log_lines: lines.iter().map(|l| self.shareable(l)).collect(),
            recent_errors,
        })
    }
}

fn forge_identity(probe: &ForgeProbe) -> Option<&str> {
    match probe {
        ForgeProbe::Tested(result) if result.ok => result.identity.as_deref(),
        _ => None,
    }
}

fn expand_tilde(w: &str) -> PathBuf {
    let w = w.trim();
    match (w.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(w),
    }
}

/// Últimas `n` líneas del log del daemon, del destino que abrió este proceso: archivos o
/// journald. Sin log iniciado (tests) o solo con stderr, `none`.
async fn recent_log(n: usize) -> (&'static str, Vec<String>) {
    let Some(sink) = logging::sink_status() else {
        return ("none", Vec::new());
    };
    if sink.file
        && let Some(dir) = logging::default_log_dir()
    {
        let lines = tokio::task::spawn_blocking(move || logging::tail_log_files(&dir, n))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        return ("file", lines);
    }
    if sink.journal {
        // Como servicio de usuario va al journal del usuario; lanzado a mano, puede acabar
        // en el del sistema.
        let mut lines = journal_tail(n, true).await.unwrap_or_default();
        if lines.is_empty() {
            lines = journal_tail(n, false).await.unwrap_or_default();
        }
        return ("journal", lines);
    }
    ("none", Vec::new())
}

/// `journalctl [--user] -t omabotd -n N`, con plazo. `None` si no se pudo.
async fn journal_tail(n: usize, user: bool) -> Option<Vec<String>> {
    let mut cmd = tokio::process::Command::new("journalctl");
    if user {
        cmd.arg("--user");
    }
    cmd.args([
        "-t",
        logging::SYSLOG_IDENTIFIER,
        "-n",
        &n.to_string(),
        "-o",
        "short-iso",
        "--no-pager",
        "-q",
    ])
    .current_dir(Path::new("/"))
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    let out = tokio::time::timeout(JOURNAL_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use omabot_proto::DoctorStatus;

    use super::*;

    #[tokio::test]
    async fn doctor_with_doubles_reports_stable_ids() {
        let hub = Hub::for_tests();
        let report = hub.doctor_report(false).await;
        let ids: Vec<&str> = report.checks.iter().map(|c| c.id.as_str()).collect();
        for id in [
            "data_dir",
            "database",
            "engine.default",
            "forge",
            "log",
            "git",
            "service.tools",
            "rounds",
        ] {
            assert!(ids.contains(&id), "falta {id} en {ids:?}");
        }
        let db = report.checks.iter().find(|c| c.id == "database").unwrap();
        assert_eq!(db.status, DoctorStatus::Ok);
        // Sin log iniciado en tests.
        let log = report.checks.iter().find(|c| c.id == "log").unwrap();
        assert_eq!(log.status, DoctorStatus::Unavailable);
        // Ningún bot usa los motores reales: nunca son críticos aquí.
        assert!(
            report
                .checks
                .iter()
                .filter(|c| c.id.starts_with("engine."))
                .all(|c| !c.critical || c.id == "engine.default")
        );
    }

    #[tokio::test]
    async fn doctor_names_the_front_bot_engine_without_secrets_or_urls() {
        use omabot_proto::{DoctorModelStatus, EngineEntry, EngineStatus, ModelEntry};

        let hub = Hub::for_tests();
        let mut bot = hub.dbx(|s| s.create_bot("Ficticio", "ollama")).unwrap();
        hub.dbx(|s| s.set_front(bot.id)).unwrap();
        let front = hub.doctor_report(false).await.front_engine.unwrap();
        assert_eq!(
            (front.bot.as_str(), front.engine.as_str()),
            ("Ficticio", "ollama")
        );

        let mut entries: Vec<EngineEntry> = hub.catalog.entries(&[], &[]);
        let probe = |bot: &Bot, entries: &[EngineEntry]| {
            doctor::front_engine(bot, &bot.engine, entries, str::to_owned)
        };
        let ollama = entries.iter().position(|e| e.id == "ollama").unwrap();
        assert_eq!(probe(&bot, &entries).model, DoctorModelStatus::NotSelected);
        entries[ollama].status = EngineStatus::Ready;
        assert_eq!(probe(&bot, &entries).model, DoctorModelStatus::NotAvailable);
        entries[ollama].models.push(ModelEntry {
            id: "demo:latest".into(),
            display_name: "Demo".into(),
        });
        assert_eq!(probe(&bot, &entries).model, DoctorModelStatus::NotSelected);
        for (model, expected) in [
            ("demo", DoctorModelStatus::Selected),
            ("demo:latest", DoctorModelStatus::Selected),
            ("otro", DoctorModelStatus::NotAvailable),
        ] {
            bot.model = Some(model.into());
            assert_eq!(probe(&bot, &entries).model, expected, "{model}");
        }
        assert!(!probe(&bot, &entries).uses_keyring);
        entries[ollama].status = EngineStatus::Broken {
            detail: "http://servidor-ficticio:1/v1".into(),
        };
        let broken = serde_json::to_string(&probe(&bot, &entries)).unwrap();
        assert!(!broken.contains("servidor-ficticio"), "{broken}");

        bot.engine = "openai".into();
        let openai = probe(&bot, &entries);
        assert!(openai.uses_keyring);
        assert_eq!(openai.status, EngineStatus::NeedsApiKey);
        bot.engine = "desconocido".into();
        assert_eq!(probe(&bot, &entries).status, EngineStatus::NotInstalled);
    }

    #[tokio::test]
    async fn doctor_reports_bots_sleeping_on_a_usage_limit() {
        let hub = Hub::for_tests();
        let bot = hub.dbx(|s| s.create_bot("Dormilón", "claude")).unwrap();
        hub.set_state(bot.id, omabot_proto::BotState::Sleeping);
        let report = hub.doctor_report(false).await;
        let c = report
            .checks
            .iter()
            .find(|c| c.id == "engine.claude.usage_limit")
            .expect("usage_limit");
        assert!(c.detail.contains("Dormilón"), "{}", c.detail);
        assert_eq!(c.status, DoctorStatus::Warning);
    }

    #[tokio::test]
    async fn bug_report_redacts_recent_errors() {
        let hub = Hub::for_tests();
        let bot = hub.dbx(|s| s.create_bot("Rompe", "fake")).unwrap();
        let fake = concat!("ghp_", "abcdefghij0123456789", "ABCDEFGHIJ");
        let item = omabot_proto::TimelineItem::Error {
            message: format!("falló con {fake}"),
        };
        hub.dbx(|s| s.insert_timeline(1, Some(bot.id), None, None, &item))
            .unwrap();
        let data = hub.bug_report(Some(10)).await.unwrap();
        assert_eq!(data.log_source, "none");
        assert_eq!(data.recent_errors.len(), 1);
        assert_eq!(data.recent_errors[0].bot.as_deref(), Some("Rompe"));
        assert!(!data.recent_errors[0].message.contains(fake));
        assert!(data.recent_errors[0].message.contains("[redactado]"));
        assert_eq!(data.schema_version, data.latest_schema_version);
    }
}
