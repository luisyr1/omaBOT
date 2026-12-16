//! Lista explícita de ajustes no sensibles que admite config.toml.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[cfg(unix)]
mod account;
#[cfg(unix)]
pub use account::system_account;
mod updates;
pub use updates::UpdateSettings;

pub const DEFAULT_REPLAY_LIMIT: usize = 5000;
pub const DEFAULT_PR_SYNC_SECS: u64 = 300;
pub const DEFAULT_HISTORY_LIMIT: u32 = 100;
pub const DEFAULT_EVENTS_LIMIT: u32 = 500;
const MAX_PR_SYNC_SECS: u64 = 365 * 24 * 60 * 60;
const MAX_FAKE_DELAY_MS: u64 = 60_000;
const MAX_REPLAY_LIMIT: u64 = 50_000;
const MAX_PAGE_LIMIT: u64 = 1_000;
const MAX_FILE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Environment,
    File,
    Default,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Environment => "entorno",
            Self::File => "archivo",
            Self::Default => "valor por defecto",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting<T> {
    pub value: T,
    pub source: Source,
}

pub struct Settings {
    pub updates: UpdateSettings,
    pub turn_limits: TurnLimits,
    pub fake_delay_ms: Setting<u64>,
    pub replay_limit: Setting<usize>,
    pub pr_sync_secs: Setting<u64>,
    pub history_limit: Setting<u32>,
    pub events_limit: Setting<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnLimits {
    pub global: usize,
    pub per_engine: BTreeMap<String, usize>,
}

impl Default for TurnLimits {
    fn default() -> Self {
        Self {
            global: 8,
            per_engine: BTreeMap::new(),
        }
    }
}

impl TurnLimits {
    pub fn for_engine(&self, engine: &str) -> usize {
        self.per_engine.get(engine).copied().unwrap_or(8)
    }
}

#[derive(Default)]
struct FileSettings {
    updates: Option<UpdateSettings>,
    max_concurrent_turns: Option<usize>,
    max_concurrent_turns_by_engine: BTreeMap<String, usize>,
    fake_delay_ms: Option<u64>,
    replay_limit: Option<usize>,
    pr_sync_secs: Option<u64>,
    history_limit: Option<u32>,
    events_limit: Option<u32>,
}

pub fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| {
        dir.join(omabot_proto::paths::instance_name())
            .join("config.toml")
    })
}

impl Settings {
    pub fn load() -> Result<Self, String> {
        let file = match path() {
            Some(path) => read(&path)?,
            None => FileSettings::default(),
        };
        resolve(file, |key| std::env::var_os(key))
    }

    /// Para consumidores que necesitan construir la configuración sin leer del disco.
    pub fn from_env() -> Result<Self, String> {
        resolve(FileSettings::default(), |key| std::env::var_os(key))
    }

    /// Valida el archivo exacto, con las mismas reglas de parseo que `load`.
    pub fn validate_file(path: &Path) -> Result<(), String> {
        let file = open_file(path).map_err(|err| config_io_error(&err, true))?;
        Self::validate_open_file(file)
    }

    /// Valida el archivo ya abierto, sin resolver de nuevo su ruta.
    pub fn validate_open_file(file: File) -> Result<(), String> {
        if !file
            .metadata()
            .map_err(|err| config_io_error(&err, false))?
            .is_file()
        {
            return Err("config.toml: se espera un archivo regular".into());
        }
        let mut text = String::new();
        file.take(MAX_FILE_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|err| config_io_error(&err, false))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err("config.toml: el archivo supera 64 KiB".into());
        }
        let settings = parse(&text)?;
        if !settings.has_any_setting() {
            return Err("config.toml: no contiene ajustes".into());
        }
        resolve(settings, |_| None).map(|_| ())
    }
}

fn read(path: &Path) -> Result<FileSettings, String> {
    let dest = if omabot_proto::paths::has_profile() {
        let Some(dest) = resolve_profile_file(path)? else {
            return Ok(FileSettings::default());
        };
        dest
    } else {
        path.to_owned()
    };
    let read_error = |err| config_io_error(&err, false);
    let file = match open_file(&dest) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(FileSettings::default()),
        Err(err) => return Err(read_error(err)),
    };
    if !file.metadata().map_err(read_error)?.is_file() {
        return Err("config.toml: se espera un archivo regular".into());
    }
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(read_error)?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err("config.toml: el archivo supera 64 KiB".into());
    }
    parse(&text)
}

