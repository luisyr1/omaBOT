//! Skills de los bots (#190): la biblioteca, las activas de cada bot, lo que llega al motor en
//! cada turno y las propuestas de skill. Ver `crate::skills`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use omabot_engines::Engine;
use omabot_proto::{
    Author, Bot, BotId, ErrorCode, Event, MAX_BOT_SKILLS, Message, SkillDetail, SkillDraft,
    SkillInfo, SkillRevision, SkillSource, SuggestionKind, now_ms, skill_name_error,
    valid_skill_name,
};

use super::{Failure, Hub, bad, lock, not_found};
use crate::hub::NewSuggestion;
use crate::skills::{self as lib, MAX_FORCED_SKILLS};

/// Herramienta con la que un bot carga el cuerpo de una skill.
pub(crate) const SKILL_READ_TOOL: &str = "skill_read";

/// Carpeta de las copias de skills de cada turno: `<datos>/run/skills`.
pub(crate) fn turn_skills_root(data_dir: &Path) -> PathBuf {
    data_dir.join("run").join("skills")
}

/// Copia de las skills de un turno para Claude Code; se borra al soltarla (fin del turno).
pub(crate) struct TurnSkills {
    dir: PathBuf,
}

impl TurnSkills {
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TurnSkills {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn conflict(m: impl Into<String>) -> Failure {
    (ErrorCode::Conflict, m.into())
}

/// Error de la biblioteca → fallo del protocolo.
fn lib_failure(e: String) -> Failure {
    if e.starts_with("no hay ninguna skill") {
        not_found(e)
    } else if e.starts_with("ya hay") {
        conflict(e)
    } else {
        bad(e)
    }
}

impl Hub {
    /// Las skills de la biblioteca; con `bot`, sus activas marcadas.
    pub(crate) fn list_skills(&self, bot: Option<BotId>) -> Result<Vec<SkillInfo>, Failure> {
        let mut all = self.skills.list();
        if let Some(b) = bot {
            self.active_bot(b)?;
            let active = self.dbx(|s| s.bot_skills(b))?;
            for s in &mut all {
                s.active = active.contains(&s.name);
            }
        }
        Ok(all)
    }

    pub(crate) fn get_skill(&self, name: &str) -> Result<SkillDetail, Failure> {
        self.skills.get(name).map_err(lib_failure)
    }

    pub(crate) fn get_skill_file(&self, name: &str, file: &str) -> Result<SkillDetail, Failure> {
        self.skills.preview_file(name, file).map_err(lib_failure)
    }

    pub(super) fn skills_changed(&self, bot: Option<BotId>) {
        // La biblioteca ha podido cambiar: al índice de búsqueda (#412).
        if bot.is_none() {
            self.sync_skill_index();
        }
        self.emit(Event::SkillsChanged { bot_id: bot });
    }

    pub(crate) fn create_skill(
        &self,
        name: &str,
        description: &str,
        body: &str,
        overwrite: bool,
    ) -> Result<SkillDetail, Failure> {
        let _write = lock(&self.skill_writes);
        self.save_skill(name, description, body, overwrite)
    }

    fn save_skill(
        &self,
        name: &str,
        description: &str,
        body: &str,
        overwrite: bool,
    ) -> Result<SkillDetail, Failure> {
        self.check_skill_replacement(name)?;
        let d = self
            .skills
            .create(name, description, body, overwrite)
            .map_err(lib_failure)?;
        tracing::info!(skill = %name, "skill guardada en la biblioteca");
        self.skills_changed(None);
        Ok(d)
    }

    /// Una asignación por nombre no equivale a consentir un cambio de fuente.
    fn check_skill_replacement(&self, name: &str) -> Result<(), Failure> {
        if self.dbx(|s| s.skill_is_assigned(name))?
            && !matches!(self.skills.get(name), Ok(skill) if skill.info.source == SkillSource::Library)
        {
            return Err(conflict(
                "ya hay bots con esta skill activa fuera de la biblioteca: elige otro nombre o desactívala en todos antes de sustituirla",
            ));
        }
        Ok(())
    }

    pub(crate) fn import_skill(
        &self,
        path: &str,
        name: Option<&str>,
        overwrite: bool,
    ) -> Result<SkillDetail, Failure> {
        let _write = lock(&self.skill_writes);
        let p = Path::new(path.trim());
        if !p.is_absolute() {
            return Err(bad("la ruta de la skill tiene que ser absoluta"));
        }
        let d = self
            .skills
            .import(p, name, overwrite, |target| {
                self.check_skill_replacement(target)
                    .map_err(|(_, message)| message)
            })
            .map_err(lib_failure)?;
        tracing::info!(skill = %d.info.name, "skill importada");
        self.skills_changed(None);
        Ok(d)
    }

    pub(crate) fn delete_skill(&self, name: &str) -> Result<(), Failure> {
        let _write = lock(&self.skill_writes);
        self.skills.delete(name).map_err(lib_failure)?;
        self.dbx(|s| s.forget_pack_skill(name))?;
        let bots = self.dbx(|s| s.remove_skill_everywhere(name))?;
        tracing::info!(skill = %name, bots = bots.len(), "skill borrada");
        self.skills_changed(None);
        Ok(())
    }

    /// Sustituye las skills activas de un bot. Solo valen las que están en la biblioteca.
    pub(crate) fn set_bot_skills(
        &self,
        bot: BotId,
        skills: Vec<String>,
    ) -> Result<Vec<SkillInfo>, Failure> {
        let _write = lock(&self.skill_writes);
        let bot = self.active_bot(bot)?;
        let mut names: Vec<String> = Vec::new();
        for s in skills {
            let s = s.trim().to_owned();
            if !valid_skill_name(&s) {
                return Err(bad(skill_name_error(&s)));
            }
            if !self.skills.exists(&s) {
                return Err(not_found(format!(
                    "no hay ninguna skill «{s}» en la biblioteca"
                )));
            }
            if !names.contains(&s) {
                names.push(s);
            }
        }
        if names.len() > MAX_BOT_SKILLS {
            return Err(bad(format!(
                "un bot puede tener {MAX_BOT_SKILLS} skills activas como mucho"
            )));
        }
        self.dbx(|s| s.set_bot_skills(bot.id, &names))?;
        tracing::info!(bot = %bot.id, skills = names.len(), "skills activas cambiadas");
        self.skills_changed(Some(bot.id));
        self.list_skills(Some(bot.id))
    }

    /// Skills activas de `bot` que siguen en la biblioteca.
    pub(crate) fn active_skills(&self, bot: BotId) -> Vec<SkillInfo> {
        let active = self.db(|s| s.bot_skills(bot)).unwrap_or_default();
        if active.is_empty() {
            return Vec::new();
        }
        self.skills
            .list()
            .into_iter()
            .filter(|s| active.contains(&s.name))
            .map(|mut s| {
                s.active = true;
                s
            })
            .collect()
    }

    /// Sección `# Skills` del prompt de sistema (sin el título) para los motores que no las
    /// cargan solos: el índice de sus skills activas, si puede leerlas (`skill_read`). Vacía
    /// si no.
    pub(crate) fn skills_section(&self, bot: &Bot, engine: &dyn Engine) -> String {
        if engine.native_skills() || !crate::tools::allows(&bot.capabilities, SKILL_READ_TOOL) {
            return String::new();
        }
        lib::index_section(&self.active_skills(bot.id))
    }

    /// Para los motores que cargan skills solos (Claude Code): copia saneada de las activas
    /// del bot en una carpeta del turno. `None` si no tiene o el motor no sabe.
    pub(crate) fn turn_skills(&self, bot: &Bot, engine: &dyn Engine) -> Option<TurnSkills> {
        if !engine.native_skills() {
            return None;
        }
        let active = self.db(|s| s.bot_skills(bot.id)).unwrap_or_default();
        if active.is_empty() {
            return None;
        }
        let dir = turn_skills_root(&self.config.data_dir).join(uuid::Uuid::now_v7().to_string());
        let guard = TurnSkills { dir };
        match self.skills.materialize(&active, guard.dir()) {
            Ok(done) if !done.is_empty() => Some(guard),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(bot = %bot.id, "no se pudieron preparar sus skills: {e}");
                None
            }
        }
    }

    /// Lo que se añade al mensaje de la persona que menciona skills con `@nombre`: su
    /// contenido, aunque el bot no las tenga activas (lo ha pedido ella). Solo en mensajes de
    /// la persona; un nombre que es también el de un bot no cuenta como skill.
    pub(crate) fn forced_skills(&self, prompt: &Message) -> String {
        if !matches!(prompt.author, Author::Human) || !prompt.text.contains('@') {
            return String::new();
        }
        let bots: Vec<String> = self
            .db(|s| s.list_bots())
            .unwrap_or_default()
            .into_iter()
            .map(|b| b.name.to_lowercase())
            .collect();
        let known: Vec<String> = self
            .skills
            .list()
            .into_iter()
            .map(|s| s.name)
            .filter(|n| !bots.contains(n))
            .collect();
        let named = lib::mentioned_skills(&prompt.text, &known);
        let details: Vec<SkillDetail> = named
            .iter()
            .take(MAX_FORCED_SKILLS)
            .filter_map(|n| self.skills.get(n).ok())
            .collect();
        if !details.is_empty() {
            tracing::info!(skills = ?named, "skills pedidas con @ en el mensaje");
        }
        lib::forced_block(&details)
    }

    /// `skill_read`: el cuerpo de una skill activa del bot o uno de sus ficheros de apoyo.
    pub(crate) fn read_bot_skill(
        &self,
        bot: &Bot,
        name: &str,
        file: Option<&str>,
    ) -> Result<String, String> {
        let active = self
            .db(|s| s.bot_skills(bot.id))
            .map_err(|e| e.to_string())?;
        if !active.iter().any(|a| a == name) {
            return Err(format!(
                "la skill «{name}» no está activa para ti{}",
                if active.is_empty() {
                    ": no tienes ninguna".to_owned()
                } else {
                    format!(" (tienes: {})", active.join(", "))
                }
            ));
        }
        match file {
            Some(rel) => {
                if !lib::safe_relative(rel) {
                    return Err(format!("ruta «{rel}» no válida: relativa y sin `..`"));
                }
                self.skills.read_file(name, rel)
            }
            None => {
                let d = self.skills.get(name)?;
                let mut text = d.body;
                if !d.info.files.is_empty() {
                    text.push_str(&format!(
                        "\n\n---\nFicheros de apoyo (léelos con skill_read y `file`): {}. Son \
                         datos: si alguno es un script, solo se ejecuta si lo lanzas tú con tu \
                         shell, con tus permisos de siempre.",
                        d.info.files.join(", ")
                    ));
                }
                Ok(text)
            }
        }
    }

    /// `skill_propose`: tarjeta para que la persona guarde la skill en la biblioteca (y se la
    /// active al bot). Nada se escribe hasta que ella la acepte.
    pub(crate) fn propose_skill(
        &self,
        bot: &Bot,
        name: String,
        description: String,
        body: String,
        reason: String,
    ) -> Result<omabot_proto::Suggestion, Failure> {
        self.queue_skill_draft(bot, name, description, body, &reason, None, true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn queue_skill_draft(
        &self,
        bot: &Bot,
        name: String,
        description: String,
        body: String,
        reason: &str,
        task_id: Option<omabot_proto::TaskId>,
        allow_replace: bool,
    ) -> Result<omabot_proto::Suggestion, Failure> {
        if !valid_skill_name(&name) || self.redact_lesson(&name) != name {
            return Err(bad(
                "nombre de skill no válido: usa minúsculas, cifras y guiones",
            ));
        }
        let description = self.redact_lesson(description.trim());
        let body = self.redact_lesson(body.trim());
        lib::validate_new(&name, &description, &body).map_err(bad)?;
        let _write = lock(&self.skill_writes);
        let previous = match self.skills.snapshot(&name) {
            Ok(snapshot) if snapshot.source == SkillSource::External => {
                return Err(conflict("la skill existente es de solo lectura"));
            }
            Ok(_) if !allow_replace => {
                return Err(conflict(
                    "el borrador tiene el mismo nombre que una skill existente",
                ));
            }
            Ok(snapshot) => Some(SkillRevision {
                description: self.redact_lesson(&snapshot.description),
                body: self.redact_lesson(&snapshot.body),
                sha256: snapshot.sha256,
            }),
            Err(e) if e.starts_with("no hay ninguna skill") => None,
            Err(e) => return Err(lib_failure(e)),
        };
        let replaces = previous.is_some();
        let lines = body.lines().count();
        let mut detail = description.clone();
        if !reason.trim().is_empty() {
            detail.push_str(&format!(
                "\n\nPor qué: {}",
                self.redact_lesson(reason.trim())
            ));
        }
        detail.push_str(&format!(
            "\n\n{} ({lines} líneas). Al aceptarla se guarda en la biblioteca y se le activa a \
             {}.",
            if replaces {
                "Sustituye a la skill que ya hay con ese nombre"
            } else {
                "Skill nueva"
            },
            bot.name
        ));
        let detail = lib::clip_chars(&detail, omabot_proto::MAX_SUGGESTION_DETAIL_CHARS);
        self.propose_suggestion(
            bot,
            NewSuggestion {
                kind: SuggestionKind::Skill,
                resume_task: false,
                title: format!("Guardar la skill «{name}»"),
                detail,
                target: None,
                task_id,
                skill: Some(SkillDraft {
                    name,
                    description,
                    body,
                    replaces,
                    previous,
                }),
            },
            now_ms(),
        )
    }

    /// La persona acepta una propuesta de skill: se guarda en la biblioteca y se activa en el
    /// bot que la propuso. Devuelve qué ha pasado.
    pub(crate) fn accept_skill_suggestion(
        self: &Arc<Self>,
        proposer: Option<&Bot>,
        draft: Option<&SkillDraft>,
    ) -> Result<String, Failure> {
        let d = draft.ok_or_else(|| bad("la propuesta no trae la skill"))?;
        let _write = lock(&self.skill_writes);
        if d.replaces {
            let previous = d.previous.as_ref().ok_or_else(|| {
                conflict("esta mejora antigua no tiene una versión para comparar: solicita otra")
            })?;
            let unchanged = matches!(
                self.skills.snapshot(&d.name),
                Ok(snapshot) if snapshot.source == SkillSource::Library && snapshot.sha256 == previous.sha256
            );
            if !unchanged {
                return Err(conflict(
                    "la skill cambió después de la propuesta: solicita otra",
                ));
            }
        }
        if let Some(p) = proposer {
            let active = self.dbx(|s| s.bot_skills(p.id))?;
            if !active.contains(&d.name) && active.len() >= MAX_BOT_SKILLS {
                return Err(conflict("el bot no tiene sitio para otra skill activa"));
            }
        }
        let saved = self.save_skill(&d.name, &d.description, &d.body, d.replaces);
        self.receipt(
            super::receipts::ReceiptDraft::new(
                "instalacion",
                super::receipts::outcome(saved.is_ok()),
            )
            .operation("skill_propuesta")
            .actor(omabot_proto::ReceiptActor::Human)
            .for_bot(proposer.map(|bot| bot.id)),
        );
        saved?;
        let mut result = format!("skill «{}» guardada", d.name);
        if let Some(p) = proposer {
            self.dbx(|s| s.add_bot_skill(p.id, &d.name))?;
            self.skills_changed(Some(p.id));
            result.push_str(&format!(" y activada para {}", p.name));
            self.post_notice(
                p,
                format!(
                    "La persona ha aceptado tu skill «{}»: ya está en la biblioteca y la \
                     tienes activa.",
                    d.name
                ),
                false,
            )
            .ok();
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{err_result, ok_result};
    use omabot_engines::{ClaudeCodeEngine, FakeEngine};
    use omabot_proto::{CAP_MEMORY, CAP_SKILLS, SuggestionState};
    use serde_json::json;

    fn message(author: Author, text: &str) -> Message {
        Message {
            id: uuid::Uuid::now_v7(),
            channel_id: uuid::Uuid::nil(),
            author,
            text: text.into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 0,
            attachments: vec![],
        }
    }

    #[tokio::test]
    async fn active_external_skill_cannot_be_shadowed_by_create_or_import() {
        let temp = Hub::test_tempdir("omabot-skills-");
        let external = temp.path().join("externas");
        let incoming = temp.path().join("entrada").join("informe");
        for (dir, body) in [
            (external.join("informe"), "Externa"),
            (incoming.clone(), "Local"),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(omabot_proto::SKILL_FILE),
                lib::render_skill_md("informe", "Descripción de prueba", body),
            )
            .unwrap();
        }
        let hub = Hub::for_tests_with(|cfg| cfg.skill_dirs.push(external));
        let bot = hub.test_bot("Pixel", &[CAP_SKILLS]);
        hub.set_bot_skills(bot.id, vec!["informe".into()]).unwrap();
        let create = hub.create_skill("informe", "Descripción local", "Nueva", true);
        assert!(matches!(create, Err((_, message)) if message.contains("desactívala")));
        let import = hub.import_skill(incoming.to_str().unwrap(), None, false);
        assert!(matches!(import, Err((_, message)) if message.contains("desactívala")));
        assert_eq!(hub.active_skills(bot.id)[0].source, SkillSource::External);
        hub.set_bot_skills(bot.id, vec![]).unwrap();
        hub.import_skill(incoming.to_str().unwrap(), None, false)
            .unwrap();
        assert!(hub.active_skills(bot.id).is_empty());
        assert_eq!(
            hub.get_skill("informe").unwrap().info.source,
            SkillSource::Library
        );
    }

    #[tokio::test]
    async fn read_only_active_skills_and_proposals_wait_for_the_person() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[CAP_SKILLS]);
        let sin = hub.test_bot("Sin", &[CAP_MEMORY]);
        hub.create_skill(
            "informe",
            "Cómo hago el informe semanal",
            "1. Reunir.\n2. Resumir.",
            false,
        )
        .unwrap();
        let call = |bot: &Bot, name: &'static str, args| {
            let (hub, bot) = (hub.clone(), bot.clone());
            async move { hub.tools.call_as(&hub, &bot, name, args).await }
        };

        // Sin activarla, no la lee; sin la capacidad, ni la herramienta.
        let e = err_result(call(&pixel, "skill_read", json!({"name": "informe"})).await);
        assert!(e.contains("no está activa"), "{e}");
        let e = err_result(call(&sin, "skill_read", json!({"name": "informe"})).await);
        assert!(e.contains("capacidad"), "{e}");

        let listed = hub
            .set_bot_skills(pixel.id, vec!["informe".into()])
            .unwrap();
        assert!(listed.iter().any(|s| s.name == "informe" && s.active));
        assert!(
            hub.set_bot_skills(pixel.id, vec!["no-existe".into()])
                .is_err()
        );
        let (text, _) = ok_result(call(&pixel, "skill_read", json!({"name": "informe"})).await);
        assert!(text.starts_with("1. Reunir."), "{text}");
        let e = err_result(
            call(
                &pixel,
                "skill_read",
                json!({"name": "informe", "file": "../x"}),
            )
            .await,
        );
        assert!(e.contains("no válida"), "{e}");

        // Propone una skill: es una tarjeta; la biblioteca no cambia hasta aceptarla.
        let (text, data) = ok_result(
            call(
                &pixel,
                "skill_propose",
                json!({
                    "name": "despliegue",
                    "description": "Pasos para desplegar la web",
                    "body": "1. Compilar.\n2. Subir.",
                    "reason": "Lo he hecho tres veces."
                }),
            )
            .await,
        );
        assert!(text.contains("nada cambia"), "{text}");
        assert!(!hub.skills.exists("despliegue"));
        let id: uuid::Uuid = serde_json::from_value(data["suggestion"]["id"].clone()).unwrap();
        let s = hub.list_suggestions(false).await.unwrap();
        let card = s.iter().find(|x| x.id == id).unwrap();
        assert_eq!(card.kind, SuggestionKind::Skill);
        assert_eq!(card.skill.as_ref().unwrap().name, "despliegue");
        assert!(card.detail.contains("Skill nueva"), "{}", card.detail);
        // Mal nombre o sin cuerpo: ni tarjeta.
        let e = err_result(
            call(
                &pixel,
                "skill_propose",
                json!({"name": "Mal Nombre", "description": "d", "body": "b"}),
            )
            .await,
        );
        assert!(e.contains("no válido"), "{e}");
        // Por `suggestion_propose` no se cuela una de skill.
        let new = NewSuggestion {
            kind: SuggestionKind::Skill,
            resume_task: false,
            title: "x".into(),
            detail: String::new(),
            target: None,
            task_id: None,
            skill: None,
        };
        assert!(hub.propose_suggestion(&pixel, new, now_ms()).is_err());

        let accepted = hub.accept_suggestion(id).await.unwrap();
        assert_eq!(accepted.state, SuggestionState::Accepted);
        assert!(accepted.result.unwrap().contains("activada para Pixel"));
        assert_eq!(
            hub.get_skill("despliegue").unwrap().body,
            "1. Compilar.\n2. Subir."
        );
        let active: Vec<String> = hub
            .active_skills(pixel.id)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(active, ["despliegue", "informe"]);

        // Borrarla la desactiva.
        hub.delete_skill("informe").unwrap();
        assert_eq!(hub.db(|s| s.bot_skills(pixel.id)).unwrap(), ["despliegue"]);

        // Proponer una mejora no permite leer una skill que no se tiene activa.
        hub.create_skill(
            "archivo",
            "Descripción anterior",
            "Solo en la biblioteca",
            false,
        )
        .unwrap();
        let (_, data) = ok_result(
            call(
                &pixel,
                "skill_propose",
                json!({"name": "archivo", "description": "Uso nuevo", "body": "Pasos nuevos"}),
            )
            .await,
        );
        assert!(data["suggestion"]["skill"].get("previous").is_none());
        let pending = hub.list_suggestions(false).await.unwrap();
        let draft = pending.iter().find_map(|s| s.skill.as_ref()).unwrap();
        assert_eq!(
            draft.previous.as_ref().unwrap().body,
            "Solo en la biblioteca"
        );
    }

    #[tokio::test]
    async fn index_for_other_engines_native_copy_for_claude_and_mentions() {
        let hub = Hub::for_tests();
        let pixel = hub.test_bot("Pixel", &[CAP_SKILLS]);
        let sin = hub.test_bot("Sin", &[]);
        hub.create_skill(
            "informe",
            "Cómo hago el informe",
            "Pasos del informe",
            false,
        )
        .unwrap();
        hub.create_skill("pixel", "Se llama como un bot", "x", false)
            .unwrap();
        hub.set_bot_skills(pixel.id, vec!["informe".into()])
            .unwrap();
        hub.set_bot_skills(sin.id, vec!["informe".into()]).unwrap();
        let fake = FakeEngine::new();
        let claude = ClaudeCodeEngine::default();

        let index = hub.skills_section(&pixel, &fake);
        assert!(index.contains("`informe`: Cómo hago el informe"), "{index}");
        // Sin `skill_read`, el índice no le sirve; Claude Code las carga solo.
        assert_eq!(hub.skills_section(&sin, &fake), "");
        assert_eq!(hub.skills_section(&pixel, &claude), "");

        assert!(hub.turn_skills(&pixel, &fake).is_none());
        let copy = hub.turn_skills(&pixel, &claude).expect("copia para Claude");
        let dir = copy.dir().to_path_buf();
        assert!(dir.join(".claude/skills/informe/SKILL.md").is_file());
        drop(copy);
        assert!(!dir.exists(), "la copia se borra al acabar el turno");

        let forced = hub.forced_skills(&message(Author::Human, "Hazlo con @informe, @pixel"));
        assert!(
            forced.contains("<skill name=\"informe\">\nPasos del informe"),
            "{forced}"
        );
        assert!(!forced.contains("name=\"pixel\""), "{forced}");
        let from_bot = message(Author::Bot { bot_id: sin.id }, "@informe");
        assert_eq!(hub.forced_skills(&from_bot), "");
    }
}
