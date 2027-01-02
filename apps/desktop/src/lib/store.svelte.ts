// Estado de la UI: lo que sabemos del daemon, actualizado con sus eventos en directo.

import { setRunning } from './anim';
import { trackVisibility } from './visibility';
import { nowLine, petActivity } from './pet';
import { HANDOFF_SOON_MS, MORE, handoffCutShort, handoffGoesOn, handoffPhase, handoffSite, isHandoff, oneHandoffPerBot } from './browser-handoff';
import { api, onConnection, onDaemonEvent, onLink, onOpenAttention, onVisibility, type EngineCatalog } from './api';
import { GatewaySync } from './gateway-sync';
import { findBot, findChannel, findTask, LAST_BOT_KEY, type AppLink } from './quick';
import { describeStop } from './stop';
import { ReadPool, TaskSnapshots, latestWorkDispatch, openWithoutPr, rememberSeenResult, taskCounts } from './tasks';
import { applyApprovalExplanation, attentionLoadFailed, reconcileAnswered, NoticeLimiter, loadNotifySettings, noticeFor, noticeable, saveNotifySettings, doneNoticeFor, finishedNoticeable, routineNoticeable, routineNoticeFor, TurnOrigins, type AttentionLoad, type DoneItem, type RoutineItem, type RoutineRunLike, type NotifySettings } from './inbox';
import { mergeCreatedBot } from './team-guide';
import { templates } from './templates.svelte';
import { orderNotices } from './notice-order';
import {
  activeSnoozes,
  compactionNotice,
  loadDrafts,
  loadOutbox,
  mergeChatHistory,
  newClientId,
  nextWake,
  saveComposer,
  settledChat,
  withConversationNotice,
  withDraft,
  type ComposerDraft,
  type KeyValue,
  type PendingSend,
} from './chat';
import type {
  Attachment,
  AttentionItem,
  Bot,
  BotSpec,
  BotState,
  Brief,
  Channel,
  ChannelSnooze,
  ConnectionInfo,
  DaemonEvent,
  MemoryTidyInfo,
  Message,
  Plugin,
  ProfileProposal,
  BotProposal,
  RoundInfo,
  SkillInfo,
  SkillLesson,
  Suggestion,
  Question,
  Grant,
  FormValues,
  GrantRequest,
  QueuedMessage,
  Reaction,
  SendMode,
  Status,
  KeepAwakeStatus,
  PlanStep,
  Task,
  TimelineEntry,
  UsageRecord,
  GatewayStatus,
} from './types';

import type { SettingsPage } from './settings';
import { ChatReplySnapshots, missingActiveReplies, rememberChatDispatch } from './chat-layout';
import { newTurnFailure, requestTurnRetry, turnFailureAnnouncement, type TurnRetry } from './turn-retry';
import { failureReason } from './chat';
import { usageWaitOf, type UsageWait } from './usage-wait';
import type { Dispatch } from './types';
import type { MinutesDraft } from './minutes';

/** Lo que frena la salida de una pantalla con cambios sin guardar. */
export interface ViewHold {
  /** De quién es la ficha; vacío si es un agente que aún no se ha creado. */
  name: string;
  /** ¿Se puede guardar ahora? */
  canSave: boolean;
  /** Mientras se resuelve un guardado no se puede descartar la ficha. */
  inFlight?: boolean;
  blocks: (next: View) => boolean;
  /** Guarda y, si sale bien, va a `next`. */
  save: (next: View) => void;
}

/** Qué ocupa la zona principal: el chat, Ajustes o una vista de trabajo. */
export type View =
  | { kind: 'chat' }
  | { kind: 'team-onboarding' }
  | { kind: 'routines'; botId?: string; routineId?: string }
  /** Abre el editor del agente en una pestaña concreta. */
  /** `design`: agente nuevo desde la propuesta abierta en `designDraft` (#1771). */
  | { kind: 'agent'; botId: string | null; tab?: 'history' | 'memory' | 'files' | 'permissions'; design?: string }
  | { kind: 'channel'; channelId: string | null }
  | { kind: 'settings' | SettingsPage }
  /** Tablero de tareas; `taskId` o `botId`: cuya actividad se ve en el panel. */
  | { kind: 'tasks'; taskId?: string | null; botId?: string | null; tab?: 'merge' | null; focus?: 'result' | null }
  | { kind: 'minutes' }
  /** Bandeja «Te necesita»; `key`: el elemento seleccionado. */
  | { kind: 'inbox'; key?: string | null }
  /** Pendientes de Logseq y borradores locales. */
  | { kind: 'work-inbox' }
  /** Una skill de la biblioteca (#412), desde la búsqueda. */
  | { kind: 'skill'; name: string };

export interface UiMessage {
  id: string;
  channel_id: string;
  /** `null` = humano (o el sistema, si `system`). */
  bot_id: string | null;
  engine?: string;
  model?: string;
  notice_for?: string;
  attempt_id?: string;
  /** Aviso automático del daemon: se pinta como una línea discreta, sin burbuja. */
  system?: boolean;
  /** Aviso de un turno que terminó sin respuesta (#360): se puede reintentar (`retry_turn`). */
  retryable?: boolean;
  text: string;
  created_at_ms: number;
  /** Respuesta que aún está llegando. */
  streaming: boolean;
  /** Respuesta final del bot, que puede servir para «Enséñale». */
  completedReply?: boolean;
  /** Última herramienta usada mientras se generaba. */
  tool?: string;
  /** Plan vivo del turno (#363): el `TodoWrite` del motor, entero cada vez. No se guarda. */
  plan?: PlanStep[];
  error?: string;
  attachments: Attachment[];
  /** Mensaje al que responde (#382). */
  in_reply_to?: string;
  recipient_bot_id?: string;
}

/** `localStorage`, si lo hay (sin él, los borradores viven hasta cerrar la app). */
function storage(): KeyValue | undefined {
  try {
    return globalThis.localStorage;
  } catch {
    return undefined;
  }
}

/** Intentos cuyo «Resultado» ya se ha visto en Tareas (ids, los más recientes al final). */
const SEEN_RESULTS_KEY = 'omabot.seenResults';
function loadSeenResults(): string[] {
  try {
    const value = JSON.parse(storage()?.getItem(SEEN_RESULTS_KEY) ?? '[]');
    return Array.isArray(value) ? value.filter((id): id is string => typeof id === 'string') : [];
  } catch {
    return [];
  }
}

/** Adjunto en el compositor, antes de enviar: se sube en cuanto se añade. */
export interface Draft {
  key: number;
  name: string;
  size: number;
  kind: 'image' | 'file';
  /** URL local de la vista previa (imágenes). */
  preview?: string;
  status: 'uploading' | 'ready' | 'error';
  attachment?: Attachment;
  error?: string;
}

/** Tamaño legible: `245 B`, `12,3 KB`, `4,1 MB`. */
export function humanSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  const s = kb < 1024 ? `${kb.toFixed(1)} KB` : `${(kb / 1024).toFixed(1)} MB`;
  return s.replace('.', ',');
}

const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/bmp', 'image/svg+xml'];

const HISTORY = 200;

function toUi(m: Message): UiMessage {
  return {
    id: m.id,
    channel_id: m.channel_id,
    bot_id: m.author.kind === 'bot' ? m.author.bot_id : null,
    engine: m.engine,
    model: m.model,
    notice_for: m.notice_for,
    system: m.author.kind === 'system',
    // Un aviso del sistema que responde a un mensaje es el de un turno sin respuesta (#360).
    retryable: m.author.kind === 'system' && !!m.in_reply_to
      && !compactionNotice({ system: true, text: m.text }),
    text: m.text,
    created_at_ms: m.created_at_ms,
    streaming: false,
    completedReply: m.author.kind === 'bot' && !!m.in_reply_to,
    attachments: m.attachments ?? [],
    in_reply_to: m.in_reply_to,
    recipient_bot_id: m.recipient_bot_id,
  };
}

/** Pregunta lateral (#362): no entra en la conversación; vive hasta cerrar la tarjeta. */
export interface SideQuestionUi {
  id: string;
  bot_id: string;
  question: string;
  answer?: string;
  error?: string;
}

/** Respeta el orden de la lectura y los cambios por identidad recibidos mientras llegaba. */
function reconcileList<T extends { id: string }>(list: T[], current: T[], touched: Set<string>) {
  const local = new Map(current.map(item => [item.id, item]));
  const listed = new Set(list.map(item => item.id));
  return [
    ...list.flatMap(item => {
      if (!touched.has(item.id)) return [item];
      const now = local.get(item.id);
      return now ? [now] : [];
    }),
    ...current.filter(item => touched.has(item.id) && !listed.has(item.id)),
  ];
}

function sameSend(a: PendingSend, b: PendingSend) {
  return a.channel_id === b.channel_id && a.client_id === b.client_id;
}

