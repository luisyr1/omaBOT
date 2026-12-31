//! Traer un agente de OpenClaw o de Hermes (#1604).
//!
//! La carpeta la lee la aplicación, no el daemon: es el programa que la persona tiene delante, y así
//! el daemon no gana ninguna petición para abrir rutas que un bot pudiera aprovechar. También evita
//! el aislamiento del servicio (`PrivateTmp`, `ProtectSystem`), que no afecta a la aplicación. Al
//! daemon solo le llegan textos, por el canal privado del escritorio, y él los revisa y crea el bot.
//!
//! Se abren únicamente los ficheros de una lista cerrada. Lo demás se nombra por encima, sin abrirlo.
//! No se escribe nada en la carpeta, no se registra ningún contenido y no sale a la red.

use std::path::{Component, Path, PathBuf};
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use notes::Piece;
use omabot_proto::agent_import::{
    AGENT_IMPORT_CAPABILITY, AgentImportReply as Reply, AgentImportRequest as Request,
    CheckedSkill, CheckedText, Destination, DoubtfulPiece, EarlierImport, Exposure, ImportedAgent,
    ImportedFile, ImportedSkill, KeptItem, MAX_IMPORT_NOTES, MAX_IMPORT_TEXTS, origin_id,
    private_reason, private_skill_component,
};
use serde::Serialize;

use crate::folder::{self, Allowance, Dir, Skip};
use crate::manager::{Failure, Session};

mod config;
mod notes;
mod originals;
use originals::{Notice, Protected};

const DOC: usize = 128 * 1024;
const MEMORY: usize = 256 * 1024;
const CONFIG: usize = 1024 * 1024;
const SKILL: usize = omabot_proto::MAX_SKILL_FILE_BYTES;
const SKILL_SUPPORT: usize = 256 * 1024;
/// Lo que se lee como mucho de un agente entero.
const AGENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_AGENTS: usize = 20;
const MAX_SKILLS: usize = 60;
const MAX_DIARY: usize = 60;
const MAX_ABOUT: usize = omabot_proto::MAX_PENDING_PROFILE_PROPOSALS;
/// Una petición al daemon cabe en su línea de 1 MiB, también con los escapes de JSON.
const REQUEST_BYTES: usize = 900 * 1024;
const WAIT: Duration = Duration::from_secs(30);

#[derive(Serialize)]
pub(crate) struct Place {
    kind: &'static str,
    #[serde(skip)]
    path: String,
    id: usize,
    found: bool,
}

/// Algo que se queda fuera y por qué.
#[derive(Clone, Serialize, PartialEq, Debug)]
struct Left {
    what: String,
    why: &'static str,
}

/// Algo que el original podía hacer y dónde se da en omaBOT. No concede nada.
#[derive(Clone, Serialize, PartialEq, Debug)]
struct Could {
    what: String,
    place: &'static str,
}

/// Un texto revisado, tal como llega a la pantalla.
#[derive(Serialize)]
struct Reviewed {
    text: String,
    hidden: usize,
    warning: String,
    blocked: bool,
    /// Dónde había una clave que se ha quitado.
    secret_at: Vec<String>,
    /// Dónde y por qué podría llevar otra. Hay que marcarlo a mano.
    doubt: String,
}

#[derive(Serialize)]
struct Note {
    #[serde(flatten)]
    text: Reviewed,
    /// Viene del diario, no de la memoria de fondo.
    diary: bool,
}

#[derive(Serialize)]
struct Skill {
    #[serde(flatten)]
    checked: CheckedSkill,
    source: ImportedSkill,
    /// Ficheros que no se traen: no son texto, son enlaces o pesan demasiado.
    skipped: usize,
}

impl Skill {
    /// Una duda basta para descartar el original entero, aunque el servicio
    /// no haya rellenado el motivo de rechazo.
    fn from_review(checked: CheckedSkill, source: ImportedSkill, skipped: usize) -> Self {
        if checked.doubt.is_empty() && checked.refused.is_empty() {
            return Self {
                checked,
                source,
                skipped,
            };
        }
        let refused = if checked.doubt.is_empty() {
            checked.refused
        } else {
            "un fichero o su nombre podría contener una clave".into()
        };
        Self {
            checked: CheckedSkill {
                refused,
                ..CheckedSkill::default()
            },
            source: ImportedSkill::default(),
            skipped: 0,
        }
    }
}

#[derive(Serialize)]
struct Found {
    origin: String,
    protected: Vec<Notice>,
    #[serde(skip)]
    private: Private,
    name: String,
    soul: Reviewed,
    instructions: Reviewed,
    notes: Vec<Note>,
    about: Vec<Reviewed>,
    skills: Vec<Skill>,
    /// Dónde había claves en la memoria y en lo que sabe de la persona. No llegan a la pantalla.
    secret_at: Vec<String>,
    /// Lo que llama la atención de sus notas al leerlas seguidas.
    notes_warning: String,
    could: Vec<Could>,
    left: Vec<Left>,
    earlier: Vec<EarlierImport>,
    shared_skills: usize,
}

#[derive(Serialize)]
pub(crate) struct Folder {
    kind: &'static str,
    agents: Vec<Found>,
    /// Lo que conviene saber de la carpeta entera.
    remarks: Vec<String>,
}

/// Lo que pasa al crear: el bot, o las partes que faltan por confirmar.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Outcome {
    Created(Created),
    Doubtful { pieces: Vec<DoubtfulPiece> },
}

