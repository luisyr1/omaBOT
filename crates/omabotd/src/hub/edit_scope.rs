//! Evidencia de contención de procesos para la excepción de edición delegada (#495).
//! Un cgroup delimita lo que observamos, no las rutas que el motor puede abrir.

use omabot_engines::McpServer;
use omabot_proto::BotId;

use super::TurnId;

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Component, Path};

    use super::*;

    pub(super) struct Scope {
        pid: u32,
        started: u64,
        unit_prefix: String,
        bridge: (u64, u64),
        args: Vec<String>,
    }

    fn inode(path: &Path) -> Option<(u64, u64)> {
        let stat = fs::metadata(path).ok()?;
        stat.is_file().then(|| (stat.dev(), stat.ino()))
    }

    // comm puede contener espacios y paréntesis. El último ')' cierra ese campo.
    fn process(proc: &Path, pid: u32) -> Option<(u32, u64)> {
        let stat = fs::read(proc.join(pid.to_string()).join("stat")).ok()?;
        let fields = stat.split(|b| *b == b')').next_back()?;
        let mut fields = fields
            .split(|b| b.is_ascii_whitespace())
            .filter(|f| !f.is_empty());
        if matches!(fields.next()?, b"Z" | b"X" | b"x") {
            return None;
        }
        let parent = std::str::from_utf8(fields.next()?).ok()?.parse().ok()?;
        // Después de ppid (campo 4), starttime es el campo 22.
        let started = std::str::from_utf8(fields.nth(17)?).ok()?.parse().ok()?;
        Some((parent, started))
    }

    fn cgroup(proc: &Path, pid: u32) -> Option<std::path::PathBuf> {
        let data = fs::read_to_string(proc.join(pid.to_string()).join("cgroup")).ok()?;
        let (path, mut unified) = {
            let mut unified = data.lines().filter_map(|line| line.strip_prefix("0::/"));
            (unified.next()?, unified)
        };
        let path = Path::new(path);
        if unified.next().is_some() || !path.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return None;
        }
        Some(path.to_owned())
    }

    impl Scope {
        pub(super) fn new(pid: u32, bot: BotId, turn: TurnId, bridge: &McpServer) -> Option<Self> {
            if !bridge.command.is_absolute() || bridge.args.first()?.as_str() != "mcp" {
                return None;
            }
            Some(Self {
                pid,
                started: process(Path::new("/proc"), pid)?.1,
                unit_prefix: format!("omabot-bot-{bot}-turno-{turn}-"),
                bridge: inode(&bridge.command)?,
                args: bridge.args.clone(),
            })
        }

        // Dos lecturas acotan el muestreo y fallan si la pertenencia cambia mientras
        // identificamos al puente. No equivalen a congelar la ejecución.
        pub(super) fn quiet(&self, proc: &Path, cgroups: &Path) -> Option<()> {
            self.quiet_with(proc, cgroups, || {})
        }

        // `during` corre entre la primera identificación y la confirmación final; en los
        // tests simula un cambio de proceso a mitad de la comprobación.
        fn quiet_with(&self, proc: &Path, cgroups: &Path, during: impl FnOnce()) -> Option<()> {
            let group = cgroup(proc, self.pid)?;
            let id = group
                .file_name()?
                .to_str()?
                .strip_prefix(&self.unit_prefix)?
                .strip_suffix(".scope")?;
            if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let dir = cgroups.join(&group);
            let bridge = self.other_member(&dir)?;
            // Identidad estable de cada miembro: PID con su padre y su `starttime`. Un PID
            // reciclado durante la comprobación cambia el `starttime`.
            let engine_id = process(proc, self.pid)?;
            let bridge_id = process(proc, bridge)?;
            if engine_id.1 != self.started
                || bridge_id.0 != self.pid
                || cgroup(proc, bridge)? != group
            {
                return None;
            }
            let bridge_dir = proc.join(bridge.to_string());
            if inode(&bridge_dir.join("exe"))? != self.bridge {
                return None;
            }
            let cmdline = fs::read(bridge_dir.join("cmdline")).ok()?;
            // argv[0] puede venir de PATH. No se usa como prueba de identidad.
            if !cmdline
                .strip_suffix(&[0])?
                .split(|b| *b == 0)
                .skip(1)
                .eq(self.args.iter().map(|arg| arg.as_bytes()))
            {
                return None;
            }
            during();
            // Confirmación final: los mismos dos procesos, con la misma identidad, siguen
            // solos en el mismo scope. Si algo no se puede confirmar, se pregunta.
            if self.other_member(&dir)? != bridge
                || cgroup(proc, self.pid)? != group
                || cgroup(proc, bridge)? != group
                || process(proc, self.pid)? != engine_id
                || process(proc, bridge)? != bridge_id
            {
                return None;
            }
            Some(())
        }

        fn other_member(&self, dir: &Path) -> Option<u32> {
            // Un scope de omaBOT no delega cgroups hijos. Si aparecen, cgroup.procs
            // solo vería una parte del turno.
            for entry in fs::read_dir(dir).ok()? {
                if entry.ok()?.file_type().ok()?.is_dir() {
                    return None;
                }
            }
            let data = fs::read_to_string(dir.join("cgroup.procs")).ok()?;
            let mut pids = data.lines().map(str::parse::<u32>);
            let a = pids.next()?.ok()?;
            let b = pids.next()?.ok()?;
            if a == b || a == 0 || b == 0 || pids.next().is_some() {
                return None;
            }
            match (a, b) {
                (pid, other) if pid == self.pid => Some(other),
                (other, pid) if pid == self.pid => Some(other),
                _ => None,
            }
        }
    }

    #[cfg(test)]
    pub(super) fn with_fake_scope(extra: bool) -> (Scope, tempfile::TempDir) {
        let fs = tempfile::tempdir().unwrap();
        let proc = fs.path().join("proc");
        let cgroups = fs.path().join("cgroup");
        let unit = "omabot-bot-fixture-turno-00000000000000000000000000000001.scope";
        let group = format!("omabotbots.slice/{unit}");
        let dir = cgroups.join(&group);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("cgroup.procs"),
            if extra { "10\n11\n12\n" } else { "11\n10\n" },
        )
        .unwrap();
        for (pid, parent) in [(10, 1), (11, 10), (12, 10)] {
            let dir = proc.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("stat"),
                format!(
                    "{pid} (proceso ) ficticio) S {parent} {} 123",
                    ["0"; 17].join(" ")
                ),
            )
            .unwrap();
            std::fs::write(dir.join("cgroup"), format!("0::/{group}\n")).unwrap();
        }
        let exe = proc.join("11/exe");
        std::fs::write(&exe, "").unwrap();
        std::fs::write(proc.join("11/cmdline"), b"omabot\0mcp\0").unwrap();
        (
            Scope {
                pid: 10,
                started: 123,
                unit_prefix: "omabot-bot-fixture-turno-".into(),
                bridge: inode(&exe).unwrap(),
                args: vec!["mcp".into()],
            },
            fs,
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn rejects_wrong_scope_bridge_nested_cgroup_and_reused_pid() {
            for case in ["scope", "bridge", "subgrupo", "pid"] {
                let (scope, fs) = with_fake_scope(false);
                let proc = fs.path().join("proc");
                let cgroups = fs.path().join("cgroup");
                let group = cgroup(&proc, 10).unwrap();
                assert!(scope.quiet(&proc, &cgroups).is_some());
                match case {
                    "scope" => std::fs::write(proc.join("10/cgroup"), "0::/otro.scope\n").unwrap(),
                    "bridge" => std::fs::write(proc.join("11/cmdline"), b"omabot\0otro\0").unwrap(),
                    "subgrupo" => std::fs::create_dir(cgroups.join(group).join("hijo")).unwrap(),
                    _ => {
                        let stat = std::fs::read_to_string(proc.join("10/stat")).unwrap();
                        std::fs::write(proc.join("10/stat"), stat.replace("123", "124")).unwrap();
                    }
                }
                assert!(scope.quiet(&proc, &cgroups).is_none(), "{case}");
            }
        }

        #[test]
        fn rejects_identity_change_during_the_check() {
            for pid in [10, 11] {
                let (scope, fs) = with_fake_scope(false);
                let proc = fs.path().join("proc");
                let cgroups = fs.path().join("cgroup");
                let stat = proc.join(format!("{pid}/stat"));
                let changed = scope.quiet_with(&proc, &cgroups, || {
                    // El mismo PID, reciclado por otro proceso: otro `starttime`.
                    let text = std::fs::read_to_string(&stat).unwrap();
                    std::fs::write(&stat, text.replace(" 123", " 999")).unwrap();
                });
                assert!(changed.is_none(), "pid {pid}");
            }
        }
    }
}

