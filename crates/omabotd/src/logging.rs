//! Log del daemon (`tracing`): destinos, rotación y redacción de secretos (#22, #73).
//!
//! Un solo suscriptor con un filtro (`RUST_LOG`, por defecto `info`) y hasta tres destinos,
//! que elige `OMABOT_LOG_SINK` (ver `docs/logging.md`):
//!
//! - **stderr**: texto, con colores solo en una terminal.
//! - **archivo**: texto sin colores en `$XDG_STATE_HOME/omabot/logs/`, rotado por día UTC y
//!   por tamaño, con un número máximo de archivos ([`RotatingFile`]).
//! - **journald**: protocolo nativo por datagrama, con `PRIORITY`, `SYSLOG_IDENTIFIER` y cada
//!   campo del evento como campo propio (`OMABOT_<CAMPO>`) ([`JournalLayer`]).
//!
//! Todos los destinos redactan con [`redact::redact_process`] antes de escribir: los patrones
//! de secretos conocidos y los valores exactos de los secretos vivos (llavero, tokens de
//! herramientas, el token de `omabotd mcp`). Así da igual qué módulo, crate o motor emita el
//! evento. El escritor del log nunca emite eventos de `tracing` (se llamaría a sí mismo): sus
//! fallos van a stderr con un aviso fijo, una sola vez.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

use crate::redact;

/// Socket estándar del protocolo nativo de journald.
pub const JOURNAL_SOCKET: &str = "/run/systemd/journal/socket";
/// Identificador con el que aparece en el journal (`journalctl -t omabotd`).
pub const SYSLOG_IDENTIFIER: &str = "omabotd";
/// Tamaño máximo de un archivo de log antes de abrir el siguiente.
pub const DEFAULT_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Archivos de log que se conservan; al pasar de ahí se borran los más antiguos.
pub const DEFAULT_KEEP_FILES: usize = 16;
/// Recorte de cada valor enviado a journald (un datagrama tiene tamaño limitado).
const JOURNAL_MAX_VALUE: usize = 16 * 1024;
/// Archivos por día como mucho (el número va en el nombre con tres cifras).
const MAX_FILES_PER_DAY: u32 = 1000;

/// Qué destinos pide `OMABOT_LOG_SINK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Sin configurar: journald si systemd recoge la salida (`JOURNAL_STREAM`); si no,
    /// stderr y archivo.
    Auto,
    Stderr,
    File,
    Journal,
}

impl Mode {
    /// `None` si el valor no es válido.
    pub fn parse(value: Option<&str>) -> Option<Self> {
        match value.map(str::trim) {
            None | Some("" | "auto") => Some(Self::Auto),
            Some("stderr") => Some(Self::Stderr),
            Some("file") => Some(Self::File),
            Some("journal" | "journald") => Some(Self::Journal),
            Some(_) => None,
        }
    }
}

/// Destinos concretos tras resolver [`Mode::Auto`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    stderr: bool,
    file: bool,
    journal: bool,
}

fn plan(mode: Mode, under_systemd: bool) -> Plan {
    match mode {
        // Bajo systemd stderr ya acaba en el journal: no se duplica.
        Mode::Auto if under_systemd => Plan {
            stderr: false,
            file: false,
            journal: true,
        },
        Mode::Auto => Plan {
            stderr: true,
            file: true,
            journal: false,
        },
        Mode::Stderr => Plan {
            stderr: true,
            file: false,
            journal: false,
        },
        Mode::File => Plan {
            stderr: false,
            file: true,
            journal: false,
        },
        Mode::Journal => Plan {
            stderr: false,
            file: false,
            journal: true,
        },
    }
}

fn env_filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"))
}

/// Algunas trazas de las librerías de red incluyen tramas, URI firmadas y cabeceras.
/// El daemon informa él mismo de los fallos sin esos datos, incluso con RUST_LOG=trace.
struct HideTransport;

impl<S: Subscriber> Layer<S> for HideTransport {
    fn enabled(&self, metadata: &tracing::Metadata<'_>, _: Context<'_, S>) -> bool {
        !matches!(
            metadata.target().split("::").next(),
            Some("tungstenite" | "tokio_tungstenite" | "reqwest" | "hyper" | "hyper_util" | "h2")
        )
    }
}

