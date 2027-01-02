// Tipos del protocolo de omabotd (espejo de crates/omabot-proto) tal como llegan por Tauri.

export type BotState =
  | 'idle'
  | 'listening'
  | 'thinking'
  | 'working'
  | 'waiting_approval'
  | 'blocked'
  | 'error'
  | 'celebrating'
  | 'sleeping'
  | 'patrolling';

/** Capacidad de herramienta: coordinar al resto del equipo. */
export const CAP_COORDINATION = 'coordination';
/** Capacidad de herramienta: adjuntar a las respuestas ficheros del directorio de trabajo. */
export const CAP_ATTACH_FILE = 'attach_file';
/** Publica páginas Markdown en sus canales y actualiza las que ha creado (#213). */
export const CAP_PAGE_PUBLISH = 'page_publish';
/** Capacidad de herramienta: programar la tarea asignada (commit, push y PR en su worktree). */
export const CAP_DEV = 'dev';
/** Asignar desde la app tareas pendientes sin bot (capacidad opcional del protocolo). */
export const CAP_ASSIGN_UNASSIGNED_TASK = 'assign_unassigned_task';
/** Capacidad de herramienta: apuntar, listar y olvidar en su propia memoria (MEMORY.md) y
 * proponer cambios al perfil de la persona (USER.md), que ella aprueba. */
export const CAP_MEMORY = 'memory';
/** Capacidad de herramienta: cerrar con un informe (`task_report`) las tareas que le encarga el
 * Coordinador y preguntarle (`ask_coordinator`). `dev` ya la incluye. */
export const CAP_WORKER = 'worker';
/** Capacidad de herramienta: revisar el PR de una tarea de otro agente (`pr_diff`) y publicar la
 * revisión con su complemento de forja (`pr_review`: comentar o pedir cambios, nunca aprobar). */
export const CAP_REVIEW = 'review';
/** Capacidad de herramienta (#190): leer el cuerpo de sus skills activas (`skill_read`) y
 * proponer skills nuevas (`skill_propose`), que solo se guardan si las aceptas. */
export const CAP_SKILLS = 'skills';
/** Pedir secretos con una tarjeta que los guarda en el llavero (`secret_request`, #340). */
export const CAP_SECRETS = 'secrets';
export const CAP_VAULT = 'vault';
/** Leer bloques de la bóveda local configurada (`notes_read`). */
export const CAP_LOCAL_NOTES = 'local_notes';
/** Publicar la lista completa de la bandeja de trabajo propia. */
export const CAP_WORK_INBOX = 'work_inbox_v1';
/** Proponer agentes nuevos (`design_propose`): solo los crea la persona. */
export const CAP_BOT_DESIGN = 'bot_design';

export interface VaultCommand {
  program: string;
  args: string[];
}

export interface VaultEntry {
  site: string;
  command: VaultCommand;
  grants: string[];
}
/** Escribir por su cuenta en los canales donde está (`channel_post`). */
export const CAP_CHANNEL_POST = 'channel_post';
/** Lanzar órdenes largas en segundo plano y despertar al acabar (`command_background`, #353). */
export const CAP_BACKGROUND = 'background';
export const CAP_WEB = 'web';
export const CAP_BROWSER = 'browser';
/** Capacidad que da acceso a un complemento. */
export const pluginCap = (pluginId: string) => `plugin:${pluginId}`;

/** Ficheros de identidad de un bot (en `<datos>/bots/<id>/`) y el común de la persona. */
export const BOT_FILE_SOUL = 'SOUL.md';
export const BOT_FILE_AGENTS = 'AGENTS.md';
export const BOT_FILE_MEMORY = 'MEMORY.md';
export const USER_FILE = 'USER.md';

/** Un fichero de identidad tal como está en disco (`IdentityFile` del protocolo). */
export interface IdentityFile {
  name: string;
  content: string;
  exists: boolean;
  max_bytes: number;
  /** Ruta absoluta en la máquina del daemon. */
  path: string;
}

/** Quién apuntó una entrada de memoria: el propio bot o la persona desde la app. */
export type MemoryOrigin = 'bot' | 'person';

/** Una entrada de MEMORY.md (`MemoryEntry` del protocolo). */
export interface MemoryEntry {
  /** Corto y derivado del contenido: si la entrada cambia, cambia. */
  id: string;
  /** `AAAA-MM-DD` (UTC). Falta en lo escrito a mano sin formato. */
  date?: string;
  origin?: MemoryOrigin;
  text: string;
  /** Fijada por la persona: el ordenado no la toca (#374). */
  pinned?: boolean;
  /** Caduca al acabar este día (`AAAA-MM-DD`); al siguiente pasa al archivo. */
  until?: string;
  /** El ordenado no puede borrarla ni reescribirla (de la persona, fijada o una decisión suya). */
  protected?: boolean;
}

/** Ordenado periódico de la memoria de un bot (#374). */
export interface MemoryTidyConfig {
  enabled: boolean;
  every_days: number;
  /** `motor` o `motor:modelo` para ordenar; sin él, el del bot. */
  engine?: string;
}

export type MemoryTidyOutcome = 'unchanged' | 'clean' | 'proposed' | 'running' | 'failed' | 'unsupported' | 'skipped';

export const MEMORY_TIDY_OUTCOME_LABELS: Record<MemoryTidyOutcome, string> = {
  unchanged: 'sin cambios desde la anterior',
  clean: 'nada que ordenar',
  proposed: 'propuesta para revisar',
  running: 'en marcha',
  failed: 'falló',
  unsupported: 'su motor no admite un turno sin herramientas',
  skipped: 'no se lanzó',
};

export interface MemorySnapshotInfo {
  id: string;
  created_at_ms: number;
  /** `ordenado` o `caducadas`. */
  reason: string;
  entries: number;
}

export interface MemoryTidyInfo {
  bot_id: string;
  config: MemoryTidyConfig;
  custom: boolean;
  last_run_ms?: number;
  last_outcome?: MemoryTidyOutcome;
  last_note?: string;
  next_run_ms?: number;
  pending?: string;
  snapshots: MemorySnapshotInfo[];
}

export type MemoryChangeKind = 'merge' | 'archive' | 'until' | 'contradiction';

export const MEMORY_CHANGE_LABELS: Record<MemoryChangeKind, string> = {
  merge: 'Fusionar',
  archive: 'Al archivo',
  until: 'Caduca',
  contradiction: 'Se contradicen',
};

/** Un cambio de la propuesta de ordenado, con el antes y el después (el diff). */
export interface MemoryChange {
  kind: MemoryChangeKind;
  ids: string[];
  before: string[];
  after?: string;
  value?: string;
  note?: string;
}

/** Propuesta de ordenado de la memoria (`Suggestion.memory`). */
export interface MemoryTidyDraft {
  base_hash: string;
  changes: MemoryChange[];
  summary: string;
  dropped?: string[];
  engine: string;
  entries_before: number;
  entries_after: number;
}

/** La memoria de un bot (`BotMemory`): entradas de la más antigua a la más reciente. */
export interface BotMemory {
  bot_id: string;
  entries: MemoryEntry[];
  bytes: number;
  max_bytes: number;
  /** Cuántas de las últimas entradas entran en su prompt. */
  in_prompt: number;
  prompt_limit_chars: number;
  path: string;
}

/** Caracteres que admite una entrada (`MAX_MEMORY_ENTRY_CHARS`). */
export const MAX_MEMORY_ENTRY_CHARS = 1000;

/** Estado de una propuesta de un bot para USER.md. */
export type ProfileProposalState = 'pending' | 'accepted' | 'rejected';

/** Propuesta de un bot para añadir algo al perfil de la persona (`ProfileProposal`). */
export interface ProfileProposal {
  id: string;
  bot_id: string;
  /** Lo que propone añadir a USER.md (ya redactado). */
  text: string;
  /** Por qué lo propone. */
  reason: string;
  state: ProfileProposalState;
  /** Lo que se añadió de verdad al aceptarla (editado o no). */
  accepted_text?: string;
  created_at_ms: number;
  decided_at_ms?: number;
}

/**
 * Motores de respaldo de un bot (#40): si su motor llega al límite de uso o falla la cuenta,
 * el turno sigue una vez en el siguiente que sirva (`motor` o `motor:modelo`), en sesión nueva.
 */
export interface FallbackConfig {
  engines: string[];
  /** Ante un límite de uso, esperar al reinicio en vez de cambiar. */
  wait_for_reset: boolean;
  quota_only?: boolean;
}

/**
 * Modo del escáner de inyección de un bot (#71): `warn` cerca lo sospechoso como dato con un
 * aviso; `block` no le pasa lo que tiene confianza alta.
 */
export type InjectionMode = 'warn' | 'block';