pub(super) struct EditScope {
    #[cfg(target_os = "linux")]
    scope: linux::Scope,
    #[cfg(all(test, target_os = "linux"))]
    fixture: Option<tempfile::TempDir>,
}

impl EditScope {
    pub(super) fn new(pid: u32, bot: BotId, turn: TurnId, bridge: &McpServer) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            Some(Self {
                scope: linux::Scope::new(pid, bot, turn, bridge)?,
                #[cfg(test)]
                fixture: None,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pid, bot, turn, bridge);
            None
        }
    }

    pub(super) fn only_engine_and_bridge(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            use std::path::Path;
            #[cfg(test)]
            if let Some(dir) = &self.fixture {
                return self
                    .scope
                    .quiet(&dir.path().join("proc"), &dir.path().join("cgroup"))
                    .is_some();
            }
            self.scope
                .quiet(Path::new("/proc"), Path::new("/sys/fs/cgroup"))
                .is_some()
        }
        #[cfg(not(target_os = "linux"))]
        false
    }

    #[cfg(test)]
    pub(super) fn fake(extra: bool) -> Self {
        #[cfg(target_os = "linux")]
        {
            let (scope, fixture) = linux::with_fake_scope(extra);
            Self {
                scope,
                fixture: Some(fixture),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = extra;
            Self {}
        }
    }
}

