//! Protocolo local de omaBOT.
//!
//! Transporte: un socket local (Unix en Linux/macOS) con **JSON-lines**: cada línea es un
//! objeto JSON completo terminado en `\n`.
//!
//! - El cliente envía [`ClientMessage`]: una petición con un `id` elegido por el cliente.
//! - El daemon responde con [`ServerMessage::Reply`] (mismo `id`) y, si el cliente se ha
//!   suscrito, le empuja [`ServerMessage::Event`] en cualquier momento.
//!
//! Versionado: el cliente abre con [`Request::Hello`] indicando `protocol_version`. Si la
//! versión queda fuera del rango soportado, el daemon contesta con `protocol_mismatch`
//! y cierra. La respuesta devuelve la versión negociada y anuncia capacidades del cable.

mod library;
pub use library::{BotLibrary, LibraryFile, LibraryFileRef, LibraryLink};
pub mod agent_import;
pub mod airtable;
pub mod box_files;
pub mod goals;
mod task_bots;
pub use goals::{GoalSpec, GoalState, TaskGoal};
pub use task_bots::{TaskBot, TaskBotPlace};
pub mod approval_stats;
pub mod attachments;
pub mod attention;
pub mod autonomy;
pub mod awake;
pub mod bot_draft;
pub mod botversions;
pub mod brief;
pub mod campaign_report;
pub mod chat;
pub mod ci;
pub mod contacts_report;
pub mod diffnotes;
pub mod dispatches;
pub mod drafts;

/// Preguntas como mucho en un `answer_questions` (#345).
pub const MAX_BULK_ANSWERS: usize = 100;
pub mod gateways;
pub mod google;
pub mod groups;
pub mod handoff;
pub mod holded_csv;
pub mod hubspot;
pub mod invoice_reconciliation;
pub mod jira_service_management;
pub mod links;
pub mod memory;
pub mod merge;
pub mod nextcloud;
pub mod notion;
pub mod odoo_csv;
pub mod onedrive;
pub mod ownership;
pub mod paths;
pub mod planner;
pub mod profile;
pub mod questions;
pub mod queue;
pub mod quipu_csv;
pub mod receipts;
pub mod rounds;
pub mod routines;
pub mod salesforce;
#[cfg(test)]
mod schema;
pub mod search;
pub mod search_report;
pub mod secrets;
pub mod sharing;
pub mod skills;
pub mod system;
pub mod task_managers;
pub mod tasks;
pub mod timeline;
pub mod tools;
pub mod transport;
pub mod trello;
pub mod update;
pub mod usage;
pub mod vault;
pub mod work_inbox;
pub mod worktrees;
pub mod zendesk;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Motor de permisos por bot (#69): reglas `allow`/`ask`/`deny` (ver el crate).
pub use omabot_permissions as permissions;
pub use omabot_permissions::{Effect as PermissionEffect, PermissionRule, TurnOrigin};

pub use approval_stats::DailyApprovalStats;
pub use attachments::{
    Attachment, AttachmentId, AttachmentKind, DEFAULT_MAX_ATTACHMENT_BYTES,
    MAX_ATTACHMENTS_PER_MESSAGE, MAX_DOWNLOAD_CHUNK, MAX_UPLOAD_CHUNK, UPLOAD_CHUNK_SIZE,
};
pub use attention::{
    AttentionItem, AttentionKind, ChannelUnread, FAILED_TASK_WINDOW_MS, MAX_ATTENTION_DETAIL_CHARS,
    MAX_ATTENTION_TITLE_CHARS, QuickAnswer, sort_attention,
};
pub use awake::{AwakeHolder, AwakeKind, AwakeWork, KeepAwakeMode, KeepAwakeStatus};
pub use bot_draft::{
    BOT_DESIGN_TESTS, BotDesign, BotDesignTest, BotDraft, BotDraftFailure, BotDraftOutcome,
    BotDraftPermission, MAX_BOT_DRAFT_PHRASE_CHARS, MAX_BOT_DRAFT_TEXT_BYTES,
};
pub use botversions::{
    BotConfig, BotProposal, BotProposalId, BotProposalState, BotVersion, BotVersionSource,
    ConfigChange, ConfigField, DEFAULT_BOT_VERSIONS, DiffLine, DiffOp,
    MAX_BOT_PROPOSAL_REASON_CHARS, MAX_BOT_VERSIONS, MAX_PENDING_BOT_PROPOSALS,
    SENSITIVE_CAPABILITIES, diff_configs, text_diff,
};
pub use brief::{
    Brief, BriefConfig, BriefContent, BriefItem, BriefRoutineRuns, BriefSection, DEFAULT_BRIEF_AT,
    DEFAULT_BRIEF_LIST, MAX_BRIEF_ITEMS, MAX_BRIEF_LIST,
};
pub use chat::{
    ChannelSnooze, MAX_CLIENT_ID_CHARS, MAX_REACTION_BYTES, MAX_REACTIONS_PER_TARGET, REACTION_NO,
    REACTION_YES, Reaction, ReactionTarget, SnoozeKind, reaction_answer, valid_client_id,
    valid_reaction,
};
pub use diffnotes::{
    DiffFile, DiffFileStatus, DiffHunk, DiffNote, DiffNoteId, DiffNotesSent, DiffSide, HunkLine,
    HunkLineKind, MAX_DIFF_EXTRA_CHARS, MAX_DIFF_LINE_CHARS, MAX_DIFF_LINES, MAX_DIFF_NOTE_CHARS,
    MAX_PENDING_DIFF_NOTES, TaskDiff,
};
pub use dispatches::{
    DEFAULT_DISPATCH_MAX_ATTEMPTS, Dispatch, DispatchId, DispatchKind, DispatchState, ReportStatus,
};
pub use drafts::{
    Draft, DraftId, DraftKind, DraftState, MAX_DRAFT_BODY_CHARS, MAX_DRAFT_TITLE_CHARS,
    MAX_PENDING_DRAFTS_PER_BOT,
};
pub use gateways::{
    GatewayChat, GatewayChatKind, GatewayKind, GatewayRejection, GatewayState, GatewayStatus,
    MAX_GATEWAY_CHATS, MAX_GATEWAY_REJECTIONS, PAIRING_CODE_LEN, PAIRING_CODE_TTL_MS,
    PAIRING_MAX_FAILURES, display_pairing_code, normalize_pairing_code,
};
pub use groups::{
    DEFAULT_MAX_BOT_REPLIES, MAX_BOT_REPLIES, MENTION_EVERYONE, ReplyMode, Responder,
};
pub use handoff::{DEFAULT_HANDOFF_MINUTES, MAX_HANDOFF_MINUTES, SessionHandoff, SessionReturn};
pub use links::{AppLink, LinkError};
pub use memory::{
    BotMemory, DEFAULT_MEMORY_TIDY_DAYS, MAX_MEMORY_ENTRY_CHARS, MAX_MEMORY_TIDY_DAYS,
    MEMORY_PROMPT_CHARS, MEMORY_SNAPSHOTS, MemoryChange, MemoryChangeKind, MemoryEntry,
    MemoryOrigin, MemorySnapshotInfo, MemoryTidyConfig, MemoryTidyDraft, MemoryTidyInfo,
    MemoryTidyOutcome,
};
pub use merge::{
    MergeApproval, MergeApprovalId, MergeCi, MergeJobs, MergeOutcomeKind, MergeReadiness,
    MergeRequest, MergeRequestState, MergeReview, MergeReviewAction, OmittedCase, TestArtifact,
    TestArtifactState, TestReport, TestRunState, short_sha,
};
pub use profile::{
    MAX_PENDING_PROFILE_PROPOSALS, MAX_PROFILE_PROPOSAL_CHARS, MAX_PROFILE_REASON_CHARS,
    ProfileProposal, ProfileProposalId, ProfileProposalState,
};
pub use questions::{
    Approval, ApprovalEffect, ApprovalExplain, ApprovalRisk, FormField, FormFieldKind, FormValues,
    Grant, GrantId, GrantRequest, Question, QuestionAudience, QuestionForm, QuestionId,
    QuestionState, TaskGrantOffer, Urgency,
};
pub use queue::{
    Delivery, MAX_QUEUED_PER_BOT, QueueOrigin, QueuedMessage, RESUME_PHRASES, STOP_ALL_PHRASES,
    STOP_PHRASES, SendMode, StopSummary, is_resume_phrase, is_stop_all_phrase, is_stop_phrase,
};
pub use receipts::{
    RECEIPT_GENESIS, RECEIPT_PAGE_SIZE, Receipt, ReceiptActor, ReceiptContent, ReceiptHead,
    ReceiptVerification, receipt_hash,
};
pub use rounds::{
    BOT_FILE_ROUND, DEFAULT_ROUND_INTERVAL_MIN, MAX_PENDING_SUGGESTIONS, MAX_ROUND_FILE_BYTES,
    MAX_ROUND_INTERVAL_MIN, MAX_SUGGESTION_DETAIL_CHARS, MAX_SUGGESTION_TITLE_CHARS,
    MIN_ROUND_INTERVAL_MIN, RoundConfig, RoundInfo, RoundOutcome, SUGGESTION_DEDUPE_MS,
    SUGGESTION_EXPIRY_MS, SUGGESTION_REJECT_COOLDOWN_DAYS, Suggestion, SuggestionId,
    SuggestionKind, SuggestionState,
};
pub use routines::{
    DEFAULT_BACKGROUND_MINUTES, JobId, MAX_ALL_ROUTINE_RUNS_PER_HOUR, MAX_BACKGROUND_COMMAND_CHARS,
    MAX_BACKGROUND_JOBS_PER_BOT, MAX_BACKGROUND_MINUTES, MAX_ROUTINE_MAX_RUNS,
    MAX_ROUTINE_RUNS_PER_HOUR, MAX_ROUTINE_TOOLS, MAX_ROUTINES_PER_BOT, MIN_ROUTINE_INTERVAL_MS,
    RoutineChange, routine_changes,
};
pub use routines::{
    DEFAULT_PRECHECK_TIMEOUT_S, DEFAULT_ROUTINE_RUNS, EventFilter, MAX_ONCE_AHEAD_MS,
    MAX_PENDING_ROUTINE_PROPOSALS, MAX_PRECHECK_TIMEOUT_S, MAX_ROUTINE_INSTRUCTION_CHARS,
    MAX_ROUTINE_NAME_CHARS, MAX_ROUTINE_REASON_CHARS, MAX_ROUTINE_REPORT_CHARS, MAX_ROUTINE_RUNS,
    Precheck, ROUTINE_FAILING_STREAK, ROUTINE_PAUSE_STREAK, Routine, RoutineEvent,
    RoutineEventKind, RoutineId, RoutineProposal, RoutineProposalId, RoutineRun, RoutineRunId,
    RoutineRunStatus, RoutineSession, RoutineSpec, RoutineTrigger, RunReason,
};
pub use search::{
    DEFAULT_SEARCH_LIMIT, HIT_CLOSE, HIT_OPEN, MAX_SEARCH_LIMIT, MAX_SEARCH_QUERY_CHARS, SearchHit,
    SearchHitKind, SearchScope, SnippetPart, parse_snippet, snippet_text,
};
pub use secrets::{
    BotSecret, MAX_BOT_SECRETS, MAX_SECRET_NAME_CHARS, MAX_SECRET_PURPOSE_CHARS,
    MAX_SECRET_SCOPE_CHARS, MAX_SECRET_VALUE_BYTES, MIN_SECRET_VALUE_CHARS, SECRET_REFUSALS,
    SecretAsk, is_secret_refusal, secret_name_error, valid_secret_name,
};
pub use skills::{
    MAX_BOT_SKILLS, MAX_SKILL_DEPTH, MAX_SKILL_DESCRIPTION_CHARS, MAX_SKILL_DIR_BYTES,
    MAX_SKILL_FILE_BYTES, MAX_SKILL_FILES, MAX_SKILL_NAME_CHARS, SKILL_FILE,
    SKILL_INDEX_DESCRIPTION_CHARS, SkillDetail, SkillDraft, SkillInfo, SkillLesson, SkillRevision,
    SkillSource, skill_name_error, valid_skill_name,
};
pub use system::{
    BackupStatus, BotProcess, CheckSettings, CheckSettingsLimits, CheckSettingsPatch, CheckWhere,
    DEFAULT_DISK_MIN_FREE_BYTES, DEFAULT_DISK_MIN_FREE_PERCENT, DiskItemKind, DiskStatus,
    DiskThresholds, DiskUsageItem, FilesystemUsage, FreeKind, FreeSpaceItem, FreeSpacePlan,
    ProcessKind, StoppedProcess, fmt_bytes,
};
pub use tasks::{PlanStep, PlanStepStatus, Task, TaskId, TaskNote, TaskState};
pub use timeline::{
    DEFAULT_TIMELINE_LIMIT, MAX_TIMELINE_LIMIT, TimelineEntry, TimelineItem, ToolSource,
};
pub use tools::{ENV_TOOL_TOKEN, ToolSpec, ToolToken};
pub use usage::{
    BUDGET_WARN, BudgetStatus, EngineLimit, MAX_USAGE_BUDGETS, TurnsByOrigin, UsageBudget,
    UsageGroup, UsageRange, UsageRecord, UsageReport, UsageRow, UsageTotals, fmt_tokens, fmt_usd,
    pace,
};
pub use worktrees::{PruneAction, PruneKind, WorktreeInfo};

mod utility;
pub mod version;
pub use utility::*;

/// Versión más alta del protocolo de cable. v2 introduce la negociación del rango.
pub const PROTOCOL_VERSION: u32 = 2;

/// Tope de `recent` en [`Request::LastBotMessage`].
pub const MAX_RECENT_BOT_MESSAGES: u32 = 5;

/// Un mensaje de un bot tal como lo enseña un cliente ligero: redactado y recortado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMessagePreview {
    pub text: String,
    pub created_at_ms: i64,
}

/// Principio del aviso del daemon que separa una conversación nueva de la anterior (#378,
/// [`Request::NewConversation`]): los clientes pintan ese mensaje de sistema como un separador.
pub const NEW_CONVERSATION_MARK: &str = "── Nueva conversación ──";
/// Prefijo del aviso de compactación. Tras el prefijo van el id del bot, la etiqueta y el resumen,
/// separados por saltos de línea.
pub const CONTEXT_COMPACTED_MARK: &str = "── Contexto compactado ──";
/// Prefijo del aviso del deshacer, enlazado al aviso que se revierte.
pub const COMPACTION_UNDONE_MARK: &str = "── Compactación deshecha ──";

/// Orden de chat para compactar, no es un mensaje para el modelo.
pub fn is_compact_command(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("/compactar")
}

pub type BotId = Uuid;
pub type ChannelId = Uuid;
pub type MessageId = Uuid;

/// Nombre del canal que se crea en el primer arranque.
pub const DEFAULT_CHANNEL: &str = "general";

/// Límite por defecto de una línea del socket (configurable en el daemon). Más que eso es un
/// cliente roto o malicioso: el daemon responde `message_too_large` y cierra la conexión.
pub const DEFAULT_MAX_LINE: usize = 1 << 20;
/// Límite del texto de un mensaje ([`Request::SendMessage`]), en bytes.
pub const MAX_MESSAGE_TEXT: usize = 256 * 1024;

// ───────────────────────────── Modelo ─────────────────────────────

/// Modo #448 de los permisos sin regla. Sin ajuste, se aplica Automático.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Ask,
    #[default]
    Auto,
}

/// Estado de la mascota de un bot. Lo emite el daemon en cada transición.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotState {
    Idle,
    Listening,
    Thinking,
    Working,
    WaitingApproval,
    Blocked,
    Error,
    Celebrating,
    Sleeping,
    /// De ronda (#219): mira por su cuenta, en un turno de solo lectura.
    Patrolling,
}

impl BotState {
    pub fn as_str(self) -> &'static str {
        match self {
            BotState::Idle => "idle",
            BotState::Listening => "listening",
            BotState::Thinking => "thinking",
            BotState::Working => "working",
            BotState::WaitingApproval => "waiting_approval",
            BotState::Blocked => "blocked",
            BotState::Error => "error",
            BotState::Celebrating => "celebrating",
            BotState::Sleeping => "sleeping",
            BotState::Patrolling => "patrolling",
        }
    }
}

/// Capacidad de herramienta: coordinar al resto del equipo (repartir trabajo, preguntar a otros
/// bots). La suele tener el bot principal, pero cualquiera puede tenerla.
pub const CAP_COORDINATION: &str = "coordination";
/// Capacidad de diagnóstico: la herramienta de prueba `omabot_ping`. No se concede por defecto.
pub const CAP_OMABOT_PING: &str = "omabot_ping";
/// Capacidad de adjuntar ficheros del directorio de trabajo a las respuestas (`attach_file`).
pub const CAP_ATTACH_FILE: &str = "attach_file";
/// Capacidad de escribir en los canales del equipo de los que el bot es miembro
/// (`channel_post`). También va con `coordination`.
pub const CAP_CHANNEL_POST: &str = "channel_post";
/// Capacidad de herramienta: programar la tarea asignada (confirmar y empujar su rama y abrir
/// su PR, siempre dentro de su worktree). Es la de los bots programadores.
pub const CAP_DEV: &str = "dev";
/// Capacidad de herramienta: apuntar, listar y olvidar entradas de **su propia** memoria
/// (`MEMORY.md`) con `memory_add`, `memory_list` y `memory_forget`, y proponer cambios al
/// perfil de la persona (`USER.md`) con `user_profile_propose`, que ella aprueba.
pub const CAP_MEMORY: &str = "memory";
/// Capacidad de herramienta: trabajar en tareas encargadas por el Coordinador sin ser
/// programador (#310): cerrar cada intento con `task_report` y preguntarle con
/// `ask_coordinator`. `dev` ya las incluye.
pub const CAP_WORKER: &str = "worker";
/// Capacidad de herramienta: revisar el PR de una tarea de otro bot (#51). Lee el diff y la
/// CI (`pr_diff`), publica la revisión con su propio complemento de forja (`pr_review`: solo
/// comentar o pedir cambios, **nunca aprobar**) e informa del intento (`task_report`).
pub const CAP_REVIEW: &str = "review";
/// Capacidad de herramienta: leer el cuerpo de **sus** skills activas (`skill_read`) y
/// proponer una skill nueva (`skill_propose`), que solo se guarda si la persona la acepta
/// (#190).
pub const CAP_SKILLS: &str = "skills";
/// Capacidad de herramienta: pedir a la persona un secreto (`secret_request`) que va directo
/// al llavero y le llega como variable de entorno, y listar los suyos (`secret_list`) (#340).
/// Nunca se concede por defecto.
pub const CAP_SECRETS: &str = "secrets";
/// Capacidad de herramienta: lanzar una orden larga en segundo plano (`command_background`)
/// y despertar cuando termine con su código de salida y el final de su salida (#353). Pasa
/// por el suelo de seguridad y las reglas del bot. Nunca se concede por defecto.
pub const CAP_BACKGROUND: &str = "background";

/// Capacidad de herramienta: buscar y leer páginas web públicas (#220). No se concede por defecto.
pub const CAP_WEB: &str = "web";
/// Navegador aislado por bot (#206). No se concede por defecto.
pub const CAP_BROWSER: &str = "browser";
/// Solicitar el uso de una credencial por sitio, nunca su valor (#208).
pub const CAP_VAULT: &str = "vault";
/// Capacidad para consultar bloques Markdown de la bóveda local configurada.
pub const CAP_LOCAL_NOTES: &str = "local_notes";
/// Publicar páginas Markdown en los canales del bot (`page_publish`). No se concede por defecto.
pub const CAP_PAGE_PUBLISH: &str = "page_publish";
/// Capacidad para completar la bandeja de trabajo propia (`work_inbox_publish`). No se concede por defecto.
pub const CAP_WORK_INBOX: &str = "work_inbox_v1";
/// Proponer un bot nuevo a la persona, sin crearlo (`design_propose`, #1771). No se concede por
/// defecto ni se puede proponer para otro bot.
pub const CAP_BOT_DESIGN: &str = "bot_design";
/// Capacidades de herramienta conocidas (las de complemento son `plugin:<id>`).
pub const TOOL_CAPABILITIES: [&str; 18] = [
    CAP_COORDINATION,
    CAP_DEV,
    CAP_WORKER,
    CAP_REVIEW,
    CAP_OMABOT_PING,
    CAP_ATTACH_FILE,
    CAP_MEMORY,
    CAP_CHANNEL_POST,
    CAP_SKILLS,
    CAP_SECRETS,
    CAP_BACKGROUND,
    CAP_WEB,
    CAP_BROWSER,
    CAP_VAULT,
    CAP_LOCAL_NOTES,
    CAP_PAGE_PUBLISH,
    CAP_WORK_INBOX,
    CAP_BOT_DESIGN,
];
/// Prefijo de las capacidades que dan acceso a un complemento.
pub const PLUGIN_CAPABILITY_PREFIX: &str = "plugin:";

/// Capacidad que da acceso al complemento `plugin_id`.
pub fn plugin_capability(plugin_id: &str) -> String {
    format!("{PLUGIN_CAPABILITY_PREFIX}{plugin_id}")
}

// ─────────────────────── Ficheros de identidad ───────────────────────

/// Alma del bot: voz, tono y forma de ser. Vive en `<datos>/bots/<id>/SOUL.md`.
pub const BOT_FILE_SOUL: &str = "SOUL.md";
/// Qué hace el bot y sus reglas de trabajo: `<datos>/bots/<id>/AGENTS.md`.
pub const BOT_FILE_AGENTS: &str = "AGENTS.md";
/// Notas que el bot quiere recordar entre conversaciones (opcional):
/// `<datos>/bots/<id>/MEMORY.md`.
pub const BOT_FILE_MEMORY: &str = "MEMORY.md";
/// Ficheros del workspace de un bot, en el orden en que entran en el prompt de sistema.
pub const BOT_FILES: [&str; 3] = [BOT_FILE_SOUL, BOT_FILE_AGENTS, BOT_FILE_MEMORY];
/// Quién es la persona, compartido por todos los bots: `<datos>/USER.md`. Lo escribe ella.
pub const USER_FILE: &str = "USER.md";

/// Tamaño máximo (bytes UTF-8) de `SOUL.md`.
pub const MAX_SOUL_BYTES: usize = 16 * 1024;
/// Tamaño máximo de `AGENTS.md`.
pub const MAX_AGENTS_BYTES: usize = 32 * 1024;
/// Tamaño máximo de `MEMORY.md`.
pub const MAX_MEMORY_BYTES: usize = 16 * 1024;
/// Tamaño máximo de `USER.md`.
pub const MAX_USER_BYTES: usize = 16 * 1024;

/// Versión de un texto para detectar cambios entre leerlo y escribirlo (#412): FNV-1a de 64
/// bits en hexadecimal. Es estable entre versiones y máquinas; no es criptográfica.
pub fn content_version(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Límite de un fichero de identidad por su nombre (`None`: no es uno de ellos).
pub fn identity_file_limit(name: &str) -> Option<usize> {
    match name {
        BOT_FILE_SOUL => Some(MAX_SOUL_BYTES),
        BOT_FILE_AGENTS => Some(MAX_AGENTS_BYTES),
        BOT_FILE_MEMORY => Some(MAX_MEMORY_BYTES),
        USER_FILE => Some(MAX_USER_BYTES),
        CHANNEL_FILE => Some(MAX_CHANNEL_BYTES),
        BOT_FILE_ROUND => Some(MAX_ROUND_FILE_BYTES),
        _ => None,
    }
}

/// Un fichero de identidad (`SOUL.md`, `AGENTS.md`, `MEMORY.md` o `USER.md`) tal como está
/// en disco.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityFile {
    /// Nombre del fichero (`SOUL.md`…).
    pub name: String,
    /// Contenido (vacío si no existe). Si en disco pasa del límite, llega recortado.
    pub content: String,
    /// `false` si el fichero no existe todavía.
    pub exists: bool,
    /// Tamaño máximo que admite, en bytes.
    pub max_bytes: u64,
    /// Ruta absoluta en la máquina del daemon, para abrirlo con un editor.
    pub path: String,
}

/// Instantánea completa de un archivo de identidad, incluida su existencia.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentitySnapshot {
    pub exists: bool,
    pub content: String,
}

/// Identidad persistente de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bot {
    /// UUID v7 (ordenable por fecha de creación).
    pub id: BotId,
    pub name: String,
    /// Plantilla de la que salió (`developer`, `assistant`…), solo informativa: el daemon no
    /// decide nada en función de ella.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Interlocutor principal: atiende los canales del equipo. Siempre hay exactamente uno.
    #[serde(default)]
    pub is_front: bool,
    /// Motor que ejecuta sus turnos: `fake`, `claude`… o `default` (lo decide la config del daemon).
    pub engine: String,
    /// Semilla con la que las UIs generan su mascota de forma determinista.
    pub mascot_seed: u32,
    pub created_at_ms: i64,
    /// Modelo del motor (`None`: el que elija el motor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Alma: voz, tono y forma de ser. Copia del `SOUL.md` de su workspace, que es la fuente
    /// de verdad (ver [`BOT_FILE_SOUL`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soul: Option<String>,
    /// Instrucciones: qué hace y sus reglas de trabajo. Copia de su `AGENTS.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Directorio de trabajo del motor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// Mascota elegida. `None`: la UI la deriva de `mascot_seed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<MascotLook>,
    /// Permisos: herramientas ([`TOOL_CAPABILITIES`]) y complementos (`plugin:<id>`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Canal de conversación directa con el bot. El de Coordi sembrado es `#general`; si deja
    /// de ser el principal, recibe un canal directo propio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<ChannelId>,
    /// Esfuerzo de razonamiento de sus turnos (#370), uno de [`EFFORT_LEVELS`]. `None`: el
    /// del motor. Un mensaje puede pedir otro ([`Request::SendMessage`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Su CLI carga la configuración personal de la persona (`~/.claude`, `~/.codex`: su
    /// `CLAUDE.md`/`AGENTS.md` global, hooks, MCP, skills y ajustes; #372). Por defecto, no:
    /// corre con una carpeta propia que solo enlaza las credenciales. Los bots de antes de
    /// #372 la conservan encendida para no cambiar su comportamiento.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub personal_config: bool,
}

/// Niveles de esfuerzo de razonamiento (#370), de menos a más. Cada motor los traduce a los
/// suyos (los que tienen menos se quedan en el más alto que admiten).
pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// ¿Es `level` un nivel de esfuerzo válido?
pub fn valid_effort(level: &str) -> bool {
    EFFORT_LEVELS.contains(&level)
}

/// Motores de respaldo de un bot (#40). Si su motor agota el límite de uso o falla por la
/// cuenta (cuota, credenciales, facturación), el turno se repite una vez en el siguiente motor
/// disponible de la lista, en una sesión nueva. Vacía: sin respaldo (se espera al reinicio del
/// límite, como siempre).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackConfig {
    /// En orden: `motor` o `motor:modelo` (`codex`, `ollama:qwen3:8b`; el modelo es lo que
    /// va tras los primeros dos puntos).
    #[serde(default)]
    pub engines: Vec<String>,
    /// Ante un límite de uso, esperar al reinicio en vez de cambiar de motor. Los fallos de la
    /// cuenta (cuota sin reinicio, credenciales, facturación) cambian igual.
    #[serde(default)]
    pub wait_for_reset: bool,
    /// Relevo por cuota (#749): solo ante un límite confirmado y con un único auxiliar.
    /// Si falta, se conserva la política de respaldo anterior (#40).
    #[serde(default)]
    pub quota_only: bool,
}

/// Qué hace el escáner de inyección (#71) con el contenido externo que parece una inyección
/// de prompt en los turnos de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectionMode {
    /// Avisa: el bloque llega cercado como dato, con una nota delante, y queda en la línea de
    /// tiempo.
    #[default]
    Warn,
    /// Bloquea lo que pasa del umbral alto (por debajo, avisa).
    Block,
}

/// Motores de respaldo como mucho por bot.
pub const MAX_FALLBACK_ENGINES: usize = 5;

