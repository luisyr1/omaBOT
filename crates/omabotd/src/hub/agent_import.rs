//! Traer agentes de OpenClaw y de Hermes (#1604).
//!
//! La aplicación de escritorio lee la carpeta y manda textos. Aquí no hay ninguna ruta que abrir:
//! nadie puede pedirle al daemon que lea un fichero por este camino. Todo se vuelve a revisar al
//! crear, venga de donde venga, y se crea sin permisos y sin activar habilidades. La procedencia
//! se apunta como la de un paquete, para poder reconocerlo y deshacerlo.

use std::{collections::BTreeMap, path::Path, sync::LazyLock};

use omabot_proto::{
    BotId, BotSpec, ErrorCode, Event, MAX_MEMORY_BYTES, MAX_MEMORY_ENTRY_CHARS,
    MAX_PENDING_PROFILE_PROPOSALS, MAX_PROFILE_PROPOSAL_CHARS, MAX_SKILL_DEPTH,
    MAX_SKILL_DIR_BYTES, MAX_SKILL_FILES, MAX_SKILL_NAME_CHARS, MemoryOrigin, PackRetention,
    ProfileProposalState, Reply, SKILL_FILE,
    agent_import::{
        AgentImportReply as Answer, AgentImportRequest as Ask, CheckedSkill, CheckedText,
        Destination, Doubt, DoubtfulPiece, EarlierImport, Exposure, ImportedAgent, ImportedSkill,
        KeptItem, MAX_IMPORT_NOTES, MAX_IMPORT_TEXTS,
    },
    sharing::PackOrigin,
    valid_skill_name,
};
use omabot_store::Store;
use regex::Regex;
use sha2::{Digest, Sha256};

use super::{Failure, Hub, bad, lock, not_found};
use crate::{
    injection::{
        self,
        unicode::{self, Hidden},
    },
    memory::{self, Entry},
    redact, skills as lib,
};

mod clues;
use clues::Level;

/// Prefijo de la procedencia. Ningún paquete de ejemplo lo usa.
const PREFIX: &str = "traido-";

/// Clave de la huella del bot. Ninguna habilidad puede llamarse así.
const BOT_PRINT: &str = "@bot";
/// Y la de lo que cada tabla dice de él.
const TABLE_PRINT: &str = "@tabla:";

/// Una habilidad revisada y lista para guardarse.
struct Prepared {
    name: String,
    description: String,
    body: String,
    license: Option<String>,
    files: Vec<(String, String)>,
    warning: String,
}

/// Etiquetas y comentarios que no se ven al leer el texto con formato.
static MARKUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)<!--|\[//\]:\s*#|</?(?:script|style|img|iframe|a|div|span|svg|object|embed|link|meta|form|input|button|video|audio)(?:\s[^>]*)?/?>",
    )
    .unwrap_or_else(|e| panic!("patrón interno de HTML: {e}"))
});

/// Se mira el fichero completo antes de descartar o preparar ninguna línea.
/// Las versiones legibles solo pueden aumentar la gravedad.
fn exposure(raw: &str, known: &[String]) -> Exposure {
    if redact::holds_known(raw.as_bytes(), known) {
        return Exposure::Exclude;
    }
    let classify = |text: &str| {
        let levels = clues::judge(&text.split(['\n', '\r']).collect::<Vec<_>>(), known);
        if levels.contains(&Level::Sure) {
            Exposure::Exclude
        } else if clues::sensitive_label(text) || levels.iter().any(|l| *l != Level::Clean) {
            Exposure::Review
        } else {
            Exposure::Clear
        }
    };
    let original = classify(raw);
    if original == Exposure::Exclude {
        return original;
    }
    let normalized: String = unicode::strip_for_scan(raw)
        .replace('\r', "\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    if normalized == raw {
        return original;
    }
    let readable = classify(&normalized);
    if readable == Exposure::Exclude || redact::holds_known(normalized.as_bytes(), known) {
        return Exposure::Exclude;
    }
    let review = original == Exposure::Review || readable == Exposure::Review;
    if review {
        Exposure::Review
    } else {
        Exposure::Clear
    }
}

/// Quita lo oculto y las líneas que son una clave, señala las que podrían serlo y mira si el resto
/// da órdenes.
fn check_text(raw: &str, known: &[String]) -> CheckedText {
    let (visible, hidden) = show_hidden(raw);
    let levels = clues::judge(&visible.lines().collect::<Vec<_>>(), known);
    checked(&visible, hidden, &levels)
}

/// Sin caracteres ocultos y cuántos había. Lo escrito con etiquetas invisibles queda a la vista, para
/// que la persona lo lea.
fn show_hidden(raw: &str) -> (String, usize) {
    let hidden = unicode::reveal(raw)
        .counts
        .iter()
        .filter(|(kind, _)| **kind != Hidden::MixedScript)
        .map(|(_, n)| n)
        .sum();
    if hidden > 0 {
        (unicode::strip_for_scan(raw), hidden)
    } else {
        (raw.to_owned(), 0)
    }
}

