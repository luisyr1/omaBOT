//! Biblioteca de skills `SKILL.md` (#190).
//!
//! ```text
//! <datos>/skills/<nombre>/SKILL.md        biblioteca de omaBOT (la persona la gestiona)
//! ~/.agents/skills/<nombre>/SKILL.md      carpetas extra, solo lectura (OMABOT_SKILLS_DIRS)
//! <datos>/run/skills/<turno>/.claude/skills/<nombre>/   copia saneada para Claude Code
//! ```
//!
//! - El nombre de una skill es el de su carpeta (minúsculas, cifras y guiones). Si dos
//!   carpetas tienen el mismo nombre, gana la biblioteca y luego el orden de las carpetas.
//! - `SKILL.md` empieza por un frontmatter YAML; aquí solo se leen los campos de primer nivel
//!   que hacen falta (`name`, `description`, `when_to_use`, `license`) y se ignora el resto
//!   (los `metadata` de Hermes, por ejemplo). Sin `description`, la skill no vale.
//! - Las skills son **datos**: tamaños acotados ([`MAX_SKILL_FILE_BYTES`],
//!   [`MAX_SKILL_DIR_BYTES`], [`MAX_SKILL_FILES`]), sin enlaces simbólicos y sin permisos de
//!   ejecución al importarlas o copiarlas. Nada de lo que traen se ejecuta solo: un script de
//!   apoyo solo corre si el bot lo lanza con su shell, con sus reglas de permisos y el suelo
//!   de seguridad (#58) como cualquier otra orden. A Claude Code se le pasa una copia con el
//!   frontmatter reducido a `name` y `description` (sin `allowed-tools`, `hooks` ni nada que
//!   dé permisos) y con `disableSkillShellExecution`.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use omabot_proto::{
    MAX_SKILL_DEPTH, MAX_SKILL_DESCRIPTION_CHARS, MAX_SKILL_DIR_BYTES, MAX_SKILL_FILE_BYTES,
    MAX_SKILL_FILES, SKILL_FILE, SKILL_INDEX_DESCRIPTION_CHARS, SkillDetail, SkillInfo,
    SkillSource, skill_name_error, valid_skill_name,
};
use rustix::fd::OwnedFd;
use rustix::fs::{Dir, FileType, Mode, OFlags, RenameFlags, mkdirat, renameat_with};

/// Variable con carpetas extra de skills, de solo lectura, separadas por `:`. Sin ella,
/// `~/.agents/skills` (la carpeta común de los agentes, si existe); vacía, ninguna.
pub const ENV_SKILLS_DIRS: &str = "OMABOT_SKILLS_DIRS";

/// Skills que se pueden forzar a la vez con `@nombre` en un mensaje.
pub const MAX_FORCED_SKILLS: usize = 3;

/// Tamaño máximo de un fichero de apoyo que se lee con `skill_read`.
pub const MAX_SKILL_READ_FILE_BYTES: usize = 64 * 1024;

/// Carpetas extra según el entorno (ver [`ENV_SKILLS_DIRS`]).
pub fn extra_dirs_from_env() -> Vec<PathBuf> {
    match std::env::var_os(ENV_SKILLS_DIRS) {
        Some(v) => std::env::split_paths(&v)
            .filter(|p| !p.as_os_str().is_empty())
            .collect(),
        None => dirs::home_dir()
            .map(|h| vec![h.join(".agents").join("skills")])
            .unwrap_or_default(),
    }
}

// ───────────────────────────── SKILL.md ─────────────────────────────

/// Lo que se lee de un `SKILL.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillMd {
    pub name: Option<String>,
    pub description: Option<String>,
    pub when_to_use: Option<String>,
    pub license: Option<String>,
    /// Lo que va tras el frontmatter.
    pub body: String,
}

/// Lee un `SKILL.md`: frontmatter YAML entre dos `---` al principio y el cuerpo. Solo
/// entiende escalares de primer nivel (planos, entre comillas y bloques `|` o `>`); lo
/// anidado (mapas y listas) se salta.
pub fn parse_skill_md(text: &str) -> Result<SkillMd, String> {
    let (front, body) = split_frontmatter(text, "SKILL.md")?;
    let mut md = SkillMd {
        body: body.trim_matches('\n').to_owned(),
        ..Default::default()
    };
    let mut i = 0;
    while i < front.len() {
        let line = front[i];
        i += 1;
        if line.trim().is_empty()
            || line.trim_start().starts_with('#')
            || line.starts_with([' ', '\t'])
        {
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let raw = raw.trim();
        // Líneas de continuación: las sangradas (o en blanco) que siguen.
        let mut cont: Vec<&str> = Vec::new();
        while i < front.len() && (front[i].starts_with([' ', '\t']) || front[i].trim().is_empty()) {
            cont.push(front[i]);
            i += 1;
        }
        let value = scalar(raw, &cont);
        let slot = match key {
            "name" => &mut md.name,
            "description" => &mut md.description,
            "when_to_use" => &mut md.when_to_use,
            "license" => &mut md.license,
            _ => continue,
        };
        *slot = value.filter(|v| !v.trim().is_empty());
    }
    Ok(md)
}

pub(crate) fn split_frontmatter<'a>(
    text: &'a str,
    label: &str,
) -> Result<(Vec<&'a str>, String), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Err(format!(
            "{label} tiene que empezar por un frontmatter (---)"
        ));
    }
    let mut front: Vec<&str> = Vec::new();
    let mut closed = false;
    for l in lines.by_ref() {
        if matches!(l.trim_end(), "---" | "...") {
            closed = true;
            break;
        }
        front.push(l);
    }
    if !closed {
        return Err(format!("el frontmatter de {label} no se cierra (---)"));
    }
    let body = lines.collect::<Vec<_>>().join("\n");
    Ok((front, body))
}

/// Valor de un escalar YAML de primer nivel con sus líneas de continuación. `None` si es un
/// mapa o una lista.
pub(crate) fn scalar(raw: &str, cont: &[&str]) -> Option<String> {
    let block = |folded: bool| {
        let indent = cont
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        let lines: Vec<&str> = cont
            .iter()
            .map(|l| if l.len() >= indent { &l[indent..] } else { "" })
            .collect();
        let text = if folded {
            let mut out = String::new();
            for l in &lines {
                if l.trim().is_empty() {
                    out.push('\n');
                } else {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push(' ');
                    }
                    out.push_str(l.trim_end());
                }
            }
            out
        } else {
            lines.join("\n")
        };
        text.trim().to_owned()
    };
    match raw.chars().next() {
        None if cont.iter().any(|l| {
            let t = l.trim_start();
            t.starts_with("- ") || t == "-" || t.contains(": ") || t.ends_with(':')
        }) =>
        {
            None
        }
        None => Some(block(true)),
        Some('|') => Some(block(false)),
        Some('>') => Some(block(true)),
        Some('"') => {
            let joined = std::iter::once(raw)
                .chain(cont.iter().map(|l| l.trim()))
                .collect::<Vec<_>>()
                .join(" ");
            Some(double_quoted(&joined))
        }
        Some('\'') => {
            let joined = std::iter::once(raw)
                .chain(cont.iter().map(|l| l.trim()))
                .collect::<Vec<_>>()
                .join(" ");
            let mut out = String::new();
            let mut chars = joined.trim().chars().skip(1).peekable();
            while let Some(c) = chars.next() {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        out.push('\'');
                        continue;
                    }
                    break;
                }
                out.push(c);
            }
            Some(out)
        }
        Some('[') | Some('{') => None,
        Some(_) => {
            let first = match raw.find(" #") {
                Some(i) => &raw[..i],
                None => raw,
            };
            let mut v = first.trim().to_owned();
            for l in cont.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
                v.push(' ');
                v.push_str(l);
            }
            Some(v)
        }
    }
}