fn config_io_error(err: &io::Error, validating: bool) -> String {
    match err.kind() {
        io::ErrorKind::PermissionDenied => "No se pudo leer config.toml: faltan permisos; revisa los permisos de lectura del archivo y de sus carpetas".into(),
        io::ErrorKind::InvalidData => "No se pudo leer config.toml: el archivo no contiene texto UTF-8 válido".into(),
        io::ErrorKind::NotFound if validating => "No se encontró config.toml en la ruta indicada; comprueba que el archivo exista".into(),
        _ => "No se pudo leer config.toml por un error de E/S".into(),
    }
}

fn open_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Abrir un FIFO sin escritor se bloquearía antes de poder consultar sus metadatos.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

fn resolve_profile_file(path: &Path) -> Result<Option<PathBuf>, String> {
    let destination = match path.canonicalize() {
        Ok(path) => path,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("No se pudo resolver config.toml del perfil: {err}")),
    };
    let mut bases: Vec<_> = dirs::config_dir().into_iter().collect();
    #[cfg(unix)]
    if let Some(home) = &system_account().home {
        bases.push(home.join(".config"));
        #[cfg(target_os = "macos")]
        bases.push(home.join("Library/Application Support"));
    }
    bases.sort_unstable();
    bases.dedup();
    if aliases_known_config(&destination, &bases, omabot_proto::paths::instance_name()) {
        return Err(
            "config.toml del perfil coincide con el de la instancia habitual o de otro perfil"
                .into(),
        );
    }
    Ok(Some(destination))
}

fn aliases_known_config(destination: &Path, bases: &[PathBuf], namespace: &str) -> bool {
    let matches = |path: PathBuf| path.canonicalize().is_ok_and(|path| path == destination);
    let other_profile =
        |name: &str| name != namespace && omabot_proto::paths::is_profile_namespace(name);
    bases.iter().any(|base| {
        matches(base.join("omabot/config.toml"))
            || base.canonicalize().is_ok_and(|base| {
                destination.strip_prefix(base).is_ok_and(|relative| {
                    relative
                        .file_name()
                        .is_some_and(|name| name == "config.toml")
                        && relative
                            .parent()
                            .and_then(Path::to_str)
                            .is_some_and(other_profile)
                })
            })
            || fs::read_dir(base)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| {
                    entry.file_name().to_str().is_some_and(other_profile)
                        && matches(entry.path().join("config.toml"))
                })
    })
}

fn line(text: &str, position: usize) -> usize {
    1 + text
        .as_bytes()
        .iter()
        .take(position)
        .filter(|&&b| b == b'\n')
        .count()
}

fn parse(text: &str) -> Result<FileSettings, String> {
    // Los mensajes del parser pueden reproducir el valor o la línea completa.
    // No los mostramos: podría haber una credencial en un archivo rechazado.
    let fields: BTreeMap<String, toml::Spanned<toml::Value>> =
        toml::from_str(text).map_err(|err: toml::de::Error| {
            let position = err.span().map_or(0, |span| span.start);
            format!(
                "config.toml, línea {}: sintaxis TOML inválida",
                line(text, position)
            )
        })?;
    let mut file = FileSettings::default();
    for (key, entry) in fields {
        let number = entry
            .get_ref()
            .as_integer()
            .and_then(|n| u64::try_from(n).ok());
        let line = line(text, entry.span().start);
        let context = || format!("config.toml, línea {line}, campo {key}");
        match key.as_str() {
            "updates" => {
                file.updates = UpdateSettings::parse(entry.get_ref())
                    .map_err(|detail| format!("{}: {detail}", context()))?;
            }
            "max_concurrent_turns" => {
                file.max_concurrent_turns = Some(bounded(number, 1, 64, &context())? as usize);
            }
            "max_concurrent_turns_by_engine" => {
                let table = entry
                    .get_ref()
                    .as_table()
                    .ok_or_else(|| format!("{}: se espera una tabla de motores", context()))?;
                for (engine, value) in table {
                    if engine.is_empty()
                        || !engine
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    {
                        return Err(format!("{}: identificador de motor inválido", context()));
                    }
                    let value = value.as_integer().and_then(|n| u64::try_from(n).ok());
                    let limit = bounded(value, 1, 64, &context())?;
                    file.max_concurrent_turns_by_engine
                        .insert(engine.clone(), limit as usize);
                }
            }
            "fake_delay_ms" => {
                file.fake_delay_ms = Some(bounded(number, 0, MAX_FAKE_DELAY_MS, &context())?);
            }
            "replay_limit" => {
                file.replay_limit =
                    Some(bounded(number, 0, MAX_REPLAY_LIMIT, &context())? as usize);
            }
            "history_limit" => {
                file.history_limit = Some(bounded(number, 1, MAX_PAGE_LIMIT, &context())? as u32);
            }
            "events_limit" => {
                file.events_limit = Some(bounded(number, 1, MAX_PAGE_LIMIT, &context())? as u32);
            }
            "pr_sync_secs" => {
                file.pr_sync_secs = Some(sync_interval(
                    number,
                    &format!("config.toml, línea {line}, campo pr_sync_secs"),
                )?);
            }
            _ => {
                return Err(format!(
                    "config.toml, línea {line}: campo no admitido; campos válidos: updates, max_concurrent_turns, max_concurrent_turns_by_engine, fake_delay_ms, replay_limit, pr_sync_secs, history_limit y events_limit. Guarda las claves y credenciales en el llavero, no en config.toml"
                ));
            }
        }
    }
    Ok(file)
}

