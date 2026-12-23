//! Aviso de poco disco y «liberar espacio» (#388).
//!
//! - **Vigilancia** ([`Hub::spawn_disk_watch`]): cada `OMABOT_DISK_CHECK_MINUTES` minutos (10
//!   por defecto; 0 la apaga; la primera, al minuto de arrancar) mide con `df` el sistema de
//!   archivos del directorio de datos y el de los worktrees. Por debajo del umbral, la bandeja
//!   lleva **un** elemento `disk_low` con el desglose (worktrees, `target/`, parches
//!   archivados, logs, resto de datos) y lo que se puede liberar sin perder trabajo. No se
//!   repite: sigue ahí, con la misma clave, hasta que hay un 10 % de margen sobre el umbral.
//! - **Umbral**: libre por debajo de `min_free_bytes` y del `min_free_percent` % del disco (10
//!   GiB y 5 % de fábrica). Se guarda en `daemon_settings` (`disk_thresholds`), sin migración.
//! - **Liberar espacio** ([`Hub::free_space`]): primero un simulacro con la lista; después,
//!   solo lo confirmado. Borra worktrees de tareas `merged` o `cancelled` sin cambios sin
//!   confirmar ni commits sin empujar (se vuelve a comprobar justo antes, con
//!   `worktrees::cleanup`) y, si se pide, los `target/` de Cargo de worktrees que nadie usa:
//!   ni el bot de la tarea está en un turno ni hay un proceso de omaBOT dentro.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omabot_proto::{
    AttentionItem, AttentionKind, DiskItemKind, DiskStatus, DiskThresholds, FilesystemUsage,
    FreeKind, FreeSpaceItem, FreeSpacePlan, TaskState, Urgency, fmt_bytes, now_ms,
};

use super::{Failure, Hub, bad, lock};
use crate::{disk, logging, worktrees};

/// Clave del umbral en `daemon_settings` (JSON de [`DiskThresholds`]).
const SETTING_THRESHOLDS: &str = "disk_thresholds";
/// Minutos entre medidas.
pub(crate) const ENV_DISK_CHECK_MINUTES: &str = "OMABOT_DISK_CHECK_MINUTES";
const DEFAULT_CHECK_MINUTES: u64 = 10;
/// Primera medida tras arrancar.
const FIRST_CHECK: Duration = Duration::from_secs(60);
/// Clave (estable) del elemento de la bandeja.
pub(crate) const ATTENTION_KEY: &str = "disk_low";

/// Estado de la vigilancia.
#[derive(Default)]
pub(crate) struct DiskState {
    /// Desde cuándo falta sitio y la última medida (con desglose); `None` si hay sitio.
    low: Mutex<Option<(i64, DiskStatus)>>,
}

impl Hub {
    /// Umbral vigente (el guardado o el de fábrica).
    pub(crate) fn disk_thresholds(&self) -> DiskThresholds {
        self.db(|s| s.get_setting(SETTING_THRESHOLDS))
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or_default()
    }

    /// `set_disk_thresholds`: cambia el umbral y vuelve a medir.
    pub(crate) async fn set_disk_thresholds(
        self: &Arc<Self>,
        min_free_bytes: Option<u64>,
        min_free_percent: Option<u8>,
    ) -> Result<DiskStatus, Failure> {
        let mut t = self.disk_thresholds();
        if let Some(b) = min_free_bytes {
            t.min_free_bytes = b;
        }
        if let Some(p) = min_free_percent {
            if p > 100 {
                return Err(bad("el porcentaje va de 0 a 100"));
            }
            t.min_free_percent = p;
        }
        let json = serde_json::to_string(&t).map_err(|e| bad(e.to_string()))?;
        self.dbx(|s| s.put_setting(SETTING_THRESHOLDS, &json))?;
        tracing::info!(
            min_free = t.min_free_bytes,
            pct = t.min_free_percent,
            "umbral de poco disco cambiado"
        );
        Ok(self.check_disk(true).await)
    }

