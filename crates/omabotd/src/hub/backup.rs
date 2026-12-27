//! Copia diaria de la base (#1650): cuándo se hace y qué se cuenta de ella.
//!
//! La copia está en [`omabot_store::daily`]. Aquí solo se decide el momento: cada hora se mira si
//! falta la de hoy, y se hace en un hilo aparte y con otra conexión, sin el cerrojo del almacén.
//! No usa ningún motor. Si falla se reintenta a la hora siguiente; la bandeja avisa cuando la
//! última copia buena tiene ya [`STALE_MS`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use omabot_proto::{AttentionItem, AttentionKind, BackupStatus, Urgency, now_ms};
use omabot_store::daily::{self, Cancel, DailyError, Fingerprint, Outcome, Pinned};

use super::{Hub, lock};

/// `off` apaga la copia diaria.
const ENV_BACKUP: &str = "OMABOT_BACKUP";
/// Primera mirada tras arrancar, con el arranque ya asentado.
const FIRST_CHECK: Duration = Duration::from_secs(5 * 60);
const EVERY: Duration = Duration::from_secs(60 * 60);
/// Sin una copia buena desde hace tanto, un fallo llega a la bandeja.
const STALE_MS: i64 = 3 * 24 * 60 * 60 * 1000;
/// `source` del aviso en la bandeja.
const ATTENTION_SOURCE: &str = "backup";

#[derive(Default)]
pub(crate) struct BackupState {
    /// Último fallo sin resolver, y desde cuándo no hay copia.
    failing: Mutex<Option<Failing>>,
    /// Cómo estaba la base al hacer la última copia de esta ejecución.
    copied: Mutex<Option<Fingerprint>>,
    /// La carpeta de datos fijada al arrancar: las copias van siempre a ella.
    pinned: OnceLock<Pinned>,
}

#[derive(Clone)]
struct Failing {
    error: String,
    no_space: bool,
    /// Parece que la base está dañada: no se espera para avisar.
    damaged: bool,
    last: Last,
    /// Desde cuándo falta: la última copia o, sin ninguna, la instalación.
    since: i64,
}

/// La última copia buena, según lo que se ve en la carpeta.
#[derive(Clone, Copy)]
enum Last {
    None,
    At(i64),
    /// Hay copias, pero todas con una fecha que aún no ha llegado.
    Future,
    Unreadable,
}

