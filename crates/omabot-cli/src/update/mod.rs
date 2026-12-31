//! Contrato v1 de `actualizar --comprobar --json`. Una línea JSON en stdout
//! con schema, type=result, status, message y can_install (solo available
//! en la instancia predeterminada permite ofrecer la instalación).
//! Salida 0: up_to_date, available o unknown_revision. Incluye installed y
//! candidate {version, sha} y origin {channel, url, branch}. Solo el SHA
//! instalado puede ser null. La app solo avisa en available.
//! Salida 1: error sin identidades. Interpretar status, nunca message.
//! La comprobación no pide espera, no compila y no abre el socket.
//!
//! --si --canal development --url URL --rama RAMA --sha SHA --json
//! emite JSON por línea. Cada operación tiene operation_id (UUID), cero
//! o más progress con stage (waiting, installing, restarting) y un result.
//! --resultado [UUID] --json recupera el último resultado del perfil con
//! el mismo código de salida. --cancelar UUID solicita cancelar en espera.
//! restarting indica que se está comprobando el reinicio.
//! Con available, `blocked` (no_service o incomplete_service) dice que esta
//! instalación no se puede actualizar así: can_install es false y message lo explica.
//! Errores de perfil, compilación y daemon antiguo usan install_error
//! con reason para conservar los estados terminales del escritorio.

pub mod build;
pub mod identity;
pub mod install;
#[cfg(unix)]
pub mod source;

use identity::BuildIdentity;
use install::Stage;
use omabot_config::{Settings, UpdateSettings};
use rustix::fs::{AtFlags, Mode as ModeBits, OFlags, mkdirat, openat, renameat, statat, unlinkat};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;

type OperationId = omabot_proto::MessageId;

#[derive(Debug, PartialEq)]
struct Target {
    origin: UpdateSettings,
    sha: String,
}

struct Candidate<R> {
    target: Target,
    version: String,
    revision: R,
}

fn query() -> Result<Candidate<source::Revision>, Failure> {
    let origin = Settings::load().map_err(|_| CONFIG)?.updates;
    from_revision(source::query(&origin))
}

fn from_revision(
    result: io::Result<source::Revision>,
) -> Result<Candidate<source::Revision>, Failure> {
    let revision = result.map_err(|_| SOURCE)?;
    Ok(Candidate {
        target: Target {
            origin: revision.origin().clone(),
            sha: revision.sha().into(),
        },
        version: revision.version().into(),
        revision,
    })
}

type Status = (&'static str, &'static str);
type Failure = Status;
const CONFIG: Failure = ("config_error", "Revisa la configuración de omaBOT.");
const SOURCE: Failure = (
    "source_error",
    "No se pudo consultar la revisión del canal.",
);
const PROFILE: Failure = (
    "profile_error",
    "Se requiere la instalación del servicio predeterminado de omaBOT.",
);
const BUILD: Failure = ("build_error", "No se pudo preparar la actualización.");
const LEGACY: Failure = (
    "unsupported_daemon",
    "El daemon no admite la espera segura. Deja terminar los encargos y actualiza manualmente una vez. Si ya usas una versión reciente, ejecuta `omabot doctor`.",
);
const CONSENT: Failure = (
    "consent_required",
    "Confirma el canal, URL, rama y SHA completo de la comprobación.",
);

enum Mode {
    Check,
    Interactive,
    Confirm(Target),
    Recover(Option<OperationId>),
    Cancel(OperationId),
}

fn parse(args: &[String]) -> Result<Mode, Failure> {
    let mut args: Vec<_> = args.iter().map(String::as_str).collect();
    let json = args.iter().position(|a| *a == "--json");
    if let Some(i) = json {
        args.remove(i);
    }
    let id = |s: &str| s.parse().map_err(|_| ("usage", "Se requiere un UUID."));
    match args.as_slice() {
        ["--comprobar"] => Ok(Mode::Check),
        ["--resultado"] => Ok(Mode::Recover(None)),
        ["--resultado", value] => Ok(Mode::Recover(Some(id(value)?))),
        ["--cancelar", value] => Ok(Mode::Cancel(id(value)?)),
        [] if json.is_none() => Ok(Mode::Interactive),
        [] => Err(CONSENT),
        [
            "--si",
            "--canal",
            "development",
            "--url",
            url,
            "--rama",
            branch,
            "--sha",
            sha,
        ] if matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Mode::Confirm(Target {
                origin: UpdateSettings {
                    channel: "development",
                    url: url.to_string(),
                    branch: branch.to_string(),
                    ..UpdateSettings::default()
                },
                sha: sha.to_string(),
            }))
        }
        ["--si", ..] => Err(CONSENT),
        _ => Err((
            "usage",
            "Consulta el uso de omabot actualizar en omabot help.",
        )),
    }
}

