import { developerRulesRequest } from './permissionrules';
import { deleteRoutineRequest, runRoutineNowRequest, updateRoutineRequest } from './routine-editor';
// Puente con el lado Rust (src-tauri) o con `omabot web`: comandos y eventos (ver transport.ts).

import { invoke, listen, type UnlistenFn } from './transport';
import { ActionGate } from './action-gate';
import type { BotLibrary, LibraryFileRef } from './library-view';
import type { MinutesDraft } from './minutes';
import type { ContactsCsvReview } from './contacts-review';
import { searchReportRequest, type SearchEvaluation, type SearchReportInput } from './search-report';
import type {
  Accepted,
  Attachment,
  AttentionItem,
  ApprovalReviewStatus,
  PermissionMode,
  PermissionModeStatus,
  Bot,
  BotMemory,
  MemoryTidyConfig,
  MemoryTidyInfo,
  BotProposal,
  BotSecret,
  BotVersion,
  BotSpec,
  BotStateEntry,
  BotTemplate,
  BotProcess,
  Brief,
  Dispatch,
  DiskStatus,
  CheckSettings,
  CheckSettingsValues,
  FreeSpacePlan,
  StoppedProcess,
  BriefConfig,
  GatewayKind,
  GatewayStatus,
  OpenAiApiStatus,
  Channel,
  ChannelPage,
  ChannelPageSummary,
  ChannelSnooze,
  ChannelSpec,
  ChannelUnread,
  DiffNote,
  DiffNotesSent,
  DiffSide,
  MergeApproval,
  MergeReadiness,
  ConnectionInfo,
  ConnectionTest,
  DaemonEvent,
  EngineEntry,
  IdentityFile,
  Message,
  Plugin,
  PluginConfig,
  PluginKind,
  ProfileProposal,
  RoundConfig,
  ReviewRuleSet,
  RoundInfo,
  FallbackConfig,
  InjectionMode,
  SkillDetail,
  SkillInfo,
  Suggestion,
  SkillLesson,
  Draft,
  Question,
  Grant,
  FormValues,
  GrantRequest,
  TaskGrantOffer,
  PermissionRule,
  QueuedMessage,
  Reaction,
  ReplyMode,
  Routine,
  RoutineRun,
  RoutineSpec,
  SearchHit,
  SearchScope,
  SendMode,
  Status,
  TemplateGroup,
  StopSummary,
  Task,
  GoalSpec,
  TaskBot,
  TaskGoal,
  TaskDiff,
  Checkpoint,
  CheckpointPreview,
  TaskState,
  TimelinePage,
  ActionReceipt,
  ReceiptHead,
  ReceiptVerification,
  VaultCommand,
  VaultEntry,
  UsageBudget,
  UsageGroup,
  UsageRange,
  UsageRecord,
  UsageReport,
} from './types';
import type { AppLink, Prefill } from './quick';
import type { PublishedAction, PublishedInbox, PublishedSource } from './published-work';

/** Petición genérica del protocolo (`Request` de omabot-proto). Devuelve la `Reply`. */
function request<T = any>(req: Record<string, unknown>): Promise<T> {
  return invoke<T>('request', { req });
}

export type CredentialError = { kind: 'transport' | 'daemon'; code?: string; keyring_status?: string };

export function isCredentialError(reason: unknown): reason is CredentialError {
  return typeof reason === 'object' && reason !== null && 'kind' in reason &&
    (reason.kind === 'transport' || reason.kind === 'daemon') &&
    (!('keyring_status' in reason) || typeof reason.keyring_status === 'string');
}

/** Adaptador de rutinas separable para probar las peticiones del protocolo sin Tauri. */
export function createRoutineApi(send: typeof request) {
  return {
    listRoutines: async (botId?: string) =>
      (await send<{ routines: Routine[] }>({ type: 'list_routines', bot_id: botId })).routines,
    saveRoutine: async (routine: RoutineSpec, id?: string, expectedUpdatedAtMs?: number) =>
      (await send<{ routine: Routine }>(id
        ? updateRoutineRequest(id, routine, expectedUpdatedAtMs)
        : { type: 'create_routine', routine })).routine,
    deleteRoutine: (id: string, expectedUpdatedAtMs?: number) => send(deleteRoutineRequest(id, expectedUpdatedAtMs)),
    runRoutineNow: (id: string, expectedUpdatedAtMs?: number) =>
      send<{ run: RoutineRun }>(runRoutineNowRequest(id, expectedUpdatedAtMs)),
  };
}

const decisions = new ActionGate();
const questionKey = (id: string) => `question:${id}`;

export interface EngineCatalog {
  engines: EngineEntry[];
  default_engine: string;
  checked_at_ms: number;
}

