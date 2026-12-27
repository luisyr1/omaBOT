//! Procesos que lanza omaBOT por los bots (#389).
//!
//! Todo lo que el daemon lanza por un bot (el motor de cada turno, las órdenes en segundo
//! plano, los setups de worktree y las precomprobaciones de rutinas) lleva en su entorno
//! [`ENV_PROCESS_TAG`]: la clave de esta instalación (el directorio de datos), el bot, el tipo
//! y el turno u orden de la que sale. Los hijos lo heredan, también los que se van a otro grupo
//! o sesión (`setsid`, `nohup … &`) y los que sobreviven al daemon. Así se encuentran los
//! restos (servidores de desarrollo, watchers) recorriendo `/proc`, sin depender del árbol de
//! procesos, que se pierde cuando el padre muere.
//!
//! Para parar uno se vuelve a leer su entorno justo antes de cada señal: solo se toca un
//! proceso con la etiqueta de **esta** instalación (otro daemon con otro directorio de datos
//! tiene otra clave) y nunca el propio daemon ni el PID 1.
//!
//! Limitaciones: un proceso que vacíe su entorno (`env -i`) pierde la etiqueta y no se ve;
//! solo Linux (en otros sistemas la lista sale vacía).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use omabot_proto::{BotId, ProcessKind, StoppedProcess};
use sha2::{Digest, Sha256};

/// Variable de entorno con la etiqueta.
pub(crate) const ENV_PROCESS_TAG: &str = "OMABOT_PROCESS_TAG";
/// Versión del formato de la etiqueta.
const TAG_VERSION: &str = "v1";
/// Gracia entre SIGTERM y SIGKILL.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(3);

/// Clave de esta instalación: el principio del SHA-256 del directorio de datos.
pub(crate) fn instance_key(data_dir: &Path) -> String {
    let dir = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_path_buf());
    let hash = Sha256::digest(dir.as_os_str().as_encoded_bytes());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Etiqueta de un proceso.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tag {
    pub instance: String,
    pub bot: Option<BotId>,
    pub kind: ProcessKind,
    pub ref_id: Option<String>,
}

impl Tag {
    pub(crate) fn value(&self) -> String {
        let bot = self.bot.map_or_else(|| "-".to_owned(), |b| b.to_string());
        let r = self.ref_id.as_deref().unwrap_or("-");
        format!(
            "{TAG_VERSION}:{}:{bot}:{}:{r}",
            self.instance,
            self.kind.as_str()
        )
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let mut parts = value.trim().splitn(5, ':');
        if parts.next()? != TAG_VERSION {
            return None;
        }
        let instance = parts.next()?.to_owned();
        let bot = match parts.next()? {
            "-" => None,
            b => Some(b.parse().ok()?),
        };
        let kind = ProcessKind::parse(parts.next()?);
        let ref_id = match parts.next()? {
            "-" | "" => None,
            r => Some(r.to_owned()),
        };
        (!instance.is_empty()).then_some(Self {
            instance,
            bot,
            kind,
            ref_id,
        })
    }
}

/// Un proceso con etiqueta encontrado en `/proc`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub tag: Tag,
    /// `argv` unido por espacios (o el nombre del ejecutable si no hay).
    pub command: String,
    pub cwd: Option<PathBuf>,
    pub started_at_ms: Option<i64>,
    pub rss_bytes: Option<u64>,
}

/// Procesos vivos con la etiqueta de `instance`, ordenados por PID.
pub(crate) fn scan(instance: &str) -> Vec<Found> {
    #[cfg(target_os = "linux")]
    {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let boot = boot_time_ms();
        let mut out: Vec<Found> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| probe_with(pid, instance, boot))
            .collect();
        out.sort_by_key(|f| f.pid);
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = instance;
        Vec::new()
    }
}

