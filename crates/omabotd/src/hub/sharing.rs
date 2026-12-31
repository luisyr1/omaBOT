//! Exportación por lista positiva e importación previa a cualquier efecto (#204).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

use omabot_proto::{
    BOT_FILE_AGENTS, BOT_FILE_SOUL, Bot, BotSpec, CAP_BOT_DESIGN, DEFAULT_CHANNEL, ErrorCode,
    Event, MAX_BOT_SKILLS, PLUGIN_CAPABILITY_PREFIX, PackRemovalFailure, PackRemovalPreviewItem,
    PackRetention, Reply, TOOL_CAPABILITIES, now_ms,
    routines::{
        MAX_ROUTINES_PER_BOT, MIN_ROUTINE_INTERVAL_MS, Routine, RoutineSpec, RoutineTrigger,
    },
    sharing::{
        ExternalAgent, MAX_SHARE_BOTS, MAX_SHARE_BYTES, SHARE_VERSION, ShareDocument, ShareGrant,
        ShareSource, SharedBot, SharedRoutine, SharedSkill,
    },
};
use regex::Regex;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{Failure, Hub, bad, identity_failure, lock, not_found, trimmed};
use crate::{injection, redact};

static PATHS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(?ix)(?:"file://[^"\r\n]+"|'file://[^'\r\n]+'|file://[^\s`"'<>]+|"#,
        r#""(?:(?:~|[a-z]:)?/|[a-z]:\\|\\\\)[^"\r\n]+"|'(?:(?:~|[a-z]:)?/|[a-z]:\\|\\\\)[^'\r\n]+'|"#,
        r#"(?P<pre>^|[\s\x60"'(=<>:{\[,;])(?:(?:~|[a-z]:)/|[a-z]:\\|\\\\|/[^/\s\x60"'<>])(?:\\\x20|[^\s\x60"'<>|;,\)\]}])*)"#,
    ))
    .unwrap_or_else(|e| panic!("patrón interno de rutas: {e}"))
});
static URL_CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)[a-z][a-z0-9+.-]*://(?:[^/\s"'<>]+@[^\s"'<>]+|[^\s"'<>]+[?#][^\s"'<>]+)"#)
        .unwrap_or_else(|e| panic!("patrón interno de URL: {e}"))
});
static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}")
        .unwrap_or_else(|e| panic!("patrón interno de correo: {e}"))
});

fn sanitize(text: &str, known: &[String]) -> String {
    let concealed = injection::unicode::strip_for_scan(text);
    let redacted = redact::redact(&concealed, known);
    let urls = URL_CREDENTIALS.replace_all(&redacted, redact::MARK);
    let paths = PATHS.replace_all(&urls, "${pre}[ruta omitida]");
    let clean = EMAIL.replace_all(&paths, "[correo omitido]");
    // Si algo privado estaba partido por Unicode oculto, no se conserva su versión original.
    if clean != concealed {
        clean.into_owned()
    } else {
        text.to_owned()
    }
}

/// Edita únicamente valores de texto de la lista positiva, incluidos los tipos anidados.
fn visit_text(
    value: &mut serde_json::Value,
    visit: &mut impl FnMut(&mut String, &str),
    path: &str,
) {
    use serde_json::Value;
    match value {
        Value::String(s) => visit(s, path),
        Value::Array(a) => {
            for (i, v) in a.iter_mut().enumerate() {
                visit_text(v, visit, &format!("{path}/{}", i + 1));
            }
        }
        Value::Object(o) => {
            for (key, v) in o {
                visit_text(v, visit, &format!("{path}/{key}"));
            }
        }
        _ => {}
    }
}

fn local_routine(trigger: &RoutineTrigger) -> bool {
    trigger
        .filter()
        .is_some_and(|f| f.task_id.is_some() || f.job.is_some())
}

fn shared_routine(r: Routine) -> SharedRoutine {
    SharedRoutine {
        name: r.name,
        instruction: r.instruction,
        trigger: r.trigger,
        precheck: r.precheck,
        catch_up: r.catch_up,
        session: r.session,
        until_ms: r.until_ms,
        max_runs: r.max_runs,
        engine: r.engine,
        model: r.model,
        tools: r.tools,
    }
}

fn routine_spec(r: SharedRoutine) -> RoutineSpec {
    RoutineSpec {
        bot_id: Uuid::nil(),
        name: r.name,
        instruction: r.instruction,
        trigger: r.trigger,
        precheck: r.precheck,
        enabled: false,
        catch_up: r.catch_up,
        session: r.session,
        until_ms: r.until_ms,
        max_runs: r.max_runs,
        engine: r.engine,
        model: r.model,
        tools: r.tools,
    }
}