/// Vínculo observado al recibir un permiso acotado. No autoriza por sí solo.
pub(crate) struct WorktreeApproval {
    pub(super) bot: BotId,
    pub(super) turn: TurnId,
    pub(super) task: omabot_proto::TaskId,
    origin: omabot_proto::TurnOrigin,
    pub(super) root: std::path::PathBuf,
    identity: (u64, u64),
    dispatch: Option<omabot_proto::DispatchId>,
}

fn directory_identity(root: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(root).ok()?;
    (metadata.is_dir() && root.canonicalize().ok()?.as_path() == root)
        .then_some((metadata.dev(), metadata.ino()))
}

impl super::Hub {
    pub(crate) fn worktree_approval(
        &self,
        bot: BotId,
        turn: TurnId,
        task: omabot_proto::TaskId,
        origin: omabot_proto::TurnOrigin,
        root: &std::path::Path,
    ) -> Option<WorktreeApproval> {
        use omabot_proto::{DispatchKind, TurnOrigin};
        if root != self.worktrees_root().join(task.to_string()) {
            return None;
        }
        let dispatch = match origin {
            TurnOrigin::Person => None,
            TurnOrigin::Bot => Some(
                self.open_dispatch(bot)
                    .filter(|d| {
                        d.kind == DispatchKind::Work && d.turn_id == Some(turn) && d.task_id == task
                    })?
                    .id,
            ),
            _ => return None,
        };
        Some(WorktreeApproval {
            bot,
            turn,
            task,
            origin,
            root: root.to_owned(),
            identity: directory_identity(root)?,
            dispatch,
        })
    }

    /// Justo antes de devolver un allow acotado, vuelve a comprobar el vínculo y
    /// muestrea el mismo scope que se exige en el camino de edición delegada.
    pub(crate) fn worktree_approval_still_safe(
        &self,
        binding: &WorktreeApproval,
        approval: &omabot_proto::Approval,
        rules: &[omabot_proto::PermissionRule],
        edit: bool,
        validate_paths: impl FnOnce() -> bool,
    ) -> bool {
        use super::{TurnStatus, lock};
        use omabot_proto::{DispatchKind, TaskState};
        let WorktreeApproval {
            bot,
            turn,
            task,
            origin,
            root,
            identity,
            dispatch,
        } = binding;
        self.with_clean_origin_turn(*bot, *turn, approval, *origin, || {
            self.db(|s| {
                let same_dispatch = match dispatch {
                    None => true,
                    Some(id) => s.open_dispatch_of_bot(*bot)?.is_some_and(|d| {
                        d.id == *id
                            && d.kind == DispatchKind::Work
                            && d.task_id == *task
                            && d.turn_id == Some(*turn)
                    }),
                };
                if !same_dispatch
                    || !s.get_bot(*bot)?.is_some_and(|b| {
                        crate::prompts::Role::of(&b) == crate::prompts::Role::Developer
                    })
                    || s.bot_permissions(*bot)? != rules
                    // La tarea es la del turno (#552), no la primera abierta del bot.
                    || !s.get_task(*task)?.is_some_and(|t| {
                        t.assigned_bot_id == Some(*bot)
                            && !t.state.is_terminal()
                            && !matches!(t.state, TaskState::Failed | TaskState::Stopped)
                            && t.worktree_path.as_deref().map(std::path::Path::new)
                                == Some(root.as_path())
                    })
                    || directory_identity(root) != Some(*identity)
                    || !validate_paths()
                {
                    return Ok(false);
                }
                let turns = lock(&self.turns);
                let files = lock(&self.turn_files);
                Ok(turns.get(turn).is_some_and(|entry| {
                    entry.bot_id == *bot
                        && *entry.status.borrow() == TurnStatus::Running
                        && !*entry.cancel.borrow()
                        && (!edit
                            || entry
                                .edit_scope
                                .as_ref()
                                .is_some_and(|s| s.only_engine_and_bridge()))
                }) && files.get(bot).is_some_and(|slot| {
                    slot.reply_id == *turn && slot.cwd.as_deref() == Some(root.as_path())
                }) && self.turn_of(*bot) == (Some(*turn), Some(*task)))
            })
        })
        .is_some_and(|r| matches!(r, Ok(true)))
    }
}

#[cfg(test)]
impl super::Hub {
    pub(crate) fn register_approval_test_turn(&self, bot: BotId, turn: TurnId) {
        self.new_turn_with_id(bot, turn, None);
        self.set_turn(turn, super::TurnStatus::Running);
    }

    pub(crate) fn fake_edit_scope(&self, turn: TurnId, extra: bool) {
        super::lock(&self.turns).get_mut(&turn).unwrap().edit_scope =
            Some(std::sync::Arc::new(EditScope::fake(extra)));
    }

    pub(crate) fn clear_edit_scope(&self, turn: TurnId) {
        super::lock(&self.turns).get_mut(&turn).unwrap().edit_scope = None;
    }
}