fn checked(visible: &str, hidden: usize, levels: &[Level]) -> CheckedText {
    let mut kept = Vec::new();
    let mut secrets = Vec::new();
    let mut doubts = Vec::new();
    for (i, (line, level)) in visible.lines().zip(levels).enumerate() {
        match level {
            Level::Sure => {
                secrets.push(i + 1);
                continue;
            }
            Level::Maybe(why) => doubts.push(Doubt {
                line: i + 1,
                why: (*why).to_owned(),
            }),
            Level::Clean => {}
        }
        kept.push(line);
    }
    let text = kept.join("\n");
    let scan = injection::scan(&text);
    let action = scan.action(injection::InjectionMode::Block);
    let mut warning = Vec::new();
    if action != injection::Action::Pass {
        warning.push(scan.reasons());
    }
    if unicode::reveal(&text).count(Hidden::MixedScript) > 0 {
        warning.push("mezcla letras de otros alfabetos que se ven iguales".into());
    }
    if MARKUP.is_match(&text) {
        warning.push("lleva código HTML o comentarios que no se ven al leerlo".into());
    }
    CheckedText {
        text,
        secrets,
        doubts,
        hidden,
        warning: warning.join("; "),
        blocked: action == injection::Action::Block,
    }
}

/// Las notas, una a una y también seguidas: una clave puede estar repartida entre dos.
fn check_notes(texts: &[String], known: &[String]) -> Vec<CheckedText> {
    let shown: Vec<(String, usize)> = texts.iter().map(|t| show_hidden(t)).collect();
    let all: Vec<&str> = shown.iter().flat_map(|(t, _)| t.lines()).collect();
    let mut together = clues::judge(&all, known).into_iter();
    shown
        .iter()
        .map(|(text, hidden)| {
            let lines: Vec<&str> = text.lines().collect();
            let mut levels: Vec<Level> = clues::judge(&lines, known)
                .into_iter()
                .map(|alone| alone.max(together.next().unwrap_or(Level::Clean)))
                .collect();
            // «Sobre ti» puede reunir varias notas, cada una con su propio título.
            for (line, level) in lines.iter().zip(&mut levels) {
                if let Some((_, value)) = line.rsplit_once(": ") {
                    *level = (*level).max(clues::judge(&[value], known)[0]);
                }
            }
            checked(text, *hidden, &levels)
        })
        .collect()
}

/// Los motivos de un texto en una frase, con la línea si tiene varias.
fn doubt_text(checked: &CheckedText) -> String {
    let one = checked.text.lines().count() <= 1;
    let mut out: Vec<String> = Vec::new();
    for d in &checked.doubts {
        let text = if one {
            d.why.clone()
        } else {
            format!("línea {}, {}", d.line, d.why)
        };
        if !out.contains(&text) {
            out.push(text);
        }
    }
    let more = out.len().saturating_sub(4);
    out.truncate(4);
    let mut text = out.join("; ");
    if more > 0 {
        text.push_str(&format!(" y {more} más"));
    }
    text
}