pub(super) fn paused(r: RoutineSpec, now: i64) -> Routine {
    Routine {
        id: Uuid::now_v7(),
        bot_id: r.bot_id,
        name: r.name,
        instruction: r.instruction,
        trigger: r.trigger,
        precheck: r.precheck,
        enabled: false,
        catch_up: r.catch_up,
        created_by: None,
        proposal_id: None,
        next_run_ms: None,
        last_run_ms: None,
        last_status: None,
        created_at_ms: now,
        updated_at_ms: now,
        session: r.session,
        until_ms: r.until_ms,
        fail_streak: 0,
        max_runs: r.max_runs,
        engine: r.engine,
        model: r.model,
        tools: r.tools,
        // No coincide con ninguna huella y no entra en el backfill de rutinas antiguas.
        approved_hash: Some("importada-sin-revisar".into()),
    }
}

fn json_error(_: serde_json::Error) -> Failure {
    bad("plantilla JSON inválida o con campos no admitidos")
}

fn encode(document: &ShareDocument) -> Result<String, Failure> {
    let out = serde_json::to_string_pretty(document).map_err(json_error)?;
    if out.len() > MAX_SHARE_BYTES {
        return Err(bad(
            "la plantilla supera 128 KiB; comparte menos bots o skills",
        ));
    }
    Ok(out)
}

/// Quita de un equipo compartido lo que solo concede la persona en la ficha, para que ni se
/// exporte ni se pueda confirmar al importarlo.
fn drop_person_only(b: &mut SharedBot, warnings: &mut Vec<String>) {
    let before = b.capabilities.len();
    b.capabilities.retain(|c| c.trim() != CAP_BOT_DESIGN);
    if b.capabilities.len() != before {
        warnings.push(format!(
            "«{}» va sin permiso para proponer agentes nuevos: actívalo en su ficha después de \
             importarlo.",
            b.name
        ));
    }
}

fn bot_spec(b: &SharedBot) -> BotSpec {
    BotSpec {
        template: b.template.clone(),
        engine: Some(b.engine.clone()),
        model: b.model.clone(),
        effort: b.effort.clone(),
        mascot: b.mascot.clone(),
        soul: trimmed(Some(b.soul.clone())),
        instructions: trimmed(Some(b.instructions.clone())),
        skip_welcome: true,
        ..BotSpec::new(&b.name)
    }
}

struct Review {
    document: ShareDocument,
    id: String,
    warnings: Vec<String>,
    blocked: bool,
}

impl Review {
    fn into_reply(self) -> Reply {
        Reply::TemplatePreview {
            document: self.document,
            preview_id: self.id,
            warnings: self.warnings,
            blocked: self.blocked,
        }
    }
}

/// Estado de un paquete instalado: lo que vio la persona y las huellas con que se calculó.
struct PackRemovalSnapshot {
    preview_id: String,
    items: Vec<PackRemovalPreviewItem>,
    current_hashes: Vec<(String, String, String)>,
}

