//! Planifica toda la configuración antes de llamar a las operaciones normales de escritura.

use std::collections::HashSet;

use omabot_proto::ci::{TeamManifest, TeamRoutine};
use omabot_proto::{
    BotId, BotSpec, ErrorCode, MAX_ROUTINES_PER_BOT, Reply, Routine, RoutineId, RoutineSpec, now_ms,
};
use uuid::Uuid;

use super::{Failure, Hub, bad, lock, routines::Creator};

struct BotChange {
    id: Option<BotId>,
    spec: BotSpec,
    changed: bool,
    routines: Vec<(Option<RoutineId>, RoutineSpec)>,
}

impl Hub {
    pub(super) fn apply_team(
        &self,
        team: TeamManifest,
        dry_run: bool,
        allow_capabilities: bool,
    ) -> Result<Reply, Failure> {
        // El plan y la escritura de capacidades no se intercalan con cambios manuales ni
        // propuestas aceptadas de bot.
        let _guard = lock(&self.config_lock);
        let bots = self.dbx(|s| s.list_bots())?;
        let routines = self.list_routines(None)?;
        let mut names = HashSet::new();
        let mut plan = Vec::new();
        let mut changes = Vec::new();
        let mut grants = Vec::new();
        for entry in team.bots {
            let name = entry.name.trim();
            let key = name.to_lowercase();
            if !names.insert(key.clone()) {
                return Err(bad(format!("bot repetido en el fichero: «{name}»")));
            }
            let mut matching = bots.iter().filter(|b| b.name.to_lowercase() == key);
            let existing = matching.next();
            if matching.next().is_some() {
                return Err(bad(format!("el nombre del bot es ambiguo: «{name}»")));
            }
            let mut spec = existing.map_or_else(|| BotSpec::new(name), BotSpec::from);
            if let Some(role) = entry.role {
                let template = crate::templates::by_id(role.trim())
                    .ok_or_else(|| bad(format!("rol desconocido: «{role}»")))?;
                if spec.template.as_deref() != Some(&template.id) {
                    spec.template = Some(template.id.clone());
                    spec.soul = Some(template.soul.clone());
                    spec.instructions = Some(template.instructions.clone());
                }
            }
            if entry.engine.is_some() {
                spec.engine = entry.engine;
            }
            spec.capabilities = entry.capabilities;
            let mut spec = self
                .validate_spec_keeping(spec, existing.map_or(&[], |b| b.capabilities.as_slice()))?;
            // El orden de los permisos no es declarativo. Conservamos el orden previo si
            // la lista representa el mismo conjunto.
            let defaults = BotSpec::new("").capabilities;
            let old_caps = existing.map_or(&defaults, |bot| &bot.capabilities);
            if spec.capabilities.len() == old_caps.len()
                && spec.capabilities.iter().all(|cap| old_caps.contains(cap))
            {
                spec.capabilities.clone_from(old_caps);
            }
            for cap in &spec.capabilities {
                if !old_caps.contains(cap) && !defaults.contains(cap) {
                    grants.push(format!("{} / {cap}", spec.name));
                }
            }
            let changed = existing.is_none_or(|b| spec != BotSpec::from(b));
            // El fichero de equipo no dice nada de la mascota: la guardada no se toca.
            spec.keep_mascot = existing.is_some();
            if existing.is_some_and(|b| spec.template == b.template) {
                // No reescribir los ficheros de identidad si el rol no ha cambiado.
                spec.soul = None;
                spec.instructions = None;
            }
            if let Some(b) = existing.filter(|_| changed) {
                let mut fields = Vec::new();
                if spec.engine.as_deref() != Some(&b.engine) {
                    fields.push(format!(
                        "motor: {} → {}",
                        b.engine,
                        spec.engine.as_deref().unwrap_or("default")
                    ));
                }
                if spec.template != b.template {
                    fields.push(format!(
                        "rol: {}",
                        spec.template.as_deref().unwrap_or("ninguno")
                    ));
                }
                if spec.capabilities != b.capabilities {
                    fields.push(format!(
                        "capacidades: [{}] → [{}]",
                        b.capabilities.join(", "),
                        spec.capabilities.join(", ")
                    ));
                }
                changes.push(format!(
                    "Actualizar bot «{}» ({})",
                    spec.name,
                    fields.join("; ")
                ));
            } else if existing.is_none() {
                changes.push(format!(
                    "Crear bot «{}» (motor: {}, rol: {}, capacidades: [{}])",
                    spec.name,
                    spec.engine.as_deref().unwrap_or("default"),
                    spec.template.as_deref().unwrap_or("ninguno"),
                    spec.capabilities.join(", "),
                ));
            }
            let id = existing.map(|b| b.id);
            let bot_routines: Vec<_> = routines.iter().filter(|r| Some(r.bot_id) == id).collect();
            let routine_plan =
                plan_routines(&spec.name, id, entry.routines, &bot_routines, &mut changes)?;
            plan.push(BotChange {
                id,
                spec,
                changed,
                routines: routine_plan,
            });
        }

        let applied = !dry_run && (grants.is_empty() || allow_capabilities);
        if applied {
            for change in plan {
                let id = match change.id {
                    None => self.create_bot(change.spec)?.id,
                    Some(id) => {
                        if change.changed {
                            self.update_bot_locked(id, change.spec)?;
                        }
                        id
                    }
                };
                for (routine_id, mut spec) in change.routines {
                    spec.bot_id = id;
                    match routine_id {
                        Some(r) => self.update_routine(r, spec, None)?,
                        None => self.create_routine(spec, Creator::Person)?,
                    };
                }
            }
        }
        Ok(Reply::TeamPlan {
            changes,
            grants,
            applied,
        })
    }
}