#[derive(Serialize)]
pub(crate) struct Created {
    import_id: String,
    bot_id: omabot_proto::BotId,
    name: String,
    notes: usize,
    about: usize,
    skills: Vec<String>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Undone {
    removed: Vec<String>,
    kept: Vec<KeptItem>,
}

// ───────────────────────────── Leer ─────────────────────────────

#[derive(Default)]
struct Private {
    protected: Protected,
    skills: Vec<ImportedSkill>,
}

impl Private {
    fn resolve(
        &self,
        agent: &mut ImportedAgent,
        selected: &[usize],
        skills: Vec<ImportedSkill>,
    ) -> Result<Vec<ImportedSkill>, String> {
        self.protected.select(agent, selected)?;
        if skills.len() > self.skills.len() {
            return Err(LOST.into());
        }
        let mut seen = std::collections::HashSet::new();
        skills
            .into_iter()
            .map(|s| {
                if !seen.insert(s.name.clone()) {
                    return Err(LOST.to_owned());
                }
                self.skills
                    .iter()
                    .find(|f| f.name == s.name)
                    .cloned()
                    .ok_or_else(|| LOST.to_owned())
            })
            .collect()
    }
}

struct Document {
    file: String,
    day: Option<String>,
    text: String,
}

impl Document {
    fn destination(&self) -> Destination {
        match self.file.as_str() {
            "SOUL.md" | "IDENTITY.md" => Destination::Personality,
            "AGENTS.md" => Destination::Instructions,
            "USER.md" | "memories/USER.md" => Destination::About,
            _ => Destination::Memory,
        }
    }
}

#[derive(Default)]
struct Raw {
    documents: Vec<Document>,
    origin: String,
    name: String,
    /// Con las mismas líneas que `SOUL.md`; lo que sobra viene de `IDENTITY.md`.
    soul: String,
    soul_lines: usize,
    instructions: String,
    notes: Vec<RawNote>,
    about: Vec<Piece>,
    about_file: &'static str,
    skills: Vec<(ImportedSkill, usize)>,
    could: Vec<Could>,
    left: Vec<Left>,
    /// Cuántas habilidades eran comunes a todos los agentes de la carpeta.
    shared_skills: usize,
    /// Lo que se ha quitado de los textos al ordenarlos.
    dropped: notes::Dropped,
}

struct RawNote {
    piece: Piece,
    /// Fichero del que sale, apto para enseñarlo.
    file: String,
    diary: bool,
}

/// Nombres que se reconocen sin abrirlos. Lo que no está aquí solo se cuenta.
fn reason(name: &str) -> Option<&'static str> {
    Some(match name.to_lowercase().as_str() {
        "cron" | "cron.json" => "Tareas programadas: créalas en omaBOT como rutinas.",
        "heartbeat.md" => "Repasos cada cierto rato: en omaBOT son las rondas del bot.",
        "tools.md" => "Apuntes técnicos de su instalación anterior, que aquí no valen.",
        "bootstrap.md" | "boot.md" => "Solo servía para estrenar el agente en su aplicación.",
        "hooks" | "plugins" | "extensions" | "scripts" | "bin" => {
            "Programas de la aplicación anterior: aquí no se ejecutan."
        }
        _ => return private_reason(name),
    })
}

const CONFIGS: [&str; 2] = ["openclaw.json", "clawdbot.json"];

const TAKEN: [&str; 13] = [
    "SOUL.md",
    "AGENTS.md",
    "IDENTITY.md",
    "USER.md",
    "MEMORY.md",
    "memory",
    "memories",
    "skills",
    "openclaw.json",
    "clawdbot.json",
    "config.yaml",
    "profiles",
    ".git",
];