impl Hub {
    fn pack_removal_snapshot(&self, pack: &str) -> Result<PackRemovalSnapshot, Failure> {
        if !self.dbx(|store| store.pack_is_installed(pack))? {
            return Err(not_found(format!(
                "el paquete «{pack}» no tiene una instalación registrada"
            )));
        }
        let registered = self.dbx(|store| store.pack_items(pack))?;
        let mut current_hashes = Vec::new();
        let mut names = BTreeMap::new();
        for item in &registered {
            match item.kind.as_str() {
                "bot" => {
                    if let Ok(id) = item.reference.parse::<omabot_proto::BotId>()
                        && let Some(bot) = self.dbx(|store| store.get_bot(id))?
                    {
                        current_hashes.push((
                            item.kind.clone(),
                            item.reference.clone(),
                            // Un agente traído también cambia por sus ficheros y su memoria.
                            self.import_changed(pack, "bot", &item.reference)
                                .unwrap_or_else(|| omabot_store::pack_bot_hash(&bot)),
                        ));
                        names.insert((item.kind.clone(), item.reference.clone()), bot.name);
                    }
                }
                "channel" => {
                    if let Some(channel) = self.dbx(|store| store.find_channel(&item.reference))? {
                        current_hashes.push((
                            item.kind.clone(),
                            item.reference.clone(),
                            omabot_store::pack_channel_hash(&channel),
                        ));
                        names.insert(
                            (item.kind.clone(), item.reference.clone()),
                            format!("#{}", channel.name),
                        );
                    }
                }
                "skill" => {
                    if let Ok(skill) = self.get_skill(&item.reference) {
                        current_hashes.push((
                            item.kind.clone(),
                            item.reference.clone(),
                            self.import_changed(pack, "skill", &item.reference)
                                .unwrap_or_else(|| {
                                    omabot_store::pack_skill_hash(
                                        &skill.info.name,
                                        &skill.info.description,
                                        &skill.body,
                                    )
                                }),
                        ));
                        names.insert((item.kind.clone(), item.reference.clone()), skill.info.name);
                    } else if self
                        .skills
                        .has_retired_skill(&item.reference)
                        .map_err(bad)?
                    {
                        current_hashes.push((
                            item.kind.clone(),
                            item.reference.clone(),
                            item.installed_hash.clone(),
                        ));
                        names.insert(
                            (item.kind.clone(), item.reference.clone()),
                            item.reference.clone(),
                        );
                    }
                }
                _ => {}
            }
        }
        let preview = self.dbx(|store| store.preview_pack_removal(pack, &current_hashes))?;
        let items = preview
            .into_iter()
            .map(|entry| {
                let key = (entry.item.kind.clone(), entry.item.reference.clone());
                let name = names
                    .remove(&key)
                    .unwrap_or_else(|| entry.item.reference.clone());
                let (retention, reason) = match entry.retention {
                    None => (None, None),
                    Some(omabot_store::PackItemRetention::Missing) => (
                        Some(PackRetention::Missing),
                        Some("Ya no existe: lo has borrado o ha desaparecido."),
                    ),
                    Some(omabot_store::PackItemRetention::Edited) => (
                        Some(PackRetention::Edited),
                        Some("Lo has cambiado desde que se instaló."),
                    ),
                    Some(omabot_store::PackItemRetention::Shared) => (
                        Some(PackRetention::Shared),
                        Some("Lo usa otro paquete o un bot que se conserva."),
                    ),
                    Some(omabot_store::PackItemRetention::HasDeliveries) => (
                        Some(PackRetention::HasDeliveries),
                        Some("Tiene mensajes o entregas que se conservan."),
                    ),
                    Some(omabot_store::PackItemRetention::Protected) => (
                        Some(PackRetention::Protected),
                        Some("Es el bot principal; conserva su puesto y sus conversaciones."),
                    ),
                };
                PackRemovalPreviewItem {
                    kind: entry.item.kind,
                    reference: entry.item.reference,
                    name,
                    retention,
                    retention_reason: reason.map(str::to_owned),
                }
            })
            .collect();
        let snapshot = serde_json::to_vec(&(pack, &current_hashes, &items)).map_err(json_error)?;
        let preview_id = format!("{:x}", Sha256::digest(snapshot));
        Ok(PackRemovalSnapshot {
            preview_id,
            items,
            current_hashes,
        })
    }

    pub(crate) fn preview_pack_removal(&self, pack: &str) -> Result<Reply, Failure> {
        let PackRemovalSnapshot {
            preview_id, items, ..
        } = self.pack_removal_snapshot(pack)?;
        Ok(Reply::PackRemovalPreview {
            pack: pack.to_owned(),
            preview_id,
            items,
        })
    }