    /// Rutas cuyo disco se vigila: datos y worktrees (aunque vivan en el mismo).
    fn watched_paths(&self) -> Vec<PathBuf> {
        vec![self.config.data_dir.clone(), self.worktrees_root()]
    }

    /// `disk_status`: mide ahora. Con `breakdown` (o si hay poco disco), con desglose.
    async fn disk_status(&self) -> DiskStatus {
        let thresholds = self.disk_thresholds();
        let was_low = lock(&self.disk.low).is_some();
        let mut status = DiskStatus {
            thresholds,
            checked_at_ms: now_ms(),
            backup: self.backup_status().await,
            ..DiskStatus::default()
        };
        let mut mounts: HashSet<Option<String>> = HashSet::new();
        for path in self.watched_paths() {
            match disk::probe(&path).await {
                Ok(fs) => {
                    // El mismo sistema de archivos una vez (si `df` no da el montaje, por ruta).
                    if fs.mount.is_some() && !mounts.insert(fs.mount.clone()) {
                        continue;
                    }
                    let low = thresholds.is_low(fs.total, fs.free, was_low);
                    status.low |= low;
                    status.filesystems.push(FilesystemUsage {
                        path: path.to_string_lossy().into_owned(),
                        mount: fs.mount,
                        total_bytes: fs.total,
                        free_bytes: fs.free,
                        low,
                    });
                }
                Err(e) => {
                    tracing::debug!(path = %path.display(), "no se pudo medir el disco: {e}");
                    status.error.get_or_insert(e);
                }
            }
        }
        status
    }

    /// Mide y actualiza el aviso, después de aplicar la retención de puntos de control.
    pub(crate) async fn check_disk(&self, breakdown: bool) -> DiskStatus {
        let mut status = self.disk_status().await;
        if self.maintain_checkpoints(status.low).await && status.low {
            status = self.disk_status().await;
        }
        if breakdown || status.low {
            let data_dir = self.config.data_dir.clone();
            status.breakdown = tokio::task::spawn_blocking(move || {
                disk::breakdown(&data_dir, logging::default_log_dir().as_deref())
            })
            .await
            .unwrap_or_default();
            status.freeable_bytes = self
                .free_space_plan(false)
                .await
                .ok()
                .map(|p| p.total_bytes);
        }
        let changed = {
            let mut low = lock(&self.disk.low);
            let before = low.is_some();
            let since = low.as_ref().map_or(status.checked_at_ms, |(s, _)| *s);
            *low = status.low.then(|| (since, status.clone()));
            before != status.low
        };
        if changed {
            if status.low {
                tracing::warn!("queda poco disco: aviso en la bandeja");
            } else {
                tracing::info!("vuelve a haber disco: se quita el aviso");
            }
        }
        // El desglose puede haber cambiado aunque siga bajo: la bandeja compara su huella.
        self.touch_attention();
        status
    }