fn stderr_layer<S>() -> impl Layer<S>
where
    S: Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    // Sin colores si stderr no es una terminal, para que los patrones de asignación
    // (`token=…`) no queden partidos por secuencias ANSI.
    tracing_subscriber::fmt::layer()
        .with_ansi(io::stderr().is_terminal())
        .with_writer(Redacting(io::stderr))
}

/// Directorio de los archivos de log: `$XDG_STATE_HOME/omabot/logs`.
pub fn default_log_dir() -> Option<PathBuf> {
    dirs::state_dir().map(|s| s.join(omabot_proto::paths::instance_name()).join("logs"))
}

/// Instala el suscriptor global del daemon según `OMABOT_LOG_SINK`. Si un destino no se
/// puede abrir, se avisa y se cae a stderr: el daemon nunca se queda sin log ni sin arrancar.
pub fn init() {
    let raw = std::env::var("OMABOT_LOG_SINK").ok();
    let mode = Mode::parse(raw.as_deref());
    let plan = plan(
        mode.unwrap_or(Mode::Auto),
        std::env::var_os("JOURNAL_STREAM").is_some(),
    );
    let mut problems = Vec::new();
    if mode.is_none() {
        problems.push("OMABOT_LOG_SINK no válido (auto, stderr, file o journal); se usa auto");
    }
    let file = if plan.file {
        let opened = default_log_dir().ok_or_else(|| io::Error::other("sin ruta de estado"));
        match opened.and_then(|d| RotatingFile::open(d, DEFAULT_FILE_BYTES, DEFAULT_KEEP_FILES)) {
            Ok(f) => Some(f),
            Err(_) => {
                problems.push("no se pudo abrir el directorio de logs; se usa stderr");
                None
            }
        }
    } else {
        None
    };
    let journal = if plan.journal {
        match JournalLayer::connect(Path::new(JOURNAL_SOCKET)) {
            Ok(j) => Some(j),
            Err(_) => {
                problems.push("journald no disponible; se usa stderr");
                None
            }
        }
    } else {
        None
    };
    let stderr = plan.stderr || (file.is_none() && journal.is_none());
    let _ = SINK.set(SinkStatus {
        valid_setting: mode.is_some(),
        under_systemd: std::env::var_os("JOURNAL_STREAM").is_some(),
        stderr,
        file: file.is_some(),
        journal: journal.is_some(),
        problems: problems.clone(),
    });
    tracing_subscriber::registry()
        .with(HideTransport)
        .with(env_filter())
        .with(stderr.then(stderr_layer))
        .with(file.map(|f| {
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(Redacting(f))
        }))
        .with(journal)
        .init();
    for p in problems {
        tracing::warn!("{p}");
    }
}

/// Destinos que [`init`] abrió de verdad, para `omabot doctor` (#26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkStatus {
    /// `OMABOT_LOG_SINK` tenía un valor válido (o ninguno).
    pub valid_setting: bool,
    /// El daemon corre bajo systemd (`JOURNAL_STREAM`).
    pub under_systemd: bool,
    pub stderr: bool,
    pub file: bool,
    pub journal: bool,
    /// Destinos pedidos que no se pudieron abrir (aviso fijo, sin rutas).
    pub problems: Vec<&'static str>,
}

static SINK: OnceLock<SinkStatus> = OnceLock::new();

/// Destinos del log del proceso. `None` si no se ha llamado a [`init`] (tests, `omabotd mcp`).
pub fn sink_status() -> Option<SinkStatus> {
    SINK.get().cloned()
}