impl FileSettings {
    fn has_any_setting(&self) -> bool {
        self.updates.is_some()
            || self.max_concurrent_turns.is_some()
            || !self.max_concurrent_turns_by_engine.is_empty()
            || self.fake_delay_ms.is_some()
            || self.replay_limit.is_some()
            || self.pr_sync_secs.is_some()
            || self.history_limit.is_some()
            || self.events_limit.is_some()
    }
}

fn resolve(file: FileSettings, env: impl Fn(&str) -> Option<OsString>) -> Result<Settings, String> {
    let value = |key| env(key).and_then(|s| s.into_string().ok());
    let numeric = |key, min, max| {
        value(key)
            .filter(|v| !v.trim().is_empty())
            .map(|v| bounded(v.trim().parse().ok(), min, max, key))
            .transpose()
    };
    let delay = value("OMABOT_FAKE_DELAY_MS")
        .filter(|v| !v.trim().is_empty())
        .map(|v| {
            bounded(
                v.trim().parse().ok(),
                0,
                MAX_FAKE_DELAY_MS,
                "OMABOT_FAKE_DELAY_MS",
            )
        })
        .transpose()?;
    let replay = numeric("OMABOT_REPLAY_LIMIT", 0, MAX_REPLAY_LIMIT)?.map(|v| v as usize);
    let sync = value("OMABOT_PR_SYNC_SECS")
        .filter(|v| !v.trim().is_empty())
        .map(|v| sync_interval(v.trim().parse().ok(), "OMABOT_PR_SYNC_SECS"))
        .transpose()?;
    Ok(Settings {
        updates: file.updates.unwrap_or_default(),
        turn_limits: TurnLimits {
            global: numeric("OMABOT_MAX_CONCURRENT_TURNS", 1, 64)?
                .map(|n| n as usize)
                .or(file.max_concurrent_turns)
                .unwrap_or_else(|| TurnLimits::default().global),
            per_engine: file.max_concurrent_turns_by_engine,
        },
        fake_delay_ms: pick(delay, file.fake_delay_ms, 0),
        replay_limit: pick(replay, file.replay_limit, DEFAULT_REPLAY_LIMIT),
        pr_sync_secs: pick(sync, file.pr_sync_secs, DEFAULT_PR_SYNC_SECS),
        history_limit: pick(
            numeric("OMABOT_HISTORY_LIMIT", 1, MAX_PAGE_LIMIT)?.map(|v| v as u32),
            file.history_limit,
            DEFAULT_HISTORY_LIMIT,
        ),
        events_limit: pick(
            numeric("OMABOT_EVENTS_LIMIT", 1, MAX_PAGE_LIMIT)?.map(|v| v as u32),
            file.events_limit,
            DEFAULT_EVENTS_LIMIT,
        ),
    })
}

fn bounded(value: Option<u64>, min: u64, max: u64, context: &str) -> Result<u64, String> {
    value
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("{context}: se espera un entero entre {min} y {max}"))
}

fn sync_interval(value: Option<u64>, context: &str) -> Result<u64, String> {
    value
        .filter(|&seconds| seconds <= MAX_PR_SYNC_SECS)
        .ok_or_else(|| {
            format!("{context}: se espera un entero entre 0 y {MAX_PR_SYNC_SECS} (0 = apagado)")
        })
}