fn check<R>(installed: BuildIdentity<'_>, candidate: Candidate<R>) -> Value {
    let target = &candidate.target;
    let current = installed.sha == Some(target.sha.as_str());

    let remote = BuildIdentity {
        version: &candidate.version,
        sha: Some(&target.sha),
    };
    let (status, message) = match installed.sha {
        None => ("unknown_revision", "Revisión instalada desconocida"),
        Some(_) if current => ("up_to_date", "Ya está al día"),
        Some(_) => ("available", "Hay una actualización"),
    };
    let origin = &target.origin;
    json!({
        "schema": 1, "type": "result", "status": status,
        "message": format!("{message}. Instalada: {installed}. Candidata: {remote}."),
        "installed": {"version": installed.version, "sha": installed.sha},
        "candidate": {"version": remote.version, "sha": remote.sha},
        "origin": {"channel": origin.channel, "url": origin.url, "branch": origin.branch},
        "can_install": status == "available" && !omabot_proto::paths::has_profile(),
    })
}

/// Por qué el instalador rechazaría esta instalación, sabido sin descargar ni compilar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Blocked {
    /// Sin la unidad de usuario: solo se actualiza un servicio en marcha.
    NoService,
    /// La unidad no lleva la identidad que solo pone el instalador completo (#1631).
    IncompleteService,
}