    pub(crate) fn remove_pack(&self, pack: &str, preview_id: &str) -> Result<Reply, Failure> {
        let _config = lock(&self.config_lock);
        let _skills = lock(&self.skill_writes);
        let snapshot = self.pack_removal_snapshot(pack)?;
        let current_hashes = snapshot.current_hashes;
        if snapshot.preview_id != preview_id {
            return Err((
                ErrorCode::Conflict,
                "el estado del paquete ha cambiado desde la vista previa; vuelve a revisarlo"
                    .into(),
            ));
        }

        // En un agente traído, el bot y su canal van juntos: mientras se comprueba y se retira nadie
        // le apunta recuerdos, decide sus propuestas ni escribe en la base.
        let imported = super::agent_import::is_import(pack);
        let _memory = imported.then(|| lock(&self.memory_lock));
        let _profile = imported.then(|| lock(&self.profile_lock));
        let mut removed = Vec::new();
        let mut failed = Vec::new();
        let mut eligible = snapshot
            .items
            .into_iter()
            .filter(|item| item.retention.is_none())
            .collect::<Vec<_>>();
        eligible.sort_by_key(|item| match item.kind.as_str() {
            "channel" => 0,
            "bot" => 1,
            "skill" => 2,
            _ => 3,
        });
        let own_channel = eligible
            .iter()
            .find(|item| imported && item.kind == "channel")
            .map(|item| item.reference.clone());
        for item in eligible {
            if imported && item.kind == "channel" {
                continue; // Con su bot.
            }
            if imported && let Some(reason) = self.import_changed(pack, &item.kind, &item.reference)
            {
                failed.push(PackRemovalFailure {
                    kind: item.kind,
                    reference: item.reference,
                    name: item.name,
                    reason,
                });
                continue;
            }
            if item.kind == "skill" {
                let result = self.skills.remove_with_record(&item.reference, || {
                    self.dbx(|store| {
                        store.record_pack_removal(pack, "skill", &item.reference, preview_id)
                    })
                    .map_err(|(_, reason)| reason)
                });
                if let Err(reason) = result {
                    failed.push(PackRemovalFailure {
                        kind: item.kind,
                        reference: item.reference,
                        name: item.name,
                        reason,
                    });
                    continue;
                }
                removed.push(item.clone());
                let cleanup = self
                    .dbx(|store| store.forget_pack_skill(&item.reference))
                    .and_then(|()| {
                        self.dbx(|store| store.remove_skill_everywhere(&item.reference))
                            .map(|_| ())
                    });
                if let Err((_, reason)) = cleanup {
                    failed.push(PackRemovalFailure {
                        kind: item.kind,
                        reference: item.reference,
                        name: item.name,
                        reason: skill_cleanup_failure_reason(&reason),
                    });
                } else {
                    self.skills_changed(None);
                }
                continue;
            }

            let result = match item.kind.as_str() {
                "bot" if imported => self
                    .remove_imported_bot(
                        pack,
                        &item.reference,
                        own_channel.as_deref(),
                        preview_id,
                        &current_hashes,
                    )
                    .map(|()| true),
                "bot" => self
                    .dbx(|store| store.remove_pack_bot(pack, &item.reference, preview_id))
                    .map_err(|(_, reason)| reason)
                    .and_then(|did_remove| {
                        if !did_remove {
                            return Ok(false);
                        }
                        let id = item
                            .reference
                            .parse::<omabot_proto::BotId>()
                            .map_err(|_| "la referencia del bot no es válida".to_owned())?;
                        self.finish_bot_deletion(id);
                        tracing::info!(bot = %id, "bot retirado al quitar paquete");
                        self.emit(Event::BotDeleted { bot_id: id });
                        Ok(true)
                    }),
                "channel" => self
                    .dbx(|store| {
                        store.remove_pack_channel(
                            pack,
                            &item.reference,
                            preview_id,
                            &current_hashes,
                        )
                    })
                    .map_err(|(_, reason)| reason)
                    .inspect(|did_remove| {
                        if *did_remove
                            && let Ok(Some(channel)) =
                                self.dbx(|store| store.find_channel(&item.reference))
                        {
                            self.emit(Event::ChannelUpdated { channel });
                        }
                    }),
                _ => Err("tipo de recurso desconocido".to_owned()),
            };
            match result {
                Ok(true) => removed.push(item),
                Ok(false) => failed.push(PackRemovalFailure {
                    kind: item.kind,
                    reference: item.reference,
                    name: item.name,
                    reason: "El recurso dejó de ser elegible; vuelve a generar la vista previa."
                        .into(),
                }),
                Err(reason) => failed.push(PackRemovalFailure {
                    kind: item.kind,
                    reference: item.reference,
                    name: item.name,
                    reason,
                }),
            }
        }
        if let Err((_, reason)) = self.dbx(|store| store.forget_empty_pack_installs(pack)) {
            failed.push(PackRemovalFailure {
                kind: "pack".into(),
                reference: pack.to_owned(),
                name: pack.to_owned(),
                reason,
            });
        }
        Ok(Reply::PackRemoved {
            pack: pack.to_owned(),
            removed,
            failed,
        })
    }

    fn share_bot(&self, bot: Bot, warnings: &mut Vec<String>) -> Result<SharedBot, Failure> {
        let mut routines = Vec::new();
        for r in self.list_routines(Some(bot.id))? {
            if local_routine(&r.trigger) {
                warnings.push("Se ha omitido una rutina ligada a una tarea u orden local.".into());
            } else {
                routines.push(shared_routine(r));
            }
        }
        let skills = self.dbx(|s| s.bot_skills(bot.id))?;
        let mascot = bot
            .mascot
            .or_else(|| {
                bot.template
                    .as_deref()
                    .and_then(crate::templates::by_id)
                    .map(|t| t.mascot.clone())
            })
            .or_else(|| {
                let colors = ["#bb9af7", "#9ece6a", "#e0af68", "#f7768e"];
                let eyes = omabot_proto::MASCOT_EYES;
                let mut m = omabot_proto::MascotLook::new(
                    "nube",
                    "solido",
                    colors[(bot.mascot_seed % 4) as usize],
                );
                m.eyes = eyes[(bot.mascot_seed >> 8) as usize % eyes.len()].into();
                Some(m)
            });
        Ok(SharedBot {
            name: bot.name,
            template: bot.template,
            engine: bot.engine,
            model: bot.model,
            effort: bot.effort,
            mascot,
            soul: self
                .identity
                .bot_file(bot.id, BOT_FILE_SOUL)
                .map_err(identity_failure)?
                .content,
            instructions: self
                .identity
                .bot_file(bot.id, BOT_FILE_AGENTS)
                .map_err(identity_failure)?
                .content,
            capabilities: bot.capabilities,
            routines,
            skills,
        })
    }