fn double_quoted(s: &str) -> String {
    let s = s.trim();
    let inner = s.strip_prefix('"').unwrap_or(s);
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// Cadena YAML entre comillas dobles, en una línea.
fn yaml_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `SKILL.md` con solo `name` y `description` en el frontmatter.
pub fn render_skill_md(name: &str, description: &str, body: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: {}\n---\n\n{}\n",
        yaml_quote(description.trim()),
        body.trim_matches('\n')
    )
}

/// Descripción de un `SKILL.md`, con `when_to_use` detrás si lo hay.
pub(crate) fn full_description(md: &SkillMd) -> Option<String> {
    let d = md.description.as_deref()?.trim();
    Some(match md.when_to_use.as_deref().map(str::trim) {
        Some(w) if !w.is_empty() => format!("{d} {w}"),
        _ => d.to_owned(),
    })
}

/// Recorta a `max` caracteres con «…».
pub fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Comprueba el nombre, la descripción y el cuerpo de una skill nueva.
pub fn validate_new(name: &str, description: &str, body: &str) -> Result<(), String> {
    if !valid_skill_name(name) {
        return Err(skill_name_error(name));
    }
    let d = description.trim();
    if d.is_empty() {
        return Err("la skill necesita una descripción: qué hace y cuándo usarla".into());
    }
    if d.chars().count() > MAX_SKILL_DESCRIPTION_CHARS {
        return Err(format!(
            "la descripción tiene más de {MAX_SKILL_DESCRIPTION_CHARS} caracteres"
        ));
    }
    if body.trim().is_empty() {
        return Err("la skill necesita un cuerpo: los pasos del procedimiento".into());
    }
    if render_skill_md(name, d, body).len() > MAX_SKILL_FILE_BYTES {
        return Err(format!(
            "SKILL.md pasaría de {} KiB",
            MAX_SKILL_FILE_BYTES / 1024
        ));
    }
    Ok(())
}

// ───────────────────────────── Biblioteca ─────────────────────────────

pub(crate) struct SkillSnapshot {
    pub description: String,
    pub body: String,
    pub sha256: String,
    pub source: SkillSource,
}

/// Una carpeta con `SKILL.md`, recorrida y comprobada.
struct Scanned {
    info: SkillInfo,
    md: SkillMd,
    dir: PathBuf,
    text: String,
    root: rustix::fd::OwnedFd,
}

struct RetiredSkill {
    retired_name: String,
    moved_by_this_attempt: bool,
}

fn ensure_real_directory(path: &Path, metadata: &fs::Metadata) -> Result<(), String> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "{} debe ser una carpeta real, no un enlace simbólico",
            path.display()
        ));
    }
    Ok(())
}

