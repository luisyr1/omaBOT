//! Socket local, instancia única y conexiones.
//!
//! Control de acceso: el socket es `0600` dentro de un directorio `0700` y, además, cada
//! conexión se comprueba con `SO_PEERCRED`: solo se atiende a procesos del mismo usuario que
//! el daemon (el dueño del socket). Las rechazadas quedan en el log.
//!
//! Hay dos sockets con ese mismo control (#113): el principal, para la app y la CLI, y el de
//! herramientas, para el puente `omabotd mcp`, que solo admite `tool_list` y `tool_call`.
//!
//! El socket en sí (escucha, conexión y credenciales del par) es de `omabot_transport` (#163).
//! TODO(plataformas, #164): en Windows, named pipes. Aquí queda por separar lo demás que es de
//! Unix: la comprobación del uid, los permisos del directorio y `SIGHUP`.

use std::fs::{File, TryLockError};
use std::future::Future;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use omabot_proto::{ClientMessage, ErrorCode, Event, Reply, Request, ServerMessage, to_line};
use omabot_transport::{
    Listener, LocalListener, LocalStream, Peer, ProcessHandle, StaleSocket, Stream,
};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::net::UnixDatagram;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::config::Config;
use crate::hub::{After, Hub, Published, Subscription};
use crate::peer_process::{Capture, PeerProcess, ProcReader, ProcessReader};

/// Eventos que se leen del log de una vez al reenviar a un cliente que se reanuda.
const REPLAY_CHUNK: usize = 256;
const CONNECTION_DRAIN_IDLE: Duration = Duration::from_millis(250);
const CONNECTION_DRAIN_TOTAL: Duration = Duration::from_secs(30);

fn claim_installation_profile(dir: &Path, id: uuid::Uuid) -> anyhow::Result<bool> {
    use omabot_proto::ownership::{ReadResult, create_for_installation, read};

    let parent = dir
        .parent()
        .context("el perfil de instalación no tiene carpeta contenedora")?;
    with_data_directory_context(
        std::fs::create_dir_all(parent),
        "crear la carpeta contenedora del perfil",
        "comprueba que tu usuario pueda escribir en esa ubicación",
    )?;
    if create_for_installation(dir, id)? {
        return Ok(true);
    }
    // Los reinicios solo pueden reutilizar el perfil que reclamó esta unidad.
    anyhow::ensure!(
        matches!(read(dir)?, ReadResult::Valid(marker) if marker.id == id)
            && omabot_proto::ownership::directory_is_private(dir)?
            && omabot_proto::ownership::parent_is_private(dir)?,
        "el perfil ya existe y no pertenece a esta instalación"
    );
    Ok(false)
}

#[cfg(target_os = "linux")]
const INSTALLATION_CHECK: &str = ".omabot-install-check";
#[cfg(target_os = "linux")]
const RESERVED_PROFILE: &str = "el perfil está reservado para la instalación acreditada";