/** Rondas de un bot (#219): cada cuánto mira, en qué horas y en qué zona. */
export interface RoundConfig {
  enabled: boolean;
  interval_min: number;
  /** `HH:MM`, en la zona de la ronda. */
  active_from: string;
  active_to: string;
  /** Zona IANA; sin ella, la del sistema. */
  tz?: string;
}

export type RoundOutcome = 'quiet' | 'silent' | 'posted' | 'running' | 'busy' | 'failed' | 'unsupported';

/** Rondas de un bot y cómo fue la última (`RoundInfo`). */
export interface RoundInfo {
  bot_id: string;
  config: RoundConfig;
  /** La persona la ha cambiado (si no, la de fábrica). */
  custom: boolean;
  /** RONDA.md: qué vigilar además de las señales de omaBOT. */
  watch: string;
  watch_path: string;
  /** Versión de `watch` (#412): se devuelve en `set_round` para no pisar un cambio de fuera. */
  watch_version?: string;
  last_check_ms?: number;
  last_run_ms?: number;
  last_outcome?: RoundOutcome;
  last_note?: string;
}

/** Intervalo mínimo y máximo de las rondas, en minutos. */
export const MIN_ROUND_INTERVAL_MIN = 15;
export const MAX_ROUND_INTERVAL_MIN = 1440;

export const ROUND_OUTCOME_LABELS: Record<RoundOutcome, string> = {
  quiet: 'nada nuevo, sin turno',
  silent: 'miró y no dijo nada',
  posted: 'dejó un mensaje',
  running: 'de ronda ahora',
  busy: 'estaba ocupado',
  failed: 'falló',
  unsupported: 'su motor no admite rondas',
};

export type SuggestionKind = 'task' | 'nudge' | 'follow_up' | 'skill' | 'memory';
export type SuggestionState = 'pending' | 'accepted' | 'rejected' | 'expired';

/** Tarjeta que propone un bot (`suggestion_propose`): nada pasa hasta aceptarla. */
export interface Suggestion {
  id: string;
  bot_id: string;
  kind: SuggestionKind;
  title: string;
  detail: string;
  target_bot_id?: string;
  task_id?: string;
  state: SuggestionState;
  from_round?: boolean;
  created_at_ms: number;
  decided_at_ms?: number;
  /** Qué hizo omaBOT al aceptarla. */
  result?: string;
  /** La skill que propone (solo `kind = 'skill'`). */
  skill?: SkillDraft;
  /** El ordenado de la memoria que propone omaBOT (solo `kind = 'memory'`, #374). */
  memory?: MemoryTidyDraft;
}

/** Skill de la biblioteca (#190): `SKILL.md` con nombre, descripción y procedimiento. */
export interface SkillInfo {
  name: string;
  description: string;
  /** `library`: la de omaBOT (`<datos>/skills`); `external`: otra carpeta, solo lectura. */
  source: 'library' | 'external';
  path: string;
  /** Ficheros de apoyo (rutas relativas). */
  files?: string[];
  bytes: number;
  license?: string;
  /** Activa en el bot por el que se preguntó. */
  active?: boolean;
}

export interface SkillDetail extends SkillInfo {
  /** Cuerpo de SKILL.md (sin el frontmatter). */
  body: string;
  /** Fichero de apoyo que se pidió leer, servido como texto. */
  file?: string;
  file_content?: string;
}

export type SkillLesson =
  | { kind: 'task'; task_id: string }
  | { kind: 'conversation'; message_id: string };

/** Skill pendiente de revisión (`skill_propose` o «Enséñale»). */
export interface SkillDraft {
  name: string;
  description: string;
  body: string;
  /** Sustituye a una que ya existe con ese nombre. */
  replaces?: boolean;
  previous?: { description: string; body: string; sha256: string };
}

/** Largo máximo de la descripción de una skill (como en Agent Skills). */
export const MAX_SKILL_DESCRIPTION_CHARS = 1024;

export const SUGGESTION_KIND_LABELS: Record<SuggestionKind, string> = {
  task: 'Tarea',
  nudge: 'Empujón',
  follow_up: 'Seguimiento',
  skill: 'Skill',
  memory: 'Ordenar la memoria',
};

/** Caracteres que admite el texto de una propuesta (`MAX_PROFILE_PROPOSAL_CHARS`). */
export const MAX_PROFILE_PROPOSAL_CHARS = 1000;

/** Campo de la configuración versionada de un bot (#201). */
export type ConfigField =
  | 'soul'
  | 'instructions'
  | 'engine'
  | 'model'
  | 'capabilities'
  | 'permissions'
  | 'effort'
  | 'personal_config';

export const CONFIG_FIELD_LABELS: Record<ConfigField, string> = {
  soul: 'Alma (SOUL.md)',
  instructions: 'Instrucciones (AGENTS.md)',
  engine: 'Motor',
  model: 'Modelo',
  capabilities: 'Capacidades',
  permissions: 'Permisos',
  effort: 'Esfuerzo de razonamiento',
  personal_config: 'Configuración personal de la CLI',
};

/** Niveles de esfuerzo de razonamiento (#370). Cada motor los adapta a los suyos; uno que no
 * lo admite lo ignora con un aviso en el turno. */
export const EFFORT_LEVELS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;
export type Effort = (typeof EFFORT_LEVELS)[number];

export const EFFORT_LABELS: Record<Effort, string> = {
  low: 'Bajo',
  medium: 'Medio',
  high: 'Alto',
  xhigh: 'Muy alto',
  max: 'Máximo',
};

/** Línea de un diff: igual, añadida, quitada o resumen de líneas iguales omitidas. */
export interface DiffLine {
  op: 'same' | 'add' | 'remove' | 'skip';
  text: string;
}

/** Cambio en un campo de la configuración, con su diff (`ConfigChange`). */
export interface ConfigChange {
  field: ConfigField;
  diff: DiffLine[];
  added?: string[];
  removed?: string[];
  /** Añade o quita `dev` o `coordination`, o afloja los permisos. */
  sensitive?: boolean;
}

export type BotProposalState = 'pending' | 'accepted' | 'rejected';

/** Propuesta de un bot (`bot_update`) para cambiar la configuración de otro (`BotProposal`). */
export interface BotProposal {
  id: string;
  /** Bot al que se le cambiaría la configuración. */
  bot_id: string;
  /** Bot que lo propone. */
  proposed_by: string;
  reason: string;
  state: BotProposalState;
  base_version?: number;
  applied_version?: number;
  created_at_ms: number;
  decided_at_ms?: number;
  changes: ConfigChange[];
}

/** `approval`: regla creada al responder «Siempre» a una petición de permiso (#69). */
export type BotVersionSource = 'initial' | 'manual' | 'proposal' | 'revert' | 'approval';

/** Una versión de la configuración de un bot, con el diff respecto a la anterior. */
export interface BotVersion {
  bot_id: string;
  version: number;
  source: BotVersionSource;
  proposal_id?: string;
  reverted_to?: number;
  created_at_ms: number;
  changes?: ConfigChange[];
}

/** Bytes UTF-8 de un texto (los límites de los ficheros van en bytes). */
export const byteLength = (text: string) => new TextEncoder().encode(text).length;

export interface Bot {
  id: string;
  name: string;
  /** Plantilla de la que salió (informativa). */
  template?: string;
  /** Interlocutor principal: atiende #general. Solo uno a la vez. */
  is_front?: boolean;
  engine: string;
  mascot_seed: number;
  created_at_ms: number;
  model?: string;
  /** Alma: copia de su SOUL.md (la fuente de verdad es el fichero). */
  soul?: string;
  /** Instrucciones: copia de su AGENTS.md. */
  instructions?: string;
  workdir?: string;
  /** Mascota elegida por la persona; si falta, se deriva de `mascot_seed`. */
  mascot?: MascotLook | null;
  /** Permisos: `coordination`, `dev`, `attach_file`, `memory` y `plugin:<id>`. */
  capabilities?: string[];
  /** Canal directo con el bot (el de Coordi sembrado es #general mientras sea el principal). */
  channel_id?: string;
  /** Esfuerzo de razonamiento por defecto (#370); sin valor, el del motor. */
  effort?: string;
  /** Su CLI carga la configuración personal de la persona (#372); si no, una aislada. */
  personal_config?: boolean;
}