/// Nombre de carpeta → nombre de habilidad: minúsculas, cifras y guiones sueltos.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= MAX_SKILL_NAME_CHARS {
            break;
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn prepare_skill(skill: &ImportedSkill, known: &[String]) -> Result<Prepared, String> {
    if omabot_proto::agent_import::private_skill_component(&skill.name) {
        return Err("su nombre corresponde a una carpeta privada".into());
    }
    if skill.files.len() + 1 > MAX_SKILL_FILES {
        return Err(format!("tiene más de {MAX_SKILL_FILES} ficheros"));
    }
    let bytes = skill.text.len() + skill.files.iter().map(|f| f.text.len()).sum::<usize>();
    if bytes as u64 > MAX_SKILL_DIR_BYTES {
        return Err("ocupa demasiado".into());
    }
    // Una habilidad se instala como unidad. La selección de la habilidad
    // nunca confirma sus ficheros de apoyo en conjunto.
    if std::iter::once(skill.name.as_str())
        .chain(std::iter::once(skill.text.as_str()))
        .chain(
            skill
                .files
                .iter()
                .flat_map(|f| [f.path.as_str(), f.text.as_str()]),
        )
        .any(|text| exposure(text, known) != Exposure::Clear)
    {
        return Err("un fichero o su nombre podría contener una clave".into());
    }
    let mut warning = String::new();
    // `place` ya se ha mirado: un nombre que es una clave no se enseña.
    let mut clean = |raw: &str, place: &str| -> Result<String, String> {
        let checked = check_text(raw, known);
        if let Some(line) = checked.secrets.first() {
            return Err(format!("lleva una clave en {place}, línea {line}"));
        }
        if checked.blocked {
            return Err(format!(
                "su texto parece querer dar órdenes a omaBOT: {}",
                checked.warning
            ));
        }
        if warning.is_empty() {
            warning.clone_from(&checked.warning);
        }
        if !checked.doubts.is_empty() {
            return Err("un fichero o su nombre podría contener una clave".into());
        }
        Ok(checked.text)
    };
    clean(&skill.name, "su nombre").map_err(|_| "lleva una clave en su nombre".to_owned())?;
    let md = lib::parse_skill_md(&clean(&skill.text, SKILL_FILE)?)
        .map_err(|_| "su SKILL.md no tiene la cabecera que hace falta".to_owned())?;
    let description =
        lib::full_description(&md).ok_or("su SKILL.md no dice qué hace".to_owned())?;
    let mut files: Vec<(String, String)> = Vec::new();
    for file in &skill.files {
        let parts = file.path.split('/').collect::<Vec<_>>();
        let odd = !lib::safe_relative(&file.path)
            || parts.len() > MAX_SKILL_DEPTH
            || parts
                .iter()
                .any(|p| p.is_empty() || omabot_proto::agent_import::private_skill_component(p))
            || file.path.eq_ignore_ascii_case(SKILL_FILE)
            || file.path.contains('\\')
            || file.path.chars().any(char::is_control)
            || !unicode::reveal(&file.path).is_clean()
            || clean(&file.path, "el nombre de un fichero")? != file.path
            || files.iter().any(|(path, _)| *path == file.path);
        if odd {
            return Err("tiene ficheros con nombres que no se admiten".into());
        }
        files.push((file.path.clone(), clean(&file.text, "un fichero de apoyo")?));
    }
    let name = slug(&skill.name);
    if !valid_skill_name(&name) {
        return Err("su nombre no se puede usar".into());
    }
    let description = lib::clip_chars(
        description.trim(),
        omabot_proto::MAX_SKILL_DESCRIPTION_CHARS,
    );
    lib::validate_new(&name, &description, &md.body)?;
    Ok(Prepared {
        name,
        description,
        body: md.body,
        license: md.license,
        files,
        warning,
    })
}

fn origin_prefix(origin: &str) -> Result<String, Failure> {
    if origin.len() != 64
        || !origin
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(bad("La huella de origen no es válida."));
    }
    Ok(format!("{PREFIX}{}-", &origin[..16]))
}