    /// El elemento `disk_low` de la bandeja, si queda poco disco.
    pub(crate) fn disk_attention_item(&self) -> Option<AttentionItem> {
        let (since, status) = lock(&self.disk.low).clone()?;
        let worst = status
            .filesystems
            .iter()
            .filter(|f| f.low)
            .min_by_key(|f| f.free_bytes)?;
        let title = format!(
            "Queda poco disco: {} libres de {} en {}",
            fmt_bytes(worst.free_bytes),
            fmt_bytes(worst.total_bytes),
            worst.mount.as_deref().unwrap_or(&worst.path)
        );
        let mut detail: Vec<String> = status
            .breakdown
            .iter()
            .filter(|i| i.size_bytes > 0)
            .map(|i| {
                let what = match i.kind {
                    DiskItemKind::Worktrees => "Worktrees de tareas",
                    DiskItemKind::Checkpoints => "Puntos de control (tamaño lógico)",
                    DiskItemKind::Targets => "  de ellos, compilaciones (target/)",
                    DiskItemKind::Archive => "Parches archivados",
                    DiskItemKind::Logs => "Logs del daemon",
                    DiskItemKind::Data => "Resto de datos de omaBOT",
                    DiskItemKind::Other => "Otros",
                };
                format!("{what}: {}", fmt_bytes(i.size_bytes))
            })
            .collect();
        detail.push("Con poco disco se purgan los puntos de control antiguos; se conserva el último de cada tarea activa si no ha caducado.".into());
        match status.freeable_bytes {
            Some(n) if n > 0 => detail.push(format!(
                "«Liberar espacio» puede borrar {} de worktrees de tareas cerradas sin perder \
                 trabajo (omabot disco liberar); con los target/, más.",
                fmt_bytes(n)
            )),
            _ => detail.push(
                "No hay worktrees cerrados que borrar sin perder trabajo; prueba a liberar los \
                 target/ (omabot disco liberar --target) o libera espacio fuera de omaBOT."
                    .into(),
            ),
        }
        let mut item = AttentionItem::new(
            format!("{ATTENTION_KEY}:{since}"),
            AttentionKind::DiskLow,
            title,
            since,
        );
        item.source = "disk".into();
        item.detail = Some(detail.join("\n"));
        item.urgency = Urgency::High;
        Some(item)
    }