/** Lo editable de un bot (create_bot / update_bot). */
export interface BotSpec {
  name: string;
  template?: string;
  is_front: boolean;
  engine?: string;
  model?: string;
  /** SOUL.md. Al editar, sin valor se deja como está y `''` lo vacía. */
  soul?: string;
  /** AGENTS.md, con las mismas reglas que `soul`. */
  instructions?: string;
  workdir?: string;
  /** Al editar, la sustituye y sin valor la quita, salvo con `keep_mascot`. */
  mascot?: MascotLook;
  /** Solo al editar (#544): no tocar la guardada. Un omabotd anterior lo ignora. */
  keep_mascot?: boolean;
  capabilities: string[];
  /** Esfuerzo (#370). Al editar, sin valor se deja como está y `''` vuelve al del motor. */
  effort?: string;
  /** Configuración personal de la CLI (#372). Al editar, sin valor se deja como está. */
  personal_config?: boolean;
  /** Solo al crear. Omite el saludo y el formulario automáticos. */
  skip_welcome?: boolean;
}

/** Aspecto de la mascota (#544); ver `MascotLook` en omabot-proto. */
export interface MascotLook {
  /** Del daemon llega el equivalente de #117, para clientes antiguos; manda `shape`. */
  kind: string;
  /** Como `kind`: manda `style`. */
  material: string;
  /** Forma (una de las 16). */
  shape?: string;
  /** Estilo: trazo, solido o mixto. */
  style?: string;
  color: string;
  /** Lo que lleva puesto; `none` es el rasgo de su forma. */
  accessory?: string;
  eyes?: string;
  gaze?: string;
}

export interface Channel {
  id: string;
  name: string;
  created_at_ms: number;
  /** Canal directo con este bot. */
  bot_id?: string;
  /** Para qué es (una línea). */
  description?: string;
  /** Carpeta de trabajo de los turnos del canal. */
  workdir?: string;
  /** Bots del canal, en orden. Vacío: todo el equipo. */
  members?: string[];
  archived?: boolean;
  /** Cómo responden los bots; sin valor, `single`. */
  reply_mode?: ReplyMode;
  /** Respuestas encadenadas entre bots por mensaje de la persona; sin valor, DEFAULT_MAX_BOT_REPLIES. */
  max_bot_replies?: number;
}

export interface ChannelPageSummary {
  id: string;
  title: string;
  version: number;
}

export interface ChannelPage extends ChannelPageSummary {
  markdown: string;
}

/** Modo de respuesta de un canal del equipo (ver «Chats de grupo» en docs/nucleo.md). */
export type ReplyMode = 'single' | 'mentioned' | 'all' | 'coordinator' | 'auto';

/** Límite por defecto y máximo de respuestas encadenadas entre bots (los del daemon). */
export const DEFAULT_MAX_BOT_REPLIES = 4;
export const MAX_BOT_REPLIES = 20;

/** Los modos en el orden del selector, con su nombre y qué hacen (`{coord}`: el coordinador). */
export const REPLY_MODES: { id: ReplyMode; name: string; blurb: string }[] = [
  { id: 'single', name: 'Uno responde', blurb: 'El que menciones con @nombre o, si no, {coord}. Como hasta ahora.' },
  {
    id: 'coordinator',
    name: '{coord} decide',
    blurb: '{coord} recibe tus mensajes y responde o se los pasa a quien mejor encaje.',
  },
  { id: 'mentioned', name: 'Solo menciones', blurb: 'Responden todos los que menciones; sin mención, {coord}.' },
  { id: 'all', name: 'Todos', blurb: 'Responden todos los miembros, por turnos y leyendo lo que dicen los demás.' },
  {
    id: 'auto',
    name: 'Automático',
    blurb: 'Un clasificador local elige quién responde; si duda o tarda, {coord}.',
  },
];

/** Un modo de grupo: varias respuestas y traspasos entre bots. */
export const isGroupMode = (mode: ReplyMode | undefined) => !!mode && mode !== 'single';

/** Instrucciones compartidas de un canal (`<datos>/channels/<id>/CHANNEL.md`). */
export const CHANNEL_FILE = 'CHANNEL.md';

/** Lo que se elige al crear un canal (`create_channel`). */
export interface ChannelSpec {
  name: string;
  description?: string;
  members: string[];
  instructions?: string;
  workdir?: string;
  reply_mode?: ReplyMode;
  max_bot_replies?: number;
}

/** Plantilla de bot del catálogo de omabotd (`list_templates`, de `prompts/templates/`). */
export interface BotTemplate {
  id: string;
  name: string;
  /** Nombre corto para listas estrechas. */
  short?: string;
  group: string;
  blurb: string;
  soul: string;
  instructions: string;
  capabilities: string[];
  mascot: MascotLook;
}

export interface TemplateGroup {
  id: string;
  name: string;
}

/** Reglas de revisión listas para el bot revisor (#412), de `prompts/review-rules/`. */
export interface ReviewRuleSet {
  id: string;
  name: string;
  blurb: string;
  version: number;
  text: string;
}

export type EngineStatus =
  | { state: 'ready' }
  | { state: 'not_installed' }
  | { state: 'needs_login' }
  | { state: 'broken'; detail: string }
  | { state: 'needs_api_key' }
  | { state: 'unchecked' };

export interface ModelEntry {
  id: string;
  display_name: string;
}

export interface EngineEntry {
  id: string;
  display_name: string;
  kind: 'cli' | 'api';
  available: boolean;
  status: EngineStatus;
  /** Ready y needs_login describen la sesión personal de la CLI base, no la de un bot. */
  personal_session_only?: boolean;
  /** Tarda en contestar y omabotd lo sigue comprobando: `status` aún puede cambiar. */
  checking?: boolean;
  version?: string;
  models: ModelEntry[];
  detail?: string;
  next_step?: string;
  base_url?: string;
  default_base_url?: string;
  /** Comando sugerido para instalar o actualizar la CLI (#230). omaBOT no lo ejecuta. */
  install?: EngineInstallHint;
  has_api_key: boolean;
  needs_api_key: boolean;
}

/** Cómo instalar o actualizar la CLI de un motor (#230). Solo una sugerencia para copiar. */
export interface EngineInstallHint {
  action: 'install' | 'update';
  method: 'omarchy' | 'npm' | 'pacman' | 'official';
  command: string;
  note?: string;
}

export interface ConnectionTest {
  ok: boolean;
  detail: string;
  identity?: string;
  models?: ModelEntry[];
}

export type PluginKind = 'github' | 'gitea';

export interface PluginConfig {
  base_url?: string;
  default_repo?: string;
  /** Cuenta del token; se usa para asignar issues si el token no puede leer el usuario. */
  login?: string;
}

export interface Plugin {
  id: string;
  kind: PluginKind;
  display_name: string;
  enabled: boolean;
  config: PluginConfig;
  /** Nombres de los secretos guardados (`token`), nunca sus valores. */
  secrets: string[];
  identity?: string;
  created_at_ms: number;
}

/** `system`: aviso automático del daemon (p. ej. un PR fusionado), ni la persona ni un bot. */
export type Author = { kind: 'human' } | { kind: 'bot'; bot_id: string } | { kind: 'system' };

export type AttachmentKind = 'image' | 'file';

/** Ficha de un fichero adjunto (el contenido se pide a omabotd con `get_attachment`). */
export interface Attachment {
  id: string;
  name: string;
  mime: string;
  size: number;
  sha256?: string;
  kind: AttachmentKind;
}

export interface Message {
  id: string;
  client_id?: string;
  channel_id: string;
  author: Author;
  recipient_bot_id?: string;
  text: string;
  engine?: string;
  model?: string;
  notice_for?: string;
  in_reply_to?: string;
  created_at_ms: number;
  attachments?: Attachment[];
}

export interface BotStateEntry {
  bot_id: string;
  state: BotState;
}

export interface Status {
  type: 'status';
  daemon_version: string;
  protocol_version: number;
  uptime_ms: number;
  bots: number;
  channels: number;
  default_engine: string;
  onboarding_bot_id?: string;
  /** «Parar todo» dejó las rutinas y las rondas en pausa desde entonces (#358). */
  scheduler_paused_since_ms?: number;
  /** Inhibidor de suspensión (#386); falta en un omabotd anterior. */
  keep_awake?: KeepAwakeStatus;
  check_settings?: CheckSettings;
}

export interface CheckSettingsValues {
  check_where?: 'local' | 'ci';
  parallel: number;
  jobs: number;
  low_priority: boolean;
  min_mem_mb: number;
  pressure: boolean;
  memory_avg10: number;
  cpu_avg10: number;
}

export interface CheckSettings extends CheckSettingsValues {
  ci_available?: boolean;
  running_parallel: number;
  linux: boolean;
  environment: (keyof CheckSettingsValues)[];
  limits: Pick<CheckSettingsValues, 'parallel' | 'jobs' | 'min_mem_mb'>;
}

/** Trabajo que mantiene despierto el equipo (#412). */
export type AwakeKind = 'turn' | 'check' | 'routine' | 'routine_soon' | 'terminal';

export interface AwakeHolder {
  kind: AwakeKind;
  bot_id?: string;
  /** El nombre de la rutina… */
  detail?: string;
}