/// Las últimas `n` líneas de los archivos de log de `dir`, de la más antigua a la más
/// reciente (empezando por los archivos más nuevos que hagan falta). Lee como mucho los
/// últimos 4 MiB de cada archivo.
pub fn tail_log_files(dir: &Path, n: usize) -> io::Result<Vec<String>> {
    const MAX_READ: u64 = 4 * 1024 * 1024;
    let mut out: Vec<String> = Vec::new();
    for path in list_log_files(dir)?.iter().rev() {
        if out.len() >= n {
            break;
        }
        let mut f = File::open(path)?;
        let len = f.metadata()?.len();
        let skip = len.saturating_sub(MAX_READ);
        io::Seek::seek(&mut f, io::SeekFrom::Start(skip))?;
        let mut buf = Vec::new();
        io::Read::read_to_end(&mut f, &mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let mut lines: Vec<&str> = text.lines().collect();
        if skip > 0 && !lines.is_empty() {
            // La primera está cortada.
            lines.remove(0);
        }
        let take = (n - out.len()).min(lines.len());
        let mut chunk: Vec<String> = lines[lines.len() - take..]
            .iter()
            .map(|l| (*l).to_owned())
            .collect();
        chunk.append(&mut out);
        out = chunk;
    }
    Ok(out)
}

/// Suscriptor de `omabotd mcp`: solo stderr (stdout es el protocolo) y redactado. Lo lanza
/// un motor, que es quien recoge su stderr; no toca los archivos ni el journal del daemon.
pub fn init_stderr() {
    tracing_subscriber::registry()
        .with(HideTransport)
        .with(env_filter())
        .with(stderr_layer())
        .init();
}

/// Avisa por stderr una sola vez de que un destino ha fallado (sin ruta ni detalle).
fn warn_once(flag: &AtomicBool, what: &str) {
    if !flag.swap(true, Ordering::Relaxed) {
        let _ = writeln!(io::stderr(), "omabotd: {what}");
    }
}

// --- Redacción para destinos de texto ------------------------------------------------------

/// Envuelve un `MakeWriter` para que todo lo escrito salga redactado.
pub struct Redacting<M>(pub M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for Redacting<M> {
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            buf: Vec::new(),
            inner: self.0.make_writer(),
        }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Self::Writer {
        RedactingWriter {
            buf: Vec::new(),
            inner: self.0.make_writer_for(meta),
        }
    }
}

/// Acumula un evento y lo escribe redactado, de una vez, al vaciarse o al soltarse.
pub struct RedactingWriter<W: Write> {
    buf: Vec<u8>,
    inner: W,
}

impl<W: Write> RedactingWriter<W> {
    fn emit(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&self.buf);
        let out = redact::redact_process(&text);
        let res = self.inner.write_all(out.as_bytes());
        self.buf.clear();
        res.and_then(|()| self.inner.flush())
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.emit()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.emit();
    }
}

// --- Archivo rotado ------------------------------------------------------------------------

/// Archivos `omabotd-AAAA-MM-DD-NNN.log` en un directorio privado (0700, archivos 0600).
///
/// - Abre un archivo nuevo al cambiar el día UTC o si la siguiente escritura pasaría de
///   `max_bytes`; nunca reabre uno existente (un reinicio empieza en el siguiente número) ni
///   sigue enlaces simbólicos.
/// - Al abrir uno nuevo borra los más antiguos hasta dejar `keep` (solo los que tienen ese
///   nombre y son archivos normales).
/// - Cada escritura es un evento entero (ver [`Redacting`]); un evento mayor que `max_bytes`
///   se escribe igual en un archivo propio, para no perderlo.
///
/// Es barato de clonar: todos los clones escriben en el mismo archivo.
#[derive(Clone)]
pub struct RotatingFile(Arc<Mutex<RotatingState>>);

struct RotatingState {
    dir: PathBuf,
    max_bytes: u64,
    keep: usize,
    current: Option<Segment>,
    failed: Arc<AtomicBool>,
}

struct Segment {
    day: u64,
    number: u32,
    bytes: u64,
    file: File,
}

impl RotatingFile {
    /// Crea el directorio (y su padre inmediato) con permisos privados si no existen, y
    /// rechaza uno que sea un enlace o lo puedan leer otros.
    pub fn open(dir: PathBuf, max_bytes: u64, keep: usize) -> io::Result<Self> {
        if !dir.is_absolute() || max_bytes == 0 || keep == 0 {
            return Err(io::Error::other("configuración inválida del log"));
        }
        if let Some(parent) = dir.parent() {
            if let Some(grand) = parent.parent() {
                fs::create_dir_all(grand)?;
            }
            private_dir(parent)?;
        }
        private_dir(&dir)?;
        Ok(Self(Arc::new(Mutex::new(RotatingState {
            dir,
            max_bytes,
            keep,
            current: None,
            failed: Arc::new(AtomicBool::new(false)),
        }))))
    }

    #[cfg(test)]
    fn write_at(&self, now: SystemTime, data: &[u8]) -> io::Result<()> {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        state.write_at(now, data)
    }
}

fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.file_type().is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::other("directorio de logs no privado"));
    }
    Ok(())
}

impl RotatingState {
    fn write_at(&mut self, now: SystemTime, data: &[u8]) -> io::Result<()> {
        let secs = now
            .duration_since(UNIX_EPOCH)
            .map_err(|_| io::Error::other("reloj fuera de rango"))?
            .as_secs();
        let day = secs / 86_400;
        let len = data.len() as u64;
        if let Some(seg) = self.current.as_mut()
            && seg.day == day
            && (seg.bytes == 0 || seg.bytes.saturating_add(len) <= self.max_bytes)
        {
            if let Err(e) = seg.file.write_all(data) {
                // Si la escritura fue parcial, no se escribe nada más debajo.
                self.current = None;
                return Err(e);
            }
            seg.bytes += len;
            return Ok(());
        }
        let first = self
            .current
            .as_ref()
            .filter(|s| s.day == day)
            .map_or(0, |s| s.number + 1);
        self.current = None;
        let mut seg = self.create_segment(day, first)?;
        self.prune();
        seg.file.write_all(data)?;
        seg.bytes = len;
        self.current = Some(seg);
        Ok(())
    }

    fn create_segment(&self, day: u64, first: u32) -> io::Result<Segment> {
        let date = civil_date(day);
        for number in first..MAX_FILES_PER_DAY {
            let path = self.dir.join(format!("omabotd-{date}-{number:03}.log"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(file) => {
                    return Ok(Segment {
                        day,
                        number,
                        bytes: 0,
                        file,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other(
            "límite diario de archivos de log alcanzado",
        ))
    }

    /// Borra los archivos de log más antiguos hasta dejar `keep` (incluido el recién abierto).
    fn prune(&self) {
        let Ok(mut logs) = list_log_files(&self.dir) else {
            return;
        };
        if logs.len() <= self.keep {
            return;
        }
        let excess = logs.len() - self.keep;
        for path in logs.drain(..excess) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Archivos de log de `dir` (nombre `omabotd-AAAA-MM-DD-NNN.log`, archivos normales), del más
/// antiguo al más reciente.
pub fn list_log_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut logs: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|e| is_log_name(&e.file_name().to_string_lossy()))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    logs.sort();
    Ok(logs)
}

fn is_log_name(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("omabotd-")
        .and_then(|r| r.strip_suffix(".log"))
    else {
        return false;
    };
    // AAAA-MM-DD-NNN
    rest.len() == 14
        && rest.char_indices().all(|(i, c)| match i {
            4 | 7 | 10 => c == '-',
            _ => c.is_ascii_digit(),
        })
}

/// Fecha civil (proléptica gregoriana, UTC) de un día contado desde 1970-01-01.
fn civil_date(days: u64) -> String {
    // Algoritmo de días a fecha civil de Howard Hinnant.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

impl<'a> MakeWriter<'a> for RotatingFile {
    type Writer = RotatingWriter<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingWriter(self)
    }
}

/// Escritor de un evento hacia [`RotatingFile`].
pub struct RotatingWriter<'a>(&'a RotatingFile);

impl Write for RotatingWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut state = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(e) = state.write_at(SystemTime::now(), data) {
            warn_once(&state.failed, "no se pudo escribir el archivo de log");
            return Err(e);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// --- journald ------------------------------------------------------------------------------

/// Capa que manda cada evento a journald por el protocolo nativo
/// (<https://systemd.io/JOURNAL_NATIVE_PROTOCOL/>), sin dependencias nuevas.
///
/// Campos: `MESSAGE` (el mensaje y los campos `k=v`, como en stderr), `PRIORITY` (según el
/// nivel), `SYSLOG_IDENTIFIER=omabotd`, `OMABOT_TARGET` (el módulo) y un `OMABOT_<CAMPO>`
/// por cada campo del evento. Todo valor pasa por la redacción antes de salir. Los valores se
/// recortan a 16 KiB para que el datagrama quepa; si aun así falla el envío, el evento se
/// pierde y se avisa una vez por stderr (el daemon no se bloquea esperando al journal).
pub struct JournalLayer {
    socket: UnixDatagram,
    failed: AtomicBool,
}

impl JournalLayer {
    /// Conecta con el socket de journald (o con uno de prueba).
    pub fn connect(path: &Path) -> io::Result<Self> {
        let socket = UnixDatagram::unbound()?;
        socket.set_nonblocking(true)?;
        socket.connect(path)?;
        Ok(Self {
            socket,
            failed: AtomicBool::new(false),
        })
    }
}

/// Prioridad syslog de cada nivel.
fn priority(level: Level) -> u8 {
    match level {
        Level::ERROR => 3,
        Level::WARN => 4,
        Level::INFO => 6,
        Level::DEBUG | Level::TRACE => 7,
    }
}

/// Nombre de campo válido para journald: `[A-Z0-9_]`, con prefijo `OMABOT_`.
fn journal_field_name(name: &str) -> String {
    let mut out = String::from("OMABOT_");
    for c in name.chars() {
        out.push(if c.is_ascii_alphanumeric() {
            c.to_ascii_uppercase()
        } else {
            '_'
        });
    }
    out
}

/// Recoge el mensaje y los campos de un evento como texto.
#[derive(Default)]
struct Fields {
    message: String,
    fields: BTreeMap<&'static str, String>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_owned();
        } else {
            self.fields.insert(field.name(), value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let text = format!("{value:?}");
        if field.name() == "message" {
            self.message = text;
        } else {
            self.fields.insert(field.name(), text);
        }
    }
}

/// Redacta el valor de un campo con su nombre delante, para que las reglas de asignación
/// (`api_key=…`) lo reconozcan aunque el valor no tenga forma de token.
fn redact_field(name: &str, value: &str) -> String {
    let pair = format!("{name}={value}");
    let red = redact::redact_process(&pair);
    match red.strip_prefix(&format!("{name}=")) {
        Some(v) => v.to_owned(),
        None => redact::MARK.to_owned(),
    }
}

/// Añade `NOMBRE=valor` al datagrama, en la forma binaria si el valor tiene saltos de línea.
fn push_field(out: &mut Vec<u8>, name: &str, value: &str) {
    let (value, _) = redact::clip(value, JOURNAL_MAX_VALUE);
    out.extend_from_slice(name.as_bytes());
    if value.contains('\n') {
        out.push(b'\n');
        out.extend_from_slice(&(value.len() as u64).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    } else {
        out.push(b'=');
        out.extend_from_slice(value.as_bytes());
    }
    out.push(b'\n');
}

/// Datagrama de journald de un evento, ya redactado.
fn journal_payload(level: Level, target: &str, fields: &Fields) -> Vec<u8> {
    let mut message = redact::redact_process(&fields.message).into_owned();
    let redacted: Vec<(&str, String)> = fields
        .fields
        .iter()
        .map(|(k, v)| (*k, redact_field(k, v)))
        .collect();
    for (k, v) in &redacted {
        let _ = write!(message, " {k}={v}");
    }
    let mut out = Vec::new();
    push_field(&mut out, "MESSAGE", message.trim_start());
    push_field(&mut out, "PRIORITY", &priority(level).to_string());
    push_field(&mut out, "SYSLOG_IDENTIFIER", SYSLOG_IDENTIFIER);
    push_field(&mut out, "OMABOT_TARGET", target);
    for (k, v) in &redacted {
        push_field(&mut out, &journal_field_name(k), v);
    }
    out
}

impl<S: Subscriber> Layer<S> for JournalLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let meta = event.metadata();
        let payload = journal_payload(*meta.level(), meta.target(), &fields);
        if self.socket.send(&payload).is_err() {
            warn_once(&self.failed, "journald rechazó un registro del log");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    use super::*;
    use crate::hub::Hub;

    /// Destino del log en memoria.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn capture(f: impl FnOnce()) -> String {
        let out = Shared::default();
        let sink = out.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(Redacting(move || sink.clone()))
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        let bytes = out.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn verbose_transport_does_not_log_frames_or_signed_uris() {
        let out = Shared::default();
        let sink = out.clone();
        let subscriber = tracing_subscriber::registry().with(HideTransport).with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || sink.clone()),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "tungstenite::protocol", "trama privada");
            tracing::debug!(target: "hyper::client", "ruta firmada");
            tracing::info!("fallo saneado");
        });
        let log = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        assert!(log.contains("fallo saneado"));
        assert!(!log.contains("trama privada") && !log.contains("ruta firmada"));
    }

    fn fake_token() -> &'static str {
        concat!("gh", "p_", "abcabcabcabcabcabcabcabcabcabc")
    }

    /// Un token falso (de baja entropía) en un `warn!` no llega al log.
    #[test]
    fn fake_token_in_warn_is_redacted() {
        let fake = fake_token();
        let log = capture(|| {
            tracing::warn!("la forja respondió 401 con {fake}");
            tracing::warn!(api_key = %"aaaabbbbccccdddd", "campo estructurado");
        });
        assert!(
            log.contains("la forja respondió 401 con [redactado]"),
            "{log}"
        );
        assert!(!log.contains(fake), "{log}");
        assert!(!log.contains("aaaabbbbccccdddd"), "{log}");
        assert!(log.contains("campo estructurado"), "{log}");
    }

    /// Los secretos vivos de un hub (llavero y tokens de herramientas) y el del proceso se
    /// redactan tal cual, aunque no tengan forma de token.
    #[test]
    fn live_secrets_are_redacted_in_log() {
        let hub = Hub::for_tests();
        hub.timeline.remember_secret("valor-del-llavero-de-prueba");
        let bot = hub.test_bot("Pixel", &[omabot_proto::CAP_OMABOT_PING]);
        let session = hub.tools.open_session(&bot).unwrap();
        let tool_token = session.server().env[0].1.clone();
        redact::remember_process_secret("secreto-del-proceso-de-prueba");
        let log = capture(|| {
            tracing::warn!("llavero: valor-del-llavero-de-prueba");
            tracing::info!("herramienta: {tool_token}");
            tracing::debug!(valor = "secreto-del-proceso-de-prueba", "proceso");
        });
        assert!(!log.contains("valor-del-llavero-de-prueba"), "{log}");
        assert!(!log.contains(&tool_token), "{log}");
        assert!(!log.contains("secreto-del-proceso-de-prueba"), "{log}");
        assert_eq!(log.matches(redact::MARK).count(), 3, "{log}");

        // Un hub que se suelta deja de aportar secretos.
        drop(session);
        drop(hub);
        let log = (0..100)
            .find_map(|_| {
                let log = capture(|| tracing::warn!("llavero: valor-del-llavero-de-prueba"));
                if log.contains("valor-del-llavero-de-prueba") {
                    Some(log)
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    None
                }
            })
            .expect("el hub debe dejar de aportar secretos en un plazo corto");
        assert!(log.contains("valor-del-llavero-de-prueba"), "{log}");
    }

    #[test]
    fn modes_and_auto_plan() {
        assert_eq!(Mode::parse(None), Some(Mode::Auto));
        assert_eq!(Mode::parse(Some("")), Some(Mode::Auto));
        assert_eq!(Mode::parse(Some("file")), Some(Mode::File));
        assert_eq!(Mode::parse(Some("journald")), Some(Mode::Journal));
        assert_eq!(Mode::parse(Some("syslog")), None);
        let systemd = plan(Mode::Auto, true);
        assert!(systemd.journal && !systemd.stderr && !systemd.file);
        let terminal = plan(Mode::Auto, false);
        assert!(!terminal.journal && terminal.stderr && terminal.file);
        assert_eq!(plan(Mode::Stderr, true), plan(Mode::Stderr, false));
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(civil_date(20_791), "2026-12-04");
        assert!(is_log_name("omabotd-2026-12-04-000.log"));
        assert!(!is_log_name("omabotd-2026-12-04.log"));
        assert!(!is_log_name("otra-cosa.log"));
    }

    fn at(day: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(86_400 * day + 60)
    }

    fn names(dir: &Path) -> Vec<String> {
        list_log_files(dir)
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    /// Rota por tamaño y al cambiar el día UTC, con archivos privados.
    #[test]
    fn rotates_by_size_and_day() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("omabot/logs");
        let log = RotatingFile::open(dir.clone(), 100, 50).unwrap();
        for _ in 0..5 {
            log.write_at(at(20_791), &[b'x'; 40]).unwrap();
        }
        // 40+40 caben en 100; el tercero abre otro archivo.
        assert_eq!(
            names(&dir),
            [
                "omabotd-2026-12-04-000.log",
                "omabotd-2026-12-04-001.log",
                "omabotd-2026-12-04-002.log",
            ]
        );
        log.write_at(at(20_792), b"otro dia\n").unwrap();
        assert_eq!(names(&dir).last().unwrap(), "omabotd-2026-12-05-000.log");
        for p in list_log_files(&dir).unwrap() {
            assert!(fs::metadata(&p).unwrap().len() <= 100);
            assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o077, 0);
        }
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
        // Un evento mayor que el límite no se pierde: va a un archivo propio.
        log.write_at(at(20_792), &[b'y'; 300]).unwrap();
        let last = list_log_files(&dir).unwrap().pop().unwrap();
        assert_eq!(fs::metadata(last).unwrap().len(), 300);
    }