class OmabotStore {
  connection = $state<ConnectionInfo>({ state: 'connecting', socket: '' });
  status = $state<Status | null>(null);
  teamLoad = $state<'loading' | 'ready' | 'error'>('loading');
  #bots = $state<Bot[]>([]);
  get bots() { return this.#bots; }
  // La guía comparte aquí tanto lecturas estables como acuses de alta sin evento.
  set bots(list: Bot[]) {
    const before = new Map(this.#bots.map(b => [b.id, b]));
    for (const bot of list) {
      if (before.get(bot.id) !== bot) this.#touchBot(bot.id);
      before.delete(bot.id);
    }
    for (const bot of before.values()) {
      const owner = list.find(b => b.channel_id && b.channel_id === bot.channel_id);
      this.#forgetBot(bot.id, bot.channel_id, owner?.id);
    }
    this.#bots = list;
  }
  states = $state<Record<string, BotState>>({});
  #petActivity = $state<Partial<Record<string, string>>>({});
  #livePlans = $state<Partial<Record<string, { id: string; steps: PlanStep[] }>>>({});
  /** Preguntas laterales de esta sesión de la app, la más nueva al final. */
  sideQuestions = $state<SideQuestionUi[]>([]);
  #earlyAnswers = new Map<string, { answer?: string; error?: string }>();
  channels = $state<Channel[]>([]);
  /** Nombre del canal abierto. */
  current = $state('general');
  /** Mensajes por id de canal, en orden. */
  messages = $state<Record<string, UiMessage[]>>({});
  /** Resultado sintético abierto desde un paquete; solo vive en memoria de esta sesión. */
  packTrial = $state<{ channel_id: string; pack: string; bot: string; request: string; material: string[]; result: string } | null>(null);
  notice = $state<string | null>(null);
  /** Avisos de acciones de chat, por canal; sobreviven al desmontaje de Chat. */
  conversationNotices = $state<Record<string, string>>({});
  /** «Reintentar» pedido por aviso de turno sin respuesta (#360): uno por aviso (turn-retry.ts). */
  turnRetries = $state<Record<string, TurnRetry>>({});
  /** Último turno sin respuesta del chat abierto, para anunciarlo con qué hacer. */
  turnFailure = $state<{ id: string; channel_id: string; text: string } | null>(null);
  /** Turnos que esperan a que se reinicie el límite de uso (usage-wait.ts). */
  usageWaits = $state<Record<string, UsageWait>>({});
  /** Falló un guardado cuyo editor ya se cerró (agentSave.ts). Lo pinta App.svelte en
   * cualquier pantalla y, a diferencia de `notice`, no se borra al reconectar. */
  saveNotice = $state<string | null>(null);
  #view = $state<View>({ kind: 'chat' });
  /** La ficha abierta tiene cambios sin guardar: no se sale de ella sin preguntar (#1668). */
  hold = $state.raw<ViewHold | null>(null);
  /** Pantalla a la que se iba cuando la frenó `hold`. La pregunta la hace CloseQuestion.svelte. */
  pendingView = $state.raw<View | null>(null);
  get view(): View {
    return this.#view;
  }
  set view(next: View) {
    if (this.hold?.blocks(next)) {
      if (this.hold.inFlight) return;
      this.pendingView = next;
      return;
    }
    this.pendingView = null;
    this.#view = next;
  }
  /** Mensaje al que saltar (un resultado de búsqueda): el chat lo enseña y lo resalta. */
  focusMessage = $state<string | null>(null);
  /** Paleta Ctrl+K y hoja de atajos (#130). */
  paletteOpen = $state(false);
  paletteRoutines = $state(false);
  pagesChannel = $state<string | null>(null);
  /** Qué abrir en «Páginas» al llegar: la revisión de una página o el borrador de presentación. */
  pagesTarget: { pageId: string } | 'presentation' | 'contacts' | null = null;
  helpOpen = $state(false);
  engines = $state<EngineCatalog | null>(null);
  enginesLoading = $state(false);
  enginesError = $state<string | null>(null);
  /** Último uso informado por bot y canal (`bot:canal`), para el medidor de contexto (#38). */
  lastUsage = $state<Record<string, UsageRecord | null>>({});
  /** Sube con cada `usage_recorded`: la vista «Uso» se pone al día. */
  usageTick = $state(0);
  /** Último estado de cada pasarela de chat que ha llegado por `gateway_changed` (#137). */
  gateways = $state<Record<string, GatewayStatus>>({});
  /** `gateways` ya tiene la foto de `gateway_status` de esta conexión (#522): sin ella, que
   * no haya errores no significa que no los haya. */
  gatewaysLoaded = $state(false);
  #gatewaySync = new GatewaySync();
  plugins = $state<Plugin[]>([]);
  /** Adjuntos del compositor por id de canal, antes de enviar. */
  drafts = $state<Record<string, Draft[]>>({});
  /** Pegados de captura que siguen pendientes, también por canal, aunque Chat se desmonte. */
  pendingClipboardUploads = $state<Record<string, number>>({});
  /** URL de miniatura por id de adjunto (`blob:`), o `''` si no se pudo cargar. */
  thumbs = $state<Record<string, string>>({});
  #thumbLoading = new Set<string>();
  #draftKey = 0;
  /** Preguntas de los bots pendientes de respuesta (`ask_human`), y las que acaban de
   * caducar (`expired`) hasta que la persona las cierra. */
  questions = $state<Question[]>([]);
  /** Concesiones «permitir para esta sesión» vigentes. */
  grants = $state<Grant[]>([]);
  /** Cola de cada bot ocupado (#357), en orden; la mantiene `queue_changed`. */
  queues = $state<Record<string, QueuedMessage[]>>({});
  /** Tablero de tareas, de la más reciente a la más antigua. */
  tasks = $state<Task[]>([]);
  /** Acta local pendiente de revisión; sobrevive al cambio temporal de vista. */
  minutesDraft = $state<MinutesDraft | null>(null);
  /** Estado de la última lectura del tablero; distingue el vacío de una carga fallida. */
  taskLoadState = $state<'idle' | 'loading' | 'ready' | 'error'>('idle');
  #taskLoadRequest = 0;
  #dispatchGaps = new Map<string, {
    from: string; message: Pick<UiMessage, 'id' | 'text' | 'created_at_ms'>; known: Set<string>; taskId?: string;
  }>();
  chatDispatches = $state<Dispatch[]>([]);
  /** Intentos leídos con `list_dispatches` de las tareas abiertas en Tareas (con su informe). */
  taskDispatches = $state<Record<string, Dispatch[]>>({});
  /** Lecturas confirmadas durante la carga actual, sin confundirlas con la caché anterior. */
  taskDispatchesFresh = $state<Record<string, boolean>>({});
  /** Intentos vistos por evento desde la última conexión. */
  liveDispatchesFresh = $state<Record<string, boolean>>({});
  /** Desde cuándo están en pausa las rutinas y las rondas («parar todo», #358). */
  schedulerPausedSince = $state<number | null>(null);
  /** Inhibidor de suspensión (#386, #412): si omaBOT mantiene despierto el equipo y por qué. */
  keepAwake = $state<KeepAwakeStatus | null>(null);
  /** Propuestas de los bots para USER.md pendientes de revisar («Sobre ti»). */
  profileProposals = $state<ProfileProposal[]>([]);
  /** Propuestas de cambio de configuración entre bots (`bot_update`) pendientes. */
  botProposals = $state<BotProposal[]>([]);
  /** Sugerencias de los bots pendientes (#219): tarjetas que la persona acepta o descarta. */
  suggestions = $state<Suggestion[]>([]);
  learningSkill = $state<string | null>(null);
  /** Partes diarios (#356) por id de su mensaje: el chat los pinta como tarjeta. */
  briefs = $state<Record<string, Brief>>({});
  /** Última información de rondas que ha llegado en vivo, por bot (el editor la vigila). */
  rounds = $state<Record<string, RoundInfo>>({});
  /** Contador por bot que sube cuando cambia su configuración o sus propuestas: el
   * «Historial» del editor lo vigila. */
  botConfigVersion = $state<Record<string, number>>({});
  /** Sube cada vez que se acepta una propuesta (USER.md cambia): «Sobre ti» lo vigila. */
  userFileVersion = $state(0);
  /** Biblioteca de skills (#190), por nombre: para las @menciones del chat. */
  skills = $state<SkillInfo[]>([]);
  /** Sube con cada `skills_changed`: la pestaña «Skills» del editor lo vigila. */
  skillsVersion = $state(0);
  /** Contador por bot que sube con cada `memory_changed`: la pestaña «Memoria» lo vigila. */
  memoryVersion = $state<Record<string, number>>({});
  /** Ordenado de la memoria por bot (#374), según el último `memory_tidy_changed`. */
  memoryTidy = $state<Record<string, MemoryTidyInfo>>({});
  /** Contador por bot que sube con cada `permission_rules_changed`: «Permisos» lo vigila. */
  permissionRulesVersion = $state<Record<string, number>>({});
  /** Sube cuando cambian los secretos guardados de un bot (#340). */
  secretsVersion = $state<Record<string, number>>({});
  /** Sube cada vez que cambian las notas del diff de una tarea (`diff_notes_changed`). */
  diffNotesVersion = $state<Record<string, number>>({});
  /** Sube con cada `merge_changed` de una tarea: la tarjeta «PR listo» se recarga. */
  mergeVersion = $state<Record<string, number>>({});
  /** Quién escucha las entradas de la línea de tiempo en vivo (el panel de actividad). */
  #timelineListeners = new Set<(e: TimelineEntry) => void>();
  /** Lo que se estaba escribiendo en cada chat, por id de canal (#384): sobrevive a cerrar la
   * app (`localStorage`). */
  composerDrafts = $state<Record<string, ComposerDraft>>(loadDrafts(storage(), Date.now()));
  #draftsTimer: ReturnType<typeof setTimeout> | null = null;
  /** Mensajes que aún no ha confirmado omabotd o que fallaron (#384). */
  outbox = $state<PendingSend[]>(loadOutbox(storage()));
  /** Reacciones por id de mensaje o pregunta (#379). */
  reactions = $state<Record<string, Reaction[]>>({});
  /** Chats pospuestos o archivados (#381), comunes a todos los clientes. */
  snoozes = $state<ChannelSnooze[]>([]);
  #wakeTimer: ReturnType<typeof setTimeout> | null = null;
  /** Bandeja «Te necesita» (#83), en el orden del daemon. */
  attention = $state<AttentionItem[]>([]);
  /** Cómo fue la última lectura de la bandeja: sin ella, «Nada pendiente» podría ocultar peticiones. */
  attentionLoad = $state<AttentionLoad>({ kind: 'loading' });
  /**
   * Claves de la bandeja ya respondidas desde esta ventana que una lectura aún no ha quitado: no
   * se vuelven a ofrecer, aunque se cierre y se abra la bandeja con datos antiguos.
   */
  answeredKeys = $state<string[]>([]);

  markAnswered(keys: readonly string[]) {
    this.answeredKeys = [...new Set([...this.answeredKeys, ...keys])];
  }
  /** No leídos por id de canal (comunes a todos los clientes). */
  unread = $state<Record<string, number>>({});
  /** Avisos de escritorio (#93): encendidos y tipos apagados. */
  notify = $state<NotifySettings>(loadNotifySettings());
  /** Claves de la bandeja ya vistas (para avisar solo de lo nuevo); `null` antes de la primera carga. */
  #knownKeys: Set<string> | null = null;
  #attentionTimer: ReturnType<typeof setTimeout> | null = null;
  #attentionLoading = false;
  #attentionAgain = false;
  /** Lecturas de la bandeja empezadas y la última que terminó bien (por su número). */
  #attentionStarted = 0;
  #attentionRead = 0;
  #markTimer: ReturnType<typeof setTimeout> | null = null;
  #limiter = new NoticeLimiter((items) => this.#sendNotice(items));
  /** Fines de turno de los bots: el mismo límite de avisos que la bandeja. */
  #doneLimiter = new NoticeLimiter<DoneItem>((items) => this.#sendDoneNotice(items));
  /** Mensajes programados (rutinas con horario), con el mismo límite. */
  #routineLimiter = new NoticeLimiter<RoutineItem>((items) => this.#sendRoutineNotice(items));
  #turnOrigins = new TurnOrigins();
  /** La ventana está a la vista (Hyprland) y la pestaña no está oculta. */
  visible = $state(true);

  /** Interlocutor principal: el que atiende #general. */
  front = $derived(this.bots.find((b) => b.is_front));
  team = $derived(this.bots.filter((b) => !b.is_front));
  channel = $derived(this.channels.find((c) => c.name === this.current));

  setConversationNotice(channelId: string | undefined, message: string | null) {
    this.conversationNotices = withConversationNotice(this.conversationNotices, channelId, message);
  }

  /** Canales públicos (los directos se abren desde el equipo). */
  publicChannels = $derived(this.channels.filter((c) => !c.bot_id));
  thread = $derived(this.channel ? orderNotices(this.messages[this.channel.id] ?? []) : []);
  /** Adjuntos pendientes de enviar en el canal abierto. */
  channelDrafts = $derived(this.channel ? (this.drafts[this.channel.id] ?? []) : []);
  /** Lo que espera turno en el canal abierto (#357), bot a bot y en orden. */
  channelQueue = $derived(
    this.channel
      ? Object.values(this.queues)
          .flat()
          .filter((q) => q.channel_id === this.channel!.id)
      : [],
  );
  /** Envíos del canal abierto que omabotd aún no ha confirmado, o que fallaron. */
  channelOutbox = $derived(this.channel ? this.outbox.filter((p) => p.channel_id === this.channel!.id) : []);
  /** Algún adjunto del canal abierto se está subiendo todavía. */
  uploading = $derived(this.channelDrafts.some((d) => d.status === 'uploading'));
  /** Preguntas pendientes que se muestran en el canal abierto. */
  channelQuestions = $derived(
    oneHandoffPerBot(this.questions.filter((q) => {
      if (q.audience === 'coordinator') return false; // La responde el principal, no la persona.
      const where = q.channel_id ?? this.botById(q.bot_id)?.channel_id;
      return !!this.channel && where === this.channel.id;
    })),
  );
  /** Lo que espera una decisión y no es una pregunta (esas ya tienen su tarjeta en el chat): propuestas,
   * sugerencias y PR listos del bot de este chat. Los borradores siguen en la bandeja: allí se editan, y
   * cambiar de chat a medias perdería lo escrito. */
  channelDecisions = $derived.by(() => {
    const channel = this.channel;
    if (!channel) return [];
    return this.attention.filter((item) => {
      if (!item.bot_id || this.answeredKeys.includes(item.key)
        || !['pr_ready', 'proposal', 'suggestion'].includes(item.kind)) return false;
      if (item.kind === 'pr_ready' && (!item.task_id || !/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i.test(item.head_sha ?? ''))) return false;
      const own = channel.bot_id === item.bot_id
        || (!channel.bot_id && channel.name === 'general' && item.bot_id === this.front?.id
          && (!channel.members?.length || channel.members.includes(item.bot_id)));
      return own && (item.channel_id ?? channel.id) === channel.id;
    });
  });
  /** Botón con el que se resolvió cada cesión del navegador, aquí o en otra ventana. */
  handoffAnswers = new Map<string, string>();
  #handoffTimers = new Map<string, ReturnType<typeof setTimeout>>();
  connected = $derived(this.connection.state === 'connected');
  /** Bots de un canal del equipo, en su orden; sin miembros (o sin ninguno activo), todo el equipo. */
  membersOf(ch: Channel | undefined): Bot[] {
    const ids = ch?.members ?? [];
    const members = ids.map((id) => this.botById(id)).filter((b): b is Bot => !!b);
    return members.length ? members : this.bots;
  }

  /** Bot con el que se habla en la vista actual: el del canal directo o, en un canal del
   * equipo, quien responde sin mención (el principal si es miembro; si no, el primer miembro).
   * En un chat de grupo es su coordinador. */
  activeBot = $derived.by(() => {
    const ch = this.channel;
    if (ch?.bot_id) return this.bots.find((b) => b.id === ch.bot_id) ?? this.front;
    const members = this.membersOf(ch);
    return members.find((b) => b.is_front) ?? members[0] ?? this.front;
  });
  /** Bot en edición en el panel de agente (si hay). */
  editingBot = $derived(this.view.kind === 'agent' && this.view.botId ? this.botById(this.view.botId) : undefined);

  #started = false;
  #connectionRevision = 0;
  #reloadRequest = 0;
  #taskSnapshots = new TaskSnapshots();
  // Una sola cola de 8 plazas para todas las recargas.
  #dispatchReads = new ReadPool<{ before: Dispatch[]; attempts: Dispatch[] }>(8);
  #replySnapshots = new ChatReplySnapshots();

  async start() {
    if (this.#started) return;
    this.#started = true;
    await onDaemonEvent((e) => this.apply(e));
    // «Abrir» en un aviso de escritorio: la bandeja con ese elemento seleccionado.
    await onOpenAttention((key) => (this.view = { kind: 'inbox', key }));
    // Enlaces de bot, canal o tarea: se recogen al llegar y al cargar.
    await onLink(() => void this.takeLink());
    window.addEventListener('focus', () => this.#scheduleMarkRead());
    // Sin ventana a la vista, las animaciones se pausan: WebKitGTK no lo hace solo.
    await trackVisibility(document, onVisibility, api.visibility, visible => {
      this.visible = visible;
      if (visible) this.#scheduleMarkRead();
      document.documentElement.classList.toggle('paused', !visible);
      setRunning(visible);
    });
    let received = false;
    await onConnection((c) => {
      received = true;
      const was = this.connection.state;
      if (c.state === 'disconnected') {
        if (was === 'connected' && this.taskLoadState === 'ready') {
          const known = new Set(this.chatDispatches.map(d => d.id));
          for (const attempts of Object.values(this.taskDispatches)) {
            for (const d of attempts) known.add(d.id);
          }
          // También puede quedar una petición pendiente en un chat en segundo plano.
          for (const channel of this.channels) {
            const from = channel.bot_id ?? (channel.name === 'general' ? this.front?.id : undefined);
            // Un envío sin acuse va después de lo confirmado: el daemon pudo recibirlo y delegar
            // durante el corte. Se identifica por su `client_id` hasta que el historial lo confirme.
            const unacked = this.outbox.filter((p) => p.channel_id === channel.id && p.status !== 'unsent' && p.text).at(-1);
            const last = this.messages[channel.id]?.at(-1);
            const message = unacked
              ? { id: unacked.client_id, text: unacked.text, created_at_ms: unacked.created_at_ms }
              : last && !last.bot_id && !last.system && (!last.recipient_bot_id || last.recipient_bot_id === from) ? last : undefined;
            if (from && message?.text) {
              // Otro corte no debe excluir el intento leído en segundo plano antes de abrir el chat.
              const pending = this.#dispatchGaps.get(channel.id);
              if (pending?.from === from && pending.message.id === message.id) continue;
              this.#dispatchGaps.set(channel.id, { from, message, known });
            }
          }
        }
        this.#connectionRevision++;
        this.taskDispatchesFresh = {};
        this.liveDispatchesFresh = {};
        this.#taskSnapshots.invalidate();
        this.#dispatchReads.clear();
        this.#replySnapshots.clear();
        this.#petActivity = {};
        this.#livePlans = {};
        this.gateways = this.#gatewaySync.lost();
        this.gatewaysLoaded = false;
        for (const [id, messages] of Object.entries(this.messages)) {
          if (messages.some((m) => m.streaming)) this.messages[id] = settledChat(messages);
        }
      }
      this.connection = c;
      if (c.state === 'connected' && was !== 'connected') void this.reload();
    });
    // Por si la conexión se estableció antes de que la webview escuchara.
    const initial = await api.connection();
    if (!received) {
      this.connection = initial;
      if (this.connected) await this.reload();
    }
  }

  /** Recarga todo desde el daemon (al conectar y al reconectar). */
  async reload() {
    const revision = this.#connectionRevision;
    this.teamLoad = 'loading';
    // Lo que cambie por eventos mientras llega el lote manda sobre su lista de preguntas.
    const questionMark = this.#questionSeq;
    const request = ++this.#reloadRequest;
    const current = () => revision === this.#connectionRevision && request === this.#reloadRequest;
    // Solo la última recarga puede publicar el lote. Sus marcas empiezan de cero.
    this.#botTouched.clear();
    this.#channelTouched.clear();
    this.#stateTouched.clear();
    void this.loadGateways();
    void this.loadTasks();
    try {
      const [status, bots, channels, states, plugins, questions, , proposals, grants, botProposals, suggestions, queue, briefs] = await Promise.all([
        api.status(),
        api.listBots(),
        api.listChannels(),
        api.botStates(),
        api.listPlugins().catch(() => [] as Plugin[]),
        // Un omabotd anterior no conoce `list_questions`: sin preguntas.
        api.listQuestions().catch(() => [] as Question[]),
        templates.load(),
        // Un omabotd anterior no conoce las propuestas para USER.md: ninguna.
        api.listProfileProposals().catch(() => [] as ProfileProposal[]),
        // Un omabotd anterior no conoce las concesiones de sesión: ninguna.
        api.listGrants().catch(() => [] as Grant[]),
        // Un omabotd anterior no conoce las propuestas de configuración: ninguna.
        api.listBotProposals().catch(() => [] as BotProposal[]),
        // Un omabotd anterior no conoce las sugerencias: ninguna.
        api.listSuggestions().catch(() => [] as Suggestion[]),
        // Un omabotd anterior no tiene colas que ver: ninguna.
        api.listQueue().catch(() => [] as QueuedMessage[]),
        // Un omabotd anterior no conoce el parte diario: sin tarjetas (se ve el texto).
        api.listBriefs().catch(() => [] as Brief[]),
      ]);
      if (!current()) return;
      this.briefs = Object.fromEntries(briefs.map((b) => [b.message_id, b]));
      const queues: Record<string, QueuedMessage[]> = {};
      for (const q of queue) (queues[q.bot_id] ??= []).push(q);
      this.queues = queues;
      this.botProposals = botProposals;
      this.suggestions = suggestions;
      this.grants = grants;
      this.profileProposals = proposals;
      this.plugins = plugins;
      this.#applyQuestions(questions, questionMark);
      this.status = status;
      this.schedulerPausedSince = status.scheduler_paused_since_ms ?? null;
      this.keepAwake = status.keep_awake ?? null;
      this.#applyTeam(bots, channels, Object.fromEntries(states.map(s => [s.bot_id, s.state])));
      this.teamLoad = 'ready';
      if (!this.channels.some((c) => c.name === this.current) && this.channels[0]) this.current = this.channels[0].name;
      await this.loadHistory(this.current);
      if (!current()) return;
      await this.loadAttention();
      if (!current()) return;
      void this.loadSkills();
      this.#scheduleMarkRead();
      this.notice = null;
      this.#loaded = true;
      await this.takeLink();
      // El catálogo de motores tarda (sondea CLIs): en segundo plano.
      void this.loadEngines(false);
    } catch (e) {
      if (!current()) return;
      // Un fallo posterior (p. ej. del historial) no invalida el equipo recibido.
      if (this.teamLoad === 'loading') this.teamLoad = 'error';
      this.notice = `No se pudo cargar el estado de omabotd: ${e}`;
    }
  }

  /** Foto de las pasarelas al conectar y reconectar (#522), sin sondeo: después mandan los
   * `gateway_changed`, y los que llegan durante la petición no se pisan. */
  async loadGateways() {
    const revision = this.#connectionRevision;
    const request = this.#gatewaySync.begin();
    try {
      const snapshot = await api.gatewayStatus();
      if (revision !== this.#connectionRevision) return;
      const merged = this.#gatewaySync.settle(request, this.gateways, snapshot);
      if (!merged) return;
      this.gateways = merged;
      this.gatewaysLoaded = true;
    } catch {
      // Un omabotd anterior no conoce `gateway_status`: queda sin confirmar.
      this.#gatewaySync.abandon(request);
    }
  }

  async loadHistory(channelName: string) {
    const ch = this.channels.find((c) => c.name === channelName);
    if (!ch) return;
    const revision = this.#connectionRevision;
    const before = new Set(settledChat(this.messages[ch.id] ?? []).map((m) => m.id));
    const ticket = this.#replySnapshots.begin(ch.id);
    let history;
    let latest;
    try {
      history = await api.channelHistory(ch.id, HISTORY);
    } finally {
      latest = this.#replySnapshots.finish(ch.id, ticket);
    }
    if (!latest || revision !== this.#connectionRevision) return;
    const merged = mergeChatHistory(history.messages.map(toUi), this.messages[ch.id] ?? [], before);
    this.messages[ch.id] = merged;
    // Un turno que falló durante un corte solo lo trae el historial: también se anuncia.
    const failed = newTurnFailure(merged, before);
    if (failed) this.#announceTurnFailure(failed);
    this.#confirmSends(history.messages);
    for (const { bot_id, turn_id } of history.active_replies ?? []) void this.#recoverUsageWait(bot_id, turn_id);
    for (const reply of missingActiveReplies(history.active_replies ?? [], ticket, merged)) {
      this.#ensure(ch.id, reply.turn_id, reply.bot_id);
    }
    // Reacciones del canal (#379); un omabotd anterior no las conoce.
    const reactions = await api.listReactions(ch.id).catch(() => [] as Reaction[]);
    if (revision !== this.#connectionRevision) return;
    const byTarget: Record<string, Reaction[]> = {};
    for (const r of reactions) (byTarget[r.target_id] ??= []).push(r);
    for (const m of merged) this.reactions[m.id] = byTarget[m.id] ?? [];
    for (const [id, list] of Object.entries(byTarget)) this.reactions[id] = list;
  }

  async loadEngines(refresh: boolean) {
    if (this.enginesLoading) return;
    this.enginesLoading = true;
    try {
      this.engines = await api.listEngines(refresh);
      this.#followEngineChecks();
      if (this.enginesError && this.notice === this.enginesError) this.notice = null;
      this.enginesError = null;
      return this.engines;
    } catch {
      // El detalle del puente puede incluir datos privados. El chat comparte este aviso.
      this.enginesError = 'No se pudo leer el catálogo de motores.';
      this.notice ??= this.enginesError;
    } finally {
      this.enginesLoading = false;
    }
  }

  #engineChecks: ReturnType<typeof setTimeout> | undefined;

  /** Con un motor lento aún comprobándose, vuelve a leer el catálogo hasta que se sepa (#1668). */
  #followEngineChecks() {
    clearTimeout(this.#engineChecks);
    if (!this.engines?.engines.some((engine) => engine.checking)) return;
    this.#engineChecks = setTimeout(async () => {
      if (this.enginesLoading) return; // Quien lo está leyendo sigue desde ahí.
      const latest = await api.listEngines(false).catch(() => undefined);
      if (!latest || this.enginesLoading) return;
      this.engines = latest;
      this.#followEngineChecks();
    }, 1000);
  }

  async loadPlugins() {
    try {
      this.plugins = await api.listPlugins();
    } catch (e) {
      this.notice = `No se pudieron leer los complementos: ${e}`;
    }
  }

  #loaded = false;
  #link: AppLink | null = null;

  /** Recoge el enlace `omabot://` pendiente (si hay) y lo abre. Antes de tener bots y tareas
   * lo guarda para después de la carga. */
  async takeLink() {
    const link = (await api.takeLink().catch(() => null)) ?? this.#link;
    if (!link) return;
    if (!this.#loaded) {
      this.#link = link;
      return;
    }
    this.#link = null;
    this.paletteOpen = false;
    this.helpOpen = false;
    if (link.kind === 'bot') {
      const bot = findBot(this.bots, link.id);
      if (bot) await this.openBot(bot);
      else this.notice = `El enlace lleva a un bot que no existe: «${link.id}».`;
    } else if (link.kind === 'chat') {
      const ch = findChannel(this.channels, link.id);
      if (ch) await this.open(ch.name);
      else this.notice = `El enlace lleva a un canal que no existe: «${link.id}».`;
    } else if (link.kind === 'tarea') {
      if (!findTask(this.tasks, link.id)) await this.loadTasks();
      const task = findTask(this.tasks, link.id);
      if (task) this.openTasks({ taskId: task.id });
      else this.notice = `El enlace lleva a una tarea que no existe: «${link.id}».`;
    }
  }

  /** Recuerda con qué bot se habló por última vez, para el chat rápido (#94). */
  rememberBot(bot: Bot | undefined) {
    if (!bot) return;
    try {
      localStorage.setItem(LAST_BOT_KEY, bot.id);
    } catch {
      // Sin almacenamiento: el chat rápido habla con el principal.
    }
  }

  #chatRequest = 0;
  #pendingDirect: string | null = null;

  // El ID de un alta solo se conoce al recibir el acuse. Mientras tanto se registran
  // los cambios por ID, incluso si otra recarga reinicia sus propias marcas.
  #pendingSaves = new Set<Set<string>>();

  #touchBot(id: string) {
    this.#botTouched.add(id);
    for (const changes of this.#pendingSaves) changes.add(id);
  }

  async saveAgent(id: string | null, spec: BotSpec, expected?: Bot, files?: Parameters<typeof api.updateBotComposite>[3], create = api.createBot) {
    const changes = new Set<string>();
    this.#pendingSaves.add(changes);
    try {
      const bot = id ? (expected && files ? await api.updateBotComposite(id, expected, spec, files) : expected ? await api.updateBotChecked(id, expected, spec) : await api.updateBot(id, spec)) : await create(spec);
      if (!changes.has(bot.id)) {
        const list = this.bots.map(b => {
          if (b.id === bot.id) return bot;
          return bot.is_front && b.is_front ? { ...b, is_front: false } : b;
        });
        if (!this.botById(bot.id)) list.push(bot);
        this.bots = list;
      }
      return bot;
    } finally {
      this.#pendingSaves.delete(changes);
    }
  }

  /** Abre la conversación con un bot: la suya directa o, si es el principal, #general. */
  async openBot(bot: Bot, { welcome, cancelled, beforeNavigate }: { welcome?: boolean; cancelled?: () => boolean; beforeNavigate?: () => void } = {}) {
    if (!beforeNavigate && this.hold?.inFlight && this.hold.blocks({ kind: 'chat' })) return false;
    const request = ++this.#chatRequest;
    const target = this.botById(bot.id);
    if (target?.is_front && !welcome) {
      beforeNavigate?.();
      await this.open('general');
      return true;
    }

    const id = target?.channel_id;
    const unavailable = `No se pudo abrir el chat con ${bot.name}. Su canal directo no está disponible.`;
    let ch = this.channels.find(c => c.id === id);
    if (id && !ch) {
      // El acuse puede llegar sin channel_created y con una recarga antigua en curso.
      const revision = this.#connectionRevision;
      this.#pendingDirect = id;
      const channels = await api.listChannels().catch(() => []);
      if (cancelled?.() || request !== this.#chatRequest || revision !== this.#connectionRevision) return false;
      ch = this.channels.find(c => c.id === id);
      if (!ch && this.#pendingDirect === id) ch = channels.find(c => c.id === id);
      this.#pendingDirect = null;
    }
    if (!id || !ch || ch.archived || ch.bot_id !== bot.id || this.botById(bot.id)?.channel_id !== id
      || this.channels.some(c => c.name === ch.name && c.id !== id)) {
      this.notice = unavailable;
      return false;
    }
    if (this.notice === unavailable) this.notice = null;
    const known = this.channels.some(c => c.id === id);
    if (!known || welcome) this.#channelTouched.add(id);
    if (!known) this.channels.push(ch);
    beforeNavigate?.();
    await this.open(ch.name);
    return true;
  }

  async open(channelName: string) {
    if (this.hold?.inFlight && this.hold.blocks({ kind: 'chat' })) return;
    const channelId = this.channels.find((channel) => channel.name === channelName)?.id;
    this.#chatRequest++;
    this.pagesChannel = null;
    this.view = { kind: 'chat' };
    this.current = channelName;
    if (this.channel) this.#recoverDispatch(this.channel.id);
    try {
      await this.loadHistory(channelName);
    } catch (e) {
      const message = `No se pudo cargar #${channelName}: ${e}`;
      if (channelId) this.setConversationNotice(channelId, message);
      else this.notice = message;
    }
    this.#scheduleMarkRead();
  }

  /** Abre «Páginas» de un canal en la revisión de una página, o en su borrador de presentación. */
  async openDraft(channelId: string, pageId?: string, tool: 'presentation' | 'contacts' = 'presentation') {
    const channel = this.channels.find((c) => c.id === channelId);
    if (!channel) {
      this.notice = 'Ese chat ya no está: no se puede abrir su borrador.';
      return;
    }
    await this.open(channel.name);
    if (this.channel?.id !== channelId) return;
    this.pagesTarget = pageId ? { pageId } : tool;
    this.pagesChannel = channelId;
  }

  /** Bots en el orden de la barra (el principal y luego el equipo): los de Ctrl+1–9. */
  get botOrder(): Bot[] {
    return [...(this.front ? [this.front] : []), ...this.team];
  }

  /** Salta a un mensaje (resultado de búsqueda): abre su canal, carga el tramo donde está si
   * no se ve ya y lo deja marcado para que el chat lo enseñe y lo resalte. */
  async jumpToMessage(channelId: string, messageId: string) {
    const ch = this.channels.find((c) => c.id === channelId);
    if (!ch) {
      this.notice = 'Ese mensaje está en un canal archivado o de un bot retirado.';
      return;
    }
    this.#chatRequest++;
    this.view = { kind: 'chat' };
    this.current = ch.name;
    try {
      if (!(this.messages[ch.id] ?? []).some((m) => m.id === messageId)) await this.loadHistory(ch.name);
      if (!(this.messages[ch.id] ?? []).some((m) => m.id === messageId)) {
        // Más antiguo que el historial cargado: el tramo que lo rodea hasta el final.
        const around = await api.listMessagesAround(messageId, 50);
        const live = (this.messages[ch.id] ?? []).filter((m) => m.streaming);
        const merged = around.messages.map(toUi);
        for (const m of live) if (!merged.some((x) => x.id === m.id)) merged.push(m);
        this.messages[ch.id] = merged;
      }
    } catch (e) {
      this.setConversationNotice(channelId, `No se pudo abrir el mensaje: ${e}`);
      return;
    }
    this.focusMessage = messageId;
    this.#scheduleMarkRead();
  }

  /** Abre el chat de un canal por id (enlaces de la bandeja). */
  async openChannelId(id: string | undefined) {
    const ch = this.channels.find((c) => c.id === id);
    await this.open(ch?.name ?? 'general');
  }

  /** Total de no leídos, sin los chats pospuestos o archivados. */
  get unreadTotal(): number {
    return Object.entries(this.unread)
      .filter(([id]) => !this.snoozeOf(id))
      .reduce((a, [, n]) => a + n, 0);
  }

  /** Si el chat `channelId` está pospuesto o archivado (y aún no ha vuelto). */
  snoozeOf(channelId: string | null | undefined): ChannelSnooze | undefined {
    return channelId ? this.snoozes.find((s) => s.channel_id === channelId) : undefined;
  }

  /** Pospone el chat hasta `until` (o hasta que un bot te necesite) o lo archiva (#381). */
  async snooze(channelId: string, until: number | null, archive = false) {
    const noticeChannel = channelId;
    try {
      this.snoozes = await api.snoozeChannel(channelId, until, archive);
      this.#planWake();
    } catch (e) {
      this.setConversationNotice(noticeChannel, `No se pudo posponer: ${e}`);
    }
  }

  /** Devuelve a la lista un chat pospuesto o archivado. */
  async wake(channelId: string, noticeChannel?: string) {
    const conversationChannel = noticeChannel;
    try {
      this.snoozes = await api.wakeChannel(channelId);
      this.#planWake();
    } catch (e) {
      if (conversationChannel) this.setConversationNotice(conversationChannel, `No se pudo devolver a la lista: ${e}`);
      else this.notice = `No se pudo devolver a la lista: ${e}`;
    }
  }

  /** A la hora del próximo chat pospuesto, se vuelve a pedir la bandeja (vuelve a la lista). */
  #planWake() {
    if (this.#wakeTimer) clearTimeout(this.#wakeTimer);
    this.#wakeTimer = null;
    const at = nextWake(this.snoozes, Date.now());
    if (at == null) return;
    // `setTimeout` no admite esperas de más de ~24 días: se vuelve a mirar antes.
    const wait = Math.min(at - Date.now() + 250, 2 ** 31 - 1);
    this.#wakeTimer = setTimeout(() => void this.loadAttention(), Math.max(wait, 0));
  }

  // ── Borradores y envíos (#384) ──

  /** Borrador del compositor de un chat. */
  draftOf(channelId: string | undefined): ComposerDraft | undefined {
    return channelId ? this.composerDrafts[channelId] : undefined;
  }

  /** Guarda lo que se está escribiendo en un chat (y a qué responde). */
  setDraft(channelId: string, text: string, replyTo?: string) {
    const cur = this.composerDrafts[channelId];
    if (cur && cur.text === text && cur.replyTo === replyTo) return;
    if (!cur && !text.trim() && !replyTo) return;
    this.composerDrafts = withDraft(this.composerDrafts, channelId, text, replyTo, Date.now());
    if (this.#draftsTimer) clearTimeout(this.#draftsTimer);
    this.#draftsTimer = setTimeout(() => {
      this.#draftsTimer = null;
      this.#flushDrafts();
    }, 400);
  }

  #saveOutbox() {
    return this.#saveComposer($state.snapshot(this.composerDrafts), $state.snapshot(this.outbox));
  }

  #flushDrafts() {
    if (this.#draftsTimer) clearTimeout(this.#draftsTimer);
    this.#draftsTimer = null;
    return this.#saveOutbox();
  }

  #saveComposer(drafts: Record<string, ComposerDraft>, outbox: PendingSend[]) {
    return saveComposer(storage(), drafts, outbox);
  }

  /** El evento o el historial pueden confirmar el envío antes del acuse. */
  #confirmSends(messages: Message[]) {
    if (!this.outbox.length) return;
    const remaining = this.outbox.filter(p => p.status === 'unsent' || !messages.some(m =>
      m.author.kind === 'human' && m.channel_id === p.channel_id && m.client_id && m.client_id === p.client_id));
    if (remaining.length === this.outbox.length) return;
    this.outbox = remaining;
    this.#saveOutbox();
  }

  /** Manda (o vuelve a mandar) un envío pendiente con su `client_id`. */
  async #deliver(p: PendingSend): Promise<boolean> {
    if (!this.connected) {
      if (p.status === 'uncertain') return false;
      p.status = 'unsent';
      p.error = 'sin conexión con omabotd';
      this.#saveOutbox();
      return false;
    }
    if (p.status !== 'sending') {
      const previous = p.status;
      p.status = 'sending';
      p.error = undefined;
      if (!this.#saveOutbox()) {
        p.status = previous;
        p.error = 'No se pudo actualizar la bandeja guardada. No se ha repetido el envío.';
        return false;
      }
    }
    const revision = this.#connectionRevision;
    try {
      const acc = await api.sendMessage(p.channel_id, p.text, p.attachments, p.mode, {
        inReplyTo: p.reply_to,
        clientId: p.client_id,
        effort: p.effort,
      });
      if (acc.delivery !== 'stopped' && acc.channel_id !== p.channel_id) {
        throw new Error('El acuse corresponde a otro canal. No se pudo confirmar el envío.');
      }
      this.outbox = this.outbox.filter((x) => !sameSend(x, p));
      this.#saveOutbox();
      if (acc.note) this.setConversationNotice(p.channel_id, acc.note);
      // En cola, metido en el turno en curso o parado: no hay respuesta nueva que esperar.
      if (revision !== this.#connectionRevision || acc.delivery === 'queued'
        || acc.delivery === 'steered' || acc.delivery === 'stopped') return true;
      // Hueco para cada respuesta: se pinta «pensando» hasta que llegue el primer delta. En un
      // chat de grupo responden varios, en este orden (los traspasos llegan después).
      const responders = acc.responders?.length ? acc.responders : [acc];
      for (const r of responders) this.#ensure(p.channel_id, r.reply_id, r.bot_id);
      return true;
    } catch (e) {
      p.status = 'uncertain';
      const detail = String(e);
      p.error = p.attachments.length && /no existe el adjunto|el adjunto .* ya (se envió|va en)/.test(detail)
        ? 'No se pueden reutilizar los adjuntos. Para volver a enviarlos, edita el mensaje y adjúntalos de nuevo.'
        : detail;
      this.#saveOutbox();
      return false;
    }
  }

  /** Repite por decisión explícita, con el mismo id. El recibo puede haberse perdido. */
  async retrySend(pending: PendingSend): Promise<boolean> {
    const p = this.outbox.find((x) => sameSend(x, pending));
    return !!p && p.status !== 'sending' && await this.#deliver(p);
  }

  /** «Editar»: recupera el texto. Los adjuntos siguen disponibles en el envío original. */
  editSend(pending: PendingSend): boolean {
    const p = this.outbox.find((x) => sameSend(x, pending));
    if (!p || p.status === 'sending') return false;
    const channelId = p.channel_id;
    const cur = this.composerDrafts[p.channel_id];
    if (cur?.text.trim()) {
      this.setConversationNotice(channelId, 'Termina o vacía antes lo que estás escribiendo.');
      return false;
    }
    if (p.attachments.length && !p.text.trim()) {
      this.setConversationNotice(channelId, 'El envío solo contiene adjuntos. Se conservan en la bandeja para que puedas reutilizarlos.');
      return false;
    }
    const drafts = withDraft($state.snapshot(this.composerDrafts), p.channel_id, p.text, p.reply_to, Date.now());
    const remaining = p.attachments.length ? this.outbox : this.outbox.filter((x) => !sameSend(x, p));
    if (!this.#saveComposer(drafts, $state.snapshot(remaining))) {
      this.setConversationNotice(channelId, 'No se pudo guardar el borrador. El mensaje sigue en la bandeja.');
      return false;
    }
    this.composerDrafts = drafts;
    this.outbox = remaining;
    if (p.attachments.length) this.setConversationNotice(channelId, 'Solo se copió el texto. El envío original conserva los adjuntos en la bandeja.');
    return true;
  }

  /** «Descartar»: lo olvida. */
  discardSend(pending: PendingSend) {
    this.outbox = this.outbox.filter((x) => !sameSend(x, pending));
    this.#saveOutbox();
  }

  // ── Reacciones (#379) ──

  /** Pone o quita (si ya estaba) una reacción a un mensaje. */
  async toggleReaction(targetId: string, emoji: string, channelId: string | undefined = this.channel?.id) {
    const noticeChannel = channelId;
    const had = (this.reactions[targetId] ?? []).some((r) => r.emoji === emoji);
    try {
      const r = await api.react(targetId, emoji, had);
      this.reactions[targetId] = r.reactions;
    } catch (e) {
      this.setConversationNotice(noticeChannel, `No se pudo reaccionar: ${e}`);
    }
  }

  #questionChannel(q: Pick<Question, 'bot_id' | 'channel_id'>): string | undefined {
    return q.channel_id ?? this.botById(q.bot_id)?.channel_id;
  }

