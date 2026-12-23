//! Admisión de compilaciones según memoria disponible y PSI de Linux (#456).

use std::path::Path;

use omabot_proto::{
    CheckSettings, CheckSettingsLimits, CheckSettingsPatch, CheckWhere, ErrorCode, PluginConfig,
    Task,
};
use omabot_store::Store;

use super::{Failure, Hub, bad, lock};
use crate::config::CheckConfig;

pub(super) const SETTING: &str = "check_pressure";

pub(super) struct CheckPressure {
    pub min_mem_mb: u64,
    pub pressure: bool,
    pub memory_avg10: f64,
    pub cpu_avg10: f64,
}

impl Default for CheckPressure {
    fn default() -> Self {
        Self {
            min_mem_mb: 4096,
            pressure: true,
            memory_avg10: 10.0,
            cpu_avg10: 25.0,
        }
    }
}

fn saved(store: &Store) -> CheckSettingsPatch {
    store
        .get_setting(SETTING)
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default()
}

fn limits(cpus: usize, meminfo: &str) -> CheckSettingsLimits {
    CheckSettingsLimits {
        parallel: (cpus / 2).clamp(1, 4),
        jobs: cpus.max(1),
        // 80 % de MemTotal: deja margen para que la cola pueda volver a admitir.
        min_mem_mb: memory_kib(meminfo, "MemTotal:").unwrap_or(0) / 1280,
    }
}

pub(super) fn operating_limits() -> CheckSettingsLimits {
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    limits(
        cpus,
        &std::fs::read_to_string("/proc/meminfo").unwrap_or_default(),
    )
}

fn chosen_parallel(config: &CheckConfig, settings: &CheckSettingsPatch, max: usize) -> usize {
    settings
        .parallel
        .filter(|&n| !config.parallel_from_env && n > 0)
        .map(|n| n.min(max))
        .unwrap_or(config.parallel)
}

pub(super) fn startup_parallel(
    config: &CheckConfig,
    store: &Store,
    limits: CheckSettingsLimits,
) -> usize {
    chosen_parallel(config, &saved(store), limits.parallel)
}

impl Hub {
    pub(crate) fn checks_in_ci(&self) -> bool {
        self.config
            .checks
            .where_from_env
            .or_else(|| self.saved_check_settings().check_where)
            == Some(CheckWhere::Ci)
    }

    pub(crate) fn pr_unverified(&self, task: &Task) -> bool {
        self.pr_mode_is(task, "unverified")
    }

    pub(super) fn needs_full_check(&self, task: &Task) -> bool {
        self.pr_mode_is(task, "local_pending")
    }

    pub(crate) fn require_full_check(&self, task: &Task, number: u64) -> Result<(), Failure> {
        self.dbx(|s| s.put_setting(&pr_where_key(task, number), "local_pending"))?;
        self.forge_wake.notify_one();
        Ok(())
    }

    fn pr_mode_is(&self, task: &Task, mode: &str) -> bool {
        task.pr_number.is_some_and(|number| {
            self.db(|s| s.get_setting(&pr_where_key(task, number)))
                .ok()
                .flatten()
                .as_deref()
                == Some(mode)
        })
    }

    pub(crate) fn checks_in_ci_for(&self, task: &Task) -> bool {
        let Some(number) = task.pr_number else {
            // Hasta abrir un PR no hay un circuito acreditado. El histórico no
            // puede convertir un control anterior a la apertura en ligero.
            return false;
        };
        let saved = self
            .db(|s| s.get_setting(&pr_where_key(task, number)))
            .ok()
            .flatten();
        match saved.as_deref() {
            Some("ci" | "unverified") => true,
            Some("local" | "local_pending") => false,
            _ => {
                self.is_ci_managed(task, number)
                    || self.config.checks.where_from_env == Some(CheckWhere::Ci)
            }
        }
    }

    pub(crate) fn record_pr_check_where(
        &self,
        task: &Task,
        number: u64,
        ci: Option<bool>,
    ) -> Result<(), Failure> {
        let mode = match ci {
            Some(true) => "ci",
            Some(false) => "local",
            None => "unverified",
        };
        self.dbx(|s| s.put_setting(&pr_where_key(task, number), mode))?;
        if ci != Some(false) {
            self.forge_wake.notify_one();
        }
        Ok(())
    }