fn plan_routines(
    bot: &str,
    id: Option<BotId>,
    entries: Vec<TeamRoutine>,
    existing: &[&Routine],
    changes: &mut Vec<String>,
) -> Result<Vec<(Option<RoutineId>, RoutineSpec)>, Failure> {
    let mut names = HashSet::new();
    let mut create = 0;
    let mut plan = Vec::new();
    let now = now_ms();
    for entry in entries {
        let name = entry.name.trim().to_owned();
        let key = name.to_lowercase();
        if !names.insert(key.clone()) {
            return Err(bad(format!("rutina repetida en «{bot}»: «{name}»")));
        }
        let mut matching = existing.iter().filter(|r| r.name.to_lowercase() == key);
        let current = matching.next().copied();
        if matching.next().is_some() {
            return Err(bad(format!("rutina ambigua en «{bot}»: «{name}»")));
        }
        let spec = RoutineSpec {
            bot_id: id.unwrap_or(Uuid::nil()),
            name,
            instruction: entry.instruction.trim().to_owned(),
            trigger: entry.trigger,
            enabled: entry.enabled,
            catch_up: entry.catch_up,
            session: entry.session,
            precheck: None,
            until_ms: None,
            max_runs: None,
            engine: None,
            model: None,
            tools: None,
        };
        let old = current.map(Routine::spec);
        if old.as_ref() == Some(&spec) {
            continue;
        }
        if old.as_ref().is_some_and(|r| {
            r.precheck.is_some()
                || r.until_ms.is_some()
                || r.max_runs.is_some()
                || r.engine.is_some()
                || r.model.is_some()
                || r.tools.is_some()
        }) {
            return Err(bad(format!(
                "la rutina «{bot} / {}» tiene ajustes avanzados y no se puede sustituir desde el fichero",
                spec.name
            )));
        }
        if spec.trigger.filter().is_some_and(|f| f.job.is_some()) {
            return Err(bad(
                "solo el bot que lanzó una orden puede esperar a que termine",
            ));
        }
        spec.validate_basic().map_err(bad)?;
        Hub::schedule_routine(&spec, now)?;
        let verb = if current.is_some() {
            "Actualizar"
        } else {
            create += 1;
            "Crear"
        };
        let enabled = if spec.enabled { "activa" } else { "en pausa" };
        changes.push(format!(
            "{verb} rutina «{bot} / {}» ({enabled}, {})",
            spec.name,
            spec.trigger.describe()
        ));
        plan.push((current.map(|r| r.id), spec));
    }
    if existing.len() + create > MAX_ROUTINES_PER_BOT {
        return Err((
            ErrorCode::Conflict,
            format!("«{bot}» no puede tener más de {MAX_ROUTINES_PER_BOT} rutinas"),
        ));
    }
    Ok(plan)
}