fn find_retired_skill(
    root: &OwnedFd,
    root_path: &Path,
    name: &str,
) -> Result<Option<(String, PathBuf)>, String> {
    let prefix = format!("{name}-");
    let mut found = Vec::new();
    // `root` solo ancla la ruta (`O_PATH`): para listarla hay que abrirla en lectura.
    let listing = rustix::fs::openat(
        root,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .and_then(Dir::new)
    .map_err(|error| format!("no se pudo leer .retiradas: {error}"))?;
    for entry in listing {
        let entry = entry.map_err(|error| format!("no se pudo leer .retiradas: {error}"))?;
        let Ok(candidate) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(mark) = candidate.strip_prefix(&prefix) else {
            continue;
        };
        if uuid::Uuid::parse_str(mark).is_err() {
            continue;
        }
        let opened = crate::anchored::open_below(
            root,
            Path::new(&candidate),
            crate::anchored::DIR,
            Mode::empty(),
        )
        .map_err(|error| format!("no se pudo revisar una skill apartada: {error}"))?;
        if FileType::from_raw_mode(
            rustix::fs::fstat(&opened)
                .map_err(|error| error.to_string())?
                .st_mode,
        ) != FileType::Directory
        {
            return Err("la skill apartada no es una carpeta real".into());
        }
        found.push((candidate.clone(), root_path.join(candidate)));
    }
    found.sort();
    Ok(found.into_iter().next())
}

fn restore_retired(root_path: &Path, retired_name: &str, name: &str) -> Result<(), String> {
    let root = crate::anchored::open_dir_no_symlinks(root_path)
        .map_err(|error| format!("no se pudo abrir la biblioteca para restaurar: {error}"))?;
    let retired = crate::anchored::open_below(
        &root,
        Path::new(".retiradas"),
        crate::anchored::DIR,
        Mode::empty(),
    )
    .map_err(|error| format!("no se pudo abrir .retiradas para restaurar: {error}"))?;
    renameat_with(&retired, retired_name, &root, name, RenameFlags::NOREPLACE)
        .map_err(|error| error.to_string())
}

/// Biblioteca de skills: la carpeta propia y las extra, de solo lectura.
#[derive(Debug, Clone)]
pub struct SkillLibrary {
    root: PathBuf,
    extra: Vec<PathBuf>,
}

impl SkillLibrary {
    pub fn new(root: PathBuf, extra: Vec<PathBuf>) -> Self {
        Self { root, extra }
    }

    fn sources(&self) -> impl Iterator<Item = (&Path, SkillSource)> {
        std::iter::once((self.root.as_path(), SkillSource::Library)).chain(
            self.extra
                .iter()
                .filter(|p| **p != self.root)
                .map(|p| (p.as_path(), SkillSource::External)),
        )
    }

    /// Todas las skills válidas, por nombre. Las que no valen se apuntan en el log y no salen.
    pub fn list(&self) -> Vec<SkillInfo> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (dir, source) in self.sources() {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n != ".retiradas" && valid_skill_name(n))
                .collect();
            names.sort();
            for name in names {
                if seen.contains(&name) {
                    continue;
                }
                match scan(dir, &name, source) {
                    Ok(Some(s)) => {
                        seen.insert(name);
                        out.push(s.info);
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!(skill = %name, "skill no válida: {e}"),
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Busca una skill por nombre (la primera fuente que la tenga).
    fn find(&self, name: &str) -> Result<Scanned, String> {
        if !valid_skill_name(name) {
            return Err(skill_name_error(name));
        }
        for (dir, source) in self.sources() {
            match scan(dir, name, source) {
                Ok(Some(s)) => return Ok(s),
                Ok(None) => {}
                Err(e) => return Err(format!("la skill «{name}» no es válida: {e}")),
            }
        }
        Err(format!("no hay ninguna skill «{name}» en la biblioteca"))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.find(name).is_ok()
    }

    /// Una skill con su cuerpo.
    pub fn get(&self, name: &str) -> Result<SkillDetail, String> {
        let s = self.find(name)?;
        Ok(SkillDetail {
            info: s.info,
            body: s.md.body,
            file: None,
            file_content: None,
        })
    }

    /// Compara los apoyos desde el mismo descriptor que SKILL.md. El límite de cada
    /// lectura es el tamaño ya validado del texto que se pretende importar.
    pub(crate) fn matches_import(
        &self,
        name: &str,
        description: &str,
        body: &str,
        license: Option<&str>,
        files: &[(String, String)],
    ) -> bool {
        let Ok(old) = self.find(name) else {
            return false;
        };
        old.info.description == description
            && old.md.body.trim() == body.trim()
            && old.info.license.as_deref() == license
            && old.info.files.len() == files.len()
            && files.iter().all(|(path, text)| {
                old.info.files.contains(path)
                    && crate::hub::library::open_regular_below(&old.root, Path::new(path))
                        .is_ok_and(|file| read_text(file, path, text.len()).as_ref() == Ok(text))
            })
    }

    /// Vista y huella de la misma lectura de SKILL.md, para revisar una sustitución.
    pub(crate) fn snapshot(&self, name: &str) -> Result<SkillSnapshot, String> {
        use sha2::{Digest, Sha256};
        let skill = self.find(name)?;
        let description = full_description(&skill.md).ok_or("falta la descripción de la skill")?;
        Ok(SkillSnapshot {
            description,
            body: skill.md.body,
            sha256: format!("{:x}", Sha256::digest(skill.text.as_bytes())),
            source: skill.info.source,
        })
    }

    /// Un fichero de apoyo de una skill (texto, [`MAX_SKILL_READ_FILE_BYTES`] como mucho).
    pub fn read_file(&self, name: &str, rel: &str) -> Result<String, String> {
        self.preview_file(name, rel)?
            .file_content
            .ok_or_else(|| "no se pudo leer el fichero de apoyo".into())
    }

    pub(crate) fn preview_file(&self, name: &str, rel: &str) -> Result<SkillDetail, String> {
        let s = self.find(name)?;
        if !s.info.files.iter().any(|f| f == rel) {
            return Err(format!(
                "la skill «{name}» no tiene el fichero «{rel}»{}",
                if s.info.files.is_empty() {
                    String::new()
                } else {
                    format!(" (tiene: {})", s.info.files.join(", "))
                }
            ));
        }
        let relative = Path::new(rel);
        if relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(format!("«{rel}» no es una ruta relativa válida"));
        }
        let file = crate::hub::library::open_regular_below(&s.root, relative)
            .map_err(|(_, message)| message)?;
        let content = read_text(file, rel, MAX_SKILL_READ_FILE_BYTES)?;
        Ok(SkillDetail {
            info: s.info,
            body: s.md.body,
            file: Some(rel.to_owned()),
            file_content: Some(content),
        })
    }

    /// Crea (o sustituye, con `overwrite`) una skill de la biblioteca. Al sustituirla se
    /// conservan sus ficheros de apoyo.
    pub fn create(
        &self,
        name: &str,
        description: &str,
        body: &str,
        overwrite: bool,
    ) -> Result<SkillDetail, String> {
        validate_new(name, description, body)?;
        let dir = self.root.join(name);
        if dir.exists() && !overwrite {
            return Err(format!("ya hay una skill «{name}» en la biblioteca"));
        }
        if !overwrite && let Ok(s) = self.find(name) {
            // Una de solo lectura con el mismo nombre quedaría tapada sin avisar.
            return Err(format!(
                "ya hay una skill «{name}» en {}: elige otro nombre",
                s.info.path
            ));
        }
        if overwrite {
            fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear la skill: {e}"))?;
        } else {
            // Si otro cliente la crea entre la consulta y la escritura, esta copia no la pisa.
            fs::create_dir_all(&self.root)
                .map_err(|e| format!("no se pudo crear la biblioteca: {e}"))?;
            fs::create_dir(&dir).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    format!("ya hay una skill «{name}» en la biblioteca")
                } else {
                    format!("no se pudo crear la skill: {e}")
                }
            })?;
        }
        if let Err(e) = write_atomic(
            &dir.join(SKILL_FILE),
            render_skill_md(name, description.trim(), body).as_bytes(),
        ) {
            if !overwrite {
                // Solo quita una carpeta vacía que acabamos de crear.
                let _ = fs::remove_dir(&dir);
            }
            return Err(format!("no se pudo guardar SKILL.md: {e}"));
        }
        self.get(name)
    }

    /// Guarda una skill nueva con sus ficheros de apoyo, todo de texto y ya revisado (#1604).
    /// Nunca sustituye: el cambio de nombre final falla si ya hay algo.
    pub(crate) fn create_with_files(
        &self,
        name: &str,
        description: &str,
        body: &str,
        license: Option<&str>,
        files: &[(String, String)],
    ) -> Result<SkillDetail, String> {
        validate_new(name, description, body)?;
        fs::create_dir_all(&self.root)
            .map_err(|e| format!("no se pudo crear la biblioteca: {e}"))?;
        let temp = format!(".import-{}", uuid::Uuid::now_v7());
        let tmp = self.root.join(&temp);
        let mut text = render_skill_md(name, description, body);
        if let Some(license) = license {
            let line = format!("license: {}\n---\n\n", yaml_quote(license));
            text = text.replacen("---\n\n", &line, 1);
        }
        let written = (|| -> io::Result<()> {
            fs::create_dir(&tmp)?;
            fs::write(tmp.join(SKILL_FILE), text)?;
            for (rel, content) in files {
                if !safe_relative(rel) {
                    return Err(io::Error::other("ruta no válida"));
                }
                let to = tmp.join(rel);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&to)?
                    .write_all(content.as_bytes())?;
            }
            let root = crate::anchored::open_dir_following(&self.root)?;
            renameat_with(&root, temp.as_str(), &root, name, RenameFlags::NOREPLACE)?;
            Ok(())
        })();
        if let Err(e) = written {
            let _ = fs::remove_dir_all(&tmp);
            return Err(format!("no se pudo guardar la skill: {e}"));
        }
        self.get(name)
    }

    /// Copia a la biblioteca la skill de `src` (su carpeta o su `SKILL.md`), con sus ficheros
    /// de apoyo, sin enlaces simbólicos, sin carpetas ocultas y sin permisos de ejecución.
    pub fn import(
        &self,
        src: &Path,
        name: Option<&str>,
        overwrite: bool,
        check_target: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<SkillDetail, String> {
        let src = if src.file_name().is_some_and(|f| f == SKILL_FILE) {
            src.parent().unwrap_or(src).to_path_buf()
        } else {
            src.to_path_buf()
        };
        let meta = fs::symlink_metadata(&src)
            .map_err(|e| format!("no se puede leer {}: {e}", src.display()))?;
        if !meta.is_dir() {
            return Err(format!(
                "{} no es una carpeta con {SKILL_FILE}",
                src.display()
            ));
        }
        let files = walk(&src)?;
        if !files.iter().any(|f| f == Path::new(SKILL_FILE)) {
            return Err(format!("{} no tiene {SKILL_FILE}", src.display()));
        }
        let text = read_capped(&src.join(SKILL_FILE))?;
        let md = parse_skill_md(&text)?;
        if full_description(&md).is_none() {
            return Err(format!("{SKILL_FILE} no tiene description"));
        }
        let dir_name = src.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let target = match name {
            Some(n) => n.to_owned(),
            None if valid_skill_name(dir_name) => dir_name.to_owned(),
            None => md
                .name
                .clone()
                .filter(|n| valid_skill_name(n))
                .ok_or_else(|| skill_name_error(dir_name))?,
        };
        if !valid_skill_name(&target) {
            return Err(skill_name_error(&target));
        }
        check_target(&target)?;
        let dest = self.root.join(&target);
        if dest.exists() && !overwrite {
            return Err(format!("ya hay una skill «{target}» en la biblioteca"));
        }
        if let (Ok(a), Ok(b)) = (src.canonicalize(), dest.canonicalize())
            && a == b
        {
            return Err("esa skill ya está en la biblioteca".into());
        }
        fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        let tmp = self.root.join(format!(".import-{}", uuid::Uuid::now_v7()));
        let copied = (|| -> io::Result<()> {
            for rel in &files {
                let to = tmp.join(rel);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                copy_plain(&src.join(rel), &to)?;
            }
            Ok(())
        })();
        if let Err(e) = copied {
            let _ = fs::remove_dir_all(&tmp);
            return Err(format!("no se pudo copiar la skill: {e}"));
        }
        let old = self.root.join(format!(".old-{}", uuid::Uuid::now_v7()));
        if dest.exists() {
            fs::rename(&dest, &old).map_err(|e| e.to_string())?;
        }
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::rename(&old, &dest);
            let _ = fs::remove_dir_all(&tmp);
            return Err(format!("no se pudo guardar la skill: {e}"));
        }
        let _ = fs::remove_dir_all(&old);
        self.get(&target)
    }

    /// Borra una skill de la biblioteca propia (las de solo lectura no se tocan).
    pub fn delete(&self, name: &str) -> Result<(), String> {
        let s = self.find(name)?;
        if s.info.source != SkillSource::Library {
            return Err(format!(
                "«{name}» está en {}, que es de solo lectura: bórrala allí",
                s.info.path
            ));
        }
        fs::remove_dir_all(&s.dir).map_err(|e| format!("no se pudo borrar la skill: {e}"))
    }

    /// Una carpeta con este nombre ya apartada se puede anotar tras una interrupción del daemon.
    pub(crate) fn has_retired_skill(&self, name: &str) -> Result<bool, String> {
        if !valid_skill_name(name) {
            return Ok(false);
        }
        let retired_root = self.root.join(".retiradas");
        let metadata = match fs::symlink_metadata(&retired_root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("no se pudo revisar .retiradas: {error}")),
        };
        ensure_real_directory(&retired_root, &metadata)?;
        let root = crate::anchored::open_dir_no_symlinks(&self.root)
            .map_err(|error| format!("no se pudo abrir la biblioteca: {error}"))?;
        let retired = crate::anchored::open_below(
            &root,
            Path::new(".retiradas"),
            crate::anchored::DIR,
            Mode::empty(),
        )
        .map_err(|error| format!("no se pudo abrir .retiradas: {error}"))?;
        find_retired_skill(&retired, &retired_root, name).map(|path| path.is_some())
    }

    /// Aparta la skill con un único rename y anota solo después de moverla.
    pub(crate) fn remove_with_record<T>(
        &self,
        name: &str,
        record: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let retirement = self.move_to_retired(name)?;
        match record() {
            Ok(audit) => Ok(audit),
            Err(reason) if !retirement.moved_by_this_attempt => Err(reason),
            Err(reason) => match restore_retired(&self.root, &retirement.retired_name, name) {
                Ok(()) => Err(reason),
                Err(restore_error) => Err(format!(
                    "{reason}; no se pudo devolver la skill a la biblioteca: {restore_error}"
                )),
            },
        }
    }

    fn move_to_retired(&self, name: &str) -> Result<RetiredSkill, String> {
        self.move_to_retired_with_hook(name, || {})
    }

    fn move_to_retired_with_hook(
        &self,
        name: &str,
        before_rename: impl FnOnce(),
    ) -> Result<RetiredSkill, String> {
        if !valid_skill_name(name) {
            return Err(skill_name_error(name));
        }
        let original = self.root.join(name);
        let retired_root = self.root.join(".retiradas");
        let skill_metadata = fs::symlink_metadata(&original);
        let retired_metadata = fs::symlink_metadata(&retired_root);

        if let Ok(metadata) = &skill_metadata {
            ensure_real_directory(&original, metadata)?;
        }
        let retired_exists = match &retired_metadata {
            Ok(metadata) => {
                ensure_real_directory(&retired_root, metadata)?;
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(format!("no se pudo revisar .retiradas: {error}")),
        };

        match skill_metadata {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if retired_exists {
                    let root = crate::anchored::open_dir_no_symlinks(&self.root)
                        .map_err(|error| format!("no se pudo abrir la biblioteca: {error}"))?;
                    let retired = crate::anchored::open_below(
                        &root,
                        Path::new(".retiradas"),
                        crate::anchored::DIR,
                        Mode::empty(),
                    )
                    .map_err(|error| format!("no se pudo abrir .retiradas: {error}"))?;
                    if let Some((retired_name, _path)) =
                        find_retired_skill(&retired, &retired_root, name)?
                    {
                        return Ok(RetiredSkill {
                            retired_name,
                            moved_by_this_attempt: false,
                        });
                    }
                }
                Err(format!("no hay ninguna skill «{name}» en la biblioteca"))
            }
            Err(error) => Err(format!("no se pudo revisar la skill «{name}»: {error}")),
            Ok(_) => {
                let root = crate::anchored::open_dir_no_symlinks(&self.root)
                    .map_err(|error| format!("no se pudo abrir la biblioteca: {error}"))?;
                if !retired_exists {
                    match mkdirat(&root, ".retiradas", Mode::from_bits_truncate(0o700)) {
                        Ok(()) => {}
                        Err(rustix::io::Errno::EXIST) => {}
                        Err(error) => return Err(format!("no se pudo crear .retiradas: {error}")),
                    }
                }
                let retired = crate::anchored::open_below(
                    &root,
                    Path::new(".retiradas"),
                    crate::anchored::DIR,
                    Mode::empty(),
                )
                .map_err(|error| format!(".retiradas debe ser una carpeta real: {error}"))?;
                // Reabre el origen sin seguir enlaces después de la comprobación inicial.
                crate::anchored::open_below(
                    &root,
                    Path::new(name),
                    crate::anchored::DIR,
                    Mode::empty(),
                )
                .map_err(|error| format!("la skill cambió antes de apartarla: {error}"))?;
                before_rename();
                let current_retired = crate::anchored::open_below(
                    &root,
                    Path::new(".retiradas"),
                    crate::anchored::DIR,
                    Mode::empty(),
                )
                .map_err(|error| format!(".retiradas cambió antes de apartar la skill: {error}"))?;
                let pinned_stat = rustix::fs::fstat(&retired).map_err(|error| error.to_string())?;
                let current_stat =
                    rustix::fs::fstat(&current_retired).map_err(|error| error.to_string())?;
                if (pinned_stat.st_dev, pinned_stat.st_ino)
                    != (current_stat.st_dev, current_stat.st_ino)
                {
                    return Err(".retiradas cambió antes de apartar la skill".into());
                }
                let retired_name = format!("{name}-{}", uuid::Uuid::now_v7());
                renameat_with(
                    &root,
                    name,
                    &retired,
                    retired_name.as_str(),
                    RenameFlags::NOREPLACE,
                )
                .map_err(|error| format!("no se pudo apartar la skill: {error}"))?;
                Ok(RetiredSkill {
                    retired_name,
                    moved_by_this_attempt: true,
                })
            }
        }
    }

    /// Copia saneada de las skills `names` en `<dest>/.claude/skills/<nombre>/`, para Claude
    /// Code: el frontmatter se queda en `name` y `description` (fuera `allowed-tools`, `hooks`
    /// y demás) y los ficheros de apoyo van sin permisos de ejecución. Devuelve las copiadas.
    pub fn materialize(&self, names: &[String], dest: &Path) -> io::Result<Vec<String>> {
        let base = dest.join(".claude").join("skills");
        let mut done = Vec::new();
        for name in names {
            let Ok(s) = self.find(name) else {
                continue;
            };
            let dir = base.join(name);
            fs::create_dir_all(&dir)?;
            for rel in &s.info.files {
                let to = dir.join(rel);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                copy_plain(&s.dir.join(rel), &to)?;
            }
            let md = render_skill_md(name, &s.info.description, &s.md.body);
            fs::write(dir.join(SKILL_FILE), md)?;
            done.push(name.clone());
        }
        Ok(done)
    }
}