/** Estado del inhibidor de suspensión (`status.keep_awake`, `keep_awake_changed`). */
export interface KeepAwakeStatus {
  mode: 'auto' | 'sleep' | 'off';
  holding: boolean;
  work?: Record<string, number>;
  release_in_ms?: number;
  problem?: string;
  held_ms?: number;
  holders?: AwakeHolder[];
}

export interface Accepted {
  message_id: string;
  channel_id: string;
  bot_id: string;
  reply_id: string;
  /** En un chat de grupo, quiénes responden directamente, en orden (vacío si solo uno). */
  responders?: { bot_id: string; reply_id: string }[];
  /** Bot ocupado (#357): turno propio, en cola, metido en el turno en curso o parado (era
   * una frase de parar: no hay mensaje). */
  delivery: Delivery | 'stopped';
  /** Explicación, p. ej. por qué un «meter ahora» acabó en la cola. */
  note?: string;
}

/** Qué hacer si el bot está ocupado: encolar, meter en el turno en curso o interrumpir. */
export type SendMode = 'queue' | 'steer' | 'interrupt';
export type Delivery = 'started' | 'queued' | 'steered';
export type QueueOrigin = 'human' | 'bot' | 'api' | 'system';

/** Lo que espera turno en un bot, en orden (#357). */
export interface QueuedMessage {
  /** Id del elemento y de la respuesta que llevará. */
  id: string;
  bot_id: string;
  channel_id: string;
  origin: QueueOrigin;
  text: string;
  attachments?: Attachment[];
  created_at_ms: number;
  /** Pidió interrumpir: va el primero. */
  urgent?: boolean;
  /** Mensaje de la persona: se puede editar. */
  editable?: boolean;
  /** Mensaje al que responde (#382). */
  in_reply_to?: string;
}

/** Reacción de la persona a un mensaje o a la tarjeta de una pregunta (#379). */
export interface Reaction {
  target_id: string;
  target: 'message' | 'question';
  channel_id: string;
  emoji: string;
  created_at_ms: number;
}

/** Chat pospuesto (vuelve a su hora o si un bot te necesita) o archivado (#381). */
export interface ChannelSnooze {
  channel_id: string;
  kind: 'snoozed' | 'archived';
  until_ms?: number;
  since_ms: number;
}

export type TaskState =
  | 'pending'
  | 'assigned'
  | 'in_progress'
  | 'pr_open'
  | 'in_review'
  | 'changes_requested'
  | 'awaiting_merge'
  | 'stopped'
  | 'merged'
  | 'cancelled'
  | 'failed';

/** Tarea del tablero del equipo (vista «Tareas»). */
export interface GoalSpec {
  objective: string;
  criteria: string;
  max_iterations: number;
  timeout_s: number;
  max_cost_micros: number;
}

export type GoalState =
  | 'running' | 'done' | 'stopped' | 'iteration_limit' | 'time_limit'
  | 'cost_limit' | 'blocked' | 'interrupted';

export interface TaskGoal {
  spec: GoalSpec;
  bot_id: string;
  state: GoalState;
  iteration: number;
  started_at_ms: number;
  cost_micros: number;
  verdict: boolean | null;
  verdict_reason: string | null;
  reason: string;
}

export interface Task {
  id: string;
  title: string;
  description?: string;
  state: TaskState;
  repo?: string;
  issue_number?: number;
  assigned_bot_id?: string;
  worktree_path?: string;
  branch?: string;
  pr_number?: number;
  head_sha?: string;
  created_by_bot_id?: string;
  created_at_ms: number;
  updated_at_ms: number;
  /** El control local espera hueco o recursos (#456). */
  waiting_for_check?: boolean;
  /** Última nota de progreso (`task_note`, #363): no despierta a nadie. */
  note?: TaskNote;
}

export interface TaskNote {
  text: string;
  /** Bot que la dejó; sin él, la persona. */
  bot_id?: string;
  at_ms: number;
}

/** Paso del plan de un turno (#363), como el `TodoWrite` de Claude Code. */
export interface PlanStep {
  text: string;
  status: 'pending' | 'in_progress' | 'completed';
}

export type Urgency = 'low' | 'normal' | 'high';

/** Pregunta de un bot a la persona (`ask_human`). */
export interface Question {
  id: string;
  bot_id: string;
  /** Canal donde mostrarla (el directo del bot; el del principal es #general). */
  channel_id?: string;
  question: string;
  /** Respuestas sugeridas; se puede responder otra cosa. */
  options?: string[];
  urgency: Urgency;
  /** `expired`: nadie respondió a tiempo y se resolvió con `on_expiry` (está en `answer`). */
  state: 'pending' | 'answered' | 'expired';
  answer?: string;
  created_at_ms: number;
  answered_at_ms?: number;
  /** Cuándo caduca si sigue pendiente. */
  expires_at_ms?: number;
  /** Respuesta con la que se resuelve si caduca (una negativa, nunca un «sí»). */
  on_expiry?: string;
  /** Qué aprueba, si es una aprobación repetible. */
  approval?: Approval;
  /** Admite «permitir para esta sesión». */
  grantable?: boolean;
  /** Respondida sola por una concesión de sesión. */
  granted_by?: string;
  /** A quién va: falta si es para la persona; `coordinator` si la hizo un bot con
   * `ask_coordinator` (la puede responder el Coordinador o la persona). */
  audience?: 'coordinator';
  /** Petición de secreto (`secret_request`, #340): se da con `provide_secret` desde un campo
   * enmascarado; por texto solo se puede rechazar. Nunca lleva el valor. */
  secret?: SecretAsk;
  /** Quién lanzó el turno en el que se hizo (#342). */
  origin?: TurnOrigin;
  /** Explicación de una petición de permiso del motor (#341). */
  explain?: ApprovalExplain;
  /** Pregunta rica (#380): selección múltiple, pasos o formulario. `question` lleva además
   * los campos en texto (para los clientes antiguos); aquí se enseña `form.prompt`. */
  form?: QuestionForm;
}

/** Tipo de un campo de formulario (#380). */
export type FormFieldKind = 'text' | 'choice' | 'multi';

/** Un campo de un formulario o un paso (#380). */
export interface FormField {
  /** Clave del valor en la respuesta. */
  id: string;
  label: string;
  /** Falta si es `text`. */
  kind?: FormFieldKind;
  options?: string[];
  /** Valor por defecto: el texto, la opción o las marcadas. */
  default?: string[];
  optional?: boolean;
  /** En `choice` y `multi`, admite además una respuesta propia. */
  other?: boolean;
}

/** Valores de un formulario: id del campo → lo respondido. */
export type FormValues = Record<string, string[]>;

/** Formulario de una pregunta rica (#380). */
export interface QuestionForm {
  /** La pregunta del bot, sin los campos en texto. */
  prompt: string;
  fields: FormField[];
  /** Un campo por pantalla, con «Siguiente» y «Atrás». */
  steps?: boolean;
  /** Se puede cerrar sin enviar preferencias. */
  skippable?: boolean;
  /** Lo respondido con `answer_form`. */
  values?: FormValues;
}

/** Riesgo de lo que se aprueba (#341). */
export type ApprovalRisk = 'low' | 'medium' | 'high';

export const RISK_LABELS: Record<ApprovalRisk, string> = {
  low: 'Riesgo bajo',
  medium: 'Riesgo medio',
  high: 'Riesgo alto',
};

export const EFFECT_LABELS = {
  read: 'Solo lee',
  execute: 'Ejecuta código del proyecto',
  internet: 'Usa internet',
  project: 'Cambia ficheros del proyecto',
  outside: 'Cambia ficheros fuera del proyecto',
  unknown: 'No se sabe',
} as const;

export interface ApprovalDescriptionStatus {
  enabled: boolean;
  engine: string | null;
}

/** Qué hace una petición de permiso del motor (#341). Textos redactados y con los caracteres
 * ocultos marcados como `⟦U+202E⟧`. */
export interface ApprovalExplain {
  tool: string;
  /** La petición entera, sin recortar (la orden, la URL, el fichero). */
  request: string;
  /** Parámetros redactados adicionales para la tarjeta. */
  detail?: string;
  /** Una línea: «Ejecuta `cargo test`». */
  summary: string;
  /** Lo que de verdad se ejecuta, sin envoltorios (`env`, `sudo`, `sh -c`…). */
  parts?: string[];
  /** Ficheros que escribe, borra, mueve o cambia. */
  touches?: string[];
  risk?: ApprovalRisk;
  unclassified?: boolean;
  effect?: keyof typeof EFFECT_LABELS;
  task_title?: string;
  description?: string;
  ai_summary?: string;
  warnings?: string[];
  /** Por qué se pregunta. */
  why?: string;
  /** Regla más amplia que se puede crear con «siempre» (#345), p. ej. `Bash(cargo test:*)`. */
  suggested_rule?: string;
  /** Se puede aprobar junto con otras iguales («Aprobar las N», #345). Lo protegido, oculto,
   * contaminado, envuelto, opaco o de riesgo alto, no: se aprueba de una en una. */
  groupable?: boolean;
  /** Turno que originó esta petición; sin él no se agrupa con otras. */
  turn_id?: string;
}