/// Al soltarse (el daemon se apaga) corta la copia en marcha.
struct CancelOnDrop(Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn enabled() -> bool {
    !std::env::var(ENV_BACKUP).is_ok_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

impl Hub {
    pub(crate) fn spawn_backup_watch(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        if !enabled() {
            tracing::info!("copia diaria apagada ({ENV_BACKUP}=off)");
            return None;
        }
        if let Err(error) = self.pinned() {
            tracing::warn!("no se fija la carpeta de datos para la copia diaria: {error:?}");
        }
        let hub = self.clone();
        Some(tokio::spawn(async move {
            let mut tick =
                tokio::time::interval_at(tokio::time::Instant::now() + FIRST_CHECK, EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let zone = jiff::tz::TimeZone::system();
                let today = crate::usage::local_day(now_ms(), &zone);
                hub.daily_backup(&today, daily::RESERVE_BYTES).await;
            }
        }))
    }

    /// La carpeta de datos tal como estaba al arrancar. Si no se pudo fijar, se reintenta la
    /// vez siguiente (y el fallo llega como una copia fallida).
    fn pinned(&self) -> Result<Pinned, DailyError> {
        if let Some(pinned) = self.backup.pinned.get() {
            return Ok(pinned.clone());
        }
        let pinned = Pinned::pin(&self.config.data_dir)?;
        Ok(self.backup.pinned.get_or_init(|| pinned).clone())
    }

    /// Dónde está la base que copia el daemon; si no se pudo fijar, la configurada.
    fn copy_root(&self) -> PathBuf {
        self.pinned().map_or_else(
            |_| self.config.data_dir.clone(),
            |pinned| pinned.root().to_path_buf(),
        )
    }

    /// Hace la copia de `day` si falta y la base ha cambiado desde la anterior.
    async fn daily_backup(&self, day: &str, reserve: u64) {
        let (pinned, day) = (self.pinned(), day.to_owned());
        let before = lock(&self.backup.copied).clone();
        let cancel = Cancel::default();
        let _guard = CancelOnDrop(cancel.clone());
        let started = std::time::Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let pinned = pinned?;
            // Antes de copiar: lo que se escriba mientras tanto cuenta como cambio.
            let now = daily::fingerprint(pinned.root())?;
            if before.as_ref() == Some(&now) {
                return Ok((None, now));
            }
            daily::create(&pinned, &day, reserve, &cancel).map(|outcome| (Some(outcome), now))
        })
        .await
        .unwrap_or(Err(DailyError::Other));
        // El daño no se da por arreglado hasta que una copia salga bien.
        let was_damaged = lock(&self.backup.failing)
            .as_ref()
            .is_some_and(|failing| failing.damaged);
        let failing = match result {
            Ok((Some(Outcome::Done(copy)), fingerprint)) => {
                tracing::info!(
                    bytes = copy.size_bytes,
                    ms = started.elapsed().as_millis() as u64,
                    "copia diaria de la base hecha y comprobada"
                );
                *lock(&self.backup.copied) = Some(fingerprint);
                None
            }
            Ok((Some(Outcome::Busy), _)) | Err(DailyError::Cancelled) => return,
            Ok(_) if was_damaged => return,
            Ok(_) => None,
            Err(error) => {
                tracing::warn!("no se pudo hacer la copia diaria de la base: {error:?}");
                let now = now_ms();
                let last = match daily::list(&self.copy_root()) {
                    Err(_) => Last::Unreadable,
                    Ok(copies) if copies.is_empty() => Last::None,
                    // Una fecha futura no dice cuánto hace.
                    Ok(copies) => copies
                        .iter()
                        .find(|copy| copy.at_ms <= now)
                        .map_or(Last::Future, |copy| Last::At(copy.at_ms)),
                };
                let since = match last {
                    Last::At(at) => at,
                    _ => self.db(|s| s.installation_at_ms()).unwrap_or(now),
                };
                Some(Failing {
                    error: error.to_string(),
                    no_space: matches!(error, DailyError::NoSpace),
                    damaged: was_damaged || error.suggests_damage(),
                    last,
                    since,
                })
            }
        };
        *lock(&self.backup.failing) = failing;
        self.touch_attention();
    }

    /// Lo que se enseña de la copia diaria; `None` si está apagada.
    pub(super) async fn backup_status(&self) -> Option<BackupStatus> {
        if !enabled() {
            return None;
        }
        let root = self.copy_root();
        let copies = tokio::task::spawn_blocking(move || daily::list(&root)).await;
        let (copies, unreadable) = match copies {
            Ok(Ok(copies)) => (copies, None),
            _ => (
                Vec::new(),
                Some("no se puede leer la carpeta de copias".to_owned()),
            ),
        };
        Some(BackupStatus {
            last_at_ms: copies.first().map(|copy| copy.at_ms),
            count: u32::try_from(copies.len()).unwrap_or(u32::MAX),
            total_bytes: copies.iter().map(|copy| copy.size_bytes).sum(),
            error: unreadable.or_else(|| {
                let failing = lock(&self.backup.failing);
                failing.as_ref().map(|failing| failing.error.clone())
            }),
        })
    }

    /// El aviso de la bandeja: si la base parece dañada, enseguida; si no, tras días fallando.
    pub(super) fn backup_attention_item(&self, now: i64) -> Option<AttentionItem> {
        let failing = lock(&self.backup.failing).clone()?;
        // Una fecha posterior a ahora es un reloj mal puesto, no una copia reciente.
        if !failing.damaged && (0..STALE_MS).contains(&(now - failing.since)) {
            return None;
        }
        let title = match failing.last {
            _ if failing.damaged => "La base de datos de omaBOT puede estar dañada".into(),
            Last::At(at) => format!("Sin copia nueva de tus datos desde el {}", date(at)),
            Last::None => "Todavía no hay ninguna copia de tus datos".into(),
            Last::Future => "Sin copia nueva de tus datos".into(),
            Last::Unreadable => "No se pueden leer las copias de tus datos".into(),
        };
        let kind = if failing.damaged {
            "damaged"
        } else {
            "failing"
        };
        let mut item = AttentionItem::new(
            format!("backup_{kind}:{}", failing.since),
            AttentionKind::Other,
            title,
            failing.since,
        );
        item.source = ATTENTION_SOURCE.into();
        let restore;
        let advice = if failing.damaged {
            let copy = match failing.last {
                Last::At(at) => format!("La última copia buena es del {}.", date(at)),
                Last::None => {
                    "No hay copias diarias; mira si hay otra en la carpeta backups.".into()
                }
                Last::Future | Last::Unreadable => {
                    "Mira qué copias hay en la carpeta backups.".into()
                }
            };
            restore = format!(
                "Las copias anteriores no se tocan. {copy} Para omaBOT y sigue «Guardar y recuperar la base de datos» en docs/servicio.md, sin borrar nada."
            );
            &restore
        } else if failing.no_space {
            "Libera espacio y omaBOT lo volverá a intentar en menos de una hora."
        } else {
            "omaBOT sigue funcionando y lo reintenta cada hora. Si no se arregla solo, haz una copia manual (docs/servicio.md) y mira el registro."
        };
        item.detail = Some(format!(
            "La copia diaria está fallando: {}. {advice}",
            failing.error
        ));
        item.urgency = Urgency::High;
        Some(item)
    }
}