    pub(super) async fn export_template(&self, source: ShareSource) -> Result<Reply, Failure> {
        let mut document = ShareDocument {
            version: SHARE_VERSION,
            team: None,
            bots: Vec::new(),
            skills: Vec::new(),
        };
        let mut warnings = Vec::new();
        let mut known = redact::process_known();
        known.extend(redact::KnownSecrets::known_secrets(self));
        if matches!(source, ShareSource::Development) {
            document.team = Some("equipo-desarrollo".into());
            for id in ["coordinator", "developer", "reviewer", "planner"] {
                let t = crate::templates::by_id(id).ok_or_else(|| {
                    (
                        ErrorCode::Internal,
                        "falta un papel del equipo de desarrollo".into(),
                    )
                })?;
                document.bots.push(SharedBot {
                    name: t.name.clone(),
                    template: Some(t.id.clone()),
                    engine: "default".into(),
                    model: None,
                    effort: None,
                    mascot: Some(t.mascot.clone()),
                    soul: t.soul.clone(),
                    instructions: t.instructions.clone(),
                    capabilities: t.capabilities.clone(),
                    routines: Vec::new(),
                    skills: Vec::new(),
                });
            }
        } else {
            let bots = match source {
                ShareSource::Bot { id } => vec![self.active_bot(id)?],
                ShareSource::Team {
                    channel: Some(reference),
                } => {
                    let channel = self.team_channel(&reference)?;
                    document.team = Some(if channel.name == DEFAULT_CHANNEL {
                        "equipo-compartido".into()
                    } else {
                        channel.name.clone()
                    });
                    if channel.members.is_empty() {
                        self.dbx(|s| s.list_bots())?
                    } else {
                        let all = self.dbx(|s| s.list_bots())?;
                        channel
                            .members
                            .iter()
                            .filter_map(|id| all.iter().find(|bot| bot.id == *id).cloned())
                            .collect()
                    }
                }
                ShareSource::Team { channel: None } => {
                    document.team = Some("equipo-compartido".into());
                    self.dbx(|s| s.list_bots())?
                }
                ShareSource::Development => return Err(bad("origen de plantilla inválido")),
            };
            if bots.is_empty() || bots.len() > MAX_SHARE_BOTS {
                return Err(bad("la plantilla admite entre 1 y 32 bots"));
            }
            let mut secret_refs = self.dbx(|s| {
                let mut refs: BTreeSet<_> = s
                    .list_engine_configs()?
                    .into_iter()
                    .filter_map(|engine| engine.secret_ref)
                    .collect();
                for plugin in s.list_plugins()? {
                    refs.extend(plugin.secret_refs.into_values());
                }
                Ok(refs)
            })?;
            for bot in bots {
                // Incluye valores de los bots aún no usados desde el arranque. Nunca se
                // exportan referencias del llavero, nombres de variables ni valores.
                secret_refs.extend(
                    self.dbx(|s| s.bot_secret_refs(bot.id))?
                        .into_iter()
                        .map(|(_, r)| r),
                );
                let mut shared = self.share_bot(bot, &mut warnings)?;
                drop_person_only(&mut shared, &mut warnings);
                document.bots.push(shared);
            }
            for reference in secret_refs {
                if let Some(value) = self.read_secret(Some(reference)).await? {
                    known.push(value);
                }
            }
            let names: BTreeSet<_> = document
                .bots
                .iter()
                .flat_map(|b| b.skills.iter().cloned())
                .collect();
            for name in names {
                let skill = self.get_skill(&name)?;
                document.skills.push(SharedSkill {
                    name,
                    description: skill.info.description,
                    body: skill.body,
                });
            }
        }
        // Un filtro u orden no se retoca silenciosamente: podría cambiar lo que ejecuta.
        for b in &mut document.bots {
            b.routines.retain(|r| {
                let portable = ![serde_json::to_value(&r.trigger), serde_json::to_value(&r.precheck)]
                    .into_iter()
                    .any(|v| v.is_err() || changed_value(v.ok(), &known));
                if !portable {
                    warnings.push("Se ha omitido una rutina con datos privados en su disparador o precomprobación.".into());
                }
                portable
            });
        }
        // Los identificadores que no sobreviven a la redacción no deben desalinear referencias
        // ni convertirse en capacidades distintas. Se omite la exportación en esos casos.
        let mut value = serde_json::to_value(&document).map_err(json_error)?;
        let mut changed = false;
        let mut broken = false;
        visit_text(
            &mut value,
            &mut |s, path| {
                let clean = sanitize(s, &known);
                if clean != *s {
                    changed = true;
                    if !share_free_text(path) {
                        broken = true;
                    }
                    *s = clean;
                }
            },
            "",
        );
        if broken {
            return Err(bad(
                "hay datos privados en un nombre técnico; cámbialo antes de exportar",
            ));
        }
        if changed {
            warnings.push("Se han redactado datos privados de la plantilla.".into());
        }
        let document = serde_json::from_value(value).map_err(json_error)?;
        Ok(Reply::TemplateExport {
            document: encode(&document)?,
            warnings,
        })
    }

