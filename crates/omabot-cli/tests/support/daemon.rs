use std::path::{Path, PathBuf};
use std::time::Duration;

use omabotd::{Config, Daemon, NoticeTurns, SecretsBackend, config::BriefSettings};

/// Abre una instancia de pruebas sin leer la configuración del usuario.
pub fn bind_fake(dir: &Path, socket: PathBuf) -> Daemon {
    Daemon::bind(Config {
        socket_path: socket,
        data_dir: dir.join("data"),
        default_engine: "fake".into(),
        detect_engines_at_startup: false,
        claude: Default::default(),
        fake_delay: Duration::ZERO,
        secrets: SecretsBackend::Memory,
        replay_limit: omabotd::DEFAULT_REPLAY_LIMIT,
        history_limit: omabot_proto::DEFAULT_HISTORY_LIMIT,
        events_limit: omabot_proto::DEFAULT_EVENTS_LIMIT,
        max_attachment_bytes: omabot_proto::DEFAULT_MAX_ATTACHMENT_BYTES,
        max_line: omabot_proto::DEFAULT_MAX_LINE,
        pr_sync_interval: None,
        notice_turns: NoticeTurns::None,
        reaction_turns: false,
        idle_sleep_min: omabotd::config::DEFAULT_IDLE_SLEEP_MIN,
        dev_check_attempts: omabotd::config::DEFAULT_DEV_CHECK_ATTEMPTS,
        turn_limits: Default::default(),
        checks: Default::default(),
        checkpoint: Default::default(),
        shutdown_grace: Duration::ZERO,
        interrupted_tasks: Default::default(),
        usage_limit: Default::default(),
        stall: Default::default(),
        acp: None,
        keep_awake: Default::default(),
        skill_dirs: Vec::new(),
        brief: BriefSettings {
            off: true,
            ..Default::default()
        },
        unattended: Default::default(),
        utility_engine: None,
        welcome_enabled: true,
        autonomy_preview: false,
        gateways: Default::default(),
    })
    .expect("no se pudo abrir el daemon aislado")
}