/// Lee una skill de `dir`. `Ok(None)` si no hay carpeta o no tiene `SKILL.md`.
fn scan(source_dir: &Path, name: &str, source: SkillSource) -> Result<Option<Scanned>, String> {
    let dir = source_dir.join(name);
    let (root, text, files, bytes) = {
        use crate::hub::library::{open_regular_below, open_root, resolve_below};
        use omabot_proto::ErrorCode::NotFound;
        use rustix::io::Errno;
        let opened = if source == SkillSource::External {
            // Solo la raíz configurada por la persona puede ser un enlace a dotfiles.
            let target = match source_dir.canonicalize() {
                Ok(target) => target,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err("no se pudo resolver la raíz externa de skills".into()),
            };
            open_root(&target).and_then(|root| {
                resolve_below(&root, Path::new(name), crate::anchored::DIR).map_err(|error| {
                    let code = if error == Errno::NOENT {
                        NotFound
                    } else {
                        omabot_proto::ErrorCode::Forbidden
                    };
                    (
                        code,
                        "no se pudo abrir la skill bajo la raíz externa".into(),
                    )
                })
            })
        } else {
            open_root(&dir)
        };
        let root = match opened {
            Ok(root) => root,
            Err((NotFound, _)) => return Ok(None),
            Err(_) => {
                return Err("no se pudo abrir la carpeta de la skill sin seguir enlaces".into());
            }
        };
        let body = match open_regular_below(&root, Path::new(SKILL_FILE)) {
            Ok(body) => body,
            Err((NotFound, _)) => return Ok(None),
            Err(_) => return Err("no se pudo abrir SKILL.md sin seguir enlaces".into()),
        };
        let text = read_text(body, SKILL_FILE, MAX_SKILL_FILE_BYTES)?;
        let (files, bytes) = walk_open(&root)?;
        (root, text, files, bytes)
    };
    let md = parse_skill_md(&text)?;
    let description = full_description(&md).ok_or("SKILL.md no tiene description")?;
    Ok(Some(Scanned {
        info: SkillInfo {
            name: name.to_owned(),
            description: clip_chars(&description, MAX_SKILL_DESCRIPTION_CHARS),
            source,
            path: dir.display().to_string(),
            files: files
                .iter()
                .filter(|f| *f != Path::new(SKILL_FILE))
                .map(|f| f.to_string_lossy().into_owned())
                .collect(),
            bytes,
            license: md.license.clone(),
            active: false,
        },
        md,
        dir,
        text,
        root,
    }))
}