/// Resume lo que hay y no se trae, por motivos.
fn left_out(dir: &Dir, own: impl Fn(&str) -> bool, left: &mut Vec<Left>) {
    let mut groups: Vec<(&'static str, usize)> = Vec::new();
    let mut other = 0;
    for entry in dir.entries() {
        let why = if entry.is_link {
            if left.iter().any(|l| l.what == entry.name) {
                continue;
            }
            "Son enlaces a otro sitio: no se siguen."
        } else if TAKEN.contains(&entry.name.as_str()) || own(&entry.name) {
            continue;
        } else if let Some(why) = reason(&entry.name) {
            why
        } else {
            other += 1;
            continue;
        };
        match groups.iter_mut().find(|(w, _)| *w == why) {
            Some((_, n)) => *n += 1,
            None => groups.push((why, 1)),
        }
    }
    for (why, n) in groups {
        push_left(left, count(n, "entrada omitida", "entradas omitidas"), why);
    }
    if other > 0 {
        push_left(
            left,
            if other == 1 {
                "Otra cosa de la carpeta".into()
            } else {
                format!("Otras {other} cosas de la carpeta")
            },
            "No son partes de un agente que omaBOT conozca. No se han abierto.",
        );
    }
}

/// Solo una fecha de calendario puede pasar del nombre del fichero al texto revisado.
fn diary_date(file: &str) -> Option<&str> {
    let date = file.strip_suffix(".md")?;
    let (year, rest) = date.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    if (year.len(), month.len(), day.len()) != (4, 2, 2)
        || ![year, month, day]
            .iter()
            .all(|s| s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let year = year.parse::<u16>().ok()?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let last = match month {
        "02" if leap => 29,
        "02" => 28,
        "04" | "06" | "09" | "11" => 30,
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        _ => return None,
    };
    (year > 0 && (1..=last).contains(&day.parse::<u8>().ok()?)).then_some(date)
}

fn push_left(left: &mut Vec<Left>, what: impl Into<String>, why: &'static str) {
    let item = Left {
        what: what.into(),
        why,
    };
    if !left.contains(&item) {
        left.push(item);
    }
}

fn skip_reason(skip: Skip) -> Option<&'static str> {
    Some(match skip {
        Skip::Missing => return None,
        Skip::Odd => "Es un enlace o no es un fichero normal: no se abre.",
        Skip::TooBig => "Pesa demasiado, o ya se ha leído todo lo que cabe de un agente.",
        Skip::NotText => "No es un texto que se pueda leer.",
        Skip::Denied => "No hay permiso para leerlo.",
    })
}

impl Raw {
    fn collect(&mut self, dir: &Dir, file: &'static str, max: usize) {
        let name = file.strip_prefix("memories/").unwrap_or(file);
        match dir.text(name, max) {
            Ok(text) => self.documents.push(Document {
                file: file.into(),
                day: None,
                text,
            }),
            Err(skip) => {
                if let Some(why) = skip_reason(skip) {
                    push_left(&mut self.left, name, why);
                }
            }
        }
    }

    fn prepare(&mut self, doc: Document) {
        let text = folder::normalize(&doc.text);
        match doc.file.as_str() {
            "IDENTITY.md" => {
                let identity = notes::identity(&text, &mut self.dropped);
                if let Some(name) = identity.name.filter(|n| !n.trim().is_empty()) {
                    self.name = name;
                }
                if !identity.traits.is_empty() {
                    self.soul.push_str("\n\n- ");
                    self.soul.push_str(&identity.traits.join("\n- "));
                }
            }
            "SOUL.md" => {
                self.soul = notes::document(&text, &mut self.dropped);
                self.soul_lines = self.soul.lines().count();
            }
            "AGENTS.md" => self.instructions = notes::document(&text, &mut self.dropped),
            "USER.md" => self.know_person(&text, "USER.md"),
            "memories/USER.md" => self.know_person(&text, "memories/USER.md"),
            _ => self.remember(
                &text,
                &doc.file,
                doc.file.starts_with("Diario"),
                doc.day.as_deref(),
            ),
        }
    }

    fn sub(&mut self, dir: &Dir, name: &'static str) -> Option<Dir> {
        match dir.dir(name) {
            Ok(sub) => Some(sub),
            Err(skip) => {
                if let Some(why) = skip_reason(skip) {
                    push_left(&mut self.left, name, why);
                }
                None
            }
        }
    }

    fn remember(&mut self, text: &str, file: &str, diary: bool, day: Option<&str>) {
        for piece in notes::split(text, &mut self.dropped) {
            if self.notes.len() >= MAX_IMPORT_NOTES {
                push_left(
                    &mut self.left,
                    "Notas de más",
                    "Hay demasiadas para la memoria de un bot. Se han leído las primeras.",
                );
                return;
            }
            let dated = day.map_or_else(
                || piece.text.clone(),
                |day| format!("{day}: {}", piece.text),
            );
            // Con la fecha delante puede pasarse por poco.
            let text = if dated.chars().count() > notes::NOTE_CHARS {
                piece.text
            } else {
                dated
            };
            self.notes.push(RawNote {
                piece: Piece {
                    text,
                    lines: piece.lines,
                },
                file: file.to_owned(),
                diary,
            });
        }
    }

    /// Los nombres de las entradas omitidas no pasan por la revisión de secretos.
    fn not_read(&mut self, dir: &Dir, label: &str, read: impl Fn(&str) -> bool) {
        let (mut folders, mut links, mut others) = (0, 0, 0);
        let mut private = 0;
        for entry in dir.entries() {
            if private_reason(&entry.name).is_some() {
                private += 1;
                continue;
            }
            if entry.is_link {
                links += 1;
            } else if entry.is_dir {
                folders += 1;
            } else if !read(&entry.name) {
                others += 1;
            }
        }
        if private > 0 {
            let omitted = count(private, "entrada privada", "entradas privadas");
            push_left(
                &mut self.left,
                format!("{label}: {omitted}"),
                "No se abren.",
            );
        }
        for (number, why) in [
            (
                folders,
                "Son subcarpetas: solo se leen los ficheros de primer nivel.",
            ),
            (links, "Son enlaces a otro sitio: no se siguen."),
            (
                others,
                "No tienen el nombre o el formato que se espera, así que no se leen.",
            ),
        ] {
            if number > 0 {
                let omitted = count(number, "entrada omitida", "entradas omitidas");
                push_left(&mut self.left, format!("{label}: {omitted}"), why);
            }
        }
    }

    fn know_person(&mut self, text: &str, file: &'static str) {
        self.about_file = file;
        let mut about = notes::about(text, &mut self.dropped);
        if about.len() > MAX_ABOUT {
            about.truncate(MAX_ABOUT);
            push_left(
                &mut self.left,
                "Parte de lo que sabe de ti",
                "Es muy largo. Se propone el principio.",
            );
        }
        self.about = about;
    }

    fn take_skills(&mut self, dir: &Dir) {
        // Hermes apunta aquí las que trae de serie: `nombre:huella`, una por línea.
        let bundled: Vec<String> = dir
            .text(".bundled_manifest", DOC)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split(':').next())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect();
        let mut seen = Seen {
            bundled,
            ..Seen::default()
        };
        self.skills_in(dir, 0, &mut seen);
        if seen.standard > 0 {
            push_left(
                &mut self.left,
                count(seen.standard, "habilidad de serie", "habilidades de serie"),
                "Las trae Hermes, no son tuyas. Si cambiaste alguna, impórtala desde Skills.",
            );
        }
        // Ninguno de estos nombres ha pasado por CheckSkill.
        for (number, why) in [
            (seen.private, "Carpetas privadas. No se abren."),
            (seen.inaccessible, "No se puede abrir la carpeta."),
            (
                seen.unread,
                "Su «SKILL.md» no se puede leer o pesa demasiado.",
            ),
            (
                seen.links,
                "Son enlaces a otro sitio: no se siguen. Puedes importarlas desde Skills.",
            ),
            (
                seen.extra,
                "No caben más de una vez. Puedes importarlas desde Skills.",
            ),
            (
                seen.lowercase,
                "Su fichero se llama «skill.md». Cámbiale el nombre a «SKILL.md» y vuelve a mirar.",
            ),
            (
                seen.deep,
                "Están en carpetas demasiado hondas. Puedes importarlas desde Skills.",
            ),
            (seen.bare, "No tienen dentro ningún «SKILL.md»."),
        ] {
            if number > 0 {
                push_left(
                    &mut self.left,
                    count(number, "habilidad omitida", "habilidades omitidas"),
                    why,
                );
            }
        }
    }

    /// Hermes las agrupa en carpetas; OpenClaw las tiene seguidas. Devuelve si había alguna.
    fn skills_in(&mut self, dir: &Dir, depth: usize, seen: &mut Seen) -> bool {
        let mut any = false;
        for entry in dir.entries() {
            if entry.name.starts_with('.') || !(entry.is_dir || entry.is_link) {
                continue;
            }
            any = true;
            if private_reason(&entry.name).is_some() {
                seen.private += 1;
                continue;
            }
            if entry.is_link {
                seen.links += 1;
                continue;
            }
            if seen.bundled.contains(&entry.name) {
                seen.standard += 1;
                continue;
            }
            let Ok(sub) = dir.dir(&entry.name) else {
                seen.inaccessible += 1;
                continue;
            };
            if sub.has_file("SKILL.md") {
                if self.skills.len() >= MAX_SKILLS {
                    seen.extra += 1;
                    continue;
                }
                let Ok(text) = sub.text("SKILL.md", SKILL) else {
                    seen.unread += 1;
                    continue;
                };
                let mut skill = ImportedSkill {
                    name: entry.name,
                    text,
                    files: Vec::new(),
                    confirmed: false,
                };
                let mut skipped = 0;
                self.support(&sub, "", 1, &mut skill, &mut skipped);
                skill.files.sort_by(|a, b| a.path.cmp(&b.path));
                self.skills.push((skill, skipped));
                continue;
            }
            let inside = sub.entries();
            if inside
                .iter()
                .any(|e| !e.is_dir && e.name.eq_ignore_ascii_case("SKILL.md"))
            {
                seen.lowercase += 1;
            } else if depth < 2 {
                if !self.skills_in(&sub, depth + 1, seen) {
                    seen.bare += 1;
                }
            } else if inside.iter().any(|e| e.is_dir) {
                seen.deep += 1;
            } else {
                seen.bare += 1;
            }
        }
        any
    }

    fn support(
        &mut self,
        dir: &Dir,
        base: &str,
        depth: usize,
        skill: &mut ImportedSkill,
        skipped: &mut usize,
    ) {
        for entry in dir.entries() {
            let path = format!("{base}{}", entry.name);
            if path == "SKILL.md" {
                continue;
            }
            // Un `.env` dentro de una habilidad tampoco se abre.
            let closed = private_skill_component(&entry.name);
            if closed || skill.files.len() + 1 >= omabot_proto::MAX_SKILL_FILES {
                *skipped += 1;
            } else if entry.is_dir {
                match dir.dir(&entry.name) {
                    Ok(sub) if depth < omabot_proto::MAX_SKILL_DEPTH => {
                        self.support(&sub, &format!("{path}/"), depth + 1, skill, skipped);
                    }
                    _ => *skipped += 1,
                }
            } else {
                match dir.text(&entry.name, SKILL_SUPPORT) {
                    Ok(text) => skill.files.push(ImportedFile { path, text }),
                    _ => *skipped += 1,
                }
            }
        }
    }

    /// Cuenta lo que se ha quitado de los textos: nada desaparece en silencio.
    fn tell_dropped(&mut self) {
        let d = std::mem::take(&mut self.dropped);
        for (n, one, more, why) in [
            (
                d.comments,
                "comentario oculto",
                "comentarios ocultos",
                "No se ven al leer el fichero con formato, así que no se traen.",
            ),
            (
                d.filler,
                "línea de relleno",
                "líneas de relleno",
                "Rayas, casillas vacías y pistas de la plantilla.",
            ),
            (
                d.headers,
                "cabecera de propiedades",
                "cabeceras de propiedades",
                "Datos para su aplicación anterior.",
            ),
        ] {
            if n > 0 {
                push_left(&mut self.left, count(n, one, more), why);
            }
        }
    }

    fn empty(&self) -> bool {
        self.documents.iter().all(|d| d.text.is_empty())
            && self.soul.trim().is_empty()
            && self.instructions.trim().is_empty()
            && self.notes.is_empty()
            && self.about.is_empty()
            && self.skills.is_empty()
    }

    fn could(&mut self, what: impl Into<String>, place: &'static str) {
        self.could.push(Could {
            what: what.into(),
            place,
        });
    }

    fn inventory(&mut self, jobs: Option<usize>, connectors: usize) {
        const LIMIT: usize = 100;
        if jobs.is_none() {
            self.could("Hacer tareas a una hora", "Rutinas");
        }
        for i in 1..=jobs.unwrap_or_default().min(LIMIT) {
            self.could(format!("Revisar la tarea {i} de cron/jobs.json"), "Rutinas");
        }
        for i in 1..=connectors.min(LIMIT) {
            self.could(
                format!("Revisar el servidor MCP {i} de la configuración"),
                "Ajustes → Complementos",
            );
        }
        if jobs.unwrap_or_default() > LIMIT || connectors > LIMIT {
            push_left(
                &mut self.left,
                "Otras tareas o servidores",
                "Solo se muestran los primeros 100 de cada tipo.",
            );
        }
    }

    fn talked_by(&mut self, channels: &[&'static str]) {
        if !channels.is_empty() {
            self.could(
                format!("Hablar contigo por {}", channels.join(", ")),
                "Ajustes → Pasarelas",
            );
        }
    }
}

/// Lo que se va encontrando al buscar habilidades.
#[derive(Default)]
struct Seen {
    bundled: Vec<String>,
    standard: usize,
    private: usize,
    inaccessible: usize,
    links: usize,
    extra: usize,
    lowercase: usize,
    deep: usize,
    bare: usize,
    unread: usize,
}

fn count(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

struct Reading {
    kind: &'static str,
    agents: Vec<Raw>,
    remarks: Vec<String>,
}

const CAPABILITIES: &str = "Editar agente → Capacidades";

fn openclaw_workspace(dir: &Dir, number: usize) -> Raw {
    let mut raw = Raw {
        name: format!("Agente {number}"),
        ..Raw::default()
    };
    raw.collect(dir, "SOUL.md", DOC);
    raw.collect(dir, "IDENTITY.md", DOC);
    raw.collect(dir, "AGENTS.md", DOC);
    raw.collect(dir, "MEMORY.md", MEMORY);
    if dir.has_dir("memory")
        && let Some(diary) = raw.sub(dir, "memory")
    {
        let mut days: Vec<String> = diary
            .entries()
            .into_iter()
            .filter(|e| !e.is_dir && !e.is_link && e.name.ends_with(".md"))
            .filter(|e| private_reason(&e.name).is_none())
            .map(|e| e.name)
            .collect();
        // De lo último a lo primero: si no cabe todo, se queda fuera lo más viejo.
        days.reverse();
        if days.len() > MAX_DIARY {
            days.truncate(MAX_DIARY);
            push_left(
                &mut raw.left,
                "Los días más antiguos de su diario",
                "Son muchos. Se han leído los más recientes.",
            );
        }
        for (index, day) in days.into_iter().enumerate() {
            let file = format!("Diario, entrada {}", index + 1);
            match diary.text(&day, MEMORY) {
                Ok(text) => raw.documents.push(Document {
                    file,
                    day: diary_date(&day).map(str::to_owned),
                    text,
                }),
                Err(skip) => {
                    if let Some(why) = skip_reason(skip) {
                        push_left(&mut raw.left, file, why);
                    }
                }
            }
        }
        raw.not_read(&diary, "Diario", |name| name.ends_with(".md"));
    }
    raw.collect(dir, "USER.md", DOC);
    if dir.has_dir("skills")
        && let Some(skills) = raw.sub(dir, "skills")
    {
        raw.take_skills(&skills);
    }
    left_out(dir, |_| false, &mut raw.left);
    if dir.crowded() {
        push_left(
            &mut raw.left,
            "Lo que no ha dado tiempo a mirar",
            "La carpeta tiene demasiados ficheros y se ha parado antes del final.",
        );
    }
    raw.could(
        "Usar el ordenador: órdenes, ficheros y navegador",
        CAPABILITIES,
    );
    raw.could("Apuntar cosas en su memoria", CAPABILITIES);
    if dir.has_file("HEARTBEAT.md") {
        raw.could("Repasar cosas cada cierto rato", "Editar agente → Rondas");
    }
    raw
}

#[derive(Debug, PartialEq)]
enum Outside {
    /// En otro sitio: no se va a buscar sin que la persona lo pida.
    Elsewhere,
    /// Dentro, pero en una carpeta de claves o conversaciones.
    Private,
}

/// Ruta de un agente según `openclaw.json`, relativa a la carpeta elegida.
fn inside(declared: &str, root: &Path, home: Option<&Path>) -> Result<String, Outside> {
    let path = match (declared.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(declared),
    };
    let usual = |name: &str| home.map(|h| h.join(name));
    // Una copia de la carpeta sigue nombrando la original.
    let relative = [
        Some(root.to_path_buf()),
        usual(".openclaw"),
        usual(".clawdbot"),
    ]
    .into_iter()
    .flatten()
    .find_map(|base| path.strip_prefix(base).ok().map(Path::to_path_buf))
    .ok_or(Outside::Elsewhere)?;
    let parts: Option<Vec<&str>> = relative
        .components()
        .map(|c| match c {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let parts = parts.filter(|p| !p.is_empty()).ok_or(Outside::Elsewhere)?;
    if parts
        .iter()
        .any(|p| p.starts_with('.') || reason(p).is_some())
    {
        return Err(Outside::Private);
    }
    Ok(parts.join("/"))
}

fn scheduled_jobs(dir: &Dir) -> Option<usize> {
    let Ok(cron) = dir.dir("cron") else {
        return Some(0);
    };
    config::job_count(&cron.text("jobs.json", CONFIG).ok()?)
}

fn read_openclaw(
    root: &Dir,
    path: &Path,
    home: Option<&Path>,
    allowance: &dyn Fn() -> Allowance,
) -> Reading {
    let mut remarks: Vec<String> = Vec::new();
    // `clawdbot.json` es el nombre que tenía antes.
    let file = CONFIGS
        .into_iter()
        .find(|name| root.has_file(name))
        .unwrap_or(CONFIGS[0]);
    let config = match root.text(file, CONFIG) {
        Ok(text) => {
            if text.contains("$include") {
                remarks.push("Su configuración se reparte en varios ficheros y solo se ha mirado el principal. Puede faltar algún agente: elige su carpeta a mano.".into());
            }
            let parsed = config::OpenClaw::parse(&text);
            if parsed.is_none() {
                remarks.push("No se ha entendido openclaw.json. Se han buscado los agentes por el nombre de sus carpetas.".into());
            }
            parsed
        }
        Err(Skip::Missing) => None,
        Err(_) => {
            remarks.push("openclaw.json no se puede leer. Se han buscado los agentes por el nombre de sus carpetas.".into());
            None
        }
    }
    .unwrap_or_default();
    let channels = config.channels();
    let connectors = config.connectors();
    let jobs = scheduled_jobs(root);
    let mut wanted = Vec::new();
    let mut elsewhere = 0;
    let mut private = 0;
    let mut want = |place: Result<String, Outside>| match place {
        Ok(place) if !wanted.contains(&place) => wanted.push(place),
        Ok(_) => {}
        Err(Outside::Elsewhere) => elsewhere += 1,
        Err(Outside::Private) => private += 1,
    };
    let main = config
        .default_workspace()
        .map_or(Ok("workspace".into()), |w| inside(w, path, home));
    let declared = config.agents();
    if !declared
        .iter()
        .any(|a| a.id == "main" && a.workspace.is_some())
    {
        want(main);
    }
    for agent in declared {
        let place = match &agent.workspace {
            Some(workspace) => inside(workspace, path, home),
            None if agent.id == "main" => continue,
            None if agent.id.contains('/') => Err(Outside::Elsewhere),
            None => Ok(format!("workspace-{}", agent.id)),
        };
        want(place);
    }
    for entry in root.entries() {
        if entry.is_dir && entry.name.starts_with("workspace-") {
            want(Ok(entry.name));
        }
    }
    if private > 0 {
        remarks.push("La configuración señala como agente una carpeta de claves o de conversaciones. No se ha abierto.".into());
    }
    if elsewhere > 0 {
        remarks.push(if elsewhere == 1 {
            "Hay un agente que se guarda en otra carpeta. No se ha abierto: si quieres traerlo, elígela tú.".into()
        } else {
            format!("Hay {elsewhere} agentes que se guardan en otras carpetas. No se han abierto: si quieres traerlos, elígelas tú.")
        });
    }
    if wanted.len() > MAX_AGENTS {
        remarks.push(format!(
            "Hay más de {MAX_AGENTS} agentes. Se enseñan los primeros."
        ));
        wanted.truncate(MAX_AGENTS);
    }
    let mut agents: Vec<Raw> = Vec::new();
    let mut empty = 0;
    for place in wanted {
        let dir = match root.walk(&place) {
            Ok(dir) => dir.with(allowance()),
            Err(Skip::Missing) => continue,
            Err(_) => {
                remarks.push("La carpeta de un agente es un enlace o está en otro disco. No se ha abierto: si quieres traerlo, elígela tú.".into());
                continue;
            }
        };
        let mut raw = openclaw_workspace(&dir, agents.len() + 1);
        // Las habilidades comunes van con el primero.
        if agents.is_empty()
            && root.has_dir("skills")
            && let Some(skills) = raw.sub(root, "skills")
        {
            let own = raw.skills.len();
            raw.take_skills(&skills);
            // La suya manda sobre la común del mismo nombre, si son iguales.
            let mut shared = raw.skills.split_off(own);
            shared.retain(|(s, _)| {
                !raw.skills.iter().any(|(local, _)| {
                    local.name == s.name && local.text == s.text && local.files == s.files
                })
            });
            raw.skills.extend(shared);
            if raw.skills.len() > own {
                raw.shared_skills = raw.skills.len() - own;
            }
        }
        if raw.empty() {
            empty += 1;
            continue;
        }
        if agents.is_empty() {
            left_out(root, |n| n.starts_with("workspace"), &mut raw.left);
        }
        raw.inventory(jobs, connectors);
        raw.talked_by(&channels);
        raw.origin = origin_id("openclaw", &path.join(&place).to_string_lossy());
        agents.push(raw);
    }
    if empty > 0 {
        remarks.push("Hay carpetas de agente vacías o a medias: no salen en la lista.".into());
    }
    Reading {
        kind: "openclaw",
        agents,
        remarks,
    }
}

fn hermes_agent(dir: &Dir, path: &Path, name: &str) -> Raw {
    let mut raw = Raw {
        name: name.to_owned(),
        ..Raw::default()
    };
    raw.collect(dir, "SOUL.md", DOC);
    raw.collect(dir, "AGENTS.md", DOC);
    if dir.has_dir("memories")
        && let Some(memories) = raw.sub(dir, "memories")
    {
        raw.collect(&memories, "memories/MEMORY.md", MEMORY);
        raw.collect(&memories, "memories/USER.md", DOC);
        raw.not_read(&memories, "Memoria", |name| {
            matches!(name, "MEMORY.md" | "USER.md") || name.ends_with(".lock")
        });
    }
    if dir.has_dir("skills")
        && let Some(skills) = raw.sub(dir, "skills")
    {
        raw.take_skills(&skills);
    }
    left_out(dir, |_| false, &mut raw.left);
    if dir.crowded() {
        push_left(
            &mut raw.left,
            "Lo que no ha dado tiempo a mirar",
            "La carpeta tiene demasiados ficheros y se ha parado antes del final.",
        );
    }
    raw.could(
        "Usar el ordenador: órdenes, ficheros y navegador",
        CAPABILITIES,
    );
    raw.could("Apuntar cosas en su memoria", CAPABILITIES);
    // La configuración solo aporta recuentos y canales conocidos.
    let config = dir
        .text("config.yaml", CONFIG)
        .map(|text| config::hermes(&text))
        .unwrap_or_default();
    raw.inventory(scheduled_jobs(dir), config.connectors);
    raw.talked_by(&config.channels);
    raw.origin = origin_id("hermes", &path.to_string_lossy());
    raw
}

fn read_hermes(root: &Dir, path: &Path, allowance: &dyn Fn() -> Allowance) -> Reading {
    let mut agents = vec![hermes_agent(root, path, "Hermes")];
    let mut remarks = Vec::new();
    // Cada perfil es otro agente, con la misma forma.
    if let Ok(profiles) = root.dir("profiles") {
        let entries = profiles.entries();
        let links = entries.iter().filter(|e| e.is_link).count();
        if links > 0 {
            let omitted = count(links, "perfil omitido", "perfiles omitidos");
            remarks.push(format!("{omitted}. No se siguen enlaces a otros sitios."));
        }
        for entry in entries.into_iter().filter(|e| e.is_dir) {
            if agents.len() >= MAX_AGENTS {
                remarks.push(format!(
                    "Hay más de {MAX_AGENTS} agentes. Se enseñan los primeros."
                ));
                break;
            }
            if let Ok(dir) = profiles.dir(&entry.name) {
                let dir = dir.with(allowance());
                let place = path.join("profiles").join(&entry.name);
                agents.push(hermes_agent(
                    &dir,
                    &place,
                    &format!("Perfil {}", agents.len()),
                ));
            }
        }
    }
    let all = agents.len();
    agents.retain(|a| !a.empty());
    if agents.len() < all && !agents.is_empty() {
        remarks.push("Hay carpetas de agente vacías o a medias: no salen en la lista.".into());
    }
    Reading {
        kind: "hermes",
        agents,
        remarks,
    }
}

const NOT_AN_AGENT: &str = "En esa carpeta no hay ningún agente de OpenClaw ni de Hermes. Suele ser ~/.openclaw o ~/.hermes.";

const CANCELLED: &str = "Cancelado.";

fn read_folder(
    path: &Path,
    home: Option<&Path>,
    cancel: &Arc<AtomicBool>,
) -> Result<Reading, String> {
    // Cada agente tiene su cupo: uno enorme no deja a los demás sin leer.
    let allowance = || Allowance::new(cancel.clone(), AGENT_BYTES);
    let root = Dir::root(path, allowance()).map_err(|skip| {
        match skip {
            Skip::Missing => "Esa carpeta no existe.",
            Skip::Denied => "No hay permiso para leer esa carpeta.",
            _ => "Eso no es una carpeta que se pueda leer.",
        }
        .to_owned()
    })?;
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut reading = if CONFIGS.iter().any(|c| root.has_file(c)) || root.has_dir("workspace") {
        read_openclaw(&root, &path, home, &allowance)
    } else if root.has_dir("memories") || root.has_file("config.yaml") {
        read_hermes(&root, &path, &allowance)
    } else if ["SOUL.md", "IDENTITY.md", "MEMORY.md"]
        .iter()
        .any(|f| root.has_file(f))
    {
        // La carpeta de un solo agente.
        let mut raw = openclaw_workspace(&root, 1);
        raw.origin = origin_id("openclaw", &path.to_string_lossy());
        Reading {
            kind: "openclaw",
            agents: vec![raw],
            remarks: Vec::new(),
        }
    } else {
        return Err(NOT_AN_AGENT.into());
    };
    if root.cancelled() {
        return Err(CANCELLED.into());
    }
    reading.agents.retain(|a| !a.empty());
    if reading.agents.is_empty() && reading.remarks.is_empty() {
        return Err("Esa carpeta está vacía o a medias: no hay nada que traer.".into());
    }
    Ok(reading)
}

// ───────────────────────────── Preguntar al daemon ─────────────────────────────

struct Daemon(Session);

const LOST: &str = "Se ha perdido la conexión con omaBOT. Vuelve a intentarlo.";
/// Al escribir no se sabe si llegó a hacerse.
const UNSURE: &str = "Se ha perdido la conexión con omaBOT a medias. Mira en el equipo si el bot se ha creado antes de repetir.";

impl Daemon {
    async fn open(socket: &Path) -> Result<Self, String> {
        match Session::open(socket, AGENT_IMPORT_CAPABILITY).await {
            Ok(session) => Ok(Self(session)),
            Err(Failure::Unsupported) => Err(
                "El servicio de omaBOT no admite traer agentes desde esta aplicación. Actualiza omaBOT y vuelve a abrirlo.".into(),
            ),
            Err(_) => Err("No hay conexión con omaBOT.".into()),
        }
    }

    async fn ask(&mut self, request: &Request, lost: &str) -> Result<Reply, String> {
        let reply = self.0.exchange(request, WAIT).await.ok_or(lost)?;
        match serde_json::from_value(reply) {
            Ok(Reply::Refused { message }) => Err(message),
            Ok(reply) => Ok(reply),
            Err(_) => Err(lost.to_owned()),
        }
    }

    /// Revisa textos en tandas que caben en una petición. Devuelve uno por cada uno.
    /// Con `together` van seguidos en una sola: las notas de un bot siempre caben.
    async fn check(
        &mut self,
        texts: Vec<String>,
        together: bool,
    ) -> Result<(Vec<CheckedText>, String), String> {
        let mut whole = String::new();
        let mut out = Vec::with_capacity(texts.len());
        let mut batch = Vec::new();
        let mut size = 0;
        let mut texts = texts.into_iter().peekable();
        while let Some(text) = texts.next() {
            size += json_size(&text);
            batch.push(text);
            let full = texts.peek().is_none_or(|next| {
                size + json_size(next) > REQUEST_BYTES || batch.len() >= MAX_IMPORT_TEXTS
            });
            if !full {
                continue;
            }
            let sent = batch.len();
            size = 0;
            let request = Request::Check {
                texts: std::mem::take(&mut batch),
                together,
            };
            match self.ask(&request, LOST).await? {
                Reply::Checked { texts, together } if texts.len() == sent => {
                    out.extend(texts);
                    if !together.is_empty() {
                        whole = together;
                    }
                }
                _ => return Err(LOST.into()),
            }
        }
        Ok((out, whole))
    }

    async fn review(&mut self, mut raw: Raw) -> Result<Found, String> {
        let mut private = Private::default();
        for doc in std::mem::take(&mut raw.documents) {
            let exposure = if json_size(&doc.text) > REQUEST_BYTES {
                Exposure::Exclude
            } else {
                let request = Request::CheckOriginal {
                    text: doc.text.clone(),
                };
                let Reply::Original { exposure } = self.ask(&request, LOST).await? else {
                    return Err(LOST.into());
                };
                exposure
            };
            if exposure == Exposure::Clear {
                raw.prepare(doc);
                continue;
            }
            private
                .protected
                .withhold(doc.destination(), doc.text, exposure);
        }
        raw.tell_dropped();
        // Revisar tanto el original como la propuesta. Limpiar o recortar un
        // nombre puede borrar indicios que solo se ven en el original.
        let oversized = json_size(&raw.name) > REQUEST_BYTES;
        let original = if oversized { String::new() } else { raw.name };
        let proposed = notes::tidy_name(&original).unwrap_or_default();
        let texts = vec![original, proposed, raw.soul, raw.instructions];
        let (checked, _) = self.check(texts, false).await?;
        let about_texts = raw.about.iter().map(|p| p.text.clone()).collect();
        let (about, _) = self.check(about_texts, true).await?;
        let note_texts = raw.notes.iter().map(|n| n.piece.text.clone()).collect();
        let (notes, notes_warning) = self.check(note_texts, true).await?;
        let mut head = checked.into_iter();
        let (Some(original), Some(name), Some(soul), Some(instructions)) =
            (head.next(), head.next(), head.next(), head.next())
        else {
            return Err(LOST.into());
        };
        let soul = reviewed(soul, |line| {
            if line <= raw.soul_lines {
                format!("SOUL.md, línea {line}")
            } else {
                "IDENTITY.md".to_owned()
            }
        });
        let instructions = reviewed(instructions, |line| format!("AGENTS.md, línea {line}"));
        let place = |file: &str, piece: &Piece, line: usize| {
            let line = piece
                .lines
                .get(line - 1)
                .or(piece.lines.last())
                .unwrap_or(&1);
            format!("{file}, línea {line}")
        };
        let mut secret_at = Vec::new();
        let mut keep = |text: CheckedText, file: &str, piece: &Piece| {
            let text = reviewed(text, |line| place(file, piece, line));
            secret_at.extend(text.secret_at.iter().cloned());
            // Si no queda nada más que la clave, no hay nota que enseñar.
            (!text.text.trim().is_empty()).then_some(text)
        };
        let notes: Vec<Note> = notes
            .into_iter()
            .zip(&raw.notes)
            .filter_map(|(text, note)| {
                Some(Note {
                    text: keep(text, &note.file, &note.piece)?,
                    diary: note.diary,
                })
            })
            .collect();
        let about: Vec<Reviewed> = about
            .into_iter()
            .zip(&raw.about)
            .filter_map(|(text, piece)| keep(text, raw.about_file, piece))
            .collect();
        let mut skills = Vec::new();
        for (source, skipped) in raw.skills {
            if let Some(rejected) = oversized_skill(&source, skipped) {
                skills.push(rejected);
                continue;
            }
            let request = Request::CheckSkill {
                skill: source.clone(),
            };
            let checked = match self.ask(&request, LOST).await? {
                Reply::Skill { skill } => skill,
                _ => return Err(LOST.into()),
            };
            let mut skill = Skill::from_review(checked, source, skipped);
            let checked = &mut skill.checked;
            if !checked.refused.is_empty() {
                skills.push(skill);
                continue;
            }
            // Dos con el mismo nombre no pueden entrar las dos: la segunda lo cambia.
            if !checked.same {
                let taken = |name: &str| skills.iter().any(|s: &Skill| s.checked.name == name);
                let base: String = checked.name.chars().take(60).collect();
                let mut n = 2;
                while taken(&checked.name) {
                    checked.name = format!("{}-{n}", base.trim_end_matches('-'));
                    n += 1;
                }
            }
            skill.source.name.clone_from(&checked.name);
            private.skills.push(skill.source.clone());
            for (i, file) in skill.source.files.iter_mut().enumerate() {
                file.path = format!("Apoyo {}", i + 1);
            }
            skills.push(skill);
        }
        let request = Request::Earlier {
            origins: vec![raw.origin.clone()],
        };
        let Reply::Earlier { imports } = self.ask(&request, LOST).await? else {
            return Err(LOST.into());
        };
        let mut left = raw.left;
        let unsafe_name =
            |n: &CheckedText| !n.secrets.is_empty() || !n.doubts.is_empty() || n.blocked;
        let name = if oversized || unsafe_name(&original) || unsafe_name(&name) {
            push_left(
                &mut left,
                "Nombre del agente",
                "Podría contener una clave o instrucciones. Se propone un nombre neutro.",
            );
            "Mi agente".to_owned()
        } else if name.text.trim().is_empty() {
            "Mi agente".to_owned()
        } else {
            name.text.trim().to_owned()
        };
        Ok(Found {
            origin: raw.origin,
            protected: std::mem::take(&mut private.protected.notices),
            private,
            name,
            soul,
            instructions,
            secret_at,
            notes_warning,
            notes,
            about,
            skills,
            could: raw.could,
            left,
            earlier: imports,
            shared_skills: raw.shared_skills,
        })
    }
}

/// Traduce las líneas del texto enviado a las del fichero del que sale.
fn reviewed(checked: CheckedText, place: impl Fn(usize) -> String) -> Reviewed {
    let several = checked.text.lines().count() > 1;
    let mut doubts: Vec<String> = Vec::new();
    for d in &checked.doubts {
        let text = if several {
            format!("{}: {}", place(d.line), d.why)
        } else {
            d.why.clone()
        };
        if !doubts.contains(&text) {
            doubts.push(text);
        }
    }
    Reviewed {
        text: checked.text.trim().to_owned(),
        hidden: checked.hidden,
        warning: checked.warning,
        blocked: checked.blocked,
        secret_at: checked.secrets.iter().map(|line| place(*line)).collect(),
        doubt: doubts.join("; "),
    }
}

/// Si el daemon no puede revisar la habilidad, tampoco puede validar su nombre.
fn oversized_skill(source: &ImportedSkill, skipped: usize) -> Option<Skill> {
    (json_size(source) > REQUEST_BYTES).then(|| Skill {
        checked: CheckedSkill {
            refused: "ocupa demasiado".into(),
            ..CheckedSkill::default()
        },
        source: ImportedSkill::default(),
        skipped,
    })
}

fn json_size(value: &(impl Serialize + ?Sized)) -> usize {
    // Con las comillas y la coma de la lista.
    serde_json::to_string(value).map_or(usize::MAX / 4, |s| s.len() + 1)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
}

/// Dónde suelen estar. Solo se miran nombres de carpetas.
fn places(home: Option<&Path>, hermes: Option<PathBuf>) -> Vec<Place> {
    let mut paths = Vec::new();
    if let Some(home) = home {
        paths.push(("openclaw", home.join(".openclaw"), true));
        // El nombre de antes y las instalaciones con perfil, solo si están.
        let mut more: Vec<PathBuf> = std::fs::read_dir(home)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n == ".clawdbot" || n.starts_with(".openclaw-"))
            })
            .map(|e| e.path())
            .collect();
        more.sort();
        paths.extend(more.into_iter().take(6).map(|p| ("openclaw", p, false)));
    }
    if let Some(path) = hermes
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".hermes")))
    {
        paths.push(("hermes", path, true));
    }
    paths
        .into_iter()
        .map(|(kind, path, usual)| (kind, path.is_dir(), path, usual))
        .filter(|(_, found, _, usual)| *found || *usual)
        .enumerate()
        .map(|(index, (kind, found, path, _))| Place {
            id: index + 1,
            kind,
            found,
            path: path.display().to_string(),
        })
        .collect()
}