export const api = {
  listPublishedWork: async () => (await request<{ sources: PublishedSource[] }>({ type: 'work_inbox_list' })).sources,
  /** Pide al bot un cambio en una tarea de su lista; responde la bandeja con lo pedido. */
  askPublishedWork: async (botId: string, itemId: string, action: PublishedAction) =>
    (await request<{ inbox: PublishedInbox | null }>({ type: 'work_inbox_ask', bot_id: botId, item_id: itemId, action })).inbox,
  getPublishedWork: async (botId: string) => (await request<{ inbox: PublishedInbox | null }>({ type: 'work_inbox_get', bot_id: botId })).inbox,
  listReceipts: (before?: number) =>
    request<{ receipts: ActionReceipt[]; head: ReceiptHead }>({ type: 'list_receipts', before }),
  verifyReceipts: async () =>
    (await request<{ verification: ReceiptVerification }>({ type: 'verify_receipts' })).verification,
  connection: () => invoke<ConnectionInfo>('connection'),
  /** Disco de datos y worktrees, con desglose si se pide (#388). */
  diskStatus: (breakdown = true) =>
    request<{ disk: DiskStatus }>({ type: 'disk_status', breakdown }).then((r) => r.disk),
  setDiskThresholds: (minFreeBytes?: number, minFreePercent?: number) =>
    request<{ disk: DiskStatus }>({
      type: 'set_disk_thresholds',
      min_free_bytes: minFreeBytes,
      min_free_percent: minFreePercent,
    }).then((r) => r.disk),
  /** «Liberar espacio»: sin `paths`, simulacro; con ellas, borra solo esas (confirmadas). */
  freeSpace: (includeTargets: boolean, paths?: string[]) =>
    request<{ plan: FreeSpacePlan }>({
      type: 'free_space',
      dry_run: !paths,
      include_targets: includeTargets,
      paths: paths ?? [],
    }).then((r) => r.plan),
  /** Procesos vivos que lanzaron los bots (#389). */
  listProcesses: () => request<{ processes: BotProcess[] }>({ type: 'list_processes' }).then((r) => r.processes),
  stopProcesses: (sel: { pids?: number[]; botId?: string; leftovers?: boolean }) =>
    request<{ stopped: StoppedProcess[] }>({
      type: 'stop_processes',
      pids: sel.pids ?? [],
      bot_id: sel.botId,
      leftovers: sel.leftovers ?? false,
    }).then((r) => r.stopped),
  visibility: () => invoke<boolean>('visibility'),
  status: () => invoke<Status>('status'),
  setCheckSettings: (settings: Partial<CheckSettingsValues>) =>
    request<{ settings: CheckSettings }>({ type: 'set_check_settings', settings }).then((r) => r.settings),
  listBots: () => invoke<Bot[]>('list_bots'),
  listChannels: () => invoke<Channel[]>('list_channels'),
  listChannelPages: (channel: string, before?: string) =>
    request<{ pages: ChannelPageSummary[]; next_before?: string }>({ type: 'list_channel_pages', channel, before }),
  getChannelPage: (channel: string, pageId: string) =>
    request<{ page: ChannelPage }>({ type: 'get_channel_page', channel, page_id: pageId }).then((r) => r.page),
  listMessages: (channel: string, limit?: number) => invoke<Message[]>('list_messages', { channel, limit }),
  channelHistory: (channel: string, limit: number) =>
    request<{ messages: Message[]; active_replies?: { bot_id: string; turn_id: string }[] }>({
      type: 'list_messages', channel, limit,
    }),
  botStates: () => invoke<BotStateEntry[]>('bot_states'),
  orientTurn: (channel: string, bot: string, turn: string, text: string, replyTo?: string) =>
    request({ type: 'orient_turn', channel_id: channel, bot_id: bot, turn_id: turn, text, in_reply_to: replyTo }),
  /** `inReplyTo`: mensaje al que responde (#382); `clientId`: id del envío, el mismo en cada
   * reintento para que omabotd no lo duplique (#384). */
  sendMessage: (
    channel: string,
    text: string,
    attachments: string[] = [],
    mode: SendMode = 'queue',
    opts: { inReplyTo?: string; clientId?: string; effort?: string } = {},
  ) =>
    invoke<Accepted>('send_message', {
      channel,
      text,
      attachments,
      mode,
      inReplyTo: opts.inReplyTo,
      clientId: opts.clientId,
      // Esfuerzo solo para este mensaje (#370).
      effort: opts.effort,
    }),
  /** Reacciona a un mensaje o a una pregunta (#379), o quita la reacción. */
  react: (targetId: string, emoji: string, remove = false) =>
    decisions.run([questionKey(targetId)], () => request<{ channel_id: string; reactions: Reaction[]; question?: Question }>({
      type: 'react',
      target_id: targetId,
      emoji,
      remove,
    })),
  /** Reacciones de un canal (#379). */
  listReactions: async (channel: string) =>
    (await request<{ reactions: Reaction[] }>({ type: 'list_reactions', channel })).reactions,
  /** Pospone un chat hasta `untilMs` o hasta que un bot te necesite; o lo archiva (#381). */
  snoozeChannel: async (channel: string, untilMs: number | null, archive = false) =>
    (
      await request<{ snoozes: ChannelSnooze[] }>({
        type: 'snooze_channel',
        channel,
        until_ms: untilMs ?? undefined,
        archive,
      })
    ).snoozes,
  /** Devuelve un chat pospuesto o archivado a la lista. */
  wakeChannel: async (channel: string) =>
    (await request<{ snoozes: ChannelSnooze[] }>({ type: 'wake_channel', channel })).snoozes,
  /** Cola de mensajes de un bot (o de todos), en orden (#357). */
  listQueue: async (botId?: string) =>
    (await request<{ items: QueuedMessage[] }>({ type: 'list_queue', bot_id: botId })).items,
  editQueued: async (id: string, text: string) =>
    (await request<{ items: QueuedMessage[] }>({ type: 'edit_queued', id, text })).items,
  removeQueued: async (id: string) =>
    (await request<{ items: QueuedMessage[] }>({ type: 'remove_queued', id })).items,
  sendQueuedNow: async (id: string) =>
    (await request<{ items: QueuedMessage[] }>({ type: 'send_queued_now', id })).items,
  clearQueue: async (botId: string) =>
    (await request<{ items: QueuedMessage[] }>({ type: 'clear_queue', bot_id: botId })).items,

  /** Sube un fichero a omabotd (en trozos por el socket, desde el lado Rust). */
  uploadAttachment: async (file: Blob, name: string) =>
    invoke<Attachment>('upload_attachment', new Uint8Array(await file.arrayBuffer()), {
      headers: { 'x-name': encodeURIComponent(name), 'x-mime': encodeURIComponent(file.type || '') },
    }),
  /** Bytes de un adjunto, para miniaturas. */
  botLibrary: async (botId: string) =>
    (await request<{ library: BotLibrary }>({ type: 'list_bot_library', bot_id: botId })).library,
  /** Solo lectura: el daemon clasifica el CSV y no lo guarda ni lo registra (#916). */
  reviewContactsCsv: async (csv: string) =>
    (await request<{ review: ContactsCsvReview }>({ type: 'review_contacts_csv', csv })).review,
  /** Solo lectura: el daemon compara los dos CSV en memoria y no los guarda ni los registra (#920). */
  evaluateSearchReport: (input: SearchReportInput) => request<SearchEvaluation>(searchReportRequest(input)),
  exportOfficeReportDocx: (input: {
    botId: string; title: string; revision: number; markdown: string; allowedOrigins?: string[];
    comments: { quote: string; occurrence: number; note: string; stale: boolean }[];
  }) => request<{ file: LibraryFileRef; name: string; size: number; warnings: string[] }>({
    type: 'export_office_report_docx', bot_id: input.botId, title: input.title, revision: input.revision,
    markdown: input.markdown, allowed_origins: input.allowedOrigins ?? [], comments: input.comments,
  }),
  exportOfficeReportPdf: (input: {
    botId: string; title: string; revision: number; markdown: string; allowedOrigins?: string[];
  }) => request<{ file: LibraryFileRef; name: string; size: number; warnings: string[] }>({
    type: 'export_office_report_pdf', bot_id: input.botId, title: input.title, revision: input.revision,
    markdown: input.markdown, allowed_origins: input.allowedOrigins ?? [],
  }),
  exportOfficeReportTemplate: (input: {
    botId: string; title: string; revision: number; markdown: string; allowedOrigins?: string[];
    template: { sections: string[]; table?: { section: number; headers: string[] }; footer: string };
  }) => request<{ docx: LibraryFileRef; pdf: LibraryFileRef | null; warnings: string[] }>({
    type: 'export_office_report_template', bot_id: input.botId, title: input.title, revision: input.revision,
    markdown: input.markdown, allowed_origins: input.allowedOrigins ?? [], template: input.template,
  }),
  botLibraryBytes: (botId: string, file: LibraryFileRef) => invoke<ArrayBuffer>('bot_library_bytes', { botId, file }),
  openBotLibraryFile: (botId: string, file: LibraryFileRef) => invoke<void>('open_bot_library_file', { botId, file }),
  /** Abre fuera de omaBOT una copia de un adjunto guardado, sea de quien sea. */
  openAttachment: (id: string) => invoke<void>('open_attachment', { id }),
  attachmentBytes: (id: string) => invoke<ArrayBuffer>('attachment_bytes', { id }),
  /** Plan B del pegado en Wayland: sube la imagen del portapapeles (`wl-paste`), si la hay. */
  pasteClipboardImage: () => invoke<Attachment | null>('paste_clipboard_image'),

  createBot: async (spec: BotSpec) => (await request<{ bot: Bot }>({ type: 'create_bot', ...spec })).bot,
  /** Valida y conserva en el daemon una propuesta pendiente de confirmación. */
  prepareMinutes: (draft: MinutesDraft) => request<{ proposal_id: string }>({ type: 'import_minutes', ...draft }),
  /** Confirma una propuesta que el daemon ya guardó y validó. */
  confirmMinutes: (proposalId: string) => request<{
    tasks: Task[];
    created: Task[];
    changes: { task: Task; title: string; previous_title?: string; description?: string; previous_description?: string }[];
    already_imported: boolean;
  }>({ type: 'confirm_minutes_import', proposal_id: proposalId }),
  updateBot: async (id: string, spec: BotSpec) =>
    (await request<{ bot: Bot }>({ type: 'update_bot', id, ...spec })).bot,
  updateBotChecked: async (id: string, expected: Bot, spec: BotSpec) =>
    (await request<{ bot: Bot }>({ type: 'update_bot_checked', id, expected, ...spec })).bot,
  updateBotComposite: async (id: string, expected: Bot, spec: BotSpec, files: { expected_soul: { exists: boolean; content: string }; expected_agents: { exists: boolean; content: string }; new_soul: string; new_agents: string }) =>
    (await request<{ bot: Bot }>({ type: 'update_bot_composite', id, expected, ...spec, ...files })).bot,
  dismissOnboarding: (botId: string) => request({ type: 'dismiss_onboarding', bot_id: botId }),
  /** Retira un bot. Si es el principal, `newFront` es quien pasa a serlo (obligatorio). */
  deleteBot: (id: string, newFront?: string) => request({ type: 'delete_bot', id, new_front: newFront }),
  /** Cambia de bot principal; con `grantCoordination` le da también la capacidad de coordinar. */
  setFront: async (botId: string, grantCoordination = false) =>
    (await request<{ bot: Bot }>({ type: 'set_front', bot_id: botId, grant_coordination: grantCoordination })).bot,
  /** SOUL.md, AGENTS.md y MEMORY.md del bot, leídos de disco. */
  getBotFiles: async (botId: string) =>
    (await request<{ files: IdentityFile[] }>({ type: 'get_bot_files', bot_id: botId })).files,
  getBotEditSnapshot: (botId: string) =>
    request<{ files: IdentityFile[]; bot?: Bot }>({ type: 'get_bot_files', bot_id: botId }),
  putBotFile: async (botId: string, name: string, content: string) =>
    (await request<{ file: IdentityFile }>({ type: 'put_bot_file', bot_id: botId, name, content })).file,
  /** USER.md: quién es la persona, común a todos los bots. */
  getUserFile: async () => (await request<{ file: IdentityFile }>({ type: 'get_user_file' })).file,
  putUserFile: async (content: string) =>
    (await request<{ file: IdentityFile }>({ type: 'put_user_file', content })).file,

  /** Propuestas de los bots para USER.md: las pendientes (o todas con `all`). */
  listProfileProposals: async (all = false) =>
    (await request<{ proposals: ProfileProposal[] }>({ type: 'list_profile_proposals', all })).proposals,
  /** Acepta una propuesta: añade su texto (o `editedText`) al final de USER.md. */
  acceptProfileProposal: (id: string, editedText?: string) =>
    request<{ proposal: ProfileProposal; file: IdentityFile }>({
      type: 'accept_profile_proposal',
      id,
      edited_text: editedText,
    }),
  rejectProfileProposal: async (id: string) =>
    (await request<{ proposal: ProfileProposal }>({ type: 'reject_profile_proposal', id })).proposal,

  /** Parte diario (#356): el último, su texto y la configuración. */
  usage: async (range: UsageRange, group_by: UsageGroup) =>
    (await request<{ report: UsageReport }>({ type: 'usage', range, group_by })).report,
  lastUsage: async (bot_id: string, channel_id?: string) =>
    (await request<{ usage?: UsageRecord }>({ type: 'last_usage', bot_id, channel_id })).usage ?? null,
  setUsageBudgets: async (budgets: UsageBudget[]) =>
    (await request<{ budgets: UsageBudget[] }>({ type: 'set_usage_budgets', budgets })).budgets,
  getBrief: () => request<{ brief?: Brief; text?: string; config: BriefConfig }>({ type: 'get_brief' }),
  /** Partes publicados, del más nuevo al más antiguo. */
  listBriefs: async (limit?: number) => (await request<{ briefs: Brief[] }>({ type: 'list_briefs', limit })).briefs,
  setBriefConfig: (config: BriefConfig) =>
    request<{ brief?: Brief; text?: string; config: BriefConfig }>({ type: 'set_brief_config', config }),
  /** El parte ya (o el de hoy, puesto al día). */
  runBrief: () => request<{ brief?: Brief; text?: string; config: BriefConfig }>({ type: 'run_brief' }),

  /** Rondas de un bot (#219). */
  getRound: async (botId: string) => (await request<{ round: RoundInfo }>({ type: 'get_round', bot_id: botId })).round,
  /** Cambia sus rondas; `watch` reescribe su RONDA.md (sin él, se queda como está). */
  /** Con `watchBase` (la `watch_version` leída), `conflict` si RONDA.md cambió entre medias. */
  setRound: async (botId: string, config: RoundConfig, watch?: string, watchBase?: string) =>
    (await request<{ round: RoundInfo }>({ type: 'set_round', bot_id: botId, config, watch, watch_base: watchBase }))
      .round,
  /** Motores de respaldo de un bot (#40). */
  getFallback: async (botId: string) =>
    (await request<{ fallback: FallbackConfig }>({ type: 'get_fallback', bot_id: botId })).fallback,
  setFallback: async (botId: string, fallback: FallbackConfig) =>
    (await request<{ fallback: FallbackConfig }>({ type: 'set_fallback', bot_id: botId, fallback })).fallback,
  getInjectionMode: async (botId: string) =>
    (await request<{ mode: InjectionMode }>({ type: 'get_injection_mode', bot_id: botId })).mode,
  setInjectionMode: async (botId: string, mode: InjectionMode) =>
    (await request<{ mode: InjectionMode }>({ type: 'set_injection_mode', bot_id: botId, mode })).mode,
  /** Sale de ronda ya (turno de solo lectura). */
  runRound: (botId: string) => request<{ round: RoundInfo; turn_id: string }>({ type: 'run_round', bot_id: botId }),
  /** Sugerencias de los bots: las pendientes (o todas con `all`). */
  listSuggestions: async (all = false) =>
    (await request<{ suggestions: Suggestion[] }>({ type: 'list_suggestions', all })).suggestions,
  learnSkill: async (source: SkillLesson) =>
    (await request<{ suggestion: Suggestion }>({ type: 'learn_skill', source })).suggestion,
  acceptSuggestion: async (id: string) =>
    (await request<{ suggestion: Suggestion }>({ type: 'accept_suggestion', id })).suggestion,
  rejectSuggestion: async (id: string) =>
    (await request<{ suggestion: Suggestion }>({ type: 'reject_suggestion', id })).suggestion,

  /** Borradores de lo que un bot publicaría con tu cuenta (#346). */
  listDrafts: async (all = false) => (await request<{ drafts: Draft[] }>({ type: 'list_drafts', all })).drafts,
  /** Envía un borrador con el título y el texto revisados: se publica exactamente eso. */
  sendDraft: async (id: string, title: string, body: string) =>
    (await request<{ draft: Draft }>({ type: 'send_draft', id, title, body })).draft,
  discardDraft: async (id: string) => (await request<{ draft: Draft }>({ type: 'discard_draft', id })).draft,

  /** Skills de la biblioteca (#190); con `botId`, sus activas marcadas. */
  listSkills: async (botId?: string) =>
    (await request<{ skills: SkillInfo[] }>({ type: 'list_skills', ...(botId ? { bot_id: botId } : {}) })).skills,
  getSkill: async (name: string, file?: string) =>
    (await request<{ skill: SkillDetail }>({ type: 'get_skill', name, ...(file ? { file } : {}) })).skill,
  createSkill: async (name: string, description: string, body: string, overwrite = false) =>
    (await request<{ skill: SkillDetail }>({ type: 'create_skill', name, description, body, overwrite })).skill,
  /** Copia a la biblioteca una carpeta con SKILL.md (ruta absoluta en la máquina del daemon). */
  importSkill: async (path: string, name?: string, overwrite = false) =>
    (await request<{ skill: SkillDetail }>({ type: 'import_skill', path, ...(name ? { name } : {}), overwrite })).skill,
  deleteSkill: (name: string) => request<void>({ type: 'delete_skill', name }),
  setBotSkills: async (botId: string, skills: string[]) =>
    (await request<{ skills: SkillInfo[] }>({ type: 'set_bot_skills', bot_id: botId, skills })).skills,

  /** Propuestas de cambio de configuración entre bots (`bot_update`): pendientes o todas. */
  listBotProposals: async (all = false, bot_id?: string) =>
    (await request<{ proposals: BotProposal[] }>({ type: 'list_bot_proposals', all, bot_id })).proposals,
  draftBotEdit: (bot_id: string, request_id: string, phrase: string, expected_engine: string) =>
    request<import('./bot-edit').EditDraft>({ type: 'draft_bot_edit', bot_id, request_id, phrase, expected_engine }),
  proposeBotEdit: (bot_id: string, request_id: string, edit: import('./bot-edit').BotEdit) =>
    request<{ proposal: BotProposal }>({ type: 'propose_bot_edit', bot_id, request_id, edit }),
  acceptBotEdit: (id: string) =>
    request<{ proposal: BotProposal; bot: Bot }>({ type: 'accept_bot_edit', id }),
  /** Acepta una propuesta: se aplica y queda como versión. */
  acceptBotProposal: (id: string) =>
    request<{ proposal: BotProposal; bot: Bot }>({ type: 'accept_bot_proposal', id }),
  rejectBotProposal: async (id: string) =>
    (await request<{ proposal: BotProposal }>({ type: 'reject_bot_proposal', id })).proposal,
  /** Historial de configuración de un bot, de la versión más nueva a la más antigua. */
  listBotVersions: async (botId: string) =>
    (await request<{ versions: BotVersion[] }>({ type: 'list_bot_versions', bot_id: botId })).versions,
  /** Vuelve a la configuración de una versión (crea otra). */
  revertBot: (botId: string, version: number) =>
    request<{ bot: Bot; version: BotVersion }>({ type: 'revert_bot', bot_id: botId, version }),

  /** Memoria del bot (entradas de su MEMORY.md). Cada cambio devuelve la memoria entera. */
  listMemory: async (botId: string) =>
    (await request<{ memory: BotMemory }>({ type: 'list_memory', bot_id: botId })).memory,
  addMemory: async (botId: string, text: string, until?: string) =>
    (await request<{ memory: BotMemory }>({ type: 'add_memory', bot_id: botId, text, ...(until ? { until } : {}) }))
      .memory,
  /** Fija o suelta una entrada; con `until`, cambia su caducidad (`''` la quita). */
  pinMemory: async (botId: string, id: string, pinned: boolean, until?: string) =>
    (
      await request<{ memory: BotMemory }>({
        type: 'pin_memory',
        bot_id: botId,
        id,
        pinned,
        ...(until !== undefined ? { until } : {}),
      })
    ).memory,
  /** Deshace el último cambio automático de la memoria (ordenado o caducadas). */
  undoMemory: async (botId: string) =>
    (await request<{ memory: BotMemory }>({ type: 'undo_memory', bot_id: botId })).memory,
  getMemoryTidy: async (botId: string) =>
    (await request<{ tidy: MemoryTidyInfo }>({ type: 'get_memory_tidy', bot_id: botId })).tidy,
  setMemoryTidy: async (botId: string, config: MemoryTidyConfig) =>
    (await request<{ tidy: MemoryTidyInfo }>({ type: 'set_memory_tidy', bot_id: botId, config })).tidy,
  /** Ordena ya: el resultado llega en `memory_tidy_changed` y la propuesta, como sugerencia. */
  runMemoryTidy: async (botId: string) =>
    (await request<{ tidy: MemoryTidyInfo }>({ type: 'run_memory_tidy', bot_id: botId })).tidy,
  updateMemory: async (botId: string, id: string, text: string) =>
    (await request<{ memory: BotMemory }>({ type: 'update_memory', bot_id: botId, id, text })).memory,
  forgetMemory: async (botId: string, id: string) =>
    (await request<{ memory: BotMemory }>({ type: 'forget_memory', bot_id: botId, id })).memory,
  clearMemory: async (botId: string) =>
    (await request<{ memory: BotMemory }>({ type: 'clear_memory', bot_id: botId })).memory,

  /** Catálogo de plantillas de bots, en el orden de la galería. */
  listTemplates: () =>
    request<{ templates: BotTemplate[]; groups: TemplateGroup[]; review_rules?: ReviewRuleSet[] }>({
      type: 'list_templates',
    }),

  createChannel: async (spec: ChannelSpec) =>
    (await request<{ channel: Channel }>({ type: 'create_channel', ...spec })).channel,
  /** Cambia un canal: lo que no venga se queda como está; `''` borra descripción, carpeta o instrucciones. */
  updateChannel: async (
    channel: string,
    changes: {
      name?: string;
      description?: string;
      members?: string[];
      instructions?: string;
      workdir?: string;
      reply_mode?: ReplyMode;
      max_bot_replies?: number;
    },
  ) => (await request<{ channel: Channel }>({ type: 'update_channel', channel, ...changes })).channel,
  archiveChannel: async (channel: string, archived = true) =>
    (await request<{ channel: Channel }>({ type: 'archive_channel', channel, archived })).channel,
  /** El canal y su CHANNEL.md, leído de disco. */
  getChannel: (channel: string) =>
    request<{ channel: Channel; instructions: IdentityFile }>({ type: 'get_channel', channel }),

  listEngines: (refresh = false) => request<EngineCatalog>({ type: 'list_engines', refresh }),
  /** `apiKey`: nueva clave (va al llavero de omabotd); `clearApiKey`: borrarla. */
  setEngineConfig: async (engineId: string, baseUrl: string | undefined, apiKey?: string, clearApiKey = false) =>
    (
      await request<{ engine: EngineEntry }>({
        type: 'set_engine_config',
        engine_id: engineId,
        base_url: baseUrl || undefined,
        api_key: apiKey || undefined,
        clear_api_key: clearApiKey,
      })
    ).engine,
  saveGuideEngineKey: async (engineId: string, baseUrl: string | undefined, apiKey: string, attemptId: string) =>
    (await invoke<{ engine: EngineEntry }>('request_structured', {
      req: { type: 'set_engine_config', engine_id: engineId, base_url: baseUrl || undefined, api_key: apiKey, clear_api_key: false, attempt_id: attemptId },
    })).engine,
  checkGuideEngineKeySave: (engineId: string, attemptId: string) =>
    invoke<{ type: 'engine'; engine: EngineEntry } | { type: 'done' }>('request_structured', {
      req: { type: 'check_engine_key_save', engine_id: engineId, attempt_id: attemptId },
    }),
  testEngine: async (engineId: string) =>
    (await request<{ result: ConnectionTest }>({ type: 'test_engine', engine_id: engineId })).result,

  vaultList: () =>
    request<{ entries: VaultEntry[] }>({ type: 'vault_list' }).then((r) => r.entries),
  vaultSave: (site: string, command: VaultCommand, username: string, password: string) =>
    request<{ entries: VaultEntry[] }>({ type: 'vault_save', site, command, username, password }).then((r) => r.entries),
  vaultRemove: (site: string) =>
    request<{ entries: VaultEntry[] }>({ type: 'vault_remove', site }).then((r) => r.entries),
  vaultGrant: (site: string, botId: string, allow: boolean) =>
    request<{ entries: VaultEntry[] }>({ type: 'vault_grant', site, bot_id: botId, allow }).then((r) => r.entries),
  listPlugins: async () => (await request<{ plugins: Plugin[] }>({ type: 'list_plugins' })).plugins,
  savePlugin: async (p: {
    id?: string;
    kind: PluginKind;
    display_name: string;
    enabled: boolean;
    config: PluginConfig;
    token?: string;
    clear_token?: boolean;
  }) => (await request<{ plugin: Plugin }>({ type: 'save_plugin', ...p, token: p.token || undefined })).plugin,
  saveGuideForge: (p: {
    kind: PluginKind; display_name: string; enabled: boolean; config: PluginConfig; token?: string;
  }) => invoke<Plugin | null>('save_guide_forge', { req: { type: 'save_plugin', ...p } }),
  deletePlugin: (id: string) => request({ type: 'delete_plugin', id }),
  testPlugin: async (id: string) =>
    (await request<{ result: ConnectionTest }>({ type: 'test_plugin', id })).result,

  /** Preguntas de los bots pendientes de respuesta. */
  listQuestions: async () => (await request<{ questions: Question[] }>({ type: 'list_questions' })).questions,
  /** Con `grant`, «permitir para esta sesión» (`ttl_s` en segundos; sin él, hasta reiniciar)
   * o, con `always`, «Siempre» (regla `allow` en la configuración del bot). */
  answerQuestion: async (id: string, answer: string, grant?: GrantRequest) =>
    decisions.run([questionKey(id)], async () =>
      (await request<{ question: Question }>({ type: 'answer_question', id, answer, grant })).question),
  /** Oferta de «Permitir para esta tarea», calculada para esta pregunta pendiente. */
  getTaskGrantOffer: async (id: string) =>
    (await request<{ offer?: TaskGrantOffer }>({ type: 'get_task_grant_offer', id })).offer ?? null,
  /** Responde y concede para la tarea que verifica el daemon; una respuesta fallida no contesta. */
  answerQuestionForTask: async (id: string, answer: string) =>
    decisions.run([questionKey(id)], async () =>
      (await request<{ question: Question }>({ type: 'answer_question_for_task', id, answer })).question),
  /** Responde un formulario (#380) campo a campo; lo que falta vale su valor por defecto. */
  answerForm: async (id: string, values: FormValues) =>
    decisions.run([questionKey(id)], async () =>
      (await request<{ question: Question }>({ type: 'answer_form', id, values })).question),
  /** «Aprobar las N» / «Denegar las N» (#345): la misma respuesta para aprobaciones iguales.
   * El daemon solo deja aprobar en grupo las que lo admiten (`explain.groupable`). */
  answerQuestions: async (ids: string[], answer: string) =>
    decisions.run(ids.map(questionKey), async () =>
      (await request<{ questions: Question[] }>({ type: 'answer_questions', ids, answer, skip_stale: true })).questions),
  /** Da el valor de una petición de secreto (#340): va directo al llavero del daemon. */
  /** Estado de las pasarelas de chat (#137). */
  openAiApiStatus: async () =>
    (await request<{ status: OpenAiApiStatus }>({ type: 'openai_api_status' })).status,
  configureOpenAiApi: async (enabled: boolean, port?: number) =>
    (await request<{ status: OpenAiApiStatus }>({ type: 'openai_api_configure', enabled, port })).status,
  openAiApiToken: async () =>
    (await request<{ token: string }>({ type: 'openai_api_token' })).token,
  gatewayStatus: async () => (await request<{ gateways: GatewayStatus[] }>({ type: 'gateway_status' })).gateways,
  /** Configura una pasarela: el token va al llavero (y el daemon lo comprueba). */
  configureGateway: async (
    gateway: GatewayKind,
    opts: { token?: string; enabled?: boolean; dm_only?: boolean; mentions_only?: boolean },
  ) => (await request<{ gateway: GatewayStatus }>({ type: 'gateway_configure', gateway, ...opts })).gateway,
  /** Código de emparejamiento nuevo (vale una hora). */
  pairGateway: (gateway: GatewayKind) =>
    request<{ gateway: GatewayKind; code: string; expires_at_ms: number }>({ type: 'gateway_pair', gateway }),
  unpairGateway: async (gateway: GatewayKind, chatId: string) =>
    (await request<{ gateway: GatewayStatus }>({ type: 'gateway_unpair', gateway, chat_id: chatId })).gateway,
  setGatewayChatBrief: async (gateway: GatewayKind, chatId: string, brief: boolean) =>
    (await request<{ gateway: GatewayStatus }>({ type: 'gateway_update_chat', gateway, chat_id: chatId, brief }))
      .gateway,
  /** Quita la pasarela: token fuera del llavero y chats olvidados. */
  removeGateway: async (gateway: GatewayKind) =>
    (await request<{ gateway: GatewayStatus }>({ type: 'gateway_remove', gateway })).gateway,
  provideSecret: async (questionId: string, value: string) =>
    decisions.run([questionKey(questionId)], async () =>
      (await request<{ question: Question }>({ type: 'provide_secret', question_id: questionId, value })).question),
  /** Secretos guardados de un bot (nombres y para qué; nunca valores). */
  listBotSecrets: async (botId: string) =>
    (await request<{ secrets: BotSecret[] }>({ type: 'list_bot_secrets', bot_id: botId })).secrets,
  /** Revoca un secreto: lo borra del llavero. Devuelve los que quedan. */
  revokeBotSecret: async (botId: string, name: string) =>
    (await request<{ secrets: BotSecret[] }>({ type: 'revoke_bot_secret', bot_id: botId, name })).secrets,
  /** Pregunta lateral (#362): turno aparte que no entra en la conversación del bot. La
   * respuesta llega con el evento `side_answer` y este `id`. */
  sideQuestion: (botId: string, question: string) =>
    request<{ id: string; bot_id: string }>({ type: 'side_question', bot_id: botId, question }),
  /** Reintenta un turno que terminó sin respuesta (#360): `messageId` es el de su aviso. */
  retryTurn: (messageId: string) =>
    request<{ bot_id: string; channel_id: string; reply_id: string }>({ type: 'retry_turn', message_id: messageId }),
  /** Nueva conversación con un bot (#378): olvida la sesión de su motor en ese canal (sin
   * canal, el suyo) y deja un separador. Conserva el historial, la memoria y las rutinas. */
  newConversation: (botId: string, channelId?: string) =>
    request<{ bot_id: string; channel_id: string; message: unknown }>({
      type: 'new_conversation',
      bot_id: botId,
      ...(channelId ? { channel_id: channelId } : {}),
    }),
  compactionThreshold: async (botId: string) =>
    (await request<{ percent: number }>({ type: 'get_compaction_threshold', bot_id: botId })).percent,
  setCompactionThreshold: async (botId: string, percent: number) =>
    (await request<{ percent: number }>({ type: 'set_compaction_threshold', bot_id: botId, percent })).percent,
  compactContext: (botId: string, channelId: string) =>
    request({ type: 'compact_context', bot_id: botId, channel_id: channelId }),
  undoCompaction: (botId: string, messageId: string) =>
    request({ type: 'undo_compaction', bot_id: botId, message_id: messageId }),
  /** Concesiones «permitir para esta sesión» vigentes. */
  listGrants: async () => (await request<{ grants: Grant[] }>({ type: 'list_grants' })).grants,
  revokeGrant: async (id: string) => (await request<{ grants: Grant[] }>({ type: 'revoke_grant', id })).grants,
  getUtilityModels: () =>
    request<{ settings: import('./types').UtilityModels }>({ type: 'get_utility_models' }).then((r) => r.settings),
  setUtilityModel: (usage: import('./types').UtilityUse, choice: import('./types').UtilityChoice) =>
    request<{ settings: import('./types').UtilityModels }>({ type: 'set_utility_model', usage, choice }).then((r) => r.settings),
  testUtilityModel: (usage: import('./types').UtilityUse) =>
    request<import('./types').UtilityModelTest>({ type: 'test_utility_model', usage }),
  /** Propone un bot a partir de una frase (#1605). No crea ni concede nada. Falla con `CredentialError` y `message`. */
  draftBot: async (requestId: string, wish: import('./types').BotDraftRequest) =>
    (await invoke<{ outcome: import('./types').BotDraftOutcome }>('request_structured', { req: { type: 'draft_bot', request_id: requestId, ...wish } })).outcome,
  /** Agentes diseñados en un chat (#1771). */
  listBotDesigns: async (channelId: string) =>
    (await request<{ designs: import('./types').BotDesign[] }>({ type: 'list_bot_designs', channel_id: channelId })).designs,
  /** Lo crea una sola vez: repetirlo devuelve el mismo agente. */
  createDesignedBot: async (designId: string, spec: BotSpec) =>
    (await request<{ bot: Bot }>({ type: 'create_designed_bot', design_id: designId, spec })).bot,
  cancelBotDraft: (requestId: string) => request<unknown>({ type: 'cancel_bot_draft', request_id: requestId }),
  getApprovalDescription: () =>
    request<import('./types').ApprovalDescriptionStatus>({ type: 'get_approval_description' }),
  setApprovalDescription: (enabled: boolean) =>
    request<import('./types').ApprovalDescriptionStatus>({ type: 'set_approval_description', enabled }),
  approvalReview: (botId: string) =>
    request<ApprovalReviewStatus>({ type: 'get_approval_review', bot_id: botId }),
  approvalStats: () => request<{ days: import('./types').DailyApprovalStats[] }>({ type: 'get_approval_stats' }),
  setApprovalReview: (botId: string, enabled: boolean) =>
    request<ApprovalReviewStatus>({ type: 'set_approval_review', bot_id: botId, enabled }),
  permissionMode: (botId?: string) =>
    request<PermissionModeStatus>({ type: 'get_permission_mode', bot_id: botId }),
  setPermissionMode: (botId: string | undefined, mode: PermissionMode | undefined) =>
    request<PermissionModeStatus>({ type: 'set_permission_mode', bot_id: botId, mode }),
  askNextAutomaticPermission: (entryId: number) =>
    request({ type: 'ask_next_automatic_permission', entry_id: entryId }),
  /** Reglas de permisos de un bot, en orden, y las que Claude Code tiene permitidas de antemano. */
  listPermissionRules: (botId: string) =>
    request<{ rules: PermissionRule[]; claude_allowed_tools?: string[] }>({
      type: 'list_permission_rules',
      bot_id: botId,
    }),
  applyDeveloperPermissionRules: (botId: string) =>
    request<{ rules: PermissionRule[]; claude_allowed_tools?: string[] }>(developerRulesRequest(botId)),
  /** Sustituye la lista entera de reglas (queda como versión de la configuración). */
  setPermissionRules: (botId: string, rules: PermissionRule[]) =>
    request<{ rules: PermissionRule[]; claude_allowed_tools?: string[] }>({
      type: 'set_permission_rules',
      bot_id: botId,
      rules,
    }),
  /** Tareas del tablero, de la más reciente a la más antigua. */
  listTasks: async (state?: TaskState) => (await request<{ tasks: Task[] }>({ type: 'list_tasks', state })).tasks,
  cancelUnassignedTask: (taskId: string) =>
    request<{ task: Task }>({ type: 'cancel_unassigned_task', task_id: taskId }).then((r) => r.task),
  assignUnassignedTask: (taskId: string, botId: string, expectedUpdatedAtMs: number) =>
    request<{ task: Task }>({
      type: 'assign_unassigned_task', task_id: taskId, bot_id: botId,
      expected_updated_at_ms: expectedUpdatedAtMs,
    }).then((r) => r.task),
  /** Intentos de una tarea, del primero al último, con el informe de cada bot. */
  listDispatches: async (taskId: string) =>
    (await request<{ dispatches: Dispatch[] }>({ type: 'list_dispatches', task_id: taskId })).dispatches,
  /** Dónde está el bot de cada tarea abierta y desde cuándo. */
  listTaskBots: async () => (await request<{ tasks: TaskBot[] }>({ type: 'list_task_bots' })).tasks,
  taskGoal: async (taskId: string) =>
    (await request<{ goal: TaskGoal | null }>({ type: 'get_task_goal', task_id: taskId })).goal,
  startTaskGoal: async (taskId: string, spec: GoalSpec) =>
    (await request<{ goal: TaskGoal }>({ type: 'start_task_goal', task_id: taskId, spec })).goal,
  /** Línea de tiempo de un bot: las últimas `limit` entradas anteriores a `before`. */
  botTimeline: (botId: string, limit = 100, before?: number) =>
    request<TimelinePage>({ type: 'bot_timeline', bot_id: botId, limit, before }),
  /** Línea de tiempo de una tarea (lo que hicieron los bots con ella y sus cambios). */
  taskTimeline: (taskId: string, limit = 100, before?: number) =>
    request<TimelinePage>({ type: 'task_timeline', task_id: taskId, limit, before }),
  /** Rutas que Git ve en el árbol de trabajo de una tarea. */
  taskWorktreeFiles: (taskId: string) =>
    request<{ paths: string[]; truncated: boolean }>({ type: 'task_worktree_files', task_id: taskId }),
  /** Lee un documento Markdown en la carpeta de la tarea; el daemon valida la ruta. */
  taskMarkdown: (taskId: string, channelId: string, path: string) =>
    request<{ path: string; content: string }>({ type: 'task_markdown', task_id: taskId, channel_id: channelId, path }),
  /** Guarda una revisión si el hash leído sigue vigente; conserva el borrador ante conflicto. */
  saveTaskMarkdown: (taskId: string, channelId: string, path: string, content: string, expectedHash?: string) =>
    request<{ path: string; content_hash: string }>({ type: 'save_task_markdown', task_id: taskId, channel_id: channelId, path, content, expected_hash: expectedHash }),
  /** Puntos previos a los turnos de escritura de la tarea. */
  checkpoints: async (taskId: string) => (await request<{ checkpoints: Checkpoint[] }>({ type: 'list_checkpoints', task_id: taskId })).checkpoints,
  previewCheckpoint: (taskId: string, checkpointId: string) => request<CheckpointPreview>({ type: 'preview_checkpoint', task_id: taskId, checkpoint_id: checkpointId }),
  restoreCheckpoint: (taskId: string, checkpointId: string, token: string) => request({ type: 'restore_checkpoint', task_id: taskId, checkpoint_id: checkpointId, token }),
  /** Diff del worktree de una tarea contra su base (lo confirmado y lo que no). */
  taskDiff: async (taskId: string) => (await request<{ diff: TaskDiff }>({ type: 'task_diff', task_id: taskId })).diff,
  /** Notas por línea del diff de una tarea, con las desfasadas marcadas. */
  listDiffNotes: async (taskId: string) =>
    (await request<{ notes: DiffNote[] }>({ type: 'list_diff_notes', task_id: taskId })).notes,
  addDiffNote: async (taskId: string, path: string, line: number, side: DiffSide, body: string) =>
    (await request<{ note: DiffNote }>({ type: 'add_diff_note', task_id: taskId, path, line, side, body })).note,
  deleteDiffNote: (id: string) => request({ type: 'delete_diff_note', id }),
  /** Manda las pendientes al bot programador de la tarea en un solo aviso. */
  sendDiffNotes: async (taskId: string, extra?: string) =>
    (await request<{ sent: DiffNotesSent }>({ type: 'send_diff_notes', task_id: taskId, extra })).sent,
  /** Bandeja «Te necesita»: lo pendiente, ordenado, y los no leídos por canal. */
  attention: () =>
    request<{ count: number; items: AttentionItem[]; unread: ChannelUnread[]; snoozes?: ChannelSnooze[] }>({
      type: 'attention',
    }),
  /** «Hecho, quitar» (#537): quita a mano un PR listo de la bandeja para esa cabecera. */
  dismissAttention: (key: string) => request({ type: 'dismiss_attention', key }),
  /** «Limpiar avisos» (#1193): descarta los informativos (no PR listos) y devuelve sus claves para deshacer. */
  clearAttention: async () => (await request<{ type?: string; keys?: string[] }>({ type: 'clear_attention' })).keys ?? [],
  /** «Deshacer» de la limpieza: quita solo las marcas de esas claves. */
  restoreAttention: (keys: string[]) => request({ type: 'restore_attention', keys }),
  /** Marca un canal como leído (hasta `messageId` o el último), para todos los clientes. */
  markRead: async (channel: string, messageId?: string) =>
    (await request<{ unread: ChannelUnread }>({ type: 'mark_read', channel, message_id: messageId })).unread,
  acceptRoutineProposal: (id: string) => request({ type: 'accept_routine_proposal', id }),
  rejectRoutineProposal: (id: string) => request({ type: 'reject_routine_proposal', id }),
  /** Aviso de escritorio (notify-send → mako). `key`: el elemento de la bandeja si no hay canal. */
  notify: (title: string, body: string, key: string, urgency: 'low' | 'normal' | 'critical' = 'normal', channelId?: string) =>
    invoke<void>('notify', { title, body, key, urgency, channelId }),
  /** Cómo está el PR de una tarea para fusionarlo: cabecera, CI, resumen y aprobaciones. */
  mergeReadiness: async (taskId: string) =>
    (await request<{ readiness: MergeReadiness }>({ type: 'merge_readiness', task_id: taskId })).readiness,
  /** La persona aprueba el merge en la cabecera `headSha`; el daemon la vuelve a comprobar. */
  approveMerge: async (taskId: string, headSha: string) =>
    decisions.run([`merge:${taskId}`], async () =>
      (await request<{ approval: MergeApproval }>({ type: 'approve_merge', task_id: taskId, head_sha: headSha })).approval),
  /** Chat rápido (#94): el texto que dejó un enlace `prompt`, una vez. */
  quickTake: () => invoke<Prefill | null>('quick_take'),
  /** Esconde el chat rápido. */
  quickHide: () => invoke<void>('quick_hide'),
  /** «Abrir en la app»: esconde el chat rápido y abre la conversación con ese bot. */
  quickOpenInApp: (bot?: string) => invoke<void>('quick_open_in_app', { bot }),
  /** Enlace `omabot://` de bot, canal o tarea pendiente para la ventana principal, una vez. */
  takeLink: () => invoke<AppLink | null>('take_link'),
  /** Abre una URL http(s) (issue o PR de la forja) en el navegador. */
  openUrl: (url: string) => invoke<void>('open_url', { url }),
  /** Abre la sesión del bot en la terminal por defecto (`omabot terminal`, #313). */
  openTerminal: (botId: string, channel?: string, taskId?: string) =>
    invoke<void>('open_terminal', { botId, channel, taskId }),
  /** Búsqueda de texto completo (#129) en mensajes, memoria, tareas y rutinas. */
  search: (query: string, scope: SearchScope = 'all', limit?: number, channel?: string) =>
    request<{ hits: SearchHit[]; took_ms: number }>({ type: 'search', query, scope, limit, channel }),
  /** Mensajes alrededor de uno (para saltar a un resultado), con su canal. */
  listMessagesAround: (messageId: string, before?: number) =>
    request<{ channel_id: string; messages: Message[] }>({
      type: 'list_messages_around',
      message_id: messageId,
      before,
    }),
  ...createRoutineApi(request),
  listRoutineRuns: async (id: string) =>
    (await request<{ runs: RoutineRun[] }>({ type: 'list_routine_runs', id })).runs,
  setRoutineEnabled: (id: string, enabled: boolean) =>
    decisions.run([`routine:${id}`], async () =>
      (await request<{ routine: Routine }>({ type: 'set_routine_enabled', id, enabled })).routine),
  /** Para a un bot (o a todos) en cascada (#358). */
  stop: async (botId: string | null) =>
    (await request<{ stop: StopSummary }>(botId ? { type: 'stop', bot_id: botId } : { type: 'stop', all: true })).stop,
  /** Reanuda las rutinas y las rondas en pausa por «parar todo» (#358). */
  resumeScheduler: async () => (await request<{ was_paused: boolean }>({ type: 'resume_scheduler' })).was_paused,
  /** Retoma una tarea parada (#358). */
  checkTaskResume: (taskId: string) => request({ type: 'check_task_resume', task_id: taskId }),
  resumeTask: async (taskId: string) => (await request<{ task: Task }>({ type: 'resume_task', task_id: taskId })).task,
  /** Cancela un turno (#86): con `turn_id`, ese turno (su id es el de su respuesta); con
   * `bot_id`, el turno en curso del bot y los que tenga en cola. Devuelve los cancelados. */
  cancelTurn: async (target: { bot_id?: string; turn_id?: string }) =>
    (await request<{ turn_ids: string[] }>({ type: 'cancel_turn', ...target })).turn_ids,
};