impl Blocked {
    /// `config` es la carpeta de configuración de la persona. Si no se puede leer la unidad, no
    /// se afirma nada: el instalador hará su propia comprobación.
    fn find(config: &Path) -> Option<Self> {
        let unit = config.join("systemd/user/omabotd.service");
        match fs::read_to_string(unit) {
            Ok(text) => {
                let identified = text
                    .lines()
                    .filter_map(|line| line.strip_prefix("Environment=OMABOT_INSTALLATION_ID="))
                    .any(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
                (!identified).then_some(Self::IncompleteService)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Some(Self::NoService),
            Err(_) => None,
        }
    }

    /// La de esta cuenta. Los perfiles con nombre ya no admiten la instalación.
    fn current() -> Option<Self> {
        if omabot_proto::paths::has_profile() {
            return None;
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| omabot_proto::paths::home_dir().map(|home| home.join(".config")))?;
        Self::find(&config)
    }

    fn explain(self, mut offer: Value) -> Value {
        if offer["status"] != "available" {
            return offer;
        }
        let (code, why) = match self {
            Self::NoService => (
                "no_service",
                "Esta copia no se puede actualizar sola: no tiene instalado el servicio de \
                 omaBOT. Usa el instalador completo de la versión nueva, que conserva tus bots y \
                 conversaciones. Pasos en docs/instalar.md, «Si tu instalación no se puede \
                 actualizar».",
            ),
            Self::IncompleteService => (
                "incomplete_service",
                "Esta copia no se puede actualizar sola: su servicio se añadió a mano, sin el \
                 instalador completo. Hay que pasar una vez por el instalador completo, que \
                 conserva tus bots y conversaciones. Pasos en docs/instalar.md, «Si tu \
                 instalación no se puede actualizar».",
            ),
        };
        let message = format!("{} {why}", offer["message"].as_str().unwrap_or_default());
        offer["message"] = json!(message);
        offer["can_install"] = json!(false);
        offer["blocked"] = json!(code);
        offer
    }
}

fn check_here(candidate: Candidate<source::Revision>) -> Value {
    let offer = check(BuildIdentity::current(), candidate);
    match Blocked::current() {
        Some(blocked) => blocked.explain(offer),
        None => offer,
    }
}

fn result_line(outcome: Result<Value, Failure>) -> (ExitCode, Value) {
    match outcome {
        Ok(value) => (ExitCode::SUCCESS, value),
        Err((status, message)) => (
            ExitCode::FAILURE,
            json!({
                "schema": 1, "type": "result", "status": status,
                "message": message, "can_install": false,
            }),
        ),
    }
}

const STORAGE: Failure = (
    "state_error",
    "No se pudo acceder al estado de actualización.",
);
const MISSING: Failure = ("no_result", "No hay resultado para esa operación.");
const BUSY: Failure = ("busy", "Hay una actualización en curso.");
const CHANGED: Failure = (
    "target_changed",
    "Cambió el origen o la revisión. Vuelve a comprobar y confirmar.",
);
const CANCELLED: Failure = ("cancelled", "Actualización cancelada.");
const INTERRUPTED: Failure = (
    "interrupted",
    "La operación terminó sin registrar el resultado. Comprueba la revisión.",
);
const INSTALLED: Status = ("installed", "Actualización instalada.");
const CURRENT: Status = ("up_to_date", "Ya está al día.");
const INSTALL_ERROR: Failure = ("install_error", "No se pudo instalar la actualización.");

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    operation_id: OperationId,
    status: String,
}

impl Record {
    fn line(&self) -> Result<(ExitCode, Value), Failure> {
        // Nunca reproducir texto arbitrario del disco en la terminal o la app.
        let (status, message) = [
            CONFIG,
            SOURCE,
            ("install_disabled", "La instalación estaba deshabilitada."),
            PROFILE,
            BUILD,
            LEGACY,
            CHANGED,
            CANCELLED,
            INTERRUPTED,
            INSTALLED,
            CURRENT,
            INSTALL_ERROR,
            STORAGE,
        ]
        .into_iter()
        .find(|(status, _)| *status == self.status)
        .ok_or(STORAGE)?;
        let code = if matches!(status, "installed" | "up_to_date") {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
        let mut line = json!({
            "schema": 1, "type": "result", "operation_id": self.operation_id,
            "status": status, "message": message, "can_install": false,
        });
        if [PROFILE, BUILD, LEGACY].contains(&(status, message)) {
            line["reason"] = json!(status);
            line["status"] = json!(INSTALL_ERROR.0);
        }
        Ok((code, line))
    }

    fn save(&self, dir: &File) -> io::Result<()> {
        let tmp = format!("{}.tmp", self.operation_id);
        let mut file = create_new(dir, &tmp)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        renameat(dir, tmp.as_str(), dir, "result.json")?;
        dir.sync_all()
    }
}

// Resolver cada componente desde el descriptor anterior. Un cambio posterior
// de nombre o de enlace no redirige el bloqueo, el resultado ni la espera.
fn open_state(base: &Path, profile: &str) -> Result<File, Failure> {
    use std::path::Component;

    if !base.is_absolute() {
        return Err(STORAGE);
    }
    let mut dir = File::open("/").map_err(|_| STORAGE)?;
    let system_uid = dir.metadata().map_err(|_| STORAGE)?.uid();
    // NOFOLLOW protege cada componente. El descriptor final necesita RDONLY para
    // sync_all al publicar el resultado; O_PATH daría EBADF y no es portable.
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    // SAFETY: geteuid no recibe argumentos ni requiere precondiciones.
    let uid = unsafe { libc::geteuid() };
    let private_path = Path::new(profile).join("updates");
    let components = base
        .components()
        .map(|c| (c, false))
        .chain(private_path.components().map(|c| (c, true)));
    for (component, private) in components {
        let name = match component {
            Component::RootDir if !private => continue,
            Component::Normal(name) => name,
            _ => return Err(STORAGE),
        };
        let open = || openat(&dir, name, flags, ModeBits::empty());
        let next = match open() {
            Err(Errno::NOENT) => {
                match mkdirat(&dir, name, ModeBits::from_raw_mode(0o700)) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(_) => return Err(STORAGE),
                }
                open()
            }
            result => result,
        };
        dir = File::from(next.map_err(|_| STORAGE)?);
        let meta = dir.metadata().map_err(|_| STORAGE)?;
        if (meta.uid() != uid && (private || meta.uid() != system_uid))
            || (meta.mode() & 0o022 != 0 && (private || meta.mode() & 0o1000 == 0))
        {
            return Err(STORAGE);
        }
    }
    Ok(dir)
}

fn create_new(dir: &File, name: &str) -> io::Result<File> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    Ok(File::from(openat(
        dir,
        name,
        flags,
        ModeBits::from_raw_mode(0o600),
    )?))
}

// NOFOLLOW no impide que dos perfiles compartan un enlace físico.
fn state_metadata(file: &File) -> Result<fs::Metadata, Failure> {
    let meta = file.metadata().map_err(|_| STORAGE)?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(STORAGE);
    }
    Ok(meta)
}

struct UpdateLock(File);

impl Drop for UpdateLock {
    fn drop(&mut self) {
        // El cierre por sí solo no libera el cerrojo si otro proceso heredó el descriptor.
        let _ = self.0.unlock();
    }
}

fn lock(dir: &File) -> Result<UpdateLock, Failure> {
    let flags =
        OFlags::WRONLY | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(
        openat(dir, "update.lock", flags, ModeBits::from_raw_mode(0o600)).map_err(|_| STORAGE)?,
    );
    state_metadata(&file)?;
    file.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => BUSY,
        fs::TryLockError::Error(_) => STORAGE,
    })?;
    Ok(UpdateLock(file))
}

fn read_record(dir: &File, expected: Option<OperationId>) -> Result<Record, Failure> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = File::from(
        openat(dir, "result.json", flags, ModeBits::empty()).map_err(|error| match error {
            Errno::NOENT => MISSING,
            _ => STORAGE,
        })?,
    );
    if state_metadata(&file)?.len() > 1024 {
        return Err(STORAGE);
    }
    let record: Record = serde_json::from_reader(io::BufReader::new(file)).map_err(|_| STORAGE)?;
    if expected.is_some_and(|id| id != record.operation_id) {
        return Err(MISSING);
    }
    Ok(record)
}