fn pick<T>(env: Option<T>, file: Option<T>, default: T) -> Setting<T> {
    let (value, source) = if let Some(value) = env {
        (value, Source::Environment)
    } else if let Some(value) = file {
        (value, Source::File)
    } else {
        (default, Source::Default)
    };
    Setting { value, source }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_limits_resolve_global_and_per_engine() {
        let file =
            parse("max_concurrent_turns = 2\n[max_concurrent_turns_by_engine]\ncodex = 1").unwrap();
        let limits = resolve(file, |key| {
            (key == "OMABOT_MAX_CONCURRENT_TURNS").then(|| "3".into())
        })
        .unwrap()
        .turn_limits;
        assert_eq!(limits.global, 3);
        assert_eq!(limits.for_engine("codex"), 1);
        assert_eq!(limits.for_engine("claude"), 8);
        assert!(parse("max_concurrent_turns_by_engine = { codex = 0 }").is_err());
    }

    #[test]
    fn validation_requires_a_present_file_with_a_concrete_setting() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        for contents in ["", "# solo comentarios\n"] {
            std::fs::write(&path, contents).unwrap();
            assert!(
                Settings::validate_file(&path)
                    .unwrap_err()
                    .contains("no contiene ajustes")
            );
        }
        std::fs::remove_file(&path).unwrap();
        assert!(Settings::validate_file(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn validate_file_rejects_fifo_without_blocking() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        let path_c = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: path_c is a valid, NUL-terminated path in the temporary directory.
        assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);
        let err = Settings::validate_file(&path).unwrap_err();
        assert!(err.contains("archivo regular"), "{err}");
    }

    #[test]
    fn validate_file_reports_invalid_utf8_without_echoing_data() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, [0xff, 0xfe, 0xfd]).unwrap();
        let err = Settings::validate_file(&path).unwrap_err();
        assert!(err.contains("UTF-8 válido"), "{err}");
        assert!(!err.contains("0xff"), "{err}");
    }

    #[test]
    fn validate_file_reports_permissions_when_not_root() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if unsafe { libc::geteuid() } == 0 {
                return;
            }
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("config.toml");
            std::fs::write(&path, "replay_limit = 5").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            let err = Settings::validate_file(&path).unwrap_err();
            assert!(err.contains("permisos de lectura"), "{err}");
        }
    }

    #[test]
    fn resolves_environment_before_file_before_default() {
        let file = parse("fake_delay_ms = 25\nreplay_limit = 5").unwrap();
        let settings = resolve(file, |key| {
            (key == "OMABOT_REPLAY_LIMIT").then(|| "0".into())
        })
        .unwrap();
        assert_eq!(
            (settings.replay_limit.value, settings.replay_limit.source),
            (0, Source::Environment)
        );
        assert_eq!(
            (settings.fake_delay_ms.value, settings.fake_delay_ms.source),
            (25, Source::File)
        );
        assert_eq!(
            (settings.pr_sync_secs.value, settings.pr_sync_secs.source),
            (300, Source::Default)
        );
    }

    #[test]
    fn errors_report_line_without_repeating_untrusted_values_or_keys() {
        for (text, detail) in [
            (
                "fake_delay_ms = 0\nreplay_limit = \"secreto-ficticio\"",
                "campo replay_limit",
            ),
            (
                "fake_delay_ms = 0\nsecreto-ficticio = 42",
                "campo no admitido",
            ),
            (
                "fake_delay_ms = 0\nreplay_limit = secreto-ficticio",
                "sintaxis TOML inválida",
            ),
        ] {
            let err = parse(text).err().unwrap();
            assert!(err.contains("línea 2"), "{err}");
            assert!(err.contains(detail), "{err}");
            assert!(!err.contains("secreto-ficticio"), "{err}");
        }
    }

    #[test]
    fn unknown_field_error_lists_supported_fields_without_leaking_input() {
        let text = "credencial_ficticia = \"valor_secreto_ficticio\"";
        let err = parse(text).err().unwrap();
        assert!(err.contains("campos válidos"), "{err}");
        assert!(err.contains("replay_limit"), "{err}");
        assert!(err.contains("llavero"), "{err}");
        assert!(!err.contains("credencial_ficticia"), "{err}");
        assert!(!err.contains("valor_secreto_ficticio"), "{err}");
    }

    #[test]
    fn limits_reject_out_of_range_file_and_environment() {
        for (field, variable, input) in [
            ("history_limit", "OMABOT_HISTORY_LIMIT", "0"),
            ("events_limit", "OMABOT_EVENTS_LIMIT", "1001"),
            ("fake_delay_ms", "OMABOT_FAKE_DELAY_MS", "60001"),
            ("replay_limit", "OMABOT_REPLAY_LIMIT", "50001"),
        ] {
            let file = format!("{field} = {input}");
            assert!(parse(&file).err().unwrap().contains(field));
            let env = |key: &str| (key == variable).then(|| input.into());
            assert!(
                resolve(FileSettings::default(), env)
                    .err()
                    .unwrap()
                    .contains(variable)
            );
        }
    }

    #[test]
    fn invalid_fake_delay_environment_is_rejected_consistently() {
        for input in ["no-es-numero", "60001"] {
            let err = resolve(FileSettings::default(), |key| {
                (key == "OMABOT_FAKE_DELAY_MS").then(|| input.into())
            })
            .err()
            .unwrap();
            assert!(err.contains("OMABOT_FAKE_DELAY_MS"), "{err}");
        }
    }
}
