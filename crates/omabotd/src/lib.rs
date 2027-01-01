//! omabotd: el daemon de omaBOT.
//!
//! Escucha en un socket Unix local con el protocolo de `omabot-proto`, guarda todo en
//! `omabot-store` y ejecuta los turnos de los bots con `omabot-engines`.
//!
//! Uso como biblioteca (tests de integración, o embebido en otra app):
//!
//! ```no_run
//! # async fn f() -> anyhow::Result<()> {
//! let daemon = omabotd::Daemon::bind(omabotd::Config::from_env()?)?;
//! daemon.serve(async { let _ = tokio::signal::ctrl_c().await; }).await
//! # }
//! ```

#[allow(dead_code)]
pub mod activecampaign;
mod anchored;
pub mod asana;
mod assign;
mod attachments;
pub mod awake;
#[cfg(test)]
mod bitwarden_contract_tests;
pub mod brevo;
mod brief;
pub mod calendar;
pub mod calendly;
#[cfg(target_os = "linux")]
mod check_target;
mod checkpoints;
pub mod clickup;
pub mod config;
#[cfg(target_os = "linux")]
mod confine;
pub mod crash;
mod devgit;
mod diffnotes;
mod disk;
mod doctor;
pub mod dropbox;
pub mod email;
mod engines;
mod floor;
pub mod freshdesk;
pub mod gateway;
pub mod google_calendar;
mod hub;
mod human_act;
mod identity;
mod injection;
pub mod intercom;
pub mod local_ranges;
pub mod logging;
mod loopguard;
pub mod mailchimp;
#[cfg(test)]
mod mailchimp_contract_tests;
pub mod mattermost;
pub mod mcp;
pub mod mcp_policy;
mod memory;
pub mod microsoft_todo;
pub mod morning;
mod ntfy;
#[cfg(target_os = "linux")]
mod outside_run;
mod password_manager;
mod peer_process;
pub mod pipedrive;
mod plugins;
mod procs;
pub mod profile_isolation;
mod project;
mod prompts;
mod protected;
mod redact;
mod review_rules;
mod rounds;
mod routines;
mod safegit;
mod schema;
mod secrets;
mod server;
#[cfg(all(test, target_os = "linux"))]
mod service_test;
mod service_view;
pub mod shopify;
pub mod signal;
mod silence;
mod skills;
pub mod startup_profile;
mod templates;
#[cfg(test)]
mod test_scripts;
pub mod ticketing;
mod tidy;
mod timeline;
pub mod todoist;
mod tools;
mod usage;
pub mod vcard_local;
pub mod woocommerce;
pub mod worktrees;
pub mod wtsetup;
pub mod zendesk;
pub mod zoho_crm;
pub mod zoom;

pub use awake::KeepAwakeConfig;
pub use checkpoints::CheckpointPolicy;
pub use config::{Config, DEFAULT_REPLAY_LIMIT, InterruptedTasks, NoticeTurns, SecretsBackend};
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use confine::{probe as confined_probe, serve_confined_run, tickets as confined_tickets};
pub use hub::DAEMON_VERSION;
#[cfg(target_os = "linux")]
pub use hub::engine_landlock_enabled;
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use outside_run::serve_outside_run;
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use peer_process::serve_peer_images;
pub use plugins::ForgeFactory;
#[doc(hidden)]
pub use secrets::MemoryStore;
#[cfg(target_os = "linux")]
pub use server::reserve_installation_profile;
pub use server::{Daemon, StartupReload};
#[cfg(target_os = "linux")]
#[doc(hidden)]
pub use tools::dev::run_confined_check;
pub use tools::{ToolSession, ToolSessions};