/// `22/12/2026`, en la hora local.
fn date(at_ms: i64) -> String {
    jiff::Timestamp::from_millisecond(at_ms)
        .map(|at| {
            at.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%d/%m/%Y")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use omabot_store::Store;

    fn hub() -> Arc<Hub> {
        let dir = Hub::test_tempdir("omabot-copia-");
        let data = dir.path().join("data");
        let hub = Hub::for_tests_in(data.clone(), Store::open(&data).unwrap());
        hub.keep_test_dir(dir);
        hub
    }

    fn copies(hub: &Hub) -> usize {
        daily::list(&hub.config.data_dir).unwrap().len()
    }

    #[tokio::test]
    async fn copies_once_a_day_and_only_after_a_change() {
        let hub = hub();
        let status = hub.backup_status().await.unwrap();
        assert_eq!((status.last_at_ms, status.count), (None, 0));

        hub.daily_backup("2026-01-05", 0).await;
        hub.daily_backup("2026-01-05", 0).await;
        assert_eq!(copies(&hub), 1);
        // Otro día sin nada nuevo que guardar.
        hub.daily_backup("2026-01-06", 0).await;
        assert_eq!(copies(&hub), 1);
        hub.dbx(|s| s.put_setting("prueba", "1")).unwrap();
        hub.daily_backup("2026-01-06", 0).await;
        assert_eq!(copies(&hub), 2);

        let status = hub.check_disk(false).await.backup.unwrap();
        assert_eq!((status.count, status.error), (2, None));
        assert!(status.last_at_ms.is_some() && status.total_bytes > 0);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn the_copy_does_not_need_the_store_lock() {
        let hub = hub();
        let held = lock(&hub.store);
        hub.daily_backup("2026-01-05", 0).await;
        drop(held);
        assert_eq!(copies(&hub), 1);
    }

    /// Cambiar el enlace de la carpeta de datos con el daemon en marcha no desvía la copia: sigue
    /// yendo a la base que el daemon tiene abierta.
    #[tokio::test]
    async fn a_relinked_data_folder_keeps_copying_the_one_in_use() {
        let dir = Hub::test_tempdir("omabot-enlace-");
        let real = dir.path().join("real");
        let fresh = dir.path().join("nueva");
        let link = dir.path().join("datos");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(&fresh).unwrap();
        drop(Store::open(&fresh).unwrap());
        let store = Store::open(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let hub = Hub::for_tests_in(link.clone(), store);
        hub.keep_test_dir(dir);

        hub.daily_backup("2026-01-05", 0).await;
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&fresh, &link).unwrap();
        hub.dbx(|s| s.put_setting("prueba", "1")).unwrap();
        hub.daily_backup("2026-01-06", 0).await;

        assert_eq!(daily::list(&real).unwrap().len(), 2);
        assert_eq!(daily::list(&fresh).unwrap().len(), 0);
        let status = hub.backup_status().await.unwrap();
        assert_eq!((status.count, status.error), (2, None));
    }

    #[tokio::test]
    async fn warns_only_after_days_failing_and_clears_itself() {
        let hub = hub();
        let warning = |now| {
            let (items, _) = hub.attention().unwrap();
            assert!(!items.iter().any(|i| i.source == ATTENTION_SOURCE));
            hub.backup_attention_item(now)
        };
        hub.daily_backup("2026-01-05", 0).await;
        let last = hub.backup_status().await.unwrap().last_at_ms.unwrap();
        hub.dbx(|s| s.put_setting("prueba", "1")).unwrap();

        hub.daily_backup("2026-01-06", u64::MAX).await;
        let status = hub.backup_status().await.unwrap();
        assert_eq!(status.error.as_deref(), Some("no hay sitio en el disco"));
        assert!(warning(last + STALE_MS - 1).is_none());
        let item = warning(last + STALE_MS).unwrap();
        assert!(item.title.starts_with("Sin copia nueva"), "{}", item.title);
        assert!(item.detail.unwrap().contains("Libera espacio"));

        hub.daily_backup("2026-01-06", 0).await;
        assert!(warning(last + 10 * STALE_MS).is_none());
        assert_eq!(copies(&hub), 2);
    }

    #[tokio::test]
    async fn a_damaged_database_warns_at_once_and_points_to_the_last_copy() {
        let hub = hub();
        for n in 0..200 {
            hub.dbx(|s| s.put_setting(&format!("prueba {n}"), &"x".repeat(500)))
                .unwrap();
        }
        hub.daily_backup("2026-01-05", 0).await;
        // Se daña una copia de la base, no la que el almacén tiene abierta.
        let path = hub.config.data_dir.join(omabot_store::DB_FILE);
        let good = hub.config.data_dir.join("buena");
        hub.close_database().await;
        std::fs::copy(&path, &good).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let half = bytes.len() / 2;
        bytes[half..].fill(0x5a);
        std::fs::write(&path, bytes).unwrap();
        hub.daily_backup("2026-01-06", 0).await;

        let item = hub
            .backup_attention_item(now_ms())
            .expect("aviso inmediato");
        assert!(item.title.contains("dañada"), "{}", item.title);
        assert!(
            item.detail
                .unwrap()
                .contains("La última copia buena es del")
        );
        assert_eq!(copies(&hub), 1);

        // Otro fallo posterior no tapa el daño: solo lo quita una copia buena.
        hub.daily_backup("2026-01-06", u64::MAX).await;
        let item = hub.backup_attention_item(now_ms()).expect("sigue dañada");
        assert!(item.title.contains("dañada"), "{}", item.title);

        std::fs::copy(&good, &path).unwrap();
        hub.daily_backup("2026-01-06", 0).await;
        assert!(hub.backup_attention_item(now_ms()).is_none());
    }

    #[tokio::test]
    async fn unreadable_or_future_copies_are_not_reported_as_missing_or_recent() {
        use std::os::unix::fs::PermissionsExt;
        let hub = hub();
        hub.dbx(|s| s.put_setting("installation_at_ms", "0"))
            .unwrap();
        hub.daily_backup("2026-01-05", 0).await;
        let folder = hub.config.data_dir.join("backups/diarias");
        let copy = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(400 * 24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(copy.path())
            .unwrap()
            .set_modified(later)
            .unwrap();
        hub.dbx(|s| s.put_setting("prueba", "1")).unwrap();
        hub.daily_backup("2026-01-06", u64::MAX).await;
        let item = hub.backup_attention_item(now_ms()).expect("no se silencia");
        assert_eq!(item.title, "Sin copia nueva de tus datos");

        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        hub.daily_backup("2026-01-06", 0).await;
        let item = hub.backup_attention_item(now_ms()).unwrap();
        assert_eq!(item.title, "No se pueden leer las copias de tus datos");
        let status = hub.backup_status().await.unwrap();
        assert_eq!(
            status.error.as_deref(),
            Some("no se puede leer la carpeta de copias")
        );
    }

    #[tokio::test]
    async fn a_failure_with_no_copy_reaches_the_inbox() {
        let hub = hub();
        hub.dbx(|s| s.put_setting("installation_at_ms", "0"))
            .unwrap();
        hub.daily_backup("2026-01-05", u64::MAX).await;
        let (items, _) = hub.attention().unwrap();
        let item = items
            .iter()
            .find(|i| i.source == ATTENTION_SOURCE)
            .expect("aviso");
        assert!(item.title.starts_with("Todavía no hay ninguna copia"));
    }
}