/// La lectura en marcha, para poder pararla. Solo hay una.
#[derive(Default)]
pub(crate) struct ReadingNow {
    current: Mutex<Arc<AtomicBool>>,
    places: Mutex<Vec<String>>,
    previews: Mutex<std::collections::HashMap<String, Private>>,
}

impl ReadingNow {
    /// Para la que hubiera y devuelve la señal de la nueva.
    fn next(&self) -> Arc<AtomicBool> {
        let mut now = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        now.store(true, Ordering::Release);
        self.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        *now = Arc::default();
        now.clone()
    }
}

async fn read(
    socket: &Path,
    typed: &str,
    home: Option<PathBuf>,
    cancel: Arc<AtomicBool>,
) -> Result<Folder, String> {
    let typed = typed.trim();
    let path = match (typed.strip_prefix('~'), &home) {
        (Some(""), Some(home)) => home.clone(),
        (Some(rest), Some(home)) if rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(typed),
    };
    if !path.is_absolute() {
        return Err("Escribe la ruta entera de la carpeta, por ejemplo ~/.openclaw.".into());
    }
    // Antes de abrir nada: sin omaBOT que lo revise, no se lee.
    let mut daemon = Daemon::open(socket).await?;
    let stop = cancel.clone();
    let reading = tokio::task::spawn_blocking(move || read_folder(&path, home.as_deref(), &stop))
        .await
        .map_err(|_| "No se ha podido leer la carpeta.")??;
    let mut agents = Vec::new();
    for raw in reading.agents {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        agents.push(daemon.review(raw).await?);
    }
    Ok(Folder {
        kind: reading.kind,
        agents,
        remarks: reading.remarks,
    })
}