impl FallbackConfig {
    /// Motor y modelo de una entrada (`ollama:qwen3:8b` → `ollama`, `qwen3:8b`).
    pub fn split_entry(entry: &str) -> (&str, Option<&str>) {
        match entry.trim().split_once(':') {
            Some((engine, model)) if !model.trim().is_empty() => {
                (engine.trim(), Some(model.trim()))
            }
            Some((engine, _)) => (engine.trim(), None),
            None => (entry.trim(), None),
        }
    }
}

/// Aspecto de la mascota (sistema de #544: forma × color × estilo × ojos).
///
/// - `kind`: la forma, una de [`MASCOT_KINDS`].
/// - `material`: el estilo, uno de [`MASCOT_MATERIALS`] (`trazo`, `solido`, `mixto`).
/// - `color`: `#rrggbb`; la app lo ajusta al color más cercano de su paleta de 16.
/// - `eyes`: uno de [`MASCOT_EYES`]; `gaze`: `frente` o `lado`.
/// - `accessory`: heredado de la familia anterior (#117); se conserva, pero el dibujo
///   nuevo no lo pinta.
///
/// En JSON (socket, SQLite y equipos compartidos) viaja como [`MascotWire`]: `kind` y
/// `material` llevan siempre un valor de la familia anterior (#117), que los clientes
/// antiguos saben pintar, y la forma y el estilo nuevos van en `shape` y `style`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "MascotWire", into = "MascotWire")]
pub struct MascotLook {
    pub kind: String,
    pub material: String,
    pub color: String,
    pub accessory: String,
    pub eyes: String,
    pub gaze: String,
}

/// Representación de [`MascotLook`] en JSON, legible por clientes anteriores a #544.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Serialize, Deserialize)]
struct MascotWire {
    kind: String,
    material: String,
    color: String,
    #[serde(default)]
    accessory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shape: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style: Option<String>,
    #[serde(default)]
    eyes: String,
    #[serde(default)]
    gaze: String,
}

impl From<MascotWire> for MascotLook {
    /// `shape` y `style` mandan; sin ellos, `kind` y `material` (antiguos o nuevos).
    fn from(w: MascotWire) -> Self {
        Self {
            kind: w.shape.unwrap_or(w.kind),
            material: w.style.unwrap_or(w.material),
            color: w.color,
            accessory: w.accessory,
            eyes: w.eyes,
            gaze: w.gaze,
        }
        .normalized()
    }
}

impl From<MascotLook> for MascotWire {
    fn from(m: MascotLook) -> Self {
        Self {
            kind: mascot_kind_for_old_clients(&m.kind).into(),
            material: mascot_material_for_old_clients(&m.material).into(),
            color: m.color,
            accessory: m.accessory,
            shape: Some(m.kind),
            style: Some(m.material),
            eyes: m.eyes,
            gaze: m.gaze,
        }
    }
}

/// La forma de #117 más parecida, para los clientes que no conocen `shape`.
fn mascot_kind_for_old_clients(kind: &str) -> &'static str {
    match kind {
        "gota" | "triangulo" | "hoja" => "gota",
        "alubia" => "bollito",
        "pastilla" => "peluche",
        "arco" | "escudo" => "mochi",
        "cuadrado" | "baldosa" | "rombo" | "hexagono" | "octogono" => "pixel",
        _ => "pompon",
    }
}

/// El material de #117 más parecido, para los clientes que no conocen `style`.
fn mascot_material_for_old_clients(material: &str) -> &'static str {
    match material {
        "trazo" => "flat",
        "mixto" => "gummy",
        _ => "felt",
    }
}

/// Las 16 formas.
pub const MASCOT_KINDS: [&str; 16] = [
    "circulo",
    "cuadrado",
    "pastilla",
    "gota",
    "rombo",
    "triangulo",
    "hexagono",
    "nube",
    "estrella",
    "flor",
    "alubia",
    "arco",
    "escudo",
    "octogono",
    "hoja",
    "baldosa",
];
/// Los 3 estilos.
pub const MASCOT_MATERIALS: [&str; 3] = ["trazo", "solido", "mixto"];
/// Los 5 ojos.
pub const MASCOT_EYES: [&str; 5] = ["pastillas", "puntos", "rendija", "uno", "contento"];
/// Las 2 miradas.
pub const MASCOT_GAZES: [&str; 2] = ["frente", "lado"];
/// Accesorios heredados de #117 (se aceptan; el dibujo nuevo no los pinta).
pub const MASCOT_ACCESSORIES: [&str; 5] = ["none", "headset", "beanie", "glasses", "bow"];

fn default_mascot_accessory() -> String {
    "none".into()
}
fn default_mascot_eyes() -> String {
    MASCOT_EYES[0].into()
}
fn default_mascot_gaze() -> String {
    MASCOT_GAZES[0].into()
}

/// Forma equivalente de una de la familia anterior (#117).
fn legacy_mascot_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "pompon" => "nube",
        "bollito" => "alubia",
        "peluche" => "pastilla",
        "mochi" => "arco",
        "pixel" => "cuadrado",
        _ => return None,
    })
}

/// Estilo equivalente de un material de la familia anterior (#117).
fn legacy_mascot_material(material: &str) -> Option<&'static str> {
    Some(match material {
        "fur" | "felt" | "clay" => "solido",
        "gummy" => "mixto",
        "flat" => "trazo",
        _ => return None,
    })
}

impl MascotLook {
    /// Aspecto con ojos y mirada por defecto y sin accesorio.
    pub fn new(kind: &str, material: &str, color: &str) -> Self {
        Self {
            kind: kind.into(),
            material: material.into(),
            color: color.into(),
            accessory: default_mascot_accessory(),
            eyes: default_mascot_eyes(),
            gaze: default_mascot_gaze(),
        }
    }

    /// Traduce los valores de la familia anterior a su equivalente y rellena ojos y
    /// mirada vacíos. Lo desconocido se deja tal cual (lo rechaza [`Self::validate`]).
    pub fn normalized(mut self) -> Self {
        if let Some(k) = legacy_mascot_kind(&self.kind) {
            self.kind = k.into();
        }
        if let Some(m) = legacy_mascot_material(&self.material) {
            self.material = m.into();
        }
        if self.accessory.is_empty() {
            self.accessory = default_mascot_accessory();
        }
        if self.eyes.is_empty() {
            self.eyes = default_mascot_eyes();
        }
        if self.gaze.is_empty() {
            self.gaze = default_mascot_gaze();
        }
        self
    }

    /// Comprueba que los valores son de los conocidos (ya normalizados).
    pub fn validate(&self) -> Result<(), String> {
        if !MASCOT_KINDS.contains(&self.kind.as_str()) {
            return Err(format!("forma de mascota desconocida: {}", self.kind));
        }
        if !MASCOT_MATERIALS.contains(&self.material.as_str()) {
            return Err(format!("estilo de mascota desconocido: {}", self.material));
        }
        if !MASCOT_EYES.contains(&self.eyes.as_str()) {
            return Err(format!("ojos de mascota desconocidos: {}", self.eyes));
        }
        if !MASCOT_GAZES.contains(&self.gaze.as_str()) {
            return Err(format!("mirada de mascota desconocida: {}", self.gaze));
        }
        if !MASCOT_ACCESSORIES.contains(&self.accessory.as_str()) {
            return Err(format!("accesorio desconocido: {}", self.accessory));
        }
        let hex = self.color.strip_prefix('#').unwrap_or("");
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "color inválido: {} (se espera #rrggbb)",
                self.color
            ));
        }
        Ok(())
    }
}

/// Lo que se puede elegir al crear o editar un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// `true` lo convierte en el interlocutor principal (el anterior deja de serlo).
    #[serde(default)]
    pub is_front: bool,
    /// `None` → `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Contenido de `SOUL.md`. Al crear, `None` lo deja vacío; al editar, `None` lo deja como
    /// está y `Some` lo sustituye (`""` lo vacía).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soul: Option<String>,
    /// Contenido de `AGENTS.md`, con las mismas reglas que `soul`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<MascotLook>,
    /// Solo en `update_bot` (#544): no tocar la mascota guardada, se mande lo que se mande en
    /// `mascot`. Sin él, `mascot` la sustituye y su ausencia la quita, como siempre.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_mascot: bool,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Esfuerzo de razonamiento (#370). Al crear, `None` lo deja en el del motor; al editar,
    /// `None` lo deja como está, `Some("")` vuelve al del motor y `Some(nivel)` lo cambia.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Configuración personal de las CLI (#372, ver [`Bot::personal_config`]). Al crear,
    /// `None` es apagada; al editar, `None` la deja como está.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_config: Option<bool>,
    /// Omite el saludo y el formulario automáticos. Solo afecta a `create_bot`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_welcome: bool,
}

impl From<&Bot> for BotSpec {
    /// La configuración actual de un bot, para editar solo una parte.
    fn from(b: &Bot) -> Self {
        Self {
            name: b.name.clone(),
            template: b.template.clone(),
            is_front: b.is_front,
            engine: Some(b.engine.clone()),
            model: b.model.clone(),
            soul: b.soul.clone(),
            instructions: b.instructions.clone(),
            workdir: b.workdir.clone(),
            mascot: b.mascot.clone(),
            keep_mascot: false,
            capabilities: b.capabilities.clone(),
            effort: b.effort.clone(),
            personal_config: Some(b.personal_config),
            skip_welcome: false,
        }
    }
}

impl BotSpec {
    /// Especificación mínima: solo el nombre, todo lo demás por defecto.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            template: None,
            is_front: false,
            engine: None,
            model: None,
            soul: None,
            instructions: None,
            workdir: None,
            mascot: None,
            keep_mascot: false,
            capabilities: Vec::new(),
            effort: None,
            personal_config: None,
            skip_welcome: false,
        }
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    /// Sin `#`. Ej.: `general`.
    pub name: String,
    pub created_at_ms: i64,
    /// Si es la conversación directa con un bot, ese bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<BotId>,
    /// Una línea que dice para qué es el canal (solo para las personas; al prompt van sus
    /// instrucciones, [`CHANNEL_FILE`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Carpeta de trabajo del canal: el directorio de los turnos que se atienden en él si el
    /// bot no tiene una tarea activa (va por delante del `workdir` del bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// Bots del canal, en orden. Vacío: el canal es de todo el equipo. Ver
    /// [`Request::SendMessage`] para quién responde.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<BotId>,
    /// Archivado: no se lista ni admite mensajes; su historial se conserva.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// Cómo responden los bots (ver [`ReplyMode`]). Por defecto, `single`.
    #[serde(default, skip_serializing_if = "ReplyMode::is_single")]
    pub reply_mode: ReplyMode,
    /// Respuestas encadenadas entre bots por cada mensaje de la persona. `None`:
    /// [`DEFAULT_MAX_BOT_REPLIES`]. `0` desactiva los traspasos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bot_replies: Option<u32>,
}

impl Channel {
    /// Límite efectivo de respuestas encadenadas entre bots.
    pub fn bot_reply_limit(&self) -> u32 {
        self.max_bot_replies
            .unwrap_or(DEFAULT_MAX_BOT_REPLIES)
            .min(MAX_BOT_REPLIES)
    }
}

/// Tamaño de lote de `ListChannelPages`, ordenado por ID descendente.
pub const CHANNEL_PAGES_BATCH: usize = 50;
/// Límite del título en bytes.
pub const MAX_PAGE_TITLE_BYTES: usize = 200;
/// Límite por revisión, en bytes. Cabe en una línea del protocolo incluso con escapes JSON.
pub const MAX_PAGE_MARKDOWN_BYTES: usize = 64 * 1024;

/// Metadatos de la última revisión de una página, sin cargar el cuerpo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPageSummary {
    pub id: Uuid,
    pub title: String,
    pub version: u32,
}

/// Última revisión de una página.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPage {
    #[serde(flatten)]
    pub summary: ChannelPageSummary,
    pub markdown: String,
}

/// Instrucciones compartidas de un canal: `<datos>/channels/<id>/CHANNEL.md`. Van al prompt
/// de sistema de los turnos del canal, detrás de la identidad del bot.
pub const CHANNEL_FILE: &str = "CHANNEL.md";
/// Tamaño máximo de `CHANNEL.md`.
pub const MAX_CHANNEL_BYTES: usize = 16 * 1024;
/// Longitud máxima del nombre de un canal (en caracteres).
pub const MAX_CHANNEL_NAME: usize = 40;
/// Longitud máxima de la descripción de un canal (en caracteres).
pub const MAX_CHANNEL_DESCRIPTION: usize = 200;

/// Lo que se elige al crear un canal ([`Request::CreateChannel`]). Solo `name` es obligatorio.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSpec {
    /// Con o sin `#`. Se guarda en minúsculas y con guiones en lugar de espacios.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Bots del canal (ids de bots activos). Vacío: todo el equipo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<BotId>,
    /// Contenido de su `CHANNEL.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Carpeta de trabajo (admite `~/`; tiene que existir).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// Modo de respuesta (por defecto, `single`).
    #[serde(default, skip_serializing_if = "ReplyMode::is_single")]
    pub reply_mode: ReplyMode,
    /// Respuestas encadenadas entre bots (de 0 a [`MAX_BOT_REPLIES`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bot_replies: Option<u32>,
}

impl ChannelSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            members: Vec::new(),
            instructions: None,
            workdir: None,
            reply_mode: ReplyMode::Single,
            max_bot_replies: None,
        }
    }
}

// ─────────────────────────── Plantillas ───────────────────────────

/// Plantilla de bot del catálogo (`prompts/templates/<id>/`). Solo rellena un bot nuevo:
/// después todo es editable y el daemon no decide nada según ella.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotTemplate {
    /// Nombre de su carpeta (`developer`, `writer`…). Es lo que se guarda en `Bot.template`.
    pub id: String,
    /// Nombre para mostrar («Programador»).
    pub name: String,
    /// Nombre corto para listas estrechas, si `name` es largo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    /// Grupo de la galería: uno de [`TEMPLATE_GROUPS`].
    pub group: String,
    /// Una línea para la tarjeta de la galería.
    pub blurb: String,
    /// Su `SOUL.md`.
    pub soul: String,
    /// Su `AGENTS.md`.
    pub instructions: String,
    /// Capacidades de herramienta sugeridas. Se conceden solo si quien crea el bot las deja.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Mascota sugerida (el accesorio es solo una sugerencia).
    pub mascot: MascotLook,
}

/// Un miembro del equipo inicial. La plantilla aporta identidad y capacidades.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitialTeamMember {
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Resultado original, conservado para repetir la petición.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitialTeamBot {
    pub template: String,
    pub bot_id: BotId,
    pub name: String,
    pub created: bool,
}

/// Grupos de la galería de plantillas, en orden: (id, nombre).
pub const TEMPLATE_GROUPS: [(&str, &str); 5] = [
    ("office", "Oficina"),
    ("marketing", "Marketing"),
    ("personal", "Personal"),
    ("dev", "Desarrollo"),
    ("team", "Equipo"),
];

/// Grupo de la galería ([`Reply::Templates`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateGroup {
    pub id: String,
    pub name: String,
}

/// Conjunto de reglas de revisión listo para un bot revisor (#412): «Rust estricto»,
/// «Seguridad»… Vive en `prompts/review-rules/<id>.md`, se embebe en el daemon y viaja con
/// [`Reply::Templates`]. La app lo mete en el `AGENTS.md` del revisor entre las marcas
/// [`review_rules_open`] y [`review_rules_close`], para poder quitarlo o actualizarlo.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRuleSet {
    /// `rust-estricto`, `seguridad`…
    pub id: String,
    /// Nombre para mostrar («Rust estricto»).
    pub name: String,
    /// Una línea: para qué sirve.
    pub blurb: String,
    /// Versión de su cabecera `<!-- omabot-prompt: review-rules.<id> vN -->`.
    pub version: u32,
    /// Las reglas, en Markdown (sin la cabecera).
    pub text: String,
}

/// Marca de inicio de un conjunto de reglas de revisión dentro de `AGENTS.md`.
pub fn review_rules_open(id: &str, version: u32) -> String {
    format!("<!-- omabot-review-rules: {id} v{version} -->")
}

/// Marca de fin de un conjunto de reglas de revisión dentro de `AGENTS.md`.
pub fn review_rules_close(id: &str) -> String {
    format!("<!-- /omabot-review-rules: {id} -->")
}

// ─────────────────────────── Secretos ───────────────────────────

/// Estado de la API HTTP local, sin credenciales.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiApiStatus {
    pub enabled: bool,
    pub port: u16,
    /// URL base con /v1. Ausente si no está escuchando.
    pub base_url: Option<String>,
}

/// Valor secreto (clave de API, token) que viaja por el socket administrativo. Los secretos
/// se guardan en el llavero del sistema. `Debug` no muestra el valor.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString([oculto])")
    }
}

// ─────────────────────────── Motores ───────────────────────────

/// Estado de un motor en el catálogo (espejo de `omabot_engines::EngineStatus`).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EngineStatus {
    Ready,
    NotInstalled,
    NeedsLogin,
    Broken {
        detail: String,
    },
    NeedsApiKey,
    /// API sin probar o CLI cuya sesión no se puede comprobar.
    Unchecked,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub display_name: String,
}

/// Ficha de un motor: lo que detecta el daemon más su configuración (sin secretos).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineEntry {
    pub id: String,
    pub display_name: String,
    /// `cli` o `api`.
    pub kind: String,
    pub available: bool,
    pub status: EngineStatus,
    /// Si es true, ready y needs_login solo describen la sesión personal de la CLI base, no la de un bot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub personal_session_only: bool,
    /// Está instalado, pero tarda en contestar: se sigue comprobando en segundo plano y `status`
    /// aún puede cambiar. Falta en daemons anteriores.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Próximo paso del diagnóstico, si lo hay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    /// URL base configurada para motores de API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// URL base que se usa si no se configura ninguna.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_base_url: Option<String>,
    /// Hay una clave guardada en el llavero.
    #[serde(default)]
    pub has_api_key: bool,
    /// El motor necesita clave para funcionar.
    #[serde(default)]
    pub needs_api_key: bool,
    /// Comando sugerido para instalar o actualizar la CLI (#230). omaBOT no lo ejecuta: la
    /// persona lo copia a su terminal si quiere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<EngineInstallHint>,
}

/// Cómo instalar o actualizar la CLI de un motor (#230). Solo una sugerencia.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInstallHint {
    /// `install` o `update`.
    pub action: String,
    /// `npm`, `pacman` u `official` (instalador oficial). Solo hay sugerencia si el origen
    /// se confirma.
    pub method: String,
    /// Comando para copiar a una terminal. Se arma con constantes y nombres de paquete
    /// validados; nunca con rutas ni texto sin sanear.
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Resultado de «Probar conexión» (motor o complemento).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionTest {
    pub ok: bool,
    pub detail: String,
    /// Cuenta con la que se ha conectado (complementos de forja).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// Modelos que anuncia el servidor (motores de API).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ModelEntry>,
}

// ───────────────────────── Complementos ─────────────────────────

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    Github,
    Gitea,
}

impl PluginKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginKind::Github => "github",
            PluginKind::Gitea => "gitea",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "github" => PluginKind::Github,
            "gitea" => PluginKind::Gitea,
            _ => return None,
        })
    }
}

/// Configuración no secreta de un complemento.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginConfig {
    /// API de la forja. GitHub: vacío = github.com; GitHub Enterprise: `https://host/api/v3`.
    /// Gitea/Forgejo: URL de la instancia (obligatoria).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Repositorio por defecto, `propietario/nombre`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_repo: Option<String>,
    /// Cuenta del token en la forja (sin `@`). Opcional: se usa para asignar issues cuando
    /// `whoami` falla, p. ej. con un token de Gitea sin `read:user` (#302).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

/// Integración registrada en el daemon. Los secretos viven en el llavero; aquí solo se dice
/// cuáles hay guardados.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    pub id: String,
    pub kind: PluginKind,
    pub display_name: String,
    pub enabled: bool,
    pub config: PluginConfig,
    /// Nombres de los secretos guardados (p. ej. `token`), nunca sus valores.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Cuenta confirmada en la última prueba de conexión correcta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    pub created_at_ms: i64,
}

/// Quién escribió un mensaje.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Author {
    Human,
    Bot {
        bot_id: BotId,
    },
    /// El propio daemon: avisos automáticos (p. ej. un PR fusionado, #306). No es la persona
    /// ni un bot; los clientes lo pintan aparte.
    System,
}

impl Author {
    /// ¿Lo ha escrito la persona?
    pub fn is_human(&self) -> bool {
        matches!(self, Author::Human)
    }

    /// ¿Es un aviso del daemon?
    pub fn is_system(&self) -> bool {
        matches!(self, Author::System)
    }
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    /// Identidad del envío humano, si se conoce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    pub channel_id: ChannelId,
    pub author: Author,
    pub text: String,
    /// Motor y modelo confirmados para esta respuesta; ausentes si se desconocen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Respuesta a la que acompaña un aviso de cambio de IA, sin convertirlo en reintento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_for: Option<MessageId>,
    /// Destinatario explícito de un envío directo entre bots, incluso en #general.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_bot_id: Option<BotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<MessageId>,
    /// Mensajes que contesta esta respuesta (puede incluir el mensaje de `in_reply_to`).
    #[serde(default, skip_serializing_if = "option_vec_is_empty")]
    pub replies_to: Option<Vec<MessageId>>,
    pub created_at_ms: i64,
    /// Ficheros adjuntos (fichas; el contenido se pide con [`Request::GetAttachment`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

fn option_vec_is_empty<T>(value: &Option<Vec<T>>) -> bool {
    value.as_ref().is_none_or(Vec::is_empty)
}

/// Versión del formato de [`DoctorReport`]. Sube solo si un cambio rompe a quien lo lee;
/// comprobaciones nuevas (otro `id`) no la cambian.
pub const DOCTOR_SCHEMA_VERSION: u32 = 1;
/// Comprobaciones con identidades de forja, exclusivas del diagnóstico local.
pub const DOCTOR_FORGE_ACCOUNT_PREFIX: &str = "forge_account.";

/// Diagnóstico del entorno (`omabot doctor`, #26). Formato estable para la CLI y la app
/// (`omabot doctor --json`). Sin secretos; las rutas del directorio personal salen con `~`.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub schema_version: u32,
    /// `false` si alguna comprobación crítica ha fallado (`omabot doctor` sale con 1).
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
    /// Motor del bot principal. Lo rellena el daemon; falta en los anteriores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front_engine: Option<DoctorFrontEngine>,
    /// Si se puede empezar a usar omaBOT o qué paso falta. La calcula la CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<DoctorConclusion>,
}

/// Motor con el que trabaja el bot principal, según el catálogo ya sondeado. Sin URL ni claves.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorFrontEngine {
    /// Nombre del bot.
    pub bot: String,
    /// Motor ya resuelto (nunca `default`). Vacío: sin asignar.
    pub engine: String,
    pub display_name: String,
    /// `cli` o `api`.
    pub kind: String,
    pub status: EngineStatus,
    pub model: DoctorModelStatus,
    /// Su clave se guarda en el llavero, así que lo necesita para trabajar.
    pub uses_keyring: bool,
    /// Paso que propone el catálogo, ya redactado.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
}

/// Modelo elegido en la ficha de un bot.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorModelStatus {
    /// El motor elige uno si la ficha no lo indica.
    Optional,
    Selected,
    /// El motor exige un modelo y la ficha no lo tiene.
    NotSelected,
    /// El servicio local responde, pero no tiene ese modelo (o ninguno).
    NotAvailable,
}

/// Conclusión de `omabot doctor`: listo, o el primer paso que falta.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorConclusion {
    pub ready: bool,
    /// «Listo para usar», «Casi listo» o «Falta un paso».
    pub title: String,
    pub detail: String,
    /// Qué hacer y dónde (pantalla de la app o comando).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    /// Documento del repositorio con más ayuda.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<String>,
    /// Qué bloquea: `daemon`, `database`, `engine.codex`, `keyring`…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
}

/// Estado del llavero, en una sonda o en un error de acceso.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyringStatus {
    Ready,
    TemporaryBackend,
    NoProvider,
    NoDbus,
    Locked,
    NoCollection,
    Cancelled,
    Timeout,
    Other,
    WriteUncertain,
}

impl DoctorReport {
    pub fn new(checks: Vec<DoctorCheck>) -> Self {
        Self {
            schema_version: DOCTOR_SCHEMA_VERSION,
            ok: !checks
                .iter()
                .any(|check| check.critical && check.status == DoctorStatus::Failed),
            checks,
            front_engine: None,
            conclusion: None,
        }
    }
}

/// Resultado de una comprobación: `ok`, `warning` (funciona, pero conviene mirarlo), `failed`
/// o `unavailable` (no aplica o no se ha podido comprobar).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoctorStatus {
    Ok,
    Warning,
    Failed,
    Unavailable,
}

/// Una comprobación. `id` es estable (`daemon`, `protocol`, `data_dir`, `database`,
/// `engine.claude`, `forge.<id>`, `repo.check_script`…); `detail` y `suggestion`, texto para
/// la persona.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorCheck {
    pub id: String,
    pub status: DoctorStatus,
    /// Si falla, omaBOT no puede trabajar bien: cuenta para [`DoctorReport::ok`].
    pub critical: bool,
    pub detail: String,
    /// Cómo arreglarlo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// Lo que aporta el daemon a un informe de fallo local (`omabot bugreport`, #27). Todo va
/// redactado con los patrones y los secretos vivos del daemon, y con `~` en lugar del
/// directorio personal. Nada sale de la máquina: la CLI lo escribe en un fichero local.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugReportData {
    pub daemon_version: String,
    pub protocol_version: u32,
    /// Esquema de la base de datos aplicado y el último que conoce el binario.
    pub schema_version: u32,
    pub latest_schema_version: u32,
    pub default_engine: String,
    /// De dónde salen las líneas de log: `file`, `journal` o `none`.
    pub log_source: String,
    /// Últimas líneas del log del daemon, de la más antigua a la más reciente.
    #[serde(default)]
    pub log_lines: Vec<String>,
    /// Errores recientes de la línea de tiempo de los bots, del más reciente al más antiguo.
    #[serde(default)]
    pub recent_errors: Vec<BugReportError>,
}

/// Un error reciente de un bot (línea de tiempo), ya redactado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugReportError {
    pub ts_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    pub message: String,
}

/// Líneas de log por defecto de `bug_report`.
pub const DEFAULT_BUGREPORT_LOG_LINES: u32 = 200;
/// Tope de líneas de log de `bug_report`.
pub const MAX_BUGREPORT_LOG_LINES: u32 = 2000;

// ─────────────────────────── Peticiones ───────────────────────────

/// Una conexión abierta con el daemon ([`Request::ListClients`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    /// Número de la conexión (creciente, solo en memoria: vuelve a empezar al reiniciar).
    pub conn_id: u64,
    /// Nombre del cliente en su `hello` (vacío si aún no se ha presentado).
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    /// Proceso del otro extremo (`SO_PEERCRED`), si se conoce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i32>,
    /// Arranque del proceso en ticks desde el arranque del sistema (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_start_ticks: Option<u64>,
    /// Ruta del ejecutable observado al aceptar el socket, si se pudo leer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_executable: Option<String>,
    pub connected_at_ms: i64,
}

/// Caracteres que se guardan como mucho del nombre y la versión de un cliente.
pub const MAX_CLIENT_FIELD_CHARS: usize = 64;

/// Estado del receptor de forja, sin datos del llavero.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeWebhookStatus {
    pub enabled: bool,
    pub url: Option<String>,
    pub plugin: Option<String>,
    pub repos: Vec<String>,
}

/// Sobre de toda petición del cliente.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientMessage {
    /// Lo elige el cliente; el daemon lo devuelve en la respuesta.
    pub id: u64,
    pub req: Request,
}

/// Contenido de una presentación PPTX generada por el daemon.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PptxPresentation {
    pub title: String,
    pub objective: String,
    pub results: Vec<PptxResultValue>,
    pub explanation: String,
    pub proposals: Vec<String>,
    pub decision: String,
    #[serde(default)]
    pub assumptions: Vec<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PptxResultValue {
    pub label: String,
    pub value: Option<String>,
    pub unit: Option<String>,
    pub source: String,
    pub period: String,
}

