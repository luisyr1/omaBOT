//! Identidad de los bots en ficheros (#253).
//!
//! Cada bot tiene un workspace en `<datos>/bots/<id>/` con su `SOUL.md` (voz y forma de ser),
//! su `AGENTS.md` (qué hace y sus reglas de trabajo) y, si quiere, un `MEMORY.md`. Hay además
//! un `USER.md` común en `<datos>/USER.md` sobre la persona, que escribe ella. Los nombres son
//! los de OpenClaw y Hermes a propósito, para poder importar sus agentes; el código es propio.
//!
//! Los ficheros son la fuente de verdad: el daemon los lee en cada turno, así que un cambio
//! hecho a mano vale desde el turno siguiente. Las columnas `soul` e `instructions` de SQLite
//! quedan como copia (para `list_bots` y clientes antiguos) y se ponen al día al leerlos.
//!
//! Todo es síncrono y diminuto (unos KiB por fichero).

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use omabot_proto::{
    BOT_FILE_AGENTS, BOT_FILE_MEMORY, BOT_FILE_ROUND, BOT_FILE_SOUL, BOT_FILES, BotId,
    CHANNEL_FILE, ChannelId, IdentityFile, MAX_MEMORY_BYTES, MEMORY_PROMPT_CHARS, USER_FILE,
    identity_file_limit,
};

/// Carpeta de los workspaces dentro del directorio de datos.
const BOTS_DIR: &str = "bots";
/// Carpeta de los canales (sus `CHANNEL.md`) dentro del directorio de datos.
const CHANNELS_DIR: &str = "channels";

/// Mantiene una copia íntegra hasta que SQLite confirme la propuesta. Cada
/// sustitución y cada restauración es un rename en el mismo sistema de ficheros.
pub(crate) struct PreparedText {
    path: PathBuf,
    replacement: tempfile::NamedTempFile,
    backup: Option<tempfile::NamedTempFile>,
    installed: bool,
}

impl PreparedText {
    pub fn install(&mut self) -> std::io::Result<()> {
        std::fs::rename(self.replacement.path(), &self.path)?;
        self.installed = true;
        Ok(())
    }

    pub fn commit(mut self) {
        self.installed = false;
    }