/** Borrador de algo que un bot publicaría con tu cuenta (#346). */
export interface Draft {
  id: string;
  bot_id: string;
  kind: 'issue' | 'review' | string;
  /** `propietario/nombre` o `propietario/nombre#7`. */
  target: string;
  title?: string;
  body: string;
  payload?: Record<string, unknown>;
  state: 'pending' | 'sent' | 'discarded' | 'failed';
  origin?: TurnOrigin;
  /** Enlace de lo publicado o el error del último intento. */
  result?: string;
  created_at_ms: number;
  decided_at_ms?: number;
}

/** Quién lanzó un turno (#342). `routine`, `round`, `event` y `resume` corren sin nadie
 * delante: lo que pediría permiso no se queda esperando. */
export type TurnOrigin = 'person' | 'bot' | 'routine' | 'round' | 'event' | 'api' | 'resume' | 'system';

/** Nombre para personas de cada origen. */
export const TURN_ORIGIN_LABELS: Record<TurnOrigin, string> = {
  person: 'Persona',
  bot: 'Otro bot',
  routine: 'Rutina',
  round: 'Ronda',
  event: 'Servicio de proyectos',
  api: 'API local',
  resume: 'Reanudación',
  system: 'Daemon',
};

/** ¿Corre sin nadie delante un turno de este origen? */
export function isUnattended(o: TurnOrigin | undefined): boolean {
  return o === 'routine' || o === 'round' || o === 'event' || o === 'api' || o === 'resume';
}

/** Lo que pide un bot con `secret_request`: el nombre de la variable y para qué. */
export interface SecretAsk {
  name: string;
  purpose: string;
  scope?: string;
}

/** Secreto guardado de un bot (#340): nombre, para qué y fechas. El valor no sale del llavero. */
export interface BotSecret {
  name: string;
  purpose?: string;
  scope?: string;
  created_at_ms: number;
  updated_at_ms: number;
}

/** Tipo de elemento de la bandeja «Te necesita» (#83). `other`: de un daemon más nuevo o de
 * un complemento (p. ej. la fusión con aprobación). */
export type AttentionKind =
  | 'approval'
  | 'question'
  | 'bot_error'
  | 'signed_out'
  | 'task_failed'
  | 'pr_ready'
  | 'proposal'
  | 'suggestion'
  | 'blocked'
  | 'routine_failing'
  | 'draft'
  | 'disk_low'
  | 'gateway_delivery'
  | 'other';

/** Un elemento de la bandeja, ya ordenado por el daemon y con los textos redactados. */
export interface AttentionItem {
  /** Clave estable (`question:<id>`, `pr_ready:<id>`…). */
  key: string;
  kind: AttentionKind | string;
  /** `ask_human`, `engine`, `worktree_setup`, `profile`, `bot_config`, `routine`, `awaiting_merge`… */
  source?: string;
  title: string;
  detail?: string;
  bot_id?: string;
  channel_id?: string;
  task_id?: string;
  /** Id de la pregunta, propuesta o tarea sobre la que se actúa. */
  ref_id?: string;
  urgency: Urgency;
  options?: string[];
  grantable?: boolean;
  repo?: string;
  pr_number?: number;
  head_sha?: string;
  created_at_ms: number;
  expires_at_ms?: number;
}

/** No leídos de un canal (marca común a todos los clientes). */
export interface ChannelUnread {
  channel_id: string;
  unread: number;
  last_read?: string;
}

/** Estado de un intento de una tarea (despacho supervisado). */
export type DispatchState = 'running' | 'done' | 'blocked' | 'failed' | 'missing' | 'cancelled';

/** Un intento de una tarea en un bot (`list_dispatches`). */
export interface Dispatch {
  id: string;
  task_id: string;
  bot_id: string;
  dispatched_by?: string;
  attempt: number;
  /** `review`: revisión del PR por un agente revisor; si falta, el trabajo de la tarea. */
  kind?: 'work' | 'review';
  state: DispatchState;
  summary?: string;
  next?: string;
  turn_id?: string;
  reminded?: boolean;
  started_at_ms: number;
  ended_at_ms?: number;
  /** JSON Schema que pidió el Coordinador para el informe (#364). */
  report_schema?: unknown;
  /** Resultado estructurado del informe. */
  result?: unknown;
  /** Errores del resultado frente al esquema. */
  schema_errors?: string[];
}

/** Dónde está ahora el bot de una tarea abierta (`list_task_bots`). */
export interface TaskBot {
  task_id: string;
  bot_id: string;
  place: 'here' | 'asking' | 'queued' | 'elsewhere' | 'stopped' | 'idle' | 'other';
  since_ms?: number;
  /** Carpeta del turno en marcha o, sin él, la de la tarea. */
  folder?: string;
  other_task_id?: string;
}

/** Lado del diff de una línea: el nuevo (el worktree) o el viejo (la base). */
export type DiffSide = 'new' | 'old';

/** Una línea de un trozo del diff, con su número en cada lado en el que existe. */
export interface HunkLine {
  kind: 'context' | 'add' | 'del';
  old?: number;
  new?: number;
  text: string;
}

export interface DiffHunk {
  header: string;
  lines: HunkLine[];
}

export interface DiffFile {
  path: string;
  old_path?: string;
  status: 'added' | 'modified' | 'deleted' | 'renamed';
  additions: number;
  deletions: number;
  /** Binario: sin trozos ni notas. */
  binary?: boolean;
  /** No cabe en el tope de tamaño: va sin trozos. */
  truncated?: boolean;
  hunks?: DiffHunk[];
}

/** Diff del worktree de una tarea contra su base (`task_diff`). */
export interface TaskDiff {
  task_id: string;
  base_ref: string;
  base_sha: string;
  head_sha: string;
  diff_id: string;
  uncommitted: number;
  files: DiffFile[];
  truncated?: boolean;
}

/** Nota por línea sobre el diff de una tarea. */
export interface DiffNote {
  id: string;
  task_id: string;
  path: string;
  line: number;
  side: DiffSide;
  body: string;
  line_text: string;
  commit_sha: string;
  diff_id: string;
  created_at_ms: number;
  /** Cuándo se mandó al bot; falta mientras está pendiente. */
  sent_at_ms?: number;
  /** La línea ya no dice lo mismo que al escribir la nota. */
  outdated?: boolean;
}

/** CI combinada de la cabecera del PR (`no_checks` no cuenta como verde). */
export type MergeCi = 'success' | 'pending' | 'failure' | 'no_checks' | 'unknown';

/** Solicitud de merge de una tarea, ligada a una cabecera de su PR (#53). */
export interface MergeRequest {
  task_id: string;
  pr_number: number;
  head_sha: string;
  state: 'open' | 'invalidated' | 'approved';
  summary_message_id?: string;
  /** El resumen del Coordinador, si ya lo ha escrito. */
  summary?: string;
  created_at_ms: number;
  updated_at_ms: number;
}

/** Registro de un intento de aprobación de merge (#68). */
export interface MergeApproval {
  id: string;
  task_id: string;
  repo: string;
  pr_number: number;
  head_sha: string;
  approved_by: string;
  outcome: 'merged' | 'queued' | 'refused' | 'failed';
  detail?: string;
  created_at_ms: number;
}

/** Trabajos de CI de la cabecera del PR. */
export interface MergeJobs {
  total: number;
  success: number;
  pending: number;
  failure: number;
  /** Nombres de los controles omitidos; ausente si la forja o el daemon no dan el detalle. */
  skipped_names?: string[] | null;
  /** `true` si la lista se recortó; ausente si no se sabe si está completa. */
  skipped_names_truncated?: boolean | null;
}

export type TestRunState = 'pending' | 'passed' | 'failed';
export type TestArtifactState = 'available' | 'expired' | 'forbidden';

export interface OmittedCase {
  name: string;
  reason: string;
}

/** Metadatos de un artefacto, sin URL firmada ni ruta local. */
export interface TestArtifact {
  name: string;
  provenance: string;
  state: TestArtifactState;
}

/** Informe por SHA. Informativo; no modifica el estado de aprobación del PR. */
export interface TestReport {
  head_sha: string;
  attempt: number;
  state: TestRunState;
  passed: number;
  failed: number;
  omitted: number;
  unknown?: number | null;
  unreported_jobs: string[];
  omitted_cases: OmittedCase[];
  artifacts: TestArtifact[];
}