/// Publica un perfil nuevo que solo puede abrir el servicio con esa identidad.
///
/// La carpeta aparece de una vez, ya con la marca y el recibo, así que el instalador puede
/// soltar sus cerrojos antes de que arranque el servicio. Falla si la ruta ya existe.
#[cfg(target_os = "linux")]
pub fn reserve_installation_profile(dir: &Path, id: uuid::Uuid) -> anyhow::Result<()> {
    use omabot_proto::ownership::{MARKER_FILE, create_for_installation};
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    let parent = dir
        .parent()
        .context("el perfil de instalación no tiene carpeta contenedora")?;
    // Sin depender de la umask: con 002 el grupo podría escribir y el perfil no sería privado.
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .context("no se pudo crear la carpeta contenedora")?;
    // La marca guarda el inodo, que no cambia al renombrar la carpeta.
    let staging = parent.join(format!(".omabot-reserve-{}", uuid::Uuid::now_v7()));
    anyhow::ensure!(
        create_for_installation(&staging, id)?,
        "la carpeta contenedora del perfil no es privada: {}. Debe ser tuya y sin escritura para otros",
        parent.display()
    );
    let receipt = staging.join(INSTALLATION_CHECK);
    let publish = || -> anyhow::Result<()> {
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&receipt)?;
        writeln!(file, "{}", id.simple())?;
        file.sync_all()?;
        File::open(&staging)?.sync_all()?;
        renameat_with(CWD, &staging, CWD, dir, RenameFlags::NOREPLACE)
            .context("no se pudo publicar el perfil reservado")?;
        Ok(())
    };
    if let Err(error) = publish() {
        // Aún no se publicó: solo contiene lo que se acaba de escribir.
        let _ = std::fs::remove_file(&receipt);
        let _ = std::fs::remove_file(staging.join(MARKER_FILE));
        let _ = std::fs::remove_dir(&staging);
        return Err(error);
    }
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub(crate) struct ProfileLock(#[cfg(target_os = "linux")] File);

#[cfg(target_os = "linux")]
impl Drop for ProfileLock {
    fn drop(&mut self) {
        // Un hijo puede conservar el descriptor entre fork y exec, incluso con CLOEXEC.
        let _ = self.0.unlock();
    }
}

#[cfg(target_os = "linux")]
fn lock_profile(dir: &Path) -> anyhow::Result<ProfileLock> {
    use rustix::fs::{Mode, OFlags, open};

    // El inodo de la carpeta es común incluso con otro socket o un alias de la ruta.
    let fd = File::from(open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    // La retirada de datos toma el mismo cerrojo sobre el inodo de la carpeta.
    fd.try_lock().with_context(|| {
        format!(
            "otro proceso está usando el perfil (carpeta de datos {})",
            dir.display()
        )
    })?;
    Ok(ProfileLock(fd))
}

#[cfg(target_os = "linux")]
fn check_installation_snapshot(
    dir: &Path,
    installation: Option<uuid::Uuid>,
    created: bool,
    lock: &ProfileLock,
) -> anyhow::Result<()> {
    use rustix::fs::{Mode, OFlags, openat};
    use std::fmt::Write as _;
    use std::io::Read;

    let lock = &lock.0;
    let meta = dir.metadata()?;
    let locked = lock.metadata()?;
    anyhow::ensure!(
        (meta.dev(), meta.ino()) == (locked.dev(), locked.ino()),
        "la ruta del perfil cambió después de tomar su cerrojo"
    );
    let receipt = match openat(
        lock,
        INSTALLATION_CHECK,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Some(File::from(fd)),
        Err(rustix::io::Errno::NOENT) if !created => return Ok(()),
        Err(rustix::io::Errno::NOENT) => None,
        Err(error) => return Err(error.into()),
    };
    let uid = rustix::process::geteuid().as_raw();
    if let Some(receipt) = &receipt {
        let meta = receipt.metadata()?;
        anyhow::ensure!(
            installation.is_some()
                && meta.is_file()
                && meta.uid() == uid
                && meta.nlink() == 1
                && meta.mode() & 0o777 == 0o600,
            "{RESERVED_PROFILE}"
        );
    }
    let mut expected = String::new();
    if let Some(id) = installation {
        writeln!(expected, "{}", id.simple())?;
    }
    let mut has_files = false;
    for name in [
        omabot_store::DB_FILE,
        "omabot.sqlite-wal",
        "omabot.sqlite-shm",
        "omabot.sqlite-journal",
    ] {
        let entry = match rustix::fs::statat(lock, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(entry) => entry,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(error) => return Err(error.into()),
        };
        has_files = true;
        anyhow::ensure!(
            rustix::fs::FileType::from_raw_mode(entry.st_mode) == rustix::fs::FileType::RegularFile
                && entry.st_uid == uid
                && entry.st_nlink == 1
                && name != "omabot.sqlite-journal",
            "no se acredita el fichero {name} antes de abrir el perfil"
        );
        writeln!(
            expected,
            "{name} {} {} {} {} {} {} {}",
            entry.st_dev,
            entry.st_ino,
            entry.st_size,
            entry.st_mtime,
            entry.st_mtime_nsec,
            entry.st_ctime,
            entry.st_ctime_nsec
        )?;
    }
    if let Some(receipt) = receipt {
        let mut contents = String::new();
        receipt.take(4096).read_to_string(&mut contents)?;
        anyhow::ensure!(
            contents == expected,
            "la base cambió desde que se verificó la instalación; no se abrirá el perfil"
        );
        rustix::fs::unlinkat(lock, INSTALLATION_CHECK, rustix::fs::AtFlags::empty())?;
    } else {
        anyhow::ensure!(
            !has_files,
            "apareció una base en el perfil nuevo; no se abrirá"
        );
    }
    Ok(())
}

/// Daemon con el socket ya enlazado y el cerrojo de instancia tomado.
pub struct Daemon {
    hub: Arc<Hub>,
    listener: BoundSocket,
    socket_path: PathBuf,
    /// Socket de herramientas, para el puente de los bots (#113).
    tools_listener: BoundSocket,
    /// Único uid al que se atiende: el del dueño del socket, es decir, el del daemon.
    allowed_uid: u32,
    /// Reservan los nombres de los dos sockets mientras vive el daemon: el `flock` se suelta al
    /// descartarlos. En otros Unix incluyen el cerrojo del perfil si se pudo tomar.
    /// Van los últimos para que los sockets se borren con los cerrojos aún en mano.
    _locks: Vec<HeldLock>,
    #[cfg(target_os = "linux")]
    _profile_lock: Arc<ProfileLock>,
}

/// Protege SIGHUP y conserva una petición desde antes de construir el runtime.
pub struct StartupReload {
    reader: std::os::unix::net::UnixDatagram,
    pending: Arc<AtomicBool>,
    registration: signal_hook_registry::SigId,
}

impl StartupReload {
    pub fn install() -> std::io::Result<Self> {
        let (reader, writer) = std::os::unix::net::UnixDatagram::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        let pending = Arc::new(AtomicBool::new(false));
        let requested = pending.clone();
        // SAFETY: el manejador solo usa un atómico sin bloqueo y send(2) no
        // bloqueante sobre un descriptor que posee. Con datagramas no se
        // necesitan banderas de stream como MSG_NOSIGNAL ni SO_NOSIGPIPE.
        let registration = unsafe {
            signal_hook_registry::register(rustix::process::Signal::HUP.as_raw(), move || {
                if !requested.swap(true, Ordering::Relaxed) {
                    use rustix::net::{SendFlags, send};
                    while send(&writer, &[1], SendFlags::empty()) == Err(rustix::io::Errno::INTR) {}
                }
            })?
        };
        Ok(Self {
            reader,
            pending,
            registration,
        })
    }

    fn attach(&self) -> std::io::Result<UnixDatagram> {
        UnixDatagram::from_std(self.reader.try_clone()?)
    }

    async fn recv(&self, reader: &UnixDatagram) -> std::io::Result<()> {
        reader.recv(&mut [0]).await?;
        self.pending.store(false, Ordering::Relaxed);
        Ok(())
    }
}

impl Drop for StartupReload {
    fn drop(&mut self) {
        signal_hook_registry::unregister(self.registration);
    }
}

impl Daemon {
    /// Reserva los nombres de los dos sockets, abre la base de datos, siembra y los enlaza.
    /// Falla si otra instancia usa alguno de ellos o si lo ocupa algo que no es un resto.
    pub fn bind(config: Config) -> anyhow::Result<Self> {
        Self::bind_with_installation(config, None)
    }

    pub fn bind_with_installation(
        config: Config,
        installation: Option<uuid::Uuid>,
    ) -> anyhow::Result<Self> {
        Self::bind_inner(config, installation, None)
    }

    /// Permite compartir un almacén ficticio entre dos instancias de una prueba.
    #[doc(hidden)]
    pub fn bind_with_memory_secrets(
        mut config: Config,
        secrets: Arc<crate::MemoryStore>,
    ) -> anyhow::Result<Self> {
        config.secrets = crate::SecretsBackend::Memory;
        Self::bind_inner(config, None, Some(secrets))
    }

    fn bind_inner(
        config: Config,
        installation: Option<uuid::Uuid>,
        memory_secrets: Option<Arc<crate::MemoryStore>>,
    ) -> anyhow::Result<Self> {
        let socket_path = config.socket_path.clone();
        let tools_socket_path = config.tools_socket_path();
        // El mismo uid que tendrán los sockets que se creen.
        let uid = rustix::process::geteuid().as_raw();
        // Sin tomar ningún cerrojo: uno momentáneo bastaría para que fallara el arranque del
        // servicio al que se reserva el perfil. Se vuelve a comprobar con el cerrojo tomado.
        #[cfg(target_os = "linux")]
        anyhow::ensure!(
            installation.is_some()
                || config
                    .data_dir
                    .join(INSTALLATION_CHECK)
                    .symlink_metadata()
                    .is_err(),
            "{RESERVED_PROFILE}"
        );
        let dir = socket_path
            .parent()
            .context("la ruta del socket no está en ninguna carpeta; cambia OMABOT_SOCKET")?;
        create_private_dir(dir, uid)?;
        // Los dos cerrojos, antes de tocar ningún socket. No se espera por ninguno, así que dos
        // instancias no pueden bloquearse entre sí: la que no consigue los dos suelta y falla.
        let locks = vec![
            acquire_lock(&config.lock_path())?,
            acquire_lock(&config.tools_lock_path())?,
        ];
        remove_stale_sockets([&tools_socket_path, &socket_path], uid)?;

        // Solo una instancia que obtuvo el cerrojo puede crear la marca, y se hace antes de
        // abrir SQLite. Si la ruta no se puede acreditar con seguridad, el daemon continúa.
        let created = if let Some(id) = installation {
            claim_installation_profile(&config.data_dir, id)?
        } else {
            match omabot_proto::ownership::create_for_new_directory(&config.data_dir) {
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        "no se pudo escribir la marca de propiedad de la carpeta de datos: {error}"
                    );
                }
            }
            create_private_data_dir(&config.data_dir)?;
            false
        };
        #[cfg(not(target_os = "linux"))]
        let _ = created;
        #[cfg(target_os = "linux")]
        let profile_lock = Arc::new(lock_profile(&config.data_dir)?);
        #[cfg(target_os = "linux")]
        if let Some(id) = installation {
            anyhow::ensure!(
                omabot_proto::ownership::restrict_installation_directory(&config.data_dir, id)?,
                "el perfil cambió antes de restringir sus permisos"
            );
        }
        #[cfg(target_os = "linux")]
        check_installation_snapshot(&config.data_dir, installation, created, &profile_lock)?;
        #[cfg(not(target_os = "linux"))]
        let locks = {
            let mut locks = locks;
            locks.extend(reserve_data_dir(&config.data_dir)?.map(HeldLock));
            locks
        };

        // Con el filtro del índice ya puesto: lo que indexe una migración también va redactado.
        let store = with_data_directory_context(
            omabot_store::Store::open_with_filter(
                &config.data_dir,
                Some(crate::hub::search::index_filter()),
            ),
            "abrir o preparar el almacén",
            "comprueba que la carpeta de datos sea escribible y que haya espacio disponible",
        )?;
        tracing::info!(data_dir = %config.data_dir.display(), engine = %config.default_engine, "base de datos lista");
        let behind = store.clock_behind_ms();
        if behind > 60_000 {
            tracing::warn!(
                minutos = behind / 60_000,
                "el reloj va por detrás de lo último guardado, o algún mensaje se guardó con una hora adelantada: los nuevos siguen en orden; comprueba la hora del equipo"
            );
        }
        #[cfg(target_os = "linux")]
        let writer_lock = Some(Arc::clone(&profile_lock));
        #[cfg(not(target_os = "linux"))]
        let writer_lock = None;
        // Antes de atender a nadie: una orden encerrada pudo quedar a medias (#1765).
        #[cfg(target_os = "linux")]
        for (dir, reason) in
            crate::confine::tickets::settle_all(&crate::confine::tickets::root(&config.data_dir))
        {
            tracing::error!(permiso = %dir.display(), "una orden encerrada quedó sin reponer y no se trabajará en su carpeta: {reason}");
        }
        #[cfg(target_os = "linux")]
        crate::confine::probe::clean(&config.data_dir);
        let hub = Hub::new_with_profile_lock(config, store, memory_secrets, writer_lock)?;

        // El de herramientas, primero: cuando aparece el principal, ya están los dos.
        let [tools_listener, listener] =
            bind_sockets([&tools_socket_path, &socket_path], |path| {
                #[cfg(target_os = "linux")]
                if path == tools_socket_path && crate::hub::engine_landlock_enabled() {
                    let controlled = tempfile::Builder::new()
                        .prefix(".mcp-")
                        .permissions(std::fs::Permissions::from_mode(0o700))
                        .tempdir_in(dir)
                        .and_then(|staging| Listener::bind_controlled(path, staging.path()));
                    match controlled {
                        Ok(listener) => return Ok(listener),
                        Err(error) => {
                            tracing::warn!(%error, "no se pudo acreditar el socket para Landlock")
                        }
                    }
                }
                Listener::bind(path)
            })?;
        #[cfg(target_os = "linux")]
        {
            if let Some((path, dev, ino)) = tools_listener.0.bound_node()
                && let Ok(path) = std::path::absolute(path)
            {
                let _ =
                    hub.landlock_tools_socket
                        .set(omabot_engines::LandlockPath::published_socket(
                            path, dev, ino,
                        ));
            }
        }
        tracing::info!(
            socket = %socket_path.display(),
            herramientas = %tools_socket_path.display(),
            uid,
            "escuchando"
        );

        Ok(Self {
            hub,
            listener,
            socket_path,
            tools_listener,
            allowed_uid: uid,
            _locks: locks,
            #[cfg(target_os = "linux")]
            _profile_lock: profile_lock,
        })
    }

    /// Cambia el uid al que se atiende. Solo para tests: permite comprobar el rechazo sin
    /// otro usuario a mano.
    #[doc(hidden)]
    pub fn with_allowed_uid(mut self, uid: u32) -> Self {
        self.allowed_uid = uid;
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Sesiones de herramientas de los bots (tests y apps que incrustan el daemon).
    pub fn tool_sessions(&self) -> crate::tools::ToolSessions {
        crate::tools::ToolSessions(self.hub.tools.clone())
    }

    /// Cambia cómo se construyen las forjas de los complementos (tests de extremo a extremo
    /// con una forja falsa, o apps que incrustan el daemon).
    pub fn set_forge_factory(&self, factory: Arc<dyn crate::plugins::ForgeFactory>) {
        self.hub.set_forge_factory(factory);
    }

    /// Atiende conexiones hasta que `shutdown` se completa. Al salir cierra las conexiones
    /// y la base de datos antes de borrar el socket y soltar el cerrojo de instancia.
    pub async fn serve(self, shutdown: impl Future<Output = ()>) -> anyhow::Result<()> {
        self.serve_with_reload(shutdown, None).await
    }

    /// Variante del binario con recarga bajo demanda tras recibir SIGHUP.
    pub async fn serve_with_reload(
        self,
        shutdown: impl Future<Output = ()>,
        reload: Option<StartupReload>,
    ) -> anyhow::Result<()> {
        let mut conns = JoinSet::new();
        let mut config_read = None;
        let mut reload_reader = reload.as_ref().map(StartupReload::attach).transpose()?;
        // Detecta Ollama y los demás motores sin retrasar la escucha del socket.
        let _engine_catalog = self.hub.spawn_engine_catalog_detection();
        // Sondeo de los PR de las tareas abiertas (#300), si está activado.
        let pr_sync = self.hub.spawn_pr_sync();
        // Caducidad de las preguntas y de las concesiones de sesión (#210).
        let expiry = self.hub.spawn_question_expiry();
        let reactions = self.hub.spawn_reactions();
        // Limpieza periódica de los worktrees de tareas cerradas o fallidas (#312).
        let worktree_prune = self.hub.spawn_worktree_prune();
        // Aviso de poco disco en la bandeja (#388).
        let disk_watch = self.hub.spawn_disk_watch();
        // Copia diaria de la base (#1650).
        let backup_watch = self.hub.spawn_backup_watch();
        // Rutinas: horario, sucesos y esperas (#145, #146, #147).
        let routines = self.hub.spawn_routine_scheduler();
        // Rondas de los bots: miran por su cuenta y proponen (#219).
        let rounds = self.hub.spawn_round_scheduler();
        // Memoria: caducadas cada día y ordenado periódico con propuesta (#374).
        let memory_tidy = self.hub.spawn_memory_tidy_scheduler();
        // Bandeja «Te necesita»: `attention_changed` cuando cambia (#83).
        let attention = self.hub.spawn_attention_watch();
        // Intentos abiertos cuyo bot lleva un rato sin ningún turno (#1528).
        let idle_dispatch = self.hub.spawn_idle_dispatch_watch();
        // Parte diario y diario de trabajo cerrado (#356).
        let brief = self.hub.spawn_brief_watch();
        // Pasarelas de chat encendidas (Telegram, #137 y #138).
        self.hub.spawn_gateways();
        let http_startup = tokio::spawn(self.hub.clone().restore_openai_api());
        let webhook_startup = tokio::spawn(self.hub.clone().restore_forge_webhook());
        // Secretos de los bots guardados antes: la redacción los conoce desde ya (#340).
        {
            let hub = self.hub.clone();
            tokio::spawn(async move {
                hub.preload_bot_secrets().await;
            });
        }
        // Lo que quedó a medias en la ejecución anterior: un solo aviso al Coordinador (#25).
        self.hub.announce_recovery();
        // Los mensajes de la persona que esperaban en cola al apagarse (#357).
        self.hub.resume_queue();
        // Lo pedido desde la bandeja de trabajo que aún no había empezado (#1777).
        self.hub.resume_inbox_requests();
        tokio::pin!(shutdown);
        // Plazo de gracia del apagado, cuando empieza (#25). Mientras dura se siguen atendiendo
        // conexiones: las herramientas de los turnos que terminan hablan por el socket.
        let mut drain: Option<std::pin::Pin<Box<dyn Future<Output = bool> + Send>>> = None;
        loop {
            tokio::select! {
                signal = async {
                    match (reload.as_ref(), reload_reader.as_ref()) {
                        (Some(reload), Some(reader)) => reload.recv(reader).await,
                        _ => std::future::pending().await,
                    }
                }, if drain.is_none() && config_read.is_none() && !self.hub.is_draining() => {
                    if signal.is_err() {
                        reload_reader = None;
                        tracing::warn!("config.toml no recargado: se perdió el receptor de SIGHUP");
                    } else {
                        match start_config_read(omabot_config::Settings::load) {
                            Ok(read) => config_read = Some(read),
                            Err(_) => tracing::warn!("config.toml no recargado: no se pudo iniciar el lector"),
                        }
                    }
                },
                result = async {
                    match config_read.as_mut() {
                        Some(read) => read.await,
                        None => std::future::pending().await,
                    }
                }, if config_read.is_some() => {
                    config_read = None;
                    if drain.is_none() && !self.hub.is_draining() {
                        self.hub.apply_config_reload(result.unwrap_or_else(|_| Err("el lector terminó sin resultado".into())));
                    }
                },
                _ = &mut shutdown, if drain.is_none() => {
                    config_read = None;
                    let grace = self.hub.shutdown_grace();
                    tracing::info!(plazo_s = grace.as_secs(), "apagando omabotd: no se aceptan turnos nuevos");
                    // Nada nuevo que lance turnos: ni PR, ni rutinas, ni limpieza.
                    if let Some(sync) = &pr_sync {
                        sync.abort();
                    }
                    if let Some(prune) = &worktree_prune {
                        prune.abort();
                    }
                    if let Some(disk) = &disk_watch {
                        disk.abort();
                    }
                    if let Some(backup) = &backup_watch {
                        backup.abort();
                    }
                    routines.abort();
                    rounds.abort();
                    memory_tidy.abort();
                    idle_dispatch.abort();
                    brief.abort();
                    // Ni mensajes nuevos de fuera ni respuestas a medias hacia fuera.
                    self.hub.stop_gateways();
                    http_startup.abort();
                    self.hub.stop_openai_api().await;
                    self.hub.stop_google();
                    webhook_startup.abort();
                    self.hub.stop_forge_webhook().await;
                    let hub = self.hub.clone();
                    drain = Some(Box::pin(async move { hub.drain(grace).await }));
                }
                _ = async {
                    match drain.as_mut() {
                        Some(d) => d.await,
                        None => std::future::pending().await,
                    }
                }, if drain.is_some() => break,
                // Sin ningún `await` hasta tener la identidad del par (ADR 0007), o hasta haberla
                // pedido fuera si el servicio no la puede leer.
                accepted = self.listener.0.accept() => {
                    if let Some((stream, peer, process)) = admit(accepted, self.allowed_uid, PeerProcess::from_peer) {
                        let hub = self.hub.clone();
                        conns.spawn(async move {
                            if let Err(e) = handle_conn(hub, stream.into_split(), peer, process, ProcReader).await {
                                tracing::debug!("conexión cerrada con error: {e}");
                            }
                        });
                    }
                }
                accepted = self.tools_listener.0.accept() => {
                    if let Some((stream, peer, process)) = admit(accepted, self.allowed_uid, PeerProcess::from_peer_inside) {
                        let hub = self.hub.clone();
                        conns.spawn(async move {
                            if let Err(e) = handle_tools_conn(hub, stream, peer, process).await {
                                tracing::debug!("conexión de herramientas cerrada con error: {e}");
                            }
                        });
                    }
                }
                // Recoger conexiones terminadas para que el JoinSet no crezca sin límite.
                Some(_) = conns.join_next(), if !conns.is_empty() => {}
            }
        }
        reactions.abort();
        expiry.abort();
        attention.abort();
        // Los turnos que siguen tras el plazo de gracia se cancelan y se espera a que mueran
        // los procesos de sus motores (cada CLI corre en su propio grupo, ver
        // `omabot_engines`). Antes de cerrar las conexiones: el motor que se cancela aún puede
        // estar hablando con sus herramientas.
        self.hub.shutdown().await;
        conns.shutdown().await;
        self.hub.close_database().await;
        // Al soltar `self` se borran los dos sockets y después se sueltan los cerrojos.
        Ok(())
    }
}

/// Socket enlazado por este daemon. Al soltarlo, también si el arranque se queda a medias, borra
/// su fichero si sigue siendo el que creó.
struct BoundSocket(Listener);

impl Drop for BoundSocket {
    fn drop(&mut self) {
        if let Err(e) = self.0.remove_file() {
            tracing::warn!("no se pudo borrar un socket al cerrarlo: {e}");
        }
    }
}

/// Quita los sockets que dejó una ejecución anterior, con sus nombres ya reservados frente a otras
/// instancias. Primero mira todos: si alguno no es un resto, falla sin haber borrado nada.
fn remove_stale_sockets(paths: [&Path; 2], uid: u32) -> anyhow::Result<()> {
    let mut stale = Vec::new();
    for path in paths {
        let found = with_socket_path_context(
            StaleSocket::find(path, uid),
            "comprobar si el socket anterior está huérfano",
        )?;
        stale.extend(found);
    }
    for socket in stale {
        with_socket_path_context(socket.remove(), "eliminar el socket huérfano")?;
        tracing::debug!("socket huérfano eliminado");
    }
    Ok(())
}

/// Enlaza los sockets en orden. Si uno falla, los anteriores se borran al soltarse.
fn bind_sockets(
    [first, second]: [&Path; 2],
    bind: impl Fn(&Path) -> std::io::Result<Listener>,
) -> anyhow::Result<[BoundSocket; 2]> {
    let bind = |path: &Path| {
        with_socket_path_context(bind(path).map(BoundSocket), "preparar el socket local")
    };
    Ok([bind(first)?, bind(second)?])
}

type ConfigRead = tokio::sync::oneshot::Receiver<Result<omabot_config::Settings, String>>;

/// El lector no posee el hub ni pertenece al runtime. Si la E/S queda bloqueada,
/// soltar el receptor basta para abandonar la recarga sin retener el apagado.
fn start_config_read(
    load: impl FnOnce() -> Result<omabot_config::Settings, String> + Send + 'static,
) -> std::io::Result<ConfigRead> {
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("omabot-config".into())
        .spawn(move || {
            let _ = send.send(load());
        })?;
    Ok(receive)
}

/// Conexión recién aceptada en cualquiera de los dos sockets, con su par ya comprobado. `None`
/// si no se admite: al soltar el `stream` se cierra sin leer nada.
fn admit(
    accepted: std::io::Result<Stream>,
    allowed_uid: u32,
    identify: impl FnOnce(Option<i32>, Option<ProcessHandle>) -> Capture,
) -> Option<(Stream, Peer, Capture)> {
    let stream = match accepted {
        Ok(stream) => stream,
        Err(e) => {
            tracing::warn!("accept: {e}");
            return None;
        }
    };
    let mut peer = match authorize(&stream, allowed_uid) {
        Ok(peer) => peer,
        Err(reason) => {
            tracing::warn!("conexión rechazada: {reason}");
            return None;
        }
    };
    tracing::debug!(uid = peer.uid, pid = ?peer.pid, "conexión aceptada");
    let process = identify(peer.pid, peer.process.take());
    Some((stream, peer, process))
}

/// Lee las credenciales del cliente y solo lo admite si es del uid permitido.
fn authorize(stream: &Stream, allowed_uid: u32) -> Result<Peer, String> {
    let peer = stream
        .peer()
        .map_err(|e| format!("sin credenciales del cliente (SO_PEERCRED): {e}"))?;
    check_uid(&peer, allowed_uid)?;
    Ok(peer)
}

fn check_uid(peer: &Peer, allowed_uid: u32) -> Result<(), String> {
    if peer.uid == allowed_uid {
        Ok(())
    } else {
        let pid = peer.pid.map_or_else(|| "?".to_owned(), |p| p.to_string());
        Err(format!(
            "uid {} (pid {pid}) no es el del daemon ({allowed_uid})",
            peer.uid
        ))
    }
}

/// Crea la carpeta de los sockets si falta y la deja `0700`. Falla, sin tocar sus permisos, si es
/// de otro usuario que `uid`; también si no ha quedado privada.
///
/// Comprueba la última carpeta de la ruta, no todas las anteriores: quien elige la ruta tiene que
/// ponerla dentro de carpetas que solo pueda modificar el propio usuario o el administrador.
fn create_private_dir(dir: &Path, uid: u32) -> anyhow::Result<()> {
    with_socket_path_context(
        std::fs::create_dir_all(dir),
        "crear la carpeta del socket; comprueba los permisos de su carpeta contenedora o cambia OMABOT_SOCKET",
    )?;
    let owner = with_socket_path_context(
        std::fs::metadata(dir),
        "comprobar la carpeta del socket; revisa OMABOT_SOCKET y sus permisos",
    )?
    .uid();
    anyhow::ensure!(
        owner == uid,
        "la carpeta del socket, {}, es de otro usuario; cambia OMABOT_SOCKET",
        dir.display()
    );
    with_socket_path_context(
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)),
        "proteger la carpeta del socket con permisos privados; revisa los permisos o cambia OMABOT_SOCKET",
    )?;
    check_private_dir(dir, uid)
}