    fn review_template(&self, raw: &str) -> Result<Review, Failure> {
        if raw.len() > MAX_SHARE_BYTES {
            return Err(bad("la plantilla supera 128 KiB"));
        }
        let document = serde_json::from_str(raw).map_err(json_error)?;
        self.review_share(document, raw, Vec::new(), false)
    }

    fn review_share(
        &self,
        mut document: ShareDocument,
        raw: &str,
        mut warnings: Vec<String>,
        draft: bool,
    ) -> Result<Review, Failure> {
        if document.version != SHARE_VERSION {
            return Err(bad("versión de plantilla no admitida"));
        }
        if document.bots.is_empty()
            || document.bots.len() > MAX_SHARE_BOTS
            || (document.team.is_none() && document.bots.len() != 1)
        {
            return Err(bad(
                "una plantilla sin equipo debe tener un bot; un equipo admite de 1 a 32",
            ));
        }
        let mut value = serde_json::to_value(document).map_err(json_error)?;
        let mut blocked = false;
        let mut known = redact::process_known();
        known.extend(redact::KnownSecrets::known_secrets(self));
        // No se citan fragmentos sin sanear ni se ejecutan textos. El escáner mira también
        // cadenas anidadas (precomprobaciones, filtros, skills e identificadores).
        visit_text(
            &mut value,
            &mut |s, path| {
                if s.is_empty() {
                    return;
                }
                let scan = injection::scan(s);
                match scan.action(injection::InjectionMode::Block) {
                    injection::Action::Pass => {}
                    action => {
                        blocked |= action == injection::Action::Block;
                        if warnings.len() < 64 {
                            warnings.push(format!("{path}: {}", scan.reasons()));
                        }
                    }
                }
                let clean = sanitize(s, &known);
                let visible = injection::unicode::reveal(&clean).text;
                if &clean != s {
                    blocked = true;
                    if warnings.len() < 64 {
                        warnings.push(format!(
                            "{path}: contiene un dato privado; retíralo del fichero"
                        ));
                    }
                }
                *s = visible;
            },
            "",
        );
        document = serde_json::from_value(value).map_err(json_error)?;
        if !blocked {
            blocked = self.validate_share_document(&mut document, &mut warnings, draft)?;
        }
        let canonical = encode(&document)?;
        let mut hash = Sha256::new();
        hash.update(self.share_nonce.as_bytes());
        if draft {
            hash.update(b"agente-externo\0");
        }
        hash.update(raw.as_bytes());
        hash.update([0]);
        hash.update(canonical.as_bytes());
        let id = format!("{:x}", hash.finalize());
        Ok(Review {
            document,
            id,
            warnings,
            blocked,
        })
    }

    fn validate_share_document(
        &self,
        document: &mut ShareDocument,
        warnings: &mut Vec<String>,
        draft: bool,
    ) -> Result<bool, Failure> {
        if let Some(team) = &mut document.team {
            *team = super::channels::channel_name(team)?;
            if team == DEFAULT_CHANNEL {
                return Err(bad("la plantilla no puede sustituir el canal general"));
            }
        }
        let mut skills = BTreeSet::new();
        for s in &document.skills {
            crate::skills::validate_new(&s.name, &s.description, &s.body).map_err(bad)?;
            if !skills.insert(s.name.as_str()) {
                return Err(bad("la plantilla contiene skills repetidas"));
            }
        }
        let now = now_ms();
        let mut names = BTreeSet::new();
        for b in &mut document.bots {
            drop_person_only(b, warnings);
            let spec = self.validate_spec(bot_spec(b))?;
            b.name = spec.name;
            b.engine = spec.engine.unwrap_or_default();
            b.template = spec.template;
            b.model = spec.model;
            b.effort = spec.effort;
            b.soul = spec.soul.unwrap_or_default();
            b.instructions = spec.instructions.unwrap_or_default();
            if !names.insert(b.name.to_lowercase()) {
                return Err(bad("la plantilla contiene nombres de bot repetidos"));
            }
            let mut caps = BTreeSet::new();
            for cap in &b.capabilities {
                let plugin = cap
                    .strip_prefix(PLUGIN_CAPABILITY_PREFIX)
                    .is_some_and(|id| !id.is_empty());
                if !(plugin || TOOL_CAPABILITIES.contains(&cap.as_str())) || !caps.insert(cap) {
                    return Err(bad(
                        "la plantilla contiene capacidades desconocidas o repetidas",
                    ));
                }
            }
            if b.skills.len() > MAX_BOT_SKILLS
                || b.skills.iter().any(|name| !skills.contains(name.as_str()))
            {
                return Err(bad(
                    "la plantilla hace referencia a skills ausentes o excede el límite por bot",
                ));
            }
            if b.routines.len() > MAX_ROUTINES_PER_BOT {
                return Err(bad("la plantilla supera el límite de rutinas por bot"));
            }
            for r in &b.routines {
                let spec = routine_spec(r.clone());
                spec.validate_basic().map_err(bad)?;
                if local_routine(&r.trigger) {
                    return Err(bad(
                        "la plantilla no admite rutinas ligadas a una tarea u orden local",
                    ));
                }
                if let RoutineTrigger::Cron { expr, tz } = &r.trigger {
                    let gap = crate::routines::min_cron_gap_ms(expr, tz.as_deref(), now, 48)
                        .map_err(bad)?;
                    if gap < MIN_ROUTINE_INTERVAL_MS {
                        return Err(bad(
                            "una rutina se ejecutaría más de una vez cada cinco minutos",
                        ));
                    }
                }
            }
        }
        // El borrador es portable. La comprobación de colisiones se hace al crear el bot.
        if draft {
            return Ok(false);
        }
        let existing = self.dbx(|s| s.list_bots())?;
        let bot_conflict = existing
            .iter()
            .any(|b| names.contains(&b.name.to_lowercase()));
        if bot_conflict {
            warnings.push("Ya hay un bot con el mismo nombre. Cambia el nombre en el fichero antes de importar.".into());
        }
        let channel_conflict = match document.team.as_deref() {
            Some(team) => self.dbx(|s| s.find_channel(team))?.is_some(),
            None => false,
        };
        if channel_conflict {
            warnings.push(
                "Ya existe el canal del equipo. Cambia su nombre en el fichero antes de importar."
                    .into(),
            );
        }
        Ok(bot_conflict || channel_conflict)
    }