/// Compromiso revisado de un acta de texto, con cita a líneas de la fuente.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinutesEntryInput {
    pub status: MinutesEntryStatus,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    pub line_start: usize,
    pub line_end: usize,
    pub excerpt: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PptxSlideKind {
    Objective,
    Results,
    Explanation,
    Proposals,
    Decision,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MinutesEntryStatus {
    Accepted,
    Pending,
    Rejected,
}

/// Diferencia de una tarea vinculada al acta respecto a su versión anterior.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinutesTaskChange {
    pub task: Task,
    pub title: String,
    pub previous_title: Option<String>,
    pub description: Option<String>,
    pub previous_description: Option<String>,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Guarda únicamente acuerdos aceptados de una revisión local de acta.
    ImportMinutes {
        source: String,
        version: String,
        /// Texto original necesario para verificar las citas antes de crear tareas.
        #[serde(default)]
        source_text: String,
        #[serde(default)]
        partial_transcript: bool,
        #[serde(default)]
        entries: Vec<MinutesEntryInput>,
    },
    /// Confirma una propuesta de acta creada por el daemon.
    ConfirmMinutesImport {
        proposal_id: Uuid,
    },
    /// Página reciente (por defecto) o ascendente desde `after`, para exportar.
    ListReceipts {
        #[serde(default)]
        before: Option<i64>,
        #[serde(default)]
        after: Option<i64>,
        #[serde(default)]
        through: Option<i64>,
    },
    VerifyReceipts,
    /// Consulta la última ejecución del modo objetivo de una tarea.
    GetTaskGoal {
        task_id: TaskId,
    },
    /// La persona fija el objetivo y arranca una ejecución acotada.
    StartTaskGoal {
        task_id: TaskId,
        spec: GoalSpec,
    },
    /// Biblioteca local de un bot (distinta de los ficheros de identidad).
    ListBotLibrary {
        bot_id: BotId,
    },
    /// Lee un fichero autorizado a trozos para previsualizarlo o abrir una copia.
    ReadBotLibraryFile {
        bot_id: BotId,
        file: LibraryFileRef,
        #[serde(default)]
        offset: u64,
    },
    /// Genera un DOCX local de una revisión y lo guarda como una nueva entrada de Biblioteca.
    ExportOfficeReportDocx {
        bot_id: BotId,
        title: String,
        revision: u32,
        markdown: String,
        #[serde(default)]
        allowed_origins: Vec<String>,
        #[serde(default)]
        comments: Vec<OfficeReportComment>,
    },
    /// Genera un PDF local de una revisión y lo guarda como una nueva entrada de Biblioteca.
    ExportOfficeReportPdf {
        bot_id: BotId,
        title: String,
        revision: u32,
        markdown: String,
        #[serde(default)]
        allowed_origins: Vec<String>,
        #[serde(default)]
        comments: Vec<OfficeReportComment>,
    },
    /// Aplica una plantilla local a una revisión y guarda el par DOCX y PDF de la misma
    /// instantánea como versiones nuevas de Biblioteca: o se guardan los dos o ninguno.
    ExportOfficeReportTemplate {
        bot_id: BotId,
        title: String,
        revision: u32,
        markdown: String,
        #[serde(default)]
        allowed_origins: Vec<String>,
        template: OfficeReportTemplate,
    },
    /// Genera un XLSX nuevo desde CSV y lo guarda como versión de Biblioteca.
    ExportCsvXlsx {
        bot_id: BotId,
        title: String,
        csv: String,
    },
    /// Genera una presentación editable y la guarda como nueva versión de Biblioteca.
    ExportPptx {
        bot_id: BotId,
        presentation: PptxPresentation,
        #[serde(default)]
        order: Vec<PptxSlideKind>,
    },
    /// Saludo y negociación de versión. Debería ser lo primero que envía un cliente.
    Hello {
        protocol_version: u32,
        /// Nombre libre del cliente (`omabot-cli`, `omarchy-shell`…), para logs y para
        /// [`Request::ListClients`].
        #[serde(default)]
        client: String,
        /// Versión del cliente (opcional, libre), para [`Request::ListClients`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_version: Option<String>,
    },
    Status,
    /// Conexiones abiertas con el daemon y el cliente que se presentó en cada una (#187).
    ListClients,
    /// Diagnóstico del entorno del daemon (#26): datos, base de datos, motores, forjas,
    /// repositorios, log y llavero. Comprueba versiones y conexiones; no lanza turnos.
    Doctor {
        /// Identidades de forja en el diagnóstico local, nunca en el informe compartible.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_forge_accounts: bool,
    },
    /// Consulta repetible y sin diálogos para la guía de conexión de motores.
    CheckKeyring,
    /// Material para un informe de fallo local (#27): versiones, log y errores recientes,
    /// redactados. `log_lines` por defecto [`DEFAULT_BUGREPORT_LOG_LINES`], como mucho
    /// [`MAX_BUGREPORT_LOG_LINES`].
    BugReport {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_lines: Option<u32>,
    },
    ListBots,
    /// Crea un bot (y su canal directo). Solo `name` es obligatorio.
    CreateBot(BotSpec),
    /// Crea o reutiliza un bot activo por plantilla, como parte del primer arranque.
    CreateInitialTeam {
        request_id: Uuid,
        members: Vec<InitialTeamMember>,
    },
    /// Sustituye la configuración de un bot. El principal no puede dejar de serlo sin más:
    /// hay que marcar otro como principal.
    UpdateBot {
        id: BotId,
        #[serde(flatten)]
        spec: BotSpec,
    },
    /// Actualiza solo si el bot aún coincide con la instantánea del cliente.
    UpdateBotChecked {
        id: BotId,
        expected: Box<Bot>,
        #[serde(flatten)]
        spec: BotSpec,
    },
    /// Compara ficha y archivos antes de guardar el conjunto.
    UpdateBotComposite {
        id: BotId,
        expected: Box<Bot>,
        expected_soul: IdentitySnapshot,
        expected_agents: IdentitySnapshot,
        new_soul: String,
        new_agents: String,
        #[serde(flatten)]
        spec: BotSpec,
    },
    /// Cierra el primer arranque sin cambiar la configuración de Coordi.
    DismissOnboarding {
        bot_id: BotId,
    },
    /// Retira un bot del equipo (su historial se conserva). El principal solo se puede retirar
    /// si a la vez se designa otro con `new_front`.
    DeleteBot {
        id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_front: Option<BotId>,
    },
    /// Convierte a `bot_id` en el bot principal (el anterior deja de serlo). La capacidad
    /// `coordination` no se traspasa sola: con `grant_coordination` se le da también.
    /// Responde [`Reply::Bot`] con el nuevo principal.
    SetFront {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        grant_coordination: bool,
    },
    /// Ficheros de identidad de un bot ([`BOT_FILES`]). Responde [`Reply::BotFiles`].
    GetBotFiles {
        bot_id: BotId,
    },
    /// Escribe uno de los ficheros de identidad de un bot (`name`: uno de [`BOT_FILES`]).
    /// Responde [`Reply::BotFile`].
    PutBotFile {
        bot_id: BotId,
        name: String,
        content: String,
    },
    /// `USER.md`, común a todos los bots. Responde [`Reply::UserFile`].
    GetUserFile,
    /// Escribe `USER.md`. Responde [`Reply::UserFile`].
    PutUserFile {
        content: String,
    },
    /// Entradas de la memoria (`MEMORY.md`) de un bot. Responde [`Reply::Memory`].
    ListMemory {
        bot_id: BotId,
    },
    /// Apunta una entrada a mano (origen `persona`, fecha de hoy). Responde [`Reply::Memory`]
    /// y emite `memory_changed`.
    AddMemory {
        bot_id: BotId,
        text: String,
        /// Caduca al acabar este día (`AAAA-MM-DD`, #374).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<String>,
    },
    /// Cambia el texto de la entrada `id` (conserva fecha y origen). Responde
    /// [`Reply::Memory`]; si la entrada ya no está así, `not_found`.
    UpdateMemory {
        bot_id: BotId,
        id: String,
        text: String,
    },
    /// Borra la entrada `id`. Responde [`Reply::Memory`].
    ForgetMemory {
        bot_id: BotId,
        id: String,
    },
    /// Borra toda la memoria del bot (deja `MEMORY.md` vacío). Responde [`Reply::Memory`].
    ClearMemory {
        bot_id: BotId,
    },
    /// Fija (o suelta) la entrada `id` (#374): el ordenado no toca las fijadas. Con `until`,
    /// además, le pone caducidad (`""` la quita). Responde [`Reply::Memory`].
    PinMemory {
        bot_id: BotId,
        id: String,
        pinned: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<String>,
    },
    /// Ordenado de la memoria de un bot (#374): configuración, última pasada y copias para
    /// deshacer. → [`Reply::MemoryTidy`].
    GetMemoryTidy {
        bot_id: BotId,
    },
    /// Cambia la configuración del ordenado. → [`Reply::MemoryTidy`] y emite
    /// `memory_tidy_changed`.
    SetMemoryTidy {
        bot_id: BotId,
        config: MemoryTidyConfig,
    },
    /// Ordena ya la memoria del bot (aunque no haya cambiado ni toque). Corre en segundo
    /// plano: → [`Reply::MemoryTidy`] con `running`; el final llega en `memory_tidy_changed`
    /// (y la propuesta, en `suggestion_changed`). `conflict` si ya hay una en marcha o sin
    /// decidir.
    RunMemoryTidy {
        bot_id: BotId,
    },
    /// Deshace el último cambio automático de la memoria (un ordenado aceptado o las
    /// caducadas): vuelve a la copia de antes. → [`Reply::Memory`].
    UndoMemory {
        bot_id: BotId,
    },
    /// Propuestas de los bots para `USER.md`: las pendientes (o todas con `all`), de la más
    /// antigua a la más nueva. Responde [`Reply::ProfileProposals`].
    ListProfileProposals {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// Acepta una propuesta pendiente: añade su texto (o `edited_text`, si la persona lo ha
    /// cambiado) al final de `USER.md`. Responde [`Reply::ProfileProposalAccepted`] y emite
    /// `profile_proposal_changed`. Si ya estaba decidida, `conflict`.
    AcceptProfileProposal {
        id: ProfileProposalId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edited_text: Option<String>,
    },
    /// Rechaza una propuesta pendiente (`USER.md` no cambia). Responde
    /// [`Reply::ProfileProposal`] y emite `profile_proposal_changed`.
    RejectProfileProposal {
        id: ProfileProposalId,
    },
    /// Propuestas de cambio de configuración entre bots (`bot_update`, #201): las pendientes
    /// (o todas con `all`), de la más antigua a la más nueva; con `bot_id`, solo las de ese
    /// bot. Responde [`Reply::BotProposals`].
    ListBotProposals {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    /// Acepta una propuesta pendiente: aplica sus cambios y registra una versión nueva.
    /// Responde [`Reply::BotProposalAccepted`] y emite `bot_proposal_changed` y `bot_updated`.
    /// Si ya estaba decidida, o la configuración ha cambiado desde entonces, `conflict`.
    AcceptBotProposal {
        id: BotProposalId,
    },
    /// Rechaza una propuesta pendiente (la configuración no cambia). Responde
    /// [`Reply::BotProposal`] y emite `bot_proposal_changed`.
    RejectBotProposal {
        id: BotProposalId,
    },
    /// Historial de configuración de un bot, de la versión más nueva a la más antigua, con el
    /// diff de cada una respecto a la anterior. Responde [`Reply::BotVersions`].
    ListBotVersions {
        bot_id: BotId,
        /// Cuántas (por defecto [`DEFAULT_BOT_VERSIONS`], como mucho [`MAX_BOT_VERSIONS`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Vuelve a la configuración de la versión `version`, lo que crea una versión nueva.
    /// Responde [`Reply::BotReverted`] y emite `bot_updated`.
    RevertBot {
        bot_id: BotId,
        version: u32,
    },
    /// Reglas de permisos de un bot (#69), en orden. Responde [`Reply::PermissionRules`].
    ListPermissionRules {
        bot_id: BotId,
    },
    /// Sustituye las reglas de permisos de un bot (añadir, editar, quitar y ordenar se hacen
    /// mandando la lista entera). Queda como versión de su configuración. Responde
    /// [`Reply::PermissionRules`] y emite `permission_rules_changed`.
    SetPermissionRules {
        bot_id: BotId,
        rules: Vec<PermissionRule>,
    },
    /// Añade las reglas de serie que le falten a un bot programador.
    ApplyDeveloperPermissionRules {
        bot_id: BotId,
    },
    /// Estado de la explicación orientativa de órdenes desconocidas (#554).
    GetApprovalDescription,
    GetUtilityModels,
    SetUtilityModel {
        usage: UtilityUse,
        choice: UtilityChoice,
    },
    TestUtilityModel {
        usage: UtilityUse,
    },
    /// Propone un bot a partir de una frase con el motor auxiliar general (#1605). Con
    /// `current` y `change`, ajusta ese borrador; con `current` solo, propone otro distinto. No
    /// crea nada. Responde [`Reply::BotDraft`].
    DraftBot {
        /// Lo elige el cliente, para poder cancelarla.
        request_id: Uuid,
        phrase: String,
        /// Motor auxiliar que vio la persona antes de pedirlo: si ha cambiado, no se llama.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_engine: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<Box<BotDraft>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<String>,
    },
    DraftBotEdit {
        request_id: Uuid,
        bot_id: BotId,
        phrase: String,
        expected_engine: String,
    },
    ProposeBotEdit {
        bot_id: BotId,
        request_id: Uuid,
        edit: Box<bot_draft::BotEdit>,
    },
    AcceptBotEdit {
        id: BotProposalId,
    },
    /// Cancela una propuesta en marcha. Responde [`Reply::BotDraftCancelled`].
    CancelBotDraft {
        request_id: Uuid,
    },
    /// Bots diseñados en un chat (`design_propose`, #1771): el que espera a la persona y los que
    /// ya creó. Responde [`Reply::BotDesigns`].
    ListBotDesigns {
        channel_id: ChannelId,
    },
    /// Crea el bot de un diseño con lo que la persona ha dejado en la ficha, permisos incluidos.
    /// Un diseño se crea una sola vez: repetirla devuelve el mismo bot. Responde [`Reply::Bot`].
    CreateDesignedBot {
        design_id: Uuid,
        spec: Box<BotSpec>,
    },
    /// Activa o desactiva la explicación orientativa (#554).
    SetApprovalDescription {
        enabled: bool,
    },
    /// Estado del interruptor de auto-revisión del bot (#209).
    GetApprovalReview {
        bot_id: BotId,
    },
    /// Cambia el interruptor de auto-revisión del bot (#209). Solo por el socket de control.
    SetApprovalReview {
        bot_id: BotId,
        enabled: bool,
    },
    /// Modo de permisos #448. Sin bot, consulta el ajuste global.
    GetPermissionMode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    /// Modo de permisos #448. Sin modo, vuelve al valor por defecto (o a heredar).
    SetPermissionMode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<PermissionMode>,
    },
    /// Convierte una aprobación automática de la actividad en una regla exacta de preguntar.
    AskNextAutomaticPermission {
        entry_id: i64,
    },
    /// Motores de respaldo de un bot (#40). → [`Reply::Fallback`].
    GetFallback {
        bot_id: BotId,
    },
    /// Cambia los motores de respaldo de un bot. → [`Reply::Fallback`].
    SetFallback {
        bot_id: BotId,
        fallback: FallbackConfig,
    },
    /// Modo del escáner de inyección de un bot (#71). → [`Reply::InjectionMode`].
    GetInjectionMode {
        bot_id: BotId,
    },
    /// Cambia el modo del escáner de inyección de un bot. → [`Reply::InjectionMode`].
    SetInjectionMode {
        bot_id: BotId,
        mode: InjectionMode,
    },
    /// Canales visibles: los del equipo sin archivar y los directos de bots activos.
    ListChannels,
    /// Páginas del canal (nombre o UUID). `before` pagina usando el último ID recibido.
    ListChannelPages {
        channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<Uuid>,
    },
    /// Última revisión de una página del canal.
    GetChannelPage {
        channel: String,
        page_id: Uuid,
    },
    /// Bandejas de trabajo publicadas por los bots, sin sus tareas. Solo por el socket de clientes,
    /// con la misma protección que los mensajes.
    WorkInboxList,
    /// Tareas de la bandeja que ha publicado un bot. Solo por el socket de clientes.
    WorkInboxGet {
        bot_id: BotId,
    },
    /// La persona pide al bot que cambie en su origen una tarea de su última lista publicada.
    /// Deja el encargo en el chat del bot; repetirlo mientras sigue pedido no manda otro. Solo por
    /// el socket de clientes. Responde [`Reply::WorkInbox`].
    WorkInboxAsk {
        bot_id: BotId,
        item_id: String,
        action: work_inbox::Action,
    },
    /// Crea un canal del equipo. Responde [`Reply::Channel`] y emite `channel_created`.
    CreateChannel(ChannelSpec),
    /// Cambia un canal del equipo (`channel`: nombre o UUID). Los campos ausentes no se tocan;
    /// `description`, `instructions` y `workdir` vacíos se borran. `#general` no se puede
    /// renombrar. Responde [`Reply::Channel`] y emite `channel_updated`.
    UpdateChannel {
        channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        members: Option<Vec<BotId>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workdir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_mode: Option<ReplyMode>,
        /// De 0 a [`MAX_BOT_REPLIES`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bot_replies: Option<u32>,
    },
    /// Archiva un canal del equipo (o lo recupera con `archived: false`). Ni `#general` ni
    /// los directos se archivan. Responde [`Reply::Channel`] y emite `channel_updated`.
    ArchiveChannel {
        channel: String,
        #[serde(default = "yes")]
        archived: bool,
    },
    /// Un canal con sus instrucciones (`CHANNEL.md`). Responde [`Reply::ChannelInfo`].
    GetChannel {
        channel: String,
    },
    /// Catálogo de plantillas de bots. Responde [`Reply::Templates`].
    ListTemplates,
    ExportTemplate {
        source: sharing::ShareSource,
    },
    /// Convierte y revisa ficheros externos sin crear objetos en omaBOT.
    PreviewExternalAgent {
        source: sharing::ExternalAgent,
    },
    /// Devuelve un JSON de omaBOT solo si coincide con la vista previa sin bloqueos.
    PrepareExternalDraft {
        source: sharing::ExternalAgent,
        preview_id: String,
    },
    PreviewTemplate {
        document: String,
    },
    ImportTemplate {
        document: String,
        preview_id: String,
        grants: Vec<sharing::ShareGrant>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<sharing::PackOrigin>,
    },
    /// Vista previa de los recursos de un paquete que se podrían retirar, sin modificarlos.
    PreviewPackRemoval {
        pack: String,
    },
    /// Confirma una retirada únicamente contra la vista previa que vio la persona.
    RemovePack {
        pack: String,
        preview_id: String,
    },
    /// `channel` admite nombre (`general` o `#general`) o UUID. `attachments`: adjuntos ya
    /// subidos con [`Request::UploadAttachment`] y aún sin mensaje. Con adjuntos, `text`
    /// puede ir vacío.
    ///
    /// Quién responde: en un canal directo, su bot. En un canal del equipo, según su
    /// [`ReplyMode`]; en `single` (por defecto), el primer miembro mencionado con `@nombre`;
    /// sin mención, el principal si es miembro y, si no, el primer miembro. Un canal sin
    /// miembros es de todo el equipo.
    SendMessage {
        channel: String,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentId>,
        /// Qué hacer si el bot está ocupado (#357): encolar (por defecto), dirigir el turno en
        /// curso o interrumpirlo. Un mensaje que sea entero una frase de parar
        /// ([`is_stop_phrase`]) a un bot ocupado no se encola: cancela su turno y su cola y se
        /// responde [`Reply::TurnsCancelled`]. Solo en canales directos y del equipo en modo
        /// `single`; en los chats de grupo se ignora.
        #[serde(default, skip_serializing_if = "SendMode::is_queue")]
        mode: SendMode,
        /// Mensaje del mismo canal al que responde (#382). El bot recibe a qué y a quién
        /// responde; la cita, si la hay, va en `text` como bloque Markdown (`> …`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<MessageId>,
        /// Id del envío que pone el cliente (#384, [`valid_client_id`]). Si el mismo id vuelve
        /// a llegar al mismo canal, se responde lo mismo que la primera vez sin guardar otro
        /// mensaje (mientras el daemon siga en marcha): reintentar tras un corte no duplica.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        /// Esfuerzo de razonamiento solo para el turno de este mensaje (#370), uno de
        /// [`EFFORT_LEVELS`]; si no, el del bot. El de un mensaje que encola se guarda con él.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    /// Dirige un turno concreto. No interpreta menciones ni encola si el turno ya no coincide.
    OrientTurn {
        channel_id: ChannelId,
        bot_id: BotId,
        turn_id: MessageId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<MessageId>,
    },
    /// Envía un mensaje literal al bot en su canal, en un turno independiente de CI.
    /// Responde con `MessageAccepted`, después `RunEvent` y finalmente `RunFinished`
    /// con el mismo id de petición. No requiere suscripción global.
    RunMessage {
        bot_id: BotId,
        text: String,
    },
    /// Compara o aplica una configuración declarativa sin retirar entidades no listadas.
    ApplyTeam {
        team: ci::TeamManifest,
        #[serde(default)]
        dry_run: bool,
        #[serde(default)]
        allow_capabilities: bool,
    },
    /// Sube un trozo de un adjunto. El primero va sin `upload_id` y con `name` y `size` (el
    /// total); el daemon responde [`Reply::UploadProgress`] con el `upload_id` que llevan los
    /// demás. `offset` es la posición del trozo (tiene que ser lo ya recibido) y `data` sus
    /// bytes en base64 (como mucho [`MAX_UPLOAD_CHUNK`]). El trozo con `last` cierra la
    /// subida y devuelve [`Reply::Attachment`].
    UploadAttachment {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upload_id: Option<AttachmentId>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        name: String,
        /// Tipo que cree el cliente; el daemon lo comprueba con la extensión y la magia.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime: Option<String>,
        #[serde(default)]
        size: u64,
        #[serde(default)]
        offset: u64,
        #[serde(default)]
        data: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        last: bool,
    },
    /// Lee un adjunto a trozos: `length` bytes (como mucho [`MAX_DOWNLOAD_CHUNK`]) desde
    /// `offset`. Responde [`Reply::AttachmentData`].
    GetAttachment {
        id: AttachmentId,
        #[serde(default)]
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        length: Option<u32>,
    },
    /// A partir de aquí el daemon empuja todos los [`Event`] por esta conexión.
    ///
    /// Con `after_seq` (el último [`ServerMessage::Event::seq`] que vio el cliente) el daemon
    /// reenvía antes, desde el log, los eventos guardados posteriores y luego sigue en vivo, sin
    /// huecos ni duplicados. Si faltan demasiados, contesta `resync_required` y el cliente debe
    /// recargar su estado (`list_messages`, `bot_states`…).
    Subscribe {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_seq: Option<i64>,
    },
    /// Eventos guardados en el log con `seq` posterior al dado, en orden, hasta `limit`
    /// ([`DEFAULT_EVENTS_LIMIT`] por defecto, como mucho [`MAX_EVENTS_LIMIT`]). Los deltas de
    /// texto no se guardan: el texto completo va en `message_done`.
    EventsAfter {
        seq: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Historial de un canal: los últimos `limit` mensajes en orden cronológico.
    /// `channel` admite nombre o UUID; `limit` por defecto [`DEFAULT_HISTORY_LIMIT`].
    ListMessages {
        channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Vista redactada del último mensaje del bot principal en #general.
    /// El id debe coincidir con el principal actual.
    LastBotMessage {
        bot_id: BotId,
        /// Además, sus últimos mensajes en `recent` (como mucho [`MAX_RECENT_BOT_MESSAGES`]).
        /// Un daemon anterior no lo conoce y contesta solo con el último.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recent: Option<u32>,
    },
    /// Historial alrededor de un mensaje (p. ej. un resultado de [`Request::Search`]), para
    /// saltar a él: `before` mensajes antes (por defecto [`DEFAULT_HISTORY_LIMIT`]), él y
    /// todos los de después, hasta [`MAX_HISTORY_LIMIT`] en total (si hay más después, los
    /// más recientes se quedan fuera). Responde [`Reply::Messages`] con su canal.
    ListMessagesAround {
        message_id: MessageId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u32>,
    },
    /// Búsqueda de texto completo (#129) en mensajes, memoria de los bots, tareas, rutinas y
    /// skills de la biblioteca (#412) (FTS5, sin LLM; ver [`search`]). `query`: palabras (todas tienen que aparecer, sin
    /// distinguir mayúsculas ni tildes), `"frase exacta"` y `-excluida`. `scope` por defecto
    /// `all`; `channel` (nombre o UUID) limita a los mensajes de ese canal; `limit` por defecto
    /// [`DEFAULT_SEARCH_LIMIT`], como mucho [`MAX_SEARCH_LIMIT`]. Ordena por relevancia.
    /// Responde [`Reply::SearchResults`].
    Search {
        query: String,
        #[serde(default)]
        scope: SearchScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
    },
    /// Compara y evalúa dos exportaciones CSV en memoria, sin guardarlas ni enviarlas al chat.
    SearchReportEvaluate {
        previous_name: String,
        previous_csv: SearchCsv,
        current_name: String,
        current_csv: SearchCsv,
        small_sample_threshold: u64,
        volume: u64,
    },
    /// Estado actual de la mascota de cada bot (para pintar al conectar sin esperar eventos).
    BotStates,
    /// Catálogo de motores. Se detecta una vez y se guarda; `refresh` vuelve a detectar.
    ListEngines {
        #[serde(default)]
        refresh: bool,
    },
    /// Configura un motor de API. `api_key`: nueva clave (va al llavero); `clear_api_key`: borrarla.
    SetEngineConfig {
        engine_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<SecretString>,
        #[serde(default)]
        clear_api_key: bool,
        /// Identificador aleatorio de este intento de guardar una clave.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt_id: Option<Uuid>,
    },
    /// Consulta sin escribir ni acceder al llavero. Devuelve Engine si se confirmó el intento
    /// y su clave sigue configurada, o Done si no se puede acreditar.
    CheckEngineKeySave {
        engine_id: String,
        attempt_id: Uuid,
    },
    /// Guarda en el llavero el token de `claude setup-token`. Sin token, lo revoca.
    SetClaudeSetupToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<SecretString>,
    },
    /// Prueba un motor con los valores dados o, si faltan, con los guardados.
    TestEngine {
        engine_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<SecretString>,
    },
    ListPlugins,
    /// Crea (`id` vacío) o actualiza un complemento. `token` va al llavero.
    SavePlugin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        kind: PluginKind,
        display_name: String,
        #[serde(default = "yes")]
        enabled: bool,
        #[serde(default)]
        config: PluginConfig,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<SecretString>,
        #[serde(default)]
        clear_token: bool,
    },
    /// Identidad opcional de bot para operaciones de PR. Sin token, vuelve al común.
    SetBotForgeToken {
        bot_id: BotId,
        plugin_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<SecretString>,
    },
    DeletePlugin {
        id: String,
    },
    /// Prueba la conexión de un complemento guardado (en forjas: `whoami`).
    TestPlugin {
        id: String,
    },
    /// Herramientas que puede usar el bot del token (las usa `omabotd mcp`).
    ToolList {
        token: ToolToken,
        bot_id: BotId,
    },
    /// Ejecuta una herramienta en nombre del bot del token. `args` es un objeto JSON.
    ToolCall {
        token: ToolToken,
        bot_id: BotId,
        name: String,
        #[serde(default)]
        args: serde_json::Value,
    },
    /// Tareas, de la más reciente a la más antigua. Filtros opcionales por estado y por bot
    /// asignado.
    ListTasks {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<TaskState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    GetTask {
        id: TaskId,
    },
    /// La persona cancela una tarea que sigue sin bot asignado.
    CancelUnassignedTask {
        task_id: TaskId,
    },
    /// La persona asigna una tarea pendiente sin bot a un bot, solo contra la revisión que vio.
    AssignUnassignedTask {
        task_id: TaskId,
        bot_id: BotId,
        expected_updated_at_ms: i64,
    },
    /// Línea de tiempo de un bot (ver [`timeline`]): las últimas `limit` entradas
    /// ([`DEFAULT_TIMELINE_LIMIT`] por defecto, como mucho [`MAX_TIMELINE_LIMIT`]) anteriores
    /// a `before` (un `id` de entrada), en orden cronológico. Responde [`Reply::Timeline`].
    BotTimeline {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// Línea de tiempo de una tarea: lo que hicieron los bots mientras era su tarea activa y
    /// sus cambios. Mismas reglas que [`Request::BotTimeline`].
    TaskTimeline {
        task_id: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<i64>,
    },
    /// Intentos (despacho supervisado, #310) de una tarea, del primero al último. Responde
    /// [`Reply::Dispatches`].
    ListDispatches {
        task_id: TaskId,
    },
    /// Dónde está ahora el bot de cada tarea abierta y desde cuándo (#1643): trabajando en ella,
    /// en otra, en cola, esperando una respuesta o parado. Responde [`Reply::TaskBots`].
    ListTaskBots,
    /// Preguntas de los bots a la persona: las pendientes (o todas con `all`), de la más
    /// antigua a la más nueva.
    ListQuestions {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// Resumen diario de aprobaciones de hoy y los seis días locales anteriores.
    GetApprovalStats,
    /// Responde a una pregunta pendiente (texto libre o una de sus opciones). Con `grant`,
    /// «permitir para esta sesión»: solo en preguntas con `grantable` (ver [`Grant`]).
    AnswerQuestion {
        id: QuestionId,
        answer: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<GrantRequest>,
    },
    /// Consulta si una pregunta pendiente admite «permitir para esta tarea».
    /// → [`Reply::TaskGrantOffer`].
    GetTaskGrantOffer {
        id: QuestionId,
    },
    /// Responde y concede para la tarea verificada por el daemon, o falla sin responder.
    /// No acepta una tarea ni un alcance elegidos por el cliente. → [`Reply::Question`].
    AnswerQuestionForTask {
        id: QuestionId,
        answer: String,
    },
    /// Responde con la misma respuesta varias aprobaciones pendientes iguales (misma acción y
    /// alcance; «Aprobar las N» / «Denegar las N», #345), sin concesiones. Para aprobar, todas
    /// las pendientes incluidas tienen que admitirlo (`explain.groupable`). Por defecto, la
    /// operación falla si falta una pregunta o ya se respondió; `skip_stale` permite omitir
    /// preguntas inexistentes, respondidas o caducadas y continuar con las demás. Denegar en
    /// grupo vale siempre. Hasta [`MAX_BULK_ANSWERS`]. → [`Reply::Questions`] con las respondidas.
    AnswerQuestions {
        ids: Vec<QuestionId>,
        answer: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        skip_stale: bool,
    },
    /// Responde a una pregunta con formulario (#380) campo a campo. Lo que no se manda vale
    /// su valor por defecto, así que un formulario con valores por defecto se responde en un
    /// paso (con `values` vacío, todos los por defecto). El daemon comprueba los valores, los
    /// guarda en `form.values` y responde la pregunta con su versión en texto («etiqueta:
    /// valor» por línea), que es lo que lee el bot. → [`Reply::Question`]. Una pregunta con
    /// formulario también se puede responder con [`Request::AnswerQuestion`] y texto libre (lo
    /// que hacen los clientes que no conocen `form`).
    AnswerForm {
        id: QuestionId,
        #[serde(default)]
        values: FormValues,
    },
    /// Da el valor de una petición de secreto pendiente (`secret_request`, #340): el daemon
    /// lo guarda en el llavero, en el espacio del bot que lo pidió, y responde la pregunta con
    /// «guardado como `$NOMBRE`» (nunca con el valor). → [`Reply::Question`]; emite
    /// `question_answered` y `bot_secrets_changed`.
    ProvideSecret {
        question_id: QuestionId,
        value: SecretString,
    },
    /// Lista la bóveda sin valores.
    VaultList,
    /// Guarda o rota una credencial y fija su destino de confianza.
    VaultSave {
        site: String,
        command: vault::VaultCommand,
        username: SecretString,
        password: SecretString,
    },
    /// Borra una credencial y todas sus concesiones.
    VaultRemove {
        site: String,
    },
    /// Concede o revoca el uso automático para este sitio y bot.
    VaultGrant {
        site: String,
        bot_id: BotId,
        allow: bool,
    },
    /// Secretos guardados de un bot (nombre, para qué y fechas; nunca el valor) →
    /// [`Reply::BotSecrets`].
    ListBotSecrets {
        bot_id: BotId,
    },
    /// Revoca un secreto de un bot: lo borra del llavero y deja de dárselo a su motor. →
    /// [`Reply::BotSecrets`] con los que quedan; emite `bot_secrets_changed`.
    RevokeBotSecret {
        bot_id: BotId,
        name: String,
    },
    /// Concesiones «permitir para esta sesión» vigentes → [`Reply::Grants`].
    ListGrants,
    /// Revoca una concesión → [`Reply::Grants`] con las que quedan.
    RevokeGrant {
        id: GrantId,
    },
    /// Cancela turnos: con `turn_id`, ese turno (el id es el de su respuesta, `reply_id`);
    /// con `bot_id`, el turno en curso del bot y los que tenga en cola. Hace falta uno de los
    /// dos. Responde [`Reply::TurnsCancelled`] cuando los procesos del motor ya han muerto.
    CancelTurn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<MessageId>,
    },
    /// Para (#358): con `bot_id`, el turno en curso de ese bot; con `all`, los de todos. En
    /// cascada se paran también los turnos que esos turnos pusieron en marcha (`bot_send`,
    /// encargos de tareas) y se descarta lo que encargaron y aún esperaba en cola; los mensajes
    /// de la persona en cola se quedan. Las tareas que se movían quedan `stopped` (se retoman
    /// con [`Request::ResumeTask`]) y se cierran sus peticiones de permiso. Hace falta uno de
    /// los dos. Responde [`Reply::Stopped`] cuando los procesos del motor ya han muerto.
    Stop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// Reanuda las rutinas y las rondas que dejó en pausa «parar todo» (#358). Lo que tocaba
    /// mientras tanto no se recupera. → [`Reply::SchedulerResumed`].
    ResumeScheduler,
    /// Retoma una tarea parada (#358) o una fallida con PR abierto y worktree (#476).
    /// Conserva la rama y avisa al bot con turno. → [`Reply::Task`].
    ResumeTask {
        task_id: TaskId,
    },
    /// Comprueba si una tarea fallida se puede retomar, sin cambiarla ni dar turno.
    /// → [`Reply::Task`] si se puede, o [`Reply::Error`] con el motivo.
    CheckTaskResume {
        task_id: TaskId,
    },
    /// Reintenta un turno que terminó sin respuesta (#360). `message_id` es el del aviso que
    /// dejó el daemon en el canal (un mensaje de sistema con `in_reply_to`, que es también el
    /// id del turno fallido): el mismo bot vuelve a responder al mismo mensaje en un turno
    /// nuevo. → [`Reply::TurnRetried`].
    RetryTurn {
        message_id: MessageId,
    },
    /// Pregunta lateral a un bot (#362): se contesta en un turno aparte, sin herramientas de
    /// omaBOT, con su conversación y su actividad recientes como contexto. Ni la pregunta ni la
    /// respuesta entran en su canal ni en la sesión de su motor, y no corta el turno en curso.
    /// Responde al momento con [`Reply::SideQuestionStarted`]; la respuesta llega después con
    /// [`Event::SideAnswer`] y el mismo `id`.
    SideQuestion {
        bot_id: BotId,
        question: String,
    },
    /// Nueva conversación con un bot (#378): olvida la sesión del motor del bot en ese canal
    /// (sin `channel_id`, su canal: el directo o `#general` si es el principal) y deja un
    /// aviso del daemon que hace de separador ([`NEW_CONVERSATION_MARK`]). El historial sigue
    /// visible; la memoria, los ficheros, las rutinas y la configuración no cambian. No lanza
    /// ningún turno. → [`Reply::ConversationReset`]; emite `message_created`.
    NewConversation {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<ChannelId>,
    },
    /// Consulta el umbral automático de un bot (porcentaje; 0 lo desactiva).
    GetCompactionThreshold {
        bot_id: BotId,
    },
    /// Ajusta el umbral automático de un bot.
    SetCompactionThreshold {
        bot_id: BotId,
        percent: u8,
    },
    /// Compacta ahora la conversación del bot (sin canal, el directo).
    CompactContext {
        bot_id: BotId,
        #[serde(default)]
        channel_id: Option<ChannelId>,
    },
    /// Deshace la compactación indicada, si aún no se ha abierto su sesión nueva.
    UndoCompaction {
        bot_id: BotId,
        message_id: MessageId,
    },

    /// Cola de mensajes de un bot (#357), en el orden en que se atenderán; sin `bot_id`, la de
    /// todos → [`Reply::Queue`].
    ListQueue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    /// Cambia el texto de un mensaje de la persona que sigue en cola → [`Reply::Queue`] con la
    /// cola de su bot.
    EditQueued {
        id: MessageId,
        text: String,
    },
    /// Quita un elemento de la cola: un mensaje de la persona se descarta; un turno de otro
    /// origen se cancela sin llegar a empezar → [`Reply::Queue`] con la cola de su bot.
    RemoveQueued {
        id: MessageId,
    },
    /// Adelanta un mensaje de la persona que sigue en cola: pasa a ser el primero y se para el
    /// turno en curso de su bot → [`Reply::Queue`] con la cola de su bot.
    SendQueuedNow {
        id: MessageId,
    },
    /// Vacía la cola de un bot (no toca su turno en curso) → [`Reply::Queue`] (vacía).
    ClearQueue {
        bot_id: BotId,
    },
    /// Worktrees de las tareas en `<datos>/worktrees` (ver [`worktrees`]) →
    /// [`Reply::Worktrees`].
    ListWorktrees,
    /// Limpia los worktrees según la política (`OMABOT_WORKTREE_KEEP_DAYS`,
    /// `OMABOT_WORKTREE_FAILED_DAYS`); `keep_days` y `failed_days` la cambian solo para esta
    /// llamada. Por defecto es un simulacro (`dry_run: true`): solo dice qué haría. Nunca
    /// borra un worktree de una tarea activa ni pierde cambios: los sin confirmar se archivan
    /// como parche y las ramas con commits propios se conservan. → [`Reply::WorktreesPruned`].
    PruneWorktrees {
        #[serde(default = "yes")]
        dry_run: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_days: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failed_days: Option<u32>,
    },
    /// Espacio libre de los discos de omaBOT (ver [`system`]); con `breakdown`, también lo
    /// que más ocupa (siempre que haya poco disco). → [`Reply::Disk`].
    DiskStatus {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        breakdown: bool,
    },
    /// Cambia el umbral del aviso de poco disco (lo que falte se queda como está). →
    /// [`Reply::Disk`].
    SetDiskThresholds {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_free_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_free_percent: Option<u8>,
    },
    /// Ajustes de compilación de la persona en el socket local, no una herramienta de bots.
    /// Solo disponible si `Status` anuncia `check_settings`.
    SetCheckSettings {
        settings: CheckSettingsPatch,
    },
    /// «Liberar espacio» (#388). Por defecto, simulacro: dice qué borraría. Para borrar,
    /// `dry_run: false` con las rutas que la persona ha confirmado en `paths` (se borran solo
    /// esas, y solo si siguen cumpliendo las condiciones). Nunca toca un worktree con cambios
    /// sin confirmar o commits sin empujar, ni de una tarea abierta; `include_targets` añade
    /// los `target/` de los worktrees que nadie está usando. → [`Reply::SpaceFreed`].
    FreeSpace {
        #[serde(default = "yes")]
        dry_run: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        include_targets: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
    },
    /// Procesos vivos que lanzó omaBOT por los bots (#389). → [`Reply::Processes`].
    ListProcesses,
    /// Para procesos de [`Request::ListProcesses`]: los `pids` indicados, los de `bot_id` o,
    /// con `leftovers`, los que ya no son de nada en marcha. Solo se toca lo que lanzó este
    /// daemon (se vuelve a comprobar cada proceso antes de mandarle la señal): SIGTERM y, si
    /// sigue vivo tras una gracia, SIGKILL. → [`Reply::ProcessesStopped`].
    StopProcesses {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pids: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        leftovers: bool,
    },
    /// Rutinas (#145): todas o, con `bot_id`, las de ese bot. → [`Reply::Routines`].
    ListRoutines {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    /// Crea una rutina (la persona). → [`Reply::Routine`] y emite `routine_changed`.
    CreateRoutine {
        routine: RoutineSpec,
    },
    /// Sustituye la definición de una rutina (también para activarla o desactivarla). →
    /// [`Reply::Routine`] y emite `routine_changed`; `conflict` si ya no es la versión esperada.
    UpdateRoutine {
        id: RoutineId,
        routine: RoutineSpec,
        /// `updated_at_ms` de la rutina que vio el cliente (#647). Si ya es otro, `conflict` y
        /// no se hace nada; sin él, no se comprueba. Capacidad `routine_expected_version`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_updated_at_ms: Option<i64>,
    },
    /// Activa o desactiva la definición vigente de una rutina sin sustituirla. → `Reply::Routine`.
    SetRoutineEnabled {
        id: RoutineId,
        enabled: bool,
    },
    /// Borra una rutina y su historial. → [`Reply::RoutineDeleted`] y emite
    /// `routine_deleted`; `conflict` si ya no es la versión esperada.
    DeleteRoutine {
        id: RoutineId,
        /// Como en [`Request::UpdateRoutine`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_updated_at_ms: Option<i64>,
    },
    /// La dispara ya, sin precomprobación. → [`Reply::RoutineRun`] con la ejecución en
    /// marcha; si la anterior sigue en marcha o ya no es la versión esperada, `conflict`.
    RunRoutineNow {
        id: RoutineId,
        /// Como en [`Request::UpdateRoutine`]. El turno usa la definición comprobada.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_updated_at_ms: Option<i64>,
    },
    /// Historial de ejecuciones de una rutina, de la más nueva a la más antigua. →
    /// [`Reply::RoutineRuns`].
    ListRoutineRuns {
        id: RoutineId,
        /// Cuántas (por defecto [`DEFAULT_ROUTINE_RUNS`], como mucho [`MAX_ROUTINE_RUNS`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Rutinas que proponen los bots (`routine_propose`): las pendientes o, con `all`,
    /// todas. → [`Reply::RoutineProposals`].
    ListRoutineProposals {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// Acepta una propuesta: crea la rutina. → [`Reply::RoutineProposalAccepted`].
    AcceptRoutineProposal {
        id: RoutineProposalId,
    },
    /// Rechaza una propuesta. → [`Reply::RoutineProposal`].
    RejectRoutineProposal {
        id: RoutineProposalId,
    },
    /// Rondas de un bot (#219): configuración (la de fábrica si nadie la ha cambiado),
    /// `RONDA.md` y la última. → [`Reply::Round`].
    GetRound {
        bot_id: BotId,
    },
    /// Cambia la configuración de las rondas de un bot y, con `watch`, su `RONDA.md` (`""` lo
    /// vacía). → [`Reply::Round`] y emite `round_changed`.
    ///
    /// `watch_base` (#412) es la [`RoundInfo::watch_version`] del `RONDA.md` que se editó: si
    /// el fichero ha cambiado desde entonces (a mano, desde la CLI u otra ventana), `conflict` y
    /// no se escribe nada. Sin él, se escribe sin mirar.
    SetRound {
        bot_id: BotId,
        config: RoundConfig,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch_base: Option<String>,
    },
    /// Lanza ya una ronda del bot (la persona), aunque esté fuera de horas o no haya señales
    /// nuevas: siempre hay turno, de solo lectura. → [`Reply::RoundStarted`]; `conflict` si el
    /// bot está ocupado y `bad_request` si su motor no admite turnos de solo lectura.
    RunRound {
        bot_id: BotId,
    },
    /// Sugerencias de los bots (`suggestion_propose`): las pendientes o, con `all`, todas. →
    /// [`Reply::Suggestions`].
    ListSuggestions {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// La persona acepta una sugerencia: el daemon hace lo que dice (crea la tarea, avisa al
    /// bot…). → [`Reply::Suggestion`] y emite `suggestion_changed`.
    AcceptSuggestion {
        id: SuggestionId,
    },
    /// La persona la descarta: no se vuelve a ofrecer en
    /// [`SUGGESTION_REJECT_COOLDOWN_DAYS`] días. → [`Reply::Suggestion`].
    RejectSuggestion {
        id: SuggestionId,
    },
    /// Borradores de lo que un bot enviaría en nombre de la persona (#346): los abiertos
    /// (pendientes o fallidos) o, con `all`, todos. → [`Reply::Drafts`].
    ListDrafts {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all: bool,
    },
    /// La persona envía un borrador con el título y el texto que ha revisado (editados o
    /// no): se publica exactamente eso. → [`Reply::Draft`] y emite `draft_changed`.
    /// `conflict` si ya no está abierto.
    SendDraft {
        id: DraftId,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        body: String,
    },
    /// La persona descarta un borrador: no se envía nada. → [`Reply::Draft`].
    DiscardDraft {
        id: DraftId,
    },
    /// Redacta una skill a partir de trabajo terminado (#202). Solo crea una tarjeta pendiente.
    /// → [`Reply::Suggestion`].
    LearnSkill {
        source: SkillLesson,
    },
    /// Skills de la biblioteca (#190), por nombre: las de `<datos>/skills` y las de las
    /// carpetas de solo lectura (`~/.agents/skills`…). Con `bot_id`, marca las activas en ese
    /// bot (`active`). → [`Reply::Skills`].
    ListSkills {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    /// Una skill con el cuerpo de su `SKILL.md`; con `file`, también el texto UTF-8 acotado
    /// de un fichero de apoyo. → [`Reply::Skill`]; `not_found` si no existe.
    GetSkill {
        name: String,
        /// Fichero de apoyo revisado por la persona. Solo se sirve texto UTF-8 acotado.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// Crea una skill en la biblioteca (o la sustituye, con `overwrite`). → [`Reply::Skill`] y
    /// emite `skills_changed`; `conflict` si ya existe y no se pide sustituirla.
    CreateSkill {
        name: String,
        description: String,
        body: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overwrite: bool,
    },
    /// Copia a la biblioteca una carpeta con `SKILL.md` de la máquina del daemon (una skill de
    /// Hermes, de `~/.claude/skills`…), con sus ficheros de apoyo y sin permisos de ejecución.
    /// `name` la renombra. → [`Reply::Skill`] y emite `skills_changed`.
    ImportSkill {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overwrite: bool,
    },
    /// Borra una skill de la biblioteca (las de solo lectura, no) y la desactiva en todos los
    /// bots. → [`Reply::Done`] y emite `skills_changed`.
    DeleteSkill {
        name: String,
    },
    /// Skills activas de un bot (la lista entera, sustituye a la anterior). →
    /// [`Reply::Skills`] con la biblioteca y sus activas marcadas; emite `skills_changed`.
    SetBotSkills {
        bot_id: BotId,
        skills: Vec<String>,
    },
    /// Parte diario (#356): el último publicado y la configuración. → [`Reply::Brief`].
    GetBrief,
    /// Partes publicados, del más nuevo al más antiguo (`limit`, por defecto
    /// [`DEFAULT_BRIEF_LIST`]). → [`Reply::Briefs`].
    ListBriefs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Cambia la configuración del parte (hora, zona, encendido, comentario). →
    /// [`Reply::Brief`].
    SetBriefConfig {
        config: BriefConfig,
    },
    /// El parte ya: si hoy aún no hay, lo publica; si lo hay, lo pone al día en su sitio sin
    /// esperar. Nunca lanza turnos salvo el comentario, si está encendido y el parte es nuevo.
    /// → [`Reply::Brief`]; `conflict` si no hay bot principal con canal.
    RunBrief,
    /// Uso de los motores (#38): tokens, coste informado y duración de los turnos en la
    /// ventana `range` (hoy por defecto; ventanas de calendario en la hora local), agrupado por
    /// `group_by` (motor por defecto). Trae también los límites de la persona y los motores
    /// que esperan al reinicio de su límite de uso. → [`Reply::Usage`].
    Usage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<UsageRange>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_by: Option<UsageGroup>,
    },
    /// Último uso apuntado de un bot (en `channel_id`, si se indica): para el medidor de
    /// contexto del chat. → [`Reply::LastUsage`].
    LastUsage {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<ChannelId>,
    },
    /// Sustituye los límites de uso de la persona (la lista entera; vacía, sin límites). Como
    /// mucho [`MAX_USAGE_BUDGETS`]. → [`Reply::UsageBudgets`]; `bad_request` si alguno no vale.
    SetUsageBudgets {
        budgets: Vec<UsageBudget>,
    },
    /// Pasa la sesión del motor de un bot a la terminal (#313): solo la persona (no es una
    /// herramienta de los bots). `channel` (nombre o id) es el canal de la sesión; sin él, el
    /// canal directo del bot. Los turnos nuevos del bot en ese canal esperan en cola hasta
    /// [`Request::SessionReturn`] o hasta que caduque (`minutes`, por defecto
    /// [`DEFAULT_HANDOFF_MINUTES`], como mucho [`MAX_HANDOFF_MINUTES`]). → [`Reply::SessionHandoff`];
    /// `conflict` si el bot está en un turno o la sesión ya está en la terminal; `bad_request`
    /// si su motor no lo admite.
    SessionHandoff {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<u32>,
    },
    /// Como `session_handoff`, pero solo si la tarea sigue siendo el worktree activo del bot.
    TaskSessionHandoff {
        task_id: TaskId,
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<u32>,
    },
    /// Devuelve a omaBOT la sesión pasada a la terminal: deja constancia en el canal y en la
    /// línea de tiempo y atiende lo que esperaba. → [`Reply::SessionReturned`]; `not_found` si
    /// no estaba en la terminal (o ya caducó).
    SessionReturn {
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel: Option<String>,
    },
    /// Lista los puntos disponibles de una tarea.
    ListCheckpoints {
        task_id: TaskId,
    },
    /// Muestra el diff de deshacer, sin escribir en el worktree.
    PreviewCheckpoint {
        task_id: TaskId,
        checkpoint_id: Uuid,
    },
    /// Restaura únicamente si la vista previa sigue vigente.
    RestoreCheckpoint {
        task_id: TaskId,
        checkpoint_id: Uuid,
        token: String,
    },
    /// Diff del worktree de una tarea contra su base (#311): lo confirmado y lo que no, por
    /// ficheros y trozos, con tope de tamaño. → [`Reply::TaskDiff`].
    TaskDiff {
        task_id: TaskId,
    },
    /// Enumera las rutas Git presentes del árbol de una tarea, sin leer su contenido.
    TaskWorktreeFiles {
        task_id: TaskId,
    },
    /// Lee un Markdown de una tarea para el editor; el canal debe ser el del bot asignado.
    TaskMarkdown {
        task_id: TaskId,
        channel_id: ChannelId,
        path: String,
    },
    /// Guarda Markdown solo si su contenido no cambió desde la lectura.
    SaveTaskMarkdown {
        task_id: TaskId,
        channel_id: ChannelId,
        path: String,
        content: String,
        expected_hash: Option<String>,
    },
    /// Nota sobre una línea del diff de la tarea (la persona). → [`Reply::DiffNote`] y emite
    /// `diff_notes_changed`.
    AddDiffNote {
        task_id: TaskId,
        path: String,
        line: u32,
        /// Lado del diff (por defecto, el nuevo).
        #[serde(default)]
        side: DiffSide,
        body: String,
    },
    /// Notas de una tarea, de la más antigua a la más nueva, con las desfasadas marcadas. →
    /// [`Reply::DiffNotes`].
    ListDiffNotes {
        task_id: TaskId,
    },
    /// Borra una nota. → [`Reply::DiffNoteDeleted`] y emite `diff_notes_changed`.
    DeleteDiffNote {
        id: DiffNoteId,
    },
    /// Manda las notas pendientes de la tarea (y `extra`, un comentario general) al bot
    /// programador de la tarea en un solo aviso que le lanza un turno, y las marca como
    /// enviadas. → [`Reply::DiffNotesSent`] y emite `diff_notes_changed`.
    SendDiffNotes {
        task_id: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extra: Option<String>,
    },
    /// Bandeja «Te necesita» (#83): lo pendiente de la persona en todos los bots y canales,
    /// ordenado, y los no leídos de cada canal. Responde [`Reply::Attention`].
    Attention,
    /// Descarta un aviso informativo visible por su `key`; incluye PR listos al descartar uno a
    /// uno, pero no al limpiar en bloque. Las claves identifican el suceso, así que uno nuevo
    /// vuelve a aparecer. Se niega al puente MCP de los bots y exige la autorización de cliente
    /// de persona comprobada para [`Request::ApproveMerge`] (ADR 0007).
    /// Responde [`Reply::Attention`] ya sin él y emite `attention_changed`. Un daemon anterior
    /// responde que no conoce la petición.
    DismissAttention {
        key: String,
    },
    /// Quita todos los avisos informativos visibles (excepto PR listos), sin tocar decisiones pendientes.
    ClearAttention,
    /// Restaura únicamente claves previamente descartadas, para deshacer una limpieza.
    RestoreAttention {
        keys: Vec<String>,
    },
    /// Marca como leído un canal (`channel`: nombre o UUID) hasta `message_id` o, sin él, hasta
    /// su último mensaje. La marca es común a todos los clientes y nunca retrocede. Responde
    /// [`Reply::Unread`]; si cambia la bandeja, se emite `attention_changed`.
    MarkRead {
        channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<MessageId>,
    },
    /// Reacciona con un emoji (#379) a un mensaje o a la tarjeta de una pregunta
    /// (`target_id`), o quita la reacción con `remove`. Sobre una pregunta de sí o no, 👍/👎 la
    /// responden ([`reaction_answer`]); sobre una aprobación o un secreto, nunca. Responde
    /// [`Reply::Reactions`] (y `question` si la ha respondido) y emite `reactions_changed`.
    React {
        target_id: Uuid,
        emoji: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remove: bool,
    },
    /// Reacciones de un canal (`channel`: nombre o UUID), de la más antigua a la más nueva. →
    /// [`Reply::Reactions`].
    ListReactions {
        channel: String,
    },
    /// Pospone un chat (#381) hasta `until_ms` o, sin hora, hasta que algo suyo llegue a la
    /// bandeja; con `archive`, lo archiva (vuelve solo por la bandeja). La marca es común a
    /// todos los clientes. → [`Reply::Snoozes`]; emite `attention_changed`.
    SnoozeChannel {
        channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        archive: bool,
    },
    /// Devuelve un chat pospuesto o archivado a la lista. → [`Reply::Snoozes`].
    WakeChannel {
        channel: String,
    },
    /// Cómo está el PR de una tarea para fusionarlo (#82): cabecera, CI, conflictos, cambios
    /// pedidos, la solicitud de merge con el resumen del Coordinador y las aprobaciones. Lee
    /// la forja. → [`Reply::MergeReadiness`].
    MergeReadiness {
        task_id: TaskId,
    },
    /// La persona aprueba el merge del PR de una tarea en la cabecera `head_sha` (#68). Solo
    /// desde un cliente humano: el puente MCP de los bots no puede mandarla. El daemon vuelve a
    /// comprobar la cabecera y la CI antes de fusionar; si la cabecera ha cambiado, `conflict`.
    /// → [`Reply::MergeApproved`] y emite `merge_changed`.
    ApproveMerge {
        task_id: TaskId,
        /// SHA completo, o al menos sus 7 primeros caracteres.
        head_sha: String,
    },
    /// Estado de las pasarelas de chat (#137): conexión, chats emparejados y rechazos. →
    /// [`Reply::Gateways`].
    #[serde(rename = "openai_api_status")]
    OpenAiApiStatus,
    #[serde(rename = "openai_api_configure")]
    OpenAiApiConfigure {
        enabled: bool,
        #[serde(default)]
        port: Option<u16>,
    },
    /// Revelación explícita, solo por el socket administrativo.
    #[serde(rename = "openai_api_token")]
    OpenAiApiToken,
    ForgeWebhookStatus,
    ForgeWebhookEnable {
        plugin: String,
        repos: Vec<String>,
        bind: Option<std::net::SocketAddr>,
        secret: SecretString,
    },
    ForgeWebhookDisable,
    GatewayStatus,
    /// Configura una pasarela. `token` (opcional) va al llavero y el daemon lo comprueba con
    /// el servicio; `enabled` la enciende o la apaga; `dm_only` admite o no los grupos. Lo
    /// que no viene no cambia. → [`Reply::Gateway`]; emite `gateway_changed`.
    GatewayConfigure {
        gateway: GatewayKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<SecretString>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dm_only: Option<bool>,
        /// En salas, exige una mención explícita al bot (Slack y Discord).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mentions_only: Option<bool>,
    },
    /// Código de emparejamiento nuevo (sustituye al anterior): la persona lo manda desde el
    /// chat que quiere emparejar. Vale una hora y cinco intentos fallidos lo invalidan. →
    /// [`Reply::GatewayPairing`].
    GatewayPair {
        gateway: GatewayKind,
    },
    /// Quita un chat emparejado: deja de atenderse. → [`Reply::Gateway`].
    GatewayUnpair {
        gateway: GatewayKind,
        chat_id: String,
    },
    /// Cambia un chat emparejado: si recibe el parte diario. → [`Reply::Gateway`].
    GatewayUpdateChat {
        gateway: GatewayKind,
        chat_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brief: Option<bool>,
    },
    /// Quita la pasarela: borra el token del llavero y los chats emparejados, y la apaga. →
    /// [`Reply::Gateway`].
    GatewayRemove {
        gateway: GatewayKind,
    },
    /// Revisa un CSV de contactos (#916) con [`contacts_report::review_csv`]. Solo lectura: no
    /// guarda el CSV ni lo registra. → [`Reply::ContactsCsvReviewed`].
    ReviewContactsCsv {
        /// Su `Debug` solo muestra el tamaño.
        csv: contacts_report::CsvText,
    },
}

/// CSV de una petición de evaluación; su representación de depuración solo expone el tamaño.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SearchCsv(pub String);

impl From<String> for SearchCsv {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SearchCsv {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl std::fmt::Debug for SearchCsv {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SearchCsv")
            .field("bytes", &self.0.len())
            .finish()
    }
}

/// Comentario de revisión ligado a una aparición exacta del fragmento del documento.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeReportComment {
    pub quote: String,
    pub occurrence: usize,
    pub note: String,
    #[serde(default)]
    pub stale: bool,
}

/// Plantilla local de informe: secciones en orden, una tabla opcional y un pie.
/// Todo es texto local corto: sin URL, rutas, correos ni marcado.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeReportTemplate {
    pub sections: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<OfficeReportTemplateTable>,
    pub footer: String,
}

/// Tabla que la plantilla garantiza en la sección `section` (índice desde 0).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeReportTemplateTable {
    pub section: u32,
    pub headers: Vec<String>,
}

/// Tipo de almacenamiento del punto de control de un worktree (#223).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointKind {
    Btrfs,
    Git,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: Uuid,
    pub kind: CheckpointKind,
    pub created_at_ms: i64,
}

fn yes() -> bool {
    true
}

impl Request {
    /// Peticiones que pueden tardar (red, procesos, llavero). El daemon las atiende aparte
    /// para no frenar las demás de la misma conexión.
    pub fn is_slow(&self) -> bool {
        matches!(
            self,
            Request::ListEngines { .. }
                | Request::GetUtilityModels
                | Request::SetUtilityModel { .. }
                | Request::TestUtilityModel { .. }
                | Request::DraftBot { .. }
                | Request::DraftBotEdit { .. }
                | Request::ListReceipts { .. }
                | Request::VerifyReceipts
                | Request::ExportTemplate { .. }
                | Request::SetEngineConfig { .. }
                | Request::CheckEngineKeySave { .. }
                | Request::SetClaudeSetupToken { .. }
                | Request::TestEngine { .. }
                | Request::LearnSkill { .. }
                | Request::CompactContext { .. }
                | Request::SavePlugin { .. }
                | Request::SetBotForgeToken { .. }
                | Request::DeletePlugin { .. }
                | Request::TestPlugin { .. }
                | Request::CancelTurn { .. }
                | Request::Stop { .. }
                | Request::ResumeTask { .. }
                | Request::CheckTaskResume { .. }
                | Request::ListSuggestions { .. }
                | Request::AcceptSuggestion { .. }
                | Request::RejectSuggestion { .. }
                | Request::ListWorktrees
                | Request::PruneWorktrees { .. }
                | Request::DiskStatus { .. }
                | Request::SetDiskThresholds { .. }
                | Request::FreeSpace { .. }
                | Request::ListProcesses
                | Request::StopProcesses { .. }
                | Request::SessionHandoff { .. }
                | Request::TaskSessionHandoff { .. }
                | Request::SessionReturn { .. }
                | Request::ListCheckpoints { .. }
                | Request::PreviewCheckpoint { .. }
                | Request::RestoreCheckpoint { .. }
                | Request::TaskDiff { .. }
                | Request::TaskWorktreeFiles { .. }
                | Request::TaskMarkdown { .. }
                | Request::SaveTaskMarkdown { .. }
                | Request::AddDiffNote { .. }
                | Request::ListDiffNotes { .. }
                | Request::SendDiffNotes { .. }
                | Request::Doctor { .. }
                | Request::CheckKeyring
                | Request::BugReport { .. }
                | Request::MergeReadiness { .. }
                | Request::ApproveMerge { .. }
                | Request::RunRound { .. }
                | Request::VaultList
                | Request::VaultSave { .. }
                | Request::VaultRemove { .. }
                | Request::VaultGrant { .. }
                | Request::ProvideSecret { .. }
                | Request::ListBotSecrets { .. }
                | Request::RevokeBotSecret { .. }
                | Request::RunMemoryTidy { .. }
                | Request::OpenAiApiStatus
                | Request::OpenAiApiConfigure { .. }
                | Request::OpenAiApiToken
                | Request::ForgeWebhookStatus
                | Request::ForgeWebhookEnable { .. }
                | Request::ForgeWebhookDisable
                | Request::GatewayConfigure { .. }
                | Request::GatewayRemove { .. }
                | Request::SideQuestion { .. }
        ) || matches!(self, Request::SendMessage { text, .. } if is_compact_command(text))
    }
}

/// Mensajes que devuelve [`Request::ListMessages`] si no se indica `limit`.
pub const DEFAULT_HISTORY_LIMIT: u32 = 100;
/// Máximo que se atiende en [`Request::ListMessages`].
pub const MAX_HISTORY_LIMIT: u32 = 1000;

/// Eventos que devuelve [`Request::EventsAfter`] si no se indica `limit`.
pub const DEFAULT_EVENTS_LIMIT: u32 = 500;
/// Máximo que se atiende en [`Request::EventsAfter`].
pub const MAX_EVENTS_LIMIT: u32 = 1000;

/// Un evento del log con su número de secuencia ([`Reply::Events`]).
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeqEvent {
    pub seq: i64,
    pub ts_ms: i64,
    pub event: Event,
}

/// Estado de un bot en [`Reply::BotStates`].
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStateEntry {
    pub bot_id: BotId,
    pub state: BotState,
}

/// Respuesta que aún está en curso en el canal del historial.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveReply {
    pub bot_id: BotId,
    pub turn_id: MessageId,
}

// ─────────────────────────── Respuestas ───────────────────────────

/// Todo lo que el daemon escribe en el socket.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerMessage {
    Reply {
        id: u64,
        reply: Reply,
    },
    Event {
        event: Event,
        /// Número de secuencia del evento en el log (el `seq` de la tabla `events`), creciente.
        /// Falta en los que no se guardan (`message_delta`). El cliente guarda el último que
        /// ha visto y lo pasa como `after_seq` al volver a suscribirse.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seq: Option<i64>,
    },
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// Question incorpora el detalle opcional del permiso. Mantener el valor directo conserva
// la API Rust existente; la diferencia de tamaño respecto a la siguiente variante es pequeña.
#[allow(clippy::large_enum_variant)]
pub enum Reply {
    MinutesPrepared {
        proposal_id: Uuid,
    },
    MinutesImported {
        #[serde(default)]
        tasks: Vec<Task>,
        #[serde(default)]
        created: Vec<Task>,
        #[serde(default)]
        changes: Vec<MinutesTaskChange>,
        #[serde(default)]
        already_imported: bool,
    },
    Receipts {
        receipts: Vec<Receipt>,
        head: ReceiptHead,
    },
    ReceiptsVerified {
        verification: ReceiptVerification,
    },
    TaskGoal {
        goal: Option<TaskGoal>,
    },
    RunEvent {
        event: Box<Event>,
    },
    RunFinished {
        outcome: ci::RunOutcome,
    },
    TeamPlan {
        changes: Vec<String>,
        grants: Vec<String>,
        applied: bool,
    },
    BotLibrary {
        library: BotLibrary,
    },
    BotLibraryFileData {
        name: String,
        size: u64,
        revision: String,
        data: String,
        eof: bool,
    },
    OfficeReportDocxSaved {
        file: LibraryFileRef,
        name: String,
        size: u64,
        warnings: Vec<String>,
    },
    OfficeReportPdfSaved {
        file: LibraryFileRef,
        name: String,
        size: u64,
        warnings: Vec<String>,
    },
    OfficeReportTemplateSaved {
        docx: LibraryFileRef,
        pdf: Option<LibraryFileRef>,
        warnings: Vec<String>,
    },
    CsvXlsxSaved {
        file: LibraryFileRef,
        name: String,
        size: u64,
    },
    PptxSaved {
        file: LibraryFileRef,
        name: String,
        size: u64,
    },
    Hello {
        protocol_version: u32,
        daemon_version: String,
        /// Ausente en respuestas de daemons anteriores a la negociación.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_supported: Option<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
    },
    Status {
        daemon_version: String,
        protocol_version: u32,
        uptime_ms: u64,
        bots: usize,
        channels: usize,
        default_engine: String,
        /// Coordinador de una instalación nueva aún sin configurar (ausente en las demás).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        onboarding_bot_id: Option<BotId>,
        /// Inhibidor de suspensión (#386). Falta en daemons anteriores.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_awake: Option<KeepAwakeStatus>,
        /// Desde cuándo están en pausa las rutinas y las rondas («parar todo», #358). Falta si
        /// no lo están.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scheduler_paused_since_ms: Option<i64>,
        /// Capacidad de configurar la cola de controles desde el socket local.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_settings: Option<CheckSettings>,
    },
    CheckSettings {
        settings: CheckSettings,
    },
    Doctor {
        report: DoctorReport,
    },
    Keyring {
        status: KeyringStatus,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suggestion: Option<String>,
    },
    BugReport {
        data: BugReportData,
    },
    Bots {
        bots: Vec<Bot>,
    },
    Clients {
        clients: Vec<ClientInfo>,
    },
    Bot {
        bot: Bot,
    },
    InitialTeam {
        request_id: Uuid,
        members: Vec<InitialTeamBot>,
    },
    Channels {
        channels: Vec<Channel>,
    },
    ChannelPages {
        pages: Vec<ChannelPageSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_before: Option<Uuid>,
    },
    ChannelPage {
        page: ChannelPage,
    },
    /// Fuentes de bandeja disponibles, sin títulos ni contenido de tareas.
    WorkInboxList {
        sources: Vec<work_inbox::Source>,
    },
    /// Contenido de una fuente de bandeja solicitado por un cliente.
    WorkInbox {
        inbox: Option<work_inbox::Inbox>,
    },
    Channel {
        channel: Channel,
    },
    /// Un canal y su `CHANNEL.md`.
    ChannelInfo {
        channel: Channel,
        instructions: IdentityFile,
    },
    /// Catálogo de plantillas y sus grupos, en el orden de la galería.
    TemplateExport {
        document: String,
        warnings: Vec<String>,
    },
    TemplatePreview {
        document: sharing::ShareDocument,
        preview_id: String,
        warnings: Vec<String>,
        blocked: bool,
    },
    TemplateImported {
        bots: Vec<BotId>,
        channel: Option<ChannelId>,
        warnings: Vec<String>,
    },
    /// Recursos registrados y motivo de conservación; `retention: None` indica elegible.
    PackRemovalPreview {
        pack: String,
        preview_id: String,
        items: Vec<PackRemovalPreviewItem>,
    },
    /// Recursos que se retiraron realmente; los conservados no se incluyen.
    PackRemoved {
        pack: String,
        removed: Vec<PackRemovalPreviewItem>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<PackRemovalFailure>,
    },
    Templates {
        templates: Vec<BotTemplate>,
        groups: Vec<TemplateGroup>,
        /// Reglas de revisión listas para el bot revisor (#412). Falta en un omabotd anterior.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        review_rules: Vec<ReviewRuleSet>,
    },
    /// El mensaje humano se ha guardado; `reply_id` es el id que llevará la respuesta del bot.
    ///
    /// En un canal con un modo de grupo, `responders` dice quiénes responderán directamente, en
    /// orden (el primero coincide con `bot_id` y `reply_id`). Los traspasos posteriores entre
    /// bots no se conocen aún: llegan como `message_delta`/`message_done` con su `bot_id`.
    MessageAccepted {
        message_id: MessageId,
        channel_id: ChannelId,
        bot_id: BotId,
        reply_id: MessageId,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        responders: Vec<Responder>,
        /// Qué se hizo con él si el bot estaba ocupado (#357). Ausente: turno propio.
        #[serde(default, skip_serializing_if = "Delivery::is_started")]
        delivery: Delivery,
        /// Explicación para la persona, p. ej. por qué un «dirigir» acabó en la cola.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Suscripción hecha. `last_seq` es el último `seq` del log en el momento de suscribirse:
    /// todo evento posterior llegará por esta conexión (los que había entre `after_seq` y
    /// `last_seq` se reenvían justo después de esta respuesta). Con `resync_required` no se
    /// reenvía nada: el hueco es demasiado grande o `after_seq` no es de este log.
    Subscribed {
        /// Ausente en daemons anteriores a la reanudación.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_seq: Option<i64>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        resync_required: bool,
    },
    /// Respuesta a [`Request::EventsAfter`]. `last_seq` es el último `seq` del log.
    Events {
        events: Vec<SeqEvent>,
        last_seq: i64,
    },
    Messages {
        channel_id: ChannelId,
        messages: Vec<Message>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_replies: Option<Vec<ActiveReply>>,
    },
    LastBotMessage {
        text: Option<String>,
        /// Lo pedido con `recent`: del más antiguo al más nuevo, sin los vacíos.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent: Vec<BotMessagePreview>,
    },
    /// Resultados de [`Request::Search`], del más relevante al menos, y lo que tardó.
    SearchResults {
        hits: Vec<SearchHit>,
        took_ms: u32,
    },
    /// Comparación y evaluación calculadas desde `Request::SearchReportEvaluate`.
    SearchReportEvaluated {
        report: search_report::SearchReport,
        /// Dispositivos y países que no se pudieron evaluar.
        unevaluated_segments: Vec<search_report::SearchSegment>,
    },
    /// Un elemento por bot; los que no han tenido turnos desde que arrancó el daemon, `idle`.
    BotStates {
        states: Vec<BotStateEntry>,
    },
    /// Petición atendida sin nada que devolver.
    Done,
    /// Ficheros de identidad de un bot, en el orden de [`BOT_FILES`].
    BotFiles {
        bot_id: BotId,
        files: Vec<IdentityFile>,
        /// Ficha leída bajo el mismo cerrojo, tras sincronizar la caché.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot: Option<Bot>,
    },
    /// Un fichero de identidad de un bot recién escrito.
    BotFile {
        bot_id: BotId,
        file: IdentityFile,
    },
    /// `USER.md`.
    UserFile {
        file: IdentityFile,
    },
    /// La memoria de un bot tras leerla o cambiarla.
    Memory {
        memory: BotMemory,
    },
    ProfileProposals {
        proposals: Vec<ProfileProposal>,
    },
    ProfileProposal {
        proposal: ProfileProposal,
    },
    /// Propuesta aceptada y `USER.md` tal como ha quedado.
    ProfileProposalAccepted {
        proposal: ProfileProposal,
        file: IdentityFile,
    },
    BotProposals {
        proposals: Vec<BotProposal>,
    },
    BotProposal {
        proposal: BotProposal,
    },
    /// Propuesta aceptada y el bot tal como ha quedado.
    BotProposalAccepted {
        proposal: BotProposal,
        bot: Bot,
    },
    BotVersions {
        bot_id: BotId,
        versions: Vec<BotVersion>,
    },
    /// Bot devuelto a una versión anterior y la versión nueva que lo registra.
    BotReverted {
        bot: Bot,
        version: BotVersion,
    },
    /// Reglas de permisos de un bot y las que se le pasan a Claude Code en `--allowedTools`
    /// (las `allow` que se traducen 1:1).
    PermissionRules {
        bot_id: BotId,
        rules: Vec<PermissionRule>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        claude_allowed_tools: Vec<String>,
    },
    /// Elecciones guardadas y efectivas del motor auxiliar.
    UtilityModels {
        settings: UtilityModels,
    },
    UtilityModelTest {
        text: String,
        elapsed_ms: u64,
        warning: Option<String>,
    },
    /// Borrador de bot, o por qué no lo hay (#1605).
    BotDraft {
        request_id: Uuid,
        outcome: BotDraftOutcome,
    },
    BotEditDraft {
        request_id: Uuid,
        bot_id: BotId,
        before: Box<bot_draft::BotEdit>,
        edit: Box<bot_draft::BotEdit>,
    },
    BotDraftCancelled {
        request_id: Uuid,
    },
    /// Bots diseñados en un chat (#1771), del más antiguo al más reciente.
    BotDesigns {
        designs: Vec<BotDesign>,
    },
    /// Interruptor de explicación orientativa y motor utilitario destinatario.
    ApprovalDescription {
        enabled: bool,
        engine: Option<String>,
    },
    /// Interruptor de auto-revisión y presupuesto diario compartido (#209).
    ApprovalReview {
        enabled: bool,
        used_today: u32,
        daily_limit: u32,
    },
    /// Ajuste global y, en una consulta de bot, su excepción y el modo efectivo.
    PermissionMode {
        #[serde(default)]
        global: PermissionMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        override_mode: Option<PermissionMode>,
        #[serde(default)]
        effective: PermissionMode,
        /// Motivo de la pausa automática de este bot, si existe.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pause_reason: Option<String>,
        /// Referencia opaca de la pausa actual, si existe.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pause_id: Option<Uuid>,
    },
    /// Motores de respaldo de un bot (#40).
    Fallback {
        bot_id: BotId,
        fallback: FallbackConfig,
    },
    /// Modo del escáner de inyección de un bot (#71).
    InjectionMode {
        bot_id: BotId,
        mode: InjectionMode,
    },
    Routines {
        routines: Vec<Routine>,
    },
    Routine {
        routine: Routine,
    },
    RoutineDeleted {
        id: RoutineId,
    },
    RoutineRun {
        run: RoutineRun,
    },
    RoutineRuns {
        runs: Vec<RoutineRun>,
    },
    RoutineProposals {
        proposals: Vec<RoutineProposal>,
    },
    RoutineProposal {
        proposal: RoutineProposal,
    },
    /// Propuesta aceptada y la rutina creada.
    RoutineProposalAccepted {
        // En caja: si no, esta variante agranda todo `Reply` (clippy::large_enum_variant).
        proposal: Box<RoutineProposal>,
        routine: Box<Routine>,
    },
    Round {
        round: Box<RoundInfo>,
    },
    MemoryTidy {
        tidy: Box<MemoryTidyInfo>,
    },
    /// Ronda lanzada a mano: `turn_id` es el turno del bot (su respuesta, si no calla).
    RoundStarted {
        round: Box<RoundInfo>,
        turn_id: MessageId,
    },
    Suggestions {
        suggestions: Vec<Suggestion>,
    },
    Suggestion {
        suggestion: Box<Suggestion>,
    },
    Drafts {
        drafts: Vec<Draft>,
    },
    Draft {
        draft: Box<Draft>,
    },
    Skills {
        skills: Vec<SkillInfo>,
    },
    Skill {
        skill: Box<SkillDetail>,
    },
    /// El parte diario: el último (si hay alguno) y la configuración.
    Brief {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brief: Option<Box<Brief>>,
        /// Texto actual de su mensaje (lo que se ve en el chat).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        config: BriefConfig,
    },
    Briefs {
        briefs: Vec<Brief>,
    },
    Usage {
        report: Box<UsageReport>,
    },
    LastUsage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Box<UsageRecord>>,
    },
    UsageBudgets {
        budgets: Vec<UsageBudget>,
    },
    Checkpoints {
        checkpoints: Vec<Checkpoint>,
    },
    CheckpointPreview {
        token: String,
        diff: String,
        truncated: bool,
    },
    CheckpointRestored {
        checkpoint_id: Uuid,
    },
    TaskDiff {
        // En caja, como `RoutineProposalAccepted`.
        diff: Box<TaskDiff>,
    },
    TaskWorktreeFiles {
        paths: Vec<String>,
        truncated: bool,
    },
    TaskMarkdown {
        task_id: TaskId,
        path: String,
        content: String,
    },
    TaskMarkdownSaved {
        path: String,
        content_hash: String,
    },
    DiffNote {
        note: DiffNote,
    },
    DiffNotes {
        notes: Vec<DiffNote>,
    },
    DiffNoteDeleted {
        id: DiffNoteId,
    },
    DiffNotesSent {
        sent: DiffNotesSent,
    },
    MergeReadiness {
        // En caja, como `TaskDiff`.
        readiness: Box<MergeReadiness>,
    },
    /// Resultado de `approve_merge` cuando la forja ha fusionado o encolado el merge.
    MergeApproved {
        approval: MergeApproval,
    },
    Engines {
        engines: Vec<EngineEntry>,
        /// Motor al que apuntan los bots con `engine = "default"`.
        default_engine: String,
        checked_at_ms: i64,
    },
    Engine {
        engine: EngineEntry,
    },
    ConnectionTest {
        result: ConnectionTest,
    },
    Plugins {
        plugins: Vec<Plugin>,
    },
    Plugin {
        plugin: Plugin,
    },
    Tools {
        tools: Vec<ToolSpec>,
    },
    Tasks {
        tasks: Vec<Task>,
    },
    Task {
        task: Task,
    },
    /// Entradas de una línea de tiempo, en orden cronológico. `next_before`: hay más
    /// antiguas; se piden pasándolo como `before`.
    Timeline {
        entries: Vec<TimelineEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_before: Option<i64>,
    },
    Questions {
        questions: Vec<Question>,
    },
    ApprovalStats {
        days: Vec<DailyApprovalStats>,
    },
    /// La bandeja ([`Request::Attention`]): `items` ordenados (ver
    /// [`attention::sort_attention`]), `count` (`items.len()`) y los no leídos por canal (solo
    /// los canales no archivados).
    Attention {
        count: u32,
        items: Vec<AttentionItem>,
        unread: Vec<ChannelUnread>,
        /// Chats pospuestos o archivados (#381) que siguen así. Ausente en daemons anteriores.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        snoozes: Vec<ChannelSnooze>,
    },
    /// Claves que acaba de descartar `clear_attention`, conservadas para poder deshacer.
    AttentionCleared {
        keys: Vec<String>,
    },
    /// Reacciones (#379): las de un canal ([`Request::ListReactions`]) o, tras
    /// [`Request::React`], las del mensaje o la pregunta, con la pregunta si se ha respondido.
    Reactions {
        channel_id: ChannelId,
        reactions: Vec<Reaction>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<Box<Question>>,
    },
    /// Chats pospuestos o archivados tras [`Request::SnoozeChannel`] o
    /// [`Request::WakeChannel`].
    Snoozes {
        snoozes: Vec<ChannelSnooze>,
    },
    /// No leídos de un canal tras [`Request::MarkRead`].
    Unread {
        unread: ChannelUnread,
    },
    /// Intentos de una tarea ([`Request::ListDispatches`]).
    Dispatches {
        dispatches: Vec<Dispatch>,
    },
    /// Dónde está el bot de cada tarea abierta ([`Request::ListTaskBots`]).
    TaskBots {
        tasks: Vec<TaskBot>,
    },
    Question {
        question: Question,
    },
    Grants {
        grants: Vec<Grant>,
    },
    TaskGrantOffer {
        /// Ausente si la pregunta no admite una concesión de tarea.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offer: Option<TaskGrantOffer>,
    },
    /// Resultado de [`Request::SessionHandoff`].
    SessionHandoff {
        handoff: SessionHandoff,
    },
    /// Resultado de [`Request::SessionReturn`].
    SessionReturned {
        returned: SessionReturn,
    },
    /// Turnos cancelados por [`Request::CancelTurn`] (vacío si no había nada que cancelar).
    TurnsCancelled {
        turn_ids: Vec<MessageId>,
    },
    /// Rutinas y rondas reanudadas ([`Request::ResumeScheduler`], o «/reanudar» en
    /// [`Request::SendMessage`]). `was_paused`: estaban en pausa.
    SchedulerResumed {
        was_paused: bool,
    },
    /// Lo que se ha parado ([`Request::Stop`], o una frase de parar en
    /// [`Request::SendMessage`]).
    Stopped {
        stop: StopSummary,
    },
    /// Pregunta lateral en marcha ([`Request::SideQuestion`]): la respuesta llegará con
    /// [`Event::SideAnswer`] y este `id`.
    SideQuestionStarted {
        id: Uuid,
        bot_id: BotId,
    },
    /// Conversación empezada de nuevo ([`Request::NewConversation`]): el aviso separador.
    ConversationReset {
        bot_id: BotId,
        channel_id: ChannelId,
        message: Message,
    },
    CompactionThreshold {
        percent: u8,
    },
    ContextCompaction {
        message: Message,
    },

    /// Turno lanzado de nuevo ([`Request::RetryTurn`]): `reply_id` es el id del turno nuevo.
    TurnRetried {
        bot_id: BotId,
        channel_id: ChannelId,
        reply_id: MessageId,
    },
    /// Metadatos de la bóveda, sin valores ni referencias internas al llavero.
    VaultEntries {
        entries: Vec<vault::VaultEntry>,
    },
    /// Secretos de un bot ([`Request::ListBotSecrets`], [`Request::RevokeBotSecret`]).
    BotSecrets {
        bot_id: BotId,
        secrets: Vec<BotSecret>,
    },
    /// Cola de mensajes ([`Request::ListQueue`] y las que la cambian), en orden.
    Queue {
        items: Vec<QueuedMessage>,
    },
    /// Worktrees de [`Request::ListWorktrees`], de la actividad más reciente a la más antigua.
    Worktrees {
        worktrees: Vec<WorktreeInfo>,
    },
    /// Resultado de [`Request::PruneWorktrees`].
    WorktreesPruned {
        dry_run: bool,
        actions: Vec<PruneAction>,
    },
    /// Estado del disco ([`Request::DiskStatus`], [`Request::SetDiskThresholds`]).
    Disk {
        disk: DiskStatus,
    },
    /// Resultado de [`Request::FreeSpace`].
    SpaceFreed {
        plan: FreeSpacePlan,
    },
    /// Procesos de [`Request::ListProcesses`], por bot y de los más antiguos a los más nuevos.
    Processes {
        processes: Vec<BotProcess>,
    },
    /// Resultado de [`Request::StopProcesses`].
    ProcessesStopped {
        stopped: Vec<StoppedProcess>,
    },
    /// Resultado de [`Request::ToolCall`]. `is_error` marca un fallo de la herramienta que el
    /// modelo debe ver (argumentos inválidos, recurso ausente…), no un fallo del protocolo.
    /// Subida en curso: lo recibido hasta ahora.
    UploadProgress {
        upload_id: AttachmentId,
        received: u64,
    },
    /// Adjunto guardado (al cerrar una subida).
    Attachment {
        attachment: Attachment,
    },
    /// Trozo de un adjunto: `data` en base64 desde `offset`; `eof` si llega al final.
    AttachmentData {
        attachment: Attachment,
        offset: u64,
        data: String,
        eof: bool,
    },
    #[serde(rename = "openai_api_status")]
    OpenAiApiStatus {
        status: OpenAiApiStatus,
    },
    #[serde(rename = "openai_api_token")]
    OpenAiApiToken {
        token: SecretString,
    },
    ForgeWebhookStatus {
        status: ForgeWebhookStatus,
    },
    /// Estado de todas las pasarelas ([`Request::GatewayStatus`]).
    Gateways {
        gateways: Vec<GatewayStatus>,
    },
    /// Estado de una pasarela tras cambiarla.
    Gateway {
        gateway: GatewayStatus,
    },
    /// Código de emparejamiento nuevo ([`Request::GatewayPair`]): se manda tal cual desde el
    /// chat (`/start CÓDIGO` o solo el código).
    GatewayPairing {
        gateway: GatewayKind,
        code: String,
        expires_at_ms: i64,
    },
    ToolResult {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
    },
    Error {
        code: ErrorCode,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keyring_status: Option<KeyringStatus>,
    },
    ContactsCsvReviewed {
        review: contacts_report::ContactsCsvReview,
    },
}

/// Por qué se conserva un recurso al retirar su paquete.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackRetention {
    /// Ya no existe.
    Missing,
    /// La persona lo ha cambiado desde que se instaló.
    Edited,
    /// Lo usa otro paquete o un bot ajeno a este.
    Shared,
    /// Tiene mensajes o entregas que deben conservarse.
    HasDeliveries,
    /// Es el bot principal; retirarlo requiere designar un sustituto.
    Protected,
    /// Motivo de un daemon más nuevo: el cliente enseña `retention_reason`.
    #[serde(other)]
    Other,
}

/// Un recurso registrado que se evaluó para la vista previa de retirada de un paquete.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRemovalPreviewItem {
    pub kind: String,
    pub reference: String,
    pub name: String,
    /// Sin motivo, el recurso se puede retirar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<PackRetention>,
    /// El mismo motivo, listo para enseñarlo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_reason: Option<String>,
}

/// Recurso elegible que no se pudo retirar durante una confirmación parcial.
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRemovalFailure {
    pub kind: String,
    pub reference: String,
    pub name: String,
    pub reason: String,
}

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ProtocolMismatch,
    BadRequest,
    NotFound,
    Conflict,
    Engine,
    Internal,
    /// Token de herramientas ausente, inválido o caducado.
    Unauthorized,
    /// El bot no tiene permiso para esa herramienta.
    Forbidden,
    /// Línea del socket o texto del mensaje por encima del límite.
    MessageTooLarge,
    /// Adjunto por encima del límite de tamaño.
    AttachmentTooLarge,
}

// ──────────────────────────── Eventos ────────────────────────────

#[cfg_attr(test, derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Mensaje completo guardado (humano o de bot).
    MessageCreated {
        message: Message,
    },
    /// Un mensaje guardado ha cambiado de texto: hoy, solo el del parte diario, que se edita
    /// en su sitio (#356). `message` es el mensaje entero, ya cambiado.
    MessageUpdated {
        message: Message,
    },
    /// Trozo de texto en streaming de la respuesta `message_id` de un bot.
    MessageDelta {
        message_id: MessageId,
        channel_id: ChannelId,
        bot_id: BotId,
        delta: String,
        /// Identifica el intento que produjo el fragmento, también entre relevos del mismo motor.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engine: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Actividad de herramientas del motor (leer fichero, ejecutar comando…).
    ToolActivity {
        message_id: MessageId,
        bot_id: BotId,
        tool: String,
        /// Resumen de los argumentos, con los secretos redactados.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        /// Tarea activa del bot, si la tiene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<TaskId>,
    },
    /// Plan del turno `message_id` (#363): la lista de pasos que lleva el motor (el
    /// `TodoWrite` de Claude Code), entera cada vez que cambia. Se pinta como lista viva en el
    /// chat; no se guarda.
    TurnPlan {
        message_id: MessageId,
        bot_id: BotId,
        steps: Vec<PlanStep>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<TaskId>,
    },
    /// Respuesta a una pregunta lateral (#362): `answer` o, si no se pudo, `error`. No se
    /// guarda en ningún canal.
    SideAnswer {
        id: Uuid,
        bot_id: BotId,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// La respuesta `message_id` ha terminado; `text` es el texto completo y `attachments`,
    /// los ficheros que adjuntó el bot.
    MessageDone {
        message_id: MessageId,
        channel_id: ChannelId,
        bot_id: BotId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engine: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        /// Tarea activa del bot, si la tiene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<TaskId>,
    },
    BotStateChanged {
        bot_id: BotId,
        state: BotState,
    },
    BotCreated {
        bot: Bot,
    },
    BotUpdated {
        bot: Bot,
    },
    BotDeleted {
        bot_id: BotId,
    },
    ChannelCreated {
        channel: Channel,
    },
    /// Cambio de un canal (nombre, descripción, miembros, carpeta o archivado). `channel` es
    /// el canal completo tras el cambio; si viene `archived`, deja de listarse.
    ChannelUpdated {
        channel: Channel,
    },
    /// Una bandeja cambió, o lo pedido sobre ella; el contenido se solicita por `work_inbox_get`.
    WorkInboxUpdated {
        bot_id: BotId,
        revision: i64,
        count: usize,
    },
    TaskCreated {
        task: Task,
    },
    /// Cambio de estado o de datos de una tarea (`task` es la tarea completa tras el cambio).
    TaskUpdated {
        task: Task,
    },
    /// Un intento de una tarea se abre o cambia (informe, recordatorio, cierre sin informe).
    /// `dispatch` es el intento completo tras el cambio.
    DispatchUpdated {
        dispatch: Dispatch,
    },
    /// Un bot pregunta algo a la persona (`ask_human`) y espera la respuesta.
    QuestionAsked {
        question: Question,
    },
    /// Solo añade una frase orientativa a una pregunta pendiente.
    QuestionExplanation {
        question_id: QuestionId,
        summary: String,
    },
    QuestionAnswered {
        question: Question,
    },
    /// Una pregunta ha caducado sin respuesta y se ha resuelto con su respuesta segura
    /// (`question.answer`, que es su `on_expiry`).
    QuestionExpired {
        question: Question,
    },
    /// Han cambiado las concesiones «permitir para esta sesión» (nueva, revocada, caducada o
    /// usada). `grants` son todas las vigentes. Solo en vivo: viven en memoria y se leen con
    /// `list_grants`.
    GrantsChanged {
        grants: Vec<Grant>,
    },
    /// Se ha cancelado el turno `message_id` (el id de la respuesta que iba a dar el bot).
    /// `text` es lo que llevaba escrito; si no está vacío se guarda como mensaje del bot,
    /// marcado como cancelado.
    TurnCancelled {
        message_id: MessageId,
        channel_id: ChannelId,
        bot_id: BotId,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engine: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Tarea activa del bot, si la tiene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<TaskId>,
    },
    /// Las rutinas y las rondas entran en pausa («parar todo», con `paused_since_ms`) o se
    /// reanudan (sin él) (#358). Solo en vivo: se lee con `status`.
    SchedulerChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paused_since_ms: Option<i64>,
    },
    /// El inhibidor de suspensión se toma o se suelta, o cambia el trabajo que lo justifica
    /// (#412). Solo en vivo: se lee con `status` (`keep_awake`).
    KeepAwakeChanged {
        keep_awake: KeepAwakeStatus,
    },
    /// Ha cambiado la cola de un bot (#357): entra, sale, se edita o se junta un mensaje.
    /// `items` es la cola entera del bot, en orden. Solo en vivo: se lee con `list_queue`.
    QueueChanged {
        bot_id: BotId,
        items: Vec<QueuedMessage>,
    },
    Error {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
        /// Respuesta que ha fallado, si aplica.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<MessageId>,
        /// Tarea activa del bot, si la tiene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<TaskId>,
    },
    /// Entrada nueva (o actualizada: mismo `id`, p. ej. al llegar el resultado de una
    /// herramienta) de la línea de tiempo. Solo en vivo: no se guarda en el log de eventos
    /// (las entradas se leen con `bot_timeline` y `task_timeline`).
    TimelineEntry {
        entry: TimelineEntry,
    },
    /// La memoria del bot ha cambiado (la persona o el propio bot). Solo en vivo: quien la
    /// muestre la vuelve a pedir con `list_memory`.
    MemoryChanged {
        bot_id: BotId,
    },
    /// Propuesta para `USER.md` nueva, aceptada o rechazada (`proposal`, completa tras el
    /// cambio). Solo en vivo: las propuestas tienen su propia tabla y se leen con
    /// `list_profile_proposals`.
    ProfileProposalChanged {
        proposal: ProfileProposal,
    },
    /// Propuesta de cambio de configuración de un bot nueva, aceptada o rechazada. Solo en
    /// vivo: se leen con `list_bot_proposals`.
    BotProposalChanged {
        proposal: BotProposal,
    },
    /// Rutina nueva o cambiada (también su próxima hora o su último estado). Solo en vivo:
    /// se leen con `list_routines`.
    RoutineChanged {
        routine: Routine,
    },
    /// Rutina borrada. Solo en vivo.
    RoutineDeleted {
        id: RoutineId,
    },
    /// Ejecución de una rutina que empieza o termina (misma `id`). Solo en vivo: el historial
    /// se lee con `list_routine_runs`.
    RoutineRun {
        run: RoutineRun,
    },
    /// Propuesta de rutina nueva, aceptada o rechazada. Solo en vivo.
    RoutineProposalChanged {
        proposal: RoutineProposal,
    },
    /// Han cambiado la configuración o el estado de las rondas de un bot (#219). Solo en vivo.
    RoundChanged {
        round: Box<RoundInfo>,
    },
    /// Han cambiado la configuración, el estado o las copias del ordenado de la memoria de un
    /// bot (#374). Solo en vivo.
    MemoryTidyChanged {
        tidy: Box<MemoryTidyInfo>,
    },
    /// Sugerencia nueva, aceptada, descartada o caducada. Solo en vivo: se leen con
    /// `list_suggestions`.
    SuggestionChanged {
        suggestion: Box<Suggestion>,
    },
    /// Borrador nuevo, enviado, descartado o fallido (#346). Solo en vivo: se leen con
    /// `list_drafts`.
    DraftChanged {
        draft: Box<Draft>,
    },
    /// Ha cambiado la biblioteca de skills o las activas de un bot (`bot_id`) (#190). Solo en
    /// vivo: se leen con `list_skills`.
    SkillsChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot_id: Option<BotId>,
    },
    /// Han cambiado los secretos guardados de un bot (#340): uno nuevo, sustituido o
    /// revocado. Solo en vivo y sin valores: se leen con `list_bot_secrets`.
    BotSecretsChanged {
        bot_id: BotId,
    },
    /// Las notas del diff de una tarea han cambiado (nueva, borrada o enviada). Solo en vivo:
    /// se leen con `list_diff_notes`.
    DiffNotesChanged {
        task_id: TaskId,
    },
    /// Las reglas de permisos de un bot han cambiado (la persona, «siempre» en una pregunta,
    /// una propuesta aceptada o una vuelta atrás). Solo en vivo: se leen con
    /// `list_permission_rules`.
    PermissionRulesChanged {
        bot_id: BotId,
        rules: Vec<PermissionRule>,
    },
    /// Parte diario publicado o puesto al día (#356). Solo en vivo: se lee con `get_brief` o
    /// `list_briefs`; el texto del mensaje llega con `message_created`/`message_updated`.
    BriefChanged {
        brief: Box<Brief>,
    },
    /// Un motor ha informado del uso de un turno y se ha apuntado (#38). Solo en vivo: el
    /// histórico se lee con `usage` y el último de un bot con `last_usage`.
    UsageRecorded {
        usage: Box<UsageRecord>,
    },
    /// Ha cambiado la bandeja «Te necesita» o los no leídos: `count` elementos y `unread`
    /// mensajes sin leer en total. Los clientes la vuelven a pedir con `attention`. Solo en
    /// vivo, sin `seq`: es una instantánea (no se reenvía al reanudar), así que un cliente que
    /// se suscribe o se reanuda pide `attention` en ese momento. El daemon no avisa en el
    /// escritorio: decide el cliente que tiene presencia.
    AttentionChanged {
        count: u32,
        unread: u32,
    },
    /// Han cambiado las reacciones de un mensaje o de una pregunta (#379): todas las que
    /// tiene ahora. Solo en vivo: al reconectar, `list_reactions`.
    ReactionsChanged {
        channel_id: ChannelId,
        target_id: Uuid,
        reactions: Vec<Reaction>,
    },
    /// Ha cambiado la solicitud de merge de una tarea (abierta, invalidada o aprobada) o hay un
    /// intento de aprobación nuevo (#82). Solo en vivo: se lee con `merge_readiness`.
    MergeChanged {
        task_id: TaskId,
    },
    /// Ha cambiado una pasarela de chat (#137): conexión, chats, código pendiente o un rechazo
    /// nuevo. Solo en vivo: se lee con `gateway_status`.
    GatewayChanged {
        gateway: Box<GatewayStatus>,
    },
    /// Variante de recepción. No se publica ni se reenvía a la interfaz.
    #[cfg_attr(test, schemars(skip))]
    #[serde(other)]
    Unknown,
}

impl Event {
    /// Nombre corto del evento (coincide con el `type` serializado).
    pub fn kind(&self) -> &'static str {
        match self {
            Event::MessageCreated { .. } => "message_created",
            Event::MessageUpdated { .. } => "message_updated",
            Event::MessageDelta { .. } => "message_delta",
            Event::ToolActivity { .. } => "tool_activity",
            Event::TurnPlan { .. } => "turn_plan",
            Event::SideAnswer { .. } => "side_answer",
            Event::MessageDone { .. } => "message_done",
            Event::BotStateChanged { .. } => "bot_state_changed",
            Event::BotCreated { .. } => "bot_created",
            Event::BotUpdated { .. } => "bot_updated",
            Event::BotDeleted { .. } => "bot_deleted",
            Event::ChannelCreated { .. } => "channel_created",
            Event::ChannelUpdated { .. } => "channel_updated",
            Event::WorkInboxUpdated { .. } => "work_inbox_updated",
            Event::TaskCreated { .. } => "task_created",
            Event::TaskUpdated { .. } => "task_updated",
            Event::DispatchUpdated { .. } => "dispatch_updated",
            Event::QuestionAsked { .. } => "question_asked",
            Event::QuestionExplanation { .. } => "question_explanation",
            Event::QuestionAnswered { .. } => "question_answered",
            Event::QuestionExpired { .. } => "question_expired",
            Event::GrantsChanged { .. } => "grants_changed",
            Event::TurnCancelled { .. } => "turn_cancelled",
            Event::QueueChanged { .. } => "queue_changed",
            Event::SchedulerChanged { .. } => "scheduler_changed",
            Event::KeepAwakeChanged { .. } => "keep_awake_changed",
            Event::Error { .. } => "error",
            Event::TimelineEntry { .. } => "timeline_entry",
            Event::MemoryChanged { .. } => "memory_changed",
            Event::ProfileProposalChanged { .. } => "profile_proposal_changed",
            Event::BotProposalChanged { .. } => "bot_proposal_changed",
            Event::RoutineChanged { .. } => "routine_changed",
            Event::RoutineDeleted { .. } => "routine_deleted",
            Event::RoutineRun { .. } => "routine_run",
            Event::RoutineProposalChanged { .. } => "routine_proposal_changed",
            Event::RoundChanged { .. } => "round_changed",
            Event::MemoryTidyChanged { .. } => "memory_tidy_changed",
            Event::SuggestionChanged { .. } => "suggestion_changed",
            Event::DraftChanged { .. } => "draft_changed",
            Event::SkillsChanged { .. } => "skills_changed",
            Event::BotSecretsChanged { .. } => "bot_secrets_changed",
            Event::DiffNotesChanged { .. } => "diff_notes_changed",
            Event::PermissionRulesChanged { .. } => "permission_rules_changed",
            Event::AttentionChanged { .. } => "attention_changed",
            Event::ReactionsChanged { .. } => "reactions_changed",
            Event::MergeChanged { .. } => "merge_changed",
            Event::BriefChanged { .. } => "brief_changed",
            Event::UsageRecorded { .. } => "usage_recorded",
            Event::GatewayChanged { .. } => "gateway_changed",
            Event::Unknown => "unknown",
        }
    }

    /// ¿Se guarda en el log de eventos (y lleva `seq`)? Los deltas de texto y las entradas
    /// de la línea de tiempo no: el texto completo llega en `message_done` y las entradas
    /// tienen su propia tabla.
    pub fn is_logged(&self) -> bool {
        !matches!(
            self,
            Event::Unknown
                | Event::QuestionExplanation { .. }
                | Event::MessageDelta { .. }
                | Event::TurnPlan { .. }
                | Event::SideAnswer { .. }
                | Event::TimelineEntry { .. }
                | Event::MemoryChanged { .. }
                | Event::ProfileProposalChanged { .. }
                | Event::BotProposalChanged { .. }
                | Event::RoutineChanged { .. }
                | Event::RoutineDeleted { .. }
                | Event::RoutineRun { .. }
                | Event::RoutineProposalChanged { .. }
                | Event::RoundChanged { .. }
                | Event::MemoryTidyChanged { .. }
                | Event::SuggestionChanged { .. }
                | Event::DraftChanged { .. }
                | Event::SkillsChanged { .. }
                | Event::BotSecretsChanged { .. }
                | Event::DiffNotesChanged { .. }
                | Event::PermissionRulesChanged { .. }
                | Event::MergeChanged { .. }
                | Event::GrantsChanged { .. }
                | Event::AttentionChanged { .. }
                | Event::ReactionsChanged { .. }
                | Event::BriefChanged { .. }
                | Event::UsageRecorded { .. }
                | Event::QueueChanged { .. }
                | Event::SchedulerChanged { .. }
                | Event::KeepAwakeChanged { .. }
                | Event::GatewayChanged { .. }
        )
    }
}

// ─────────────────────────── Utilidades ───────────────────────────

/// Serializa a una línea JSON terminada en `\n`.
pub fn to_line<T: Serialize>(value: &T) -> String {
    // Serializar estos tipos no puede fallar: no hay mapas con claves no-string.
    let mut s = serde_json::to_string(value).expect("tipo de protocolo serializable");
    s.push('\n');
    s
}

/// Normaliza una referencia a canal: quita el `#` inicial y espacios.
pub fn normalize_channel_ref(s: &str) -> &str {
    s.trim().trim_start_matches('#')
}

/// Milisegundos desde la época Unix.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_replies_to_is_optional_and_omitted_when_empty() {
        let id = Uuid::nil();
        let old_json = format!(
            r#"{{"id":"{id}","channel_id":"{id}","author":{{"kind":"human"}},"text":"hola","created_at_ms":1}}"#
        );
        let decoded: Message = serde_json::from_str(&old_json).unwrap();
        assert_eq!(decoded.replies_to, None);
        assert_eq!(
            (decoded.engine.as_deref(), decoded.model.as_deref()),
            (None, None)
        );
        let encoded = serde_json::to_string(&decoded).unwrap();
        assert!(!encoded.contains("replies_to"));
        assert!(!encoded.contains("engine"));
        assert!(!encoded.contains("model"));
        let mut with_empty = decoded;
        with_empty.replies_to = Some(Vec::new());
        assert!(
            !serde_json::to_string(&with_empty)
                .unwrap()
                .contains("replies_to")
        );
    }

    #[test]
    fn unknown_event_keeps_envelope_and_does_not_hide_bad_known_events() {
        let line = r#"{"kind":"event","event":{"type":"nuevo_en_el_futuro","x":42},"seq":7}"#;
        assert!(matches!(
            serde_json::from_str::<ServerMessage>(line).unwrap(),
            ServerMessage::Event {
                event: Event::Unknown,
                seq: Some(7)
            }
        ));
        assert!(!Event::Unknown.is_logged());
        assert!(
            serde_json::from_str::<Event>(r#"{"type":"attention_changed","unread":1}"#).is_err()
        );
    }

    #[test]
    fn hello_fields_are_compatible_in_both_directions() {
        #[derive(Deserialize)]
        struct LegacyHello {
            protocol_version: u32,
            daemon_version: String,
        }
        let legacy = serde_json::from_str::<Reply>(
            r#"{"type":"hello","protocol_version":1,"daemon_version":"viejo"}"#,
        )
        .unwrap();
        assert!(
            matches!(legacy, Reply::Hello { min_supported: None, capabilities, .. } if capabilities.is_empty())
        );
        let modern = Reply::Hello {
            protocol_version: 1,
            daemon_version: "nuevo".into(),
            min_supported: Some(1),
            capabilities: vec!["capacidad_futura".into()],
        };
        let legacy: LegacyHello =
            serde_json::from_value(serde_json::to_value(modern).unwrap()).unwrap();
        assert_eq!(legacy.protocol_version, 1);
        assert_eq!(legacy.daemon_version, "nuevo");
    }

    #[test]
    fn review_rules_travel_with_templates_and_old_replies_still_read() {
        let old: Reply =
            serde_json::from_str(r#"{"type":"templates","templates":[],"groups":[]}"#).unwrap();
        let Reply::Templates { review_rules, .. } = old else {
            panic!("{old:?}")
        };
        assert!(review_rules.is_empty());
        let reply = Reply::Templates {
            templates: Vec::new(),
            groups: Vec::new(),
            review_rules: vec![ReviewRuleSet {
                id: "seguridad".into(),
                name: "Seguridad".into(),
                blurb: "Secretos y entradas".into(),
                version: 2,
                text: "- Sin secretos".into(),
            }],
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert!(
            json.contains(r#""review_rules":[{"id":"seguridad""#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        assert_eq!(
            review_rules_open("seguridad", 2),
            "<!-- omabot-review-rules: seguridad v2 -->"
        );
        assert_eq!(
            review_rules_close("seguridad"),
            "<!-- /omabot-review-rules: seguridad -->"
        );
    }

    #[test]
    fn keep_awake_changed_is_live_only() {
        let ev = Event::KeepAwakeChanged {
            keep_awake: KeepAwakeStatus::default(),
        };
        assert!(!ev.is_logged());
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains(r#""type":"keep_awake_changed""#), "{json}");
    }

    #[test]
    fn request_wire_format() {
        let m = ClientMessage {
            id: 7,
            req: Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: "#general".into(),
                text: "hola".into(),
                attachments: vec![],
                mode: Default::default(),
                effort: None,
            },
        };
        let line = to_line(&m);
        assert_eq!(
            line,
            "{\"id\":7,\"req\":{\"type\":\"send_message\",\"channel\":\"#general\",\"text\":\"hola\"}}\n"
        );
        let back: ClientMessage = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn hello_client_defaults() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"hello","protocol_version":1}}"#)
                .unwrap();
        assert_eq!(
            m.req,
            Request::Hello {
                protocol_version: 1,
                client: String::new(),
                client_version: None,
            }
        );
        let m = ClientMessage {
            id: 2,
            req: Request::Hello {
                protocol_version: 1,
                client: "omabot-cli".into(),
                client_version: Some("1.2.3".into()),
            },
        };
        let line = serde_json::to_string(&m).unwrap();
        assert!(line.contains(r#""client_version":"1.2.3""#), "{line}");
        assert_eq!(serde_json::from_str::<ClientMessage>(&line).unwrap(), m);
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":3,"req":{"type":"list_clients"}}"#).unwrap();
        assert_eq!(m.req, Request::ListClients);
    }

    #[test]
    fn doctor_and_bug_report_wire_format() {
        #[derive(Deserialize, Debug, PartialEq)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum LegacyRequest {
            Doctor,
        }

        let m: ClientMessage = serde_json::from_str(r#"{"id":1,"req":{"type":"doctor"}}"#).unwrap();
        assert_eq!(
            serde_json::to_value(&m.req).unwrap(),
            serde_json::json!({ "type": "doctor" })
        );
        assert_eq!(
            m.req,
            Request::Doctor {
                include_forge_accounts: false
            }
        );
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"doctor","include_forge_accounts":true}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::Doctor {
                include_forge_accounts: true
            }
        );
        assert_eq!(
            serde_json::from_value::<LegacyRequest>(serde_json::to_value(&m.req).unwrap()).unwrap(),
            LegacyRequest::Doctor
        );
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":2,"req":{"type":"bug_report"}}"#).unwrap();
        assert_eq!(m.req, Request::BugReport { log_lines: None });
        let report = DoctorReport::new(vec![
            DoctorCheck {
                id: "engine.codex".into(),
                status: DoctorStatus::Warning,
                critical: true,
                detail: "x".into(),
                suggestion: None,
            },
            DoctorCheck {
                id: "forge.x".into(),
                status: DoctorStatus::Failed,
                critical: false,
                detail: "y".into(),
                suggestion: Some("z".into()),
            },
        ]);
        // Un aviso crítico o un fallo no crítico no tumban el informe.
        assert!(report.ok);
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["schema_version"], DOCTOR_SCHEMA_VERSION);
        assert_eq!(v["checks"][0]["status"], "warning");
        assert!(v["checks"][0].get("suggestion").is_none());
        // Los campos opcionales no aparecen si faltan, y un informe anterior se sigue leyendo.
        assert_eq!(v.as_object().unwrap().len(), 3);
        assert_eq!(serde_json::from_value::<DoctorReport>(v).unwrap(), report);
        let mut failed = report.checks.clone();
        failed[0].status = DoctorStatus::Failed;
        assert!(!DoctorReport::new(failed).ok);
    }

    #[test]
    fn get_skill_file_is_optional_and_old_request_remains_valid() {
        let old: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"get_skill","name":"informe"}}"#)
                .unwrap();
        assert_eq!(
            old.req,
            Request::GetSkill {
                name: "informe".into(),
                file: None
            }
        );
        assert_eq!(
            serde_json::to_value(&old.req).unwrap(),
            serde_json::json!({"type":"get_skill","name":"informe"})
        );
        let new: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"get_skill","name":"informe","file":"scripts/check.sh"}}"#,
        )
        .unwrap();
        assert_eq!(
            new.req,
            Request::GetSkill {
                name: "informe".into(),
                file: Some("scripts/check.sh".into())
            }
        );
    }

    #[test]
    fn bot_states_snake_case() {
        let all = [
            BotState::Idle,
            BotState::Listening,
            BotState::Thinking,
            BotState::Working,
            BotState::WaitingApproval,
            BotState::Blocked,
            BotState::Error,
            BotState::Celebrating,
            BotState::Sleeping,
            BotState::Patrolling,
        ];
        for s in all {
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(json, format!("\"{}\"", s.as_str()));
            assert_eq!(serde_json::from_str::<BotState>(&json).unwrap(), s);
        }
    }

    #[test]
    fn event_roundtrip() {
        let ev = ServerMessage::Event {
            event: Event::BotStateChanged {
                bot_id: Uuid::now_v7(),
                state: BotState::WaitingApproval,
            },
            seq: Some(42),
        };
        let line = to_line(&ev);
        assert!(line.contains("\"kind\":\"event\""));
        assert!(line.contains("\"type\":\"bot_state_changed\""));
        assert!(line.contains("\"state\":\"waiting_approval\""));
        assert!(line.contains("\"seq\":42"), "{line}");
        let back: ServerMessage = serde_json::from_str(&line).unwrap();
        assert_eq!(back, ev);
    }

    #[test]
    fn author_tagging() {
        let a = Author::Bot {
            bot_id: Uuid::nil(),
        };
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"kind":"bot","bot_id":"00000000-0000-0000-0000-000000000000"}"#
        );
        assert_eq!(
            serde_json::to_string(&Author::Human).unwrap(),
            r#"{"kind":"human"}"#
        );
        assert_eq!(
            serde_json::to_string(&Author::System).unwrap(),
            r#"{"kind":"system"}"#
        );
        let back: Author = serde_json::from_str(r#"{"kind":"system"}"#).unwrap();
        assert!(back.is_system() && !back.is_human());
    }

    #[test]
    fn channel_pages_wire_format_is_additive() {
        let id = Uuid::nil();
        let list = serde_json::json!({"type": "list_channel_pages", "channel": "general"});
        let req: Request = serde_json::from_value(list.clone()).unwrap();
        assert_eq!(
            req,
            Request::ListChannelPages {
                channel: "general".into(),
                before: None
            }
        );
        assert_eq!(serde_json::to_value(req).unwrap(), list);
        let read = Request::GetChannelPage {
            channel: "general".into(),
            page_id: id,
        };
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            serde_json::json!({
                "type": "get_channel_page", "channel": "general", "page_id": id,
            })
        );
        let summary = ChannelPageSummary {
            id,
            title: "Informe".into(),
            version: 2,
        };
        assert_eq!(
            serde_json::to_value(Reply::ChannelPages {
                pages: vec![summary.clone()],
                next_before: Some(id)
            })
            .unwrap(),
            serde_json::json!({
                "type": "channel_pages", "pages": [{"id": id, "title": "Informe", "version": 2}],
                "next_before": id,
            })
        );
        let value = serde_json::json!({
            "type": "channel_page", "page": {"id": id, "title": "Informe", "version": 2, "markdown": "Texto"},
        });
        let reply = Reply::ChannelPage {
            page: ChannelPage {
                summary,
                markdown: "Texto".into(),
            },
        };
        assert_eq!(serde_json::to_value(&reply).unwrap(), value);
        assert_eq!(serde_json::from_value::<Reply>(value).unwrap(), reply);
    }

    #[test]
    fn history_and_states_wire_format() {
        let m: ClientMessage = serde_json::from_str(
            r##"{"id":2,"req":{"type":"list_messages","channel":"#general"}}"##,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::ListMessages {
                channel: "#general".into(),
                limit: None
            }
        );
        assert_eq!(
            to_line(&ClientMessage {
                id: 3,
                req: Request::BotStates
            }),
            "{\"id\":3,\"req\":{\"type\":\"bot_states\"}}\n"
        );
        let reply = ServerMessage::Reply {
            id: 3,
            reply: Reply::BotStates {
                states: vec![BotStateEntry {
                    bot_id: Uuid::nil(),
                    state: BotState::Thinking,
                }],
            },
        };
        let line = to_line(&reply);
        assert!(line.contains(r#""type":"bot_states""#));
        assert!(line.contains(r#""state":"thinking""#));
        assert_eq!(serde_json::from_str::<ServerMessage>(&line).unwrap(), reply);
    }

    #[test]
    fn search_wire_format() {
        // Lo mínimo: la consulta; el ámbito por defecto es todo.
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"search","query":"decidimos"}}"#)
                .unwrap();
        assert_eq!(
            m.req,
            Request::Search {
                query: "decidimos".into(),
                scope: SearchScope::All,
                limit: None,
                channel: None,
            }
        );
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"search","query":"x","scope":"memory","limit":5}}"#,
        )
        .unwrap();
        assert!(matches!(
            m.req,
            Request::Search {
                scope: SearchScope::Memory,
                limit: Some(5),
                ..
            }
        ));
        let around: ClientMessage = serde_json::from_str(
            r#"{"id":3,"req":{"type":"list_messages_around","message_id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(
            around.req,
            Request::ListMessagesAround {
                message_id: Uuid::nil(),
                before: None
            }
        );

        let reply = ServerMessage::Reply {
            id: 1,
            reply: Reply::SearchResults {
                hits: vec![SearchHit {
                    kind: SearchHitKind::Message,
                    channel_id: Some(Uuid::nil()),
                    message_id: Some(Uuid::nil()),
                    task_id: None,
                    routine_id: None,
                    memory_entry_id: None,
                    skill_name: None,
                    bot_id: None,
                    author: Some(Author::Human),
                    title: None,
                    snippet: parse_snippet("lo que \u{2}decidimos\u{3}"),
                    created_at_ms: 1,
                }],
                took_ms: 3,
            },
        };
        let line = to_line(&reply);
        assert!(line.contains(r#""type":"search_results""#), "{line}");
        assert!(line.contains(r#""kind":"message""#), "{line}");
        assert!(
            line.contains(r#"{"text":"decidimos","hit":true}"#),
            "{line}"
        );
        // Lo que no aplica no viaja.
        assert!(!line.contains("task_id"), "{line}");
        assert_eq!(serde_json::from_str::<ServerMessage>(&line).unwrap(), reply);
    }

    #[test]
    fn identity_and_front_requests() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"delete_bot","id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::DeleteBot {
                id: Uuid::nil(),
                new_front: None
            }
        );
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"set_front","bot_id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::SetFront {
                bot_id: Uuid::nil(),
                grant_coordination: false
            }
        );
        let put = ClientMessage {
            id: 3,
            req: Request::PutBotFile {
                bot_id: Uuid::nil(),
                name: BOT_FILE_SOUL.into(),
                content: "Hablas bajito.".into(),
            },
        };
        let line = to_line(&put);
        assert!(line.contains(r#""type":"put_bot_file""#), "{line}");
        assert!(line.contains(r#""name":"SOUL.md""#), "{line}");
        assert_eq!(serde_json::from_str::<ClientMessage>(&line).unwrap(), put);
        assert_eq!(identity_file_limit(USER_FILE), Some(MAX_USER_BYTES));
        assert_eq!(identity_file_limit("../etc/passwd"), None);
        assert!(BOT_FILES.iter().all(|f| identity_file_limit(f).is_some()));
    }

    #[test]
    fn checked_bot_update_requires_an_explicit_snapshot() {
        let frame = r#"{"id":1,"req":{"type":"update_bot_checked","id":"00000000-0000-0000-0000-000000000000","expected":{"id":"00000000-0000-0000-0000-000000000000","name":"Faro","engine":"fake","mascot_seed":1,"created_at_ms":0},"name":"Faro nuevo"}}"#;
        let parsed: ClientMessage = serde_json::from_str(frame).unwrap();
        assert!(
            matches!(&parsed.req, Request::UpdateBotChecked { expected, spec, .. }
            if expected.name == "Faro" && spec.name == "Faro nuevo")
        );
        assert_eq!(
            serde_json::from_str::<ClientMessage>(&to_line(&parsed)).unwrap(),
            parsed
        );
        assert!(serde_json::from_str::<ClientMessage>(
            r#"{"id":1,"req":{"type":"update_bot_checked","id":"00000000-0000-0000-0000-000000000000","name":"Faro"}}"#
        ).is_err());
    }

    #[test]
    fn memory_requests_replies_and_event() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"forget_memory","bot_id":"00000000-0000-0000-0000-000000000000","id":"abc"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::ForgetMemory {
                bot_id: Uuid::nil(),
                id: "abc".into()
            }
        );
        for req in [
            Request::ListMemory {
                bot_id: Uuid::nil(),
            },
            Request::AddMemory {
                bot_id: Uuid::nil(),
                text: "té".into(),
                until: None,
            },
            Request::PinMemory {
                bot_id: Uuid::nil(),
                id: "abc".into(),
                pinned: true,
                until: Some("2027-01-31".into()),
            },
            Request::UpdateMemory {
                bot_id: Uuid::nil(),
                id: "abc".into(),
                text: "café".into(),
            },
            Request::ClearMemory {
                bot_id: Uuid::nil(),
            },
        ] {
            let line = to_line(&ClientMessage { id: 2, req });
            assert!(line.contains("_memory\""), "{line}");
            serde_json::from_str::<ClientMessage>(&line).unwrap();
        }
        let reply = Reply::Memory {
            memory: BotMemory {
                bot_id: Uuid::nil(),
                entries: vec![MemoryEntry {
                    id: "abc".into(),
                    date: None,
                    origin: Some(MemoryOrigin::Person),
                    text: "té".into(),
                    pinned: false,
                    until: None,
                    protected: true,
                }],
                bytes: 10,
                max_bytes: MAX_MEMORY_BYTES as u64,
                in_prompt: 1,
                prompt_limit_chars: MEMORY_PROMPT_CHARS as u64,
                path: "/x/MEMORY.md".into(),
            },
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert!(json.contains(r#""origin":"person""#), "{json}");
        assert!(!json.contains("date"), "{json}");
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        let ev = Event::MemoryChanged {
            bot_id: Uuid::nil(),
        };
        assert_eq!(ev.kind(), "memory_changed");
        assert!(!ev.is_logged());
        assert_eq!(MemoryOrigin::parse(" Persona "), Some(MemoryOrigin::Person));
        assert_eq!(MemoryOrigin::Bot.as_file_str(), "bot");
        assert!(TOOL_CAPABILITIES.contains(&CAP_MEMORY));
    }

    #[test]
    fn memory_tidy_requests_replies_and_events() {
        for (req, kind) in [
            (
                Request::GetMemoryTidy {
                    bot_id: Uuid::nil(),
                },
                "get_memory_tidy",
            ),
            (
                Request::SetMemoryTidy {
                    bot_id: Uuid::nil(),
                    config: MemoryTidyConfig::default(),
                },
                "set_memory_tidy",
            ),
            (
                Request::RunMemoryTidy {
                    bot_id: Uuid::nil(),
                },
                "run_memory_tidy",
            ),
            (
                Request::UndoMemory {
                    bot_id: Uuid::nil(),
                },
                "undo_memory",
            ),
        ] {
            let line = to_line(&ClientMessage { id: 2, req });
            assert!(line.contains(&format!("\"{kind}\"")), "{line}");
            serde_json::from_str::<ClientMessage>(&line).unwrap();
        }
        // `add_memory` de antes, sin `until`, se sigue leyendo.
        let old: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"add_memory","bot_id":"00000000-0000-0000-0000-000000000000","text":"x"}}"#,
        )
        .unwrap();
        assert!(matches!(old.req, Request::AddMemory { until: None, .. }));
        let c = MemoryTidyConfig::default();
        assert!(c.enabled && c.validate().is_ok());
        assert_eq!(c.describe(), "cada 7 días");
        assert!(
            MemoryTidyConfig {
                every_days: 0,
                ..c.clone()
            }
            .validate()
            .is_err()
        );
        let draft = MemoryTidyDraft {
            base_hash: "abc".into(),
            changes: vec![MemoryChange {
                kind: MemoryChangeKind::Merge,
                ids: vec!["a".into(), "b".into()],
                before: vec!["- uno".into(), "- dos".into()],
                after: Some("- uno y dos".into()),
                value: Some("uno y dos".into()),
                note: None,
            }],
            summary: "Fusiono".into(),
            dropped: vec![],
            engine: "fake".into(),
            entries_before: 2,
            entries_after: 1,
        };
        let s: Suggestion = serde_json::from_value(serde_json::json!({
            "id": Uuid::nil(), "bot_id": Uuid::nil(), "kind": "memory", "title": "t",
            "state": "pending", "created_at_ms": 1, "memory": draft,
        }))
        .unwrap();
        assert_eq!(s.kind, SuggestionKind::Memory);
        assert_eq!(s.memory.as_deref(), Some(&draft));
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""kind":"merge""#), "{json}");
        let ev = Event::MemoryTidyChanged {
            tidy: Box::new(MemoryTidyInfo {
                bot_id: Uuid::nil(),
                config: c,
                custom: false,
                last_run_ms: None,
                last_outcome: Some(MemoryTidyOutcome::Proposed),
                last_note: None,
                next_run_ms: None,
                pending: None,
                snapshots: vec![],
            }),
        };
        assert_eq!(ev.kind(), "memory_tidy_changed");
        assert!(!ev.is_logged());
        assert_eq!(
            MemoryTidyOutcome::parse("unchanged"),
            Some(MemoryTidyOutcome::Unchanged)
        );
    }

    #[test]
    fn diff_note_requests_replies_and_events_are_additive() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"add_diff_note","task_id":"00000000-0000-0000-0000-000000000000","path":"src/a.rs","line":3,"body":"Ojo"}}"#,
        )
        .unwrap();
        let Request::AddDiffNote { side, line, .. } = m.req else {
            panic!("add_diff_note")
        };
        assert_eq!((side, line), (DiffSide::New, 3));
        for req in [
            Request::TaskDiff {
                task_id: Uuid::nil(),
            },
            Request::ListDiffNotes {
                task_id: Uuid::nil(),
            },
            Request::DeleteDiffNote { id: Uuid::nil() },
            Request::SendDiffNotes {
                task_id: Uuid::nil(),
                extra: None,
            },
        ] {
            let line = to_line(&ClientMessage { id: 2, req });
            assert!(!line.contains("extra"), "{line}");
            serde_json::from_str::<ClientMessage>(&line).unwrap();
        }
        assert!(
            Request::SendDiffNotes {
                task_id: Uuid::nil(),
                extra: None
            }
            .is_slow()
        );
        let ev = Event::DiffNotesChanged {
            task_id: Uuid::nil(),
        };
        assert_eq!(ev.kind(), "diff_notes_changed");
        assert!(!ev.is_logged());
        let reply = Reply::DiffNotes { notes: vec![] };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(json, r#"{"type":"diff_notes","notes":[]}"#);
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
    }

    #[test]
    fn attention_requests_replies_and_events_are_additive() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"attention"}}"#).unwrap();
        assert_eq!(m.req, Request::Attention);
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":2,"req":{"type":"mark_read","channel":"general"}}"#)
                .unwrap();
        let Request::MarkRead {
            channel,
            message_id,
        } = m.req
        else {
            panic!("mark_read")
        };
        assert_eq!((channel.as_str(), message_id), ("general", None));
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":3,"req":{"type":"dismiss_attention","key":"pr_ready:t:abc"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::DismissAttention {
                key: "pr_ready:t:abc".into()
            }
        );
        let reply = Reply::Attention {
            count: 0,
            items: vec![],
            unread: vec![ChannelUnread {
                channel_id: Uuid::nil(),
                unread: 3,
                last_read: None,
            }],
            snoozes: vec![],
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(
            json,
            r#"{"type":"attention","count":0,"items":[],"unread":[{"channel_id":"00000000-0000-0000-0000-000000000000","unread":3}]}"#
        );
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        let ev = Event::AttentionChanged {
            count: 2,
            unread: 1,
        };
        assert_eq!(ev.kind(), "attention_changed");
        assert!(!ev.is_logged());
        assert_eq!(
            serde_json::to_string(&ev).unwrap(),
            r#"{"type":"attention_changed","count":2,"unread":1}"#
        );
    }

    #[test]
    fn routine_requests_replies_and_events_are_additive() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"list_routines"}}"#).unwrap();
        assert_eq!(m.req, Request::ListRoutines { bot_id: None });
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"create_routine","routine":{"bot_id":"00000000-0000-0000-0000-000000000000","name":"Resumen","instruction":"Resume el día.","trigger":{"kind":"cron","expr":"@daily"}}}}"#,
        )
        .unwrap();
        let Request::CreateRoutine { routine } = m.req else {
            panic!("create_routine")
        };
        assert!(routine.enabled && routine.catch_up && routine.precheck.is_none());
        // #647: la versión esperada es opcional; un cliente anterior no la manda.
        for kind in ["delete_routine", "run_routine_now"] {
            let line = format!(
                r#"{{"id":4,"req":{{"type":"{kind}","id":"{}"}}}}"#,
                Uuid::nil()
            );
            let m: ClientMessage = serde_json::from_str(&line).unwrap();
            assert!(matches!(
                m.req,
                Request::DeleteRoutine {
                    expected_updated_at_ms: None,
                    ..
                } | Request::RunRoutineNow {
                    expected_updated_at_ms: None,
                    ..
                }
            ));
            assert_eq!(to_line(&m).trim_end(), line);
        }
        for req in [
            Request::UpdateRoutine {
                id: Uuid::nil(),
                routine,
                expected_updated_at_ms: Some(7),
            },
            Request::DeleteRoutine {
                id: Uuid::nil(),
                expected_updated_at_ms: Some(7),
            },
            Request::RunRoutineNow {
                id: Uuid::nil(),
                expected_updated_at_ms: Some(7),
            },
            Request::ListRoutineRuns {
                id: Uuid::nil(),
                limit: None,
            },
            Request::ListRoutineProposals { all: false },
            Request::AcceptRoutineProposal { id: Uuid::nil() },
            Request::RejectRoutineProposal { id: Uuid::nil() },
        ] {
            let line = to_line(&ClientMessage { id: 3, req });
            assert!(!line.contains("limit") && !line.contains("all"), "{line}");
            serde_json::from_str::<ClientMessage>(&line).unwrap();
        }
        let run = RoutineRun {
            engine: None,
            model: None,
            id: Uuid::nil(),
            routine_id: Uuid::nil(),
            bot_id: Uuid::nil(),
            reason: RunReason::Event,
            status: RoutineRunStatus::SkippedPrecheck,
            event_key: Some("ci_failed:a/b@main:1".into()),
            turn_id: None,
            note: None,
            started_at_ms: 1,
            ended_at_ms: Some(2),
            report: None,
        };
        let ev = Event::RoutineRun { run: run.clone() };
        assert_eq!(ev.kind(), "routine_run");
        assert!(!ev.is_logged());
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains(r#""status":"skipped_precheck""#), "{json}");
        let reply = Reply::RoutineRuns { runs: vec![run] };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        assert!(!Event::RoutineDeleted { id: Uuid::nil() }.is_logged());
    }

    #[test]
    fn dispatch_requests_and_events_are_additive() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"list_dispatches","task_id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::ListDispatches {
                task_id: Uuid::nil()
            }
        );
        let d = Dispatch {
            id: Uuid::nil(),
            task_id: Uuid::nil(),
            bot_id: Uuid::nil(),
            dispatched_by: None,
            attempt: 2,
            kind: DispatchKind::Work,
            state: DispatchState::Done,
            summary: Some("Hecho.".into()),
            next: None,
            turn_id: None,
            reminded: true,
            started_at_ms: 1,
            ended_at_ms: Some(2),
            report_schema: None,
            result: None,
            schema_errors: Vec::new(),
        };
        let ev = Event::DispatchUpdated {
            dispatch: d.clone(),
        };
        assert_eq!(ev.kind(), "dispatch_updated");
        assert!(ev.is_logged());
        let line = to_line(&ServerMessage::Event {
            event: ev,
            seq: Some(3),
        });
        assert!(line.contains(r#""type":"dispatch_updated""#), "{line}");
        assert!(line.contains(r#""state":"done""#), "{line}");
        let r = Reply::Dispatches {
            dispatches: vec![d],
        };
        let back: Reply = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        assert!(TOOL_CAPABILITIES.contains(&CAP_WORKER));
    }

    #[test]
    fn bot_proposal_and_version_requests_are_additive() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"list_bot_proposals"}}"#).unwrap();
        assert_eq!(
            m.req,
            Request::ListBotProposals {
                all: false,
                bot_id: None
            }
        );
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"revert_bot","bot_id":"00000000-0000-0000-0000-000000000000","version":3}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::RevertBot {
                bot_id: Uuid::nil(),
                version: 3
            }
        );
        for req in [
            Request::ListBotProposals {
                all: true,
                bot_id: Some(Uuid::nil()),
            },
            Request::AcceptBotProposal { id: Uuid::nil() },
            Request::RejectBotProposal { id: Uuid::nil() },
            Request::ListBotVersions {
                bot_id: Uuid::nil(),
                limit: None,
            },
        ] {
            let line = to_line(&ClientMessage { id: 3, req });
            assert!(!line.contains("limit"), "{line}");
            serde_json::from_str::<ClientMessage>(&line).unwrap();
        }
        let proposal = BotProposal {
            id: Uuid::nil(),
            bot_id: Uuid::nil(),
            proposed_by: Uuid::nil(),
            reason: "Para que pruebe antes.".into(),
            state: BotProposalState::Pending,
            base_version: Some(1),
            applied_version: None,
            created_at_ms: 1,
            decided_at_ms: None,
            changes: diff_configs(
                &BotConfig::default(),
                &BotConfig {
                    capabilities: vec![CAP_DEV.into()],
                    ..BotConfig::default()
                },
            ),
        };
        assert!(proposal.sensitive());
        let ev = Event::BotProposalChanged {
            proposal: proposal.clone(),
        };
        assert_eq!(ev.kind(), "bot_proposal_changed");
        assert!(!ev.is_logged());
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains(r#""type":"bot_proposal_changed""#), "{json}");
        assert!(json.contains(r#""sensitive":true"#), "{json}");
        let reply = Reply::BotProposals {
            proposals: vec![proposal],
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
    }

    #[test]
    fn profile_proposal_requests_replies_and_event() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"accept_profile_proposal","id":"00000000-0000-0000-0000-000000000000","edited_text":"Vive en Lugo."}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::AcceptProfileProposal {
                id: Uuid::nil(),
                edited_text: Some("Vive en Lugo.".into()),
            }
        );
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":2,"req":{"type":"list_profile_proposals"}}"#).unwrap();
        assert_eq!(m.req, Request::ListProfileProposals { all: false });
        for req in [
            Request::ListProfileProposals { all: true },
            Request::AcceptProfileProposal {
                id: Uuid::nil(),
                edited_text: None,
            },
            Request::RejectProfileProposal { id: Uuid::nil() },
        ] {
            let line = to_line(&ClientMessage { id: 3, req });
            assert!(line.contains("_profile_proposal"), "{line}");
            assert!(!line.contains("edited_text"), "{line}");
            serde_json::from_str::<ClientMessage>(&line).unwrap();
        }
        let proposal = ProfileProposal {
            id: Uuid::nil(),
            bot_id: Uuid::nil(),
            text: "Vive en Lugo.".into(),
            reason: "Lo dijo hoy.".into(),
            state: ProfileProposalState::Pending,
            accepted_text: None,
            created_at_ms: 1,
            decided_at_ms: None,
        };
        let ev = Event::ProfileProposalChanged {
            proposal: proposal.clone(),
        };
        assert_eq!(ev.kind(), "profile_proposal_changed");
        assert!(!ev.is_logged());
        let json = serde_json::to_string(&ev).unwrap();
        assert!(
            json.contains(r#""type":"profile_proposal_changed""#),
            "{json}"
        );
        let reply = Reply::ProfileProposals {
            proposals: vec![proposal],
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert!(json.contains(r#""state":"pending""#), "{json}");
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
    }

    #[test]
    fn create_bot_is_backwards_compatible() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"create_bot","name":"Dev"}}"#).unwrap();
        assert_eq!(m.req, Request::CreateBot(BotSpec::new("Dev")));
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"create_bot","name":"Dev","skip_welcome":true}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::CreateBot(BotSpec {
                skip_welcome: true,
                ..BotSpec::new("Dev")
            })
        );
        let up = ClientMessage {
            id: 2,
            req: Request::UpdateBot {
                id: Uuid::nil(),
                spec: BotSpec {
                    model: Some("m".into()),
                    template: Some("planner".into()),
                    capabilities: vec![plugin_capability("p")],
                    ..BotSpec::new("Rev")
                },
            },
        };
        let line = to_line(&up);
        assert!(line.contains(r#""type":"update_bot""#), "{line}");
        assert!(line.contains(r#""template":"planner""#), "{line}");
        assert!(line.contains(r#""capabilities":["plugin:p"]"#), "{line}");
        // Sin pedirlo, `keep_mascot` ni se escribe: la línea es la de siempre.
        assert!(!line.contains("keep_mascot"), "{line}");
        assert_eq!(serde_json::from_str::<ClientMessage>(&line).unwrap(), up);
        let keep: BotSpec = serde_json::from_str(r#"{"name":"Rev","keep_mascot":true}"#).unwrap();
        assert!(keep.keep_mascot);
    }

    #[test]
    fn old_bots_and_channels_still_parse() {
        let b: Bot = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","name":"C","engine":"default","mascot_seed":1,"created_at_ms":0}"#,
        )
        .unwrap();
        assert!(b.mascot.is_none() && b.capabilities.is_empty() && b.channel_id.is_none());
        assert!(!b.is_front && b.template.is_none());
        let c: Channel = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","name":"general","created_at_ms":0}"#,
        )
        .unwrap();
        assert_eq!(c.bot_id, None);
    }

    #[test]
    fn channel_and_template_requests() {
        let m: ClientMessage = serde_json::from_str(
            r##"{"id":1,"req":{"type":"create_channel","name":"#oficina","members":["00000000-0000-0000-0000-000000000000"],"instructions":"Tono formal."}}"##,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::CreateChannel(ChannelSpec {
                members: vec![Uuid::nil()],
                instructions: Some("Tono formal.".into()),
                ..ChannelSpec::new("#oficina")
            })
        );
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"archive_channel","channel":"oficina"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::ArchiveChannel {
                channel: "oficina".into(),
                archived: true
            }
        );
        let up = Request::UpdateChannel {
            channel: "oficina".into(),
            name: None,
            description: None,
            members: Some(vec![]),
            instructions: None,
            workdir: Some(String::new()),
            reply_mode: None,
            max_bot_replies: None,
        };
        let line = to_line(&up);
        assert!(
            line.contains(r#""members":[]"#) && !line.contains("name"),
            "{line}"
        );
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), up);
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":3,"req":{"type":"list_templates"}}"#).unwrap();
        assert_eq!(m.req, Request::ListTemplates);
        assert_eq!(identity_file_limit(CHANNEL_FILE), Some(MAX_CHANNEL_BYTES));
        // Un canal de antes no trae los campos nuevos; uno sin ellos no los serializa.
        let c: Channel = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","name":"general","created_at_ms":0}"#,
        )
        .unwrap();
        assert!(c.members.is_empty() && !c.archived && c.workdir.is_none());
        let line = to_line(&c);
        assert!(
            !line.contains("members") && !line.contains("archived"),
            "{line}"
        );
    }

    #[test]
    fn group_fields_of_channels_and_accepted_messages() {
        // Un canal en modo de grupo los serializa; uno `single` sin límite, no (ver arriba).
        let mut c: Channel = serde_json::from_str(
            r#"{"id":"00000000-0000-0000-0000-000000000000","name":"equipo","created_at_ms":0,"reply_mode":"coordinator","max_bot_replies":2}"#,
        )
        .unwrap();
        assert_eq!(c.reply_mode, ReplyMode::Coordinator);
        assert_eq!(c.bot_reply_limit(), 2);
        c.max_bot_replies = Some(99);
        assert_eq!(c.bot_reply_limit(), MAX_BOT_REPLIES);
        c.max_bot_replies = None;
        assert_eq!(c.bot_reply_limit(), DEFAULT_MAX_BOT_REPLIES);
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"update_channel","channel":"equipo","reply_mode":"all","max_bot_replies":0}}"#,
        )
        .unwrap();
        assert!(matches!(
            m.req,
            Request::UpdateChannel {
                reply_mode: Some(ReplyMode::All),
                max_bot_replies: Some(0),
                ..
            }
        ));
        // `responders` es opcional: un cliente anterior lo ignora y uno nuevo lo tolera ausente.
        let r: Reply = serde_json::from_str(
            r#"{"type":"message_accepted","message_id":"00000000-0000-0000-0000-000000000000","channel_id":"00000000-0000-0000-0000-000000000000","bot_id":"00000000-0000-0000-0000-000000000000","reply_id":"00000000-0000-0000-0000-000000000000"}"#,
        )
        .unwrap();
        assert!(
            matches!(r, Reply::MessageAccepted { ref responders, .. } if responders.is_empty())
        );
        assert!(!to_line(&r).contains("responders"));
    }

    #[test]
    fn secrets_are_hidden_in_debug() {
        let req = Request::SetEngineConfig {
            engine_id: "openrouter".into(),
            base_url: None,
            api_key: Some(SecretString::new("sk-muy-secreta")),
            clear_api_key: false,
            attempt_id: None,
        };
        assert!(!format!("{req:?}").contains("sk-muy-secreta"));
        // En el cable sí viaja (del cliente al daemon, por el socket privado).
        assert!(to_line(&req).contains("sk-muy-secreta"));
        assert!(req.is_slow());
    }

    #[test]
    fn mascot_validation() {
        let mut m = MascotLook::new("nube", "mixto", "#7aa2f7");
        assert!(m.validate().is_ok());
        m.color = "azul".into();
        assert!(m.validate().is_err());
        m.color = "#7aa2f7".into();
        m.kind = "dragón".into();
        assert!(m.validate().is_err());
        m.kind = "hoja".into();
        m.eyes = "tres".into();
        assert!(m.validate().is_err());
        m.eyes = "rendija".into();
        m.gaze = "arriba".into();
        assert!(m.validate().is_err());
        m.gaze = "lado".into();
        assert!(m.validate().is_ok());
        // Sin normalizar, lo antiguo no vale.
        m.kind = "pompon".into();
        assert!(m.validate().is_err());
    }

    #[test]
    fn mascot_lists_cover_the_system() {
        assert_eq!(MASCOT_KINDS.len(), 16);
        assert_eq!(MASCOT_MATERIALS.len(), 3);
        assert_eq!(MASCOT_EYES.len(), 5);
        for k in MASCOT_KINDS {
            assert!(
                MascotLook::new(k, "trazo", "#ffffff").validate().is_ok(),
                "{k}"
            );
        }
    }

    /// Un cliente anterior a #544 solo sabe pintar las formas y los materiales de #117.
    #[test]
    fn old_clients_keep_drawing_every_mascot() {
        // `MascotLook` y sus valores tal como eran antes de #544.
        #[derive(Deserialize)]
        struct OldLook {
            kind: String,
            material: String,
            color: String,
            accessory: String,
        }
        let kinds = ["pompon", "gota", "bollito", "peluche", "mochi", "pixel"];
        let materials = ["fur", "felt", "gummy", "clay", "flat"];

        // Una mascota antigua conserva su forma al pasar por el daemon nuevo.
        for k in kinds {
            for m in materials {
                let old = format!(
                    r##"{{"kind":"{k}","material":"{m}","color":"#7aa2f7","accessory":"bow"}}"##
                );
                let look: MascotLook = serde_json::from_str(&old).unwrap();
                assert!(look.validate().is_ok());
                let seen: OldLook =
                    serde_json::from_str(&serde_json::to_string(&look).unwrap()).unwrap();
                assert_eq!(seen.kind, k);
                assert!(materials.contains(&seen.material.as_str()));
                assert_eq!(seen.color, "#7aa2f7");
                assert_eq!(seen.accessory, "bow");
            }
        }
        // Una nueva también le llega con valores conocidos, y un cliente nuevo la recupera entera.
        for k in MASCOT_KINDS {
            for m in MASCOT_MATERIALS {
                let mut look = MascotLook::new(k, m, "#7aa2f7");
                look.eyes = "uno".into();
                look.gaze = "lado".into();
                let json = serde_json::to_string(&look).unwrap();
                let seen: OldLook = serde_json::from_str(&json).unwrap();
                assert!(kinds.contains(&seen.kind.as_str()), "{k}");
                assert!(materials.contains(&seen.material.as_str()), "{m}");
                assert_eq!(serde_json::from_str::<MascotLook>(&json).unwrap(), look);
            }
        }
    }

    #[test]
    fn legacy_mascots_read_as_their_equivalent() {
        // Lo que guardaba #117: sin ojos ni mirada.
        let old =
            r##"{"kind":"pompon","material":"felt","color":"#7aa2f7","accessory":"headset"}"##;
        let m: MascotLook = serde_json::from_str(old).unwrap();
        assert_eq!(m.eyes, "pastillas");
        assert_eq!(m.gaze, "frente");
        assert_eq!((m.kind.as_str(), m.material.as_str()), ("nube", "solido"));
        assert_eq!(m.accessory, "headset");
        assert!(m.validate().is_ok());
        for (old, new) in [
            ("pompon", "nube"),
            ("gota", "gota"),
            ("bollito", "alubia"),
            ("peluche", "pastilla"),
            ("mochi", "arco"),
            ("pixel", "cuadrado"),
        ] {
            assert_eq!(
                MascotLook::new(old, "flat", "#000000").normalized().kind,
                new
            );
        }
        for (old, new) in [
            ("fur", "solido"),
            ("felt", "solido"),
            ("clay", "solido"),
            ("gummy", "mixto"),
            ("flat", "trazo"),
        ] {
            assert_eq!(
                MascotLook::new("gota", old, "#000000")
                    .normalized()
                    .material,
                new
            );
        }
        // Lo nuevo y lo desconocido no se tocan.
        let m = MascotLook::new("hoja", "trazo", "#000000");
        assert_eq!(m.clone().normalized(), m);
        assert_eq!(
            MascotLook::new("dragón", "x", "#000000").normalized().kind,
            "dragón"
        );
        // Sin accesorio también se lee.
        let m: MascotLook =
            serde_json::from_str(r##"{"kind":"hoja","material":"trazo","color":"#000000"}"##)
                .unwrap();
        assert_eq!(m.accessory, "none");
    }

    #[test]
    fn engine_status_wire_format() {
        let s = serde_json::to_string(&EngineStatus::Broken { detail: "x".into() }).unwrap();
        assert_eq!(s, r#"{"state":"broken","detail":"x"}"#);
        assert_eq!(
            serde_json::to_string(&EngineStatus::NeedsApiKey).unwrap(),
            r#"{"state":"needs_api_key"}"#
        );
    }

    #[test]
    fn engine_diagnostic_reads_optional_next_step() {
        let mut json = serde_json::json!({
            "id": "double",
            "display_name": "Motor de prueba",
            "kind": "cli",
            "available": true,
            "status": {"state": "unchecked"}
        });
        let legacy: EngineEntry = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(legacy.next_step, None);
        assert!(!legacy.personal_session_only);
        assert_eq!(legacy.status, EngineStatus::Unchecked);

        json["next_step"] = "Comprueba la sesión.".into();
        json["personal_session_only"] = true.into();
        let current: EngineEntry = serde_json::from_value(json).unwrap();
        assert_eq!(current.next_step.as_deref(), Some("Comprueba la sesión."));
        assert!(current.personal_session_only);
    }

    #[test]
    fn tool_requests_wire_format() {
        let call = ClientMessage {
            id: 4,
            req: Request::ToolCall {
                token: ToolToken::new("t0k"),
                bot_id: Uuid::nil(),
                name: "omabot_ping".into(),
                args: serde_json::json!({"x": 1}),
            },
        };
        let line = to_line(&call);
        assert_eq!(
            line,
            "{\"id\":4,\"req\":{\"type\":\"tool_call\",\"token\":\"t0k\",\
             \"bot_id\":\"00000000-0000-0000-0000-000000000000\",\"name\":\"omabot_ping\",\
             \"args\":{\"x\":1}}}\n"
        );
        assert_eq!(serde_json::from_str::<ClientMessage>(&line).unwrap(), call);

        // `args` es opcional y el token no se ve en `Debug`.
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":5,"req":{"type":"tool_call","token":"secreto","bot_id":"00000000-0000-0000-0000-000000000000","name":"x"}}"#,
        )
        .unwrap();
        let Request::ToolCall { args, .. } = &m.req else {
            panic!("{m:?}")
        };
        assert!(args.is_null());
        assert!(!format!("{m:?}").contains("secreto"));

        let list = to_line(&ClientMessage {
            id: 6,
            req: Request::ToolList {
                token: ToolToken::new("t"),
                bot_id: Uuid::nil(),
            },
        });
        assert!(list.contains(r#""type":"tool_list","token":"t""#));
    }

    #[test]
    fn tool_replies_wire_format() {
        let tools = ServerMessage::Reply {
            id: 1,
            reply: Reply::Tools {
                tools: vec![ToolSpec {
                    name: "omabot_ping".into(),
                    description: "d".into(),
                    input_schema: serde_json::json!({"type": "object"}),
                }],
            },
        };
        let line = to_line(&tools);
        assert!(line.contains(r#""type":"tools","tools":[{"name":"omabot_ping""#));
        assert!(line.contains(r#""input_schema":{"type":"object"}"#));
        assert_eq!(serde_json::from_str::<ServerMessage>(&line).unwrap(), tools);

        let ok = Reply::ToolResult {
            text: "pong".into(),
            data: None,
            is_error: false,
        };
        assert_eq!(
            serde_json::to_string(&ok).unwrap(),
            r#"{"type":"tool_result","text":"pong"}"#
        );
        let err: Reply =
            serde_json::from_str(r#"{"type":"tool_result","text":"mal","is_error":true}"#).unwrap();
        assert!(matches!(err, Reply::ToolResult { is_error: true, .. }));

        for (code, wire) in [
            (ErrorCode::Unauthorized, "\"unauthorized\""),
            (ErrorCode::Forbidden, "\"forbidden\""),
        ] {
            assert_eq!(serde_json::to_string(&code).unwrap(), wire);
        }
    }

    #[test]
    fn task_requests_and_events_wire_format() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"list_tasks"}}"#).unwrap();
        assert_eq!(
            m.req,
            Request::ListTasks {
                state: None,
                bot_id: None
            }
        );
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":2,"req":{"type":"list_tasks","state":"in_review"}}"#)
                .unwrap();
        assert!(matches!(
            m.req,
            Request::ListTasks {
                state: Some(TaskState::InReview),
                ..
            }
        ));
        let assign = to_line(&ClientMessage {
            id: 4,
            req: Request::AssignUnassignedTask {
                task_id: Uuid::nil(),
                bot_id: Uuid::nil(),
                expected_updated_at_ms: 12,
            },
        });
        let assign_value: serde_json::Value = serde_json::from_str(&assign).unwrap();
        assert_eq!(
            assign_value["req"]["type"], "assign_unassigned_task",
            "{assign}"
        );
        assert_eq!(
            assign_value["req"]["expected_updated_at_ms"], 12,
            "{assign}"
        );
        let get = to_line(&ClientMessage {
            id: 3,
            req: Request::GetTask { id: Uuid::nil() },
        });
        assert!(get.contains(r#""type":"get_task","id":"00000000"#), "{get}");
        let task = Task {
            id: Uuid::nil(),
            title: "t".into(),
            description: None,
            state: TaskState::PrOpen,
            repo: Some("o/r".into()),
            issue_number: Some(24),
            assigned_bot_id: None,
            worktree_path: None,
            branch: None,
            pr_number: Some(7),
            head_sha: None,
            created_by_bot_id: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            waiting_for_check: None,
            note: None,
        };
        // Un cliente nuevo lee tareas sin el campo y el aviso solo viaja durante la espera.
        let mut wire = serde_json::to_value(&task).unwrap();
        assert!(wire.get("waiting_for_check").is_none());
        assert_eq!(serde_json::from_value::<Task>(wire.clone()).unwrap(), task);
        wire["waiting_for_check"] = serde_json::json!(true);
        let waiting = serde_json::from_value::<Task>(wire).unwrap();
        assert_eq!(waiting.waiting_for_check, Some(true));
        assert_eq!(waiting.state, TaskState::PrOpen);
        let ev = Event::TaskUpdated { task };
        assert_eq!(ev.kind(), "task_updated");
        let line = to_line(&ServerMessage::Event {
            event: ev.clone(),
            seq: None,
        });
        assert!(line.contains(r#""type":"task_updated""#), "{line}");
        assert!(line.contains(r#""state":"pr_open""#), "{line}");
        assert_eq!(
            serde_json::from_str::<ServerMessage>(&line).unwrap(),
            ServerMessage::Event {
                event: ev,
                seq: None
            }
        );
    }

    #[test]
    fn task_grant_wire_format_is_opt_in() {
        let id = Uuid::nil();
        let legacy = serde_json::json!({"type": "answer_question", "id": id, "answer": "Sí"});
        assert_eq!(
            serde_json::from_value::<Request>(legacy).unwrap(),
            Request::AnswerQuestion {
                id,
                answer: "Sí".into(),
                grant: None
            }
        );
        assert_eq!(
            serde_json::to_value(Request::AnswerQuestionForTask {
                id,
                answer: "Sí".into()
            })
            .unwrap(),
            serde_json::json!({"type": "answer_question_for_task", "id": id, "answer": "Sí"})
        );
        assert_eq!(
            serde_json::to_value(Reply::TaskGrantOffer { offer: None }).unwrap(),
            serde_json::json!({"type": "task_grant_offer"})
        );
        let offer = TaskGrantOffer {
            task_id: id,
            approval: Approval {
                action: "tool:Bash".into(),
                scope: "du".into(),
            },
            expires_at_ms: 28_800_000,
        };
        assert_eq!(
            serde_json::to_value(Reply::TaskGrantOffer { offer: Some(offer) }).unwrap(),
            serde_json::json!({"type": "task_grant_offer", "offer": {
                "task_id": id, "approval": {"action": "tool:Bash", "scope": "du"}, "expires_at_ms": 28_800_000
            }})
        );
    }

    #[test]
    fn question_requests_and_events_wire_format() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":9,"req":{"type":"answer_questions","ids":["00000000-0000-0000-0000-000000000000"],"answer":"Denegar"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::AnswerQuestions {
                ids: vec![Uuid::nil()],
                answer: "Denegar".into(),
                skip_stale: false,
            }
        );
        let opted_in: ClientMessage = serde_json::from_str(
            r#"{"id":10,"req":{"type":"answer_questions","ids":["00000000-0000-0000-0000-000000000000"],"answer":"Denegar","skip_stale":true}}"#,
        )
        .unwrap();
        assert!(matches!(
            opted_in.req,
            Request::AnswerQuestions {
                skip_stale: true,
                ..
            }
        ));
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"list_questions"}}"#).unwrap();
        assert_eq!(m.req, Request::ListQuestions { all: false });
        let stats: ClientMessage =
            serde_json::from_str(r#"{"id":11,"req":{"type":"get_approval_stats"}}"#).unwrap();
        assert_eq!(stats.req, Request::GetApprovalStats);
        let reply = serde_json::to_value(Reply::ApprovalStats {
            days: vec![DailyApprovalStats {
                date: "2026-03-30".into(),
                has_data: true,
                human_received: 2,
                ..Default::default()
            }],
        })
        .unwrap();
        assert_eq!(reply["type"], "approval_stats");
        assert_eq!(reply["days"][0]["human_received"], 2);
        let line = to_line(&ClientMessage {
            id: 2,
            req: Request::AnswerQuestion {
                id: Uuid::nil(),
                answer: "Sí".into(),
                grant: None,
            },
        });
        assert!(
            line.contains(r#""type":"answer_question","id":"00000000-0000-0000-0000-000000000000","answer":"Sí"}"#),
            "{line}"
        );
        // «Permitir para esta sesión», con y sin plazo.
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":3,"req":{"type":"answer_question","id":"00000000-0000-0000-0000-000000000000","answer":"Sí","grant":{"ttl_s":600}}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::AnswerQuestion {
                id: Uuid::nil(),
                answer: "Sí".into(),
                grant: Some(GrantRequest {
                    ttl_s: Some(600),
                    ..Default::default()
                }),
            }
        );
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":4,"req":{"type":"list_grants"}}"#).unwrap();
        assert_eq!(m.req, Request::ListGrants);
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":5,"req":{"type":"revoke_grant","id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(m.req, Request::RevokeGrant { id: Uuid::nil() });
        let ev = Event::GrantsChanged { grants: vec![] };
        assert_eq!(ev.kind(), "grants_changed");
        assert!(!ev.is_logged());
        let q = Question {
            id: Uuid::nil(),
            bot_id: Uuid::nil(),
            channel_id: None,
            question: "¿Fusiono?".into(),
            options: vec!["Sí".into(), "No".into()],
            urgency: Urgency::High,
            state: QuestionState::Pending,
            answer: None,
            created_at_ms: 1,
            answered_at_ms: None,
            expires_at_ms: Some(2),
            on_expiry: Some("No".into()),
            approval: None,
            grantable: false,
            granted_by: None,
            audience: QuestionAudience::Human,
            secret: None,
            origin: None,
            explain: None,
            form: None,
        };
        let expired = Event::QuestionExpired {
            question: Question {
                state: QuestionState::Expired,
                answer: Some("No".into()),
                ..q.clone()
            },
        };
        assert_eq!(expired.kind(), "question_expired");
        assert!(expired.is_logged());
        assert!(to_line(&expired).contains(r#""state":"expired""#));
        let ev = Event::QuestionAsked { question: q };
        assert_eq!(ev.kind(), "question_asked");
        let line = to_line(&ServerMessage::Event {
            event: ev.clone(),
            seq: None,
        });
        assert!(line.contains(r#""type":"question_asked""#), "{line}");
        assert!(
            line.contains(r#""options":["Sí","No"],"urgency":"high","state":"pending""#),
            "{line}"
        );
        assert_eq!(
            serde_json::from_str::<ServerMessage>(&line).unwrap(),
            ServerMessage::Event {
                event: ev,
                seq: None
            }
        );
    }

    #[test]
    fn worktree_requests_wire_format() {
        // Sin `dry_run`, simulacro: limpiar de verdad hay que pedirlo.
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"prune_worktrees"}}"#).unwrap();
        assert_eq!(
            m.req,
            Request::PruneWorktrees {
                dry_run: true,
                keep_days: None,
                failed_days: None
            }
        );
        assert!(m.req.is_slow());
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"prune_worktrees","dry_run":false,"failed_days":3}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::PruneWorktrees {
                dry_run: false,
                keep_days: None,
                failed_days: Some(3)
            }
        );
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":3,"req":{"type":"list_worktrees"}}"#).unwrap();
        assert_eq!(m.req, Request::ListWorktrees);
        let r = Reply::Worktrees {
            worktrees: vec![WorktreeInfo {
                path: "/datos/worktrees/x".into(),
                task_id: None,
                task_state: Some(TaskState::Failed),
                title: None,
                bot_id: None,
                branch: Some("bot/x".into()),
                size_bytes: 1,
                dirty: 0,
                unpushed: 2,
                last_activity_ms: 5,
                prune: PruneKind::Keep,
                prune_reason: "dentro de plazo".into(),
            }],
        };
        let line = serde_json::to_string(&r).unwrap();
        assert!(line.starts_with(r#"{"type":"worktrees","#), "{line}");
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), r);
    }

    #[test]
    fn system_requests_wire_format() {
        // «Liberar espacio» sin `dry_run` es un simulacro.
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":1,"req":{"type":"free_space"}}"#).unwrap();
        assert_eq!(
            m.req,
            Request::FreeSpace {
                dry_run: true,
                include_targets: false,
                paths: Vec::new()
            }
        );
        assert!(m.req.is_slow());
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"stop_processes","pids":[12,13],"leftovers":true}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::StopProcesses {
                pids: vec![12, 13],
                bot_id: None,
                leftovers: true
            }
        );
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":3,"req":{"type":"disk_status"}}"#).unwrap();
        assert_eq!(m.req, Request::DiskStatus { breakdown: false });
        let r = Reply::Processes {
            processes: vec![BotProcess {
                pid: 10,
                ppid: 1,
                pgid: 10,
                bot_id: None,
                kind: ProcessKind::Job,
                ref_id: Some("x".into()),
                command: "sleep 9".into(),
                cwd: None,
                started_at_ms: None,
                rss_bytes: None,
                active: false,
            }],
        };
        let line = serde_json::to_string(&r).unwrap();
        assert!(line.starts_with(r#"{"type":"processes","#), "{line}");
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), r);
        let d = Reply::Disk {
            disk: DiskStatus::default(),
        };
        let line = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), d);
    }

    #[test]
    fn session_handoff_wire_format() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"session_handoff","bot_id":"00000000-0000-0000-0000-000000000000","channel":"general"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::SessionHandoff {
                bot_id: Uuid::nil(),
                channel: Some("general".into()),
                minutes: None,
            }
        );
        assert!(m.req.is_slow());
        let r = Reply::SessionHandoff {
            handoff: SessionHandoff {
                bot_id: Uuid::nil(),
                channel_id: Uuid::nil(),
                engine: "claude".into(),
                session_id: "s1".into(),
                resumed: true,
                cwd: "/srv/proyecto".into(),
                argv: vec!["claude".into(), "--resume".into(), "s1".into()],
                tool_token: Some(ToolToken::new("valor-de-prueba")),
                started_at_ms: 1,
                expires_at_ms: 2,
            },
        };
        let line = serde_json::to_string(&r).unwrap();
        assert!(line.starts_with(r#"{"type":"session_handoff","#), "{line}");
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), r);
        // `Debug` nunca enseña el token.
        assert!(!format!("{r:?}").contains("valor-de-prueba"));
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":2,"req":{"type":"session_return","bot_id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::SessionReturn {
                bot_id: Uuid::nil(),
                channel: None
            }
        );
    }

    #[test]
    fn cancel_turn_wire_format() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"cancel_turn","bot_id":"00000000-0000-0000-0000-000000000000"}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::CancelTurn {
                bot_id: Some(Uuid::nil()),
                turn_id: None
            }
        );
        assert!(m.req.is_slow());
        let ev = Event::TurnCancelled {
            engine: None,
            model: None,
            message_id: Uuid::nil(),
            channel_id: Uuid::nil(),
            bot_id: Uuid::nil(),
            text: String::new(),
            task_id: None,
        };
        assert_eq!(ev.kind(), "turn_cancelled");
        let line = to_line(&ServerMessage::Event {
            event: ev.clone(),
            seq: None,
        });
        assert!(line.contains(r#""type":"turn_cancelled""#), "{line}");
        assert!(!line.contains(r#""text""#), "{line}");
        assert_eq!(
            serde_json::from_str::<ServerMessage>(&line).unwrap(),
            ServerMessage::Event {
                event: ev,
                seq: None
            }
        );
        let reply = to_line(&ServerMessage::Reply {
            id: 1,
            reply: Reply::TurnsCancelled { turn_ids: vec![] },
        });
        assert!(
            reply.contains(r#""type":"turns_cancelled","turn_ids":[]"#),
            "{reply}"
        );
    }

    #[test]
    fn timeline_wire_format_is_additive() {
        let m: ClientMessage = serde_json::from_str(
            r#"{"id":1,"req":{"type":"bot_timeline","bot_id":"00000000-0000-0000-0000-000000000000","limit":20}}"#,
        )
        .unwrap();
        assert_eq!(
            m.req,
            Request::BotTimeline {
                bot_id: Uuid::nil(),
                limit: Some(20),
                before: None
            }
        );
        let line = to_line(&ClientMessage {
            id: 2,
            req: Request::TaskTimeline {
                task_id: Uuid::nil(),
                limit: None,
                before: Some(9),
            },
        });
        assert!(
            line.contains(r#""type":"task_timeline","task_id":"#),
            "{line}"
        );
        assert!(line.contains(r#""before":9"#), "{line}");
        let r = serde_json::to_string(&Reply::Timeline {
            entries: vec![],
            next_before: None,
        })
        .unwrap();
        assert_eq!(r, r#"{"type":"timeline","entries":[]}"#);

        // Eventos de antes, sin `task_id`, se siguen leyendo; y sin tarea no se escribe.
        let old = r#"{"type":"tool_activity","message_id":"00000000-0000-0000-0000-000000000000","bot_id":"00000000-0000-0000-0000-000000000000","tool":"Bash"}"#;
        let ev: Event = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&ev).unwrap(), old);
        assert!(ev.is_logged());
        let live = Event::TimelineEntry {
            entry: TimelineEntry {
                id: 1,
                ts_ms: 1,
                bot_id: None,
                task_id: Some(Uuid::nil()),
                turn_id: None,
                rev: 0,
                item: TimelineItem::Error {
                    message: "x".into(),
                },
            },
        };
        assert!(!live.is_logged());
        assert_eq!(live.kind(), "timeline_entry");
        let line = to_line(&ServerMessage::Event {
            event: live.clone(),
            seq: None,
        });
        assert!(
            line.contains(r#""type":"timeline_entry","entry":{"id":1"#),
            "{line}"
        );
        assert!(line.contains(r#""kind":"error","message":"x""#), "{line}");
    }

    #[test]
    fn channel_ref() {
        assert_eq!(normalize_channel_ref(" #general "), "general");
        assert_eq!(normalize_channel_ref("general"), "general");
    }

    #[test]
    fn subscribe_and_events_after_wire_format() {
        // Sin `after_seq` la línea es la de siempre: daemons anteriores la entienden.
        let plain = to_line(&ClientMessage {
            id: 1,
            req: Request::Subscribe { after_seq: None },
        });
        assert_eq!(plain, "{\"id\":1,\"req\":{\"type\":\"subscribe\"}}\n");
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":2,"req":{"type":"subscribe","after_seq":7}}"#).unwrap();
        assert_eq!(m.req, Request::Subscribe { after_seq: Some(7) });
        let m: ClientMessage =
            serde_json::from_str(r#"{"id":3,"req":{"type":"events_after","seq":3}}"#).unwrap();
        assert_eq!(
            m.req,
            Request::EventsAfter {
                seq: 3,
                limit: None
            }
        );

        // Respuesta de un daemon anterior (sin `last_seq`) y de uno nuevo.
        let old: Reply = serde_json::from_str(r#"{"type":"subscribed"}"#).unwrap();
        assert_eq!(
            old,
            Reply::Subscribed {
                last_seq: None,
                resync_required: false
            }
        );
        let new = Reply::Subscribed {
            last_seq: Some(9),
            resync_required: false,
        };
        assert_eq!(
            serde_json::to_string(&new).unwrap(),
            r#"{"type":"subscribed","last_seq":9}"#
        );

        // Un cliente anterior lee eventos con `seq` sin problema (campo desconocido).
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OldServerMessage {
            Event { event: Event },
        }
        let line = to_line(&ServerMessage::Event {
            event: Event::BotDeleted {
                bot_id: Uuid::nil(),
            },
            seq: Some(5),
        });
        let OldServerMessage::Event { event } = serde_json::from_str(&line).unwrap();
        assert_eq!(event.kind(), "bot_deleted");

        // Y un daemon anterior (variante unitaria) acepta `subscribe` con `after_seq`.
        #[derive(Deserialize, Debug)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum OldRequest {
            Subscribe,
        }
        let old: OldRequest =
            serde_json::from_str(r#"{"type":"subscribe","after_seq":7}"#).unwrap();
        assert!(matches!(old, OldRequest::Subscribe));
    }

    #[test]
    fn attachments_are_additive() {
        // Un mensaje sin adjuntos se serializa como antes y uno antiguo se lee sin ellos.
        let old = r#"{"id":"0190a000-0000-7000-8000-000000000003","channel_id":"0190a000-0000-7000-8000-000000000001","author":{"kind":"human"},"text":"hola","created_at_ms":1}"#;
        let m: Message = serde_json::from_str(old).unwrap();
        assert!(m.attachments.is_empty());
        assert_eq!(serde_json::to_string(&m).unwrap(), old);

        let att = Attachment {
            id: Uuid::nil(),
            name: "captura.png".into(),
            mime: "image/png".into(),
            size: 3,
            sha256: None,
            kind: AttachmentKind::Image,
        };
        let v = serde_json::to_value(&att).unwrap();
        assert_eq!(v["kind"], "image");
        assert!(v.get("sha256").is_none());

        let send: Request = serde_json::from_str(&format!(
            r#"{{"type":"send_message","channel":"general","attachments":["{}"]}}"#,
            Uuid::nil()
        ))
        .unwrap();
        assert_eq!(
            send,
            Request::SendMessage {
                in_reply_to: None,
                client_id: None,
                channel: "general".into(),
                text: String::new(),
                attachments: vec![Uuid::nil()],
                mode: Default::default(),
                effort: None,
            }
        );
    }

    #[test]
    fn upload_wire_format() {
        let first: Request = serde_json::from_str(
            r#"{"type":"upload_attachment","name":"a.png","size":3,"data":"AAAA"}"#,
        )
        .unwrap();
        assert_eq!(
            first,
            Request::UploadAttachment {
                upload_id: None,
                name: "a.png".into(),
                mime: None,
                size: 3,
                offset: 0,
                data: "AAAA".into(),
                last: false,
            }
        );
        let code = serde_json::to_value(ErrorCode::MessageTooLarge).unwrap();
        assert_eq!(code, "message_too_large");
        let code = serde_json::to_value(ErrorCode::AttachmentTooLarge).unwrap();
        assert_eq!(code, "attachment_too_large");
    }

    #[test]
    fn minutes_import_wire_format_is_additive_and_keeps_citations() {
        let request: Request = serde_json::from_str(
            r#"{"type":"import_minutes","source":"acta-ficticia.txt","version":"v1","source_text":"ACUERDO: Enviar resumen","entries":[{"status":"accepted","text":"Enviar resumen","line_start":1,"line_end":1,"excerpt":"ACUERDO: Enviar resumen"}]}"#,
        )
        .unwrap();
        assert_eq!(
            request,
            Request::ImportMinutes {
                source: "acta-ficticia.txt".into(),
                version: "v1".into(),
                source_text: "ACUERDO: Enviar resumen".into(),
                partial_transcript: false,
                entries: vec![MinutesEntryInput {
                    status: MinutesEntryStatus::Accepted,
                    text: "Enviar resumen".into(),
                    owner: None,
                    due_date: None,
                    line_start: 1,
                    line_end: 1,
                    excerpt: "ACUERDO: Enviar resumen".into(),
                }],
            }
        );
        assert_eq!(
            serde_json::to_value(request).unwrap()["type"],
            "import_minutes"
        );
        let confirm = Request::ConfirmMinutesImport {
            proposal_id: Uuid::nil(),
        };
        assert_eq!(
            serde_json::to_value(confirm).unwrap(),
            serde_json::json!({"type":"confirm_minutes_import","proposal_id":Uuid::nil()})
        );
    }
}