export function onDaemonEvent(cb: (e: DaemonEvent) => void): Promise<UnlistenFn> {
  return listen<DaemonEvent>('omabot:event', (e) => cb(e.payload));
}

export function onConnection(cb: (c: ConnectionInfo) => void): Promise<UnlistenFn> {
  return listen<ConnectionInfo>('omabot:connection', (e) => cb(e.payload));
}

/** Se ha pulsado «Abrir» en un aviso de escritorio: la clave del elemento de la bandeja. */
export function onOpenAttention(cb: (key: string) => void): Promise<UnlistenFn> {
  return listen<string>('omabot:open-attention', (e) => cb(e.payload));
}

/** `false` cuando la ventana está en un workspace oculto de Hyprland. */
export function onVisibility(cb: (visible: boolean) => void): Promise<UnlistenFn> {
  return listen<boolean>('omabot:visibility', (e) => cb(e.payload));
}

/** El chat rápido se acaba de enseñar (`omabot rapido` o un enlace). */
export function onQuickShown(cb: () => void): Promise<UnlistenFn> {
  return listen('omabot:rapido', () => cb());
}

/** Hay un enlace `omabot://` pendiente para la ventana principal (`api.takeLink`). */
export function onLink(cb: () => void): Promise<UnlistenFn> {
  return listen('omabot:link', () => cb());
}