/// El proceso `pid`, si está vivo y lleva la etiqueta de `instance`.
pub(crate) fn probe(pid: u32, instance: &str) -> Option<Found> {
    #[cfg(target_os = "linux")]
    {
        probe_with(pid, instance, boot_time_ms())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, instance);
        None
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn wait_for_tagged_sleep(child: &mut std::process::Child, instance: &str) {
    // spawn puede devolver el PID antes de que /proc exponga el entorno del exec.
    // El test necesita observar el sleep etiquetado, no solo el hijo del lanzador.
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if probe(child.id(), instance).is_some_and(|p| p.command.starts_with("sleep 30")) {
            return;
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "sleep terminó antes de tiempo"
        );
        assert!(
            Instant::now() < deadline,
            "sleep etiquetado no llegó a /proc"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
fn probe_with(pid: u32, instance: &str, boot_ms: Option<i64>) -> Option<Found> {
    if pid <= 1 || pid == std::process::id() {
        return None;
    }
    let dir = PathBuf::from(format!("/proc/{pid}"));
    // El entorno solo se puede leer de procesos del mismo usuario: los demás no salen.
    let environ = std::fs::read(dir.join("environ")).ok()?;
    let prefix = format!("{ENV_PROCESS_TAG}=");
    let tag = environ
        .split(|b| *b == 0)
        .find_map(|var| var.strip_prefix(prefix.as_bytes()))
        .and_then(|v| std::str::from_utf8(v).ok())
        .and_then(Tag::parse)
        .filter(|t| t.instance == instance)?;
    let stat = parse_stat(&std::fs::read_to_string(dir.join("stat")).ok()?)?;
    if matches!(stat.state, 'Z' | 'X') {
        return None;
    }
    let command = std::fs::read(dir.join("cmdline"))
        .ok()
        .map(|raw| {
            raw.split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|c| !c.is_empty())
        .or_else(|| {
            std::fs::read_to_string(dir.join("comm"))
                .ok()
                .map(|c| format!("[{}]", c.trim()))
        })
        .unwrap_or_default();
    let rss_bytes = std::fs::read_to_string(dir.join("status"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        })
        .map(|kb| kb * 1024);
    Some(Found {
        pid,
        ppid: stat.ppid,
        pgid: stat.pgid,
        tag,
        command,
        cwd: std::fs::read_link(dir.join("cwd")).ok(),
        // Los ticks de reloj de `/proc` son de 1/100 s en todas las arquitecturas de Linux
        // que importan (`USER_HZ`).
        started_at_ms: boot_ms.map(|b| b + (stat.start_ticks * 10) as i64),
        rss_bytes,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Stat {
    state: char,
    ppid: u32,
    pgid: u32,
    start_ticks: u64,
}

/// `/proc/<pid>/stat`: el nombre va entre paréntesis y puede llevar espacios, así que se
/// cuenta desde el último `)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_stat(text: &str) -> Option<Stat> {
    let (_, rest) = text.rsplit_once(')')?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    Some(Stat {
        state: f.first()?.chars().next()?,
        ppid: f.get(1)?.parse().ok()?,
        pgid: f.get(2)?.parse().ok()?,
        start_ticks: f.get(19)?.parse().ok()?,
    })
}

#[cfg(target_os = "linux")]
fn boot_time_ms() -> Option<i64> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let secs: i64 = stat
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    Some(secs * 1000)
}

/// Fracción de un núcleo a partir de la cual un proceso está trabajando: un servidor o una CLI
/// que solo espera gasta bastante menos.
const WORKING_CPU: f64 = 0.02;
/// Bytes por segundo leídos o escritos (también por la red) a partir de los cuales trabaja.
const WORKING_IO: f64 = 16.0 * 1024.0;

/// Lo que llevan gastado los procesos de un lanzamiento en un momento dado (#1649).
#[derive(Debug, Clone)]
pub(crate) struct Activity {
    at: Instant,
    /// Por PID y arranque: segundos de CPU y bytes leídos y escritos, con los de sus hijos ya
    /// terminados.
    spent: std::collections::HashMap<(u32, u64), (f64, f64)>,
}

impl Activity {
    /// ¿Han trabajado de verdad desde `before`?
    pub(crate) fn worked_since(&self, before: &Self) -> bool {
        let secs = self
            .at
            .saturating_duration_since(before.at)
            .as_secs_f64()
            .max(0.001);
        let (cpu, io) = self.spent.iter().fold((0.0, 0.0), |(cpu, io), (id, now)| {
            let then = before.spent.get(id).copied().unwrap_or_default();
            (
                cpu + (now.0 - then.0).max(0.0),
                io + (now.1 - then.1).max(0.0),
            )
        });
        cpu / secs >= WORKING_CPU || io / secs >= WORKING_IO
    }
}

/// Mide los procesos de `instance` lanzados por `ref_id`. Bloquea (recorre `/proc`).
pub(crate) fn activity(instance: &str, ref_id: &str) -> Activity {
    let at = Instant::now();
    let spent = scan(instance)
        .into_iter()
        .filter(|f| f.tag.ref_id.as_deref() == Some(ref_id))
        .filter_map(|f| {
            let dir = PathBuf::from(format!("/proc/{}", f.pid));
            let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
            let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
            let start = fields.get(19)?.parse().ok()?;
            // utime, stime, cutime y cstime, en centésimas (ver `probe_with`).
            let ticks: u64 = fields
                .get(11..15)?
                .iter()
                .filter_map(|v| v.parse::<u64>().ok())
                .sum();
            let io: u64 = std::fs::read_to_string(dir.join("io"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    l.strip_prefix("rchar:")
                        .or_else(|| l.strip_prefix("wchar:"))?
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
                .sum();
            Some(((f.pid, start), (ticks as f64 / 100.0, io as f64)))
        })
        .collect();
    Activity { at, spent }
}

/// Para los procesos `pids` de `instance`: SIGTERM, espera hasta `grace` y SIGKILL a los que
/// sigan. Antes de cada señal se comprueba otra vez la etiqueta (el PID puede haberse
/// reutilizado). Bloquea: desde async, en `spawn_blocking`.
pub(crate) fn stop(pids: &[u32], instance: &str, grace: Duration) -> Vec<StoppedProcess> {
    use omabot_engines::{Signal, signal_process};

    let mut out: Vec<StoppedProcess> = Vec::new();
    let mut waiting: Vec<u32> = Vec::new();
    for &pid in pids {
        if probe(pid, instance).is_none() {
            out.push(StoppedProcess {
                pid,
                stopped: false,
                error: Some("no es un proceso vivo de omaBOT".into()),
            });
            continue;
        }
        match signal_process(pid, Signal::Term) {
            Ok(()) => waiting.push(pid),
            Err(e) => out.push(StoppedProcess {
                pid,
                stopped: false,
                error: Some(format!("no se pudo parar: {e}")),
            }),
        }
    }
    let deadline = Instant::now() + grace;
    while !waiting.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        waiting.retain(|pid| {
            let alive = probe(*pid, instance).is_some();
            if !alive {
                out.push(StoppedProcess {
                    pid: *pid,
                    stopped: true,
                    error: None,
                });
            }
            alive
        });
    }
    for pid in waiting {
        let result = match probe(pid, instance) {
            None => Ok(()),
            Some(_) => signal_process(pid, Signal::Kill),
        };
        out.push(match result {
            Ok(()) => StoppedProcess {
                pid,
                stopped: true,
                error: None,
            },
            Err(e) => StoppedProcess {
                pid,
                stopped: false,
                error: Some(format!("no se pudo matar: {e}")),
            },
        });
    }
    out.sort_by_key(|s| s.pid);
    out
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// Una orden que compila o descarga se distingue de una que solo espera.
    #[test]
    fn activity_tells_work_from_waiting() {
        struct Children {
            instance: String,
            processes: Vec<std::process::Child>,
        }
        impl Drop for Children {
            fn drop(&mut self) {
                for child in &mut self.processes {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                for child in scan(&self.instance) {
                    let _ = omabot_engines::signal_process(child.pid, omabot_engines::Signal::Kill);
                }
            }
        }
        let mut children = Children {
            instance: uuid::Uuid::now_v7().to_string(),
            processes: Vec::new(),
        };
        let mut run = |script: &str, ref_id: &str| {
            let tag = Tag {
                instance: children.instance.clone(),
                bot: None,
                kind: ProcessKind::Turn,
                ref_id: Some(ref_id.into()),
            };
            let child = Command::new("sh")
                .args(["-c", script])
                .env(ENV_PROCESS_TAG, tag.value())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            children.processes.push(child);
        };
        run("while :; do :; done", "calcula");
        run("while :; do head -c 300000 /dev/zero; done", "copia");
        run("sleep 30; true", "espera");
        let measure = || ["calcula", "copia", "espera"].map(|r| activity(&children.instance, r));
        let deadline = Instant::now() + Duration::from_secs(5);
        while measure().iter().any(|a| a.spent.is_empty()) {
            assert!(Instant::now() < deadline, "los procesos no llegan a /proc");
            std::thread::sleep(Duration::from_millis(5));
        }
        let before = measure();
        std::thread::sleep(Duration::from_millis(700));
        let after = measure();
        let worked = [0, 1, 2].map(|i| after[i].worked_since(&before[i]));
        assert_eq!(worked, [true, true, false]);
    }

    #[test]
    fn tag_round_trip() {
        let bot = uuid::Uuid::now_v7();
        let tag = Tag {
            instance: "abc123".into(),
            bot: Some(bot),
            kind: ProcessKind::Job,
            ref_id: Some("orden-1".into()),
        };
        assert_eq!(Tag::parse(&tag.value()), Some(tag));
        let bare = Tag {
            instance: "abc123".into(),
            bot: None,
            kind: ProcessKind::Setup,
            ref_id: None,
        };
        assert_eq!(Tag::parse(&bare.value()), Some(bare));
        assert_eq!(Tag::parse("v0:abc:-:job:-"), None);
        assert_eq!(Tag::parse("v1::-:job:-"), None);
        assert_eq!(Tag::parse("basura"), None);
    }

    #[test]
    fn stat_with_spaces_in_the_name() {
        let line = "42 (mi (raro) proceso) S 7 42 42 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 \
                    12345 0 0";
        let s = parse_stat(line).unwrap();
        assert_eq!(
            (s.state, s.ppid, s.pgid, s.start_ticks),
            ('S', 7, 42, 12345)
        );
    }

    fn spawn_sleep(tag: Option<&str>) -> std::process::Child {
        let mut c = Command::new("sleep");
        c.arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(t) = tag {
            c.env(ENV_PROCESS_TAG, t);
        }
        c.spawn().unwrap()
    }

    /// Solo se lanza y se para lo que lanza el propio test: un `sleep` con etiqueta de una
    /// instancia inventada, otro con la de otra instancia y otro sin etiqueta.
    #[test]
    fn scan_and_stop_only_touch_this_instance() {
        let instance = format!("prueba{}", std::process::id());
        let bot = uuid::Uuid::now_v7();
        let tag = Tag {
            instance: instance.clone(),
            bot: Some(bot),
            kind: ProcessKind::Turn,
            ref_id: Some("turno".into()),
        };
        let mut ours = spawn_sleep(Some(&tag.value()));
        let other_tag = Tag {
            instance: format!("otra{}", std::process::id()),
            ..tag.clone()
        };
        let mut other = spawn_sleep(Some(&other_tag.value()));
        let mut untagged = spawn_sleep(None);

        wait_for_tagged_sleep(&mut ours, &instance);
        wait_for_tagged_sleep(&mut other, &other_tag.instance);
        let found = scan(&instance);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].pid, ours.id());
        assert_eq!(found[0].tag.bot, Some(bot));
        assert!(found[0].command.starts_with("sleep 30"));
        assert!(found[0].started_at_ms.is_some());

        let res = stop(
            &[ours.id(), other.id(), untagged.id()],
            &instance,
            Duration::from_secs(3),
        );
        let by = |pid: u32| res.iter().find(|r| r.pid == pid).unwrap();
        assert!(by(ours.id()).stopped);
        assert!(!by(other.id()).stopped);
        assert!(!by(untagged.id()).stopped);
        // El nuestro ha muerto (se recoge el zombi); los otros siguen vivos.
        assert!(ours.wait().is_ok());
        assert!(other.try_wait().unwrap().is_none());
        assert!(untagged.try_wait().unwrap().is_none());
        assert!(scan(&instance).is_empty());
        other.kill().unwrap();
        untagged.kill().unwrap();
        let _ = other.wait();
        let _ = untagged.wait();
    }

    #[test]
    fn stubborn_process_gets_sigkill() {
        let instance = format!("terca{}", std::process::id());
        let tag = Tag {
            instance: instance.clone(),
            bot: None,
            kind: ProcessKind::Job,
            ref_id: None,
        };
        let mut child = Command::new("sh")
            .args(["-c", "trap '' TERM; while :; do sleep 0.05; done"])
            .env(ENV_PROCESS_TAG, tag.value())
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        // Que el `trap` esté puesto antes de la señal.
        std::thread::sleep(Duration::from_millis(200));
        let res = stop(&[child.id()], &instance, Duration::from_millis(300));
        assert!(res[0].stopped, "{res:?}");
        assert!(child.wait().is_ok());
    }
}