    /// Conserva solo los `keep` más recientes y no toca otros archivos del directorio.
    #[test]
    fn tails_across_rotated_files_for_bug_reports() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("omabotd-2026-12-03-000.log"), "a\nb\nc\n").unwrap();
        fs::write(dir.join("omabotd-2026-12-04-000.log"), "d\ne\n").unwrap();
        fs::write(dir.join("otro.log"), "x\n").unwrap();
        assert_eq!(tail_log_files(dir, 3).unwrap(), ["c", "d", "e"]);
        assert_eq!(tail_log_files(dir, 10).unwrap().len(), 5);
        assert!(tail_log_files(&dir.join("no"), 3).is_err());
    }

    #[test]
    fn keeps_only_the_newest_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("omabot/logs");
        let log = RotatingFile::open(dir.clone(), 10, 3).unwrap();
        fs::write(dir.join("notas.txt"), b"ajeno").unwrap();
        for day in 0..6 {
            log.write_at(at(20_790 + day), b"linea\n").unwrap();
        }
        assert_eq!(
            names(&dir),
            [
                "omabotd-2026-12-06-000.log",
                "omabotd-2026-12-07-000.log",
                "omabotd-2026-12-08-000.log",
            ]
        );
        assert!(dir.join("notas.txt").exists());
    }

    /// Un reinicio no reabre archivos existentes ni sigue enlaces; un directorio enlazado o
    /// legible por otros se rechaza.
    #[test]
    fn restarts_never_reopen_or_follow_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("omabot/logs");
        let outside = tmp.path().join("intocable");
        fs::write(&outside, b"fixture").unwrap();
        RotatingFile::open(dir.clone(), 1000, 10)
            .unwrap()
            .write_at(at(20_791), b"primero\n")
            .unwrap();
        symlink(&outside, dir.join("omabotd-2026-12-04-001.log")).unwrap();
        RotatingFile::open(dir.clone(), 1000, 10)
            .unwrap()
            .write_at(at(20_791), b"segundo\n")
            .unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"fixture");
        assert_eq!(
            fs::read(dir.join("omabotd-2026-12-04-000.log")).unwrap(),
            b"primero\n"
        );
        assert_eq!(
            fs::read(dir.join("omabotd-2026-12-04-002.log")).unwrap(),
            b"segundo\n"
        );

        let linked = tmp.path().join("enlazado");
        symlink(&dir, &linked).unwrap();
        assert!(RotatingFile::open(linked, 1000, 10).is_err());
        let open = tmp.path().join("abierto/logs");
        fs::create_dir_all(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(RotatingFile::open(open, 1000, 10).is_err());
    }

    /// De extremo a extremo: un token falso emitido por `tracing` no llega al archivo.
    #[test]
    fn file_sink_redacts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("omabot/logs");
        let file = RotatingFile::open(dir.clone(), DEFAULT_FILE_BYTES, 4).unwrap();
        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(Redacting(file)),
        );
        let fake = fake_token();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(event = "daemon_failed", "fallo con {fake}");
            tracing::info!(password = "hunter2-hunter2", "otro");
        });
        let path = list_log_files(&dir).unwrap().pop().unwrap();
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("fallo con [redactado]"), "{text}");
        assert!(text.contains("event=\"daemon_failed\""), "{text}");
        assert!(!text.contains(fake), "{text}");
        assert!(!text.contains("hunter2-hunter2"), "{text}");
    }

    /// Decodifica un datagrama del protocolo nativo (formas `K=v` y binaria).
    fn parse_journal(mut data: &[u8]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        while !data.is_empty() {
            let nl = data.iter().position(|b| *b == b'\n').unwrap();
            let line = &data[..nl];
            if let Some(eq) = line.iter().position(|b| *b == b'=') {
                out.insert(
                    String::from_utf8(line[..eq].to_vec()).unwrap(),
                    String::from_utf8(line[eq + 1..].to_vec()).unwrap(),
                );
                data = &data[nl + 1..];
            } else {
                let name = String::from_utf8(line.to_vec()).unwrap();
                let rest = &data[nl + 1..];
                let len = u64::from_le_bytes(rest[..8].try_into().unwrap()) as usize;
                let value = String::from_utf8(rest[8..8 + len].to_vec()).unwrap();
                assert_eq!(rest[8 + len], b'\n');
                out.insert(name, value);
                data = &rest[8 + len + 1..];
            }
        }
        out
    }

    /// journald recibe campos estructurados, con la prioridad del nivel, y redactados: en el
    /// mensaje y en cada campo propio (con un socket local en lugar del de systemd).
    #[test]
    fn journal_records_are_structured_and_redacted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("journal.sock");
        let reader = UnixDatagram::bind(&path).unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let layer = JournalLayer::connect(&path).unwrap();
        let subscriber = tracing_subscriber::registry().with(layer);
        let fake = fake_token();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(
                event = "daemon_failed",
                api_key = %"aaaabbbbccccdddd",
                "fallo con {fake}\nsegunda línea"
            );
            tracing::info!(version = "0.0.1", "arrancando omabotd");
        });
        let mut buf = vec![0; 64 * 1024];
        let n = reader.recv(&mut buf).unwrap();
        let first = parse_journal(&buf[..n]);
        let raw = String::from_utf8_lossy(&buf[..n]);
        assert!(!raw.contains(fake), "{raw}");
        assert!(!raw.contains("aaaabbbbccccdddd"), "{raw}");
        assert_eq!(first["PRIORITY"], "4");
        assert_eq!(first["SYSLOG_IDENTIFIER"], "omabotd");
        assert_eq!(first["OMABOT_EVENT"], "daemon_failed");
        assert_eq!(first["OMABOT_API_KEY"], redact::MARK);
        assert!(first["OMABOT_TARGET"].starts_with("omabotd"));
        assert!(
            first["MESSAGE"].starts_with("fallo con [redactado]\nsegunda línea"),
            "{first:?}"
        );
        assert!(first.keys().all(|k| !k.starts_with('_')));

        let n = reader.recv(&mut buf).unwrap();
        let second = parse_journal(&buf[..n]);
        assert_eq!(second["PRIORITY"], "6");
        assert_eq!(second["OMABOT_VERSION"], "0.0.1");
        assert_eq!(second["MESSAGE"], "arrancando omabotd version=0.0.1");
    }

    #[test]
    fn journal_field_names_are_valid() {
        assert_eq!(journal_field_name("event"), "OMABOT_EVENT");
        assert_eq!(journal_field_name("bot.id"), "OMABOT_BOT_ID");
        assert_eq!(priority(Level::ERROR), 3);
        assert_eq!(priority(Level::TRACE), 7);
    }

    /// Comprobación con el journald real: `cargo test -p omabotd -- --ignored journald_real`
    /// en una sesión con systemd. Manda un registro con una marca única y lo busca con
    /// `journalctl`.
    #[test]
    #[ignore = "necesita journald y journalctl en la sesión"]
    fn journald_real_receives_records() {
        let mark = format!("omabot-prueba-{}", std::process::id());
        let layer = JournalLayer::connect(Path::new(JOURNAL_SOCKET)).unwrap();
        let subscriber = tracing_subscriber::registry().with(layer);
        let fake = fake_token();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(prueba = %mark, "registro de prueba {fake}");
        });
        let mut found = String::new();
        for _ in 0..20 {
            let out = std::process::Command::new("journalctl")
                .args(["-t", SYSLOG_IDENTIFIER, "-o", "json", "--since", "-1min"])
                .arg(format!("OMABOT_PRUEBA={mark}"))
                .output()
                .unwrap();
            found = String::from_utf8_lossy(&out.stdout).into_owned();
            if !found.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(found.contains("\"PRIORITY\":\"6\""), "{found}");
        assert!(found.contains("registro de prueba [redactado]"), "{found}");
        assert!(!found.contains(fake), "{found}");
    }
}