  #setQuestionNotice(channelId: string | undefined, message: string) {
    if (channelId) this.setConversationNotice(channelId, message);
    else this.notice = message;
  }

  /** 👍/👎 sobre una pregunta de sí o no: la responde. */
  async reactQuestion(q: Question, emoji: string): Promise<boolean> {
    const channelId = this.#questionChannel(q);
    try {
      const r = await api.react(q.id, emoji);
      this.reactions[q.id] = r.reactions;
      this.#dropQuestion(q.id);
      return true;
    } catch (e) {
      this.#setQuestionNotice(channelId, `No se pudo responder: ${e}`);
      await this.#refreshQuestions();
      return false;
    }
  }

  /** Vuelve a pedir la bandeja y los no leídos; avisa en el escritorio de lo nuevo. */
  /** Biblioteca de skills. Un omabotd anterior no las conoce: ninguna. */
  async loadSkills() {
    this.skills = await api.listSkills().catch(() => [] as SkillInfo[]);
  }

  /** Orden de lo que ha cambiado las preguntas: eventos por id y lecturas enteras. */
  #questionSeq = 0;
  #questionTouched = new Map<string, number>();
  #questionsReplaced = 0;

  /**
   * Pone la lista de preguntas leída cuando `#questionSeq` valía `mark`, conciliada por id: de las
   * preguntas con un cambio posterior (evento o respuesta propia) manda lo que hay ahora, también
   * si ya no está; el resto viene de la lectura (#760).
   */
  #applyQuestions(list: Question[], mark: number) {
    const later = (id: string) => (this.#questionTouched.get(id) ?? 0) > mark;
    this.questions = [...list.filter((q) => !later(q.id)), ...this.questions.filter((q) => later(q.id))];
    this.#questionsReplaced = ++this.#questionSeq;
  }

  #botTouched = new Set<string>();
  #channelTouched = new Set<string>();
  #stateTouched = new Set<string>();

  #forgetBot(id: string, channelId?: string | null, newOwner?: string) {
    this.#touchBot(id);
    delete this.states[id];
    delete this.#livePlans[id];
    const direct = this.channels.find(c => c.id === channelId && c.bot_id === id);
    if (direct && channelId) {
      this.#channelTouched.add(channelId);
      if (!newOwner && this.channel?.id === channelId) this.current = 'general';
    }
    this.channels = this.channels.flatMap(c => {
      if (c.id === channelId && c.bot_id === id && newOwner) return [{ ...c, bot_id: newOwner }];
      return c.bot_id === id ? [] : [c];
    });
    if (this.view.kind === 'agent' && this.view.botId === id) {
      this.hold = null; // Su ficha ya no se puede guardar.
      this.view = { kind: 'chat' };
    }
  }

  #applyTeam(list: Bot[], channels: Channel[], states: Record<string, BotState>) {
    this.#bots = reconcileList(list, this.bots, this.#botTouched);
    const present = new Set(this.bots.map(b => b.id));
    // El canal directo puede llegar antes que su bot. Solo se descarta ante una baja conocida.
    const removed = (id: string) => this.#botTouched.has(id) && !present.has(id);
    this.channels = reconcileList(channels, this.channels, this.#channelTouched)
      .filter(c => !c.bot_id || !removed(c.bot_id));
    for (const id of this.#stateTouched) states[id] = this.states[id];
    this.states = Object.fromEntries(Object.entries(states).filter(([id]) => present.has(id)));
  }

  /** Quita una pregunta ya contestada desde aquí, para que una lectura en curso no la devuelva. */
  #dropQuestion(id: string, answer?: string) {
    this.#questionTouched.set(id, ++this.#questionSeq);
    const i = this.questions.findIndex((q) => q.id === id);
    if (answer !== undefined && isHandoff(this.questions[i])) {
      this.handoffAnswers.set(id, answer);
      if (handoffGoesOn(answer)) {
        // La cesión sigue: la tarjeta espera a la siguiente en su sitio.
        this.questions[i] = { ...this.questions[i], handoff_answer: answer } as Question;
        return;
      }
    }
    this.questions = this.questions.filter((q) => q.id !== id);
  }

  /** Vuelve a leer las preguntas tras un error, sin pisar lo que llegue mientras tanto. */
  async #refreshQuestions() {
    const mark = this.#questionSeq;
    const revision = this.#connectionRevision;
    const list = await api.listQuestions().catch(() => null);
    if (list && revision === this.#connectionRevision) this.#applyQuestions(list, mark);
  }

  /**
   * «Recargar el detalle» de una petición (#760): vuelve a leer las preguntas y aplica la de `id` y
   * `botId`, si sigue pendiente en «Te necesita». No sustituye la lista: la lectura se descarta
   * entera si mientras tanto cambió la conexión o llegó otra lectura entera, y cada pregunta, si
   * llegó un evento suyo o ya se contestó (lo de después manda). De paso completa las otras
   * pendientes de «Te necesita» que siguen sin detalle (p. ej., tras fallar la lectura al
   * reconectar), sin tocar las que ya lo tienen. Devuelve si se aplicó la pedida.
   */
  async reloadQuestion(id: string, botId: string | undefined): Promise<boolean> {
    const mark = this.#questionSeq;
    const revision = this.#connectionRevision;
    const list = await api.listQuestions();
    if (!this.connected || revision !== this.#connectionRevision || this.#questionsReplaced > mark) return false;
    const current = (q: Question) => q.state === 'pending'
      && (this.#questionTouched.get(q.id) ?? 0) <= mark && !this.answeredKeys.includes(`question:${q.id}`)
      && this.attention.some((a) => a.ref_id === q.id && a.bot_id === q.bot_id);
    let applied = false;
    for (const fresh of list.filter(current)) {
      const i = this.questions.findIndex((q) => q.id === fresh.id);
      if (fresh.id === id) {
        if (fresh.bot_id !== botId) continue;
        applied = true;
      } else if (i >= 0) continue;
      if (i >= 0) this.questions[i] = fresh;
      else this.questions.push(fresh);
    }
    return applied;
  }

  /**
   * Marca para saber si la bandeja se ha leído después de un momento dado: con
   * `attentionReadSince(mark)`, solo cuenta una lectura empezada después de tomarla.
   */
  attentionMark() {
    return this.#attentionStarted;
  }

  attentionReadSince(mark: number) {
    return this.#attentionRead > mark;
  }

  async loadAttention() {
    if (this.#attentionLoading) {
      this.#attentionAgain = true;
      return;
    }
    this.#attentionLoading = true;
    const n = ++this.#attentionStarted;
    // Tras un error, el reintento se ve como carga; con datos ya leídos no se tapan.
    if (this.attentionLoad.kind === 'error') this.attentionLoad = { kind: 'loading' };
    try {
      const r = await api.attention();
      this.#attentionRead = Math.max(this.#attentionRead, n);
      this.attention = r.items;
      this.attentionLoad = { kind: 'ready' };
      // Una respondida se suelta cuando una lectura ya no la trae; mientras la traiga, sigue oculta.
      this.answeredKeys = reconcileAnswered(this.answeredKeys, r.items);
      this.snoozes = activeSnoozes(r.snoozes ?? [], Date.now());
      this.#planWake();
      this.unread = Object.fromEntries(r.unread.map((u) => [u.channel_id, u.unread]));
      const keys = new Set(r.items.map((i) => i.key));
      const fresh = this.#knownKeys ? r.items.filter((i) => !this.#knownKeys!.has(i.key)) : [];
      this.#knownKeys = keys;
      this.#limiter.retain(keys);
      // Solo si no la estás mirando: con la ventana enfocada, la bandeja ya se ve.
      if (fresh.length && !(this.visible && document.hasFocus())) {
        this.#limiter.push(noticeable(fresh, this.notify));
      }
    } catch (e) {
      // Un omabotd anterior no conoce `attention`: bandeja vacía. Cualquier otro fallo se dice.
      this.attentionLoad = attentionLoadFailed(e);
    } finally {
      this.#attentionLoading = false;
      if (this.#attentionAgain) {
        this.#attentionAgain = false;
        void this.loadAttention();
      }
    }
  }

  setNotify(s: NotifySettings) {
    this.notify = s;
    saveNotifySettings(s);
  }

  /** Avisa de que un bot ha terminado, también con la ventana detrás (no enfocada). */
  #noticeBotDone(botId: string) {
    const focused = this.visible && document.hasFocus();
    if (!finishedNoticeable(this.notify, focused)) return;
    this.#doneLimiter.push([{ key: `bot-done:${botId}`, botId, channelId: this.botById(botId)?.channel_id }]);
  }

  #sendDoneNotice(items: DoneItem[]) {
    const n = doneNoticeFor(items, (id) => this.botById(id)?.name ?? 'Un bot');
    if (!n) return;
    api.notify(n.title, n.body, n.key, n.urgency, n.channelId).catch(() => {
      // Sin notify-send (o sin servidor de avisos): nada que hacer.
    });
  }

  /** ¿Merece aviso ahora, con los ajustes y el chat que hay delante en este momento? */
  #routineDue(run: RoutineRunLike): boolean {
    const channelId = this.botById(run.bot_id)?.channel_id;
    const watching = this.visible && document.hasFocus() && this.view.kind === 'chat' && !!channelId && this.channel?.id === channelId;
    return routineNoticeable(run, this.notify, watching);
  }

  /** Avisa de lo que un bot ha escrito a su hora, salvo que ya se esté mirando ese chat. */
  #noticeRoutine(run: RoutineRunLike) {
    if (!this.#routineDue(run)) return;
    this.#routineLimiter.push([{ key: `routine:${run.id}`, botId: run.bot_id, channelId: this.botById(run.bot_id)?.channel_id, text: run.report ?? '', run }]);
  }

  #sendRoutineNotice(items: RoutineItem[]) {
    // En la cola puede haber esperado unos segundos: mientras, se apagan los avisos o se abre el chat.
    const n = routineNoticeFor(items.filter((i) => this.#routineDue(i.run)), (id) => this.botById(id)?.name ?? 'Un bot');
    if (!n) return;
    api.notify(n.title, n.body, n.key, n.urgency, n.channelId).catch(() => {
      // Sin notify-send (o sin servidor de avisos): nada que hacer.
    });
  }

  #sendNotice(items: AttentionItem[]) {
    const n = noticeFor(items, (id) => this.botById(id)?.name ?? 'Un bot');
    if (!n) return;
    api.notify(n.title, n.body, n.key, n.urgency, n.channelId).catch(() => {
      // Sin notify-send (o sin servidor de avisos): nada que hacer.
    });
  }

  /** Marca como leído el canal abierto si se está mirando (con un pequeño retardo). */
  #scheduleMarkRead() {
    if (this.#markTimer) clearTimeout(this.#markTimer);
    this.#markTimer = setTimeout(() => {
      this.#markTimer = null;
      const ch = this.channel;
      if (!ch || this.view.kind !== 'chat' || !this.visible || !document.hasFocus()) return;
      if (!this.unread[ch.id]) return;
      api
        .markRead(ch.id)
        .then((u) => (this.unread[u.channel_id] = u.unread))
        .catch(() => {});
    }, 600);
  }

  /** Añade ficheros al compositor del canal abierto y empieza a subirlos. */
  addFiles(files: Iterable<File>) {
    const ch = this.channel;
    if (!ch) return;
    for (const file of files) {
      const image = IMAGE_TYPES.includes(file.type);
      const name = file.name || `captura-${Date.now()}.${(file.type.split('/')[1] ?? 'png').replace('jpeg', 'jpg')}`;
      const list = (this.drafts[ch.id] ??= []);
      list.push({
        key: ++this.#draftKey,
        name,
        size: file.size,
        kind: image ? 'image' : 'file',
        preview: image ? URL.createObjectURL(file) : undefined,
        status: 'uploading',
      });
      const draft = list[list.length - 1];
      api
        .uploadAttachment(file, name)
        .then((a) => {
          draft.attachment = a;
          draft.name = a.name;
          draft.kind = a.kind;
          draft.status = 'ready';
        })
        .catch((e) => {
          draft.status = 'error';
          draft.error = String(e);
        });
    }
  }

  /** Añade un adjunto ya subido (la imagen del portapapeles por `wl-paste`). */
  addUploaded(a: Attachment, channelId: string | undefined = this.channel?.id) {
    if (!channelId) return;
    const draft: Draft = {
      key: ++this.#draftKey,
      name: a.name,
      size: a.size,
      kind: a.kind,
      status: 'ready',
      attachment: a,
    };
    this.drafts = {
      ...this.drafts,
      [channelId]: [...(this.drafts[channelId] ?? []), draft],
    };
    if (a.kind === 'image') void this.loadThumb(a);
  }

  beginClipboardPaste(channelId: string) {
    this.pendingClipboardUploads = {
      ...this.pendingClipboardUploads,
      [channelId]: (this.pendingClipboardUploads[channelId] ?? 0) + 1,
    };
  }

  endClipboardPaste(channelId: string) {
    const pending = (this.pendingClipboardUploads[channelId] ?? 1) - 1;
    const next = { ...this.pendingClipboardUploads };
    if (pending > 0) next[channelId] = pending;
    else delete next[channelId];
    this.pendingClipboardUploads = next;
  }

  hasPendingClipboardPaste(channelId: string | undefined): boolean {
    return !!channelId && (this.pendingClipboardUploads[channelId] ?? 0) > 0;
  }

  /** Plan B del pegado: la imagen del portapapeles de Wayland, si la hay. */
  async pasteClipboardImage(channelId: string | undefined = this.channel?.id): Promise<Attachment | null> {
    const a = await api.pasteClipboardImage();
    if (a && channelId) this.addUploaded(a, channelId);
    return a;
  }

  removeDraft(key: number) {
    const ch = this.channel;
    if (!ch) return;
    const list = this.drafts[ch.id] ?? [];
    const d = list.find((x) => x.key === key);
    if (d?.preview) URL.revokeObjectURL(d.preview);
    this.drafts[ch.id] = list.filter((x) => x.key !== key);
  }

  /** Carga (una vez) la miniatura de un adjunto de imagen. */
  async loadThumb(a: Attachment) {
    if (a.kind !== 'image' || a.id in this.thumbs || this.#thumbLoading.has(a.id)) return;
    this.#thumbLoading.add(a.id);
    try {
      const bytes = await api.attachmentBytes(a.id);
      this.thumbs[a.id] = URL.createObjectURL(new Blob([bytes], { type: a.mime }));
    } catch {
      this.thumbs[a.id] = '';
    } finally {
      this.#thumbLoading.delete(a.id);
    }
  }

  /** Cambia el texto de un mensaje tuyo en cola. Devuelve si se ha guardado. */
  async editQueued(q: QueuedMessage, text: string): Promise<boolean> {
    const channelId = q.channel_id;
    try {
      this.queues[q.bot_id] = await api.editQueued(q.id, text);
      return true;
    } catch (e) {
      this.setConversationNotice(channelId, `No se pudo editar: ${e}`);
      return false;
    }
  }

  /** Quita algo de la cola (un mensaje tuyo, o cancela el turno que espera). */
  async removeQueued(q: QueuedMessage) {
    const channelId = q.channel_id;
    try {
      this.queues[q.bot_id] = await api.removeQueued(q.id);
    } catch (e) {
      this.setConversationNotice(channelId, `No se pudo quitar de la cola: ${e}`);
    }
  }

  /** Para el turno en curso y atiende ese mensaje el primero. La cola nueva llega con
   * `queue_changed`: la respuesta puede ser anterior a que el bot lo recoja. */
  async sendQueuedNow(q: QueuedMessage) {
    const channelId = q.channel_id;
    try {
      await api.sendQueuedNow(q.id);
    } catch (e) {
      this.setConversationNotice(channelId, `No se pudo enviar ahora: ${e}`);
    }
  }

  /** Vacía la cola de un bot; su turno en curso sigue. */
  async clearQueue(botId: string, channelId: string | undefined = this.channel?.id) {
    const noticeChannel = channelId;
    try {
      this.queues[botId] = await api.clearQueue(botId);
    } catch (e) {
      this.setConversationNotice(noticeChannel, `No se pudo vaciar la cola: ${e}`);
    }
  }

  /** Envía el mensaje del compositor. `mode` dice qué hacer si el bot está ocupado (#357);
   * `replyTo`, a qué mensaje responde (#382). Devuelve `true` cuando el compositor
   * puede vaciarse porque el envío ya está guardado en la bandeja. */
  async send(text: string, mode: SendMode = 'queue', replyTo?: string, effort?: string): Promise<boolean> {
    const ch = this.channel;
    const drafts = ch ? (this.drafts[ch.id] ?? []) : [];
    const ready = drafts.filter((d) => d.status === 'ready' && d.attachment);
    if (!ch || (!text.trim() && ready.length === 0) || drafts.some((d) => d.status === 'uploading')) return false;
    const pending: PendingSend = {
      client_id: newClientId(),
      channel_id: ch.id,
      text,
      reply_to: replyTo,
      mode,
      effort: effort || undefined,
      attachments: ready.map((d) => d.attachment!.id),
      created_at_ms: Date.now(),
      status: 'sending',
    };
    const outbox = [...this.outbox, pending];
    const composer = withDraft($state.snapshot(this.composerDrafts), ch.id, '', undefined, Date.now());
    if (!this.#saveComposer(composer, $state.snapshot(outbox))) {
      this.setConversationNotice(ch.id, 'No se pudo guardar el envío pendiente. El mensaje sigue en el borrador.');
      return false;
    }
    this.composerDrafts = composer;
    this.outbox = outbox;
    // Las vistas previas locales ya no hacen falta: el historial usa las de omabotd.
    for (const d of drafts) {
      if (d.attachment && d.preview) this.thumbs[d.attachment.id] = d.preview;
      else if (d.preview) URL.revokeObjectURL(d.preview);
    }
    this.drafts[ch.id] = [];
    void this.#deliver(this.outbox[this.outbox.length - 1]);
    return true;
  }

  /** Para a un bot y, en cascada, lo que encargó (botón «Parar», Esc dos veces; #358). Con
   * `null`, para todos los turnos en marcha. Lo tuyo en cola se queda. */
  async cancel(botId: string | null, channelId?: string): Promise<void> {
    try {
      const stop = await api.stop(botId);
      if (channelId) this.setConversationNotice(channelId, describeStop(stop));
      else this.notice = describeStop(stop);
      if (stop.tasks?.length) await this.loadTasks();
    } catch (e) {
      if (channelId) this.setConversationNotice(channelId, `No se pudo parar: ${e}`);
      else this.notice = `No se pudo parar: ${e}`;
    }
  }

  /** Reanuda las rutinas y las rondas en pausa por «parar todo» (#358). */
  async resumeScheduler(): Promise<void> {
    try {
      await api.resumeScheduler();
      this.schedulerPausedSince = null;
      this.notice = 'Rutinas y rondas reanudadas: lo que tocaba durante la pausa no se recupera.';
    } catch (e) {
      this.notice = `No se pudo reanudar: ${e}`;
    }
  }

  /** Retoma una tarea parada (#358): vuelve a «en curso» y su bot sigue donde lo dejó. */
  /** Pregunta lateral a un bot (#362): la respuesta llega con `side_answer`. */
  async askAside(botId: string, question: string): Promise<boolean> {
    const channelId = this.channel?.id;
    try {
      const r = await api.sideQuestion(botId, question);
      // La respuesta puede llegar antes que la confirmación.
      const early = this.#earlyAnswers.get(r.id);
      this.#earlyAnswers.delete(r.id);
      this.sideQuestions = [
        ...this.sideQuestions.slice(-4),
        { id: r.id, bot_id: botId, question, answer: early?.answer, error: early?.error },
      ];
      return true;
    } catch (e) {
      this.setConversationNotice(channelId, `No se pudo preguntar aparte: ${e}`);
      return false;
    }
  }

  dismissAside(id: string) {
    this.sideQuestions = this.sideQuestions.filter((q) => q.id !== id);
  }

  async resumeTask(t: Task): Promise<void> {
    try {
      const task = await api.resumeTask(t.id);
      this.tasks = this.tasks.map((x) => (x.id === task.id ? task : x));
      this.notice = `Retomada: «${task.title}».`;
    } catch (e) {
      this.notice = `No se pudo retomar: ${e}`;
    }
  }

  /** Las cesiones a medias de un bot que ya no la espera (o que ha publicado la siguiente). */
  #endHandoff(botId: string, waiting = false) {
    clearTimeout(this.#handoffTimers.get(botId));
    this.#handoffTimers.delete(botId);
    // Sin otra ventana que ofrecer (se agotó la hora), queda a mano volver a pedirlo.
    if (!waiting) {
      this.questions = this.questions.map((q) => isHandoff(q) && q.bot_id === botId && handoffPhase(q) === 'closing' && !handoffCutShort(q)
        ? { ...q, handoff_over: true } as Question : q);
    }
    const stale = (q: Question) => isHandoff(q) && q.bot_id === botId
      && (waiting || !['asking', 'control', 'retry', 'over'].includes(handoffPhase(q)));
    if (this.questions.some(stale)) this.questions = this.questions.filter((q) => !stale(q));
  }

  /** Avisa fuera de la app de que la ventana está a punto de cerrarse: la persona está en ella. */
  #warnHandoff(q: Question) {
    if (handoffPhase(q) !== 'control' || q.expires_at_ms === undefined) return;
    const wait = q.expires_at_ms - HANDOFF_SOON_MS - Date.now();
    if (wait <= 0) return;
    this.#handoffTimers.set(q.bot_id, setTimeout(() => {
      this.#handoffTimers.delete(q.bot_id);
      if (!this.questions.some((x) => x.id === q.id && x.state === 'pending')) return;
      if ((this.visible && document.hasFocus()) || !this.notify.enabled || this.notify.off.includes('approval')) return;
      api.notify('omaBOT · Quedan 2 minutos', `La ventana de ${handoffSite(q)} se va a cerrar. En la tarjeta puedes pedir más tiempo.`,
        `question:${q.id}`, 'critical', q.channel_id).catch(() => {});
    }, wait));
  }

  /** «Ya puedo» en una cesión que caducó: un mensaje normal, en el canal donde se pidió. */
  async resumeHandoff(q: Question, text: string): Promise<boolean> {
    const channel = q.channel_id ?? this.botById(q.bot_id)?.channel_id;
    if (!channel) return false;
    try {
      await api.sendMessage(channel, text);
      return true;
    } catch (e) {
      this.setConversationNotice(channel, `No se pudo avisar al bot: ${String(e).replaceAll('Error: ', '')}`);
      return false;
    }
  }

  /** Quita de la vista una pregunta ya caducada. */
  dismissQuestion(id: string) {
    this.questions = this.questions.filter((q) => q.id !== id);
  }

  /** Revoca una concesión de sesión: las siguientes aprobaciones iguales se vuelven a preguntar. */
  /** Acepta (omaBOT hace lo que dice) o descarta una sugerencia de un bot. */
  async learnSkill(source: SkillLesson) {
    if (this.learningSkill) return;
    this.learningSkill = source.kind === 'task' ? source.task_id : source.message_id;
    const view = this.view;
    try {
      const suggestion = await api.learnSkill(source);
      if (!this.suggestions.some((s) => s.id === suggestion.id)) this.suggestions.push(suggestion);
      this.notice = 'Borrador pendiente de revisión en «Te necesita».';
      if (this.view === view) this.view = { kind: 'inbox', key: `suggestion:${suggestion.id}` };
    } catch (e) {
      this.notice = `No se pudo preparar la skill: ${e}`;
    } finally {
      this.learningSkill = null;
    }
  }

  async decideSuggestion(s: Suggestion, accept: boolean) {
    try {
      const done = accept ? await api.acceptSuggestion(s.id) : await api.rejectSuggestion(s.id);
      this.suggestions = this.suggestions.filter((x) => x.id !== s.id);
      if (accept && done.result) this.notice = done.result;
    } catch (e) {
      this.notice = `No se pudo ${accept ? 'aceptar' : 'descartar'}: ${e}`;
      this.suggestions = await api.listSuggestions().catch(() => this.suggestions);
    }
  }

  async revokeGrant(g: Grant) {
    try {
      this.grants = await api.revokeGrant(g.id);
    } catch (e) {
      this.notice = `No se pudo revocar: ${e}`;
      this.grants = await api.listGrants().catch(() => this.grants);
    }
  }

  /**
   * Da el valor de una petición de secreto (#340): va directo al llavero; aquí no se guarda. Si
   * falla, lanza el motivo sin ponerlo en `notice`: podría citar el valor (`secretFailure`).
   */
  provideSecret(id: string, value: string): Promise<void> {
    return this.#settleSecret(id, () => api.provideSecret(id, value));
  }

  /** «No dárselo»: la única respuesta de texto que admite una petición de secreto. */
  refuseSecret(id: string): Promise<void> {
    return this.#settleSecret(id, () => api.answerQuestion(id, 'No'));
  }

  async #settleSecret(id: string, send: () => Promise<unknown>): Promise<void> {
    try {
      await send();
      this.#dropQuestion(id);
      this.markAnswered([`question:${id}`]);
    } catch (e) {
      // Puede que ya estuviera respondida: se vuelve a leer, sin hacer esperar al aviso.
      if (this.connected) void this.#refreshQuestions();
      throw e;
    } finally {
      if (this.connected) void this.loadAttention();
    }
  }

  /**
   * Reintenta un turno que terminó sin respuesta (#360): `id` es el de su aviso (o burbuja). Una
   * sola vez por aviso, aunque se pulse dos veces; aceptado, el hueco de la respuesta nueva se
   * pinta «pensando», como tras enviar.
   */
  async retryTurn(id: string, channelId: string | undefined = this.channel?.id): Promise<boolean> {
    const noticeChannel = channelId;
    try {
      const reply = await requestTurnRetry(this.turnRetries, id, (message) => api.retryTurn(message));
      if (!reply) return false;
      if (this.turnFailure?.id === id) this.turnFailure = null;
      this.#ensure(reply.channel_id, reply.reply_id, reply.bot_id);
      return true;
    } catch (e) {
      this.setConversationNotice(noticeChannel, `No se pudo reintentar: ${e}`);
      return false;
    }
  }

  /** Anuncia el aviso de un turno sin respuesta del chat abierto, salvo si ya se reintentó. */
  #announceTurnFailure(m: { id: string; channel_id: string; text: string }) {
    if (m.channel_id !== this.channel?.id || this.turnRetries[m.id] === 'done') return;
    this.turnFailure = { id: m.id, channel_id: m.channel_id, text: turnFailureAnnouncement(m.text) };
  }

  /** Nueva conversación con un bot (#378): su motor empieza de cero en este canal. */
  async newConversation(botId: string, channelId?: string): Promise<void> {
    const noticeChannel = channelId ?? this.channel?.id;
    try {
      await api.newConversation(botId, channelId);
    } catch (e) {
      this.setConversationNotice(noticeChannel, `No se pudo empezar una conversación nueva: ${e}`);
    }
  }

  /** Responde un formulario (#380). */
  async answerForm(q: Question, values: FormValues): Promise<boolean> {
    const channelId = this.#questionChannel(q);
    try {
      await api.answerForm(q.id, values);
      this.#dropQuestion(q.id);
      return true;
    } catch (e) {
      this.#setQuestionNotice(channelId, `No se pudo responder: ${e}`);
      await this.#refreshQuestions();
      return false;
    }
  }

  /** Responde a una pregunta de un bot. Con `grant`, además «permitir para esta sesión»
   * o «Siempre» (`always`). Devuelve `null` si se ha enviado o, si no, qué decir en su tarjeta. */
  async answer(q: Question, answer: string, grant?: GrantRequest): Promise<string | null> {
    const channelId = this.#questionChannel(q);
    try {
      await api.answerQuestion(q.id, answer.trim(), grant);
      this.#dropQuestion(q.id, answer.trim());
      return null;
    } catch (e) {
      const reason = `No se pudo responder: ${String(e).replaceAll('Error: ', '').replace(/\.$/, '')}.`;
      if (!this.connected) return `${reason} No se sabe si llegó: si la pregunta sigue aquí al reconectar, vuelve a intentarlo.`;
      // Puede que ya estuviera respondida: se vuelve a pedir la lista.
      await this.#refreshQuestions();
      if (this.questions.some((x) => x.id === q.id)) return `${reason} Puedes volver a intentarlo.`;
      // Sin tarjeta donde decirlo, lo dice el aviso del chat.
      this.#setQuestionNotice(channelId, reason);
      return reason;
    }
  }

  /** Una lectura puede terminar mientras se visita otro chat. Al volver se aprovecha lo leído. */
  #recoverDispatch(channelId: string) {
    const gap = this.#dispatchGaps.get(channelId);
    if (!gap?.taskId) return;
    const task = this.taskById(gap.taskId);
    const work = latestWorkDispatch(gap.taskId, this.taskDispatches[gap.taskId]);
    if (!task || !work || gap.known.has(work.id)) return;
    this.#dispatchGaps.delete(channelId);
    if (work.dispatched_by === gap.from && work.bot_id === task.assigned_bot_id &&
        work.started_at_ms >= task.created_at_ms && !this.chatDispatches.some(c => c.id === work.id)) {
      this.chatDispatches = rememberChatDispatch(this.chatDispatches, work);
    }
  }

  /**
   * Lee los intentos de una tarea. Sin respuesta se queda lo que ya llegó por eventos. Devuelve
   * si la lectura se aplicó (`false` si falló o era de antes de un corte).
   */
  async loadTaskDispatches(taskId: string): Promise<boolean> {
    const revision = this.#connectionRevision;
    try {
      // La marca de inicio pertenece a la lectura compartida, no a cada consumidor.
      const { before, attempts } = await this.#dispatchReads.run(taskId, async () => ({
        before: this.chatDispatches, attempts: await api.listDispatches(taskId),
      }));
      // Una respuesta de antes de un corte no pisa lo leído después.
      if (revision !== this.#connectionRevision) return false;
      const read = attempts.map(d => {
        const live = this.chatDispatches.find(c => c.id === d.id);
        if (live && live.state !== 'running') return live;
        if (d.state !== 'running') return d;
        const finished = this.taskDispatches[taskId]?.find(c => c.id === d.id && c.state !== 'running');
        return finished ?? (live && !before.includes(live) ? live : d);
      });
      this.taskDispatches[taskId] = read;
      this.taskDispatchesFresh[taskId] = true;
      if (this.channel && this.#dispatchGaps.get(this.channel.id)?.taskId === taskId) {
        this.#recoverDispatch(this.channel.id);
      }
      // Si el fin llegó durante un corte, la tarjeta del chat se quedaría «En curso».
      for (const d of read) {
        const shown = this.chatDispatches.find((c) => c.id === d.id);
        if (shown?.state === 'running' && d.state !== 'running') this.chatDispatches = rememberChatDispatch(this.chatDispatches, d);
      }
      return true;
    } catch {
      // Un daemon anterior o una tarea borrada: el resultado sale solo de los eventos en vivo.
      return false;
    }
  }

  /** Último intento de trabajo conocido de una tarea (leído o recibido en vivo). */
  workDispatchOf(taskId: string) {
    return latestWorkDispatch(taskId, this.taskDispatches[taskId], this.chatDispatches);
  }

  /** «Resultado» ya visto en Tareas: deja de contar como resultado por revisar. */
  seenResults = $state<string[]>(loadSeenResults());
  markResultSeen(dispatchId: string) {
    if (this.seenResults.includes(dispatchId)) return;
    this.seenResults = rememberSeenResult(this.seenResults, dispatchId, this.tasks,
      id => this.workDispatchOf(id), this.taskLoadState === 'ready'
        && this.tasks.every(task => !openWithoutPr(task) || !!this.taskDispatchesFresh[task.id]));
    try {
      storage()?.setItem(SEEN_RESULTS_KEY, JSON.stringify(this.seenResults));
    } catch {
      // Sin almacenamiento local, se olvida al reabrir y vuelve a contar hasta verlo otra vez.
    }
  }

  /** Abiertas y resultados por revisar, para el globo de Tareas y el pie. */
  get taskCounts() {
    return taskCounts(this.tasks, (id) => this.workDispatchOf(id), (id) => this.seenResults.includes(id));
  }

  async loadTasks() {
    const request = ++this.#taskLoadRequest;
    this.taskDispatchesFresh = {};
    const snapshot = this.#taskSnapshots.start();
    const revision = this.#connectionRevision;
    this.taskLoadState = 'loading';
    try {
      const tasks = this.#taskSnapshots.finish(snapshot, await api.listTasks());
      if (tasks && revision === this.#connectionRevision && request === this.#taskLoadRequest) {
        this.tasks = tasks;
        this.taskLoadState = 'ready';
        // Al reabrir no hay eventos de intentos: sin leerlos, una tarea sin PR ya entregada
        // contaría como abierta. Todas las que siguen en manos de un bot; la cola limita cuántas a la vez.
        // También las que el chat aún enseña «en curso»: si fallaron o se pararon durante un corte,
        // el chat y «Ahora mismo» seguirían diciendo que el bot trabaja.
        const running = new Set(this.chatDispatches.filter((d) => d.state === 'running').map((d) => d.task_id));
        // La tarea pudo llegar antes del corte y el intento después. Solo seguimos
        // una coincidencia inequívoca y nunca cambiamos de tarea al reintentar.
        const recover = new Set<string>();
        for (const [channelId, gap] of this.#dispatchGaps) {
          const matches = tasks.filter(t => t.created_by_bot_id === gap.from &&
            t.created_at_ms >= gap.message.created_at_ms && t.description === gap.message.text);
          if (matches.length !== 1 || (gap.taskId && gap.taskId !== matches[0].id)) {
            this.#dispatchGaps.delete(channelId);
            continue;
          }
          gap.taskId = matches[0].id;
          recover.add(gap.taskId);
        }
        for (const task of tasks) {
          if (recover.has(task.id) || openWithoutPr(task) || running.has(task.id)) void this.loadTaskDispatches(task.id);
        }
      }
    } catch {
      this.#taskSnapshots.finish(snapshot);
      if (revision === this.#connectionRevision && request === this.#taskLoadRequest) {
        this.taskLoadState = 'error';
      }
    }
  }

  /**
   * Abre el tablero de tareas con la actividad de una tarea o de un bot. Con `focus: 'result'`,
   * el foco va al «Resultado» de la tarea cuando se pinta (una sola vez).
   */
  openTasks(sel: { taskId?: string | null; botId?: string | null; tab?: 'merge' | null; focus?: 'result' | null } = {}) {
    this.view = { kind: 'tasks', taskId: sel.taskId ?? null, botId: sel.botId ?? null, tab: sel.tab ?? null,
      ...(sel.focus ? { focus: sel.focus } : {}) };
  }

  taskById(id: string | null | undefined): Task | undefined {
    return id ? this.tasks.find((t) => t.id === id) : undefined;
  }

  /** Escucha las entradas nuevas (o actualizadas) de la línea de tiempo. Devuelve cómo dejar de escuchar. */
  onTimeline(cb: (e: TimelineEntry) => void): () => void {
    this.#timelineListeners.add(cb);
    return () => this.#timelineListeners.delete(cb);
  }

  #upsertTask(t: Task) {
    this.#taskSnapshots.event(t);
    const i = this.tasks.findIndex((x) => x.id === t.id);
    if (i >= 0) this.tasks[i] = t;
    else this.tasks.unshift(t);
  }

  stateOf(botId: string | undefined): BotState {
    return (botId && this.states[botId]) || 'idle';
  }

  nowFor(id: string): string {
    return nowLine(this.connected, this.stateOf(id), this.#petActivity[id]);
  }

  livePlanOf(id: string) {
    return this.#livePlans[id]?.steps;
  }

  #clearLivePlan(botId: string, messageId: string) {
    if (this.#livePlans[botId]?.id === messageId) delete this.#livePlans[botId];
  }

  botById(id: string | null | undefined): Bot | undefined {
    return id ? this.bots.find((b) => b.id === id) : undefined;
  }

  #list(channelId: string): UiMessage[] {
    return (this.messages[channelId] ??= []);
  }

  #noteUsageWait(entry: TimelineEntry) {
    const found = usageWaitOf(entry);
    if (found?.wait) this.usageWaits[found.turn] = found.wait;
    else if (found) delete this.usageWaits[found.turn];
  }

  /** Al abrir la app con un turno esperando, nadie vuelve a contar por qué: se lee de su actividad. */
  async #recoverUsageWait(botId: string, turnId: string) {
    if (this.usageWaits[turnId] || (this.states[botId] ?? 'sleeping') !== 'sleeping') return;
    const { entries } = await api.botTimeline(botId, 50).catch(() => ({ entries: [] }));
    // Mientras se leía puede haber seguido o terminado.
    if ((this.states[botId] ?? 'sleeping') !== 'sleeping') return;
    for (const entry of entries) if (entry.turn_id === turnId) this.#noteUsageWait(entry);
  }

  #find(id: string): UiMessage | undefined {
    for (const list of Object.values(this.messages)) {
      const m = list.find((x) => x.id === id);
      if (m) return m;
    }
    return undefined;
  }

  /** Cierra la burbuja de un turno que ha fallado. */
  #failReply(m: UiMessage, error: string) {
    m.streaming = false;
    m.tool = undefined;
    m.error = error;
    // El daemon deja un aviso con el mismo id: se puede reintentar (#360).
    m.retryable = true;
  }

  #ensure(channelId: string, id: string, botId: string): UiMessage {
    const found = this.#find(id);
    if (found) return found;
    const list = this.#list(channelId);
    list.push({
      id,
      channel_id: channelId,
      bot_id: botId,
      text: '',
      created_at_ms: Date.now(),
      streaming: true,
      attachments: [],
    });
    return list[list.length - 1];
  }

  #usageRequests = new Map<string, symbol>();

  /** Carga (una vez) el último uso de un bot en un canal, para el medidor de contexto. */
  async loadLastUsage(botId: string, channelId: string) {
    const key = `${botId}:${channelId}`;
    if (key in this.lastUsage) return;
    this.lastUsage[key] = null;
    const token = Symbol();
    this.#usageRequests.set(key, token);
    try {
      const u = await api.lastUsage(botId, channelId);
      if (u && this.#usageRequests.get(key) === token && !this.lastUsage[key]) this.lastUsage[key] = u;
    } catch {
      // Un daemon antiguo sin `last_usage`: sin medidor.
    } finally {
      if (this.#usageRequests.get(key) === token) this.#usageRequests.delete(key);
    }
  }

  apply(e: DaemonEvent) {
    const pet = petActivity(e);
    if (pet) {
      if (pet.text) this.#petActivity[pet.id] = pet.text;
      else delete this.#petActivity[pet.id];
    }
    switch (e.type) {
      case 'message_created': {
        this.#confirmSends([e.message]);
        const list = this.#list(e.message.channel_id);
        const message = toUi(e.message);
        // Llega aunque ya haya una burbuja con su id (la respuesta que falló): se anuncia igual.
        if (message.retryable) this.#announceTurnFailure(message);
        // La burbuja del turno pasa a decir el error como el aviso, también si aún «pensaba»: con un
        // fallo rápido, el error llega antes de que el acuse del envío la cree.
        const failed = message.retryable ? list.find((m) => m.id === message.id && !m.system) : undefined;
        if (failed) this.#failReply(failed, failureReason(message.text));
        if (!list.some((m) => m.id === e.message.id)) {
          list.push(message);
          const change = compactionNotice(message);
          if (change) {
            const key = `${change.botId}:${e.message.channel_id}`;
            this.#usageRequests.delete(key);
            // Si el uso de la sesión nueva ya llegó, no lo descartes.
            const measured = this.lastUsage[key];
            if (!measured || measured.ts_ms <= e.message.created_at_ms) delete this.lastUsage[key];
          }
        }
        break;
      }
      case 'message_delta': {
        const m = this.#ensure(e.channel_id, e.message_id, e.bot_id);
        if (!m.streaming) break;
        if (e.attempt_id && m.attempt_id && m.attempt_id !== e.attempt_id) m.text = '';
        if (e.attempt_id) m.attempt_id = e.attempt_id;
        if (e.engine) {
          m.engine = e.engine;
          m.model = e.model;
        }
        // El historial puede haber devuelto el texto completo antes de este delta.
        m.text += e.delta;
        break;
      }
      case 'message_done': {
        this.#replySnapshots.ended(e.message_id);
        this.#clearLivePlan(e.bot_id, e.message_id);
        const m = this.#ensure(e.channel_id, e.message_id, e.bot_id);
        if (e.engine) {
          m.engine = e.engine;
          m.model = e.model;
        }
        m.text = e.text;
        m.attachments = e.attachments ?? [];
        m.streaming = false;
        m.completedReply = true;
        m.tool = undefined;
        break;
      }
      case 'tool_activity': {
        // Avisos del daemon sobre el motor (#40, #359): basta con su texto.
        const plain = e.tool === 'engine_quiet' || e.tool === 'engine_fallback' || e.tool === 'engine_stalled'
          || e.tool === 'engine_usage_limit';
        const label = e.detail ? (plain ? e.detail : `${e.tool} · ${e.detail}`) : e.tool;
        const m = this.#find(e.message_id);
        if (m) m.tool = label;
        break;
      }
      case 'turn_plan': {
        const m = this.#find(e.message_id);
        if (!m || m.streaming) this.#livePlans[e.bot_id] = { id: e.message_id, steps: e.steps };
        if (m) m.plan = e.steps;
        break;
      }
      case 'side_answer': {
        const q = this.sideQuestions.find((x) => x.id === e.id);
        const error = e.error ?? (e.answer ? undefined : 'sin respuesta');
        if (q) {
          q.answer = e.answer;
          q.error = error;
        } else {
          // Quizá aún no ha vuelto la confirmación de `side_question` (o la hizo otro cliente).
          this.#earlyAnswers.set(e.id, { answer: e.answer, error });
          if (this.#earlyAnswers.size > 20) this.#earlyAnswers.clear();
        }
        break;
      }
      case 'bot_state_changed':
        this.#stateTouched.add(e.bot_id);
        this.states[e.bot_id] = e.state;
        if (['idle', 'sleeping', 'celebrating', 'error'].includes(e.state)) {
          delete this.#livePlans[e.bot_id];
        }
        // Mientras dura la cesión, el bot no sale de «espera».
        if (e.state !== 'waiting_approval') this.#endHandoff(e.bot_id);
        break;
      case 'bot_created':
        this.#touchBot(e.bot.id);
        this.#bots = mergeCreatedBot(this.bots, e.bot, 'event');
        break;
      case 'bot_updated': {
        this.#touchBot(e.bot.id);
        const i = this.bots.findIndex((b) => b.id === e.bot.id);
        if (i >= 0) this.bots[i] = e.bot;
        else this.bots.push(e.bot);
        this.botConfigVersion[e.bot.id] = (this.botConfigVersion[e.bot.id] ?? 0) + 1;
        break;
      }
      case 'bot_proposal_changed': {
        const p = e.proposal;
        this.botProposals = this.botProposals.filter((x) => x.id !== p.id);
        if (p.state === 'pending') {
          this.botProposals.push(p);
        }
        this.botConfigVersion[p.bot_id] = (this.botConfigVersion[p.bot_id] ?? 0) + 1;
        break;
      }
      case 'bot_deleted': {
        this.#forgetBot(e.bot_id, this.botById(e.bot_id)?.channel_id);
        this.#bots = this.bots.filter(b => b.id !== e.bot_id);
        break;
      }
      case 'channel_created':
        this.#channelTouched.add(e.channel.id);
        if (!this.channels.some((c) => c.id === e.channel.id)) this.channels.push(e.channel);
        break;
      case 'channel_updated': {
        this.#channelTouched.add(e.channel.id);
        const i = this.channels.findIndex((c) => c.id === e.channel.id);
        if (e.channel.archived) {
          if (this.#pendingDirect === e.channel.id) this.#pendingDirect = null;
          if (i >= 0) this.channels.splice(i, 1);
          if (this.current === e.channel.name || this.channel?.id === e.channel.id) this.current = 'general';
          if (this.view.kind === 'channel' && this.view.channelId === e.channel.id) this.view = { kind: 'chat' };
        } else if (i >= 0) {
          // Si se renombra el canal abierto, se sigue en él.
          if (this.current === this.channels[i].name) this.current = e.channel.name;
          this.channels[i] = e.channel;
        } else {
          this.channels.push(e.channel);
        }
        break;
      }
      case 'question_asked': {
        this.#questionTouched.set(e.question.id, ++this.#questionSeq);
        if (isHandoff(e.question)) {
          this.#endHandoff(e.question.bot_id, true);
          this.#warnHandoff(e.question);
        }
        // Una pregunta escalada se vuelve a anunciar con el mismo id y el plazo nuevo.
        const i = this.questions.findIndex((q) => q.id === e.question.id);
        if (i >= 0) this.questions[i] = e.question;
        else this.questions.push(e.question);
        break;
      }
      case 'question_explanation': {
        applyApprovalExplanation(this.questions, e.question_id, e.summary);
        break;
      }
      case 'question_answered':
        this.#dropQuestion(e.question.id, e.question.answer);
        break;
      case 'question_expired': {
        this.#questionTouched.set(e.question.id, ++this.#questionSeq);
        // Se acabó el tiempo con la ventana abierta: la tarjeta espera a la siguiente, si va a haberla.
        if (isHandoff(e.question)) {
          this.handoffAnswers.set(e.question.id, MORE);
        }
        // Se queda a la vista, marcada como caducada, hasta que la persona la cierra.
        const i = this.questions.findIndex((q) => q.id === e.question.id);
        if (i >= 0) this.questions[i] = e.question;
        else this.questions.push(e.question);
        if (isHandoff(e.question) && this.stateOf(e.question.bot_id) !== 'waiting_approval') this.#endHandoff(e.question.bot_id);
        break;
      }
      case 'grants_changed':
        this.grants = e.grants;
        break;
      case 'queue_changed':
        this.queues[e.bot_id] = e.items;
        break;
      case 'scheduler_changed':
        this.schedulerPausedSince = e.paused_since_ms ?? null;
        break;
      case 'keep_awake_changed':
        this.keepAwake = e.keep_awake;
        break;
      case 'turn_cancelled': {
        this.#replySnapshots.ended(e.message_id);
        this.#clearLivePlan(e.bot_id, e.message_id);
        const m = this.#find(e.message_id) ?? (e.text ? this.#ensure(e.channel_id, e.message_id, e.bot_id) : undefined);
        if (m) {
          if (e.engine) {
            m.engine = e.engine;
            m.model = e.model;
          }
          m.text = e.text ?? '';
          m.streaming = false;
          m.tool = undefined;
          m.error = 'cancelado';
        }
        break;
      }
      case 'task_created':
      case 'task_updated':
        this.#upsertTask(e.task);
        break;
      case 'dispatch_updated': {
        const d = e.dispatch;
        if (d.state === 'running' && this.chatDispatches.some(c => c.id === d.id && c.state !== 'running')) break;
        const finished = d.state === 'running' && this.taskDispatches[d.task_id]?.find(c => c.id === d.id && c.state !== 'running');
        this.chatDispatches = rememberChatDispatch(this.chatDispatches, finished || d);
        if (this.connected) this.liveDispatchesFresh[d.id] = true;
        break;
      }
      case 'timeline_entry': {
        this.#noteUsageWait(e.entry);
        // Solo avisa si el turno que termina lo lanzó la persona (no un encargo, una rutina…).
        const bot = this.#turnOrigins.note(e.entry);
        if (bot) this.#noticeBotDone(bot);
        for (const cb of this.#timelineListeners) cb(e.entry);
        break;
      }
      case 'routine_run':
        this.#noticeRoutine(e.run);
        break;
      case 'round_changed':
        this.rounds[e.round.bot_id] = e.round;
        break;
      case 'message_updated': {
        const m = this.#find(e.message.id);
        if (m) m.text = e.message.text;
        break;
      }
      case 'brief_changed':
        this.briefs[e.brief.message_id] = e.brief;
        break;
      case 'gateway_changed':
        this.#gatewaySync.live(e.gateway.kind);
        this.gateways[e.gateway.kind] = e.gateway;
        break;
      case 'usage_recorded':
        if (e.usage.channel_id) this.lastUsage[`${e.usage.bot_id}:${e.usage.channel_id}`] = e.usage;
        this.usageTick++;
        break;
      case 'suggestion_changed': {
        const s = e.suggestion;
        this.suggestions = this.suggestions.filter((x) => x.id !== s.id);
        if (s.state === 'pending') {
          this.suggestions.push(s);
        }
        break;
      }
      case 'profile_proposal_changed': {
        const p = e.proposal;
        this.profileProposals = this.profileProposals.filter((x) => x.id !== p.id);
        if (p.state === 'pending') {
          this.profileProposals.push(p);
        }
        if (p.state === 'accepted') this.userFileVersion++;
        break;
      }
      case 'skills_changed':
        this.skillsVersion++;
        void this.loadSkills();
        break;
      case 'memory_changed':
        this.memoryVersion[e.bot_id] = (this.memoryVersion[e.bot_id] ?? 0) + 1;
        break;
      case 'memory_tidy_changed':
        this.memoryTidy[e.tidy.bot_id] = e.tidy;
        break;
      case 'reactions_changed':
        this.reactions[e.target_id] = e.reactions;
        break;
      case 'attention_changed':
        // Se agrupan las ráfagas: una petición por tanda.
        if (this.#attentionTimer) clearTimeout(this.#attentionTimer);
        this.#attentionTimer = setTimeout(() => {
          this.#attentionTimer = null;
          void this.loadAttention().then(() => this.#scheduleMarkRead());
        }, 100);
        break;
      case 'diff_notes_changed':
        this.diffNotesVersion[e.task_id] = (this.diffNotesVersion[e.task_id] ?? 0) + 1;
        break;
      case 'bot_secrets_changed':
        this.secretsVersion[e.bot_id] = (this.secretsVersion[e.bot_id] ?? 0) + 1;
        break;
      case 'permission_rules_changed':
        this.permissionRulesVersion[e.bot_id] = (this.permissionRulesVersion[e.bot_id] ?? 0) + 1;
        break;
      case 'merge_changed':
        this.mergeVersion[e.task_id] = (this.mergeVersion[e.task_id] ?? 0) + 1;
        break;
      case 'error': {
        if (e.message_id) this.#replySnapshots.ended(e.message_id);
        if (e.bot_id && e.message_id) this.#clearLivePlan(e.bot_id, e.message_id);
        const m = e.message_id ? this.#find(e.message_id) : undefined;
        if (m) {
          this.#failReply(m, e.message);
        } else if (e.message_id) {
          // omabotd deja enseguida un aviso con el mismo id en el chat: aquí solo si no llega (#1668).
          const { message, message_id: id } = e;
          setTimeout(() => {
            const late = this.#find(id);
            if (!late) this.notice = message;
            else if (late.streaming) this.#failReply(late, message);
          }, 1500);
        } else {
          this.notice = e.message;
        }
        break;
      }
    }
  }
}

export const store = new OmabotStore();