/// Hay sistemas de ficheros que aceptan el cambio de permisos y no lo aplican: se mira cómo ha
/// quedado.
fn check_private_dir(dir: &Path, uid: u32) -> anyhow::Result<()> {
    let meta = with_socket_path_context(
        std::fs::metadata(dir),
        "comprobar la carpeta del socket; revisa OMABOT_SOCKET y sus permisos",
    )?;
    let mode = meta.permissions().mode() & 0o777;
    anyhow::ensure!(
        meta.is_dir() && meta.uid() == uid && mode == 0o700,
        "la carpeta del socket, {}, no es privada (modo {mode:o}, se esperaba 700); cambia OMABOT_SOCKET",
        dir.display()
    );
    Ok(())
}

fn data_directory_error(failure: &str, action: &str) -> String {
    format!("No se pudo {failure}; {action}.")
}

fn create_private_data_dir(dir: &Path) -> anyhow::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    with_data_directory_context(
        builder.create(dir),
        "crear la carpeta de datos",
        "comprueba los permisos de la carpeta contenedora o elige otra ubicación para los datos",
    )
}

fn with_data_directory_context<T, E>(
    result: Result<T, E>,
    failure: &str,
    action: &str,
) -> anyhow::Result<T>
where
    E: std::error::Error + Send + Sync + 'static,
{
    result.with_context(|| data_directory_error(failure, action))
}

fn socket_path_error(failure: &str) -> String {
    format!(
        "No se pudo {failure}; comprueba que no haya otro omabotd usando la ruta, mueve el socket huérfano si lo hay o cambia OMABOT_SOCKET."
    )
}

fn with_socket_path_context<T, E>(result: Result<T, E>, failure: &str) -> anyhow::Result<T>
where
    E: std::error::Error + Send + Sync + 'static,
{
    result.with_context(|| socket_path_error(failure))
}

#[cfg(test)]
mod startup_diagnostic_tests {
    use super::{with_data_directory_context, with_socket_path_context};

    #[test]
    fn first_startup_diagnostics_are_actionable_and_in_spanish() {
        let data = with_data_directory_context::<(), _>(
            Err(std::io::Error::other("fallo simulado")),
            "crear la carpeta de datos",
            "comprueba los permisos o elige otra ubicación",
        )
        .unwrap_err()
        .to_string();
        assert!(data.starts_with("No se pudo crear la carpeta de datos"));
        assert!(data.contains("comprueba los permisos"));

        let socket = with_socket_path_context::<(), _>(
            Err(std::io::Error::other("fallo simulado")),
            "preparar el socket local",
        )
        .unwrap_err()
        .to_string();
        assert!(socket.starts_with("No se pudo preparar el socket local"));
        assert!(socket.contains("mueve el socket huérfano"));
        assert!(socket.contains("cambia OMABOT_SOCKET"));
    }
}

/// Cerrojo que se suelta de forma explícita: un hijo puede conservar el descriptor entre fork y
/// exec, incluso con CLOEXEC, y cerrarlo aquí no bastaría para que otro daemon lo tome.
struct HeldLock(File);

impl Drop for HeldLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn acquire_lock(path: &Path) -> anyhow::Result<HeldLock> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("abriendo cerrojo {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(HeldLock(file)),
        Err(TryLockError::WouldBlock) => {
            anyhow::bail!("ya hay un omabotd en marcha (cerrojo {})", path.display())
        }
        Err(TryLockError::Error(e)) => Err(e).context("tomando el cerrojo"),
    }
}

/// Reserva la carpeta de datos frente a otro omabotd con otro socket y frente a
/// `omabot uninstall --purge`, que toma el mismo cerrojo. Si el sistema de ficheros no admite
/// cerrojos, el daemon sigue sin él; esa orden, en cambio, se niega.
#[cfg(not(target_os = "linux"))]
fn reserve_data_dir(dir: &Path) -> anyhow::Result<Option<File>> {
    // Con los mismos permisos con que la crearía el store.
    std::fs::create_dir_all(dir)
        .with_context(|| format!("abriendo la base de datos en {}", dir.display()))?;
    match omabot_proto::ownership::lock_data_dir(dir) {
        Ok(lock) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => anyhow::bail!(
            "ya hay un omabotd en marcha con la carpeta de datos {}, o se está desinstalando",
            dir.display()
        ),
        Err(TryLockError::Error(error)) => {
            tracing::warn!("no se pudo reservar la carpeta de datos: {error}");
            Ok(None)
        }
    }
}

#[derive(serde::Deserialize)]
struct UpdateMessage {
    id: u64,
    req: omabot_proto::update::UpdateRequest,
}

fn authorize_update(
    hub: &Hub,
    conn_id: u64,
    reader: &impl ProcessReader,
) -> Result<(), &'static str> {
    use crate::peer_process::Denial;
    if !hub
        .client_info(conn_id)
        .is_some_and(|c| !c.client.is_empty() && c.client != crate::hub::merge::MCP_CLIENT)
    {
        return Err("se requiere un cliente presentado");
    }
    let verified = hub
        .client_process(conn_id)
        .and_then(|process| process.verify(reader));
    if let Err(reason) = verified
        && reason != Denial::WritableExecutable
    {
        return Err(reason.message());
    }
    Ok(())
}