async fn create(
    socket: &Path,
    agent: ImportedAgent,
    skills: Vec<ImportedSkill>,
) -> Result<Outcome, String> {
    if json_size(&agent) > REQUEST_BYTES {
        return Err("Es demasiado texto de una vez. Deja fuera algunas notas.".into());
    }
    let mut daemon = Daemon::open(socket).await?;
    let (import_id, bot_id, name, notes, about, mut warnings) =
        match daemon.ask(&Request::Create { agent }, UNSURE).await? {
            Reply::Created {
                import_id,
                bot_id,
                name,
                notes,
                about,
                warnings,
            } => (import_id, bot_id, name, notes, about, warnings),
            Reply::Doubtful { pieces } => return Ok(Outcome::Doubtful { pieces }),
            _ => return Err(UNSURE.into()),
        };
    let mut added = Vec::new();
    for (index, skill) in skills.into_iter().take(MAX_SKILLS).enumerate() {
        let request = Request::AddSkill {
            import_id: import_id.clone(),
            skill,
        };
        // El bot ya existe: lo que falle se cuenta, no se pierde el resto.
        match daemon.ask(&request, LOST).await {
            Ok(Reply::SkillAdded { name }) => added.push(name),
            Ok(_) => warnings.push(format!(
                "No se ha podido guardar la habilidad {}.",
                index + 1
            )),
            Err(e) => warnings.push(format!("Habilidad {}. {e}", index + 1)),
        }
    }
    Ok(Outcome::Created(Created {
        import_id,
        bot_id,
        name,
        notes,
        about,
        skills: added,
        warnings,
    }))
}