fn cancel(dir: &File, id: OperationId) -> Result<(ExitCode, Value), Failure> {
    let record = read_record(dir, Some(id))?;
    if record.status != INTERRUPTED.0 {
        return Err(MISSING);
    }
    match lock(dir) {
        Err(BUSY) => {}
        Err(error) => return Err(error),
        Ok(_) => return Err(MISSING),
    }
    unlinkat(dir, format!("{id}.waiting").as_str(), AtFlags::empty())
        .map_err(|_| ("not_waiting", "La operación no está en espera."))?;
    Ok((
        ExitCode::SUCCESS,
        json!({
            "schema": 1, "type": "result", "operation_id": id, "can_install": false,
            "status": "cancel_requested", "message": "Cancelación solicitada.",
        }),
    ))
}

// El primer aviso de espera abre la ventana de cancelación. La retirada
// atómica del fichero decide si gana la cancelación o la entrega.
fn finish_wait(dir: &File, marker: &str) -> Result<(), Failure> {
    unlinkat(dir, marker, AtFlags::empty()).map_err(|error| match error {
        Errno::NOENT => CANCELLED,
        _ => STORAGE,
    })
}

struct Operation<'a> {
    dir: &'a File,
    marker: String,
    waiting: Cell<bool>,
    failure: Cell<Option<Failure>>,
    emit: std::cell::RefCell<&'a mut dyn FnMut(Stage)>,
}

impl Operation<'_> {
    fn progress(&self, stage: Stage) {
        if stage == Stage::Waiting {
            if create_new(self.dir, &self.marker).is_err() {
                self.failure.set(Some(STORAGE));
                return;
            }
            self.waiting.set(true);
        }
        (self.emit.borrow_mut())(stage);
    }

    fn checkpoint(&self) -> io::Result<()> {
        if self.failure.get().is_none()
            && let Err(error) = statat(self.dir, self.marker.as_str(), AtFlags::SYMLINK_NOFOLLOW)
        {
            self.failure.set(Some(if error == Errno::NOENT {
                CANCELLED
            } else {
                STORAGE
            }));
        }
        self.check_failure()
    }

    fn check_failure(&self) -> io::Result<()> {
        if self.failure.get().is_some() {
            return Err(io::Error::other("Espera interrumpida"));
        }
        Ok(())
    }

    fn handoff(&self) -> io::Result<()> {
        if !self.waiting.replace(false) {
            return Err(io::Error::other("Sin espera activa"));
        }
        if let Err(error) = finish_wait(self.dir, &self.marker) {
            self.failure.set(Some(error));
        }
        self.check_failure()
    }
}