/** La revisión que cuenta del PR. `current`: si es de la cabecera actual (ausente: no se sabe). */
export interface MergeReview {
  author?: string;
  action: 'approve' | 'request_changes' | 'comment';
  head_sha?: string;
  current?: boolean;
}

/** Cómo está el PR de una tarea para fusionarlo (`merge_readiness`). */
export interface MergeReadiness {
  task_id: string;
  repo: string;
  pr_number: number;
  pr_url: string;
  pr_title: string;
  head: string;
  base: string;
  head_sha: string;
  draft: boolean;
  merged: boolean;
  open: boolean;
  ci: MergeCi;
  conflicts: boolean;
  changes_requested: boolean;
  ready: boolean;
  blockers?: string[];
  // Datos informativos: ausentes si la forja no los da o el daemon es anterior.
  /** Solo con `true` que `conflicts` sea falso quiere decir que no los hay. */
  conflicts_known?: boolean;
  jobs?: MergeJobs;
  test_report?: TestReport;
  review_count?: number;
  review?: MergeReview;
  behind?: boolean;
  behind_by?: number;
  limitations?: number;
  request?: MergeRequest;
  approvals?: MergeApproval[];
}

export interface DiffNotesSent {
  task_id: string;
  bot_id: string;
  turn_id?: string;
  notes: DiffNote[];
}

/** Tipo de una aprobación repetible: misma acción y mismo alcance. */
export interface Approval {
  action: string;
  scope?: string;
}

/** Petición de concesión al responder: `ttl_s` para la sesión (sin él, hasta reiniciar);
 * `always`, «Siempre»: una regla `allow` persistente en la configuración del bot. */
export interface GrantRequest {
  ttl_s?: number;
  always?: boolean;
  /** Con `always`, la regla sugerida de la pregunta (`explain.suggested_rule`, #345). */
  rule?: string;
}

/** Oferta temporal de «Permitir para esta tarea» que calcula el daemon. */
export interface TaskGrantOffer {
  task_id: string;
  approval: Approval;
  expires_at_ms: number;
}

/** Qué hace una regla de permisos (#69). */
export type PermissionEffect = 'allow' | 'review' | 'ask' | 'deny';

export type PermissionMode = 'ask' | 'auto';

export interface PermissionModeStatus {
  global: PermissionMode;
  override_mode?: PermissionMode;
  effective: PermissionMode;
  pause_reason?: string;
  pause_id?: string;
}

export interface ApprovalReviewStatus {
  enabled: boolean;
  used_today: number;
  daily_limit: number;
}

/** Recuento de aprobaciones por día local (`get_approval_stats`). */
export interface DailyApprovalStats {
  date: string;
  has_data: boolean;
  incomplete: boolean;
  human_received: number;
  human_allowed: number;
  human_denied: number;
  human_expired: number;
  human_pending: number;
  human_coordinator_allowed: number;
  human_coordinator_denied: number;
  automatic_allowed: number;
  automatic_denied: number;
  coordinator_received: number;
  coordinator_allowed: number;
  coordinator_denied: number;
  coordinator_expired: number;
  coordinator_pending: number;
}

/** Regla de permisos de un bot: `Tool(scope)` o `Tool` sin alcance. */
export interface PermissionRule {
  tool: string;
  /** Vacío u omitido: cualquier alcance. */
  scope?: string;
  effect: PermissionEffect;
  /** De dónde sale (p. ej. «siempre» en una pregunta). */
  note?: string;
  /** Solo vale en los turnos de estos orígenes (#342). Vacío u omitido: en todos. */
  origins?: TurnOrigin[];
}

/** Concesión «permitir para esta sesión» (vive en memoria del daemon). */
export interface Grant {
  id: string;
  bot_id: string;
  approval: Approval;
  /** Respuesta que se da por buena sin preguntar. */
  answer: string;
  question_id: string;
  question: string;
  created_at_ms: number;
  /** Sin él, hasta que se reinicie omabotd. */
  expires_at_ms?: number;
  uses: number;
}

/** De dónde sale una herramienta: del motor (Bash, Read…) o de omabotd por MCP. */
export type ToolSource = 'engine' | 'omabot';

/** Qué ocurrió en una entrada de la línea de tiempo (campos al mismo nivel que la entrada). */
export type TimelineItem =
  | {
      kind: 'message';
      message_id: string;
      channel_id: string;
      author: Author;
      text: string;
      truncated?: boolean;
      /** En el mensaje que abre un turno, quién lo lanzó (#342). */
      origin?: TurnOrigin;
    }
  | {
      kind: 'tool';
      tool: string;
      source: ToolSource;
      /** Argumentos resumidos y con los secretos redactados. */
      args?: string;
      /** Resultado resumido y redactado; falta mientras no llega (o si el motor no lo da). */
      result?: string;
      is_error?: boolean;
      duration_ms?: number;
    }
  | { kind: 'state'; state: BotState }
  | { kind: 'cancelled'; text?: string }
  | { kind: 'error'; message: string }
  | { kind: 'task'; title: string; state: TaskState; from?: TaskState }
  | { kind: 'dispatch'; dispatch_id: string; attempt: number; state: DispatchState; summary?: string }
  | { kind: 'note'; text: string };

/** Entrada de la línea de tiempo de un bot o de una tarea (`bot_timeline`, `task_timeline`). */
export type TimelineEntry = {
  /** Creciente: cursor para pedir las anteriores (`before`). */
  id: number;
  ts_ms: number;
  bot_id?: string;
  task_id?: string;
  /** Turno: id de la respuesta del bot. */
  turn_id?: string;
  /**
   * Revisión (#84): 0 al crearla, sube con cada actualización. Ante dos versiones de una
   * entrada vale la mayor, llegue por página o en vivo y en el orden que sea. Falta (0) en
   * daemons anteriores.
   */
  rev?: number;
} & TimelineItem;

export interface TimelinePage {
  entries: TimelineEntry[];
  /** Hay entradas más antiguas: pásalo como `before`. */
  next_before?: number;
}

/** Metadatos de una bandeja publicada; no incluye tareas. */
export interface WorkInboxSource {
  bot_id: string;
  revision: number;
  updated_at_ms: number;
  count: number;
}

/** Una tarea publicada por un bot en su bandeja de trabajo. */
export interface PublishedWorkInboxItem {
  id: string;
  title: string;
  state: 'pending' | 'in_progress' | 'waiting' | 'resolved';
  priority: 'low' | 'normal' | 'high';
  group?: string | null;
  detail?: string | null;
  url?: string | null;
  date?: string | null;
}

/** Lo que la persona ha pedido al bot sobre una tarea. Sin `failure`, sigue pedido. */
export interface PublishedWorkRequest {
  item_id: string;
  action: 'done' | 'waiting';
  requested_at_ms: number;
  failure?: 'unfinished' | 'unchanged' | 'failed' | 'stopped' | 'interrupted' | null;
}

export interface PublishedWorkInbox extends Omit<WorkInboxSource, 'count'> {
  items: PublishedWorkInboxItem[];
  requests?: PublishedWorkRequest[];
}