    pub fn restore(&mut self) -> std::io::Result<()> {
        if !self.installed {
            return Ok(());
        }
        self.installed = false;
        if let Some(backup) = self.backup.take() {
            if let Err(e) = backup.persist(&self.path) {
                let path = e.file.keep().map(|(_, path)| path);
                return Err(std::io::Error::other(format!(
                    "no se pudo restaurar {}: {}; copia de recuperación: {path:?}",
                    self.path.display(),
                    e.error
                )));
            }
        } else {
            std::fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

impl Drop for PreparedText {
    fn drop(&mut self) {
        if let Err(e) = self.restore() {
            tracing::error!("no se pudo restaurar la identidad: {e}");
        }
    }
}

/// Rutas de la identidad dentro del directorio de datos.
#[derive(Debug, Clone)]
pub(crate) struct Identity {
    root: PathBuf,
}

/// Lo que se lee de disco para componer el prompt de un turno.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Sections {
    pub soul: Option<String>,
    pub agents: Option<String>,
    pub user: Option<String>,
    pub memory: Option<String>,
}

impl Identity {
    /// `root`: el directorio de datos del daemon.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Workspace del bot: `<datos>/bots/<id>`.
    pub fn bot_dir(&self, id: BotId) -> PathBuf {
        self.root.join(BOTS_DIR).join(id.to_string())
    }

    fn bot_path(&self, id: BotId, name: &str) -> PathBuf {
        self.bot_dir(id).join(name)
    }

    fn user_path(&self) -> PathBuf {
        self.root.join(USER_FILE)
    }

    /// Un fichero del workspace de un bot. `name` tiene que ser uno de [`BOT_FILES`].
    pub fn bot_file(&self, id: BotId, name: &str) -> std::io::Result<IdentityFile> {
        check_bot_file(name)?;
        read_file(&self.bot_path(id, name), name)
    }

    /// Una versión que puede restaurarse nunca debe guardar una vista recortada.
    pub fn complete_bot_file(&self, id: BotId, name: &str) -> std::io::Result<IdentityFile> {
        check_bot_file(name)?;
        read_identity(&self.bot_path(id, name), name, true)
    }

    pub fn prepare_text(
        &self,
        id: BotId,
        name: &str,
        before: &str,
        after: &str,
    ) -> std::io::Result<PreparedText> {
        check_size(name, after)?;
        let original = self.complete_bot_file(id, name)?;
        let path = self.bot_path(id, name);
        if original.content.trim() != before || path.is_symlink() {
            return Err(invalid(format!(
                "Revisa {name} en disco antes de continuar."
            )));
        }
        let dir = self.bot_dir(id);
        private_dir(&dir)?;
        let stage = |text: &str| -> std::io::Result<tempfile::NamedTempFile> {
            let mut file = tempfile::NamedTempFile::new_in(&dir)?;
            file.write_all(text.as_bytes())?;
            file.as_file().sync_all()?;
            Ok(file)
        };
        Ok(PreparedText {
            path,
            replacement: stage(after)?,
            backup: original
                .exists
                .then(|| stage(&original.content))
                .transpose()?,
            installed: false,
        })
    }

    pub fn prepare_snapshot(
        &self,
        id: BotId,
        name: &str,
        expected: &omabot_proto::IdentitySnapshot,
        after: &str,
    ) -> std::io::Result<PreparedText> {
        let current = self.complete_bot_file(id, name)?;
        if current.exists != expected.exists || current.content != expected.content {
            return Err(invalid(format!(
                "Revisa {name} en disco antes de continuar."
            )));
        }
        self.prepare_text(id, name, current.content.trim(), after)
    }

    /// Los ficheros del workspace de un bot, en el orden de [`BOT_FILES`].
    pub fn bot_files(&self, id: BotId) -> std::io::Result<Vec<IdentityFile>> {
        BOT_FILES.iter().map(|n| self.bot_file(id, n)).collect()
    }

    /// Escribe un fichero del workspace de un bot (de forma atómica y privada).
    pub fn write_bot_file(
        &self,
        id: BotId,
        name: &str,
        content: &str,
    ) -> std::io::Result<IdentityFile> {
        check_bot_file(name)?;
        check_size(name, content)?;
        let dir = self.bot_dir(id);
        private_dir(&dir)?;
        write_atomic(&dir.join(name), content)?;
        self.bot_file(id, name)
    }

    /// `RONDA.md` del bot (#219): qué vigilar en sus rondas. No entra en el prompt de los
    /// turnos normales, solo en el de la ronda.
    pub fn round_file(&self, id: BotId) -> std::io::Result<IdentityFile> {
        read_file(&self.bot_path(id, BOT_FILE_ROUND), BOT_FILE_ROUND)
    }

    pub fn write_round_file(&self, id: BotId, content: &str) -> std::io::Result<IdentityFile> {
        check_size(BOT_FILE_ROUND, content)?;
        let dir = self.bot_dir(id);
        private_dir(&dir)?;
        write_atomic(&dir.join(BOT_FILE_ROUND), content)?;
        self.round_file(id)
    }

    pub fn user_file(&self) -> std::io::Result<IdentityFile> {
        read_file(&self.user_path(), USER_FILE)
    }

    pub fn write_user_file(&self, content: &str) -> std::io::Result<IdentityFile> {
        check_size(USER_FILE, content)?;
        private_dir(&self.root)?;
        write_atomic(&self.user_path(), content)?;
        self.user_file()
    }

    /// Carpeta de un canal: `<datos>/channels/<id>`.
    pub fn channel_dir(&self, id: ChannelId) -> PathBuf {
        self.root.join(CHANNELS_DIR).join(id.to_string())
    }

    /// Instrucciones compartidas de un canal (`CHANNEL.md`), tal como están en disco.
    pub fn channel_file(&self, id: ChannelId) -> std::io::Result<IdentityFile> {
        read_file(&self.channel_dir(id).join(CHANNEL_FILE), CHANNEL_FILE)
    }

    /// Escribe el `CHANNEL.md` de un canal (de forma atómica y privada).
    pub fn write_channel_file(
        &self,
        id: ChannelId,
        content: &str,
    ) -> std::io::Result<IdentityFile> {
        check_size(CHANNEL_FILE, content)?;
        let dir = self.channel_dir(id);
        private_dir(&dir)?;
        write_atomic(&dir.join(CHANNEL_FILE), content)?;
        self.channel_file(id)
    }

    /// Texto de `CHANNEL.md` para el prompt de un turno (`None` si no hay o está vacío). Se
    /// lee en cada turno, como la identidad: un cambio a mano vale desde el siguiente mensaje.
    pub fn channel_instructions(&self, id: ChannelId) -> Option<String> {
        match self.channel_file(id) {
            Ok(f) => non_empty(f.content),
            Err(e) => {
                tracing::warn!(channel = %id, "no se pudo leer su {CHANNEL_FILE}: {e}");
                None
            }
        }
    }

    /// Migración de un bot de antes de #253: crea su `SOUL.md` y su `AGENTS.md` con lo que
    /// hubiera en la base de datos, **solo si no existen** (nunca pisa un fichero). Devuelve
    /// cuántos ha escrito.
    pub fn migrate_bot(
        &self,
        id: BotId,
        soul: Option<&str>,
        instructions: Option<&str>,
    ) -> std::io::Result<usize> {
        let dir = self.bot_dir(id);
        private_dir(&dir)?;
        let mut written = 0;
        for (name, text) in [(BOT_FILE_SOUL, soul), (BOT_FILE_AGENTS, instructions)] {
            let path = dir.join(name);
            if path.exists() {
                continue;
            }
            // Lo guardado venía validado a 8000 caracteres, por debajo del límite; aun así,
            // si no cabe se escribe entero: perder texto sería peor que pasarse.
            write_atomic(&path, text.unwrap_or_default())?;
            written += 1;
        }
        Ok(written)
    }

    /// Lee lo que entra en el prompt de un turno. Un fichero ausente, vacío o ilegible cuenta
    /// como sin texto (y si es ilegible se avisa en el log).
    pub fn sections(&self, id: BotId) -> Sections {
        let text = |path: PathBuf, name: &str| match read_file(&path, name) {
            Ok(f) => non_empty(f.content),
            Err(e) => {
                tracing::warn!("no se pudo leer {}: {e}", path.display());
                None
            }
        };
        Sections {
            soul: text(self.bot_path(id, BOT_FILE_SOUL), BOT_FILE_SOUL),
            agents: text(self.bot_path(id, BOT_FILE_AGENTS), BOT_FILE_AGENTS),
            user: text(self.user_path(), USER_FILE),
            memory: text(self.bot_path(id, BOT_FILE_MEMORY), BOT_FILE_MEMORY)
                .and_then(|raw| memory_for_prompt(id, &raw)),
        }
    }
}

/// La memoria tal como entra en el prompt: una línea de uso (#376) y las entradas vigentes más
/// recientes que quepan en [`MEMORY_PROMPT_CHARS`] (ver `crate::memory::prompt_text`). Las
/// caducadas (`hasta` vencido, #376/#377) no entran aunque sigan en el fichero. Si no caben
/// todas, se avisa en el log y el propio texto se lo dice al modelo.
fn memory_for_prompt(id: BotId, raw: &str) -> Option<String> {
    memory_for_prompt_on(id, raw, &crate::memory::today())
}

fn memory_for_prompt_on(id: BotId, raw: &str, today: &str) -> Option<String> {
    let entries = crate::memory::live(&crate::memory::parse(raw), today);
    let (text, shown) = crate::memory::prompt_text(&entries, MEMORY_PROMPT_CHARS);
    let text = text.map(|t| {
        let usage = crate::memory::usage_line(entries.len(), raw.len(), MAX_MEMORY_BYTES);
        format!("{usage}\n\n{t}")
    });
    if shown < entries.len() {
        tracing::warn!(
            bot = %id,
            "{BOT_FILE_MEMORY} no cabe en el prompt: entran las {shown} entradas más recientes de {}",
            entries.len()
        );
    }
    text
}

/// Compone las secciones de identidad del prompt de sistema, siempre en el mismo orden:
/// SOUL → AGENTS → USER → MEMORY. Las vacías no aparecen; sin ninguna, `None`.
///
/// El alma va sin encabezado (es la voz del bot); el resto, con uno que dice de dónde sale,
/// para que el modelo sepa qué es cada cosa y la persona lo pueda buscar.
pub(crate) fn compose(s: &Sections) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(soul) = &s.soul {
        parts.push(soul.clone());
    }
    if let Some(agents) = &s.agents {
        parts.push(agents.clone());
    }
    if let Some(user) = &s.user {
        parts.push(format!(
            "## Sobre la persona ({USER_FILE})\n\nLo ha escrito ella para todo el equipo:\n\n{user}"
        ));
    }
    if let Some(memory) = &s.memory {
        parts.push(format!("## Tu memoria ({BOT_FILE_MEMORY})\n\n{memory}"));
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// `USER.md` con `addition` añadido al final (al aceptar una propuesta de un bot, #218).
///
/// Si el fichero termina en una lista (`- ` o `* `) y lo añadido es una sola línea que no
/// es ya un punto ni un encabezado, entra como un punto más de esa lista; si no, como un
/// párrafo nuevo. Lo anterior no se toca (solo se quitan los espacios del final).
pub(crate) fn append_to_profile(current: &str, addition: &str) -> String {
    let base = current.trim_end();
    let add = addition.trim();
    if base.is_empty() {
        return format!("{add}\n");
    }
    let last = base.lines().last().unwrap_or_default().trim_start();
    let in_list = last.starts_with("- ") || last.starts_with("* ");
    let single = !add.contains('\n') && !add.starts_with(['-', '*', '#']);
    if in_list && single {
        format!("{base}\n- {add}\n")
    } else {
        format!("{base}\n\n{add}\n")
    }
}

pub(crate) fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

fn invalid(msg: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, msg)
}

fn check_bot_file(name: &str) -> std::io::Result<()> {
    if BOT_FILES.contains(&name) {
        Ok(())
    } else {
        Err(invalid(format!(
            "fichero desconocido: {name} (se admiten {})",
            BOT_FILES.join(", ")
        )))
    }
}

fn check_size(name: &str, content: &str) -> std::io::Result<()> {
    let max = identity_file_limit(name).unwrap_or(0);
    if content.len() > max {
        return Err(invalid(format!(
            "{name} no puede pasar de {} KiB (tiene {} bytes)",
            max / 1024,
            content.len()
        )));
    }
    Ok(())
}

/// Lee un fichero de identidad. Si alguien lo ha hecho crecer a mano por encima del límite,
/// se lee solo hasta el límite (en un límite de carácter) y se avisa.
fn read_file(path: &Path, name: &str) -> std::io::Result<IdentityFile> {
    read_identity(path, name, false)
}

fn read_identity(path: &Path, name: &str, strict: bool) -> std::io::Result<IdentityFile> {
    let max = identity_file_limit(name).unwrap_or(0);
    let mut file = IdentityFile {
        name: name.to_owned(),
        content: String::new(),
        exists: false,
        max_bytes: max as u64,
        path: path.to_string_lossy().into_owned(),
    };
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(file),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    f.take(max as u64 + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() > max;
    if strict && (truncated || std::str::from_utf8(&bytes).is_err()) {
        return Err(invalid(format!(
            "Revisa {name} en disco antes de continuar. Debe ser UTF-8 y ocupar como máximo {max} bytes."
        )));
    }
    bytes.truncate(max);
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated {
        // El corte puede partir un carácter: `from_utf8_lossy` deja un � al final; fuera.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
        tracing::warn!(
            "{} pasa de {} KiB: se usa solo el principio",
            path.display(),
            max / 1024
        );
    }
    file.exists = true;
    file.content = text;
    Ok(file)
}

pub(crate) fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Escribe en un temporal del mismo directorio y lo renombra: un lector (otro turno, el
/// editor de la persona) nunca ve el fichero a medias.
pub(crate) fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| invalid("ruta sin directorio".into()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::now_v7().simple()));
    let result = (|| {
        let mut f = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_to_profile_keeps_what_was_there() {
        assert_eq!(append_to_profile("", "Vive en Lugo."), "Vive en Lugo.\n");
        assert_eq!(
            append_to_profile("  \n", " Vive en Lugo. "),
            "Vive en Lugo.\n"
        );
        assert_eq!(
            append_to_profile("Me llamo Ana.\n\n", "Vive en Lugo."),
            "Me llamo Ana.\n\nVive en Lugo.\n"
        );
        // Al final de una lista, un punto más.
        assert_eq!(
            append_to_profile("# Ana\n\n- Té, no café.\n", "Vive en Lugo."),
            "# Ana\n\n- Té, no café.\n- Vive en Lugo.\n"
        );
        // Varias líneas o un punto ya hecho: párrafo aparte, tal cual.
        assert_eq!(
            append_to_profile("- Té.", "- Lugo.\n- Gallego."),
            "- Té.\n\n- Lugo.\n- Gallego.\n"
        );
    }
    use omabot_proto::{MAX_SOUL_BYTES, MAX_USER_BYTES};
    use uuid::Uuid;

    fn identity() -> (tempfile::TempDir, Identity) {
        let dir = tempfile::tempdir().unwrap();
        let id = Identity::new(dir.path().to_path_buf());
        (dir, id)
    }

    #[test]
    fn failed_second_rename_restores_the_first_text() {
        let (_dir, ident) = identity();
        let bot = Uuid::now_v7();
        ident
            .write_bot_file(bot, BOT_FILE_SOUL, " Antes.\n")
            .unwrap();
        {
            let mut first = ident
                .prepare_text(bot, BOT_FILE_SOUL, "Antes.", "Otro")
                .unwrap();
            let mut second = ident
                .prepare_text(bot, BOT_FILE_AGENTS, "", "Reglas")
                .unwrap();
            first.install().unwrap();
            std::fs::remove_file(second.replacement.path()).unwrap();
            assert!(second.install().is_err());
        }
        assert_eq!(
            ident.bot_file(bot, BOT_FILE_SOUL).unwrap().content,
            " Antes.\n"
        );
        assert!(!ident.bot_file(bot, BOT_FILE_AGENTS).unwrap().exists);
    }

    #[test]
    fn failed_first_rename_keeps_both_originals() {
        let (_dir, ident) = identity();
        let bot = Uuid::now_v7();
        ident.write_bot_file(bot, BOT_FILE_SOUL, "Alma").unwrap();
        ident
            .write_bot_file(bot, BOT_FILE_AGENTS, "Reglas")
            .unwrap();
        let mut first = ident
            .prepare_text(bot, BOT_FILE_SOUL, "Alma", "Nuevo")
            .unwrap();
        std::fs::remove_file(first.replacement.path()).unwrap();
        assert!(first.install().is_err());
        drop(first);
        assert_eq!(ident.bot_file(bot, BOT_FILE_SOUL).unwrap().content, "Alma");
        assert_eq!(
            ident.bot_file(bot, BOT_FILE_AGENTS).unwrap().content,
            "Reglas"
        );
    }

    #[test]
    fn failed_restore_preserves_a_recovery_copy() {
        let (_dir, ident) = identity();
        let bot = Uuid::now_v7();
        ident
            .write_bot_file(bot, BOT_FILE_SOUL, "Alma original")
            .unwrap();
        let mut file = ident
            .prepare_text(bot, BOT_FILE_SOUL, "Alma original", "Nueva")
            .unwrap();
        file.install().unwrap();
        std::fs::remove_file(&file.path).unwrap();
        std::fs::create_dir(&file.path).unwrap();
        assert!(
            file.restore()
                .unwrap_err()
                .to_string()
                .contains("copia de recuperación")
        );
        let found = std::fs::read_dir(ident.bot_dir(bot))
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                std::fs::read_to_string(entry.path()).is_ok_and(|text| text == "Alma original")
            });
        assert!(found);
    }

    #[test]
    fn compose_is_deterministic_and_skips_empty() {
        assert_eq!(compose(&Sections::default()), None);
        let s = Sections {
            soul: Some("Alma".into()),
            agents: Some("Reglas".into()),
            user: Some("Persona".into()),
            memory: Some("Recuerdos".into()),
        };
        let text = compose(&s).unwrap();
        let pos = |needle: &str| text.find(needle).expect(needle);
        assert!(text.starts_with("Alma\n\nReglas\n\n"));
        assert!(pos("Alma") < pos("Reglas"));
        assert!(pos("Reglas") < pos("USER.md") && pos("USER.md") < pos("Persona"));
        assert!(pos("Persona") < pos("MEMORY.md") && pos("MEMORY.md") < pos("Recuerdos"));
        assert_eq!(compose(&s), Some(text));
        let only_user = Sections {
            user: Some("Persona".into()),
            ..Default::default()
        };
        assert!(
            compose(&only_user)
                .unwrap()
                .starts_with("## Sobre la persona")
        );
    }

    #[test]
    fn files_roundtrip_and_hand_edits_are_read() {
        let (_tmp, ident) = identity();
        let bot = Uuid::now_v7();
        let files = ident.bot_files(bot).unwrap();
        assert_eq!(
            files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            BOT_FILES
        );
        assert!(files.iter().all(|f| !f.exists && f.content.is_empty()));
        assert_eq!(ident.sections(bot), Sections::default());

        let soul = ident
            .write_bot_file(bot, BOT_FILE_SOUL, "Hablas como un pirata.")
            .unwrap();
        assert!(soul.exists && soul.path.ends_with("SOUL.md"));
        assert_eq!(
            ident.sections(bot).soul.as_deref(),
            Some("Hablas como un pirata.")
        );
        // Cambio a mano: vale en la siguiente lectura.
        std::fs::write(ident.bot_dir(bot).join("SOUL.md"), "  Hablas en verso.\n").unwrap();
        assert_eq!(
            ident.sections(bot).soul.as_deref(),
            Some("Hablas en verso.")
        );

        ident.write_user_file("Me llamo Ana.").unwrap();
        assert_eq!(ident.sections(bot).user.as_deref(), Some("Me llamo Ana."));
        assert!(ident.user_file().unwrap().exists);
    }

    #[test]
    fn rejects_unknown_names_and_oversized_content() {
        let (_tmp, ident) = identity();
        let bot = Uuid::now_v7();
        for name in ["../USER.md", "USER.md", "notas.md", ""] {
            assert!(ident.write_bot_file(bot, name, "x").is_err(), "{name}");
            assert!(ident.bot_file(bot, name).is_err(), "{name}");
        }
        let big = "a".repeat(MAX_SOUL_BYTES + 1);
        assert!(ident.write_bot_file(bot, BOT_FILE_SOUL, &big).is_err());
        assert!(
            ident
                .write_user_file(&"b".repeat(MAX_USER_BYTES + 1))
                .is_err()
        );
        assert!(
            ident
                .write_bot_file(bot, BOT_FILE_SOUL, &big[1..])
                .unwrap()
                .exists
        );
    }

    #[test]
    fn oversized_hand_edit_is_cut_at_a_char_boundary() {
        let (_tmp, ident) = identity();
        let bot = Uuid::now_v7();
        std::fs::create_dir_all(ident.bot_dir(bot)).unwrap();
        // «ñ» ocupa 2 bytes: con un byte de relleno, el límite cae en medio de una.
        let text = format!("x{}", "ñ".repeat(MAX_SOUL_BYTES));
        std::fs::write(ident.bot_dir(bot).join(BOT_FILE_SOUL), &text).unwrap();
        let f = ident.bot_file(bot, BOT_FILE_SOUL).unwrap();
        assert!(f.content.len() <= MAX_SOUL_BYTES);
        assert!(f.content.ends_with('ñ'));
    }

    #[test]
    fn migration_never_overwrites() {
        let (_tmp, ident) = identity();
        let bot = Uuid::now_v7();
        assert_eq!(
            ident
                .migrate_bot(bot, Some("Alma vieja"), Some("Reglas viejas"))
                .unwrap(),
            2
        );
        assert_eq!(ident.sections(bot).agents.as_deref(), Some("Reglas viejas"));
        ident
            .write_bot_file(bot, BOT_FILE_SOUL, "Alma nueva")
            .unwrap();
        assert_eq!(ident.migrate_bot(bot, Some("Otra"), None).unwrap(), 0);
        assert_eq!(ident.sections(bot).soul.as_deref(), Some("Alma nueva"));
        // Un bot sin textos tiene sus ficheros, vacíos, para editarlos a mano.
        let blank = Uuid::now_v7();
        assert_eq!(ident.migrate_bot(blank, None, None).unwrap(), 2);
        assert!(ident.bot_file(blank, BOT_FILE_AGENTS).unwrap().exists);
    }

    #[test]
    fn channel_file_roundtrip() {
        let (_tmp, ident) = identity();
        let ch = Uuid::now_v7();
        let f = ident.channel_file(ch).unwrap();
        assert!(!f.exists && f.name == CHANNEL_FILE);
        assert_eq!(ident.channel_instructions(ch), None);
        let f = ident.write_channel_file(ch, "Tono formal.\n").unwrap();
        let expected = format!("channels/{ch}/CHANNEL.md");
        assert!(f.exists && f.path.ends_with(&expected), "{}", f.path);
        assert_eq!(
            ident.channel_instructions(ch).as_deref(),
            Some("Tono formal.")
        );
        // A mano: vale en la siguiente lectura. Vacío: sin sección.
        std::fs::write(ident.channel_dir(ch).join(CHANNEL_FILE), "  \n").unwrap();
        assert_eq!(ident.channel_instructions(ch), None);
        let big = "a".repeat(omabot_proto::MAX_CHANNEL_BYTES + 1);
        assert!(ident.write_channel_file(ch, &big).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, ident) = identity();
        let bot = Uuid::now_v7();
        ident.write_bot_file(bot, BOT_FILE_AGENTS, "x").unwrap();
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(ident.bot_dir(bot)), 0o700);
        assert_eq!(mode(ident.bot_dir(bot).join(BOT_FILE_AGENTS)), 0o600);
    }

    #[test]
    fn memory_in_prompt_has_usage_and_skips_expired_entries() {
        let id = uuid::Uuid::nil();
        let raw = "- [2026-12-01 · bot · hasta 2026-12-07] Esta semana, respuestas en inglés.\n\
                   - [2026-12-01 · persona] Prefiere el té.\n";
        let before = memory_for_prompt_on(id, raw, "2026-12-07").unwrap();
        assert!(before.starts_with("[Uso: 2 entradas · "), "{before}");
        assert!(before.contains("en inglés"), "{before}");
        assert!(!before.contains("casi llena"), "{before}");
        // Al día siguiente de su `hasta`, la regla temporal ya no entra (#377).
        let after = memory_for_prompt_on(id, raw, "2026-12-08").unwrap();
        assert!(after.starts_with("[Uso: 1 entrada · "), "{after}");
        assert!(!after.contains("inglés"), "{after}");
        assert!(after.contains("Prefiere el té"), "{after}");
        // Solo caducadas: no hay sección.
        assert_eq!(
            memory_for_prompt_on(
                id,
                "- [2026-12-01 · bot · hasta 2026-12-02] x\n",
                "2026-12-03"
            ),
            None
        );
        // Casi llena: el prompt pide hacer sitio.
        let big = format!(
            "- [2026-12-01 · bot] {}\n",
            "a".repeat(MAX_MEMORY_BYTES * 9 / 10)
        );
        let full = memory_for_prompt_on(id, &big, "2026-12-03").unwrap();
        assert!(full.contains("casi llena"), "{}", &full[..200]);
    }
}