    pub(super) fn preview_template(&self, raw: &str) -> Result<Reply, Failure> {
        Ok(self.review_template(raw)?.into_reply())
    }

    fn review_external_agent(&self, source: &ExternalAgent) -> Result<Review, Failure> {
        let (document, warnings) = super::external_agents::convert(source).map_err(bad)?;
        let raw = serde_json::to_string(source).map_err(json_error)?;
        self.review_share(document, &raw, warnings, true)
    }

    pub(super) fn preview_external_agent(&self, source: &ExternalAgent) -> Result<Reply, Failure> {
        Ok(self.review_external_agent(source)?.into_reply())
    }

    pub(super) fn prepare_external_draft(
        &self,
        source: &ExternalAgent,
        preview_id: &str,
    ) -> Result<Reply, Failure> {
        let review = self.review_external_agent(source)?;
        if review.blocked {
            return Err((
                ErrorCode::Forbidden,
                "el borrador está bloqueado; revisa los avisos de la vista previa".into(),
            ));
        }
        if review.id != preview_id {
            return Err(bad("el origen ha cambiado; vuelve a revisarlo"));
        }
        Ok(Reply::TemplateExport {
            document: encode(&review.document)?,
            warnings: review.warnings,
        })
    }

    /// Escribe la identidad de un bot recién importado y lo anuncia.
    pub(super) fn publish_imported_bot(
        &self,
        bot: &Bot,
        channel: omabot_proto::Channel,
        warnings: &mut Vec<String>,
    ) {
        for (file, content) in [
            (BOT_FILE_SOUL, &bot.soul),
            (BOT_FILE_AGENTS, &bot.instructions),
        ] {
            if self
                .identity
                .write_bot_file(bot.id, file, content.as_deref().unwrap_or_default())
                .is_err()
            {
                warnings.push(format!(
                    "No se pudo escribir {file}; se conserva la copia en SQLite."
                ));
            }
        }
        self.record_version_logged(bot.id, omabot_proto::BotVersionSource::Initial);
        self.emit(Event::ChannelCreated { channel });
        self.reactions.register(bot.id);
        self.emit(Event::BotCreated { bot: bot.clone() });
    }