async fn undo(socket: &Path, import_id: String) -> Result<Undone, String> {
    let mut daemon = Daemon::open(socket).await?;
    let lost =
        "Se ha perdido la conexión con omaBOT a medias. Mira en el equipo si el bot sigue ahí.";
    match daemon.ask(&Request::Undo { import_id }, lost).await? {
        Reply::Undone { removed, kept } => Ok(Undone { removed, kept }),
        _ => Err(lost.into()),
    }
}

// ───────────────────────────── Órdenes de la pantalla ─────────────────────────────

/// Solo la ventana principal.
fn main_only(window: &tauri::WebviewWindow) -> Result<(), String> {
    (window.label() == crate::quick::MAIN)
        .then_some(())
        .ok_or_else(|| "Esto se hace desde la ventana principal.".into())
}

#[tauri::command]
pub(crate) fn agents_detect(
    window: tauri::WebviewWindow,
    now: tauri::State<'_, ReadingNow>,
) -> Result<Vec<Place>, String> {
    main_only(&window)?;
    let hermes = std::env::var_os("HERMES_HOME").map(PathBuf::from);
    let found = places(home().as_deref(), hermes);
    *now.places.lock().unwrap_or_else(PoisonError::into_inner) =
        found.iter().map(|p| p.path.clone()).collect();
    Ok(found)
}