export type DaemonEvent =
  | { type: 'message_created'; message: Message }
  | { type: 'message_delta'; message_id: string; channel_id: string; bot_id: string; delta: string; attempt_id?: string; engine?: string; model?: string }
  | { type: 'tool_activity'; message_id: string; bot_id: string; tool: string; detail?: string; task_id?: string }
  | { type: 'turn_plan'; message_id: string; bot_id: string; steps: PlanStep[]; task_id?: string }
  | { type: 'side_answer'; id: string; bot_id: string; question: string; answer?: string; error?: string }
  | {
      type: 'message_done';
      engine?: string;
      model?: string;
      message_id: string;
      channel_id: string;
      bot_id: string;
      text: string;
      attachments?: Attachment[];
      task_id?: string;
    }
  | { type: 'bot_state_changed'; bot_id: string; state: BotState }
  | { type: 'bot_created'; bot: Bot }
  | { type: 'bot_updated'; bot: Bot }
  | { type: 'bot_deleted'; bot_id: string }
  | { type: 'channel_created'; channel: Channel }
  | { type: 'channel_updated'; channel: Channel }
  | { type: 'work_inbox_updated'; bot_id: string; revision: number; count: number }
  | { type: 'task_created'; task: Task }
  | { type: 'task_updated'; task: Task }
  /** Un intento de una tarea se abre, se recuerda o se cierra. */
  | { type: 'dispatch_updated'; dispatch: Dispatch }
  | { type: 'question_asked'; question: Question }
  | { type: 'question_explanation'; question_id: string; summary: string }
  | { type: 'question_answered'; question: Question }
  /** Caducó sin respuesta y se resolvió con su respuesta segura. */
  | { type: 'question_expired'; question: Question }
  /** Concesiones de sesión vigentes (todas); solo en vivo. */
  | { type: 'grants_changed'; grants: Grant[] }
  | { type: 'turn_cancelled'; message_id: string; channel_id: string; bot_id: string; text?: string; task_id?: string; engine?: string; model?: string }
  /** La cola de un bot ha cambiado (#357): `items` es la cola entera, en orden; solo en vivo. */
  | { type: 'queue_changed'; bot_id: string; items: QueuedMessage[] }
  | { type: 'scheduler_changed'; paused_since_ms?: number }
  | { type: 'routine_changed'; routine: Routine }
  | { type: 'routine_deleted'; id: string }
  | { type: 'routine_run'; run: RoutineRun }
  | { type: 'keep_awake_changed'; keep_awake: KeepAwakeStatus }
  | { type: 'error'; message: string; bot_id?: string; message_id?: string; task_id?: string }
  /** Entrada nueva o actualizada (mismo `id`) de la línea de tiempo; solo en vivo. */
  | { type: 'timeline_entry'; entry: TimelineEntry }
  /** La memoria del bot ha cambiado (la persona o el propio bot); solo en vivo. */
  | { type: 'memory_changed'; bot_id: string }
  | { type: 'memory_tidy_changed'; tidy: MemoryTidyInfo }
  /** Propuesta para USER.md nueva, aceptada o rechazada; solo en vivo. */
  | { type: 'profile_proposal_changed'; proposal: ProfileProposal }
  /** Propuesta de cambio de configuración de un bot nueva, aceptada o rechazada; solo en vivo. */
  | { type: 'bot_proposal_changed'; proposal: BotProposal }
  /** Las notas del diff de una tarea han cambiado; solo en vivo. */
  | { type: 'diff_notes_changed'; task_id: string }
  /** Las reglas de permisos de un bot han cambiado; solo en vivo. */
  | { type: 'permission_rules_changed'; bot_id: string; rules: PermissionRule[] }
  /** Ha cambiado la bandeja «Te necesita» o los no leídos; solo en vivo. */
  | { type: 'attention_changed'; count: number; unread: number }
  /** Han cambiado las reacciones de un mensaje o una pregunta (#379); solo en vivo. */
  | { type: 'reactions_changed'; channel_id: string; target_id: string; reactions: Reaction[] }
  /** La solicitud de merge de una tarea ha cambiado o hay un intento de aprobación; solo en vivo. */
  | { type: 'merge_changed'; task_id: string }
  /** Rondas de un bot cambiadas o una ronda que empieza o acaba; solo en vivo. */
  | { type: 'round_changed'; round: RoundInfo }
  /** Sugerencia nueva, aceptada, descartada o caducada; solo en vivo. */
  | { type: 'suggestion_changed'; suggestion: Suggestion }
  /** Borrador nuevo, enviado, descartado o fallido (#346); solo en vivo. */
  | { type: 'draft_changed'; draft: Draft }
  /** Ha cambiado la biblioteca de skills o las activas de un bot; solo en vivo. */
  | { type: 'skills_changed'; bot_id?: string }
  /** Han cambiado los secretos guardados de un bot (sin valores); solo en vivo. */
  | { type: 'bot_secrets_changed'; bot_id: string }
  /** Un mensaje guardado ha cambiado de texto (el del parte diario, que se edita en su sitio). */
  | { type: 'message_updated'; message: Message }
  /** Parte diario publicado o puesto al día; solo en vivo. */
  | { type: 'brief_changed'; brief: Brief }
  /** Un motor ha informado del uso de un turno (#38); solo en vivo. */
  | { type: 'usage_recorded'; usage: UsageRecord }
  /** Ha cambiado una pasarela de chat (#137); solo en vivo. */
  | { type: 'gateway_changed'; gateway: GatewayStatus };

/** Pasarelas de chat externas (#137). Hoy, Telegram (#138). */
export type GatewayKind = 'telegram' | 'slack' | 'discord';
export type GatewayState = 'off' | 'connecting' | 'connected' | 'error';
export type GatewayChatKind = 'direct' | 'group';

/** Un chat emparejado: el único desde el que se atiende, y solo a quien mandó el código. */
export interface GatewayChat {
  chat_id: string;
  user_id: string;
  name?: string;
  kind: GatewayChatKind;
  paired_at_ms: number;
  /** Bot con el que habla (`/bot`); sin él, el principal. */
  bot_id?: string;
  /** Recibe el parte diario. */
  brief?: boolean;
  last_seen_ms?: number;
}

/** Remitente ignorado (nunca se guarda lo que escribió). */
export interface GatewayRejection {
  sender_id: string;
  name?: string;
  chat_kind: GatewayChatKind;
  reason: string;
  count: number;
  first_at_ms: number;
  last_at_ms: number;
}

export interface OpenAiApiStatus {
  enabled: boolean;
  port: number;
  base_url: string | null;
}

export interface GatewayStatus {
  kind: GatewayKind;
  /** Hay token en el llavero (el token nunca sale del daemon). */
  configured: boolean;
  enabled: boolean;
  dm_only: boolean;
  mentions_only?: boolean;
  state: GatewayState;
  delivery_paused_since_ms?: number;
  detail?: string;
  account?: string;
  chats: GatewayChat[];
  pairing_expires_at_ms?: number;
  rejected?: GatewayRejection[];
}

// ── Uso, cuotas y coste (#38) ──

/** Ventana de calendario en la hora local del daemon. */
export type UsageRange = 'day' | 'week' | 'month';
export type UsageGroup = 'bot' | 'engine' | 'day';

/** Uso informado por un motor en un turno. Sin `cost_micros`: coste desconocido (no gratis). */
export interface UsageRecord {
  ts_ms: number;
  bot_id: string;
  channel_id?: string;
  turn_id?: string;
  task_id?: string;
  engine: string;
  model?: string;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  cost_micros?: number;
  duration_ms?: number;
  context_tokens?: number;
  context_window?: number;
}

export interface UsageTotals {
  turns: number;
  unverified_turns?: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  /** Suma de los turnos con precio conocido; ausente si ninguno lo tenía. */
  cost_micros?: number;
  /** Turnos sin coste conocido. */
  unpriced: number;
  duration_ms: number;
}

export interface UsageRow {
  key: string;
  label: string;
  totals: UsageTotals;
}

export interface UsageBudget {
  engine?: string;
  bot_id?: string;
  window: UsageRange;
  max_tokens?: number;
  max_cost_micros?: number;
}

export interface BudgetStatus {
  budget: UsageBudget;
  label: string;
  window_start_ms: number;
  window_end_ms: number;
  used: UsageTotals;
  used_fraction: number;
  elapsed_fraction: number;
}

export interface EngineLimit {
  engine: string;
  at_ms: number;
  resets_at_ms?: number;
}

export interface UsageReport {
  range: UsageRange;
  group_by: UsageGroup;
  since_ms: number;
  until_ms: number;
  total: UsageTotals;
  rows: UsageRow[];
  budgets: BudgetStatus[];
  limits: EngineLimit[];
  /** Quién pidió cada turno (solo al agrupar por bot; un daemon anterior no lo manda). */
  origins?: TurnsByOrigin[];
}

/** Turnos de un bot en la ventana, por quién los puso en marcha. */
export interface TurnsByOrigin {
  bot_id: string;
  origin: TurnOrigin;
  turns: number;
}

/** Parte diario (#356): configuración de la persona. */
export interface BriefConfig {
  enabled: boolean;
  /** `HH:MM` local. */
  at: string;
  tz?: string;
  /** Un turno corto del Coordinador para comentarlo (apagado por defecto). */
  comment?: boolean;
}

export interface BriefItem {
  title: string;
  /** Clave en la bandeja «Te necesita», si sale de ella. */
  key?: string;
  task_id?: string;
  bot_id?: string;
}

export interface BriefSection {
  total: number;
  items?: BriefItem[];
}

export interface BriefRoutineRuns {
  ok?: number;
  silent?: number;
  failed?: number;
  skipped?: number;
}

export interface BriefContent {
  needs_you: BriefSection;
  ready_prs: BriefSection;
  done: BriefSection;
  failed: BriefSection;
  in_progress: BriefSection;
  routine_runs: BriefRoutineRuns;
  routine_trouble: BriefSection;
  suggestions: BriefSection;
  usage_waits: BriefSection;
  awake_ms?: number;
  /** Uso de los motores el día anterior (#38), si lo hubo. */
  usage_yesterday?: UsageTotals;
  approvals_yesterday?: {
    rules: number;
    judge: number;
    /** Órdenes encerradas del modo Autónomo. */
    alone?: number;
    reads?: number;
    commands?: number;
    edits?: number;
    other?: number;
  };
}