fn update_line(hub: &Hub, conn_id: u64, reader: &impl ProcessReader, msg: UpdateMessage) -> String {
    let id = msg.id;
    if let Err(message) = authorize_update(hub, conn_id, reader) {
        return error_line(id, ErrorCode::Forbidden, message);
    }
    match hub.update_status(msg.req) {
        Ok(reply) => to_line(&serde_json::json!({"kind":"reply", "id":id, "reply":reply})),
        Err((code, message)) => error_line(id, code, &message),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagerMessage {
    id: u64,
    req: omabot_proto::vault::ManagerRequest,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentImportMessage {
    id: u64,
    req: omabot_proto::agent_import::AgentImportRequest,
}

/// Traer un agente (#1604): solo la aplicación de escritorio verificada. No llega por MCP ni por
/// la CLI, así que un bot no lo tiene entre sus herramientas.
async fn agent_import_line(hub: &Hub, desktop: bool, msg: AgentImportMessage) -> String {
    use omabot_proto::agent_import::{AgentImportReply, AgentImportRequest};
    if !desktop {
        return error_line(
            msg.id,
            ErrorCode::Forbidden,
            "se requiere la aplicación de escritorio",
        );
    }
    let writes = matches!(
        msg.req,
        AgentImportRequest::Create { .. }
            | AgentImportRequest::AddSkill { .. }
            | AgentImportRequest::Undo { .. }
    );
    let reply = hub.agent_import(msg.req);
    if writes {
        let refused = matches!(reply, AgentImportReply::Refused { .. });
        hub.persist_receipt(
            crate::hub::receipts::ReceiptDraft::new(
                "instalacion",
                if refused { "fallida" } else { "completada" },
            )
            .operation("agente_traido")
            .actor(omabot_proto::ReceiptActor::Client),
        )
        .await;
    }
    to_line(&serde_json::json!({"kind":"reply","id":msg.id,"reply":reply}))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GoogleMessage {
    id: u64,
    req: omabot_proto::google::GoogleRequest,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AutonomyMessage {
    id: u64,
    req: omabot_proto::autonomy::AutonomyRequest,
}

struct PrivateClient<'a, R> {
    hub: &'a Hub,
    id: u64,
    reader: &'a R,
    selector: crate::password_manager::Selector,
}

impl<R: ProcessReader> PrivateClient<'_, R> {
    /// `seen`, de [`Hub::observe_client`] para esta misma petición.
    fn desktop(&self, seen: &impl ProcessReader) -> bool {
        if !cfg!(target_os = "linux") {
            return false;
        }
        if self
            .hub
            .client_info(self.id)
            .is_none_or(|c| c.client != "omabot-desktop")
        {
            return false;
        }
        let Ok(peer) = self.hub.client_process(self.id) else {
            return false;
        };
        let Ok(daemon) = std::env::current_exe() else {
            return false;
        };
        // Mismo conjunto de binarios, también para instalaciones locales del usuario.
        peer.image.exe == daemon.with_file_name("omabot-desktop")
            && authorize_update(self.hub, self.id, seen).is_ok()
    }

    /// El modo Autónomo (#1765): verlo y apagarlo, cualquier cliente presentado; encenderlo, la
    /// aplicación instalada, que se vuelve a comprobar tras el diálogo del sistema.
    async fn autonomy(&self, msg: AutonomyMessage) -> String
    where
        R: Sync,
    {
        let id = msg.id;
        let presented = self.hub.client_info(self.id);
        if presented.is_none_or(|c| c.client.is_empty()) {
            return error_line(
                id,
                ErrorCode::Forbidden,
                "se requiere un cliente presentado",
            );
        }
        let seen = self.hub.observe_client(self.id, self.reader).await;
        let app = self
            .desktop(&seen)
            .then(|| self.hub.client_process(self.id));
        let app = app.and_then(Result::ok).map(|p| crate::human_act::Subject {
            pid: p.pid(),
            start_ticks: p.image.start_ticks,
            uid: rustix::process::geteuid().as_raw(),
        });
        let still_app = || async {
            let seen = self.hub.observe_client(self.id, self.reader).await;
            self.desktop(&seen)
        };
        let polkit = crate::human_act::Polkit::system();
        let checks = crate::hub::autonomy::Checks {
            app,
            still_app,
            confined: || self.hub.probe_confinement(),
            polkit: &polkit,
        };
        match self.hub.autonomy(msg.req, checks).await {
            Ok(reply) => to_line(&serde_json::json!({"kind":"reply","id":id,"reply":reply})),
            Err((code, message)) => error_line(id, code, &message),
        }
    }
}

/// Siguiente petición válida de la conexión; `None` si el cliente ha terminado o hay que
/// cerrarla. Lo que no se entiende se contesta con `bad_request` y se sigue leyendo.
async fn read_message<R: ProcessReader + Sync>(
    reader: &mut (impl AsyncBufRead + Unpin),
    max_line: usize,
    out: &crate::tools::ReplySender,
    mut private: Option<&mut PrivateClient<'_, R>>,
) -> std::io::Result<Option<ClientMessage>> {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        // Más que `max_line` es un cliente roto o malicioso: se le responde
        // `message_too_large` y se cierra su conexión (las demás siguen).
        let n = (&mut *reader)
            .take(max_line as u64 + 1)
            .read_until(b'\n', &mut buf)
            .await?;
        if n == 0 {
            return Ok(None); // EOF
        }
        if buf.last() != Some(&b'\n') && buf.len() > max_line {
            tracing::warn!(max_line, "línea demasiado larga: se cierra la conexión");
            let _ = out
                .send(error_line(
                    0,
                    ErrorCode::MessageTooLarge,
                    &format!("línea demasiado larga (máximo {max_line} bytes)"),
                ))
                .await;
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        match serde_json::from_str(text) {
            Ok(msg) => return Ok(Some(msg)),
            Err(e) => {
                if let Some(client) = private.as_deref_mut()
                    && let Ok(msg) = serde_json::from_str::<ManagerMessage>(text)
                {
                    let seen = client.hub.observe_client(client.id, client.reader).await;
                    let line = if client.desktop(&seen) {
                        let Some(reply) =
                            client.selector.handle(client.hub, msg.req, reader).await?
                        else {
                            return Ok(None);
                        };
                        to_line(&serde_json::json!({"kind":"reply","id":msg.id,"reply":reply}))
                    } else {
                        error_line(
                            msg.id,
                            ErrorCode::Forbidden,
                            "se requiere la aplicación de escritorio",
                        )
                    };
                    if out.send(line).await.is_err() {
                        return Ok(None);
                    }
                    continue;
                }
                // La cuenta de Google (#1654), con la misma puerta: ni bots ni puente MCP.
                if let Some(client) = private.as_deref()
                    && let Ok(msg) = serde_json::from_str::<GoogleMessage>(text)
                {
                    let seen = client.hub.observe_client(client.id, client.reader).await;
                    let line = if client.desktop(&seen) {
                        let reply = client.hub.google(msg.req).await;
                        to_line(&serde_json::json!({"kind":"reply","id":msg.id,"reply":reply}))
                    } else {
                        error_line(
                            msg.id,
                            ErrorCode::Forbidden,
                            "se requiere la aplicación de escritorio",
                        )
                    };
                    if out.send(line).await.is_err() {
                        return Ok(None);
                    }
                    continue;
                }
                if let Some(client) = private.as_deref()
                    && let Ok(msg) = serde_json::from_str::<AutonomyMessage>(text)
                {
                    if out.send(client.autonomy(msg).await).await.is_err() {
                        return Ok(None);
                    }
                    continue;
                }
                if let Some(client) = private.as_deref()
                    && let Ok(msg) = serde_json::from_str::<AgentImportMessage>(text)
                {
                    let seen = client.hub.observe_client(client.id, client.reader).await;
                    let line = agent_import_line(client.hub, client.desktop(&seen), msg).await;
                    if out.send(line).await.is_err() {
                        return Ok(None);
                    }
                    continue;
                }
                if let Some(client) = private.as_deref()
                    && let Ok(msg) = serde_json::from_str::<UpdateMessage>(text)
                {
                    let seen = client.hub.observe_client(client.id, client.reader).await;
                    if out
                        .send(update_line(client.hub, client.id, &seen, msg))
                        .await
                        .is_err()
                    {
                        return Ok(None);
                    }
                    continue;
                }
                let id = serde_json::from_str::<serde_json::Value>(text)
                    .ok()
                    .and_then(|v| v.get("id").and_then(|i| i.as_u64()))
                    .unwrap_or(0);
                let _ = out
                    .send(error_line(
                        id,
                        ErrorCode::BadRequest,
                        &format!("petición inválida: {e}"),
                    ))
                    .await;
            }
        }
    }
}

/// Conexión por el socket de herramientas (#113): solo `tool_list` y `tool_call`, cada una con
/// su token. Lo demás se rechaza aquí, sin llegar al `Hub`.
async fn handle_tools_conn(
    hub: Arc<Hub>,
    stream: Stream,
    peer: Peer,
    process: Capture,
) -> anyhow::Result<()> {
    // En `list_clients` sale como el puente: lo dice el socket, no un `hello`.
    let conn = hub.connect_client(peer.pid, process);
    hub.identify_client(conn.conn_id, crate::hub::merge::MCP_CLIENT, None);
    let (read_half, write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let (out_tx, out_rx) = crate::tools::ReplySender::channel();
    let mut connection_tasks = JoinSet::new();
    let (progress_tx, progress_rx) = watch::channel(Instant::now());
    connection_tasks.spawn(write_replies(write_half, out_rx, progress_tx));

    while let Some(msg) =
        read_message::<ProcReader>(&mut reader, hub.max_line(), &out_tx, None).await?
    {
        if crate::tools::is_tool_request(&msg.req) {
            crate::tools::spawn_request(hub.clone(), msg, out_tx.clone());
            continue;
        }
        tracing::warn!(pid = ?peer.pid, "petición rechazada en el socket de herramientas");
        let refused = error_line(
            msg.id,
            ErrorCode::Forbidden,
            "por esta conexión solo se pueden listar y llamar herramientas",
        );
        if out_tx.send(refused).await.is_err() {
            break;
        }
    }

    drop(out_tx);
    drain_connection_tasks(
        connection_tasks,
        progress_rx,
        CONNECTION_DRAIN_IDLE,
        CONNECTION_DRAIN_TOTAL,
    )
    .await;
    Ok(())
}

async fn handle_conn(
    hub: Arc<Hub>,
    (read_half, write_half): (
        impl tokio::io::AsyncRead + Unpin,
        impl AsyncWrite + Unpin + Send + 'static,
    ),
    peer: Peer,
    process: impl Into<Capture>,
    process_reader: impl ProcessReader + Sync,
) -> anyhow::Result<()> {
    // Alta en `list_clients` mientras dure la conexión (se da de baja al salir).
    let conn = hub.connect_client(peer.pid, process);
    let mut reader = BufReader::new(read_half);

    // Un único escritor por conexión: respuestas y eventos pasan por este canal, así
    // nunca se intercalan líneas a medias.
    let (out_tx, out_rx) = crate::tools::ReplySender::channel();
    // Al apagar el daemon se cancela handle_conn. Sus tareas no pueden quedar
    // separadas: el escritor mantendría abierto el socket de un suscriptor.
    let mut connection_tasks = JoinSet::new();
    let (progress_tx, progress_rx) = watch::channel(Instant::now());
    connection_tasks.spawn(write_replies(write_half, out_rx, progress_tx));

    let max_line = hub.max_line();
    let mut ci_forwarders = tokio::task::JoinSet::new();
    let mut forwarder: Option<tokio::task::AbortHandle> = None;
    let mut private = PrivateClient {
        hub: &hub,
        id: conn.conn_id,
        reader: &process_reader,
        selector: Default::default(),
    };
    let result = loop {
        let Some(msg) = read_message(&mut reader, max_line, &out_tx, Some(&mut private)).await?
        else {
            break Ok(());
        };
        if crate::tools::is_tool_request(&msg.req) {
            crate::tools::spawn_request(hub.clone(), msg, out_tx.clone());
            continue;
        }
        // La aprobación de merge necesita saber qué cliente la manda (#68): los bots, por el
        // puente MCP, no pueden.
        if let Request::ApproveMerge { task_id, head_sha } = &msg.req {
            let (hub, out) = (hub.clone(), out_tx.clone());
            let client = hub.client_info(conn.conn_id);
            let (id, task_id, head_sha) = (msg.id, *task_id, head_sha.clone());
            tokio::spawn(async move {
                let reply = hub.approve_merge_from(client, task_id, head_sha).await;
                let _ = out.send(to_line(&ServerMessage::Reply { id, reply })).await;
            });
            continue;
        }
        // Quitar algo de la bandeja también es cosa de la persona (#537).
        if let Request::DismissAttention { key } = &msg.req {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            let reply = hub.dismiss_attention_from(conn.conn_id, key, &seen);
            let line = to_line(&ServerMessage::Reply { id: msg.id, reply });
            let _ = out_tx.send(line).await;
            continue;
        }
        if matches!(&msg.req, Request::ClearAttention) {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            let reply = hub.clear_attention_from(conn.conn_id, &seen);
            let line = to_line(&ServerMessage::Reply { id: msg.id, reply });
            let _ = out_tx.send(line).await;
            continue;
        }
        if let Request::RestoreAttention { keys } = &msg.req {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            let reply = hub.restore_attention_from(conn.conn_id, keys, &seen);
            let line = to_line(&ServerMessage::Reply { id: msg.id, reply });
            let _ = out_tx.send(line).await;
            continue;
        }
        if let Request::DismissOnboarding { bot_id } = &msg.req {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            let reply = hub.dismiss_onboarding_from(conn.conn_id, *bot_id, &seen);
            let line = to_line(&ServerMessage::Reply { id: msg.id, reply });
            let _ = out_tx.send(line).await;
            continue;
        }
        if let Request::CancelUnassignedTask { task_id } = &msg.req {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            let reply = hub.cancel_unassigned_task_from(conn.conn_id, *task_id, &seen);
            let line = to_line(&ServerMessage::Reply { id: msg.id, reply });
            let _ = out_tx.send(line).await;
            continue;
        }
        if let Request::AssignUnassignedTask {
            task_id,
            bot_id,
            expected_updated_at_ms,
        } = &msg.req
        {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            let reply = hub.assign_unassigned_task_from(
                conn.conn_id,
                *task_id,
                *bot_id,
                *expected_updated_at_ms,
                &seen,
            );
            let line = to_line(&ServerMessage::Reply { id: msg.id, reply });
            let _ = out_tx.send(line).await;
            continue;
        }
        let is_hello = match &msg.req {
            Request::Hello {
                client,
                client_version,
                ..
            } => {
                // Registro de auditoría: quién se conecta, con qué cliente.
                tracing::info!(
                    uid = peer.uid,
                    pid = ?peer.pid,
                    conn = conn.conn_id,
                    client = %client,
                    version = client_version.as_deref().unwrap_or("?"),
                    "cliente conectado"
                );
                hub.identify_client(conn.conn_id, client, client_version.as_deref());
                true
            }
            _ => false,
        };
        if msg.req.is_slow() {
            // Red, procesos o llavero: se atiende aparte y la respuesta llega cuando esté
            // (las respuestas se emparejan por `id`, el orden no importa).
            let (hub, out) = (hub.clone(), out_tx.clone());
            tokio::spawn(async move {
                let (reply, _) = hub.handle(msg.req).await;
                let _ = out
                    .send(to_line(&ServerMessage::Reply { id: msg.id, reply }))
                    .await;
            });
            continue;
        }
        let (mut reply, after) = hub.handle(msg.req).await;
        if let Reply::Hello { capabilities, .. } = &mut reply {
            let seen = hub.observe_client(conn.conn_id, &process_reader).await;
            if authorize_update(&hub, conn.conn_id, &seen).is_ok() {
                capabilities.push(omabot_proto::update::UPDATE_CAPABILITY.into());
                if private.desktop(&seen) {
                    capabilities.push(omabot_proto::vault::MANAGER_CAPABILITY.into());
                    capabilities.push(omabot_proto::agent_import::AGENT_IMPORT_CAPABILITY.into());
                    capabilities.push(omabot_proto::google::GOOGLE_CAPABILITY.into());
                    capabilities
                        .push(omabot_proto::tasks::ASSIGN_UNASSIGNED_TASK_CAPABILITY.into());
                    if hub.autonomy_available() {
                        capabilities.push(omabot_proto::autonomy::AUTONOMY_CAPABILITY.into());
                    }
                }
            }
        }
        let fatal = is_hello && matches!(reply, Reply::Error { .. });
        if is_hello {
            // El nombre, versión y credenciales del cliente no forman parte del libro.
            hub.persist_receipt(
                crate::hub::receipts::ReceiptDraft::new(
                    "conexion",
                    if fatal { "denegada" } else { "completada" },
                )
                .operation("socket_local")
                .actor(omabot_proto::ReceiptActor::Client),
            )
            .await;
        }
        let sent = out_tx
            .send(to_line(&ServerMessage::Reply { id: msg.id, reply }))
            .await
            .is_ok();
        let after = match after {
            After::RunCi(job, rx) => {
                tokio::spawn(hub.clone().run_turn(job));
                if sent {
                    while ci_forwarders.try_join_next().is_some() {}
                    ci_forwarders.spawn(forward_ci(msg.id, rx, out_tx.clone()));
                }
                After::Nothing
            }
            other => other,
        };
        if !sent {
            break Ok(());
        }
        if fatal {
            break Ok(()); // Versión de protocolo incompatible: cerrar.
        }
        match after {
            After::Nothing | After::RunCi(..) => {}
            After::Subscribe(sub) => {
                // Una segunda suscripción en la misma conexión no cambia nada.
                if forwarder.is_none() {
                    forwarder = Some(connection_tasks.spawn(forward_events(
                        hub.clone(),
                        *sub,
                        out_tx.clone(),
                    )));
                }
            }
            After::RunTurn(job) => {
                // El turno vive aunque el cliente se desconecte: el resultado queda guardado
                // y lo ven los demás suscriptores.
                tokio::spawn(hub.clone().run_turn(job));
            }
            After::RunGroup(job) => {
                // Igual, con los turnos de un chat de grupo en fila.
                tokio::spawn(hub.clone().run_group(job));
            }
        }
    };

    if let Some(f) = forwarder {
        f.abort();
    }
    ci_forwarders.shutdown().await;
    drop(out_tx);
    drain_connection_tasks(
        connection_tasks,
        progress_rx,
        CONNECTION_DRAIN_IDLE,
        CONNECTION_DRAIN_TOTAL,
    )
    .await;
    result
}

pub(crate) async fn write_replies(
    mut socket: impl AsyncWrite + Unpin,
    mut replies: mpsc::Receiver<crate::tools::Outgoing>,
    progress: watch::Sender<Instant>,
) {
    while let Some(reply) = replies.recv().await {
        let mut remaining = reply.line.as_bytes();
        while !remaining.is_empty() {
            match socket.write(remaining).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    remaining = &remaining[n..];
                    progress.send_replace(Instant::now());
                }
            }
        }
        reply.written();
    }
}

async fn drain_connection_tasks(
    mut tasks: JoinSet<()>,
    mut progress: watch::Receiver<Instant>,
    idle: Duration,
    total: Duration,
) {
    // EOF al leer no implica que el cliente esté leyendo nuestras respuestas.
    // Los productores ya se han cerrado. Deja salir la cola mientras avance.
    let started = Instant::now();
    let mut timer = std::pin::pin!(tokio::time::sleep_until(started + idle));
    let mut total_timer = std::pin::pin!(tokio::time::sleep_until(started + total));
    let mut writer_open = true;
    loop {
        tokio::select! {
            biased;
            _ = &mut total_timer => break,
            changed = progress.changed(), if writer_open => {
                writer_open = changed.is_ok();
                if writer_open {
                    timer.as_mut().reset(started.max(*progress.borrow_and_update()) + idle);
                }
            }
            joined = tasks.join_next() => {
                if joined.is_none() {
                    break;
                }
            }
            _ = &mut timer => break,
        }
    }
    // Al vencer el plazo, soltar el JoinSet cancela las tareas que aún queden.
}

/// Las actualizaciones de CI solo llegan al cliente que lanzó esa ejecución.
async fn forward_ci(
    id: u64,
    mut rx: tokio::sync::broadcast::Receiver<Reply>,
    out: crate::tools::ReplySender,
) {
    loop {
        let reply = match rx.recv().await {
            Ok(reply) => reply,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Reply::Error {
                code: ErrorCode::Internal,
                message: "se perdieron eventos de CI: el cliente no los leyó a tiempo".into(),
                keyring_status: None,
            },
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        let done = matches!(reply, Reply::RunFinished { .. } | Reply::Error { .. });
        if out
            .send(to_line(&ServerMessage::Reply { id, reply }))
            .await
            .is_err()
            || done
        {
            return;
        }
    }
}

/// Empuja eventos a un cliente suscrito: primero, si se reanuda, los del log posteriores a
/// su `after_seq` hasta la frontera `last_seq`; después, los del bus en vivo con `seq` mayor.
async fn forward_events(hub: Arc<Hub>, sub: Subscription, out: crate::tools::ReplySender) {
    let Subscription {
        mut rx,
        last_seq,
        replay_after,
    } = sub;
    if let Some(mut after) = replay_after {
        while after < last_seq {
            let chunk = match hub.logged_events_after(after, REPLAY_CHUNK) {
                Ok(chunk) => chunk,
                Err(e) => {
                    tracing::error!("no se pudo leer el log de eventos: {e}");
                    let event = Event::Error {
                        message: format!("no se pudieron reenviar los eventos perdidos: {e}"),
                        bot_id: None,
                        message_id: None,
                        task_id: None,
                    };
                    let _ = out
                        .send(to_line(&ServerMessage::Event { event, seq: None }))
                        .await;
                    break;
                }
            };
            if chunk.is_empty() {
                break;
            }
            for logged in chunk {
                if logged.seq > last_seq {
                    // Ya llegará en vivo por `rx`.
                    after = last_seq;
                    break;
                }
                after = logged.seq;
                let line = to_line(&ServerMessage::Event {
                    event: logged.event,
                    seq: Some(logged.seq),
                });
                if out.send(line).await.is_err() {
                    return;
                }
            }
        }
    }
    loop {
        let (event, seq) = match rx.recv().await {
            // Lo que ya está antes de la frontera se ha reenviado desde el log (o el
            // cliente ya lo tenía).
            Ok(Published { seq: Some(s), .. }) if s <= last_seq => continue,
            Ok(Published { seq, event }) => (event, seq),
            Err(broadcast::error::RecvError::Lagged(n)) => (
                Event::Error {
                    message: format!("cliente lento: se han perdido {n} eventos"),
                    bot_id: None,
                    message_id: None,
                    task_id: None,
                },
                None,
            ),
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if out
            .send(to_line(&ServerMessage::Event { event, seq }))
            .await
            .is_err()
        {
            return;
        }
    }
}

fn error_line(id: u64, code: ErrorCode, message: &str) -> String {
    to_line(&ServerMessage::Reply {
        id,
        reply: Reply::Error {
            code,
            message: message.to_owned(),
            keyring_status: None,
        },
    })
}

#[cfg(test)]
#[path = "../tests/update_drain.rs"]
mod scenarios;

#[cfg(test)]
mod update_drain {
    use super::*;
    use crate::peer_process::fixture::FakeProcess;

    fn connect(hub: &Arc<Hub>) -> tokio::io::DuplexStream {
        let reader = FakeProcess::app();
        let peer = Peer {
            uid: 1000,
            pid: Some(41),
            process: None,
        };
        let process = PeerProcess::capture_fake(41, &reader);
        let (client, server) = tokio::io::duplex(65536);
        tokio::spawn(handle_conn(
            hub.clone(),
            tokio::io::split(server),
            peer,
            process,
            reader,
        ));
        client
    }

    #[tokio::test]
    async fn preserves_pending_and_incoming_across_restart() {
        let dir = Hub::test_tempdir("update-");
        let start = || {
            Hub::for_tests_in(
                dir.path().into(),
                omabot_store::Store::open(dir.path()).unwrap(),
            )
        };
        let hub = start();
        let a = hub.test_bot("Uno", &[]);
        let b = hub.test_bot("Dos", &[]);
        let ids = scenarios::drain(connect(&hub), &a, &b).await;
        hub.shutdown().await;
        hub.close_database().await;
        drop(hub);
        let hub = start();
        hub.resume_queue();
        scenarios::resumed(connect(&hub), [&a, &b], ids).await;
    }

    #[tokio::test]
    async fn only_owner_can_cancel() {
        let hub = Hub::for_tests();
        scenarios::cancel(|| connect(&hub), &hub.test_bot("Tres", &[])).await;
    }

    #[tokio::test]
    async fn prepare_renews_but_query_does_not() {
        let hub = Hub::for_tests();
        scenarios::expires(connect(&hub), &hub.test_bot("Cinco", &[])).await;
    }

    #[tokio::test]
    async fn lost_updater_expires() {
        let hub = Hub::for_tests();
        scenarios::lost(|| connect(&hub), &hub.test_bot("Cuatro", &[])).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    mod socket_activation;

    #[test]
    fn socket_lock_is_released_even_if_a_child_keeps_the_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("omabotd.sock.lock");
        let lock = acquire_lock(&path).unwrap();
        // Simula el descriptor que hereda un hijo entre fork y exec.
        let inherited = lock.0.try_clone().unwrap();
        assert!(acquire_lock(&path).is_err());
        drop(lock);
        acquire_lock(&path).unwrap();
        drop(inherited);
    }

    #[test]
    fn occupied_lock_does_not_create_new_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("run/omabotd.sock");
        config.data_dir = dir.path().join("new-data");
        std::fs::create_dir_all(config.socket_path.parent().unwrap()).unwrap();
        let _lock = acquire_lock(&config.lock_path()).unwrap();

        assert!(
            Daemon::bind_with_installation(config.clone(), Some(uuid::Uuid::now_v7())).is_err()
        );
        assert!(!config.data_dir.exists());
    }

    /// Un permiso de antes del reinicio no sirve después (#1765).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn starting_withdraws_confined_run_tickets() {
        use crate::confine::tickets::{self, Order};
        let dir = tempfile::Builder::new()
            .prefix("ob-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut config = Config::from_env().unwrap();
        config.secrets = crate::SecretsBackend::Memory;
        config.socket_path = dir.path().join("run/omabotd.sock");
        config.data_dir = dir.path().join("data");
        std::fs::create_dir_all(config.socket_path.parent().unwrap()).unwrap();
        let order = Order {
            worktree: dir.path().into(),
            git: None,
            order: "true".into(),
            explain: false,
        };
        let root = tickets::root(&config.data_dir);
        let ticket = tickets::issue(&root, order.clone()).unwrap();
        assert!(ticket.join("order.json").exists());
        // De otra carpeta, a medias y con la copia estropeada: no se puede reponer.
        let tree = dir.path().join("tarea");
        std::fs::create_dir(&tree).unwrap();
        let worktree = tree.clone();
        let broken = tickets::issue(&root, Order { worktree, ..order }).unwrap();
        std::fs::rename(broken.join("order.json"), broken.join("taken.json")).unwrap();
        std::fs::write(broken.join("before"), "estropeada").unwrap();

        let daemon = Daemon::bind(config).unwrap();
        assert!(!ticket.exists());
        assert!(broken.exists());
        assert!(daemon.hub.unrestored(&tree));
        assert!(!daemon.hub.unrestored(dir.path()));
    }

    #[tokio::test]
    async fn newly_created_data_directory_has_private_permissions() {
        let dir = tempfile::Builder::new()
            .prefix("ob-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("omabotd.sock");
        config.data_dir = dir.path().join("data");

        let daemon = Daemon::bind(config.clone()).unwrap();
        drop(daemon);

        assert_eq!(
            config.data_dir.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(
            config
                .data_dir
                .join(omabot_proto::ownership::MARKER_FILE)
                .is_file()
        );
    }

    #[tokio::test]
    async fn existing_data_directory_permissions_are_preserved() {
        let dir = tempfile::Builder::new()
            .prefix("ob-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("omabotd.sock");
        config.data_dir = dir.path().join("data");
        std::fs::create_dir(&config.data_dir).unwrap();
        std::fs::set_permissions(&config.data_dir, std::fs::Permissions::from_mode(0o750)).unwrap();

        let daemon = Daemon::bind(config.clone()).unwrap();
        drop(daemon);

        assert_eq!(
            config.data_dir.metadata().unwrap().permissions().mode() & 0o777,
            0o750
        );
    }

    /// Lo que hace `omabot uninstall --purge`, con un daemon que usa otro socket.
    #[test]
    fn a_reserved_data_directory_stops_the_start_before_opening_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("run/omabotd.sock");
        config.data_dir = dir.path().join("data");
        std::fs::create_dir(&config.data_dir).unwrap();
        let _held = omabot_proto::ownership::lock_data_dir(&config.data_dir).unwrap();

        let error = Daemon::bind(config.clone()).err().expect("debía fallar");
        assert!(error.to_string().contains("carpeta de datos"), "{error:#}");
        assert_eq!(std::fs::read_dir(&config.data_dir).unwrap().count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installation_does_not_open_a_profile_created_before_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("run/omabotd.sock");
        config.data_dir = dir.path().join("data");
        assert!(omabot_proto::ownership::create_for_new_directory(&config.data_dir).unwrap());
        let db = config.data_dir.join(omabot_store::DB_FILE);
        std::fs::write(&db, b"base ajena").unwrap();

        let error = Daemon::bind_with_installation(config, Some(uuid::Uuid::now_v7()))
            .err()
            .unwrap();
        assert!(error.to_string().contains("no pertenece"));
        assert_eq!(std::fs::read(db).unwrap(), b"base ajena");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installation_can_only_reuse_its_own_claim() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let id = uuid::Uuid::now_v7();

        assert!(claim_installation_profile(&data, id).unwrap());
        assert!(!claim_installation_profile(&data, id).unwrap());
        assert!(claim_installation_profile(&data, uuid::Uuid::now_v7()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_reserved_new_profile_only_opens_for_its_installation() {
        let dir = tempfile::Builder::new()
            .prefix("ob-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("run/omabotd.sock");
        config.data_dir = dir.path().join("share/data");
        let id = uuid::Uuid::now_v7();
        reserve_installation_profile(&config.data_dir, id).unwrap();
        let receipt = config.data_dir.join(INSTALLATION_CHECK);
        assert_eq!(config.data_dir.metadata().unwrap().mode() & 0o777, 0o700);
        assert_eq!(receipt.metadata().unwrap().mode() & 0o777, 0o600);

        // Ninguna otra instancia lo abre, ni toma un cerrojo que estorbe al servicio.
        let mut other = config.clone();
        other.socket_path = dir.path().join("other/omabotd.sock");
        let error = Daemon::bind(other.clone()).err().unwrap();
        assert!(error.to_string().contains("reservado"), "{error:#}");
        assert!(!other.socket_path.parent().unwrap().exists());
        let error = Daemon::bind_with_installation(other, Some(uuid::Uuid::now_v7()))
            .err()
            .unwrap();
        assert!(error.to_string().contains("no pertenece"), "{error:#}");
        assert!(!config.data_dir.join(omabot_store::DB_FILE).exists());
        assert!(receipt.is_file());

        let daemon = Daemon::bind_with_installation(config.clone(), Some(id)).unwrap();
        assert!(!receipt.exists());
        assert!(config.data_dir.join(omabot_store::DB_FILE).is_file());
        drop(daemon);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reserving_a_profile_creates_private_parents_and_explains_a_shared_one() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("local/share");
        reserve_installation_profile(&parent.join("omabot"), uuid::Uuid::now_v7()).unwrap();
        for path in [parent.as_path(), parent.parent().unwrap()] {
            assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o700);
        }

        let shared = dir.path().join("compartida");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o775)).unwrap();
        let error = reserve_installation_profile(&shared.join("omabot"), uuid::Uuid::now_v7())
            .unwrap_err()
            .to_string();
        assert!(error.contains("sin escritura para otros"), "{error}");
        assert_eq!(std::fs::read_dir(&shared).unwrap().count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reserving_a_profile_never_replaces_an_existing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();

        assert!(reserve_installation_profile(&data, uuid::Uuid::now_v7()).is_err());
        assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installation_restricts_the_profile_even_if_sqlite_cannot_open_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("run/omabotd.sock");
        config.data_dir = dir.path().join("data");
        let id = uuid::Uuid::now_v7();
        claim_installation_profile(&config.data_dir, id).unwrap();
        std::fs::set_permissions(&config.data_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir(config.data_dir.join(omabot_store::DB_FILE)).unwrap();

        assert!(Daemon::bind_with_installation(config.clone(), Some(id)).is_err());
        assert_eq!(config.data_dir.metadata().unwrap().mode() & 0o777, 0o700);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installation_reservation_excludes_other_sockets_and_rejects_a_changed_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::from_env().unwrap();
        config.socket_path = dir.path().join("run/other.sock");
        config.data_dir = dir.path().join("data");
        let id = uuid::Uuid::now_v7();
        claim_installation_profile(&config.data_dir, id).unwrap();
        let lock = lock_profile(&config.data_dir).unwrap();
        // Simula un descriptor heredado que sigue abierto al liberar el cerrojo.
        let inherited = lock.0.try_clone().unwrap();
        let error = Daemon::bind(config.clone()).err().unwrap();
        assert!(
            error
                .to_string()
                .contains("otro proceso está usando el perfil")
        );
        let receipt = config.data_dir.join(INSTALLATION_CHECK);
        std::fs::write(&receipt, format!("{}\n", id.simple())).unwrap();
        std::fs::set_permissions(&receipt, std::fs::Permissions::from_mode(0o600)).unwrap();
        drop(lock);

        let error = Daemon::bind(config.clone()).err().unwrap();
        assert!(error.to_string().contains("reservado"));
        let db = config.data_dir.join(omabot_store::DB_FILE);
        std::fs::write(&db, b"aparecio entre comprobaciones").unwrap();
        let error = Daemon::bind_with_installation(config.clone(), Some(id))
            .err()
            .unwrap();
        assert!(error.to_string().contains("base cambió"));
        assert_eq!(
            std::fs::read(&db).unwrap(),
            b"aparecio entre comprobaciones"
        );
        assert!(receipt.is_file());

        std::fs::remove_file(db).unwrap();
        let lock = lock_profile(&config.data_dir).unwrap();
        check_installation_snapshot(&config.data_dir, Some(id), false, &lock).unwrap();
        assert!(!receipt.exists());
        drop(inherited);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn opens_data_directory_under_linked_parent_without_marking_it() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::Builder::new()
            .prefix("ob-")
            .tempdir_in("/tmp")
            .unwrap();
        let actual = dir.path().join("actual");
        std::fs::create_dir(&actual).unwrap();
        let linked = dir.path().join("linked");
        symlink(&actual, &linked).unwrap();
        let data_dir = linked.join("data");

        assert!(omabot_proto::ownership::create_for_new_directory(&data_dir).is_err());
        omabot_store::Store::open(&data_dir).unwrap();
        assert!(actual.join("data").join(omabot_store::DB_FILE).exists());
        assert!(
            !actual
                .join("data")
                .join(omabot_proto::ownership::MARKER_FILE)
                .exists()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn group_writable_parent_uses_store_fallback_and_keeps_store_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let group_parent = dir.path().join("group-parent");
        std::fs::create_dir(&group_parent).unwrap();
        std::fs::set_permissions(&group_parent, std::fs::Permissions::from_mode(0o770)).unwrap();
        let data_dir = group_parent.join("data");

        assert!(!omabot_proto::ownership::create_for_new_directory(&data_dir).unwrap());
        omabot_store::Store::open(&data_dir).unwrap();
        assert!(data_dir.join(omabot_store::DB_FILE).is_file());
        assert!(!data_dir.join(omabot_proto::ownership::MARKER_FILE).exists());

        let reference = dir.path().join("reference");
        omabot_store::Store::open(&reference).unwrap();
        assert_eq!(
            std::fs::metadata(&data_dir).unwrap().mode() & 0o777,
            std::fs::metadata(&reference).unwrap().mode() & 0o777
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn marked_directory_is_private_and_parent_is_untouched() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().unwrap();
        let marked = dir.path().join("marked-parent/data");
        std::fs::create_dir_all(marked.parent().unwrap()).unwrap();
        let parent_mode = std::fs::metadata(marked.parent().unwrap()).unwrap().mode() & 0o777;

        assert!(omabot_proto::ownership::create_for_new_directory(&marked).unwrap());
        assert_eq!(std::fs::metadata(&marked).unwrap().mode() & 0o777, 0o700);

        omabot_store::Store::open(&marked).unwrap();

        assert_eq!(std::fs::metadata(&marked).unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            std::fs::metadata(marked.parent().unwrap()).unwrap().mode() & 0o777,
            parent_mode
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_parent_and_destination_modes_match_store() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().unwrap();
        let reference = dir.path().join("reference/a/b/data");
        let fallback = dir.path().join("fallback/a/b/data");
        assert!(omabot_proto::ownership::create_for_new_directory(&fallback).is_err());
        omabot_store::Store::open(&reference).unwrap();
        omabot_store::Store::open(&fallback).unwrap();

        for relative in ["", "a", "a/b", "a/b/data"] {
            let reference_path = dir.path().join("reference").join(relative);
            let fallback_path = dir.path().join("fallback").join(relative);
            assert_eq!(
                std::fs::metadata(reference_path).unwrap().mode() & 0o777,
                std::fs::metadata(fallback_path).unwrap().mode() & 0o777,
                "modo de {relative}"
            );
        }
    }

    #[tokio::test]
    async fn onboarding_and_update_require_a_presented_non_mcp_client_with_verified_peer() {
        let store = omabot_store::Store::open_in_memory().unwrap();
        let channel = store.create_channel("general").unwrap();
        let bot = store
            .seed_coordinator(
                &omabot_proto::BotSpec {
                    template: Some("coordinator".into()),
                    is_front: true,
                    ..omabot_proto::BotSpec::new("Coordi")
                },
                channel.id,
            )
            .unwrap();
        let hub = Hub::for_tests_owned_with(store, |_| {});
        for (name, capture, allowed) in [
            (None, true, false),
            (Some(""), true, false),
            (Some("omabotd-mcp"), true, false),
            (Some("omabot-desktop"), false, false),
            (Some("omabot-desktop"), true, true),
        ] {
            let peer = Peer {
                uid: 1000,
                pid: Some(41),
                process: None,
            };
            let reader = crate::peer_process::fixture::FakeProcess::app();
            let process = if capture {
                PeerProcess::capture_fake(41, &reader)
            } else {
                None
            };
            let (client, server) = tokio::io::duplex(65536);
            let serving = tokio::spawn(handle_conn(
                hub.clone(),
                tokio::io::split(server),
                peer,
                process,
                reader,
            ));
            let (read_half, mut writer) = tokio::io::split(client);
            let mut client = BufReader::new(read_half);
            let mut id = 0;
            if let Some(name) = name {
                assert!(matches!(
                    socket_request(
                        &mut client,
                        &mut writer,
                        &mut id,
                        Request::Hello {
                            protocol_version: omabot_proto::PROTOCOL_VERSION,
                            client: name.into(),
                            client_version: None,
                        }
                    )
                    .await,
                    Reply::Hello { capabilities, .. }
                        if capabilities.iter().any(|c| c == omabot_proto::update::UPDATE_CAPABILITY) == allowed
                            && !capabilities.iter().any(|c| c == omabot_proto::vault::MANAGER_CAPABILITY)
                ));
            }
            // Un hello de escritorio tampoco basta si la imagen no es la instalada.
            id += 1;
            let list = serde_json::json!({"id":id, "req":{"type":"manager_list"}});
            writer.write_all(to_line(&list).as_bytes()).await.unwrap();
            let mut denied = String::new();
            client.read_line(&mut denied).await.unwrap();
            assert!(matches!(
                serde_json::from_str::<ServerMessage>(&denied).unwrap(),
                ServerMessage::Reply {
                    reply: Reply::Error {
                        code: ErrorCode::Forbidden,
                        ..
                    },
                    ..
                }
            ));
            // Sin operación, solo una consulta autorizada llega a comprobar el UUID.
            id += 1;
            let query = serde_json::json!({"id": id, "req": omabot_proto::update::UpdateRequest {
                action: omabot_proto::update::UpdateAction::QueryUpdate,
                operation_id: uuid::Uuid::now_v7(),
            }});
            writer.write_all(to_line(&query).as_bytes()).await.unwrap();
            let mut line = String::new();
            client.read_line(&mut line).await.unwrap();
            let ServerMessage::Reply {
                id: response,
                reply: Reply::Error { code, .. },
            } = serde_json::from_str(&line).unwrap()
            else {
                panic!("consulta sin espera")
            };
            assert_eq!(response, id);
            assert_eq!(
                code,
                if allowed {
                    ErrorCode::Conflict
                } else {
                    ErrorCode::Forbidden
                }
            );
            let request = Request::DismissOnboarding { bot_id: bot.id };
            let reply = socket_request(&mut client, &mut writer, &mut id, request).await;
            if allowed {
                assert!(matches!(reply, Reply::Done), "{reply:?}");
            } else {
                assert!(
                    matches!(
                        reply,
                        Reply::Error {
                            code: ErrorCode::Forbidden,
                            ..
                        }
                    ),
                    "{reply:?}"
                );
            }
            let Reply::Status {
                onboarding_bot_id, ..
            } = socket_request(&mut client, &mut writer, &mut id, Request::Status).await
            else {
                panic!("falta status");
            };
            assert_eq!(onboarding_bot_id, (!allowed).then_some(bot.id));
            drop(writer);
            drop(client);
            tokio::time::timeout(Duration::from_secs(3), serving)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        }
    }

    /// Desde el servicio: lo que se pide antes de saber quién es espera, y si no se llega a
    /// saber, se niega. La conexión sigue atendiendo lo demás.
    #[tokio::test]
    async fn requests_wait_for_the_identity_asked_outside() {
        use crate::peer_process::fixture::{FakeOutside, FakeProcess};
        for answered in [true, false] {
            let hub =
                Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
            let inside = || FakeProcess {
                image: None,
                ..FakeProcess::app()
            };
            let outside = FakeOutside::new(FakeProcess::app());
            outside.hang();
            let capture = PeerProcess::capture_fake_outside(41, &inside(), Some(outside.clone()));
            let peer = Peer {
                uid: 1000,
                pid: Some(41),
                process: None,
            };
            let (client, server) = tokio::io::duplex(65536);
            let serving = tokio::spawn(handle_conn(
                hub.clone(),
                tokio::io::split(server),
                peer,
                capture,
                inside(),
            ));
            let (read_half, mut writer) = tokio::io::split(client);
            let mut client = BufReader::new(read_half);
            let hello = to_line(&serde_json::json!({"id":1,"req":{"type":"hello",
                "protocol_version": omabot_proto::PROTOCOL_VERSION, "client":"omabot-cli"}}));
            writer.write_all(hello.as_bytes()).await.unwrap();
            let mut line = String::new();
            let early =
                tokio::time::timeout(Duration::from_millis(100), client.read_line(&mut line)).await;
            assert!(early.is_err(), "contestado sin identidad: {line}");
            assert_eq!(hub.list_clients()[0].process_executable, None);
            if answered {
                outside.release();
            } else {
                outside.silence();
                outside.drop_waiting();
            }
            client.read_line(&mut line).await.unwrap();
            assert_eq!(
                line.contains(omabot_proto::update::UPDATE_CAPABILITY),
                answered,
                "{line}"
            );
            let mut id = 1;
            let bot_id = uuid::Uuid::now_v7();
            let request = Request::DismissOnboarding { bot_id };
            let reply = socket_request(&mut client, &mut writer, &mut id, request).await;
            let denied = matches!(&reply, Reply::Error { code: ErrorCode::Forbidden, message, .. }
                if message.contains("omabot doctor"));
            assert_eq!(denied, !answered, "{reply:?}");
            assert_eq!(hub.list_clients()[0].process_executable.is_some(), answered);
            let reply = socket_request(&mut client, &mut writer, &mut id, Request::Status).await;
            assert!(matches!(reply, Reply::Status { .. }));
            drop((writer, client));
            serving.await.unwrap().unwrap();
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn manager_list_is_private_to_the_installed_desktop() {
        let hub = Hub::for_tests_owned_with(omabot_store::Store::open_in_memory().unwrap(), |_| {});
        let mut reader = crate::peer_process::fixture::FakeProcess::app();
        reader.image.as_mut().unwrap().exe = std::env::current_exe()
            .unwrap()
            .with_file_name("omabot-desktop");
        let conn = hub.connect_client(Some(41), PeerProcess::capture_fake(41, &reader));
        let client = PrivateClient {
            hub: &hub,
            id: conn.conn_id,
            reader: &reader,
            selector: Default::default(),
        };
        hub.identify_client(conn.conn_id, crate::hub::merge::MCP_CLIENT, None);
        assert!(!client.desktop(&reader));
        hub.identify_client(conn.conn_id, "omabot-desktop", None);
        assert!(client.desktop(&reader));
        let raw = r#"{"id":7,"req":{"type":"manager_list"}}"#;
        assert!(serde_json::from_str::<ClientMessage>(raw).is_err());
        let (mut input, mut writer, serving) = manager_socket(&hub).await;
        writer
            .write_all(format!("{raw}\n").as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        input.read_line(&mut line).await.unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            serde_json::json!({"kind":"reply","id":7,"reply":{"state":"links","links":[]}})
        );
        writer.shutdown().await.unwrap();
        serving.await.unwrap().unwrap();
    }

    /// Modo Autónomo (#1765): cualquier cliente presentado lo ve y lo apaga, aunque no se pueda
    /// leer su proceso. Encenderlo, solo la aplicación instalada. Sin presentarse, nada.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn only_the_installed_app_may_ask_for_autonomy() {
        for (client, exe, presented) in [
            ("omabot-cli", Some("omabot"), true),
            // Presentarse como la aplicación no basta.
            ("omabot-desktop", Some("omabot"), true),
            ("omabot-desktop", None, true),
            (crate::hub::merge::MCP_CLIENT, Some("omabot-desktop"), true),
            ("", Some("omabot-desktop"), false),
        ] {
            let store = omabot_store::Store::open_in_memory().unwrap();
            let hub = Hub::for_tests_owned_with(store, |config| config.autonomy_preview = true);
            let mut reader = crate::peer_process::fixture::FakeProcess::app();
            match exe {
                Some(exe) => {
                    reader.image.as_mut().unwrap().exe =
                        std::env::current_exe().unwrap().with_file_name(exe);
                }
                None => reader.image = None,
            }
            let conn = hub.connect_client(Some(41), PeerProcess::capture_fake(41, &reader));
            if presented {
                hub.identify_client(conn.conn_id, client, None);
            }
            let private = PrivateClient {
                hub: &hub,
                id: conn.conn_id,
                reader: &reader,
                selector: Default::default(),
            };
            let bot = hub.test_front().id;
            let ask = async |kind: &str| {
                let raw = format!(r#"{{"id":7,"req":{kind}}}"#);
                assert!(serde_json::from_str::<ClientMessage>(&raw).is_err());
                let line = private.autonomy(serde_json::from_str(&raw).unwrap()).await;
                serde_json::from_str::<serde_json::Value>(&line).unwrap()
            };
            let on = ask(&format!(
                r#"{{"type":"set_autonomy","bot_id":"{bot}","on":true}}"#
            ))
            .await;
            let off = ask(&format!(
                r#"{{"type":"set_autonomy","bot_id":"{bot}","on":false}}"#
            ))
            .await;
            if presented {
                assert_eq!(on["reply"]["state"], "refused", "{client}: {on}");
                let message = on["reply"]["message"].as_str().unwrap();
                assert!(message.contains("desde la aplicación"), "{message}");
                assert_eq!(off["reply"]["state"], "off");
            } else {
                assert!(on.to_string().contains("forbidden"), "{on}");
                assert!(off.to_string().contains("forbidden"), "{off}");
            }
            assert_eq!(hub.autonomy_until(bot), None);
        }
    }

    /// Por la conexión de verdad: la aplicación apaga lo que estaba encendido, y el socket de
    /// herramientas de los bots no admite ninguna de estas peticiones.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn autonomy_goes_through_the_client_socket_and_not_the_tools_one() {
        let store = omabot_store::Store::open_in_memory().unwrap();
        let hub = Hub::for_tests_owned_with(store, |config| {
            config.autonomy_preview = true;
            config.default_engine = omabot_engines::ENGINE_CLAUDE.into();
        });
        let bot = hub.test_front().id;
        hub.grant_autonomy_for_tests(bot);
        let set = |on: bool| {
            format!(
                "{{\"id\":7,\"req\":{{\"type\":\"set_autonomy\",\"bot_id\":\"{bot}\",\"on\":{on}}}}}\n"
            )
        };

        let (ours, theirs) = Stream::pair().unwrap();
        let peer = Peer {
            uid: 1000,
            pid: Some(41),
            process: None,
        };
        let reader = crate::peer_process::fixture::FakeProcess::app();
        let process = PeerProcess::capture_fake(41, &reader).into();
        let tools = tokio::spawn(handle_tools_conn(hub.clone(), theirs, peer, process));
        let (input, mut writer) = ours.into_split();
        let mut input = BufReader::new(input);
        for on in [true, false] {
            writer.write_all(set(on).as_bytes()).await.unwrap();
            let mut line = String::new();
            input.read_line(&mut line).await.unwrap();
            assert!(line.contains("bad_request"), "{line}");
        }
        assert!(hub.autonomy_until(bot).is_some());
        drop((input, writer));
        tools.await.unwrap().unwrap();

        let (mut input, mut writer, serving) = manager_socket(&hub).await;
        writer.write_all(set(false).as_bytes()).await.unwrap();
        let mut line = String::new();
        input.read_line(&mut line).await.unwrap();
        assert!(line.contains(r#""state":"off""#), "{line}");
        assert_eq!(hub.autonomy_until(bot), None);
        drop((input, writer));
        serving.await.unwrap().unwrap();
    }

    #[cfg(target_os = "linux")]
    async fn manager_socket(
        hub: &Arc<Hub>,
    ) -> (
        BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
        tokio::io::WriteHalf<tokio::io::DuplexStream>,
        tokio::task::JoinHandle<anyhow::Result<()>>,
    ) {
        client_socket(hub, "omabot-desktop").await
    }

    #[cfg(target_os = "linux")]
    async fn client_socket(
        hub: &Arc<Hub>,
        client: &str,
    ) -> (
        BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
        tokio::io::WriteHalf<tokio::io::DuplexStream>,
        tokio::task::JoinHandle<anyhow::Result<()>>,
    ) {
        let mut reader = crate::peer_process::fixture::FakeProcess::app();
        reader.image.as_mut().unwrap().exe =
            std::env::current_exe()
                .unwrap()
                .with_file_name(if client == "omabot-desktop" {
                    "omabot-desktop"
                } else {
                    "omabot-cli"
                });
        let (socket, server) = tokio::io::duplex(65536);
        let peer = Peer {
            uid: 1000,
            pid: Some(41),
            process: None,
        };
        let serving = tokio::spawn(handle_conn(
            hub.clone(),
            tokio::io::split(server),
            peer,
            PeerProcess::capture_fake(41, &reader),
            reader,
        ));
        let (input, mut writer) = tokio::io::split(socket);
        let mut input = BufReader::new(input);
        let mut id = 0;
        let hello = socket_request(
            &mut input,
            &mut writer,
            &mut id,
            Request::Hello {
                protocol_version: omabot_proto::PROTOCOL_VERSION,
                client: client.into(),
                client_version: None,
            },
        )
        .await;
        assert!(matches!(hello, Reply::Hello { capabilities, .. }
            if capabilities.iter().any(|c| c == omabot_proto::vault::MANAGER_CAPABILITY)
                    == (client == "omabot-desktop")
                && capabilities.iter().any(|c| c == omabot_proto::tasks::ASSIGN_UNASSIGNED_TASK_CAPABILITY)
                    == (client == "omabot-desktop")));
        (input, writer, serving)
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn only_desktop_hello_receives_the_assignment_capability() {
        let hub = Hub::for_tests();
        let (input, writer, serving) = client_socket(&hub, "omabot-cli").await;
        drop((input, writer));
        serving.await.unwrap().unwrap();
    }

    /// #1604: el canal para traer agentes solo existe para la aplicación instalada junto al daemon.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn only_the_installed_desktop_can_import_agents() {
        use serde_json::json;
        let hub = Hub::for_tests();
        let create = |name: &str| {
            to_line(&json!({"id":9,"req":{"type":"agent_import_create",
                "agent":{"origin":"a".repeat(64),"name":name}}}))
        };
        // Otro programa que se presenta como la aplicación, y el puente MCP.
        for client_name in ["omabot-desktop", "omabot-cli", "omabotd-mcp"] {
            let reader = crate::peer_process::fixture::FakeProcess::app();
            let (socket, server) = tokio::io::duplex(65536);
            let peer = Peer {
                uid: 1000,
                pid: Some(41),
                process: None,
            };
            let serving = tokio::spawn(handle_conn(
                hub.clone(),
                tokio::io::split(server),
                peer,
                PeerProcess::capture_fake(41, &reader),
                reader,
            ));
            let (input, mut writer) = tokio::io::split(socket);
            let mut input = BufReader::new(input);
            let hello = socket_request(
                &mut input,
                &mut writer,
                &mut 0,
                Request::Hello {
                    protocol_version: omabot_proto::PROTOCOL_VERSION,
                    client: client_name.into(),
                    client_version: None,
                },
            )
            .await;
            assert!(matches!(hello, Reply::Hello { capabilities, .. }
                if !capabilities.iter().any(|c| c == omabot_proto::agent_import::AGENT_IMPORT_CAPABILITY)));
            writer.write_all(create("Lola").as_bytes()).await.unwrap();
            let mut line = String::new();
            input.read_line(&mut line).await.unwrap();
            assert!(line.contains("forbidden"), "{client_name}: {line}");
            drop((input, writer));
            serving.await.unwrap().unwrap();
        }
        let lola = || {
            let bots = hub.db(|s| s.list_bots()).unwrap();
            bots.iter().any(|b| b.name == "Lola")
        };
        assert!(!lola());

        let (mut input, mut writer, serving) = manager_socket(&hub).await;
        writer.write_all(create("Lola").as_bytes()).await.unwrap();
        let mut line = String::new();
        input.read_line(&mut line).await.unwrap();
        let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["reply"]["state"], "created", "{line}");
        assert!(lola());
        drop((input, writer));
        serving.await.unwrap().unwrap();
    }

    /// La cuenta de Google (#1654): solo la ve la aplicación instalada. Ni otro programa, ni un
    /// bot por el socket de herramientas.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_google_account_is_private_to_the_installed_desktop() {
        use serde_json::json;
        const SECRET: &str = "GOCSPX-testigo";
        let key = json!({"client_id": "1-a.apps.googleusercontent.com", "client_secret": SECRET});
        let requests = [
            json!({"type":"google_status"}),
            json!({"type":"google_connect"}),
            json!({"type":"google_connect", "key": key}),
            json!({"type":"google_wait"}),
            json!({"type":"google_cancel"}),
            json!({"type":"google_agenda"}),
            json!({"type":"google_confirm", "account": "vega@ejemplo.test"}),
            json!({"type":"google_disconnect"}),
            // Mal escritas: el error no repite lo recibido.
            json!({"type":"google_connect", "key": {"client_id": 1, "client_secret": SECRET}}),
            json!({"type":"google_connect", "key": key, "otro": SECRET}),
        ];
        let hub = Hub::for_tests_with(|_| {});
        let (mut input, mut writer, serving) = manager_socket(&hub).await;
        let mut ask = async |req: &serde_json::Value| {
            let line = to_line(&json!({"id": 9, "req": req}));
            assert!(serde_json::from_str::<ClientMessage>(&line).is_err());
            writer.write_all(line.as_bytes()).await.unwrap();
            let mut line = String::new();
            input.read_line(&mut line).await.unwrap();
            assert!(!line.contains(SECRET), "{line}");
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["reply"].take()
        };
        assert_eq!(ask(&requests[0]).await, json!({"state": "disconnected"}));
        for request in &requests[8..] {
            assert_eq!(ask(request).await["code"], "bad_request");
        }
        writer.shutdown().await.unwrap();
        serving.await.unwrap().unwrap();

        // La misma aplicación, pero desde otra carpeta; y un bot con su socket.
        let peer = || Peer {
            uid: 1000,
            pid: Some(41),
            process: None,
        };
        for tools in [false, true] {
            let (ours, theirs) = Stream::pair().unwrap();
            let reader = crate::peer_process::fixture::FakeProcess::app();
            let process = PeerProcess::capture_fake(41, &reader);
            let serving = if tools {
                tokio::spawn(handle_tools_conn(
                    hub.clone(),
                    theirs,
                    peer(),
                    process.into(),
                ))
            } else {
                tokio::spawn(handle_conn(
                    hub.clone(),
                    theirs.into_split(),
                    peer(),
                    process,
                    reader,
                ))
            };
            let (input, mut writer) = ours.into_split();
            let mut input = BufReader::new(input);
            if !tools {
                let mut id = 0;
                let hello = Request::Hello {
                    protocol_version: omabot_proto::PROTOCOL_VERSION,
                    client: "omabot-desktop".into(),
                    client_version: None,
                };
                let hello = socket_request(&mut input, &mut writer, &mut id, hello).await;
                assert!(matches!(hello, Reply::Hello { capabilities, .. }
                    if !capabilities.iter().any(|c| c == omabot_proto::google::GOOGLE_CAPABILITY)));
            }
            for (at, request) in requests.iter().enumerate() {
                let line = to_line(&json!({"id": 9, "req": request}));
                writer.write_all(line.as_bytes()).await.unwrap();
                let mut line = String::new();
                input.read_line(&mut line).await.unwrap();
                let reply = serde_json::from_str::<serde_json::Value>(&line).unwrap();
                let code = if tools || at >= 8 {
                    "bad_request"
                } else {
                    "forbidden"
                };
                assert_eq!(reply["reply"]["code"], code, "{line}");
                assert!(!line.contains(SECRET), "{line}");
            }
            drop((input, writer));
            serving.await.unwrap().unwrap();
        }
        // Nadie ha llegado a empezar un recorrido.
        let status = hub
            .google(omabot_proto::google::GoogleRequest::Status)
            .await;
        assert!(matches!(
            status,
            omabot_proto::google::GoogleReply::Disconnected
        ));
        // Ni capacidad ni herramienta que conceder a un bot: eso es de otro corte.
        assert!(!omabot_proto::TOOL_CAPABILITIES.contains(&"accounts"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn manager_select_busy_and_cancel_over_socket() {
        use serde_json::json;
        use std::{fs, os::unix::fs::PermissionsExt};
        async fn state(input: &mut (impl AsyncBufRead + Unpin), id: u64, expected: &str) {
            let mut line = String::new();
            input.read_line(&mut line).await.unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&line).unwrap(),
                json!({"kind":"reply","id":id,"reply":{"state":expected}})
            );
        }
        let hub = Hub::for_tests_with(|_| {});
        let op = hub.fake_op_path();
        let pidfile = op.with_extension("pid");
        fs::write(
            &op,
            r#"#!/bin/sh
echo "contenido_descartado"
echo "$$" >> "$0.pid"
exec /usr/bin/sleep 30
"#,
        )
        .unwrap();
        fs::set_permissions(&op, fs::Permissions::from_mode(0o700)).unwrap();
        let select =
            to_line(&json!({"id":2,"req":{"type":"manager_select","site":"portal.example"}}));
        let cancel = to_line(&json!({"id":3,"req":{"type":"manager_cancel"}}));
        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut first, mut a, server_a) = manager_socket(&hub).await;
            let (mut second, mut b, server_b) = manager_socket(&hub).await;
            a.write_all(select.as_bytes()).await.unwrap();
            let pid = loop {
                if let Some(pid) = fs::read_to_string(&pidfile)
                    .ok()
                    .and_then(|v| v.trim().parse::<u32>().ok())
                {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            b.write_all(select.as_bytes()).await.unwrap();
            state(&mut second, 2, "busy").await;
            assert_eq!(fs::read_to_string(&pidfile).unwrap().lines().count(), 1);
            a.write_all(cancel.as_bytes()).await.unwrap();
            state(&mut first, 2, "cancelled").await;
            state(&mut first, 3, "cancelled").await;
            // Un proceso zombi ya terminó aunque siga pendiente de recogida.
            while let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
                if stat.contains(") Z ") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(hub.manager_lock.try_lock().is_ok());
            assert!(
                hub.db(omabot_store::Store::password_manager_links)
                    .unwrap()
                    .is_empty()
            );
            fs::remove_file(&op).unwrap();
            b.write_all(select.as_bytes()).await.unwrap();
            state(&mut second, 2, "not_installed").await;
            a.shutdown().await.unwrap();
            b.shutdown().await.unwrap();
            server_a.await.unwrap().unwrap();
            server_b.await.unwrap().unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn minutes_review_roundtrips_over_the_client_socket_and_reuses_identical_versions() {
        use omabot_proto::{MinutesEntryInput, MinutesEntryStatus};

        let store = omabot_store::Store::open_in_memory().unwrap();
        let channel = store.create_channel("general").unwrap();
        store
            .seed_coordinator(
                &omabot_proto::BotSpec {
                    template: Some("coordinator".into()),
                    is_front: true,
                    ..omabot_proto::BotSpec::new("Coordi")
                },
                channel.id,
            )
            .unwrap();
        let hub = Hub::for_tests_owned_with(store, |_| {});
        let peer = Peer {
            uid: 1000,
            pid: Some(41),
            process: None,
        };
        let reader = crate::peer_process::fixture::FakeProcess::app();
        let process = PeerProcess::capture_fake(41, &reader);
        let (client, server) = tokio::io::duplex(65536);
        let serving = tokio::spawn(handle_conn(
            hub,
            tokio::io::split(server),
            peer,
            process,
            reader,
        ));
        let (read_half, mut writer) = tokio::io::split(client);
        let mut client = BufReader::new(read_half);
        let mut id = 0;
        socket_request(
            &mut client,
            &mut writer,
            &mut id,
            Request::Hello {
                protocol_version: omabot_proto::PROTOCOL_VERSION,
                client: "omabot-desktop".into(),
                client_version: None,
            },
        )
        .await;
        let request =
            |version: &str, title: &str, line_start: usize, excerpt: &str| Request::ImportMinutes {
                source: "acta-ficticia.txt".into(),
                version: version.into(),
                source_text: format!("Reunión de prueba\nACUERDO: Enviar el resumen\n{version}"),
                partial_transcript: false,
                entries: vec![MinutesEntryInput {
                    status: MinutesEntryStatus::Accepted,
                    text: title.into(),
                    owner: None,
                    due_date: None,
                    line_start,
                    line_end: line_start,
                    excerpt: excerpt.into(),
                }],
            };
        assert!(matches!(
            socket_request(
                &mut client,
                &mut writer,
                &mut id,
                request("v-falsa", "Tarea falsa", 2, "ACUERDO: Cita inventada"),
            )
            .await,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
        assert!(matches!(
            socket_request(
                &mut client,
                &mut writer,
                &mut id,
                request("v-fuera", "Tarea fuera", 3, "ACUERDO: Enviar el resumen"),
            )
            .await,
            Reply::Error {
                code: ErrorCode::BadRequest,
                ..
            }
        ));
        let Reply::MinutesImported {
            created,
            already_imported,
            ..
        } = prepare_and_confirm_minutes(
            &mut client,
            &mut writer,
            &mut id,
            request("v1", "Enviar resumen", 2, "ACUERDO: Enviar el resumen"),
        )
        .await
        else {
            panic!("falta la respuesta de importación");
        };
        assert_eq!(created.len(), 1);
        assert!(!already_imported);
        let Reply::MinutesImported {
            created,
            already_imported,
            ..
        } = prepare_and_confirm_minutes(
            &mut client,
            &mut writer,
            &mut id,
            request("v1", "Enviar resumen", 2, "ACUERDO: Enviar el resumen"),
        )
        .await
        else {
            panic!("falta la respuesta idempotente");
        };
        assert!(created.is_empty());
        assert!(already_imported);
        let Reply::MinutesImported { changes, .. } = prepare_and_confirm_minutes(
            &mut client,
            &mut writer,
            &mut id,
            request("v2", "Enviar informe", 2, "ACUERDO: Enviar el resumen"),
        )
        .await
        else {
            panic!("falta la respuesta con diferencias");
        };
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].previous_title.as_deref(), Some("Enviar resumen"));
        drop(writer);
        drop(client);
        tokio::time::timeout(Duration::from_secs(3), serving)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    async fn socket_request(
        client: &mut (impl AsyncBufRead + Unpin),
        writer: &mut (impl AsyncWrite + Unpin),
        id: &mut u64,
        req: Request,
    ) -> Reply {
        *id += 1;
        writer
            .write_all(to_line(&ClientMessage { id: *id, req }).as_bytes())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut line = String::new();
            loop {
                assert_ne!(client.read_line(&mut line).await.unwrap(), 0);
                if let ServerMessage::Reply {
                    id: reply_id,
                    reply,
                } = serde_json::from_str(&line).unwrap()
                    && reply_id == *id
                {
                    return reply;
                }
                line.clear();
            }
        })
        .await
        .unwrap()
    }

    async fn prepare_and_confirm_minutes(
        client: &mut (impl AsyncBufRead + Unpin),
        writer: &mut (impl AsyncWrite + Unpin),
        id: &mut u64,
        request: Request,
    ) -> Reply {
        let Reply::MinutesPrepared { proposal_id } =
            socket_request(client, writer, id, request).await
        else {
            panic!("falta la propuesta validada por el daemon");
        };
        socket_request(
            client,
            writer,
            id,
            Request::ConfirmMinutesImport { proposal_id },
        )
        .await
    }

    #[tokio::test]
    async fn connection_drain_cancels_the_writer_if_the_client_does_not_read() {
        let (client, server) = Stream::pair().unwrap();
        let (_, writer) = server.into_split();
        writer.writable().await.unwrap();
        let bytes = [b'x'; 8192];
        loop {
            match writer.try_write(&bytes) {
                Ok(n) => assert!(n > 0),
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(err) => panic!("no se pudo llenar el socket: {err}"),
            }
        }
        let (tx, rx) = crate::tools::ReplySender::channel();
        tx.send("x".repeat(bytes.len())).await.unwrap();
        drop(tx);
        let (started, ready) = tokio::sync::oneshot::channel();
        let (progress_tx, progress_rx) = watch::channel(Instant::now());
        let mut tasks = JoinSet::new();
        let writer = tasks.spawn(async move {
            let mut writing = std::pin::pin!(write_replies(writer, rx, progress_tx));
            std::future::poll_fn(|cx| {
                assert!(writing.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            started.send(()).unwrap();
            writing.await;
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            ready.await.unwrap();
            drain_connection_tasks(tasks, progress_rx, Duration::ZERO, CONNECTION_DRAIN_TOTAL)
                .await;
            while !writer.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("el escritor debe cerrarse sin que el cliente lea");
        drop(client);
    }

    #[tokio::test(start_paused = true)]
    async fn connection_drain_keeps_a_partial_line_while_the_client_reads() {
        let (mut client, mut server) = tokio::io::duplex(4);
        client.shutdown().await.unwrap();
        assert_eq!(server.read(&mut [0]).await.unwrap(), 0);

        let (tx, rx) = crate::tools::ReplySender::channel();
        let line = "abcdefghijkl\n";
        tx.send(line.into()).await.unwrap();
        drop(tx);
        let (progress_tx, progress_rx) = watch::channel(Instant::now());
        let mut seen = progress_rx.clone();
        let mut tasks = JoinSet::new();
        tasks.spawn(write_replies(server, rx, progress_tx));
        seen.changed().await.unwrap();
        let idle = Duration::from_millis(10);
        let started = Instant::now();
        let (ready, waiting) = tokio::sync::oneshot::channel();
        let draining = tokio::spawn(async move {
            let mut drain = std::pin::pin!(drain_connection_tasks(
                tasks,
                progress_rx,
                idle,
                CONNECTION_DRAIN_TOTAL,
            ));
            std::future::poll_fn(|cx| {
                assert!(drain.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            ready.send(()).unwrap();
            drain.await;
        });
        waiting.await.unwrap();

        let mut collected = Vec::new();
        for _ in 0..3 {
            tokio::time::advance(Duration::from_millis(6)).await;
            let mut chunk = [0; 4];
            client.read_exact(&mut chunk).await.unwrap();
            collected.extend_from_slice(&chunk);
            seen.changed().await.unwrap();
        }
        client.read_to_end(&mut collected).await.unwrap();
        draining.await.unwrap();
        assert_eq!(collected, line.as_bytes());
        assert!(started.elapsed() > idle);
    }

    #[tokio::test(start_paused = true)]
    async fn connection_drain_has_a_total_limit_even_with_progress() {
        let started = Instant::now();
        let (progress_tx, progress_rx) = watch::channel(started);
        let mut seen = progress_rx.clone();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(6)).await;
                progress_tx.send_replace(Instant::now());
            }
        });
        let idle = Duration::from_millis(10);
        let total = Duration::from_millis(22);
        tokio::time::timeout(
            total + idle,
            drain_connection_tasks(tasks, progress_rx, idle, total),
        )
        .await
        .expect("el progreso no debe aplazar el límite total");
        assert!(started.elapsed() >= total);
        seen.borrow_and_update();
        assert!(
            tokio::time::timeout(idle, seen.changed())
                .await
                .unwrap()
                .is_err()
        );
    }

    #[test]
    fn only_the_daemon_uid_is_accepted() {
        let peer = Peer {
            uid: 1000,
            pid: Some(42),
            process: None,
        };
        assert!(check_uid(&peer, 1000).is_ok());
        let err = check_uid(&peer, 0).unwrap_err();
        assert!(err.contains("uid 1000") && err.contains("pid 42"), "{err}");
        let peer = Peer {
            uid: 7,
            pid: None,
            process: None,
        };
        let err = check_uid(&peer, 1000).unwrap_err();
        assert!(err.contains("pid ?"), "{err}");
    }

    #[test]
    fn sighup_before_runtime_is_preserved() {
        let reload = StartupReload::install().unwrap();
        // Solo se señaliza este proceso de pruebas, nunca una instancia en uso.
        assert!(
            std::process::Command::new("kill")
                .args(["-HUP", &std::process::id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let started = std::time::Instant::now();
        while !reload.pending.load(Ordering::Relaxed) {
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
            std::thread::yield_now();
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let reader = reload.attach().unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), reload.recv(&reader))
                .await
                .unwrap()
                .unwrap();
        });
    }

    #[test]
    fn a_blocked_config_reader_does_not_hold_the_runtime_open() {
        let (entered, entered_rx) = tokio::sync::oneshot::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let (finished, finished_rx) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let read = start_config_read(move || {
                entered.send(()).unwrap();
                release_rx
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                finished.send(()).unwrap();
                Err("prueba".into())
            })
            .unwrap();
            entered_rx.await.unwrap();
            drop(read);
        });
        drop(runtime);
        // El lector sigue vivo después de cerrar el runtime y se libera solo aquí.
        release.send(()).unwrap();
        finished_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn profile_stays_locked_until_approval_writer_closes_sqlite() {
        const PROFILE_BUSY: &str = "otro proceso está usando el perfil";
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::from_env().unwrap();
        cfg.socket_path = dir.path().join("run/omabotd.sock");
        cfg.data_dir = dir.path().join("data");
        cfg.default_engine = "fake".into();
        cfg.secrets = crate::SecretsBackend::Memory;
        cfg.keep_awake = crate::KeepAwakeConfig::off();
        cfg.skill_dirs.clear();

        let daemon = Daemon::bind(cfg.clone()).unwrap();
        let resume = daemon
            .hub
            .approval_measurements
            .hold_sqlite_writer(cfg.data_dir.join(omabot_store::DB_FILE))
            .await;
        // El escritor tiene una transacción abierta incluso al vencer el plazo.
        daemon.hub.approval_measurements.close().await;
        drop(daemon);

        let error = Daemon::bind(cfg.clone()).err().expect("perfil aún en uso");
        assert!(error.to_string().contains(PROFILE_BUSY), "{error:#}");
        resume.send(()).unwrap();
        // El COMMIT y el cierre de SQLite esperan varios `fsync`: con el disco cargado pasan
        // de 5 s. El bucle acaba al soltarse el cerrojo; el plazo solo corta un cuelgue.
        let next = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            loop {
                match Daemon::bind(cfg.clone()) {
                    Ok(daemon) => break daemon,
                    Err(error) if error.to_string().contains(PROFILE_BUSY) => {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("{error:#}"),
                }
            }
        })
        .await
        .expect("el escritor debe liberar el perfil");
        next.hub.approval_measurements.close().await;
    }

    #[tokio::test]
    async fn shutdown_closes_sqlite_even_if_a_task_still_holds_the_hub() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::from_env().unwrap();
        cfg.socket_path = dir.path().join("run").join("omabotd.sock");
        cfg.data_dir = dir.path().join("data");
        cfg.default_engine = "fake".into();
        cfg.secrets = crate::SecretsBackend::Memory;
        cfg.keep_awake = crate::KeepAwakeConfig::off();
        cfg.shutdown_grace = std::time::Duration::ZERO;
        cfg.brief.off = true;
        cfg.skill_dirs.clear();

        let daemon = Daemon::bind(cfg.clone()).unwrap();
        // Simula un trabajo bloqueante que conserva el Hub después de cancelar su tarea.
        let old_hub = Arc::clone(&daemon.hub);
        let wal = cfg.data_dir.join(format!("{}-wal", omabot_store::DB_FILE));
        assert!(wal.exists());
        daemon.serve(std::future::ready(())).await.unwrap();

        assert!(matches!(
            old_hub.db(|db| db.schema_version()),
            Err(omabot_store::StoreError::Closed)
        ));
        assert!(!wal.exists(), "el último escritor aún no ha cerrado el WAL");
        // Un hijo que otro test lanza en este mismo proceso hereda el descriptor del
        // cerrojo entre su fork y su exec: reintenta un momento antes de dar el fallo.
        let mut again = Daemon::bind(cfg.clone());
        for _ in 0..50 {
            if again.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            again = Daemon::bind(cfg.clone());
        }
        again.unwrap().serve(std::future::ready(())).await.unwrap();
    }

    #[test]
    fn the_socket_dir_is_private_and_of_the_same_user_or_it_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("propia");
        let uid = rustix::process::geteuid().as_raw();
        let mode = || std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let open = || {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        };

        // Una carpeta elegida por la persona que ya existía, abierta a otros.
        std::fs::create_dir(&dir).unwrap();
        open();
        create_private_dir(&dir, uid).unwrap();
        assert_eq!(mode(), 0o700);

        // De otro usuario: ni se usa ni se tocan sus permisos.
        open();
        let err = create_private_dir(&dir, uid.wrapping_add(1)).unwrap_err();
        assert!(err.to_string().contains("es de otro usuario"), "{err:#}");
        assert_eq!(mode(), 0o755);

        // El cambio de permisos no ha tenido efecto.
        let err = check_private_dir(&dir, uid).unwrap_err();
        assert!(err.to_string().contains("modo 755"), "{err:#}");
    }

    /// Arranque a medias: el segundo enlace falla de verdad porque su nombre se ocupa justo antes.
    #[tokio::test]
    async fn a_failed_second_bind_removes_only_the_first_socket() {
        let tmp = tempfile::Builder::new().prefix("obs-").tempdir().unwrap();
        let (first, second) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::write(&second, "ajeno").unwrap();
        let err = bind_sockets([&first, &second], |path| {
            if path == second.as_path() {
                assert!(first.exists(), "el primero ya está enlazado");
                return Err(std::io::Error::other("fallo simulado al enlazar"));
            }
            Listener::bind(path)
        })
        .err()
        .expect("debía fallar");
        assert!(
            format!("{err:#}").contains("preparar el socket local"),
            "{err:#}"
        );
        assert!(std::fs::symlink_metadata(&first).is_err());
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "ajeno");
    }

    #[tokio::test]
    async fn a_bind_to_an_existing_file_preserves_it_and_removes_the_first_socket() {
        let tmp = tempfile::Builder::new().prefix("obs-").tempdir().unwrap();
        let (first, second) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::write(&second, "ajeno").unwrap();

        let err = bind_sockets([&first, &second], Listener::bind)
            .err()
            .expect("debía fallar al enlazar sobre el archivo existente");
        assert!(
            format!("{err:#}").contains("preparar el socket local"),
            "{err:#}"
        );
        assert!(std::fs::symlink_metadata(&first).is_err());
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "ajeno");
    }

    #[tokio::test]
    async fn peer_cred_of_the_same_user_is_accepted() {
        let tmp = tempfile::Builder::new().prefix("obs-").tempdir().unwrap();
        let dir = tmp.path().join("s");
        let uid = rustix::process::geteuid().as_raw();
        create_private_dir(&dir, uid).unwrap();
        let path = dir.join("t.sock");
        let _ = std::fs::remove_file(&path);
        let listener = Listener::bind(&path).unwrap();
        let _client = Stream::connect(&path).await.unwrap();
        let server_side = listener.accept().await.unwrap();
        let peer = authorize(&server_side, uid).expect("mismo uid");
        assert_eq!(peer.pid, Some(std::process::id() as i32));
        assert!(authorize(&server_side, uid.wrapping_add(1)).is_err());
    }

    /// Sin el descriptor que ata el proceso al socket no hay identidad que verificar, aunque el
    /// PID se conozca y se pueda leer.
    #[test]
    fn a_peer_without_its_process_handle_has_no_process() {
        let me = Some(std::process::id() as i32);
        assert!(matches!(
            PeerProcess::from_peer(me, None),
            Capture::Failed(_)
        ));
    }
}