    /// Lanza la vigilancia del disco si está activada.
    pub(crate) fn spawn_disk_watch(self: &Arc<Self>) -> Option<tokio::task::JoinHandle<()>> {
        let minutes = match std::env::var(ENV_DISK_CHECK_MINUTES) {
            Ok(v) => v.trim().parse::<u64>().unwrap_or_else(|_| {
                tracing::warn!(
                    "{ENV_DISK_CHECK_MINUTES}: se esperaba un entero; se usa {DEFAULT_CHECK_MINUTES}"
                );
                DEFAULT_CHECK_MINUTES
            }),
            Err(_) => DEFAULT_CHECK_MINUTES,
        };
        if minutes == 0 {
            return None;
        }
        let every = Duration::from_secs(minutes * 60);
        let hub = self.clone();
        Some(tokio::spawn(async move {
            let mut tick =
                tokio::time::interval_at(tokio::time::Instant::now() + FIRST_CHECK, every);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                hub.check_disk(false).await;
            }
        }))
    }

    /// Lo que «liberar espacio» borraría ahora (y lo que no, con su motivo).
    async fn free_space_plan(&self, include_targets: bool) -> Result<FreeSpacePlan, Failure> {
        let policy = self.worktree_policy();
        let scanned = self.scan_worktrees(policy).await?;
        // Directorios de trabajo de los procesos de omaBOT vivos: su `target/` está en uso.
        let instance = self.process_instance();
        let busy_dirs: Vec<PathBuf> =
            tokio::task::spawn_blocking(move || crate::procs::scan(&instance))
                .await
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| p.cwd)
                .collect();
        let mut plan = FreeSpacePlan {
            dry_run: true,
            ..FreeSpacePlan::default()
        };
        for (info, task) in scanned {
            let base = FreeSpaceItem {
                path: info.path.clone(),
                kind: FreeKind::Worktree,
                task_id: info.task_id,
                task_state: info.task_state,
                title: info.title.clone(),
                branch: info.branch.clone(),
                size_bytes: info.size_bytes,
                reason: String::new(),
                removed: false,
                error: None,
            };
            let closed = matches!(
                info.task_state,
                Some(TaskState::Merged | TaskState::Cancelled)
            );
            let has_work = info.dirty > 0 || info.unpushed > 0;
            let state = info.task_state.map(|s| s.label()).unwrap_or("sin tarea");
            // Un directorio que no es worktree de git no tiene rama y la limpieza lo conserva.
            let is_git = info.branch.is_some() || info.prune != omabot_proto::PruneKind::Keep;
            if closed && !has_work && is_git {
                plan.items.push(FreeSpaceItem {
                    reason: format!("tarea {state}, sin cambios ni commits sin empujar"),
                    ..base
                });
                continue;
            }
            let why = if !closed {
                format!("tarea {state}: no está cerrada")
            } else if info.dirty > 0 {
                format!("{} ficheros con cambios sin confirmar", info.dirty)
            } else if info.unpushed > 0 {
                format!("{} commits sin empujar", info.unpushed)
            } else {
                info.prune_reason.clone()
            };
            plan.kept.push(FreeSpaceItem {
                reason: why,
                ..base.clone()
            });
            if !include_targets {
                continue;
            }
            let wt = PathBuf::from(&info.path);
            let in_turn = task
                .as_ref()
                .and_then(|t| t.assigned_bot_id)
                .is_some_and(|b| self.bot_busy(b) && !closed);
            let in_use = in_turn || busy_dirs.iter().any(|d| d.starts_with(&wt));
            let wt2 = wt.clone();
            let targets = tokio::task::spawn_blocking(move || {
                disk::target_dirs(&wt2)
                    .into_iter()
                    .map(|t| {
                        let size = worktrees::dir_size(&t);
                        (t, size)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            for (target, size) in targets {
                let item = FreeSpaceItem {
                    path: target.to_string_lossy().into_owned(),
                    kind: FreeKind::Target,
                    size_bytes: size,
                    ..base.clone()
                };
                if in_use {
                    plan.kept.push(FreeSpaceItem {
                        reason: "compilación en uso (el bot está en un turno o hay un proceso \
                                 suyo dentro)"
                            .into(),
                        ..item
                    });
                } else {
                    plan.items.push(FreeSpaceItem {
                        reason: "compilación de Cargo: se regenera al compilar".into(),
                        ..item
                    });
                }
            }
        }
        plan.items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
        plan.total_bytes = plan.items.iter().map(|i| i.size_bytes).sum();
        Ok(plan)
    }

    /// `free_space`: simulacro o, con `dry_run: false`, borra las `paths` confirmadas que
    /// sigan en el plan. Tras borrar, vuelve a medir el disco.
    pub(crate) async fn free_space(
        &self,
        dry_run: bool,
        include_targets: bool,
        paths: Vec<String>,
    ) -> Result<FreeSpacePlan, Failure> {
        let mut plan = self.free_space_plan(include_targets).await?;
        if dry_run {
            return Ok(plan);
        }
        if paths.is_empty() {
            return Err(bad(
                "para liberar espacio hay que confirmar las rutas: pide antes el simulacro y \
                 manda las que se borran",
            ));
        }
        let confirmed: HashSet<&str> = paths.iter().map(String::as_str).collect();
        plan.dry_run = false;
        let mut done = Vec::new();
        for mut item in std::mem::take(&mut plan.items) {
            if !confirmed.contains(item.path.as_str()) {
                continue;
            }
            let path = PathBuf::from(&item.path);
            let branch = item.branch.clone();
            let kind = item.kind;
            let root = self.worktrees_root();
            let result = tokio::task::spawn_blocking(move || match kind {
                FreeKind::Worktree => match worktrees::cleanup(&path, branch.as_deref()) {
                    Ok(worktrees::Cleanup::Removed | worktrees::Cleanup::Missing) => Ok(()),
                    Ok(worktrees::Cleanup::Kept { reason }) => Err(reason),
                    Err(e) => Err(e),
                },
                FreeKind::Target => remove_target(&root, &path),
                FreeKind::Other => Err("tipo desconocido".into()),
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            match result {
                Ok(()) => {
                    tracing::info!(path = %item.path, bytes = item.size_bytes, "espacio liberado");
                    item.removed = true;
                }
                Err(e) => {
                    tracing::warn!(path = %item.path, "no se pudo liberar: {e}");
                    item.error = Some(e);
                }
            }
            done.push(item);
        }
        // Las confirmadas que ya no están en el plan: algo ha cambiado desde el simulacro.
        for p in &paths {
            if !done.iter().any(|i| &i.path == p) {
                plan.kept.push(FreeSpaceItem {
                    path: p.clone(),
                    kind: FreeKind::Other,
                    task_id: None,
                    task_state: None,
                    title: None,
                    branch: None,
                    size_bytes: 0,
                    reason: "ya no se puede borrar sin perder trabajo (o no existe): vuelve a \
                             mirar el simulacro"
                        .into(),
                    removed: false,
                    error: None,
                });
            }
        }
        plan.total_bytes = done
            .iter()
            .filter(|i| i.removed)
            .map(|i| i.size_bytes)
            .sum();
        plan.items = done;
        self.check_disk(false).await;
        Ok(plan)
    }
}

/// Borra un `target/` de Cargo, solo si está dentro de `<datos>/worktrees` y lleva su marca.
fn remove_target(root: &Path, target: &Path) -> Result<(), String> {
    let (Ok(root), Ok(target)) = (root.canonicalize(), target.canonicalize()) else {
        return Ok(());
    };
    if !target.starts_with(&root)
        || target.file_name().is_none_or(|n| n != "target")
        || !target.join("CACHEDIR.TAG").is_file()
    {
        return Err("no es un target/ de Cargo dentro de los worktrees".into());
    }
    std::fs::remove_dir_all(&target).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ok_result;
    use crate::worktrees::tests::Repo;
    use omabot_proto::{Bot, Task};
    use serde_json::{Value, json};

    async fn call(hub: &Arc<Hub>, bot: &Bot, name: &'static str, args: Value) -> (String, Value) {
        ok_result(hub.tools.call_as(hub, bot, name, args).await)
    }

    async fn start(hub: &Arc<Hub>, coordi: &Bot, repo: &Path, title: &str) -> Task {
        let (_, data) = call(
            hub,
            coordi,
            "task_create",
            json!({"title": title, "assigned_bot": "Dev"}),
        )
        .await;
        let (_, data) = call(
            hub,
            coordi,
            "task_start",
            json!({"task_id": data["task"]["id"], "repo_path": repo}),
        )
        .await;
        serde_json::from_value(data["task"].clone()).unwrap()
    }

    fn cargo_target(wt: &Path) -> PathBuf {
        let t = wt.join("target");
        std::fs::create_dir_all(t.join("debug")).unwrap();
        std::fs::write(t.join("CACHEDIR.TAG"), "Signature: ficticia\n").unwrap();
        std::fs::write(t.join("debug/binario"), vec![0u8; 2048]).unwrap();
        t
    }

    #[tokio::test]
    async fn free_space_only_removes_confirmed_closed_clean_worktrees() {
        let hub = Hub::for_tests();
        let coordi = hub.test_front();
        hub.test_bot("Dev", &[]);
        let repo = Repo::new();
        let merged = start(&hub, &coordi, repo.path(), "Fusionada").await;
        let dirty = start(&hub, &coordi, repo.path(), "Cancelada a medias").await;
        let active = start(&hub, &coordi, repo.path(), "Activa").await;
        let other = start(&hub, &coordi, repo.path(), "Fusionada sin confirmar").await;
        let path = |t: &Task| PathBuf::from(t.worktree_path.clone().unwrap());
        let (mpath, dpath, apath, opath) =
            (path(&merged), path(&dirty), path(&active), path(&other));
        std::fs::write(dpath.join("a-medias.txt"), "sin confirmar\n").unwrap();
        for (t, state) in [
            (&merged, TaskState::Merged),
            (&dirty, TaskState::Cancelled),
            (&other, TaskState::Merged),
        ] {
            if state == TaskState::Merged {
                hub.update_task(t.id, |x| x.state = TaskState::PrOpen)
                    .unwrap();
            }
            hub.update_task(t.id, |x| x.state = state).unwrap();
        }
        let target = cargo_target(&apath);

        // Simulacro: los dos worktrees cerrados y limpios; nada de la activa ni de la sucia.
        let plan = hub.free_space(true, false, Vec::new()).await.unwrap();
        assert!(plan.dry_run);
        let paths: Vec<&str> = plan.items.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(plan.items.len(), 2, "{plan:?}");
        assert!(paths.contains(&mpath.to_str().unwrap()));
        assert!(paths.contains(&opath.to_str().unwrap()));
        let kept = |p: &Path| {
            plan.kept
                .iter()
                .find(|k| k.path == p.to_str().unwrap())
                .unwrap()
        };
        assert!(kept(&dpath).reason.contains("sin confirmar"), "{plan:?}");
        assert!(kept(&apath).reason.contains("no está cerrada"), "{plan:?}");
        assert!(mpath.exists() && opath.exists());

        // Con los target/, también el de la activa (su bot no está en un turno).
        let with_targets = hub.free_space(true, true, Vec::new()).await.unwrap();
        let t = with_targets
            .items
            .iter()
            .find(|i| i.kind == FreeKind::Target)
            .expect("target");
        assert_eq!(t.path, target.to_str().unwrap());
        assert!(t.size_bytes >= 2048);

        // Sin rutas confirmadas no se borra nada.
        assert!(hub.free_space(false, false, Vec::new()).await.is_err());
        assert!(mpath.exists());

        // Se confirma la fusionada, el target y la sucia (que no está en el plan).
        let done = hub
            .free_space(
                false,
                true,
                vec![
                    mpath.to_string_lossy().into_owned(),
                    target.to_string_lossy().into_owned(),
                    dpath.to_string_lossy().into_owned(),
                ],
            )
            .await
            .unwrap();
        assert!(!done.dry_run);
        assert!(done.items.iter().all(|i| i.removed), "{done:?}");
        assert_eq!(done.items.len(), 2);
        assert!(!mpath.exists());
        assert!(!target.exists());
        // La otra fusionada no se había confirmado; la sucia, nunca.
        assert!(opath.exists());
        assert!(dpath.join("a-medias.txt").exists());
        assert!(apath.exists());
        assert!(
            done.kept
                .iter()
                .any(|k| k.path == dpath.to_str().unwrap() && k.reason.contains("ya no"))
        );
    }

    #[tokio::test]
    async fn low_disk_puts_one_item_in_the_inbox() {
        let hub = Hub::for_tests();
        assert!(hub.disk_attention_item().is_none());
        // Umbral imposible de cumplir: todo disco está «lleno».
        let status = hub
            .set_disk_thresholds(Some(u64::MAX), Some(100))
            .await
            .unwrap();
        assert!(status.low, "{status:?}");
        assert!(!status.breakdown.is_empty());
        let (items, _) = hub.attention().unwrap();
        let disk: Vec<_> = items
            .iter()
            .filter(|i| i.kind == AttentionKind::DiskLow)
            .collect();
        assert_eq!(disk.len(), 1);
        assert!(disk[0].key.starts_with(ATTENTION_KEY));
        assert!(disk[0].title.starts_with("Queda poco disco"));
        assert!(
            disk[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("Resto de datos"),
            "{:?}",
            disk[0].detail
        );
        // Medir otra vez no añade otro.
        hub.check_disk(false).await;
        let (items, _) = hub.attention().unwrap();
        assert_eq!(
            items
                .iter()
                .filter(|i| i.kind == AttentionKind::DiskLow)
                .count(),
            1
        );
        // El umbral se guarda; a cero, el aviso se apaga.
        assert_eq!(hub.disk_thresholds().min_free_percent, 100);
        let status = hub.set_disk_thresholds(Some(0), None).await.unwrap();
        assert!(!status.low);
        assert!(hub.disk_attention_item().is_none());
        assert!(hub.set_disk_thresholds(None, Some(101)).await.is_err());
    }
}