export interface Brief {
  /** `AAAA-MM-DD`. */
  day: string;
  bot_id: string;
  channel_id: string;
  message_id: string;
  since_ms: number;
  created_at_ms: number;
  updated_at_ms: number;
  content: BriefContent;
}

export interface ConnectionInfo {
  state: 'connecting' | 'connected' | 'disconnected';
  socket: string;
  daemon_version?: string;
  capabilities?: string[];
  error?: string;
  retry_in_ms?: number;
}

// ── Búsqueda (#129) ──

/** Dónde buscar. */
export type SearchScope = 'all' | 'messages' | 'memory' | 'tasks' | 'routines' | 'skills';
export type SearchHitKind = 'message' | 'memory' | 'task' | 'routine' | 'skill';

/** Trozo de un fragmento: texto literal y si es una coincidencia. */
export interface SnippetPart {
  text: string;
  hit?: boolean;
}

/** Resultado de `search`: las referencias dependen de `kind`. */
export interface SearchHit {
  kind: SearchHitKind;
  channel_id?: string;
  message_id?: string;
  task_id?: string;
  routine_id?: string;
  memory_entry_id?: string;
  /** Skill de la biblioteca (#412): su nombre, para `get_skill`. */
  skill_name?: string;
  bot_id?: string;
  author?: Author;
  title?: string;
  snippet: SnippetPart[];
  created_at_ms: number;
}

/** Lo justo de una rutina para la paleta. */
export interface RoutineSummary {
  id: string;
  bot_id: string;
  name: string;
  instruction: string;
  enabled: boolean;
}

/** Campos del cable necesarios para mostrar y cambiar una rutina existente. */
export interface Routine extends RoutineSummary {
  trigger: { kind: 'cron'; expr: string; tz?: string }
    | { kind: 'once'; at_ms: number; on?: unknown }
    | { kind: 'event'; on: unknown };
  precheck?: unknown;
  catch_up: boolean;
  session?: 'continue' | 'fresh';
  until_ms?: number;
  max_runs?: number;
  engine?: string;
  model?: string;
  tools?: string[];
  next_run_ms?: number;
  last_run_ms?: number;
  last_status?: string;
  updated_at_ms: number;
}

export type RoutineSpec = Omit<Routine, 'id' | 'next_run_ms' | 'last_run_ms' | 'last_status' | 'updated_at_ms'>;

export interface RoutineRun {
  id: string;
  routine_id: string;
  bot_id: string;
  /** `schedule`, `catch_up`, `event`, `manual`… */
  reason?: string;
  status: string;
  started_at_ms: number;
  note?: string;
  report?: string;
}

/** Lo que se ha parado (#358): `stop`, o una frase de parar en el chat. */
export interface StopSummary {
  /** Turnos cancelados (en marcha y en cola), los de la cascada incluidos. */
  turn_ids: string[];
  /** Bots a los que se les paró el turno en curso. */
  bots?: string[];
  /** Turnos de otros bots parados en cascada. */
  cascaded?: number;
  /** Mensajes encargados que esperaban en cola y se han descartado. */
  dropped?: number;
  /** Mensajes tuyos en cola que siguen. */
  kept?: number;
  /** Tareas que quedan paradas (se retoman con `resume_task`). */
  tasks?: string[];
  /** Peticiones de permiso cerradas. */
  permissions?: number;
  /** «Parar todo»: rutinas y rondas en pausa hasta reanudar. */
  paused?: boolean;
}

/** Un sistema de archivos que usa omaBOT (#388). */
export interface FilesystemUsage {
  path: string;
  mount?: string;
  total_bytes: number;
  free_bytes: number;
  low: boolean;
}

export type DiskItemKind = 'worktrees' | 'checkpoints' | 'targets' | 'archive' | 'logs' | 'data' | 'other';

export interface DiskUsageItem {
  kind: DiskItemKind;
  path: string;
  size_bytes: number;
}

/** Umbral del aviso de poco disco: libre por debajo de los dos (0 en cualquiera: apagado). */
export interface DiskThresholds {
  min_free_bytes: number;
  min_free_percent: number;
}

/** Estado del disco (`disk_status`, #388). */
export interface DiskStatus {
  filesystems: FilesystemUsage[];
  low: boolean;
  thresholds: DiskThresholds;
  breakdown?: DiskUsageItem[];
  freeable_bytes?: number;
  checked_at_ms: number;
  error?: string;
  /** Copia diaria de la base (#1650); falta si está apagada o el daemon es anterior. */
  backup?: { last_at_ms?: number; count: number; total_bytes: number; error?: string };
}

/** Una ruta que «liberar espacio» borra o borraría. */
export interface FreeSpaceItem {
  path: string;
  kind: 'worktree' | 'target' | 'other';
  task_id?: string;
  task_state?: TaskState;
  title?: string;
  branch?: string;
  size_bytes: number;
  reason: string;
  removed?: boolean;
  error?: string;
}

/** Resultado de `free_space`: simulacro o lo borrado. */
export interface FreeSpacePlan {
  dry_run: boolean;
  items: FreeSpaceItem[];
  kept?: FreeSpaceItem[];
  total_bytes: number;
}

export type ProcessKind = 'turn' | 'job' | 'setup' | 'routine' | 'other';

/** Un proceso vivo que lanzó omaBOT por un bot (#389). `active: false`: un resto. */
export interface BotProcess {
  pid: number;
  ppid: number;
  pgid: number;
  bot_id?: string;
  kind: ProcessKind;
  ref_id?: string;
  command: string;
  cwd?: string;
  started_at_ms?: number;
  rss_bytes?: number;
  active: boolean;
}

export interface StoppedProcess {
  pid: number;
  stopped: boolean;
  error?: string;
}


export interface Checkpoint {
  id: string;
  kind: 'btrfs' | 'git';
  created_at_ms: number;
}

export interface CheckpointPreview {
  token: string;
  diff: string;
  truncated: boolean;
}

export interface ReceiptHead {
  seq: number;
  hash: string;
}

export interface ActionReceipt {
  content: {
    seq: number;
    at_ms: number;
    action: string;
    outcome: string;
    operation: string | null;
    bot_id: string | null;
    task_id: string | null;
    reference: string | null;
    pr_number: number | null;
  };
  previous_hash: string;
  hash: string;
}

export interface ReceiptVerification {
  head: ReceiptHead;
  checked: number;
  problem: string | null;
}

export type UtilityUse = 'general' | 'explanation' | 'compaction' | 'title' | 'memory' | 'group' | 'goal' | 'permission';
export type UtilityChoice = { kind: 'inherit' } | { kind: 'none' } | { kind: 'engine'; entry: string };
export interface UtilityModel {
  usage: UtilityUse;
  choice: UtilityChoice;
  effective: string | null;
  warning: string | null;
}
export interface UtilityModels {
  environment: string | null;
  models: UtilityModel[];
}
export interface UtilityModelTest {
  text: string;
  elapsed_ms: number;
  warning: string | null;
}

/** Permiso que haría falta para lo que pide la persona. Nunca viene concedido (#1605). */
export interface BotDraftPermission {
  capability: string;
  reason: string;
}

/** Un bot propuesto a partir de una frase: el daemon ha validado cada id. */
export interface BotDraft {
  name: string;
  mascot: MascotLook;
  soul: string;
  instructions: string;
  engine: string;
  skills: string[];
  permissions: BotDraftPermission[];
}

/** Un agente diseñado en un chat (#1771). Es una propuesta hasta que la persona lo crea. */
export interface BotDesign {
  id: string;
  /** Quién lo propone. */
  bot_id: string;
  channel_id: string;
  /** Respuesta en la que lo propuso. */
  message_id?: string;
  draft: BotDraft;
  tests: { ask: string; expect: string }[];
  discarded?: number;
  /** Contenido de fuera que se había leído en esa conversación. */
  outside?: string[];
  created_at_ms: number;
  /** El agente que ya se creó con él. */
  created_bot_id?: string;
}

/** Los pone la app: `lost`, la respuesta no llegó; `rejected`, el daemon no admitió la petición. */
export type BotDraftFailure = 'no_engine' | 'engine_changed' | 'engine_unavailable' | 'quota' | 'timeout' | 'malformed' | 'cancelled' | 'failed' | 'lost' | 'rejected';
export type BotDraftOutcome =
  | { kind: 'ready'; draft: BotDraft; discarded?: number }
  | { kind: 'failed'; reason: BotDraftFailure; detail?: string };
export interface BotDraftRequest {
  phrase: string;
  /** Motor auxiliar que se le ha enseñado a la persona. */
  expected_engine?: string;
  current?: BotDraft;
  change?: string;
}