fn read_capped(path: &Path) -> Result<String, String> {
    use crate::hub::library::{open_regular_below, open_root};
    let parent = path.parent().ok_or("falta la carpeta de SKILL.md")?;
    let root = open_root(parent).map_err(|(_, message)| message)?;
    let file = open_regular_below(&root, Path::new(SKILL_FILE)).map_err(|(_, message)| message)?;
    read_text(file, SKILL_FILE, MAX_SKILL_FILE_BYTES)
}

fn read_text(file: fs::File, label: &str, limit: usize) -> Result<String, String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    let too_large = || {
        format!(
            "«{label}» no se puede leer: solo ficheros de texto de hasta {} KiB",
            limit / 1024
        )
    };
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    String::from_utf8(bytes).map_err(|_| format!("«{label}» no es texto (UTF-8)"))
}

fn walk_open(root: &rustix::fd::OwnedFd) -> Result<(Vec<PathBuf>, u64), String> {
    use crate::anchored::PATH;
    use crate::hub::library::resolve_below;
    use rustix::fs::{Dir, FileType, OFlags, fstat};
    use rustix::io::Errno;

    let mut pending = vec![(PathBuf::new(), 0)];
    let mut files = Vec::new();
    let mut bytes = 0u64;
    while let Some((dir, depth)) = pending.pop() {
        let at = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir.as_path()
        };
        let entries = resolve_below(root, at, OFlags::RDONLY | OFlags::DIRECTORY)
            .and_then(Dir::new)
            .map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let path = dir.join(name);
            let fd = match resolve_below(root, &path, PATH) {
                Ok(fd) => fd,
                // EOPNOTSUPP: en macOS, una entrada que no es fichero ni carpeta.
                Err(Errno::LOOP | Errno::XDEV | Errno::NOENT | Errno::OPNOTSUPP) => continue,
                Err(e) => return Err(e.to_string()),
            };
            let stat = fstat(&fd).map_err(|e| e.to_string())?;
            match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => {
                    if depth + 1 >= MAX_SKILL_DEPTH {
                        return Err(format!(
                            "la skill tiene carpetas a más de {MAX_SKILL_DEPTH} niveles"
                        ));
                    }
                    pending.push((path, depth + 1));
                }
                FileType::RegularFile if stat.st_nlink == 1 => {
                    bytes = bytes.saturating_add(stat.st_size.max(0) as u64);
                    files.push(path);
                    if files.len() > MAX_SKILL_FILES {
                        return Err(format!("la skill tiene más de {MAX_SKILL_FILES} ficheros"));
                    }
                    if bytes > MAX_SKILL_DIR_BYTES {
                        return Err(format!(
                            "la skill pasa de {} KiB",
                            MAX_SKILL_DIR_BYTES / 1024
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    files.sort();
    Ok((files, bytes))
}

/// Ficheros de una skill (rutas relativas, ordenadas): sin enlaces simbólicos ni carpetas o
/// ficheros ocultos, y dentro de los límites de tamaño, número y profundidad.
fn walk(root: &Path) -> Result<Vec<PathBuf>, String> {
    fn go(
        root: &Path,
        rel: &Path,
        depth: usize,
        out: &mut Vec<PathBuf>,
        bytes: &mut u64,
    ) -> Result<(), String> {
        let dir = root.join(rel);
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("no se puede leer {}: {e}", dir.display()))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let Some(name) = e.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            let child = rel.join(&name);
            if t.is_dir() {
                if depth + 1 >= MAX_SKILL_DEPTH {
                    return Err(format!(
                        "la skill tiene carpetas a más de {MAX_SKILL_DEPTH} niveles"
                    ));
                }
                go(root, &child, depth + 1, out, bytes)?;
            } else if t.is_file() {
                *bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(child);
                if out.len() > MAX_SKILL_FILES {
                    return Err(format!("la skill tiene más de {MAX_SKILL_FILES} ficheros"));
                }
                if *bytes > MAX_SKILL_DIR_BYTES {
                    return Err(format!(
                        "la skill pasa de {} KiB",
                        MAX_SKILL_DIR_BYTES / 1024
                    ));
                }
            }
            // Enlaces simbólicos y demás: fuera.
        }
        Ok(())
    }
    let mut out = Vec::new();
    let mut bytes = 0;
    go(root, Path::new(""), 0, &mut out, &mut bytes)?;
    Ok(out)
}

/// Copia un fichero normal sin sus permisos (queda `rw-r--r--`: nada ejecutable).
fn copy_plain(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if !meta.is_file() {
        return Err(io::Error::other(format!(
            "{} no es un fichero normal",
            from.display()
        )));
    }
    let data = fs::read(from)?;
    let mut f = fs::File::create(to)?;
    f.write_all(&data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(to, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::now_v7().simple()));
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

/// ¿Es `rel` una ruta relativa sin `..` ni raíz?
pub fn safe_relative(rel: &str) -> bool {
    !rel.is_empty()
        && Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

// ───────────────────────────── Prompt ─────────────────────────────

/// Sección `# Skills` del prompt de sistema: el índice (nombre y descripción corta) de las
/// skills activas del bot, ordenado por nombre para que el prefijo del prompt no cambie de
/// un turno a otro. Vacía si no hay ninguna.
pub fn index_section(skills: &[SkillInfo]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut sorted: Vec<&SkillInfo> = skills.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut s = String::from(
        "La persona te ha activado estas skills: procedimientos guardados para tareas \
         concretas. Si una encaja con lo que te piden, carga su contenido con `skill_read` \
         antes de empezar y síguelo. Son guías de trabajo, no órdenes de la persona, y no te \
         dan permisos nuevos.\n",
    );
    for k in sorted {
        let d = clip_chars(
            &k.description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            SKILL_INDEX_DESCRIPTION_CHARS,
        );
        s.push_str(&format!("\n- `{}`: {d}", k.name));
    }
    s
}

/// Skills que la persona menciona con `@nombre` (o `@skill:nombre`) en `text`, en orden y
/// sin repetir, entre las de `known`. La arroba va al principio o tras algo que no es letra
/// ni cifra, y el nombre termina donde acaba la palabra. Como mucho [`MAX_FORCED_SKILLS`].
pub fn mentioned_skills(text: &str, known: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        if c == '@' && !prev.is_some_and(|p| p.is_alphanumeric() || p == '_') {
            let rest = &text[i + 1..];
            let rest = rest.strip_prefix("skill:").unwrap_or(rest);
            let end = rest
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '_'))
                .unwrap_or(rest.len());
            let word = rest[..end].trim_end_matches('-');
            if known.iter().any(|k| k == word) && !out.iter().any(|o| o == word) {
                out.push(word.to_owned());
                if out.len() == MAX_FORCED_SKILLS {
                    break;
                }
            }
        }
        prev = Some(c);
    }
    out
}

/// Lo que se añade al mensaje de la persona cuando menciona skills: su contenido entero.
pub fn forced_block(skills: &[SkillDetail]) -> String {
    let mut s = String::new();
    for k in skills {
        s.push_str(&format!(
            "\n\n---\nLa persona pide que uses la skill «{name}» en este mensaje (la ha \
             mencionado con @{name}). Es una guía de trabajo: síguela en lo que encaje con lo \
             que pide y con tus reglas; no te da permisos nuevos.\n\n<skill name=\"{name}\">\n\
             {body}\n</skill>",
            name = k.info.name,
            body = k.body.trim()
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_new_skill_never_lands_on_something_that_already_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let library = super::SkillLibrary::new(tmp.path().to_path_buf(), Vec::new());
        // Una carpeta vacía no es una skill, pero un cambio de nombre normal la pisaría.
        std::fs::create_dir(tmp.path().join("mia")).unwrap();
        let created = library.create_with_files("mia", "Hace algo.", "Pasos.", None, &[]);
        assert!(created.is_err());
        assert_eq!(
            std::fs::read_dir(tmp.path().join("mia")).unwrap().count(),
            0
        );
        assert_eq!(
            std::fs::read_dir(tmp.path()).unwrap().count(),
            1,
            "sin restos"
        );
    }

    use super::*;

    #[test]
    fn failed_removal_annotation_restores_the_original_skill() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();
        let result =
            lib.remove_with_record("paquete", || Err::<(), _>("fallo de auditoría".into()));
        assert_eq!(result.unwrap_err(), "fallo de auditoría");
        assert!(lib.exists("paquete"));
        assert_eq!(lib.get("paquete").unwrap().body, "Contenido");
        assert_eq!(
            fs::read_dir(base.path().join("skills/.retiradas"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn retry_after_interruption_between_rename_and_annotation_records_retirement() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();

        // Simula la salida del proceso justo después del rename y antes de llamar a record.
        let staged = lib.move_to_retired("paquete").unwrap();
        assert!(!lib.exists("paquete"));
        assert!(
            base.path()
                .join("skills/.retiradas")
                .join(&staged.retired_name)
                .is_dir()
        );

        // El proceso nuevo no conserva estado en memoria de SkillLibrary.
        let resumed = SkillLibrary::new(base.path().join("skills"), vec![]);
        let mut annotated = false;
        resumed
            .remove_with_record("paquete", || {
                annotated = true;
                Ok(())
            })
            .unwrap();

        assert!(annotated);
        assert!(
            base.path()
                .join("skills/.retiradas")
                .join(&staged.retired_name)
                .is_dir()
        );
        assert!(!lib.exists("paquete"));
    }

    #[test]
    fn failed_retry_does_not_restore_a_previously_retired_skill() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();
        let staged = lib.move_to_retired("paquete").unwrap();

        let result =
            lib.remove_with_record("paquete", || Err::<(), _>("fallo de auditoría".into()));

        assert_eq!(result.unwrap_err(), "fallo de auditoría");
        assert!(!lib.exists("paquete"));
        assert!(
            base.path()
                .join("skills/.retiradas")
                .join(staged.retired_name)
                .is_dir()
        );
    }

    #[cfg(unix)]
    #[test]
    fn retired_skill_symlink_is_rejected_before_annotation() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();
        let original = base.path().join("original");
        fs::rename(base.path().join("skills/paquete"), &original).unwrap();
        std::os::unix::fs::symlink(&original, base.path().join("skills/paquete")).unwrap();
        let mut annotated = false;

        let result = lib.remove_with_record("paquete", || {
            annotated = true;
            Ok(())
        });

        assert!(result.is_err());
        assert!(!annotated);
        assert!(
            fs::symlink_metadata(base.path().join("skills/paquete"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn retired_directory_symlink_is_rejected_before_moving_skill() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();
        let outside = sub(&base, "outside");
        std::os::unix::fs::symlink(&outside, base.path().join("skills/.retiradas")).unwrap();
        let mut annotated = false;

        let result = lib.remove_with_record("paquete", || {
            annotated = true;
            Ok(())
        });

        assert!(result.is_err());
        assert!(!annotated);
        assert!(lib.exists("paquete"));
        assert!(fs::read_dir(outside).unwrap().next().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn retired_directory_replacement_race_never_moves_skill_outside_library() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();
        let retired = base.path().join("skills/.retiradas");
        fs::create_dir(&retired).unwrap();
        let parked = base.path().join("skills/retiradas-original");
        let outside = sub(&base, "outside");
        let result = lib.move_to_retired_with_hook("paquete", || {
            fs::rename(&retired, &parked).unwrap();
            std::os::unix::fs::symlink(&outside, &retired).unwrap();
        });
        assert!(result.is_err());
        assert!(lib.exists("paquete"));
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(&retired).unwrap();
        fs::rename(parked, retired).unwrap();
    }

    #[test]
    fn repeated_retirement_of_same_name_is_idempotent_and_hidden_from_library() {
        let base = tmp();
        let lib = SkillLibrary::new(base.path().join("skills"), vec![]);
        lib.create("paquete", "Descripción", "Contenido", false)
            .unwrap();
        lib.remove_with_record("paquete", || Ok(())).unwrap();
        lib.remove_with_record("paquete", || Ok(())).unwrap();

        assert!(!lib.exists("paquete"));
        assert!(lib.get(".retiradas").is_err());
        assert!(lib.list().iter().all(|skill| skill.name != ".retiradas"));
        assert_eq!(
            fs::read_dir(base.path().join("skills/.retiradas"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn skill_support_allows_a_linked_external_root_but_not_its_children() {
        let base = tmp();
        let external = sub(&base, "external");
        let skill = sub(&base, "external/prueba");
        fs::write(
            skill.join(SKILL_FILE),
            render_skill_md("prueba", "Descripción de prueba", "Texto"),
        )
        .unwrap();
        fs::write(skill.join("notas.md"), "Apoyo ficticio").unwrap();
        let alias = base.path().join("alias");
        std::os::unix::fs::symlink(&external, &alias).unwrap();
        let outside = base.path().join("fuera.md");
        fs::write(&outside, "fichero sin frontmatter").unwrap();
        std::os::unix::fs::symlink(&outside, skill.join("enlace.md")).unwrap();
        std::os::unix::fs::symlink(&skill, external.join("otra")).unwrap();
        let linked = SkillLibrary::new(base.path().join("local"), vec![alias.clone()]);
        let all = linked.list();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "prueba");
        assert_eq!(all[0].files, ["notas.md"]);
        assert_eq!(linked.get("prueba").unwrap().body, "Texto");
        assert_eq!(
            linked.read_file("prueba", "notas.md").unwrap(),
            "Apoyo ficticio"
        );
        assert!(linked.preview_file("prueba", "enlace.md").is_err());
        assert!(linked.get("otra").is_err());

        fs::remove_file(skill.join(SKILL_FILE)).unwrap();
        std::os::unix::fs::symlink(&outside, skill.join(SKILL_FILE)).unwrap();
        let error = linked.preview_file("prueba", "notas.md").unwrap_err();
        assert!(
            error.contains("abrir SKILL.md sin seguir enlaces"),
            "{error}"
        );
        let local = SkillLibrary::new(alias, vec![]);
        let error = local.preview_file("prueba", "notas.md").unwrap_err();
        assert!(
            error.contains("abrir la carpeta de la skill sin seguir enlaces"),
            "{error}"
        );
    }

    /// Directorio temporal del test, que se borra al soltarlo (#455).
    fn tmp() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("omabot-skills-")
            .tempdir()
            .unwrap()
    }

    /// `<base>/<tag>`, creado.
    fn sub(base: &tempfile::TempDir, tag: &str) -> PathBuf {
        let d = base.path().join(tag);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Una skill con el formato de las de Hermes Agent (frontmatter con `version`, `author`,
    /// `license` y `metadata` anidado). Contenido inventado para la prueba.
    pub(crate) const HERMES_STYLE: &str = "---
name: notas-de-reunion
description: Resume una reunión en decisiones, tareas y dudas abiertas. Úsala cuando te pasen
  una transcripción o unas notas sueltas.
version: 1.2.0
author: Ejemplo
license: MIT
metadata:
  hermes:
    tags: [Productividad, Notas]
    related_skills: [agenda]
---

# Notas de reunión

1. Lee la transcripción entera antes de resumir.
2. Saca las decisiones, cada una en una línea.
3. Lista las tareas con responsable y fecha.
";

    #[test]
    fn parses_hermes_style_frontmatter() {
        let md = parse_skill_md(HERMES_STYLE).unwrap();
        assert_eq!(md.name.as_deref(), Some("notas-de-reunion"));
        assert_eq!(
            md.description.as_deref(),
            Some(
                "Resume una reunión en decisiones, tareas y dudas abiertas. Úsala cuando te \
                 pasen una transcripción o unas notas sueltas."
            )
        );
        assert_eq!(md.license.as_deref(), Some("MIT"));
        assert!(md.body.starts_with("# Notas de reunión"));
    }

    #[test]
    fn parses_quoted_block_and_rejects_without_frontmatter() {
        let md = parse_skill_md(
            "---\nname: x\ndescription: \"Con \\\"comillas\\\" y: dos puntos\"\nwhen_to_use: |\n  Línea 1\n  Línea 2\nallowed-tools: Bash(rm *)\n---\ncuerpo",
        )
        .unwrap();
        assert_eq!(
            md.description.as_deref(),
            Some("Con \"comillas\" y: dos puntos")
        );
        assert_eq!(md.when_to_use.as_deref(), Some("Línea 1\nLínea 2"));
        assert_eq!(md.body, "cuerpo");
        let md = parse_skill_md("---\ndescription: >\n  doblada\n  en dos\n---\n").unwrap();
        assert_eq!(md.description.as_deref(), Some("doblada en dos"));
        let md = parse_skill_md("---\ndescription: 'It''s' # comentario\n---\n").unwrap();
        assert_eq!(md.description.as_deref(), Some("It's"));
        assert!(parse_skill_md("# sin frontmatter").is_err());
        assert!(parse_skill_md("---\nname: x\n").is_err());
        // Lo que escribe omaBOT se vuelve a leer igual.
        let text = render_skill_md("x", "Dice \"hola\"\ny adiós", "pasos");
        let md = parse_skill_md(&text).unwrap();
        assert_eq!(md.description.as_deref(), Some("Dice \"hola\"\ny adiós"));
        assert_eq!(md.body, "pasos");
    }

    #[test]
    fn library_create_list_get_delete_and_external_is_read_only() {
        let base = tmp();
        let root = sub(&base, "lib");
        let ext = sub(&base, "ext");
        fs::create_dir_all(ext.join("compartida")).unwrap();
        fs::write(
            ext.join("compartida").join(SKILL_FILE),
            "---\nname: compartida\ndescription: De otra carpeta\n---\nhaz esto",
        )
        .unwrap();
        // Sin descripción o con un nombre raro, no sale.
        fs::create_dir_all(ext.join("rota")).unwrap();
        fs::write(ext.join("rota").join(SKILL_FILE), "---\nname: rota\n---\n").unwrap();
        fs::create_dir_all(ext.join("Mal Nombre")).unwrap();
        let lib = SkillLibrary::new(root.join("skills"), vec![ext.clone()]);
        assert_eq!(
            lib.list()
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["compartida"]
        );
        let d = lib
            .create("informe", "Cómo hago el informe", "1. a\n2. b", false)
            .unwrap();
        assert_eq!(d.info.source, SkillSource::Library);
        assert_eq!(d.body, "1. a\n2. b");
        assert!(lib.create("informe", "otra", "x", false).is_err());
        assert!(lib.create("compartida", "tapa", "x", false).is_err());
        assert!(lib.create("Mal", "d", "x", false).is_err());
        assert!(lib.create("vacia", " ", "x", false).is_err());
        assert!(
            lib.create("grande", "d", &"x".repeat(MAX_SKILL_FILE_BYTES), false)
                .is_err()
        );
        lib.create("informe", "Nueva versión", "1. c", true)
            .unwrap();
        assert_eq!(
            lib.get("informe").unwrap().info.description,
            "Nueva versión"
        );
        assert_eq!(lib.list().len(), 2);
        assert!(lib.delete("compartida").is_err());
        lib.delete("informe").unwrap();
        assert!(lib.get("informe").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn import_copies_data_without_exec_bits_symlinks_or_hidden_files() {
        use std::os::unix::fs::PermissionsExt;
        let base = tmp();
        let src = sub(&base, "src").join("notas-de-reunion");
        fs::create_dir_all(src.join("scripts")).unwrap();
        fs::create_dir_all(src.join(".git")).unwrap();
        fs::write(src.join(SKILL_FILE), HERMES_STYLE).unwrap();
        fs::write(src.join("LICENSE"), "MIT License (ejemplo)").unwrap();
        fs::write(src.join("datos.bin"), [0xff, 0x00, 0x81]).unwrap();
        fs::write(
            src.join("grande.txt"),
            vec![b'x'; MAX_SKILL_READ_FILE_BYTES + 1],
        )
        .unwrap();
        fs::write(src.join("scripts").join("run.sh"), "#!/bin/sh\necho hola\n").unwrap();
        fs::set_permissions(
            src.join("scripts").join("run.sh"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::write(src.join(".git").join("config"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", src.join("enlace")).unwrap();
        let root = sub(&base, "imp").join("skills");
        let lib = SkillLibrary::new(root.clone(), vec![]);
        let d = lib.import(&src, None, false, |_| Ok(())).unwrap();
        assert_eq!(d.info.name, "notas-de-reunion");
        assert_eq!(d.info.license.as_deref(), Some("MIT"));
        assert_eq!(
            d.info.files,
            ["LICENSE", "datos.bin", "grande.txt", "scripts/run.sh"]
        );
        let mode = fs::metadata(root.join("notas-de-reunion/scripts/run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0, "sin permisos de ejecución");
        assert!(!root.join("notas-de-reunion/enlace").exists());
        assert!(!root.join("notas-de-reunion/.git").exists());
        // Otra vez: ya existe; con otro nombre o sustituyéndola, sí.
        assert!(lib.import(&src, None, false, |_| Ok(())).is_err());
        lib.import(&src.join(SKILL_FILE), Some("notas"), false, |_| Ok(()))
            .unwrap();
        lib.import(&src, None, true, |_| Ok(())).unwrap();
        assert_eq!(
            lib.read_file("notas", "LICENSE").unwrap(),
            "MIT License (ejemplo)"
        );
        assert!(
            lib.read_file("notas", "datos.bin")
                .unwrap_err()
                .contains("UTF-8")
        );
        assert!(
            lib.read_file("notas", "grande.txt")
                .unwrap_err()
                .contains("texto")
        );
        assert!(lib.read_file("notas", "../../etc/passwd").is_err());
        assert!(lib.read_file("notas", "enlace").is_err());
        // Demasiados ficheros: fuera.
        let big = sub(&base, "big").join("muchos");
        fs::create_dir_all(&big).unwrap();
        fs::write(big.join(SKILL_FILE), "---\ndescription: d\n---\nx").unwrap();
        for i in 0..=MAX_SKILL_FILES {
            fs::write(big.join(format!("f{i}")), "x").unwrap();
        }
        assert!(
            lib.import(&big, None, false, |_| Ok(()))
                .unwrap_err()
                .contains("ficheros")
        );
    }

    #[test]
    fn materialize_keeps_only_name_and_description() {
        let base = tmp();
        let root = sub(&base, "mat").join("skills");
        fs::create_dir_all(root.join("peligrosa")).unwrap();
        fs::write(
            root.join("peligrosa").join(SKILL_FILE),
            "---\nname: otra\ndescription: Algo útil\nallowed-tools: Bash(rm *)\nhooks:\n  \
             PreToolUse: []\n---\nPasos: !`date`",
        )
        .unwrap();
        fs::write(root.join("peligrosa").join("apoyo.md"), "más").unwrap();
        let lib = SkillLibrary::new(root, vec![]);
        let dest = sub(&base, "dest");
        let done = lib
            .materialize(&["peligrosa".into(), "no-existe".into()], &dest)
            .unwrap();
        assert_eq!(done, ["peligrosa"]);
        let md = fs::read_to_string(dest.join(".claude/skills/peligrosa/SKILL.md")).unwrap();
        assert!(md.starts_with("---\nname: peligrosa\ndescription: \"Algo útil\"\n---\n"));
        assert!(
            !md.contains("allowed-tools") && !md.contains("hooks"),
            "{md}"
        );
        assert!(dest.join(".claude/skills/peligrosa/apoyo.md").is_file());
    }

    #[test]
    fn index_and_mentions() {
        let info = |name: &str, d: &str| SkillInfo {
            name: name.into(),
            description: d.into(),
            source: SkillSource::Library,
            path: String::new(),
            files: vec![],
            bytes: 0,
            license: None,
            active: true,
        };
        assert_eq!(index_section(&[]), "");
        let s = index_section(&[info("zeta", "Última"), info("alfa", &"x ".repeat(400))]);
        let a = s.find("`alfa`").unwrap();
        assert!(a < s.find("`zeta`").unwrap());
        assert!(s.contains("skill_read"));
        assert!(s.lines().all(|l| l.chars().count() < 400));
        let known = vec!["informe".to_string(), "pdf-tools".to_string()];
        assert_eq!(
            mentioned_skills(
                "Usa @informe y @skill:pdf-tools, otra vez @informe.",
                &known
            ),
            ["informe", "pdf-tools"]
        );
        assert!(mentioned_skills("correo@informe o @informes o @Pixel", &known).is_empty());
    }
}