    pub(super) fn import_template(
        &self,
        raw: &str,
        id: &str,
        grants: &[ShareGrant],
        origin: Option<&omabot_proto::sharing::PackOrigin>,
    ) -> Result<Reply, Failure> {
        let _guard = lock(&self.config_lock);
        let Review {
            document,
            id: expected,
            blocked,
            ..
        } = self.review_template(raw)?;
        if id != expected {
            return Err(bad(
                "la vista previa no corresponde a este fichero; vuelve a revisarlo",
            ));
        }
        if blocked {
            return Err((
                ErrorCode::Forbidden,
                "la plantilla está bloqueada; revisa los avisos de la vista previa".into(),
            ));
        }
        if let Some(origin) = origin {
            if origin.version < 1 {
                return Err(bad("la versión del paquete debe ser al menos 1"));
            }
            crate::skills::validate_new(
                &origin.pack,
                "Paquete de ejemplo",
                "Instalación del paquete.",
            )
            .map_err(bad)?;
        }
        let mut specs: Vec<_> = document.bots.iter().map(bot_spec).collect();
        for grant in grants {
            let Some(i) = grant.bot.checked_sub(1).filter(|i| *i < specs.len()) else {
                return Err(bad(
                    "la capacidad confirmada no corresponde a un bot de la vista previa",
                ));
            };
            if !TOOL_CAPABILITIES.contains(&grant.capability.as_str())
                || !document.bots[i].capabilities.contains(&grant.capability)
                || specs[i].capabilities.contains(&grant.capability)
            {
                return Err(bad(
                    "solo se pueden confirmar capacidades propuestas, sin repetir y sin complementos",
                ));
            }
            specs[i].capabilities.push(grant.capability.clone());
        }
        for spec in &specs {
            super::only_person_grants(&spec.capabilities, &[])?;
        }
        let now = now_ms();
        let staged = specs
            .into_iter()
            .zip(document.bots)
            .map(|(spec, b)| {
                let routines = b
                    .routines
                    .into_iter()
                    .map(|r| paused(routine_spec(r), now))
                    .collect();
                let rules = super::permissions::initial_rules(&spec)?;
                Ok((spec, routines, rules))
            })
            .collect::<Result<_, Failure>>()?;

        let copies =
            self.dbx(|s| s.import_template(staged, document.team.as_deref(), origin, id))?;
        let mut warnings = Vec::new();
        let mut ids = Vec::new();
        for (bot, channel) in copies.bots {
            ids.push(bot.id);
            self.publish_imported_bot(&bot, channel, &mut warnings);
        }
        let channel = copies.team.map(|channel| {
            let id = channel.id;
            self.emit(Event::ChannelCreated { channel });
            id
        });
        for routine in copies.routines {
            self.emit(Event::RoutineChanged { routine });
        }
        for skill in document.skills {
            if self.skills.exists(&skill.name) {
                warnings.push(format!(
                    "No se ha sustituido la skill «{}» que ya existe.",
                    skill.name
                ));
            } else {
                match self.dbx(|s| s.skill_is_assigned(&skill.name)) {
                    Ok(false) => {
                        match self.create_skill(&skill.name, &skill.description, &skill.body, false)
                        {
                            // Tras crearla: si el registro falla, queda sin dueño y se conserva.
                            Ok(saved) => {
                                let hash = omabot_store::pack_skill_hash(
                                    &skill.name,
                                    &saved.info.description,
                                    &saved.body,
                                );
                                if let Some(install) = &copies.install_id
                                    && self
                                        .dbx(|s| s.register_pack_skill(install, &skill.name, &hash))
                                        .is_err()
                                {
                                    warnings.push(format!(
                                        "La skill «{}» se ha instalado, pero no consta que venga \
                                         del paquete.",
                                        skill.name
                                    ));
                                }
                            }
                            Err(_) => warnings
                                .push(format!("No se pudo guardar la skill «{}».", skill.name)),
                        }
                    }
                    Ok(true) => warnings.push(format!(
                        "No se ha instalado la skill «{}»: su nombre ya está asignado a otro bot.",
                        skill.name
                    )),
                    _ => warnings.push(format!("No se pudo guardar la skill «{}».", skill.name)),
                }
            }
        }
        Ok(Reply::TemplateImported {
            bots: ids,
            channel,
            warnings,
        })
    }
}

fn skill_cleanup_failure_reason(reason: &str) -> String {
    format!("La skill quedó apartada en .retiradas, pero falló la limpieza: {reason}")
}

fn changed_value(value: Option<serde_json::Value>, known: &[String]) -> bool {
    let Some(mut value) = value else { return true };
    let mut changed = false;
    visit_text(
        &mut value,
        &mut |s, _| changed |= sanitize(s, known) != *s,
        "",
    );
    changed
}

fn share_free_text(path: &str) -> bool {
    // Los nombres visibles de bots y rutinas admiten marcadores. Los de skills no:
    // son identificadores de ficheros y referencias.
    let fields: Vec<_> = path.split('/').collect();
    matches!(
        fields.as_slice(),
        ["", "bots", _, "name" | "soul" | "instructions"]
            | ["", "bots", _, "routines", _, "name" | "instruction"]
            | ["", "skills", _, "description" | "body"]
    )
}

#[cfg(test)]
mod tests {
    use super::skill_cleanup_failure_reason;

    #[test]
    fn skill_cleanup_failure_notice_says_skill_was_parked() {
        assert_eq!(
            skill_cleanup_failure_reason("error de prueba"),
            "La skill quedó apartada en .retiradas, pero falló la limpieza: error de prueba"
        );
    }
}