fn confirm<R>(
    dir: &File,
    target: Target,
    installed: BuildIdentity<'_>,
    lookup: impl FnOnce() -> Result<Candidate<R>, Failure>,
    mut emit: impl FnMut(Value),
    install: impl FnOnce(&Candidate<R>, &Operation<'_>) -> Result<(), Failure>,
) -> Result<(ExitCode, Value), Failure> {
    let _lock = lock(dir)?;
    let mut record = Record {
        operation_id: OperationId::now_v7(),
        status: INTERRUPTED.0.into(),
    };
    record.save(dir).map_err(|_| STORAGE)?;
    let outcome = lookup().and_then(|candidate| {
        if target != candidate.target {
            return Err(CHANGED);
        }
        if installed.sha == Some(&target.sha) {
            return Ok(CURRENT);
        }
        let mut notify = |stage| {
            let name = match stage {
                Stage::Waiting => "waiting",
                Stage::Installing => "installing",
                Stage::Restarting => "restarting",
            };
            emit(json!({
                "schema": 1, "type": "progress", "stage": name,
                "operation_id": record.operation_id,
            }));
        };
        let operation = Operation {
            dir,
            marker: format!("{}.waiting", record.operation_id),
            waiting: Cell::new(false),
            failure: Cell::new(None),
            emit: std::cell::RefCell::new(&mut notify),
        };
        let result = install(&candidate, &operation);
        if operation.waiting.get() {
            finish_wait(dir, &operation.marker)?;
        }
        if let Some(error) = operation.failure.get() {
            return Err(error);
        }
        result?;
        Ok(INSTALLED)
    });
    let (status, _) = outcome.unwrap_or_else(|error| error);
    record.status = status.into();
    record.save(dir).map_err(|_| STORAGE)?;
    record.line()
}

fn reinstall(
    candidate: &Candidate<source::Revision>,
    operation: &Operation<'_>,
) -> Result<(), Failure> {
    use omabot_proto::{ownership, paths};
    use std::env;
    use std::path::PathBuf;

    // Antes de descargar y compilar: el instalador la rechazaría al final.
    if paths::has_profile() || Blocked::current().is_some() {
        return Err(PROFILE);
    }
    let home = paths::home_dir().ok_or(PROFILE)?;
    let path = env::var_os("PATH").ok_or(PROFILE)?;
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or(PROFILE)?;
    let data = env::var_os("OMABOT_DATA_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("XDG_DATA_HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local/share"))
                .join("omabot")
        });
    let socket = paths::socket_path();
    if !runtime.is_absolute() || !data.is_absolute() || !socket.is_absolute() {
        return Err(PROFILE);
    }
    let ownership::ReadResult::Valid(marker) = ownership::read(&data).map_err(|_| PROFILE)? else {
        return Err(PROFILE);
    };
    let profile = install::Profile {
        home: &home,
        path: &path,
        runtime: &runtime,
        data: &data,
        socket: &socket,
        id: &marker.id.simple().to_string(),
    };

    let tree = candidate.revision.download().map_err(|_| SOURCE)?;
    let result = build::prepare_candidate_in(
        &tree,
        &candidate.version,
        &candidate.target.sha,
        profile.path,
        home.as_os_str(),
    )
    .map_err(|_| BUILD)
    .and_then(|built| {
        install::reinstall_with_handoff(
            built,
            &profile,
            || operation.checkpoint(),
            || operation.handoff(),
            |stage| operation.progress(stage),
        )
        .map_err(|error| {
            if error.kind() == io::ErrorKind::Unsupported {
                LEGACY
            } else {
                INSTALL_ERROR
            }
        })
    });
    // download entrega un árbol exclusivo y transfiere su limpieza al llamante.
    let _ = fs::remove_dir_all(tree);
    result
}

fn ask(
    target: &Target,
    mut input: impl io::BufRead,
    mut output: impl Write,
) -> Result<(), Failure> {
    let origin = &target.origin;
    write!(
        output,
        "Canal {} · {} · rama {}\nSHA {}\n¿Instalar esta revisión? [s/N] ",
        origin.channel, origin.url, origin.branch, target.sha
    )
    .map_err(|_| CANCELLED)?;
    output.flush().map_err(|_| CANCELLED)?;
    let mut answer = String::new();
    input.read_line(&mut answer).map_err(|_| CANCELLED)?;
    match answer.trim().to_lowercase().as_str() {
        "s" | "sí" | "si" => Ok(()),
        _ => Err(CANCELLED),
    }
}

fn dispatch(mode: Mode, json: bool, output: &mut File) -> Result<(ExitCode, Value), Failure> {
    let installed = BuildIdentity::current();
    let state = || {
        open_state(
            &omabot_proto::paths::state_base().ok_or(STORAGE)?,
            omabot_proto::paths::instance_name(),
        )
    };
    let target = match mode {
        Mode::Check => return Ok((ExitCode::SUCCESS, check_here(query()?))),
        Mode::Recover(id) => {
            let dir = state()?;
            let _lock = lock(&dir)?;
            return read_record(&dir, id)?.line();
        }
        Mode::Cancel(id) => return cancel(&state()?, id),
        Mode::Interactive => {
            if !io::stdin().is_terminal() {
                return Err(CONSENT);
            }
            let candidate = query()?;
            if installed.sha == Some(&candidate.target.sha) {
                return Ok((ExitCode::SUCCESS, check_here(candidate)));
            }
            if Blocked::current().is_some() {
                return Ok((ExitCode::FAILURE, check_here(candidate)));
            }
            eprintln!("Instalada: {installed}. Candidata: {}.", candidate.version);
            ask(&candidate.target, io::stdin().lock(), io::stderr())?;
            candidate.target
        }
        Mode::Confirm(target) => target,
    };
    // La CLI termina tras esta orden. El instalador hereda stdout y escribe
    // diagnósticos. Reservar la copia original exclusivamente para JSONL.
    // SAFETY: ambos descriptores estándar pertenecen a este proceso.
    if json && unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
        return Err(STORAGE);
    }
    confirm(
        &state()?,
        target,
        installed,
        query,
        |event| {
            if json {
                let _ = writeln!(output, "{event}");
            } else {
                match event["stage"].as_str() {
                    Some("waiting") => eprintln!(
                        "Esperando a que terminen los encargos. Para cancelar: omabot actualizar --cancelar {}",
                        event["operation_id"].as_str().unwrap_or_default()
                    ),
                    Some("installing") => eprintln!("Instalando la actualización…"),
                    Some("restarting") => eprintln!("Comprobando el reinicio…"),
                    _ => {}
                }
            }
        },
        reinstall,
    )
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    use std::os::fd::AsFd;
    // main restaura SIGPIPE. Perder el lector no debe abortar la entrega
    // ni impedir que la app recupere el resultado al volver a abrirse.
    // SAFETY: se recupera la disposición inicial de Rust, sin callback.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    let Ok(mut output) = io::stdout().as_fd().try_clone_to_owned().map(File::from) else {
        return ExitCode::FAILURE;
    };
    let json = args.iter().any(|arg| arg == "--json");
    let (code, result) = parse(args)
        .and_then(|mode| dispatch(mode, json, &mut output))
        .unwrap_or_else(|error| result_line(Err(error)));
    if json {
        let _ = writeln!(output, "{result}");
    } else if let Some(message) = result["message"].as_str() {
        if code == ExitCode::SUCCESS {
            println!("{message}");
        } else {
            eprintln!("{message}");
        }
    }
    code
}

