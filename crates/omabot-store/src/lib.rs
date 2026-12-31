//! Persistencia de omaBOT sobre SQLite.
//!
//! - Un único fichero `omabot.sqlite` en el directorio de datos, en modo WAL.
//! - Migraciones embebidas en el binario y aplicadas en orden usando `PRAGMA user_version`.
//! - El log de eventos es *append-only*: solo se inserta, nunca se actualiza ni se borra.
//!
//! La API es síncrona a propósito: las consultas son diminutas y locales. El daemon la usa
//! detrás de un `Mutex` con secciones críticas muy cortas.

pub mod approval_stats;
pub mod bot_designs;
mod bot_footprint;
mod briefs;
mod chat;
mod connections;
#[cfg(unix)]
pub mod daily;
mod drafts;
mod gateway_outbox;
mod gateways;
mod ids;
mod initial_team;
pub use connections::{Connection as AccountConnection, ConnectionState};
pub use gateway_outbox::{GatewayDelivery, GatewayDeliveryOutcome};
mod migrations;
mod pages;
mod password_manager;
pub mod receipts;
mod rounds;
mod search;
mod secrets;
mod skills;
mod tidy;
mod usage;
pub mod work_inbox;

pub use ids::{follow, new_id};
pub use migrations::latest as latest_schema_version;
pub use rounds::StoredRound;
pub use search::{
    IndexFilter, MemoryDoc, SearchQuery, SkillDoc, StoredHit, fts_query, memory_entry_of,
    memory_ref, search_terms,
};
pub use tidy::StoredTidy;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use omabot_proto::{
    Approval, Attachment, AttachmentId, AttachmentKind, Author, Bot, BotConfig, BotId, BotProposal,
    BotProposalId, BotProposalState, BotSpec, BotVersion, BotVersionSource, Channel, ChannelId,
    ChannelUnread, DiffNote, DiffNoteId, DiffSide, Dispatch, DispatchId, DispatchKind,
    DispatchState, Event, FallbackConfig, MascotLook, MergeApproval, MergeOutcomeKind,
    MergeRequest, MergeRequestState, Message, MessageId, PermissionRule, Plugin, PluginConfig,
    PluginKind, ProfileProposal, ProfileProposalId, ProfileProposalState, Question,
    QuestionAudience, QuestionId, QuestionState, ReplyMode, Routine, RoutineId, RoutineProposal,
    RoutineProposalId, RoutineRun, RoutineRunStatus, RoutineSession, RunReason, Task, TaskId,
    TaskState, TimelineEntry, TimelineItem, Urgency, now_ms, plugin_capability,
};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

/// Variable de entorno que fuerza el directorio de datos.
pub const ENV_DATA_DIR: &str = "OMABOT_DATA_DIR";

/// Nombre del fichero de base de datos.
pub const DB_FILE: &str = "omabot.sqlite";
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Tamaño al que vuelve el WAL después de crecer (una lectura larga, como la copia diaria,
/// impide reutilizarlo mientras dura). El punto de control automático salta a los 4 MiB.
const WAL_LIMIT_BYTES: i64 = 16 * 1024 * 1024;

/// Cuánto se recuerda un elemento de la bandeja quitado a mano (#537): 90 días.
pub const DISMISSAL_TTL_MS: i64 = 90 * 24 * 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("la base de datos se ha cerrado")]
    Closed,
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("e/s: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("ya existe: {0}")]
    Conflict(String),
    /// El estado actual no admite el cambio. El texto se enseña tal cual.
    #[error("{0}")]
    Rejected(String),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("dato corrupto: {0}")]
    Corrupt(String),
    #[error("{0}")]
    Startup(String),
    #[error(
        "no se pudo preparar la copia previa a la migración del esquema v{0}; no se aplicaron migraciones"
    )]
    MigrationBackup(u32),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Configuración principal y revisión capturadas juntas al inicio de un turno.
pub struct PrimaryEngineSnapshot {
    pub engine: String,
    pub model: Option<String>,
    pub personal_config: bool,
    pub revision: i64,
}

/// Papel efectivo de una respuesta visible, determinado por quien ejecutó el turno.
/// Los identificadores deben validarse antes de pasarlos al almacén.
pub enum VisibleReplyRole<'a> {
    /// Una respuesta sin relación con el relevo, como una rutina con motor propio.
    Other,
    /// Un respaldo respondió; se recuerda el principal que inició el turno.
    Fallback {
        revision: i64,
        primary_engine: &'a str,
        primary_model: Option<&'a str>,
    },
    /// El principal respondió; el aviso se guarda solo si coincide con el pendiente.
    Primary {
        revision: i64,
        primary_engine: &'a str,
        primary_model: Option<&'a str>,
        notice: &'a Message,
    },
}

/// Tarea local revisada a partir de un acuerdo de un acta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinutesTaskDraft {
    /// Texto citado normalizado y ordinal entre citas idénticas.
    pub fragment: String,
    pub excerpt: String,
    pub location: String,
    pub title: String,
    pub description: Option<String>,
    pub created_by_bot_id: Option<BotId>,
}

/// Diferencia de una propuesta frente a la última versión importada de la misma fuente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinutesTaskChange {
    pub fragment: String,
    pub previous_description: Option<String>,
    pub previous_title: Option<String>,
    pub description: Option<String>,
    pub title: String,
    pub task: Task,
}

/// Cita y tarea conservadas para una versión concreta de un acta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinutesTaskLink {
    pub fragment: String,
    pub excerpt: String,
    pub location: String,
    pub task_id: TaskId,
    pub title: String,
    pub description: Option<String>,
}

/// Resultado atómico de importar una versión de un acta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinutesImportResult {
    /// Tareas enlazadas a esta versión; los acuerdos idénticos reutilizan la tarea anterior.
    pub tasks: Vec<Task>,
    /// Solo las tareas insertadas por esta importación.
    pub created: Vec<Task>,
    /// Acuerdos nuevos o corregidos respecto a la versión anterior.
    pub changes: Vec<MinutesTaskChange>,
    /// Fragmentos de la versión anterior que ya no están seleccionados en esta versión.
    pub removed_fragments: Vec<String>,
    pub already_imported: bool,
}

impl StoreError {
    /// La operación puede volver a intentarse tras ceder el acceso a SQLite.
    pub fn is_sqlite_contention(&self) -> bool {
        matches!(
            self,
            Self::Sqlite(error)
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                )
        )
    }
}

/// Directorio de datos. Sin perfil admite `$OMABOT_DATA_DIR`; si no, usa la base de `dirs`
/// con el nombre de la instancia.
pub fn data_dir() -> PathBuf {
    use omabot_proto::paths::{has_profile, instance_name};
    if !has_profile()
        && let Some(p) = std::env::var_os(ENV_DATA_DIR).filter(|v| !v.is_empty())
    {
        return PathBuf::from(p);
    }
    match dirs::data_dir() {
        Some(base) => base.join(instance_name()),
        None if has_profile() => omabot_proto::paths::runtime_dir().join("data"),
        None => std::env::temp_dir().join("omabot"),
    }
}

/// Un evento leído del log.
#[derive(Debug, Clone, PartialEq)]
pub struct LoggedEvent {
    pub seq: i64,
    pub ts_ms: i64,
    pub event: Event,
}

/// Filas locales creadas en una importación de plantilla.
pub struct TemplateCopies {
    pub bots: Vec<(Bot, Channel)>,
    pub routines: Vec<Routine>,
    pub team: Option<Channel>,
    pub install_id: Option<String>,
}

/// Huella de los campos de un elemento instalado por un paquete. Cada campo va precedido de
/// su longitud, para que dos repartos distintos del mismo texto no coincidan.
fn pack_hash(fields: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for field in fields {
        hash.update((field.len() as u64).to_le_bytes());
        hash.update(field.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

/// Huella de lo que una persona puede editar en un bot. Si cambia tras la instalación, el bot
/// se considera editado y una retirada del paquete lo conserva.
pub fn pack_bot_hash(bot: &Bot) -> String {
    let mascot = serde_json::to_string(&bot.mascot).unwrap_or_default();
    // Como JSON, para distinguir «sin plantilla» de una plantilla vacía.
    let template = serde_json::to_string(&bot.template).unwrap_or_default();
    let mut fields = vec![
        bot.name.as_str(),
        bot.soul.as_deref().unwrap_or_default(),
        bot.instructions.as_deref().unwrap_or_default(),
        bot.engine.as_str(),
        bot.model.as_deref().unwrap_or_default(),
        bot.effort.as_deref().unwrap_or_default(),
        bot.workdir.as_deref().unwrap_or_default(),
        mascot.as_str(),
        template.as_str(),
        if bot.is_front { "principal" } else { "" },
        if bot.personal_config { "personal" } else { "" },
    ];
    fields.extend(bot.capabilities.iter().map(String::as_str));
    pack_hash(&fields)
}

/// Huella de lo editable en un canal. Sin sus miembros: retirar un bot los cambia solo.
pub fn pack_channel_hash(channel: &Channel) -> String {
    let reply_mode = serde_json::to_string(&channel.reply_mode).unwrap_or_default();
    let max_replies = serde_json::to_string(&channel.max_bot_replies).unwrap_or_default();
    pack_hash(&[
        &channel.name,
        channel.description.as_deref().unwrap_or_default(),
        channel.workdir.as_deref().unwrap_or_default(),
        &reply_mode,
        &max_replies,
        if channel.archived { "archivado" } else { "" },
    ])
}

pub fn pack_skill_hash(name: &str, description: &str, body: &str) -> String {
    pack_hash(&[name, description, body])
}

/// Elemento creado por la instalación de un paquete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackItem {
    pub kind: String,
    pub reference: String,
    pub installed_hash: String,
}

/// Motivo por el que un recurso registrado no se puede retirar automáticamente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackItemRetention {
    Missing,
    Edited,
    Shared,
    HasDeliveries,
    Protected,
}

/// Resultado de evaluar un recurso instalado contra su estado actual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRemovalItem {
    pub item: PackItem,
    pub retention: Option<PackItemRetention>,
}

pub struct Store {
    conn: Connection,
    new_database: bool,
    clock_behind_ms: i64,
    /// Filtro del texto que entra en el índice de búsqueda (ver [`Store::set_index_filter`]).
    index_filter: search::SharedFilter,
}

impl Store {
    /// Abre (o crea) la base de datos en `dir`, aplicando migraciones pendientes.
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_with_filter(dir, None)
    }

    /// Como [`Store::open`], con el filtro del índice de búsqueda puesto desde el principio:
    /// así también pasa por él lo que indexe una migración (ver [`Store::set_index_filter`]).
    pub fn open_with_filter(dir: &Path, filter: Option<IndexFilter>) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|error| startup_io_error(&error))?;
        let path = dir.join(DB_FILE);
        let existing = path
            .try_exists()
            .map_err(|error| startup_io_error(&error))?;
        let conn = Connection::open(path).map_err(|error| startup_sqlite_error(&error))?;
        // Antes de los pragmas: cambiar `journal_mode` con otra conexión abierta (el daemon
        // o un hub que aún se cierra) daría `database is locked` sin esperar.
        conn.busy_timeout(BUSY_TIMEOUT)?;
        Self::init(conn, filter, Some((dir, existing))).map_err(|error| match error {
            StoreError::Sqlite(error) => startup_sqlite_error(&error),
            other => other,
        })
    }

    /// Base de datos en memoria (tests).
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, None, None)
    }

    fn init(
        mut conn: Connection,
        filter: Option<IndexFilter>,
        disk: Option<(&Path, bool)>,
    ) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let index_filter: search::SharedFilter =
            std::sync::Arc::new(std::sync::RwLock::new(filter));
        search::register(&conn, &index_filter)?;
        let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if current > migrations::latest() {
            return Err(StoreError::Corrupt(format!(
                "La base de datos usa el esquema v{current}, más nuevo que el compatible con este binario (v{}). Actualiza omaBOT a una versión reciente; no reviertas ni borres la base de datos.",
                migrations::latest()
            )));
        }
        if let Some((dir, existing)) = disk {
            if existing && current < migrations::latest() {
                migrations::upgrade(&mut conn, |version| {
                    // VACUUM INTO no puede ejecutarse dentro de la transacción
                    // que bloquea escrituras. Este lector ve el estado confirmado.
                    let reader = Connection::open_with_flags(
                        dir.join(DB_FILE),
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )?;
                    search::register(&reader, &index_filter)?;
                    migrations::backup(&reader, dir, version)
                })?;
            }
            // Activar WAL después de la actualización protegida evita cambiar
            // el modo de diario si falla la preparación de la copia.
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
            conn.pragma_update(None, "journal_size_limit", WAL_LIMIT_BYTES)?;
        }
        migrations::apply(&mut conn)?;
        let clock_behind_ms = ids::start_after_stored(&conn, now_ms())?;
        Ok(Self {
            conn,
            clock_behind_ms,
            index_filter,
            new_database: disk.is_none_or(|(_, existing)| !existing),
        })
    }

    /// Cuánto iba el reloj por detrás del último id guardado al abrir; negativo si iba bien.
    pub fn clock_behind_ms(&self) -> i64 {
        self.clock_behind_ms
    }

    /// Modo de diario actual (`wal`, `memory`…).
    pub fn journal_mode(&self) -> Result<String> {
        Ok(self
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))?)
    }

    /// Versión de esquema aplicada.
    pub fn schema_version(&self) -> Result<u32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    // ───────────────────────────── Bots ─────────────────────────────

    /// Crea un bot con lo mínimo (sin canal directo). Atajo de [`Store::insert_bot`].
    pub fn create_bot(&self, name: &str, engine: &str) -> Result<Bot> {
        let spec = BotSpec {
            engine: Some(engine.to_owned()),
            ..BotSpec::new(name)
        };
        self.insert_bot(&spec, None)
    }

    /// Crea un bot. `spec.engine` vacío se guarda como `default`. Si `spec.is_front`, pasa a
    /// ser el principal y el anterior deja de serlo.
    pub fn insert_bot(&self, spec: &BotSpec, channel: Option<ChannelId>) -> Result<Bot> {
        let tx = self.conn.unchecked_transaction()?;
        let bot = self.insert_bot_row(spec, channel)?;
        tx.commit()?;
        Ok(bot)
    }

    /// Siembra el coordinador y marca la guía solo si la base se acaba de crear.
    pub fn seed_coordinator(&self, spec: &BotSpec, channel: ChannelId) -> Result<Bot> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let fresh: bool =
            tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM bots)", [], |r| r.get(0))?;
        let bot = self.insert_bot_row(spec, Some(channel))?;
        if self.new_database && fresh {
            self.put_setting("onboarding_bot", &bot.id.to_string())?;
            self.put_setting("installation_at_ms", &bot.created_at_ms.to_string())?;
        }
        tx.commit()?;
        Ok(bot)
    }

    /// Momento desde el que el parte puede contar actividad de esta instalación.
    pub fn installation_at_ms(&self) -> Result<i64> {
        if let Some(at) = self
            .get_setting("installation_at_ms")?
            .and_then(|value| value.parse().ok())
        {
            return Ok(at);
        }
        // En bases anteriores al marcador, el primer bot conservado es la mejor fecha
        // disponible. Si no queda ninguno, el parte empieza desde ahora.
        let at = self
            .list_bots()?
            .into_iter()
            .map(|bot| bot.created_at_ms)
            .min()
            .unwrap_or_else(now_ms);
        self.put_setting("installation_at_ms", &at.to_string())?;
        Ok(at)
    }

    /// Cierra la guía del bot marcado, sin cambiar el bot ni sus datos.
    pub fn dismiss_onboarding(&self, id: BotId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM daemon_settings WHERE key = 'onboarding_bot' AND value = ?1",
            [id.to_string()],
        )?;
        Ok(())
    }

    /// Solo el coordinador sembrado en una base nueva, aún sin configurar ni usar.
    pub fn onboarding_bot(&self) -> Result<Option<BotId>> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT b.id FROM daemon_settings d JOIN bots b ON b.id = d.value
             WHERE d.key = 'onboarding_bot' AND b.deleted_at_ms IS NULL AND b.is_front = 1
               AND b.engine = 'default' AND b.template = 'coordinator'
               AND NOT EXISTS (SELECT 1 FROM bots other WHERE other.id <> b.id)
               AND NOT EXISTS (SELECT 1 FROM messages m
                    WHERE m.channel_id = b.channel_id AND m.author_kind = 'human')",
                [],
                |r| r.get(0),
            )
            .optional()?;
        id.as_deref().map(parse_uuid).transpose()
    }

    fn insert_bot_row(&self, spec: &BotSpec, channel: Option<ChannelId>) -> Result<Bot> {
        let id = new_id();
        let bot = Bot {
            id,
            name: spec.name.clone(),
            template: spec.template.clone(),
            is_front: spec.is_front,
            engine: spec.engine.clone().unwrap_or_else(|| "default".into()),
            mascot_seed: mascot_seed(&id),
            created_at_ms: now_ms(),
            model: spec.model.clone(),
            soul: spec.soul.clone(),
            instructions: spec.instructions.clone(),
            workdir: spec.workdir.clone(),
            mascot: spec.mascot.clone(),
            capabilities: spec.capabilities.clone(),
            channel_id: channel,
            effort: spec.effort.clone().filter(|e| !e.is_empty()),
            personal_config: spec.personal_config.unwrap_or(false),
        };
        if bot.is_front {
            self.clear_front()?;
        }
        let res = self.conn.execute(
            "INSERT INTO bots (id, name, template, is_front, engine, model, soul, instructions,
                               workdir, mascot, capabilities, channel_id, mascot_seed,
                               created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                bot.id.to_string(),
                bot.name,
                bot.template,
                bot.is_front,
                bot.engine,
                bot.model,
                bot.soul,
                bot.instructions,
                bot.workdir,
                mascot_json(&bot.mascot)?,
                serde_json::to_string(&bot.capabilities)?,
                bot.channel_id.map(|c| c.to_string()),
                bot.mascot_seed,
                bot.created_at_ms
            ],
        );
        map_unique(res, || format!("bot «{}»", spec.name))?;
        // Aparte, y solo si no son los de por defecto: los tests de migraciones crean bots en
        // esquemas de antes de estas columnas (#370, #372).
        if bot.effort.is_some() || bot.personal_config {
            self.conn.execute(
                "UPDATE bots SET effort = ?2, personal_config = ?3 WHERE id = ?1",
                params![bot.id.to_string(), bot.effort, bot.personal_config],
            )?;
        }
        Ok(bot)
    }

    /// Crea un bot y su canal directo en una transacción.
    pub fn create_bot_with_channel(&self, spec: &BotSpec) -> Result<(Bot, Channel)> {
        self.create_bot_with_permissions(spec, &[])
    }

    /// Crea un bot, su canal y sus reglas iniciales en una transacción.
    pub fn create_bot_with_permissions(
        &self,
        spec: &BotSpec,
        rules: &[PermissionRule],
    ) -> Result<(Bot, Channel)> {
        let tx = self.conn.unchecked_transaction()?;
        let result = self.insert_bot_with_channel(spec)?;
        if !rules.is_empty() {
            self.set_bot_permissions(result.0.id, rules)?;
        }
        tx.commit()?;
        Ok(result)
    }

    fn insert_bot_with_channel(&self, spec: &BotSpec) -> Result<(Bot, Channel)> {
        let mut bot = self.insert_bot_row(spec, None)?;
        let channel = self.insert_channel(&format!("dm-{}", bot.id.simple()), Some(bot.id))?;
        self.set_bot_channel(bot.id, channel.id)?;
        bot.channel_id = Some(channel.id);
        Ok((bot, channel))
    }

    /// Inserta las copias y sus rutinas en bloque. Las referencias locales se asignan aquí.
    pub fn import_template(
        &self,
        bots: Vec<(BotSpec, Vec<Routine>, Vec<PermissionRule>)>,
        team: Option<&str>,
        origin: Option<&omabot_proto::sharing::PackOrigin>,
        content_hash: &str,
    ) -> Result<TemplateCopies> {
        let tx = self.conn.unchecked_transaction()?;
        let install_id = if let Some(origin) = origin {
            let id = uuid::Uuid::now_v7().to_string();
            tx.execute(
                "INSERT INTO pack_installs (id, pack, version, content_hash, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![id, origin.pack, origin.version, content_hash, now_ms()],
            )?;
            Some(id)
        } else {
            None
        };
        let mut copies = TemplateCopies {
            bots: Vec::new(),
            routines: Vec::new(),
            team: None,
            install_id: None,
        };
        for (spec, routines, rules) in bots {
            let (bot, channel) = self.insert_bot_with_channel(&spec)?;
            if let Some(install_id) = &install_id {
                for (kind, reference, installed_hash) in [
                    ("bot", bot.id.to_string(), pack_bot_hash(&bot)),
                    (
                        "channel",
                        channel.id.to_string(),
                        pack_channel_hash(&channel),
                    ),
                ] {
                    tx.execute(
                        "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![install_id, kind, reference, installed_hash],
                    )?;
                }
            }
            if !rules.is_empty() {
                self.set_bot_permissions(bot.id, &rules)?;
            }
            for mut routine in routines {
                routine.bot_id = bot.id;
                self.save_routine(&routine)?;
                copies.routines.push(routine);
            }
            copies.bots.push((bot, channel));
        }
        if let Some(name) = team {
            let mut fields = ChannelFields::new(name);
            fields.members = copies.bots.iter().map(|(bot, _)| bot.id).collect();
            copies.team = Some(self.create_team_channel(&fields)?);
            if let (Some(install_id), Some(channel)) = (&install_id, &copies.team) {
                tx.execute(
                    "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES (?1, 'channel', ?2, ?3)",
                    rusqlite::params![install_id, channel.id.to_string(), pack_channel_hash(channel)],
                )?;
            }
        }
        copies.install_id = install_id;
        tx.commit()?;
        Ok(copies)
    }

    /// Lo que creó la instalación de un paquete y sigue existiendo, por tipo y referencia.
    /// Vacío si el paquete no se instaló con procedencia.
    pub fn pack_items(&self, pack: &str) -> Result<Vec<PackItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT i.kind, i.ref, i.installed_hash FROM pack_items i
             JOIN pack_installs p ON p.id = i.install_id
             WHERE p.pack = ?1 ORDER BY i.kind, i.ref",
        )?;
        let rows = stmt.query_map([pack], |r| {
            Ok(PackItem {
                kind: r.get(0)?,
                reference: r.get(1)?,
                installed_hash: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Identificador de la última instalación de `pack`, si consta.
    pub fn pack_install_id(&self, pack: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM pack_installs WHERE pack = ?1 ORDER BY created_at_ms DESC LIMIT 1",
                [pack],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Instalaciones que empiezan por `prefix`, sin ningún bot activo y con algo todavía: paquete,
    /// habilidades que quedan y fecha.
    pub fn installs_without_bot(&self, prefix: &str) -> Result<Vec<(String, Vec<String>, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.pack, i.ref, p.created_at_ms FROM pack_installs p
             JOIN pack_items i ON i.install_id = p.id AND i.kind = 'skill'
             WHERE substr(p.pack, 1, length(?1)) = ?1 AND NOT EXISTS (
                SELECT 1 FROM pack_items o JOIN bots b ON b.id = o.ref AND b.deleted_at_ms IS NULL
                WHERE o.install_id = p.id AND o.kind = 'bot')
             ORDER BY p.created_at_ms, p.pack, i.ref",
        )?;
        let rows = stmt.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let mut found: Vec<(String, Vec<String>, i64)> = Vec::new();
        for row in rows {
            let (pack, skill, at): (String, String, i64) = row?;
            match found.last_mut() {
                Some((last, skills, _)) if *last == pack => skills.push(skill),
                _ => found.push((pack, vec![skill], at)),
            }
        }
        Ok(found)
    }

    /// Bots activos creados por instalaciones cuyo nombre empieza por `prefix`: paquete, bot,
    /// nombre actual y fecha.
    pub fn bots_installed_by(&self, prefix: &str) -> Result<Vec<(String, BotId, String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.pack, i.ref, b.name, p.created_at_ms FROM pack_installs p
             JOIN pack_items i ON i.install_id = p.id AND i.kind = 'bot'
             JOIN bots b ON b.id = i.ref AND b.deleted_at_ms IS NULL
             WHERE substr(p.pack, 1, length(?1)) = ?1 ORDER BY p.created_at_ms",
        )?;
        let rows = stmt.query_map([prefix], |r| {
            Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (pack, id, name, at): (String, String, String, i64) = row?;
            if let Ok(id) = id.parse() {
                found.push((pack, id, name, at));
            }
        }
        Ok(found)
    }

    /// Si el paquete tiene al menos una instalación con procedencia registrada.
    pub fn pack_is_installed(&self, pack: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pack_installs WHERE pack = ?1)",
            [pack],
            |row| row.get(0),
        )?)
    }

    /// Evalúa los recursos de un paquete sin borrarlos. `current_hashes` solo debe incluir
    /// recursos que existen y sobre los que el daemon pudo calcular la huella actual.
    pub fn preview_pack_removal(
        &self,
        pack: &str,
        current_hashes: &[(String, String, String)],
    ) -> Result<Vec<PackRemovalItem>> {
        let items = self.pack_items(pack)?;
        // A bot scheduled for removal does not keep its package skill alive. Any package bot
        // that is edited, shared or has deliveries does keep that skill alive.
        let mut removing_bots = std::collections::HashSet::new();
        let mut bot_shared = self.conn.prepare(
            "SELECT EXISTS(SELECT 1 FROM pack_items other JOIN pack_installs p ON p.id = other.install_id
             WHERE other.kind = 'bot' AND other.ref = ?2 AND p.pack != ?1)",
        )?;
        for owned in items.iter().filter(|owned| owned.kind == "bot") {
            let Some((_, _, hash)) = current_hashes
                .iter()
                .find(|(kind, reference, _)| kind == "bot" && reference == &owned.reference)
            else {
                continue;
            };
            if hash != &owned.installed_hash {
                continue;
            }
            let shared: bool =
                bot_shared.query_row(rusqlite::params![pack, owned.reference], |row| row.get(0))?;
            let has_deliveries: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE author_kind IN ('human', 'bot') AND (bot_id = ?1 OR channel_id IN (SELECT channel_id FROM bots WHERE id = ?1) OR channel_id IN (SELECT c.id FROM channels c WHERE instr(c.members, ?1) > 0)))
                 OR EXISTS(SELECT 1 FROM channel_page_versions WHERE author_id = ?1 OR channel_id IN (SELECT c.id FROM channels c WHERE instr(c.members, ?1) > 0))",
                [&owned.reference],
                |row| row.get(0),
            )?;
            let protected: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM bots WHERE id = ?1 AND is_front = 1 AND deleted_at_ms IS NULL)",
                [&owned.reference],
                |row| row.get(0),
            )?;
            if !shared && !has_deliveries && !protected {
                removing_bots.insert(owned.reference.clone());
            }
        }
        let mut stmt = self.conn.prepare(
            "SELECT EXISTS(
                SELECT 1 FROM pack_items other
                JOIN pack_installs p ON p.id = other.install_id
                WHERE other.kind = ?2 AND other.ref = ?3 AND p.pack != ?1
             )",
        )?;
        let mut skill_users = self.conn.prepare(
            "SELECT s.bot_id FROM bot_skills s JOIN bots b ON b.id = s.bot_id
             WHERE s.skill = ?1 AND b.deleted_at_ms IS NULL",
        )?;
        let mut channel_members = self
            .conn
            .prepare("SELECT members, bot_id FROM channels WHERE id = ?1")?;
        items
            .into_iter()
            .map(|item| {
                let current = current_hashes.iter().find(|(kind, reference, _)| {
                    kind == &item.kind && reference == &item.reference
                });
                let Some((_, _, hash)) = current else {
                    return Ok(PackRemovalItem {
                        item,
                        retention: Some(PackItemRetention::Missing),
                    });
                };
                let package_shared: bool = stmt.query_row(
                    rusqlite::params![pack, item.kind, item.reference],
                    |row| row.get(0),
                )?;
                let used_outside: bool = match item.kind.as_str() {
                    "skill" => {
                        let mut rows = skill_users.query([&item.reference])?;
                        let mut used_outside = false;
                        while let Some(row) = rows.next()? {
                            let bot_id: String = row.get(0)?;
                            if !removing_bots.contains(&bot_id) {
                                used_outside = true;
                                break;
                            }
                        }
                        used_outside
                    }
                    "channel" => {
                        if let Some((members, bot_id)) = channel_members
                            .query_row([&item.reference], |row| {
                                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                            })
                            .optional()?
                        {
                            if let Some(bot_id) = bot_id {
                                !removing_bots.contains(&bot_id)
                            } else {
                                let members: Vec<String> = serde_json::from_str(&members)?;
                                if members.is_empty() {
                                    let mut bots = self.conn.prepare(
                                        "SELECT id FROM bots WHERE deleted_at_ms IS NULL",
                                    )?;
                                    let ids = bots
                                        .query_map([], |row| row.get::<_, String>(0))?
                                        .collect::<std::result::Result<Vec<_>, _>>()?;
                                    ids.iter().any(|id| !removing_bots.contains(id))
                                } else {
                                    members.iter().any(|id| !removing_bots.contains(id))
                                }
                            }
                        } else {
                            false
                        }
                    }
                    _ => false,
                };
                let shared = package_shared || used_outside;
                let protected: bool = if item.kind == "bot" {
                    self.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM bots WHERE id = ?1 AND is_front = 1 AND deleted_at_ms IS NULL)",
                        [&item.reference],
                        |row| row.get(0),
                    )?
                } else {
                    false
                };
                let has_deliveries: bool = match item.kind.as_str() {
                    "bot" => self.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM messages WHERE author_kind IN ('human', 'bot') AND (bot_id = ?1 OR channel_id IN (SELECT channel_id FROM bots WHERE id = ?1) OR channel_id IN (SELECT c.id FROM channels c WHERE instr(c.members, ?1) > 0)))
                         OR EXISTS(SELECT 1 FROM channel_page_versions WHERE author_id = ?1 OR channel_id IN (SELECT c.id FROM channels c WHERE instr(c.members, ?1) > 0))",
                        [&item.reference],
                        |row| row.get(0),
                    )?,
                    "channel" => self.conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM messages WHERE author_kind IN ('human', 'bot') AND channel_id = ?1)
                         OR EXISTS(SELECT 1 FROM channel_page_versions WHERE channel_id = ?1)",
                        [&item.reference],
                        |row| row.get(0),
                    )?,
                    _ => false,
                };
                let retention = if has_deliveries {
                    Some(PackItemRetention::HasDeliveries)
                } else if shared {
                    Some(PackItemRetention::Shared)
                } else if hash != &item.installed_hash {
                    Some(PackItemRetention::Edited)
                } else if protected {
                    Some(PackItemRetention::Protected)
                } else {
                    None
                };
                Ok(PackRemovalItem { item, retention })
            })
            .collect()
    }

    /// Anota una skill antes de borrar su fichero. La fila de propiedad se conserva hasta que
    /// desaparezca el fichero; el llamador puede deshacer esta anotación si falla el borrado.
    pub fn record_pack_removal(
        &self,
        pack: &str,
        kind: &str,
        reference: &str,
        preview_id: &str,
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let _install_id: String = self.conn.query_row(
            "SELECT p.id FROM pack_installs p JOIN pack_items i ON i.install_id = p.id
             WHERE p.pack = ?1 AND i.kind = ?2 AND i.ref = ?3 ORDER BY p.created_at_ms DESC LIMIT 1",
            rusqlite::params![pack, kind, reference],
            |row| row.get(0),
        )?;
        let already_recorded: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pack_removals WHERE pack = ?1 AND kind = ?2 AND ref = ?3 AND preview_id = ?4)",
            rusqlite::params![pack, kind, reference, preview_id],
            |row| row.get(0),
        )?;
        if already_recorded {
            tx.commit()?;
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO pack_removals (pack, kind, ref, preview_id, removed_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![pack, kind, reference, preview_id, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deshace la anotación previa si una skill no pudo borrarse del disco.
    pub fn undo_pack_removal_record(
        &self,
        pack: &str,
        kind: &str,
        reference: &str,
        preview_id: &str,
    ) -> Result<()> {
        self.conn.execute(
            "DELETE FROM pack_removals WHERE id = (
                SELECT id FROM pack_removals WHERE pack = ?1 AND kind = ?2 AND ref = ?3 AND preview_id = ?4
                ORDER BY id DESC LIMIT 1
             )",
            rusqlite::params![pack, kind, reference, preview_id],
        )?;
        Ok(())
    }

    /// Retira un bot instalado, conservando sus filas históricas y auditando en la misma tx.
    pub fn remove_pack_bot(&self, pack: &str, reference: &str, preview_id: &str) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some(id) = reference.parse::<BotId>().ok() else {
            tx.rollback()?;
            return Ok(false);
        };
        let Some(bot) = self.get_bot(id)? else {
            tx.rollback()?;
            return Ok(false);
        };
        let hash = pack_bot_hash(&bot);
        let state = self.preview_pack_removal(pack, &[("bot".into(), reference.into(), hash)])?;
        if bot.is_front
            || !state.iter().any(|entry| {
                entry.item.kind == "bot"
                    && entry.item.reference == reference
                    && entry.retention.is_none()
            })
        {
            tx.rollback()?;
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO pack_removals (pack, kind, ref, preview_id, removed_at_ms) VALUES (?1, 'bot', ?2, ?3, ?4)",
            rusqlite::params![pack, reference, preview_id, now_ms()],
        )?;
        let removed = self.soft_delete_bot(id)?;
        if removed {
            tx.commit()?;
        } else {
            tx.rollback()?;
        }
        Ok(removed)
    }

    /// Archiva un canal instalado sin borrar su historial y guarda la retirada atómicamente.
    pub fn remove_pack_channel(
        &self,
        pack: &str,
        reference: &str,
        preview_id: &str,
        current_hashes: &[(String, String, String)],
    ) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some(channel) = self.find_channel(reference)? else {
            tx.rollback()?;
            return Ok(false);
        };
        let hash = pack_channel_hash(&channel);
        // Hace falta el paquete entero: sin saber qué bots se van con él, sus canales parecerían
        // de otros.
        let mut current = current_hashes.to_vec();
        current.retain(|(kind, owned, _)| !(kind == "channel" && owned == reference));
        current.push(("channel".into(), reference.into(), hash));
        let state = self.preview_pack_removal(pack, &current)?;
        if !state.iter().any(|entry| {
            entry.item.kind == "channel"
                && entry.item.reference == reference
                && entry.retention.is_none()
        }) {
            tx.rollback()?;
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO pack_removals (pack, kind, ref, preview_id, removed_at_ms) VALUES (?1, 'channel', ?2, ?3, ?4)",
            rusqlite::params![pack, reference, preview_id, now_ms()],
        )?;
        let changed = self.conn.execute(
            "UPDATE channels SET archived_at_ms = ?2 WHERE id = ?1 AND archived_at_ms IS NULL",
            params![reference, now_ms()],
        )? > 0;
        if changed {
            self.conn.execute(
                "DELETE FROM pack_items WHERE kind = 'channel' AND ref = ?1",
                [reference],
            )?;
            tx.commit()?;
        } else {
            tx.rollback()?;
        }
        Ok(changed)
    }

    /// Auditoría sintética para pruebas y soporte; ordenada según la inserción.
    pub fn pack_removals(&self, pack: &str) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT kind, ref, preview_id FROM pack_removals WHERE pack = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([pack], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// Quita instalaciones ya vacías; el historial `pack_removals` es independiente.
    pub fn forget_empty_pack_installs(&self, pack: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM pack_installs WHERE pack = ?1 AND NOT EXISTS (SELECT 1 FROM pack_items WHERE install_id = pack_installs.id)",
            [pack],
        )?;
        Ok(())
    }

    /// Elimina la procedencia de una skill cuando desaparece de la biblioteca.
    pub fn forget_pack_skill(&self, skill: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM pack_items WHERE kind = 'skill' AND ref = ?1",
            [skill],
        )?;
        Ok(())
    }

    /// Registra una skill creada por un paquete tras persistirse correctamente en disco.
    pub fn register_pack_skill(
        &self,
        install_id: &str,
        skill: &str,
        installed_hash: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES (?1, 'skill', ?2, ?3)",
            rusqlite::params![install_id, skill, installed_hash],
        )?;
        Ok(())
    }

    /// Sustituye la configuración editable de un bot activo. `None` si no existe.
    /// Si `spec.is_front`, el principal anterior deja de serlo. `effort` y `personal_config`
    /// en `None` no se tocan (`Some("")` quita el esfuerzo). Con `keep_mascot`, la mascota
    /// guardada se queda byte a byte como está; sin él, `mascot` la sustituye o la quita.
    pub fn update_bot(&self, id: BotId, spec: &BotSpec) -> Result<Option<Bot>> {
        self.update_bot_checked(id, spec, None, None)
    }

    /// Compara y escribe en la misma transacción, también frente a otros clientes SQLite.
    pub fn update_bot_checked(
        &self,
        id: BotId,
        spec: &BotSpec,
        expected: Option<&Bot>,
        previous: Option<&BotConfig>,
    ) -> Result<Option<Bot>> {
        let tx = if expected.is_some() || previous.is_some() {
            rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Immediate,
            )?
        } else {
            self.conn.unchecked_transaction()?
        };
        if let Some(expected) = expected
            && self.get_bot(id)?.as_ref() != Some(expected)
        {
            return Err(StoreError::Rejected(
                "La configuración del agente ha cambiado. Revisa antes de guardar.".into(),
            ));
        }
        if let Some(previous) = previous {
            let latest = self.latest_bot_version(id)?;
            if latest.as_ref().is_none_or(|v| v.config != *previous) {
                let source = if latest.is_some() {
                    BotVersionSource::Manual
                } else {
                    BotVersionSource::Initial
                };
                Self::insert_version_in(&tx, id, previous, source, None, None)?;
            }
        }
        if spec.is_front {
            self.conn.execute(
                "UPDATE bots SET is_front = 0 WHERE is_front = 1 AND id != ?1",
                [id.to_string()],
            )?;
        }
        let res = self.conn.execute(
            "UPDATE bots SET name = ?2, template = ?3, is_front = ?4, engine = ?5, model = ?6,
                             soul = ?7, instructions = ?8, workdir = ?9,
                             mascot = CASE WHEN ?12 THEN mascot ELSE ?10 END,
                             capabilities = ?11
             WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![
                id.to_string(),
                spec.name,
                spec.template,
                spec.is_front,
                spec.engine.as_deref().unwrap_or("default"),
                spec.model,
                spec.soul,
                spec.instructions,
                spec.workdir,
                mascot_json(&spec.mascot)?,
                serde_json::to_string(&spec.capabilities)?,
                spec.keep_mascot,
            ],
        );
        map_unique(res, || format!("bot «{}»", spec.name))?;
        if let Some(effort) = &spec.effort {
            self.conn.execute(
                "UPDATE bots SET effort = ?2 WHERE id = ?1",
                params![id.to_string(), Some(effort).filter(|e| !e.is_empty())],
            )?;
        }
        if let Some(on) = spec.personal_config {
            self.conn.execute(
                "UPDATE bots SET personal_config = ?2 WHERE id = ?1",
                params![id.to_string(), on],
            )?;
        }
        if spec
            .engine
            .as_deref()
            .is_some_and(|engine| engine != "default")
        {
            self.dismiss_onboarding(id)?;
        }
        let bot = self.get_bot(id)?;
        tx.commit()?;
        Ok(bot)
    }

    /// Convierte un bot activo en el principal (y quita la marca al anterior), en una
    /// transacción. Devuelve `false` y no cambia nada si el bot no existe o está retirado:
    /// nunca se queda el equipo sin principal.
    pub fn set_front(&self, id: BotId) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        self.clear_front()?;
        let n = self.conn.execute(
            "UPDATE bots SET is_front = 1 WHERE id = ?1 AND deleted_at_ms IS NULL",
            [id.to_string()],
        )?;
        if n == 0 {
            // Al soltar `tx` sin confirmar se deshace `clear_front`.
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    /// Cambia el principal y, si procede, concede coordinación en la misma transacción.
    pub fn set_front_with_grant(&self, id: BotId, grant: bool) -> Result<Option<Bot>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some(mut bot) = self.get_bot(id)? else {
            return Ok(None);
        };
        self.clear_front()?;
        bot.is_front = true;
        if grant && !bot.capabilities.iter().any(|c| c == "coordination") {
            bot.capabilities.push("coordination".to_owned());
        }
        self.conn.execute(
            "UPDATE bots SET is_front = 1, capabilities = ?2 WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![id.to_string(), serde_json::to_string(&bot.capabilities)?],
        )?;
        tx.commit()?;
        Ok(Some(bot))
    }

    /// Retira un bot y traspasa el principal, si es necesario, en una sola transacción.
    pub fn delete_bot_with_successor(
        &self,
        id: BotId,
        successor: Option<BotId>,
    ) -> Result<Option<(Bot, Option<Bot>)>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some(bot) = self.get_bot(id)? else {
            return Ok(None);
        };
        let replacement = if bot.is_front {
            let other = successor.filter(|other| *other != id).ok_or_else(|| {
                StoreError::InvalidRequest("Designa otro bot principal antes de retirarlo.".into())
            })?;
            let mut replacement = self
                .get_bot(other)?
                .ok_or_else(|| StoreError::NotFound("No existe el nuevo bot principal.".into()))?;
            self.clear_front()?;
            self.conn.execute(
                "UPDATE bots SET is_front = 1 WHERE id = ?1 AND deleted_at_ms IS NULL",
                [other.to_string()],
            )?;
            replacement.is_front = true;
            Some(replacement)
        } else {
            None
        };
        self.soft_delete_bot(id)?;
        tx.commit()?;
        Ok(Some((bot, replacement)))
    }

    /// Actualiza la copia en caché del alma y las instrucciones (la fuente de verdad son
    /// `SOUL.md` y `AGENTS.md`). Devuelve `false` si el bot no existe o está retirado.
    pub fn set_bot_texts(
        &self,
        id: BotId,
        soul: Option<&str>,
        instructions: Option<&str>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE bots SET soul = ?2, instructions = ?3 WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![id.to_string(), soul, instructions],
        )?;
        Ok(n > 0)
    }

    /// Da al bot un canal directo propio (`dm-<id>`) y lo apunta como su conversación. Se usa
    /// cuando un principal que hablaba en `#general` deja de serlo.
    pub fn give_direct_channel(&self, id: BotId) -> Result<Channel> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let name = format!("dm-{}", id.simple());
        let channel = match self.find_channel(&name)? {
            Some(c) if c.bot_id == Some(id) => c,
            _ => self.insert_channel(&name, Some(id))?,
        };
        self.set_bot_channel(id, channel.id)?;
        tx.commit()?;
        Ok(channel)
    }

    fn clear_front(&self) -> Result<()> {
        self.conn
            .execute("UPDATE bots SET is_front = 0 WHERE is_front = 1", [])?;
        Ok(())
    }

    pub fn set_bot_channel(&self, id: BotId, channel: ChannelId) -> Result<()> {
        self.conn.execute(
            "UPDATE bots SET channel_id = ?2 WHERE id = ?1",
            params![id.to_string(), channel.to_string()],
        )?;
        Ok(())
    }

    /// Retira un bot: deja de listarse y libera su nombre. Devuelve `false` si no existía.
    pub fn delete_bot(&self, id: BotId) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if self.get_bot(id)?.is_some_and(|bot| bot.is_front) {
            return Err(StoreError::Rejected(
                "Designa otro bot principal antes de retirarlo.".into(),
            ));
        }
        let removed = self.soft_delete_bot(id)?;
        tx.commit()?;
        Ok(removed)
    }

    /// Marca el bot retirado y cierra su identidad inicial dentro de la transacción llamadora.
    fn soft_delete_bot(&self, id: BotId) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE bots SET deleted_at_ms = ?2 WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![id.to_string(), now_ms()],
        )?;
        self.finish_initial_team_identity(id)?;
        self.conn.execute(
            "DELETE FROM daemon_settings WHERE substr(key, 1, length(?1)) = ?1",
            [format!("{TASK_SESSION_PREFIX}{id}:")],
        )?;
        Ok(n > 0)
    }

    /// Bots activos, por fecha de creación.
    pub fn list_bots(&self) -> Result<Vec<Bot>> {
        self.list_bots_by_filter(
            "deleted_at_ms IS NULL AND NOT EXISTS (
                SELECT 1 FROM daemon_settings WHERE key = 'initial_team.identity.' || bots.id
            )",
        )
    }

    fn list_bots_by_filter(&self, filter: &str) -> Result<Vec<Bot>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {BOT_COLS} FROM bots WHERE {filter} ORDER BY id"
        ))?;
        let rows = st.query_map([], bot_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Bot activo por id.
    pub fn get_bot(&self, id: BotId) -> Result<Option<Bot>> {
        if self.initial_team_identity_pending(id)? {
            return Ok(None);
        }
        self.get_bot_including_pending(id)
    }

    fn get_bot_including_pending(&self, id: BotId) -> Result<Option<Bot>> {
        self.conn
            .query_row(
                &format!("SELECT {BOT_COLS} FROM bots WHERE id = ?1 AND deleted_at_ms IS NULL"),
                [id.to_string()],
                bot_from_row,
            )
            .optional()?
            .transpose()
    }

    /// El interlocutor principal (bot activo con `is_front`).
    pub fn front_bot(&self) -> Result<Option<Bot>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {BOT_COLS} FROM bots WHERE is_front = 1 AND deleted_at_ms IS NULL"
                ),
                [],
                bot_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn count_bots(&self) -> Result<usize> {
        count(
            &self.conn,
            "SELECT COUNT(*) FROM bots WHERE deleted_at_ms IS NULL AND NOT EXISTS (
                SELECT 1 FROM daemon_settings WHERE key = 'initial_team.identity.' || bots.id
            )",
        )
    }

    // ──────────────────────────── Canales ────────────────────────────

    pub fn create_channel(&self, name: &str) -> Result<Channel> {
        self.insert_channel(name, None)
    }

    fn insert_channel(&self, name: &str, bot_id: Option<BotId>) -> Result<Channel> {
        let ch = Channel {
            bot_id,
            ..ChannelFields::new(name).into_channel()
        };
        self.insert_channel_row(&ch)?;
        Ok(ch)
    }

    /// Crea un canal del equipo con su descripción, carpeta y miembros (ya validados).
    pub fn create_team_channel(&self, fields: &ChannelFields) -> Result<Channel> {
        let ch = fields.clone().into_channel();
        self.insert_channel_row(&ch)?;
        Ok(ch)
    }

    fn insert_channel_row(&self, ch: &Channel) -> Result<()> {
        let res = self.conn.execute(
            "INSERT INTO channels (id, name, created_at_ms, bot_id, description, workdir, members,
                                   reply_mode, max_bot_replies)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                ch.id.to_string(),
                ch.name,
                ch.created_at_ms,
                ch.bot_id.map(|b| b.to_string()),
                ch.description,
                ch.workdir,
                members_json(&ch.members)?,
                ch.reply_mode.as_str(),
                ch.max_bot_replies,
            ],
        );
        map_unique(res, || format!("canal #{}", ch.name))
    }

    /// Cambia nombre, descripción, carpeta, miembros, modo de respuesta y límite de respuestas
    /// encadenadas de un canal. `None` si no existe.
    pub fn update_channel(&self, id: ChannelId, fields: &ChannelFields) -> Result<Option<Channel>> {
        let res = self.conn.execute(
            "UPDATE channels SET name = ?2, description = ?3, workdir = ?4, members = ?5,
                                 reply_mode = ?6, max_bot_replies = ?7
             WHERE id = ?1",
            params![
                id.to_string(),
                fields.name,
                fields.description,
                fields.workdir,
                members_json(&fields.members)?,
                fields.reply_mode.as_str(),
                fields.max_bot_replies,
            ],
        );
        map_unique(res, || format!("canal #{}", fields.name))?;
        self.find_channel(&id.to_string())
    }

    /// Pone `title` como descripción del canal `id` solo si aún no tiene (#373: título
    /// automático). Devuelve el canal si la ha puesto.
    pub fn set_channel_title_if_empty(
        &self,
        id: ChannelId,
        title: &str,
    ) -> Result<Option<Channel>> {
        let n = self.conn.execute(
            "UPDATE channels SET description = ?2
             WHERE id = ?1 AND (description IS NULL OR trim(description) = '')",
            params![id.to_string(), title],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.find_channel(&id.to_string())
    }

    /// Archiva (o recupera) un canal. `None` si no existe.
    pub fn set_channel_archived(&self, id: ChannelId, archived: bool) -> Result<Option<Channel>> {
        self.conn.execute(
            "UPDATE channels SET archived_at_ms = ?2 WHERE id = ?1",
            params![id.to_string(), archived.then(now_ms)],
        )?;
        self.find_channel(&id.to_string())
    }

    /// Canales visibles: los públicos sin archivar y los directos de bots activos.
    pub fn list_channels(&self) -> Result<Vec<Channel>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {CHANNEL_COLS} FROM channels
             WHERE (bot_id IS NULL AND archived_at_ms IS NULL)
                OR bot_id IN (
                    SELECT id FROM bots WHERE deleted_at_ms IS NULL AND NOT EXISTS (
                        SELECT 1 FROM daemon_settings WHERE key = 'initial_team.identity.' || bots.id
                    )
                )
             ORDER BY id"
        ))?;
        let rows = st.query_map([], channel_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Busca un canal por UUID o por nombre (con o sin `#`), archivado o no.
    pub fn find_channel(&self, reference: &str) -> Result<Option<Channel>> {
        let reference = omabot_proto::normalize_channel_ref(reference);
        let sql = find_channel_sql(reference);
        self.conn
            .query_row(&sql, [reference], channel_from_row)
            .optional()?
            .transpose()
    }

    /// Canales del equipo sin archivar.
    pub fn count_channels(&self) -> Result<usize> {
        count(
            &self.conn,
            "SELECT COUNT(*) FROM channels WHERE bot_id IS NULL AND archived_at_ms IS NULL",
        )
    }

    // ─────────────────────────── Mensajes ───────────────────────────

    /// Guarda un mensaje. Sus adjuntos tienen que estar ya guardados
    /// ([`Store::insert_attachment`]) y sin mensaje: quedan ligados a este, en una sola
    /// transacción. Si alguno no existe o ya es de otro mensaje, no se guarda nada
    /// ([`StoreError::Conflict`]).
    pub fn insert_message(&self, m: &Message) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        Self::insert_message_in(&tx, m)?;
        tx.commit()?;
        Ok(())
    }

    /// Captura de una sola lectura la configuración principal y su revisión.
    pub fn primary_engine_snapshot(&self, bot: BotId) -> Result<Option<PrimaryEngineSnapshot>> {
        if self.initial_team_identity_pending(bot)? {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT engine, model, personal_config, primary_config_revision FROM bots
             WHERE id = ?1 AND deleted_at_ms IS NULL",
                [bot.to_string()],
                |r| {
                    Ok(PrimaryEngineSnapshot {
                        engine: r.get(0)?,
                        model: r.get(1)?,
                        personal_config: r.get(2)?,
                        revision: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Guarda una respuesta visible y, en la misma transacción, el estado del relevo y
    /// el aviso de retorno cuando corresponda. Devuelve si se guardó dicho aviso.
    /// No llamar para respuestas silenciosas, fallidas o canceladas.
    pub fn insert_visible_reply(&self, m: &Message, role: VisibleReplyRole<'_>) -> Result<bool> {
        self.insert_visible_reply_with_notices(m, role, &[])
    }

    /// Como [`Store::insert_visible_reply`], con los avisos retenidos de una ronda.
    /// Se insertan en orden y solo se publican tras confirmar la transacción.
    pub fn insert_visible_reply_with_notices(
        &self,
        m: &Message,
        role: VisibleReplyRole<'_>,
        notices: &[Message],
    ) -> Result<bool> {
        let Author::Bot { bot_id } = &m.author else {
            return Err(StoreError::Rejected(
                "la respuesta visible debe ser de un bot".into(),
            ));
        };
        let tx = self.conn.unchecked_transaction()?;
        for notice in notices {
            if notice.author != Author::System
                || notice.channel_id != m.channel_id
                || notice.in_reply_to.is_some()
            {
                return Err(StoreError::Rejected("aviso de relevo inválido".into()));
            }
            let mut notice = notice.clone();
            notice.notice_for = Some(m.id);
            Self::insert_message_in(&tx, &notice)?;
        }
        Self::insert_message_in(&tx, m)?;
        let revision = match &role {
            VisibleReplyRole::Other => None,
            VisibleReplyRole::Fallback { revision, .. }
            | VisibleReplyRole::Primary { revision, .. } => Some(*revision),
        };
        if let Some(revision) = revision {
            let current: i64 = tx.query_row(
                "SELECT primary_config_revision FROM bots WHERE id = ?1",
                [bot_id.to_string()],
                |r| r.get(0),
            )?;
            if revision != current {
                tx.commit()?;
                return Ok(false);
            }
        }
        let mut returned = false;
        match role {
            VisibleReplyRole::Other => {}
            VisibleReplyRole::Fallback {
                revision: _,
                primary_engine,
                primary_model,
            } => {
                tx.execute(
                    "INSERT INTO pending_engine_return (bot_id, channel_id, primary_engine, primary_model)
                     VALUES (?1, ?2, ?3, ?4) ON CONFLICT(bot_id, channel_id) DO UPDATE SET
                     primary_engine = excluded.primary_engine, primary_model = excluded.primary_model",
                    params![bot_id.to_string(), m.channel_id.to_string(), primary_engine, primary_model],
                )?;
            }
            VisibleReplyRole::Primary {
                revision: _,
                primary_engine,
                primary_model,
                notice,
            } => {
                let matched = tx.execute(
                    "DELETE FROM pending_engine_return WHERE bot_id = ?1 AND channel_id = ?2
                     AND primary_engine = ?3 AND primary_model IS ?4",
                    params![
                        bot_id.to_string(),
                        m.channel_id.to_string(),
                        primary_engine,
                        primary_model
                    ],
                )? == 1;
                if matched {
                    if notice.author != Author::System
                        || notice.channel_id != m.channel_id
                        || notice.in_reply_to.is_some()
                    {
                        return Err(StoreError::Rejected("aviso de retorno inválido".into()));
                    }
                    let mut notice = notice.clone();
                    notice.notice_for = Some(m.id);
                    Self::insert_message_in(&tx, &notice)?;
                    returned = true;
                } else {
                    // Si cambió el principal, el estado anterior ya no representa este turno.
                    tx.execute(
                        "DELETE FROM pending_engine_return WHERE bot_id = ?1 AND channel_id = ?2",
                        params![bot_id.to_string(), m.channel_id.to_string()],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(returned)
    }

    /// Añade el id de un mensaje contestado a una respuesta ya guardada.
    pub fn add_reply_target(&self, reply: MessageId, target: MessageId) -> Result<()> {
        let current: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT replies_to FROM messages WHERE id = ?1",
                [reply.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(current) = current else {
            return Ok(());
        };
        let mut targets = parse_replies_to(current.as_deref()).unwrap_or_default();
        if !targets.contains(&target) {
            targets.push(target);
            self.conn.execute(
                "UPDATE messages SET replies_to = ?2 WHERE id = ?1",
                params![reply.to_string(), serde_json::to_string(&targets)?],
            )?;
        }
        Ok(())
    }

    /// Guarda un aviso automático y su origen sin exponerlo en el protocolo.
    pub fn insert_team_notice(&self, m: &Message) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        Self::insert_team_notice_in(&tx, m)?;
        tx.commit()?;
        Ok(())
    }

    /// Una sola vía de entrega: o quedan las notas pendientes, o se publica
    /// el aviso con su reserva y todas las notas quedan enviadas.
    pub fn insert_reserved_notice(
        &self,
        m: &Message,
        key: &str,
        pending: &str,
        notes: &[DiffNoteId],
    ) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        Self::insert_team_notice_in(&tx, m)?;
        self.put_setting(key, pending)?;
        if self.mark_diff_notes_sent(notes, m.created_at_ms)? != notes.len() {
            return Err(StoreError::Conflict(
                "Las notas ya se enviaron o se eliminaron.".into(),
            ));
        }
        tx.commit()?;
        Ok(())
    }

    fn insert_team_notice_in(tx: &rusqlite::Transaction<'_>, m: &Message) -> Result<()> {
        Self::insert_message_in(tx, m)?;
        tx.execute(
            "UPDATE messages SET team_notice = 1 WHERE id = ?1",
            [m.id.to_string()],
        )?;
        Ok(())
    }

    pub fn is_team_notice(&self, id: MessageId) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT team_notice FROM messages WHERE id = ?1 AND author_kind = 'system'",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    fn insert_message_in(tx: &rusqlite::Transaction<'_>, m: &Message) -> Result<()> {
        let (kind, bot_id) = match &m.author {
            Author::Human => ("human", None),
            Author::Bot { bot_id } => ("bot", Some(bot_id.to_string())),
            Author::System => ("system", None),
        };
        tx.execute(
            "INSERT INTO messages (id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, engine, model, notice_for)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                m.id.to_string(),
                m.channel_id.to_string(),
                kind,
                bot_id,
                m.text,
                m.in_reply_to.map(|u| u.to_string()),
                m.created_at_ms,
                m.engine,
                m.model,
                m.notice_for.map(|id| id.to_string())
            ],
        )?;
        if let Some(targets) = m.replies_to.as_ref().filter(|ids| !ids.is_empty()) {
            tx.execute(
                "UPDATE messages SET replies_to = ?2 WHERE id = ?1",
                params![m.id.to_string(), serde_json::to_string(targets)?],
            )?;
        }
        if let Some(recipient) = m.recipient_bot_id {
            tx.execute(
                "UPDATE messages SET recipient_bot_id = ?2 WHERE id = ?1",
                params![m.id.to_string(), recipient.to_string()],
            )?;
        }
        for (position, a) in m.attachments.iter().enumerate() {
            let claimed = tx.execute(
                "UPDATE attachments SET message_id = ?2, position = ?3
                 WHERE id = ?1 AND message_id IS NULL",
                params![a.id.to_string(), m.id.to_string(), position as i64],
            )?;
            if claimed != 1 {
                return Err(StoreError::Conflict(format!(
                    "el adjunto {} no existe o ya está en otro mensaje",
                    a.id
                )));
            }
        }
        Ok(())
    }

    /// Texto del último mensaje del bot en el canal indicado.
    pub fn last_bot_message(&self, bot: BotId, channel: ChannelId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT text FROM messages WHERE bot_id = ?1 AND author_kind = 'bot'
                 AND channel_id = ?2
                 ORDER BY id DESC LIMIT 1",
                params![bot.to_string(), channel.to_string()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Texto y fecha de los últimos `limit` mensajes con texto del bot en el canal indicado, en
    /// orden cronológico.
    pub fn recent_bot_messages(
        &self,
        bot: BotId,
        channel: ChannelId,
        limit: u32,
    ) -> Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT text, created_at_ms FROM messages WHERE bot_id = ?1 AND author_kind = 'bot'
             AND channel_id = ?2 AND trim(text) <> '' ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = st.query_map(
            params![bot.to_string(), channel.to_string(), limit],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut messages = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        messages.reverse();
        Ok(messages)
    }

    /// Últimos `limit` mensajes de un canal, en orden cronológico, con sus adjuntos.
    pub fn recent_messages(&self, channel: ChannelId, limit: usize) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare_cached(RECENT_MESSAGES_SQL)?;
        let rows = st.query_map(params![channel.to_string(), limit as i64], message_from_row)?;
        let mut messages: Vec<Message> = rows.map(|r| r?).collect::<Result<_>>()?;
        if let Some(args) = recent_attachments_params(channel, &messages) {
            // Una sola consulta para los adjuntos de todo el tramo (los ids son UUID v7,
            // ordenados por fecha).
            let mut st = self.conn.prepare_cached(&recent_attachments_sql())?;
            let rows = st.query_map(args, |r| {
                Ok((r.get::<_, String>(0)?, attachment_from_row(r, 1)?))
            })?;
            let mut by_message: std::collections::HashMap<String, Vec<Attachment>> =
                Default::default();
            for row in rows {
                let (mid, a) = row?;
                by_message.entry(mid).or_default().push(a?);
            }
            for m in &mut messages {
                if let Some(list) = by_message.remove(&m.id.to_string()) {
                    m.attachments = list;
                }
            }
        }
        Ok(messages)
    }

    /// Tramo de conversación hasta una respuesta concreta, sin cargar los adjuntos.
    pub fn messages_through(
        &self,
        channel: ChannelId,
        last: MessageId,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, recipient_bot_id, replies_to, engine, model, notice_for
             FROM (SELECT * FROM messages WHERE channel_id = ?1 AND id <= ?2
                   ORDER BY id DESC LIMIT ?3)
             ORDER BY id",
        )?;
        let rows = st.query_map(
            params![channel.to_string(), last.to_string(), limit as i64],
            message_from_row,
        )?;
        rows.map(|r| r?).collect()
    }

    /// Tramo para compactar, en orden de escritura. El id de una respuesta se reserva
    /// antes de que acabe el turno, así que ordenar por id perdería mensajes dirigidos
    /// al bot mientras estaba trabajando.
    pub fn compaction_messages(
        &self,
        channel: ChannelId,
        after: Option<MessageId>,
        through: Option<MessageId>,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, recipient_bot_id, replies_to, engine, model, notice_for
             FROM messages
             WHERE channel_id = ?1
                 AND (?2 IS NULL OR rowid > (SELECT rowid FROM messages WHERE id = ?2))
                 AND (?3 IS NULL OR rowid <= (SELECT rowid FROM messages WHERE id = ?3))
             ORDER BY rowid DESC LIMIT ?4",
        )?;
        let rows = st.query_map(
            params![
                channel.to_string(),
                after.map(|id| id.to_string()),
                through.map(|id| id.to_string()),
                limit as i64,
            ],
            message_from_row,
        )?;
        rows.map(|r| r?).collect()
    }

    /// Guarda el aviso de un turno que terminó sin respuesta (#360): un mensaje de sistema
    /// con `in_reply_to` (el mensaje al que no respondió) y, aparte, el bot del turno en la
    /// columna `bot_id`, que el protocolo no muestra en los mensajes de sistema pero hace falta
    /// para reintentarlo ([`Store::turn_notice_bot`]).
    pub fn insert_turn_notice(&self, m: &Message, bot: BotId, task: Option<TaskId>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO messages (id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, retry_task_id, replies_to)
             VALUES (?1, ?2, 'system', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                m.id.to_string(),
                m.channel_id.to_string(),
                bot.to_string(),
                m.text,
                m.in_reply_to.map(|u| u.to_string()),
                m.created_at_ms,
                task.map(|id| id.to_string()),
                m.replies_to
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
            ],
        )?;
        Ok(())
    }

    /// Bot del aviso de turno sin respuesta `id` ([`Store::insert_turn_notice`]); `None` si
    /// no existe o no es un aviso de ese tipo.
    pub fn turn_notice_bot(&self, id: MessageId) -> Result<Option<BotId>> {
        let bot: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT bot_id FROM messages
                 WHERE id = ?1 AND author_kind = 'system' AND in_reply_to IS NOT NULL",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        bot.flatten().as_deref().map(parse_uuid).transpose()
    }

    /// Apunta en el aviso `id` de dónde venía el turno fallido (#1665). El texto es opaco para
    /// el store: lo escribe y lo lee el daemon.
    pub fn set_turn_notice_origin(&self, id: MessageId, origin: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET retry_origin = ?2
             WHERE id = ?1 AND author_kind = 'system' AND in_reply_to IS NOT NULL",
            params![id.to_string(), origin],
        )?;
        Ok(())
    }

    /// Lo que guardó [`Store::set_turn_notice_origin`]; `None` si no se guardó nada.
    pub fn turn_notice_origin(&self, id: MessageId) -> Result<Option<String>> {
        let origin: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT retry_origin FROM messages WHERE id = ?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(origin.flatten())
    }

    /// Suma `read` a lo leído por el mensaje o turno `id` (#1665) y, si aún no la tiene, apunta
    /// la razón `why`. Cada suma renueva su fecha; de paso olvida lo anterior a `keep_from_ms`.
    pub fn add_reading(
        &self,
        id: MessageId,
        read: u16,
        why: Option<&str>,
        now_ms: i64,
        keep_from_ms: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO readings (id, read, why, at_ms) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                 read = readings.read | excluded.read,
                 why = COALESCE(readings.why, excluded.why),
                 at_ms = excluded.at_ms",
            params![id.to_string(), i64::from(read), why, now_ms],
        )?;
        self.conn
            .execute("DELETE FROM readings WHERE at_ms < ?1", [keep_from_ms])?;
        Ok(())
    }

    /// Lo que apuntó [`Store::add_reading`]; `None` si no hay nada.
    pub fn reading(&self, id: MessageId) -> Result<Option<(u16, Option<String>)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT read, why FROM readings WHERE id = ?1",
                [id.to_string()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .map(|(read, why)| ((read & 0xffff) as u16, why)))
    }

    /// La tarea fijada en el turno fallido, o ninguna para avisos sin alcance acreditado.
    pub fn turn_notice_task(&self, id: MessageId) -> Result<Option<TaskId>> {
        let task: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT retry_task_id FROM messages WHERE id = ?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        task.flatten().as_deref().map(parse_uuid).transpose()
    }

    pub fn get_message(&self, id: MessageId) -> Result<Option<Message>> {
        let message = self
            .conn
            .query_row(
            "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, recipient_bot_id, replies_to, engine, model, notice_for
                 FROM messages WHERE id = ?1",
                [id.to_string()],
                message_from_row,
            )
            .optional()?
            .transpose()?;
        let Some(mut message) = message else {
            return Ok(None);
        };
        message.attachments = self.message_attachments(id)?;
        Ok(Some(message))
    }

    /// Mensajes recientes escritos por el bot, también en canales de equipo.
    pub fn library_messages(&self, bot: BotId, limit: u32) -> Result<Vec<(MessageId, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, substr(text, 1, 8192) FROM messages
             WHERE author_kind = 'bot' AND bot_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![bot.to_string(), limit], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?))
        })?;
        rows.map(|row| {
            let (id, text) = row?;
            Ok((parse_uuid(&id)?, text))
        })
        .collect()
    }

    /// Adjuntos publicados por el bot, sin depender de cuánto historial carga el cliente.
    pub fn library_attachments(
        &self,
        bot: BotId,
        limit: u32,
    ) -> Result<Vec<(Attachment, MessageId)>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {ATTACHMENT_COLUMNS}, a.message_id FROM attachments a
             JOIN messages m ON m.id = a.message_id
             WHERE m.author_kind = 'bot' AND m.bot_id = ?1
             ORDER BY m.id DESC, a.position, a.id LIMIT ?2",
        ))?;
        let rows = st.query_map(params![bot.to_string(), limit], |r| {
            Ok((attachment_from_row(r, 0)?, r.get::<_, String>(6)?))
        })?;
        rows.map(|row| {
            let (attachment, message) = row?;
            Ok((attachment?, parse_uuid(&message)?))
        })
        .collect()
    }

    /// Comprueba la autoría sin leer el texto ni cargar los otros adjuntos.
    pub fn is_bot_message(&self, bot: BotId, message: MessageId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages
             WHERE id = ?1 AND bot_id = ?2 AND author_kind = 'bot')",
            params![message.to_string(), bot.to_string()],
            |r| r.get(0),
        )?)
    }

    // ─────────────────────────── Adjuntos ───────────────────────────

    /// Guarda la ficha de un adjunto recién subido, todavía sin mensaje.
    pub fn insert_attachment(&self, a: &Attachment, created_at_ms: i64) -> Result<()> {
        let res = self.conn.execute(
            "INSERT INTO attachments (id, message_id, name, mime, size, sha256, kind, created_at_ms)
             VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                a.id.to_string(),
                a.name,
                a.mime,
                a.size as i64,
                a.sha256,
                kind_str(a.kind),
                created_at_ms
            ],
        );
        map_unique(res, || format!("adjunto {}", a.id))
    }

    /// Ficha de un adjunto y el mensaje al que pertenece (`None` si aún no se ha enviado).
    pub fn get_attachment(
        &self,
        id: AttachmentId,
    ) -> Result<Option<(Attachment, Option<MessageId>)>> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT a.message_id, {ATTACHMENT_COLUMNS} FROM attachments a WHERE a.id = ?1"
                ),
                [id.to_string()],
                |r| Ok((r.get::<_, Option<String>>(0)?, attachment_from_row(r, 1)?)),
            )
            .optional()?;
        let Some((message, attachment)) = row else {
            return Ok(None);
        };
        Ok(Some((
            attachment?,
            message.as_deref().map(parse_uuid).transpose()?,
        )))
    }

    /// Adjuntos de un mensaje, en orden.
    pub fn message_attachments(&self, message: MessageId) -> Result<Vec<Attachment>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {ATTACHMENT_COLUMNS} FROM attachments a WHERE a.message_id = ?1 ORDER BY a.position"
        ))?;
        let rows = st.query_map([message.to_string()], |r| attachment_from_row(r, 0))?;
        rows.map(|r| r?).collect()
    }

    /// Borra las fichas de los adjuntos que nunca llegaron a enviarse y son anteriores a
    /// `before_ms`. Devuelve sus ids (el daemon borra después los ficheros).
    /// `keep` son los que no se borran aunque lo parezca (los de mensajes en cola, #357).
    pub fn delete_orphan_attachments(
        &self,
        before_ms: i64,
        keep: &[AttachmentId],
    ) -> Result<Vec<AttachmentId>> {
        let keep: Vec<String> = keep.iter().map(|id| id.to_string()).collect();
        let mut st = self.conn.prepare_cached(
            "DELETE FROM attachments WHERE message_id IS NULL AND created_at_ms < ?1
               AND id NOT IN (SELECT value FROM json_each(?2)) RETURNING id",
        )?;
        let rows = st.query_map(params![before_ms, serde_json::to_string(&keep)?], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|r| parse_uuid(&r?)).collect()
    }

    // ──────────────────────── Log de eventos ────────────────────────

    /// Añade un evento al log. Devuelve su número de secuencia.
    pub fn append_event(&self, event: &Event) -> Result<i64> {
        // El identificador de envío solo vive en los recibos del daemon y el evento en vivo.
        let payload = match event {
            Event::MessageCreated { message } if message.client_id.is_some() => {
                let mut message = message.clone();
                message.client_id = None;
                serde_json::to_string(&Event::MessageCreated { message })?
            }
            _ => serde_json::to_string(event)?,
        };
        self.conn.execute(
            "INSERT INTO events (ts_ms, kind, payload) VALUES (?1, ?2, ?3)",
            params![now_ms(), event.kind(), payload],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Último número de secuencia del log (0 si está vacío).
    pub fn last_event_seq(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| r.get(0))?)
    }

    /// Eventos con `seq > after`, hasta `limit`.
    pub fn events_after(&self, after: i64, limit: usize) -> Result<Vec<LoggedEvent>> {
        let mut st = self.conn.prepare_cached(EVENTS_AFTER_SQL)?;
        let rows = st.query_map(params![after, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, ts_ms, payload) = row?;
            out.push(LoggedEvent {
                seq,
                ts_ms,
                event: serde_json::from_str(&payload)?,
            });
        }
        Ok(out)
    }

    // ─────────────────────── Línea de tiempo ───────────────────────

    /// Añade una entrada a la línea de tiempo (los textos llegan ya redactados). Devuelve la
    /// entrada con su `id`.
    pub fn insert_timeline(
        &self,
        ts_ms: i64,
        bot_id: Option<BotId>,
        task_id: Option<TaskId>,
        turn_id: Option<MessageId>,
        item: &TimelineItem,
    ) -> Result<TimelineEntry> {
        self.conn.execute(
            "INSERT INTO timeline (ts_ms, bot_id, task_id, turn_id, kind, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                ts_ms,
                bot_id.map(|u| u.to_string()),
                task_id.map(|u| u.to_string()),
                turn_id.map(|u| u.to_string()),
                item.kind(),
                serde_json::to_string(item)?
            ],
        )?;
        Ok(TimelineEntry {
            id: self.conn.last_insert_rowid(),
            ts_ms,
            bot_id,
            task_id,
            turn_id,
            rev: 0,
            item: item.clone(),
        })
    }

    /// Sustituye lo que dice una entrada (p. ej. al llegar el resultado de una herramienta) y
    /// sube su revisión (#84). `None` si ya no existe (podada).
    pub fn update_timeline(&self, id: i64, item: &TimelineItem) -> Result<Option<TimelineEntry>> {
        let n = self.conn.execute(
            "UPDATE timeline SET kind = ?2, payload = ?3, rev = rev + 1 WHERE id = ?1",
            params![id, item.kind(), serde_json::to_string(item)?],
        )?;
        if n == 0 {
            return Ok(None);
        }
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline WHERE id = ?1"
        ))?;
        let mut rows = st.query_map([id], timeline_from_row)?;
        rows.next().transpose()?.transpose()
    }

    /// Entrada por id para las acciones locales sobre la línea de tiempo.
    pub fn get_timeline_entry(&self, id: i64) -> Result<Option<TimelineEntry>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline WHERE id = ?1"
        ))?;
        let mut rows = st.query_map([id], timeline_from_row)?;
        rows.next().transpose()?.transpose()
    }

    /// Entradas de herramienta `tool` desde `since_ts_ms`, de la más antigua a la más nueva
    /// (al arrancar, las esperas al límite de uso que quedaron a medias, #25).
    pub fn timeline_tool_since(&self, tool: &str, since_ts_ms: i64) -> Result<Vec<TimelineEntry>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline
             WHERE kind = 'tool' AND ts_ms >= ?2 AND json_extract(payload, '$.tool') = ?1
             ORDER BY id"
        ))?;
        let rows = st.query_map(params![tool, since_ts_ms], timeline_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Entradas de un turno, en orden cronológico.
    pub fn timeline_of_turn(&self, turn: MessageId) -> Result<Vec<TimelineEntry>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline WHERE turn_id = ?1 ORDER BY id"
        ))?;
        let rows = st.query_map([turn.to_string()], timeline_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Las últimas `limit` entradas de un bot anteriores a `before`, en orden cronológico, y
    /// el cursor para pedir las anteriores si las hay.
    pub fn bot_timeline(
        &self,
        bot: BotId,
        before: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<TimelineEntry>, Option<i64>)> {
        self.timeline_page("bot_id", &bot.to_string(), before, limit)
    }

    /// Como [`Store::bot_timeline`], para una tarea.
    pub fn task_timeline(
        &self,
        task: TaskId,
        before: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<TimelineEntry>, Option<i64>)> {
        self.timeline_page("task_id", &task.to_string(), before, limit)
    }

    fn timeline_page(
        &self,
        column: &str,
        value: &str,
        before: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<TimelineEntry>, Option<i64>)> {
        // `column` es siempre una constante de este módulo, nunca algo del cliente.
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline
             WHERE {column} = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3"
        ))?;
        let rows = st.query_map(
            params![value, before.unwrap_or(i64::MAX), limit as i64 + 1],
            timeline_from_row,
        )?;
        let mut entries: Vec<TimelineEntry> = rows.map(|r| r?).collect::<Result<_>>()?;
        let more = entries.len() > limit;
        entries.truncate(limit);
        entries.reverse();
        let next = more.then(|| entries.first().map(|e| e.id)).flatten();
        Ok((entries, next))
    }

    /// Último turno de `bot` en `task`: la última entrada de la línea de tiempo que dejó en ella,
    /// con su turno. `None` si nunca ha trabajado en la tarea (o ya se podó).
    pub fn last_task_turn(&self, bot: BotId, task: TaskId) -> Result<Option<TimelineEntry>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline
             WHERE task_id = ?1 AND bot_id = ?2 AND turn_id IS NOT NULL AND kind != 'note'
             ORDER BY id DESC LIMIT 1"
        ))?;
        let mut rows = st.query_map(
            params![task.to_string(), bot.to_string()],
            timeline_from_row,
        )?;
        rows.next().transpose()?.transpose()
    }

    /// Los últimos `limit` errores de la línea de tiempo de todos los bots, del más reciente al
    /// más antiguo (para `omabot bugreport`, #27). Ya se guardaron redactados.
    pub fn recent_timeline_errors(&self, limit: usize) -> Result<Vec<TimelineEntry>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TIMELINE_COLUMNS} FROM timeline
             WHERE kind = 'error' ORDER BY id DESC LIMIT ?1"
        ))?;
        let rows = st.query_map([limit as i64], timeline_from_row)?;
        rows.map(|r| r?).collect::<Result<_>>()
    }

    /// Retención: borra las entradas anteriores a `before_ts_ms` y, si aun así quedan más de
    /// `max_rows`, las más antiguas. Devuelve cuántas ha borrado.
    pub fn prune_timeline(&self, before_ts_ms: i64, max_rows: usize) -> Result<usize> {
        let mut n = self
            .conn
            .execute("DELETE FROM timeline WHERE ts_ms < ?1", [before_ts_ms])?;
        n += self.conn.execute(
            "DELETE FROM timeline WHERE id <= (
                 SELECT id FROM timeline ORDER BY id DESC LIMIT 1 OFFSET ?1)",
            [max_rows as i64],
        )?;
        Ok(n)
    }

    // ──────────────────── Sesiones de los motores ────────────────────

    /// Sesión del motor (p. ej. `session_id` de Claude Code) para un bot en un canal.
    pub fn engine_session(
        &self,
        bot: BotId,
        channel: ChannelId,
        engine: &str,
    ) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT session_id FROM engine_sessions
                 WHERE bot_id = ?1 AND channel_id = ?2 AND engine = ?3",
                params![bot.to_string(), channel.to_string(), engine],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Olvida las sesiones de todos los motores de `bot` en `channel` (nueva conversación,
    /// #378): el siguiente turno empieza de cero. Devuelve cuántas había.
    ///
    /// Se van también las que cada tarea tenía aparte ([`Store::task_session`]).
    pub fn clear_engine_sessions(&self, bot: BotId, channel: ChannelId) -> Result<usize> {
        let prefix = format!("{TASK_SESSION_PREFIX}{bot}:{channel}:");
        self.conn.execute(
            "DELETE FROM daemon_settings WHERE substr(key, 1, length(?1)) = ?1",
            [prefix],
        )?;
        Ok(self.conn.execute(
            "DELETE FROM engine_sessions WHERE bot_id = ?1 AND channel_id = ?2",
            params![bot.to_string(), channel.to_string()],
        )?)
    }

    /// Confirma el cambio de sesión, su aviso y el estado auxiliar en una sola transacción.
    /// Con motor indicado solo cambia esa sesión; sin motor, olvida todas las del canal.
    pub fn commit_conversation_change(
        &self,
        bot: BotId,
        message: &Message,
        session: Option<(&str, Option<&str>)>,
        setting_key: &str,
        setting: Option<&str>,
    ) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        match session {
            Some((engine, Some(id))) => {
                self.set_engine_session(bot, message.channel_id, engine, id)?
            }
            Some((engine, None)) => {
                // La que se olvida, también en el hueco de su tarea; las de otras siguen.
                if let Some(id) = self.engine_session(bot, message.channel_id, engine)? {
                    tx.execute(
                        "DELETE FROM daemon_settings
                         WHERE substr(key, 1, length(?1)) = ?1
                           AND substr(value, -length(?2)) = ?2",
                        params![
                            format!(
                                "{TASK_SESSION_PREFIX}{bot}:{}:{engine}:",
                                message.channel_id
                            ),
                            format!(":{id}")
                        ],
                    )?;
                }
                tx.execute(
                    "DELETE FROM engine_sessions WHERE bot_id = ?1 AND channel_id = ?2 AND engine = ?3",
                    params![bot.to_string(), message.channel_id.to_string(), engine],
                )?;
            }
            None => {
                self.clear_engine_sessions(bot, message.channel_id)?;
            }
        }
        if let Some(value) = setting {
            self.put_setting(setting_key, value)?;
        } else {
            tx.execute("DELETE FROM daemon_settings WHERE key = ?1", [setting_key])?;
        }
        Self::insert_message_in(&tx, message)?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_engine_session(
        &self,
        bot: BotId,
        channel: ChannelId,
        engine: &str,
        session_id: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO engine_sessions (bot_id, channel_id, engine, session_id, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (bot_id, channel_id, engine)
             DO UPDATE SET session_id = excluded.session_id, updated_at_ms = excluded.updated_at_ms",
            params![
                bot.to_string(),
                channel.to_string(),
                engine,
                session_id,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Sesión del motor que `bot` dejó en una tarea (o en el chat, sin tarea), con la raíz con la
    /// que se abrió: al volver a la tarea se retoma esa y no la de otra (#1643). `None` si no hay
    /// ninguna o si `scope` (tarea, carpeta y modo de escritura) ya no coincide.
    pub fn task_session(
        &self,
        bot: BotId,
        channel: ChannelId,
        engine: &str,
        task: Option<TaskId>,
        scope: &str,
    ) -> Result<Option<String>> {
        Ok(self
            .get_setting(&task_session_key(bot, channel, engine, task))?
            .and_then(|v| Some(v.strip_prefix(scope)?.strip_prefix(':')?.to_owned())))
    }

    /// Guarda la sesión de [`Store::task_session`].
    pub fn set_task_session(
        &self,
        bot: BotId,
        channel: ChannelId,
        engine: &str,
        task: Option<TaskId>,
        scope: &str,
        session_id: &str,
    ) -> Result<()> {
        self.put_setting(
            &task_session_key(bot, channel, engine, task),
            &format!("{scope}:{session_id}"),
        )
    }

    /// Olvida las sesiones de `bot` en `channel` que cita `error` porque el motor ya no las
    /// tiene. Las demás siguen. Devuelve si había alguna.
    pub fn forget_lost_session(&self, bot: BotId, channel: ChannelId, error: &str) -> Result<bool> {
        let rows = self.conn.execute(
            "DELETE FROM engine_sessions
             WHERE bot_id = ?1 AND channel_id = ?2 AND instr(?3, session_id) > 0",
            params![bot.to_string(), channel.to_string(), error],
        )?;
        let prefix = format!("{TASK_SESSION_PREFIX}{bot}:{channel}:");
        let mut st = self.conn.prepare_cached(
            "SELECT key, value FROM daemon_settings WHERE substr(key, 1, length(?1)) = ?1",
        )?;
        let saved: Vec<(String, String)> = st
            .query_map([&prefix], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        let mut forgotten = rows;
        for (key, value) in saved {
            // El valor es «tarea:escritura:huella:sesión».
            if value
                .splitn(4, ':')
                .nth(3)
                .is_some_and(|id| !id.is_empty() && error.contains(id))
            {
                forgotten += self
                    .conn
                    .execute("DELETE FROM daemon_settings WHERE key = ?1", [&key])?;
            }
        }
        Ok(forgotten > 0)
    }

    /// Olvida las sesiones de una tarea cerrada.
    pub fn forget_task_sessions(&self, task: TaskId) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM daemon_settings
             WHERE substr(key, 1, length(?1)) = ?1 AND substr(key, -length(?2)) = ?2",
            params![TASK_SESSION_PREFIX, format!(":{task}")],
        )?)
    }

    /// Olvida las sesiones de `bot` en los motores `engines` (en todos sus canales). Devuelve
    /// cuántas. Sirve cuando su CLI cambia de carpeta de configuración (#372): las sesiones
    /// viejas ya no se encuentran desde la nueva.
    pub fn clear_bot_engine_sessions(&self, bot: BotId, engines: &[&str]) -> Result<usize> {
        let mut n = 0;
        for engine in engines {
            n += self.conn.execute(
                "DELETE FROM engine_sessions WHERE bot_id = ?1 AND engine = ?2",
                params![bot.to_string(), engine],
            )?;
            self.conn.execute(
                "DELETE FROM daemon_settings
                 WHERE substr(key, 1, length(?1)) = ?1 AND instr(key, ?2) > 0",
                params![
                    format!("{TASK_SESSION_PREFIX}{bot}:"),
                    format!(":{engine}:")
                ],
            )?;
        }
        Ok(n)
    }
}

/// Ajuste con la sesión del motor de cada tarea: `…{bot}:{canal}:{motor}:{tarea o «chat»}`.
const TASK_SESSION_PREFIX: &str = "engine-task-session:";

fn task_session_key(bot: BotId, channel: ChannelId, engine: &str, task: Option<TaskId>) -> String {
    let task = task.map_or_else(|| "chat".to_owned(), |id| id.to_string());
    format!("{TASK_SESSION_PREFIX}{bot}:{channel}:{engine}:{task}")
}

fn startup_io_error(error: &std::io::Error) -> StoreError {
    let message = match error.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => {
            "No se puede escribir en el directorio de datos. Revisa sus permisos y que el disco no esté montado como solo lectura."
        }
        _ => {
            "No se pudo preparar el directorio de datos. Comprueba que la ubicación exista y que haya espacio disponible."
        }
    };
    StoreError::Startup(format!("{message} ({})", error.kind()))
}

fn startup_sqlite_error(error: &rusqlite::Error) -> StoreError {
    use rusqlite::ErrorCode;
    let message = match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
            "La base de datos está ocupada por otro proceso. Cierra la otra instancia de omaBOT y vuelve a intentarlo."
        }
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
            "La base de datos está dañada o no tiene un formato válido. Conserva una copia del archivo y restaura una copia de seguridad antes de volver a iniciar."
        }
        Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied) => {
            "No se puede modificar la base de datos. Revisa los permisos del directorio de datos y que el disco permita escritura."
        }
        _ => {
            "No se pudo abrir o preparar la base de datos SQLite. Revisa los permisos y el espacio disponible; si persiste, conserva el archivo para investigar."
        }
    };
    StoreError::Startup(message.to_owned())
}

#[cfg(test)]
mod startup_error_tests {
    use super::*;

    fn sqlite_error(code: rusqlite::ErrorCode) -> rusqlite::Error {
        let code = match code {
            rusqlite::ErrorCode::DatabaseBusy => rusqlite::ffi::SQLITE_BUSY,
            rusqlite::ErrorCode::DatabaseCorrupt => rusqlite::ffi::SQLITE_CORRUPT,
            _ => unreachable!(),
        };
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None)
    }

    #[test]
    fn startup_errors_explain_common_recovery_steps_without_paths() {
        let busy = startup_sqlite_error(&sqlite_error(rusqlite::ErrorCode::DatabaseBusy));
        assert!(busy.to_string().contains("Cierra la otra instancia"));

        let corrupt = startup_sqlite_error(&sqlite_error(rusqlite::ErrorCode::DatabaseCorrupt));
        assert!(
            corrupt
                .to_string()
                .contains("restaura una copia de seguridad")
        );

        let permission =
            startup_io_error(&std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(permission.to_string().contains("Revisa sus permisos"));
        assert!(!permission.to_string().contains("/home/"));
    }
}

/// Configuración no secreta de un motor de API.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineConfig {
    pub engine_id: String,
    pub base_url: Option<String>,
    /// Referencia de la clave en el llavero del sistema (nunca la clave).
    pub secret_ref: Option<String>,
}

/// Complemento tal como se guarda: el [`Plugin`] público más las referencias del llavero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPlugin {
    pub plugin: Plugin,
    /// Nombre del secreto (`token`) → referencia en el llavero.
    pub secret_refs: BTreeMap<String, String>,
}

impl Store {
    // ─────────────────────── Configuración de motores ───────────────────────

    pub fn engine_config(&self, engine_id: &str) -> Result<Option<EngineConfig>> {
        Ok(self
            .conn
            .query_row(
                "SELECT engine_id, base_url, secret_ref FROM engine_configs WHERE engine_id = ?1",
                [engine_id],
                engine_config_from_row,
            )
            .optional()?)
    }

    pub fn list_engine_configs(&self) -> Result<Vec<EngineConfig>> {
        let mut st = self.conn.prepare_cached(
            "SELECT engine_id, base_url, secret_ref FROM engine_configs ORDER BY engine_id",
        )?;
        let rows = st.query_map([], engine_config_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_engine_config(&self, c: &EngineConfig) -> Result<()> {
        self.conn.execute(
            "INSERT INTO engine_configs (engine_id, base_url, secret_ref, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (engine_id) DO UPDATE SET base_url = excluded.base_url,
                 secret_ref = excluded.secret_ref, updated_at_ms = excluded.updated_at_ms",
            params![c.engine_id, c.base_url, c.secret_ref, now_ms()],
        )?;
        Ok(())
    }

    // ───────────────────────────── Complementos ─────────────────────────────

    pub fn list_plugins(&self) -> Result<Vec<StoredPlugin>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {PLUGIN_COLS} FROM plugins ORDER BY created_at_ms, id"
        ))?;
        let rows = st.query_map([], plugin_from_row)?;
        rows.map(|r| r?).collect()
    }

    pub fn get_plugin(&self, id: &str) -> Result<Option<StoredPlugin>> {
        self.conn
            .query_row(
                &format!("SELECT {PLUGIN_COLS} FROM plugins WHERE id = ?1"),
                [id],
                plugin_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Inserta o actualiza (por `id`). `plugin.secrets` se ignora: manda `secret_refs`.
    pub fn upsert_plugin(&self, p: &StoredPlugin) -> Result<StoredPlugin> {
        let pl = &p.plugin;
        self.conn.execute(
            "INSERT INTO plugins (id, kind, display_name, enabled, config, secret_refs, identity,
                                  created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
             ON CONFLICT (id) DO UPDATE SET kind = excluded.kind,
                 display_name = excluded.display_name, enabled = excluded.enabled,
                 config = excluded.config, secret_refs = excluded.secret_refs,
                 identity = excluded.identity, updated_at_ms = ?9",
            params![
                pl.id,
                pl.kind.as_str(),
                pl.display_name,
                pl.enabled,
                serde_json::to_string(&pl.config)?,
                serde_json::to_string(&p.secret_refs)?,
                pl.identity,
                pl.created_at_ms,
                now_ms()
            ],
        )?;
        self.get_plugin(&pl.id)?
            .ok_or_else(|| StoreError::Corrupt(format!("complemento {} desaparecido", pl.id)))
    }

    /// Guarda un complemento y un ajuste asociado como un único cambio.
    pub fn upsert_plugin_with_setting(
        &self,
        p: &StoredPlugin,
        key: &str,
        value: &str,
    ) -> Result<StoredPlugin> {
        let tx = self.conn.unchecked_transaction()?;
        self.put_setting(key, value)?;
        let saved = self.upsert_plugin(p)?;
        tx.commit()?;
        Ok(saved)
    }

    /// Borra un complemento y lo quita de los permisos de todos los bots.
    pub fn delete_plugin(&self, id: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let n = self
            .conn
            .execute("DELETE FROM plugins WHERE id = ?1", [id])?;
        self.conn.execute(
            "UPDATE bots SET capabilities = (
                 SELECT COALESCE(json_group_array(value), '[]')
                 FROM json_each(bots.capabilities) WHERE value != ?1)
             WHERE EXISTS (SELECT 1 FROM json_each(bots.capabilities) WHERE value = ?1)",
            [plugin_capability(id)],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }
}

impl Store {
    // ───────────────────────────── Tareas ─────────────────────────────

    /// Importa acuerdos revisados y sus tareas en una sola transacción. La clave única del
    /// esquema hace idempotente una fuente/versión incluso si dos importaciones concurren.
    pub fn import_minutes_tasks(
        &self,
        source: &str,
        version: &str,
        drafts: &[MinutesTaskDraft],
    ) -> Result<MinutesImportResult> {
        self.import_minutes_tasks_with_source(source, version, "", drafts)
    }

    /// Persiste también la fuente exacta asociada a esta versión y sus citas.
    pub fn import_minutes_tasks_with_source(
        &self,
        source: &str,
        version: &str,
        source_text: &str,
        drafts: &[MinutesTaskDraft],
    ) -> Result<MinutesImportResult> {
        if source.trim().is_empty() || version.trim().is_empty() {
            return Err(StoreError::Conflict(
                "la fuente y la versión son obligatorias".into(),
            ));
        }
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let imported: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM minutes_imports WHERE source = ?1 AND version = ?2)",
            params![source, version],
            |r| r.get(0),
        )?;
        if imported {
            let tasks = linked_minutes_tasks(&tx, source, version)?;
            tx.commit()?;
            return Ok(MinutesImportResult {
                tasks,
                created: Vec::new(),
                changes: Vec::new(),
                removed_fragments: Vec::new(),
                already_imported: true,
            });
        }

        let previous_version: Option<String> = tx
            .query_row(
                "SELECT version FROM minutes_imports WHERE source = ?1 ORDER BY id DESC LIMIT 1",
                [source],
                |r| r.get(0),
            )
            .optional()?;
        let previous_version_links = previous_version
            .as_deref()
            .map(|v| minutes_link_rows(&tx, source, v))
            .transpose()?
            .unwrap_or_default();
        let historical_links = minutes_latest_links(&tx, source)?;
        let mut historical = std::collections::HashMap::new();
        let mut historical_by_excerpt =
            std::collections::HashMap::<String, Vec<MinutesTaskLink>>::new();
        for link in historical_links {
            historical.insert(link.fragment.clone(), link.clone());
            historical_by_excerpt
                .entry(normalize_minutes_excerpt(&link.excerpt))
                .or_default()
                .push(link);
        }
        let drafts = reconcile_minutes_drafts(drafts, &historical_by_excerpt);
        let mut seen = std::collections::HashSet::new();
        if drafts
            .iter()
            .any(|draft| draft.fragment.trim().is_empty() || !seen.insert(draft.fragment.clone()))
        {
            return Err(StoreError::Conflict(
                "cada acuerdo necesita un fragmento único".into(),
            ));
        }
        tx.execute(
            "INSERT INTO minutes_imports (source, version, created_at_ms, source_text) VALUES (?1, ?2, ?3, ?4)",
            params![source, version, now_ms(), source_text],
        )?;

        let mut tasks = Vec::with_capacity(drafts.len());
        let mut created = Vec::new();
        let mut changes = Vec::new();
        for draft in drafts {
            let title = draft.title.trim();
            if title.is_empty() {
                return Err(StoreError::Conflict("el acuerdo necesita título".into()));
            }
            let prior = historical.get(&draft.fragment);
            let task = if let Some(previous) = prior {
                self.get_task(previous.task_id)?.ok_or_else(|| {
                    StoreError::Corrupt("falta la tarea enlazada a un acta".into())
                })?
            } else {
                let at = now_ms();
                let task = Task {
                    id: new_id(),
                    title: title.to_owned(),
                    description: draft.description.clone(),
                    state: TaskState::Pending,
                    repo: None,
                    issue_number: None,
                    assigned_bot_id: None,
                    worktree_path: None,
                    branch: None,
                    pr_number: None,
                    head_sha: None,
                    created_by_bot_id: draft.created_by_bot_id,
                    created_at_ms: at,
                    updated_at_ms: at,
                    waiting_for_check: None,
                    note: None,
                };
                let mut values = task_params(&task)?;
                values.truncate(TASK_INSERT_COLUMNS);
                tx.execute(
                    &format!("INSERT INTO tasks ({TASK_INSERT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
                    rusqlite::params_from_iter(values),
                )?;
                created.push(task.clone());
                task
            };
            if let Some(previous) = prior
                && (previous.title != title || previous.description != draft.description)
            {
                changes.push(MinutesTaskChange {
                    fragment: draft.fragment.clone(),
                    previous_description: previous.description.clone(),
                    previous_title: Some(previous.title.clone()),
                    description: draft.description.clone(),
                    title: title.to_owned(),
                    task: task.clone(),
                });
            }
            tx.execute(
                "INSERT INTO minutes_task_links
                 (source, version, fragment, excerpt, location, task_id, title, description)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    source,
                    version,
                    draft.fragment,
                    draft.excerpt,
                    draft.location,
                    task.id.to_string(),
                    title,
                    draft.description
                ],
            )?;
            tasks.push(task);
        }
        let removed_fragments = previous_version_links
            .keys()
            .filter(|fragment| !seen.contains(*fragment))
            .cloned()
            .collect();
        tx.commit()?;
        Ok(MinutesImportResult {
            tasks,
            created,
            changes,
            removed_fragments,
            already_imported: false,
        })
    }

    /// Devuelve las citas que vincula una versión importada.
    pub fn minutes_task_links(&self, source: &str, version: &str) -> Result<Vec<MinutesTaskLink>> {
        Ok(minutes_link_rows(&self.conn, source, version)?
            .into_values()
            .collect())
    }

    /// Guarda una tarea nueva tal cual (el llamante valida los datos). La nota de progreso
    /// (#363) no se guarda al crear: llega después con [`Store::update_task`]. Así sirve
    /// también sobre esquemas anteriores a la migración 0040 (tests de migraciones).
    pub fn insert_task(&self, t: &Task) -> Result<()> {
        let mut params = task_params(t)?;
        params.truncate(TASK_INSERT_COLUMNS);
        self.conn.execute(
            &format!("INSERT INTO tasks ({TASK_INSERT_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"),
            rusqlite::params_from_iter(params),
        )?;
        Ok(())
    }

    /// Sustituye todos los campos de una tarea existente. Devuelve `false` si no existe.
    pub fn update_task(&self, t: &Task) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE tasks SET title = ?2, description = ?3, state = ?4, repo = ?5,
                              issue_number = ?6, assigned_bot_id = ?7, worktree_path = ?8,
                              branch = ?9, pr_number = ?10, head_sha = ?11,
                              created_by_bot_id = ?12, created_at_ms = ?13, updated_at_ms = ?14,
                              note = ?15
             WHERE id = ?1",
            rusqlite::params_from_iter(task_params(t)?),
        )?;
        Ok(n > 0)
    }

    /// Guarda el ajuste solo si se actualiza la tarea, en la misma transacción.
    pub fn update_task_with_setting(&self, t: &Task, key: &str, value: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let updated = self.update_task(t)?;
        if updated {
            self.put_setting(key, value)?;
        }
        tx.commit()?;
        Ok(updated)
    }

    /// Reactiva una tarea fallida y borra sus rondas de CI en la misma transacción.
    /// No pisa una edición o reactivación concurrente tras comprobar la forja.
    pub fn resume_failed_task(&self, previous: &Task, task: &Task) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if self.get_task(previous.id)?.as_ref() != Some(previous) {
            return Ok(false);
        }
        let updated = self.update_task(task)?;
        // El rojo ya avisado de la cabecera actual no gasta otra ronda tras retomar.
        let key = task.head_sha.as_ref().map(|sha| format!("ci:{sha}"));
        let already_reported = key
            .as_deref()
            .map(|k| self.has_pr_feedback(task.id, k))
            .transpose()?
            .unwrap_or(false);
        self.clear_pr_feedback(task.id, "ci")?;
        self.clear_pr_feedback(task.id, "ci_resumed")?;
        if already_reported && let Some(key) = key {
            self.note_pr_feedback(task.id, &key, "ci_resumed")?;
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn get_task(&self, id: TaskId) -> Result<Option<Task>> {
        self.conn
            .query_row(
                &format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?1"),
                [id.to_string()],
                task_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Generación persistente del incidente de fallo actual de una tarea.
    pub fn task_failure_generation(&self, id: TaskId) -> Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT generation FROM task_failure_incidents WHERE task_id = ?1",
                [id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Tareas de la más reciente a la más antigua, con filtros opcionales.
    pub fn list_tasks(&self, state: Option<TaskState>, bot: Option<BotId>) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TASK_COLS} FROM tasks
             WHERE (?1 IS NULL OR state = ?1) AND (?2 IS NULL OR assigned_bot_id = ?2)
             ORDER BY id DESC"
        ))?;
        let rows = st.query_map(
            params![state.map(TaskState::as_str), bot.map(|b| b.to_string())],
            task_from_row,
        )?;
        rows.map(|r| r?).collect()
    }

    /// Lo mismo que filtrar [`Store::list_tasks`] por `state`, sin leer las demás: las tareas
    /// cerradas no se borran nunca y son casi todas (#1650).
    pub fn tasks_in(
        &self,
        bot: Option<BotId>,
        state: impl Fn(TaskState) -> bool,
    ) -> Result<Vec<Task>> {
        self.tasks_in_or_since(bot, state, |_| false, i64::MAX)
    }

    /// Como [`Store::tasks_in`], y además las de `recent` cambiadas desde `since_ms`.
    pub fn tasks_in_or_since(
        &self,
        bot: Option<BotId>,
        state: impl Fn(TaskState) -> bool,
        recent: impl Fn(TaskState) -> bool,
        since_ms: i64,
    ) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare_cached(&tasks_sql(state, recent))?;
        let rows = st.query_map(params![bot.map(|b| b.to_string()), since_ms], task_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Tareas con ese número de PR, de la más reciente a la más antigua.
    pub fn tasks_with_pr(&self, number: u64) -> Result<Vec<Task>> {
        let Ok(number) = i64::try_from(number) else {
            return Ok(Vec::new());
        };
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {TASK_COLS} FROM tasks WHERE pr_number = ?1 ORDER BY id DESC"
        ))?;
        let rows = st.query_map([number], task_from_row)?;
        rows.map(|r| r?).collect()
    }
}

/// Los nombres salen del enum. La condición del bot, a propósito, no puede usar su índice:
/// elegirlo obligaría a leer todas las cerradas de ese bot.
fn tasks_sql(state: impl Fn(TaskState) -> bool, recent: impl Fn(TaskState) -> bool) -> String {
    format!(
        "SELECT {TASK_COLS} FROM tasks
         WHERE (state IN ({}) OR (state IN ({}) AND updated_at_ms >= ?2))
           AND (?1 IS NULL OR assigned_bot_id = ?1)
         ORDER BY id DESC",
        state_list(state),
        state_list(recent)
    )
}

fn state_list(wanted: impl Fn(TaskState) -> bool) -> String {
    let names: Vec<_> = TaskState::ALL
        .into_iter()
        .filter(|state| wanted(*state))
        .map(|state| format!("'{}'", state.as_str()))
        .collect();
    names.join(", ")
}

impl Store {
    // ─────────────────────── Avisos de la forja (#67, #52) ───────────────────────

    /// Apunta que ya se ha avisado del suceso `key` (de tipo `kind`) de la tarea. Devuelve
    /// `true` si es nuevo y `false` si ya estaba apuntado.
    pub fn note_pr_feedback(&self, task: TaskId, key: &str, kind: &str) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO pr_feedback (task_id, key, kind, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![task.to_string(), key, kind, now_ms()],
        )?;
        Ok(n > 0)
    }

    /// ¿Está apuntado el suceso `key` de la tarea?
    pub fn has_pr_feedback(&self, task: TaskId, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM pr_feedback WHERE task_id = ?1 AND key = ?2",
                params![task.to_string(), key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Primera observación de un suceso de PR, incluso después de reiniciar.
    pub fn pr_feedback_since(&self, task: TaskId, key: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT created_at_ms FROM pr_feedback WHERE task_id = ?1 AND key = ?2",
                params![task.to_string(), key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Cuántos sucesos de tipo `kind` hay apuntados para la tarea.
    pub fn count_pr_feedback(&self, task: TaskId, kind: &str) -> Result<u32> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM pr_feedback WHERE task_id = ?1 AND kind = ?2",
            params![task.to_string(), kind],
            |r| r.get(0),
        )?)
    }

    /// Olvida los sucesos de tipo `kind` de la tarea (p. ej. la CI vuelve a verde: las rondas
    /// en rojo vuelven a contar desde cero). Devuelve cuántos había.
    pub fn clear_pr_feedback(&self, task: TaskId, kind: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM pr_feedback WHERE task_id = ?1 AND kind = ?2",
            params![task.to_string(), kind],
        )?)
    }
}

impl Store {
    // ───────────────────────────── Preguntas ─────────────────────────────

    /// Publica la presentación, su formulario y la marca de una sola vez, o nada.
    pub fn insert_welcome(
        &self,
        key: &str,
        message: &Message,
        question: &Question,
    ) -> Result<bool> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if self.get_setting(key)?.is_some() || self.get_bot(question.bot_id)?.is_none() {
            return Ok(false);
        }
        Self::insert_message_in(&tx, message)?;
        self.insert_question(question)?;
        self.put_setting(key, &question.id.to_string())?;
        tx.commit()?;
        Ok(true)
    }

    pub fn insert_question(&self, q: &Question) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO questions ({QUESTION_COLS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                         ?18, ?19, ?20, ?21)"
            ),
            params![
                q.id.to_string(),
                q.bot_id.to_string(),
                q.channel_id.map(|c| c.to_string()),
                q.question,
                serde_json::to_string(&q.options)?,
                q.urgency.as_str(),
                q.state.as_str(),
                q.answer,
                q.created_at_ms,
                q.answered_at_ms,
                q.expires_at_ms,
                q.on_expiry,
                q.approval.as_ref().map(|a| a.action.as_str()),
                q.approval.as_ref().map(|a| a.scope.as_str()),
                q.grantable,
                q.granted_by.map(|g| g.to_string()),
                q.audience.as_str(),
                q.secret.as_ref().map(serde_json::to_string).transpose()?,
                q.origin.map(|o| o.as_str()),
                q.explain.as_ref().map(serde_json::to_string).transpose()?,
                q.form.as_ref().map(serde_json::to_string).transpose()?
            ],
        )?;
        Ok(())
    }

    /// Solo se llama tras cargar la pregunta pendiente bajo el mismo cerrojo del store.
    pub fn update_pending_question_explain(
        &self,
        id: QuestionId,
        now: i64,
        explain: &omabot_proto::ApprovalExplain,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE questions SET explain = ?1 WHERE id = ?2 AND state = 'pending'
             AND (expires_at_ms IS NULL OR expires_at_ms > ?3)",
            params![serde_json::to_string(explain)?, id.to_string(), now],
        )? == 1)
    }

    pub fn get_question(&self, id: QuestionId) -> Result<Option<Question>> {
        self.conn
            .query_row(
                &format!("SELECT {QUESTION_COLS} FROM questions WHERE id = ?1"),
                [id.to_string()],
                question_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Aprobaciones respondidas de `bot` con la acción `action` desde `since_ms`: alcance y
    /// respuesta, de la más nueva a la más antigua (como mucho `limit`). Las cubiertas por una
    /// concesión de sesión no cuentan: no las ha decidido la persona.
    pub fn answered_approvals(
        &self,
        bot: BotId,
        action: &str,
        since_ms: i64,
        limit: usize,
    ) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT COALESCE(approval_scope, ''), COALESCE(answer, '') FROM questions \
             WHERE bot_id = ?1 AND approval_action = ?2 AND state = 'answered' \
             AND granted_by IS NULL AND created_at_ms >= ?3 \
             ORDER BY created_at_ms DESC LIMIT ?4",
        )?;
        let rows = st.query_map(
            params![bot.to_string(), action, since_ms, limit as i64],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Preguntas pendientes (o todas), de la más antigua a la más nueva.
    pub fn list_questions(&self, pending_only: bool) -> Result<Vec<Question>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {QUESTION_COLS} FROM questions WHERE ?1 = 0 OR state = 'pending' ORDER BY id"
        ))?;
        let rows = st.query_map([pending_only], question_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Guarda la respuesta si la pregunta sigue pendiente. `None` si no existe o ya estaba
    /// respondida (no se sobrescribe).
    /// Responde una pregunta con formulario (#380): la respuesta en texto y el formulario con
    /// sus valores (`form.values`). `None` si no existe o ya no estaba pendiente.
    pub fn answer_question_form(
        &self,
        id: QuestionId,
        answer: &str,
        form: &omabot_proto::QuestionForm,
    ) -> Result<Option<Question>> {
        let n = self.conn.execute(
            "UPDATE questions SET state = 'answered', answer = ?2, answered_at_ms = ?3, form = ?4
             WHERE id = ?1 AND state = 'pending'",
            params![
                id.to_string(),
                answer,
                now_ms(),
                serde_json::to_string(form)?
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_question(id)
    }

    pub fn answer_question(&self, id: QuestionId, answer: &str) -> Result<Option<Question>> {
        self.answer_question_for(id, answer, None)
    }

    /// Al responder entre bots, comprueba la audiencia también al escribir.
    pub fn answer_question_for(
        &self,
        id: QuestionId,
        answer: &str,
        audience: Option<QuestionAudience>,
    ) -> Result<Option<Question>> {
        let n = self.conn.execute(
            "UPDATE questions SET state = 'answered', answer = ?2, answered_at_ms = ?3
             WHERE id = ?1 AND state = 'pending' AND (?4 IS NULL OR audience = ?4)",
            params![
                id.to_string(),
                answer,
                now_ms(),
                audience.map(|a| a.as_str())
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_question(id)
    }

    /// Escala la misma pregunta, solo si aún no ha vencido ni se ha resuelto.
    pub fn escalate_question(
        &self,
        id: QuestionId,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<Option<Question>> {
        let n = self.conn.execute(
            "UPDATE questions SET audience = 'human', expires_at_ms = ?3, on_expiry = ?4
             WHERE id = ?1 AND state = 'pending' AND audience = 'coordinator'
               AND expires_at_ms > ?2",
            params![id.to_string(), now_ms, expires_at_ms, NO_QUESTION_ANSWER],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_question(id)
    }

    /// Retira una pregunta pendiente incluso antes del fin de su plazo.
    pub fn expire_question(&self, id: QuestionId, now_ms: i64) -> Result<Option<Question>> {
        self.expire_question_with(id, now_ms, false)
    }

    /// Caduca solo si el plazo guardado sigue vencido (puede haber cambiado al escalar).
    pub fn expire_due_question(&self, id: QuestionId, now_ms: i64) -> Result<Option<Question>> {
        self.expire_question_with(id, now_ms, true)
    }

    fn expire_question_with(
        &self,
        id: QuestionId,
        now_ms: i64,
        due_only: bool,
    ) -> Result<Option<Question>> {
        let n = self.conn.execute(
            "UPDATE questions SET state = 'expired',
                 answer = CASE WHEN audience = 'coordinator' THEN ?4
                               ELSE COALESCE(on_expiry, 'No') END,
                 answered_at_ms = ?2
             WHERE id = ?1 AND state = 'pending' AND (NOT ?3 OR expires_at_ms <= ?2)",
            params![id.to_string(), now_ms, due_only, NO_QUESTION_ANSWER],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_question(id)
    }

    /// Ids de las preguntas pendientes cuyo plazo ha vencido en `now_ms`, de la más antigua
    /// a la más nueva.
    pub fn due_questions(&self, now_ms: i64) -> Result<Vec<QuestionId>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id FROM questions
             WHERE state = 'pending' AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?1
             ORDER BY id",
        )?;
        let rows = st.query_map([now_ms], |r| r.get::<_, String>(0))?;
        rows.map(|r| parse_uuid(&r?)).collect()
    }

    /// Pone plazo (`expires_at_ms`) y respuesta segura («No») a las pendientes que no los
    /// tienen (las de antes de la caducidad). Devuelve cuántas ha cambiado.
    pub fn backfill_question_expiry(&self, expires_at_ms: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE questions SET expires_at_ms = ?1, on_expiry = COALESCE(on_expiry, 'No')
             WHERE state = 'pending' AND expires_at_ms IS NULL",
            [expires_at_ms],
        )?)
    }
}

pub struct DispatchOpening {
    pub resumed: Option<(Task, TimelineEntry)>,
    pub replaced: Option<Dispatch>,
}

impl Store {
    // ─────────────────────── Intentos de las tareas (#310) ───────────────────────

    /// Guarda el encargo y su mensaje, con la sustitución del intento previo y la
    /// vuelta a en curso en el historial cuando proceden.
    pub fn insert_dispatch_with_message(
        &self,
        dispatch: &Dispatch,
        message: &Message,
        previous: &Task,
        resume: bool,
        replacement_summary: &str,
    ) -> Result<DispatchOpening> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if self.get_task(dispatch.task_id)?.as_ref() != Some(previous) {
            return Err(StoreError::Conflict(
                "una versión más reciente de la tarea".into(),
            ));
        }
        let replaced = if dispatch.kind == DispatchKind::Work
            && let Some(old) = self.open_dispatch_of_task(dispatch.task_id)?
            && old.bot_id != dispatch.bot_id
        {
            self.settle_dispatch(
                old.id,
                DispatchState::Cancelled,
                Some(replacement_summary),
                None,
                dispatch.started_at_ms,
            )?
        } else {
            None
        };
        let resumed = if resume {
            let mut task = previous.clone();
            task.state = TaskState::InProgress;
            task.updated_at_ms = dispatch.started_at_ms;
            self.update_task(&task)?;
            let entry = self.insert_timeline(
                dispatch.started_at_ms,
                Some(dispatch.bot_id),
                Some(task.id),
                dispatch.turn_id,
                &TimelineItem::Task {
                    title: task.title.clone(),
                    state: task.state,
                    from: Some(previous.state),
                },
            )?;
            Some((task, entry))
        } else {
            None
        };
        self.insert_dispatch(dispatch)?;
        Self::insert_message_in(&tx, message)?;
        tx.commit()?;
        Ok(DispatchOpening { resumed, replaced })
    }

    /// Guarda un intento nuevo tal cual (el llamante valida y numera).
    pub fn insert_dispatch(&self, d: &Dispatch) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO dispatches ({DISPATCH_COLS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
            ),
            params![
                d.id.to_string(),
                d.task_id.to_string(),
                d.bot_id.to_string(),
                d.dispatched_by.map(|b| b.to_string()),
                d.attempt,
                d.state.as_str(),
                d.summary,
                d.next,
                d.turn_id.map(|t| t.to_string()),
                d.reminded,
                d.started_at_ms,
                d.ended_at_ms,
                d.kind.as_str(),
                d.report_schema.as_ref().map(serde_json::Value::to_string),
                d.result.as_ref().map(serde_json::Value::to_string),
                (!d.schema_errors.is_empty())
                    .then(|| serde_json::to_string(&d.schema_errors))
                    .transpose()
                    .map_err(|e| StoreError::Corrupt(format!("errores de esquema: {e}")))?
            ],
        )?;
        Ok(())
    }

    pub fn get_dispatch(&self, id: DispatchId) -> Result<Option<Dispatch>> {
        self.dispatch_where("id = ?1", &id.to_string())
    }

    /// Intento abierto (`running`) de un bot, si tiene.
    pub fn open_dispatch_of_bot(&self, bot: BotId) -> Result<Option<Dispatch>> {
        self.dispatch_where("bot_id = ?1 AND state = 'running'", &bot.to_string())
    }

    /// Intento de trabajo abierto de una tarea, si tiene (los de revisión no cuentan).
    pub fn open_dispatch_of_task(&self, task: TaskId) -> Result<Option<Dispatch>> {
        self.dispatch_where(
            "task_id = ?1 AND state = 'running' AND kind = 'work'",
            &task.to_string(),
        )
    }

    /// Todos los intentos abiertos de una tarea (de trabajo y de revisión).
    pub fn open_dispatches_of_task(&self, task: TaskId) -> Result<Vec<Dispatch>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {DISPATCH_COLS} FROM dispatches WHERE task_id = ?1 AND state = 'running'
             ORDER BY attempt"
        ))?;
        let rows = st.query_map([task.to_string()], dispatch_from_row)?;
        rows.map(|r| r?).collect()
    }

    fn dispatch_where(&self, cond: &str, arg: &str) -> Result<Option<Dispatch>> {
        self.conn
            .query_row(
                &format!("SELECT {DISPATCH_COLS} FROM dispatches WHERE {cond} LIMIT 1"),
                [arg],
                dispatch_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Todos los intentos abiertos (`running`), del más antiguo al más nuevo. Al arrancar el
    /// daemon, ninguno tiene ya un turno vivo.
    pub fn open_dispatches(&self) -> Result<Vec<Dispatch>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {DISPATCH_COLS} FROM dispatches WHERE state = 'running' ORDER BY started_at_ms"
        ))?;
        let rows = st.query_map([], dispatch_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Intentos de una tarea, del primero al último.
    pub fn list_dispatches(&self, task: TaskId) -> Result<Vec<Dispatch>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {DISPATCH_COLS} FROM dispatches WHERE task_id = ?1 ORDER BY attempt"
        ))?;
        let rows = st.query_map([task.to_string()], dispatch_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Número del siguiente intento de la tarea.
    pub fn next_attempt(&self, task: TaskId) -> Result<u32> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(attempt), 0) + 1 FROM dispatches WHERE task_id = ?1",
            [task.to_string()],
            |r| r.get(0),
        )?)
    }

    /// Cierra un intento abierto con `state` y su informe. `None` si no existe o ya estaba
    /// cerrado (gana el primer cierre).
    pub fn settle_dispatch(
        &self,
        id: DispatchId,
        state: DispatchState,
        summary: Option<&str>,
        next: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<Dispatch>> {
        let n = self.conn.execute(
            "UPDATE dispatches SET state = ?2, summary = ?3, next = ?4, ended_at_ms = ?5
             WHERE id = ?1 AND state = 'running'",
            params![id.to_string(), state.as_str(), summary, next, now_ms],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_dispatch(id)
    }

    /// Guarda el resultado estructurado del informe (#364) y los errores con los que no
    /// cumple el esquema (vacío: lo cumple), en un intento todavía abierto. `None` si no
    /// existe o ya estaba cerrado.
    pub fn set_dispatch_result(
        &self,
        id: DispatchId,
        result: Option<&serde_json::Value>,
        errors: &[String],
    ) -> Result<Option<Dispatch>> {
        let errors = if errors.is_empty() {
            None
        } else {
            Some(serde_json::to_string(errors)?)
        };
        let n = self.conn.execute(
            "UPDATE dispatches SET report_result = ?2, schema_errors = ?3
             WHERE id = ?1 AND state = 'running'",
            params![
                id.to_string(),
                result.map(serde_json::Value::to_string),
                errors
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_dispatch(id)
    }

    /// Apunta que ya se le ha recordado al trabajador que informe. `None` si no estaba
    /// abierto o ya se le había recordado.
    pub fn mark_dispatch_reminded(&self, id: DispatchId) -> Result<Option<Dispatch>> {
        let n = self.conn.execute(
            "UPDATE dispatches SET reminded = 1
             WHERE id = ?1 AND state = 'running' AND reminded = 0",
            [id.to_string()],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_dispatch(id)
    }

    /// Fallos seguidos (`failed` o `missing`) de la tarea que cuentan para el cortacircuitos,
    /// desde el último intento hacia atrás hasta el primero que no lo sea. Solo los de trabajo:
    /// una revisión que no informa no es un fallo de la tarea.
    pub fn dispatch_failures(&self, task: TaskId) -> Result<u32> {
        let mut st = self.conn.prepare_cached(
            "SELECT state, counts FROM dispatches
             WHERE task_id = ?1 AND state != 'running' AND kind = 'work'
             ORDER BY attempt DESC",
        )?;
        let rows = st.query_map([task.to_string()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
        })?;
        let mut n = 0;
        for row in rows {
            let (state, counts) = row?;
            let failure = DispatchState::parse(&state).is_some_and(DispatchState::is_failure);
            if !(failure && counts) {
                break;
            }
            n += 1;
        }
        Ok(n)
    }

    /// Los fallos anteriores de la tarea dejan de contar para el cortacircuitos (al
    /// devolverla de `failed` a `pending`). Devuelve cuántos.
    pub fn reset_dispatch_failures(&self, task: TaskId) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE dispatches SET counts = 0 WHERE task_id = ?1 AND counts = 1",
            [task.to_string()],
        )?)
    }
}

impl Store {
    // ─────────────────────── Notas del diff de las tareas (#311) ───────────────────────

    /// Guarda una nota nueva tal cual (el llamante valida). `outdated` no se guarda.
    pub fn insert_diff_note(&self, n: &DiffNote) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO diff_notes ({DIFF_NOTE_COLS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
            ),
            params![
                n.id.to_string(),
                n.task_id.to_string(),
                n.path,
                n.line,
                n.side.as_str(),
                n.body,
                n.line_text,
                n.commit_sha,
                n.diff_id,
                n.created_at_ms,
                n.sent_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn get_diff_note(&self, id: DiffNoteId) -> Result<Option<DiffNote>> {
        self.conn
            .query_row(
                &format!("SELECT {DIFF_NOTE_COLS} FROM diff_notes WHERE id = ?1"),
                [id.to_string()],
                diff_note_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Notas de una tarea, de la más antigua a la más nueva; con `pending`, solo las que no
    /// se han mandado.
    pub fn list_diff_notes(&self, task: TaskId, pending: bool) -> Result<Vec<DiffNote>> {
        let cond = if pending {
            " AND sent_at_ms IS NULL"
        } else {
            ""
        };
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {DIFF_NOTE_COLS} FROM diff_notes WHERE task_id = ?1{cond}
             ORDER BY created_at_ms, id"
        ))?;
        let rows = st.query_map([task.to_string()], diff_note_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Borra una nota. `false` si no existía.
    pub fn delete_diff_note(&self, id: DiffNoteId) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM diff_notes WHERE id = ?1", [id.to_string()])?
            > 0)
    }

    /// Marca como enviadas las notas `ids` que sigan pendientes. Devuelve cuántas.
    pub fn mark_diff_notes_sent(&self, ids: &[DiffNoteId], now_ms: i64) -> Result<usize> {
        let mut n = 0;
        for id in ids {
            n += self.conn.execute(
                "UPDATE diff_notes SET sent_at_ms = ?2 WHERE id = ?1 AND sent_at_ms IS NULL",
                params![id.to_string(), now_ms],
            )?;
        }
        Ok(n)
    }
}

impl Store {
    // ─────────────────── Solicitudes y aprobaciones de merge (#68, #53) ───────────────────

    /// Abre la solicitud de merge de la tarea para la cabecera `head_sha` e invalida las demás
    /// abiertas de esa tarea. Devuelve `true` si es nueva; si ya existía (abierta, invalidada o
    /// aprobada), no la toca y devuelve `false`.
    pub fn open_merge_request(
        &self,
        task: TaskId,
        pr_number: u64,
        head_sha: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let n = tx.execute(
            "INSERT OR IGNORE INTO merge_requests
                 (task_id, head_sha, pr_number, state, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, 'open', ?4, ?4)",
            params![task.to_string(), head_sha, pr_number as i64, now_ms],
        )?;
        if n > 0 {
            tx.execute(
                "UPDATE merge_requests SET state = 'invalidated', updated_at_ms = ?3
                 WHERE task_id = ?1 AND head_sha <> ?2 AND state = 'open'",
                params![task.to_string(), head_sha, now_ms],
            )?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// Apunta la respuesta del Coordinador (su resumen) en la solicitud.
    pub fn set_merge_request_summary(
        &self,
        task: TaskId,
        head_sha: &str,
        message: MessageId,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE merge_requests SET summary_message_id = ?3
             WHERE task_id = ?1 AND head_sha = ?2",
            params![task.to_string(), head_sha, message.to_string()],
        )? > 0)
    }

    /// Invalida las solicitudes abiertas de la tarea (salvo la de `keep`, si se da). Devuelve
    /// cuántas.
    pub fn invalidate_merge_requests(
        &self,
        task: TaskId,
        keep: Option<&str>,
        now_ms: i64,
    ) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE merge_requests SET state = 'invalidated', updated_at_ms = ?3
             WHERE task_id = ?1 AND state = 'open' AND (?2 IS NULL OR head_sha <> ?2)",
            params![task.to_string(), keep, now_ms],
        )?)
    }

    /// Marca como aprobada la solicitud de la cabecera `head_sha` (la crea si no la había: la
    /// persona puede aprobar antes de que llegue el aviso).
    pub fn approve_merge_request(
        &self,
        task: TaskId,
        pr_number: u64,
        head_sha: &str,
        now_ms: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO merge_requests
                 (task_id, head_sha, pr_number, state, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, 'approved', ?4, ?4)
             ON CONFLICT (task_id, head_sha)
             DO UPDATE SET state = 'approved', updated_at_ms = ?4",
            params![task.to_string(), head_sha, pr_number as i64, now_ms],
        )?;
        Ok(())
    }

    /// Solicitud más reciente de la tarea, la abierta antes que ninguna.
    pub fn latest_merge_request(&self, task: TaskId) -> Result<Option<MergeRequest>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {MERGE_REQUEST_COLS} FROM merge_requests WHERE task_id = ?1
                     ORDER BY state = 'open' DESC, created_at_ms DESC, rowid DESC LIMIT 1"
                ),
                [task.to_string()],
                merge_request_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Solicitud abierta de la tarea, si la hay.
    pub fn open_merge_request_of(&self, task: TaskId) -> Result<Option<MergeRequest>> {
        Ok(self
            .latest_merge_request(task)?
            .filter(|r| r.state == MergeRequestState::Open))
    }

    /// Apunta un intento de aprobación (auditoría; no se borra).
    pub fn insert_merge_approval(&self, a: &MergeApproval) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO merge_approvals ({MERGE_APPROVAL_COLS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
            ),
            params![
                a.id.to_string(),
                a.task_id.to_string(),
                a.repo,
                a.pr_number as i64,
                a.head_sha,
                a.approved_by,
                a.outcome.as_str(),
                a.detail,
                a.created_at_ms
            ],
        )?;
        Ok(())
    }

    /// Intentos de aprobación de la tarea, del más nuevo al más antiguo.
    pub fn list_merge_approvals(&self, task: TaskId) -> Result<Vec<MergeApproval>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {MERGE_APPROVAL_COLS} FROM merge_approvals WHERE task_id = ?1
             ORDER BY created_at_ms DESC, rowid DESC"
        ))?;
        let rows = st.query_map([task.to_string()], merge_approval_from_row)?;
        rows.map(|r| r?).collect()
    }
}

impl Store {
    // ─────────────────────── Propuestas para USER.md ───────────────────────

    pub fn insert_profile_proposal(&self, p: &ProfileProposal) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO profile_proposals ({PROPOSAL_COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
            ),
            params![
                p.id.to_string(),
                p.bot_id.to_string(),
                p.text,
                p.reason,
                p.state.as_str(),
                p.accepted_text,
                p.created_at_ms,
                p.decided_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn get_profile_proposal(&self, id: ProfileProposalId) -> Result<Option<ProfileProposal>> {
        self.conn
            .query_row(
                &format!("SELECT {PROPOSAL_COLS} FROM profile_proposals WHERE id = ?1"),
                [id.to_string()],
                proposal_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Propuestas pendientes (o todas), de la más antigua a la más nueva.
    pub fn list_profile_proposals(&self, pending_only: bool) -> Result<Vec<ProfileProposal>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {PROPOSAL_COLS} FROM profile_proposals \
             WHERE ?1 = 0 OR state = 'pending' ORDER BY id"
        ))?;
        let rows = st.query_map([pending_only], proposal_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Cuántas propuestas pendientes tiene un bot.
    pub fn pending_profile_proposals(&self, bot: BotId) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM profile_proposals WHERE bot_id = ?1 AND state = 'pending'",
            [bot.to_string()],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Acepta o rechaza una propuesta si sigue pendiente. `None` si no existe o ya estaba
    /// decidida (no se cambia).
    pub fn decide_profile_proposal(
        &self,
        id: ProfileProposalId,
        state: ProfileProposalState,
        accepted_text: Option<&str>,
    ) -> Result<Option<ProfileProposal>> {
        let n = self.conn.execute(
            "UPDATE profile_proposals SET state = ?2, accepted_text = ?3, decided_at_ms = ?4
             WHERE id = ?1 AND state = 'pending'",
            params![id.to_string(), state.as_str(), accepted_text, now_ms()],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_profile_proposal(id)
    }
}

/// Una versión guardada: la ficha (sin diff) y la configuración completa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBotVersion {
    pub version: BotVersion,
    pub config: BotConfig,
}

/// Una propuesta guardada: la ficha (sin diff) y la configuración de antes y la propuesta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBotProposal {
    pub proposal: BotProposal,
    pub before: BotConfig,
    pub after: BotConfig,
}

impl Store {
    // ───────────────── Versiones de configuración y propuestas (#201) ─────────────────

    /// Registra una versión nueva de la configuración de `bot` (la siguiente a la última).
    pub fn insert_bot_version(
        &self,
        bot: BotId,
        config: &BotConfig,
        source: BotVersionSource,
        proposal_id: Option<BotProposalId>,
        reverted_to: Option<u32>,
    ) -> Result<StoredBotVersion> {
        // Reserva la escritura antes de leer el número de versión. Con WAL, una
        // escritura concurrente puede invalidar la lectura y el timeout no ayuda.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let version = Self::insert_version_in(&tx, bot, config, source, proposal_id, reverted_to)?;
        tx.commit()?;
        Ok(version)
    }

    fn insert_version_in(
        tx: &rusqlite::Transaction<'_>,
        bot: BotId,
        config: &BotConfig,
        source: BotVersionSource,
        proposal_id: Option<BotProposalId>,
        reverted_to: Option<u32>,
    ) -> Result<StoredBotVersion> {
        let next: u32 = tx.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM bot_versions WHERE bot_id = ?1",
            [bot.to_string()],
            |r| r.get(0),
        )?;
        let created_at_ms = now_ms();
        tx.execute(
            "INSERT INTO bot_versions (bot_id, version, config, source, proposal_id, \
             reverted_to, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                bot.to_string(),
                next,
                serde_json::to_string(config)?,
                source.as_str(),
                proposal_id.map(|p| p.to_string()),
                reverted_to,
                created_at_ms
            ],
        )?;
        Ok(StoredBotVersion {
            version: BotVersion {
                bot_id: bot,
                version: next,
                source,
                proposal_id,
                reverted_to,
                created_at_ms,
                changes: vec![],
            },
            config: config.clone(),
        })
    }

    /// Los permisos de una edición por frase solo se hacen visibles junto con
    /// su versión y su decisión. El hub conserva los originales hasta el commit.
    pub fn accept_bot_edit(
        &self,
        id: BotProposalId,
        bot: BotId,
        expected: &Bot,
        config: &BotConfig,
    ) -> Result<Option<(StoredBotProposal, Bot)>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if self.get_bot(bot)?.as_ref() != Some(expected) {
            return Err(StoreError::Rejected(
                "La configuración del agente ha cambiado. Revisa antes de guardar.".into(),
            ));
        }
        let updated = tx.execute(
            "UPDATE bots SET engine = ?2, model = ?3, soul = NULLIF(?4, ''),
                    instructions = NULLIF(?5, ''), capabilities = ?6
             WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![
                bot.to_string(),
                config.engine,
                config.model,
                config.soul,
                config.instructions,
                serde_json::to_string(&config.capabilities)?,
            ],
        )?;
        if updated == 0 {
            return Ok(None);
        }
        if config.engine != "default" {
            self.dismiss_onboarding(bot)?;
        }
        let version =
            Self::insert_version_in(&tx, bot, config, BotVersionSource::Proposal, Some(id), None)?;
        let Some(decision) = self.decide_bot_proposal(
            id,
            BotProposalState::Accepted,
            Some(version.version.version),
        )?
        else {
            return Ok(None);
        };
        if decision.proposal.bot_id != bot || !decision.proposal.from_phrase() {
            return Ok(None);
        }
        let Some(bot) = self.get_bot(bot)? else {
            return Ok(None);
        };
        tx.commit()?;
        Ok(Some((decision, bot)))
    }

    /// Una versión concreta de un bot.
    pub fn get_bot_version(&self, bot: BotId, version: u32) -> Result<Option<StoredBotVersion>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {VERSION_COLS} FROM bot_versions WHERE bot_id = ?1 AND version = ?2"
                ),
                params![bot.to_string(), version],
                version_from_row,
            )
            .optional()?
            .transpose()
    }

    /// La última versión de un bot (`None` si aún no tiene ninguna).
    pub fn latest_bot_version(&self, bot: BotId) -> Result<Option<StoredBotVersion>> {
        Ok(self.list_bot_versions(bot, 1)?.into_iter().next())
    }

    /// Las `limit` versiones más recientes de un bot, de la más nueva a la más antigua.
    pub fn list_bot_versions(&self, bot: BotId, limit: u32) -> Result<Vec<StoredBotVersion>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {VERSION_COLS} FROM bot_versions WHERE bot_id = ?1 \
             ORDER BY version DESC LIMIT ?2"
        ))?;
        let rows = st.query_map(params![bot.to_string(), limit], version_from_row)?;
        rows.map(|r| r?).collect()
    }

    // ───────────────── Reglas de permisos (#69) ─────────────────

    /// Reglas de permisos de un bot, en orden (vacías si no tiene o no existe).
    pub fn bot_permissions(&self, bot: BotId) -> Result<Vec<PermissionRule>> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT permissions FROM bots WHERE id = ?1",
                [bot.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match json {
            Some(j) => serde_json::from_str(&j)?,
            None => vec![],
        })
    }

    /// Sustituye las reglas de permisos de un bot. `false` si el bot no existe.
    pub fn set_bot_permissions(&self, bot: BotId, rules: &[PermissionRule]) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE bots SET permissions = ?2 WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![bot.to_string(), serde_json::to_string(rules)?],
        )?;
        Ok(n > 0)
    }

    // ───────────────── Motores de respaldo (#40) ─────────────────

    /// Motores de respaldo de un bot (vacío si no tiene o no existe).
    pub fn bot_fallback(&self, bot: BotId) -> Result<FallbackConfig> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT fallback FROM bots WHERE id = ?1",
                [bot.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match json {
            Some(j) => serde_json::from_str(&j)?,
            None => FallbackConfig::default(),
        })
    }

    /// Sustituye los motores de respaldo de un bot. `false` si el bot no existe.
    pub fn set_bot_fallback(&self, bot: BotId, fallback: &FallbackConfig) -> Result<bool> {
        let n = self.conn.execute(
            "UPDATE bots SET fallback = ?2 WHERE id = ?1 AND deleted_at_ms IS NULL",
            params![bot.to_string(), serde_json::to_string(fallback)?],
        )?;
        Ok(n > 0)
    }

    pub fn insert_bot_proposal(&self, p: &StoredBotProposal) -> Result<()> {
        let q = &p.proposal;
        self.conn.execute(
            &format!(
                "INSERT INTO bot_proposals ({BOT_PROPOSAL_COLS}, origin) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                q.id.to_string(),
                q.bot_id.to_string(),
                (!q.from_phrase()).then(|| q.proposed_by.to_string()),
                q.reason,
                serde_json::to_string(&p.before)?,
                serde_json::to_string(&p.after)?,
                q.state.as_str(),
                q.base_version,
                q.applied_version,
                q.created_at_ms,
                q.decided_at_ms,
                if q.from_phrase() { "phrase" } else { "bot" }
            ],
        )?;
        Ok(())
    }

    pub fn get_bot_proposal(&self, id: BotProposalId) -> Result<Option<StoredBotProposal>> {
        self.conn
            .query_row(
                &format!("SELECT {BOT_PROPOSAL_COLS} FROM bot_proposals WHERE id = ?1"),
                [id.to_string()],
                bot_proposal_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Propuestas pendientes (o todas), de la más antigua a la más nueva; con `bot`, solo
    /// las que cambiarían ese bot.
    pub fn list_bot_proposals(
        &self,
        pending_only: bool,
        bot: Option<BotId>,
    ) -> Result<Vec<StoredBotProposal>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {BOT_PROPOSAL_COLS} FROM bot_proposals \
             WHERE (?1 = 0 OR state = 'pending') AND (?2 IS NULL OR bot_id = ?2) ORDER BY id"
        ))?;
        let rows = st.query_map(
            params![pending_only, bot.map(|b| b.to_string())],
            bot_proposal_from_row,
        )?;
        rows.map(|r| r?).collect()
    }

    /// Acepta o rechaza una propuesta si sigue pendiente. `None` si no existe o ya estaba
    /// decidida (no se cambia).
    pub fn decide_bot_proposal(
        &self,
        id: BotProposalId,
        state: BotProposalState,
        applied_version: Option<u32>,
    ) -> Result<Option<StoredBotProposal>> {
        let n = self.conn.execute(
            "UPDATE bot_proposals SET state = ?2, applied_version = ?3, decided_at_ms = ?4
             WHERE id = ?1 AND state = 'pending'",
            params![id.to_string(), state.as_str(), applied_version, now_ms()],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_bot_proposal(id)
    }
}

impl Store {
    // ───────────────────────────── Rutinas (#145) ─────────────────────────────

    /// Guarda una rutina nueva o sustituye una existente (misma `id`).
    pub fn save_routine(&self, r: &Routine) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO routines ({ROUTINE_COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
                         ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23) \
                 ON CONFLICT (id) DO UPDATE SET bot_id = ?2, name = ?3, instruction = ?4, \
                    trigger = ?5, precheck = ?6, enabled = ?7, catch_up = ?8, created_by = ?9, \
                    proposal_id = ?10, next_run_ms = ?11, last_run_ms = ?12, last_status = ?13, \
                    created_at_ms = ?14, updated_at_ms = ?15, session = ?16, until_ms = ?17, \
                    fail_streak = ?18, max_runs = ?19, engine = ?20, model = ?21, tools = ?22, \
                    approved_hash = ?23"
            ),
            params![
                r.id.to_string(),
                r.bot_id.to_string(),
                r.name,
                r.instruction,
                serde_json::to_string(&r.trigger)?,
                r.precheck.as_ref().map(serde_json::to_string).transpose()?,
                r.enabled,
                r.catch_up,
                r.created_by.map(|b| b.to_string()),
                r.proposal_id.map(|p| p.to_string()),
                r.next_run_ms,
                r.last_run_ms,
                r.last_status.map(RoutineRunStatus::as_str),
                r.created_at_ms,
                r.updated_at_ms,
                r.session.as_str(),
                r.until_ms,
                r.fail_streak,
                r.max_runs,
                r.engine,
                r.model,
                r.tools.as_ref().map(serde_json::to_string).transpose()?,
                r.approved_hash
            ],
        )?;
        Ok(())
    }

    /// Rutinas de un bot, contando las esperas (#352).
    pub fn count_routines_of(&self, bot: BotId) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM routines WHERE bot_id = ?1",
            [bot.to_string()],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(usize::MAX))
    }

    /// Ejecuciones que lanzaron (o iban a lanzar) un turno desde `since_ms`, de una rutina o
    /// de todas (#352): las saltadas no cuentan.
    pub fn count_routine_turns(&self, routine: Option<RoutineId>, since_ms: i64) -> Result<u32> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM routine_runs WHERE (?1 IS NULL OR routine_id = ?1) \
               AND started_at_ms >= ?2 AND status NOT LIKE 'skipped_%'",
            params![routine.map(|r| r.to_string()), since_ms],
            |r| r.get(0),
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Guarda la huella de la definición aprobada de una rutina (#355).
    pub fn set_routine_approved_hash(&self, id: RoutineId, hash: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE routines SET approved_hash = ?2 WHERE id = ?1",
            params![id.to_string(), hash],
        )? > 0)
    }

    /// Apunta cómo acabó una ejecución en la racha de fallos (#351): un `failed` la sube, una
    /// que termina bien la pone a cero y lo demás (saltadas, canceladas) no la toca. Devuelve
    /// la racha resultante.
    pub fn bump_routine_streak(&self, id: RoutineId, status: RoutineRunStatus) -> Result<u32> {
        let sql = match status {
            RoutineRunStatus::Failed => {
                Some("UPDATE routines SET fail_streak = fail_streak + 1 WHERE id = ?1")
            }
            s if s.succeeded() => Some("UPDATE routines SET fail_streak = 0 WHERE id = ?1"),
            _ => None,
        };
        if let Some(sql) = sql {
            self.conn.execute(sql, [id.to_string()])?;
        }
        Ok(self
            .conn
            .query_row(
                "SELECT fail_streak FROM routines WHERE id = ?1",
                [id.to_string()],
                |r| r.get::<_, u32>(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Huella y salida de la última precomprobación `on_change` que acabó bien (#349).
    pub fn routine_baseline(&self, id: RoutineId) -> Result<Option<(String, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT precheck_hash, precheck_output FROM routines WHERE id = ?1",
                [id.to_string()],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?
            .and_then(|(h, o)| h.map(|h| (h, o.unwrap_or_default()))))
    }

    /// Cambia (o, con `None`, olvida) la huella de la precomprobación `on_change` (#349).
    pub fn set_routine_baseline(
        &self,
        id: RoutineId,
        baseline: Option<(&str, &str)>,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE routines SET precheck_hash = ?2, precheck_output = ?3 WHERE id = ?1",
            params![id.to_string(), baseline.map(|b| b.0), baseline.map(|b| b.1)],
        )? > 0)
    }

    /// Último informe de una rutina (#350): hora de la ejecución y lo que respondió el bot.
    pub fn last_routine_report(&self, id: RoutineId) -> Result<Option<(i64, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT started_at_ms, report FROM routine_runs \
                 WHERE routine_id = ?1 AND report IS NOT NULL \
                 ORDER BY started_at_ms DESC, id DESC LIMIT 1",
                [id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn get_routine(&self, id: RoutineId) -> Result<Option<Routine>> {
        self.conn
            .query_row(
                &format!("SELECT {ROUTINE_COLS} FROM routines WHERE id = ?1"),
                [id.to_string()],
                routine_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Rutinas (de un bot, o todas), de la más antigua a la más nueva.
    pub fn list_routines(&self, bot: Option<BotId>) -> Result<Vec<Routine>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {ROUTINE_COLS} FROM routines WHERE (?1 IS NULL OR bot_id = ?1) \
             ORDER BY created_at_ms, id"
        ))?;
        let rows = st.query_map(params![bot.map(|b| b.to_string())], routine_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Rutinas activas que vencen a más tardar a `now_ms`, de la que antes vence a la que
    /// después.
    pub fn due_routines(&self, now_ms: i64) -> Result<Vec<Routine>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {ROUTINE_COLS} FROM routines \
             WHERE enabled = 1 AND next_run_ms IS NOT NULL AND next_run_ms <= ?1 \
             ORDER BY next_run_ms, id"
        ))?;
        let rows = st.query_map(params![now_ms], routine_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Hora del próximo vencimiento entre las rutinas activas.
    pub fn next_routine_due(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MIN(next_run_ms) FROM routines WHERE enabled = 1",
            [],
            |r| r.get(0),
        )?)
    }

    /// Cambia solo la próxima hora y si está activa (el planificador), sin pisar lo demás.
    /// La escritura solo se aplica a la versión que se leyó. `updated_at_ms`, la versión de la
    /// definición (#647), solo avanza si cambia `enabled`.
    pub fn set_routine_schedule(
        &self,
        id: RoutineId,
        expected_updated_at_ms: i64,
        next_run_ms: Option<i64>,
        enabled: bool,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE routines SET next_run_ms = ?2, enabled = ?3, \
                updated_at_ms = CASE WHEN enabled = ?3 THEN updated_at_ms \
                    ELSE MAX(updated_at_ms + 1, ?4) END \
             WHERE id = ?1 AND updated_at_ms = ?5",
            params![
                id.to_string(),
                next_run_ms,
                enabled,
                now_ms(),
                expected_updated_at_ms
            ],
        )? > 0)
    }

    /// Cambia solo la última ejecución (hora y estado), sin pisar lo demás.
    pub fn set_routine_last(
        &self,
        id: RoutineId,
        last_run_ms: i64,
        last_status: RoutineRunStatus,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE routines SET last_run_ms = ?2, last_status = ?3 WHERE id = ?1",
            params![id.to_string(), last_run_ms, last_status.as_str()],
        )? > 0)
    }

    /// Borra la rutina y su historial. `false` si no existía.
    pub fn delete_routine(&self, id: RoutineId) -> Result<bool> {
        self.conn.execute(
            "DELETE FROM routine_runs WHERE routine_id = ?1",
            [id.to_string()],
        )?;
        Ok(self
            .conn
            .execute("DELETE FROM routines WHERE id = ?1", [id.to_string()])?
            > 0)
    }

    /// Guarda una ejecución nueva o actualiza una existente (misma `id`).
    pub fn save_routine_run(&self, run: &RoutineRun) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT OR REPLACE INTO routine_runs ({RUN_COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
            ),
            params![
                run.id.to_string(),
                run.routine_id.to_string(),
                run.bot_id.to_string(),
                run.reason.as_str(),
                run.status.as_str(),
                run.event_key,
                run.turn_id.map(|t| t.to_string()),
                run.note,
                run.started_at_ms,
                run.ended_at_ms,
                run.report,
                run.engine,
                run.model
            ],
        )?;
        Ok(())
    }

    /// Últimas `limit` ejecuciones de una rutina, de la más nueva a la más antigua.
    pub fn list_routine_runs(&self, routine: RoutineId, limit: u32) -> Result<Vec<RoutineRun>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {RUN_COLS} FROM routine_runs WHERE routine_id = ?1 \
             ORDER BY started_at_ms DESC, id DESC LIMIT ?2"
        ))?;
        let rows = st.query_map(params![routine.to_string(), limit], run_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Al arrancar: las ejecuciones que seguían en marcha se dan por interrumpidas. Devuelve
    /// cuáles, ya cerradas.
    pub fn interrupt_routine_runs(&self, now_ms: i64) -> Result<Vec<RoutineRun>> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let ids: Vec<String> = {
            let mut st = tx.prepare("SELECT id FROM routine_runs WHERE status = 'running'")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        tx.execute(
            "UPDATE routine_runs SET status = 'interrupted', ended_at_ms = ?1 \
             WHERE status = 'running'",
            params![now_ms],
        )?;
        let mut out = Vec::with_capacity(ids.len());
        {
            let mut st = tx.prepare(&format!(
                "SELECT {RUN_COLS} FROM routine_runs WHERE id = ?1"
            ))?;
            for id in &ids {
                if let Some(run) = st.query_row([id], run_from_row).optional()? {
                    out.push(run?);
                }
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Apunta un suceso visto. `true` si es nuevo.
    pub fn note_routine_event(&self, key: &str, now_ms: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "INSERT OR IGNORE INTO routine_event_keys (key, seen_at_ms) VALUES (?1, ?2)",
            params![key, now_ms],
        )? > 0)
    }

    /// Olvida los sucesos vistos antes de `before_ms`. Devuelve cuántos.
    pub fn prune_routine_events(&self, before_ms: i64) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM routine_event_keys WHERE seen_at_ms < ?1",
            params![before_ms],
        )?)
    }

    pub fn insert_routine_proposal(&self, p: &RoutineProposal) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO routine_proposals ({ROUTINE_PROPOSAL_COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
            ),
            params![
                p.id.to_string(),
                p.proposed_by.to_string(),
                p.reason,
                serde_json::to_string(&p.spec)?,
                p.state.as_str(),
                p.routine_id.map(|r| r.to_string()),
                p.created_at_ms,
                p.decided_at_ms,
                p.replaces.map(|r| r.to_string()),
                p.base.as_ref().map(serde_json::to_string).transpose()?
            ],
        )?;
        Ok(())
    }

    pub fn get_routine_proposal(&self, id: RoutineProposalId) -> Result<Option<RoutineProposal>> {
        self.conn
            .query_row(
                &format!("SELECT {ROUTINE_PROPOSAL_COLS} FROM routine_proposals WHERE id = ?1"),
                [id.to_string()],
                routine_proposal_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Propuestas de rutina pendientes (o todas), de la más antigua a la más nueva.
    pub fn list_routine_proposals(&self, pending_only: bool) -> Result<Vec<RoutineProposal>> {
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT {ROUTINE_PROPOSAL_COLS} FROM routine_proposals \
             WHERE (?1 = 0 OR state = 'pending') ORDER BY created_at_ms, id"
        ))?;
        let rows = st.query_map(params![pending_only], routine_proposal_from_row)?;
        rows.map(|r| r?).collect()
    }

    /// Propuestas pendientes de un bot.
    pub fn pending_routine_proposals(&self, bot: BotId) -> Result<usize> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM routine_proposals WHERE proposed_by = ?1 AND state = 'pending'",
            [bot.to_string()],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    /// Acepta o rechaza una propuesta si sigue pendiente. `None` si no existe o ya estaba
    /// decidida.
    pub fn decide_routine_proposal(
        &self,
        id: RoutineProposalId,
        state: BotProposalState,
        routine_id: Option<RoutineId>,
    ) -> Result<Option<RoutineProposal>> {
        let n = self.conn.execute(
            "UPDATE routine_proposals SET state = ?2, routine_id = ?3, decided_at_ms = ?4
             WHERE id = ?1 AND state = 'pending'",
            params![
                id.to_string(),
                state.as_str(),
                routine_id.map(|r| r.to_string()),
                now_ms()
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_routine_proposal(id)
    }
}

impl Store {
    // ─────────────────────── Marcas de lectura (#83) ───────────────────────

    /// Marca `channel` como leído hasta `upto` o, sin él, hasta su último mensaje. La marca
    /// nunca retrocede: un `upto` anterior a la marca actual no la cambia. Devuelve los no
    /// leídos tras marcar y si la marca ha cambiado. `upto` tiene que ser un mensaje del
    /// canal (si no, [`StoreError::Conflict`]).
    pub fn mark_read(
        &self,
        channel: ChannelId,
        upto: Option<MessageId>,
        now_ms: i64,
    ) -> Result<(ChannelUnread, bool)> {
        let target: Option<String> = match upto {
            Some(id) => {
                let found: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT id FROM messages WHERE id = ?1 AND channel_id = ?2",
                        params![id.to_string(), channel.to_string()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if found.is_none() {
                    return Err(StoreError::Conflict(format!(
                        "el mensaje {id} no es de ese canal"
                    )));
                }
                found
            }
            None => self.conn.query_row(
                "SELECT MAX(id) FROM messages WHERE channel_id = ?1",
                [channel.to_string()],
                |r| r.get(0),
            )?,
        };
        let changed = match target {
            None => 0,
            Some(id) => self.conn.execute(
                "INSERT INTO read_marks (channel_id, last_read_id, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (channel_id) DO UPDATE
                 SET last_read_id = excluded.last_read_id, updated_at_ms = excluded.updated_at_ms
                 WHERE excluded.last_read_id > read_marks.last_read_id",
                params![channel.to_string(), id, now_ms],
            )?,
        };
        Ok((self.channel_unread(channel)?, changed > 0))
    }

    /// Quita a mano un elemento de la bandeja (#537). Devuelve si no estaba ya quitado. Las
    /// marcas de más de 90 días se olvidan: para entonces su clave ya no sale en la bandeja.
    pub fn dismiss_attention(&self, key: &str, now_ms: i64) -> Result<bool> {
        self.conn.execute(
            "DELETE FROM attention_dismissals WHERE dismissed_at_ms < ?1",
            [now_ms - DISMISSAL_TTL_MS],
        )?;
        let changed = self.conn.execute(
            "INSERT INTO attention_dismissals (key, dismissed_at_ms) VALUES (?1, ?2)
             ON CONFLICT (key) DO NOTHING",
            params![key, now_ms],
        )?;
        Ok(changed > 0)
    }

    /// Restaura claves descartadas, devolviendo las que sí estaban marcadas.
    pub fn restore_attention(&self, keys: &[String]) -> Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut restored = Vec::new();
        for key in keys {
            if tx.execute("DELETE FROM attention_dismissals WHERE key = ?1", [key])? > 0 {
                restored.push(key.clone());
            }
        }
        tx.commit()?;
        Ok(restored)
    }

    /// Claves de la bandeja quitadas a mano.
    pub fn attention_dismissals(&self) -> Result<std::collections::HashSet<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT key FROM attention_dismissals")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    /// No leídos de un canal: mensajes de bots y del sistema posteriores a su marca.
    pub fn channel_unread(&self, channel: ChannelId) -> Result<ChannelUnread> {
        let (last, unread): (Option<String>, i64) = self.conn.query_row(
            "SELECT r.last_read_id,
                    (SELECT COUNT(*) FROM messages m
                     WHERE m.channel_id = ?1 AND m.author_kind != 'human'
                       AND (r.last_read_id IS NULL OR m.id > r.last_read_id))
             FROM (SELECT ?1 AS channel_id) c
             LEFT JOIN read_marks r ON r.channel_id = c.channel_id",
            [channel.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(ChannelUnread {
            channel_id: channel,
            unread: u32::try_from(unread).unwrap_or(u32::MAX),
            last_read: last.as_deref().map(parse_uuid).transpose()?,
        })
    }

    /// No leídos de cada canal que se lista ([`Store::list_channels`]), en el mismo orden.
    pub fn unread_counts(&self) -> Result<Vec<ChannelUnread>> {
        let mut st = self.conn.prepare_cached(
            "SELECT c.id, r.last_read_id,
                    (SELECT COUNT(*) FROM messages m
                     WHERE m.channel_id = c.id AND m.author_kind != 'human'
                       AND (r.last_read_id IS NULL OR m.id > r.last_read_id))
             FROM channels c LEFT JOIN read_marks r ON r.channel_id = c.id
             WHERE (c.bot_id IS NULL AND c.archived_at_ms IS NULL)
                OR c.bot_id IN (
                    SELECT id FROM bots WHERE deleted_at_ms IS NULL AND NOT EXISTS (
                        SELECT 1 FROM daemon_settings WHERE key = 'initial_team.identity.' || bots.id
                    )
                )
             ORDER BY c.id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, last, unread) = row?;
            out.push(ChannelUnread {
                channel_id: parse_uuid(&id)?,
                unread: u32::try_from(unread).unwrap_or(u32::MAX),
                last_read: last.as_deref().map(parse_uuid).transpose()?,
            });
        }
        Ok(out)
    }
}

const ROUTINE_COLS: &str = "id, bot_id, name, instruction, trigger, precheck, enabled, catch_up, \
                            created_by, proposal_id, next_run_ms, last_run_ms, last_status, \
                            created_at_ms, updated_at_ms, session, until_ms, fail_streak, \
                            max_runs, engine, model, tools, approved_hash";

fn routine_from_row(r: &rusqlite::Row<'_>) -> RowResult<Routine> {
    let id: String = r.get(0)?;
    let bot_id: String = r.get(1)?;
    let name: String = r.get(2)?;
    let instruction: String = r.get(3)?;
    let trigger: String = r.get(4)?;
    let precheck: Option<String> = r.get(5)?;
    let enabled: bool = r.get(6)?;
    let catch_up: bool = r.get(7)?;
    let created_by: Option<String> = r.get(8)?;
    let proposal_id: Option<String> = r.get(9)?;
    let next_run_ms: Option<i64> = r.get(10)?;
    let last_run_ms: Option<i64> = r.get(11)?;
    let last_status: Option<String> = r.get(12)?;
    let created_at_ms: i64 = r.get(13)?;
    let updated_at_ms: i64 = r.get(14)?;
    let session: String = r.get(15)?;
    let until_ms: Option<i64> = r.get(16)?;
    let fail_streak: u32 = r.get(17)?;
    let max_runs: Option<u32> = r.get(18)?;
    let engine: Option<String> = r.get(19)?;
    let model: Option<String> = r.get(20)?;
    let tools: Option<String> = r.get(21)?;
    let approved_hash: Option<String> = r.get(22)?;
    Ok((|| {
        Ok(Routine {
            id: parse_uuid(&id)?,
            bot_id: parse_uuid(&bot_id)?,
            name,
            instruction,
            trigger: serde_json::from_str(&trigger)?,
            precheck: precheck.as_deref().map(serde_json::from_str).transpose()?,
            enabled,
            catch_up,
            created_by: created_by.as_deref().map(parse_uuid).transpose()?,
            proposal_id: proposal_id.as_deref().map(parse_uuid).transpose()?,
            next_run_ms,
            last_run_ms,
            last_status: last_status
                .as_deref()
                .map(|s| {
                    RoutineRunStatus::parse(s)
                        .ok_or_else(|| StoreError::Corrupt(format!("estado de ejecución: {s}")))
                })
                .transpose()?,
            created_at_ms,
            updated_at_ms,
            session: RoutineSession::parse(&session)
                .ok_or_else(|| StoreError::Corrupt(format!("sesión de rutina: {session}")))?,
            until_ms,
            fail_streak,
            max_runs,
            engine,
            model,
            tools: tools.as_deref().map(serde_json::from_str).transpose()?,
            approved_hash,
        })
    })())
}

const RUN_COLS: &str = "id, routine_id, bot_id, reason, status, event_key, turn_id, note, \
                        started_at_ms, ended_at_ms, report, engine, model";

fn run_from_row(r: &rusqlite::Row<'_>) -> RowResult<RoutineRun> {
    let id: String = r.get(0)?;
    let routine_id: String = r.get(1)?;
    let bot_id: String = r.get(2)?;
    let reason: String = r.get(3)?;
    let status: String = r.get(4)?;
    let event_key: Option<String> = r.get(5)?;
    let turn_id: Option<String> = r.get(6)?;
    let note: Option<String> = r.get(7)?;
    let started_at_ms: i64 = r.get(8)?;
    let ended_at_ms: Option<i64> = r.get(9)?;
    let report: Option<String> = r.get(10)?;
    let engine: Option<String> = r.get(11)?;
    let model: Option<String> = r.get(12)?;
    Ok((|| {
        Ok(RoutineRun {
            id: parse_uuid(&id)?,
            routine_id: parse_uuid(&routine_id)?,
            bot_id: parse_uuid(&bot_id)?,
            reason: RunReason::parse(&reason)
                .ok_or_else(|| StoreError::Corrupt(format!("motivo de ejecución: {reason}")))?,
            status: RoutineRunStatus::parse(&status)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de ejecución: {status}")))?,
            event_key,
            turn_id: turn_id.as_deref().map(parse_uuid).transpose()?,
            note,
            started_at_ms,
            ended_at_ms,
            report,
            engine,
            model,
        })
    })())
}

const ROUTINE_PROPOSAL_COLS: &str = "id, proposed_by, reason, spec, state, routine_id, created_at_ms, decided_at_ms, replaces, \
     base_spec";

fn routine_proposal_from_row(r: &rusqlite::Row<'_>) -> RowResult<RoutineProposal> {
    let id: String = r.get(0)?;
    let proposed_by: String = r.get(1)?;
    let reason: String = r.get(2)?;
    let spec: String = r.get(3)?;
    let state: String = r.get(4)?;
    let routine_id: Option<String> = r.get(5)?;
    let created_at_ms: i64 = r.get(6)?;
    let decided_at_ms: Option<i64> = r.get(7)?;
    let replaces: Option<String> = r.get(8)?;
    let base: Option<String> = r.get(9)?;
    Ok((|| {
        let spec: omabot_proto::RoutineSpec = serde_json::from_str(&spec)?;
        let base: Option<Box<omabot_proto::RoutineSpec>> =
            base.as_deref().map(serde_json::from_str).transpose()?;
        let changes = base
            .as_ref()
            .map(|b| omabot_proto::routine_changes(b, &spec))
            .unwrap_or_default();
        Ok(RoutineProposal {
            id: parse_uuid(&id)?,
            proposed_by: parse_uuid(&proposed_by)?,
            reason,
            spec,
            state: BotProposalState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de propuesta: {state}")))?,
            routine_id: routine_id.as_deref().map(parse_uuid).transpose()?,
            created_at_ms,
            decided_at_ms,
            replaces: replaces.as_deref().map(parse_uuid).transpose()?,
            base,
            changes,
        })
    })())
}

const VERSION_COLS: &str =
    "bot_id, version, config, source, proposal_id, reverted_to, created_at_ms";

fn version_from_row(r: &rusqlite::Row<'_>) -> RowResult<StoredBotVersion> {
    let bot_id: String = r.get(0)?;
    let version: u32 = r.get(1)?;
    let config: String = r.get(2)?;
    let source: String = r.get(3)?;
    let proposal_id: Option<String> = r.get(4)?;
    let reverted_to: Option<u32> = r.get(5)?;
    let created_at_ms: i64 = r.get(6)?;
    Ok((|| {
        Ok(StoredBotVersion {
            version: BotVersion {
                bot_id: parse_uuid(&bot_id)?,
                version,
                source: BotVersionSource::parse(&source)
                    .ok_or_else(|| StoreError::Corrupt(format!("origen de versión: {source}")))?,
                proposal_id: proposal_id.as_deref().map(parse_uuid).transpose()?,
                reverted_to,
                created_at_ms,
                changes: vec![],
            },
            config: serde_json::from_str(&config)?,
        })
    })())
}

const BOT_PROPOSAL_COLS: &str = "id, bot_id, proposed_by, reason, before, after, state, \
                                 base_version, applied_version, created_at_ms, decided_at_ms";

fn bot_proposal_from_row(r: &rusqlite::Row<'_>) -> RowResult<StoredBotProposal> {
    let id: String = r.get(0)?;
    let bot_id: String = r.get(1)?;
    let proposed_by: Option<String> = r.get(2)?;
    let reason: String = r.get(3)?;
    let before: String = r.get(4)?;
    let after: String = r.get(5)?;
    let state: String = r.get(6)?;
    let base_version: Option<u32> = r.get(7)?;
    let applied_version: Option<u32> = r.get(8)?;
    let created_at_ms: i64 = r.get(9)?;
    let decided_at_ms: Option<i64> = r.get(10)?;
    Ok((|| {
        Ok(StoredBotProposal {
            proposal: BotProposal {
                id: parse_uuid(&id)?,
                bot_id: parse_uuid(&bot_id)?,
                proposed_by: proposed_by
                    .as_deref()
                    .map(parse_uuid)
                    .transpose()?
                    .unwrap_or_default(),
                reason,
                state: BotProposalState::parse(&state)
                    .ok_or_else(|| StoreError::Corrupt(format!("estado de propuesta: {state}")))?,
                base_version,
                applied_version,
                created_at_ms,
                decided_at_ms,
                changes: vec![],
            },
            before: serde_json::from_str(&before)?,
            after: serde_json::from_str(&after)?,
        })
    })())
}

const PROPOSAL_COLS: &str =
    "id, bot_id, text, reason, state, accepted_text, created_at_ms, decided_at_ms";

fn proposal_from_row(r: &rusqlite::Row<'_>) -> RowResult<ProfileProposal> {
    let id: String = r.get(0)?;
    let bot_id: String = r.get(1)?;
    let text: String = r.get(2)?;
    let reason: String = r.get(3)?;
    let state: String = r.get(4)?;
    let accepted_text: Option<String> = r.get(5)?;
    let created_at_ms: i64 = r.get(6)?;
    let decided_at_ms: Option<i64> = r.get(7)?;
    Ok((|| {
        Ok(ProfileProposal {
            id: parse_uuid(&id)?,
            bot_id: parse_uuid(&bot_id)?,
            text,
            reason,
            state: ProfileProposalState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de propuesta: {state}")))?,
            accepted_text,
            created_at_ms,
            decided_at_ms,
        })
    })())
}

/// Resultado explícito de una pregunta entre bots que caduca sin decisión.
pub const NO_QUESTION_ANSWER: &str = "Sin respuesta";

const QUESTION_COLS: &str = "id, bot_id, channel_id, question, options, urgency, state, answer, \
                             created_at_ms, answered_at_ms, expires_at_ms, on_expiry, \
                             approval_action, approval_scope, grantable, granted_by, audience, \
                             secret, origin, explain, form";

fn question_from_row(r: &rusqlite::Row<'_>) -> RowResult<Question> {
    let id: String = r.get(0)?;
    let bot_id: String = r.get(1)?;
    let channel_id: Option<String> = r.get(2)?;
    let question: String = r.get(3)?;
    let options: String = r.get(4)?;
    let urgency: String = r.get(5)?;
    let state: String = r.get(6)?;
    let answer: Option<String> = r.get(7)?;
    let created_at_ms: i64 = r.get(8)?;
    let answered_at_ms: Option<i64> = r.get(9)?;
    let expires_at_ms: Option<i64> = r.get(10)?;
    let on_expiry: Option<String> = r.get(11)?;
    let approval_action: Option<String> = r.get(12)?;
    let approval_scope: Option<String> = r.get(13)?;
    let grantable: bool = r.get(14)?;
    let granted_by: Option<String> = r.get(15)?;
    let audience: String = r.get(16)?;
    let secret: Option<String> = r.get(17)?;
    let origin: Option<String> = r.get(18)?;
    let explain: Option<String> = r.get(19)?;
    let form: Option<String> = r.get(20)?;
    Ok((|| {
        Ok(Question {
            id: parse_uuid(&id)?,
            bot_id: parse_uuid(&bot_id)?,
            channel_id: channel_id.as_deref().map(parse_uuid).transpose()?,
            question,
            options: serde_json::from_str(&options)?,
            urgency: Urgency::parse(&urgency)
                .ok_or_else(|| StoreError::Corrupt(format!("urgencia: {urgency}")))?,
            state: QuestionState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de pregunta: {state}")))?,
            answer,
            created_at_ms,
            answered_at_ms,
            expires_at_ms,
            on_expiry,
            approval: approval_action.map(|action| Approval {
                action,
                scope: approval_scope.unwrap_or_default(),
            }),
            grantable,
            granted_by: granted_by.as_deref().map(parse_uuid).transpose()?,
            audience: QuestionAudience::parse(&audience)
                .ok_or_else(|| StoreError::Corrupt(format!("destinatario: {audience}")))?,
            secret: secret.as_deref().map(serde_json::from_str).transpose()?,
            // Un origen que este binario no conoce (de una versión más nueva) se ignora.
            origin: origin.as_deref().and_then(omabot_proto::TurnOrigin::parse),
            // Una explicación que este binario no sabe leer se ignora: la pregunta vale igual.
            explain: explain
                .as_deref()
                .and_then(|e| serde_json::from_str(e).ok()),
            // Un formulario ilegible (de una versión más nueva) se ignora: queda el texto.
            form: form.as_deref().and_then(|f| serde_json::from_str(f).ok()),
        })
    })())
}

const TASK_COLS: &str = "id, title, description, state, repo, issue_number, assigned_bot_id, \
                         worktree_path, branch, pr_number, head_sha, created_by_bot_id, \
                         created_at_ms, updated_at_ms, note";
/// Columnas de una tarea nueva: todas menos la nota (las primeras de [`task_params`]).
const TASK_INSERT_COLS: &str = "id, title, description, state, repo, issue_number, \
                                assigned_bot_id, worktree_path, branch, pr_number, head_sha, \
                                created_by_bot_id, created_at_ms, updated_at_ms";
const TASK_INSERT_COLUMNS: usize = 14;

fn linked_minutes_tasks(conn: &Connection, source: &str, version: &str) -> Result<Vec<Task>> {
    let mut statement = conn.prepare(
        "SELECT tasks.id, tasks.title, tasks.description, tasks.state, tasks.repo,
                tasks.issue_number, tasks.assigned_bot_id, tasks.worktree_path, tasks.branch,
                tasks.pr_number, tasks.head_sha, tasks.created_by_bot_id, tasks.created_at_ms,
                tasks.updated_at_ms, tasks.note
         FROM minutes_task_links AS links
         JOIN tasks ON tasks.id = links.task_id
         WHERE links.source = ?1 AND links.version = ?2 ORDER BY links.rowid",
    )?;
    let rows = statement.query_map(params![source, version], task_from_row)?;
    rows.map(|row| row?).collect()
}

type MinutesLinks = std::collections::HashMap<String, MinutesTaskLink>;

fn minutes_link_from_row(row: &rusqlite::Row<'_>) -> RowResult<MinutesTaskLink> {
    let task_id: String = row.get(3)?;
    Ok((|| {
        Ok(MinutesTaskLink {
            fragment: row.get(0)?,
            excerpt: row.get(1)?,
            location: row.get(2)?,
            task_id: parse_uuid(&task_id)?,
            title: row.get(4)?,
            description: row.get(5)?,
        })
    })())
}

fn minutes_link_rows(conn: &Connection, source: &str, version: &str) -> Result<MinutesLinks> {
    let mut statement = conn.prepare(
        "SELECT fragment, excerpt, location, task_id, title, description FROM minutes_task_links
         WHERE source = ?1 AND version = ?2",
    )?;
    let rows = statement.query_map(params![source, version], minutes_link_from_row)?;
    let mut links = std::collections::HashMap::new();
    for row in rows {
        let link = row??;
        links.insert(link.fragment.clone(), link);
    }
    Ok(links)
}

fn minutes_latest_links(conn: &Connection, source: &str) -> Result<Vec<MinutesTaskLink>> {
    let mut statement = conn.prepare(
        "SELECT links.fragment, links.excerpt, links.location, links.task_id,
                links.title, links.description
         FROM minutes_task_links AS links
         JOIN minutes_imports AS imports
           ON imports.source = links.source AND imports.version = links.version
         WHERE links.source = ?1 ORDER BY imports.id DESC, links.rowid ASC",
    )?;
    let rows = statement.query_map([source], minutes_link_from_row)?;
    let mut seen = std::collections::HashSet::new();
    let mut links = Vec::new();
    for row in rows {
        let link = row??;
        if seen.insert(link.fragment.clone()) {
            links.push(link);
        }
    }
    Ok(links)
}

fn normalize_minutes_excerpt(excerpt: &str) -> String {
    excerpt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn reconcile_minutes_drafts(
    drafts: &[MinutesTaskDraft],
    previous_by_excerpt: &std::collections::HashMap<String, Vec<MinutesTaskLink>>,
) -> Vec<MinutesTaskDraft> {
    let mut reconciled = drafts.to_vec();
    let mut groups = std::collections::HashMap::<String, Vec<usize>>::new();
    for (index, draft) in drafts.iter().enumerate() {
        groups
            .entry(normalize_minutes_excerpt(&draft.excerpt))
            .or_default()
            .push(index);
    }

    for (excerpt, current_indices) in groups {
        let Some(previous) = previous_by_excerpt.get(&excerpt) else {
            continue;
        };
        let mut used_previous = vec![false; previous.len()];
        let mut paired_current = vec![false; current_indices.len()];

        // Primero mantenemos las identidades cuyo título sigue igual.
        for (current_position, draft_index) in current_indices.iter().enumerate() {
            let title = drafts[*draft_index].title.trim();
            if let Some((previous_index, link)) = previous
                .iter()
                .enumerate()
                .find(|(index, link)| !used_previous[*index] && link.title == title)
            {
                reconciled[*draft_index].fragment = link.fragment.clone();
                used_previous[previous_index] = true;
                paired_current[current_position] = true;
            }
        }

        // Los acuerdos restantes se emparejan por orden, sin reutilizar un vínculo.
        for (current_position, draft_index) in current_indices.iter().enumerate() {
            if paired_current[current_position] {
                continue;
            }
            if let Some((previous_index, link)) = previous
                .iter()
                .enumerate()
                .find(|(index, _)| !used_previous[*index])
            {
                reconciled[*draft_index].fragment = link.fragment.clone();
                used_previous[previous_index] = true;
                paired_current[current_position] = true;
            }
        }

        // Los nuevos acuerdos conservan una clave inédita aunque su ordinal de título
        // coincida con un vínculo histórico que se acaba de reutilizar.
        let historical_fragments: std::collections::HashSet<_> =
            previous.iter().map(|link| link.fragment.as_str()).collect();
        let mut final_fragments = std::collections::HashSet::new();
        for (position, draft_index) in current_indices.iter().enumerate() {
            if paired_current[position] {
                final_fragments.insert(reconciled[*draft_index].fragment.clone());
            }
        }
        let mut next_ordinal = previous
            .iter()
            .filter_map(|link| link.fragment.rsplit(':').next()?.parse::<usize>().ok())
            .chain(current_indices.iter().filter_map(|index| {
                drafts[*index]
                    .fragment
                    .rsplit(':')
                    .next()?
                    .parse::<usize>()
                    .ok()
            }))
            .max()
            .unwrap_or(0)
            + 1;
        for (position, draft_index) in current_indices.iter().enumerate() {
            if paired_current[position] {
                continue;
            }
            let mut fragment = reconciled[*draft_index].fragment.clone();
            if historical_fragments.contains(fragment.as_str())
                || final_fragments.contains(&fragment)
            {
                loop {
                    fragment = format!("{}:{excerpt}:{next_ordinal}", excerpt.len());
                    next_ordinal += 1;
                    if !historical_fragments.contains(fragment.as_str())
                        && !final_fragments.contains(&fragment)
                    {
                        break;
                    }
                }
                reconciled[*draft_index].fragment = fragment.clone();
            }
            final_fragments.insert(fragment);
        }
    }
    reconciled
}

const DISPATCH_COLS: &str = "id, task_id, bot_id, dispatched_by, attempt, state, summary, next, \
                             turn_id, reminded, started_at_ms, ended_at_ms, kind, \
                             report_schema, report_result, schema_errors";

fn dispatch_from_row(r: &rusqlite::Row<'_>) -> RowResult<Dispatch> {
    let opt = |i: usize| -> rusqlite::Result<Option<String>> { r.get(i) };
    let (id, task, bot): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
    let (by, state, summary, next, turn) =
        (opt(3)?, r.get::<_, String>(5)?, opt(6)?, opt(7)?, opt(8)?);
    let attempt: u32 = r.get(4)?;
    let reminded: bool = r.get(9)?;
    let started_at_ms: i64 = r.get(10)?;
    let ended_at_ms: Option<i64> = r.get(11)?;
    let kind: String = r.get(12)?;
    let (schema, result, errors) = (opt(13)?, opt(14)?, opt(15)?);
    let json = |what: &str, v: Option<String>| -> Result<Option<serde_json::Value>> {
        v.as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| StoreError::Corrupt(format!("{what} del intento: {e}")))
    };
    Ok((|| {
        Ok(Dispatch {
            id: parse_uuid(&id)?,
            task_id: parse_uuid(&task)?,
            bot_id: parse_uuid(&bot)?,
            dispatched_by: by.as_deref().map(parse_uuid).transpose()?,
            attempt,
            kind: DispatchKind::parse(&kind)
                .ok_or_else(|| StoreError::Corrupt(format!("tipo de intento: {kind}")))?,
            state: DispatchState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de intento: {state}")))?,
            summary,
            next,
            turn_id: turn.as_deref().map(parse_uuid).transpose()?,
            reminded,
            started_at_ms,
            ended_at_ms,
            report_schema: json("esquema", schema)?,
            result: json("resultado", result)?,
            schema_errors: errors
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|e| StoreError::Corrupt(format!("errores de esquema: {e}")))?
                .unwrap_or_default(),
        })
    })())
}

const MERGE_REQUEST_COLS: &str =
    "task_id, pr_number, head_sha, state, summary_message_id, created_at_ms, updated_at_ms";

fn merge_request_from_row(r: &rusqlite::Row<'_>) -> RowResult<MergeRequest> {
    let task: String = r.get(0)?;
    let pr_number: i64 = r.get(1)?;
    let head_sha: String = r.get(2)?;
    let state: String = r.get(3)?;
    let summary: Option<String> = r.get(4)?;
    let (created_at_ms, updated_at_ms): (i64, i64) = (r.get(5)?, r.get(6)?);
    Ok((|| {
        Ok(MergeRequest {
            task_id: parse_uuid(&task)?,
            pr_number: pr_number as u64,
            head_sha,
            state: MergeRequestState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de solicitud: {state}")))?,
            summary_message_id: summary.as_deref().map(parse_uuid).transpose()?,
            summary: None,
            created_at_ms,
            updated_at_ms,
        })
    })())
}

const MERGE_APPROVAL_COLS: &str = "id, task_id, repo, pr_number, head_sha, approved_by, outcome, \
                                   detail, created_at_ms";

fn merge_approval_from_row(r: &rusqlite::Row<'_>) -> RowResult<MergeApproval> {
    let (id, task, repo): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
    let pr_number: i64 = r.get(3)?;
    let (head_sha, approved_by, outcome): (String, String, String) =
        (r.get(4)?, r.get(5)?, r.get(6)?);
    let detail: Option<String> = r.get(7)?;
    let created_at_ms: i64 = r.get(8)?;
    Ok((|| {
        Ok(MergeApproval {
            id: parse_uuid(&id)?,
            task_id: parse_uuid(&task)?,
            repo,
            pr_number: pr_number as u64,
            head_sha,
            approved_by,
            outcome: MergeOutcomeKind::parse(&outcome)
                .ok_or_else(|| StoreError::Corrupt(format!("resultado de merge: {outcome}")))?,
            detail,
            created_at_ms,
        })
    })())
}

const DIFF_NOTE_COLS: &str = "id, task_id, path, line, side, body, line_text, commit_sha, \
                              diff_id, created_at_ms, sent_at_ms";

fn diff_note_from_row(r: &rusqlite::Row<'_>) -> RowResult<DiffNote> {
    let (id, task, path): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
    let line: u32 = r.get(3)?;
    let side: String = r.get(4)?;
    let (body, line_text, commit_sha, diff_id): (String, String, String, String) =
        (r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?);
    let created_at_ms: i64 = r.get(9)?;
    let sent_at_ms: Option<i64> = r.get(10)?;
    Ok((|| {
        Ok(DiffNote {
            id: parse_uuid(&id)?,
            task_id: parse_uuid(&task)?,
            path,
            line,
            side: DiffSide::parse(&side)
                .ok_or_else(|| StoreError::Corrupt(format!("lado de nota: {side}")))?,
            body,
            line_text,
            commit_sha,
            diff_id,
            created_at_ms,
            sent_at_ms,
            outdated: false,
        })
    })())
}

const TIMELINE_COLUMNS: &str = "id, ts_ms, bot_id, task_id, turn_id, payload, rev";

fn timeline_from_row(r: &rusqlite::Row<'_>) -> RowResult<TimelineEntry> {
    let opt = |i: usize| -> rusqlite::Result<Option<String>> { r.get(i) };
    let (bot, task, turn) = (opt(2)?, opt(3)?, opt(4)?);
    let payload: String = r.get(5)?;
    let rev: i64 = r.get(6)?;
    Ok((|| {
        Ok(TimelineEntry {
            id: r.get(0)?,
            ts_ms: r.get(1)?,
            bot_id: bot.as_deref().map(parse_uuid).transpose()?,
            task_id: task.as_deref().map(parse_uuid).transpose()?,
            turn_id: turn.as_deref().map(parse_uuid).transpose()?,
            rev,
            item: serde_json::from_str(&payload)?,
        })
    })())
}

fn task_params(t: &Task) -> Result<Vec<Box<dyn rusqlite::ToSql>>> {
    let num = |n: Option<u64>| -> Result<Option<i64>> {
        n.map(|v| i64::try_from(v).map_err(|_| StoreError::Corrupt(format!("número enorme: {v}"))))
            .transpose()
    };
    Ok(vec![
        Box::new(t.id.to_string()),
        Box::new(t.title.clone()),
        Box::new(t.description.clone()),
        Box::new(t.state.as_str()),
        Box::new(t.repo.clone()),
        Box::new(num(t.issue_number)?),
        Box::new(t.assigned_bot_id.map(|b| b.to_string())),
        Box::new(t.worktree_path.clone()),
        Box::new(t.branch.clone()),
        Box::new(num(t.pr_number)?),
        Box::new(t.head_sha.clone()),
        Box::new(t.created_by_bot_id.map(|b| b.to_string())),
        Box::new(t.created_at_ms),
        Box::new(t.updated_at_ms),
        Box::new(
            t.note
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| StoreError::Corrupt(format!("nota de tarea: {e}")))?,
        ),
    ])
}

fn task_from_row(r: &rusqlite::Row<'_>) -> RowResult<Task> {
    let id: String = r.get(0)?;
    let title: String = r.get(1)?;
    let description: Option<String> = r.get(2)?;
    let state: String = r.get(3)?;
    let repo: Option<String> = r.get(4)?;
    let issue_number: Option<i64> = r.get(5)?;
    let assigned: Option<String> = r.get(6)?;
    let worktree_path: Option<String> = r.get(7)?;
    let branch: Option<String> = r.get(8)?;
    let pr_number: Option<i64> = r.get(9)?;
    let head_sha: Option<String> = r.get(10)?;
    let created_by: Option<String> = r.get(11)?;
    let created_at_ms: i64 = r.get(12)?;
    let updated_at_ms: i64 = r.get(13)?;
    let note: Option<String> = r.get(14)?;
    Ok((|| {
        Ok(Task {
            id: parse_uuid(&id)?,
            title,
            description,
            state: TaskState::parse(&state)
                .ok_or_else(|| StoreError::Corrupt(format!("estado de tarea: {state}")))?,
            repo,
            issue_number: issue_number.map(|n| n as u64),
            assigned_bot_id: assigned.as_deref().map(parse_uuid).transpose()?,
            worktree_path,
            branch,
            pr_number: pr_number.map(|n| n as u64),
            head_sha,
            created_by_bot_id: created_by.as_deref().map(parse_uuid).transpose()?,
            created_at_ms,
            updated_at_ms,
            waiting_for_check: None,
            note: note
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|e| StoreError::Corrupt(format!("nota de tarea: {e}")))?,
        })
    })())
}

const BOT_COLS: &str = "id, name, template, engine, mascot_seed, created_at_ms, model, soul, \
                        instructions, workdir, mascot, capabilities, channel_id, is_front, \
                        effort, personal_config";
const PLUGIN_COLS: &str =
    "id, kind, display_name, enabled, config, secret_refs, identity, created_at_ms";

fn mascot_json(m: &Option<MascotLook>) -> Result<Option<String>> {
    Ok(m.as_ref().map(serde_json::to_string).transpose()?)
}

fn engine_config_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<EngineConfig> {
    Ok(EngineConfig {
        engine_id: r.get(0)?,
        base_url: r.get(1)?,
        secret_ref: r.get(2)?,
    })
}

fn plugin_from_row(r: &rusqlite::Row<'_>) -> RowResult<StoredPlugin> {
    let id: String = r.get(0)?;
    let kind: String = r.get(1)?;
    let display_name: String = r.get(2)?;
    let enabled: bool = r.get(3)?;
    let config: String = r.get(4)?;
    let secret_refs: String = r.get(5)?;
    let identity: Option<String> = r.get(6)?;
    let created_at_ms: i64 = r.get(7)?;
    Ok((|| {
        let secret_refs: BTreeMap<String, String> = serde_json::from_str(&secret_refs)?;
        let config: PluginConfig = serde_json::from_str(&config)?;
        Ok(StoredPlugin {
            plugin: Plugin {
                kind: PluginKind::parse(&kind).ok_or_else(|| {
                    StoreError::Corrupt(format!("complemento desconocido: {kind}"))
                })?,
                id,
                display_name,
                enabled,
                config,
                secrets: secret_refs
                    .keys()
                    .filter(|k| !k.starts_with("bot_token:"))
                    .cloned()
                    .collect(),
                identity,
                created_at_ms,
            },
            secret_refs,
        })
    })())
}

/// Semilla de mascota estable derivada del id (los bits aleatorios del UUID v7).
fn mascot_seed(id: &Uuid) -> u32 {
    let b = id.as_bytes();
    u32::from_le_bytes([b[12], b[13], b[14], b[15]])
}

fn count(conn: &Connection, sql: &str) -> Result<usize> {
    Ok(conn.query_row(sql, [], |r| r.get::<_, i64>(0))? as usize)
}

fn map_unique(res: rusqlite::Result<usize>, what: impl FnOnce() -> String) -> Result<()> {
    match res {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                || e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY =>
        {
            Err(StoreError::Conflict(what()))
        }
        Err(e) => Err(e.into()),
    }
}

fn parse_uuid(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s).map_err(|_| StoreError::Corrupt(format!("uuid inválido: {s}")))
}

// Los `*_from_row` devuelven `Result<Result<T>>`: el exterior es de rusqlite, el interior
// valida nuestros datos (UUIDs, enums) sin perder el tipo de error.
type RowResult<T> = rusqlite::Result<Result<T>>;

fn bot_from_row(r: &rusqlite::Row<'_>) -> RowResult<Bot> {
    let id: String = r.get(0)?;
    let name: String = r.get(1)?;
    let template: Option<String> = r.get(2)?;
    let engine: String = r.get(3)?;
    let mascot_seed: u32 = r.get(4)?;
    let created_at_ms: i64 = r.get(5)?;
    let model: Option<String> = r.get(6)?;
    let soul: Option<String> = r.get(7)?;
    let instructions: Option<String> = r.get(8)?;
    let workdir: Option<String> = r.get(9)?;
    let mascot: Option<String> = r.get(10)?;
    let capabilities: String = r.get(11)?;
    let channel_id: Option<String> = r.get(12)?;
    let is_front: bool = r.get(13)?;
    let effort: Option<String> = r.get(14)?;
    let personal_config: bool = r.get(15)?;
    Ok((|| {
        Ok(Bot {
            id: parse_uuid(&id)?,
            name,
            template,
            is_front,
            engine,
            mascot_seed,
            created_at_ms,
            model,
            soul,
            instructions,
            workdir,
            mascot: mascot.as_deref().map(serde_json::from_str).transpose()?,
            capabilities: serde_json::from_str(&capabilities)?,
            channel_id: channel_id.as_deref().map(parse_uuid).transpose()?,
            effort,
            personal_config,
        })
    })())
}

/// Columnas de un canal, en el orden que espera [`channel_from_row`].
const CHANNEL_COLS: &str = "id, name, created_at_ms, bot_id, description, workdir, members, \
                            archived_at_ms, reply_mode, max_bot_replies";

fn channel_from_row(r: &rusqlite::Row<'_>) -> RowResult<Channel> {
    let id: String = r.get(0)?;
    let name: String = r.get(1)?;
    let created_at_ms: i64 = r.get(2)?;
    let bot_id: Option<String> = r.get(3)?;
    let description: Option<String> = r.get(4)?;
    let workdir: Option<String> = r.get(5)?;
    let members: String = r.get(6)?;
    let archived_at_ms: Option<i64> = r.get(7)?;
    let reply_mode: String = r.get(8)?;
    let max_bot_replies: Option<u32> = r.get(9)?;
    Ok((|| {
        Ok(Channel {
            id: parse_uuid(&id)?,
            name,
            created_at_ms,
            bot_id: bot_id.as_deref().map(parse_uuid).transpose()?,
            description,
            workdir,
            members: serde_json::from_str(&members)?,
            archived: archived_at_ms.is_some(),
            // Un valor desconocido (de una versión posterior) vale como el de siempre.
            reply_mode: ReplyMode::parse(&reply_mode).unwrap_or_default(),
            max_bot_replies,
        })
    })())
}

fn members_json(members: &[BotId]) -> Result<String> {
    Ok(serde_json::to_string(members)?)
}

/// Lo editable de un canal del equipo, ya validado por el daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelFields {
    pub name: String,
    pub description: Option<String>,
    pub workdir: Option<String>,
    pub members: Vec<BotId>,
    pub reply_mode: ReplyMode,
    pub max_bot_replies: Option<u32>,
}

impl ChannelFields {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            workdir: None,
            members: Vec::new(),
            reply_mode: ReplyMode::Single,
            max_bot_replies: None,
        }
    }

    /// Los campos de un canal existente, para cambiar solo una parte.
    pub fn of(ch: &Channel) -> Self {
        Self {
            name: ch.name.clone(),
            description: ch.description.clone(),
            workdir: ch.workdir.clone(),
            members: ch.members.clone(),
            reply_mode: ch.reply_mode,
            max_bot_replies: ch.max_bot_replies,
        }
    }

    fn into_channel(self) -> Channel {
        Channel {
            id: new_id(),
            name: self.name,
            created_at_ms: now_ms(),
            bot_id: None,
            description: self.description,
            workdir: self.workdir,
            members: self.members,
            archived: false,
            reply_mode: self.reply_mode,
            max_bot_replies: self.max_bot_replies,
        }
    }
}

/// Columnas de una ficha de adjunto, en el orden que espera [`attachment_from_row`].
const ATTACHMENT_COLUMNS: &str = "a.id, a.name, a.mime, a.size, a.sha256, a.kind";

fn kind_str(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "image",
        AttachmentKind::File => "file",
    }
}

/// Lee una ficha de adjunto a partir de la columna `at`.
fn attachment_from_row(r: &rusqlite::Row<'_>, at: usize) -> RowResult<Attachment> {
    let id: String = r.get(at)?;
    let name: String = r.get(at + 1)?;
    let mime: String = r.get(at + 2)?;
    let size: i64 = r.get(at + 3)?;
    let sha256: Option<String> = r.get(at + 4)?;
    let kind: String = r.get(at + 5)?;
    Ok((|| {
        let kind = match kind.as_str() {
            "image" => AttachmentKind::Image,
            "file" => AttachmentKind::File,
            other => {
                return Err(StoreError::Corrupt(format!(
                    "tipo de adjunto inválido: {other}"
                )));
            }
        };
        Ok(Attachment {
            id: parse_uuid(&id)?,
            name,
            mime,
            size: size.max(0) as u64,
            sha256,
            kind,
        })
    })())
}

/// Es un dato de apoyo: si está dañado se ignora, para no dejar ilegible el historial.
fn parse_replies_to(raw: Option<&str>) -> Option<Vec<MessageId>> {
    serde_json::from_str(raw?).ok()
}

fn find_channel_sql(reference: &str) -> String {
    let column = if Uuid::parse_str(reference).is_ok() {
        "id"
    } else {
        "name"
    };
    format!(
        "SELECT {CHANNEL_COLS} FROM channels WHERE {column} = ?1 AND NOT EXISTS (
            SELECT 1 FROM daemon_settings WHERE key = 'initial_team.identity.' || channels.bot_id
        )"
    )
}

const RECENT_MESSAGES_SQL: &str =
    "SELECT id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms, recipient_bot_id, replies_to, engine, model, notice_for
     FROM (SELECT * FROM messages WHERE channel_id = ?1 ORDER BY id DESC LIMIT ?2)
     ORDER BY id";

fn recent_attachments_params(channel: ChannelId, messages: &[Message]) -> Option<[String; 2]> {
    Some([channel.to_string(), messages.first()?.id.to_string()])
}

fn recent_attachments_sql() -> String {
    format!(
        "SELECT a.message_id, {ATTACHMENT_COLUMNS} FROM attachments a
         JOIN messages m ON m.id = a.message_id
         WHERE m.channel_id = ?1 AND m.id >= ?2
         ORDER BY a.message_id, a.position"
    )
}

const EVENTS_AFTER_SQL: &str =
    "SELECT seq, ts_ms, payload FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2";

fn message_from_row(r: &rusqlite::Row<'_>) -> RowResult<Message> {
    let id: String = r.get(0)?;
    let channel_id: String = r.get(1)?;
    let kind: String = r.get(2)?;
    let bot_id: Option<String> = r.get(3)?;
    let text: String = r.get(4)?;
    let in_reply_to: Option<String> = r.get(5)?;
    let created_at_ms: i64 = r.get(6)?;
    let recipient: Option<String> = r.get(7)?;
    let replies_to: Option<String> = r.get(8)?;
    let engine: Option<String> = r.get(9)?;
    let model: Option<String> = r.get(10)?;
    let notice_for: Option<String> = r.get(11)?;
    Ok((|| {
        let author = match (kind.as_str(), bot_id) {
            ("human", _) => Author::Human,
            ("system", _) => Author::System,
            ("bot", Some(b)) => Author::Bot {
                bot_id: parse_uuid(&b)?,
            },
            _ => return Err(StoreError::Corrupt(format!("autor inválido: {kind}"))),
        };
        Ok(Message {
            id: parse_uuid(&id)?,
            channel_id: parse_uuid(&channel_id)?,
            author,
            text,
            engine,
            model,
            notice_for: notice_for.as_deref().map(parse_uuid).transpose()?,
            client_id: None,
            recipient_bot_id: recipient.as_deref().map(parse_uuid).transpose()?,
            in_reply_to: in_reply_to.as_deref().map(parse_uuid).transpose()?,
            replies_to: parse_replies_to(replies_to.as_deref()),
            created_at_ms,
            attachments: Vec::new(),
        })
    })())
}

#[cfg(test)]
mod tests {
    #[test]
    fn review_v3_delete_waits_for_concurrent_front_change() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let first = super::Store::open(dir.path()).unwrap();
        let second = super::Store::open(dir.path()).unwrap();
        let old_front = first.create_bot("Primero", "fake").unwrap();
        let promoted = first.create_bot("Segundo", "fake").unwrap();
        first.set_front(old_front.id).unwrap();
        first
            .conn
            .execute_batch("BEGIN IMMEDIATE; UPDATE bots SET is_front = 0 WHERE is_front = 1;")
            .unwrap();
        first
            .conn
            .execute(
                "UPDATE bots SET is_front = 1 WHERE id = ?1",
                [promoted.id.to_string()],
            )
            .unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let other_barrier = barrier.clone();
        let worker = std::thread::spawn(move || {
            other_barrier.wait();
            second.delete_bot_with_successor(promoted.id, None)
        });
        barrier.wait();
        first.conn.execute_batch("COMMIT").unwrap();
        assert!(worker.join().unwrap().is_err());
        assert!(first.get_bot(promoted.id).unwrap().unwrap().is_front);
    }

    #[test]
    fn review_v3_failed_delete_rolls_back_front_transfer() {
        let store = super::Store::open_in_memory().unwrap();
        let first = store.create_bot("Primero", "fake").unwrap();
        let second = store.create_bot("Segundo", "fake").unwrap();
        store.set_front(first.id).unwrap();
        store.conn.execute_batch("CREATE TRIGGER fail_delete BEFORE UPDATE OF deleted_at_ms ON bots BEGIN SELECT RAISE(FAIL, 'fallo simulado'); END;").unwrap();
        assert!(
            store
                .delete_bot_with_successor(first.id, Some(second.id))
                .is_err()
        );
        assert!(store.get_bot(first.id).unwrap().unwrap().is_front);
        assert!(!store.get_bot(second.id).unwrap().unwrap().is_front);
    }
    #[test]
    fn review_v3_front_change_rolls_back_if_grant_fails() {
        let store = super::Store::open_in_memory().unwrap();
        let first = store.create_bot("Primero", "fake").unwrap();
        let second = store.create_bot("Segundo", "fake").unwrap();
        store.set_front(first.id).unwrap();
        store.conn.execute_batch("CREATE TRIGGER fail_grant BEFORE UPDATE OF capabilities ON bots BEGIN SELECT RAISE(FAIL, 'fallo simulado'); END;").unwrap();
        assert!(store.set_front_with_grant(second.id, true).is_err());
        assert!(store.get_bot(first.id).unwrap().unwrap().is_front);
        assert!(!store.get_bot(second.id).unwrap().unwrap().is_front);
    }

    #[test]
    fn review_v3_deletion_rechecks_front_and_transfers_atomically() {
        let store = super::Store::open_in_memory().unwrap();
        let first = store.create_bot("Primero", "fake").unwrap();
        let second = store.create_bot("Segundo", "fake").unwrap();
        store.set_front(first.id).unwrap();
        store.set_front(second.id).unwrap();
        assert!(store.delete_bot_with_successor(second.id, None).is_err());
        assert!(store.get_bot(second.id).unwrap().unwrap().is_front);
        store
            .delete_bot_with_successor(second.id, Some(first.id))
            .unwrap();
        assert!(store.get_bot(second.id).unwrap().is_none());
        assert!(store.get_bot(first.id).unwrap().unwrap().is_front);
    }
    use super::*;
    use omabot_proto::{BotState, CAP_COORDINATION};

    impl Store {
        /// Store sobre una conexión ya abierta, sin migrar (tests de migraciones).
        pub(crate) fn raw(conn: Connection) -> Self {
            Store {
                conn,
                clock_behind_ms: 0,
                new_database: false,
                index_filter: Default::default(),
            }
        }
    }

    /// Directorio temporal de test que se borra al soltarlo (#455).
    pub(super) fn tmp_dir(tag: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("omabot-store-test-{tag}-"))
            .tempdir()
            .unwrap()
    }

    #[test]
    fn a_failed_pack_import_leaves_no_ownership_rows() {
        let s = Store::open_in_memory().unwrap();
        let origin = omabot_proto::sharing::PackOrigin {
            pack: "ejemplo".into(),
            version: 1,
        };
        let bot = |name: &str| (BotSpec::new(name), Vec::new(), Vec::new());
        // El segundo bot repite nombre: falla cuando el primero ya estaba insertado.
        let clash = s.import_template(
            vec![bot("Uno"), bot("Uno")],
            Some("equipo"),
            Some(&origin),
            "huella",
        );
        assert!(clash.is_err());
        let rows = |table: &str| -> i64 {
            s.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!((rows("pack_installs"), rows("pack_items")), (0, 0));

        // Cualquier cambio de la persona cambia la huella.
        let sample = s.insert_bot_with_channel(&BotSpec::new("Muestra")).unwrap();
        let (bot_hash, channel_hash) = (pack_bot_hash(&sample.0), pack_channel_hash(&sample.1));
        let edits: [fn(&mut Bot); 8] = [
            |b| b.template = Some("otra-plantilla".into()),
            |b| b.template = Some(String::new()),
            |b| b.workdir = Some("otra-carpeta".into()),
            |b| b.personal_config = !b.personal_config,
            |b| b.is_front = !b.is_front,
            |b| b.effort = Some("alto".into()),
            |b| b.soul = Some("Otra voz".into()),
            |b| b.capabilities.push("memory".into()),
        ];
        for edit in edits {
            let mut edited = sample.0.clone();
            edit(&mut edited);
            assert_ne!(pack_bot_hash(&edited), bot_hash, "{edited:?}");
        }
        let mut edited = sample.1.clone();
        edited.description = Some("Para otra cosa".into());
        assert_ne!(pack_channel_hash(&edited), channel_hash);
        let mut archived = sample.1.clone();
        archived.archived = true;
        assert_ne!(pack_channel_hash(&archived), channel_hash);

        // Borrar el registro de la instalación no borra bots ni canales.
        let ok = s
            .import_template(vec![bot("Uno")], Some("equipo"), Some(&origin), "huella")
            .unwrap();
        assert_eq!(s.pack_items("ejemplo").unwrap().len(), 3);
        let (bots, channels) = (rows("bots"), rows("channels"));
        s.conn.execute("DELETE FROM pack_installs", []).unwrap();
        assert_eq!(rows("pack_items"), 0);
        assert_eq!((rows("bots"), rows("channels")), (bots, channels));
        assert!(s.get_bot(ok.bots[0].0.id).unwrap().is_some());
    }

    #[test]
    fn pack_removal_preview_keeps_edited_shared_and_missing_items_explained() {
        let s = Store::open_in_memory().unwrap();
        let now = now_ms();
        s.conn
            .execute(
                "INSERT INTO pack_installs (id, pack, version, content_hash, created_at_ms)
             VALUES ('one', 'uno', 1, 'x', ?1), ('two', 'dos', 1, 'x', ?1)",
                [now],
            )
            .unwrap();
        for (install, kind, reference, hash) in [
            ("one", "bot", "intacto", "a"),
            ("one", "bot", "editado", "b"),
            ("one", "bot", "compartido", "c"),
            ("one", "bot", "ausente", "d"),
            ("one", "bot", "ausente-compartido", "e"),
            ("two", "bot", "compartido", "c"),
            ("two", "bot", "ausente-compartido", "e"),
        ] {
            s.conn.execute(
                "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![install, kind, reference, hash],
            ).unwrap();
        }
        let preview = s
            .preview_pack_removal(
                "uno",
                &[
                    ("bot".into(), "intacto".into(), "a".into()),
                    ("bot".into(), "editado".into(), "changed".into()),
                    ("bot".into(), "compartido".into(), "c".into()),
                ],
            )
            .unwrap();
        let reason = |reference: &str| {
            preview
                .iter()
                .find(|p| p.item.reference == reference)
                .unwrap()
                .retention
                .clone()
        };
        assert_eq!(reason("intacto"), None);
        assert_eq!(reason("editado"), Some(PackItemRetention::Edited));
        assert_eq!(reason("compartido"), Some(PackItemRetention::Shared));
        assert_eq!(reason("ausente"), Some(PackItemRetention::Missing));
        assert_eq!(
            reason("ausente-compartido"),
            Some(PackItemRetention::Missing),
            "la ausencia se informa antes de la propiedad compartida"
        );
        assert_eq!(
            s.pack_items("uno").unwrap().len(),
            5,
            "la vista previa no borra filas"
        );
    }

    #[test]
    fn reply_targets_survive_reload_and_a_damaged_list_does_not_hide_history() {
        let s = Store::open_in_memory().unwrap();
        let channel = s.create_channel("general").unwrap();
        let (first, second) = (Uuid::now_v7(), Uuid::now_v7());
        let reply = Message {
            id: Uuid::now_v7(),
            channel_id: channel.id,
            author: Author::Human,
            text: "Respuesta".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: Some(vec![first]),
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        s.insert_message(&reply).unwrap();
        s.add_reply_target(reply.id, second).unwrap();
        s.add_reply_target(reply.id, second).unwrap();
        let saved = s.get_message(reply.id).unwrap().unwrap();
        assert_eq!(saved.replies_to, Some(vec![first, second]));

        s.conn
            .execute("UPDATE messages SET replies_to = 'dañado'", [])
            .unwrap();
        let history = s.recent_messages(channel.id, 10).unwrap();
        assert_eq!(history[0].text, "Respuesta");
        assert_eq!(history[0].replies_to, None);
    }

    #[test]
    fn pack_removal_preview_keeps_bot_conversations_with_deliveries() {
        let s = Store::open_in_memory().unwrap();
        let (bot, channel) = s
            .create_bot_with_channel(&BotSpec::new("Con historial"))
            .unwrap();
        s.conn.execute(
            "INSERT INTO pack_installs (id, pack, version, content_hash, created_at_ms) VALUES ('inst', 'ejemplo', 1, 'pack', ?1)",
            [now_ms()],
        ).unwrap();
        let hash = pack_bot_hash(&bot);
        s.conn.execute(
            "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES ('inst', 'bot', ?1, ?2)",
            rusqlite::params![bot.id.to_string(), hash],
        ).unwrap();
        s.insert_message(&Message {
            id: Uuid::now_v7(),
            channel_id: channel.id,
            author: Author::Human,
            text: "Entrega anterior".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        })
        .unwrap();

        let preview = s
            .preview_pack_removal("ejemplo", &[("bot".into(), bot.id.to_string(), hash)])
            .unwrap();
        assert_eq!(preview[0].retention, Some(PackItemRetention::HasDeliveries));
        assert!(s.get_bot(bot.id).unwrap().is_some());
        assert_eq!(s.recent_messages(channel.id, 10).unwrap().len(), 1);
    }

    #[test]
    fn pack_removal_skill_is_kept_only_for_a_surviving_bot() {
        let s = Store::open_in_memory().unwrap();
        let (package_bot, _) = s
            .create_bot_with_channel(&BotSpec::new("Bot del paquete"))
            .unwrap();
        let outside = s.create_bot("Bot ajeno", "fake").unwrap();
        s.conn
            .execute(
                "INSERT INTO pack_installs (id, pack, version, content_hash, created_at_ms) VALUES ('inst', 'ejemplo', 1, 'pack', ?1)",
                [now_ms()],
            )
            .unwrap();
        let bot_hash = pack_bot_hash(&package_bot);
        let skill_hash = pack_skill_hash("skill", "descripción", "contenido");
        for (kind, reference, hash) in [
            ("bot", package_bot.id.to_string(), bot_hash.clone()),
            ("skill", "skill".to_owned(), skill_hash.clone()),
        ] {
            s.conn
                .execute(
                    "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES ('inst', ?1, ?2, ?3)",
                    rusqlite::params![kind, reference, hash],
                )
                .unwrap();
        }
        s.conn
            .execute(
                "INSERT INTO bot_skills (bot_id, skill, position) VALUES (?1, 'skill', 0)",
                [package_bot.id.to_string()],
            )
            .unwrap();
        let current = || {
            vec![
                ("bot".into(), package_bot.id.to_string(), bot_hash.clone()),
                ("skill".into(), "skill".into(), skill_hash.clone()),
            ]
        };
        let preview = s.preview_pack_removal("ejemplo", &current()).unwrap();
        assert!(preview.iter().all(|item| item.retention.is_none()));

        s.conn
            .execute(
                "INSERT INTO bot_skills (bot_id, skill, position) VALUES (?1, 'skill', 0)",
                [outside.id.to_string()],
            )
            .unwrap();
        let preview = s.preview_pack_removal("ejemplo", &current()).unwrap();
        assert_eq!(
            preview
                .iter()
                .find(|item| item.item.kind == "skill")
                .unwrap()
                .retention,
            Some(PackItemRetention::Shared)
        );

        s.delete_bot(outside.id).unwrap();
        let preview = s.preview_pack_removal("ejemplo", &current()).unwrap();
        assert_eq!(
            preview
                .iter()
                .find(|item| item.item.kind == "skill")
                .unwrap()
                .retention,
            None,
            "un bot retirado no mantiene la skill"
        );

        let mut edited = BotSpec::new("Bot del paquete");
        edited.instructions = Some("instrucciones editadas".into());
        let package_bot = s.update_bot(package_bot.id, &edited).unwrap().unwrap();
        let preview = s
            .preview_pack_removal(
                "ejemplo",
                &[
                    (
                        "bot".into(),
                        package_bot.id.to_string(),
                        pack_bot_hash(&package_bot),
                    ),
                    ("skill".into(), "skill".into(), skill_hash),
                ],
            )
            .unwrap();
        assert_eq!(
            preview
                .iter()
                .find(|item| item.item.kind == "bot")
                .unwrap()
                .retention,
            Some(PackItemRetention::Edited)
        );
        assert_eq!(
            preview
                .iter()
                .find(|item| item.item.kind == "skill")
                .unwrap()
                .retention,
            Some(PackItemRetention::Shared),
            "un bot conservado mantiene su skill"
        );
    }

    #[test]
    fn retry_after_recorded_pack_removal_is_idempotent() {
        let s = Store::open_in_memory().unwrap();
        s.conn.execute(
            "INSERT INTO pack_installs (id, pack, version, content_hash, created_at_ms) VALUES ('inst', 'ejemplo', 1, 'pack', ?1)",
            [now_ms()],
        ).unwrap();
        s.conn.execute(
            "INSERT INTO pack_items (install_id, kind, ref, installed_hash) VALUES ('inst', 'skill', 'skill', 'hash')",
            [],
        ).unwrap();

        // Simula un segundo intento tras la caída entre la anotación y el cleanup.
        for _ in 0..2 {
            s.record_pack_removal("ejemplo", "skill", "skill", "preview")
                .unwrap();
        }

        assert_eq!(
            s.pack_removals("ejemplo").unwrap(),
            vec![("skill".into(), "skill".into(), "preview".into())]
        );
    }

    #[test]
    fn pr_feedback_is_remembered_and_counted() {
        let s = Store::open_in_memory().unwrap();
        let task = Task {
            id: Uuid::now_v7(),
            title: "t".into(),
            description: None,
            state: TaskState::PrOpen,
            repo: None,
            issue_number: None,
            assigned_bot_id: None,
            worktree_path: None,
            branch: None,
            pr_number: Some(3),
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            waiting_for_check: None,
            note: None,
        };
        s.insert_task(&task).unwrap();
        assert!(s.note_pr_feedback(task.id, "ci:a", "ci").unwrap());
        assert!(!s.note_pr_feedback(task.id, "ci:a", "ci").unwrap());
        assert!(s.note_pr_feedback(task.id, "ci:b", "ci").unwrap());
        assert!(s.note_pr_feedback(task.id, "comment:7", "review").unwrap());
        assert!(s.has_pr_feedback(task.id, "comment:7").unwrap());
        assert!(!s.has_pr_feedback(task.id, "comment:8").unwrap());
        assert_eq!(s.count_pr_feedback(task.id, "ci").unwrap(), 2);
        assert_eq!(s.clear_pr_feedback(task.id, "ci").unwrap(), 2);
        assert_eq!(s.count_pr_feedback(task.id, "ci").unwrap(), 0);
        assert_eq!(s.count_pr_feedback(task.id, "review").unwrap(), 1);
        // Otra tarea no comparte claves.
        assert!(!s.has_pr_feedback(Uuid::now_v7(), "comment:7").unwrap());
    }

    #[test]
    fn file_db_uses_wal_and_migrates() {
        let tmp = tmp_dir("wal");
        let dir = tmp.path().to_path_buf();
        {
            let s = Store::open(&dir).unwrap();
            assert_eq!(s.journal_mode().unwrap(), "wal");
            assert_eq!(s.schema_version().unwrap(), migrations::latest());
            s.create_channel("general").unwrap();
        }
        // Reabrir: no re-aplica migraciones y conserva datos.
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.count_channels().unwrap(), 1);
    }

    #[test]
    fn onboarding_only_marks_the_seed_of_a_new_installation() {
        let spec = BotSpec {
            template: Some("coordinator".into()),
            is_front: true,
            ..BotSpec::new("Coordi")
        };
        let store = Store::open_in_memory().unwrap();
        let channel = store.create_channel("general").unwrap();
        let bot = store.seed_coordinator(&spec, channel.id).unwrap();
        assert_eq!(store.onboarding_bot().unwrap(), Some(bot.id));
        say(&store, channel.id, Author::Human, "hola");
        assert_eq!(store.onboarding_bot().unwrap(), None);

        let old = Store::open_in_memory().unwrap();
        let channel = old.create_channel("general").unwrap();
        old.insert_bot(&spec, Some(channel.id)).unwrap();
        assert_eq!(old.onboarding_bot().unwrap(), None);
    }

    #[test]
    fn onboarding_persists_but_never_turns_on_for_an_upgrade() {
        let spec = BotSpec {
            template: Some("coordinator".into()),
            is_front: true,
            ..BotSpec::new("Coordi")
        };
        for skip in [true, false] {
            let tmp = tmp_dir("onboarding");
            let s = Store::open(tmp.path()).unwrap();
            let channel = s.create_channel("general").unwrap();
            let bot = s.seed_coordinator(&spec, channel.id).unwrap();
            drop(s);
            let s = Store::open(tmp.path()).unwrap();
            assert_eq!(s.onboarding_bot().unwrap(), Some(bot.id));
            if skip {
                s.dismiss_onboarding(Uuid::now_v7()).unwrap();
                assert_eq!(s.onboarding_bot().unwrap(), Some(bot.id));
                s.dismiss_onboarding(bot.id).unwrap();
            } else {
                let mut selected = spec.clone();
                selected.engine = Some("fake".into());
                s.update_bot(bot.id, &selected).unwrap();
                // Volver al motor por defecto no debe reactivar la guía.
                s.update_bot(bot.id, &spec).unwrap();
            }
            drop(s);
            let s = Store::open(tmp.path()).unwrap();
            assert_eq!(s.onboarding_bot().unwrap(), None);
            assert_eq!(s.list_bots().unwrap(), vec![bot]);
        }

        for has_coordinator in [true, false] {
            let tmp = tmp_dir("onboarding-upgrade");
            let mut conn = Connection::open(tmp.path().join(DB_FILE)).unwrap();
            search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, migrations::latest() - 1).unwrap();
            let s = Store::raw(conn);
            let channel = s.create_channel("general").unwrap();
            if has_coordinator {
                s.insert_bot(&spec, Some(channel.id)).unwrap();
            }
            drop(s);
            let s = Store::open(tmp.path()).unwrap();
            if !has_coordinator {
                s.seed_coordinator(&spec, channel.id).unwrap();
            }
            assert_eq!(s.list_bots().unwrap().len(), 1);
            assert_eq!(s.onboarding_bot().unwrap(), None);
        }
    }

    #[test]
    fn bots_roundtrip_and_conflict() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_bot("Coordi", "default").unwrap();
        let b = s.create_bot("Dev", "claude").unwrap();
        assert_eq!(a.id.get_version_num(), 7);
        assert_eq!(s.list_bots().unwrap(), vec![a.clone(), b.clone()]);
        assert_eq!(s.get_bot(b.id).unwrap(), Some(b));
        assert_eq!(s.front_bot().unwrap(), None);
        s.set_front(a.id).unwrap();
        assert_eq!(s.front_bot().unwrap().map(|f| f.id), Some(a.id));
        assert!(matches!(
            s.create_bot("Dev", "fake"),
            Err(StoreError::Conflict(_))
        ));
    }

    #[test]
    fn channels_by_name_or_id() {
        let s = Store::open_in_memory().unwrap();
        let ch = s.create_channel("general").unwrap();
        assert_eq!(s.find_channel("#general").unwrap(), Some(ch.clone()));
        assert_eq!(s.find_channel(&ch.id.to_string()).unwrap(), Some(ch));
        assert_eq!(s.find_channel("nope").unwrap(), None);
    }

    #[test]
    fn team_channels_update_and_archive() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Agenda", "fake").unwrap();
        let fields = ChannelFields {
            description: Some("Cosas de la oficina".into()),
            workdir: Some("/tmp".into()),
            members: vec![bot.id],
            ..ChannelFields::new("oficina")
        };
        let ch = s.create_team_channel(&fields).unwrap();
        assert_eq!(ch.members, vec![bot.id]);
        assert_eq!(s.find_channel("#oficina").unwrap(), Some(ch.clone()));
        assert!(matches!(
            s.create_team_channel(&ChannelFields::new("oficina")),
            Err(StoreError::Conflict(_))
        ));
        let mut f = ChannelFields::of(&ch);
        f.name = "casa".into();
        f.members.clear();
        f.workdir = None;
        let up = s.update_channel(ch.id, &f).unwrap().unwrap();
        assert_eq!(
            (up.name.as_str(), up.members.len(), up.workdir.as_deref()),
            ("casa", 0, None)
        );
        assert_eq!(up.description.as_deref(), Some("Cosas de la oficina"));
        assert_eq!(up.reply_mode, ReplyMode::Single, "por defecto, single");
        // Modo de respuesta y límite de respuestas encadenadas (#200).
        f.reply_mode = ReplyMode::Coordinator;
        f.max_bot_replies = Some(2);
        let up = s.update_channel(ch.id, &f).unwrap().unwrap();
        assert_eq!(
            (up.reply_mode, up.max_bot_replies),
            (ReplyMode::Coordinator, Some(2))
        );
        assert_eq!(s.find_channel("casa").unwrap(), Some(up));
        assert_eq!(s.count_channels().unwrap(), 1);
        let archived = s.set_channel_archived(ch.id, true).unwrap().unwrap();
        assert!(archived.archived);
        assert!(s.list_channels().unwrap().is_empty());
        assert_eq!(s.count_channels().unwrap(), 0);
        // Archivado, se sigue encontrando (su historial se puede leer) y se puede recuperar.
        assert!(s.find_channel("casa").unwrap().unwrap().archived);
        assert!(
            !s.set_channel_archived(ch.id, false)
                .unwrap()
                .unwrap()
                .archived
        );
        assert_eq!(s.list_channels().unwrap().len(), 1);
    }

    #[test]
    fn history_reads_use_indexed_ranges() {
        let s = Store::open_in_memory().unwrap();
        let ch = s.create_channel("historial").unwrap();
        let other = s.create_channel("otro").unwrap();
        let mut ids = Vec::new();
        for _ in 0..120 {
            ids.push(say(&s, ch.id, Author::Human, "mensaje"));
            let id = say(&s, other.id, Author::Human, "otro mensaje");
            s.append_event(&Event::MessageUpdated {
                message: s.get_message(id).unwrap().unwrap(),
            })
            .unwrap();
        }

        fn plan(s: &Store, sql: &str, args: impl rusqlite::Params) -> String {
            let mut st = s
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            let rows = st
                .query_map(args, |r| Ok((r.get::<_, i64>(1)?, r.get::<_, String>(3)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            // SQLite asigna padre 0 al orden exterior. Un orden dentro de
            // la subconsulta se aplicaría antes del límite de la página.
            let mut scanned_page = false;
            for (parent, step) in &rows {
                if step.starts_with("SCAN ") {
                    assert!(
                        sql == RECENT_MESSAGES_SQL && step.starts_with("SCAN (subquery"),
                        "{rows:?}"
                    );
                    scanned_page = true;
                }
                if step.contains("TEMP B-TREE") {
                    assert!(
                        *parent == 0 && (scanned_page || sql == recent_attachments_sql()),
                        "{rows:?}"
                    );
                }
            }
            rows.into_iter()
                .map(|(_, step)| step)
                .collect::<Vec<_>>()
                .join("\n")
        }

        let channel = plan(&s, &find_channel_sql("historial"), ["historial"]);
        assert!(channel.contains("SEARCH channels "), "{channel}");
        let page = s.recent_messages(ch.id, 100).unwrap();
        assert_eq!(page.len(), 100);
        let messages = plan(&s, RECENT_MESSAGES_SQL, params![ch.id.to_string(), 100]);
        assert!(
            messages.contains("SEARCH messages ") && messages.contains("channel_id=?"),
            "{messages}"
        );
        // El orden de adjuntos solo es barato si se parte del primer id de la página.
        ids.sort_unstable();
        let args = recent_attachments_params(ch.id, &page).unwrap();
        assert_eq!(args, [ch.id.to_string(), ids[20].to_string()]);
        let attachments = plan(&s, &recent_attachments_sql(), args);
        assert!(
            attachments.contains("channel_id=? AND id>?") && attachments.contains("message_id=?"),
            "{attachments}"
        );
        let page = s.events_after(60, 10).unwrap();
        assert!(page.iter().map(|row| row.seq).eq(61..=70));
        let events = plan(&s, EVENTS_AFTER_SQL, [60, 10]);
        assert!(
            events.contains("SEARCH events USING INTEGER PRIMARY KEY (rowid>?)"),
            "{events}"
        );
    }

    #[test]
    fn message_ai_identity_round_trips() {
        let s = Store::open_in_memory().unwrap();
        let channel = s.create_channel("general").unwrap();
        let bot = s.create_bot("Ejemplo", "fake").unwrap();
        let id = Uuid::now_v7();
        let message: Message = serde_json::from_value(serde_json::json!({
            "id": id, "channel_id": channel.id,
            "author": {"kind": "bot", "bot_id": bot.id},
            "text": "respuesta", "created_at_ms": 1,
            "engine": "fake", "model": "modelo-ejemplo"
        }))
        .unwrap();
        let legacy: Message = serde_json::from_value(serde_json::json!({
            "id": Uuid::now_v7(), "channel_id": channel.id,
            "author": {"kind": "human"}, "text": "antiguo", "created_at_ms": 1
        }))
        .unwrap();
        assert_eq!(
            (legacy.engine.as_deref(), legacy.model.as_deref()),
            (None, None)
        );
        let old_json = serde_json::to_value(&legacy).unwrap();
        assert!(old_json.get("engine").is_none());
        assert!(old_json.get("model").is_none());
        s.insert_message(&message).unwrap();
        let results = [
            s.get_message(id).unwrap().unwrap(),
            s.recent_messages(channel.id, 1).unwrap().remove(0),
            s.messages_through(channel.id, id, 1).unwrap().remove(0),
            s.compaction_messages(channel.id, None, None, 1)
                .unwrap()
                .remove(0),
            s.messages_around(id, 0, 1).unwrap().unwrap().1.remove(0),
        ];
        for saved in results {
            let json = serde_json::to_value(saved).unwrap();
            assert_eq!(json["engine"], "fake");
            assert_eq!(json["model"], "modelo-ejemplo");
        }
        let mut newer = message.clone();
        newer.id = Uuid::now_v7();
        newer.model = None;
        s.insert_message(&newer).unwrap();
        let around = s.messages_around(newer.id, 1, 2).unwrap().unwrap().1;
        assert_eq!(around.len(), 2);
        assert_eq!(around[0].engine.as_deref(), Some("fake"));
        assert_eq!(around[0].model.as_deref(), Some("modelo-ejemplo"));
        assert_eq!(around[1].engine.as_deref(), Some("fake"));
        assert_eq!(around[1].model, None);
    }

    #[test]
    fn message_ai_migration_preserves_old_unknown_identity() {
        let dir = tmp_dir("message-ai-migration");
        let (channel_id, id) = {
            let mut conn = Connection::open(dir.path().join(DB_FILE)).unwrap();
            search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, 63).unwrap();
            let s = Store::raw(conn);
            let channel = s.create_channel("general").unwrap();
            let id = Uuid::now_v7();
            s.conn.execute(
                "INSERT INTO messages (id, channel_id, author_kind, text, created_at_ms) VALUES (?1, ?2, 'human', 'antiguo', 1)",
                params![id.to_string(), channel.id.to_string()],
            ).unwrap();
            (channel.id, id)
        };
        let s = Store::open(dir.path()).unwrap();
        assert_eq!(
            migrations::version_with("CREATE TABLE pending_engine_return"),
            64
        );
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        let message = s.get_message(id).unwrap().unwrap();
        assert_eq!(
            (message.engine, message.model, message.notice_for),
            (None, None, None)
        );
        assert_eq!(s.recent_messages(channel_id, 1).unwrap().len(), 1);
    }

    #[test]
    fn visible_reply_return_is_atomic_and_survives_reopen() {
        let dir = tmp_dir("engine-return");
        let (bot, other_bot, channel, other_channel) = {
            let s = Store::open(dir.path()).unwrap();
            let bot = s.create_bot("Prueba", "fake").unwrap();
            let other_bot = s.create_bot("Otro", "fake").unwrap();
            let channel = s.create_channel("general").unwrap();
            let other = s.create_channel("otro").unwrap();
            (bot.id, other_bot.id, channel.id, other.id)
        };
        let message = |channel, author: Author, text: &str| Message {
            id: Uuid::now_v7(),
            channel_id: channel,
            author,
            text: text.into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 1,
            attachments: vec![],
        };
        let answer = || message(channel, Author::Bot { bot_id: bot }, "respuesta");
        {
            let s = Store::open(dir.path()).unwrap();
            let fallback = VisibleReplyRole::Fallback {
                revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                primary_engine: "principal",
                primary_model: Some("modelo"),
            };
            assert!(!s.insert_visible_reply(&answer(), fallback).unwrap());
            // Una cadena de relevos conserva un único retorno pendiente.
            let fallback = VisibleReplyRole::Fallback {
                revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                primary_engine: "principal",
                primary_model: Some("modelo"),
            };
            assert!(!s.insert_visible_reply(&answer(), fallback).unwrap());
        }
        let s = Store::open(dir.path()).unwrap();
        let other_bot_answer = message(channel, Author::Bot { bot_id: other_bot }, "otra");
        let other_bot_notice = message(channel, Author::System, "vuelta");
        assert!(
            !s.insert_visible_reply(
                &other_bot_answer,
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: Some("modelo"),
                    notice: &other_bot_notice,
                }
            )
            .unwrap()
        );
        let other_answer = message(other_channel, Author::Bot { bot_id: bot }, "otra");
        let other_notice = message(other_channel, Author::System, "vuelta");
        assert!(
            !s.insert_visible_reply(
                &other_answer,
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: Some("modelo"),
                    notice: &other_notice,
                }
            )
            .unwrap()
        );
        let reply = answer();
        let mut duplicate_notice = message(channel, Author::System, "vuelta");
        duplicate_notice.id = reply.id;
        assert!(
            s.insert_visible_reply(
                &reply,
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: Some("modelo"),
                    notice: &duplicate_notice,
                }
            )
            .is_err()
        );
        assert!(s.get_message(reply.id).unwrap().is_none());
        let notice = message(channel, Author::System, "vuelta");
        assert!(
            s.insert_visible_reply(
                &reply,
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: Some("modelo"),
                    notice: &notice,
                }
            )
            .unwrap()
        );
        assert!(s.get_message(notice.id).unwrap().is_some());
        assert_eq!(
            s.get_message(notice.id).unwrap().unwrap().notice_for,
            Some(reply.id)
        );
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: Some("modelo"),
                    notice: &notice,
                }
            )
            .unwrap()
        );

        // Cambiar la configuración y devolverla a su valor anterior también invalida el relevo.
        let old_revision = s.primary_engine_snapshot(bot).unwrap().unwrap().revision;
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Fallback {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: None,
                },
            )
            .unwrap()
        );
        s.conn
            .execute(
                "UPDATE bots SET model = 'otro' WHERE id = ?1",
                [bot.to_string()],
            )
            .unwrap();
        s.conn
            .execute(
                "UPDATE bots SET model = NULL WHERE id = ?1",
                [bot.to_string()],
            )
            .unwrap();
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &notice,
                },
            )
            .unwrap()
        );
        let current_revision = s.primary_engine_snapshot(bot).unwrap().unwrap().revision;
        assert!(current_revision > old_revision);
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Fallback {
                    revision: current_revision,
                    primary_engine: "principal",
                    primary_model: None,
                }
            )
            .unwrap()
        );
        let mut late = answer();
        late.engine = Some("respaldo".into());
        assert!(
            !s.insert_visible_reply(
                &late,
                VisibleReplyRole::Fallback {
                    revision: old_revision,
                    primary_engine: "principal",
                    primary_model: None,
                }
            )
            .unwrap()
        );
        assert_eq!(
            s.get_message(late.id).unwrap().unwrap().engine.as_deref(),
            Some("respaldo")
        );
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: old_revision,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &notice,
                }
            )
            .unwrap()
        );
        let current_notice = message(channel, Author::System, "vuelta");
        assert!(
            s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: current_revision,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &current_notice,
                }
            )
            .unwrap()
        );
        // Modelo predeterminado desconocido: importa el papel efectivo, no solo el motor.
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Fallback {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: None,
                }
            )
            .unwrap()
        );
        assert!(
            !s.insert_visible_reply(&answer(), VisibleReplyRole::Other)
                .unwrap()
        );
        let no_model_reply = answer();
        let no_model_notice = message(channel, Author::System, "vuelta al principal");
        assert!(
            s.insert_visible_reply(
                &no_model_reply,
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &no_model_notice,
                }
            )
            .unwrap()
        );
        assert_eq!(
            s.get_message(no_model_reply.id).unwrap().unwrap().model,
            None
        );

        // Al cambiar el principal se descarta el pendiente sin anunciar una vuelta.
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Fallback {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: None,
                }
            )
            .unwrap()
        );
        let changed_notice = message(channel, Author::System, "vuelta");
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: Some("nuevo"),
                    notice: &changed_notice,
                }
            )
            .unwrap()
        );
        assert!(
            !s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &changed_notice,
                }
            )
            .unwrap()
        );

        // Cambiar la conexión de API invalida la revisión, pero guardar lo mismo no la cambia.
        let before_config = s.primary_engine_snapshot(bot).unwrap().unwrap().revision;
        let config = EngineConfig {
            engine_id: "fake".into(),
            base_url: None,
            secret_ref: Some("referencia-ficticia".into()),
        };
        s.set_engine_config(&config).unwrap();
        let after_config = s.primary_engine_snapshot(bot).unwrap().unwrap().revision;
        assert!(after_config > before_config);
        s.set_engine_config(&config).unwrap();
        assert_eq!(
            s.primary_engine_snapshot(bot).unwrap().unwrap().revision,
            after_config
        );

        // Tres retornos simultáneos se consumen de forma independiente.
        let fallback = || VisibleReplyRole::Fallback {
            revision: after_config,
            primary_engine: "principal",
            primary_model: None,
        };
        let other_revision = s
            .primary_engine_snapshot(other_bot)
            .unwrap()
            .unwrap()
            .revision;
        let in_other_channel = || message(other_channel, Author::Bot { bot_id: bot }, "otra");
        let from_other_bot = || message(channel, Author::Bot { bot_id: other_bot }, "otra");
        s.insert_visible_reply(&answer(), fallback()).unwrap();
        s.insert_visible_reply(&in_other_channel(), fallback())
            .unwrap();
        s.insert_visible_reply(
            &from_other_bot(),
            VisibleReplyRole::Fallback {
                revision: other_revision,
                primary_engine: "principal",
                primary_model: None,
            },
        )
        .unwrap();
        let notice1 = message(channel, Author::System, "vuelta");
        assert!(
            s.insert_visible_reply(
                &answer(),
                VisibleReplyRole::Primary {
                    revision: after_config,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &notice1,
                }
            )
            .unwrap()
        );
        let notice2 = message(other_channel, Author::System, "vuelta");
        assert!(
            s.insert_visible_reply(
                &in_other_channel(),
                VisibleReplyRole::Primary {
                    revision: after_config,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &notice2,
                }
            )
            .unwrap()
        );
        let notice3 = message(channel, Author::System, "vuelta");
        assert!(
            s.insert_visible_reply(
                &from_other_bot(),
                VisibleReplyRole::Primary {
                    revision: other_revision,
                    primary_engine: "principal",
                    primary_model: None,
                    notice: &notice3,
                }
            )
            .unwrap()
        );
    }

    #[test]
    fn visible_reply_round_notices_commit_atomically() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Prueba", "fake").unwrap();
        let channel = s.create_channel("general").unwrap();
        let make = |author, text: &str| Message {
            id: Uuid::now_v7(),
            channel_id: channel.id,
            author,
            text: text.into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 1,
            attachments: vec![],
        };
        let mut reply = make(Author::Bot { bot_id: bot.id }, "respuesta");
        let reply_id = reply.id;
        let first = make(Author::System, "primer relevo");
        let second = make(Author::System, "segundo relevo");
        reply.id = second.id;
        assert!(
            s.insert_visible_reply_with_notices(
                &reply,
                VisibleReplyRole::Other,
                &[first.clone(), second.clone()],
            )
            .is_err()
        );
        assert!(s.get_message(first.id).unwrap().is_none());
        assert!(s.get_message(second.id).unwrap().is_none());
        reply.id = reply_id;
        assert!(
            !s.insert_visible_reply_with_notices(
                &reply,
                VisibleReplyRole::Other,
                &[first.clone(), second.clone()],
            )
            .unwrap()
        );
        assert_eq!(
            s.get_message(first.id).unwrap().unwrap().notice_for,
            Some(reply.id)
        );
        assert_eq!(
            s.get_message(second.id).unwrap().unwrap().notice_for,
            Some(reply.id)
        );
        let history = s.recent_messages(channel.id, 3).unwrap();
        assert_eq!(
            history.iter().map(|m| m.id).collect::<Vec<_>>(),
            [reply.id, first.id, second.id]
        );
        assert_eq!(history[1].notice_for, Some(reply.id));
        assert_eq!(history[2].notice_for, Some(reply.id));
        let around = s.messages_around(first.id, 1, 3).unwrap().unwrap().1;
        assert_eq!(around[1].notice_for, Some(reply.id));
        let messages = s.compaction_messages(channel.id, None, None, 3).unwrap();
        assert_eq!(
            messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["respuesta", "segundo relevo", "primer relevo"]
        );
    }

    #[test]
    fn messages_recent_in_order() {
        let s = Store::open_in_memory().unwrap();
        let ch = s.create_channel("general").unwrap();
        let bot = s.create_bot("C", "fake").unwrap();
        let mut ids = Vec::new();
        for i in 0..5 {
            let m = Message {
                id: Uuid::now_v7(),
                channel_id: ch.id,
                author: match i % 3 {
                    0 => Author::Human,
                    1 => Author::Bot { bot_id: bot.id },
                    _ => Author::System,
                },
                text: format!("m{i}"),
                client_id: None,
                engine: None,
                model: None,
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: ids.last().copied(),
                replies_to: None,
                created_at_ms: now_ms(),
                attachments: vec![],
            };
            s.insert_message(&m).unwrap();
            ids.push(m.id);
        }
        let last3 = s.recent_messages(ch.id, 3).unwrap();
        let texts: Vec<_> = last3.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["m2", "m3", "m4"]);
        // Los avisos del daemon se guardan y se leen con autor `system`, sin bot.
        let authors: Vec<_> = last3.iter().map(|m| m.author.clone()).collect();
        assert_eq!(
            authors,
            [
                Author::System,
                Author::Human,
                Author::Bot { bot_id: bot.id }
            ]
        );
        assert_eq!(
            s.get_message(ids[1]).unwrap().unwrap().in_reply_to,
            Some(ids[0])
        );
    }

    #[test]
    fn message_ai_attachments_are_claimed_once_and_survive_reopen() {
        let tmp = tmp_dir("att");
        let dir = tmp.path().to_path_buf();
        let att = |name: &str, kind| Attachment {
            id: Uuid::now_v7(),
            name: name.into(),
            mime: "image/png".into(),
            size: 42,
            sha256: Some("ab".repeat(32)),
            kind,
        };
        let (a, b) = (
            att("a.png", AttachmentKind::Image),
            att("b.bin", AttachmentKind::File),
        );
        let (ch_id, msg_id) = {
            let s = Store::open(&dir).unwrap();
            let ch = s.create_channel("general").unwrap();
            let bot = s.create_bot("Prueba", "fake").unwrap();
            s.insert_attachment(&a, 1).unwrap();
            s.insert_attachment(&b, 1).unwrap();
            assert!(matches!(
                s.insert_attachment(&a, 1),
                Err(StoreError::Conflict(_))
            ));
            assert_eq!(s.get_attachment(a.id).unwrap().unwrap(), (a.clone(), None));

            let msg = |attachments: Vec<Attachment>| Message {
                id: Uuid::now_v7(),
                channel_id: ch.id,
                author: Author::Bot { bot_id: bot.id },
                text: String::new(),
                client_id: None,
                engine: Some("fake".into()),
                model: Some("modelo-ejemplo".into()),
                notice_for: None,
                recipient_bot_id: None,
                in_reply_to: None,
                replies_to: None,
                created_at_ms: now_ms(),
                attachments,
            };
            let m = msg(vec![b.clone(), a.clone()]);
            s.insert_message(&m).unwrap();
            // Ya son de `m`: otro mensaje no puede llevárselos, y no se guarda a medias.
            let other = msg(vec![a.clone()]);
            assert!(matches!(
                s.insert_message(&other),
                Err(StoreError::Conflict(_))
            ));
            assert!(s.get_message(other.id).unwrap().is_none());
            // Uno inexistente tampoco.
            let ghost = msg(vec![att("x", AttachmentKind::File)]);
            assert!(s.insert_message(&ghost).is_err());
            (ch.id, m.id)
        };
        let s = Store::open(&dir).unwrap();
        let got = s.get_message(msg_id).unwrap().unwrap();
        assert_eq!(got.attachments, vec![b.clone(), a.clone()]);
        assert_eq!(got.engine.as_deref(), Some("fake"));
        assert_eq!(got.model.as_deref(), Some("modelo-ejemplo"));
        let recent = s.recent_messages(ch_id, 10).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].attachments, vec![b.clone(), a.clone()]);
        assert_eq!(s.get_attachment(a.id).unwrap().unwrap().1, Some(msg_id));

        // Los huérfanos antiguos se borran; los enviados, nunca.
        let orphan = att("o.png", AttachmentKind::Image);
        s.insert_attachment(&orphan, 10).unwrap();
        let fresh = att("f.png", AttachmentKind::Image);
        s.insert_attachment(&fresh, 1_000).unwrap();
        // Los de un mensaje en cola (#357) se guardan aunque sean antiguos.
        let queued = att("q.png", AttachmentKind::Image);
        s.insert_attachment(&queued, 10).unwrap();
        assert_eq!(
            s.delete_orphan_attachments(500, &[queued.id]).unwrap(),
            vec![orphan.id]
        );
        assert!(s.get_attachment(queued.id).unwrap().is_some());
        assert!(s.get_attachment(orphan.id).unwrap().is_none());
        assert!(s.get_attachment(fresh.id).unwrap().is_some());
        assert!(s.get_attachment(a.id).unwrap().is_some());
    }

    #[test]
    fn event_log_append_only() {
        let s = Store::open_in_memory().unwrap();
        let id = Uuid::now_v7();
        let e1 = Event::BotStateChanged {
            bot_id: id,
            state: BotState::Thinking,
        };
        let e2 = Event::BotStateChanged {
            bot_id: id,
            state: BotState::Idle,
        };
        assert_eq!(s.last_event_seq().unwrap(), 0);
        let s1 = s.append_event(&e1).unwrap();
        let s2 = s.append_event(&e2).unwrap();
        assert!(s2 > s1);
        assert_eq!(s.last_event_seq().unwrap(), s2);
        let all = s.events_after(0, 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].event, e1);
        assert_eq!(s.events_after(s1, 10).unwrap()[0].event, e2);
        // Los triggers impiden reescribir la historia.
        assert!(s.conn.execute("UPDATE events SET kind = 'x'", []).is_err());
        assert!(s.conn.execute("DELETE FROM events", []).is_err());
    }

    #[test]
    fn timeline_pages_by_bot_and_task_and_prunes() {
        use omabot_proto::{TimelineItem, ToolSource};
        let s = Store::open_in_memory().unwrap();
        let (a, b, task) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let tool = |name: &str| TimelineItem::Tool {
            tool: name.into(),
            source: ToolSource::Engine,
            args: String::new(),
            result: None,
            is_error: false,
            duration_ms: None,
        };
        let mut ids = vec![];
        for (i, (bot, t, name)) in [
            (a, None, "Read"),
            (b, Some(task), "Bash"),
            (a, Some(task), "Edit"),
            (a, Some(task), "Bash"),
            (a, None, "Grep"),
        ]
        .into_iter()
        .enumerate()
        {
            let e = s
                .insert_timeline(i as i64 * 1000, Some(bot), t, None, &tool(name))
                .unwrap();
            ids.push(e.id);
        }
        let names = |es: &[TimelineEntry]| -> Vec<String> {
            es.iter()
                .map(|e| match &e.item {
                    TimelineItem::Tool { tool, .. } => tool.clone(),
                    other => other.kind().into(),
                })
                .collect()
        };
        // Por bot, en orden cronológico, con cursor hacia atrás.
        let (page, next) = s.bot_timeline(a, None, 2).unwrap();
        assert_eq!(names(&page), ["Bash", "Grep"]);
        assert_eq!(next, Some(page[0].id));
        let (page, next) = s.bot_timeline(a, next, 2).unwrap();
        assert_eq!(names(&page), ["Read", "Edit"]);
        assert_eq!(next, None);
        // Por tarea, de cualquier bot.
        let (page, next) = s.task_timeline(task, None, 10).unwrap();
        assert_eq!(names(&page), ["Bash", "Edit", "Bash"]);
        assert_eq!(page[0].bot_id, Some(b));
        assert_eq!(next, None);
        // Completar una entrada (resultado de la herramienta).
        let done = TimelineItem::Tool {
            tool: "Edit".into(),
            source: ToolSource::Engine,
            args: "a.rs".into(),
            result: Some("ok".into()),
            is_error: false,
            duration_ms: Some(5),
        };
        let e = s.update_timeline(ids[2], &done).unwrap().unwrap();
        assert_eq!((e.item, e.task_id, e.rev), (done.clone(), Some(task), 1));
        // Cada actualización sube la revisión (#84), y la página devuelve la misma.
        let e = s.update_timeline(ids[2], &done).unwrap().unwrap();
        assert_eq!(e.rev, 2);
        assert_eq!(s.get_timeline_entry(ids[2]).unwrap().unwrap().rev, 2);
        assert_eq!(s.get_timeline_entry(ids[0]).unwrap().unwrap().rev, 0);
        assert!(s.update_timeline(9999, &tool("x")).unwrap().is_none());
        // Retención: por antigüedad y por número de filas.
        assert_eq!(s.prune_timeline(1000, 100).unwrap(), 1);
        assert_eq!(s.prune_timeline(0, 2).unwrap(), 2);
        let (page, _) = s.bot_timeline(a, None, 10).unwrap();
        assert_eq!(names(&page), ["Bash", "Grep"]);
    }

    #[test]
    fn recent_timeline_errors_newest_first_across_bots() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_bot("A", "fake").unwrap().id;
        let b = s.create_bot("B", "fake").unwrap().id;
        let err = |m: &str| TimelineItem::Error { message: m.into() };
        let state = TimelineItem::State {
            state: omabot_proto::BotState::Idle,
        };
        s.insert_timeline(1, Some(a), None, None, &err("uno"))
            .unwrap();
        s.insert_timeline(2, Some(b), None, None, &state).unwrap();
        s.insert_timeline(3, Some(b), None, None, &err("dos"))
            .unwrap();
        s.insert_timeline(4, Some(a), None, None, &err("tres"))
            .unwrap();
        let got: Vec<String> = s
            .recent_timeline_errors(2)
            .unwrap()
            .into_iter()
            .map(|e| match e.item {
                TimelineItem::Error { message } => message,
                other => other.kind().into(),
            })
            .collect();
        assert_eq!(got, ["tres", "dos"]);
    }

    #[test]
    fn migrates_a_v1_database() {
        // Base de datos con el esquema 0001 y un Coordinador «Coordinador», como las de antes.
        let tmp = tmp_dir("v1");
        let dir = tmp.path().to_path_buf();
        {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            conn.execute_batch(include_str!("../migrations/0001_init.sql"))
                .unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT INTO bots VALUES ('0190a000-0000-7000-8000-000000000001', 'Coordinador',
                 'coordinator', 'default', 7, 1)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO channels VALUES ('0190a000-0000-7000-8000-000000000002', 'general', 1)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO messages VALUES ('0190a000-0000-7000-8000-000000000003',
                 '0190a000-0000-7000-8000-000000000002', 'bot',
                 '0190a000-0000-7000-8000-000000000001', 'hola', NULL, 2)",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        // El Coordinador pasa a ser el bot principal, con capacidad de coordinación.
        let coord = s.front_bot().unwrap().unwrap();
        assert_eq!(coord.name, "Coordi");
        assert_eq!(coord.template.as_deref(), Some("coordinator"));
        assert_eq!(coord.capabilities, vec![CAP_COORDINATION.to_owned()]);
        assert!(coord.soul.is_some() && coord.instructions.is_some());
        assert_eq!(coord.mascot_seed, 7);
        let mut look = MascotLook::new("nube", "solido", "#7aa2f7");
        look.accessory = "headset".into();
        assert_eq!(coord.mascot, Some(look));
        let general = s.find_channel("general").unwrap().unwrap();
        assert_eq!(coord.channel_id, Some(general.id));
        assert_eq!(s.recent_messages(general.id, 10).unwrap().len(), 1);
        // La tabla reconstruida (0011) admite autor `system` y conserva el índice.
        let notice = Message {
            id: Uuid::now_v7(),
            channel_id: general.id,
            author: Author::System,
            text: "aviso".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        s.insert_message(&notice).unwrap();
        assert_eq!(
            s.get_message(notice.id).unwrap().unwrap().author,
            Author::System
        );
        let index: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'messages_by_channel'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
        // Las claves foráneas vuelven a estar activas.
        let fk: i64 = s
            .conn
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn checked_bot_update_rejects_stale_capabilities_without_writes() {
        let dir = tempfile::tempdir().unwrap();
        let first = Store::open(dir.path()).unwrap();
        let second = Store::open(dir.path()).unwrap();
        let mut initial = BotSpec::new("Faro");
        initial.capabilities = vec!["vault".into()];
        let (base, _) = first.create_bot_with_channel(&initial).unwrap();
        let mut external = BotSpec::from(&base);
        external.capabilities.clear();
        let changed = second.update_bot(base.id, &external).unwrap().unwrap();
        let mut stale = BotSpec::from(&base);
        stale.name = "Faro nuevo".into();
        assert!(matches!(
            first.update_bot_checked(base.id, &stale, Some(&base), Some(&BotConfig::default())),
            Err(StoreError::Rejected(_))
        ));
        assert_eq!(first.get_bot(base.id).unwrap(), Some(changed.clone()));
        assert!(first.list_bot_versions(base.id, 10).unwrap().is_empty());
        let mut current = BotSpec::from(&changed);
        current.name = "Faro nuevo".into();
        let saved = first
            .update_bot_checked(base.id, &current, Some(&changed), None)
            .unwrap()
            .unwrap();
        assert_eq!(saved.name, "Faro nuevo");
        assert!(saved.capabilities.is_empty());
        assert_eq!(
            first
                .update_bot_checked(base.id, &current, Some(&saved), None)
                .unwrap()
                .unwrap(),
            saved
        );
    }

    #[test]
    fn checked_bot_update_serializes_with_a_simultaneous_capability_removal() {
        let dir = tempfile::tempdir().unwrap();
        let first = Store::open(dir.path()).unwrap();
        let second = Store::open(dir.path()).unwrap();
        let mut initial = BotSpec::new("Faro");
        initial.capabilities = vec!["vault".into()];
        let (base, _) = first.create_bot_with_channel(&initial).unwrap();
        let mut stale = BotSpec::from(&base);
        stale.name = "Faro nuevo".into();
        let mut removal = BotSpec::from(&base);
        removal.capabilities.clear();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let other_barrier = barrier.clone();
        let id = base.id;
        let first_thread = std::thread::spawn(move || {
            barrier.wait();
            first.update_bot_checked(id, &stale, Some(&base), None)
        });
        let second_thread = std::thread::spawn(move || {
            other_barrier.wait();
            second.update_bot(id, &removal)
        });
        let edited = first_thread.join().unwrap();
        assert!(edited.is_ok() || matches!(edited, Err(StoreError::Rejected(_))));
        second_thread.join().unwrap().unwrap().unwrap();
        let final_bot = Store::open(dir.path())
            .unwrap()
            .get_bot(id)
            .unwrap()
            .unwrap();
        assert!(!final_bot.capabilities.contains(&"vault".to_owned()));
    }

    #[test]
    fn bots_update_and_soft_delete() {
        let s = Store::open_in_memory().unwrap();
        let spec = BotSpec {
            engine: Some("claude".into()),
            model: Some("sonnet".into()),
            template: Some("reviewer".into()),
            soul: Some("Meticulosa y amable.".into()),
            instructions: Some("Revisas cambios.".into()),
            mascot: Some(MascotLook::new("hoja", "mixto", "#9ece6a")),
            capabilities: vec![plugin_capability("gh")],
            ..BotSpec::new("Revi")
        };
        let (bot, ch) = s.create_bot_with_channel(&spec).unwrap();
        assert_eq!(bot.channel_id, Some(ch.id));
        assert_eq!(ch.bot_id, Some(bot.id));
        assert_eq!(s.get_bot(bot.id).unwrap().unwrap(), bot);

        let mut spec2 = spec.clone();
        spec2.name = "Revisora".into();
        spec2.template = None;
        spec2.instructions = None;
        spec2.model = None;
        let up = s.update_bot(bot.id, &spec2).unwrap().unwrap();
        assert_eq!(up.name, "Revisora");
        assert_eq!(up.template, None);
        assert_eq!(up.instructions, None);
        assert_eq!(up.soul.as_deref(), Some("Meticulosa y amable."));
        assert_eq!(up.model, None);
        assert_eq!(up.channel_id, Some(ch.id));

        // Nombre duplicado → conflicto.
        s.create_bot("Otro", "fake").unwrap();
        spec2.name = "Otro".into();
        assert!(matches!(
            s.update_bot(bot.id, &spec2),
            Err(StoreError::Conflict(_))
        ));

        assert!(s.delete_bot(bot.id).unwrap());
        assert!(!s.delete_bot(bot.id).unwrap());
        assert_eq!(s.get_bot(bot.id).unwrap(), None);
        assert!(s.list_bots().unwrap().iter().all(|b| b.id != bot.id));
        assert!(s.list_channels().unwrap().iter().all(|c| c.id != ch.id));
        assert_eq!(s.update_bot(bot.id, &spec).unwrap(), None);
        // El nombre de un bot retirado se puede reutilizar.
        s.create_bot("Revi", "fake").unwrap();
    }

    #[test]
    fn legacy_mascots_are_read_translated() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Viejo", "fake").unwrap();
        let old =
            r##"{"kind":"mochi","material":"gummy","color":"#9ece6a","accessory":"glasses"}"##;
        s.conn
            .execute(
                "UPDATE bots SET mascot = ?1 WHERE id = ?2",
                [old, &bot.id.to_string()],
            )
            .unwrap();
        let m = s.get_bot(bot.id).unwrap().unwrap().mascot.unwrap();
        assert_eq!(m.kind, "arco");
        assert_eq!(m.material, "mixto");
        assert_eq!(m.eyes, "pastillas");
        assert_eq!(m.gaze, "frente");
        assert!(m.validate().is_ok());
        // Lo guardado no se reescribe.
        let raw: String = s
            .conn
            .query_row(
                "SELECT mascot FROM bots WHERE id = ?1",
                [bot.id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw, old);
    }

    #[test]
    fn keep_mascot_leaves_the_stored_one_alone() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Viejo", "fake").unwrap();
        let raw = || -> Option<String> {
            s.conn
                .query_row(
                    "SELECT mascot FROM bots WHERE id = ?1",
                    [bot.id.to_string()],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let old =
            r##"{"kind":"mochi","material":"gummy","color":"#9ece6a","accessory":"glasses"}"##;
        s.conn
            .execute(
                "UPDATE bots SET mascot = ?1 WHERE id = ?2",
                [old, &bot.id.to_string()],
            )
            .unwrap();

        // Un editor abierto ahora guarda otro ajuste: lo guardado no se vuelve a codificar.
        let opened = s.get_bot(bot.id).unwrap().unwrap();
        let editor = |model: &str, mascot: Option<MascotLook>| BotSpec {
            model: Some(model.into()),
            mascot,
            keep_mascot: true,
            ..BotSpec::from(&opened)
        };
        let up = s
            .update_bot(bot.id, &editor("uno", opened.mascot.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(up.model.as_deref(), Some("uno"));
        assert_eq!(raw().as_deref(), Some(old));

        // Otro cliente la cambia entre medias: el editor no la pisa, mande la que mande.
        let other = MascotLook::new("flor", "trazo", "#7dcfff");
        let change = BotSpec {
            mascot: Some(other.clone()),
            ..BotSpec::from(&opened)
        };
        s.update_bot(bot.id, &change).unwrap();
        for stale in [opened.mascot.clone(), None] {
            let up = s
                .update_bot(bot.id, &editor("dos", stale))
                .unwrap()
                .unwrap();
            assert_eq!(up.model.as_deref(), Some("dos"));
            assert_eq!(up.mascot.as_ref(), Some(&other));
        }

        // Sin `keep_mascot`, como siempre: ausente, se quita.
        let clear = BotSpec {
            mascot: None,
            ..BotSpec::from(&opened)
        };
        assert_eq!(s.update_bot(bot.id, &clear).unwrap().unwrap().mascot, None);
        assert_eq!(raw(), None);

        // Editor abierto sin mascota: ni la inventa ni borra la que le ponga otro cliente.
        let opened = s.get_bot(bot.id).unwrap().unwrap();
        let editor = BotSpec {
            keep_mascot: true,
            ..BotSpec::from(&opened)
        };
        assert_eq!(editor.mascot, None);
        s.update_bot(bot.id, &editor).unwrap();
        assert_eq!(raw(), None);
        s.update_bot(bot.id, &change).unwrap();
        let up = s.update_bot(bot.id, &editor).unwrap().unwrap();
        assert_eq!(up.mascot, Some(other));
    }

    #[test]
    fn only_one_front_bot() {
        let s = Store::open_in_memory().unwrap();
        let spec = |name: &str| BotSpec {
            is_front: true,
            ..BotSpec::new(name)
        };
        let a = s.insert_bot(&spec("A"), None).unwrap();
        assert!(a.is_front);
        let (b, _) = s.create_bot_with_channel(&spec("B")).unwrap();
        assert!(!s.get_bot(a.id).unwrap().unwrap().is_front);
        assert_eq!(s.front_bot().unwrap().map(|f| f.id), Some(b.id));
        s.update_bot(a.id, &spec("A")).unwrap();
        assert!(!s.get_bot(b.id).unwrap().unwrap().is_front);
        assert_eq!(s.front_bot().unwrap().map(|f| f.id), Some(a.id));
        // El índice único impide dos principales aunque alguien se salte la API.
        assert!(
            s.conn
                .execute(
                    "UPDATE bots SET is_front = 1 WHERE id = ?1",
                    [b.id.to_string()]
                )
                .is_err()
        );
        // Ni cero: designar un bot inexistente o retirado no deja el equipo sin principal.
        assert!(!s.set_front(Uuid::now_v7()).unwrap());
        s.delete_bot(b.id).unwrap();
        assert!(!s.set_front(b.id).unwrap());
        assert_eq!(s.front_bot().unwrap().map(|f| f.id), Some(a.id));
        let c = s.insert_bot(&BotSpec::new("C"), None).unwrap();
        assert!(s.set_front(c.id).unwrap());
        assert_eq!(s.front_bot().unwrap().map(|f| f.id), Some(c.id));
        assert!(!s.get_bot(a.id).unwrap().unwrap().is_front);
    }

    #[test]
    fn bot_texts_cache_and_direct_channel() {
        let s = Store::open_in_memory().unwrap();
        let general = s.create_channel("general").unwrap();
        let bot = s
            .insert_bot(&BotSpec::new("Coordi"), Some(general.id))
            .unwrap();
        assert!(s.set_bot_texts(bot.id, Some("Alma"), None).unwrap());
        let got = s.get_bot(bot.id).unwrap().unwrap();
        assert_eq!(got.soul.as_deref(), Some("Alma"));
        assert_eq!(got.instructions, None);
        // Deja #general y pasa a tener su propio canal directo (idempotente).
        let dm = s.give_direct_channel(bot.id).unwrap();
        assert_eq!(dm.bot_id, Some(bot.id));
        assert_eq!(s.get_bot(bot.id).unwrap().unwrap().channel_id, Some(dm.id));
        assert_eq!(s.give_direct_channel(bot.id).unwrap().id, dm.id);
        assert!(s.find_channel("general").unwrap().unwrap().bot_id.is_none());
    }

    #[test]
    fn engine_configs_and_plugins() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.engine_config("openrouter").unwrap(), None);
        let c = EngineConfig {
            engine_id: "openrouter".into(),
            base_url: None,
            secret_ref: Some("ref-1".into()),
        };
        s.set_engine_config(&c).unwrap();
        assert_eq!(s.engine_config("openrouter").unwrap(), Some(c.clone()));
        assert_eq!(s.list_engine_configs().unwrap(), vec![c]);

        let p = StoredPlugin {
            plugin: Plugin {
                id: "p1".into(),
                kind: PluginKind::Github,
                display_name: "GitHub".into(),
                enabled: true,
                config: PluginConfig {
                    base_url: None,
                    default_repo: Some("o/r".into()),
                    login: None,
                },
                secrets: vec![],
                identity: None,
                created_at_ms: 1,
            },
            secret_refs: BTreeMap::from([("token".into(), "ref-2".into())]),
        };
        let saved = s.upsert_plugin(&p).unwrap();
        assert_eq!(saved.plugin.secrets, vec!["token".to_owned()]);
        let spec = BotSpec {
            capabilities: vec![
                CAP_COORDINATION.into(),
                plugin_capability("p1"),
                plugin_capability("p2"),
            ],
            ..BotSpec::new("Dev")
        };
        let (bot, _) = s.create_bot_with_channel(&spec).unwrap();
        assert!(s.delete_plugin("p1").unwrap());
        assert_eq!(s.list_plugins().unwrap(), vec![]);
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap().capabilities,
            vec![CAP_COORDINATION.to_owned(), plugin_capability("p2")]
        );
    }

    #[test]
    fn plugin_and_setting_update_roll_back_together_on_plugin_failure() {
        let s = Store::open_in_memory().unwrap();
        let plugin = StoredPlugin {
            plugin: Plugin {
                id: "forja-test".into(),
                kind: PluginKind::Gitea,
                display_name: "Forja".into(),
                enabled: true,
                config: PluginConfig {
                    base_url: Some("https://anterior.example".into()),
                    ..Default::default()
                },
                secrets: vec![],
                identity: None,
                created_at_ms: 1,
            },
            secret_refs: BTreeMap::new(),
        };
        let key = "checks-ci-endpoint:forja-test";
        s.upsert_plugin(&plugin).unwrap();
        s.put_setting(key, "observación-anterior").unwrap();
        s.conn
            .execute_batch(
                "CREATE TRIGGER reject_plugin_update BEFORE UPDATE ON plugins
                 BEGIN SELECT RAISE(FAIL, 'fallo ficticio del guardado'); END;",
            )
            .unwrap();

        let mut changed = plugin.clone();
        changed.plugin.config.base_url = Some("https://nueva.example".into());
        assert!(s.upsert_plugin_with_setting(&changed, key, "").is_err());

        assert_eq!(s.get_plugin("forja-test").unwrap(), Some(plugin));
        assert_eq!(
            s.get_setting(key).unwrap().as_deref(),
            Some("observación-anterior")
        );
    }

    #[test]
    fn task_queries_match_filtering_the_whole_list() {
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngSeed, TestRunner};

        let mut runner = TestRunner::new(Config {
            cases: 64,
            rng_seed: RngSeed::Fixed(1650),
            failure_persistence: None,
            ..Config::default()
        });
        let row = (0..TaskState::ALL.len(), 0..3usize, 0..6i64, 0..4u64);
        let masks = (
            0u16..1 << TaskState::ALL.len(),
            0u16..1 << TaskState::ALL.len(),
        );
        let cases = (
            proptest::collection::vec(row, 0..40),
            masks,
            0..3usize,
            0..7i64,
        );
        runner
            .run(&cases, |(rows, (states, recent), bot, since)| {
                let s = Store::open_in_memory().unwrap();
                let bots = [
                    None,
                    Some(s.create_bot("Uno", "fake").unwrap().id),
                    Some(s.create_bot("Dos", "fake").unwrap().id),
                ];
                for (state, bot, updated, pr) in rows {
                    let mut t = task("t", TaskState::ALL[state]);
                    t.assigned_bot_id = bots[bot];
                    t.updated_at_ms = updated;
                    t.pr_number = (pr > 0).then_some(pr);
                    s.insert_task(&t).unwrap();
                }
                let within = |mask: u16| {
                    move |state: TaskState| {
                        let i = TaskState::ALL.iter().position(|s| *s == state).unwrap();
                        mask & (1 << i) != 0
                    }
                };
                let (wanted, late, bot) = (within(states), within(recent), bots[bot]);
                let all = s.list_tasks(None, None).unwrap();
                let keep = |f: &dyn Fn(&Task) -> bool| -> Vec<Task> {
                    all.iter().filter(|t| f(t)).cloned().collect()
                };
                let mine = |t: &Task| bot.is_none() || t.assigned_bot_id == bot;
                prop_assert_eq!(
                    s.tasks_in(bot, wanted).unwrap(),
                    keep(&|t| mine(t) && wanted(t.state))
                );
                prop_assert_eq!(
                    s.tasks_in_or_since(bot, wanted, late, since).unwrap(),
                    keep(&|t| {
                        mine(t) && (wanted(t.state) || late(t.state) && t.updated_at_ms >= since)
                    })
                );
                for pr in 0..5 {
                    prop_assert_eq!(
                        s.tasks_with_pr(pr).unwrap(),
                        keep(&|t| t.pr_number == Some(pr))
                    );
                }
                Ok(())
            })
            .unwrap();
    }

    /// Una consulta que recorriera la tabla volvería a costar lo que todas las cerradas.
    #[test]
    fn open_tasks_are_read_by_state_and_not_by_scanning() {
        let s = Store::open_in_memory().unwrap();
        let sql = tasks_sql(|t| !t.is_terminal(), |t| t == TaskState::Failed);
        let mut st = s
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let plan: Vec<String> = st
            .query_map(params!["un bot", 0], |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("tasks_state")),
            "{plan:?}"
        );
        assert!(!plan.iter().any(|step| step.contains("SCAN")), "{plan:?}");
        assert!(
            !plan.iter().any(|step| step.contains("tasks_assigned")),
            "{plan:?}"
        );
    }

    fn task(title: &str, state: TaskState) -> Task {
        Task {
            id: Uuid::now_v7(),
            title: title.into(),
            description: Some("d".into()),
            state,
            repo: Some("equipo/proyecto".into()),
            issue_number: Some(24),
            assigned_bot_id: None,
            worktree_path: None,
            branch: None,
            pr_number: None,
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: now_ms(),
            updated_at_ms: now_ms(),
            waiting_for_check: None,
            note: None,
        }
    }

    #[test]
    fn tasks_roundtrip_filter_and_survive_reopen() {
        let tmp = tmp_dir("tasks");
        let dir = tmp.path().to_path_buf();
        let (a, b);
        {
            let s = Store::open(&dir).unwrap();
            let dev = s.create_bot("Dev", "fake").unwrap();
            a = task("Primera", TaskState::Pending);
            s.insert_task(&a).unwrap();
            let mut t = task("Segunda", TaskState::Assigned);
            t.assigned_bot_id = Some(dev.id);
            t.created_by_bot_id = Some(dev.id);
            s.insert_task(&t).unwrap();
            t.state = TaskState::PrOpen;
            t.branch = Some("feat/x".into());
            t.pr_number = Some(7);
            t.head_sha = Some("abc".into());
            t.worktree_path = Some("/tmp/wt".into());
            assert!(s.update_task(&t).unwrap());
            b = t;
            assert!(
                !s.update_task(&task("No existe", TaskState::Pending))
                    .unwrap()
            );
            // Un estado desconocido no entra aunque alguien se salte la API.
            assert!(
                s.conn
                    .execute("UPDATE tasks SET state = 'pendiente'", [])
                    .is_err()
            );
        }
        // Reabrir (reinicio del daemon): siguen ahí, iguales.
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.get_task(a.id).unwrap(), Some(a.clone()));
        assert_eq!(s.get_task(b.id).unwrap(), Some(b.clone()));
        assert_eq!(
            s.list_tasks(None, None).unwrap(),
            vec![b.clone(), a.clone()]
        );
        assert_eq!(
            s.list_tasks(Some(TaskState::Pending), None).unwrap(),
            vec![a]
        );
        assert_eq!(
            s.list_tasks(None, b.assigned_bot_id).unwrap(),
            vec![b.clone()]
        );
        assert_eq!(s.list_tasks(Some(TaskState::Merged), None).unwrap(), vec![]);
        assert_eq!(s.get_task(Uuid::now_v7()).unwrap(), None);
    }

    #[test]
    fn questions_survive_reopen_and_are_answered_once() {
        let tmp = tmp_dir("questions");
        let dir = tmp.path().to_path_buf();
        let q = {
            let s = Store::open(&dir).unwrap();
            let bot = s.create_bot("Coordi", "fake").unwrap();
            let q = Question {
                id: Uuid::now_v7(),
                bot_id: bot.id,
                channel_id: None,
                question: "¿Fusiono el PR #7?".into(),
                options: vec!["Sí".into(), "No".into()],
                urgency: Urgency::High,
                state: QuestionState::Pending,
                answer: None,
                created_at_ms: now_ms(),
                answered_at_ms: None,
                expires_at_ms: Some(now_ms() + 60_000),
                on_expiry: Some("No".into()),
                approval: Some(Approval {
                    action: "deploy_preview".into(),
                    scope: "o/r".into(),
                }),
                grantable: true,
                granted_by: None,
                audience: QuestionAudience::Coordinator,
                secret: None,
                origin: None,
                explain: None,
                form: None,
            };
            s.insert_question(&q).unwrap();
            q
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.list_questions(true).unwrap(), vec![q.clone()]);
        let answered = s.answer_question(q.id, "Sí").unwrap().unwrap();
        assert_eq!(answered.state, QuestionState::Answered);
        assert_eq!(answered.answer.as_deref(), Some("Sí"));
        assert!(answered.answered_at_ms.is_some());
        // Una segunda respuesta no la pisa.
        assert_eq!(s.answer_question(q.id, "No").unwrap(), None);
        assert_eq!(s.answer_question(Uuid::now_v7(), "x").unwrap(), None);
        assert_eq!(s.list_questions(true).unwrap(), vec![]);
        assert_eq!(s.list_questions(false).unwrap(), vec![answered]);
        // Una respondida no caduca.
        assert_eq!(s.expire_question(q.id, i64::MAX).unwrap(), None);
        // El orden inverso es igual de definitivo, incluso en otra conexión
        // abierta antes del cambio de estado.
        let mut pending = q;
        pending.id = Uuid::now_v7();
        s.insert_question(&pending).unwrap();
        let stale = Store::open(&dir).unwrap();
        assert_eq!(
            stale.get_question(pending.id).unwrap(),
            Some(pending.clone())
        );
        let expired = s.expire_question(pending.id, i64::MAX).unwrap().unwrap();
        assert_eq!(expired.state, QuestionState::Expired);
        assert_eq!(expired.answer.as_deref(), Some(NO_QUESTION_ANSWER));
        assert_eq!(stale.answer_question(pending.id, "Sí").unwrap(), None);
        assert_eq!(stale.get_question(pending.id).unwrap(), Some(expired));
    }

    #[test]
    fn question_forms_roundtrip_and_keep_their_values() {
        use omabot_proto::{FormField, FormFieldKind, FormValues, QuestionForm};
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Coordi", "fake").unwrap();
        let form = QuestionForm {
            skippable: false,
            prompt: "¿Qué colores?".into(),
            fields: vec![FormField {
                id: "colores".into(),
                label: "Colores".into(),
                kind: FormFieldKind::Multi,
                options: vec!["rojo".into(), "azul".into()],
                default: vec!["azul".into()],
                optional: false,
                other: false,
            }],
            steps: true,
            values: None,
        };
        let q = Question {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: None,
            question: format!("¿Qué colores?\n\n{}", form.fallback_text()),
            options: vec![],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: now_ms(),
            answered_at_ms: None,
            expires_at_ms: Some(now_ms() + 60_000),
            on_expiry: Some("No".into()),
            approval: None,
            grantable: false,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: None,
            explain: None,
            form: Some(form.clone()),
        };
        s.insert_question(&q).unwrap();
        assert_eq!(s.get_question(q.id).unwrap().unwrap(), q);
        let mut done = form.clone();
        done.values = Some(FormValues::from([(
            "colores".into(),
            vec!["rojo".into(), "azul".into()],
        )]));
        let answered = s
            .answer_question_form(q.id, "Colores: rojo, azul", &done)
            .unwrap()
            .unwrap();
        assert_eq!(answered.answer.as_deref(), Some("Colores: rojo, azul"));
        assert_eq!(answered.form, Some(done.clone()));
        assert_eq!(s.answer_question_form(q.id, "x", &done).unwrap(), None);
    }

    #[test]
    fn questions_expire_with_their_safe_answer() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Coordi", "fake").unwrap();
        let q = |at: i64, on_expiry: Option<&str>| Question {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: None,
            question: "¿Despliego?".into(),
            options: vec!["Sí".into(), "Denegar".into()],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: 1,
            answered_at_ms: None,
            expires_at_ms: Some(at),
            on_expiry: on_expiry.map(str::to_owned),
            approval: None,
            grantable: false,
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        let (a, b) = (q(100, Some("Denegar")), q(200, None));
        s.insert_question(&a).unwrap();
        s.insert_question(&b).unwrap();
        assert!(s.due_questions(99).unwrap().is_empty());
        assert_eq!(s.due_questions(100).unwrap(), vec![a.id]);
        assert_eq!(s.due_questions(500).unwrap(), vec![a.id, b.id]);
        let ea = s.expire_question(a.id, 150).unwrap().unwrap();
        assert_eq!(ea.state, QuestionState::Expired);
        assert_eq!(ea.answer.as_deref(), Some("Denegar"));
        assert_eq!(ea.answered_at_ms, Some(150));
        let eb = s.expire_question(b.id, 250).unwrap().unwrap();
        assert_eq!(eb.answer.as_deref(), Some("No"));
        // Ni se vuelve a caducar ni se puede responder después.
        assert_eq!(s.expire_question(a.id, 300).unwrap(), None);
        assert_eq!(s.answer_question(a.id, "Sí").unwrap(), None);
        assert!(s.due_questions(i64::MAX).unwrap().is_empty());
    }

    #[test]
    fn old_pending_questions_get_a_deadline() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Coordi", "fake").unwrap();
        let mut q = Question {
            id: Uuid::now_v7(),
            bot_id: bot.id,
            channel_id: None,
            question: "¿Y?".into(),
            options: vec![],
            urgency: Urgency::Normal,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: 1,
            answered_at_ms: None,
            expires_at_ms: None,
            on_expiry: None,
            approval: None,
            grantable: false,
            granted_by: None,
            audience: Default::default(),
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        s.insert_question(&q).unwrap();
        assert_eq!(s.backfill_question_expiry(1000).unwrap(), 1);
        assert_eq!(s.backfill_question_expiry(2000).unwrap(), 0);
        q.expires_at_ms = Some(1000);
        q.on_expiry = Some("No".into());
        assert_eq!(s.get_question(q.id).unwrap(), Some(q));
    }

    #[test]
    fn profile_proposals_survive_reopen_and_are_decided_once() {
        let tmp = tmp_dir("profile-proposals");
        let dir = tmp.path().to_path_buf();
        let (bot, p) = {
            let s = Store::open(&dir).unwrap();
            let bot = s.create_bot("Lumi", "fake").unwrap();
            let p = ProfileProposal {
                id: Uuid::now_v7(),
                bot_id: bot.id,
                text: "Prefiere el té.".into(),
                reason: "Lo ha dicho dos veces.".into(),
                state: ProfileProposalState::Pending,
                accepted_text: None,
                created_at_ms: now_ms(),
                decided_at_ms: None,
            };
            s.insert_profile_proposal(&p).unwrap();
            (bot, p)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.list_profile_proposals(true).unwrap(), vec![p.clone()]);
        assert_eq!(s.pending_profile_proposals(bot.id).unwrap(), 1);
        let accepted = s
            .decide_profile_proposal(
                p.id,
                ProfileProposalState::Accepted,
                Some("Le gusta el té."),
            )
            .unwrap()
            .unwrap();
        assert_eq!(accepted.state, ProfileProposalState::Accepted);
        assert_eq!(accepted.accepted_text.as_deref(), Some("Le gusta el té."));
        assert!(accepted.decided_at_ms.is_some());
        // Una segunda decisión no la pisa.
        assert_eq!(
            s.decide_profile_proposal(p.id, ProfileProposalState::Rejected, None)
                .unwrap(),
            None
        );
        assert_eq!(
            s.decide_profile_proposal(Uuid::now_v7(), ProfileProposalState::Rejected, None)
                .unwrap(),
            None
        );
        assert_eq!(s.pending_profile_proposals(bot.id).unwrap(), 0);
        assert_eq!(s.list_profile_proposals(true).unwrap(), vec![]);
        assert_eq!(s.list_profile_proposals(false).unwrap(), vec![accepted]);
    }

    // 0040 conserva la configuración personal de la CLI (#372). 0053 fija el aspecto
    // de los bots sin plantilla según la semilla que tenían antes de actualizar (#119).
    fn upgraded_plain_bot(bot: &Bot) -> Bot {
        assert!(bot.template.is_none() && bot.mascot.is_none());
        let seed = bot.mascot_seed as usize;
        let colors = ["#bb9af7", "#9ece6a", "#e0af68", "#f7768e"];
        let eyes = ["pastillas", "puntos", "rendija", "uno", "contento"];
        let mut mascot = MascotLook::new("nube", "solido", colors[seed % 4]);
        mascot.eyes = eyes[(seed >> 8) % 5].into();
        Bot {
            personal_config: true,
            mascot: Some(mascot),
            ..bot.clone()
        }
    }

    #[test]
    fn migration_0013_keeps_existing_data() {
        // Base de datos en la versión 12 con un bot, un canal y una propuesta para USER.md.
        let tmp = tmp_dir("v12");
        let dir = tmp.path().to_path_buf();
        let (bot, profile) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, 12).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), 12);
            let bot = s
                .insert_bot(
                    &BotSpec {
                        engine: Some("claude".into()),
                        instructions: Some("Programa.".into()),
                        capabilities: vec![CAP_COORDINATION.into()],
                        ..BotSpec::new("Pixel")
                    },
                    None,
                )
                .unwrap();
            let p = ProfileProposal {
                id: Uuid::now_v7(),
                bot_id: bot.id,
                text: "Prefiere el té.".into(),
                reason: "Lo ha dicho.".into(),
                state: ProfileProposalState::Pending,
                accepted_text: None,
                created_at_ms: 1,
                decided_at_ms: None,
            };
            s.insert_profile_proposal(&p).unwrap();
            (bot, p)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.list_profile_proposals(true).unwrap(), vec![profile]);
        // Las tablas nuevas empiezan vacías y se pueden usar.
        assert_eq!(s.latest_bot_version(bot.id).unwrap(), None);
        assert!(s.list_bot_proposals(false, None).unwrap().is_empty());
        let v = s
            .insert_bot_version(
                bot.id,
                &BotConfig::default(),
                BotVersionSource::Initial,
                None,
                None,
            )
            .unwrap();
        assert_eq!(v.version.version, 1);
    }

    #[test]
    fn migration_0015_keeps_existing_data() {
        // Base de datos en la versión 14 con un bot, una tarea y una pregunta.
        let tmp = tmp_dir("v14");
        let dir = tmp.path().to_path_buf();
        let before = 14;
        let (bot, t, q) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, before).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), before);
            let bot = s.create_bot("Pixel", "fake").unwrap();
            let t = Task {
                assigned_bot_id: Some(bot.id),
                ..task("Arreglar el login", TaskState::InProgress)
            };
            s.insert_task(&t).unwrap();
            // La tabla de preguntas aún no tiene `audience`: se guarda a mano.
            let qid = Uuid::now_v7();
            s.conn
                .execute(
                    "INSERT INTO questions (id, bot_id, question, options, urgency, state,
                         created_at_ms, expires_at_ms, on_expiry, grantable)
                     VALUES (?1, ?2, '¿Sigo?', '[]', 'normal', 'pending', 1, 9, 'No', 0)",
                    params![qid.to_string(), bot.id.to_string()],
                )
                .unwrap();
            (bot, t, qid)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.get_task(t.id).unwrap().unwrap(), t);
        let old = s.get_question(q).unwrap().unwrap();
        assert_eq!(old.audience, QuestionAudience::Human);
        assert_eq!(old.question, "¿Sigo?");
        // La tabla nueva empieza vacía y se puede usar.
        assert!(s.list_dispatches(t.id).unwrap().is_empty());
        assert_eq!(s.next_attempt(t.id).unwrap(), 1);
    }

    fn dispatch(task: &Task, bot: BotId, attempt: u32) -> Dispatch {
        Dispatch {
            id: Uuid::now_v7(),
            task_id: task.id,
            bot_id: bot,
            dispatched_by: None,
            attempt,
            kind: DispatchKind::Work,
            state: DispatchState::Running,
            summary: None,
            next: None,
            turn_id: Some(Uuid::now_v7()),
            reminded: false,
            started_at_ms: now_ms(),
            ended_at_ms: None,
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        }
    }

    #[test]
    fn dispatches_settle_once_and_count_failures_in_a_row() {
        let tmp = tmp_dir("dispatches");
        let dir = tmp.path().to_path_buf();
        let (t, bot, first) = {
            let s = Store::open(&dir).unwrap();
            let bot = s.create_bot("Pixel", "fake").unwrap();
            let t = task("Arreglar el login", TaskState::InProgress);
            s.insert_task(&t).unwrap();
            let d = dispatch(&t, bot.id, s.next_attempt(t.id).unwrap());
            s.insert_dispatch(&d).unwrap();
            (t, bot, d)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.open_dispatch_of_bot(bot.id).unwrap(), Some(first.clone()));
        assert_eq!(s.open_dispatch_of_task(t.id).unwrap(), Some(first.clone()));
        assert_eq!(s.open_dispatches().unwrap(), vec![first.clone()]);
        // Un bot no puede tener dos intentos abiertos.
        let other = task("Otra", TaskState::InProgress);
        s.insert_task(&other).unwrap();
        assert!(s.insert_dispatch(&dispatch(&other, bot.id, 1)).is_err());
        // Se recuerda una sola vez.
        assert!(
            s.mark_dispatch_reminded(first.id)
                .unwrap()
                .unwrap()
                .reminded
        );
        assert_eq!(s.mark_dispatch_reminded(first.id).unwrap(), None);
        // Gana el primer cierre.
        let done = s
            .settle_dispatch(
                first.id,
                DispatchState::Failed,
                Some("No compila."),
                None,
                5,
            )
            .unwrap()
            .unwrap();
        assert_eq!(done.state, DispatchState::Failed);
        assert_eq!(done.ended_at_ms, Some(5));
        assert_eq!(
            s.settle_dispatch(first.id, DispatchState::Done, None, None, 6)
                .unwrap(),
            None
        );
        assert_eq!(s.open_dispatch_of_bot(bot.id).unwrap(), None);
        assert_eq!(s.dispatch_failures(t.id).unwrap(), 1);
        // Dos fallos seguidos (failed, missing); uno bloqueado los corta.
        let second = dispatch(&t, bot.id, s.next_attempt(t.id).unwrap());
        assert_eq!(second.attempt, 2);
        s.insert_dispatch(&second).unwrap();
        // El abierto no cuenta.
        assert_eq!(s.dispatch_failures(t.id).unwrap(), 1);
        s.settle_dispatch(second.id, DispatchState::Missing, None, None, 7)
            .unwrap();
        assert_eq!(s.dispatch_failures(t.id).unwrap(), 2);
        assert_eq!(s.reset_dispatch_failures(t.id).unwrap(), 2);
        assert_eq!(s.dispatch_failures(t.id).unwrap(), 0);
        let third = dispatch(&t, bot.id, 3);
        s.insert_dispatch(&third).unwrap();
        s.settle_dispatch(
            third.id,
            DispatchState::Blocked,
            Some("¿Qué API?"),
            Some("Decidir"),
            8,
        )
        .unwrap();
        assert_eq!(s.dispatch_failures(t.id).unwrap(), 0);
        let all = s.list_dispatches(t.id).unwrap();
        assert_eq!(all.iter().map(|d| d.attempt).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(all[2].next.as_deref(), Some("Decidir"));
        // Mismo número de intento en la misma tarea: no.
        assert!(s.insert_dispatch(&dispatch(&t, bot.id, 3)).is_err());
    }

    #[test]
    fn dispatch_replacement_and_resume_history_survive_reopening() {
        let dir = tmp_dir("dispatch-resume");
        let s = Store::open(dir.path()).unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        let previous_bot = s.create_bot("Vector", "fake").unwrap();
        let mut task = task("Saludo", TaskState::Assigned);
        task.assigned_bot_id = Some(bot.id);
        s.insert_task(&task).unwrap();
        let previous = dispatch(&task, previous_bot.id, 1);
        s.insert_dispatch(&previous).unwrap();
        let attempt = dispatch(&task, bot.id, 2);
        let channel = s.create_channel("Trabajo").unwrap();
        let message = Message {
            id: Uuid::now_v7(),
            channel_id: channel.id,
            author: Author::System,
            text: "Mensaje anterior".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        s.insert_message(&message).unwrap();

        assert!(
            s.insert_dispatch_with_message(&attempt, &message, &task, true, "Reasignada")
                .is_err()
        );
        assert_eq!(s.get_task(task.id).unwrap().as_ref(), Some(&task));
        assert_eq!(s.get_dispatch(previous.id).unwrap(), Some(previous.clone()));
        assert_eq!(s.get_dispatch(attempt.id).unwrap(), None);
        assert_eq!(s.get_message(message.id).unwrap().as_ref(), Some(&message));
        assert!(s.task_timeline(task.id, None, 10).unwrap().0.is_empty());

        let prompt = Message {
            id: Uuid::now_v7(),
            ..message
        };
        s.insert_dispatch_with_message(&attempt, &prompt, &task, true, "Reasignada")
            .unwrap();
        // Simula un corte justo después del commit, antes de publicar eventos.
        drop(s);
        let s = Store::open(dir.path()).unwrap();
        assert_eq!(
            s.get_task(task.id).unwrap().unwrap().state,
            TaskState::InProgress
        );
        assert_eq!(
            s.open_dispatch_of_task(task.id).unwrap(),
            Some(attempt.clone())
        );
        assert_eq!(
            s.get_dispatch(previous.id).unwrap().unwrap().state,
            DispatchState::Cancelled
        );
        assert_eq!(s.get_message(prompt.id).unwrap(), Some(prompt));
        let (history, _) = s.task_timeline(task.id, None, 10).unwrap();
        let [entry] = history.as_slice() else {
            panic!("se esperaba una transición: {history:?}");
        };
        assert_eq!(entry.turn_id, attempt.turn_id);
        assert_eq!(
            entry.item,
            TimelineItem::Task {
                title: task.title,
                state: TaskState::InProgress,
                from: Some(TaskState::Assigned),
            }
        );
    }

    #[test]
    fn review_dispatches_do_not_count_nor_shadow_the_work_one() {
        let tmp = tmp_dir("review-dispatches");
        let dir = tmp.path().to_path_buf();
        let s = Store::open(&dir).unwrap();
        let dev = s.create_bot("Pixel", "fake").unwrap();
        let revi = s.create_bot("Revi", "fake").unwrap();
        let t = task("Saludo", TaskState::InReview);
        s.insert_task(&t).unwrap();
        let work = dispatch(&t, dev.id, 1);
        s.insert_dispatch(&work).unwrap();
        s.settle_dispatch(work.id, DispatchState::Failed, None, None, 5)
            .unwrap();
        let review = Dispatch {
            kind: DispatchKind::Review,
            ..dispatch(&t, revi.id, 2)
        };
        s.insert_dispatch(&review).unwrap();
        // El de revisión no es «el intento de la tarea», pero sí uno de sus abiertos.
        assert_eq!(s.open_dispatch_of_task(t.id).unwrap(), None);
        assert_eq!(
            s.open_dispatches_of_task(t.id).unwrap(),
            std::slice::from_ref(&review)
        );
        assert_eq!(
            s.open_dispatch_of_bot(revi.id).unwrap().unwrap().kind,
            DispatchKind::Review
        );
        // Una revisión sin informe no es un fallo de la tarea ni corta la racha.
        s.settle_dispatch(review.id, DispatchState::Missing, None, None, 6)
            .unwrap();
        assert_eq!(s.dispatch_failures(t.id).unwrap(), 1);
        let all = s.list_dispatches(t.id).unwrap();
        assert_eq!(
            all.iter().map(|d| d.kind).collect::<Vec<_>>(),
            [DispatchKind::Work, DispatchKind::Review]
        );
    }

    #[test]
    fn migration_0014_keeps_existing_data() {
        // Base de datos en la versión 13 con un bot y una tarea con PR.
        let tmp = tmp_dir("v13");
        let dir = tmp.path().to_path_buf();
        let (bot, task) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, 13).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), 13);
            let bot = s.create_bot("Pixel", "claude").unwrap();
            let task = Task {
                id: Uuid::now_v7(),
                title: "Saludo".into(),
                description: Some("Detalle".into()),
                state: TaskState::PrOpen,
                repo: Some("equipo/proyecto".into()),
                issue_number: Some(2),
                assigned_bot_id: Some(bot.id),
                worktree_path: None,
                branch: Some("bot/saludo".into()),
                pr_number: Some(7),
                head_sha: Some("cabeza".into()),
                created_by_bot_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
                waiting_for_check: None,
                note: None,
            };
            s.insert_task(&task).unwrap();
            (bot, task)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.get_task(task.id).unwrap().unwrap(), task);
        // La tabla nueva empieza vacía y se puede usar.
        assert_eq!(s.count_pr_feedback(task.id, "ci").unwrap(), 0);
        assert!(s.note_pr_feedback(task.id, "ci:cabeza", "ci").unwrap());
        assert_eq!(s.count_pr_feedback(task.id, "ci").unwrap(), 1);
        drop(s);
    }

    /// Inserta un mensaje en una base anterior a la migración de identidad.
    pub(super) fn insert_legacy_message(s: &Store, m: &Message) {
        let (kind, bot_id) = match &m.author {
            Author::Human => ("human", None),
            Author::System => ("system", None),
            Author::Bot { bot_id } => ("bot", Some(bot_id.to_string())),
        };
        s.conn.execute(
            "INSERT INTO messages (id, channel_id, author_kind, bot_id, text, in_reply_to, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![m.id.to_string(), m.channel_id.to_string(), kind, bot_id, m.text,
                m.in_reply_to.map(|id| id.to_string()), m.created_at_ms],
        ).unwrap();
    }

    fn say(s: &Store, ch: ChannelId, author: Author, text: &str) -> MessageId {
        let m = Message {
            id: Uuid::now_v7(),
            channel_id: ch,
            author,
            text: text.into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: now_ms(),
            attachments: vec![],
        };
        if s.schema_version().unwrap() < 64 {
            insert_legacy_message(s, &m);
        } else {
            s.insert_message(&m).unwrap();
        }
        m.id
    }

    #[test]
    fn attention_dismissals_are_kept_once_and_expire() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.attention_dismissals().unwrap().is_empty());
        assert!(s.dismiss_attention("pr_ready:t:abc", 1_000).unwrap());
        assert!(!s.dismiss_attention("pr_ready:t:abc", 2_000).unwrap());
        assert!(s.dismiss_attention("pr_ready:t:def", 3_000).unwrap());
        let all = s.attention_dismissals().unwrap();
        assert!(all.contains("pr_ready:t:abc") && all.contains("pr_ready:t:def"));
        // Pasado el plazo, las viejas se olvidan al quitar otra.
        s.dismiss_attention("pr_ready:u:123", 3_000 + DISMISSAL_TTL_MS)
            .unwrap();
        let all = s.attention_dismissals().unwrap();
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(!all.contains("pr_ready:t:abc"));
    }

    #[test]
    fn attention_dismissals_can_be_restored_by_exact_key() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.dismiss_attention("task_failed:t:1", 10).unwrap());
        assert_eq!(
            s.restore_attention(&["task_failed:t:1".into(), "unknown".into()])
                .unwrap(),
            ["task_failed:t:1"]
        );
        assert!(s.attention_dismissals().unwrap().is_empty());
    }

    #[test]
    fn read_marks_count_bot_messages_and_never_go_back() {
        let s = Store::open_in_memory().unwrap();
        let ch = s
            .find_channel("general")
            .unwrap()
            .unwrap_or_else(|| s.create_channel("general").unwrap());
        let other = s.create_channel("diseno").unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        let by_bot = || Author::Bot { bot_id: bot.id };
        // Sin marca cuentan todos los de bots y del sistema; los de la persona, no.
        say(&s, ch.id, Author::Human, "hola");
        let first = say(&s, ch.id, by_bot(), "uno");
        say(&s, ch.id, Author::System, "aviso");
        say(&s, other.id, by_bot(), "otro canal");
        let u = s.channel_unread(ch.id).unwrap();
        assert_eq!((u.unread, u.last_read), (2, None));
        let all = s.unread_counts().unwrap();
        let of = |id: ChannelId| all.iter().find(|u| u.channel_id == id).unwrap().unread;
        assert_eq!((of(ch.id), of(other.id)), (2, 1));

        // Hasta un mensaje concreto.
        let (u, changed) = s.mark_read(ch.id, Some(first), 10).unwrap();
        assert!(changed);
        assert_eq!((u.unread, u.last_read), (1, Some(first)));
        // Hasta el final.
        let (u, changed) = s.mark_read(ch.id, None, 11).unwrap();
        assert!(changed && u.unread == 0);
        let last = u.last_read;
        // No retrocede.
        let (u, changed) = s.mark_read(ch.id, Some(first), 12).unwrap();
        assert!(!changed);
        assert_eq!((u.unread, u.last_read), (0, last));
        // Un mensaje de otro canal no vale como marca.
        let foreign = say(&s, other.id, by_bot(), "más");
        assert!(matches!(
            s.mark_read(ch.id, Some(foreign), 13),
            Err(StoreError::Conflict(_))
        ));
        // Un canal vacío no tiene marca ni no leídos.
        let empty = s.create_channel("vacio").unwrap();
        let (u, changed) = s.mark_read(empty.id, None, 14).unwrap();
        assert!(!changed);
        assert_eq!((u.unread, u.last_read), (0, None));
        // Los mensajes nuevos de bots vuelven a contar.
        say(&s, ch.id, by_bot(), "dos");
        say(&s, ch.id, Author::Human, "gracias");
        assert_eq!(s.channel_unread(ch.id).unwrap().unread, 1);
    }

    #[test]
    fn read_marks_migration_marks_existing_history_as_read() {
        let tmp = tmp_dir("marcas");
        let dir = tmp.path().to_path_buf();
        let version = migrations::version_with("CREATE TABLE read_marks");
        let (ch, last) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, version - 1).unwrap();
            let s = Store::raw(conn);
            let ch = s.create_channel("general").unwrap();
            let bot = s.create_bot("Pixel", "fake").unwrap();
            say(&s, ch.id, Author::Bot { bot_id: bot.id }, "viejo");
            let last = say(&s, ch.id, Author::Bot { bot_id: bot.id }, "viejo 2");
            (ch, last)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        let u = s.channel_unread(ch.id).unwrap();
        assert_eq!((u.unread, u.last_read), (0, Some(last)));
        assert_eq!(s.get_message(last).unwrap().unwrap().recipient_bot_id, None);
        drop(s);
    }

    #[test]
    fn migration_0016_keeps_existing_data() {
        // Base de datos en la versión 15 (la de antes de las rutinas) con un bot y una tarea.
        let tmp = tmp_dir("v15");
        let dir = tmp.path().to_path_buf();
        let (bot, task) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, 15).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), 15);
            let bot = s.create_bot("Pixel", "claude").unwrap();
            let task = Task {
                id: Uuid::now_v7(),
                title: "Saludo".into(),
                description: None,
                state: TaskState::PrOpen,
                repo: Some("equipo/proyecto".into()),
                issue_number: Some(2),
                assigned_bot_id: Some(bot.id),
                worktree_path: None,
                branch: Some("bot/saludo".into()),
                pr_number: Some(7),
                head_sha: Some("cabeza".into()),
                created_by_bot_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
                waiting_for_check: None,
                note: None,
            };
            s.insert_task(&task).unwrap();
            assert!(s.note_pr_feedback(task.id, "ci:cabeza", "ci").unwrap());
            (bot, task)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.get_task(task.id).unwrap().unwrap(), task);
        assert_eq!(s.count_pr_feedback(task.id, "ci").unwrap(), 1);
        // Las tablas nuevas empiezan vacías y se pueden usar.
        assert!(s.list_routines(None).unwrap().is_empty());
        assert_eq!(s.next_routine_due().unwrap(), None);
        let routine = sample_routine(bot.id, Some(50));
        s.save_routine(&routine).unwrap();
        assert_eq!(s.get_routine(routine.id).unwrap().unwrap(), routine);
        drop(s);
    }

    fn diff_note(task: TaskId, line: u32, at: i64) -> DiffNote {
        DiffNote {
            id: Uuid::now_v7(),
            task_id: task,
            path: "src/a.rs".into(),
            line,
            side: DiffSide::New,
            body: format!("Nota {line}"),
            line_text: "let x = 1;".into(),
            commit_sha: "cabeza".into(),
            diff_id: "arbol".into(),
            created_at_ms: at,
            sent_at_ms: None,
            outdated: false,
        }
    }

    #[test]
    fn diff_notes_crud_and_sent() {
        let s = Store::open_in_memory().unwrap();
        let t = task("Notas", TaskState::InProgress);
        s.insert_task(&t).unwrap();
        let a = diff_note(t.id, 3, 1);
        let mut b = diff_note(t.id, 9, 2);
        b.side = DiffSide::Old;
        s.insert_diff_note(&b).unwrap();
        s.insert_diff_note(&a).unwrap();
        assert_eq!(s.get_diff_note(b.id).unwrap().unwrap(), b);
        // En orden de creación.
        assert_eq!(
            s.list_diff_notes(t.id, false).unwrap(),
            vec![a.clone(), b.clone()]
        );
        assert_eq!(s.mark_diff_notes_sent(&[a.id], 50).unwrap(), 1);
        // Ya enviada: no se vuelve a marcar.
        assert_eq!(s.mark_diff_notes_sent(&[a.id], 60).unwrap(), 0);
        let pending = s.list_diff_notes(t.id, true).unwrap();
        assert_eq!(pending, vec![b.clone()]);
        let all = s.list_diff_notes(t.id, false).unwrap();
        assert_eq!(all[0].sent_at_ms, Some(50));
        assert!(s.delete_diff_note(b.id).unwrap());
        assert!(!s.delete_diff_note(b.id).unwrap());
        assert!(s.list_diff_notes(t.id, true).unwrap().is_empty());
        assert!(s.list_diff_notes(Uuid::now_v7(), false).unwrap().is_empty());
    }

    #[test]
    fn migration_0017_keeps_existing_data() {
        // Base de datos en la versión 16 (la de antes de las notas) con un bot, una tarea y una
        // rutina.
        let tmp = tmp_dir("v16");
        let dir = tmp.path().to_path_buf();
        let (bot, task, routine) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, 16).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), 16);
            let bot = s.create_bot("Pixel", "claude").unwrap();
            let mut task = task("Saludo", TaskState::PrOpen);
            task.assigned_bot_id = Some(bot.id);
            s.insert_task(&task).unwrap();
            let routine = sample_routine(bot.id, Some(50));
            // Con las columnas de la 16 (las de #348–#352 llegan en la 0023), y una ejecución
            // que la reconstrucción de `routine_runs` tiene que conservar.
            s.conn
                .execute(
                    "INSERT INTO routines (id, bot_id, name, instruction, trigger, precheck, \
                     enabled, catch_up, next_run_ms, created_at_ms, updated_at_ms) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1, 50, 1, 1)",
                    params![
                        routine.id.to_string(),
                        bot.id.to_string(),
                        routine.name,
                        routine.instruction,
                        serde_json::to_string(&routine.trigger).unwrap(),
                        serde_json::to_string(&routine.precheck).unwrap(),
                    ],
                )
                .unwrap();
            s.conn
                .execute(
                    "INSERT INTO routine_runs (id, routine_id, bot_id, reason, status, \
                     started_at_ms) VALUES ('r1', ?1, ?2, 'schedule', 'ok', 7)",
                    params![routine.id.to_string(), bot.id.to_string()],
                )
                .unwrap();
            (bot, task, routine)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.get_task(task.id).unwrap().unwrap(), task);
        assert_eq!(s.get_routine(routine.id).unwrap().unwrap(), routine);
        let runs: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM routine_runs WHERE report IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(runs, 1);
        // La tabla nueva empieza vacía y se puede usar.
        assert!(s.list_diff_notes(task.id, false).unwrap().is_empty());
        let n = diff_note(task.id, 1, 5);
        s.insert_diff_note(&n).unwrap();
        assert_eq!(s.list_diff_notes(task.id, true).unwrap(), vec![n]);
        drop(s);
    }

    fn approval(task: TaskId, sha: &str, outcome: MergeOutcomeKind, at: i64) -> MergeApproval {
        MergeApproval {
            id: Uuid::now_v7(),
            task_id: task,
            repo: "equipo/proyecto".into(),
            pr_number: 7,
            head_sha: sha.into(),
            approved_by: "omabot-cli 0.0.1".into(),
            outcome,
            detail: (outcome == MergeOutcomeKind::Refused).then(|| "cabecera movida".into()),
            created_at_ms: at,
        }
    }

    #[test]
    fn merge_requests_follow_the_head_and_approvals_are_kept() {
        let s = Store::open_in_memory().unwrap();
        let t = task("Saludo", TaskState::PrOpen);
        s.insert_task(&t).unwrap();
        assert_eq!(s.latest_merge_request(t.id).unwrap(), None);
        // Nueva para la cabecera a1; repetir no la duplica.
        assert!(s.open_merge_request(t.id, 7, "a1", 10).unwrap());
        assert!(!s.open_merge_request(t.id, 7, "a1", 11).unwrap());
        let msg = Uuid::now_v7();
        assert!(s.set_merge_request_summary(t.id, "a1", msg).unwrap());
        let r = s.open_merge_request_of(t.id).unwrap().unwrap();
        assert_eq!(
            (r.head_sha.as_str(), r.state),
            ("a1", MergeRequestState::Open)
        );
        assert_eq!(r.summary_message_id, Some(msg));
        // Un commit nuevo: la de a2 se abre y la de a1 queda invalidada.
        assert!(s.open_merge_request(t.id, 7, "a2", 20).unwrap());
        let r = s.latest_merge_request(t.id).unwrap().unwrap();
        assert_eq!(
            (r.head_sha.as_str(), r.state),
            ("a2", MergeRequestState::Open)
        );
        assert_eq!(
            s.invalidate_merge_requests(t.id, Some("a2"), 21).unwrap(),
            0
        );
        assert_eq!(s.invalidate_merge_requests(t.id, None, 22).unwrap(), 1);
        assert_eq!(s.open_merge_request_of(t.id).unwrap(), None);
        // Una cabecera invalidada no se reabre sola.
        assert!(!s.open_merge_request(t.id, 7, "a2", 23).unwrap());
        // Aprobar la marca (o la crea).
        s.approve_merge_request(t.id, 7, "a3", 30).unwrap();
        let r = s.latest_merge_request(t.id).unwrap().unwrap();
        assert_eq!(
            (r.head_sha.as_str(), r.state),
            ("a3", MergeRequestState::Approved)
        );
        // Auditoría: del más nuevo al más antiguo.
        let a = approval(t.id, "a1", MergeOutcomeKind::Refused, 40);
        let b = approval(t.id, "a3", MergeOutcomeKind::Merged, 50);
        s.insert_merge_approval(&a).unwrap();
        s.insert_merge_approval(&b).unwrap();
        assert_eq!(s.list_merge_approvals(t.id).unwrap(), vec![b, a]);
        assert!(s.list_merge_approvals(Uuid::now_v7()).unwrap().is_empty());
    }

    #[test]
    fn migration_0018_keeps_existing_data() {
        // Base de datos en la versión 17 (la de antes de las aprobaciones de merge) con un bot,
        // una tarea con PR y una nota del diff.
        let tmp = tmp_dir("v17");
        let dir = tmp.path().to_path_buf();
        let (bot, task, note) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, 17).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), 17);
            let bot = s.create_bot("Pixel", "claude").unwrap();
            let mut task = task("Saludo", TaskState::AwaitingMerge);
            task.assigned_bot_id = Some(bot.id);
            task.pr_number = Some(7);
            task.head_sha = Some("cabeza".into());
            s.insert_task(&task).unwrap();
            let note = diff_note(task.id, 1, 5);
            s.insert_diff_note(&note).unwrap();
            (bot, task, note)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.get_task(task.id).unwrap().unwrap(), task);
        assert_eq!(s.list_diff_notes(task.id, false).unwrap(), vec![note]);
        // Las tablas nuevas empiezan vacías y se pueden usar.
        assert_eq!(s.latest_merge_request(task.id).unwrap(), None);
        assert!(s.list_merge_approvals(task.id).unwrap().is_empty());
        assert!(s.open_merge_request(task.id, 7, "cabeza", 1).unwrap());
        let a = approval(task.id, "cabeza", MergeOutcomeKind::Merged, 2);
        s.insert_merge_approval(&a).unwrap();
        assert_eq!(s.list_merge_approvals(task.id).unwrap(), vec![a]);
        drop(s);
    }

    #[test]
    fn migration_0040_keeps_personal_config_for_existing_bots_only() {
        let before = migrations::version_with("ADD COLUMN personal_config") - 1;
        let tmp = tmp_dir("v-opciones-motor");
        let dir = tmp.path().to_path_buf();
        let old = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            crate::search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, before).unwrap();
            let s = Store::raw(conn);
            s.create_bot("Antiguo", "claude").unwrap()
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        // El bot de antes sigue cargando la configuración personal (#372), sin esfuerzo.
        let got = s.get_bot(old.id).unwrap().unwrap();
        assert!(got.personal_config);
        assert_eq!(got.effort, None);
        // Uno nuevo nace aislado; se puede encender y poner esfuerzo al crear o al editar.
        let new = s.create_bot("Nuevo", "claude").unwrap();
        assert!(!new.personal_config);
        assert_eq!(s.get_bot(new.id).unwrap().unwrap(), new);
        let spec = BotSpec {
            effort: Some("high".into()),
            personal_config: Some(true),
            ..BotSpec::new("Con opciones")
        };
        let b = s.insert_bot(&spec, None).unwrap();
        assert_eq!(s.get_bot(b.id).unwrap().unwrap(), b);
        assert_eq!(
            (b.effort.as_deref(), b.personal_config),
            (Some("high"), true)
        );
        // Al editar, `None` no toca y `Some("")` quita el esfuerzo.
        let keep = BotSpec {
            effort: None,
            personal_config: None,
            ..BotSpec::from(&b)
        };
        let b2 = s.update_bot(b.id, &keep).unwrap().unwrap();
        assert_eq!(
            (b2.effort.as_deref(), b2.personal_config),
            (Some("high"), true)
        );
        let clear = BotSpec {
            effort: Some(String::new()),
            personal_config: Some(false),
            ..BotSpec::from(&b)
        };
        let b3 = s.update_bot(b.id, &clear).unwrap().unwrap();
        assert_eq!((b3.effort, b3.personal_config), (None, false));
        // Las sesiones de un motor se olvidan solo en ese bot y esos motores.
        let ch = s.create_channel("pruebas").unwrap();
        s.set_engine_session(b.id, ch.id, "claude", "s1").unwrap();
        s.set_engine_session(b.id, ch.id, "fake", "s2").unwrap();
        s.set_engine_session(new.id, ch.id, "claude", "s3").unwrap();
        assert_eq!(
            s.clear_bot_engine_sessions(b.id, &["claude", "codex"])
                .unwrap(),
            1
        );
        assert_eq!(s.engine_session(b.id, ch.id, "claude").unwrap(), None);
        assert_eq!(
            s.engine_session(b.id, ch.id, "fake").unwrap().as_deref(),
            Some("s2")
        );
        assert_eq!(
            s.engine_session(new.id, ch.id, "claude")
                .unwrap()
                .as_deref(),
            Some("s3")
        );
        drop(s);
    }

    #[test]
    fn migration_0020_keeps_existing_data() {
        // Base de datos en la versión de antes de los permisos con un bot y dos
        // versiones de su configuración.
        let before = migrations::version_with("ALTER TABLE bots ADD COLUMN permissions") - 1;
        let tmp = tmp_dir("v19");
        let dir = tmp.path().to_path_buf();
        let (bot, versions) = {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            migrations::apply_until(&mut conn, before).unwrap();
            let s = Store::raw(conn);
            assert_eq!(s.schema_version().unwrap(), before);
            let bot = s.create_bot("Pixel", "claude").unwrap();
            let config = |soul: &str| BotConfig {
                engine: "claude".into(),
                soul: soul.into(),
                ..BotConfig::default()
            };
            let v1 = s
                .insert_bot_version(
                    bot.id,
                    &config("uno"),
                    BotVersionSource::Initial,
                    None,
                    None,
                )
                .unwrap();
            let v2 = s
                .insert_bot_version(bot.id, &config("dos"), BotVersionSource::Manual, None, None)
                .unwrap();
            (bot, vec![v2, v1])
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        assert_eq!(
            s.get_bot(bot.id).unwrap().unwrap(),
            upgraded_plain_bot(&bot)
        );
        assert_eq!(s.list_bot_versions(bot.id, 10).unwrap(), versions);
        // Sin reglas al principio; se guardan en orden y en el historial cabe `approval`.
        assert!(s.bot_permissions(bot.id).unwrap().is_empty());
        let rules = vec![
            PermissionRule::parse(omabot_proto::PermissionEffect::Deny, "Bash(rm*)").unwrap(),
            PermissionRule::parse(omabot_proto::PermissionEffect::Allow, "Edit(src/**)").unwrap(),
        ];
        assert!(s.set_bot_permissions(bot.id, &rules).unwrap());
        assert_eq!(s.bot_permissions(bot.id).unwrap(), rules);
        assert!(!s.set_bot_permissions(Uuid::now_v7(), &rules).unwrap());
        // Respaldo (#40): vacío al principio, y lo que se guarda.
        assert_eq!(s.bot_fallback(bot.id).unwrap(), FallbackConfig::default());
        let fallback = FallbackConfig {
            engines: vec!["codex".into(), "ollama:qwen3:8b".into()],
            wait_for_reset: true,
            quota_only: false,
        };
        assert!(s.set_bot_fallback(bot.id, &fallback).unwrap());
        assert_eq!(s.bot_fallback(bot.id).unwrap(), fallback);
        assert!(!s.set_bot_fallback(Uuid::now_v7(), &fallback).unwrap());
        let config = BotConfig {
            permissions: rules.clone(),
            ..versions[0].config.clone()
        };
        let v3 = s
            .insert_bot_version(bot.id, &config, BotVersionSource::Approval, None, None)
            .unwrap();
        assert_eq!(v3.version.version, 3);
        assert_eq!(s.latest_bot_version(bot.id).unwrap(), Some(v3));
        drop(s);
    }

    fn sample_routine(bot: BotId, next: Option<i64>) -> Routine {
        Routine {
            max_runs: None,
            engine: None,
            model: None,
            tools: None,
            approved_hash: None,
            id: Uuid::now_v7(),
            bot_id: bot,
            name: "Triaje".into(),
            instruction: "Mira las issues nuevas.".into(),
            trigger: omabot_proto::RoutineTrigger::Cron {
                expr: "0 9 * * *".into(),
                tz: Some("Europe/Madrid".into()),
            },
            precheck: Some(omabot_proto::Precheck::OpenIssues {
                repo: None,
                labels: vec!["triaje".into()],
            }),
            enabled: true,
            catch_up: true,
            created_by: None,
            proposal_id: None,
            next_run_ms: next,
            last_run_ms: None,
            last_status: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            session: RoutineSession::Continue,
            until_ms: None,
            fail_streak: 0,
        }
    }

    #[test]
    fn schedule_write_requires_the_definition_version_and_existing_row() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        let routine = sample_routine(bot.id, Some(100));
        s.save_routine(&routine).unwrap();
        assert!(
            s.set_routine_schedule(routine.id, routine.updated_at_ms, Some(200), true)
                .unwrap()
        );

        let mut edited = s.get_routine(routine.id).unwrap().unwrap();
        edited.updated_at_ms += 1;
        edited.instruction = "Nueva definición".into();
        edited.next_run_ms = Some(300);
        s.save_routine(&edited).unwrap();
        assert!(
            !s.set_routine_schedule(routine.id, routine.updated_at_ms, None, false)
                .unwrap()
        );
        assert_eq!(s.get_routine(routine.id).unwrap(), Some(edited));

        assert!(s.delete_routine(routine.id).unwrap());
        assert!(
            !s.set_routine_schedule(routine.id, routine.updated_at_ms + 1, None, false)
                .unwrap()
        );
    }

    /// #348–#352: racha de fallos, huella de la precomprobación, informe anterior y campos
    /// nuevos que sobreviven a guardar la rutina otra vez.
    #[test]
    fn routine_streak_baseline_and_last_report() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        let mut r = sample_routine(bot.id, Some(100));
        r.session = RoutineSession::Fresh;
        r.until_ms = Some(5_000);
        s.save_routine(&r).unwrap();
        let got = s.get_routine(r.id).unwrap().unwrap();
        assert_eq!(got.session, RoutineSession::Fresh);
        assert_eq!(got.until_ms, Some(5_000));

        assert_eq!(
            s.bump_routine_streak(r.id, RoutineRunStatus::Failed)
                .unwrap(),
            1
        );
        assert_eq!(
            s.bump_routine_streak(r.id, RoutineRunStatus::Failed)
                .unwrap(),
            2
        );
        // Lo saltado no cuenta; lo que acaba bien (también en silencio) la pone a cero.
        assert_eq!(
            s.bump_routine_streak(r.id, RoutineRunStatus::SkippedUnchanged)
                .unwrap(),
            2
        );
        assert_eq!(
            s.bump_routine_streak(r.id, RoutineRunStatus::Silent)
                .unwrap(),
            0
        );

        assert_eq!(s.routine_baseline(r.id).unwrap(), None);
        s.set_routine_baseline(r.id, Some(("abc", "salida")))
            .unwrap();
        // Guardar la definición otra vez no pisa la huella (ni borra el historial).
        let run = RoutineRun {
            engine: None,
            model: None,
            id: Uuid::now_v7(),
            routine_id: r.id,
            bot_id: bot.id,
            reason: RunReason::Schedule,
            status: RoutineRunStatus::Ok,
            event_key: None,
            turn_id: None,
            note: None,
            started_at_ms: 10,
            ended_at_ms: Some(11),
            report: Some("Todo en orden: 3 issues.".into()),
        };
        s.save_routine_run(&run).unwrap();
        s.save_routine_run(&RoutineRun {
            id: Uuid::now_v7(),
            status: RoutineRunStatus::Silent,
            started_at_ms: 20,
            report: None,
            ..run.clone()
        })
        .unwrap();
        s.save_routine(&got).unwrap();
        // Al reiniciar (#332) solo se interrumpe lo que seguía en marcha: `silent` y
        // `skipped_unchanged` ya están cerradas.
        s.save_routine_run(&RoutineRun {
            id: Uuid::now_v7(),
            status: RoutineRunStatus::SkippedUnchanged,
            started_at_ms: 15,
            report: None,
            ..run.clone()
        })
        .unwrap();
        assert!(s.interrupt_routine_runs(99).unwrap().is_empty());
        assert_eq!(
            s.routine_baseline(r.id).unwrap(),
            Some(("abc".into(), "salida".into()))
        );
        assert_eq!(s.list_routine_runs(r.id, 10).unwrap().len(), 3);
        // El informe es el último que hubo, aunque después haya ejecuciones en silencio.
        assert_eq!(
            s.last_routine_report(r.id).unwrap(),
            Some((10, "Todo en orden: 3 issues.".into()))
        );
        s.set_routine_baseline(r.id, None).unwrap();
        assert_eq!(s.routine_baseline(r.id).unwrap(), None);
    }

    #[test]
    fn routines_runs_proposals_and_event_keys() {
        let s = Store::open_in_memory().unwrap();
        let bot = s.create_bot("Pixel", "fake").unwrap();
        let a = sample_routine(bot.id, Some(100));
        let mut b = sample_routine(bot.id, Some(50));
        b.enabled = false;
        let c = sample_routine(bot.id, Some(80));
        for r in [&a, &b, &c] {
            s.save_routine(r).unwrap();
        }
        // Solo las activas vencen, por orden de vencimiento.
        let due: Vec<_> = s.due_routines(100).unwrap().iter().map(|r| r.id).collect();
        assert_eq!(due, vec![c.id, a.id]);
        assert!(s.due_routines(79).unwrap().is_empty());
        assert_eq!(s.next_routine_due().unwrap(), Some(80));
        assert_eq!(s.list_routines(Some(bot.id)).unwrap().len(), 3);

        let run = |status, started| RoutineRun {
            engine: None,
            model: None,
            id: Uuid::now_v7(),
            routine_id: a.id,
            bot_id: bot.id,
            reason: RunReason::Schedule,
            status,
            event_key: None,
            turn_id: None,
            note: None,
            started_at_ms: started,
            ended_at_ms: None,
            report: None,
        };
        let old = run(RoutineRunStatus::Ok, 1);
        let live = run(RoutineRunStatus::Running, 2);
        s.save_routine_run(&old).unwrap();
        s.save_routine_run(&live).unwrap();
        let interrupted = s.interrupt_routine_runs(9).unwrap();
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].id, live.id);
        assert_eq!(interrupted[0].status, RoutineRunStatus::Interrupted);
        let runs = s.list_routine_runs(a.id, 10).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].id, live.id);
        assert_eq!(runs[0].status, RoutineRunStatus::Interrupted);
        assert_eq!(runs[0].ended_at_ms, Some(9));
        assert_eq!(s.list_routine_runs(a.id, 1).unwrap().len(), 1);
        assert!(s.delete_routine(a.id).unwrap());
        assert!(s.list_routine_runs(a.id, 10).unwrap().is_empty());
        assert!(!s.delete_routine(a.id).unwrap());

        assert!(s.note_routine_event("ci:x", 10).unwrap());
        assert!(!s.note_routine_event("ci:x", 11).unwrap());
        assert_eq!(s.prune_routine_events(11).unwrap(), 1);
        assert!(s.note_routine_event("ci:x", 12).unwrap());

        let p = RoutineProposal {
            replaces: None,
            base: None,
            changes: Vec::new(),
            id: Uuid::now_v7(),
            proposed_by: bot.id,
            reason: "Para no olvidarlo.".into(),
            spec: c.spec(),
            state: BotProposalState::Pending,
            routine_id: None,
            created_at_ms: 1,
            decided_at_ms: None,
        };
        s.insert_routine_proposal(&p).unwrap();
        assert_eq!(s.pending_routine_proposals(bot.id).unwrap(), 1);
        assert_eq!(s.list_routine_proposals(true).unwrap(), vec![p.clone()]);
        let decided = s
            .decide_routine_proposal(p.id, BotProposalState::Accepted, Some(c.id))
            .unwrap()
            .unwrap();
        assert_eq!(decided.routine_id, Some(c.id));
        assert!(
            s.decide_routine_proposal(p.id, BotProposalState::Rejected, None)
                .unwrap()
                .is_none()
        );
        assert_eq!(s.pending_routine_proposals(bot.id).unwrap(), 0);
        assert_eq!(s.list_routine_proposals(false).unwrap().len(), 1);
    }

    #[test]
    fn bot_versions_are_numbered_per_bot() {
        let s = Store::open_in_memory().unwrap();
        let a = s.create_bot("A", "fake").unwrap();
        let b = s.create_bot("B", "fake").unwrap();
        let config = |instructions: &str| BotConfig {
            engine: "fake".into(),
            instructions: instructions.into(),
            ..BotConfig::default()
        };
        let v1 = s
            .insert_bot_version(a.id, &config("uno"), BotVersionSource::Initial, None, None)
            .unwrap();
        let v2 = s
            .insert_bot_version(a.id, &config("dos"), BotVersionSource::Manual, None, None)
            .unwrap();
        let v3 = s
            .insert_bot_version(
                a.id,
                &config("uno"),
                BotVersionSource::Revert,
                None,
                Some(1),
            )
            .unwrap();
        let b1 = s
            .insert_bot_version(b.id, &config("otro"), BotVersionSource::Initial, None, None)
            .unwrap();
        assert_eq!(
            [v1.version.version, v2.version.version, v3.version.version],
            [1, 2, 3]
        );
        assert_eq!(b1.version.version, 1);
        assert_eq!(s.latest_bot_version(a.id).unwrap(), Some(v3.clone()));
        assert_eq!(
            s.list_bot_versions(a.id, 10).unwrap(),
            vec![v3.clone(), v2.clone(), v1.clone()]
        );
        assert_eq!(s.list_bot_versions(a.id, 2).unwrap(), vec![v3, v2.clone()]);
        assert_eq!(s.get_bot_version(a.id, 2).unwrap(), Some(v2));
        assert_eq!(s.get_bot_version(a.id, 9).unwrap(), None);
    }

    #[test]
    fn bot_proposals_survive_reopen_and_are_decided_once() {
        let tmp = tmp_dir("bot-proposals");
        let dir = tmp.path().to_path_buf();
        let (target, p) = {
            let s = Store::open(&dir).unwrap();
            let coordi = s.create_bot("Coordi", "fake").unwrap();
            let target = s.create_bot("Pixel", "fake").unwrap();
            let before = BotConfig {
                engine: "fake".into(),
                ..BotConfig::default()
            };
            let after = BotConfig {
                capabilities: vec!["dev".into()],
                ..before.clone()
            };
            let p = StoredBotProposal {
                proposal: BotProposal {
                    id: Uuid::now_v7(),
                    bot_id: target.id,
                    proposed_by: coordi.id,
                    reason: "Va a programar.".into(),
                    state: BotProposalState::Pending,
                    base_version: Some(1),
                    applied_version: None,
                    created_at_ms: now_ms(),
                    decided_at_ms: None,
                    changes: vec![],
                },
                before,
                after,
            };
            s.insert_bot_proposal(&p).unwrap();
            (target, p)
        };
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.list_bot_proposals(true, None).unwrap(), vec![p.clone()]);
        assert_eq!(
            s.list_bot_proposals(true, Some(target.id)).unwrap(),
            vec![p.clone()]
        );
        assert!(
            s.list_bot_proposals(true, Some(Uuid::now_v7()))
                .unwrap()
                .is_empty()
        );
        let id = p.proposal.id;
        let accepted = s
            .decide_bot_proposal(id, BotProposalState::Accepted, Some(2))
            .unwrap()
            .unwrap();
        assert_eq!(accepted.proposal.state, BotProposalState::Accepted);
        assert_eq!(accepted.proposal.applied_version, Some(2));
        assert!(accepted.proposal.decided_at_ms.is_some());
        assert_eq!(accepted.after, p.after);
        assert_eq!(
            s.decide_bot_proposal(id, BotProposalState::Rejected, None)
                .unwrap(),
            None
        );
        assert!(s.list_bot_proposals(true, None).unwrap().is_empty());
        assert_eq!(s.list_bot_proposals(false, None).unwrap(), vec![accepted]);
    }

    #[test]
    fn each_task_has_its_engine_session_and_new_conversations_forget_it() {
        let s = Store::open_in_memory().unwrap();
        let ch = s.create_channel("general").unwrap();
        let bot = s.insert_bot(&BotSpec::new("Trazo"), Some(ch.id)).unwrap();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let get = |engine: &str, task, scope: &str| {
            s.task_session(bot.id, ch.id, engine, task, scope).unwrap()
        };
        let put = || {
            for (task, id) in [(Some(a), "sa"), (Some(b), "sb"), (None, "sc")] {
                s.set_task_session(bot.id, ch.id, "claude", task, "raiz", id)
                    .unwrap();
            }
            s.set_task_session(bot.id, ch.id, "codex", Some(a), "raiz", "x")
                .unwrap();
        };
        put();
        assert_eq!(get("claude", Some(a), "raiz").as_deref(), Some("sa"));
        assert_eq!(get("claude", None, "raiz").as_deref(), Some("sc"));
        // Con otra carpeta u otro modo de escritura no se retoma.
        assert_eq!(get("claude", Some(a), "otra"), None);
        assert_eq!(s.forget_task_sessions(a).unwrap(), 2);
        assert_eq!(get("claude", Some(a), "raiz"), None);
        assert_eq!(get("claude", Some(b), "raiz").as_deref(), Some("sb"));

        put();
        s.clear_bot_engine_sessions(bot.id, &["codex"]).unwrap();
        assert_eq!(get("codex", Some(a), "raiz"), None);
        assert_eq!(get("claude", Some(a), "raiz").as_deref(), Some("sa"));

        // Olvidar una sesión concreta (compactar) no toca las de las demás tareas.
        s.set_engine_session(bot.id, ch.id, "claude", "sa").unwrap();
        let note = Message {
            id: Uuid::now_v7(),
            channel_id: ch.id,
            author: Author::System,
            text: "aviso".into(),
            client_id: None,
            engine: None,
            model: None,
            notice_for: None,
            recipient_bot_id: None,
            in_reply_to: None,
            replies_to: None,
            created_at_ms: 1,
            attachments: vec![],
        };
        s.commit_conversation_change(bot.id, &note, Some(("claude", None)), "k", None)
            .unwrap();
        assert_eq!(get("claude", Some(a), "raiz"), None);
        assert_eq!(get("claude", Some(b), "raiz").as_deref(), Some("sb"));

        s.clear_engine_sessions(bot.id, ch.id).unwrap();
        assert_eq!(get("claude", Some(b), "raiz"), None);
        assert_eq!(get("claude", None, "raiz"), None);
    }

    #[test]
    fn engine_sessions_upsert() {
        let s = Store::open_in_memory().unwrap();
        let ch = s.create_channel("general").unwrap();
        let bot = s.create_bot("C", "claude").unwrap();
        assert_eq!(s.engine_session(bot.id, ch.id, "claude").unwrap(), None);
        s.set_engine_session(bot.id, ch.id, "claude", "s1").unwrap();
        s.set_engine_session(bot.id, ch.id, "claude", "s2").unwrap();
        assert_eq!(
            s.engine_session(bot.id, ch.id, "claude")
                .unwrap()
                .as_deref(),
            Some("s2")
        );
        // Nueva conversación (#378): se olvidan las de todos los motores de ese bot y canal.
        let other = s.create_channel("otro").unwrap();
        s.set_engine_session(bot.id, ch.id, "codex", "c1").unwrap();
        s.set_engine_session(bot.id, other.id, "claude", "o1")
            .unwrap();
        assert_eq!(s.clear_engine_sessions(bot.id, ch.id).unwrap(), 2);
        assert_eq!(s.engine_session(bot.id, ch.id, "claude").unwrap(), None);
        assert_eq!(s.engine_session(bot.id, ch.id, "codex").unwrap(), None);
        assert_eq!(
            s.engine_session(bot.id, other.id, "claude")
                .unwrap()
                .as_deref(),
            Some("o1")
        );
    }

    #[test]
    fn migration_0032_keeps_tasks_and_allows_stopped() {
        let before = migrations::version_with("CREATE TABLE tasks_new") - 1;
        let tmp = tmp_dir("v32");
        let dir = tmp.path().to_path_buf();
        let old = task("Arreglar la cola", TaskState::InProgress);
        {
            let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
            crate::search::register(&conn, &Default::default()).unwrap();
            migrations::apply_until(&mut conn, before).unwrap();
            let s = Store::raw(conn);
            s.insert_task(&old).unwrap();
            let bot = s.create_bot("Pixel", "fake").unwrap();
            s.conn
                .execute(
                    "INSERT INTO dispatches (id, task_id, bot_id, attempt, state, \
                     started_at_ms) VALUES ('d1', ?1, ?2, 1, 'running', 1)",
                    [old.id.to_string(), bot.id.to_string()],
                )
                .unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.schema_version().unwrap(), migrations::latest());
        let mut t = s.get_task(old.id).unwrap().unwrap();
        assert_eq!(t.title, old.title);
        assert_eq!(t.state, TaskState::InProgress);
        t.state = TaskState::Stopped;
        assert!(s.update_task(&t).unwrap());
        assert_eq!(
            s.list_tasks(Some(TaskState::Stopped), None).unwrap().len(),
            1
        );
        // El intento sigue apuntando a la tarea y la búsqueda sigue al día.
        let n: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM dispatches WHERE task_id = ?1",
                [old.id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        let mut renamed = t.clone();
        renamed.title = "Ordenar los turnos".into();
        s.update_task(&renamed).unwrap();
        let hits = s
            .search(&crate::search::SearchQuery {
                fts: "ordenar",
                kind: None,
                channels: None,
                owner: None,
                all_work: false,
                limit: 10,
            })
            .unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        drop(s);
    }

    fn minutes_draft(fragment: &str, title: &str) -> MinutesTaskDraft {
        MinutesTaskDraft {
            fragment: fragment.into(),
            excerpt: fragment.into(),
            location: "lineas:1-1".into(),
            title: title.into(),
            description: Some(format!("Fuente: reunión ficticia\nFragmento: {fragment}")),
            created_by_bot_id: None,
        }
    }

    #[test]
    fn minutes_import_keeps_the_exact_source_snapshot() {
        let s = Store::open_in_memory().unwrap();
        let source = "ACUERDO: Enviar el resumen\nPENDIENTE: Confirmar fecha";
        s.import_minutes_tasks_with_source(
            "acta-ficticia.txt",
            "sha256:contenido-ficticio",
            source,
            &[],
        )
        .unwrap();
        let saved: String = s
            .conn
            .query_row(
                "SELECT source_text FROM minutes_imports WHERE source = ?1",
                ["acta-ficticia.txt"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(saved, source);
    }

    #[test]
    fn minutes_import_is_idempotent_and_new_version_creates_only_changes() {
        let s = Store::open_in_memory().unwrap();
        let first = vec![
            minutes_draft("líneas:4-4:Publicar el informe", "Publicar el informe"),
            minutes_draft(
                "líneas:8-8:Revisar el presupuesto",
                "Revisar el presupuesto",
            ),
        ];
        let imported = s
            .import_minutes_tasks("reunion-ficticia.txt", "v1", &first)
            .unwrap();
        assert_eq!(imported.created.len(), 2);
        assert_eq!(imported.tasks.len(), 2);
        assert!(imported.changes.is_empty());

        // Repetir la versión no crea tareas, aunque el borrador local haya cambiado.
        let repeated = s
            .import_minutes_tasks(
                "reunion-ficticia.txt",
                "v1",
                &[minutes_draft(
                    "líneas:4-4:Publicar el informe",
                    "Texto corregido",
                )],
            )
            .unwrap();
        assert!(repeated.already_imported);
        assert_eq!(repeated.created.len(), 0);
        assert_eq!(repeated.tasks, imported.tasks);

        let second = s
            .import_minutes_tasks(
                "reunion-ficticia.txt",
                "v2",
                &[
                    first[0].clone(),
                    minutes_draft(
                        "líneas:8-8:Revisar el presupuesto",
                        "Revisar el presupuesto nuevo",
                    ),
                ],
            )
            .unwrap();
        assert!(second.created.is_empty());
        assert_eq!(second.changes.len(), 1);
        assert_eq!(
            second.changes[0].previous_title.as_deref(),
            Some("Revisar el presupuesto")
        );
        assert_eq!(second.changes[0].title, "Revisar el presupuesto nuevo");
        assert_eq!(second.changes[0].task.title, "Revisar el presupuesto");
        assert_eq!(second.tasks[0].id, imported.tasks[0].id);
        assert_eq!(second.tasks[1].id, imported.tasks[1].id);
        let total: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
            .unwrap();
        let prior_links: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM minutes_task_links WHERE source = ?1 AND version = 'v1'",
                ["reunion-ficticia.txt"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(prior_links, 2);
    }

    #[test]
    fn minutes_fragment_returning_after_an_empty_version_reuses_its_task() {
        let s = Store::open_in_memory().unwrap();
        let initial = minutes_draft("acuerdo corregido", "Tarea inicial");
        let v1 = s
            .import_minutes_tasks("reunion-ficticia.txt", "v1", std::slice::from_ref(&initial))
            .unwrap();
        let v2 = s
            .import_minutes_tasks("reunion-ficticia.txt", "v2", &[])
            .unwrap();
        assert_eq!(v2.removed_fragments, vec!["acuerdo corregido"]);

        let v3 = s
            .import_minutes_tasks(
                "reunion-ficticia.txt",
                "v3",
                &[minutes_draft("acuerdo corregido", "Tarea revisada")],
            )
            .unwrap();

        assert!(v3.created.is_empty());
        assert_eq!(v3.tasks[0].id, v1.tasks[0].id);
        assert_eq!(v3.changes.len(), 1);
        assert_eq!(
            v3.changes[0].previous_title.as_deref(),
            Some("Tarea inicial")
        );
    }

    #[test]
    fn importing_a_version_with_no_accepted_items_creates_no_task() {
        let s = Store::open_in_memory().unwrap();
        let result = s
            .import_minutes_tasks("reunion-ficticia.txt", "v1", &[])
            .unwrap();
        assert!(result.tasks.is_empty());
        let total: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 0);
    }

    #[test]
    fn failed_minutes_import_rolls_back_tasks_and_provenance() {
        let s = Store::open_in_memory().unwrap();
        let result = s.import_minutes_tasks(
            "reunion-ficticia.txt",
            "v1",
            &[
                minutes_draft("líneas:4-4:Acuerdo", "Acuerdo"),
                minutes_draft("líneas:8-8:Vacío", "  "),
            ],
        );
        assert!(result.is_err());
        let tasks: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
            .unwrap();
        let imports: i64 = s
            .conn
            .query_row("SELECT COUNT(*) FROM minutes_imports", [], |r| r.get(0))
            .unwrap();
        assert_eq!(tasks, 0);
        assert_eq!(imports, 0);
    }
}