/// Huella de todo lo que hay en una carpeta, sin seguir enlaces.
fn folder_print(dir: &Path) -> std::io::Result<String> {
    fn walk(dir: &Path, hash: &mut Sha256) -> std::io::Result<()> {
        let mut entries = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let kind = entry.file_type()?;
            let name = entry.file_name();
            hash.update(name.as_encoded_bytes());
            if kind.is_dir() {
                hash.update(b"\0carpeta\0");
                walk(&entry.path(), hash)?;
                hash.update(b"\0fin\0");
            } else if kind.is_file() {
                hash.update(b"\0fichero\0");
                hash.update(Sha256::digest(std::fs::read(entry.path())?));
            } else {
                hash.update(b"\0otro\0");
            }
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    walk(dir, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn prints_key(import: &str) -> String {
    format!("agent_import.{import}")
}

/// Lo que se va a guardar, con lo que falta por confirmar.
#[derive(Default)]
struct Gate {
    origin: String,
    confirmed: Vec<String>,
    pending: Vec<DoubtfulPiece>,
}

impl Gate {
    /// La aprobación de una edición también queda ligada a su contenido y posición.
    fn allow_edit(&mut self, origin: &str, piece: &str, text: &str) {
        self.confirmed
            .push(omabot_proto::agent_import::edit_confirmation(
                origin, piece, text,
            ));
    }

    /// Con una clave segura o con órdenes no se guarda nada, se haya marcado lo que se haya marcado.
    /// Lo dudoso pasa solo si la persona lo ha marcado a mano.
    fn accept(&mut self, what: &str, piece: &str, checked: CheckedText) -> Result<String, Failure> {
        if let Some(line) = checked.secrets.first() {
            return Err(bad(format!(
                "{what}: lleva una clave en la línea {line}. Quítala y vuelve a intentarlo."
            )));
        }
        if checked.blocked {
            return Err(bad(format!(
                "{what}: el texto parece querer dar órdenes a omaBOT ({}). Corrígelo o déjalo fuera.",
                checked.warning
            )));
        }
        let label = clues::sensitive_label(&checked.text);
        if (label || !checked.doubts.is_empty())
            && !self
                .confirmed
                .contains(&omabot_proto::agent_import::edit_confirmation(
                    &self.origin,
                    piece,
                    &checked.text,
                ))
        {
            self.pending.push(DoubtfulPiece {
                piece: piece.to_owned(),
                why: if checked.doubts.is_empty() {
                    "Contiene una etiqueta de acceso.".into()
                } else {
                    doubt_text(&checked)
                },
            });
        }
        Ok(checked.text.trim().to_owned())
    }
}

/// ¿Es la procedencia de un agente traído?
pub(super) fn is_import(pack: &str) -> bool {
    pack.starts_with(PREFIX)
}

/// Por qué no se quita un bot, según la tabla que ha cambiado.
fn table_reason(table: &str) -> &'static str {
    match table {
        "tasks" | "dispatches" => "Tiene tareas.",
        "routines" | "routine_runs" | "routine_proposals" => "Tiene rutinas.",
        "bot_permissions" => "Le has puesto reglas de permisos.",
        "bot_secrets" => "Le has guardado claves.",
        "bot_skills" => "Tiene habilidades encendidas.",
        "bot_rounds" => "Has cambiado sus rondas.",
        "channels" => "Está en algún canal.",
        "plugins" => "Tiene acceso a una forja.",
        "gateway_chats" => "Habla por una pasarela.",
        _ => "Ha cambiado o tiene trabajo desde que lo trajiste.",
    }
}

const RETIRE: &str = " Si quieres quitarlo, retíralo desde su ficha.";

impl Hub {
    pub(crate) fn agent_import(&self, ask: Ask) -> Answer {
        let answer = match ask {
            Ask::CheckOriginal { text } => Ok(Answer::Original {
                exposure: exposure(&text, &self.import_known_secrets()),
            }),
            Ask::Check { texts, together } => self.check_import_texts(&texts, together),
            Ask::CheckSkill { skill } => self.check_import_skill(&skill),
            Ask::Earlier { origins } => self.earlier_imports(&origins),
            Ask::Create { agent } => self.create_imported_agent(agent),
            Ask::AddSkill { import_id, skill } => self.add_imported_skill(&import_id, &skill),
            Ask::Undo { import_id } => self.undo_agent_import(&import_id),
        };
        answer.unwrap_or_else(|(_, message)| Answer::Refused { message })
    }

    fn import_known_secrets(&self) -> Vec<String> {
        let mut known = redact::process_known();
        known.extend(redact::KnownSecrets::known_secrets(self));
        known
    }

    fn check_import_texts(&self, texts: &[String], together: bool) -> Result<Answer, Failure> {
        if texts.len() > MAX_IMPORT_TEXTS {
            return Err(bad("son demasiados textos de una vez"));
        }
        let known = self.import_known_secrets();
        let mut checked = if together {
            check_notes(texts, &known)
        } else {
            texts.iter().map(|t| check_text(t, &known)).collect()
        };
        for (original, result) in texts.iter().zip(&mut checked) {
            if !result.secrets.is_empty()
                || !result.doubts.is_empty()
                || exposure(original, &known) != Exposure::Clear
            {
                result.text.clear();
                result.blocked = true;
                result.warning = "Contenido oculto por una posible clave.".into();
            }
        }
        if !together {
            return Ok(Answer::Checked {
                texts: checked,
                together: String::new(),
            });
        }
        let clean = checked
            .iter()
            .filter(|t| !t.blocked && t.warning.is_empty())
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>();
        let whole = check_text(&clean.join("\n"), &known).warning;
        Ok(Answer::Checked {
            texts: checked,
            together: whole,
        })
    }

    fn check_import_skill(&self, skill: &ImportedSkill) -> Result<Answer, Failure> {
        let checked = match prepare_skill(skill, &self.import_known_secrets()) {
            Err(refused) => CheckedSkill {
                name: String::new(),
                refused,
                ..CheckedSkill::default()
            },
            Ok(p) => {
                let same = self.skills.matches_import(
                    &p.name,
                    &p.description,
                    &p.body,
                    p.license.as_deref(),
                    &p.files,
                );
                CheckedSkill {
                    name: if same {
                        p.name
                    } else {
                        self.free_skill_name(&p.name)?
                    },
                    description: p.description,
                    body: p.body,
                    same,
                    warning: p.warning,
                    doubt: String::new(),
                    refused: String::new(),
                }
            }
        };
        Ok(Answer::Skill { skill: checked })
    }

    fn skill_name_taken(&self, name: &str) -> Result<bool, Failure> {
        Ok(self.skills.exists(name) || self.dbx(|s| s.skill_is_assigned(name))?)
    }

    fn free_skill_name(&self, name: &str) -> Result<String, Failure> {
        if !self.skill_name_taken(name)? {
            return Ok(name.to_owned());
        }
        for n in 2..100 {
            let base = name[..name.len().min(MAX_SKILL_NAME_CHARS - 3)].trim_end_matches('-');
            let other = format!("{base}-{n}");
            if !self.skill_name_taken(&other)? {
                return Ok(other);
            }
        }
        Err(bad("ya hay demasiadas habilidades con ese nombre"))
    }

    fn earlier_imports(&self, origins: &[String]) -> Result<Answer, Failure> {
        let mut imports = Vec::new();
        for origin in origins.iter().take(MAX_IMPORT_TEXTS) {
            let prefix = origin_prefix(origin)?;
            for (import_id, bot_id, name, created_at_ms) in
                self.dbx(|s| s.bots_installed_by(&prefix))?
            {
                imports.push(EarlierImport {
                    origin: origin.clone(),
                    import_id,
                    bot_id: Some(bot_id),
                    name,
                    created_at_ms,
                    leftovers: Vec::new(),
                });
            }
            // Un corte a medias al deshacer, o un bot retirado a mano: se puede terminar.
            for (import_id, leftovers, created_at_ms) in
                self.dbx(|s| s.installs_without_bot(&prefix))?
            {
                imports.push(EarlierImport {
                    origin: origin.clone(),
                    import_id,
                    bot_id: None,
                    name: String::new(),
                    created_at_ms,
                    leftovers,
                });
            }
        }
        Ok(Answer::Earlier { imports })
    }

    fn create_imported_agent(&self, mut agent: ImportedAgent) -> Result<Answer, Failure> {
        let _guard = lock(&self.config_lock);
        let known = self.import_known_secrets();
        let mut gate = Gate {
            origin: agent.origin.clone(),
            confirmed: agent.confirmed.clone(),
            pending: Vec::new(),
        };
        // Los originales ocultos nunca se reconstruyen con campos del formulario.
        // Primero validamos todos los permisos, antes de mezclar cualquier texto.
        let mut seen = std::collections::HashSet::new();
        for file in &agent.originals {
            if !seen.insert(file.number) || exposure(&file.text, &known) == Exposure::Exclude {
                return Err(bad("No se puede incluir ese fichero protegido."));
            }
            if !agent.confirmed.contains(&file.confirmation(&agent.origin)) {
                gate.pending.push(DoubtfulPiece {
                    piece: format!("file:{}", file.number),
                    why: "Confirma este fichero por separado.".into(),
                });
            }
        }
        if !gate.pending.is_empty() {
            return Ok(Answer::Doubtful {
                pieces: gate.pending,
            });
        }
        let checked_name = check_text(&agent.name, &known);
        if !checked_name.doubts.is_empty() || clues::sensitive_label(&agent.name) {
            return Err(bad("El nombre podría contener una clave. Elige otro."));
        }
        let name = gate.accept("El nombre", "name", checked_name)?;
        if name != agent.name.trim()
            || name.chars().any(char::is_control)
            || !unicode::reveal(&name).is_clean()
        {
            return Err(bad(
                "El nombre lleva caracteres que no se ven. Escríbelo de nuevo.",
            ));
        }
        let mut soul = gate.accept("La personalidad", "soul", check_text(&agent.soul, &known))?;
        let mut instructions = gate.accept(
            "Las instrucciones",
            "instructions",
            check_text(&agent.instructions, &known),
        )?;
        for file in agent.originals {
            let checked = check_text(&file.text, &known);
            if checked.blocked || !checked.secrets.is_empty() {
                return Err(bad("No se puede incluir ese fichero protegido."));
            }
            match file.destination {
                Destination::Personality => soul.push_str(&format!("\n\n{}", checked.text)),
                Destination::Instructions => {
                    instructions.push_str(&format!("\n\n{}", checked.text))
                }
                Destination::Memory => {
                    gate.allow_edit(
                        &agent.origin,
                        &format!("note:{}", agent.notes.len()),
                        &checked.text,
                    );
                    agent.notes.push(checked.text);
                }
                Destination::About => {
                    gate.allow_edit(
                        &agent.origin,
                        &format!("about:{}", agent.about.len()),
                        &checked.text,
                    );
                    agent.about.push(checked.text);
                }
            }
        }
        if agent.notes.len() > MAX_IMPORT_NOTES {
            return Err(bad(format!(
                "Son más de {MAX_IMPORT_NOTES} notas. Elige menos."
            )));
        }
        let today = memory::today();
        let mut entries: Vec<Entry> = Vec::new();
        for (i, note) in check_notes(&agent.notes, &known).into_iter().enumerate() {
            let what = format!("La nota {}", i + 1);
            let text = gate.accept(&what, &format!("note:{i}"), note)?;
            let text = memory::clean_text(&text, MAX_MEMORY_ENTRY_CHARS)
                .map_err(|e| bad(format!("{what}: {e}")))?;
            if memory::duplicate_of(&entries, &text).is_none() {
                // Las escribió un agente: no cuentan como dichas por la persona.
                entries.push(Entry::new(today.clone(), MemoryOrigin::Bot, text));
            }
        }
        if memory::render(&entries).len() > MAX_MEMORY_BYTES {
            return Err(bad(
                "Las notas elegidas no caben en la memoria de un bot. Deja fuera algunas.",
            ));
        }
        if agent.about.len() > MAX_PENDING_PROFILE_PROPOSALS {
            return Err(bad(
                "Hay demasiados datos sobre ti de una vez. Elige menos.",
            ));
        }
        let mut about = Vec::new();
        for (i, checked) in check_notes(&agent.about, &known).into_iter().enumerate() {
            let text = gate.accept("Los datos sobre ti", &format!("about:{i}"), checked)?;
            about.push(
                memory::clean_text(&text, MAX_PROFILE_PROPOSAL_CHARS)
                    .map_err(|e| bad(format!("Los datos sobre ti: {e}")))?,
            );
        }
        if !gate.pending.is_empty() {
            return Ok(Answer::Doubtful {
                pieces: gate.pending,
            });
        }
        let prefix = origin_prefix(&agent.origin)?;
        if !agent.again && !self.dbx(|s| s.bots_installed_by(&prefix))?.is_empty() {
            return Err(bad(
                "Ya trajiste este agente. Si quieres otra copia, márcalo antes de seguir.",
            ));
        }
        let taken = name.to_lowercase();
        if self
            .dbx(|s| s.list_bots())?
            .iter()
            .any(|b| b.name.to_lowercase() == taken)
        {
            return Err(bad(format!(
                "Ya hay un bot que se llama «{name}». Elige otro nombre."
            )));
        }
        // Lista positiva: sin capacidades, carpeta, plantilla ni motor del original.
        let spec = self.validate_spec(BotSpec {
            soul: super::trimmed(Some(soul)),
            instructions: super::trimmed(Some(instructions)),
            skip_welcome: true,
            ..BotSpec::new(&name)
        })?;
        let rules = super::permissions::initial_rules(&spec)?;
        let unique = omabot_store::new_id().simple().to_string();
        let import_id = format!("{prefix}{}", &unique[20..]);
        let origin = PackOrigin {
            pack: import_id.clone(),
            version: 1,
        };
        let mut copies = self.dbx(|s| {
            s.import_template(
                vec![(spec, Vec::new(), rules)],
                None,
                Some(&origin),
                &unique,
            )
        })?;
        let (bot, channel) = copies.bots.pop().ok_or_else(|| {
            (
                ErrorCode::Internal,
                "no se ha podido crear el bot".to_owned(),
            )
        })?;
        let mut warnings = Vec::new();
        self.publish_imported_bot(&bot, channel, &mut warnings);
        let mut notes = entries.len();
        if notes > 0
            && let Err((_, e)) = self.change_memory(bot.id, |all| {
                all.append(&mut entries);
                Ok(())
            })
        {
            tracing::error!(bot = %bot.id, "no se pudo escribir la memoria traída: {e}");
            warnings.push("No se han podido guardar sus notas.".into());
            notes = 0;
        }
        let mut proposed = 0;
        for text in &about {
            match self.propose_profile(&bot, text, "Lo tenía apuntado sobre ti antes de traerlo.")
            {
                Ok(_) => proposed += 1,
                Err(_) => {
                    warnings.push("Un dato sobre ti no se ha propuesto: ya estaba apuntado.".into())
                }
            }
        }
        // Lo último: a partir de aquí, cualquier diferencia es de la persona o del bot.
        if self.save_bot_print(&import_id, bot.id).is_err() {
            warnings.push("No se podrá deshacer de una vez: retíralo desde su ficha.".into());
        }
        tracing::info!(bot = %bot.id, notes, "agente traído de otra aplicación");
        Ok(Answer::Created {
            import_id,
            bot_id: bot.id,
            name: bot.name,
            notes,
            about: proposed,
            warnings,
        })
    }

    fn add_imported_skill(&self, import: &str, skill: &ImportedSkill) -> Result<Answer, Failure> {
        let install = self.import_install(import)?;
        let p = prepare_skill(skill, &self.import_known_secrets())
            .map_err(|e| bad(format!("No se puede traer la habilidad: {e}.")))?;
        let _write = lock(&self.skill_writes);
        if self.skill_name_taken(&p.name)? {
            return Err(bad(format!("Ya hay una habilidad «{}».", p.name)));
        }
        let saved = self
            .skills
            .create_with_files(
                &p.name,
                &p.description,
                &p.body,
                p.license.as_deref(),
                &p.files,
            )
            .map_err(bad)?;
        let hash = omabot_store::pack_skill_hash(&p.name, &saved.info.description, &saved.body);
        if let Err(e) = self
            .save_print(import, &p.name, Path::new(&saved.info.path))
            .and_then(|()| self.dbx(|s| s.register_pack_skill(&install, &p.name, &hash)))
        {
            // Sin procedencia no se podría deshacer: mejor no dejarla.
            let _ = self.skills.delete(&p.name);
            return Err(e);
        }
        tracing::info!(skill = %p.name, "habilidad traída, sin activar");
        self.skills_changed(None);
        Ok(Answer::SkillAdded { name: p.name })
    }

    fn prints(store: &Store, import: &str) -> BTreeMap<String, String> {
        store
            .get_setting(&prints_key(import))
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save_prints(
        &self,
        import: &str,
        new: impl IntoIterator<Item = (String, String)>,
    ) -> Result<(), Failure> {
        let mut all = self.dbx(|s| Ok(Self::prints(s, import)))?;
        all.extend(new);
        let raw = serde_json::to_string(&all).map_err(|e| (ErrorCode::Internal, e.to_string()))?;
        self.dbx(|s| s.put_setting(&prints_key(import), &raw))
    }

    /// Guarda cómo queda la carpeta de una habilidad recién creada.
    fn save_print(&self, import: &str, what: &str, dir: &Path) -> Result<(), Failure> {
        let print = folder_print(dir).map_err(|e| (ErrorCode::Internal, e.to_string()))?;
        self.save_prints(import, [(what.to_owned(), print)])
    }

    /// Guarda cómo queda un bot recién creado: su carpeta y todo lo que la base dice de él.
    fn save_bot_print(&self, import: &str, bot: BotId) -> Result<(), Failure> {
        let folder = folder_print(&self.identity.bot_dir(bot))
            .map_err(|e| (ErrorCode::Internal, e.to_string()))?;
        let tables = self.dbx(|s| s.bot_footprint(bot))?;
        let tables = tables
            .into_iter()
            .map(|(table, print)| (format!("{TABLE_PRINT}{table}"), print));
        self.save_prints(
            import,
            tables
                .chain([(BOT_PRINT.to_owned(), folder)])
                .collect::<Vec<_>>(),
        )
    }

    /// Por qué se queda el bot, si algo suyo no es lo que creó la importación. Sin huella, o si no
    /// se puede comprobar, se queda.
    fn imported_bot_changed(&self, store: &Store, pack: &str, bot: BotId) -> Option<String> {
        let prints = Self::prints(store, pack);
        let Some(folder) = prints.get(BOT_PRINT) else {
            return Some(format!("No consta cómo quedó al traerlo.{RETIRE}"));
        };
        let Ok(now) = store.bot_footprint(bot) else {
            return Some(format!("No se ha podido comprobar.{RETIRE}"));
        };
        let before: BTreeMap<&str, &String> = prints
            .iter()
            .filter_map(|(k, v)| Some((k.strip_prefix(TABLE_PRINT)?, v)))
            .collect();
        let mut changed: Vec<&str> = now
            .iter()
            .filter(|(table, print)| before.get(table.as_str()) != Some(print))
            .map(|(table, _)| table.as_str())
            .chain(before.keys().filter(|t| !now.contains_key(**t)).copied())
            .collect();
        // Lo más concreto primero: una regla de permisos también deja otra versión del bot.
        changed.sort_by_key(|t| (table_reason(t) == table_reason(""), *t));
        if let Some(table) = changed.first() {
            // Las reglas van en la fila del bot.
            let rules = store.bot_permissions(bot).map_or(true, |r| !r.is_empty());
            let reason = if rules && table_reason(table) == table_reason("") {
                table_reason("bot_permissions")
            } else {
                table_reason(table)
            };
            return Some(format!("{reason}{RETIRE}"));
        }
        (folder_print(&self.identity.bot_dir(bot)).ok().as_ref() != Some(folder)).then(|| {
            format!("Su memoria o sus ficheros han cambiado desde que lo trajiste.{RETIRE}")
        })
    }

    /// Qué ha cambiado desde que se trajo, si es una importación.
    pub(super) fn import_changed(&self, pack: &str, kind: &str, reference: &str) -> Option<String> {
        if !is_import(pack) {
            return None;
        }
        match kind {
            "bot" => {
                let id: BotId = reference.parse().ok()?;
                self.dbx(|s| Ok(self.imported_bot_changed(s, pack, id)))
                    .unwrap_or_else(|(_, e)| Some(e))
            }
            "skill" => {
                let skill = self.get_skill(reference).ok()?;
                let now = folder_print(Path::new(&skill.info.path)).ok();
                let before = self
                    .dbx(|s| Ok(Self::prints(s, pack).remove(reference)))
                    .ok()
                    .flatten();
                (before.is_none() || before != now)
                    .then(|| "Sus ficheros han cambiado desde que la trajiste.".into())
            }
            _ => None,
        }
    }

    /// Retira un bot traído y su canal. La última comprobación y el borrado van con la base cogida,
    /// y quien llama tiene los cerrojos de la memoria y del perfil: no cabe nada en medio.
    pub(super) fn remove_imported_bot(
        &self,
        pack: &str,
        reference: &str,
        channel: Option<&str>,
        preview_id: &str,
        hashes: &[(String, String, String)],
    ) -> Result<(), String> {
        let id: BotId = reference
            .parse()
            .map_err(|_| "la referencia del bot no es válida".to_owned())?;
        const CHANGED: &str = "Ha cambiado mientras se deshacía. Vuelve a intentarlo.";
        let (rejected, archived) = self
            .dbx(|store| {
                if let Some(reason) = self.imported_bot_changed(store, pack, id) {
                    return Ok(Err(reason));
                }
                // Primero sus propuestas: si se corta aquí, el bot sigue y se puede repetir.
                let mut rejected = Vec::new();
                for p in store.list_profile_proposals(true)? {
                    if p.bot_id == id
                        && let Some(p) = store.decide_profile_proposal(
                            p.id,
                            ProfileProposalState::Rejected,
                            None,
                        )?
                    {
                        rejected.push(p);
                    }
                }
                let mut archived = None;
                if let Some(channel) = channel
                    && store.remove_pack_channel(pack, channel, preview_id, hashes)?
                {
                    archived = store.find_channel(channel)?;
                }
                if !store.remove_pack_bot(pack, reference, preview_id)? {
                    return Ok(Err(CHANGED.to_owned()));
                }
                Ok(Ok((rejected, archived)))
            })
            .map_err(|(_, reason)| reason)??;
        for proposal in rejected {
            self.emit(Event::ProfileProposalChanged { proposal });
        }
        if let Some(channel) = archived {
            self.emit(Event::ChannelUpdated { channel });
        }
        self.finish_bot_deletion(id);
        tracing::info!(bot = %id, "bot traído retirado al deshacer");
        self.emit(Event::BotDeleted { bot_id: id });
        Ok(())
    }

    fn import_install(&self, import: &str) -> Result<String, Failure> {
        let gone = || not_found("Esa importación ya no consta.");
        if !import.starts_with(PREFIX) {
            return Err(gone());
        }
        self.dbx(|s| s.pack_install_id(import))?.ok_or_else(gone)
    }

    fn undo_agent_import(&self, import: &str) -> Result<Answer, Failure> {
        self.import_install(import)?;
        let Reply::PackRemovalPreview {
            preview_id, items, ..
        } = self.preview_pack_removal(import)?
        else {
            return Err((ErrorCode::Internal, "no se ha podido revisar".into()));
        };
        let mut kept: Vec<KeptItem> = items
            .iter()
            .filter(|i| i.kind != "channel" && i.retention != Some(PackRetention::Missing))
            .filter_map(|i| {
                let reason = i.retention_reason.clone()?;
                Some(KeptItem {
                    name: i.name.clone(),
                    reason: self
                        .import_changed(import, &i.kind, &i.reference)
                        .unwrap_or(reason),
                })
            })
            .collect();
        let Reply::PackRemoved {
            removed, failed, ..
        } = self.remove_pack(import, &preview_id)?
        else {
            return Err((ErrorCode::Internal, "no se ha podido deshacer".into()));
        };
        kept.extend(
            failed
                .into_iter()
                .filter(|f| f.kind != "pack" && f.kind != "channel")
                .map(|f| KeptItem {
                    name: f.name,
                    reason: f.reason,
                }),
        );
        for item in removed.iter().filter(|i| i.kind == "bot") {
            // Las pendientes ya se han rechazado al quitarlo.
            let accepted = self.profile_proposals(true)?.iter().any(|p| {
                p.bot_id.to_string() == item.reference && p.state == ProfileProposalState::Accepted
            });
            if accepted {
                kept.push(KeptItem {
                    name: "Lo que aceptaste en «Sobre ti»".into(),
                    reason: "Lo aprobaste tú. Puedes borrarlo allí.".into(),
                });
            }
        }
        // Sin nada más que quitar, su huella ya no sirve.
        if self.dbx(|s| s.pack_install_id(import))?.is_none() {
            self.dbx(|s| s.delete_setting(&prints_key(import)))?;
        }
        Ok(Answer::Undone {
            removed: removed
                .into_iter()
                .filter(|i| i.kind != "channel")
                .map(|i| i.name)
                .collect(),
            kept,
        })
    }
}

#[cfg(test)]
mod tests;
