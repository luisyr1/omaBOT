//! Disco y procesos del equipo (#388, #389).
//!
//! - [`crate::Request::DiskStatus`] → [`crate::Reply::Disk`]: espacio libre de los sistemas
//!   de archivos del directorio de datos y de los worktrees, el umbral de aviso y, si se pide
//!   (o queda poco), el desglose de lo que más ocupa.
//! - [`crate::Request::SetDiskThresholds`] → [`crate::Reply::Disk`]: cambia el umbral.
//! - [`crate::Request::FreeSpace`] → [`crate::Reply::SpaceFreed`]: «liberar espacio». Por
//!   defecto es un simulacro que dice qué se borraría; para borrar hay que mandar, con
//!   `dry_run: false`, las rutas confirmadas. Solo se borran worktrees de tareas fusionadas o
//!   canceladas sin cambios sin confirmar ni commits sin empujar y, si se pide, los `target/`
//!   de los worktrees que nadie está usando.
//! - [`crate::Request::ListProcesses`] → [`crate::Reply::Processes`]: los procesos que siguen
//!   vivos y lanzó omaBOT por un bot (motores, órdenes en segundo plano, setups…).
//! - [`crate::Request::StopProcesses`] → [`crate::Reply::ProcessesStopped`]: los para.

use serde::{Deserialize, Serialize};

use crate::{BotId, TaskId, TaskState};

/// Umbral de aviso de poco disco de fábrica: 10 GiB libres…
pub const DEFAULT_DISK_MIN_FREE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
/// …o el 5 % del sistema de archivos, lo que sea menor (en un disco pequeño, 10 GiB es mucho).
pub const DEFAULT_DISK_MIN_FREE_PERCENT: u8 = 5;

/// Cuándo hay poco disco: libre por debajo de `min_free_bytes` **y** del
/// `min_free_percent` % del total. Un 0 en cualquiera de los dos apaga el aviso.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskThresholds {
    pub min_free_bytes: u64,
    pub min_free_percent: u8,
}

impl Default for DiskThresholds {
    fn default() -> Self {
        Self {
            min_free_bytes: DEFAULT_DISK_MIN_FREE_BYTES,
            min_free_percent: DEFAULT_DISK_MIN_FREE_PERCENT,
        }
    }
}

impl DiskThresholds {
    /// Libre mínimo para un sistema de archivos de `total` bytes (`None`: aviso apagado).
    pub fn limit(&self, total: u64) -> Option<u64> {
        if self.min_free_bytes == 0 || self.min_free_percent == 0 {
            return None;
        }
        let pct = total / 100 * u64::from(self.min_free_percent.min(100));
        Some(self.min_free_bytes.min(pct))
    }

    /// ¿Hay poco disco? Con `was_low`, hace falta un 10 % por encima del umbral para dejar
    /// de avisar (que el aviso no vaya y venga con cada compilación).
    pub fn is_low(&self, total: u64, free: u64, was_low: bool) -> bool {
        let Some(limit) = self.limit(total) else {
            return false;
        };
        if was_low {
            free < limit.saturating_add(limit / 10)
        } else {
            free < limit
        }
    }
}

/// Un sistema de archivos que usa omaBOT.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesystemUsage {
    /// Ruta de omaBOT que vive en él (directorio de datos o de worktrees).
    pub path: String,
    /// Punto de montaje, si se sabe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount: Option<String>,
    pub total_bytes: u64,
    pub free_bytes: u64,
    /// Por debajo del umbral.
    pub low: bool,
}

/// Qué es cada partida del desglose.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskItemKind {
    /// Worktrees de tarea (`<datos>/worktrees`), con sus `target/`.
    Worktrees,
    /// Puntos de control (tamaño lógico, no bloques exclusivos CoW).
    Checkpoints,
    /// Los `target/` (compilaciones de Rust) dentro de los worktrees.
    Targets,
    /// Parches archivados por la limpieza de worktrees.
    Archive,
    /// Archivos de log del daemon.
    Logs,
    /// El resto del directorio de datos (base de datos, adjuntos, bots…).
    Data,
    #[serde(other)]
    Other,
}

/// Una partida del desglose.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskUsageItem {
    pub kind: DiskItemKind,
    pub path: String,
    pub size_bytes: u64,
}

/// Estado del disco ([`crate::Reply::Disk`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskStatus {
    pub filesystems: Vec<FilesystemUsage>,
    /// Alguno está por debajo del umbral.
    pub low: bool,
    pub thresholds: DiskThresholds,
    /// De mayor a menor. Vacío si no se ha pedido y no queda poco disco.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breakdown: Vec<DiskUsageItem>,
    /// Lo que «liberar espacio» podría borrar sin perder trabajo (worktrees de tareas
    /// cerradas limpias; sin los `target/`). Solo con desglose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeable_bytes: Option<u64>,
    pub checked_at_ms: i64,
    /// No se pudo medir (sin `df`, ruta inaccesible…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Copia diaria de la base. Falta si está apagada o si el daemon es anterior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<BackupStatus>,
}