    fn ci_available(&self) -> bool {
        self.db(|s| {
            for entry in s.list_plugins()? {
                if entry.plugin.enabled {
                    let Some(observation) = s.get_setting(&ci_observation_key(&entry.plugin.id))?
                    else {
                        continue;
                    };
                    if ci_observation_matches(&entry.plugin, &observation) {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
        .unwrap_or(false)
    }

    pub(in crate::hub) fn observe_check_provider(
        &self,
        plugin: &omabot_proto::Plugin,
        pr: &omabot_forge::PullRequest,
    ) {
        if matches!(
            pr.ci_status,
            Some(
                omabot_forge::CiStatus::Success
                    | omabot_forge::CiStatus::Pending
                    | omabot_forge::CiStatus::Failure
            )
        ) {
            self.note_ci_provider(plugin);
        }
    }

    pub(crate) fn note_ci_provider(&self, plugin: &omabot_proto::Plugin) {
        let _ = self.db(|s| {
            let Some(current) = s.get_plugin(&plugin.id)? else {
                return Ok(());
            };
            let Some(endpoint) = ci_endpoint(plugin) else {
                return Ok(());
            };
            let key = ci_observation_key(&plugin.id);
            if ci_endpoint(&current.plugin).as_deref() == Some(endpoint.as_str())
                && s.get_setting(&key)?.as_deref() != Some(endpoint.as_str())
            {
                s.put_setting(&key, &endpoint)?;
            }
            Ok(())
        });
    }
    fn saved_check_settings(&self) -> CheckSettingsPatch {
        self.db(|s| Ok(saved(s))).unwrap_or_default()
    }

    fn effective_pressure(&self, settings: &CheckSettingsPatch) -> CheckPressure {
        let config = &self.config.checks;
        let defaults = CheckPressure::default();
        CheckPressure {
            min_mem_mb: config
                .min_mem_mb
                .or(settings
                    .min_mem_mb
                    .map(|n| n.min(self.check_limits.min_mem_mb)))
                .unwrap_or(defaults.min_mem_mb),
            pressure: config
                .pressure
                .or(settings.pressure)
                .unwrap_or(defaults.pressure),
            memory_avg10: settings
                .memory_avg10
                .filter(|v| valid_psi(*v))
                .unwrap_or(defaults.memory_avg10),
            cpu_avg10: settings
                .cpu_avg10
                .filter(|v| valid_psi(*v))
                .unwrap_or(defaults.cpu_avg10),
        }
    }

    pub(super) fn check_pressure(&self) -> CheckPressure {
        self.effective_pressure(&self.saved_check_settings())
    }

    fn effective_execution(&self, settings: &CheckSettingsPatch) -> (usize, bool) {
        let config = &self.config.checks;
        let jobs = if config.jobs_from_env {
            config.jobs
        } else {
            settings
                .jobs
                .map(|n| n.min(self.check_limits.jobs))
                .unwrap_or(config.jobs)
        };
        (
            jobs,
            cfg!(target_os = "linux") && settings.low_priority.unwrap_or(true),
        )
    }

    pub(super) fn check_execution(&self) -> (usize, bool) {
        self.effective_execution(&self.saved_check_settings())
    }

    pub(super) fn check_settings(&self) -> CheckSettings {
        let settings = self.saved_check_settings();
        let config = &self.config.checks;
        let pressure = self.effective_pressure(&settings);
        let (jobs, low_priority) = self.effective_execution(&settings);
        let environment = [
            (config.where_from_env.is_some(), "check_where"),
            (config.parallel_from_env, "parallel"),
            (config.jobs_from_env, "jobs"),
            (config.min_mem_mb.is_some(), "min_mem_mb"),
            (config.pressure.is_some(), "pressure"),
        ]
        .into_iter()
        .filter(|(locked, _)| *locked)
        .map(|(_, name)| name.to_owned())
        .collect();
        CheckSettings {
            check_where: Some(if self.checks_in_ci() {
                CheckWhere::Ci
            } else {
                CheckWhere::Local
            }),
            ci_available: Some(self.ci_available()),
            parallel: chosen_parallel(config, &settings, self.check_limits.parallel),
            running_parallel: self.check_queue.parallel(),
            jobs,
            low_priority,
            min_mem_mb: pressure.min_mem_mb,
            pressure: pressure.pressure,
            memory_avg10: pressure.memory_avg10,
            cpu_avg10: pressure.cpu_avg10,
            linux: cfg!(target_os = "linux"),
            environment,
            limits: self.check_limits,
        }
    }

    pub(super) fn set_check_settings(
        &self,
        changes: CheckSettingsPatch,
    ) -> Result<CheckSettings, Failure> {
        let limits = self.check_limits;
        if changes
            .parallel
            .is_some_and(|n| !(1..=limits.parallel).contains(&n))
        {
            return Err(bad(format!(
                "los controles simultáneos deben estar entre 1 y {}",
                limits.parallel
            )));
        }
        if changes.jobs.is_some_and(|n| n > limits.jobs) {
            return Err(bad(format!(
                "los trabajos de Cargo deben estar entre 0 y {}",
                limits.jobs
            )));
        }
        if changes.min_mem_mb.is_some_and(|n| n > limits.min_mem_mb) {
            return Err(bad(format!(
                "la memoria mínima debe estar entre 0 y {} MiB",
                limits.min_mem_mb
            )));
        }
        if [changes.memory_avg10, changes.cpu_avg10]
            .into_iter()
            .flatten()
            .any(|v| !valid_psi(v))
        {
            return Err(bad("los umbrales de PSI deben estar entre 0 y 100 %"));
        }
        let cfg = &self.config.checks;
        if (changes.check_where.is_some() && cfg.where_from_env.is_some())
            || (changes.parallel.is_some() && cfg.parallel_from_env)
            || (changes.jobs.is_some() && cfg.jobs_from_env)
            || (changes.min_mem_mb.is_some() && cfg.min_mem_mb.is_some())
            || (changes.pressure.is_some() && cfg.pressure.is_some())
        {
            return Err(bad(
                "no se puede cambiar un ajuste fijado por una variable de entorno",
            ));
        }
        let _guard = lock(&self.config_lock);
        if changes.check_where == Some(CheckWhere::Ci) && !self.ci_available() {
            return Err(bad("ninguna forja activa ha informado de controles de CI"));
        }
        let current = self.saved_check_settings();
        let merged = CheckSettingsPatch {
            check_where: changes.check_where.or(current.check_where),
            parallel: changes.parallel.or(current.parallel),
            jobs: changes.jobs.or(current.jobs),
            low_priority: changes.low_priority.or(current.low_priority),
            min_mem_mb: changes.min_mem_mb.or(current.min_mem_mb),
            pressure: changes.pressure.or(current.pressure),
            memory_avg10: changes.memory_avg10.or(current.memory_avg10),
            cpu_avg10: changes.cpu_avg10.or(current.cpu_avg10),
        };
        let json = serde_json::to_string(&merged).map_err(|e| {
            (
                ErrorCode::Internal,
                format!("no se pudo guardar la configuración: {e}"),
            )
        })?;
        self.dbx(|s| s.put_setting(SETTING, &json))?;
        if changes.check_where == Some(CheckWhere::Ci) {
            self.forge_wake.notify_one();
        }
        Ok(self.check_settings())
    }
}

fn pr_where_key(task: &Task, number: u64) -> String {
    format!("checks-where:{}:{number}", task.id)
}

pub(super) fn ci_observation_key(plugin: &str) -> String {
    format!("checks-ci-endpoint:{plugin}")
}

fn ci_endpoint(plugin: &omabot_proto::Plugin) -> Option<String> {
    super::plugins::destination_identity(plugin.kind, &plugin.config)
}

fn ci_observation_matches(plugin: &omabot_proto::Plugin, observation: &str) -> bool {
    if ci_endpoint(plugin).as_deref() == Some(observation) {
        return true;
    }
    // Antes de la identidad normalizada se guardaban el tipo y el base_url sin normalizar.
    let Ok((kind, base_url)) = serde_json::from_str::<(String, Option<String>)>(observation) else {
        return false;
    };
    if kind != plugin.kind.as_str() {
        return false;
    }
    let old_config = PluginConfig {
        base_url,
        ..Default::default()
    };
    super::plugins::same_destination((plugin.kind, &plugin.config), (plugin.kind, &old_config))
}

fn valid_psi(value: f64) -> bool {
    (0.0..=100.0).contains(&value)
}

impl CheckPressure {
    /// Si una métrica no existe o no se puede leer, las demás siguen aplicándose.
    pub(super) fn allows(&self, proc: &Path) -> bool {
        if self.min_mem_mb != 0
            && std::fs::read_to_string(proc.join("meminfo"))
                .ok()
                .and_then(|s| memory_kib(&s, "MemAvailable:"))
                .is_some_and(|kib| kib / 1024 < self.min_mem_mb)
        {
            return false;
        }
        !self.pressure
            || [("memory", self.memory_avg10), ("cpu", self.cpu_avg10)]
                .into_iter()
                .all(|(file, limit)| {
                    !std::fs::read_to_string(proc.join("pressure").join(file))
                        .ok()
                        .and_then(|s| some_avg10(&s))
                        .is_some_and(|avg| avg > limit)
                })
    }
}

fn memory_kib(input: &str, field: &str) -> Option<u64> {
    let line = input.lines().find_map(|s| s.strip_prefix(field))?;
    let mut fields = line.split_whitespace();
    let value = fields.next()?.parse().ok()?;
    (fields.next()? == "kB").then_some(value)
}

fn some_avg10(input: &str) -> Option<f64> {
    let line = input.lines().find_map(|s| s.strip_prefix("some "))?;
    let value: f64 = line
        .split_whitespace()
        .find_map(|s| s.strip_prefix("avg10="))?
        .parse()
        .ok()?;
    (value.is_finite() && (0.0..=100.0).contains(&value)).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_proto::{Reply, Request};

    #[tokio::test]
    async fn settings_apply_to_admission_and_execution_but_parallel_waits_for_restart() {
        let hub = Hub::for_tests_with(|cfg| {
            cfg.checks.parallel = 2;
            cfg.checks.min_mem_mb = None;
            cfg.checks.pressure = None;
        });
        let Reply::Status {
            check_settings: Some(initial),
            ..
        } = hub.handle(Request::Status).await.0
        else {
            panic!("falta la capacidad de configurar la cola");
        };
        let Reply::CheckSettings { settings: updated } = hub
            .handle(Request::SetCheckSettings {
                settings: CheckSettingsPatch {
                    parallel: Some(1),
                    jobs: Some(0),
                    low_priority: Some(false),
                    min_mem_mb: Some(initial.limits.min_mem_mb.min(1536)),
                    memory_avg10: Some(2.5),
                    ..Default::default()
                },
            })
            .await
            .0
        else {
            panic!("no se guardaron los ajustes");
        };
        assert_eq!(updated.running_parallel, initial.running_parallel);
        assert_eq!(updated.parallel, 1);
        assert_eq!(hub.check_execution(), (0, false));
        assert_eq!(
            hub.check_pressure().min_mem_mb,
            initial.limits.min_mem_mb.min(1536)
        );
        assert_eq!(hub.check_pressure().memory_avg10, 2.5);
        assert_eq!(hub.check_pressure().cpu_avg10, initial.cpu_avg10);
        assert_eq!(
            hub.db(|s| Ok(startup_parallel(&hub.config.checks, s, hub.check_limits)))
                .unwrap(),
            updated.parallel,
        );
        assert!(
            hub.set_check_settings(CheckSettingsPatch {
                cpu_avg10: Some(101.0),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            hub.set_check_settings(CheckSettingsPatch {
                parallel: Some(0),
                ..Default::default()
            })
            .is_err()
        );
        assert_eq!(hub.check_settings(), updated);
    }

    #[test]
    fn limits_leave_headroom_and_keep_zero_available() {
        assert_eq!(
            limits(16, "MemTotal: 10485760 kB\n"),
            CheckSettingsLimits {
                parallel: 4,
                jobs: 16,
                min_mem_mb: 8192
            },
        );
        assert_eq!(limits(1, "").parallel, 1);
        assert_eq!(limits(1, "").jobs, 1);
        assert_eq!(limits(1, "").min_mem_mb, 0);
    }

    #[tokio::test]
    async fn out_of_range_settings_do_not_persist_any_part_of_the_patch() {
        let hub = Hub::for_tests_with(|cfg| cfg.checks.min_mem_mb = None);
        hub.set_check_settings(CheckSettingsPatch {
            parallel: Some(1),
            jobs: Some(0),
            min_mem_mb: Some(0),
            ..Default::default()
        })
        .unwrap();
        let before = hub.db(|s| s.get_setting(SETTING)).unwrap();
        let limits = hub.check_limits;
        for mut patch in [
            CheckSettingsPatch {
                parallel: Some(limits.parallel + 1),
                ..Default::default()
            },
            CheckSettingsPatch {
                jobs: Some(limits.jobs + 1),
                ..Default::default()
            },
            CheckSettingsPatch {
                min_mem_mb: Some(limits.min_mem_mb + 1),
                ..Default::default()
            },
        ] {
            patch.cpu_avg10 = Some(12.0);
            assert!(hub.set_check_settings(patch).is_err());
            assert_eq!(hub.db(|s| s.get_setting(SETTING)).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn environment_wins_without_losing_existing_pressure_settings() {
        let hub = Hub::for_tests_with(|cfg| {
            cfg.checks.where_from_env = Some(CheckWhere::Ci);
            cfg.checks.parallel_from_env = true;
            cfg.checks.jobs_from_env = true;
            cfg.checks.jobs = 3;
        });
        hub.db(|s| s.put_setting(SETTING, r#"{"parallel":4,"jobs":7,"memory_avg10":12}"#))
            .unwrap();
        let settings = hub.check_settings();
        assert_eq!(settings.check_where, Some(CheckWhere::Ci));
        assert!(
            settings
                .environment
                .iter()
                .any(|field| field == "check_where")
        );
        assert!(
            hub.set_check_settings(CheckSettingsPatch {
                check_where: Some(CheckWhere::Local),
                ..Default::default()
            })
            .is_err()
        );
        assert_eq!(settings.parallel, hub.config.checks.parallel);
        assert_eq!(settings.jobs, 3);
        assert_eq!(settings.memory_avg10, 12.0);
        assert!(settings.environment.iter().any(|name| name == "jobs"));
        assert!(
            hub.set_check_settings(CheckSettingsPatch {
                jobs: Some(5),
                cpu_avg10: Some(3.0),
                ..Default::default()
            })
            .is_err()
        );
        assert_eq!(hub.check_settings(), settings);
    }
}