#[tauri::command]
pub(crate) async fn agents_read(
    window: tauri::WebviewWindow,
    now: tauri::State<'_, ReadingNow>,
    path: String,
) -> Result<Folder, String> {
    main_only(&window)?;
    let cancel = now.next();
    let path = if let Some(id) = path.strip_prefix("place:") {
        let index = id
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .ok_or(LOST)?;
        now.places
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(index)
            .cloned()
            .ok_or(LOST)?
    } else {
        path
    };
    let mut folder = read(
        &omabot_proto::paths::socket_path(),
        &path,
        home(),
        cancel.clone(),
    )
    .await?;
    let mut previews = now.previews.lock().unwrap_or_else(PoisonError::into_inner);
    if cancel.load(Ordering::Acquire) {
        return Err(CANCELLED.into());
    }
    for agent in &mut folder.agents {
        previews.insert(agent.origin.clone(), std::mem::take(&mut agent.private));
    }
    Ok(folder)
}

/// Deja de leer. Lo leído se olvida: no se ha guardado.
#[tauri::command]
pub(crate) fn agents_cancel(
    window: tauri::WebviewWindow,
    now: tauri::State<'_, ReadingNow>,
) -> Result<(), String> {
    main_only(&window)?;
    now.next();
    Ok(())
}

#[tauri::command]
pub(crate) async fn agents_create(
    window: tauri::WebviewWindow,
    now: tauri::State<'_, ReadingNow>,
    mut agent: ImportedAgent,
    skills: Vec<ImportedSkill>,
    selected: Vec<usize>,
) -> Result<Outcome, String> {
    main_only(&window)?;
    let skills = {
        let previews = now.previews.lock().unwrap_or_else(PoisonError::into_inner);
        let private = previews.get(&agent.origin).ok_or(LOST)?;
        private.resolve(&mut agent, &selected, skills)?
    };
    let origin = agent.origin.clone();
    let result = create(&omabot_proto::paths::socket_path(), agent, skills).await?;
    if matches!(result, Outcome::Created(_)) {
        now.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&origin);
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn agents_undo(
    window: tauri::WebviewWindow,
    import_id: String,
) -> Result<Undone, String> {
    main_only(&window)?;
    undo(&omabot_proto::paths::socket_path(), import_id).await
}

#[cfg(test)]
mod tests;