/// Cómo va la copia diaria de la base (#1650).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupStatus {
    /// Cuándo se hizo la última copia comprobada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at_ms: Option<i64>,
    /// Copias diarias y semanales guardadas, y lo que ocupan.
    pub count: u32,
    pub total_bytes: u64,
    /// Por qué falló el último intento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Qué borra «liberar espacio».
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreeKind {
    /// El worktree entero (y su rama, que ya está en la forja o fusionada).
    Worktree,
    /// Solo su `target/`: se vuelve a generar compilando.
    Target,
    #[serde(other)]
    Other,
}

/// Una ruta que «liberar espacio» borra (o borraría).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeSpaceItem {
    pub path: String,
    pub kind: FreeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_state: Option<TaskState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub size_bytes: u64,
    pub reason: String,
    /// Borrado de verdad (fuera del simulacro).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Resultado de [`crate::Request::FreeSpace`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeSpacePlan {
    pub dry_run: bool,
    /// Lo que se borra (o se borraría).
    pub items: Vec<FreeSpaceItem>,
    /// Worktrees que no se tocan y por qué (trabajo sin empujar, tarea activa…).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<FreeSpaceItem>,
    /// Suma de `items` (los borrados, fuera del simulacro).
    pub total_bytes: u64,
}

/// De dónde sale un proceso.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessKind {
    /// El motor de un turno y lo que lanzó (servidores de desarrollo, watchers…).
    Turn,
    /// Una orden en segundo plano (`command_background`).
    Job,
    /// El setup de un worktree.
    Setup,
    /// La precomprobación de una rutina.
    Routine,
    #[serde(other)]
    Other,
}

impl ProcessKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Job => "job",
            Self::Setup => "setup",
            Self::Routine => "routine",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "turn" => Self::Turn,
            "job" => Self::Job,
            "setup" => Self::Setup,
            "routine" => Self::Routine,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Turn => "turno",
            Self::Job => "orden en segundo plano",
            Self::Setup => "setup de worktree",
            Self::Routine => "rutina",
            Self::Other => "otro",
        }
    }
}

/// Un proceso vivo que lanzó omaBOT por un bot ([`crate::Reply::Processes`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProcess {
    pub pid: u32,
    pub ppid: u32,
    /// Grupo de procesos (el del turno u orden, salvo que el proceso se haya ido a otro).
    pub pgid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    pub kind: ProcessKind,
    /// Turno, orden o tarea de la que sale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_id: Option<String>,
    /// Orden (redactada y recortada).
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_bytes: Option<u64>,
    /// Lo que lo lanzó sigue en marcha (el turno de su bot o su orden). Si no, es un resto.
    pub active: bool,
}

/// Lo que ha pasado al parar un proceso.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoppedProcess {
    pub pid: u32,
    pub stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Tamaño para personas: `512 B`, `3,4 MiB`, `12,0 GiB`.
pub fn fmt_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit]).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_for_people() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1536), "1,5 KiB");
        assert_eq!(fmt_bytes(12 * 1024 * 1024 * 1024), "12,0 GiB");
    }

    #[test]
    fn thresholds_take_the_smaller_and_have_hysteresis() {
        let t = DiskThresholds::default();
        let gib = 1024 * 1024 * 1024;
        // Disco de 1 TiB: 10 GiB (el 5 % serían 51 GiB).
        assert_eq!(t.limit(1024 * gib), Some(10 * gib));
        // Disco de 64 GiB: el 5 %.
        assert_eq!(t.limit(6400 * gib / 100), Some(64 * gib / 100 * 5));
        assert!(t.is_low(1024 * gib, 9 * gib, false));
        assert!(!t.is_low(1024 * gib, 10 * gib, false));
        // Ya avisado: sigue hasta pasar un 10 % del umbral.
        assert!(t.is_low(1024 * gib, 10 * gib + gib / 2, true));
        assert!(!t.is_low(1024 * gib, 11 * gib, true));
        let off = DiskThresholds {
            min_free_bytes: 0,
            min_free_percent: 5,
        };
        assert!(!off.is_low(1024 * gib, 0, true));
    }
}
/// Dónde se ejecutan los controles completos de una tarea.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckWhere {
    #[default]
    Local,
    Ci,
}

/// Cambios parciales de los controles. Los campos omitidos conservan el valor guardado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CheckSettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_where: Option<CheckWhere>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jobs: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_priority: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_mem_mb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_avg10: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_avg10: Option<f64>,
}

/// Valores efectivos y guardados para el próximo arranque. Su presencia anuncia la edición local.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_where: Option<CheckWhere>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_available: Option<bool>,
    pub parallel: usize,
    pub running_parallel: usize,
    pub jobs: usize,
    pub low_priority: bool,
    pub min_mem_mb: u64,
    pub pressure: bool,
    pub memory_avg10: f64,
    pub cpu_avg10: f64,
    pub linux: bool,
    /// Nombres de los campos fijados por variables de entorno.
    pub environment: Vec<String>,
    pub limits: CheckSettingsLimits,
}

/// Techos que valida el daemon para los cambios enviados desde Ajustes.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSettingsLimits {
    pub parallel: usize,
    pub jobs: usize,
    pub min_mem_mb: u64,
}