#[cfg(test)]
#[path = "../../tests/update_support.rs"]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const INSTALLED: BuildIdentity<'_> = BuildIdentity {
        version: "0.4.0",
        sha: Some(OLD),
    };
    const URL: &str = "https://example.invalid/team/repo.git";

    fn candidate() -> Candidate<()> {
        Candidate {
            revision: (),
            target: Target {
                origin: UpdateSettings {
                    url: URL.into(),
                    ..UpdateSettings::default()
                },
                sha: NEW.into(),
            },
            version: "0.4.0".into(),
        }
    }

    fn confirmed() -> Mode {
        let args = format!("--si --json --canal development --url {URL} --rama main --sha {NEW}");
        parse(
            &args
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn check_only_compares_revisions() {
        for (sha, status) in [
            (Some(OLD), "available"),
            (Some(NEW), "up_to_date"),
            (None, "unknown_revision"),
        ] {
            let installed = BuildIdentity { sha, ..INSTALLED };
            let result = check(installed, candidate());
            if status == "available" {
                // La prueba del aviso de escritorio consume esta misma respuesta.
                let fixture = include_str!("../../tests/fixtures/update-available.json");
                assert_eq!(result, serde_json::from_str::<Value>(fixture).unwrap());
            }
            assert_eq!(
                result,
                json!({
                    "schema": 1, "type": "result", "status": status, "can_install": status == "available",
                    "message": result["message"],
                    "installed": {"version": "0.4.0", "sha": sha},
                    "candidate": {"version": "0.4.0", "sha": NEW},
                    "origin": {"channel": "development", "url": URL, "branch": "main"},
                })
            );
            assert!(
                result["message"]
                    .as_str()
                    .unwrap()
                    .contains(&installed.to_string())
            );
        }
    }

    #[test]
    fn an_installation_that_cannot_be_updated_is_explained() {
        let config = tempfile::tempdir().unwrap();
        let unit = config.path().join("systemd/user/omabotd.service");
        let offer = || check(INSTALLED, candidate());
        assert_eq!(Blocked::find(config.path()), Some(Blocked::NoService));
        fs::create_dir_all(unit.parent().unwrap()).unwrap();
        // Lo que deja `omabot service install` tras `install.sh DIRECTORIO`.
        fs::write(&unit, "[Service]\nExecStart=/opt/omabotd\n").unwrap();
        let blocked = Blocked::find(config.path()).unwrap();
        assert_eq!(blocked, Blocked::IncompleteService);
        let line = blocked.explain(offer());
        assert_eq!(line["status"], "available");
        assert_eq!(line["can_install"], false);
        assert_eq!(line["blocked"], "incomplete_service");
        let message = line["message"].as_str().unwrap();
        assert!(message.starts_with("Hay una actualización"), "{message}");
        assert!(message.contains("no se puede actualizar sola"), "{message}");
        // Estando al día no hay nada que explicar.
        let same = BuildIdentity {
            sha: Some(NEW),
            ..INSTALLED
        };
        let current = check(same, candidate());
        assert_eq!(blocked.explain(current.clone()), current);
        // La unidad del instalador completo.
        let id = "ab".repeat(16);
        fs::write(
            &unit,
            format!("[Service]\nEnvironment=OMABOT_INSTALLATION_ID={id}\n"),
        )
        .unwrap();
        assert_eq!(Blocked::find(config.path()), None);
    }

    #[test]
    #[cfg(unix)]
    fn stalled_fetch_is_reaped_and_returns_one_source_error() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, Instant};

        let root = tempfile::tempdir_in("/tmp").unwrap();
        let git = root.path().join("git");
        let git_tmp = root.path().join("git.tmp");
        fs::write(
            &git_tmp,
            r#"#!/bin/sh
case "$*" in
    *" fetch "*)
        echo "$$" > "$0.pid"
        echo private-marker
        echo private-marker >&2
        exec sleep 60 ;;
esac
exit 0
"#,
        )
        .unwrap();
        fs::set_permissions(&git_tmp, fs::Permissions::from_mode(0o700)).unwrap();
        // Publicar el ejecutable solo después de cerrar el descriptor de escritura.
        fs::rename(&git_tmp, &git).unwrap();
        let start = Instant::now();
        let lookup = || {
            let result = test_support::retry_executable_file_busy(|| {
                source::query_with(
                    &candidate().target.origin,
                    root.path(),
                    &git,
                    Duration::from_secs(1),
                )
            });
            assert_eq!(
                result.as_ref().unwrap_err().kind(),
                std::io::ErrorKind::TimedOut
            );
            from_revision(result)
        };
        let (code, line) = result_line(lookup().map(|candidate| check(INSTALLED, candidate)));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(code, ExitCode::FAILURE);
        assert_eq!(line["status"], "source_error");
        assert_eq!(line.to_string().lines().count(), 1);
        assert!(!line.to_string().contains("private-marker"));
        let pid = fs::read_to_string(root.path().join("git.pid")).unwrap();
        let pid: libc::pid_t = pid.trim().parse().unwrap();
        // SAFETY: el PID es el del doble. WNOHANG evita esperar si sigue vivo.
        let wait = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
        assert_eq!(wait, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert_eq!(
            root.path()
                .join("omabot/updates")
                .read_dir()
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn consent_is_bound_to_the_entire_target() {
        for field in ["url", "branch", "channel", "sha"] {
            let mut changed = candidate();
            match field {
                "url" => changed.target.origin.url.push('x'),
                "branch" => changed.target.origin.branch.push('x'),
                "channel" => changed.target.origin.channel = "other",
                _ => changed.target.sha = OLD.into(),
            }
            let Mode::Confirm(target) = confirmed() else {
                panic!()
            };
            let root = tempfile::tempdir().unwrap();
            let (code, result) = confirm(
                &File::open(root.path()).unwrap(),
                target,
                INSTALLED,
                || Ok(changed),
                |_| unreachable!(),
                |_, _| unreachable!(),
            )
            .unwrap();
            assert_eq!(code, ExitCode::FAILURE);
            assert_eq!(result["status"], "target_changed");
        }
    }

    #[test]
    fn prompt_shows_exact_target_and_requires_explicit_consent() {
        for answer in ["", "\n", "no\n", "yes\n", "sí\n"] {
            let mut output = Vec::new();
            let response = ask(&candidate().target, answer.as_bytes(), &mut output);
            assert_eq!(response.is_ok(), answer == "sí\n");
            let prompt = String::from_utf8(output).unwrap();
            for field in [URL, NEW, "development", "main"] {
                assert!(prompt.contains(field));
            }
        }
    }

    #[test]
    fn replacing_profile_after_open_does_not_redirect_state() {
        let root = tempfile::tempdir().unwrap();
        let dir = open_state(root.path(), "omabot-c").unwrap();
        let other = open_state(root.path(), "omabot-a").unwrap();
        let profile = root.path().join("omabot-c");
        fs::rename(&profile, root.path().join("original")).unwrap();
        std::os::unix::fs::symlink("omabot-a", profile).unwrap();
        let record = Record {
            operation_id: OperationId::now_v7(),
            status: INTERRUPTED.0.into(),
        };
        let _lock = lock(&dir).unwrap();
        record.save(&dir).unwrap();
        assert!(read_record(&dir, Some(record.operation_id)).is_ok());
        assert_eq!(read_record(&other, None).err(), Some(MISSING));
        assert!(!root.path().join("omabot-a/updates/update.lock").exists());
    }

    #[test]
    fn release_lock_with_live_duplicate() {
        let root = tempfile::tempdir().unwrap();
        let dir = &File::open(root.path()).unwrap();
        let guard = lock(dir).unwrap();
        // Simula un descriptor heredado entre fork y exec.
        let duplicate = guard.0.try_clone().unwrap();
        assert_eq!(lock(dir).err(), Some(BUSY));
        drop(guard);
        let retry = lock(dir).unwrap();
        let retry_duplicate = retry.0.try_clone().unwrap();
        assert_eq!(lock(dir).err(), Some(BUSY));
        drop(retry);
        // Un tercero debe poder entrar aunque sigan abiertos ambos duplicados.
        let _third = lock(dir).unwrap();
        drop(retry_duplicate);
        drop(duplicate);
    }

    #[test]
    fn cancel_own_wait_and_release_exclusive_lock() {
        let root = tempfile::tempdir().unwrap();
        let dir = &File::open(root.path()).unwrap();
        let mut events = Vec::new();
        let (code, result) = confirm(
            dir,
            candidate().target,
            INSTALLED,
            || Ok(candidate()),
            |event| {
                let id = serde_json::from_value(event["operation_id"].clone()).unwrap();
                assert_eq!(event["stage"], "waiting");
                assert_eq!(cancel(dir, OperationId::now_v7()), Err(MISSING));
                assert_eq!(cancel(dir, id).unwrap().1["status"], "cancel_requested");
                events.push(event);
            },
            |revision, operation| {
                assert_eq!(revision.target, candidate().target);
                let other = confirm(
                    dir,
                    candidate().target,
                    INSTALLED,
                    || -> Result<Candidate<()>, Failure> { unreachable!() },
                    |_| unreachable!(),
                    |_, _| unreachable!(),
                );
                assert_eq!(other, Err(BUSY));
                operation.progress(Stage::Waiting);
                operation.checkpoint().map_err(|_| INSTALL_ERROR)?;
                unreachable!()
            },
        )
        .unwrap();
        assert_eq!(code, ExitCode::FAILURE);
        assert_eq!(result["status"], "cancelled");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["operation_id"], result["operation_id"]);
        assert_eq!(
            read_record(dir, None).unwrap().line().unwrap(),
            (code, result)
        );

        let mut stages = Vec::new();
        let (code, result) = confirm(
            dir,
            candidate().target,
            INSTALLED,
            || Ok(candidate()),
            |event| stages.push(event),
            |_, operation| {
                operation.progress(Stage::Waiting);
                operation.checkpoint().unwrap();
                operation.handoff().unwrap();
                operation.progress(Stage::Installing);
                assert_eq!(
                    cancel(dir, read_record(dir, None).unwrap().operation_id)
                        .unwrap_err()
                        .0,
                    "not_waiting"
                );
                operation.progress(Stage::Restarting);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(result["status"], "installed");
        assert_eq!(stages[0]["stage"], "waiting");
        assert_eq!(stages[1]["stage"], "installing");
        assert_eq!(stages[2]["stage"], "restarting");
        for event in stages {
            assert_eq!(event["operation_id"], result["operation_id"]);
        }
        assert_eq!(
            read_record(dir, None).unwrap().line().unwrap(),
            (code, result)
        );
    }

    #[test]
    fn cancellation_after_last_checkpoint_prevents_stop() {
        let root = tempfile::tempdir().unwrap();
        let dir = &File::open(root.path()).unwrap();
        let mut stages = Vec::new();
        let result = confirm(
            dir,
            candidate().target,
            INSTALLED,
            || Ok(candidate()),
            |event| stages.push(event["stage"].clone()),
            |_, operation| {
                operation.progress(Stage::Waiting);
                operation.checkpoint().unwrap();
                let id = read_record(dir, None).unwrap().operation_id;
                assert_eq!(cancel(dir, id).unwrap().1["status"], "cancel_requested");
                operation.handoff().map_err(|_| INSTALL_ERROR)?;
                panic!("no se debe autorizar la parada")
            },
        )
        .unwrap();
        assert_eq!(stages, ["waiting"]);
        assert_eq!(result.0, ExitCode::FAILURE);
        assert_eq!(result.1["status"], "cancelled");
        assert_eq!(read_record(dir, None).unwrap().line().unwrap(), result);
        assert!(lock(dir).is_ok());
    }

    #[test]
    fn confirmed_revision_is_checked_before_build() {
        for (sha, status) in [(NEW, "up_to_date"), (OLD, "install_error")] {
            let root = tempfile::tempdir().unwrap();
            let dir = &File::open(root.path()).unwrap();
            let result = confirm(
                dir,
                candidate().target,
                BuildIdentity {
                    sha: Some(sha),
                    ..INSTALLED
                },
                || Ok(candidate()),
                |_| unreachable!(),
                |_, _| {
                    assert_eq!(sha, OLD);
                    Err(BUILD)
                },
            )
            .unwrap();
            assert_eq!(result.1["status"], status);
            if sha == OLD {
                assert_eq!(result.1["reason"], "build_error");
            }
            assert_eq!(read_record(dir, None).unwrap().line().unwrap(), result);
        }
    }

    #[test]
    fn failed_install_never_recovers_as_success() {
        let root = tempfile::tempdir().unwrap();
        let dir = &File::open(root.path()).unwrap();
        let result = confirm(
            dir,
            candidate().target,
            INSTALLED,
            || Ok(candidate()),
            |_| unreachable!(),
            |_, _| Err(INSTALL_ERROR),
        )
        .unwrap();
        assert_eq!(result.0, ExitCode::FAILURE);
        assert_eq!(result.1["status"], "install_error");
        assert_eq!(read_record(dir, None).unwrap().line().unwrap(), result);
    }
}
